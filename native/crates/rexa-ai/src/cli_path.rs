//! Port of lib/agents/cli-path.ts (`localCliPath`) plus the small process
//! helpers detect-providers.ts / list-provider-*.ts share (`runProbe`, `runCli`).

use std::path::Path;
use std::process::Stdio;
use std::time::Duration;

pub fn home_dir() -> String {
    std::env::var("HOME").or_else(|_| std::env::var("USERPROFILE")).unwrap_or_default()
}

/// Finder/desktop launches often omit the directories used by CLI installers.
pub fn local_cli_path_from(path: &str, home: &str) -> String {
    let sep = if cfg!(windows) { ';' } else { ':' };
    let j = |a: &str, b: &[&str]| {
        let mut p = std::path::PathBuf::from(a);
        for s in b {
            p.push(s);
        }
        p.to_string_lossy().to_string()
    };
    let common: Vec<String> = if cfg!(windows) {
        let mut v = vec![j(home, &[".local", "bin"]), j(home, &[".bun", "bin"])];
        if let Ok(appdata) = std::env::var("APPDATA") {
            v.push(j(&appdata, &["npm"]));
        }
        v
    } else {
        vec![
            j(home, &[".local", "bin"]),
            j(home, &[".bun", "bin"]),
            j(home, &[".npm-global", "bin"]),
            "/opt/homebrew/bin".into(),
            "/usr/local/bin".into(),
            "/usr/bin".into(),
            "/bin".into(),
        ]
    };
    let mut out: Vec<String> = Vec::new();
    for p in path.split(sep).filter(|s| !s.is_empty()).map(str::to_string).chain(common) {
        if !out.contains(&p) {
            out.push(p);
        }
    }
    out.join(&sep.to_string())
}

pub fn local_cli_path() -> String {
    local_cli_path_from(&std::env::var("PATH").unwrap_or_default(), &home_dir())
}

/// Output of a finished probe.
pub struct ProbeOutput {
    pub ok: bool,
    pub stdout: String,
    pub stderr: String,
}

/// `runProbe` / `runCli`: run `bin args` with the CLI PATH, stdin closed, killed
/// after `timeout`. `None` when it could not start or timed out.
pub async fn run_probe(bin: &str, args: &[&str], cwd: Option<&Path>, timeout: Duration) -> Option<ProbeOutput> {
    let mut cmd = tokio::process::Command::from(rexa_store::process::command(bin));
    cmd.args(args)
        .env("PATH", local_cli_path())
        .env("NO_COLOR", "1")
        .env("CLICOLOR", "0")
        .env("TERM", "dumb")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    if let Some(cwd) = cwd {
        cmd.current_dir(cwd);
    }
    let child = cmd.spawn().ok()?;
    let out = tokio::time::timeout(timeout, child.wait_with_output()).await.ok()?.ok()?;
    let cap = |b: &[u8]| String::from_utf8_lossy(&b[..b.len().min(1024 * 1024)]).to_string();
    Some(ProbeOutput { ok: out.status.success(), stdout: cap(&out.stdout), stderr: cap(&out.stderr) })
}

/// `which` / `where.exe` lookup with the CLI PATH.
pub async fn which_binary(name: &str) -> Option<String> {
    let finder = if cfg!(windows) { "where.exe" } else { "which" };
    let out = run_probe(finder, &[name], None, Duration::from_secs(3)).await?;
    if !out.ok {
        return None;
    }
    out.stdout.trim().lines().next().map(str::trim).filter(|s| !s.is_empty()).map(str::to_string)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn path_dedup() {
        let sep = if cfg!(windows) { ';' } else { ':' };
        let p = local_cli_path_from(&format!("/usr/bin{sep}/x{sep}/usr/bin"), "/h");
        let parts: Vec<&str> = p.split(sep).collect();
        assert_eq!(parts[0], "/usr/bin");
        assert_eq!(parts[1], "/x");
        assert_eq!(parts.iter().filter(|p| **p == "/usr/bin").count(), 1);
    }
}
