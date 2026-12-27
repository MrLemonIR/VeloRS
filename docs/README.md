# velors documentation — Minecraft Bedrock server in Rust

Website: [velors-mc.github.io/VeloRS](https://velors-mc.github.io/VeloRS/) · [Plugin API docs](https://velors-mc.github.io/VeloRS/docs/) · [Plugin Store](https://velors-mc.github.io/VeloRS/plugins/) · [Tools](https://velors-mc.github.io/VeloRS/tools/)

Documentation for velors, the fast multithreaded Minecraft Bedrock Edition server software written in Rust for Android, Windows and Linux. The latest supported client is Minecraft Bedrock 1.26.60, and multi-version clients from 1.21.0 to 1.26.60 join on UDP 19132. Start with the [README](../README.md) and the [latest release](https://github.com/velors-mc/VeloRS/releases/latest).

- [PLUGINS.md](PLUGINS.md) — complete Plugin API reference: all 223 events, raw packets, full item NBT, UI, custom mob AI, multiworld/import host calls and SDKs for Rust, Python, Go and PHP
- Tutorials: [Python](tutorials/plugin-python.md) · [Go](tutorials/plugin-go.md) · [PHP](tutorials/plugin-php.md) · [Rust](tutorials/plugin-rust.md)
- [CONFIGURATION.md](CONFIGURATION.md) — every `server.properties` key
- [LANGUAGES.md](LANGUAGES.md) — Persian, Arabic and English text handling
- [RANKS.md](RANKS.md) — native ranks, permissions, chat/nametag formats and the /ranksystem manager
- [MOB_AI.md](MOB_AI.md) — selectable mob-AI engines and plugin AI profiles
- [ARCHITECTURE.md](../ARCHITECTURE.md) — module layout and threading model
- [MULTIVERSION_MATRIX.md](../MULTIVERSION_MATRIX.md) — latest-version and multi-version client support
- [RELEASE_NOTES.md](../RELEASE_NOTES.md) — release history and feature notes
- [CHANGELOG.md](../CHANGELOG.md) — version history
- [NOTICE.md](../NOTICE.md) — licence and attribution record

Examples live in `examples/plugins/`, including single-file WASM and the official MultiWorld plugin.
