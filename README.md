<div align="center">
  <h1>✦ maga ✦</h1>
  <p><strong>Unified Terminal UI &amp; Canonical Registry for Model Context Protocol (MCP) Servers &amp; Agentic Harness Plugins</strong></p>

  <p>
    <a href="https://github.com/akrista/maga/releases"><img src="https://img.shields.io/github/v/release/akrista/maga?style=flat-square&color=e8998d" alt="Latest release" /></a>
    <a href="Cargo.toml"><img src="https://img.shields.io/badge/rust-2024_edition-f4b942?style=flat-square&logo=rust" alt="Rust 2024 Edition" /></a>
    <a href="#supported-harnesses"><img src="https://img.shields.io/badge/harnesses-5_supported-7b68ee?style=flat-square" alt="5 Supported Harnesses" /></a>
    <a href="#live-mcp-health-probing--plugin-management"><img src="https://img.shields.io/badge/workspace-MCPs_%2B_Plugins-4ecdc4?style=flat-square" alt="MCPs + Plugins" /></a>
    <a href="LICENSE"><img src="https://img.shields.io/badge/license-MIT-6cc644?style=flat-square" alt="MIT License" /></a>
  </p>

  <p>
    <a href="#features">Features</a> ·
    <a href="#supported-harnesses">Harnesses</a> ·
    <a href="#live-mcp-health-probing--plugin-management">Probing &amp; Plugins</a> ·
    <a href="#quick-start">Quick Start</a> ·
    <a href="#keyboard-shortcuts">Shortcuts</a> ·
    <a href="#live-filtering--search-syntax">Filtering</a> ·
    <a href="#configuration-files">Configuration</a> ·
    <a href="#3-tier-spellcaster-mascot--terminal-compatibility">Mascot &amp; Braille Engine</a>
  </p>

  <br />

  <p><em>Manage, probe, reconcile, and synchronize your global AI agent ecosystem from one arcane terminal workspace.</em></p>
</div>

---

## Features

**`maga`** reconciles, probes, edits, toggles, and synchronizes your global **MCP servers** and **harness plugins** across **Antigravity**, **Claude Code**, **GitHub Copilot**, **Grok CLI**, and **OpenCode** from a single keyboard-first terminal workspace.

```text
         ┌──────────────────────────────────────────────────────────────┐
         │                     ~/.config/maga/                          │
         │  mcp.toml (MCPs) · plugins.toml · settings.toml (UI)       │
         └──────────────────────────────┬───────────────────────────────┘
                                        │
               ┌────────────────────────┼────────────────────────┐
               ▼                        ▼                        ▼
      ┌─────────────────┐      ┌─────────────────┐      ┌─────────────────┐
      │   Antigravity   │      │   Claude Code   │      │ GitHub Copilot  │
      │ mcp_config.json │      │  ~/.claude.json │      │ mcp-config.json │
      │ + config.json   │      │ + settings.json │      │ + config.json   │
      └─────────────────┘      └─────────────────┘      └─────────────────┘
               ▲                                                 ▲
               └──────────────┐                   ┌──────────────┘
                              ▼                   ▼
                     ┌─────────────────┐ ┌─────────────────┐
                     │    Grok CLI     │ │    OpenCode     │
                     │   config.toml   │ │  opencode.json  │
                     │  (MCPs+Plugins) │ │  (MCPs+Plugins) │
                     └─────────────────┘ └─────────────────┘
```

- **Canonical MCP Registry (`~/.config/maga/mcp.toml`)**: Define `stdio` (`command`, `args`, `env`, `description`) and `http` (`url`, `headers`, `description`) MCP servers once, cleanly separated from UI/tool preferences in `~/.config/maga/settings.toml` (plus machine-specific `settings.local.toml`) and plugin state in `~/.config/maga/plugins.toml`.
- **Two-Way Reconciliation & Conflict Detection**: Automatically imports untracked servers on startup and live reload, detects definition drift, case-insensitive name collisions (e.g., `"Context7"` vs `"context7"`), and servers referencing `${VAR}` / `$VAR` placeholders with no value in the environment, and groups identical definitions into numbered variants (`[1]`..`[N]`) for side-by-side resolution.
- **Secrets stay out of shared files, and `maga` never touches your shell or profile**: literal tokens, keys, and passwords in `env`, `headers`, and URL query parameters move to `~/.config/maga/.env.local`, the single source of truth, and `mcp.toml` keeps `${VAR}` references. On every sync each harness receives them through the mechanism its official documentation describes, always in user-local files (see [Secret delivery](#secret-delivery-per-harness)). `args` are not scanned.
- **Per-Harness Plugin Management (`Tab` / `1` / `2`)**: Discovers installed and configured plugins across all 5 harnesses, extracts bundled `skills`, `hooks`, and `MCPs` counts/identifiers, toggles plugins in each harness's native config file, retains disabled OpenCode npm specifiers in `plugins.toml`, and supports complete native uninstall (`d`).
- **Live MCP Health Probing & Tool Inspection (`p` / `P` / `t`)**: Executes non-blocking, bounded-timeout (8s) JSON-RPC `initialize` + `tools/list` handshakes over `stdio` subprocesses and `http` / SSE endpoints, displaying live round-trip latency (`ms`) and exposed tool definitions.
- **Lossless Schema Translation & Symlink-Safe Atomic Backups**: Writes `.bak` backups before every update via canonicalized same-directory atomic temp-file replacement—preserving symbolic links, non-MCP keys, OAuth/session state, `"plugin:*"` entries, and per-server harness options.
- **Hybrid Editing & Live Auto-Refresh**: Add or edit servers via a guided in-TUI form (`a` / `e`) or directly as validated TOML in `$EDITOR` (`E`), while background disk polling reconciles external edits in real time.
- **In-Place Self-Updates & Status Bar Alerts (`--update`)**: Non-blocking background release checks against GitHub Releases with an unobtrusive status bar alert, and verified in-place SHA-256 binary upgrades via `maga --update`.
- **3-Tier Reactive Spellcaster UI**: Unicode Braille (`⠁..⣿`, `2×4` sub-cell dot matrix) artwork, keyboard-focus gaze tracking, action-reactive animations (`Idle`, `Casting`, `Scrying`, `Startled`, `Refreshing`), `tachyonfx` shader transitions, and three semantic palettes (`blush`, `indigo`, `elite`).

---

## Supported Harnesses

Claude Code's user scope (`mcpServers` in `~/.claude.json`) lists only the servers that are on for it: `maga sync` removes disabled ones (keeping the `.bak` backup), so they do not load in new folders. Their definitions stay in `mcp.toml`. To use one in a single repository, include it in `.maga/project.toml`. A per-project "enabled" override set in the TUI writes the definition to that project's local scope.

| Harness | Config Key | Default MCP Config Path | Native Plugin Config & Discovery Paths | Preserved Harness Metadata |
| :--- | :--- | :--- | :--- | :--- |
| **Antigravity** | `antigravity` | `~/.gemini/config/mcp_config.json` (`"mcpServers"`) | `~/.gemini/config/config.json` (`"plugins"`), `~/.gemini/config/plugins/*` | Legacy `"serverUrl"` normalization, `"disabled": true` state, `"userSettings"` |
| **Claude Code** | `claude` | `~/.claude.json` (`"mcpServers"`, `"projects"`) | `~/.claude/settings.json` (`"enabledPlugins"`), `~/.claude/plugins/installed_plugins.json` | Root & per-env `"enabledMcpServers"` / `"disabledMcpServers"`, `"plugin:*"` entries, `"hooks"`, `"permissions"`, OAuth & project state |
| **GitHub Copilot** | `copilot` | `~/.copilot/mcp-config.json` (`"mcpServers"`) | `~/.copilot/config.json` (`"installedPlugins"`), `~/.copilot/installed-plugins/*` | `"local"` / `"sse"` transport normalization, per-server `"tools"` (defaults to `["*"]`) & `"timeout"`, `"trustedFolders"`, `"loggedInUsers"` |
| **Grok CLI** | `grok` | `~/.grok/config.toml` (`[mcp_servers.<name>]`) | `~/.grok/config.toml` (`[plugins].paths` / `enabled` / `disabled`), `~/.grok/installed-plugins/*` | Non-MCP tables (`[cli]`, `[marketplace]`, `[models]`, `[ui]`), `startup_timeout_sec`, `tool_timeout_sec`, `tool_timeouts` |
| **OpenCode** | `opencode` | `~/.config/opencode/opencode.json` (`"mcp"`) | `~/.config/opencode/opencode.json` (`"plugin"` / `"plugins"`), `~/.config/opencode/plugins/*`, `plugins.toml` | `"local"` (`[command, ...args]`, `"environment"`) & `"remote"` (`"url"`, `"headers"`), `"$schema"`, `"instructions"`, `"permission"`, `"provider"`, `"oauth"`, `"cwd"` |

---

## Live MCP Health Probing & Plugin Management

### 1. Live MCP Health Probing & Tool Discovery (<kbd>p</kbd> / <kbd>P</kbd> / <kbd>t</kbd>)

Verify server reachability and inspect exposed tools directly from the `MCPs` workspace without blocking the UI:

- **Protocol Handshake (`initialize` + `tools/list`)**: Press <kbd>p</kbd> to probe the selected MCP server or <kbd>P</kbd> to probe all servers concurrently on background worker threads within an **8-second bounded timeout**.
- **Dual-Transport Support**:
  - **`stdio`**: Spawns the configured `command` with `args` and `env`, exchanges JSON-RPC `initialize`, `notifications/initialized`, and `tools/list` frames over `stdin`/`stdout`, and cleanly terminates and reaps the subprocess upon completion or timeout.
  - **`http`**: Sends JSON-RPC POST requests with all configured `headers`, propagates any `Mcp-Session-Id` session header across requests, and parses both `application/json` and `text/event-stream` (`SSE` `data:` frames).
- **Latency & Interactive Tool Inspection**: Displays online/offline status, server implementation name/version, round-trip latency (`ms`), and exposed tool definitions (`name` + `description`). Press <kbd>t</kbd> to focus and scroll the `DETAILS` tool list when a server exposes more tools than fit on screen.

### 2. Per-Harness Plugin Management (<kbd>Tab</kbd> / <kbd>1</kbd> / <kbd>2</kbd>)

Switch between the **MCP Servers (`1`)** and **Plugins (`2`)** workspace sections at any time using <kbd>Tab</kbd>, <kbd>Shift+Tab</kbd>, <kbd>1</kbd>, or <kbd>2</kbd>:

- **Hierarchical Harness Tree & Folding**: Plugins are grouped by enabled harness (**Antigravity**, **Claude Code**, **GitHub Copilot**, **Grok CLI**, **OpenCode**). Use <kbd>Enter</kbd> on a harness header to toggle folding, or <kbd>h</kbd> / <kbd>←</kbd> and <kbd>l</kbd> / <kbd>→</kbd> to collapse/expand harness groups.
- **Bundled Customization Inspection**: Automatically inspects each plugin's `install_path` manifest (`plugin.json`, `.claude-plugin/plugin.json`, or `package.json`) and directory structure to extract its description plus sorted identifiers and counts of bundled **`skills`** (`skills/*`, `.agents/skills/*`), **`hooks`** (`hooks.json`, `hooks/*`), and **`MCPs`** (`mcp_config.json`, `mcp.json`, `.mcp.json`).
- **Native Toggling & OpenCode Retention**: Pressing <kbd>Space</kbd> or <kbd>Enter</kbd> on a plugin updates its native harness configuration atomically (preserving symlinks and `.bak` backups). For OpenCode npm plugins, toggling OFF removes the package specifier from `opencode.json` while retaining `enabled = false` in `~/.config/maga/plugins.toml` so it can be toggled back ON later.
- **Complete Native Uninstall (<kbd>d</kbd>)**: Pressing <kbd>d</kbd> (with <kbd>y</kbd>/<kbd>n</kbd> confirmation) removes the plugin from the harness's native config/registry files (including Claude's `settings.json` and `installed_plugins.json`), deletes its installed directory on disk, and prunes it from `~/.config/maga/plugins.toml`.

---
### 3. Skills (<kbd>5</kbd>)

A thin wrapper over the [`skills`](https://skills.sh) CLI (`bunx skills`, falling back to `npx -y skills`; override the launcher with `MAGA_SKILLS_CMD`). The CLI keeps ownership of the canonical copy in `~/.agents/skills` and of the per-agent links (`~/.claude/skills`, `~/.gemini/config/skills`, ...); maga never writes those paths itself.

- **Search & install**: <kbd>f</kbd> runs `skills find`, <kbd>Enter</kbd> installs the highlighted result for every harness enabled in `settings.toml`. <kbd>a</kbd> installs a package by name (`owner/repo` or `owner/repo@skill`). <kbd>Tab</kbd> in either dialog switches between **global** (`-g`) and **project** (the directory `maga` was started in).
- **Per-harness activation**: the list shows one column per harness (`AGY CLD GHC GRK OPC`); <kbd>h</kbd>/<kbd>l</kbd> pick a column and <kbd>Space</kbd> unlinks (`skills remove -a`) or relinks (`skills add <source> -a`) the skill for that harness. Relinking needs the source recorded by the CLI, so hand-made skills can be unlinked but not relinked.
- All CLI calls run on a worker thread; the title shows the running operation.

#### Skills bucket (`~/.config/maga/skills.toml`)

Declare the skills you want on every harness; `maga skills` makes the machine match. Sources are `owner/repo` (GitHub) or a git URL (`git@host:team/repo.git`, `ssh://…`, `https://…`, for private Bitbucket, GitLab and the like; your own git credentials are used) for the `skills` CLI (skills.sh discovers skills under a repo's top-level `skills/` dir).

```toml
# strict = true          # also flag global skills that are not listed here

[[skills]]
source = "akrista/rockery"      # owner/repo
names = ["rockery-wiki"]        # optional filter; omit for every skill in the repo
ref = "main"                    # optional branch, tag or commit; pinned entries are never updated
harnesses = ["claude", "grok"]  # optional; default: every harness enabled in settings.toml

[[skills]]
source = "owner/repo"
global = false                  # optional (default true): saved for projects, not installed globally
```

```bash
maga skills check              # read-only drift report; exit 0 converged, 1 drift, 3 error
maga skills sync               # install and link what is missing (`sync --check` = `check`)
maga skills sync --update      # also move unpinned skills to their newest upstream commit
maga skills update             # same as `sync --update`
```

- Drift = **missing** (not installed), **not linked** for a wanted harness, **linked but not wanted**, **outdated** (from `skills check -g`, unpinned entries only). Skills outside the bucket are reported as *unmanaged* and are never removed.
- **Catalog**: `global = false` entries are a saved list for later use in projects. `check` and `sync` neither require nor install, relink or update them. One that is installed globally anyway is reported (never drift, even with `strict`) and left alone. maga 0.14.2 and older reject the `global` key.
- Everything goes through `bunx skills` / `npx -y skills` (override with `MAGA_SKILLS_CMD`); without bun or Node, maga exits 3 with a clear message. Global scope only.
- MCP: `check_skills_bucket` (read) and `sync_skills_bucket` (needs `MAGA_MCP_MUTATIONS=1`; optional `update`). Override the file with `--skills-config`.

### Project scope (`.maga/project.toml`)

Everything above is global. Run `maga project ...` inside a repository (any subfolder, up to the git root) to declare what *that project* uses. Commit `.maga/project.toml` and `skills-lock.json`; maga git-ignores the generated MCP files.

```toml
profile = "work"                # optional: a reusable set from profiles.toml
wikis = ["rockery"]             # optional hint for agents: wikis worth searching here

[mcps]
include = ["context7", "db-*"]  # names or globs from the global registry (mcp.toml)
exclude = ["spotify"]

[plugins]                       # installed plugins, Claude Code and Copilot CLI only
include = ["ponytail"]          # name, name@marketplace or glob
exclude = ["notion@*"]

[harnesses]
grok = false                    # opt a harness out of this project (MCP files and skills)

[[skills]]                      # same shape as skills.toml
source = "owner/repo"
names = ["a-skill"]
ref = "v1.2"                    # pinned entries never update

[servers.tracker]               # optional: same shape as an mcp.toml entry
transport = "stdio"
command = "tracker-mcp"
env = { TRACKER_TOKEN = "${TRACKER_TOKEN}" }
```

**Personal overrides**: `.maga/project.local.toml` (optional, `sync` git-ignores it) accepts `[mcps]`, `[plugins]` and `[harnesses]` and wins over `project.toml`: a local `exclude` drops a server or plugin the project includes, a local `include` brings back one it excludes.

**Server definitions**: `[servers.<name>]` lets a teammate whose catalog lacks an included server set it up. A cloned repository is untrusted and a definition can run any command, so:

- Only `maga project sync` on a terminal can add one, after showing the command, args, URL, env and headers and getting a `y`. Without a terminal or a yes nothing is added, the server is reported as missing and the rest still syncs. The MCP tools never add servers.
- It is appended to your `mcp.toml` globally disabled. An entry you already have is never changed; `check` notes if it differs.
- `env` and `headers` values must be `${VAR}` references (headers may start with `Bearer`, `Basic` or `Token`). Recognizable literal secrets in `args` or `url` are rejected too, but a bare positional token cannot be detected.
- **Older maga versions reject a `project.toml` that has `[servers]`**, so upgrade everyone who shares the repository first.

`maga project add <owner/repo[@skill][#ref]>` installs a skill at project scope and appends it to `project.toml`, keeping the file's comments and layout (nothing is recorded if the install fails). If the source is not in `skills.toml`, maga offers to save it there with `global = false`: it asks `y/N` on a terminal, `--save` / `--no-save` answer in advance, and without a terminal or a flag nothing is saved. `maga project sync --update` keeps it up to date like any other project skill.

`wikis` is only a hint for agents: `maga project check` notes names that are not registered in `wikis.toml`, and `sync` ignores the list.

`profiles.toml` profiles are now reusable sets: `mcps = [...]` (alias of the older `include`, which keeps working), `exclude`, and `skills = ["owner/repo", "owner/repo@skill", "owner/repo#ref"]`. A project entry for the same skill source replaces the profile's. A profile with no `mcps`/`include` adds no servers to a project.

```bash
maga project init [--profile NAME]   # scaffold project.toml from the project's installed skills and MCP files
maga project check                   # drift report, read-only; exit 0 converged, 1 drift, 3 error
maga project add owner/repo@skill    # install a skill here and record it (--save / --no-save)
maga project sync [--update]         # write MCP files, git-ignore them, install/link skills (`sync --check` = `check`)
```

| Harness | Project MCP file written | Confidence |
| :--- | :--- | :--- |
| **Claude Code** | `.mcp.json` (`mcpServers`); approval and per-project state below | high, [docs](https://code.claude.com/docs/en/mcp) |
| **GitHub Copilot CLI** | `.github/mcp.json` (`mcpServers`; also reads `.mcp.json`; ignores `.vscode/mcp.json`) | high, [docs](https://docs.github.com/en/copilot/how-tos/copilot-cli/customize-copilot/add-mcp-servers) |
| **Antigravity** | `.agents/mcp_config.json` (`mcpServers`) | medium: older docs show other paths, [docs](https://antigravity.google/docs/ide-mcp) |
| **OpenCode** | `opencode.json` (`mcp.<name>`, or `mcp.servers.<name>` if the file already uses it) | medium: the schema changed between versions, [docs](https://opencode.ai/docs/mcp-servers/) |
| **Grok** | `.grok/config.toml` (`[mcp_servers.<name>]`) | high, [docs](https://docs.x.ai/build/features/mcp-servers) |

- Copilot CLI ignores `.github/mcp.json` when the same directory has a `.mcp.json`, which it reads instead. A server written only for Copilot (for example one with `claude = false`) therefore does not load there; `check` and `sync` say so.
- **Never a secret value**: a server that references `${VAR}` is always written as a `maga exec <name>` stub (regardless of `secrets_via_exec`), because these files live in a repository. A server holding a literal secret in `mcp.toml` is refused.
- **Ownership**: servers named by the project are (re)written, keeping any extra keys you added. Entries maga does not own are never touched; an unwanted entry is removed only if it is a `maga exec` stub or identical to what maga writes for a registry server. Files are never deleted. Harnesses disabled in `settings.toml` are skipped. A generated file already tracked by git is left out of `.gitignore` (maga says so).
- **Skills** use the `skills` CLI project scope (no `-g`), run in the project root, so `skills-lock.json` is created and refreshed there. On a fresh clone with a lock file, `skills install` restores the locked versions first. Skills outside `project.toml` are never removed.
- A server you turned off globally still works in a project that selects it, so `enabled = false` plus a project entry means "only here". A per-harness opt-out still applies.
- Project config adds servers on top of your global ones. `[mcps] exclude` also turns a globally enabled server off for this project, where the harness documents a way to (checked 2026-12-26):

| Harness | What `exclude` writes | Notes |
| :--- | :--- | :--- |
| **Claude Code** | `disabledMcpServers` in `~/.claude.json` | see below |
| **GitHub Copilot CLI** | `disabledMcpServers` in `.github/copilot/settings.local.json` (git-ignored) | 1.0.70+, trusted folder, [docs](https://docs.github.com/en/copilot/reference/copilot-cli-reference/cli-config-dir-reference) |
| **OpenCode** | complete entry in `opencode.json` with `enabled: false`, or `disabled: true` if the file uses `mcp.servers` | 2.x replaces the global entry, 1.x merges; a `.opencode/` config overrides this file, [docs](https://opencode.ai/docs/mcp-servers/), [1.x docs](https://opencode.ai/v1/docs/mcp-servers) |
| **Grok** | complete entry in `.grok/config.toml` with `enabled = false` | the project entry replaces the global one, [docs](https://github.com/xai-org/grok-build/blob/main/crates/codegen/xai-grok-pager/docs/user-guide/07-mcp-servers.md) |
| **Antigravity** | nothing: `exclude` only keeps the server out of the project file | no documented way to override a user-level server |

  A server that is off globally gets no override. Selecting it in the project again removes the override. Excluded servers that reference `${VAR}` are written as `maga exec` stubs too.
- **Claude Code per-project state** (`maga project check|sync`): Claude also tracks MCP state outside `.mcp.json`. Maga manages three lists and nothing else in them, preserving every other key:
  - `.claude/settings.local.json` `enabledMcpjsonServers`: servers maga writes to `.mcp.json` are approved here (no prompt; file is git-ignored; needs a trusted folder), and removed again when maga drops its own entry. A server you reject in `disabledMcpjsonServers` (local or shared settings) is reported, never overridden.
  - `~/.claude.json` `projects["<path>"].disabledMcpServers`: `[mcps] exclude` matches are added (turns a user-scope server off for this project); servers the project selects are removed from it (re-enabled). Names in neither set are untouched. This edits your global file, so run it while Claude Code is closed.
  - A global `maga sync` leaves the `projects` entry of any folder containing `.maga/project.toml` alone, so it cannot undo this.
  - Drift shows as `claude (...): not approved / stale approval / not disabled / still disabled`. Docs: [MCP](https://code.claude.com/docs/en/mcp), [settings](https://code.claude.com/docs/en/settings).
- MCP: `check_project` (read), `sync_project` and `init_project` (need `MAGA_MCP_MUTATIONS=1`).

#### Project plugins (`[plugins]`)

`include` and `exclude` turn **already installed** plugins on or off for this repository; `exclude` wins. `maga project sync` writes `enabledPlugins` (`"name@marketplace": true|false`) into the git-ignored local settings, which override your own user settings here:

| Harness | File | Notes |
| :--- | :--- | :--- |
| **Claude Code** | `.claude/settings.local.json` | [docs](https://code.claude.com/docs/en/plugins/loading) |
| **GitHub Copilot CLI** | `.github/copilot/settings.local.json` | [docs](https://docs.github.com/en/copilot/reference/copilot-cli-reference/cli-config-dir-reference), [example](https://docs.github.com/en/copilot/how-tos/copilot-cli/customize-copilot/plugins-finding-installing). Copilot also reads `enabledPlugins` from `.claude/settings.local.json` |
| **Grok, OpenCode, Antigravity** | not applied | `check` and `sync` say so |

- Each harness matches against what it has installed, so one name can resolve to a different ID, or to nothing (reported, nothing written). Copilot plugins installed without a marketplace have no ID to write.
- Maga records its entries in `.maga/plugins-state.local.json` (git-ignored) and only changes or removes those. An entry you set yourself is reported and left alone; dropping a name from `project.toml` undoes what maga wrote.
- **Older maga versions reject a `project.toml` that has `[plugins]`**, so upgrade everyone who shares the repository first.

### LLM wikis (`maga wiki`)

A wiki is a markdown vault (for example an Obsidian repo with its notes under `content/`) that [`qmd`](https://github.com/tobi/qmd) (`bun add -g @tobilu/qmd`) indexes so agents can search it. `~/.config/maga/wikis.toml` lists them:

```toml
[wikis.rockery]
path = "~/Documents/GitHub/rockery"            # your clone; maga never picks a location
remote = "https://github.com/you/rockery.git"  # only used by `maga wiki clone`
content_dir = "content"   # default
collection = "rockery"    # qmd collection, default: the wiki name
branch = "master"         # optional: warn when the clone is on another branch
embed = true              # default

[wikis.pangolin]          # no path: a reference repository maga clones and keeps current
remote = "https://github.com/fosrl/docs-v2"
branch = "main"           # optional: sync switches the clone to it
mask = "**/*.{md,mdx}"    # optional: files qmd indexes (default "**/*.md"); read when the collection is first registered
description = "Pangolin documentation"
```

An entry needs a `path` or a `remote`. With a `path` it is **your vault**: maga never picks a location, never clones unless you run `maga wiki clone`, and agents may write to it when it has rules (see "Wiki rules" below). With only a `remote` it is a **reference repository** (what `refs.toml` used to hold, shown in the TUI Refs tab): `maga wiki sync` clones it under `~/.local/share/maga/refs/<name>` (the `paths.refs_cache_dir`), updates it with a shallow `fetch` + `reset --hard` (it follows rewritten remote history; local edits are discarded), indexes the whole repository unless `content_dir` is set and keeps its qmd collection out of unscoped queries (`qmd collection exclude`; name it with `-c <name>` to search it). Reference repositories are read-only: `wiki_write_note` and `wiki_append_log` refuse them.

An existing `refs.toml` is imported into `wikis.toml` the first time any wiki command, the TUI or the MCP server runs, then renamed to `refs.toml.bak`; an existing wiki with the same name is kept. A ref with a custom `path` becomes a vault entry at that path covering the whole repository (`content_dir = "."`).

| Command | What it does |
| :--- | :--- |
| `maga wiki list` | Registered wikis |
| `maga wiki add <name> (--path <dir> [--remote <url>] \| --remote <url>) [--description ..] [--content-dir ..] [--collection ..] [--branch ..] [--no-embed]` | Write the entry to `wikis.toml` |
| `maga wiki check [name]` | Read-only: path and git repo, branch, ahead/behind (as of the last fetch, no fetch is done), qmd installed, collection registered for the right folder, index stale versus the files (count and modification times), embeddings pending |
| `maga wiki sync [name] [--pull]` | Optional `git pull --ff-only` (skipped unless the work tree is clean), register the collection if missing, `qmd update`, then `qmd embed` when `embed` is on and documents are pending. Reference repositories are cloned or updated first (`--pull` does not apply) and excluded from unscoped queries. `--check` = `check` |
| `maga wiki clone <name>` | `git clone` the `remote` into `path` (refuses a non-empty folder); for a reference repository, clone or refresh its cache copy |
| `maga wiki describe <name>` / `rules-check <name>` | See "Wiki rules" below |

Exit codes as `maga skills check`: 0 converged, 1 drift, 3 error. The index age is read from qmd's SQLite file (`INDEX_PATH`, else `$XDG_CACHE_HOME/qmd/index.sqlite`). MCP: `check_wikis` (read), `sync_wikis` (needs `MAGA_MCP_MUTATIONS=1`; optional `name`, `pull`). Writing notes: see below.

#### Wiki rules: letting agents write notes (`.maga/wiki.toml`)

Agents in any project can create notes in a registered wiki through MCP without loading the vault's skills: the conventions live **in the vault**, in a committed `<wiki path>/.maga/wiki.toml`, and maga enforces them. Only vaults registered with a `path` and that file accept writes: without it the write tools fail with instructions to create it, and reference repositories (no `path`) are always refused; reads (`check_wikis`, `wiki_describe`) never need writing rights.

| Section | Keys |
| :--- | :--- |
| `[privacy]` (required) | `private_root`: folder (relative to the wiki path) whose content is private. A note **outside** it may not link to or mention `private/` paths (`content/private/...` or `private/...`): the write is refused. `forbidden_write_roots`: folders never written. `check_exclude` (optional): files or folders `rules-check` skips, e.g. docs that explain where private notes go; it never loosens what agents may write. Everything must stay inside `content_dir`; hidden folders are refused |
| `[[types]]` | `name` (lowercase-hyphens), `description` (one line), `public_dir` and/or `private_dir` (folder templates), `filename` (default `{slug}`, no extension), `default_visibility` (`public`/`private`; default private if `private_dir` exists), `required_frontmatter` (list), `template` (frontmatter defaults; the agent's `fields` win), `append_only` (an existing note only gets the body appended, never replaced) |
| `[log]` | `path` (under `private_root`), `format` (default `## [{date}] {kind} | {title}`) |

Placeholders: `{yyyy}` `{mm}` `{dd}` `{date}` come from `fields.date` (default today); `{slug}` from `fields.slug` or the title; `{category}` and `{entity}` must be passed in `fields`. Every substituted part must be lowercase letters, digits and hyphens, so `..`, slashes, dots, spaces and Windows reserved names cannot get into a path. Writes also refuse symlinked folders and any path whose canonical form leaves the content dir; the file is written atomically, never over an existing note unless `overwrite=true`.

```toml
# .maga/wiki.toml  (a Rockery-like vault)
[privacy]
private_root = "content/private"
forbidden_write_roots = ["content/skills", "content/quartz-docs"]

[log]
path = "content/private/log.md"
format = "## [{date}] {kind} | {title}"

[[types]]
name = "topic"
description = "Deep-dive reference note (man-page style)"
public_dir = "content/topics/{category}"
required_frontmatter = ["title", "date", "tags"]

[types.template]
date = "{date}"
tags = []

[[types]]
name = "daily"
description = "Learning log of one day; a second entry the same day is appended"
public_dir = "content/daily/{yyyy}/{mm}"
private_dir = "content/private/daily/{yyyy}/{mm}"
filename = "{date}-{slug}"
default_visibility = "private"
required_frontmatter = ["title", "date", "tags"]
append_only = true

[types.template]
date = "{date}"
tags = []

[[types]]
name = "idea"
description = "Half-baked concept or brainstorm"
public_dir = "content/ideas"
private_dir = "content/private/ideas"
default_visibility = "private"
required_frontmatter = ["title", "date", "tags"]

[types.template]
date = "{date}"
tags = []

[[types]]
name = "project"
description = "Long-form documentation of a sustained project"
public_dir = "content/projects/{slug}"
private_dir = "content/private/projects/{slug}"
filename = "index"
default_visibility = "private"
required_frontmatter = ["title", "date", "tags"]

[types.template]
date = "{date}"
tags = []

[[types]]
name = "task"
description = "Tracked task; status is active, pending, blocked or done"
public_dir = "content/tasks/{entity}"
private_dir = "content/private/tasks/{entity}"
default_visibility = "private"
required_frontmatter = ["title", "status", "tags"]

[types.template]
status = "pending"
tags = []
```

| Command / tool | |
| :--- | :--- |
| `maga wiki describe <name>` / MCP `wiki_describe` (read) | The layout an agent needs, under about 60 lines: types, where each goes, required frontmatter, privacy rules, log |
| `maga wiki rules-check <name>` | Read-only: validates the rules file and lists existing notes outside `private_root` that mention private paths (exit 1 if any) |
| MCP `wiki_write_note` (`wiki`, `type`, `title`, `body`; optional `fields`, `visibility`, `overwrite`) | Computes the path from the type, validates, writes atomically, returns the path. Needs `MAGA_MCP_MUTATIONS=1` |
| MCP `wiki_append_log` (`wiki`, `kind`, `title`, `details`) | Appends an entry to the private log. Needs `MAGA_MCP_MUTATIONS=1` |

After a write maga runs `qmd update` if `qmd` is installed and the wiki's collection is registered (never `qmd embed`; `maga wiki sync` does that). Otherwise the result says the index is stale. Maga never commits, pushes or pulls: you review the git diff.

### Dependency check (`maga doctor`)

Reports what is installed, with versions where cheap: `git`, `bun`, `node`, `npx`, how the `skills` CLI would run (`bunx skills`, `npx -y skills` or `MAGA_SKILLS_CMD`; nothing is installed or executed), `qmd`, and the recommended `pandoc` and `defuddle`. Items become required when something needs them: `qmd` with registered wikis, the skills CLI with a `skills.toml`, `git` always, and the command of every enabled stdio MCP server (the Windows `cmd /c` wrapper is looked through; `.cmd`/`.exe` shims resolve via `PATHEXT`). The last line is a single install suggestion for everything missing (scoop on Windows, apt/curl elsewhere, `bun add -g` for qmd and defuddle). Exit 0 when no required item is missing, 1 otherwise, 3 on error. MCP: `doctor` (read).

### Usage report (`maga usage [--days N]`)

Read-only: calls and last use per MCP server and skill over the last N days (default 30), from Claude Code and GitHub Copilot session logs, including never used ones, so you know what to prune. Only names and dates are printed.

### Secret delivery (per harness)

`~/.config/maga/.env.local` is the only place `maga` keeps secret values. When syncing, `${VAR}` references in `mcp.toml` are delivered like this (documentation checked 2026-11-27):

| Harness | What `maga` writes | Source |
| :--- | :--- | :--- |
| **Claude Code** | `${VAR}` in `~/.claude.json`; the value in the `env` block of `~/.claude/settings.json`, which Claude Code copies into its process environment | [MCP: env var expansion](https://code.claude.com/docs/en/mcp), [env vars: settings files](https://code.claude.com/docs/en/env-vars) |
| **OpenCode** | `{file:~/.config/maga/secrets/VAR}` in `env`/`headers` (one owner-only file per secret, no trailing newline); `url`/`command`/`args` are resolved to literals because the docs only show substitution for `environment` and `headers` | [Config: variables](https://opencode.ai/docs/config/), [MCP servers](https://opencode.ai/docs/mcp-servers/) |
| **Antigravity** | The literal value in `~/.gemini/config/mcp_config.json`: its MCP docs describe no expansion or env file | [Antigravity MCP](https://antigravity.google/docs/mcp) |
| **GitHub Copilot CLI** | The literal value in `~/.copilot/mcp-config.json`: `${VAR}` is documented only against the host environment, with no env file | [Copilot CLI MCP](https://docs.github.com/en/copilot/how-tos/copilot-cli/customize-copilot/add-mcp-servers), [MCP configuration reference](https://code.visualstudio.com/docs/copilot/reference/mcp-configuration) |
| **Grok** | The literal value in `~/.grok/config.toml`: `${VAR}` is documented only against the environment, with no env file | [Grok Build MCP servers](https://docs.x.ai/build/features/mcp-servers) |

Harnesses in the last three rows have no documented way to read a secret from a file, so their config holds the value itself. `maga` flags this in the status line after a sync and in the **Harness** view (`6`). Two points the docs do not state: that Claude Code resolves `${VAR}` in `~/.claude.json` from the `settings.json` `env` block, and that OpenCode accepts `{file:…}` inside MCP fields (it documents the syntax for config strings in general). Values are only added to `settings.json` and the `secrets/` files, never removed.

### `maga exec <server>`

Launches a server from `mcp.toml` with `${VAR}` placeholders resolved at launch, so a harness config can hold just `maga exec <server>` and no secret. Values come from the environment, then `.env.local`, then `secrets/<VAR>` (one trailing newline stripped; this file also fills variables that have a `${VAR:-default}`, beating the default). stdin/stdout/stderr are passed through and the server's exit code becomes maga's. The program is spawned directly, never through a shell (on Windows it is resolved via `PATHEXT`, e.g. `npx` to `npx.cmd`), and on Windows the server dies with maga. Prefer `${VAR}` in `env`: a value in `args` is visible in the process list, and `maga exec` warns about it.

**Remote (HTTP) servers.** `maga exec <server>` also works for a server with a `url`: maga acts as a stdio MCP server towards the harness (one JSON-RPC message per line on stdin/stdout) and forwards each message as a Streamable HTTP POST to the `url`, with `headers` and `url` resolved from the same sources as above. It sends `Accept: application/json, text/event-stream`, keeps the `Mcp-Session-Id` from the initialize response, handles JSON and SSE replies (one JSON message per stdout line), prints nothing for notifications (HTTP 202), answers a failed request with a JSON-RPC error (`-32000`, status code only), and on stdin EOF sends a `DELETE` for the session and exits 0. Errors and logs never include header values. Limits: no standalone GET stream for server-initiated messages outside a reply, no resumption of dropped SSE streams, no OAuth flow (use a static header).

| Exit code | Meaning |
| :--- | :--- |
| 78 | Configuration problem: missing variable, unreadable or invalid `mcp.toml` |
| 127 | Unknown server, no `command`, or program not found |
| 126 | Program found but cannot be executed, or an argument cannot be passed safely to a `.cmd`/`.bat` script |
| other | Exit code of the server itself (these three values can also come from a server) |

**OS keyring.** `maga secret import <VAR>` moves a value from `.env.local` into Windows Credential Manager, macOS Keychain or the Linux Secret Service, leaving `VAR="keyring:"` behind; `maga secret set <VAR>` stores a new one from a hidden prompt or stdin, and `maga secret remove <VAR>` deletes it. This removes the value from `.env.local` only: harnesses still receive it in their own files on sync unless they use exec mode. On Linux a Secret Service (GNOME Keyring, KWallet) must be running and unlocked, otherwise the variable is reported as missing.

**Opt-in exec mode.** Set `secrets_via_exec = true` under `[tools.<harness>]` in `settings.toml` and every server (stdio or remote) that references `${VAR}`s is written as `<absolute path of this maga binary> exec <server>` with no env or secret-bearing args; `maga exec` resolves the values at launch. `maga` never removes existing `settings.json` `env` entries or literals: `--check`, `--sync` and the `check_drift`/`sync` tools report `plaintext secrets remain in <file>: N entries (names)` instead.


## Quick Start

### Install & Run

**Option 1 — Install Script (Linux, macOS, Windows) — Recommended**

One polyglot [`install.ps1`](install.ps1) (Bash + PowerShell) downloads the latest prebuilt release, verifies its SHA-256 against `SHA256SUMS`, installs it to `~/.local/bin` (Windows: `%LOCALAPPDATA%\maga\bin`, added to your user `PATH`), and warns about any other `maga` shadowing it on `PATH`. No Rust toolchain required.

```bash
# Linux / macOS
curl -fsSL https://raw.githubusercontent.com/akrista/maga/master/install.ps1 | bash
```

```powershell
# Windows (PowerShell)
irm https://raw.githubusercontent.com/akrista/maga/master/install.ps1 | iex
```

Pin a release with `MAGA_VERSION=v0.4.2` (or `--version v0.4.2`); override the destination with `MAGA_INSTALL_DIR`. If `maga` is already installed, re-running the script simply delegates to `maga --update`; add `--force` to reinstall.

> **Upgrading:** use `maga update` (alias of `maga --update`). It replaces the binary in place, even while an agent is running `maga serve` as an MCP server on Windows, where `cargo install` fails because the running `maga.exe` is locked. Running agents keep the old version until restarted.

**Option 2 — Manual Archive or `cargo-binstall`**

Download the archive for your platform (`x86_64-unknown-linux-musl`, `aarch64-unknown-linux-musl`, `x86_64-apple-darwin`, `aarch64-apple-darwin`, or `x86_64-pc-windows-msvc`) from [**GitHub Releases**](https://github.com/akrista/maga/releases), or:

```bash
cargo binstall --git https://github.com/akrista/maga maga
```

**Option 3 — Install from GitHub via Cargo (Rust 1.88+)**

```bash
cargo install --git https://github.com/akrista/maga
maga
```

**Option 4 — Build from a Local Clone**

```bash
git clone https://github.com/akrista/maga.git
cd maga
cargo install --path .
maga
```

### CLI Usage & Path Overrides

```bash
# Override individual config or harness file paths
maga \
  --config ~/.config/maga/settings.toml \
  --mcp-config ~/.config/maga/mcp.toml \
  --plugins-config ~/.config/maga/plugins.toml \
  --agy-config ~/.gemini/config/mcp_config.json \
  --claude-config ~/.claude.json \
  --copilot-config ~/.copilot/mcp-config.json \
  --grok-config ~/.grok/config.toml \
  --opencode-config ~/.config/opencode/opencode.json

# Print reconciled MCP server status in plain text and exit without launching the TUI
maga --dump

# Check if harnesses are converged with mcp.toml (read-only, exit 0 = in sync, 1 = drift, 2 = conflict)
maga --check

# Synchronize canonical MCPs to all enabled harnesses non-interactively (fails fast on conflict)
maga --sync

# Authoritatively push mcp.toml to all harnesses, overriding conflicts
maga --sync --force

# Check if a newer version of maga is available on GitHub Releases
maga check-update

# Automatically download, verify, and replace maga in-place with the latest release
maga update
```

| Flag | Default / Behavior |
| :--- | :--- |
| `--config <CONFIG>` | Override general `maga` config path (`~/.config/maga/settings.toml`; a `.local.toml` sibling holds machine-specific values) |
| `--mcp-config <MCP_CONFIG>` | Override canonical MCP registry path (`~/.config/maga/mcp.toml`) |
| `--plugins-config <PLUGINS_CONFIG>` | Override per-harness plugins ledger path (`~/.config/maga/plugins.toml`) |
| `--agy-config <AGY_CONFIG>` | Override Antigravity config path (`~/.gemini/config/mcp_config.json`) |
| `--claude-config <CLAUDE_CONFIG>` | Override Claude Code config path (`~/.claude.json`) |
| `--copilot-config <COPILOT_CONFIG>` | Override GitHub Copilot config path (`~/.copilot/mcp-config.json`) |
| `--grok-config <GROK_CONFIG>` | Override Grok CLI config path (`~/.grok/config.toml`) |
| `--opencode-config <OPENCODE_CONFIG>` | Override OpenCode config path (`~/.config/opencode/opencode.json`) |
| `--skills-config <SKILLS_CONFIG>` | Override the skills bucket path (`~/.config/maga/skills.toml`) |
| `--dump` | Print reconciled MCP server status (`✓` enabled, `○` disabled, `!` conflict) in plain text and exit (also used automatically when `stdout` is piped/non-TTY) |
| `--check` | Verify whether canonical state and harnesses are converged without writing any files (exit 0 = converged, 1 = drift, 2 = conflict) |
| `--sync` | Reconcile and synchronize canonical MCPs to all enabled harnesses non-interactively, failing fast on conflicts (exit 0 = synced, 2 = conflict) |
| `--force` | Combined with `--sync`: authoritatively push `mcp.toml` to all enabled harnesses, overriding conflicts |
| `check-update` (`--check-update`) | Query GitHub Releases for a newer version of `maga` and print status without modifying files |
| `update` (`--update`) | Download the matching release archive, verify its SHA-256 checksum, and upgrade the binary in-place |
| `--serve` | Run maga as an MCP server over stdio (JSON-RPC 2.0): agents can list, probe, drift-check, toggle and sync MCP servers conversationally |
| `skills check` / `skills sync [--update]` / `skills update` | Verify or apply the skills bucket (`skills.toml`) through the `skills` CLI; see [Skills bucket](#skills-bucket-configmagaskillstoml) |

### Using maga as an MCP server

Register maga itself in any harness's MCP config. Read tools are always available; tools that change files or install software require opt-in via `MAGA_MCP_MUTATIONS=1` and are hidden otherwise:

```json
{
  "mcpServers": {
    "maga": {
      "command": "maga",
      "args": ["--serve"],
      "env": { "MAGA_MCP_MUTATIONS": "1" }
    }
  }
}
```

| `-h`, `--help` | Print CLI help information |
| `-V`, `--version` | Print version information |

---

## Keyboard Shortcuts

### Workspace Navigation & Actions

| Key | Action |
| :--- | :--- |
| <kbd>Tab</kbd> / <kbd>Shift+Tab</kbd> · <kbd>1</kbd>..<kbd>6</kbd> | Switch workspace section: **MCPs (`1`)**, **Plugins (`2`)**, **Guidelines (`3`)**, **Refs (`4`, the reference repositories of `wikis.toml`)**, **Skills (`5`)**, **Harness (`6`)** |
| <kbd>Tab</kbd> (terminals ≥ 120 cols) | Toggle focus between the **left sidebar** and the content. In the sidebar <kbd>j</kbd>/<kbd>k</kbd>/<kbd>g</kbd>/<kbd>G</kbd> switch section live; <kbd>Enter</kbd>/<kbd>Tab</kbd>/<kbd>l</kbd> return to the content. Narrower terminals keep the header tabs and the <kbd>Tab</kbd> section cycle |
| <kbd>j</kbd> / <kbd>k</kbd> / <kbd>↑</kbd> / <kbd>↓</kbd> | Navigate active list (or scroll `DETAILS` tools when `t` focus is active) |
| <kbd>PgUp</kbd> / <kbd>PgDn</kbd> / <kbd>Ctrl+u</kbd> / <kbd>Ctrl+d</kbd> | Jump 10 rows up / down |
| <kbd>g</kbd> / <kbd>G</kbd> / <kbd>Home</kbd> / <kbd>End</kbd> | Jump to first / last row |
| <kbd>Space</kbd> | Toggle selected MCP server (globally) or plugin (per-harness) ON / OFF |
| <kbd>Enter</kbd> | Toggle selected item ON / OFF, or fold/unfold a harness group header in **Plugins** |
| <kbd>h</kbd> / <kbd>l</kbd> / <kbd>←</kbd> / <kbd>→</kbd> | Collapse / expand harness plugin group headers in **Plugins** view |
| <kbd>/</kbd> | Enter live-filter mode (multi-token & `key:value` search for active section) |
| <kbd>p</kbd> / <kbd>P</kbd> | Run live MCP health & `tools/list` probe on selected server (`p`) or all servers (`P`) |
| <kbd>t</kbd> | Toggle scroll focus on the `DETAILS` exposed tools pane (`MCPs` view) |
| <kbd>a</kbd> / <kbd>e</kbd> | Add a new MCP server / Edit the selected server via guided in-TUI form |
| <kbd>E</kbd> | Open the selected MCP server in `$VISUAL` / `$EDITOR` as a validated TOML snippet |
| <kbd>d</kbd> | Delete selected MCP server across harnesses or uninstall selected plugin from disk & configs (<kbd>y</kbd>/<kbd>n</kbd>) |
| <kbd>c</kbd> | Open the grouped-variant **Conflict Resolution** modal |
| <kbd>m</kbd> | Toggle the high-resolution **Maga Hero Showcase (`54×22` Unicode Braille)** panel |
| <kbd>b</kbd> | Toggle **Background-Only (`hide_ui`)** mode (hide foreground UI to view full-screen Riverflow art) |
| <kbd>o</kbd> | Open the interactive **Options (`settings.toml`)** modal |
| <kbd>r</kbd> / <kbd>R</kbd> | Reload & reconcile configs from disk now / Toggle periodic auto-refresh on or off |
| <kbd>s</kbd> | Force push in-memory canonical registry to disk now (Guidelines: sync links · Refs: update all refs in the background) |
| <kbd>h</kbd> / <kbd>l</kbd> · <kbd>Space</kbd> · <kbd>f</kbd> · <kbd>a</kbd> | **Skills** view: focus harness column · enable / disable the skill for it · search skills.sh and install · install by name (<kbd>Tab</kbd> in the dialog: global ⇄ project) |
| <kbd>6</kbd> · <kbd>Space</kbd> · <kbd>e</kbd>/<kbd>Enter</kbd> · <kbd>H</kbd> | **Harness** view (also one sidebar row per harness): list the MCPs as that harness sees them · force the selected MCP on/off for it only (second press returns to inheriting) · open its MCP config in `$EDITOR` · enable/disable syncing with the harness |
| <kbd>4</kbd> · <kbd>s</kbd> / <kbd>u</kbd> / <kbd>r</kbd> | **Refs** view: update all / the selected ref (shallow `fetch` + `reset --hard` in a worker thread, so the UI stays responsive; each repo shows its own ✓/✗ and time) · reload the registry and re-read every clone. The inspector shows branch, commit, date, whether the work tree is dirty and whether the clone is shallow. Clones are caches: local edits are discarded on update, so avoid committing or reverting inside them |
| <kbd>4</kbd> · <kbd>c</kbd> | **Ref conflicts**: a ref conflicts when `wikis.toml` pins a `branch` the clone is not on, or its `url` differs from the clone's `origin` (equivalent forms such as `ssh`/`https` or a trailing `.git` do not count). `s`/`u` skip conflicted refs instead of moving them; <kbd>c</kbd> opens a resolver: <kbd>t</kbd> follows `wikis.toml` (switch the branch or re-point `origin` and update), <kbd>c</kbd> follows the clone (writes its branch or URL into `wikis.toml`; rewriting the file drops its comments), <kbd>Esc</kbd> skips. For URLs, maga hints which one's repo name fits the folder name, but the choice is yours. Without a pinned `branch`, an update stays on the branch the clone is on |
| <kbd>L</kbd> | Open the **message log**: every status message of the session with its time and level (info / warning / error), newest first; <kbd>j</kbd>/<kbd>k</kbd> scroll, <kbd>g</kbd>/<kbd>G</kbd> jump, <kbd>Esc</kbd> closes. Long messages are cut with `…` in the status line and read in full here |
| <kbd>?</kbd> | Open Keyboard Shortcuts & ASCII Witch splash modal |
| <kbd>q</kbd> / <kbd>Ctrl+C</kbd> | Quit `maga` |

### Modal & Editor Controls

| Modal | Keys |
| :--- | :--- |
| **Add / Edit Form (`a` / `e`)** | <kbd>Tab</kbd> / <kbd>Shift+Tab</kbd> navigate fields · <kbd>Space</kbd> / <kbd>←</kbd> / <kbd>→</kbd> toggle `stdio` vs `http` or `enabled` · <kbd>Ctrl+e</kbd> edit in `$EDITOR` · <kbd>Enter</kbd> save & sync · <kbd>Esc</kbd> cancel |
| **Conflict Resolution (`c`)** | <kbd>1</kbd>..<kbd>9</kbd> keep numbered variant & sync all enabled harnesses · <kbd>E</kbd> merge in `$EDITOR` · <kbd>s</kbd> / <kbd>Esc</kbd> skip for now · unresolved-env conflicts have no variants: set the missing env vars (or <kbd>E</kbd> to inline a literal) and they clear on reload |
| **Options (`o`)** | <kbd>j</kbd> / <kbd>k</kbd> / <kbd>Tab</kbd> select setting · <kbd>Space</kbd> / <kbd>←</kbd> / <kbd>→</kbd> (or <kbd>-</kbd> / <kbd>+</kbd> on interval) cycle value · <kbd>Enter</kbd> save to `settings.toml` · <kbd>Esc</kbd> cancel |

---

## Live Filtering & Search Syntax

Press <kbd>/</kbd> in the workspace to filter the active section (**MCPs** or **Plugins**) in real time (<kbd>Enter</kbd> locks the filter, <kbd>Esc</kbd> clears it). Multiple whitespace-separated tokens are combined with logical `AND`.

### MCP Servers (`1`) Filter Qualifiers

| Qualifier | Target Field | Examples |
| :--- | :--- | :--- |
| *(unprefixed)* | Name, description, status, transport, or endpoint | `enabled stdio npx`, `conflict`, `context7` |
| `is:<state>` / `status:<state>` | Server state (`on`/`enabled`/`active`, `off`/`disabled`/`inactive`, `conflict`/`conflicted`) | `is:enabled`, `is:off`, `status:conflict` |
| `type:<kind>` / `transport:<kind>` | Transport protocol (`stdio` or `http`) | `type:stdio`, `transport:http` |
| `cmd:<text>` / `url:<text>` / `endpoint:<text>` | Command + arguments (`stdio`) or URL (`http`) | `cmd:npx`, `url:mcp.context7.com` |
| `name:<text>` | Server identifier only | `name:sqlite-mcp`, `name:github` |
| `desc:<text>` / `description:<text>` | Server description / notes only | `desc:docs`, `description:laravel` |

### Harness Plugins (`2`) Filter Qualifiers

| Qualifier | Target Field | Examples |
| :--- | :--- | :--- |
| *(unprefixed)* | Plugin ID, display name, harness, kind, source, description, or bundled item names | `claude`, `npm`, `openspec` |
| `is:<state>` / `status:<state>` | Plugin state (`on`/`enabled`/`active`, `off`/`disabled`/`inactive`) | `is:enabled`, `is:off` |
| `harness:<name>` / `tool:<name>` | Owning harness (`antigravity`/`agy`, `claude`, `copilot`, `grok`, `opencode`) | `harness:claude`, `tool:opencode` |
| `type:<kind>` / `kind:<kind>` / `source:<text>` | Plugin kind (`plugin`, `npm`, `local`) or source/marketplace | `type:npm`, `source:official` |
| `name:<text>` / `id:<text>` | Plugin identifier or display name | `name:superpowers`, `id:context7` |
| `desc:<text>` / `description:<text>` | Plugin manifest description | `desc:workflow`, `description:git` |
| `skill:<text>` / `hook:<text>` / `mcp:<text>` | Bundled skill, hook, or MCP server identifier | `skill:brainstorming`, `hook:pre-tool`, `mcp:playwright` |

---

## Configuration Files

`maga` cleanly separates canonical MCP server definitions (`mcp.toml`), per-harness plugin state (`plugins.toml`), and portable UI/tool settings (`settings.toml`) and machine-specific overrides (`settings.local.toml`).

> [!NOTE]
> If `~/.config/maga/mcp.toml` does not exist on startup and `~/.config/maga/config.toml` (the pre-split settings file) contains a legacy `[mcps]` table, `maga` automatically migrates those servers into `mcp.toml` and retires `config.toml` to `config.toml.bak`.

### 1. Canonical MCP Registry (`~/.config/maga/mcp.toml`)

```toml
[mcps.context7]
enabled = true
description = "Up-to-date library documentation lookup"
transport = "http"
url = "https://mcp.context7.com/mcp"

[mcps.context7.headers]
CONTEXT7_API_KEY = "your-api-key"

[mcps.filesystem]
enabled = true
transport = "stdio"
command = "npx"
args = ["-y", "@modelcontextprotocol/server-filesystem", "/home/user/projects"]

[mcps.filesystem.env]
NODE_ENV = "production"
```

| Tool | Mutating | What it does |
| :--- | :---: | :--- |
| `list_servers` | | Canonical MCP servers with enabled state, per-harness state, masked endpoint and conflicts |
| `probe_server` | | Real MCP handshake against one or all servers |
| `check_drift` | | Whether every enabled harness matches the registry, without writing |
| `list_harnesses` | | Per harness: synced or not, config file, active servers, plugin counts, how secrets reach it (and which servers must keep literal secrets) |
| `list_plugins` | | Plugins per harness (enabled, kind, version) |
| `list_secrets` | | Secret **names** only: referenced `${VAR}`s, who uses them, whether each is defined, and servers still holding literal secrets |
| `list_skills` | | Installed skills (global and current project) and the harnesses they are active for |
| `search_skills` | | Search skills.sh (sends the query to that service) |
| `toggle_server` | yes | Enable or disable a server and sync |
| `sync` | yes | Reconcile and sync to all enabled harnesses (`force` overrides conflicts) |
| `set_server_harness` | yes | Force a server on, off or back to inheriting for ONE harness, then sync |
| `install_skill` | yes | Install `owner/repo[@skill]` through the `skills` CLI (strictly validated: no URLs, paths or options) |
| `set_skill_harness` | yes | Link or unlink an installed skill for one harness |
| `check_skills_bucket` | | Drift between `skills.toml` and the installed skills (missing, not linked, outdated, unmanaged) |
| `check_wikis` | | LLM wiki health: git state, qmd collection, stale index, pending embeddings |
| `sync_wikis` | yes | Register the qmd collection, `qmd update`/`embed` (optional `pull`: fast-forward only, clean tree only) |
| `wiki_describe` | | Layout and rules of a wiki from its committed `.maga/wiki.toml` |
| `wiki_write_note` | yes | Create or append a note in a wiki under the vault rules |
| `wiki_append_log` | yes | Append to the wiki's private log |
| `doctor` | | Which of git, bun/npx, the skills CLI, qmd, pandoc, defuddle and enabled MCP server commands are missing |
| `sync_skills_bucket` | yes | Install and link the bucket through the `skills` CLI (`update` also moves unpinned skills to newest upstream) |

Secret **values** are never returned: endpoints, flags and URL credentials are masked, and every response is scrubbed of the values in `.env.local` and of any secret still literal in the registry. Deliberately not exposed: adding or deleting servers (it would let an agent register an arbitrary command), plugin uninstall, skill removal, guidelines, self-update and settings. Those stay in the TUI.

### 2. Per-Harness Plugin Ledger (`~/.config/maga/plugins.toml`)

Automatically maintained as `maga` discovers and toggles plugins across enabled harnesses, and used to retain disabled OpenCode package specifiers so they can be re-enabled at any time:

```toml
[claude."superpowers@superpowers-marketplace"]
enabled = true
kind = "bundle"
source = "superpowers-marketplace"
version = "4.1.1"

[opencode."opencode-antigravity-auth@1.6.0"]
enabled = false
kind = "npm"
source = "opencode.json"
version = "1.6.0"
```

### 3. Application Configuration (`~/.config/maga/settings.toml`)

Press <kbd>o</kbd> inside the TUI to modify and persist these settings interactively, or edit `~/.config/maga/settings.toml` directly. Missing standard keys are auto-populated on startup while preserving custom user keys:
Machine-specific values (harness `config_path` overrides that differ from the default, and the external `editor`) are written to `~/.config/maga/settings.local.toml` instead, which is layered over `settings.toml`. `maga` does not create a `.gitignore` there: if you version `~/.config/maga`, ignore `settings.local.toml`, `.env.local`, `secrets/` and `*.bak` yourself. A pre-split `config.toml` is migrated automatically and kept as `config.toml.bak`.

```toml
# [ui] Visual theme, 3-tier mascot layers, and micro-animations
[ui]
theme = "blush"        # "blush" (Warm Sunset, default) | "indigo" (Arcane Night) | "elite" (Celestial Periwinkle)
mascot_mode = "lite"   # "lite" (compact ASCII splash in ?, default) | "rich" (Moe/Chibi Kaomoji Companion Box)
background = false     # Full-TUI Riverflow Unicode Braille background watermark on unoccupied space
hero_mascot = true     # High-resolution (54x22) Unicode Braille Hero Showcase toggled via 'm'
hide_ui = false        # Hide foreground UI panels to view only the full-screen background ('b')
animations = true      # Arcane Braille flow/glitch waves, gaze tracking, tachyonfx shaders, and sparkles

# [refresh] Periodic disk polling for external harness changes
[refresh]
enabled = true
interval_secs = 5

# [tools.<harness>] Enable/disable synchronization per harness or override its config path
[tools.antigravity]
enabled = true
config_path = "~/.gemini/config/mcp_config.json"

[tools.claude]
enabled = true
config_path = "~/.claude.json"

[tools.copilot]
enabled = true
config_path = "~/.copilot/mcp-config.json"

[tools.grok]
enabled = true
config_path = "~/.grok/config.toml"

[tools.opencode]
enabled = true
config_path = "~/.config/opencode/opencode.json"
```

---

## 3-Tier Spellcaster Mascot & Terminal Compatibility

<table>
  <tr>
    <td align="center" width="50%">
      <img src="spellcaster.png" alt="Tier 1 Riverflow Spellcaster Source" width="240" /><br />
      <strong>Tier 1 · Full-TUI Riverflow Background (<code>spellcaster.png</code>)</strong><br />
      <sub><code>80×32</code> cells (<code>160×128</code> Braille sub-pixels) · Toggle with <kbd>b</kbd></sub>
    </td>
    <td align="center" width="50%">
      <img src="maga.png" alt="Tier 2 Hero Mascot Source" width="240" /><br />
      <strong>Tier 2 · Hero Mascot Showcase (<code>maga.png</code>)</strong><br />
      <sub><code>54×22</code> cells (<code>108×88</code> Braille sub-pixels) · Toggle with <kbd>m</kbd></sub>
    </td>
  </tr>
</table>

<details open>
<summary><strong>Visual Tiers &amp; Autonomous Gaze Controller</strong></summary>
<br />

`maga`'s visual system is driven by a unified keyboard-focus & autonomous idle gaze controller (`gaze_x`, `gaze_y`) and an action-reactive state machine (`Idle`, `Casting`, `Scrying`, `Startled`, `Refreshing`) without capturing mouse input:

1. **Full-TUI Riverflow Background Watermark (`ui.background`)**: Samples `spellcaster.png` into an `80×32` cell (`160×128` virtual sub-pixel) **Unicode Braille (`⠁..⣿`)** grid with unsharp-mask contrast and `4×4` Bayer dithering. In normal workspace mode, dimmed Braille dots render only into unoccupied background cells with a 2-column horizontal breathing margin from foreground text/borders. Pressing <kbd>b</kbd> (`ui.hide_ui`) reveals the full-screen True-Color RGB canvas with regional sub-pixel gaze/blinking, wand float, and arcane rune rings.
2. **Hero Mascot Showcase (`ui.hero_mascot`, <kbd>m</kbd> key)**: High-resolution (`54×22` cells = `108×88` virtual sub-pixels) Unicode Braille + arcane shader portrait of `maga.png` featuring `4×4` Bayer dithering, radial startup `reveal`, sine-wave `flow` shimmer, periodic scanline `glitch` bands, pupil gaze tracking, eyelid blinking, cat-eye glasses glint sweeps, sunflower wand recoil bursts, and `tachyonfx` transitions.
3. **Moe / Chibi Kaomoji Companion (`ui.mascot_mode = "rich" | "lite"`)**: In `"rich"` mode, renders a compact (`~14×5` cells) lower-right `COMPANION · Maga` panel with gaze- and action-reactive faces (`*=[o‿o]=*` idle, `*=[-‿-]=*` blink, `*=[✧‿<]=*` casting, `*=[o_O]=?` scrying filter, `*=[>_<]=!` conflict/alert) and status dialogue. In `"lite"` mode (default), `DETAILS` uses the full column height and the ASCII/Unicode witch splash appears inside the <kbd>?</kbd> Help modal.

</details>

<details open>
<summary><strong>Responsive Breakpoints & Accessibility (`NO_COLOR`)</strong></summary>
<br />

| Viewport / Environment | Layout & Rendering Behavior |
| :--- | :--- |
| **`>= 60×22` (TrueColor / 256-Color)** | Full master-detail split layout, optional lower-right `COMPANION · Maga` box (`mascot_mode = "rich"`), Unicode Braille canvases, and ~30–60 FPS `tachyonfx` transitions |
| **`60×20` to `60×21`** | Master-detail split layout; automatically collapses the lower-right companion panel so `DETAILS` stays readable |
| **`50×16` to `59×N`** | Single-column compact layout |
| **`< 50×16`** | Centered minimum-size notice |
| **`NO_COLOR=1` or `TERM=dumb`** | Strips ANSI RGB colors, freezes idle animations and `tachyonfx` buffer effects, and uses monochrome attributes with explicit status symbols (`✓` / `[x]`, `[ ]`, `!`, `✗`) |

</details>

---

## License

Released under the [MIT License](LICENSE).
