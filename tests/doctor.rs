//! Integration tests for `maga doctor`: PATH contains only fake tools, so presence and absence
//! are fully controlled.

mod common;

use common::{Env, PathMode, text, version_tool};
use std::fs;

fn doctor(env: &Env) -> (Option<i32>, String) {
    let out = env.run(PathMode::FakesOnly, &["doctor"]);
    let (stdout, stderr) = text(&out);
    (out.status.code(), format!("{stdout}{stderr}"))
}

#[test]
fn reports_versions_and_missing_required_mcp_commands() {
    let env = Env::new();
    version_tool(&env.bin(), "git", "git version 2.45.1");
    version_tool(&env.bin(), "node", "v22.1.0");
    version_tool(&env.bin(), "npx", "10.2.0");
    version_tool(&env.bin(), "fakesrv", "1.0");
    fs::write(
        env.config_dir().join("mcp.toml"),
        "[mcps.ok]\ntransport = \"stdio\"\ncommand = \"fakesrv\"\n\n\
         [mcps.wrapped]\ntransport = \"stdio\"\ncommand = \"cmd\"\nargs = [\"/c\", \"fakesrv\"]\n\n\
         [mcps.ghost]\ntransport = \"stdio\"\ncommand = \"ghost-cmd\"\n\n\
         [mcps.off]\nenabled = false\ntransport = \"stdio\"\ncommand = \"off-cmd\"\n\n\
         [mcps.remote]\ntransport = \"http\"\nurl = \"https://example.invalid/mcp\"\n",
    )
    .unwrap();
    let (code, out) = doctor(&env);
    assert_eq!(code, Some(1), "{out}");
    assert!(out.contains("2.45.1"), "{out}");
    assert!(out.contains("via `npx -y skills`"), "{out}");
    assert!(
        out.contains("mcp:ok") && out.contains("mcp:wrapped"),
        "{out}"
    );
    assert!(out.contains("`ghost-cmd` not found"), "{out}");
    assert!(
        !out.contains("off-cmd") && !out.contains("mcp:remote"),
        "{out}"
    );
    let install = out.lines().find(|l| l.contains("Install:")).expect(&out);
    assert!(install.contains("install `ghost-cmd`"), "{install}");
    assert!(
        install.contains("@tobilu/qmd"),
        "optional tools are suggested too: {install}"
    );
}

#[test]
fn feature_requirements_decide_the_exit_code() {
    let env = Env::new();
    version_tool(&env.bin(), "git", "git version 2.45.1");
    // Nothing optional is required yet: qmd, pandoc, defuddle, bun and node are all absent.
    let (code, out) = doctor(&env);
    assert_eq!(code, Some(0), "{out}");
    assert!(out.contains("optional"), "{out}");

    // A registered wiki makes qmd required.
    fs::write(
        env.config_dir().join("wikis.toml"),
        "[wikis.w]\npath = \"/nowhere\"\n",
    )
    .unwrap();
    let (code, out) = doctor(&env);
    assert_eq!(code, Some(1), "{out}");
    assert!(out.contains("wikis (1)"), "{out}");
    version_tool(&env.bin(), "qmd", "qmd 1.2.3");
    assert_eq!(doctor(&env).0, Some(0));

    // skills.toml makes the skills CLI (bun or npx) required.
    fs::write(env.config_dir().join("skills.toml"), "").unwrap();
    let (code, out) = doctor(&env);
    assert_eq!(code, Some(1), "{out}");
    assert!(out.contains("needed by skills.toml"), "{out}");
    version_tool(&env.bin(), "bunx", "1.1.0");
    let (code, out) = doctor(&env);
    assert_eq!(code, Some(0), "{out}");
    assert!(out.contains("via `bunx skills`"), "{out}");
}
