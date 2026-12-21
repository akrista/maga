//! LLM wikis: markdown vaults (e.g. an Obsidian repo) that `qmd` indexes so agents can search
//! them. `~/.config/maga/wikis.toml` lists them; maga checks them without side effects and, on
//! request, pulls, registers the qmd collection, re-indexes and embeds. maga never clones to a
//! location it chose itself: `path` is the user's, and `clone` only runs when asked.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::SystemTime;

use serde::{Deserialize, Serialize};

use crate::domain::doctor::which;
use crate::domain::refs::same_repo;
use crate::domain::skills::strip_ansi;
use crate::domain::storage::StoragePaths;

const QMD_INSTALL: &str = "bun add -g @tobilu/qmd";
const MASK: &str = "**/*.md";

/// `wikis.toml` lives next to `refs.toml`.
pub fn wikis_path(paths: &StoragePaths) -> PathBuf {
    paths.refs_toml.with_file_name("wikis.toml")
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WikiEntry {
    /// Local clone (`~/` allowed). Chosen by the user.
    pub path: String,
    /// Git URL, used only by `maga wiki clone`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remote: Option<String>,
    /// Folder with the notes, relative to `path` (default `content`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub content_dir: Option<String>,
    /// qmd collection name (default: the wiki name).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub collection: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    /// Generate embeddings after indexing (default true).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub embed: Option<bool>,
}

impl WikiEntry {
    pub fn root(&self) -> PathBuf {
        if (self.path.starts_with("~/") || self.path.starts_with("~\\"))
            && let Ok(home) = crate::domain::guidelines::home_dir()
        {
            return home.join(&self.path[2..]);
        }
        PathBuf::from(&self.path)
    }

    pub fn content_path(&self) -> PathBuf {
        self.root()
            .join(self.content_dir.as_deref().unwrap_or("content"))
    }

    pub fn collection_name(&self, name: &str) -> String {
        self.collection.clone().unwrap_or_else(|| name.to_string())
    }

    pub fn embeds(&self) -> bool {
        self.embed.unwrap_or(true)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct WikisRegistry {
    #[serde(default)]
    pub wikis: BTreeMap<String, WikiEntry>,
}

fn safe_name(s: &str) -> bool {
    !s.is_empty()
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

impl WikisRegistry {
    pub fn parse(text: &str) -> Result<Self, String> {
        let reg: Self = toml::from_str(text).map_err(|e| format!("Invalid wikis.toml: {e}"))?;
        for (name, entry) in &reg.wikis {
            if !safe_name(name) {
                return Err(format!(
                    "Invalid wiki name '{name}': use letters, digits, - and _"
                ));
            }
            if entry.path.trim().is_empty() {
                return Err(format!("wiki '{name}' has an empty path"));
            }
            if let Some(c) = &entry.collection
                && !safe_name(c)
            {
                return Err(format!("wiki '{name}': invalid collection '{c}'"));
            }
        }
        Ok(reg)
    }

    /// A missing file is an empty registry.
    pub fn load(path: &Path) -> Result<Self, String> {
        match fs::read_to_string(path) {
            Ok(text) => Self::parse(&text),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(e) => Err(format!("Cannot read {}: {e}", path.display())),
        }
    }

    pub fn save(&self, path: &Path) -> Result<(), String> {
        let text = toml::to_string_pretty(self).map_err(|e| e.to_string())?;
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)
                .map_err(|e| format!("Cannot create {}: {e}", parent.display()))?;
        }
        fs::write(path, text).map_err(|e| format!("Cannot write {}: {e}", path.display()))
    }

    /// Registers a new wiki; refuses to replace an existing one.
    pub fn add(&mut self, name: &str, entry: WikiEntry) -> Result<(), String> {
        if !safe_name(name) {
            return Err(format!(
                "Invalid wiki name '{name}': use letters, digits, - and _"
            ));
        }
        if self.wikis.contains_key(name) {
            return Err(format!("wiki '{name}' already exists in wikis.toml"));
        }
        self.wikis.insert(name.to_string(), entry);
        Ok(())
    }

    /// One wiki by name, or all of them.
    pub fn select(&self, name: Option<&str>) -> Result<Vec<(&String, &WikiEntry)>, String> {
        match name {
            Some(n) => self
                .wikis
                .get_key_value(n)
                .map(|kv| vec![kv])
                .ok_or_else(|| format!("no wiki named '{n}' in wikis.toml")),
            None => Ok(self.wikis.iter().collect()),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mark {
    Ok,
    /// Informational, never drift.
    Info,
    Warn,
    Fail,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Item {
    pub mark: Mark,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WikiReport {
    pub name: String,
    pub items: Vec<Item>,
}

impl WikiReport {
    fn new(name: &str) -> Self {
        Self {
            name: name.to_string(),
            items: Vec::new(),
        }
    }

    fn push(&mut self, mark: Mark, text: impl Into<String>) {
        self.items.push(Item {
            mark,
            text: text.into(),
        });
    }

    pub fn has_fail(&self) -> bool {
        self.items.iter().any(|i| i.mark == Mark::Fail)
    }

    pub fn is_drift(&self) -> bool {
        self.items
            .iter()
            .any(|i| matches!(i.mark, Mark::Warn | Mark::Fail))
    }

    pub fn lines(&self) -> Vec<String> {
        let mut out = vec![format!("\x1b[1m{}\x1b[0m", self.name)];
        out.extend(self.items.iter().map(|i| {
            let mark = match i.mark {
                Mark::Ok => "\x1b[1;32m✓\x1b[0m",
                Mark::Info => "\x1b[2m·\x1b[0m",
                Mark::Warn => "\x1b[1;33m!\x1b[0m",
                Mark::Fail => "\x1b[1;31m✗\x1b[0m",
            };
            format!("  {mark} {}", i.text)
        }));
        out
    }
}

/// Runs `program` and returns stdout, or the trimmed error output of a failed run.
fn run(program: &Path, args: &[&str], cwd: &Path) -> Result<String, String> {
    let out = Command::new(program)
        .args(args)
        .current_dir(cwd)
        .stdin(Stdio::null())
        .output()
        .map_err(|e| format!("cannot run {}: {e}", program.display()))?;
    if out.status.success() {
        Ok(String::from_utf8_lossy(&out.stdout).into_owned())
    } else {
        let text = format!(
            "{}\n{}",
            String::from_utf8_lossy(&out.stderr),
            String::from_utf8_lossy(&out.stdout)
        );
        let line = strip_ansi(&text)
            .lines()
            .map(str::trim)
            .find(|l| !l.is_empty())
            .unwrap_or("failed")
            .to_string();
        Err(format!("{} {}: {line}", program.display(), args.join(" ")))
    }
}

pub fn run_program(program: &Path, args: &[&str], cwd: &Path) -> Result<String, String> {
    run(program, args, cwd)
}

/// Whether `collection` shows up in `qmd collection list` (run with the given qmd).
pub fn collection_listed(qmd: &Path, root: &Path, collection: &str) -> Result<bool, String> {
    let list = run(qmd, &["collection", "list"], root)?;
    Ok(collection_block(&list, collection).is_some())
}

fn git(root: &Path, args: &[&str]) -> Result<String, String> {
    let git = which("git").ok_or("git not found on PATH")?;
    run(&git, args, root).map(|s| s.trim().to_string())
}

fn qmd(root: &Path, args: &[&str]) -> Result<String, String> {
    let qmd = which("qmd").ok_or_else(|| format!("qmd not found on PATH ({QMD_INSTALL})"))?;
    run(&qmd, args, root)
}

/// Lines of the block describing `collection` in `qmd collection list` / `qmd status`: the
/// header line mentions the name (`name (qmd://name/)`), the block is what is indented below.
fn collection_block(text: &str, collection: &str) -> Option<Vec<String>> {
    let text = strip_ansi(text);
    let mut lines = text.lines();
    let uri = format!("qmd://{collection}/");
    lines.find(|l| {
        !l.starts_with(char::is_whitespace)
            && (l.split_whitespace().next() == Some(collection) || l.contains(&uri))
    })?;
    Some(
        lines
            .take_while(|l| l.starts_with(char::is_whitespace) && !l.trim().is_empty())
            .map(|l| l.trim().to_string())
            .collect(),
    )
}

fn block_value<'a>(block: &'a [String], key: &str) -> Option<&'a str> {
    block
        .iter()
        .find_map(|l| l.strip_prefix(key))
        .map(str::trim)
}

/// Where qmd says a collection lives. `collection list` omits the path in current qmd
/// releases, so fall back to `collection show <name>`.
fn collection_path(root: &Path, collection: &str, block: &[String]) -> Option<String> {
    if let Some(p) = block_value(block, "Path:") {
        return Some(p.to_string());
    }
    let shown = qmd(root, &["collection", "show", collection]).ok()?;
    let lines: Vec<String> = shown.lines().map(|l| l.trim().to_string()).collect();
    block_value(&lines, "Path:").map(str::to_string)
}

fn first_number(s: &str) -> Option<usize> {
    s.split(|c: char| !c.is_ascii_digit())
        .find(|p| !p.is_empty())?
        .parse()
        .ok()
}

/// Documents `qmd status` says still need embedding (`Pending: 3 need embedding`).
fn pending_embeddings(status: &str) -> usize {
    strip_ansi(status)
        .lines()
        .find_map(|l| l.trim().strip_prefix("Pending:"))
        .and_then(first_number)
        .unwrap_or(0)
}

fn same_dir(a: &str, b: &Path) -> bool {
    let norm = |p: &Path| {
        let canon = fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
        let s = canon
            .to_string_lossy()
            .trim_start_matches(r"\\?\")
            .replace('\\', "/");
        let s = s.trim_end_matches('/').to_string();
        if cfg!(windows) { s.to_lowercase() } else { s }
    };
    norm(Path::new(a)) == norm(b)
}

/// Modification times of the `.md` files under `dir` (hidden folders and `node_modules` skipped).
fn scan_markdown(dir: &Path) -> Vec<SystemTime> {
    let mut found = Vec::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        let Ok(entries) = fs::read_dir(&d) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let name = entry.file_name().to_string_lossy().into_owned();
            let Ok(meta) = entry.metadata() else { continue };
            if meta.is_dir() {
                if !name.starts_with('.') && name != "node_modules" {
                    stack.push(path);
                }
            } else if name.ends_with(".md")
                && let Ok(modified) = meta.modified()
            {
                found.push(modified);
            }
        }
    }
    found
}

/// qmd's SQLite index (`INDEX_PATH`, else the XDG cache), when it exists.
fn qmd_index_mtime() -> Option<SystemTime> {
    let path = std::env::var_os("INDEX_PATH")
        .map(PathBuf::from)
        .or_else(|| {
            let cache = std::env::var_os("XDG_CACHE_HOME")
                .map(PathBuf::from)
                .or_else(|| {
                    crate::domain::guidelines::home_dir()
                        .ok()
                        .map(|h| h.join(".cache"))
                })?;
            Some(cache.join("qmd").join("index.sqlite"))
        })?;
    fs::metadata(path).ok()?.modified().ok()
}

fn git_checks(report: &mut WikiReport, entry: &WikiEntry, root: &Path) {
    if !root.join(".git").exists() {
        report.push(Mark::Fail, "not a git repository");
        return;
    }
    let branch = git(root, &["symbolic-ref", "--short", "-q", "HEAD"]).ok();
    match (&entry.branch, &branch) {
        (Some(want), Some(have)) if want != have => report.push(
            Mark::Warn,
            format!("on branch '{have}', wikis.toml wants '{want}'"),
        ),
        (_, Some(have)) => report.push(Mark::Ok, format!("branch {have}")),
        (_, None) => report.push(Mark::Info, "detached HEAD"),
    }
    let dirty = git(root, &["status", "--porcelain"]).map_or(0, |s| s.lines().count());
    if dirty > 0 {
        report.push(Mark::Info, format!("{dirty} uncommitted change(s)"));
    }
    match (
        git(root, &["remote", "get-url", "origin"]).ok(),
        &entry.remote,
    ) {
        (Some(actual), Some(want)) if !same_repo(&actual, want) => report.push(
            Mark::Warn,
            format!("origin is {actual}, wikis.toml says {want}"),
        ),
        (None, _) => report.push(Mark::Info, "no origin remote"),
        _ => {}
    }
    // Local view only: no fetch, so this is as of the last fetch.
    match git(
        root,
        &["rev-list", "--left-right", "--count", "HEAD...@{u}"],
    ) {
        Ok(counts) => {
            let mut n = counts
                .split_whitespace()
                .filter_map(|n| n.parse::<usize>().ok());
            let (ahead, behind) = (n.next().unwrap_or(0), n.next().unwrap_or(0));
            if behind > 0 {
                report.push(
                    Mark::Warn,
                    format!("behind upstream by {behind} commit(s) (as of the last fetch; `maga wiki sync --pull`)"),
                );
            }
            if ahead > 0 {
                report.push(
                    Mark::Info,
                    format!("ahead of upstream by {ahead} commit(s)"),
                );
            }
            if ahead == 0 && behind == 0 {
                report.push(Mark::Ok, "up to date with upstream (as of the last fetch)");
            }
        }
        Err(_) => report.push(Mark::Info, "no upstream branch to compare with"),
    }
}

fn qmd_checks(
    report: &mut WikiReport,
    name: &str,
    entry: &WikiEntry,
    root: &Path,
    files: &[SystemTime],
) {
    if which("qmd").is_none() {
        report.push(Mark::Fail, format!("qmd not installed ({QMD_INSTALL})"));
        return;
    }
    let collection = entry.collection_name(name);
    let list = match qmd(root, &["collection", "list"]) {
        Ok(list) => list,
        Err(e) => {
            report.push(Mark::Fail, e);
            return;
        }
    };
    let status = qmd(root, &["status"]).unwrap_or_default();
    let Some(block) = collection_block(&list, &collection) else {
        report.push(
            Mark::Warn,
            format!("collection '{collection}' not registered in qmd (`maga wiki sync` adds it)"),
        );
        return;
    };
    let registered = collection_block(&status, &collection);
    let path = collection_path(root, &collection, &block).or_else(|| {
        registered
            .as_deref()
            .and_then(|b| block_value(b, "Path:"))
            .map(str::to_string)
    });
    let expected = entry.content_path();
    match path.as_deref() {
        Some(p) if !same_dir(p, &expected) => {
            report.push(
                Mark::Fail,
                format!(
                    "collection '{collection}' points at {p}, expected {} (`qmd collection remove {collection}`, then sync)",
                    expected.display()
                ),
            );
            return;
        }
        Some(_) => report.push(Mark::Ok, format!("collection '{collection}' registered")),
        None => report.push(
            Mark::Ok,
            format!("collection '{collection}' registered (qmd did not report its path)"),
        ),
    }
    let indexed = block_value(&block, "Files:").and_then(first_number);
    let newer = qmd_index_mtime().map_or(0, |index| files.iter().filter(|m| **m > index).count());
    if newer > 0 || indexed.is_some_and(|n| n != files.len()) {
        report.push(
            Mark::Warn,
            format!(
                "index is stale: {} file(s) on disk, {} indexed, {newer} changed since the last update (`maga wiki sync`)",
                files.len(),
                indexed.map_or("?".to_string(), |n| n.to_string()),
            ),
        );
    } else {
        report.push(
            Mark::Ok,
            format!("index up to date ({} files)", files.len()),
        );
    }
    let pending = pending_embeddings(&status);
    if entry.embeds() && pending > 0 {
        report.push(
            Mark::Warn,
            format!("{pending} document(s) need embedding (`maga wiki sync`)"),
        );
    }
}

/// Read-only report on one wiki.
pub fn check(name: &str, entry: &WikiEntry) -> WikiReport {
    let mut report = WikiReport::new(name);
    let root = entry.root();
    if !root.is_dir() {
        let hint = if entry.remote.is_some() {
            format!(" (`maga wiki clone {name}`)")
        } else {
            String::new()
        };
        report.push(
            Mark::Fail,
            format!("path {} does not exist{hint}", root.display()),
        );
        return report;
    }
    report.push(Mark::Ok, format!("path {}", root.display()));
    git_checks(&mut report, entry, &root);
    let content = entry.content_path();
    if !content.is_dir() {
        report.push(
            Mark::Fail,
            format!("content dir {} does not exist", content.display()),
        );
        return report;
    }
    let files = scan_markdown(&content);
    qmd_checks(&mut report, name, entry, &root, &files);
    report
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SyncOutcome {
    /// Commands that ran, in order.
    pub applied: Vec<String>,
    /// Things skipped on purpose (dirty tree, no upstream).
    pub skipped: Vec<String>,
    pub report: WikiReport,
}

/// Optionally pulls (fast-forward only, clean tree only), registers the collection if missing,
/// re-indexes and embeds what is pending. Never touches the notes themselves.
pub fn sync(name: &str, entry: &WikiEntry, pull: bool) -> Result<SyncOutcome, String> {
    let root = entry.root();
    if !root.is_dir() {
        return Err(format!(
            "wiki '{name}': path {} does not exist",
            root.display()
        ));
    }
    let mut applied = Vec::new();
    let mut skipped = Vec::new();
    if pull {
        if !root.join(".git").exists() {
            return Err(format!(
                "wiki '{name}': {} is not a git repository",
                root.display()
            ));
        }
        if !git(&root, &["status", "--porcelain"])?.is_empty() {
            skipped.push("pull skipped: the working tree has uncommitted changes".to_string());
        } else if git(&root, &["rev-parse", "--abbrev-ref", "@{u}"]).is_err() {
            skipped.push("pull skipped: the branch has no upstream".to_string());
        } else {
            git(&root, &["pull", "--ff-only"])?;
            applied.push("git pull --ff-only".to_string());
        }
    }
    let content = entry.content_path();
    if !content.is_dir() {
        return Err(format!(
            "wiki '{name}': content dir {} does not exist",
            content.display()
        ));
    }
    let collection = entry.collection_name(name);
    let list = qmd(&root, &["collection", "list"])?;
    match collection_block(&list, &collection) {
        None => {
            let dir = content.to_string_lossy().into_owned();
            qmd(
                &root,
                &[
                    "collection",
                    "add",
                    &dir,
                    "--name",
                    &collection,
                    "--mask",
                    MASK,
                ],
            )?;
            applied.push(format!(
                "qmd collection add {dir} --name {collection} --mask \"{MASK}\""
            ));
        }
        Some(block) => {
            if let Some(p) = collection_path(&root, &collection, &block)
                && !same_dir(&p, &content)
            {
                return Err(format!(
                    "wiki '{name}': collection '{collection}' points at {p}, not {}; run `qmd collection remove {collection}` and sync again",
                    content.display()
                ));
            }
        }
    }
    qmd(&root, &["update"])?;
    applied.push("qmd update".to_string());
    if entry.embeds() && pending_embeddings(&qmd(&root, &["status"])?) > 0 {
        qmd(&root, &["embed"])?;
        applied.push("qmd embed".to_string());
    }
    Ok(SyncOutcome {
        applied,
        skipped,
        report: check(name, entry),
    })
}

/// `git clone` of `remote` into `path`; refuses a non-empty target.
pub fn clone_wiki(name: &str, entry: &WikiEntry) -> Result<String, String> {
    let remote = entry
        .remote
        .as_deref()
        .ok_or_else(|| format!("wiki '{name}' has no `remote` in wikis.toml"))?;
    let root = entry.root();
    if root.exists() && fs::read_dir(&root).map_or(true, |mut d| d.next().is_some()) {
        return Err(format!(
            "{} already exists and is not empty",
            root.display()
        ));
    }
    if let Some(parent) = root.parent() {
        fs::create_dir_all(parent)
            .map_err(|e| format!("Cannot create {}: {e}", parent.display()))?;
    }
    let target = root.to_string_lossy().into_owned();
    let mut args = vec!["clone"];
    if let Some(branch) = entry.branch.as_deref() {
        args.extend(["--branch", branch]);
    }
    args.extend([remote, &target]);
    let cwd = root.parent().unwrap_or(Path::new("."));
    git(cwd, &args)?;
    Ok(format!("Cloned '{name}' into {}", root.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    const LIST: &str = "Collections (2):\n\nrockery (qmd://rockery/)\n  Pattern:  **/*.md\n  Files:    12\n  Path:     /v/content\n\nother (qmd://other/)\n  Files:    3\n";

    #[test]
    fn registry_roundtrips_and_validates() {
        let reg = WikisRegistry::parse(
            "[wikis.rockery]\npath = \"~/vault\"\nremote = \"https://x/y.git\"\nembed = false\n",
        )
        .unwrap();
        let entry = &reg.wikis["rockery"];
        assert!(!entry.embeds());
        assert_eq!(entry.collection_name("rockery"), "rockery");
        assert!(entry.content_path().ends_with("content"));
        assert_eq!(
            WikisRegistry::parse(&toml::to_string_pretty(&reg).unwrap()).unwrap(),
            reg
        );
        assert!(WikisRegistry::parse("[wikis.\"bad name\"]\npath = \"x\"").is_err());
        assert!(WikisRegistry::parse("[wikis.a]\npath = \"x\"\ncollection = \"a b\"").is_err());
    }

    #[test]
    fn add_refuses_duplicates() {
        let mut reg = WikisRegistry::default();
        let entry = WikiEntry {
            path: "x".into(),
            remote: None,
            content_dir: None,
            collection: None,
            branch: None,
            embed: None,
        };
        reg.add("a", entry.clone()).unwrap();
        assert!(reg.add("a", entry).is_err());
        assert!(reg.select(Some("nope")).is_err());
        assert_eq!(reg.select(None).unwrap().len(), 1);
    }

    #[test]
    fn collection_blocks_and_status_are_parsed() {
        let block = collection_block(LIST, "rockery").unwrap();
        assert_eq!(
            block_value(&block, "Files:").and_then(first_number),
            Some(12)
        );
        assert_eq!(block_value(&block, "Path:"), Some("/v/content"));
        assert_eq!(collection_block(LIST, "other").unwrap().len(), 1);
        assert!(collection_block(LIST, "missing").is_none());
        assert_eq!(
            pending_embeddings("Documents\n  Pending:  4 need embedding\n"),
            4
        );
        assert_eq!(pending_embeddings("Documents\n  Total: 4\n"), 0);
    }

    #[test]
    fn same_dir_ignores_separators_and_trailing_slash() {
        assert!(same_dir("/a/b/", Path::new("/a/b")));
        assert!(!same_dir("/a/b", Path::new("/a/c")));
    }
}
