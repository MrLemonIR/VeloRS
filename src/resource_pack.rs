//! Served resource packs: multi-pack loading, manifest validation,
//! dependency/conflict resolution, and per-player transfer state.
//!
//! Packs are read once at startup, never extracted, and never turn a
//! client-supplied id into a filesystem path. The legacy
//! `resource_packs/served/server.mcpack` layout still works; multiple
//! packs can be auto-discovered from `served/*.mcpack` or listed in
//! `resource_packs/packs.json` (file order plus required flag).
//! `dependencies` and `conflicts` in `manifest.json` are validated
//! against the loaded set; dependency order is enforced in the stack.
use crate::codec::{Reader, Writer};
use crate::multiprotocol::{self, PackWire};
use crate::packets::*;
use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet};
use std::io::{Cursor, Read};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// Per-pack compressed archive cap (the wire size). Kept at 16 MiB.
const MAX_SIZE: usize = 16 * 1024 * 1024;
/// Wire chunk size (existing clients/tests expect 32 KiB chunks).
const CHUNK: usize = 32 * 1024;
/// manifest.json cap after decompression.
const MAX_MANIFEST: u64 = 64 * 1024;
/// resource_packs/packs.json cap before parsing.
const MAX_PACKS_JSON: u64 = 64 * 1024;
/// Expanded-size cap inside one archive (metadata sum; nothing is extracted).
const MAX_EXPANDED: u64 = 128 * 1024 * 1024;
/// Zip central-directory entry cap.
const MAX_ARCHIVE_ENTRIES: usize = 65_536;
/// Maximum number of served packs.
pub(crate) const MAX_PACKS: usize = 64;
/// Total compressed bytes held across all served packs (shared by all joins).
const MAX_TOTAL_PACK_BYTES: usize = 64 * 1024 * 1024;
/// Client-supplied pack id cap (matches the reference readStringMaxLen(100)).
const MAX_PACK_NAME: usize = 100;
/// Stalled resource-pack phase timeout; refreshed by valid responses/chunks.
pub(crate) const PACK_TRANSFER_TIMEOUT: Duration = Duration::from_secs(120);

const STATUS_REFUSED: u8 = 1;
const STATUS_SEND_PACKS: u8 = 2;
const STATUS_HAVE_ALL: u8 = 3;
const STATUS_COMPLETED: u8 = 4;

/// One validated resource pack, owned by the manager and shared by all
/// players (no per-connection copy of the archive bytes).
pub(crate) struct ResourcePack {
    pub id: String,
    uuid: [u8; 16],
    version: String,
    version_triple: [u32; 3],
    bytes: Vec<u8>,
    hash: [u8; 32],
    required: bool,
    dependencies: Vec<Dependency>,
    conflicts: Vec<[u8; 16]>,
    source: String,
}

struct Dependency {
    uuid: [u8; 16],
    version: Option<[u32; 3]>,
}

/// Loaded, ordered set of resource packs.
pub(crate) struct ResourcePackManager {
    /// Stack order: index 0 is the top of the stack (highest
    /// priority, overrides packs below it), matching the
    /// ResourcePackStack wire order and the packs.json listing
    /// convention. Dependents sit above their dependencies.
    packs: Vec<ResourcePack>,
    forced: bool,
    total_bytes: usize,
}

impl std::fmt::Debug for ResourcePackManager {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>)
        -> std::fmt::Result
    {
        f.debug_struct("ResourcePackManager")
            .field("packs", &self.packs.len())
            .field("forced", &self.forced)
            .field("total_bytes", &self.total_bytes)
            .finish()
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Phase {
    Offered,
    Downloading,
    Stacked,
    Completed,
}

/// Per-player transfer state: only indices and chunk progress, never a
/// copy of pack bytes.
pub(crate) struct Transfer {
    phase: Phase,
    requested: Vec<usize>,
    next_announce: usize,
    announced: Option<usize>,
    next_chunk: u32,
    last_activity: Instant,
}

impl Transfer {
    pub(crate) fn offered() -> Self {
        Self::new_at(Instant::now())
    }

    fn new_at(now: Instant) -> Self {
        Self {
            phase: Phase::Offered,
            requested: Vec::new(),
            next_announce: 0,
            announced: None,
            next_chunk: 0,
            last_activity: now,
        }
    }

    pub(crate) fn is_expired(&self, now: Instant, timeout: Duration) -> bool {
        now.saturating_duration_since(self.last_activity) >= timeout
    }

    fn touch(&mut self, now: Instant) {
        self.last_activity = now;
    }

    pub(crate) fn touch_now(&mut self) {
        self.last_activity = Instant::now();
    }
}

/// Parsed client response (status is normalised to the classic 1..=4
/// enum even for >=2168 where the wire values/fields differ).
pub(crate) struct ClientResponse {
    pub status: u8,
    packs: Vec<String>,
}

#[derive(Debug)]
pub(crate) enum Outcome {
    Ignore,
    Send(Vec<Vec<u8>>),
    Complete,
    Disconnect(&'static str),
}

struct PackEntry {
    file: String,
    required: bool,
}

impl ResourcePackManager {
    /// Load and validate all packs from `root/resource_packs/`.
    /// Returns `Ok(None)` when the directory/config yields no packs;
    /// returns `Err` (and the caller serves no packs at all) on any
    /// invalid manifest, dependency, conflict or hostile archive.
    pub(crate) fn load(
        root: &Path,
        texturepack_required: bool,
    ) -> Result<Option<Self>, String> {
        let rp = root.join("resource_packs");
        match std::fs::symlink_metadata(&rp) {
            Ok(meta) => {
                if meta.file_type().is_symlink() || !meta.is_dir() {
                    return Err("resource_packs must be a real directory".into());
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                return Ok(None);
            }
            Err(e) => return Err(e.to_string()),
        }
        let config_path = rp.join("packs.json");
        let entries = match std::fs::symlink_metadata(&config_path) {
            Ok(meta) => {
                if meta.file_type().is_symlink() || !meta.is_file() {
                    return Err(
                        "resource_packs/packs.json must be a regular file".into(),
                    );
                }
                load_packs_json(&config_path)?
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                discover_served(&rp)?
            }
            Err(e) => return Err(e.to_string()),
        };
        if entries.is_empty() {
            return Ok(None);
        }
        if entries.len() > MAX_PACKS {
            return Err(format!(
                "too many resource packs ({} > {})",
                entries.len(),
                MAX_PACKS
            ));
        }

        let mut packs: Vec<ResourcePack> =
            Vec::with_capacity(entries.len());
        let mut seen_files: HashSet<PathBuf> = HashSet::new();
        let mut seen_uuids: HashMap<[u8; 16], usize> = HashMap::new();
        let mut total_bytes = 0usize;
        for entry in entries {
            let path = safe_pack_path(&rp, &entry.file)?;
            if !seen_files.insert(path.clone()) {
                return Err(format!(
                    "duplicate resource pack file {}",
                    entry.file
                ));
            }
            let meta = std::fs::symlink_metadata(&path).map_err(|e| {
                format!("{}: {e}", entry.file)
            })?;
            if meta.file_type().is_symlink() || !meta.is_file() {
                return Err(format!(
                    "{}: expected a regular file without symlinks",
                    entry.file
                ));
            }
            let mut bytes = Vec::new();
            std::fs::File::open(&path)
                .and_then(|f| {
                    f.take(MAX_SIZE as u64 + 1).read_to_end(&mut bytes)
                })
                .map_err(|e| format!("{}: {e}", entry.file))?;
            if bytes.len() > MAX_SIZE {
                return Err(format!("{}: pack exceeds 16 MiB", entry.file));
            }
            total_bytes = total_bytes
                .checked_add(bytes.len())
                .ok_or_else(|| "resource pack total size overflow".to_string())?;
            if total_bytes > MAX_TOTAL_PACK_BYTES {
                return Err(format!(
                    "resource packs exceed total size limit of {} MiB",
                    MAX_TOTAL_PACK_BYTES / (1024 * 1024)
                ));
            }
            let pack = ResourcePack::parse(
                bytes,
                entry.required,
                &entry.file,
            )?;
            if let Some(prev) = seen_uuids.insert(pack.uuid, packs.len()) {
                let prev_source = packs[prev].source.clone();
                return Err(format!(
                    "duplicate pack UUID {} in {} and {}",
                    pack.id, prev_source, entry.file
                ));
            }
            packs.push(pack);
        }
        let resolved = resolve_order(packs)?;
        let forced = texturepack_required
            || resolved.iter().any(|p| p.required);
        Ok(Some(Self {
            packs: resolved,
            forced,
            total_bytes,
        }))
    }

    pub(crate) fn forced(&self) -> bool {
        self.forced
    }

    pub(crate) fn pack_count(&self) -> usize {
        self.packs.len()
    }

    pub(crate) fn total_bytes(&self) -> usize {
        self.total_bytes
    }

    /// Event compatibility: a single pack reports its UUID as before;
    /// multi-pack servers report `null` because no single pack owns a
    /// status transition.
    pub(crate) fn event_pack_id(&self) -> Option<String> {
        if self.packs.len() == 1 {
            Some(self.packs[0].id.clone())
        } else {
            None
        }
    }

    pub(crate) fn info_packet(&self, protocol: u32) -> Vec<u8> {
        let packs: Vec<PackWire<'_>> = self
            .packs
            .iter()
            .map(|p| PackWire {
                uuid: &p.uuid,
                id: &p.id,
                version: &p.version,
                size: p.bytes.len() as u64,
            })
            .collect();
        multiprotocol::resource_packs_info_packet_with(
            protocol, self.forced, &packs,
        )
    }

    pub(crate) fn stack_packet(&self, protocol: u32) -> Vec<u8> {
        let entries: Vec<(&str, &str)> = self
            .packs
            .iter()
            .map(|p| (p.id.as_str(), p.version.as_str()))
            .collect();
        multiprotocol::resource_pack_stack_packet_with(
            protocol, self.forced, &entries,
        )
    }

    fn data_info_packet(&self, idx: usize) -> Vec<u8> {
        let pack = &self.packs[idx];
        // Clients name packs `uuid_version` in the download
        // request and chunk requests; DataInfo must use that
        // same identifier shape (also for a single pack) so the
        // client can match the announcement to its request.
        let info_id = format!("{}_{}", pack.id, pack.version);
        let mut w = Writer::new();
        w.packet(PK_RESOURCE_PACK_DATA_INFO);
        w.string(&info_id);
        w.le32(CHUNK as u32);
        w.le32(pack.bytes.len().div_ceil(CHUNK) as u32);
        w.le64(pack.bytes.len() as u64);
        w.bytes32(&pack.hash);
        w.bool(false); // non-premium
        w.u8(6); // ResourcePackType::Resources
        w.finish()
    }

    fn match_pack(&self, name: &str) -> Option<usize> {
        if name.is_empty() || name.len() > MAX_PACK_NAME {
            return None;
        }
        let (id, version) = match name.split_once('_') {
            Some((id, version)) => (id, Some(version)),
            None => (name, None),
        };
        self.packs.iter().position(|p| {
            p.id.eq_ignore_ascii_case(id)
                && version.map_or(true, |v| v == p.version)
        })
    }

    fn announce_next(&self, state: &mut Transfer, out: &mut Vec<Vec<u8>>) {
        if state.next_announce >= state.requested.len() {
            state.announced = None;
            return;
        }
        let idx = state.requested[state.next_announce];
        state.next_announce += 1;
        state.announced = Some(idx);
        state.next_chunk = 0;
        out.push(self.data_info_packet(idx));
    }

    /// Handle a parsed ResourcePackClientResponse.
    /// `protocol` selects the ResourcePackStack encoding.
    pub(crate) fn response(
        &self,
        state: &mut Transfer,
        resp: &ClientResponse,
        protocol: u32,
    ) -> Outcome {
        let now = Instant::now();
        if state.phase == Phase::Completed {
            return Outcome::Ignore;
        }
        match resp.status {
            STATUS_REFUSED => {
                if state.phase == Phase::Stacked {
                    return Outcome::Ignore;
                }
                if self.forced {
                    return Outcome::Disconnect(
                        "You must accept the server resource pack to join",
                    );
                }
                state.phase = Phase::Stacked;
                state.requested.clear();
                state.next_announce = 0;
                state.announced = None;
                state.next_chunk = 0;
                state.touch(now);
                Outcome::Send(vec![
                    multiprotocol::resource_pack_stack_packet_with(
                        protocol, false, &[],
                    ),
                ])
            }
            STATUS_SEND_PACKS => {
                if state.phase != Phase::Offered || resp.packs.is_empty()
                {
                    return Outcome::Ignore;
                }
                let mut requested = Vec::with_capacity(resp.packs.len());
                let mut seen = HashSet::new();
                for name in &resp.packs {
                    let Some(idx) = self.match_pack(name) else {
                        return Outcome::Ignore;
                    };
                    if !seen.insert(idx) {
                        return Outcome::Ignore;
                    }
                    requested.push(idx);
                }
                // The client requests only the packs it does not
                // already have cached, so a proper subset of the
                // offered set is normal (e.g. one pack updated).
                // Announce in deterministic stack order; the
                // stack packet still lists the full offered set.
                // A required pack can only be refused outright
                // (STATUS_REFUSED, handled above), not skipped
                // here: cached and skipped are indistinguishable,
                // and vanilla servers trust the request list.
                requested.sort_unstable();
                state.requested = requested;
                state.next_announce = 0;
                state.announced = None;
                state.next_chunk = 0;
                state.phase = Phase::Downloading;
                state.touch(now);
                let mut packets = Vec::new();
                self.announce_next(state, &mut packets);
                Outcome::Send(packets)
            }
            STATUS_HAVE_ALL => {
                if state.phase == Phase::Stacked {
                    return Outcome::Ignore;
                }
                state.phase = Phase::Stacked;
                state.requested.clear();
                state.next_announce = 0;
                state.announced = None;
                state.next_chunk = 0;
                state.touch(now);
                Outcome::Send(vec![self.stack_packet(protocol)])
            }
            STATUS_COMPLETED => {
                if state.phase != Phase::Stacked {
                    return Outcome::Ignore;
                }
                state.phase = Phase::Completed;
                state.touch(now);
                Outcome::Complete
            }
            _ => Outcome::Ignore,
        }
    }

    /// Handle a ResourcePackChunkRequest payload (after the packet id).
    pub(crate) fn chunk(
        &self,
        state: &mut Transfer,
        payload: &[u8],
    ) -> Outcome {
        if state.phase != Phase::Downloading {
            return Outcome::Ignore;
        }
        let Some(idx) = state.announced else {
            return Outcome::Ignore;
        };
        let mut r = Reader::new(payload);
        let Some(name) = r.string_bounded(MAX_PACK_NAME) else {
            return Outcome::Ignore;
        };
        let Some(index) = r.le32() else {
            return Outcome::Ignore;
        };
        if r.remaining() != 0 {
            return Outcome::Ignore;
        }
        if self.match_pack(&name) != Some(idx)
            || index != state.next_chunk
        {
            return Outcome::Ignore;
        }
        let pack = &self.packs[idx];
        let chunk_count = pack.bytes.len().div_ceil(CHUNK) as u32;
        if index >= chunk_count {
            return Outcome::Ignore;
        }
        let Some(start) = (index as usize).checked_mul(CHUNK) else {
            return Outcome::Ignore;
        };
        if start >= pack.bytes.len() {
            return Outcome::Ignore;
        }
        let end = start.saturating_add(CHUNK).min(pack.bytes.len());
        let mut w = Writer::with_capacity(end - start + 80);
        w.packet(PK_RESOURCE_PACK_CHUNK_DATA);
        // Same canonical `uuid_version` identifier DataInfo
        // announced, not whatever spelling the client used
        // in its chunk request (bare UUID, upper case, ...).
        w.string(&format!("{}_{}", pack.id, pack.version));
        w.le32(index);
        w.le64(start as u64);
        w.bytes32(&pack.bytes[start..end]);
        let mut out = vec![w.finish()];
        state.next_chunk = index + 1;
        state.touch(Instant::now());
        if state.next_chunk >= chunk_count {
            state.announced = None;
            self.announce_next(state, &mut out);
        }
        Outcome::Send(out)
    }
}

impl ResourcePack {
    fn parse(
        bytes: Vec<u8>,
        required: bool,
        source: &str,
    ) -> Result<Self, String> {
        let mut archive = zip::ZipArchive::new(Cursor::new(&bytes))
            .map_err(|e| format!("{source}: {e}"))?;
        if archive.len() > MAX_ARCHIVE_ENTRIES {
            return Err(format!(
                "{source}: too many archive entries"
            ));
        }
        let mut total = 0u64;
        let mut manifest_entries = 0usize;
        for i in 0..archive.len() {
            let file = archive
                .by_index(i)
                .map_err(|e| format!("{source}: {e}"))?;
            let name = file.name();
            // Encrypted entries and compression methods other
            // than stored/deflate cannot be read by the client;
            // serving such a pack only stalls the join prompt.
            let unreadable = file.encrypted()
                || !matches!(
                    file.compression(),
                    zip::CompressionMethod::Stored
                        | zip::CompressionMethod::Deflated
                );
            let dirty = unreadable
                || file.enclosed_name().is_none()
                || file.is_symlink()
                || name.contains('\\')
                || name.starts_with('/')
                || name.is_empty()
                || name.split('/').any(|p| p == "..");
            if dirty {
                return Err(format!(
                    "{source}: invalid archive path or expanded size"
                ));
            }
            if name == "manifest.json" {
                manifest_entries += 1;
                if file.size() > MAX_MANIFEST {
                    return Err(format!(
                        "{source}: manifest exceeds 64 KiB"
                    ));
                }
            }
            total = total.saturating_add(file.size());
            if total > MAX_EXPANDED {
                return Err(format!(
                    "{source}: invalid archive path or expanded size"
                ));
            }
        }
        if manifest_entries != 1 {
            return Err(format!(
                "{source}: expected exactly one manifest.json"
            ));
        }
        let mut json = Vec::new();
        archive
            .by_name("manifest.json")
            .map_err(|e| format!("{source}: {e}"))?
            .take(MAX_MANIFEST + 1)
            .read_to_end(&mut json)
            .map_err(|e| format!("{source}: {e}"))?;
        if json.len() as u64 > MAX_MANIFEST {
            return Err(format!("{source}: manifest exceeds 64 KiB"));
        }
        drop(archive);
        let manifest: serde_json::Value = serde_json::from_slice(&json)
            .map_err(|e| format!("{source}: manifest.json: {e}"))?;
        let root = manifest
            .as_object()
            .ok_or_else(|| format!("{source}: manifest.json must be an object"))?;
        let format_version = root
            .get("format_version")
            .and_then(|v| v.as_u64())
            .ok_or_else(|| format!("{source}: missing format_version"))?;
        if format_version != 1 && format_version != 2 {
            return Err(format!(
                "{source}: unsupported manifest format_version {format_version}"
            ));
        }
        let header = root
            .get("header")
            .and_then(|v| v.as_object())
            .ok_or_else(|| format!("{source}: missing header"))?;
        let raw_id = header
            .get("uuid")
            .and_then(|v| v.as_str())
            .ok_or_else(|| format!("{source}: missing header UUID"))?;
        let uuid = parse_uuid_str(raw_id)
            .ok_or_else(|| format!("{source}: invalid header UUID"))?;
        let id = uuid_to_string(&uuid);
        if uuid == [0; 16] || !raw_id.eq_ignore_ascii_case(&id) {
            return Err(format!("{source}: invalid header UUID"));
        }
        let version_triple = header
            .get("version")
            .and_then(parse_version_value)
            .ok_or_else(|| {
                format!(
                    "{source}: expected header.version [major, minor, patch]"
                )
            })?;
        if let Some(v) = header.get("min_engine_version") {
            if parse_version_value(v).is_none() {
                return Err(format!(
                    "{source}: expected header.min_engine_version [major, minor, patch]"
                ));
            }
        }
        let version = format!(
            "{}.{}.{}",
            version_triple[0], version_triple[1], version_triple[2]
        );
        let modules = root
            .get("modules")
            .and_then(|v| v.as_array())
            .ok_or_else(|| format!("{source}: missing modules"))?;
        if modules.is_empty() {
            return Err(format!("{source}: missing modules"));
        }
        for module in modules {
            let obj = module
                .as_object()
                .ok_or_else(|| format!("{source}: invalid module"))?;
            if obj.get("type").and_then(|v| v.as_str())
                != Some("resources")
            {
                return Err(format!(
                    "{source}: only resource modules can be served"
                ));
            }
            let raw_module = obj
                .get("uuid")
                .and_then(|v| v.as_str())
                .ok_or_else(|| format!("{source}: module missing uuid"))?;
            let module_uuid = parse_uuid_str(raw_module)
                .ok_or_else(|| format!("{source}: invalid module uuid"))?;
            if module_uuid == [0; 16]
                || !raw_module
                    .eq_ignore_ascii_case(&uuid_to_string(&module_uuid))
            {
                return Err(format!("{source}: invalid module uuid"));
            }
            if !obj
                .get("version")
                .map_or(false, |v| parse_version_value(v).is_some())
            {
                return Err(format!(
                    "{source}: expected module.version [major, minor, patch]"
                ));
            }
        }
        let mut dependencies = Vec::new();
        if let Some(dep_value) = root.get("dependencies") {
            let deps = dep_value.as_array().ok_or_else(|| {
                format!("{source}: dependencies must be an array")
            })?;
            if deps.len() > MAX_PACKS {
                return Err(format!("{source}: too many dependencies"));
            }
            for dep in deps {
                let obj = dep.as_object().ok_or_else(|| {
                    format!("{source}: dependency must be an object")
                })?;
                let raw_dep = obj
                    .get("uuid")
                    .and_then(|v| v.as_str())
                    .ok_or_else(|| {
                        format!("{source}: dependency missing uuid")
                    })?;
                let dep_uuid = parse_uuid_str(raw_dep)
                    .ok_or_else(|| format!("{source}: invalid dependency uuid"))?;
                if dep_uuid == [0; 16]
                    || !raw_dep
                        .eq_ignore_ascii_case(&uuid_to_string(&dep_uuid))
                {
                    return Err(format!(
                        "{source}: invalid dependency uuid"
                    ));
                }
                let dep_version = match obj.get("version") {
                    None | Some(serde_json::Value::Null) => None,
                    Some(serde_json::Value::String(s)) => Some(
                        parse_version_str(s).ok_or_else(|| {
                            format!(
                                "{source}: expected dependency.version [major, minor, patch]"
                            )
                        })?,
                    ),
                    Some(v) => Some(
                        parse_version_value(v).ok_or_else(|| {
                            format!(
                                "{source}: expected dependency.version [major, minor, patch]"
                            )
                        })?,
                    ),
                };
                dependencies.push(Dependency {
                    uuid: dep_uuid,
                    version: dep_version,
                });
            }
        }
        let mut conflicts = Vec::new();
        if let Some(conflict_value) = root.get("conflicts") {
            let list = conflict_value.as_array().ok_or_else(|| {
                format!("{source}: conflicts must be an array")
            })?;
            if list.len() > MAX_PACKS {
                return Err(format!("{source}: too many conflicts"));
            }
            for item in list {
                let raw = item.as_str().ok_or_else(|| {
                    format!(
                        "{source}: conflicts entries must be UUID strings"
                    )
                })?;
                let conflict_uuid = parse_uuid_str(raw).ok_or_else(|| {
                    format!("{source}: invalid conflicts uuid")
                })?;
                if conflict_uuid == [0; 16]
                    || !raw
                        .eq_ignore_ascii_case(&uuid_to_string(&conflict_uuid))
                {
                    return Err(format!(
                        "{source}: invalid conflicts uuid"
                    ));
                }
                conflicts.push(conflict_uuid);
            }
        }
        Ok(Self {
            id,
            uuid,
            version,
            version_triple,
            hash: Sha256::digest(&bytes).into(),
            bytes,
            required,
            dependencies,
            conflicts,
            source: source.to_string(),
        })
    }
}

fn parse_version_value(v: &serde_json::Value) -> Option<[u32; 3]> {
    serde_json::from_value::<[u32; 3]>(v.clone()).ok()
}

fn parse_version_str(s: &str) -> Option<[u32; 3]> {
    let mut parts = s.split('.');
    let a = parts.next()?.parse::<u32>().ok()?;
    let b = parts.next()?.parse::<u32>().ok()?;
    let c = parts.next()?.parse::<u32>().ok()?;
    if parts.next().is_some() {
        return None;
    }
    Some([a, b, c])
}

fn validate_pack_rel(rel: &str) -> Result<(), String> {
    if rel.is_empty()
        || rel.len() > 512
        || rel.contains('\0')
        || rel.contains('\\')
        || rel.starts_with('/')
        || !rel.to_ascii_lowercase().ends_with(".mcpack")
    {
        return Err(format!("invalid pack file path {rel:?}"));
    }
    for seg in rel.split('/') {
        if seg.is_empty() || seg == "." || seg == ".." {
            return Err(format!("invalid pack file path {rel:?}"));
        }
    }
    Ok(())
}

fn safe_pack_path(rp: &Path, rel: &str) -> Result<PathBuf, String> {
    validate_pack_rel(rel)?;
    let mut cur = rp.to_path_buf();
    let segments: Vec<&str> = rel.split('/').collect();
    for (i, seg) in segments.iter().enumerate() {
        cur.push(seg);
        let meta = std::fs::symlink_metadata(&cur).map_err(|e| {
            format!("{rel}: {e}")
        })?;
        if meta.file_type().is_symlink() {
            return Err(format!(
                "{rel}: path contains a symlink"
            ));
        }
        if i + 1 < segments.len() && !meta.is_dir() {
            return Err(format!("{rel}: parent is not a directory"));
        }
    }
    Ok(cur)
}

fn discover_served(rp: &Path) -> Result<Vec<PackEntry>, String> {
    let served = rp.join("served");
    match std::fs::symlink_metadata(&served) {
        Ok(meta) => {
            if meta.file_type().is_symlink() || !meta.is_dir() {
                return Err(
                    "resource_packs/served must be a real directory".into()
                );
            }
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return Ok(Vec::new());
        }
        Err(e) => return Err(e.to_string()),
    }
    let mut names = Vec::new();
    for entry in std::fs::read_dir(&served)
        .map_err(|e| format!("resource_packs/served: {e}"))?
    {
        let entry = entry.map_err(|e| e.to_string())?;
        // Only .mcpack files are packs; anything else in the
        // folder (docs, stray files, non-UTF-8 names) is
        // ignored rather than disabling every pack.
        let is_pack = entry
            .file_name()
            .to_str()
            .map(|n| n.to_ascii_lowercase().ends_with(".mcpack"))
            .unwrap_or(false);
        if !is_pack {
            continue;
        }
        let name = entry.file_name().into_string().map_err(|_| {
            "non-UTF-8 pack filename".to_string()
        })?;
        let meta = std::fs::symlink_metadata(entry.path()).map_err(|e| {
            format!("served/{name}: {e}")
        })?;
        if meta.file_type().is_symlink() || !meta.is_file() {
            return Err(format!(
                "served/{name}: expected a regular file without symlinks"
            ));
        }
        names.push(name);
    }
    names.sort_by(|a, b| {
        let a_server = a == "server.mcpack";
        let b_server = b == "server.mcpack";
        b_server.cmp(&a_server).then_with(|| a.cmp(b))
    });
    Ok(names
        .into_iter()
        .map(|name| PackEntry {
            file: format!("served/{name}"),
            required: false,
        })
        .collect())
}

fn load_packs_json(path: &Path) -> Result<Vec<PackEntry>, String> {
    let mut raw = Vec::new();
    std::fs::File::open(path)
        .and_then(|f| f.take(MAX_PACKS_JSON + 1).read_to_end(&mut raw))
        .map_err(|e| format!("packs.json: {e}"))?;
    if raw.len() as u64 > MAX_PACKS_JSON {
        return Err("packs.json exceeds 64 KiB".into());
    }
    let value: serde_json::Value = serde_json::from_slice(&raw)
        .map_err(|e| format!("packs.json: {e}"))?;
    let obj = value
        .as_object()
        .ok_or_else(|| "packs.json: expected an object".to_string())?;
    for key in obj.keys() {
        if key != "packs" {
            return Err(format!("packs.json: unknown key {key:?}"));
        }
    }
    let list = obj
        .get("packs")
        .and_then(|v| v.as_array())
        .ok_or_else(|| "packs.json: missing packs array".to_string())?;
    if list.len() > MAX_PACKS {
        return Err("packs.json: too many packs".into());
    }
    let mut entries = Vec::with_capacity(list.len());
    for item in list {
        let (file, required) = match item {
            serde_json::Value::String(s) => (s.clone(), false),
            serde_json::Value::Object(map) => {
                for key in map.keys() {
                    if key != "file" && key != "required" {
                        return Err(format!(
                            "packs.json: unknown pack key {key:?}"
                        ));
                    }
                }
                let file = map
                    .get("file")
                    .and_then(|v| v.as_str())
                    .ok_or_else(|| {
                        "packs.json: pack missing file string".to_string()
                    })?
                    .to_string();
                let required = match map.get("required") {
                    None => false,
                    Some(v) => v.as_bool().ok_or_else(|| {
                        "packs.json: required must be true|false".to_string()
                    })?,
                };
                (file, required)
            }
            _ => {
                return Err(
                    "packs.json: packs entries must be objects or strings"
                        .into(),
                )
            }
        };
        validate_pack_rel(&file)
            .map_err(|e| format!("packs.json: {e}"))?;
        entries.push(PackEntry { file, required });
    }
    Ok(entries)
}

fn resolve_order(
    packs: Vec<ResourcePack>,
) -> Result<Vec<ResourcePack>, String> {
    let n = packs.len();
    let mut by_uuid: HashMap<[u8; 16], usize> = HashMap::new();
    for (i, pack) in packs.iter().enumerate() {
        by_uuid.insert(pack.uuid, i);
    }
    for (i, pack) in packs.iter().enumerate() {
        for conflict in &pack.conflicts {
            if let Some(&j) = by_uuid.get(conflict) {
                if i == j {
                    return Err(format!(
                        "resource pack {} conflicts with itself",
                        pack.id
                    ));
                }
                return Err(format!(
                    "resource pack {} conflicts with {}",
                    pack.id, packs[j].id
                ));
            }
        }
        for dep in &pack.dependencies {
            let Some(&j) = by_uuid.get(&dep.uuid) else {
                return Err(format!(
                    "resource pack {} depends on missing pack {}",
                    pack.id,
                    uuid_to_string(&dep.uuid)
                ));
            };
            if i == j {
                return Err(format!(
                    "resource pack dependency cycle involving {}",
                    pack.id
                ));
            }
            if let Some(want) = dep.version {
                let got = packs[j].version_triple;
                if want != got {
                    return Err(format!(
                        "resource pack {} requires {} version {}.{}.{}, found {}",
                        pack.id,
                        packs[j].id,
                        want[0],
                        want[1],
                        want[2],
                        packs[j].version
                    ));
                }
            }
        }
    }
    // Stack order is top-first: index 0 overrides everything
    // below it. A dependent pack must therefore sit above the
    // packs it depends on, so place packs from the top down:
    // a pack is ready once every pack depending on it is
    // placed. Unrelated packs keep their listed order (first
    // listed = highest priority, as in packs.json).
    let mut dependents: Vec<Vec<usize>> = vec![Vec::new(); n];
    for (i, pack) in packs.iter().enumerate() {
        for dep in &pack.dependencies {
            dependents[by_uuid[&dep.uuid]].push(i);
        }
    }
    let mut placed = vec![false; n];
    let mut order = Vec::with_capacity(n);
    for _ in 0..n {
        let mut chosen = None;
        for i in 0..n {
            if placed[i] {
                continue;
            }
            let ready = dependents[i].iter().all(|&j| placed[j]);
            if ready {
                chosen = Some(i);
                break;
            }
        }
        match chosen {
            Some(i) => {
                placed[i] = true;
                order.push(i);
            }
            None => {
                let stuck = (0..n)
                    .find(|i| !placed[*i])
                    .map(|i| packs[i].id.clone())
                    .unwrap_or_default();
                return Err(format!(
                    "resource pack dependency cycle involving {stuck}"
                ));
            }
        }
    }
    let mut slots: Vec<Option<ResourcePack>> =
        packs.into_iter().map(Some).collect();
    let mut resolved = Vec::with_capacity(n);
    for i in order {
        let Some(pack) = slots[i].take() else {
            return Err("resource pack order resolution failed".into());
        };
        resolved.push(pack);
    }
    Ok(resolved)
}

/// Parse a ResourcePackClientResponse payload (after the packet id) in
/// the client's protocol shape. Returns `None` for malformed payloads;
/// status is mapped to the classic 1..=4 values for every protocol.
pub(crate) fn parse_client_response(
    protocol: u32,
    payload: &[u8],
) -> Option<ClientResponse> {
    let mut r = Reader::new(payload);
    if protocol >= 2168 {
        // From 2168 the response is a oneOf whose discriminator
        // is the enum as a string ("Cancel", "Downloading",
        // "DownloadingFinished", "ResourcePackStackFinished");
        // only Downloading carries a following array<string> of
        // pack ids. The legacy numeric shape is still accepted
        // as a fallback: its first byte (1..=4) cannot be a
        // discriminator string length (6/11/19/25).
        if matches!(payload.first(), Some(1..=4)) {
            return parse_legacy_response(payload);
        }
        let name = r.string_bounded(32)?;
        let status: u8 = match name.as_str() {
            "Cancel" => STATUS_REFUSED,
            "Downloading" => STATUS_SEND_PACKS,
            "DownloadingFinished" => STATUS_HAVE_ALL,
            "ResourcePackStackFinished" => STATUS_COMPLETED,
            _ => return None,
        };
        let mut packs = Vec::new();
        if status == STATUS_SEND_PACKS {
            let count = r.varuint()?;
            if count == 0 || count > MAX_PACKS as u64 {
                return None;
            }
            packs.reserve(count as usize);
            for _ in 0..count {
                packs.push(r.string_bounded(MAX_PACK_NAME)?);
            }
        }
        if r.remaining() != 0 {
            return None;
        }
        Some(ClientResponse { status, packs })
    } else {
        parse_legacy_response(payload)
    }
}

fn parse_legacy_response(payload: &[u8]) -> Option<ClientResponse> {
    let mut r = Reader::new(payload);
    let status = r.u8()?;
    if !(STATUS_REFUSED..=STATUS_COMPLETED).contains(&status) {
        return None;
    }
    let count = r.le16()? as usize;
    if count > MAX_PACKS {
        return None;
    }
    if status != STATUS_SEND_PACKS {
        if count != 0 || r.remaining() != 0 {
            return None;
        }
        return Some(ClientResponse {
            status,
            packs: Vec::new(),
        });
    }
    if count == 0 {
        return None;
    }
    let mut packs = Vec::with_capacity(count);
    for _ in 0..count {
        packs.push(r.string_bounded(MAX_PACK_NAME)?);
    }
    if r.remaining() != 0 {
        return None;
    }
    Some(ClientResponse { status, packs })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write as _;
    use std::sync::atomic::{AtomicUsize, Ordering};

    const PACK_A: &str = "11111111-1111-1111-1111-111111111111";
    const PACK_B: &str = "22222222-2222-2222-2222-222222222222";
    const PACK_C: &str = "33333333-3333-3333-3333-333333333333";
    const MOD_A: &str = "aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa";
    const MOD_B: &str = "bbbbbbbb-bbbb-bbbb-bbbb-bbbbbbbbbbbb";
    const MOD_C: &str = "cccccccc-cccc-cccc-cccc-cccccccccccc";

    static NEXT_DIR: AtomicUsize = AtomicUsize::new(0);

    struct TempDir(PathBuf);

    impl TempDir {
        fn new(tag: &str) -> Self {
            let n = NEXT_DIR.fetch_add(1, Ordering::Relaxed);
            let path = std::env::temp_dir().join(format!(
                "velors-rp-{tag}-{}-{n}",
                std::process::id()
            ));
            let _ = std::fs::remove_dir_all(&path);
            std::fs::create_dir_all(&path).unwrap();
            Self(path)
        }

        fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn manifest(
        uuid: &str,
        version: [u32; 3],
        module_uuid: &str,
        deps: serde_json::Value,
        conflicts: serde_json::Value,
    ) -> serde_json::Value {
        let mut m = serde_json::json!({
            "format_version": 2,
            "header": {
                "name": "Test",
                "description": "Test pack",
                "uuid": uuid,
                "version": version
            },
            "modules": [{
                "uuid": module_uuid,
                "type": "resources",
                "version": version
            }]
        });
        if !deps.is_null() {
            m["dependencies"] = deps;
        }
        if !conflicts.is_null() {
            m["conflicts"] = conflicts;
        }
        m
    }

    fn zip_with(
        manifest: &serde_json::Value,
        extra: &[(&str, &[u8])],
    ) -> Vec<u8> {
        let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
        let options = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Stored);
        zip.start_file("manifest.json", options).unwrap();
        zip.write_all(manifest.to_string().as_bytes()).unwrap();
        for (name, data) in extra {
            zip.start_file(*name, options).unwrap();
            zip.write_all(data).unwrap();
        }
        zip.finish().unwrap().into_inner()
    }

    fn pack_bytes(
        uuid: &str,
        version: [u32; 3],
        module_uuid: &str,
    ) -> Vec<u8> {
        zip_with(
            &manifest(
                uuid,
                version,
                module_uuid,
                serde_json::Value::Null,
                serde_json::Value::Null,
            ),
            &[("texts/test.lang", &[b'x'; 40_000])],
        )
    }

    fn write_rel(root: &Path, rel: &str, bytes: &[u8]) {
        let path = root.join("resource_packs").join(rel);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).unwrap();
        }
        std::fs::write(path, bytes).unwrap();
    }

    fn write_packs_json(root: &Path, value: serde_json::Value) {
        let dir = root.join("resource_packs");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("packs.json"),
            value.to_string().as_bytes(),
        )
        .unwrap();
    }

    fn load(root: &Path, forced: bool) -> Result<Option<ResourcePackManager>, String> {
        ResourcePackManager::load(root, forced)
    }

    fn send_packs_payload(protocol: u32, names: &[&str]) -> Vec<u8> {
        let mut w = Writer::new();
        if protocol >= 2168 {
            w.string("Downloading");
            w.varuint(names.len() as u64);
            for name in names {
                w.string(name);
            }
        } else {
            w.u8(2);
            w.le16(names.len() as u16);
            for name in names {
                w.string(name);
            }
        }
        w.finish()
    }

    fn simple_status_payload(protocol: u32, legacy_status: u8) -> Vec<u8> {
        let mut w = Writer::new();
        if protocol >= 2168 {
            let name = match legacy_status {
                1 => "Cancel",
                3 => "DownloadingFinished",
                4 => "ResourcePackStackFinished",
                _ => panic!("test helper status"),
            };
            w.string(name);
        } else {
            w.u8(legacy_status);
            w.le16(0);
        }
        w.finish()
    }

    fn chunk_payload(name: &str, index: u32) -> Vec<u8> {
        let mut w = Writer::new();
        w.string(name).le32(index);
        w.finish()
    }

    #[test]
    fn single_legacy_pack_preserves_native_wire_and_flow() {
        let dir = TempDir::new("single");
        let bytes = pack_bytes(PACK_A, [1, 2, 3], MOD_A);
        write_rel(dir.path(), "served/server.mcpack", &bytes);
        let mgr = load(dir.path(), false).unwrap().expect("pack loads");
        assert_eq!(mgr.pack_count(), 1);
        assert!(!mgr.forced());
        assert_eq!(mgr.event_pack_id().as_deref(), Some(PACK_A));

        // Byte-identical legacy native ResourcePacksInfo.
        let uuid = parse_uuid_str(PACK_A).unwrap();
        let mut old_info = Writer::new();
        old_info.packet(PK_RESOURCE_PACKS_INFO);
        old_info.bool(false).bool(false).bool(false);
        old_info.bytes(&[0; 16]).string("").le16(1);
        old_info
            .uuid(&uuid)
            .string("1.2.3")
            .le64(bytes.len() as u64);
        old_info
            .string("")
            .string("")
            .string("")
            .bool(false)
            .bool(false)
            .bool(false)
            .string("");
        assert_eq!(mgr.info_packet(766), old_info.finish());

        // SEND_PACKS -> DataInfo named uuid_version, the shape
        // clients use in download/chunk requests.
        let mut state = Transfer::offered();
        let pack_name = format!("{PACK_A}_1.2.3");
        let resp = parse_client_response(
            766,
            &send_packs_payload(766, &[pack_name.as_str()]),
        )
        .unwrap();
        let Outcome::Send(packets) = mgr.response(&mut state, &resp, 766)
        else {
            panic!("expected DataInfo");
        };
        assert_eq!(packets.len(), 1);
        let data = &packets[0];
        assert_eq!(data[0], 0x52);
        let mut r = Reader::new(&data[1..]);
        assert_eq!(r.string().as_deref(), Some(pack_name.as_str()));
        assert_eq!(r.le32(), Some(32 * 1024));
        let count = r.le32().unwrap();
        assert_eq!(count, bytes.len().div_ceil(32 * 1024) as u32);
        assert_eq!(r.le64(), Some(bytes.len() as u64));
        assert_eq!(r.bytes32().unwrap(), &Sha256::digest(&bytes)[..]);
        assert_eq!(r.bool(), Some(false));
        assert_eq!(r.u8(), Some(6));
        assert_eq!(r.remaining(), 0);

        // Out-of-order and unknown requests are ignored.
        assert!(matches!(
            mgr.chunk(&mut state, &chunk_payload(&pack_name, 1)),
            Outcome::Ignore
        ));
        assert!(matches!(
            mgr.chunk(&mut state, &chunk_payload("unknown", 0)),
            Outcome::Ignore
        ));

        let mut assembled = Vec::new();
        for index in 0..count {
            let Outcome::Send(chunks) = mgr.chunk(
                &mut state,
                &chunk_payload(&pack_name, index),
            ) else {
                panic!("expected chunk {index}");
            };
            assert_eq!(chunks.len(), 1);
            assert_eq!(chunks[0][0], 0x53);
            let mut cr = Reader::new(&chunks[0][1..]);
            assert_eq!(cr.string().as_deref(), Some(pack_name.as_str()));
            assert_eq!(cr.le32(), Some(index));
            assert_eq!(
                cr.le64(),
                Some((index as usize * 32 * 1024) as u64)
            );
            let part = cr.bytes32_bounded(32 * 1024).unwrap();
            assembled.extend_from_slice(part);
            assert_eq!(cr.remaining(), 0);
        }
        assert_eq!(assembled, bytes);
        // Duplicate after completion is ignored.
        assert!(matches!(
            mgr.chunk(&mut state, &chunk_payload(&pack_name, 1)),
            Outcome::Ignore
        ));

        // HAVE_ALL -> legacy native stack bytes.
        let have_all = parse_client_response(
            766,
            &simple_status_payload(766, 3),
        )
        .unwrap();
        let Outcome::Send(stack) = mgr.response(&mut state, &have_all, 766)
        else {
            panic!("expected stack");
        };
        let mut old_stack = Writer::new();
        old_stack.packet(PK_RESOURCE_PACK_STACK);
        old_stack.bool(false).varuint(0).varuint(1);
        old_stack
            .string(PACK_A)
            .string("1.2.3")
            .string("");
        old_stack.string(crate::config::MINECRAFT_VERSION);
        old_stack
            .bytes(&crate::packets::experiments_bytes())
            .bool(false);
        assert_eq!(stack[0], old_stack.finish());

        let done = parse_client_response(
            766,
            &simple_status_payload(766, 4),
        )
        .unwrap();
        assert!(matches!(
            mgr.response(&mut state, &done, 766),
            Outcome::Complete
        ));
        assert!(matches!(
            mgr.response(&mut state, &done, 766),
            Outcome::Ignore
        ));
    }

    #[test]
    fn manifest_validation_rejects_bad_fields() {
        let cases: Vec<(&str, serde_json::Value)> = vec![
            (
                "missing format_version",
                {
                    let mut m = manifest(
                        PACK_A, [1, 0, 0], MOD_A,
                        serde_json::Value::Null,
                        serde_json::Value::Null,
                    );
                    m.as_object_mut().unwrap().remove("format_version");
                    m
                },
            ),
            (
                "unsupported format_version",
                {
                    let mut m = manifest(
                        PACK_A, [1, 0, 0], MOD_A,
                        serde_json::Value::Null,
                        serde_json::Value::Null,
                    );
                    m["format_version"] = serde_json::json!(3);
                    m
                },
            ),
            (
                "zero header uuid",
                manifest(
                    "00000000-0000-0000-0000-000000000000",
                    [1, 0, 0],
                    MOD_A,
                    serde_json::Value::Null,
                    serde_json::Value::Null,
                ),
            ),
            (
                "bad header uuid",
                manifest(
                    "not-a-uuid", [1, 0, 0], MOD_A,
                    serde_json::Value::Null,
                    serde_json::Value::Null,
                ),
            ),
            (
                "bad header version",
                {
                    let mut m = manifest(
                        PACK_A, [1, 0, 0], MOD_A,
                        serde_json::Value::Null,
                        serde_json::Value::Null,
                    );
                    m["header"]["version"] =
                        serde_json::json!([1, 0]);
                    m
                },
            ),
            (
                "bad min_engine_version",
                {
                    let mut m = manifest(
                        PACK_A, [1, 0, 0], MOD_A,
                        serde_json::Value::Null,
                        serde_json::Value::Null,
                    );
                    m["header"]["min_engine_version"] =
                        serde_json::json!([1, "x"]);
                    m
                },
            ),
            (
                "non-resource module",
                serde_json::json!({
                    "format_version": 2,
                    "header": {
                        "uuid": PACK_A, "version": [1, 0, 0]
                    },
                    "modules": [{
                        "uuid": MOD_A, "type": "data",
                        "version": [1, 0, 0]
                    }]
                }),
            ),
            (
                "missing module uuid",
                serde_json::json!({
                    "format_version": 2,
                    "header": {
                        "uuid": PACK_A, "version": [1, 0, 0]
                    },
                    "modules": [{
                        "type": "resources", "version": [1, 0, 0]
                    }]
                }),
            ),
            (
                "bad dependency uuid",
                manifest(
                    PACK_A, [1, 0, 0], MOD_A,
                    serde_json::json!([{"uuid": "bad"}]),
                    serde_json::Value::Null,
                ),
            ),
            (
                "bad conflicts entry",
                manifest(
                    PACK_A, [1, 0, 0], MOD_A,
                    serde_json::Value::Null,
                    serde_json::json!([123]),
                ),
            ),
        ];
        for (name, manifest) in cases {
            let dir = TempDir::new("bad-manifest");
            let bytes = zip_with(&manifest, &[]);
            write_rel(dir.path(), "served/server.mcpack", &bytes);
            assert!(load(dir.path(), false).is_err(), "{name}");
        }

        // Missing manifest.json / corrupt archive.
        let dir = TempDir::new("no-manifest");
        let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
        let opts = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Stored);
        zip.start_file("texts/a.lang", opts).unwrap();
        zip.write_all(b"hi").unwrap();
        let bytes = zip.finish().unwrap().into_inner();
        write_rel(dir.path(), "served/server.mcpack", &bytes);
        assert!(load(dir.path(), false)
            .unwrap_err()
            .contains("manifest.json"));

        let dir2 = TempDir::new("corrupt");
        write_rel(dir2.path(), "served/server.mcpack", b"not a zip");
        assert!(load(dir2.path(), false).is_err());
    }

    #[test]
    fn hostile_archives_and_symlinks_rejected() {
        for (name, manifest, extra) in [
            (
                "traversal",
                manifest(
                    PACK_A, [1, 0, 0], MOD_A,
                    serde_json::Value::Null,
                    serde_json::Value::Null,
                ),
                vec![("../evil.txt", &b"x"[..])],
            ),
            (
                "backslash",
                manifest(
                    PACK_A, [1, 0, 0], MOD_A,
                    serde_json::Value::Null,
                    serde_json::Value::Null,
                ),
                vec![("dir\\evil.txt", &b"x"[..])],
            ),
            (
                "absolute",
                manifest(
                    PACK_A, [1, 0, 0], MOD_A,
                    serde_json::Value::Null,
                    serde_json::Value::Null,
                ),
                vec![("/abs.txt", &b"x"[..])],
            ),
        ] {
            let dir = TempDir::new(name);
            let bytes = zip_with(&manifest, &extra);
            write_rel(dir.path(), "served/server.mcpack", &bytes);
            assert!(
                load(dir.path(), false).is_err(),
                "hostile archive accepted: {name}"
            );
        }

        // Oversized manifest is rejected before parsing.
        let dir = TempDir::new("big-manifest");
        let big = serde_json::json!({ "pad": "x".repeat(70 * 1024) });
        let bytes = zip_with(&big, &[]);
        write_rel(dir.path(), "served/server.mcpack", &bytes);
        assert!(load(dir.path(), false)
            .unwrap_err()
            .contains("manifest"));

        // A symlinked pack file is rejected.
        #[cfg(unix)]
        {
            use std::os::unix::fs::symlink;
            let dir = TempDir::new("symlink");
            let real = dir.path().join("real.mcpack");
            let bytes = pack_bytes(PACK_A, [1, 0, 0], MOD_A);
            std::fs::write(&real, &bytes).unwrap();
            let dir2 = dir.path().join("resource_packs/served");
            std::fs::create_dir_all(&dir2).unwrap();
            symlink(&real, dir2.join("server.mcpack")).unwrap();
            assert!(load(dir.path(), false).is_err());
        }
    }

    #[test]
    fn multi_pack_discovery_order_and_json_required() {
        let dir = TempDir::new("discover");
        write_rel(
            dir.path(),
            "served/server.mcpack",
            &pack_bytes(PACK_A, [1, 0, 0], MOD_A),
        );
        write_rel(
            dir.path(),
            "served/b.mcpack",
            &pack_bytes(PACK_B, [1, 0, 0], MOD_B),
        );
        write_rel(
            dir.path(),
            "served/a.mcpack",
            &pack_bytes(PACK_C, [1, 0, 0], MOD_C),
        );
        std::fs::write(
            dir.path().join("resource_packs/served/README.md"),
            b"docs",
        )
        .unwrap();
        let mgr = load(dir.path(), false).unwrap().unwrap();
        assert_eq!(mgr.pack_count(), 3);
        assert!(!mgr.forced());
        assert_eq!(mgr.event_pack_id(), None);
        let stack = mgr.stack_packet(766);
        let pos_a = stack
            .windows(PACK_A.len())
            .position(|w| w == PACK_A.as_bytes())
            .unwrap();
        let pos_c = stack
            .windows(PACK_C.len())
            .position(|w| w == PACK_C.as_bytes())
            .unwrap();
        let pos_b = stack
            .windows(PACK_B.len())
            .position(|w| w == PACK_B.as_bytes())
            .unwrap();
        assert!(pos_a < pos_c && pos_c < pos_b);

        // Explicit packs.json controls order/required.
        let dir2 = TempDir::new("json");
        write_rel(
            dir2.path(),
            "packs/base.mcpack",
            &pack_bytes(PACK_A, [1, 0, 0], MOD_A),
        );
        write_rel(
            dir2.path(),
            "packs/top.mcpack",
            &pack_bytes(PACK_B, [1, 0, 0], MOD_B),
        );
        write_packs_json(
            dir2.path(),
            serde_json::json!({
                "packs": [
                    {"file": "packs/top.mcpack", "required": true},
                    {"file": "packs/base.mcpack"}
                ]
            }),
        );
        let mgr = load(dir2.path(), false).unwrap().unwrap();
        assert!(mgr.forced());

        // texturepack-required also forces acceptance.
        let mgr = load(dir2.path(), true).unwrap().unwrap();
        assert!(mgr.forced());
    }

    #[test]
    fn dependencies_order_cycles_conflicts_and_duplicates() {
        let a = pack_bytes(PACK_A, [1, 2, 3], MOD_A);
        let dep = manifest(
            PACK_B,
            [2, 0, 0],
            MOD_B,
            serde_json::json!([{
                "uuid": PACK_A,
                "version": [1, 2, 3]
            }]),
            serde_json::Value::Null,
        );
        let b = zip_with(&dep, &[]);

        // B depends on A, so B sits above A in the stack
        // (first entry is the top / highest priority).
        let dir = TempDir::new("deps");
        write_rel(dir.path(), "packs/a.mcpack", &a);
        write_rel(dir.path(), "packs/b.mcpack", &b);
        write_packs_json(
            dir.path(),
            serde_json::json!({"packs": [
                {"file": "packs/b.mcpack"},
                {"file": "packs/a.mcpack"}
            ]}),
        );
        let mgr = load(dir.path(), false).unwrap().unwrap();
        let stack = mgr.stack_packet(766);
        assert!(
            stack
                .windows(PACK_B.len())
                .position(|w| w == PACK_B.as_bytes())
                < stack
                    .windows(PACK_A.len())
                    .position(|w| w == PACK_A.as_bytes())
        );

        // Missing dependency.
        let dir = TempDir::new("missing-dep");
        write_rel(dir.path(), "served/server.mcpack", &b);
        assert!(load(dir.path(), false)
            .unwrap_err()
            .contains("missing pack"));

        // Wrong dependency version.
        let bad_ver = zip_with(
            &manifest(
                PACK_B,
                [2, 0, 0],
                MOD_B,
                serde_json::json!([{
                    "uuid": PACK_A, "version": [9, 9, 9]
                }]),
                serde_json::Value::Null,
            ),
            &[],
        );
        let dir = TempDir::new("bad-dep-version");
        write_rel(dir.path(), "served/server.mcpack", &a);
        write_rel(dir.path(), "served/other.mcpack", &bad_ver);
        assert!(load(dir.path(), false)
            .unwrap_err()
            .contains("requires"));

        // Two-pack dependency cycle.
        let cycle_a = zip_with(
            &manifest(
                PACK_A,
                [1, 0, 0],
                MOD_A,
                serde_json::json!([{"uuid": PACK_B}]),
                serde_json::Value::Null,
            ),
            &[],
        );
        let cycle_b = zip_with(
            &manifest(
                PACK_B,
                [1, 0, 0],
                MOD_B,
                serde_json::json!([{"uuid": PACK_A}]),
                serde_json::Value::Null,
            ),
            &[],
        );
        let dir = TempDir::new("cycle");
        write_rel(dir.path(), "served/server.mcpack", &cycle_a);
        write_rel(dir.path(), "served/other.mcpack", &cycle_b);
        assert!(load(dir.path(), false)
            .unwrap_err()
            .contains("cycle"));

        // Declared conflict against a loaded pack fails closed.
        let conflict_a = zip_with(
            &manifest(
                PACK_A,
                [1, 0, 0],
                MOD_A,
                serde_json::Value::Null,
                serde_json::json!([PACK_B]),
            ),
            &[],
        );
        let dir = TempDir::new("conflict");
        write_rel(dir.path(), "served/server.mcpack", &conflict_a);
        write_rel(dir.path(), "served/other.mcpack", &b);
        assert!(load(dir.path(), false)
            .unwrap_err()
            .contains("conflicts"));

        // Duplicate pack UUID.
        let dir = TempDir::new("dup-uuid");
        write_rel(dir.path(), "served/server.mcpack", &a);
        write_rel(dir.path(), "served/copy.mcpack", &a);
        assert!(load(dir.path(), false)
            .unwrap_err()
            .contains("duplicate pack UUID"));
    }

    #[test]
    fn packs_json_rejects_unsafe_entries() {
        let cases = vec![
            serde_json::json!({"packs": [{"file": "../outside.mcpack"}]}),
            serde_json::json!({"packs": [{"file": "/abs.mcpack"}]}),
            serde_json::json!({"packs": [{"file": "a\\b.mcpack"}]}),
            serde_json::json!({"packs": [{"file": "pack.zip"}]}),
            serde_json::json!({"packs": [{"file": "a.mcpack", "required": "yes"}]}),
            serde_json::json!({"packs": [{"file": "a.mcpack", "extra": 1}]}),
            serde_json::json!({"packs": [], "unknown": true}),
            serde_json::json!({"packs": "nope"}),
        ];
        for (i, value) in cases.into_iter().enumerate() {
            let dir = TempDir::new(&format!("badjson-{i}"));
            write_packs_json(dir.path(), value);
            assert!(load(dir.path(), false).is_err(), "case {i}");
        }
    }

    #[test]
    fn multi_pack_response_state_machine_all_statuses() {
        let dir = TempDir::new("flow");
        let a = pack_bytes(PACK_A, [1, 0, 0], MOD_A);
        let b = pack_bytes(PACK_B, [2, 0, 0], MOD_B);
        write_rel(dir.path(), "served/server.mcpack", &a);
        write_rel(dir.path(), "served/extra.mcpack", &b);
        let mgr = load(dir.path(), false).unwrap().unwrap();

        // Empty/unknown/wrong-version/duplicate SEND_PACKS ignored.
        let mut state = Transfer::offered();
        for names in [
            vec![],
            vec!["unknown_1.0.0"],
            vec!["11111111-1111-1111-1111-111111111111_9.9.9"],
            vec![
                "11111111-1111-1111-1111-111111111111_1.0.0",
                "11111111-1111-1111-1111-111111111111_1.0.0",
            ],
        ] {
            let payload = match send_packs_payload(766, &names) {
                _ if names.is_empty() => {
                    let mut w = Writer::new();
                    w.u8(2).le16(0);
                    w.finish()
                }
                _ => send_packs_payload(766, &names),
            };
            if let Some(resp) = parse_client_response(766, &payload) {
                assert!(matches!(
                    mgr.response(&mut state, &resp, 766),
                    Outcome::Ignore
                ));
            }
        }

        let resp = parse_client_response(
            766,
            &send_packs_payload(
                766,
                &[
                    "11111111-1111-1111-1111-111111111111_1.0.0",
                    "22222222-2222-2222-2222-222222222222_2.0.0",
                ],
            ),
        )
        .unwrap();
        let Outcome::Send(first) = mgr.response(&mut state, &resp, 766)
        else {
            panic!("expected first DataInfo");
        };
        assert_eq!(first.len(), 1);
        let mut r = Reader::new(&first[0][1..]);
        assert_eq!(
            r.string().as_deref(),
            Some("11111111-1111-1111-1111-111111111111_1.0.0")
        );

        // Chunk requests for the wrong pack are ignored.
        assert!(matches!(
            mgr.chunk(
                &mut state,
                &chunk_payload(
                    "22222222-2222-2222-2222-222222222222_2.0.0",
                    0
                )
            ),
            Outcome::Ignore
        ));

        let a_count = a.len().div_ceil(32 * 1024) as u32;
        for index in 0..a_count {
            let outcome = mgr.chunk(
                &mut state,
                &chunk_payload(
                    "11111111-1111-1111-1111-111111111111_1.0.0",
                    index,
                ),
            );
            match outcome {
                Outcome::Send(pkts) => {
                    assert_eq!(pkts[0][0], 0x53);
                    if index + 1 == a_count {
                        // Last chunk of A announces B's DataInfo.
                        assert_eq!(pkts.len(), 2);
                        assert_eq!(pkts[1][0], 0x52);
                        let mut br = Reader::new(&pkts[1][1..]);
                        assert_eq!(
                            br.string().as_deref(),
                            Some(
                                "22222222-2222-2222-2222-222222222222_2.0.0"
                            )
                        );
                    } else {
                        assert_eq!(pkts.len(), 1);
                    }
                }
                _ => panic!("expected chunk reply"),
            }
        }
        // Old pack requests now ignored.
        assert!(matches!(
            mgr.chunk(
                &mut state,
                &chunk_payload(
                    "11111111-1111-1111-1111-111111111111_1.0.0",
                    0
                )
            ),
            Outcome::Ignore
        ));
        let b_count = b.len().div_ceil(32 * 1024) as u32;
        for index in 0..b_count {
            assert!(matches!(
                mgr.chunk(
                    &mut state,
                    &chunk_payload(
                        "22222222-2222-2222-2222-222222222222_2.0.0",
                        index,
                    )
                ),
                Outcome::Send(_)
            ));
        }

        let have_all = parse_client_response(
            766,
            &simple_status_payload(766, 3),
        )
        .unwrap();
        let Outcome::Send(stack) = mgr.response(&mut state, &have_all, 766)
        else {
            panic!("expected stack");
        };
        let stack = &stack[0];
        let pos_a = stack
            .windows(PACK_A.len())
            .position(|w| w == PACK_A.as_bytes())
            .unwrap();
        let pos_b = stack
            .windows(PACK_B.len())
            .position(|w| w == PACK_B.as_bytes())
            .unwrap();
        assert!(pos_a < pos_b);
        // Duplicate HAVE_ALL ignored once stacked.
        assert!(matches!(
            mgr.response(&mut state, &have_all, 766),
            Outcome::Ignore
        ));
        let done = parse_client_response(
            766,
            &simple_status_payload(766, 4),
        )
        .unwrap();
        assert!(matches!(
            mgr.response(&mut state, &done, 766),
            Outcome::Complete
        ));

        // Optional refusal sends an empty stack and completes.
        let mut refused = Transfer::offered();
        let no = parse_client_response(
            766,
            &simple_status_payload(766, 1),
        )
        .unwrap();
        let Outcome::Send(pkts) = mgr.response(&mut refused, &no, 766)
        else {
            panic!("expected empty stack");
        };
        assert_eq!(pkts[0], multiprotocol::resource_pack_stack_packet_with(766, false, &[]));
        assert!(matches!(
            mgr.response(&mut refused, &done, 766),
            Outcome::Complete
        ));

        // Forced pack cannot be refused.
        let dir2 = TempDir::new("forced");
        write_rel(dir2.path(), "packs/req.mcpack", &a);
        write_packs_json(
            dir2.path(),
            serde_json::json!({"packs": [
                {"file": "packs/req.mcpack", "required": true}
            ]}),
        );
        let req = load(dir2.path(), false).unwrap().unwrap();
        assert!(req.forced());
        let mut st = Transfer::offered();
        assert!(matches!(
            req.response(&mut st, &no, 766),
            Outcome::Disconnect(_)
        ));
        // Info/stack advertise forced acceptance.
        let info = req.info_packet(766);
        assert_eq!(info[1], 1);
    }

    fn decode_info(
        protocol: u32,
        pkt: &[u8],
    ) -> (bool, Vec<(String, String, u64)>) {
        assert_eq!(pkt[0], PK_RESOURCE_PACKS_INFO as u8);
        let mut r = Reader::new(&pkt[1..]);
        let forced = r.bool().unwrap();
        let _has_addons = r.bool().unwrap();
        let _has_scripts = r.bool().unwrap();
        let mut packs = Vec::new();
        let read_string_entry = |r: &mut Reader<'_>, addon_bool: bool, cdn: bool| {
            let id = r.string().unwrap();
            let version = r.string().unwrap();
            let size = r.le64().unwrap();
            for _ in 0..3 {
                r.string().unwrap();
            }
            r.bool().unwrap(); // scripting
            if addon_bool {
                r.bool().unwrap(); // addon
            }
            r.bool().unwrap(); // raytracing
            if cdn {
                r.string().unwrap();
            }
            (id, version, size)
        };
        let read_uuid_entry = |r: &mut Reader<'_>| {
            let uuid = r.uuid().unwrap();
            let id = uuid_to_string(&uuid);
            let version = r.string().unwrap();
            let size = r.le64().unwrap();
            for _ in 0..3 {
                r.string().unwrap();
            }
            r.bool().unwrap();
            r.bool().unwrap();
            r.bool().unwrap();
            r.string().unwrap();
            (id, version, size)
        };
        match protocol {
            685 | 686 => {
                r.bool().unwrap();
                assert_eq!(r.le16(), Some(0));
                let n = r.le16().unwrap();
                for _ in 0..n {
                    packs.push(read_string_entry(&mut r, false, false));
                }
                assert_eq!(r.varuint(), Some(0));
            }
            712 => {
                r.bool().unwrap();
                assert_eq!(r.le16(), Some(0));
                let n = r.le16().unwrap();
                for _ in 0..n {
                    packs.push(read_string_entry(&mut r, true, false));
                }
                assert_eq!(r.varuint(), Some(0));
            }
            729 => {
                let n = r.le16().unwrap();
                for _ in 0..n {
                    packs.push(read_string_entry(&mut r, true, false));
                }
                assert_eq!(r.varuint(), Some(0));
            }
            748 => {
                let n = r.le16().unwrap();
                for _ in 0..n {
                    packs.push(read_string_entry(&mut r, true, true));
                }
            }
            766 | 776 | 786 | 800 => {
                r.uuid().unwrap();
                r.string().unwrap();
                let n = r.le16().unwrap();
                for _ in 0..n {
                    packs.push(read_uuid_entry(&mut r));
                }
            }
            p if p >= 2168 => {
                r.bool().unwrap();
                r.uuid().unwrap();
                r.string().unwrap();
                let n = r.varuint().unwrap();
                for _ in 0..n {
                    packs.push(read_uuid_entry(&mut r));
                }
            }
            _ => {
                // 818..=1001
                r.bool().unwrap();
                r.uuid().unwrap();
                r.string().unwrap();
                let n = r.le16().unwrap();
                for _ in 0..n {
                    packs.push(read_uuid_entry(&mut r));
                }
            }
        }
        assert_eq!(r.remaining(), 0, "protocol {protocol}");
        (forced, packs)
    }

    fn decode_stack(
        protocol: u32,
        pkt: &[u8],
    ) -> (bool, Vec<(String, String)>) {
        assert_eq!(pkt[0], PK_RESOURCE_PACK_STACK as u8);
        let mut r = Reader::new(&pkt[1..]);
        let forced = r.bool().unwrap();
        if protocol < 898 {
            assert_eq!(r.varuint(), Some(0));
        }
        let n = r.varuint().unwrap();
        let mut packs = Vec::new();
        for _ in 0..n {
            let id = r.string().unwrap();
            let version = r.string().unwrap();
            assert_eq!(r.string().as_deref(), Some(""));
            packs.push((id, version));
        }
        let base = r.string().unwrap();
        assert_eq!(
            base,
            multiprotocol::game_version(protocol).unwrap_or("1.21.50")
        );
        assert_eq!(r.le32(), Some(0));
        let _experiments_toggled = r.bool().unwrap();
        let _editor = r.bool().unwrap();
        assert_eq!(r.remaining(), 0, "protocol {protocol}");
        (forced, packs)
    }

    #[test]
    fn per_protocol_info_and_stack_carry_pack_lists() {
        let dir = TempDir::new("protocols");
        let a = pack_bytes(PACK_A, [1, 2, 3], MOD_A);
        let b = pack_bytes(PACK_B, [4, 5, 6], MOD_B);
        write_rel(dir.path(), "served/server.mcpack", &a);
        write_rel(dir.path(), "served/extra.mcpack", &b);
        let mgr = load(dir.path(), true).unwrap().unwrap();
        let expected_info: Vec<(String, String, u64)> = vec![
            (PACK_A.to_string(), "1.2.3".into(), a.len() as u64),
            (PACK_B.to_string(), "4.5.6".into(), b.len() as u64),
        ];
        let expected_stack: Vec<(String, String)> = vec![
            (PACK_A.to_string(), "1.2.3".into()),
            (PACK_B.to_string(), "4.5.6".into()),
        ];
        for (protocol, version) in multiprotocol::SUPPORTED {
            let info = mgr.info_packet(*protocol);
            let (forced, packs) = decode_info(*protocol, &info);
            assert!(forced, "protocol {protocol} {version}");
            assert_eq!(packs, expected_info, "protocol {protocol} {version}");
            let stack = mgr.stack_packet(*protocol);
            let (forced, packs) = decode_stack(*protocol, &stack);
            assert!(forced, "protocol {protocol} {version}");
            assert_eq!(packs, expected_stack, "protocol {protocol} {version}");
        }
    }

    #[test]
    fn client_response_wire_formats() {
        // Legacy <2168: u8 status, le16 count, strings.
        let resp = parse_client_response(
            766,
            &send_packs_payload(766, &["a", "bb"]),
        )
        .unwrap();
        assert_eq!(resp.status, 2);
        assert_eq!(resp.packs, vec!["a".to_string(), "bb".to_string()]);
        for status in 1..=4u8 {
            if status == 2 {
                continue;
            }
            let resp = parse_client_response(
                766,
                &simple_status_payload(766, status),
            )
            .unwrap();
            assert_eq!(resp.status, status);
            assert!(resp.packs.is_empty());
        }
        assert!(parse_client_response(766, &[]).is_none());
        assert!(parse_client_response(766, &[3, 1, 0]).is_none());
        assert!(parse_client_response(766, &[3, 0, 1]).is_none());
        assert!(parse_client_response(766, &[9, 0, 0]).is_none());
        assert!(parse_client_response(766, &[2, 0, 0]).is_none());

        // >=2168: string discriminator (+ varuint pack list
        // for Downloading only).
        let resp = parse_client_response(
            2225,
            &send_packs_payload(2225, &["x_1.0.0"]),
        )
        .unwrap();
        assert_eq!(resp.status, 2);
        assert_eq!(resp.packs, vec!["x_1.0.0".to_string()]);
        for (expected_status, name) in [
            (1u8, "Cancel"),
            (3, "DownloadingFinished"),
            (4, "ResourcePackStackFinished"),
        ] {
            let mut w = Writer::new();
            w.string(name);
            let resp = parse_client_response(2225, &w.finish()).unwrap();
            assert_eq!(resp.status, expected_status);
            assert!(resp.packs.is_empty());
        }
        // Legacy numeric shape still accepted at >=2168.
        let resp = parse_client_response(2225, &[3, 0, 0]).unwrap();
        assert_eq!(resp.status, 3);
        // Wrong/lowercase name and trailing bytes rejected.
        let mut w = Writer::new();
        w.string("wrong");
        assert!(parse_client_response(2225, &w.finish()).is_none());
        let mut w = Writer::new();
        w.string("cancel");
        assert!(parse_client_response(2225, &w.finish()).is_none());
        let mut w = Writer::new();
        w.string("Cancel").u8(1);
        assert!(parse_client_response(2225, &w.finish()).is_none());
        assert!(parse_client_response(2225, &[]).is_none());
    }

    #[test]
    fn partial_download_for_cached_packs() {
        // Two packs offered; the client already has A cached
        // and requests only B. That must download B and still
        // stack both packs.
        let dir = TempDir::new("partial");
        let a = pack_bytes(PACK_A, [1, 0, 0], MOD_A);
        let b = pack_bytes(PACK_B, [2, 0, 0], MOD_B);
        write_rel(dir.path(), "served/server.mcpack", &a);
        write_rel(dir.path(), "served/extra.mcpack", &b);
        let mgr = load(dir.path(), false).unwrap().unwrap();
        let mut state = Transfer::offered();
        let resp = parse_client_response(
            766,
            &send_packs_payload(
                766,
                &["22222222-2222-2222-2222-222222222222_2.0.0"],
            ),
        )
        .unwrap();
        let Outcome::Send(first) = mgr.response(&mut state, &resp, 766)
        else {
            panic!("expected DataInfo for the uncached pack");
        };
        assert_eq!(first.len(), 1);
        let mut r = Reader::new(&first[0][1..]);
        assert_eq!(
            r.string().as_deref(),
            Some("22222222-2222-2222-2222-222222222222_2.0.0")
        );
        let b_count = b.len().div_ceil(32 * 1024) as u32;
        for index in 0..b_count {
            assert!(matches!(
                mgr.chunk(
                    &mut state,
                    &chunk_payload(
                        "22222222-2222-2222-2222-222222222222_2.0.0",
                        index,
                    )
                ),
                Outcome::Send(_)
            ));
        }
        let have_all = parse_client_response(
            766,
            &simple_status_payload(766, 3),
        )
        .unwrap();
        let Outcome::Send(stack) = mgr.response(&mut state, &have_all, 766)
        else {
            panic!("expected stack");
        };
        // Stack still lists both packs, A (listed first) on top.
        let stack = &stack[0];
        let pos_a = stack
            .windows(PACK_A.len())
            .position(|w| w == PACK_A.as_bytes())
            .unwrap();
        let pos_b = stack
            .windows(PACK_B.len())
            .position(|w| w == PACK_B.as_bytes())
            .unwrap();
        assert!(pos_a < pos_b);
    }

    #[test]
    fn timeout_expiry_and_activity_refresh() {
        let base = Instant::now();
        let state = Transfer::new_at(base);
        assert!(!state.is_expired(base + Duration::from_secs(119), PACK_TRANSFER_TIMEOUT));
        assert!(state.is_expired(base + PACK_TRANSFER_TIMEOUT, PACK_TRANSFER_TIMEOUT));

        let dir = TempDir::new("timeout");
        write_rel(
            dir.path(),
            "served/server.mcpack",
            &pack_bytes(PACK_A, [1, 0, 0], MOD_A),
        );
        let mgr = load(dir.path(), false).unwrap().unwrap();
        let stale = Instant::now()
            .checked_sub(Duration::from_secs(180))
            .unwrap_or_else(Instant::now);
        let mut state = Transfer::new_at(stale);
        let resp = parse_client_response(
            766,
            &simple_status_payload(766, 3),
        )
        .unwrap();
        let _ = mgr.response(&mut state, &resp, 766);
        assert!(!state.is_expired(Instant::now(), PACK_TRANSFER_TIMEOUT));
    }

    #[test]
    fn chunk_requests_are_bounded_and_malformed_ignored() {
        let dir = TempDir::new("chunk-bounds");
        let bytes = pack_bytes(PACK_A, [1, 0, 0], MOD_A);
        write_rel(dir.path(), "served/server.mcpack", &bytes);
        let mgr = load(dir.path(), false).unwrap().unwrap();
        let mut state = Transfer::offered();
        let pack_name = format!("{PACK_A}_1.0.0");
        let resp = parse_client_response(
            766,
            &send_packs_payload(766, &[pack_name.as_str()]),
        )
        .unwrap();
        assert!(matches!(
            mgr.response(&mut state, &resp, 766),
            Outcome::Send(_)
        ));
        let huge = "a".repeat(101);
        for payload in [
            chunk_payload(&huge, 0),
            chunk_payload(&pack_name, u32::MAX),
            chunk_payload(&pack_name, 0)
                .into_iter()
                .chain([1u8])
                .collect::<Vec<u8>>(),
            vec![],
        ] {
            assert!(matches!(
                mgr.chunk(&mut state, &payload),
                Outcome::Ignore
            ));
        }
    }
}
