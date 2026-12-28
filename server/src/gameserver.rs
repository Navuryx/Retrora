//! Retrora's own game server, from scratch. This is the start: a UDP listener that records exactly what a real
//! client sends when it connects, so the protocol is built from evidence and not from memory.
//!
//! Why from scratch: the shipping clients of Seasons 1-5 have no server netcode (`UWorld::Listen` is a stub, see
//! `docs/research-servers-and-voice.md`), so nothing can host a match for them but a new program that speaks the client's UDP
//! protocol (Unreal Engine 4.12 for 0.6.5, 4.16 for 1.7.2/1.8.x, 4.19 for 1.11, ...).
//!
//! Stage 1 (this file): `retrora-server gameserver [port]` listens on UDP (default 7777), prints and appends to
//! `gameserver-capture.txt` the first bytes of every datagram, and answers nothing. Point a client at it with
//! `open 127.0.0.1:7777` (the helper runs that command in a 64-bit build: `RETRORA_HOST_COMMAND`).
//! Later stages answer the handshake, the control channel (Hello / Challenge / Login / Welcome / Join) and then
//! replicate a world.

use std::io::Write;
use std::net::UdpSocket;

/// A hex dump of the first `limit` bytes, 16 to a line, with offsets.
pub fn hex_dump(bytes: &[u8], limit: usize) -> String {
    let shown = &bytes[..bytes.len().min(limit)];
    let mut out = String::new();
    for (i, chunk) in shown.chunks(16).enumerate() {
        out.push_str(&format!("{:04x}  ", i * 16));
        for b in chunk {
            out.push_str(&format!("{b:02x} "));
        }
        out.push('\n');
    }
    if bytes.len() > limit {
        out.push_str(&format!("... {} more bytes\n", bytes.len() - limit));
    }
    out
}

/// Unreal's bit writer: bits go in least-significant first, bytes are written bit by bit, and a packet ends with
/// one set bit after its last data bit (so the receiver can tell where the data stops).
#[derive(Default, Clone)]
pub struct BitWriter {
    bytes: Vec<u8>,
    bits: usize,
}

impl BitWriter {
    pub fn bit(&mut self, v: bool) {
        if self.bits % 8 == 0 {
            self.bytes.push(0);
        }
        if v {
            *self.bytes.last_mut().unwrap() |= 1 << (self.bits % 8);
        }
        self.bits += 1;
    }
    pub fn byte(&mut self, b: u8) {
        for i in 0..8 {
            self.bit(b >> i & 1 == 1);
        }
    }
    pub fn bytes(&mut self, bs: &[u8]) {
        for b in bs {
            self.byte(*b);
        }
    }
    /// `n` low bits of `value`, least significant first.
    pub fn bits(&mut self, value: u64, n: usize) {
        for i in 0..n {
            self.bit(value >> i & 1 == 1);
        }
    }
    /// Unreal's `SerializeInt(value, max)`: only as many bits as `max` needs, stopping early.
    pub fn int(&mut self, value: u32, max: u32) {
        let (mut v, mut mask) = (0u32, 1u32);
        while mask < max && v + mask < max {
            let b = value & mask != 0;
            self.bit(b);
            if b {
                v |= mask;
            }
            mask <<= 1;
        }
    }
    /// An `FString` as Unreal archives it: int32 length including the terminating NUL, then the bytes.
    pub fn fstring(&mut self, text: &str) {
        let bytes = text.as_bytes();
        self.bits((bytes.len() as u32 + 1) as u64, 32);
        self.bytes(bytes);
        self.byte(0);
    }
    pub fn len_bits(&self) -> usize {
        self.bits
    }
    /// The bit at `i` (0 is the first written).
    pub fn bit_at(&self, i: usize) -> bool {
        (self.bytes[i / 8] >> (i % 8)) & 1 == 1
    }
    /// Appends the data bits of `other` (without any terminator).
    pub fn append(&mut self, other: &BitWriter) {
        for i in 0..other.bits {
            self.bit(other.bytes[i / 8] >> (i % 8) & 1 == 1);
        }
    }
    /// The bytes written so far, byte aligned (for a message whose length is a whole number of bytes).
    pub fn bytes_only(self) -> Vec<u8> {
        self.bytes
    }
    /// The finished packet: data bits, then the terminating 1 bit, zero padded.
    pub fn finish(mut self) -> Vec<u8> {
        self.bit(true);
        self.bytes
    }
    /// A connection packet ends with two terminating 1 bits: the connection's own, then the packet
    /// handler's (the client's packets end `...0110`, and a packet with a zero last byte is rejected as
    /// `Malformed_Packet`).
    pub fn finish_connection(mut self) -> Vec<u8> {
        self.bit(true);
        self.bit(true);
        self.bytes
    }
}

/// The matching reader. `data_bits` finds the end of the data by the last set bit of the packet.
pub struct BitReader<'a> {
    bytes: &'a [u8],
    pos: usize,
    end: usize,
}

impl<'a> BitReader<'a> {
    pub fn new(bytes: &'a [u8]) -> Option<Self> {
        let last = bytes.iter().rposition(|b| *b != 0)?;
        let top = 7 - bytes[last].leading_zeros() as usize;
        Some(Self { bytes, pos: 0, end: last * 8 + top })
    }
    /// Drops the connection's own terminating bit, the last data bit.
    pub fn trim_terminator(&mut self) {
        if self.end > 0 && self.bytes[(self.end - 1) / 8] >> ((self.end - 1) % 8) & 1 == 1 {
            self.end -= 1;
        }
    }
    pub fn remaining(&self) -> usize {
        self.end.saturating_sub(self.pos)
    }
    pub fn bit(&mut self) -> Option<bool> {
        if self.pos >= self.end {
            return None;
        }
        let v = self.bytes[self.pos / 8] >> (self.pos % 8) & 1 == 1;
        self.pos += 1;
        Some(v)
    }
    pub fn byte(&mut self) -> Option<u8> {
        let mut b = 0u8;
        for i in 0..8 {
            b |= (self.bit()? as u8) << i;
        }
        Some(b)
    }
    pub fn bytes(&mut self, n: usize) -> Option<Vec<u8>> {
        (0..n).map(|_| self.byte()).collect()
    }
    pub fn bits(&mut self, n: usize) -> Option<u64> {
        let mut v = 0u64;
        for i in 0..n {
            v |= (self.bit()? as u64) << i;
        }
        Some(v)
    }
    /// Unreal's `ReadInt(max)`.
    pub fn int(&mut self, max: u32) -> Option<u32> {
        let (mut v, mut mask) = (0u32, 1u32);
        while mask < max && v + mask < max {
            if self.bit()? {
                v |= mask;
            }
            mask <<= 1;
        }
        Some(v)
    }
}

/// The 1.8.1 client's handshake packet (UE 4.16 stateless handshake), read from its own code
/// (`StatelessConnectHandlerComponent`, functions at RVA 0x22d6d3c and 0x22db7c0): a handshake bit, a second
/// bit, a **4-byte float timestamp** and a **20-byte cookie** (24 bytes, all zero in the first packet), then
/// the terminating bit: 194 data bits.
#[derive(Debug, PartialEq)]
pub struct Handshake {
    pub restart: bool,
    pub timestamp: f32,
    pub cookie: Vec<u8>,
}

pub fn parse_handshake(packet: &[u8]) -> Option<Handshake> {
    let mut r = BitReader::new(packet)?;
    if packet.len() != 25 || r.remaining() != 194 || !r.bit()? {
        return None;
    }
    let restart = r.bit()?;
    let timestamp = f32::from_le_bytes(r.bytes(4)?.try_into().ok()?);
    let cookie = r.bytes(20)?;
    timestamp.is_finite().then_some(Handshake { restart, timestamp, cookie })
}

pub fn build_handshake(restart: bool, timestamp: f32, cookie: &[u8]) -> Vec<u8> {
    let mut w = BitWriter::default();
    w.bit(true);
    w.bit(restart);
    w.bytes(&timestamp.to_le_bytes());
    w.bytes(cookie);
    w.finish()
}

/// The challenge cookie for a client: 20 bytes derived from a server secret, the client's address and the timestamp
/// handed out, so the server can check a response without keeping per-client state.
pub fn cookie_for(secret: &[u8], client: &str, timestamp: f32) -> Vec<u8> {
    use sha2::{Digest, Sha256};
    let mut h = Sha256::new();
    h.update(secret);
    h.update(client.as_bytes());
    h.update(timestamp.to_bits().to_le_bytes());
    h.finalize()[..20].to_vec()
}


// ---------------------------------------------------------------------------------------------
// The connection layer (UE 4.16 `UNetConnection` / `UControlChannel`), read from the first real packets.
//
// With Oodle off (the hotfix `bEnableOodle=false`) and AES idle, a client packet is: 2 handler bits (stateless
// flag 0, AES flag 0), a 14-bit packet id, then bunches / acks until the data ends. An ack is `1` + a 14-bit
// packet id. A bunch is `0` (not an ack), bControl, [bOpen, bClose when control], [bDormant when closing],
// bIsReplicationPaused, bReliable, ChIndex (SerializeInt 10240), bHasPackageMapExports,
// bHasMustBeMappedGUIDs, bPartial, [bPartialInitial, bPartialFinal], [ChSequence (SerializeInt 1024) when
// reliable], [ChType (SerializeInt 8) when reliable or open], NumBits (SerializeInt 8192), then NumBits of data.
// Packet ids and reliable sequences are seeded from the handshake cookie (`w0`, `w1`, the two 14-bit words):
// the client's first packet id is `w1` and its first reliable sequence `(w1 & 1023) + 1`; the server's are `w0`
// and `(w0 & 1023) + 1`.

const MAX_PACKET_ID: u32 = 16384;
const MAX_CHANNELS: u32 = 10240;
const MAX_CHSEQUENCE: u32 = 1024;
const CHTYPE_MAX: u32 = 8;
const MAX_BUNCH_BITS: u32 = 8192;
/// Bits that follow an ack's packet id.
const ACK_EXTRA_BITS: usize = 9;

/// One bunch read from a client packet.
#[derive(Debug, Default, Clone)]
pub struct InBunch {
    pub control: bool,
    pub open: bool,
    pub close: bool,
    pub reliable: bool,
    pub channel: u32,
    pub sequence: u32,
    pub chtype: u32,
    pub data: Vec<bool>,
    /// The bunch carries package-map exports before its content.
    pub exports: bool,
    /// Part of a bunch too big for one packet: `partial_initial` starts it, `partial_final` ends it.
    pub partial: bool,
    pub partial_initial: bool,
    pub partial_final: bool,
}

/// What one client packet held.
#[derive(Debug, Default)]
pub struct InPacket {
    pub id: u32,
    pub acks: Vec<u32>,
    pub bunches: Vec<InBunch>,
}

pub fn parse_packet(bytes: &[u8]) -> Option<InPacket> {
    let mut r = BitReader::new(bytes)?;
    r.trim_terminator();
    let _handler_bits = r.bits(2)?;
    let mut out = InPacket { id: r.bits(14)? as u32, ..Default::default() };
    while r.remaining() > 0 {
        let start = r.remaining();
        let parsed = (|| -> Option<Option<InBunch>> {
            if r.bit()? {
                out.acks.push(r.bits(14)? as u32);
                // The 4.16 client follows each ack id with 9 more bits (all zero in what it sends).
                let _extra = r.bits(ACK_EXTRA_BITS)?;
                return Some(None);
            }
            let mut b = InBunch { control: r.bit()?, ..Default::default() };
            if b.control {
                b.open = r.bit()?;
                b.close = r.bit()?;
            }
            if b.close {
                let _dormant = r.bit()?;
            }
            let _paused = r.bit()?;
            b.reliable = r.bit()?;
            b.channel = r.int(MAX_CHANNELS)?;
            b.exports = r.bit()?;
            let _must_map = r.bit()?;
            // 4.16 order (`UNetConnection::ReceivedPacket`): bPartial, then the sequence (reliable bunches only), then the partial
            // initial/final bits. Read the other way round, the parts of a split bunch got scrambled sequences and flags, and a
            // shotgun's shot (ten pellets, too big for one packet) was dropped.
            b.partial = r.bit()?;
            if b.reliable {
                b.sequence = r.int(MAX_CHSEQUENCE)?;
            }
            if b.partial {
                b.partial_initial = r.bit()?;
                b.partial_final = r.bit()?;
            }
            if b.reliable || b.open {
                b.chtype = r.int(CHTYPE_MAX)?;
            }
            let n = r.int(MAX_BUNCH_BITS)? as usize;
            if n > r.remaining() {
                return None;
            }
            b.data = (0..n).map(|_| r.bit()).collect::<Option<Vec<bool>>>()?;
            Some(Some(b))
        })();
        match parsed {
            Some(Some(b)) => out.bunches.push(b),
            Some(None) => {}
            None => break,
        }
        if r.remaining() >= start {
            break;
        }
    }
    Some(out)
}

/// One RPC a client sent inside a content block: the object it is for (`None`: the channel's actor; else a sub-object's guid), the field
/// index and its parameter bits.
#[derive(Debug, Clone, PartialEq)]
pub struct InRpc {
    pub object: Option<u32>,
    pub field: u32,
    pub params: Vec<bool>,
}

/// Every RPC in a client bunch on an actor channel. A bunch holds content blocks one after another: `bHasRepLayout`, `bIsActor`, for a
/// sub-object its guid and `bStablyNamed` (and the class when not), then the payload size and the payload. A payload without a rep layout
/// holds fields: the index (`SerializeInt` up to `max_index + 1`), the parameter size, the parameters. `max_index` is the class's highest
/// net index (the ability system's is 51).
pub fn rpcs_in_bunch(bits: &[bool], max_index: u32) -> Vec<InRpc> {
    rpcs_in_bunch_with(bits, max_index, false)
}

/// [`rpcs_in_bunch`] for a bunch that may start with package-map exports.
pub fn rpcs_in_bunch_with(bits: &[bool], max_index: u32, exports: bool) -> Vec<InRpc> {
    rpcs_in(bits, max_index, exports, true)
}

/// RPCs in a bunch a CLIENT sent: in 4.16 only the server writes the "stably named" bit (and the class) after a sub-object's guid
/// (`UActorChannel::WriteContentBlockHeader`), so a client's block goes straight from the guid to the payload size.
pub fn rpcs_from_client(bits: &[bool], max_index: u32, exports: bool) -> Vec<InRpc> {
    rpcs_in(bits, max_index, exports, false)
}

fn rpcs_in(bits: &[bool], max_index: u32, exports: bool, server_written: bool) -> Vec<InRpc> {
    let mut out = Vec::new();
    let mut r = BitCursor::new(bits);
    if exports && read_exports(&mut r).is_none() {
        return out;
    }
    while r.remaining() > 8 {
        let Some(has_rep) = r.bit() else { break };
        let Some(is_actor) = r.bit() else { break };
        let mut object = None;
        if !is_actor {
            let Some(guid) = r.packed() else { break };
            object = Some(guid);
            if server_written {
                let Some(stably) = r.bit() else { break };
                if !stably && r.packed().is_none() {
                    break;
                }
            }
        }
        let Some(size) = r.packed() else { break };
        let Some(payload) = r.take(size as usize) else { break };
        if has_rep {
            continue;
        }
        let mut f = BitCursor::new(&payload);
        while f.remaining() > 0 {
            let Some(field) = f.int(max_index + 1) else { break };
            let Some(n) = f.packed() else { break };
            let Some(params) = f.take(n as usize) else { break };
            out.push(InRpc { object, field, params });
        }
    }
    out
}

/// `UPackageMapClient::InternalLoadObject`: a packed guid; with `exporting` (an exports section) or for the default guid 1 (how a client
/// names an object it has no guid for) export flags follow, and with a path the outer (recursively), the name and maybe a checksum.
/// Returns the guid and the path read (empty when none was sent).
pub fn load_object(r: &mut BitCursor, exporting: bool) -> Option<(u32, String)> {
    let guid = r.packed()?;
    if guid == 0 {
        return Some((0, String::new()));
    }
    if exporting || guid == 1 {
        let flags = r.bits(8)? as u8;
        if flags & 1 != 0 {
            let (outer_guid, outer) = load_object(r, exporting)?;
            let name = read_fstring(r)?;
            if flags & 4 != 0 {
                r.bits(32)?;
            }
            // An outer the client names only by a guid the server gave it (a level the server exported) is kept as `#guid`, so the
            // path can still be resolved (`Conn::resolve_path`).
            let outer = if outer.is_empty() && outer_guid > 1 { format!("#{outer_guid}") } else { outer };
            let path = if outer.is_empty() { name } else { format!("{outer}.{name}") };
            return Some((guid, path));
        }
    }
    Some((guid, String::new()))
}

/// An FString in a bit stream (length, then bytes or UTF-16 units).
pub fn read_fstring(r: &mut BitCursor) -> Option<String> {
    let n = r.bits(32)? as u32 as i32;
    if n == 0 {
        return Some(String::new());
    }
    if n < 0 {
        let units: Option<Vec<u16>> = (0..(-n) as usize).map(|_| r.bits(16).map(|v| v as u16)).collect();
        return Some(String::from_utf16_lossy(&units?).trim_end_matches('\0').to_string());
    }
    if n > 4096 {
        return None;
    }
    let bytes: Option<Vec<u8>> = (0..n as usize).map(|_| r.bits(8).map(|v| v as u8)).collect();
    Some(String::from_utf8_lossy(&bytes?).trim_end_matches('\0').to_string())
}

/// Skips a bunch's package-map exports section (`ReceiveNetGUIDBunch`) and returns the objects it named.
pub fn read_exports(r: &mut BitCursor) -> Option<Vec<(u32, String)>> {
    if r.bit()? {
        return None; // a rep-layout export: not sent by these clients
    }
    let count = r.bits(32)?;
    if count > 1024 {
        return None;
    }
    (0..count).map(|_| load_object(r, true)).collect()
}

/// One shot as the client reports it in `ServerAbilityRPCBatch` (ability system field 32): the ability's spec handle and the first
/// target data's hit result (where it hit, where the trace started, and what it hit: a guid the server gave it, or the default guid 1 with
/// the path of a placed object such as the landscape).
#[derive(Debug, Clone, PartialEq)]
pub struct Shot {
    pub handle: i32,
    pub hit_at: (f32, f32, f32),
    pub from: (f32, f32, f32),
    pub actor: u32,
    pub actor_path: String,
    /// The hit surface's normal (`FHitResult.Normal`, three 16-bit fixed components); zero when not decoded.
    pub normal: (f32, f32, f32),
    /// The hit's physical material, as the client names it (a weak spot's is `WeakSpot_Wood`, `_Stone` or `_Metal`).
    pub material: String,
    /// How many target data entries the batch carried (a shotgun sends one per pellet; the first is the one decoded).
    pub hits: u32,
}

/// Decodes `ServerAbilityRPCBatch(FServerAbilityRPCBatch)` parameters, read from the 1.8.1 client: the parameter's "not default" bit, the
/// spec handle (int32), the prediction key (valid bit; base bit, current int16, base int16 when set), one more bit, the target data handle
/// (count byte; per entry the script struct, then for `FortGameplayAbilityTargetData_SingleTargetHit` the hit result:
/// `FHitResult::NetSerialize`, flags (7 bits), time, Location and the trace ends as `SerializePackedVector<1,20>`, the normals as 3 x 16
/// fixed bits, optional penetration depth and item, then PhysMaterial, Actor, Component).
pub fn decode_shot(params: &[bool]) -> Option<Shot> {
    let mut r = BitCursor::new(params);
    if !r.bit()? {
        return None;
    }
    let handle = r.bits(32)? as u32 as i32;
    if r.bit()? {
        let has_base = r.bit()?;
        r.bits(16)?;
        if has_base {
            r.bits(16)?;
        }
    }
    r.bit()?;
    read_target_hit(&mut r, handle)
}

/// Decodes `ServerSetReplicatedTargetData(AbilityHandle, AbilityOriginalPredictionKey, ReplicatedTargetDataHandle, ApplicationTag,
/// CurrentPredictionKey)` parameters (ability system field 45: how a melee swing - the pickaxe - reports its hit). Each parameter has
/// its "not default" bit; the handle, the prediction key and the target data handle are as in [`decode_shot`].
pub fn decode_target_data_rpc(params: &[bool]) -> Option<Shot> {
    let mut r = BitCursor::new(params);
    let handle = if r.bit()? { r.bits(32)? as u32 as i32 } else { 0 };
    // AbilityOriginalPredictionKey: its "not default" bit, then FPredictionKey's own (valid, has base, current int16, base int16)
    // and one more bit, as in the batch; without that bit every real pickaxe hit read as "not a hit" (a dump of real swings on a
    // house wall: valid, no base, current 2, then 0, then the target data's "not default" bit, one target, its struct by path).
    if r.bit()? {
        if r.bit()? {
            let has_base = r.bit()?;
            r.bits(16)?;
            if has_base {
                r.bits(16)?;
            }
        }
        r.bit()?;
    }
    if !r.bit()? {
        return None;
    }
    read_target_hit(&mut r, handle)
}

/// A target data handle's first `FortGameplayAbilityTargetData_SingleTargetHit` (count byte, script struct, `FHitResult`).
fn read_target_hit(r: &mut BitCursor, handle: i32) -> Option<Shot> {
    let count = r.bits(8)?;
    if count == 0 {
        return None;
    }
    let mut r = r;
    let (_, kind) = load_object(&mut r, false)?;
    if !kind.ends_with("SingleTargetHit") {
        return None;
    }
    let flags = r.bits(7)?;
    r.bits(32)?; // time
    let quantized = |r: &mut BitCursor| -> Option<(f32, f32, f32)> { r.vector(1.0, 20) };
    let hit_at = quantized(&mut r)?;
    // `SerializeFixedVector<1, 16>`: each component as (value * 32767 + 32768) in 16 bits.
    let mut fixed = || -> Option<f32> { Some((r.bits(16)? as f32 - 32768.0) / 32767.0) };
    let normal = (fixed()?, fixed()?, fixed()?);
    if flags & 4 == 0 {
        quantized(&mut r)?; // impact point
    }
    if flags & 8 == 0 {
        r.bits(48)?; // impact normal
    }
    let from = quantized(&mut r)?;
    quantized(&mut r)?; // trace end
    if flags & 64 == 0 {
        r.bits(32)?; // penetration depth
    }
    if flags & 16 == 0 {
        r.bits(32)?; // item
    }
    let (_, material) = load_object(&mut r, false)?; // physical material
    let (actor, actor_path) = load_object(&mut r, false)?;
    Some(Shot { handle, hit_at, from, actor, actor_path, normal, material, hits: count as u32 })
}

/// The ability system's RPCs by net index (1.8.1, from the client's class net cache).
pub fn ability_rpc_name(field: u32) -> &'static str {
    match field {
        32 => "ServerAbilityRPCBatch",
        33 => "ServerCancelAbility",
        34 => "ServerCurrentMontageJumpToSectionName",
        35 => "ServerCurrentMontageSetNextSectionName",
        36 => "ServerCurrentMontageSetPlayRate",
        38 => "ServerEndAbility",
        41 => "ServerSetInputPressed",
        42 => "ServerSetInputReleased",
        43 => "ServerSetReplicatedEvent",
        44 => "ServerSetReplicatedEventWithPayload",
        45 => "ServerSetReplicatedTargetData",
        46 => "ServerSetReplicatedTargetDataCancelled",
        47 => "ServerTryActivateAbility",
        48 => "ServerTryActivateAbilityWithEventData",
        _ => "?",
    }
}

/// Reads the content block of a client bunch on an actor channel: (has rep layout, is actor, payload bits, first RPC
/// field index when the block holds no properties).
pub fn decode_content_block(bits: &[bool]) -> Option<(bool, bool, u32, Option<u32>)> {
    let mut pos = 0usize;
    let mut next = |n: usize| -> Option<u64> {
        if pos + n > bits.len() {
            return None;
        }
        let v = (0..n).fold(0u64, |a, i| a | ((bits[pos + i] as u64) << i));
        pos += n;
        Some(v)
    };
    let has_rep = next(1)? == 1;
    let is_actor = next(1)? == 1;
    // packed payload size
    let mut size = 0u32;
    let mut shift = 0u32;
    loop {
        let byte = next(8)? as u32;
        // A packed integer is at most five bytes; anything longer is not a content block, and must not panic the server.
        if shift > 28 {
            return None;
        }
        size |= (byte >> 1) << shift;
        shift += 7;
        if byte & 1 == 0 {
            break;
        }
    }
    let field = if !has_rep { next(8).map(|v| v as u32) } else { None };
    Some((has_rep, is_actor, size, field))
}

/// A bit cursor over a received bunch (least significant bit first, like the writer).
pub struct BitCursor<'a> {
    bits: &'a [bool],
    pos: usize,
}

impl<'a> BitCursor<'a> {
    pub fn new(bits: &'a [bool]) -> Self {
        Self { bits, pos: 0 }
    }

    pub fn remaining(&self) -> usize {
        self.bits.len().saturating_sub(self.pos)
    }

    pub fn take(&mut self, n: usize) -> Option<Vec<bool>> {
        if self.pos + n > self.bits.len() {
            return None;
        }
        let v = self.bits[self.pos..self.pos + n].to_vec();
        self.pos += n;
        Some(v)
    }
    pub fn bit(&mut self) -> Option<bool> {
        let b = *self.bits.get(self.pos)?;
        self.pos += 1;
        Some(b)
    }
    pub fn bits(&mut self, n: usize) -> Option<u64> {
        let mut v = 0u64;
        for i in 0..n {
            v |= (self.bit()? as u64) << i;
        }
        Some(v)
    }
    /// `SerializeInt(value, max)`: the mirror of [`BitWriter::int`].
    pub fn int(&mut self, max: u32) -> Option<u32> {
        let (mut v, mut mask) = (0u32, 1u32);
        while mask < max && v + mask < max {
            if self.bit()? {
                v |= mask;
            }
            mask = mask.checked_mul(2)?;
        }
        Some(v)
    }
    /// `SerializeIntPacked`.
    pub fn packed(&mut self) -> Option<u32> {
        let (mut v, mut shift) = (0u32, 0u32);
        loop {
            let byte = self.bits(8)? as u32;
            if shift > 28 {
                return None;
            }
            v |= (byte >> 1) << shift;
            shift += 7;
            if byte & 1 == 0 {
                return Some(v);
            }
        }
    }
    /// `SerializePackedVector<scale, max_bits>`.
    pub fn vector(&mut self, scale: f32, max_bits: u32) -> Option<(f32, f32, f32)> {
        let bits = self.int(max_bits)?;
        if bits > 28 {
            return None;
        }
        let bias = 1i64 << (bits + 1);
        let max = 1u32 << (bits + 2);
        let mut c = [0f32; 3];
        for slot in c.iter_mut() {
            *slot = ((self.int(max)? as i64 - bias) as f32) / scale;
        }
        Some((c[0], c[1], c[2]))
    }
}

/// The function a client bunch calls on an actor channel (the content block holds no properties): its field index (with
/// `max_index` the class's highest net index) and the bits of its parameters.
pub fn rpc_call(bits: &[bool], max_index: u32) -> Option<(u32, Vec<bool>)> {
    let mut r = BitCursor::new(bits);
    if r.bit()? {
        return None; // properties, not a function call
    }
    r.bit()?; // is actor
    r.packed()?; // payload size
    let field = r.int(max_index + 1)?;
    let count = r.packed()? as usize;
    let mut params = Vec::with_capacity(count.min(4096));
    for _ in 0..count.min(4096) {
        params.push(r.bit()?);
    }
    Some((field, params))
}

fn split_actor_rpc_bunch(bunch: &InBunch, max_index: u32) -> Option<Vec<InBunch>> {
    if bunch.control || bunch.open || bunch.close || bunch.exports || bunch.partial {
        return None;
    }
    let mut cursor = BitCursor::new(&bunch.data);
    let mut calls = Vec::new();
    while cursor.remaining() > 0 {
        if cursor.bit()? || !cursor.bit()? {
            return None;
        }
        let payload_size = cursor.packed()? as usize;
        let payload = cursor.take(payload_size)?;
        let mut fields = BitCursor::new(&payload);
        while fields.remaining() > 0 {
            let field = fields.int(max_index + 1)?;
            let size = fields.packed()? as usize;
            let parameters = fields.take(size)?;
            let mut writer = BitWriter::default();
            for bit in parameters {
                writer.bit(bit);
            }
            let data = rpc_bunch(bunch.sequence, bunch.channel, field, max_index, &writer).data;
            calls.push(InBunch { data: (0..data.len_bits()).map(|index| data.bit_at(index)).collect(), ..bunch.clone() });
        }
    }
    (calls.len() > 1).then_some(calls)
}

pub fn server_move_timestamp(params: &[bool]) -> Option<f32> {
    let mut r = BitCursor::new(params);
    if !r.bit()? {
        return Some(0.0);
    }
    Some(f32::from_bits(r.bits(32)? as u32))
}

pub fn server_move_location(params: &[bool]) -> Option<(f32, f32, f32)> {
    let mut r = BitCursor::new(params);
    if r.bit()? {
        r.bits(32)?;
    }
    if r.bit()? {
        r.vector(10.0, 24)?;
    }
    if !r.bit()? {
        return None;
    }
    r.vector(100.0, 30)
}

/// The view pitch and yaw (degrees) a `ServerMove` / `ServerMoveNoBase` carries: after ClientLoc come CompressedMoveFlags (u8),
/// ClientRoll (u8) and View (u32: yaw in the high 16 bits, pitch in the low 16), each behind its "not default" bit.
pub fn server_move_view(params: &[bool]) -> Option<(f32, f32)> {
    let mut r = BitCursor::new(params);
    if r.bit()? {
        r.bits(32)?;
    }
    if r.bit()? {
        r.vector(10.0, 24)?;
    }
    if r.bit()? {
        r.vector(100.0, 30)?;
    }
    for _ in 0..2 {
        if r.bit()? {
            r.bits(8)?;
        }
    }
    if !r.bit()? {
        return Some((0.0, 0.0));
    }
    let view = r.bits(32)? as u32;
    let pitch = (view & 0xffff) as f32 * 360.0 / 65536.0;
    let yaw = (view >> 16) as f32 * 360.0 / 65536.0;
    Some((pitch, yaw))
}

/// The view yaw alone (degrees). Prefer [`server_move_view`] when pitch is needed for cross-play.
pub fn server_move_view_yaw(params: &[bool]) -> Option<f32> {
    server_move_view(params).map(|(_, yaw)| yaw)
}

/// The newer of a dual move's two time stamps (its `TimeStamp`, after TimeStamp0, InAccel0, PendingFlags and View0).
pub fn server_move_dual_timestamp(params: &[bool]) -> Option<f32> {
    let mut r = BitCursor::new(params);
    if r.bit()? {
        r.bits(32)?;
    }
    if r.bit()? {
        r.vector(10.0, 24)?;
    }
    if r.bit()? {
        r.bits(8)?;
    }
    if r.bit()? {
        r.bits(32)?;
    }
    if !r.bit()? {
        return Some(0.0);
    }
    Some(f32::from_bits(r.bits(32)? as u32))
}

/// `ServerMoveDual` / `ServerMoveDualNoBase` (Pawn fields 30 and 32): an old move then the new one. Parameters (each behind a
/// "not the default" bit): TimeStamp0, InAccel0, PendingFlags (u8), View0 (u32), TimeStamp, InAccel, ClientLoc.
pub fn server_move_dual_location(params: &[bool]) -> Option<(f32, f32, f32)> {
    let mut r = BitCursor::new(params);
    if r.bit()? {
        r.bits(32)?;
    }
    if r.bit()? {
        r.vector(10.0, 24)?;
    }
    if r.bit()? {
        r.bits(8)?;
    }
    if r.bit()? {
        r.bits(32)?;
    }
    if r.bit()? {
        r.bits(32)?;
    }
    if r.bit()? {
        r.vector(10.0, 24)?;
    }
    if !r.bit()? {
        return None;
    }
    r.vector(100.0, 30)
}

/// An `FName` RPC parameter (a "not the default" bit, then: a "hard-coded engine name" bit, an FString and the name number).
pub fn read_fname(r: &mut BitCursor) -> Option<String> {
    if !r.bit()? {
        return None;
    }
    if r.bit()? {
        return None; // a hard-coded engine name: an index, not text
    }
    let len = r.bits(32)? as i32;
    if !(1..=128).contains(&len) {
        return None;
    }
    let mut bytes = Vec::new();
    for _ in 0..len {
        bytes.push(r.bits(8)? as u8);
    }
    r.bits(32)?; // the name number
    bytes.pop(); // the terminator
    Some(String::from_utf8_lossy(&bytes).to_string())
}

/// The emote a chat command (`/dance`, `/ridethepony`, `/hoppin dih`, in the lobby) or the emote key (an item definition, `EID_DanceMoves`,
/// `EID_RideThePony_Athena`, `EID_Hoppin`) names.
pub fn emote_for(name: &str) -> Option<&'static Asset> {
    let name = name.trim().trim_start_matches('/').trim().to_ascii_lowercase();
    let name = name.strip_prefix("eid_").unwrap_or(&name);
    let name = name.strip_suffix("_athena").unwrap_or(name);
    match name {
        "dance" | "dancemoves" => Some(&EMOTE_DANCE),
        "ridethepony" | "pony" => Some(&EMOTE_PONY),
        "hoppin" | "hoppindih" | "hoppin dih" => Some(&EMOTE_HOPPIN_DIH),
        _ => None,
    }
}

/// The emote item a `ServerPlayEmoteItem` names: the client sends the item definition as an object reference with its path (the
/// server has never told it the item's guid), so the `EID_...` name is in the parameters as text, at any bit offset.
pub fn emote_item_name(params: &[bool]) -> Option<String> {
    for shift in 0..8 {
        let bytes: Vec<u8> = params[shift..].chunks_exact(8).map(|c| c.iter().enumerate().fold(0u8, |b, (i, &bit)| b | ((bit as u8) << i))).collect();
        if let Some(at) = bytes.windows(4).position(|w| w == b"EID_") {
            let name: String = bytes[at..].iter().take_while(|b| b.is_ascii_alphanumeric() || **b == b'_').map(|&b| b as char).collect();
            return Some(name);
        }
    }
    None
}

/// The account id the game server runs for (the one account the services hold).
const ACCOUNT_ID: &str = "00000000000000000000000000000001";

/// An `FUniqueNetIdRepl` value in the wire formats UE 4.16/4.17 use (see `RETRORA_GS_UID`); `None` for 0. Variant 11 is the one that matches the client's own reader (int32 size, then an FString): no desync, and the client then finds valid player info in the match (default). Variants 1-10 desync or crash.
pub fn unique_net_id(variant: u32, id: &str) -> Option<BitWriter> {
    let mut w = BitWriter::default();
    match variant {
        1 => {
            w.byte(0); // EncodingFlags: not encoded, not empty
            w.byte(0); // type hash 0: the default online subsystem
            w.fstring(id);
        }
        2 => {
            w.byte(0);
            w.fstring(id);
        }
        3 => w.fstring(id),
        // 4.16 not-encoded form: flags, then the type name, then the id, both as strings.
        4 => {
            w.byte(0);
            w.fstring("epic");
            w.fstring(id);
        }
        5 => {
            w.byte(0);
            w.fstring("MCP");
            w.fstring(id);
        }
        6 => {
            w.byte(0);
            w.fstring("NULL");
            w.fstring(id);
        }
        // The type as an FName (valid bit, not-hard-coded bit, string, number) instead of a string.
        7 => {
            w.byte(0);
            w.bit(true);
            w.bit(false);
            w.fstring("NULL");
            w.bits(0, 32);
            w.fstring(id);
        }
        // Encoded: flags 1, then the id as a byte array (count + bytes).
        8 | 9 => {
            w.byte(if variant == 8 { 1 } else { 0x09 });
            let bytes: Vec<u8> = (0..id.len() / 2).filter_map(|i| u8::from_str_radix(&id[i * 2..i * 2 + 2], 16).ok()).collect();
            w.bits(bytes.len() as u64, 32);
            w.bytes(&bytes);
        }
        // What the client's own reader does (disassembled: slot 11 of TCppStructOps<FUniqueNetIdRepl> -> 0x22a3f00): an int32 size, and when it is
        // positive the id as an FString.
        11 => {
            w.bits(id.len() as u64, 32);
            w.fstring(id);
        }
        // Encoded with the count as one byte.
        10 => {
            w.byte(1);
            let bytes: Vec<u8> = (0..id.len() / 2).filter_map(|i| u8::from_str_radix(&id[i * 2..i * 2 + 2], 16).ok()).collect();
            w.byte(bytes.len() as u8);
            w.bytes(&bytes);
        }
        _ => return None,
    }
    Some(w)
}

/// A data section read as bytes (the control messages are byte aligned within the bunch).
fn bits_to_bytes(bits: &[bool]) -> Vec<u8> {
    bits.chunks(8).map(|c| c.iter().enumerate().fold(0u8, |a, (i, b)| a | ((*b as u8) << i))).collect()
}

/// One bunch to send.
#[derive(Clone)]
pub struct OutBunch {
    pub channel: u32,
    /// Opens the channel; writes the control bit and the open bit.
    pub open: bool,
    /// Closes the channel (the actor is destroyed on the client): a control bunch with only the close bit.
    pub close: bool,
    /// `data` carries a must-be-mapped list after its exports: the client holds the bunch until those objects have loaded.
    pub must_map: bool,
    pub exports: bool,
    pub sequence: u32,
    pub chtype: u32,
    pub data: BitWriter,
}

/// Builds a server packet: handler bits, packet id, acks, then reliable bunches.
pub fn build_packet_with(id: u32, acks: &[u32], bunches: &[OutBunch]) -> Vec<u8> {
    let parts: Vec<(&OutBunch, Option<(bool, bool)>)> = bunches.iter().map(|b| (b, None)).collect();
    build_packet_parts(id, acks, &parts)
}

/// The most data bits one bunch carries before it is sent in parts: a client takes packets of at most 1024 bytes (its bunch size
/// field is `MAX_BUNCH_BITS`), so a bigger bunch arrived corrupt and the reliable bunches after it on its channel waited forever.
/// A multiple of 8: every part but the last must be whole bytes.
pub const SPLIT_BITS: usize = 6992;

/// A bunch too big for one packet, in parts as `UChannel::SendBunch` sends it: consecutive sequence numbers from the bunch's own,
/// at most [`SPLIT_BITS`] each. A client reads the package-map exports of every raw part before it joins them (a part cut through
/// the export list failed with "Bunch.IsError() after ReceiveNetGUIDBunch"), so the exported objects go whole, each part with its
/// own export header for the ones it carries; the rest of the bunch (must-be-mapped list and content) fills the parts after them,
/// whole bytes in every part but the last. Open and must-be-mapped ride on every part (as the engine copies them), the close on the
/// last. Each part is (bunch, Some((initial, final))).
pub fn split_bunch(b: &OutBunch) -> Vec<(OutBunch, Option<(bool, bool)>)> {
    let bits = bits_of(&b.data);
    if bits.len() <= SPLIT_BITS {
        return vec![(b.clone(), None)];
    }
    let mut objects: Vec<Vec<bool>> = Vec::new();
    let mut content_from = 0;
    if b.exports {
        let mut r = BitCursor::new(&bits);
        let read = (|| {
            if r.bit()? {
                return None; // a RepLayout export: never made here
            }
            let n = r.bits(32)? as usize;
            for _ in 0..n {
                let from = r.pos;
                load_object(&mut r, true)?;
                objects.push(bits[from..r.pos].to_vec());
            }
            Some(r.pos)
        })();
        match read {
            Some(p) if objects.iter().all(|o| o.len() + 33 <= SPLIT_BITS) => content_from = p,
            _ => return vec![(b.clone(), None)],
        }
    }
    let content = &bits[content_from..];
    let mut pieces: Vec<(Vec<&Vec<bool>>, std::ops::Range<usize>)> = Vec::new();
    let (mut next_object, mut next_bit) = (0, 0);
    while next_object < objects.len() || next_bit < content.len() || pieces.is_empty() {
        let mut room = SPLIT_BITS;
        let mut mine: Vec<&Vec<bool>> = Vec::new();
        if next_object < objects.len() {
            room -= 33; // bHasRepLayoutExport and the count
            while next_object < objects.len() && objects[next_object].len() <= room {
                room -= objects[next_object].len();
                mine.push(&objects[next_object]);
                next_object += 1;
            }
        }
        // A part with exports carries nothing else: the client appends a part's data after its exports from the byte the exports
        // end in (`GetDataPosChecked`, whose alignment check a shipping build leaves out), so content behind exports that end
        // mid-byte arrives shifted. The engine sends exports in parts of their own too (`AppendExportBunches`).
        let left = content.len() - next_bit;
        let take = if !mine.is_empty() {
            0
        } else if left <= room {
            left
        } else {
            room / 8 * 8
        };
        pieces.push((mine, next_bit..next_bit + take));
        next_bit += take;
    }
    let n = pieces.len();
    pieces
        .into_iter()
        .enumerate()
        .map(|(k, (mine, range))| {
            let mut data = BitWriter::default();
            if !mine.is_empty() {
                data.bit(false);
                data.bits(mine.len() as u64, 32);
                for o in &mine {
                    for &bit in o.iter() {
                        data.bit(bit);
                    }
                }
            }
            for &bit in &content[range] {
                data.bit(bit);
            }
            let part = OutBunch {
                channel: b.channel,
                open: b.open,
                close: b.close && k == n - 1,
                must_map: b.must_map,
                exports: !mine.is_empty(),
                sequence: (b.sequence + k as u32) % MAX_CHSEQUENCE,
                chtype: b.chtype,
                data,
            };
            (part, Some((k == 0, k == n - 1)))
        })
        .collect()
}

/// [`build_packet_with`] where a bunch may be one part of a split one: `Some((initial, final))` sets bPartial and, after the
/// sequence, bPartialInitial / bPartialFinal (the 4.16 order).
pub fn build_packet_parts(id: u32, acks: &[u32], bunches: &[(&OutBunch, Option<(bool, bool)>)]) -> Vec<u8> {
    let mut w = BitWriter::default();
    w.bits(0, 2);
    w.bits(id as u64 % MAX_PACKET_ID as u64, 14);
    for a in acks {
        w.bit(true);
        w.bits(*a as u64 % MAX_PACKET_ID as u64, 14);
        w.bits(0, ACK_EXTRA_BITS);
    }
    for (b, part) in bunches {
        w.bit(false); // not an ack
        w.bit(b.open || b.close); // bControl: set for an open or close bunch
        if b.open || b.close {
            w.bit(b.open); // bOpen
            w.bit(b.close); // bClose
        }
        if b.close {
            w.bit(false); // bDormant: read only after a close
        }
        w.bit(false); // bIsReplicationPaused
        w.bit(true); // bReliable
        w.int(b.channel, MAX_CHANNELS);
        w.bit(b.exports); // bHasPackageMapExports
        w.bit(b.must_map); // bHasMustBeMappedGUIDs
        w.bit(part.is_some()); // bPartial
        w.int(b.sequence % MAX_CHSEQUENCE, MAX_CHSEQUENCE);
        if let Some((initial, last)) = part {
            w.bit(*initial);
            w.bit(*last);
        }
        w.int(b.chtype, CHTYPE_MAX);
        w.int(b.data.len_bits() as u32, MAX_BUNCH_BITS);
        w.append(&b.data);
    }
    w.finish_connection()
}

/// Builds a packet of reliable control-channel messages (kept for the tests and the control path).
pub fn build_packet(id: u32, acks: &[u32], bunches: &[(u32, Vec<u8>)]) -> Vec<u8> {
    let out: Vec<OutBunch> = bunches
        .iter()
        .map(|(sequence, payload)| {
            let mut data = BitWriter::default();
            data.bytes(payload);
            OutBunch { channel: 0, open: false, close: false, must_map: false, exports: false, sequence: *sequence, chtype: 1, data }
        })
        .collect();
    build_packet_with(id, acks, &out)
}

/// The most bits one server packet carries: the client reads at most 1024 bytes of a datagram and drops the rest, so the bunches past
/// that were lost, and the reliable ones after them on their channel then waited forever ("Too many reliable messages queued up").
pub const PACKET_BITS: usize = 7_900;
/// A bunch header's bits at most (ack bit, control/open/close/dormant, paused, reliable, channel, exports, must-map, partial and its two
/// flags, sequence, type, size).
const BUNCH_HEADER_BITS: usize = 56;
/// An unacknowledged reliable bunch goes again after this long (an implied loss, a later packet acknowledged first, sends it at once).
const RESEND_AFTER: std::time::Duration = std::time::Duration::from_millis(600);
/// At most this many reliable bunches wait for an acknowledgement; past it (a client that has stopped answering) the oldest are dropped.
const MAX_UNACKED: usize = 20_000;
/// Soft window for newly sent reliable bunches. Past this, further actor bunches wait in [`Conn::pending_out`] until
/// acks free slots. The bus floor-loot dump (~1300 pickups) used to push `unacked` to 1536 in one tick and starve ServerMove.
const SOFT_UNACKED: usize = 256;
/// When already at [`SOFT_UNACKED`], still ship up to this many fresh same-tick bunches (bus / pawn) so they are not stuck
/// behind held loot. A bulk flood larger than this is paced like anything else.
const FRESH_PRIORITY: usize = 16;

/// A reliable bunch sent and waiting for the client to acknowledge its packet (`UChannel::OutRec`): the engine sends every
/// reliable bunch again until it is acknowledged, and a client that never gets one holds every later bunch on that channel. Over
/// the internet a few packets are always lost, so without this an online match stalled: the pawn never arrived, or stopped moving.
#[derive(Clone)]
struct Unacked {
    packet: u32,
    sent: std::time::Instant,
    bunch: OutBunch,
    part: Option<(bool, bool)>,
    /// Times it has gone again: each wait is twice the last (up to [`RESEND_MAX`]), so a client busy loading the map is not flooded.
    tries: u32,
}

/// The longest wait before an unacknowledged bunch goes again.
const RESEND_MAX: std::time::Duration = std::time::Duration::from_secs(5);

impl Unacked {
    fn overdue(&self) -> bool {
        self.sent.elapsed() >= (RESEND_AFTER * 2u32.pow(self.tries.min(4))).min(RESEND_MAX)
    }
}

/// Whether packet id `a` was sent before `b` (ids wrap at [`MAX_PACKET_ID`]).
fn packet_before(a: u32, b: u32) -> bool {
    let d = (b + MAX_PACKET_ID - a) % MAX_PACKET_ID;
    d != 0 && d < MAX_PACKET_ID / 2
}

/// `FArchive::SerializeIntPacked`: seven bits at a time, low first, the low bit of each byte meaning more.
pub fn packed(w: &mut BitWriter, mut v: u32) {
    loop {
        let mut b = ((v & 0x7f) << 1) as u8;
        v >>= 7;
        if v != 0 {
            b |= 1;
        }
        w.byte(b);
        if v == 0 {
            break;
        }
    }
}

/// Where an actor's archetype (its class default object) lives: the package and the object, each with the
/// static NetGUID the server gives it.
pub struct Arch {
    pub pkg_guid: u32,
    pub pkg: &'static str,
    pub guid: u32,
    pub name: &'static str,
}

pub const PLAYER_CONTROLLER: Arch = Arch { pkg_guid: 3, pkg: "/Game/Athena/Athena_PlayerController", guid: 5, name: "Default__Athena_PlayerController_C" };
pub const GAME_STATE: Arch = Arch { pkg_guid: 7, pkg: "/Game/Athena/Athena_GameState", guid: 9, name: "Default__Athena_GameState_C" };
pub const PLAYER_STATE_ZONE: Arch = Arch { pkg_guid: 11, pkg: "/Script/FortniteGame", guid: 13, name: "Default__FortPlayerStateZone" };
/// The PlayerState class the real Athena game mode uses (AFortGameModeAthena's native default; the Athena_GameMode blueprint does not
/// change it). It adds TeamIndex, Place and KillScore, which the Battle Royale death, victory and kill-feed screens read; with the
/// Zone class the death screen was Save the World's. Its base-class handles are the Zone class's (subclass properties come after).
pub const PLAYER_STATE_ATHENA: Arch = Arch { pkg_guid: 11, pkg: "/Script/FortniteGame", guid: 13, name: "Default__FortPlayerStateAthena" };

/// The PlayerState archetype for players and bots: the Athena one (`RETRORA_GS_PS_ZONE=1`: the Zone one, as before).
pub fn player_state_arch() -> &'static Arch {
    if std::env::var("RETRORA_GS_PS_ZONE").as_deref() == Ok("1") { &PLAYER_STATE_ZONE } else { &PLAYER_STATE_ATHENA }
}
pub const INVENTORY: Arch = Arch { pkg_guid: 11, pkg: "/Script/FortniteGame", guid: 19, name: "Default__FortInventory" };
pub const QUICK_BARS: Arch = Arch { pkg_guid: 11, pkg: "/Script/FortniteGame", guid: 21, name: "Default__FortQuickBars" };
pub const TIME_OF_DAY: Arch = Arch { pkg_guid: 23, pkg: "/Game/TimeOfDay/TODM/TODM_A", guid: 25, name: "Default__TODM_A_C" };
pub const AIRCRAFT: Arch = Arch { pkg_guid: 27, pkg: "/Game/Athena/Aircraft/AthenaAircraft", guid: 29, name: "Default__AthenaAircraft_C" };
pub const PICKAXE_WEAPON: Arch = Arch { pkg_guid: 35, pkg: "/Game/Weapons/FORT_Melee/Blueprints/Impact/B_Melee_Impact_Pickaxe_Athena", guid: 37, name: "Default__B_Melee_Impact_Pickaxe_Athena_C" };
pub const TEAM_INFO: Arch = Arch { pkg_guid: 11, pkg: "/Script/FortniteGame", guid: 61, name: "Default__FortTeamInfoAthena" };
/// The starter loadout (`RETRORA_GS_LOADOUT=1`, while shooting is being made to work): an assault rifle, its ammunition, the rifle's
/// weapon actor class and its fire ability (`PrimaryFireAbility` of the item definition, read from the 1.8.1 pak).
pub const RIFLE_ITEM: Asset = Asset { pkg_guid: 79, pkg: "/Game/Athena/Items/Weapons/WID_Assault_Auto_Athena_R_Ore_T03", guid: 81, name: "WID_Assault_Auto_Athena_R_Ore_T03" };
pub const RIFLE_AMMO: Asset = Asset { pkg_guid: 83, pkg: "/Game/Athena/Items/Ammo/AthenaAmmoDataBulletsMedium", guid: 85, name: "AthenaAmmoDataBulletsMedium" };
pub const RIFLE_WEAPON: Arch = Arch { pkg_guid: 87, pkg: "/Game/Weapons/FORT_Rifles/Blueprints/Assault/B_Assault_Auto_Athena", guid: 89, name: "Default__B_Assault_Auto_Athena_C" };
pub const RIFLE_FIRE_ABILITY: Asset = Asset { pkg_guid: 91, pkg: "/Game/Abilities/Weapons/Ranged/GA_Ranged_GenericDamage", guid: 93, name: "Default__GA_Ranged_GenericDamage_C" };
/// The fire ability's class (its blueprint's generated class, in the same package as the default object above).
pub const RIFLE_FIRE_ABILITY_CLASS: Asset = Asset { pkg_guid: 91, pkg: "/Game/Abilities/Weapons/Ranged/GA_Ranged_GenericDamage", guid: 109, name: "GA_Ranged_GenericDamage_C" };
/// The live instance of the fire ability (a dynamic sub-object of the PlayerState).
const RIFLE_ABILITY_INSTANCE: u32 = 44;

/// A dynamic sub-object of an open actor channel, created on the client from its class (`ReadContentBlockHeader`: not stably named, so the
/// class follows the object's guid), with no properties. The class is exported in the same bunch and must be loaded first.
pub fn dynamic_subobject_bunch(sequence: u32, channel: u32, guid: u32, class: &Asset) -> OutBunch {
    let mut d = BitWriter::default();
    d.bit(false); // bHasRepLayoutExport
    d.bits(1, 32);
    packed(&mut d, class.guid);
    d.byte(1);
    packed(&mut d, class.pkg_guid);
    d.byte(1);
    packed(&mut d, 0);
    d.fstring(class.pkg);
    d.fstring(class.name);
    let exports_bits = d.len_bits();
    let mut block = BitWriter::default();
    block.bit(false); // checksum
    packed(&mut block, 0); // no properties
    d.bit(true); // bHasRepLayout
    d.bit(false); // bIsActor
    packed(&mut d, guid);
    d.bit(false); // bStablyNamed: created from its class
    packed(&mut d, class.guid);
    packed(&mut d, block.len_bits() as u32);
    d.append(&block);
    let b = OutBunch { channel, open: false, close: false, must_map: false, exports: true, sequence, chtype: 2, data: d };
    with_must_map(b, exports_bits, &[class.guid, class.pkg_guid])
}

/// The rifle's item guid, its weapon actor (channel 14, guid 42), and the handle of its fire ability on the PlayerState's ability system.
const RIFLE_GUID: [u32; 4] = [11, 12, 13, 14];
const RIFLE_CHANNEL: u32 = 14;
const RIFLE_ACTOR: u32 = 42;
const RIFLE_ABILITY_HANDLE: i32 = 10;
/// The reload ability's spec handle (the weapon's ReloadAbilitySpecHandle, handle 30: its abilities replicate as Primary 28,
/// Secondary 29, Reload 30). The rifle's WID names no ReloadAbility, so it is the native default, `FortGameplayAbility_Reload`.
const RIFLE_RELOAD_HANDLE: i32 = 11;
pub const RELOAD_ABILITY: Asset = Asset { pkg_guid: 11, pkg: "/Script/FortniteGame", guid: 453, name: "Default__FortGameplayAbility_Reload" };
/// The reload ability is instanced and replicated like the fire ability: the client refuses it ("instanced ability is missing")
/// until the server makes its instance (a dynamic sub-object of the PlayerState, guid 46) and the spec names it.
pub const RELOAD_ABILITY_CLASS: Asset = Asset { pkg_guid: 11, pkg: "/Script/FortniteGame", guid: 455, name: "FortGameplayAbility_Reload" };
const RELOAD_ABILITY_INSTANCE: u32 = 46;
/// The assault rifle's magazine, and how long its reload takes (seconds).
const RIFLE_MAGAZINE: i32 = 30;
const RIFLE_RELOAD_SECONDS: f32 = 2.2;

/// An armed match (weapons that fire: the ability system, the pickaxe handed to the pawn): on in a match with bots (Retrora's
/// Fortnite settings), or forced by `RETRORA_GS_LOADOUT=1` / `=0`.
fn loadout() -> bool {
    match std::env::var("RETRORA_GS_LOADOUT").as_deref() {
        Ok("1") => true,
        Ok("0") => false,
        _ => super::gameplay::bots().enabled,
    }
}

/// The starter rifle and its ammo in the inventory from the start. Off: as in the real game a player has only the pickaxe on the
/// starter island and lands with nothing else (the owner, 2026-10-23: "we shouldnt land with weapons"); weapons come from the floor
/// loot. `RETRORA_GS_LOADOUT=1` (test runs) gives it again.
fn starter_rifle() -> bool {
    std::env::var("RETRORA_GS_LOADOUT").as_deref() == Ok("1")
}

/// The PlayerState's ability system (what makes weapons fire): on with the loadout, or by `RETRORA_GS_ASC=1` / `=0`.
fn ability_system() -> bool {
    match std::env::var("RETRORA_GS_ASC").as_deref() {
        Ok("1") => true,
        Ok("0") => false,
        _ => loadout(),
    }
}

/// The quick bar slot a `ServerActivateSlotInternal` asks for. Its parameters are not fully known yet: a slot other than the first shows as a
/// "not default" bit followed by a 32-bit value from 1 to 5, which is looked for; anything else is the first slot.
pub fn activated_slot(params: &[bool]) -> u32 {
    let value = |at: usize| (0..32).fold(0u64, |v, i| v | ((params[at + i] as u64) << i));
    (0..params.len().saturating_sub(32)).filter(|&i| params[i]).map(|i| value(i + 1)).find(|v| (1..=5).contains(v)).unwrap_or(0) as u32
}

/// A GameState update naming the level's MapInfo actor (handle 98). The export is the actor's path, outermost last: the actor (guid 99),
/// its level `PersistentLevel` (97), the World `Athena_Terrain` (111), the map package (95); static guids, each with the "has path" flag.
pub fn map_info_bunch(sequence: u32, channel: u32) -> OutBunch {
    let mut d = BitWriter::default();
    d.bit(false); // bHasRepLayoutExport
    d.bits(1, 32); // one exported object (its outers ride along)
    packed(&mut d, 99);
    d.byte(1);
    packed(&mut d, 97);
    d.byte(1);
    packed(&mut d, 111);
    d.byte(1);
    packed(&mut d, 95);
    d.byte(1);
    packed(&mut d, 0); // a package has no outer
    d.fstring("/Game/Athena/Maps/Athena_Terrain");
    d.fstring("Athena_Terrain"); // the World: a level's outer
    d.fstring("PersistentLevel");
    d.fstring("DefaultMapInfo_4");
    let mut block = BitWriter::default();
    block.bit(false); // checksum
    packed(&mut block, 98);
    packed(&mut block, 99);
    packed(&mut block, 0);
    d.bit(true); // bHasRepLayout
    d.bit(true); // bIsActor
    packed(&mut d, block.len_bits() as u32);
    d.append(&block);
    OutBunch { channel, open: false, close: false, must_map: false, exports: true, sequence, chtype: 2, data: d }
}

/// A placed actor of the map that the server names by its path (`data/map-actors-1.8.1.json`, made by `tools/map_actors.py`).
#[derive(Debug, Clone, PartialEq)]
pub struct MapActor {
    pub kind: String,
    pub class: String,
    pub package: String,
    pub world: String,
    pub name: String,
    pub location: Option<(f32, f32, f32)>,
    pub always_loaded: bool,
    /// Where the actor is in the world (its level's placement applied), when known.
    pub world_at: Option<(f32, f32, f32)>,
    /// For an actor inside a building level that foundations stream in: its world position under each such foundation.
    pub instances: Vec<(f32, f32, f32)>,
    /// For a building foundation: the levels it streams in (`AdditionalWorlds`, object paths).
    pub streams: Vec<String>,
}

/// The map's placed actors of one kind (`foundation`, `chest`, `floorloot`, `ammobox`, `playerstart`).
pub fn map_actors(kind: &str) -> Vec<MapActor> {
    map_actors_for("1.8.1", kind)
}

/// The placed actors of `build` (`"1.8.1"` Athena or `"28.01"` Helios) of one kind.
pub fn map_actors_for(build: &str, kind: &str) -> Vec<MapActor> {
    let table = match build {
        "28.01" => include_str!("../../data/map-actors-28.01.json"),
        _ => include_str!("../../data/map-actors-1.8.1.json"),
    };
    let doc: serde_json::Value = serde_json::from_str(table).unwrap_or(serde_json::Value::Null);
    let Some(list) = doc["actors"].as_array() else { return vec![] };
    list.iter()
        .filter(|a| a["kind"].as_str() == Some(kind))
        .filter_map(|a| {
            let loc = a["location"].as_array().and_then(|v| {
                let f: Vec<f32> = v.iter().filter_map(|x| x.as_f64().map(|x| x as f32)).collect();
                (f.len() == 3).then(|| (f[0], f[1], f[2]))
            });
            Some(MapActor {
                kind: kind.to_string(),
                class: a["class"].as_str()?.to_string(),
                package: a["package"].as_str()?.to_string(),
                world: a["world"].as_str()?.to_string(),
                name: a["name"].as_str()?.to_string(),
                location: loc,
                always_loaded: a["always_loaded"].as_bool().unwrap_or(false),
                world_at: a["world_location"].as_array().and_then(|v| {
                    let f: Vec<f32> = v.iter().filter_map(|x| x.as_f64().map(|x| x as f32)).collect();
                    (f.len() == 3).then(|| (f[0], f[1], f[2]))
                }),
                instances: a["instances"]
                    .as_array()
                    .map(|list| {
                        list.iter()
                            .filter_map(|p| {
                                let f: Vec<f32> = p.as_array()?.iter().filter_map(|x| x.as_f64().map(|x| x as f32)).collect();
                                (f.len() == 3).then(|| (f[0], f[1], f[2]))
                            })
                            .collect()
                    })
                    .unwrap_or_default(),
                streams: a["additional_worlds"]
                    .as_array()
                    .map(|v| v.iter().filter_map(|w| w.as_str().map(str::to_string)).collect())
                    .unwrap_or_default(),
            })
        })
        .collect()
}

/// Static NetGUIDs for placed actors and their outers (odd: static), handed out in order. Packages, their World and PersistentLevel get
/// one each, shared by every actor in that level.
pub struct StaticGuids {
    next: u32,
    levels: std::collections::HashMap<String, (u32, u32, u32)>,
}

impl StaticGuids {
    pub fn new(first: u32) -> Self {
        StaticGuids { next: first | 1, levels: std::collections::HashMap::new() }
    }

    fn take(&mut self) -> u32 {
        let g = self.next;
        self.next += 2;
        g
    }

    /// (package, world, level) guids for a map package, and whether this is the first time it is named (so its path must be sent).
    pub fn level(&mut self, package: &str) -> ((u32, u32, u32), bool) {
        if let Some(l) = self.levels.get(package) {
            return (*l, false);
        }
        let l = (self.take(), self.take(), self.take());
        self.levels.insert(package.to_string(), l);
        (l, true)
    }

    pub fn actor(&mut self) -> u32 {
        self.take()
    }
}

/// The open bunch of a level-placed actor: the export names it by its path (actor -> PersistentLevel -> World -> package, each a static
/// guid with the "has path" flag), and the spawn part is only its guid (a static guid is not "dynamic", so the client finds the actor it
/// already loaded instead of spawning one). Then the usual properties.
pub fn static_actor_bunch(sequence: u32, channel: u32, actor: &MapActor, guid: u32, level: (u32, u32, u32), props: &[(u32, BitWriter)]) -> OutBunch {
    let (pkg, world, persistent) = level;
    let mut d = BitWriter::default();
    d.bit(false); // bHasRepLayoutExport
    d.bits(1, 32);
    packed(&mut d, guid);
    d.byte(1);
    packed(&mut d, persistent);
    d.byte(1);
    packed(&mut d, world);
    d.byte(1);
    packed(&mut d, pkg);
    d.byte(1);
    packed(&mut d, 0);
    d.fstring(&actor.package);
    d.fstring(&actor.world);
    d.fstring("PersistentLevel");
    d.fstring(&actor.name);
    packed(&mut d, guid); // SerializeNewActor: a static guid, nothing else
    let mut block = BitWriter::default();
    block.bit(false); // checksum
    for (handle, value) in props {
        packed(&mut block, *handle);
        block.append(value);
    }
    packed(&mut block, 0);
    d.bit(true); // bHasRepLayout
    d.bit(true); // bIsActor
    packed(&mut d, block.len_bits() as u32);
    d.append(&block);
    OutBunch { channel, open: true, close: false, must_map: false, exports: true, sequence, chtype: 2, data: d }
}

/// What a foundation is sent with besides its level (`handle=bit` pairs): bHidden (1) cleared.
const FOUNDATION_PROPS: &str = "1=0";

/// `ABuildingFoundation::LevelToStream` (an FName), the foundation's only own replicated property in 1.8.1 (read from the client's
/// RepLayout: cmd 60, handle 57). There is no `bServerStreamedInLevel` yet in this build.
const FOUNDATION_LEVEL_TO_STREAM: u32 = 57;

/// The name a foundation's level is replicated under: a level instance's package, `/Temp<level package>_<instance>`. The 1.8.1 client
/// (BuildingFoundation.cpp, the function at RVA 0x47cf20) names its new streaming level by it, and loads the package between `/Temp`
/// and the last `_` (RVA 0x658230); any other form loads `None` ("trying to load invalid level None"). `instance` keeps the names unique.
fn level_to_stream(world: &str, instance: usize) -> String {
    let package = world.split('.').next().unwrap_or(world);
    format!("/Temp{package}_{instance}")
}

/// The storm's indicator (`FortSafeZoneIndicator`): the client draws the storm wall and the map circles from it.
/// A loot pickup on the ground (`AFortPickupAthena`, native).
pub const PICKUP: Arch = Arch { pkg_guid: 11, pkg: "/Script/FortniteGame", guid: 457, name: "Default__FortPickupAthena" };
/// Channels and dynamic actor guids for pickups: 60.. and 2900.. (even).
const PICKUP_CHANNEL: u32 = 1000;
const PICKUP_GUID: u32 = 6000;
/// The pawn's ServerHandlePickup(Pickup, InFlyTime, InStartDirection, bPlayPickupSound): FortPlayerPawn field 74.
const PAWN_SERVER_HANDLE_PICKUP: u32 = 74;

/// One entry of the player's inventory (FortInventory.Inventory). The client takes every update of that fast array as the whole
/// list: an update naming only the changed entry removed the others (the quickbar went empty, v48), so it is always sent whole.
#[derive(Clone, Copy)]
struct InvItem {
    id: i32,
    asset: &'static Asset,
    count: i32,
    guid: [u32; 4],
    loaded: i32,
}

/// A weapon the player picked up (not the starter rifle): its quickbar slot, its weapon actor (channel 3000+k, guid 9000+2k), its
/// fire and reload abilities (spec handles 40+2k / 41+2k, instances 9400+4k / 9402+4k) and the rounds in it.
#[derive(Clone, Copy)]
struct HeldWeapon {
    def: WeaponDef,
    item_guid: [u32; 4],
    slot: usize,
    channel: u32,
    actor: u32,
    fire_handle: i32,
    reload_handle: i32,
    fire_instance: u32,
    reload_instance: u32,
    mag: i32,
}

/// A weapon actor's open bunch that also exports its item definition, and that the client holds until the archetype's and the
/// item's packages are loaded (a must-be-mapped list, as `actor_bunch_loaded` does for the archetype alone).
fn weapon_actor_bunch(seq: u32, channel: u32, actor: u32, arch: &Arch, wid: &Asset, props: &[(u32, BitWriter)]) -> OutBunch {
    let b = actor_bunch_at_with(seq, channel, actor, arch, None, props, None, &[wid]);
    let as_asset = Asset { pkg_guid: arch.pkg_guid, pkg: arch.pkg, guid: arch.guid, name: arch.name };
    with_must_map(b, 1 + 32 + export_bits(&as_asset) + export_bits(wid), &[arch.guid, arch.pkg_guid, wid.guid, wid.pkg_guid])
}

/// A chest or ammo box of the map, opened as a static actor (so the client names it by our guid when it searches it).
#[derive(Clone)]
struct Container {
    guid: u32,
    channel: u32,
    actor: MapActor,
    searched: bool,
}

/// The pickaxe's melee ability (GAB_Melee_ImpactCombo_Athena, from its WID): spec handle 12, its instance guid 48; the pickaxe weapon actor
/// is guid 18 on channel 10.
const PICKAXE_ABILITY_HANDLE: i32 = 12;
const PICKAXE_ABILITY_INSTANCE: u32 = 48;
const PICKAXE_ACTOR: u32 = 18;
/// Damage of one pickaxe hit on a player or bot.
const PICKAXE_DAMAGE: f32 = 20.0;
/// What a pickaxe swing does to a building piece: the game's own 50 (it does 20 to a player).
const PICKAXE_BUILDING_DAMAGE: f32 = 50.0;

/// The building materials (resource items), as the HUD's wood / stone / metal counters read them from the inventory.
pub const WOOD: Asset = Asset { pkg_guid: 461, pkg: "/Game/Items/ResourcePickups/WoodItemData", guid: 463, name: "WoodItemData" };
pub const STONE: Asset = Asset { pkg_guid: 465, pkg: "/Game/Items/ResourcePickups/StoneItemData", guid: 467, name: "StoneItemData" };
pub const METAL: Asset = Asset { pkg_guid: 469, pkg: "/Game/Items/ResourcePickups/MetalItemData", guid: 471, name: "MetalItemData" };

/// The building pieces (the secondary quick bar, F1-F4 in Season 1) and the edit tool, by their item definitions. Static guids
/// 12001-12019, clear of the weapon catalog's (from 7001).
pub const BUILD_WALL: Asset = Asset { pkg_guid: 12001, pkg: "/Game/Items/Weapons/BuildingTools/BuildingItemData_Wall", guid: 12003, name: "BuildingItemData_Wall" };
pub const BUILD_FLOOR: Asset = Asset { pkg_guid: 12005, pkg: "/Game/Items/Weapons/BuildingTools/BuildingItemData_Floor", guid: 12007, name: "BuildingItemData_Floor" };
pub const BUILD_STAIR: Asset = Asset { pkg_guid: 12009, pkg: "/Game/Items/Weapons/BuildingTools/BuildingItemData_Stair_W", guid: 12011, name: "BuildingItemData_Stair_W" };
pub const BUILD_ROOF: Asset = Asset { pkg_guid: 12013, pkg: "/Game/Items/Weapons/BuildingTools/BuildingItemData_RoofS", guid: 12015, name: "BuildingItemData_RoofS" };
/// Each piece's edit-mode pattern (its item definition's `BuildingMetaData`, guids 12101-12115), which the building tool carries as
/// `DefaultMetadata` (FortWeap_BuildingTool rep index 23: the weapon's handles, ItemEntryGuid as four, put it at 32). The client looks
/// the piece's class up from it (rva 0x9428b0 -> 0x83ce10, `CurrentBuildableClass`); without it there is no preview and no placing.
pub const BUILD_METADATA: [Asset; 4] = [
    Asset { pkg_guid: 12101, pkg: "/Game/Building/EditModePatterns/Wall/EMP_Wall_Solid", guid: 12103, name: "EMP_Wall_Solid" },
    Asset { pkg_guid: 12105, pkg: "/Game/Building/EditModePatterns/Floor/EMP_Floor_Floor", guid: 12107, name: "EMP_Floor_Floor" },
    Asset { pkg_guid: 12109, pkg: "/Game/Building/EditModePatterns/Stair/EMP_Stair_StairW", guid: 12111, name: "EMP_Stair_StairW" },
    Asset { pkg_guid: 12113, pkg: "/Game/Building/EditModePatterns/Roof/EMP_Roof_RoofC", guid: 12115, name: "EMP_Roof_RoofC" },
];
pub const BUILD_TOOL_METADATA_HANDLE: u32 = 32;
/// The edit tool's `EditActor` (FortWeap_EditingTool rep 23, the same place in the layout as the building tool's metadata).
pub const EDIT_TOOL_ACTOR_HANDLE: u32 = 32;
pub const EDIT_TOOL: Asset = Asset { pkg_guid: 12017, pkg: "/Game/Items/Weapons/BuildingTools/EditTool", guid: 12019, name: "EditTool" };
/// The pieces in quick bar order, then the edit tool (in the inventory, on no bar).
pub const BUILD_ITEMS: [&Asset; 5] = [&BUILD_WALL, &BUILD_FLOOR, &BUILD_STAIR, &BUILD_ROOF, &EDIT_TOOL];

/// The item guid of [`BUILD_ITEMS`]`[k]`.
fn build_item_guid(k: usize) -> [u32; 4] {
    let b = 800 + 4 * k as u32;
    [b, b + 1, b + 2, b + 3]
}

/// Building is on (`RETRORA_GS_BUILD=0` turns it off). Its join-time inventory update (five build items, ~1.6 KB) goes in partial
/// bunches, which the client rejected (ReadContentBlockHeader FAILED on channel 6, then it left the match) until parts carrying
/// exports carried nothing else (`split_bunch`).
fn building() -> bool {
    std::env::var("RETRORA_GS_BUILD").as_deref() != Ok("0")
}

/// Which Season 1 daily challenge an elimination with this gun counts for, by its WID: assault rifles, pistols, shotguns, SMGs and
/// sniper rifles. Season 1 files its SMGs under pistols (`Pistol_AutoHeavy` the SMG, `Pistol_Scavenger` the suppressed one); the
/// minigun (`Pistol_Gatling`), the zapper and the launchers count for no weapon daily.
fn gun_daily_stat(wid: &str) -> Option<&'static str> {
    let w = wid.to_ascii_lowercase();
    if w.contains("_assault_") {
        Some("killingblow_athena_player_assault")
    } else if w.contains("_pistol_autoheavy") || w.contains("_pistol_scavenger") {
        Some("killingblow_athena_player_smg")
    } else if w.contains("_pistol_gatling") || w.contains("_pistol_zapper") {
        None
    } else if w.contains("_pistol_") {
        Some("killingblow_athena_player_pistol")
    } else if w.contains("_shotgun_") {
        Some("killingblow_athena_player_shotgun")
    } else if w.contains("_sniper_") {
        Some("killingblow_athena_player_sniper")
    } else {
        None
    }
}

/// The pickaxe's WeaponDef (its fire ability is the melee ability), from the weapon catalog.
fn pickaxe_def() -> Option<WeaponDef> {
    weapon_catalog().0.iter().find(|w| w.wid.name == PICKAXE.name).copied()
}

/// What a pickaxe hit on a placed object gives, by the object's name: wood (trees, fences, pallets, planks, wood), stone (rocks,
/// stone, brick) or metal (cars, trucks, metal, containers); nothing for the landscape or an unnamed hit.
fn harvest_of(path: &str) -> Option<(&'static Asset, i32)> {
    let name = path.rsplit('.').next().unwrap_or("").to_ascii_lowercase();
    if name.is_empty() || name.contains("landscape") {
        return None;
    }
    // A name that says wood outright is wood, whatever else it holds (`WoodHouse_Railing`, `BP_FORT_Logcabin_Railing`).
    if ["wood", "logcabin", "picket", "rural_house"].iter().any(|k| name.contains(k)) {
        return Some((&WOOD, 6));
    }
    // **Metal fences and railings are metal** (the owner, 2026-10-31: "fences give me wood"). "fence" matched the wood list first,
    // so `Fence_Chainlink_A01_BarbedWire`, `Fence_Iron`, guard rails and catwalk railings all gave wood.
    if ["car", "truck", "metal", "container", "vending", "dumpster", "chainlink", "iron", "barbed", "spikewire", "guardrail", "railing", "girder", "streetlight", "rusty"]
        .iter()
        .any(|k| name.contains(k))
    {
        return Some((&METAL, 4));
    }
    if ["rock", "stone", "brick", "boulder", "concrete", "cinder", "blockwall"].iter().any(|k| name.contains(k)) {
        return Some((&STONE, 5));
    }
    if ["tree", "wood", "fence", "pallet", "plank", "log", "stump", "bush"].iter().any(|k| name.contains(k)) {
        return Some((&WOOD, 6));
    }
    Some((&WOOD, 3))
}

/// A level-placed actor's path as the client names it (`package.world.PersistentLevel.name`), split into (package, world, name).
fn prop_path(path: &str) -> Option<(String, String, String)> {
    let parts: Vec<&str> = path.split('.').collect();
    match parts[..] {
        [package, world, "PersistentLevel", name] if package.starts_with('/') && !name.is_empty() => Some((package.to_string(), world.to_string(), name.to_string())),
        _ => None,
    }
}

/// Whether a hit level actor is a prop that breaks: not the ground, a building foundation (that would unload its building), a volume,
/// or a chest or ammo box (unbreakable in Season 1, and already open on a channel of its own).
fn breakable_prop(name: &str) -> bool {
    let low = name.to_ascii_lowercase();
    !["landscape", "foundation", "volume", "lf_", "skydome", "water", "chest", "ammo"].iter().any(|k| low.contains(k))
}

/// A placed prop's real 1.8.1 health: its row of `AttributesBuildingProps` (by its `AttributeInitKey`), from
/// `data/prop-health-1.8.1.json` (made by `webport/examples/prophealth.rs`), keyed by the level's template package and the actor's
/// name. A building instance's package (`/Temp/Game/.../Athena_SUB_3x3_House_g_216`) is looked up as its template
/// (`/game/.../athena_sub_3x3_house_g`). `None` for a prop the table does not have.
fn real_prop_health(package: &str, name: &str) -> Option<f32> {
    static TABLE: std::sync::OnceLock<std::collections::HashMap<String, std::collections::HashMap<String, f32>>> = std::sync::OnceLock::new();
    let table = TABLE.get_or_init(|| {
        let json: serde_json::Value = serde_json::from_str(include_str!("../../data/prop-health-1.8.1.json")).unwrap_or_default();
        let mut out = std::collections::HashMap::new();
        for (level, actors) in json["levels"].as_object().into_iter().flatten() {
            let actors: std::collections::HashMap<String, f32> = actors.as_object().into_iter().flatten().filter_map(|(a, h)| Some((a.clone(), h.as_f64()? as f32))).collect();
            out.insert(level.clone(), actors);
        }
        out
    });
    let low = package.to_ascii_lowercase();
    let low = low.strip_prefix("/temp").unwrap_or(&low);
    let template = match low.rsplit_once('_') {
        Some((head, number)) if !number.is_empty() && number.chars().all(|c| c.is_ascii_digit()) && !table.contains_key(low) => head,
        _ => low,
    };
    table.get(template)?.get(name).copied()
}

/// A placed prop's real 1.8.1 rules beyond its health: what a pickaxe hit gives (`Some(None)`: its `ResourceType` is None, so
/// nothing) and whether it can be damaged at all (`bCanBeDamaged`; the map makes some walls, fences and buses unbreakable). From
/// `data/prop-rules-1.8.1.json` (made by `tools/prop-rules` from the paks: each prop or its class chain), keyed like
/// [`real_prop_health`]. `None` for a prop the table does not have, which then falls back to its name ([`harvest_of`]). The owner,
/// 2026-10-31: "make sure when you break something it gives you the right material". The same mesh can carry a different material
/// in another building (`SM_Farm_Wall` is wood in one barn and stone in another), so a name alone cannot be right everywhere.
#[derive(Clone, Copy, Default)]
struct PropRule {
    material: Option<Option<&'static Asset>>,
    damageable: Option<bool>,
}

fn real_prop_rule(package: &str, name: &str) -> Option<PropRule> {
    static TABLE: std::sync::OnceLock<std::collections::HashMap<String, std::collections::HashMap<String, PropRule>>> = std::sync::OnceLock::new();
    let table = TABLE.get_or_init(|| {
        let json: serde_json::Value = serde_json::from_str(include_str!("../../data/prop-rules-1.8.1.json")).unwrap_or_default();
        let mut out = std::collections::HashMap::new();
        for (level, actors) in json["levels"].as_object().into_iter().flatten() {
            let actors: std::collections::HashMap<String, PropRule> = actors
                .as_object()
                .into_iter()
                .flatten()
                .map(|(actor, rule)| {
                    let material = rule["material"].as_str().and_then(|m| match m {
                        "wood" => Some(Some(&WOOD)),
                        "stone" => Some(Some(&STONE)),
                        "metal" => Some(Some(&METAL)),
                        "none" => Some(None),
                        _ => None,
                    });
                    (actor.clone(), PropRule { material, damageable: rule["damageable"].as_bool() })
                })
                .collect();
            out.insert(level.clone(), actors);
        }
        out
    });
    let low = package.to_ascii_lowercase();
    let low = low.strip_prefix("/temp").unwrap_or(&low);
    let template = match low.rsplit_once('_') {
        Some((head, number)) if !number.is_empty() && number.chars().all(|c| c.is_ascii_digit()) && !table.contains_key(low) => head,
        _ => low,
    };
    table.get(template)?.get(name).copied()
}

/// How much one pickaxe hit gives of a material (`harvest_of`'s amounts for a named prop).
fn harvest_amount(material: &Asset) -> i32 {
    if std::ptr::eq(material, &METAL) {
        4
    } else if std::ptr::eq(material, &STONE) {
        5
    } else {
        6
    }
}

/// What a pickaxe hit on `path` gives: the prop's real material when the 1.8.1 table has it, else a guess from its name. `None`:
/// nothing (the landscape, a prop whose ResourceType is None, or one the map made unbreakable).
fn harvest_for(path: &str) -> Option<(&'static Asset, i32)> {
    if let Some((package, _, name)) = prop_path(path) {
        if let Some(rule) = real_prop_rule(&package, &name) {
            if rule.damageable == Some(false) {
                return None;
            }
            if let Some(material) = rule.material {
                return material.map(|m| (m, harvest_amount(m)));
            }
        }
    }
    harvest_of(path)
}

/// A prop's health against the pickaxe (50 a swing) when the real table does not have it: trees and rocks take several swings, cars
/// and metal the most, small props a couple.
fn prop_health_of(name: &str) -> f32 {
    let low = name.to_ascii_lowercase();
    if ["car", "truck", "vending", "dumpster", "container"].iter().any(|k| low.contains(k)) {
        400.0
    } else if ["rock", "boulder", "stone"].iter().any(|k| low.contains(k)) {
        300.0
    } else if low.contains("tree") {
        250.0
    } else if ["wall", "floor", "stair", "roof", "door"].iter().any(|k| low.contains(k)) {
        200.0
    } else {
        100.0
    }
}

/// Broken props' channels (from 7000) and static guids (odd, from 60001: clear of the foundations' 5001+, the catalog's 7001+ and the
/// pieces' 13001+).
const PROP_CHANNEL: u32 = 7000;
const PROP_GUID: u32 = 60001;

/// The harvesting weak spot (the blue circle): `/Game/Effects/Fort_Effects/BluePrints/WeakPointEffect/WeakSpot`, an actor the server
/// places on the prop being harvested. Its capsule (radius 30) carries the `WeakSpot_*` physical material, so a swing that lands on it
/// hits the weak spot instead of the prop. The blueprint plays the rest: its spawn sound, the crack sound that rises a level with each
/// weak spot hit (`SoundCrack_Level_01`-`09`) and the crack line from the last weak spot to the next (`ConnectTheDots`).
pub const WEAK_SPOT: Arch = Arch { pkg_guid: 16301, pkg: "/Game/Effects/Fort_Effects/BluePrints/WeakPointEffect/WeakSpot", guid: 16303, name: "Default__WeakSpot_C" };
/// Weak spots' channels (7950-7989) and dynamic guids (even, from 70000).
const WEAK_SPOT_CHANNEL: u32 = 7950;
const WEAK_SPOT_GUID: u32 = 70000;
/// A harvested prop's health: `BuildingActor.BuildingAttributeSet` (handle 22), a `UFortBuildingActorSet` the server makes (a dynamic
/// sub-object of the prop's channel, guids even from 400000). The set is a `FortHealthSet`: each attribute is six handles in the client's
/// layout (read from the helper's class dump), Health BaseValue 1 / CurrentValue 2, MaxHealth 7 / 8.
/// With the set alone the client's building health bar (`BuildingInfoIndicator`) shows the health only when the prop comes into focus:
/// the building binds its `OnBuildingHealthChanged` (rva 0x44bf90, from `OnRep_BuildingAttributeSet` / `OnRep_AbilitySystemComponent`)
/// only once it has both the set and its `AbilitySystemComponent` (handle 23, a `UFortAbilitySystemComponent`, guids from 500000).
pub const BUILDING_ATTRIBUTE_SET_HANDLE: u32 = 22;
pub const BUILDING_ABILITY_SYSTEM_HANDLE: u32 = 23;
pub const BUILDING_ATTRIBUTE_SET_CLASS: Asset = Asset { pkg_guid: 11, pkg: "/Script/FortniteGame", guid: 16351, name: "FortBuildingActorSet" };
pub const BUILDING_ABILITY_SYSTEM_CLASS: Asset = Asset { pkg_guid: 11, pkg: "/Script/FortniteGame", guid: 16353, name: "FortAbilitySystemComponent" };
const PROP_HEALTH_SET_GUID: u32 = 400_000;
const PROP_ABILITY_SYSTEM_GUID: u32 = 500_000;

/// Property updates for a dynamic sub-object the client already made (its guid resolves, so the header says "stably named" and no class
/// follows).
pub fn dynamic_subobject_update_bunch(sequence: u32, channel: u32, guid: u32, props: &[(u32, BitWriter)]) -> OutBunch {
    let mut block = BitWriter::default();
    block.bit(false); // checksum
    for (handle, value) in props {
        packed(&mut block, *handle);
        block.append(value);
    }
    packed(&mut block, 0);
    let mut d = BitWriter::default();
    d.bit(true); // bHasRepLayout
    d.bit(false); // bIsActor
    packed(&mut d, guid);
    d.bit(true); // bStablyNamed: already made
    packed(&mut d, block.len_bits() as u32);
    d.append(&block);
    OutBunch { channel, open: false, close: false, must_map: false, exports: false, sequence, chtype: 2, data: d }
}

/// A health set's Health and MaxHealth (base and current values).
pub fn health_set_props(health: f32, max: f32) -> Vec<(u32, BitWriter)> {
    vec![(1, float(health)), (2, float(health)), (7, float(max)), (8, float(max))]
}
/// The weak spot blueprint's own sounds (`Default__WeakSpot_C`): `SpawnSound` as one appears, and `SoundCrack_Level_01`-`09`, one level
/// higher with each weak spot hit in a row. The server plays them at the weak spot (`ClientPlaySoundAtLocation`, PlayerController
/// field 33), which is also what tells the helper (`helper/src/lib.rs`, "Weak spots") where to start the weak spot's effects.
pub const WEAK_SPOT_SPAWN_SOUND: Asset = Asset { pkg_guid: 16305, pkg: "/Game/Sounds/Fort_GamePlay_Sounds/Demolition/Crack_Spawn_Cue", guid: 16307, name: "Crack_Spawn_Cue" };
pub const WEAK_SPOT_CRACK_SOUNDS: [Asset; 9] = [
    Asset { pkg_guid: 16311, pkg: "/Game/Sounds/Fort_UI_Sounds/Gameplay/Sound_Crack_Level_01_Cue", guid: 16313, name: "Sound_Crack_Level_01_Cue" },
    Asset { pkg_guid: 16315, pkg: "/Game/Sounds/Fort_UI_Sounds/Gameplay/Sound_Crack_Level_02_Cue", guid: 16317, name: "Sound_Crack_Level_02_Cue" },
    Asset { pkg_guid: 16319, pkg: "/Game/Sounds/Fort_UI_Sounds/Gameplay/Sound_Crack_Level_03_Cue", guid: 16321, name: "Sound_Crack_Level_03_Cue" },
    Asset { pkg_guid: 16323, pkg: "/Game/Sounds/Fort_UI_Sounds/Gameplay/Sound_Crack_Level_04_Cue", guid: 16325, name: "Sound_Crack_Level_04_Cue" },
    Asset { pkg_guid: 16327, pkg: "/Game/Sounds/Fort_UI_Sounds/Gameplay/Sound_Crack_Level_05_Cue", guid: 16329, name: "Sound_Crack_Level_05_Cue" },
    Asset { pkg_guid: 16331, pkg: "/Game/Sounds/Fort_UI_Sounds/Gameplay/Sound_Crack_Level_06_Cue", guid: 16333, name: "Sound_Crack_Level_06_Cue" },
    Asset { pkg_guid: 16335, pkg: "/Game/Sounds/Fort_UI_Sounds/Gameplay/Sound_Crack_Level_07_Cue", guid: 16337, name: "Sound_Crack_Level_07_Cue" },
    Asset { pkg_guid: 16339, pkg: "/Game/Sounds/Fort_UI_Sounds/Gameplay/Sound_Crack_Level_08_Cue", guid: 16341, name: "Sound_Crack_Level_08_Cue" },
    Asset { pkg_guid: 16343, pkg: "/Game/Sounds/Fort_UI_Sounds/Gameplay/Sound_Crack_Level_09_Cue", guid: 16345, name: "Sound_Crack_Level_09_Cue" },
];
/// A swing that lands this close to the weak spot's centre hits it (its capsule's radius is 30).
const WEAK_SPOT_REACH: f32 = 35.0;

/// `ClientPlaySoundAtLocation(Sound, Location, VolumeMultiplier, PitchMultiplier)` (PlayerController field 33 of 252): the sound, the
/// place as three floats (an FVector parameter is three raw floats), default volume and pitch.
pub fn client_play_sound_at(sequence: u32, sound: &Asset, at: (f32, f32, f32)) -> OutBunch {
    let mut p = BitWriter::default();
    p.bit(true);
    packed(&mut p, sound.guid);
    p.bit(true);
    for v in [at.0, at.1, at.2] {
        p.bits(v.to_bits() as u64, 32);
    }
    p.bit(false);
    p.bit(false);
    rpc_bunch_assets(sequence, 2, &[sound], 33, 252, &p)
}

/// `ClientReportDamagedResourceBuilding(BuildingSMActor, PotentialResourceType, PotentialResourceCount, bDestroyed, bJustHitWeakspot)`
/// (FortPlayerController field 122 of 252): the client's harvesting feedback (the "+3" of the material, the weak spot hit). An RPC's
/// parameters each carry a "not the default" bit except bools, which are just their bit; `EFortResourceType` (Wood, Stone, Metal,
/// Permanite, None, _MAX) is 3 bits.
pub fn client_report_damaged_resource(sequence: u32, prop_guid: u32, resource: u32, count: i32, destroyed: bool, weak_spot: bool) -> OutBunch {
    let mut p = BitWriter::default();
    p.bit(true);
    packed(&mut p, prop_guid);
    p.bit(resource != 0);
    if resource != 0 {
        p.bits(resource as u64, 3);
    }
    p.bit(count != 0);
    if count != 0 {
        p.bits(count as u32 as u64, 32);
    }
    p.bit(destroyed);
    p.bit(weak_spot);
    rpc_bunch(sequence, 2, 122, 252, &p)
}

/// A harvested material's `EFortResourceType` value.
pub fn resource_index(material: &Asset) -> u32 {
    if material.guid == STONE.guid {
        1
    } else if material.guid == METAL.guid {
        2
    } else {
        0
    }
}

/// A swing on the weak spot does twice the pickaxe's damage.
const WEAK_SPOT_DAMAGE_SCALE: f32 = 2.0;
/// A weak spot nobody hits for this long goes away (the next hit on the prop makes a new one).
const WEAK_SPOT_TIMEOUT: f32 = 6.0;

/// Where the next weak spot goes: on the hit surface (`normal`), 30-70 units from `near` in a direction picked by `roll`, a little out
/// from the surface so its circle is not inside it. A wall's spot moves sideways and up or down; a floor's moves across it.
pub fn weak_spot_place(near: (f32, f32, f32), normal: (f32, f32, f32), roll: u64) -> (f32, f32, f32) {
    let n = {
        let len = (normal.0 * normal.0 + normal.1 * normal.1 + normal.2 * normal.2).sqrt();
        if len > 0.1 { (normal.0 / len, normal.1 / len, normal.2 / len) } else { (1.0, 0.0, 0.0) }
    };
    // Two directions along the surface: one level (perpendicular to the normal and to up), one up the surface.
    let up = if n.2.abs() > 0.9 { (1.0, 0.0, 0.0) } else { (0.0, 0.0, 1.0) };
    let cross = |a: (f32, f32, f32), b: (f32, f32, f32)| (a.1 * b.2 - a.2 * b.1, a.2 * b.0 - a.0 * b.2, a.0 * b.1 - a.1 * b.0);
    let norm = |v: (f32, f32, f32)| {
        let l = (v.0 * v.0 + v.1 * v.1 + v.2 * v.2).sqrt().max(1e-6);
        (v.0 / l, v.1 / l, v.2 / l)
    };
    let side = norm(cross(up, n));
    let along = norm(cross(n, side));
    let angle = (roll % 360) as f32 * std::f32::consts::PI / 180.0;
    let distance = 30.0 + ((roll / 360) % 41) as f32;
    let (c, s) = (angle.cos() * distance, angle.sin() * distance);
    (
        near.0 + side.0 * c + along.0 * s + n.0 * 2.0,
        near.1 + side.1 * c + along.1 * s + n.1 * 2.0,
        near.2 + side.2 * c + along.2 * s + n.2 * 2.0,
    )
}

/// Below this the pawn is out of the world (the island's lowest ground is a little under 0, the sea floor far above this).
const KILL_HEIGHT: f32 = -3_000.0;

/// Whether falling out of the world kills: once the player has landed from the bus, unless god mode is on or
/// `RETRORA_GS_NO_FALL_DEATH=1`. Before that the player is put back over the island.
fn falls_to_death(landed: bool, god: bool) -> bool {
    landed && !god && std::env::var("RETRORA_GS_NO_FALL_DEATH").as_deref() != Ok("1")
}

/// Whether a swing that landed at `hit` hit the weak spot centred at `spot`.
pub fn weak_spot_reached(spot: (f32, f32, f32), hit: (f32, f32, f32)) -> bool {
    let d = (spot.0 - hit.0, spot.1 - hit.1, spot.2 - hit.2);
    (d.0 * d.0 + d.1 * d.1 + d.2 * d.2).sqrt() <= WEAK_SPOT_REACH
}

/// The rotation that turns an actor's forward (+X) out of a surface with this normal: (pitch, yaw) in degrees.
pub fn facing(normal: (f32, f32, f32)) -> (f32, f32) {
    let flat = (normal.0 * normal.0 + normal.1 * normal.1).sqrt();
    (normal.2.atan2(flat).to_degrees(), normal.1.atan2(normal.0).to_degrees())
}

/// `BuildingSMActor.WeakSpotEffects` (handle 45; rep index 36, notify `OnRep_WeakSpotPositions`): the prop's weak spot actors, as a
/// replicated dynamic array of weak object references. A dynamic array goes as its element count (16 bits), then each element's own
/// handle (1-based) and value, then handle 0.
pub const WEAK_SPOT_EFFECTS_HANDLE: u32 = 45;

pub fn weak_object_array(guids: &[u32]) -> BitWriter {
    let mut w = BitWriter::default();
    w.bits(guids.len() as u64, 16);
    for (i, guid) in guids.iter().enumerate() {
        packed(&mut w, i as u32 + 1);
        packed(&mut w, *guid);
    }
    packed(&mut w, 0);
    w
}

/// The weak spot on the prop the player is harvesting.
#[derive(Clone, Debug)]
pub struct WeakSpot {
    pub channel: u32,
    pub guid: u32,
    /// The prop's full path (`package.world.PersistentLevel.name`).
    pub prop: String,
    pub at: (f32, f32, f32),
    pub normal: (f32, f32, f32),
    /// Seconds into the match it was last hit or made.
    pub touched: f32,
    /// Weak spot hits in a row on this prop.
    pub streak: u32,
}

/// The PlayerController's ServerAttemptInteract(ReceivingActor, InteractComponent, InteractType): field 145.
const PC_SERVER_ATTEMPT_INTERACT: u32 = 145;

/// The PlayerController's building RPCs (fields of 252): ServerBeginEditingBuildingActor(BuildingActorToEdit) 148,
/// ServerCreateBuildingActor(BuildingClassData, BuildLoc, BuildRot, bMirrored) 155, ServerEditBuildingActor(BuildingActorToEdit,
/// NewBuildingClass, RotationIterations, bMirrored) 160, ServerEndEditingBuildingActor(BuildingActorToStopEditing) 162,
/// ServerExecuteInventoryItem(ItemGuid) 163, ServerRepairBuildingActor(BuildingActorToRepair) 182.
const PC_SERVER_BEGIN_EDITING: u32 = 148;
const PC_SERVER_CREATE_BUILDING_ACTOR: u32 = 155;
const PC_SERVER_EDIT_BUILDING_ACTOR: u32 = 160;
const PC_SERVER_END_EDITING: u32 = 162;
const PC_SERVER_EXECUTE_INVENTORY_ITEM: u32 = 163;

/// The weapons building is done with (each build item's and the edit tool's WeaponActorClass), as their blueprints' default objects.
pub const BUILD_TOOL: Arch = Arch { pkg_guid: 12021, pkg: "/Game/Weapons/FORT_BuildingTools/Blueprints/DefaultBuildingTool", guid: 12023, name: "Default__DefaultBuildingTool_C" };
pub const EDIT_TOOL_WEAPON: Arch = Arch { pkg_guid: 12025, pkg: "/Game/Weapons/FORT_BuildingTools/Blueprints/DefaultEditingTool", guid: 12027, name: "Default__DefaultEditingTool_C" };
/// Their actors: the building tool on channel 3990 (guid 13990), the edit tool on 3991 (guid 13992).
const BUILD_TOOL_CHANNEL: u32 = 3990;
const BUILD_TOOL_ACTOR: u32 = 13990;
const EDIT_TOOL_CHANNEL: u32 = 3991;
const EDIT_TOOL_ACTOR: u32 = 13992;
/// Placed pieces: channels from 4000, actor guids from 20000 (even).
const PIECE_CHANNEL: u32 = 4000;
const PIECE_GUID: u32 = 20000;
/// What one piece costs, of its material.
const PIECE_COST: i32 = 10;
/// A piece's health by material (wood, stone, metal), as Season 1 built pieces had at full build.
const PIECE_HEALTH: [f32; 3] = [150.0, 300.0, 460.0];

/// A player-built piece's blueprint: its class (what the client names when it builds or edits), its default object (what an actor
/// channel opens it from), and its material (0 wood, 1 stone, 2 metal).
#[derive(Clone, Copy)]
pub struct PieceClass {
    pub class: &'static Asset,
    pub cdo: &'static Arch,
    pub material: usize,
}

/// Every player-built piece class of 1.8.1 (`data/building-pieces-1.8.1.json`, 33 per material), with static guids from 13001: the
/// package 13001+6k, the class +2, the default object +4.
pub fn piece_classes() -> &'static Vec<PieceClass> {
    static PIECES: std::sync::OnceLock<Vec<PieceClass>> = std::sync::OnceLock::new();
    PIECES.get_or_init(|| {
        const TABLE: &str = include_str!("../../data/building-pieces-1.8.1.json");
        let doc: serde_json::Value = serde_json::from_str(TABLE).unwrap_or(serde_json::Value::Null);
        let leak = |s: String| -> &'static str { Box::leak(s.into_boxed_str()) };
        let mut out = Vec::new();
        for (material, key) in ["Wood", "Stone", "Metal"].iter().enumerate() {
            for path in doc["materials"][key].as_array().into_iter().flatten().filter_map(|v| v.as_str()) {
                let k = out.len() as u32;
                let short = path.rsplit('/').next().unwrap_or(path);
                let pkg = leak(path.to_string());
                let class: &'static Asset = Box::leak(Box::new(Asset { pkg_guid: 13001 + 6 * k, pkg, guid: 13003 + 6 * k, name: leak(format!("{short}_C")) }));
                let cdo: &'static Arch = Box::leak(Box::new(Arch { pkg_guid: 13001 + 6 * k, pkg, guid: 13005 + 6 * k, name: leak(format!("Default__{short}_C")) }));
                out.push(PieceClass { class, cdo, material });
            }
        }
        out
    })
}

/// The piece class a client named: by our guid, or by its path (`.../PBWA_W1_Solid.PBWA_W1_Solid_C`, how a client names an object
/// it has no guid for).
fn piece_named(guid: u32, path: &str) -> Option<PieceClass> {
    let name = path.rsplit('.').next().unwrap_or("");
    piece_classes().iter().copied().find(|p| (guid > 1 && p.class.guid == guid) || (!name.is_empty() && p.class.name == name))
}

/// The piece a build item places in a material when the client names no class: wall Solid, floor Floor, stairs StairW, roof RoofC.
fn default_piece(item: usize, material: usize) -> Option<PieceClass> {
    let kind = ["_Solid_C", "_Floor_C", "_StairW_C", "_RoofC_C"].get(item)?;
    piece_classes().iter().copied().find(|p| p.material == material && p.class.name.ends_with(kind))
}

/// `ServerActivateSlotInternal(InQuickBar, Slot, ActivateDelay, bUpdatePreviousFocusedSlot)` on the secondary (building) bar: the
/// bar is an EFortQuickBars byte in two bits after its "not default" bit (Primary, 0, is the default, so a secondary bar always
/// has the bit), then the slot (its bit, and 32 bits unless it is 0). None for the primary bar.
pub fn secondary_slot(params: &[bool]) -> Option<u32> {
    if params.len() < 4 || !params[0] {
        return None;
    }
    if (params[1] as u32 | (params[2] as u32) << 1) != 1 {
        return None;
    }
    if !params[3] {
        return Some(0);
    }
    if params.len() < 36 {
        return None;
    }
    Some((0..32).fold(0u32, |v, i| v | (params[4 + i] as u32) << i))
}

/// A `ServerCreateBuildingActor`'s parameters: the class named (guid and path), where, the yaw, and whether it is mirrored.
/// BuildingClassData is one struct (its "not default" bit, then BuildingClass, PreviousBuildingLevel, UpgradeLevel), BuildLoc a
/// `FVector_NetQuantize10`, BuildRot three compressed shorts; the bool has no "not default" bit.
pub fn decode_create_building(params: &[bool]) -> Option<((u32, String), (f32, f32, f32), f32, bool)> {
    let mut r = BitCursor::new(params);
    let mut class = (0u32, String::new());
    if r.bit()? {
        class = load_object(&mut r, false)?;
        r.bits(32)?;
        r.bits(32)?;
    }
    let at = if r.bit()? { r.vector(10.0, 24)? } else { (0.0, 0.0, 0.0) };
    let yaw = if r.bit()? { read_rotator(&mut r)?.1 } else { 0.0 };
    let mirrored = r.bit().unwrap_or(false);
    Some((class, at, yaw, mirrored))
}

/// An `FRotator` as `SerializeCompressedShort` writes it: per component a "nonzero" bit and 16 bits. (pitch, yaw, roll) in degrees.
pub fn read_rotator(r: &mut BitCursor) -> Option<(f32, f32, f32)> {
    let mut c = [0f32; 3];
    for v in c.iter_mut() {
        if r.bit()? {
            *v = r.bits(16)? as f32 * 360.0 / 65536.0;
        }
    }
    Some((c[0], c[1], c[2]))
}

/// A `ServerEditBuildingActor`'s parameters: the piece edited (its guid), the class it becomes (guid and path), quarter turns, mirrored.
pub fn decode_edit_building(params: &[bool]) -> Option<(u32, (u32, String), i32, bool)> {
    let mut r = BitCursor::new(params);
    let actor = if r.bit()? { load_object(&mut r, false)?.0 } else { 0 };
    let class = if r.bit()? { load_object(&mut r, false)? } else { (0, String::new()) };
    let turns = if r.bit()? { r.bits(32)? as u32 as i32 } else { 0 };
    let mirrored = r.bit().unwrap_or(false);
    Some((actor, class, turns, mirrored))
}

/// A piece a player built: its channel and actor guid, its class, where it stands and which way, whether it is mirrored, its health.
#[derive(Clone, Copy)]
struct Placed {
    channel: u32,
    guid: u32,
    piece: PieceClass,
    at: (f32, f32, f32),
    yaw: f32,
    mirrored: bool,
    health: f32,
}

/// Which of a grid cell's places a piece takes: its floor, its middle (stairs and roofs), or a wall on one of its edges.
fn build_slot(class: &str) -> &'static str {
    let kind = class.splitn(3, '_').nth(2).unwrap_or(class);
    if kind.starts_with("Floor") {
        "floor"
    } else if kind.starts_with("Stair") || kind.starts_with("Roof") {
        "middle"
    } else {
        "wall"
    }
}

/// Whether a standing piece already holds the place a new one asks for (the client asks again when its first request seems slow,
/// and the real game keeps one piece per place): the same spot and slot, and for a wall the same edge (a yaw half a turn apart is
/// the same edge).
fn same_build_slot(standing: &Placed, piece: PieceClass, at: (f32, f32, f32), yaw: f32) -> bool {
    let slot = build_slot(piece.class.name);
    let near = (standing.at.0 - at.0).abs() < 1.0 && (standing.at.1 - at.1).abs() < 1.0 && (standing.at.2 - at.2).abs() < 1.0;
    let turn = (standing.yaw - yaw).rem_euclid(180.0);
    near && build_slot(standing.piece.class.name) == slot && (slot != "wall" || turn < 1.0 || turn > 179.0)
}

/// A pickup lying in the world (FortPickupAthena): its channel and guid, and the item it holds.
#[derive(Clone, Copy)]
struct Pickup {
    channel: u32,
    guid: u32,
    asset: &'static Asset,
    count: i32,
    loaded: i32,
    open: bool,
}

/// A pickup's open bunch at `at`: FortPickup PrimaryPickupItemEntry handles (from the client's RepLayout, v47): Count 16,
/// ItemDefinition 17, LoadedAmmo 20, ItemGuid A-D 23-26. The item's definition must already be known to the client (exported before).
fn pickup_bunch(seq: u32, p: &Pickup, item_guid: [u32; 4], at: (f32, f32, f32)) -> OutBunch {
    pickup_bunch_with(seq, p, item_guid, at, &[])
}

/// [`pickup_bunch`] that also exports the item's definition (for items the client has not been told about).
fn pickup_bunch_with(seq: u32, p: &Pickup, item_guid: [u32; 4], at: (f32, f32, f32), exports: &[&Asset]) -> OutBunch {
    let mut props = simulated_roles();
    props.extend([(16, int32(p.count)), (17, obj_ref(p.asset.guid)), (20, int32(p.loaded))]);
    for (n, part) in item_guid.iter().enumerate() {
        props.push((23 + n as u32, int32(*part as i32)));
    }
    // PickupLocationData: FinalTossRestLocation 43 (FVector_NetQuantize10: packed, scale 10, 24 bits) and TossState 44
    // (EFortPickupTossState NotTossed/InProgress/AtRest: 2 bits) = AtRest, so the pickup lies where it is.
    let mut rest = BitWriter::default();
    packed_vector(&mut rest, at, 10.0, 24);
    let mut toss = BitWriter::default();
    toss.bits(2, 2);
    props.extend([(43, rest), (44, toss)]);
    actor_bunch_at_with(seq, p.channel, p.guid, &PICKUP, None, &props, Some(at), exports)
}

/// One Battle Royale weapon of the build (`data/weapons-1.8.1.json`, made by `tools/weapons.py`): its item definition (as an
/// exportable asset, static guids from 7001), the weapon actor class, the fire ability, its ammo, and its stats.
#[derive(Clone, Copy)]
pub struct WeaponDef {
    pub wid: &'static Asset,
    pub actor_class: &'static str,
    pub fire_ability: &'static str,
    /// The weapon actor's archetype (`Default__B_..._C`), its fire ability's default object and its class, as exportable assets.
    pub actor_arch: &'static Arch,
    pub fire_cdo: &'static Asset,
    pub fire_class: &'static Asset,
    pub ammo: Option<&'static Asset>,
    pub clip: i32,
    pub reload_seconds: f32,
    pub damage: f32,
    pub rarity: &'static str,
    /// Bullets per cartridge (a shotgun's pellets).
    pub pellets: u32,
    /// Whether the weapon fires a projectile (rocket, grenade, launcher, sniper) rather than a hitscan trace. A projectile weapon sends
    /// no SingleTargetHit when it fires, so its shot is counted on the ability activation.
    pub projectile: bool,
}

/// The weapons and ammo of 1.8.1, read once from the embedded table. Assets are leaked once for the life of the process (a fixed set).
pub fn weapon_catalog() -> &'static (Vec<WeaponDef>, Vec<&'static Asset>) {
    static CATALOG: std::sync::OnceLock<(Vec<WeaponDef>, Vec<&'static Asset>)> = std::sync::OnceLock::new();
    CATALOG.get_or_init(|| {
        const TABLE: &str = include_str!("../../data/weapons-1.8.1.json");
        let doc: serde_json::Value = serde_json::from_str(TABLE).unwrap_or(serde_json::Value::Null);
        let leak = |s: &str| -> &'static str { Box::leak(s.to_string().into_boxed_str()) };
        // Static guids: one per package and one per object, odd, from 7001; a path the server already names (the starter rifle's
        // classes, the pickaxe) keeps its guid so the client never sees one object under two guids.
        let known: [(&str, u32); 9] = [
            (RIFLE_ITEM.pkg, RIFLE_ITEM.pkg_guid),
            (RIFLE_AMMO.pkg, RIFLE_AMMO.pkg_guid),
            (RIFLE_WEAPON.pkg, RIFLE_WEAPON.pkg_guid),
            (RIFLE_FIRE_ABILITY.pkg, RIFLE_FIRE_ABILITY.pkg_guid),
            (PICKAXE.pkg, PICKAXE.pkg_guid),
            ("obj:WID_Assault_Auto_Athena_R_Ore_T03", RIFLE_ITEM.guid),
            ("obj:AthenaAmmoDataBulletsMedium", RIFLE_AMMO.guid),
            ("obj:Default__B_Assault_Auto_Athena_C", RIFLE_WEAPON.guid),
            ("obj:Default__GA_Ranged_GenericDamage_C", RIFLE_FIRE_ABILITY.guid),
        ];
        let mut ids: std::collections::HashMap<String, u32> = known.iter().map(|(k, v)| (k.to_string(), *v)).collect();
        ids.insert(format!("obj:{}", RIFLE_FIRE_ABILITY_CLASS.name), RIFLE_FIRE_ABILITY_CLASS.guid);
        ids.insert(format!("obj:{}", PICKAXE.name), PICKAXE.guid);
        let mut next = 7001u32;
        let mut id = |key: String| -> u32 {
            *ids.entry(key).or_insert_with(|| {
                let g = next;
                next += 2;
                g
            })
        };
        let mut asset = |package: &str, name: &str| -> &'static Asset {
            let (pkg_guid, guid) = (id(package.to_string()), id(format!("obj:{name}")));
            Box::leak(Box::new(Asset { pkg_guid, pkg: leak(package), guid, name: leak(name) }))
        };
        let ammo: Vec<&'static Asset> = doc["ammo"]
            .as_array()
            .map(|v| v.iter().filter_map(|a| Some(asset(a["package"].as_str()?, a["name"].as_str()?))).collect())
            .unwrap_or_default();
        let weapons = doc["weapons"]
            .as_array()
            .map(|v| {
                v.iter()
                    .filter_map(|w| {
                        let name = w["name"].as_str()?;
                        let package = w["package"].as_str()?;
                        let ammo_name = w["AmmoData"].as_str().and_then(|p| p.rsplit('.').next());
                        let stats = &w["stats"];
                        let actor_class = w["WeaponActorClass"].as_str().unwrap_or("");
                        let fire_ability = w["PrimaryFireAbility"].as_str().unwrap_or("");
                        let (actor_pkg, actor_name) = actor_class.split_once('.').unwrap_or(("", ""));
                        let (fire_pkg, fire_name) = fire_ability.split_once('.').unwrap_or(("", ""));
                        let arch_asset = asset(actor_pkg, &format!("Default__{actor_name}"));
                        let actor_arch: &'static Arch = Box::leak(Box::new(Arch { pkg_guid: arch_asset.pkg_guid, pkg: arch_asset.pkg, guid: arch_asset.guid, name: arch_asset.name }));
                        Some(WeaponDef {
                            wid: asset(package, name),
                            actor_class: leak(actor_class),
                            fire_ability: leak(fire_ability),
                            actor_arch,
                            fire_cdo: asset(fire_pkg, &format!("Default__{fire_name}")),
                            fire_class: asset(fire_pkg, fire_name),
                            ammo: ammo_name.and_then(|n| ammo.iter().copied().find(|a| a.name == n)),
                            clip: stats["ClipSize"].as_i64().unwrap_or(0) as i32,
                            reload_seconds: stats["ReloadTime"].as_f64().unwrap_or(2.0) as f32,
                            damage: stats["DmgPB"].as_f64().unwrap_or(20.0) as f32,
                            pellets: stats["BulletsPerCartridge"].as_u64().unwrap_or(1) as u32,
                            rarity: leak(name.split('_').rev().nth(2).unwrap_or("")),
                            projectile: fire_ability.contains("Projectile"),
                        })
                    })
                    .collect()
            })
            .unwrap_or_default();
        (weapons, ammo)
    })
}

/// What floor loot can be: the guns (not the pickaxes), common ones more often than rare ones (rarity from the WID name: C, UC, R,
/// VR, SR).
pub fn floor_loot_weapons() -> Vec<(WeaponDef, u32)> {
    weapon_catalog()
        .0
        .iter()
        .filter(|w| w.clip > 0 && w.ammo.is_some())
        .map(|w| {
            let weight = match w.rarity {
                "C" => 10,
                "UC" => 8,
                "R" => 5,
                "VR" => 2,
                "SR" => 1,
                _ => 3,
            };
            (*w, weight)
        })
        .collect()
}

pub const SAFE_ZONE: Arch = Arch { pkg_guid: 75, pkg: "/Game/Athena/SafeZone/SafeZoneIndicator", guid: 77, name: "Default__SafeZoneIndicator_C" };
pub const PAWN: Arch =Arch { pkg_guid: 15, pkg: "/Game/Athena/PlayerPawn_Athena_Generic", guid: 17, name: "Default__PlayerPawn_Athena_Generic_C" };

/// The open bunch of an actor channel: the exports for its archetype, the spawn (the actor's dynamic NetGUID, the
/// archetype, four "not serialised" flags), an optional player index (only a PlayerController has one), then an
/// actor content block holding no properties. Verified against the 1.8.1 client for the PlayerController.
pub fn actor_bunch(sequence: u32, channel: u32, actor_guid: u32, arch: &Arch, player_index: Option<u8>, props: &[(u32, BitWriter)]) -> OutBunch {
    actor_bunch_at(sequence, channel, actor_guid, arch, player_index, props, None)
}

/// `FVector_NetQuantize10`: each component times 10, rounded, sent in `bits` bits where `bits` is itself sent first
/// (`SerializePackedVector<10, 24>`).
pub fn packed_vector10(w: &mut BitWriter, v: (f32, f32, f32)) {
    packed_vector(w, v, 10.0, 24);
}

/// `SerializePackedVector<Scale, MaxBits>`: components times `scale`, rounded; the bit count (`CeilLogTwo(1 + biggest)`)
/// goes first in `max_bits` bits.
pub fn packed_vector(w: &mut BitWriter, v: (f32, f32, f32), scale: f32, max_bits: u32) {
    let q = |c: f32| (c * scale).round() as i64;
    let (x, y, z) = (q(v.0), q(v.1), q(v.2));
    let biggest = x.abs().max(y.abs()).max(z.abs()) as u64;
    let bits = (64 - (biggest + 1).saturating_sub(1).leading_zeros()).max(1);
    w.int(bits, max_bits);
    let bias = 1i64 << (bits + 1);
    let max = 1u32 << (bits + 2);
    for c in [x, y, z] {
        w.int((c + bias) as u32, max);
    }
}

/// [`actor_bunch`] with a spawn location (the actor's `bSerializeLocation` data).
pub fn actor_bunch_at(sequence: u32, channel: u32, actor_guid: u32, arch: &Arch, player_index: Option<u8>, props: &[(u32, BitWriter)], location: Option<(f32, f32, f32)>) -> OutBunch {
    actor_bunch_at_with(sequence, channel, actor_guid, arch, player_index, props, location, &[])
}

/// [`actor_bunch_at`] that also exports `extra` assets (objects the properties name and the client does not know yet).
pub fn actor_bunch_at_with(sequence: u32, channel: u32, actor_guid: u32, arch: &Arch, player_index: Option<u8>, props: &[(u32, BitWriter)], location: Option<(f32, f32, f32)>, extra: &[&Asset]) -> OutBunch {
    actor_bunch_spawned(sequence, channel, actor_guid, arch, player_index, props, location, None, extra)
}

/// [`actor_bunch_at_with`] with the spawn rotation's yaw as well (a placed building piece faces the way it was built).
#[allow(clippy::too_many_arguments)]
pub fn actor_bunch_spawned(sequence: u32, channel: u32, actor_guid: u32, arch: &Arch, player_index: Option<u8>, props: &[(u32, BitWriter)], location: Option<(f32, f32, f32)>, yaw: Option<f32>, extra: &[&Asset]) -> OutBunch {
    actor_bunch_spawned_rotated(sequence, channel, actor_guid, arch, player_index, props, location, yaw.map(rotator_yaw), extra)
}

/// [`actor_bunch_spawned`] with any rotation (`rotator`), for an actor that faces a surface.
pub fn actor_bunch_spawned_rotated(sequence: u32, channel: u32, actor_guid: u32, arch: &Arch, player_index: Option<u8>, props: &[(u32, BitWriter)], location: Option<(f32, f32, f32)>, rotation: Option<BitWriter>, extra: &[&Asset]) -> OutBunch {
    let mut d = BitWriter::default();
    d.bit(false); // bHasRepLayoutExport
    d.bits(1 + extra.len() as u64, 32); // the archetype, then the extra assets
    packed(&mut d, arch.guid);
    d.byte(1); // bHasPath
    packed(&mut d, arch.pkg_guid); // the outer, the package, written in full
    d.byte(1);
    packed(&mut d, 0); // a package has no outer
    d.fstring(arch.pkg);
    d.fstring(arch.name);
    for a in extra {
        packed(&mut d, a.guid);
        d.byte(1);
        packed(&mut d, a.pkg_guid);
        d.byte(1);
        packed(&mut d, 0);
        d.fstring(a.pkg);
        d.fstring(a.name);
    }
    packed(&mut d, actor_guid); // dynamic guids are even
    packed(&mut d, arch.guid);
    match location {
        Some(at) => {
            d.bit(true); // bSerializeLocation
            packed_vector10(&mut d, at);
            match rotation {
                Some(r) => {
                    d.bit(true); // bSerializeRotation: FRotator::NetSerialize, three compressed shorts
                    d.append(&r);
                }
                None => d.bit(false),
            }
            d.bits(0, 2); // scale, velocity
        }
        None => d.bits(0, 4), // location, rotation, scale, velocity
    }
    if let Some(index) = player_index {
        d.byte(index); // `APlayerController::OnActorChannelOpen` reads the local player index
    }
    // The properties block: a checksum bit, then (handle, value) pairs ascending, then handle 0.
    let mut block = BitWriter::default();
    block.bit(false); // checksum
    for (handle, value) in props {
        packed(&mut block, *handle);
        block.append(value);
    }
    packed(&mut block, 0); // end of properties
    d.bit(true); // bHasRepLayout
    d.bit(true); // bIsActor
    packed(&mut d, block.len_bits() as u32);
    d.append(&block);
    OutBunch { channel, open: true, close: false, must_map: false, exports: true, sequence, chtype: 2, data: d }
}

/// An `ENetRole` property value: an enum byte property is `SerializeInt(value, max)`, which for the
/// five-entry role enum is three bits, not a whole byte.
pub fn role_byte(value: u8) -> BitWriter {
    let mut w = BitWriter::default();
    w.int(value as u32, 5);
    w
}

/// The roles of an actor the client only watches (RemoteRole 4 = SimulatedProxy, Role 13 = Authority, from the server's side; the
/// client swaps them). Left out, the client keeps the class default Role = Authority and runs the actor's server-side code: the
/// GameState's BeginPlay (RVA 0x413ed0) then skipped building the minimap image, which it does only when Role != Authority.
/// `RETRORA_GS_ROLES=0` leaves them out.
fn simulated_roles() -> Vec<(u32, BitWriter)> {
    if std::env::var("RETRORA_GS_ROLES").as_deref() == Ok("0") {
        return vec![];
    }
    vec![(4, role_byte(1)), (13, role_byte(3))]
}

/// A one-bit property value (a `bool`).
pub fn flag(value: bool) -> BitWriter {
    let mut w = BitWriter::default();
    w.bit(value);
    w
}

/// A 32-bit float property value.
pub fn float(value: f32) -> BitWriter {
    let mut w = BitWriter::default();
    w.bits(value.to_bits() as u64, 32);
    w
}

/// An `FName` property value (`UPackageMap::SerializeName`): a "hardcoded" bit (clear), the string, then the name's number.
pub fn fname_value(name: &str) -> BitWriter {
    let mut w = BitWriter::default();
    w.bit(false);
    w.fstring(name);
    w.bits(0, 32);
    w
}

/// An `FVector_NetQuantize100` property value (`SerializePackedVector<100, 30>`), the type of the actor attachment
/// offset and of the bus's flight start.
pub fn vector3(v: (f32, f32, f32)) -> BitWriter {
    let mut w = BitWriter::default();
    packed_vector(&mut w, v, 100.0, 30);
    w
}

/// An `FRotator` (`SerializeCompressed`): per axis a "non-zero" bit, then 16 bits of angle when set. Yaw only.
/// `FRotator::NetSerialize`: pitch, yaw and roll as compressed shorts, each behind a "not zero" bit.
pub fn rotator(pitch: f32, yaw: f32, roll: f32) -> BitWriter {
    let mut w = BitWriter::default();
    for degrees in [pitch, yaw, roll] {
        let units = ((degrees / 360.0 * 65536.0).round() as i64 & 0xffff) as u64;
        w.bit(units != 0);
        if units != 0 {
            w.bits(units, 16);
        }
    }
    w
}

pub fn rotator_yaw(yaw_degrees: f32) -> BitWriter {
    let mut w = BitWriter::default();
    w.bit(false); // pitch
    let units = ((yaw_degrees / 360.0 * 65536.0).round() as i64 & 0xffff) as u64;
    w.bit(units != 0);
    if units != 0 {
        w.bits(units, 16);
    }
    w.bit(false); // roll
    w
}

/// A property update on an actor channel that is already open: no open flag, no exports, the actor's own
/// content block with the changed (handle, value) pairs.
pub fn update_bunch(sequence: u32, channel: u32, props: &[(u32, BitWriter)]) -> OutBunch {
    let mut block = BitWriter::default();
    block.bit(false); // checksum
    for (handle, value) in props {
        packed(&mut block, *handle);
        block.append(value);
    }
    packed(&mut block, 0);
    let mut d = BitWriter::default();
    d.bit(true); // bHasRepLayout
    d.bit(true); // bIsActor
    packed(&mut d, block.len_bits() as u32);
    d.append(&block);
    OutBunch { channel, open: false, close: false, must_map: false, exports: false, sequence, chtype: 2, data: d }
}

/// An asset the server tells the client about: the package it sits in and its own name, each with a static NetGUID.
pub struct Asset {
    pub pkg_guid: u32,
    pub pkg: &'static str,
    pub guid: u32,
    pub name: &'static str,
}

/// The default Battle Royale pickaxe.
pub const PICKAXE: Asset = Asset { pkg_guid: 31, pkg: "/Game/Athena/Items/Weapons/WID_Harvest_Pickaxe_Athena_C_T01", guid: 33, name: "WID_Harvest_Pickaxe_Athena_C_T01" };

/// One `FFortItemEntry` as the client reads it (the layout in `docs/net-layouts-1.8.1.md`, `RewardItems`), every property in
/// order: Count, ItemDefinition, Durability, Level, LoadedAmmo, AlterationDefinitions (empty), ItemSource, ItemGuid (A-D),
/// inventory_overflow_date, bIsReplicatedCopy, bIsDirty, PlayerName, HeroType, StateValues (empty), ParentInventory, Handle.
pub fn item_entry(asset: &Asset, count: i32, guid: [u32; 4], parent_inventory: u32) -> BitWriter {
    item_entry_loaded(asset, count, guid, parent_inventory, 0)
}

/// [`item_entry`] for a weapon with `loaded` rounds in it.
pub fn item_entry_loaded(asset: &Asset, count: i32, guid: [u32; 4], parent_inventory: u32, loaded: i32) -> BitWriter {
    let mut w = BitWriter::default();
    w.bits(count as u32 as u64, 32);
    packed(&mut w, asset.guid);
    w.bits(1.0f32.to_bits() as u64, 32); // Durability
    w.bits(0, 32); // Level
    w.bits(loaded as u32 as u64, 32); // LoadedAmmo
    w.bits(0, 16); // AlterationDefinitions: no elements
    w.bits(0, 32); // ItemSource: an empty string
    for part in guid {
        w.bits(part as u64, 32);
    }
    w.bit(false); // inventory_overflow_date
    w.bit(false); // bIsReplicatedCopy
    w.bit(false); // bIsDirty
    w.bits(0, 32); // PlayerName: an empty string
    packed(&mut w, 0); // HeroType: none
    w.bits(0, 16); // StateValues: no elements
    packed(&mut w, parent_inventory);
    w.bits(0, 32); // Handle
    w
}

pub const CHARACTER: Asset = Asset { pkg_guid: 39, pkg: "/Game/Athena/Items/Cosmetics/Characters/CID_005_Athena_Commando_M_Default", guid: 41, name: "CID_005_Athena_Commando_M_Default" };
pub const COSMETIC_PICKAXE: Asset = Asset { pkg_guid: 43, pkg: "/Game/Athena/Items/Cosmetics/Pickaxes/DefaultPickaxe", guid: 45, name: "DefaultPickaxe" };
pub const HEAD_PART: Asset = Asset { pkg_guid: 51, pkg: "/Game/Athena/Heroes/Meshes/Heads/M_Med_Soldier_Head_01_ATH", guid: 53, name: "M_Med_Soldier_Head_01_ATH" };
pub const BODY_PART: Asset = Asset { pkg_guid: 55, pkg: "/Game/Athena/Heroes/Meshes/Bodies/CP_005_Athena_Body", guid: 57, name: "CP_005_Athena_Body" };
pub const EMOTE_DANCE: Asset = Asset { pkg_guid: 63, pkg: "/Game/Animation/Game/MainPlayer/Montages/Emotes/Emote_DanceMoves", guid: 65, name: "Emote_DanceMoves" };
pub const EMOTE_PONY: Asset = Asset { pkg_guid: 67, pkg: "/Game/Animation/Game/MainPlayer/Montages/Emotes/Emote_RideThePony", guid: 69, name: "Emote_RideThePony" };
pub const EMOTE_HOPPIN_DIH: Asset = Asset { pkg_guid: 15_111, pkg: "/Game/Animation/Game/MainPlayer/Montages/Emotes/Emote_HoppinDih", guid: 15_113, name: "Emote_HoppinDih" };
/// Dance Moves' music. The montage asks for it with a feedback line (`Dance_01` of `Soldier_Male_Feedback`) that nothing plays in
/// these matches, so the server has the client play one of the original tracks (`ClientPlaySound`, PlayerController field 32), picked
/// as the browser game and the lobby (`helper` `DANCE_MUSIC`) pick them: soldier half the time, outlander or ninja a quarter each.
pub const DANCE_MUSIC: [Asset; 3] = [
    Asset { pkg_guid: 16201, pkg: "/Game/Sounds/Fort_Music/Dance/dance_soldier_03", guid: 16203, name: "dance_soldier_03" },
    Asset { pkg_guid: 16205, pkg: "/Game/Sounds/Fort_Music/Dance/outlander_dance01", guid: 16207, name: "outlander_dance01" },
    Asset { pkg_guid: 16209, pkg: "/Game/Sounds/Fort_Music/Dance/ninja_dance_01", guid: 16211, name: "ninja_dance_01" },
];

/// Which of [`DANCE_MUSIC`] a dance gets, from any number (the server uses the clock).
pub fn dance_music(roll: u64) -> &'static Asset {
    &DANCE_MUSIC[match roll % 4 {
        0 | 1 => 0,
        2 => 1,
        _ => 2,
    }]
}

/// `ClientPlaySound(Sound, VolumeMultiplier, PitchMultiplier)` (PlayerController field 32 of 252) for `sound`, at the default volume
/// and pitch (their "not the default" bits clear).
pub fn client_play_sound(sequence: u32, sound: &Asset) -> OutBunch {
    let mut p = BitWriter::default();
    p.bit(true);
    packed(&mut p, sound.guid);
    p.bit(false);
    p.bit(false);
    rpc_bunch_assets(sequence, 2, &[sound], 32, 252, &p)
}
pub const HERO: Asset = Asset { pkg_guid: 71, pkg: "/Game/Athena/Heroes/HID_005_Athena_Commando_M", guid: 73, name: "HID_005_Athena_Commando_M" };
pub const GLIDER: Asset = Asset { pkg_guid: 47, pkg: "/Game/Athena/Items/Cosmetics/Gliders/DefaultGlider", guid: 49, name: "DefaultGlider" };

fn latest_athena_profile(name: &str) -> Option<serde_json::Value> {
    let database = crate::open_db().ok()?;
    let account = crate::db::account_by_name(&database, name).ok().flatten()?;
    let base = format!("{:032x}", account.id);
    let modern = format!("{base}@modern");
    let conn = database.lock().ok()?;
    let mut best: Option<(String, serde_json::Value)> = None;
    for key in [base, modern] {
        let Ok(raw) = conn.query_row(
            "SELECT body FROM mcp_profiles WHERE account = ?1 AND profile_id = 'athena'",
            [&key],
            |row| row.get::<_, String>(0),
        ) else {
            continue;
        };
        let Ok(profile) = serde_json::from_str::<serde_json::Value>(&raw) else { continue };
        let updated = profile["updated"].as_str().unwrap_or("").to_string();
        if best.as_ref().is_none_or(|(prev, _)| updated >= *prev) {
            best = Some((updated, profile));
        }
    }
    best.map(|(_, profile)| profile)
}

fn equipped_slot_asset_id(profile: &serde_json::Value, stat: &str, prefix: &str) -> Option<String> {
    let selected = profile["stats"]["attributes"][stat].as_str()?;
    let template = profile["items"][selected]["templateId"].as_str().unwrap_or(selected);
    let (kind, id) = template.split_once(':')?;
    (kind.eq_ignore_ascii_case(prefix) && !id.is_empty() && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '_'))
        .then(|| id.to_string())
}

/// The outfit to draw: the one the lobby equipped (`equipped.json`, written by the services) when its parts are known
/// (`data/skin-parts-1.8.1.json`, made by `tools/skin_parts.py`), else the Recruit. Returns the character item and its part meshes.
fn outfit(account: Option<&str>) -> (Asset, Vec<Asset>, Asset) {
    let equipped = match account {
        Some(name) => latest_athena_profile(name).and_then(|profile| equipped_character(&profile)),
        None => super::gameplay::equipped("character"),
    };
    equipped.as_deref().and_then(outfit_for)
        .unwrap_or_else(|| (CHARACTER, vec![HEAD_PART, BODY_PART], HERO))
}

/// The glider the account equipped in the Locker (its Athena profile's `favorite_glider`), as an asset the pawn's Glider (90) names; the
/// default glider when there is none. The pawn used to get the default glider whatever the Locker said.
fn equipped_glider(account: Option<&str>) -> Asset {
    let id = account.and_then(|name| {
        let profile = latest_athena_profile(name)?;
        equipped_slot_asset_id(&profile, "favorite_glider", "AthenaGlider")
    });
    match id {
        Some(id) if id != GLIDER.name => {
            let leak = |s: String| -> &'static str { Box::leak(s.into_boxed_str()) };
            println!("[match] glider {id}");
            Asset { pkg_guid: 15_101, pkg: leak(format!("/Game/Athena/Items/Cosmetics/Gliders/{id}")), guid: 15_103, name: leak(id) }
        }
        _ => GLIDER,
    }
}

/// The pickaxe the account equipped in the Locker (its Athena profile's `favorite_pickaxe`), as an asset the pawn's Pickaxe (91) names; the
/// default pickaxe when there is none.
fn equipped_pickaxe(account: Option<&str>) -> Asset {
    let id = account.and_then(|name| {
        let profile = latest_athena_profile(name)?;
        equipped_slot_asset_id(&profile, "favorite_pickaxe", "AthenaPickaxe")
    });
    match id {
        Some(id) if id != COSMETIC_PICKAXE.name => {
            let leak = |s: String| -> &'static str { Box::leak(s.into_boxed_str()) };
            println!("[match] pickaxe {id}");
            Asset { pkg_guid: 15_105, pkg: leak(format!("/Game/Athena/Items/Cosmetics/Pickaxes/{id}")), guid: 15_107, name: leak(id) }
        }
        _ => COSMETIC_PICKAXE,
    }
}

fn equipped_character(profile: &serde_json::Value) -> Option<String> {
    let selected = profile["stats"]["attributes"]["favorite_character"].as_str()?;
    let template = profile["items"][selected]["templateId"].as_str().unwrap_or(selected);
    let (kind, id) = template.split_once(':')?;
    (kind.eq_ignore_ascii_case("AthenaCharacter") && !id.is_empty()).then(|| id.to_string())
}

fn outfit_for(id: &str) -> Option<(Asset, Vec<Asset>, Asset)> {
    const TABLE: &str = include_str!("../../data/skin-parts-1.8.1.json");
    let leak = |s: String| -> &'static str { Box::leak(s.into_boxed_str()) };
    let table: serde_json::Value = serde_json::from_str(TABLE).unwrap_or(serde_json::Value::Null);
    let (id, entry) = table.as_object()?.iter().find(|(key, _)| key.eq_ignore_ascii_case(id))?;
    let mut parts = entry["parts"].as_array()?.iter().filter_map(|part| part.as_str()).collect::<Vec<_>>();
    parts.sort_by_key(|part| if part.contains("/Heads/") { 0 } else if part.contains("/Bodies/") { 1 } else { 2 });
    if parts.len() < 2 || parts.len() > 6 || !parts[0].contains("/Heads/") || !parts[1].contains("/Bodies/") {
        return None;
    }
    if id == CHARACTER.name {
        return Some((CHARACTER, vec![HEAD_PART, BODY_PART], HERO));
    }
    let mut guid = 15_009;
    let mut assets = Vec::new();
    for part in parts {
        let name = part.rsplit('/').next().unwrap_or(part);
        assets.push(Asset { pkg_guid: guid, pkg: leak(part.to_string()), guid: guid + 2, name: leak(name.to_string()) });
        guid += 4;
    }
    let character = Asset {
        pkg_guid: 15_001,
        pkg: leak(format!("/Game/Athena/Items/Cosmetics/Characters/{id}")),
        guid: 15_003,
        name: leak(id.to_string()),
    };
    let hero = entry["hero"].as_str()?;
    let hero = Asset { pkg_guid: 15_005, pkg: leak(hero.to_string()), guid: 15_007, name: leak(hero.rsplit('/').next()?.to_string()) };
    println!("[match] outfit {id} with {} part(s)", assets.len());
    Some((character, assets, hero))
}

/// A property update for a default sub-object of an actor whose channel is open (read from the client: the PlayerState's `HealthSet` and
/// `AbilitySystemComponent`). The sub-object is stably named, so it is exported as (guid, outer actor, name) and the content block names it by
/// guid: `bHasRepLayout`, `bIsActor` = 0, the guid, `bStablyNamed` = 1, then the usual payload.
pub fn subobject_bunch(sequence: u32, channel: u32, guid: u32, outer_guid: u32, name: &str, props: &[(u32, BitWriter)]) -> OutBunch {
    let mut d = BitWriter::default();
    d.bit(false); // bHasRepLayoutExport
    d.bits(1, 32);
    packed(&mut d, guid);
    d.byte(1); // has a path
    packed(&mut d, outer_guid);
    d.byte(0); // the outer actor is already known: no path
    d.fstring(name);
    let mut block = BitWriter::default();
    block.bit(false); // checksum
    for (handle, value) in props {
        packed(&mut block, *handle);
        block.append(value);
    }
    packed(&mut block, 0);
    d.bit(true); // bHasRepLayout
    d.bit(false); // bIsActor
    packed(&mut d, guid);
    d.bit(true); // bStablyNamed
    packed(&mut d, block.len_bits() as u32);
    d.append(&block);
    OutBunch { channel, open: false, close: false, must_map: false, exports: true, sequence, chtype: 2, data: d }
}

/// A custom-delta field (a fast array) on a stably named sub-object of an open actor channel: the sub-object export, any assets the
/// items name, then the content block for the sub-object with no layout properties and one field (`field` of `max_index`).
pub fn subobject_custom_delta_bunch(sequence: u32, channel: u32, guid: u32, outer_guid: u32, name: &str, assets: &[&Asset], field: u32, max_index: u32, payload: &BitWriter) -> OutBunch {
    let mut d = BitWriter::default();
    d.bit(false); // bHasRepLayoutExport
    d.bits(1 + assets.len() as u64, 32);
    packed(&mut d, guid);
    d.byte(1);
    packed(&mut d, outer_guid);
    d.byte(0);
    d.fstring(name);
    for a in assets {
        packed(&mut d, a.guid);
        d.byte(1);
        packed(&mut d, a.pkg_guid);
        d.byte(1);
        packed(&mut d, 0);
        d.fstring(a.pkg);
        d.fstring(a.name);
    }
    let mut block = BitWriter::default();
    block.bit(false); // checksum
    packed(&mut block, 0); // no layout properties
    block.int(field, max_index + 1);
    packed(&mut block, payload.len_bits() as u32);
    block.append(payload);
    d.bit(true); // bHasRepLayout
    d.bit(false); // bIsActor
    packed(&mut d, guid);
    d.bit(true); // bStablyNamed
    packed(&mut d, block.len_bits() as u32);
    d.append(&block);
    OutBunch { channel, open: false, close: false, must_map: false, exports: true, sequence, chtype: 2, data: d }
}

/// The native movement abilities every player has (`FortGameplayAbility_*` in /Script/FortniteGame), as their class default objects.
pub const ABILITIES: [Asset; 4] = [
    Asset { pkg_guid: 11, pkg: "/Script/FortniteGame", guid: 201, name: "Default__FortGameplayAbility_Jump" },
    Asset { pkg_guid: 11, pkg: "/Script/FortniteGame", guid: 203, name: "Default__FortGameplayAbility_Sprint" },
    Asset { pkg_guid: 11, pkg: "/Script/FortniteGame", guid: 205, name: "Default__FortGameplayAbility_Crouch" },
    Asset { pkg_guid: 11, pkg: "/Script/FortniteGame", guid: 207, name: "Default__FortGameplayAbility_Land" },
];

/// One `FGameplayAbilitySpec` as the fast array sends it (every replicated field in order): Handle, Ability, Level, InputID,
/// SourceObject, ReplicatedInstances (empty).
pub fn ability_spec(handle: i32, ability: &Asset) -> BitWriter {
    ability_spec_from(handle, ability, 0)
}

/// [`ability_spec`] granted by an object (a weapon's fire ability names its weapon: without it the client logs `Ability ... has an ammo cost
/// but no weapon!` and does not fire).
pub fn ability_spec_from(handle: i32, ability: &Asset, source: u32) -> BitWriter {
    ability_spec_full(handle, ability, source, &[])
}

/// [`ability_spec_from`] with the ability's replicated instances (an instanced, replicated ability waits for the server's instance: the
/// client otherwise logs `InternalTryActivateAbility called but instanced ability is missing!`).
pub fn ability_spec_full(handle: i32, ability: &Asset, source: u32, instances: &[u32]) -> BitWriter {
    let mut w = BitWriter::default();
    w.bits(handle as u32 as u64, 32);
    packed(&mut w, ability.guid);
    w.bits(1, 32); // Level
    w.bits(-1i32 as u32 as u64, 32); // InputID: none
    packed(&mut w, source); // SourceObject
    w.bits(instances.len() as u64, 16); // ReplicatedInstances
    for &i in instances {
        packed(&mut w, i);
    }
    w
}

/// A property update on an open actor channel that refers to assets the client has not been told about: they are exported
/// in the same bunch.
pub fn update_bunch_assets(sequence: u32, channel: u32, assets: &[&Asset], props: &[(u32, BitWriter)]) -> OutBunch {
    let mut d = BitWriter::default();
    d.bit(false); // bHasRepLayoutExport
    d.bits(assets.len() as u64, 32);
    for a in assets {
        packed(&mut d, a.guid);
        d.byte(1);
        packed(&mut d, a.pkg_guid);
        d.byte(1);
        packed(&mut d, 0);
        d.fstring(a.pkg);
        d.fstring(a.name);
    }
    let mut block = BitWriter::default();
    block.bit(false);
    for (handle, value) in props {
        packed(&mut block, *handle);
        block.append(value);
    }
    packed(&mut block, 0);
    d.bit(true);
    d.bit(true);
    packed(&mut d, block.len_bits() as u32);
    d.append(&block);
    OutBunch { channel, open: false, close: false, must_map: false, exports: true, sequence, chtype: 2, data: d }
}

/// [`update_bunch_assets`], and the client waits until every asset (and its package) has loaded before applying it: the
/// must-be-mapped list follows the exports. Without it a bot wearing an outfit the client has not loaded gets no mesh
/// (`GetObjectFromNetGUID: Failed to find outer`).
pub fn update_bunch_assets_loaded(sequence: u32, channel: u32, assets: &[&Asset], props: &[(u32, BitWriter)]) -> OutBunch {
    let b = update_bunch_assets(sequence, channel, assets, props);
    let exports_bits = 1 + 32 + assets.iter().map(|a| export_bits(a)).sum::<usize>();
    let guids: Vec<u32> = assets.iter().flat_map(|a| [a.guid, a.pkg_guid]).collect();
    with_must_map(b, exports_bits, &guids)
}

/// [`actor_bunch`], and the client waits until the archetype's package has loaded before spawning the actor (an actor
/// whose class the client has not loaded yet is otherwise dropped: `SerializeNewActor. Unresolved Archetype GUID`).
pub fn actor_bunch_loaded(sequence: u32, channel: u32, actor_guid: u32, arch: &Arch, props: &[(u32, BitWriter)]) -> OutBunch {
    let b = actor_bunch(sequence, channel, actor_guid, arch, None, props);
    let as_asset = Asset { pkg_guid: arch.pkg_guid, pkg: arch.pkg, guid: arch.guid, name: arch.name };
    with_must_map(b, 1 + 32 + export_bits(&as_asset), &[arch.guid, arch.pkg_guid])
}

/// Puts a must-be-mapped list (a 16-bit count, then the packed guids) after the first `exports_bits` bits of a bunch.
fn with_must_map(mut b: OutBunch, exports_bits: usize, guids: &[u32]) -> OutBunch {
    let bits = bits_of(&b.data);
    let mut d = BitWriter::default();
    for &bit in &bits[..exports_bits] {
        d.bit(bit);
    }
    d.bits(guids.len() as u64, 16);
    for &g in guids {
        packed(&mut d, g);
    }
    for &bit in &bits[exports_bits..] {
        d.bit(bit);
    }
    b.data = d;
    b.must_map = true;
    b
}

/// How many bits one asset's export takes (as `update_bunch_assets` writes it).
fn export_bits(a: &Asset) -> usize {
    let mut w = BitWriter::default();
    packed(&mut w, a.guid);
    w.byte(1);
    packed(&mut w, a.pkg_guid);
    w.byte(1);
    packed(&mut w, 0);
    w.fstring(a.pkg);
    w.fstring(a.name);
    w.len_bits()
}

fn bits_of(w: &BitWriter) -> Vec<bool> {
    let n = w.len_bits();
    let bytes = w.clone().bytes_only();
    (0..n).map(|i| bytes[i / 8] >> (i % 8) & 1 == 1).collect()
}

/// A property update that also carries one custom-delta field (a fast array such as `FortInventory.Inventory`), with the
/// assets it refers to exported in the same bunch. `field` is the field's index in the class's net cache and `max_index`
/// the highest index of that cache.
pub fn custom_delta_bunch(sequence: u32, channel: u32, assets: &[&Asset], field: u32, max_index: u32, payload: &BitWriter) -> OutBunch {
    let mut d = BitWriter::default();
    d.bit(false); // bHasRepLayoutExport
    d.bits(assets.len() as u64, 32);
    for a in assets {
        packed(&mut d, a.guid);
        d.byte(1); // bHasPath
        packed(&mut d, a.pkg_guid);
        d.byte(1);
        packed(&mut d, 0);
        d.fstring(a.pkg);
        d.fstring(a.name);
    }
    let mut block = BitWriter::default();
    block.bit(false); // checksum
    packed(&mut block, 0); // no replicated properties
    block.int(field, max_index + 1);
    packed(&mut block, payload.len_bits() as u32);
    block.append(payload);
    d.bit(true); // bHasRepLayout
    d.bit(true); // bIsActor
    packed(&mut d, block.len_bits() as u32);
    d.append(&block);
    OutBunch { channel, open: false, close: false, must_map: false, exports: true, sequence, chtype: 2, data: d }
}

/// `FFastArraySerializer` delta for a list where `entries` (replication id, entry) are new: the array key, the base key, the
/// number deleted, the number changed, then each changed entry's id and body.
pub fn fast_array_adds(key: i32, entries: &[(i32, BitWriter)]) -> BitWriter {
    let mut w = BitWriter::default();
    w.bits(key as u32 as u64, 32); // ArrayReplicationKey
    w.bits(0, 32); // BaseReplicationKey
    w.bits(0, 32); // deleted
    w.bits(entries.len() as u64, 32); // changed
    for (id, body) in entries {
        w.bits(*id as u32 as u64, 32);
        w.append(body);
    }
    w
}

/// The value of a `FQuickBar.Slots` array (QuickBars handle 19 for the primary bar, 24 for the secondary): the element count,
/// then each element by its 1-based index with its own handle list. An element is `Items` (handle 1, an array of `FGuid`s, each
/// element's handles A-D being 1-4) and `bEnabled` (handle 2).
pub fn quickbar_slots(slots: &[Option<[u32; 4]>]) -> BitWriter {
    let mut w = BitWriter::default();
    w.bits(slots.len() as u64, 16);
    let variant: u32 = std::env::var("RETRORA_GS_QB").ok().and_then(|v| v.parse().ok()).unwrap_or(4);
    if variant == 0 {
        packed(&mut w, 0);
        return w;
    }
    if variant >= 3 {
        // Handles run on across the elements: element i's Items is 2i+1 and its bEnabled 2i+2.
        for (i, item) in slots.iter().enumerate() {
            if let (Some(guid), true) = (item, variant >= 4) {
                packed(&mut w, 2 * i as u32 + 1);
                w.bits(1, 16);
                for (n, part) in guid.iter().enumerate() {
                    packed(&mut w, n as u32 + 1);
                    w.bits(*part as u64, 32);
                }
                packed(&mut w, 0);
            }
            packed(&mut w, 2 * i as u32 + 2);
            w.bit(true);
        }
        packed(&mut w, 0);
        return w;
    }
    for (i, item) in slots.iter().enumerate() {
        packed(&mut w, i as u32 + 1);
        if let (Some(guid), true) = (item, variant >= 2) {
            packed(&mut w, 1); // Items
            w.bits(1, 16); // one guid
            packed(&mut w, 1); // element 0 of Items
            for (n, part) in guid.iter().enumerate() {
                packed(&mut w, n as u32 + 1);
                w.bits(*part as u64, 32);
            }
            packed(&mut w, 0); // end of the guid
            packed(&mut w, 0); // end of Items
        }
        packed(&mut w, 2); // bEnabled
        w.bit(true);
        packed(&mut w, 0); // end of the slot
    }
    packed(&mut w, 0); // end of Slots
    w
}

/// A reliable RPC on an open actor channel: a content block with no properties holding one function call.
/// `max_index` is the class's highest net index (its field-index width follows from it).
/// [`rpc_bunch`] whose parameters name assets the client has not been told about: they are exported in the same bunch (as
/// [`update_bunch_assets`] does for properties).
pub fn rpc_bunch_assets(sequence: u32, channel: u32, assets: &[&Asset], index: u32, max_index: u32, params: &BitWriter) -> OutBunch {
    let plain = rpc_bunch(sequence, channel, index, max_index, params);
    let mut d = BitWriter::default();
    d.bit(false); // bHasRepLayoutExport
    d.bits(assets.len() as u64, 32);
    for a in assets {
        packed(&mut d, a.guid);
        d.byte(1);
        packed(&mut d, a.pkg_guid);
        d.byte(1);
        packed(&mut d, 0);
        d.fstring(a.pkg);
        d.fstring(a.name);
    }
    d.append(&plain.data);
    OutBunch { exports: true, data: d, ..plain }
}

/// The HUD class the real server gives an Athena player (`AFortGameModeAthena`'s native default; the Athena_GameMode blueprint does
/// not change it). Without it the client keeps a default HUD, and what checks for an `AFortUIPvP` HUD (PC+0x418) does nothing: the
/// game-over screen (ClientShowGameOverWidget, RVA 0x873060) for one.
pub const FORT_UI_PVP: Asset = Asset { pkg_guid: 11, pkg: "/Script/FortniteGame", guid: 451, name: "FortUIPvP" };

pub fn rpc_bunch(sequence: u32, channel: u32, index: u32, max_index: u32, params: &BitWriter) -> OutBunch {
    let mut call = BitWriter::default();
    call.int(index, max_index + 1);
    packed(&mut call, params.len_bits() as u32);
    call.append(params);
    let mut d = BitWriter::default();
    d.bit(false); // bHasRepLayout
    d.bit(true); // bIsActor
    packed(&mut d, call.len_bits() as u32);
    d.append(&call);
    OutBunch { channel, open: false, close: false, must_map: false, exports: false, sequence, chtype: 2, data: d }
}

/// Control messages (`NMT_*`) as the 4.16 client numbers them.
pub mod nmt {
    pub const HELLO: u8 = 0;
    pub const WELCOME: u8 = 1;
    pub const UPGRADE: u8 = 2;
    pub const CHALLENGE: u8 = 3;
    pub const NETSPEED: u8 = 4;
    pub const LOGIN: u8 = 5;
    pub const FAILURE: u8 = 6;
    pub const JOIN: u8 = 9;
}

/// What a connection last heard from its client, for the line that explains a client gone silent: whether it asked to leave,
/// its last RPC, and whether it was still sending moves (a pawn that stands still while moves arrive is a player standing still;
/// one with no moves at all is a client that stopped driving its pawn).
#[derive(Default)]
struct Heard {
    moves_since_log: u32,
    last_move_at: Option<f32>,
    last_rpc: Option<(u32, u32)>,
    asked_to_leave: bool,
    tick_panics: u32,
}

/// A connection after the handshake.
pub struct Conn {
    out_id: u32,
    out_seq: u32,
    in_seq: u32,
    /// Client packet ids to acknowledge in the next packet.
    to_ack: Vec<u32>,
    /// Every reliable bunch sent and not yet acknowledged, to send again if its packet is lost.
    unacked: Vec<Unacked>,
    pub challenge: String,
    /// Season 1 vs Winterfest/modern: Welcome map and whether Join may spawn 1.8.1 actors.
    family: crate::match_family::MatchFamily,
    /// What Welcome names: `RETRORA_GS_MAP` / `RETRORA_GS_MODE` override the family defaults.
    map: String,
    game_mode: String,
    joined: bool,
    /// The reliable sequence of the first bunch on an actor channel.
    actor_seq: u32,
    chan_seq: std::collections::HashMap<u32, u32>,
    /// Extra sequence numbers a channel's split bunches took: added to every bunch on that channel when it is sent (sequences
    /// are handed out when a bunch is made, before anyone knows it will be split).
    seq_shift: std::collections::HashMap<u32, u32>,
    /// When the client joined, for the match clock.
    joined_at: Option<std::time::Instant>,
    last_sync: f32,
    /// 0 warmup on the island, 1 the battle bus is flying.
    stage: u8,
    bus_spawned: bool,
    jumped: bool,
    equipped: bool,
    /// When the player left the bus, seconds after the join; the skydive flags follow a moment later.
    jumped_at: Option<f32>,
    skydive_flags_sent: bool,
    parachute_open: bool,
    skydive_ended: bool,
    /// The client's last reported position (from `ServerMove`).
    pub pawn_at: Option<(f32, f32, f32)>,
    last_pos_log: f32,
    play_bit: bool,
    /// The channel and NetGUID of the pawn the player controls now: 5/8 from the join, a fresh one once they jump off the bus.
    pawn_ch: u32,
    ground_z: Option<f32>,
    in_jump: bool,
    move_debug: u32,
    pawn_guid: u32,
    /// The emote being played, where the pawn stood when it began, and whether it was already restarted once the pawn moved
    /// (the client drops an emote montage when the pawn walks, so it is played again once, with the pawn moving).
    emote: Option<(&'static Asset, (f32, f32, f32), bool)>,
    last_rescue: f32,
    /// The player fell out of the world after landing (the level's kill height): eliminated on the next match tick.
    fell_out: bool,
    move_parse_failures: u32,
    landing_ref: Option<(f32, f32)>,
    /// Seconds after the join when the bus started flying (its start time is two seconds later).
    bus_started_at: f32,
    /// This match's bus route (a random line across the island; `started_at` is set when the bus sets off).
    route: super::bots::BusPath,
    /// The bots of this match (Retrora's Fortnite settings), from the moment the bus sets off.
    bot_match: Option<BotMatch>,
    bots_checked: bool,
    /// Cross-play: this client's place in the shared match (see `crossplay.rs`); None for a private match.
    shared: Option<SharedPlay>,
    /// Voice chat: 0 nothing sent, 1 signed in, 2 joined the match channel.
    voice_step: u8,
    /// The map's building foundations have been opened (POI buildings stream in on the client only when the server shows them).
    foundations_sent: bool,
    /// The starter rifle has been handed to the pawn (after landing).
    rifle_given: bool,
    /// The newest client move not yet acknowledged (its time stamp).
    move_to_ack: Option<f32>,
    /// When the client's loading screen dropped (ServerLoadingScreenDropped, seconds after its join): the island is on screen. The
    /// warmup counts from here, not from the join, which comes while the client is still loading (it used to see the island only as
    /// the bus left); its first move is no signal either (0.7 s after the join, still loading). The shared match is joined here too.
    ready_at: Option<f32>,
    /// The warmup's end as the client was last told it (GameState WarmupCountdownEndTime, seconds after the join), with the HUD
    /// refresh that goes with it (see `Conn::announce_warmup`).
    warmup_end_sent: Option<f32>,
    /// The player has a map marker (PlayerState MapIndicatorPos is set).
    map_marker: bool,
    /// Map props the pickaxe has hit (by path): health left. A prop at none is broken (`Conn::break_prop`), and kept at 0.
    prop_health: std::collections::HashMap<String, f32>,
    /// The weak spot on the prop being harvested, and how many weak spots have been made (their guids and channels).
    weak_spot: Option<WeakSpot>,
    weak_spots_made: u32,
    /// Weak spot channels to close later (seconds into the match): a hit weak spot stays a second for its crack to play.
    weak_spots_to_close: Vec<(u32, f32)>,
    /// Props whose actor channel is open (for their weak spot list): path -> (channel, guid).
    prop_channels: std::collections::HashMap<String, (u32, u32)>,
    /// The health sets made for those props (`send_prop_health`): path -> the set's guid.
    prop_health_sets: std::collections::HashMap<String, u32>,
    prop_health_sets_made: u32,
    /// The level-placed actors' static guids (`show_foundations`), kept so a broken prop names its level by the same guids; and the
    /// guids for props themselves (from PROP_GUID, odd).
    foundation_guids: Option<StaticGuids>,
    prop_guids: StaticGuids,
    /// PersistentLevel guids the server has exported, and their (package, world): a later hit names its actor by such a guid.
    level_names: std::collections::HashMap<u32, (String, String)>,
    props_broken: u32,
    /// Server-side checks on the client's moves and hits (`native_integrity.rs`), and how many breaks have been flagged.
    move_guard: super::native_integrity::MoveGuard,
    shot_guard: super::native_integrity::ShotGuard,
    flagged_breaks: u32,
    /// The player boarded the bus without a pawn (PlayerController.Pawn cleared), as in the real game: the camera then follows
    /// the aircraft instead of the warmup pawn, and the pawn is not carried along under the bus.
    riding_without_pawn: bool,
    /// A partial bunch being joined on the PlayerState channel (its bits so far, and whether it starts with exports).
    partial: Option<(Vec<bool>, bool)>,
    /// The rifle's rounds in the magazine and in reserve (the inventory's ammo entry), a reload in progress (when it finishes,
    /// seconds after the join), and the inventory's fast-array replication key.
    rifle_mag: i32,
    rifle_reserve: i32,
    reload_done_at: Option<f32>,
    inventory_key: i32,
    test_inv_sent: bool,
    /// The player's inventory (sent whole on every change) and the pickups in the world.
    inventory: Vec<InvItem>,
    pickups: Vec<Pickup>,
    /// The player's view yaw and pitch (degrees), from their moves' packed View.
    view_yaw: f32,
    view_pitch: f32,
    /// The chests and ammo boxes opened as static actors.
    containers: Vec<Container>,
    /// Weapons picked up, the primary quickbar's slots (item guids), the ability list's replication key, and which held weapon a
    /// reload in progress is for (None: the starter rifle).
    held: Vec<HeldWeapon>,
    quickbar: Vec<Option<[u32; 4]>>,
    ability_key: i32,
    reload_weapon: Option<usize>,
    /// The player's account (from the AuthTicket at login) and whether it may use the admin panel; the cheat flags it has on, god
    /// mode, and admin actions waiting for the bot match (heal, win).
    account: Option<String>,
    /// This match's counts for the Season 1 daily challenges (`mcp::ATHENA_DAILIES` stat names), saved once when the match ends
    /// for the player (`send_daily_progress`), and the stat of the gun that last hit a bot (its elimination counts for it).
    daily: Vec<(&'static str, i64)>,
    daily_sent: bool,
    last_gun_stat: Option<&'static str>,
    admin: bool,
    admin_polled_at: Option<std::time::Instant>,
    cheats: Vec<&'static str>,
    god: bool,
    admin_heal: bool,
    admin_win: bool,
    /// The admin panel's "start the bus now".
    admin_bus: bool,
    /// Building: the pieces placed, the build item in hand (0 wall .. 3 roof, 4 the edit tool), the material chosen (0 wood, 1 stone,
    /// 2 metal), the tool channels already open, and the piece being edited.
    placed: Vec<Placed>,
    build_item: usize,
    build_material: usize,
    tools_open: Vec<u32>,
    editing: Option<u32>,
    /// Shots the client reported since the last tick.
    shots: Vec<Shot>,
    /// The map's MapInfo actor has been named to the client.
    map_info_sent: bool,
    /// The spawn island's floor loot has been placed for the warmup.
    warmup_loot_sent: bool,
    heard: Heard,
    /// Actor bunches waiting to go out once [`SOFT_UNACKED`] has room (bus floor loot, foundations, etc.).
    pending_out: Vec<OutBunch>,
    /// Last time a pacing line was printed; drains spam every tick otherwise.
    last_pace_log: Option<std::time::Instant>,
}

/// `ReplicatedWorldTimeSeconds` the server sent when the client joined; the match clock runs on from it.
const WORLD_TIME_AT_JOIN: f32 = 120.0;
/// The battle bus: where it starts, how fast it flies (units per second) and for how long. It flies along +X over
/// the middle of the island.
/// The bus's cruise height and speed (the route itself is random per match: `BusPath::random`).
pub(crate) const BUS_HEIGHT: f32 = 20_000.0;
pub(crate) const BUS_SPEED: f32 = 4_000.0;
/// How far above the aircraft's origin the riding pawn sits, so the camera is not inside the bus.
const BUS_RIDER_HEIGHT: f32 = 0.0;
/// How far below the bus the carried pawn rides, so the camera sits under it and sees it.
const BUS_CARRY_HEIGHT: f32 = -400.0;
/// The camera follows the aircraft during the ride (ClientSetViewTarget(aircraft)), as in the real game: the bus is seen from behind.
/// Without it the camera stayed on the pawn carried under the bus and showed only sky. `RETRORA_GS_BUSCAM=0` off.
fn bus_camera() -> bool {
    std::env::var("RETRORA_GS_BUSCAM").as_deref() != Ok("0")
}

/// How long after the jump the skydive flags are sent.
const SKYDIVE_FLAG_DELAY: f32 = 1.5;
/// Seconds after the jump the glider opens when the height above the ground is unknown, and the skydive state ends at the latest.
const GLIDER_DELAY: f32 = 5.0;
const SKYDIVE_END: f32 = 40.0;
/// A client that has not moved this long after its join is taken as in the match (see `Conn::ready_at`).
const READY_LATEST: f32 = 60.0;

/// The glider opens this far above the ground (uu), as the real game opens it on its own near the ground.
const GLIDER_HEIGHT: f32 = 4_000.0;
/// ... and in any case this long after the jump.
const GLIDER_LATEST: f32 = 20.0;
/// A gliding pawn whose height has stopped changing counts as landed when it is at most this far above the terrain (a roof of the
/// tallest streamed buildings is below it; a glider at this height still falls).
const LANDED_MAX_ABOVE_TERRAIN: f32 = 3_000.0;

/// The baked 1.8.1 height map, loaded once for the process (None when it cannot be found).
pub(crate) fn island_map() -> Option<&'static super::heightmap::HeightMap> {
    island_map_for("1.8.1")
}

/// The baked height map for `build` (`"1.8.1"` Athena or `"28.01"` Helios), loaded once per process.
pub(crate) fn island_map_for(build: &str) -> Option<&'static super::heightmap::HeightMap> {
    static MAP_181: std::sync::OnceLock<Option<super::heightmap::HeightMap>> = std::sync::OnceLock::new();
    static MAP_2801: std::sync::OnceLock<Option<super::heightmap::HeightMap>> = std::sync::OnceLock::new();
    match build {
        "28.01" => MAP_2801.get_or_init(|| super::heightmap::HeightMap::load("28.01").ok()).as_ref(),
        _ => MAP_181.get_or_init(|| super::heightmap::HeightMap::load("1.8.1").ok()).as_ref(),
    }
}

/// How high a pawn (its capsule centre) is above the baked ground under it; None off the map or without a height map.
fn height_above_ground(at: (f32, f32, f32)) -> Option<f32> {
    use super::bots::Ground;
    Some(at.2 - CAPSULE_HALF_HEIGHT - island_map()?.ground_z(at.0, at.1)?)
}
/// The highest net field index of the Athena pawn class (the width of an RPC's field index).
const PAWN_MAX_INDEX: u32 = 106;

impl Conn {
    /// Seeds from the cookie the handshake ack carried.
    pub fn new(cookie: &[u8]) -> Self {
        Self::new_with_family(cookie, crate::match_family::from_env_or_active_build())
    }

    /// Seeds from the cookie with an explicit match family (e.g. `Winterfest28` from a UE5 `28.01` StatelessConnect ack).
    pub fn new_with_family(cookie: &[u8], family: crate::match_family::MatchFamily) -> Self {
        let w0 = (u16::from_le_bytes([cookie[0], cookie[1]]) & 0x3fff) as u32;
        let w1 = (u16::from_le_bytes([cookie[2], cookie[3]]) & 0x3fff) as u32;
        let (map, game_mode) = crate::match_family::welcome_map_mode(family);
        println!("[match] family {} (map {})", family.label(), map);
        Self { out_id: w0, out_seq: w0 & (MAX_CHSEQUENCE - 1), in_seq: w1 & (MAX_CHSEQUENCE - 1), to_ack: Vec::new(),
            unacked: Vec::new(),
            challenge: String::new(),
            family,
            map,
            game_mode,
            joined: false,
            joined_at: None,
            last_sync: 0.0,
            stage: 0,
            bus_spawned: false,
            jumped: false,
            equipped: false,
            jumped_at: None,
            skydive_flags_sent: false,
            parachute_open: false,
            skydive_ended: false,
            pawn_at: None,
            last_pos_log: 0.0,
            play_bit: false,
            pawn_ch: 5,
            ground_z: None,
            in_jump: false,
            move_debug: 0,
            pawn_guid: 8,
            emote: None,
            last_rescue: -10.0,
            fell_out: false,
            move_parse_failures: 0,
            landing_ref: None,
            bus_started_at: 0.0,
            route: {
                let seed = std::env::var("RETRORA_GS_BUS_SEED").ok().and_then(|v| v.parse().ok()).unwrap_or_else(|| {
                    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos() as u64).unwrap_or(7)
                });
                let mut route = super::bots::BusPath::random(&mut super::bots::Rng::new(seed), 0.0, BUS_HEIGHT, BUS_SPEED);
                if let Some(map) = island_map() {
                    route.fit_to_land(map);
                }
                route
            },
            bot_match: None,
            bots_checked: false,
            shared: None,
            voice_step: 0,
            foundations_sent: false,
            rifle_given: false,
            move_to_ack: None,
            ready_at: None,
            warmup_end_sent: None,
            map_marker: false,
            prop_health: std::collections::HashMap::new(),
            weak_spot: None,
            weak_spots_made: 0,
            prop_channels: std::collections::HashMap::new(),
            prop_health_sets: std::collections::HashMap::new(),
            prop_health_sets_made: 0,
            weak_spots_to_close: Vec::new(),
            foundation_guids: None,
            prop_guids: StaticGuids::new(PROP_GUID),
            level_names: std::collections::HashMap::new(),
            props_broken: 0,
            move_guard: Default::default(),
            shot_guard: Default::default(),
            flagged_breaks: 0,
            riding_without_pawn: false,
            partial: None,
            rifle_mag: RIFLE_MAGAZINE,
            rifle_reserve: 240,
            reload_done_at: None,
            inventory_key: 1,
            test_inv_sent: false,
            inventory: {
                let mut inv = vec![InvItem { id: 1, asset: &PICKAXE, count: 1, guid: [1, 2, 3, 4], loaded: 0 }];
                if starter_rifle() {
                    inv.push(InvItem { id: 2, asset: &RIFLE_ITEM, count: 1, guid: RIFLE_GUID, loaded: RIFLE_MAGAZINE });
                    inv.push(InvItem { id: 3, asset: &RIFLE_AMMO, count: 240, guid: [21, 22, 23, 24], loaded: 0 });
                }
                if building() {
                    let first = inv.len() as i32 + 1;
                    for (k, asset) in BUILD_ITEMS.into_iter().enumerate() {
                        inv.push(InvItem { id: first + k as i32, asset, count: 1, guid: build_item_guid(k), loaded: 0 });
                    }
                }
                // `RETRORA_GS_START_MATS=n`: start with n of each material (a test, or a building playground).
                if let Some(n) = std::env::var("RETRORA_GS_START_MATS").ok().and_then(|v| v.parse::<i32>().ok()) {
                    for (k, asset) in [&WOOD, &STONE, &METAL].into_iter().enumerate() {
                        let id = inv.len() as i32 + 1;
                        inv.push(InvItem { id, asset, count: n.min(999), guid: [740 + 4 * k as u32, 741 + 4 * k as u32, 742 + 4 * k as u32, 743 + 4 * k as u32], loaded: 0 });
                    }
                }
                inv
            },
            pickups: Vec::new(),
            view_yaw: 0.0,
            view_pitch: 0.0,
            containers: Vec::new(),
            daily: Vec::new(),
            daily_sent: false,
            last_gun_stat: None,
            held: Vec::new(),
            quickbar: {
                let mut slots: Vec<Option<[u32; 4]>> = vec![Some([1, 2, 3, 4]), None, None, None, None, None];
                if starter_rifle() {
                    slots[1] = Some(RIFLE_GUID);
                }
                slots
            },
            ability_key: 1,
            reload_weapon: None,
            account: None,
            admin: false,
            admin_polled_at: None,
            cheats: Vec::new(),
            god: false,
            admin_heal: false,
            admin_bus: false,
            admin_win: false,
            placed: Vec::new(),
            build_item: 0,
            build_material: 0,
            tools_open: Vec::new(),
            editing: None,
            shots: Vec::new(),
            map_info_sent: false,
            warmup_loot_sent: false,
            heard: Heard::default(),
            pending_out: Vec::new(),
            last_pace_log: None,
            chan_seq: std::collections::HashMap::new(),
            seq_shift: std::collections::HashMap::new(),
            actor_seq: (w0 & (MAX_CHSEQUENCE - 1)) + 1,
        }
    }

    /// The next reliable sequence number on an actor channel (each channel counts on from the same seed).
    /// The pawn property update that makes the client (re)start `montage` (PawnMontage + RepAnimMontageInfo, play bits flipped).
    fn emote_bunch(&mut self, montage: &'static Asset, stop: bool) -> OutBunch {
        self.play_bit = !self.play_bit;
        self.pawn_emote_bunch(self.pawn_ch, montage, self.play_bit, stop)
    }

    fn pawn_emote_bunch(&mut self, channel: u32, montage: &'static Asset, play_bit: bool, stop: bool) -> OutBunch {
        let seq = self.next_seq(channel);
        let mut m = BitWriter::default();
        packed(&mut m, montage.guid);
        let mut m2 = BitWriter::default();
        packed(&mut m2, montage.guid);
        let mut section = BitWriter::default();
        section.byte(0);
        // Character.RepAnimMontageInfo (handles 102-109): AnimMontage, PlayRate, Position, BlendTime, NextSectionID,
        // ForcePlayBit, IsStopped, SkipPositionCorrection.
        update_bunch_assets(
            seq,
            channel,
            &[montage],
            &[
                (84, m),
                (85, flag(play_bit)),
                (102, m2),
                (103, float(1.0)),
                (104, float(0.0)),
                (105, float(0.25)),
                (106, section),
                (107, flag(play_bit)),
                (108, flag(stop)),
                (109, flag(false)),
            ],
        )
    }

    fn next_seq(&mut self, channel: u32) -> u32 {
        let seed = self.actor_seq;
        let counter = self.chan_seq.entry(channel).or_insert(seed - 1);
        *counter = (*counter + 1) % MAX_CHSEQUENCE;
        *counter
    }

    fn send(&mut self, messages: &[Vec<u8>], extra: Vec<OutBunch>) -> Vec<Vec<u8>> {
        let mut acks = std::mem::take(&mut self.to_ack);
        if std::env::var("RETRORA_GS_NOACK").is_ok() {
            acks.clear();
        }
        let mut bunches: Vec<OutBunch> = Vec::new();
        for m in messages {
            self.out_seq = (self.out_seq + 1) % MAX_CHSEQUENCE;
            let mut data = BitWriter::default();
            data.bytes(m);
            bunches.push(OutBunch { channel: 0, open: false, close: false, must_map: false, exports: false, sequence: self.out_seq, chtype: 1, data });
        }
        // Fresh extras first (bus / pawn / control of this tick), then anything held back from an earlier flood.
        // A few fresh bunches may still go when the soft window is full so bus/pawn are not stuck behind held loot;
        // a bulk flood is capped at the soft window (see [`FRESH_PRIORITY`]).
        let fresh = extra.len();
        let mut queue = extra;
        queue.extend(std::mem::take(&mut self.pending_out));
        let headroom = SOFT_UNACKED.saturating_sub(self.unacked.len());
        // Fresh priority may briefly exceed the soft window, but never past SOFT+FRESH_PRIORITY (bots used to climb to ~463).
        let room = (SOFT_UNACKED + FRESH_PRIORITY).saturating_sub(self.unacked.len());
        let take = room.min(headroom.max(fresh.min(FRESH_PRIORITY))).min(queue.len());
        if take < queue.len() {
            let pending = queue.split_off(take);
            if pending.len() >= 16 {
                let now = std::time::Instant::now();
                let quiet = self.last_pace_log.is_none_or(|t| now.duration_since(t).as_secs() >= 2);
                if quiet {
                    println!(
                        "[net] pacing outbound: {} unacked, holding {} bunch(es) (soft {})",
                        self.unacked.len(),
                        pending.len(),
                        SOFT_UNACKED
                    );
                    self.last_pace_log = Some(now);
                }
            }
            self.pending_out = pending;
        }
        // A bunch too big for a packet goes in parts, one packet each, after the rest; its channel's later sequences move on.
        let mut big: Vec<OutBunch> = Vec::new();
        for mut b in queue {
            if b.channel != 0 {
                let shift = self.seq_shift.get(&b.channel).copied().unwrap_or(0);
                b.sequence = (b.sequence + shift) % MAX_CHSEQUENCE;
            }
            if b.data.len_bits() > SPLIT_BITS && b.channel != 0 {
                let parts = split_bunch(&b).len() as u32;
                *self.seq_shift.entry(b.channel).or_insert(0) += parts - 1;
                println!("[net] channel {} bunch {} of {} bits goes in {parts} parts", b.channel, b.sequence, b.data.len_bits());
                big.push(b);
            } else {
                bunches.push(b);
            }
        }
        let mut packets = Vec::new();
        let mut parts: Vec<(OutBunch, Option<(bool, bool)>, u32)> = bunches.into_iter().map(|b| (b, None, 0)).collect();
        for b in big {
            parts.extend(split_bunch(&b).into_iter().map(|(b, p)| (b, p, 0)));
        }
        if parts.is_empty() {
            if !acks.is_empty() {
                packets.push(build_packet_parts(self.out_id, &acks, &[]));
                self.out_id = (self.out_id + 1) % MAX_PACKET_ID;
            }
            return packets;
        }
        packets.extend(self.packets_of(parts, acks));
        packets
    }

    /// Packs bunches (whole, or one part each of a split one) into packets of at most [`PACKET_BITS`], each kept until the client
    /// acknowledges its packet. A split bunch's parts go one to a packet, as the engine sends them.
    fn packets_of(&mut self, parts: Vec<(OutBunch, Option<(bool, bool)>, u32)>, mut acks: Vec<u32>) -> Vec<Vec<u8>> {
        let mut packets = Vec::new();
        let mut group: Vec<(OutBunch, Option<(bool, bool)>, u32)> = Vec::new();
        let mut bits = 0;
        let now = std::time::Instant::now();
        let mut flush = |this: &mut Self, group: &mut Vec<(OutBunch, Option<(bool, bool)>, u32)>, acks: &mut Vec<u32>| {
            let refs: Vec<(&OutBunch, Option<(bool, bool)>)> = group.iter().map(|(b, p, _)| (b, *p)).collect();
            packets.push(build_packet_parts(this.out_id, acks, &refs));
            for (bunch, part, tries) in group.drain(..) {
                this.unacked.push(Unacked { packet: this.out_id, sent: now, bunch, part, tries });
            }
            this.out_id = (this.out_id + 1) % MAX_PACKET_ID;
            acks.clear();
        };
        for (b, part, tries) in parts {
            let size = BUNCH_HEADER_BITS + b.data.len_bits();
            let header = 18 + 24 * acks.len();
            if !group.is_empty() && (part.is_some() || group.iter().any(|(_, p, _)| p.is_some()) || header + bits + size > PACKET_BITS) {
                flush(self, &mut group, &mut acks);
                bits = 0;
            }
            bits += size;
            group.push((b, part, tries));
        }
        if !group.is_empty() {
            flush(self, &mut group, &mut acks);
        }
        if self.unacked.len() > MAX_UNACKED {
            let excess = self.unacked.len() - MAX_UNACKED;
            self.unacked.drain(..excess);
        }
        packets
    }

    /// The client acknowledged these packets: their bunches are delivered.
    ///
    /// Only the ids named in this datagram are cleared. Treating every older outstanding packet as
    /// an implied NAK was wrong for 1.8.1: each client packet only lists a few recent acks (often
    /// one to three), so "everything before the newest" resent the whole history as new packet ids,
    /// unacked climbed past a thousand by bus loot (`ack starvation: 1536`), and ServerMove stopped.
    /// True loss is recovered by [`Self::resend_overdue`].
    fn on_acks(&mut self, acks: &[u32]) -> Vec<Vec<u8>> {
        if acks.is_empty() || self.unacked.is_empty() {
            return vec![];
        }
        self.unacked.retain(|u| !acks.contains(&u.packet));
        vec![]
    }

    /// Sends bunches again (same channels and sequences, so the client keeps the first copy it gets and drops the rest).
    fn resend(&mut self, lost: Vec<Unacked>) -> Vec<Vec<u8>> {
        if lost.is_empty() {
            return vec![];
        }
        if std::env::var("RETRORA_GS_LOG_RESEND").is_ok() {
            println!("[net] resending {} reliable bunches", lost.len());
        }
        self.packets_of(lost.into_iter().map(|u| (u.bunch, u.part, u.tries + 1)).collect(), Vec::new())
    }

    /// Bunches whose packets have gone unacknowledged for [`RESEND_AFTER`] (the packet, or the client's acknowledgement, was lost).
    fn resend_overdue(&mut self) -> Vec<Vec<u8>> {
        let (overdue, kept): (Vec<Unacked>, Vec<Unacked>) =
            std::mem::take(&mut self.unacked).into_iter().partition(Unacked::overdue);
        self.unacked = kept;
        self.resend(overdue)
    }

    /// What the server does on its own once a second or so: keeps the client's clock in step, runs the match
    /// (warmup on the island, then the battle bus), and otherwise sends an empty packet so the client does not
    /// time the connection out.
    pub fn tick(&mut self) -> Vec<Vec<u8>> {
        let Some(joined_at) = self.joined_at else { return vec![] };
        let elapsed = joined_at.elapsed().as_secs_f32();
        let server_time = WORLD_TIME_AT_JOIN + elapsed;
        let mut bunches: Vec<OutBunch> = Vec::new();
        if elapsed - self.last_sync >= 1.0 {
            self.last_sync = elapsed;
            let seq = self.next_seq(3);
            bunches.push(update_bunch(seq, 3, &[(19, float(server_time))]));
        }
        let warmup: f32 = std::env::var("RETRORA_GS_WARMUP").ok().and_then(|v| v.parse().ok()).unwrap_or(25.0);
        // A client that has not dropped its loading screen by now is taken as in the match anyway.
        if self.ready_at.is_none() && elapsed >= READY_LATEST {
            self.mark_ready();
        }
        let ready = self.ready_at.unwrap_or(f32::INFINITY);
        // Cross-play: the shared match decides when the bus leaves. Its welcome is waited for (10 s at most past the warmup); a
        // client it turns away has the private match as before.
        self.pump_shared(elapsed);
        // Taken out of the shared match for teaming with an enemy after a warning (`webmatch::check_integrity`): back to the
        // lobby (ClientReturnToMainMenu, field 41), as an anti-cheat ban does.
        if self.shared.as_ref().is_some_and(|s| s.removed) {
            println!("[crossplay] removed from the shared match for teaming with an enemy; back to the lobby");
            self.shared = None;
            let mut p = BitWriter::default();
            p.bit(false);
            let seq = self.next_seq(2);
            bunches.push(rpc_bunch(seq, 2, 41, 252, &p));
        }
        let shared_bus_at = self.shared.as_ref().and_then(|s| s.bus_at());
        let awaiting_shared = self.shared.as_ref().is_some_and(|s| s.you.is_none()) && elapsed < ready + warmup + 10.0;
        let bus_due = match shared_bus_at {
            Some(at) => elapsed >= at - 2.0,
            None => (elapsed >= ready + warmup || (self.admin_bus && self.ready_at.is_some())) && !awaiting_shared,
        };
        if self.stage == 0 && self.ready_at.is_some() {
            let warmup_end = shared_bus_at.map(|at| at - 2.0).unwrap_or(ready + warmup);
            if self.warmup_end_sent.is_none_or(|sent| (sent - warmup_end).abs() > 1.0) {
                bunches.extend(self.announce_warmup(warmup_end));
            }
        }
        if self.stage == 0 && bus_due && self.bus_spawned {
            self.stage = 1;
            println!("[match] bus phase at {elapsed:.1}s");
            // Hold floor loot behind the soft window so ~1300 pickup bunches do not fill OutRec in one tick.
            let loot = self.spawn_floor_loot(false);
            self.pending_out.extend(loot);
            self.bus_started_at = shared_bus_at.unwrap_or(elapsed + 2.0);
            self.route.started_at = self.bus_started_at;
            println!("[bus] route: from ({:.0}, {:.0}) heading {:.0} degrees, {:.0} s, drop {:.0}-{:.0} s", self.route.start.0, self.route.start.1, self.route.yaw, self.route.duration, self.route.drop_from, self.route.drop_until);
            let start = WORLD_TIME_AT_JOIN + self.bus_started_at;
            let speed = self.route.speed;
            let end = start + self.route.duration;
            // Aircraft layout: ReplicatedMovement 6 (its rotation turns the bus to face the route, which a shared match may have
            // changed since the join), FlightStartLocation 17, FlightStartRotation 18, FlightSpeed 19, FlightStartTime 20,
            // FlightEndTime 21, DropStartTime 22, DropEndTime 23.
            let seq = self.next_seq(9);
            bunches.push(update_bunch(
                seq,
                9,
                &[
                    (6, rep_movement(self.route.start, self.route.yaw, (0.0, 0.0, 0.0))),
                    (17, vector3(self.route.start)),
                    (18, rotator_yaw(self.route.yaw)),
                    (19, float(speed)),
                    (20, float(start)),
                    (21, float(end)),
                    (22, float(start + self.route.drop_from)),
                    (23, float(start + self.route.drop_until)),
                ],
            ));
            // GameState: AircraftStartTime 88, GamePhase 99 (Aircraft = 3), Aircraft 101, bAircraftIsLocked 102.
            let seq = self.next_seq(3);
            let mut phase = BitWriter::default();
            phase.bits(3, 3);
            let mut aircraft = BitWriter::default();
            packed(&mut aircraft, 16);
            bunches.push(update_bunch(seq, 3, &[(88, float(start)), (99, phase), (101, aircraft), (102, flag(false))]));
            // The player boards without a pawn (PlayerController.Pawn 16 = none), as in the real game. While the warmup pawn stayed
            // possessed the client kept its camera on that pawn whatever the view target: with the pawn carried under the bus the
            // camera looked at the horizon with the bus above the frame, and without the carry it stayed on the ground. The jump
            // gives the player a fresh pawn anyway. `RETRORA_GS_BUS_UNPOSSESS=0` keeps the old ride.
            if std::env::var("RETRORA_GS_BUS_UNPOSSESS").as_deref() != Ok("0") {
                let mut none = BitWriter::default();
                packed(&mut none, 0);
                let seq = self.next_seq(2);
                bunches.push(update_bunch(seq, 2, &[(16, none)]));
                self.riding_without_pawn = true;
            }
            // The camera follows the aircraft while the player rides it (ClientSetViewTarget, PlayerController field 50; the
            // transition parameters are left at their defaults).
            if bus_camera() {
                let seq = self.next_seq(2);
                let mut target = BitWriter::default();
                target.bit(true);
                packed(&mut target, 16);
                target.bit(false); // TransitionParams: the default
                bunches.push(rpc_bunch(seq, 2, 50, 252, &target));
            }
            let seq = self.next_seq(self.pawn_ch);
            bunches.push(update_bunch(seq, self.pawn_ch, &[(1, flag(true))]));
            // The riding pawn is frozen (ReplicatedMovementMode 28 = MOVE_None): carried along under the bus by ClientSetLocation, it
            // fell between the updates (gravity kept acting on it), so it was seen hanging and dropping below the bus and the camera
            // ended up low over the hills (a real 1.8.1 run reported it at z 6185 under a bus at 20000). `RETRORA_GS_RIDE_FALLS=1` off.
            // MOVE_None (0) froze it but also stopped the client sending ServerAttemptAircraftJump (Space did nothing, the bus dropped
            // the player at the end of its route); MOVE_Flying (5) keeps it up without gravity. `RETRORA_GS_RIDE_MODE=n` tries another.
            if std::env::var("RETRORA_GS_RIDE_FALLS").as_deref() != Ok("1") {
                let ride_mode: u8 = std::env::var("RETRORA_GS_RIDE_MODE").ok().and_then(|v| v.parse().ok()).unwrap_or(5);
                let mut mode = BitWriter::default();
                mode.byte(ride_mode);
                let seq = self.next_seq(self.pawn_ch);
                bunches.push(update_bunch(seq, self.pawn_ch, &[(28, mode)]));
            }
            // The pawn rides the bus: attached to the aircraft (Pawn AttachParent 7, LocationOffset 8).
            if std::env::var("RETRORA_GS_ATTACH").is_ok() {
                let seq = self.next_seq(self.pawn_ch);
                let mut parent = BitWriter::default();
                packed(&mut parent, 16);
                bunches.push(update_bunch(seq, self.pawn_ch, &[(7, parent), (8, vector3((0.0, 0.0, BUS_RIDER_HEIGHT)))]));
            }
        }
        if let Some(at) = self.pawn_at {
            if elapsed - self.last_pos_log >= 2.0 {
                self.last_pos_log = elapsed;
                let moves = std::mem::take(&mut self.heard.moves_since_log);
                println!("[match] pawn at ({:.0}, {:.0}, {:.0}) t={elapsed:.1} ({moves} moves)", at.0, at.1, at.2);
            }
        }
        // Out of the world after landing: dead, as the real game's kill height does it (`falls_to_death`). Before landing (the
        // warmup, the bus, a jump before the island) the player is put back over the island instead, which is the warmup's respawn.
        if let Some(at) = self.pawn_at {
            if at.2 < KILL_HEIGHT && falls_to_death(self.skydive_ended, self.god) {
                if !self.fell_out {
                    println!("[match] pawn fell out of the world at ({:.0}, {:.0}, {:.0}): eliminated", at.0, at.1, at.2);
                }
                self.fell_out = true;
            }
        }
        if let Some(at) = self.pawn_at.filter(|_| !self.fell_out) {
            if at.2 < KILL_HEIGHT && elapsed - self.last_rescue > 3.0 {
                self.last_rescue = elapsed;
                println!("[match] pawn fell out of the world at ({:.0}, {:.0}, {:.0}); moved back over the island", at.0, at.1, at.2);
                let back = self.rescue_point(at).unwrap_or((20_000.0f32, 20_000.0f32, 15_000.0f32));
                let mut params = BitWriter::default();
                params.bit(true);
                for c in [back.0, back.1, back.2] {
                    params.bits(c.to_bits() as u64, 32);
                }
                params.bit(true);
                params.append(&rotator_yaw(0.0));
                let seq = self.next_seq(2);
                bunches.push(rpc_bunch(seq, 2, 10, 252, &params));
                self.pawn_at = Some(back);
                self.move_guard.excuse(elapsed, 3.0);
                self.landing_ref = None;
            }
        }
        // While the bus flies and the player has not jumped, carry the pawn along with it (ClientSetLocation, PlayerController field
        // 10 of 252): attaching the pawn put the camera inside the balloon, and a pawn left on the ground sees nothing of the bus.
        // Not while riding without a pawn: ClientSetLocation also sets the control rotation, which would pin the bus camera.
        if self.stage == 1 && self.jumped_at.is_none() && !self.riding_without_pawn && std::env::var("RETRORA_GS_NO_CARRY").is_err() {
            let bus = self.route.at(elapsed);
            let at = (bus.0, bus.1, bus.2 + BUS_CARRY_HEIGHT);
            let mut params = BitWriter::default();
            params.bit(true);
            for c in [at.0, at.1, at.2] {
                params.bits(c.to_bits() as u64, 32);
            }
            params.bit(true);
            params.append(&rotator_yaw(self.route.yaw)); // facing the way the bus flies
            let seq = self.next_seq(2);
            bunches.push(rpc_bunch(seq, 2, 10, 252, &params));
        }
        // The skydive flags are sent a moment after the jump: sent with the detach they crash a client that is still
        // leaving the aircraft state.
        if let Some(at) = self.jumped_at {
            if !self.skydive_flags_sent && elapsed >= at + SKYDIVE_FLAG_DELAY {
                self.skydive_flags_sent = true;
                if std::env::var("RETRORA_GS_NO_SKYDIVE_FLAGS").is_err() {
                    let seq = self.next_seq(self.pawn_ch);
                    bunches.push(update_bunch(seq, self.pawn_ch, &[(118, flag(true)), (119, flag(true))]));
                }
            }
        }
        // The glider opens (Pawn bIsParachuteOpen 120) when the falling pawn gets within GLIDER_HEIGHT of the ground under it (the baked
        // height map), or after GLIDER_DELAY when there is no map or no position yet.
        if let Some(at) = self.jumped_at {
            let above = self.pawn_at.and_then(height_above_ground);
            let low = above.map(|h| h < GLIDER_HEIGHT).unwrap_or(elapsed >= at + GLIDER_DELAY);
            if self.skydive_flags_sent && !self.parachute_open && (low || elapsed >= at + GLIDER_LATEST) {
                println!("[match] glider open at {:.0} above the ground", above.unwrap_or(-1.0));
                self.parachute_open = true;
                let seq = self.next_seq(self.pawn_ch);
                bunches.push(update_bunch(seq, self.pawn_ch, &[(120, flag(true))]));
            }
            // Landed: the client's reported height has stopped changing (or the safety timer ran out).
            if let Some(now) = self.pawn_at {
                let moved = self.landing_ref.map(|(z, _)| (z - now.2).abs() > 30.0).unwrap_or(true);
                if moved {
                    self.landing_ref = Some((now.2, elapsed));
                }
            }
            // The height map has the terrain only: a pawn that lands on a roof (the streamed buildings) stands well above it, so the
            // terrain check is only an upper bound; the steady height is what says it landed.
            let near_ground = match self.pawn_at {
                Some(p) => height_above_ground(p).map(|h| h < LANDED_MAX_ABOVE_TERRAIN).unwrap_or(p.2 < 3_000.0),
                None => false,
            };
            let landed = self.parachute_open && self.landing_ref.map(|(_, since)| elapsed - since >= 1.5).unwrap_or(false) && near_ground;
            if self.parachute_open && !self.skydive_ended && (landed || elapsed >= at + SKYDIVE_END) {
                if landed {
                    println!("[match] landed at {:?}", self.pawn_at);
                }
                self.skydive_ended = true;
                // `RETRORA_GS_TEST_GIVE=<part of a WID name>`: that weapon dropped at the landing spot and picked up at once (the pickup
                // flow without aiming at it), plus two magazines of its ammo.
                if let Ok(want) = std::env::var("RETRORA_GS_TEST_GIVE") {
                    let given = self.give_weapon(&want);
                    bunches.extend(given);
                }
                // `RETRORA_GS_TEST_FACE=x,y`: the player is turned to face that point (ClientSetRotation, PC field 11: the rotator
                // behind its "not default" bit, then bResetCamera - a bool, so one bit with no default bit).
                if let (Some(target), Some(p)) = (
                    std::env::var("RETRORA_GS_TEST_FACE").ok().and_then(|v| {
                        let f: Vec<f32> = v.split(',').filter_map(|s| s.trim().parse().ok()).collect();
                        (f.len() == 2).then(|| (f[0], f[1]))
                    }),
                    self.pawn_at,
                ) {
                    let yaw = (target.1 - p.1).atan2(target.0 - p.0).to_degrees();
                    let mut params = BitWriter::default();
                    params.bit(true);
                    params.append(&rotator_yaw(yaw));
                    params.bit(true);
                    let seq = self.next_seq(2);
                    bunches.push(rpc_bunch(seq, 2, 11, 252, &params));
                    println!("[match] turned to face ({:.0}, {:.0}): yaw {yaw:.0}", target.0, target.1);
                }
                // `RETRORA_GS_TEST_SEARCH=1`: the nearest chest is searched as if the player had (the search flow without aiming at it).
                if let (true, Some(p)) = (std::env::var("RETRORA_GS_TEST_SEARCH").as_deref() == Ok("1"), self.pawn_at) {
                    let nearest = self
                        .containers
                        .iter()
                        .filter(|c| c.actor.kind == "chest")
                        .filter_map(|c| c.actor.world_at.map(|w| (c.guid, ((w.0 - p.0).powi(2) + (w.1 - p.1).powi(2)).sqrt())))
                        .min_by(|a, b| a.1.total_cmp(&b.1));
                    if let Some((guid, dist)) = nearest {
                        println!("[loot] test search of the chest {dist:.0} away");
                        bunches.extend(self.search_container(guid));
                    }
                }
                // `RETRORA_GS_TEST_PICKUP=1`: a pickup next to the landing spot (for the pickup class's layout and the pickup flow).
                if std::env::var("RETRORA_GS_TEST_PICKUP").as_deref() == Ok("1") {
                    if let Some(p) = self.pawn_at {
                        // One at the feet (ammo is picked up by walking over it) and one a little away (to be seen).
                        let bunch = self.spawn_pickup(&RIFLE_AMMO, 30, 0, (p.0, p.1, p.2 - 60.0));
                        bunches.push(bunch);
                        // A rifle 150 in front of where the player looks (to be picked up with E).
                        let (sy, cy) = self.view_yaw.to_radians().sin_cos();
                        let bunch = self.spawn_pickup(&RIFLE_ITEM, 1, RIFLE_MAGAZINE, (p.0 + 150.0 * cy, p.1 + 150.0 * sy, p.2 - 60.0));
                        bunches.push(bunch);
                        // And a catalog weapon the client has not seen (exported with its pickup): a pump shotgun, a bit further.
                        if let Some(pump) = weapon_catalog().0.iter().find(|w| w.wid.name.starts_with("WID_Shotgun_Standard_Athena_UC")) {
                            let bunch = self.spawn_pickup_with(pump.wid, 1, pump.clip, (p.0 + 300.0 * cy, p.1 + 300.0 * sy, p.2 - 60.0), true);
                            bunches.push(bunch);
                        }
                        println!("[loot] (in front of the view, yaw {:.0})", self.view_yaw);
                    }
                }
                let seq = self.next_seq(self.pawn_ch);
                bunches.push(update_bunch(seq, self.pawn_ch, &[(118, flag(false)), (119, flag(false)), (120, flag(false))]));
                // The match leaves the bus phase (GamePhase 99: Aircraft 3 -> SafeZones 4). While it stayed Aircraft the client treated the
                // jump key as "leave the bus" (ServerAttemptAircraftJump again) and never jumped on the ground.
                if std::env::var("RETRORA_GS_KEEP_AIRCRAFT").is_err() {
                    let seq = self.next_seq(3);
                    let mut phase = BitWriter::default();
                    phase.bits(4, 3);
                    bunches.push(update_bunch(seq, 3, &[(99, phase)]));
                    println!("[match] game phase: SafeZones");
                    // ClientRestart(pawn) (PlayerController field 39): the client re-possesses its pawn, which is where it leaves the aircraft
                    // (AFortPlayerControllerAthena's aircraft flag at +0x3255 and the aircraft input). Without it the jump key kept meaning "jump off the bus".
                    if std::env::var("RETRORA_GS_NO_RESTART").is_err() {
                        let seq = self.next_seq(2);
                        let mut pawn = BitWriter::default();
                        pawn.bit(true); // the parameter is not its default
                        packed(&mut pawn, self.pawn_guid);
                        bunches.push(rpc_bunch(seq, 2, 39, 252, &pawn));
                        let seq = self.next_seq(2);
                        bunches.push(rpc_bunch(seq, 2, 219, 252, &BitWriter::default())); // ClientOnPawnSpawned
                        println!("[match] ClientRestart sent");
                    }
                }
            }
        }
        // The bus drops whoever is still on it shortly before the end of its flight, as the real game does
        // (`RETRORA_GS_AUTOJUMP=<seconds after the bus sets off>` drops them earlier, for test runs without input).
        if self.stage == 1 && !self.jumped {
            // `mid`: the middle of the drop window (over the middle of the island).
            let drop_at = match std::env::var("RETRORA_GS_AUTOJUMP").ok() {
                Some(v) if v == "mid" => (self.route.drop_from + self.route.drop_until) / 2.0,
                Some(v) => v.parse::<f32>().unwrap_or(self.route.drop_until),
                None => self.route.auto_drop_at(),
            };
            if elapsed - self.bus_started_at >= drop_at {
                let drop = self.jump_from_bus("end of the bus route");
                bunches.extend(drop);
            }
        }
        // `RETRORA_GS_TEST_INV_AT=<s>`: one inventory update at that time (the ammo entry's count), to see what the client does with it;
        // `RETRORA_GS_TEST_INV_ALL=1` re-sends every entry instead of only the changed one.
        if let Some(t) = std::env::var("RETRORA_GS_TEST_INV_AT").ok().and_then(|v| v.parse::<f32>().ok()) {
            if elapsed >= t && !self.test_inv_sent {
                self.test_inv_sent = true;
                self.rifle_reserve -= 40;
                let bunch = self.inventory_bunch();
                bunches.push(bunch);
                println!("[loot] test inventory update: ammo {} (key {})", self.rifle_reserve, self.inventory_key);
            }
        }
        bunches.extend(self.apply_admin_commands());
        if self.reload_done_at.is_some_and(|t| elapsed >= t) {
            self.reload_done_at = None;
            bunches.extend(self.finish_reload());
        }
        bunches.extend(self.tick_voice(elapsed));
        // Every client move is acknowledged (ClientAckGoodMove, Character field 15: the Actor's 0-9, Pawn's 10-12, then Character's fields
        // in name order, which also gives the ServerMove 29 ... ServerMoveNoBase 33 seen from the client). Unacknowledged, the client's saved
        // moves pile up ("CreateSavedMove: Hit limit of 96 saved moves") and its movement stutters and snaps back.
        bunches.extend(self.expire_weak_spot());
        if let Some(ts) = self.move_to_ack.take() {
            if std::env::var("RETRORA_GS_NO_MOVE_ACK").is_err() {
                let mut p = BitWriter::default();
                p.bit(true);
                p.bits(ts.to_bits() as u64, 32);
                let seq = self.next_seq(self.pawn_ch);
                bunches.push(rpc_bunch(seq, self.pawn_ch, 15, PAWN_MAX_INDEX, &p));
            }
        }
        // The minimap and the full map read the map's own MapInfo actor (GameState MapInfo, handle 98), a placed actor of the level, so it is
        // named by its path: /Game/Athena/Maps/Athena_Terrain . PersistentLevel . DefaultMapInfo_4 (read from the 1.8.1 pak).
        // The spawn island's weapons, for the warmup (the rest of the island's loot appears when the bus sets off).
        if !self.warmup_loot_sent && self.stage == 0 && elapsed >= 3.0 {
            self.warmup_loot_sent = true;
            let loot = self.spawn_floor_loot(true);
            println!("[loot] spawn island: {} pickups for the warmup", loot.len());
            bunches.extend(loot);
        }
        if !self.map_info_sent && elapsed >= 1.0 && std::env::var("RETRORA_GS_NO_MAPINFO").is_err() {
            self.map_info_sent = true;
            let seq = self.next_seq(3);
            bunches.push(map_info_bunch(seq, 3));
        }
        if loadout() && self.skydive_ended && !self.rifle_given {
            self.rifle_given = true;
            bunches.extend(self.hand_weapons());
        }
        let mut bot_bunches = self.tick_bots(elapsed);
        if !self.foundations_sent && elapsed >= 2.0 && std::env::var("RETRORA_GS_NO_POI").is_err() {
            self.foundations_sent = true;
            bot_bunches.extend(self.show_foundations());
        }
        let mut packets = self.resend_overdue();
        if bunches.is_empty() && bot_bunches.is_empty() {
            packets.extend(self.send(&[], vec![]));
            return packets;
        }
        packets.extend(bunches.into_iter().flat_map(|b| self.send(&[], vec![b])).collect::<Vec<_>>());
        packets.extend(self.send_batched(bot_bunches));
        packets
    }

    /// Leaves the bus: the player asked (ServerAttemptAircraftJump) or the bus reached the end of its flight.
    /// A finished reload: the magazine is topped up from the reserve, and the weapon's AmmoCount (handle 25) and the inventory's ammo
    /// entry (FortInventory field 11, item 3) are sent with the new numbers.
    /// The whole inventory as one fast-array update (FortInventory field 11), with a new replication key. The rifle's loaded rounds
    /// and the reserve come from `rifle_mag` / `rifle_reserve`.
    fn inventory_bunch(&mut self) -> OutBunch {
        let (mag, reserve) = (self.rifle_mag, self.rifle_reserve);
        let held: Vec<([u32; 4], i32)> = self.held.iter().map(|h| (h.item_guid, h.mag)).collect();
        for item in self.inventory.iter_mut() {
            if let Some((_, rounds)) = held.iter().find(|(g, _)| *g == item.guid) {
                item.loaded = *rounds;
            }
            if item.asset.name == RIFLE_ITEM.name {
                item.loaded = mag;
            }
            if item.asset.name == RIFLE_AMMO.name {
                item.count = reserve;
            }
        }
        self.inventory_key += 1;
        let assets: Vec<&Asset> = self.inventory.iter().map(|i| i.asset).collect();
        let entries: Vec<(i32, BitWriter)> = self.inventory.iter().map(|i| (i.id, item_entry_loaded(i.asset, i.count, i.guid, 10, i.loaded))).collect();
        let seq = self.next_seq(6);
        custom_delta_bunch(seq, 6, &assets, 11, 14, &fast_array_adds(self.inventory_key, &entries))
    }

    /// A pickup of `count` of `asset` at `at`.
    fn spawn_pickup(&mut self, asset: &'static Asset, count: i32, loaded: i32, at: (f32, f32, f32)) -> OutBunch {
        self.spawn_pickup_with(asset, count, loaded, at, false)
    }

    /// [`Self::spawn_pickup`]; `export` sends the item's definition with it (for catalog items the client has not seen).
    fn spawn_pickup_with(&mut self, asset: &'static Asset, count: i32, loaded: i32, at: (f32, f32, f32), export: bool) -> OutBunch {
        let n = self.pickups.len() as u32;
        let p = Pickup { channel: PICKUP_CHANNEL + n, guid: PICKUP_GUID + 2 * n, asset, count, loaded, open: true };
        self.pickups.push(p);
        let item_guid = [100_000 + 4 * n, 100_001 + 4 * n, 100_002 + 4 * n, 100_003 + 4 * n];
        let seq = self.next_seq(p.channel);
        if !export {
            println!("[loot] pickup {} x{count} at ({:.0}, {:.0}, {:.0})", asset.name, at.0, at.1, at.2);
        }
        let exports: Vec<&Asset> = if export { vec![asset] } else { vec![] };
        pickup_bunch_with(seq, &p, item_guid, at, &exports)
    }

    /// The map's floor loot (FloorLoot spawns of the always-loaded levels, `map-actors` world positions): about 70% of the spots get
    /// a weapon (rarer ones less often) and a stack of its ammo beside it. `RETRORA_GS_NO_FLOOR_LOOT=1` off.
    /// The floor loot: `spawn_island` for the spawn island's spots (the warmup), otherwise every other spot (when the bus sets off).
    fn spawn_floor_loot(&mut self, spawn_island: bool) -> Vec<OutBunch> {
        if std::env::var("RETRORA_GS_NO_FLOOR_LOOT").is_ok() {
            return vec![];
        }
        let table = floor_loot_weapons();
        let total: u32 = table.iter().map(|t| t.1).sum();
        if total == 0 {
            return vec![];
        }
        let mut rng = super::bots::Rng::new(std::env::var("RETRORA_GS_LOOT_SEED").ok().and_then(|v| v.parse().ok()).unwrap_or(41));
        // The spots of the always-loaded levels, and those inside the buildings the foundations stream in (one per foundation).
        let spots: Vec<(f32, f32, f32)> = map_actors("floorloot")
            .into_iter()
            .filter(|a| (a.world == SPAWN_ISLAND) == spawn_island)
            .flat_map(|a| a.world_at.into_iter().chain(a.instances))
            .collect();
        let mut out = Vec::new();
        let mut placed = 0;
        for at in spots {
            if rng.unit() > 0.7 {
                continue;
            }
            let mut pick = (rng.unit() * total as f32) as u32;
            let Some(w) = table.iter().find(|t| {
                if pick < t.1 {
                    true
                } else {
                    pick -= t.1;
                    false
                }
            }) else { continue };
            let w = w.0;
            out.push(self.spawn_pickup_with(w.wid, 1, w.clip, (at.0, at.1, at.2 + 20.0), true));
            if let Some(ammo) = w.ammo {
                out.push(self.spawn_pickup_with(ammo, w.clip.max(6) * 2, 0, (at.0 + 60.0, at.1, at.2 + 20.0), true));
            }
            placed += 1;
        }
        println!("[loot] floor loot: {placed} spots, {} pickups", out.len());
        out
    }

    /// The client picked up pickup `guid` (ServerHandlePickup): the pickup goes away and its item joins the inventory (ammo of the
    /// rifle's kind tops up the reserve).
    fn take_pickup(&mut self, guid: u32) -> Vec<OutBunch> {
        let Some(i) = self.pickups.iter().position(|p| p.guid == guid && p.open) else {
            println!("[loot] pickup {guid} is not one of ours (or already taken)");
            return vec![];
        };
        let p = self.pickups[i];
        let weapon = weapon_catalog().0.iter().find(|w| w.wid.guid == p.asset.guid && w.clip > 0).copied();
        if weapon.is_some() && !self.quickbar.iter().skip(1).any(Option::is_none) {
            println!("[loot] no free quickbar slot for {}", p.asset.name);
            return vec![];
        }
        self.pickups[i].open = false;
        if let (Some(shared), Some(at)) = (self.shared.as_mut(), self.pawn_at) {
            shared.interact_near.push(at);
        }
        let mut out = Vec::new();
        let seq = self.next_seq(p.channel);
        out.push(close_bunch(seq, p.channel));
        if p.asset.guid == RIFLE_AMMO.guid {
            self.rifle_reserve += p.count;
        } else if let (None, Some(item)) = (weapon, self.inventory.iter_mut().find(|it| it.asset.guid == p.asset.guid)) {
            item.count += p.count;
        } else {
            let id = self.inventory.iter().map(|it| it.id).max().unwrap_or(0) + 1;
            let n = id as u32;
            let guid = [600 + 4 * n, 601 + 4 * n, 602 + 4 * n, 603 + 4 * n];
            self.inventory.push(InvItem { id, asset: p.asset, count: p.count, guid, loaded: p.loaded });
            if let Some(def) = weapon {
                out.push(self.inventory_bunch());
                out.extend(self.add_weapon(def, guid, p.loaded));
                println!("[loot] picked up {} (slot {:?})", p.asset.name, self.held.last().map(|h| h.slot + 1));
                return out;
            }
        }
        println!("[loot] picked up {} x{}", p.asset.name, p.count);
        out.push(self.inventory_bunch());
        out
    }

    /// Applies what the admin panel queued (only for an admin player, and only once the player is in the match).
    fn apply_admin_commands(&mut self) -> Vec<OutBunch> {
        let mut cmds: Vec<AdminCmd> = if self.admin && self.joined {
            ADMIN_QUEUE.lock().map(|mut q| std::mem::take(&mut *q)).unwrap_or_default()
        } else {
            Vec::new()
        };
        if self.admin && self.joined && self.admin_polled_at.is_none_or(|instant| instant.elapsed() >= std::time::Duration::from_millis(500)) {
            self.admin_polled_at = Some(std::time::Instant::now());
            if let (Some(account), Ok(database)) = (self.account.as_deref(), crate::open_db()) {
                if let Ok(commands) = crate::native_admin::take(&database, account) {
                    cmds.extend(commands);
                }
            }
        }
        let mut out = Vec::new();
        let mut next = 0;
        while next < cmds.len() {
            let cmd = cmds[next].clone();
            next += 1;
            let message = if !self.admin {
                "Not an admin account.".to_string()
            } else if !self.joined {
                "Join a match first.".to_string()
            } else {
                match cmd {
                    AdminCmd::Toggle(key) => {
                        let on = !self.cheats.contains(&key);
                        if on {
                            self.cheats.push(key);
                        } else {
                            self.cheats.retain(|k| *k != key);
                        }
                        let handle = ADMIN_FLAGS.iter().find(|f| f.0 == key).map(|f| f.2).unwrap_or(0);
                        let seq = self.next_seq(2);
                        out.push(update_bunch(seq, 2, &[(handle, flag(on))]));
                        // The flag's OnRep_CheatMovement only acts through a CheatManager, which a shipping client has none of: the
                        // pawn's own ClientCheatFly / ClientCheatGhost / ClientCheatWalk (Character fields 19, 20, 21) switch its movement.
                        if matches!(key, "fly" | "ghost") {
                            let field = match (key, on) {
                                ("fly", true) => 19,
                                ("ghost", true) => 20,
                                _ if self.cheats.contains(&"ghost") => 20,
                                _ if self.cheats.contains(&"fly") => 19,
                                _ => 21,
                            };
                            let seq = self.next_seq(self.pawn_ch);
                            out.push(rpc_bunch(seq, self.pawn_ch, field, PAWN_MAX_INDEX, &BitWriter::default()));
                        }
                        format!("{key} {}", if on { "on" } else { "off" })
                    }
                    AdminCmd::God => {
                        self.god = !self.god;
                        format!("god mode {}", if self.god { "on" } else { "off" })
                    }
                    AdminCmd::Heal => {
                        self.admin_heal = true;
                        "healed".to_string()
                    }
                    AdminCmd::Win => {
                        self.admin_win = true;
                        "every bot eliminated".to_string()
                    }
                    AdminCmd::Give(part) => {
                        let got = self.give_weapon(&part);
                        let ok = !got.is_empty();
                        out.extend(got);
                        if ok { format!("gave {part}") } else { format!("no weapon matches {part} (or no free slot)") }
                    }
                    AdminCmd::Teleport(..) | AdminCmd::TeleportAt(..) => {
                        use super::bots::Ground;
                        // Well above the map's ground, so the player comes down on the game's own collision (the height map is the
                        // lake bed at Loot Lake, under the water's floor, and a player put there fell out of the world). The match
                        // server applies no fall damage.
                        let (x, y, z) = match cmd {
                            AdminCmd::TeleportAt(x, y, z) => (x, y, z + CAPSULE_HALF_HEIGHT + 60.0),
                            AdminCmd::Teleport(x, y) => (x, y, island_map().and_then(|m| m.ground_z(x, y)).map(|g| g.max(0.0)).unwrap_or(2_000.0) + ADMIN_TELEPORT_DROP),
                            _ => unreachable!(),
                        };
                        let mut params = BitWriter::default();
                        params.bit(true);
                        for c in [x, y, z] {
                            params.bits(c.to_bits() as u64, 32);
                        }
                        params.bit(true);
                        params.append(&rotator_yaw(self.view_yaw));
                        let seq = self.next_seq(2);
                        out.push(rpc_bunch(seq, 2, 10, 252, &params));
                        self.pawn_at = Some((x, y, z));
                        let now = self.joined_at.map(|t| t.elapsed().as_secs_f32()).unwrap_or(0.0);
                        self.move_guard.excuse(now, 3.0);
                        // In a shared match the teleport happens there too (the same admin command; the shared match checks the
                        // account again), so the two do not disagree and the bridge does not put the player back.
                        if let Some(shared) = self.shared.as_ref() {
                            shared.link.send(&crate::protocol::ClientMessage::Admin { command: format!("tp:{x:.0},{y:.0}") });
                        }
                        format!("teleported to ({x:.0}, {y:.0})")
                    }
                    AdminCmd::Mats => {
                        for (k, asset) in [&WOOD, &STONE, &METAL].into_iter().enumerate() {
                            match self.inventory.iter_mut().find(|i| i.asset.guid == asset.guid) {
                                Some(item) => item.count = 999,
                                None => {
                                    let id = self.inventory.iter().map(|i| i.id).max().unwrap_or(0) + 1;
                                    let base = 740 + 4 * k as u32;
                                    self.inventory.push(InvItem { id, asset, count: 999, guid: [base, base + 1, base + 2, base + 3], loaded: 0 });
                                }
                            }
                        }
                        out.push(self.inventory_bunch());
                        "999 wood, stone and metal".to_string()
                    }
                    AdminCmd::Bus => {
                        if self.stage == 0 {
                            self.admin_bus = true;
                            "the bus is leaving".to_string()
                        } else {
                            "the bus has already left".to_string()
                        }
                    }
                    AdminCmd::Storm => {
                        let off = !self.cheats.contains(&"nostorm");
                        if off {
                            self.cheats.push("nostorm");
                        } else {
                            self.cheats.retain(|k| *k != "nostorm");
                        }
                        format!("the storm {}", if off { "no longer hurts you" } else { "hurts again" })
                    }
                    AdminCmd::Peaceful => match self.bot_match.as_mut() {
                        Some(m) => {
                            m.bots.peaceful = !m.bots.peaceful;
                            let on = m.bots.peaceful;
                            if on {
                                self.cheats.push("peaceful");
                            } else {
                                self.cheats.retain(|k| *k != "peaceful");
                            }
                            format!("bots {}", if on { "are peaceful" } else { "fight again" })
                        }
                        None => "no bots in this match".to_string(),
                    },
                    AdminCmd::Chest => {
                        let unsearched: Vec<(f32, f32, f32)> = self.containers.iter().filter(|c| c.actor.kind == "chest" && !c.searched).filter_map(|c| c.actor.world_at).collect();
                        if unsearched.is_empty() {
                            "no unsearched chest is known".to_string()
                        } else {
                            let pick = unsearched[(crate::db::now() as usize).wrapping_mul(2_654_435_761) % unsearched.len()];
                            // A step off the chest, so the player does not stand inside it.
                            cmds.push(AdminCmd::TeleportAt(pick.0 + 120.0, pick.1, pick.2));
                            format!("to a chest at ({:.0}, {:.0})", pick.0, pick.1)
                        }
                    }
                }
            };
            println!("[admin] {message}");
            if let Ok(mut st) = ADMIN_STATUS.lock() {
                st.2 = self.cheats.clone();
                st.3 = self.god;
                st.4 = message;
            }
        }
        out
    }

    /// Puts the building tool in the pawn's hands for build item `item` (0 wall .. 3 roof), or the edit tool (4): the tool's actor is
    /// opened the first time (owned by the pawn, its WeaponData the item, its ItemEntryGuid the item's) and updated after, and the
    /// pawn's CurrentWeapon (47) points at it.
    fn equip_build_tool(&mut self, item: usize) -> Vec<OutBunch> {
        let mut out = Vec::new();
        let Some(asset) = BUILD_ITEMS.get(item).copied() else { return out };
        if item < 4 {
            self.build_item = item;
        }
        self.equipped = false;
        let mut props = vec![(5, obj_ref(self.pawn_guid)), (15, obj_ref(self.pawn_guid)), (19, obj_ref(asset.guid))];
        for (n, part) in build_item_guid(item).iter().enumerate() {
            props.push((20 + n as u32, int32(*part as i32)));
        }
        props.push((24, int32(0)));
        let (tool, channel, actor) = if item == 4 { (&EDIT_TOOL_WEAPON, EDIT_TOOL_CHANNEL, EDIT_TOOL_ACTOR) } else { (&BUILD_TOOL, BUILD_TOOL_CHANNEL, BUILD_TOOL_ACTOR) };
        let seq = self.next_seq(channel);
        if self.tools_open.contains(&channel) {
            out.push(update_bunch_assets_loaded(seq, channel, &[asset], &props));
        } else {
            self.tools_open.push(channel);
            out.push(weapon_actor_bunch(seq, channel, actor, tool, asset, &props));
        }
        // Handed to the pawn (`ClientGivenTo`, FortWeapon field 17; the building tool's own `DefaultMetadata`, or the edit tool's
        // `EditActor`, makes 28 the highest index): that is where the client's tool caches its controller (+0xaa0), which the piece
        // lookup needs.
        if std::env::var("RETRORA_GS_NO_TOOL_GIVEN").as_deref() != Ok("1") {
            let mut p = BitWriter::default();
            p.bit(true);
            packed(&mut p, self.pawn_guid);
            let seq = self.next_seq(channel);
            out.push(rpc_bunch(seq, channel, 17, 28, &p));
        }
        let seq = self.next_seq(self.pawn_ch);
        out.push(update_bunch(seq, self.pawn_ch, &[(47, obj_ref(actor))]));
        // The piece's pattern only after the pawn holds the tool: the tool's `OnRep_DefaultMetadata` looks the piece up through the
        // controller the tool caches when it is equipped (+0xaa0), and does nothing before that. Cleared first so it always
        // changes, and so its notify runs, on every equip.
        if let Some(meta) = BUILD_METADATA.get(item).filter(|_| std::env::var("RETRORA_GS_NO_BUILD_METADATA").as_deref() != Ok("1")) {
            let seq = self.next_seq(channel);
            out.push(update_bunch(seq, channel, &[(BUILD_TOOL_METADATA_HANDLE, obj_ref(0))]));
            let seq = self.next_seq(channel);
            out.push(update_bunch_assets_loaded(seq, channel, &[meta], &[(BUILD_TOOL_METADATA_HANDLE, obj_ref(meta.guid))]));
        }
        println!("[build] equipping the {} for {}", if item == 4 { "edit tool" } else { "building tool" }, asset.name);
        out
    }

    /// A placed piece's actor channel open: the piece's default object at its place, facing its yaw, with simulated-proxy roles and the
    /// placed-piece properties (bPlayerPlaced, Team, bMirrored, EditingPlayer).
    fn piece_bunch(&mut self, p: &Placed) -> OutBunch {
        let seq = self.next_seq(p.channel);
        actor_bunch_spawned(seq, p.channel, p.guid, p.piece.cdo, None, &piece_props(p), Some(p.at), Some(p.yaw), &[])
    }

    /// The material stack for `material` (0 wood, 1 stone, 2 metal): how many the player has.
    fn material_count(&self, material: usize) -> i32 {
        let asset = [&WOOD, &STONE, &METAL][material.min(2)];
        self.inventory.iter().filter(|i| i.asset.guid == asset.guid).map(|i| i.count).sum()
    }

    /// `ServerCreateBuildingActor`: the piece the client asked for, where it asked, paid for in its material (free with the admin's
    /// build flag), opened as a new actor channel; the inventory goes out again with the material taken.
    fn create_building(&mut self, params: &[bool]) -> Vec<OutBunch> {
        let Some((class, at, yaw, mirrored)) = decode_create_building(params) else {
            println!("[build] ServerCreateBuildingActor that does not decode ({} bits)", params.len());
            return vec![];
        };
        let Some(piece) = piece_named(class.0, &class.1).or_else(|| default_piece(self.build_item, self.build_material)) else {
            println!("[build] no piece class for guid {} {:?}", class.0, class.1);
            return vec![];
        };
        self.build_material = piece.material;
        if let Some(standing) = self.placed.iter().find(|p| p.health > 0.0 && same_build_slot(p, piece, at, yaw)) {
            println!("[build] {} at ({:.0}, {:.0}, {:.0}): {} already stands there", piece.class.name, at.0, at.1, at.2, standing.piece.class.name);
            return vec![];
        }
        let free = self.cheats.contains(&"build");
        let mut out = Vec::new();
        if !free {
            if self.material_count(piece.material) < PIECE_COST {
                println!("[build] not enough material for {} ({} of 10)", piece.class.name, self.material_count(piece.material));
                return out;
            }
            let asset = [&WOOD, &STONE, &METAL][piece.material];
            if let Some(item) = self.inventory.iter_mut().find(|i| i.asset.guid == asset.guid) {
                item.count -= PIECE_COST;
            }
        }
        let n = self.placed.len() as u32;
        let placed = Placed { channel: PIECE_CHANNEL + n, guid: PIECE_GUID + 2 * n, piece, at, yaw, mirrored, health: PIECE_HEALTH[piece.material] };
        self.placed.push(placed);
        out.push(self.piece_bunch(&placed));
        if !free {
            out.push(self.inventory_bunch());
        }
        println!(
            "[build] {} at ({:.0}, {:.0}, {:.0}) yaw {yaw:.0}{} (asked as guid {} {:?})",
            piece.class.name, at.0, at.1, at.2, if mirrored { " mirrored" } else { "" }, class.0, class.1.rsplit('.').next().unwrap_or("")
        );
        out
    }

    /// Damage for one reported hit: the held weapon's per bullet times the pellets the batch carried, or the pickaxe's.
    fn shot_damage(&self, shot: &Shot, pickaxe: f32) -> f32 {
        self.held
            .iter()
            .find(|h| h.fire_handle == shot.handle)
            .map(|h| h.def.damage * shot.hits.clamp(1, h.def.pellets.max(1)) as f32)
            .unwrap_or(if shot.handle == PICKAXE_ABILITY_HANDLE { pickaxe } else { super::bots::ASSAULT_RIFLE.damage })
    }

    /// **Building pieces can be destroyed (2026-10-16).** A placed piece had health and nothing ever lowered it, so every wall
    /// stood for the whole match. A hit the client reports on a piece's guid now takes the weapon's damage off it (a pickaxe
    /// swing 50), and at nothing its actor channel closes, which is how the client removes it. The entry stays in `placed`
    /// with no health, so channel and guid numbers stay unique. The other shots are left for the player and bot hits.
    fn damage_pieces(&mut self) -> Vec<OutBunch> {
        let mut out = Vec::new();
        let shots = std::mem::take(&mut self.shots);
        for shot in shots {
            let Some(k) = self.placed.iter().position(|p| p.guid == shot.actor && p.health > 0.0) else {
                self.shots.push(shot);
                continue;
            };
            let damage = self.shot_damage(&shot, PICKAXE_BUILDING_DAMAGE);
            self.placed[k].health -= damage;
            let p = self.placed[k];
            if p.health <= 0.0 {
                out.push(close_bunch(self.next_seq(p.channel), p.channel));
                println!("[build] {} destroyed", p.piece.class.name);
            } else {
                println!("[build] {} hit for {damage:.0} ({:.0} left)", p.piece.class.name, p.health);
                // Its health bar and cracks: before, a piece showed nothing until it vanished on the last hit (the owner: "breaking
                // barely works", 2026-10-30).
                if std::env::var("RETRORA_GS_NO_PIECE_HEALTH").as_deref() != Ok("1") {
                    let max = PIECE_HEALTH[p.piece.material];
                    out.extend(self.send_health_set(&format!("piece:{}", p.guid), p.channel, p.health, max));
                }
            }
        }
        out
    }

    /// `ServerBeginEditingBuildingActor` / `ServerEndEditingBuildingActor`: which piece is being edited (the edit tool goes in hand).
    /// `ServerBeginEditingBuildingActor` / `ServerEndEditingBuildingActor`: the edit tool goes into the pawn's hands and is told which
    /// piece it edits (FortWeap_EditingTool `EditActor`, rep 23 = handle 32, whose notify opens the edit), and the piece who edits
    /// it (`EditingPlayer` 50, the player's PlayerState). Without `EditActor` the client showed the grid but never sent the edit
    /// (`ServerEditBuildingActor`). Both are cleared at the end.
    fn set_editing(&mut self, actor: u32, begin: bool) -> Vec<OutBunch> {
        println!("[build] {} editing guid {actor}", if begin { "begin" } else { "end" });
        let mut out = Vec::new();
        let edited = if begin { actor } else { self.editing.unwrap_or(actor) };
        if begin {
            self.editing = Some(actor);
            if !self.tools_open.contains(&EDIT_TOOL_CHANNEL) || self.build_item != 4 {
                out.extend(self.equip_build_tool(4));
            }
        } else {
            self.editing = None;
        }
        if self.tools_open.contains(&EDIT_TOOL_CHANNEL) {
            let seq = self.next_seq(EDIT_TOOL_CHANNEL);
            out.push(update_bunch(seq, EDIT_TOOL_CHANNEL, &[(EDIT_TOOL_ACTOR_HANDLE, obj_ref(if begin { actor } else { 0 }))]));
        }
        if let Some(piece) = self.placed.iter().find(|p| p.guid == edited && p.health > 0.0).map(|p| p.channel) {
            let seq = self.next_seq(piece);
            out.push(update_bunch(seq, piece, &[(50, obj_ref(if begin { 6 } else { 0 }))]));
        }
        out
    }

    /// `ServerEditBuildingActor`: the piece is replaced by the class the edit chose (a door, a window, a half wall...), at the same
    /// place, turned by the quarter turns asked; the old piece's channel closes.
    fn edit_building(&mut self, params: &[bool]) -> Vec<OutBunch> {
        let Some((actor, class, turns, mirrored)) = decode_edit_building(params) else {
            println!("[build] ServerEditBuildingActor that does not decode ({} bits)", params.len());
            return vec![];
        };
        let Some(k) = self.placed.iter().position(|p| p.guid == actor && p.health > 0.0) else {
            println!("[build] edit of guid {actor}, which is not a placed piece");
            return vec![];
        };
        let Some(piece) = piece_named(class.0, &class.1) else {
            println!("[build] edit to an unknown class (guid {} {:?})", class.0, class.1);
            return vec![];
        };
        let old = self.placed[k];
        let mut out = vec![close_bunch(self.next_seq(old.channel), old.channel)];
        let n = self.placed.len() as u32;
        let placed = Placed { channel: PIECE_CHANNEL + n, guid: PIECE_GUID + 2 * n, piece, at: old.at, yaw: old.yaw + 90.0 * turns as f32, mirrored, health: old.health };
        self.placed[k].health = 0.0;
        self.placed.push(placed);
        out.push(self.piece_bunch(&placed));
        println!("[build] edited guid {actor} into {} ({turns} quarter turns{})", piece.class.name, if mirrored { ", mirrored" } else { "" });
        out
    }

    /// Gives the player the first catalog weapon whose name contains `part` (and two magazines of its ammo), through the pickup path.
    fn give_weapon(&mut self, part: &str) -> Vec<OutBunch> {
        let mut out = Vec::new();
        let (Some(def), Some(p)) = (weapon_catalog().0.iter().find(|w| w.wid.name.contains(part) && w.clip > 0).copied(), self.pawn_at) else {
            return out;
        };
        let at = (p.0, p.1, p.2 - 60.0);
        out.push(self.spawn_pickup_with(def.wid, 1, def.clip, at, true));
        let guid = self.pickups.last().map(|q| q.guid).unwrap_or(0);
        let taken = self.take_pickup(guid);
        if taken.len() <= 2 {
            // no slot: the pickup was closed again but nothing was added beyond the inventory update
        }
        out.extend(taken);
        if let Some(ammo) = def.ammo {
            out.push(self.spawn_pickup_with(ammo, def.clip * 2, 0, at, true));
            let guid = self.pickups.last().map(|q| q.guid).unwrap_or(0);
            out.extend(self.take_pickup(guid));
        }
        out
    }

    /// A picked-up weapon: the next free quickbar slot (sent whole), its weapon actor (owned by the pawn), its fire and reload ability
    /// instances, and the ability list with its two specs (sent whole, like the inventory).
    fn add_weapon(&mut self, def: WeaponDef, item_guid: [u32; 4], loaded: i32) -> Vec<OutBunch> {
        let mut out = Vec::new();
        let Some(slot) = (1..self.quickbar.len()).find(|&i| self.quickbar[i].is_none()) else {
            println!("[loot] no free quickbar slot for {}", def.wid.name);
            return out;
        };
        let k = self.held.len() as u32;
        let h = HeldWeapon {
            def,
            item_guid,
            slot,
            channel: 3000 + k,
            actor: 9000 + 2 * k,
            fire_handle: 40 + 2 * k as i32,
            reload_handle: 41 + 2 * k as i32,
            fire_instance: 9400 + 4 * k,
            reload_instance: 9402 + 4 * k,
            mag: loaded.max(0),
        };
        self.held.push(h);
        self.quickbar[slot] = Some(item_guid);
        let seq = self.next_seq(7);
        out.push(update_bunch(seq, 7, &[(19, quickbar_slots(&self.quickbar))]));
        let seq = self.next_seq(h.channel);
        out.push(weapon_actor_bunch(seq, h.channel, h.actor, def.actor_arch, def.wid, &self.held_weapon_props(h)));
        let seq = self.next_seq(4);
        out.push(dynamic_subobject_bunch(seq, 4, h.fire_instance, def.fire_class));
        let seq = self.next_seq(4);
        out.push(dynamic_subobject_bunch(seq, 4, h.reload_instance, &RELOAD_ABILITY_CLASS));
        out.push(self.abilities_bunch());
        // Handed to the pawn, as the starter rifle is (`give_rifle`): ClientGivenTo(Pawn), FortWeapon field 17 of 27. Equipped without it
        // the client crashed (a null pawn owner, v63).
        let mut p = BitWriter::default();
        p.bit(true);
        packed(&mut p, self.pawn_guid);
        let seq = self.next_seq(h.channel);
        out.push(rpc_bunch(seq, h.channel, 17, 27, &p));
        out
    }

    /// A held weapon actor's properties: Owner 5, WeaponData 19, ItemEntryGuid 20-23, WeaponLevel 24, AmmoCount 25, Primary 28 /
    /// Reload 30 ability handles.
    fn held_weapon_props(&self, h: HeldWeapon) -> Vec<(u32, BitWriter)> {
        // Instigator (15) as well as Owner: the weapon finds its fire ability through its Instigator's ability system, and an
        // ability handle that arrives while it is still null crashes the client (reading +0x4f0 of no component, exe+0x3e46750).
        let mut props = vec![(5, obj_ref(self.pawn_guid)), (15, obj_ref(self.pawn_guid)), (19, obj_ref(h.def.wid.guid))];
        for (n, part) in h.item_guid.iter().enumerate() {
            props.push((20 + n as u32, int32(*part as i32)));
        }
        props.extend([(24, int32(0)), (25, int32(h.mag)), (28, int32(h.fire_handle)), (30, int32(h.reload_handle))]);
        props
    }

    /// The PlayerState ability system's ActivatableAbilities (field 3), whole: the movement abilities, the starter rifle's fire and
    /// reload, and each held weapon's fire and reload (sources: their weapon actors).
    fn abilities_bunch(&mut self) -> OutBunch {
        let mut entries: Vec<(i32, BitWriter)> = ABILITIES.iter().enumerate().map(|(i, a)| (i as i32 + 1, ability_spec(i as i32 + 1, a))).collect();
        let mut refs: Vec<&Asset> = ABILITIES.iter().collect();
        if let Some(pick) = pickaxe_def() {
            entries.push((PICKAXE_ABILITY_HANDLE, ability_spec_full(PICKAXE_ABILITY_HANDLE, pick.fire_cdo, PICKAXE_ACTOR, &[PICKAXE_ABILITY_INSTANCE])));
            refs.push(pick.fire_cdo);
        }
        if starter_rifle() {
            entries.push((RIFLE_ABILITY_HANDLE, ability_spec_full(RIFLE_ABILITY_HANDLE, &RIFLE_FIRE_ABILITY, RIFLE_ACTOR, &[RIFLE_ABILITY_INSTANCE])));
            refs.push(&RIFLE_FIRE_ABILITY);
            if std::env::var("RETRORA_GS_NO_RELOAD").is_err() {
                entries.push((RIFLE_RELOAD_HANDLE, ability_spec_full(RIFLE_RELOAD_HANDLE, &RELOAD_ABILITY, RIFLE_ACTOR, &[RELOAD_ABILITY_INSTANCE])));
                refs.push(&RELOAD_ABILITY);
            }
        }
        for h in &self.held {
            entries.push((h.fire_handle, ability_spec_full(h.fire_handle, h.def.fire_cdo, h.actor, &[h.fire_instance])));
            entries.push((h.reload_handle, ability_spec_full(h.reload_handle, &RELOAD_ABILITY, h.actor, &[h.reload_instance])));
            if !refs.iter().any(|r| r.guid == h.def.fire_cdo.guid) {
                refs.push(h.def.fire_cdo);
            }
        }
        if !refs.iter().any(|r| r.guid == RELOAD_ABILITY.guid) && !self.held.is_empty() {
            refs.push(&RELOAD_ABILITY);
        }
        self.ability_key += 1;
        let seq = self.next_seq(4);
        subobject_custom_delta_bunch(seq, 4, 103, 6, "AbilitySystemComponent", &refs, 3, 51, &fast_array_adds(self.ability_key, &entries))
    }

    /// Equips held weapon `k`: its weapon actor is told what it holds (WeaponData 19, ItemEntryGuid 20-23, WeaponLevel 24,
    /// AmmoCount 25, Primary 28 / Reload 30 ability handles) and the pawn's CurrentWeapon (47) points at it.
    fn equip_held(&mut self, k: usize) -> Vec<OutBunch> {
        let h = self.held[k];
        self.equipped = false;
        println!("[match] equipping {} (slot {})", h.def.wid.name, h.slot + 1);
        let props = self.held_weapon_props(h);
        let mut out = Vec::new();
        let seq = self.next_seq(h.channel);
        out.push(update_bunch_assets_loaded(seq, h.channel, &[h.def.wid], &props));
        let seq = self.next_seq(self.pawn_ch);
        out.push(update_bunch(seq, self.pawn_ch, &[(47, obj_ref(h.actor))]));
        out
    }

    /// Rounds of ammo `guid` the player carries (the starter rifle's reserve, or an inventory stack).
    fn ammo_count(&self, guid: u32) -> i32 {
        if guid == RIFLE_AMMO.guid {
            return self.rifle_reserve;
        }
        self.inventory.iter().filter(|it| it.asset.guid == guid).map(|it| it.count).sum()
    }

    /// Takes up to `n` rounds of ammo `guid`; returns how many were taken.
    fn take_ammo(&mut self, guid: u32, n: i32) -> i32 {
        if guid == RIFLE_AMMO.guid {
            let t = n.min(self.rifle_reserve).max(0);
            self.rifle_reserve -= t;
            return t;
        }
        let Some(item) = self.inventory.iter_mut().find(|it| it.asset.guid == guid) else { return 0 };
        let t = n.min(item.count).max(0);
        item.count -= t;
        t
    }

    /// A pickaxe hit on a placed object: its material joins the inventory (one stack per material, at most 999), and the object takes
    /// the pickaxe's building damage; at none it breaks (`break_prop`). Trees, rocks and the rest stood for the whole match before.
    /// Counts one Season 1 daily challenge stat for this match.
    fn count_daily(&mut self, stat: &'static str, n: i64) {
        match self.daily.iter_mut().find(|(s, _)| *s == stat) {
            Some((_, have)) => *have += n,
            None => self.daily.push((stat, n)),
        }
    }

    /// The match is over for the player (eliminated, the winner, or gone): it counts as a match played, the players they outlived,
    /// and a top 25 finish, and every count goes to their dailies (`mcp::athena_daily_progress`) on a thread of its own. Once.
    fn send_daily_progress(&mut self, place: i32, players: i32) {
        if self.daily_sent || std::env::var("RETRORA_GS_NO_DAILIES").as_deref() == Ok("1") {
            return;
        }
        self.daily_sent = true;
        let outlived = (players - place).max(0) as i64;
        self.count_daily("complete_athena", 1);
        self.count_daily("outlive_athena", outlived);
        self.count_daily("outlive_athena_solo", outlived);
        if place <= 25 {
            self.count_daily("complete_athena_solo_top", 1);
        }
        let counts = std::mem::take(&mut self.daily);
        let Some(name) = self.account.clone() else { return };
        println!("[quests] {name}: place {place} of {players}, {counts:?}");
        std::thread::spawn(move || {
            let Ok(database) = crate::open_db() else { return };
            let Ok(Some(account)) = crate::db::account_by_name(&database, &name) else { return };
            let store = crate::mcp::Store::with_db(database);
            let now = crate::og::iso8601(crate::db::now() as i64);
            let done = crate::mcp::athena_daily_progress(&store, &format!("{:032x}", account.id), &counts, &now);
            if !done.is_empty() {
                println!("[quests] {name} completed {done:?}");
            }
        });
    }

    fn harvest(&mut self, path: &str) -> Vec<OutBunch> {
        self.harvest_hit(path, false, (0.0, 0.0, 0.0), (0.0, 0.0, 0.0))
    }

    /// [`harvest`] for a swing that landed at `at` on a surface facing `normal`. `critical`: it landed on the prop's weak spot, which
    /// doubles the damage and moves the weak spot; any other hit on a breakable prop gives it a weak spot near the hit if it has none.
    fn harvest_hit(&mut self, path: &str, critical: bool, at: (f32, f32, f32), normal: (f32, f32, f32)) -> Vec<OutBunch> {
        let resolved = self.resolve_path(path);
        let path = resolved.as_str();
        let Some((material, amount)) = harvest_for(path) else { return vec![] };
        let mut out = self.harvest_materials(path, material, amount);
        let mut broke = false;
        if let Some((package, world, name)) = prop_path(path) {
            if breakable_prop(&name) && std::env::var("RETRORA_GS_NO_PROP_BREAK").as_deref() != Ok("1") {
                if !self.prop_health.contains_key(path) {
                    let real = real_prop_health(&package, &name);
                    println!("[harvest] {name} in {package}: health {}", real.map(|h| format!("{h:.0} (1.8.1 table)")).unwrap_or_else(|| format!("{:.0} (guessed from its name)", prop_health_of(&name))));
                }
                let full = real_prop_health(&package, &name).unwrap_or_else(|| prop_health_of(&name));
                let left = self.prop_health.entry(path.to_string()).or_insert(full);
                if *left > 0.0 {
                    *left -= PICKAXE_BUILDING_DAMAGE * if critical { WEAK_SPOT_DAMAGE_SCALE } else { 1.0 };
                    println!("[harvest] {name}: {:.0} health left{}", *left, if critical { " (weak spot)" } else { "" });
                    broke = *left <= 0.0;
                }
                let left = *left;
                let weak_spots = std::env::var("RETRORA_GS_NO_WEAK_SPOTS").as_deref() != Ok("1");
                // The weak spot first (it opens the prop's channel, whose guid the report names), the report, then a break, which
                // closes that channel.
                if weak_spots && !broke {
                    out.extend(self.place_weak_spot(path, critical, broke, at, normal));
                }
                if let Some(&(_, guid)) = self.prop_channels.get(path) {
                    let seq = self.next_seq(2);
                    out.push(client_report_damaged_resource(seq, guid, resource_index(material), amount, broke, critical));
                }
                if !broke && std::env::var("RETRORA_GS_NO_PROP_HEALTH").as_deref() != Ok("1") {
                    out.extend(self.send_prop_health(path, left, full));
                }
                if broke {
                    out.extend(self.break_prop(&package, &world, &name));
                    if weak_spots {
                        out.extend(self.place_weak_spot(path, critical, broke, at, normal));
                    }
                }
            }
        }
        out
    }

    /// After a hit on a breakable prop: a broken prop loses its weak spot; a weak spot hit moves it (the old one goes, a new one appears
    /// near it, and the blueprint draws the crack between them); a plain hit on a prop without one (or on another prop) makes one near
    /// the hit. The weak spot's own channel is opened from its archetype at its place, facing out of the surface.
    fn place_weak_spot(&mut self, prop: &str, critical: bool, broke: bool, at: (f32, f32, f32), normal: (f32, f32, f32)) -> Vec<OutBunch> {
        let now = self.joined_at.map(|t| t.elapsed().as_secs_f32()).unwrap_or(0.0);
        let mut out = Vec::new();
        let keep = self.weak_spot.as_ref().is_some_and(|w| w.prop == prop && !critical && !broke && now - w.touched < WEAK_SPOT_TIMEOUT);
        if keep {
            if let Some(w) = self.weak_spot.as_mut() {
                w.touched = now;
            }
            return out;
        }
        let previous = self.weak_spot.take();
        if let Some(old) = &previous {
            if !broke && old.prop != prop {
                out.extend(self.send_weak_spot_list(&old.prop.clone(), &[]));
            }
            if critical && !broke {
                self.weak_spots_to_close.push((old.channel, now + 1.0));
            } else {
                let seq = self.next_seq(old.channel);
                out.push(close_bunch(seq, old.channel));
            }
        }
        if broke || normal == (0.0, 0.0, 0.0) {
            return out;
        }
        // A moved weak spot stays on the surface it was on, near where it was; a new one goes near the hit.
        let (near, surface) = match (&previous, critical) {
            (Some(old), true) if old.prop == prop => (old.at, old.normal),
            _ => (at, normal),
        };
        let streak = previous.as_ref().filter(|old| critical && old.prop == prop).map(|old| old.streak + 1).unwrap_or(0);
        let roll = (self.weak_spots_made as u64).wrapping_mul(2_654_435_761).wrapping_add((near.0.abs() + near.1.abs()) as u64);
        // `RETRORA_GS_WEAK_SPOT_AT_HIT=1` (tests): right where the swing landed, so the next swing at the same place lands on it.
        let place = if std::env::var("RETRORA_GS_WEAK_SPOT_AT_HIT").as_deref() == Ok("1") {
            (near.0 + surface.0 * 2.0, near.1 + surface.1 * 2.0, near.2 + surface.2 * 2.0)
        } else {
            weak_spot_place(near, surface, roll)
        };
        let channel = WEAK_SPOT_CHANNEL + (self.weak_spots_made % 40);
        let guid = WEAK_SPOT_GUID + 2 * self.weak_spots_made;
        self.weak_spots_made += 1;
        let (pitch, yaw) = facing(surface);
        let seq = self.next_seq(channel);
        out.push(actor_bunch_spawned_rotated(seq, channel, guid, &WEAK_SPOT, None, &simulated_roles(), Some(place), Some(rotator(pitch, yaw, 0.0)), &[]));
        println!("[harvest] weak spot at ({:.0}, {:.0}, {:.0}) on {} (streak {streak})", place.0, place.1, place.2, prop.rsplit('.').next().unwrap_or(prop));
        if critical {
            let sound = &WEAK_SPOT_CRACK_SOUNDS[(streak.saturating_sub(1) as usize).min(WEAK_SPOT_CRACK_SOUNDS.len() - 1)];
            let seq = self.next_seq(2);
            out.push(client_play_sound_at(seq, sound, near));
        }
        let seq = self.next_seq(2);
        out.push(client_play_sound_at(seq, &WEAK_SPOT_SPAWN_SOUND, place));
        self.weak_spot = Some(WeakSpot { channel, guid, prop: prop.to_string(), at: place, normal: surface, touched: now, streak });
        out.extend(self.send_weak_spot_list(prop, &[guid]));
        out
    }

    /// Sends a prop's health on its open channel: the first time a `FortBuildingActorSet` is made for it and named as its
    /// `BuildingAttributeSet`, then only the values change. The client's building health bar reads that set.
    fn send_prop_health(&mut self, prop: &str, health: f32, max: f32) -> Vec<OutBunch> {
        let Some(&(channel, _)) = self.prop_channels.get(prop) else { return vec![] };
        self.send_health_set(prop, channel, health, max)
    }

    /// A building actor's health on its open `channel` (a prop's, or a piece the player built, keyed `piece:<guid>`): the set and
    /// its ability system the first time, then only the values. The client's health bar and damage cracks read it.
    fn send_health_set(&mut self, prop: &str, channel: u32, health: f32, max: f32) -> Vec<OutBunch> {
        let mut out = Vec::new();
        let guid = match self.prop_health_sets.get(prop) {
            Some(&guid) => guid,
            None => {
                let n = self.prop_health_sets_made;
                self.prop_health_sets_made += 1;
                let (guid, asc) = (PROP_HEALTH_SET_GUID + 2 * n, PROP_ABILITY_SYSTEM_GUID + 2 * n);
                self.prop_health_sets.insert(prop.to_string(), guid);
                let seq = self.next_seq(channel);
                out.push(dynamic_subobject_bunch(seq, channel, guid, &BUILDING_ATTRIBUTE_SET_CLASS));
                let mut props = vec![(BUILDING_ATTRIBUTE_SET_HANDLE, obj_ref(guid))];
                if std::env::var("RETRORA_GS_NO_PROP_ASC").as_deref() != Ok("1") {
                    let seq = self.next_seq(channel);
                    out.push(dynamic_subobject_bunch(seq, channel, asc, &BUILDING_ABILITY_SYSTEM_CLASS));
                    props.push((BUILDING_ABILITY_SYSTEM_HANDLE, obj_ref(asc)));
                }
                let seq = self.next_seq(channel);
                out.push(update_bunch(seq, channel, &props));
                // **Full first, then the hit** (the owner, 2026-10-31: "the first hit when breaking acts like its invincible then
                // allows you to break it"). The client draws the health bar and the cracks when the health *changes*; a set that
                // arrived already damaged was its starting value, so the first swing showed nothing and only the second did.
                if health < max {
                    let seq = self.next_seq(channel);
                    out.push(dynamic_subobject_update_bunch(seq, channel, guid, &health_set_props(max, max)));
                }
                guid
            }
        };
        let seq = self.next_seq(channel);
        out.push(dynamic_subobject_update_bunch(seq, channel, guid, &health_set_props(health.max(0.0), max)));
        out
    }

    /// Sends a prop's weak spot list (`WeakSpotEffects`), opening the prop's actor channel by its path the first time.
    fn send_weak_spot_list(&mut self, prop: &str, guids: &[u32]) -> Vec<OutBunch> {
        let value = weak_object_array(guids);
        if let Some(&(channel, _)) = self.prop_channels.get(prop) {
            let seq = self.next_seq(channel);
            return vec![update_bunch(seq, channel, &[(WEAK_SPOT_EFFECTS_HANDLE, value)])];
        }
        let Some((package, world, name)) = prop_path(prop) else { return vec![] };
        let level = match self.foundation_guids.as_mut().and_then(|g| g.levels.get(&package).copied()) {
            Some(level) => level,
            None => self.prop_guids.level(&package).0,
        };
        self.level_names.insert(level.2, (package.clone(), world.clone()));
        let guid = self.prop_guids.actor();
        let channel = PROP_CHANNEL + (self.props_broken % 900);
        self.props_broken += 1;
        self.prop_channels.insert(prop.to_string(), (channel, guid));
        let actor = MapActor {
            kind: "prop".into(),
            class: String::new(),
            package,
            world,
            name,
            location: None,
            always_loaded: false,
            world_at: None,
            instances: Vec::new(),
            streams: Vec::new(),
        };
        let seq = self.next_seq(channel);
        vec![static_actor_bunch(seq, channel, &actor, guid, level, &[(WEAK_SPOT_EFFECTS_HANDLE, value)])]
    }

    /// A weak spot left alone too long goes away (checked each tick).
    fn expire_weak_spot(&mut self) -> Vec<OutBunch> {
        let now = self.joined_at.map(|t| t.elapsed().as_secs_f32()).unwrap_or(0.0);
        let due: Vec<u32> = self.weak_spots_to_close.iter().filter(|(_, at)| *at <= now).map(|(c, _)| *c).collect();
        self.weak_spots_to_close.retain(|(_, at)| *at > now);
        let mut closed: Vec<OutBunch> = due.into_iter().map(|c| { let seq = self.next_seq(c); close_bunch(seq, c) }).collect();
        closed.extend(self.expire_current_weak_spot(now));
        closed
    }

    fn expire_current_weak_spot(&mut self, now: f32) -> Vec<OutBunch> {
        match self.weak_spot.as_ref() {
            Some(w) if now - w.touched >= WEAK_SPOT_TIMEOUT => {
                let (channel, prop) = (w.channel, w.prop.clone());
                self.weak_spot = None;
                let mut out = self.send_weak_spot_list(&prop, &[]);
                let seq = self.next_seq(channel);
                out.push(close_bunch(seq, channel));
                out
            }
            _ => Vec::new(),
        }
    }

    /// A hit actor's full path: one named under a level the server exported comes as `#<level guid>.<name>` (`load_object`), and is
    /// turned back into `package.world.PersistentLevel.name`. Other paths are returned as they are.
    fn resolve_path(&self, path: &str) -> String {
        let Some(rest) = path.strip_prefix('#') else { return path.to_string() };
        let Some((guid, name)) = rest.split_once('.') else { return path.to_string() };
        match guid.parse::<u32>().ok().and_then(|g| self.level_names.get(&g)) {
            Some((package, world)) => format!("{package}.{world}.PersistentLevel.{name}"),
            None => path.to_string(),
        }
    }

    /// Breaks a level-placed prop: its actor channel is opened by its path (a static actor the client already has) and closed at once,
    /// and the client destroys a level actor whose channel the server closes.
    fn break_prop(&mut self, package: &str, world: &str, name: &str) -> Vec<OutBunch> {
        self.prop_health_sets.remove(&format!("{package}.{world}.PersistentLevel.{name}"));
        if let Some((channel, guid)) = self.prop_channels.remove(&format!("{package}.{world}.PersistentLevel.{name}")) {
            let seq = self.next_seq(channel);
            println!("[harvest] {name} broke (channel {channel}, guid {guid})");
            return vec![close_bunch(seq, channel)];
        }
        let level = match self.foundation_guids.as_mut().and_then(|g| g.levels.get(package).copied()) {
            Some(level) => level,
            None => self.prop_guids.level(package).0,
        };
        self.level_names.insert(level.2, (package.to_string(), world.to_string()));
        let guid = self.prop_guids.actor();
        let channel = PROP_CHANNEL + (self.props_broken % 900);
        self.props_broken += 1;
        let actor = MapActor {
            kind: "prop".into(),
            class: String::new(),
            package: package.to_string(),
            world: world.to_string(),
            name: name.to_string(),
            location: None,
            always_loaded: false,
            world_at: None,
            instances: Vec::new(),
            streams: Vec::new(),
        };
        let mut out = Vec::new();
        let seq = self.next_seq(channel);
        out.push(static_actor_bunch(seq, channel, &actor, guid, level, &[]));
        let seq = self.next_seq(channel);
        out.push(close_bunch(seq, channel));
        println!("[harvest] {name} broke (channel {channel}, guid {guid})");
        out
    }

    fn harvest_materials(&mut self, path: &str, material: &'static Asset, amount: i32) -> Vec<OutBunch> {
        if let Some(item) = self.inventory.iter_mut().find(|it| it.asset.guid == material.guid) {
            item.count = (item.count + amount).min(999);
        } else {
            let id = self.inventory.iter().map(|it| it.id).max().unwrap_or(0) + 1;
            let n = id as u32;
            self.inventory.push(InvItem { id, asset: material, count: amount, guid: [700 + 4 * n, 701 + 4 * n, 702 + 4 * n, 703 + 4 * n], loaded: 0 });
        }
        println!("[harvest] {} +{amount} from {}", material.name, path.rsplit('.').next().unwrap_or(path));
        vec![self.inventory_bunch()]
    }

    fn maybe_start_reload(&mut self, handle: Option<i32>) {
        // A held weapon's reload: its clip size and reload time, from its own ammo.
        if let Some(k) = self.held.iter().position(|h| Some(h.reload_handle) == handle) {
            let h = self.held[k];
            let ammo = h.def.ammo.map(|a| a.guid).unwrap_or(0);
            if self.reload_done_at.is_none() && h.mag < h.def.clip && self.ammo_count(ammo) > 0 {
                let now = self.joined_at.map(|t| t.elapsed().as_secs_f32()).unwrap_or(0.0);
                self.reload_done_at = Some(now + h.def.reload_seconds);
                self.reload_weapon = Some(k);
                println!("[reload] {} started ({} in the magazine)", h.def.wid.name, h.mag);
            }
            return;
        }
        if handle == Some(RIFLE_RELOAD_HANDLE) && self.reload_done_at.is_none() && self.rifle_mag < RIFLE_MAGAZINE && self.rifle_reserve > 0 {
            let now = self.joined_at.map(|t| t.elapsed().as_secs_f32()).unwrap_or(0.0);
            self.reload_done_at = Some(now + RIFLE_RELOAD_SECONDS);
            println!("[reload] started ({} in the magazine, {} in reserve)", self.rifle_mag, self.rifle_reserve);
        }
    }

    /// A held projectile weapon fired: a rocket, grenade or sniper sends no SingleTargetHit when it shoots (the projectile is its own
    /// actor), so the shot is counted here on the ability activation. The magazine drops by one and the new AmmoCount (handle 25) goes
    /// out. Damage on impact is not yet modelled (the projectile's hit is not reported to the server). Infinite ammo (admin) keeps it full.
    fn fire_projectile(&mut self, handle: Option<i32>) -> Vec<OutBunch> {
        let Some(handle) = handle else { return vec![] };
        if self.cheats.contains(&"ammo") {
            return vec![];
        }
        let Some(k) = self.held.iter().position(|h| h.fire_handle == handle && h.def.projectile) else { return vec![] };
        if self.held[k].mag <= 0 {
            return vec![];
        }
        self.held[k].mag -= 1;
        let h = self.held[k];
        println!("[shot] {} fired a projectile ({} left in the magazine)", h.def.wid.name, h.mag);
        let seq = self.next_seq(h.channel);
        vec![update_bunch(seq, h.channel, &[(25, int32(h.mag))])]
    }

    fn finish_reload(&mut self) -> Vec<OutBunch> {
        if let Some(k) = self.reload_weapon.take() {
            let h = self.held[k];
            let ammo = h.def.ammo.map(|a| a.guid).unwrap_or(0);
            let got = self.take_ammo(ammo, h.def.clip - h.mag);
            self.held[k].mag += got;
            println!("[reload] {} done: {} in the magazine", h.def.wid.name, self.held[k].mag);
            let mut out = Vec::new();
            let seq = self.next_seq(h.channel);
            out.push(update_bunch(seq, h.channel, &[(25, int32(self.held[k].mag))]));
            out.push(self.inventory_bunch());
            return out;
        }
        let take = (RIFLE_MAGAZINE - self.rifle_mag).min(self.rifle_reserve).max(0);
        self.rifle_mag += take;
        self.rifle_reserve -= take;
        println!("[reload] done: {} in the magazine, {} in reserve", self.rifle_mag, self.rifle_reserve);
        let mut out = Vec::new();
        let seq = self.next_seq(RIFLE_CHANNEL);
        out.push(update_bunch(seq, RIFLE_CHANNEL, &[(25, int32(self.rifle_mag))]));
        out.push(self.inventory_bunch());
        out
    }

    fn jump_from_bus(&mut self, why: &str) -> Vec<OutBunch> {
        let mut out = Vec::new();
        self.jumped = true;
        println!("[match] {why}: leaving the bus");
        let seq = self.next_seq(self.pawn_ch);
        let mut off = BitWriter::default();
        packed(&mut off, 0); // no attach parent
        // Pawn: AttachParent 7, bIsSkydivingFromBus 118, bIsSkydiving 119.
        let variant: u32 = std::env::var("RETRORA_GS_JUMP").ok().and_then(|v| v.parse().ok()).unwrap_or(0);
        self.jumped_at = self.joined_at.map(|t| t.elapsed().as_secs_f32());
        // The pawn is put where the bus is (below): the first moves after are not judged against the island.
        self.move_guard.excuse(self.jumped_at.unwrap_or(0.0), 3.0);
        if variant & 4 != 0 {
            // Only the skydive flags: the client leaves the aircraft itself (detaching first leaves it nothing to leave).
            out.push(update_bunch(seq, self.pawn_ch, &[(118, flag(true)), (119, flag(true))]));
        } else if variant & 2 != 0 {
            // ReplicatedMovementMode (28, a plain byte): 3 is MOVE_Falling, so the pawn drops away from the bus.
            let mut mode = BitWriter::default();
            mode.byte(3);
            out.push(update_bunch(seq, self.pawn_ch, &[(7, off), (28, mode)]));
        } else {
            out.push(update_bunch(seq, self.pawn_ch, &[(7, off), (118, flag(true)), (119, flag(true))]));
        }
        // The pawn is put where the bus is now (ClientSetLocation, Controller field 10), so the fall starts
        // at the bus's height instead of the spot the pawn stood on before it boarded.
        let now = self.joined_at.map(|t| t.elapsed().as_secs_f32()).unwrap_or(0.0);
        let mut at = self.route.at(now);
        // Test runs without input: `RETRORA_GS_DROP_AT=x,y` starts the fall over that spot instead (at the bus's height).
        if let Some(((x, y), _)) = std::env::var("RETRORA_GS_DROP_AT").ok().and_then(|v| {
            let p: Vec<f32> = v.split(',').filter_map(|s| s.trim().parse().ok()).collect();
            (p.len() == 2).then(|| ((p[0], p[1]), ()))
        }) {
            at = (x, y, at.2);
        }
        // A fresh pawn for the skydive, as the real game does: the client leaves the aircraft (its aircraft input and the
        // "jump means leave the bus" mode) only when it is given a new pawn to possess, since that check runs once per pawn.
        // The carried pawn is hidden.
        if std::env::var("RETRORA_GS_NEW_PAWN").as_deref() != Ok("0") {
            let seq = self.next_seq(self.pawn_ch);
            out.push(update_bunch(seq, self.pawn_ch, &[(1, flag(true))])); // bHidden
            let (ch, guid) = (13u32, 30u32);
            let mut pawn_state = BitWriter::default();
            packed(&mut pawn_state, 6);
            let mut pawn_controller = BitWriter::default();
            packed(&mut pawn_controller, 2);
            let seq = self.next_seq(ch);
            out.push(actor_bunch_at(seq, ch, guid, &PAWN, None, &[(4, role_byte(2)), (13, role_byte(3)), (16, pawn_state), (18, pawn_controller), (118, flag(true)), (119, flag(true))], Some(at)));
            let worn = outfit(self.account.as_deref());
            let r = |a: &Asset| {
                let mut w = BitWriter::default();
                packed(&mut w, a.guid);
                w
            };
            let seq = self.next_seq(ch);
            let glider = equipped_glider(self.account.as_deref());
            let pickaxe = equipped_pickaxe(self.account.as_deref());
            out.push(update_bunch_assets(seq, ch, &[&glider, &pickaxe, &worn.0], &[(90, r(&glider)), (91, r(&pickaxe)), (92, r(&worn.0))]));
            // PlayerController.Pawn (16) and ClientRestart(NewPawn) (field 39).
            let seq = self.next_seq(2);
            out.push(update_bunch(seq, 2, &[(16, r(&Asset { pkg_guid: 0, pkg: "", guid, name: "" }))]));
            let mut restart = BitWriter::default();
            restart.bit(true);
            packed(&mut restart, guid);
            let seq = self.next_seq(2);
            out.push(rpc_bunch(seq, 2, 39, 252, &restart));
            self.pawn_ch = ch;
            self.pawn_guid = guid;
            println!("[match] new pawn for the skydive: channel {ch}, guid {guid}");
        } else {
            let seq = self.next_seq(self.pawn_ch);
            out.push(update_bunch(seq, self.pawn_ch, &[(1, flag(false))]));
        }
        let mut params = BitWriter::default();
        params.bit(true);
        for c in [at.0, at.1, at.2] {
            params.bits(c.to_bits() as u64, 32);
        }
        params.bit(true);
        params.append(&rotator_yaw(self.route.yaw)); // facing the way the bus flew
        if variant & 1 == 0 {
            let seq = self.next_seq(2);
            out.push(rpc_bunch(seq, 2, 10, 252, &params));
        }
        // The camera goes back to the pawn: the skydive pawn (a fresh one, not the warmup pawn left behind; with the warmup pawn's guid
        // the camera stayed where the bus had been until the landing's ClientRestart).
        if bus_camera() {
            let seq = self.next_seq(2);
            let mut target = BitWriter::default();
            target.bit(true);
            packed(&mut target, self.pawn_guid);
            target.bit(false);
            out.push(rpc_bunch(seq, 2, 50, 252, &target));
        }
        out
    }

    /// Handles one client packet; returns the packets to send back and a line for the log.
    pub fn handle(&mut self, bytes: &[u8]) -> (Vec<Vec<u8>>, String) {
        let Some(p) = parse_packet(bytes) else { return (vec![], "  (could not read this packet)\n".into()) };
        let mut log = format!("  packet id {} acks {:?}\n", p.id, p.acks);
        let resent = self.on_acks(&p.acks);
        if p.bunches.is_empty() {
            return (resent, log);
        }
        if !self.to_ack.contains(&p.id) {
            self.to_ack.push(p.id);
        }
        let mut replies: Vec<Vec<u8>> = Vec::new();
        let mut extra: Vec<OutBunch> = Vec::new();
        let mut later: Vec<OutBunch> = Vec::new();
        let bunches: Vec<InBunch> = p.bunches.iter().flat_map(|bunch| {
            let max_index = match bunch.channel {
                2 => Some(252),
                7 => Some(19),
                channel if channel == self.pawn_ch => Some(PAWN_MAX_INDEX),
                _ => None,
            };
            max_index.and_then(|max| split_actor_rpc_bunch(bunch, max)).unwrap_or_else(|| vec![bunch.clone()])
        }).collect();
        for b in &bunches {
            let data = bits_to_bytes(&b.data);
            log.push_str(&format!(
                "  bunch ch={} reliable={} open={} close={} seq={} chtype={} exports={} partial={}{}{} bits={} data={:02x?}\n",
                b.channel, b.reliable, b.open, b.close, b.sequence, b.chtype, b.exports, b.partial,
                if b.partial_initial { "I" } else { "" }, if b.partial_final { "F" } else { "" }, b.data.len(), data
            ));
            if b.channel >= 2 {
                if let Some((rep, actor, size, field)) = decode_content_block(&b.data) {
                    log.push_str(&format!("  actor-channel {} content: rep_layout={rep} actor={actor} payload_bits={size} rpc_field={field:?}
", b.channel));
                    // ServerActivateSlotInternal (QuickBars field 16 of 19; the index is five bits wide): the pickaxe goes into
                    // the pawn's hand. The weapon actor (channel 10) is told what it is, and the pawn's CurrentWeapon points at it.
                    // The secondary bar (F1-F4): the building tool, with that piece's item.
                    let build_slot = if b.channel == 7 && field.map(|f| f & 0x1f) == Some(16) && building() {
                        rpc_call(&b.data, 19).and_then(|(_, params)| {
                            let slot = secondary_slot(&params);
                            if slot.is_some() {
                                let shown: String = params.iter().map(|x| if *x { '1' } else { '0' }).collect();
                                println!("[build] ServerActivateSlotInternal (secondary) params {shown}");
                            }
                            slot
                        })
                    } else {
                        None
                    };
                    if let Some(item) = build_slot {
                        later.extend(self.equip_build_tool(item as usize));
                    }
                    let slot = if build_slot.is_none() && b.channel == 7 && field.map(|f| f & 0x1f) == Some(16) {
                        rpc_call(&b.data, 19).map(|(_, params)| {
                            let shown: String = params.iter().map(|x| if *x { '1' } else { '0' }).collect();
                            println!("[match] ServerActivateSlotInternal params {shown}");
                            activated_slot(&params)
                        })
                    } else {
                        None
                    };
                    let generic = slot.and_then(|s| self.held.iter().position(|h| h.slot as u32 == s));
                    if let Some(k) = generic {
                        later.extend(self.equip_held(k));
                    }
                    if slot == Some(1) && starter_rifle() && generic.is_none() {
                        self.equipped = false;
                        println!("[match] ServerActivateSlotInternal: equipping the rifle");
                        let int = |v: i32| {
                            let mut w = BitWriter::default();
                            w.bits(v as u32 as u64, 32);
                            w
                        };
                        // Weapon: WeaponData 19, ItemEntryGuid A-D 20-23, WeaponLevel 24, AmmoCount 25, PrimaryAbilitySpecHandle 28 (its one int).
                        let seq = self.next_seq(RIFLE_CHANNEL);
                        later.push(update_bunch_assets_loaded(
                            seq,
                            RIFLE_CHANNEL,
                            &[&RIFLE_ITEM],
                            &[
                                (5, obj_ref(self.pawn_guid)), // Owner: the pawn that holds it now (a fresh one since the skydive)
                                (15, obj_ref(self.pawn_guid)), // Instigator: the pawn whose ability system has its fire ability
                                (19, obj_ref(RIFLE_ITEM.guid)),
                                (20, int(RIFLE_GUID[0] as i32)),
                                (21, int(RIFLE_GUID[1] as i32)),
                                (22, int(RIFLE_GUID[2] as i32)),
                                (23, int(RIFLE_GUID[3] as i32)),
                                (24, int(0)),
                                (25, int(30)),
                                (28, int(RIFLE_ABILITY_HANDLE)),
                                (30, int(RIFLE_RELOAD_HANDLE)),
                            ],
                        ));
                        let seq = self.next_seq(self.pawn_ch);
                        later.push(update_bunch(seq, self.pawn_ch, &[(47, obj_ref(RIFLE_ACTOR))]));
                    }
                    if slot.is_some() && slot != Some(1) && !self.equipped && generic.is_none() {
                        println!("[match] ServerActivateSlotInternal: equipping the pickaxe");
                        later.extend(self.pickaxe_in_hand());
                    }
                    if b.channel == 4 {
                        // A shot's target data is bigger than a packet: the client splits it into partial bunches, joined here first.
                        let whole: Option<(Vec<bool>, bool)> = if b.partial {
                            if b.partial_initial {
                                self.partial = Some((b.data.clone(), b.exports));
                            } else if let Some((buf, _)) = self.partial.as_mut() {
                                buf.extend_from_slice(&b.data);
                            }
                            if b.partial_final { self.partial.take() } else { None }
                        } else {
                            Some((b.data.clone(), b.exports))
                        };
                        let Some((whole, exports)) = whole else { continue };
                        if std::env::var("RETRORA_GS_TRACE_ABILITY").is_ok() {
                            let raw: String = whole.iter().map(|x| if *x { '1' } else { '0' }).collect();
                            println!("[ability-raw] exports={exports} {} {raw}", whole.len());
                        }
                        for rpc in rpcs_from_client(&whole, 51, exports) {
                            // Shots come batched (field 32); a melee swing's hit comes as ServerSetReplicatedTargetData (field 45).
                            if rpc.object == Some(103) && matches!(rpc.field, 32 | 45) {
                                let decoded = if rpc.field == 32 { decode_shot(&rpc.params) } else { decode_target_data_rpc(&rpc.params) };
                                match decoded {
                                    Some(shot) => {
                                        let what = if shot.actor_path.is_empty() { format!("guid {}", shot.actor) } else { shot.actor_path.rsplit('.').next().unwrap_or("").to_string() };
                                        println!("[shot] ability {} hit {what} at ({:.0}, {:.0}, {:.0})", shot.handle, shot.hit_at.0, shot.hit_at.1, shot.hit_at.2);
                                        // Anti-cheat: more hits a second than any weapon fires, a trace from away from the pawn, beyond any
                                        // range, through the terrain, or a pickaxe hit out of reach is dropped and counted (`native_integrity`).
                                        let now = self.joined_at.map(|t| t.elapsed().as_secs_f32()).unwrap_or(0.0);
                                        let melee = shot.handle == PICKAXE_ABILITY_HANDLE;
                                        let why = if !super::native_integrity::valid_position(shot.from)
                                            || !super::native_integrity::valid_position(shot.hit_at)
                                        {
                                            Some("invalid shot coordinates")
                                        } else if !crate::moderation::enabled() {
                                            None
                                        } else if !self.shot_guard.allow(now) {
                                            Some("more hits a second than any weapon fires")
                                        } else if let Some(me) = self.pawn_at {
                                            use super::bots::Ground;
                                            let from = if shot.from == (0.0, 0.0, 0.0) { (me.0, me.1, me.2 + 70.0) } else { shot.from };
                                            super::native_integrity::implausible_hit(me, from, shot.hit_at, melee, island_map().map(|m| m as &dyn Ground))
                                        } else {
                                            None
                                        };
                                        if let Some(why) = why {
                                            println!("[anticheat] hit dropped: {why}");
                                            later.extend(self.cheat_break("native_hit", &format!("{why} (ability {}, at ({:.0}, {:.0}, {:.0}))", shot.handle, shot.hit_at.0, shot.hit_at.1, shot.hit_at.2)));
                                            continue;
                                        }
                                        if shot.handle == PICKAXE_ABILITY_HANDLE {
                                            // A weak spot hit: the swing's trace named the weak spot actor, or (the client's own `WeakSpotTrace`) the
                                            // prop with a weak spot's physical material.
                                            let on_weak_spot = self
                                                .weak_spot
                                                .as_ref()
                                                .filter(|w| (shot.actor != 0 && shot.actor == w.guid) || (shot.material.contains("WeakSpot") && self.resolve_path(&shot.actor_path) == w.prop))
                                                .map(|w| w.prop.clone());
                                            // A prop whose channel the server opened (for its weak spot list) is named by that guid, not its path.
                                            let hit_prop = if shot.actor_path.is_empty() {
                                                self.prop_channels.iter().find(|(_, (_, guid))| *guid == shot.actor).map(|(path, _)| path.clone()).unwrap_or_default()
                                            } else {
                                                shot.actor_path.clone()
                                            };
                                            let on_weak_spot = on_weak_spot.or_else(|| {
                                                self.weak_spot
                                                    .as_ref()
                                                    .filter(|w| w.prop == hit_prop && (shot.material.contains("WeakSpot") || weak_spot_reached(w.at, shot.hit_at)))
                                                    .map(|w| w.prop.clone())
                                            });
                                            match on_weak_spot {
                                                Some(prop) => later.extend(self.harvest_hit(&prop, true, shot.hit_at, shot.normal)),
                                                None => later.extend(self.harvest_hit(&hit_prop, false, shot.hit_at, shot.normal)),
                                            }
                                        } else if self.cheats.contains(&"ammo") {
                                            // infinite ammo (admin): the magazine stays full
                                        } else if let Some(h) = self.held.iter_mut().find(|h| h.fire_handle == shot.handle) {
                                            h.mag = (h.mag - 1).max(0);
                                        } else {
                                            self.rifle_mag = (self.rifle_mag - 1).max(0);
                                        }
                                        self.shots.push(shot);
                                    }
                                    None if rpc.field == 45 => {
                                        let shown: String = rpc.params.iter().take(200).map(|b| if *b { '1' } else { '0' }).collect();
                                        println!("[shot] target data that is not a hit ({} bits): {shown}", rpc.params.len());
                                        // `RETRORA_GS_DUMP_MELEE=1`: the whole thing for decoding work (`melee-unread.txt` in the server's
                                        // working folder), with the bunch's exports flag.
                                        if rpc.params.len() > 200 && std::env::var("RETRORA_GS_DUMP_MELEE").as_deref() == Ok("1") {
                                            let all: String = rpc.params.iter().map(|b| if *b { '1' } else { '0' }).collect();
                                            if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open("melee-unread.txt") {
                                                use std::io::Write as _;
                                                let _ = writeln!(f, "exports={exports} {all}");
                                            }
                                        }
                                    }
                                    None => {
                                        println!("[shot] an ability batch that is not a hit ({} bits)", rpc.params.len());
                                        let mut r = BitCursor::new(&rpc.params);
                                        let handle = if r.bit() == Some(true) { r.bits(32).map(|v| v as u32 as i32) } else { None };
                                        later.extend(self.fire_projectile(handle));
                                        self.maybe_start_reload(handle);
                                    }
                                }
                            }
                            println!("[ability] object {:?} field {} {} ({} param bits)", rpc.object, rpc.field, ability_rpc_name(rpc.field), rpc.params.len());
                            // ServerTryActivateAbility(Handle, ...): the "not default" bit, then the int32 handle. The reload refills the
                            // magazine from the reserve when its time is up (tick).
                            if rpc.object == Some(103) && rpc.field == 47 {
                                let mut r = BitCursor::new(&rpc.params);
                                let handle = if r.bit() == Some(true) { r.bits(32).map(|v| v as u32 as i32) } else { None };
                                later.extend(self.fire_projectile(handle));
                                self.maybe_start_reload(handle);
                            }
                        }
                    }
                    // `RETRORA_GS_TRACE_PC=1`: every bunch on the controller's channel, its first bits and what `rpc_call` makes of it.
                    if b.channel == 2 && std::env::var("RETRORA_GS_TRACE_PC").is_ok() {
                        let head: String = b.data.iter().take(64).map(|bit| if *bit { '1' } else { '0' }).collect();
                        println!(
                            "[pc-trace] reliable {} partial {} exports {} {} bits: {head} -> {:?}",
                            b.reliable, b.partial, b.exports, b.data.len(), rpc_call(&b.data, 252).map(|(field, params)| (field, params.len()))
                        );
                    }
                    if b.channel == 10 || b.channel == 2 || b.channel == 7 {
                        let max = match b.channel { 2 => 252, 7 => 19, _ => 40 };
                        if let Some((field, params)) = rpc_call(&b.data, max) {
                            if b.channel == 10 || !matches!(field, 208 | 207 | 64 | 80 | 152 | 191 | 203 | 222) {
                                println!("[rpc] ch{} field {field} ({} param bits)", b.channel, params.len());
                            }
                            self.heard.last_rpc = Some((b.channel, field));
                            // ServerSetClientHasFinishedLoading (PlayerController field 191): the client is loaded and drops its
                            // loading screen in the same tick, so the warmup starts (see the 172 check below).
                            if b.channel == 2 && field == 191 && self.ready_at.is_none() {
                                println!("[match] the client says it has finished loading (ServerSetClientHasFinishedLoading)");
                                self.mark_ready();
                            }
                            if b.channel == 2 && field == 188 {
                                println!("[match] the client asked to leave the match (ServerReturnToMainMenu); sent back to the lobby");
                                self.heard.asked_to_leave = true;
                                let mut reason = BitWriter::default();
                                reason.bit(false);
                                let sequence = self.next_seq(2);
                                later.push(rpc_bunch(sequence, 2, 41, 252, &reason));
                            }
                        }
                    }
                    // ServerEmote (PlayerController field 161): the client typed `/dance` or similar. The pawn plays the emote's montage
                    // (Pawn PawnMontage 84, with bPlayBit 85 flipped to make the client start it).
                    // Anything on the pawn's channel that is not an actor-level RPC: a sub-object (the ability system) block.
                    if b.channel == self.pawn_ch && std::env::var("RETRORA_GS_TRACE_SUB").is_ok() && b.data.len() > 8 {
                        if rpc_call(&b.data, PAWN_MAX_INDEX).is_none() {
                            let first: String = b.data.iter().take(160).map(|x| if *x { '1' } else { '0' }).collect();
                            println!("[sub] ch5 {} bits: {first}", b.data.len());
                        }
                    }
                    // ServerHandlePickup (pawn field 74): the "not default" bit, then the pickup's guid.
                    if b.channel == self.pawn_ch {
                        if let Some((field, params)) = rpc_call(&b.data, PAWN_MAX_INDEX) {
                            if !matches!(field, 29..=33 | 15) {
                                println!("[rpc] pawn field {field} ({} param bits)", params.len());
                            }
                        }
                        if let Some((PAWN_SERVER_HANDLE_PICKUP, params)) = rpc_call(&b.data, PAWN_MAX_INDEX) {
                            let mut r = BitCursor::new(&params);
                            if r.bit() == Some(true) {
                                if let Some(guid) = r.packed() {
                                    later.extend(self.take_pickup(guid));
                                }
                            }
                        }
                    }
                    // Building: placing a piece, editing one, and items run from the inventory (the edit tool).
                    if b.channel == 2 && building() {
                        if let Some((field, params)) = rpc_call(&b.data, 252) {
                            match field {
                                PC_SERVER_CREATE_BUILDING_ACTOR => later.extend(self.create_building(&params)),
                                PC_SERVER_EDIT_BUILDING_ACTOR => later.extend(self.edit_building(&params)),
                                PC_SERVER_BEGIN_EDITING | PC_SERVER_END_EDITING => {
                                    let mut r = BitCursor::new(&params);
                                    let actor = if r.bit() == Some(true) { load_object(&mut r, false).map(|o| o.0).unwrap_or(0) } else { 0 };
                                    later.extend(self.set_editing(actor, field == PC_SERVER_BEGIN_EDITING));
                                }
                                PC_SERVER_EXECUTE_INVENTORY_ITEM => {
                                    // ItemGuid: one struct, its "not default" bit, then A-D.
                                    let mut r = BitCursor::new(&params);
                                    let guid: Option<[u32; 4]> = if r.bit() == Some(true) { (0..4).map(|_| r.bits(32).map(|v| v as u32)).collect::<Option<Vec<_>>>().and_then(|v| v.try_into().ok()) } else { None };
                                    println!("[build] ServerExecuteInventoryItem {guid:?}");
                                    if let Some(k) = guid.and_then(|g| (0..BUILD_ITEMS.len()).find(|&k| build_item_guid(k) == g)) {
                                        later.extend(self.equip_build_tool(k));
                                    }
                                }
                                _ => {}
                            }
                        }
                    }
                    // ServerAttemptInteract (PC field 145): the "not default" bit, then the receiving actor (our static guid for a chest).
                    if b.channel == 2 {
                        if let Some((PC_SERVER_ATTEMPT_INTERACT, params)) = rpc_call(&b.data, 252) {
                            let mut r = BitCursor::new(&params);
                            if r.bit() == Some(true) {
                                if let Some((guid, path)) = load_object(&mut r, false) {
                                    println!("[loot] ServerAttemptInteract guid {guid} {path}");
                                    later.extend(self.search_container(guid));
                                }
                            }
                        }
                    }
                    if b.channel == 2 {
                        // ServerEmote (161, a chat command's FName) or ServerPlayEmoteItem (176, the emote key: the equipped emote's item
                        // definition, named by path in the parameters, e.g. `/Game/Athena/Items/Cosmetics/Dances/EID_DanceMoves`).
                        let asked = match rpc_call(&b.data, 252) {
                            Some((161, params)) => read_fname(&mut BitCursor::new(&params)),
                            Some((176, params)) => {
                                let named = emote_item_name(&params);
                                println!("[match] ServerPlayEmoteItem {named:?}");
                                named
                            }
                            _ => None,
                        };
                        if let Some(name) = asked {
                            println!("[match] ServerEmote {name:?}");
                            if let Some(montage) = emote_for(&name) {
                                let bunch = self.emote_bunch(montage, false);
                                later.push(bunch);
                                if montage.name == EMOTE_DANCE.name && std::env::var("RETRORA_GS_NO_DANCE_MUSIC").is_err() {
                                    let roll = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0);
                                    let music = dance_music(roll);
                                    println!("[match] dance music {}", music.name);
                                    let seq = self.next_seq(2);
                                    later.push(client_play_sound(seq, music));
                                }
                                self.emote = self.pawn_at.map(|at| (montage, at, false));
                            }
                        }
                    }
                    // The client's own position, from its movement RPCs on the pawn's channel.
                    if b.channel == self.pawn_ch {
                        if let Some((field, params)) = rpc_call(&b.data, PAWN_MAX_INDEX) {
                            if !matches!(field, 29 | 30 | 32 | 33) {
                                println!("[rpc] pawn field {field} ({} param bits)", params.len());
                            }
                            // A dual move carries an older move and then the newest: the newest is the one to acknowledge (it acknowledges
                            // the older one with it), or the client keeps it saved.
                            let stamp = match field {
                                29 | 33 => server_move_timestamp(&params),
                                30 | 32 => server_move_dual_timestamp(&params),
                                _ => None,
                            };
                            if let Some(ts) = stamp.filter(|ts| ts.is_finite() && *ts >= 0.0) {
                                self.move_to_ack = Some(ts);
                                self.heard.moves_since_log += 1;
                                self.heard.last_move_at = self.joined_at.map(|t| t.elapsed().as_secs_f32());
                            }
                            let at = match field {
                                29 | 33 => server_move_location(&params),
                                30 | 32 => server_move_dual_location(&params),
                                _ => None,
                            };
                            if self.pawn_ch != 5 && self.move_debug < 12 {
                                self.move_debug += 1;
                                println!("[debug] pawn ch{} field {field} ({} bits) -> {at:?}", self.pawn_ch, params.len());
                            }
                            // Anti-cheat: from the jump on, a move faster than the game allows is put back (ClientSetLocation to the
                            // last good spot) and counted (`native_integrity::MoveGuard`). Not with the admin's fly or ghost cheats.
                            let reported = at;
                            let at = match reported.filter(|position| super::native_integrity::valid_position(*position)) {
                                Some(to) if crate::moderation::enabled() && self.jumped_at.is_some() && !self.admin && !self.cheats.iter().any(|c| matches!(*c, "fly" | "ghost")) => {
                                    let now = self.joined_at.map(|t| t.elapsed().as_secs_f32()).unwrap_or(0.0);
                                    let rejection = match self.move_guard.check(now, to, !self.skydive_ended) {
                                        super::native_integrity::MoveVerdict::PutBack(back) => {
                                            let strikes = self.move_guard.strikes;
                                            Some(("native_speed", back, format!("moved too fast to ({:.0}, {:.0}, {:.0}); put back ({strikes} so far)", to.0, to.1, to.2)))
                                        }
                                        super::native_integrity::MoveVerdict::Fine => {
                                            self.move_guard.check_height(now, to, self.ground_z, !self.skydive_ended).map(|(kind, back)| {
                                                let msg = if kind == "native_fly" {
                                                    format!("unauthorized fly/hover at ({:.0}, {:.0}, {:.0}); put back ({} fly strikes)", to.0, to.1, to.2, self.move_guard.fly_strikes)
                                                } else {
                                                    format!("undermap noclip at ({:.0}, {:.0}, {:.0}); put back ({} noclip strikes)", to.0, to.1, to.2, self.move_guard.noclip_strikes)
                                                };
                                                (kind, back, msg)
                                            })
                                        }
                                    };
                                    if let Some((kind, back, detail)) = rejection {
                                        let mut params = BitWriter::default();
                                        params.bit(true);
                                        for c in [back.0, back.1, back.2] {
                                            params.bits(c.to_bits() as u64, 32);
                                        }
                                        params.bit(true);
                                        params.append(&rotator_yaw(self.view_yaw));
                                        let seq = self.next_seq(2);
                                        later.push(rpc_bunch(seq, 2, 10, 252, &params));
                                        later.extend(self.cheat_break(kind, &detail));
                                        Some(back)
                                    } else {
                                        Some(to)
                                    }
                                }
                                other => other,
                            };
                            if let Some(at) = at {
                                if reported == Some(at) && matches!(field, 29 | 33) {
                                    if let Some((pitch, yaw)) = server_move_view(&params) {
                                        self.view_pitch = pitch;
                                        self.view_yaw = yaw;
                                    }
                                }
                                // A jump on the ground: the height climbs well above where the pawn last stood still vertically.
                                if let Some(before) = self.pawn_at {
                                    if self.skydive_ended && at.2 < 3_000.0 {
                                        if (at.2 - before.2).abs() < 2.0 {
                                            self.ground_z = Some(at.2);
                                        } else if let Some(g) = self.ground_z {
                                            if at.2 > g + 60.0 && !self.in_jump {
                                                self.in_jump = true;
                                                println!("[match] pawn rose {:.0} -> {:.0} (a jump)", g, at.2);
                                            }
                                        }
                                        if self.in_jump && (at.2 - before.2).abs() < 2.0 {
                                            self.in_jump = false;
                                        }
                                    }
                                }
                                self.pawn_at = Some(at);
                                // Season 1: walking ends the emote (it was playing on while the pawn walked off).
                                if let Some((montage, from, false)) = self.emote {
                                    let moved = ((at.0 - from.0).powi(2) + (at.1 - from.1).powi(2)).sqrt();
                                    if moved > 40.0 {
                                        self.emote = Some((montage, from, true));
                                        println!("[match] emote stopped by movement");
                                        let bunch = self.emote_bunch(montage, true);
                                        later.push(bunch);
                                    }
                                }
                            } else if matches!(field, 29 | 30 | 32 | 33) && self.move_parse_failures < 5 {
                                self.move_parse_failures += 1;
                                println!("[rpc] could not read the position from pawn field {field} ({} param bits): {}", params.len(), params.iter().map(|b| if *b { '1' } else { '0' }).collect::<String>());
                            }
                        }
                    }
                    // ServerAttemptAircraftJump (FortPlayerControllerAthena, field 240): leave the bus and skydive.
                    // Only inside the route's drop window (the real game refuses a jump before the bus is over the island).
                    if b.channel == 2 && field == Some(240) && self.stage == 1 && !self.jumped {
                        let flown = self.joined_at.map(|t| t.elapsed().as_secs_f32()).unwrap_or(0.0) - self.bus_started_at;
                        if flown >= self.route.drop_from {
                            later.extend(self.jump_from_bus("ServerAttemptAircraftJump"));
                            log.push_str("  -> jumped from the bus: pawn detached, skydiving\n");
                        } else {
                            println!("[bus] jump refused: {flown:.0} s into the flight, the drop opens at {:.0} s", self.route.drop_from);
                        }
                    }
                    // ServerLoadingScreenDropped (FortPlayerController, field 172): the client's loading screen is gone and the island is on
                    // screen, so the warmup starts now (see `Conn::ready_at`). The 1.8.1 client does not send it after a match load (the
                    // loading screen's world is the front end's by then), but it does send ServerSetClientHasFinishedLoading (191) in the
                    // same tick that it becomes ready and drops the loading screen, so that counts too.
                    if b.channel == 2 && matches!(field, Some(172) | Some(191)) && self.ready_at.is_none() {
                        self.mark_ready();
                    }
                    // Map markers: ServerPlaceMapCursor (FortPlayerControllerAthena field 245, CursorPos: an FVector_NetQuantize behind
                    // its "not default" bit) and ServerRemoveMapCursor (246, no parameters). The server keeps the marker in the
                    // PlayerState's MapIndicatorPos, which the HUD draws on the compass and the minimap (and teammates see).
                    if b.channel == 2 && matches!(field, Some(245) | Some(246)) {
                        let at = match rpc_call(&b.data, 252) {
                            Some((245, params)) => {
                                let mut r = BitCursor::new(&params);
                                match r.bit() {
                                    Some(true) => r.vector(1.0, 20).map(|v| (v.0, v.1)),
                                    _ => Some((0.0, 0.0)),
                                }
                            }
                            _ => Some((0.0, 0.0)),
                        };
                        if let Some(at) = at {
                            later.extend(self.set_map_marker(at));
                        }
                    }
                }
            }
            if b.channel != 0 || !b.reliable {
                continue;
            }
            // Reliable bunches are processed once, in order; a retransmission is only acknowledged.
            if b.sequence != (self.in_seq + 1) % MAX_CHSEQUENCE {
                continue;
            }
            self.in_seq = b.sequence;
            match data.first().copied() {
                Some(nmt::HELLO) => {
                    // IsLittleEndian u8, network version u32, then an encryption-token FString.
                    let version = data.get(2..6).map(|v| u32::from_le_bytes([v[0], v[1], v[2], v[3]]));
                    let detected = crate::match_family::from_hello_version(version);
                    if detected == crate::match_family::MatchFamily::Season1 {
                        self.family = crate::match_family::MatchFamily::Season1;
                    } else if self.family == crate::match_family::MatchFamily::Season1 {
                        // Hello is not 1.8.1's version: keep Winterfest if active-build said so, else modern.
                        let from_build = crate::match_family::from_env_or_active_build();
                        self.family = if from_build == crate::match_family::MatchFamily::Season1 {
                            detected
                        } else {
                            from_build
                        };
                    }
                    if std::env::var("RETRORA_GS_MAP").is_err() {
                        self.map = self.family.map().into();
                        self.game_mode = self.family.game_mode().into();
                    }
                    log.push_str(&format!(
                        "  NMT_Hello little_endian={:?} version={:?} family={}\n",
                        data.get(1),
                        version,
                        self.family.label()
                    ));
                    self.challenge = format!("{:08X}", 0x5EED_C0DEu32 ^ self.out_id);
                    let mut m = BitWriter::default();
                    m.byte(nmt::CHALLENGE);
                    m.fstring(&self.challenge);
                    replies.push(m.bytes_only());
                    log.push_str(&format!("  -> NMT_Challenge {}\n", self.challenge));
                }
                Some(nmt::LOGIN) => {
                    log.push_str("  NMT_Login\n");
                    // Who is joining: the login URL carries the services' access token as AuthTicket.
                    let url = String::from_utf8_lossy(&data).to_string();
                    if let Some(ticket) = url.split("AuthTicket=").nth(1).map(|t| t.split(['?', '\0']).next().unwrap_or("").to_string()) {
                        self.account = whois(&ticket, false);
                        self.admin = self.account.as_deref().map(is_admin_account).unwrap_or(false);
                        println!("[admin] player account {:?}, admin {}", self.account, self.admin);
                        if let Ok(mut st) = ADMIN_STATUS.lock() {
                            *st = (self.account.clone().unwrap_or_default(), self.admin, Vec::new(), false, String::new());
                        }
                    }
                    // Welcome: the map to load, the game mode, and an empty redirect.
                    let mut m = BitWriter::default();
                    m.byte(nmt::WELCOME);
                    m.fstring(&self.map);
                    m.fstring(&self.game_mode);
                    m.fstring("");
                    replies.push(m.bytes_only());
                    log.push_str(&format!("  -> NMT_Welcome {} {}\n", self.map, self.game_mode));
                }
                Some(nmt::JOIN) if !self.joined => {
                    self.joined = true;
                    self.joined_at = Some(std::time::Instant::now());
                    if !self.family.speaks_season1_replication() {
                        // Do not spawn 1.8.1 PlayerController/pawn layouts into a UE5 client.
                        println!(
                            "[match] {}: Join held without Season-1 actors (UE5 replication next). map={}",
                            self.family.label(),
                            self.map
                        );
                        log.push_str(&format!(
                            "  NMT_Join -> held for {} (no Season-1 PlayerController spawn; map {})\n",
                            self.family.label(),
                            self.map
                        ));
                        // `RETRORA_GS_UE5_JOIN=1` opens the controller's channel with no properties at all, which is the
                        // smallest thing a UE5 client can be told after Join: the channel exists, the class is the one it
                        // already knows, and nothing in the 1.8.1 property layouts is sent. It is an experiment, not a
                        // working match: the point is to see what the client says next in FortniteGame.log instead of
                        // guessing at UE5 layouts. Off by default, so the hold above stays the shipped behaviour.
                        if self.family == crate::match_family::MatchFamily::Winterfest28
                            && std::env::var("RETRORA_EMBEDDED_OFFLINE").as_deref() == Ok("1")
                            && std::env::var("RETRORA_GS_UE5_JOIN").as_deref() == Ok("1")
                        {
                            let seq = self.next_seq(2);
                            later.push(actor_bunch(seq, 2, 2, &PLAYER_CONTROLLER, Some(0), &[]));
                            println!("[match] {}: Join opened channel 2 (PlayerController, no properties)", self.family.label());
                            log.push_str("  NMT_Join -> channel 2 opened with no properties (RETRORA_GS_UE5_JOIN)\n");
                        }
                        continue;
                    }
                    // Channel 1 is the client's own voice channel, so actors start at 2. Dynamic guids are even.
                    // The inventory actor first (so the controller's WorldInventory, replication handle 36 in the 1.8.1
                    // PlayerController layout, refers to an actor the client already has), then the controller.
                    let seq = self.next_seq(6);
                    let mut owner = BitWriter::default();
                    packed(&mut owner, 2);
                    later.push(actor_bunch(seq, 6, 10, &INVENTORY, None, &[(5, owner)]));
                    let seq = self.next_seq(7);
                    let mut owner = BitWriter::default();
                    packed(&mut owner, 2);
                    later.push(actor_bunch(seq, 7, 12, &QUICK_BARS, None, &[(5, owner)]));
                    // The primary quick bar's slots (QuickBars handle 19): the pickaxe in the first of six.
                    if std::env::var("RETRORA_GS_NO_ITEMS").is_err() {
                        let seq = self.next_seq(7);
                        let mut slots: Vec<Option<[u32; 4]>> = vec![Some([1, 2, 3, 4]), None, None, None, None, None];
                        if starter_rifle() {
                            slots[1] = Some(RIFLE_GUID);
                        }
                        later.push(update_bunch(seq, 7, &[(19, quickbar_slots(&slots))]));
                    }
                    // The pickaxe in the inventory (FortInventory field 11, `Inventory`, a fast array; the cache's highest index is 14).
                    if std::env::var("RETRORA_GS_NO_ITEMS").is_err() {
                        let seq = self.next_seq(6);
                        let entry = item_entry(&PICKAXE, 1, [1, 2, 3, 4], 10);
                        if starter_rifle() {
                            let rifle = item_entry_loaded(&RIFLE_ITEM, 1, RIFLE_GUID, 10, 30);
                            let ammo = item_entry(&RIFLE_AMMO, 240, [21, 22, 23, 24], 10);
                            later.push(custom_delta_bunch(seq, 6, &[&PICKAXE, &RIFLE_ITEM, &RIFLE_AMMO], 11, 14, &fast_array_adds(1, &[(1, entry), (2, rifle), (3, ammo)])));
                        } else {
                            later.push(custom_delta_bunch(seq, 6, &[&PICKAXE], 11, 14, &fast_array_adds(1, &[(1, entry)])));
                        }
                        // The building pieces: the whole inventory again with them in it, and the secondary quick bar (QuickBars
                        // handle 24) holding wall, floor, stairs and roof in its first four slots (F1-F4), the trap slots empty.
                        if building() {
                            later.push(self.inventory_bunch());
                            let seq = self.next_seq(7);
                            let slots: Vec<Option<[u32; 4]>> = (0..4).map(|k| Some(build_item_guid(k))).chain([None, None]).collect();
                            later.push(update_bunch(seq, 7, &[(24, quickbar_slots(&slots))]));
                        }
                    }
                    // PlayerController layout handles, ascending: Pawn 16, PlayerState 17, QuickBars 33, WorldInventory 36.
                    let mut pawn = BitWriter::default();
                    packed(&mut pawn, 8);
                    let mut player_state = BitWriter::default();
                    packed(&mut player_state, 6);
                    let mut quick_bars = BitWriter::default();
                    packed(&mut quick_bars, 12);
                    let mut world_inventory = BitWriter::default();
                    packed(&mut world_inventory, 10);
                    let seq = self.next_seq(2);
                    // The controller's roles (RemoteRole 4, Role 13, from the server's side: the client swaps them, as for the pawn), so the client's
                    // controller is the AutonomousProxy. Left at the class default it was a SimulatedProxy, IsLocalController() was false, and the
                    // client skipped what only a local controller sets up (its IndicatorManager: no minimap indicator). `RETRORA_GS_PC_ROLES=0` off.
                    let pc_roles = std::env::var("RETRORA_GS_PC_ROLES").as_deref() != Ok("0");
                    let mut pc_props = vec![(16, pawn), (17, player_state), (22, flag(true)), (23, flag(true)), (33, quick_bars), (36, world_inventory), (54, int32(5))];
                    if pc_roles {
                        pc_props.insert(0, (13, role_byte(3)));
                        pc_props.insert(0, (4, role_byte(2)));
                    }
                    later.push(actor_bunch(seq, 2, 2, &PLAYER_CONTROLLER, Some(0), &pc_props));
                    // ClientSetHUD(FortUIPvP) (PlayerController field 48), as the real server's login does. `RETRORA_GS_NO_HUD=1` off.
                    if std::env::var("RETRORA_GS_NO_HUD").is_err() {
                        let mut hud = BitWriter::default();
                        hud.bit(true);
                        packed(&mut hud, FORT_UI_PVP.guid);
                        let seq = self.next_seq(2);
                        later.push(rpc_bunch_assets(seq, 2, &[&FORT_UI_PVP], 48, 252, &hud));
                    }
                    // The inventory and quick bars were opened before the controller that owns them, so their Owner (handle 5) named a guid the
                    // client did not know yet. Sent again now: without an owner the client drops every quick-bar call it makes ("No owning
                    // connection for actor FortQuickBars_0. Function EnableSlot will not be processed"), which is what kept weapon switching dead.
                    for ch in [6u32, 7] {
                        let seq = self.next_seq(ch);
                        later.push(update_bunch(seq, ch, &[(5, obj_ref(2))]));
                    }
                    let seq = self.next_seq(3);
                    // GameState layout: bReplicatedHasBegunPlay 18, ReplicatedWorldTimeSeconds 19, MatchState 20.
                    let mut match_state = BitWriter::default();
                    match_state.bit(false); // not a hard-coded engine name
                    match_state.fstring("InProgress");
                    match_state.bits(0, 32); // name number
                    // The time-of-day manager (GameState handle 34): without one the world renders black.
                    let mut tod_ref = BitWriter::default();
                    packed(&mut tod_ref, 14);
                    // GamePhase (handle 99, a byte): `RETRORA_GS_PHASE` picks the value while the loading screen's condition is found.
                    let mut game_phase = BitWriter::default();
                    // An enum byte property is `SerializeInt(value, max)`: three bits for the phase enum, not a byte.
                    game_phase.bits(std::env::var("RETRORA_GS_PHASE").ok().and_then(|v| v.parse().ok()).unwrap_or(2), 3);
                    let mut gs_props = simulated_roles();
                    gs_props.extend([(18, flag(true)), (19, float(120.0)), (20, match_state), (34, tod_ref), (99, game_phase)]);
                    // FortGameStateZone's bAllowBuildingAtLayoutRequirements 69 / bAllowBuildingWithoutLayoutRequirements 70: both
                    // false by default, and then the client shows no build preview and never asks to place a piece.
                    if building() {
                        gs_props.extend([(69, flag(true)), (70, flag(true))]);
                    }
                    gs_props.sort_by_key(|p| p.0);
                    // Bisecting a replication error: `RETRORA_GS_SKIP=19,20` leaves those handles out.
                    if let Ok(skip) = std::env::var("RETRORA_GS_SKIP") {
                        let skip: Vec<u32> = skip.split(',').filter_map(|s| s.trim().parse().ok()).collect();
                        gs_props.retain(|(h, _)| !skip.contains(h));
                    }
                    later.push(actor_bunch(seq, 3, 4, &GAME_STATE, None, &gs_props));
                    let seq = self.next_seq(4);
                    // PlayerState layout: PlayerName 18, bHasFinishedLoading 29, bHasStartedPlaying 30.
                    let mut name = BitWriter::default();
                    name.fstring("HitBoyXx23");
                    // PlayerState.UniqueId (handle 26, an FUniqueNetIdRepl): the client looks a player's hero up in the GameState's registered
                    // players by this id; with none, `GetOrInitializeHero called with invalid player info`. The wire format is tried by
                    // `RETRORA_GS_UID` (1 = flags + type hash + string, 2 = type hash + string, 3 = string only, 0 = not sent).
                    let mut ps_props: Vec<(u32, BitWriter)> = vec![(18, name), (29, flag(true)), (30, flag(true))];
                    // Owner (Actor handle 5) = the PlayerController: the ability system finds its controller up the PlayerState's owner
                    // chain (FGameplayAbilityActorInfo::InitFromActor). Without it the client took the player as not locally controlled
                    // and refused every locally predicted ability ("Can't activate LocalOnly or LocalPredicted ability ...Sprint when not
                    // local"): no jump, no sprint, no pickaxe swing. `RETRORA_GS_PS_OWNER=0` leaves it out.
                    if std::env::var("RETRORA_GS_PS_OWNER").as_deref() != Ok("0") {
                        ps_props.push((5, obj_ref(2)));
                        ps_props.sort_by_key(|p| p.0);
                    }
                    if athena_player_state() {
                        ps_props.push((PS_TEAM_INDEX, team_value(PLAYER_TEAM)));
                    }
                    if let Some(uid) = unique_net_id(std::env::var("RETRORA_GS_UID").ok().and_then(|v| v.parse().ok()).unwrap_or(11), ACCOUNT_ID) {
                        ps_props.push((26, uid));
                        ps_props.sort_by_key(|p| p.0);
                    }
                    // Health, max health, shield, max shield (`RETRORA_GS_HEALTHSET`'s 1st, 3rd, 5th and 7th numbers, for test runs).
                    let hp = |k: usize| {
                        let default = [100.0, 100.0, 0.0, 100.0][k];
                        std::env::var("RETRORA_GS_HEALTHSET").ok().and_then(|s| s.split(',').nth(k * 2).and_then(|x| x.trim().parse::<f32>().ok())).unwrap_or(default)
                    };
                    // PlayerState health (CurrentHealth 203, MaxHealth 204, CurrentShield 205, MaxShield 206): what the Battle Royale HUD shows
                    // while GamePhase is Warmup. Without them the starter island's bars read 0 | 0; from the bus on the HUD reads the HealthSet
                    // below instead (a real run with the two set apart showed the island's shield from these and the skydive's from the
                    // HealthSet). Kept equal to the HealthSet (`Conn::health_bunches`). `RETRORA_GS_PS_HP=0` leaves them out.
                    if std::env::var("RETRORA_GS_PS_HP").as_deref() != Ok("0") {
                        ps_props.extend([(203, float(hp(0))), (204, float(hp(1))), (205, float(hp(2))), (206, float(hp(3)))]);
                        ps_props.sort_by_key(|p| p.0);
                    }
                    later.push(actor_bunch(seq, 4, 6, player_state_arch(), None, &ps_props));
                    // Health and shield: the PlayerState's own `HealthSet` (FortRegenHealthSet) holds them as FGameplayAttributeData (BaseValue, CurrentValue),
                    // each attribute takes six handles in the client's layout (read from the helper's dump): attribute i has BaseValue 6i+1 and CurrentValue 6i+2 (Health 1-2, MaxHealth 7-8, CurrentShield 13-14, Shield 19-20). `RETRORA_GS_NO_HP=1` turns it off.
                    if std::env::var("RETRORA_GS_NO_HP").as_deref() != Ok("1") {
                        let seq = self.next_seq(4);
                        let props: Vec<(u32, BitWriter)> = (0..8u32).map(|i| (6 * (i / 2) + 1 + i % 2, float(hp(i as usize / 2)))).collect();
                        later.push(subobject_bunch(seq, 4, 101, 6, "HealthSet", &props));
                    }
                    // `RETRORA_GS_ASC=1`: the PlayerState's `AbilitySystemComponent` with no properties, so the client dumps its layout (helper log).
                    if ability_system() {
                        let seq = self.next_seq(4);
                        // Handles from the client's RepLayout dump: bReplicates 1, bIsActive 2, SpawnedAttributes 4 (an array of objects), OwnerActor 16, AvatarActor 17.
                        let obj = |guid: u32| { let mut w = BitWriter::default(); packed(&mut w, guid); w };
                        let mut attrs = BitWriter::default();
                        attrs.bits(1, 16);
                        packed(&mut attrs, 1);
                        packed(&mut attrs, 101);
                        packed(&mut attrs, 0);
                        let which: Vec<u32> = std::env::var("RETRORA_GS_ASC_PROPS").unwrap_or_else(|_| "1,2,16,17".into()).split(',').filter_map(|x| x.trim().parse().ok()).collect();
                        let mut all = vec![(1u32, flag(true)), (2, flag(true)), (4, attrs), (16, obj(6)), (17, obj(8))];
                        all.retain(|(h, _)| which.contains(h));
                        let props = all;
                        later.push(subobject_bunch(seq, 4, 103, 6, "AbilitySystemComponent", &props));
                        // The abilities (ActivatableAbilities: field 3 of the FortAbilitySystemComponent net cache, whose highest index is 51).
                        if std::env::var("RETRORA_GS_ABILITIES").as_deref() != Ok("0") {
                            // The pickaxe's melee ability instance (always), then the rifle's: instances come before the specs naming them.
                            if let Some(pick) = pickaxe_def() {
                                let seq = self.next_seq(4);
                                later.push(dynamic_subobject_bunch(seq, 4, PICKAXE_ABILITY_INSTANCE, pick.fire_class));
                            }
                            // The rifle ability's live instance comes first (lower sequence), so it exists when the spec names it.
                            if starter_rifle() {
                                let seq = self.next_seq(4);
                                later.push(dynamic_subobject_bunch(seq, 4, RIFLE_ABILITY_INSTANCE, &RIFLE_FIRE_ABILITY_CLASS));
                                if std::env::var("RETRORA_GS_NO_RELOAD").is_err() {
                                    let seq = self.next_seq(4);
                                    later.push(dynamic_subobject_bunch(seq, 4, RELOAD_ABILITY_INSTANCE, &RELOAD_ABILITY_CLASS));
                                }
                            }
                            let seq = self.next_seq(4);
                            let mut entries: Vec<(i32, BitWriter)> = ABILITIES.iter().enumerate().map(|(i, a)| (i as i32 + 1, ability_spec(i as i32 + 1, a))).collect();
                            let mut refs: Vec<&Asset> = ABILITIES.iter().collect();
                            if let Some(pick) = pickaxe_def() {
                                entries.push((PICKAXE_ABILITY_HANDLE, ability_spec_full(PICKAXE_ABILITY_HANDLE, pick.fire_cdo, PICKAXE_ACTOR, &[PICKAXE_ABILITY_INSTANCE])));
                                refs.push(pick.fire_cdo);
                            }
                            if starter_rifle() {
                                // The rifle's fire ability, under the handle its weapon actor names (PrimaryAbilitySpecHandle).
                                entries.push((RIFLE_ABILITY_HANDLE, ability_spec_full(RIFLE_ABILITY_HANDLE, &RIFLE_FIRE_ABILITY, RIFLE_ACTOR, &[RIFLE_ABILITY_INSTANCE])));
                                refs.push(&RIFLE_FIRE_ABILITY);
                                if std::env::var("RETRORA_GS_NO_RELOAD").is_err() {
                                    entries.push((RIFLE_RELOAD_HANDLE, ability_spec_full(RIFLE_RELOAD_HANDLE, &RELOAD_ABILITY, RIFLE_ACTOR, &[RELOAD_ABILITY_INSTANCE])));
                                    refs.push(&RELOAD_ABILITY);
                                }
                            }
                            later.push(subobject_custom_delta_bunch(seq, 4, 103, 6, "AbilitySystemComponent", &refs, 3, 51, &fast_array_adds(1, &entries)));
                        }
                    }
                    let seq = self.next_seq(self.pawn_ch);
                    // Pawn layout: PlayerState 16, Controller 18.
                    let mut pawn_state = BitWriter::default();
                    packed(&mut pawn_state, 6);
                    let mut pawn_controller = BitWriter::default();
                    packed(&mut pawn_controller, 2);
                    // The roles are sent from the server's point of view and the client swaps them: the server's Role is Authority (3)
                    // and its RemoteRole AutonomousProxy (2), so the client ends up as the autonomous proxy. Sent the other way round
                    // (`RETRORA_GS_ROLE=swap`) the client believes it is the authority over its own pawn, which is what made the
                    // skydive code crash.
                    let (pawn_role, pawn_remote_role) = if std::env::var("RETRORA_GS_ROLE").as_deref() == Ok("swap") { (2, 3) } else { (3, 2) };
                    later.push(actor_bunch_at(seq, 5, 8, &PAWN, None, &[(4, role_byte(pawn_remote_role)), (13, role_byte(pawn_role)), (16, pawn_state), (18, pawn_controller)], Some(spawn_point())));
                    let seq = self.next_seq(8);
                    // Must-be-mapped: a client that came straight from the sign-in screen has not loaded the time-of-day class yet,
                    // and without it the world is dark.
                    later.push(actor_bunch_loaded(seq, 8, 14, &TIME_OF_DAY, &[]));
                    let worn = outfit(self.account.as_deref());
                    // What the player wears and carries (Pawn: Glider 90, Pickaxe 91, Character 92), so the pawn is drawn as a
                    // character rather than a bare ghost.
                    {
                        let seq = self.next_seq(self.pawn_ch);
                        let r = |a: &Asset| {
                            let mut w = BitWriter::default();
                            packed(&mut w, a.guid);
                            w
                        };
                        let glider = equipped_glider(self.account.as_deref());
                        let pickaxe = equipped_pickaxe(self.account.as_deref());
                        later.push(update_bunch_assets(seq, self.pawn_ch, &[&glider, &pickaxe, &worn.0], &[(90, r(&glider)), (91, r(&pickaxe)), (92, r(&worn.0))]));
                    }
                    // The character's parts on the PlayerState (CharacterParts 45-50: head, body, ...).
                    {
                        let seq = self.next_seq(4);
                        let r = |a: &Asset| {
                            let mut w = BitWriter::default();
                            packed(&mut w, a.guid);
                            w
                        };
                        let assets: Vec<&Asset> = worn.1.iter().collect();
                        // CharacterParts are PlayerState handles 45-50 (one per part slot).
                        let props: Vec<(u32, BitWriter)> = worn.1.iter().enumerate().map(|(i, a)| (45 + i as u32, r(a))).collect();
                        let mut assets = assets;
                        let mut props = props;
                        if std::env::var("RETRORA_GS_NO_HERO").is_err() {
                            // PlayerState HeroType (38): the hero the player is, so the client can build its hero and abilities.
                            assets.push(&worn.2);
                            let mut h = BitWriter::default();
                            packed(&mut h, worn.2.guid);
                            props.push((38, h));
                            props.sort_by_key(|p| p.0);
                        }
                        later.push(update_bunch_assets(seq, 4, &assets, &props));
                    }
                    // The team: an AFortTeamInfoAthena (channel 11, guid 20) the PlayerState's PlayerTeam (handle 59) points at.
                    if std::env::var("RETRORA_GS_NO_TEAM").is_err() {
                        let seq = self.next_seq(11);
                        // Team handle 16 (EFortTeam: HumanPvP_Team1 = 2, four bits).
                        let mut team = BitWriter::default();
                        team.bits(2, 7); // EFortTeam is a seven-bit byte in this layout
                        later.push(actor_bunch(seq, 11, 20, &TEAM_INFO, None, &[(16, team)]));
                        // PlayerState.PlayerTeam (handle 59) points at it.
                        let seq = self.next_seq(4);
                        let mut team_ref = BitWriter::default();
                        packed(&mut team_ref, 20);
                        later.push(update_bunch(seq, 4, &[(59, team_ref)]));
                    }
                    // The pickaxe as a weapon actor, owned by the pawn (channel 10, guid 18).
                    if std::env::var("RETRORA_GS_NO_ITEMS").is_err() {
                        let seq = self.next_seq(10);
                        let mut owner = BitWriter::default();
                        packed(&mut owner, 8);
                        // Owner and Instigator (5, 15): a weapon reaches its abilities through its Instigator.
                        later.push(actor_bunch(seq, 10, 18, &PICKAXE_WEAPON, None, &[(5, owner), (15, obj_ref(8))]));
                        // In the hand from the start, as in the real game. Before, it only appeared once the player pressed 1 (the
                        // owner, 2026-10-30): the actor was opened with no weapon data and the pawn had no CurrentWeapon.
                        if !starter_rifle() && std::env::var("RETRORA_GS_PICKAXE_ON_1").as_deref() != Ok("1") {
                            later.extend(self.pickaxe_in_hand());
                        }
                        if starter_rifle() {
                            let seq = self.next_seq(RIFLE_CHANNEL);
                            later.push(actor_bunch_loaded(seq, RIFLE_CHANNEL, RIFLE_ACTOR, &RIFLE_WEAPON, &[(5, obj_ref(8)), (15, obj_ref(8))]));
                        }
                    }
                    // The battle bus (experiment, `RETRORA_GS_BUS=1`): spawned high over the island.
                    if std::env::var("RETRORA_GS_NO_BUS").is_err() {
                        let seq = self.next_seq(9);
                        // Facing the route: the client flies the aircraft along FlightStartRotation but never turns it, so spawned with
                        // no rotation it always faced +X and flew sideways or backwards on most routes.
                        later.push(actor_bunch_spawned(seq, 9, 16, &AIRCRAFT, None, &simulated_roles(), Some(self.route.start), Some(self.route.yaw), &[]));
                        self.bus_spawned = true;
                    }
                    // ClientRestart(NewPawn): PlayerController field 39 of 252.
                    let mut params = BitWriter::default();
                    params.bit(true); // each RPC parameter is preceded by a "not the default value" bit
                    packed(&mut params, 8);
                    let seq = self.next_seq(2);
                    later.push(rpc_bunch(seq, 2, 39, 252, &params));
                    // ClientOnPawnSpawned (FortPlayerControllerZone, field 219): the loading screen waits for it.
                    let seq = self.next_seq(2);
                    later.push(rpc_bunch(seq, 2, 219, 252, &BitWriter::default()));
                    log.push_str("  NMT_Join -> PlayerController, GameState, PlayerState, Pawn, ClientRestart, ClientOnPawnSpawned\n");
                }
                Some(other) => log.push_str(&format!("  control message type {other} (not handled yet)\n")),
                None => {}
            }
        }
        let mut packets = resent;
        packets.extend(self.send(&replies, extra));
        for bunch in later {
            packets.extend(self.send(&[], vec![bunch]));
        }
        (packets, log)
    }
}

// ---------------------------------------------------------------- bots in the match

/// Where bots' channels and NetGUIDs start: far above the fixed ones the player's own actors use (channels 2-13, guids up to 207).
const BOT_PS_CHANNEL: u32 = 100;
const BOT_PAWN_CHANNEL: u32 = 300;
/// Dynamic (actor) NetGUIDs are even, static (asset) ones odd.
const BOT_GUID: u32 = 2000;
const BOT_ASSET_GUID: u32 = 3001;
/// Bots this close to the player are updated every tick; farther ones once a second.
const BOT_NEAR: f32 = 20_000.0;
/// A bot's pawn channel opens when it comes this close to the player, and stays open until it dies.
const BOT_RELEVANT: f32 = 25_000.0;
/// A pawn's origin is the middle of its capsule, this far above the ground it stands on.
const CAPSULE_HALF_HEIGHT: f32 = 90.0;
/// Bot updates are packed several to a packet, well under the client's 1024-byte limit.
const BATCH_BITS: usize = 6_000;
/// The player's name in the match (the PlayerState sent at the join).
const PLAYER_NAME: &str = "HitBoyXx23";

/// One outfit a bot can wear: the character item, its hero, and the meshes the PlayerState names.
struct BotOutfit {
    character: Asset,
    hero: Option<Asset>,
    parts: Vec<Asset>,
}

/// The outfits bots wear (see the note in [`bot_outfit_table`]'s caller below).
fn bot_outfits() -> Vec<BotOutfit> {
    // Bots wear the eight default recruits (CID_001-008 `_Default`, the game's own stock outfits, whose parts every 1.8.1 install has), as
    // players without a skin look in the real game: they all wore the one Recruit before, so every bot looked the same. Other outfits'
    // meshes were never loaded by the client and those bots were invisible (seen live). `RETRORA_GS_BOT_OUTFIT=all` gives them every
    // outfit, `=recruit` the one Recruit.
    let recruit = || vec![BotOutfit { character: CHARACTER, hero: Some(HERO), parts: vec![HEAD_PART, BODY_PART] }];
    let choice = std::env::var("RETRORA_GS_BOT_OUTFIT").unwrap_or_default();
    if choice == "recruit" {
        return recruit();
    }
    let table = bot_outfit_table();
    let chosen: Vec<BotOutfit> = if choice == "all" { table } else { table.into_iter().filter(|o| o.character.name.ends_with("_Default")).collect() };
    if chosen.is_empty() { recruit() } else { chosen }
}

/// Every outfit in `data/skin-parts-1.8.1.json` whose parts are known, each asset with its own static NetGUID.
fn bot_outfit_table() -> Vec<BotOutfit> {
    const TABLE: &str = include_str!("../../data/skin-parts-1.8.1.json");
    let leak = |s: String| -> &'static str { Box::leak(s.into_boxed_str()) };
    let table: serde_json::Value = serde_json::from_str(TABLE).unwrap_or(serde_json::Value::Null);
    let mut next = BOT_ASSET_GUID;
    let mut asset = |pkg: &str| {
        let name = pkg.rsplit('/').next().unwrap_or(pkg).to_string();
        let a = Asset { pkg_guid: next, pkg: leak(pkg.to_string()), guid: next + 2, name: leak(name) };
        next += 4;
        a
    };
    let mut out = Vec::new();
    if let Some(map) = table.as_object() {
        let mut ids: Vec<&String> = map.keys().collect();
        ids.sort();
        for id in ids {
            let entry = &map[id];
            let Some(parts) = entry["parts"].as_array().filter(|p| !p.is_empty()) else { continue };
            let character = asset(&format!("/Game/Athena/Items/Cosmetics/Characters/{id}"));
            let hero = entry["hero"].as_str().map(&mut asset);
            let mut paths = parts.iter().filter_map(|part| part.as_str()).collect::<Vec<_>>();
            paths.sort_by_key(|part| if part.contains("/Heads/") { 0 } else if part.contains("/Bodies/") { 1 } else { 2 });
            let parts = paths.into_iter().map(&mut asset).collect();
            out.push(BotOutfit { character, hero, parts });
        }
    }
    out
}

/// The ground bots walk on: the baked height map, or a flat square for testing (`RETRORA_GS_FLAT_GROUND=z[,cx,cy,half]`).
pub(crate) fn bot_ground() -> Result<Box<dyn super::bots::Ground + Send>, String> {
    bot_ground_for("1.8.1")
}

/// The ground bots walk on for `build` (`"1.8.1"` Athena or `"28.01"` Helios).
pub(crate) fn bot_ground_for(build: &str) -> Result<Box<dyn super::bots::Ground + Send>, String> {
    Ok(match std::env::var("RETRORA_GS_FLAT_GROUND").ok().and_then(|v| super::heightmap::FlatGround::parse(&v)) {
        Some(flat) => Box::new(flat),
        None => Box::new(super::heightmap::HeightMap::load(build)?),
    })
}

/// `RETRORA_GS_BOTS_NEAR=x,y,r`: where test runs make the bots drop (only their first landing spot; the storm and later walks use the island).
fn bots_near() -> Option<((f32, f32), f32)> {
    let v: Vec<f32> = std::env::var("RETRORA_GS_BOTS_NEAR").ok()?.split(',').filter_map(|p| p.trim().parse().ok()).collect();
    match v[..] {
        [x, y, r] => Some(((x, y), r)),
        _ => None,
    }
}

/// The ground, with bots' landing spots kept within `radius` of `center` (`RETRORA_GS_BOTS_NEAR=x,y,r`, for test runs that need
/// bots where the player is).
/// The bots' ground with the player's built pieces in it: a line of sight that crosses a standing piece is blocked. Each piece is a
/// box in its own frame (the pivot and yaw the client placed it with), as the 1.8.1 meshes are laid out (`webport/src/build_geometry.rs`):
/// a wall 512 wide on its pivot and 384 high, a floor 512 deep from its edge, a stair or roof over the same cell (a stair as the
/// whole box, which errs on the side of cover). Edited windows and doors are not cut out.
struct BuiltCover<'a> {
    inner: &'a dyn super::bots::Ground,
    pieces: &'a [Placed],
}

impl BuiltCover<'_> {
    fn blocked(&self, from: super::bots::Vec3, to: super::bots::Vec3) -> bool {
        self.blocked_matching(from, to, |_| true)
    }

    fn blocked_matching(&self, from: super::bots::Vec3, to: super::bots::Vec3, keep: impl Fn(&str) -> bool) -> bool {
        const HALF: f32 = 256.0;
        self.pieces.iter().filter(|p| p.health > 0.0 && keep(p.piece.class.name)).any(|p| {
            let name = p.piece.class.name;
            let (low, high) = if name.contains("Floor") {
                ([-HALF, 0.0, -10.0], [HALF, 512.0, 25.0])
            } else if name.contains("Stair") {
                ([-HALF, 0.0, 0.0], [HALF, 512.0, 384.0])
            } else if name.contains("Roof") {
                ([-HALF, 0.0, 0.0], [HALF, 512.0, 180.0])
            } else {
                ([-HALF, -15.0, 0.0], [HALF, 15.0, 384.0])
            };
            let (s, c) = p.yaw.to_radians().sin_cos();
            let local = |q: super::bots::Vec3| {
                let d = (q.0 - p.at.0, q.1 - p.at.1, q.2 - p.at.2);
                [d.0 * c + d.1 * s, -d.0 * s + d.1 * c, d.2]
            };
            let (a, b) = (local(from), local(to));
            // The segment's middle (the ends are the eyes of whoever looks, and may stand on or against a piece).
            let (mut enter, mut leave) = (0.02f32, 0.98f32);
            for axis in 0..3 {
                let d = b[axis] - a[axis];
                if d.abs() < 1e-6 {
                    if a[axis] < low[axis] || a[axis] > high[axis] {
                        return false;
                    }
                } else {
                    let (t0, t1) = ((low[axis] - a[axis]) / d, (high[axis] - a[axis]) / d);
                    enter = enter.max(t0.min(t1));
                    leave = leave.min(t0.max(t1));
                    if enter > leave {
                        return false;
                    }
                }
            }
            true
        })
    }
}

impl super::bots::Ground for BuiltCover<'_> {
    fn ground_z(&self, x: f32, y: f32) -> Option<f32> {
        self.inner.ground_z(x, y)
    }
    fn line_of_sight(&self, from: super::bots::Vec3, to: super::bots::Vec3) -> bool {
        self.inner.line_of_sight(from, to) && !self.blocked(from, to)
    }
    fn random_land(&self, rng: &mut super::bots::Rng) -> (f32, f32) {
        self.inner.random_land(rng)
    }
    fn walkable_z(&self, x: f32, y: f32, from_z: f32) -> Option<f32> {
        self.inner.walkable_z(x, y, from_z)
    }
    fn can_walk(&self, from: super::bots::Vec3, to: super::bots::Vec3) -> bool {
        let wall_only = |name: &str| !name.contains("Floor") && !name.contains("Stair") && !name.contains("Roof");
        self.inner.can_walk(from, to)
            && !self.blocked_matching(super::bots::eye(from), super::bots::eye(to), wall_only)
    }
}

struct NearGround<'a> {
    inner: &'a dyn super::bots::Ground,
    center: (f32, f32),
    radius: f32,
}

impl super::bots::Ground for NearGround<'_> {
    fn ground_z(&self, x: f32, y: f32) -> Option<f32> {
        self.inner.ground_z(x, y)
    }
    fn line_of_sight(&self, from: super::bots::Vec3, to: super::bots::Vec3) -> bool {
        self.inner.line_of_sight(from, to)
    }
    fn random_land(&self, rng: &mut super::bots::Rng) -> (f32, f32) {
        for _ in 0..50 {
            let a = rng.range(0.0, std::f32::consts::TAU);
            let r = self.radius * rng.unit().sqrt();
            let p = (self.center.0 + a.cos() * r, self.center.1 + a.sin() * r);
            if self.inner.ground_z(p.0, p.1).is_some() {
                return p;
            }
        }
        self.center
    }
}

/// An object reference property or parameter: the object's NetGUID.
fn obj_ref(guid: u32) -> BitWriter {
    let mut w = BitWriter::default();
    packed(&mut w, guid);
    w
}

/// A 32-bit integer property value.
fn int32(v: i32) -> BitWriter {
    let mut w = BitWriter::default();
    w.bits(v as u32 as u64, 32);
    w
}

/// An `FString` property value.
fn string_value(text: &str) -> BitWriter {
    let mut w = BitWriter::default();
    w.fstring(text);
    w
}

/// `ClientOnPawnDied(FFortPlayerDeathReport)` (PlayerController field 217) parameters, from the 1.8.1 client's function dump: the
/// parameter's "not default" bit, then the struct's members in order: ServerTimeForRespawn, ServerTimeForResurrect, LethalDamage
/// (floats), KillerPlayerState, KillerPawn, DamageCauser (object guids, 0 = none), bDroppedBackpack, bNotifyUI (bits), Tags (a gameplay
/// tag container: its "empty" bit).
fn death_report_params(killer_state: u32, killer_pawn: u32, damage: f32) -> BitWriter {
    let mut w = BitWriter::default();
    w.bit(true);
    for f in [0.0f32, 0.0, damage] {
        w.bits(f.to_bits() as u64, 32);
    }
    packed(&mut w, killer_state);
    packed(&mut w, killer_pawn);
    packed(&mut w, 0);
    w.bit(false); // bDroppedBackpack
    w.bit(true); // bNotifyUI
    w.bit(true); // Tags: empty
    w
}

/// `EFortPvPGameResult` (Win, Loss, Draw; MAX 3, so 2 bits on the wire).
#[derive(Clone, Copy, Debug, PartialEq)]
enum GameResult {
    Win = 0,
    Loss = 1,
}

/// `ClientShowGameOverWidget(GameResult)` (PlayerController field 228) parameters: an RPC parameter equal to its default (Win = 0) is
/// only a clear bit; otherwise a set bit and the enum in 2 bits.
/// Athena PlayerState handles (FortPlayerStateAthena, read from the client's RepLayout, 2026-10-09): TeamIndex 212 (EFortTeam, 104
/// values, so 7 bits), Place 213, KillScore 214. GameState WinningTeam 96 (int32).
const PS_TEAM_INDEX: u32 = 212;
/// MapIndicatorPos (an FVector2D, one handle): DownScore 215 comes between KillScore and it.
const PS_MAP_INDICATOR_POS: u32 = 216;
const PS_PLACE: u32 = 213;
const PS_KILL_SCORE: u32 = 214;
const GS_WINNING_TEAM: u32 = 96;
/// The player's team (EFortTeam::HumanPvP_Team2); bot n is on team 4 + n, so everyone plays solo.
const PLAYER_TEAM: u32 = 3;

/// An EFortTeam value (7 bits).
fn team_value(team: u32) -> BitWriter {
    let mut w = BitWriter::default();
    w.bits(team.min(103) as u64, 7);
    w
}

/// An EFortResourceType value (wood 0, stone 1, metal 2). The enum's wire width is not confirmed against a live RepLayout trace, so
/// it is sent only when RETRORA_GS_PIECE_RESOURCE is set, with RETRORA_GS_RESOURCE_BITS bits (default 3).
fn resource_type_value(material: usize) -> BitWriter {
    let mut w = BitWriter::default();
    let width = std::env::var("RETRORA_GS_RESOURCE_BITS").ok().and_then(|s| s.parse::<usize>().ok()).unwrap_or(3).clamp(1, 8);
    w.bits(material.min(2) as u64, width);
    w
}

/// A placed piece's own replicated properties on top of the watched-actor roles (BuildingSMActor handles, from the client's
/// RepLayout): bPlayerPlaced 27 so the client treats it as a build, the owning Team 35 so the player can edit and pass through it,
/// bMirrored 43, EditingPlayer 50 (none). ResourceType 42 is opt-in (its enum width is unverified). Handles stay ascending for the
/// actor bunch's property block; RETRORA_GS_NO_PIECE_PROPS reverts to roles only.
fn piece_props(p: &Placed) -> Vec<(u32, BitWriter)> {
    let mut props = simulated_roles();
    if std::env::var("RETRORA_GS_NO_PIECE_PROPS").is_ok() {
        return props;
    }
    // bCanBeDamaged (14). Without it a piece kept its class default and the pickaxe's melee trace never counted it: the owner's
    // swings at their own walls reached the server with zero hits, while the map's props (bCanBeDamaged from their level) broke
    // as they should (2026-10-30). `RETRORA_GS_NO_PIECE_DAMAGEABLE=1` leaves it out.
    if std::env::var("RETRORA_GS_NO_PIECE_DAMAGEABLE").as_deref() != Ok("1") {
        props.push((14, flag(true)));
    }
    props.push((27, flag(true))); // bPlayerPlaced
    props.push((35, team_value(PLAYER_TEAM)));
    if std::env::var("RETRORA_GS_PIECE_RESOURCE").is_ok() {
        props.push((42, resource_type_value(p.piece.material)));
    }
    props.push((43, flag(p.mirrored)));
    props.push((50, obj_ref(0)));
    props.sort_by_key(|k| k.0);
    props
}

/// Whether the PlayerStates are the Athena class (which has TeamIndex / Place / KillScore).
fn athena_player_state() -> bool {
    std::env::var("RETRORA_GS_PS_ZONE").as_deref() != Ok("1")
}

fn game_over_params(result: GameResult) -> BitWriter {
    let mut w = BitWriter::default();
    let v = result as u64;
    w.bit(v != 0);
    if v != 0 {
        w.bits(v, 2);
    }
    w
}

/// An `FRotator` (`SerializeCompressed`, byte components): per axis a "non-zero" bit, then 8 bits of angle when set. Yaw only.
pub fn rotator_byte(yaw_degrees: f32) -> BitWriter {
    let mut w = BitWriter::default();
    w.bit(false); // pitch
    let b = ((yaw_degrees.rem_euclid(360.0) / 360.0 * 256.0).round() as u32 & 0xff) as u64;
    w.bit(b != 0);
    if b != 0 {
        w.bits(b, 8);
    }
    w.bit(false); // roll
    w
}

/// `FRepMovement::NetSerialize` (4.16) with the actor defaults (whole-number location and velocity, byte rotation): two flag bits
/// (bSimulatedPhysicSleep, bRepPhysics), the location, the rotation, the linear velocity.
pub fn rep_movement(location: (f32, f32, f32), yaw: f32, velocity: (f32, f32, f32)) -> BitWriter {
    let mut w = BitWriter::default();
    w.bits(0, 2);
    packed_vector(&mut w, location, 1.0, 20);
    w.append(&rotator_byte(yaw));
    packed_vector(&mut w, velocity, 1.0, 20);
    w
}

/// A close bunch: the actor channel ends and the client destroys the actor.
fn close_bunch(sequence: u32, channel: u32) -> OutBunch {
    OutBunch { channel, open: false, close: true, must_map: false, exports: false, sequence, chtype: 2, data: BitWriter::default() }
}

/// A Vivox access token, in the shape the 1.8.1 voice SDK insists on (it refused a plain string with `onLoginFailed ... Invalid
/// argument` before sending anything): `e30.<payload>.<signature>`, base64url without padding, the payload being the SDK's own claim
/// layout `{"iss","exp","vxa","vxi","f"[,"t"]}`. `vxa` is `login` or `join`, `f` the speaker's SIP URI, `t` the channel's. Our voice
/// server does not check the signature (anyone on this server may talk), so it is a plain hash.
pub fn vivox_token(action: &str, from: &str, to: Option<&str>, serial: u64) -> String {
    use base64::Engine;
    use sha2::{Digest, Sha256};
    let b64 = |bytes: &[u8]| base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes);
    let exp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0) + 86_400;
    let payload = match to {
        Some(t) => format!(r#"{{"iss":"fnwp","exp":{exp},"vxa":"{action}","vxi":{serial},"f":"{from}","t":"{t}"}}"#),
        None => format!(r#"{{"iss":"fnwp","exp":{exp},"vxa":"{action}","vxi":{serial},"f":"{from}"}}"#),
    };
    let unsigned = format!("e30.{}", b64(payload.as_bytes()));
    let signature = b64(&Sha256::digest(format!("retrora-voice.{unsigned}").as_bytes()));
    format!("{unsigned}.{signature}")
}

/// What has been sent for one bot.
struct BotNet {
    ps_channel: u32,
    ps_guid: u32,
    pawn_channel: u32,
    pawn_guid: u32,
    pawn_open: bool,
    last_sent: f32,
    sent_state: Option<super::bots::State>,
    died_at: Option<f32>,
    closed: bool,
    /// Its two guns' weapon actors (channels `BOT_WEAPON_CHANNEL + 2i (+1)`, guids `BOT_WEAPON_GUID + 4i (+2)`), opened once it is
    /// armed, and which of them its pawn holds (`CurrentWeapon`).
    weapons_open: bool,
    holding: Option<usize>,
    emote_sent: Option<&'static Asset>,
    play_bit: bool,
}

/// Bots' weapon actors (`BotNet::weapons_open`): channels clear of the pickups (1000+) and the building (3990+), even guids clear of the
/// bots' own (2000-2400) and below the bots' static assets (3001+).
const BOT_WEAPON_CHANNEL: u32 = 8000;
const BOT_WEAPON_GUID: u32 = 2400;

/// The 1.8.1 weapon a bot's gun is drawn as: its kind (`bots::Weapon::name`) at its rarity (0 common .. 4 legendary).
fn bot_weapon_def(name: &str, tier: u8) -> Option<&'static WeaponDef> {
    let prefix = match (name, tier) {
        ("assault rifle", 0) => "WID_Assault_Auto_Athena_C",
        ("assault rifle", 1) => "WID_Assault_Auto_Athena_UC",
        ("assault rifle", 2) => "WID_Assault_Auto_Athena_R",
        ("assault rifle", 3) => "WID_Assault_AutoHigh_Athena_VR",
        ("assault rifle", _) => "WID_Assault_AutoHigh_Athena_SR",
        ("pump shotgun", 0) => "WID_Shotgun_Standard_Athena_C",
        ("pump shotgun", _) => "WID_Shotgun_Standard_Athena_UC",
        ("SMG", 0) => "WID_Pistol_AutoHeavy_Athena_C",
        ("SMG", 1) => "WID_Pistol_AutoHeavy_Athena_UC",
        ("SMG", _) => "WID_Pistol_AutoHeavy_Athena_R",
        _ => return None,
    };
    weapon_catalog().0.iter().find(|w| w.wid.name.starts_with(prefix))
}

/// The bots of one match, and the player's side of the fight with them.
pub struct BotMatch {
    /// Names this match in reward ids (an elimination or a win pays once).
    match_id: u64,
    bots: super::bots::Bots,
    ground: Box<dyn super::bots::Ground>,
    bus: super::bots::BusPath,
    net: Vec<BotNet>,
    outfits: Vec<BotOutfit>,
    last_tick: f32,
    health: f32,
    shield: f32,
    dead_at: Option<f32>,
    won_at: Option<f32>,
    menu_sent: bool,
    players_left: u32,
    /// The player's eliminations (Athena PlayerState KillScore).
    kills: u32,
    zone: Option<super::bots::Zone>,
    /// The storm, from the end of the bus flight; the phase last announced in the log.
    storm: super::bots::Storm,
    storm_phase_logged: Option<(usize, bool)>,
    /// The storm phase whose circles the client was last given (the indicator actor, channel 15).
    storm_sent: Option<usize>,
    last_storm_tick: f32,
    logged_jumps: u32,
    logged_landings: u32,
    bot_next_build: std::collections::HashMap<u32, f32>,
}

/// Snaps a protective 512-unit wall between `bot_pos` (feet) and `threat` (centre), returning `(world_pivot, yaw)`
/// matching `BuiltCover`'s local frame (`yaw = 90` blocks X-rays, `yaw = 0` blocks Y-rays).
fn bot_cover_wall(bot_pos: (f32, f32, f32), threat: (f32, f32, f32)) -> ((f32, f32, f32), f32) {
    let (dx, dy) = (threat.0 - bot_pos.0, threat.1 - bot_pos.1);
    let cell_x = (bot_pos.0 / 512.0).floor() * 512.0;
    let cell_y = (bot_pos.1 / 512.0).floor() * 512.0;
    if dx.abs() > dy.abs() {
        let edge_x = if dx >= 0.0 { cell_x + 512.0 } else { cell_x };
        ((edge_x, cell_y + 256.0, bot_pos.2), 90.0)
    } else {
        let edge_y = if dy >= 0.0 { cell_y + 512.0 } else { cell_y };
        ((cell_x + 256.0, edge_y, bot_pos.2), 0.0)
    }
}

/// The island as one circle: the middle of the land and a radius that takes in nearly all of it.
pub(crate) fn island_zone(ground: &dyn super::bots::Ground, rng: &mut super::bots::Rng) -> super::bots::Zone {
    let points: Vec<(f32, f32)> = (0..400).map(|_| ground.random_land(rng)).collect();
    let n = points.len() as f32;
    let center = (points.iter().map(|p| p.0).sum::<f32>() / n, points.iter().map(|p| p.1).sum::<f32>() / n);
    let mut d: Vec<f32> = points.iter().map(|p| ((p.0 - center.0).powi(2) + (p.1 - center.1).powi(2)).sqrt()).collect();
    d.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    super::bots::Zone { center, radius: d[(d.len() * 95 / 100).min(d.len() - 1)] * 1.1 }
}

/// One shared-match participant as this client sees it: the channels and guids of its PlayerState and pawn (the bots' ranges: a
/// shared match takes the place of the private bot match).
struct RemoteNet {
    ps_channel: u32,
    ps_guid: u32,
    pawn_channel: u32,
    pawn_guid: u32,
    outfit: usize,
    pawn_open: bool,
    last_sent: f32,
    sent_air: Option<(bool, bool)>,
    /// Where it was last told to be, and when (seconds after this client's join), for its velocity.
    last_at: Option<((f32, f32, f32), f32)>,
    died_at: Option<f32>,
    closed: bool,
}

/// The most participants one client is shown (the bot channel and guid ranges hold 200).
const MAX_REMOTE: u32 = 199;

/// Cross-play (`crossplay.rs`): this client's place in the shared match the website and Retrora for Xbox play, and what it has been
/// shown of it. While this is set and welcomed, the shared match is the match: its bus, its storm, its players and bots, its damage.
struct SharedPlay {
    link: super::crossplay::Link,
    /// This client's id in the shared match, once welcomed.
    you: Option<u32>,
    /// This client's clock (seconds after its join) minus the shared match's clock.
    clock: f32,
    bus: Option<crate::protocol::BusView>,
    actors: Vec<crate::protocol::Actor>,
    players_left: u32,
    sent_left: u32,
    storm: Option<crate::protocol::StormView>,
    storm_sent: Option<(u32, bool)>,
    events: Vec<crate::protocol::ServerMessage>,
    nets: std::collections::HashMap<u32, RemoteNet>,
    outfits: Vec<BotOutfit>,
    inventory: crate::protocol::InventoryView,
    items: Vec<crate::protocol::Item>,
    /// Where this client searched or picked something up, to do the same in the shared match.
    interact_near: Vec<(f32, f32, f32)>,
    ground: Option<Box<dyn super::bots::Ground + Send>>,
    last_move: f32,
    /// Last yaw/pitch sent on a Move (for look flush, same 2 deg rule as the browser).
    last_sent_yaw: f32,
    last_sent_pitch: f32,
    seq: u32,
    last_pos: Option<((f32, f32, f32), f32)>,
    /// How often the shared match refused a move and put this player back, and when the two positions were last logged.
    corrections: u32,
    last_report: f32,
    /// After the shared match refused a move: no moves until this time (a second's pause gives the next move ten ticks' reach
    /// there), the place it put this player back, refusals in a row, and when the client was last corrected.
    hold_until: f32,
    put_back: Option<[f32; 3]>,
    refused_in_a_row: u32,
    last_refusal: f32,
    last_correction: f32,
    health: f32,
    shield: f32,
    dead_at: Option<f32>,
    won_at: Option<f32>,
    menu_sent: bool,
    kills: u32,
    /// The shared match took this player out for teaming with an enemy (`webmatch::TEAMING_REMOVED`).
    removed: bool,
}

impl SharedPlay {
    fn new(link: super::crossplay::Link) -> Self {
        SharedPlay {
            link,
            you: None,
            clock: 0.0,
            bus: None,
            actors: Vec::new(),
            players_left: 0,
            sent_left: 0,
            storm: None,
            storm_sent: None,
            events: Vec::new(),
            nets: std::collections::HashMap::new(),
            outfits: bot_outfits(),
            inventory: Default::default(),
            items: Vec::new(),
            interact_near: Vec::new(),
            ground: bot_ground().ok(),
            last_move: -1.0,
            last_sent_yaw: 0.0,
            last_sent_pitch: 0.0,
            seq: 0,
            last_pos: None,
            corrections: 0,
            last_report: 0.0,
            hold_until: 0.0,
            put_back: None,
            refused_in_a_row: 0,
            last_refusal: -10.0,
            last_correction: -10.0,
            health: 100.0,
            shield: 0.0,
            dead_at: None,
            won_at: None,
            menu_sent: false,
            kills: 0,
            removed: false,
        }
    }

    /// When the shared bus sets off, in this client's clock.
    fn bus_at(&self) -> Option<f32> {
        self.bus.as_ref().map(|b| b.depart_at as f32 + self.clock)
    }

    fn me(&self) -> Option<&crate::protocol::Actor> {
        let you = self.you?;
        self.actors.iter().find(|a| a.id == you)
    }
}

impl Conn {
    /// The client is in the match (its first move, or [`READY_LATEST`] after the join): the warmup starts, and the shared match is
    /// joined.
    fn mark_ready(&mut self) {
        let now = self.joined_at.map(|t| t.elapsed().as_secs_f32()).unwrap_or(0.0);
        // No loading screen dropped by READY_LATEST: the warmup counts from the join, as it did before.
        let now = if now >= READY_LATEST { 0.0 } else { now };
        self.ready_at = Some(now);
        println!("[match] the client is in the match {now:.1}s after joining; the warmup starts");
        self.join_shared();
    }

    /// The warmup as the starter island's HUD shows it, sent once the loading screen has dropped (and again if the shared match moves
    /// the bus). The countdown to the bus is GameState WarmupCountdownStartTime 86 / WarmupCountdownEndTime 87 (it read 0:00 while
    /// neither was sent), with PlayersLeft 92 / TeamsLeft 93 (the player and the bots that will board; it read 0).
    /// `RETRORA_GS_NO_WARMUP_HUD=1` leaves it out.
    fn announce_warmup(&mut self, end: f32) -> Vec<OutBunch> {
        let mut out = Vec::new();
        if std::env::var("RETRORA_GS_NO_WARMUP_HUD").as_deref() == Ok("1") {
            self.warmup_end_sent = Some(end);
            return out;
        }
        let ready = self.ready_at.unwrap_or(0.0);
        let mut props = vec![(86, float(WORLD_TIME_AT_JOIN + ready)), (87, float(WORLD_TIME_AT_JOIN + end))];
        // A shared match counts its own players (`pump_shared`).
        if self.shared.is_none() {
            let bots = super::player_settings::bots_for(self.account.as_deref());
            let players = 1 + if bots.enabled { bots.count as i32 } else { 0 };
            props.extend([(92, int32(players)), (93, int32(players))]);
        }
        let seq = self.next_seq(3);
        out.push(update_bunch(seq, 3, &props));
        println!("[match] warmup: the bus leaves {:.0}s after the join", end);
        self.warmup_end_sent = Some(end);
        out
    }

    /// One broken anti-cheat rule (already undone by the caller). Every fifth is flagged to the account's anti-cheat record, which bans
    /// after enough in an hour (`moderation::AntiCheat`, never the owner or an admin); a banned player goes back to the lobby at once
    /// (ClientReturnToMainMenu, field 41). Single breaks are not flagged: one lag spike can look like one.
    fn cheat_break(&mut self, kind: &str, detail: &str) -> Vec<OutBunch> {
        self.flagged_breaks += 1;
        if self.flagged_breaks % 5 != 0 {
            return vec![];
        }
        let Some(name) = self.account.clone() else { return vec![] };
        let Ok(database) = crate::open_db() else { return vec![] };
        let Ok(Some(account)) = crate::db::account_by_name(&database, &name) else { return vec![] };
        let anticheat = crate::moderation::AntiCheat::new(database);
        let verdict = anticheat.observe(account.id, kind, &format!("{detail}; {} breaks this match", self.flagged_breaks));
        println!("[anticheat] {name}: {kind} flagged ({} breaks this match): {verdict:?}", self.flagged_breaks);
        if verdict == crate::moderation::Verdict::Noted {
            return vec![];
        }
        let mut p = BitWriter::default();
        p.bit(false);
        let seq = self.next_seq(2);
        vec![rpc_bunch(seq, 2, 41, 252, &p)]
    }

    /// The player's map marker (FortPlayerStateAthena MapIndicatorPos, handle 216 after DownScore 215; RepIndex 140 in the client's
    /// class dump), or (0, 0) for none. An FVector2D has a net serializer of its own, so it is one handle holding X then Y: sent as
    /// two handles (X 216, Y 217) the client misread the update and dropped the connection ("received non custom delta property
    /// value AttachmentReplication"). `RETRORA_GS_NO_MARKERS=1` leaves the marker to the client alone.
    fn set_map_marker(&mut self, at: (f32, f32)) -> Vec<OutBunch> {
        if std::env::var("RETRORA_GS_NO_MARKERS").as_deref() == Ok("1") || !athena_player_state() {
            return vec![];
        }
        let placed = at != (0.0, 0.0);
        if !placed && !self.map_marker {
            return vec![];
        }
        self.map_marker = placed;
        println!("[marker] map marker {}", if at == (0.0, 0.0) { "removed".to_string() } else { format!("at ({:.0}, {:.0})", at.0, at.1) });
        let mut pos = BitWriter::default();
        pos.bits(at.0.to_bits() as u64, 32);
        pos.bits(at.1.to_bits() as u64, 32);
        let seq = self.next_seq(4);
        vec![update_bunch(seq, 4, &[(PS_MAP_INDICATOR_POS, pos)])]
    }

    /// The player's health and shield as the client is told them: the PlayerState's HealthSet (sub-object guid 101: Health BaseValue
    /// 1 / CurrentValue 2, CurrentShield 13 / 14), which the HUD reads from the bus on, and the PlayerState's own CurrentHealth 203 /
    /// CurrentShield 205, which it reads in the warmup (see the join).
    fn health_bunches(&mut self, health: f32, shield: f32) -> Vec<OutBunch> {
        let mut out = Vec::new();
        let seq = self.next_seq(4);
        out.push(subobject_bunch(seq, 4, 101, 6, "HealthSet", &[(1, float(health)), (2, float(health)), (13, float(shield)), (14, float(shield))]));
        if std::env::var("RETRORA_GS_PS_HP").as_deref() != Ok("0") {
            let seq = self.next_seq(4);
            out.push(update_bunch(seq, 4, &[(203, float(health)), (205, float(shield))]));
        }
        out
    }

    /// Joins the shared match for cross-play as this client's account, when the server runs one and can sign for the account.
    fn join_shared(&mut self) {
        if !super::crossplay::enabled() {
            return;
        }
        let Some(build) = self.family.shared_release() else { return };
        let Some(account) = self.account.clone() else {
            println!("[crossplay] no account on this connection; private match");
            return;
        };
        match super::crossplay::token_for(&account) {
            Some(token) => {
                let port = super::crossplay::web_port();
                println!("[crossplay] joining the {build} shared match on port {port}");
                let link = super::crossplay::Link::join(port, &token, &account, build);
                self.shared = Some(SharedPlay::new(link));
            }
            None => println!("[crossplay] no match token for {account} (no signing key, or no such account); private match"),
        }
    }

    /// Takes what the shared match said since the last tick. The welcome lines up the bus; a link that ends before it (the match
    /// turned the client away) falls back to the private match.
    fn pump_shared(&mut self, elapsed: f32) {
        let Some(s) = self.shared.as_mut() else { return };
        for message in s.link.take() {
            use crate::protocol::ServerMessage as M;
            match message {
                M::Welcome { you, time, bus, .. } => {
                    s.you = Some(you);
                    s.clock = elapsed - time as f32;
                    if let Some(bus) = bus {
                        s.bus = Some(bus);
                        if self.stage == 0 {
                            self.route = super::crossplay::route_from(&bus);
                        }
                    }
                    println!(
                        "[crossplay] welcomed as {you}; the shared bus leaves at {:.1}s on this clock{}",
                        s.bus_at().unwrap_or(-1.0),
                        if self.stage == 0 { "" } else { " (this client's bus already left: positions on the bus will differ)" }
                    );
                }
                M::State { actors, storm, players_left, .. } => {
                    s.actors = actors;
                    s.storm = storm;
                    s.players_left = players_left;
                }
                M::Inventory { inventory, .. } => s.inventory = inventory,
                M::Items { items } => s.items = items,
                M::ItemsChanged { items } => {
                    for item in items {
                        match s.items.iter_mut().find(|i| i.id == item.id) {
                            Some(old) => *old = item,
                            None => s.items.push(item),
                        }
                    }
                }
                M::Error { reason } => {
                    println!("[crossplay] the shared match says: {reason}");
                    s.removed |= reason == super::webmatch::TEAMING_REMOVED;
                }
                M::Teleport { pos } => {
                    s.corrections += 1;
                    s.refused_in_a_row += 1;
                    s.last_refusal = elapsed;
                    s.hold_until = elapsed + 1.05;
                    s.put_back = Some(pos);
                    if s.corrections <= 3 || s.corrections % 50 == 0 {
                        println!("[crossplay] the shared match put this player back at ({:.0}, {:.0}, {:.0}) ({} times so far)", pos[0], pos[1], pos[2], s.corrections);
                    }
                }
                other => s.events.push(other),
            }
        }
        if s.you.is_none() {
            if let Some(why) = s.link.ended() {
                println!("[crossplay] the shared match did not take this client ({why}); private match");
                self.shared = None;
            }
        }
    }

    /// The shared match, as this client is shown it: everyone in it, its storm and its outcome; and this client's moves, shots and
    /// searches sent to it.
    fn tick_shared(&mut self, elapsed: f32) -> Vec<OutBunch> {
        let mut out = Vec::new();
        let Some(mut s) = self.shared.take() else { return out };
        let shared_time = elapsed - s.clock;
        let jumped = self.jumped_at.is_some();
        let me = match self.pawn_at {
            Some(at) if jumped || self.stage == 0 => at,
            _ => s.bus.map(|b| { let p = b.at(shared_time as f64); (p[0], p[1], p[2]) }).or(self.pawn_at).unwrap_or((0.0, 0.0, 0.0)),
        };

        // A move the shared match keeps refusing after the pause: the shared match is the match, so the client is put where it
        // has this player (ClientSetLocation, PlayerController field 10, as the out-of-world rescue does), if that is on the island.
        if elapsed - s.last_refusal > 2.0 {
            s.refused_in_a_row = 0;
        }
        // On the warmup island too, not only after landing (2026-10-30): the shared match spawns the player at its own spot, and
        // until the drop the two disagreed for the whole warmup (the owner's match: "put back" over and over, 0 others shown).
        // Never on the bus or in the drop, where the client flies the route itself.
        let walking = self.skydive_ended || (self.stage == 0 && self.jumped_at.is_none());
        if s.refused_in_a_row >= 2 && elapsed - s.last_correction > 5.0 && s.dead_at.is_none() && walking {
            if let Some(back) = s.put_back {
                let on_island = s.ground.as_ref().and_then(|g| g.ground_z(back[0], back[1])).is_some_and(|z| back[2] > z - 500.0);
                if on_island {
                    s.last_correction = elapsed;
                    s.refused_in_a_row = 0;
                    println!("[crossplay] the client and the shared match disagreed; the client is moved to ({:.0}, {:.0}, {:.0})", back[0], back[1], back[2]);
                    let mut params = BitWriter::default();
                    params.bit(true);
                    for c in [back[0], back[1], back[2] + 50.0] {
                        params.bits(c.to_bits() as u64, 32);
                    }
                    params.bit(true);
                    params.append(&rotator_yaw(self.view_yaw));
                    let seq = self.next_seq(2);
                    out.push(rpc_bunch(seq, 2, 10, 252, &params));
                    self.pawn_at = Some((back[0], back[1], back[2] + 50.0));
                    self.move_guard.excuse(elapsed, 3.0);
                }
            }
        }

        // Moves at the shared match tick (20 Hz), or sooner when look changes by more than 2 deg (browser look flush).
        let look_flush = super::crossplay::look_needs_flush(s.last_sent_yaw, s.last_sent_pitch, self.view_yaw, self.view_pitch)
            && elapsed - s.last_move >= super::crossplay::MOVE_INTERVAL_SECS * 0.25;
        if (elapsed - s.last_move >= super::crossplay::MOVE_INTERVAL_SECS || look_flush) && elapsed >= s.hold_until && s.dead_at.is_none() {
            let speed = s.last_pos.map(|(p, t)| super::bots::distance(p, me) / (elapsed - t).max(0.01)).unwrap_or(0.0);
            s.last_pos = Some((me, elapsed));
            s.last_move = elapsed;
            s.last_sent_yaw = self.view_yaw;
            s.last_sent_pitch = self.view_pitch;
            s.seq = s.seq.wrapping_add(1);
            let pose = super::crossplay::pose_of(jumped, self.skydive_ended, self.parachute_open, speed);
            s.link.send(&crate::protocol::ClientMessage::Move {
                seq: s.seq,
                pos: [me.0, me.1, me.2],
                yaw: self.view_yaw,
                pitch: self.view_pitch,
                pose,
            });
        }

        // Searches and pickups: the same chest, ammo box or weapon in the shared match, which is what gives this player its weapons there.
        for at in std::mem::take(&mut s.interact_near) {
            use crate::protocol::ItemKind;
            let near = s
                .items
                .iter()
                .filter(|i| !(i.opened && i.kind != ItemKind::Pickup))
                .map(|i| (i.id, super::bots::distance((i.pos[0], i.pos[1], i.pos[2]), at)))
                .filter(|(_, d)| *d < 450.0)
                .min_by(|a, b| a.1.partial_cmp(&b.1).unwrap_or(std::cmp::Ordering::Equal));
            if let Some((item, _)) = near {
                s.link.send(&crate::protocol::ClientMessage::Interact { item });
            }
        }

        // Shots at someone in the shared match go to it, which traces them and applies the damage.
        for shot in std::mem::take(&mut self.shots) {
            let Some((&target, _)) = s.nets.iter().find(|(_, n)| n.pawn_guid == shot.actor && n.pawn_open && !n.closed) else { continue };
            let origin = (me.0, me.1, me.2 + 70.0);
            let to = (shot.hit_at.0 - origin.0, shot.hit_at.1 - origin.1, shot.hit_at.2 - origin.2);
            let length = (to.0 * to.0 + to.1 * to.1 + to.2 * to.2).sqrt().max(1.0);
            let slot = super::crossplay::slot_for_shot(&s.inventory, shot.handle == PICKAXE_ABILITY_HANDLE);
            s.seq = s.seq.wrapping_add(1);
            s.link.send(&crate::protocol::ClientMessage::Fire { seq: s.seq, slot, origin: [origin.0, origin.1, origin.2], dir: [to.0 / length, to.1 / length, to.2 / length] });
            println!("[crossplay] shot at {target} from slot {slot}");
        }

        // Every 10 s: where the shared match has this player, beside where the client is.
        if elapsed - s.last_report >= 10.0 {
            s.last_report = elapsed;
            if let Some(a) = s.me() {
                println!(
                    "[crossplay] shared match has this player at ({:.0}, {:.0}, {:.0}) pose {} alive {}; the client is at ({:.0}, {:.0}, {:.0}); {} others shown",
                    a.pos[0], a.pos[1], a.pos[2], a.pose, a.alive, me.0, me.1, me.2,
                    s.nets.values().filter(|n| n.pawn_open && !n.closed).count()
                );
            }
        }

        // This client's health, as the shared match keeps it.
        if let Some((health, shield, alive)) = s.me().map(|a| (a.health, a.shield, a.alive)) {
            if (health - s.health).abs() > 0.5 || (shield - s.shield).abs() > 0.5 {
                s.health = health;
                s.shield = shield;
                out.extend(self.health_bunches(health, shield));
            }
            if (!alive || self.fell_out) && s.dead_at.is_none() {
                out.extend(self.shared_eliminated(&mut s, elapsed, None));
            }
        }

        // Eliminations and the end.
        for event in std::mem::take(&mut s.events) {
            use crate::protocol::ServerMessage as M;
            match event {
                M::Eliminated { victim, by, cause } => {
                    if Some(victim) == s.you {
                        if s.dead_at.is_none() {
                            out.extend(self.shared_eliminated(&mut s, elapsed, by));
                        }
                        println!("[crossplay] eliminated ({cause:?})");
                        continue;
                    }
                    if by.is_some() && by == s.you {
                        s.kills += 1;
                        if athena_player_state() {
                            let seq = self.next_seq(4);
                            out.push(update_bunch(seq, 4, &[(PS_KILL_SCORE, int32(s.kills as i32))]));
                        }
                    }
                    if let Some(n) = s.nets.get_mut(&victim) {
                        if n.died_at.is_none() {
                            n.died_at = Some(elapsed);
                            if n.pawn_open && !n.closed {
                                let ch = n.pawn_channel;
                                let seq = self.next_seq(ch);
                                out.push(update_bunch(seq, ch, &[(48, flag(true))]));
                            }
                        }
                    }
                }
                M::End { winner, .. } => {
                    if winner.is_some() && winner == s.you && s.won_at.is_none() && s.dead_at.is_none() {
                        out.extend(self.shared_victory(&mut s, elapsed));
                    }
                }
                _ => {}
            }
        }

        // Everyone else: their PlayerState once, their pawn once they are off the bus and near, then movement, then death.
        let departed = s.bus.as_ref().is_some_and(|b| shared_time as f64 >= b.depart_at);
        let actors = s.actors.clone();
        for actor in actors.iter().filter(|a| Some(a.id) != s.you) {
            if !s.nets.contains_key(&actor.id) {
                let slot = s.nets.len() as u32;
                if slot >= MAX_REMOTE {
                    continue;
                }
                let net = RemoteNet {
                    ps_channel: BOT_PS_CHANNEL + slot,
                    ps_guid: BOT_GUID + 4 * slot,
                    pawn_channel: BOT_PAWN_CHANNEL + slot,
                    pawn_guid: BOT_GUID + 4 * slot + 2,
                    outfit: actor.id as usize % s.outfits.len().max(1),
                    pawn_open: false,
                    last_sent: 0.0,
                    sent_air: None,
                    last_at: None,
                    died_at: None,
                    closed: false,
                };
                // PlayerState: PlayerName 18, bIsABot 21, bHasFinishedLoading 29, bHasStartedPlaying 30; its team; HeroType 38 and
                // CharacterParts 45-50, as for a bot.
                let seq = self.next_seq(net.ps_channel);
                let mut props = vec![(18, string_value(&actor.name)), (21, flag(actor.kind == crate::protocol::ActorKind::Bot)), (29, flag(true)), (30, flag(true))];
                if athena_player_state() {
                    props.push((PS_TEAM_INDEX, team_value(4 + slot)));
                }
                out.push(actor_bunch(seq, net.ps_channel, net.ps_guid, player_state_arch(), None, &props));
                if let Some(outfit) = s.outfits.get(net.outfit) {
                    let mut assets: Vec<&Asset> = outfit.parts.iter().collect();
                    let mut props: Vec<(u32, BitWriter)> = outfit.parts.iter().take(6).enumerate().map(|(i, a)| (45 + i as u32, obj_ref(a.guid))).collect();
                    if let Some(hero) = &outfit.hero {
                        assets.push(hero);
                        props.push((38, obj_ref(hero.guid)));
                    }
                    props.sort_by_key(|p| p.0);
                    let seq = self.next_seq(net.ps_channel);
                    out.push(update_bunch_assets_loaded(seq, net.ps_channel, &assets, &props));
                }
                if actor.kind == crate::protocol::ActorKind::Player {
                    println!("[crossplay] {} is in the match (id {})", actor.name, actor.id);
                }
                s.nets.insert(actor.id, net);
            }
            let character = s.nets.get(&actor.id).and_then(|n| s.outfits.get(n.outfit)).map(|o| &o.character);
            let on_bus = s.bus.as_ref().is_some_and(|b| {
                let t = shared_time as f64;
                let p = b.at(t);
                t >= b.depart_at && t <= b.depart_at + b.duration && actor.pose == 0 && ((actor.pos[0] - p[0]).powi(2) + (actor.pos[1] - p[1]).powi(2)).sqrt() < 2_000.0
            });
            let net = s.nets.get_mut(&actor.id).unwrap();
            if net.closed {
                continue;
            }
            let pos = (actor.pos[0], actor.pos[1], actor.pos[2]);
            let air = (matches!(actor.pose, 2 | 3), actor.pose == 3);
            let mode = |in_air: bool| -> BitWriter {
                let mut w = BitWriter::default();
                w.byte(if in_air { 3 } else { 1 }); // MOVE_Falling / MOVE_Walking
                w
            };
            let air_props = |(in_air, gliding): (bool, bool)| [(118, flag(in_air)), (119, flag(in_air)), (120, flag(gliding))];
            let vel = match net.last_at {
                Some((p, t)) if elapsed > t => ((pos.0 - p.0) / (elapsed - t), (pos.1 - p.1) / (elapsed - t), (pos.2 - p.2) / (elapsed - t)),
                _ => (0.0, 0.0, 0.0),
            };
            if !net.pawn_open {
                // Players and bots on the warmup island show too, as in the real game; before, nobody appeared until the shared
                // bus had left. `on_bus` still hides anyone riding the bus.
                if !on_bus && actor.alive && super::bots::distance(pos, me) <= BOT_RELEVANT {
                    net.pawn_open = true;
                    net.last_sent = elapsed;
                    net.sent_air = Some(air);
                    net.last_at = Some((pos, elapsed));
                    // The roles are the server's: Authority (3), and the client is a SimulatedProxy (1).
                    let mut props = vec![(4, role_byte(1)), (6, rep_movement(pos, actor.yaw, (0.0, 0.0, 0.0))), (13, role_byte(3)), (16, obj_ref(net.ps_guid)), (28, mode(air.0))];
                    props.extend(air_props(air));
                    let seq = self.next_seq(net.pawn_channel);
                    out.push(actor_bunch_at(seq, net.pawn_channel, net.pawn_guid, &PAWN, None, &props, Some(pos)));
                    if let Some(character) = character {
                        let seq = self.next_seq(net.pawn_channel);
                        out.push(update_bunch_assets_loaded(
                            seq,
                            net.pawn_channel,
                            &[&GLIDER, &COSMETIC_PICKAXE, character],
                            &[(90, obj_ref(GLIDER.guid)), (91, obj_ref(COSMETIC_PICKAXE.guid)), (92, obj_ref(character.guid))],
                        ));
                    }
                }
                continue;
            }
            if !actor.alive && net.died_at.is_none() {
                net.died_at = Some(elapsed);
                let seq = self.next_seq(net.pawn_channel);
                out.push(update_bunch(seq, net.pawn_channel, &[(48, flag(true))]));
            }
            if let Some(at) = net.died_at {
                if elapsed - at >= 3.0 {
                    net.closed = true;
                    let seq = self.next_seq(net.pawn_channel);
                    out.push(close_bunch(seq, net.pawn_channel));
                }
                continue;
            }
            let d = super::bots::distance(pos, me);
            if d > BOT_NEAR && elapsed - net.last_sent < 1.0 {
                continue;
            }
            if elapsed - net.last_sent < 0.05 {
                continue;
            }
            net.last_sent = elapsed;
            net.last_at = Some((pos, elapsed));
            let mut props = vec![(6, rep_movement(pos, actor.yaw, vel))];
            if net.sent_air != Some(air) {
                props.push((28, mode(air.0)));
                props.extend(air_props(air));
                net.sent_air = Some(air);
            }
            let seq = self.next_seq(net.pawn_channel);
            out.push(update_bunch(seq, net.pawn_channel, &props));
        }

        // The storm as the shared match has it: the indicator actor (channel 15, guid 40) with this phase's circles and times (see
        // `tick_bots`). The shared match says how long the current wait or shrink has left; a shrink is given 45 s when it has not begun.
        if let (Some(storm), Some(ground)) = (s.storm, s.ground.as_ref()) {
            if s.storm_sent != Some((storm.phase, storm.shrinking)) && std::env::var("RETRORA_GS_NO_STORM").is_err() {
                let world = |t: f32| WORLD_TIME_AT_JOIN + elapsed + t;
                let (wait_end, shrink_end) = if storm.shrinking { (world(-1.0), world(storm.ends_in)) } else { (world(storm.ends_in), world(storm.ends_in + 45.0)) };
                let z = ground.ground_z(storm.center[0], storm.center[1]).unwrap_or(0.0);
                let mut props = if s.storm_sent.is_none() { simulated_roles() } else { vec![] };
                props.extend([
                    (16, float(storm.radius)),
                    (17, float(storm.next_radius)),
                    (18, vector3((storm.center[0], storm.center[1], z))),
                    (19, vector3((storm.next_center[0], storm.next_center[1], z))),
                    (20, float(wait_end)),
                    (21, float(shrink_end)),
                ]);
                let seq = self.next_seq(15);
                if s.storm_sent.is_none() {
                    out.push(actor_bunch_loaded(seq, 15, 40, &SAFE_ZONE, &props));
                } else {
                    out.push(update_bunch(seq, 15, &props));
                }
                let mut phase = BitWriter::default();
                phase.byte(storm.phase as u8 + 1);
                let seq = self.next_seq(3);
                // SafeZonesStartTime (89) with the first storm, as the private match sends it (`tick_bots`). Without it the timer under
                // the minimap showed a plain white square instead of the storm icon in online matches (the owner, 2026-10-31).
                let mut game_state = vec![(97, obj_ref(40)), (100, phase)];
                if s.storm_sent.is_none() {
                    game_state.insert(0, (89, float(world(0.0))));
                }
                out.push(update_bunch(seq, 3, &game_state));
                s.storm_sent = Some((storm.phase, storm.shrinking));
            }
        }

        // Players left (GameState PlayersLeft 92, TeamsLeft 93): on the starter island too (it read 0 there in a shared match).
        if (departed || s.players_left > 0) && s.players_left != s.sent_left {
            s.sent_left = s.players_left;
            let seq = self.next_seq(3);
            out.push(update_bunch(seq, 3, &[(92, int32(s.players_left as i32)), (93, int32(s.players_left as i32))]));
        }
        if departed && s.players_left == 1 && s.dead_at.is_none() && s.won_at.is_none() && self.skydive_ended && s.me().is_some_and(|a| a.alive) {
            out.extend(self.shared_victory(&mut s, elapsed));
        }

        // Back to the lobby a little after the end (ClientReturnToMainMenu, field 41).
        let back_at = s.dead_at.map(|t| t + 8.0).or(s.won_at.map(|t| t + 12.0));
        if let Some(t) = back_at {
            if elapsed >= t && !s.menu_sent && std::env::var("RETRORA_GS_STAY").is_err() {
                s.menu_sent = true;
                println!("[crossplay] back to the lobby");
                let mut p = BitWriter::default();
                p.bit(false);
                let seq = self.next_seq(2);
                out.push(rpc_bunch(seq, 2, 41, 252, &p));
            }
        }
        if let Some(why) = s.link.ended() {
            if s.dead_at.is_none() && s.won_at.is_none() {
                println!("[crossplay] the link to the shared match ended mid-match: {why}");
            }
        }
        self.shared = Some(s);
        out
    }

    /// Where the out-of-world rescue puts a player in a shared match: the land nearest to where they fell (stepping towards the
    /// island's middle, from 2,000 to 20,000 units, above the sea), 3,000 over it, and moves held for a second, so the shared match takes the move
    /// (its reach after a second's pause is 25,000). None outside a shared match, or with no land that near.
    fn rescue_point(&mut self, at: (f32, f32, f32)) -> Option<(f32, f32, f32)> {
        let shared = self.shared.as_mut()?;
        let ground = shared.ground.as_ref()?;
        let (cx, cy) = super::bots::ISLAND_CENTER;
        let (dx, dy) = (cx - at.0, cy - at.1);
        let length = (dx * dx + dy * dy).sqrt().max(1.0);
        // From 2,000 units in: where the player fell is where the client's world let them through, so not there again; and
        // ground above the sea, since the height map also has the sea floor under the coast.
        let found = (4..=40).map(|i| i as f32 * 500.0).find_map(|d| {
            let (x, y) = (at.0 + dx / length * d.min(length), at.1 + dy / length * d.min(length));
            ground.ground_z(x, y).filter(|z| *z > 200.0).map(|z| (x, y, z + 3_000.0))
        });
        if found.is_some() {
            shared.hold_until = self.joined_at.map(|t| t.elapsed().as_secs_f32()).unwrap_or(0.0) + 1.05;
        }
        found
    }

    /// This client was eliminated in the shared match: its place, the dying pawn, and the elimination report naming who did it.
    fn shared_eliminated(&mut self, s: &mut SharedPlay, elapsed: f32, by: Option<u32>) -> Vec<OutBunch> {
        let mut out = Vec::new();
        s.dead_at = Some(elapsed);
        let killer = by.and_then(|id| s.nets.get(&id)).map(|n| (n.ps_guid, n.pawn_guid)).unwrap_or((0, 0));
        println!("[crossplay] this client was eliminated (by {:?})", by.and_then(|id| s.actors.iter().find(|a| a.id == id)).map(|a| a.name.clone()));
        if athena_player_state() {
            let seq = self.next_seq(4);
            out.push(update_bunch(seq, 4, &[(PS_PLACE, int32(s.players_left as i32 + 1))]));
        }
        let seq = self.next_seq(self.pawn_ch);
        out.push(update_bunch(seq, self.pawn_ch, &[(48, flag(true))]));
        if std::env::var("RETRORA_GS_NO_DEATH_REPORT").is_err() {
            let seq = self.next_seq(2);
            out.push(rpc_bunch(seq, 2, 217, 252, &death_report_params(killer.0, killer.1, 100.0)));
        }
        out
    }

    /// The last one standing in the shared match: Victory Royale, as in `tick_bots`.
    fn shared_victory(&mut self, s: &mut SharedPlay, elapsed: f32) -> Vec<OutBunch> {
        let mut out = Vec::new();
        s.won_at = Some(elapsed);
        let name = self.account.clone().unwrap_or_else(|| PLAYER_NAME.to_string());
        println!("[crossplay] victory");
        let seq = self.next_seq(3);
        let mut winner = vec![(95, string_value(&name))];
        if athena_player_state() {
            winner.push((GS_WINNING_TEAM, int32(PLAYER_TEAM as i32)));
            let seq = self.next_seq(4);
            out.push(update_bunch(seq, 4, &[(PS_PLACE, int32(1))]));
        }
        out.push(update_bunch(seq, 3, &winner));
        let seq = self.next_seq(2);
        out.push(rpc_bunch(seq, 2, 234, 252, &BitWriter::default()));
        if std::env::var("RETRORA_GS_NO_GAME_OVER").is_err() {
            let seq = self.next_seq(2);
            out.push(rpc_bunch(seq, 2, 228, 252, &game_over_params(GameResult::Win)));
        }
        let mut phase = BitWriter::default();
        phase.bits(5, 3);
        let seq = self.next_seq(3);
        out.push(update_bunch(seq, 3, &[(90, float(WORLD_TIME_AT_JOIN + elapsed)), (99, phase)]));
        out
    }
}

impl Conn {
    /// Starts the bots when the bus sets off, if the launcher's setting (`bots.json`) asks for them. Returns the bunches that open
    /// every bot's PlayerState, so the players-left count and names are right from the start.
    fn start_bots(&mut self) -> Vec<OutBunch> {
        // The account whose match this is, not the server-wide file: bots.json is the
        // same for everybody on a hosted server, and reading it here is what made the
        // launcher's Bots-in-matches setting do nothing. See player_settings::bots_for,
        // which falls back to the file when there is nothing per-player to go on.
        let settings = super::player_settings::bots_for(self.account.as_deref());
        if !settings.enabled {
            println!("[bots] off (Retrora's Fortnite settings: Bots in matches)");
            return vec![];
        }
        let ground = match bot_ground() {
            Ok(g) => g,
            Err(why) => {
                println!("[bots] no height map for this build, so no bots: {why}");
                return vec![];
            }
        };
        let bus = self.route;
        let outfits = bot_outfits();
        let seed = std::env::var("RETRORA_GS_BOT_SEED").ok().and_then(|v| v.parse().ok()).unwrap_or_else(|| {
            std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos() as u64).unwrap_or(1)
        });
        let mut bots = match bots_near() {
            Some((center, radius)) => {
                let near = NearGround { inner: ground.as_ref(), center, radius };
                super::bots::Bots::new(settings.count, settings.difficulty, seed, &bus, outfits.len(), &near)
            }
            None => super::bots::Bots::new(settings.count, settings.difficulty, seed, &bus, outfits.len(), ground.as_ref()),
        };
        // Online servers always mix tiers; a local one when the player picked Mixed (`Bots::new` set it then).
        if super::gameplay::mixed_bot_tiers() {
            bots.use_online_difficulty();
        }
        let mut storm_rng = super::bots::Rng::new(seed ^ 0x5707_u64);
        let island = island_zone(ground.as_ref(), &mut storm_rng);
        let storm = super::bots::Storm::new(self.bus_started_at + self.route.duration, island, &mut storm_rng, ground.as_ref());
        println!("[storm] island circle at ({:.0}, {:.0}) radius {:.0}; last circle at ({:.0}, {:.0})", island.center.0, island.center.1, island.radius, storm.circles.last().unwrap().center.0, storm.circles.last().unwrap().center.1);
        let net: Vec<BotNet> = (0..settings.count)
            .map(|i| BotNet {
                ps_channel: BOT_PS_CHANNEL + i,
                ps_guid: BOT_GUID + 4 * i,
                pawn_channel: BOT_PAWN_CHANNEL + i,
                pawn_guid: BOT_GUID + 4 * i + 2,
                pawn_open: false,
                last_sent: 0.0,
                sent_state: None,
                died_at: None,
                closed: false,
                weapons_open: false,
                holding: None,
                emote_sent: None,
                play_bit: false,
            })
            .collect();
        let effective_label = if bots.mixed_difficulty { "Mixed".to_string() } else { format!("{:?}", settings.difficulty) };
        println!("[bots] spawned {} ({effective_label}, seed {seed}) on the bus", settings.count);
        let mut out = Vec::new();
        for (bot, n) in bots.bots.iter().zip(&net) {
            let outfit = &outfits[bot.outfit];
            let seq = self.next_seq(n.ps_channel);
            // PlayerState: PlayerName 18, bIsABot 21, bHasFinishedLoading 29, bHasStartedPlaying 30.
            let mut bot_props = vec![(18, string_value(&bot.name)), (21, flag(true)), (29, flag(true)), (30, flag(true))];
            if athena_player_state() {
                bot_props.push((PS_TEAM_INDEX, team_value(4 + bot.id)));
            }
            out.push(actor_bunch(seq, n.ps_channel, n.ps_guid, player_state_arch(), None, &bot_props));
            // HeroType 38 and CharacterParts 45-50, as for the player.
            let mut assets: Vec<&Asset> = outfit.parts.iter().collect();
            let mut props: Vec<(u32, BitWriter)> = outfit.parts.iter().take(6).enumerate().map(|(i, a)| (45 + i as u32, obj_ref(a.guid))).collect();
            if let Some(hero) = &outfit.hero {
                assets.push(hero);
                props.push((38, obj_ref(hero.guid)));
            }
            props.sort_by_key(|p| p.0);
            let seq = self.next_seq(n.ps_channel);
            out.push(update_bunch_assets_loaded(seq, n.ps_channel, &assets, &props));
        }
        self.bot_match = Some(BotMatch {
            match_id: seed,
            bots,
            ground,
            bus,
            net,
            outfits,
            last_tick: self.bus_started_at,
            health: 100.0,
            shield: 0.0,
            dead_at: None,
            won_at: None,
            menu_sent: false,
            players_left: 0,
            kills: 0,
            zone: None,
            storm,
            storm_phase_logged: None,
            storm_sent: None,
            last_storm_tick: self.bus_started_at,
            logged_jumps: 0,
            logged_landings: 0,
            bot_next_build: std::collections::HashMap::new(),
        });
        out
    }

    /// One step of the bots: their moves and shots, then what the client must be told (pawns coming into view, movement, flags,
    /// deaths, the player's health, players left, the end of the match).
    fn tick_bots(&mut self, elapsed: f32) -> Vec<OutBunch> {
        // Shots at placed pieces first, whichever match this is; what is left are shots at players and bots.
        let mut out = self.damage_pieces();
        if self.shared.as_ref().is_some_and(|s| s.you.is_some()) {
            out.extend(self.tick_shared(elapsed));
            return out;
        }
        if self.bot_match.is_none() && self.stage == 1 && !self.bots_checked {
            self.bots_checked = true;
            out.extend(self.start_bots());
        }
        let Some(mut m) = self.bot_match.take() else {
            self.shots.clear();
            return out;
        };
        use super::bots::{Event, Killer, Player, State};
        let on_bus = self.stage == 1 && self.jumped_at.is_none();
        let me = match (on_bus, self.pawn_at) {
            (false, Some(at)) => at,
            _ => m.bus.at(elapsed),
        };
        // `RETRORA_GS_BOTS_PASSIVE=1` (test runs): bots never notice the player.
        let passive = std::env::var("RETRORA_GS_BOTS_PASSIVE").as_deref() == Ok("1");
        let player = Player { id: 0, pos: (me.0, me.1, me.2 - CAPSULE_HALF_HEIGHT), alive: m.dead_at.is_none(), targetable: self.skydive_ended && !passive };
        let dt = (elapsed - m.last_tick).clamp(0.0, 1.0);
        m.last_tick = elapsed;
        // The storm: bots walk into its circle once it has formed, and anyone caught outside it is hurt once a second.
        let storm = m.storm.at(elapsed);
        let formed = elapsed >= m.storm.start_at;
        m.zone = formed.then_some(storm.next);
        if formed && m.storm_phase_logged != Some((storm.phase, storm.shrinking)) {
            m.storm_phase_logged = Some((storm.phase, storm.shrinking));
            println!(
                "[storm] phase {} {} (circle at ({:.0}, {:.0}) radius {:.0}, next radius {:.0}, {:.0} damage a second)",
                storm.phase + 1,
                if storm.shrinking { "shrinking" } else { "waiting" },
                storm.zone.center.0,
                storm.zone.center.1,
                storm.zone.radius,
                storm.next.radius,
                storm.damage
            );
        }
        // The storm as the client sees it: the indicator actor (channel 15, guid 40) with this phase's circles and shrink times, and the
        // GameState pointing at it (SafeZoneIndicator 97, SafeZonePhase 100, SafeZonesStartTime 89). Handles: the Actor's 1-15, then the
        // indicator's replicated fields in order (RepIndex 10-15 in the client's class): LastRadius 16, NextRadius 17, LastCenter 18,
        // NextCenter 19, SafeZoneStartShrinkTime 20, SafeZoneFinishShrinkTime 21. Times are the match clock the client was given.
        // Sent from the landing too, before the storm forms: the landing switches the HUD to the storm (GamePhase SafeZones), and a
        // player who landed before the bus finished its route had a storm timer with no storm behind it until then. Before the storm
        // forms, `Storm::at` is phase 1's wait, so the timer counts down to the first shrink as it will once the storm is there.
        if (formed || self.skydive_ended) && m.storm_sent != Some(storm.phase) && std::env::var("RETRORA_GS_NO_STORM").is_err() {
            let to_world = |t: f32| WORLD_TIME_AT_JOIN + t;
            let (wait_end, shrink_end) = m.storm.phase_times(storm.phase);
            let (last, next) = (m.storm.circles[storm.phase], m.storm.circles[storm.phase + 1]);
            let z = m.ground.ground_z(last.center.0, last.center.1).unwrap_or(0.0);
            let mut props = if m.storm_sent.is_none() { simulated_roles() } else { vec![] };
            props.extend([
                (16, float(last.radius)),
                (17, float(next.radius)),
                (18, vector3((last.center.0, last.center.1, z))),
                (19, vector3((next.center.0, next.center.1, z))),
                (20, float(to_world(wait_end))),
                (21, float(to_world(shrink_end))),
            ]);
            let seq = self.next_seq(15);
            if m.storm_sent.is_none() {
                out.push(actor_bunch_loaded(seq, 15, 40, &SAFE_ZONE, &props));
            } else {
                out.push(update_bunch(seq, 15, &props));
            }
            let mut phase = BitWriter::default();
            phase.byte(storm.phase as u8 + 1);
            let seq = self.next_seq(3);
            out.push(update_bunch(seq, 3, &[(89, float(to_world(m.storm.start_at))), (97, obj_ref(40)), (100, phase)]));
            m.storm_sent = Some(storm.phase);
            println!("[storm] client told: phase {} circle {:.0} -> {:.0}", storm.phase + 1, last.radius, next.radius);
        }
        // The player's own builds block the bots' sight and shots (they shot straight through a wall the player had just put up).
        let built = BuiltCover { inner: m.ground.as_ref(), pieces: &self.placed };
        let mut events = m.bots.tick(elapsed, dt, &m.bus, &built, &[player], m.zone);
        // The player's shots: a hit on a bot's pawn (by its guid) damages that bot. The rifle's damage per bullet; the client decided the
        // hit with its own trace, and the server only checks that the bot is alive and near where the client says it hit.
        let mut kill_gun_stats: std::collections::HashMap<u32, Option<&'static str>> = std::collections::HashMap::new();
        for shot in std::mem::take(&mut self.shots) {
            let Some(n) = m.net.iter().position(|net| net.pawn_guid == shot.actor && net.pawn_open && !net.closed) else { continue };
            let bot = &m.bots.bots[n];
            let near = super::bots::distance(bot.pos, (shot.hit_at.0, shot.hit_at.1, shot.hit_at.2 - CAPSULE_HALF_HEIGHT)) < 400.0;
            if !bot.alive() || !near {
                continue;
            }
            let id = bot.id;
            // Per bullet times the hits the batch carried (a shotgun's pellets), capped at the weapon's bullets per cartridge.
            let damage = self.shot_damage(&shot, PICKAXE_DAMAGE);
            let gun_stat = self.held.iter().find(|h| h.fire_handle == shot.handle).and_then(|h| gun_daily_stat(h.def.wid.name));
            self.last_gun_stat = gun_stat;
            println!("[shot] you hit {} for {damage:.0}", bot.name);
            if let Some(e) = m.bots.damage(id, damage, Killer::Player(0)) {
                kill_gun_stats.insert(id, gun_stat);
                events.push(e);
            }
        }
        // Test runs without input (seconds after the join): `RETRORA_GS_TEST_DEATH_AT` has the first living bot eliminate the player,
        // `RETRORA_GS_TEST_VICTORY_AT` has the player eliminate every bot.
        let test_at = |name: &str| std::env::var(name).ok().and_then(|v| v.parse::<f32>().ok()).filter(|t| elapsed >= *t);
        if test_at("RETRORA_GS_TEST_DEATH_AT").is_some() && m.dead_at.is_none() && self.skydive_ended {
            if let Some(bot) = m.bots.bots.iter().find(|b| b.alive()).map(|b| b.id) {
                events.push(Event::ShotPlayer { bot, player: 0, damage: 1_000.0 });
            }
        }
        if (test_at("RETRORA_GS_TEST_VICTORY_AT").is_some() || std::mem::take(&mut self.admin_win)) && m.won_at.is_none() && m.dead_at.is_none() && self.skydive_ended {
            let alive: Vec<u32> = m.bots.bots.iter().filter(|b| b.alive()).map(|b| b.id).collect();
            for id in alive {
                events.extend(m.bots.damage(id, 10_000.0, Killer::Player(0)));
            }
        }
        let fell = self.fell_out && m.dead_at.is_none();
        if fell {
            events.push(Event::ShotPlayer { bot: 0, player: 0, damage: 1_000_000.0 });
        }
        if std::mem::take(&mut self.admin_heal) {
            m.health = 100.0;
            m.shield = 100.0;
            out.extend(self.health_bunches(100.0, 100.0));
        }
        if formed && elapsed - m.last_storm_tick >= 1.0 {
            let step = elapsed - m.last_storm_tick;
            m.last_storm_tick = elapsed;
            events.extend(m.bots.storm_damage(storm.zone, storm.damage, step));
            // The player is hurt by the storm only where they can see it (the storm wall is not replicated yet): `RETRORA_GS_STORM_HURTS=1`.
            if std::env::var("RETRORA_GS_STORM_HURTS").as_deref() != Ok("0") && !self.cheats.contains(&"nostorm") && m.dead_at.is_none() && self.skydive_ended && !storm.zone.contains(me.0, me.1) {
                events.push(super::bots::Event::ShotPlayer { bot: 0, player: 0, damage: storm.damage * step });
            }
        }
        let name = |m: &BotMatch, id: u32| m.bots.get(id).map(|b| b.name.clone()).unwrap_or_default();
        for e in events {
            match e {
                Event::ShotPlayer { bot, damage, .. } if damage > 0.0 && m.dead_at.is_none() && !self.god => {
                    let (h, s) = super::bots::apply_damage(m.health, m.shield, damage);
                    m.health = h;
                    m.shield = s;
                    let who = if bot == 0 && fell { "a fall out of the world".to_string() } else if bot == 0 { "the storm".to_string() } else { name(&m, bot) };
                    println!("[bots] {who} hit you for {damage:.0} (health {h:.0}, shield {s:.0})");
                    out.extend(self.health_bunches(h, s));
                    if h <= 0.0 {
                        m.dead_at = Some(elapsed);
                        if bot != 0 {
                            if let Some(killer_bot) = m.bots.bots.iter_mut().find(|b| b.id == bot) {
                                killer_bot.celebrate(elapsed);
                            }
                        }
                        println!("[match] you were eliminated by {who}");
                        let place = m.bots.alive() + 1;
                        self.send_daily_progress(place as i32, m.bots.bots.len() as i32 + 1);
                        if self.skydive_ended {
                            if let Some(account) = self.account.clone() {
                                super::api::reward_vbucks_later(account, super::gameplay::MatchReward::Placement(place), format!("m{}-place", m.match_id));
                            }
                        }
                        if athena_player_state() {
                            let seq = self.next_seq(4);
                            out.push(update_bunch(seq, 4, &[(PS_PLACE, int32(place as i32))]));
                        }
                        // Pawn bIsDying 48.
                        let seq = self.next_seq(self.pawn_ch);
                        out.push(update_bunch(seq, self.pawn_ch, &[(48, flag(true))]));
                        // The elimination report (ClientOnPawnDied, field 217): who, with what damage; bNotifyUI puts up the death screen.
                        // `RETRORA_GS_NO_DEATH_REPORT=1` off.
                        if std::env::var("RETRORA_GS_NO_DEATH_REPORT").is_err() {
                            let (killer_state, killer_pawn) = m
                                .bots
                                .bots
                                .iter()
                                .position(|b| b.id == bot)
                                .map(|n| {
                                    let pawn = if m.net[n].pawn_open && !m.net[n].closed { m.net[n].pawn_guid } else { 0 };
                                    (m.net[n].ps_guid, pawn)
                                })
                                .unwrap_or((0, 0));
                            let seq = self.next_seq(2);
                            out.push(rpc_bunch(seq, 2, 217, 252, &death_report_params(killer_state, killer_pawn, damage)));
                            println!("[match] death report sent (killer state {killer_state}, pawn {killer_pawn})");
                        }
                        // `RETRORA_GS_DEATH_GAME_OVER=1`: also the game-over screen with Loss (being tried).
                        if std::env::var("RETRORA_GS_DEATH_GAME_OVER").as_deref() == Ok("1") {
                            let seq = self.next_seq(2);
                            out.push(rpc_bunch(seq, 2, 228, 252, &game_over_params(GameResult::Loss)));
                        }
                        if std::env::var("RETRORA_GS_KILLFEED").as_deref() == Ok("1") {
                            if let Some(n) = m.bots.bots.iter().position(|b| b.id == bot) {
                                // ClientReceiveKillNotification(Killer, Killed): PlayerController field 227.
                                let mut p = BitWriter::default();
                                p.bit(true);
                                packed(&mut p, m.net[n].ps_guid);
                                p.bit(true);
                                packed(&mut p, 6);
                                let seq = self.next_seq(2);
                                out.push(rpc_bunch(seq, 2, 227, 252, &p));
                            }
                        }
                    }
                }
                Event::ShotPlayer { .. } => {}
                Event::Jumped(_) => {
                    m.logged_jumps += 1;
                    if m.logged_jumps == 1 || m.logged_jumps as usize == m.bots.bots.len() {
                        println!("[bots] {} of {} have jumped", m.logged_jumps, m.bots.bots.len());
                    }
                }
                Event::GliderOpened(_) => {}
                Event::Landed(id) => {
                    m.logged_landings += 1;
                    if m.logged_landings <= 3 {
                        let at = m.bots.get(id).map(|b| b.pos).unwrap_or_default();
                        println!("[bots] {} landed at ({:.0}, {:.0}, {:.0})", name(&m, id), at.0, at.1, at.2);
                    }
                }
                Event::Eliminated { victim, by } => {
                    let killer = match by {
                        Killer::Player(_) => PLAYER_NAME.to_string(),
                        Killer::Bot(k) => name(&m, k),
                        Killer::Storm => "the storm".to_string(),
                    };
                    println!("[bots] {} eliminated by {killer} ({} left)", name(&m, victim), m.bots.alive());
                    // "Earned in matches": V-Bucks for each elimination (paid only when the player chose that setting).
                    if let (Killer::Player(_), Some(account)) = (by, self.account.clone()) {
                        super::api::reward_vbucks_later(account, super::gameplay::MatchReward::Elimination, format!("m{}-k{victim}", m.match_id));
                    }
                    if matches!(by, Killer::Player(_)) {
                        self.count_daily("killingblow_athena_player", 1);
                        if let Some(gun) = kill_gun_stats.get(&victim).copied().flatten().or_else(|| {
                            (!kill_gun_stats.contains_key(&victim)).then_some(self.last_gun_stat).flatten()
                        }) {
                            self.count_daily(gun, 1);
                        }
                    }
                    if matches!(by, Killer::Player(_)) && athena_player_state() {
                        m.kills += 1;
                        let seq = self.next_seq(4);
                        out.push(update_bunch(seq, 4, &[(PS_KILL_SCORE, int32(m.kills as i32))]));
                    }
                    if let Some(n) = m.bots.bots.iter().position(|b| b.id == victim) {
                        m.net[n].died_at = Some(elapsed);
                        if m.net[n].pawn_open {
                            let ch = m.net[n].pawn_channel;
                            let seq = self.next_seq(ch);
                            out.push(update_bunch(seq, ch, &[(48, flag(true))]));
                        }
                    }
                }
                Event::ShotBot { .. } => {}
            }
        }
        // Bots place protective walls on the 512-unit grid when fighting or under fire, spending real wood.
        if building() && self.placed.len() < 256 {
            if let Some(wall_piece) = default_piece(0, 0) {
                for i in 0..m.bots.bots.len() {
                    if self.placed.len() >= 256 {
                        break;
                    }
                    let bot_id = m.bots.bots[i].id;
                    let difficulty = m.bots.difficulty_for(bot_id);
                    let reaction = super::bots::reaction(difficulty);
                    let threat = {
                        let bot = &mut m.bots.bots[i];
                        let cover_bot = bot.cover_attacker.take();
                        if !bot.alive() || bot.state.in_air() || bot.emoting(elapsed) || bot.materials[0] < PIECE_COST as u32 {
                            continue;
                        }
                        let bot_eye = (bot.pos.0, bot.pos.1, bot.pos.2 + CAPSULE_HALF_HEIGHT);
                        // Only replicate cover walls within player relevance so off-screen brawls never exhaust the 256-piece cap.
                        if super::bots::distance(bot_eye, me) > BOT_RELEVANT {
                            continue;
                        }
                        if let Some(attacker) = cover_bot {
                            (difficulty != super::gameplay::Difficulty::Easy)
                                .then(|| m.bots.get(attacker).filter(|a| a.alive()).map(|a| (a.pos.0, a.pos.1, a.pos.2 + CAPSULE_HALF_HEIGHT)))
                                .flatten()
                        } else if let State::Fighting { since } = bot.state {
                            (difficulty != super::gameplay::Difficulty::Easy
                                && elapsed >= since + reaction
                                && super::bots::distance(bot_eye, me) <= 3_500.0)
                                .then_some(me)
                        } else {
                            None
                        }
                    };
                    let Some(threat) = threat else { continue };
                    let due = m.bot_next_build.get(&bot_id).copied().unwrap_or(0.0);
                    if elapsed < due {
                        continue;
                    }
                    let (at, yaw) = bot_cover_wall(m.bots.bots[i].pos, threat);
                    if m.ground.ground_z(at.0, at.1).is_none()
                        || super::bots::distance(at, me) < 120.0
                        || self.placed.iter().any(|p| p.health > 0.0 && same_build_slot(p, wall_piece, at, yaw))
                    {
                        continue;
                    }
                    m.bots.bots[i].materials[0] -= PIECE_COST as u32;
                    m.bot_next_build.insert(bot_id, elapsed + (reaction * 2.5).max(1.2));
                    let n = self.placed.len() as u32;
                    let placed = Placed { channel: PIECE_CHANNEL + n, guid: PIECE_GUID + 2 * n, piece: wall_piece, at, yaw, mirrored: false, health: PIECE_HEALTH[0] };
                    self.placed.push(placed);
                    out.push(self.piece_bunch(&placed));
                }
            }
        }
        // Pawns: open when in range, movement and state while alive, closed a few seconds after death.
        for i in 0..m.bots.bots.len() {
            let bot = &m.bots.bots[i];
            let net = &mut m.net[i];
            if net.closed || bot.state == State::OnBus || (!net.pawn_open && !bot.alive()) {
                continue;
            }
            let pos = (bot.pos.0, bot.pos.1, bot.pos.2 + CAPSULE_HALF_HEIGHT);
            let d = super::bots::distance(pos, me);
            let mode = |s: State| -> BitWriter {
                let mut w = BitWriter::default();
                w.byte(if s.in_air() { 3 } else { 1 }); // MOVE_Falling / MOVE_Walking
                w
            };
            let air = |s: State| [(118, flag(s.in_air())), (119, flag(s.in_air())), (120, flag(s == State::Gliding))];
            if !net.pawn_open {
                if bot.alive() && d <= BOT_RELEVANT {
                    net.pawn_open = true;
                    net.last_sent = elapsed;
                    net.sent_state = Some(bot.state);
                    // The roles are the server's: Authority (3), and the client is a SimulatedProxy (1).
                    let mut props = vec![(4, role_byte(1)), (6, rep_movement(pos, bot.yaw, bot.vel)), (13, role_byte(3)), (16, obj_ref(net.ps_guid)), (28, mode(bot.state))];
                    props.extend(air(bot.state));
                    let seq = self.next_seq(net.pawn_channel);
                    out.push(actor_bunch_at(seq, net.pawn_channel, net.pawn_guid, &PAWN, None, &props, Some(pos)));
                    let outfit = &m.outfits[bot.outfit];
                    let seq = self.next_seq(net.pawn_channel);
                    out.push(update_bunch_assets_loaded(
                        seq,
                        net.pawn_channel,
                        &[&GLIDER, &COSMETIC_PICKAXE, &outfit.character],
                        &[(90, obj_ref(GLIDER.guid)), (91, obj_ref(COSMETIC_PICKAXE.guid)), (92, obj_ref(outfit.character.guid))],
                    ));
                }
                continue;
            }
            if let Some(at) = net.died_at {
                if elapsed - at >= 3.0 {
                    net.closed = true;
                    let seq = self.next_seq(net.pawn_channel);
                    out.push(close_bunch(seq, net.pawn_channel));
                    if net.weapons_open {
                        for k in 0..2 {
                            let ch = BOT_WEAPON_CHANNEL + 2 * i as u32 + k;
                            let seq = self.next_seq(ch);
                            out.push(close_bunch(seq, ch));
                        }
                    }
                }
                continue;
            }
            let want_emote: Option<&'static Asset> = bot.emoting(elapsed).then(|| match bot.personality {
                super::bots::Personality::Sweaty => &EMOTE_DANCE,
                super::bots::Personality::Goofy => &EMOTE_HOPPIN_DIH,
                _ => &EMOTE_PONY,
            });
            let mut emote_update = None;
            if net.emote_sent.map(|a| a.guid) != want_emote.map(|a| a.guid) {
                net.play_bit = !net.play_bit;
                let play_bit = net.play_bit;
                let ch = net.pawn_channel;
                match want_emote {
                    Some(montage) => {
                        net.emote_sent = Some(montage);
                        emote_update = Some((ch, montage, play_bit, false));
                    }
                    None => {
                        if let Some(prev) = net.emote_sent.take() {
                            emote_update = Some((ch, prev, play_bit, true));
                        }
                    }
                }
            }
            // Its guns, once it has them (a bot lands with nothing, `Bot::armed_from`): two weapon actors owned by its pawn (Owner 5,
            // Instigator 15, WeaponData 19, then ClientGivenTo(pawn), FortWeapon field 17 of 27), and the pawn's CurrentWeapon (47)
            // on the one in its hands. Bots used to shoot with empty hands. `RETRORA_GS_BOT_GUNS=0` leaves them out.
            let mut holds = None;
            if bot.armed() && std::env::var("RETRORA_GS_BOT_GUNS").as_deref() != Ok("0") {
                if !net.weapons_open {
                    net.weapons_open = true;
                    for (k, gun) in bot.loadout.iter().enumerate() {
                        let Some(def) = bot_weapon_def(gun.name, bot.tier) else { continue };
                        let (ch, guid) = (BOT_WEAPON_CHANNEL + 2 * i as u32 + k as u32, BOT_WEAPON_GUID + 4 * i as u32 + 2 * k as u32);
                        let seq = self.next_seq(ch);
                        out.push(weapon_actor_bunch(seq, ch, guid, def.actor_arch, def.wid, &[(5, obj_ref(net.pawn_guid)), (15, obj_ref(net.pawn_guid)), (19, obj_ref(def.wid.guid))]));
                        let mut given = BitWriter::default();
                        given.bit(true);
                        packed(&mut given, net.pawn_guid);
                        let seq = self.next_seq(ch);
                        out.push(rpc_bunch(seq, ch, 17, 27, &given));
                    }
                }
                let k = bot.loadout.iter().position(|g| g.name == bot.weapon.name).unwrap_or(0);
                if net.holding != Some(k) && bot_weapon_def(bot.loadout[k].name, bot.tier).is_some() {
                    net.holding = Some(k);
                    holds = Some(BOT_WEAPON_GUID + 4 * i as u32 + 2 * k as u32);
                }
            }
            let pawn_channel = net.pawn_channel;
            let skip_move = d > BOT_NEAR && elapsed - net.last_sent < 1.0 && holds.is_none();
            if !skip_move {
                net.last_sent = elapsed;
                let mut props = vec![(6, rep_movement(pos, bot.yaw, bot.vel))];
                if let Some(guid) = holds {
                    props.push((47, obj_ref(guid)));
                }
                if net.sent_state != Some(bot.state) {
                    let was = net.sent_state.map(|s| (s.in_air(), s == State::Gliding));
                    if was != Some((bot.state.in_air(), bot.state == State::Gliding)) {
                        props.push((28, mode(bot.state)));
                        props.extend(air(bot.state));
                    }
                    net.sent_state = Some(bot.state);
                }
                props.sort_by_key(|p| p.0);
                let seq = self.next_seq(pawn_channel);
                out.push(update_bunch(seq, pawn_channel, &props));
            }
            if let Some((ch, montage, play_bit, stop)) = emote_update {
                out.push(self.pawn_emote_bunch(ch, montage, play_bit, stop));
            }
        }
        // Players left (GameState PlayersLeft 92, TeamsLeft 93).
        let left = m.bots.alive() as u32 + u32::from(m.dead_at.is_none());
        if left != m.players_left {
            m.players_left = left;
            let seq = self.next_seq(3);
            out.push(update_bunch(seq, 3, &[(92, int32(left as i32)), (93, int32(left as i32))]));
        }
        // The last one standing: Victory Royale (ClientNotifyWon, PlayerController field 234, no parameters).
        if m.bots.alive() == 0 && m.dead_at.is_none() && m.won_at.is_none() && self.skydive_ended {
            m.won_at = Some(elapsed);
            println!("[match] victory");
            self.send_daily_progress(1, m.bots.bots.len() as i32 + 1);
            if let Some(account) = self.account.clone() {
                super::api::reward_vbucks_later(account, super::gameplay::MatchReward::Victory, format!("m{}-win", m.match_id));
            }
            let seq = self.next_seq(3);
            let mut winner = vec![(95, string_value(PLAYER_NAME))];
            if athena_player_state() {
                winner.push((GS_WINNING_TEAM, int32(PLAYER_TEAM as i32)));
                let seq = self.next_seq(4);
                out.push(update_bunch(seq, 4, &[(PS_PLACE, int32(1))]));
            }
            out.push(update_bunch(seq, 3, &winner));
            let seq = self.next_seq(2);
            out.push(rpc_bunch(seq, 2, 234, 252, &BitWriter::default()));
            // The end-of-match screen (ClientShowGameOverWidget(Win), field 228). `RETRORA_GS_NO_GAME_OVER=1` off.
            if std::env::var("RETRORA_GS_NO_GAME_OVER").is_err() {
                let seq = self.next_seq(2);
                out.push(rpc_bunch(seq, 2, 228, 252, &game_over_params(GameResult::Win)));
            }
            // The match ends: GamePhase 99 = EndGame (5), EndGameStartTime 90.
            let mut phase = BitWriter::default();
            phase.bits(5, 3);
            let seq = self.next_seq(3);
            out.push(update_bunch(seq, 3, &[(90, float(WORLD_TIME_AT_JOIN + elapsed)), (99, phase)]));
        }
        // Back to the lobby a little after the end (ClientReturnToMainMenu, field 41; its reason string left at its default).
        let back_at = m.dead_at.map(|t| t + 8.0).or(m.won_at.map(|t| t + 12.0));
        if let Some(t) = back_at {
            if elapsed >= t && !m.menu_sent && std::env::var("RETRORA_GS_STAY").is_err() {
                m.menu_sent = true;
                println!("[match] back to the lobby");
                let mut p = BitWriter::default();
                p.bit(false);
                let seq = self.next_seq(2);
                out.push(rpc_bunch(seq, 2, 41, 252, &p));
            }
        }
        self.bot_match = Some(m);
        out
    }

    /// Voice chat: the match server is what tells a client to sign in to voice and which channel to join (the client never does it on its
    /// own). Read from the 1.8.1 client: `ClientVoiceChatLogin(PlayerName, LoginToken)` (PlayerController field 239) and
    /// `ClientVoiceChatChannelJoin(PlayerName, ChannelName, JoinToken)` (field 238); each must be non-empty or the client logs
    /// `ClientVoiceChatLogin, no ...` and stops. The SDK then signs in at the services' Vivox web API (`og.rs::voice_response`) as
    /// `sip:.<name>.@fnwp.vivox.com` and joins `confctl-g-<channel>` on the SIP/RTP server (`voice.rs`), which mixes everyone in a channel.
    /// Every player on this server shares one channel (`RETRORA_VOICE_CHANNEL`, default `retrora-match`); `RETRORA_GS_NO_VOICE=1` is off.
    fn tick_voice(&mut self, elapsed: f32) -> Vec<OutBunch> {
        if std::env::var("RETRORA_GS_NO_VOICE").as_deref() == Ok("1") {
            return vec![];
        }
        // The voice SDK checks the account name itself before it sends anything: 3-63 bytes, starting and ending with a period
        // (an access-token login got `onLoginFailed ... Invalid argument` with a bare name). Vivox's own form is `.issuer-user.`.
        let name = format!(".fnwp-{}.", PLAYER_NAME.chars().filter(|c| c.is_ascii_alphanumeric()).collect::<String>().to_ascii_lowercase());
        let sip = format!("sip:{name}@fnwp.vivox.com");
        let string_param = |w: &mut BitWriter, text: &str| {
            w.bit(true); // not the default (empty) value
            w.fstring(text);
        };
        match self.voice_step {
            0 if elapsed >= 5.0 => {
                self.voice_step = 1;
                let mut p = BitWriter::default();
                string_param(&mut p, &name);
                string_param(&mut p, &vivox_token("login", &sip, None, 1));
                println!("[voice] ClientVoiceChatLogin({name})");
                let seq = self.next_seq(2);
                vec![rpc_bunch(seq, 2, 239, 252, &p)]
            }
            1 if elapsed >= 8.0 => {
                self.voice_step = 2;
                let channel = std::env::var("RETRORA_VOICE_CHANNEL").unwrap_or_else(|_| "retrora-match".into());
                let mut p = BitWriter::default();
                string_param(&mut p, &name);
                string_param(&mut p, &channel);
                string_param(&mut p, &vivox_token("join", &sip, Some(&format!("sip:confctl-g-fnwp.{channel}@fnwp.vivox.com")), 2));
                println!("[voice] ClientVoiceChatChannelJoin({name}, {channel})");
                let seq = self.next_seq(2);
                vec![rpc_bunch(seq, 2, 238, 252, &p)]
            }
            _ => vec![],
        }
    }

    /// Puts the pickaxe in the pawn's hand: the weapon actor (channel 10, guid 18) is told what it is (WeaponData 19, ItemEntryGuid
    /// A-D 20-23 = the inventory entry 1,2,3,4, WeaponLevel 24, AmmoCount 25, PrimaryAbilitySpecHandle 28) and the pawn's
    /// CurrentWeapon (47) points at it. The same bunches pressing 1 has always sent; now also sent at spawn.
    fn pickaxe_in_hand(&mut self) -> Vec<OutBunch> {
        self.equipped = true;
        let int = |v: u32| {
            let mut w = BitWriter::default();
            w.bits(v as u64, 32);
            w
        };
        let seq = self.next_seq(10);
        let data = obj_ref(PICKAXE.guid);
        let weapon = update_bunch(
            seq,
            10,
            &[(19, data), (20, int(1)), (21, int(2)), (22, int(3)), (23, int(4)), (24, int(0)), (25, int(0)), (28, int(PICKAXE_ABILITY_HANDLE as u32))],
        );
        let seq = self.next_seq(self.pawn_ch);
        let hand = update_bunch(seq, self.pawn_ch, &[(47, obj_ref(PICKAXE_ACTOR))]);
        vec![weapon, hand]
    }

    /// Hands the player's weapons to the landed pawn the way the server game mode does: the pickaxe always, and the starter rifle when
    /// there is one (`starter_rifle`). A weapon actor is told what it is (owner, item, ammo, the handle of its fire ability), then
    /// `ClientGivenTo(pawn)` (FortWeapon field 17: the client's net fields are the Actor's 0-9, then FortWeapon's in name order,
    /// ActiveAbility 10 ... ClientGivenTo 17 ... WeaponLevel 27), and the pawn's CurrentWeapon (47) points at the rifle, or else the pickaxe.
    fn hand_weapons(&mut self) -> Vec<OutBunch> {
        let int = |v: i32| {
            let mut w = BitWriter::default();
            w.bits(v as u32 as u64, 32);
            w
        };
        let mut out = Vec::new();
        let given_to: u32 = std::env::var("RETRORA_GS_GIVEN_FIELD").ok().and_then(|v| v.parse().ok()).unwrap_or(17);
        if starter_rifle() {
            let seq = self.next_seq(RIFLE_CHANNEL);
            out.push(update_bunch_assets_loaded(
                seq,
                RIFLE_CHANNEL,
                &[&RIFLE_ITEM],
                &[
                    (5, obj_ref(self.pawn_guid)),
                    (15, obj_ref(self.pawn_guid)),
                    (19, obj_ref(RIFLE_ITEM.guid)),
                    (20, int(RIFLE_GUID[0] as i32)),
                    (21, int(RIFLE_GUID[1] as i32)),
                    (22, int(RIFLE_GUID[2] as i32)),
                    (23, int(RIFLE_GUID[3] as i32)),
                    (24, int(0)),
                    (25, int(30)),
                    (28, int(RIFLE_ABILITY_HANDLE)),
                    (30, int(RIFLE_RELOAD_HANDLE)),
                ],
            ));
            let mut p = BitWriter::default();
            p.bit(true);
            packed(&mut p, self.pawn_guid);
            let seq = self.next_seq(RIFLE_CHANNEL);
            out.push(rpc_bunch(seq, RIFLE_CHANNEL, given_to, 27, &p));
        }
        // The ability system's AvatarActor (handle 17 of the PlayerState's AbilitySystemComponent, guid 103) still names the bus pawn; a
        // weapon's fire ability only activates for the pawn that is the avatar.
        if ability_system() {
            let seq = self.next_seq(4);
            out.push(subobject_bunch(seq, 4, 103, 6, "AbilitySystemComponent", &[(17, obj_ref(self.pawn_guid))]));
        }
        let held = if starter_rifle() { RIFLE_ACTOR } else { PICKAXE_ACTOR };
        let seq = self.next_seq(self.pawn_ch);
        out.push(update_bunch(seq, self.pawn_ch, &[(47, obj_ref(held))]));
        println!("[match] weapons handed to the pawn (guid {}, rifle {}): ClientGivenTo field {given_to}", self.pawn_guid, starter_rifle());
        // The pickaxe too: owned by the warmup pawn until now, and never handed to a pawn (its melee ability needs one).
        // Its full weapon properties first (WeaponData 19, ItemEntryGuid 20-23, level 24, ammo 25, Primary 28), as for every other
        // weapon: handed over without them, the client had no ability to bind to its fire input.
        let seq = self.next_seq(10);
        out.push(update_bunch(
            seq,
            10,
            &[
                (5, obj_ref(self.pawn_guid)),
                (15, obj_ref(self.pawn_guid)),
                (19, obj_ref(PICKAXE.guid)),
                (20, int(1)),
                (21, int(2)),
                (22, int(3)),
                (23, int(4)),
                (24, int(0)),
                (25, int(0)),
                (28, int(PICKAXE_ABILITY_HANDLE)),
            ],
        ));
        let mut p = BitWriter::default();
        p.bit(true);
        packed(&mut p, self.pawn_guid);
        let seq = self.next_seq(10);
        out.push(rpc_bunch(seq, 10, given_to, 27, &p));
        out
    }

    /// Opens every building foundation of the levels the map keeps loaded (channels 500+), so the client streams their buildings in: each
    /// is sent with its `LevelToStream` (the first of its `AdditionalWorlds`) plus `RETRORA_GS_POI_PROPS` (`handle=bit,...`). Later
    /// builds use bServerStreamedInLevel instead (Project Reboot 3.0's ShowFoundation, BSD-3, was the hint that foundations are the
    /// server's job); 1.8.1 has only LevelToStream.
    fn show_foundations(&mut self) -> Vec<OutBunch> {
        let spec = std::env::var("RETRORA_GS_POI_PROPS").unwrap_or_else(|_| FOUNDATION_PROPS.to_string());
        let mut props: Vec<(u32, bool)> = spec
            .split(',')
            .filter_map(|kv| kv.split_once('='))
            .filter_map(|(h, v)| Some((h.trim().parse().ok()?, v.trim() == "1")))
            .collect();
        props.sort_by_key(|p| p.0);
        let mut streamed = 0;
        let mut guids = StaticGuids::new(5001);
        let mut out = Vec::new();
        let foundations: Vec<MapActor> = map_actors("foundation").into_iter().filter(|a| a.always_loaded).collect();
        for (i, f) in foundations.iter().enumerate() {
            let (level, _) = guids.level(&f.package);
            self.level_names.insert(level.2, (f.package.clone(), f.world.clone()));
            let guid = guids.actor();
            let channel = 500 + i as u32;
            let mut p: Vec<(u32, BitWriter)> = props.iter().map(|(h, v)| (*h, flag(*v))).collect();
            if let Some(world) = f.streams.first() {
                p.push((FOUNDATION_LEVEL_TO_STREAM, fname_value(&level_to_stream(world, i))));
                streamed += 1;
            }
            let seq = self.next_seq(channel);
            out.push(static_actor_bunch(seq, channel, f, guid, level, &p));
        }
        println!("[poi] {} building foundations shown, {streamed} streaming a level (props {spec})", foundations.len());
        // Chests (channels 760+) and ammo boxes (890+) of the same levels, from the same guid allocator (one guid per level object).
        if std::env::var("RETRORA_GS_NO_CHESTS").is_err() {
            for (kind, base) in [("chest", 760u32), ("ammobox", 890)] {
                let list: Vec<MapActor> = map_actors(kind).into_iter().filter(|a| a.always_loaded && a.world_at.is_some()).collect();
                for (i, a) in list.into_iter().enumerate() {
                    let (level, _) = guids.level(&a.package);
                    self.level_names.insert(level.2, (a.package.clone(), a.world.clone()));
                    let guid = guids.actor();
                    let channel = base + i as u32;
                    let seq = self.next_seq(channel);
                    out.push(static_actor_bunch(seq, channel, &a, guid, level, &[(1, flag(false))]));
                    self.containers.push(Container { guid, channel, actor: a, searched: false });
                }
            }
            println!("[loot] {} chests and ammo boxes opened", self.containers.len());
        }
        self.foundation_guids = Some(guids);
        out
    }

    /// The player searched a chest or an ammo box (ServerAttemptInteract): loot drops beside it - a chest a weapon (rarer ones more
    /// often than on the floor) and ammo for it, an ammo box two stacks of ammo - and it is marked searched (it opens, and cannot be
    /// searched again).
    fn search_container(&mut self, guid: u32) -> Vec<OutBunch> {
        let Some(i) = self.containers.iter().position(|c| c.guid == guid) else {
            println!("[loot] interact with guid {guid}: not a chest or ammo box");
            return vec![];
        };
        if self.containers[i].searched {
            return vec![];
        }
        self.containers[i].searched = true;
        let c = self.containers[i].clone();
        let Some(at) = c.actor.world_at else { return vec![] };
        if let Some(shared) = self.shared.as_mut() {
            shared.interact_near.push(at);
        }
        let mut out = Vec::new();
        let mut rng = super::bots::Rng::new(guid as u64 * 7919 + 1);
        let table = floor_loot_weapons();
        let drop = |dx: f32, dy: f32| (at.0 + dx, at.1 + dy, at.2 + 40.0);
        if c.actor.kind == "chest" {
            // Chests favour better weapons: rarity weights inverted halfway (C 4, UC 6, R 8, VR 5, SR 2).
            let weighted: Vec<(WeaponDef, u32)> = table
                .iter()
                .map(|(w, _)| (*w, match w.rarity { "C" => 4, "UC" => 6, "R" => 8, "VR" => 5, "SR" => 2, _ => 3 }))
                .collect();
            let total: u32 = weighted.iter().map(|t| t.1).sum();
            let mut pick = (rng.unit() * total as f32) as u32;
            if let Some((w, _)) = weighted.iter().find(|t| {
                if pick < t.1 {
                    true
                } else {
                    pick -= t.1;
                    false
                }
            }) {
                out.push(self.spawn_pickup_with(w.wid, 1, w.clip, drop(80.0, 0.0), true));
                if let Some(ammo) = w.ammo {
                    out.push(self.spawn_pickup_with(ammo, w.clip.max(6) * 2, 0, drop(80.0, 60.0), true));
                }
                println!("[loot] chest searched: {}", w.wid.name);
            }
            self.count_daily("interact_athena_treasurechest", 1);
        } else {
            let ammo = &weapon_catalog().1;
            for n in 0..2 {
                if let Some(a) = ammo.get((rng.unit() * ammo.len() as f32) as usize % ammo.len().max(1)) {
                    out.push(self.spawn_pickup_with(a, 20, 0, drop(60.0, -40.0 + 80.0 * n as f32), true));
                }
            }
            println!("[loot] ammo box searched");
            self.count_daily("interact_athena_ammobox", 1);
        }
        // BuildingContainer (chest and ammo box alike, from the client's RepLayout, v71): bAlreadySearched 59, SearchAnimationCount 65
        // (a uint32 the client plays the opening animation on when it changes).
        let mut count = BitWriter::default();
        count.bits(1, 32);
        let seq = self.next_seq(c.channel);
        out.push(update_bunch(seq, c.channel, &[(59, flag(true)), (65, count)]));
        out
    }

    /// Sends bunches several to a packet.
    fn send_batched(&mut self, bunches: Vec<OutBunch>) -> Vec<Vec<u8>> {
        let mut packets = Vec::new();
        let mut group: Vec<OutBunch> = Vec::new();
        let mut bits = 0;
        for b in bunches {
            let size = b.data.len_bits() + 80;
            if !group.is_empty() && bits + size > BATCH_BITS {
                packets.extend(self.send(&[], std::mem::take(&mut group)));
                bits = 0;
            }
            bits += size;
            group.push(b);
        }
        if !group.is_empty() {
            packets.extend(self.send(&[], group));
        }
        packets
    }
}

// ---- Admin panel (Insert in the game unless changed at admin.retrora.org; the helper shows `http://127.0.0.1:7778/admin`) -------------------------------------------------
// The match server's control port (loopback only, `RETRORA_GS_CONTROL`, default 7778) serves the panel page and queues what is
// clicked; the connection applies it at its next tick, and only when the player's account is an admin (the owner, or an account
// with the admin flag). The account comes from the game's AuthTicket, looked up at the services (`GET /retrora/whois`).

/// What the panel can do.
#[derive(Clone, Debug, PartialEq)]
pub enum AdminCmd {
    /// One of the PlayerController's replicated cheat flags: fly 47, ghost 48, infinite ammo 49, build free 31, no cooldown 51.
    Toggle(&'static str),
    God,
    Heal,
    Give(String),
    Teleport(f32, f32),
    /// To an exact place (a chest's floor).
    TeleportAt(f32, f32, f32),
    Win,
    /// 999 wood, stone and metal.
    Mats,
    /// The bus leaves now (the warmup ends).
    Bus,
    /// The storm stops hurting the player (and on again).
    Storm,
    /// Bots stop fighting (and back).
    Peaceful,
    /// To a chest nobody has searched yet, anywhere on the island.
    Chest,
}

/// The cheat flags the panel toggles: (key, label, PlayerController replication handle).
pub const ADMIN_FLAGS: [(&str, &str, u32); 5] = [
    ("fly", "Fly", 47),
    ("ghost", "Ghost (no collision)", 48),
    ("ammo", "Infinite ammo", 49),
    ("build", "Infinite materials (building is free)", 31),
    ("cooldown", "No cooldowns", 51),
];

static ADMIN_QUEUE: std::sync::Mutex<Vec<AdminCmd>> = std::sync::Mutex::new(Vec::new());
/// What the panel shows: (account, is admin, flags on, god mode, last message).
static ADMIN_STATUS: std::sync::Mutex<(String, bool, Vec<&'static str>, bool, String)> = std::sync::Mutex::new((String::new(), false, Vec::new(), false, String::new()));

/// Parses a panel request path (`/admin/do?a=fly`, `?a=give&w=Shotgun`, `?a=tp&x=1&y=2`) into a command.
pub fn parse_admin_request(path: &str) -> Option<AdminCmd> {
    let query = path.split_once('?')?.1;
    let get = |k: &str| query.split('&').find_map(|kv| kv.split_once('=').filter(|(key, _)| *key == k).map(|(_, v)| v.replace('+', " ").replace("%20", " ")));
    match get("a")?.as_str() {
        "god" => Some(AdminCmd::God),
        "heal" => Some(AdminCmd::Heal),
        "win" => Some(AdminCmd::Win),
        "give" => Some(AdminCmd::Give(get("w").unwrap_or_default())),
        "tp" => Some(AdminCmd::Teleport(get("x")?.trim().parse().ok()?, get("y")?.trim().parse().ok()?)),
        "mats" => Some(AdminCmd::Mats),
        "bus" => Some(AdminCmd::Bus),
        "storm" => Some(AdminCmd::Storm),
        "peaceful" => Some(AdminCmd::Peaceful),
        "chest" => Some(AdminCmd::Chest),
        flag => ADMIN_FLAGS.iter().find(|f| f.0 == flag).map(|f| AdminCmd::Toggle(f.0)),
    }
}

/// How far above the map's ground a panel teleport puts the player (they land on the game's own collision).
const ADMIN_TELEPORT_DROP: f32 = 1_500.0;

/// The panel's weapons: (label, a part of the weapon's item name).
const ADMIN_WEAPONS: [(&str, &str); 10] = [
    ("Assault rifle (legendary)", "Assault_AutoHigh_Athena_SR"),
    ("Assault rifle (burst)", "Assault_Surgical_Athena_R"),
    ("Scavenger (epic)", "Pistol_Scavenger_Athena_VR"),
    ("Pump shotgun", "Shotgun_Standard_Athena_UC"),
    ("Tactical shotgun", "Shotgun_SemiAuto_Athena_VR"),
    ("SMG", "Pistol_AutoHeavy_Athena_R"),
    ("Pistol", "Pistol_SemiAuto_Athena_UC"),
    ("Sniper (bolt)", "Sniper_BoltAction_Scope_Athena_SR"),
    ("Rocket launcher", "Launcher_Rocket_Athena_SR"),
    ("Minigun", "Pistol_Gatling_Athena_SR"),
];

/// The panel's places: the island's named spots, each the middle of its level's loot (`data/map-actors-1.8.1.json`'s chests and floor
/// loot, by package; the earlier presets agree within 2,000 units). Unnamed in Season 1's map are given their level's own name.
const ADMIN_PLACES: [(&str, i32, i32); 15] = [
    ("Anarchy Acres", 104960, -18432),
    ("Wailing Woods", 86020, 57824),
    ("Loot Lake", 70064, -43008),
    ("Lonely Lodge", 53320, 71684),
    ("Dusty Depot", 46104, -4048),
    ("Retail Row", 26118, 45488),
    ("Greasy Grove", 4558, -100372),
    ("Fatal Fields", -33792, 1536),
    ("Moisty Mire", -39056, 57584),
    ("Flush Factory", -63392, -63592),
    ("Container yard", 57840, 32864),
    ("RV park", 34048, 61440),
    ("Prison", -25742, 41908),
    ("Island centre", 32512, -24192),
    ("Spawn island", -124946, -115866),
];

/// The panel page: plain HTML and links (the helper's web control is the old IE engine: no scripts needed).
fn admin_page() -> String {
    let (account, admin, on, god, message) = ADMIN_STATUS.lock().map(|g| g.clone()).unwrap_or_default();
    let mut h = String::from("<!DOCTYPE html><html><head><meta http-equiv='X-UA-Compatible' content='IE=edge'><title>Retrora admin</title><style>\
        body{margin:0;background:#0b0d15;color:#e9ebf5;font:14px Segoe UI,Arial,sans-serif;padding:14px}h1{font-size:18px;margin:0 0 4px}\
        .who{color:#9aa0b8;margin-bottom:10px}h2{font-size:12px;letter-spacing:1px;color:#a078f0;margin:14px 0 6px}\
        a.b{display:block;padding:8px 10px;margin:4px 0;background:#10131e;border:1px solid #1c2030;color:#e9ebf5;text-decoration:none}\
        a.on{border-color:#3ec28f;color:#3ec28f}.msg{color:#3ec28f;margin:6px 0;padding:6px 8px;border:1px solid #1d3b30}\
        form.tp{margin:4px 0;padding:6px 8px;background:#10131e;border:1px solid #1c2030}form.tp input{background:#0b0d15;color:#e9ebf5;border:1px solid #2a2f45;padding:3px}.bad{color:#e0536a}.k{color:#636984;font-size:12px;margin-top:12px}\
        </style></head><body><h1>Retrora admin</h1>");
    if account.is_empty() {
        h.push_str("<div class='who bad'>No player in a match on this server yet.</div>");
    } else if !admin {
        h.push_str(&format!("<div class='who bad'>{} is not an admin account.</div>", html_escape(&account)));
    } else {
        h.push_str(&format!("<div class='who'>Signed in as {} (admin)</div>", html_escape(&account)));
        if !message.is_empty() {
            h.push_str(&format!("<div class='msg'>{}</div>", html_escape(&message)));
        }
        let toggle = |h: &mut String, key: &str, label: &str, is_on: bool| {
            h.push_str(&format!("<a class='b{}' href='/admin/do?a={key}'>{label}: {}</a>", if is_on { " on" } else { "" }, if is_on { "ON" } else { "off" }));
        };
        h.push_str("<h2>PLAYER</h2>");
        toggle(&mut h, "god", "God mode", god);
        h.push_str("<a class='b' href='/admin/do?a=heal'>Full health and shield</a><a class='b' href='/admin/do?a=mats'>Max materials (999 wood, stone and metal)</a>");
        for (key, label, _) in ADMIN_FLAGS {
            toggle(&mut h, key, label, on.contains(&key));
        }
        h.push_str("<h2>GIVE</h2>");
        for (label, part) in ADMIN_WEAPONS {
            h.push_str(&format!("<a class='b' href='/admin/do?a=give&w={part}'>{label}</a>"));
        }
        h.push_str("<h2>TELEPORT</h2><form class='tp' method='get' action='/admin/do'><input type='hidden' name='a' value='tp'>X <input name='x' size='7'> Y <input name='y' size='7'> <button>Go</button></form>");
        h.push_str("<a class='b' href='/admin/do?a=chest'>To a chest nobody has searched</a>");
        for (label, x, y) in ADMIN_PLACES {
            h.push_str(&format!("<a class='b' href='/admin/do?a=tp&x={x}&y={y}'>{label}</a>"));
        }
        h.push_str("<h2>MATCH</h2><a class='b' href='/admin/do?a=bus'>Start the bus now (end the warmup)</a>");
        toggle(&mut h, "storm", "Storm hurts you", !on.contains(&"nostorm"));
        toggle(&mut h, "peaceful", "Bots peaceful", on.contains(&"peaceful"));
        h.push_str("<a class='b' href='/admin/do?a=win'>Eliminate every bot (win)</a>");
    }
    h.push_str("<div class='k'>The admin key (Insert unless changed) or Esc closes this panel.</div></body></html>");
    h
}

fn html_escape(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('\'', "&#39;")
}

/// The control port: the panel page and its actions, to loopback callers only.
fn serve_admin_control() {
    let port: u16 = std::env::var("RETRORA_GS_CONTROL").ok().and_then(|v| v.parse().ok()).unwrap_or(7778);
    let Ok(listener) = std::net::TcpListener::bind(("127.0.0.1", port)) else {
        println!("[admin] control port {port} is taken; no admin panel");
        return;
    };
    println!("[admin] panel on http://127.0.0.1:{port}/admin");
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { continue };
            use std::io::{Read, Write};
            let mut buf = [0u8; 2048];
            let Ok(n) = stream.read(&mut buf) else { continue };
            let request = String::from_utf8_lossy(&buf[..n]).to_string();
            let path = request.lines().next().and_then(|l| l.split_whitespace().nth(1)).unwrap_or("/").to_string();
            // The helper asks this before it opens the panel, so the key stays the game's for everyone who is not an admin.
            if path.starts_with("/admin/am-i") {
                let admin = ADMIN_STATUS.lock().map(|g| g.1).unwrap_or(false);
                let body = if admin { "yes" } else { "no" };
                let _ = write!(stream, "HTTP/1.1 200 OK\r\ncontent-type: text/plain\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}", body.len());
                continue;
            }
            if path.starts_with("/admin/do") {
                if let Some(cmd) = parse_admin_request(&path) {
                    println!("[admin] queued {cmd:?}");
                    if let Ok(mut q) = ADMIN_QUEUE.lock() {
                        q.push(cmd);
                    }
                }
                // Back to the panel once the match server has had a tick to apply it.
                std::thread::sleep(std::time::Duration::from_millis(350));
            }
            let body = admin_page();
            let response = format!("HTTP/1.1 200 OK\r\ncontent-type: text/html; charset=utf-8\r\ncache-control: no-store\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}", body.len());
            let _ = stream.write_all(response.as_bytes());
        }
    });
}

pub(crate) fn valid_match_ticket(ticket: &str) -> bool {
    (1..=1024).contains(&ticket.len()) && ticket.bytes().all(|byte| byte.is_ascii_graphic())
}

/// The account behind the game's AuthTicket (the services' `GET /retrora/whois`, plain content port on loopback).
pub(crate) fn whois(ticket: &str, winterfest: bool) -> Option<String> {
    use std::io::{Read, Write};
    if !valid_match_ticket(ticket) {
        return None;
    }
    let port: u16 = std::env::var("RETRORA_OG_CONTENT_HTTP").ok().and_then(|v| v.parse().ok()).unwrap_or(8455);
    let mut s = std::net::TcpStream::connect_timeout(&std::net::SocketAddr::from(([127, 0, 0, 1], port)), std::time::Duration::from_secs(1)).ok()?;
    s.set_read_timeout(Some(std::time::Duration::from_secs(2))).ok()?;
    // One write: the content server reads the request once, and `write!` would send it in pieces (the token arriving after that read).
    let path = if winterfest { "/retrora/whois/28.01" } else { "/retrora/whois" };
    s.write_all(format!("GET {path} HTTP/1.0\r\nAuthorization: bearer {ticket}\r\n\r\n").as_bytes()).ok()?;
    let mut out = String::new();
    s.read_to_string(&mut out).ok()?;
    if !out.starts_with("HTTP/1.1 200") {
        return None;
    }
    out.split("\r\n\r\n").nth(1).map(|b| b.trim().to_string()).filter(|b| !b.is_empty())
}

/// Whether an account may use the admin panel: the owner, an account with the admin flag in the database, or one named in
/// `RETRORA_GS_ADMINS` (comma-separated).
fn is_admin_account(name: &str) -> bool {
    if std::env::var("RETRORA_PANEL_FOR_PLAYERS").as_deref() == Ok("1") && !name.trim().is_empty() {
        return true;
    }
    if crate::db::is_owner(name) {
        return true;
    }
    if std::env::var("RETRORA_GS_ADMINS").map(|v| v.split(',').any(|a| a.trim().eq_ignore_ascii_case(name))).unwrap_or(false) {
        return true;
    }
    crate::open_db().ok().and_then(|db| crate::db::account_by_name(&db, name).ok().flatten()).map(|a| a.is_admin).unwrap_or(false)
}

impl Conn {
    /// Whether a silent client left on purpose (Leave Match), rather than losing the connection.
    fn left_on_purpose(&self) -> bool {
        self.heard.asked_to_leave
    }

    /// Why a client that has been silent `quiet` seconds probably went quiet: where it was in the match, its last RPC, how long
    /// since its last move, and how many reliable bunches it had not acknowledged (a large number is the server's sends piling up).
    fn silence_report(&self, quiet: f32) -> String {
        let into = self.joined_at.map_or(0.0, |j| j.elapsed().as_secs_f32());
        let heard_at = into - quiet;
        let cause = if self.heard.asked_to_leave {
            "it asked to leave the match (ServerReturnToMainMenu)".to_string()
        } else if self.heard.tick_panics > 0 {
            format!("the server's match tick panicked {} time(s) for it, so updates stopped", self.heard.tick_panics)
        } else {
            match self.heard.last_move_at {
                Some(m) if self.skydive_ended && heard_at - m > 10.0 => format!("its pawn sent no move for {:.0} s before it went quiet", heard_at - m),
                None if self.jumped_at.is_some() => "its pawn never sent a move".to_string(),
                _ => "no cause seen on the server".to_string(),
            }
        };
        let last_rpc = self.heard.last_rpc.map_or("none".to_string(), |(ch, field)| format!("ch{ch} field {field}"));
        let pawn = self.pawn_at.map_or("unknown".to_string(), |p| format!("({:.0}, {:.0}, {:.0})", p.0, p.1, p.2));
        format!(
            "stage {}, {into:.0} s into the match; {cause}; last RPC {last_rpc}; pawn at {pawn}; {} reliable bunch(es) unacknowledged",
            self.stage,
            self.unacked.len()
        )
    }
}

/// Seconds since a client was last heard from (0 for one never heard).
fn quiet_secs(last_heard: &std::collections::HashMap<std::net::SocketAddr, std::time::Instant>, addr: &std::net::SocketAddr, now: std::time::Instant) -> f32 {
    last_heard.get(addr).map_or(0.0, |t| now.duration_since(*t).as_secs_f32())
}

/// The message a caught panic carried.
fn panic_text(payload: &(dyn std::any::Any + Send)) -> String {
    payload.downcast_ref::<&str>().map(|s| s.to_string()).or_else(|| payload.downcast_ref::<String>().cloned()).unwrap_or_else(|| "(no message)".to_string())
}

/// True when reliable bunches are piling up while the client is still talking: the usual shape before
/// "connection to the host has been lost" from ack starvation (not Leave Match, not a silent hang).
fn ack_starvation_should_warn(unacked: usize, quiet_secs: f32) -> bool {
    quiet_secs <= 5.0 && unacked >= 500
}

pub fn run(args: &[String]) -> Result<(), Box<dyn std::error::Error>> {
    let port: u16 = args.first().and_then(|p| p.parse().ok()).or_else(|| std::env::var("RETRORA_GAME_PORT").ok().and_then(|p| p.parse().ok())).unwrap_or(7777);
    let winterfest = crate::match_family::from_env_or_active_build() == crate::match_family::MatchFamily::Winterfest28;
    let offline = std::env::var("RETRORA_EMBEDDED_OFFLINE").as_deref() == Ok("1");
    let startup_probe = (offline && winterfest) || std::env::var("RETRORA_GS_BEACON_STARTUP_ACK").as_deref() == Ok("1");
    let host = if offline { "127.0.0.1" } else { "0.0.0.0" };
    let socket = UdpSocket::bind((host, port))?;
    socket.set_read_timeout(Some(std::time::Duration::from_millis(8)))?;
    // 28.01 probes the session's beacon port before it travels to the match server, and times out
    // before Helios loads when nothing answers (docs/netcode-28.01-gap.md). 1.8.1 never probes one,
    // so the listener only starts for a Winterfest build or an explicitly configured beacon port.
    if winterfest || std::env::var("RETRORA_WINTERFEST_BEACON_PORT").is_ok() {
        let beacon_port = crate::beacon::configured_port();
        if let Err(error) = crate::beacon::spawn(beacon_port, offline, startup_probe) {
            let message = format!("Cannot start the 28.01 content beacon on UDP {beacon_port}: {error}");
            if winterfest {
                return Err(std::io::Error::new(error.kind(), message).into());
            }
            eprintln!("[beacon] {message}");
        }
    }
    serve_admin_control();
    if std::env::var("RETRORA_GS_WEB").as_deref() != Ok("0") {
        super::webmatch::serve(std::env::var("RETRORA_GS_WEB_PORT").ok().and_then(|v| v.parse().ok()).unwrap_or(7790));
    }
    // The packet dump is a debugging aid, kept in a file only when asked for (`RETRORA_GS_CAPTURE=1`): the launcher starts this
    // server on a player's PC for local play, and appending every datagram there grew the file without end (337 MB on the
    // owner's PC, 2026-10-23). The launcher keeps the event lines from stdout in logs\gameserver.log either way.
    let mut log = if std::env::var("RETRORA_GS_CAPTURE").as_deref() == Ok("1") {
        println!("game server listening on UDP {port}; every datagram is printed and appended to gameserver-capture.txt");
        Some(std::fs::OpenOptions::new().create(true).append(true).open("gameserver-capture.txt")?)
    } else {
        println!("game server listening on UDP {port}");
        None
    };
    let mut buf = vec![0u8; 65536];
    let mut count = 0u64;
    let started = std::time::Instant::now();
    let mut conns: std::collections::HashMap<std::net::SocketAddr, Conn> = std::collections::HashMap::new();
    let mut ue5_startup = crate::beacon::GameStartup::default();
    // When each client was last heard from, and which ones have already been reported as quiet: a client whose screen says
    // "connection to the host has been lost" simply stops sending, and without this the server ticked the dead connection forever
    // and `gameserver.log` showed nothing about the drop. Logging when and at what match stage a client goes silent makes the next
    // such match say why.
    let mut last_heard: std::collections::HashMap<std::net::SocketAddr, std::time::Instant> = std::collections::HashMap::new();
    let mut reported_quiet: std::collections::HashSet<std::net::SocketAddr> = std::collections::HashSet::new();
    // Ack starvation shows up before the client goes silent: the server keeps hearing moves while reliable bunches pile up
    // unacked, then the client times out ("connection to the host has been lost"). One warning at the threshold is enough.
    let mut reported_ack_starvation: std::collections::HashSet<std::net::SocketAddr> = std::collections::HashSet::new();
    let secret: [u8; 32] = rand::random();
    let mut last_tick = std::time::Instant::now();
    // `RETRORA_GS_LOSE=n`: drop n percent of the match packets sent, as the internet does (a test of resending on one PC).
    let lose: u64 = std::env::var("RETRORA_GS_LOSE").ok().and_then(|v| v.parse().ok()).unwrap_or(0).min(90);
    let mut dice = super::bots::Rng::new(started.elapsed().as_nanos() as u64 | 1);
    let lost = |dice: &mut super::bots::Rng| lose > 0 && dice.next_u64() % 100 < lose;
    loop {
        // The match clock runs on time, not on traffic: a client that keeps sending would otherwise starve it.
        if last_tick.elapsed() >= std::time::Duration::from_millis(16) {
            last_tick = std::time::Instant::now();
            let now = std::time::Instant::now();
            // Drop a client that has been silent for 30 s (it is gone; the match should stop ticking it), or 5 s once it has asked to
            // leave, and the moment one first goes quiet past 5 s, say so with the likely cause - that is the line that explains a
            // "connection lost" screen, and tells it apart from a player who chose Leave Match.
            let gone: Vec<std::net::SocketAddr> =
                conns.iter().filter(|(a, c)| quiet_secs(&last_heard, a, now) > if c.left_on_purpose() { 5.0 } else { 30.0 }).map(|(a, _)| *a).collect();
            for addr in gone {
                if let Some(conn) = conns.remove(&addr) {
                    let quiet = quiet_secs(&last_heard, &addr, now);
                    if conn.left_on_purpose() {
                        println!("[conn] {addr} left the match: silent for {quiet:.0} s after Leave Match ({})", conn.silence_report(quiet));
                    } else {
                        println!("[conn] {addr} dropped: silent for {quiet:.0} s ({}); its screen said \"connection to the host has been lost\"", conn.silence_report(quiet));
                    }
                }
                last_heard.remove(&addr);
                reported_quiet.remove(&addr);
                reported_ack_starvation.remove(&addr);
            }
            for (addr, conn) in conns.iter_mut() {
                let quiet = quiet_secs(&last_heard, addr, now);
                if quiet > 5.0 && reported_quiet.insert(*addr) {
                    println!("[conn] {addr} has sent nothing for {quiet:.0} s ({})", conn.silence_report(quiet));
                }
                if ack_starvation_should_warn(conn.unacked.len(), quiet) && reported_ack_starvation.insert(*addr) {
                    println!(
                        "[conn] {addr} ack starvation: {} reliable bunch(es) unacknowledged while still hearing it ({})",
                        conn.unacked.len(),
                        conn.silence_report(quiet)
                    );
                }
                if conn.unacked.len() < 100 {
                    reported_ack_starvation.remove(addr);
                }
                let packets = match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| conn.tick())) {
                    Ok(packets) => packets,
                    Err(payload) => {
                        conn.heard.tick_panics += 1;
                        let n = conn.heard.tick_panics;
                        if n == 1 || n % 100 == 0 {
                            println!("[conn] {addr} match tick panicked ({n} so far, stage {}): {}; nothing sent this tick", conn.stage, panic_text(payload.as_ref()));
                        }
                        Vec::new()
                    }
                };
                for p in packets {
                    if !lost(&mut dice) {
                        let _ = socket.send_to(&p, addr);
                    }
                }
            }
        }
        let (n, from) = match socket.recv_from(&mut buf) {
            Ok(v) => v,
            Err(e) if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) => continue,
            // Windows reports an ICMP "port unreachable" from an earlier send as a receive error; ignore it.
            Err(e) if e.kind() == std::io::ErrorKind::ConnectionReset => continue,
            Err(e) => return Err(e.into()),
        };
        count += 1;
        match ue5_startup.receive(&socket, &buf[..n], from, &secret, started.elapsed().as_secs_f64(), startup_probe) {
            Ok(true) => continue,
            Ok(false) => {}
            Err(error) => {
                eprintln!("[match:28.01] Could not send startup response to {from}: {error}");
                continue;
            }
        }
        // Heard from this client: it is not the one that drops. Clearing the quiet mark lets a client that was briefly silent (a
        // hitch, a packet lost) be reported again if it goes quiet a second time. Ack-starvation stays set until unacked drains.
        last_heard.insert(from, std::time::Instant::now());
        reported_quiet.remove(&from);
        let mut entry = format!("#{count} {n} bytes from {from}\n{}", hex_dump(&buf[..n], 256));
        let handshake = parse_handshake(&buf[..n]);
        if let Some(h) = &handshake {
            entry.push_str(&format!("  handshake: restart={} timestamp={} cookie={:02x?}\n", h.restart, h.timestamp, h.cookie));
            // Stage 2: answer the client's first packet (zero timestamp and cookie) with a challenge; a packet that
            // already carries our cookie is logged so its shape can be read from the capture.
            if h.timestamp == 0.0 && h.cookie.iter().all(|b| *b == 0) {
                let stamp = started.elapsed().as_secs_f32().max(1.5);
                let reply = build_handshake(false, stamp, &cookie_for(&secret, &from.to_string(), stamp));
                let _ = socket.send_to(&reply, from);
                entry.push_str(&format!("  -> sent challenge ({} bytes): {:02x?}\n", reply.len(), reply));
            } else if h.cookie == cookie_for(&secret, &from.to_string(), h.timestamp) {
                // A valid response: acknowledge it. Read from the client's own handler (RVA 0x22d557f): a handshake
                // packet whose timestamp is NEGATIVE is the ack, and the first two 14-bit words of its cookie seed
                // the connection's packet sequence numbers (it calls `InitSequence` with them).
                let reply = build_handshake(false, -1.0, &h.cookie);
                let _ = socket.send_to(&reply, from);
                conns.insert(from, Conn::new(&h.cookie));
                entry.push_str(&format!("  -> valid response; sent ack ({} bytes): {:02x?}\n", reply.len(), reply));
            }
        } else if n > 0 && !conns.contains_key(&from) {
            // UE5 / other families may use a different StatelessConnect layout; keep the bytes for the next pass.
            entry.push_str(&format!(
                "  non-4.16-handshake {} bytes from new peer (family hint {}); capture for UE5 layout\n",
                n,
                crate::match_family::from_env_or_active_build().label()
            ));
        }
        if handshake.is_none() {
            if let Some(conn) = conns.get_mut(&from) {
                // A bug in one packet's handling must not take the whole game server down.
                let (replies, text) = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| conn.handle(&buf[..n])))
                    .unwrap_or_else(|_| (vec![], "  (panic while handling this packet; ignored)
".to_string()));
                entry.push_str(&text);
                for r in replies {
                    if !lost(&mut dice) {
                        let _ = socket.send_to(&r, from);
                    }
                }
            }
        }
        print!("{entry}");
        if let Some(log) = log.as_mut() {
            let _ = log.write_all(entry.as_bytes());
            let _ = log.flush();
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn built_cover_blocks_walking_through_walls_but_not_floors() {
        struct Flat;
        impl super::super::bots::Ground for Flat {
            fn ground_z(&self, _: f32, _: f32) -> Option<f32> { Some(0.0) }
            fn line_of_sight(&self, _: (f32, f32, f32), _: (f32, f32, f32)) -> bool { true }
            fn random_land(&self, _: &mut super::super::bots::Rng) -> (f32, f32) { (0.0, 0.0) }
        }
        let wall = super::Placed {
            channel: super::PIECE_CHANNEL,
            guid: super::PIECE_GUID,
            piece: super::default_piece(0, 0).unwrap(),
            at: (512.0, 256.0, 0.0),
            yaw: 90.0,
            mirrored: false,
            health: super::PIECE_HEALTH[0],
        };
        let cover = super::BuiltCover { inner: &Flat, pieces: &[wall] };
        assert!(!super::super::bots::Ground::can_walk(&cover, (450.0, 256.0, 0.0), (570.0, 256.0, 0.0)));
        let floor = super::Placed { piece: super::default_piece(1, 0).unwrap(), yaw: 0.0, ..wall };
        let floor_cover = super::BuiltCover { inner: &Flat, pieces: &[floor] };
        assert!(super::super::bots::Ground::can_walk(&floor_cover, (512.0, 200.0, 0.0), (512.0, 500.0, 0.0)));
    }

    /// A dual move (an older move, then the newest) is acknowledged by its newest time stamp; acknowledging the older one
    /// left the newest saved on the client, which then piled up saved moves.
    /// The emote key sends the equipped emote's item definition by path (`ServerPlayEmoteItem`, PlayerController field 176).
    /// The weak spot sits on the hit surface, 30-70 units from the hit, a little out from it; its actor faces out of the surface.
    #[test]
    fn a_weak_spot_sits_on_the_surface_near_the_hit() {
        use super::*;
        for (normal, roll) in [((1.0, 0.0, 0.0), 7u64), ((0.0, -1.0, 0.0), 12_345), ((0.0, 0.0, 1.0), 999_999), ((0.6, 0.8, 0.0), 42)] {
            let hit = (-70_944.0, -35_297.0, 2_067.0);
            let at = weak_spot_place(hit, normal, roll);
            let d = (at.0 - hit.0, at.1 - hit.1, at.2 - hit.2);
            let out = d.0 * normal.0 + d.1 * normal.1 + d.2 * normal.2;
            assert!((out - 2.0).abs() < 0.01, "{normal:?}: {out}");
            let along = ((d.0 * d.0 + d.1 * d.1 + d.2 * d.2) - out * out).sqrt();
            assert!((29.9..=70.1).contains(&along), "{normal:?}: {along}");
        }
        assert_eq!(facing((1.0, 0.0, 0.0)), (0.0, 0.0));
        let (pitch, yaw) = facing((0.0, -1.0, 0.0));
        assert!(pitch.abs() < 0.01 && (yaw + 90.0).abs() < 0.01);
        assert!((facing((0.0, 0.0, 1.0)).0 - 90.0).abs() < 0.01);
    }

    /// Metal fences and railings give metal, wooden ones wood (the 1.8.1 level actors' own names).
    #[test]
    fn metal_fences_give_metal_and_wooden_ones_wood() {
        let of = |name: &str| super::harvest_of(&format!("/Game/Athena/Maps/Athena_Terrain.Athena_Terrain.PersistentLevel.{name}")).map(|(m, _)| m.name);
        for metal in ["Fence_Chainlink_A01_BarbedWire_3", "Fence_Chainlink_B_12", "Fence_Iron_Tall_2", "GuardRail_2b", "IND_Rusty_Catwalk_Railing_4", "SM_FORT_DecoBarriers_MetalRailing01_C_1", "Bridge_Railing_01b"] {
            assert_eq!(of(metal), Some("MetalItemData"), "{metal}");
        }
        for wood in ["Fence_Rural_Low_7", "SM_Fence_Picket_3", "Fence_Picket01_Doorway", "WoodHouse_Railing_Full", "BP_FORT_Logcabin_Railing_2", "Athena_Tree_Pine_18"] {
            assert_eq!(of(wood), Some("WoodItemData"), "{wood}");
        }
        assert_eq!(of("Rock_Boulder_3"), Some("StoneItemData"));
        for stone in ["BrickSimple_Chimney_4", "FORT_Brick_ChimneyTop_C_2", "Construction_ConcreteWall_Trim_7", "Corner_Generic_ChunkyBrick01"] {
            assert_eq!(of(stone), Some("StoneItemData"), "{stone}");
        }
    }

    /// The real 1.8.1 rules win over the name: the same wall mesh is stone in one shack and wood in another, a placed building
    /// instance (`/Temp/..._12`) reads its template's rules, and the spawn island's school buses cannot be harvested at all.
    #[test]
    fn a_hit_gives_the_props_real_material() {
        let at = |package: &str, actor: &str| {
            let level = package.rsplit('/').next().unwrap();
            super::harvest_for(&format!("{package}.{level}.PersistentLevel.{actor}")).map(|(m, _)| m.name)
        };
        assert_eq!(at("/Game/Athena/Maps/Buildings/1x1/Athena_REM_1x1_Shack_c", "SM_Farm_Wall_10"), Some("StoneItemData"));
        assert_eq!(at("/Game/Athena/Maps/Buildings/1x1/Athena_NP_1x1_Shack_001", "SM_Farm_Wall_11"), Some("WoodItemData"));
        assert_eq!(at("/Temp/Game/Athena/Maps/Buildings/5x5/Athena_REM_5x5_Shack_b_12", "Fence_Chainlink_B09_2"), Some("MetalItemData"));
        assert_eq!(at("/Game/Athena/Maps/POI/Athena_POI_Lobby_001", "Car_SchoolBus2"), None, "unbreakable on the spawn island");
        // Bricks: the generic wall kit is stone where its skin is brick (the car dealer) and wood where it is siding (the ranger
        // station), as the game sets each one.
        assert_eq!(at("/Game/Athena/Maps/Buildings/3x3/Athena_SUB_3x3_Commerce_CarDealer_b", "BrickSimple_AAA_SolidWall_1"), Some("StoneItemData"));
        assert_eq!(at("/Game/Athena/Maps/Buildings/5x5/Athena_REM_5x5_RangerStation_b", "BrickSimple_AAA_SolidWall"), Some("WoodItemData"));
        // Not in the table: the name decides.
        assert_eq!(at("/Game/Athena/Maps/Buildings/1x1/Athena_REM_1x1_Shack_c", "Fence_Iron_Tall_99"), Some("MetalItemData"));
    }

    /// A pickaxe hit gives the prop a weak spot (its actor's channel opens); a hit on that weak spot does double damage and moves it
    /// (the old channel closes, a new one opens); breaking the prop removes it.
    #[test]
    fn harvesting_makes_a_weak_spot_and_hitting_it_doubles_the_damage() {
        use super::*;
        let bits: Vec<bool> = include_str!("../../data/melee-hit-1.8.1.txt").trim().chars().map(|c| c == '1').collect();
        let shot = decode_target_data_rpc(&bits).expect("a hit");
        assert!(shot.normal.0.abs() > 0.9, "a wall facing along x: {:?}", shot.normal);
        let mut c = Conn::new(&[0; 20]);
        c.joined_at = Some(std::time::Instant::now());
        let out = c.harvest_hit(&shot.actor_path, false, shot.hit_at, shot.normal);
        let spot = c.weak_spot.clone().expect("a weak spot");
        assert!(out.iter().any(|b| b.open && b.channel == spot.channel), "its actor channel opens");
        assert_eq!(c.prop_health.values().copied().next(), Some(250.0));
        assert_eq!(c.prop_health_sets.len(), 1, "the wall got a health set");
        assert!(out.iter().any(|b| b.data.len_bits() > 0 && !b.open && !b.close && b.exports), "made on the wall's channel");
        let out = c.harvest_hit(&spot.prop, true, spot.at, spot.normal);
        assert_eq!(c.prop_health.values().copied().next(), Some(150.0), "twice the damage");
        let moved = c.weak_spot.clone().expect("moved, not gone");
        assert!(!out.iter().any(|b| b.close && b.channel == spot.channel) && out.iter().any(|b| b.open && b.channel == moved.channel), "the hit one stays a second");
        assert_eq!(c.weak_spots_to_close.first().map(|w| w.0), Some(spot.channel));
        assert_eq!(moved.streak, 1);
        assert!(weak_spot_reached(moved.at, (moved.at.0 + 20.0, moved.at.1, moved.at.2 + 20.0)) && !weak_spot_reached(moved.at, (moved.at.0, moved.at.1 + 40.0, moved.at.2)));
        c.harvest_hit(&moved.prop, true, moved.at, moved.normal);
        let out = c.harvest_hit(&shot.actor_path, false, shot.hit_at, shot.normal);
        assert!(c.weak_spot.is_none() && out.iter().any(|b| b.close && b.channel >= PROP_CHANNEL && b.channel < WEAK_SPOT_CHANNEL), "the wall broke and its weak spot went");
        assert!(c.prop_channels.is_empty(), "the wall's channel closed with it");
        assert!(c.prop_health_sets.is_empty(), "and its health set went with it");
        let set = health_set_props(250.0, 300.0);
        assert_eq!(set.iter().map(|p| p.0).collect::<Vec<_>>(), vec![1, 2, 7, 8]);
        let report = client_report_damaged_resource(0, 60_007, resource_index(&WOOD), 3, false, true);
        let bits: Vec<bool> = (0..report.data.len_bits()).map(|i| report.data.bit_at(i)).collect();
        assert!(!bits.is_empty());
        assert_eq!(resource_index(&STONE), 1);
        assert_eq!(resource_index(&METAL), 2);
        let list = weak_object_array(&[70_000]);
        assert_eq!(list.len_bits(), 16 + 8 + 24 + 8, "count, then handle 1 and the guid, then handle 0");
    }

    /// Props break after their real 1.8.1 health, found by their level's template and their name (a town's house is an instance).
    #[test]
    fn props_take_their_real_health_from_their_level() {
        use super::*;
        assert_eq!(real_prop_health("/Temp/Game/Athena/Maps/Buildings/3x3/Athena_RUR_3x3_House_c_217", "Rural_House_Wall_2"), Some(300.0));
        assert_eq!(real_prop_health("/Game/Athena/Maps/Buildings/3x3/Athena_RUR_3x3_House_c", "LCD_Refrigerator_01_C_7"), Some(120.0));
        assert_eq!(real_prop_health("/Temp/Game/Athena/Maps/Buildings/3x3/Athena_REM_3x3_RangerStation_b_9", "Rural_House_Wall_2"), Some(200.0), "the same name, another level");
        assert_eq!(real_prop_health("/Game/Athena/Maps/Buildings/3x3/Athena_RUR_3x3_House_c", "No_Such_Prop"), None);
    }

    #[test]
    fn the_emote_key_names_its_emote_by_item() {
        use super::*;
        let mut w = BitWriter::default();
        w.bit(true);
        w.bits(5, 3); // whatever comes before the path, so it is not byte-aligned
        w.fstring("/Game/Athena/Items/Cosmetics/Dances/EID_DanceMoves");
        let params: Vec<bool> = (0..w.len_bits()).map(|i| w.bit_at(i)).collect();
        assert_eq!(emote_item_name(&params).as_deref(), Some("EID_DanceMoves"));
        assert_eq!(emote_for("EID_DanceMoves").map(|a| a.name), Some(EMOTE_DANCE.name));
        assert_eq!(emote_for("EID_RideThePony_Athena").map(|a| a.name), Some(EMOTE_PONY.name));
        assert_eq!(emote_for("/dance").map(|a| a.name), Some(EMOTE_DANCE.name));
        assert_eq!(emote_for("/hoppin dih").map(|a| a.name), Some(EMOTE_HOPPIN_DIH.name));
        assert_eq!(emote_for("/hoppindih").map(|a| a.name), Some(EMOTE_HOPPIN_DIH.name));
        assert_eq!(emote_for("EID_Hoppin").map(|a| a.name), Some(EMOTE_HOPPIN_DIH.name));
        assert!(emote_for("EID_GunShow").is_none());
    }

    #[test]
    fn dance_music_is_one_of_the_original_tracks_and_played_on_the_controller() {
        use super::*;
        let picks: Vec<&str> = (0..4).map(|roll| dance_music(roll).name).collect();
        assert_eq!(picks, ["dance_soldier_03", "dance_soldier_03", "outlander_dance01", "ninja_dance_01"]);
        let bunch = client_play_sound(0, &DANCE_MUSIC[0]);
        assert_eq!(bunch.channel, 2);
        assert!(bunch.exports, "the client is told the track's path");
    }

    #[test]
    fn a_dual_move_is_acknowledged_by_its_newest_time_stamp() {
        use super::*;
        let mut w = BitWriter::default();
        w.bit(true);
        w.bits(12.5f32.to_bits() as u64, 32); // TimeStamp0
        w.bit(true);
        packed_vector10(&mut w, (1.0, 2.0, 0.0)); // InAccel0
        w.bit(true);
        w.bits(3, 8); // PendingFlags
        w.bit(true);
        w.bits(0x4000_2000, 32); // View0
        w.bit(true);
        w.bits(12.6f32.to_bits() as u64, 32); // TimeStamp
        w.bit(true);
        packed_vector10(&mut w, (1.0, 2.0, 0.0)); // InAccel
        w.bit(true);
        packed_vector(&mut w, (1000.0, -2000.0, 300.0), 100.0, 30); // ClientLoc
        let params: Vec<bool> = (0..w.len_bits()).map(|i| w.bit_at(i)).collect();
        assert_eq!(server_move_timestamp(&params), Some(12.5), "the first stamp is the older move's");
        assert_eq!(server_move_dual_timestamp(&params), Some(12.6));
        let at = server_move_dual_location(&params).unwrap();
        assert!((at.0 - 1000.0).abs() < 0.1 && (at.1 + 2000.0).abs() < 0.1, "{at:?}");
    }

    #[test]
    fn server_move_view_reads_packed_pitch_and_yaw() {
        use super::*;
        let mut w = BitWriter::default();
        w.bit(true);
        w.bits(1.0f32.to_bits() as u64, 32);
        w.bit(true);
        packed_vector10(&mut w, (0.0, 0.0, 0.0));
        w.bit(true);
        packed_vector(&mut w, (0.0, 0.0, 100.0), 100.0, 30);
        w.bit(true);
        w.bits(0, 8);
        w.bit(true);
        w.bits(0, 8);
        w.bit(true);
        w.bits(0x4000_2000, 32);
        let params: Vec<bool> = (0..w.len_bits()).map(|i| w.bit_at(i)).collect();
        let (pitch, yaw) = server_move_view(&params).expect("view");
        assert!((pitch - 45.0).abs() < 0.01, "pitch={pitch}");
        assert!((yaw - 90.0).abs() < 0.01, "yaw={yaw}");
        assert_eq!(server_move_view_yaw(&params), Some(yaw));
    }

    #[test]
    fn bus_passengers_are_hidden_until_the_jump_pawn_takes_over() {
        use super::*;
        let mut connection = Conn::new(&[0; 20]);
        connection.joined_at = Some(std::time::Instant::now() - std::time::Duration::from_secs(120));
        connection.bus_spawned = true;
        let passenger_channel = connection.pawn_ch;
        let expected = update_bunch(0, passenger_channel, &[(1, flag(true))]);
        let expected_bits: Vec<bool> = (0..expected.data.len_bits()).map(|index| expected.data.bit_at(index)).collect();
        let packets = connection.tick();
        assert_eq!(connection.stage, 1);
        assert!(!connection.jumped);
        assert!(packets.iter().filter_map(|packet| parse_packet(packet)).flat_map(|packet| packet.bunches).any(|bunch| bunch.channel == passenger_channel && bunch.data == expected_bits));
        // The player boards without a pawn (PlayerController.Pawn = none), so the client's camera follows the aircraft.
        if std::env::var("RETRORA_GS_BUS_UNPOSSESS").as_deref() != Ok("0") {
            let mut none = BitWriter::default();
            packed(&mut none, 0);
            let unpossess = update_bunch(0, 2, &[(16, none)]);
            let unpossess_bits: Vec<bool> = (0..unpossess.data.len_bits()).map(|index| unpossess.data.bit_at(index)).collect();
            assert!(connection.riding_without_pawn);
            assert!(packets.iter().filter_map(|packet| parse_packet(packet)).flat_map(|packet| packet.bunches).any(|bunch| bunch.channel == 2 && bunch.data == unpossess_bits));
        }
        let jump = connection.jump_from_bus("test jump");
        assert!(connection.jumped);
        if std::env::var("RETRORA_GS_NEW_PAWN").as_deref() == Ok("0") {
            let visible = update_bunch(0, passenger_channel, &[(1, flag(false))]);
            assert!(jump.iter().any(|bunch| bunch.channel == passenger_channel && bunch.data.len_bits() == visible.data.len_bits() && (0..visible.data.len_bits()).all(|index| bunch.data.bit_at(index) == visible.data.bit_at(index))));
        } else {
            assert_ne!(connection.pawn_ch, passenger_channel);
            assert!(jump.iter().any(|bunch| bunch.channel == connection.pawn_ch && bunch.open));
        }
    }

    /// A real pickaxe swing on a house wall (1.8.1, ServerSetReplicatedTargetData parameters, `data/melee-hit-1.8.1.txt`) reads as a hit
    /// on that wall, and four such swings break it: the wall's channel is opened by its path and closed.
    #[test]
    fn a_real_pickaxe_swing_on_a_wall_is_read_and_six_break_it() {
        use super::*;
        let bits: Vec<bool> = include_str!("../../data/melee-hit-1.8.1.txt").trim().chars().map(|c| c == '1').collect();
        let shot = decode_target_data_rpc(&bits).expect("a hit");
        assert_eq!(shot.handle, PICKAXE_ABILITY_HANDLE);
        assert!(shot.actor_path.ends_with("PersistentLevel.Rural_House_Wall_2"), "{}", shot.actor_path);
        assert!((shot.hit_at.0 + 70_944.0).abs() < 1.0 && (shot.hit_at.1 + 35_310.0).abs() < 1.0);
        let (package, world, name) = prop_path(&shot.actor_path).expect("a level actor");
        assert!(package.starts_with("/Temp/Game/Athena/Maps/Buildings/3x3/Athena_RUR_3x3_House_c"), "{package}");
        assert_eq!((world.as_str(), name.as_str()), ("Athena_RUR_3x3_House_c", "Rural_House_Wall_2"));
        // Its real health (AttributesBuildingProps, `data/prop-health-1.8.1.json`) is 300: six pickaxe swings of 50.
        let mut c = Conn::new(&[0; 20]);
        for swing in 1..=6 {
            let out = c.harvest(&shot.actor_path);
            let broke = out.iter().any(|b| b.close && b.channel >= PROP_CHANNEL);
            assert_eq!(broke, swing == 6, "swing {swing}");
        }
        assert!(c.harvest(&shot.actor_path).iter().all(|b| !b.close), "a broken wall does not break again");
        // Now that its level has a guid, the client names the next wall under it by that guid; it still takes damage.
        let (&level, _) = c.level_names.iter().find(|(_, (p, _))| *p == package).expect("the level is known");
        let next = format!("#{level}.Rural_House_Wall88");
        assert_eq!(c.resolve_path(&next), format!("{package}.Athena_RUR_3x3_House_c.PersistentLevel.Rural_House_Wall88"));
        c.harvest(&next);
        assert_eq!(c.prop_health.get(&c.resolve_path(&next)).copied(), Some(250.0));
        assert!(!breakable_prop("BuildingFoundation3x310") && !breakable_prop("LandscapeStreamingProxy_0") && !breakable_prop("Tiered_Chest_6_C_3"));
    }

    /// A wall the player built blocks the bots' line of sight through it, and nothing beside it.
    #[test]
    fn a_built_wall_blocks_the_bots_line_of_sight() {
        use super::*;
        struct Open;
        impl super::super::bots::Ground for Open {
            fn ground_z(&self, _: f32, _: f32) -> Option<f32> { Some(0.0) }
            fn line_of_sight(&self, _: super::super::bots::Vec3, _: super::super::bots::Vec3) -> bool { true }
            fn random_land(&self, _: &mut super::super::bots::Rng) -> (f32, f32) { (0.0, 0.0) }
        }
        let wall = *piece_classes().iter().find(|p| p.class.name.contains("_Solid")).expect("a solid wall class");
        let placed = [Placed { channel: PIECE_CHANNEL, guid: PIECE_GUID, piece: wall, at: (0.0, 0.0, 0.0), yaw: 0.0, mirrored: false, health: 150.0 }];
        let cover = BuiltCover { inner: &Open, pieces: &placed };
        use super::super::bots::Ground;
        assert!(!cover.line_of_sight((0.0, -800.0, 100.0), (0.0, 800.0, 100.0)), "through the wall");
        assert!(cover.line_of_sight((900.0, -800.0, 100.0), (900.0, 800.0, 100.0)), "beside it");
        assert!(cover.line_of_sight((0.0, -800.0, 600.0), (0.0, 800.0, 600.0)), "over it");
        let broken = [Placed { health: 0.0, ..placed[0] }];
        assert!(BuiltCover { inner: &Open, pieces: &broken }.line_of_sight((0.0, -800.0, 100.0), (0.0, 800.0, 100.0)), "a broken wall is gone");
    }

    /// Once the loading screen has dropped, the island's HUD is told when the bus leaves (GameState WarmupCountdownStartTime 86 /
    /// WarmupCountdownEndTime 87; it read 0:00 without them), and told again only when that changes.
    #[test]
    fn the_warmup_countdown_is_sent_once_the_client_has_loaded() {
        use super::*;
        let mut connection = Conn::new(&[0; 20]);
        connection.joined_at = Some(std::time::Instant::now() - std::time::Duration::from_secs(5));
        connection.tick();
        assert_eq!(connection.warmup_end_sent, None, "nothing before the loading screen drops");
        connection.ready_at = Some(2.0);
        let warmup: f32 = std::env::var("RETRORA_GS_WARMUP").ok().and_then(|v| v.parse().ok()).unwrap_or(25.0);
        let seq = connection.chan_seq.get(&3).copied();
        connection.tick();
        assert_eq!(connection.warmup_end_sent, Some(2.0 + warmup));
        assert_ne!(connection.chan_seq.get(&3).copied(), seq, "a GameState update went out");
        let seq = connection.chan_seq.get(&3).copied();
        connection.tick();
        assert_eq!(connection.chan_seq.get(&3).copied(), seq, "sent once");
    }

    /// The warmup is on the spawn island: a player starts at one of its start points, and some of the floor loot is the island's.
    #[test]
    fn the_warmup_starts_on_the_spawn_island() {
        let starts = super::warmup_starts();
        assert!(starts.len() >= 100, "the spawn island has its start points: {}", starts.len());
        // The island lies off the south-west of the main island, around (-130000, -115000).
        assert!(starts.iter().all(|s| s.0 < -110_000.0 && s.1 < -100_000.0), "{:?}", &starts[..3]);
        if std::env::var("RETRORA_GS_SPAWN").is_err() {
            let at = super::spawn_point();
            assert!(starts.iter().any(|s| (s.0 - at.0).abs() < 1.0 && (s.1 - at.1).abs() < 1.0), "spawn {at:?} is a start point");
        }
        let island_loot = super::map_actors("floorloot").into_iter().filter(|a| a.world == super::SPAWN_ISLAND).count();
        assert!(island_loot > 0 && island_loot < super::map_actors("floorloot").len());
    }

    use super::hex_dump;

    /// A real shot from the 1.8.1 client (the starter rifle fired at the ground), as it arrived on the PlayerState channel.
    #[test]
    fn the_map_table_has_the_islands_foundations_and_a_static_actor_opens() {
        use super::*;
        let all = map_actors("foundation");
        assert_eq!(all.len(), 283);
        assert_eq!(all.iter().filter(|a| a.always_loaded).count(), 236);
        assert!(map_actors("chest").len() > 150);
        let mut guids = StaticGuids::new(5001);
        let (level, first) = guids.level(&all[0].package);
        let (again, second) = guids.level(&all[0].package);
        assert!(first && !second && level == again);
        assert!(level.0 % 2 == 1 && level.1 % 2 == 1 && level.2 % 2 == 1);
        let b = static_actor_bunch(1, 500, &all[0], guids.actor(), level, &[(1, flag(false))]);
        let p = build_packet_with(1, &[], &[b]);
        let parsed = parse_packet(&p).unwrap();
        assert_eq!((parsed.bunches[0].channel, parsed.bunches[0].open), (500, true));
        // Most foundations stream a building level, named as a level instance under /Temp.
        assert!(all.iter().filter(|a| !a.streams.is_empty()).count() > 250);
        let world = "/Game/Athena/Maps/Buildings/3x3/Athena_IND_3x3_Factory_e.Athena_IND_3x3_Factory_e";
        assert_eq!(level_to_stream(world, 7), "/Temp/Game/Athena/Maps/Buildings/3x3/Athena_IND_3x3_Factory_e_7");
        // FName on the wire: hardcoded bit, FString (length incl. the terminator), number.
        assert_eq!(fname_value("ab").len_bits(), 1 + 32 + 3 * 8 + 32);
    }

    #[test]
    fn admin_panel_requests_parse_into_commands() {
        use super::*;
        assert_eq!(parse_admin_request("/admin/do?a=fly"), Some(AdminCmd::Toggle("fly")));
        assert_eq!(parse_admin_request("/admin/do?a=god"), Some(AdminCmd::God));
        assert_eq!(parse_admin_request("/admin/do?a=give&w=Shotgun_Standard"), Some(AdminCmd::Give("Shotgun_Standard".into())));
        assert_eq!(parse_admin_request("/admin/do?a=tp&x=100&y=-20.5"), Some(AdminCmd::Teleport(100.0, -20.5)));
        assert_eq!(parse_admin_request("/admin/do?a=tp&x=+100&y=200+"), Some(AdminCmd::Teleport(100.0, 200.0)), "the form's own spaces");
        assert_eq!(parse_admin_request("/admin/do?a=mats"), Some(AdminCmd::Mats));
        assert_eq!(parse_admin_request("/admin/do?a=bus"), Some(AdminCmd::Bus));
        assert_eq!(parse_admin_request("/admin/do?a=chest"), Some(AdminCmd::Chest));
        assert_eq!(parse_admin_request("/admin/do?a=nope"), None);
        assert_eq!(parse_admin_request("/admin"), None);
        assert!(admin_page().contains("Retrora admin"));
    }

    #[test]
    fn a_bunch_bigger_than_a_packet_goes_in_parts_that_join_back_up() {
        use super::*;
        // An inventory-sized update: twelve exported objects (about 1.1 KB of paths) and a fast-array payload.
        let assets: Vec<&Asset> = piece_classes().iter().take(12).map(|p| p.class).collect();
        let mut payload = BitWriter::default();
        for i in 0..4_000u32 {
            payload.bit(i % 3 == 0 || i % 7 == 0);
        }
        let big = custom_delta_bunch(1022, 6, &assets, 11, 14, &payload);
        let whole = bits_of(&big.data);
        let mut r = BitCursor::new(&whole);
        r.bit();
        let count = r.bits(32).unwrap();
        for _ in 0..count {
            load_object(&mut r, true).unwrap();
        }
        let original_content = whole[r.pos..].to_vec();
        let parts = split_bunch(&big);
        assert!(parts.len() >= 2);
        let (mut joined, mut exported) = (Vec::new(), 0);
        for (k, (part, flags)) in parts.iter().enumerate() {
            let packet = build_packet_parts(9, &[], &[(part, *flags)]);
            assert!(packet.len() <= 1024, "part {k} is {} bytes", packet.len());
            let p = parse_packet(&packet).expect("a packet");
            let b = &p.bunches[0];
            assert_eq!((b.channel, b.partial, b.partial_initial, b.partial_final), (6, true, k == 0, k == parts.len() - 1));
            assert_eq!(b.sequence, (1022 + k as u32) % MAX_CHSEQUENCE);
            // Each part's export list reads whole on its own, as the client reads it before joining the parts.
            let mut r = BitCursor::new(&b.data);
            if b.exports {
                assert_eq!(r.bit(), Some(false));
                let n = r.bits(32).unwrap();
                for _ in 0..n {
                    load_object(&mut r, true).expect("a whole object");
                }
                exported += n;
            }
            let rest = b.data[r.pos..].to_vec();
            // The client joins a part's data from the byte its exports end in, so a part with exports carries nothing after them.
            assert!(!b.exports || rest.is_empty(), "part {k} has {} content bits after its exports", rest.len());
            if k + 1 < parts.len() {
                assert_eq!(rest.len() % 8, 0, "part {k} leaves {} bits", rest.len());
            }
            joined.extend_from_slice(&rest);
        }
        assert_eq!(exported, 12);
        assert_eq!(joined, original_content);
        // A small bunch is left whole.
        let small = OutBunch { channel: 6, open: false, close: false, must_map: false, exports: false, sequence: 3, chtype: 2, data: BitWriter::default() };
        assert!(matches!(split_bunch(&small).as_slice(), [(_, None)]));
    }

    #[test]
    fn falling_out_of_the_world_kills_only_after_landing() {
        use super::*;
        assert!(falls_to_death(true, false));
        assert!(!falls_to_death(false, false), "the warmup and the bus put you back instead");
        assert!(!falls_to_death(true, true), "not in god mode");
    }

    #[test]
    fn a_place_already_built_takes_no_second_piece() {
        use super::*;
        let piece = |name: &str| *piece_classes().iter().find(|p| p.class.name == name).expect(name);
        let wall = Placed { channel: 1, guid: 2, piece: piece("PBWA_W1_Solid_C"), at: (0.0, 0.0, 0.0), yaw: 90.0, mirrored: false, health: 150.0 };
        assert!(same_build_slot(&wall, piece("PBWA_S1_Solid_C"), (0.0, 0.0, 0.0), 270.0), "the same edge, either way round");
        assert!(!same_build_slot(&wall, piece("PBWA_W1_Solid_C"), (0.0, 0.0, 0.0), 0.0), "another edge of the cell");
        assert!(!same_build_slot(&wall, piece("PBWA_W1_Floor_C"), (0.0, 0.0, 0.0), 90.0), "a floor goes with a wall");
        let floor = Placed { piece: piece("PBWA_W1_Floor_C"), ..wall };
        assert!(!same_build_slot(&floor, piece("PBWA_W1_StairW_C"), (0.0, 0.0, 0.0), 0.0), "and stairs with a floor");
        assert!(same_build_slot(&floor, piece("PBWA_M1_Floor_C"), (0.0, 0.0, 0.0), 0.0));
        assert!(!same_build_slot(&floor, piece("PBWA_W1_Floor_C"), (512.0, 0.0, 0.0), 0.0), "the next cell");
        assert_eq!(build_slot("PBWA_W1_RoofC_C"), "middle");
    }

    #[test]
    fn building_rpcs_decode_into_a_piece_a_place_and_a_turn() {
        use super::*;
        let bits = |w: &BitWriter| -> Vec<bool> { (0..w.bits).map(|i| (w.bytes[i / 8] >> (i % 8)) & 1 == 1).collect() };
        // ServerCreateBuildingActor: the class by our guid (the first wood piece), levels 0 / 0, a place, a quarter turn, not mirrored.
        let first = piece_classes()[0];
        assert_eq!(first.class.name, "PBWA_W1_Archway_C");
        assert_eq!(piece_classes().len(), 99);
        let mut w = BitWriter::default();
        w.bit(true);
        packed(&mut w, first.class.guid);
        w.bits(0, 32);
        w.bits(0, 32);
        w.bit(true);
        packed_vector10(&mut w, (1024.0, -512.0, 300.0));
        w.bit(true);
        w.append(&rotator_yaw(90.0));
        w.bit(false);
        let ((guid, _), at, yaw, mirrored) = decode_create_building(&bits(&w)).expect("decodes");
        assert_eq!(piece_named(guid, "").map(|p| p.class.name), Some("PBWA_W1_Archway_C"));
        assert_eq!((at, yaw.round(), mirrored), ((1024.0, -512.0, 300.0), 90.0, false));
        // A class named by path (the default guid 1, export flags "has path", the package as its outer).
        assert_eq!(piece_named(1, "/Game/Building/ActorBlueprints/Player/Stone/L1/PBWA_S1_Solid.PBWA_S1_Solid_C").map(|p| p.material), Some(1));
        assert_eq!(default_piece(2, 2).map(|p| p.class.name), Some("PBWA_M1_StairW_C"));
        // ServerActivateSlotInternal on the secondary bar: its bit, the bar (1 in two bits), then slot 2.
        let mut w = BitWriter::default();
        w.bit(true);
        w.bits(1, 2);
        w.bit(true);
        w.bits(2, 32);
        assert_eq!(secondary_slot(&bits(&w)), Some(2));
        let mut w = BitWriter::default();
        w.bits(0b111, 3); // bit, bar 3: not the secondary bar
        w.bit(false);
        assert_eq!(secondary_slot(&bits(&w)), None);
        // The primary bar, slot 1, as `activated_slot` reads it: no bar bit.
        let mut w = BitWriter::default();
        w.bit(false);
        w.bit(true);
        w.bits(1, 32);
        assert_eq!(secondary_slot(&bits(&w)), None);
        assert_eq!(activated_slot(&bits(&w)), 1);
    }

    #[test]
    fn projectile_weapons_are_flagged_and_hitscan_ones_are_not() {
        use super::*;
        let (weapons, _) = weapon_catalog();
        let find = |part: &str| weapons.iter().find(|w| w.wid.name.contains(part)).copied();
        let rocket = find("Launcher_Rocket").expect("a rocket launcher is in the catalog");
        assert!(rocket.projectile, "a rocket launcher fires a projectile");
        let grenade = find("Launcher_Grenade").expect("a grenade launcher is in the catalog");
        assert!(grenade.projectile, "a grenade launcher fires a projectile");
        let sniper = find("Sniper_BoltAction").expect("a sniper is in the catalog");
        assert!(sniper.projectile, "a bolt-action sniper fires a projectile");
        let rifle = find("Assault_Auto").expect("an assault rifle is in the catalog");
        assert!(!rifle.projectile, "a hitscan assault rifle is not a projectile weapon");
    }

    #[test]
    fn a_placed_piece_carries_the_build_properties_in_order() {
        use super::*;
        let piece = piece_classes()[0];
        let placed = Placed { channel: PIECE_CHANNEL, guid: PIECE_GUID, piece, at: (0.0, 0.0, 0.0), yaw: 0.0, mirrored: true, health: PIECE_HEALTH[piece.material] };
        let props = piece_props(&placed);
        let handles: Vec<u32> = props.iter().map(|p| p.0).collect();
        assert_eq!(handles, vec![4, 13, 14, 27, 35, 43, 50], "roles, bCanBeDamaged, bPlayerPlaced, Team, bMirrored, EditingPlayer");
        assert!(handles.windows(2).all(|w| w[0] < w[1]), "handles must be ascending");
        let player_placed = &props.iter().find(|p| p.0 == 27).unwrap().1;
        assert_eq!(player_placed.len_bits(), 1);
        let mirrored = &props.iter().find(|p| p.0 == 43).unwrap().1;
        assert_eq!((mirrored.bytes[0] & 1 == 1), true);
    }

    #[test]
    fn native181_leave_match_returns_the_client_to_the_lobby() {
        use super::*;
        let mut connection = Conn::new(&[0; 20]);
        let request = rpc_bunch(1, 2, 188, 252, &BitWriter::default());
        let (replies, _) = connection.handle(&build_packet_with(1, &[], &[request]));
        let returned = replies.iter().filter_map(|packet| parse_packet(packet)).flat_map(|packet| packet.bunches).any(|bunch| {
            bunch.channel == 2 && rpc_call(&bunch.data, 252).is_some_and(|(field, reason)| field == 41 && reason == [false])
        });
        assert!(returned);
        assert!(connection.left_on_purpose());
        assert!(connection.silence_report(6.0).contains("asked to leave"), "{}", connection.silence_report(6.0));
    }

    /// A client that goes silent is reported with the likely cause, so a "connection lost" is told apart from Leave Match, from a
    /// landed pawn whose client stopped sending moves, and from the server's own tick failing.
    #[test]
    fn native181_a_silent_client_is_reported_with_its_likely_cause() {
        use super::*;
        let mut connection = Conn::new(&[0; 20]);
        connection.joined_at = Some(std::time::Instant::now() - std::time::Duration::from_secs(200));
        assert!(connection.silence_report(6.0).contains("no cause seen"));
        connection.jumped_at = Some(60.0);
        assert!(connection.silence_report(6.0).contains("never sent a move"));
        connection.skydive_ended = true;
        connection.heard.last_move_at = Some(80.0);
        connection.heard.last_rpc = Some((2, 78));
        connection.pawn_at = Some((41_900.0, -34_280.0, 468.0));
        let report = connection.silence_report(6.0);
        assert!(report.contains("sent no move for 114 s") && report.contains("last RPC ch2 field 78") && report.contains("(41900, -34280, 468)"), "{report}");
        connection.heard.last_move_at = Some(193.0);
        assert!(connection.silence_report(6.0).contains("no cause seen"), "a pawn still moving just before the silence");
        connection.heard.tick_panics = 3;
        assert!(connection.silence_report(6.0).contains("panicked 3 time(s)"));
        assert!(!connection.left_on_purpose());
    }

    #[test]
    fn a_caught_panic_names_its_message() {
        use super::*;
        assert_eq!(panic_text(&"tick broke"), "tick broke");
        assert_eq!(panic_text(&String::from("owned")), "owned");
        assert_eq!(panic_text(&42u8), "(no message)");
    }

    #[test]
    fn ack_starvation_warns_only_while_the_client_is_still_heard() {
        use super::*;
        assert!(!ack_starvation_should_warn(499, 0.0));
        assert!(ack_starvation_should_warn(500, 0.0));
        assert!(ack_starvation_should_warn(500, 5.0));
        assert!(!ack_starvation_should_warn(500, 5.1), "a silent client is the quiet line, not ack starvation");
    }

    #[test]
    fn native181_repeated_edits_keep_distinct_actor_identities() {
        use super::*;
        let mut connection = Conn::new(&[0; 20]);
        let piece = default_piece(0, 0).unwrap();
        connection.placed.push(Placed { channel: PIECE_CHANNEL, guid: PIECE_GUID, piece, at: (0.0, 0.0, 0.0), yaw: 0.0, mirrored: false, health: 100.0 });
        let mut identities = std::collections::HashSet::from([(PIECE_CHANNEL, PIECE_GUID)]);
        for _ in 0..3 {
            let old = *connection.placed.iter().find(|piece| piece.health > 0.0).unwrap();
            let mut params = BitWriter::default();
            params.bit(true);
            packed(&mut params, old.guid);
            params.bit(true);
            packed(&mut params, piece.class.guid);
            params.bit(true);
            params.bits(1, 32);
            params.bit(false);
            let params: Vec<bool> = (0..params.len_bits()).map(|index| params.bit_at(index)).collect();
            let replies = connection.edit_building(&params);
            let current = *connection.placed.iter().find(|piece| piece.health > 0.0).unwrap();
            assert!(identities.insert((current.channel, current.guid)), "an edit reused a destroyed actor identity");
            assert_eq!(current.health, 100.0);
            assert!(replies.iter().any(|reply| reply.close && reply.channel == old.channel));
            assert!(replies.iter().any(|reply| reply.open && reply.channel == current.channel));
        }
        assert_eq!(connection.placed.iter().filter(|piece| piece.health > 0.0).count(), 1);
        assert_eq!(connection.placed.len(), 4);
    }

    #[test]
    fn native181_full_inventory_leaves_the_weapon_on_the_ground() {
        use super::*;
        let mut connection = Conn::new(&[0; 20]);
        connection.quickbar.fill(Some([9; 4]));
        let inventory_size = connection.inventory.len();
        connection.spawn_pickup(&RIFLE_ITEM, 1, RIFLE_MAGAZINE, (0.0, 0.0, 100.0));
        let pickup = connection.pickups.last().unwrap().guid;
        assert!(connection.take_pickup(pickup).is_empty());
        assert!(connection.pickups.last().unwrap().open);
        assert_eq!(connection.inventory.len(), inventory_size);
        assert!(connection.held.is_empty());
        connection.quickbar[1] = None;
        assert!(!connection.take_pickup(pickup).is_empty());
        assert!(!connection.pickups.last().unwrap().open);
        assert_eq!(connection.held.len(), 1);
        assert!(connection.quickbar[1].is_some());
        assert!(connection.take_pickup(pickup).is_empty());
        assert_eq!(connection.held.len(), 1);
    }

    #[test]
    fn corrected_native_move_keeps_the_last_accepted_view() {
        use super::*;
        let mut connection = Conn::new(&[0; 20]);
        connection.jumped_at = Some(0.0);
        connection.skydive_ended = true;
        let origin = (0.0, 0.0, 100.0);
        connection.move_guard.check(0.0, origin, false);
        connection.view_yaw = 12.0;
        connection.view_pitch = 6.0;
        let mut movement = BitWriter::default();
        movement.bit(true);
        movement.bits(1.0f32.to_bits() as u64, 32);
        movement.bit(false);
        movement.bit(true);
        packed_vector(&mut movement, (4_000.0, 0.0, 100.0), 100.0, 30);
        movement.bit(false);
        movement.bit(false);
        movement.bit(true);
        movement.bits(0x4000_2000, 32);
        let bunch = rpc_bunch(1, connection.pawn_ch, 29, PAWN_MAX_INDEX, &movement);
        connection.handle(&build_packet_with(1, &[], &[bunch]));
        assert_eq!(connection.move_guard.strikes, 1);
        assert_eq!(connection.pawn_at, Some(origin));
        assert_eq!((connection.view_yaw, connection.view_pitch), (12.0, 6.0));
    }

    #[test]
    fn native181_batched_movement_does_not_drop_weapon_pickup_or_newer_position() {
        use super::*;
        let mut connection = Conn::new(&[0; 20]);
        connection.spawn_pickup(&RIFLE_ITEM, 1, RIFLE_MAGAZINE, (100.0, 200.0, 300.0));
        let pickup = connection.pickups.last().unwrap().guid;
        let movement = |timestamp: f32, position| {
            let mut params = BitWriter::default();
            params.bit(true);
            params.bits(timestamp.to_bits() as u64, 32);
            params.bit(false);
            params.bit(true);
            packed_vector(&mut params, position, 100.0, 30);
            params.bit(false);
            params.bit(false);
            params.bit(false);
            params
        };
        let mut take = BitWriter::default();
        take.bit(true);
        packed(&mut take, pickup);
        let calls = [(29, movement(1.0, (100.0, 200.0, 400.0))), (PAWN_SERVER_HANDLE_PICKUP, take), (29, movement(2.0, (110.0, 210.0, 350.0)))];
        let mut payload = BitWriter::default();
        for (field, params) in calls {
            payload.int(field, PAWN_MAX_INDEX + 1);
            packed(&mut payload, params.len_bits() as u32);
            payload.append(&params);
        }
        let mut bunch = rpc_bunch(1, connection.pawn_ch, 29, PAWN_MAX_INDEX, &BitWriter::default());
        bunch.data = BitWriter::default();
        bunch.data.bit(false);
        bunch.data.bit(true);
        packed(&mut bunch.data, payload.len_bits() as u32);
        bunch.data.append(&payload);
        let packet = build_packet_with(1, &[], &[bunch]);
        connection.handle(&packet);
        assert_eq!(connection.pawn_at, Some((110.0, 210.0, 350.0)));
        assert_eq!(connection.move_to_ack, Some(2.0));
        assert_eq!(connection.heard.moves_since_log, 2, "both moves counted for the position line");
        assert_eq!(connection.held.len(), 1);
        assert!(!connection.pickups.last().unwrap().open);
    }

    #[test]
    fn native181_batched_editing_finishes_and_the_edited_piece_breaks() {
        use super::*;
        let mut connection = Conn::new(&[0; 20]);
        let piece = default_piece(0, 0).unwrap();
        connection.placed.push(Placed { channel: PIECE_CHANNEL, guid: PIECE_GUID, piece, at: (0.0, 0.0, 0.0), yaw: 0.0, mirrored: false, health: 100.0 });
        let mut actor = BitWriter::default();
        actor.bit(true);
        packed(&mut actor, PIECE_GUID);
        let mut edit = actor.clone();
        edit.bit(true);
        packed(&mut edit, piece.class.guid);
        edit.bit(false);
        edit.bit(false);
        let calls = [(PC_SERVER_BEGIN_EDITING, actor.clone()), (PC_SERVER_EDIT_BUILDING_ACTOR, edit), (PC_SERVER_END_EDITING, actor)];
        let mut contents = BitWriter::default();
        for (field, params) in calls {
            contents.append(&rpc_bunch(1, 2, field, 252, &params).data);
        }
        let mut bunch = rpc_bunch(1, 2, PC_SERVER_BEGIN_EDITING, 252, &BitWriter::default());
        bunch.data = contents;
        connection.handle(&build_packet_with(1, &[], &[bunch]));
        assert_eq!(connection.editing, None);
        let replacement = *connection.placed.iter().find(|piece| piece.health > 0.0).unwrap();
        assert_ne!(replacement.guid, PIECE_GUID);
        connection.shots = (0..2).map(|_| Shot {
            handle: PICKAXE_ABILITY_HANDLE,
            hit_at: (0.0, 0.0, 100.0),
            from: (0.0, -200.0, 100.0),
            actor: replacement.guid,
            actor_path: String::new(),
            normal: (0.0, -1.0, 0.0),
            material: String::new(),
            hits: 1,
        }).collect();
        let replies = connection.damage_pieces();
        assert!(replies.iter().any(|reply| reply.close && reply.channel == replacement.channel));
        assert!(connection.placed.iter().all(|piece| piece.health <= 0.0));
    }

    #[test]
    fn a_split_bunch_header_reads_the_sequence_before_its_part_flags() {
        use super::*;
        // A client bunch that is the first part of a split one: bPartial, the sequence, then bPartialInitial / bPartialFinal (4.16).
        let mut w = BitWriter::default();
        w.bits(0, 2);
        w.bits(77, 14);
        w.bit(false); // not an ack
        w.bit(false); // not a control bunch
        w.bit(false); // bIsReplicationPaused
        w.bit(true); // bReliable
        w.int(4, MAX_CHANNELS);
        w.bit(false); // exports
        w.bit(false); // must map
        w.bit(true); // bPartial
        w.int(300, MAX_CHSEQUENCE);
        w.bit(true); // initial
        w.bit(false); // final
        w.int(2, CHTYPE_MAX);
        w.int(5, MAX_BUNCH_BITS);
        w.bits(0b10110, 5);
        let p = parse_packet(&w.finish_connection()).expect("a packet");
        let b = &p.bunches[0];
        assert_eq!((b.channel, b.sequence, b.partial, b.partial_initial, b.partial_final, b.data.len()), (4, 300, true, true, false, 5));
    }

    #[test]
    fn the_weapon_catalog_and_floor_loot_spots_load() {
        use super::*;
        let (weapons, ammo) = weapon_catalog();
        assert!(weapons.len() >= 50 && ammo.len() >= 5);
        let ar = weapons.iter().find(|w| w.wid.name == "WID_Assault_Auto_Athena_R_Ore_T03").expect("the rare AR");
        assert_eq!((ar.clip, ar.rarity), (30, "R"));
        assert_eq!(ar.ammo.map(|a| a.name), Some("AthenaAmmoDataBulletsMedium"));
        assert!(ar.actor_class.ends_with("B_Assault_Auto_Athena_C"));
        // Static guids are odd and unique.
        let mut guids: Vec<u32> = weapons.iter().flat_map(|w| [w.wid.guid, w.wid.pkg_guid]).chain(ammo.iter().flat_map(|a| [a.guid, a.pkg_guid])).collect();
        assert!(guids.iter().all(|g| g % 2 == 1));
        let n = guids.len();
        guids.sort();
        guids.dedup();
        assert_eq!(guids.len(), n);
        assert!(floor_loot_weapons().iter().all(|(w, weight)| w.clip > 0 && *weight > 0));
        assert!(map_actors("floorloot").iter().filter(|a| a.world_at.is_some()).count() > 300);
    }

    #[test]
    fn end_of_match_rpc_parameters_have_the_dumped_layout() {
        use super::*;
        // bit + 3 floats + 3 packed guids (one byte each below 64) + 3 bits.
        let w = death_report_params(5, 7, 30.0);
        assert_eq!(w.len_bits(), 1 + 96 + 3 * 8 + 3);
        assert_eq!(game_over_params(GameResult::Win).len_bits(), 1, "the default value is only a clear bit");
        assert_eq!(game_over_params(GameResult::Loss).len_bits(), 3);
    }

    #[test]
    fn bus_routes_fitted_to_the_island_drop_over_land() {
        use super::super::bots::Ground;
        let map = super::island_map().expect("the baked height map");
        for seed in 0..20 {
            let mut r = super::super::bots::BusPath::random(&mut super::super::bots::Rng::new(seed), 0.0, super::BUS_HEIGHT, super::BUS_SPEED);
            r.fit_to_land(map);
            let (a, b) = (r.at(r.drop_from), r.at(r.drop_until));
            assert!(map.ground_z(a.0, a.1).is_some() && map.ground_z(b.0, b.1).is_some(), "seed {seed}: {r:?}");
            assert!(r.drop_until - r.drop_from > 25.0, "seed {seed}: a drop window of {:.0} s", r.drop_until - r.drop_from);
            assert!((35.0..90.0).contains(&r.duration), "seed {seed}: a flight of {:.0} s", r.duration);
        }
    }

    #[test]
    fn a_captured_rifle_shot_decodes_to_its_hit() {
        use super::*;
        let text = include_str!("fixtures/shot_terrain_181.txt");
        let mut lines = text.lines();
        let n: usize = lines.next().unwrap().trim().parse().unwrap();
        let hex = lines.next().unwrap().trim();
        let bytes: Vec<u8> = (0..hex.len() / 2).map(|i| u8::from_str_radix(&hex[2 * i..2 * i + 2], 16).unwrap()).collect();
        let bits: Vec<bool> = (0..n).map(|i| bytes[i / 8] >> (i % 8) & 1 == 1).collect();
        let rpcs = rpcs_from_client(&bits, 51, false);
        assert_eq!((rpcs.len(), rpcs[0].object, rpcs[0].field), (1, Some(103), 32));
        let shot = decode_shot(&rpcs[0].params).unwrap();
        assert_eq!(shot.handle, 10);
        assert_eq!(shot.hit_at, (-36499.0, 20031.0, 1796.0));
        assert_eq!(shot.from, (-37048.0, 20010.0, 1781.0));
        assert_eq!(shot.actor, 1);
        assert!(shot.actor_path.ends_with("PersistentLevel.LandscapeStreamingProxy_0"), "{}", shot.actor_path);
    }

    #[test]
    fn an_rpc_on_a_sub_object_is_read_back_with_its_field_and_params() {
        use super::*;
        let mut params = BitWriter::default();
        params.bits(0b1011, 4);
        let mut payload = BitWriter::default();
        payload.int(47, 52);
        packed(&mut payload, 4);
        payload.append(&params);
        let mut w = BitWriter::default();
        w.bit(false); // no rep layout
        w.bit(false); // not the actor
        packed(&mut w, 103);
        w.bit(true); // stably named
        packed(&mut w, payload.len_bits() as u32);
        w.append(&payload);
        let n = w.len_bits();
        let bytes = w.bytes_only();
        let bits: Vec<bool> = (0..n).map(|i| bytes[i / 8] >> (i % 8) & 1 == 1).collect();
        let rpcs = rpcs_in_bunch(&bits, 51);
        assert_eq!(rpcs, vec![InRpc { object: Some(103), field: 47, params: vec![true, true, false, true] }]);
        assert_eq!(ability_rpc_name(47), "ServerTryActivateAbility");
    }

    #[test]
    fn a_vivox_token_has_three_parts_and_the_sdks_claims() {
        use base64::Engine;
        let t = super::vivox_token("join", "sip:.Me.@fnwp.vivox.com", Some("sip:confctl-g-fnwp.room@fnwp.vivox.com"), 7);
        let parts: Vec<&str> = t.split('.').collect();
        assert_eq!(parts.len(), 3);
        assert_eq!(parts[0], "e30");
        let claims: serde_json::Value = serde_json::from_slice(&base64::engine::general_purpose::URL_SAFE_NO_PAD.decode(parts[1]).unwrap()).unwrap();
        assert_eq!((claims["vxa"].as_str(), claims["vxi"].as_u64(), claims["t"].as_str()), (Some("join"), Some(7), Some("sip:confctl-g-fnwp.room@fnwp.vivox.com")));
        assert!(!t.contains('=') && !t.contains('+') && !t.contains('/'));
    }

    #[test]
    fn a_byte_rotator_sends_only_the_yaw() {
        let w = super::rotator_byte(90.0);
        // pitch 0, yaw set + 64 (90 degrees of 256 steps), roll 0.
        assert_eq!(w.len_bits(), 11);
        assert_eq!(super::rotator_byte(0.0).len_bits(), 3);
    }

    #[test]
    fn rep_movement_reads_back_with_the_clients_packed_vectors() {
        let w = super::rep_movement((12_345.0, -67_890.0, 1_500.0), 0.0, (450.0, 0.0, -800.0));
        let n = w.len_bits();
        let bytes = w.bytes_only();
        let bits: Vec<bool> = (0..n).map(|i| bytes[i / 8] >> (i % 8) & 1 == 1).collect();
        let mut r = super::BitCursor::new(&bits);
        assert_eq!(r.bits(2), Some(0));
        let at = r.vector(1.0, 20).unwrap();
        assert_eq!(at, (12_345.0, -67_890.0, 1_500.0));
        assert_eq!(r.bits(3), Some(0)); // a zero rotator: three clear bits
        assert_eq!(r.vector(1.0, 20), Some((450.0, 0.0, -800.0)));
    }

    #[test]
    fn a_loaded_asset_update_lists_every_guid_after_the_exports() {
        let assets = [&super::GLIDER, &super::HERO];
        let plain = super::update_bunch_assets(3, 300, &assets, &[(90, super::obj_ref(super::GLIDER.guid))]);
        let loaded = super::update_bunch_assets_loaded(3, 300, &assets, &[(90, super::obj_ref(super::GLIDER.guid))]);
        // The list: a 16-bit count and four packed guids (all under 128, one byte each).
        assert_eq!(loaded.data.len_bits(), plain.data.len_bits() + 16 + 4 * 8);
        assert!(loaded.must_map && !plain.must_map);
        let p = super::build_packet_with(1, &[], &[loaded]);
        assert_eq!(super::parse_packet(&p).unwrap().bunches.len(), 1);
    }

    #[test]
    fn a_close_bunch_sets_control_and_close_only() {
        let p = super::build_packet_with(1, &[], &[super::close_bunch(5, 300)]);
        let parsed = super::parse_packet(&p).unwrap();
        let b = &parsed.bunches[0];
        assert_eq!((b.channel, b.open, b.close, b.reliable), (300, false, true, true));
    }

    #[test]
    fn every_bot_outfit_has_a_character_and_parts_with_unique_guids() {
        let outfits = super::bot_outfit_table();
        assert!(outfits.len() >= 20);
        let mut guids = std::collections::HashSet::new();
        for o in &outfits {
            assert!(!o.parts.is_empty());
            for a in std::iter::once(&o.character).chain(o.hero.iter()).chain(o.parts.iter()) {
                assert!(a.guid % 2 == 1 && a.pkg_guid % 2 == 1, "static guids are odd");
                assert!(guids.insert(a.guid) && guids.insert(a.pkg_guid));
            }
        }
    }

    #[test]
    fn equipped_character_resolves_owned_item_ids_and_canonical_asset_names() {
        let profile = serde_json::json!({
            "stats": { "attributes": { "favorite_character": "locker-outfit-one" } },
            "items": { "locker-outfit-one": { "templateId": "athenacharacter:cid_028_athena_commando_f" } }
        });
        let selected = super::equipped_character(&profile).unwrap();
        let (character, parts, _) = super::outfit_for(&selected).unwrap();
        assert_eq!(character.name, "CID_028_Athena_Commando_F");
        assert!(parts.len() >= 2);
        assert!(super::equipped_character(&serde_json::json!({})).is_none());
        assert!(super::equipped_character(&serde_json::json!({"stats":{"attributes":{"favorite_character":"AthenaPickaxe:WrongSlot"}}})).is_none());
    }

    #[test]
    fn equipped_outfits_keep_part_slots_and_do_not_reuse_core_or_bot_guids() {
        let table: serde_json::Value = serde_json::from_str(include_str!("../../data/skin-parts-1.8.1.json")).unwrap();
        let mut reserved = std::collections::HashSet::from([39, 41, 51, 53, 55, 57, 61, 63, 65, 67, 69, 71, 73]);
        for outfit in super::bot_outfit_table() {
            for asset in std::iter::once(&outfit.character).chain(outfit.hero.iter()).chain(outfit.parts.iter()) {
                reserved.extend([asset.pkg_guid, asset.guid]);
            }
        }
        for id in table.as_object().unwrap().keys().filter(|id| id.as_str() != super::CHARACTER.name) {
            let (character, parts, hero) = super::outfit_for(id).expect(id);
            assert!(parts[0].pkg.contains("/Heads/") && parts[1].pkg.contains("/Bodies/"), "{id}");
            assert_eq!(Some(hero.pkg), table[id]["hero"].as_str());
            let mut used = reserved.clone();
            for asset in [&character, &hero].into_iter().chain(parts.iter()) {
                assert!(asset.pkg_guid % 2 == 1 && asset.guid % 2 == 1);
                assert!(used.insert(asset.pkg_guid) && used.insert(asset.guid), "{id}: {}", asset.pkg);
            }
        }
        let (_, parts, _) = super::outfit_for("CID_028_Athena_Commando_F").unwrap();
        assert!(parts[2].pkg.ends_with("Hat_F_Commando_08_V01"));
        assert_ne!(parts[2].guid, super::TEAM_INFO.guid);
        assert!(super::outfit_for("unknown").is_none());
    }

    #[test]
    fn packed_integers_use_seven_bits_per_byte() {
        let mut w = super::BitWriter::default();
        super::packed(&mut w, 5);
        super::packed(&mut w, 300);
        // 5 -> 0b0000_1010; 300 = 0b10_0101100 -> low seven bits 0x2c with more: (0x2c<<1)|1, then (2<<1)
        assert_eq!(w.bytes_only(), vec![0x0a, 0x59, 0x04]);
    }

    #[test]
    fn the_player_controller_bunch_has_the_exports_the_client_accepted() {
        let b = super::actor_bunch(7, 2, 2, &super::PLAYER_CONTROLLER, Some(0), &[]);
        // Verified against the 1.8.1 client: its read position after the exports was 713 bits, and the whole
        // bunch (exports, spawn, player index, content block) was 760.
        assert_eq!((b.channel, b.open, b.exports, b.data.len_bits()), (2, true, true, 760));
    }

    #[test]
    fn a_captured_hello_parses_and_gets_a_challenge() {
        let hello = [0x1c, 0x92, 0x26, 0x00, 0x00, 0x44, 0x02, 0x05, 0x00, 0x02, 0x1e, 0xf0, 0x91, 0x40, 0x00, 0x00, 0x00, 0x00, 0x06];
        let p = super::parse_packet(&hello).unwrap();
        println!("{p:?}");
        assert!(!p.bunches.is_empty() || !p.acks.is_empty());
    }

    #[test]
    fn built_packets_parse_back() {
        let pkt = super::build_packet(77, &[5, 6], &[(3, vec![super::nmt::CHALLENGE, 1, 2])]);
        let p = super::parse_packet(&pkt).unwrap();
        assert_eq!((p.id, p.acks.clone()), (77, vec![5, 6]));
        assert_eq!(p.bunches.len(), 1);
        assert_eq!((p.bunches[0].sequence, p.bunches[0].data.len()), (3, 24));
    }

    #[test]
    fn a_match_counts_for_the_season_one_dailies() {
        use super::*;
        assert_eq!(gun_daily_stat("WID_Pistol_AutoHeavy_Athena_C_Ore_T02"), Some("killingblow_athena_player_smg"));
        assert_eq!(gun_daily_stat("WID_Pistol_SixShooter_Athena_UC_Ore_T03"), Some("killingblow_athena_player_pistol"));
        assert_eq!(gun_daily_stat("WID_Shotgun_Standard_Athena_C_Ore_T03"), Some("killingblow_athena_player_shotgun"));
        assert_eq!(gun_daily_stat("WID_Pistol_Gatling_Athena_SR_Ore_T03"), None);
        assert_eq!(gun_daily_stat("WID_Launcher_Rocket_Athena_R_Ore_T03"), None);
        // Every stat counted is one a daily reads.
        for stat in ["killingblow_athena_player_assault", "killingblow_athena_player_sniper", "interact_athena_ammobox", "complete_athena_solo_top"] {
            assert!(crate::mcp::ATHENA_DAILIES.iter().any(|d| d.3 == stat), "{stat}");
        }
        let mut c = Conn::new(&[0; 20]);
        c.count_daily("interact_athena_treasurechest", 1);
        c.count_daily("interact_athena_treasurechest", 1);
        c.send_daily_progress(12, 50);
        assert!(c.daily_sent && c.daily.is_empty(), "sent once, with no account nothing is saved");
        c.count_daily("complete_athena", 1);
        c.send_daily_progress(1, 50);
        assert_eq!(c.daily.len(), 1, "a second end does not send again");
    }

    #[test]
    fn a_placed_piece_can_be_damaged_and_is_player_placed() {
        use super::*;
        let piece = default_piece(0, 0).expect("a wood wall class");
        let placed = Placed { channel: PIECE_CHANNEL, guid: PIECE_GUID, piece, at: (0.0, 0.0, 0.0), yaw: 0.0, mirrored: false, health: PIECE_HEALTH[0] };
        let handles: Vec<u32> = piece_props(&placed).iter().map(|(h, _)| *h).collect();
        assert!(handles.contains(&14), "bCanBeDamaged: {handles:?}");
        assert!(handles.contains(&27), "bPlayerPlaced: {handles:?}");
        assert!(handles.windows(2).all(|w| w[0] < w[1]), "handles go out in order: {handles:?}");
    }

    #[test]
    fn hits_wear_a_building_piece_down_and_a_broken_one_closes() {
        use super::*;
        let mut c = Conn::new(&[0; 20]);
        let piece = default_piece(0, 0).expect("a wood wall class");
        c.placed.push(Placed { channel: PIECE_CHANNEL, guid: PIECE_GUID, piece, at: (0.0, 0.0, 0.0), yaw: 0.0, mirrored: false, health: PIECE_HEALTH[0] });
        let swing = |actor: u32| Shot { handle: PICKAXE_ABILITY_HANDLE, hit_at: (0.0, 0.0, 100.0), from: (0.0, -200.0, 100.0), actor, actor_path: String::new(), normal: (0.0, 0.0, 0.0), material: String::new(), hits: 1 };
        // A wood wall takes three swings (150 health, 50 a swing); a shot at something else is left alone.
        c.shots = vec![swing(PIECE_GUID), swing(PIECE_GUID + 999)];
        let first = c.damage_pieces();
        assert_eq!(c.placed[0].health, 100.0);
        assert_eq!(c.shots.len(), 1, "the other shot is kept for the player and bot hits");
        // Its health bar: the set and its ability system made on the piece's channel, named, then full health (150 of 150) and the
        // hit (100 of 150), so the client sees a change and draws the bar and the cracks on the first swing.
        assert_eq!(first.len(), 5, "the health set is made, filled, then hit on the first swing");
        assert!(first.iter().all(|b| b.channel == PIECE_CHANNEL && !b.close));
        c.shots = vec![swing(PIECE_GUID), swing(PIECE_GUID)];
        let out = c.damage_pieces();
        assert_eq!(out.len(), 2, "the second swing sends only the new health (50), the third closes the broken piece's channel");
        assert!(!out[0].close && out[1].close);
        assert!(c.placed[0].health <= 0.0);
        // Nothing more happens to a piece that is already gone.
        c.shots = vec![swing(PIECE_GUID)];
        assert!(c.damage_pieces().is_empty());
        assert_eq!(c.shots.len(), 1);
    }

    /// A reliable bunch whose packet is never named in an ack goes again after the resend wait, with the same channel and
    /// sequence; acknowledging a later packet alone must not treat the earlier one as lost (1.8.1 only lists a few recent acks).
    #[test]
    fn a_lost_reliable_bunch_is_sent_again() {
        use super::*;
        let mut c = Conn::new(&[0; 20]);
        let first = c.send(&[], vec![update_bunch(40, 3, &[(19, float(1.0))])]);
        let second = c.send(&[], vec![update_bunch(41, 3, &[(19, float(2.0))])]);
        let (lost, got) = (parse_packet(&first[0]).unwrap().id, parse_packet(&second[0]).unwrap().id);
        assert_eq!(c.unacked.len(), 2);
        assert!(c.on_acks(&[got]).is_empty(), "a later ack clears only that packet");
        assert_eq!(c.unacked.len(), 1);
        assert_eq!(c.unacked[0].packet, lost);
        c.unacked[0].sent -= RESEND_AFTER;
        let resent = c.resend_overdue();
        assert_eq!(resent.len(), 1, "the earlier packet goes again after the wait");
        let again = parse_packet(&resent[0]).unwrap();
        assert!(again.id != lost);
        assert_eq!((again.bunches[0].channel, again.bunches[0].sequence, again.bunches[0].reliable), (3, 40, true));
        assert!(c.on_acks(&[again.id]).is_empty());
        assert!(c.unacked.is_empty());
    }

    /// 1.8.1 client packets name only a few recent server packet ids. Clearing those must not resend every older outstanding
    /// bunch (that was the bus-phase `ack starvation: 1536` path).
    #[test]
    fn a_partial_ack_list_does_not_resend_every_older_bunch() {
        use super::*;
        let mut c = Conn::new(&[0; 20]);
        let mut ids = Vec::new();
        for k in 0..50 {
            let packets = c.send(&[], vec![update_bunch(k, 3, &[(19, float(k as f32))])]);
            ids.push(parse_packet(&packets[0]).unwrap().id);
        }
        assert_eq!(c.unacked.len(), 50);
        let resent = c.on_acks(&[ids[47], ids[48], ids[49]]);
        assert!(resent.is_empty(), "must not implied-NAK the other 47: got {} resend packet(s)", resent.len());
        assert_eq!(c.unacked.len(), 47);
        assert!(c.unacked.iter().all(|u| !ids[47..].contains(&u.packet)));
    }

    /// A bus-sized flood of reliable bunches must not fill OutRec past [`SOFT_UNACKED`]; the rest wait in `pending_out` and drain
    /// once acks free slots (the live `ack starvation: 1536` / `(0 moves)` path).
    #[test]
    fn a_bus_loot_flood_stays_under_soft_unacked() {
        use super::*;
        let mut c = Conn::new(&[0; 20]);
        let flood: Vec<OutBunch> = (0..800).map(|k| update_bunch(k, 10 + k % 200, &[(19, float(k as f32))])).collect();
        let _ = c.send(&[], flood);
        assert!(c.unacked.len() <= SOFT_UNACKED, "unacked {}", c.unacked.len());
        assert!(!c.pending_out.is_empty(), "overflow must wait in pending_out");
        let held = c.pending_out.len();
        let ids: Vec<u32> = c.unacked.iter().map(|u| u.packet).collect();
        assert!(c.on_acks(&ids).is_empty());
        assert!(c.unacked.is_empty());
        let more = c.send(&[], vec![]);
        assert!(!more.is_empty(), "pending drains once acks free the soft window");
        assert!(c.unacked.len() <= SOFT_UNACKED);
        assert!(c.pending_out.len() < held);
    }

    /// Same-tick extras (bus / pawn) still go out when the soft window is full; held loot stays behind them.
    #[test]
    fn fresh_bunches_still_send_when_soft_window_full() {
        use super::*;
        let mut c = Conn::new(&[0; 20]);
        let flood: Vec<OutBunch> = (0..SOFT_UNACKED as u32).map(|k| update_bunch(k, 3, &[(19, float(k as f32))])).collect();
        let _ = c.send(&[], flood);
        assert_eq!(c.unacked.len(), SOFT_UNACKED);
        c.pending_out.push(update_bunch(900, 4, &[(19, float(9.0))]));
        let before = c.unacked.len();
        let packets = c.send(&[], vec![update_bunch(901, 5, &[(19, float(1.0))])]);
        assert!(!packets.is_empty());
        assert!(c.unacked.len() > before, "fresh bunch must ship past a full soft window");
        assert_eq!(c.pending_out.len(), 1, "held loot must stay pending");
    }

    /// Unacknowledged bunches go again after a wait that doubles each time, and many small ones share a packet the client can read
    /// whole (at most 1024 bytes).
    #[test]
    fn overdue_bunches_go_again_in_packets_the_client_reads_whole() {
        use super::*;
        let mut c = Conn::new(&[0; 20]);
        let bunches: Vec<OutBunch> = (0..200).map(|k| update_bunch(k, 3 + k % 50, &[(19, float(k as f32))])).collect();
        let packets = c.send(&[], bunches);
        assert!(packets.len() > 1);
        assert!(packets.iter().all(|p| p.len() <= 1024), "{:?}", packets.iter().map(|p| p.len()).collect::<Vec<_>>());
        assert_eq!(packets.iter().map(|p| parse_packet(p).unwrap().bunches.len()).sum::<usize>(), 200);
        assert!(c.resend_overdue().is_empty(), "not yet");
        for u in &mut c.unacked {
            u.sent -= RESEND_AFTER;
        }
        let again = c.resend_overdue();
        assert_eq!(again.iter().map(|p| parse_packet(p).unwrap().bunches.len()).sum::<usize>(), 200);
        assert!(c.unacked.iter().all(|u| u.tries == 1));
        for u in &mut c.unacked {
            u.sent -= RESEND_AFTER;
        }
        assert!(c.resend_overdue().is_empty(), "the second wait is twice as long");
    }

    #[test]
    fn acknowledgments_do_not_trigger_acknowledgment_loops() {
        let mut connection = super::Conn::new(&[0; 20]);
        let packet = super::build_packet_with(77, &[5, 6], &[]);
        let (replies, _) = connection.handle(&packet);
        assert!(replies.is_empty());
        assert!(connection.to_ack.is_empty());
        assert!(connection.send(&[], vec![]).is_empty());
    }

    #[test]
    fn packets_with_bunches_are_still_acknowledged() {
        let mut connection = super::Conn::new(&[0; 20]);
        let packet = super::build_packet(77, &[], &[(1, vec![255])]);
        let (replies, _) = connection.handle(&packet);
        assert!(replies.iter().any(|reply| super::parse_packet(reply).is_some_and(|packet| packet.acks.contains(&77))));
    }

    #[test]
    fn the_clients_first_packet_is_a_zero_handshake() {
        let observed: Vec<u8> = std::iter::once(0x01).chain(std::iter::repeat(0).take(23)).chain(std::iter::once(0x04)).collect();
        let h = super::parse_handshake(&observed).unwrap();
        assert_eq!((h.restart, h.timestamp, h.cookie.len()), (false, 0.0, 20));
        assert_eq!(super::build_handshake(false, 0.0, &[0; 20]), observed);
    }

    #[test]
    fn a_handshake_survives_a_round_trip() {
        let packet = super::build_handshake(true, 1234.5, &[7; 20]);
        let h = super::parse_handshake(&packet).unwrap();
        assert_eq!((h.restart, h.timestamp, h.cookie), (true, 1234.5, vec![7; 20]));
    }

    #[test]
    fn a_winterfest_beacon_packet_is_not_a_season_one_handshake() {
        let mut packet = [0; 52];
        packet[..6].copy_from_slice(&[0x47, 0x1a, 0x20, 0, 8, 0x50]);
        packet[51] = 0x10;
        assert!(super::parse_handshake(&packet).is_none());
        let mut legacy = super::build_handshake(false, 0.0, &[0; 20]);
        legacy[24] = 8;
        assert!(super::parse_handshake(&legacy).is_none());
        let nonfinite = super::build_handshake(false, f32::NAN, &[0; 20]);
        assert!(super::parse_handshake(&nonfinite).is_none());
    }

    #[test]
    fn the_cookie_is_checkable_and_the_ack_has_a_negative_timestamp() {
        let secret = b"secret-for-tests-secret-for-test";
        let cookie = super::cookie_for(secret, "127.0.0.1:5000", 12.5);
        assert_eq!(cookie.len(), 20);
        assert_eq!(cookie, super::cookie_for(secret, "127.0.0.1:5000", 12.5));
        assert_ne!(cookie, super::cookie_for(secret, "127.0.0.1:5001", 12.5));
        assert_ne!(cookie, super::cookie_for(secret, "127.0.0.1:5000", 12.6));
        let ack = super::parse_handshake(&super::build_handshake(false, -1.0, &cookie)).unwrap();
        assert!(ack.timestamp < 0.0 && ack.cookie == cookie);
    }

    #[test]
    fn a_dump_shows_offsets_and_notes_what_it_cut() {
        let d = hex_dump(&[1, 2, 3, 0xff], 16);
        assert_eq!(d, "0000  01 02 03 ff \n");
        assert!(hex_dump(&[0; 40], 16).ends_with("... 24 more bytes\n"));
    }

    #[test]
    fn bot_cover_walls_block_sight_and_bot_emote_bunches_target_the_bot_pawn_channel() {
        use super::*;
        for (bot_pos, threat) in [((800.0, 256.0, 0.0), (100.0, 256.0, 88.0)), ((256.0, 100.0, 0.0), (256.0, 800.0, 88.0))] {
            let (at, yaw) = bot_cover_wall(bot_pos, threat);
            let wall = Placed { channel: PIECE_CHANNEL, guid: PIECE_GUID, piece: default_piece(0, 0).unwrap(), at, yaw, mirrored: false, health: PIECE_HEALTH[0] };
            let pieces = [wall];
            struct Flat;
            impl super::super::bots::Ground for Flat {
                fn ground_z(&self, _: f32, _: f32) -> Option<f32> { Some(0.0) }
                fn line_of_sight(&self, _: (f32, f32, f32), _: (f32, f32, f32)) -> bool { true }
                fn random_land(&self, _: &mut super::super::bots::Rng) -> (f32, f32) { (0.0, 0.0) }
            }
            let cover = BuiltCover { inner: &Flat, pieces: &pieces };
            assert!(!super::super::bots::Ground::line_of_sight(&cover, (bot_pos.0, bot_pos.1, 70.0), (threat.0, threat.1, 70.0)));
        }
        let mut conn = Conn::new(&[0; 20]);
        let bunch = conn.pawn_emote_bunch(317, &EMOTE_PONY, true, false);
        assert_eq!(bunch.channel, 317);
        assert!(bunch.exports);
    }
}

/// Where the player's pawn is placed: `RETRORA_GS_SPAWN=x,y,z` (world units), else high over the middle of the island so
/// the pawn falls into the world.
pub fn spawn_point() -> (f32, f32, f32) {
    std::env::var("RETRORA_GS_SPAWN")
        .ok()
        .and_then(|v| {
            let p: Vec<f32> = v.split(',').filter_map(|c| c.trim().parse().ok()).collect();
            (p.len() == 3).then(|| (p[0], p[1], p[2]))
        })
        .or_else(|| {
            // The warmup is on the spawn island, as in the real game: one of its own start points (`FortPlayerStartWarmup` in
            // `Athena_POI_Lobby_001`, a level the client always has loaded), a little above it.
            let starts = warmup_starts();
            let pick = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.subsec_nanos() as usize).unwrap_or(0);
            starts.get(pick % starts.len().max(1)).map(|at| (at.0, at.1, at.2 + 100.0))
        })
        .unwrap_or((20_000.0, 20_000.0, 20_000.0))
}

/// The spawn island's warmup start points.
pub fn warmup_starts() -> Vec<(f32, f32, f32)> {
    map_actors("playerstart")
        .into_iter()
        .filter(|a| a.class == "FortPlayerStartWarmup" && a.world == SPAWN_ISLAND)
        .filter_map(|a| a.world_at)
        .collect()
}

/// The spawn island's level: where the warmup is, and the loot that is there before the bus.
pub const SPAWN_ISLAND: &str = "Athena_POI_Lobby_001";
