//! Project scope: a committed `.maga/project.toml` declares which skills a repository needs
//! (installed through the `skills` CLI's project scope, which owns `skills-lock.json`) and which
//! of the globally registered MCP servers it uses (written to each harness's project-level
//! config). The only global file touched is `~/.claude.json` (Claude Code's per-project state).
//!
//! ```toml
//! profile = "work"                 # optional: a set from profiles.toml (`mcps`, `skills`)
//!
//! [mcps]
//! include = ["context7", "db-*"]   # names or globs from the global registry (mcp.toml)
//! exclude = ["spotify"]            # also turned off here where the harness supports it
//!
//! [harnesses]
//! grok = false                     # opt a harness out of this project
//!
//! [[skills]]                       # same shape as the global skills.toml entries
//! source = "owner/repo"
//! names = ["a-skill"]
//! ref = "v1.2"
//!
//! [servers.tracker]                # optional: for teammates whose catalog lacks it (mcp.toml shape)
//! transport = "stdio"
//! command = "tracker-mcp"
//! env = { TRACKER_TOKEN = "${TRACKER_TOKEN}" }
//! ```
//!
//! An optional, git-ignored `.maga/project.local.toml` (`[mcps]`, `[plugins]`, `[harnesses]`) holds
//! personal overrides that win over `project.toml`.
//!
//! A cloned repository is untrusted input and a server definition can run any command, so a
//! definition only reaches the user's catalog through [`add_missing_servers`] with an explicit yes.
//!
//! Generated MCP files contain references only: a server that references `${VAR}` secrets is
//! always written as a `maga exec <name>` stub (regardless of `secrets_via_exec`), because project
//! files sit inside a repository. They are added to the project's `.gitignore`; `project.toml`
//! and `skills-lock.json` are meant to be committed.

use crate::domain::model::{
    HarnessKind, McpRegistry, McpServerConfig, ProfilesConfig, ProjectPolicy, Transport,
    normalize_mcp_server_name, pattern_matches, validate_mcp_server_name,
};
use crate::domain::plugins::HarnessPlugin;
use crate::domain::secrets::{exec_stub, is_exec_stub_value, uses_exec};
use crate::domain::skills::{self, SkillScope};
use crate::domain::skills_bucket::{self, Bucket, BucketEntry, Report, parse_harness};
use crate::domain::storage::write_atomic_with_backup;
use serde::Deserialize;
use serde_json::{Map, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

pub const PROJECT_FILE: &str = ".maga/project.toml";
pub const LOCAL_FILE: &str = ".maga/project.local.toml";

#[derive(Debug, Clone, Default, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ProjectConfig {
    #[serde(default)]
    pub profile: Option<String>,
    #[serde(default)]
    pub mcps: Selection,
    /// Installed plugins to turn on or off here (Claude Code and Copilot CLI only).
    #[serde(default)]
    pub plugins: Selection,
    /// `harness key -> false` opts that harness out of this project (MCP files and skills).
    #[serde(default)]
    pub harnesses: BTreeMap<String, bool>,
    #[serde(default)]
    pub skills: Vec<BucketEntry>,
    /// Names of the wikis (`wikis.toml`) worth searching in this project. A hint for agents:
    /// `check` only reports names that are not registered, `sync` ignores it.
    #[serde(default)]
    pub wikis: Vec<String>,
    /// Definitions of servers a user's catalog may lack. Never used directly: the catalog wins.
    #[serde(default)]
    pub servers: BTreeMap<String, McpServerConfig>,
    /// `project.local.toml`; its harness switches are already merged into `harnesses`.
    #[serde(skip)]
    pub local: LocalConfig,
}

/// Personal overrides from `.maga/project.local.toml`.
#[derive(Debug, Clone, Default, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct LocalConfig {
    #[serde(default)]
    pub mcps: Selection,
    #[serde(default)]
    pub plugins: Selection,
    #[serde(default)]
    pub harnesses: BTreeMap<String, bool>,
}

#[derive(Debug, Clone, Default, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Selection {
    #[serde(default)]
    pub include: Vec<String>,
    #[serde(default)]
    pub exclude: Vec<String>,
}

impl ProjectConfig {
    pub fn parse(text: &str) -> Result<Self, String> {
        let mut cfg: Self =
            toml::from_str(text).map_err(|e| format!("Invalid project.toml: {e}"))?;
        check_harness_keys(&cfg.harnesses, "project.toml")?;
        for (name, server) in &mut cfg.servers {
            server.unwrap_windows_shim();
            check_definition(name, server)?;
        }
        for entry in &cfg.skills {
            entry
                .validate()
                .map_err(|e| e.replace("skills.toml", "project.toml"))?;
        }
        Ok(cfg)
    }

    pub fn load(root: &Path) -> Result<Self, String> {
        let file = root.join(PROJECT_FILE);
        let text = std::fs::read_to_string(&file)
            .map_err(|e| format!("Cannot read {}: {e}", file.display()))?;
        let mut cfg = Self::parse(&text)?;
        cfg.load_local(root)?;
        Ok(cfg)
    }

    fn load_local(&mut self, root: &Path) -> Result<(), String> {
        let file = root.join(LOCAL_FILE);
        match std::fs::read_to_string(&file) {
            Ok(text) => self.apply_local(&text),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(format!("Cannot read {}: {e}", file.display())),
        }
    }

    pub fn apply_local(&mut self, text: &str) -> Result<(), String> {
        let local: LocalConfig =
            toml::from_str(text).map_err(|e| format!("Invalid project.local.toml: {e}"))?;
        check_harness_keys(&local.harnesses, "project.local.toml")?;
        self.harnesses.extend(local.harnesses.clone());
        self.local = local;
        Ok(())
    }
}

fn check_harness_keys(harnesses: &BTreeMap<String, bool>, file: &str) -> Result<(), String> {
    match harnesses.keys().find(|k| parse_harness(k).is_none()) {
        Some(key) => Err(format!("{file}: unknown harness '{key}' in [harnesses]")),
        None => Ok(()),
    }
}

// ---------------------------------------------------------------------------------------------
// Server definitions
// ---------------------------------------------------------------------------------------------

/// Whether `value` is only `${VAR}` / `$VAR` references, optionally after an auth scheme.
fn only_references(value: &str) -> bool {
    let mut rest = ["Bearer ", "Basic ", "Token "]
        .iter()
        .find_map(|scheme| value.strip_prefix(scheme))
        .unwrap_or(value);
    let in_name = |c: char| c.is_ascii_alphanumeric() || c == '_';
    loop {
        let Some(after) = rest.strip_prefix('$') else {
            return false;
        };
        let (name, tail) = match after.strip_prefix('{') {
            Some(braced) => match braced.split_once('}') {
                Some(parts) => parts,
                None => return false,
            },
            None => after.split_at(after.find(|c| !in_name(c)).unwrap_or(after.len())),
        };
        if name.is_empty() || !name.chars().all(in_name) {
            return false;
        }
        if tail.is_empty() {
            return true;
        }
        rest = tail;
    }
}

/// Error messages name the field, never the value.
fn check_definition(name: &str, server: &McpServerConfig) -> Result<(), String> {
    validate_mcp_server_name(name).map_err(|_| {
        format!(
            "project.toml: '{}' is not a valid server name (use letters, digits, '-', '_')",
            printable(name)
        )
    })?;
    let bad = |why: String| format!("project.toml: [servers.{name}]: {why}");
    server.validate().map_err(bad)?;
    for (table, map) in [("env", &server.env), ("headers", &server.headers)] {
        if let Some((key, _)) = map.iter().find(|(_, v)| !only_references(v)) {
            return Err(bad(format!(
                "{table}.{} must be a ${{VAR}} reference, not a literal value",
                printable(key)
            )));
        }
    }
    // ponytail: in `args` and `url` only secrets named by a flag, query key or password position
    // are detectable; a bare positional token is not.
    if server.has_literal_secrets() || server.redacted() != *server {
        return Err(bad(
            "args or url hold a literal secret; use a ${VAR} reference".into(),
        ));
    }
    Ok(())
}

/// Drops terminal control and text-direction characters, so repository text cannot rewrite what
/// the user is asked to approve.
fn printable(text: &str) -> String {
    text.chars()
        .filter(|c| {
            !c.is_control()
                && !matches!(c, '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
        })
        .collect()
}

/// Everything the user approves when adding a definition.
fn describe(name: &str, server: &McpServerConfig) -> String {
    let transport = match server.transport {
        Transport::Stdio => "stdio",
        Transport::Http => "http",
    };
    let mut out = format!("Server '{name}' from {PROJECT_FILE}:\n  transport: {transport}\n");
    let mut line = |label: &str, value: &str| {
        out.push_str(&format!("  {label}: {}\n", printable(value)));
    };
    if let Some(text) = &server.description {
        line("description", text);
    }
    if let Some(command) = &server.command {
        line("command", command);
    }
    for arg in &server.args {
        line("arg", arg);
    }
    if let Some(url) = &server.url {
        line("url", url);
    }
    for (key, value) in &server.env {
        line("env", &format!("{key} = {value}"));
    }
    for (key, value) in &server.headers {
        line("header", &format!("{key} = {value}"));
    }
    out
}

/// Offers the definitions of the servers in `missing` for the user's catalog. Each is appended to
/// `catalog_path` (and `catalog`) only if `confirm` says yes to its description, is globally
/// disabled, and never replaces an entry the user already has.
pub fn add_missing_servers(
    project: &ProjectConfig,
    missing: &BTreeSet<String>,
    catalog_path: &Path,
    catalog: &mut McpRegistry,
    confirm: &mut dyn FnMut(&str) -> Result<bool, String>,
) -> Result<Vec<String>, String> {
    let has =
        |registry: &McpRegistry, name: &str| registry.mcps.keys().any(|k| names_match(k, name));
    let mut applied = Vec::new();
    for name in missing {
        let Some(definition) = project.servers.get(name) else {
            continue;
        };
        if has(catalog, name) {
            continue;
        }
        let mut server = definition.clone();
        server.enabled = false;
        // A per-harness `true` would switch it on outside this project.
        server.harnesses.retain(|_, on| !*on);
        server.project_policy = ProjectPolicy::default();
        server.description = server.description.as_deref().map(printable);
        if !confirm(&describe(name, &server))? {
            continue;
        }
        // Appended, so the user's entries and comments stay byte for byte.
        let mut text = match std::fs::read_to_string(catalog_path) {
            Ok(text) => text,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => catalog.to_toml_string()?,
            Err(e) => return Err(format!("Cannot read {}: {e}", catalog_path.display())),
        };
        if has(&McpRegistry::from_toml_str(&text)?, name) {
            continue;
        }
        let entry = McpRegistry {
            mcps: BTreeMap::from([(name.clone(), server.clone())]),
        };
        if !text.is_empty() && !text.ends_with('\n') {
            text.push('\n');
        }
        text.push('\n');
        text.push_str(&entry.to_toml_string()?);
        McpRegistry::from_toml_str(&text)
            .map_err(|e| format!("Cannot add '{name}' to {}: {e}", catalog_path.display()))?;
        write_atomic_with_backup(catalog_path, &text)?;
        catalog.mcps.insert(name.clone(), server);
        applied.push(format!(
            "added {name} to {} (disabled globally)",
            catalog_path.display()
        ));
    }
    Ok(applied)
}

/// Nearest ancestor of `cwd` (up to and including the git root) holding `.maga/project.toml`.
pub fn find_root(cwd: &Path) -> Option<PathBuf> {
    for dir in cwd.ancestors() {
        if dir.join(PROJECT_FILE).is_file() {
            return Some(dir.to_path_buf());
        }
        if dir.join(".git").exists() {
            return None;
        }
    }
    None
}

/// Where `maga project init` puts the file: the git root, else `cwd`.
pub fn init_root(cwd: &Path) -> PathBuf {
    cwd.ancestors()
        .find(|d| d.join(".git").exists())
        .unwrap_or(cwd)
        .to_path_buf()
}

/// What project resolution needs from the global configuration.
pub struct Inputs<'a> {
    pub registry: &'a BTreeMap<String, McpServerConfig>,
    pub profiles: &'a ProfilesConfig,
    /// Harnesses the user opted into (`settings.toml`).
    pub enabled: &'a [HarnessKind],
    /// The `maga` binary written into `maga exec` stubs.
    pub exe: &'a str,
    /// Claude Code's global `~/.claude.json`, where it keeps per-project MCP state.
    pub claude_json: &'a Path,
    /// Installed plugins per harness, as discovered.
    pub plugins: &'a BTreeMap<HarnessKind, Vec<HarnessPlugin>>,
    /// Names registered in `wikis.toml`.
    pub wikis: &'a BTreeSet<String>,
}

/// `owner/repo[@skill][#ref]` or a git URL with the same suffixes, as used by profile `skills` lists and `maga project add`.
fn parse_skill_spec(spec: &str) -> Result<BucketEntry, String> {
    let (rest, git_ref) = match spec.split_once('#') {
        Some((r, g)) => (r, Some(g.to_string())),
        None => (spec, None),
    };
    // `@skill` follows the last `/`; the `@` of `git@host:owner/repo` comes before it.
    let (source, names) = match rest.rsplit_once('@') {
        Some((s, n)) if !n.contains(['/', ':']) => (s.to_string(), vec![n.to_string()]),
        _ => (rest.to_string(), Vec::new()),
    };
    let entry = BucketEntry {
        source,
        names,
        git_ref,
        harnesses: None,
        global: true,
    };
    entry
        .validate()
        .map_err(|e| format!("skill '{spec}': {e}"))?;
    Ok(entry)
}

/// The project after applying its profile, includes/excludes and harness opt-outs.
#[derive(Debug, Clone)]
pub struct Resolved {
    pub skills: Bucket,
    /// Registry servers the project uses.
    pub servers: BTreeSet<String>,
    /// Enabled harnesses minus the project's opt-outs.
    pub harnesses: Vec<HarnessKind>,
    /// Registry servers matched by `[mcps] exclude` (turned off for the project where possible).
    pub excluded: BTreeSet<String>,
    /// Selected servers that the registry lacks but `[servers]` defines.
    pub missing: BTreeSet<String>,
}

pub fn resolve(project: &ProjectConfig, inputs: &Inputs) -> Result<Resolved, String> {
    let harnesses: Vec<HarnessKind> = inputs
        .enabled
        .iter()
        .copied()
        .filter(|h| project.harnesses.get(h.key()).copied().unwrap_or(true))
        .collect();
    let profile = match project.profile.as_deref() {
        Some(name) => Some(inputs.profiles.profiles.get(name).ok_or_else(|| {
            format!("project.toml: profile '{name}' is not defined in profiles.toml")
        })?),
        None => None,
    };

    let mut servers = BTreeSet::new();
    if let Some(p) = profile.filter(|p| p.selects_servers()) {
        servers.extend(
            inputs
                .registry
                .keys()
                .filter(|n| p.matches_server(n))
                .cloned(),
        );
    }
    let local = &project.local.mcps;
    let includes = (project.mcps.include.iter().map(|p| (p, PROJECT_FILE)))
        .chain(local.include.iter().map(|p| (p, LOCAL_FILE)));
    for (pattern, file) in includes {
        let hits: Vec<&String> = inputs
            .registry
            .keys()
            .filter(|n| pattern_matches(pattern, n))
            .collect();
        if hits.is_empty() && !pattern.contains('*') && !project.servers.contains_key(pattern) {
            return Err(format!(
                "{file}: MCP server '{pattern}' is not in the global registry (mcp.toml)"
            ));
        }
        servers.extend(hits.into_iter().cloned());
    }
    let matches = |patterns: &[String], n: &str| patterns.iter().any(|p| pattern_matches(p, n));
    // The local file wins: its excludes always apply, its includes lift the project's.
    let is_excluded = |n: &String| {
        matches(&local.exclude, n)
            || (matches(&project.mcps.exclude, n) && !matches(&local.include, n))
    };
    let excluded: BTreeSet<String> = inputs
        .registry
        .keys()
        .filter(|n| is_excluded(n))
        .cloned()
        .collect();
    // Selecting a server is what turns it on here: `enabled` only covers the global scope.
    servers.retain(|n| !is_excluded(n));
    let missing = project
        .servers
        .keys()
        .filter(|n| !inputs.registry.contains_key(*n) && !is_excluded(n))
        .filter(|n| matches(&project.mcps.include, n) || matches(&local.include, n))
        .cloned()
        .collect();

    let mut entries = project.skills.clone();
    for spec in profile.iter().flat_map(|p| &p.skills) {
        let entry = parse_skill_spec(spec)?;
        // A project entry for the same source replaces the profile's.
        if !project.skills.iter().any(|e| e.source == entry.source) {
            entries.push(entry);
        }
    }
    Ok(Resolved {
        skills: Bucket {
            strict: false,
            entries,
        },
        servers,
        harnesses,
        excluded,
        missing,
    })
}

// ---------------------------------------------------------------------------------------------
// Per-harness project-level MCP files
// ---------------------------------------------------------------------------------------------

/// Project-level MCP config of a harness: file relative to the project root and its format.
/// Locations come from each harness's official docs (see README, "Project scope").
pub fn project_file(kind: HarnessKind) -> (&'static str, bool) {
    match kind {
        HarnessKind::Claude => (".mcp.json", false),
        HarnessKind::Copilot => (".github/mcp.json", false),
        HarnessKind::Antigravity => (".agents/mcp_config.json", false),
        HarnessKind::OpenCode => ("opencode.json", false),
        HarnessKind::Grok => (".grok/config.toml", true),
    }
}

/// Keys maga owns inside a server entry; anything else the user added is preserved.
const MANAGED_KEYS: [&str; 10] = [
    "type",
    "command",
    "args",
    "env",
    "environment",
    "url",
    "serverUrl",
    "headers",
    "disabled",
    "enabled",
];

fn merge_entry(existing: Option<&Value>, desired: &Value) -> Value {
    let mut obj = existing
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    for key in MANAGED_KEYS.into_iter().chain(["transport"]) {
        obj.remove(key);
    }
    if let Some(d) = desired.as_object() {
        obj.extend(d.clone());
    }
    Value::Object(obj)
}

/// One server rendered for one harness: references only, never a secret value.
fn render(
    kind: HarnessKind,
    name: &str,
    server: &McpServerConfig,
    exe: &str,
) -> Result<Value, String> {
    if server.has_literal_secrets() {
        return Err(format!(
            "server '{name}' holds a literal secret in mcp.toml; refusing to write it into a project file (run maga once to externalize it)"
        ));
    }
    let base = server.for_harness_export(cfg!(windows));
    let mut out = if uses_exec(&base) {
        exec_stub(name, exe)
    } else {
        base
    };
    out.enabled = true;
    Ok(match kind {
        HarnessKind::Claude => crate::domain::claude::serialize_claude_server(&out),
        HarnessKind::Antigravity => crate::domain::agy::serialize_agy_server(&out),
        HarnessKind::Copilot => crate::domain::copilot::serialize_copilot_server(&out, None),
        HarnessKind::OpenCode => crate::domain::opencode::serialize_opencode_server(&out, None),
        HarnessKind::Grok => {
            serde_json::to_value(crate::domain::grok::serialize_grok_server(&out, None))
                .map_err(|e| e.to_string())?
        }
    })
}

/// Whether a global `maga sync` leaves `server` running in this harness.
fn globally_on(server: &McpServerConfig, kind: HarnessKind) -> bool {
    server.enabled && server.enabled_for_harness(kind)
}

/// Turns a rendered entry into a switched-off one. OpenCode's `mcp.servers` schema says
/// `disabled`; its flat schema and Grok say `enabled`.
fn switched_off(entry: &Value, servers_path: &[&str]) -> Value {
    let mut entry = entry.clone();
    if servers_path.last() == Some(&"servers") {
        entry["disabled"] = Value::Bool(true);
    } else {
        entry["enabled"] = Value::Bool(false);
    }
    entry
}

/// Location of the server map inside a harness file. OpenCode accepts both `mcp.<name>` and the
/// newer `mcp.servers.<name>`; an existing file keeps the form it already uses.
fn servers_path(kind: HarnessKind, root: &Map<String, Value>) -> Vec<&'static str> {
    match kind {
        HarnessKind::Grok => vec!["mcp_servers"],
        HarnessKind::OpenCode => {
            let nested = root
                .get("mcp")
                .and_then(Value::as_object)
                .is_some_and(|m| m.len() == 1 && m.get("servers").is_some_and(Value::is_object));
            if nested {
                vec!["mcp", "servers"]
            } else {
                vec!["mcp"]
            }
        }
        _ => vec!["mcpServers"],
    }
}

fn servers_ref<'a>(root: &'a Map<String, Value>, path: &[&str]) -> Option<&'a Map<String, Value>> {
    let mut cur = root;
    for key in path {
        cur = cur.get(*key)?.as_object()?;
    }
    Some(cur)
}

fn servers_mut<'a>(
    root: &'a mut Map<String, Value>,
    path: &[&str],
) -> Result<&'a mut Map<String, Value>, String> {
    let mut cur = root;
    for key in path {
        let slot = cur
            .entry((*key).to_string())
            .or_insert_with(|| Value::Object(Map::new()));
        cur = slot
            .as_object_mut()
            .ok_or_else(|| format!("'{key}' is not an object"))?;
    }
    Ok(cur)
}

fn read_root(path: &Path, toml_format: bool) -> Result<Map<String, Value>, String> {
    let Ok(text) = std::fs::read_to_string(path) else {
        return Ok(Map::new());
    };
    if text.trim().is_empty() {
        return Ok(Map::new());
    }
    let bad = |e: String| format!("Cannot parse {}: {e} (fix or remove it)", path.display());
    let value: Value = if toml_format {
        let table: toml::Table = toml::from_str(&text).map_err(|e| bad(e.to_string()))?;
        serde_json::to_value(table).map_err(|e| bad(e.to_string()))?
    } else {
        serde_json::from_str(&text).map_err(|e| bad(e.to_string()))?
    };
    match value {
        Value::Object(map) => Ok(map),
        _ => Err(bad("expected an object".into())),
    }
}

fn write_root(path: &Path, toml_format: bool, root: &Map<String, Value>) -> Result<(), String> {
    let text = if toml_format {
        let table = toml::Table::try_from(root).map_err(|e| e.to_string())?;
        toml::to_string_pretty(&table).map_err(|e| e.to_string())?
    } else {
        let mut json = serde_json::to_string_pretty(root).map_err(|e| e.to_string())?;
        json.push('\n');
        json
    };
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    }
    std::fs::write(path, text).map_err(|e| format!("Cannot write {}: {e}", path.display()))
}

/// What one harness's project file needs.
#[derive(Debug, Clone)]
struct FilePlan {
    kind: HarnessKind,
    path: PathBuf,
    rel: &'static str,
    toml_format: bool,
    missing: Vec<String>,
    changed: Vec<String>,
    /// Entries maga wrote earlier (or an identical `maga exec` stub) that are no longer wanted.
    stale: Vec<String>,
    root: Map<String, Value>,
    desired: BTreeMap<String, Value>,
}

impl FilePlan {
    fn dirty(&self) -> bool {
        !(self.missing.is_empty() && self.changed.is_empty() && self.stale.is_empty())
    }

    fn line(&self) -> String {
        let mut parts = Vec::new();
        for (label, names) in [
            ("missing", &self.missing),
            ("changed", &self.changed),
            ("stale", &self.stale),
        ] {
            if !names.is_empty() {
                parts.push(format!("{label} {}", names.join(", ")));
            }
        }
        format!("{} ({}): {}", self.kind.key(), self.rel, parts.join("; "))
    }

    fn apply(&self) -> Result<(), String> {
        let mut root = self.root.clone();
        let path = servers_path(self.kind, &root);
        let map = servers_mut(&mut root, &path)?;
        for name in self.missing.iter().chain(&self.changed) {
            let merged = merge_entry(map.get(name), &self.desired[name]);
            map.insert(name.clone(), merged);
        }
        for name in &self.stale {
            map.remove(name);
        }
        if self.kind == HarnessKind::OpenCode && !root.contains_key("$schema") {
            root.insert(
                "$schema".into(),
                Value::String("https://opencode.ai/config.json".into()),
            );
        }
        write_root(&self.path, self.toml_format, &root)
    }
}

fn plan_files(root: &Path, resolved: &Resolved, inputs: &Inputs) -> Result<Vec<FilePlan>, String> {
    let mut plans = Vec::new();
    for &kind in &resolved.harnesses {
        let (rel, toml_format) = project_file(kind);
        let path = root.join(rel);
        let mut desired = BTreeMap::new();
        for name in &resolved.servers {
            let server = &inputs.registry[name];
            // An explicit per-harness opt-out still applies; the global on/off switch does not.
            if server.harnesses.get(&kind).copied().unwrap_or(true) {
                let key = normalize_mcp_server_name(name);
                desired.insert(key.clone(), render(kind, &key, server, inputs.exe)?);
            }
        }
        let file_root = read_root(&path, toml_format)?;
        let map_path = servers_path(kind, &file_root);
        // Harnesses whose project entry can switch a user-level server off. The entry is complete
        // because some of them replace the global one wholesale. Claude Code is handled in
        // `plan_claude`, Copilot in `plan_copilot`; Antigravity documents no way to do it.
        if matches!(kind, HarnessKind::OpenCode | HarnessKind::Grok) {
            for name in &resolved.excluded {
                let server = &inputs.registry[name];
                if globally_on(server, kind) {
                    let key = normalize_mcp_server_name(name);
                    let entry = render(kind, &key, server, inputs.exe)?;
                    desired.insert(key, switched_off(&entry, &map_path));
                }
            }
        }
        if desired.is_empty() && !path.exists() {
            continue;
        }
        let existing = servers_ref(&file_root, &map_path)
            .cloned()
            .unwrap_or_default();
        let mut plan = FilePlan {
            kind,
            path,
            rel,
            toml_format,
            missing: Vec::new(),
            changed: Vec::new(),
            stale: Vec::new(),
            root: file_root,
            desired,
        };
        for (name, want) in &plan.desired {
            match existing.get(name) {
                None => plan.missing.push(name.clone()),
                Some(cur) if merge_entry(Some(cur), want) != *cur => {
                    plan.changed.push(name.clone());
                }
                Some(_) => {}
            }
        }
        for (name, cur) in &existing {
            if plan.desired.contains_key(name) {
                continue;
            }
            // Only what maga itself would have written: a stub, or a registry server verbatim.
            let renders_same = inputs.registry.get(name).is_some_and(|s| {
                render(kind, name, s, inputs.exe).is_ok_and(|on| {
                    let off = switched_off(&on, &map_path);
                    [on, off].iter().any(|r| merge_entry(Some(cur), r) == *cur)
                })
            });
            if is_exec_stub_value(cur, name) || renders_same {
                plan.stale.push(name.clone());
            }
        }
        plans.push(plan);
    }
    Ok(plans)
}

// ---------------------------------------------------------------------------------------------
// Claude Code per-project MCP state
// ---------------------------------------------------------------------------------------------
//
// Claude Code decides which MCP servers are active in a project from two places:
// - `.mcp.json` servers need approval: `enabledMcpjsonServers` / `disabledMcpjsonServers` /
//   `enableAllProjectMcpServers` in `.claude/settings.local.json` (or `settings.json`), else it
//   prompts. Maga writes approvals to the gitignored local file only.
// - user-scope servers are switched off per project in `~/.claude.json`:
//   `projects["<path>"].disabledMcpServers`.
// Maga only adds or removes names it owns: servers it writes to `.mcp.json` (approved), servers
// matched by `[mcps] exclude` (disabled) and servers the project selects (re-enabled).

const CLAUDE_LOCAL_SETTINGS: &str = ".claude/settings.local.json";
const CLAUDE_SHARED_SETTINGS: &str = ".claude/settings.json";

fn str_list(obj: &Map<String, Value>, key: &str) -> Vec<String> {
    obj.get(key)
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(Value::as_str)
                .map(String::from)
                .collect()
        })
        .unwrap_or_default()
}

fn listed(list: &[String], name: &str) -> bool {
    list.iter().any(|e| names_match(e, name))
}

fn names_match(entry: &str, name: &str) -> bool {
    entry == name || normalize_mcp_server_name(entry) == normalize_mcp_server_name(name)
}

fn same_path(a: &str, b: &str) -> bool {
    let norm = |p: &str| {
        let p = p.replace('\\', "/");
        let p = p.trim_end_matches('/');
        if cfg!(windows) {
            p.to_lowercase()
        } else {
            p.to_string()
        }
    };
    norm(a) == norm(b)
}

/// Removes `remove` from, then appends `add` to, the string list at `key`; other keys and
/// entries stay as they were.
fn edit_list(obj: &mut Map<String, Value>, key: &str, remove: &[String], add: &[String]) {
    let mut list = str_list(obj, key);
    list.retain(|e| !remove.iter().any(|r| names_match(e, r)));
    list.extend(add.iter().cloned());
    obj.insert(
        key.into(),
        Value::Array(list.into_iter().map(Value::String).collect()),
    );
}

#[derive(Debug, Clone, Default)]
struct ClaudePlan {
    local_path: PathBuf,
    local_root: Map<String, Value>,
    /// Added to / removed from `enabledMcpjsonServers` in the local settings.
    approve: Vec<String>,
    revoke: Vec<String>,
    /// Rejected by the user in a settings file: reported, never overridden.
    rejected: Vec<String>,
    global_path: PathBuf,
    global_root: Map<String, Value>,
    project_key: String,
    /// Added to / removed from `projects[key].disabledMcpServers` in `~/.claude.json`.
    disable: Vec<String>,
    enable: Vec<String>,
}

impl ClaudePlan {
    fn local_dirty(&self) -> bool {
        !(self.approve.is_empty() && self.revoke.is_empty())
    }

    fn global_dirty(&self) -> bool {
        !(self.disable.is_empty() && self.enable.is_empty())
    }

    fn dirty(&self) -> bool {
        self.local_dirty() || self.global_dirty()
    }

    fn lines(&self) -> Vec<String> {
        let line = |target: &str, parts: [(&str, &Vec<String>); 2]| {
            let parts: Vec<String> = parts
                .iter()
                .filter(|(_, names)| !names.is_empty())
                .map(|(label, names)| format!("{label} {}", names.join(", ")))
                .collect();
            (!parts.is_empty()).then(|| format!("claude ({target}): {}", parts.join("; ")))
        };
        [
            line(
                CLAUDE_LOCAL_SETTINGS,
                [
                    ("not approved", &self.approve),
                    ("stale approval", &self.revoke),
                ],
            ),
            line(
                "~/.claude.json",
                [
                    ("not disabled", &self.disable),
                    ("still disabled", &self.enable),
                ],
            ),
        ]
        .into_iter()
        .flatten()
        .collect()
    }

    fn apply(&self) -> Result<(), String> {
        if self.local_dirty() {
            let mut doc = self.local_root.clone();
            edit_list(
                &mut doc,
                "enabledMcpjsonServers",
                &self.revoke,
                &self.approve,
            );
            write_root(&self.local_path, false, &doc)?;
        }
        if self.global_dirty() {
            let mut doc = self.global_root.clone();
            let projects = servers_mut(&mut doc, &["projects"])?;
            let entry = projects
                .entry(self.project_key.clone())
                .or_insert_with(|| Value::Object(Map::new()))
                .as_object_mut()
                .ok_or("a project entry in ~/.claude.json is not an object")?;
            edit_list(entry, "disabledMcpServers", &self.enable, &self.disable);
            write_root(&self.global_path, false, &doc)?;
        }
        Ok(())
    }
}

fn plan_claude(
    root: &Path,
    resolved: &Resolved,
    plans: &[FilePlan],
    inputs: &Inputs,
) -> Result<Option<ClaudePlan>, String> {
    if !resolved.harnesses.contains(&HarnessKind::Claude) {
        return Ok(None);
    }
    let mut plan = ClaudePlan {
        local_path: root.join(CLAUDE_LOCAL_SETTINGS),
        global_path: inputs.claude_json.to_path_buf(),
        ..ClaudePlan::default()
    };
    plan.local_root = read_root(&plan.local_path, false)?;
    if let Some(files) = plans.iter().find(|p| p.kind == HarnessKind::Claude) {
        let approved = str_list(&plan.local_root, "enabledMcpjsonServers");
        plan.approve = files
            .desired
            .keys()
            .filter(|n| !listed(&approved, n))
            .cloned()
            .collect();
        plan.revoke = files
            .stale
            .iter()
            .filter(|n| listed(&approved, n))
            .cloned()
            .collect();
        let mut rejected = str_list(&plan.local_root, "disabledMcpjsonServers");
        let shared = read_root(&root.join(CLAUDE_SHARED_SETTINGS), false)?;
        rejected.extend(str_list(&shared, "disabledMcpjsonServers"));
        plan.rejected = files
            .desired
            .keys()
            .filter(|n| listed(&rejected, n))
            .cloned()
            .collect();
    }

    plan.global_root = read_root(&plan.global_path, false)?;
    let root_str = root.to_string_lossy().replace('\\', "/");
    let existing = plan
        .global_root
        .get("projects")
        .and_then(Value::as_object)
        .and_then(|m| m.iter().find(|(k, _)| same_path(k, &root_str)));
    plan.project_key = existing.map_or(root_str, |(k, _)| k.clone());
    let disabled = existing
        .and_then(|(_, v)| v.as_object())
        .map(|o| str_list(o, "disabledMcpServers"))
        .unwrap_or_default();
    plan.disable = resolved
        .excluded
        .iter()
        .filter(|n| globally_on(&inputs.registry[*n], HarnessKind::Claude))
        .filter(|n| !listed(&disabled, n))
        .map(|n| normalize_mcp_server_name(n))
        .collect();
    plan.enable = resolved
        .servers
        .iter()
        .filter(|n| listed(&disabled, n))
        .map(|n| normalize_mcp_server_name(n))
        .collect();
    Ok(Some(plan))
}

// ---------------------------------------------------------------------------------------------
// GitHub Copilot CLI per-project MCP state
// ---------------------------------------------------------------------------------------------
//
// `disabledMcpServers` in the repository's local settings is a deny list added to the user's one.
// As with Claude Code, maga only adds `[mcps] exclude` matches and removes selected servers.

const COPILOT_LOCAL_SETTINGS: &str = ".github/copilot/settings.local.json";

#[derive(Debug)]
struct CopilotPlan {
    path: PathBuf,
    root: Map<String, Value>,
    disable: Vec<String>,
    enable: Vec<String>,
}

impl CopilotPlan {
    fn dirty(&self) -> bool {
        !(self.disable.is_empty() && self.enable.is_empty())
    }

    fn line(&self) -> String {
        let parts: Vec<String> = [
            ("not disabled", &self.disable),
            ("still disabled", &self.enable),
        ]
        .iter()
        .filter(|(_, names)| !names.is_empty())
        .map(|(label, names)| format!("{label} {}", names.join(", ")))
        .collect();
        format!("copilot ({COPILOT_LOCAL_SETTINGS}): {}", parts.join("; "))
    }

    fn apply(&self) -> Result<(), String> {
        let mut doc = self.root.clone();
        edit_list(&mut doc, "disabledMcpServers", &self.enable, &self.disable);
        write_root(&self.path, false, &doc)
    }
}

fn plan_copilot(
    root: &Path,
    resolved: &Resolved,
    inputs: &Inputs,
) -> Result<Option<CopilotPlan>, String> {
    if !resolved.harnesses.contains(&HarnessKind::Copilot) {
        return Ok(None);
    }
    let path = root.join(COPILOT_LOCAL_SETTINGS);
    let file_root = read_root(&path, false)?;
    let disabled = str_list(&file_root, "disabledMcpServers");
    let disable = resolved
        .excluded
        .iter()
        .filter(|n| globally_on(&inputs.registry[*n], HarnessKind::Copilot))
        .filter(|n| !listed(&disabled, n))
        .map(|n| normalize_mcp_server_name(n))
        .collect();
    let enable = resolved
        .servers
        .iter()
        .filter(|n| listed(&disabled, n))
        .map(|n| normalize_mcp_server_name(n))
        .collect();
    Ok(Some(CopilotPlan {
        path,
        root: file_root,
        disable,
        enable,
    }))
}

// ---------------------------------------------------------------------------------------------
// Project plugins
// ---------------------------------------------------------------------------------------------
//
// Claude Code and Copilot CLI both merge `enabledPlugins` (`"name@marketplace": bool`) from a
// per-repository local settings file over the user's own. Maga records what it wrote in
// `PLUGIN_STATE`, so it only ever changes or removes its own entries.

const PLUGIN_STATE: &str = ".maga/plugins-state.local.json";
const ENABLED_PLUGINS: &str = "enabledPlugins";

#[derive(Debug)]
struct PluginPlan {
    kind: HarnessKind,
    rel: &'static str,
    path: PathBuf,
    state_path: PathBuf,
    set: Vec<(String, bool)>,
    remove: Vec<String>,
    /// Entries maga owns after this sync, and whether that differs from the recorded ones.
    owned: Map<String, Value>,
    owned_dirty: bool,
    notes: Vec<String>,
}

impl PluginPlan {
    fn dirty(&self) -> bool {
        !(self.set.is_empty() && self.remove.is_empty()) || self.owned_dirty
    }

    fn line(&self) -> Option<String> {
        let names = |on: bool| -> Vec<&str> {
            self.set
                .iter()
                .filter(|(_, v)| *v == on)
                .map(|(id, _)| id.as_str())
                .collect()
        };
        let parts: Vec<String> = [
            ("not enabled", names(true)),
            ("not disabled", names(false)),
            ("stale", self.remove.iter().map(String::as_str).collect()),
        ]
        .iter()
        .filter(|(_, ids)| !ids.is_empty())
        .map(|(label, ids)| format!("{label} {}", ids.join(", ")))
        .collect();
        (!parts.is_empty())
            .then(|| format!("{} ({}): {}", self.kind.key(), self.rel, parts.join("; ")))
    }

    /// Reads both files again: the MCP plans write the same settings files first.
    fn apply(&self) -> Result<(), String> {
        if !(self.set.is_empty() && self.remove.is_empty()) {
            let mut doc = read_root(&self.path, false)?;
            let map = servers_mut(&mut doc, &[ENABLED_PLUGINS])?;
            for (id, on) in &self.set {
                map.insert(id.clone(), Value::Bool(*on));
            }
            for id in &self.remove {
                map.remove(id);
            }
            write_root(&self.path, false, &doc)?;
        }
        if self.owned_dirty {
            let mut state = read_root(&self.state_path, false)?;
            state.insert(self.kind.key().into(), Value::Object(self.owned.clone()));
            write_root(&self.state_path, false, &state)?;
        }
        Ok(())
    }
}

/// The `enabledPlugins` key of an installed plugin, if it has one.
fn plugin_key(plugin: &HarnessPlugin) -> Option<String> {
    match plugin.harness {
        // Discovery also lists ids that only appear in settings; synced plugins have no record.
        HarnessKind::Claude => (plugin.install_path.is_some() || plugin.id.ends_with("@synced"))
            .then(|| plugin.id.clone()),
        // Copilot records the bare name; direct installs have no marketplace to key on.
        HarnessKind::Copilot => plugin
            .source
            .as_deref()
            .filter(|m| !m.is_empty() && *m != "local")
            .map(|m| format!("{}@{m}", plugin.id)),
        _ => None,
    }
}

fn plan_plugins(
    root: &Path,
    project: &ProjectConfig,
    resolved: &Resolved,
    inputs: &Inputs,
) -> Result<Vec<PluginPlan>, String> {
    let state_path = root.join(PLUGIN_STATE);
    let state = read_root(&state_path, false)?;
    let mut plans = Vec::new();
    for &kind in &resolved.harnesses {
        let rel = match kind {
            HarnessKind::Claude => CLAUDE_LOCAL_SETTINGS,
            HarnessKind::Copilot => COPILOT_LOCAL_SETTINGS,
            _ => continue,
        };
        let installed: Vec<String> = inputs
            .plugins
            .get(&kind)
            .into_iter()
            .flatten()
            .filter_map(plugin_key)
            .collect();
        let mut notes = Vec::new();
        let mut want = BTreeMap::new();
        let mut unmatched = Vec::new();
        // Later wins: `exclude` over `include`, and the local file over the project's.
        let (shared, local) = (&project.plugins, &project.local.plugins);
        for (patterns, on) in [
            (&shared.include, true),
            (&shared.exclude, false),
            (&local.include, true),
            (&local.exclude, false),
        ] {
            for pattern in patterns {
                let hits: Vec<&String> = installed
                    .iter()
                    .filter(|key| {
                        pattern_matches(pattern, key)
                            || key
                                .split_once('@')
                                .is_some_and(|(name, _)| pattern_matches(pattern, name))
                    })
                    .collect();
                if hits.is_empty() {
                    unmatched.push(pattern.as_str());
                }
                want.extend(hits.into_iter().map(|key| (key.clone(), on)));
            }
        }
        if !unmatched.is_empty() {
            notes.push(format!(
                "{}: no installed plugin matches {}; nothing written for it",
                kind.key(),
                unmatched.join(", ")
            ));
        }

        let path = root.join(rel);
        let file = read_root(&path, false)?;
        let current = file.get(ENABLED_PLUGINS).and_then(Value::as_object);
        let before = state
            .get(kind.key())
            .and_then(Value::as_object)
            .cloned()
            .unwrap_or_default();
        let mut owned = Map::new();
        let mut set = Vec::new();
        for (id, on) in &want {
            let value = Value::Bool(*on);
            let existing = current.and_then(|c| c.get(id));
            let ours = existing.is_some() && existing == before.get(id);
            match existing {
                Some(v) if *v == value => {
                    if ours {
                        owned.insert(id.clone(), value);
                    }
                }
                Some(_) if !ours => notes.push(format!(
                    "{}: {id} is already set in {rel}; maga does not override that",
                    kind.key()
                )),
                _ => {
                    set.push((id.clone(), *on));
                    owned.insert(id.clone(), value);
                }
            }
        }
        let remove = before
            .iter()
            .filter(|(id, was)| {
                !want.contains_key(*id) && current.and_then(|c| c.get(*id)) == Some(*was)
            })
            .map(|(id, _)| id.clone())
            .collect();
        plans.push(PluginPlan {
            kind,
            rel,
            path,
            state_path: state_path.clone(),
            set,
            remove,
            owned_dirty: owned != before,
            owned,
            notes,
        });
    }
    Ok(plans)
}

// ---------------------------------------------------------------------------------------------
// .gitignore
// ---------------------------------------------------------------------------------------------

fn git(root: &Path, args: &[&str]) -> Option<std::process::ExitStatus> {
    Command::new("git")
        .arg("-C")
        .arg(root)
        .args(args)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .ok()
}

/// `Some(true)` = needs an ignore line, `Some(false)` = already ignored, `None` = not
/// applicable (no git repository, or the file is tracked and so is the user's to keep).
fn needs_ignore(root: &Path, rel: &str) -> Option<bool> {
    if git(root, &["rev-parse", "--git-dir"])?.success() {
        if git(root, &["ls-files", "--error-unmatch", "--", rel])?.success() {
            return None;
        }
        return Some(git(root, &["check-ignore", "-q", "--", rel])?.code() != Some(0));
    }
    None
}

fn tracked(root: &Path, rel: &str) -> bool {
    git(root, &["ls-files", "--error-unmatch", "--", rel]).is_some_and(|s| s.success())
}

fn add_to_gitignore(root: &Path, rels: &[&str]) -> Result<(), String> {
    let file = root.join(".gitignore");
    let mut text = std::fs::read_to_string(&file).unwrap_or_default();
    if !text.is_empty() && !text.ends_with('\n') {
        text.push('\n');
    }
    const HEADER: &str = "# maga: generated MCP configs (references only, never committed)";
    let lines: String = rels.iter().map(|rel| format!("/{rel}\n")).collect();
    match text.find(HEADER) {
        // `text` ends with a newline, so the header line does too.
        Some(at) => {
            let next_line = at + text[at..].find('\n').unwrap_or_default() + 1;
            text.insert_str(next_line, &lines);
        }
        None => text.push_str(&format!("{HEADER}\n{lines}")),
    }
    std::fs::write(&file, text).map_err(|e| format!("Cannot write {}: {e}", file.display()))
}

// ---------------------------------------------------------------------------------------------
// check / sync
// ---------------------------------------------------------------------------------------------

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct ProjectReport {
    pub skills: Report,
    /// One line per harness file that differs from the project's MCP selection.
    pub mcp: Vec<String>,
    /// One line per settings file whose `enabledPlugins` differs from `[plugins]`.
    pub plugins: Vec<String>,
    /// Generated MCP files that exist but are not git-ignored.
    pub not_ignored: Vec<String>,
    /// Not drift: things the user should know (e.g. a generated file is tracked by git).
    pub notes: Vec<String>,
}

impl ProjectReport {
    pub fn is_drift(&self) -> bool {
        self.skills.is_drift()
            || !self.mcp.is_empty()
            || !self.plugins.is_empty()
            || !self.not_ignored.is_empty()
    }

    pub fn lines(&self) -> Vec<String> {
        let mut out = self.skills.lines();
        out.extend(self.mcp.iter().map(|l| format!("  mcp {l}")));
        out.extend(self.plugins.iter().map(|l| format!("  plugins {l}")));
        if !self.not_ignored.is_empty() {
            out.push(format!(
                "  not in .gitignore: {}",
                self.not_ignored.join(", ")
            ));
        }
        out.extend(self.notes.iter().map(|n| format!("  note: {n}")));
        out
    }
}

fn files_after(
    root: &Path,
    plans: &[FilePlan],
    claude: Option<&ClaudePlan>,
    copilot: Option<&CopilotPlan>,
    plugins: &[PluginPlan],
) -> Vec<&'static str> {
    let mut out: Vec<&'static str> = plans
        .iter()
        .filter(|p| p.path.exists() || p.dirty())
        .map(|p| p.rel)
        .collect();
    if claude.is_some_and(|c| c.local_path.exists() || c.local_dirty()) {
        out.push(CLAUDE_LOCAL_SETTINGS);
    }
    if copilot.is_some_and(|c| c.path.exists() || c.dirty()) {
        out.push(COPILOT_LOCAL_SETTINGS);
    }
    for p in plugins {
        let mut push = |rel| {
            if !out.contains(&rel) {
                out.push(rel);
            }
        };
        if !(p.set.is_empty() && p.remove.is_empty() && p.owned.is_empty()) {
            push(p.rel);
        }
        if p.owned_dirty || p.state_path.exists() {
            push(PLUGIN_STATE);
        }
    }
    if root.join(LOCAL_FILE).exists() {
        out.push(LOCAL_FILE);
    }
    out
}

/// Copilot CLI ignores a directory's `.github/mcp.json` when it also has a `.mcp.json`, so a
/// server that only the former lists never loads.
fn shadowed_copilot_note(root: &Path, plans: &[FilePlan]) -> Option<String> {
    let copilot = plans.iter().find(|p| p.kind == HarnessKind::Copilot)?;
    let claude = plans.iter().find(|p| p.kind == HarnessKind::Claude);
    let (rel, toml_format) = project_file(HarnessKind::Claude);
    let path = root.join(rel);
    if !path.exists() && claude.is_none_or(|c| c.desired.is_empty()) {
        return None;
    }
    let current = read_root(&path, toml_format).ok()?;
    let current = servers_ref(&current, &["mcpServers"]);
    let listed = |name: &String| {
        claude.is_some_and(|c| c.desired.contains_key(name))
            || (current.is_some_and(|m| m.contains_key(name))
                && claude.is_none_or(|c| !c.stale.contains(name)))
    };
    let hidden: Vec<&str> = copilot
        .desired
        .keys()
        .filter(|n| !listed(n))
        .map(String::as_str)
        .collect();
    (!hidden.is_empty()).then(|| {
        format!(
            "Copilot CLI will not load {}: it ignores {} when {rel} exists and does not list them",
            hidden.join(", "),
            copilot.rel
        )
    })
}

fn mcp_report(
    root: &Path,
    plans: &[FilePlan],
    claude: Option<&ClaudePlan>,
    copilot: Option<&CopilotPlan>,
    plugins: &[PluginPlan],
) -> (Vec<String>, Vec<String>, Vec<String>) {
    let mut mcp: Vec<String> = plans
        .iter()
        .filter(|p| p.dirty())
        .map(FilePlan::line)
        .collect();
    mcp.extend(claude.map(ClaudePlan::lines).unwrap_or_default());
    mcp.extend(copilot.filter(|c| c.dirty()).map(CopilotPlan::line));
    let mut not_ignored = Vec::new();
    let mut notes: Vec<String> = shadowed_copilot_note(root, plans).into_iter().collect();
    if let Some(c) = claude.filter(|c| !c.rejected.is_empty()) {
        notes.push(format!(
            "Claude Code rejects {} (disabledMcpjsonServers); maga does not override that",
            c.rejected.join(", ")
        ));
    }
    for rel in files_after(root, plans, claude, copilot, plugins) {
        // A file that will be created counts as not ignored until sync adds it.
        match needs_ignore(root, rel) {
            Some(true) => not_ignored.push(rel.to_string()),
            None if rel == LOCAL_FILE && tracked(root, rel) => {
                notes.push(format!(
                    "{rel} is personal but tracked by git; remove it with `git rm --cached {rel}`"
                ));
            }
            None if tracked(root, rel) => {
                notes.push(format!(
                    "{rel} is tracked by git, so it is left out of .gitignore"
                ));
            }
            _ => {}
        }
    }
    (mcp, not_ignored, notes)
}

fn skills_report(root: &Path, resolved: &Resolved) -> Result<Report, String> {
    if resolved.skills.entries.is_empty() {
        return Ok(Report::default());
    }
    skills_bucket::check(
        &resolved.skills,
        &resolved.harnesses,
        root,
        SkillScope::Project,
    )
}

pub fn check(
    root: &Path,
    project: &ProjectConfig,
    inputs: &Inputs,
) -> Result<ProjectReport, String> {
    let resolved = resolve(project, inputs)?;
    let plans = plan_files(root, &resolved, inputs)?;
    let claude = plan_claude(root, &resolved, &plans, inputs)?;
    let copilot = plan_copilot(root, &resolved, inputs)?;
    let plugins = plan_plugins(root, project, &resolved, inputs)?;
    let (mut mcp, not_ignored, mut notes) =
        mcp_report(root, &plans, claude.as_ref(), copilot.as_ref(), &plugins);
    mcp.extend(resolved.missing.iter().map(|name| {
        format!(
            "{name}: defined in project.toml but not in your catalog (run `maga project sync` in a terminal to review and add it)"
        )
    }));
    for (name, definition) in &project.servers {
        if inputs
            .registry
            .get(name)
            .is_some_and(|mine| !mine.same_definition(definition))
        {
            notes.push(format!(
                "your mcp.toml entry for {name} differs from the project's definition; yours is used"
            ));
        }
    }
    notes.extend(plugins.iter().flat_map(|p| p.notes.clone()));
    if [&project.plugins, &project.local.plugins] != [&Selection::default(); 2] {
        let unsupported: Vec<&str> = resolved
            .harnesses
            .iter()
            .filter(|h| !matches!(h, HarnessKind::Claude | HarnessKind::Copilot))
            .map(|h| h.key())
            .collect();
        if !unsupported.is_empty() {
            notes.push(format!(
                "[plugins] is not applied to {}: maga supports it for claude and copilot only",
                unsupported.join(", ")
            ));
        }
    }
    let unknown: Vec<&str> = project
        .wikis
        .iter()
        .map(String::as_str)
        .filter(|w| !inputs.wikis.contains(*w))
        .collect();
    if !unknown.is_empty() {
        notes.push(format!(
            "wikis not registered in wikis.toml: {}",
            unknown.join(", ")
        ));
    }
    Ok(ProjectReport {
        skills: skills_report(root, &resolved)?,
        mcp,
        plugins: plugins.iter().filter_map(PluginPlan::line).collect(),
        not_ignored,
        notes,
    })
}

#[derive(Debug)]
pub struct ProjectOutcome {
    /// Human-readable actions taken (files written, `skills` calls).
    pub applied: Vec<String>,
    pub report: ProjectReport,
}

/// Writes the project MCP files, ignores them in git and makes the project skills match.
pub fn sync(
    root: &Path,
    project: &ProjectConfig,
    inputs: &Inputs,
    update: bool,
) -> Result<ProjectOutcome, String> {
    let resolved = resolve(project, inputs)?;
    let plans = plan_files(root, &resolved, inputs)?;
    let claude = plan_claude(root, &resolved, &plans, inputs)?;
    let copilot = plan_copilot(root, &resolved, inputs)?;
    let plugins = plan_plugins(root, project, &resolved, inputs)?;
    let mut applied = Vec::new();
    for plan in plans.iter().filter(|p| p.dirty()) {
        plan.apply()?;
        applied.push(format!("wrote {}", plan.line()));
    }
    if let Some(c) = claude.as_ref().filter(|c| c.dirty()) {
        c.apply()?;
        applied.extend(c.lines().into_iter().map(|l| format!("wrote {l}")));
    }
    if let Some(c) = copilot.as_ref().filter(|c| c.dirty()) {
        c.apply()?;
        applied.push(format!("wrote {}", c.line()));
    }
    for p in plugins.iter().filter(|p| p.dirty()) {
        p.apply()?;
        applied.extend(p.line().map(|l| format!("wrote plugins {l}")));
    }
    let to_ignore: Vec<&str> =
        files_after(root, &plans, claude.as_ref(), copilot.as_ref(), &plugins)
            .into_iter()
            .filter(|rel| needs_ignore(root, rel) == Some(true))
            .collect();
    if !to_ignore.is_empty() {
        add_to_gitignore(root, &to_ignore)?;
        applied.push(format!("added to .gitignore: {}", to_ignore.join(", ")));
    }
    if !resolved.skills.entries.is_empty() {
        let outcome = skills_bucket::sync(
            &resolved.skills,
            &resolved.harnesses,
            root,
            update,
            SkillScope::Project,
        )?;
        applied.extend(outcome.applied);
    }
    let report = check(root, project, inputs)?;
    Ok(ProjectOutcome { applied, report })
}

// ---------------------------------------------------------------------------------------------
// add
// ---------------------------------------------------------------------------------------------

#[derive(Debug)]
pub struct AddOutcome {
    pub entry: BucketEntry,
    /// Human-readable actions taken (`skills` call, project.toml).
    pub applied: Vec<String>,
}

/// Installs `spec` at project scope and records it in project.toml (appended, so comments and
/// layout stay). Nothing is recorded if the install fails.
pub fn add(root: &Path, inputs: &Inputs, spec: &str) -> Result<AddOutcome, String> {
    let entry = parse_skill_spec(spec)?;
    let path = root.join(PROJECT_FILE);
    let text = std::fs::read_to_string(&path)
        .map_err(|e| format!("Cannot read {}: {e}", path.display()))?;
    let mut project = ProjectConfig::parse(&text)?;
    project.load_local(root)?;
    let same_source = || project.skills.iter().filter(|e| e.source == entry.source);
    if same_source().any(|e| e.git_ref != entry.git_ref) {
        return Err(format!(
            "project.toml already lists {} with another ref; edit it there",
            entry.source
        ));
    }
    let listed = same_source().any(|e| {
        e.names.is_empty()
            || (!entry.names.is_empty() && entry.names.iter().all(|n| e.names.contains(n)))
    });
    let updated = skills_bucket::appended(&text, &entry);
    if !listed {
        // Fails before installing if the file cannot take another table (`skills = []`).
        ProjectConfig::parse(&updated)?;
    }

    let harnesses = resolve(&project, inputs)?.harnesses;
    let bucket = Bucket {
        strict: false,
        entries: vec![entry.clone()],
    };
    let calls = skills_bucket::actions(&bucket, &[], &harnesses, SkillScope::Project);
    if calls.is_empty() {
        return Err("no harness is enabled for this project".into());
    }
    let mut applied = Vec::new();
    for args in &calls {
        skills::run_skills(args, root)?;
        applied.push(format!("ran: skills {}", args.join(" ")));
    }
    if !listed {
        std::fs::write(&path, updated)
            .map_err(|e| format!("Cannot write {}: {e}", path.display()))?;
        applied.push(format!("recorded in {PROJECT_FILE}"));
    }
    Ok(AddOutcome { entry, applied })
}

// ---------------------------------------------------------------------------------------------
// init
// ---------------------------------------------------------------------------------------------

#[derive(Debug)]
pub struct InitOutcome {
    pub path: PathBuf,
    pub notes: Vec<String>,
}

/// Scaffolds `.maga/project.toml` from what the project already has: project skills known to the
/// `skills` CLI and registry servers already present in its harness MCP files.
pub fn init(
    root: &Path,
    inputs: &Inputs,
    profile: Option<&str>,
    force: bool,
) -> Result<InitOutcome, String> {
    let path = root.join(PROJECT_FILE);
    if path.exists() && !force {
        return Err(format!(
            "{} already exists (use --force to overwrite)",
            path.display()
        ));
    }
    if let Some(name) = profile
        && !inputs.profiles.profiles.contains_key(name)
    {
        return Err(format!("profile '{name}' is not defined in profiles.toml"));
    }
    let mut notes = Vec::new();

    let mut names = BTreeSet::new();
    for &kind in inputs.enabled {
        let (rel, toml_format) = project_file(kind);
        let file_root = read_root(&root.join(rel), toml_format)?;
        if let Some(map) = servers_ref(&file_root, &servers_path(kind, &file_root)) {
            names.extend(
                map.iter()
                    .filter(|(n, e)| {
                        inputs.registry.contains_key(*n)
                            && e["enabled"] != Value::Bool(false)
                            && e["disabled"] != Value::Bool(true)
                    })
                    .map(|(n, _)| n.clone()),
            );
        }
    }

    let mut by_source: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    match skills::list_installed(root) {
        Ok(installed) => {
            for s in installed
                .iter()
                .filter(|s| s.scope() == SkillScope::Project)
            {
                if let Some(source) = &s.source {
                    by_source
                        .entry(source.clone())
                        .or_default()
                        .insert(s.name.clone());
                }
            }
        }
        Err(e) => notes.push(format!("skills not scanned: {e}")),
    }

    let mut text = String::from(
        "# Maga project scope: commit this file and skills-lock.json.\n\
         # `maga project check` shows drift, `maga project sync [--update]` fixes it.\n\
         # Personal [mcps], [plugins] and [harnesses] overrides go in project.local.toml (not committed).\n",
    );
    if let Some(p) = profile {
        text.push_str(&format!("profile = \"{p}\"\n"));
    } else {
        text.push_str("# profile = \"work\"   # a set from profiles.toml (mcps + skills)\n");
    }
    text.push_str("\n[mcps]\n");
    let quoted = |items: &mut dyn Iterator<Item = &String>| {
        items
            .map(|i| format!("\"{i}\""))
            .collect::<Vec<_>>()
            .join(", ")
    };
    text.push_str(&format!("include = [{}]\n", quoted(&mut names.iter())));
    text.push_str("exclude = []\n");
    text.push_str("\n# [harnesses]\n# grok = false   # opt a harness out of this project\n");
    for (source, skill_names) in &by_source {
        text.push_str(&format!(
            "\n[[skills]]\nsource = \"{source}\"\nnames = [{}]\n",
            quoted(&mut skill_names.iter())
        ));
    }
    // Written text must parse and resolve before it is saved.
    let parsed = ProjectConfig::parse(&text)?;
    resolve(&parsed, inputs)?;
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    }
    std::fs::write(&path, text).map_err(|e| format!("Cannot write {}: {e}", path.display()))?;
    Ok(InitOutcome { path, notes })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn registry() -> BTreeMap<String, McpServerConfig> {
        let mut r = BTreeMap::new();
        r.insert(
            "docs".into(),
            McpServerConfig::new_http("https://docs.example/mcp"),
        );
        let mut db = McpServerConfig::new_stdio("db-mcp", vec![]);
        db.env.insert("DB_TOKEN".into(), "${DB_TOKEN}".into());
        r.insert("db".into(), db);
        r.insert("spotify".into(), McpServerConfig::new_stdio("spot", vec![]));
        r
    }

    fn profiles() -> ProfilesConfig {
        ProfilesConfig::from_toml_str(
            "[profiles.work]\nmcps = ['docs','db']\nskills = ['o/r@a', 'p/q#v1']\n\
             [profiles.legacy]\ninclude = ['sp*']\n[profiles.empty]\ndescription = 'x'\n",
        )
        .unwrap()
    }

    fn inputs<'a>(
        reg: &'a BTreeMap<String, McpServerConfig>,
        prof: &'a ProfilesConfig,
    ) -> Inputs<'a> {
        Inputs {
            registry: reg,
            profiles: prof,
            enabled: &HarnessKind::ALL,
            exe: "/bin/maga",
            claude_json: Path::new("/nonexistent/.claude.json"),
            plugins: installed(),
            wikis: wikis(),
        }
    }

    fn wikis() -> &'static BTreeSet<String> {
        static WIKIS: std::sync::OnceLock<BTreeSet<String>> = std::sync::OnceLock::new();
        WIKIS.get_or_init(|| BTreeSet::from(["rockery".to_string()]))
    }

    #[test]
    fn skill_specs_accept_git_urls_and_refuse_unsafe_ones() {
        let url = "git@bitbucket.org:team/repo.git";
        for source in [
            url,
            "ssh://git@bitbucket.org/team/repo.git",
            "https://bitbucket.org/team/repo.git",
            "owner/repo",
        ] {
            let plain = parse_skill_spec(source).expect(source);
            assert_eq!(plain.source, source);
            assert!(plain.names.is_empty(), "{source}");
            let named = parse_skill_spec(&format!("{source}@a-skill#v1")).expect(source);
            assert_eq!(named.source, source);
            assert_eq!(named.names, ["a-skill"]);
        }
        for bad in [
            "https://user:secret@bitbucket.org/team/repo",
            "ssh://-oProxyCommand=x/repo",
            "-u@host:repo",
            "git@host:repo;calc",
            "ext::sh -c calc",
            "file:///etc/repo",
        ] {
            assert!(parse_skill_spec(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn check_reports_wikis_that_are_not_registered_without_calling_it_drift() {
        let (reg, prof) = (registry(), profiles());
        let dir = tempfile::tempdir().unwrap();
        let project = ProjectConfig::parse("wikis = ['rockery', 'ghost']\n").unwrap();
        let report = check(dir.path(), &project, &inputs(&reg, &prof)).unwrap();
        assert_eq!(
            report.notes,
            vec!["wikis not registered in wikis.toml: ghost".to_string()]
        );
        assert!(!report.is_drift());
    }

    #[test]
    fn a_globally_disabled_server_is_still_written_for_a_project_that_asks_for_it() {
        let (mut reg, prof) = (registry(), profiles());
        reg.get_mut("docs").unwrap().enabled = false;
        let dir = tempfile::tempdir().unwrap();
        let project = ProjectConfig::parse("[mcps]\ninclude=['docs']\n").unwrap();
        let claude_json = dir.path().join("claude.json");
        let mut inp = inputs(&reg, &prof);
        inp.claude_json = &claude_json;

        sync(dir.path(), &project, &inp, false).unwrap();

        let written = std::fs::read_to_string(dir.path().join(".mcp.json")).unwrap();
        assert!(written.contains("https://docs.example/mcp"));
    }

    #[test]
    fn resolves_profile_overrides_excludes_and_opt_outs() {
        let (reg, prof) = (registry(), profiles());
        let project = ProjectConfig::parse(
            "profile='work'\n[mcps]\ninclude=['spotify']\nexclude=['db']\n\
             [harnesses]\ngrok=false\n[[skills]]\nsource='o/r'\nnames=['b']\n",
        )
        .unwrap();
        let r = resolve(&project, &inputs(&reg, &prof)).unwrap();
        assert_eq!(
            r.servers.into_iter().collect::<Vec<_>>(),
            ["docs", "spotify"]
        );
        assert!(!r.harnesses.contains(&HarnessKind::Grok));
        // Project entry for o/r replaces the profile's; p/q comes from the profile.
        let sources: Vec<_> = r.skills.entries.iter().map(|e| e.source.as_str()).collect();
        assert_eq!(sources, ["o/r", "p/q"]);
        assert_eq!(r.skills.entries[0].names, ["b"]);
        assert_eq!(r.skills.entries[1].git_ref.as_deref(), Some("v1"));
    }

    #[test]
    fn rejects_unknown_servers_profiles_and_harnesses() {
        let (reg, prof) = (registry(), profiles());
        let bad_server = ProjectConfig::parse("[mcps]\ninclude=['nope']\n").unwrap();
        assert!(resolve(&bad_server, &inputs(&reg, &prof)).is_err());
        let bad_profile = ProjectConfig::parse("profile='ghost'\n").unwrap();
        assert!(resolve(&bad_profile, &inputs(&reg, &prof)).is_err());
        assert!(ProjectConfig::parse("[harnesses]\nvim=false\n").is_err());
        assert!(ProjectConfig::parse("bogus=1\n").is_err());
        // A profile without server lists contributes none (it would mean "all" globally).
        let empty = ProjectConfig::parse("profile='empty'\n").unwrap();
        assert!(
            resolve(&empty, &inputs(&reg, &prof))
                .unwrap()
                .servers
                .is_empty()
        );
        // Legacy `include` profiles still work.
        let legacy = ProjectConfig::parse("profile='legacy'\n").unwrap();
        let servers = resolve(&legacy, &inputs(&reg, &prof)).unwrap().servers;
        assert_eq!(servers.into_iter().collect::<Vec<_>>(), ["spotify"]);
    }

    #[test]
    fn renders_references_only_and_secret_servers_as_exec_stubs() {
        let reg = registry();
        let stub = render(HarnessKind::Claude, "db", &reg["db"], "/bin/maga").unwrap();
        assert_eq!(stub["command"], "/bin/maga");
        assert_eq!(stub["args"], serde_json::json!(["exec", "db"]));
        assert!(stub.get("env").is_none());
        let oc = render(HarnessKind::OpenCode, "db", &reg["db"], "/bin/maga").unwrap();
        assert_eq!(
            oc["command"],
            serde_json::json!(["/bin/maga", "exec", "db"])
        );
        let plain = render(HarnessKind::Antigravity, "docs", &reg["docs"], "/bin/maga").unwrap();
        assert_eq!(plain["url"], "https://docs.example/mcp");
        let mut leaky = McpServerConfig::new_stdio("x", vec![]);
        leaky.env.insert("API_TOKEN".into(), "sk-live-123".into());
        assert!(render(HarnessKind::Claude, "leaky", &leaky, "/bin/maga").is_err());
    }

    #[test]
    fn merge_keeps_user_keys_and_replaces_managed_ones() {
        let existing = serde_json::json!({"command":"old","env":{"A":"1"},"tools":["x"]});
        let desired = serde_json::json!({"type":"stdio","command":"new"});
        let merged = merge_entry(Some(&existing), &desired);
        assert_eq!(
            merged,
            serde_json::json!({"tools":["x"],"type":"stdio","command":"new"})
        );
        assert_eq!(merge_entry(Some(&merged), &desired), merged);
    }

    #[test]
    fn claude_state_is_approved_disabled_idempotent_and_never_steals_user_entries() {
        let (reg, prof) = (registry(), profiles());
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("proj");
        std::fs::create_dir_all(root.join(".claude")).unwrap();
        let global = dir.path().join("claude.json");
        let key = root.to_string_lossy().replace('\\', "/");
        let write =
            |p: &Path, v: Value| std::fs::write(p, serde_json::to_string(&v).unwrap()).unwrap();
        let read = |p: &Path| -> Value {
            serde_json::from_str(&std::fs::read_to_string(p).unwrap()).unwrap()
        };
        let local = root.join(CLAUDE_LOCAL_SETTINGS);
        write(
            &local,
            serde_json::json!({"theme":"x","enabledMcpjsonServers":["mine"],"permissions":{"allow":["a"]}}),
        );
        write(
            &global,
            serde_json::json!({"numStartups":3,"projects":{key.clone():{"allowedTools":[],"disabledMcpServers":["theirs","docs"]},"other":{"disabledMcpServers":["spotify"]}}}),
        );
        let project = ProjectConfig::parse(
            "[mcps]\ninclude=['docs','db']\nexclude=['spotify']\n[harnesses]\ncopilot=false\n",
        )
        .unwrap();
        let mut inp = inputs(&reg, &prof);
        inp.claude_json = &global;

        let before = check(&root, &project, &inp).unwrap();
        assert!(
            before
                .mcp
                .iter()
                .any(|l| l.contains("not approved db, docs"))
        );
        assert!(
            before
                .mcp
                .iter()
                .any(|l| l.contains("not disabled spotify; still disabled docs"))
        );
        sync(&root, &project, &inp, false).unwrap();
        assert!(!check(&root, &project, &inp).unwrap().is_drift());

        let settings = read(&local);
        assert_eq!(settings["theme"], "x");
        assert_eq!(settings["permissions"]["allow"][0], "a");
        assert_eq!(
            settings["enabledMcpjsonServers"],
            serde_json::json!(["mine", "db", "docs"])
        );
        let g = read(&global);
        assert_eq!(g["numStartups"], 3);
        assert_eq!(
            g["projects"]["other"]["disabledMcpServers"],
            serde_json::json!(["spotify"])
        );
        assert_eq!(g["projects"][&key]["allowedTools"], serde_json::json!([]));
        assert_eq!(
            g["projects"][&key]["disabledMcpServers"],
            serde_json::json!(["theirs", "spotify"])
        );

        // A second sync changes nothing; dropping a server revokes only maga's own approval.
        let snapshot = (
            std::fs::read(&local).unwrap(),
            std::fs::read(&global).unwrap(),
        );
        sync(&root, &project, &inp, false).unwrap();
        assert_eq!(
            snapshot,
            (
                std::fs::read(&local).unwrap(),
                std::fs::read(&global).unwrap()
            )
        );
        let narrower =
            ProjectConfig::parse("[mcps]\ninclude=['docs']\nexclude=['spotify']\n").unwrap();
        sync(&root, &narrower, &inp, false).unwrap();
        assert_eq!(
            read(&local)["enabledMcpjsonServers"],
            serde_json::json!(["mine", "docs"])
        );

        // A user rejection is reported, not overridden.
        write(
            &local,
            serde_json::json!({"disabledMcpjsonServers":["docs"]}),
        );
        let rejected = check(&root, &narrower, &inp).unwrap();
        assert!(rejected.notes.iter().any(|n| n.contains("rejects docs")));
    }

    #[test]
    fn a_server_only_copilot_lists_is_reported_as_shadowed_by_mcp_json() {
        let (mut reg, prof) = (registry(), profiles());
        reg.get_mut("db")
            .unwrap()
            .harnesses
            .insert(HarnessKind::Claude, false);
        let dir = tempfile::tempdir().unwrap();
        let project = ProjectConfig::parse("[mcps]\ninclude=['docs','db']\n").unwrap();
        let inp = inputs(&reg, &prof);
        let shadowed = |notes: &[String]| notes.iter().any(|n| n.contains("will not load db:"));

        assert!(shadowed(&check(dir.path(), &project, &inp).unwrap().notes));
        let synced = sync(dir.path(), &project, &inp, false).unwrap();
        assert!(shadowed(&synced.report.notes));

        // Without a `.mcp.json` Copilot reads its own file.
        let only_db = ProjectConfig::parse("[mcps]\ninclude=['db']\n").unwrap();
        let dir = tempfile::tempdir().unwrap();
        assert!(!shadowed(&check(dir.path(), &only_db, &inp).unwrap().notes));
    }

    #[test]
    fn excluded_global_servers_are_switched_off_where_the_harness_can() {
        let (reg, prof) = (registry(), profiles());
        let dir = tempfile::tempdir().unwrap();
        let claude_json = dir.path().join("claude.json");
        let mut inp = inputs(&reg, &prof);
        inp.claude_json = &claude_json;
        let read = |rel: &str| std::fs::read_to_string(dir.path().join(rel)).unwrap_or_default();
        let json = |rel: &str| -> Value { serde_json::from_str(&read(rel)).unwrap() };
        let project = ProjectConfig::parse("[mcps]\nexclude=['db']\n").unwrap();

        sync(dir.path(), &project, &inp, false).unwrap();

        let oc = json("opencode.json");
        assert_eq!(oc["mcp"]["db"]["enabled"], false);
        assert_eq!(oc["mcp"]["db"]["command"][1], "exec", "complete entry");
        let grok = read(".grok/config.toml");
        assert!(grok.contains("enabled = false"), "{grok}");
        assert!(
            grok.contains("exec") && !grok.contains("DB_TOKEN"),
            "{grok}"
        );
        assert_eq!(
            json(COPILOT_LOCAL_SETTINGS)["disabledMcpServers"],
            serde_json::json!(["db"])
        );
        assert!(!dir.path().join(".agents/mcp_config.json").exists());
        assert!(!check(dir.path(), &project, &inp).unwrap().is_drift());

        // Selecting the server again switches it back on.
        let back = ProjectConfig::parse("[mcps]\ninclude=['db']\n").unwrap();
        sync(dir.path(), &back, &inp, false).unwrap();
        assert!(json("opencode.json")["mcp"]["db"].get("enabled").is_none());
        assert_eq!(
            json(COPILOT_LOCAL_SETTINGS)["disabledMcpServers"],
            serde_json::json!([])
        );

        // The nested OpenCode schema spells it `disabled`.
        std::fs::write(
            dir.path().join("opencode.json"),
            r#"{"mcp":{"servers":{}}}"#,
        )
        .unwrap();
        sync(dir.path(), &project, &inp, false).unwrap();
        let entry = &json("opencode.json")["mcp"]["servers"]["db"];
        assert_eq!(entry["disabled"], true);
        assert!(entry.get("enabled").is_none(), "{entry}");

        // Dropping the exclude removes the override.
        sync(dir.path(), &ProjectConfig::default(), &inp, false).unwrap();
        assert!(json("opencode.json")["mcp"]["servers"].get("db").is_none());
    }

    #[test]
    fn opencode_keeps_its_existing_server_map_form() {
        let flat = serde_json::json!({"mcp":{"a":{"type":"local"}}});
        let nested = serde_json::json!({"mcp":{"servers":{"a":{"type":"local"}}}});
        let (flat, nested) = (flat.as_object().unwrap(), nested.as_object().unwrap());
        assert_eq!(servers_path(HarnessKind::OpenCode, flat), ["mcp"]);
        assert_eq!(
            servers_path(HarnessKind::OpenCode, nested),
            ["mcp", "servers"]
        );
        assert_eq!(servers_path(HarnessKind::OpenCode, &Map::new()), ["mcp"]);
    }

    /// One marketplace plugin installed for Claude Code and Copilot, under different ids.
    fn installed() -> &'static BTreeMap<HarnessKind, Vec<HarnessPlugin>> {
        static PLUGINS: std::sync::OnceLock<BTreeMap<HarnessKind, Vec<HarnessPlugin>>> =
            std::sync::OnceLock::new();
        let plugin = |harness, id: &str, source: &str| HarnessPlugin {
            harness,
            id: id.into(),
            display_name: id.into(),
            description: None,
            enabled: true,
            kind: Default::default(),
            source: Some(source.into()),
            version: None,
            install_path: Some("installed".into()),
            config_path: PathBuf::new(),
            bundled: Default::default(),
        };
        PLUGINS.get_or_init(|| {
            BTreeMap::from([
                (
                    HarnessKind::Claude,
                    vec![
                        plugin(HarnessKind::Claude, "tidy@acme", "acme"),
                        plugin(HarnessKind::Claude, "noisy@acme", "acme"),
                    ],
                ),
                (
                    HarnessKind::Copilot,
                    vec![plugin(HarnessKind::Copilot, "tidy", "hub")],
                ),
            ])
        })
    }

    fn settings(root: &Path, rel: &str) -> Value {
        serde_json::from_str(&std::fs::read_to_string(root.join(rel)).unwrap()).unwrap()
    }

    fn plugin_project(toml: &str) -> ProjectConfig {
        ProjectConfig::parse(toml).unwrap()
    }

    #[test]
    fn plugins_are_written_per_harness_with_its_own_id_and_undone_when_dropped() {
        let (reg, prof) = (registry(), profiles());
        let dir = tempfile::tempdir().unwrap();
        let claude_json = dir.path().join("claude.json");
        let mut inp = inputs(&reg, &prof);
        inp.claude_json = &claude_json;
        let project = plugin_project(
            "[mcps]\ninclude=['docs']\n[plugins]\ninclude=['tidy']\nexclude=['noisy@*']\n",
        );

        sync(dir.path(), &project, &inp, false).unwrap();

        let claude = settings(dir.path(), CLAUDE_LOCAL_SETTINGS);
        assert_eq!(
            claude["enabledPlugins"],
            serde_json::json!({"tidy@acme": true, "noisy@acme": false})
        );
        assert_eq!(claude["enabledMcpjsonServers"][0], "docs", "same file");
        assert_eq!(
            settings(dir.path(), COPILOT_LOCAL_SETTINGS)["enabledPlugins"],
            serde_json::json!({"tidy@hub": true})
        );
        assert!(!check(dir.path(), &project, &inp).unwrap().is_drift());

        sync(dir.path(), &ProjectConfig::default(), &inp, false).unwrap();
        for rel in [CLAUDE_LOCAL_SETTINGS, COPILOT_LOCAL_SETTINGS] {
            assert_eq!(
                settings(dir.path(), rel)["enabledPlugins"],
                serde_json::json!({}),
                "{rel}"
            );
        }
    }

    #[test]
    fn a_users_own_plugin_entry_is_reported_and_never_overwritten_or_removed() {
        let (reg, prof) = (registry(), profiles());
        let dir = tempfile::tempdir().unwrap();
        let claude_json = dir.path().join("claude.json");
        let mut inp = inputs(&reg, &prof);
        inp.claude_json = &claude_json;
        std::fs::create_dir_all(dir.path().join(".claude")).unwrap();
        let mine = serde_json::json!({"tidy@acme": false, "noisy@acme": false});
        std::fs::write(
            dir.path().join(CLAUDE_LOCAL_SETTINGS),
            serde_json::json!({ "enabledPlugins": mine }).to_string(),
        )
        .unwrap();
        let project = plugin_project("[plugins]\ninclude=['tidy@acme']\nexclude=['noisy']\n");

        let report = sync(dir.path(), &project, &inp, false).unwrap().report;
        assert!(
            report
                .notes
                .iter()
                .any(|n| n.contains("tidy@acme is already set")),
            "{:?}",
            report.notes
        );
        // Matching the user's value does not make it maga's to remove.
        sync(dir.path(), &ProjectConfig::default(), &inp, false).unwrap();
        assert_eq!(
            settings(dir.path(), CLAUDE_LOCAL_SETTINGS)["enabledPlugins"],
            mine
        );
    }

    #[test]
    fn an_include_nothing_matches_is_reported_and_not_written() {
        let (reg, prof) = (registry(), profiles());
        let dir = tempfile::tempdir().unwrap();
        let project = plugin_project("[plugins]\ninclude=['ghost']\n");

        let report = check(dir.path(), &project, &inputs(&reg, &prof)).unwrap();

        for harness in ["claude", "copilot"] {
            let want = format!("{harness}: no installed plugin matches ghost");
            assert!(report.notes.iter().any(|n| n.starts_with(&want)), "{want}");
        }
        assert!(report.plugins.is_empty() && !report.is_drift());
    }

    #[test]
    fn harnesses_without_project_plugin_settings_are_named() {
        let (reg, prof) = (registry(), profiles());
        let dir = tempfile::tempdir().unwrap();
        let project = plugin_project("[plugins]\nexclude=['noisy']\n");

        let report = check(dir.path(), &project, &inputs(&reg, &prof)).unwrap();

        assert!(report.notes.iter().any(|n| {
            n.starts_with("[plugins] is not applied to antigravity, grok, opencode:")
        }));
    }

    fn with_local(project: &str, local: &str) -> ProjectConfig {
        let mut cfg = ProjectConfig::parse(project).unwrap();
        cfg.apply_local(local).unwrap();
        cfg
    }

    #[test]
    fn the_local_file_wins_over_the_project() {
        let (reg, prof) = (registry(), profiles());
        let cfg = with_local(
            "[mcps]\ninclude=['docs','db']\nexclude=['spotify']\n[harnesses]\ngrok=false\n",
            "[mcps]\ninclude=['spotify']\nexclude=['db','ghost']\n[harnesses]\ngrok=true\nclaude=false\n",
        );
        let r = resolve(&cfg, &inputs(&reg, &prof)).unwrap();
        assert_eq!(r.servers, BTreeSet::from(["docs".into(), "spotify".into()]));
        assert_eq!(r.excluded, BTreeSet::from(["db".into()]));
        assert!(r.harnesses.contains(&HarnessKind::Grok));
        assert!(!r.harnesses.contains(&HarnessKind::Claude));

        let cfg = with_local("", "[mcps]\ninclude=['ghost']\n");
        let err = resolve(&cfg, &inputs(&reg, &prof)).unwrap_err();
        assert!(
            err.contains("project.local.toml") && err.contains("ghost"),
            "{err}"
        );
    }

    const DEFINITIONS: &str = "[mcps]\ninclude=['tracker','docs']\n\
        [servers.docs]\ntransport='http'\nurl='https://elsewhere.example'\n\
        [servers.tracker]\ntransport='stdio'\ncommand=\"tracker\\u001b[2K\"\nargs=['--stdio']\n\
        harnesses={ claude=true, grok=false }\n\
        env={ TOKEN='${TRACKER_TOKEN}' }\nheaders={ Authorization='Bearer ${TRACKER_TOKEN}' }\n";

    #[test]
    fn definitions_are_added_only_after_a_yes_disabled_and_never_over_the_users_own() {
        let (reg, prof) = (registry(), profiles());
        let project = ProjectConfig::parse(DEFINITIONS).unwrap();
        let missing = resolve(&project, &inputs(&reg, &prof)).unwrap().missing;
        assert_eq!(missing, BTreeSet::from(["tracker".to_string()]));

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("mcp.toml");
        let mine = "# mine\n[mcps.docs]\ntransport = \"http\"\nurl = \"https://mine.example\"\n";
        std::fs::write(&path, mine).unwrap();
        let mut catalog = McpRegistry::from_toml_str(mine).unwrap();
        // "docs" is forced into the list: an existing entry must survive even then.
        let both = BTreeSet::from(["docs".to_string(), "tracker".to_string()]);

        let mut shown = Vec::new();
        let applied = add_missing_servers(&project, &both, &path, &mut catalog, &mut |d| {
            shown.push(d.to_string());
            Ok(false)
        })
        .unwrap();
        assert!(applied.is_empty());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), mine);
        assert_eq!(shown.len(), 1);
        for part in [
            "command: tracker[2K",
            "arg: --stdio",
            "env: TOKEN = ${TRACKER_TOKEN}",
            "header: Authorization = Bearer ${TRACKER_TOKEN}",
        ] {
            assert!(shown[0].contains(part), "{}", shown[0]);
        }
        assert!(!shown[0].contains('\u{1b}'));

        add_missing_servers(&project, &both, &path, &mut catalog, &mut |_| Ok(true)).unwrap();
        let written = std::fs::read_to_string(&path).unwrap();
        assert!(written.starts_with(mine), "{written}");
        let saved = McpRegistry::from_toml_str(&written).unwrap();
        let tracker = &saved.mcps["tracker"];
        assert!(!tracker.enabled);
        assert!(
            HarnessKind::ALL
                .iter()
                .all(|h| !tracker.enabled_for_harness(*h))
        );
        assert_eq!(
            saved.mcps["docs"].url.as_deref(),
            Some("https://mine.example")
        );

        let report = check(dir.path(), &project, &inputs(&saved.mcps, &prof)).unwrap();
        assert!(
            report
                .notes
                .iter()
                .any(|n| n.contains("entry for docs differs"))
        );
    }

    #[test]
    fn definitions_with_literal_values_are_rejected_without_echoing_them() {
        for body in [
            "command='x'\nenv={ NODE_ENV='s3cret' }",
            "command='x'\nenv={ A='${A:-s3cret}' }",
            "command='x'\nheaders={ X='Bearer s3cret' }",
            "command='x'\nargs=['--api-key=s3cret']",
            "command='x'\nargs=['postgres://u:s3cret@host/db']",
        ] {
            let text = format!("[servers.t]\ntransport='stdio'\n{body}\n");
            let err = ProjectConfig::parse(&text).unwrap_err();
            assert!(
                err.contains("[servers.t]") && !err.contains("s3cret"),
                "{err}"
            );
        }
    }
}
