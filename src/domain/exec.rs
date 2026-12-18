//! `maga exec <server>`: launch a canonical MCP server with its secrets resolved at the last
//! moment, so harness configs can hold a plain `maga exec <server>` command and no secret.
//! stdin/stdout/stderr are inherited (the harness talks straight to the server); maga never
//! touches the shell or profile.

use crate::domain::model::{McpRegistry, McpServerConfig, Transport, wrap_command_for_platform};
use crate::domain::storage::StoragePaths;
use std::collections::BTreeMap;
use std::process::Command;

/// A server ready to launch: placeholders resolved, Windows shim applied.
#[derive(Debug, PartialEq, Eq)]
pub struct ResolvedLaunch {
    pub command: String,
    pub args: Vec<String>,
    pub env: BTreeMap<String, String>,
}

/// Resolves `${VAR}` placeholders in command, args and env from `env`. Errors name the missing
/// variables only, never any value.
pub fn resolve(
    server: &McpServerConfig,
    env: &BTreeMap<String, String>,
    is_windows: bool,
) -> Result<ResolvedLaunch, String> {
    if server.transport == Transport::Http {
        return Err(
            "remote (HTTP) servers are not supported by `maga exec` yet (a stdio bridge is planned)"
                .into(),
        );
    }
    let missing: Vec<String> = server
        .referenced_env_vars()
        .into_iter()
        .filter(|v| !env.contains_key(v))
        .collect();
    if !missing.is_empty() {
        return Err(format!(
            "missing variable(s) {}: add to .env.local, the secrets dir or the environment",
            missing.join(", ")
        ));
    }
    let resolved = server.interpolate(env);
    let (command, args) =
        wrap_command_for_platform(resolved.command.as_deref(), &resolved.args, is_windows);
    let command = command
        .filter(|c| !c.is_empty())
        .ok_or("server has no `command`")?;
    Ok(ResolvedLaunch {
        command,
        args,
        env: resolved.env,
    })
}

/// Process env overlaid with `.env.local`, then `secrets/<VAR>` files for referenced variables
/// still unset (the one-file-per-secret store OpenCode uses).
fn load_env(paths: &StoragePaths, server: &McpServerConfig) -> BTreeMap<String, String> {
    let mut env = paths.load_env_context();
    for var in server.referenced_env_vars() {
        if !env.contains_key(&var)
            && is_plain_name(&var)
            && let Ok(value) = std::fs::read_to_string(paths.secrets_dir().join(&var))
        {
            env.insert(var, value);
        }
    }
    env
}

/// Guards the secrets-dir lookup against path traversal via odd placeholder names.
fn is_plain_name(s: &str) -> bool {
    s.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
}

pub fn load_launch(paths: &StoragePaths, name: &str) -> Result<ResolvedLaunch, String> {
    let text = std::fs::read_to_string(&paths.mcp_toml)
        .map_err(|e| format!("cannot read {}: {e}", paths.mcp_toml.display()))?;
    let registry = McpRegistry::from_toml_str(&text)?;
    let server = registry
        .mcps
        .get(name)
        .ok_or_else(|| format!("server `{name}` not found in {}", paths.mcp_toml.display()))?;
    resolve(server, &load_env(paths, server), cfg!(windows))
}

/// Never returns on success: the server's exit code becomes ours.
pub fn run(paths: &StoragePaths, name: &str) -> Result<std::convert::Infallible, String> {
    let launch = load_launch(paths, name)?;
    let mut cmd = Command::new(&launch.command);
    cmd.args(&launch.args).envs(&launch.env);
    launch_inherited(cmd, &launch.command)
}

#[cfg(unix)]
fn launch_inherited(mut cmd: Command, program: &str) -> Result<std::convert::Infallible, String> {
    use std::os::unix::process::CommandExt;
    // exec only returns on failure.
    Err(format!("cannot launch `{}`: {}", program, cmd.exec()))
}

#[cfg(windows)]
fn launch_inherited(mut cmd: Command, program: &str) -> Result<std::convert::Infallible, String> {
    use win32job::{ExtendedLimitInfo, Job};
    // Put maga itself in a kill-on-close job before spawning: the child inherits the job, so
    // the whole server tree dies with maga even if maga is killed. The handle stays open until
    // the process exits.
    let mut info = ExtendedLimitInfo::new();
    info.limit_kill_on_job_close();
    let job = Job::create_with_limit_info(&info).map_err(|e| format!("job object: {e}"))?;
    job.assign_current_process()
        .map_err(|e| format!("job object: {e}"))?;
    let status = cmd
        .status()
        .map_err(|e| format!("cannot launch `{}`: {e}", program))?;
    // exit() skips destructors; the OS closes the job handle at process end.
    std::mem::forget(job);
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
        let launch = resolve(&server(), &env(&[("TOKEN", "t1"), ("DB_PASS", "p")]), false).unwrap();
        assert_eq!(launch.command, "srv");
        assert_eq!(launch.args, ["--token=t1"]);
        assert_eq!(launch.env["DB_PASS"], "p");
        assert_eq!(launch.env["PLAIN"], "x");
    }

    #[test]
    fn missing_variable_error_names_it_and_leaks_no_value() {
        let err = resolve(&server(), &env(&[("TOKEN", "s3cret-value")]), false).unwrap_err();
        assert!(err.contains("DB_PASS"), "{err}");
        assert!(
            !err.contains("TOKEN") && !err.contains("s3cret-value"),
            "{err}"
        );
    }

    #[test]
    fn windows_wraps_bare_commands_in_cmd() {
        let launch = resolve(&server(), &env(&[("TOKEN", "t"), ("DB_PASS", "p")]), true).unwrap();
        assert_eq!(launch.command, "cmd");
        assert_eq!(launch.args[..2], ["/c", "srv"]);
    }

    #[test]
    fn http_servers_are_not_supported_yet() {
        let s = McpServerConfig::new_http("https://example.com/mcp");
        let err = resolve(&s, &env(&[]), false).unwrap_err();
        assert!(err.contains("not supported"), "{err}");
    }

    #[test]
    fn secrets_dir_file_fills_in_missing_variable() {
        let dir = tempfile::TempDir::new().unwrap();
        let paths = StoragePaths::in_dir(dir.path());
        std::fs::create_dir_all(paths.secrets_dir()).unwrap();
        std::fs::write(
            paths.secrets_dir().join("MAGA_EXEC_TEST_ONLY_VAR"),
            "from-file",
        )
        .unwrap();
        let mut s = McpServerConfig::new_stdio("srv", vec![]);
        s.env
            .insert("K".into(), "${MAGA_EXEC_TEST_ONLY_VAR}".into());
        assert_eq!(load_env(&paths, &s)["MAGA_EXEC_TEST_ONLY_VAR"], "from-file");
    }
}
