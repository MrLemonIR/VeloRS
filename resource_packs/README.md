# Server resource packs

Place one or more Bedrock texture packs under `resource_packs/` and restart.
Leave `resource-packs-enabled=true` in `server.properties`. Reloading alone
does not replace the packs.

## Layout

The legacy single-pack path still works unchanged:

```
resource_packs/
  served/
    server.mcpack
```

Multiple packs can be discovered automatically from `resource_packs/served/*.mcpack`
(`server.mcpack` first, then the remaining files alphabetically), or ordered
explicitly with `resource_packs/packs.json`:

```json
{
  "packs": [
    { "file": "packs/ui.mcpack", "required": true },
    { "file": "packs/base.mcpack" }
  ]
}
```

The first pack in the list is the top of the stack: its files override the
packs below it. List override packs before the packs they override.

`file` is a relative `.mcpack` path inside `resource_packs/` (no absolute paths,
`..`, backslashes or symlinks). `required` marks a pack as mandatory for joining;
`texturepack-required=true` also forces every offered pack. With no packs loaded,
`texturepack-required` only advertises the requirement in StartGame.

## Manifest validation

Each `.mcpack` is a regular ZIP archive with exactly one root `manifest.json`:

- `format_version` must be `1` or `2`.
- `header.uuid` must be a canonical non-nil UUID; `header.version` must be
  `[major, minor, patch]`; the pack version is sent as `x.y.z`.
- Every module must be `type: "resources"` with a canonical non-nil `uuid` and
  three-number `version`. Behavior modules and scripts are rejected.
- Optional `dependencies` is an array of `{ "uuid": "...", "version": [..] }`.
  Dependencies must be present in the loaded set, must match the requested
  three-number version when given, and are placed below the packs that
  depend on them in the stack.
- Optional `conflicts` is an array of pack UUID strings. A conflict between
  two loaded packs rejects the whole set.

Missing dependencies, version mismatches, duplicate pack UUIDs, dependency
cycles and conflicts make the server log `[!] ignoring resource packs: ...` and
serve no packs (fail closed) until fixed.

## Limits and safety

- Up to 64 packs; 16 MiB per archived pack, 64 MiB total served bytes,
  128 MiB of declared expanded archive entries and 64 KiB for the manifest.
- Archive paths with `..`, absolute paths, backslashes, symlinks or duplicate
  manifest entries are rejected. Archives are read into memory once and never
  extracted; the server only reads `manifest.json` from inside them.
- Clients receive 32 KiB chunks on request. A stalled resource-pack phase times
  out after 120 seconds. Only a single download copy is held per pack, shared
  by all joining players.
- When downloading, a client requests only the packs it does not already
  have cached; the stack still lists every offered pack. Optional packs may
  be declined (empty stack); any required pack or `texturepack-required=true`
  disconnects a client that refuses.

An absent pack list leaves delivery off. Other archives and unpacked folders
are not served. Behavior packs are unsupported. Clients on supported protocols
receive the pack list in their own protocol encoding; packs work on the native
and translated sessions.
