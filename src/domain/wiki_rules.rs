//! Vault conventions for agents: `<wiki path>/.maga/wiki.toml`, committed with the vault. It says
//! which note types exist, where each goes (public or private), which frontmatter is required and
//! what must never leak from the private tree. Maga reads it, describes it compactly
//! (`wiki_describe`) and enforces it on every write, so an agent in another project needs no
//! skill to add a note. Reads never need it; writes refuse to run without it.

use std::collections::BTreeMap;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

use serde::Deserialize;
use serde_json::{Map, Value};

use crate::domain::wiki::{WikiEntry, collection_listed, run_program};

const PLACEHOLDERS: [&str; 7] = ["yyyy", "mm", "dd", "date", "category", "entity", "slug"];
const DEFAULT_LOG_FORMAT: &str = "## [{date}] {kind} | {title}";
const RESERVED: [&str; 22] = [
    "con", "prn", "aux", "nul", "com1", "com2", "com3", "com4", "com5", "com6", "com7", "com8",
    "com9", "lpt1", "lpt2", "lpt3", "lpt4", "lpt5", "lpt6", "lpt7", "lpt8", "lpt9",
];
const MINIMAL_EXAMPLE: &str = "[privacy]\nprivate_root = \"content/private\"\n\n[[types]]\nname = \"note\"\ndescription = \"A general note\"\npublic_dir = \"content/notes\"\nrequired_frontmatter = [\"title\", \"date\"]\n\n[types.template]\ndate = \"{date}\"";

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Rules {
    pub privacy: Privacy,
    #[serde(default)]
    pub types: Vec<NoteType>,
    pub log: Option<LogRule>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Privacy {
    /// Everything under it is private, relative to the wiki path (e.g. `content/private`).
    pub private_root: String,
    /// Folders agents may never write to, relative to the wiki path.
    #[serde(default)]
    pub forbidden_write_roots: Vec<String>,
    /// Files or folders `rules-check` skips (for example docs that explain where private notes
    /// go), relative to the wiki path. Never loosens what agents may write.
    #[serde(default)]
    pub check_exclude: Vec<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NoteType {
    pub name: String,
    pub description: String,
    /// Folder template for public notes, relative to the wiki path.
    pub public_dir: Option<String>,
    pub private_dir: Option<String>,
    /// File name without `.md` (default `{slug}`).
    pub filename: Option<String>,
    /// `public` or `private`; default private when `private_dir` exists, else public.
    pub default_visibility: Option<String>,
    #[serde(default)]
    pub required_frontmatter: Vec<String>,
    /// Frontmatter defaults; strings may use the placeholders. Fields passed by the agent win.
    #[serde(default)]
    pub template: BTreeMap<String, toml::Value>,
    /// Existing notes of this type are only ever appended to.
    #[serde(default)]
    pub append_only: bool,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LogRule {
    /// Append-only log, relative to the wiki path; must live under `private_root`.
    pub path: String,
    /// Heading of an entry (default `## [{date}] {kind} | {title}`).
    pub format: Option<String>,
}

pub fn rules_path(entry: &WikiEntry) -> PathBuf {
    entry.root().join(".maga").join("wiki.toml")
}

/// Lowercase with `/` separators, no `.`/empty parts; refuses `..`, absolute paths and drive
/// letters. `.` alone becomes the empty string (the wiki root).
fn norm_rel(raw: &str) -> Result<String, String> {
    let s = raw.replace('\\', "/");
    if s.starts_with('/') || s.contains(':') {
        return Err(format!("'{raw}' must be a relative path"));
    }
    let mut parts = Vec::new();
    for part in s.split('/').filter(|p| !p.is_empty() && *p != ".") {
        if part == ".." {
            return Err(format!("'{raw}' must not contain '..'"));
        }
        parts.push(part);
    }
    Ok(parts.join("/").to_ascii_lowercase())
}

/// `path` is `root` or inside it (both from [`norm_rel`]; the empty root contains everything).
fn under(path: &str, root: &str) -> bool {
    root.is_empty() || path == root || path.starts_with(&format!("{root}/"))
}

fn is_slug(s: &str) -> bool {
    !s.is_empty()
        && !RESERVED.contains(&s)
        && s.split('-').all(|p| {
            !p.is_empty()
                && p.chars()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
        })
}

fn slugify(title: &str) -> String {
    let mut out = String::new();
    for c in title.chars() {
        if c.is_ascii_alphanumeric() {
            out.push(c.to_ascii_lowercase());
        } else if !out.ends_with('-') {
            out.push('-');
        }
    }
    out.trim_matches('-').to_string()
}

fn placeholders_of(template: &str) -> Result<Vec<String>, String> {
    let mut found = Vec::new();
    let mut rest = template;
    while let Some(start) = rest.find(['{', '}']) {
        if !rest[start..].starts_with('{') {
            return Err(format!("unbalanced '}}' in '{template}'"));
        }
        let end = rest[start..]
            .find('}')
            .ok_or_else(|| format!("unclosed '{{' in '{template}'"))?
            + start;
        found.push(rest[start + 1..end].to_string());
        rest = &rest[end + 1..];
    }
    Ok(found)
}

fn fill(template: &str, vars: &BTreeMap<&str, String>) -> Result<String, String> {
    let mut out = template.to_string();
    for name in placeholders_of(template)? {
        let value = vars.get(name.as_str()).ok_or_else(|| {
            format!("'{template}' needs a value for '{name}' (pass it in `fields`)")
        })?;
        out = out.replace(&format!("{{{name}}}"), value);
    }
    Ok(out)
}

fn is_safe_key(key: &str) -> bool {
    !key.is_empty()
        && key
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

impl NoteType {
    fn dir_for(&self, private: bool) -> Option<&str> {
        if private {
            &self.private_dir
        } else {
            &self.public_dir
        }
        .as_deref()
    }

    fn default_private(&self) -> bool {
        match self.default_visibility.as_deref() {
            Some("public") => false,
            Some(_) => true,
            None => self.private_dir.is_some(),
        }
    }

    fn filename(&self) -> &str {
        self.filename.as_deref().unwrap_or("{slug}")
    }
}

impl Rules {
    pub fn parse(text: &str) -> Result<Self, String> {
        toml::from_str(text).map_err(|e| format!("Invalid .maga/wiki.toml: {e}"))
    }

    pub fn load(name: &str, entry: &WikiEntry) -> Result<Self, String> {
        if entry.is_cache_managed() {
            return Err(format!(
                "wiki '{name}' is a read-only reference (no `path` in wikis.toml, maga owns the clone): only vaults registered with a `path` and a `.maga/wiki.toml` accept writes"
            ));
        }
        let path = rules_path(entry);
        let text = fs::read_to_string(&path).map_err(|e| {
            if e.kind() == std::io::ErrorKind::NotFound {
                format!(
                    "wiki '{name}' has no rules file at {}. Create it and commit it with the vault; a minimal one:\n\n{MINIMAL_EXAMPLE}\n\nFull example: README, section \"Wiki rules\".",
                    path.display()
                )
            } else {
                format!("Cannot read {}: {e}", path.display())
            }
        })?;
        Self::parse(&text)
    }

    fn find_type(&self, kind: &str) -> Result<&NoteType, String> {
        self.types.iter().find(|t| t.name == kind).ok_or_else(|| {
            format!(
                "unknown note type '{kind}'. Types: {}",
                self.types
                    .iter()
                    .map(|t| t.name.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            )
        })
    }

    fn private_root(&self) -> Result<String, String> {
        norm_rel(&self.privacy.private_root)
    }

    fn forbidden(&self) -> Vec<String> {
        self.privacy
            .forbidden_write_roots
            .iter()
            .filter_map(|r| norm_rel(r).ok())
            .collect()
    }

    /// Problems in the rules file itself (empty = valid).
    pub fn validate(&self, entry: &WikiEntry) -> Vec<String> {
        let mut bad = Vec::new();
        let content = match norm_rel(entry.content_dir.as_deref().unwrap_or("content")) {
            Ok(c) => c,
            Err(e) => return vec![format!("content_dir: {e}")],
        };
        let private = match self.private_root() {
            Ok(p) if !p.is_empty() && under(&p, &content) && p != content => p,
            Ok(_) => {
                return vec!["privacy.private_root must be a folder inside the content dir".into()];
            }
            Err(e) => return vec![format!("privacy.private_root: {e}")],
        };
        let mut forbidden = Vec::new();
        for raw in &self.privacy.forbidden_write_roots {
            match norm_rel(raw) {
                Ok(r) if !r.is_empty() => forbidden.push(r),
                Ok(_) => {
                    bad.push("forbidden_write_roots: the wiki root cannot be forbidden".into())
                }
                Err(e) => bad.push(format!("forbidden_write_roots: {e}")),
            }
        }
        for raw in &self.privacy.check_exclude {
            if let Err(e) = norm_rel(raw) {
                bad.push(format!("check_exclude: {e}"));
            }
        }
        let allowed_dir = |what: &str, raw: &str, must_be_private: bool, bad: &mut Vec<String>| {
            let rel = match norm_rel(raw) {
                Ok(r) => r,
                Err(e) => return bad.push(format!("{what}: {e}")),
            };
            match placeholders_of(raw) {
                Ok(names) => {
                    for n in names.iter().filter(|n| !PLACEHOLDERS.contains(&n.as_str())) {
                        bad.push(format!("{what}: unknown placeholder {{{n}}}"));
                    }
                }
                Err(e) => bad.push(format!("{what}: {e}")),
            }
            if !under(&rel, &content) {
                bad.push(format!("{what}: '{raw}' is outside the content dir"));
            }
            if forbidden.iter().any(|f| under(&rel, f)) {
                bad.push(format!("{what}: '{raw}' is inside a forbidden write root"));
            }
            if rel.split('/').any(|p| p.starts_with('.')) {
                bad.push(format!("{what}: '{raw}' has a hidden folder"));
            }
            if must_be_private != under(&rel, &private) {
                bad.push(format!(
                    "{what}: '{raw}' must be {} private_root",
                    if must_be_private { "under" } else { "outside" }
                ));
            }
        };
        let mut seen = Vec::new();
        for t in &self.types {
            let n = &t.name;
            if !is_slug(n) {
                bad.push(format!(
                    "type '{n}': name must be lowercase letters, digits and hyphens"
                ));
            }
            if seen.contains(&n) {
                bad.push(format!("type '{n}' is defined twice"));
            }
            seen.push(n);
            if t.description.trim().is_empty() || t.description.contains('\n') {
                bad.push(format!(
                    "type '{n}': description must be one non-empty line"
                ));
            }
            if t.public_dir.is_none() && t.private_dir.is_none() {
                bad.push(format!("type '{n}': needs public_dir and/or private_dir"));
            }
            if let Some(d) = &t.public_dir {
                allowed_dir(&format!("type '{n}' public_dir"), d, false, &mut bad);
            }
            if let Some(d) = &t.private_dir {
                allowed_dir(&format!("type '{n}' private_dir"), d, true, &mut bad);
            }
            match t.default_visibility.as_deref() {
                None => {}
                Some(v @ ("public" | "private")) => {
                    if t.dir_for(v == "private").is_none() {
                        bad.push(format!(
                            "type '{n}': default_visibility '{v}' has no {v}_dir"
                        ));
                    }
                }
                Some(v) => bad.push(format!(
                    "type '{n}': default_visibility '{v}' is not public/private"
                )),
            }
            let file = t.filename();
            if file.contains(['/', '\\']) || file.ends_with(".md") {
                bad.push(format!(
                    "type '{n}': filename must be a bare name without extension"
                ));
            }
            match placeholders_of(file) {
                Ok(names) => {
                    for p in names.iter().filter(|p| !PLACEHOLDERS.contains(&p.as_str())) {
                        bad.push(format!("type '{n}' filename: unknown placeholder {{{p}}}"));
                    }
                }
                Err(e) => bad.push(format!("type '{n}' filename: {e}")),
            }
            for key in t.required_frontmatter.iter().chain(t.template.keys()) {
                if !is_safe_key(key) {
                    bad.push(format!("type '{n}': bad frontmatter key '{key}'"));
                }
            }
            for (key, value) in &t.template {
                match serde_json::to_value(value) {
                    Ok(v) if render_yaml_value(&v).is_ok() => {}
                    _ => bad.push(format!(
                        "type '{n}': template '{key}' must be a scalar or a list of scalars"
                    )),
                }
            }
        }
        if let Some(log) = &self.log {
            match norm_rel(&log.path) {
                Ok(p) => {
                    if !under(&p, &private) || p == private {
                        bad.push(format!(
                            "log.path '{}' must be a file under private_root",
                            log.path
                        ));
                    }
                    if forbidden.iter().any(|f| under(&p, f)) {
                        bad.push("log.path is inside a forbidden write root".into());
                    }
                }
                Err(e) => bad.push(format!("log.path: {e}")),
            }
            let format = log.format.as_deref().unwrap_or(DEFAULT_LOG_FORMAT);
            match placeholders_of(format) {
                Ok(names) => {
                    for want in ["date", "kind", "title"] {
                        if !names.iter().any(|n| n == want) {
                            bad.push(format!("log.format needs {{{want}}}"));
                        }
                    }
                    if names
                        .iter()
                        .any(|n| !["date", "kind", "title"].contains(&n.as_str()))
                    {
                        bad.push("log.format may only use {date}, {kind} and {title}".into());
                    }
                }
                Err(e) => bad.push(format!("log.format: {e}")),
            }
        }
        bad
    }

    /// Compact layout for an agent (what the skills used to say).
    pub fn describe(&self, name: &str, entry: &WikiEntry) -> String {
        let content = entry.content_dir.as_deref().unwrap_or("content");
        let mut out = vec![format!(
            "Wiki '{name}': notes live under {content}/. Write them with wiki_write_note (never edit files directly)."
        )];
        out.push("Note types:".into());
        for t in &self.types {
            out.push(format!("- {}: {}", t.name, t.description));
            let mut dirs = Vec::new();
            if let Some(d) = &t.public_dir {
                dirs.push(format!("public {d}/{}.md", t.filename()));
            }
            if let Some(d) = &t.private_dir {
                dirs.push(format!("private {d}/{}.md", t.filename()));
            }
            out.push(format!("    {}", dirs.join("  |  ")));
            let mut facts = vec![format!(
                "default {}",
                if t.default_private() {
                    "private"
                } else {
                    "public"
                }
            )];
            if !t.required_frontmatter.is_empty() {
                facts.push(format!("required: {}", t.required_frontmatter.join(", ")));
            }
            if !t.template.is_empty() {
                let defaults: Vec<String> = t
                    .template
                    .iter()
                    .map(|(k, v)| format!("{k}={}", v.to_string().replace('"', "")))
                    .collect();
                facts.push(format!("defaults: {}", defaults.join(", ")));
            }
            if t.append_only {
                facts.push("append-only (an existing note gets the body appended)".into());
            }
            out.push(format!("    {}", facts.join("; ")));
        }
        out.push("Placeholders: {yyyy} {mm} {dd} {date} come from fields.date (default today); {slug} from fields.slug or the title; {category}/{entity} must be in fields.".into());
        out.push("Rules:".into());
        out.push(format!(
            "- Everything under {} is private. A note outside it must not link to or mention private paths; the write is refused.",
            self.privacy.private_root
        ));
        if !self.privacy.forbidden_write_roots.is_empty() {
            out.push(format!(
                "- Never written: {} and anything outside {content}/.",
                self.privacy.forbidden_write_roots.join(", ")
            ));
        }
        out.push("- File and folder names are lowercase letters, digits and hyphens. An existing note is not overwritten unless overwrite=true (never for append-only types).".into());
        out.push("- Default to private if unsure. Never put credentials or client/person names in a public note.".into());
        if let Some(log) = &self.log {
            out.push(format!(
                "Log: wiki_append_log(kind, title, details) appends `{}` to {} (private, append-only).",
                log.format.as_deref().unwrap_or(DEFAULT_LOG_FORMAT),
                log.path
            ));
        }
        out.push("Writes need MAGA_MCP_MUTATIONS=1. Nothing is committed or pushed: the user reviews the git diff.".into());
        out.join("\n")
    }
}

// ── Leak rule ────────────────────────────────────────────────────────────────────────────────

/// Mentions of the private tree in `text` (`content/private`, or `private/` relative to the
/// content dir), as short snippets. Backslashes and case are ignored.
fn leaks(text: &str, private_root: &str, content_rel: &str) -> Vec<String> {
    let text = text.replace('\\', "/");
    let lower = text.to_ascii_lowercase();
    let relative = private_root
        .strip_prefix(content_rel)
        .map(|r| r.trim_start_matches('/'))
        .filter(|r| !r.is_empty());
    let mut needles = vec![private_root.to_string()];
    if let Some(r) = relative {
        needles.push(format!("{r}/"));
    }
    let mut found = Vec::new();
    for needle in needles {
        let mut from = 0;
        while let Some(at) = lower[from..].find(&needle) {
            let start = from + at;
            let before = lower[..start].chars().next_back();
            // A bare `private/` only counts as a link or code path (`[[private/`, `](private/`,
            // `\`private/`): prose like "public/private" or "private/local" is not a leak.
            let relative_needle = needle != private_root;
            let counts = if relative_needle {
                let mut prev = lower[..start].chars().rev();
                let (b1, b2) = (prev.next(), prev.next());
                b1.is_some_and(|c| "[(`\"'|/".contains(c)) || (b1 == Some(' ') && b2 == Some(':'))
            } else {
                !before.is_some_and(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
            };
            if counts {
                let end = (start + needle.len() + 24).min(lower.len());
                let end = (end..=lower.len())
                    .find(|i| text.is_char_boundary(*i))
                    .unwrap_or(lower.len());
                found.push(text[start..end].lines().next().unwrap_or("").to_string());
            }
            from = start + needle.len();
        }
    }
    found
}

// ── Frontmatter ──────────────────────────────────────────────────────────────────────────────

fn plain_ok(s: &str) -> bool {
    let b = s.as_bytes();
    let is_date = b.len() == 10
        && b.iter().enumerate().all(|(i, c)| match i {
            4 | 7 => *c == b'-',
            _ => c.is_ascii_digit(),
        });
    (is_date
        || (s.starts_with(|c: char| c.is_ascii_alphabetic())
            && !["true", "false", "null", "yes", "no", "on", "off"]
                .contains(&s.to_ascii_lowercase().as_str())))
        && !s.ends_with(' ')
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || " ._/-".contains(c))
}

fn yaml_scalar(v: &Value) -> Result<String, String> {
    match v {
        Value::Null => Ok("null".into()),
        Value::Bool(b) => Ok(b.to_string()),
        Value::Number(n) => Ok(n.to_string()),
        Value::String(s) if s.contains(['\n', '\r']) => {
            Err("multi-line values are not allowed".into())
        }
        Value::String(s) if plain_ok(s) => Ok(s.clone()),
        // JSON strings are valid YAML double-quoted scalars.
        Value::String(s) => serde_json::to_string(s).map_err(|e| e.to_string()),
        _ => Err("nested values are not allowed".into()),
    }
}

/// Text after `key:` (inline scalar, `[]`, or a block list starting on the next line).
fn render_yaml_value(v: &Value) -> Result<String, String> {
    match v {
        Value::Array(items) if items.is_empty() => Ok(" []".into()),
        Value::Array(items) => items
            .iter()
            .map(|i| yaml_scalar(i).map(|s| format!("\n  - {s}")))
            .collect::<Result<String, _>>(),
        other => yaml_scalar(other).map(|s| format!(" {s}")),
    }
}

fn is_missing(v: Option<&Value>) -> bool {
    match v {
        None | Some(Value::Null) => true,
        Some(Value::String(s)) => s.trim().is_empty(),
        _ => false,
    }
}

fn fill_value(v: Value, vars: &BTreeMap<&str, String>) -> Result<Value, String> {
    Ok(match v {
        Value::String(s) => Value::String(fill(&s, vars)?),
        Value::Array(items) => Value::Array(
            items
                .into_iter()
                .map(|i| fill_value(i, vars))
                .collect::<Result<_, _>>()?,
        ),
        other => other,
    })
}

// ── Writing ──────────────────────────────────────────────────────────────────────────────────

pub struct NoteRequest<'a> {
    pub kind: &'a str,
    pub title: &'a str,
    pub fields: &'a Map<String, Value>,
    pub body: &'a str,
    pub visibility: Option<&'a str>,
    pub overwrite: bool,
    /// `YYYY-MM-DD`.
    pub today: &'a str,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WriteOutcome {
    pub path: PathBuf,
    /// Relative to the wiki path, `/` separators.
    pub relative: String,
    /// `created`, `overwritten` or `appended`.
    pub action: &'static str,
}

fn valid_date(s: &str) -> bool {
    let parts: Vec<&str> = s.split('-').collect();
    let [y, m, d] = parts[..] else { return false };
    let num = |p: &str, len: usize| p.len() == len && p.chars().all(|c| c.is_ascii_digit());
    num(y, 4)
        && num(m, 2)
        && num(d, 2)
        && (1..=12).contains(&m.parse::<u32>().unwrap_or(0))
        && (1..=31).contains(&d.parse::<u32>().unwrap_or(0))
}

fn single_line(what: &str, s: &str) -> Result<(), String> {
    if s.trim().is_empty() || s.contains(['\n', '\r']) {
        return Err(format!("{what} must be one non-empty line"));
    }
    Ok(())
}

/// Absolute path for `rel` (relative to the wiki path) that is provably inside the content dir:
/// no existing component is a symlink and the canonical parent stays under the canonical content
/// dir. Creates the missing parent folders (only after those checks).
fn resolve_inside(entry: &WikiEntry, rel: &str) -> Result<PathBuf, String> {
    let content_rel = norm_rel(entry.content_dir.as_deref().unwrap_or("content"))?;
    let rel_norm = norm_rel(rel)?;
    if !under(&rel_norm, &content_rel) || rel_norm == content_rel {
        return Err(format!("'{rel}' is outside the wiki content dir"));
    }
    let content_abs = fs::canonicalize(entry.content_path()).map_err(|e| {
        format!(
            "content dir {} is not accessible: {e}",
            entry.content_path().display()
        )
    })?;
    // `rel` keeps its case; norm_rel only lowercases, so lengths match.
    let inner = rel.replace('\\', "/");
    let inner: Vec<&str> = inner
        .split('/')
        .filter(|p| !p.is_empty() && *p != ".")
        .collect();
    let skip = content_rel.split('/').filter(|p| !p.is_empty()).count();
    let mut current = content_abs.clone();
    for part in &inner[skip..] {
        current.push(part);
        match fs::symlink_metadata(&current) {
            Ok(m) if m.file_type().is_symlink() => {
                return Err(format!(
                    "refusing to write through the symlink {}",
                    current.display()
                ));
            }
            Ok(_) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(format!("cannot inspect {}: {e}", current.display())),
        }
    }
    let parent = current.parent().ok_or("path has no parent")?;
    fs::create_dir_all(parent).map_err(|e| format!("cannot create {}: {e}", parent.display()))?;
    let canon_parent = fs::canonicalize(parent).map_err(|e| e.to_string())?;
    if !canon_parent.starts_with(&content_abs) {
        return Err(format!("{} escapes the wiki content dir", parent.display()));
    }
    let target = canon_parent.join(current.file_name().ok_or("path has no file name")?);
    if let Ok(meta) = fs::symlink_metadata(&target)
        && (meta.file_type().is_symlink() || meta.is_dir())
    {
        return Err(format!("{} is a symlink or a folder", target.display()));
    }
    Ok(target)
}

fn write_atomic(path: &Path, text: &str, replace: bool) -> Result<(), String> {
    let dir = path.parent().ok_or("path has no parent")?;
    let mut tmp = tempfile::NamedTempFile::new_in(dir)
        .map_err(|e| format!("cannot write in {}: {e}", dir.display()))?;
    tmp.write_all(text.as_bytes()).map_err(|e| e.to_string())?;
    let done = if replace {
        tmp.persist(path)
    } else {
        tmp.persist_noclobber(path)
    };
    done.map(|_| ())
        .map_err(|e| format!("cannot write {}: {}", path.display(), e.error))
}

fn rel_string(entry: &WikiEntry, abs: &Path) -> String {
    let root = fs::canonicalize(entry.root()).unwrap_or_else(|_| entry.root());
    abs.strip_prefix(&root)
        .unwrap_or(abs)
        .to_string_lossy()
        .replace('\\', "/")
}

fn append_text(existing: &str, addition: &str) -> String {
    let mut out = existing.trim_end().to_string();
    if !out.is_empty() {
        out.push_str("\n\n");
    }
    out.push_str(addition.trim_end());
    out.push('\n');
    out
}

fn ensure_valid(rules: &Rules, entry: &WikiEntry) -> Result<(), String> {
    let problems = rules.validate(entry);
    if problems.is_empty() {
        Ok(())
    } else {
        Err(format!(
            "the rules file is invalid (`maga wiki rules-check`): {}",
            problems.join("; ")
        ))
    }
}

pub fn write_note(
    entry: &WikiEntry,
    rules: &Rules,
    req: &NoteRequest,
) -> Result<WriteOutcome, String> {
    ensure_valid(rules, entry)?;
    let nt = rules.find_type(req.kind)?;
    single_line("title", req.title)?;
    let private = match req.visibility {
        None => nt.default_private(),
        Some("private") => true,
        Some("public") => false,
        Some(v) => return Err(format!("visibility '{v}' must be public or private")),
    };
    let dir = nt.dir_for(private).ok_or_else(|| {
        format!(
            "type '{}' has no {} location",
            nt.name,
            if private { "private" } else { "public" }
        )
    })?;

    let text_field = |key: &str| -> Result<Option<String>, String> {
        match req.fields.get(key) {
            None | Some(Value::Null) => Ok(None),
            Some(Value::String(s)) => Ok(Some(s.trim().to_string())),
            Some(_) => Err(format!("field '{key}' must be a string")),
        }
    };
    let date = text_field("date")?.unwrap_or_else(|| req.today.to_string());
    if !valid_date(&date) {
        return Err(format!("field 'date' must be YYYY-MM-DD, got '{date}'"));
    }
    let mut vars: BTreeMap<&str, String> = BTreeMap::new();
    vars.insert("yyyy", date[..4].into());
    vars.insert("mm", date[5..7].into());
    vars.insert("dd", date[8..].into());
    vars.insert("date", date.clone());
    vars.insert(
        "slug",
        text_field("slug")?.unwrap_or_else(|| slugify(req.title)),
    );
    for key in ["category", "entity"] {
        if let Some(v) = text_field(key)? {
            vars.insert(key, v);
        }
    }
    let file = format!("{}.md", fill(nt.filename(), &vars)?);
    let rel = format!("{}/{file}", fill(dir, &vars)?);
    // Every substituted piece must be a safe name, whatever the template looks like.
    let used: Vec<String> = placeholders_of(dir)?
        .into_iter()
        .chain(placeholders_of(nt.filename())?)
        .collect();
    for name in used
        .iter()
        .filter(|n| ["slug", "category", "entity"].contains(&n.as_str()))
    {
        if !is_slug(&vars[name.as_str()]) {
            return Err(format!(
                "{name} '{}' must be lowercase letters, digits and hyphens (no spaces, dots or slashes)",
                vars[name.as_str()]
            ));
        }
    }
    let rel_norm = norm_rel(&rel)?;
    let content_rel = norm_rel(entry.content_dir.as_deref().unwrap_or("content"))?;
    let private_root = rules.private_root()?;
    if rules.forbidden().iter().any(|f| under(&rel_norm, f)) {
        return Err(format!("'{rel}' is inside a forbidden write root"));
    }
    if rel_norm.split('/').any(|p| p.starts_with('.')) {
        return Err(format!("'{rel}' has a hidden component"));
    }
    if private != under(&rel_norm, &private_root) {
        return Err(format!("'{rel}' is on the wrong side of private_root"));
    }

    // Frontmatter: title, then required keys in order, then the rest alphabetically.
    let mut front: BTreeMap<String, Value> = BTreeMap::new();
    for (k, v) in &nt.template {
        let json = serde_json::to_value(v).map_err(|e| e.to_string())?;
        front.insert(k.clone(), fill_value(json, &vars)?);
    }
    for (k, v) in req.fields {
        let path_only = ["slug", "category", "entity"].contains(&k.as_str())
            && !nt.required_frontmatter.contains(k);
        if !is_safe_key(k) {
            return Err(format!("bad frontmatter key '{k}'"));
        }
        if k != "title" && !path_only {
            front.insert(k.clone(), v.clone());
        }
    }
    front.insert("title".into(), Value::String(req.title.trim().to_string()));
    let mut text = String::from("---\n");
    let mut keys: Vec<&String> = Vec::new();
    let title_key = "title".to_string();
    for k in std::iter::once(&title_key)
        .chain(&nt.required_frontmatter)
        .chain(front.keys())
    {
        if let Some((k, _)) = front.get_key_value(k)
            && !keys.contains(&k)
        {
            keys.push(k);
        }
    }
    let missing: Vec<&str> = nt
        .required_frontmatter
        .iter()
        .filter(|k| is_missing(front.get(*k)))
        .map(String::as_str)
        .collect();
    for k in keys {
        text.push_str(&format!(
            "{k}:{}\n",
            render_yaml_value(&front[k]).map_err(|e| format!("field '{k}': {e}"))?
        ));
    }
    text.push_str("---\n\n");
    text.push_str(req.body.trim_end());
    text.push('\n');

    if !private {
        let found = leaks(&text, &private_root, &content_rel);
        if let Some(first) = found.first() {
            return Err(format!(
                "a note outside {} must not link to or mention private paths (found `{first}`); make the note private or remove the reference",
                rules.privacy.private_root
            ));
        }
    }

    let target = resolve_inside(entry, &rel)?;
    let exists = fs::symlink_metadata(&target).is_ok();
    let (action, content) = match (exists, nt.append_only, req.overwrite) {
        (false, _, _) => ("created", None),
        (true, true, true) => {
            return Err(format!(
                "'{}' is append-only: overwrite=true is not allowed",
                nt.name
            ));
        }
        (true, true, false) => (
            "appended",
            Some(append_text(
                &fs::read_to_string(&target)
                    .map_err(|e| format!("cannot read {}: {e}", target.display()))?,
                req.body,
            )),
        ),
        (true, false, true) => ("overwritten", None),
        (true, false, false) => {
            return Err(format!(
                "{rel} already exists; pass overwrite=true to replace it (or pick another title)"
            ));
        }
    };
    if action != "appended" && !missing.is_empty() {
        return Err(format!(
            "missing required frontmatter for '{}': {} (pass them in `fields`)",
            nt.name,
            missing.join(", ")
        ));
    }
    if action == "appended" && req.body.trim().is_empty() {
        return Err("nothing to append: body is empty".into());
    }
    write_atomic(
        &target,
        content.as_deref().unwrap_or(&text),
        action != "created",
    )?;
    Ok(WriteOutcome {
        relative: rel_string(entry, &target),
        path: target,
        action,
    })
}

pub fn append_log(
    entry: &WikiEntry,
    rules: &Rules,
    kind: &str,
    title: &str,
    details: &str,
    today: &str,
) -> Result<WriteOutcome, String> {
    ensure_valid(rules, entry)?;
    let log = rules
        .log
        .as_ref()
        .ok_or("this wiki's rules have no [log] section")?;
    if !is_slug(kind) {
        return Err(format!(
            "log kind '{kind}' must be lowercase letters, digits and hyphens"
        ));
    }
    single_line("title", title)?;
    let vars = BTreeMap::from([
        ("date", today.to_string()),
        ("kind", kind.to_string()),
        ("title", title.trim().to_string()),
    ]);
    let heading = fill(log.format.as_deref().unwrap_or(DEFAULT_LOG_FORMAT), &vars)?;
    let target = resolve_inside(entry, &log.path)?;
    let existing = match fs::read_to_string(&target) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(e) => return Err(format!("cannot read {}: {e}", target.display())),
    };
    let created = existing.is_empty();
    let addition = format!("{heading}\n{}", details.trim());
    write_atomic(&target, &append_text(&existing, &addition), !created)?;
    Ok(WriteOutcome {
        relative: rel_string(entry, &target),
        path: target,
        action: if created { "created" } else { "appended" },
    })
}

/// After a write: `qmd update` when qmd exists and this wiki's collection is registered. Never
/// `embed`, never git. Returns a one-line status for the agent.
pub fn refresh_index(name: &str, entry: &WikiEntry) -> String {
    let Some(qmd) = find_qmd() else {
        return "index stale: qmd is not installed (`maga wiki sync` once it is)".into();
    };
    let root = entry.root();
    let collection = entry.collection_name(name);
    match collection_listed(&qmd, &root, &collection) {
        Ok(true) => match run_program(&qmd, &["update"], &root) {
            Ok(_) => "index updated (qmd update; embeddings are left to `maga wiki sync`)".into(),
            Err(e) => format!("index stale: {e}"),
        },
        Ok(false) => format!(
            "index stale: qmd collection '{collection}' is not registered (`maga wiki sync`)"
        ),
        Err(e) => format!("index stale: {e}"),
    }
}

fn find_qmd() -> Option<PathBuf> {
    #[cfg(test)]
    {
        tests::FAKE_QMD.with(|q| q.borrow().clone())
    }
    #[cfg(not(test))]
    {
        crate::domain::doctor::which("qmd")
    }
}

// ── rules-check ──────────────────────────────────────────────────────────────────────────────

/// Existing public notes that mention private paths, as `path:line: snippet` (capped).
pub fn existing_leaks(entry: &WikiEntry, rules: &Rules) -> Result<Vec<String>, String> {
    let private_root = rules.private_root()?;
    let content_rel = norm_rel(entry.content_dir.as_deref().unwrap_or("content"))?;
    let root = entry.root();
    let excluded: Vec<String> = rules
        .privacy
        .check_exclude
        .iter()
        .filter_map(|r| norm_rel(r).ok())
        .collect();
    let mut found = Vec::new();
    let mut stack = vec![entry.content_path()];
    while let Some(dir) = stack.pop() {
        let Ok(items) = fs::read_dir(&dir) else {
            continue;
        };
        for item in items.flatten() {
            let path = item.path();
            let name = item.file_name().to_string_lossy().into_owned();
            let Ok(kind) = item.file_type() else { continue };
            let rel = path
                .strip_prefix(&root)
                .map(|p| p.to_string_lossy().replace('\\', "/"))
                .unwrap_or_default();
            let lower = rel.to_ascii_lowercase();
            if excluded.iter().any(|e| under(&lower, e)) {
                continue;
            }
            if kind.is_dir() {
                let skip = name.starts_with('.') || name == "node_modules";
                if !skip && !under(&rel.to_ascii_lowercase(), &private_root) {
                    stack.push(path);
                }
            } else if kind.is_file() && name.ends_with(".md") {
                let Ok(text) = fs::read_to_string(&path) else {
                    continue;
                };
                for (i, line) in text.lines().enumerate() {
                    if let Some(first) = leaks(line, &private_root, &content_rel).first() {
                        found.push(format!("{rel}:{}: {first}", i + 1));
                    }
                }
            }
        }
    }
    found.sort();
    Ok(found)
}

pub fn today() -> String {
    chrono::Local::now().format("%Y-%m-%d").to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::cell::RefCell;

    thread_local! {
        pub static FAKE_QMD: RefCell<Option<PathBuf>> = const { RefCell::new(None) };
    }

    const README: &str = include_str!("../../README.md");

    /// The copy-paste example of the README, so the docs cannot rot.
    fn readme_example() -> String {
        // CI on Windows checks files out with CRLF line endings.
        let readme = README.replace("\r\n", "\n");
        let start = readme
            .find("```toml\n# .maga/wiki.toml")
            .expect("README example");
        let body = &readme[start + "```toml\n".len()..];
        body[..body.find("\n```").unwrap()].to_string()
    }

    struct Vault {
        _dir: tempfile::TempDir,
        entry: WikiEntry,
        rules: Rules,
    }

    fn vault() -> Vault {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir_all(dir.path().join("content/private")).unwrap();
        fs::create_dir_all(dir.path().join("content/skills")).unwrap();
        let entry = WikiEntry {
            path: Some(dir.path().to_string_lossy().into_owned()),
            ..WikiEntry::default()
        };
        let rules = Rules::parse(&readme_example()).unwrap();
        Vault {
            _dir: dir,
            entry,
            rules,
        }
    }

    fn write(
        v: &Vault,
        kind: &str,
        title: &str,
        fields: Value,
        body: &str,
    ) -> Result<WriteOutcome, String> {
        write_with(v, kind, title, fields, body, None, false)
    }

    fn write_with(
        v: &Vault,
        kind: &str,
        title: &str,
        fields: Value,
        body: &str,
        visibility: Option<&str>,
        overwrite: bool,
    ) -> Result<WriteOutcome, String> {
        write_note(
            &v.entry,
            &v.rules,
            &NoteRequest {
                kind,
                title,
                fields: fields.as_object().unwrap(),
                body,
                visibility,
                overwrite,
                today: "2026-12-21",
            },
        )
    }

    #[test]
    fn readme_example_is_valid_and_describes_in_under_60_lines() {
        let v = vault();
        assert_eq!(v.rules.validate(&v.entry), Vec::<String>::new());
        let text = v.rules.describe("rockery", &v.entry);
        assert!(text.lines().count() < 60, "{text}");
        assert!(text.contains("topic") && text.contains("append-only"));
    }

    #[test]
    fn topic_goes_to_its_category_with_ordered_frontmatter() {
        let v = vault();
        let out = write(
            &v,
            "topic",
            "SSH Config",
            json!({"category": "linux", "tags": ["ssh", "linux"]}),
            "Body",
        )
        .unwrap();
        assert_eq!(out.relative, "content/topics/linux/ssh-config.md");
        let text = fs::read_to_string(&out.path).unwrap();
        assert_eq!(
            text,
            "---\ntitle: SSH Config\ndate: 2026-12-21\ntags:\n  - ssh\n  - linux\n---\n\nBody\n"
        );
    }

    #[test]
    fn private_default_and_daily_append() {
        let v = vault();
        let a = write(&v, "daily", "Learned things", json!({}), "First").unwrap();
        assert_eq!(
            a.relative,
            "content/private/daily/2026/12/2026-12-21-learned-things.md"
        );
        let b = write(&v, "daily", "Learned things", json!({}), "Second").unwrap();
        assert_eq!(b.action, "appended");
        let text = fs::read_to_string(&b.path).unwrap();
        assert!(text.ends_with("First\n\nSecond\n") && text.matches("---").count() == 2);
        let err =
            write_with(&v, "daily", "Learned things", json!({}), "x", None, true).unwrap_err();
        assert!(err.contains("append-only"), "{err}");
    }

    #[test]
    fn overwrite_is_refused_unless_asked() {
        let v = vault();
        write(&v, "idea", "Big Idea", json!({}), "one").unwrap();
        let err = write(&v, "idea", "Big Idea", json!({}), "two").unwrap_err();
        assert!(err.contains("already exists"), "{err}");
        let out = write_with(&v, "idea", "Big Idea", json!({}), "two", None, true).unwrap();
        assert_eq!(out.action, "overwritten");
        assert!(fs::read_to_string(out.path).unwrap().contains("two"));
    }

    #[test]
    fn missing_required_frontmatter_is_refused() {
        let v = vault();
        let err = write(
            &v,
            "task",
            "Do it",
            json!({"entity": "work", "status": ""}),
            "x",
        )
        .unwrap_err();
        assert!(err.contains("status"), "{err}");
        let ok = write(
            &v,
            "task",
            "Do it",
            json!({"entity": "work", "status": "active"}),
            "x",
        )
        .unwrap();
        assert_eq!(ok.relative, "content/private/tasks/work/do-it.md");
        let err = write(&v, "task", "Other", json!({}), "x").unwrap_err();
        assert!(err.contains("entity"), "{err}");
    }

    #[test]
    fn path_traversal_and_bad_names_are_refused() {
        let v = vault();
        for category in ["../private", "a/b", "..", "a\\b", "C:", "Up Per", "con", ""] {
            let r = write(&v, "topic", "Note", json!({ "category": category }), "x");
            assert!(r.is_err(), "category {category:?} was accepted");
        }
        assert!(write(&v, "idea", "Note", json!({"slug": "../../x"}), "x").is_err());
        assert!(write(&v, "idea", "Note", json!({"date": "../2026"}), "x").is_err());
        assert!(write(&v, "nope", "Note", json!({}), "x").is_err());
        assert!(write(&v, "idea", "two\nlines", json!({}), "x").is_err());
        assert!(!v._dir.path().join("x.md").exists());
    }

    #[test]
    fn public_note_cannot_mention_private_paths() {
        let v = vault();
        for body in [
            "see [[private/ideas/x]]",
            "see [x](content/private/ideas/x.md)",
            "look at ..\\private\\ideas",
            "See CONTENT/PRIVATE/log.md",
        ] {
            let err = write_with(&v, "idea", "Leaky", json!({}), body, Some("public"), false)
                .unwrap_err();
            assert!(err.contains("private"), "{body}: {err}");
        }
        let leaky_front = write_with(
            &v,
            "idea",
            "Leaky",
            json!({"related": "private/x"}),
            "ok",
            Some("public"),
            false,
        );
        assert!(leaky_front.is_err());
        // Private notes may link anywhere; plain words are fine in public ones.
        write_with(
            &v,
            "idea",
            "Fine",
            json!({}),
            "a private life, deprivate/x",
            Some("public"),
            false,
        )
        .unwrap();
        write(&v, "idea", "Mine", json!({}), "see [[private/ideas/x]]").unwrap();
    }

    #[test]
    fn forbidden_roots_and_missing_locations_are_refused() {
        let mut v = vault();
        let err = write_with(
            &v,
            "topic",
            "X",
            json!({"category": "a"}),
            "x",
            Some("private"),
            false,
        )
        .unwrap_err();
        assert!(err.contains("no private location"), "{err}");
        v.rules.types[0].public_dir = Some("content/skills/{slug}".into());
        let err = write(
            &v,
            &v.rules.types[0].name.clone(),
            "X",
            json!({"category": "a"}),
            "x",
        )
        .unwrap_err();
        assert!(err.contains("forbidden"), "{err}");
    }

    #[test]
    fn symlinked_folders_are_not_followed() {
        let v = vault();
        let outside = tempfile::tempdir().unwrap();
        let link = v._dir.path().join("content/topics");
        fs::create_dir_all(&link).unwrap();
        fs::remove_dir(&link).unwrap();
        #[cfg(unix)]
        let linked = std::os::unix::fs::symlink(outside.path(), &link).is_ok();
        #[cfg(windows)]
        let linked = std::os::windows::fs::symlink_dir(outside.path(), &link).is_ok();
        if !linked {
            return; // symlinks need privileges on some Windows setups
        }
        let err = write(&v, "topic", "Escape", json!({"category": "linux"}), "x").unwrap_err();
        assert!(err.contains("symlink"), "{err}");
        assert_eq!(fs::read_dir(outside.path()).unwrap().count(), 0);
    }

    #[test]
    fn log_entries_are_appended_in_the_configured_format() {
        let v = vault();
        let a = append_log(
            &v.entry,
            &v.rules,
            "ingest",
            "First",
            "- page a",
            "2026-12-21",
        )
        .unwrap();
        assert_eq!(a.relative, "content/private/log.md");
        append_log(&v.entry, &v.rules, "lint", "Second", "- ok", "2026-12-22").unwrap();
        let text = fs::read_to_string(a.path).unwrap();
        assert_eq!(
            text,
            "## [2026-12-21] ingest | First\n- page a\n\n## [2026-12-22] lint | Second\n- ok\n"
        );
        assert!(append_log(&v.entry, &v.rules, "Bad Kind", "t", "d", "2026-12-21").is_err());
    }

    #[test]
    fn rules_problems_are_reported() {
        let v = vault();
        let bad = Rules::parse(
            "[privacy]\nprivate_root = \"content/private\"\nforbidden_write_roots = [\"../x\"]\n\
             [[types]]\nname = \"A b\"\ndescription = \"d\"\npublic_dir = \"content/private/x\"\nprivate_dir = \"elsewhere/{nope}\"\n\
             [log]\npath = \"content/public-log.md\"\n",
        )
        .unwrap();
        let problems = bad.validate(&v.entry).join("\n");
        for needle in [
            "'..'",
            "lowercase",
            "outside private_root",
            "outside the content dir",
            "unknown placeholder",
            "log.path",
        ] {
            assert!(problems.contains(needle), "{needle} not in:\n{problems}");
        }
        assert!(Rules::parse("[privacy]\nprivate_root = \"x\"\nbogus = 1").is_err());
    }

    #[test]
    fn missing_rules_file_explains_how_to_create_it() {
        let v = vault();
        let err = Rules::load("rockery", &v.entry).unwrap_err();
        assert!(
            err.contains("wiki.toml") && err.contains("[privacy]") && err.contains("rockery"),
            "{err}"
        );
    }

    #[test]
    fn existing_leaks_skip_the_private_tree() {
        let v = vault();
        let content = v._dir.path().join("content");
        fs::write(content.join("a.md"), "fine\nsee [[private/x]] here\n").unwrap();
        fs::write(content.join("private/b.md"), "[[private/y]]\n").unwrap();
        let found = existing_leaks(&v.entry, &v.rules).unwrap();
        assert_eq!(found, vec!["content/a.md:2: private/x]] here".to_string()]);
    }

    #[test]
    fn existing_leaks_skip_excluded_paths() {
        let mut v = vault();
        let content = v._dir.path().join("content");
        fs::create_dir_all(content.join("docs")).unwrap();
        fs::write(content.join("docs/guide.md"), "see [[private/x]]\n").unwrap();
        fs::write(content.join("a.md"), "see [[private/x]]\n").unwrap();
        v.rules.privacy.check_exclude = vec!["content/docs".into()];
        let found = existing_leaks(&v.entry, &v.rules).unwrap();
        assert_eq!(found, vec!["content/a.md:1: private/x]]".to_string()]);
    }

    #[test]
    fn windows_style_content_dir_and_backslash_rules_normalize() {
        assert_eq!(norm_rel("content\\Private\\").unwrap(), "content/private");
        assert!(
            norm_rel("C:\\x").is_err() && norm_rel("/etc").is_err() && norm_rel("a/../b").is_err()
        );
        assert_eq!(norm_rel(".").unwrap(), "");
    }

    #[test]
    fn refresh_runs_qmd_update_only_for_a_registered_collection() {
        let v = vault();
        let tools = tempfile::tempdir().unwrap();
        let log = tools.path().join("calls.txt");
        let (file, script) = if cfg!(windows) {
            (
                "qmd.cmd",
                format!(
                    "@echo off\r\necho %*>>\"{}\"\r\nif \"%1\"==\"collection\" echo rockery (qmd://rockery/)\r\n",
                    log.display()
                ),
            )
        } else {
            (
                "qmd",
                format!(
                    "#!/bin/sh\necho \"$@\" >> '{}'\nif [ \"$1\" = collection ]; then echo 'rockery (qmd://rockery/)'; fi\n",
                    log.display()
                ),
            )
        };
        let program = tools.path().join(file);
        fs::write(&program, script).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&program, fs::Permissions::from_mode(0o755)).unwrap();
        }
        assert!(refresh_index("rockery", &v.entry).contains("qmd is not installed"));
        FAKE_QMD.with(|q| *q.borrow_mut() = Some(program));
        assert!(refresh_index("rockery", &v.entry).starts_with("index updated"));
        let calls = fs::read_to_string(&log).unwrap();
        assert!(
            calls.contains("update") && !calls.contains("embed"),
            "{calls}"
        );
        let mut other = v.entry.clone();
        other.collection = Some("elsewhere".into());
        assert!(refresh_index("rockery", &other).contains("not registered"));
        FAKE_QMD.with(|q| *q.borrow_mut() = None);
    }
}

#[cfg(test)]
mod leak_prose_tests {
    use super::leaks;

    #[test]
    fn prose_with_private_slash_is_not_a_leak_but_links_and_paths_are() {
        let root = "content/private";
        let rel = "content";
        assert!(
            leaks(
                "keep private/local dev tasks apart; public/private split",
                root,
                rel
            )
            .is_empty()
        );
        assert!(!leaks("see [[private/tasks/x]]", root, rel).is_empty());
        assert!(!leaks("see [x](private/tasks/x)", root, rel).is_empty());
        assert!(!leaks("path `private/tasks/`", root, rel).is_empty());
        assert!(!leaks("in content/private/ideas", root, rel).is_empty());
    }
}
