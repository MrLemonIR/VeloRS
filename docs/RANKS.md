# RankSystem

Native rank and permission management for VeloRS, **off by default**
(`rank-system-enabled=false`): existing servers keep vanilla chat and
nametag behaviour until an operator enables it. Ported from the Apache-2.0
licensed [IvanCraft623/RankSystem](https://github.com/IvanCraft623/RankSystem)
PocketMine-MP plugin into the crate itself under `src/ranksystem/` — not a
plugin, not a script: the same feature set wired into the server's command,
chat and nametag pipelines.

## Features

- Ranks with per-rank nametag prefix/color and chat prefix/color/format
  (defaults ported from the original `ranks.yml`: Guest, Admin, Owner).
- Rank inheritance (transitive) and a configurable hierarchy that orders
  every user's ranks highest-first.
- Per-user rank assignment with optional expiry (temporary ranks) and
  per-user permission grants with optional expiry.
- Effective permissions = inherited rank permissions + personal permissions
  + global permissions, with `*` and `prefix.*` wildcards matching the
  plugin-command grant semantics of `src/plugins.rs`.
- Rank-based permission checks feed the `/plugins` and plugin-command
  gates only; they do not grant operator status or built-in OP commands.
  The default Owner rank holds only `ranksystem.command.*`.
- Chat formatting (`rank-chat-format`) and nametag formatting
  (`rank-nametag-format`) applied server-side through the same placeholder
  tag engine as the original plugin.
- `/ranksystem` (`/ranks`) command with all management subcommands and a
  native Bedrock form manager (`/ranksystem manage`).
- Expiry ticker: every second (20 ticks) temporary ranks/permissions expire,
  fire events and notify the affected online player.
- Plugin events: `ranksystem.user_rank_set`, `ranksystem.user_rank_remove`,
  `ranksystem.user_rank_expire`, `ranksystem.user_permission_set`,
  `ranksystem.user_permission_expire`, `ranksystem.user_permission_remove`
  (custom-category events any plugin can subscribe to with `fire_*`).
- Native form API for in-tree code: `Game` allocates ids from a namespace
  disjoint from plugin form ids, routes `ModalFormResponse` to the native
  registry first and falls through to the plugin manager otherwise.

## Layout

```
src/ranksystem/
├── mod.rs        public API re-exports
├── rank.rs       Rank model + JSON (de)serialization
├── users.rs      per-user rank/permission entries with expiry
├── store.rs      RankStore: ranks + users + hierarchy + persistence
├── tags.rs       placeholder tag engine ({name}, {chat_ranks_prefix}, ...)
├── settings.rs   server.properties settings mapping
├── messages.rs   command/system strings
├── forms.rs      Bedrock form bodies for the manager UI
├── utils.rs      duration parsing (1y2M3w4d5h6m), time formatting
└── tests.rs      unit tests (plain `cargo test ranksystem`)
```

## Data files

Under the data dir (`ranksystem/` next to `players/`), written on the
first rank/user change (loading alone creates no files); safe to edit
while the server is stopped. A file that fails to parse is never
overwritten: saves are refused and logged until it is fixed by hand:

- `ranksystem/ranks.json` — rank definitions, `default`, `hierarchy`,
  `global_permissions`.
- `ranksystem/users.json` — per-user rank/permission entries with optional
  expiry timestamps (unix seconds, `null` = permanent).

## Commands

`/ranksystem` (alias `/ranks`), permission node `ranksystem.command.<sub>`
(`ranksystem.command.*` grants all; operators bypass):

| Subcommand | Node | Description |
|---|---|---|
| `help` | everyone | command list |
| `credits` | everyone | attribution |
| `list` | `ranksystem.command.list` | all ranks, highest first |
| `create <name>` | `ranksystem.command.create` | new rank |
| `delete <name>` | `ranksystem.command.delete` | delete a rank |
| `edit <rank> <field> <value>` | `ranksystem.command.edit` | edit fields: `nametag-prefix`, `nametag-color`, `chat-prefix`, `chat-color`, `chat-format`, `add-permission`, `remove-permission`, `add-inheritance`, `remove-inheritance` |
| `default <name>` | `ranksystem.command.edit` | set default rank |
| `setrank <user> <rank> [duration]` | `ranksystem.command.setrank` | assign rank, optionally temporary |
| `removerank <user> <rank>` | `ranksystem.command.removerank` | remove user rank |
| `setpermission <user> <node> [duration]` | `ranksystem.command.setpermission` | grant a node |
| `removepermission <user> <node>` | `ranksystem.command.removepermission` | revoke a node |
| `rankinfo <name>` | `ranksystem.command.rankinfo` | rank details |
| `userinfo <user>` | `ranksystem.command.userinfo` | user details |
| `permissions` | `ranksystem.command.permissions` | node semantics |
| `manage` | `ranksystem.command.manage` | open the manager form |

Durations use `[ny][nM][nw][nd][nh][nm]` (e.g. `1y3M`, `1w2d12h`); unlike
PHP `strtotime` the arithmetic uses fixed unit lengths (365d years, 30d
months). `edit` with no value clears a prefix/color/format field.

## Security notes

- Identity is the username, like the rest of this offline-mode server:
  anyone who joins with a ranked name holds that rank's nodes. Do not
  put powerful ranks on names you cannot keep others from using.
- `ranksystem.command.setrank`, `.edit` and `.setpermission` are
  effectively rank-admin: their holders can grant themselves Owner or
  `*`. Grant them like operator status.
- The manager form re-checks `ranksystem.command.manage` plus the
  per-action node on every answer, so revoking a node (or disabling
  the module) closes an already-open form's actions.
- `register_custom_tag` is an in-tree Rust API only; no plugin surface
  calls it yet.

## Server wiring

- `handle_chat`: if the module and `rank-chat-enabled` are on, the chat
  broadcast becomes a system Text packet built from `rank-chat-format`;
  otherwise the vanilla `source`-name form is used.
- `handle_login`: after the player record loads, the nametag override is
  applied from `rank-nametag-format` (metadata key 4 via
  `PlayerState::nametag_override`), then re-broadcast with
  `SetActorData` on every rank change.
- `execute_command_inner`: the `/plugins` and plugin-command permission
  gates also accept rank permissions; the `/ranksystem` head is handled
  before the built-in dispatcher (it is not reachable through `/execute`).
- `tick_world`: `tick_rank_expiry` runs every 20 ticks.
- Config keys: `rank-system-enabled`, `rank-chat-enabled`,
  `rank-chat-format`, `rank-nametag-enabled`, `rank-nametag-format`,
  `rank-expire-notification` (see CONFIGURATION.md).

## Not ported

- The PHP async SQL provider stack (libasynql sqlite/mysql): user data
  persists as JSON matching the plugin's field shapes; the provider
  interface collapses into `RankStore`.
- Migrators (PurePerms, legacy RankSystem): source plugins do not run here.
- bStats metrics, sponsor fetching, the `IvanCraft623/languages` translator
  (VeloRS strings are English by server convention).

## Tests

`cargo test ranksystem` — store rules, inheritance closures, hierarchy
ordering, expiry ticking, duration parsing, tag engine, JSON round-trips,
form bodies and persistence.

## Attribution

Ported from [IvanCraft623/RankSystem](https://github.com/IvanCraft623/RankSystem)
(Apache License 2.0) by IvanCraft623; format defaults and command semantics
follow the original 1.2.3 plugin. See NOTICE.md and LICENSE-Apache-2.0.
