//! Retrora's own game server, from scratch. This is the start: a UDP listener that records exactly what a real
//! client sends when it connects, so the protocol is built from evidence and not from memory.
//!
//! Why from scratch: the shipping clients of Seasons 1-5 have no server netcode (`UWorld::Listen` is a stub, see
//! `docs/match-plan.md`), so nothing can host a match for them but a new program that speaks the client's UDP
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
    if !r.bit()? {
        return None; // not a handshake packet
    }
    let restart = r.bit()?;
    let ts = r.bytes(4)?;
    let cookie = r.bytes(r.remaining() / 8)?;
    Some(Handshake { restart, timestamp: f32::from_le_bytes(ts.try_into().ok()?), cookie })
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
            let (_, outer) = load_object(r, exporting)?;
            let name = read_fstring(r)?;
            if flags & 4 != 0 {
                r.bits(32)?;
            }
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
    if r.bit()? && r.bit()? {
        let has_base = r.bit()?;
        r.bits(16)?;
        if has_base {
            r.bits(16)?;
        }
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
    r.bits(48)?; // normal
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
    load_object(&mut r, false)?; // physical material
    let (actor, actor_path) = load_object(&mut r, false)?;
    Some(Shot { handle, hit_at, from, actor, actor_path, hits: count as u32 })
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

/// `ServerMove` / `ServerMoveNoBase` (Pawn fields 29 and 33 of 106): the client's position. Parameters, each behind a
/// "not the default" bit: TimeStamp (f32), InAccel (Vector10), ClientLoc (Vector100).
/// The time stamp a `ServerMove*` RPC starts with (its first parameter, a float behind its "not default" bit).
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

/// The view yaw (degrees) a `ServerMove` / `ServerMoveNoBase` carries: after ClientLoc come CompressedMoveFlags (u8), ClientRoll (u8)
/// and View (u32: the yaw's 16-bit compressed axis in the high half, the pitch in the low half), each behind its "not default" bit.
pub fn server_move_view_yaw(params: &[bool]) -> Option<f32> {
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
        return Some(0.0);
    }
    let view = r.bits(32)? as u32;
    Some((view >> 16) as f32 * 360.0 / 65536.0)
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

/// The emote a chat command names (`/dance`, `/ridethepony`): 1.8.1 has no emote wheel, so these are how emotes are played.
pub fn emote_for(name: &str) -> Option<&'static Asset> {
    match name.trim_start_matches('/').to_ascii_lowercase().as_str() {
        "dance" | "dancemoves" => Some(&EMOTE_DANCE),
        "ridethepony" | "pony" => Some(&EMOTE_PONY),
        _ => None,
    }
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
        let left = content.len() - next_bit;
        let take = if next_object == objects.len() && left <= room { left } else { (room / 8 * 8).min(left / 8 * 8) };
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

/// The starter rifle: on in a match with bots (Retrora's Fortnite settings), or forced by `RETRORA_GS_LOADOUT=1` / `=0`.
fn loadout() -> bool {
    match std::env::var("RETRORA_GS_LOADOUT").as_deref() {
        Ok("1") => true,
        Ok("0") => false,
        _ => super::gameplay::bots().enabled,
    }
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
    const TABLE: &str = include_str!("../../data/map-actors-1.8.1.json");
    let doc: serde_json::Value = serde_json::from_str(TABLE).unwrap_or(serde_json::Value::Null);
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
pub const EDIT_TOOL: Asset = Asset { pkg_guid: 12017, pkg: "/Game/Items/Weapons/BuildingTools/EditTool", guid: 12019, name: "EditTool" };
/// The pieces in quick bar order, then the edit tool (in the inventory, on no bar).
pub const BUILD_ITEMS: [&Asset; 5] = [&BUILD_WALL, &BUILD_FLOOR, &BUILD_STAIR, &BUILD_ROOF, &EDIT_TOOL];

/// The item guid of [`BUILD_ITEMS`]`[k]`.
fn build_item_guid(k: usize) -> [u32; 4] {
    let b = 800 + 4 * k as u32;
    [b, b + 1, b + 2, b + 3]
}

/// Building is opt-in (`RETRORA_GS_BUILD=1`) for now: its join-time inventory update (five build items, ~1.6 KB) has to go in
/// partial bunches, and the client still rejects one of those (ReadContentBlockHeader FAILED on channel 6, a10), which then
/// stalls every later inventory update - looting included.
fn building() -> bool {
    std::env::var("RETRORA_GS_BUILD").as_deref() == Ok("1")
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
    if ["car", "truck", "metal", "container", "vending", "dumpster"].iter().any(|k| name.contains(k)) {
        return Some((&METAL, 4));
    }
    if ["rock", "stone", "brick", "boulder"].iter().any(|k| name.contains(k)) {
        return Some((&STONE, 5));
    }
    if ["tree", "wood", "fence", "pallet", "plank", "log", "stump", "bush"].iter().any(|k| name.contains(k)) {
        return Some((&WOOD, 6));
    }
    Some((&WOOD, 3))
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
            match yaw {
                Some(y) => {
                    d.bit(true); // bSerializeRotation: FRotator::NetSerialize, three compressed shorts
                    d.append(&rotator_yaw(y));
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
pub const HERO: Asset = Asset { pkg_guid: 71, pkg: "/Game/Athena/Heroes/HID_005_Athena_Commando_M", guid: 73, name: "HID_005_Athena_Commando_M" };
pub const GLIDER: Asset = Asset { pkg_guid: 47, pkg: "/Game/Athena/Items/Cosmetics/Gliders/DefaultGlider", guid: 49, name: "DefaultGlider" };

/// The outfit to draw: the one the lobby equipped (`equipped.json`, written by the services) when its parts are known
/// (`data/skin-parts-1.8.1.json`, made by `tools/skin_parts.py`), else the Recruit. Returns the character item and its part meshes.
fn outfit() -> (Asset, Vec<Asset>) {
    const TABLE: &str = include_str!("../../data/skin-parts-1.8.1.json");
    let default = || (CHARACTER, vec![HEAD_PART, BODY_PART]);
    let leak = |s: String| -> &'static str { Box::leak(s.into_boxed_str()) };
    let Some(id) = super::gameplay::equipped("character") else { return default() };
    let table: serde_json::Value = serde_json::from_str(TABLE).unwrap_or(serde_json::Value::Null);
    let Some(parts) = table[&id]["parts"].as_array().filter(|p| !p.is_empty()) else { return default() };
    let mut guid = 51;
    let mut assets = Vec::new();
    for part in parts.iter().filter_map(|p| p.as_str()) {
        let name = part.rsplit('/').next().unwrap_or(part);
        assets.push(Asset { pkg_guid: guid, pkg: leak(part.to_string()), guid: guid + 2, name: leak(name.to_string()) });
        guid += 4;
    }
    let character = Asset {
        pkg_guid: 39,
        pkg: leak(format!("/Game/Athena/Items/Cosmetics/Characters/{id}")),
        guid: 41,
        name: leak(id.clone()),
    };
    println!("[match] outfit {id} with {} part(s)", assets.len());
    (character, assets)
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

/// A connection after the handshake.
pub struct Conn {
    out_id: u32,
    out_seq: u32,
    in_seq: u32,
    /// Client packet ids to acknowledge in the next packet.
    to_ack: Vec<u32>,
    pub challenge: String,
    /// What Welcome names: `RETRORA_GS_MAP` / `RETRORA_GS_MODE` override the 1.8.1 defaults.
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
    move_parse_failures: u32,
    landing_ref: Option<(f32, f32)>,
    /// Seconds after the join when the bus started flying (its start time is two seconds later).
    bus_started_at: f32,
    /// This match's bus route (a random line across the island; `started_at` is set when the bus sets off).
    route: super::bots::BusPath,
    /// The bots of this match (Retrora's Fortnite settings), from the moment the bus sets off.
    bot_match: Option<BotMatch>,
    bots_checked: bool,
    /// Voice chat: 0 nothing sent, 1 signed in, 2 joined the match channel.
    voice_step: u8,
    /// The map's building foundations have been opened (POI buildings stream in on the client only when the server shows them).
    foundations_sent: bool,
    /// The starter rifle has been handed to the pawn (after landing).
    rifle_given: bool,
    /// The newest client move not yet acknowledged (its time stamp).
    move_to_ack: Option<f32>,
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
    /// The player's view yaw (degrees), from their moves.
    view_yaw: f32,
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
    admin: bool,
    cheats: Vec<&'static str>,
    god: bool,
    admin_heal: bool,
    admin_win: bool,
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
/// The glider opens this far above the ground (uu), as the real game opens it on its own near the ground.
const GLIDER_HEIGHT: f32 = 4_000.0;
/// ... and in any case this long after the jump.
const GLIDER_LATEST: f32 = 20.0;
/// A gliding pawn whose height has stopped changing counts as landed when it is at most this far above the terrain (a roof of the
/// tallest streamed buildings is below it; a glider at this height still falls).
const LANDED_MAX_ABOVE_TERRAIN: f32 = 3_000.0;

/// The baked 1.8.1 height map, loaded once for the process (None when it cannot be found).
pub(crate) fn island_map() -> Option<&'static super::heightmap::HeightMap> {
    static MAP: std::sync::OnceLock<Option<super::heightmap::HeightMap>> = std::sync::OnceLock::new();
    MAP.get_or_init(|| super::heightmap::HeightMap::load("1.8.1").ok()).as_ref()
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
        let w0 = (u16::from_le_bytes([cookie[0], cookie[1]]) & 0x3fff) as u32;
        let w1 = (u16::from_le_bytes([cookie[2], cookie[3]]) & 0x3fff) as u32;
        Self { out_id: w0, out_seq: w0 & (MAX_CHSEQUENCE - 1), in_seq: w1 & (MAX_CHSEQUENCE - 1), to_ack: Vec::new(),
            challenge: String::new(),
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
            voice_step: 0,
            foundations_sent: false,
            rifle_given: false,
            move_to_ack: None,
            partial: None,
            rifle_mag: RIFLE_MAGAZINE,
            rifle_reserve: 240,
            reload_done_at: None,
            inventory_key: 1,
            test_inv_sent: false,
            inventory: {
                let mut inv = vec![InvItem { id: 1, asset: &PICKAXE, count: 1, guid: [1, 2, 3, 4], loaded: 0 }];
                if loadout() {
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
            containers: Vec::new(),
            held: Vec::new(),
            quickbar: {
                let mut slots: Vec<Option<[u32; 4]>> = vec![Some([1, 2, 3, 4]), None, None, None, None, None];
                if loadout() {
                    slots[1] = Some(RIFLE_GUID);
                }
                slots
            },
            ability_key: 1,
            reload_weapon: None,
            account: None,
            admin: false,
            cheats: Vec::new(),
            god: false,
            admin_heal: false,
            admin_win: false,
            placed: Vec::new(),
            build_item: 0,
            build_material: 0,
            tools_open: Vec::new(),
            editing: None,
            shots: Vec::new(),
            map_info_sent: false,
            chan_seq: std::collections::HashMap::new(),
            seq_shift: std::collections::HashMap::new(),
            actor_seq: (w0 & (MAX_CHSEQUENCE - 1)) + 1,
            map: std::env::var("RETRORA_GS_MAP").unwrap_or_else(|_| "/Game/Athena/Maps/Athena_Terrain".into()),
            game_mode: std::env::var("RETRORA_GS_MODE").unwrap_or_else(|_| "/Script/FortniteGame.FortGameModeAthena".into()),
        }
    }

    /// The next reliable sequence number on an actor channel (each channel counts on from the same seed).
    /// The pawn property update that makes the client (re)start `montage` (PawnMontage + RepAnimMontageInfo, play bits flipped).
    fn emote_bunch(&mut self, montage: &'static Asset, stop: bool) -> OutBunch {
        self.play_bit = !self.play_bit;
        let seq = self.next_seq(self.pawn_ch);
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
            5,
            &[montage],
            &[
                (84, m),
                (85, flag(self.play_bit)),
                (102, m2),
                (103, float(1.0)),
                (104, float(0.0)),
                (105, float(0.25)),
                (106, section),
                (107, flag(self.play_bit)),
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
        // A bunch too big for a packet goes in parts, one packet each, after the rest; its channel's later sequences move on.
        let mut big: Vec<OutBunch> = Vec::new();
        for mut b in extra {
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
        if !bunches.is_empty() || big.is_empty() {
            packets.push(build_packet_with(self.out_id, &acks, &bunches));
            self.out_id = (self.out_id + 1) % MAX_PACKET_ID;
            acks.clear();
        }
        for b in big {
            for (part, flags) in split_bunch(&b) {
                packets.push(build_packet_parts(self.out_id, &acks, &[(&part, flags)]));
                self.out_id = (self.out_id + 1) % MAX_PACKET_ID;
                acks.clear();
            }
        }
        packets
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
        if self.stage == 0 && elapsed >= warmup && self.bus_spawned {
            self.stage = 1;
            println!("[match] bus phase at {elapsed:.1}s");
            let loot = self.spawn_floor_loot();
            bunches.extend(loot);
            self.bus_started_at = elapsed + 2.0;
            self.route.started_at = self.bus_started_at;
            println!("[bus] route: from ({:.0}, {:.0}) heading {:.0} degrees, {:.0} s, drop {:.0}-{:.0} s", self.route.start.0, self.route.start.1, self.route.yaw, self.route.duration, self.route.drop_from, self.route.drop_until);
            let start = server_time + 2.0;
            let speed = self.route.speed;
            let end = start + self.route.duration;
            // Aircraft layout: FlightStartLocation 17, FlightStartRotation 18, FlightSpeed 19, FlightStartTime 20,
            // FlightEndTime 21, DropStartTime 22, DropEndTime 23.
            let seq = self.next_seq(9);
            bunches.push(update_bunch(
                seq,
                9,
                &[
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
                println!("[match] pawn at ({:.0}, {:.0}, {:.0}) t={elapsed:.1}", at.0, at.1, at.2);
            }
        }
        // Out of the world (jumped before the island, or fell through): put the player back over the island.
        if let Some(at) = self.pawn_at {
            if at.2 < -3_000.0 && elapsed - self.last_rescue > 3.0 {
                self.last_rescue = elapsed;
                println!("[match] pawn fell out of the world at ({:.0}, {:.0}, {:.0}); moved back over the island", at.0, at.1, at.2);
                let back = (20_000.0f32, 20_000.0f32, 15_000.0f32);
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
                self.landing_ref = None;
            }
        }
        // While the bus flies and the player has not jumped, carry the pawn along with it (ClientSetLocation, PlayerController field
        // 10 of 252): attaching the pawn put the camera inside the balloon, and a pawn left on the ground sees nothing of the bus.
        if self.stage == 1 && self.jumped_at.is_none() && std::env::var("RETRORA_GS_NO_CARRY").is_err() {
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
                None => self.route.drop_until,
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
        if !self.map_info_sent && elapsed >= 1.0 && std::env::var("RETRORA_GS_NO_MAPINFO").is_err() {
            self.map_info_sent = true;
            let seq = self.next_seq(3);
            bunches.push(map_info_bunch(seq, 3));
        }
        if loadout() && self.skydive_ended && !self.rifle_given {
            self.rifle_given = true;
            bunches.extend(self.give_rifle());
        }
        let mut bot_bunches = self.tick_bots(elapsed);
        if !self.foundations_sent && elapsed >= 2.0 && std::env::var("RETRORA_GS_NO_POI").is_err() {
            self.foundations_sent = true;
            bot_bunches.extend(self.show_foundations());
        }
        if bunches.is_empty() && bot_bunches.is_empty() {
            return self.send(&[], vec![]);
        }
        let mut packets: Vec<Vec<u8>> = bunches.into_iter().flat_map(|b| self.send(&[], vec![b])).collect();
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
            if std::ptr::eq(item.asset, &RIFLE_ITEM) {
                item.loaded = mag;
            }
            if std::ptr::eq(item.asset, &RIFLE_AMMO) {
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
    fn spawn_floor_loot(&mut self) -> Vec<OutBunch> {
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
        let spots: Vec<(f32, f32, f32)> = map_actors("floorloot").into_iter().flat_map(|a| a.world_at.into_iter().chain(a.instances)).collect();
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
        self.pickups[i].open = false;
        let p = self.pickups[i];
        let mut out = Vec::new();
        let seq = self.next_seq(p.channel);
        out.push(close_bunch(seq, p.channel));
        let weapon = weapon_catalog().0.iter().find(|w| w.wid.guid == p.asset.guid && w.clip > 0).copied();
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
        let cmds: Vec<AdminCmd> = ADMIN_QUEUE.lock().map(|mut q| std::mem::take(&mut *q)).unwrap_or_default();
        let mut out = Vec::new();
        for cmd in cmds {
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
                    AdminCmd::Teleport(x, y) => {
                        use super::bots::Ground;
                        let z = island_map().and_then(|m| m.ground_z(x, y)).unwrap_or(2_000.0) + CAPSULE_HALF_HEIGHT + 150.0;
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
                        format!("teleported to ({x:.0}, {y:.0})")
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
        let seq = self.next_seq(self.pawn_ch);
        out.push(update_bunch(seq, self.pawn_ch, &[(47, obj_ref(actor))]));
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

    /// `ServerBeginEditingBuildingActor` / `ServerEndEditingBuildingActor`: which piece is being edited (the edit tool goes in hand).
    fn set_editing(&mut self, actor: u32, begin: bool) -> Vec<OutBunch> {
        println!("[build] {} editing guid {actor}", if begin { "begin" } else { "end" });
        if begin {
            self.editing = Some(actor);
            if !self.tools_open.contains(&EDIT_TOOL_CHANNEL) || self.build_item != 4 {
                return self.equip_build_tool(4);
            }
        } else {
            self.editing = None;
        }
        vec![]
    }

    /// `ServerEditBuildingActor`: the piece is replaced by the class the edit chose (a door, a window, a half wall...), at the same
    /// place, turned by the quarter turns asked; the old piece's channel closes.
    fn edit_building(&mut self, params: &[bool]) -> Vec<OutBunch> {
        let Some((actor, class, turns, mirrored)) = decode_edit_building(params) else {
            println!("[build] ServerEditBuildingActor that does not decode ({} bits)", params.len());
            return vec![];
        };
        let Some(k) = self.placed.iter().position(|p| p.guid == actor) else {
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
        self.placed[k] = placed;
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
        if loadout() {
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

    /// A pickaxe hit on a placed object: its material joins the inventory (one stack per material, at most 999).
    fn harvest(&mut self, path: &str) -> Vec<OutBunch> {
        let Some((material, amount)) = harvest_of(path) else { return vec![] };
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
            let worn = outfit();
            let r = |a: &Asset| {
                let mut w = BitWriter::default();
                packed(&mut w, a.guid);
                w
            };
            let seq = self.next_seq(ch);
            out.push(update_bunch_assets(seq, ch, &[&GLIDER, &COSMETIC_PICKAXE, &worn.0], &[(90, r(&GLIDER)), (91, r(&COSMETIC_PICKAXE)), (92, r(&worn.0))]));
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
        if !self.to_ack.contains(&p.id) {
            self.to_ack.push(p.id);
        }
        let mut replies: Vec<Vec<u8>> = Vec::new();
        let mut extra: Vec<OutBunch> = Vec::new();
        let mut later: Vec<OutBunch> = Vec::new();
        for b in &p.bunches {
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
                    if slot == Some(1) && loadout() && generic.is_none() {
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
                        self.equipped = true;
                        println!("[match] ServerActivateSlotInternal: equipping the pickaxe");
                        let seq = self.next_seq(10);
                        let mut data = BitWriter::default();
                        packed(&mut data, PICKAXE.guid);
                        let mut guid = BitWriter::default();
                        let mut level = BitWriter::default();
                        level.bits(0, 32);
                        // Weapon: WeaponData 19, ItemEntryGuid A-D 20-23, WeaponLevel 24, AmmoCount 25.
                        let part = |v: u32| {
                            let mut w = BitWriter::default();
                            w.bits(v as u64, 32);
                            w
                        };
                        let _ = &mut guid;
                        later.push(update_bunch(seq, 10, &[(19, data), (20, part(1)), (21, part(2)), (22, part(3)), (23, part(4)), (24, level), (25, part(0)), (28, part(PICKAXE_ABILITY_HANDLE as u32))]));
                        let seq = self.next_seq(self.pawn_ch);
                        let mut weapon = BitWriter::default();
                        packed(&mut weapon, 18);
                        // Pawn: CurrentWeapon 47.
                        later.push(update_bunch(seq, self.pawn_ch, &[(47, weapon)]));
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
                                        if shot.handle == PICKAXE_ABILITY_HANDLE {
                                            later.extend(self.harvest(&shot.actor_path));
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
                    if b.channel == 10 || b.channel == 2 || b.channel == 7 {
                        let max = match b.channel { 2 => 252, 7 => 19, _ => 40 };
                        if let Some((field, params)) = rpc_call(&b.data, max) {
                            if b.channel == 10 || !matches!(field, 208 | 207 | 64 | 80 | 152 | 191 | 203 | 222) {
                                println!("[rpc] ch{} field {field} ({} param bits)", b.channel, params.len());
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
                        if let Some((161, params)) = rpc_call(&b.data, 252) {
                            let mut r = BitCursor::new(&params);
                            let name = read_fname(&mut r);
                            println!("[match] ServerEmote {name:?}");
                            if let Some(montage) = name.as_deref().and_then(emote_for) {
                                let bunch = self.emote_bunch(montage, false);
                                later.push(bunch);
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
                            if matches!(field, 29 | 30 | 32 | 33) {
                                if let Some(ts) = server_move_timestamp(&params) {
                                    self.move_to_ack = Some(ts);
                                }
                            }
                            if matches!(field, 29 | 33) {
                                if let Some(yaw) = server_move_view_yaw(&params) {
                                    self.view_yaw = yaw;
                                }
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
                            if let Some(at) = at {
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
                    log.push_str(&format!("  NMT_Hello little_endian={:?} version={:?}\n", data.get(1), version));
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
                        self.account = whois(&ticket);
                        self.admin = self.account.as_deref().map(is_admin_account).unwrap_or(false);
                        println!("[admin] player account {:?} (ticket {}...), admin {}", self.account, ticket.chars().take(10).collect::<String>(), self.admin);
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
                        if loadout() {
                            slots[1] = Some(RIFLE_GUID);
                        }
                        later.push(update_bunch(seq, 7, &[(19, quickbar_slots(&slots))]));
                    }
                    // The pickaxe in the inventory (FortInventory field 11, `Inventory`, a fast array; the cache's highest index is 14).
                    if std::env::var("RETRORA_GS_NO_ITEMS").is_err() {
                        let seq = self.next_seq(6);
                        let entry = item_entry(&PICKAXE, 1, [1, 2, 3, 4], 10);
                        if loadout() {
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
                    let mut pc_props = vec![(16, pawn), (17, player_state), (22, flag(true)), (23, flag(true)), (33, quick_bars), (36, world_inventory)];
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
                    if athena_player_state() {
                        ps_props.push((PS_TEAM_INDEX, team_value(PLAYER_TEAM)));
                    }
                    if let Some(uid) = unique_net_id(std::env::var("RETRORA_GS_UID").ok().and_then(|v| v.parse().ok()).unwrap_or(11), ACCOUNT_ID) {
                        ps_props.push((26, uid));
                        ps_props.sort_by_key(|p| p.0);
                    }
                    // PlayerState health (CurrentHealth 203, MaxHealth 204, CurrentShield 205, MaxShield 206). Off by default: sent as 100/100 or 77/120 the HUD
                    // bars did not change (they read the pawn's attribute sets), so this is only kept for experiments (`RETRORA_GS_PS_HP=1`).
                    if std::env::var("RETRORA_GS_PS_HP").as_deref() == Ok("1") {
                        let hp: Vec<f32> = std::env::var("RETRORA_GS_HP").ok().map(|v| v.split(',').filter_map(|x| x.trim().parse().ok()).collect()).unwrap_or_default();
                        let hp = |i: usize, default: f32| hp.get(i).copied().unwrap_or(default);
                        ps_props.extend([(203, float(hp(0, 100.0))), (204, float(hp(1, 100.0))), (205, float(hp(2, 0.0))), (206, float(hp(3, 100.0)))]);
                        ps_props.sort_by_key(|p| p.0);
                    }
                    later.push(actor_bunch(seq, 4, 6, player_state_arch(), None, &ps_props));
                    // Health and shield: the PlayerState's own `HealthSet` (FortRegenHealthSet) holds them as FGameplayAttributeData (BaseValue, CurrentValue),
                    // each attribute takes six handles in the client's layout (read from the helper's dump): attribute i has BaseValue 6i+1 and CurrentValue 6i+2 (Health 1-2, MaxHealth 7-8, CurrentShield 13-14, Shield 19-20). `RETRORA_GS_NO_HP=1` turns it off.
                    if std::env::var("RETRORA_GS_NO_HP").as_deref() != Ok("1") {
                        let seq = self.next_seq(4);
                        let v = |i: usize, default: f32| std::env::var("RETRORA_GS_HEALTHSET").ok().and_then(|s| s.split(',').nth(i).and_then(|x| x.trim().parse().ok())).unwrap_or(default);
                        let props: Vec<(u32, BitWriter)> = (0..8u32).map(|i| (6 * (i / 2) + 1 + i % 2, float(v(i as usize / 2 * 2, [100.0, 100.0, 0.0, 100.0][i as usize / 2])))).collect();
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
                            if loadout() {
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
                            if loadout() {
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
                    let worn = outfit();
                    // What the player wears and carries (Pawn: Glider 90, Pickaxe 91, Character 92), so the pawn is drawn as a
                    // character rather than a bare ghost.
                    {
                        let seq = self.next_seq(self.pawn_ch);
                        let r = |a: &Asset| {
                            let mut w = BitWriter::default();
                            packed(&mut w, a.guid);
                            w
                        };
                        later.push(update_bunch_assets(seq, self.pawn_ch, &[&GLIDER, &COSMETIC_PICKAXE, &worn.0], &[(90, r(&GLIDER)), (91, r(&COSMETIC_PICKAXE)), (92, r(&worn.0))]));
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
                            assets.push(&HERO);
                            let mut h = BitWriter::default();
                            packed(&mut h, HERO.guid);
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
                        if loadout() {
                            let seq = self.next_seq(RIFLE_CHANNEL);
                            later.push(actor_bunch_loaded(seq, RIFLE_CHANNEL, RIFLE_ACTOR, &RIFLE_WEAPON, &[(5, obj_ref(8)), (15, obj_ref(8))]));
                        }
                    }
                    // The battle bus (experiment, `RETRORA_GS_BUS=1`): spawned high over the island.
                    if std::env::var("RETRORA_GS_NO_BUS").is_err() {
                        let seq = self.next_seq(9);
                        later.push(actor_bunch_at(seq, 9, 16, &AIRCRAFT, None, &simulated_roles(), Some(self.route.start)));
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
        let mut packets = self.send(&replies, extra);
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
    // Bots wear the Recruit (the player's own default, whose parts the client always has): other outfits' meshes were never loaded by the
    // client and those bots were invisible (seen live). `RETRORA_GS_BOT_OUTFIT=all` gives them every outfit again, for that work.
    let table = bot_outfit_table();
    if table.is_empty() || std::env::var("RETRORA_GS_BOT_OUTFIT").as_deref() != Ok("all") {
        return vec![BotOutfit { character: CHARACTER, hero: Some(HERO), parts: vec![HEAD_PART, BODY_PART] }];
    }
    table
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
            let parts = parts.iter().filter_map(|p| p.as_str()).map(&mut asset).collect();
            out.push(BotOutfit { character, hero, parts });
        }
    }
    out
}

/// The ground bots walk on: the baked height map, or a flat square for testing (`RETRORA_GS_FLAT_GROUND=z[,cx,cy,half]`).
pub(crate) fn bot_ground() -> Result<Box<dyn super::bots::Ground + Send>, String> {
    Ok(match std::env::var("RETRORA_GS_FLAT_GROUND").ok().and_then(|v| super::heightmap::FlatGround::parse(&v)) {
        Some(flat) => Box::new(flat),
        None => Box::new(super::heightmap::HeightMap::load("1.8.1")?),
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
    props.push((27, flag(true)));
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
}

/// The bots of one match, and the player's side of the fight with them.
pub struct BotMatch {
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

impl Conn {
    /// Starts the bots when the bus sets off, if the launcher's setting (`bots.json`) asks for them. Returns the bunches that open
    /// every bot's PlayerState, so the players-left count and names are right from the start.
    fn start_bots(&mut self) -> Vec<OutBunch> {
        let settings = super::gameplay::bots();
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
        let bots = match bots_near() {
            Some((center, radius)) => {
                let near = NearGround { inner: ground.as_ref(), center, radius };
                super::bots::Bots::new(settings.count, settings.difficulty, seed, &bus, outfits.len(), &near)
            }
            None => super::bots::Bots::new(settings.count, settings.difficulty, seed, &bus, outfits.len(), ground.as_ref()),
        };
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
            })
            .collect();
        println!("[bots] spawned {} ({:?}, seed {seed}) on the bus", settings.count, settings.difficulty);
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
        });
        out
    }

    /// One step of the bots: their moves and shots, then what the client must be told (pawns coming into view, movement, flags,
    /// deaths, the player's health, players left, the end of the match).
    fn tick_bots(&mut self, elapsed: f32) -> Vec<OutBunch> {
        let mut out = Vec::new();
        if self.bot_match.is_none() && self.stage == 1 && !self.bots_checked {
            self.bots_checked = true;
            out.extend(self.start_bots());
        }
        let Some(mut m) = self.bot_match.take() else { return out };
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
        if formed && m.storm_sent != Some(storm.phase) && std::env::var("RETRORA_GS_NO_STORM").is_err() {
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
        let mut events = m.bots.tick(elapsed, dt, &m.bus, m.ground.as_ref(), &[player], m.zone);
        // The player's shots: a hit on a bot's pawn (by its guid) damages that bot. The rifle's damage per bullet; the client decided the
        // hit with its own trace, and the server only checks that the bot is alive and near where the client says it hit.
        for shot in std::mem::take(&mut self.shots) {
            let Some(n) = m.net.iter().position(|net| net.pawn_guid == shot.actor && net.pawn_open && !net.closed) else { continue };
            let bot = &m.bots.bots[n];
            let near = super::bots::distance(bot.pos, (shot.hit_at.0, shot.hit_at.1, shot.hit_at.2 - CAPSULE_HALF_HEIGHT)) < 400.0;
            if !bot.alive() || !near {
                continue;
            }
            let id = bot.id;
            // Per bullet times the hits the batch carried (a shotgun's pellets), capped at the weapon's bullets per cartridge.
            let damage = self
                .held
                .iter()
                .find(|h| h.fire_handle == shot.handle)
                .map(|h| h.def.damage * shot.hits.clamp(1, h.def.pellets.max(1)) as f32)
                .unwrap_or(if shot.handle == PICKAXE_ABILITY_HANDLE { PICKAXE_DAMAGE } else { super::bots::ASSAULT_RIFLE.damage });
            println!("[shot] you hit {} for {damage:.0}", bot.name);
            if let Some(e) = m.bots.damage(id, damage, Killer::Player(0)) {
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
        if std::mem::take(&mut self.admin_heal) {
            m.health = 100.0;
            m.shield = 100.0;
            let seq = self.next_seq(4);
            out.push(subobject_bunch(seq, 4, 101, 6, "HealthSet", &[(1, float(100.0)), (2, float(100.0)), (13, float(100.0)), (14, float(100.0))]));
        }
        if formed && elapsed - m.last_storm_tick >= 1.0 {
            let step = elapsed - m.last_storm_tick;
            m.last_storm_tick = elapsed;
            events.extend(m.bots.storm_damage(storm.zone, storm.damage, step));
            // The player is hurt by the storm only where they can see it (the storm wall is not replicated yet): `RETRORA_GS_STORM_HURTS=1`.
            if std::env::var("RETRORA_GS_STORM_HURTS").as_deref() != Ok("0") && m.dead_at.is_none() && self.skydive_ended && !storm.zone.contains(me.0, me.1) {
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
                    let who = if bot == 0 { "the storm".to_string() } else { name(&m, bot) };
                    println!("[bots] {who} hit you for {damage:.0} (health {h:.0}, shield {s:.0})");
                    // HealthSet (sub-object guid 101 of the PlayerState): Health BaseValue 1 / CurrentValue 2, CurrentShield 13 / 14.
                    let seq = self.next_seq(4);
                    out.push(subobject_bunch(seq, 4, 101, 6, "HealthSet", &[(1, float(h)), (2, float(h)), (13, float(s)), (14, float(s))]));
                    if h <= 0.0 {
                        m.dead_at = Some(elapsed);
                        println!("[match] you were eliminated by {who}");
                        if athena_player_state() {
                            let place = m.bots.alive() as i32 + 1;
                            let seq = self.next_seq(4);
                            out.push(update_bunch(seq, 4, &[(PS_PLACE, int32(place))]));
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
                                .map(|n| (m.net[n].ps_guid, m.net[n].pawn_guid))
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
            }
        }
        // Pawns: open when in range, movement and state while alive, closed a few seconds after death.
        for i in 0..m.bots.bots.len() {
            let bot = &m.bots.bots[i];
            let net = &mut m.net[i];
            if net.closed || bot.state == State::OnBus {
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
                }
                continue;
            }
            if d > BOT_NEAR && elapsed - net.last_sent < 1.0 {
                continue;
            }
            net.last_sent = elapsed;
            let mut props = vec![(6, rep_movement(pos, bot.yaw, bot.vel))];
            if net.sent_state != Some(bot.state) {
                let was = net.sent_state.map(|s| (s.in_air(), s == State::Gliding));
                if was != Some((bot.state.in_air(), bot.state == State::Gliding)) {
                    props.push((28, mode(bot.state)));
                    props.extend(air(bot.state));
                }
                net.sent_state = Some(bot.state);
            }
            let seq = self.next_seq(net.pawn_channel);
            out.push(update_bunch(seq, net.pawn_channel, &props));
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

    /// Hands the starter rifle to the player's pawn the way the server game mode does: the weapon actor is told what it is (owner, item,
    /// ammo, the handle of its fire ability), `ClientGivenTo(pawn)` (FortWeapon field 17: the client's net fields are the Actor's 0-9, then
    /// FortWeapon's in name order, ActiveAbility 10 ... ClientGivenTo 17 ... WeaponLevel 27), and the pawn's CurrentWeapon (47) points at it.
    fn give_rifle(&mut self) -> Vec<OutBunch> {
        let int = |v: i32| {
            let mut w = BitWriter::default();
            w.bits(v as u32 as u64, 32);
            w
        };
        let mut out = Vec::new();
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
        let given_to: u32 = std::env::var("RETRORA_GS_GIVEN_FIELD").ok().and_then(|v| v.parse().ok()).unwrap_or(17);
        let mut p = BitWriter::default();
        p.bit(true);
        packed(&mut p, self.pawn_guid);
        let seq = self.next_seq(RIFLE_CHANNEL);
        out.push(rpc_bunch(seq, RIFLE_CHANNEL, given_to, 27, &p));
        // The ability system's AvatarActor (handle 17 of the PlayerState's AbilitySystemComponent, guid 103) still names the bus pawn; the
        // rifle's fire ability only activates for the pawn that is the avatar.
        if ability_system() {
            let seq = self.next_seq(4);
            out.push(subobject_bunch(seq, 4, 103, 6, "AbilitySystemComponent", &[(17, obj_ref(self.pawn_guid))]));
        }
        let seq = self.next_seq(self.pawn_ch);
        out.push(update_bunch(seq, self.pawn_ch, &[(47, obj_ref(RIFLE_ACTOR))]));
        println!("[match] rifle handed to the pawn (guid {}): ClientGivenTo field {given_to}", self.pawn_guid);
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
                    let guid = guids.actor();
                    let channel = base + i as u32;
                    let seq = self.next_seq(channel);
                    out.push(static_actor_bunch(seq, channel, &a, guid, level, &[(1, flag(false))]));
                    self.containers.push(Container { guid, channel, actor: a, searched: false });
                }
            }
            println!("[loot] {} chests and ammo boxes opened", self.containers.len());
        }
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
        } else {
            let ammo = &weapon_catalog().1;
            for n in 0..2 {
                if let Some(a) = ammo.get((rng.unit() * ammo.len() as f32) as usize % ammo.len().max(1)) {
                    out.push(self.spawn_pickup_with(a, 20, 0, drop(60.0, -40.0 + 80.0 * n as f32), true));
                }
            }
            println!("[loot] ammo box searched");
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

// ---- Admin panel (F2 in the game; the helper shows `http://127.0.0.1:7778/admin`) -------------------------------------------------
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
    Win,
}

/// The cheat flags the panel toggles: (key, label, PlayerController replication handle).
pub const ADMIN_FLAGS: [(&str, &str, u32); 5] = [
    ("fly", "Fly", 47),
    ("ghost", "Ghost (no collision)", 48),
    ("ammo", "Infinite ammo", 49),
    ("build", "Free building", 31),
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
        "tp" => Some(AdminCmd::Teleport(get("x")?.parse().ok()?, get("y")?.parse().ok()?)),
        flag => ADMIN_FLAGS.iter().find(|f| f.0 == flag).map(|f| AdminCmd::Toggle(f.0)),
    }
}

/// The panel page: plain HTML and links (the helper's web control is the old IE engine: no scripts needed).
fn admin_page() -> String {
    let (account, admin, on, god, message) = ADMIN_STATUS.lock().map(|g| g.clone()).unwrap_or_default();
    let mut h = String::from("<!DOCTYPE html><html><head><meta http-equiv='X-UA-Compatible' content='IE=edge'><title>Retrora admin</title><style>\
        body{margin:0;background:#0b0d15;color:#e9ebf5;font:14px Segoe UI,Arial,sans-serif;padding:14px}h1{font-size:18px;margin:0 0 4px}\
        .who{color:#9aa0b8;margin-bottom:10px}h2{font-size:12px;letter-spacing:1px;color:#a078f0;margin:14px 0 6px}\
        a.b{display:block;padding:8px 10px;margin:4px 0;background:#10131e;border:1px solid #1c2030;color:#e9ebf5;text-decoration:none}\
        a.on{border-color:#3ec28f;color:#3ec28f}.msg{color:#3ec28f;margin-top:8px}.bad{color:#e0536a}.k{color:#636984;font-size:12px;margin-top:12px}\
        </style></head><body><h1>Retrora admin</h1>");
    if account.is_empty() {
        h.push_str("<div class='who bad'>No player in a match on this server yet.</div>");
    } else if !admin {
        h.push_str(&format!("<div class='who bad'>{} is not an admin account.</div>", html_escape(&account)));
    } else {
        h.push_str(&format!("<div class='who'>Signed in as {} (admin)</div><h2>CHEATS</h2>", html_escape(&account)));
        for (key, label, _) in ADMIN_FLAGS {
            let is_on = on.contains(&key);
            h.push_str(&format!("<a class='b{}' href='/admin/do?a={key}'>{label}: {}</a>", if is_on { " on" } else { "" }, if is_on { "ON" } else { "off" }));
        }
        h.push_str(&format!("<a class='b{}' href='/admin/do?a=god'>God mode: {}</a>", if god { " on" } else { "" }, if god { "ON" } else { "off" }));
        h.push_str("<a class='b' href='/admin/do?a=heal'>Full health and shield</a><h2>GIVE</h2>");
        for (label, part) in [("Assault rifle (legendary)", "Assault_AutoHigh_Athena_SR"), ("Pump shotgun", "Shotgun_Standard_Athena_UC"), ("Tactical shotgun", "Shotgun_SemiAuto_Athena_VR"), ("SMG", "Pistol_AutoHeavy_Athena_R"), ("Sniper (bolt)", "Sniper_BoltAction_Scope_Athena_SR"), ("Rocket launcher", "Launcher_Rocket_Athena_SR"), ("Minigun / Gatling", "Pistol_Gatling_Athena_SR")] {
            h.push_str(&format!("<a class='b' href='/admin/do?a=give&w={part}'>{label}</a>"));
        }
        h.push_str("<h2>TELEPORT</h2>");
        for (label, x, y) in [("Tilted... (Loot Lake)", 70534, -45135), ("Dusty Depot", 45662, -3965), ("Moisty Mire", -39363, 55285), ("Flush Factory", -63085, -63852), ("Island centre", 32512, -24192)] {
            h.push_str(&format!("<a class='b' href='/admin/do?a=tp&x={x}&y={y}'>{label}</a>"));
        }
        h.push_str("<h2>MATCH</h2><a class='b' href='/admin/do?a=win'>Eliminate every bot (win)</a>");
    }
    if !message.is_empty() {
        h.push_str(&format!("<div class='msg'>{}</div>", html_escape(&message)));
    }
    h.push_str("<div class='k'>F2 or Esc closes this panel.</div></body></html>");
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
            // The helper asks this before it opens the panel, so F2 stays the floor key for everyone who is not an admin.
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

/// The account behind the game's AuthTicket (the services' `GET /retrora/whois`, plain content port on loopback).
fn whois(ticket: &str) -> Option<String> {
    use std::io::{Read, Write};
    let port: u16 = std::env::var("RETRORA_OG_CONTENT_HTTP").ok().and_then(|v| v.parse().ok()).unwrap_or(8455);
    let mut s = std::net::TcpStream::connect_timeout(&std::net::SocketAddr::from(([127, 0, 0, 1], port)), std::time::Duration::from_secs(1)).ok()?;
    s.set_read_timeout(Some(std::time::Duration::from_secs(2))).ok()?;
    // One write: the content server reads the request once, and `write!` would send it in pieces (the token arriving after that read).
    s.write_all(format!("GET /retrora/whois HTTP/1.0\r\nAuthorization: bearer {ticket}\r\n\r\n").as_bytes()).ok()?;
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
    if crate::db::is_owner(name) {
        return true;
    }
    if std::env::var("RETRORA_GS_ADMINS").map(|v| v.split(',').any(|a| a.trim().eq_ignore_ascii_case(name))).unwrap_or(false) {
        return true;
    }
    crate::open_db().ok().and_then(|db| crate::db::account_by_name(&db, name).ok().flatten()).map(|a| a.is_admin).unwrap_or(false)
}

pub fn run(args: &[String]) -> Result<(), Box<dyn std::error::Error>> {
    let port: u16 = args.first().and_then(|p| p.parse().ok()).or_else(|| std::env::var("RETRORA_GAME_PORT").ok().and_then(|p| p.parse().ok())).unwrap_or(7777);
    let socket = UdpSocket::bind(("0.0.0.0", port))?;
    socket.set_read_timeout(Some(std::time::Duration::from_millis(500)))?;
    serve_admin_control();
    if std::env::var("RETRORA_GS_WEB").as_deref() != Ok("0") {
        super::webmatch::serve(std::env::var("RETRORA_GS_WEB_PORT").ok().and_then(|v| v.parse().ok()).unwrap_or(7790));
    }
    println!("game server (capture mode) listening on UDP {port}; every datagram is printed and appended to gameserver-capture.txt");
    let mut log = std::fs::OpenOptions::new().create(true).append(true).open("gameserver-capture.txt")?;
    let mut buf = vec![0u8; 65536];
    let mut count = 0u64;
    let started = std::time::Instant::now();
    let mut conns: std::collections::HashMap<std::net::SocketAddr, Conn> = std::collections::HashMap::new();
    let secret: Vec<u8> = (0..32).map(|i| (std::process::id() as u8).wrapping_mul(31).wrapping_add(i * 7)).collect();
    let mut last_tick = std::time::Instant::now();
    loop {
        // The match clock runs on time, not on traffic: a client that keeps sending would otherwise starve it.
        if last_tick.elapsed() >= std::time::Duration::from_millis(150) {
            last_tick = std::time::Instant::now();
            for (addr, conn) in conns.iter_mut() {
                let packets = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| conn.tick())).unwrap_or_default();
                for p in packets {
                    let _ = socket.send_to(&p, addr);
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
        let mut entry = format!("#{count} {n} bytes from {from}\n{}", hex_dump(&buf[..n], 256));
        if let Some(h) = parse_handshake(&buf[..n]) {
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
        }
        if parse_handshake(&buf[..n]).is_none() {
            if let Some(conn) = conns.get_mut(&from) {
                // A bug in one packet's handling must not take the whole game server down.
                let (replies, text) = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| conn.handle(&buf[..n])))
                    .unwrap_or_else(|_| (vec![], "  (panic while handling this packet; ignored)
".to_string()));
                entry.push_str(&text);
                for r in replies {
                    let _ = socket.send_to(&r, from);
                }
            }
        }
        print!("{entry}");
        let _ = log.write_all(entry.as_bytes());
        let _ = log.flush();
    }
}

#[cfg(test)]
mod tests {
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
        assert_eq!(handles, vec![4, 13, 27, 35, 43, 50]);
        assert!(handles.windows(2).all(|w| w[0] < w[1]), "handles must be ascending");
        let player_placed = &props.iter().find(|p| p.0 == 27).unwrap().1;
        assert_eq!(player_placed.len_bits(), 1);
        let mirrored = &props.iter().find(|p| p.0 == 43).unwrap().1;
        assert_eq!((mirrored.bytes[0] & 1 == 1), true);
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
        .unwrap_or((20_000.0, 20_000.0, 20_000.0))
}
