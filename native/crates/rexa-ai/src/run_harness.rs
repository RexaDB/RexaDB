//! Port of lib/agents/run-harness.ts and the CLI branch of the
//! `/api/agents/chat/stream` route (server/index.ts): spawn the harness in its
//! sandbox, decode stdout line by line into [`AgentStreamEvent`]s, and drive the
//! ACP JSON-RPC session for Cursor / Grok (`AcpInteractiveClient.runPrompt`).
//! Stop sends SIGTERM, then SIGKILL after 2 s.

use crate::cli_path::local_cli_path;
use crate::harness_clients::{acp_mcp_server, acp_session_update, parse_line_all, spawn_spec, HarnessSpawnOptions};
use crate::provider_types::AgentStreamEvent;
use crate::sandbox_cwd::{ensure_private_sandbox, sandbox_process_env, SecretDir};
use anyhow::{anyhow, Result};
use futures::channel::mpsc::UnboundedSender;
use serde_json::{json, Value};
use std::process::Stdio;
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::Child;
use tokio::sync::watch;

/// SIGTERM, then SIGKILL after 2 s (`stop()` of run-harness.ts).
async fn terminate(child: &mut Child) {
    if let Ok(Some(_)) = child.try_wait() {
        return;
    }
    #[cfg(unix)]
    if let Some(pid) = child.id() {
        rexa_store::process::command("kill").arg("-TERM").arg(pid.to_string()).stdout(Stdio::null()).stderr(Stdio::null()).status().ok();
        if tokio::time::timeout(Duration::from_secs(2), child.wait()).await.is_ok() {
            return;
        }
    }
    child.start_kill().ok();
    child.wait().await.ok();
}

/// Node's `spawn` searches the child's `PATH`; std/tokio search the parent's, so
/// resolve bare names against [`local_cli_path`] first.
fn resolve_program(program: &str) -> std::path::PathBuf {
    if program.contains(std::path::MAIN_SEPARATOR) {
        return program.into();
    }
    let sep = if cfg!(windows) { ';' } else { ':' };
    local_cli_path().split(sep).map(|d| std::path::Path::new(d).join(program)).find(|p| p.is_file()).unwrap_or_else(|| program.into())
}

/// Returns the child, whether it is interactive, the per-run secret dir (kept
/// alive until the run ends, then removed) and the prompt to feed on stdin.
fn spawn(provider: &str, opts: &HarnessSpawnOptions) -> Result<(Child, bool, Option<SecretDir>, Option<String>)> {
    ensure_private_sandbox(&opts.cwd)?;
    let mut opts = opts.clone();
    let secrets = if opts.mcp.is_some() {
        let dir = SecretDir::create(&opts.cwd)?;
        opts.config_dir = Some(dir.path().to_path_buf());
        Some(dir)
    } else {
        None
    };
    let opts = &opts;
    let spec = spawn_spec(provider, opts)?;
    for (path, body) in &spec.files {
        SecretDir::write(path, body)?;
    }
    let mut cmd = tokio::process::Command::from(rexa_store::process::command(resolve_program(&spec.program)));
    cmd.args(&spec.args)
        .current_dir(&opts.cwd)
        .env("PATH", local_cli_path())
        .envs(sandbox_process_env(&opts.cwd))
        .envs(spec.env.iter().cloned())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    let child = cmd.spawn().map_err(|e| anyhow!("{}: {e}", spec.program))?;
    Ok((child, spec.interactive, secrets, spec.stdin))
}

/// Run one harness turn to completion, forwarding events. Mirrors the route's
/// framing: a non-zero exit adds `Agent exited with code N`, every run ends
/// with a `done` event unless stopped.
pub async fn run_harness(provider: &str, opts: HarnessSpawnOptions, tx: UnboundedSender<AgentStreamEvent>, mut cancel: watch::Receiver<bool>) -> Result<()> {
    let emit = |e: AgentStreamEvent| {
        tx.unbounded_send(e).ok();
    };
    // `_secrets` deletes the MCP config files when this function returns.
    let (mut child, interactive, _secrets, stdin_prompt) = match spawn(provider, &opts) {
        Ok(c) => c,
        Err(e) => {
            emit(AgentStreamEvent::error(format!("{e:#}")));
            return Ok(());
        }
    };
    let stderr = child.stderr.take();
    let tag = provider.to_string();
    tokio::spawn(async move {
        if let Some(err) = stderr {
            let mut lines = BufReader::new(err).lines();
            while let Ok(Some(l)) = lines.next_line().await {
                let t = l.trim();
                if !t.is_empty() {
                    eprintln!("[agents/{tag}] stderr: {}", t.chars().take(200).collect::<String>());
                }
            }
        }
    });
    if interactive {
        return run_acp(&mut child, &opts, &tx, &mut cancel).await;
    }
    if let Some(prompt) = stdin_prompt {
        // Long prompts travel over stdin: Windows caps argv at 32k.
        if let Some(mut stdin) = child.stdin.take() {
            stdin.write_all(prompt.as_bytes()).await.ok();
            stdin.flush().await.ok();
        }
    }
    drop(child.stdin.take()); // non-interactive CLIs that read stdin would hang otherwise
    let stdout = child.stdout.take().ok_or_else(|| anyhow!("no stdout"))?;
    let mut lines = BufReader::new(stdout).lines();
    loop {
        tokio::select! {
            _ = cancel.changed() => {
                if *cancel.borrow() {
                    terminate(&mut child).await;
                    return Ok(());
                }
            }
            line = lines.next_line() => match line {
                Ok(Some(line)) => {
                    if line.trim().is_empty() {
                        continue;
                    }
                    for e in parse_line_all(provider, &line) {
                        let done = e.kind == "done";
                        emit(e);
                        if done {
                            // The route ends the response on the first `done`.
                            terminate(&mut child).await;
                            return Ok(());
                        }
                    }
                }
                _ => break,
            }
        }
    }
    let status = child.wait().await?;
    if *cancel.borrow() {
        return Ok(());
    }
    if !status.success() {
        let code = status.code().map(|c| c.to_string()).unwrap_or_else(|| "null".into());
        emit(AgentStreamEvent::error(format!("Agent exited with code {code}")));
    }
    emit(AgentStreamEvent::done());
    Ok(())
}

/// `AcpInteractiveClient.runPrompt`: initialize → initialized → session/new →
/// session/prompt, streaming `session/update` notifications.
async fn run_acp(child: &mut Child, opts: &HarnessSpawnOptions, tx: &UnboundedSender<AgentStreamEvent>, cancel: &mut watch::Receiver<bool>) -> Result<()> {
    let emit = |e: AgentStreamEvent| {
        tx.unbounded_send(e).ok();
    };
    let mut stdin = child.stdin.take().ok_or_else(|| anyhow!("no stdin"))?;
    let mut lines = BufReader::new(child.stdout.take().ok_or_else(|| anyhow!("no stdout"))?).lines();
    let mut next_id = 1i64;
    async fn send(stdin: &mut tokio::process::ChildStdin, v: Value) -> std::io::Result<()> {
        stdin.write_all(format!("{v}\n").as_bytes()).await?;
        stdin.flush().await
    }
    let cwd = opts.cwd.to_string_lossy().to_string();
    let mut step = 0; // 0 initialize, 1 session/new, 2 session/prompt
    let mut pending = next_id;
    send(&mut stdin, json!({"jsonrpc": "2.0", "id": next_id, "method": "initialize", "params": {"protocolVersion": 1, "clientCapabilities": {"fs": {"readTextFile": false, "writeTextFile": false}}}})).await.ok();
    let outcome: Result<()> = loop {
        tokio::select! {
            _ = cancel.changed() => {
                if *cancel.borrow() {
                    terminate(child).await;
                    return Ok(());
                }
            }
            line = lines.next_line() => {
                let Ok(Some(line)) = line else { break Err(anyhow!("CLI closed before completing the ACP request.")) };
                let Ok(msg) = serde_json::from_str::<Value>(line.trim()) else { continue };
                if msg["id"].as_i64() == Some(pending) && (msg.get("result").is_some() || msg.get("error").is_some()) {
                    if let Some(err) = msg.get("error").filter(|e| !e.is_null()) {
                        break Err(anyhow!("{}", err["message"].as_str().unwrap_or("ACP request failed")));
                    }
                    let result = &msg["result"];
                    next_id += 1;
                    pending = next_id;
                    match step {
                        0 => {
                            send(&mut stdin, json!({"jsonrpc": "2.0", "method": "initialized", "params": {}})).await.ok();
                            let servers: Vec<Value> = opts.mcp.iter().map(acp_mcp_server).collect();
                            send(&mut stdin, json!({"jsonrpc": "2.0", "id": next_id, "method": "session/new", "params": {"cwd": cwd, "mcpServers": servers}})).await.ok();
                        }
                        1 => {
                            let session = result["sessionId"].as_str().unwrap_or("").to_string();
                            send(&mut stdin, json!({"jsonrpc": "2.0", "id": next_id, "method": "session/prompt", "params": {"sessionId": session, "prompt": [{"type": "text", "text": opts.prompt}]}})).await.ok();
                        }
                        _ => {
                            emit(AgentStreamEvent::done());
                            if result["stopReason"] == "refusal" {
                                emit(AgentStreamEvent::error("Model refused the request"));
                            }
                            break Ok(());
                        }
                    }
                    step += 1;
                } else if msg["method"] == "session/update" {
                    for e in acp_session_update(&msg["params"]["update"]) {
                        emit(e);
                    }
                }
            }
        }
    };
    if let Err(e) = &outcome {
        emit(AgentStreamEvent::error(format!("{e}")));
    }
    terminate(child).await;
    // The route adds a trailing `done` after runPrompt returns.
    emit(AgentStreamEvent::done());
    Ok(())
}
