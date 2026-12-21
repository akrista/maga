//! Integration tests for `maga skills ...`: the real binary against a fake `skills` CLI
//! (`MAGA_SKILLS_CMD`) that replays canned output and logs every invocation.

use std::process::{Command, Output};

#[cfg(windows)]
const FAKE: &str = "@echo off\r\n\
    echo %*>> \"%FAKE_DIR%\\calls.log\"\r\n\
    if \"%1\"==\"ls\" if \"%3\"==\"-g\" type \"%FAKE_DIR%\\ls.json\" & exit /b 0\r\n\
    if \"%1\"==\"ls\" echo [] & exit /b 0\r\n\
    if \"%1\"==\"check\" type \"%FAKE_DIR%\\check.txt\" & exit /b 1\r\n\
    exit /b 0\r\n";

#[cfg(not(windows))]
const FAKE: &str = "#!/bin/sh\n\
    echo \"$@\" >> \"$FAKE_DIR/calls.log\"\n\
    case \"$1\" in\n\
      ls) if [ \"$3\" = \"-g\" ]; then cat \"$FAKE_DIR/ls.json\"; else echo '[]'; fi;;\n\
      check) cat \"$FAKE_DIR/check.txt\"; exit 1;;\n\
    esac\n";

const INSTALLED: &str = r#"[
  {"name":"rockery-wiki","path":"/p","scope":"global","agents":["Claude Code"],"source":"akrista/rockery"},
  {"name":"loner","path":"/q","scope":"global","agents":["Claude Code"],"source":"x/y"}
]"#;

const BUCKET: &str = "[[skills]]\n\
    source = \"akrista/rockery\"\n\
    names = [\"rockery-wiki\", \"rockery-topic\"]\n\
    harnesses = [\"claude\", \"grok\"]\n";

struct Fixture {
    dir: tempfile::TempDir,
}

impl Fixture {
    fn new(bucket: Option<&str>) -> Self {
        let dir = tempfile::tempdir().expect("tempdir");
        let p = dir.path();
        std::fs::write(p.join("ls.json"), INSTALLED).unwrap();
        std::fs::write(
            p.join("check.txt"),
            "\u{2191} rockery-wiki has an update\n\n1 skill(s) can be updated\n",
        )
        .unwrap();
        if let Some(b) = bucket {
            std::fs::write(p.join("skills.toml"), b).unwrap();
        }
        let fake = p.join(if cfg!(windows) { "fake.cmd" } else { "fake.sh" });
        std::fs::write(&fake, FAKE).unwrap();
        Self { dir }
    }

    fn path(&self, rel: &str) -> std::path::PathBuf {
        self.dir.path().join(rel)
    }

    fn run(&self, launcher: Option<&str>, args: &[&str]) -> Output {
        let fake = self.path(if cfg!(windows) { "fake.cmd" } else { "fake.sh" });
        let launcher = launcher.map(String::from).unwrap_or_else(|| {
            if cfg!(windows) {
                fake.to_string_lossy().into_owned()
            } else {
                format!("sh {}", fake.display())
            }
        });
        let cfg = |rel: &str| self.path(rel).to_string_lossy().into_owned();
        Command::new(env!("CARGO_BIN_EXE_maga"))
            .args([
                "--config",
                &cfg("settings.toml"),
                "--mcp-config",
                &cfg("mcp.toml"),
                "--plugins-config",
                &cfg("plugins.toml"),
                "--skills-config",
                &cfg("skills.toml"),
                "--agy-config",
                &cfg("agy.json"),
                "--claude-config",
                &cfg("claude.json"),
                "--copilot-config",
                &cfg("copilot.json"),
                "--grok-config",
                &cfg("grok.toml"),
                "--opencode-config",
                &cfg("opencode.json"),
            ])
            .args(args)
            .env("HOME", self.dir.path())
            .env("XDG_CONFIG_HOME", self.dir.path())
            .env("FAKE_DIR", self.dir.path())
            .env("MAGA_SKILLS_CMD", launcher)
            .current_dir(self.dir.path())
            .output()
            .expect("run maga")
    }

    fn calls(&self) -> String {
        std::fs::read_to_string(self.path("calls.log")).unwrap_or_default()
    }
}

fn text(out: &Output) -> (String, String) {
    (
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

#[test]
fn check_reports_missing_unlinked_and_outdated_without_writing() {
    let f = Fixture::new(Some(BUCKET));
    let out = f.run(None, &["skills", "check"]);
    let (stdout, _) = text(&out);
    assert_eq!(out.status.code(), Some(1), "{stdout}");
    assert!(
        stdout.contains("missing: akrista/rockery:rockery-topic"),
        "{stdout}"
    );
    assert!(stdout.contains("rockery-wiki@grok"), "{stdout}");
    assert!(stdout.contains("outdated: rockery-wiki"), "{stdout}");
    assert!(stdout.contains("unmanaged (ignored): loner"), "{stdout}");
    let calls = f.calls();
    assert!(
        !calls.contains("add") && !calls.contains("remove"),
        "{calls}"
    );
    // `sync --check` is the same read-only report.
    assert_eq!(
        f.run(None, &["skills", "sync", "--check"]).status.code(),
        Some(1)
    );
}

#[test]
fn sync_installs_with_the_cli_and_update_runs_first() {
    let f = Fixture::new(Some(BUCKET));
    let out = f.run(None, &["skills", "sync", "--update"]);
    let (stdout, _) = text(&out);
    let calls = f.calls();
    let update = calls.find("update rockery-wiki -g -y").expect(&calls);
    let add = calls
        .find("add akrista/rockery -g -y -s rockery-wiki -s rockery-topic -a claude-code")
        .expect(&calls);
    assert!(update < add, "{calls}");
    assert!(calls.contains("-a grok"), "{calls}");
    assert!(
        stdout.contains("ran: skills add akrista/rockery"),
        "{stdout}"
    );
    assert!(
        !calls.contains("remove"),
        "never removes unmanaged skills: {calls}"
    );
}

#[test]
fn converged_bucket_exits_zero() {
    let f = Fixture::new(Some(
        "[[skills]]\nsource = \"akrista/rockery\"\nnames = [\"rockery-wiki\"]\nharnesses = [\"claude\"]\nref = \"abc123\"\n",
    ));
    let out = f.run(None, &["skills", "check"]);
    assert_eq!(out.status.code(), Some(0), "{:?}", text(&out));
}

#[test]
fn errors_are_clear_and_exit_3() {
    let no_file = Fixture::new(None);
    let out = no_file.run(None, &["skills", "check"]);
    assert_eq!(out.status.code(), Some(3));
    assert!(text(&out).1.contains("skills.toml"), "{:?}", text(&out));

    let bad = Fixture::new(Some("[[skills]]\nsource = \"https://evil/x\"\n"));
    let out = bad.run(None, &["skills", "check"]);
    assert_eq!(out.status.code(), Some(3));
    assert!(text(&out).1.contains("invalid source"), "{:?}", text(&out));

    let no_cli = Fixture::new(Some(BUCKET));
    let out = no_cli.run(Some("maga-no-such-launcher"), &["skills", "check"]);
    assert_eq!(out.status.code(), Some(3));
    assert!(text(&out).1.contains("Could not run"), "{:?}", text(&out));
}
