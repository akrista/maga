//! Integration tests for `maga exec`: runs the real binary against a harmless shell command
//! with a fake secret. The child only reports through its exit code, so no secret is printed.

use std::path::Path;
use std::process::{Command, Output};

const SECRET: &str = "fake-secret-for-tests";
const EXPECTED_EXIT: i32 = 7;

/// Server whose shell exits 7 only if `${MAGA_EXEC_FAKE}` reached it via env and args.
#[cfg(windows)]
const SERVER: &str = "transport = \"stdio\"\ncommand = \"cmd\"\n\
    args = ['/c', 'if \"%FAKE%\"==\"${MAGA_EXEC_FAKE}\" (if \"${MAGA_EXEC_FAKE}\"==\"fake-secret-for-tests\" exit 7) else exit 1']\n\
    [mcps.demo.env]\nFAKE = \"${MAGA_EXEC_FAKE}\"\n";
#[cfg(unix)]
const SERVER: &str = "transport = \"stdio\"\ncommand = \"sh\"\n\
    args = ['-c', '[ \"$FAKE\" = \"${MAGA_EXEC_FAKE}\" ] && [ \"$FAKE\" = fake-secret-for-tests ] && exit 7; exit 1']\n\
    [mcps.demo.env]\nFAKE = \"${MAGA_EXEC_FAKE}\"\n";

fn maga_exec(home: &Path, server: &str) -> Output {
    Command::new(env!("CARGO_BIN_EXE_maga"))
        .args(["--mcp-config"])
        .arg(home.join("config/maga/mcp.toml"))
        .args(["exec", server])
        .env("HOME", home)
        .env("USERPROFILE", home)
        .env("XDG_CONFIG_HOME", home.join("config"))
        .env_remove("MAGA_EXEC_FAKE")
        .output()
        .expect("run maga exec")
}

fn seed(home: &Path, registry: &str) {
    let dir = home.join("config/maga");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("mcp.toml"), registry).unwrap();
}

#[test]
fn resolves_secret_from_env_local_and_propagates_exit_code() {
    let home = tempfile::TempDir::new().unwrap();
    seed(home.path(), &format!("[mcps.demo]\n{SERVER}"));
    std::fs::write(
        home.path().join("config/maga/.env.local"),
        format!("MAGA_EXEC_FAKE={SECRET}\n"),
    )
    .unwrap();
    let out = maga_exec(home.path(), "demo");
    assert_eq!(out.status.code(), Some(EXPECTED_EXIT), "{out:?}");
}

#[test]
fn resolves_secret_from_secrets_dir_file() {
    let home = tempfile::TempDir::new().unwrap();
    seed(home.path(), &format!("[mcps.demo]\n{SERVER}"));
    let secrets = home.path().join("config/maga/secrets");
    std::fs::create_dir_all(&secrets).unwrap();
    std::fs::write(secrets.join("MAGA_EXEC_FAKE"), SECRET).unwrap();
    let out = maga_exec(home.path(), "demo");
    assert_eq!(out.status.code(), Some(EXPECTED_EXIT), "{out:?}");
}

#[test]
fn missing_variable_fails_naming_it_without_launching() {
    let home = tempfile::TempDir::new().unwrap();
    seed(home.path(), &format!("[mcps.demo]\n{SERVER}"));
    let out = maga_exec(home.path(), "demo");
    assert_eq!(out.status.code(), Some(3));
    assert!(out.stdout.is_empty(), "stdout must stay clean");
    assert!(String::from_utf8_lossy(&out.stderr).contains("MAGA_EXEC_FAKE"));
}

#[test]
fn unknown_and_remote_servers_fail_clearly() {
    let home = tempfile::TempDir::new().unwrap();
    seed(
        home.path(),
        "[mcps.remote]\ntransport = \"http\"\nurl = \"https://example.com/mcp\"\n",
    );
    let unknown = maga_exec(home.path(), "nope");
    assert_eq!(unknown.status.code(), Some(3));
    assert!(String::from_utf8_lossy(&unknown.stderr).contains("not found"));
    let remote = maga_exec(home.path(), "remote");
    assert_eq!(remote.status.code(), Some(3));
    assert!(String::from_utf8_lossy(&remote.stderr).contains("not supported"));
}
