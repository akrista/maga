//! Shared fixture for the `wiki` and `doctor` integration tests: an isolated HOME/XDG tree, a
//! fake-tools directory used as (or prepended to) PATH, and real git for the vault repos.
#![allow(dead_code)]

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

pub struct Env {
    pub dir: tempfile::TempDir,
}

pub enum PathMode {
    /// Fake tools first, then the real PATH (real git).
    Inherit,
    /// Only the fake tools.
    FakesOnly,
}

/// Writes an executable `name` (a `.cmd` on Windows) into `bin`.
pub fn fake_tool(bin: &Path, name: &str, unix_body: &str, windows_body: &str) {
    let _ = (unix_body, windows_body);
    std::fs::create_dir_all(bin).unwrap();
    #[cfg(windows)]
    let (file, body) = (
        format!("{name}.cmd"),
        format!("@echo off\r\n{windows_body}\r\n"),
    );
    #[cfg(not(windows))]
    let (file, body) = (name.to_string(), format!("#!/bin/sh\n{unix_body}\n"));
    let path = bin.join(file);
    std::fs::write(&path, body).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
}

pub fn version_tool(bin: &Path, name: &str, line: &str) {
    fake_tool(
        bin,
        name,
        &format!("echo \"{line}\""),
        &format!("echo {line}"),
    );
}

impl Env {
    pub fn new() -> Self {
        Self {
            dir: tempfile::tempdir().unwrap(),
        }
    }

    pub fn path(&self, rel: &str) -> PathBuf {
        self.dir.path().join(rel)
    }

    pub fn bin(&self) -> PathBuf {
        self.path("bin")
    }

    pub fn config_dir(&self) -> PathBuf {
        let dir = self.path("maga");
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    pub fn run(&self, mode: PathMode, args: &[&str]) -> Output {
        let cfg = |rel: &str| self.path(rel).to_string_lossy().into_owned();
        let mut dirs = vec![self.bin()];
        if matches!(mode, PathMode::Inherit) {
            dirs.extend(std::env::split_paths(&std::env::var_os("PATH").unwrap()));
        }
        Command::new(env!("CARGO_BIN_EXE_maga"))
            .args([
                "--config",
                &cfg("settings.toml"),
                "--mcp-config",
                &cfg("maga/mcp.toml"),
                "--plugins-config",
                &cfg("plugins.toml"),
                "--skills-config",
                &cfg("maga/skills.toml"),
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
            .env("XDG_CACHE_HOME", self.path("cache"))
            .env("INDEX_PATH", self.path("index.sqlite"))
            .env("FAKE_DIR", self.dir.path())
            .env_remove("MAGA_SKILLS_CMD")
            .env("PATH", std::env::join_paths(dirs).unwrap())
            .current_dir(self.dir.path())
            .output()
            .expect("run maga")
    }
}

pub fn text(out: &Output) -> (String, String) {
    (
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

pub fn git(dir: &Path, args: &[&str]) {
    let out = Command::new("git")
        .current_dir(dir)
        .args([
            "-c",
            "user.name=maga-test",
            "-c",
            "user.email=maga-test@example.invalid",
            "-c",
            "commit.gpgsign=false",
        ])
        .args(args)
        .output()
        .expect("run git");
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
}
