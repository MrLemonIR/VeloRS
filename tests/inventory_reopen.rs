//! Simulated Bedrock 766 client over UDP loopback: main
//! inventory open/close/reopen in creative and survival,
//! including the desync where the client screen closes
//! without a ContainerClose reaching the server (the server
//! must close the stale window and reopen with a fresh
//! window id, never resend ContainerOpen with the same id),
//! a rejected open (close window 255), a mismatched close
//! id, and the close-ack timeout force-open.

use std::collections::HashMap;
use std::io::Read;
use std::net::{SocketAddr, UdpSocket};
use std::time::{Duration, Instant};

use pocketrust::config::{Config, MAGIC};

const PK_PLAY_STATUS: u64 = 0x02;
const PK_START_GAME: u64 = 0x0B;
const PK_LEVEL_CHUNK: u64 = 0x3A;
const PK_NETWORK_SETTINGS: u64 = 0x8F;
const PK_RESOURCE_PACKS_INFO: u64 = 0x06;
const PK_RESOURCE_PACK_STACK: u64 = 0x07;
// Heavy join packets, staggered after PLAYER_SPAWN (tick_join_packets).
const PK_AVAILABLE_COMMANDS: u64 = 0x4C;
const PK_CREATIVE_CONTENT: u64 = 0x91;
const PK_PLAYER_LIST: u64 = 0x3F;
const PK_CRAFTING_DATA: u64 = 0x34;
const PK_TEXT: u64 = 0x09;
const PK_SET_TIME: u64 = 0x0A;
const PK_MOVE_PLAYER: u64 = 0x13;
const PK_SET_SPAWN_POSITION: u64 = 0x2B;
const PK_RESPAWN: u64 = 0x2D;
const PK_GAME_RULES_CHANGED: u64 = 0x48;
const PK_COMMAND_REQUEST: u64 = 0x4D;
const PK_COMMAND_OUTPUT: u64 = 0x4F;
const HEAVY_JOIN: [u64; 3] = [
    PK_AVAILABLE_COMMANDS,
    PK_CREATIVE_CONTENT,
    PK_CRAFTING_DATA,
];

fn varuint(mut v: u64, out: &mut Vec<u8>) {
    loop {
        let mut b = (v & 0x7F) as u8;
        v >>= 7;
        if v != 0 {
            b |= 0x80;
        }
        out.push(b);
        if v == 0 {
            break;
        }
    }
}

fn read_varuint(data: &[u8], pos: &mut usize) -> Option<u64> {
    let mut result: u64 = 0;
    let mut shift = 0;
    loop {
        let b = *data.get(*pos)?;
        *pos += 1;
        result |= ((b & 0x7F) as u64) << shift;
        if b & 0x80 == 0 {
            return Some(result);
        }
        shift += 7;
        if shift > 63 {
            return None;
        }
    }
}

fn packet(id: u64, payload: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    varuint(id, &mut out);
    out.extend_from_slice(payload);
    out
}

fn b64url(data: &[u8]) -> String {
    const TABLE: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut out = String::new();
    for chunk in data.chunks(3) {
        let b = [chunk[0], *chunk.get(1).unwrap_or(&0), *chunk.get(2).unwrap_or(&0)];
        let n = ((b[0] as u32) << 16) | ((b[1] as u32) << 8) | b[2] as u32;
        out.push(TABLE[(n >> 18) as usize & 63] as char);
        out.push(TABLE[(n >> 12) as usize & 63] as char);
        if chunk.len() > 1 {
            out.push(TABLE[(n >> 6) as usize & 63] as char);
        }
        if chunk.len() > 2 {
            out.push(TABLE[n as usize & 63] as char);
        }
    }
    out
}

struct Client {
    sock: UdpSocket,
    seq: u32,
    msg_index: u32,
    order_index: u32,
    /// Server batches carry a compression type byte after NetworkSettings.
    server_compression: bool,
    /// We must send batches with the 0xFF stored marker after that.
    client_compression: bool,
    splits: HashMap<u16, (u32, HashMap<u32, Vec<u8>>)>,
    /// (packet id, full packet bytes, arrival instant) in arrival order.
    packets: Vec<(u64, Vec<u8>, Instant)>,
    /// RakNet-internal payload ids (e.g. 0x10 connection accepted).
    raknet_ids: Vec<u8>,
}

impl Client {
    fn new(server: SocketAddr) -> Self {
        let sock = UdpSocket::bind("127.0.0.1:0").unwrap();
        sock.connect(server).unwrap();
        sock.set_read_timeout(Some(Duration::from_millis(250))).unwrap();
        Self {
            sock,
            seq: 0,
            msg_index: 0,
            order_index: 0,
            server_compression: false,
            client_compression: false,
            splits: HashMap::new(),
            packets: Vec::new(),
            raknet_ids: Vec::new(),
        }
    }

    fn send_raw(&self, data: &[u8]) {
        self.sock.send(data).unwrap();
    }

    fn recv_raw(&self) -> Option<Vec<u8>> {
        let mut buf = vec![0u8; 65536];
        match self.sock.recv(&mut buf) {
            Ok(n) => {
                buf.truncate(n);
                Some(buf)
            }
            Err(_) => None,
        }
    }

    /// Send one connected payload as a reliable-ordered frame-set
    /// (reliability 3), or reliability 0 when `reliable` is false.
    fn send_connected(&mut self, payload: &[u8], reliable: bool) {
        let reliability: u8 = if reliable { 3 } else { 0 };
        let mut enc = Vec::new();
        enc.push(reliability << 5);
        enc.extend_from_slice(&((payload.len() * 8) as u16).to_be_bytes());
        if reliable {
            enc.extend_from_slice(&self.msg_index.to_le_bytes()[..3]);
            self.msg_index += 1;
            enc.extend_from_slice(&self.order_index.to_le_bytes()[..3]);
            self.order_index += 1;
            enc.push(0); // order channel
        }
        enc.extend_from_slice(payload);
        let mut dgram = vec![0x80];
        dgram.extend_from_slice(&self.seq.to_le_bytes()[..3]);
        self.seq += 1;
        dgram.extend_from_slice(&enc);
        self.send_raw(&dgram);
    }

    fn send_batch(&mut self, packets: &[Vec<u8>]) {
        let mut body = Vec::new();
        for p in packets {
            varuint(p.len() as u64, &mut body);
            body.extend_from_slice(p);
        }
        let mut payload = vec![0xFE];
        if self.client_compression {
            payload.push(0xFF); // stored
        }
        payload.extend_from_slice(&body);
        self.send_connected(&payload, true);
    }

    fn send_ack(&self, seq: u32) {
        let mut ack = vec![0xC0];
        ack.extend_from_slice(&1u16.to_be_bytes());
        ack.push(1);
        ack.extend_from_slice(&seq.to_le_bytes()[..3]);
        self.send_raw(&ack);
    }

    fn handle_payload(&mut self, payload: &[u8]) {
        let Some(&first) = payload.first() else { return };
        if first != 0xFE {
            self.raknet_ids.push(first);
            return;
        }
        let mut body: Vec<u8> = payload[1..].to_vec();
        if self.server_compression {
            let Some((&ctype, rest)) = body.split_first() else { return };
            body = match ctype {
                0x00 => {
                    let mut dec = flate2::read::DeflateDecoder::new(rest);
                    let mut out = Vec::new();
                    if dec.read_to_end(&mut out).is_err() {
                        return;
                    }
                    out
                }
                0xFF => rest.to_vec(),
                _ => return,
            };
        }
        let mut pos = 0usize;
        while pos < body.len() {
            let Some(len) = read_varuint(&body, &mut pos) else { break };
            let len = len as usize;
            if pos + len > body.len() {
                break;
            }
            let pkt = body[pos..pos + len].to_vec();
            pos += len;
            let mut p = 0usize;
            if let Some(id) = read_varuint(&pkt, &mut p) {
                let id = id & 0x3FF;
                if id == PK_NETWORK_SETTINGS {
                    // Subsequent server batches are compression-framed,
                    // and ours must be too.
                    self.server_compression = true;
                    self.client_compression = true;
                }
                self.packets.push((id, pkt, Instant::now()));
            }
        }
    }

    fn process_datagram(&mut self, data: &[u8]) {
        let Some(&first) = data.first() else { return };
        if first == 0xC0 || first == 0xA0 {
            return; // ACK/NACK
        }
        if first & 0x80 == 0 {
            return;
        }
        if data.len() < 4 {
            return;
        }
        let seq = data[1] as u32 | (data[2] as u32) << 8 | (data[3] as u32) << 16;
        self.send_ack(seq);
        let mut pos = 4usize;
        while pos < data.len() {
            let flags = data[pos];
            pos += 1;
            if pos + 2 > data.len() {
                break;
            }
            let len_bits = u16::from_be_bytes([data[pos], data[pos + 1]]) as usize;
            pos += 2;
            let reliability = flags >> 5;
            let has_split = flags & 0x10 != 0;
            if matches!(reliability, 2 | 3 | 4 | 6 | 7) {
                pos += 3; // message index
            }
            if matches!(reliability, 1 | 3 | 4 | 7) {
                pos += 4; // order index + channel
            }
            let mut split = None;
            if has_split {
                if pos + 10 > data.len() {
                    break;
                }
                let total = u32::from_be_bytes(data[pos..pos + 4].try_into().unwrap());
                let sid = u16::from_be_bytes(data[pos + 4..pos + 6].try_into().unwrap());
                let idx = u32::from_be_bytes(data[pos + 6..pos + 10].try_into().unwrap());
                pos += 10;
                split = Some((total, sid, idx));
            }
            let len = len_bits / 8;
            if pos + len > data.len() {
                break;
            }
            let part = data[pos..pos + len].to_vec();
            pos += len;
            match split {
                None => self.handle_payload(&part),
                Some((total, sid, idx)) => {
                    let entry = self.splits.entry(sid).or_insert_with(|| (total, HashMap::new()));
                    entry.1.insert(idx, part);
                    if entry.1.len() as u32 >= total {
                        let (_, parts) = self.splits.remove(&sid).unwrap();
                        let mut full = Vec::new();
                        for i in 0..total {
                            if let Some(p) = parts.get(&i) {
                                full.extend_from_slice(p);
                            }
                        }
                        self.handle_payload(&full);
                    }
                }
            }
        }
    }

    /// Pump datagrams until `pred` holds or the deadline passes.
    fn wait_until<F: Fn(&Client) -> bool>(&mut self, what: &str, pred: F) {
        self.wait_until_timeout(what, Duration::from_secs(30), pred)
    }

    fn wait_until_timeout<F: Fn(&Client) -> bool>(
        &mut self,
        what: &str,
        timeout: Duration,
        pred: F,
    ) {
        let deadline = Instant::now() + timeout;
        while !pred(self) {
            assert!(
                Instant::now() < deadline,
                "timed out waiting for {}; packets seen: {:?}, raknet: {:?}",
                what,
                self.packets.iter().map(|(id, _, _)| *id).collect::<Vec<_>>(),
                self.raknet_ids
            );
            if let Some(d) = self.recv_raw() {
                self.process_datagram(&d);
            }
        }
    }

    fn has_packet(&self, id: u64) -> bool {
        self.packets.iter().any(|(p, _, _)| *p == id)
    }

    /// Index + arrival instant of the first packet with this id.
    fn first_packet(&self, id: u64) -> Option<(usize, Instant)> {
        self.packets
            .iter()
            .position(|(p, _, _)| *p == id)
            .map(|i| (i, self.packets[i].2))
    }

    fn play_statuses(&self) -> Vec<i32> {
        self.packets
            .iter()
            .filter(|(id, _, _)| *id == PK_PLAY_STATUS)
            .filter_map(|(_, pkt, _)| {
                let mut pos = 0usize;
                read_varuint(pkt, &mut pos)?;
                let b: [u8; 4] = pkt.get(pos..pos + 4)?.try_into().ok()?;
                Some(i32::from_be_bytes(b))
            })
            .collect()
    }
}

fn recv_until(c: &Client, id: u8) -> Vec<u8> {
    let deadline = Instant::now() + Duration::from_secs(15);
    loop {
        assert!(Instant::now() < deadline, "timed out waiting for {:#04x}", id);
        if let Some(d) = c.recv_raw() {
            if d.first() == Some(&id) {
                return d;
            }
        }
    }
}

fn drain_for(c: &mut Client, duration: Duration) {
    let deadline = Instant::now() + duration;
    while Instant::now() < deadline {
        if let Some(d) = c.recv_raw() {
            c.process_datagram(&d);
        }
    }
}

const PACK_ID: &str = "78a12982-b330-47da-9675-7bf59132d24a";

fn install_test_pack(root: &std::path::Path) -> Vec<u8> {
    use std::io::{Cursor, Write};
    let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
    let options = zip::write::SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Stored);
    zip.start_file("manifest.json", options).unwrap();
    let manifest = serde_json::json!({
        "format_version": 2,
        "header": {
            "name": "Loopback", "description": "Optional",
            "uuid": PACK_ID, "version": [1, 2, 3],
            "min_engine_version": [1, 21, 50]
        },
        "modules": [{
            "uuid": "8a505e57-e137-4951-9ab5-a76f4c88415a",
            "type": "resources", "version": [1, 2, 3]
        }]
    });
    zip.write_all(manifest.to_string().as_bytes()).unwrap();
    zip.start_file("texts/test.lang", options).unwrap();
    zip.write_all(&vec![b'x'; 40_000]).unwrap();
    let bytes = zip.finish().unwrap().into_inner();
    let dir = root.join("resource_packs/served");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("server.mcpack"), &bytes).unwrap();
    bytes
}

fn download_test_pack(c: &mut Client, expected: &[u8]) {
    use pocketrust::codec::{Reader, Writer};
    use pocketrust::packets::uuid_to_string;
    use sha2::{Digest, Sha256};

    let info = &c.packets[c.first_packet(0x06).unwrap().0].1;
    let mut r = Reader::new(&info[1..]);
    assert_eq!(r.bytes(3), Some(&[0u8; 3][..]));
    assert_eq!(r.uuid(), Some([0; 16]));
    assert_eq!(r.string().as_deref(), Some(""));
    assert_eq!(r.le16(), Some(1));
    assert_eq!(uuid_to_string(&r.uuid().unwrap()), PACK_ID);
    assert_eq!(r.string().as_deref(), Some("1.2.3"));
    assert_eq!(r.le64(), Some(expected.len() as u64));

    let mut send = Writer::new();
    send.u8(2).le16(1).string(&format!("{PACK_ID}_1.2.3"));
    c.send_batch(&[packet(0x08, &send.finish())]);
    c.wait_until("ResourcePackDataInfo", |c| c.has_packet(0x52));
    let data = &c.packets[c.first_packet(0x52).unwrap().0].1;
    let mut r = Reader::new(&data[1..]);
    assert_eq!(r.string().as_deref(), Some(PACK_ID));
    let size = r.le32().unwrap() as usize;
    let count = r.le32().unwrap();
    assert_eq!(count, 2);
    assert_eq!(r.le64(), Some(expected.len() as u64));
    assert_eq!(r.bytes32().unwrap(), &Sha256::digest(expected)[..]);
    assert_eq!(r.bool(), Some(false));
    assert_eq!(r.u8(), Some(6));
    assert_eq!(r.remaining(), 0);

    let request = |id: &str, index| {
        let mut w = Writer::new();
        w.string(id).le32(index);
        packet(0x54, &w.finish())
    };
    c.send_batch(&[request("unknown", 0), request(PACK_ID, 1)]);
    let mut bytes = Vec::new();
    for index in 0..count {
        c.send_batch(&[request(PACK_ID, index)]);
        c.wait_until("ResourcePackChunkData", |c|
            c.packets.iter().filter(|(id, _, _)| *id == 0x53).count() > index as usize);
        let chunk = &c.packets.iter().filter(|(id, _, _)| *id == 0x53)
            .nth(index as usize).unwrap().1;
        let mut r = Reader::new(&chunk[1..]);
        assert_eq!(r.string().as_deref(), Some(PACK_ID));
        assert_eq!(r.le32(), Some(index));
        assert_eq!(r.le64(), Some(bytes.len() as u64));
        bytes.extend_from_slice(r.bytes32_bounded(size).unwrap());
        assert_eq!(r.remaining(), 0);
    }
    assert_eq!(bytes, expected);
    c.send_batch(&[request(PACK_ID, 1)]); // duplicate
}


const PK_CONTAINER_OPEN: u64 = 0x2E;
const PK_CONTAINER_CLOSE: u64 = 0x2F;
const PK_INTERACT: u64 = 0x21;

fn join(gamemode: i32, tag: &str) -> (Client, pocketrust::ServerHandle) {
    let mut config = Config::default();
    config.port = 0;
    config.view_distance = 4;
    config.join_chunk_budget = 9;
    config.world_type = "flat".into();
    config.mobai_engine = pocketrust::config::GenerationEngine::Java;
    config.mob_spawning_enabled = false;
    config.gamemode = gamemode;
    config.op_all_players = true;
    config.data_dir = std::env::temp_dir().join(format!(
        "velors-inv-reopen-{}-{}", tag, std::process::id()));
    let _ = std::fs::remove_dir_all(&config.data_dir);
    config.seed_specified = true;
    let handle = pocketrust::start_server(config).expect("server starts");
    let server = SocketAddr::from(([127, 0, 0, 1], handle.local_addr.port()));
    let mut c = Client::new(server);
    let client_guid: i64 = 0x1122_3344_5566_7788;
    let mut ocr1 = vec![0x05];
    ocr1.extend_from_slice(&MAGIC);
    ocr1.push(11);
    ocr1.resize(1464, 0);
    c.send_raw(&ocr1);
    recv_until(&c, 0x06);
    let mut ocr2 = vec![0x07];
    ocr2.extend_from_slice(&MAGIC);
    ocr2.push(4);
    for octet in [127u8, 0, 0, 1] { ocr2.push(!octet); }
    ocr2.extend_from_slice(&server.port().to_be_bytes());
    ocr2.extend_from_slice(&1492u16.to_be_bytes());
    ocr2.extend_from_slice(&client_guid.to_be_bytes());
    c.send_raw(&ocr2);
    recv_until(&c, 0x08);
    let mut conn_req = vec![0x09];
    conn_req.extend_from_slice(&client_guid.to_be_bytes());
    conn_req.extend_from_slice(&999i64.to_be_bytes());
    conn_req.push(0);
    c.send_connected(&conn_req, true);
    c.wait_until("connection accepted", |c| c.raknet_ids.contains(&0x10));
    let mut nic = vec![0x13];
    nic.push(4);
    for octet in [127u8, 0, 0, 1] { nic.push(!octet); }
    nic.extend_from_slice(&server.port().to_be_bytes());
    nic.extend_from_slice(&0u16.to_be_bytes());
    nic.extend_from_slice(&999i64.to_be_bytes());
    nic.extend_from_slice(&1000i64.to_be_bytes());
    c.send_connected(&nic, true);
    c.send_batch(&[packet(0xC1, &766u32.to_be_bytes())]);
    c.wait_until("NetworkSettings", |c| c.has_packet(PK_NETWORK_SETTINGS));
    std::thread::sleep(Duration::from_millis(100));
    let auth_claims = r#"{"xname":"TestPlayer","xid":"424242","leguuid":"12345678-1234-5678-1234-567812345678"}"#;
    let auth_jwt = format!("{}.{}.sig", b64url(br#"{"alg":"none"}"#), b64url(auth_claims.as_bytes()));
    let auth_json = format!(r#"{{"Token":"{}"}}"#, auth_jwt);
    let client_claims = r#"{"DeviceOS":7,"SkinId":"Standard_Custom","ArmSize":"wide"}"#;
    let client_jwt = format!("{}.{}.sig", b64url(br#"{"alg":"none"}"#), b64url(client_claims.as_bytes()));
    let mut blob = Vec::new();
    blob.extend_from_slice(&(auth_json.len() as u32).to_le_bytes());
    blob.extend_from_slice(auth_json.as_bytes());
    blob.extend_from_slice(&(client_jwt.len() as u32).to_le_bytes());
    blob.extend_from_slice(client_jwt.as_bytes());
    let mut login_payload = Vec::new();
    login_payload.extend_from_slice(&766u32.to_be_bytes());
    varuint(blob.len() as u64, &mut login_payload);
    login_payload.extend_from_slice(&blob);
    c.send_batch(&[packet(0x01, &login_payload)]);
    c.wait_until("ResourcePacksInfo", |c| c.has_packet(PK_RESOURCE_PACKS_INFO));
    c.send_batch(&[packet(0x08, &[3, 0, 0])]);
    c.wait_until("ResourcePackStack", |c| c.has_packet(PK_RESOURCE_PACK_STACK));
    c.send_batch(&[packet(0x08, &[4, 0, 0])]);
    c.wait_until("StartGame", |c| c.has_packet(PK_START_GAME));
    let mut radius_payload = Vec::new();
    varuint(8, &mut radius_payload);
    varuint(8, &mut radius_payload);
    c.send_batch(&[packet(0x45, &radius_payload)]);
    c.wait_until("PLAYER_SPAWN", |c| c.play_statuses().contains(&3));
    c.send_batch(&[packet(0x71, &1u64.to_le_bytes())]);
    (c, handle)
}

fn dump(c: &Client, label: &str) {
    let ids: Vec<String> = c.packets.iter().map(|(id, pkt, _)| {
        if *id == PK_CONTAINER_OPEN || *id == PK_CONTAINER_CLOSE {
            format!("{:#04x}{:02x?}", id, &pkt[1..])
        } else { format!("{:#04x}", id) }
    }).collect();
    println!("[{}] {}", label, ids.join(" "));
}

/// Press inventory button; return window id from ContainerOpen.
fn press_open(c: &mut Client, label: &str) -> Option<u8> {
    c.packets.clear();
    // Interact action 6, empty target (real client form).
    c.send_batch(&[packet(PK_INTERACT, &[6, 0])]);
    drain_for(c, Duration::from_millis(1500));
    dump(c, label);
    c.packets.iter().find(|(id, _, _)| *id == PK_CONTAINER_OPEN)
        .map(|(_, pkt, _)| pkt[1])
}

fn close_window(c: &mut Client, window: u8, label: &str) {
    c.packets.clear();
    c.send_batch(&[packet(PK_CONTAINER_CLOSE, &[window, 0xff, 0])]);
    drain_for(c, Duration::from_millis(1500));
    dump(c, label);
}


/// Press inventory and collect packets without assuming an open.
fn press_raw(c: &mut Client, label: &str) {
    c.packets.clear();
    c.send_batch(&[packet(PK_INTERACT, &[6, 0])]);
    // Short drain: stay inside the 1s close-ack timeout so
    // the ack-deferred open (not the timeout force-open) is
    // what the B scenario exercises.
    drain_for(c, Duration::from_millis(400));
    dump(c, label);
}

fn opens(c: &Client) -> Vec<u8> {
    c.packets.iter().filter(|(id, _, _)| *id == PK_CONTAINER_OPEN)
        .map(|(_, pkt, _)| pkt[1]).collect()
}

fn closes(c: &Client) -> Vec<(u8, u8)> {
    c.packets.iter().filter(|(id, _, _)| *id == PK_CONTAINER_CLOSE)
        .map(|(_, pkt, _)| (pkt[1], pkt[3])).collect()
}

#[test]
fn inventory_reopens_after_close_and_desync() {
    for (gamemode, tag) in [(1, "creative"), (0, "survival")] {
        let (mut c, handle) = join(gamemode, tag);
        c.wait_until_timeout("heavy join packets", Duration::from_secs(60),
            |c| HEAVY_JOIN.iter().all(|id| c.has_packet(*id)));
        drain_for(&mut c, Duration::from_millis(500));
        println!("=== {} joined, settled ===", tag);

        // A: open / close / open / close / open, fresh id each time.
        let mut seen = Vec::new();
        for round in 1..=3 {
            let w = press_open(&mut c, &format!("A open{}", round))
                .unwrap_or_else(|| panic!("{} A open{}: no ContainerOpen", tag, round));
            assert!(!seen.contains(&w),
                "{} A open{} reused window id {}", tag, round, w);
            seen.push(w);
            close_window(&mut c, w, &format!("A close{}", round));
            assert_eq!(closes(&c), vec![(w, 0)],
                "{} A close{} ack", tag, round);
        }

        // B: press again while server thinks inventory is open
        // (client close lost / never sent). Server must close
        // the stale window first -- NOT resend ContainerOpen
        // with the same id, which the real client ignores --
        // then open with a fresh id once the close is acked.
        let wb1 = press_open(&mut c, "B open1").expect("B open1");
        press_raw(&mut c, "B press-no-close");
        assert!(opens(&c).iter().all(|w| *w != wb1),
            "{} B: same-id ContainerOpen resent: {:?}", tag, opens(&c));
        assert_eq!(closes(&c), vec![(wb1, 1)],
            "{} B: server-initiated close of stale window", tag);
        // The deferred open arrives either on our ack below or
        // via the 1s close-ack timeout force-open, whichever
        // lands first; both must use a fresh window id.
        let wb2 = match opens(&c).into_iter().next() {
            Some(w) => w,
            None => {
                c.packets.clear();
                c.send_batch(&[packet(PK_CONTAINER_CLOSE, &[wb1, 0xff, 0])]);
                drain_for(&mut c, Duration::from_millis(2500));
                dump(&c, "B ack -> deferred open");
                opens(&c).into_iter().next()
                    .unwrap_or_else(|| panic!(
                        "{} B: no deferred ContainerOpen after ack", tag))
            }
        };
        assert_ne!(wb2, wb1, "{} B: deferred open reused id", tag);
        close_window(&mut c, wb2, "B close");

        // B2: same desync, but the client never acks the
        // server close: the 1s timeout must force a fresh open.
        let wb3 = press_open(&mut c, "B2 open1").expect("B2 open1");
        press_raw(&mut c, "B2 press-no-close");
        assert_eq!(closes(&c), vec![(wb3, 1)], "{} B2 stale close", tag);
        // No ack is ever sent: the force-open lands either in
        // the press drain above or in this wait.
        let wb4 = match opens(&c).into_iter().next() {
            Some(w) => w,
            None => {
                c.packets.clear();
                drain_for(&mut c, Duration::from_millis(2500));
                dump(&c, "B2 timeout force-open");
                opens(&c).into_iter().next()
                    .unwrap_or_else(|| panic!(
                        "{} B2: no force-open after ack timeout", tag))
            }
        };
        assert_ne!(wb4, wb3, "{} B2: force-open reused id", tag);
        close_window(&mut c, wb4, "B2 close");

        // C: client rejects the open (close window 255), reopen.
        let wc1 = press_open(&mut c, "C open1").expect("C open1");
        close_window(&mut c, 0xff, "C close255");
        assert_eq!(closes(&c), vec![(wc1, 0)], "{} C ack id", tag);
        let wc2 = press_open(&mut c, "C open2").expect("C open2");
        assert_ne!(wc2, wc1, "{} C reused id", tag);
        close_window(&mut c, wc2, "C close2");

        // D: client closes with a mismatched id (0, the
        // permanent inventory-content window). The ack must
        // name the window actually closed, never 0.
        let wd1 = press_open(&mut c, "D open1").expect("D open1");
        close_window(&mut c, 0, "D close-mismatch-0");
        assert_eq!(closes(&c), vec![(wd1, 0)],
            "{} D: ack must carry closed window id", tag);
        let wd2 = press_open(&mut c, "D open2").expect("D open2");
        assert_ne!(wd2, wd1, "{} D reused id", tag);
        close_window(&mut c, wd2, "D close2");

        handle.shutdown();
    }
}
