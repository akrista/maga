//! Integration tests for `maga project ...`: the real binary in a temp git repository, a fake
//! `skills` CLI (`MAGA_SKILLS_CMD`) and an isolated global config. The user's real harness
//! configs are never touched: every path is overridden into the temp dir.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

#[cfg(windows)]
const FAKE: &str = "@echo off\r\n\
    echo %*>> \"%FAKE_DIR%\\calls.log\"\r\n\
    if \"%1\"==\"ls\" if \"%3\"==\"-g\" echo [] & exit /b 0\r\n\
    if \"%1\"==\"ls\" type \"%FAKE_DIR%\\ls_project.json\" & exit /b 0\r\n\
    exit /b 0\r\n";

#[cfg(not(windows))]
const FAKE: &str = "#!/bin/sh\n\
    echo \"$@\" >> \"$FAKE_DIR/calls.log\"\n\
    case \"$1\" in\n\
      ls) if [ \"$3\" = \"-g\" ]; then echo '[]'; else cat \"$FAKE_DIR/ls_project.json\"; fi;;\n\
    esac\n";

const REGISTRY: &str = "[mcps.docs]\ntransport = \"http\"\nurl = \"https://docs.example/mcp\"\n\
    [mcps.db]\ntransport = \"stdio\"\ncommand = \"db-mcp\"\n[mcps.db.env]\nDB_TOKEN = \"${DB_TOKEN}\"\n\
    [mcps.other]\ntransport = \"stdio\"\ncommand = \"other-mcp\"\n";

const ALL_AGENTS: &str =
    r#"["Antigravity","Claude Code","GitHub Copilot","Grok Build","OpenCode"]"#;

const PROJECT: &str = "[mcps]\ninclude = [\"docs\", \"db\"]\n\
    [[skills]]\nsource = \"o/r\"\nnames = [\"a\"]\nref = \"abc\"\n";

struct Fixture {
    dir: tempfile::TempDir,
}

impl Fixture {
    /// `project`: contents of `.maga/project.toml`; `installed`: project skills the fake reports.
    fn new(project: Option<&str>, installed: bool) -> Self {
        let dir = tempfile::tempdir().expect("tempdir");
        let f = Self { dir };
        let repo = f.repo();
        std::fs::create_dir_all(repo.join("sub")).unwrap();
        git(&repo, &["init", "-q"]);
        std::fs::write(f.path("mcp.toml"), REGISTRY).unwrap();
        let ls = if installed {
            format!(
                r#"[{{"name":"a","path":"/p","scope":"project","agents":{ALL_AGENTS},"source":"o/r"}}]"#
            )
        } else {
            "[]".to_string()
        };
        std::fs::write(f.path("ls_project.json"), ls).unwrap();
        if let Some(p) = project {
            std::fs::create_dir_all(repo.join(".maga")).unwrap();
            std::fs::write(repo.join(".maga/project.toml"), p).unwrap();
        }
        let fake = f.path(if cfg!(windows) { "fake.cmd" } else { "fake.sh" });
        std::fs::write(fake, FAKE).unwrap();
        f
    }

    fn path(&self, rel: &str) -> PathBuf {
        self.dir.path().join(rel)
    }

    fn repo(&self) -> PathBuf {
        self.path("repo")
    }

    fn read(&self, rel: &str) -> String {
        std::fs::read_to_string(self.repo().join(rel)).unwrap_or_default()
    }

    fn run(&self, args: &[&str]) -> Output {
        let fake = self.path(if cfg!(windows) { "fake.cmd" } else { "fake.sh" });
        let launcher = if cfg!(windows) {
            fake.to_string_lossy().into_owned()
        } else {
            format!("sh {}", fake.display())
        };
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
            .env("USERPROFILE", self.dir.path())
            .env("XDG_CONFIG_HOME", self.dir.path())
            .env("FAKE_DIR", self.dir.path())
            .env("MAGA_SKILLS_CMD", launcher)
            .current_dir(self.repo().join("sub"))
            .output()
            .expect("run maga")
    }

    fn calls(&self) -> String {
        std::fs::read_to_string(self.path("calls.log")).unwrap_or_default()
    }
}

fn git(dir: &Path, args: &[&str]) {
    let status = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .status()
        .expect("git");
    assert!(status.success(), "git {args:?}");
}

fn out(o: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&o.stdout),
        String::from_utf8_lossy(&o.stderr)
    )
}

#[test]
fn check_reports_drift_without_writing_and_works_from_a_subfolder() {
    let f = Fixture::new(Some(PROJECT), false);
    let o = f.run(&["project", "check"]);
    let text = out(&o);
    assert_eq!(o.status.code(), Some(1), "{text}");
    assert!(
        text.contains("mcp claude (.mcp.json): missing db, docs"),
        "{text}"
    );
    assert!(text.contains("missing: o/r:a"), "{text}");
    assert!(!f.repo().join(".mcp.json").exists());
    assert!(!f.repo().join(".gitignore").exists());
    let calls = f.calls();
    assert!(!calls.contains("add"), "{calls}");
}

#[test]
fn sync_writes_references_only_ignores_them_and_converges() {
    let f = Fixture::new(Some(PROJECT), false);
    let o = f.run(&["project", "sync"]);
    let text = out(&o);
    assert!(text.contains("wrote claude"), "{text}");

    // Claude: plain server verbatim, secret-referencing server as a `maga exec` stub.
    let claude: serde_json::Value = serde_json::from_str(&f.read(".mcp.json")).unwrap();
    assert_eq!(
        claude["mcpServers"]["docs"]["url"],
        "https://docs.example/mcp"
    );
    assert_eq!(
        claude["mcpServers"]["db"]["args"],
        serde_json::json!(["exec", "db"])
    );
    assert!(claude["mcpServers"]["db"].get("env").is_none());
    // Every other harness gets its own file and schema.
    let copilot: serde_json::Value = serde_json::from_str(&f.read(".github/mcp.json")).unwrap();
    assert_eq!(
        copilot["mcpServers"]["db"]["args"],
        serde_json::json!(["exec", "db"])
    );
    let agy: serde_json::Value = serde_json::from_str(&f.read(".agents/mcp_config.json")).unwrap();
    assert_eq!(agy["mcpServers"]["docs"]["url"], "https://docs.example/mcp");
    let opencode: serde_json::Value = serde_json::from_str(&f.read("opencode.json")).unwrap();
    assert_eq!(opencode["mcp"]["docs"]["type"], "remote");
    assert_eq!(opencode["mcp"]["db"]["command"][1], "exec");
    let grok = f.read(".grok/config.toml");
    assert!(
        grok.contains("[mcp_servers.db]") && grok.contains("exec"),
        "{grok}"
    );
    assert!(
        !grok.contains("other"),
        "servers outside the project are not written"
    );
    for file in [
        ".mcp.json",
        ".github/mcp.json",
        "opencode.json",
        ".grok/config.toml",
    ] {
        assert!(
            !f.read(file).contains("DB_TOKEN"),
            "{file} must hold no secret reference"
        );
    }

    // Generated files are ignored (never committed); project.toml stays committable.
    let ignore = f.read(".gitignore");
    for entry in [
        "/.mcp.json",
        "/.github/mcp.json",
        "/.agents/mcp_config.json",
        "/opencode.json",
    ] {
        assert!(ignore.contains(entry), "{ignore}");
    }
    assert!(!ignore.contains("project.toml"), "{ignore}");

    // Project scope: no `-g`, pinned ref, only the project's harnesses.
    let calls = f.calls();
    assert!(
        calls.contains("add o/r#abc -y -s a -a antigravity -a claude-code -a github-copilot"),
        "{calls}"
    );
    assert!(
        calls
            .lines()
            .filter(|l| l.starts_with("add"))
            .all(|l| !l.contains(" -g")),
        "{calls}"
    );

    // Converged (the fake now reports the skill installed) and idempotent.
    std::fs::write(
        f.path("ls_project.json"),
        format!(
            r#"[{{"name":"a","path":"/p","scope":"project","agents":{ALL_AGENTS},"source":"o/r"}}]"#
        ),
    )
    .unwrap();
    let before = f.read(".mcp.json");
    let o = f.run(&["project", "check"]);
    assert_eq!(o.status.code(), Some(0), "{}", out(&o));
    f.run(&["project", "sync"]);
    assert_eq!(before, f.read(".mcp.json"));
}

#[test]
fn sync_keeps_foreign_entries_removes_only_stale_maga_ones_and_respects_opt_outs() {
    let f = Fixture::new(
        Some("[mcps]\ninclude = [\"docs\"]\n[harnesses]\ngrok = false\nopencode = false\n"),
        true,
    );
    std::fs::write(
        f.repo().join(".mcp.json"),
        r#"{"mcpServers":{"mine":{"command":"my-tool"},"db":{"command":"/old/maga","args":["exec","db"]},"docs":{"type":"http","url":"https://old","oauth":true}}}"#,
    )
    .unwrap();
    let o = f.run(&["project", "sync"]);
    assert!(out(&o).contains("wrote claude"), "{}", out(&o));
    let claude: serde_json::Value = serde_json::from_str(&f.read(".mcp.json")).unwrap();
    let servers = &claude["mcpServers"];
    assert_eq!(servers["mine"]["command"], "my-tool", "foreign entry kept");
    assert!(servers.get("db").is_none(), "stale maga stub removed");
    assert_eq!(servers["docs"]["url"], "https://docs.example/mcp");
    assert_eq!(
        servers["docs"]["oauth"], true,
        "user keys on owned entries kept"
    );
    assert!(
        !f.repo().join(".grok").exists(),
        "opted-out harness untouched"
    );
    assert!(
        !f.repo().join("opencode.json").exists(),
        "opted-out harness untouched"
    );
}

#[test]
fn tracked_generated_files_are_not_gitignored() {
    let f = Fixture::new(
        Some("[mcps]\ninclude = [\"docs\"]\n[harnesses]\ngrok = false\n"),
        true,
    );
    std::fs::write(f.repo().join("opencode.json"), r#"{"theme":"x"}"#).unwrap();
    git(&f.repo(), &["add", "opencode.json"]);
    let o = f.run(&["project", "sync"]);
    assert!(
        !f.read(".gitignore").contains("opencode.json"),
        "{}",
        out(&o)
    );
    assert!(f.read("opencode.json").contains("\"theme\""));
    assert!(out(&o).contains("tracked by git"), "{}", out(&o));
}

#[test]
fn init_scaffolds_from_installed_skills_and_existing_files_then_refuses_to_overwrite() {
    let f = Fixture::new(None, true);
    std::fs::write(
        f.repo().join(".mcp.json"),
        r#"{"mcpServers":{"docs":{"url":"x"},"mine":{"command":"c"}}}"#,
    )
    .unwrap();
    let o = f.run(&["project", "init", "--profile", "nope"]);
    assert_eq!(o.status.code(), Some(3), "{}", out(&o));
    let o = f.run(&["project", "init"]);
    assert_eq!(o.status.code(), Some(0), "{}", out(&o));
    let written = f.read(".maga/project.toml");
    assert!(written.contains("include = [\"docs\"]"), "{written}");
    assert!(
        written.contains("source = \"o/r\"") && written.contains("names = [\"a\"]"),
        "{written}"
    );
    assert_eq!(f.run(&["project", "init"]).status.code(), Some(3));
    assert_eq!(
        f.run(&["project", "init", "--force"]).status.code(),
        Some(0)
    );
}

#[test]
fn add_installs_records_and_saves_to_the_catalog_only_when_asked() {
    let project = "# keep me\n[mcps]\ninclude = [\"docs\"] # and me\n";
    let f = Fixture::new(Some(project), false);
    // Not a terminal and no flag: nothing goes to the catalog.
    let o = f.run(&["project", "add", "o/r@a#v1"]);
    assert_eq!(o.status.code(), Some(0), "{}", out(&o));
    assert!(f.calls().contains("add o/r#v1 -y -s a -a"), "{}", f.calls());
    assert!(!f.calls().contains(" -g"), "{}", f.calls());
    let written = f.read(".maga/project.toml");
    assert!(written.starts_with(project), "{written}");
    assert!(
        written.ends_with("[[skills]]\nsource = \"o/r\"\nnames = [\"a\"]\nref = \"v1\"\n"),
        "{written}"
    );
    assert!(!f.path("skills.toml").exists());

    std::fs::write(f.path("skills.toml"), "# mine\n").unwrap();
    let o = f.run(&["project", "add", "o/r@a#v1", "--save"]);
    assert_eq!(o.status.code(), Some(0), "{}", out(&o));
    assert_eq!(f.read(".maga/project.toml"), written, "not recorded twice");
    let catalog = std::fs::read_to_string(f.path("skills.toml")).unwrap();
    assert!(
        catalog.starts_with("# mine\n") && catalog.ends_with("global = false\n"),
        "{catalog}"
    );
}

#[test]
fn missing_or_invalid_project_file_exits_3() {
    let none = Fixture::new(None, false);
    let o = none.run(&["project", "check"]);
    assert_eq!(o.status.code(), Some(3));
    assert!(out(&o).contains("project.toml"), "{}", out(&o));
    let bad = Fixture::new(Some("[mcps]\ninclude = [\"ghost\"]\n"), false);
    let o = bad.run(&["project", "sync"]);
    assert_eq!(o.status.code(), Some(3));
    assert!(
        out(&o).contains("not in the global registry"),
        "{}",
        out(&o)
    );
    assert!(!bad.repo().join(".mcp.json").exists());
}

#[test]
fn without_a_terminal_definitions_are_reported_and_the_rest_still_syncs() {
    let project = "[mcps]\ninclude = [\"docs\", \"tracker\"]\n\
        [servers.tracker]\ntransport = \"stdio\"\ncommand = \"tracker-mcp\"\n";
    let f = Fixture::new(Some(project), false);
    std::fs::write(f.repo().join(".maga/project.local.toml"), "").unwrap();
    std::fs::write(
        f.repo().join(".gitignore"),
        "# maga: generated MCP configs (references only, never committed)\n/old\n",
    )
    .unwrap();

    let o = f.run(&["project", "sync"]);
    let text = out(&o);
    assert_eq!(o.status.code(), Some(1), "{text}");
    assert!(text.contains("tracker: defined in project.toml"), "{text}");
    assert_eq!(
        std::fs::read_to_string(f.path("mcp.toml")).unwrap(),
        REGISTRY
    );
    let written = f.read(".mcp.json");
    assert!(written.contains("docs") && !written.contains("tracker"));
    let ignore = f.read(".gitignore");
    assert!(ignore.contains("/.maga/project.local.toml"), "{ignore}");
    assert_eq!(ignore.matches("# maga:").count(), 1, "{ignore}");
}
