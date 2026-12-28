# RankSystem

Ranks for your velors server: coloured chat prefixes, rank
inheritance and per-rank permission nodes — managed in game
with one `/rank` command. By **RealityRoham**.

## Install (one file)

**Download ONE file — `ranksystem.wasm` (any platform),
`ranksystem.so` (Linux) or `ranksystem.dll` (Windows) —
drop it into `plugins/`, restart the server — done.**

There is no zip and no sidecar files: the manifest and the
default config are embedded in the binary itself. On first
load the plugin's own folder is created automatically:

```
plugins/
  ranksystem.wasm          <- the single file you installed
  ranksystem/              <- created on first load
    config.toml            <- edit me
    data/
      kv.json              <- ranks + player assignments
```

## What you get

- Default ranks **Guest**, **Admin** and **Owner** with
  coloured chat prefixes, ready out of the box.
- Every chat line formatted with the sender's rank prefix:
  `[Admin] Steve: hello` — format editable in `config.toml`
  (`{prefix}`, `{rank}`, `{name}`, `{message}`).
- Rank inheritance: a rank inherits the permission nodes of
  its parents, transitively (Owner → Admin → Guest).
- Per-rank permission nodes, granted to holders through the
  server permission store, so rank nodes open plugin
  commands exactly like regular grants.
- Everything managed in game, persisted across restarts.

## Commands

| Command | Who | What |
|---|---|---|
| `/rank list` | everyone | all ranks with their prefixes |
| `/rank info [player]` | everyone | a player's rank and node count |
| `/rank set <player> <rank>` | `ranksystem.admin` / OP | assign a rank |
| `/rank create <name> [prefix]` | `ranksystem.admin` / OP | new rank |
| `/rank delete <name>` | `ranksystem.admin` / OP | delete a rank |
| `/rank prefix <rank> <prefix>` | `ranksystem.admin` / OP | set the chat prefix (use `§` colour codes) |
| `/rank addperm <rank> <node>` | `ranksystem.admin` / OP | add a permission node |
| `/rank removeperm <rank> <node>` | `ranksystem.admin` / OP | remove a permission node |
| `/rank inherit <rank> <parent>` | `ranksystem.admin` / OP | inherit another rank's nodes |

## Configuration

`plugins/ranksystem/config.toml`:

```toml
default_rank = "Guest"
chat_enabled = true
chat_format = "{prefix} {name}: {message}"
```

## Building from source

```sh
./build-dist.sh          # wasm + Linux .so + Windows .dll into dist/
cargo test               # logic tests
```

Rust plugin built on `sdk/rust` (`velors-plugin-sdk`), same
pattern as `examples/plugins/multiworld-rust`.

## Credits

Author: RealityRoham. Rank defaults and command semantics
follow the Apache-2.0 licensed
[IvanCraft623/RankSystem](https://github.com/IvanCraft623/RankSystem)
PocketMine-MP plugin by IvanCraft623. See `NOTICE.md` and
`LICENSE-Apache-2.0` in the repository root.
