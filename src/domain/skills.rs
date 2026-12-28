//! Thin wrapper around the `skills` CLI (<https://skills.sh>): search, install and per-harness
//! activation. maga never touches `~/.agents/skills` or the harness skill dirs itself; the
//! CLI owns the canonical copy and the per-agent links.

use crate::domain::doctor::which;
use crate::domain::model::HarnessKind;
use serde::Deserialize;
use std::path::{Path, PathBuf};
use std::process::Command;

/// Where a skill is installed: user-level (`-g`) or in the current project.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SkillScope {
    Global,
    Project,
}

/// `skills` CLI agent id (`-a <id>`) for a harness.
pub fn agent_id(kind: HarnessKind) -> &'static str {
    match kind {
        HarnessKind::Antigravity => "antigravity",
        HarnessKind::Claude => "claude-code",
        HarnessKind::Copilot => "github-copilot",
        HarnessKind::Grok => "grok",
        HarnessKind::OpenCode => "opencode",
    }
}

/// Agent display name as printed in `skills ls --json`.
fn agent_label(kind: HarnessKind) -> &'static str {
    match kind {
        HarnessKind::Antigravity => "Antigravity",
        HarnessKind::Claude => "Claude Code",
        HarnessKind::Copilot => "GitHub Copilot",
        HarnessKind::Grok => "Grok Build",
        HarnessKind::OpenCode => "OpenCode",
    }
}

/// One entry of `skills ls --json`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct InstalledSkill {
    pub name: String,
    /// `null` for skills recorded in the lockfile but missing on disk.
    #[serde(default)]
    pub path: Option<String>,
    /// `"global"` or `"project"`.
    pub scope: String,
    #[serde(default)]
    pub agents: Vec<String>,
    /// Origin recorded by the CLI (`owner/repo`); `None` for hand-made skills.
    #[serde(default)]
    pub source: Option<String>,
}

impl InstalledSkill {
    pub fn scope(&self) -> SkillScope {
        if self.scope == "project" {
            SkillScope::Project
        } else {
            SkillScope::Global
        }
    }

    pub fn enabled_for(&self, kind: HarnessKind) -> bool {
        self.agents.iter().any(|a| a == agent_label(kind))
    }
}

/// One result of `skills find`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SearchHit {
    /// `owner/repo@skill`, directly accepted by `skills add`.
    pub package: String,
    pub installs: String,
    pub url: String,
}

fn scope_args(scope: SkillScope) -> Option<&'static str> {
    (scope == SkillScope::Global).then_some("-g")
}

/// Arguments to install `package` for the given harnesses.
pub fn install_args(package: &str, scope: SkillScope, harnesses: &[HarnessKind]) -> Vec<String> {
    let mut args = vec!["add".to_string(), package.to_string(), "-y".to_string()];
    args.extend(scope_args(scope).map(String::from));
    for kind in harnesses {
        args.push("-a".to_string());
        args.push(agent_id(*kind).to_string());
    }
    args
}

/// Arguments to link/unlink one installed skill for one harness. Linking needs the recorded
/// source, because the CLI can only (re)link from a source.
pub fn set_enabled_args(
    skill: &InstalledSkill,
    kind: HarnessKind,
    enable: bool,
) -> Result<Vec<String>, String> {
    let scope = scope_args(skill.scope());
    let mut args: Vec<String> = if enable {
        let source = skill.source.as_deref().ok_or_else(|| {
            format!(
                "'{}' has no recorded source; reinstall it from search (f) to manage harnesses",
                skill.name
            )
        })?;
        vec!["add".into(), source.into()]
    } else {
        vec!["remove".into()]
    };
    args.extend(["-s".into(), skill.name.clone(), "-y".into()]);
    args.extend(scope.map(String::from));
    args.extend(["-a".into(), agent_id(kind).into()]);
    Ok(args)
}

/// Removes ANSI escape sequences (the CLI colors output even when piped on some platforms).
pub fn strip_ansi(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut chars = input.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\u{1b}' {
            if chars.peek() == Some(&'[') {
                chars.next();
                for n in chars.by_ref() {
                    if n.is_ascii_alphabetic() {
                        break;
                    }
                }
            }
        } else {
            out.push(c);
        }
    }
    out
}

/// Parses `skills find` output: `owner/repo@skill 1.2K installs` followed by `└ <url>`.
pub fn parse_search_output(raw: &str) -> Vec<SearchHit> {
    let text = strip_ansi(raw);
    let mut hits: Vec<SearchHit> = Vec::new();
    for line in text.lines().map(str::trim) {
        if let Some(url) = line.strip_prefix('└') {
            if let Some(last) = hits.last_mut()
                && last.url.is_empty()
            {
                last.url = url.trim().to_string();
            }
            continue;
        }
        let mut words = line.split_whitespace();
        if let (Some(package), Some(count), Some("installs"), None) =
            (words.next(), words.next(), words.next(), words.next())
            && package.contains('@')
        {
            hits.push(SearchHit {
                package: package.to_string(),
                installs: count.to_string(),
                url: String::new(),
            });
        }
    }
    hits
}

/// Parses `skills ls --json`, skipping any banner the CLI prints before the JSON array.
pub fn parse_installed_output(raw: &str) -> Result<Vec<InstalledSkill>, String> {
    let text = strip_ansi(raw);
    let start = text
        .lines()
        .scan(0usize, |offset, line| {
            let here = *offset;
            *offset += line.len() + 1;
            Some((here, line.trim()))
        })
        .find(|(_, line)| *line == "[" || line.starts_with("[]") || line.starts_with("[{"))
        .map(|(offset, _)| offset)
        .ok_or_else(|| "skills ls produced no JSON output".to_string())?;
    serde_json::from_str(&text[start..]).map_err(|e| format!("Invalid skills ls output: {e}"))
}

/// Runs the `skills` CLI in `cwd` and returns its stdout.
///
/// Launcher: `MAGA_SKILLS_CMD` (whitespace-separated, e.g. `pnpm dlx skills`), else
/// `bunx skills`, else `npx -y skills`.
pub fn run_skills(args: &[String], cwd: &Path) -> Result<String, String> {
    #[cfg(test)]
    if let Some(result) = test_support::mocked(args) {
        return result;
    }
    let (ok, text) = run_skills_status(args, cwd)?;
    if ok {
        return Ok(text);
    }
    Err(format!(
        "skills {}: {}",
        args.first().map_or("", |s| s),
        error_tail(&text)
    ))
}

/// The error line plus the last meaningful lines of CLI output, without box-drawing decoration.
/// One line is not enough: Bun ends with its version banner and Node with a long stack trace.
pub fn error_tail(text: &str) -> String {
    let clean = strip_ansi(text);
    let lines: Vec<&str> = clean
        .lines()
        .map(|l| l.trim_matches(|c: char| c.is_whitespace() || "│■╰▶".contains(c)))
        .filter(|l| !l.is_empty())
        .collect();
    if lines.is_empty() {
        return "unknown error".to_string();
    }
    let start = lines.len().saturating_sub(5);
    let cause = lines[..start]
        .iter()
        .find(|l| l.to_ascii_lowercase().starts_with("error"));
    cause
        .into_iter()
        .chain(&lines[start..])
        .copied()
        .collect::<Vec<_>>()
        .join(" | ")
}

/// Like [`run_skills`] but a non-zero exit is not an error: returns `(success, output)`, where
/// the output of a failed run is stdout followed by stderr. `Err` only if the CLI cannot start.
pub fn run_skills_status(args: &[String], cwd: &Path) -> Result<(bool, String), String> {
    #[cfg(test)]
    if let Some(result) = test_support::mocked(args) {
        return Ok(match result {
            Ok(out) => (true, out),
            Err(out) => (false, out),
        });
    }
    let launcher: Vec<String> = match std::env::var("MAGA_SKILLS_CMD") {
        Ok(custom) if !custom.trim().is_empty() => {
            custom.split_whitespace().map(String::from).collect()
        }
        _ if which("bunx").is_some() => vec!["bunx".into(), "skills".into()],
        _ => vec!["npx".into(), "-y".into(), "skills".into()],
    };

    let program = program_for(&launcher[0], which(&launcher[0]));
    let output = Command::new(program)
        .args(&launcher[1..])
        .args(args)
        .current_dir(cwd)
        .stdin(std::process::Stdio::null())
        .output()
        .map_err(|e| {
            format!(
                "Could not run `{}`: {e} (install bun or node to use the skills CLI)",
                launcher[0]
            )
        })?;

    let mut text = String::from_utf8_lossy(&output.stdout).into_owned();
    if !output.status.success() {
        text.push('\n');
        text.push_str(&String::from_utf8_lossy(&output.stderr));
    }
    Ok((output.status.success(), text))
}

/// Windows finds only `.exe` by bare name, so a `.cmd` shim such as `npx` needs its resolved path.
/// Everything else keeps the bare name: `which` returns `bunx.EXE` (the casing of `PATHEXT`), and
/// Bun only acts as `bunx` when launched under a lowercase name.
fn program_for(name: &str, found: Option<PathBuf>) -> PathBuf {
    found
        .filter(|path| {
            path.extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("cmd") || e.eq_ignore_ascii_case("bat"))
        })
        .unwrap_or_else(|| name.into())
}

/// Installed skills: global ones plus those of the project in `cwd`.
pub fn list_installed(cwd: &Path) -> Result<Vec<InstalledSkill>, String> {
    let mut all = parse_installed_output(&run_skills(
        &["ls".into(), "--json".into(), "-g".into()],
        cwd,
    )?)?;
    all.extend(parse_installed_output(&run_skills(
        &["ls".into(), "--json".into()],
        cwd,
    )?)?);
    all.sort_by(|a, b| (a.scope != "global", &a.name).cmp(&(b.scope != "global", &b.name)));
    all.dedup_by(|a, b| a.scope == b.scope && a.name == b.name);
    Ok(all)
}

/// Searches skills.sh through `skills find <query>`.
pub fn search(query: &str, cwd: &Path) -> Result<Vec<SearchHit>, String> {
    run_skills(&["find".into(), query.into()], cwd).map(|out| parse_search_output(&out))
}

/// Per-thread fake of the CLI so tests never spawn `bunx`.
#[cfg(test)]
pub mod test_support {
    use std::cell::RefCell;

    type Fake = Box<dyn Fn(&[String]) -> Result<String, String>>;

    thread_local! {
        static FAKE: RefCell<Option<Fake>> = RefCell::new(None);
    }

    /// Routes every `run_skills` call on this thread through `fake`.
    pub fn install(fake: impl Fn(&[String]) -> Result<String, String> + 'static) {
        FAKE.with(|f| *f.borrow_mut() = Some(Box::new(fake)));
    }

    pub(super) fn mocked(args: &[String]) -> Option<Result<String, String>> {
        FAKE.with(|f| f.borrow().as_ref().map(|fake| fake(args)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_script_shims_are_launched_by_resolved_path() {
        let bun = Some(PathBuf::from("dir/bunx.EXE"));
        assert_eq!(program_for("bunx", bun), PathBuf::from("bunx"));
        let npx = PathBuf::from("dir/npx.CMD");
        assert_eq!(program_for("npx", Some(npx.clone())), npx);
        assert_eq!(program_for("bunx", None), PathBuf::from("bunx"));
    }

    #[test]
    fn error_tail_keeps_the_cause_above_the_runtime_banner() {
        let out = "error: Cannot find module 'nostics'\n\nBun v1.5.0 (Windows x64)\n";
        assert_eq!(
            error_tail(out),
            "error: Cannot find module 'nostics' | Bun v1.5.0 (Windows x64)"
        );
        assert_eq!(error_tail(""), "unknown error");
        let node = "Error: Cannot find package\n at a\n at b\n at c\n at d\n at e\nNode.js";
        assert!(error_tail(node).starts_with("Error: Cannot find package | at b"));
    }

    fn skill(source: Option<&str>, scope: &str) -> InstalledSkill {
        InstalledSkill {
            name: "tui-design".to_string(),
            path: Some("x".to_string()),
            scope: scope.to_string(),
            agents: vec!["Claude Code".to_string()],
            source: source.map(String::from),
        }
    }

    #[test]
    fn parses_find_output_with_ansi_and_urls() {
        let raw = "\u{1b}[2mInstall with npx skills add <owner/repo@skill>\u{1b}[0m\n\n\
            msmps/opentui-skill@opentui 64.7K installs\n└ https://skills.sh/msmps/opentui-skill/opentui\n\n\
            hyperb1iss/hyperskills@tui-design 1.4K installs\n└ https://skills.sh/h/h/tui-design\n";
        let hits = parse_search_output(raw);
        assert_eq!(hits.len(), 2);
        assert_eq!(hits[0].package, "msmps/opentui-skill@opentui");
        assert_eq!(hits[0].installs, "64.7K");
        assert_eq!(hits[1].url, "https://skills.sh/h/h/tui-design");
    }

    #[test]
    fn parses_ls_json_after_banner_and_maps_agents_to_harnesses() {
        let raw = "\u{1b}[?25l│ banner [x]\n[\n  {\"name\":\"a\",\"path\":\"p\",\"scope\":\"global\",\
            \"agents\":[\"Claude Code\",\"Grok Build\"],\"source\":null}\n]\n";
        let skills = parse_installed_output(raw).expect("parse");
        assert_eq!(skills.len(), 1);
        assert!(skills[0].enabled_for(HarnessKind::Claude));
        assert!(skills[0].enabled_for(HarnessKind::Grok));
        assert!(!skills[0].enabled_for(HarnessKind::OpenCode));
        assert!(parse_installed_output("no json here").is_err());
        assert!(parse_installed_output("[]").expect("empty").is_empty());
    }

    #[test]
    fn install_args_cover_scope_and_agents() {
        assert_eq!(
            install_args(
                "o/r@s",
                SkillScope::Global,
                &[HarnessKind::Claude, HarnessKind::Antigravity]
            ),
            [
                "add",
                "o/r@s",
                "-y",
                "-g",
                "-a",
                "claude-code",
                "-a",
                "antigravity"
            ]
        );
        assert_eq!(
            install_args("o/r@s", SkillScope::Project, &[HarnessKind::OpenCode]),
            ["add", "o/r@s", "-y", "-a", "opencode"]
        );
    }

    #[test]
    fn set_enabled_args_unlink_relink_and_missing_source() {
        let tracked = skill(Some("pageton/tui-design-skill"), "global");
        assert_eq!(
            set_enabled_args(&tracked, HarnessKind::Claude, false).unwrap(),
            [
                "remove",
                "-s",
                "tui-design",
                "-y",
                "-g",
                "-a",
                "claude-code"
            ]
        );
        assert_eq!(
            set_enabled_args(&tracked, HarnessKind::Grok, true).unwrap(),
            [
                "add",
                "pageton/tui-design-skill",
                "-s",
                "tui-design",
                "-y",
                "-g",
                "-a",
                "grok"
            ]
        );
        let project = skill(Some("o/r"), "project");
        assert!(
            !set_enabled_args(&project, HarnessKind::Claude, true)
                .unwrap()
                .contains(&"-g".to_string())
        );
        let untracked = skill(None, "global");
        assert!(set_enabled_args(&untracked, HarnessKind::Claude, true).is_err());
        assert!(set_enabled_args(&untracked, HarnessKind::Claude, false).is_ok());
    }

    #[test]
    fn parses_lockfile_only_skills_whose_path_is_null() {
        let raw = r#"[{"name":"find-skills","path":null,"scope":"global","agents":[],
            "source":"vercel-labs/skills"},
            {"name":"b","path":"/p","scope":"project","agents":["OpenCode"],"source":null}]"#;
        let skills = parse_installed_output(raw).expect("null path must not fail the whole list");
        assert_eq!(skills.len(), 2);
        assert_eq!(skills[0].path, None);
        assert_eq!(skills[1].path.as_deref(), Some("/p"));
    }
}
