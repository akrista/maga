pub mod app;
pub mod domain;
pub mod event;
pub mod fx;
pub mod keybind;
pub mod mascot;
pub mod screens;
pub mod serve;
pub mod theme;
pub mod ui;

use crate::app::App;
use crate::domain::storage::{LoadedConfigs, StoragePaths};
use crate::theme::Theme;
use clap::{Parser, Subcommand};
use crossterm::cursor::Show;
use crossterm::terminal::{
    EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode, size,
};
use ratatui::Terminal;
use ratatui::backend::CrosstermBackend;
use std::io::{self, IsTerminal};
use std::path::PathBuf;

/// Unified TUI manager for global MCP servers across Antigravity, Claude Code, Copilot, Grok, and OpenCode.
#[derive(Debug, Parser)]
#[command(name = "maga", version, about)]
struct Cli {
    #[command(subcommand)]
    command: Option<Command>,

    /// Override path to general `maga` settings (`~/.config/maga/settings.toml`; machine-specific values go to a `.local.toml` sibling).
    #[arg(long)]
    config: Option<PathBuf>,

    /// Override path to canonical `maga` MCP registry (`~/.config/maga/mcp.toml`).
    #[arg(long)]
    mcp_config: Option<PathBuf>,

    /// Override path to `maga` per-harness plugins ledger (`~/.config/maga/plugins.toml`).
    #[arg(long)]
    plugins_config: Option<PathBuf>,

    /// Override path to the skills bucket (`~/.config/maga/skills.toml`).
    #[arg(long)]
    skills_config: Option<PathBuf>,

    /// Override path to Antigravity `mcp_config.json` (`~/.gemini/config/mcp_config.json`).
    #[arg(long)]
    agy_config: Option<PathBuf>,

    /// Override path to Claude Code `.claude.json` (`~/.claude.json`).
    #[arg(long)]
    claude_config: Option<PathBuf>,

    /// Override path to GitHub Copilot `mcp-config.json` (`~/.copilot/mcp-config.json`).
    #[arg(long)]
    copilot_config: Option<PathBuf>,

    /// Override path to Grok `config.toml` (`~/.grok/config.toml`).
    #[arg(long)]
    grok_config: Option<PathBuf>,

    /// Override path to OpenCode `opencode.json` (`~/.config/opencode/opencode.json`).
    #[arg(long)]
    opencode_config: Option<PathBuf>,

    /// Print reconciled MCP server status in plain text and exit without launching the TUI.
    #[arg(long)]
    dump: bool,

    /// Reconcile and synchronize canonical MCPs to all enabled harnesses non-interactively.
    #[arg(long)]
    sync: bool,

    /// Force authoritative sync from mcp.toml to all enabled harnesses, overriding conflicts.
    #[arg(long)]
    force: bool,

    /// Check whether canonical state and harnesses are converged without writing any files.
    #[arg(long)]
    check: bool,

    /// Check the status of global guidelines links across all harnesses without writing any files.
    #[arg(long)]
    check_guidelines: bool,

    /// Synchronize canonical guidelines (~/.agents/AGENTS.md) to all harness native locations.
    #[arg(long)]
    sync_guidelines: bool,

    /// Check whether a newer version of maga is available on GitHub Releases without updating.
    #[arg(long)]
    check_update: bool,

    /// Download and install the latest release of maga in-place.
    #[arg(long)]
    update: bool,

    /// Run maga as an MCP server over stdio (JSON-RPC 2.0), letting agents manage MCPs conversationally.
    #[arg(long)]
    serve: bool,
}

/// Subcommand shortcuts for the most common flags (`maga update` == `maga --update`).
#[derive(Debug, Subcommand)]
enum Command {
    /// Download and install the latest release of maga in-place (same as `--update`).
    Update,
    /// Check whether a newer version is available without updating (same as `--check-update`).
    CheckUpdate,
    /// Print the installed maga version (same as `--version`).
    Version,
    /// Manage the skills bucket (`skills.toml`): skills every harness should have, installed
    /// through the `skills` CLI (needs bun or npx).
    Skills {
        #[command(subcommand)]
        action: SkillsAction,
    },
    /// Project scope (`.maga/project.toml`, committed): the skills and the globally registered MCP
    /// servers this repository uses. Writes each harness's project-level MCP file (references
    /// only, git-ignored) and installs project skills through the `skills` CLI.
    Project {
        #[command(subcommand)]
        action: ProjectAction,
    },
    /// LLM wikis (`wikis.toml`): markdown vaults and cache-managed reference repositories (the
    /// former `refs.toml`) indexed by `qmd` so agents can search them.
    Wiki {
        #[command(subcommand)]
        action: WikiAction,
    },
    /// Check the tools maga relies on (git, bun/npx, the skills CLI, qmd, pandoc, defuddle and the
    /// commands of enabled MCP servers). Never installs anything. Exit: 0 ok, 1 required item
    /// missing, 3 error.
    Doctor,
    /// Calls and last use per MCP server and skill, from Claude Code and Copilot session logs,
    /// including the never used ones. Read-only. Exit: 0 ok, 3 error.
    Usage {
        /// How many days back to count.
        #[arg(long, default_value_t = 30)]
        days: u32,
    },
    /// Launch an MCP server from the registry with its secrets resolved. Stdio servers run with
    /// passthrough; remote (HTTP) servers are bridged to stdio (Streamable HTTP, JSON or SSE).
    Exec {
        /// Server name as listed in mcp.toml.
        server: String,
    },
    /// Keep a secret in the OS keyring instead of plain text in `.env.local`. Harnesses without
    /// `secrets_via_exec` still receive the value in their own config files on sync.
    Secret {
        #[command(subcommand)]
        action: SecretAction,
    },
}

#[derive(Debug, Clone, Subcommand)]
enum SecretAction {
    /// Store a value typed at a hidden prompt, or piped on stdin.
    Set { name: String },
    /// Move an existing `.env.local` value into the keyring.
    Import { name: String },
    /// Delete a value from the keyring and from `.env.local`.
    Remove { name: String },
}

/// `maga wiki` actions. Exit codes: 0 converged, 1 drift, 3 error.
#[derive(Debug, Clone, Subcommand)]
enum WikiAction {
    /// List the registered wikis.
    List,
    /// Register a wiki in wikis.toml. With `--path` it is your vault (maga never clones anywhere
    /// by itself); with only `--remote` maga clones it into its refs cache on `maga wiki sync`.
    Add {
        name: String,
        /// Local clone of the vault. Omit it (and give `--remote`) for a cache-managed
        /// reference repository.
        #[arg(long)]
        path: Option<String>,
        /// Git URL: used by `maga wiki clone` for a vault, tracked by a cache-managed entry.
        #[arg(long)]
        remote: Option<String>,
        /// What the repository is.
        #[arg(long)]
        description: Option<String>,
        /// Folder with the notes inside the clone [default: content, or the repository root for
        /// a cache-managed entry].
        #[arg(long)]
        content_dir: Option<String>,
        /// qmd collection name [default: the wiki name].
        #[arg(long)]
        collection: Option<String>,
        #[arg(long)]
        branch: Option<String>,
        /// Do not generate embeddings on sync.
        #[arg(long)]
        no_embed: bool,
    },
    /// Report path, git state (ahead/behind as of the last fetch), qmd collection, stale index and
    /// pending embeddings without changing anything.
    Check { name: Option<String> },
    /// Register the qmd collection if missing, `qmd update`, then `qmd embed` when pending.
    /// Cache-managed entries are cloned or updated first and excluded from unscoped queries.
    Sync {
        name: Option<String>,
        /// First `git pull --ff-only`, only when the working tree is clean (vaults only).
        #[arg(long)]
        pull: bool,
        /// Same as `maga wiki check`.
        #[arg(long)]
        check: bool,
    },
    /// `git clone` the wiki's `remote` into its `path` (a cache-managed entry: its cache clone).
    Clone { name: String },
    /// Print the vault's note types, locations and rules (from `.maga/wiki.toml`), as an agent
    /// sees them through `wiki_describe`.
    Describe { name: String },
    /// Validate `.maga/wiki.toml` and list existing public notes that mention private paths.
    /// Read-only; exit 1 when anything is wrong.
    RulesCheck { name: String },
}

/// `maga project` actions. Exit codes: 0 converged, 1 drift, 3 error.
#[derive(Debug, Clone, Subcommand)]
enum ProjectAction {
    /// Create `.maga/project.toml` from the project's installed skills and MCP files.
    Init {
        /// Base the project on a named set from profiles.toml.
        #[arg(long)]
        profile: Option<String>,
        /// Overwrite an existing project.toml.
        #[arg(long)]
        force: bool,
    },
    /// Install a skill in this project and record it in project.toml.
    Add {
        /// `owner/repo[@skill][#ref]`.
        package: String,
        /// Also save it in skills.toml with `global = false`, without asking.
        #[arg(long, conflicts_with = "no_save")]
        save: bool,
        /// Do not save it in skills.toml, without asking.
        #[arg(long)]
        no_save: bool,
    },
    /// Report drift between project.toml and the project's MCP files, skills and .gitignore
    /// without writing anything.
    Check,
    /// Write the project's MCP files, git-ignore them and install/link the project skills
    /// (refreshing skills-lock.json). Never removes entries or skills maga does not own.
    Sync {
        /// Same as `maga project check`.
        #[arg(long)]
        check: bool,
        /// First move unpinned project skills to their newest upstream commit.
        #[arg(long)]
        update: bool,
    },
}

/// `maga skills` actions. Exit codes: 0 converged, 1 drift, 3 error.
#[derive(Debug, Clone, Copy, Subcommand)]
enum SkillsAction {
    /// Report drift between skills.toml and the installed skills (missing, not linked, outdated,
    /// extra) without writing anything.
    Check,
    /// Install and link what skills.toml lists so every harness has it. Never removes skills that
    /// are not in the bucket.
    Sync {
        /// Same as `maga skills check`.
        #[arg(long)]
        check: bool,
        /// First move unpinned bucket skills to their newest upstream commit.
        #[arg(long)]
        update: bool,
    },
    /// Update unpinned bucket skills to their newest upstream commit (same as `sync --update`).
    Update,
}

/// RAII guard that ensures raw mode and alternate screen are always restored on exit or panic.
struct TerminalGuard;

impl TerminalGuard {
    fn enter() -> io::Result<Self> {
        enable_raw_mode()?;
        crossterm::execute!(io::stdout(), EnterAlternateScreen)?;
        Ok(Self)
    }
}

impl Drop for TerminalGuard {
    fn drop(&mut self) {
        let _ = disable_raw_mode();
        let _ = crossterm::execute!(io::stdout(), LeaveAlternateScreen, Show);
    }
}

fn install_panic_hook() {
    let original_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |panic_info| {
        let _ = disable_raw_mode();
        let _ = crossterm::execute!(io::stdout(), LeaveAlternateScreen, Show);
        original_hook(panic_info);
    }));
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut cli = Cli::parse();
    let mut exec_server = None;
    let mut secret_action = None;
    let mut skills_action = None;
    let mut project_action = None;
    let mut wiki_action = None;
    let mut doctor = false;
    let mut usage_days = None;
    match cli.command.take() {
        Some(Command::Wiki { action }) => wiki_action = Some(action),
        Some(Command::Doctor) => doctor = true,
        Some(Command::Usage { days }) => usage_days = Some(days),
        Some(Command::Project { action }) => project_action = Some(action),
        Some(Command::Exec { server }) => exec_server = Some(server),
        Some(Command::Secret { action }) => secret_action = Some(action),
        Some(Command::Skills { action }) => skills_action = Some(action),
        Some(Command::Update) => cli.update = true,
        Some(Command::CheckUpdate) => cli.check_update = true,
        Some(Command::Version) => {
            println!("maga {}", env!("CARGO_PKG_VERSION"));
            return Ok(());
        }
        None => {}
    }

    if cli.check_update {
        println!("\x1b[1;36m✦ maga update check ✦\x1b[0m");
        match crate::domain::update::check_latest_release(crate::domain::update::DEFAULT_REPO) {
            Ok(info) => {
                println!("  Current version: v{}", info.current_version);
                println!("  Latest version:  {}", info.latest_version);
                if info.is_newer {
                    println!("\x1b[1;33m  Update available! Run `maga update` to upgrade.\x1b[0m");
                    if let Some(notes) = &info.release_notes_url {
                        println!("  Release notes:   {notes}");
                    }
                } else {
                    println!("\x1b[1;32m  maga is already up to date.\x1b[0m");
                }
                std::process::exit(0);
            }
            Err(e) => {
                eprintln!("\x1b[1;31m✗ Update check failed:\x1b[0m {e}");
                std::process::exit(1);
            }
        }
    }

    if cli.update {
        println!("\x1b[1;36m✦ Checking for updates... ✦\x1b[0m");
        match crate::domain::update::check_latest_release(crate::domain::update::DEFAULT_REPO) {
            Ok(info) => {
                println!("  Current version: v{}", info.current_version);
                println!("  Latest version:  {}", info.latest_version);
                if !info.is_newer {
                    println!(
                        "\x1b[1;32m✓ maga is already up to date (v{}).\x1b[0m",
                        info.current_version
                    );
                    std::process::exit(0);
                }
                println!(
                    "\x1b[1;33m✦ Downloading update {} for {}... ✦\x1b[0m",
                    info.latest_version, info.target
                );
                match crate::domain::update::apply_update(&info) {
                    Ok(()) => {
                        println!(
                            "\x1b[1;32m✓ Successfully updated maga to {}!\x1b[0m",
                            info.latest_version
                        );
                        std::process::exit(0);
                    }
                    Err(e) => {
                        eprintln!("\x1b[1;31m✗ Failed to apply update:\x1b[0m {e}");
                        std::process::exit(1);
                    }
                }
            }
            Err(e) => {
                eprintln!("\x1b[1;31m✗ Update check failed:\x1b[0m {e}");
                std::process::exit(1);
            }
        }
    }

    let mut paths = StoragePaths::resolve_default()?;
    if let Some(cfg) = cli.config {
        paths.settings_local_toml = local_sibling(&cfg);
        paths.legacy_config_toml = cfg.clone();
        paths.settings_toml = cfg;
    }
    if let Some(mcp_cfg) = cli.mcp_config {
        paths.mcp_toml = mcp_cfg;
    }
    if let Some(skills_cfg) = cli.skills_config {
        paths.skills_toml = skills_cfg;
    }
    if let Some(plugins_cfg) = cli.plugins_config {
        paths.plugins_toml = plugins_cfg;
    }
    if let Some(agy) = cli.agy_config {
        paths.agy_json = agy;
        paths.agy_overridden = true;
    }
    if let Some(claude) = cli.claude_config {
        paths.claude_json = claude;
        paths.claude_overridden = true;
    }
    if let Some(copilot) = cli.copilot_config {
        paths.copilot_json = copilot;
        paths.copilot_overridden = true;
    }
    if let Some(grok) = cli.grok_config {
        paths.grok_toml = grok;
        paths.grok_overridden = true;
    }
    if let Some(opencode) = cli.opencode_config {
        paths.opencode_json = opencode;
        paths.opencode_overridden = true;
    }

    if let Some(action) = skills_action {
        std::process::exit(run_skills_command(&paths, action));
    }

    if let Some(action) = wiki_action {
        std::process::exit(run_wiki_command(&paths, action));
    }

    if doctor {
        std::process::exit(run_doctor_command(&paths));
    }

    if let Some(days) = usage_days {
        std::process::exit(run_usage_command(&paths, days));
    }

    if let Some(action) = project_action {
        std::process::exit(run_project_command(&paths, action));
    }

    if let Some(action) = secret_action {
        std::process::exit(run_secret_command(&paths, action));
    }

    // `maga exec`: stdout belongs to the launched server, so errors go to stderr only.
    if let Some(server) = exec_server {
        let Err(e) = crate::domain::exec::run(&paths, &server);
        eprintln!("maga exec: {e}");
        std::process::exit(e.code);
    }

    // MCP serve mode: stdout carries JSON-RPC frames only, so this must come before any print branch.
    if cli.serve {
        // D4: the mutation gate is read exactly once at process startup.
        let mutations_enabled = std::env::var("MAGA_MCP_MUTATIONS").is_ok_and(|v| v == "1");
        return serve::run(paths, mutations_enabled);
    }

    if cli.check_guidelines {
        match crate::domain::guidelines::check_guidelines_status() {
            Ok(statuses) => {
                println!("\x1b[1;36m✦ Global Guidelines Status ✦\x1b[0m");
                let mut all_ok = true;
                if statuses.iter().any(|s| s.exists && !s.canonical_present)
                    && let Ok(canonical) = crate::domain::guidelines::canonical_guidelines_path()
                {
                    println!(
                        "\x1b[1;33m!\x1b[0m Canonical file not found at {}: maga compares every harness file against it, so they cannot be verified (this is not drift). Link or create it, e.g. as a symlink to your guidelines file.",
                        canonical.display()
                    );
                }
                for s in statuses {
                    use crate::domain::guidelines::GuidelineHealth;
                    let mark = match s.health() {
                        GuidelineHealth::InSync => "\x1b[1;32m✓\x1b[0m",
                        GuidelineHealth::CanonicalMissing => {
                            all_ok = false;
                            "\x1b[1;33m?\x1b[0m"
                        }
                        GuidelineHealth::Drift | GuidelineHealth::Missing => {
                            all_ok = false;
                            "\x1b[1;31m✗\x1b[0m"
                        }
                    };
                    let sym_tag = if s.is_symlink { " (symlink)" } else { "" };
                    println!(
                        "  {mark} {:<22} -> {}{}",
                        s.harness.to_string(),
                        s.path.display(),
                        sym_tag
                    );
                }
                if all_ok {
                    std::process::exit(0);
                } else {
                    std::process::exit(1);
                }
            }
            Err(e) => {
                eprintln!("\x1b[1;31m✗ Error checking guidelines:\x1b[0m {e}");
                std::process::exit(3);
            }
        }
    }

    if cli.sync_guidelines {
        match crate::domain::guidelines::sync_guidelines() {
            Ok(results) => {
                println!("\x1b[1;32m✓ Synchronizing Global Guidelines\x1b[0m");
                let mut all_ok = true;
                for r in results {
                    if r.success {
                        println!(
                            "  \x1b[1;32m✓\x1b[0m {:<22} -> {}",
                            r.harness.to_string(),
                            r.path.display()
                        );
                    } else {
                        all_ok = false;
                        println!(
                            "  \x1b[1;31m✗\x1b[0m {:<22} -> {} ({})",
                            r.harness.to_string(),
                            r.path.display(),
                            r.action
                        );
                    }
                }
                if all_ok {
                    std::process::exit(0);
                } else {
                    std::process::exit(1);
                }
            }
            Err(e) => {
                eprintln!("\x1b[1;31m✗ Error syncing guidelines:\x1b[0m {e}");
                std::process::exit(3);
            }
        }
    }

    let mut loaded = match LoadedConfigs::load(&paths) {
        Ok(l) => l,
        Err(e) => {
            eprintln!("\x1b[1;31m✗ maga error:\x1b[0m {e}");
            std::process::exit(3);
        }
    };

    // Headless --check mode: zero disk mutation, clean exit codes (0 = in-sync, 1 = drift, 2 = conflict)
    if cli.check {
        match loaded.check_headless(&paths) {
            crate::domain::reconcile::ConvergenceStatus::Converged => {
                println!(
                    "\x1b[1;32m✓\x1b[0m All enabled harnesses are converged with canonical registry."
                );
                print_exec_warnings(&loaded, &paths);
                std::process::exit(0);
            }
            crate::domain::reconcile::ConvergenceStatus::Drift {
                drift_harnesses,
                imported_count,
            } => {
                println!(
                    "\x1b[1;33m!\x1b[0m Drift detected ({} untracked, {} harness(es) out of sync).",
                    imported_count,
                    drift_harnesses.len()
                );
                for h in drift_harnesses {
                    println!("    - {}", h.display_name());
                }
                print_exec_warnings(&loaded, &paths);
                std::process::exit(1);
            }
            crate::domain::reconcile::ConvergenceStatus::Conflicted { conflicts } => {
                eprintln!(
                    "\x1b[1;31m!\x1b[0m {} conflict(s) detected across harnesses:",
                    conflicts.len()
                );
                for c in &conflicts {
                    eprintln!("    - {} ({:?})", c.name, c.differing_fields());
                }
                std::process::exit(2);
            }
        }
    }

    // Headless --sync mode: two-way reconciliation or forced authoritative push
    if cli.sync {
        match loaded.sync_headless(&paths, cli.force) {
            Ok(true) => {
                let force_msg = if cli.force { " (forced)" } else { "" };
                println!(
                    "\x1b[1;32m✓\x1b[0m Successfully synchronized canonical registry to all enabled harnesses{force_msg}."
                );
                print_exec_warnings(&loaded, &paths);
                std::process::exit(0);
            }
            Ok(false) => {
                println!(
                    "\x1b[1;32m✓\x1b[0m All enabled harnesses are already converged (nothing to sync)."
                );
                print_exec_warnings(&loaded, &paths);
                std::process::exit(0);
            }
            Err(crate::domain::storage::HeadlessSyncError::Conflicted(conflicts)) => {
                eprintln!(
                    "\x1b[1;31m✗ Sync aborted:\x1b[0m {} conflict(s) detected across harnesses. Launch `maga` to resolve or use `--force` to push canonical mcp.toml.",
                    conflicts.len()
                );
                for c in &conflicts {
                    eprintln!("    - {} ({:?})", c.name, c.differing_fields());
                }
                std::process::exit(2);
            }
            Err(crate::domain::storage::HeadlessSyncError::Io(e)) => {
                eprintln!("\x1b[1;31m✗ Sync failed:\x1b[0m {e}");
                std::process::exit(3);
            }
        }
    }

    if !loaded.config_exists || loaded.config_needs_save {
        loaded.save_config(&paths)?;
    }

    // Non-interactive plain output if `--dump` is passed or stdout is not a TTY
    if cli.dump || !io::stdout().is_terminal() {
        let app = App::new(None, loaded, 80, 24);
        println!(
            "maga ({} total MCPs, {} conflicts)",
            app.outcome.canonical.len(),
            app.outcome.conflicts.len()
        );
        for (name, cfg, conflicted) in app.visible_servers() {
            let status = if conflicted {
                "!"
            } else if cfg.enabled {
                "✓"
            } else {
                "○"
            };
            println!(
                "  {status} {name:<28} {:<6} {}",
                cfg.transport.as_str(),
                cfg.endpoint_summary()
            );
        }
        let (enabled_plugins, total_plugins) = app.total_plugins_counts();
        println!("\nplugins ({enabled_plugins}/{total_plugins} enabled)");
        for kind in crate::domain::model::HarnessKind::ALL {
            if !app.loaded.config.tools.is_enabled(kind) {
                continue;
            }
            let list = app
                .loaded
                .harness_plugins
                .get(&kind)
                .map(Vec::as_slice)
                .unwrap_or(&[]);
            if list.is_empty() {
                continue;
            }
            let enabled_in_harness = list.iter().filter(|p| p.enabled).count();
            println!(
                "  {} ({}/{})",
                kind.display_name(),
                enabled_in_harness,
                list.len()
            );
            for p in list {
                let status = if p.enabled { "✓" } else { "○" };
                let badge = p
                    .bundled
                    .summary_badge()
                    .map(|b| format!("  {b}"))
                    .unwrap_or_default();
                let ver = p
                    .version
                    .as_deref()
                    .map(|v| format!(" v{v}"))
                    .unwrap_or_default();
                println!(
                    "    {status} {:<26} {:<6}{}{}",
                    p.display_name,
                    p.kind.as_str(),
                    ver,
                    badge
                );
            }
        }
        return Ok(());
    }

    install_panic_hook();
    let _guard = TerminalGuard::enter()?;

    let (w, h) = size().unwrap_or((80, 24));
    let mut app = App::new(Some(paths), loaded, w, h);
    let theme = Theme::from_env();

    let backend = CrosstermBackend::new(io::stdout());
    let mut terminal = Terminal::new(backend)?;
    terminal.clear()?;

    event::run_event_loop(&mut terminal, &mut app, &theme)?;

    Ok(())
}

/// `foo.toml` -> `foo.local.toml` next to it (machine-specific overrides of `--config`).
fn local_sibling(path: &std::path::Path) -> PathBuf {
    let stem = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("settings");
    let ext = path.extension().and_then(|s| s.to_str()).unwrap_or("toml");
    path.with_file_name(format!("{stem}.local.{ext}"))
}

/// Exec-mode warnings (secret names only, never values) after a headless check or sync.
fn print_exec_warnings(loaded: &LoadedConfigs, paths: &StoragePaths) {
    for warning in loaded.exec_mode_report(paths) {
        println!("\x1b[1;33m!\x1b[0m {warning}");
    }
}

/// `maga project ...`: runs against the project containing the current directory.
fn run_project_command(paths: &StoragePaths, action: ProjectAction) -> i32 {
    use crate::domain::project;
    let fail = |e: String| {
        eprintln!("\x1b[1;31m✗ maga project:\x1b[0m {e}");
        3
    };
    let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    let loaded = match LoadedConfigs::load(paths) {
        Ok(l) => l,
        Err(e) => return fail(e),
    };
    let exe = match std::env::current_exe() {
        Ok(p) => p.to_string_lossy().into_owned(),
        Err(e) => return fail(format!("cannot resolve the maga binary: {e}")),
    };
    let enabled = loaded.config.tools.enabled_harnesses();
    let claude_json = paths.effective_claude_path(&loaded.config);
    let wikis = match domain::wiki::registered_names(paths) {
        Ok(w) => w,
        Err(e) => return fail(e),
    };
    let mut catalog = loaded.mcp.clone();
    let inputs = project::Inputs {
        registry: &loaded.mcp.mcps,
        profiles: &loaded.profiles,
        enabled: &enabled,
        exe: &exe,
        claude_json: &claude_json,
        plugins: &domain::plugins::discover_all_harness_plugins(
            paths,
            &loaded.config,
            &mut Default::default(),
        ),
        wikis: &wikis,
    };
    if let ProjectAction::Init { profile, force } = &action {
        let root = project::init_root(&cwd);
        return match project::init(&root, &inputs, profile.as_deref(), *force) {
            Ok(out) => {
                println!("\x1b[1;32m✓\x1b[0m Created {}", out.path.display());
                for note in &out.notes {
                    println!("\x1b[1;33m!\x1b[0m {note}");
                }
                println!("  Review it, then run `maga project sync`.");
                0
            }
            Err(e) => fail(e),
        };
    }
    let Some(root) = project::find_root(&cwd) else {
        return fail(format!(
            "no {} found from {} up to the git root (run `maga project init`)",
            project::PROJECT_FILE,
            cwd.display()
        ));
    };
    if let ProjectAction::Add {
        package,
        save,
        no_save,
    } = &action
    {
        return match project::add(&root, &inputs, package) {
            Ok(out) => {
                for line in &out.applied {
                    println!("  {line}");
                }
                if *no_save {
                    return 0;
                }
                match offer_catalog(&paths.skills_toml, &out.entry, *save) {
                    Ok(()) => 0,
                    Err(e) => fail(e),
                }
            }
            Err(e) => fail(e),
        };
    }
    let config = match project::ProjectConfig::load(&root) {
        Ok(c) => c,
        Err(e) => return fail(e),
    };
    let show = |report: &project::ProjectReport| {
        for line in report.lines() {
            println!("{line}");
        }
        if report.is_drift() { 1 } else { 0 }
    };
    match action {
        ProjectAction::Check | ProjectAction::Sync { check: true, .. } => {
            match project::check(&root, &config, &inputs) {
                Ok(report) if !report.is_drift() => {
                    println!("\x1b[1;32m✓\x1b[0m Project matches project.toml.");
                    show(&report)
                }
                Ok(report) => {
                    println!("\x1b[1;33m!\x1b[0m Project drifts from project.toml:");
                    show(&report)
                }
                Err(e) => fail(e),
            }
        }
        ProjectAction::Sync { update, .. } => {
            let added = match offer_servers(&config, &inputs, &paths.mcp_toml, &mut catalog) {
                Ok(lines) => lines,
                Err(e) => return fail(e),
            };
            for line in added {
                println!("  {line}");
            }
            let inputs = project::Inputs {
                registry: &catalog.mcps,
                ..inputs
            };
            match project::sync(&root, &config, &inputs, update) {
                Ok(out) => {
                    for line in &out.applied {
                        println!("  {line}");
                    }
                    if out.report.is_drift() {
                        println!("\x1b[1;33m!\x1b[0m Still drifting after sync:");
                    } else {
                        println!("\x1b[1;32m✓\x1b[0m Project matches project.toml.");
                    }
                    show(&out.report)
                }
                Err(e) => fail(e),
            }
        }
        ProjectAction::Init { .. } | ProjectAction::Add { .. } => unreachable!("handled above"),
    }
}

/// Asks about each server the project defines and the catalog lacks. Without a terminal to show
/// the definition and take the answer, nothing is added and the report lists them as missing.
fn offer_servers(
    config: &domain::project::ProjectConfig,
    inputs: &domain::project::Inputs,
    catalog_path: &std::path::Path,
    catalog: &mut domain::model::McpRegistry,
) -> Result<Vec<String>, String> {
    use crate::domain::project;
    if !(io::stdin().is_terminal() && io::stderr().is_terminal()) {
        return Ok(Vec::new());
    }
    let missing = project::resolve(config, inputs)?.missing;
    project::add_missing_servers(config, &missing, catalog_path, catalog, &mut |definition| {
        ask(&format!(
            "{definition}Add it to your catalog, disabled globally? It can run on your machine."
        ))
    })
}

fn ask(question: &str) -> Result<bool, String> {
    eprint!("{question} [y/N] ");
    let mut answer = String::new();
    io::stdin()
        .read_line(&mut answer)
        .map_err(|e| e.to_string())?;
    Ok(matches!(
        answer.trim().to_ascii_lowercase().as_str(),
        "y" | "yes"
    ))
}

/// Saves a skill added to a project in the catalog: with `--save`, or after a yes on a terminal.
fn offer_catalog(
    skills_toml: &std::path::Path,
    entry: &domain::skills_bucket::BucketEntry,
    save: bool,
) -> Result<(), String> {
    use crate::domain::skills_bucket::{in_catalog, save_to_catalog};
    if in_catalog(skills_toml, &entry.source)? {
        return Ok(());
    }
    if !save {
        if !io::stdin().is_terminal() {
            return Ok(());
        }
        let question = format!(
            "Save {} to the skills catalog (global = false)?",
            entry.source
        );
        if !ask(&question)? {
            return Ok(());
        }
    }
    save_to_catalog(skills_toml, entry)?;
    println!("  saved in {} (global = false)", skills_toml.display());
    Ok(())
}

/// `maga skills ...`: runs against the bucket and returns the process exit code.
fn run_skills_command(paths: &StoragePaths, action: SkillsAction) -> i32 {
    use crate::domain::skills::SkillScope;
    use crate::domain::skills_bucket::{self as bucket, Report};
    let fail = |e: String| {
        eprintln!("\x1b[1;31m✗ maga skills:\x1b[0m {e}");
        3
    };
    let (check_only, update) = match action {
        SkillsAction::Check | SkillsAction::Sync { check: true, .. } => (true, false),
        SkillsAction::Sync { update, .. } => (false, update),
        SkillsAction::Update => (false, true),
    };
    let enabled = match LoadedConfigs::load(paths) {
        Ok(l) => l.config.tools.enabled_harnesses(),
        Err(e) => return fail(e),
    };
    let wanted = match bucket::Bucket::load(&paths.skills_toml) {
        Ok(b) => b,
        Err(e) => return fail(e),
    };
    let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    let show = |report: &Report| {
        for line in report.lines() {
            println!("{line}");
        }
        if report.is_drift() { 1 } else { 0 }
    };
    if check_only {
        return match bucket::check(&wanted, &enabled, &cwd, SkillScope::Global) {
            Ok(report) if !report.is_drift() => {
                println!("\x1b[1;32m✓\x1b[0m Skills match skills.toml.");
                show(&report)
            }
            Ok(report) => {
                println!("\x1b[1;33m!\x1b[0m Skills drift from skills.toml:");
                show(&report)
            }
            Err(e) => fail(e),
        };
    }
    match bucket::sync(&wanted, &enabled, &cwd, update, SkillScope::Global) {
        Ok(outcome) => {
            for call in &outcome.applied {
                println!("  ran: {call}");
            }
            if outcome.report.is_drift() {
                println!("\x1b[1;33m!\x1b[0m Still drifting after sync:");
            } else {
                println!("\x1b[1;32m✓\x1b[0m Skills match skills.toml.");
            }
            show(&outcome.report)
        }
        Err(e) => fail(e),
    }
}

/// `maga secret`: exit 0, or 3 on error. Values are never printed.
fn run_secret_command(paths: &StoragePaths, action: SecretAction) -> i32 {
    use crate::domain::vault;
    let result = match &action {
        SecretAction::Set { name } => {
            read_secret(name).and_then(|value| vault::set(paths, name, &value))
        }
        SecretAction::Import { name } => vault::import(paths, name),
        SecretAction::Remove { name } => vault::remove(paths, name),
    };
    match result {
        Ok(()) => {
            println!("\x1b[1;32m✓ maga secret:\x1b[0m done");
            0
        }
        Err(e) => {
            eprintln!("\x1b[1;31m✗ maga secret:\x1b[0m {e}");
            3
        }
    }
}

/// Reads one line without echo from a terminal, or plainly from a pipe.
fn read_secret(name: &str) -> Result<String, String> {
    use crossterm::event::{Event, KeyCode, KeyEventKind, KeyModifiers, read};
    use crossterm::terminal::{disable_raw_mode, enable_raw_mode};
    use std::io::{BufRead, IsTerminal};

    let fail = |e: std::io::Error| format!("cannot read the value: {e}");
    let stdin = std::io::stdin();
    if !stdin.is_terminal() {
        let mut line = String::new();
        stdin.lock().read_line(&mut line).map_err(fail)?;
        return Ok(line.trim_end_matches(['\r', '\n']).to_string());
    }
    eprint!("Value for {name} (hidden): ");
    enable_raw_mode().map_err(fail)?;
    let mut value = String::new();
    let outcome = loop {
        match read() {
            Ok(Event::Key(key)) if key.kind != KeyEventKind::Release => match key.code {
                KeyCode::Enter => break Ok(()),
                KeyCode::Char('c') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                    break Err("cancelled".to_string());
                }
                KeyCode::Char(c) => value.push(c),
                KeyCode::Backspace => {
                    value.pop();
                }
                _ => {}
            },
            Ok(Event::Paste(text)) => value.push_str(&text),
            Ok(_) => {}
            Err(e) => break Err(fail(e)),
        }
    };
    disable_raw_mode().map_err(fail)?;
    eprintln!();
    outcome.map(|()| value)
}

/// `maga doctor`: exit 0 when nothing required is missing, 1 otherwise, 3 on error.
fn run_doctor_command(paths: &StoragePaths) -> i32 {
    match crate::domain::doctor::run(paths) {
        Ok(report) => {
            for line in report.lines() {
                println!("{line}");
            }
            i32::from(report.has_missing_required())
        }
        Err(e) => {
            eprintln!("\x1b[1;31m✗ maga doctor:\x1b[0m {e}");
            3
        }
    }
}

/// `maga usage`: exit 0, or 3 on error.
fn run_usage_command(paths: &StoragePaths, days: u32) -> i32 {
    match crate::domain::usage::run(paths, days) {
        Ok(lines) => {
            for line in lines {
                println!("{line}");
            }
            0
        }
        Err(e) => {
            eprintln!("\x1b[1;31m✗ maga usage:\x1b[0m {e}");
            3
        }
    }
}

/// Loads wiki `name`'s rules and applies `f` to them.
fn wiki_rules_for<R>(
    registry: &domain::wiki::WikisRegistry,
    name: &str,
    f: impl FnOnce(&domain::wiki_rules::Rules, &domain::wiki::WikiEntry) -> R,
) -> Result<R, String> {
    let entry = registry.select(Some(name))?.remove(0).1;
    let rules = domain::wiki_rules::Rules::load(name, entry)?;
    Ok(f(&rules, entry))
}

/// `maga wiki ...`: returns the process exit code.
fn run_wiki_command(paths: &StoragePaths, action: WikiAction) -> i32 {
    use crate::domain::wiki::{self, WikiEntry};
    use crate::domain::wiki_rules;
    let fail = |e: String| {
        eprintln!("\x1b[1;31m✗ maga wiki:\x1b[0m {e}");
        3
    };
    let file = wiki::wikis_path(paths);
    let mut registry = match wiki::load_registry(paths) {
        Ok(r) => r,
        Err(e) => return fail(e),
    };
    match action {
        WikiAction::List => {
            if registry.wikis.is_empty() {
                println!(
                    "No wikis registered ({}). Add one with `maga wiki add <name> --path <dir>`.",
                    file.display()
                );
            }
            for (name, e) in &registry.wikis {
                let remote = e
                    .remote
                    .as_deref()
                    .map(|r| format!(", remote {r}"))
                    .unwrap_or_default();
                let kind = if e.is_cache_managed() {
                    ", reference"
                } else {
                    ""
                };
                println!(
                    "  {name:<16} {}  [collection {}{kind}{remote}]",
                    e.root().display(),
                    e.collection_name(name),
                );
            }
            0
        }
        WikiAction::Add {
            name,
            path,
            remote,
            description,
            content_dir,
            collection,
            branch,
            no_embed,
        } => {
            let path = match path {
                Some(p) if !p.starts_with('~') => match std::path::absolute(&p) {
                    Ok(p) => Some(p.to_string_lossy().into_owned()),
                    Err(e) => return fail(format!("bad path: {e}")),
                },
                other => other,
            };
            if path.is_none() && remote.is_none() {
                return fail(
                    "give `--path` (your vault) or `--remote` (a reference repository maga clones)"
                        .into(),
                );
            }
            let entry = WikiEntry {
                path,
                remote,
                description,
                content_dir,
                collection,
                branch,
                mask: None,
                embed: no_embed.then_some(false),
                cache_dir: None,
            };
            match registry
                .add(&name, entry)
                .and_then(|()| registry.save(&file))
            {
                Ok(()) => {
                    println!(
                        "\x1b[1;32m✓\x1b[0m Added wiki '{name}' to {}",
                        file.display()
                    );
                    0
                }
                Err(e) => fail(e),
            }
        }
        WikiAction::Describe { name } => {
            match wiki_rules_for(&registry, &name, |rules, entry| {
                rules.describe(&name, entry)
            }) {
                Ok(text) => {
                    println!("{text}");
                    0
                }
                Err(e) => fail(e),
            }
        }
        WikiAction::RulesCheck { name } => {
            match wiki_rules_for(&registry, &name, |rules, entry| {
                let problems = rules.validate(entry);
                let leaks = if problems.is_empty() {
                    wiki_rules::existing_leaks(entry, rules).unwrap_or_default()
                } else {
                    Vec::new()
                };
                (problems, leaks)
            }) {
                Ok((problems, leaks)) => {
                    for p in &problems {
                        println!("\x1b[1;31m✗\x1b[0m rules: {p}");
                    }
                    for l in leaks.iter().take(100) {
                        println!("\x1b[1;31m✗\x1b[0m leak: {l}");
                    }
                    if leaks.len() > 100 {
                        println!("  ... and {} more", leaks.len() - 100);
                    }
                    if problems.is_empty() && leaks.is_empty() {
                        println!(
                            "\x1b[1;32m✓\x1b[0m rules valid, no public note mentions private paths"
                        );
                    }
                    i32::from(!problems.is_empty() || !leaks.is_empty())
                }
                Err(e) => fail(e),
            }
        }
        WikiAction::Clone { name } => match registry.select(Some(&name)) {
            Ok(selected) => match wiki::clone_wiki(&name, selected[0].1) {
                Ok(msg) => {
                    println!("\x1b[1;32m✓\x1b[0m {msg}");
                    0
                }
                Err(e) => fail(e),
            },
            Err(e) => fail(e),
        },
        WikiAction::Check { name }
        | WikiAction::Sync {
            name, check: true, ..
        } => match registry.select(name.as_deref()) {
            Ok(selected) => {
                if selected.is_empty() {
                    println!("No wikis registered.");
                }
                let mut drift = false;
                for (n, entry) in selected {
                    let report = wiki::check(n, entry);
                    drift |= report.is_drift();
                    report.lines().iter().for_each(|l| println!("{l}"));
                }
                i32::from(drift)
            }
            Err(e) => fail(e),
        },
        WikiAction::Sync { name, pull, .. } => match registry.select(name.as_deref()) {
            Ok(selected) => {
                if selected.is_empty() {
                    println!("No wikis registered.");
                }
                let mut code = 0;
                for (n, entry) in selected {
                    match wiki::sync(n, entry, pull) {
                        Ok(out) => {
                            for call in &out.applied {
                                println!("  ran: {call}");
                            }
                            for note in &out.skipped {
                                println!("\x1b[1;33m!\x1b[0m {note}");
                            }
                            out.report.lines().iter().for_each(|l| println!("{l}"));
                            if out.report.has_fail() {
                                code = code.max(1);
                            }
                        }
                        Err(e) => {
                            eprintln!("\x1b[1;31m✗ maga wiki:\x1b[0m {e}");
                            code = 3;
                        }
                    }
                }
                code
            }
            Err(e) => fail(e),
        },
    }
}
