//! Integration tests for `maga wiki ...`: the real binary, real git for the vault repos and a fake
//! `qmd` on PATH that replays canned `collection list` / `status` output and logs every call.

mod common;

use common::{Env, PathMode, fake_tool, git, text, version_tool};
use std::fs;
use std::path::PathBuf;

struct Wiki {
    env: Env,
    vault: PathBuf,
}

impl Wiki {
    /// A vault repo with two notes, a fake qmd that reports it as registered and up to date, and
    /// a wikis.toml entry named `vault`.
    fn new() -> Self {
        let env = Env::new();
        let vault = env.path("vault");
        fs::create_dir_all(vault.join("content/sub")).unwrap();
        fs::write(vault.join("content/a.md"), "a").unwrap();
        fs::write(vault.join("content/sub/b.md"), "b").unwrap();
        git(&vault, &["init", "-b", "main"]);
        git(&vault, &["add", "."]);
        git(&vault, &["commit", "-m", "init"]);
        fake_tool(
            &env.bin(),
            "qmd",
            "echo \"$@\" >> \"$FAKE_DIR/calls.log\"\n\
             case \"$1 $2\" in\n\
               \"collection list\") cat \"$FAKE_DIR/list.txt\";;\n\
               \"status \") cat \"$FAKE_DIR/status.txt\";;\n\
             esac",
            "echo %*>> \"%FAKE_DIR%\\calls.log\"\r\n\
             if \"%1\"==\"collection\" if \"%2\"==\"list\" type \"%FAKE_DIR%\\list.txt\" & exit /b 0\r\n\
             if \"%1\"==\"status\" type \"%FAKE_DIR%\\status.txt\" & exit /b 0",
        );
        let wiki = Self { env, vault };
        wiki.qmd_state(Some(2), 0);
        fs::write(
            wiki.env.config_dir().join("wikis.toml"),
            format!("[wikis.vault]\npath = '{}'\n", wiki.vault.display()),
        )
        .unwrap();
        wiki.touch_index();
        wiki
    }

    /// Canned qmd output: collection registered with `files` indexed (None = not registered).
    fn qmd_state(&self, files: Option<usize>, pending: usize) {
        let list = files.map_or("Collections (0):\n".to_string(), |n| {
            format!(
                "Collections (1):\n\nvault (qmd://vault/)\n  Pattern:  **/*.md\n  Files:    {n}\n  Path:     {}\n",
                self.vault.join("content").display()
            )
        });
        fs::write(self.env.path("list.txt"), list).unwrap();
        fs::write(
            self.env.path("status.txt"),
            format!("Documents\n  Pending:  {pending} need embedding\n"),
        )
        .unwrap();
    }

    /// An index file newer than every note.
    fn touch_index(&self) {
        let index = fs::File::create(self.env.path("index.sqlite")).unwrap();
        index
            .set_modified(std::time::SystemTime::now() + std::time::Duration::from_secs(60))
            .unwrap();
    }

    fn calls(&self) -> String {
        fs::read_to_string(self.env.path("calls.log")).unwrap_or_default()
    }

    fn run(&self, args: &[&str]) -> (Option<i32>, String, String) {
        let out = self.env.run(PathMode::Inherit, args);
        let (o, e) = text(&out);
        (out.status.code(), o, e)
    }
}

#[test]
fn check_is_clean_when_registered_indexed_and_embedded() {
    let w = Wiki::new();
    let (code, out, err) = w.run(&["wiki", "check"]);
    assert_eq!(code, Some(0), "{out}{err}");
    assert!(out.contains("collection 'vault' registered"), "{out}");
    assert!(out.contains("index up to date (2 files)"), "{out}");
    assert!(out.contains("branch main"), "{out}");
    let calls = w.calls();
    assert!(
        !calls.contains("update") && !calls.contains("embed") && !calls.contains("add"),
        "check must be read-only: {calls}"
    );
}

#[test]
fn check_reports_stale_index_and_pending_embeddings() {
    let w = Wiki::new();
    w.qmd_state(Some(1), 3);
    let (code, out, _) = w.run(&["wiki", "check", "vault"]);
    assert_eq!(code, Some(1), "{out}");
    assert!(
        out.contains("index is stale: 2 file(s) on disk, 1 indexed"),
        "{out}"
    );
    assert!(out.contains("3 document(s) need embedding"), "{out}");

    // Same count, but a note changed after the index was written.
    w.qmd_state(Some(2), 0);
    let note = fs::File::options()
        .write(true)
        .open(w.vault.join("content/a.md"))
        .unwrap();
    note.set_modified(std::time::SystemTime::now() + std::time::Duration::from_secs(600))
        .unwrap();
    let (code, out, _) = w.run(&["wiki", "check"]);
    assert_eq!(code, Some(1), "{out}");
    assert!(out.contains("1 changed since the last update"), "{out}");
}

#[test]
fn check_flags_a_collection_pointing_elsewhere_and_sync_refuses_it() {
    let w = Wiki::new();
    fs::write(
        w.env.path("list.txt"),
        "vault (qmd://vault/)\n  Files:    2\n  Path:     /somewhere/else\n",
    )
    .unwrap();
    let (code, out, _) = w.run(&["wiki", "check"]);
    assert_eq!(code, Some(1), "{out}");
    assert!(out.contains("points at /somewhere/else"), "{out}");
    let (code, _, err) = w.run(&["wiki", "sync"]);
    assert_eq!(code, Some(3), "{err}");
    assert!(!w.calls().contains("update"), "{}", w.calls());
}

#[test]
fn sync_registers_the_collection_updates_and_embeds_when_pending() {
    let w = Wiki::new();
    w.qmd_state(None, 2);
    let (code, out, err) = w.run(&["wiki", "sync"]);
    assert_eq!(code, Some(0), "{out}{err}");
    let calls = w.calls();
    assert!(calls.contains("collection add"), "{calls}");
    assert!(calls.contains("--name vault"), "{calls}");
    assert!(calls.contains("update"), "{calls}");
    assert!(calls.contains("embed"), "{calls}");
    let (add, update) = (calls.find("collection add"), calls.find("update"));
    assert!(add < update, "{calls}");
}

#[test]
fn sync_skips_embedding_when_nothing_is_pending_or_embed_is_off() {
    let w = Wiki::new();
    let (code, out, err) = w.run(&["wiki", "sync"]);
    assert_eq!(code, Some(0), "{out}{err}");
    assert!(w.calls().contains("update") && !w.calls().contains("embed"));

    let w = Wiki::new();
    w.qmd_state(Some(2), 5);
    fs::write(
        w.env.config_dir().join("wikis.toml"),
        format!(
            "[wikis.vault]\npath = '{}'\nembed = false\n",
            w.vault.display()
        ),
    )
    .unwrap();
    let (code, _, _) = w.run(&["wiki", "sync"]);
    assert_eq!(code, Some(0));
    assert!(!w.calls().contains("embed"), "{}", w.calls());
}

#[test]
fn check_without_qmd_fails_with_an_install_hint() {
    let w = Wiki::new();
    fs::remove_file(
        w.env
            .bin()
            .join(if cfg!(windows) { "qmd.cmd" } else { "qmd" }),
    )
    .unwrap();
    // No other qmd on this PATH: shadow nothing, just require the report to mention it when absent.
    let out = w.env.run(PathMode::FakesOnly, &["wiki", "check"]);
    let (stdout, _) = text(&out);
    assert_eq!(out.status.code(), Some(1), "{stdout}");
    assert!(stdout.contains("qmd not installed"), "{stdout}");
    assert!(stdout.contains("bun add -g @tobilu/qmd"), "{stdout}");
}

#[test]
fn add_list_and_clone_never_pick_a_location_on_their_own() {
    let env = Env::new();
    let origin = env.path("origin");
    fs::create_dir_all(origin.join("content")).unwrap();
    fs::write(origin.join("content/a.md"), "a").unwrap();
    git(&origin, &["init", "-b", "main"]);
    git(&origin, &["add", "."]);
    git(&origin, &["commit", "-m", "init"]);
    let target = env.path("work/clone");
    let remote = origin.to_string_lossy().into_owned();
    let run = |args: &[&str]| {
        let out = env.run(PathMode::Inherit, args);
        let (o, e) = text(&out);
        (out.status.code(), o, e)
    };

    // Cloning before the wiki is registered, or without a remote, fails and creates nothing.
    assert_eq!(run(&["wiki", "clone", "w"]).0, Some(3));
    let (code, ..) = run(&["wiki", "add", "w", "--path", &target.to_string_lossy()]);
    assert_eq!(code, Some(0));
    assert_eq!(run(&["wiki", "clone", "w"]).0, Some(3));
    assert!(!target.exists());

    let (code, ..) = run(&[
        "wiki",
        "add",
        "w2",
        "--path",
        &target.to_string_lossy(),
        "--remote",
        &remote,
        "--no-embed",
    ]);
    assert_eq!(code, Some(0));
    assert_eq!(
        run(&["wiki", "add", "w2", "--path", "x"]).0,
        Some(3),
        "duplicate"
    );
    let (_, list, _) = run(&["wiki", "list"]);
    assert!(
        list.contains("w2") && list.contains("[collection w2, remote"),
        "{list}"
    );
    let toml = fs::read_to_string(env.config_dir().join("wikis.toml")).unwrap();
    assert!(toml.contains("embed = false"), "{toml}");

    let (code, out, err) = run(&["wiki", "clone", "w2"]);
    assert_eq!(code, Some(0), "{out}{err}");
    assert!(target.join("content/a.md").exists());
    // Second clone refuses the now non-empty target.
    assert_eq!(run(&["wiki", "clone", "w2"]).0, Some(3));
}

#[test]
fn check_reports_behind_and_sync_pull_fast_forwards_only_a_clean_tree() {
    let env = Env::new();
    version_tool(&env.bin(), "qmd", "qmd 1.0.0");
    fake_tool(
        &env.bin(),
        "qmd",
        "echo \"$@\" >> \"$FAKE_DIR/calls.log\"\n\
         case \"$1 $2\" in \"collection list\") cat \"$FAKE_DIR/list.txt\";; esac",
        "echo %*>> \"%FAKE_DIR%\\calls.log\"\r\n\
         if \"%1\"==\"collection\" if \"%2\"==\"list\" type \"%FAKE_DIR%\\list.txt\" & exit /b 0",
    );
    let origin = env.path("origin");
    fs::create_dir_all(origin.join("content")).unwrap();
    fs::write(origin.join("content/a.md"), "a").unwrap();
    git(&origin, &["init", "-b", "main"]);
    git(&origin, &["add", "."]);
    git(&origin, &["commit", "-m", "one"]);
    let clone = env.path("clone");
    git(
        env.dir.path(),
        &["clone", &origin.to_string_lossy(), &clone.to_string_lossy()],
    );
    fs::write(env.path("list.txt"), "").unwrap();
    fs::write(
        env.config_dir().join("wikis.toml"),
        format!("[wikis.w]\npath = '{}'\nembed = false\n", clone.display()),
    )
    .unwrap();

    fs::write(origin.join("content/new.md"), "n").unwrap();
    git(&origin, &["add", "."]);
    git(&origin, &["commit", "-m", "two"]);
    git(&clone, &["fetch"]);

    let run = |args: &[&str]| {
        let out = env.run(PathMode::Inherit, args);
        let (o, e) = text(&out);
        (out.status.code(), o, e)
    };
    let (code, out, _) = run(&["wiki", "check", "w"]);
    assert_eq!(code, Some(1), "{out}");
    assert!(out.contains("behind upstream by 1"), "{out}");

    // Dirty tree: the pull is skipped, never forced.
    fs::write(clone.join("content/a.md"), "edited").unwrap();
    let (code, out, err) = run(&["wiki", "sync", "w", "--pull"]);
    assert_eq!(code, Some(0), "{out}{err}");
    assert!(out.contains("pull skipped"), "{out}");
    assert!(!clone.join("content/new.md").exists());

    git(&clone, &["checkout", "--", "."]);
    let (code, out, err) = run(&["wiki", "sync", "w", "--pull"]);
    assert_eq!(code, Some(0), "{out}{err}");
    assert!(out.contains("ran: git pull --ff-only"), "{out}");
    assert!(clone.join("content/new.md").exists());
}

/// An origin repo on `main` (`doc.md` = `v1`) and a fake qmd that knows `collection show` and
/// `collection exclude`, remembering the exclusion in `$FAKE_DIR/excluded`.
fn reference_env() -> (Env, PathBuf) {
    let env = Env::new();
    let origin = env.path("origin");
    fs::create_dir_all(&origin).unwrap();
    fs::write(origin.join("doc.md"), "v1").unwrap();
    git(&origin, &["init", "-b", "main"]);
    git(&origin, &["add", "."]);
    git(&origin, &["commit", "-m", "v1"]);
    fake_tool(
        &env.bin(),
        "qmd",
        "echo \"$@\" >> \"$FAKE_DIR/calls.log\"\n\
         case \"$1 $2\" in\n\
           \"collection list\") echo 'Collections (0):';;\n\
           \"collection show\") if [ -f \"$FAKE_DIR/excluded\" ]; then echo '  Include:  no'; else echo '  Include:  yes (default)'; fi;;\n\
           \"collection exclude\") touch \"$FAKE_DIR/excluded\";;\n\
           \"status \") echo '  Pending:  0 need embedding';;\n\
         esac",
        "echo %*>> \"%FAKE_DIR%\\calls.log\"\r\n\
         if \"%1\"==\"collection\" if \"%2\"==\"list\" echo Collections (0): & exit /b 0\r\n\
         if \"%1\"==\"collection\" if \"%2\"==\"show\" goto show\r\n\
         if \"%1\"==\"collection\" if \"%2\"==\"exclude\" echo.>\"%FAKE_DIR%\\excluded\" & exit /b 0\r\n\
         if \"%1\"==\"status\" echo   Pending:  0 need embedding & exit /b 0\r\n\
         exit /b 0\r\n\
         :show\r\n\
         if exist \"%FAKE_DIR%\\excluded\" (echo   Include:  no) else (echo   Include:  yes)\r\n\
         exit /b 0",
    );
    (env, origin)
}

#[test]
fn a_reference_repository_is_cloned_updated_and_kept_out_of_default_queries() {
    let (env, origin) = reference_env();
    let remote = origin.to_string_lossy().into_owned();
    let run = |args: &[&str]| {
        let out = env.run(PathMode::Inherit, args);
        let (o, e) = text(&out);
        (out.status.code(), o, e)
    };
    let (code, out, err) = run(&[
        "wiki",
        "add",
        "docs",
        "--remote",
        &remote,
        "--branch",
        "main",
        "--description",
        "Docs",
    ]);
    assert_eq!(code, Some(0), "{out}{err}");
    let clone = env.path(".local/share/maga/refs/docs");
    let calls = || fs::read_to_string(env.path("calls.log")).unwrap_or_default();

    let (code, out, err) = run(&["wiki", "sync", "docs"]);
    assert_ne!(code, Some(3), "{out}{err}");
    assert_eq!(fs::read_to_string(clone.join("doc.md")).unwrap(), "v1");
    let c = calls();
    assert!(c.contains("collection add"), "{c}");
    assert!(c.contains("--name docs"), "{c}");
    assert!(c.contains("collection exclude docs"), "{c}");

    // The remote's history is rewritten: the next sync follows it. Excluding is not repeated.
    fs::write(origin.join("doc.md"), "v2").unwrap();
    git(&origin, &["commit", "-a", "--amend", "-m", "v2"]);
    let (code, out, err) = run(&["wiki", "sync", "docs"]);
    assert_ne!(code, Some(3), "{out}{err}");
    assert_eq!(fs::read_to_string(clone.join("doc.md")).unwrap(), "v2");
    assert_eq!(
        calls().matches("collection exclude").count(),
        1,
        "{}",
        calls()
    );

    // A clone on another branch than the pinned one is reported, and sync switches it back.
    git(&clone, &["checkout", "-b", "other"]);
    let (_, out, _) = run(&["wiki", "check", "docs"]);
    assert!(
        out.contains("on branch 'other', wikis.toml wants 'main'"),
        "{out}"
    );
    let (code, out, err) = run(&["wiki", "sync", "docs"]);
    assert_ne!(code, Some(3), "{out}{err}");
    assert!(out.contains("Switched to branch 'main'"), "{out}");
    assert!(!out.contains("wants 'main'"), "{out}");

    let (_, list, _) = run(&["wiki", "list"]);
    assert!(list.contains("reference"), "{list}");
}

#[test]
fn refs_toml_is_imported_into_wikis_toml_by_any_wiki_command() {
    let (env, origin) = reference_env();
    fs::write(
        env.config_dir().join("refs.toml"),
        format!(
            "[refs.docs]\nurl = '{}'\nbranch = 'main'\ndescription = 'Docs'\n",
            origin.display()
        ),
    )
    .unwrap();
    let out = env.run(PathMode::Inherit, &["wiki", "list"]);
    let (o, e) = text(&out);
    assert_eq!(out.status.code(), Some(0), "{o}{e}");
    assert!(o.contains("docs") && o.contains("reference"), "{o}");
    assert!(!env.config_dir().join("refs.toml").exists());
    assert!(env.config_dir().join("refs.toml.bak").exists());
    let toml = fs::read_to_string(env.config_dir().join("wikis.toml")).unwrap();
    assert!(
        toml.contains("[wikis.docs]") && !toml.contains("path"),
        "{toml}"
    );
    // The clone location is the former refs cache, so existing clones keep working.
    let out = env.run(PathMode::Inherit, &["wiki", "sync", "docs"]);
    assert_ne!(out.status.code(), Some(3), "{:?}", text(&out));
    assert!(env.path(".local/share/maga/refs/docs/doc.md").is_file());
}
