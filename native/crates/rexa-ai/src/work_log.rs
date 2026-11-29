//! Port of lib/agents/work-log.ts (t3code's session-logic `formatDuration`,
//! tool grouping and `describeToolUse`).

use serde_json::Value;

/// `formatDuration`.
pub fn format_duration(ms: f64) -> String {
    if !ms.is_finite() || ms < 0. {
        return "0ms".into();
    }
    if ms < 1_000. {
        return format!("{}ms", ms.round().max(1.) as i64);
    }
    if ms < 10_000. {
        let tenths = (ms / 100.).round() / 10.;
        return if tenths >= 10. { "10s".into() } else { format!("{tenths:.1}s") };
    }
    if ms < 60_000. {
        return format!("{}s", (ms / 1_000.).round() as i64);
    }
    let minutes = (ms / 60_000.).floor() as i64;
    let seconds = ((ms % 60_000.) / 1_000.).round() as i64;
    match seconds {
        0 => format!("{minutes}m"),
        60 => format!("{}m", minutes + 1),
        s => format!("{minutes}m {s}s"),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ToolGroupAction {
    Read,
    Edit,
    Command,
    Search,
    Other,
}

const READ_TOOLS: [&str; 6] = ["read", "readfile", "view", "cat", "getcell", "notebookread"];
const EDIT_TOOLS: [&str; 8] = ["edit", "write", "multiedit", "savefile", "createfile", "strreplaceeditor", "applypatch", "notebookedit"];
const COMMAND_TOOLS: [&str; 6] = ["bash", "shell", "terminal", "exec", "runcommand", "command"];
const WEB_SEARCH_TOOLS: [&str; 2] = ["webfetch", "websearch"];
const CODE_SEARCH_TOOLS: [&str; 2] = ["grep", "codesearch"];

/// `normalizeToolName`: `mcp__server__tool` → `tool`, lowercased, `_`/`-` removed.
pub fn normalize_tool_name(tool: &str) -> String {
    let last = tool.split("__").flat_map(|p| p.split(':')).flat_map(|p| p.split('.')).last().filter(|s| !s.is_empty()).unwrap_or(tool);
    last.to_lowercase().replace(['_', '-'], "")
}

/// `toolGroupAction`.
pub fn tool_group_action(tool: &str, command: Option<&str>) -> ToolGroupAction {
    let n = normalize_tool_name(tool);
    let n = n.as_str();
    if READ_TOOLS.contains(&n) {
        ToolGroupAction::Read
    } else if EDIT_TOOLS.contains(&n) {
        ToolGroupAction::Edit
    } else if COMMAND_TOOLS.contains(&n) || command.is_some_and(|c| !c.is_empty()) {
        ToolGroupAction::Command
    } else if WEB_SEARCH_TOOLS.contains(&n) || CODE_SEARCH_TOOLS.contains(&n) {
        ToolGroupAction::Search
    } else {
        ToolGroupAction::Other
    }
}

/// `toolGroupActionLabel`.
pub fn tool_group_action_label(action: ToolGroupAction, count: usize) -> String {
    let p = |one: &str, many: &str| if count == 1 { one.to_string() } else { many.to_string() };
    match action {
        ToolGroupAction::Read => format!("Read {count} {}", p("file", "files")),
        ToolGroupAction::Edit => format!("Changed {count} {}", p("file", "files")),
        ToolGroupAction::Command => format!("Ran {count} {}", p("command", "commands")),
        ToolGroupAction::Search => format!("Searched {count} {}", p("time", "times")),
        ToolGroupAction::Other => format!("Used {count} {}", p("tool", "tools")),
    }
}

/// `workEntryIconName`: failed rows get X, everything else the hammer.
pub fn work_entry_icon_failed(status: &str) -> bool {
    status == "failed"
}

fn first_string(v: &Value) -> Option<String> {
    match v {
        Value::String(s) if !s.trim().is_empty() => Some(s.trim().to_string()),
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    }
}

fn capitalize(s: &str) -> String {
    let mut c = s.chars();
    match c.next() {
        Some(f) => f.to_uppercase().collect::<String>() + c.as_str(),
        None => String::new(),
    }
}

fn truncate(s: &str, max: usize) -> String {
    if s.chars().count() > max {
        format!("{}…", s.chars().take(max).collect::<String>())
    } else {
        s.to_string()
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct DescribedTool {
    pub title: String,
    pub label: String,
    pub detail: Option<String>,
    pub command: Option<String>,
}

/// `describeToolUse`.
pub fn describe_tool_use(tool: &str, input: Option<&Value>) -> DescribedTool {
    let empty = Value::Object(Default::default());
    let args = input.filter(|v| v.is_object()).unwrap_or(&empty);
    let name = normalize_tool_name(tool);
    let action = tool_group_action(tool, None);
    let title = capitalize(tool);
    let pick = |keys: &[&str]| keys.iter().find_map(|k| first_string(&args[*k]));
    let file_path = pick(&["file_path", "path", "notebook_path", "file"]);
    let pattern = pick(&["pattern", "query", "url"]);
    let command = pick(&["command"]);
    let subject = pick(&["subject", "agent"]);

    if let (ToolGroupAction::Command, Some(cmd)) = (action, &command) {
        let program = cmd.split_whitespace().next().unwrap_or(cmd);
        return DescribedTool { title, label: format!("Running {program}"), detail: Some(cmd.clone()), command: Some(cmd.clone()) };
    }
    if matches!(action, ToolGroupAction::Read | ToolGroupAction::Edit) {
        return DescribedTool { label: file_path.clone().unwrap_or_else(|| title.clone()), title, detail: file_path, command: None };
    }
    if action == ToolGroupAction::Search {
        if name == "webfetch" || name == "websearch" {
            let label = pattern.as_ref().map(|p| format!("Search web {}", truncate(p, 48))).unwrap_or_else(|| "Search web".into());
            return DescribedTool { title, label, detail: pattern, command: None };
        }
        return DescribedTool { label: pattern.as_ref().map(|p| truncate(p, 48)).unwrap_or_else(|| title.clone()), title, detail: pattern, command: None };
    }
    if let Some(s) = subject {
        return DescribedTool { title, label: s.clone(), detail: Some(s), command: None };
    }
    if let Some(f) = pick(&["sql", "prompt", "description", "content"]) {
        return DescribedTool { title, label: truncate(&f, 48), detail: Some(truncate(&f, 200)), command: None };
    }
    DescribedTool { label: title.clone(), title, detail: None, command: None }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn durations() {
        assert_eq!(format_duration(0.2), "1ms");
        assert_eq!(format_duration(1234.), "1.2s");
        assert_eq!(format_duration(9960.), "10s");
        assert_eq!(format_duration(42_000.), "42s");
        assert_eq!(format_duration(120_000.), "2m");
        assert_eq!(format_duration(125_000.), "2m 5s");
    }

    #[test]
    fn describe() {
        let d = describe_tool_use("Bash", Some(&json!({"command": "ls -la"})));
        assert_eq!(d.label, "Running ls");
        assert_eq!(d.title, "Bash");
        assert_eq!(describe_tool_use("Read", Some(&json!({"file_path": "/a/b"}))).label, "/a/b");
        assert_eq!(describe_tool_use("mcp__rexadb__run_sql", Some(&json!({"query": "select 1"}))).label, "Mcp__rexadb__run_sql");
        assert_eq!(describe_tool_use("mcp__rexadb__run_sql", Some(&json!({"sql": "select 1"}))).label, "select 1");
        assert_eq!(normalize_tool_name("mcp__srv__Web_Fetch"), "webfetch");
        assert_eq!(tool_group_action_label(ToolGroupAction::Read, 1), "Read 1 file");
    }
}
