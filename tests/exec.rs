//! Integration tests for `maga exec`: runs the real binary against a harmless shell command
//! with a fake secret. The child only reports through its exit code, so no secret is printed.

use std::path::Path;
use std::process::{Command, Output};

const SECRET: &str = "fake-secret-for-tests";
const EXPECTED_EXIT: i32 = 7;

/// Server whose child exits 7 only if `${MAGA_EXEC_FAKE}` reached it via both env and args.
fn check_server() -> String {
    helper_server_env(
        "check",
        &["${MAGA_EXEC_FAKE}"],
        "FAKE = \"${MAGA_EXEC_FAKE}\"\n",
    )
}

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
    seed(home.path(), &check_server());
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
    seed(home.path(), &check_server());
    let secrets = home.path().join("config/maga/secrets");
    std::fs::create_dir_all(&secrets).unwrap();
    std::fs::write(secrets.join("MAGA_EXEC_FAKE"), SECRET).unwrap();
    let out = maga_exec(home.path(), "demo");
    assert_eq!(out.status.code(), Some(EXPECTED_EXIT), "{out:?}");
}

#[test]
fn missing_variable_fails_naming_it_without_launching() {
    let home = tempfile::TempDir::new().unwrap();
    seed(home.path(), &check_server());
    let out = maga_exec(home.path(), "demo");
    assert_eq!(out.status.code(), Some(78));
    assert!(out.stdout.is_empty(), "stdout must stay clean");
    assert!(String::from_utf8_lossy(&out.stderr).contains("MAGA_EXEC_FAKE"));
}

#[test]
fn unknown_and_remote_servers_fail_clearly() {
    let home = tempfile::TempDir::new().unwrap();
    seed(
        home.path(),
        "[mcps.remote]\ntransport = \"http\"\nurl = \"https://example.com/mcp\"\n[mcps.remote.headers]\nX-Key = \"${MAGA_EXEC_FAKE}\"\n",
    );
    let unknown = maga_exec(home.path(), "nope");
    assert_eq!(unknown.status.code(), Some(127));
    assert!(String::from_utf8_lossy(&unknown.stderr).contains("not found"));
    let remote = maga_exec(home.path(), "remote");
    assert_eq!(remote.status.code(), Some(78));
    assert!(String::from_utf8_lossy(&remote.stderr).contains("MAGA_EXEC_FAKE"));
}

// --- exit codes ---

#[test]
fn exit_codes_distinguish_config_from_server_failures() {
    let home = tempfile::TempDir::new().unwrap();
    let junk = home.path().join(if cfg!(windows) {
        "notexec.exe"
    } else {
        "notexec"
    });
    std::fs::write(&junk, "not a program").unwrap();
    seed(
        home.path(),
        &format!(
            "[mcps.gone]\ntransport = \"stdio\"\ncommand = \"maga-no-such-command-xyz\"\n\
             [mcps.notexec]\ntransport = \"stdio\"\ncommand = {}\n\
             [mcps.remote]\ntransport = \"http\"\nurl = \"https://example.com/mcp\"\n[mcps.remote.headers]\nX-Key = \"${{MAGA_EXEC_FAKE}}\"\n",
            toml_literal(&junk.to_string_lossy())
        ),
    );
    assert_eq!(maga_exec(home.path(), "nope").status.code(), Some(127));
    assert_eq!(maga_exec(home.path(), "gone").status.code(), Some(127));
    assert_eq!(maga_exec(home.path(), "notexec").status.code(), Some(126));
    assert_eq!(maga_exec(home.path(), "remote").status.code(), Some(78));
}

// --- the child is this test binary re-run as a helper (see `child_helper`) ---

fn toml_literal(s: &str) -> String {
    format!(
        "\"{}\"",
        s.replace('\\', "\\\\")
            .replace('"', "\\\"")
            .replace('\n', "\\n")
    )
}

fn helper_server(mode: &str, args: &[&str]) -> String {
    helper_server_env(mode, args, "")
}

/// `extra_env` is raw TOML lines appended to the server's `env` table.
fn helper_server_env(mode: &str, args: &[&str], extra_env: &str) -> String {
    let exe = std::env::current_exe().unwrap();
    let mut all = vec!["child_helper", "--exact", "--nocapture", "--"];
    all.extend(args);
    let list: Vec<String> = all.iter().map(|a| toml_literal(a)).collect();
    format!(
        "[mcps.demo]\ntransport = \"stdio\"\ncommand = {}\nargs = [{}]\n\
         [mcps.demo.env]\nMAGA_HELPER_MODE = \"{mode}\"\n{extra_env}",
        toml_literal(&exe.to_string_lossy()),
        list.join(", ")
    )
}

/// Runs only when launched by `maga exec` with `MAGA_HELPER_MODE` set; otherwise a no-op test.
#[test]
fn child_helper() {
    let Ok(mode) = std::env::var("MAGA_HELPER_MODE") else {
        return;
    };
    let out = std::env::var("MAGA_HELPER_OUT").unwrap_or_default();
    match mode.as_str() {
        "args" => {
            let args: Vec<String> = std::env::args().skip_while(|a| a != "--").skip(1).collect();
            std::fs::write(&out, args.join("\n")).unwrap();
        }
        "check" => {
            let first = std::env::args().skip_while(|a| a != "--").nth(1);
            let fake = std::env::var("FAKE").ok();
            let ok = first.as_deref() == Some(SECRET) && fake.as_deref() == Some(SECRET);
            std::process::exit(if ok { EXPECTED_EXIT } else { 1 });
        }
        "stdin" => {
            let mut line = String::new();
            std::io::stdin().read_line(&mut line).unwrap();
            std::process::exit(line.trim().parse().unwrap());
        }
        _ => {
            std::fs::write(&out, std::process::id().to_string()).unwrap();
            loop {
                std::thread::sleep(std::time::Duration::from_secs(1));
            }
        }
    }
    std::process::exit(0);
}

fn maga_command(home: &Path, out: &Path) -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_maga"));
    cmd.args(["--mcp-config"])
        .arg(home.join("config/maga/mcp.toml"))
        .args(["exec", "demo"])
        .env("HOME", home)
        .env("USERPROFILE", home)
        .env("XDG_CONFIG_HOME", home.join("config"))
        .env("MAGA_HELPER_OUT", out);
    cmd
}

#[test]
fn awkward_args_reach_the_child_unmodified() {
    let args = [
        "with space",
        "a&b",
        "say \"hi\"",
        "100%",
        "pipe|redirect>",
        "trailing\\",
        "back\\slash",
    ];
    let home = tempfile::TempDir::new().unwrap();
    seed(home.path(), &helper_server("args", &args));
    let out = home.path().join("args.txt");
    let status = maga_command(home.path(), &out).status().unwrap();
    assert_eq!(status.code(), Some(0));
    assert_eq!(std::fs::read_to_string(&out).unwrap(), args.join("\n"));
}

#[test]
fn stdin_is_inherited_by_the_child() {
    use std::io::Write;
    let home = tempfile::TempDir::new().unwrap();
    seed(home.path(), &helper_server("stdin", &[]));
    let mut child = maga_command(home.path(), &home.path().join("unused"))
        .stdin(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(b"42\n").unwrap();
    assert_eq!(child.wait().unwrap().code(), Some(42));
}

#[test]
fn warns_about_values_in_args_without_printing_them() {
    let home = tempfile::TempDir::new().unwrap();
    seed(
        home.path(),
        &helper_server("args", &["--token=${MAGA_EXEC_FAKE}"]),
    );
    let secrets = home.path().join("config/maga/secrets");
    std::fs::create_dir_all(&secrets).unwrap();
    std::fs::write(secrets.join("MAGA_EXEC_FAKE"), SECRET).unwrap();
    let out = maga_command(home.path(), &home.path().join("args.txt"))
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("args[3]") || stderr.contains("args["),
        "{stderr}"
    );
    assert!(stderr.contains("demo"), "{stderr}");
    assert!(!stderr.contains(SECRET), "value leaked");
    assert!(!String::from_utf8_lossy(&out.stdout).contains(SECRET));
}

#[cfg(windows)]
mod windows_only {
    use super::*;

    #[test]
    fn cmd_shim_in_a_path_with_spaces_runs_with_its_args() {
        let home = tempfile::TempDir::new().unwrap();
        let dir = home.path().join("with space");
        std::fs::create_dir(&dir).unwrap();
        let script = dir.join("shim.cmd");
        std::fs::write(
            &script,
            "@echo off\r\nif \"%~1\"==\"a b\" exit /b 9\r\nexit /b 1\r\n",
        )
        .unwrap();
        seed(
            home.path(),
            &format!(
                "[mcps.demo]\ntransport = \"stdio\"\ncommand = {}\nargs = [\"a b\"]\n",
                toml_literal(&script.to_string_lossy())
            ),
        );
        assert_eq!(maga_exec(home.path(), "demo").status.code(), Some(9));
    }

    fn cmd_shim_server(home: &Path, args: &[&str]) {
        let script = home.join("shim.cmd");
        std::fs::write(&script, "@echo off\r\nexit /b 9\r\n").unwrap();
        let list: Vec<String> = args.iter().map(|a| toml_literal(a)).collect();
        seed(
            home,
            &format!(
                "[mcps.demo]\ntransport = \"stdio\"\ncommand = {}\nargs = [{}]\n",
                toml_literal(&script.to_string_lossy()),
                list.join(", ")
            ),
        );
    }

    #[test]
    fn cmd_metacharacters_in_args_are_not_interpreted() {
        let home = tempfile::TempDir::new().unwrap();
        cmd_shim_server(home.path(), &["x\" & exit /b 5 & \"", "a&b|c>d", "%PATH%"]);
        let out = maga_exec(home.path(), "demo");
        // 9 = the script itself ran to its end; 126 = Rust refused to escape an arg. Never 5.
        let code = out.status.code();
        assert!(code == Some(9) || code == Some(126), "{out:?}");
        assert!(!String::from_utf8_lossy(&out.stderr).contains("exit /b 5"));
    }

    #[test]
    fn unescapable_cmd_arg_fails_by_index_without_leaking() {
        let home = tempfile::TempDir::new().unwrap();
        cmd_shim_server(home.path(), &["ok", "line1\nline2-marker"]);
        let out = maga_exec(home.path(), "demo");
        assert_eq!(out.status.code(), Some(126), "{out:?}");
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(stderr.contains("args[1]"), "{stderr}");
        assert!(!stderr.contains("marker"), "{stderr}");
    }

    fn pid_alive(pid: &str) -> bool {
        let out = Command::new("tasklist")
            .args(["/FI", &format!("PID eq {pid}"), "/NH", "/FO", "CSV"])
            .output()
            .unwrap();
        String::from_utf8_lossy(&out.stdout).contains(&format!("\"{pid}\""))
    }

    #[test]
    fn killing_maga_kills_the_server() {
        use std::time::{Duration, Instant};
        let home = tempfile::TempDir::new().unwrap();
        seed(home.path(), &helper_server("sleep", &[]));
        let pid_file = home.path().join("pid.txt");
        let mut maga = maga_command(home.path(), &pid_file).spawn().unwrap();
        let deadline = Instant::now() + Duration::from_secs(20);
        let pid = loop {
            if let Ok(pid) = std::fs::read_to_string(&pid_file)
                && !pid.is_empty()
            {
                break pid;
            }
            assert!(Instant::now() < deadline, "child never started");
            std::thread::sleep(Duration::from_millis(100));
        };
        assert!(pid_alive(&pid));
        maga.kill().unwrap();
        maga.wait().unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        while pid_alive(&pid) {
            assert!(Instant::now() < deadline, "child outlived maga");
            std::thread::sleep(Duration::from_millis(100));
        }
    }
}
