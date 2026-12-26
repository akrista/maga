//! `maga usage`: calls per MCP server and skill, read from harness session logs, so unused ones
//! can be pruned. Read-only; only names and timestamps are kept, never message or input content.

use crate::domain::model::McpRegistry;
use crate::domain::storage::StoragePaths;
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Default, Clone)]
struct Stat {
    calls: usize,
    /// `YYYY-MM-DD`, empty when never called.
    last: String,
}

#[derive(Default)]
struct Scan {
    /// RFC 3339 UTC prefix; older entries are ignored.
    since: String,
    /// Oldest timestamp in any scanned line: harnesses delete old logs.
    oldest: Option<String>,
    /// Call ids already counted: resumed and forked sessions copy their history.
    seen: HashSet<String>,
    installed: BTreeSet<String>,
    servers: BTreeMap<String, Stat>,
    skills: BTreeMap<String, Stat>,
}

fn hit(map: &mut BTreeMap<String, Stat>, name: &str, ts: &str) {
    let stat = map.entry(name.to_string()).or_default();
    stat.calls += 1;
    let day = ts.get(..10).unwrap_or(ts);
    if day > stat.last.as_str() {
        stat.last = day.to_string();
    }
}

impl Scan {
    /// Returns the timestamp when the entry is inside the window.
    fn timestamp<'a>(&mut self, entry: &'a Value) -> Option<&'a str> {
        let ts = entry["timestamp"].as_str()?;
        if self.oldest.as_deref().is_none_or(|o| ts < o) {
            self.oldest = Some(ts.to_string());
        }
        (ts >= self.since.as_str()).then_some(ts)
    }

    fn first_time(&mut self, id: &Value) -> bool {
        id.as_str()
            .is_none_or(|id| self.seen.insert(id.to_string()))
    }

    fn claude_line(&mut self, line: &str) {
        // Cheap prefilter: most of the log volume is neither of these.
        if !line.contains("\"tool_use\"") && !line.contains("<command-name>") {
            return;
        }
        let Ok(entry) = serde_json::from_str::<Value>(line) else {
            return;
        };
        let Some(ts) = self.timestamp(&entry) else {
            return;
        };
        let content = &entry["message"]["content"];
        if entry["type"] == "user" {
            let texts: Vec<&str> = match content {
                Value::String(s) => vec![s],
                Value::Array(items) => items.iter().filter_map(|i| i["text"].as_str()).collect(),
                _ => Vec::new(),
            };
            for text in texts {
                // Only real invocations start with the tag; quoted or pasted ones do not.
                if text.trim_start().starts_with("<command-")
                    && let Some((_, rest)) = text.split_once("<command-name>/")
                    && let Some((name, _)) = rest.split_once("</command-name>")
                    && self.installed.contains(name)
                    && self.first_time(&entry["uuid"])
                {
                    hit(&mut self.skills, name, ts);
                }
            }
            return;
        }
        for item in content.as_array().into_iter().flatten() {
            if item["type"] != "tool_use" || !self.first_time(&item["id"]) {
                continue;
            }
            let Some(tool) = item["name"].as_str() else {
                continue;
            };
            if tool == "Skill" {
                if let Some(skill) = item["input"]["skill"].as_str() {
                    hit(&mut self.skills, skill, ts);
                }
            } else if let Some((server, _)) =
                tool.strip_prefix("mcp__").and_then(|t| t.split_once("__"))
            {
                hit(&mut self.servers, server, ts);
            }
        }
    }

    fn copilot_line(&mut self, line: &str) {
        if !line.contains("\"mcpServerName\"") && !line.contains("\"skill.invoked") {
            return;
        }
        let Ok(entry) = serde_json::from_str::<Value>(line) else {
            return;
        };
        let Some(ts) = self.timestamp(&entry) else {
            return;
        };
        let data = &entry["data"];
        match entry["type"].as_str() {
            Some("tool.execution_start") => {
                if let Some(server) = data["mcpServerName"].as_str()
                    && self.first_time(&data["toolCallId"])
                {
                    hit(&mut self.servers, server, ts);
                }
            }
            Some("skill.invoked" | "skill.invoked_ref") => {
                if let Some(skill) = data["name"].as_str()
                    && self.first_time(&entry["id"])
                {
                    hit(&mut self.skills, skill, ts);
                }
            }
            _ => {}
        }
    }
}

fn jsonl_files(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in fs::read_dir(dir).into_iter().flatten().flatten() {
        let path = entry.path();
        // `file_type` does not follow links, so a linked directory cannot loop the walk.
        if entry.file_type().is_ok_and(|t| t.is_dir()) {
            jsonl_files(&path, out);
        } else if path.extension().is_some_and(|e| e == "jsonl") {
            out.push(path);
        }
    }
}

/// Global skills: directories (or links) holding a `SKILL.md`.
fn installed_skills(home: &Path) -> BTreeSet<String> {
    [".agents/skills", ".claude/skills", ".copilot/skills"]
        .iter()
        .flat_map(|d| fs::read_dir(home.join(d)).into_iter().flatten().flatten())
        .filter(|e| e.path().join("SKILL.md").is_file())
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect()
}

/// Harnesses rewrite server names (`My.Server` -> `My_Server`, lowercase), so compare loosely.
fn loose(name: &str) -> String {
    name.chars()
        .filter(char::is_ascii_alphanumeric)
        .map(|c| c.to_ascii_lowercase())
        .collect()
}

/// Most used first, then by name.
fn rows(out: &mut Vec<String>, title: &str, mut list: Vec<(String, Stat, &str)>) {
    list.sort_by(|a, b| b.1.calls.cmp(&a.1.calls).then_with(|| a.0.cmp(&b.0)));
    out.push(format!("\n{title} ({})", list.len()));
    for (name, stat, note) in list {
        let last = if stat.last.is_empty() {
            "never"
        } else {
            &stat.last
        };
        let line = format!("  {name:<44} {:>6}  {last:<10}  {note}", stat.calls);
        out.push(line.trim_end().to_string());
    }
}

fn report(home: &Path, registry: &McpRegistry, days: u32, since: String) -> Vec<String> {
    let mut scan = Scan {
        since,
        installed: installed_skills(home),
        ..Scan::default()
    };
    type Reader = fn(&mut Scan, &str);
    let sources: [(&str, Reader); 2] = [
        (".claude/projects", Scan::claude_line),
        (".copilot/session-state", Scan::copilot_line),
    ];
    for (dir, read) in sources {
        let mut files = Vec::new();
        jsonl_files(&home.join(dir), &mut files);
        for file in files {
            let Ok(bytes) = fs::read(&file) else {
                continue;
            };
            for line in String::from_utf8_lossy(&bytes).lines() {
                read(&mut scan, line);
            }
        }
    }

    let since_day = scan.since.get(..10).unwrap_or("the beginning");
    let oldest = scan.oldest.as_deref().and_then(|o| o.get(..10));
    let mut out = vec![
        format!("maga usage: last {days} days (since {since_day})"),
        "Counted: Claude Code, GitHub Copilot. Not counted: Antigravity, Grok, OpenCode."
            .to_string(),
        format!(
            "Oldest log entry found: {} (harnesses delete old sessions).",
            oldest.unwrap_or("none")
        ),
        format!("\n{:<46} {:>6}  last used", "name", "calls"),
    ];

    let mut outside = scan.servers.clone();
    let mut managed = Vec::new();
    for (name, config) in &registry.mcps {
        let mut total = Stat::default();
        outside.retain(|logged, stat| {
            let same = loose(logged) == loose(name);
            if same {
                total.calls += stat.calls;
                total.last = total.last.clone().max(stat.last.clone());
            }
            !same
        });
        let state = if config.enabled {
            "enabled"
        } else {
            "disabled"
        };
        managed.push((name.clone(), total, state));
    }
    rows(&mut out, "MCP servers in mcp.toml", managed);
    let outside = outside.into_iter().map(|(n, s)| (n, s, "")).collect();
    rows(
        &mut out,
        "MCP servers outside Maga (connectors, plugins)",
        outside,
    );

    let mut other = scan.skills.clone();
    let installed = scan
        .installed
        .iter()
        .map(|n| (n.clone(), other.remove(n).unwrap_or_default(), ""))
        .collect();
    rows(&mut out, "Installed skills", installed);
    let other = other.into_iter().map(|(n, s)| (n, s, "")).collect();
    rows(
        &mut out,
        "Other skills (plugin, built-in or project)",
        other,
    );
    out
}

/// Builds the report for the last `days` days.
pub fn run(paths: &StoragePaths, days: u32) -> Result<Vec<String>, String> {
    let home = std::env::home_dir().ok_or("could not determine $HOME")?;
    let registry = match fs::read_to_string(&paths.mcp_toml) {
        Ok(content) => McpRegistry::from_toml_str(&content)?,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => McpRegistry::default(),
        Err(e) => return Err(format!("cannot read {}: {e}", paths.mcp_toml.display())),
    };
    let since = chrono::Utc::now()
        .checked_sub_signed(chrono::TimeDelta::days(days.into()))
        .map(|t| t.format("%Y-%m-%dT%H:%M:%S").to_string())
        .unwrap_or_default();
    Ok(report(&home, &registry, days, since))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_calls_once_and_lists_unused_servers_and_skills() {
        let home = tempfile::tempdir().expect("tempdir");
        for skill in ["used", "unused"] {
            let dir = home.path().join(".agents/skills").join(skill);
            fs::create_dir_all(&dir).unwrap();
            fs::write(dir.join("SKILL.md"), "").unwrap();
        }
        let call = r#"{"type":"assistant","timestamp":"2026-05-02T10:00:00Z","message":{"content":[
            {"type":"tool_use","id":"t1","name":"mcp__my_server__go","input":{"q":"SECRET"}},
            {"type":"tool_use","id":"t2","name":"Skill","input":{"skill":"plug:x"}},
            {"type":"tool_use","id":"t3","name":"mcp__claude_ai_X__go","input":{}}]}}"#
            .replace('\n', "");
        let claude = [
            call.clone(),
            call, // copied into a resumed session
            r#"{"type":"user","uuid":"u1","timestamp":"2026-05-03T10:00:00Z","message":{"content":"<command-name>/used</command-name>"}}"#.into(),
            r#"{"type":"user","uuid":"u2","timestamp":"2026-05-03T10:00:00Z","message":{"content":"SECRET <command-name>/used</command-name>"}}"#.into(),
            r#"{"type":"assistant","timestamp":"2026-01-01T00:00:00Z","message":{"content":[{"type":"tool_use","id":"old","name":"mcp__idle__go"}]}}"#.into(),
        ];
        let dir = home.path().join(".claude/projects/p/subagents");
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("a.jsonl"), claude.join("\n")).unwrap();
        let registry = McpRegistry::from_toml_str(
            "[mcps.My-Server]\ntransport = \"stdio\"\ncommand = \"x\"\n\
             [mcps.idle]\ntransport = \"stdio\"\ncommand = \"x\"\nenabled = false\n",
        )
        .unwrap();

        let out = report(home.path(), &registry, 30, "2026-05-01T00:00:00".into()).join("\n");
        let row = |name: &str| {
            let line = out.lines().find(|l| l.trim_start().starts_with(name));
            line.unwrap_or_default()
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ")
        };
        assert_eq!(row("My-Server"), "My-Server 1 2026-05-02 enabled");
        assert_eq!(row("idle"), "idle 0 never disabled");
        assert_eq!(row("claude_ai_X"), "claude_ai_X 1 2026-05-02");
        assert_eq!(row("used"), "used 1 2026-05-03");
        assert_eq!(row("unused"), "unused 0 never");
        assert_eq!(row("plug:x"), "plug:x 1 2026-05-02");
        assert!(out.contains("Oldest log entry found: 2026-01-01"));
        assert!(!out.contains("SECRET"));
    }
}
