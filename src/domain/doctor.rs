//! `maga doctor`: which external tools maga relies on are present. Read-only: it resolves
//! executables on `PATH` and asks `--version`; it never installs anything.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::Duration;

use crate::domain::exec::find_program;
use crate::domain::model::{McpServerConfig, Transport, normalize_command_and_args};
use crate::domain::skills::strip_ansi;
use crate::domain::storage::{LoadedConfigs, StoragePaths};
use crate::domain::wiki::load_registry;

/// Resolves `command` on `PATH` the way the OS would (PATHEXT on Windows, `.cmd`/`.exe` shims).
pub fn which(command: &str) -> Option<PathBuf> {
    let dirs: Vec<PathBuf> = std::env::var_os("PATH")
        .map(|p| std::env::split_paths(&p).collect())
        .unwrap_or_default();
    let exts: Vec<String> = if cfg!(windows) {
        std::env::var("PATHEXT")
            .unwrap_or_else(|_| ".COM;.EXE;.BAT;.CMD".into())
            .split(';')
            .filter(|e| !e.is_empty())
            .map(str::to_string)
            .collect()
    } else {
        vec![String::new()]
    };
    find_program(command, &dirs, &exts)
}

/// First version-looking token of `<program> --version`, `None` if it fails or takes over 4s.
// ponytail: a hung tool leaves its thread and process behind; fine for a one-shot command.
fn version_of(program: PathBuf) -> Option<String> {
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let out = Command::new(program)
            .arg("--version")
            .stdin(Stdio::null())
            .output();
        let _ = tx.send(out);
    });
    let out = rx.recv_timeout(Duration::from_secs(4)).ok()?.ok()?;
    let text = format!(
        "{}\n{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    let line = strip_ansi(&text)
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty())?
        .to_string();
    let token = line.split_whitespace().find(|t| {
        t.trim_start_matches('v')
            .starts_with(|c: char| c.is_ascii_digit())
    });
    Some(token.map_or(line.clone(), str::to_string)).filter(|v| v.len() <= 40)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    Ok,
    /// Missing and something depends on it.
    Missing,
    /// Missing, but nothing depends on it.
    Optional,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Item {
    pub name: String,
    pub status: Status,
    /// Version, or how it would run.
    pub detail: String,
    /// What needs it (required) or why it is useful (recommended).
    pub note: String,
    pub install: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct DoctorReport {
    pub items: Vec<Item>,
}

impl DoctorReport {
    pub fn has_missing_required(&self) -> bool {
        self.items.iter().any(|i| i.status == Status::Missing)
    }

    /// One-line install suggestion for everything missing (required first).
    pub fn install_line(&self) -> Option<String> {
        let mut cmds: Vec<&str> = Vec::new();
        for status in [Status::Missing, Status::Optional] {
            for item in self.items.iter().filter(|i| i.status == status) {
                if let Some(cmd) = item.install.as_deref()
                    && !cmds.contains(&cmd)
                {
                    cmds.push(cmd);
                }
            }
        }
        (!cmds.is_empty()).then(|| cmds.join("; "))
    }

    pub fn lines(&self) -> Vec<String> {
        let width = self.items.iter().map(|i| i.name.len()).max().unwrap_or(0);
        let mut out: Vec<String> = self
            .items
            .iter()
            .map(|i| {
                let (mark, label) = match i.status {
                    Status::Ok => ("\x1b[1;32m✓\x1b[0m", "ok"),
                    Status::Missing => ("\x1b[1;31m✗\x1b[0m", "missing"),
                    Status::Optional => ("\x1b[1;33m·\x1b[0m", "optional"),
                };
                format!(
                    "  {mark} {:<width$}  {:<8} {}{}",
                    i.name,
                    label,
                    i.detail,
                    if i.note.is_empty() {
                        String::new()
                    } else {
                        format!("  ({})", i.note)
                    },
                )
            })
            .collect();
        if let Some(line) = self.install_line() {
            out.push(format!("  Install: {line}"));
        }
        out
    }
}

fn hint(windows: &str, other: &str) -> String {
    if cfg!(windows) { windows } else { other }.to_string()
}

fn install_hint(tool: &str) -> Option<String> {
    Some(match tool {
        "git" => hint("scoop install git", "sudo apt install git"),
        "bun" | "bunx" => hint(
            "scoop install bun",
            "curl -fsSL https://bun.sh/install | bash",
        ),
        "node" | "npx" | "npm" => hint("scoop install nodejs-lts", "sudo apt install nodejs npm"),
        "uv" | "uvx" => hint("scoop install uv", "pipx install uv"),
        "qmd" => "bun add -g @tobilu/qmd".to_string(),
        "pandoc" => hint("scoop install pandoc", "sudo apt install pandoc"),
        "defuddle" => "bun add -g defuddle".to_string(),
        _ => return None,
    })
}

/// Bare executable an enabled stdio server needs: the `cmd /c <command>` wrapper maga writes on
/// Windows is unwrapped, as `cmd` itself is always there.
pub fn mcp_command(cfg: &McpServerConfig) -> Option<String> {
    let (cmd, _) = normalize_command_and_args(cfg.command.as_deref(), &cfg.args);
    cmd.filter(|c| !c.is_empty())
}

fn tool_item(name: &str, required_by: &[String], recommended: &str) -> Item {
    let found = which(name);
    let (status, note) = if !required_by.is_empty() {
        (
            Status::Missing,
            format!("needed by {}", required_by.join(", ")),
        )
    } else {
        (Status::Optional, recommended.to_string())
    };
    match found {
        Some(path) => Item {
            name: name.to_string(),
            status: Status::Ok,
            detail: version_of(path).unwrap_or_else(|| "found".into()),
            note: if required_by.is_empty() {
                String::new()
            } else {
                format!("needed by {}", required_by.join(", "))
            },
            install: None,
        },
        None => Item {
            name: name.to_string(),
            status,
            detail: "not found".into(),
            note,
            install: install_hint(name),
        },
    }
}

/// How the `skills` CLI would be launched (same order as `skills::run_skills_status`).
fn skills_launcher() -> Option<(String, String)> {
    if let Ok(custom) = std::env::var("MAGA_SKILLS_CMD")
        && let Some(first) = custom.split_whitespace().next()
    {
        return which(first).map(|_| {
            (
                format!("`{}` (MAGA_SKILLS_CMD)", custom.trim()),
                String::new(),
            )
        });
    }
    if which("bunx").is_some() {
        return Some(("via `bunx skills`".into(), String::new()));
    }
    which("npx").map(|_| ("via `npx -y skills`".into(), String::new()))
}

pub struct Inputs<'a> {
    pub servers: &'a BTreeMap<String, McpServerConfig>,
    pub wikis: usize,
    pub refs: usize,
    pub skills_toml: bool,
}

pub fn collect(inputs: &Inputs) -> DoctorReport {
    let mut items = Vec::new();
    let mut git_by = vec!["updates".to_string()];
    if inputs.refs > 0 {
        git_by.push(format!("refs ({})", inputs.refs));
    }
    if inputs.wikis > 0 {
        git_by.push(format!("wikis ({})", inputs.wikis));
    }
    items.push(tool_item("git", &git_by, ""));
    for tool in ["bun", "node", "npx"] {
        items.push(tool_item(tool, &[], "skills CLI launcher"));
    }
    // The skills CLI itself: only reachable (never installed) through bunx or npx.
    items.push(match skills_launcher() {
        Some((detail, _)) => Item {
            name: "skills".into(),
            status: Status::Ok,
            detail,
            note: String::new(),
            install: None,
        },
        None => Item {
            name: "skills".into(),
            status: if inputs.skills_toml {
                Status::Missing
            } else {
                Status::Optional
            },
            detail: "neither bun nor npx found".into(),
            note: if inputs.skills_toml {
                "needed by skills.toml".into()
            } else {
                "skills CLI launcher".into()
            },
            install: install_hint("bun"),
        },
    });
    let wiki_by: Vec<String> = (inputs.wikis > 0)
        .then(|| format!("wikis ({})", inputs.wikis))
        .into_iter()
        .collect();
    items.push(tool_item("qmd", &wiki_by, "wiki search index"));
    items.push(tool_item("pandoc", &[], "recommended: document conversion"));
    items.push(tool_item("defuddle", &[], "recommended: clean web pages"));

    for (name, cfg) in inputs.servers {
        if !cfg.enabled || cfg.transport != Transport::Stdio {
            continue;
        }
        let Some(cmd) = mcp_command(cfg) else {
            continue;
        };
        let item = match which(&cmd) {
            Some(path) => Item {
                name: format!("mcp:{name}"),
                status: Status::Ok,
                detail: cmd.clone(),
                note: path.display().to_string(),
                install: None,
            },
            None => Item {
                name: format!("mcp:{name}"),
                status: Status::Missing,
                detail: format!("`{cmd}` not found"),
                note: "enabled MCP server".into(),
                install: install_hint(&cmd)
                    .or_else(|| Some(format!("install `{cmd}` or add it to PATH"))),
            },
        };
        items.push(item);
    }
    DoctorReport { items }
}

/// Loads the registries and reports. `Err` only when a config cannot be read.
pub fn run(paths: &StoragePaths) -> Result<DoctorReport, String> {
    let loaded = LoadedConfigs::load(paths)?;
    let wikis = load_registry(paths)?;
    let refs = wikis
        .wikis
        .values()
        .filter(|e| e.is_cache_managed())
        .count();
    Ok(collect(&Inputs {
        servers: &loaded.mcp.mcps,
        wikis: wikis.wikis.len() - refs,
        refs,
        skills_toml: paths.skills_toml.exists(),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::model::McpRegistry;

    fn server(toml: &str) -> McpServerConfig {
        McpRegistry::from_toml_str(&format!("[mcps.s]\n{toml}"))
            .unwrap()
            .mcps
            .remove("s")
            .unwrap()
    }

    #[test]
    fn mcp_command_unwraps_the_windows_cmd_shim() {
        let wrapped = server(
            "transport = \"stdio\"\ncommand = \"cmd\"\nargs = [\"/c\", \"npx\", \"-y\", \"x\"]",
        );
        assert_eq!(mcp_command(&wrapped).as_deref(), Some("npx"));
        let bare = server("transport = \"stdio\"\ncommand = \"uvx\"\nargs = [\"y\"]");
        assert_eq!(mcp_command(&bare).as_deref(), Some("uvx"));
    }

    #[test]
    fn install_line_lists_required_first_without_duplicates() {
        let item = |name: &str, status, install: &str| Item {
            name: name.into(),
            status,
            detail: String::new(),
            note: String::new(),
            install: Some(install.into()),
        };
        let report = DoctorReport {
            items: vec![
                item("pandoc", Status::Optional, "get pandoc"),
                item("qmd", Status::Missing, "get qmd"),
                item("mcp:a", Status::Missing, "get qmd"),
                item("git", Status::Ok, "never"),
            ],
        };
        assert!(report.has_missing_required());
        assert_eq!(
            report.install_line().as_deref(),
            Some("get qmd; get pandoc")
        );
    }
}
