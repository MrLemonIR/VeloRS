# Notices

velors (this tree) is licensed under LGPL-3.0-or-later (see
LICENSE), except for the separately licensed components
recorded below. Per-file provenance — what is vendored, what
is a shim, what is adapted/rewritten, and what is actually
wired into the server — is audited in
[PROVENANCE.md](PROVENANCE.md). This file is the
licence/attribution record; PROVENANCE.md is the wiring
record. If they ever disagree, both are wrong until
reconciled.

Upstream project names appear in this file only where
attribution or a licence term requires them. They are not
velors branding and must not be copied into user-facing
text, release notes, or the app/site UI.

## Vendored crates (`crates/`)

The following crates under `crates/` are vendored copies of
code from [Horizon](https://github.com/horizon-rust/horizon),
a Rust reimplementation of Minecraft Java Edition, licensed
under the GNU Lesser General Public License v3 or later
(LGPL-3.0-or-later), renamed to the `velors-*` crate names
below with workspace references adjusted (verbatim status as
recorded at import; not re-diffed file-by-file against
upstream in the 2026-12-15 audits — see PROVENANCE.md):

`velors-core`, `velors-world`, `velors-simd`,
`velors-assets`, `velors-threads`, `velors-guest-stack`,
`velors-mod-api-macros`, `velors-gameplay`, `velors-items`,
`velors-command`, `velors-client-core`, `velors-mod-runtime`,
`velors-engine-slots`.

Of these, `velors-core`, `velors-world`, `velors-gameplay`,
`velors-items` and `velors-command` are direct dependencies
of the server package; the rest reach the server dependency
graph transitively through them and the shims below (wiring
tiers in PROVENANCE.md). Being in the dependency graph is
not the same as being called on a live path: most direct
gameplay calls in `src/entities.rs` / `src/villager.rs` sit
behind `#[cfg(velors_gameplay)]`, which the root `build.rs`
turns ON by default for every build of the server package
(opt-out for bisect/fallback comparison only:
`BH_NO_VELORS_GAMEPLAY=1`), but compiled-in is not live —
attribution here applies regardless of whether the server
calls a crate yet.

Each crate under `crates/` (vendored and shim alike,
including the language-assets-only `velors-client`) carries
its own `LICENSE` file with the LGPL-3.0-or-later text, so
the licence travels with the code. This NOTICE.md remains
the attribution record for what came from where; the
`Copyright (C) 2026 EXBY` header in those LICENSE files
covers velors' own contributions and does not replace the
upstream attribution above.

## Adaptation shims (`crates/`, not upstream copies)

`velors-client-lib`, `velors-mod-vocab` (depended on as
`mod_api`), `velors-mod-package`, and `velors-protocol` are
hand-written/mixed adaptation shims so the vendored crates
compile in a Bedrock server tree. They contain some
copied/adapted upstream records (LGPL-3.0-or-later,
attributed in their file headers) alongside original stub
code, and they are **not** copies of the upstream crates of
the corresponding name. Their stub limits are documented in
each crate's `src/lib.rs` and summarised in PROVENANCE.md.
`crates/velors-client/` is not a crate and contains no code:
only the 87 upstream language JSON files copied verbatim
from the upstream client crate's language assets (plus its
README and LICENSE), excluded from the workspace in the
root `Cargo.toml` and included by `velors-client-core` via
relative path; no upstream renderer/client code is vendored.

`velors-client-lib` and `velors-mod-vocab` are direct root
dependencies of the server package; `velors-mod-package` and
`velors-protocol` reach it transitively. That does not make
them upstream copies — the stub limits above still apply.

`src/velors_adapter.rs` is original glue code in this tree
that calls the vendored `velors-core` / `velors-world` /
`velors-items` crates and the `mod_api` shim, and maps
Bedrock ids to the Java ids those crates use.

## Adapted logic in `src/`

No `src/*.rs` gameplay file is a verbatim upstream copy.
The following adapted/rewritten systems derive from
upstream code/tables (LGPL-3.0-or-later) harmonised to
Bedrock values and state names, with attribution also in
the source file headers:

- World generation (`src/vanilla_noise.rs`,
  `src/terrain_splines.rs`, `src/density.rs`,
  `src/biome_params.rs`, generation wiring in
  `src/worldgen.rs`): independent implementation of the
  published vanilla algorithm and datapack values, written
  after studying the upstream architecture. No upstream
  code is copied in those modules (see their headers).
- Tree generation in `src/worldgen.rs` (trunk/foliage
  placers, decorators, mangrove root placer, minimum-size
  clipping): adapted directly from the upstream
  `crates/horizon-world/src/worldgen/tree.rs`,
  `tree/trunk.rs`, `tree/foliage.rs`, `tree/decorator.rs`
  (horizon-rust/horizon @ 350c892).
- Jigsaw structure assembly in `src/jigsaw.rs` and
  terrain-matching placement in `src/structures.rs`
  (junction-height projection, per-column gravity,
  name-checked attachment, target-then-fallback candidate
  order): adapted from the upstream
  `crates/horizon-world/src/worldgen/structure/jigsaw.rs`,
  rewritten for Bedrock templates; no code copied verbatim.
- Entity AI in `src/entities.rs` (villager professions /
  trading / gossip, raid waves, goal priorities, spawn-cap
  scaling): adapts code and tables from upstream
  (horizon-rust/horizon, HEAD 9fdce81).
- Item/system tables in `src/items.rs` (food, potions,
  buckets, tools, redstone arithmetic, door/bed interaction
  rules): follow the component-table model of the upstream
  items crate (HEAD 9fdce81) with Bedrock values.
- Item/block systems in `src/items.rs`, `src/gameplay.rs`,
  `src/block_tick.rs`, `src/crafting.rs`, `src/inventory.rs`
  (0.7.1 pass): adapt code and tables from upstream
  (@ 350c892, the upstream items crate's
  `src/{mining,cooldowns,bundle,enchant}.rs` and the
  upstream world crate's
  `src/level/{interact,bonemeal,buckets}.rs`).

Where `src/` files call vendored crates directly
(`velors_core::` / `velors_world::` / `velors_gameplay::` /
`velors_items::` / `velors_command::` /
`velors_client_lib::` / `mod_api::` /
`crate::velors_adapter::`), PROVENANCE.md lists the
call-site counts per file; those calls use the
vendored/shim code attributed above, they do not make the
calling file upstream code.

## Bedrock engine components (separate processes)

The optional Bedrock generation engine
(`worldgenerator=bedrock`, `tools/bedrock-sidecar/`) and
Bedrock mob-AI engine (`mobai=bedrock`,
`tools/bedrock-entity-sidecar/`) are separate Go processes
built from wrapper code in this tree (LGPL-3.0-or-later)
linked against upstream libraries that are **not** vendored
into this repository: `install.sh` in each folder clones
the pinned upstream commit at install time, and the
registry data the generation engine needs is likewise
fetched at install/first run and kept locally, never
embedded in the velors binary or redistributed from this
repo.

Those upstream libraries are licensed under the PolyForm
Noncommercial License 1.0.0 with additional permissions
(running a server, even a monetized one, is a permitted
purpose; plugins that only call the public API may be
licensed freely; the engine itself may never be sold).
That licence — not LGPL-3.0-or-later — governs those
components wherever they are distributed, including inside
the Android APK. The full terms travel with the code:
`LICENSE.bedrock`, `NOTICE.bedrock.md`, and
`ADDITIONAL-PERMISSIONS.bedrock.md` in each sidecar folder
in this repo; renamed copies
(`assets/velors/licenses/engine-*` and `entity-*`) inside
the APK; and copies fetched beside the registry data on
desktop installs. Anyone redistributing a built sidecar
must include them.

Required Notice: Copyright (c) 2026 The Helix Authors (https://github.com/helix-bedrock)
Required Notice: This software comes with the extra permissions in ADDITIONAL-PERMISSIONS.md and the notices in NOTICE.md, which are part of these terms.

Mojang-derived game data used by those engines (block
states, items, recipes, worldgen settings and similar) is
not covered by that licence; see `NOTICE.bedrock.md`.

## Other third-party code and data

- `third_party/libmimalloc-sys`: copied patch crate (MIT,
  Copyright 2019 Octavian Oncescu), wired via
  `[patch.crates-io]`; its own `LICENSE.txt` is in place in
  that directory and governs that code. The mimalloc C
  source bundled under
  `third_party/libmimalloc-sys/c_src/mimalloc/v3/` is
  separately MIT-licensed (Copyright (c) 2018-2025
  Microsoft Corporation, Daan Leijen); its `LICENSE` file
  is in place in that directory and governs the C code.
- `sdk/rust` (`velors-plugin-sdk`): MIT License, distinct
  from this tree's LGPL-3.0-or-later; see
  `sdk/rust/LICENSE`. The other SDKs under `sdk/` carry no
  separate licence declaration and are covered by this
  tree's LGPL-3.0-or-later.
- Rust dependencies from crates.io are pinned in
  `Cargo.lock` and remain under their own licences
  (predominantly MIT and/or Apache-2.0; the exact licence
  of each package is recorded in its crates.io metadata).
  They are not relicensed by this file.
- Java-to-Bedrock mapping data: GeyserMC/mappings, MIT
  License, Copyright GeyserMC contributors, pinned
  revision 03224e6f18805cfccff3bea37770320cb62193d2,
  fetched at install time and kept locally.
- Vanilla game data for the java engine is fetched from
  Mojang's official source at install/first run, verified,
  and kept local; it is not embedded in or redistributed
  from this repository or its release packages, and no
  licence in this file covers it.
- Console/logging shape in `src/lib.rs` replicates
  [Pumpkin](https://github.com/Pumpkin-MC/Pumpkin)'s console
  presentation (see `docs/CONSOLE_SPEC.md` and the
  in-source attribution comments); PaperMC/PocketMine-MP
  behaviour and the Minecraft Wiki are used as references
  for Bedrock semantics. No Pumpkin, PaperMC, or
  PocketMine-MP code is vendored in this tree.

- `src/languages/` (Arabic/Persian chat shaping): ported
  from [AMGamer615/PersianChatFixer](https://github.com/AMGamer615/PersianChatFixer)
  (MIT License, Copyright (c) 2025 AMGamer615); Rust
  conversion by RohaM. See `docs/LANGUAGES.md`.
- Bedrock protocol layouts/ids were verified against
  [sandertv/gophertunnel](https://github.com/sandertv/gophertunnel)
  v1.43.0 (MIT License), which is also a dependency of the
  `tools/gophertest/` test client. No gophertunnel code is
  included in the velors server binary; the attribution
  covers the derived packet layouts recorded in source
  comments and the test tool's use.
- Ten core modules (`src/codec.rs`, `src/commands.rs`,
  `src/entities.rs`, `src/inventory.rs`, `src/packets.rs`,
  `src/raknet.rs`, `src/registry.rs`, `src/server.rs`,
  `src/structures.rs`, `src/worldgen.rs`) were ported from
  this project's predecessor Python server (`server.py`,
  same project lineage, no separate licence); the ported
  code is covered by this tree's LGPL-3.0-or-later. Line
  references in those files' headers name the predecessor
  source ranges.
- Committed registry/template data under `data/`
  (`actor_identifiers.nbt.b64`, `biome_definitions.nbt.b64`,
  `dimension_templates.bin.b64`,
  `vanilla_templates.bin.b64`, `block_registry.txt`,
  `item_table.txt`) is embedded in the binary at build
  time. As recorded in `src/registry.rs`, these blobs were
  extracted from the predecessor server, whose registry
  data came from PocketMine BedrockData
  (2.15.0+bedrock-1.21.50); the underlying game data is
  Mojang-derived and is not covered by the LGPL or any
  other licence in this file. This disclosure does not
  grant rights in that data.

## RankSystem (`src/ranksystem/`)

Native Rust port of IvanCraft623/RankSystem
(https://github.com/IvanCraft623/RankSystem), Copyright
IvanCraft623, licensed under the Apache License 2.0. A copy
of that license is in `LICENSE-Apache-2.0` at the
repository root. Format defaults and command semantics
follow the original plugin; storage, wiring and exclusions
are documented in docs/RANKS.md.

Minecraft is a trademark of Mojang/Microsoft; velors is not
affiliated with or endorsed by Mojang or Microsoft.
