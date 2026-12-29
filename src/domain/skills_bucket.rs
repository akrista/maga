//! Declarative skills bucket (`~/.config/maga/skills.toml`): the skills the user wants on every
//! harness. maga only compares the bucket with what the `skills` CLI reports and tells the CLI
//! what to install, link, unlink or update; it never touches skill directories itself.
//!
//! ```toml
//! [[skills]]
//! source = "akrista/rockery"      # owner/repo, as accepted by `skills add`
//! names = ["rockery-wiki"]        # optional filter; omit for every skill of the repo
//! ref = "main"                    # optional branch, tag or commit; pinned entries never update
//! harnesses = ["claude", "grok"]  # optional; default: every harness maga syncs
//! global = false                  # optional; a saved catalog entry, not installed globally
//! ```

use crate::domain::model::HarnessKind;
use crate::domain::skills::{self, InstalledSkill, SkillScope, agent_id};
use serde::Deserialize;
use std::collections::BTreeSet;
use std::path::Path;

#[derive(Debug, Clone, Default, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Bucket {
    /// Treat global skills that are not in the bucket as drift (default: only listed).
    #[serde(default)]
    pub strict: bool,
    #[serde(default, rename = "skills")]
    pub entries: Vec<BucketEntry>,
}

#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct BucketEntry {
    pub source: String,
    #[serde(default)]
    pub names: Vec<String>,
    #[serde(default, rename = "ref")]
    pub git_ref: Option<String>,
    #[serde(default)]
    pub harnesses: Option<Vec<String>>,
    /// `false` = catalog entry kept for projects: `maga skills` neither installs nor requires it.
    /// Ignored in `project.toml`.
    #[serde(default = "yes")]
    pub global: bool,
}

fn yes() -> bool {
    true
}

fn safe_word(s: &str, extra: &[char]) -> bool {
    !s.is_empty()
        && !s.starts_with('-')
        && s.chars().all(|c| {
            c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.') || extra.contains(&c)
        })
}

/// A git address the `skills` CLI clones itself (`git@host:path`, `ssh://`, `https://`), for
/// hosts other than GitHub. Passwords are refused: these files get committed.
fn git_url_ok(s: &str) -> bool {
    if !s
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || "-_./:@~".contains(c))
    {
        return false;
    }
    let (authority, path) = if let Some(rest) = s
        .strip_prefix("https://")
        .or_else(|| s.strip_prefix("ssh://"))
    {
        match rest.split_once('/') {
            Some(parts) => parts,
            None => return false,
        }
    } else {
        match s.split_once(':') {
            Some((a, p)) if a.contains('@') => (a, p),
            _ => return false,
        }
    };
    let (user, host) = authority.rsplit_once('@').unwrap_or(("", authority));
    // A leading `-` would be read as an option by git or ssh.
    let plain = |v: &str| !v.starts_with('-') && !v.contains(['@', '/']);
    !host.is_empty() && !path.is_empty() && plain(host) && plain(user) && !user.contains(':')
}

impl Bucket {
    pub fn parse(text: &str) -> Result<Self, String> {
        let bucket: Self = toml::from_str(text).map_err(|e| format!("Invalid skills.toml: {e}"))?;
        for entry in &bucket.entries {
            entry.validate()?;
        }
        Ok(bucket)
    }

    pub fn load(path: &Path) -> Result<Self, String> {
        let text = std::fs::read_to_string(path).map_err(|e| {
            format!(
                "Cannot read {}: {e} (create it with one [[skills]] table per source)",
                path.display()
            )
        })?;
        Self::parse(&text)
    }
}

impl BucketEntry {
    pub(crate) fn validate(&self) -> Result<(), String> {
        let bad =
            |what: &str, v: &str| format!("skills.toml: invalid {what} '{v}' in '{}'", self.source);
        let repo_ok = self
            .source
            .split_once('/')
            .is_some_and(|(o, r)| safe_word(o, &[]) && safe_word(r, &[]) && o != ".." && r != "..");
        if !repo_ok && !git_url_ok(&self.source) {
            return Err(bad(
                "source (expected owner/repo or a git URL)",
                &self.source,
            ));
        }
        if let Some(n) = self.names.iter().find(|n| !safe_word(n, &[])) {
            return Err(bad("skill name", n));
        }
        if let Some(r) = self.git_ref.as_deref().filter(|r| !safe_word(r, &['/'])) {
            return Err(bad("ref", r));
        }
        for key in self.harnesses.iter().flatten() {
            if parse_harness(key).is_none() {
                return Err(bad("harness", key));
            }
        }
        Ok(())
    }

    /// Whether `scope` must have this entry installed.
    fn required(&self, scope: SkillScope) -> bool {
        scope == SkillScope::Project || self.global
    }

    /// The entry as a `[[skills]]` table. Values are validated words, so plain quoting is safe.
    pub(crate) fn to_toml(&self) -> String {
        let mut out = format!("[[skills]]\nsource = \"{}\"\n", self.source);
        if !self.names.is_empty() {
            let names: Vec<String> = self.names.iter().map(|n| format!("\"{n}\"")).collect();
            out.push_str(&format!("names = [{}]\n", names.join(", ")));
        }
        if let Some(r) = &self.git_ref {
            out.push_str(&format!("ref = \"{r}\"\n"));
        }
        if !self.global {
            out.push_str("global = false\n");
        }
        out
    }

    /// Harnesses this entry targets: its own list, or every harness maga syncs.
    pub(crate) fn targets(&self, enabled: &[HarnessKind]) -> Vec<HarnessKind> {
        let wanted: Option<Vec<HarnessKind>> = self
            .harnesses
            .as_ref()
            .map(|keys| keys.iter().filter_map(|k| parse_harness(k)).collect());
        enabled
            .iter()
            .copied()
            .filter(|h| wanted.as_ref().is_none_or(|w| w.contains(h)))
            .collect()
    }

    pub(crate) fn selects(&self, skill: &InstalledSkill, scope: SkillScope) -> bool {
        // `path: null` = recorded in the lockfile but missing on disk, i.e. not installed.
        skill.path.is_some()
            && skill.scope() == scope
            && skill.source.as_deref() == Some(self.source.as_str())
            && (self.names.is_empty() || self.names.contains(&skill.name))
    }

    /// `source` or `source#ref`, as `skills add` accepts it.
    pub(crate) fn package(&self) -> String {
        match &self.git_ref {
            Some(r) => format!("{}#{r}", self.source),
            None => self.source.clone(),
        }
    }
}

pub(crate) fn parse_harness(key: &str) -> Option<HarnessKind> {
    let key = key.to_ascii_lowercase();
    HarnessKind::ALL.into_iter().find(|h| h.key() == key)
}

/// Differences between the bucket and the installed skills.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Report {
    /// Bucket skills not installed (`owner/repo:name`, or `owner/repo:*` for a whole repo).
    pub missing: Vec<String>,
    /// Installed bucket skills not linked for a wanted harness (`name@harness`).
    pub unlinked: Vec<String>,
    /// Installed bucket skills linked for a harness the entry does not want (`name@harness`).
    pub extra_links: Vec<String>,
    /// Bucket skills with a newer upstream commit.
    pub outdated: Vec<String>,
    /// Global skills with a recorded source that the bucket does not list (drift only if `strict`).
    pub unmanaged: Vec<String>,
    /// Catalog-only (`global = false`) skills found installed globally (never drift).
    pub catalog_installed: Vec<String>,
    /// Why the upstream check could not run, if it failed (not drift).
    pub outdated_error: Option<String>,
    pub strict: bool,
}

impl Report {
    pub fn is_drift(&self) -> bool {
        !(self.missing.is_empty()
            && self.unlinked.is_empty()
            && self.extra_links.is_empty()
            && self.outdated.is_empty()
            && (!self.strict || self.unmanaged.is_empty()))
    }

    /// Plain-text lines for the CLI.
    pub fn lines(&self) -> Vec<String> {
        let mut out = Vec::new();
        let mut group = |label: &str, items: &[String]| {
            if !items.is_empty() {
                out.push(format!("  {label}: {}", items.join(", ")));
            }
        };
        group("missing", &self.missing);
        group("not linked", &self.unlinked);
        group("linked but not wanted", &self.extra_links);
        group("outdated", &self.outdated);
        group(
            if self.strict {
                "extra"
            } else {
                "unmanaged (ignored)"
            },
            &self.unmanaged,
        );
        group(
            "installed globally but global = false (ignored)",
            &self.catalog_installed,
        );
        if let Some(e) = &self.outdated_error {
            out.push(format!("  upstream check skipped: {e}"));
        }
        out
    }
}

/// Pure comparison. `outdated` is the set of skill names the CLI says have updates.
pub fn compare(
    bucket: &Bucket,
    installed: &[InstalledSkill],
    enabled: &[HarnessKind],
    outdated: &BTreeSet<String>,
    scope: SkillScope,
) -> Report {
    let mut report = Report {
        strict: bucket.strict,
        ..Report::default()
    };
    let mut managed: BTreeSet<&str> = BTreeSet::new();
    for entry in bucket.entries.iter().filter(|e| e.required(scope)) {
        let targets = entry.targets(enabled);
        let matching: Vec<&InstalledSkill> = installed
            .iter()
            .filter(|s| entry.selects(s, scope))
            .collect();
        if entry.names.is_empty() {
            if matching.is_empty() {
                report.missing.push(format!("{}:*", entry.source));
            }
        } else {
            for name in entry
                .names
                .iter()
                .filter(|n| !matching.iter().any(|s| &s.name == *n))
            {
                report.missing.push(format!("{}:{name}", entry.source));
            }
        }
        for skill in matching {
            managed.insert(&skill.name);
            for kind in enabled {
                let wanted = targets.contains(kind);
                let linked = skill.enabled_for(*kind);
                let tag = format!("{}@{}", skill.name, kind.key());
                if wanted && !linked {
                    report.unlinked.push(tag);
                } else if !wanted && linked {
                    report.extra_links.push(tag);
                }
            }
            if entry.git_ref.is_none() && outdated.contains(&skill.name) {
                report.outdated.push(skill.name.clone());
            }
        }
    }
    for skill in installed
        .iter()
        .filter(|s| s.scope() == scope && s.source.is_some() && !managed.contains(s.name.as_str()))
    {
        let in_catalog = bucket
            .entries
            .iter()
            .any(|e| !e.required(scope) && e.selects(skill, scope));
        if in_catalog {
            report.catalog_installed.push(skill.name.clone());
        } else {
            report.unmanaged.push(skill.name.clone());
        }
    }
    report
}

/// Names the CLI reports as updatable: lines of `skills check` like `↑ name has an update`.
pub fn parse_check_output(raw: &str) -> BTreeSet<String> {
    skills::strip_ansi(raw)
        .lines()
        .filter_map(|l| {
            l.trim()
                .strip_prefix('↑')?
                .trim()
                .strip_suffix("has an update")
        })
        .map(|n| n.trim().to_string())
        .collect()
}

fn scope_flag(scope: SkillScope) -> &'static str {
    match scope {
        SkillScope::Global => "-g",
        SkillScope::Project => "-p",
    }
}

fn upstream_updates(cwd: &Path, scope: SkillScope) -> Result<BTreeSet<String>, String> {
    let (ok, stdout) = skills::run_skills_status(&["check".into(), scope_flag(scope).into()], cwd)?;
    let found = parse_check_output(&stdout);
    // `skills check` exits 1 both for "updates available" and for failures.
    if ok || !found.is_empty() || stdout.contains("can be updated") {
        Ok(found)
    } else {
        Err(skills::error_tail(&stdout))
    }
}

fn snapshot(
    bucket: &Bucket,
    enabled: &[HarnessKind],
    cwd: &Path,
    scope: SkillScope,
) -> Result<(Report, Vec<InstalledSkill>), String> {
    let installed = skills::list_installed(cwd)?;
    let any_unpinned_installed = bucket.entries.iter().any(|e| {
        e.required(scope) && e.git_ref.is_none() && installed.iter().any(|s| e.selects(s, scope))
    });
    let (updates, outdated_error) = if any_unpinned_installed {
        match upstream_updates(cwd, scope) {
            Ok(u) => (u, None),
            Err(e) => (BTreeSet::new(), Some(e)),
        }
    } else {
        (BTreeSet::new(), None)
    };
    let mut report = compare(bucket, &installed, enabled, &updates, scope);
    report.outdated_error = outdated_error;
    Ok((report, installed))
}

/// Read-only drift report.
pub fn check(
    bucket: &Bucket,
    enabled: &[HarnessKind],
    cwd: &Path,
    scope: SkillScope,
) -> Result<Report, String> {
    snapshot(bucket, enabled, cwd, scope).map(|(report, _)| report)
}

/// `skills add/remove` act on the project by default; only the global scope needs a flag.
fn global_flag(scope: SkillScope) -> Option<String> {
    (scope == SkillScope::Global).then(|| "-g".to_string())
}

/// CLI invocations that make the installed state match the bucket.
pub(crate) fn actions(
    bucket: &Bucket,
    installed: &[InstalledSkill],
    enabled: &[HarnessKind],
    scope: SkillScope,
) -> Vec<Vec<String>> {
    let mut out = Vec::new();
    for entry in bucket.entries.iter().filter(|e| e.required(scope)) {
        let targets = entry.targets(enabled);
        let matching: Vec<&InstalledSkill> = installed
            .iter()
            .filter(|s| entry.selects(s, scope))
            .collect();
        let missing = if entry.names.is_empty() {
            matching.is_empty()
        } else {
            entry
                .names
                .iter()
                .any(|n| !matching.iter().any(|s| &s.name == n))
        };
        let unlinked = matching
            .iter()
            .any(|s| targets.iter().any(|k| !s.enabled_for(*k)));
        if (missing || unlinked) && !targets.is_empty() {
            let mut args = vec!["add".to_string(), entry.package()];
            args.extend(global_flag(scope));
            args.push("-y".into());
            let names: Vec<&str> = if entry.names.is_empty() {
                vec!["*"]
            } else {
                entry.names.iter().map(String::as_str).collect()
            };
            for n in names {
                args.extend(["-s".into(), n.to_string()]);
            }
            for k in &targets {
                args.extend(["-a".into(), agent_id(*k).into()]);
            }
            out.push(args);
        }
        for skill in matching {
            for kind in enabled
                .iter()
                .filter(|k| !targets.contains(k) && skill.enabled_for(**k))
            {
                let mut args = vec!["remove".to_string(), "-s".into(), skill.name.clone()];
                args.extend(global_flag(scope));
                args.extend(["-y".into(), "-a".into(), agent_id(*kind).into()]);
                out.push(args);
            }
        }
    }
    out
}

/// Saves `entry` in skills.toml with `global = false`, appending so the file's comments and
/// layout stay. `Ok(false)` if its source is already listed.
pub fn save_to_catalog(path: &Path, entry: &BucketEntry) -> Result<bool, String> {
    if in_catalog(path, &entry.source)? {
        return Ok(false);
    }
    let mut saved = entry.clone();
    saved.global = false;
    let text = appended(&std::fs::read_to_string(path).unwrap_or_default(), &saved);
    Bucket::parse(&text)?;
    crate::domain::storage::write_atomic_with_backup(path, &text)?;
    Ok(true)
}

/// Whether skills.toml already lists `source` (a missing file lists nothing).
pub fn in_catalog(path: &Path, source: &str) -> Result<bool, String> {
    Ok(path.exists()
        && Bucket::load(path)?
            .entries
            .iter()
            .any(|e| e.source == source))
}

/// `text` with `entry` added as a last table.
pub(crate) fn appended(text: &str, entry: &BucketEntry) -> String {
    let mut out = text.to_string();
    if !out.is_empty() {
        if !out.ends_with('\n') {
            out.push('\n');
        }
        out.push('\n');
    }
    out.push_str(&entry.to_toml());
    out
}

#[derive(Debug)]
pub struct SyncOutcome {
    /// `skills` CLI invocations that ran, as a command line without the launcher.
    pub applied: Vec<String>,
    pub report: Report,
}

/// Makes the harness skill dirs match the bucket (through the CLI), optionally moving unpinned
/// bucket skills to their newest upstream commit first. Skills outside the bucket are never
/// removed.
pub fn sync(
    bucket: &Bucket,
    enabled: &[HarnessKind],
    cwd: &Path,
    update: bool,
    scope: SkillScope,
) -> Result<SyncOutcome, String> {
    let (mut before, mut installed) = snapshot(bucket, enabled, cwd, scope)?;
    let mut applied = Vec::new();
    let mut ran = false;
    // Fresh clone of a project: restore the committed lock first so versions stay reproducible.
    if scope == SkillScope::Project
        && !before.missing.is_empty()
        && cwd.join("skills-lock.json").is_file()
    {
        skills::run_skills(&["install".to_string()], cwd)?;
        applied.push("skills install".to_string());
        ran = true;
        (before, installed) = snapshot(bucket, enabled, cwd, scope)?;
    }
    let mut calls: Vec<Vec<String>> = Vec::new();
    if update && !before.outdated.is_empty() {
        let mut args = vec!["update".to_string()];
        args.extend(before.outdated.iter().cloned());
        args.extend([scope_flag(scope).into(), "-y".into()]);
        calls.push(args);
    }
    calls.extend(actions(bucket, &installed, enabled, scope));
    for args in &calls {
        skills::run_skills(args, cwd)?;
        applied.push(format!("skills {}", args.join(" ")));
    }
    let report = if calls.is_empty() && !ran {
        before
    } else {
        check(bucket, enabled, cwd, scope)?
    };
    Ok(SyncOutcome { applied, report })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn installed(name: &str, source: &str, agents: &[&str]) -> InstalledSkill {
        InstalledSkill {
            name: name.into(),
            path: Some("p".into()),
            scope: "global".into(),
            agents: agents.iter().map(|a| a.to_string()).collect(),
            source: Some(source.into()),
        }
    }

    const BOTH: [HarnessKind; 2] = [HarnessKind::Claude, HarnessKind::Grok];

    #[test]
    fn parses_and_rejects_unsafe_values() {
        let ok = Bucket::parse(
            "[[skills]]\nsource='o/r'\nnames=['a']\nref='v1.2'\nharnesses=['Claude']\n",
        )
        .unwrap();
        assert_eq!(ok.entries[0].git_ref.as_deref(), Some("v1.2"));
        for bad in [
            "[[skills]]\nsource='http://x/y'\n",
            "[[skills]]\nsource='o/r'\nnames=['--all']\n",
            "[[skills]]\nsource='o/r'\nref='-x'\n",
            "[[skills]]\nsource='o/r'\nharnesses=['vim']\n",
            "[[skills]]\nsource='o/r'\nbogus=1\n",
        ] {
            assert!(Bucket::parse(bad).is_err(), "{bad}");
        }
        assert!(Bucket::parse("").unwrap().entries.is_empty());
    }

    #[test]
    fn compare_reports_missing_unlinked_extra_outdated_and_unmanaged() {
        let bucket = Bucket::parse(
            "[[skills]]\nsource='o/r'\nnames=['a','b']\n\
             [[skills]]\nsource='p/q'\nharnesses=['claude']\n",
        )
        .unwrap();
        let skills = vec![
            installed("a", "o/r", &["Claude Code"]),
            installed("c", "p/q", &["Claude Code", "Grok Build"]),
            installed("z", "x/y", &["Claude Code"]),
        ];
        let outdated: BTreeSet<String> = ["a".to_string()].into();
        let r = compare(&bucket, &skills, &BOTH, &outdated, SkillScope::Global);
        assert_eq!(r.missing, ["o/r:b"]);
        assert_eq!(r.unlinked, ["a@grok"]);
        assert_eq!(r.extra_links, ["c@grok"]);
        assert_eq!(r.outdated, ["a"]);
        assert_eq!(r.unmanaged, ["z"]);
        assert!(r.is_drift());
        let ok = compare(
            &Bucket::default(),
            &skills,
            &BOTH,
            &BTreeSet::new(),
            SkillScope::Global,
        );
        assert!(
            !ok.is_drift(),
            "unmanaged skills are not drift unless strict"
        );
        let strict = Bucket {
            strict: true,
            ..Bucket::default()
        };
        assert!(
            compare(
                &strict,
                &skills,
                &BOTH,
                &BTreeSet::new(),
                SkillScope::Global,
            )
            .is_drift()
        );
    }

    #[test]
    fn pinned_entries_are_never_outdated() {
        let bucket = Bucket::parse("[[skills]]\nsource='o/r'\nref='abc123'\n").unwrap();
        let skills = vec![installed("a", "o/r", &["Claude Code", "Grok Build"])];
        let outdated: BTreeSet<String> = ["a".to_string()].into();
        assert!(!compare(&bucket, &skills, &BOTH, &outdated, SkillScope::Global).is_drift());
    }

    #[test]
    fn actions_install_link_and_unlink_through_the_cli() {
        let bucket = Bucket::parse(
            "[[skills]]\nsource='o/r'\nnames=['a']\nref='main'\n\
             [[skills]]\nsource='p/q'\nharnesses=['claude']\n",
        )
        .unwrap();
        let skills = vec![installed("c", "p/q", &["Claude Code", "Grok Build"])];
        let calls = actions(&bucket, &skills, &BOTH, SkillScope::Global);
        assert_eq!(
            calls[0],
            [
                "add",
                "o/r#main",
                "-g",
                "-y",
                "-s",
                "a",
                "-a",
                "claude-code",
                "-a",
                "grok"
            ]
        );
        assert_eq!(calls[1], ["remove", "-s", "c", "-g", "-y", "-a", "grok"]);
        assert_eq!(calls.len(), 2);
    }

    #[test]
    fn non_global_entries_are_a_catalog_reported_but_never_installed_or_removed() {
        let bucket = Bucket::parse(
            "strict=true\n[[skills]]\nsource='o/r'\nglobal=false\nharnesses=['claude']\n\
             [[skills]]\nsource='p/q'\nglobal=false\n",
        )
        .unwrap();
        let skills = vec![installed("a", "o/r", &["Claude Code", "Grok Build"])];
        let r = compare(
            &bucket,
            &skills,
            &BOTH,
            &BTreeSet::new(),
            SkillScope::Global,
        );
        assert_eq!(r.catalog_installed, ["a"]);
        assert!(!r.is_drift(), "{r:?}");
        assert!(actions(&bucket, &skills, &BOTH, SkillScope::Global).is_empty());
    }

    #[test]
    fn parses_check_output() {
        let raw = "Checking...\n\u{1b}[2m↑ impeccable has an update\u{1b}[0m\n↑ dbhub has an update\n\n2 skill(s) can be updated\n";
        let names = parse_check_output(raw);
        assert_eq!(
            names.into_iter().collect::<Vec<_>>(),
            ["dbhub", "impeccable"]
        );
    }
}
