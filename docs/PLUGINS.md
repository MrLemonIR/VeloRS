# velors Plugin API (0.1)

Start with [the four-language plugin quickstart and generator](tutorials/plugin-quickstart.md) for a self-contained starter and the high-level Player, World and Inventory helpers.

Write plugins in **Rust (recommended), Python, Go or PHP** with the
same small API surface: register an event handler or a command in a
few lines, no boilerplate.

> **Platform headline:** on Android only **WASM** plugins run
> (there is no Python/PHP interpreter in the APK and exec is
> restricted, and native `.so` loading from app storage is
> restricted and unverified on device — guarded off unless
> `VELORS_ALLOW_NATIVE_ANDROID=1`). On desktop every transport
> runs. `server.capabilities` reports the platform to plugins.
> See [WASM plugins](#wasm-plugins-sandboxed-single-file).

| Language | Transport | Runs on | Crash isolation | Hot reload |
|---|---|---|---|---|
| Rust | native cdylib, C ABI v1 (`sdk/rust`) | Linux/Windows | ❌ trusted code | ❌ restart |
| Rust → WASM | one `.wasm` file, sandboxed (`sdk/rust`, same source) | everywhere incl. Android | ✅ trap = strike | ✅ transactional |
| Python | subprocess JSON-RPC (`sdk/python/velors.py`) | desktop (python3) | ✅ process | ✅ transactional |
| Go | subprocess JSON-RPC (`sdk/go`) | desktop (binary or `go run`) | ✅ process | ✅ transactional |
| PHP | subprocess JSON-RPC (`sdk/php/src/`, PSR-4) | desktop (php 8+) | ✅ process | ✅ transactional |

Subprocess and native plugins are **trusted code** (like Bukkit
jars): they run with the server user's filesystem/network access.
Only install plugins you trust. A native plugin shares the server
address space — a segfault in it kills velors. Declaring
[capabilities](#capabilities) gates the host API surface; for
trusted transports it is not an OS sandbox. **WASM plugins are
the exception**: they have no filesystem/network access at all
except through capability-gated host calls, their handlers are
fuel-capped, and their memory is capped — see below.

## Quick start

Copy one example into `plugins/` and restart (or `/plugins reload`):

```sh
cp -r examples/plugins/hello-python plugins/
# restart velors, join, type "ping" in chat, run /hello
```

Enable only **one** hello example at a time — they all register
`/hello`.

### Python (~15 lines)

```python
from velors import Plugin, on, command

class Hello(Plugin):
    @on("player.chat")
    def chat(self, e):
        if e.message == "ping":
            e.player.send_message("pong!")

    @command("hello", description="Say hello")
    def hello(self, sender, args):
        # World read + Bedrock form in two more lines:
        block = self.host_call("world.get_block", x=0, y=64, z=0)
        self.host_call("player.send_form", player=sender.name,
                       title="Hello", content=str(block),
                       buttons=["OK"])
        return f"Hello, {sender.name}!"

if __name__ == "__main__":
    Hello().run()
```

### Go

```go
velors.On("player.chat", func(e *velors.Event) {
    if e.String("message") == "ping" {
        e.Player().SendMessage("pong!")
    }
})
velors.Command("hello", velors.CommandOpts{Description: "Say hello"},
    func(sender *velors.Player, args []string) string {
        velors.HostCall("player.send_form", map[string]any{
            "player": sender.Name, "title": "Hello",
            "content": "salam!", "buttons": []string{"OK"}})
        return "Hello, " + sender.Name + "!"
    })
velors.Run()
```

### PHP (PocketMine-shaped)

```php
final class Hello extends PluginBase {
    #[On("player.chat")]
    public function chat($e): void {
        if ($e->message === "ping") $e->player->sendMessage("pong!");
    }
    #[Command("hello", description: "Say hello")]
    public function hello($sender, array $args): string {
        $this->hostCall("player.send_form", [
            "player" => $sender->name, "title" => "Hello",
            "content" => "salam!", "buttons" => ["OK"]]);
        return "Hello, {$sender->name}!";
    }
}
(new Hello())->run();
```

### Rust (type-safe, fastest)

```rust
use velors_plugin_sdk::*;

#[derive(Default)]
struct Hello;

impl Plugin for Hello {
    const EVENTS: &'static [EventSpec] =
        &[EventSpec::before("player.chat")];
    const COMMANDS: &'static [CommandSpec] =
        &[CommandSpec::new("hello", "Say hello")];

    fn on_chat(&mut self, ctx: &mut Context, e: &mut ChatEvent) {
        if e.message == "ping" {
            ctx.send_message(&e.player, "pong!");
        }
    }
    fn on_command(&mut self, ctx: &mut Context, cmd: &CommandContext)
        -> Result<String, String>
    {
        ctx.host_call("player.send_form", serde_json::json!({
            "player": cmd.sender.name, "title": "Hello",
            "content": "salam!", "buttons": ["OK"]}));
        Ok(format!("Hello, {}!", cmd.sender.name))
    }
}
export_plugin!(Hello);
```

Build with `cargo build --release` (crate-type `cdylib`,
`panic = "unwind"` — the SDK catches panics at the ABI boundary)
and copy the one `.so`/`.dll` directly into `plugins/`
(single-file form, below) or into `plugins/<id>/` with a
manifest (folder form).

## Plugin forms: one file, or a folder

A plugin is **one file dropped directly into `plugins/`** (the
store/download form), or the legacy folder form. Every ordinary
form is supported; the one form that is **not** accepted is an
archive — `.zip`/`.jar`/`.phar`/`.tar.*` in `plugins/` is refused
with a log line. A plugin download is the single file itself,
never a zip to unpack.

| Form | File | Manifest lives |
|---|---|---|
| WASM (Rust/any) | `plugins/<id>.wasm` | embedded descriptor (`velors` custom section) |
| Native (Rust/C) | `plugins/<id>.so` / `.dll` / `.dylib` | embedded descriptor symbol |
| Script | `plugins/<id>.py` / `.php` / `.js` / `.mjs` / `.rb` / `.lua` / `.go` / `.sh` | `velors-plugin: {json}` header comment |
| Executable (e.g. compiled Go) | `plugins/<id>` (executable bit) / `plugins/<id>.exe` | embedded `velors-plugin: {json}` string |
| Folder (legacy) | `plugins/<id>/velors-plugin.toml` + entry | the TOML manifest |

A native file for another platform (`.dll` on Linux) is skipped
with a log line, so dropping all three builds in is fine. A file
with no embedded descriptor still loads, with defaults derived
from the file name (`libhello.so` → id `hello`) and legacy
unrestricted capabilities; the log says so.

### Plugin data folder

On first load a single-file plugin gets its own data folder,
created by the server:

```
plugins/
  hello.wasm          # the whole plugin (one file; .so/.dll/.py too)
  hello/              # created on first load, yours to edit
    config.toml       # from the embedded default_config
    config.toml.bak   # pre-merge backup, only after an update merge
    data/             # kv.json + files.* + default files
    lang/fa.txt       # a declared default file
```

Rules that keep user data safe across plugin updates:

- `config.toml` is written once from the embedded default. On
  update, only keys the user does not have yet are merged in
  (recursively); every user value wins, and the pre-merge file is
  kept as `config.toml.bak`. A config that does not parse is left
  untouched.
- Declared `default_files` are extracted only when missing; an
  existing file is never overwritten.
- `config.get`, `kv.*`, `files.*`, `data_dir` and `plugin.info`
  all point at this folder; `files.*` paths cannot escape it
  (no `..`, no symlink escape).
- Deleting the single file disables the plugin and keeps the
  data folder. `/plugins info <id>` shows the file, data folder
  and config path. Script/binary **and WASM** single files
  hot-reload transactionally like folder plugins; native reload
  refreshes config/data and cycles disable/enable, new native
  code still needs a restart.

### Embedded descriptor (native / executable)

The descriptor is one JSON object with exactly the folder
manifest fields (`id`, `name`, `version`, `api`, `authors`,
`description`, `load`, `dependencies`, `provides`, `commands`,
`permissions`, `capabilities`) plus:

- `default_config`: the default `config.toml` text;
- `default_files`: map of relative path → text content, or
  `{"content_base64": "..."}` for binary files (paths must stay
  inside the data folder; `config.toml` itself is not allowed —
  use `default_config`).

`runtime.event_deadline_ms` may be set; kind/entry are forced to
the file itself.

Rust (SDK macro embeds it as the
`velors_plugin_descriptor_json` symbol):

```rust
export_plugin!(Hello, descriptor = r#"{
  "id": "hello", "name": "Hello", "version": "1.0.0",
  "api": "0.1", "authors": ["you"],
  "capabilities": ["chat.send", "config", "kv", "filesystem.data"],
  "commands": [{"name": "hello", "description": "Say hello"}],
  "default_config": "greeting = \"salam\"\n",
  "default_files": {"data/motd.txt": "welcome!\n"}
}"#);
```

Build the cdylib and copy the one `.so`/`.dll`/`.dylib` into
`plugins/` — or build the **same source** for WASM
(`scripts/build-wasm-plugin.sh <crate-dir>`, see
[WASM plugins](#wasm-plugins-sandboxed-single-file)) and copy
the one `.wasm` instead; the descriptor then rides in the
module's `velors` custom section. From C, export
`const char *velors_plugin_descriptor_json(void)` returning a
static JSON string. From Go, call
`velors.SetDescriptor("{...}")` before `velors.Run()` and drop
the compiled binary into `plugins/`.

### Embedded header (script)

One comment line near the top of the file (first 64 lines):

```python
# velors-plugin: {"id":"hello","name":"Hello","version":"1.0.0","api":"0.1","capabilities":["chat.send","config","kv","filesystem.data"],"commands":[{"name":"hello","description":"Say hello"}],"default_config":"greeting = \"salam\"\n","default_files":{"data/motd.txt":"welcome!\n"}}
from velors import Plugin, on, command
# ... plugin code, Hello().run()
```

`// velors-plugin: {...}` works for PHP/JS/Go, `/* ... */` too.
A broken header is a load error (never silent defaults). For
single-file Python/PHP the server materialises the SDK into the plugin
folder (`velors.py` for Python; `Velors.php` plus
`lib/velors/php-sdk/autoload.php` and `lib/velors/php-sdk/src/` for PHP),
so `from velors import Plugin` /
`require 'Velors.php'` just works;
the subprocess working directory is the plugin folder (plugin data
files live under `data/`) and
`VELORS_PLUGIN_DIR` / `VELORS_DATA_DIR` / `VELORS_PLUGIN_FILE`
are set in the environment. See
`examples/plugins/hello-single.py`. (A `.go` source file runs via
`go run` and can only use the standard library that way — the
compiled binary above is the Go single-file form. JS/Ruby/Lua/
shell single files speak the raw JSON-RPC protocol; no SDK is
bundled for them yet.)

## Plugin folder & manifest

```
plugins/
  hello-python/
    velors-plugin.toml   # manifest (required)
    main.py              # entry (per runtime)
    velors.py            # SDK copy (Python/PHP examples bundle it)
    config.default.toml  # copied to config.toml on first load
    config.toml          # user-edited config (created automatically)
    data/                # plugin-owned files + kv.json (created)
  permissions.json       # persisted permission grants (server-managed)
```

```toml
id = "hello-python"          # unique, [a-z0-9-_]
name = "Hello (Python)"
version = "1.0.0"
api = "^0.1"                 # exact, ^, ~, 0.1.x, or ">=0.1, <0.3"
authors = ["EXBY"]
description = "..."
load = "postworld"           # startup|postworld (ordering hint)
provides = ["economy"]       # optional: satisfy others' dependencies

[runtime]
kind = "subprocess"          # subprocess | native | wasm
entry = "main.py"            # .py/.php/.go/binary, .so/.dll/.dylib, .wasm
# command = ["python3", "main.py"]   # optional explicit argv
# event_deadline_ms = 250    # per-handler deadline, hard cap 1000
# wasm_memory_mb = 64        # WASM linear-memory cap (1..512)

[capabilities]               # see below; absent = legacy unrestricted
chat_send = true
world_read = true
ui_forms = true
kv = true
config = true
scheduler = true

[dependencies]
economy = { required = false }   # load order + missing-dep handling

[[commands]]                 # advertised in AvailableCommands/help
name = "hello"
description = "Say hello"
usage = "/hello [message]"
aliases = ["hi"]
permission = "hello.use"     # checked by the server before dispatch
console = true               # may the server console run it? (default true)
params = ["count:int", "mode:enum(easy|hard):optional",
          "message:message:optional"]  # name:type[:optional]
# types: string int float bool player entity target position
#        blockpos message block item enum(a|b|c)

[permissions."hello.use"]
description = "Use /hello"
default = "everyone"         # everyone | op | nobody
[permissions."hello.admin"]
default = "op"
children = ["hello.use"]     # admin implies use
```

Commands may also be registered in code (SDK decorators/attributes);
manifest and code registrations merge, manifest wins on conflicts.
Plugin commands never shadow vanilla commands; `/<pluginid>:<command>`
always works. `/plugins [list|info <id>|enable <id>|disable <id>|reload [id]]`
manages plugins in-game (op or `velors.plugins` node) and from the
desktop console (`plugins ...`). `/plugins info <id>` shows handler
timing stats, strikes and declared capabilities.

### Typed command args

Args are parsed and validated by the server against the declared
`params` **before** your handler runs. Bad input (`/kit banana`
for `count:int`, a missing required arg, an enum value outside the
list, extra tokens) returns a usage error to the sender and the
handler never runs. `message` consumes the rest of the line joined;
`position`/`blockpos` take 3 coordinates with `~` relative to the
sender; `block`/`item` ids are normalised (`diamond` →
`minecraft:diamond`); `player`/`entity`/`target` must resolve to an
online player when a player snapshot is available. Missing optional
params are `null` in the typed values.

Handlers still receive the raw string `args` list (SDK compat);
typed values ride along as `typed_args` in the subprocess
`command.execute` params and as `sender.typed_args` for native
plugins. Surfacing them as typed SDK parameters is a follow-up —
validation already happens either way.

### Console sender

Plugin commands run from the server console too (sender
`{name: "CONSOLE", op: true, console: true}`), unless the command
sets `console = false` (player-only). Check `sender.name ==
"CONSOLE"` (or the `console` flag where your SDK exposes it)
before player-only actions like sending a form.

### Capabilities

When `[capabilities]` is present, sensitive host calls you did not
declare are denied with a `permission_denied:` error. When it is
absent the plugin is legacy-unrestricted (the load log says so) so
old plugins keep working. Declare only what you use:

`world.read`, `world.write`, `entity.read`, `entity.write`,
`player.read`, `player.write`, `chat.send`, `ui.forms`,
`ui.scoreboard`, `ui.bossbar`, `ui.custom`, `entity.ai`,
`command.dispatch`,
`permissions.admin`, `services`, `scheduler`, `kv`, `config`,
`network`, `filesystem.data`, `filesystem.full`,
`packet.send`, `packet.receive`

Table form (`world_read = true`, `ui.forms = true`,
`filesystem = "data"|"full"|"none"`) and list form
(`capabilities = ["world.read", "ui.forms"]`) both work. Unknown
capability names are a manifest error (a typo must not become a
silent denial later). This gates the host API — trusted
subprocess/native code still has OS-level access, while a WASM
plugin has *only* this gated surface (no WASI, no filesystem,
no network except host calls you declared).

### Raw packets

A plugin may send and observe raw Bedrock packets
(PocketMine `DataPacketReceiveEvent` equivalent) only with
explicit opt-in — the legacy-unrestricted rule and a bare
`*` never grant this:

```toml
[capabilities]
packet_send = true
packet_receive = true

[packets]
send = [25]        # LevelEvent; ids you may send
receive = [9]      # Text; ids you may observe
# send = ["*"]     # explicit all-ids opt-in
```

Host calls: `player.send_packet {player, packet_base64}`,
`packet.broadcast {packet_base64, recipients?}` (SDK:
`send_raw_packet` / `SendRawPacket` / `sendRawPacket`).
Events: `server.data_packet_receive` (before = cancellable,
payload `{player, packet_id, packet_base64, bytes}`; bytes
are not rewritable) and `server.data_packet_send`
(payload `{player, packet_id, packet_base64, bytes, plugin,
origin}`), fired for plugin-originated raw sends
(`origin = "plugin"`, `plugin` = sender id) and for
server-internal sends (`origin = "server"`, `plugin = ""`;
this includes server-built packets a plugin requested via
other host calls, e.g. a title or form). Before may cancel
that packet, or rewrite `packet_base64` — honoured only as
the same packet id, 1..=64 KiB, non-forbidden bytes; an
invalid rewrite drops the packet instead of sending the
original. Internal sends are intercepted at the single
outbound funnel and dispatched at a safe point in the same
server-loop iteration, in per-player order; with no
eligible listener the gate is a mask check and packets are
never delayed. Never fired: the pre-Play login/pack/spawn
handshake and join burst, heavy join packets
(AvailableCommands/CreativeContent/CraftingData/
PlayerList-ADD/PlayerSkin — the join stagger is
untouched), chunk-stream ids
(LevelChunk/BlockActorData/SubChunk), session/auth
forbidden ids, and packets over 64 KiB. Payload bytes are
native-protocol shaped (before per-session translation);
`after` means queued to the session, not wire-acknowledged.
Both events are delivered only to plugins with
explicit `packet.receive` + a `[packets] receive` allowlist
for that id. Rules the server enforces regardless of the
manifest: Play-phase sessions only (the login/pack/spawn
handshake is never observable or injectable), session/auth
packet ids (Login, PlayStatus, handshakes, Disconnect,
StartGame, ChangeDimension, Transfer, NetworkSettings, …)
are always refused, 64 KiB per packet, 100 packets/s and
256 KiB/s per plugin on sends (charged per recipient).
Inbound bytes are native-protocol shaped (after
multi-version translation); outbound bytes pass through the
same per-session translation as server packets, so a raw
packet a translated client cannot represent may be dropped
by the translator. Nothing here bypasses authentication or
encryption. Do not allowlist hot movement ids (e.g.
PlayerAuthInput) unless you accept per-packet dispatch cost
on the tick thread.

## Lifecycle & transactional hot reload

`load` (manifest + registration) → `enable` → `disable`.
Dependencies load first; a missing required dependency skips the
plugin with a log line, the server continues. Disabling cancels the
plugin's tasks and unregisters its commands/services (native
listeners stay registered but gated, so disable → enable works;
the library stays mapped). Subprocess plugins get
`lifecycle.shutdown`, then are killed. An `on_enable` error or
timeout fails the enable cleanly instead of leaving a
half-enabled plugin.

Hooks: `on_load` / `on_enable` / `on_disable`
(Python/PHP methods, Go `velors.OnEnable(...)`, Rust trait methods).
`on_load` is a synchronous request: host calls inside it are
serviced inline and `on_enable` cannot interleave before it returns.

**Hot reload is transactional** (subprocess and WASM):
`/plugins reload <id>`
parses/validates the new manifest before touching the running
plugin (a typo aborts, old version keeps running), then swaps. The
running code was staged to a temp copy at load time, so if the new
code fails to load or enable, the old version is reloaded from the
stage (config/KV still point at the real folder) and the broken
files stay on disk for fixing. The reply says `reloaded`,
`aborted … old version still running`, or `rolled back to previous
version`. Handler stats survive reloads. Native plugins cannot
reload without a restart — reported clearly. State handoff is via
KV/config (there is no `on_reload` hook yet); dependent plugins are
not auto-reloaded, but `plugin.reload` / `plugin.disable` /
`plugin.enable` after-events fire so they can react.

## Events

**Before** events are cancellable and mutable, dispatched in
priority order `lowest → low → normal → high → highest → monitor`
(later wins; monitor is observe-only), with per-handler
`ignore_cancelled`. **After** events are observe-only. Priorities
also accept numeric `0`–`5`.

The canonical catalog has **223 builtin events**
(Paper + PocketMine-MP audit, BH lane19: player 63, block 36,
entity 55, inventory 20, world 18, server 12, vehicle 8,
hanging 2, plugin 4, form 1, permission 2, service 2), defined
once in `src/plugins.rs` (`EVENT_CATALOG`) and introspectable at
runtime: `events.list` / `events.info` host calls, or `/plugins
events [category]` in game/console. Every event also resolves
from its Paper/PocketMine class name (`PlayerSwapHandItemsEvent`,
`DataPacketReceiveEvent`, `VehicleEnterEvent`, …; 243 aliases).

**All 223 of the 223 are wired today, per phase** (✅ below,
`WIRED_PHASES` in `src/plugins.rs`; counts re-derived
2026-12-27 from `EVENT_CATALOG` / `WIRED_PHASES` /
`NEXT_WAVE_EVENTS` after integrator C merged lanes
51–54 onto the final lanes 31 + 45–50 tree —
`event_counts()` derives `(223, 223, 0, 0)`): 191 fire
before+after, 1 before-only (`player.pre_login`, catalog
single-phase), and 31 after-only (all catalog
single-phase; 0 partial-phase — lane 51 wired the
piston befores with cancel/`blocks` rewrite honoured).
That is still **not** 223 fully natural-path events:
2 of the 191 before+after events
(`server.broadcast`, `server.command`) fire **only at
their `plugins.rs` host-call gate** — the natural
in-game path named in their Wiring column does not
fire them yet, so do not describe those 2 as fully
wired (lane 51 wired the piston before phases, lane52
the natural `server.rs` before paths for
`world.weather_change` / `world.thunder_change` /
`world.time_skip` / `world.time_change` /
`world.explosion` / `world.save` / `entity.lightning`,
lane 53 the natural paths for `entity.despawn` before,
`entity.regain_health`, `entity.teleport`,
`entity.potion_effect`, `entity.item_spawn` and
`entity.motion`, lane54 the natural paths for
`player.exp_change`, `player.food_change` and
`server.shutdown`; cancel/rewrite honoured, no
double-fire with the host-call gates;
`player.velocity` fires on the natural knockback
path). Of the 223, 210 fire from `server.rs` trigger
sites and 13 never do: those 2 at the host-call gate,
9 internally
in `plugins.rs` (plugin/form/permission/service), and 2
snapshot/load-only (`player.level_change`,
`server.load`; `world.load` fires from `server.rs` too; gliding/swim/swap-hand now have server
funnels with the snapshot diff as a guarded second
source). 191 of the 191 catalog-cancellable events are
cancellable today (every one has a wired before phase;
the 192nd before-wired event, `server.shutdown`, is
not cancellable). Mutable: 158 catalog events
(211 fields) / 156 before-wired (209 fields) / 144
today (184 fields), with 21 events / 25 fields named
rewrite-not-honoured despite a wired before phase.
Per category every row is wired (player 63/63, entity
55/55, block 36/36, inventory 20/20, world 18/18,
server 12/12, vehicle 8/8, hanging 2/2, and
form/permission/plugin/service full). The count is derived from the phase table and production fire sites.
`events.info` exposes this as `wired_phases`,
`/plugins events` prints `wired:before|after`, and
registering a handler for an unwired phase (none remain
in the catalog) logs a warning naming the wired phases —
never a silent dead handler.

Naming is consistent across Rust/Python/Go/PHP: register the
canonical `category.action` name, a Paper/PocketMine class name
(`PlayerMoveEvent`, `AsyncPlayerChatEvent`,
`EntityDamageByEntityEvent`), or `player_move` — all resolve to
the same event. Wildcards work too: `player.*` or `*` (the real
name is in `data._event`; every payload also carries `_phase`
and `_cancellable`). Names outside the catalog are custom events
(fire with `events.fire_custom`, namespaced like
`myplugin.thing`); `fire_custom` refuses builtin names so a
plugin cannot spoof `player.join`.

Mutation rules for builtin before-events: only the **Mutable**
fields in the table (plus `cancelled` when cancellable) may
change; identity fields (`player`, `entity`, `position`, …) are
restored after each handler. Non-cancellable events force
`cancelled=false`. Custom events keep free-form payloads.
Payload position pairs are `from_position`/`to_position`
(`from` is a Python keyword).

### Examples (same event, four SDKs)

```python
@on("player.move", priority="high")
def region_guard(self, e):
    if e.to_position["x"] > 1000:
        e.cancelled = True
        e.player.send_message("border!")
@on("inventory.craft")
def no_diamonds(self, e):
    if e.result == "minecraft:diamond":
        e.cancelled = True
```

```go
velors.OnOpts("player.move", velors.EventOpts{Priority: "high"},
    func(e *velors.Event) {
        if to, ok := e.Data["to_position"].(map[string]any); ok &&
            to["x"].(float64) > 1000 {
            e.Data["cancelled"] = true
        }
    })
```

```php
#[On("player.move", priority: "high")]
public function regionGuard($e): void {
    if ($e->to_position["x"] > 1000) $e->cancelled = true;
}
```

```rust
const EVENTS: &'static [EventSpec] =
    &[EventSpec::before("player.move"),
      EventSpec::before("inventory.craft")];
fn on_event(&mut self, ctx: &mut Context, e: &mut GenericEvent) {
    if e.name == "player.move"
        && e.data["to_position"]["x"].as_f64().unwrap_or(0.0) > 1000.0
    {
        e.data["cancelled"] = serde_json::json!(true);
    }
}
```

(Rust typed helpers exist for chat/join/block; every other event
arrives via `on_event`/`GenericEvent` with the same JSON payload
the other SDKs see. Typed per-event Rust structs are a follow-up,
not a different API.)

### Next-wave events — queue drained

`NEXT_WAVE_EVENTS` / `NEXT_WAVE_HOOKS` /
`X_CHANNEL_CONTRACTS` are empty: the last 5 queued X
events (`entity.projectile_hit`, `entity.transform`,
`inventory.smelt`, `inventory.brew`,
`inventory.move_item`) landed in lane 49 through
gate/effect channels in `entities.rs`/`containers.rs`
tick code (ProjectileHitIntent / TransformIntent /
ContainerGate peek-commit, smelt unified into the one
furnace completion peek beside `block.cook`), gated in
`server.rs` with cancel + mutable rewrites honoured and
the after phase fired with final values; each catalog
row below names its exact trigger and limits. No
partial phases remain (lane 51 landed the piston
befores). Payload builders and the validated outcome
applier (`event_outcome(...)`) are ready on the
`plugins.rs` side; outcome extraction only honours
catalog-mutable fields and clamps
counts/velocity/positions, so a handler cannot push NaN
or a 10⁹ count into the server.

Example plugin (`inventory.craft` and `player.chat` are wired
before+after today — craft cancel is honoured, its result
rewrite is not yet, see the Wiring row; `player.food_change`
fires on natural eating/drain/respawn and at the
host-call gate; `entity.potion_effect` fires on
natural apply and at the host-call gate):

```python
from velors import Plugin, on

class Guard(Plugin):
    @on("inventory.craft")            # wired before+after
    def no_diamonds(self, e):
        if e.result == "minecraft:diamond":
            e.cancelled = True
            e.player.send_message("diamond crafting is off")

    @on("player.food_change")         # natural + host-call
    def never_starve(self, e):
        if e.food < 6:
            e.food = 6                # mutable, clamped server-side

    @on("entity.potion_effect")       # natural + host-call
    def no_poison(self, e):
        if e.effect == "poison":
            e.cancelled = True

    @on("player.chat")                # wired today
    def animate(self, e):
        if e.message == "wave":
            # Bedrock /playanimation as a host call (wave2-C):
            self.host_call("player.play_animation",
                           player=e.player.name,
                           animation="crit")
```

#### player (63)

| Event | Phase | Cancellable | Mutable | Payload | Paper/PocketMine | Wired | Wiring |
|---|---|---|---|---|---|---|---|
| `player.pre_login` | before | yes | `kick_message` | player{name,uuid,address}, kick_message | AsyncPlayerPreLoginEvent / PlayerPreLoginEvent | ✅ before | WIRED(before only) server.rs handle_login before accept; cancelled=kick; after phase NOT fired yet |
| `player.login` | before+after | yes | `kick_message` | player, kick_message | PlayerLoginEvent | ✅ before\|after | WIRED server.rs handle_login: before after pre_login passes (cancelled=disconnect with kick_message rewrite), after immediately after; after means accepted past pre-login, not spawned |
| `player.join` | before+after | yes | `join_message` | player, join_message | PlayerJoinEvent | ✅ before\|after | WIRED server.rs spawn path; before cancelled=kick, after observe |
| `player.quit` | after | no | `quit_message` | player, reason, quit_message | PlayerQuitEvent | ✅ after | WIRED server.rs disconnect; after only (quit_message advisory until broadcast hook reads it) |
| `player.kick` | before+after | yes | `reason`, `kick_message` | player, reason, kick_message, source | PlayerKickEvent | ✅ before\|after | WIRED server.rs disconnect()/kick paths + apply_plugin_action player.kick before+after: cancelled=do not disconnect (except shutdown) |
| `player.chat` | before+after | yes | `message`, `format`, `recipients` | player, message, format, recipients | AsyncChatEvent/AsyncPlayerChatEvent / PlayerChatEvent | ✅ before\|after | WIRED server.rs handle_chat; message rewrite + cancelled honoured |
| `player.command` | before+after | yes | `command` | player, command | PlayerCommandPreprocessEvent / PlayerCommandPreprocessEvent | ✅ before\|after | WIRED server.rs handle_command_request before+after; cancelled=do not run, command rewrite |
| `player.move` | before+after | yes | `to_position` | player, from_position, to_position, on_ground | PlayerMoveEvent / PlayerMoveEvent | ✅ before\|after | WIRED server.rs handle_auth_input block-change gate (hot path, has_listeners): cancelled=snap back to from, to_position rewrite honoured (from/to keys kept for compatibility), after with the final position when not cancelled |
| `player.teleport` | before+after | yes | `to_position`, `cause` | player, from_position, to_position, cause | PlayerTeleportEvent / EntityTeleportEvent | ✅ before\|after | WIRED server.rs teleport() + portal travel + apply_plugin_action player.teleport before+after: cancelled=stay, to_position rewrite=retarget |
| `player.dimension_change` | before+after | yes | `to_dimension`, `to_position` | player, from_dimension, to_dimension, to_position | PlayerChangedWorldEvent / PlayerDimensionChangeEvent | ✅ before\|after | WIRED server.rs change_dimension/travel_*_portal before dimension packets (cancelled=abort travel; stagger heavy packets, black-screen rule) + plugins.rs snapshot dimension diff after (from_dimension/to_dimension/to_position, source=snapshot; first sighting, missing/out-of-range dimension and brief double-hops between refreshes fire nothing/coalesce; cause is NOT in the snapshot payload) |
| `player.gamemode_change` | before+after | yes | `gamemode` | player, from_gamemode, gamemode, cause | PlayerGameModeChangeEvent / PlayerGameModeChangeEvent | ✅ before\|after | WIRED server.rs set_gamemode + apply_plugin_action player.set_gamemode before+after; cancelled=keep old mode, gamemode rewrite |
| `player.death` | before+after | yes | `death_message`, `keep_inventory`, `keep_level`, `drops`, `xp_drop` | player, cause, killer, death_message, keep_inventory, keep_level, drops, xp_drop | PlayerDeathEvent / PlayerDeathEvent | ✅ before\|after | WIRED server.rs kill_player before+after; cancelled=survive, honour keep_*/drops/death_message |
| `player.respawn` | before+after | yes | `position`, `dimension` | player, position, dimension, bed_spawn | PlayerRespawnEvent / PlayerRespawnEvent | ✅ before\|after | WIRED server.rs handle_respawn: before after target selection and before anchor-charge spend (cancelled=stay dead, position/dimension rewrite honoured), after at the end |
| `player.interact` | before+after | yes | `item` | player, action, block, position, face, item, hand | PlayerInteractEvent / PlayerInteractEvent | ✅ before\|after | WIRED server.rs interact_block wrapper: before cancelled=no interaction (resync); after only when the interaction branch completes (inner returns handled), with final block/item read back; mining/attack-air are not this funnel |
| `player.interact_entity` | before+after | yes | — | player, entity, position, hand | PlayerInteractEntityEvent / PlayerInteractEntityEvent | ✅ before\|after | WIRED server.rs interact_mob wrapper: before cancelled=no interact; after only when a branch completes (mount/open/frame/name-tag/entities interact ok), never on pass/no-op |
| `player.item_use` | before+after | yes | `item` | player, item, hand | PlayerItemConsumeEvent(pre)/PlayerUseItemEvent | ✅ before\|after | WIRED server.rs use_item_air wrapper: before cancelled=do not start use; after only when use actually starts/completes in that call (not already-eating, riptide-cancelled or plugin-cancelled launch) |
| `player.item_consume` | before+after | yes | `item` | player, item | PlayerItemConsumeEvent / PlayerItemConsumeEvent | ✅ before\|after | WIRED server.rs complete_eating wrapper: before cancelled=no effect, item kept; after only after the stack is consumed and effects/remainder applied (food, potion and ominous-bottle paths) |
| `player.item_drop` | before+after | yes | `item`, `count` | player, item, count | PlayerDropItemEvent / PlayerDropItemEvent | ✅ before\|after | WIRED server.rs player_drop_item (Q/inventory throw funnel) before drop_item: cancelled=item returned to inventory, item/count rewrite honoured (count clamped to stack; renamed item keeps stack side data); after in drop_item, which internal death/container drops also reach after-only |
| `player.item_pickup` | before+after | yes | `count` | player, item, count, entity_id | EntityPickupItemEvent / EntityItemPickupEvent | ✅ before\|after | WIRED server.rs try_pickup_item before add_to_inventory: cancelled=item left in world, count rewrite honoured as max pickup count clamped to the stack; after after merge |
| `player.held_item_change` | before+after | yes | `slot` | player, from_slot, slot | PlayerItemHeldEvent / PlayerItemHeldEvent | ✅ before\|after | WIRED server.rs set_selected_slot (MobEquipment packet) before+after; cancelled=resync old slot |
| `player.bed_enter` | before+after | yes | — | player, position | PlayerBedEnterEvent | ✅ before\|after | WIRED server.rs bed interact before begin_sleep (cancelled=no sleep; respawn point already set) + after; plugins.rs snapshot pose.sleeping edge also fires after, duplicate-after guard delivers one (server wrapper snapshots first, so the snapshot payload may win until claim_server_after is justified) |
| `player.bed_leave` | after | no | — | player, position | PlayerBedLeaveEvent | ✅ after | WIRED(after only) server.rs wake_player + damage wake (position=bed, reason) and plugins.rs snapshot pose.sleeping edge for wake causes outside those funnels; duplicate-after guard delivers one per wake |
| `player.sneak_toggle` | before+after | yes | `sneaking` | player, sneaking | PlayerToggleSneakEvent / PlayerToggleSneakEvent | ✅ before\|after | WIRED server.rs handle_auth_input sneak edge before+after (cancelled/rewrite back restores old state + resync); plugins.rs snapshot pose.sneaking edge also fires after, duplicate-after guard delivers one |
| `player.sprint_toggle` | before+after | yes | `sprinting` | player, sprinting | PlayerToggleSprintEvent / PlayerToggleSprintEvent | ✅ before\|after | WIRED server.rs handle_auth_input sprint edge before+after (cancelled/rewrite back restores old state + resync); plugins.rs snapshot pose.sprinting edge also fires after, duplicate-after guard delivers one |
| `player.flight_toggle` | before+after | yes | `flying` | player, flying | PlayerToggleFlightEvent / PlayerToggleFlightEvent | ✅ before\|after | WIRED server.rs set_flying after flight_allowed gate, before assign; cancelled/flying rewrite to current state=keep state + resend abilities; after with final state |
| `player.exp_change` | before+after | yes | `amount` | player, amount | PlayerExpChangeEvent / PlayerExperienceChangeEvent | ✅ before\|after | WIRED natural server.rs before+after (lane54): orb pickup post-mending leftover, /xp points+level form via SetXp delta (cause=command), enchanting/anvil level spend (cause=enchant/anvil, cancel=no deduction, station proceeds), death reset (cause=death, cancel keeps XP, orbs still drop; keepInventory fires nothing), extra-world direct XP, plugin set_xp/level-form add_xp applier (cause=plugin); amount rewrite + cancelled honoured, after on commit with actual delta, duplicate-after guard vs snapshot xp_total echo delivers one total; amount-form add_xp host call gated in plugins.rs before queueing (after=queued), never double-fired; restore/join XP load NOT fired |
| `player.level_change` | after | no | — | player, old_level, new_level | PlayerLevelChangeEvent | ✅ after | WIRED(after only) plugins.rs set_snapshot xp_level diff (player_json_full feed; covers orb/command/plugin gains once the snapshot refreshes, intermediate levels between snapshots coalesce, join/restore first sighting NOT fired); a direct server.rs xp funnel hook is NOT fired yet |
| `player.food_change` | before+after | yes | `food`, `saturation` | player, food, saturation, cause | FoodLevelChangeEvent / PlayerExhaustionEvent | ✅ before\|after | WIRED natural server.rs before+after (lane54): eating held food + cake (cause=eating, cancel keeps old values, item/effects still apply), survival-tick discrete hunger/saturation point change only (cause=drain on a fall, survival_tick on peaceful refill/saturation-effect rise; gated pre-sync, cancel restores pre-tick values with exhaustion spent, regen heal folded that tick stands), respawn reset 20/5 (cause=respawn); food/saturation rewrite clamped 0..=20, saturation capped at food, cancelled honoured, after on commit, duplicate-after guard vs snapshot echo delivers one total; plugin set_food/set_saturation gated in plugins.rs before queueing (after=queued), never double-fired; join/restore load NOT fired |
| `player.fish` | before+after | yes | `catch`, `xp` | player, state, catch, xp, hook_position | PlayerFishEvent | ✅ before\|after | WIRED server.rs reel_fishing after loot roll, before spawn; cancelled=no catch (hook removal + rod damage still happen), catch rewrite honoured when it names an item, xp rewrite NOT honoured yet |
| `player.enchant` | before+after | yes | `enchants`, `cost` | player, item, enchants, cost, position | EnchantItemEvent | ✅ before\|after | WIRED server.rs handle_station_request enchanting arm before consume/deduct; cancelled=no enchant + resync, cost rewrite honoured, enchants rewrite NOT honoured yet |
| `player.trade` | before+after | yes | `result`, `cost` | player, villager, result, cost | VillagerTradeEvent/PlayerTradeEvent | ✅ before\|after | WIRED server.rs execute_trade_for after can_pay, before execute_trade; cancelled=refuse trade, result/cost rewrites NOT honoured yet (v1 cancel-only) |
| `player.sign_edit` | before+after | yes | `lines` | player, position, lines, side | SignChangeEvent / SignChangeEvent | ✅ before\|after | WIRED server.rs handle_sign_edit (client BlockActorData submit, only from the player OpenSign was sent to on placement/interact, that side only; waxed/adventure/spectator/out-of-reach refused + resync, dye/glow/honeycomb applicators keep their arms); lines rewrite honoured (sanitised, 4x384 cap), cancelled=keep old text + resync sender; after with final lines; unchanged submit fires neither phase; phone unverified |
| `player.book_edit` | before+after | yes | `title`, `pages`, `author` | player, item, slot, action, page, secondary_page, text, title, author, pages, old_pages, signing, generation | PlayerEditBookEvent | ✅ before\|after | WIRED server.rs handle_book_edit (BookEdit 0x61 replace/add/delete/swap/sign on the held writable_book, vanilla Bedrock limits 50 pages/256 chars per page/16-char title; invalid edit or cancelled=discard + inventory resync, no event for an invalid edit); pages rewrite honoured after revalidation (invalid rewrite discards), title/author rewrites honoured when signing only; signing stamps written_book NBT title/author/xuid/generation and resyncs, after with final values; written books not editable, crafting-grid book copying (generation+1) NOT wired |
| `player.bucket_fill` | before+after | yes | `item` | player, block, position, item | PlayerBucketFillEvent | ✅ before\|after | WIRED server.rs try_item_on_block BucketFill arm + try_cauldron fill arm before set_block/replace_held; cancelled=no fill, item rewrite honoured at the item-on-block site only |
| `player.bucket_empty` | before+after | yes | `block` | player, block, position, item | PlayerBucketEmptyEvent | ✅ before\|after | WIRED server.rs BucketEmpty/mob-bucket arm + fluid placement + try_cauldron empty arm before place/replace_held; cancelled=no place, block rewrite honoured at the mob-bucket site only |
| `player.portal` | before+after | yes | `to_position`, `to_dimension` | player, from_position, to_position, to_dimension, portal_type | PlayerPortalEvent | ✅ before\|after | WIRED server.rs gate_portal before change_dimension (fires before player.dimension_change, sends no packets so heavy-packet stagger is untouched); cancelled=stay + portal cooldown, to_position/to_dimension rewrites honoured (dimension clamped 0..=2); after via fire_portal_after |
| `player.animation` | before+after | yes | `animation` | player, animation | PlayerAnimationEvent / PlayerAnimationEvent | ✅ before\|after | WIRED server.rs swing_arm + player.play_animation applier: before cancelled=do not broadcast/queue (animation rewrite honoured at host-call site when revalidated known); after only after the animate packet is broadcast, never at queue time or for unwired named animations |
| `player.velocity` | before+after | yes | `velocity` | player, velocity, cause | PlayerVelocityEvent | ✅ before\|after | WIRED natural server.rs knockback_player before+after (melee combat + explosion/wind-burst blast, cause=melee/blast; chained after entity.knockback at the same site, either cancel = no motion packet and no velocity change, velocity rewrite clamped +-100) + plugins.rs player.set_velocity host call (rewrite/cancel before queueing, after=queued); riptide/elytra/mob motion do NOT fire this event |
| `player.resource_pack_status` | after | no | — | player, status, pack_id | PlayerResourcePackStatusEvent / PlayerResourcePackResponseEvent | ✅ after | WIRED(after only) server.rs resource-pack response dispatch after the status match (status normalized 1..=4 across protocols; pack_id is the UUID for a single served pack and null with none/multiple; never delays send_pre_spawn/heavy stagger) |
| `player.input` | after | no | — | player, input_flags | PlayerInputEvent (PocketMine) | ✅ after | WIRED(after only, catalog) server.rs handle_auth_input end (before auth tail); gated has_listeners (per-packet hot path); input_flags=auth flags; observe only, cannot cancel |
| `player.advancement_done` | after | no | — | player, advancement | PlayerAdvancementDoneEvent | ✅ after | WIRED(after only, catalog) server.rs Effect::Advancement grant arm when newly inserted; revoke does not fire; observe only, cannot cancel |
| `player.statistic_increment` | before+after | yes | `amount` | player, statistic, type, key, amount, previous_value | PlayerStatisticIncrementEvent | ✅ before\|after | WIRED single Stats funnel (crates/velors-gameplay stats.rs add_canonical+add_tick_mask: jump/mined/deaths/movement/tick counters/crafted/dropped+drop/picked_up/used) queued when listened to, gated+applied in server.rs gate_statistic_queue (drained at survival tick, block break, craft, drop, pickup, save, disconnect); cancelled=no increment, amount rewrite clamped i32::MIN..i32::MAX; statistic=canonical type/key with type+key split out, previous_value=value before this increment; resets (time_since_rest/death timers) and load/set_received do NOT fire; no listeners=exact vanilla apply |
| `player.recipe_discover` | before+after | yes | — | player, recipe | PlayerRecipeDiscoverEvent | ✅ before\|after | WIRED server.rs unlock_recipes_for_item clone-peek: before per candidate recipe, cancelled=that recipe stays locked (others still unlock); after per recipe actually committed |
| `player.egg_throw` | before+after | yes | `num_hatches`, `hatching_type` | player, egg, num_hatches, hatching_type | PlayerEggThrowEvent | ✅ before\|after | WIRED entities egg-hit vanilla decision (1/8, 1/32 of those 4) via EggThrow, server gate before spawn; cancelled=no hatch, num_hatches 0..=16 + hatching_type rewrite; dispenser eggs ungated |
| `player.shear_entity` | before+after | yes | — | player, entity, item | PlayerShearEntityEvent | ✅ before\|after | WIRED server.rs interact_mob clone-predict gate: before fires on the predicted sheared transition, cancelled=whole interact discarded (no wool/damage/metadata); after once sheared |
| `player.riptide` | before+after | yes | `velocity` | player, item, velocity | PlayerRiptideEvent | ✅ before\|after | WIRED server.rs trident riptide launch arm; cancelled=no launch (trident kept, no durability), velocity rewrite honoured |
| `player.swap_hand_items` | before+after | yes | `main_hand`, `off_hand` | player, main_hand, off_hand | PlayerSwapHandItemsEvent | ✅ before\|after | WIRED server.rs right-click offhand equip + clone-predicted pure-player stack-request/legacy swaps: before cancelled=swap not applied (resync/failure response), main_hand/off_hand item-name rewrites honoured; after with final hands (snapshot diff remains a guarded second source); container-touching swaps fire no before (snapshot after may still fire), identical-stack swaps are indistinguishable in the snapshot source |
| `player.item_mend` | before+after | yes | `repair_amount` | player, item, repair_amount, xp_orb | PlayerItemMendEvent | ✅ before\|after | WIRED server.rs XpPickup mending_pick gate before damage/XP mutation; cancelled or repair_amount=0=whole orb to levels, repair_amount rewrite clamped 0..=vanilla restored, consumed=ceil(repair/ratio) leftover to levels; after only when repair applied |
| `player.harvest_block` | before+after | yes | `items` | player, block, position, items | PlayerHarvestBlockEvent | ✅ before\|after | WIRED server.rs sweet_berry_bush + cocoa right-click harvest arms; cancelled=no drops and no age reset, items rewrite honoured for the dropped item name (count unchanged); other crops have no right-click harvest funnel and do NOT fire |
| `player.spawn_change` | before+after | yes | `spawn_position`, `dimension` | player, spawn_position, dimension, cause | PlayerSpawnChangeEvent | ✅ before\|after | WIRED server.rs bed set-spawn + respawn-anchor set + Effect::SetSpawnpoint via gate_spawn_change; cancelled=keep old spawn (bed sleep still proceeds), spawn_position/dimension rewrite honoured |
| `player.allow_flight_change` | before+after | yes | `allowed` | player, allowed, cause | PlayerAllowFlightChangeEvent | ✅ before\|after | WIRED server.rs set_gamemode allow-flight edge (creative/spectator vanilla) before apply/abilities packet; cancelled=keep old allowed via override (gamemode still changes), allowed rewrite sets override honoured by abilities/packets/set_flying, cleared on next gamemode change; after only on effective change |
| `player.locale_change` | after | no | — | player, locale, previous_locale, cause | PlayerLocaleChangeEvent | ✅ after | WIRED(after only, catalog) server.rs apply_player_locale at login from ClientData LanguageCode (sanitised, snapshot `player.locale`, `""` = unknown; previous_locale=`""` on fresh session, unknown→unknown fires nothing); Bedrock has no mid-session client-settings/language packet, so a language change surfaces on next login; observe only, cannot cancel |
| `player.chunk_load` | after | no | — | player, chunk, dimension | PlayerChunkLoadEvent | ✅ after | WIRED(after only, catalog) server.rs flush_chunk_queue + flush_all_chunk_queues per chunk actually sent to this player; gated has_listeners; observe only, cannot cancel |
| `player.chunk_unload` | after | no | — | player, chunk, dimension | PlayerChunkUnloadEvent | ✅ after | WIRED(after only, catalog) server.rs queue_chunks diff of sent_chunks around rebuild (publisher-update forget; no explicit forget packet exists); observe only, cannot cancel |
| `player.spectate_entity` | before+after | yes | `target` | player, target | PlayerStartSpectatingEntityEvent | ✅ before\|after | WIRED server.rs Effect::Spectate with a target label (/spectate command path; spectator mode + teleport, no true first-person spectating); cancelled=label not stored (command gamemode/teleport effects are separate and NOT gated), target rewrite honoured for the stored label |
| `player.stop_spectating` | before+after | yes | — | player, target | PlayerStopSpectatingEntityEvent | ✅ before\|after | WIRED server.rs Effect::Spectate with no target; cancelled=label kept; gamemode restore effect is separate and NOT gated |
| `player.hide_entity` | before+after | yes | — | player, entity | PlayerHideEntityEvent | ✅ before\|after | WIRED server.rs apply_plugin_action player.hide_entity before+after (host call queues; gate at apply): cancelled=stay visible, no after; already-hidden/unknown/self is a no-op with no event; applied=RemoveActor (+PlayerList REMOVE for a player) then hidden-set insert, send filter + mob-visibility sync keep spawn/movement/metadata/equipment/animation packets from the viewer; after only when applied |
| `player.show_entity` | before+after | yes | — | player, entity | PlayerShowEntityEvent | ✅ before\|after | WIRED server.rs apply_plugin_action player.show_entity before+after (host call queues; gate at apply): cancelled=stay hidden, no after; not-hidden is a no-op with no event; applied=hidden-set removal then PlayerList/AddPlayer+equipment (player, same world+dimension; list-only cross-dimension) or mob-visibility resync / item/projectile/orb AddActor; a despawned entity's stale entry clears with no add packet; after only when applied |
| `player.transfer` | before+after | yes | `address`, `port` | player, address, port | PlayerTransferEvent (PocketMine) | ✅ before\|after | WIRED server.rs Effect::Transfer per target before transfer_packet; cancelled=skip that target, address/port rewrite honoured (port clamped 1..=65535) |
| `player.creation` | before+after | yes | `display_name` | player, display_name | PlayerCreationEvent (PocketMine) | ✅ before\|after | WIRED server.rs handle_login right after login parse (before ban/whitelist/pre_login) and after username assignment; cancelled=disconnect, display_name rewrite honoured (becomes the login name checked by bans/whitelist) |
| `player.data_save` | after | no | — | player | PlayerDataSaveEvent (PocketMine) | ✅ after | WIRED(after only, catalog) server.rs save_all_players + session-drop save, only when save_player actually wrote (gate passed and write ok); observe only, cannot cancel |
| `player.exhaustion` | before+after | yes | `amount` | player, amount, cause | PlayerExhaustionEvent (PocketMine) | ✅ before\|after | WIRED player.rs exhaustion funnel (jump/sprint_jump/block_broken/hunger effect/sprint+swim distance/regen; attack+damage_taken charges funnel too but their server call sites are not wired yet) queued when listened to, gated+applied in server.rs gate_exhaustion_queue; cancelled=no charge, amount rewrite clamped 0..40; no listeners=exact vanilla apply |
| `player.armor_stand_manipulate` | before+after | yes | `item` | player, entity, slot, item | PlayerArmorStandManipulateEvent | ✅ before\|after | WIRED server interact_armor_stand: sneak=cycle 13 poses (key 78), held=equip/swap, empty=take nearest click slot; cancelled=no swap/pose+resync, item rewrite honoured |

#### block (36)

| Event | Phase | Cancellable | Mutable | Payload | Paper/PocketMine | Wired | Wiring |
|---|---|---|---|---|---|---|---|
| `block.break` | before+after | yes | `drop_items`, `xp_drop` | player, block, position, dimension, drop_items, xp_drop, tool | BlockBreakEvent / BlockBreakEvent | ✅ before\|after | WIRED server.rs break_block; cancelled + drop_items honoured |
| `block.place` | before+after | yes | `block` | player, block, position, dimension, against, face, item | BlockPlaceEvent / BlockPlaceEvent | ✅ before\|after | WIRED server.rs place path before+after; cancelled honoured, block rewrite NOT honoured yet (integrator TODO) |
| `block.damage` | before+after | yes | `progress` | player, block, position, progress | BlockDamageEvent / BlockDamageEvent | ✅ before\|after | WIRED server.rs attack_block start only (progress 0, never per tick); cancelled=stop_break + crack resync, progress rewrite clamped 0..1 as initial progress; after with final progress |
| `block.interact` | before+after | yes | — | player, block, position, face, item | PlayerInteractEvent(block) / PlayerInteractEvent | ✅ before\|after | WIRED server.rs interact_block beside player.interact: before cancelled=no interaction (resync), after at entry (before the interaction itself completes) |
| `block.form` | before+after | yes | `block` | block, position, dimension, cause, previous_block | BlockFormEvent | ✅ before\|after | WIRED server.rs EngineWorld write gate in tick_block_engines (native block_tick + java-engine bridge writes: snowfall `snow`, water `freeze`, concrete-powder `concrete_powder`) + Frost Walker `frost_walker` + snow-golem trail `snow_golem`; gated has_listeners; cancelled=no form (retries on next sample/neighbour update), `block` rewrite honoured for a registered name at default state; piston-moved snow/ice, wet-sponge drying, lava/water stone do NOT fire |
| `block.fade` | before+after | yes | — | block, position, dimension, cause, new_block | BlockFadeEvent | ✅ before\|after | WIRED server.rs EngineWorld write gate in tick_block_engines (native + bridge: ice/snow_layer/frosted_ice melt incl. frosted age stages, snow height decrease); gated has_listeners; cancelled=keep block (retries on next melt sample); fire-burn snow/ice removal also surfaces as cause `melt` until block.burn distinguishes it |
| `block.grow` | before+after | yes | `block` | block, position, dimension, cause | BlockGrowEvent / BlockGrowEvent | ✅ before\|after | WIRED server.rs grow_tree_at beside world.structure_grow (sapling/bonemeal tree site); cancelled=no growth; block rewrite NOT honoured; crop/sapling random-tick growth inside block_tick does NOT fire |
| `block.spread` | before+after | yes | `block` | block, source, source_position, position, dimension | BlockSpreadEvent / BlockSpreadEvent | ✅ before\|after | WIRED block_tick spread writes via EngineWorld gate in tick_block_engines (grass/mycelium, mushroom, vine, fire spread); cancelled=no spread, block rewrite honoured for real registry blocks; sculk cursor spread NOT fired |
| `block.burn` | before+after | yes | — | block, position, dimension, cause | BlockBurnEvent | ✅ before\|after | WIRED block_tick fire checkBurnOut via EngineWorld gate; cancelled=block survives (TNT does not prime), after on destruction |
| `block.ignite` | before+after | yes | `cause` | block, position, dimension, cause, player | BlockIgniteEvent | ✅ before\|after | WIRED server.rs flint-and-steel (interact_block) + fire-charge (try_item_on_block) player sites, before portal ignition/fire placement; cancelled=no fire and item not spent/damaged; cause rewrite NOT honoured; lava/fire-spread/fire-aspect natural paths do NOT fire |
| `block.explode` | before+after | yes | `blocks`, `yield` | block, position, dimension, blocks, yield | BlockExplodeEvent / BlockExplodeEvent | ✅ before\|after | WIRED server.rs explode() block-source callers (bed + respawn anchor); cancelled=no explosion; blocks/yield rewrite NOT honoured (block list computed inside entities::explode); plugin world.create_explosion does NOT fire this (world.explosion covers it) |
| `block.piston_extend` | before+after | yes | `blocks` | position, direction, blocks, dimension | BlockPistonExtendEvent | ✅ before\|after | WIRED redstone.rs piston peek/gate (lane 51): collect_push moved set peeked before any world write in piston_set_gated, fired from the server.rs tick_block_engines gate closure (has_listeners-armed; no listeners = no plan built, vanilla path); cancelled = no extend (head/blocks/breakables/sound/descriptors untouched, no after, blocked-retry NOT armed so steady power does not re-fire the handler -- next recompute re-offers); jammed/immovable/>12 extension does not fire (vanilla does not move); blocks = real moved list [{block, position:{x,y,z}}] source cells (empty extending into air/breakable), blocks rewrite honoured as kept subset (invented/duplicate cells dropped; kept set must be destination-closed and vacate the head cell or the vanilla list applies; breakables destroyed only where a kept block or the head lands); after fires same tick with the final carried list; bridge-attached redstone fires neither phase (bridge owns piston timing) |
| `block.piston_retract` | before+after | yes | `blocks` | position, direction, blocks, dimension | BlockPistonRetractEvent | ✅ before\|after | WIRED redstone.rs piston peek/gate (lane 51): sticky-pull moved set peeked before the head comes off in piston_set_gated (own head cell vacating, mismatched arm still jams the pull), fired from the server.rs tick_block_engines gate closure (has_listeners-armed; no listeners = no plan built, vanilla path); cancelled = no retract (head stays, pull not applied, no sound/descriptor/after; next recompute re-offers, steady unpower does not re-fire); blocks = real pulled list [{block, position:{x,y,z}}] source cells (empty for plain retract or jammed/absent pull), blocks rewrite honoured as kept subset (invented/duplicate cells dropped; kept set must be destination-closed or the vanilla list applies; empty kept = retract pulls nothing; breakables destroyed only where a kept block lands); after fires same tick with the final pulled list; bridge-attached redstone fires neither phase (bridge owns piston timing) |
| `block.dispense` | before+after | yes | `item` | block, position, item, velocity | BlockDispenseEvent | ✅ before\|after | WIRED server.rs dispense_from peek-then-commit (containers peek_dispense/commit_dispense): before cancelled=item stays in dispenser, no cue/action; item rewrite honoured (action reclassified, dropper stays drop); after only once the dispensed action completes/ejects, not when the stack is returned to the dispenser |
| `block.redstone_change` | before+after | yes | `new_current` | block, position, dimension, old_current, new_current | BlockRedstoneEvent | ✅ before\|after | WIRED redstone.rs recompute_depth wire-current + device-input funnel via server.rs gated entries (notify/tick/lever/source/plate/container/detector/sculk); gated has_listeners (no listeners = vanilla path, only changed cells fire, steady circuit fires nothing); cancelled = cell keeps old_current, new_current rewrite clamped 0..15 applied to wire state/cache, weak power and device input this recompute, neighbour wire decay not re-relaxed (cancel/rewrite each offered cell); after = final current, cancelled fires no after; NOT fired: velors-bridge-attached graph, source block's own output, door/trapdoor/gate/rail/chain-command/head/torch/diode cell input (feeding wire fires; direct source with no wire fires nothing), extra worlds (redstone is main-world only) |
| `block.leaves_decay` | before+after | yes | `drops` | block, position, dimension, drops | LeavesDecayEvent | ✅ before\|after | WIRED server.rs BlockEffect::LeavesDecay arm (block_tick distance-7 non-persistent leaf, random + neighbour-armed scheduled tick; engine defers removal so before runs pre-clear, gated has_listeners); cancelled=leaf stays, no drops, no after (re-samples later); drops rewrite=item names at count 1 each, unchanged keeps rolled vanilla sapling/apple/stick |
| `block.fertilize` | before+after | yes | — | player, block, position, item | BlockFertilizeEvent | ✅ before\|after | WIRED server.rs bonemeal arm in try_item_on_block before bonemeal_use (pass targets never fire); cancelled=no growth, item kept |
| `block.fluid_flow` | before+after | yes | `block` | block, from_position, to_position, dimension | BlockFromToEvent / LiquidFlowEvent | ✅ before\|after | WIRED block_tick fluid_tick flow writes via EngineWorld gate in tick_block_engines (water/lava flow down, sideways spread, and the stone/obsidian/cobblestone a flow into the opposite fluid forms); gated has_listeners before payload build (very hot); cancelled=no flow write and no wash-away drops (that direction only sideways), block rewrite honoured when it names a real registry block (unknown keeps vanilla; rewritten fluid keeps liquid_depth and reschedules, rewritten solid does not); own-cell level recompute/recede/source-forming, nether evaporation, own-cell interaction (basalt etc.) and attached-bridge internal fluid writes do NOT fire |
| `block.physics` | before+after | yes | `block` | block, position, source_position, dimension | BlockPhysicsEvent | ✅ before\|after | WIRED server.rs notify_block_changed funnel after block.update, before the bamboo support judgement and the block-tick neighbour queue both engines drain; gated has_listeners before payload build (very hot) and deduped per cell per tick (repeat notify proceeds vanilla, no re-fire); cancelled=no support judgement, no neighbour queue (no support pop/gravity schedule/fluid-fire wake/bridge neighbour notify from this cell), redstone changed cells not neighbour-queued and no portal ignite, but the redstone recompute itself still runs; block rewrite honoured when it names a real registry block (unknown keeps vanilla), written+broadcast without re-notifying; per changed cell, not per affected neighbour; main world only; engine-internal block_tick re-notifies do NOT fire |
| `block.drop_item` | before+after | yes | `drops` | block, position, dimension, drops, player | BlockDropItemEvent | ✅ before\|after | WIRED server.rs break_block drop loop (full list known, after block.break before, before spawning); cancelled=no drops, drops rewrite=item names at count 1 each (unchanged list keeps original counts); other drop sources NOT fired yet |
| `block.container_open` | before+after | yes | — | player, block, position, container_type | InventoryOpenEvent(container) | ✅ before\|after | WIRED server.rs do_open_container beside inventory.open: before cancelled=no open, after at materialise (before lock/blocked checks, so after can fire for an open that then fails) |
| `block.can_build` | before+after | yes | `buildable` | player, block, position, buildable | BlockCanBuildEvent | ✅ before\|after | WIRED server.rs placement path after support/obstruction checks pass, before block.place; buildable=true, cancelled or buildable=false rewrite=no placement, item kept |
| `block.multi_place` | before+after | yes | `blocks` | player, blocks, position, item | BlockMultiPlaceEvent | ✅ before\|after | WIRED server.rs placement path when a partner cell exists (door/bed/tall plant), before block.place; cancelled=neither part placed, item kept; blocks rewrite NOT honoured |
| `block.cauldron_level_change` | before+after | yes | `level` | block, position, dimension, level, cause, player | CauldronLevelChangeEvent | ✅ before\|after | WIRED server.rs try_cauldron after plan/runtime resolution, before the state write; cancelled=no change and held item kept, level rewrite honoured (clamped 0..=6, runtime recomputed; liquid and held-item outcome unchanged); rain-drip fill in block tick does NOT fire |
| `block.note_play` | before+after | yes | `note` | block, position, dimension, note, instrument | NotePlayEvent | ✅ before\|after | WIRED server.rs BlockEffect::NotePlay arm (redstone and hand-click funnels); cancelled=silent, note rewrite honoured as pitch clamped 0..=24 (pitch already cycled by the redstone engine before this gate) |
| `block.furnace_burn` | before+after | yes | `burn_time` | position, dimension, fuel, burn_time | FurnaceBurnEvent | ✅ before\|after | WIRED server.rs tick_containers via containers.rs tick_furnace_gated peek/commit (furnace/blast furnace/smoker fuel consume; peek burn_time is the post-halving ticks actually granted); gated has_listeners before payload; burn_time rewrite clamped 1..=1000000 commits as burn left+total, cancelled=fuel not consumed, no burn, re-peeked next tick; after with final burn_time after the container pass |
| `block.furnace_extract` | before+after | yes | `xp` | player, position, dimension, item, xp | FurnaceExtractEvent | ✅ before\|after | WIRED server.rs furnace-family result-slot player take (stack-request move/swap/drop + legacy transaction result decrease; vanilla XP payout adopted: stored pool planned floor+fraction-roll via inventory::gameplay::furnace_xp_plan, drained on commit, orbs at player); gated has_listeners before payload; xp rewrite clamped 0..=100000 replaces payout (pool still drains), cancelled=no take and pool untouched; after with final xp after the take lands; hopper/automation pulls and creative destroy do NOT fire and keep the pool; block-break XP payout unchanged |
| `block.furnace_start_smelt` | before+after | yes | `total_cook_time` | position, dimension, input, total_cook_time | FurnaceStartSmeltEvent | ✅ before\|after | WIRED server.rs tick_containers via containers.rs tick_furnace_gated peek/commit (cook cycle progress 0->cooking while lit/can-cook, once per item incl. next item on the same fuel and relight after progress decays to 0); gated has_listeners before payload; total_cook_time rewrite clamped 1..=1000000 commits for that cycle, cancelled=no cook, latched against that input until swap/remove (already-burning fuel keeps burning down, no further fuel peeked); after with final total after the container pass; committed total/cancel latch are runtime-only (restart reverts to the recipe total) |
| `block.cook` | before+after | yes | `result` | position, dimension, input, result | BlockCookEvent | ✅ before\|after | WIRED server.rs tick_containers via containers.rs tick_furnace_cook_gated/tick_campfire_cook_gated peek/commit (furnace/blast furnace/smoker + campfire cook finish); gated has_listeners before payload; result rewrite honoured when a known item that can land in the result slot (unknown rewrite falls back to vanilla result, unlandable rewrite holds like cancel), cancelled=cook holds at completion (furnace progress total-1 / campfire timer 599, input+result+stored XP untouched, re-peeked next tick while lit; that tick's burn still decrements); after with final result after commit |
| `block.bell_ring` | before+after | yes | — | block, position, dimension, player, direction | BellRingEvent | ✅ before\|after | WIRED server.rs try_hand_use_block bell arm; cancelled=no ring cue; projectile-hit bell path does NOT fire |
| `block.flower_pot_manipulate` | before+after | yes | `item` | player, block, position, item, placing | PlayerFlowerPotManipulateEvent | ✅ before\|after | WIRED server.rs try_hand_use_block flower_pot arm (vanilla insert/remove, all pottable plants, FlowerPot BE PlantBlock, break spill); cancelled=no insert/take and held kept, item rewrite honoured only to another pottable plant (inserted/received plant); occupied+plant-held and empty+non-plant are vanilla Pass and do not fire; extra worlds Pass (no routed container store) |
| `block.beacon_effect` | before+after | yes | `effect`, `duration`, `amplifier` | block, position, dimension, player, effect, duration, amplifier | BeaconEffectEvent | ✅ before\|after | WIRED server.rs tick_beacons per affected player per effect; gated has_listeners; cancelled=that player gets no such effect this cycle, effect/duration/amplifier rewrite honoured (effect must be a known effect name) |
| `block.sponge_absorb` | before+after | yes | `blocks` | block, position, dimension, blocks | SpongeAbsorbEvent | ✅ before\|after | WIRED block_tick neighbour-update sponge arm via EngineWorld gate in tick_block_engines (vanilla BFS depth 6, max 64 cells: water/flowing water drained, kelp/seagrass dropped, waterlogged cells drained; sponge becomes wet_sponge + absorb sound only when at least one cell drains; wet sponge dries in the nether and in a furnace, neither fires this event); gated has_listeners before payload build; cancelled=no drain, sponge stays dry, no sound; blocks rewrite honoured as kept absorb list intersected with the vanilla plan (removed cells keep their water, invented/duplicate cells dropped, emptied list absorbs nothing); attached-bridge internal sponge writes do NOT fire |
| `block.crafter_craft` | before+after | yes | `result` | position, dimension, result, recipe | CrafterCraftEvent | ✅ before\|after | WIRED server.rs crafter_fire peek/commit (containers crafter_peek/crafter_commit): before gated has_listeners after vanilla recipe match, cancelled=peek dropped grid untouched no animation, result rewrite honoured as validated item id at recipe count (rename drops identity data, invalid id keeps vanilla result), commit refused if grid/disabled changed under gate; output then remainders ejected front (front container or item entity, no grid stash/jam); no recipe=no fire; after with final result |
| `block.update` | before+after | yes | `block` | block, position, source_position, dimension | BlockUpdateEvent (PocketMine) | ✅ before\|after | WIRED server.rs notify_block_changed entry, before block.physics and the whole neighbour dispatch (support judgement, block-tick neighbour queue, redstone recompute, portal ignite); gated has_listeners before payload build (very hot) and deduped per cell per tick (repeat notify proceeds vanilla, no re-fire); cancelled=no neighbour dispatch at all (block.physics does not fire either), light/POI bookkeeping still runs; block rewrite honoured when it names a real registry block (unknown keeps vanilla), written+broadcast without re-notifying so the dispatch judges the rewritten cell; per changed cell, not per affected neighbour; main world only; engine-internal block_tick re-notifies do NOT fire |
| `block.sculk_bloom` | before+after | yes | `charge` | block, position, dimension, charge | SculkBloomEvent | ✅ before\|after | WIRED server.rs SpawnXp catalyst death-charge via EngineWorld gate in block_tick `catalyst_death_charge` (nearest catalyst within Bedrock range 10, bloom pulse 8 ticks); gated has_listeners before payload build; cancelled=no charge/bloom/spread and XP orbs drop normally, `charge` rewrite honoured clamped 0..=100000 (0 absorbs XP, no bloom/spread), after carries final charge; spread runs in block tick (vendored cursors with bridge attached, native harmonization otherwise: vein spread, sculk conversion, sensor/shrieker growth, decay) and does not re-fire per cursor |

#### entity (55)

| Event | Phase | Cancellable | Mutable | Payload | Paper/PocketMine | Wired | Wiring |
|---|---|---|---|---|---|---|---|
| `entity.spawn` | before+after | yes | `position`, `entity_type` | entity, entity_type, position, dimension, reason | EntitySpawnEvent/CreatureSpawnEvent / EntitySpawnEvent | ✅ before\|after | WIRED server.rs spawn_mob; cancelled honoured |
| `entity.despawn` | before+after | yes | `reason` | entity, reason | EntityRemoveEvent / EntityDespawnEvent | ✅ before\|after | WIRED natural despawn before (entities.rs propose_despawn, gated TickContext::despawn_gate from has_listeners either phase; far/random/water-ambient/trader/illusion/small-hostile expiry/creaking heart) -> server.rs DespawnMob gate: cancelled=mob stays, re-ask stamped +100t (not every tick), reason rewrite honoured at remove_mob_reason applier + after payload; plugins.rs entity.remove host call before (cancelled=do not queue; known-player ids queue ungated as applier refuses them; reason rewrite now honoured at applier); remove_mob after only when mob lived in that dim; peaceful purge / death / explosion removals do NOT fire before |
| `entity.death` | before+after | yes | `drops`, `xp_drop` | entity, cause, killer, drops, xp_drop | EntityDeathEvent / EntityDeathEvent | ✅ before\|after | WIRED server.rs kill_player + apply_entity_events batch funnel: before cancelled=survive (player kept at 1hp; mob resurrected, death drops/xp/split/remove events stripped from the batch before any apply); drops rewrite (list of item names or {item,count}) and xp_drop rewrite honoured on both paths; after with final drops/xp_drop |
| `entity.damage` | before+after | yes | `amount`, `cause` | entity, player, amount, cause, damager, projectile | EntityDamageByEntityEvent/EntityDamageEvent / EntityDamageEvent | ✅ before\|after | WIRED server.rs player_attack_mob + damage_player before+after (player-involved damage only); mob-on-mob damage NOT fired yet (needs event queue out of mob tick) |
| `entity.regain_health` | before+after | yes | `amount` | entity, amount, cause | EntityRegainHealthEvent / EntityRegainHealthEvent | ✅ before\|after | WIRED natural before+after: player hunger regen/peaceful/regeneration-effect heals queue in player.rs pending_heal (heal_gate from listeners) gated in server.rs tick_player_survival before vitals sync (cancel=no heal, regen exhaustion charge is entity.exhaustion's own gate; amount rewrite clamped 0..=1000, heal() re-caps); mob heals via entities.rs mob_heal intent (regeneration effect, axolotl play-dead, wither regen, end-crystal, witch drink, passive/bridge natural, food/iron-ingot feeding -- item consume stands on cancel) gated in server.rs MobHeal arm; plugins.rs entity.heal host call (amount rewrite + cancelled before queueing, after=queued); instant_health is owned by entity.potion_effect gate, not separately fired here |
| `entity.target` | before+after | yes | `target` | entity, target, previous_target, cause, transition, engine, dimension | EntityTargetEvent / EntityTargetEvent | ✅ before\|after | WIRED server.rs plugin_target_funnel (pre+post tick_entities diff of Mob::target vs baseline, one funnel for bedrock sidecar/java goals/plugin AI/hurt-by retaliation; payload entity/target/previous_target/cause=<transition>:<engine>/transition/engine/dimension, target={id,kind:player|mob}|null; before cancelled=previous target restored, target rewrite null/0=none, bare id or {id,kind} to a live player/mob (never self, invalid keeps engine target); cancel/rewrite enforced 100 ticks against engine re-decision without refiring, then event may fire again; after with final target only when transition stands; first sight silent baseline, dead/despawned mob fires no loss; in-tick decision movement that tick already happened, enforcement from next tick) |
| `entity.teleport` | before+after | yes | `to_position` | entity, from_position, to_position, cause | EntityTeleportEvent / EntityTeleportEvent | ✅ before\|after | WIRED natural before+after: enderman/shulker mob teleports (entities.rs MobTeleport intent, teleport_gate; cancelled=position restored, no sound/move/after, to_position rewrite honoured, commit broadcasts move + enderman sound then after); chorus fruit + ender pearl player teleports gated in server.rs chaining before player.teleport (either cancel=stay, pearl damage skipped on entity cancel); plugins.rs entity.teleport host call (skipped for snapshot-known player id); portal/gateway travel does NOT fire this -- entity.portal + entity.level_change already gate that move, firing teleport too would double-count |
| `entity.portal` | before+after | yes | `to_position`, `to_dimension` | entity, from_position, to_position, to_dimension, from_dimension, portal_type | EntityPortalEvent | ✅ | server.rs tick_entity_portals mob/item nether+end (instant, 300-tick cooldown, nether linking/creation, end platform/world-spawn) + end-gateway mob/item route; cancelled=stay + 100-tick cooldown, rewrites are the exact arrival |
| `entity.explode` | before+after | yes | `blocks`, `yield`, `radius` | entity, position, dimension, blocks, radius, yield | EntityExplodeEvent / EntityExplodeEvent | ✅ before\|after | WIRED server.rs explode() entity-source callers (EntityEvent::Explode + TNT minecart fuse/collision); cancelled=no explosion (source mob/cart already removed by its own path), radius rewrite honoured as power; blocks/yield rewrite NOT honoured (block list computed inside entities::explode) |
| `entity.projectile_launch` | before+after | yes | `velocity`, `projectile_type` | entity, shooter, projectile_type, velocity | ProjectileLaunchEvent / ProjectileLaunchEvent | ✅ before\|after | WIRED server.rs throw_projectile (player-thrown) + mob/dispenser SpawnProjectile site before push; cancelled=no launch (sentinel id 0, callers audited), velocity/projectile_type rewrites honoured at the player site |
| `entity.projectile_hit` | before+after | yes | — | entity, shooter, hit_entity, hit_block, position | ProjectileHitEvent / ProjectileHitEvent | ✅ before\|after | WIRED entities.rs tick_projectiles_gated ProjectileHitIntent (only when a before/after listener exists; no listeners = vanilla inline hit) -> server.rs apply_entity_event gate_x_intent before, apply_projectile_hit commit, after with final payload; cancelled entity hit = flies on from hit position, cancelled block hit = projectile removed with no hit effect; firework lifetime-expiry blast is not a hit and does NOT fire |
| `entity.shoot_bow` | before+after | yes | `force`, `arrow` | entity, bow, arrow, force | EntityShootBowEvent | ✅ before\|after | WIRED server.rs release_item bow arm (crossbow excluded) before arrow consumption/throw_projectile; cancelled=arrow kept, force rewrite clamped 0..1, arrow rewrite NOT honoured yet |
| `entity.tame` | before+after | yes | `owner` | entity, owner, player | EntityTameEvent | ✅ before\|after | WIRED server.rs interact_mob clone-predict gate: before fires on the predicted owner transition, cancelled=whole interact discarded (no consume/metadata), owner rewrite honoured; after with final owner; uncollar owner transfer is gated by `entity.uncollar` before (not tame before) and reported by the interact after-observe diff as tame after |
| `entity.breed` | before+after | yes | `baby` | entity, mother, father, breeder, baby, xp | EntityBreedEvent | ✅ before\|after | WIRED server.rs apply_entity_events batch funnel: before cancelled=baby spawn stripped from the batch before apply, parents restored to love/cooldown-ready (villager food/cooldown restored); baby kind rewrite honoured; after with parent ids and final baby kind, breeder/xp unknown (null) |
| `entity.transform` | before+after | yes | — | entity, from_type, to_type, cause | EntityTransformEvent | ✅ before\|after | WIRED entities.rs convert_mob TransformIntent funnel (cure/zombify/drown/water/freeze timers, lightning, mooshroom shear interact + dispenser shear) -> server.rs apply_entity_event gate before, apply_convert_mob commit, after (entity = old runtime id; new spawn id not in payload); cancelled = mob stays unconverted and conversion/cure timer reset so it does not re-fire next tick; mooshroom shear mushroom drops are already emitted before the gate |
| `entity.potion_effect` | before+after | yes | `effect`, `duration`, `amplifier` | entity, effect, duration, amplifier, cause, action | EntityPotionEffectEvent / EntityEffectEvent | ✅ before\|after | WIRED natural apply before+after: player funnel apply_effect_player_visible (splash/tipped via PlayerEffect, lingering timed + instant, beacon chaining after block.beacon_effect, conduit, sculk, omens, hero, /effect command) + food ApplyEffects specs in apply_consume_effects (probability pre-rolled with listeners so before only fires for an applying entry, cancel drops that spec, kernel then runs at 1.0) + mob MobEffect arm (projectile/splash payload, witch drink, villager level-up regen; cross-mob post-phase skips apply while potion_gate armed); cancelled=no effect, effect/duration/amplifier rewrites honoured (lingering-instant: amplifier scales amount, timed rewrite NOT honoured); plugins.rs player/entity add_effect+remove_effect and player.clear_effects host calls (entity.* skipped for snapshot-known player id; clear effect rewrite NOT honoured) with appliers not re-firing; natural remove/clear (milk/honey kernel) NOT fired |
| `entity.combust` | before+after | yes | `duration` | entity, duration, cause | EntityCombustEvent | ✅ before\|after | WIRED server.rs ignite_player funnel (players only, gate only when the burn would extend; duration rewrite clamped, cancelled=no ignite) + after; plugins.rs snapshot on_fire edge also fires after, duplicate-after guard delivers one; mob ignition NOT fired yet (entities.rs fire_ticks, X class) |
| `entity.mount` | before+after | yes | — | entity, vehicle, player | EntityMountEvent / EntityMountEvent | ✅ before\|after | WIRED server.rs mount_vehicle after vehicle/seat checks: before cancelled=no mount, after after linking; also fires vehicle.enter |
| `entity.dismount` | before+after | yes | — | entity, vehicle, player | EntityDismountEvent | ✅ before\|after | WIRED server.rs dismount_vehicle: before only for voluntary dismount (hop=true; cancelled=stay mounted), forced dismounts fire after only; also fires vehicle.exit |
| `entity.leash` | before+after | yes | — | entity, holder, player | PlayerLeashEntityEvent | ✅ before\|after | WIRED server.rs interact_mob clone-predict gate + boat leash branch: before cancelled=whole interact discarded / boat stays unleashed, lead not consumed; after with final holder |
| `entity.unleash` | before+after | yes | `reason` | entity, holder, reason | EntityUnleashEvent | ✅ before\|after | WIRED server.rs interact_mob clone-predict gate + boat detach branch: before cancelled=leash kept, no lead drop; reason rewrite honoured in after payload; tick leash-break + death detach paths NOT fired yet |
| `entity.pickup_item` | before+after | yes | `count` | entity, item, count, entity_id, dimension, position | EntityPickupItemEvent | ✅ before\|after | WIRED server.rs gated snapshot-diff around tick_entities (snapshot only with listeners): vanilla loot-pass pickup (canPickUpLoot equipment, fox/allay/panda/dolphin, piglin, villager) attributed by ground-stack shrink + mob item-field gain; cancelled=mob fields reverted + ground stack restored whole (remainder/swap spawns + RemoveItem dropped), count rewrite returns excess to ground and trims pocket/held/offhand/inventory (villager food points scale; 1-item equip/mouth takes clamp at 1), after with final count; unpaired shrink (despawn/lava) and same-tick death do not fire |
| `entity.drop_item` | before+after | yes | `item`, `count` | entity, item, count, cause, dimension, position | EntityDropItemEvent | ✅ before\|after | WIRED server.rs: death loot + guaranteed fox/allay/panda/dolphin held, allay pocket, piglin offhand via entities MobDropItem gate in apply_entity_event (cause=death); held drops (fox spit/eat-container, allay deliver, dolphin throw, piglin barter, equipment swap, villager throw) via the gated snapshot-diff, allay interact take-back via interact diff (cause=interact); cancelled=no spawn + mob fields reverted (same-tick pickup swap/spit suppresses spawn only, old stack lost), item rewrite validated id (invalid keeps vanilla), count clamped to stack, after with final values; unpaired spawns (egg laying, block remainders) do not fire |
| `entity.interact` | before+after | yes | `item` | entity, player, item, dimension, position, completed | PlayerInteractEntityEvent / EntityInteractEvent | ✅ before\|after | WIRED server.rs interact_mob mob path (name tag + entities::interact_mob; vehicle/item-frame branch returns before this gate, player.interact_entity still gates the whole entry and fires first): before cancelled=no mob interaction, item rewrite honoured as the item vanilla logic sees (known item names only, unknown keeps original; consume/damage/replace-held still apply to the real held stack); after ONLY when the vanilla interaction completed (substantive effect/state-sync/marker, trade/mount markers verified landed, horse-breaking buck via temper diff, name-tag rename landed) — NOT on pass, refusal (villager baby/nitwit/unemployed, zombie villager without weakness, saddle-first, unrenamed tag) or failed trade/mount; missing/dead mob or past 7.0 reach fires neither phase |
| `entity.villager_trade` | before+after | yes | `result` | entity, player, result, cost | VillagerAcquireTradeEvent/TradeSelectEvent | ✅ before\|after | WIRED server.rs execute_trade_for beside player.trade; cancelled=no trade; result rewrite NOT honoured (offer committed inside entities::execute_trade) |
| `entity.villager_profession` | before+after | yes | `profession` | entity, profession, from_profession, position, dimension, workstation, cause | VillagerCareerChangeEvent | ✅ before\|after | WIRED server.rs apply_villager_profession from entities VillagerProfession request (java POI scan claim/loss + bedrock poi_claim) and POI-eviction job-site loss; cancelled=keep profession (loss still clears dead workstation link), profession rewrite honoured (validated vanilla id; rewritten claim links no workstation, villager seeks that profession's site); same-profession re-claim and spawn/restore initial profession do not fire |
| `entity.raid` | before+after | yes | `wave` | position, dimension, wave, state | RaidTriggerEvent/RaidSpawnWaveEvent | ✅ before\|after | WIRED server.rs tick_raids raid-start branch before the raid is created; cancelled=no raid and omen kept (may retrigger on a later check); wave rewrite NOT honoured; wave spawns inside entities::tick_raid do NOT fire |
| `entity.lightning` | before+after | yes | `position` | position, dimension, cause | LightningStrikeEvent | ✅ before\|after | WIRED plugins.rs world.strike_lightning host call (position rewrite + cancelled honoured before queueing, after=queued, origin-marked so server.rs does not re-gate) + server.rs spawn_mob natural before/after for every in-game bolt route (channeling trident, skeleton-horse trap, /summon lightning_bolt; cause=spawn, cancel=no bolt/transforms, position rewrite honoured, after on commit); NO natural thunderstorm bolt generation exists yet, so weather strikes cannot fire until that vanilla system lands |
| `entity.air_change` | before+after | yes | `amount` | entity, amount, from | EntityAirChangeEvent | ✅ before\|after | WIRED server.rs player survival air gate + entities.rs mob drowning/refill/swim-flop deferred via `EntityEvent::AirChange`; gated `has_listeners` (no listeners = exact vanilla apply); `amount` = remaining air -20..300 rewrite, cancelled = no air change and no drowning/suffocation hit, hit only when final amount reaches -20 on a draining tick then air resets to 0; respawn/death air resets do NOT fire |
| `entity.break_door` | before+after | yes | `replacement` | entity, block, replacement, position, dimension | EntityBreakDoorEvent | ✅ before\|after | WIRED server.rs EntityEvent::BreakDoor arm (entities.rs door-break goal: zombie variants except drowned hard-only 240t, raid vindicator normal+ 120t, mobGriefing-gated, wooden doors only, java-engine goal); cancelled=door holds and the mob pounds the full time again, replacement rewrite=block both halves become (bare registered name, default air); each half still passes entity.change_block |
| `entity.change_block` | before+after | yes | `block` | entity, block, position, dimension, cause | EntityChangeBlockEvent | ✅ before\|after | WIRED server.rs EntityEvent::SetBlock arm before the write is applied; cancelled=write skipped (container spill/pop-off also skipped), block rewrite honoured (bare registered block name; state props dropped on rewrite); causing entity/cause unknown from that event, payload nulls |
| `entity.dye` | before+after | yes | `color` | entity, player, color, item | EntityDyeEvent | ✅ before\|after | WIRED server.rs interact_mob clone-predict gate: before fires on the predicted color transition, cancelled=whole interact discarded (dye not consumed), color rewrite honoured (0..15, wool mirror synced); after with final color |
| `entity.enter_block` | before+after | yes | `block` | entity, block, position, dimension | EntityEnterBlockEvent | ✅ before\|after | WIRED server.rs EntityEvent::EnterBlock arm (entities.rs tick-end entry detection into powder_snow/cobweb/web/sweet_berry_bush/portal/end_portal/end_gateway, gated before the next tick's effect); cancelled=no enter effect while in that cell (freeze, skeleton->stray conversion, berry damage, cobweb/berry/powder slowing), block rewrite=effect kind that runs instead (another enter-effect block); neighbouring cell re-fires, players and mob portal travel (entity.portal lane, must honour the suppression stamp) do NOT fire/travel here |
| `entity.enter_love_mode` | before+after | yes | — | entity, player, item | EntityEnterLoveModeEvent | ✅ before\|after | WIRED server.rs interact_mob clone-predict gate: before fires on the predicted in_love transition, cancelled=whole interact discarded (food not consumed); after once in love |
| `entity.exhaustion` | before+after | yes | `amount` | entity, player, amount, cause | EntityExhaustionEvent | ✅ before\|after | WIRED player.rs exhaustion funnel (jump/sprint_jump/block_broken/hunger effect/sprint+swim distance/regen; attack+damage_taken charges funnel too but their server call sites are not wired yet) queued when listened to, gated+applied in server.rs `gate_exhaustion_queue`; cancelled = no charge, `amount` rewrite clamped 0..40; no listeners = exact vanilla apply |
| `entity.gliding_toggle` | before+after | yes | `gliding` | entity, gliding | EntityToggleGlideEvent | ✅ before\|after | WIRED server.rs auth glide flags + elytra-jump start + tick_glide stop gate (players only): before cancelled/rewrite-back=pose kept and resynced, gliding rewrite honoured; after on the committed edge (snapshot diff guarded second source); mob glide edges NOT fired, death/gamemode pose clears are snapshot-after only |
| `entity.swim_toggle` | before+after | yes | `swimming` | entity, swimming | EntityToggleSwimEvent | ✅ before\|after | WIRED server.rs auth swim flags gate (players only): before cancelled/rewrite-back=pose kept and resynced, swimming rewrite honoured; after on the committed edge (snapshot diff guarded second source); movement-recomputed swim pose and mob swim edges are snapshot-after only, no before |
| `entity.horse_jump` | before+after | yes | `power` | entity, player, power | HorseJumpEvent | ✅ before\|after | WIRED server.rs do_horse_jump (auth-input jump hold charge 0.1/tick release + RiderJump packet, deduped; saddled horse-family, grounded); cancelled=no jump, power rewrite clamped 0..1 honoured; camel dash/pig/strider have no charged jump |
| `entity.item_merge` | before+after | yes | `count` | entity, target, item, count, source_count, target_count, dimension, position | ItemMergeEvent | ✅ before\|after | WIRED entities.rs tick_item_entities_gated proposal (gate bool from has_listeners either phase, computed in server.rs tick_entities; no listeners=ungated vanilla tick) -> server.rs apply_item_merge_gated before that tick's pickup arms; entity=source stack, target=survivor, count=items moved; identity=name+meta+bundle+NBT+block-runtime (renamed/enchanted never merge into plain), partial fill to stack limit, within 0.75 blocks, target age>=10 and larger-or-equal stack; cancelled=stay separate (may re-propose next tick), count rewrite clamped 0..=vanilla moved (0=no merge, no after), apply revalidates identity/distance/counts, after=final moved/source/target counts |
| `entity.item_spawn` | before+after | yes | `item`, `count` | entity, item, count, position, dimension | ItemSpawnEvent | ✅ before\|after | WIRED natural before+after at server.rs spawn_item_entity funnel (block-break drops, mob death drops chaining AFTER entity.death drops rewrite, SpawnItem/MobDropItem chaining after entity.drop_item, container/world remainders) + player drop_item; cancelled=item not spawned (player drop already out of inventory, voided), item/count rewrite honoured (renamed item spawns plain, NBT kept only when name unchanged), after with spawned entity id; either chained gate cancelling stops the spawn, item_spawn rewrite is last word; plugins.rs world.drop_item host call before/after=queued with applier on the inner spawn so it never double-fires; extra-world inventory-direct drops do NOT fire |
| `entity.item_despawn` | before+after | yes | `age` | entity, item, count, age, despawn_ticks, dimension, position | ItemDespawnEvent | ✅ before\|after | WIRED entities.rs tick_item_entities_gated proposal at age>=item-despawn-seconds*20 (default 6000 ticks/5 min, 0=never, nether star exempt; gate bool from has_listeners either phase, no listeners=ungated vanilla tick) -> server.rs apply_item_despawn_gated; cancelled=keep with age reset to 0 (no after), age rewrite clamped 0..=despawn_ticks (below limit=keep at that age, no after; at/above=despawn), applied=removed+RemoveActor then after |
| `entity.jump` | before+after | yes | `velocity` | entity, velocity | EntityJumpEvent | ✅ before\|after | WIRED mob funnel entities::request_jump (blocked-step, slime/magma/rabbit hop, breeze/spider/fox leap, passive + Bedrock-engine jump) gated in server.rs apply_entity_event between ticks + player START_JUMPING gate in handle_auth_input; cancelled=no jump (player snap-back), velocity rewrite honoured; knockback/launches/fish flop/swim rise do not fire |
| `entity.knockback` | before+after | yes | `velocity` | entity, velocity, cause, damager | EntityKnockbackByEntityEvent | ✅ before\|after | WIRED server.rs knockback_player (player victims; also fires natural player.velocity at the same site); cancelled=no motion packet and no velocity change, velocity rewrite honoured; mob knockback inside entities tick does NOT fire |
| `entity.pickup_arrow` | before+after | yes | `item`, `pickup_status` | entity, player, arrow, item, count, pickup_status, given, position, dimension | PlayerPickupArrowEvent | ✅ before\|after | WIRED entities stuck-arrow tick (in_ground, shake expired, support-block fall, 1200t despawn) -> server.rs try_pickup_arrow; status: survival/adventure+dispenser allowed (item given, full inventory leaves arrow), creative/Infinity creative_only (creative touch removes, no item), mob-shot disallowed, loot mob empty-hand may equip allowed; cancelled=leave arrow, item/pickup_status rewrite honoured+persisted; after with given flag |
| `entity.place` | before+after | yes | — | entity, player, block, position, face | EntityPlaceEvent | ✅ before\|after | WIRED server.rs entity-placing item branch before spawn_mob (armor stand/boat/minecart/painting/frame/end crystal); cancelled=no spawn, item kept |
| `entity.resurrect` | before+after | yes | — | entity, hand, item | EntityResurrectEvent | ✅ before\|after | WIRED server.rs totem rescue in the damage path, after has_totem and before the totem is consumed; cancelled=die anyway and totem kept |
| `entity.slime_split` | before+after | yes | `count` | entity, count, size, child_size, position, dimension, children | SlimeSplitEvent | ✅ before\|after | WIRED entities.rs kill_mob SlimeSplit intent (size>1 slime/magma, 2..=4 children of half size, name/persistence inherited; /kill, void, despawn and peaceful purge never split) gated in server.rs apply_entity_event before any child spawns; cancelled=no children, count rewrite clamped 0..=64 honoured (0=no children, after still fires with spawned count/child ids); each child still passes entity.spawn |
| `entity.spell_cast` | before+after | yes | `spell` | entity, spell, target, position, dimension | EntitySpellCastEvent | ✅ before\|after | WIRED entities.rs cast-start funnel -> server.rs SpellCast gate (evoker vexes/fangs/wololo, illusioner mirror_blindness, witch throw_<potion>/drink_<potion>); cancelled=cast undone (pending/cooldown/drink timer/held restored, outputs dropped, no after); spell rewrite validated per caster (evoker vexes<->fangs, illusioner mirror/blindness, witch potion within throw/drink; invalid keeps original); after=outputs applied |
| `entity.villager_replenish_trade` | before+after | yes | `result` | entity, result, result_count, cost, cost_item, offer_index, profession, position, dimension | VillagerReplenishTradeEvent | ✅ before\|after | WIRED server.rs apply_villager_restock from entities VillagerRestock request (java Work activity + bedrock work stamp), fired per used offer; cancelled=that offer stays used, result rewrite honoured for a registered item id; vanilla gates in entities restock_due (twice/day, used offer, linked bed+workstation, wandering trader exempt); second-restock spacing and workstation proximity not enforced |
| `entity.creeper_power` | before+after | yes | `cause` | entity, cause, lightning | CreeperPowerEvent | ✅ before\|after | WIRED server.rs apply_lightning_transforms on every spawned lightning_bolt (plugin strike/summon/channeling/trap; natural thunderstorm bolt generation NOT present yet): uncharged creeper within 4 blocks charges (POWERED metadata, explosion power 6); before cancelled=stay uncharged, cause rewrite honoured+reported in after, after only once charged; already-charged/dead fire neither |
| `entity.pig_lightning` | before+after | yes | — | entity, cause, lightning, transformed | PigZapEvent | ✅ before\|after | WIRED server.rs apply_lightning_transforms on every spawned lightning_bolt (plugin strike/summon/channeling/trap; natural thunderstorm bolt generation NOT present yet): pig within 4 blocks -> zombified piglin (baby/persistent/name carried, transformed={id,kind} in after); before cancelled=stay pig, after only once converted |
| `entity.sheep_regrow_wool` | before+after | yes | — | entity, color, position, dimension | SheepRegrowWoolEvent | ✅ before\|after | WIRED entities.rs sheep EatBlockGoal completion (40t eat, vanilla start roll, grass block below or short/tall grass/fern at feet, block change only under mobGriefing) SheepRegrowWool intent gated in server.rs apply_entity_event before sheared clears; cancelled=stay sheared (eaten block/baby age-up stand, no after); unshorn sheep eating fires nothing |
| `entity.uncollar` | before+after | yes | `owner` | entity, owner, previous_owner, player, color, position, dimension | EntityUncollarEvent | ✅ before\|after | WIRED entities.rs interact_mob owner+shears on unarmored tamed wolf (armored wolf keeps vanilla armor removal; non-owner shears do nothing) Uncollar intent gated in server.rs apply_entity_event before any mutation; cancelled=keep collar/owner and shears undamaged; owner rewrite to another online player transfers instead of untaming (unknown id ignored); untame clears owner/tamed/sitting, wild max health 8 |
| `entity.level_change` | before+after | yes | `to_dimension`, `to_position` | entity, from_dimension, to_dimension, to_position | EntityLevelChangeEvent (PocketMine) | ✅ before\|after | WIRED server.rs tick_entity_portals + transfer_entity_level: mobs/items/projectiles/xp orbs travel nether/end portals instantly in place (same runtime id/state, 300t portal cooldown, 10t vehicles; dragon/wither-nether/attached/ridden excluded), plugin entity.teleport with dimension field likewise; cancelled=stay+cooldown, to_dimension/to_position rewrites honoured; end-gateway same-dimension travel and extra-world (multiworld) entity transfer NOT fired |
| `entity.motion` | before+after | yes | `velocity` | entity, velocity | EntityMotionEvent (PocketMine) | ✅ before\|after | WIRED natural before+after on impulse motion only: mob knockback/explosion/wind-burst via entities.rs MobMotion (previous+cause) gated in server.rs (cancelled=impulse delta subtracted back, resync packet, no after; velocity rewrite honoured delta-wise); player knockback/blast in knockback_player chaining after entity.knockback + player.velocity (any cancel=no motion); plugins.rs entity.set_velocity host call (non-player mobs; known-player ids queue ungated); AI per-tick motion deliberately NOT fired (spam), vehicle/levitation/fluid motion NOT fired |

#### inventory (20)

| Event | Phase | Cancellable | Mutable | Payload | Paper/PocketMine | Wired | Wiring |
|---|---|---|---|---|---|---|---|
| `inventory.click` | before+after | yes | `result_item` | player, slot, item, cursor, result_item, action, container_type, raw | InventoryClickEvent / InventoryTransactionEvent | ✅ before\|after | WIRED server.rs legacy transaction + item-stack-request funnels: before cancelled=resync/failure response, nothing applied; after only when a click actually changes/applies (legacy Normal valid, or stack request changing inventory); UseItem/UseOnEntity/Release transactions and station-handled stack requests are not clicks and fire no after; slot/item/cursor not yet decoded into payload, result_item rewrite NOT honoured |
| `inventory.drag` | before+after | yes | `counts` | player, slots, counts, item, container_type, source, source_count, total, request_id, cursor_count | InventoryDragEvent | ✅ before\|after | WIRED server.rs apply_stack_requests drag gate (one ItemStackRequest splitting the cursor stack over >=2 slots, player + open-container destinations; `counts` rewrite = one integer per destination in `slots` order, conservation-clamped to the cursor stack, malformed rewrite ignored; cancelled=no slot moves, response re-asserts touched slots + inventory/container resync; drag never swaps onto a different item, unplaceable share stays on cursor; after with final per-slot counts + `cursor_count` remainder); single-place clicks, legacy InventoryTransaction distributes and creative created-output multi-moves do NOT fire |
| `inventory.open` | before+after | yes | — | player, container_type, position, title | InventoryOpenEvent / InventoryOpenEvent | ✅ before\|after | WIRED server.rs do_open_container before (cancelled=no open) + after at successful open, and open_main_inventory after; main-inventory before, trade window and cart/boat container opens do NOT fire |
| `inventory.close` | after | no | — | player, container_type, position | InventoryCloseEvent / InventoryCloseEvent | ✅ after | WIRED(after only) server.rs handle_container_close/close_current_window after close |
| `inventory.craft` | before+after | yes | `result`, `count` | player, result, count, recipe, grid | CraftItemEvent / CraftItemEvent | ✅ before\|after | WIRED server.rs take_result_output crafting arm (src 14), once per take before the repeat loop; cancelled=no craft, count rewrite clamped 0..64, result rewrite NOT honoured yet; after with delivered count |
| `inventory.prepare_craft` | after | no | `result` | player, result, grid | PrepareItemCraftEvent | ✅ after | WIRED(after only) server.rs set_craft_grid_cell grid-change site; result advisory (rewrite NOT honoured, after-only) |
| `inventory.smelt` | before+after | yes | `result`, `xp` | position, input, result, xp, dimension | FurnaceSmeltEvent | ✅ before\|after | WIRED server.rs tick_containers via containers.rs tick_furnace_gated peek/commit (furnace/blast furnace/smoker completion); gated has_listeners before payload; cancelled = stall at progress total-1 and re-gate next tick, input/output/xp untouched, already-burning fuel keeps burning; result/xp rewrites honoured (different-name result against an occupied result slot stalls instead of destroying it); after with final result/xp |
| `inventory.brew` | before+after | yes | `results` | position, ingredient, results, dimension | BrewEvent | ✅ before\|after | WIRED server.rs tick_containers via containers.rs tick_brewing_remainder_gated peek/commit; gated has_listeners before payload; cancelled = stall at 1 tick left and re-gate next tick, ingredient/bottles untouched, fuel charge spent at brew start not refunded; results rewrite aligned to bottle slots 0..3 as name#meta (missing/empty keeps vanilla transform); after with final results |
| `inventory.anvil` | before+after | yes | `result`, `cost`, `rename` | player, result, cost, rename, position | PrepareAnvilEvent | ✅ before\|after | WIRED server.rs take_result_output station arm + handle_station_request anvil arm before consume/deduct; cancelled=no output, cost rewrite clamped >=0, result/rename rewrites NOT honoured yet |
| `inventory.grindstone` | before+after | yes | `result`, `xp` | player, result, xp, position | GrindstoneEvent | ✅ before\|after | WIRED server.rs take_result_output station arm + handle_station_request grindstone arm before consume; cancelled=no take, xp rewrite=orbs spawned, result rewrite NOT honoured yet |
| `inventory.smithing` | before+after | yes | `result` | player, result, position | SmithItemEvent | ✅ before\|after | WIRED server.rs take_result_output smithing arm (src 5), once per take before consuming inputs; cancelled=no take, result rewrite NOT honoured yet |
| `inventory.move_item` | before+after | yes | `count`, `item` | from_position, to_position, item, count, cause | InventoryMoveItemEvent / InventoryMoveItemEvent | ✅ before\|after | WIRED containers.rs hopper push/pull + composter insert/extract via tick_hopper_composter_gated and server.rs dropper container push, all through tick_containers/dispense gate; has_listeners gate before payload (hopper-rate); cancelled = no transfer (dropper stack returns to the dropper, no eject); count/item rewrites honoured (count clamped to source stack, partial fit commits the fitted part, dropper count clamped to the dispensed stack; composter transfers cancel-only); after with actually-moved count; dispenser/dropper eject into air does NOT fire |
| `inventory.item_break` | after | no | — | player, item, slot | PlayerItemBreakEvent | ✅ after | WIRED(after only) server.rs damage_held when the held slot empties; armor breakage bypasses damage_held and is NOT fired yet |
| `inventory.item_damage` | before+after | yes | `damage` | player, item, slot, damage | PlayerItemDamageEvent | ✅ before\|after | WIRED server.rs damage_held before applying (creative/no-durability held items skip); cancelled=amount 0, damage rewrite clamped >=0 (0=unbreakable) |
| `inventory.armor_change` | before+after | yes | `new_item` | player, slot, old_item, new_item | PlayerArmorChangeEvent | ✅ before\|after | WIRED server.rs before at right-click equip + plugin inventory.set_item armor sites only (cancelled=no equip/set + resync; new_item rewrite NOT honoured yet; inventory click/drag/death armor changes have no before phase yet) + after from sync_inventory armor diff (death clears silent) and plugins.rs snapshot armor diff (any cause, slot=36+armor_slot); duplicate-after guard delivers one per slot change |
| `inventory.creative` | before+after | yes | `result_item` | player, slot, item, result_item, action | InventoryCreativeEvent | ✅ before\|after | WIRED server.rs creative_gate at both vanilla creative branches: ItemStackRequest CreativeCreate/created_output take/swap/delete/drop/destroy and legacy source-3 creative markers, gamemode 1 only; cancelled=whole request/transaction skipped + failure response + resync; result_item rewrite (string or {item,count}) honoured landing in player inventory/cursor/created staging/world drop and legacy slot claims, NOT honoured for delete/destroy or a take landing in an open container; slot=-1 when no landing slot; after after ledger processing (legacy: only on valid), with final result_item |
| `inventory.hopper_pickup` | before+after | yes | `count` | position, dimension, item, count, entity_id, source | InventoryPickupItemEvent | ✅ before\|after | WIRED lane 26: vanilla block-hopper suction (no container/composter above, room after push; locked/cooling hoppers never suck; pickup delay ignored) + hopper-minecart suck (`source=hopper_minecart`, block hopper `source=hopper`); peek fits first, gated `has_listeners`; cancelled or `count=0` = item entity left, no cooldown spent; `count` rewrite clamped `0..=min(stack, fits)`; whole take stops the walk, partial walks on; after carries final inserted count |
| `inventory.prepare_smithing` | before+after | yes | `result` | player, result, xp, inputs, position, dimension | PrepareSmithingEvent | ✅ before\|after | WIRED server.rs prepare_station_gate on smithing_output recompute (preview sync/read + take, gated has_listeners); change-edge only (vanilla result fingerprint per viewer/station, base stack identity counts; repeated syncs return stored final, initial empty station silent); before cancelled or result=null/"" = no output (preview empty, take consumes nothing), result rewrite to a known item renames output (count/meta/NBT/side kept, unknown ignored); after with final result/cancelled; null vanilla result cannot be mutated into an item |
| `inventory.prepare_grindstone` | before+after | yes | `result`, `xp` | player, result, xp, inputs, position, dimension | PrepareGrindstoneEvent | ✅ before\|after | WIRED server.rs prepare_station_gate on station_output grindstone recompute (preview sync/read + preview-take + Grindstone-action take, gated has_listeners); change-edge only (vanilla result+side+xp fingerprint per viewer/station, fresh output stack_id ignored; repeated syncs return stored final, initial empty station silent, result disappearing fires after); before cancelled or result=null/"" = no output (preview empty, take consumes nothing, no XP), result rewrite to a known item renames output (side kept, unknown ignored), xp rewrite clamped 0..=100000 = XP granted on take; after with final result/xp/cancelled; null vanilla result cannot be mutated into an item |
| `inventory.trade_select` | before+after | yes | `trade_index` | player, villager, trade_index | TradeSelectEvent | ✅ before\|after | WIRED server.rs execute_trade_for entry before the offer peek; cancelled=no trade, trade_index rewrite honoured (clamped >=0; an index past the offers then fails the offer lookup) |

#### world (18)

| Event | Phase | Cancellable | Mutable | Payload | Paper/PocketMine | Wired | Wiring |
|---|---|---|---|---|---|---|---|
| `world.load` | after | no | — | world, dimension, seed | WorldLoadEvent / WorldLoadEvent | ✅ after | WIRED(after only) plugins.rs load_all completion, once per preallocated dimension 0/1/2 (seed/world from snapshot when fed, else null/default); server.rs run() world-ready/restore point NOT fired yet, so this is plugin-load-time, not first-chunk load |
| `world.unload` | before+after | yes | — | world, dimension | WorldUnloadEvent / WorldUnloadEvent | ✅ before\|after | WIRED multiworld worlds.unload host call (before cancellable=keep loaded; force unload with players queues to server.rs which moves them to the main world, unloads, then fires after) + server.rs force-unload apply; shutdown unload NOT fired |
| `world.save` | before+after | yes | — | world, dimension, cause | WorldSaveEvent / WorldSaveEvent | ✅ before\|after | WIRED plugins.rs server.save host call (cancelled=do not queue, after=queued) + server.rs write_snapshot natural gate for autosave/shutdown/save-all (cause=reason; cancelled skips that save, shutdown proceeds without hanging; after on commit, autosave after=queued to writer); plugin-shutdown/chunk-unload internal saves NOT gated |
| `world.chunk_load` | after | no | — | chunk, dimension, new_chunk | ChunkLoadEvent / ChunkLoadEvent | ✅ after | WIRED(after only) server.rs materialise_chunk/chunk first generated; after only, gate has_listeners |
| `world.chunk_unload` | before+after | yes | — | chunk, dimension | ChunkUnloadEvent / ChunkUnloadEvent | ✅ before\|after | WIRED server.rs tick_chunk_unload sweep (far 600t grace or cache pressure over max-cached-chunks; player-area/forceload/spawn protected; cancelled=keep loaded until next sweep re-asks; dirty edits snapshot-saved before unload, save failure aborts) + inline generation-thread eviction after-only on tick drain (cause=cache_pressure, before NOT fired on that emergency path); main world only, extra-world eviction silent; entities/containers in chunk NOT unloaded (world.entities_unload) |
| `world.weather_change` | before+after | yes | `weather` | weather, previous_weather, dimension | WeatherChangeEvent / WeatherChangeEvent | ✅ before\|after | WIRED plugins.rs world.set_weather host call (after=queued; server.rs applies the vanilla setWeatherParameters tuple directly with default sampled duration, no double-fire) + server.rs natural gate (tick_weather_cycle cause=natural, /weather cause=command, sleep thunder-clear cause=sleep): before cancel keeps weather, weather rewrite honoured, then thunder_change gate on a thunder edge; after on commit with previous_weather/cause; rewrite back to current weather = no change, no after; weather-enabled=false forced clear NOT gated |
| `world.thunder_change` | before+after | yes | `thundering` | thundering, dimension | ThunderChangeEvent | ✅ before\|after | WIRED plugins.rs world.set_weather host call on a thunder edge vs snapshot weather (after=queued) + server.rs natural gate chained after weather_change on a thunder edge (cycle/command/sleep): thundering rewrite upgrades to thunder / downgrades to rain, cancelled keeps state, after on any committed thunder edge |
| `world.time_skip` | before+after | yes | `skip_amount`, `reason` | skip_amount, reason, time_of_day | TimeSkipEvent | ✅ before\|after | WIRED plugins.rs world.set_time host call (skip_amount rewrite retargets when snapshot previous time known, cancelled=do not queue, after=queued) + server.rs try_skip_night sleep gate (cause/reason=sleep; cancelled=night not skipped, re-gate throttled 100 ticks; skip_amount rewrite retargets the wake time, reason rewrite reported; chained world.time_change gate second; afters on commit) |
| `world.portal_create` | before+after | yes | — | position, dimension, portal_type, player | PortalCreateEvent | ✅ before\|after | WIRED server.rs try_ignite_portal_at after the frame is found, before filling portal blocks: cancelled=no portal; after after fill |
| `world.structure_grow` | before+after | yes | — | position, dimension, species, player | StructureGrowEvent | ✅ before\|after | WIRED server.rs grow_tree_at entry (bonemeal + sapling callers, player null on sapling path); cancelled=return without growing |
| `world.explosion` | before+after | yes | `blocks`, `radius` | position, dimension, blocks, radius, cause | ExplosionPrimeEvent/EntityExplodeEvent | ✅ before\|after | WIRED plugins.rs world.create_explosion host call before (cancel=no queue, radius rewrite; origin-marked kind=None so server.rs does not re-gate) + server.rs explode_kind natural before for in-game sources (TNT/creeper/etc EntityEvent::Explode, TNT cart, bed/respawn anchor; cause=entity.explode|block.explode; cancelled=no detonation, radius rewrite honoured and feeds the entity/block gate) + after once for every cause on commit; blocks rewrite NOT honoured (block set computed inside entities::explode, payload blocks=null); negative-power wind-burst sentinel NOT gated |
| `world.init` | after | no | — | world, dimension, seed | WorldInitEvent | ✅ after | WIRED(after only, catalog) server.rs run() after plugins load_all, per dimension 0/1/2 (earliest point listeners exist; world construction itself predates plugin load); observe only, cannot cancel |
| `world.spawn_change` | before+after | yes | `spawn_position` | dimension, spawn_position | SpawnChangeEvent | ✅ before\|after | WIRED `/setworldspawn` command and `world.set_spawn` host call; cancelled=keep spawn; validated coordinate rewrite honoured; plugin after=queued; command after=applied |
| `world.chunk_populate` | after | no | — | chunk, dimension | ChunkPopulateEvent (PocketMine) | ✅ after | WIRED(after only, catalog) server.rs materialise_chunk first-materialise branch after structure/block-entity/feature/sculk seeding; observe only, cannot cancel |
| `world.entities_load` | after | no | — | chunk, dimension, entities | EntitiesLoadEvent | ✅ after | WIRED(after only, catalog) server.rs run() after restore_entities succeeds (startup, chunk/dimension null, entities=count) + tick_entity_chunk_unload per-chunk reload (chunk/dimension set, entities=[{id,kind,position}]); observe only, cannot cancel |
| `world.entities_unload` | after | no | — | chunk, dimension, entities | EntitiesUnloadEvent | ✅ after | WIRED(after only, catalog) server.rs tick_entity_chunk_unload: mob chunk outside every spawned main-world player's streamed disc (and not forceloaded) for the 200-tick grace has all non-dead mobs recorded to per-chunk storage, removed live (POI released, RemoveActor to seers), then this fires; reload on re-entry fires world.entities_load; snapshot saves keep stored persist-worthy records; ender dragon/corpses/ridden exempt; item/projectile/xp entities NOT unloaded yet; observe only, cannot cancel |
| `world.loot_generate` | before+after | yes | `loot` | position, dimension, loot_table, loot, player | LootGenerateEvent | ✅ before\|after | WIRED server.rs do_open_container fill_loot sites (chest + paired half); cancelled=container stays empty and is marked filled, loot rewrite NOT honoured (roll inside containers::fill_loot); structure/command loot assignment does NOT fire |
| `world.time_change` | before+after | yes | `time` | dimension, time, previous_time | TimeChangeEvent (PocketMine-ish) | ✅ before\|after | WIRED plugins.rs world.set_time host call (after=queued, gated after world.time_skip) + server.rs natural gate for /time set|add command (cause=command) and sleep skip (cause=sleep, chained after world.time_skip): cancel keeps clock/night, time rewrite honoured, after on commit; per-tick daylight advance deliberately NOT fired (would spam 20/s), only discrete sets/skips |

#### server (12)

| Event | Phase | Cancellable | Mutable | Payload | Paper/PocketMine | Wired | Wiring |
|---|---|---|---|---|---|---|---|
| `server.load` | after | no | — | version, motd | ServerLoadEvent | ✅ after | WIRED(after only) plugins.rs load_all completion after all plugins enabled, once (version/motd from snapshot when fed, else null; api_version always present); server.rs run() post-restore/pre-join point NOT fired yet |
| `server.shutdown` | before+after | no | `reason` | reason | ServerShutdownEvent (PocketMine) | ✅ before\|after | WIRED natural server.rs stopping entry before+after (lane54: console stop/SIGINT/SIGTERM/stop command all flip stopping and land there once; not cancellable, reason rewrite honoured in log + disconnect message, after fires after snapshot+disconnects with queued=false and handler-queued actions NOT applied, bounded plugin deadlines so shutdown cannot hang) + plugins.rs server.shutdown host call (before + queued after, reason honoured in applier log/broadcast); shutdown_event_fired dedup delivers one before+after total across both paths |
| `server.tick` | after | no | — | tick, tps, mspt | ServerTickEvent (Endstone/PocketMine-ish) | ✅ after | WIRED(after only) server.rs tick_world end; gate has_listeners (every tick) |
| `server.command` | before+after | yes | `command` | sender, command, source | ServerCommandEvent / ServerCommandEvent | ✅ before\|after | WIRED plugins.rs command.dispatch host call; command rewrite + cancelled honoured before queueing, after=queued; real console_command entry NOT fired yet |
| `server.ping` | before+after | yes | `motd`, `max_players`, `online_players` | address, motd, online_players, max_players, version | ServerListPingEvent / QueryRegenerateEvent | ✅ | WIRED server.rs socket_task unconnected-ping funnel to game thread (only when listeners exist; admission-bounded 20/s + 32 in flight, excess/timeout answer vanilla pong, never queue); before cancelled=no pong, motd (sanitised, 512 cap) + online/max (clamped 0..=100000) rewrite rides raknet.rs pong; after fires with final values only when a pong is sent; LAN-visibility off still suppresses before dispatch |
| `server.broadcast` | before+after | yes | `message`, `recipients` | message, recipients, source | BroadcastMessageEvent | ✅ before\|after | WIRED plugins.rs broadcast host call; message rewrite + cancelled honoured before queueing, recipients rewrite NOT honoured (server.rs broadcast is global), after=queued; internal server.rs broadcast() NOT fired yet |
| `server.tab_complete` | before+after | yes | `completions` | sender, player, buffer, completions, position, source | TabCompleteEvent/AsyncTabCompleteEvent | ✅ before\|after | WIRED server.rs send_available_commands (join step 0 + resend): Bedrock has no tab-complete request packet, client completes locally from AvailableCommands, so before fires per player at that delivery with root command names as completions (buffer empty, position 0); cancelled=empty command table sent (completions clear), completions rewrite filters/reorders commands advertised to that player (unknown names dropped, aliases ride with command); argument enum/soft-enum values NOT rewritable through this list; after=packet queued with completions actually sent |
| `server.map_initialize` | after | no | — | map_id, dimension | MapInitializeEvent | ✅ after | WIRED(after only, catalog) server.rs empty_map use arm (empty map becomes filled map); no map-id state exists, payload map_id=null; observe only, cannot cancel |
| `server.remote_command` | before+after | yes | `command` | sender, command, source | RemoteServerCommandEvent | ✅ before\|after | WIRED server.rs remote_command (authenticated Source RCON, src/rcon.rs; off by default, `enable-rcon` + strong `rcon.password`, loopback bind default) before+after; cancelled=do not run, command rewrite honoured (validated single-line/bounded), after carries success+output; dispatch = console/access/plugin commands, vanilla in-game commands have no console executor yet and return a clear error |
| `server.whitelist_toggle` | before+after | yes | `enabled` | enabled | WhitelistToggleEvent | ✅ before\|after | WIRED server.rs console whitelist on/off + Effect::Whitelist on/off via gate_whitelist_toggle; cancelled=state kept, enabled rewrite honoured; config reload does NOT fire |
| `server.data_packet_receive` | before+after | yes | — | player, packet_id, packet_base64, bytes | DataPacketReceiveEvent (PocketMine) | ✅ before\|after | WIRED server.rs handle_game_packet_inner after multi-version translation, Play phase only, only to explicit packet.receive + [packets] receive allowlist plugins; cancelled=drop packet; bytes NOT rewritable; gate has_packet_listeners (very hot) |
| `server.data_packet_send` | before+after | yes | `packet_base64` | player, packet_id, packet_base64, bytes, plugin, origin | DataPacketSendEvent (PocketMine) | ✅ before\|after | WIRED plugin-originated raw sends (origin=plugin) + server-internal sends (origin=server) via the outbound funnel intercept drain; before=cancel, packet_base64 rewrite honoured same-id/1..=64KiB/non-forbidden only (invalid rewrite drops); explicit packet.receive + allowlist listeners only; pre-Play/join burst, heavy join packets, chunk-stream ids, forbidden ids and >64KiB NOT fired |

#### vehicle (8)

| Event | Phase | Cancellable | Mutable | Payload | Paper/PocketMine | Wired | Wiring |
|---|---|---|---|---|---|---|---|
| `vehicle.create` | before+after | yes | — | entity, player, position, dimension | VehicleCreateEvent | ✅ before\|after | WIRED server.rs entity-placing item branch for boat/minecart kinds, before spawn_mob; cancelled=no spawn, item kept; mob-spawn/command vehicle creation does NOT fire |
| `vehicle.destroy` | before+after | yes | — | entity, attacker | VehicleDestroyEvent | ✅ before\|after | WIRED server.rs player_attack_mob vehicle branch before riders dismount and remove_mob; cancelled=vehicle kept (hurt already accumulated on survival hits); explosion/fire vehicle destruction does NOT fire |
| `vehicle.enter` | before+after | yes | — | entity, vehicle, player | VehicleEnterEvent | ✅ before\|after | WIRED server.rs mount_vehicle after vehicle/seat checks, before linking the rider; cancelled=no mount |
| `vehicle.exit` | before+after | yes | — | entity, vehicle, player | VehicleExitEvent | ✅ before\|after | WIRED server.rs dismount_vehicle; before fires only for voluntary dismount (hop=true), forced dismounts (death/teleport/eject) fire after only so cancel cannot trap the rider; cancelled=stay mounted |
| `vehicle.move` | before+after | yes | `to_position` | entity, from_position, to_position | VehicleMoveEvent | ✅ before\|after | WIRED server.rs tick_one_vehicle tail when the vehicle actually moved; gated has_listeners (hot path); cancelled=keep old position and zero velocity, to_position rewrite honoured |
| `vehicle.collide_entity` | before+after | yes | `velocity`, `pickup` | entity, vehicle, hit_entity, pickup, velocity, position, dimension | VehicleEntityCollisionEvent | ✅ before\|after | WIRED server.rs tick_one_vehicle entity collision (boat+minecart vs living mobs/players/other vehicles, AABB+0.2 inflate, player shove gate kept): push exchange (vehicle loses AbstractMinecart.push, hit entity gains a quarter) or empty-minecart mob pickup mount (rider link + seat sync + frozen passenger tick; iron golem/warden/wither/dragon/players/boats never auto-pick-up); gated has_listeners; cancelled=no push and no pickup, pickup rewrite honoured within vanilla eligibility, velocity rewrite=velocity imparted to hit entity; after with final pickup/velocity; passenger state session-only |
| `vehicle.collide_block` | before+after | yes | `velocity` | entity, vehicle, block, position, hit, velocity, cancelled, dimension | VehicleBlockCollisionEvent | ✅ before\|after | WIRED server.rs tick_one_vehicle move_with_collision hit_x/hit_z/hit_down/hit_up on the IMPACT EDGE only (hit axis with incoming velocity; resting contact does not refire, lane 50): real hit block named (first solid past the hit AABB face, null if none found), default response stops hit axes (slide); gated has_listeners; cancelled=retain pre-hit velocity (position stays collision-snapped, no clipping), velocity rewrite honoured (bounce); after fires once per impact with final velocity+cancelled flag (integrator reconciliation: lane 48 after-always kept over lane 50 no-after-on-cancel, so observers see cancelled impacts too); unprimed TNT-cart collision detonation preempts the event |
| `vehicle.damage` | before+after | yes | `amount` | entity, vehicle, attacker, amount | VehicleDamageEvent | ✅ before\|after | WIRED server.rs player_attack_mob boat/minecart survival hurt branches before hurt accumulation; cancelled=no hurt and no held-item damage, amount rewrite honoured; creative instant break fires vehicle.destroy instead |

#### hanging (2)

| Event | Phase | Cancellable | Mutable | Payload | Paper/PocketMine | Wired | Wiring |
|---|---|---|---|---|---|---|---|
| `hanging.place` | before+after | yes | — | entity, player, block, position, face | HangingPlaceEvent | ✅ before\|after | WIRED server.rs entity-placing item branch for painting/item-frame kinds, before spawn_mob; cancelled=no spawn, item kept |
| `hanging.break` | before+after | yes | — | entity, player, cause | HangingBreakByEntityEvent/HangingBreakEvent | ✅ before\|after | WIRED server.rs player_attack_mob attached-object branch before remove_mob; cancelled=painting/frame kept; frame displayed-item pop-off is NOT a break and does not fire; support-loss pop-off does NOT fire |

#### plugin (4)

| Event | Phase | Cancellable | Mutable | Payload | Paper/PocketMine | Wired | Wiring |
|---|---|---|---|---|---|---|---|
| `plugin.load` | after | no | — | plugin | PluginLoadEvent (PocketMine-ish) | ✅ after | WIRED plugins.rs load_one success fire_after |
| `plugin.enable` | after | no | — | plugin | PluginEnableEvent / PluginEnableEvent | ✅ after | WIRED plugins.rs enable() |
| `plugin.disable` | after | no | — | plugin | PluginDisableEvent / PluginDisableEvent | ✅ after | WIRED plugins.rs disable() |
| `plugin.reload` | after | no | — | plugin, rolled_back | (velors) plugin reload | ✅ after | WIRED plugins.rs reload() |

#### form (1)

| Event | Phase | Cancellable | Mutable | Payload | Paper/PocketMine | Wired | Wiring |
|---|---|---|---|---|---|---|---|
| `form.response` | after | no | — | player, form_id, response, closed | (Bedrock) ModalFormResponse | ✅ after | WIRED plugins.rs handle_form_response, owning plugin only |

#### permission (2)

| Event | Phase | Cancellable | Mutable | Payload | Paper/PocketMine | Wired | Wiring |
|---|---|---|---|---|---|---|---|
| `permission.grant` | after | no | — | player, node, source | (velors) permission grant | ✅ after | WIRED plugins.rs permissions.grant host call after save_grants |
| `permission.revoke` | after | no | — | player, node, source | (velors) permission revoke | ✅ after | WIRED plugins.rs permissions.revoke host call after save_grants |

#### service (2)

| Event | Phase | Cancellable | Mutable | Payload | Paper/PocketMine | Wired | Wiring |
|---|---|---|---|---|---|---|---|
| `service.register` | after | no | — | service, plugin, version, priority | ServiceRegisterEvent | ✅ after | WIRED plugins.rs services.register success |
| `service.unregister` | after | no | — | service, plugin | ServiceUnregisterEvent | ✅ after | WIRED plugins.rs cleanup_registrations service drop |
### Deadlines, watchdog, strikes

Every handler is timed against the manifest deadline (default
250 ms, hard server cap 1000 ms — a manifest cannot ask for 5 s).
A whole before-event dispatch is capped at 250 ms across **all**
listeners, so slow plugins cannot stack deadlines into one tick
stall; later listeners are skipped with a log line when the budget
is exhausted.

- Subprocess handlers are cut off at the deadline.
- WASM handlers run on a fuel budget derived from the deadline:
  an infinite loop traps (`exceeded deadline (fuel …)`) instead
  of freezing the tick, and a panic traps the same way. Memory
  growth past `runtime.wasm_memory_mb` (default 64 MiB) fails
  inside the guest; a module whose initial memory already
  exceeds the cap is refused at load.
- Native handlers cannot be killed safely (trusted in-process
  code), so a watchdog thread logs
  `WATCHDOG: tick thread stuck in native plugin X (event …) for N ms`
  while it runs; on return the result/mutation is discarded and
  the overrun counts as a strike. A native handler that never
  returns still freezes the server — that is the trusted-code
  contract, now at least named in the log.
- Handler errors and overruns are strikes; 3 strikes auto-disable
  the plugin (remaining listeners in the same dispatch are
  re-checked and skipped). The event proceeds uncancelled.
- Per-plugin calls/avg/max/overruns: `/plugins info <id>` or the
  `plugin.stats` host call.

Inside a handler you may call the host API; world-mutating calls
are queued and applied right after dispatch, so handlers never
mutate the world mid-event.

## Host API

Same calls in every SDK (typed wrappers where shown in examples;
raw `host_call` / `HostCall` / `hostCall` everywhere). Errors are
strings with stable prefixes: `not_found:`, `not_available:`,
`invalid_argument:`, `permission_denied:`.

Reads answer from live host callbacks when the server registers
them, else from snapshot data the server refreshes before dispatch.
A read with neither source fails `not_available:` — it never
invents an air block, full health, or clear weather. Writes are
validated, then queued as actions for the server to apply after
dispatch.

- `log(level, message)` — tagged `[plugin:<id>]` server log
- `server.info`, `server.capabilities` (platform transports +
  your declared capabilities), `plugin.stats`
- `players.list`, `player.get(player)`,
  `player.health(player)` → `{health, max_health}`,
  `player.food(player)` → `{food, saturation}`,
  `player.xp(player)` → `{level, progress, total}`,
  `player.inventory(player)`
- `world.get_block(x, y, z, dimension?)` → `{block, position, …}`,
  `world.get_time()` → `{time_of_day, tick}`,
  `world.get_weather()` → `{weather}`
- `entity.get(id)`, `entity.list(dimension?, type?)`
- Writes (queued): `broadcast`, `player.send_message`,
  `player.send_title`, `player.kick`, `player.teleport`,
  `player.give`, `player.set_gamemode`, `player.set_health`,
  `player.set_food`, `player.set_xp`, `player.add_xp`,
  `world.set_block`, `world.set_spawn(position {x,y,z})`, `world.set_time(time_of_day 0..24000)`,
  `world.set_weather(clear|rain|thunder)`, `entity.spawn(type, …)`,
  `entity.remove(id)`, `entity.damage(id, amount)`,
  `entity.heal(id, amount)`, `command.dispatch`,
  `player.send_packet(player, packet_base64)` /
  `packet.broadcast(packet_base64, recipients?)`
  (raw packets, explicit opt-in — see Raw packets)
- Vanish (per-player entity visibility, capability
  `player.write`; reads `player.read`):
  `player.hide_entity(player, entity)` /
  `player.show_entity(player, entity)` where `entity` is a
  runtime id, a player name, or a record carrying
  `id`/`name` (`entity_id` alias accepted). Queued; the
  `player.hide_entity` / `player.show_entity` before event
  fires at apply time in `server.rs` and cancelling it
  keeps the entity visible/hidden (no after fires).
  Applied hide sends RemoveActor (plus PlayerList REMOVE
  for a player target, so the tab entry vanishes too) and
  then filters every spawn/movement/metadata/equipment/
  animation packet about that entity out of the viewer's
  outbound stream; mob-visibility sync treats it as not
  visible. Applied show re-sends PlayerList/AddPlayer +
  equipment (player, same world+dimension; list-only
  cross-dimension), resyncs mob visibility, or re-adds an
  item/projectile/orb actor. Already-hidden hide,
  not-hidden show, unknown entity and hiding yourself are
  no-ops with no event. Session-scoped: a rejoin starts
  fully visible, so re-hide on `player.join`. Chat, world
  effects (level events/sounds at a position) and mob AI
  targeting are not hidden. Reads:
  `player.can_see(player, entity)` → `{can_see}`,
  `player.hidden_entities(player)` → `{hidden_entities}`
  (snapshot-fed). SDKs: Python `player.hide_entity(e)` /
  `show_entity` / `can_see` / `hidden_entities`, Go
  `HideEntity`/`ShowEntity`/`CanSee`/`HiddenEntities`,
  PHP `hideEntity`/`showEntity`/`canSee`/`hiddenEntities`,
  Rust `ctx.hide_entity(player, id)` / `show_entity` /
  `can_see` / `hidden_entities`.
- Bedrock UI (queued, validated):
  - `player.send_form(player, type=simple|modal|custom, title,
    content, buttons=[…], elements=[…])` → `{form_id}`; the answer
    arrives as the `form.response` after-event (button index,
    element values array, or `closed: true`). Custom element types:
    `label|input|toggle|slider|dropdown|step_slider`.
  - `scoreboard.set_objective(objective, display_name?, slot=
    sidebar|list|belowname)`, `scoreboard.set_score(objective,
    entry|player, score)`, `scoreboard.remove_score`,
    `scoreboard.remove_objective`, `scoreboard.clear_display`,
    `scoreboard.get()` (plugin-set mirror; server is authoritative)
  - `bossbar.show(id?, player?, title, health 0..1 or 0..100,
    color, overlay)`, `bossbar.update`, `bossbar.hide(id)`,
    `bossbar.get()`
- Multiworld (`world.read` for list/get/info,
  `world.write` for the rest; synchronous registry
  answers, teleport/force-unload queue for the server):
  `worlds.list`, `worlds.get(name)`, `worlds.info(name)`,
  `worlds.create{name,seed?,generator?,gamemode?,
  difficulty?,pvp?,autoload?}`, `worlds.load{name}`,
  `worlds.unload{name,force?}`, `worlds.delete{name}`,
  `worlds.clone{from,to}`, `worlds.set{name,key,value}`,
  `worlds.teleport{player,world,x?,y?,z?}`.
  Imported Bedrock worlds report `generator:"imported"`
  plus an `imported` metadata object (seed, spawn,
  chunk counts, unknown/substituted blocks).
  `worlds.import{name,source?}` converts a `.mcworld`/
  `.zip` file or Bedrock world folder named by bare
  filename under `worlds/` or `imports/` only (no
  absolute/traversal sources) into an extra world;
  a folder dropped into `worlds/<name>/` with
  `level.dat` + `db/` is auto-discovered at boot.
  `worlds.import_main{source,confirm?}` stages a
  main-world replacement: without `confirm:true` it only
  returns the warning; with it, conversion stages
  beside the live main folder and the swap — old main
  backed up to `worlds/<main>.backup-<timestamp>` —
  happens at next boot (`restart_required:true`).
- `player.has_permission(player, node)`,
  `permissions.grant` / `permissions.revoke` (persisted to
  `plugins/permissions.json`)
- `config.get` — re-reads `config.toml`
- `kv.get` / `kv.set` / `kv.delete` — persisted `data/kv.json`
- `data_dir`
- `scheduler.run_later` / `run_timer` (ticks, 20/s),
  `scheduler.run_async_later` / `run_async_timer` (real-time ms;
  callback still delivered on the tick thread), `scheduler.cancel`,
  `scheduler.cancel_all`, `scheduler.list` (own tasks)
- `services.register(name, version, priority)`,
  `services.call(name, method, payload)`, `services.list` —
  cross-plugin services, JSON payloads, priority-ordered providers
- `events.fire_custom(event, data)` — custom before/after events
  (builtin names refused), `events.list(category?)`,
  `events.info(event)` — the catalog above, at runtime
- `plugin.list` — loaded plugins with listeners/commands/state
- `permissions.list` — defaults + grants (grant/revoke also fire
  `permission.grant`/`permission.revoke` after-events;
  service register/drop fire `service.register`/`unregister`)
- `kv.list` — own keys + values
- More validated queued writes (072; same queue contract,
  capability-gated, server applier per action — see hooks below):
  `player.send_actionbar`, `player.set_velocity`,
  `player.add_effect`/`remove_effect`/`clear_effects`,
  `player.set_saturation`, `player.clear_inventory`,
  `player.set_op` (permissions.admin), `player.close_form`,
  `inventory.set_item(player, slot, item, count)`,
  `inventory.clear`, `inventory.remove_item`,
  `entity.teleport`, `entity.set_health`, `entity.set_velocity`,
  `entity.add_effect`/`remove_effect`, `entity.set_name`,
  `world.drop_item`, `world.create_explosion(position, radius)`,
  `world.strike_lightning`, `world.play_sound`,
  `world.spawn_particle`, `server.save`, `server.shutdown`,
  `server.set_motd`, `scoreboard.team_create`/`team_remove`/
  `team_add_member`/`team_remove_member`
- Full items: every inventory slot in `player.inventory` /
  `player.get` snapshots, and `inventory.get_item(player, slot)`
  (slot 0-35 inventory, 36-39 armor, 40 offhand; capability
  `player.read`), is a full stack or null:
  `{item, count, meta, damage?, enchants?: [{name, level}],
  custom_name?, patterns?: [{id, dye}], nbt? | nbt_b64?,
  bundle?: [stack…], bundle_selected?, stew_flower?,
  shulker?: [stack|null ×≤27]}`. Defaults are omitted, so plain
  stacks are exactly `{item, count, meta}` as before. Lore and
  other display data live inside `nbt` (JSON form; SNBT string
  also accepted on write). `nbt_b64` is the exact Bedrock LE NBT
  bytes for data JSON cannot represent — send back verbatim.
  Write a full stack with `inventory.set_full_item(player, slot,
  …stack fields)` (capability `player.write`), or pass the same
  fields to `inventory.set_item`. Validation is refuse-whole:
  real registry item only, count 1..64, damage within the item's
  durability, enchants ≤32 (level 1..255), patterns ≤16, custom
  name ≤256 bytes, NBT compound ≤64KiB within policy, bundle
  contents only on bundles (≤64 children), shulker contents only
  on shulker boxes (≤27 slots), nesting depth ≤4, ≤512 stacks
  per tree, args ≤1MiB. A refused set places nothing and logs
  `[plugins] inventory.set_full_item refused: …`. Example —
  per-world inventory swap: save `player.inventory` slots
  verbatim, later `inventory.clear` then `set_full_item` per
  saved slot (the bundled MultiWorld plugin does exactly this);
  enchantments, durability, names, lore/NBT, bundle and shulker
  contents all come back.
- `world.get_spawn()` returns the Overworld spawn `{dimension: 0, position: {x,y,z}}`; `world.set_spawn(position)` requires `world.write`, returns `{queued: true}` or `{cancelled: true, queued: false}` when a spawn-change listener prevents it. Both calls reject non-Overworld dimensions. Coordinates must be finite, x/z within ±30,000,000 and y within -64..319. Read requires `world.read` and reflects the live-fed snapshot, not pending queued writes.
- More reads: `world.get_biome(x, z, dimension?)` (world-snapshot
  `biomes` map, keyed by chunk coords — pass block coords, the
  host converts; wave2-C fixed the feed/reader key mismatch),
  `player.effects` (snapshot `effects` field) —
  `not_available:` until server.rs feeds them, never invented
- Wave2-C reads/writes: `server.tps` → `{tps, mspt, tick}`
  (server-snapshot fed), `world.list_chunks` (chunks/biomes
  feed keys), `player.pose` (player-record `pose` field),
  `entity.effects` (entity-record `effects` field);
  `player.play_animation(player, animation)` /
  `entity.play_animation(id, animation)` — Bedrock
  `/playanimation` (wiki W110): `swing|crit|magic_critical_hit|
  wake|row_left|row_right`, a catalog animation name, or a
  namespaced/`animation.*` addon animation, validated then
  queued for the server applier (Animate / AnimateEntity 0x9E);
  `world.stop_sound(sound)` / `player.stop_sound(player, sound)`
  queued for StopSound 0x57. Snapshot sections can be fed
  independently via `feed_world_snapshot_section` (merge, never
  wipes sibling sections).

Scheduler tasks are owned by the plugin: disable cancels them all.

> Server-side note: some queued actions (forms, scoreboard,
> bossbar, entity/world/player writes beyond the original set) and
> some reads (arbitrary `world.get_block`, food/xp/inventory)
> need the `server.rs` hooks listed in
> [Server integration hooks](#server-integration-hooks-contributors).
> Until a hook lands, the call validates and queues (writes) or
> answers from snapshot data / `not_available:` (reads) — it does
> not silently pretend to have applied.

## Plugin mob AI

Register behaviour once as **data**; the server tick loop executes
it directly. No per-tick callback into your plugin (a subprocess
plugin pays zero pipe round-trips per mob), and plugin AI runs
**even when `mob-ai-enabled=false`** — that toggle gates only the
vanilla engines. Capability: `entity.ai` (register/set) +
`entity.write` (spawn).

```python
# Compose from a donor mob, add/remove goals:
self.ai.register("guard", base="zombie",
                 add=[{"type": "guard", "priority": 1,
                       "radius": 16}],
                 remove=["wander"])
# Or hand-write the goal list (priority: lower runs first):
self.ai.register("pet", goals=[
    {"type": "follow_player", "range": 32, "stop_distance": 2.5},
    "look_at_player",
    {"type": "wander", "radius": 6}])

self.spawn_entity("iron_golem", (x, y, z), ai="guard")
self.spawn_entity("pig", (x, y, z), ai="vanilla:zombie")  # donor AI
self.spawn_entity("zombie", (x, y, z), ai="none")         # statue
self.spawn_entity("cow", (x, y, z), ai=["wander"])        # inline
self.spawn_entity("cow", (x, y, z),
                  ai={"base": "zombie", "remove": ["wander"]})
self.set_ai(entity_id, "guard")   # or "own" to hand it back
```

`ai` spec forms (spawn + `entity.set_ai`, all SDKs):
`"own"` (default, the mob's vanilla AI) · `"none"` (no decisions,
body physics only) · `"vanilla:<mob>"` (donor behaviour template:
category/behaviour/follow-range/damage become goals — a pig with
zombie AI chases and bites; species-only systems like door-breaking
or villager conversion do **not** transplant) · a registered
profile name · a goal array · `{goals: [...]}` ·
`{base, add, remove, speed_mult, damage_mult}`.
An unknown profile/goal **refuses the call** — never a silent
vanilla fallback. `entity.get` reports `ai: {mode, profile}`.

Goals (`ai.goals` lists them at runtime): `melee_attack`,
`ranged_attack` (projectile, keeps `stop_distance`),
`follow_player`, `flee_player`, `flee_hurt` (panic), `wander`
(around home), `patrol` (`points: [[x,y,z],…]`), `guard` (leash
to home, attack intruders), `look_at_player` (concurrent),
`idle`. Common fields: `priority`, `range`, `speed_mult`,
`damage` (0 = host mob's table), `cooldown_ticks`,
`stop_distance`, `radius`, `target`
(`players|hostile_mobs|passive_mobs|mobs|all`), `projectile`.

Host calls: `ai.register(name, goals|base+add+remove)`,
`ai.unregister`, `ai.list`, `ai.get`, `ai.goals`,
`entity.set_ai(id, ai)`, `entity.spawn(..., ai, name?, health?)`.

Persistence: registered/donor/`none` AI is tagged on the mob and
re-attaches after a restart once the plugin registers the same
name again. Inline profiles are session-only. Disabling a plugin
drops its registrations (new spawns refuse) but live mobs keep
their already-attached profile until `set_ai`/death.

## UI: forms, sidebar, bossbar, custom JSON UI, toast

Typed wrappers exist in every SDK (`player.send_form(...)` /
`ui.*` / `ai.*` in Python, `SimpleForm`/`Sidebar`/`RegisterAI`
in Go, `simpleForm`/`sidebar`/`registerAi` in PHP,
`ctx.send_simple_form`/`ctx.set_sidebar`/`ctx.register_ai` in
Rust); the host calls below are the same surface raw.

- **Forms** — `player.send_form(player, type=simple|modal|custom,
  title, content, buttons=[{text, image:{type:path|url, data}}],
  button1, button2, elements=[label|input|toggle|slider|
  dropdown|step_slider])` → `{form_id}`. The answer is delivered
  to the sending plugin as `form.response` **whether or not it
  registered a listener**, so SDK `on_response` callbacks just
  work: button index / bool / values array, `null` when closed.
  `player.close_form(player)` closes it.
- **Per-player sidebar** — `ui.sidebar(player, title, lines[≤15])`
  in one call; the server diffs against the last lines sent to
  that player (changed entries only, no flicker, duplicate lines
  padded invisibly). `ui.clear_sidebar(player)`,
  `ui.get_sidebar()`. This is separate from the global
  `scoreboard.*` objectives (sidebar/list/belowname slots, teams).
  Capability `ui.scoreboard`.
- **Boss bar** — `bossbar.show(id, title, health 0..1, color,
  overlay, players?|player?)`, `bossbar.update`, `bossbar.hide`,
  `bossbar.get`. Per-plugin namespaced; disable hides them.
- **Custom JSON UI** — `ui.custom(player, screen, data)`,
  `ui.clear_custom(player)`. Bedrock renders custom screens from
  a **resource pack's** JSON UI; the server channel packs bind
  to is the title/actionbar text, so velors sends a versioned
  payload (`velors-ui:1:<screen>:<data-json>`) as a JSON
  actionbar title. Without the pack nothing extra renders; with
  it, the pack's `hud_screen.json` shows the screen when
  `$actionbar_text` carries the prefix. Starter pack:
  `examples/plugins/showcase-python/ui-pack/` (not phone-verified
  yet). Capability `ui.custom`.
- **Toast / actionbar / title** — `player.send_toast(player,
  title, message)` (ToastRequest), `player.send_actionbar`,
  `player.send_title`.

Full working example using all of the above:
`examples/plugins/showcase-python/` (`/showcase`, `/showcase ai`,
`/showcase form`, `/showcase ui`).

## Performance

Dispatch is on the tick thread. Hooks check `has_listeners` before
building payloads on hot paths (spawn/damage/inventory), so with no
plugin subscribed the cost is a scan of the (usually empty) listener
list. Native Rust handlers are direct function calls; subprocess
handlers are one JSON line each way over a pipe. Payloads are JSON
in API 0.1 — not zero-copy; typed Rust events are parsed from JSON
by the SDK. Keep before-handlers fast: they run inside the 50 ms
tick, under the deadline/budget rules above.

Benchmark harness: `cargo test --release bench_dispatch --
--ignored --nocapture`. No dispatch numbers are recorded yet —
run it on an idle machine before quoting any figure.

## WASM plugins (sandboxed single file)

**Install is one line: download the `.wasm`, drop it into
`plugins/`, restart** (or `/plugins reload`). No zip to unpack,
no folder to create — on first load the server creates
`plugins/<id>/` with `config.toml` (from the embedded
`default_config`), `data/` and any declared `default_files`;
your edits are never overwritten and new default config keys
merge in on update, exactly like the other single-file forms.
The folder form works too (`kind = "wasm"`, `entry =
"main.wasm"` in `velors-plugin.toml`).

The runtime is [wasmi](https://github.com/wasmi-labs/wasmi), a
pure-Rust interpreter: ~1.2 MB in the binary/APK (measured, stripped)
(wasmtime's JIT would add tens of MB), Android-safe, and fast
enough for event/command handlers. What you get:

- **The full Plugin API** — every host call, event and command
  in this document works from WASM through the same
  capability-gated `handle_host_call` as the other transports
  (forms, scoreboard, bossbar, scheduler, kv, files, services,
  mob AI, `worlds.*`, …).
- **Sandbox** — no WASI, no filesystem/network/clock except the
  `velors.*` imports below; declare capabilities like any
  plugin and undeclared sensitive calls are denied.
- **Fuel deadline** — each handler runs on a fuel budget
  derived from `runtime.event_deadline_ms`; a hung or looping
  handler traps and is struck (3 strikes auto-disable) instead
  of freezing the tick. Host calls per handler are capped too.
- **Memory cap** — `runtime.wasm_memory_mb` (default 64,
  1..512) bounds linear memory; a module declaring more
  initial memory is refused at load. Modules over 32 MiB are
  refused before parsing.
- **Crash isolation + hot reload** — a panic/trap is a handler
  error, never a server crash; `/plugins reload <id>` swaps in
  a new `.wasm` transactionally (broken update rolls back).
- **Android** — WASM is the transport that runs in the APK.

### Build one (Rust SDK, same source as native)

```sh
rustup target add wasm32-unknown-unknown
scripts/build-wasm-plugin.sh examples/plugins/hello-wasm hello.wasm
cp hello.wasm <server>/plugins/   # restart or /plugins reload
```

The crate is the native one unchanged — `velors-plugin-sdk`,
`export_plugin!(Hello, descriptor = "{...}")`, `crate-type =
["cdylib"]` — only the target differs (see
`examples/plugins/hello-wasm`). The descriptor JSON is embedded
in the module's `velors` custom section. Notes for guest code:

- `std::time::Instant`/`SystemTime` panic on
  wasm32-unknown-unknown; use `velors_plugin_sdk::now_ms()`.
- No threads, no filesystem, no sockets — scheduler tasks,
  kv/files host calls and `network` host calls are the way.
- `panic = "abort"` (the wasm32 default): a panic traps the
  handler and counts as a strike.

### WASM ABI v1 (other languages)

Imports (module `velors`): `host_call(call_ptr, call_len,
args_ptr, args_len) -> i32` runs one host call (name + JSON
args in guest memory) and returns the result JSON length;
`host_result_read(dst_ptr, dst_len) -> i32` copies that result
into guest memory; `now_ms() -> i64`; `abi_version() -> i32`
(1). Any other import fails instantiation.

Exports the guest must provide: `memory`,
`velors_alloc(len) -> ptr`, `velors_free(ptr, len)`, and the
handlers it uses (missing = no-op): `velors_on_load() -> i64`
(registration JSON), `velors_on_enable()`,
`velors_on_disable()`, `velors_handle_event(event, phase,
data_json) -> i64`, `velors_handle_command(name, sender_json,
args_json) -> i64`, `velors_handle_service(method,
payload_json, caller) -> i64`, `velors_handle_task(task_id:
i64, name)`. String arguments are `(ptr, len)` pairs; a
handler result is a packed `(ptr << 32) | len` JSON string the
host reads then frees with `velors_free` (0 = no result).
Embed the descriptor JSON in a custom section named `velors`
(or a `velors-plugin: {json}` marker string) for the
single-file form.

## Server integration hooks (contributors)

`src/plugins.rs` is self-contained; `server.rs` glue needed to make
every surface live (in priority order):

1. **Snapshot/callbacks for reads**: build the player snapshot with
   `player_json_full` (health/max/food/saturation/xp/inventory), and
   either `set_world_snapshot({time_of_day, weather, tick, blocks,
   entities})` before dispatch or register `set_host_callbacks`
   (`get_block`/`get_entity`/`get_player`/`world_info` over shared
   world state). Without this, `world.get_block` and food/xp/
   inventory reads return `not_available:`.
2. **Queued action appliers** in `apply_plugin_actions` for:
   `world.set_time`, `world.set_weather`, `player.set_health`,
   `player.set_food`, `player.set_xp`, `player.add_xp`,
   `entity.spawn/remove/damage/heal`, `player.send_form`
   (ModalFormRequest packet; remember form_id → player),
   `scoreboard.*` (SetDisplayObjective/SetScore packets),
   `bossbar.*` (BossEvent packet). Unknown actions are currently
   ignored by the applier — each needs its packet path.
3. **Form responses**: ModalFormResponse handler →
   `plugins.handle_form_response(player_json, form_id, response)`
   (gate on `has_pending_forms()`), then `apply_plugin_actions()`.
4. **Console commands**: route console input to
   `plugins.execute_console_command(line)` when
   `find_command(head)` matches, print the result, then apply
   actions + resend AvailableCommands if registrations changed.
5. **Auto-reload**: call `plugins.reload_changed()` ~1/s from the
   tick loop (cheap stat per subprocess plugin) if file-watcher
   reload is wanted; apply actions afterwards.
6. **Command dispatch**: player plugin commands already flow
   through `execute_plugin_command` (typed validation inside);
   consider the `allow-cheats` gate policy for plugin commands.
7. **Event hooks (072)**: every ❌ row in the Events table names
   its exact hook. Pattern, identical to the wired events:
   `if plugins.has_listeners("player.move", "before")` (cheap
   gate on hot paths: move/input/redstone/fluid/physics/tick/
   chunk_load), build payload with `plugin_player_json` /
   entity record / block+position+dimension, `fire_plugin_before`,
   honour `cancelled` + the Mutable fields, apply, then
   `fire_plugin_after` with the final values. Priority order,
   `ignore_cancelled`, monitor, mutation whitelist, deadlines
   and strikes are already enforced by the bus — the hook only
   supplies payload + honours the result. All 223 events
   already have their hook (✅ rows); remaining work is
   the natural in-game paths for the 2
   host-call-gate-only events (server broadcast/command;
   lane 51 landed the piston before phases). Mob-on-mob
   `entity.damage`/`entity.target` need an event queue out of
   the entities tick (collect during tick, fire after).
8. **New queued actions (072)** in `apply_plugin_action`:
   `player.send_actionbar` (TextPacket actionbar),
   `player.set_velocity`/`entity.set_velocity` (Motion packet),
   `*_effect` (MobEffect packet + effect state),
   `player.set_saturation`, `player.clear_inventory` /
   `inventory.*` (slot writes + sync_inventory),
   `player.set_op` (ops list + abilities resend),
   `player.close_form`, `entity.teleport/set_health/set_name`,
   `world.drop_item` (spawn_item_entity), `world.create_explosion`
   (explode), `world.strike_lightning`, `world.play_sound` /
   `world.spawn_particle` (LevelSound/LevelEvent packets),
   `server.save` (save_all_players+world), `server.shutdown`,
   `server.set_motd`, `scoreboard.team_*` (SetScoreboardIdentity/
   team packets). Until each applier lands the call validates +
   queues and the applier logs it unhandled — not silently applied.

9. **Next-wave events + animation actions**: the 5
   X-class events landed in lane 49 and the
   `NEXT_WAVE_*` tables are drained to zero. Appliers
   for `player/entity.play_animation` (Animate action for
   swing/crit/wake/row, AnimateEntity 0x9E for named addon
   animations) and `world/player.stop_sound` (StopSound 0x57,
   builder `animations::stop_sound_packet`). Snapshot feeds:
   add `tps`/`mspt` to the server snapshot, `pose` to the
   player record, `effects` to entity records; biomes already
   fed chunk-keyed (reader fixed wave2-C).

10. **BH lane19 catalog additions**: 93 new Paper/PocketMine
    events (vehicle/hanging categories, furnace/bell/beacon/
    cauldron block events, resurrect/knockback/jump entity
    events, tab-complete/data-packet server events, …) are
    bus-ready with payload/mutable/wiring per row above; wire
    them in the same pattern as item 7, hot ones
    (`vehicle.move`, `block.update`,
    `server.data_packet_*`, `player.chunk_*`) behind
    `has_listeners` (the natural `entity.motion` path
    and the piston before phases landed in lanes 53/51).
    Plus the natural
    in-game paths for the 2 host-call-gate-only events
    (lane51 landed the piston before phases, lane52 the
    natural before phases of `world.weather_change`/
    `thunder_change`/`time_skip`/`time_change`/
    `explosion`/`save` + `entity.lightning`, lane53
    despawn/regain/teleport/potion/item_spawn/motion,
    lane54 exp_change/food_change/shutdown), updating
    `WIRED_PHASES`
    only for phases/paths that truly fire.

## API notes (API 0.1)

- WASM plugins run through an interpreter (wasmi): handler
  dispatch is slower than native (measure before quoting a
  figure; the fuel deadline still applies). Guest code has no
  threads/filesystem/sockets and no `std::time` clock
  (`now_ms()` host import instead). Android WASM support is compiled in.
- No Bukkit/PocketMine plugin compatibility.
- No custom blocks/items/entities (Bedrock clients need packs).
- Packet-level events (`server.data_packet_receive/send`)
  are wired for explicit-opt-in plugins only (see Raw
  packets above): receive is Play-phase, allowlisted ids,
  cancellable but not rewritable; send fires for
  plugin-originated raw sends (`origin=plugin`) and
  eligible server-internal Play-phase sends
  (`origin=server`) through the intercept funnel, with
  `packet_base64` rewrite honoured only as same-id
  non-forbidden bytes (heavy/chunk-stream/pre-Play
  packets never fire; see the catalog row).
  Forms/scoreboard/bossbar/sidebar/custom-UI/toast are
  validated/queued in `plugins.rs` and applied by `server.rs`
  packet appliers (ModalFormRequest, SetDisplayObjective/SetScore,
  BossEvent, SetTitle JSON actionbar, ToastRequest). Custom JSON UI needs the
  resource pack that defines the screen.
- `inventory.click` payload is opaque; mob-on-mob before-damage
  inside the mob tick is not fired.
- Event catalog is complete (223 Paper/PocketMine events, every
  one with a class-name alias) and every row is wired per
  phase (223 today: 191 before+after, 1 before-only, 31
  after-only — see `wired_phases`; 0 partial-phase), but
  2 of the before+after set fire only at the
  `plugins.rs` host-call gate, not on their natural
  in-game path, and 14 of the 223 never fire from
  `server.rs` at all (2 host-call gate + 9 internal
  lifecycle/registry + 3 snapshot/load-only); 191 of 191
  catalog-cancellable events can actually be cancelled
  today.
  `NEXT_WAVE_*` is drained to zero; an unwired phase
  (none remain in the catalog) dispatches through the
  bus and logs a
  per-phase warning at registration until their hook
  lands. When a hook lands, extend `WIRED_PHASES` in
  `src/plugins.rs` in the same change — that table is the
  wired claim, and a unit test pins it.
- Subprocess plugins need the interpreter/binary on the machine
  (desktop only); native plugins are per-platform builds, trusted,
  and cannot hot-reload. A hung native handler freezes the tick
  (watchdog names it; it cannot be killed).
- Capabilities gate the host API, not the OS. Permission grants
  are name-based (offline mode), like ops.txt.
- Typed command values are validated server-side; typed SDK
  parameter surfacing is a follow-up (raw `args` still delivered).
- Plugin AI goals are steering-level (shared physics/collision,
  no per-goal pathfinding yet): a guard/follow mob can get stuck
  on complex terrain the way a steering mob does. Donor profiles
  transplant behaviour, not species-only systems. Inline AI
  profiles do not persist across restarts (registered/donor/none
  do, via mob tags).
