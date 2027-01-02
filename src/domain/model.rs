use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

/// Transport mechanism used by an MCP server.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Transport {
    Stdio,
    Http,
}

impl Transport {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Stdio => "stdio",
            Self::Http => "http",
        }
    }
}

/// Project scoping policy for harnesses with per-project isolation (e.g., Claude Code).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ProjectPolicy {
    #[default]
    Mirror,
    Preserve,
}

fn is_default_project_policy(policy: &ProjectPolicy) -> bool {
    matches!(policy, ProjectPolicy::Mirror)
}

/// Canonical representation of an MCP server managed by `maga`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct McpServerConfig {
    #[serde(default = "default_enabled")]
    pub enabled: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    pub transport: Transport,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub command: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub args: Vec<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub env: BTreeMap<String, String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub headers: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub harnesses: BTreeMap<HarnessKind, bool>,
    #[serde(default, skip_serializing_if = "is_default_project_policy")]
    pub project_policy: ProjectPolicy,
}

fn default_enabled() -> bool {
    true
}

/// Normalizes an optional MCP server description by trimming outer whitespace and returning
/// `None` if the trimmed string is empty.
pub fn normalize_mcp_description(raw: Option<String>) -> Option<String> {
    raw.and_then(|s| {
        let trimmed = s.trim();
        if trimmed.is_empty() {
            None
        } else {
            Some(trimmed.to_string())
        }
    })
}

impl McpServerConfig {
    pub fn new_stdio(command: impl Into<String>, args: Vec<String>) -> Self {
        Self {
            enabled: true,
            description: None,
            transport: Transport::Stdio,
            command: Some(command.into()),
            args,
            env: BTreeMap::new(),
            url: None,
            headers: BTreeMap::new(),
            harnesses: BTreeMap::new(),
            project_policy: ProjectPolicy::Mirror,
        }
    }

    pub fn new_http(url: impl Into<String>) -> Self {
        Self {
            enabled: true,
            description: None,
            transport: Transport::Http,
            command: None,
            args: Vec::new(),
            env: BTreeMap::new(),
            url: Some(url.into()),
            headers: BTreeMap::new(),
            harnesses: BTreeMap::new(),
            project_policy: ProjectPolicy::Mirror,
        }
    }

    /// Returns the effective enabled state for a specific harness.
    pub fn enabled_for_harness(&self, harness: HarnessKind) -> bool {
        self.harnesses
            .get(&harness)
            .copied()
            .unwrap_or(self.enabled)
    }

    /// Trims `self.description` in-place and sets it to `None` when blank.
    pub fn normalize_description(&mut self) {
        self.description = normalize_mcp_description(self.description.take());
    }

    /// Validates that required fields for the selected transport are present and non-empty.
    pub fn validate(&self) -> Result<(), String> {
        match self.transport {
            Transport::Stdio => {
                let cmd = self.command.as_deref().unwrap_or("").trim();
                if cmd.is_empty() {
                    return Err("Stdio MCP server requires a non-empty `command`.".to_string());
                }
            }
            Transport::Http => {
                let url = self.url.as_deref().unwrap_or("").trim();
                if url.is_empty() {
                    return Err("HTTP MCP server requires a non-empty `url`.".to_string());
                }
            }
        }
        Ok(())
    }

    /// Compares core definition fields (ignoring `enabled` and `description`) to detect definition drift.
    pub fn same_definition(&self, other: &Self) -> bool {
        self.transport == other.transport
            && self.command == other.command
            && self.args == other.args
            && self.env == other.env
            && self.url == other.url
            && self.headers == other.headers
    }

    /// Compares harness-visible fields (`enabled` and transport definition, ignoring `description`).
    pub fn same_harness_state(&self, other: &Self) -> bool {
        self.enabled == other.enabled && self.same_definition(other)
    }

    /// Primary endpoint summary (`command` + `args` or `url`) for list filtering and display.
    pub fn endpoint_summary(&self) -> String {
        match self.transport {
            Transport::Stdio => {
                let cmd = self.command.as_deref().unwrap_or("");
                if self.args.is_empty() {
                    cmd.to_string()
                } else {
                    format!("{} {}", cmd, self.args.join(" "))
                }
            }
            Transport::Http => self.url.clone().unwrap_or_default(),
        }
    }

    /// Returns a new configuration with environment variable placeholders (`${VAR}` and `$VAR`)
    /// interpolated from `env`. Missing placeholders are preserved literally.
    pub fn interpolate(&self, env: &BTreeMap<String, String>) -> Self {
        let command = self.command.as_ref().map(|c| interpolate_string(c, env));
        let args = self
            .args
            .iter()
            .map(|a| interpolate_string(a, env))
            .collect();
        let mut new_env = BTreeMap::new();
        for (k, v) in &self.env {
            new_env.insert(k.clone(), interpolate_string(v, env));
        }
        let url = self.url.as_ref().map(|u| interpolate_string(u, env));
        let mut new_headers = BTreeMap::new();
        for (k, v) in &self.headers {
            new_headers.insert(k.clone(), interpolate_string(v, env));
        }

        Self {
            enabled: self.enabled,
            description: self.description.clone(),
            transport: self.transport,
            command,
            args,
            env: new_env,
            url,
            headers: new_headers,
            harnesses: self.harnesses.clone(),
            project_policy: self.project_policy,
        }
    }

    /// Normalizes this server's command and arguments in-place by unwrapping Windows `cmd /c` shims.
    pub fn unwrap_windows_shim(&mut self) {
        if self.transport == Transport::Stdio {
            let (cmd, args) = normalize_command_and_args(self.command.as_deref(), &self.args);
            self.command = cmd;
            self.args = args;
        }
    }

    /// Names of all `${VAR}` / `$VAR` placeholders (without `:-default`) used by this server.
    pub fn referenced_env_vars(&self) -> BTreeSet<String> {
        self.collect_placeholders(false)
    }

    /// Like [`Self::referenced_env_vars`] but also names that carry a `${VAR:-default}`.
    pub fn referenced_env_vars_with_defaults(&self) -> BTreeSet<String> {
        self.collect_placeholders(true)
    }

    fn collect_placeholders(&self, include_defaults: bool) -> BTreeSet<String> {
        let mut names = BTreeSet::new();
        let fields = self
            .command
            .iter()
            .chain(&self.args)
            .chain(self.env.values())
            .chain(&self.url)
            .chain(self.headers.values());
        for field in fields {
            extract_placeholders(field, include_defaults, &mut names);
        }
        names
    }

    /// Returns the sorted names of `${VAR}` / `$VAR` placeholders in this configuration
    /// that have no value in `env`. Placeholders with `${VAR:-fallback}` defaults resolve
    /// via the fallback and are never reported.
    pub fn unresolved_env_vars(&self, env: &BTreeMap<String, String>) -> Vec<String> {
        let mut names = BTreeSet::new();
        if let Some(c) = &self.command {
            extract_plain_placeholders(c, &mut names);
        }
        for a in &self.args {
            extract_plain_placeholders(a, &mut names);
        }
        for v in self.env.values() {
            extract_plain_placeholders(v, &mut names);
        }
        if let Some(u) = &self.url {
            extract_plain_placeholders(u, &mut names);
        }
        for h in self.headers.values() {
            extract_plain_placeholders(h, &mut names);
        }
        names.into_iter().filter(|n| !env.contains_key(n)).collect()
    }

    /// True when `env`, `headers` or the `url` query hold literal values for secret-looking
    /// names (tokens, keys, passwords...) instead of `${VAR}` references.
    pub fn has_literal_secrets(&self) -> bool {
        !self
            .clone()
            .externalize_secrets("probe", &BTreeMap::new())
            .is_empty()
    }

    /// Replaces literal secret values with `${VAR}` references in place and returns the
    /// `VAR -> value` pairs the caller must persist (e.g. in `.env.local`).
    ///
    /// Covers `env` values, `headers` values and secret-looking `url` query parameters.
    /// A variable name is reused when `known_env` already holds the same value; on a clash
    /// with a different value the server name is prefixed. Values a dotenv file cannot
    /// represent (newlines, both quote kinds) are left untouched.
    /// ponytail: `args` are not scanned (flag/positional secrets are not name-addressable).
    pub fn externalize_secrets(
        &mut self,
        server_name: &str,
        known_env: &BTreeMap<String, String>,
    ) -> BTreeMap<String, String> {
        let server = sanitize_var_name(server_name);
        let mut found: BTreeMap<String, String> = BTreeMap::new();
        let mut claim = |preferred: String, value: &str| -> String {
            let mut name = preferred.clone();
            let mut n = 1;
            loop {
                let taken = found.get(&name).or_else(|| known_env.get(&name));
                match taken {
                    None => break,
                    Some(existing) if existing == value => break,
                    Some(_) => {
                        name = if n == 1 {
                            format!("{server}_{preferred}")
                        } else {
                            format!("{server}_{preferred}_{n}")
                        };
                        n += 1;
                    }
                }
            }
            found.insert(name.clone(), value.to_string());
            name
        };

        for (key, value) in &mut self.env {
            if is_literal_secret(key, value) {
                let name = claim(sanitize_var_name(key), value);
                *value = format!("${{{name}}}");
            }
        }

        for (key, value) in &mut self.headers {
            let (scheme, secret) = match value.split_once(' ') {
                Some((s, rest)) if matches!(s, "Bearer" | "Basic" | "Token") => {
                    (format!("{s} "), rest)
                }
                _ => (String::new(), value.as_str()),
            };
            if is_literal_secret(key, secret) {
                let name = claim(format!("{server}_{}", sanitize_var_name(key)), secret);
                *value = format!("{scheme}${{{name}}}");
            }
        }

        if let Some(url) = &self.url
            && let Some((base, query)) = url.split_once('?')
        {
            let (query, fragment) = match query.split_once('#') {
                Some((q, f)) => (q, format!("#{f}")),
                None => (query, String::new()),
            };
            let rewritten: Vec<String> = query
                .split('&')
                .map(|pair| match pair.split_once('=') {
                    Some((k, v)) if is_literal_secret(k, v) => {
                        let name = claim(format!("{server}_{}", sanitize_var_name(k)), v);
                        format!("{k}=${{{name}}}")
                    }
                    _ => pair.to_string(),
                })
                .collect();
            self.url = Some(format!("{base}?{}{fragment}", rewritten.join("&")));
        }

        found
    }

    /// True when `self` (a harness copy) is `canonical` with its `${VAR}` references already
    /// resolved to values: equal after interpolation but not literally.
    pub fn is_resolved_copy_of(&self, canonical: &Self, env: &BTreeMap<String, String>) -> bool {
        let mut this = self.clone();
        this.unwrap_windows_shim();
        let mut canon = canonical.clone();
        canon.unwrap_windows_shim();
        let resolved = canon.interpolate(env);
        !this.same_definition(&canon) && this.same_definition(&resolved)
    }

    /// Like [`Self::is_resolved_copy_of`] but looking only at `env` and `headers` values: the
    /// fields where OpenCode keeps references while it resolves everything else.
    pub fn has_resolved_env_or_headers(
        &self,
        canonical: &Self,
        env: &BTreeMap<String, String>,
    ) -> bool {
        let resolved = canonical.interpolate(env);
        let differs = |mine: &BTreeMap<String, String>,
                       canon: &BTreeMap<String, String>,
                       res: &BTreeMap<String, String>| {
            mine.iter()
                .any(|(k, v)| canon.get(k).is_some_and(|c| c != v) && res.get(k) == Some(v))
        };
        differs(&self.env, &canonical.env, &resolved.env)
            || differs(&self.headers, &canonical.headers, &resolved.headers)
    }

    /// Prepares this configuration for export to a target harness on the specified OS.
    /// Keeps `${VAR}` references as-is (secrets never land in harness files) and wraps
    /// non-PE commands in `cmd /c` on Windows.
    pub fn for_harness_export(&self, is_windows: bool) -> Self {
        if self.transport == Transport::Stdio {
            let (cmd, args) =
                wrap_command_for_platform(self.command.as_deref(), &self.args, is_windows);
            Self {
                command: cmd,
                args,
                ..self.clone()
            }
        } else {
            self.clone()
        }
    }

    /// Compares this harness-provided configuration against a canonical configuration,
    /// field by field: each string may be literally equal or equal after `${VAR}`
    /// interpolation, so harnesses that keep references in some fields (headers, env) and hold
    /// resolved values in others (URL, args) still match. Windows shims are normalised.
    pub fn matches_canonical_or_interpolated(
        &self,
        canonical: &Self,
        env: &BTreeMap<String, String>,
    ) -> bool {
        let mut this = self.clone();
        this.unwrap_windows_shim();
        let mut canon = canonical.clone();
        canon.unwrap_windows_shim();

        if this.same_harness_state(&canon) {
            return true;
        }
        if this.enabled != canon.enabled || this.transport != canon.transport {
            return false;
        }
        let eq =
            |mine: &str, theirs: &str| mine == theirs || mine == interpolate_string(theirs, env);
        let opt = |mine: &Option<String>, theirs: &Option<String>| match (mine, theirs) {
            (None, None) => true,
            (Some(m), Some(t)) => eq(m, t),
            _ => false,
        };
        let map = |mine: &BTreeMap<String, String>, theirs: &BTreeMap<String, String>| {
            mine.len() == theirs.len()
                && mine
                    .iter()
                    .all(|(k, v)| theirs.get(k).is_some_and(|t| eq(v, t)))
        };
        opt(&this.command, &canon.command)
            && this.args.len() == canon.args.len()
            && this.args.iter().zip(&canon.args).all(|(m, t)| eq(m, t))
            && map(&this.env, &canon.env)
            && opt(&this.url, &canon.url)
            && map(&this.headers, &canon.headers)
    }
}

/// Upper-cases `raw` and maps every non-alphanumeric character to `_` (valid env var name).
fn sanitize_var_name(raw: &str) -> String {
    raw.chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() {
                c.to_ascii_uppercase()
            } else {
                '_'
            }
        })
        .collect()
}

/// A non-empty, dotenv-storable value with no `$` reference under a secret-looking name.
fn is_literal_secret(name: &str, value: &str) -> bool {
    const MARKERS: [&str; 8] = [
        "TOKEN",
        "SECRET",
        "PASS",
        "KEY",
        "AUTH",
        "CREDENTIAL",
        "BEARER",
        "SIGNATURE",
    ];
    let upper = name.to_ascii_uppercase();
    !value.trim().is_empty()
        && !value.contains('$')
        && MARKERS.iter().any(|m| upper.contains(m))
        && dotenv_quote(value).is_some()
}

/// Renders `value` for a `.env` line using the quoting `parse_dotenv_str` understands;
/// `None` when no quoting can round-trip it.
pub fn dotenv_quote(value: &str) -> Option<String> {
    if value.contains(['\n', '\r']) {
        return None;
    }
    match (value.contains('"'), value.contains('\'')) {
        (false, _) => Some(format!("\"{value}\"")),
        (true, false) => Some(format!("'{value}'")),
        (true, true) => None,
    }
}

const REDACTED: &str = "***";

pub fn looks_like_secret_name(name: &str) -> bool {
    const MARKERS: [&str; 9] = [
        "TOKEN",
        "SECRET",
        "PASS",
        "KEY",
        "AUTH",
        "CREDENTIAL",
        "BEARER",
        "SIGNATURE",
        "DSN",
    ];
    let upper = name.to_ascii_uppercase();
    MARKERS.iter().any(|m| upper.contains(m))
}

/// True when the value is made of `${VAR}` references (a name, not a secret) or is empty.
fn is_reference_or_empty(value: &str) -> bool {
    let mut names = BTreeSet::new();
    extract_plain_placeholders(value, &mut names);
    value.trim().is_empty() || !names.is_empty()
}

/// Masks the password of `scheme://user:pass@host` and secret-looking query parameter values,
/// pushing each removed value into `found`.
fn mask_url(input: &str, found: &mut Vec<String>) -> String {
    let mut out = input.to_string();
    if let Some(scheme_end) = out.find("://") {
        let authority_start = scheme_end + 3;
        let authority_end = out[authority_start..]
            .find(['/', '?', '#'])
            .map_or(out.len(), |i| authority_start + i);
        if let Some(at) = out[authority_start..authority_end].rfind('@') {
            let userinfo_end = authority_start + at;
            if let Some(colon) = out[authority_start..userinfo_end].find(':') {
                let pass_start = authority_start + colon + 1;
                let password = out[pass_start..userinfo_end].to_string();
                if !is_reference_or_empty(&password) {
                    found.push(password);
                    out.replace_range(pass_start..userinfo_end, REDACTED);
                }
            }
        }
    }
    if let Some((base, rest)) = out.split_once('?') {
        let (query, fragment) = match rest.split_once('#') {
            Some((q, f)) => (q, format!("#{f}")),
            None => (rest, String::new()),
        };
        let masked: Vec<String> = query
            .split('&')
            .map(|pair| match pair.split_once('=') {
                Some((k, v)) if looks_like_secret_name(k) && !is_reference_or_empty(v) => {
                    found.push(v.to_string());
                    format!("{k}={REDACTED}")
                }
                _ => pair.to_string(),
            })
            .collect();
        out = format!("{base}?{}{fragment}", masked.join("&"));
    }
    out
}

impl McpServerConfig {
    /// A copy that is safe to show to an agent or in logs: literal values of secret-looking
    /// `env`/`headers` entries, flag values (`--token x`, `--api-key=x`, `KEY=x`) and URL
    /// credentials become `***`. `${VAR}` references stay, since they are names.
    pub fn redacted(&self) -> Self {
        self.redact_into(&mut Vec::new())
    }

    /// The literal secret values [`Self::redacted`] removes, for scrubbing free-form text
    /// (error messages, probe output) that might echo them.
    pub fn secret_fragments(&self) -> Vec<String> {
        let mut found = Vec::new();
        self.redact_into(&mut found);
        found
    }

    fn redact_into(&self, found: &mut Vec<String>) -> Self {
        let mut out = self.clone();
        for (key, value) in out.env.iter_mut().chain(out.headers.iter_mut()) {
            if looks_like_secret_name(key) && !is_reference_or_empty(value) {
                // Keep a scheme such as "Bearer " visible.
                *value = match value.split_once(' ') {
                    Some((scheme, token)) if matches!(scheme, "Bearer" | "Basic" | "Token") => {
                        found.push(token.to_string());
                        format!("{scheme} {REDACTED}")
                    }
                    _ => {
                        found.push(value.clone());
                        REDACTED.to_string()
                    }
                };
            }
        }
        out.url = out.url.as_deref().map(|u| mask_url(u, found));

        let mut flag_takes_secret = false;
        for arg in &mut out.args {
            let is_flag = arg.starts_with('-');
            let bare = arg.trim_start_matches('-');
            if let Some((name, value)) = bare.split_once('=')
                && looks_like_secret_name(name)
                && !is_reference_or_empty(value)
            {
                found.push(value.to_string());
                let prefix = &arg[..arg.len() - bare.len()];
                *arg = format!("{prefix}{name}={REDACTED}");
                flag_takes_secret = false;
            } else if is_flag {
                flag_takes_secret = looks_like_secret_name(bare) && !bare.contains('=');
            } else if flag_takes_secret && !is_reference_or_empty(arg) {
                *arg = if arg.contains("://") {
                    mask_url(arg, found)
                } else {
                    found.push(arg.clone());
                    REDACTED.to_string()
                };
                flag_takes_secret = false;
            } else {
                *arg = mask_url(arg, found);
                flag_takes_secret = false;
            }
        }
        out
    }
}

/// Parses environment variables from a dotenv formatted string.
/// Supports standard KEY=VALUE lines, quotes, `export` prefixes, and `#` comments.
pub fn parse_dotenv_str(input: &str) -> BTreeMap<String, String> {
    let mut map = BTreeMap::new();
    for raw_line in input.lines() {
        let mut line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if let Some(rest) = line.strip_prefix("export ") {
            line = rest.trim();
        }
        let Some((raw_key, raw_val)) = line.split_once('=') else {
            continue;
        };
        let key = raw_key.trim();
        if key.is_empty() {
            continue;
        }

        let mut val = raw_val.trim();
        if val.starts_with('"') {
            if let Some(end) = val[1..].find('"') {
                val = &val[1..1 + end];
            } else {
                val = val.trim_start_matches('"');
            }
        } else if val.starts_with('\'') {
            if let Some(end) = val[1..].find('\'') {
                val = &val[1..1 + end];
            } else {
                val = val.trim_start_matches('\'');
            }
        } else if let Some((clean_val, _)) = val.split_once('#') {
            val = clean_val.trim();
        }

        map.insert(key.to_string(), val.to_string());
    }
    map
}

/// Default search paths for dotenv files:
/// 1. `~/.env.local`
/// 2. `~/.config/maga/.env.local`
pub fn default_dotenv_paths() -> Vec<PathBuf> {
    vec![
        crate::domain::storage::expand_tilde("~/.env.local"),
        crate::domain::storage::expand_tilde("~/.config/maga/.env.local"),
    ]
}

/// Loads environment variables from the given dotenv search paths in order,
/// overlaid on process environment variables (`std::env::vars()`).
/// Later file entries override earlier entries, and files override process variables.
pub fn load_env_context(search_paths: &[PathBuf]) -> BTreeMap<String, String> {
    let mut env: BTreeMap<String, String> = std::env::vars().collect();
    for path in search_paths {
        if path.is_file()
            && let Ok(content) = std::fs::read_to_string(path)
        {
            let parsed = parse_dotenv_str(&content);
            env.extend(parsed);
        }
    }
    crate::domain::vault::expand(&mut env, crate::domain::vault::get);
    env
}

/// Loads environment variables from default dotenv locations overlaid on process env.
pub fn load_default_env() -> BTreeMap<String, String> {
    load_env_context(&default_dotenv_paths())
}

/// Interpolates `${VAR}` and `$VAR` placeholders within `input` using `env`.
/// Supports default fallback `${VAR:-default}`. Missing or malformed placeholders
/// are safely preserved without panic.
pub fn interpolate_string(input: &str, env: &BTreeMap<String, String>) -> String {
    let mut out = String::with_capacity(input.len());
    let chars: Vec<char> = input.chars().collect();
    let len = chars.len();
    let mut i = 0;

    while i < len {
        if chars[i] == '$' {
            if i + 1 < len && chars[i + 1] == '{' {
                if let Some(close_rel) = chars[i + 2..].iter().position(|&c| c == '}') {
                    let close_idx = i + 2 + close_rel;
                    let expr: String = chars[i + 2..close_idx].iter().collect();
                    if let Some((var, def)) = expr.split_once(":-") {
                        let var = var.trim();
                        if let Some(val) = env.get(var) {
                            out.push_str(val);
                        } else {
                            out.push_str(def);
                        }
                    } else {
                        let var = expr.trim();
                        if !var.is_empty() {
                            if let Some(val) = env.get(var) {
                                out.push_str(val);
                            } else {
                                let raw: String = chars[i..=close_idx].iter().collect();
                                out.push_str(&raw);
                            }
                        } else {
                            let raw: String = chars[i..=close_idx].iter().collect();
                            out.push_str(&raw);
                        }
                    }
                    i = close_idx + 1;
                    continue;
                } else {
                    let raw: String = chars[i..].iter().collect();
                    out.push_str(&raw);
                    break;
                }
            } else if i + 1 < len && (chars[i + 1].is_ascii_alphabetic() || chars[i + 1] == '_') {
                let mut end = i + 1;
                while end < len && (chars[end].is_ascii_alphanumeric() || chars[end] == '_') {
                    end += 1;
                }
                let var: String = chars[i + 1..end].iter().collect();
                if let Some(val) = env.get(&var) {
                    out.push_str(val);
                } else {
                    let raw: String = chars[i..end].iter().collect();
                    out.push_str(&raw);
                }
                i = end;
                continue;
            } else {
                out.push('$');
                i += 1;
            }
        } else {
            out.push(chars[i]);
            i += 1;
        }
    }

    out
}

/// Extracts variable names referenced by `${VAR}` or `$VAR` placeholders (no
/// `${VAR:-fallback}` defaults, which resolve via the fallback and never go missing).
fn extract_plain_placeholders(input: &str, out: &mut BTreeSet<String>) {
    extract_placeholders(input, false, out);
}

/// Like [`extract_plain_placeholders`], optionally also collecting `${VAR:-default}` names.
pub(crate) fn extract_placeholders(
    input: &str,
    include_defaults: bool,
    out: &mut BTreeSet<String>,
) {
    let chars: Vec<char> = input.chars().collect();
    let len = chars.len();
    let mut i = 0;
    while i < len {
        if chars[i] != '$' {
            i += 1;
            continue;
        }
        if i + 1 < len && chars[i + 1] == '{' {
            if let Some(close_rel) = chars[i + 2..].iter().position(|&c| c == '}') {
                let close_idx = i + 2 + close_rel;
                let expr: String = chars[i + 2..close_idx].iter().collect();
                let (var, has_default) = match expr.split_once(":-") {
                    Some((var, _)) => (var.trim(), true),
                    None => (expr.trim(), false),
                };
                if !var.is_empty() && (include_defaults || !has_default) {
                    out.insert(var.to_string());
                }
                i = close_idx + 1;
                continue;
            } else {
                break;
            }
        }
        if i + 1 < len && (chars[i + 1].is_ascii_alphabetic() || chars[i + 1] == '_') {
            let mut end = i + 1;
            while end < len && (chars[end].is_ascii_alphanumeric() || chars[end] == '_') {
                end += 1;
            }
            out.insert(chars[i + 1..end].iter().collect());
            i = end;
        } else {
            i += 1;
        }
    }
}

/// Normalizes command and args by unwrapping Windows `cmd /c <command> ...` shims
/// into a canonical bare command and its arguments.
pub fn normalize_command_and_args(
    command: Option<&str>,
    args: &[String],
) -> (Option<String>, Vec<String>) {
    let Some(cmd) = command else {
        return (None, args.to_vec());
    };

    let trimmed = cmd.trim();
    let is_cmd = trimmed.eq_ignore_ascii_case("cmd") || trimmed.eq_ignore_ascii_case("cmd.exe");

    if is_cmd && args.len() >= 2 && args[0].eq_ignore_ascii_case("/c") {
        let bare_cmd = args[1].clone();
        let remaining_args = args[2..].to_vec();
        (Some(bare_cmd), remaining_args)
    } else {
        (Some(trimmed.to_string()), args.to_vec())
    }
}

/// Wraps command and args for Windows execution when needed.
/// Bare CLI tools (e.g. `dbhub`, `npx`) on Windows require `cmd /c` wrapping
/// to spawn correctly in harness environments.
pub fn wrap_command_for_platform(
    command: Option<&str>,
    args: &[String],
    is_windows: bool,
) -> (Option<String>, Vec<String>) {
    let Some(cmd) = command else {
        return (None, args.to_vec());
    };

    let trimmed = cmd.trim();
    if trimmed.is_empty() {
        return (Some(trimmed.to_string()), args.to_vec());
    }

    if !is_windows {
        return (Some(trimmed.to_string()), args.to_vec());
    }

    let lower = trimmed.to_ascii_lowercase();
    let is_shell_or_exe = lower == "cmd"
        || lower == "cmd.exe"
        || lower == "powershell"
        || lower == "powershell.exe"
        || lower == "pwsh"
        || lower == "pwsh.exe"
        || lower.ends_with(".exe")
        || lower.ends_with(".bat");

    if is_shell_or_exe {
        (Some(trimmed.to_string()), args.to_vec())
    } else {
        let mut wrapped = Vec::with_capacity(args.len() + 2);
        wrapped.push("/c".to_string());
        wrapped.push(trimmed.to_string());
        wrapped.extend_from_slice(args);
        (Some("cmd".to_string()), wrapped)
    }
}

/// Periodic auto-refresh settings in `~/.config/maga/config.toml`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RefreshConfig {
    #[serde(default = "default_enabled")]
    pub enabled: bool,
    #[serde(default = "default_refresh_interval")]
    pub interval_secs: u64,
}

fn default_refresh_interval() -> u64 {
    5
}

impl Default for RefreshConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            interval_secs: default_refresh_interval(),
        }
    }
}

pub const DEFAULT_AGY_CONFIG_PATH: &str = "~/.gemini/config/mcp_config.json";
pub const DEFAULT_CLAUDE_CONFIG_PATH: &str = "~/.claude.json";
pub const DEFAULT_COPILOT_CONFIG_PATH: &str = "~/.copilot/mcp-config.json";
pub const DEFAULT_GROK_CONFIG_PATH: &str = "~/.grok/config.toml";
pub const DEFAULT_OPENCODE_CONFIG_PATH: &str = "~/.config/opencode/opencode.json";

/// Supported agentic harnesses managed by `maga`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum HarnessKind {
    Antigravity,
    Claude,
    Copilot,
    Grok,
    OpenCode,
}

impl HarnessKind {
    pub const ALL: [Self; 5] = [
        Self::Antigravity,
        Self::Claude,
        Self::Copilot,
        Self::Grok,
        Self::OpenCode,
    ];

    pub fn key(self) -> &'static str {
        match self {
            Self::Antigravity => "antigravity",
            Self::Claude => "claude",
            Self::Copilot => "copilot",
            Self::Grok => "grok",
            Self::OpenCode => "opencode",
        }
    }

    pub fn short_name(self) -> &'static str {
        match self {
            Self::Antigravity => "Agy",
            Self::Claude => "Claude",
            Self::Copilot => "Copilot",
            Self::Grok => "Grok",
            Self::OpenCode => "OpenCode",
        }
    }

    pub fn display_name(self) -> &'static str {
        match self {
            Self::Antigravity => "Antigravity",
            Self::Claude => "Claude Code",
            Self::Copilot => "Copilot",
            Self::Grok => "Grok",
            Self::OpenCode => "OpenCode",
        }
    }

    pub fn default_config_path(self) -> &'static str {
        match self {
            Self::Antigravity => DEFAULT_AGY_CONFIG_PATH,
            Self::Claude => DEFAULT_CLAUDE_CONFIG_PATH,
            Self::Copilot => DEFAULT_COPILOT_CONFIG_PATH,
            Self::Grok => DEFAULT_GROK_CONFIG_PATH,
            Self::OpenCode => DEFAULT_OPENCODE_CONFIG_PATH,
        }
    }

    /// D5: whether this harness reads MCP config only at startup (conservative default).
    pub fn reads_mcp_at_startup(self) -> bool {
        match self {
            Self::Antigravity | Self::Claude | Self::Copilot | Self::Grok | Self::OpenCode => true,
        }
    }
}

/// Per-harness tool settings inside `[tools.<harness>]` in `~/.config/maga/config.toml`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ToolHarnessConfig {
    #[serde(default = "default_enabled")]
    pub enabled: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub config_path: Option<String>,
    /// Opt-in: write `maga exec <server>` instead of secrets for servers that reference them.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub secrets_via_exec: bool,
}

impl Default for ToolHarnessConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            config_path: None,
            secrets_via_exec: false,
        }
    }
}

fn default_agy_tool_config() -> ToolHarnessConfig {
    ToolHarnessConfig {
        enabled: true,
        config_path: Some(DEFAULT_AGY_CONFIG_PATH.to_string()),
        secrets_via_exec: false,
    }
}

fn default_claude_tool_config() -> ToolHarnessConfig {
    ToolHarnessConfig {
        enabled: true,
        config_path: Some(DEFAULT_CLAUDE_CONFIG_PATH.to_string()),
        secrets_via_exec: false,
    }
}

fn default_copilot_tool_config() -> ToolHarnessConfig {
    ToolHarnessConfig {
        enabled: true,
        config_path: Some(DEFAULT_COPILOT_CONFIG_PATH.to_string()),
        secrets_via_exec: false,
    }
}

fn default_grok_tool_config() -> ToolHarnessConfig {
    ToolHarnessConfig {
        enabled: true,
        config_path: Some(DEFAULT_GROK_CONFIG_PATH.to_string()),
        secrets_via_exec: false,
    }
}

fn default_opencode_tool_config() -> ToolHarnessConfig {
    ToolHarnessConfig {
        enabled: true,
        config_path: Some(DEFAULT_OPENCODE_CONFIG_PATH.to_string()),
        secrets_via_exec: false,
    }
}

/// Tool harness configuration table (`[tools]`) in `~/.config/maga/config.toml`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ToolsConfig {
    #[serde(default = "default_agy_tool_config")]
    pub antigravity: ToolHarnessConfig,
    #[serde(default = "default_claude_tool_config")]
    pub claude: ToolHarnessConfig,
    #[serde(default = "default_copilot_tool_config")]
    pub copilot: ToolHarnessConfig,
    #[serde(default = "default_grok_tool_config")]
    pub grok: ToolHarnessConfig,
    #[serde(default = "default_opencode_tool_config")]
    pub opencode: ToolHarnessConfig,
}

impl Default for ToolsConfig {
    fn default() -> Self {
        Self {
            antigravity: default_agy_tool_config(),
            claude: default_claude_tool_config(),
            copilot: default_copilot_tool_config(),
            grok: default_grok_tool_config(),
            opencode: default_opencode_tool_config(),
        }
    }
}

impl ToolsConfig {
    pub fn get(&self, kind: HarnessKind) -> &ToolHarnessConfig {
        match kind {
            HarnessKind::Antigravity => &self.antigravity,
            HarnessKind::Claude => &self.claude,
            HarnessKind::Copilot => &self.copilot,
            HarnessKind::Grok => &self.grok,
            HarnessKind::OpenCode => &self.opencode,
        }
    }

    pub fn get_mut(&mut self, kind: HarnessKind) -> &mut ToolHarnessConfig {
        match kind {
            HarnessKind::Antigravity => &mut self.antigravity,
            HarnessKind::Claude => &mut self.claude,
            HarnessKind::Copilot => &mut self.copilot,
            HarnessKind::Grok => &mut self.grok,
            HarnessKind::OpenCode => &mut self.opencode,
        }
    }

    pub fn is_enabled(&self, kind: HarnessKind) -> bool {
        self.get(kind).enabled
    }

    pub fn enabled_harnesses(&self) -> Vec<HarnessKind> {
        HarnessKind::ALL
            .into_iter()
            .filter(|k| self.is_enabled(*k))
            .collect()
    }

    pub fn enabled_short_names(&self, sep: &str) -> String {
        let names: Vec<&str> = self
            .enabled_harnesses()
            .into_iter()
            .map(HarnessKind::short_name)
            .collect();
        if names.is_empty() {
            "none".to_string()
        } else {
            names.join(sep)
        }
    }

    pub fn enabled_count_label(&self) -> String {
        match self.enabled_harnesses().len() {
            0 => "no harnesses".to_string(),
            1 => "1 harness".to_string(),
            n => format!("{n} harnesses"),
        }
    }
}

/// Selectable visual color themes for the `maga` TUI (`[ui].theme` in `config.toml`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ThemeName {
    Indigo,
    #[default]
    Blush,
    Elite,
}

impl ThemeName {
    pub const ALL: [Self; 3] = [Self::Indigo, Self::Blush, Self::Elite];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Indigo => "indigo",
            Self::Blush => "blush",
            Self::Elite => "elite",
        }
    }

    pub fn display_name(self) -> &'static str {
        match self {
            Self::Indigo => "indigo (Arcane Night)",
            Self::Blush => "blush (Warm Sunset)",
            Self::Elite => "elite (Celestial Periwinkle)",
        }
    }

    pub fn next(self) -> Self {
        match self {
            Self::Indigo => Self::Blush,
            Self::Blush => Self::Elite,
            Self::Elite => Self::Indigo,
        }
    }

    pub fn prev(self) -> Self {
        match self {
            Self::Indigo => Self::Elite,
            Self::Blush => Self::Indigo,
            Self::Elite => Self::Blush,
        }
    }
}

/// Mascot rendering mode (`[ui].mascot_mode` in `config.toml`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum MascotMode {
    Rich,
    #[default]
    Lite,
}

impl MascotMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Rich => "rich",
            Self::Lite => "lite",
        }
    }

    pub fn display_name(self) -> &'static str {
        match self {
            Self::Rich => "rich (Companion Box)",
            Self::Lite => "lite (ASCII Splash)",
        }
    }

    pub fn toggle(self) -> Self {
        match self {
            Self::Rich => Self::Lite,
            Self::Lite => Self::Rich,
        }
    }
}

/// User interface preferences (`[ui]` table in `~/.config/maga/config.toml`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UiConfig {
    #[serde(default)]
    pub theme: ThemeName,
    #[serde(default)]
    pub mascot_mode: MascotMode,
    #[serde(default)]
    pub background: bool,
    #[serde(default = "default_enabled")]
    pub hero_mascot: bool,
    #[serde(default)]
    pub hide_ui: bool,
    #[serde(default = "default_enabled")]
    pub animations: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub editor: Option<String>,
}

impl Default for UiConfig {
    fn default() -> Self {
        Self {
            theme: ThemeName::Blush,
            mascot_mode: MascotMode::Lite,
            background: false,
            hero_mascot: true,
            hide_ui: false,
            animations: true,
            editor: None,
        }
    }
}

/// Recursively overlays `over` onto `base`: nested tables merge, every other value is replaced.
pub fn merge_toml_tables(base: &mut toml::Table, over: toml::Table) {
    for (key, value) in over {
        match (base.get_mut(&key), value) {
            (Some(toml::Value::Table(b)), toml::Value::Table(o)) => merge_toml_tables(b, o),
            (_, value) => {
                base.insert(key, value);
            }
        }
    }
}

/// Returns the nested table at `path` inside `root`, creating it on the way.
fn local_table<'a>(root: &'a mut toml::Table, path: &[&str]) -> &'a mut toml::Table {
    let mut cur = root;
    for key in path {
        cur = cur
            .entry(key.to_string())
            .or_insert_with(|| toml::Value::Table(toml::Table::new()))
            .as_table_mut()
            .expect("table by construction");
    }
    cur
}

/// Comment header written at the top of `settings.toml`.
const CONFIG_HEADER: &str = "\
# maga General Configuration\n\
# Note: MCP server definitions are managed separately in mcp.toml.\n\
#\n\
# [ui]\n\
#   theme         - Active TUI color theme: \"indigo\" | \"blush\" | \"elite\"\n\
#   mascot_mode   - Companion mode: \"rich\" (moe/chibi companion box) | \"lite\" (ASCII splash)\n\
#   background    - Enable full-TUI Riverflow ASCII background watermark (true/false)\n\
#   hero_mascot   - Enable high-res Hero Mascot Showcase via [m] key and empty state (true/false)\n\
#   hide_ui       - Hide foreground UI panels to display only the background art via [b] key (true/false)\n\
#   animations    - Enable arcane ASCII flow/glitch and tachyonfx micro-animations (true/false)\n\
#\n\
# [refresh]\n\
#   enabled       - Enable periodic background disk reload & reconciliation (true/false)\n\
#   interval_secs - Polling interval in seconds for auto-refresh (0 disables timer)\n\
#\n\
# [tools.antigravity] / [tools.claude] / [tools.copilot] / [tools.grok] / [tools.opencode]\n\
#   enabled       - Sync MCP servers with this harness (true/false)\n\
#   config_path   - Path to the harness MCP config file (supports leading ~/)\n\n";

/// Root structure of `~/.config/maga/config.toml` for general `maga` settings.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct MagaConfig {
    #[serde(default)]
    pub ui: UiConfig,
    #[serde(default)]
    pub refresh: RefreshConfig,
    #[serde(default)]
    pub tools: ToolsConfig,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_profile: Option<String>,
    #[serde(flatten)]
    pub settings: toml::Table,
}

impl MagaConfig {
    pub fn from_toml_str(input: &str) -> Result<Self, String> {
        let mut cfg: Self = toml::from_str(input).map_err(|e| format!("Invalid TOML: {e}"))?;
        for kind in HarnessKind::ALL {
            let entry = cfg.tools.get_mut(kind);
            if entry
                .config_path
                .as_deref()
                .is_none_or(|s| s.trim().is_empty())
            {
                entry.config_path = Some(kind.default_config_path().to_string());
            }
        }
        Ok(cfg)
    }

    pub fn to_toml_string(&self) -> Result<String, String> {
        let body =
            toml::to_string_pretty(self).map_err(|e| format!("Failed to serialize TOML: {e}"))?;
        Ok(format!("{CONFIG_HEADER}{body}"))
    }

    /// Builds the effective config from `settings.toml` (`shared`) overlaid with the optional
    /// machine-specific `settings.local.toml`; local keys win.
    pub fn from_layers(shared: &str, local: Option<&str>) -> Result<Self, String> {
        let Some(local) = local.filter(|l| !l.trim().is_empty()) else {
            return Self::from_toml_str(shared);
        };
        let mut merged: toml::Table =
            toml::from_str(shared).map_err(|e| format!("Invalid TOML: {e}"))?;
        let over: toml::Table =
            toml::from_str(local).map_err(|e| format!("Invalid local TOML: {e}"))?;
        merge_toml_tables(&mut merged, over);
        let merged = toml::to_string(&merged).map_err(|e| format!("Failed to merge TOML: {e}"))?;
        Self::from_toml_str(&merged)
    }

    /// Serializes into `(settings.toml, settings.local.toml)`. Machine-specific values go to
    /// the local file: harness `config_path` overrides (the shared file keeps the portable
    /// default) and the external `editor`. Empty local content means nothing to store.
    pub fn to_split_toml_strings(&self) -> Result<(String, String), String> {
        let mut shared =
            toml::Table::try_from(self).map_err(|e| format!("Failed to serialize TOML: {e}"))?;
        let mut local = toml::Table::new();

        for kind in HarnessKind::ALL {
            let default = kind.default_config_path();
            let custom = self.tools.get(kind).config_path.as_deref().map(str::trim);
            if let Some(custom) = custom.filter(|c| !c.is_empty() && *c != default)
                && let Some(tools) = shared.get_mut("tools").and_then(|t| t.as_table_mut())
                && let Some(entry) = tools.get_mut(kind.key()).and_then(|t| t.as_table_mut())
            {
                entry.insert("config_path".into(), default.into());
                local_table(&mut local, &["tools", kind.key()])
                    .insert("config_path".into(), custom.into());
            }
        }
        if let Some(editor) = shared
            .get_mut("ui")
            .and_then(|t| t.as_table_mut())
            .and_then(|ui| ui.remove("editor"))
        {
            local_table(&mut local, &["ui"]).insert("editor".into(), editor);
        }
        if let Some(editor) = shared.remove("editor") {
            local.insert("editor".into(), editor);
        }

        let render = |table: &toml::Table| {
            toml::to_string_pretty(table).map_err(|e| format!("Failed to serialize TOML: {e}"))
        };
        let header = CONFIG_HEADER.replacen(
            "# maga General Configuration",
            "# maga settings (portable, safe to version; machine-specific values: settings.local.toml)",
            1,
        );
        let local_body = if local.is_empty() {
            String::new()
        } else {
            format!(
                "# maga machine-specific overrides (git-ignored).\n\
                 # Layered over settings.toml: paths and values that only make sense on this machine.\n\n{}",
                render(&local)?
            )
        };
        Ok((format!("{header}{}", render(&shared)?), local_body))
    }

    /// Returns `true` if the raw TOML string already contains all standard `maga` configuration
    /// tables and keys (`[ui]`, `[refresh]`, and all `[tools.<harness>]` tables, including `config_path`).
    pub fn has_all_default_keys(raw: &str) -> bool {
        let Ok(table) = toml::from_str::<toml::Table>(raw) else {
            return false;
        };
        let Some(ui) = table.get("ui").and_then(|v| v.as_table()) else {
            return false;
        };
        if !ui.contains_key("theme")
            || !ui.contains_key("mascot_mode")
            || !ui.contains_key("background")
            || !ui.contains_key("hero_mascot")
            || !ui.contains_key("hide_ui")
            || !ui.contains_key("animations")
        {
            return false;
        }
        let Some(refresh) = table.get("refresh").and_then(|v| v.as_table()) else {
            return false;
        };
        if !refresh.contains_key("enabled") || !refresh.contains_key("interval_secs") {
            return false;
        }
        let Some(tools) = table.get("tools").and_then(|v| v.as_table()) else {
            return false;
        };
        for kind in HarnessKind::ALL {
            let Some(h_table) = tools.get(kind.key()).and_then(|v| v.as_table()) else {
                return false;
            };
            if !h_table.contains_key("enabled") {
                return false;
            }
            let Some(path_str) = h_table.get("config_path").and_then(|v| v.as_str()) else {
                return false;
            };
            if path_str.trim().is_empty() {
                return false;
            }
        }
        true
    }

    /// Returns the configured external editor from top-level `editor` or `[ui].editor` if non-empty.
    pub fn configured_editor(&self) -> Option<&str> {
        self.settings
            .get("editor")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .or_else(|| {
                self.ui
                    .editor
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
            })
    }

    /// Extracts and removes a legacy `[mcps]` table from `config.toml`, validating all entries.
    pub fn take_legacy_mcps(&mut self) -> Result<Option<McpRegistry>, String> {
        let Some(mcps_val) = self.settings.remove("mcps") else {
            return Ok(None);
        };
        let mut table = toml::Table::new();
        table.insert("mcps".to_string(), mcps_val);
        let mut registry: McpRegistry = toml::Value::Table(table)
            .try_into()
            .map_err(|e| format!("Invalid legacy [mcps] table in config.toml: {e}"))?;
        registry.normalize_names();
        registry.normalize_descriptions();
        registry.validate()?;
        Ok(Some(registry))
    }
}

/// Normalizes an MCP server identifier by trimming and collapsing any sequences of characters
/// outside `[a-zA-Z0-9_-]` (such as spaces or periods) into a single hyphen (`'-'`).
pub fn normalize_mcp_server_name(raw: &str) -> String {
    raw.split(|c: char| !c.is_ascii_alphanumeric() && c != '_' && c != '-')
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join("-")
}

/// Validates that an MCP server identifier is non-empty and contains only ASCII alphanumeric
/// characters, hyphens (`'-'`), or underscores (`'_'`).
pub fn validate_mcp_server_name(name: &str) -> Result<(), String> {
    if name.trim().is_empty() {
        return Err("MCP server name cannot be empty.".to_string());
    }
    if name.chars().any(char::is_whitespace) {
        return Err("MCP server name cannot contain spaces or whitespace.".to_string());
    }
    if !name
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    {
        return Err(
            "MCP server name can only contain letters, digits, hyphens ('-'), and underscores ('_')."
                .to_string(),
        );
    }
    Ok(())
}

/// Root structure of `~/.config/maga/mcp.toml` holding canonical MCP server definitions.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct McpRegistry {
    #[serde(default)]
    pub mcps: BTreeMap<String, McpServerConfig>,
}

impl McpRegistry {
    /// Normalizes any invalid-character server keys in `self.mcps` in-place and returns `true`
    /// if any key was modified. If both an unnormalized key and its normalized equivalent exist in the same
    /// map, the already-normalized key takes precedence.
    pub fn normalize_names(&mut self) -> bool {
        let had_spaced = self
            .mcps
            .keys()
            .any(|k| k.trim().is_empty() || normalize_mcp_server_name(k) != *k);
        if !had_spaced {
            return false;
        }
        let old = std::mem::take(&mut self.mcps);
        // First insert already-valid keys so they take precedence over legacy spaced duplicates
        let mut spaced = Vec::new();
        for (name, cfg) in old {
            let norm = normalize_mcp_server_name(&name);
            if norm == name {
                self.mcps.insert(name, cfg);
            } else {
                spaced.push((norm, cfg));
            }
        }
        for (norm, cfg) in spaced {
            if !norm.is_empty() {
                self.mcps.entry(norm).or_insert(cfg);
            }
        }
        true
    }

    pub fn normalize_descriptions(&mut self) {
        for server in self.mcps.values_mut() {
            server.normalize_description();
        }
    }

    pub fn validate(&self) -> Result<(), String> {
        for (name, server) in &self.mcps {
            validate_mcp_server_name(name)?;
            server
                .validate()
                .map_err(|e| format!("Server '{name}': {e}"))?;
        }
        Ok(())
    }

    pub fn unwrap_windows_shims(&mut self) {
        for server in self.mcps.values_mut() {
            server.unwrap_windows_shim();
        }
    }

    pub fn from_toml_str(input: &str) -> Result<Self, String> {
        let mut cfg: Self = toml::from_str(input).map_err(|e| format!("Invalid TOML: {e}"))?;
        cfg.normalize_names();
        cfg.normalize_descriptions();
        cfg.unwrap_windows_shims();
        cfg.validate()?;
        Ok(cfg)
    }

    pub fn to_toml_string(&self) -> Result<String, String> {
        toml::to_string_pretty(self).map_err(|e| format!("Failed to serialize TOML: {e}"))
    }
}

/// Single-entry wrapper used when editing a single MCP server in `$EDITOR`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SingleServerSnippet {
    pub name: String,
    #[serde(flatten)]
    pub config: McpServerConfig,
}

impl SingleServerSnippet {
    pub fn to_editor_toml(&self) -> Result<String, String> {
        let body = toml::to_string_pretty(self)
            .map_err(|e| format!("Failed to format snippet as TOML: {e}"))?;
        Ok(format!(
            "# maga MCP Server Definition\n\
             # Save and quit to apply changes. Leave file empty or invalid to abort.\n\
             # Note: `name` must not contain spaces.\n\
             # Optional: description = \"Notes or comments about this MCP server\"\n\
             # transport = \"stdio\" (requires `command`) or \"http\" (requires `url`)\n\n\
             {body}"
        ))
    }

    pub fn from_editor_toml(input: &str) -> Result<Self, String> {
        let mut snippet: Self =
            toml::from_str(input).map_err(|e| format!("TOML syntax error: {e}"))?;
        validate_mcp_server_name(&snippet.name)?;
        snippet.config.normalize_description();
        snippet.config.unwrap_windows_shim();
        snippet.config.validate()?;
        Ok(snippet)
    }
}

/// Reusable named set of MCP servers and skills, usable globally (`active_profile`) and from a
/// project (`.maga/project.toml`: `profile = "name"`).
///
/// `mcps` is the modern spelling of `include` (names or glob patterns from the registry); both
/// are honored so existing `profiles.toml` files keep working unchanged. `skills` entries are
/// `owner/repo[@skill][#ref]` specs and only matter for projects.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct ProfileDefinition {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub include: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub exclude: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub mcps: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub skills: Vec<String>,
}

impl ProfileDefinition {
    fn patterns(&self) -> impl Iterator<Item = &String> {
        self.include.iter().chain(&self.mcps)
    }

    pub fn matches_server(&self, server_name: &str) -> bool {
        let excluded = self.exclude.iter().any(|p| pattern_matches(p, server_name));
        if excluded {
            return false;
        }
        if self.patterns().next().is_none() || self.patterns().any(|p| p == "*") {
            return true;
        }
        self.patterns().any(|p| pattern_matches(p, server_name))
    }

    /// Whether the profile names servers explicitly. A project only takes servers from profiles
    /// that do (an empty `include` means "everything" globally, never "everything" per project).
    pub fn selects_servers(&self) -> bool {
        self.patterns().next().is_some()
    }
}

pub fn pattern_matches(pattern: &str, name: &str) -> bool {
    if pattern == "*" || pattern == name {
        return true;
    }
    if let Some(prefix) = pattern.strip_suffix('*') {
        return name.starts_with(prefix);
    }
    if let Some(suffix) = pattern.strip_prefix('*') {
        return name.ends_with(suffix);
    }
    false
}

/// Ledger of named profiles stored in `~/.config/maga/profiles.toml`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct ProfilesConfig {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active: Option<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub profiles: BTreeMap<String, ProfileDefinition>,
}

impl ProfilesConfig {
    pub fn from_toml_str(input: &str) -> Result<Self, String> {
        if input.trim().is_empty() {
            return Ok(Self::default());
        }
        toml::from_str(input).map_err(|e| format!("Invalid profiles TOML: {e}"))
    }

    pub fn to_toml_string(&self) -> Result<String, String> {
        let body = toml::to_string_pretty(self)
            .map_err(|e| format!("Failed to serialize profiles TOML: {e}"))?;
        let header = "\
# maga Named Profiles Configuration
# Defines profiles (e.g. work, personal) with server include/exclude rules.
#

";
        Ok(format!("{header}{body}"))
    }

    /// Evaluates if `server_name` is active under `profile_name`.
    /// Returns `true` if profile is None, unknown, or if definition matches.
    pub fn is_server_active(&self, profile_name: Option<&str>, server_name: &str) -> bool {
        let Some(p_name) = profile_name else {
            return true;
        };
        if let Some(def) = self.profiles.get(p_name) {
            def.matches_server(server_name)
        } else {
            true
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unresolved_env_vars_reports_missing_and_ignores_fallbacks() {
        let mut env = BTreeMap::new();
        env.insert("PRESENT".to_string(), "1".to_string());

        let mut stdio = McpServerConfig::new_stdio(
            "${MISSING_CMD}",
            vec!["--dsn".to_string(), "${PRESENT}-${MISSING_DSN}".to_string()],
        );
        stdio
            .env
            .insert("TOKEN".to_string(), "${MISSING_TOKEN}".to_string());
        let http = McpServerConfig::new_http("https://${MISSING_HOST}/mcp");

        let mut combined = McpServerConfig::new_http("https://${PRESENT}/mcp");
        combined.command = Some("${MISSING_CMD}".to_string());
        combined.args = vec![
            "${MISSING_DSN}".to_string(),
            "${FALLBACK:-default}".to_string(),
        ];

        assert_eq!(
            stdio.unresolved_env_vars(&env),
            ["MISSING_CMD", "MISSING_DSN", "MISSING_TOKEN"]
        );
        assert_eq!(http.unresolved_env_vars(&env), ["MISSING_HOST"]);
        // ${VAR:-fallback} resolves via the fallback and is never reported.
        assert_eq!(
            combined.unresolved_env_vars(&env),
            ["MISSING_CMD", "MISSING_DSN"]
        );
        // Everything present -> empty.
        let mut full_env = env.clone();
        for v in [
            "MISSING_CMD",
            "MISSING_DSN",
            "MISSING_TOKEN",
            "MISSING_HOST",
        ] {
            full_env.insert(v.to_string(), "1".to_string());
        }
        assert!(stdio.unresolved_env_vars(&full_env).is_empty());
        assert!(http.unresolved_env_vars(&full_env).is_empty());
    }

    #[test]
    fn round_trip_mcp_registry_toml() {
        let mut cfg = McpRegistry::default();

        let mut http = McpServerConfig::new_http("https://mcp.context7.com/mcp");
        http.headers
            .insert("CONTEXT7_API_KEY".to_string(), "secret".to_string());
        cfg.mcps.insert("context7".to_string(), http);

        let mut stdio =
            McpServerConfig::new_stdio("/usr/local/bin/sqlite-mcp", vec!["mcp".to_string()]);
        stdio.enabled = false;
        stdio.env.insert("APP_ENV".to_string(), "local".to_string());
        cfg.mcps.insert("sqlite-mcp".to_string(), stdio);

        let serialized = cfg.to_toml_string().expect("serialize toml");
        let parsed = McpRegistry::from_toml_str(&serialized).expect("parse toml");
        assert_eq!(cfg, parsed);
    }

    #[test]
    fn round_trip_maga_config_and_extract_legacy_mcps() {
        let raw = r#"
theme = "minimal"

[mcps.context7]
enabled = true
transport = "http"
url = "https://mcp.context7.com/mcp"
"#;
        let mut cfg =
            MagaConfig::from_toml_str(raw).expect("parse general config with legacy mcps");
        let migrated = cfg
            .take_legacy_mcps()
            .expect("extract legacy mcps")
            .expect("legacy mcps present");
        assert!(migrated.mcps.contains_key("context7"));
        assert!(!cfg.settings.contains_key("mcps"));
        assert_eq!(
            cfg.settings.get("theme").and_then(|v| v.as_str()),
            Some("minimal")
        );

        let serialized = cfg.to_toml_string().expect("serialize general config");
        assert!(!serialized.contains("[mcps"));
        assert!(serialized.contains("[refresh]"));
        assert!(serialized.contains("[tools.antigravity]"));
        assert!(serialized.contains("[tools.claude]"));
        assert!(serialized.contains("[tools.copilot]"));
        assert!(serialized.contains("[tools.grok]"));
        assert!(serialized.contains("[tools.opencode]"));
        let reparsed = MagaConfig::from_toml_str(&serialized).expect("reparse general config");
        assert_eq!(cfg, reparsed);
    }

    #[test]
    fn parses_refresh_and_tools_config_with_defaults_and_overrides() {
        let default_cfg = MagaConfig::from_toml_str("").expect("parse empty config");
        assert_eq!(default_cfg.ui.theme, ThemeName::Blush);
        assert_eq!(default_cfg.ui.mascot_mode, MascotMode::Lite);
        assert!(!default_cfg.ui.background);
        assert!(default_cfg.ui.hero_mascot);
        assert!(!default_cfg.ui.hide_ui);
        assert!(default_cfg.ui.animations);
        assert!(default_cfg.refresh.enabled);
        assert_eq!(default_cfg.refresh.interval_secs, 5);
        for kind in HarnessKind::ALL {
            assert!(default_cfg.tools.is_enabled(kind));
            assert_eq!(
                default_cfg.tools.get(kind).config_path.as_deref(),
                Some(kind.default_config_path())
            );
        }

        let custom_raw = r#"
[ui]
theme = "indigo"
mascot_mode = "rich"
background = true
hero_mascot = false
animations = false

[refresh]
enabled = false
interval_secs = 15

[tools.antigravity]
enabled = true
config_path = "~/.gemini/custom_mcp.json"

[tools.claude]
enabled = false

[tools.grok]
enabled = false
config_path = "~/.grok/custom.toml"
"#;
        let custom_cfg = MagaConfig::from_toml_str(custom_raw).expect("parse custom config");
        assert_eq!(custom_cfg.ui.theme, ThemeName::Indigo);
        assert_eq!(custom_cfg.ui.mascot_mode, MascotMode::Rich);
        assert!(custom_cfg.ui.background);
        assert!(!custom_cfg.ui.hero_mascot);
        assert!(!custom_cfg.ui.animations);
        assert!(!custom_cfg.refresh.enabled);
        assert_eq!(custom_cfg.refresh.interval_secs, 15);
        assert!(custom_cfg.tools.antigravity.enabled);
        assert_eq!(
            custom_cfg.tools.antigravity.config_path.as_deref(),
            Some("~/.gemini/custom_mcp.json")
        );
        assert!(!custom_cfg.tools.claude.enabled);
        assert_eq!(
            custom_cfg.tools.claude.config_path.as_deref(),
            Some(DEFAULT_CLAUDE_CONFIG_PATH)
        );
        assert!(custom_cfg.tools.copilot.enabled);
        assert_eq!(
            custom_cfg.tools.copilot.config_path.as_deref(),
            Some(DEFAULT_COPILOT_CONFIG_PATH)
        );
        assert!(!custom_cfg.tools.grok.enabled);
        assert_eq!(
            custom_cfg.tools.grok.config_path.as_deref(),
            Some("~/.grok/custom.toml")
        );
        assert!(custom_cfg.tools.opencode.enabled);
        assert_eq!(
            custom_cfg.tools.opencode.config_path.as_deref(),
            Some(DEFAULT_OPENCODE_CONFIG_PATH)
        );
        assert_eq!(
            custom_cfg.tools.enabled_short_names(" + "),
            "Agy + Copilot + OpenCode"
        );
        assert_eq!(custom_cfg.tools.enabled_count_label(), "3 harnesses");
        assert_eq!(ToolsConfig::default().enabled_count_label(), "5 harnesses");
        let mut single_tools = ToolsConfig::default();
        for kind in [
            HarnessKind::Claude,
            HarnessKind::Copilot,
            HarnessKind::Grok,
            HarnessKind::OpenCode,
        ] {
            single_tools.get_mut(kind).enabled = false;
        }
        assert_eq!(single_tools.enabled_count_label(), "1 harness");
        single_tools.antigravity.enabled = false;
        assert_eq!(single_tools.enabled_count_label(), "no harnesses");
        assert!(!MagaConfig::has_all_default_keys(""));
        assert!(!MagaConfig::has_all_default_keys(custom_raw));

        let populated_toml = custom_cfg
            .to_toml_string()
            .expect("serialize populated config");
        assert!(populated_toml.contains("# maga General Configuration"));
        assert!(populated_toml.contains("[ui]"));
        assert!(populated_toml.contains("theme = \"indigo\""));
        assert!(populated_toml.contains("mascot_mode = \"rich\""));
        assert!(populated_toml.contains("background = true"));
        assert!(populated_toml.contains("hero_mascot = false"));
        assert!(populated_toml.contains("animations = false"));
        assert!(populated_toml.contains("config_path = \"~/.claude.json\""));
        assert!(populated_toml.contains("config_path = \"~/.copilot/mcp-config.json\""));
        assert!(populated_toml.contains("config_path = \"~/.config/opencode/opencode.json\""));
        assert!(MagaConfig::has_all_default_keys(&populated_toml));

        let reparsed = MagaConfig::from_toml_str(&populated_toml).expect("reparse populated");
        assert_eq!(reparsed.ui.theme, ThemeName::Indigo);
        assert_eq!(reparsed.ui.mascot_mode, MascotMode::Rich);
        assert!(reparsed.ui.background);
        assert!(!reparsed.ui.hero_mascot);
        assert!(!reparsed.ui.animations);
    }

    #[test]
    fn validates_required_transport_fields() {
        let invalid_stdio = McpServerConfig::new_stdio("   ", vec![]);
        assert!(invalid_stdio.validate().is_err());

        let invalid_http = McpServerConfig::new_http("");
        assert!(invalid_http.validate().is_err());
    }

    #[test]
    fn round_trip_single_server_editor_snippet() {
        let snippet = SingleServerSnippet {
            name: "filesystem".to_string(),
            config: McpServerConfig::new_stdio(
                "npx",
                vec!["-y".to_string(), "filesystem".to_string()],
            ),
        };
        let text = snippet.to_editor_toml().expect("render editor toml");
        let parsed = SingleServerSnippet::from_editor_toml(&text).expect("parse editor toml");
        assert_eq!(snippet, parsed);
    }

    #[test]
    fn normalizes_and_validates_mcp_server_names_without_spaces() {
        assert_eq!(normalize_mcp_server_name("Astro Docs"), "Astro-Docs");
        assert_eq!(
            normalize_mcp_server_name("  my   custom\tmcp  "),
            "my-custom-mcp"
        );
        assert_eq!(
            normalize_mcp_server_name("Home-AppTBTBConnect2.0"),
            "Home-AppTBTBConnect2-0"
        );
        assert_eq!(
            normalize_mcp_server_name("Home-AppTBTBConnect2.0_Customer"),
            "Home-AppTBTBConnect2-0_Customer"
        );
        assert!(validate_mcp_server_name("astro-docs").is_ok());
        assert!(validate_mcp_server_name("Astro-Docs_v2").is_ok());
        assert!(validate_mcp_server_name("").is_err());
        assert!(validate_mcp_server_name("   ").is_err());
        assert!(validate_mcp_server_name("Astro Docs").is_err());
        assert!(validate_mcp_server_name("astro\tdocs").is_err());
        assert!(validate_mcp_server_name("Home-AppTBTBConnect2.0").is_err());

        // SingleServerSnippet rejects spaced names from $EDITOR
        let bad_editor = r#"
name = "Astro Docs"
enabled = true
transport = "http"
url = "https://mcp.docs.astro.build/mcp"
"#;
        let err = SingleServerSnippet::from_editor_toml(bad_editor).unwrap_err();
        assert!(err.contains("cannot contain spaces"));

        // McpRegistry::from_toml_str auto-normalizes spaced and dotted table keys on load
        let raw_registry = r#"
[mcps."Astro Docs"]
enabled = true
transport = "http"
url = "https://mcp.docs.astro.build/mcp"

[mcps."Home-AppTBTBConnect2.0"]
enabled = true
transport = "http"
url = "https://mcp.example.com/mcp"
"#;
        let reg = McpRegistry::from_toml_str(raw_registry).expect("auto-normalize mcp.toml keys");
        assert!(reg.mcps.contains_key("Astro-Docs"));
        assert!(!reg.mcps.contains_key("Astro Docs"));
        assert!(reg.mcps.contains_key("Home-AppTBTBConnect2-0"));
        assert!(!reg.mcps.contains_key("Home-AppTBTBConnect2.0"));

        // Direct McpRegistry::validate rejects unnormalized spaced keys in memory
        let mut unnormalized = McpRegistry::default();
        unnormalized.mcps.insert(
            "Astro Docs".to_string(),
            McpServerConfig::new_http("https://mcp.docs.astro.build/mcp"),
        );
        assert!(unnormalized.validate().is_err());
    }

    #[test]
    fn normalizes_and_round_trips_optional_description_and_same_harness_state() {
        let mut s1 = McpServerConfig::new_http("https://mcp.context7.com/mcp");
        s1.description = Some("  Upstash Context7 docs server  ".to_string());
        s1.normalize_description();
        assert_eq!(
            s1.description.as_deref(),
            Some("Upstash Context7 docs server")
        );

        let s2 = McpServerConfig::new_http("https://mcp.context7.com/mcp");
        assert!(s1.same_definition(&s2));
        assert!(s1.same_harness_state(&s2));
        assert_ne!(s1, s2);

        let mut reg = McpRegistry::default();
        reg.mcps.insert("context7".to_string(), s1.clone());
        let mut blank_desc = McpServerConfig::new_stdio("npx", vec!["-y".to_string()]);
        blank_desc.description = Some("   ".to_string());
        reg.mcps.insert("blank-mcp".to_string(), blank_desc);

        let toml_text = reg.to_toml_string().expect("serialize mcp.toml");
        let parsed = McpRegistry::from_toml_str(&toml_text).expect("parse mcp.toml");
        assert_eq!(
            parsed.mcps["context7"].description.as_deref(),
            Some("Upstash Context7 docs server")
        );
        assert_eq!(parsed.mcps["blank-mcp"].description, None);

        let reserialized = parsed
            .to_toml_string()
            .expect("reserialize normalized mcp.toml");
        assert!(reserialized.contains("description = \"Upstash Context7 docs server\""));
        // blank-mcp should not emit a description key
        let blank_section = reserialized
            .split("[mcps.blank-mcp]")
            .nth(1)
            .unwrap()
            .split("[mcps.")
            .next()
            .unwrap();
        assert!(!blank_section.contains("description"));

        let snippet = SingleServerSnippet {
            name: "context7".to_string(),
            config: s1,
        };
        let editor_toml = snippet.to_editor_toml().expect("editor toml");
        assert!(editor_toml.contains("# Optional: description ="));
        assert!(editor_toml.contains("description = \"Upstash Context7 docs server\""));
        let parsed_snippet =
            SingleServerSnippet::from_editor_toml(&editor_toml).expect("parse editor toml");
        assert_eq!(parsed_snippet, snippet);
    }

    #[test]
    fn reads_configured_editor_from_top_level_or_ui_table() {
        let empty = MagaConfig::default();
        assert_eq!(empty.configured_editor(), None);

        let top_level = MagaConfig::from_toml_str("editor = \"nvim\"\n").expect("top-level editor");
        assert_eq!(top_level.configured_editor(), Some("nvim"));

        let ui_level =
            MagaConfig::from_toml_str("[ui]\neditor = \"code --wait\"\n").expect("ui editor");
        assert_eq!(ui_level.configured_editor(), Some("code --wait"));
    }

    #[test]
    fn parses_dotenv_str_with_quotes_comments_and_exports() {
        let sample = r#"
        # System settings
        export DB_HOST=192.168.0.199
        DB_PORT=1433 # default sqlserver port
        DB_NAME="AppComplementare"
        DB_USER='sa'
        EMPTY_VAR=
        # Inline comment after quoted
        SECRET_PASS="P@ssw0rd!#123" # comment
        "#;

        let parsed = parse_dotenv_str(sample);
        assert_eq!(
            parsed.get("DB_HOST").map(String::as_str),
            Some("192.168.0.199")
        );
        assert_eq!(parsed.get("DB_PORT").map(String::as_str), Some("1433"));
        assert_eq!(
            parsed.get("DB_NAME").map(String::as_str),
            Some("AppComplementare")
        );
        assert_eq!(parsed.get("DB_USER").map(String::as_str), Some("sa"));
        assert_eq!(parsed.get("EMPTY_VAR").map(String::as_str), Some(""));
        assert_eq!(
            parsed.get("SECRET_PASS").map(String::as_str),
            Some("P@ssw0rd!#123")
        );
    }

    #[test]
    fn loads_env_context_with_file_and_process_fallback() {
        let temp = tempfile::tempdir().expect("tempdir");
        let env_file1 = temp.path().join("first.env");
        let env_file2 = temp.path().join("second.env");

        std::fs::write(&env_file1, "A=from_first\nB=from_first\n").unwrap();
        std::fs::write(&env_file2, "B=from_second\nC=from_second\n").unwrap();

        let loaded = load_env_context(&[env_file1, env_file2]);
        assert_eq!(loaded.get("A").map(String::as_str), Some("from_first"));
        assert_eq!(loaded.get("B").map(String::as_str), Some("from_second"));
        assert_eq!(loaded.get("C").map(String::as_str), Some("from_second"));
    }

    #[test]
    fn interpolates_placeholders_with_defaults_and_preserves_missing_and_malformed() {
        let mut env = BTreeMap::new();
        env.insert("USER".to_string(), "akrista".to_string());
        env.insert("PORT".to_string(), "8080".to_string());

        assert_eq!(interpolate_string("Hello ${USER}", &env), "Hello akrista");
        assert_eq!(
            interpolate_string("User $USER on port $PORT", &env),
            "User akrista on port 8080"
        );
        assert_eq!(
            interpolate_string("Fallback ${HOST:-localhost}", &env),
            "Fallback localhost"
        );
        assert_eq!(
            interpolate_string("Existing with fallback ${PORT:-3000}", &env),
            "Existing with fallback 8080"
        );

        // Missing & malformed
        assert_eq!(
            interpolate_string("Missing ${MISSING_VAR}", &env),
            "Missing ${MISSING_VAR}"
        );
        assert_eq!(
            interpolate_string("Price is $100 and unclosed ${UNCLOSED", &env),
            "Price is $100 and unclosed ${UNCLOSED"
        );
        assert_eq!(interpolate_string("Malformed ${}", &env), "Malformed ${}");

        // Full McpServerConfig interpolation
        let mut server = McpServerConfig::new_stdio(
            "dbhub",
            vec![
                "--dsn".to_string(),
                "sqlserver://${USER}:${PASS:-mypass}@localhost:${PORT}/db".to_string(),
            ],
        );
        server
            .env
            .insert("APP_USER".to_string(), "${USER}".to_string());

        let interpolated = server.interpolate(&env);
        assert_eq!(
            interpolated.args[1],
            "sqlserver://akrista:mypass@localhost:8080/db"
        );
        assert_eq!(interpolated.env["APP_USER"], "akrista");
    }

    #[test]
    fn unwraps_windows_command_shims_on_ingestion() {
        let raw_toml = r#"
[mcps.dbhub-mcp]
transport = "stdio"
command = "cmd"
args = ["/c", "dbhub", "--transport", "stdio", "--dsn", "test"]
"#;
        let reg = McpRegistry::from_toml_str(raw_toml).expect("parse spaced registry");
        let server = &reg.mcps["dbhub-mcp"];
        assert_eq!(server.command.as_deref(), Some("dbhub"));
        assert_eq!(server.args, vec!["--transport", "stdio", "--dsn", "test"]);

        let (cmd, args) = normalize_command_and_args(
            Some("cmd.exe"),
            &["/C".to_string(), "npx".to_string(), "-y".to_string()],
        );
        assert_eq!(cmd.as_deref(), Some("npx"));
        assert_eq!(args, vec!["-y"]);
    }

    #[test]
    fn wraps_command_for_windows_and_leaves_unix_bare() {
        let (cmd_win, args_win) = wrap_command_for_platform(
            Some("dbhub"),
            &["--transport".to_string(), "stdio".to_string()],
            true,
        );
        assert_eq!(cmd_win.as_deref(), Some("cmd"));
        assert_eq!(args_win, vec!["/c", "dbhub", "--transport", "stdio"]);

        let (cmd_unix, args_unix) = wrap_command_for_platform(
            Some("dbhub"),
            &["--transport".to_string(), "stdio".to_string()],
            false,
        );
        assert_eq!(cmd_unix.as_deref(), Some("dbhub"));
        assert_eq!(args_unix, vec!["--transport", "stdio"]);

        // Exe already or shell command not wrapped
        let (cmd_exe, args_exe) =
            wrap_command_for_platform(Some("C:\\bin\\tool.exe"), &["--flag".to_string()], true);
        assert_eq!(cmd_exe.as_deref(), Some("C:\\bin\\tool.exe"));
        assert_eq!(args_exe, vec!["--flag"]);
    }

    #[test]
    fn matches_canonical_or_interpolated_handles_secrets_and_shims() {
        let canonical = McpServerConfig::new_stdio(
            "dbhub",
            vec![
                "--dsn".to_string(),
                "sqlserver://sa:${DB_PASS}@127.0.0.1/app".to_string(),
            ],
        );

        let mut env = BTreeMap::new();
        env.insert("DB_PASS".to_string(), "secret123".to_string());

        // Harness on Windows with cmd /c and expanded secret
        let harness_win = McpServerConfig::new_stdio(
            "cmd",
            vec![
                "/c".to_string(),
                "dbhub".to_string(),
                "--dsn".to_string(),
                "sqlserver://sa:secret123@127.0.0.1/app".to_string(),
            ],
        );

        assert!(harness_win.matches_canonical_or_interpolated(&canonical, &env));

        // Real drift in secret or flag
        let drifted = McpServerConfig::new_stdio(
            "cmd",
            vec![
                "/c".to_string(),
                "dbhub".to_string(),
                "--dsn".to_string(),
                "sqlserver://sa:wrong_secret@127.0.0.1/app".to_string(),
            ],
        );
        assert!(!drifted.matches_canonical_or_interpolated(&canonical, &env));
    }

    #[test]
    fn mcp_server_config_harnesses_and_project_policy_backwards_compatible() {
        let legacy_toml = r#"
[mcps.test-server]
enabled = true
transport = "http"
url = "https://example.com/mcp"
"#;
        let registry = McpRegistry::from_toml_str(legacy_toml).expect("parse legacy toml");
        let server = registry.mcps.get("test-server").expect("server present");
        assert_eq!(server.project_policy, ProjectPolicy::Mirror);
        assert!(server.harnesses.is_empty());
        assert!(server.enabled_for_harness(HarnessKind::Claude));
        assert!(server.enabled_for_harness(HarnessKind::Copilot));

        let with_overrides_toml = r#"
[mcps.test-server]
enabled = true
transport = "http"
url = "https://example.com/mcp"
project_policy = "preserve"

[mcps.test-server.harnesses]
claude = true
copilot = false
"#;
        let reg2 = McpRegistry::from_toml_str(with_overrides_toml).expect("parse overrides");
        let s2 = reg2.mcps.get("test-server").expect("server present");
        assert_eq!(s2.project_policy, ProjectPolicy::Preserve);
        assert_eq!(s2.harnesses.get(&HarnessKind::Claude), Some(&true));
        assert_eq!(s2.harnesses.get(&HarnessKind::Copilot), Some(&false));
        assert!(s2.enabled_for_harness(HarnessKind::Claude));
        assert!(!s2.enabled_for_harness(HarnessKind::Copilot));
        assert!(s2.enabled_for_harness(HarnessKind::Antigravity)); // falls back to enabled = true
    }

    #[test]
    fn profiles_config_matching_and_parsing() {
        let toml_str = r#"
active = "work"

[profiles.work]
description = "Work environment"
include = ["*"]
exclude = ["personal-*", "spotify"]

[profiles.personal]
description = "Personal hacking"
include = ["personal-*", "context7"]
"#;
        let cfg = ProfilesConfig::from_toml_str(toml_str).expect("parse profiles toml");
        assert_eq!(cfg.active.as_deref(), Some("work"));
        assert!(cfg.is_server_active(Some("work"), "context7"));
        assert!(cfg.is_server_active(Some("work"), "jira-mcp"));
        assert!(!cfg.is_server_active(Some("work"), "personal-notes"));
        assert!(!cfg.is_server_active(Some("work"), "spotify"));

        assert!(cfg.is_server_active(Some("personal"), "personal-notes"));
        assert!(cfg.is_server_active(Some("personal"), "context7"));
        assert!(!cfg.is_server_active(Some("personal"), "jira-mcp"));

        let serialized = cfg.to_toml_string().expect("serialize profiles toml");
        let reparsed = ProfilesConfig::from_toml_str(&serialized).expect("reparse profiles toml");
        assert_eq!(cfg, reparsed);
    }

    #[test]
    fn maga_config_roundtrip_with_active_profile() {
        let raw = r#"
active_profile = "work"

[ui]
theme = "elite"
"#;
        let cfg = MagaConfig::from_toml_str(raw).expect("parse config with active_profile");
        assert_eq!(cfg.active_profile.as_deref(), Some("work"));

        let serialized = cfg.to_toml_string().expect("serialize config");
        assert!(serialized.contains("active_profile = \"work\""));
        let reparsed = MagaConfig::from_toml_str(&serialized).expect("reparse config");
        assert_eq!(cfg.active_profile, reparsed.active_profile);
    }

    #[test]
    fn externalize_secrets_replaces_env_headers_and_url_query() {
        let mut http =
            McpServerConfig::new_http("https://api.example.com/mcp?apiKey=k-123&mode=fast");
        http.headers
            .insert("Authorization".to_string(), "Bearer tok-abc".to_string());
        http.headers
            .insert("Accept".to_string(), "application/json".to_string());
        http.env
            .insert("GITHUB_TOKEN".to_string(), "ghp_x".to_string());
        http.env
            .insert("LOG_LEVEL".to_string(), "debug".to_string());

        let found = http.externalize_secrets("my-srv", &BTreeMap::new());

        assert_eq!(http.env["GITHUB_TOKEN"], "${GITHUB_TOKEN}");
        assert_eq!(http.env["LOG_LEVEL"], "debug");
        assert_eq!(
            http.headers["Authorization"],
            "Bearer ${MY_SRV_AUTHORIZATION}"
        );
        assert_eq!(http.headers["Accept"], "application/json");
        assert_eq!(
            http.url.as_deref(),
            Some("https://api.example.com/mcp?apiKey=${MY_SRV_APIKEY}&mode=fast")
        );
        assert_eq!(found["GITHUB_TOKEN"], "ghp_x");
        assert_eq!(found["MY_SRV_AUTHORIZATION"], "tok-abc");
        assert_eq!(found["MY_SRV_APIKEY"], "k-123");
        assert!(!http.has_literal_secrets());
    }

    #[test]
    fn externalize_secrets_reuses_equal_values_and_prefixes_clashes() {
        let mut known = BTreeMap::new();
        known.insert("API_KEY".to_string(), "same".to_string());

        let mut reuse = McpServerConfig::new_stdio("x", vec![]);
        reuse.env.insert("API_KEY".to_string(), "same".to_string());
        reuse.externalize_secrets("a", &known);
        assert_eq!(reuse.env["API_KEY"], "${API_KEY}");

        let mut clash = McpServerConfig::new_stdio("x", vec![]);
        clash.env.insert("API_KEY".to_string(), "other".to_string());
        let found = clash.externalize_secrets("b", &known);
        assert_eq!(clash.env["API_KEY"], "${B_API_KEY}");
        assert_eq!(found["B_API_KEY"], "other");
    }

    #[test]
    fn externalize_secrets_skips_references_empty_and_unstorable_values() {
        let mut cfg = McpServerConfig::new_stdio("x", vec![]);
        cfg.env
            .insert("A_TOKEN".to_string(), "${A_TOKEN}".to_string());
        cfg.env.insert("B_TOKEN".to_string(), String::new());
        cfg.env
            .insert("C_TOKEN".to_string(), "it's \"both\"".to_string());

        let found = cfg.externalize_secrets("s", &BTreeMap::new());

        assert!(found.is_empty());
        assert_eq!(cfg.env["A_TOKEN"], "${A_TOKEN}");
        assert_eq!(cfg.env["C_TOKEN"], "it's \"both\"");
    }

    #[test]
    fn dotenv_quote_roundtrips_through_parse_dotenv_str() {
        for value in ["plain", "with space # not a comment", "a\"b", "p@ss=w0rd"] {
            let line = format!("K={}", dotenv_quote(value).expect("quotable"));
            assert_eq!(parse_dotenv_str(&line)["K"], value);
        }
        assert!(dotenv_quote("a\nb").is_none());
    }

    #[test]
    fn redacted_hides_literal_secrets_but_keeps_references_and_structure() {
        let mut http = McpServerConfig::new_http(
            "https://user:hunter2@api.example.com/mcp?apiKey=k-123&mode=fast&t=${T}",
        );
        http.headers
            .insert("Authorization".into(), "Bearer live-token".into());
        http.headers.insert("X-Api-Key".into(), "${MY_KEY}".into());
        http.headers
            .insert("Accept".into(), "application/json".into());
        http.env.insert("GITHUB_TOKEN".into(), "ghp_abc".into());
        http.env.insert("LOG_LEVEL".into(), "debug".into());

        let mut fragments = http.secret_fragments();
        fragments.sort();
        assert_eq!(fragments, ["ghp_abc", "hunter2", "k-123", "live-token"]);

        let r = http.redacted();
        assert_eq!(
            r.url.as_deref(),
            Some("https://user:***@api.example.com/mcp?apiKey=***&mode=fast&t=${T}")
        );
        assert_eq!(r.headers["Authorization"], "Bearer ***");
        assert_eq!(r.headers["X-Api-Key"], "${MY_KEY}", "references are names");
        assert_eq!(r.headers["Accept"], "application/json");
        assert_eq!(r.env["GITHUB_TOKEN"], "***");
        assert_eq!(r.env["LOG_LEVEL"], "debug");

        let stdio = McpServerConfig::new_stdio(
            "node",
            vec![
                "server.js".into(),
                "--api-key".into(),
                "sk-secret".into(),
                "--token=abc123".into(),
                "--port".into(),
                "8080".into(),
                "--dsn".into(),
                "sqlserver://sa:P4ss@db:1433/app".into(),
                "--password".into(),
                "${DB_PASS}".into(),
            ],
        )
        .redacted();
        assert_eq!(
            stdio.args,
            [
                "server.js",
                "--api-key",
                "***",
                "--token=***",
                "--port",
                "8080",
                "--dsn",
                "sqlserver://sa:***@db:1433/app",
                "--password",
                "${DB_PASS}"
            ]
        );
    }

    #[test]
    fn matches_mixed_reference_and_resolved_fields() {
        // OpenCode keeps references in headers but resolves the URL.
        let mut canonical = McpServerConfig::new_http("https://api.example.com/mcp?k=${API_KEY}");
        canonical
            .headers
            .insert("Authorization".into(), "Bearer ${API_TOKEN}".into());
        let env: BTreeMap<String, String> = [("API_KEY", "k1"), ("API_TOKEN", "t1")]
            .into_iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect();

        let mut mixed = canonical.clone();
        mixed.url = Some("https://api.example.com/mcp?k=k1".into());
        assert!(mixed.matches_canonical_or_interpolated(&canonical, &env));

        // A wrong resolved value is still real drift.
        mixed.url = Some("https://api.example.com/mcp?k=other".into());
        assert!(!mixed.matches_canonical_or_interpolated(&canonical, &env));
    }
}
