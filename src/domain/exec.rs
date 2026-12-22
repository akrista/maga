//! `maga exec <server>`: launch a canonical MCP server with its secrets resolved at the last
//! moment, so harness configs can hold a plain `maga exec <server>` command and no secret.
//! stdio servers inherit stdin/stdout/stderr (the harness talks straight to the server); remote
//! (HTTP) servers are bridged by `bridge`: stdio towards the harness, Streamable HTTP towards
//! the URL. maga never touches the shell or profile.
//!
//! Resolved values never reach a shell: the program is located (PATHEXT-aware on Windows) and
//! spawned directly, so values are passed as plain arguments and environment variables.

use crate::domain::model::{McpRegistry, McpServerConfig, Transport, extract_placeholders};
use crate::domain::secrets::is_exec_stub;
use crate::domain::storage::StoragePaths;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::path::{Path, PathBuf};
use std::process::Command;

/// Exit code for configuration problems (BSD `EX_CONFIG`): missing variable, bad registry.
pub const EXIT_CONFIG: i32 = 78;
/// Exit code when the server's program exists but cannot be executed (shell convention).
pub const EXIT_CANNOT_EXECUTE: i32 = 126;
/// Exit code for an unknown server or a program that cannot be found (shell convention).
pub const EXIT_NOT_FOUND: i32 = 127;

/// A `maga exec` failure carrying the exit code to use. Never contains a secret value.
#[derive(Debug, PartialEq, Eq)]
pub struct ExecError {
    pub code: i32,
    pub message: String,
}

impl ExecError {
    fn new(code: i32, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }
}

impl fmt::Display for ExecError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

/// A server ready to launch: placeholders resolved.
#[derive(Debug, PartialEq, Eq)]
pub struct ResolvedLaunch {
    pub command: String,
    pub args: Vec<String>,
    pub env: BTreeMap<String, String>,
    /// Indexes of args whose placeholders were filled from `env` (visible in process listings).
    pub argv_value_indexes: Vec<usize>,
}

/// A remote server ready to bridge: `url` and `headers` resolved.
pub struct ResolvedRemote {
    pub url: String,
    pub headers: BTreeMap<String, String>,
    /// Every secret-bearing string (variable values and resolved header values), only used to
    /// scrub error text so nothing secret reaches stdout, stderr or a JSON-RPC error.
    pub secrets: Vec<String>,
}

/// What `maga exec <name>` runs: a local process or the stdio<->HTTP bridge.
pub enum Launch {
    Stdio(ResolvedLaunch),
    Http(ResolvedRemote),
}

fn check_no_missing_vars(
    server: &McpServerConfig,
    env: &BTreeMap<String, String>,
) -> Result<(), ExecError> {
    let missing: Vec<String> = server
        .referenced_env_vars()
        .into_iter()
        .filter(|v| !env.contains_key(v))
        .collect();
    if missing.is_empty() {
        return Ok(());
    }
    Err(ExecError::new(
        EXIT_CONFIG,
        format!(
            "missing variable(s) {}: add to .env.local, the secrets dir or the environment",
            missing.join(", ")
        ),
    ))
}

/// Resolves `${VAR}` placeholders in the `url` and `headers` of a remote server. Errors name the
/// missing variables only, never any value.
pub fn resolve_remote(
    server: &McpServerConfig,
    env: &BTreeMap<String, String>,
) -> Result<ResolvedRemote, ExecError> {
    check_no_missing_vars(server, env)?;
    let resolved = server.interpolate(env);
    let url = resolved
        .url
        .map(|u| u.trim().to_string())
        .filter(|u| !u.is_empty())
        .ok_or_else(|| ExecError::new(EXIT_CONFIG, "remote server has no `url`"))?;
    let secrets = server
        .referenced_env_vars_with_defaults()
        .iter()
        .filter_map(|v| env.get(v).cloned())
        .chain(resolved.headers.values().cloned())
        .filter(|s| !s.is_empty())
        .collect();
    Ok(ResolvedRemote {
        url,
        headers: resolved.headers,
        secrets,
    })
}

/// Resolves `${VAR}` placeholders in command, args and env from `env`. Errors name the missing
/// variables only, never any value.
pub fn resolve(
    server: &McpServerConfig,
    env: &BTreeMap<String, String>,
) -> Result<ResolvedLaunch, ExecError> {
    check_no_missing_vars(server, env)?;
    let argv_value_indexes = server
        .args
        .iter()
        .enumerate()
        .filter(|(_, arg)| {
            let mut names = BTreeSet::new();
            extract_placeholders(arg, true, &mut names);
            names.iter().any(|n| env.contains_key(n))
        })
        .map(|(i, _)| i)
        .collect();
    let resolved = server.interpolate(env);
    let command = resolved
        .command
        .map(|c| c.trim().to_string())
        .filter(|c| !c.is_empty())
        .ok_or_else(|| ExecError::new(EXIT_NOT_FOUND, "server has no `command`"))?;
    Ok(ResolvedLaunch {
        command,
        args: resolved.args,
        env: resolved.env,
        argv_value_indexes,
    })
}

/// Process env overlaid with `.env.local`, then `secrets/<VAR>` files for referenced variables
/// still unset (the one-file-per-secret store OpenCode uses). Variables with a `:-default` are
/// looked up too: the file beats the default, the environment beats both.
fn load_env(paths: &StoragePaths, server: &McpServerConfig) -> BTreeMap<String, String> {
    let mut env = paths.load_env_context();
    for var in server.referenced_env_vars_with_defaults() {
        if !env.contains_key(&var)
            && is_plain_name(&var)
            && let Some(value) = read_secret_file(&paths.secrets_dir().join(&var))
        {
            env.insert(var, value);
        }
    }
    env
}

/// Reads a regular secrets file, stripping exactly one trailing `\r\n` or `\n` (editors add it;
/// any other whitespace is part of the value).
fn read_secret_file(path: &Path) -> Option<String> {
    if !std::fs::metadata(path).ok()?.is_file() {
        return None;
    }
    let text = std::fs::read_to_string(path).ok()?;
    let value = text
        .strip_suffix("\r\n")
        .or_else(|| text.strip_suffix('\n'))
        .unwrap_or(&text);
    Some(value.to_string())
}

/// Guards the secrets-dir lookup against path traversal via odd placeholder names and against
/// Windows reserved device names (`CON`, `NUL`, `COM1`...), which open devices, not files.
fn is_plain_name(s: &str) -> bool {
    if s.is_empty() || !s.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
        return false;
    }
    let stem = s.split('.').next().unwrap_or(s).to_ascii_uppercase();
    let numbered = |prefix: &str| {
        stem.strip_prefix(prefix)
            .is_some_and(|n| matches!(n.as_bytes(), [b'1'..=b'9']))
    };
    !(matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL") || numbered("COM") || numbered("LPT"))
}

pub fn load_launch(paths: &StoragePaths, name: &str) -> Result<Launch, ExecError> {
    let text = std::fs::read_to_string(&paths.mcp_toml).map_err(|e| {
        ExecError::new(
            EXIT_CONFIG,
            format!("cannot read {}: {e}", paths.mcp_toml.display()),
        )
    })?;
    let registry = McpRegistry::from_toml_str(&text).map_err(|e| ExecError::new(EXIT_CONFIG, e))?;
    let server = registry.mcps.get(name).ok_or_else(|| {
        ExecError::new(
            EXIT_NOT_FOUND,
            format!("server `{name}` not found in {}", paths.mcp_toml.display()),
        )
    })?;
    // A `maga exec <name>` stub has no real command: launching it would start maga again, forever.
    if is_exec_stub(server, name) {
        return Err(ExecError::new(
            EXIT_CONFIG,
            format!(
                "server `{name}` in {} is itself a `maga exec {name}` stub, not a real definition: \
                 restore its command/url from a backup (mcp.toml.bak*)",
                paths.mcp_toml.display()
            ),
        ));
    }
    let env = load_env(paths, server);
    match server.transport {
        Transport::Http => resolve_remote(server, &env).map(Launch::Http),
        Transport::Stdio => resolve(server, &env).map(Launch::Stdio),
    }
}

/// Finds `command` the way Windows would with PATHEXT: bare names are searched in `dirs`, names
/// with a path are taken as given; both try the name as-is when it already ends in an executable
/// extension, then with each of `exts` appended (`npx` -> `npx.cmd`).
pub(crate) fn find_program(command: &str, dirs: &[PathBuf], exts: &[String]) -> Option<PathBuf> {
    let has_exec_ext = |name: &str| {
        let lower = name.to_ascii_lowercase();
        exts.iter()
            .any(|e| lower.ends_with(&e.to_ascii_lowercase()))
    };
    let candidates = |base: PathBuf| {
        let mut list = Vec::new();
        if has_exec_ext(&base.to_string_lossy()) {
            list.push(base.clone());
        }
        for ext in exts {
            let mut with_ext = base.clone().into_os_string();
            with_ext.push(ext);
            list.push(PathBuf::from(with_ext));
        }
        list
    };
    if command.contains(['/', '\\']) {
        let base = PathBuf::from(command);
        // An existing file without a known extension is left to the OS to reject (exit 126).
        return candidates(base.clone())
            .into_iter()
            .chain([base])
            .find(|p| p.is_file());
    }
    dirs.iter()
        .flat_map(|dir| candidates(dir.join(command)))
        .find(|p| p.is_file())
}

#[cfg(windows)]
fn locate_program(command: &str) -> Result<PathBuf, ExecError> {
    let dirs: Vec<PathBuf> = std::env::var_os("PATH")
        .map(|p| std::env::split_paths(&p).collect())
        .unwrap_or_default();
    let pathext = std::env::var("PATHEXT").unwrap_or_else(|_| ".COM;.EXE;.BAT;.CMD".into());
    let exts: Vec<String> = pathext
        .split(';')
        .filter(|e| !e.is_empty())
        .map(str::to_string)
        .collect();
    find_program(command, &dirs, &exts)
        .ok_or_else(|| ExecError::new(EXIT_NOT_FOUND, format!("cannot find `{command}` on PATH")))
}

#[cfg(not(windows))]
fn locate_program(command: &str) -> Result<PathBuf, ExecError> {
    Ok(PathBuf::from(command))
}

fn spawn_error(program: &Path, err: &std::io::Error, args: &[String]) -> ExecError {
    let name = program.display();
    match err.kind() {
        std::io::ErrorKind::NotFound => {
            ExecError::new(EXIT_NOT_FOUND, format!("cannot find `{name}`: {err}"))
        }
        std::io::ErrorKind::InvalidInput => {
            let which = bat_arg_index(args)
                .map(|i| format!("args[{i}]"))
                .unwrap_or_else(|| "one of the args".into());
            ExecError::new(
                EXIT_CANNOT_EXECUTE,
                format!("{which} cannot be passed safely to `{name}` (value not shown)"),
            )
        }
        _ => ExecError::new(
            EXIT_CANNOT_EXECUTE,
            format!("cannot execute `{name}`: {err}"),
        ),
    }
}

/// Which arg Rust refuses to escape for a `.cmd`/`.bat` script, found by spawning a harmless
/// probe script with each arg alone (the check happens before anything runs).
#[cfg(windows)]
fn bat_arg_index(args: &[String]) -> Option<usize> {
    let dir = tempfile::TempDir::new().ok()?;
    let probe = dir.path().join("probe.cmd");
    std::fs::write(&probe, "@exit /b 0\r\n").ok()?;
    args.iter().position(|a| {
        Command::new(&probe)
            .arg(a)
            .status()
            .is_err_and(|e| e.kind() == std::io::ErrorKind::InvalidInput)
    })
}

#[cfg(not(windows))]
fn bat_arg_index(_args: &[String]) -> Option<usize> {
    None
}

/// Never returns on success: the server's exit code becomes ours.
pub fn run(paths: &StoragePaths, name: &str) -> Result<std::convert::Infallible, ExecError> {
    let launch = match load_launch(paths, name)? {
        Launch::Stdio(launch) => launch,
        Launch::Http(remote) => {
            crate::domain::bridge::run(name, &remote);
            std::process::exit(0)
        }
    };
    if !launch.argv_value_indexes.is_empty() {
        let indexes: Vec<String> = launch
            .argv_value_indexes
            .iter()
            .map(usize::to_string)
            .collect();
        eprintln!(
            "maga exec: warning: server `{name}` passes resolved variables in args[{}]; other \
             local processes can read them from the process list. Prefer env placeholders.",
            indexes.join(", ")
        );
    }
    let program = locate_program(&launch.command)?;
    let mut cmd = Command::new(&program);
    cmd.args(&launch.args).envs(&launch.env);
    launch_inherited(cmd, &program, &launch.args)
}

#[cfg(unix)]
fn launch_inherited(
    mut cmd: Command,
    program: &Path,
    args: &[String],
) -> Result<std::convert::Infallible, ExecError> {
    use std::os::unix::process::CommandExt;
    // exec only returns on failure.
    Err(spawn_error(program, &cmd.exec(), args))
}

#[cfg(windows)]
fn launch_inherited(
    mut cmd: Command,
    program: &Path,
    args: &[String],
) -> Result<std::convert::Infallible, ExecError> {
    use win32job::{ExtendedLimitInfo, Job};
    // cmd.exe ends the command line at a line break, silently dropping the rest of the args.
    let is_batch = program
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("cmd") || e.eq_ignore_ascii_case("bat"));
    if is_batch && let Some(i) = args.iter().position(|a| a.contains(['\r', '\n', '\0'])) {
        return Err(ExecError::new(
            EXIT_CANNOT_EXECUTE,
            format!(
                "args[{i}] has a line break and cannot be passed safely to `{}` (value not shown)",
                program.display()
            ),
        ));
    }
    // Put maga itself in a kill-on-close job before spawning: the child inherits the job, so
    // the whole server tree dies with maga even if maga is killed. Best effort: the job can
    // fail (e.g. maga already runs in a job that forbids nesting), and a server without the
    // safety net is better than no server, so warn once and carry on.
    let mut info = ExtendedLimitInfo::new();
    info.limit_kill_on_job_close();
    let job = Job::create_with_limit_info(&info).and_then(|job| {
        job.assign_current_process()?;
        Ok(job)
    });
    match job {
        // Leak the handle on purpose: dropping it (e.g. when returning a launch error) would
        // close the job and kill maga itself before it can report. The OS closes it at exit.
        Ok(job) => std::mem::forget(job),
        Err(e) => eprintln!(
            "maga exec: warning: no job object ({e}); the server may outlive maga if maga is killed"
        ),
    }
    let status = cmd.status().map_err(|e| spawn_error(program, &e, args))?;
    std::process::exit(status.code().unwrap_or(1))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn env(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
        pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect()
    }

    fn server() -> McpServerConfig {
        let mut s = McpServerConfig::new_stdio("srv", vec!["--token=${TOKEN}".into()]);
        s.env.insert("DB_PASS".into(), "${DB_PASS}".into());
        s.env.insert("PLAIN".into(), "x".into());
        s
    }

    #[test]
    fn resolves_placeholders_in_args_and_env() {
        let launch = resolve(&server(), &env(&[("TOKEN", "t1"), ("DB_PASS", "p")])).unwrap();
        assert_eq!(launch.command, "srv");
        assert_eq!(launch.args, ["--token=t1"]);
        assert_eq!(launch.env["DB_PASS"], "p");
        assert_eq!(launch.env["PLAIN"], "x");
    }

    #[test]
    fn missing_variable_error_names_it_and_leaks_no_value() {
        let err = resolve(&server(), &env(&[("TOKEN", "s3cret-value")])).unwrap_err();
        assert_eq!(err.code, EXIT_CONFIG);
        assert!(err.message.contains("DB_PASS"), "{err}");
        assert!(
            !err.message.contains("TOKEN") && !err.message.contains("s3cret-value"),
            "{err}"
        );
    }

    #[test]
    fn command_is_never_wrapped_in_a_shell() {
        let launch = resolve(&server(), &env(&[("TOKEN", "t"), ("DB_PASS", "p")])).unwrap();
        assert_eq!(launch.command, "srv");
        assert_eq!(launch.args, ["--token=t"]);
    }

    #[test]
    fn args_carrying_resolved_variables_are_flagged_by_index() {
        let mut s = McpServerConfig::new_stdio("srv", vec!["-y".into(), "--t=${TOKEN}".into()]);
        s.env.insert("DB_PASS".into(), "${DB_PASS}".into());
        let launch = resolve(&s, &env(&[("TOKEN", "t"), ("DB_PASS", "p")])).unwrap();
        assert_eq!(launch.argv_value_indexes, [1]);
        let plain = resolve(&server(), &env(&[("TOKEN", "t"), ("DB_PASS", "p")])).unwrap();
        assert_eq!(plain.argv_value_indexes, [0]);
    }

    #[test]
    fn default_placeholder_does_not_count_as_missing() {
        let s = McpServerConfig::new_stdio("srv", vec!["--p=${PORT_X:-3000}".into()]);
        let launch = resolve(&s, &env(&[])).unwrap();
        assert_eq!(launch.args, ["--p=3000"]);
    }

    #[test]
    fn remote_url_and_headers_resolve_and_collect_secrets_for_scrubbing() {
        let mut s = McpServerConfig::new_http("https://example.com/${PATH_X:-mcp}");
        s.headers.insert("X-Api-Key".into(), "${KEY}".into());
        s.headers.insert("Accept-Language".into(), "en".into());
        let remote = resolve_remote(&s, &env(&[("KEY", "k-1")])).ok().unwrap();
        assert_eq!(remote.url, "https://example.com/mcp");
        assert_eq!(remote.headers["X-Api-Key"], "k-1");
        assert!(remote.secrets.contains(&"k-1".to_string()));
        let err = resolve_remote(&s, &env(&[])).err().unwrap();
        assert!(
            err.message.contains("KEY") && err.code == EXIT_CONFIG,
            "{err}"
        );
    }

    fn seeded_paths(dir: &tempfile::TempDir) -> StoragePaths {
        let paths = StoragePaths::in_dir(dir.path());
        std::fs::create_dir_all(paths.secrets_dir()).unwrap();
        paths
    }

    fn one_var_server(placeholder: &str) -> McpServerConfig {
        let mut s = McpServerConfig::new_stdio("srv", vec![]);
        s.env.insert("K".into(), placeholder.into());
        s
    }

    #[test]
    fn secrets_dir_file_fills_in_missing_variable() {
        let dir = tempfile::TempDir::new().unwrap();
        let paths = seeded_paths(&dir);
        std::fs::write(paths.secrets_dir().join("MAGA_EXEC_T1"), "from-file").unwrap();
        let s = one_var_server("${MAGA_EXEC_T1}");
        assert_eq!(load_env(&paths, &s)["MAGA_EXEC_T1"], "from-file");
    }

    #[test]
    fn secret_file_strips_one_trailing_newline_only() {
        let dir = tempfile::TempDir::new().unwrap();
        let paths = seeded_paths(&dir);
        let cases = [
            ("MAGA_EXEC_CRLF", "value\r\n", "value"),
            ("MAGA_EXEC_LF", "value\n", "value"),
            ("MAGA_EXEC_SPACES", "  a b  c \n", "  a b  c "),
            ("MAGA_EXEC_BARE", "value", "value"),
        ];
        for (var, content, expected) in cases {
            std::fs::write(paths.secrets_dir().join(var), content).unwrap();
            let loaded = load_env(&paths, &one_var_server(&format!("${{{var}}}")));
            assert_eq!(loaded[var], expected, "{var}");
        }
    }

    #[test]
    fn secret_file_beats_default_and_env_beats_both() {
        let dir = tempfile::TempDir::new().unwrap();
        let paths = seeded_paths(&dir);
        std::fs::write(paths.secrets_dir().join("MAGA_EXEC_DEF"), "file\n").unwrap();
        std::fs::write(paths.secrets_dir().join("MAGA_EXEC_BOTH"), "file\n").unwrap();
        std::fs::write(dir.path().join(".env.local"), "MAGA_EXEC_BOTH=env\n").unwrap();
        let s = McpServerConfig::new_stdio(
            "srv",
            vec![
                "${MAGA_EXEC_DEF:-dflt}".into(),
                "${MAGA_EXEC_BOTH:-dflt}".into(),
            ],
        );
        let loaded = load_env(&paths, &s);
        assert_eq!(loaded["MAGA_EXEC_DEF"], "file");
        assert_eq!(loaded["MAGA_EXEC_BOTH"], "env");
        let launch = resolve(&s, &loaded).unwrap();
        assert_eq!(launch.args, ["file", "env"]);
    }

    #[test]
    fn secrets_path_must_be_a_regular_file() {
        let dir = tempfile::TempDir::new().unwrap();
        let paths = seeded_paths(&dir);
        std::fs::create_dir(paths.secrets_dir().join("MAGA_EXEC_DIR")).unwrap();
        let loaded = load_env(&paths, &one_var_server("${MAGA_EXEC_DIR}"));
        assert!(!loaded.contains_key("MAGA_EXEC_DIR"));
    }

    #[test]
    fn plain_names_reject_traversal_and_reserved_devices() {
        for ok in ["TOKEN", "DB_PASS", "COM10", "CONSOLE", "COM0", "LPT"] {
            assert!(is_plain_name(ok), "{ok}");
        }
        for bad in [
            "", "../x", "a/b", "a.b", "CON", "con", "Nul", "PRN", "AUX", "COM1", "com9", "LPT1",
            "lpt9",
        ] {
            assert!(!is_plain_name(bad), "{bad}");
        }
    }

    #[test]
    fn find_program_applies_pathext_and_keeps_explicit_paths() {
        let dir = tempfile::TempDir::new().unwrap();
        let sub = dir.path().join("with space");
        std::fs::create_dir(&sub).unwrap();
        std::fs::write(sub.join("npx.cmd"), "").unwrap();
        std::fs::write(sub.join("tool.exe"), "").unwrap();
        std::fs::write(sub.join("data"), "").unwrap();
        let exts = [".exe".to_string(), ".cmd".to_string()];
        let dirs = [sub.clone()];
        assert_eq!(find_program("npx", &dirs, &exts), Some(sub.join("npx.cmd")));
        assert_eq!(
            find_program("tool.exe", &dirs, &exts),
            Some(sub.join("tool.exe"))
        );
        assert_eq!(find_program("missing", &dirs, &exts), None);
        let explicit = sub.join("npx").to_string_lossy().into_owned();
        assert_eq!(
            find_program(&explicit, &[], &exts),
            Some(sub.join("npx.cmd"))
        );
        let data = sub.join("data");
        assert_eq!(
            find_program(&data.to_string_lossy(), &[], &exts),
            Some(data)
        );
    }
    #[test]
    fn a_stub_registered_as_canonical_is_refused_instead_of_launching_maga_forever() {
        let dir = tempfile::TempDir::new().unwrap();
        let paths = StoragePaths::in_dir(dir.path());
        std::fs::write(
            &paths.mcp_toml,
            "[mcps.Jira]\nenabled = true\ntransport = \"stdio\"\ncommand = \"maga\"\nargs = [\"exec\", \"Jira\"]\n",
        )
        .unwrap();
        let err = load_launch(&paths, "Jira")
            .err()
            .expect("stub must be refused");
        assert_eq!(err.code, EXIT_CONFIG);
        assert!(err.message.contains("stub"), "{err}");
    }
}
