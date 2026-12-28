use crate::domain::agy::AgyDocument;
use crate::domain::claude::ClaudeDocument;
use crate::domain::copilot::CopilotDocument;
use crate::domain::grok::GrokDocument;
use crate::domain::model::{
    DEFAULT_AGY_CONFIG_PATH, DEFAULT_CLAUDE_CONFIG_PATH, DEFAULT_COPILOT_CONFIG_PATH,
    DEFAULT_GROK_CONFIG_PATH, DEFAULT_OPENCODE_CONFIG_PATH, HarnessKind, MagaConfig, McpRegistry,
    McpServerConfig, ProfilesConfig,
};
use crate::domain::opencode::OpenCodeDocument;
use crate::domain::plugins::{HarnessPlugin, PluginsLedger, discover_all_harness_plugins};
use crate::domain::secrets::{
    Delivered, SecretDelivery, delivery_for, exec_stub, is_exec_stub, stub_binary_missing,
    uses_exec,
};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use tempfile::NamedTempFile;

/// Target file paths managed by `maga`.
#[derive(Debug, Clone)]
pub struct StoragePaths {
    /// Versionable preferences (`settings.toml`).
    pub settings_toml: PathBuf,
    /// Machine-specific overrides (`settings.local.toml`, git-ignored).
    pub settings_local_toml: PathBuf,
    /// Pre-split `config.toml`, read once for migration and then moved to `.bak`.
    pub legacy_config_toml: PathBuf,
    pub mcp_toml: PathBuf,
    pub plugins_toml: PathBuf,
    pub profiles_toml: PathBuf,
    pub refs_toml: PathBuf,
    /// Skills bucket (`skills.toml`).
    pub skills_toml: PathBuf,
    pub refs_cache_dir: PathBuf,
    pub agy_json: PathBuf,
    pub claude_json: PathBuf,
    pub copilot_json: PathBuf,
    pub grok_toml: PathBuf,
    pub opencode_json: PathBuf,
    pub agy_overridden: bool,
    pub claude_overridden: bool,
    pub copilot_overridden: bool,
    pub grok_overridden: bool,
    pub opencode_overridden: bool,
    pub isolated: bool,
}

impl StoragePaths {
    pub fn resolve_default() -> Result<Self, String> {
        let home = std::env::home_dir()
            .ok_or_else(|| "Could not determine $HOME directory.".to_string())?;
        let config_root = std::env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|| home.join(".config"));
        let maga_dir = config_root.join("maga");

        let data_root = std::env::var_os("XDG_DATA_HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|| home.join(".local").join("share"));
        let refs_cache_dir = data_root.join("maga").join("refs");

        Ok(Self {
            settings_toml: maga_dir.join("settings.toml"),
            settings_local_toml: maga_dir.join("settings.local.toml"),
            legacy_config_toml: maga_dir.join("config.toml"),
            mcp_toml: maga_dir.join("mcp.toml"),
            plugins_toml: maga_dir.join("plugins.toml"),
            profiles_toml: maga_dir.join("profiles.toml"),
            refs_toml: maga_dir.join("refs.toml"),
            skills_toml: maga_dir.join("skills.toml"),
            refs_cache_dir,
            agy_json: home.join(".gemini").join("config").join("mcp_config.json"),
            claude_json: home.join(".claude.json"),
            copilot_json: home.join(".copilot").join("mcp-config.json"),
            grok_toml: home.join(".grok").join("config.toml"),
            opencode_json: config_root.join("opencode").join("opencode.json"),
            agy_overridden: false,
            claude_overridden: false,
            copilot_overridden: false,
            grok_overridden: false,
            opencode_overridden: false,
            isolated: false,
        })
    }

    /// Creates isolated test paths inside `dir`.
    pub fn in_dir(dir: &Path) -> Self {
        Self {
            settings_toml: dir.join("settings.toml"),
            settings_local_toml: dir.join("settings.local.toml"),
            legacy_config_toml: dir.join("config.toml"),
            mcp_toml: dir.join("mcp.toml"),
            plugins_toml: dir.join("plugins.toml"),
            profiles_toml: dir.join("profiles.toml"),
            refs_toml: dir.join("refs.toml"),
            skills_toml: dir.join("skills.toml"),
            refs_cache_dir: dir.join("refs"),
            agy_json: dir.join("mcp_config.json"),
            claude_json: dir.join(".claude.json"),
            copilot_json: dir.join("mcp-config.json"),
            grok_toml: dir.join("grok_config.toml"),
            opencode_json: dir.join("opencode.json"),
            agy_overridden: false,
            claude_overridden: false,
            copilot_overridden: false,
            grok_overridden: false,
            opencode_overridden: false,
            isolated: true,
        }
    }

    pub fn effective_agy_plugin_config_path(&self, config: &MagaConfig) -> PathBuf {
        let agy_mcp = self.effective_agy_path(config);
        agy_mcp
            .parent()
            .unwrap_or_else(|| Path::new("."))
            .join("config.json")
    }

    pub fn effective_agy_plugins_dir(&self, config: &MagaConfig) -> PathBuf {
        let agy_mcp = self.effective_agy_path(config);
        agy_mcp
            .parent()
            .unwrap_or_else(|| Path::new("."))
            .join("plugins")
    }

    pub fn effective_claude_dir(&self, config: &MagaConfig) -> PathBuf {
        let claude_mcp = self.effective_claude_path(config);
        claude_mcp
            .parent()
            .unwrap_or_else(|| Path::new("."))
            .join(".claude")
    }

    pub fn effective_claude_settings_path(&self, config: &MagaConfig) -> PathBuf {
        self.effective_claude_dir(config).join("settings.json")
    }

    pub fn effective_claude_installed_plugins_path(&self, config: &MagaConfig) -> PathBuf {
        self.effective_claude_dir(config)
            .join("plugins")
            .join("installed_plugins.json")
    }

    pub fn effective_copilot_plugin_config_path(&self, config: &MagaConfig) -> PathBuf {
        let copilot_mcp = self.effective_copilot_path(config);
        copilot_mcp
            .parent()
            .unwrap_or_else(|| Path::new("."))
            .join("config.json")
    }

    pub fn effective_copilot_installed_plugins_dir(&self, config: &MagaConfig) -> PathBuf {
        let copilot_mcp = self.effective_copilot_path(config);
        copilot_mcp
            .parent()
            .unwrap_or_else(|| Path::new("."))
            .join("installed-plugins")
    }

    pub fn effective_grok_installed_plugins_dir(&self, config: &MagaConfig) -> PathBuf {
        let grok_cfg = self.effective_grok_path(config);
        grok_cfg
            .parent()
            .unwrap_or_else(|| Path::new("."))
            .join("installed-plugins")
    }

    pub fn effective_opencode_plugins_dir(&self, config: &MagaConfig) -> PathBuf {
        let opencode_cfg = self.effective_opencode_path(config);
        opencode_cfg
            .parent()
            .unwrap_or_else(|| Path::new("."))
            .join("plugins")
    }

    pub fn effective_harness_path(&self, kind: HarnessKind, config: &MagaConfig) -> PathBuf {
        match kind {
            HarnessKind::Antigravity => self.effective_agy_path(config),
            HarnessKind::Claude => self.effective_claude_path(config),
            HarnessKind::Copilot => self.effective_copilot_path(config),
            HarnessKind::Grok => self.effective_grok_path(config),
            HarnessKind::OpenCode => self.effective_opencode_path(config),
        }
    }

    pub fn effective_agy_path(&self, config: &MagaConfig) -> PathBuf {
        if self.agy_overridden {
            return self.agy_json.clone();
        }
        if let Some(ref custom) = config.tools.antigravity.config_path {
            let trimmed = custom.trim();
            if !trimmed.is_empty() && trimmed != DEFAULT_AGY_CONFIG_PATH {
                return expand_tilde(trimmed);
            }
        }
        self.agy_json.clone()
    }

    pub fn effective_claude_path(&self, config: &MagaConfig) -> PathBuf {
        if self.claude_overridden {
            return self.claude_json.clone();
        }
        if let Some(ref custom) = config.tools.claude.config_path {
            let trimmed = custom.trim();
            if !trimmed.is_empty() && trimmed != DEFAULT_CLAUDE_CONFIG_PATH {
                return expand_tilde(trimmed);
            }
        }
        self.claude_json.clone()
    }

    pub fn effective_copilot_path(&self, config: &MagaConfig) -> PathBuf {
        if self.copilot_overridden {
            return self.copilot_json.clone();
        }
        if let Some(ref custom) = config.tools.copilot.config_path {
            let trimmed = custom.trim();
            if !trimmed.is_empty() && trimmed != DEFAULT_COPILOT_CONFIG_PATH {
                return expand_tilde(trimmed);
            }
        }
        self.copilot_json.clone()
    }

    pub fn effective_grok_path(&self, config: &MagaConfig) -> PathBuf {
        if self.grok_overridden {
            return self.grok_toml.clone();
        }
        if let Some(ref custom) = config.tools.grok.config_path {
            let trimmed = custom.trim();
            if !trimmed.is_empty() && trimmed != DEFAULT_GROK_CONFIG_PATH {
                return expand_tilde(trimmed);
            }
        }
        self.grok_toml.clone()
    }

    pub fn effective_opencode_path(&self, config: &MagaConfig) -> PathBuf {
        if self.opencode_overridden {
            return self.opencode_json.clone();
        }
        if let Some(ref custom) = config.tools.opencode.config_path {
            let trimmed = custom.trim();
            if !trimmed.is_empty() && trimmed != DEFAULT_OPENCODE_CONFIG_PATH {
                return expand_tilde(trimmed);
            }
        }
        self.opencode_json.clone()
    }

    /// Names of the servers maga left out of Claude Code's user scope on its last write.
    fn claude_omitted_path(&self) -> PathBuf {
        self.maga_dir().join(".claude.omitted")
    }

    /// Directory holding `mcp.toml` (`~/.config/maga`).
    pub fn maga_dir(&self) -> PathBuf {
        self.mcp_toml
            .parent()
            .unwrap_or_else(|| Path::new("."))
            .to_path_buf()
    }

    /// One file per secret, referenced by harnesses that support `{file:...}` (OpenCode).
    pub fn secrets_dir(&self) -> PathBuf {
        self.maga_dir().join("secrets")
    }

    /// `.env.local` next to `mcp.toml`: where maga stores secrets it moves out of configs.
    pub fn maga_dotenv_path(&self) -> PathBuf {
        self.mcp_toml
            .parent()
            .unwrap_or_else(|| Path::new("."))
            .join(".env.local")
    }

    /// Copy of `mcp.toml` as maga last wrote it; diffing against it reveals hand edits.
    pub fn mcp_baseline_path(&self) -> PathBuf {
        self.mcp_toml
            .parent()
            .unwrap_or_else(|| Path::new("."))
            .join(".mcp.synced.toml")
    }

    pub fn dotenv_search_paths(&self) -> Vec<PathBuf> {
        if self.isolated {
            return self
                .mcp_toml
                .parent()
                .map(|maga_dir| maga_dir.join(".env.local"))
                .into_iter()
                .collect();
        }

        let mut paths = vec![
            expand_tilde("~/.env.local"),
            expand_tilde("~/.config/maga/.env.local"),
        ];
        if let Some(maga_dir) = self.mcp_toml.parent() {
            let local = maga_dir.join(".env.local");
            if !paths.contains(&local) {
                paths.push(local);
            }
        }
        paths
    }

    pub fn load_env_context(&self) -> BTreeMap<String, String> {
        crate::domain::model::load_env_context(&self.dotenv_search_paths())
    }
}

/// Servers whose definition in `mcp` differs from the copy maga last wrote at `baseline`.
/// Servers missing from the baseline (new ones) are not pinned; no readable baseline pins nothing.
fn hand_edited_servers(mcp: &McpRegistry, baseline: &Path) -> BTreeSet<String> {
    let Some(previous) = fs::read_to_string(baseline)
        .ok()
        .and_then(|text| McpRegistry::from_toml_str(&text).ok())
    else {
        return BTreeSet::new();
    };
    mcp.mcps
        .iter()
        .filter(|(name, cfg)| previous.mcps.get(*name).is_some_and(|old| old != *cfg))
        .map(|(name, _)| name.clone())
        .collect()
}

/// Whether a sync leaves `server` running in `harness`.
fn exported_enabled(
    profiles: &ProfilesConfig,
    active_profile: Option<&str>,
    (name, server): (&str, &McpServerConfig),
    harness: HarnessKind,
    env: &BTreeMap<String, String>,
) -> bool {
    profiles.is_server_active(active_profile, name)
        && server.enabled_for_harness(harness)
        && server.unresolved_env_vars(env).is_empty()
}

/// Inserts or updates `KEY="value"` lines in a dotenv file, keeping every other line.
/// Creates the file (owner-only on Unix) when missing.
pub fn upsert_dotenv(path: &Path, vars: &BTreeMap<String, String>) -> Result<(), String> {
    let existing = fs::read_to_string(path).unwrap_or_default();
    let mut pending: BTreeMap<&String, String> = BTreeMap::new();
    for (k, v) in vars {
        let quoted = crate::domain::model::dotenv_quote(v)
            .ok_or_else(|| format!("Value for {k} cannot be stored in a dotenv file"))?;
        pending.insert(k, quoted);
    }

    let mut lines: Vec<String> = Vec::new();
    for line in existing.lines() {
        let key = line
            .trim()
            .strip_prefix("export ")
            .unwrap_or(line.trim())
            .split_once('=')
            .map(|(k, _)| k.trim());
        match key.and_then(|k| pending.remove_entry(&k.to_string())) {
            Some((k, quoted)) => lines.push(format!("{k}={quoted}")),
            None => lines.push(line.to_string()),
        }
    }
    lines.extend(
        pending
            .into_iter()
            .map(|(k, quoted)| format!("{k}={quoted}")),
    );

    let mut content = lines.join("\n");
    content.push('\n');
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .map_err(|e| format!("Failed to create directory {}: {e}", parent.display()))?;
    }
    #[cfg(unix)]
    if !path.exists() {
        use std::os::unix::fs::OpenOptionsExt;
        fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(path)
            .map_err(|e| format!("Failed to create {}: {e}", path.display()))?;
    }
    fs::write(path, content).map_err(|e| format!("Failed to write {}: {e}", path.display()))
}

/// Merges `vars` into the `env` object of Claude Code's user `settings.json`, keeping every
/// other key. Claude Code copies that block into its process environment, which is where the
/// `${VAR}` references in `~/.claude.json` are resolved from. Unchanged files are not rewritten.
pub fn upsert_claude_settings_env(
    path: &Path,
    vars: &BTreeMap<String, String>,
) -> Result<(), String> {
    let mut root: serde_json::Map<String, serde_json::Value> = match fs::read_to_string(path) {
        Ok(text) if !text.trim().is_empty() => serde_json::from_str(&text)
            .map_err(|e| format!("Invalid Claude settings.json at {}: {e}", path.display()))?,
        _ => serde_json::Map::new(),
    };
    let env = root
        .entry("env")
        .or_insert_with(|| serde_json::Value::Object(serde_json::Map::new()))
        .as_object_mut()
        .ok_or_else(|| format!("`env` in {} is not an object", path.display()))?;
    let mut changed = false;
    for (key, value) in vars {
        if env.get(key).and_then(|v| v.as_str()) != Some(value) {
            env.insert(key.clone(), serde_json::Value::String(value.clone()));
            changed = true;
        }
    }
    if !changed {
        return Ok(());
    }
    let text = serde_json::to_string_pretty(&root)
        .map_err(|e| format!("Failed to serialize {}: {e}", path.display()))?;
    write_atomic_with_backup(path, &format!("{text}\n"))
}

/// Writes one file per secret (`<dir>/<VAR>`, exact bytes, no trailing newline), owner-only on
/// Unix. Files whose content is already right are left alone.
pub fn write_secret_files(dir: &Path, vars: &BTreeMap<String, String>) -> Result<(), String> {
    fs::create_dir_all(dir)
        .map_err(|e| format!("Failed to create directory {}: {e}", dir.display()))?;
    for (name, value) in vars {
        let file = dir.join(name);
        if fs::read_to_string(&file).is_ok_and(|current| current == *value) {
            continue;
        }
        #[cfg(unix)]
        if !file.exists() {
            use std::os::unix::fs::OpenOptionsExt;
            fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(&file)
                .map_err(|e| format!("Failed to create {}: {e}", file.display()))?;
        }
        fs::write(&file, value).map_err(|e| format!("Failed to write {}: {e}", file.display()))?;
    }
    Ok(())
}

pub fn expand_tilde(path_str: &str) -> PathBuf {
    if let Some(rest) = path_str
        .strip_prefix("~/")
        .or_else(|| path_str.strip_prefix("~\\"))
        && let Some(home) = std::env::home_dir()
    {
        return home.join(rest);
    }
    PathBuf::from(path_str)
}

/// Loaded state from disk for general `maga` config, canonical MCP registry, and all harnesses.
#[derive(Debug, Clone, Default)]
pub struct LoadedConfigs {
    pub config: MagaConfig,
    pub config_exists: bool,
    pub config_needs_save: bool,
    pub mcp: McpRegistry,
    pub mcp_exists: bool,
    pub mcp_had_spaced_keys: bool,
    pub plugins_ledger: PluginsLedger,
    pub plugins_ledger_exists: bool,
    pub plugins_ledger_needs_save: bool,
    pub profiles: ProfilesConfig,
    pub profiles_exists: bool,
    pub profiles_needs_save: bool,
    pub refs: crate::domain::refs::RefsRegistry,
    pub refs_exists: bool,
    pub harness_plugins: BTreeMap<HarnessKind, Vec<HarnessPlugin>>,
    pub agy: AgyDocument,
    pub claude: ClaudeDocument,
    pub copilot: CopilotDocument,
    pub grok: GrokDocument,
    pub opencode: OpenCodeDocument,
    /// Servers whose secrets were written literally into a harness config on the last sync
    /// (the harness has no documented env/file mechanism).
    pub secret_literals: BTreeMap<HarnessKind, Vec<String>>,
    /// Servers whose `mcp.toml` definition differs from what maga last wrote (edited by hand).
    pub pinned_servers: BTreeSet<String>,
}

impl LoadedConfigs {
    pub fn harness_servers(&self, kind: HarnessKind) -> &BTreeMap<String, McpServerConfig> {
        match kind {
            HarnessKind::Antigravity => &self.agy.servers,
            HarnessKind::Claude => &self.claude.servers,
            HarnessKind::Copilot => &self.copilot.servers,
            HarnessKind::Grok => &self.grok.servers,
            HarnessKind::OpenCode => &self.opencode.servers,
        }
    }

    /// True when an enabled harness still holds a copy of a canonical server with its
    /// `${VAR}` references resolved to secret values, in a harness that should keep references.
    pub fn harness_has_resolved_secrets(
        &self,
        canonical: &BTreeMap<String, McpServerConfig>,
        env: &BTreeMap<String, String>,
    ) -> bool {
        HarnessKind::ALL
            .into_iter()
            .filter(|kind| self.config.tools.is_enabled(*kind))
            // Literal-delivery harnesses legitimately hold resolved values.
            .filter(|kind| {
                crate::domain::secrets::delivery(*kind)
                    != crate::domain::secrets::SecretDelivery::Literal
            })
            .any(|kind| {
                self.harness_servers(kind).iter().any(|(name, server)| {
                    canonical.get(name).is_some_and(|c| {
                        if crate::domain::secrets::delivery(kind)
                            == crate::domain::secrets::SecretDelivery::SettingsEnv
                        {
                            server.is_resolved_copy_of(c, env)
                        } else {
                            server.has_resolved_env_or_headers(c, env)
                        }
                    })
                })
            })
    }

    pub fn harness_has_raw_spaced_keys(&self, kind: HarnessKind) -> bool {
        match kind {
            HarnessKind::Antigravity => self.agy.has_raw_spaced_keys(),
            HarnessKind::Claude => self.claude.has_raw_spaced_keys(),
            HarnessKind::Copilot => self.copilot.has_raw_spaced_keys(),
            HarnessKind::Grok => self.grok.has_raw_spaced_keys(),
            HarnessKind::OpenCode => self.opencode.has_raw_spaced_keys(),
        }
    }

    /// Claude Code's user scope omits servers that are off, so their absence says nothing: stand
    /// in with the catalog copy, or it would read as drift or as the user deleting them.
    pub fn fill_omitted(&self, kind: HarnessKind, servers: &mut BTreeMap<String, McpServerConfig>) {
        if kind != HarnessKind::Claude {
            return;
        }
        for (name, server) in &self.mcp.mcps {
            if self.claude.omitted.contains(name) || !server.enabled_for_harness(kind) {
                servers
                    .entry(name.clone())
                    .or_insert_with(|| server.clone());
            }
        }
    }

    /// True when Claude Code's user scope does not list exactly the servers that are on for it.
    pub fn claude_scope_is_stale(&self, env: &BTreeMap<String, String>) -> bool {
        let active = self
            .config
            .active_profile
            .as_deref()
            .or(self.profiles.active.as_deref());
        self.config.tools.claude.enabled
            && self.mcp.mcps.iter().any(|(name, server)| {
                let on = exported_enabled(
                    &self.profiles,
                    active,
                    (name, server),
                    HarnessKind::Claude,
                    env,
                );
                on != self.claude.servers.contains_key(name)
            })
    }

    pub fn enabled_harness_servers(&self) -> Vec<(HarnessKind, BTreeMap<String, McpServerConfig>)> {
        HarnessKind::ALL
            .into_iter()
            .filter(|k| self.config.tools.is_enabled(*k))
            .map(|k| {
                // A `maga exec <name>` entry stands for the canonical server it launches.
                let mut servers = self.harness_servers(k).clone();
                for (name, server) in &mut servers {
                    if let Some(canon) = self.mcp.mcps.get(name)
                        && is_exec_stub(server, name)
                    {
                        *server = McpServerConfig {
                            enabled: server.enabled,
                            description: server.description.clone(),
                            harnesses: server.harnesses.clone(),
                            project_policy: server.project_policy,
                            ..canon.clone()
                        };
                    }
                }
                // A stub whose canonical server is gone carries no definition: importing it would
                // make `maga exec <name>` launch itself, so it is left alone.
                servers.retain(|name, server| {
                    !is_exec_stub(server, name) || self.mcp.mcps.contains_key(name)
                });
                self.fill_omitted(k, &mut servers);
                (k, servers)
            })
            .collect()
    }

    /// Enabled harnesses whose entries disagree with their exec opt-in: a secret-referencing
    /// server that is not a `maga exec` stub while opted in, or a stub while opted out.
    pub fn exec_unconverged_harnesses(&self) -> Vec<HarnessKind> {
        HarnessKind::ALL
            .into_iter()
            .filter(|k| self.config.tools.is_enabled(*k))
            .filter(|k| {
                let opted_in = self.config.tools.get(*k).secrets_via_exec;
                self.harness_servers(*k).iter().any(|(name, server)| {
                    self.mcp.mcps.get(name).is_some_and(|canon| {
                        is_exec_stub(server, name) != (opted_in && uses_exec(canon))
                            || stub_binary_missing(server, name)
                    })
                })
            })
            .collect()
    }

    /// Warnings for harnesses in exec mode, by server and variable name only (never values):
    /// secrets still in plaintext on disk.
    pub fn exec_mode_report(&self, paths: &StoragePaths) -> Vec<String> {
        let mut report = Vec::new();
        for kind in HarnessKind::ALL {
            if !self.config.tools.is_enabled(kind) || !self.config.tools.get(kind).secrets_via_exec
            {
                continue;
            }
            let file = paths.effective_harness_path(kind, &self.config);
            let mut plaintext: Vec<String> = Vec::new();
            let mut exec_vars = BTreeSet::new();
            for (name, canon) in &self.mcp.mcps {
                if uses_exec(canon) {
                    exec_vars.extend(canon.referenced_env_vars());
                    if self
                        .harness_servers(kind)
                        .get(name)
                        .is_some_and(|s| !is_exec_stub(s, name))
                    {
                        plaintext.push(name.clone());
                    }
                }
            }
            if !plaintext.is_empty() {
                report.push(format!(
                    "plaintext secrets remain in {}: {} entries ({})",
                    file.display(),
                    plaintext.len(),
                    plaintext.join(", ")
                ));
            }
            if kind == HarnessKind::Claude {
                let settings = paths.effective_claude_settings_path(&self.config);
                let stale: Vec<String> = fs::read_to_string(&settings)
                    .ok()
                    .and_then(|text| serde_json::from_str::<serde_json::Value>(&text).ok())
                    .and_then(|json| json.get("env").and_then(|e| e.as_object().cloned()))
                    .map(|env| {
                        env.keys()
                            .filter(|k| exec_vars.contains(*k))
                            .cloned()
                            .collect()
                    })
                    .unwrap_or_default();
                if !stale.is_empty() {
                    report.push(format!(
                        "plaintext secrets remain in {}: {} entries ({})",
                        settings.display(),
                        stale.len(),
                        stale.join(", ")
                    ));
                }
            }
        }
        report
    }

    pub fn load(paths: &StoragePaths) -> Result<Self, String> {
        let config_exists = paths.settings_toml.exists();
        let legacy_pending = !config_exists
            && paths.legacy_config_toml != paths.settings_toml
            && paths.legacy_config_toml.exists();
        let mut config_needs_save = !config_exists;
        let mut config = if config_exists || legacy_pending {
            let source = if config_exists {
                &paths.settings_toml
            } else {
                &paths.legacy_config_toml
            };
            let content = fs::read_to_string(source)
                .map_err(|e| format!("Failed to read {}: {e}", source.display()))?;
            if !MagaConfig::has_all_default_keys(&content) {
                config_needs_save = true;
            }
            let local = fs::read_to_string(&paths.settings_local_toml).ok();
            MagaConfig::from_layers(&content, local.as_deref())?
        } else {
            MagaConfig::default()
        };

        let mcp_exists = paths.mcp_toml.exists();
        let mut mcp_had_spaced_keys = false;
        let mcp = if mcp_exists {
            let content = fs::read_to_string(&paths.mcp_toml)
                .map_err(|e| format!("Failed to read {}: {e}", paths.mcp_toml.display()))?;
            if let Ok(raw_tbl) = toml::from_str::<toml::Table>(&content)
                && let Some(mcps_tbl) = raw_tbl.get("mcps").and_then(|v| v.as_table())
                && mcps_tbl
                    .keys()
                    .any(|k| crate::domain::model::normalize_mcp_server_name(k) != *k)
            {
                mcp_had_spaced_keys = true;
            }
            McpRegistry::from_toml_str(&content)?
        } else if let Some(migrated) = config.take_legacy_mcps()? {
            config_needs_save = true;
            migrated
        } else {
            McpRegistry::default()
        };

        let agy_path = paths.effective_agy_path(&config);
        let agy = if config.tools.antigravity.enabled && agy_path.exists() {
            let content = fs::read_to_string(&agy_path)
                .map_err(|e| format!("Failed to read {}: {e}", agy_path.display()))?;
            AgyDocument::parse_json_str(&content)?
        } else {
            AgyDocument::default()
        };

        let claude_path = paths.effective_claude_path(&config);
        let mut claude = if config.tools.claude.enabled && claude_path.exists() {
            let content = fs::read_to_string(&claude_path)
                .map_err(|e| format!("Failed to read {}: {e}", claude_path.display()))?;
            ClaudeDocument::parse_json_str(&content)?
        } else {
            ClaudeDocument::default()
        };

        claude.omitted = fs::read_to_string(paths.claude_omitted_path())
            .map(|text| text.lines().map(str::to_string).collect())
            .unwrap_or_default();

        let copilot_path = paths.effective_copilot_path(&config);
        let copilot = if config.tools.copilot.enabled && copilot_path.exists() {
            let content = fs::read_to_string(&copilot_path)
                .map_err(|e| format!("Failed to read {}: {e}", copilot_path.display()))?;
            CopilotDocument::parse_json_str(&content)?
        } else {
            CopilotDocument::default()
        };

        let grok_path = paths.effective_grok_path(&config);
        let grok = if config.tools.grok.enabled && grok_path.exists() {
            let content = fs::read_to_string(&grok_path)
                .map_err(|e| format!("Failed to read {}: {e}", grok_path.display()))?;
            GrokDocument::parse_toml_str(&content)?
        } else {
            GrokDocument::default()
        };

        let opencode_path = paths.effective_opencode_path(&config);
        let opencode = if config.tools.opencode.enabled && opencode_path.exists() {
            let content = fs::read_to_string(&opencode_path)
                .map_err(|e| format!("Failed to read {}: {e}", opencode_path.display()))?;
            OpenCodeDocument::parse_json_str(&content)?
        } else {
            OpenCodeDocument::default()
        };

        let plugins_ledger_exists = paths.plugins_toml.exists();
        let mut plugins_ledger = if plugins_ledger_exists {
            let content = fs::read_to_string(&paths.plugins_toml)
                .map_err(|e| format!("Failed to read {}: {e}", paths.plugins_toml.display()))?;
            PluginsLedger::from_toml_str(&content)?
        } else {
            PluginsLedger::default()
        };
        let prev_ledger = plugins_ledger.clone();
        let harness_plugins = discover_all_harness_plugins(paths, &config, &mut plugins_ledger);
        let plugins_ledger_needs_save =
            plugins_ledger != prev_ledger || (!plugins_ledger_exists && !plugins_ledger.is_empty());

        let profiles_exists = paths.profiles_toml.exists();
        let profiles = if profiles_exists {
            let content = fs::read_to_string(&paths.profiles_toml)
                .map_err(|e| format!("Failed to read {}: {e}", paths.profiles_toml.display()))?;
            ProfilesConfig::from_toml_str(&content)?
        } else {
            ProfilesConfig::default()
        };

        // The Refs tab is a view of the cache-managed entries of wikis.toml.
        let wikis = crate::domain::wiki::load_registry(paths)?;
        let refs_exists = crate::domain::wiki::wikis_path(paths).exists();
        let refs = crate::domain::refs::RefsRegistry {
            refs: wikis
                .wikis
                .iter()
                .filter(|(_, e)| e.is_cache_managed())
                .filter_map(|(name, e)| {
                    Some((
                        name.clone(),
                        crate::domain::refs::RefRepoEntry {
                            url: e.remote.clone()?,
                            branch: e.branch.clone(),
                            description: e.description.clone(),
                            path: None,
                        },
                    ))
                })
                .collect(),
        };

        let pinned_servers = hand_edited_servers(&mcp, &paths.mcp_baseline_path());

        Ok(Self {
            config,
            config_exists,
            config_needs_save,
            mcp,
            mcp_exists,
            mcp_had_spaced_keys,
            plugins_ledger,
            plugins_ledger_exists,
            plugins_ledger_needs_save,
            profiles,
            profiles_exists,
            profiles_needs_save: false,
            refs,
            refs_exists,
            harness_plugins,
            agy,
            claude,
            copilot,
            grok,
            opencode,
            secret_literals: BTreeMap::new(),
            pinned_servers,
        })
    }

    /// Writes `profiles.toml` atomically to disk.
    pub fn save_profiles(&mut self, paths: &StoragePaths) -> Result<(), String> {
        let profiles_str = self.profiles.to_toml_string()?;
        write_atomic_with_backup(&paths.profiles_toml, &profiles_str)?;
        self.profiles_exists = true;
        self.profiles_needs_save = false;
        Ok(())
    }

    /// Writes `settings.toml` (portable) and `settings.local.toml` (machine-specific, git-ignored)
    /// atomically, then retires a pre-split `config.toml` to `config.toml.bak`.
    pub fn save_config(&mut self, paths: &StoragePaths) -> Result<(), String> {
        let (shared, local) = self.config.to_split_toml_strings()?;
        write_atomic_with_backup(&paths.settings_toml, &shared)?;
        if !local.is_empty() || paths.settings_local_toml.exists() {
            write_atomic_with_backup(&paths.settings_local_toml, &local)?;
        }
        let legacy = &paths.legacy_config_toml;
        if legacy != &paths.settings_toml && legacy.exists() {
            let mut bak = legacy.as_os_str().to_os_string();
            bak.push(".bak");
            let bak = PathBuf::from(bak);
            let _ = fs::remove_file(&bak);
            fs::rename(legacy, &bak)
                .map_err(|e| format!("Failed to retire {}: {e}", legacy.display()))?;
        }
        self.config_exists = true;
        self.config_needs_save = false;
        Ok(())
    }

    /// Writes the Refs tab back into `wikis.toml`: its cache-managed entries are replaced by
    /// `self.refs` (fields the tab does not show are kept), vault entries are untouched.
    pub fn save_refs(&mut self, paths: &StoragePaths) -> Result<(), String> {
        let file = crate::domain::wiki::wikis_path(paths);
        let mut registry = crate::domain::wiki::WikisRegistry::load(&file)?;
        registry
            .wikis
            .retain(|name, e| !e.is_cache_managed() || self.refs.refs.contains_key(name));
        for (name, r) in &self.refs.refs {
            let entry = registry.wikis.entry(name.clone()).or_default();
            entry.remote = Some(r.url.clone());
            entry.branch = r.branch.clone();
            entry.description = r.description.clone();
        }
        registry.save(&file)?;
        self.refs_exists = true;
        Ok(())
    }

    /// Writes `plugins.toml` atomically to disk.
    pub fn save_plugins_ledger(&mut self, paths: &StoragePaths) -> Result<(), String> {
        let ledger_str = self.plugins_ledger.to_toml_string()?;
        write_atomic_with_backup(&paths.plugins_toml, &ledger_str)?;
        self.plugins_ledger_exists = true;
        self.plugins_ledger_needs_save = false;
        Ok(())
    }

    /// Re-runs plugin discovery across enabled harnesses and persists `plugins.toml` if updated.
    pub fn refresh_plugins(&mut self, paths: &StoragePaths) -> Result<(), String> {
        let prev_ledger = self.plugins_ledger.clone();
        self.harness_plugins =
            discover_all_harness_plugins(paths, &self.config, &mut self.plugins_ledger);
        if self.plugins_ledger != prev_ledger
            || (!self.plugins_ledger_exists && !self.plugins_ledger.is_empty())
        {
            self.save_plugins_ledger(paths)?;
        }
        Ok(())
    }

    /// Synchronizes general `config.toml` (when created or migrated) and the canonical MCP server map
    /// to `mcp.toml` and all enabled harnesses atomically.
    pub fn save_all(
        &mut self,
        paths: &StoragePaths,
        canonical: &BTreeMap<String, McpServerConfig>,
    ) -> Result<(), String> {
        self.save_all_with_options(paths, canonical, cfg!(windows), None)
    }

    /// Synchronizes configurations with explicit platform wrapping and environment context options.
    pub fn save_all_with_options(
        &mut self,
        paths: &StoragePaths,
        canonical: &BTreeMap<String, McpServerConfig>,
        is_windows: bool,
        custom_env: Option<&BTreeMap<String, String>>,
    ) -> Result<(), String> {
        let env_before = custom_env
            .cloned()
            .unwrap_or_else(|| paths.load_env_context());
        let mut env_owned = env_before.clone();

        // Secrets never reach mcp.toml or harness files: literal values move to .env.local
        // and the configs keep `${VAR}` references.
        let mut canonical = canonical.clone();
        let mut new_secrets = BTreeMap::new();
        for (name, server) in &mut canonical {
            let found = server.externalize_secrets(name, &env_owned);
            env_owned.extend(found.clone());
            new_secrets.extend(found);
        }
        new_secrets.retain(|k, v| env_before.get(k) != Some(v));
        if !new_secrets.is_empty() {
            let dotenv = paths.maga_dotenv_path();
            upsert_dotenv(&dotenv, &new_secrets)?;
        }
        let env_ref = &env_owned;

        // Writing a stub as a definition would destroy the server: `exec` would launch itself.
        if let Some(name) = canonical
            .iter()
            .find_map(|(name, s)| is_exec_stub(s, name).then_some(name))
        {
            return Err(format!(
                "refusing to save: server `{name}` would be written as a `maga exec` stub"
            ));
        }

        self.mcp.mcps = canonical.clone();

        let mcp_str = self.mcp.to_toml_string()?;

        if !self.config_exists || self.config_needs_save {
            self.save_config(paths)?;
        }
        if self.plugins_ledger_needs_save {
            self.save_plugins_ledger(paths)?;
        }
        if self.profiles_needs_save {
            self.save_profiles(paths)?;
        }

        write_atomic_with_backup(&paths.mcp_toml, &mcp_str)?;
        // Best effort: without a baseline, hand edits are simply not protected.
        let _ = fs::write(paths.mcp_baseline_path(), &mcp_str);
        self.pinned_servers.clear();
        self.mcp_exists = true;
        self.mcp_had_spaced_keys = false;

        let active_prof = self
            .config
            .active_profile
            .as_deref()
            .or(self.profiles.active.as_deref());

        let secrets_dir = paths.secrets_dir();
        // Absolute path of the running binary: GUI/IDE launches may not inherit the shell PATH.
        let maga_exe = if HarnessKind::ALL
            .into_iter()
            .any(|k| delivery_for(&self.config.tools, k) == SecretDelivery::Exec)
        {
            std::env::current_exe()
                .map_err(|e| format!("Cannot resolve the maga binary for exec delivery: {e}"))?
                .to_string_lossy()
                .into_owned()
        } else {
            String::new()
        };
        let mut secret_literals: BTreeMap<HarnessKind, Vec<String>> = BTreeMap::new();
        // Returns the servers for one harness, the secret values its delivery mechanism must
        // persist, and the servers whose secrets end up literally in the harness config.
        let export_for_harness = |harness: HarnessKind| -> (
            BTreeMap<String, McpServerConfig>,
            BTreeMap<String, String>,
            Vec<String>,
        ) {
            let mut values = BTreeMap::new();
            let mut literal_servers = Vec::new();
            let delivery = delivery_for(&self.config.tools, harness);
            let servers = canonical
                .iter()
                .map(|(k, v)| {
                    let base = v.for_harness_export(is_windows);
                    // A broken placeholder in an exported config is worse than a disabled
                    // server: harnesses would read raw ${VAR} and fail to connect.
                    let missing = base.unresolved_env_vars(env_ref);
                    if !missing.is_empty() {
                        eprintln!(
                            "maga: server {k}: unresolved env vars [{}], disabling export",
                            missing.join(", ")
                        );
                    }
                    let delivered = if delivery == SecretDelivery::Exec && uses_exec(&base) {
                        Delivered {
                            server: exec_stub(k, &maga_exe),
                            values: BTreeMap::new(),
                            literal: false,
                        }
                    } else {
                        crate::domain::secrets::deliver(&base, harness, env_ref, &secrets_dir)
                    };
                    let usable =
                        exported_enabled(&self.profiles, active_prof, (k, v), harness, env_ref);
                    let mut exported = delivered.server;
                    exported.enabled = usable;
                    if missing.is_empty() {
                        values.extend(delivered.values);
                        if delivered.literal && usable {
                            literal_servers.push(k.clone());
                        }
                    }
                    (k.clone(), exported)
                })
                .collect();
            (servers, values, literal_servers)
        };

        if self.config.tools.antigravity.enabled {
            let (agy_servers, values, literal) = export_for_harness(HarnessKind::Antigravity);
            secret_literals.insert(HarnessKind::Antigravity, literal);
            let _ = &values;
            let agy_str = self.agy.to_json_string(&agy_servers)?;
            let agy_path = paths.effective_agy_path(&self.config);
            write_atomic_with_backup(&agy_path, &agy_str)?;
            self.agy = AgyDocument::parse_json_str(&agy_str)?;
        }

        if self.config.tools.claude.enabled {
            let (claude_servers, values, literal) = export_for_harness(HarnessKind::Claude);
            secret_literals.insert(HarnessKind::Claude, literal);
            if !values.is_empty() {
                upsert_claude_settings_env(
                    &paths.effective_claude_settings_path(&self.config),
                    &values,
                )?;
            }
            let claude_str = self.claude.to_json_string(&claude_servers)?;
            let claude_path = paths.effective_claude_path(&self.config);
            write_atomic_with_backup(&claude_path, &claude_str)?;
            self.claude = ClaudeDocument::parse_json_str(&claude_str)?;
            self.claude.omitted = claude_servers
                .into_iter()
                .filter_map(|(name, server)| (!server.enabled).then_some(name))
                .collect();
            let list: Vec<&str> = self.claude.omitted.iter().map(String::as_str).collect();
            fs::write(paths.claude_omitted_path(), list.join("\n"))
                .map_err(|e| format!("Failed to record Claude Code's omitted servers: {e}"))?;
        }

        if self.config.tools.copilot.enabled {
            let (copilot_servers, values, literal) = export_for_harness(HarnessKind::Copilot);
            secret_literals.insert(HarnessKind::Copilot, literal);
            let _ = &values;
            let copilot_str = self.copilot.to_json_string(&copilot_servers)?;
            let copilot_path = paths.effective_copilot_path(&self.config);
            write_atomic_with_backup(&copilot_path, &copilot_str)?;
            self.copilot = CopilotDocument::parse_json_str(&copilot_str)?;
        }

        if self.config.tools.grok.enabled {
            let (grok_servers, values, literal) = export_for_harness(HarnessKind::Grok);
            secret_literals.insert(HarnessKind::Grok, literal);
            let _ = &values;
            let grok_str = self.grok.to_toml_string(&grok_servers)?;
            let grok_path = paths.effective_grok_path(&self.config);
            write_atomic_with_backup(&grok_path, &grok_str)?;
            self.grok = GrokDocument::parse_toml_str(&grok_str)?;
        }

        if self.config.tools.opencode.enabled {
            let (opencode_servers, values, literal) = export_for_harness(HarnessKind::OpenCode);
            secret_literals.insert(HarnessKind::OpenCode, literal);
            if !values.is_empty() {
                write_secret_files(&secrets_dir, &values)?;
            }
            let opencode_str = self.opencode.to_json_string(&opencode_servers)?;
            let opencode_path = paths.effective_opencode_path(&self.config);
            write_atomic_with_backup(&opencode_path, &opencode_str)?;
            self.opencode = OpenCodeDocument::parse_json_str(&opencode_str)?;
        }

        secret_literals
            .retain(|kind, servers| self.config.tools.is_enabled(*kind) && !servers.is_empty());
        self.secret_literals = secret_literals;

        Ok(())
    }

    /// Performs a headless check across all enabled harnesses without modifying any files.
    pub fn check_headless(
        &self,
        paths: &StoragePaths,
    ) -> crate::domain::reconcile::ConvergenceStatus {
        let enabled_servers = self.enabled_harness_servers();
        // Check if any harness file is missing on disk
        let any_missing_file = HarnessKind::ALL.into_iter().any(|kind| {
            self.config.tools.is_enabled(kind)
                && !paths.effective_harness_path(kind, &self.config).exists()
        });

        let env_context = paths.load_env_context();
        let mut status = crate::domain::reconcile::evaluate_convergence_pinned(
            &self.mcp.mcps,
            &enabled_servers,
            Some(&env_context),
            &self.pinned_servers,
        );
        let mut exec_drift = self.exec_unconverged_harnesses();
        if self.claude_scope_is_stale(&env_context) && !exec_drift.contains(&HarnessKind::Claude) {
            exec_drift.push(HarnessKind::Claude);
        }
        if let crate::domain::reconcile::ConvergenceStatus::Converged = status
            && (any_missing_file || !exec_drift.is_empty())
        {
            status = crate::domain::reconcile::ConvergenceStatus::Drift {
                drift_harnesses: exec_drift,
                imported_count: 0,
            };
        }
        status
    }

    /// Performs headless sync across all enabled harnesses.
    /// If `force` is true, authoritatively pushes `mcp.toml` to all harnesses.
    /// If `force` is false, runs safe two-way reconciliation and returns `Err(conflicts)` if conflicts exist.
    /// Returns `Ok(true)` if files were written, or `Ok(false)` if already converged (idempotent skip).
    pub fn sync_headless(
        &mut self,
        paths: &StoragePaths,
        force: bool,
    ) -> Result<bool, HeadlessSyncError> {
        let enabled_servers = self.enabled_harness_servers();

        if force {
            let canonical = self.mcp.mcps.clone();
            self.save_all(paths, &canonical)
                .map_err(HeadlessSyncError::Io)?;
            return Ok(true);
        }

        let any_missing_file = HarnessKind::ALL.into_iter().any(|kind| {
            self.config.tools.is_enabled(kind)
                && !paths.effective_harness_path(kind, &self.config).exists()
        });

        let env_context = paths.load_env_context();
        let outcome = crate::domain::reconcile::reconcile_harnesses_pinned(
            &self.mcp.mcps,
            &enabled_servers,
            Some(&env_context),
            &self.pinned_servers,
        );
        if !outcome.conflicts.is_empty() {
            return Err(HeadlessSyncError::Conflicted(outcome.conflicts));
        }

        let is_converged = !any_missing_file
            && !self.mcp_had_spaced_keys
            && self.mcp.mcps == outcome.canonical
            && !outcome
                .canonical
                .values()
                .any(McpServerConfig::has_literal_secrets)
            && !self.harness_has_resolved_secrets(&outcome.canonical, &env_context)
            && self.exec_unconverged_harnesses().is_empty()
            && !self.claude_scope_is_stale(&env_context)
            && enabled_servers.iter().all(|(k, map)| {
                crate::domain::reconcile::harness_maps_match_with_env(
                    &crate::domain::reconcile::follow_overrides(*k, map, &outcome.canonical),
                    &outcome.canonical,
                    Some(&env_context),
                ) && !self.harness_has_raw_spaced_keys(*k)
            });

        if is_converged && self.config_exists && !self.config_needs_save {
            return Ok(false);
        }

        self.save_all(paths, &outcome.canonical)
            .map_err(HeadlessSyncError::Io)?;
        Ok(true)
    }
}

/// Errors returned by `sync_headless`.
#[derive(Debug)]
pub enum HeadlessSyncError {
    Conflicted(Vec<crate::domain::reconcile::McpConflict>),
    Io(String),
}

/// Writes `content` to `target` atomically via a temporary file in the same directory,
/// creating a `<filename>.bak` backup first if `target` already exists.
/// If `target` is a symbolic link, resolves the underlying target path (`fs::canonicalize`)
/// so the symbolic link itself is never replaced with a regular file.
pub fn write_atomic_with_backup(target: &Path, content: &str) -> Result<(), String> {
    let write_target = match fs::symlink_metadata(target) {
        Ok(meta) if meta.file_type().is_symlink() => {
            fs::canonicalize(target).or_else(|_| -> Result<PathBuf, String> {
                let link_dest = fs::read_link(target)
                    .map_err(|e| format!("Failed to read symlink {}: {e}", target.display()))?;
                if link_dest.is_absolute() {
                    Ok(link_dest)
                } else {
                    Ok(target
                        .parent()
                        .unwrap_or_else(|| Path::new("."))
                        .join(link_dest))
                }
            })?
        }
        _ => target.to_path_buf(),
    };

    let parent = write_target
        .parent()
        .ok_or_else(|| format!("Invalid target path {}", write_target.display()))?;
    fs::create_dir_all(parent)
        .map_err(|e| format!("Failed to create directory {}: {e}", parent.display()))?;

    if write_target.exists() {
        let mut bak_os = target.as_os_str().to_os_string();
        bak_os.push(".bak");
        let bak_path = PathBuf::from(bak_os);
        if let Some(bak_parent) = bak_path.parent() {
            let _ = fs::create_dir_all(bak_parent);
        }
        fs::copy(&write_target, &bak_path)
            .map_err(|e| format!("Failed to create backup {}: {e}", bak_path.display()))?;
    }

    let mut tmp = NamedTempFile::new_in(parent)
        .map_err(|e| format!("Failed to create temp file in {}: {e}", parent.display()))?;

    #[cfg(unix)]
    if write_target.exists()
        && let Ok(meta) = fs::metadata(&write_target)
    {
        let _ = fs::set_permissions(tmp.path(), meta.permissions());
    }

    tmp.write_all(content.as_bytes()).map_err(|e| {
        format!(
            "Failed to write temp file for {}: {e}",
            write_target.display()
        )
    })?;
    tmp.flush().map_err(|e| {
        format!(
            "Failed to flush temp file for {}: {e}",
            write_target.display()
        )
    })?;

    tmp.persist(&write_target).map_err(|e| {
        format!(
            "Failed to atomically persist {}: {e}",
            write_target.display()
        )
    })?;

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn hand_edited_servers_pins_only_changed_servers_known_to_the_baseline() {
        let dir = tempdir().expect("create tempdir");
        let paths = StoragePaths::in_dir(dir.path());
        let baseline = paths.mcp_baseline_path();
        let written = "[mcps.ssh]\nenabled = true\ntransport = \"stdio\"\ncommand = \"ssh-mcp\"\n\n\
                       [mcps.docs]\nenabled = true\ntransport = \"http\"\nurl = \"https://docs.example/mcp\"\n";
        let edited = format!(
            "{written}\n[mcps.ssh.env]\nSSH_AUTH_SOCK = \"pipe\"\n\n\
                              [mcps.fresh]\nenabled = true\ntransport = \"stdio\"\ncommand = \"fresh\"\n"
        );
        let current = McpRegistry::from_toml_str(&edited).expect("parse edited registry");

        // No baseline yet: nothing is protected.
        assert!(hand_edited_servers(&current, &baseline).is_empty());

        fs::write(&baseline, written).expect("write baseline");
        let pinned = hand_edited_servers(&current, &baseline);
        assert_eq!(pinned, BTreeSet::from(["ssh".to_string()]));
    }

    #[test]
    fn resolves_refs_paths_and_persists_refs_registry() {
        let dir = tempdir().expect("create tempdir");
        let paths = StoragePaths::in_dir(dir.path());

        assert_eq!(paths.refs_toml, dir.path().join("refs.toml"));
        assert_eq!(paths.refs_cache_dir, dir.path().join("refs"));

        let mut configs = LoadedConfigs::load(&paths).expect("load configs");
        assert!(!configs.refs_exists);
        assert!(configs.refs.refs.is_empty());

        configs.refs.refs.insert(
            "pangolin".to_string(),
            crate::domain::refs::RefRepoEntry {
                url: "https://github.com/fosrl/docs".to_string(),
                branch: Some("main".to_string()),
                description: Some("Pangolin documentation".to_string()),
                path: None,
            },
        );

        configs.save_refs(&paths).expect("save refs");
        assert!(!paths.refs_toml.exists());
        assert!(crate::domain::wiki::wikis_path(&paths).exists());

        let reloaded = LoadedConfigs::load(&paths).expect("reload configs");
        assert!(reloaded.refs_exists);
        assert_eq!(reloaded.refs.refs.len(), 1);
        assert_eq!(
            reloaded.refs.refs.get("pangolin").unwrap().url,
            "https://github.com/fosrl/docs"
        );
    }

    #[test]
    fn atomic_write_creates_backup_and_replaces_file() {
        let dir = tempdir().expect("create tempdir");
        let file_path = dir.path().join("config.json");
        let bak_path = dir.path().join("config.json.bak");

        // First write (no backup yet)
        write_atomic_with_backup(&file_path, "{\"v\": 1}").expect("first write");
        assert!(file_path.exists());
        assert!(!bak_path.exists());
        assert_eq!(fs::read_to_string(&file_path).unwrap(), "{\"v\": 1}");

        // Second write (creates .bak of v1, writes v2)
        write_atomic_with_backup(&file_path, "{\"v\": 2}").expect("second write");
        assert!(bak_path.exists());
        assert_eq!(fs::read_to_string(&bak_path).unwrap(), "{\"v\": 1}");
        assert_eq!(fs::read_to_string(&file_path).unwrap(), "{\"v\": 2}");
    }

    #[test]
    fn resolves_plugin_paths_and_preserves_symlinks_on_atomic_write() {
        let dir = tempdir().expect("create tempdir");
        let paths = StoragePaths::in_dir(dir.path());
        let cfg = MagaConfig::default();

        assert_eq!(paths.plugins_toml, dir.path().join("plugins.toml"));
        assert_eq!(
            paths.effective_agy_plugin_config_path(&cfg),
            dir.path().join("config.json")
        );
        assert_eq!(
            paths.effective_agy_plugins_dir(&cfg),
            dir.path().join("plugins")
        );
        assert_eq!(
            paths.effective_claude_settings_path(&cfg),
            dir.path().join(".claude").join("settings.json")
        );
        assert_eq!(
            paths.effective_claude_installed_plugins_path(&cfg),
            dir.path()
                .join(".claude")
                .join("plugins")
                .join("installed_plugins.json")
        );
        assert_eq!(
            paths.effective_copilot_plugin_config_path(&cfg),
            dir.path().join("config.json")
        );
        assert_eq!(
            paths.effective_grok_installed_plugins_dir(&cfg),
            dir.path().join("installed-plugins")
        );
        assert_eq!(
            paths.effective_opencode_plugins_dir(&cfg),
            dir.path().join("plugins")
        );

        #[cfg(unix)]
        {
            let real_dir = dir.path().join("dotfiles");
            fs::create_dir_all(&real_dir).expect("create dotfiles dir");
            let real_file = real_dir.join("settings.json");
            fs::write(&real_file, "{\"enabledPlugins\": {\"a\": true}}").expect("write real file");

            let claude_dir = dir.path().join(".claude");
            fs::create_dir_all(&claude_dir).expect("create .claude dir");
            let symlink_path = claude_dir.join("settings.json");
            std::os::unix::fs::symlink(&real_file, &symlink_path).expect("create symlink");

            write_atomic_with_backup(&symlink_path, "{\"enabledPlugins\": {\"a\": false}}")
                .expect("atomic write through symlink");

            let meta = fs::symlink_metadata(&symlink_path).expect("symlink metadata");
            assert!(meta.file_type().is_symlink());
            assert_eq!(
                fs::read_to_string(&real_file).unwrap(),
                "{\"enabledPlugins\": {\"a\": false}}"
            );
            assert_eq!(
                fs::read_to_string(&symlink_path).unwrap(),
                "{\"enabledPlugins\": {\"a\": false}}"
            );
            assert!(claude_dir.join("settings.json.bak").exists());
        }
    }

    #[test]
    fn migrates_legacy_mcps_from_config_toml_into_mcp_toml() {
        let dir = tempdir().expect("create tempdir");
        let paths = StoragePaths::in_dir(dir.path());

        let legacy_config = r#"
theme = "minimal"

[mcps.context7]
enabled = true
transport = "http"
url = "https://mcp.context7.com/mcp"
"#;
        fs::write(&paths.legacy_config_toml, legacy_config).expect("write legacy config.toml");

        let mut loaded = LoadedConfigs::load(&paths).expect("load configs with legacy migration");
        // Legacy config.toml is read, but settings.toml does not exist yet.
        assert!(!loaded.config_exists);
        assert!(loaded.config_needs_save);
        assert!(!loaded.mcp_exists);
        assert!(loaded.mcp.mcps.contains_key("context7"));
        assert!(!loaded.config.settings.contains_key("mcps"));

        let canonical = loaded.mcp.mcps.clone();
        loaded
            .save_all(&paths, &canonical)
            .expect("save migrated configs");

        assert!(paths.mcp_toml.exists());
        assert!(dir.path().join("config.toml.bak").exists());
        let saved_config =
            fs::read_to_string(&paths.settings_toml).expect("read cleaned config.toml");
        assert!(!saved_config.contains("[mcps"));
        assert!(saved_config.contains("theme = \"minimal\""));
        assert!(
            !paths.legacy_config_toml.exists(),
            "legacy file is retired to .bak"
        );
        assert!(
            !paths.settings_local_toml.exists(),
            "no machine-specific values, no local file"
        );

        let saved_mcp = fs::read_to_string(&paths.mcp_toml).expect("read new mcp.toml");
        assert!(saved_mcp.contains("[mcps.context7]"));
    }

    #[test]
    fn preserves_general_config_toml_across_mcp_syncs() {
        let dir = tempdir().expect("create tempdir");
        let paths = StoragePaths::in_dir(dir.path());

        // Partial config.toml missing [refresh] and [tools] is marked for auto-population
        fs::write(&paths.settings_toml, "editor = \"nvim\"\n").expect("write config.toml");

        let mut loaded = LoadedConfigs::load(&paths).expect("load configs");
        assert!(loaded.config_needs_save);

        let mut canonical = BTreeMap::new();
        canonical.insert(
            "sqlite-mcp".to_string(),
            McpServerConfig::new_stdio("/usr/bin/sqlite-mcp", vec!["mcp".to_string()]),
        );
        loaded.save_all(&paths, &canonical).expect("save all");

        let populated = fs::read_to_string(&paths.settings_toml).unwrap();
        // The editor is machine-specific: it moves to settings.local.toml.
        assert!(!populated.contains("nvim"));
        let local = fs::read_to_string(&paths.settings_local_toml).unwrap();
        assert!(local.contains("editor = \"nvim\""));
        assert!(populated.contains("[refresh]"));
        assert!(populated.contains("[tools.antigravity]"));
        assert!(populated.contains("config_path = \"~/.gemini/config/mcp_config.json\""));
        assert!(populated.contains("[tools.claude]"));
        assert!(populated.contains("config_path = \"~/.claude.json\""));
        assert!(populated.contains("[tools.copilot]"));
        assert!(populated.contains("config_path = \"~/.copilot/mcp-config.json\""));
        assert!(populated.contains("[tools.grok]"));
        assert!(populated.contains("config_path = \"~/.grok/config.toml\""));
        assert!(populated.contains("[tools.opencode]"));
        assert!(populated.contains("config_path = \"~/.config/opencode/opencode.json\""));
        assert!(paths.mcp_toml.exists());

        // Remove the .bak created during initial auto-population and verify subsequent MCP syncs
        // do not rewrite an already-populated config.toml
        let bak_path = dir.path().join("config.toml.bak");
        let _ = fs::remove_file(&bak_path);

        let mut reloaded = LoadedConfigs::load(&paths).expect("reload populated configs");
        assert!(!reloaded.config_needs_save);
        reloaded
            .save_all(&paths, &canonical)
            .expect("save all on populated config");
        assert!(!bak_path.exists());
        assert_eq!(fs::read_to_string(&paths.settings_toml).unwrap(), populated);
    }

    #[test]
    fn respects_tools_config_path_cli_precedence_and_disabled_harnesses() {
        let dir = tempdir().expect("create tempdir");
        let custom_agy = dir.path().join("custom_agy.json");
        let cli_agy = dir.path().join("cli_agy.json");
        let custom_copilot = dir.path().join("custom_copilot.json");
        let cli_copilot = dir.path().join("cli_copilot.json");
        let custom_grok = dir.path().join("custom_grok.toml");
        let custom_opencode = dir.path().join("custom_opencode.json");
        let default_claude = dir.path().join(".claude.json");

        let mut paths = StoragePaths::in_dir(dir.path());
        paths.agy_json = dir.path().join("default_agy.json");
        paths.claude_json = default_claude.clone();

        let config_content = format!(
            r#"
[tools.antigravity]
enabled = true
config_path = '{}'

[tools.claude]
enabled = false

[tools.copilot]
enabled = true
config_path = '{}'

[tools.grok]
enabled = true
config_path = '{}'

[tools.opencode]
enabled = true
config_path = '{}'
"#,
            custom_agy.display(),
            custom_copilot.display(),
            custom_grok.display(),
            custom_opencode.display(),
        );
        fs::write(&paths.settings_toml, config_content).expect("write config.toml");
        fs::write(
            &default_claude,
            r#"{"mcpServers": {"ignored": {"type": "http", "url": "https://ignored.example.com/mcp"}}}"#,
        )
        .expect("write claude config");

        let mut loaded = LoadedConfigs::load(&paths).expect("load configs");
        // Claude is disabled in [tools.claude], so its servers are not loaded
        assert!(loaded.claude.servers.is_empty());
        assert_eq!(paths.effective_copilot_path(&loaded.config), custom_copilot);
        assert_eq!(paths.effective_grok_path(&loaded.config), custom_grok);
        assert_eq!(
            paths.effective_opencode_path(&loaded.config),
            custom_opencode
        );

        let mut canonical = BTreeMap::new();
        canonical.insert(
            "context7".to_string(),
            McpServerConfig::new_http("https://mcp.context7.com/mcp"),
        );
        loaded.save_all(&paths, &canonical).expect("save all");

        // Antigravity, Copilot, Grok, and OpenCode wrote to their custom paths; Claude was not modified
        assert!(custom_agy.exists());
        assert!(custom_copilot.exists());
        assert!(custom_grok.exists());
        assert!(custom_opencode.exists());
        assert!(!paths.agy_json.exists());
        assert!(!dir.path().join(".claude.json.bak").exists());

        // Reload and verify all 4 enabled harnesses round-tripped "context7"
        let reloaded = LoadedConfigs::load(&paths).expect("reload 4 harnesses");
        assert!(reloaded.agy.servers.contains_key("context7"));
        assert!(reloaded.copilot.servers.contains_key("context7"));
        assert!(reloaded.grok.servers.contains_key("context7"));
        assert!(reloaded.opencode.servers.contains_key("context7"));

        // When CLI flag overrides agy_json or copilot_json, CLI path wins over tools.<harness>.config_path
        paths.agy_json = cli_agy.clone();
        paths.agy_overridden = true;
        paths.copilot_json = cli_copilot.clone();
        paths.copilot_overridden = true;
        assert_eq!(paths.effective_copilot_path(&loaded.config), cli_copilot);
        loaded
            .save_all(&paths, &canonical)
            .expect("save all with CLI override");
        assert!(cli_agy.exists());
        assert!(cli_copilot.exists());
        assert!(custom_grok.with_extension("toml.bak").exists());
    }

    #[test]
    fn detects_and_rewrites_spaced_server_names_in_mcp_toml_and_harnesses() {
        let dir = tempdir().expect("create tempdir");
        let paths = StoragePaths::in_dir(dir.path());

        fs::write(
            &paths.mcp_toml,
            r#"
[mcps."Astro Docs"]
enabled = true
transport = "http"
url = "https://mcp.docs.astro.build/mcp"
"#,
        )
        .expect("write spaced mcp.toml");

        fs::write(
            &paths.agy_json,
            r#"{"mcpServers": {"Astro Docs": {"type": "http", "url": "https://mcp.docs.astro.build/mcp"}}}"#,
        )
        .expect("write spaced agy_json");

        let mut loaded = LoadedConfigs::load(&paths).expect("load spaced configs");
        assert!(loaded.mcp_had_spaced_keys);
        assert!(loaded.harness_has_raw_spaced_keys(HarnessKind::Antigravity));
        assert!(loaded.mcp.mcps.contains_key("Astro-Docs"));
        assert!(loaded.agy.servers.contains_key("Astro-Docs"));

        let canonical = loaded.mcp.mcps.clone();
        loaded
            .save_all(&paths, &canonical)
            .expect("save normalized configs");

        assert!(!loaded.mcp_had_spaced_keys);
        assert!(!loaded.harness_has_raw_spaced_keys(HarnessKind::Antigravity));
        let mcp_text = fs::read_to_string(&paths.mcp_toml).unwrap();
        assert!(!mcp_text.contains("Astro Docs"));
        assert!(mcp_text.contains("[mcps.Astro-Docs]"));

        let agy_text = fs::read_to_string(&paths.agy_json).unwrap();
        assert!(!agy_text.contains("Astro Docs"));
        assert!(agy_text.contains("\"Astro-Docs\""));
    }

    #[test]
    fn persists_description_in_mcp_toml_without_writing_to_harnesses() {
        let dir = tempdir().expect("create tempdir");
        let paths = StoragePaths::in_dir(dir.path());

        let mut loaded = LoadedConfigs::default();
        let mut canonical = BTreeMap::new();
        let mut sqlite = McpServerConfig::new_stdio("/usr/bin/sqlite-mcp", vec!["mcp".to_string()]);
        sqlite.description = Some("Local SQLite database MCP".to_string());
        canonical.insert("sqlite-mcp".to_string(), sqlite);

        loaded.save_all(&paths, &canonical).expect("save all");

        let mcp_text = fs::read_to_string(&paths.mcp_toml).unwrap();
        assert!(mcp_text.contains("description = \"Local SQLite database MCP\""));

        // External harness files do not receive unknown `description` keys
        for harness_file in [
            &paths.agy_json,
            &paths.claude_json,
            &paths.copilot_json,
            &paths.grok_toml,
            &paths.opencode_json,
        ] {
            let text = fs::read_to_string(harness_file).unwrap();
            assert!(!text.contains("description"));
        }

        let reloaded = LoadedConfigs::load(&paths).expect("reload");
        assert_eq!(
            reloaded.mcp.mcps["sqlite-mcp"].description.as_deref(),
            Some("Local SQLite database MCP")
        );
    }

    #[test]
    fn expands_tilde_with_forward_and_backslash_prefixes() {
        let home = std::env::home_dir().expect("home dir");
        assert_eq!(
            expand_tilde("~/.gemini/config/mcp_config.json"),
            home.join(".gemini/config/mcp_config.json")
        );
        assert_eq!(
            expand_tilde(r"~\.gemini\config\mcp_config.json"),
            home.join(r".gemini\config\mcp_config.json")
        );
    }

    #[test]
    fn headless_check_and_sync_idempotency_and_force() {
        let dir = tempdir().expect("create tempdir");
        let paths = StoragePaths::in_dir(dir.path());

        // Setup canonical mcp.toml with "sqlite"
        let mut loaded = LoadedConfigs::default();
        let server = McpServerConfig::new_stdio("/usr/bin/sqlite-mcp", vec!["mcp".to_string()]);
        loaded
            .mcp
            .mcps
            .insert("sqlite-mcp".to_string(), server.clone());
        loaded
            .save_all(&paths, &loaded.mcp.mcps.clone())
            .expect("save initial");

        // 1. Initial check after save_all -> Converged
        let status = loaded.check_headless(&paths);
        assert_eq!(
            status,
            crate::domain::reconcile::ConvergenceStatus::Converged
        );

        // 2. Headless sync when converged -> returns Ok(false) without rewriting files
        let bak_path = dir.path().join("mcp.toml.bak");
        let _ = fs::remove_file(&bak_path);
        let synced = loaded.sync_headless(&paths, false).expect("sync converged");
        assert!(!synced);
        assert!(!bak_path.exists());

        // 3. Harness is edited on disk (Claude adds a new untracked server) -> Drift
        let new_server = McpServerConfig::new_stdio("npx", vec!["filesystem".to_string()]);
        let claude_doc = crate::domain::claude::ClaudeDocument::default();
        let mut claude_map = BTreeMap::new();
        claude_map.insert("sqlite-mcp".to_string(), server.clone());
        claude_map.insert("filesystem".to_string(), new_server);
        let claude_str = claude_doc.to_json_string(&claude_map).unwrap();
        fs::write(&paths.claude_json, &claude_str).unwrap();

        let reloaded = LoadedConfigs::load(&paths).expect("reload");
        let status = reloaded.check_headless(&paths);
        assert!(matches!(
            status,
            crate::domain::reconcile::ConvergenceStatus::Drift { .. }
        ));

        // 4. Safe sync when there's definition drift on sqlite-mcp between mcp.toml and Claude -> conflict
        let mut conflicting = server.clone();
        conflicting.args.push("--conflict".to_string());
        claude_map.insert("sqlite-mcp".to_string(), conflicting);
        let claude_str2 = claude_doc.to_json_string(&claude_map).unwrap();
        fs::write(&paths.claude_json, &claude_str2).unwrap();

        let mut reloaded_conflicted = LoadedConfigs::load(&paths).expect("reload conflicted");
        let res = reloaded_conflicted.sync_headless(&paths, false);
        assert!(matches!(res, Err(HeadlessSyncError::Conflicted(_))));

        // 5. Force sync -> succeeds and pushes canonical mcp.toml
        let force_res = reloaded_conflicted
            .sync_headless(&paths, true)
            .expect("force sync");
        assert!(force_res);
        let check_after_force = reloaded_conflicted.check_headless(&paths);
        assert_eq!(
            check_after_force,
            crate::domain::reconcile::ConvergenceStatus::Converged
        );
    }

    #[test]
    fn cross_os_windows_and_debian_export_with_env_interpolation_and_idempotent_sync() {
        let dir = tempdir().expect("create tempdir");
        let paths = StoragePaths::in_dir(dir.path());

        // Write .env.local in maga directory
        let env_file = dir.path().join(".env.local");
        fs::write(&env_file, "DB_PASS=UltraSecret123!\nDB_HOST=10.0.0.5\n").unwrap();

        let mut loaded = LoadedConfigs::default();
        let server = McpServerConfig::new_stdio(
            "dbhub",
            vec![
                "--transport".to_string(),
                "stdio".to_string(),
                "--dsn".to_string(),
                "sqlserver://sa:${DB_PASS}@${DB_HOST}:1433/App".to_string(),
            ],
        );
        loaded.mcp.mcps.insert("dbhub".to_string(), server);

        // 1. Export in Windows mode (is_windows = true)
        loaded
            .save_all_with_options(&paths, &loaded.mcp.mcps.clone(), true, None)
            .expect("save windows export");

        // Canonical mcp.toml MUST retain template and bare command
        let mcp_toml_content = fs::read_to_string(&paths.mcp_toml).expect("read mcp.toml");
        assert!(mcp_toml_content.contains("command = \"dbhub\""));
        assert!(mcp_toml_content.contains("${DB_PASS}"));
        assert!(!mcp_toml_content.contains("cmd"));
        assert!(!mcp_toml_content.contains("UltraSecret123!"));

        // Claude on disk MUST have the cmd /c shim and keep ${VAR} references (no secrets)
        let claude_content = fs::read_to_string(&paths.claude_json).expect("read claude.json");
        assert!(claude_content.contains("\"command\": \"cmd\""));
        assert!(claude_content.contains("\"/c\""));
        assert!(claude_content.contains("sqlserver://sa:${DB_PASS}@${DB_HOST}:1433/App"));
        assert!(!claude_content.contains("UltraSecret123!"));

        // 2. Reloading from disk should unwrap shims and converge without false drift
        let mut reloaded = LoadedConfigs::load(&paths).expect("reload");
        assert_eq!(reloaded.mcp.mcps["dbhub"].command.as_deref(), Some("dbhub"));
        assert_eq!(
            reloaded.claude.servers["dbhub"].command.as_deref(),
            Some("dbhub")
        );

        let status = reloaded.check_headless(&paths);
        assert_eq!(
            status,
            crate::domain::reconcile::ConvergenceStatus::Converged
        );

        // 3. Headless safe sync is idempotent
        let synced = reloaded
            .sync_headless(&paths, false)
            .expect("sync headless");
        assert!(!synced, "Converged state should not trigger file rewrites");

        // 4. Export in Debian / Unix mode (is_windows = false)
        reloaded
            .save_all_with_options(&paths, &reloaded.mcp.mcps.clone(), false, None)
            .expect("save debian export");

        let claude_debian = fs::read_to_string(&paths.claude_json).expect("read claude.json");
        assert!(claude_debian.contains("\"command\": \"dbhub\""));
        assert!(!claude_debian.contains("\"/c\""));
        assert!(claude_debian.contains("${DB_PASS}"));
        assert!(!claude_debian.contains("UltraSecret123!"));

        let reloaded_debian = LoadedConfigs::load(&paths).expect("reload debian");
        let status_debian = reloaded_debian.check_headless(&paths);
        assert_eq!(
            status_debian,
            crate::domain::reconcile::ConvergenceStatus::Converged
        );
    }

    #[test]
    fn save_all_moves_literal_secrets_to_env_local_and_keeps_references_everywhere() {
        let dir = tempfile::tempdir().expect("tempdir");
        let paths = StoragePaths::in_dir(dir.path());
        let mut loaded = LoadedConfigs::default();
        let mut server = McpServerConfig::new_http("https://api.example.com/mcp");
        server.headers.insert(
            "Authorization".to_string(),
            "Bearer sk-live-123".to_string(),
        );
        loaded.mcp.mcps.insert("api".to_string(), server);

        // Pre-existing user lines in .env.local must survive.
        fs::write(dir.path().join(".env.local"), "# mine\nOTHER=1\n").unwrap();

        loaded
            .save_all(&paths, &loaded.mcp.mcps.clone())
            .expect("save_all");

        let mcp_toml = fs::read_to_string(&paths.mcp_toml).unwrap();
        let claude = fs::read_to_string(&paths.claude_json).unwrap();
        for content in [&mcp_toml, &claude] {
            assert!(content.contains("Bearer ${API_AUTHORIZATION}"), "{content}");
            assert!(!content.contains("sk-live-123"), "{content}");
        }

        let env_local = fs::read_to_string(dir.path().join(".env.local")).unwrap();
        assert!(env_local.contains("# mine\nOTHER=1\n"));
        assert!(env_local.contains("API_AUTHORIZATION=\"sk-live-123\""));

        // The export stays enabled (reference resolves) and a second sync is a no-op.
        assert!(claude.contains("\"enabled\"") || !claude.contains("\"disabled\": true"));
        let mut reloaded = LoadedConfigs::load(&paths).expect("reload");
        assert!(!reloaded.sync_headless(&paths, false).expect("sync"));
    }

    #[test]
    fn sync_headless_rewrites_legacy_harness_copy_with_resolved_secret() {
        let dir = tempfile::tempdir().expect("tempdir");
        let paths = StoragePaths::in_dir(dir.path());
        fs::write(dir.path().join(".env.local"), "GH_TOKEN=\"ghp_legacy\"\n").unwrap();

        let mut loaded = LoadedConfigs::default();
        let mut server = McpServerConfig::new_stdio("gh", vec![]);
        server
            .env
            .insert("GH_TOKEN".to_string(), "${GH_TOKEN}".to_string());
        loaded.mcp.mcps.insert("gh".to_string(), server);
        loaded
            .save_all(&paths, &loaded.mcp.mcps.clone())
            .expect("save_all");

        // Simulate an older maga that wrote the resolved secret into the harness file.
        let claude = fs::read_to_string(&paths.claude_json).unwrap();
        fs::write(
            &paths.claude_json,
            claude.replace("${GH_TOKEN}", "ghp_legacy"),
        )
        .unwrap();

        let mut reloaded = LoadedConfigs::load(&paths).expect("reload");
        assert!(reloaded.sync_headless(&paths, false).expect("sync"));
        let claude = fs::read_to_string(&paths.claude_json).unwrap();
        assert!(claude.contains("${GH_TOKEN}"));
        assert!(!claude.contains("ghp_legacy"));
    }

    #[test]
    fn sync_headless_pushes_a_hand_edit_of_mcp_toml_instead_of_reverting_it() {
        let dir = tempfile::tempdir().expect("tempdir");
        let paths = StoragePaths::in_dir(dir.path());

        let mut loaded = LoadedConfigs::default();
        loaded.mcp.mcps.insert(
            "ssh".to_string(),
            McpServerConfig::new_stdio("ssh-mcp", vec![]),
        );
        loaded
            .save_all(&paths, &loaded.mcp.mcps.clone())
            .expect("save_all");

        // Hand edit: every harness still holds the old definition.
        let mcp = fs::read_to_string(&paths.mcp_toml).unwrap();
        fs::write(
            &paths.mcp_toml,
            format!("{mcp}\n[mcps.ssh.env]\nMAGA_PROBE_TEST = \"1\"\n"),
        )
        .unwrap();

        let mut reloaded = LoadedConfigs::load(&paths).expect("reload");
        assert!(reloaded.pinned_servers.contains("ssh"));
        assert!(reloaded.sync_headless(&paths, false).expect("sync"));

        assert!(
            fs::read_to_string(&paths.mcp_toml)
                .unwrap()
                .contains("MAGA_PROBE_TEST")
        );
        assert!(
            fs::read_to_string(&paths.claude_json)
                .unwrap()
                .contains("MAGA_PROBE_TEST")
        );
    }

    #[test]
    fn upsert_dotenv_updates_in_place_and_appends() {
        let dir = tempfile::tempdir().expect("tempdir");
        let file = dir.path().join(".env.local");
        fs::write(&file, "A=1\nexport B=old\n# note\n").unwrap();

        let mut vars = BTreeMap::new();
        vars.insert("B".to_string(), "new".to_string());
        vars.insert("C".to_string(), "x y".to_string());
        upsert_dotenv(&file, &vars).expect("upsert");

        assert_eq!(
            fs::read_to_string(&file).unwrap(),
            "A=1\nB=\"new\"\n# note\nC=\"x y\"\n"
        );
    }

    #[test]
    fn settings_split_keeps_machine_paths_out_of_the_versioned_file() {
        let dir = tempdir().expect("create tempdir");
        let paths = StoragePaths::in_dir(dir.path());

        // Legacy single file with a machine-specific override and a personal editor.
        let legacy = "[ui]\neditor = \"C:/Tools/nvim.exe\"\ntheme = \"blush\"\n\n\
            [tools.claude]\nenabled = true\nconfig_path = \"D:/work/claude.json\"\n";
        fs::write(&paths.legacy_config_toml, legacy).expect("write legacy");

        let mut loaded = LoadedConfigs::load(&paths).expect("load legacy");
        assert_eq!(
            loaded.config.tools.claude.config_path.as_deref(),
            Some("D:/work/claude.json")
        );
        loaded.save_config(&paths).expect("save split");

        let shared = fs::read_to_string(&paths.settings_toml).unwrap();
        let local = fs::read_to_string(&paths.settings_local_toml).unwrap();
        assert!(
            !shared.contains("D:/work") && !shared.contains("nvim.exe"),
            "{shared}"
        );
        assert!(shared.contains("theme = \"blush\""));
        assert!(shared.contains("config_path = \"~/.claude.json\""));
        assert!(local.contains("D:/work/claude.json") && local.contains("nvim.exe"));
        assert!(dir.path().join("config.toml.bak").exists());

        // Layering the two files reproduces the original effective config.
        let reloaded = LoadedConfigs::load(&paths).expect("reload");
        assert_eq!(reloaded.config, loaded.config);
        assert!(!reloaded.config_needs_save);
    }

    #[test]
    fn secrets_reach_each_harness_through_its_own_mechanism() {
        let dir = tempdir().expect("create tempdir");
        let paths = StoragePaths::in_dir(dir.path());
        fs::write(
            dir.path().join(".env.local"),
            "MAGA_TEST_TOKEN=\"tok-123\"\n",
        )
        .unwrap();
        fs::create_dir_all(dir.path().join(".claude")).unwrap();
        fs::write(
            dir.path().join(".claude").join("settings.json"),
            "{\n  \"theme\": \"dark\"\n}\n",
        )
        .unwrap();

        let mut loaded = LoadedConfigs::default();
        let mut server = McpServerConfig::new_http("https://api.example.com/mcp");
        server.headers.insert(
            "Authorization".to_string(),
            "Bearer ${MAGA_TEST_TOKEN}".to_string(),
        );
        loaded.mcp.mcps.insert("api".to_string(), server);
        loaded
            .save_all(&paths, &loaded.mcp.mcps.clone())
            .expect("save_all");

        let read = |p: &Path| fs::read_to_string(p).unwrap();

        // Canonical registry: references only.
        let mcp_toml = read(&paths.mcp_toml);
        assert!(mcp_toml.contains("Bearer ${MAGA_TEST_TOKEN}") && !mcp_toml.contains("tok-123"));

        // Claude Code: ${VAR} reference + value in settings.json `env`, other keys kept.
        let claude = read(&paths.claude_json);
        assert!(claude.contains("Bearer ${MAGA_TEST_TOKEN}") && !claude.contains("tok-123"));
        let settings: serde_json::Value =
            serde_json::from_str(&read(&dir.path().join(".claude").join("settings.json"))).unwrap();
        assert_eq!(settings["env"]["MAGA_TEST_TOKEN"], "tok-123");
        assert_eq!(settings["theme"], "dark");

        // OpenCode: {file:} reference + one exact-bytes secret file, git-ignored.
        let opencode = read(&paths.opencode_json);
        assert!(
            opencode.contains("Bearer {file:") && opencode.contains("/secrets/MAGA_TEST_TOKEN}")
        );
        assert!(!opencode.contains("tok-123"));
        assert_eq!(
            read(&dir.path().join("secrets").join("MAGA_TEST_TOKEN")),
            "tok-123"
        );

        // No documented mechanism: literal in the harness's own local config, and reported.
        for file in [&paths.agy_json, &paths.copilot_json, &paths.grok_toml] {
            assert!(read(file).contains("tok-123"), "{}", file.display());
        }
        let literal_harnesses: Vec<HarnessKind> = loaded.secret_literals.keys().copied().collect();
        assert_eq!(
            literal_harnesses,
            [
                HarnessKind::Antigravity,
                HarnessKind::Copilot,
                HarnessKind::Grok
            ]
        );
        assert_eq!(loaded.secret_literals[&HarnessKind::Grok], ["api"]);

        // The mixed delivery converges: reloading and syncing again changes nothing.
        let mut reloaded = LoadedConfigs::load(&paths).expect("reload");
        assert_eq!(
            reloaded.check_headless(&paths),
            crate::domain::reconcile::ConvergenceStatus::Converged
        );
        assert!(!reloaded.sync_headless(&paths, false).expect("sync"));
    }

    #[test]
    fn upsert_claude_settings_env_merges_and_skips_unchanged_files() {
        let dir = tempdir().expect("create tempdir");
        let file = dir.path().join("settings.json");
        fs::write(&file, "{\"env\": {\"KEEP\": \"1\"}, \"model\": \"x\"}").unwrap();

        let mut vars = BTreeMap::new();
        vars.insert("NEW".to_string(), "v".to_string());
        upsert_claude_settings_env(&file, &vars).expect("upsert");
        let json: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(&file).unwrap()).unwrap();
        assert_eq!(json["env"]["KEEP"], "1");
        assert_eq!(json["env"]["NEW"], "v");
        assert_eq!(json["model"], "x");

        let before = fs::read_to_string(&file).unwrap();
        fs::remove_file(dir.path().join("settings.json.bak")).unwrap();
        upsert_claude_settings_env(&file, &vars).expect("noop upsert");
        assert_eq!(fs::read_to_string(&file).unwrap(), before);
        assert!(
            !dir.path().join("settings.json.bak").exists(),
            "unchanged file is not rewritten"
        );
    }

    const FAKE_SECRET: &str = "fake-secret-for-tests";

    /// Registry with a secret-bearing stdio server, a remote server with a secret header and a
    /// plain server; the fake secret lives in `.env.local` only.
    fn secret_fixture(dir: &Path) -> (StoragePaths, LoadedConfigs) {
        let paths = StoragePaths::in_dir(dir);
        fs::write(
            dir.join(".env.local"),
            format!("MAGA_TEST_DB_PASS=\"{FAKE_SECRET}\"\n"),
        )
        .unwrap();
        let mut loaded = LoadedConfigs::default();
        let mut db = McpServerConfig::new_stdio(
            "db-mcp",
            vec![
                "--dsn".into(),
                "sql://sa:${MAGA_TEST_DB_PASS}@host/app".into(),
            ],
        );
        db.env
            .insert("DB_PASS".into(), "${MAGA_TEST_DB_PASS}".into());
        let mut api = McpServerConfig::new_http("https://api.example.com/mcp");
        api.headers
            .insert("Authorization".into(), "Bearer ${MAGA_TEST_DB_PASS}".into());
        loaded.mcp.mcps.insert("db".into(), db);
        loaded.mcp.mcps.insert("api".into(), api);
        loaded.mcp.mcps.insert(
            "plain".into(),
            McpServerConfig::new_stdio("plain-mcp", vec!["--flag".into()]),
        );
        (paths, loaded)
    }

    /// Harness files with the temp dir replaced by `<DIR>` and LF endings, for golden compares.
    fn harness_files_normalized(paths: &StoragePaths, dir: &Path) -> Vec<(&'static str, String)> {
        let shown = dir.display().to_string();
        let mut needles = vec![shown.replace('\\', "\\\\"), shown.replace('\\', "/"), shown];
        if let Some(rel) =
            std::env::home_dir().and_then(|h| dir.strip_prefix(h).ok().map(PathBuf::from))
        {
            needles.insert(
                0,
                format!("~/{}", rel.display().to_string().replace('\\', "/")),
            );
        }
        [
            ("agy", &paths.agy_json),
            ("claude", &paths.claude_json),
            ("copilot", &paths.copilot_json),
            ("grok", &paths.grok_toml),
            ("opencode", &paths.opencode_json),
        ]
        .into_iter()
        .map(|(name, file)| {
            let mut text = fs::read_to_string(file).unwrap().replace("\r\n", "\n");
            for needle in &needles {
                text = text.replace(needle.as_str(), "<DIR>");
            }
            (name, text)
        })
        .collect()
    }

    /// Default delivery must stay byte-identical. Regenerate with `MAGA_UPDATE_GOLDEN=1`.
    #[test]
    fn default_delivery_output_matches_golden_files() {
        let dir = tempdir().expect("create tempdir");
        let (paths, mut loaded) = secret_fixture(dir.path());
        let canonical = loaded.mcp.mcps.clone();
        loaded
            .save_all_with_options(&paths, &canonical, false, None)
            .expect("save_all");
        for (name, text) in harness_files_normalized(&paths, dir.path()) {
            let golden = Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("src/domain/testdata")
                .join(format!("golden_default_{name}.txt"));
            if std::env::var_os("MAGA_UPDATE_GOLDEN").is_some() {
                fs::create_dir_all(golden.parent().unwrap()).unwrap();
                fs::write(&golden, &text).unwrap();
            }
            let expected = fs::read_to_string(&golden).unwrap().replace("\r\n", "\n");
            assert_eq!(text, expected, "{name} drifted from {}", golden.display());
        }
    }

    fn opt_in_to_exec(loaded: &mut LoadedConfigs) {
        for kind in HarnessKind::ALL {
            loaded.config.tools.get_mut(kind).secrets_via_exec = true;
        }
    }

    fn running_maga() -> String {
        std::env::current_exe()
            .unwrap()
            .to_string_lossy()
            .into_owned()
    }

    /// Every file under `dir` (harness configs, settings, secret files), as text.
    fn all_files_text(dir: &Path) -> String {
        let mut out = String::new();
        let mut stack = vec![dir.to_path_buf()];
        while let Some(path) = stack.pop() {
            if path.is_dir() {
                stack.extend(fs::read_dir(&path).unwrap().map(|e| e.unwrap().path()));
            } else if path.file_name().is_some_and(|n| n != ".env.local") {
                out.push_str(&fs::read_to_string(&path).unwrap_or_default());
            }
        }
        out
    }

    #[test]
    fn exec_opt_in_is_off_by_default_and_not_serialized_unless_set() {
        let default = MagaConfig::default();
        assert!(
            HarnessKind::ALL
                .into_iter()
                .all(|k| !default.tools.get(k).secrets_via_exec)
        );
        assert!(
            !default
                .to_toml_string()
                .unwrap()
                .contains("secrets_via_exec")
        );
        let parsed =
            MagaConfig::from_toml_str("[tools.grok]\nenabled = true\nsecrets_via_exec = true\n")
                .unwrap();
        assert!(parsed.tools.get(HarnessKind::Grok).secrets_via_exec);
        assert!(!parsed.tools.get(HarnessKind::Claude).secrets_via_exec);
    }

    #[test]
    fn exec_delivery_writes_stubs_without_any_secret_in_all_five_harnesses() {
        let dir = tempdir().expect("create tempdir");
        let (paths, mut loaded) = secret_fixture(dir.path());
        loaded.mcp.mcps.remove("api");
        opt_in_to_exec(&mut loaded);
        let canonical = loaded.mcp.mcps.clone();
        loaded
            .save_all_with_options(&paths, &canonical, false, None)
            .expect("save_all");

        // (a) the fake secret is nowhere except the private .env.local; no secrets dir or
        // Claude settings.json env is written either.
        assert!(!all_files_text(dir.path()).contains(FAKE_SECRET));
        assert!(!dir.path().join("secrets").exists());
        assert!(!dir.path().join(".claude").join("settings.json").exists());

        // (b) command is the absolute running binary, args are `exec <name>`.
        let exe = running_maga();
        for (name, doc) in [
            ("agy", &paths.agy_json),
            ("claude", &paths.claude_json),
            ("copilot", &paths.copilot_json),
        ] {
            let json: serde_json::Value =
                serde_json::from_str(&fs::read_to_string(doc).unwrap()).unwrap();
            let db = &json["mcpServers"]["db"];
            assert_eq!(db["command"], exe.as_str(), "{name}");
            assert_eq!(db["args"], serde_json::json!(["exec", "db"]), "{name}");
            assert!(db.get("env").is_none(), "{name}");
            assert_eq!(
                json["mcpServers"]["plain"]["command"], "plain-mcp",
                "{name}"
            );
        }
        let claude: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(&paths.claude_json).unwrap()).unwrap();
        assert_eq!(claude["mcpServers"]["db"]["type"], "stdio");
        let opencode: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(&paths.opencode_json).unwrap()).unwrap();
        assert_eq!(
            opencode["mcp"]["db"]["command"],
            serde_json::json!([exe, "exec", "db"])
        );
        assert!(opencode["mcp"]["db"].get("environment").is_none());
        let grok: toml::Table = fs::read_to_string(&paths.grok_toml)
            .unwrap()
            .parse()
            .unwrap();
        let db = &grok["mcp_servers"]["db"];
        assert_eq!(db["command"].as_str(), Some(exe.as_str()));
        assert_eq!(db["args"].as_array().unwrap().len(), 2);
        assert!(db.get("env").is_none());

        // (d) idempotent: a fresh load is converged and a second sync writes nothing.
        let mut reloaded = LoadedConfigs::load(&paths).expect("reload");
        reloaded.config.tools = loaded.config.tools.clone();
        assert_eq!(
            reloaded.check_headless(&paths),
            crate::domain::reconcile::ConvergenceStatus::Converged
        );
        assert!(!reloaded.sync_headless(&paths, false).expect("sync"));
        assert!(reloaded.exec_mode_report(&paths).is_empty());
    }

    #[test]
    fn save_all_refuses_to_write_an_exec_stub_as_a_definition() {
        let dir = tempdir().expect("create tempdir");
        let (paths, mut loaded) = secret_fixture(dir.path());
        let mut canonical = loaded.mcp.mcps.clone();
        canonical.insert("db".into(), crate::domain::secrets::exec_stub("db", "maga"));

        assert!(loaded.save_all(&paths, &canonical).is_err());
        assert!(!paths.mcp_toml.exists());
    }

    #[test]
    fn exec_stub_pointing_at_a_missing_binary_is_drift_and_sync_repairs_it() {
        let dir = tempdir().expect("create tempdir");
        let (paths, mut loaded) = secret_fixture(dir.path());
        loaded.mcp.mcps.remove("api");
        opt_in_to_exec(&mut loaded);
        let canonical = loaded.mcp.mcps.clone();
        loaded
            .save_all_with_options(&paths, &canonical, false, None)
            .expect("save_all");

        // Simulate a moved binary: rewrite the Claude entry to a path that does not exist.
        let gone = dir.path().join("moved-away").join("maga");
        let raw = fs::read_to_string(&paths.claude_json).unwrap();
        let moved = raw.replace(
            &running_maga().replace('\\', "\\\\"),
            &gone.to_string_lossy().replace('\\', "\\\\"),
        );
        assert_ne!(raw, moved, "the stub path must have been replaced");
        fs::write(&paths.claude_json, moved).unwrap();

        let mut reloaded = LoadedConfigs::load(&paths).expect("reload");
        reloaded.config.tools = loaded.config.tools.clone();
        assert!(
            reloaded
                .exec_unconverged_harnesses()
                .contains(&HarnessKind::Claude),
            "a stub whose binary is gone must be reported as drift"
        );
        assert!(reloaded.sync_headless(&paths, false).expect("sync"));
        let repaired: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(&paths.claude_json).unwrap()).unwrap();
        assert_eq!(
            repaired["mcpServers"]["db"]["command"],
            running_maga().as_str()
        );
    }

    #[test]
    fn exec_stub_paths_with_spaces_round_trip_through_every_adapter() {
        let exe = "C:\\Program Files\\maga tool\\maga.exe";
        let servers: BTreeMap<_, _> = [(
            "db".to_string(),
            crate::domain::secrets::exec_stub("db", exe),
        )]
        .into();
        let texts = [
            AgyDocument::default().to_json_string(&servers).unwrap(),
            ClaudeDocument::default().to_json_string(&servers).unwrap(),
            CopilotDocument::default().to_json_string(&servers).unwrap(),
            OpenCodeDocument::default()
                .to_json_string(&servers)
                .unwrap(),
        ];
        let parsed = [
            AgyDocument::parse_json_str(&texts[0]).unwrap().servers,
            ClaudeDocument::parse_json_str(&texts[1]).unwrap().servers,
            CopilotDocument::parse_json_str(&texts[2]).unwrap().servers,
            OpenCodeDocument::parse_json_str(&texts[3]).unwrap().servers,
            GrokDocument::parse_toml_str(
                &GrokDocument::default().to_toml_string(&servers).unwrap(),
            )
            .unwrap()
            .servers,
        ];
        for map in parsed {
            assert_eq!(map["db"].command.as_deref(), Some(exe));
            assert_eq!(map["db"].args, ["exec", "db"]);
        }
    }

    #[test]
    fn exec_mode_writes_http_servers_as_stubs_with_no_secret_left_behind() {
        let dir = tempdir().expect("create tempdir");
        let (paths, mut loaded) = secret_fixture(dir.path());
        opt_in_to_exec(&mut loaded);
        let canonical = loaded.mcp.mcps.clone();
        loaded
            .save_all_with_options(&paths, &canonical, false, None)
            .expect("save_all");

        // The remote server is now a stdio `maga exec api` entry everywhere: no header, no URL,
        // no secret on disk outside .env.local (the canonical mcp.toml keeps the URL).
        let text = all_files_text(dir.path());
        assert!(!text.contains(FAKE_SECRET));
        let claude: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(&paths.claude_json).unwrap()).unwrap();
        let api = &claude["mcpServers"]["api"];
        assert_eq!(api["type"], "stdio");
        assert_eq!(api["args"], serde_json::json!(["exec", "api"]));
        assert!(api.get("headers").is_none() && api.get("url").is_none());

        // Converged, idempotent, and nothing to warn about.
        let mut reloaded = LoadedConfigs::load(&paths).expect("reload");
        reloaded.config.tools = loaded.config.tools.clone();
        assert_eq!(
            reloaded.check_headless(&paths),
            crate::domain::reconcile::ConvergenceStatus::Converged
        );
        assert!(!reloaded.sync_headless(&paths, false).expect("sync"));
        assert!(reloaded.exec_mode_report(&paths).is_empty());
    }

    #[test]
    fn switching_to_exec_reports_leftover_plaintext_and_never_deletes_it() {
        let dir = tempdir().expect("create tempdir");
        let (paths, mut loaded) = secret_fixture(dir.path());
        loaded.mcp.mcps.remove("api");
        let canonical = loaded.mcp.mcps.clone();
        loaded
            .save_all_with_options(&paths, &canonical, false, None)
            .expect("default save");
        let settings_path = dir.path().join(".claude").join("settings.json");
        let settings_before = fs::read_to_string(&settings_path).unwrap();
        assert!(settings_before.contains(FAKE_SECRET));

        // Opting in makes the harnesses drift (they still hold plaintext), so sync rewrites.
        let mut reloaded = LoadedConfigs::load(&paths).expect("reload");
        opt_in_to_exec(&mut reloaded);
        assert!(matches!(
            reloaded.check_headless(&paths),
            crate::domain::reconcile::ConvergenceStatus::Drift { .. }
        ));
        let before = reloaded.exec_mode_report(&paths);
        assert!(
            before
                .iter()
                .any(|w| w.contains("plaintext secrets remain in")
                    && w.contains("1 entries (db)")
                    && w.contains("mcp_config.json"))
        );
        assert!(reloaded.sync_headless(&paths, false).expect("sync"));

        // Harness files are clean; Claude's env block is reported, not removed.
        let after = reloaded.exec_mode_report(&paths);
        assert_eq!(after.len(), 1, "{after:?}");
        assert!(
            after[0].contains("settings.json")
                && after[0].contains("1 entries (MAGA_TEST_DB_PASS)")
        );
        assert_eq!(fs::read_to_string(&settings_path).unwrap(), settings_before);
        assert!(after.iter().all(|w| !w.contains(FAKE_SECRET)));
        assert!(
            !fs::read_to_string(&paths.grok_toml)
                .unwrap()
                .contains(FAKE_SECRET)
        );
        assert!(!reloaded.sync_headless(&paths, false).expect("second sync"));

        // Opting out again restores the default delivery.
        for kind in HarnessKind::ALL {
            reloaded.config.tools.get_mut(kind).secrets_via_exec = false;
        }
        assert!(reloaded.sync_headless(&paths, false).expect("revert sync"));
        assert!(
            fs::read_to_string(&paths.grok_toml)
                .unwrap()
                .contains(FAKE_SECRET)
        );
    }
    #[test]
    fn exec_stub_without_a_canonical_server_is_not_imported_from_a_harness() {
        let mut loaded = LoadedConfigs::default();
        loaded.mcp.mcps.insert(
            "known".to_string(),
            McpServerConfig::new_stdio("known-cmd", vec![]),
        );
        for name in ["known", "orphan"] {
            loaded.claude.servers.insert(
                name.to_string(),
                crate::domain::secrets::exec_stub(name, "maga"),
            );
        }
        let claude = loaded
            .enabled_harness_servers()
            .into_iter()
            .find(|(kind, _)| *kind == HarnessKind::Claude)
            .map(|(_, servers)| servers)
            .expect("claude is enabled by default");
        assert_eq!(claude["known"].command.as_deref(), Some("known-cmd"));
        assert!(
            !claude.contains_key("orphan"),
            "orphan stub must not become canonical"
        );
    }

    /// Saves `on` (enabled) and `off` (disabled), then reloads from disk.
    fn scope_fixture(paths: &StoragePaths) -> LoadedConfigs {
        let mut off = McpServerConfig::new_stdio("off-cmd", vec![]);
        off.enabled = false;
        let canonical = BTreeMap::from([
            (
                "on".to_string(),
                McpServerConfig::new_stdio("on-cmd", vec![]),
            ),
            ("off".to_string(), off),
        ]);
        LoadedConfigs::default()
            .save_all(paths, &canonical)
            .expect("save");
        LoadedConfigs::load(paths).expect("load")
    }

    fn user_scope(paths: &StoragePaths) -> serde_json::Value {
        let text = fs::read_to_string(&paths.claude_json).unwrap();
        serde_json::from_str::<serde_json::Value>(&text).unwrap()["mcpServers"].clone()
    }

    fn converged(loaded: &LoadedConfigs, paths: &StoragePaths) -> bool {
        matches!(
            loaded.check_headless(paths),
            crate::domain::reconcile::ConvergenceStatus::Converged
        )
    }

    #[test]
    fn claude_user_scope_omits_disabled_servers_without_reporting_drift() {
        let dir = tempdir().unwrap();
        let paths = StoragePaths::in_dir(dir.path());
        let mut loaded = scope_fixture(&paths);

        assert!(user_scope(&paths).get("off").is_none());
        assert!(user_scope(&paths).get("on").is_some());
        assert!(converged(&loaded, &paths));
        assert!(!loaded.sync_headless(&paths, false).unwrap());

        // A live reload keeps the omitted server instead of treating it as deleted.
        let prev = loaded.mcp.mcps.clone();
        let live = crate::domain::reconcile::reconcile_live_reload_harnesses(
            &prev,
            &prev,
            &loaded.enabled_harness_servers(),
        );
        assert!(live.conflicts.is_empty());
        assert_eq!(live.canonical, prev);
    }

    #[test]
    fn claude_omitted_server_is_written_again_once_enabled_by_hand() {
        let dir = tempdir().unwrap();
        let paths = StoragePaths::in_dir(dir.path());
        let mut loaded = scope_fixture(&paths);
        // Claude is the only harness, where a wrong reading would delete the server.
        for kind in HarnessKind::ALL {
            loaded.config.tools.get_mut(kind).enabled = kind == HarnessKind::Claude;
        }
        loaded.save_config(&paths).unwrap();
        loaded.mcp.mcps.get_mut("off").unwrap().enabled = true;
        fs::write(&paths.mcp_toml, loaded.mcp.to_toml_string().unwrap()).unwrap();

        let mut reloaded = LoadedConfigs::load(&paths).unwrap();
        assert!(!converged(&reloaded, &paths));
        assert!(reloaded.sync_headless(&paths, false).unwrap());
        assert!(user_scope(&paths).get("off").is_some());
        assert!(reloaded.mcp.mcps["off"].enabled);
    }

    #[test]
    fn sync_removes_disabled_entries_left_by_older_versions_but_not_edited_ones() {
        let dir = tempdir().unwrap();
        let paths = StoragePaths::in_dir(dir.path());
        scope_fixture(&paths);
        // What an older maga left behind: the entry in user scope plus the disable toggle.
        let write_legacy = |command: &str, disabled: &str| {
            let text = fs::read_to_string(&paths.claude_json).unwrap();
            let mut doc: serde_json::Value = serde_json::from_str(&text).unwrap();
            doc["mcpServers"]["off"] = serde_json::json!({"type": "stdio", "command": command});
            doc["disabledMcpServers"] = serde_json::from_str(disabled).unwrap();
            fs::write(&paths.claude_json, doc.to_string()).unwrap();
            let _ = fs::remove_file(dir.path().join(".claude.omitted"));
        };

        write_legacy("off-cmd", r#"["off"]"#);
        let mut loaded = LoadedConfigs::load(&paths).unwrap();
        assert!(!converged(&loaded, &paths));
        assert!(loaded.sync_headless(&paths, false).unwrap());
        assert!(user_scope(&paths).get("off").is_none());
        assert_eq!(loaded.mcp.mcps["off"].command.as_deref(), Some("off-cmd"));
        let backup = fs::read_to_string(dir.path().join(".claude.json.bak")).unwrap();
        assert!(backup.contains("off-cmd"));

        write_legacy("edited-by-hand", "[]");
        let mut loaded = LoadedConfigs::load(&paths).unwrap();
        assert!(matches!(
            loaded.sync_headless(&paths, false),
            Err(HeadlessSyncError::Conflicted(_))
        ));
        assert_eq!(user_scope(&paths)["off"]["command"], "edited-by-hand");
    }
}
