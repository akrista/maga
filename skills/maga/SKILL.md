---
name: maga
description: Set up or change what a repository loads (MCP servers, skills, plugins) with the maga CLI. Use when asked to add, remove, enable or disable any of those for a project or globally, or to check an LLM wiki registered in maga.
---

# maga

Global config lives in `~/.config/maga/`: `mcp.toml` (every MCP server), `skills.toml` (skills catalog, `global = false` means saved only). Secrets live in `.env.local`: never read or print it.

## Per project: `.maga/project.toml` (committed)

```toml
[mcps]
include = ["context7"]   # turns a server on here, even if off globally
exclude = ["DBHub"]      # turns a global server off here

[[skills]]
source = "owner/repo"
names = ["skill-name"]

[plugins]                # Claude Code and Copilot only
include = ["name@marketplace"]
exclude = []
```

```bash
maga project init                      # scaffold the file
maga project add owner/repo@skill --no-save   # or --save to keep it in the catalog
maga project check                     # drift, read-only
maga project sync                      # apply
```

Ask what the project needs before adding anything: each server and skill costs context. After a sync, the agent must be restarted.

## Global

- Skills: edit `skills.toml`, then `maga skills check` and `maga skills sync`. Sync never removes; use `skills remove <name> -g -y`.
- Servers: toggle in the `maga` TUI, or the `toggle_server` MCP tool.
- Usage data before pruning: `maga usage`. Health: `maga doctor`.
- Wikis: `maga wiki list | check | sync | describe <name>`.
