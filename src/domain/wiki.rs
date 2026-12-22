//! LLM wikis: markdown vaults (e.g. an Obsidian repo) that `qmd` indexes so agents can search
//! them. `~/.config/maga/wikis.toml` lists them; maga checks them without side effects and, on
//! request, pulls, registers the qmd collection, re-indexes and embeds. An entry with a `path` is
//! the user's vault: maga never clones into a location it chose itself and `clone` only runs when
//! asked. An entry with only a `remote` is a cache-managed reference repository: maga clones it
//! under the refs cache dir, keeps it current on `sync` and leaves it out of unscoped qmd queries.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::SystemTime;

use serde::{Deserialize, Serialize};

use crate::domain::doctor::which;
use crate::domain::refs::{
    RefRepoEntry, RefsRegistry, clone_or_update_ref, current_branch, repo_info, same_repo,
    set_clone_url, switch_clone_branch,
};
use crate::domain::skills::strip_ansi;
use crate::domain::storage::StoragePaths;

const QMD_INSTALL: &str = "bun add -g @tobilu/qmd";
const MASK: &str = "**/*.md";

/// `wikis.toml` lives next to the legacy `refs.toml`.
pub fn wikis_path(paths: &StoragePaths) -> PathBuf {
    paths.refs_toml.with_file_name("wikis.toml")
}

/// Folds the legacy `refs.toml` into `wikis.toml` and retires it as `refs.toml.bak`. A ref
/// becomes a cache-managed entry (`url` is the `remote`); one with a custom `path` becomes a vault
/// entry at that path covering the whole repository. A wiki with the same name wins. Idempotent:
/// once `refs.toml` is renamed there is nothing left to do.
pub fn migrate_refs(paths: &StoragePaths) -> Result<(), String> {
    let legacy = &paths.refs_toml;
    let Ok(text) = fs::read_to_string(legacy) else {
        return Ok(());
    };
    let refs = RefsRegistry::from_toml(&text)
        .map_err(|e| format!("Failed to parse {}: {e}", legacy.display()))?;
    if refs.refs.is_empty() {
        return Ok(());
    }
    let file = wikis_path(paths);
    let mut registry = WikisRegistry::load(&file)?;
    for (name, r) in refs.refs {
        let entry = WikiEntry {
            content_dir: r.path.is_some().then(|| ".".to_string()),
            path: r.path,
            remote: Some(r.url),
            description: r.description,
            branch: r.branch,
            ..WikiEntry::default()
        };
        // An existing wiki of that name is kept as is.
        let _ = registry.add(&name, entry);
    }
    registry.save(&file)?;
    let bak = legacy.with_file_name("refs.toml.bak");
    let _ = fs::remove_file(&bak);
    fs::rename(legacy, &bak).map_err(|e| format!("Failed to retire {}: {e}", legacy.display()))
}

/// Names registered in `wikis.toml` (after the legacy refs migration).
pub fn registered_names(
    paths: &StoragePaths,
) -> Result<std::collections::BTreeSet<String>, String> {
    Ok(load_registry(paths)?.wikis.into_keys().collect())
}

/// The registry as every command sees it: legacy refs migrated, cache-managed entries resolved.
pub fn load_registry(paths: &StoragePaths) -> Result<WikisRegistry, String> {
    migrate_refs(paths)?;
    let mut registry = WikisRegistry::load(&wikis_path(paths))?;
    registry.resolve_cache(&paths.refs_cache_dir);
    Ok(registry)
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct WikiEntry {
    /// Local clone (`~/` allowed), chosen by the user. Without it the entry is a cache-managed
    /// reference repository cloned from `remote` under the refs cache dir.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    /// Git URL: what `maga wiki clone` clones for a vault, and what a cache-managed entry tracks.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remote: Option<String>,
    /// What the repository is, shown in the Refs tab.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// Folder with the notes, relative to the root (default `content`; the whole repository for
    /// a cache-managed entry).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub content_dir: Option<String>,
    /// qmd collection name (default: the wiki name).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub collection: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    /// Glob of the files qmd indexes, applied when the collection is first registered
    /// (default `**/*.md`; use `**/*.{md,mdx}` for documentation sites written in MDX).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mask: Option<String>,
    /// Generate embeddings after indexing (default true).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub embed: Option<bool>,
    /// Where a cache-managed entry lives (`<refs cache>/<name>`); filled in by
    /// [`WikisRegistry::resolve_cache`], never stored.
    #[serde(skip)]
    pub cache_dir: Option<PathBuf>,
}

impl WikiEntry {
    /// No `path`: maga owns the clone.
    pub fn is_cache_managed(&self) -> bool {
        self.path.is_none()
    }

    pub fn root(&self) -> PathBuf {
        let Some(path) = &self.path else {
            return self.cache_dir.clone().unwrap_or_default();
        };
        if (path.starts_with("~/") || path.starts_with("~\\"))
            && let Ok(home) = crate::domain::guidelines::home_dir()
        {
            return home.join(&path[2..]);
        }
        PathBuf::from(path)
    }

    pub fn content_path(&self) -> PathBuf {
        let default = if self.is_cache_managed() {
            "."
        } else {
            "content"
        };
        match self.content_dir.as_deref().unwrap_or(default) {
            "." | "" => self.root(),
            dir => self.root().join(dir),
        }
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

/// Letters, digits, `-`, `_` and inner dots (`roots.io`); never a leading dot, the name is also
/// a folder in the refs cache.
fn safe_name(s: &str) -> bool {
    !s.is_empty()
        && !s.starts_with('.')
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
}

impl WikisRegistry {
    pub fn parse(text: &str) -> Result<Self, String> {
        let reg: Self = toml::from_str(text).map_err(|e| format!("Invalid wikis.toml: {e}"))?;
        for (name, entry) in &reg.wikis {
            if !safe_name(name) {
                return Err(format!(
                    "Invalid wiki name '{name}': use letters, digits, -, _ and ."
                ));
            }
            match (&entry.path, &entry.remote) {
                (Some(p), _) if p.trim().is_empty() => {
                    return Err(format!("wiki '{name}' has an empty path"));
                }
                (None, remote) if remote.as_deref().is_none_or(|r| r.trim().is_empty()) => {
                    return Err(format!("wiki '{name}' needs a `path` or a `remote`"));
                }
                _ => {}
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

    /// Points every cache-managed entry at `<cache_root>/<name>`.
    pub fn resolve_cache(&mut self, cache_root: &Path) {
        for (name, entry) in &mut self.wikis {
            if entry.is_cache_managed() {
                entry.cache_dir = Some(cache_root.join(name));
            }
        }
    }

    /// Registers a new wiki; refuses to replace an existing one.
    pub fn add(&mut self, name: &str, entry: WikiEntry) -> Result<(), String> {
        if !safe_name(name) {
            return Err(format!(
                "Invalid wiki name '{name}': use letters, digits, -, _ and ."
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

/// File extensions a mask selects: `**/*.md` -> [md], `**/*.{md,mdx}` -> [md, mdx].
fn mask_extensions(mask: &str) -> Vec<String> {
    let tail = mask.rsplit_once("*.").map_or(mask, |(_, t)| t);
    tail.trim_matches(['{', '}'])
        .split(',')
        .map(|e| e.trim().to_string())
        .filter(|e| !e.is_empty())
        .collect()
}

/// Modification times of the files matching `mask` under `dir` (hidden folders and
/// `node_modules` skipped).
fn scan_markdown(dir: &Path, mask: &str) -> Vec<SystemTime> {
    let extensions = mask_extensions(mask);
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
            } else if extensions.iter().any(|e| name.ends_with(&format!(".{e}")))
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
        let hint = if entry.is_cache_managed() {
            format!(" (`maga wiki sync {name}` clones it)")
        } else if entry.remote.is_some() {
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
    let files = scan_markdown(&content, entry.mask.as_deref().unwrap_or(MASK));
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
    let mut applied = Vec::new();
    let mut skipped = Vec::new();
    if entry.is_cache_managed() {
        update_cache_clone(name, entry, &root, &mut applied)?;
    }
    if !root.is_dir() {
        return Err(format!(
            "wiki '{name}': path {} does not exist",
            root.display()
        ));
    }
    if pull && !entry.is_cache_managed() {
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
            let mask = entry.mask.as_deref().unwrap_or(MASK);
            qmd(
                &root,
                &[
                    "collection",
                    "add",
                    &dir,
                    "--name",
                    &collection,
                    "--mask",
                    mask,
                ],
            )?;
            applied.push(format!(
                "qmd collection add {dir} --name {collection} --mask \"{mask}\""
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
    if entry.is_cache_managed() && exclude_from_default_queries(&root, &collection)? {
        applied.push(format!("qmd collection exclude {collection}"));
    }
    Ok(SyncOutcome {
        applied,
        skipped,
        report: check(name, entry),
    })
}

/// Clones or refreshes a cache-managed reference repository: follows the remote even when its
/// history was rewritten (shallow fetch + `reset --hard`) and honours `branch`.
fn update_cache_clone(
    name: &str,
    entry: &WikiEntry,
    root: &Path,
    applied: &mut Vec<String>,
) -> Result<(), String> {
    let remote = entry
        .remote
        .clone()
        .ok_or_else(|| format!("wiki '{name}' has no `remote` in wikis.toml"))?;
    if root.join(".git").exists() {
        // The cache is disposable: origin and branch follow wikis.toml.
        if let Some(info) = repo_info(root)
            && info.url.as_deref().is_some_and(|u| !same_repo(u, &remote))
        {
            set_clone_url(root, &remote)?;
            applied.push(format!("git remote set-url origin {remote}"));
        }
        if let Some(want) = entry.branch.as_deref()
            && current_branch(root).as_deref() != Some(want)
        {
            applied.push(switch_clone_branch(root, want)?);
        }
    }
    let repo = RefRepoEntry {
        url: remote,
        branch: entry.branch.clone(),
        description: None,
        path: None,
    };
    applied.push(clone_or_update_ref(name, &repo, root)?);
    Ok(())
}

/// Keeps a reference collection out of unscoped qmd queries (`includeByDefault: false`).
/// Returns whether it had to change anything.
fn exclude_from_default_queries(root: &Path, collection: &str) -> Result<bool, String> {
    let shown = qmd(root, &["collection", "show", collection])?;
    if strip_ansi(&shown)
        .lines()
        .any(|l| l.trim().strip_prefix("Include:").map(str::trim) == Some("no"))
    {
        return Ok(false);
    }
    qmd(root, &["collection", "exclude", collection])?;
    Ok(true)
}

/// `git clone` of `remote` into `path`; refuses a non-empty target. A cache-managed entry is
/// cloned (or refreshed) into the refs cache.
pub fn clone_wiki(name: &str, entry: &WikiEntry) -> Result<String, String> {
    if entry.is_cache_managed() {
        let mut applied = Vec::new();
        update_cache_clone(name, entry, &entry.root(), &mut applied)?;
        return Ok(applied.join("; "));
    }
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
    fn mask_extensions_reads_single_and_braced_masks() {
        assert_eq!(mask_extensions("**/*.md"), ["md"]);
        assert_eq!(mask_extensions("**/*.{md,mdx}"), ["md", "mdx"]);
    }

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
    fn an_entry_needs_a_path_or_a_remote_and_names_may_contain_dots() {
        let reg = WikisRegistry::parse(
            "[wikis.\"roots.io\"]\nremote = \"https://x/y.git\"\ndescription = \"d\"\n",
        )
        .unwrap();
        let entry = &reg.wikis["roots.io"];
        assert!(entry.is_cache_managed());
        assert_eq!(entry.content_path(), entry.root());
        assert!(WikisRegistry::parse("[wikis.a]\ndescription = \"d\"").is_err());
        assert!(WikisRegistry::parse("[wikis.\".hidden\"]\nremote = \"x\"").is_err());
        let mut reg = reg;
        reg.resolve_cache(Path::new("/cache"));
        assert_eq!(reg.wikis["roots.io"].root(), Path::new("/cache/roots.io"));
    }

    #[test]
    fn migration_imports_refs_without_overwriting_and_retires_the_file_once() {
        let dir = tempfile::tempdir().unwrap();
        let paths = StoragePaths::in_dir(dir.path());
        fs::write(wikis_path(&paths), "[wikis.react]\npath = \"/mine\"\n").unwrap();
        fs::write(
            &paths.refs_toml,
            "[refs.pangolin]\nurl = \"https://x/p.git\"\nbranch = \"main\"\ndescription = \"Docs\"\n\
             [refs.react]\nurl = \"https://x/r.git\"\n\
             [refs.custom]\nurl = \"https://x/c.git\"\npath = \"/somewhere/c\"\n",
        )
        .unwrap();

        let reg = load_registry(&paths).unwrap();
        assert!(!paths.refs_toml.exists());
        assert!(dir.path().join("refs.toml.bak").exists());
        let pangolin = &reg.wikis["pangolin"];
        assert!(pangolin.is_cache_managed());
        assert_eq!(pangolin.remote.as_deref(), Some("https://x/p.git"));
        assert_eq!(pangolin.branch.as_deref(), Some("main"));
        assert_eq!(pangolin.description.as_deref(), Some("Docs"));
        assert_eq!(pangolin.root(), dir.path().join("refs").join("pangolin"));
        // The existing wiki of the same name wins.
        assert_eq!(reg.wikis["react"].path.as_deref(), Some("/mine"));
        assert!(reg.wikis["react"].remote.is_none());
        // A custom location stays where it was, covering the whole repository.
        let custom = &reg.wikis["custom"];
        assert_eq!(custom.path.as_deref(), Some("/somewhere/c"));
        assert_eq!(custom.content_path(), Path::new("/somewhere/c"));

        // Idempotent: nothing left to import, nothing changes.
        let saved = fs::read_to_string(wikis_path(&paths)).unwrap();
        assert_eq!(load_registry(&paths).unwrap(), reg);
        assert_eq!(fs::read_to_string(wikis_path(&paths)).unwrap(), saved);
    }

    #[test]
    fn an_empty_refs_toml_is_left_alone() {
        let dir = tempfile::tempdir().unwrap();
        let paths = StoragePaths::in_dir(dir.path());
        fs::write(&paths.refs_toml, "# nothing yet\n").unwrap();
        migrate_refs(&paths).unwrap();
        assert!(paths.refs_toml.exists());
        assert!(!wikis_path(&paths).exists());
    }

    #[test]
    fn add_refuses_duplicates() {
        let mut reg = WikisRegistry::default();
        let entry = WikiEntry {
            path: Some("x".into()),
            ..WikiEntry::default()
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
