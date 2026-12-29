//! Retrora's in-process helper.
//!
//! Loaded by the game as its `xinput1_3.dll` (a proxy: the build's own copy is kept beside it as
//! `xinput1_3_orig.dll` and every XInput call is forwarded to it, so controllers keep working).
//! When it is loaded it starts one thread that writes `retrora-helper.log` next to the game and, in
//! later steps, asks the engine to open a map as a listen server (see `docs/research-servers-and-voice.md`, M2).
//!
//! This step only proves the loading: the log says which process loaded it and where the game's
//! module is. Nothing in the game is changed.

mod helios_starts;
mod bot_policy;
mod modern;
mod retrora_settings;
use std::ffi::c_void;
use std::io::Write;
use std::sync::atomic::{AtomicIsize, AtomicUsize, Ordering};

#[link(name = "kernel32")]
unsafe extern "system" {
    fn LoadLibraryW(name: *const u16) -> isize;
    fn GetProcAddress(module: isize, name: *const u8) -> usize;
    fn GetModuleFileNameW(module: isize, buffer: *mut u16, size: u32) -> u32;
    fn GetModuleHandleW(name: *const u16) -> isize;
    fn GetCurrentProcessId() -> u32;
    fn GetCommandLineW() -> *const u16;
    fn VirtualProtect(address: *mut c_void, size: usize, new: u32, old: *mut u32) -> i32;
    fn VirtualAlloc(address: *mut c_void, size: usize, kind: u32, protect: u32) -> *mut c_void;
    fn Sleep(ms: u32);
    fn GetCurrentThreadId() -> u32;
    fn VirtualQuery(address: *const c_void, buffer: *mut MemInfo, length: usize) -> usize;
    fn GetCurrentProcess() -> isize;
    fn ReadProcessMemory(process: isize, address: *const c_void, buffer: *mut c_void, size: usize, read: *mut usize) -> i32;
    fn CreateToolhelp32Snapshot(flags: u32, process: u32) -> isize;
    fn Thread32First(snapshot: isize, entry: *mut ThreadEntry) -> i32;
    fn Thread32Next(snapshot: isize, entry: *mut ThreadEntry) -> i32;
    fn OpenThread(access: u32, inherit: i32, id: u32) -> isize;
    fn SuspendThread(thread: isize) -> u32;
    fn ResumeThread(thread: isize) -> u32;
    fn CloseHandle(handle: isize) -> i32;
    fn CreateFileW(name: *const u16, access: u32, share: u32, security: *const c_void, create: u32, flags: u32, template: isize) -> isize;
    fn ReadFile(handle: isize, buffer: *mut u8, size: u32, read: *mut u32, overlapped: *const c_void) -> i32;
    fn WriteFile(handle: isize, buffer: *const u8, size: u32, written: *mut u32, overlapped: *const c_void) -> i32;
    fn WaitNamedPipeW(name: *const u16, timeout: u32) -> i32;
}

fn rac_heartbeat_ok(line: &str) -> bool {
    let mut parts = line.split_whitespace();
    parts.next() == Some("OK") && matches!(parts.next(), Some("1.0.0" | "1.0.1"))
}

fn rac_pipe_request(command: &str) -> Option<String> {
    rac_pipe_request_on(r"\\.\pipe\RetroraAntiCheat", command).or_else(|| rac_pipe_request_on(r"\\.\pipe\RetroraRAC", command))
}

fn rac_pipe_request_on(pipe: &str, command: &str) -> Option<String> {
    let name = wide(pipe);
    unsafe {
        WaitNamedPipeW(name.as_ptr(), 1500);
        let handle = CreateFileW(name.as_ptr(), 0xC000_0000, 3, std::ptr::null(), 3, 0x80, 0);
        if handle == 0 || handle == -1 {
            return None;
        }
        let mut payload = command.as_bytes().to_vec();
        payload.push(b'\n');
        let mut written = 0u32;
        if WriteFile(handle, payload.as_ptr(), payload.len() as u32, &mut written, std::ptr::null()) == 0 {
            CloseHandle(handle);
            return None;
        }
        let mut buf = vec![0u8; 16384];
        let mut read = 0u32;
        let ok = ReadFile(handle, buf.as_mut_ptr(), buf.len() as u32, &mut read, std::ptr::null());
        CloseHandle(handle);
        if ok == 0 {
            return None;
        }
        Some(String::from_utf8_lossy(&buf[..read as usize]).trim().to_string())
    }
}

fn rac_service_running() -> bool {
    for attempt in 0..8 {
        if rac_pipe_request("HEARTBEAT").as_deref().is_some_and(rac_heartbeat_ok) {
            return true;
        }
        if attempt < 7 {
            unsafe { Sleep(500); }
        }
    }
    false
}

#[repr(C)]
struct ThreadEntry {
    size: u32,
    usage: u32,
    thread_id: u32,
    owner: u32,
    base_priority: i32,
    delta_priority: i32,
    flags: u32,
}

/// Runs `f` with every other thread of this process suspended, so code that is executed all the time can be patched
/// without another thread reading half of the new bytes.
unsafe fn with_other_threads_suspended<T>(f: impl FnOnce() -> T) -> T {
    unsafe {
        let me = GetCurrentThreadId();
        let mut suspended: Vec<isize> = Vec::new();
        let snapshot = CreateToolhelp32Snapshot(0x4, 0);
        if snapshot != -1 && snapshot != 0 {
            let mut entry = ThreadEntry { size: std::mem::size_of::<ThreadEntry>() as u32, usage: 0, thread_id: 0, owner: 0, base_priority: 0, delta_priority: 0, flags: 0 };
            let pid = GetCurrentProcessId();
            let mut more = Thread32First(snapshot, &mut entry);
            while more != 0 {
                if entry.owner == pid && entry.thread_id != me {
                    let h = OpenThread(0x2, 0, entry.thread_id);
                    if h != 0 {
                        SuspendThread(h);
                        suspended.push(h);
                    }
                }
                more = Thread32Next(snapshot, &mut entry);
            }
            CloseHandle(snapshot);
        }
        let result = f();
        for h in suspended {
            ResumeThread(h);
            CloseHandle(h);
        }
        result
    }
}

/// This DLL's own handle, from `DllMain`.
static SELF: AtomicIsize = AtomicIsize::new(0);
/// The handle of the build's original `xinput1_3.dll`, once loaded (0 = not loaded / absent).
static REAL: AtomicIsize = AtomicIsize::new(0);
static GET_STATE: AtomicUsize = AtomicUsize::new(0);
static SET_STATE: AtomicUsize = AtomicUsize::new(0);
static GET_CAPS: AtomicUsize = AtomicUsize::new(0);
static ENABLE: AtomicUsize = AtomicUsize::new(0);

/// `ERROR_DEVICE_NOT_CONNECTED`: what XInput answers when no controller is plugged in, which is
/// also what a game with no controller support expects to be told.
const NOT_CONNECTED: u32 = 1167;

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// The full path of a module as text.
fn module_path(module: isize) -> String {
    let mut buf = vec![0u16; 1024];
    let n = unsafe { GetModuleFileNameW(module, buf.as_mut_ptr(), buf.len() as u32) } as usize;
    String::from_utf16_lossy(&buf[..n.min(buf.len())])
}

/// The folder this DLL sits in (the game's `Binaries/Win64`).
fn own_dir() -> std::path::PathBuf {
    let p = module_path(SELF.load(Ordering::Relaxed));
    std::path::Path::new(&p).parent().map(|d| d.to_path_buf()).unwrap_or_default()
}

fn log(line: &str) {
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(own_dir().join("retrora-helper.log")) {
        let _ = writeln!(f, "{line}");
    }
}

// ---- Net tracing (1.8.1 only, `RETRORA_TRACE_NET=1`) -------------------------------------------------------------
// The shipping client logs almost nothing about a network bunch it rejects, so the from-scratch game server
// (`server/src/gameserver.rs`) is debugged by watching the client's own parser. This swaps one slot of
// `UPackageMapClient`'s vtable (`SerializeNewActor`, slot 0x248/8) for a wrapper that logs the read position of the
// bunch before and after the real call, and what the call returned. Nothing else in the game changes.
static REAL_SNA: AtomicUsize = AtomicUsize::new(0);
/// RVA of the vtable slot that holds `UPackageMapClient::SerializeNewActor` in the 1.8.1 client.
const SNA_SLOT_RVA: usize = 0x48800b0;

unsafe fn ar_state(ar: usize) -> (u8, i64, i64) {
    unsafe { (*((ar + 0x28) as *const u8), *((ar + 0xa0) as *const i64), *((ar + 0x98) as *const i64)) }
}

extern "system" fn serialize_new_actor_wrapper(this: usize, ar: usize, channel: usize, actor: *mut usize) -> u8 {
    unsafe {
        let (f0, p0, n0) = ar_state(ar);
        log(&format!("SerializeNewActor in: flags {f0:#x} pos {p0} of {n0} bits"));
        let real: extern "system" fn(usize, usize, usize, *mut usize) -> u8 = std::mem::transmute(REAL_SNA.load(Ordering::Relaxed));
        let r = real(this, ar, channel, actor);
        let (f1, p1, _) = ar_state(ar);
        log(&format!("SerializeNewActor out: returned {r} actor {:#x} flags {f1:#x} pos {p1}", if actor.is_null() { 0 } else { *actor }));
        r
    }
}

static REAL_RB: AtomicUsize = AtomicUsize::new(0);
/// RVA of the vtable slot that holds `UActorChannel::ReceivedBunch` (function at RVA 0x213df80).
const RB_SLOT_RVA: usize = 0x498b458;

extern "system" fn received_bunch_wrapper(this: usize, bunch: usize) {
    unsafe {
        let (f0, p0, n0) = ar_state(bunch);
        let mut dump = String::new();
        for i in 0..(0xe0 / 8) {
            dump.push_str(&format!("{:x} ", *((bunch + 0x28 + i * 8) as *const u64)));
        }
        log(&format!("UActorChannel::ReceivedBunch in: flags {f0:#x} pos {p0} of {n0}; channel+0x30..: {:#x}; bunch+0x28: {dump}", *((this + 0x30) as *const u32)));
        let real: extern "system" fn(usize, usize) = std::mem::transmute(REAL_RB.load(Ordering::Relaxed));
        real(this, bunch);
        let (f1, p1, _) = ar_state(bunch);
        log(&format!("UActorChannel::ReceivedBunch out: flags {f1:#x} pos {p1}; channel flags {:#x}", *((this + 0x30) as *const u32)));
    }
}

/// Puts a jump to `wrapper` over the first `stolen` bytes of `target` (which must be whole,
/// position-independent instructions) and returns a trampoline that runs them and continues in `target`.
unsafe fn detour(target: usize, stolen: usize, wrapper: usize) -> Result<usize, String> {
    unsafe {
        if stolen < 14 {
            return Err(format!("{stolen} bytes is too few for the 14-byte jump"));
        }
        let tramp = VirtualAlloc(std::ptr::null_mut(), 64, 0x3000, 0x40) as *mut u8;
        if tramp.is_null() {
            return Err("no memory for a trampoline".into());
        }
        std::ptr::copy_nonoverlapping(target as *const u8, tramp, stolen);
        let back = tramp.add(stolen);
        *back = 0xff;
        *back.add(1) = 0x25;
        std::ptr::copy_nonoverlapping([0u8; 4].as_ptr(), back.add(2), 4);
        std::ptr::copy_nonoverlapping((target + stolen).to_le_bytes().as_ptr(), back.add(6), 8);
        let mut old = 0u32;
        if VirtualProtect(target as *mut c_void, stolen, 0x40, &mut old) == 0 {
            return Err("could not make the code writable".into());
        }
        let mut patch = vec![0x90u8; stolen];
        patch[0] = 0xff;
        patch[1] = 0x25;
        patch[2..6].copy_from_slice(&[0, 0, 0, 0]);
        patch[6..14].copy_from_slice(&wrapper.to_le_bytes());
        std::ptr::copy_nonoverlapping(patch.as_ptr(), target as *mut u8, stolen);
        VirtualProtect(target as *mut c_void, stolen, old, &mut old);
        Ok(tramp as usize)
    }
}

static REAL_RNB: AtomicUsize = AtomicUsize::new(0);

/// `UChannel::ReceivedNextBunch(this, FInBunch&, bool& bOutSkipAck)` (RVA 0x213f780).
extern "system" fn received_next_bunch_wrapper(this: usize, bunch: usize, skip: *mut u8) -> u8 {
    unsafe {
        let (f0, p0, n0) = ar_state(bunch);
        let flags = *((bunch + 0xd4) as *const u8);
        let flags2 = *((bunch + 0xd5) as *const u8);
        log(&format!(
            "ReceivedNextBunch in: bunch flags {flags:#x}/{flags2:#x} ch {} seq {} err {f0:#x} pos {p0} of {n0}; channel idx {} type {} flags {:#x} vtable {:#x}",
            *((bunch + 0xc8) as *const u32), *((bunch + 0xd0) as *const u32),
            *((this + 0x34) as *const u32), *((this + 0x44) as *const u32), *((this + 0x30) as *const u32), *(this as *const usize)
        ));
        let mut raw = String::new();
        for i in 0..8 {
            raw.push_str(&format!("{:08x} ", *((bunch + 0xb0 + i * 4) as *const u32)));
        }
        let mut ch = String::new();
        for i in 0..24 {
            ch.push_str(&format!("{:08x} ", *((this + 0x28 + i * 4) as *const u32)));
        }
        log(&format!("   bunch+0xb0: {raw}
   channel+0x28: {ch}"));
        let real: extern "system" fn(usize, usize, *mut u8) -> u8 = std::mem::transmute(REAL_RNB.load(Ordering::Relaxed));
        let r = real(this, bunch, skip);
        let (f1, p1, _) = ar_state(bunch);
        log(&format!("ReceivedNextBunch out: returned {r} err {f1:#x} pos {p1}"));
        r
    }
}

static REAL_RCBP: AtomicUsize = AtomicUsize::new(0);
static REAL_RCBH: AtomicUsize = AtomicUsize::new(0);

/// `UActorChannel::ReadContentBlockPayload(this, FNetBitReader&/bunch, ...)` (RVA 0x213a520).
extern "system" fn read_content_block_payload_wrapper(this: usize, bunch: usize, a3: usize, a4: usize) -> usize {
    unsafe {
        let (f0, p0, n0) = ar_state(bunch);
        log(&format!("ReadContentBlockPayload in: err {f0:#x} pos {p0} of {n0}"));
        let real: extern "system" fn(usize, usize, usize, usize) -> usize = std::mem::transmute(REAL_RCBP.load(Ordering::Relaxed));
        let r = real(this, bunch, a3, a4);
        let (f1, p1, _) = ar_state(bunch);
        log(&format!("ReadContentBlockPayload out: returned {r:#x} err {f1:#x} pos {p1}"));
        r
    }
}

/// `UActorChannel::ReadContentBlockHeader(this, FInBunch&, bool& bObjectDeleted, bool& bHasRepLayout)` (RVA 0x2139920).
extern "system" fn read_content_block_header_wrapper(this: usize, bunch: usize, deleted: *mut u8, rep: *mut u8) -> usize {
    unsafe {
        let (f0, p0, n0) = ar_state(bunch);
        log(&format!("ReadContentBlockHeader in: err {f0:#x} pos {p0} of {n0}"));
        let real: extern "system" fn(usize, usize, *mut u8, *mut u8) -> usize = std::mem::transmute(REAL_RCBH.load(Ordering::Relaxed));
        let r = real(this, bunch, deleted, rep);
        let (f1, p1, _) = ar_state(bunch);
        log(&format!("ReadContentBlockHeader out: returned {r:#x} deleted {} hasRepLayout {} err {f1:#x} pos {p1}", *deleted, *rep));
        r
    }
}

// ---- The client's own list of replicated functions and properties, per class ------------------------------------
// RPC indices (and the order of the property handles) come from the game's reflection data, which is not in
// any file we can read, so the running client is asked: `FClassNetCacheMgr::GetClassNetCache` (RVA 0x13c6d90) is
// wrapped and, for the classes a match needs, the cache it returns is dumped by name.
static GNAMES: AtomicUsize = AtomicUsize::new(0);
static NAMES_TRIED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
static REAL_CNC: AtomicUsize = AtomicUsize::new(0);
static DUMPED: Mutex<Vec<usize>> = Mutex::new(Vec::new());
static THE_MODULE: AtomicUsize = AtomicUsize::new(0);

fn read_bytes(address: usize, len: usize) -> Vec<u8> {
    let mut buf = vec![0u8; len];
    let mut got = 0usize;
    let ok = unsafe { ReadProcessMemory(GetCurrentProcess(), address as *const c_void, buf.as_mut_ptr() as *mut c_void, len, &mut got) };
    if ok == 0 {
        got = 0;
    }
    buf.truncate(got);
    buf
}

/// The global name table: found by looking for a table whose first entry is "None".
unsafe fn find_gnames(module: usize) -> usize {
    let mut found = 0usize;
    unsafe {
        for (start, end) in writable_sections(module) {
            scan_words(start, end, |address, word| {
                if found != 0 || word == 0 {
                    return;
                }
                // Either the table is inline in the module (`address` holds the first chunk pointer) or the
                // module holds a pointer to it (`word` is the table).
                let first = read_u64(word);
                if first == 0 {
                    return;
                }
                // Any word is tried as a pointer, so the arithmetic wraps: `read_bytes` goes through ReadProcessMemory and a wild
                // address only reads nothing, but a debug build panicked on the overflow ("attempt to add with overflow").
                if read_bytes(first.wrapping_add(0x10), 5) == b"None\0" {
                    found = address;
                    return;
                }
                let entry = read_u64(first);
                if entry != 0 && read_bytes(entry.wrapping_add(0x10), 5) == b"None\0" {
                    found = word;
                }
            });
            if found != 0 {
                break;
            }
        }
    }
    found
}


// ---- Class dump (RETRORA_DUMP_CLASSES=1): the properties of the ability-system classes, read from the running game ----------
// The server cannot replicate the ability system without knowing its classes' property handles, and those classes are only ever
// looked at by the game when something of that class arrives. So they are read straight from memory: the name table gives the name's
// index, a scan for an object whose FName is that index and whose class is "Class" finds the UClass, and the UField chain (Children, at
// +0x38; Next at +0x28) lists its properties with their raw words (ArrayDim, ElementSize, flags, RepIndex, offset).
fn dump_classes() {
    let module = THE_MODULE.load(Ordering::Relaxed);
    let mut table = GNAMES.load(Ordering::Relaxed);
    if table == 0 {
        table = unsafe { find_gnames(module) };
        GNAMES.store(table, Ordering::Relaxed);
    }
    if table == 0 {
        log("class dump: no name table");
        return;
    }
    let exact: Vec<String> = std::env::var("RETRORA_DUMP_NAMES").unwrap_or_else(|_| "FortHealthSet,FortRegenHealthSet,FortAbilitySystemComponentAthena,FortAbilitySystemComponent,AbilitySystemComponent,FortAttributeSet,AttributeSet,ActorComponent,GameplayTasksComponent,FortPlayerState,FortPlayerStateZone,FortPlayerStateAthena,FortPawn,FortPlayerPawn,FortPlayerPawnAthena,FortPlayerControllerZone,FortPlayerControllerAthena,FortPlayerController,GameplayAttributeData,GameplayAbilitySpecContainer,GameplayAbilitySpec,GameplayAbilitySpecHandle,PredictionKey,ActiveGameplayEffectsContainer,ActiveGameplayEffect,FastArraySerializer,FastArraySerializerItem,ReplicatedPredictionKeyMap,MinimalReplicationTagCountMap,FortGameplayAbility,GameplayAbility".into()).split(',').map(|s| s.trim().to_string()).collect();
    let mut ids: std::collections::HashMap<u32, String> = std::collections::HashMap::new();
    let mut index = 0u32;
    loop {
        let chunk = read_u64(table + (index as usize >> 14) * 8);
        if chunk == 0 {
            break;
        }
        let entry = read_u64(chunk + (index as usize & 16383) * 8);
        if entry != 0 {
            let name = fname_string(index);
            if exact.iter().any(|w| *w == name) {
                ids.insert(index, name);
            }
        }
        index += 1;
        if index > 3_000_000 {
            break;
        }
    }
    log(&format!("class dump: {index} names, {} match", ids.len()));
    let mut names: Vec<&String> = ids.values().collect();
    names.sort();
    log(&format!("class dump names: {}", names.iter().map(|n| n.as_str()).collect::<Vec<_>>().join(", ")));
    let mut found: Vec<(usize, String)> = Vec::new();
    for (start, end, writable, image) in regions() {
        if !writable || image {
            continue;
        }
        scan_words(start, end, |address, word| {
            if word >= 0x4000_0000 || !ids.contains_key(&(word as u32)) || address < 0x18 {
                return;
            }
            let object = address - 0x18;
            let class = read_u64(object + 0x10);
            if class != 0 && matches!(object_name(class).as_str(), "Class" | "ScriptStruct") && !found.iter().any(|f| f.0 == object) {
                found.push((object, ids[&(word as u32)].clone()));
            }
        });
    }
    log(&format!("class dump: {} class objects", found.len()));
    let classes = found.clone();
    for (object, name) in found {
        let super_class = read_u64(object + 0x30);
        log(&format!("CLASS {name} at {object:#x} super {} size {}", object_name(super_class), read_u64(object + 0x40) & 0xffff_ffff));
        let mut field = read_u64(object + 0x38);
        let mut guard = 0;
        while field != 0 && guard < 300 {
            guard += 1;
            let kind = object_name(read_u64(field + 0x10));
            let mut raw = String::new();
            let from = if kind == "Function" { 0x88 } else { 0x30 };
            let module = THE_MODULE.load(Ordering::Relaxed);
            for i in 0..11 {
                let v = read_u64(field + from + i * 8);
                if kind == "Function" && v > module && v < module + 0x6000_000 {
                    raw.push_str(&format!("rva:{:x} ", v - module));
                } else {
                    raw.push_str(&format!("{:x} ", v));
                }
            }
            log(&format!("  {kind} {} : {raw}", object_name(field)));
            // What an array holds (its Inner at +0x70), and a struct's struct, so a replicated array's element layout can be read.
            if kind == "ArrayProperty" {
                let inner = read_u64(field + 0x70);
                let inner_kind = object_name(read_u64(inner + 0x10));
                let of = if inner_kind == "StructProperty" { format!(" of struct {}", object_name(read_u64(inner + 0x70))) } else { String::new() };
                log(&format!("    holds {inner_kind}{of}"));
            } else if kind == "StructProperty" {
                log(&format!("    struct {}", object_name(read_u64(field + 0x70))));
            }
            // `RETRORA_DUMP_FUNCS=A,B`: a function's parameters (its children: ArrayDim/ElementSize +0x30, PropertyFlags +0x38,
            // Offset_Internal +0x44, a struct property's struct +0x70), for RPC parameter layouts.
            if kind == "Function" {
                let fname = object_name(field);
                let wanted = std::env::var("RETRORA_DUMP_FUNCS").unwrap_or_default();
                if wanted.split(',').any(|w| w.trim() == fname) {
                    let mut param = read_u64(field + 0x38);
                    let mut n = 0;
                    while param != 0 && n < 40 {
                        n += 1;
                        let pkind = object_name(read_u64(param + 0x10));
                        let sizes = read_u64(param + 0x30);
                        let flags = read_u64(param + 0x38);
                        let offset = (read_u64(param + 0x40) >> 32) & 0xffff_ffff;
                        let inner = if pkind == "StructProperty" { format!(" struct {}", object_name(read_u64(param + 0x70))) } else { String::new() };
                        log(&format!(
                            "    param {pkind} {} : dim {} size {:#x} offset {offset:#x} flags {flags:#x}{inner}",
                            object_name(param),
                            sizes & 0xffff_ffff,
                            sizes >> 32
                        ));
                        param = read_u64(param + 0x28);
                    }
                }
            }
            field = read_u64(field + 0x28);
        }
    }
    log("class dump: done");
    // Instances: objects whose class is one of the interesting classes, with their name and owner. Repeated, so a match's pawn is caught once it spawns.
    let want: Vec<(usize, String)> = [("FortHealthSet", 0usize), ("FortRegenHealthSet", 0), ("FortAbilitySystemComponentAthena", 0), ("FortAbilitySystemComponent", 0), ("AbilitySystemComponent", 0), ("FortAttributeSet", 0)]
        .iter()
        .filter_map(|(n, _)| classes.iter().find(|c| c.1 == *n).map(|c| (c.0, c.1.clone())))
        .collect();
    let mut seen: Vec<usize> = Vec::new();
    for round in 0..8 {
        for (start, end, writable, image) in regions() {
            if !writable || image {
                continue;
            }
            scan_words(start, end, |address, word| {
                if address < 0x10 || !want.iter().any(|w| w.0 == word) {
                    return;
                }
                let object = address - 0x10;
                let (name_word, outer_ptr) = (read_u64(object + 0x18), read_u64(object + 0x20));
                if seen.contains(&object) || name_word == 0 || (name_word >> 32) > 0xffff || outer_ptr == 0 || object_name(outer_ptr).starts_with('#') || object_name(object).starts_with('#') {
                    return;
                }
                seen.push(object);
                let outer = read_u64(object + 0x20);
                let outer_class = read_u64(outer + 0x10);
                log(&format!("INSTANCE {} (class {}) at {object:#x}, outer {} ({}) at {outer:#x} round {round}", object_name(object), object_name(word), object_name(outer), object_name(outer_class)));
                if object_name(outer_class).starts_with("FortPlayerStateZone") && object_name(word).contains("AbilitySystemComponent") {
                    // ActivatableAbilities.Items (the spec container at +0x440, its TArray at +0xb0; 120-byte specs, Ability at +0x10)
                    let items = read_u64(object + 0x440 + 0xb0);
                    let num = read_u64(object + 0x440 + 0xb8) & 0xffff_ffff;
                    let mut names = String::new();
                    for i in 0..num.min(20) {
                        names.push_str(&format!(" {}", object_name(read_u64(items + i * 120 + 0x10))));
                    }
                    log(&format!("  PlayerState ASC: {num} abilities:{names}; owner {} avatar {}", object_name(read_u64(object + 0xb30)), object_name(read_u64(object + 0xb38))));
                }
            });
        }
        unsafe { Sleep(25_000) };
    }
    log("instance dump: done");
}


// ---- Jump trace (RETRORA_TRACE_JUMP=1): ACharacter::CanJump (0x25844d0, which asks the CanJumpInternal event) with the pawn state it looked at.
static REAL_CANJUMP: AtomicUsize = AtomicUsize::new(0);
static JUMP_LOGS: AtomicUsize = AtomicUsize::new(0);
extern "system" fn can_jump_wrapper(pawn: usize) -> u8 {
    let real: extern "system" fn(usize) -> u8 = unsafe { std::mem::transmute(REAL_CANJUMP.load(Ordering::Relaxed)) };
    let result = real(pawn);
    if JUMP_LOGS.fetch_add(1, Ordering::Relaxed) < 60 {
        let cmc = read_u64(pawn + 0x3f0);
        let crouched = read_bytes(pawn + 0x48c, 1).first().copied().unwrap_or(0);
        let module = THE_MODULE.load(Ordering::Relaxed);
        log(&format!(
            "CanJump({}) = {result}: crouched {crouched}, cmc {} flags138 {:#x} b160 {:#x} f3d4 {:#x} jump count {} / max {} pawn vtable rva {:#x}",
            object_name(pawn),
            object_name(cmc),
            read_u64(cmc + 0x138) & 0xffff_ffff,
            read_bytes(cmc + 0x160, 1).first().copied().unwrap_or(0),
            read_u64(cmc + 0x3d4) & 0xffff_ffff,
            read_u64(pawn + 0x49c) & 0xffff_ffff,
            read_u64(pawn + 0x498) & 0xffff_ffff,
            read_u64(pawn).wrapping_sub(module)
        ));
    }
    result
}


// execCanJumpInternal (0x2658580): the UFunction thunk ProcessEvent runs for CanJumpInternal; the result byte is the third argument.
static REAL_CJI: AtomicUsize = AtomicUsize::new(0);
extern "system" fn can_jump_internal_thunk(object: usize, stack: usize, result: *mut u8) {
    let real: extern "system" fn(usize, usize, *mut u8) = unsafe { std::mem::transmute(REAL_CJI.load(Ordering::Relaxed)) };
    real(object, stack, result);
    if JUMP_LOGS.fetch_add(1, Ordering::Relaxed) < 60 {
        let value = if result.is_null() { 255 } else { unsafe { *result } };
        let cmc = read_u64(object + 0x3f0);
        log(&format!(
            "CanJumpInternal({}) = {value}: crouched {} cmc {} flags138 {:#x} b160 {:#x} f3d4 {:#x} jumps {} / {} vtable rva {:#x}",
            object_name(object),
            read_bytes(object + 0x48c, 1).first().copied().unwrap_or(0),
            object_name(cmc),
            read_u64(cmc + 0x138) & 0xffff_ffff,
            read_bytes(cmc + 0x160, 1).first().copied().unwrap_or(0),
            read_u64(cmc + 0x3d4) & 0xffff_ffff,
            read_u64(object + 0x49c) & 0xffff_ffff,
            read_u64(object + 0x498) & 0xffff_ffff,
            read_u64(object).wrapping_sub(THE_MODULE.load(Ordering::Relaxed))
        ));
    }
}

fn fname_string(index: u32) -> String {
    let table = GNAMES.load(Ordering::Relaxed);
    if table == 0 {
        return format!("#{index}");
    }
    let chunk = read_u64(table + (index as usize >> 14) * 8);
    let entry = read_u64(chunk + (index as usize & 16383) * 8);
    if entry == 0 {
        return format!("#{index}");
    }
    let bytes = read_bytes(entry + 0x10, 96);
    let end = bytes.iter().position(|b| *b == 0).unwrap_or(bytes.len());
    String::from_utf8_lossy(&bytes[..end]).to_string()
}

fn object_name(object: usize) -> String {
    if object == 0 {
        return "null".into();
    }
    let name = read_u64(object + 0x18);
    fname_string(name as u32)
}

extern "system" fn class_net_cache_wrapper(this: usize, class: usize) -> usize {
    unsafe {
        let real: extern "system" fn(usize, usize) -> usize = std::mem::transmute(REAL_CNC.load(Ordering::Relaxed));
        let cache = real(this, class);
        if cache == 0 || DUMPED.lock().unwrap().contains(&cache) {
            return cache;
        }
        DUMPED.lock().unwrap().push(cache);
        if GNAMES.load(Ordering::Relaxed) == 0 && !NAMES_TRIED.swap(true, Ordering::Relaxed) {
            let g = find_gnames(THE_MODULE.load(Ordering::Relaxed));
            GNAMES.store(g, Ordering::Relaxed);
            log(&format!("name table at {g:#x}"));
        }
        let name = object_name(class);
        let wanted = ["PlayerController", "GameState", "PlayerState", "Pawn", "Character", "WorldSettings", "GameMode", "Controller", "Actor", "Inventory", "QuickBars", "Aircraft", "Weapon", "Pickaxe", "Building", "Team", "AbilitySystem", "HealthSet"];
        if !wanted.iter().any(|w| name.contains(w)) {
            return cache;
        }
        let mut raw = String::new();
        for i in 0..14 {
            raw.push_str(&format!("{:x} ", read_u64(cache + i * 8)));
        }
        log(&format!("class net cache for {name} at {cache:#x}: {raw}"));
        // Any TArray-looking triple in the first 0x80 bytes: dump its entries as (name, index).
        for off in (0..0x80usize).step_by(8) {
            let ptr = read_u64(cache + off);
            let counts = read_u64(cache + off + 8);
            let (num, max) = ((counts & 0xffff_ffff) as usize, (counts >> 32) as usize);
            if ptr == 0 || num == 0 || num > 4000 || max < num || max > 100000 {
                continue;
            }
            let first = read_u64(ptr);
            if first == 0 || read_bytes(first, 1).is_empty() {
                continue;
            }
            let mut line = format!("  array at +{off:#x} num {num}:");
            for i in 0..num.min(400) {
                let entry = ptr + i * 24;
                let field = read_u64(entry);
                let meta = read_u64(entry + 8);
                line.push_str(&format!(" [{} #{}]", object_name(field), meta as u32));
            }
            log(&line);
        }
        cache
    }
}

// `FRepLayout::ReceiveProperties(this, UClass*, FRepState*, void* data, FNetBitReader&, ...)` (RVA 0x23e8400): its `this`
// is the class's replication layout, whose command list gives the property handles a property update must use.
static REAL_RP: AtomicUsize = AtomicUsize::new(0);
static RP_SEEN: Mutex<Vec<usize>> = Mutex::new(Vec::new());

extern "system" fn receive_properties_wrapper(this: usize, class: usize, state: usize, data: usize, bunch: usize, a6: usize, a7: usize, a8: usize, a9: usize, a10: usize) -> u8 {
    unsafe {
        let fresh = {
            let mut seen = RP_SEEN.lock().unwrap();
            if seen.contains(&this) {
                false
            } else {
                seen.push(this);
                true
            }
        };
        if fresh {
            log(&format!("RepLayout {this:#x} for {}", object_name(class)));
            {
                // The second argument is the actor channel; its actor is at +0x68.
                let actor = read_u64(class + 0x68);
                let vt = read_u64(actor);
                let module = THE_MODULE.load(Ordering::Relaxed);
                let f = read_u64(vt + 0x12a0);
                log(&format!("  actor {} vtable rva {:#x} slot 0x12a0 -> rva {:#x}", object_name(actor), vt.wrapping_sub(module), f.wrapping_sub(module)));
                if object_name(actor) == "Athena_PlayerController_C" && std::env::var("RETRORA_FORCE_READY").as_deref() != Ok("0") {
                    // The loading screen waits for the PlayerController's bReadyToStartMatch (bit 0x40 of the byte at
                    // +0x6dc), which the client sets itself once it considers the match ready. Set it from here after a
                    // short delay, to see what the client does when it is.
                    let addr = actor + 0x6dc;
                    std::thread::spawn(move || {
                        for _ in 0..40 {
                            unsafe { Sleep(500) };
                            let cur = read_bytes(addr, 1);
                            if let Some(b) = cur.first() {
                                let want = *b | 0x40;
                                if want != *b {
                                    unsafe { *(addr as *mut u8) = want };
                                }
                            }
                        }
                        log("forced bReadyToStartMatch for 20 s");
                    });
                }
            }
            let mut raw = String::new();
            for i in 0..12 {
                raw.push_str(&format!("{:x} ", read_u64(this + i * 8)));
            }
            log(&format!("  layout words: {raw}"));
            // Parents (properties) at +0x0 and commands at +0x10, 32 bytes each.
            let parents = read_u64(this);
            let n_parents = (read_u64(this + 8) & 0xffff_ffff) as usize;
            let mut line = String::from("  parents:");
            for i in 0..n_parents.min(400) {
                line.push_str(&format!(" {i}={}", object_name(read_u64(parents + i * 32))));
            }
            log(&line);
            for i in 0..n_parents.min(400) {
                let prop = read_u64(parents + i * 32);
                let name = object_name(prop);
                if matches!(name.as_str(), "bFailedToRespawn" | "bHasInitiallySpawned" | "bHasServerFinishedLoading" | "bHasFinishedLoading" | "bHasStartedPlaying") {
                    log(&format!("  prop {name}: {}", read_bytes(prop + 0x30, 0x60).iter().map(|b| format!("{b:02x}")).collect::<Vec<_>>().join(" ")));
                }
            }
            let cmds = read_u64(this + 0x10);
            let n_cmds = (read_u64(this + 0x18) & 0xffff_ffff) as usize;
            for i in 0..n_cmds.min(600) {
                let e = cmds + i * 32;
                log(&format!("  cmd {i}: {} {:x} {:x} {:x}", object_name(read_u64(e)), read_u64(e + 8), read_u64(e + 16), read_u64(e + 24)));
            }
        }
        let real: extern "system" fn(usize, usize, usize, usize, usize, usize, usize, usize, usize, usize) -> u8 = std::mem::transmute(REAL_RP.load(Ordering::Relaxed));
        real(this, class, state, data, bunch, a6, a7, a8, a9, a10)
    }
}

// `AFortPlayerControllerZone::ShouldHideLoadingScreen(FString* reason)` (RVA 0x89d770): why the loading screen stays up.
static REAL_HIDE: AtomicUsize = AtomicUsize::new(0);
static LAST_HIDE: Mutex<String> = Mutex::new(String::new());

extern "system" fn hide_loading_screen_wrapper(this: usize, reason: usize) -> u8 {
    unsafe {
        let real: extern "system" fn(usize, usize) -> u8 = std::mem::transmute(REAL_HIDE.load(Ordering::Relaxed));
        let r = real(this, reason);
        let mut text = String::new();
        if reason != 0 {
            let data = read_u64(reason);
            let num = (read_u64(reason + 8) & 0xffff_ffff) as usize;
            if data != 0 && num > 0 && num < 400 {
                let bytes = read_bytes(data, num * 2);
                let units: Vec<u16> = bytes.chunks(2).filter(|c| c.len() == 2).map(|c| u16::from_le_bytes([c[0], c[1]])).take_while(|&u| u != 0).collect();
                text = String::from_utf16_lossy(&units);
            }
        }
        let line = format!("hide loading screen -> {r}: {text}");
        let mut last = LAST_HIDE.lock().unwrap();
        if *last != line {
            log(&line);
            *last = line;
        }
        r
    }
}

// The loading screen module's decision (RVA 0x609670, `this`, `FString* reason`) -> true = keep showing. The reason is the
// message it would log; logging it here each time it changes says which condition is holding the screen up.
static REAL_SHOW: AtomicUsize = AtomicUsize::new(0);

/// While set (milliseconds since the epoch), the client's "show the loading screen?" question is answered no. A profile refresh
/// (`force_profile_query`) puts up the full-screen "Loading profile content" screen for a couple of seconds, which looked like the
/// game was loading into a match every time something was bought.
static NO_LOADING_SCREEN_UNTIL: AtomicUsize = AtomicUsize::new(0);

/// When the start-up loading screen first went (ms since the epoch), and how long after it a reasonless "show" is the sign-in's
/// profile screen (`suppress_loading_wrapper`).
static FIRST_HIDE_AT: AtomicUsize = AtomicUsize::new(0);
const SIGN_IN_WINDOW_MS: usize = 60_000;

extern "system" fn suppress_loading_wrapper(this: usize, reason: usize) -> u8 {
    unsafe {
        let real: extern "system" fn(usize, usize) -> u8 = std::mem::transmute(REAL_SHOW.load(Ordering::Relaxed));
        let r = real(this, reason);
        if now_ms() < NO_LOADING_SCREEN_UNTIL.load(Ordering::Relaxed) {
            return 0;
        }
        // "Loading profile content" is answered no as well. At sign-in it came up 55 ms after the start-up screen went, for the
        // 2.5 s the profiles load, so the player saw the sign-in screen, a loading screen, then the sign-in screen again (the
        // owner, twice: "it shows two logging into retrora"). Without it the profiles load under the one "Signing in to Retrora"
        // screen. After a purchase it was already kept down (`NO_LOADING_SCREEN_UNTIL`).
        let why = if reason != 0 { fstring_at(reason) } else { String::new() };
        // The sign-in's "Loading profile content" screen asks with no reason (the start-up one names `/Game/Maps/Frontend`, a
        // match load names its server), half a second after the start-up screen first went. Answered no for SIGN_IN_WINDOW_MS
        // after that first hide.
        let first_hide = FIRST_HIDE_AT.load(Ordering::Relaxed);
        if r == 0 && first_hide == 0 {
            FIRST_HIDE_AT.store(now_ms(), Ordering::Relaxed);
        }
        let signing_in = first_hide != 0 && now_ms() < first_hide + SIGN_IN_WINDOW_MS;
        let answer = if r != 0 && why.is_empty() && signing_in { 0 } else { r };
        let line = format!("loading screen: {r} -> {answer} ({why})");
        let mut last = LAST_SHOW.lock().unwrap_or_else(|p| p.into_inner());
        if *last != line {
            log(&line);
            *last = line;
        }
        answer
    }
}

unsafe fn install_loading_suppress(module: usize) -> Result<(), String> {
    unsafe {
        // Only on the exact 1.8.1 code: in other builds this address is the middle of some other function, and hooking it there
        // crashed 1.7.2 in the lobby (an access violation at RVA 0x609672).
        const PROLOGUE: [u8; 16] = [0x48, 0x89, 0x4c, 0x24, 0x08, 0x55, 0x53, 0x56, 0x57, 0x41, 0x54, 0x41, 0x55, 0x48, 0x8b, 0xec];
        let target = module + 0x609670;
        if std::slice::from_raw_parts(target as *const u8, PROLOGUE.len()) != PROLOGUE {
            return Err("not the 1.8.1 client".into());
        }
        let tramp = with_other_threads_suspended(|| detour(target, 16, suppress_loading_wrapper as usize))?;
        REAL_SHOW.store(tramp, Ordering::Relaxed);
        Ok(())
    }
}
static LAST_SHOW: Mutex<String> = Mutex::new(String::new());

extern "system" fn should_show_loading_wrapper(this: usize, reason: usize) -> u8 {
    unsafe {
        let real: extern "system" fn(usize, usize) -> u8 = std::mem::transmute(REAL_SHOW.load(Ordering::Relaxed));
        let r = real(this, reason);
        let mut text = String::new();
        if reason != 0 {
            let data = read_u64(reason);
            let num = (read_u64(reason + 8) & 0xffff_ffff) as usize;
            if data != 0 && num > 0 && num < 400 {
                let bytes = read_bytes(data, num * 2);
                let units: Vec<u16> = bytes.chunks(2).filter(|c| c.len() == 2).map(|c| u16::from_le_bytes([c[0], c[1]])).take_while(|&u| u != 0).collect();
                text = String::from_utf16_lossy(&units);
            }
        }
        let r = if now_ms() < NO_LOADING_SCREEN_UNTIL.load(Ordering::Relaxed) { 0 } else { r };
        let line = format!("show loading screen -> {r}: {text}");
        let mut last = LAST_SHOW.lock().unwrap();
        if *last != line {
            log(&line);
            *last = line;
        }
        r
    }
}

// ---- Match support (1.8.1): the one thing the client needs from the helper to start a match ------------------------
// The Battle Royale loading screen stays up until the PlayerController's `bReadyToStartMatch` (bit 0x40 of the byte at
// +0x6dc) is set. The client sets it itself: each tick (0x856f90), while it is clear, the controller checks whether it has
// finished loading (0x8705d0), sets bHasClientFinishedLoading (+0x778, sending ServerSetClientHasFinishedLoading), and then
// becomes ready. It does that once the server sends the controller as the AutonomousProxy (`RETRORA_GS_PC_ROLES`); an
// older match server did not, so the helper sets the bit itself if the client has not within READY_GRACE_MS. Setting it
// first stops that tick for good, so +0x778 is set with it: the in-match Esc menu (0x83ea20) opens only when +0x778 and
// bHasServerFinishedLoading (+0x779) are both set (it did nothing at all while the helper set the bit straight away).
// Only the 1.8.1 client is known, and nothing is touched unless its code at the hooked address is exactly what was
// inspected. `RETRORA_NO_MATCH_SUPPORT=1` turns it off; `RETRORA_NO_READY_FORCE=1` leaves the bit to the client.
const READY_GRACE_MS: u32 = 15_000;
static REAL_MATCH_RP: AtomicUsize = AtomicUsize::new(0);
static MATCH_PC_SEEN: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
static MATCH_PC_CHANNEL: AtomicUsize = AtomicUsize::new(0);

extern "system" fn match_rp_wrapper(this: usize, channel: usize, state: usize, data: usize, bunch: usize, a6: usize, a7: usize, a8: usize, a9: usize, a10: usize) -> u8 {
    unsafe {
        let actor = read_u64(channel + 0x68);
        if actor != 0 && (actor != MATCH_PC.load(Ordering::Relaxed) || channel != MATCH_PC_CHANNEL.load(Ordering::Relaxed)) {
            if GNAMES.load(Ordering::Relaxed) == 0 && !NAMES_TRIED.swap(true, Ordering::Relaxed) {
                let g = find_gnames(THE_MODULE.load(Ordering::Relaxed));
                GNAMES.store(g, Ordering::Relaxed);
            }
            if object_name(actor) == "Athena_PlayerController_C" {
                MATCH_PC_SEEN.store(true, Ordering::Relaxed);
                MATCH_PC.store(actor, Ordering::Relaxed);
                MATCH_PC_CHANNEL.store(channel, Ordering::Relaxed);
                MATCH_GS.store(0, Ordering::Relaxed);
                INDICATORS_DONE.store(false, Ordering::Relaxed);
                hook_controller_events(actor);
                if std::env::var("RETRORA_TRACE_WEAKSPOT").as_deref() == Ok("1") {
                    let _ = std::thread::Builder::new().name("retrora-weakspot-trace".into()).spawn(trace_building_vtable);
                }
                let generation = now_ms();
                MATCH_PC_AT.store(generation, Ordering::Relaxed);
                let force = std::env::var("RETRORA_NO_READY_FORCE").as_deref() != Ok("1");
                let _ = std::thread::Builder::new().name("retrora-match-ready".into()).spawn(move || {
                    let current = || MATCH_PC.load(Ordering::Relaxed) == actor && MATCH_PC_AT.load(Ordering::Relaxed) == generation;
                    let ready = || read_bytes(actor + 0x6dc, 1).first().is_some_and(|b| b & 0x40 != 0);
                    let mut waited = 0;
                    while waited < READY_GRACE_MS && current() && !ready() {
                        unsafe { Sleep(250) };
                        waited += 250;
                    }
                    if !current() {
                        return;
                    }
                    if ready() {
                        log(&format!("match support: the client is ready to start the match by itself ({:.1} s)", waited as f32 / 1000.0));
                        return;
                    }
                    if !force {
                        log("match support: the client is not ready yet; left to it (RETRORA_NO_READY_FORCE)");
                        return;
                    }
                    log("match support: the client is not ready to start the match after 15 s; marking it ready (and loaded)");
                    for _ in 0..60 {
                        if !current() {
                            return;
                        }
                        if let Some(b) = read_bytes(actor + 0x6dc, 1).first().copied() {
                            if b & 0x40 == 0 {
                                unsafe { *((actor + 0x6dc) as *mut u8) = b | 0x40 };
                            }
                        }
                        if read_bytes(actor + 0x778, 1).first() == Some(&0) {
                            unsafe { *((actor + 0x778) as *mut u8) = 1 };
                        }
                        unsafe { Sleep(500) };
                    }
                });
                log("match support: the PlayerController arrived; waiting for it to be ready to start the match");
            }
        }
        // The match GameState (for the minimap log), looked for until it is found; it opens after the controller.
        if MATCH_PC_SEEN.load(Ordering::Relaxed) && MATCH_GS.load(Ordering::Relaxed) == 0 {
            let actor = read_u64(channel + 0x68);
            if actor != 0 && object_name(actor) == "Athena_GameState_C" {
                MATCH_GS.store(actor, Ordering::Relaxed);
            }
        }
        let real: extern "system" fn(usize, usize, usize, usize, usize, usize, usize, usize, usize, usize) -> u8 = std::mem::transmute(REAL_MATCH_RP.load(Ordering::Relaxed));
        let r = real(this, channel, state, data, bunch, a6, a7, a8, a9, a10);
        set_up_indicators();
        r
    }
}

// The minimap, the map and the on-screen markers all go through the controller's indicator manager (PC+0xfe0). The game's own
// server makes it in its GameMode's PostLogin (RVA 0x5700e0 calls the controller's vtable slot 0x12e0 = RVA 0x88d6a0, which ends
// in the creator at 0x841910: NewObject -> PC+0xfe0 when IsLocalController). Against the from-scratch match server nothing calls
// it, so the minimap stayed an empty circle. Called here, on the game thread (properties are received there), a few seconds after
// the controller arrived, once, and only for the exact 1.8.1 code. `RETRORA_NO_INDICATORS=1` turns it off.
static MATCH_PC: AtomicUsize = AtomicUsize::new(0);
static MATCH_PC_AT: AtomicUsize = AtomicUsize::new(0);
static INDICATORS_DONE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

fn set_up_indicators() {
    let pc = MATCH_PC.load(Ordering::Relaxed);
    if pc == 0 || INDICATORS_DONE.load(Ordering::Relaxed) {
        return;
    }
    let waited = now_ms().saturating_sub(MATCH_PC_AT.load(Ordering::Relaxed));
    // `RETRORA_INDICATORS_DELAY_MS`: how long after the controller arrives (the real server makes it in PostLogin, before anything else).
    let delay = std::env::var("RETRORA_INDICATORS_DELAY_MS").ok().and_then(|v| v.parse::<usize>().ok()).unwrap_or(6_000);
    if waited < delay {
        return;
    }
    INDICATORS_DONE.store(true, Ordering::Relaxed);
    if std::env::var("RETRORA_NO_INDICATORS").as_deref() == Ok("1") || waited > 120_000 {
        return;
    }
    unsafe {
        let module = THE_MODULE.load(Ordering::Relaxed);
        if object_name(pc) != "Athena_PlayerController_C" {
            log("indicators: the match controller is gone; not set up");
            return;
        }
        let vt = read_u64(pc);
        let setup = read_u64(vt + 0x12e0);
        if setup.wrapping_sub(module) != 0x88d6a0 || read_u64(vt + 0x660).wrapping_sub(module) != 0x23ac8c0 {
            log(&format!("indicators: unexpected controller code (slot 0x12e0 -> {:#x}); not set up", setup.wrapping_sub(module)));
            return;
        }
        if read_u64(pc + 0xfe0) != 0 {
            log("indicators: the controller already has its indicator manager");
            return;
        }
        let f: extern "system" fn(usize) = std::mem::transmute(setup);
        f(pc);
        log(&format!("indicators: set up for the match controller (indicator manager {:#x})", read_u64(pc + 0xfe0)));
        log_minimap_state();
    }
}

static MATCH_GS: AtomicUsize = AtomicUsize::new(0);

/// What the minimap image is made of, from the match GameState (AFortGameStateAthena, 1.8.1 offsets): its Role (+0x118), the
/// background brush's resource (+0x1428 brush, resource at +0x1490), the texture (+0x14b8), the material instance made from it
/// (+0x14c0) and the material it is drawn with (+0x14c8). Its BeginPlay (RVA 0x413ed0) fills these on a client.
fn log_minimap_state() {
    let pc = MATCH_PC.load(Ordering::Relaxed);
    if pc != 0 {
        // APlayerController::MyHUD (+0x418): the Fortnite UI needs an AFortUIPvP here.
        let hud = read_u64(pc + 0x418);
        let class = if hud == 0 { "null".to_string() } else { object_name(read_u64(hud + 0x10)) };
        log(&format!("minimap: controller HUD {} (class {class})", if hud == 0 { "null".to_string() } else { object_name(hud) }));
    }
    let gs = MATCH_GS.load(Ordering::Relaxed);
    if gs == 0 || object_name(gs) != "Athena_GameState_C" {
        log("minimap: no match GameState seen");
        return;
    }
    let name = |p: usize| if p == 0 { "null".to_string() } else { object_name(p) };
    let role = read_bytes(gs + 0x118, 2);
    log(&format!(
        "minimap: GameState role {:?}, brush resource {}, image {}, material instance {}, drawing material {}",
        role,
        name(read_u64(gs + 0x1490)),
        name(read_u64(gs + 0x14b8)),
        name(read_u64(gs + 0x14c0)),
        name(read_u64(gs + 0x14c8))
    ));
}

unsafe fn install_match_support(module: usize) -> Result<(), String> {
    unsafe {
        const PROLOGUE: [u8; 18] = [0x48, 0x89, 0x5c, 0x24, 0x08, 0x48, 0x89, 0x74, 0x24, 0x18, 0x48, 0x89, 0x7c, 0x24, 0x20, 0x55, 0x41, 0x54];
        let target = module + 0x23e8400;
        if std::slice::from_raw_parts(target as *const u8, PROLOGUE.len()) != PROLOGUE {
            return Err("not the 1.8.1 client".into());
        }
        THE_MODULE.store(module, Ordering::Relaxed);
        REAL_MATCH_RP.store(detour(target, 15, match_rp_wrapper as usize)?, Ordering::Relaxed);
        Ok(())
    }
}



/// The V-Bucks pack whose title the UI drew last (1000, 2800, ...). The price text that follows belongs to it.
static LAST_PACK: AtomicUsize = AtomicUsize::new(0);

/// The 2017-18 price of a V-Bucks pack, as the store showed it.
fn pack_price(amount: usize) -> &'static str {
    match amount {
        1000 => "$9.99",
        2800 => "$24.99",
        4200 => "$34.99",
        5000 => "$39.99",
        7500 => "$59.99",
        13500 => "$99.99",
        _ => "$9.99",
    }
}

/// What a display string should be replaced with, if anything. Also remembers which pack title was just drawn.
/// Longer 1.8.1 text that names Epic where Retrora is meant (from `Localization/Game/en/Game.locres`), and what it says instead.
/// A replacement is written in place, so it is never longer than the original.
const RETRORA_TEXT: [(&str, &str); 6] = [
    // The front end while it signs in (the owner: "it shows logging into epic", 2026-10-30). The game draws these from its text
    // file (Game.locres), which the server's rewrite of the executable (`server/src/branding.rs`) does not reach.
    ("Signing in to Epic services...", "Signing in to Retrora..."),
    ("Checking Epic services queue...", "Checking the queue..."),
    ("Associating Epic account...", "Associating account..."),
    // The region ping, the slowest step. The launcher rewrites "datacenters" to "retrora" in the executable (`host_patch.rs`), which
    // made it read as a second sign-in line (the owner: "it shows two logging into retrora things"); either form becomes this.
    ("Checking connection to datacenters...", "Finding the nearest server..."),
    ("Checking connection to retrora    ...", "Finding the nearest server..."),
    // The Add Friend box's hint: friends are found by Retrora name, or by the Retrora email (`name@retrora.local`).
    ("Lookup by Epic Display Name or Email Address", "Look up a Retrora name or email"),
];

/// Whether a drawn string of `num` UTF-16 units (with its terminator) can be one `replacement_for` changes: a cheap test, as it
/// runs for every piece of text the UI draws.
fn may_replace(num: i32) -> bool {
    (7..=14).contains(&num) || RETRORA_TEXT.iter().any(|(from, _)| from.len() as i32 + 1 == num)
}

fn replacement_for(s: &str) -> Option<&'static str> {
    if let Some((_, to)) = RETRORA_TEXT.iter().find(|(from, _)| *from == s) {
        return Some(to);
    }
    if s == "-$0.01" {
        // The store draws its five price slots in the order of the packs (1000, 2800, 4200, 7500, 13500), before it draws
        // their titles. A new burst starts when no slot has been drawn for a while. The detail screen shares these texts.
        const PACKS: [usize; 5] = [1000, 2800, 4200, 7500, 13500];
        static LAST_SLOT_MS: AtomicUsize = AtomicUsize::new(0);
        static SLOT: AtomicUsize = AtomicUsize::new(0);
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as usize).unwrap_or(0);
        if now.saturating_sub(LAST_SLOT_MS.swap(now, Ordering::Relaxed)) > 1500 {
            SLOT.store(0, Ordering::Relaxed);
        }
        let slot = SLOT.fetch_add(1, Ordering::Relaxed);
        return Some(pack_price(PACKS[slot % PACKS.len()]));
    }
    if s == "999,999,999" || s == "999999999" || s == "1,000,000,000" || s == "1000000000" {
        return Some("\u{221e}");
    }
    if let Some(digits) = s.strip_suffix(" V-Bucks") {
        if let Ok(n) = digits.trim().replace(',', "").parse::<usize>() {
            LAST_PACK.store(n, Ordering::Relaxed);
        }
    }
    None
}

static REAL_TEXT_TO_STRING: AtomicUsize = AtomicUsize::new(0);

/// Replaces the text in an `FString` (UTF-16, `Num` counts the terminator) with a shorter one, in place.
unsafe fn overwrite_fstring(out: usize, text: &str) {
    unsafe {
        let units: Vec<u16> = text.encode_utf16().collect();
        let data = read_u64(out) as *mut u16;
        let num = *((out + 8) as *const i32);
        if data.is_null() || num < units.len() as i32 + 1 {
            return;
        }
        for (i, u) in units.iter().enumerate() {
            *data.add(i) = *u;
        }
        *data.add(units.len()) = 0;
        *((out + 8) as *mut i32) = units.len() as i32 + 1;
    }
}

/// `FText::ToString` (returns the display string by value: `rcx` is the result, `rdx` the text). The client builds two strings
/// the server cannot control: the V-Bucks pack price (it reads `-$0.01`, from the Epic launcher's purchasing display, which
/// does not exist here) and the balance. Free packs say "Free"; the balance of the infinite-V-Bucks mode (999,999,999) shows the
/// infinity sign. Everything else passes through untouched.
extern "system" fn text_to_string_wrapper(out: usize, text: usize) -> usize {
    unsafe {
        let real: extern "system" fn(usize, usize) -> usize = std::mem::transmute(REAL_TEXT_TO_STRING.load(Ordering::Relaxed));
        let result = real(out, text);
        let data = read_u64(out) as *const u16;
        let num = *((out + 8) as *const i32);
        // Cheap rejects first: this runs for every piece of text the UI draws.
        if !data.is_null() && may_replace(num) {
            let units = std::slice::from_raw_parts(data, (num - 1) as usize);
            let s = String::from_utf16_lossy(units);
            if let Some(with) = replacement_for(&s) {
                overwrite_fstring(out, with);
            }
        }
        result
    }
}

unsafe fn install_text_fix(module: usize) -> Result<(), String> {
    unsafe {
        // FText::ToString (RVA 0x221ff80) in the 1.8.1 client; the signature is its first fifteen bytes.
        const PROLOGUE: [u8; 15] = [0x48, 0x89, 0x5c, 0x24, 0x08, 0x48, 0x89, 0x74, 0x24, 0x10, 0x57, 0x48, 0x83, 0xec, 0x20];
        let target = module + 0x221ff80;
        if std::slice::from_raw_parts(target as *const u8, PROLOGUE.len()) != PROLOGUE {
            return Err("not the 1.8.1 client".into());
        }
        REAL_TEXT_TO_STRING.store(detour(target, 15, text_to_string_wrapper as usize)?, Ordering::Relaxed);
        Ok(())
    }
}


static REAL_TEXT_REF: AtomicUsize = AtomicUsize::new(0);

/// `const FString& FText::ToString() const` (`rcx` is the text, the result the display string it holds). This is the one the
/// UI's text blocks use; the string is shared with the text's data, so patching it here changes what is drawn.
extern "system" fn text_ref_wrapper(text: usize) -> usize {
    unsafe {
        let real: extern "system" fn(usize) -> usize = std::mem::transmute(REAL_TEXT_REF.load(Ordering::Relaxed));
        let out = real(text);
        if out != 0 {
            let data = read_u64(out) as *const u16;
            let num = *((out + 8) as *const i32);
            if !data.is_null() && may_replace(num) {
                let units = std::slice::from_raw_parts(data, (num - 1) as usize);
                let s = String::from_utf16_lossy(units);
                if let Some(with) = replacement_for(&s) {
                    overwrite_fstring(out, with);
                }
            }
        }
        out
    }
}

/// Hooks `FText::ToString() const` (RVA 0x12db590). Its first fourteen bytes end in a relative `call`, which cannot be copied
/// as is, so the trampoline re-issues that call with an absolute address.
unsafe fn install_text_ref_fix(module: usize) -> Result<(), String> {
    unsafe {
        // push rbx; sub rsp,0x20; mov rbx,rcx; call rel32
        const HEAD: [u8; 9] = [0x40, 0x53, 0x48, 0x83, 0xec, 0x20, 0x48, 0x8b, 0xd9];
        let target = module + 0x12db590;
        let bytes = std::slice::from_raw_parts(target as *const u8, 14);
        if bytes[..9] != HEAD || bytes[9] != 0xe8 {
            return Err("not the 1.8.1 client".into());
        }
        let rel = i32::from_le_bytes([bytes[10], bytes[11], bytes[12], bytes[13]]);
        let callee = (target as i64 + 14 + rel as i64) as usize;
        let tramp = VirtualAlloc(std::ptr::null_mut(), 64, 0x3000, 0x40) as *mut u8;
        if tramp.is_null() {
            return Err("no memory for a trampoline".into());
        }
        let mut at = 0usize;
        let mut put = |b: &[u8]| {
            std::ptr::copy_nonoverlapping(b.as_ptr(), tramp.add(at), b.len());
            at += b.len();
        };
        put(&HEAD);
        put(&[0x48, 0xb8]); // mov rax, callee
        put(&callee.to_le_bytes());
        put(&[0xff, 0xd0]); // call rax
        put(&[0xff, 0x25, 0, 0, 0, 0]); // jmp [rip+0]
        put(&(target + 14).to_le_bytes());
        REAL_TEXT_REF.store(tramp as usize, Ordering::Relaxed);
        let mut patch = [0x90u8; 14];
        patch[0] = 0xff;
        patch[1] = 0x25;
        patch[2..6].copy_from_slice(&[0, 0, 0, 0]);
        patch[6..14].copy_from_slice(&(text_ref_wrapper as usize).to_le_bytes());
        with_other_threads_suspended(|| {
            let mut old = 0u32;
            if VirtualProtect(target as *mut c_void, 14, 0x40, &mut old) == 0 {
                return Err("could not make the code writable".to_string());
            }
            std::ptr::copy_nonoverlapping(patch.as_ptr(), target as *mut u8, 14);
            VirtualProtect(target as *mut c_void, 14, old, &mut old);
            Ok(())
        })
    }
}


/// Where the launcher and the servers keep their data (`RETRORA_DATA`, else `%APPDATA%\Retrora`).
fn data_folder() -> std::path::PathBuf {
    if let Ok(d) = std::env::var("RETRORA_DATA") {
        return d.into();
    }
    std::path::PathBuf::from(std::env::var("APPDATA").unwrap_or_default()).join("Retrora")
}

/// Adds V-Bucks to the running total the services credit to the account (`vbucks-bought.json`, `{"total":N}`).
fn add_bought_vbucks(amount: i64) {
    let file = data_folder().join("vbucks-bought.json");
    let current = std::fs::read_to_string(&file)
        .ok()
        .and_then(|t| t.split("\"total\":").nth(1).map(|r| r.trim_start().chars().take_while(|c| c.is_ascii_digit()).collect::<String>()))
        .and_then(|d| d.parse::<i64>().ok())
        .unwrap_or(0);
    let _ = std::fs::create_dir_all(data_folder());
    let _ = std::fs::write(&file, format!("{{\"total\":{}}}", (current + amount).min(999_999_999)));
}

/// The client's "Initiating purchase" function (RVA 0x3c6c7c0). It hands the sale to the Epic launcher's web panel, which does not
/// exist here: a white page, then "cancelled". It is skipped; the pack the store last showed is credited instead, and the
/// next profile refresh shows the balance. Returns 0, as a flow that started nothing.
extern "system" fn initiate_purchase_wrapper(a: usize, b: usize, c: usize, d: usize, e: usize, f: usize, g: usize, h: usize) -> usize {
    if std::env::var("RETRORA_TRACE_PURCHASE").as_deref() == Ok("1") {
        trace_purchase_args(a, b, c, d);
    }
    let offer = offer_id_of(c);
    log(&format!("purchase: offer {}", offer.as_deref().unwrap_or("(unreadable)")));
    let pack_offer = offer.as_deref().and_then(|id| id.split("vbucks-").nth(1)).and_then(|digits| digits.trim_end_matches(|ch: char| !ch.is_ascii_digit()).parse::<i64>().ok());
    let real: extern "system" fn(usize, usize, usize, usize, usize, usize, usize, usize) -> usize = unsafe { std::mem::transmute(REAL_INITIATE.load(Ordering::Relaxed)) };
    let Some(pack) = pack_offer.filter(|amount| [1000, 2800, 4200, 5000, 7500, 13500].contains(amount)) else {
        return real(a, b, c, d, e, f, g, h);
    };
    let purchase_id = format!("{:x}-{:x}", std::process::id(), std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|duration| duration.as_nanos()).unwrap_or(0));
    if std::env::var("RETRORA_PURCHASE_WEB").as_deref() != Ok("0") {
        let reply = http_get_local(&format!("/checkout/begin?pack={pack}&id={purchase_id}"));
        let prepared = reply.as_deref().is_some_and(|response| response.starts_with("HTTP/1.1 200 "));
        NATIVE_CHECKOUT_PREPARED.store(prepared, Ordering::Release);
        log(if prepared { "purchase: checkout prepared; opening the original native payment screen" } else { "purchase: checkout preparation failed; the payment screen will show an error" });
        return real(a, b, c, d, e, f, g, h);
    }
    if !WEB_READY.load(Ordering::Relaxed) {
        log("purchase: confirmation unavailable; wallet unchanged");
        return 0;
    }
    let route = format!("/purchase?pack={pack}&id={purchase_id}");
    let reply = http_get_local(&route);
    let credited = reply.as_deref().is_some_and(|response| response.starts_with("HTTP/1.1 200 ") && response.contains("X-Retrora-Credited: true"));
    PURCHASE_REFRESH_ON_CLOSE.store(credited, Ordering::Release);
    let url = format!("http://127.0.0.1:8457/confirmation?pack={pack}&id={purchase_id}");
    let shown = if show_web_view(&url) { "web view" } else { "NOT shown (web view unavailable)" };
    if credited {
        log(&format!("purchase: {pack} V-Bucks confirmed by account API, wallet display refresh waits for confirmation to close, confirmation {shown}"));
    } else {
        log(&format!("purchase: {pack} V-Bucks was not credited by the account API, confirmation {}", shown));
    }
    0
}

fn http_get_local(path: &str) -> Option<String> {
    use std::io::{Read, Write};
    let addr = "127.0.0.1:8457".parse().ok()?;
    let mut stream = std::net::TcpStream::connect_timeout(&addr, std::time::Duration::from_secs(5)).ok()?;
    let _ = stream.set_read_timeout(Some(std::time::Duration::from_secs(35)));
    stream.write_all(format!("GET {path} HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n").as_bytes()).ok()?;
    let mut reply = String::new();
    let _ = stream.read_to_string(&mut reply);
    Some(reply)
}

/// The front-end player controller, remembered when the client sets up its profile (`0x84af60`, "Initialized MCP profile for ...").
static FRONTEND_CONTROLLER: AtomicUsize = AtomicUsize::new(0);
static REAL_CONTROLLER_INIT: AtomicUsize = AtomicUsize::new(0);

extern "system" fn controller_init_wrapper(controller: usize, b: usize, c: usize, d: usize) -> usize {
    FRONTEND_CONTROLLER.store(controller, Ordering::Relaxed);
    hook_controller_events(controller);
    let real: extern "system" fn(usize, usize, usize, usize) -> usize = unsafe { std::mem::transmute(REAL_CONTROLLER_INIT.load(Ordering::Relaxed)) };
    real(controller, b, c, d)
}

unsafe fn install_controller_capture(module: usize) -> Result<(), String> {
    unsafe {
        // mov [rsp+10h],rbx; mov [rsp+18h],rsi; push rbp; push rdi; push r12; push r14; push r15 (18 bytes)
        const HEAD: [u8; 18] = [0x48, 0x89, 0x5c, 0x24, 0x10, 0x48, 0x89, 0x74, 0x24, 0x18, 0x55, 0x57, 0x41, 0x54, 0x41, 0x56, 0x41, 0x57];
        let target = module + 0x84af60;
        if std::slice::from_raw_parts(target as *const u8, HEAD.len()) != HEAD {
            return Err("not the 1.8.1 client".into());
        }
        let tramp = with_other_threads_suspended(|| detour(target, 18, controller_init_wrapper as usize))?;
        REAL_CONTROLLER_INIT.store(tramp, Ordering::Relaxed);
        Ok(())
    }
}

/// Runs `AFortPlayerController::ClientForceProfileQuery_Implementation` on the front-end controller (virtual slot 0xe38: the exec
/// thunk of that RPC at 0xaecb40 ends in `jmp [vtable+0xe38]`). The game then asks the server for its profiles again. Called on the
/// game thread (from the store's Purchase button). `false` when no controller was seen yet.
fn force_profile_query() -> bool {
    let controller = FRONTEND_CONTROLLER.load(Ordering::Relaxed);
    if controller == 0 {
        return false;
    }
    NO_LOADING_SCREEN_UNTIL.store(now_ms() + 6000, Ordering::Relaxed);
    unsafe {
        let vtable = read_u64(controller) as usize;
        if vtable == 0 {
            return false;
        }
        let function = read_u64(vtable + 0xe38) as usize;
        if function == 0 {
            return false;
        }
        let call: extern "system" fn(usize) = std::mem::transmute(function);
        call(controller);
    }
    true
}

// ---- Lobby emotes: `/Dance` and `/RideThePony` typed in the front end's chat ----------------------------------------------------
// 1.8.1's chat sends `ServerEmote(FName)` on the player controller. In a match the game server plays the montage (`gameserver.rs`
// `emote_for`). The front end has no server, and its party characters are `PlayerPawn_Athena_C` pawns that no controller
// possesses, so the client's own handler has no pawn to play it on. The helper sees the call in the controller's `ProcessEvent`
// (vtable +0x1f0: `AActor::ProcessEvent` at 0x1f541c0, which checks the world, the CDO flag and garbage collection and then calls
// `UObject::ProcessEvent` at 0x1437940) and plays the same montage on your own party pawn with the engine's own
// `ACharacter::PlayAnimMontage`. Everything is found by name at run time: the object table, the classes, the functions and their
// parameters.

const PROCESS_EVENT_SLOT: usize = 0x1f0;
const ACTOR_PROCESS_EVENT_RVA: usize = 0x1f541c0;
/// `StaticLoadObject(UClass*, UObject* outer, const TCHAR* name, const TCHAR* file, u32 flags, UPackageMap*, bool)`: the function
/// that holds both "Calling StaticLoadObject during PostLoad" and "Failed to find object '{ClassName} {OuterName}.{ObjectName}'".
const STATIC_LOAD_OBJECT_RVA: usize = 0x143e700;
const LOBBY_EMOTES: [(&str, &str); 3] = [
    ("dance", "/Game/Animation/Game/MainPlayer/Montages/Emotes/Emote_DanceMoves.Emote_DanceMoves"),
    ("ridethepony", "/Game/Animation/Game/MainPlayer/Montages/Emotes/Emote_RideThePony.Emote_RideThePony"),
    ("hoppindih", "/Game/Animation/Game/MainPlayer/Montages/Emotes/Emote_HoppinDih.Emote_HoppinDih"),
];
/// Dance Moves' music. The montage asks for it with a feedback line (`Dance_01` of `Soldier_Male_Feedback`), which a pawn nobody
/// controls does not play, so the lobby plays one of the original tracks itself, picked as the browser game picks them
/// (`webport/frontend.js` `danceAudioVariant`: soldier half the time, outlander or ninja a quarter each). Its claps are the
/// montage's own sound notifies and play with it.
const DANCE_MUSIC: [&str; 3] = [
    "/Game/Sounds/Fort_Music/Dance/dance_soldier_03.dance_soldier_03",
    "/Game/Sounds/Fort_Music/Dance/outlander_dance01.outlander_dance01",
    "/Game/Sounds/Fort_Music/Dance/ninja_dance_01.ninja_dance_01",
];

/// Where Player0 of `PartyCharacterPlacementHelper` stands in `/Game/Maps/Frontend` (`webport/src/lobby.rs` `PARTY`): your own spot.
const OWN_PARTY_SPOT: [f32; 2] = [-6.0, 125_413.0];

static REAL_CONTROLLER_PE: AtomicUsize = AtomicUsize::new(0);
static CONTROLLER_PE_SLOT: AtomicUsize = AtomicUsize::new(0);
/// The controller classes whose ProcessEvent is watched: the front end's (`FortPlayerControllerFrontEnd`) and the match's
/// (`Athena_PlayerController_C`). Both slots held `AActor::ProcessEvent`, so one original serves both.
static HOOKED_CONTROLLER_VTABLES: Mutex<Vec<usize>> = Mutex::new(Vec::new());
/// The emote playing on your own pawn in a match: (anim instance, montage, where the pawn stood, when it started, pawn).
static MATCH_EMOTE: Mutex<Option<(usize, usize, [f32; 3], usize, usize)>> = Mutex::new(None);
static PE_NAMES_SEEN: Mutex<Vec<usize>> = Mutex::new(Vec::new());
/// The emote asked for (1 + its index in `LOBBY_EMOTES`), 0 when none.
static LOBBY_EMOTE_WANTED: AtomicUsize = AtomicUsize::new(0);
static LOBBY_EMOTE_READY: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
static LOBBY_EMOTE_BUSY: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
static LOBBY_WORLD: Mutex<LobbyObjects> = Mutex::new(LobbyObjects { table: 0, items: 0, stride: 0, object_class: 0, pawn_class: 0, statics: 0, pawns: Vec::new(), montages: [0; LOBBY_EMOTES.len()], music: [0; 3] });

/// What the background search found.
struct LobbyObjects {
    /// Where the object table's pointer is; its element count is the second half of the next word.
    table: usize,
    items: usize,
    stride: usize,
    object_class: usize,
    /// `FortPlayerPawnAthena`.
    pawn_class: usize,
    /// `Default__GameplayStatics`, which `PlaySound2D` is called on.
    statics: usize,
    /// The party pawns standing in the lobby.
    pawns: Vec<usize>,
    montages: [usize; LOBBY_EMOTES.len()],
    music: [usize; 3],
}

fn game_module() -> usize {
    THE_MODULE.load(Ordering::Relaxed).max(unsafe { GetModuleHandleW(std::ptr::null()) } as usize)
}

/// Which of `LOBBY_EMOTES` a `ServerEmote` name (the chat sends "Dance" and "RideThePony") or an emote item (`EID_DanceMoves`,
/// `EID_RideThePony_Athena`, what the emote key plays) asks for, as `gameserver.rs` `emote_for` reads it.
fn lobby_emote_index(name: &str) -> Option<usize> {
    let name = name.trim().trim_start_matches('/').trim().to_ascii_lowercase();
    let name = name.strip_prefix("eid_").unwrap_or(&name);
    match name.strip_suffix("_athena").unwrap_or(name) {
        "dance" | "dancemoves" => Some(0),
        "ridethepony" | "pony" => Some(1),
        "hoppin" | "hoppindih" | "hoppin dih" => Some(2),
        _ => None,
    }
}

/// Puts `controller_process_event` in the controller class's vtable (once). Only that class's controllers go through it.
fn hook_controller_events(controller: usize) {
    if std::env::var("RETRORA_NO_LOBBY_EMOTES").as_deref() == Ok("1") {
        return;
    }
    let vtable = read_u64(controller);
    {
        let mut hooked = HOOKED_CONTROLLER_VTABLES.lock().unwrap();
        if hooked.contains(&vtable) {
            return;
        }
        hooked.push(vtable);
    }
    let first = CONTROLLER_PE_SLOT.load(Ordering::Relaxed) == 0;
    let module = game_module();
    let slot = vtable + PROCESS_EVENT_SLOT;
    let original = read_u64(slot);
    if vtable == 0 || original != module + ACTOR_PROCESS_EVENT_RVA {
        log(&format!("lobby emotes: the controller's ProcessEvent slot holds {original:#x}, not AActor::ProcessEvent; not hooked"));
        return;
    }
    unsafe {
        let mut old = 0u32;
        if VirtualProtect(slot as *mut c_void, 8, 0x04, &mut old) == 0 {
            log("lobby emotes: the vtable could not be made writable");
            return;
        }
        REAL_CONTROLLER_PE.store(original, Ordering::Relaxed);
        *(slot as *mut usize) = controller_process_event as usize;
        VirtualProtect(slot as *mut c_void, 8, old, &mut old);
    }
    CONTROLLER_PE_SLOT.store(slot, Ordering::Relaxed);
    log(&format!("lobby emotes: ProcessEvent of the controller class (vtable rva {:#x}) is watched for ServerEmote", vtable.wrapping_sub(module)));
    if !first {
        return;
    }
    // The object table and the classes take seconds to find; do it now, so a `/dance` later only has to look for the pawns.
    LOBBY_EMOTE_BUSY.store(true, Ordering::Release);
    let _ = std::thread::Builder::new().name("retrora-lobby-objects".into()).spawn(|| {
        if GNAMES.load(Ordering::Relaxed) == 0 && !NAMES_TRIED.swap(true, Ordering::Relaxed) {
            let table = unsafe { find_gnames(game_module()) };
            GNAMES.store(table, Ordering::Relaxed);
            log(&format!("lobby emotes: name table at {table:#x}"));
        }
        let prepared = prepare_lobby_objects();
        // A `/dance` typed while this ran is played now.
        if prepared && LOBBY_EMOTE_WANTED.load(Ordering::Relaxed) != 0 {
            find_lobby_objects();
        } else {
            LOBBY_EMOTE_BUSY.store(false, Ordering::Release);
        }
    });
}

extern "system" fn controller_process_event(this: usize, function: usize, params: usize) {
    if GNAMES.load(Ordering::Relaxed) != 0 {
        let name = object_name(function);
        if std::env::var("RETRORA_TRACE_PE").as_deref() == Ok("1") {
            let mut seen = PE_NAMES_SEEN.lock().unwrap();
            if !seen.contains(&function) {
                seen.push(function);
                log(&format!("controller event {name} on {}", object_name(read_u64(this + 0x10))));
            }
        }
        let in_match = object_name(read_u64(this + 0x10)) != "FortPlayerControllerFrontEnd";
        if in_match && name == "ClientPlaySoundAtLocation" && params != 0 {
            weak_spot_sound(function, params);
        }
        if in_match && (name == "ServerEmote" || name == "ServerPlayEmoteItem") && params != 0 {
            // In a match your own client plays an emote itself (the server's replicated montage is for everyone else's view of
            // you), which in 1.8.1 is the emote ability's job; this server has none, so the helper plays it on your pawn.
            let asked = if name == "ServerEmote" { fname_string(read_u64(params) as u32) } else { object_name(read_u64(params)) };
            log(&format!("match emotes: {name}({asked})"));
            let real: extern "system" fn(usize, usize, usize) = unsafe { std::mem::transmute(REAL_CONTROLLER_PE.load(Ordering::Relaxed)) };
            real(this, function, params);
            if let Some(index) = lobby_emote_index(&asked) {
                let result = play_match_emote(this, index);
                log(&format!("match emotes: {}", result.unwrap_or_else(|e| e)));
            }
            return;
        }
        if name == "ServerEmote" && params != 0 {
            let asked = fname_string(read_u64(params) as u32);
            let wanted = lobby_emote_index(&asked);
            log(&format!("lobby emotes: ServerEmote({asked}) from {}", object_name(read_u64(this + 0x10))));
            if let Some(index) = wanted {
                LOBBY_EMOTE_WANTED.store(index + 1, Ordering::Relaxed);
                if !LOBBY_EMOTE_BUSY.swap(true, Ordering::AcqRel) {
                    let _ = std::thread::Builder::new().name("retrora-lobby-emote".into()).spawn(find_lobby_objects);
                }
            }
        }
    } else if !NAMES_TRIED.swap(true, Ordering::Relaxed) {
        let _ = std::thread::Builder::new().name("retrora-names".into()).spawn(|| {
            let table = unsafe { find_gnames(game_module()) };
            GNAMES.store(table, Ordering::Relaxed);
            log(&format!("lobby emotes: name table at {table:#x}"));
        });
    }
    let real: extern "system" fn(usize, usize, usize) = unsafe { std::mem::transmute(REAL_CONTROLLER_PE.load(Ordering::Relaxed)) };
    real(this, function, params);
    // The controller ticks on the game thread every frame, which is where the montage may be started (and a match emote stopped).
    run_lobby_emote();
    stop_match_emote_when_moved();
    start_weak_spot_effects();
    if in_match_controller(this) {
        ready_building_tool(this);
        hide_world_search_prompts();
    }
}

fn in_match_controller(controller: usize) -> bool {
    object_name(read_u64(controller + 0x10)) != "FortPlayerControllerFrontEnd"
}

/// The engine's object table (`GUObjectArray.ObjObjects`): a pointer in the module's data whose entry at the controller's own
/// `InternalIndex` (+0xc) is the controller, with its element count beside it. (where the pointer is, items, stride).
fn object_table(known: usize) -> Option<(usize, usize, usize)> {
    let index = (read_u64(known + 0x8) >> 32) as usize;
    let module = game_module();
    let mut found = None;
    for (start, end) in unsafe { writable_sections(module) } {
        scan_words(start, end, |address, word| {
            if found.is_some() || word < 0x10000 || word & 7 != 0 || (word >= module && word < module + 0x0800_0000) {
                return;
            }
            let counts = read_u64(address + 8);
            let (max, num) = ((counts & 0xffff_ffff) as usize, (counts >> 32) as usize);
            if num == 0 || num > max || max > 4_000_000 || index >= num {
                return;
            }
            for stride in [24usize, 16] {
                if read_u64(word + index * stride) == known {
                    found = Some((address, word, stride));
                    return;
                }
            }
        });
    }
    found
}

fn objects(items: usize, stride: usize, count: usize) -> Vec<usize> {
    let bytes = read_bytes(items, count * stride);
    bytes.chunks_exact(stride).map(|item| usize::from_le_bytes(item[..8].try_into().unwrap())).filter(|o| *o != 0).collect()
}

fn class_chain(class: usize) -> Vec<usize> {
    let mut out = Vec::new();
    let mut at = class;
    while at != 0 && out.len() < 64 {
        out.push(at);
        at = read_u64(at + 0x30);
    }
    out
}

/// A class's (or a function's) fields, including those of its parents: (field, its kind, its name).
fn fields_of(structure: usize) -> Vec<(usize, String, String)> {
    let mut out = Vec::new();
    for owner in class_chain(structure) {
        let mut field = read_u64(owner + 0x38);
        while field != 0 && out.len() < 4000 {
            out.push((field, object_name(read_u64(field + 0x10)), object_name(field)));
            field = read_u64(field + 0x28);
        }
    }
    out
}

fn function_of(class: usize, name: &str) -> usize {
    fields_of(class).into_iter().find(|f| f.1 == "Function" && f.2 == name).map(|f| f.0).unwrap_or(0)
}

/// A property's `Offset_Internal`.
fn offset_of(field: usize) -> usize {
    ((read_u64(field + 0x40) >> 32) & 0xffff_ffff) as usize
}

fn param_offset(function: usize, name: &str) -> Option<usize> {
    if function == 0 {
        return None;
    }
    fields_of(function).into_iter().find(|f| f.2 == name).map(|f| offset_of(f.0)).filter(|o| *o < 500)
}

/// Runs a UFunction through the object's own ProcessEvent with a zeroed parameter block that `fill` writes into; the block is returned.
/// Game thread only.
fn call_ufunction(object: usize, function: usize, fill: impl FnOnce(&mut [u8])) -> Vec<u8> {
    let mut params = vec![0u8; 512];
    fill(&mut params);
    let process_event: extern "system" fn(usize, usize, *mut u8) = unsafe { std::mem::transmute(read_u64(read_u64(object) + PROCESS_EVENT_SLOT)) };
    process_event(object, function, params.as_mut_ptr());
    params
}

/// The object table and the classes (once, in the background).
fn prepare_lobby_objects() -> bool {
    let controller = FRONTEND_CONTROLLER.load(Ordering::Relaxed);
    let mut world = LOBBY_WORLD.lock().unwrap();
    if world.items == 0 {
        match object_table(controller) {
            Some((table, items, stride)) => {
                world.table = table;
                world.items = items;
                world.stride = stride;
                log(&format!("lobby emotes: object table at {items:#x} (pointer at {table:#x}), {stride}-byte entries"));
            }
            None => {
                log("lobby emotes: the object table was not found; no emote");
                return false;
            }
        }
    }
    if world.pawn_class == 0 {
        let count = (read_u64(world.table + 8) >> 32) as usize;
        let all = objects(world.items, world.stride, count.max(1));
        for &object in &all {
            let class = read_u64(object + 0x10);
            if class == 0 || object_name(class) != "Class" {
                continue;
            }
            match object_name(object).as_str() {
                "FortPlayerPawnAthena" => world.pawn_class = object,
                "Object" if read_u64(object + 0x30) == 0 => world.object_class = object,
                _ => {}
            }
        }
        world.statics = all.iter().copied().find(|&o| object_name(o) == "Default__GameplayStatics").unwrap_or(0);
        log(&format!("lobby emotes: classes Object {:#x}, FortPlayerPawnAthena {:#x}", world.object_class, world.pawn_class));
    }
    world.pawn_class != 0 && world.object_class != 0
}

// ---- Building: the building tool's controller -------------------------------------------------------------------------------
// The building tool (FortWeap_BuildingToolBase) caches its controller at +0xaa0 (not a property) in its own setup, vtable slot 0x718
// (rva 0x9390f0): it takes the instigator's controller, enters build mode for a locally controlled pawn and looks the piece up from
// the tool's `DefaultMetadata` (slot 0x920, rva 0x9428b0 -> `CurrentBuildableClass`). Every later piece lookup
// (`OnRep_DefaultMetadata`) bails while that cache is empty, so there is no preview and nothing to place. Against this server nothing
// calls the setup, so the helper does, once per tool, when your pawn holds one without its controller. Nor its teardown, slot 0x710
// (rva 0x93c160: the pawn leaves build mode, the piece is cleared, the cache emptied), which left the build HUD and preview up with the
// pickaxe in hand; the helper calls that when your pawn stops holding a tool it set up. `RETRORA_NO_BUILD_FIX=1` turns it off.
const BUILD_TOOL_CONTROLLER: usize = 0xaa0;
const BUILD_TOOL_SETUP_SLOT: usize = 0x718;
const BUILD_TOOL_TEARDOWN_SLOT: usize = 0x710;
static BUILD_TOOL_READIED: AtomicUsize = AtomicUsize::new(0);
static PAWN_FIELD: AtomicUsize = AtomicUsize::new(0);
static CURRENT_WEAPON_FIELD: AtomicUsize = AtomicUsize::new(0);

fn ready_building_tool(controller: usize) {
    static LAST_LOOK: AtomicUsize = AtomicUsize::new(0);
    let now = now_ms();
    if now.saturating_sub(LAST_LOOK.load(Ordering::Relaxed)) < 100 {
        return;
    }
    LAST_LOOK.store(now, Ordering::Relaxed);
    if std::env::var("RETRORA_NO_BUILD_FIX").as_deref() == Ok("1") {
        return;
    }
    let field = |cache: &AtomicUsize, class: usize, name: &str| {
        let cached = cache.load(Ordering::Relaxed);
        if cached != 0 {
            return Some(cached);
        }
        let found = fields_of(class).into_iter().find(|f| f.2 == name).map(|f| offset_of(f.0))?;
        cache.store(found, Ordering::Relaxed);
        Some(found)
    };
    let Some(pawn_at) = field(&PAWN_FIELD, read_u64(controller + 0x10), "Pawn") else { return };
    let pawn = read_u64(controller + pawn_at);
    if pawn == 0 {
        return;
    }
    let Some(weapon_at) = field(&CURRENT_WEAPON_FIELD, read_u64(pawn + 0x10), "CurrentWeapon") else { return };
    let tool = read_u64(pawn + weapon_at);
    // The tool set up before, now put away: its teardown, and a fresh setup next time it is held.
    let readied = BUILD_TOOL_READIED.load(Ordering::Relaxed);
    if readied != 0 && readied != tool {
        BUILD_TOOL_READIED.store(0, Ordering::Relaxed);
        if read_u64(readied + 0x10) != 0 && read_u64(readied + BUILD_TOOL_CONTROLLER) != 0 {
            let teardown: extern "system" fn(usize) = unsafe { std::mem::transmute(read_u64(read_u64(readied) + BUILD_TOOL_TEARDOWN_SLOT)) };
            teardown(readied);
            log(&format!("building: {} put away", object_name(readied)));
        }
    }
    if tool == 0 || read_u64(tool + BUILD_TOOL_CONTROLLER) != 0 || BUILD_TOOL_READIED.load(Ordering::Relaxed) == tool {
        return;
    }
    if !class_chain(read_u64(tool + 0x10)).into_iter().any(|c| object_name(c) == "FortWeap_BuildingToolBase") {
        return;
    }
    BUILD_TOOL_READIED.store(tool, Ordering::Relaxed);
    let setup: extern "system" fn(usize, usize) = unsafe { std::mem::transmute(read_u64(read_u64(tool) + BUILD_TOOL_SETUP_SLOT)) };
    setup(tool, 0);
    let cached = read_u64(tool + BUILD_TOOL_CONTROLLER);
    log(&format!("building: {} set up ({})", object_name(tool), if cached == controller { "its controller is yours" } else if cached == 0 { "still no controller" } else { "another controller" }));
}

// ---- Search prompts: Save the World's searchable props ----------------------------------------------------------------------
// The island's levels share Save the World's props, and many are `BuildingContainer`s you could search there: bushes
// (`Plant_Shrub_*`, loot group `Loot_Flora`), trash piles, suitcases, crates. A battle royale server leaves only its own chests
// and ammo boxes (`Tiered_*`) searchable; this server opens just those, so the rest kept their "E Search" prompt. The helper marks
// every other container as already searched on your client (`bAlreadySearched`, set without its notify, so nothing about the
// prop changes but the prompt). A background scan finds them as levels stream in; the game thread sets the bits.
// `RETRORA_SEARCH_EVERYTHING=1` leaves them searchable.
static SEARCH_SCAN_AT: AtomicUsize = AtomicUsize::new(0);
static SEARCH_SCANNING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// Containers to mark: (object, its class, the byte holding bAlreadySearched, the bit's mask).
static SEARCH_TO_MARK: Mutex<Vec<(usize, usize, usize, u8)>> = Mutex::new(Vec::new());
/// Per class: None when it is not a container to mark, else (offset of the byte, mask).
static SEARCH_CLASSES: Mutex<Option<std::collections::HashMap<usize, Option<(usize, u8)>>>> = Mutex::new(None);

fn hide_world_search_prompts() {
    if std::env::var("RETRORA_SEARCH_EVERYTHING").as_deref() == Ok("1") {
        return;
    }
    if let Ok(mut pending) = SEARCH_TO_MARK.try_lock() {
        for (object, class, byte, mask) in pending.drain(..) {
            if read_u64(object + 0x10) == class {
                unsafe { *(byte as *mut u8) |= mask };
            }
        }
    }
    let now = now_ms();
    if now.saturating_sub(SEARCH_SCAN_AT.load(Ordering::Relaxed)) < 5_000 || SEARCH_SCANNING.swap(true, Ordering::AcqRel) {
        return;
    }
    SEARCH_SCAN_AT.store(now, Ordering::Relaxed);
    let _ = std::thread::Builder::new().name("retrora-search-prompts".into()).spawn(scan_world_containers);
}

/// Background: every container on the island that is not a battle royale chest or ammo box and is still searchable.
fn scan_world_containers() {
    let finish = || SEARCH_SCANNING.store(false, Ordering::Release);
    let (items, stride, table) = {
        let world = LOBBY_WORLD.lock().unwrap();
        (world.items, world.stride, world.table)
    };
    if items == 0 {
        return finish();
    }
    let count = (read_u64(table + 8) >> 32) as usize;
    let mut classes = SEARCH_CLASSES.lock().unwrap();
    let classes = classes.get_or_insert_with(Default::default);
    let mut found = Vec::new();
    for object in objects(items, stride, count.max(1)) {
        let class = read_u64(object + 0x10);
        let target = *classes.entry(class).or_insert_with(|| {
            let name = object_name(class);
            if name.starts_with("Tiered_") || !class_chain(class).into_iter().any(|c| object_name(c) == "BuildingContainer") {
                return None;
            }
            // A BoolProperty's ByteOffset and ByteMask are at +0x71 and +0x72.
            let field = fields_of(class).into_iter().find(|f| f.2 == "bAlreadySearched" && f.1 == "BoolProperty")?;
            let bits = read_bytes(field.0 + 0x70, 4);
            Some((offset_of(field.0) + bits[1] as usize, bits[2]))
        });
        let Some((at, mask)) = target else { continue };
        if object_name(object).starts_with("Default__") {
            continue;
        }
        if read_bytes(object + at, 1).first().is_some_and(|b| b & mask == 0) {
            found.push((object, class, object + at, mask));
        }
    }
    if !found.is_empty() {
        log(&format!("search prompts: {} more props left unsearchable", found.len()));
        SEARCH_TO_MARK.lock().unwrap().extend(found);
    }
    finish();
}

// ---- Weak spots: the blue circle on a prop being harvested ------------------------------------------------------------------
// The match server places the weak spot (`gameserver.rs` `place_weak_spot`: a `WeakSpot_C` actor, the prop's `WeakSpotEffects` list)
// and judges weak spot hits itself. In 1.8.1 the prop's `OnRep_WeakSpotPositions` is an empty function (rva 0x4c5b20), so nothing on
// the client switches the weak spot's effects on: its blue rings (`AnimatedBackgroundRingsParticleEffect`, P_WeakPointEffect_01)
// and crack (`DamageEffect`, P_HitCrackEffect_01) are particle components that do not start by themselves. The server plays the
// blueprint's own sounds at the weak spot (`ClientPlaySoundAtLocation`): `Crack_Spawn_Cue` as one appears, `Sound_Crack_Level_NN`
// on a weak spot hit. On those the helper finds the weak spot actor there and starts its effects.

/// Weak spot sounds not looked at yet: (where, a crack (the weak spot there was hit) or a new weak spot).
static WEAK_SPOT_EVENT: Mutex<Vec<([f32; 3], bool)>> = Mutex::new(Vec::new());
/// Weak spot actors found for them, waiting for the game thread: (actor, crack).
static WEAK_SPOT_FOUND: Mutex<Vec<(usize, bool)>> = Mutex::new(Vec::new());
static WEAK_SPOT_CLASS: AtomicUsize = AtomicUsize::new(0);
static WEAK_SPOT_SEARCHING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

fn weak_spot_sound(function: usize, params: usize) {
    let (Some(sound_at), Some(location_at)) = (param_offset(function, "Sound"), param_offset(function, "Location")) else { return };
    let sound = object_name(read_u64(params + sound_at));
    let crack = sound.starts_with("Sound_Crack_Level_");
    if !crack && sound != "Crack_Spawn_Cue" {
        return;
    }
    let raw = read_bytes(params + location_at, 12);
    if raw.len() < 12 {
        return;
    }
    let f = |i: usize| f32::from_le_bytes(raw[i * 4..i * 4 + 4].try_into().unwrap());
    let at = [f(0), f(1), f(2)];
    if std::env::var("RETRORA_TRACE_WEAKSPOT").as_deref() == Ok("1") {
        log(&format!("weak spots: {sound} at ({:.0}, {:.0}, {:.0}) (at {} ms)", at[0], at[1], at[2], now_ms() % 100_000));
    }
    WEAK_SPOT_EVENT.lock().unwrap().push((at, crack));
    // The class by its path (loaded already, so this returns at once; this runs on the game thread, inside the controller's event).
    if WEAK_SPOT_CLASS.load(Ordering::Relaxed) == 0 {
        let object_class = LOBBY_WORLD.lock().unwrap().object_class;
        if object_class != 0 {
            WEAK_SPOT_CLASS.store(load_object(object_class, "/Game/Effects/Fort_Effects/BluePrints/WeakPointEffect/WeakSpot.WeakSpot_C"), Ordering::Relaxed);
        }
    }
    if !WEAK_SPOT_SEARCHING.swap(true, Ordering::AcqRel) {
        let _ = std::thread::Builder::new().name("retrora-weak-spot".into()).spawn(find_weak_spot);
    }
}

/// Background: the `WeakSpot_C` actor nearest the newest weak spot sound (its class is looked up once, then compared by pointer).
fn find_weak_spot() {
    let finish = || WEAK_SPOT_SEARCHING.store(false, Ordering::Release);
    loop {
        let events: Vec<([f32; 3], bool)> = std::mem::take(&mut *WEAK_SPOT_EVENT.lock().unwrap());
        if events.is_empty() {
            return finish();
        }
        for (at, crack) in events {
            find_weak_spot_at(at, crack);
        }
    }
}

fn find_weak_spot_at(at: [f32; 3], crack: bool) {
    let finish = || {};
    let (items, stride, table) = {
        let world = LOBBY_WORLD.lock().unwrap();
        (world.items, world.stride, world.table)
    };
    if items == 0 {
        log("weak spots: no object table");
        return finish();
    }
    let count = (read_u64(table + 8) >> 32) as usize;
    let class = WEAK_SPOT_CLASS.load(Ordering::Relaxed);
    // The table's entries are live objects or null, so their class pointers are read directly: a scan takes milliseconds, not seconds.
    let all: Vec<usize> = if class != 0 {
        objects(items, stride, count.max(1)).into_iter().filter(|&o| unsafe { *((o + 0x10) as *const usize) } == class).collect()
    } else {
        objects(items, stride, count.max(1))
    };
    if WEAK_SPOT_CLASS.load(Ordering::Relaxed) == 0 {
        if let Some(class) = all.iter().copied().find(|&o| object_name(o) == "WeakSpot_C" && object_name(read_u64(o + 0x10)) == "BlueprintGeneratedClass") {
            WEAK_SPOT_CLASS.store(class, Ordering::Relaxed);
        }
    }
    let class = WEAK_SPOT_CLASS.load(Ordering::Relaxed);
    if class == 0 {
        log("weak spots: the WeakSpot_C class is not loaded");
        return finish();
    }
    // Its place: the root component's RelativeLocation (a weak spot is attached to nothing).
    let root_at = fields_of(class).into_iter().find(|f| f.2 == "RootComponent").map(|f| offset_of(f.0));
    let mut best: Option<(f32, usize)> = None;
    for o in all.into_iter().filter(|&o| read_u64(o + 0x10) == class) {
        let root = root_at.map(|r| read_u64(o + r)).unwrap_or(0);
        let location = fields_of(read_u64(root + 0x10)).into_iter().find(|f| f.2 == "RelativeLocation").map(|f| offset_of(f.0));
        let Some(location) = location else { continue };
        let raw = read_bytes(root + location, 12);
        if raw.len() < 12 {
            continue;
        }
        let f = |i: usize| f32::from_le_bytes(raw[i * 4..i * 4 + 4].try_into().unwrap());
        let d = ((f(0) - at[0]).powi(2) + (f(1) - at[1]).powi(2) + (f(2) - at[2]).powi(2)).sqrt();
        if best.is_none_or(|b| d < b.0) {
            best = Some((d, o));
        }
    }
    match best {
        Some((d, actor)) if d < 50.0 => WEAK_SPOT_FOUND.lock().unwrap().push((actor, crack)),
        Some((d, _)) => log(&format!("weak spots: the nearest WeakSpot_C is {d:.0} away from the sound")),
        None => log("weak spots: no WeakSpot_C actor"),
    }
}

/// Game thread: starts the found weak spot's rings (and its crack after a weak spot hit), and calls its blueprint events.
fn start_weak_spot_effects() {
    let found: Vec<(usize, bool)> = std::mem::take(&mut *WEAK_SPOT_FOUND.lock().unwrap());
    for (actor, crack) in found {
        start_weak_spot_effect(actor, crack);
    }
}

/// A new weak spot: its rings and its start event. A hit one (`crack`): its crack effect and its hit event, as it goes.
fn start_weak_spot_effect(actor: usize, crack: bool) {
    let class = read_u64(actor + 0x10);
    if class != WEAK_SPOT_CLASS.load(Ordering::Relaxed) {
        return;
    }
    let fields = fields_of(class);
    let component = |name: &str| fields.iter().find(|f| f.2 == name).map(|f| read_u64(actor + offset_of(f.0))).filter(|c| *c != 0);
    let mut started = Vec::new();
    let trace = std::env::var("RETRORA_TRACE_WEAKSPOT").as_deref() == Ok("1");
    for (name, wanted) in [("AnimatedBackgroundRingsParticleEffect", !crack), ("DamageEffect", crack || trace)] {
        let Some(particles) = component(name).filter(|_| wanted) else { continue };
        let activate = function_of(read_u64(particles + 0x10), "Activate");
        if activate == 0 {
            continue;
        }
        let reset_at = param_offset(activate, "bReset");
        call_ufunction(particles, activate, |p| {
            if let Some(at) = reset_at {
                p[at] = 1;
            }
        });
        started.push(name);
    }
    for event in [if crack { "OnHitCrack" } else { "OnStartDirectionEffect" }] {
        let function = if event.is_empty() { 0 } else { function_of(class, event) };
        if function != 0 && fields_of(function).iter().all(|f| f.1.ends_with("Property")) {
            call_ufunction(actor, function, |_| {});
            started.push(event);
        }
    }
    log(&format!("weak spots: {} started {} (at {} ms)", object_name(actor), started.join(", "), now_ms() % 100_000));
    if std::env::var("RETRORA_TRACE_WEAKSPOT").as_deref() == Ok("1") {
        let at = actor_location(actor).unwrap_or_default();
        // The same ring effect spawned on its own (`GameplayStatics.SpawnEmitterAtLocation`), 40 units above, to see whether it draws at all.
        let rings = component("AnimatedBackgroundRingsParticleEffect").map(|c| {
            let fields = fields_of(read_u64(c + 0x10));
            fields.iter().find(|t| t.2 == "Template").map(|t| read_u64(c + offset_of(t.0))).unwrap_or(0)
        });
        let statics = LOBBY_WORLD.lock().unwrap().statics;
        if let (Some(template), true) = (rings, statics != 0) {
            let spawn = function_of(read_u64(statics + 0x10), "SpawnEmitterAtLocation");
            let names = ["WorldContextObject", "EmitterTemplate", "Location", "bAutoDestroy"];
            if let [Some(context_at), Some(template_at), Some(location_at), Some(destroy_at)] = names.map(|n| param_offset(spawn, n)) {
                call_ufunction(statics, spawn, |p| {
                    p[context_at..context_at + 8].copy_from_slice(&actor.to_le_bytes());
                    p[template_at..template_at + 8].copy_from_slice(&template.to_le_bytes());
                    for (i, v) in [at[0], at[1], at[2] + 40.0].iter().enumerate() {
                        p[location_at + i * 4..location_at + i * 4 + 4].copy_from_slice(&v.to_le_bytes());
                    }
                    p[destroy_at] = 0;
                    if let Some(scale_at) = param_offset(spawn, "Scale") {
                        for i in 0..3 {
                            p[scale_at + i * 4..scale_at + i * 4 + 4].copy_from_slice(&1.0f32.to_le_bytes());
                        }
                    }
                });
                log("weak spots:   spawned P_WeakPointEffect_01 on its own, 40 above");
            }
        }
        let hidden = fields.iter().find(|f| f.2 == "bHidden").map(|f| (offset_of(f.0), read_bytes(f.0 + 0x70, 4)));
        // UBoolProperty: FieldSize, ByteOffset, ByteMask, FieldMask at +0x70.
        let hidden = hidden
            .filter(|(_, bool_info)| bool_info.len() == 4)
            .map(|(at, bool_info)| read_bytes(actor + at + bool_info[1] as usize, 1).first().copied().unwrap_or(0) & bool_info[2])
            .unwrap_or(0xee);
        log(&format!("weak spots:   actor at ({:.0}, {:.0}, {:.0}), bHidden bits {hidden:#x}", at[0], at[1], at[2]));
        for f in fields.iter().filter(|f| f.1 == "ObjectProperty") {
            let c = read_u64(actor + offset_of(f.0));
            if c == 0 || !object_name(read_u64(c + 0x10)).contains("Component") {
                continue;
            }
            let ask = |name: &str| -> String {
                let func = function_of(read_u64(c + 0x10), name);
                let Some(ret) = param_offset(func, "ReturnValue") else { return "?".into() };
                let out = call_ufunction(c, func, |_| {});
                match name {
                    "IsActive" | "IsVisible" => format!("{}", out[ret] != 0),
                    _ => {
                        let v = |i: usize| f32::from_le_bytes(out[ret + i * 4..ret + i * 4 + 4].try_into().unwrap());
                        format!("({:.0}, {:.0}, {:.0})", v(0), v(1), v(2))
                    }
                }
            };
            let template = fields_of(read_u64(c + 0x10)).into_iter().find(|t| t.2 == "Template").map(|t| object_name(read_u64(c + offset_of(t.0)))).unwrap_or_default();
            log(&format!("weak spots:   {} ({}) {template}: active {} visible {} at {} scale {}", f.2, object_name(read_u64(c + 0x10)), ask("IsActive"), ask("IsVisible"), ask("K2_GetComponentLocation"), ask("K2_GetComponentScale")));
        }
    }
}

/// `RETRORA_TRACE_WEAKSPOT=1`: what a placed prop's `OnRep_WeakSpotPositions` runs (its vtable slot 0x9a8, where the UFunction's thunk
/// jumps), read off a live `BuildingSMActor` of the match, for working out what makes the weak spot's effects start.
fn trace_building_vtable() {
    unsafe { Sleep(30_000) };
    let (items, stride, table) = {
        let world = LOBBY_WORLD.lock().unwrap();
        (world.items, world.stride, world.table)
    };
    if items == 0 {
        log("weak spot trace: no object table");
        return;
    }
    let module = game_module();
    let count = (read_u64(table + 8) >> 32) as usize;
    let all = objects(items, stride, count.max(1));
    let Some(class) = all.iter().copied().find(|&o| object_name(o) == "BuildingSMActor" && object_name(read_u64(o + 0x10)) == "Class") else {
        log("weak spot trace: no BuildingSMActor class");
        return;
    };
    let mut seen = Vec::new();
    for &o in &all {
        let c = read_u64(o + 0x10);
        if seen.len() >= 6 || object_name(o).starts_with("Default__") || !class_chain(c).contains(&class) {
            continue;
        }
        let vtable = read_u64(o);
        let slot = read_u64(vtable + 0x9a8);
        if seen.contains(&slot) {
            continue;
        }
        seen.push(slot);
        log(&format!("weak spot trace: {} ({}) vtable rva {:#x}, slot 0x9a8 -> rva {:#x}", object_name(o), object_name(c), vtable.wrapping_sub(module), slot.wrapping_sub(module)));
    }
}

/// Background part of a `/dance`: the party pawns standing in the lobby now. The game thread then plays the emote
/// (`run_lobby_emote`, at the controller's next event).
fn find_lobby_objects() {
    if !prepare_lobby_objects() {
        LOBBY_EMOTE_BUSY.store(false, Ordering::Release);
        return;
    }
    let mut world = LOBBY_WORLD.lock().unwrap();
    let count = (read_u64(world.table + 8) >> 32) as usize;
    let all = objects(world.items, world.stride, count.max(1));
    // The party pawns are `PlayerPawn_Athena_C` (a Blueprint made from FortPlayerPawnAthena) in the front end's PersistentLevel.
    let wanted = world.pawn_class;
    let mut is_pawn: std::collections::HashMap<usize, bool> = std::collections::HashMap::new();
    world.pawns = all
        .iter()
        .copied()
        .filter(|&o| {
            let class = read_u64(o + 0x10);
            wanted != 0
                && *is_pawn.entry(class).or_insert_with(|| class_chain(class).contains(&wanted))
                && object_name(read_u64(o + 0x20)) == "PersistentLevel"
                && !object_name(o).starts_with("Default__")
        })
        .collect();
    log(&format!("lobby emotes: {} party pawns: {}", world.pawns.len(), world.pawns.iter().map(|m| format!("{} {m:#x}", object_name(*m))).collect::<Vec<_>>().join(", ")));
    drop(world);
    LOBBY_EMOTE_READY.store(true, Ordering::Release);
}

/// Game thread: plays the asked-for montage on your own party pawn (the one nearest Player0's spot).
fn run_lobby_emote() {
    if !LOBBY_EMOTE_READY.swap(false, Ordering::AcqRel) {
        return;
    }
    let index = LOBBY_EMOTE_WANTED.swap(0, Ordering::Relaxed);
    let result = play_lobby_emote(index.wrapping_sub(1));
    log(&format!("lobby emotes: {}", result.unwrap_or_else(|e| e)));
    LOBBY_EMOTE_BUSY.store(false, Ordering::Release);
}

fn play_lobby_emote(index: usize) -> Result<String, String> {
    let (emote, path) = *LOBBY_EMOTES.get(index).ok_or("no emote asked for")?;
    let mut world = LOBBY_WORLD.lock().unwrap();
    if world.object_class == 0 || world.pawn_class == 0 {
        return Err("the classes were not found".into());
    }
    if world.montages[index] == 0 || read_u64(world.montages[index] + 0x10) == 0 {
        world.montages[index] = load_object(world.object_class, path);
        log(&format!("lobby emotes: loaded {path}: {:#x} ({})", world.montages[index], object_name(read_u64(world.montages[index] + 0x10))));
    }
    let montage = world.montages[index];
    if montage == 0 {
        return Err(format!("{path} did not load"));
    }
    let pawn_class = world.pawn_class;
    let location = function_of(pawn_class, "K2_GetActorLocation");
    let location_at = param_offset(location, "ReturnValue").ok_or("K2_GetActorLocation was not found")?;
    let mut best: Option<(f32, usize)> = None;
    for &pawn in world.pawns.iter().filter(|&&p| class_chain(read_u64(p + 0x10)).contains(&pawn_class)) {
        let out = call_ufunction(pawn, location, |_| {});
        let x = f32::from_le_bytes(out[location_at..location_at + 4].try_into().unwrap());
        let y = f32::from_le_bytes(out[location_at + 4..location_at + 8].try_into().unwrap());
        let d = (x - OWN_PARTY_SPOT[0]).hypot(y - OWN_PARTY_SPOT[1]);
        log(&format!("lobby emotes: party pawn {pawn:#x} at ({x:.0}, {y:.0}), {d:.0} from your spot"));
        if best.is_none_or(|b| d < b.0) {
            best = Some((d, pawn));
        }
    }
    let (_, pawn) = best.ok_or("no party pawn in the lobby")?;
    let (anim, mesh, length) = play_montage_on(pawn, montage)?;
    let music = if emote == "dance" && length > 0.0 { play_dance_music(&mut world, pawn) } else { String::new() };
    Ok(format!("/{emote} on {} ({} of {}): Montage_Play gave {length:.2} s{music}", object_name(pawn), object_name(read_u64(anim + 0x10)), object_name(mesh)))
}

/// Plays `montage` on `pawn`'s body mesh: (anim instance, mesh, length). Fortnite's own `PlayAnimMontage` refuses a pawn nobody
/// controls (it answers -1), so the montage goes straight to the mesh's anim instance: `Character.Mesh`, `GetAnimInstance`,
/// `Montage_Play`. Game thread only.
fn play_montage_on(pawn: usize, montage: usize) -> Result<(usize, usize, f32), String> {
    let fields = fields_of(read_u64(pawn + 0x10));
    let mesh_field = fields.iter().find(|f| f.1 == "ObjectProperty" && f.2 == "Mesh").ok_or("the pawn has no Mesh")?;
    let mesh = read_u64(pawn + offset_of(mesh_field.0));
    let get_anim = function_of(read_u64(mesh + 0x10), "GetAnimInstance");
    let get_anim_at = param_offset(get_anim, "ReturnValue").ok_or("GetAnimInstance was not found")?;
    let anim = usize::from_le_bytes(call_ufunction(mesh, get_anim, |_| {})[get_anim_at..get_anim_at + 8].try_into().unwrap());
    if anim == 0 {
        return Err(format!("{} has no anim instance", object_name(mesh)));
    }
    let play = function_of(read_u64(anim + 0x10), "Montage_Play");
    let (Some(montage_at), Some(rate_at), Some(length_at)) = (param_offset(play, "MontageToPlay"), param_offset(play, "InPlayRate"), param_offset(play, "ReturnValue")) else {
        return Err("Montage_Play was not found or has unexpected parameters".into());
    };
    let out = call_ufunction(anim, play, |p| {
        p[montage_at..montage_at + 8].copy_from_slice(&montage.to_le_bytes());
        p[rate_at..rate_at + 4].copy_from_slice(&1.0f32.to_le_bytes());
    });
    let length = f32::from_le_bytes(out[length_at..length_at + 4].try_into().unwrap());
    Ok((anim, mesh, length))
}

/// An actor's location (`K2_GetActorLocation`). Game thread only.
fn actor_location(actor: usize) -> Option<[f32; 3]> {
    let function = function_of(read_u64(actor + 0x10), "K2_GetActorLocation");
    let at = param_offset(function, "ReturnValue")?;
    let out = call_ufunction(actor, function, |_| {});
    let f = |i: usize| f32::from_le_bytes(out[at + i * 4..at + i * 4 + 4].try_into().unwrap());
    Some([f(0), f(1), f(2)])
}

/// The emote on your own pawn in a match (its music comes from the match server, `gameserver.rs` `client_play_sound`).
fn play_match_emote(controller: usize, index: usize) -> Result<String, String> {
    let (emote, path) = *LOBBY_EMOTES.get(index).ok_or("no emote asked for")?;
    let mut world = LOBBY_WORLD.lock().unwrap();
    if world.object_class == 0 {
        return Err("the classes were not found".into());
    }
    if world.montages[index] == 0 || read_u64(world.montages[index] + 0x10) == 0 {
        world.montages[index] = load_object(world.object_class, path);
    }
    let montage = world.montages[index];
    drop(world);
    if montage == 0 {
        return Err(format!("{path} did not load"));
    }
    let get_pawn = function_of(read_u64(controller + 0x10), "K2_GetPawn");
    let pawn_at = param_offset(get_pawn, "ReturnValue").ok_or("K2_GetPawn was not found")?;
    let pawn = usize::from_le_bytes(call_ufunction(controller, get_pawn, |_| {})[pawn_at..pawn_at + 8].try_into().unwrap());
    if pawn == 0 {
        return Err("no pawn (on the bus or dead)".into());
    }
    let (anim, _, length) = play_montage_on(pawn, montage)?;
    let at = actor_location(pawn).unwrap_or_default();
    *MATCH_EMOTE.lock().unwrap() = Some((anim, montage, at, now_ms(), pawn));
    Ok(format!("{emote} on {}: Montage_Play gave {length:.2} s", object_name(pawn)))
}

/// A real emote ends when its player moves: the montage is stopped (`Montage_Stop`, a quarter-second blend) once the pawn has left
/// the spot it danced on. Looked at every tenth of a second, on the game thread.
fn stop_match_emote_when_moved() {
    static LAST_LOOK: AtomicUsize = AtomicUsize::new(0);
    let now = now_ms();
    if now.saturating_sub(LAST_LOOK.load(Ordering::Relaxed)) < 100 {
        return;
    }
    LAST_LOOK.store(now, Ordering::Relaxed);
    let Ok(mut playing) = MATCH_EMOTE.try_lock() else { return };
    let Some((anim, montage, start, began, pawn)) = *playing else { return };
    if now.saturating_sub(began) > 60_000 || read_u64(pawn + 0x10) == 0 || read_u64(anim + 0x10) == 0 {
        *playing = None;
        return;
    }
    let Some(at) = actor_location(pawn) else { return };
    let moved = (at[0] - start[0]).hypot(at[1] - start[1]) > 40.0 || (at[2] - start[2]).abs() > 60.0;
    if !moved {
        return;
    }
    *playing = None;
    let stop = function_of(read_u64(anim + 0x10), "Montage_Stop");
    if let (Some(blend_at), Some(montage_at)) = (param_offset(stop, "InBlendOutTime"), param_offset(stop, "Montage")) {
        call_ufunction(anim, stop, |p| {
            p[blend_at..blend_at + 4].copy_from_slice(&0.25f32.to_le_bytes());
            p[montage_at..montage_at + 8].copy_from_slice(&montage.to_le_bytes());
        });
        log("match emotes: moved, the emote stops");
    }
}

/// `StaticLoadObject(Object, null, path)`. Game thread only.
fn load_object(object_class: usize, path: &str) -> usize {
    let load: extern "system" fn(usize, usize, *const u16, *const u16, u32, usize, u8) -> usize = unsafe { std::mem::transmute(game_module() + STATIC_LOAD_OBJECT_RVA) };
    let name = wide(path);
    load(object_class, 0, name.as_ptr(), std::ptr::null(), 0, 0, 1)
}

/// Plays one of `DANCE_MUSIC` with `UGameplayStatics::PlaySound2D` (world context: the pawn). Returns a note for the log.
fn play_dance_music(world: &mut LobbyObjects, pawn: usize) -> String {
    let pick = match now_ms() % 4 {
        0 | 1 => 0,
        2 => 1,
        _ => 2,
    };
    if world.music[pick] == 0 || read_u64(world.music[pick] + 0x10) == 0 {
        world.music[pick] = load_object(world.object_class, DANCE_MUSIC[pick]);
    }
    let sound = world.music[pick];
    let statics = world.statics;
    if sound == 0 || statics == 0 {
        return format!("; no music ({} {sound:#x}, GameplayStatics {statics:#x})", DANCE_MUSIC[pick]);
    }
    let play = function_of(read_u64(statics + 0x10), "PlaySound2D");
    let (Some(context_at), Some(sound_at), Some(volume_at), Some(pitch_at)) =
        (param_offset(play, "WorldContextObject"), param_offset(play, "Sound"), param_offset(play, "VolumeMultiplier"), param_offset(play, "PitchMultiplier"))
    else {
        return "; no music (PlaySound2D was not found)".into();
    };
    call_ufunction(statics, play, |p| {
        p[context_at..context_at + 8].copy_from_slice(&pawn.to_le_bytes());
        p[sound_at..sound_at + 8].copy_from_slice(&sound.to_le_bytes());
        p[volume_at..volume_at + 4].copy_from_slice(&1.0f32.to_le_bytes());
        p[pitch_at..pitch_at + 4].copy_from_slice(&1.0f32.to_le_bytes());
    });
    format!("; music {} ({})", object_name(sound), object_name(read_u64(sound + 0x10)))
}

#[link(name = "user32")]
unsafe extern "system" {
    fn EnumWindows(callback: extern "system" fn(isize, isize) -> i32, param: isize) -> i32;
    fn GetWindowThreadProcessId(window: isize, pid: *mut u32) -> u32;
    fn GetWindowRect(window: isize, rect: *mut [i32; 4]) -> i32;
    fn IsWindowVisible(window: isize) -> i32;
}

static GAME_RECT: std::sync::Mutex<[i32; 4]> = std::sync::Mutex::new([0; 4]);
static GAME_HWND: std::sync::atomic::AtomicIsize = std::sync::atomic::AtomicIsize::new(0);

extern "system" fn pick_game_window(window: isize, _param: isize) -> i32 {
    unsafe {
        let mut pid = 0u32;
        GetWindowThreadProcessId(window, &mut pid);
        if pid == GetCurrentProcessId() && IsWindowVisible(window) != 0 {
            let mut rect = [0i32; 4];
            if GetWindowRect(window, &mut rect) != 0 && rect[2] - rect[0] >= 800 {
                let mut best = GAME_RECT.lock().unwrap_or_else(|p| p.into_inner());
                if rect[2] - rect[0] > best[2] - best[0] {
                    *best = rect;
                    GAME_HWND.store(window, Ordering::Relaxed);
                }
            }
        }
    }
    1
}

/// Where to put a `w` x `h` window so it sits in the middle of the game window (left, top).
fn centred_on_game(w: i32, h: i32) -> (i32, i32) {
    *GAME_RECT.lock().unwrap_or_else(|p| p.into_inner()) = [0; 4];
    unsafe { EnumWindows(pick_game_window, 0) };
    let r = *GAME_RECT.lock().unwrap_or_else(|p| p.into_inner());
    if r[2] - r[0] < 800 {
        return (400, 250);
    }
    (r[0] + (r[2] - r[0] - w) / 2, r[1] + (r[3] - r[1] - h) / 2)
}



/// Memory within reach of a 32-bit jump from `module`, for a small code cave.
unsafe fn alloc_near(module: usize, size: usize) -> Option<*mut u8> {
    unsafe {
        let mut hint = module.saturating_sub(0x4000_0000);
        let end = module + 0x4000_0000;
        while hint < end {
            let p = VirtualAlloc(hint as *mut c_void, size, 0x3000, 0x40) as *mut u8;
            if !p.is_null() {
                let distance = (p as isize - module as isize).unsigned_abs();
                if distance < 0x7000_0000 {
                    return Some(p);
                }
            }
            hint += 0x10_0000;
        }
        None
    }
}

// ---- The match loading screen's bar --------------------------------------------------------------------------------------
// `SFortLoadingScreen::Tick` (0x306b490) fills the bar with 0.05 + 0.95 * f, where f (0x64ef70) reads the GameState's
// WorldManager (`AFortGameState` +0x548, from 0x64f160 at the call 0x306b795): its state byte +0x428 is 5 (f = 1), 4 (f = the
// world's streaming levels: each loaded one counts 100, one still loading its async load percentage, averaged) or anything
// else (f = 0). The WorldManager is a Save the World actor that a Battle Royale match never has, so the bar stayed empty.
// For that one call (and no other caller of 0x64f160), a missing WorldManager is answered with a stand-in in state 4, so f
// measures the island's levels as they load: the bar shows the real progress.

const LOADING_WORLD_MANAGER_CALL: usize = 0x306b795;
const GET_WORLD_MANAGER: usize = 0x64f160;
/// The stand-in: a vtable pointer, the world at +8 (what its GetWorld, vtable +0x130, answers), the state at +0x428.
static mut LOADING_STAND_IN: [usize; 0x440 / 8] = [0; 0x440 / 8];
static mut LOADING_STAND_IN_VTABLE: [usize; 0x200 / 8] = [0; 0x200 / 8];
static LOADING_STAND_IN_USED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

extern "system" fn stand_in_world(this: usize) -> usize {
    read_u64(this + 8)
}

extern "system" fn stand_in_nothing(_this: usize) -> usize {
    0
}

extern "system" fn loading_world_manager(world: usize) -> usize {
    let real: extern "system" fn(usize) -> usize = unsafe { std::mem::transmute(game_module() + GET_WORLD_MANAGER) };
    let manager = real(world);
    if manager != 0 || world == 0 {
        return manager;
    }
    unsafe {
        let stand_in = &raw mut LOADING_STAND_IN;
        (*stand_in)[1] = world;
        if !LOADING_STAND_IN_USED.swap(true, Ordering::Relaxed) {
            log("loading bar: the match has no WorldManager; the bar follows the island's streaming levels");
        }
        stand_in as usize
    }
}

unsafe fn install_loading_bar(module: usize) -> Result<(), String> {
    unsafe {
        let site = module + LOADING_WORLD_MANAGER_CALL;
        let code = std::slice::from_raw_parts(site as *const u8, 5);
        let target = (site as isize + 5 + i32::from_le_bytes(code[1..5].try_into().unwrap()) as isize) as usize;
        if code[0] != 0xe8 || target != module + GET_WORLD_MANAGER {
            return Err("not the 1.8.1 client".into());
        }
        let vtable = &raw mut LOADING_STAND_IN_VTABLE;
        for slot in (*vtable).iter_mut() {
            *slot = stand_in_nothing as usize;
        }
        (*vtable)[0x130 / 8] = stand_in_world as usize;
        let stand_in = &raw mut LOADING_STAND_IN;
        (*stand_in)[0] = vtable as usize;
        // State byte +0x428: 4, "loading".
        (*stand_in)[0x428 / 8] = 4;
        let cave = alloc_near(module, 32).ok_or("no memory near the game for the loading bar")?;
        let mut stub: Vec<u8> = vec![0x48, 0xb8]; // mov rax, imm64
        stub.extend_from_slice(&(loading_world_manager as usize).to_le_bytes());
        stub.extend_from_slice(&[0xff, 0xe0]); // jmp rax
        std::ptr::copy_nonoverlapping(stub.as_ptr(), cave, stub.len());
        let rel = (cave as isize - (site as isize + 5)) as i32;
        let mut patch = [0xe8u8, 0, 0, 0, 0];
        patch[1..5].copy_from_slice(&rel.to_le_bytes());
        with_other_threads_suspended(|| {
            let mut old = 0u32;
            if VirtualProtect(site as *mut c_void, 5, 0x40, &mut old) == 0 {
                return Err("could not make the code writable".to_string());
            }
            std::ptr::copy_nonoverlapping(patch.as_ptr(), site as *mut u8, 5);
            VirtualProtect(site as *mut c_void, 5, old, &mut old);
            Ok(())
        })
    }
}

/// Europe is the only region with a Retrora server. The client pings Epic's old regional servers (NA, EU, OCE), none of which answers, so
/// every region scores 9999 ("unreachable") and the game falls back to the first one, North America (the saved region, `RegionId`, is
/// applied at login by `SetSelectedRegion`; an unreachable one is replaced by the best reachable region). Right after the client has worked
/// out a region's ping (`UQosRegionManager`, the loop at 0x3bcd160 of the ping-complete function) the region named `EU` gets a ping of 5, so
/// it is the one the game uses. The Settings -> Game -> Matchmaking Region option does not reach the region code in 1.8.1 (traced: no
/// `SetSelectedRegion`/`ForceSelectRegion` call when it is changed), so it cannot pick another region. The server still refuses any other
/// region (`og.rs::matchmaking_ticket`).
unsafe fn install_region_bias(module: usize) -> Result<(), String> {
    unsafe {
        // mov rdi,[rdi+0x108]; test rdi,rdi  (0x3bcd2a1, reached on every pass of the per-region loop)
        const HEAD: [u8; 10] = [0x48, 0x8b, 0xbf, 0x08, 0x01, 0x00, 0x00, 0x48, 0x85, 0xff];
        let target = module + 0x3bcd2a1;
        if std::slice::from_raw_parts(target as *const u8, HEAD.len()) != HEAD {
            return Err("not the 1.8.1 client".into());
        }
        let cave = alloc_near(module, 128).ok_or("no memory near the game for the region patch")?;
        let mut code: Vec<u8> = Vec::new();
        // Every region gets a reachable ping, Europe the best: "Auto" picks Europe, and a region the player chose by hand (saved in their
        // settings and applied at sign-in) is kept rather than swapped for the best reachable one. The bucket then names the region they
        // chose, and the server refuses any region it has no game server for (`og.rs::matchmaking_ticket`).
        code.extend_from_slice(&[0x50]); // push rax
        code.extend_from_slice(&[0x83, 0x3b, 0x03]); // cmp dword ptr [rbx], 3      ("EU" and its terminator)
        code.extend_from_slice(&[0x75, 0x1a]); // jne other
        code.extend_from_slice(&[0x48, 0x8b, 0x43, 0xf8]); // mov rax, [rbx-8]
        code.extend_from_slice(&[0x48, 0x85, 0xc0]); // test rax, rax
        code.extend_from_slice(&[0x74, 0x11]); // je other
        code.extend_from_slice(&[0x81, 0x38, 0x45, 0x00, 0x55, 0x00]); // cmp dword ptr [rax], 'E','U'
        code.extend_from_slice(&[0x75, 0x09]); // jne other
        code.extend_from_slice(&[0xc7, 0x43, 0x24, 0x05, 0x00, 0x00, 0x00]); // mov dword ptr [rbx+0x24], 5    (Europe: the best)
        code.extend_from_slice(&[0xeb, 0x07]); // jmp done
        // other:
        code.extend_from_slice(&[0xc7, 0x43, 0x24, 0x3c, 0x00, 0x00, 0x00]); // mov dword ptr [rbx+0x24], 60   (reachable, so a chosen region stays)
        // done:
        code.extend_from_slice(&[0x58]); // pop rax
        code.extend_from_slice(&[0x48, 0x8b, 0xbf, 0x08, 0x01, 0x00, 0x00]); // mov rdi, [rdi+0x108]  (the instruction replaced)
        let back = target + 7;
        code.extend_from_slice(&[0xff, 0x25, 0, 0, 0, 0]); // jmp [rip+0]
        code.extend_from_slice(&back.to_le_bytes());
        std::ptr::copy_nonoverlapping(code.as_ptr(), cave, code.len());
        let rel = (cave as isize - (target as isize + 5)) as i32;
        let mut patch = [0x90u8; 7];
        patch[0] = 0xe9;
        patch[1..5].copy_from_slice(&rel.to_le_bytes());
        with_other_threads_suspended(|| {
            let mut old = 0u32;
            if VirtualProtect(target as *mut c_void, 7, 0x40, &mut old) == 0 {
                return Err("could not make the code writable".to_string());
            }
            std::ptr::copy_nonoverlapping(patch.as_ptr(), target as *mut u8, 7);
            VirtualProtect(target as *mut c_void, 7, old, &mut old);
            Ok(())
        })
    }
}

// ---- Region trace (RETRORA_TRACE_REGION=1): what the game does with the matchmaking region ----------------------------
static REAL_SET_REGION: AtomicUsize = AtomicUsize::new(0);
static REAL_BUCKET: AtomicUsize = AtomicUsize::new(0);

fn fstring_at(address: usize) -> String {
    let data = read_u64(address);
    let num = (read_u64(address + 8) & 0xffff_ffff) as i32;
    if data == 0 || !(1..=64).contains(&num) {
        return String::new();
    }
    match read_bytes_checked(data, (num as usize - 1) * 2) {
        Some(bytes) => String::from_utf16_lossy(&bytes.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect::<Vec<u16>>()),
        None => String::new(),
    }
}

extern "system" fn set_region_wrapper(manager: usize, id: usize, force: usize) -> usize {
    let real: extern "system" fn(usize, usize, usize) -> usize = unsafe { std::mem::transmute(REAL_SET_REGION.load(Ordering::Relaxed)) };
    let name = fstring_at(id);
    let result = real(manager, id, force);
    log(&format!("region: SetSelectedRegion({name:?}, force={}) on {manager:#x} -> {}", force & 0xff, result & 0xff));
    result
}

extern "system" fn bucket_wrapper(a: usize, out: usize, b: usize, c: usize) -> usize {
    let real: extern "system" fn(usize, usize, usize, usize) -> usize = unsafe { std::mem::transmute(REAL_BUCKET.load(Ordering::Relaxed)) };
    let result = real(a, out, b, c);
    log(&format!("region: bucket built: {:?}", fstring_at(out)));
    result
}

static REAL_FORCE_REGION: AtomicUsize = AtomicUsize::new(0);

extern "system" fn force_region_wrapper(manager: usize, id: usize) -> usize {
    let real: extern "system" fn(usize, usize) -> usize = unsafe { std::mem::transmute(REAL_FORCE_REGION.load(Ordering::Relaxed)) };
    let name = fstring_at(id);
    let result = real(manager, id);
    log(&format!("region: ForceSelectRegion({name:?}) on {manager:#x}"));
    result
}

unsafe fn install_region_trace(module: usize) -> Result<(), String> {
    unsafe {
        let t1 = with_other_threads_suspended(|| detour(module + 0x3bd2f90, 16, set_region_wrapper as usize))?;
        REAL_SET_REGION.store(t1, Ordering::Relaxed);
        let t2 = with_other_threads_suspended(|| detour(module + 0x723e90, 16, bucket_wrapper as usize))?;
        REAL_BUCKET.store(t2, Ordering::Relaxed);
        // mov [rsp+10h],rbx; push rdi; sub rsp,50h; cmp byte [rcx+80h],0  (17 bytes)
        let head = std::slice::from_raw_parts((module + 0x3bcf4c0) as *const u8, 3);
        if head == [0x48, 0x89, 0x5c] {
            let t3 = with_other_threads_suspended(|| detour(module + 0x3bcf4c0, 17, force_region_wrapper as usize))?;
            REAL_FORCE_REGION.store(t3, Ordering::Relaxed);
        }
        Ok(())
    }
}

// ---- Purchase-flow trace (RETRORA_TRACE_FLOW=1): which functions of the game's PurchaseFlow module run ------------------
macro_rules! flow_trace {
    ($wrapper:ident, $real:ident, $label:expr) => {
        static $real: AtomicUsize = AtomicUsize::new(0);
        extern "system" fn $wrapper(a: usize, b: usize, c: usize, d: usize, e: usize, f: usize) -> usize {
            log(&format!("flow: {} (a={a:#x} b={b:#x} c={c:#x})", $label));
            let real: extern "system" fn(usize, usize, usize, usize, usize, usize) -> usize = unsafe { std::mem::transmute($real.load(Ordering::Relaxed)) };
            real(a, b, c, d, e, f)
        }
    };
}
static FLOW_B: AtomicUsize = AtomicUsize::new(0);
static NATIVE_CHECKOUT_PREPARED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
static REAL_CHECKOUT_COOKIE_RESULT: AtomicUsize = AtomicUsize::new(0);

fn local_checkout_page(url: &str) -> bool {
    url == "http://127.0.0.1:8457/checkout" || url.starts_with("http://127.0.0.1:8457/checkout?")
}

extern "system" fn checkout_cookie_result(capture: usize, result: usize) -> usize {
    let address = capture + 0x10;
    let data = read_u64(address);
    let length = read_u64(address + 8) as u32 as usize;
    let local = if data != 0 && (1..=8192).contains(&length) {
        read_bytes_checked(data, (length - 1) * 2).is_some_and(|bytes| {
            let units: Vec<u16> = bytes.chunks_exact(2).map(|unit| u16::from_le_bytes([unit[0], unit[1]])).collect();
            local_checkout_page(&String::from_utf16_lossy(&units))
        })
    } else { false };
    let accepted = local || read_bytes_checked(result, 1).is_some_and(|bytes| bytes[0] != 0);
    if local {
        log("purchase: local receipt uses the prepared Retrora checkout session");
    }
    let real: extern "system" fn(usize, u8) -> usize = unsafe { std::mem::transmute(REAL_CHECKOUT_COOKIE_RESULT.load(Ordering::Relaxed)) };
    real(capture, u8::from(accepted))
}

fn replace_native_checkout_url(prepared: bool, url: &str) -> bool {
    prepared && matches!(url, "https://launcher-website-prod07.ol.epicgames.com/purchase" | "http://127.0.0.1:8457/checkout")
}

extern "system" fn flow_b(a: usize, b: usize, c: usize, d: usize, e: usize, f: usize, g: usize, h: usize) -> usize {
    let prepared = NATIVE_CHECKOUT_PREPARED.swap(false, Ordering::AcqRel);
    let original_url = fstring_at(a + 0x58);
    let original_data = read_u64(a + 0x58);
    let redirected = replace_native_checkout_url(prepared, &original_url);
    if redirected {
        unsafe { overwrite_fstring(a + 0x58, "http://127.0.0.1:8457/checkout") };
        log("purchase: native checkout now loads the local confirmation page");
    }
    let real: extern "system" fn(usize, usize, usize, usize, usize, usize, usize, usize) -> usize = unsafe { std::mem::transmute(FLOW_B.load(Ordering::Relaxed)) };
    let result = real(a, b, c, d, e, f, g, h);
    let original_length = original_url.encode_utf16().count() + 1;
    if redirected && original_data == read_u64(a + 0x58) && (read_u64(a + 0x60) >> 32) >= original_length {
        unsafe {
            *((a + 0x60) as *mut i32) = original_length as i32;
            overwrite_fstring(a + 0x58, &original_url);
        }
    }
    result
}
flow_trace!(flow_c, FLOW_C, "3bc0ee0 web window ui");
flow_trace!(flow_d, FLOW_D, "3bc3460 completion");
flow_trace!(flow_e, FLOW_E, "3bc4010 auth token");
flow_trace!(flow_f, FLOW_F, "3bc77b0 key handler");

unsafe fn install_flow_trace(module: usize) -> Result<(), String> {
    unsafe {
        let hooks: [(usize, &[u8], usize, &AtomicUsize); 4] = [
            (0x3bc0ee0, &[0x48,0x89,0x5c,0x24,0x10,0x48,0x89,0x74,0x24,0x18,0x48,0x89,0x7c,0x24,0x20], flow_c as usize, &FLOW_C),
            (0x3bc3460, &[0x4c,0x8b,0xdc,0x49,0x89,0x5b,0x10,0x49,0x89,0x6b,0x20,0x56,0x57,0x41,0x56], flow_d as usize, &FLOW_D),
            (0x3bc4010, &[0x48,0x89,0x5c,0x24,0x08,0x48,0x89,0x74,0x24,0x10,0x48,0x89,0x7c,0x24,0x18], flow_e as usize, &FLOW_E),
            (0x3bc77b0, &[0x48,0x89,0x5c,0x24,0x08,0x48,0x89,0x6c,0x24,0x10,0x48,0x89,0x74,0x24,0x18], flow_f as usize, &FLOW_F),
        ];
        if hooks.iter().any(|(rva, signature, _, _)| read_bytes(module + rva, signature.len()) != *signature) {
            return Err("the verified purchase-flow implementation is not present".into());
        }
        for (rva, signature, wrapper, slot) in hooks {
            let tramp = with_other_threads_suspended(|| detour(module + rva, signature.len(), wrapper))?;
            slot.store(tramp, Ordering::Relaxed);
        }
        Ok(())
    }
}

/// Debug aid (`RETRORA_TRACE_MENU=1`): the in-match Esc menu path of 1.8.1, logged only while Esc is held. The Athena controller's
/// toggle (0x43b020) asks `0x83a650` (a pawn check), then goes to `0x857340` (the HUD's own toggle) or straight to `0x82ca00`
/// (open the main menu: the HUD must be an AFortUIZone, PC+0x418), which asks `0x81e4c0` whether a menu may open now.
fn esc_held() -> bool {
    unsafe { GetAsyncKeyState(0x1b) as u16 & 0x8001 != 0 }
}

macro_rules! menu_trace {
    ($wrapper:ident, $real:ident, $label:expr) => {
        static $real: AtomicUsize = AtomicUsize::new(0);
        extern "system" fn $wrapper(a: usize, b: usize, c: usize, d: usize) -> usize {
            let real: extern "system" fn(usize, usize, usize, usize) -> usize = unsafe { std::mem::transmute($real.load(Ordering::Relaxed)) };
            let result = real(a, b, c, d);
            if esc_held() {
                log(&format!(
                    "menu: {} pc={a:#x} b={b:#x} -> {:#x}; hud {:#x} pawn770 {:#x} pawn390 {:#x} pc+1362 {} out {:#x}",
                    $label, result & 0xff, read_u64(a + 0x418), read_u64(a + 0x770), read_u64(a + 0x390),
                    read_u64(a + 0x1362) & 0xff, if c > 0x10000 { read_u64(c) } else { 0 }
                ));
            }
            result
        }
    };
}
menu_trace!(menu_gate, MENU_GATE, "83a650 pawn gate");
menu_trace!(menu_hud, MENU_HUD, "857340 hud toggle");
menu_trace!(menu_open, MENU_OPEN, "82ca00 open main menu");
menu_trace!(menu_allowed, MENU_ALLOWED, "81e4c0 may open");
menu_trace!(menu_build_exit, MENU_BUILD_EXIT, "844ac0 leave build mode");
menu_trace!(menu_input_mode, MENU_INPUT_MODE, "83c560 input mode active");

/// The Esc handler (0x83ea20) itself, logged on every call with what it decides on: Player (PC+0x3a8), and the quick bars
/// (PC+0x1a88) focused slots, primary at +0x388 and secondary at +0x418 (a focused secondary bar means "Esc leaves build mode").
static MENU_ESC: AtomicUsize = AtomicUsize::new(0);
extern "system" fn menu_esc(a: usize, b: usize, c: usize, d: usize) -> usize {
    let bars = read_u64(a + 0x1a88);
    let slot = |at: usize| if bars != 0 { read_u64(bars + at) as u32 as i32 } else { -99 };
    let hud = read_u64(a + 0x418);
    let weapon = read_u64(read_u64(a + 0x770) + 0x830);
    let module = unsafe { GetModuleHandleW(std::ptr::null()) } as usize;
    let vtable = read_u64(a);
    let check = read_u64(vtable + 0x1298);
    let check_result = if check != 0 {
        let f: extern "system" fn(usize) -> u8 = unsafe { std::mem::transmute(check) };
        f(a)
    } else {
        0xff
    };
    log(&format!(
        "menu: pc vtable {:#x}: +1298 {:#x} -> {check_result}, +1468 {:#x}, +14a8 {:#x}",
        vtable.wrapping_sub(module), check.wrapping_sub(module), read_u64(vtable + 0x1468).wrapping_sub(module), read_u64(vtable + 0x14a8).wrapping_sub(module)
    ));
    // What the client's per-tick "finished loading" check (0x8705d0) waits on before it sets PC+0x778 (0x850c00): 0x839f60
    // (skip), the global at 0x51ace60 (must be false), 0x81b940 (must be true).
    let call1 = |rva: usize, arg: usize| -> u8 {
        let f: extern "system" fn(usize) -> u8 = unsafe { std::mem::transmute(module + rva) };
        f(arg)
    };
    let global: extern "system" fn() -> u8 = unsafe { std::mem::transmute(read_u64(module + 0x51ace60)) };
    log(&format!(
        "menu: loaded check: 839f60 {} global {} 81b940 {} role {} flags3c4 {:#x} pc+6dc {:#x} player class {} 16891d0 {}",
        call1(0x839f60, a), global(), call1(0x81b940, a), read_u64(a + 0x118) & 0xff, read_u64(a + 0x3c4) & 0xffff_ffff,
        read_u64(a + 0x6dc) & 0xff, object_name(read_u64(read_u64(a + 0x3a8) + 0x10)), call1(0x16891d0, 0)
    ));
    log(&format!(
        "menu: 83ea20 esc pc={a:#x} player {:#x} bars {bars:#x} primary {} secondary {} pawn {:#x}; hud {hud:#x} class {} hud+6c8 {:#x}; weapon class {}",
        read_u64(a + 0x3a8), slot(0x388), slot(0x418), read_u64(a + 0x770),
        object_name(read_u64(hud + 0x10)), read_u64(hud + 0x6c8), object_name(read_u64(weapon + 0x10))
    ));
    let real: extern "system" fn(usize, usize, usize, usize) -> usize = unsafe { std::mem::transmute(MENU_ESC.load(Ordering::Relaxed)) };
    real(a, b, c, d)
}

/// The controller's per-tick step that runs the "finished loading" check (0x856f90): counted, logged on the 1st and every 2000th call.
static MENU_TICK: AtomicUsize = AtomicUsize::new(0);
static MENU_TICKS: AtomicUsize = AtomicUsize::new(0);
extern "system" fn menu_tick(a: usize, b: usize, c: usize, d: usize) -> usize {
    // Logged when the controller or its loading state (PC+0x778 client loaded, +0x779 server loaded, +0x6dc bit 0x40 ready) changes.
    let state = a ^ ((read_u64(a + 0x778) & 0xffff) << 1) ^ ((read_u64(a + 0x6dc) & 0x40) << 20);
    if MENU_TICKS.swap(state, Ordering::Relaxed) != state {
        log(&format!(
            "menu: 856f90 tick pc={a:#x} client loaded {} server loaded {} ready {}",
            read_u64(a + 0x778) & 0xff, (read_u64(a + 0x778) >> 8) & 0xff, (read_u64(a + 0x6dc) & 0x40) != 0
        ));
    }
    let real: extern "system" fn(usize, usize, usize, usize) -> usize = unsafe { std::mem::transmute(MENU_TICK.load(Ordering::Relaxed)) };
    real(a, b, c, d)
}

unsafe fn install_menu_trace(module: usize) -> Result<(), String> {
    unsafe {
        let hooks: [(usize, &[u8], usize, &AtomicUsize); 8] = [
            (0x856f90, &[0x48,0x89,0x5c,0x24,0x08,0x57,0x48,0x83,0xec,0x20,0x48,0x8b,0xb9,0xa8,0x03,0x00,0x00], menu_tick as usize, &MENU_TICK),
            (0x83ea20, &[0x40,0x57,0x48,0x83,0xec,0x30,0x48,0x83,0xb9,0xa8,0x03,0x00,0x00,0x00], menu_esc as usize, &MENU_ESC),
            (0x83c560, &[0x48,0x89,0x5c,0x24,0x08,0x48,0x89,0x74,0x24,0x10,0x57,0x48,0x83,0xec,0x20], menu_input_mode as usize, &MENU_INPUT_MODE),
            (0x844ac0, &[0x48,0x89,0x5c,0x24,0x08,0x48,0x89,0x74,0x24,0x10,0x57,0x48,0x83,0xec,0x20], menu_build_exit as usize, &MENU_BUILD_EXIT),
            (0x83a650, &[0x48,0x83,0xec,0x28,0x48,0x8b,0x89,0x70,0x07,0x00,0x00,0x48,0x85,0xc9], menu_gate as usize, &MENU_GATE),
            (0x857340, &[0x48,0x89,0x5c,0x24,0x08,0x48,0x89,0x54,0x24,0x10,0x57,0x48,0x83,0xec,0x20], menu_hud as usize, &MENU_HUD),
            (0x82ca00, &[0x48,0x89,0x5c,0x24,0x08,0x48,0x89,0x74,0x24,0x18,0x48,0x89,0x54,0x24,0x10], menu_open as usize, &MENU_OPEN),
            (0x81e4c0, &[0x48,0x89,0x5c,0x24,0x08,0x48,0x89,0x6c,0x24,0x10,0x48,0x89,0x74,0x24,0x18], menu_allowed as usize, &MENU_ALLOWED),
        ];
        if hooks.iter().any(|(rva, signature, _, _)| read_bytes(module + rva, signature.len()) != *signature) {
            return Err("this is not the 1.8.1 menu code".into());
        }
        for (rva, signature, wrapper, slot) in hooks {
            let tramp = with_other_threads_suspended(|| detour(module + rva, signature.len(), wrapper))?;
            slot.store(tramp, Ordering::Relaxed);
        }
        Ok(())
    }
}

static REAL_INITIATE: AtomicUsize = AtomicUsize::new(0);

/// `len` bytes at `address`, or `None` when they cannot be read.
fn read_bytes_checked(address: usize, len: usize) -> Option<Vec<u8>> {
    let mut buffer = vec![0u8; len];
    let mut got = 0usize;
    let ok = unsafe { ReadProcessMemory(GetCurrentProcess(), address as *const c_void, buffer.as_mut_ptr() as *mut c_void, len, &mut got) };
    (ok != 0 && got == len).then_some(buffer)
}

/// The offer id of the purchase the client is starting: its third argument points at a shared pointer whose object (at +0x10) holds
/// the offer, with the id as an `FString` at +0xf0 (the function's own reads at 0x3c6c88a).
fn offer_id_of(arg: usize) -> Option<String> {
    let shared = read_u64(arg);
    let offer = if shared != 0 { read_u64(shared + 0x10) } else { 0 };
    if offer == 0 {
        return None;
    }
    let data = read_u64(offer + 0xf0);
    let num = (read_u64(offer + 0xf8) & 0xffff_ffff) as i32;
    if data == 0 || !(2..=200).contains(&num) {
        return None;
    }
    let bytes = read_bytes_checked(data, (num as usize - 1) * 2)?;
    let units: Vec<u16> = bytes.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
    Some(String::from_utf16_lossy(&units))
}

/// Debug aid (`RETRORA_TRACE_PURCHASE=1`): prints the arguments of a purchase and every readable wide string reachable from them.
fn trace_purchase_args(a: usize, b: usize, c: usize, d: usize) {
    log(&format!("purchase args: a={a:#x} b={b:#x} c={c:#x} d={d:#x}"));
    let mut roots: Vec<(String, usize)> = vec![("a".into(), a), ("b".into(), b), ("c".into(), c)];
    let shared = read_u64(c);
    roots.push(("*c".into(), shared));
    roots.push(("*c+0x10".into(), if shared != 0 { read_u64(shared + 0x10) } else { 0 }));
    for (name, base) in roots {
        if base < 0x10000 {
            continue;
        }
        for k in (0..0x300usize).step_by(8) {
            let p = read_u64(base + k);
            if p < 0x10000 {
                continue;
            }
            if let Some(bytes) = read_bytes_checked(p, 96) {
                let units: Vec<u16> = bytes.chunks_exact(2).map(|x| u16::from_le_bytes([x[0], x[1]])).take_while(|u| (0x20..0x7f).contains(u)).collect();
                if units.len() >= 5 {
                    log(&format!("  {name}+{k:#x} -> \"{}\"", String::from_utf16_lossy(&units)));
                }
            }
        }
    }
}

// ---- The purchase confirmation: a web view inside the game window ---------------------------------------------------
// The original game opens the payment page in a chromeless web window over the game; here the same is made with the system's own
// web control (MSHTML, hosted through `atl.dll`'s `AtlAxWin`; nothing to ship). It is built once, hidden, on its own UI thread as soon
// as the game window exists, so a purchase only has to navigate and show it (no start-up delay, and a machine where it cannot be built
// is reported in the log at start-up). There is no other confirmation: no drawn card, no browser window.
#[link(name = "advapi32")]
unsafe extern "system" {
    fn RegCreateKeyExW(
        key: isize,
        subkey: *const u16,
        reserved: u32,
        class: *const u16,
        options: u32,
        sam: u32,
        sec: *const c_void,
        result: *mut isize,
        disp: *mut u32,
    ) -> i32;
    fn RegSetValueExW(key: isize, name: *const u16, reserved: u32, kind: u32, data: *const u8, len: u32) -> i32;
    fn RegCloseKey(key: isize) -> i32;
}

/// Ensures embedded MSHTML (`AtlAxWin` / `IWebBrowser2`) runs in IE11 Edge mode (`11001`) instead
/// of Windows' default IE7 compatibility mode so the monochrome V-Bucks receipt JS/CSS renders
/// identically on every Windows PC.
fn enable_ie11_browser_emulation() {
    const HKEY_CURRENT_USER: isize = 0x8000_0001u32 as isize;
    const KEY_SET_VALUE: u32 = 0x0002;
    const REG_DWORD: u32 = 4;
    const IE11_EDGE_MODE: u32 = 11001;
    let subkey = wide(r"Software\Microsoft\Internet Explorer\Main\FeatureControl\FEATURE_BROWSER_EMULATION");
    let exe_name = wide("FortniteClient-Win64-Shipping.exe");
    let mut hkey: isize = 0;
    unsafe {
        if RegCreateKeyExW(HKEY_CURRENT_USER, subkey.as_ptr(), 0, std::ptr::null(), 0, KEY_SET_VALUE, std::ptr::null(), &mut hkey, std::ptr::null_mut()) == 0 && hkey != 0 {
            let val = IE11_EDGE_MODE.to_le_bytes();
            RegSetValueExW(hkey, exe_name.as_ptr(), 0, REG_DWORD, val.as_ptr(), val.len() as u32);
            RegCloseKey(hkey);
        }
    }
}

#[link(name = "ole32")]
unsafe extern "system" {
    fn OleInitialize(reserved: *const c_void) -> i32;
}

#[link(name = "oleaut32")]
unsafe extern "system" {
    fn SysAllocString(text: *const u16) -> *mut u16;
    fn SysFreeString(text: *mut u16);
}

#[link(name = "gdi32")]
unsafe extern "system" {
    fn GetStockObject(index: i32) -> isize;
}

#[link(name = "user32")]
unsafe extern "system" {
    fn RegisterClassW(class: *const WndClass) -> u16;
    fn CreateWindowExW(ex: u32, class: *const u16, title: *const u16, style: u32, x: i32, y: i32, w: i32, h: i32, parent: isize, menu: isize, instance: isize, param: *const c_void) -> isize;
    fn DefWindowProcW(window: isize, message: u32, w: usize, l: isize) -> isize;
    fn GetClientRect(window: isize, rect: *mut [i32; 4]) -> i32;
    fn FillRect(hdc: isize, rect: *const [i32; 4], brush: isize) -> i32;
    fn GetMessageW(msg: *mut WinMsg, window: isize, min: u32, max: u32) -> i32;
    fn TranslateMessage(msg: *const WinMsg) -> i32;
    fn DispatchMessageW(msg: *const WinMsg) -> isize;
    fn PostQuitMessage(code: i32);
    fn SetTimer(window: isize, id: usize, ms: u32, callback: usize) -> usize;
    fn KillTimer(window: isize, id: usize) -> i32;
    fn LoadCursorW(instance: isize, name: usize) -> isize;
    fn MoveWindow(window: isize, x: i32, y: i32, w: i32, h: i32, repaint: i32) -> i32;
    fn GetWindow(window: isize, command: u32) -> isize;
    fn ShowWindow(window: isize, command: i32) -> i32;
    fn SetWindowPos(window: isize, after: isize, x: i32, y: i32, w: i32, h: i32, flags: u32) -> i32;
    fn PostMessageW(window: isize, message: u32, w: usize, l: isize) -> i32;
    fn GetAsyncKeyState(key: i32) -> i16;
    fn keybd_event(vk: u8, scan: u8, flags: u32, extra: usize);
    fn GetCursorPos(point: *mut [i32; 2]) -> i32;
    fn SetForegroundWindow(window: isize) -> i32;
    fn GetForegroundWindow() -> isize;
}

#[repr(C)]
struct WndClass {
    style: u32,
    proc_: extern "system" fn(isize, u32, usize, isize) -> isize,
    class_extra: i32,
    window_extra: i32,
    instance: isize,
    icon: isize,
    cursor: isize,
    background: isize,
    menu: *const u16,
    class_name: *const u16,
}

#[repr(C)]
struct WinMsg {
    window: isize,
    message: u32,
    w: usize,
    l: isize,
    time: u32,
    pt: [i32; 2],
}

const WM_SHOW_PURCHASE: u32 = 0x8001;
/// The admin panel (Insert unless admin.retrora.org set another key): the same popup, as a panel that stays up and takes the focus (so
/// the game lets go of the mouse).
const WM_SHOW_PANEL: u32 = 0x8002;
const PANEL_W: i32 = 460;
const PANEL_H: i32 = 640;
/// The admin panel's page, served by the match server's control port (loopback only).
const PANEL_URL: &str = "http://127.0.0.1:8457/admin";
/// Direct 28.01 admin bridge URL used when the launcher's 8457 session is unavailable but the
/// server-authenticated game session (or offline mode) verified admin/owner access.
const HELIOS_PANEL_URL: &str = "http://127.0.0.1:8462/admin";
/// Pure black MSHTML document so the popup never flashes white before a page finishes painting.
const BLACK_BLANK_URL: &str = "about:blank";
static PANEL_MODE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
static PANEL_OPEN: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
static F2_DOWN: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
static PANEL_ALLOWED_CACHED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
static PANEL_ALLOWED_AT_MS: AtomicUsize = AtomicUsize::new(0);
/// The admin panel key's virtual-key code: Insert (0x2d; F8 until 2026-10-31, F2 is the floor piece) until the launcher says otherwise
/// (`/admin/key`, set at admin.retrora.org).
static ADMIN_VK: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0x2d);

/// Asks the launcher which key opens the admin panel (it reads Retrora's API); keeps Insert when the launcher does not answer.
fn fetch_admin_key() {
    use std::io::{Read, Write};
    for _ in 0..10 {
        let addr = std::net::SocketAddr::from(([127, 0, 0, 1], 8457));
        if let Ok(mut stream) = std::net::TcpStream::connect_timeout(&addr, std::time::Duration::from_millis(500)) {
            let _ = stream.set_read_timeout(Some(std::time::Duration::from_secs(10)));
            if stream.write_all(b"GET /admin/key HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n").is_ok() {
                let mut reply = String::new();
                let _ = stream.read_to_string(&mut reply);
                if let Some(vk) = reply.split("\r\n\r\n").nth(1).and_then(|b| b.trim().parse::<u32>().ok()).filter(|vk| (1..0xff).contains(vk)) {
                    ADMIN_VK.store(vk, Ordering::Relaxed);
                    log(&format!("admin panel: key {vk:#x}"));
                    return;
                }
            }
        }
        std::thread::sleep(std::time::Duration::from_secs(3));
    }
    log("admin panel: the launcher did not say which key; Insert");
}
const VIEW_W: i32 = 760;
const VIEW_H: i32 = 480;

static WEB_THREAD: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
static WEB_READY: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
static WEB_POPUP: std::sync::atomic::AtomicIsize = std::sync::atomic::AtomicIsize::new(0);
static WEB_BROWSER: AtomicUsize = AtomicUsize::new(0);
static WEB_URL: std::sync::Mutex<String> = std::sync::Mutex::new(String::new());
static WEB_TRIES: AtomicUsize = AtomicUsize::new(0);
static WEB_WAITS: AtomicUsize = AtomicUsize::new(0);
static PURCHASE_REFRESH_ON_CLOSE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
static PURCHASE_REFRESH_READY: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

extern "system" fn web_popup_proc(window: isize, message: u32, w: usize, l: isize) -> isize {
    unsafe {
        match message {
            0x0014 => {
                // WM_ERASEBKGND: paint pure black (#000000) so the popup never flashes white.
                let mut rect = [0i32; 4];
                if GetClientRect(window, &mut rect) != 0 {
                    FillRect(w as isize, &rect, GetStockObject(4)); // BLACK_BRUSH
                }
                1
            }
            0x0005 => {
                // WM_SIZE: the web control fills the popup
                let child = GetWindow(window, 5); // GW_CHILD
                if child != 0 {
                    MoveWindow(child, 0, 0, (l & 0xffff) as i32, ((l >> 16) & 0xffff) as i32, 1);
                }
                0
            }
            WM_SHOW_PANEL => {
                // Only an admin gets the panel; for everyone else the key is the game's.
                let Some(panel_url) = resolve_panel_url() else {
                    PANEL_OPEN.store(false, Ordering::Relaxed);
                    log("admin panel: not an admin account (or no match server here); the key is left to the game");
                    return 0;
                };
                *WEB_URL.lock().unwrap_or_else(|p| p.into_inner()) = panel_url.to_string();
                log(&format!("admin panel: opening {panel_url}"));
                PANEL_MODE.store(true, Ordering::Relaxed);
                PANEL_OPEN.store(true, Ordering::Relaxed);
                let _ = centred_on_game(PANEL_W, PANEL_H);
                let r = *GAME_RECT.lock().unwrap_or_else(|p| p.into_inner());
                let (x, y) = if r[2] - r[0] >= 800 { (r[0] + 24, r[1] + 90) } else { (100, 100) };
                SetWindowPos(window, -1, x, y, PANEL_W, PANEL_H, 0x0010);
                SetTimer(window, 2, 1, 0);
                SetTimer(window, 3, 120, 0);
                0
            }
            WM_SHOW_PURCHASE => {
                PANEL_MODE.store(false, Ordering::Relaxed);
                let _ = centred_on_game(10, 10);
                let r = *GAME_RECT.lock().unwrap_or_else(|p| p.into_inner());
                let (w, h) = if r[2] - r[0] >= 800 { (r[2] - r[0], r[3] - r[1]) } else { (VIEW_W, VIEW_H) };
                // HWND_TOPMOST = -1; SWP_NOACTIVATE | SWP_SHOWWINDOW
                SetWindowPos(window, -1, r[0], r[1], w, h, 0x0010); // SWP_NOACTIVATE (shown once the page has loaded)
                SetTimer(window, 2, 1, 0); // navigate now (and again shortly if the control is busy)
                SetTimer(window, 3, 150, 0); // Esc closes it sooner
                0
            }
            0x0113 => {
                // WM_TIMER
                if w == 2 {
                    KillTimer(window, 2);
                    let url = WEB_URL.lock().unwrap_or_else(|p| p.into_inner()).clone();
                    let attempts = WEB_TRIES.fetch_add(1, Ordering::Relaxed);
                    if navigate_web_view(&url) {
                        WEB_TRIES.store(0, Ordering::Relaxed);
                        WEB_WAITS.store(0, Ordering::Relaxed);
                        SetTimer(window, 4, 40, 0); // show it as soon as the page is ready (no white flash)
                        log(&format!("purchase web view: showing {url}"));
                    } else if attempts < 8 {
                        SetTimer(window, 2, 250, 0);
                    } else {
                        WEB_TRIES.store(0, Ordering::Relaxed);
                        log(&format!("purchase web view: could not open {url} (the control kept refusing)"));
                    }
                } else if w == 4 {
                    // The page is shown once the control has loaded it (or after 1.5 s at the latest).
                    let waits = WEB_WAITS.fetch_add(1, Ordering::Relaxed);
                    if (web_view_ready_state() >= 4 && waits >= 3) || waits >= 38 {
                        KillTimer(window, 4);
                        if PANEL_MODE.load(Ordering::Relaxed) {
                            ShowWindow(window, 5); // SW_SHOW
                            SetForegroundWindow(window);
                        } else {
                            ShowWindow(window, 4); // SW_SHOWNOACTIVATE
                            SetTimer(window, 1, 3000, 0);
                        }
                    }
                } else if w == 3 {
                    // Esc, or the page's "Back to the game" link (it navigates to about:blank#close), closes it.
                    let esc = GetAsyncKeyState(0x1b) as u16 & 0x8000 != 0;
                    let f2 = GetAsyncKeyState(ADMIN_VK.load(Ordering::Relaxed) as i32) as u16 & 0x8000 != 0;
                    let f2_edge = f2 && !F2_DOWN.swap(true, Ordering::Relaxed);
                    if !f2 {
                        F2_DOWN.store(false, Ordering::Relaxed);
                    }
                    if esc || web_view_url() == "about:blank#close" || (PANEL_MODE.load(Ordering::Relaxed) && f2_edge) {
                        close_web_view(window);
                    }
                } else {
                    // The confirmation has been up long enough.
                    close_web_view(window);
                }
                0
            }
            _ => DefWindowProcW(window, message, w, l),
        }
    }
}

/// Returns whether admin access was recently verified (without re-entering 127.0.0.1:8457, which is
/// single-threaded and would deadlock if called back from the 8462 Helios admin bridge).
pub(crate) fn panel_allowed_cached() -> bool {
    const CACHE_TTL_MS: usize = 10 * 60 * 1_000;
    if PANEL_ALLOWED_CACHED.load(Ordering::Relaxed)
        && now_ms().saturating_sub(PANEL_ALLOWED_AT_MS.load(Ordering::Relaxed)) < CACHE_TTL_MS
    {
        return true;
    }
    if modern::helios_admin_fallback_allowed() {
        record_panel_allowed(true);
        return true;
    }
    false
}

fn record_panel_allowed(allowed: bool) {
    PANEL_ALLOWED_CACHED.store(allowed, Ordering::Relaxed);
    PANEL_ALLOWED_AT_MS.store(if allowed { now_ms() } else { 0 }, Ordering::Relaxed);
}

/// Asks the local launcher/match server's control port (`8457/admin/am-i`) whether the player in
/// the match is an admin. Falls back to the server-authenticated 28.01 session check ONLY for
/// verified owner or embedded-offline mode (never bypassing online/friends security).
fn resolve_panel_url() -> Option<&'static str> {
    if query_launcher_panel_allowed() {
        record_panel_allowed(true);
        return Some(PANEL_URL);
    }
    if modern::helios_admin_fallback_allowed() {
        record_panel_allowed(true);
        log("admin panel: authorized via verified 28.01 session -> opening local Helios admin bridge");
        return Some(HELIOS_PANEL_URL);
    }
    record_panel_allowed(false);
    None
}

fn query_launcher_panel_allowed() -> bool {
    use std::io::{Read, Write};
    let port: u16 = 8457;
    let mut stream = match std::net::TcpStream::connect_timeout(
        &std::net::SocketAddr::from(([127, 0, 0, 1], port)),
        std::time::Duration::from_millis(500),
    ) {
        Ok(stream) => stream,
        Err(err) => {
            log(&format!("admin panel: 127.0.0.1:{port}/admin/am-i unreachable ({err})"));
            return false;
        }
    };
    let _ = stream.set_read_timeout(Some(std::time::Duration::from_secs(5)));
    if stream.write_all(b"GET /admin/am-i HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n").is_err() {
        return false;
    }
    let mut reply = String::new();
    let _ = stream.read_to_string(&mut reply);
    let body = reply.split("\r\n\r\n").nth(1).map(str::trim).unwrap_or("");
    if body == "yes" {
        return true;
    }
    let status = reply.lines().next().unwrap_or("<empty>");
    log(&format!("admin panel: 127.0.0.1:{port}/admin/am-i replied status='{status}' body='{body}'"));
    false
}

fn close_web_view(window: isize) {
    unsafe {
        KillTimer(window, 1);
        KillTimer(window, 3);
        KillTimer(window, 4);
        ShowWindow(window, 0);
    }
    WEB_TRIES.store(0, Ordering::Relaxed);
    navigate_web_view(BLACK_BLANK_URL);
    if PANEL_MODE.swap(false, Ordering::Relaxed) {
        PANEL_OPEN.store(false, Ordering::Relaxed);
        let game = GAME_HWND.load(Ordering::Relaxed);
        if game != 0 {
            unsafe { SetForegroundWindow(game) };
        }
        return;
    }
    if PURCHASE_REFRESH_ON_CLOSE.swap(false, Ordering::AcqRel) {
        PURCHASE_REFRESH_READY.store(true, Ordering::Release);
    }
    if REAL_INITIATE.load(Ordering::Relaxed) != 0 {
        let game = GAME_HWND.load(Ordering::Relaxed);
        if game != 0 {
            unsafe { SetForegroundWindow(game) };
        }
        return;
    }
    // The game's own payment panel is still up behind the page (it waits for the Epic launcher): Esc dismisses it.
    unsafe {
        keybd_event(0x1b, 0, 0, 0);
        keybd_event(0x1b, 0, 2, 0);
    }
}

/// The admin key (Insert unless set otherwise) in the game opens the admin panel (the match server only acts on it for an admin account). Checked once a frame on the game
/// thread, only while the game window is in front; a second press (seen by the popup's timer) closes it.
fn poll_admin_key(pressed_message: bool) {
    if std::env::var("RETRORA_NO_ADMIN_PANEL").as_deref() == Ok("1") {
        return;
    }
    let down = pressed_message || unsafe { GetAsyncKeyState(ADMIN_VK.load(Ordering::Relaxed) as i32) } as u16 & 0x8000 != 0;
    if !down {
        F2_DOWN.store(false, Ordering::Relaxed);
        return;
    }
    if F2_DOWN.swap(true, Ordering::Relaxed) || PANEL_OPEN.load(Ordering::Relaxed) {
        return;
    }
    let game = GAME_HWND.load(Ordering::Relaxed);
    if game == 0 || unsafe { GetForegroundWindow() } != game {
        return;
    }
    if !WEB_READY.load(Ordering::Relaxed) {
        log("admin panel: key pressed (in-process web view unavailable; resolving fallback)");
        std::thread::spawn(|| {
            if let Some(panel_url) = resolve_panel_url() {
                log(&format!("admin panel: opening fallback window for {panel_url}"));
                #[link(name = "shell32")]
                unsafe extern "system" {
                    fn ShellExecuteW(
                        hwnd: isize,
                        op: *const u16,
                        file: *const u16,
                        params: *const u16,
                        dir: *const u16,
                        show: i32,
                    ) -> isize;
                }
                let op = wide("open");
                let url = wide(&panel_url);
                unsafe {
                    ShellExecuteW(0, op.as_ptr(), url.as_ptr(), std::ptr::null(), std::ptr::null(), 1);
                }
            } else {
                log("admin panel: not an admin account (or no match server here); the key is left to the game");
            }
        });
        return;
    }
    *WEB_URL.lock().unwrap_or_else(|p| p.into_inner()) = PANEL_URL.to_string();
    unsafe { PostMessageW(WEB_POPUP.load(Ordering::Relaxed), WM_SHOW_PANEL, 0, 0) };
    log("admin panel: key pressed");
}

/// `IWebBrowser2::get_ReadyState` (vtable slot 56): 3 = interactive, 4 = complete.
fn web_view_ready_state() -> i32 {
    let browser = WEB_BROWSER.load(Ordering::Relaxed);
    if browser == 0 {
        return 0;
    }
    unsafe {
        let vtable = *(browser as *const usize);
        let get: extern "system" fn(usize, *mut i32) -> i32 = std::mem::transmute(*((vtable + 56 * 8) as *const usize));
        let mut state = 0i32;
        if get(browser, &mut state) < 0 { 0 } else { state }
    }
}

/// The address the web view is showing (`IWebBrowser2::get_LocationURL`, vtable slot 30).
fn web_view_url() -> String {
    let browser = WEB_BROWSER.load(Ordering::Relaxed);
    if browser == 0 {
        return String::new();
    }
    unsafe {
        let vtable = *(browser as *const usize);
        let get: extern "system" fn(usize, *mut *mut u16) -> i32 = std::mem::transmute(*((vtable + 30 * 8) as *const usize));
        let mut bstr: *mut u16 = std::ptr::null_mut();
        if get(browser, &mut bstr) < 0 || bstr.is_null() {
            return String::new();
        }
        let mut len = 0usize;
        while len < 2048 && *bstr.add(len) != 0 {
            len += 1;
        }
        let text = String::from_utf16_lossy(std::slice::from_raw_parts(bstr, len));
        SysFreeString(bstr);
        text
    }
}

/// `IWebBrowser2::Navigate2(url)` (vtable slot 52); the other arguments are empty VARIANTs.
fn navigate_web_view(url: &str) -> bool {
    let browser = WEB_BROWSER.load(Ordering::Relaxed);
    if browser == 0 {
        return false;
    }
    unsafe {
        let text = wide(url);
        let bstr = SysAllocString(text.as_ptr());
        if bstr.is_null() {
            return false;
        }
        let mut target = [0u8; 16];
        target[0..2].copy_from_slice(&8u16.to_le_bytes()); // VT_BSTR
        target[8..16].copy_from_slice(&(bstr as usize).to_le_bytes());
        let empty = [0u8; 16];
        let vtable = *(browser as *const usize);
        let navigate2: extern "system" fn(usize, *const u8, *const u8, *const u8, *const u8, *const u8) -> i32 = std::mem::transmute(*((vtable + 52 * 8) as *const usize));
        let result = navigate2(browser, target.as_ptr(), empty.as_ptr(), empty.as_ptr(), empty.as_ptr(), empty.as_ptr());
        SysFreeString(bstr);
        if result < 0 {
            log(&format!("purchase web view: Navigate2 returned {:#010x}", result as u32));
        }
        result >= 0
    }
}

/// The web view's own thread: waits for the game window, builds the hidden popup and the web control, then serves show requests.
fn web_view_thread() {
    unsafe {
        // The game window may not exist yet when the helper loads.
        let mut parent = 0isize;
        for _ in 0..240 {
            let _ = centred_on_game(10, 10);
            parent = GAME_HWND.load(Ordering::Relaxed);
            if parent != 0 {
                break;
            }
            Sleep(500);
        }
        if parent == 0 {
            log("purchase web view: NOT available (no game window found)");
            return;
        }
        OleInitialize(std::ptr::null());
        enable_ie11_browser_emulation();
        let atl = LoadLibraryW(wide("atl.dll").as_ptr());
        let init = if atl != 0 { GetProcAddress(atl, b"AtlAxWinInit\0".as_ptr()) } else { 0 };
        let get_control = if atl != 0 { GetProcAddress(atl, b"AtlAxGetControl\0".as_ptr()) } else { 0 };
        if init == 0 || get_control == 0 {
            log("purchase web view: NOT available (atl.dll is missing)");
            return;
        }
        let init: extern "system" fn() -> i32 = std::mem::transmute(init);
        init();
        let class_name = wide("RetroraPurchaseView");
        let instance = GetModuleHandleW(std::ptr::null());
        let black_brush = GetStockObject(4); // BLACK_BRUSH (#000000)
        let class = WndClass { style: 0, proc_: web_popup_proc, class_extra: 0, window_extra: 0, instance, icon: 0, cursor: LoadCursorW(0, 32649), background: black_brush, menu: std::ptr::null(), class_name: class_name.as_ptr() };
        RegisterClassW(&class);
        // WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE ; WS_POPUP (shown later)
        let popup = CreateWindowExW(0x0000_0008 | 0x0000_0080 | 0x0800_0000, class_name.as_ptr(), wide("").as_ptr(), 0x8000_0000, 0, 0, VIEW_W, VIEW_H, parent, 0, instance, std::ptr::null());
        if popup == 0 {
            log("purchase web view: NOT available (the popup window could not be created)");
            return;
        }
        // IMPORTANT: `AtlAxWin` interprets `"mshtml:..."` as a bare `IHTMLDocument2` (NOT `IWebBrowser2`),
        // causing `QueryInterface(IID_IWebBrowser2)` to fail with `E_NOINTERFACE` and disabling the Insert
        // admin panel. Create the host with `"about:blank"` (or `"Shell.Explorer"` fallback) so ATL always
        // instantiates a real `IWebBrowser2` control; the black `WM_ERASEBKGND` brush + readyState wait
        // already prevent any white flash.
        let get: extern "system" fn(isize, *mut usize) -> i32 = std::mem::transmute(get_control);
        // IID_IWebBrowser2 {D30C1661-CDAF-11D0-8A3E-00C04FC9E26E}
        let iid: [u8; 16] = [0x61, 0x16, 0x0c, 0xd3, 0xaf, 0xcd, 0xd0, 0x11, 0x8a, 0x3e, 0x00, 0xc0, 0x4f, 0xc9, 0xe2, 0x6e];
        let mut view = 0isize;
        let mut browser = 0usize;
        for prog_or_url in ["about:blank", "Shell.Explorer"] {
            let candidate = CreateWindowExW(
                0,
                wide("AtlAxWin").as_ptr(),
                wide(prog_or_url).as_ptr(),
                0x4000_0000 | 0x1000_0000,
                0,
                0,
                VIEW_W,
                VIEW_H,
                popup,
                0,
                instance,
                std::ptr::null(),
            );
            if candidate == 0 {
                continue;
            }
            let mut unknown = 0usize;
            if get(candidate, &mut unknown) >= 0 && unknown != 0 {
                let vtable = *(unknown as *const usize);
                let query: extern "system" fn(usize, *const u8, *mut usize) -> i32 = std::mem::transmute(*(vtable as *const usize));
                let mut cand_browser = 0usize;
                if query(unknown, iid.as_ptr(), &mut cand_browser) >= 0 && cand_browser != 0 {
                    view = candidate;
                    browser = cand_browser;
                    break;
                }
            }
        }
        if view == 0 || browser == 0 {
            log("purchase web view: NOT available (IWebBrowser2 was refused)");
            std::thread::spawn(fetch_admin_key);
            return;
        }
        // Quiet: no script-error dialogs (put_Silent, vtable slot 60).
        let bvt = *(browser as *const usize);
        let put_silent: extern "system" fn(usize, i16) -> i32 = std::mem::transmute(*((bvt + 60 * 8) as *const usize));
        put_silent(browser, -1);
        WEB_POPUP.store(popup, Ordering::Relaxed);
        WEB_BROWSER.store(browser, Ordering::Relaxed);
        WEB_THREAD.store(GetCurrentThreadId(), Ordering::Relaxed);
        WEB_READY.store(true, Ordering::Relaxed);
        std::thread::spawn(fetch_admin_key);
        log(&format!("purchase web view: ready (popup {popup:#x}, control {view:#x}, game window {parent:#x})"));
        let mut msg = std::mem::zeroed::<WinMsg>();
        while GetMessageW(&mut msg, 0, 0, 0) > 0 {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}

fn start_web_view_thread() {
    std::thread::spawn(web_view_thread);
}

/// Asks the web view to show `url`. `false` (and a log line) when the view is not available on this machine.
fn show_web_view(url: &str) -> bool {
    if !WEB_READY.load(Ordering::Relaxed) {
        log("purchase web view: not ready, the confirmation is not shown");
        return false;
    }
    *WEB_URL.lock().unwrap_or_else(|p| p.into_inner()) = url.to_string();
    unsafe { PostMessageW(WEB_POPUP.load(Ordering::Relaxed), WM_SHOW_PURCHASE, 0, 0) != 0 }
}

unsafe fn install_purchase_flow(module: usize) -> Result<(), String> {
    unsafe {
        // push rbp; push rbx; push rsi; push rdi; push r12; push r13; push r14; push r15; lea rbp,[rsp-0x3c8]
        const HEAD: [u8; 21] = [0x40, 0x55, 0x53, 0x56, 0x57, 0x41, 0x54, 0x41, 0x55, 0x41, 0x56, 0x41, 0x57, 0x48, 0x8d, 0xac, 0x24, 0x38, 0xfc, 0xff, 0xff];
        const FLOW_HEAD: [u8; 16] = [0x40,0x55,0x53,0x57,0x41,0x54,0x41,0x56,0x48,0x8d,0xac,0x24,0x80,0xf8,0xff,0xff];
        const COOKIE_HEAD: [u8; 14] = [0x0f,0xb6,0x12,0xe9,0xa8,0xfb,0xff,0xff,0xcc,0xcc,0xcc,0xcc,0xcc,0xcc];
        let target = module + 0x3c6c7c0;
        let flow = module + 0x3bc66f0;
        let cookie = module + 0x3bc0e60;
        if read_bytes(target, HEAD.len()) != HEAD || read_bytes(flow, FLOW_HEAD.len()) != FLOW_HEAD || read_bytes(cookie, COOKIE_HEAD.len()) != COOKIE_HEAD {
            return Err("not the 1.8.1 client".into());
        }
        with_other_threads_suspended(|| {
            REAL_CHECKOUT_COOKIE_RESULT.store(module + 0x3bc0a10, Ordering::Relaxed);
            detour(cookie, COOKIE_HEAD.len(), checkout_cookie_result as usize)?;
            FLOW_B.store(detour(flow, FLOW_HEAD.len(), flow_b as usize)?, Ordering::Relaxed);
            REAL_INITIATE.store(detour(target, HEAD.len(), initiate_purchase_wrapper as usize)?, Ordering::Relaxed);
            Ok::<(), String>(())
        })?;
        Ok(())
    }
}

unsafe fn install_net_trace(module: usize) -> Result<(), String> {
    unsafe {
        let slot = (module + SNA_SLOT_RVA) as *mut usize;
        let original = *slot;
        // The slot must point into the module's code; otherwise this is a different build.
        let probe = module + 0x22bfa40;
        if original != probe {
            return Err(format!("slot holds {original:#x}, expected {probe:#x}: not the 1.8.1 client"));
        }
        let mut old = 0u32;
        if VirtualProtect(slot as *mut c_void, 8, 0x04, &mut old) == 0 {
            return Err("could not make the vtable writable".into());
        }
        REAL_SNA.store(original, Ordering::Relaxed);
        *slot = serialize_new_actor_wrapper as usize;
        VirtualProtect(slot as *mut c_void, 8, old, &mut old);
        let slot2 = (module + RB_SLOT_RVA) as *mut usize;
        let original2 = *slot2;
        if original2 != module + 0x213df80 {
            return Err(format!("ReceivedBunch slot holds {original2:#x}"));
        }
        if VirtualProtect(slot2 as *mut c_void, 8, 0x04, &mut old) == 0 {
            return Err("could not make the second vtable writable".into());
        }
        REAL_RB.store(original2, Ordering::Relaxed);
        *slot2 = received_bunch_wrapper as usize;
        VirtualProtect(slot2 as *mut c_void, 8, old, &mut old);
        let tramp = detour(module + 0x213f780, 15, received_next_bunch_wrapper as usize)?;
        REAL_RNB.store(tramp, Ordering::Relaxed);
        REAL_RCBP.store(detour(module + 0x213a520, 15, read_content_block_payload_wrapper as usize)?, Ordering::Relaxed);
        REAL_RCBH.store(detour(module + 0x2139920, 15, read_content_block_header_wrapper as usize)?, Ordering::Relaxed);
        THE_MODULE.store(module, Ordering::Relaxed);
        REAL_CNC.store(detour(module + 0x13c6d90, 18, class_net_cache_wrapper as usize)?, Ordering::Relaxed);
        REAL_RP.store(detour(module + 0x23e8400, 15, receive_properties_wrapper as usize)?, Ordering::Relaxed);
        REAL_HIDE.store(detour(module + 0x89d770, 15, hide_loading_screen_wrapper as usize)?, Ordering::Relaxed);
        REAL_SHOW.store(detour(module + 0x609670, 16, should_show_loading_wrapper as usize)?, Ordering::Relaxed);
        if std::env::var("RETRORA_TRACE_JUMP").as_deref() == Ok("1") {
            // 16 bytes: the detour writes a 14-byte jump, so it must replace at least that many bytes of whole instructions.
            REAL_CJI.store(detour(module + 0x2658580, 16, can_jump_internal_thunk as usize)?, Ordering::Relaxed);
            // The Athena pawn's CanJumpInternal_Implementation (vtable 0x4081528 slot 0x750): 18 bytes of whole instructions.
            REAL_CANJUMP.store(detour(module + 0x7e9890, 18, can_jump_wrapper as usize)?, Ordering::Relaxed);
            log("jump trace installed");
        }
        if std::env::var("RETRORA_DUMP_CLASSES").as_deref() == Ok("1") {
            std::thread::spawn(|| {
                unsafe { Sleep(60_000) };
                dump_classes();
            });
        }
        Ok(())
    }
}

#[link(name = "crypt32")]
unsafe extern "system" {
    fn CertOpenStore(provider: usize, encoding: u32, crypt_provider: usize, flags: u32, para: *const c_void) -> isize;
    fn CertEnumCertificatesInStore(store: isize, previous: *const c_void) -> *const c_void;
    fn CertAddCertificateContextToStore(store: isize, context: *const c_void, disposition: u32, added: *mut *const c_void) -> i32;
    fn CertAddEncodedCertificateToStore(store: isize, encoding: u32, data: *const u8, len: u32, disposition: u32, added: *mut *const c_void) -> i32;
    fn CertCloseStore(store: isize, flags: u32) -> i32;
    fn CertAddStoreToCollection(collection: isize, sibling: isize, update_flags: u32, priority: u32) -> i32;
    fn CryptStringToBinaryA(text: *const u8, len: u32, flags: u32, out: *mut u8, out_len: *mut u32, skip: *mut u32, used: *mut u32) -> i32;
}

static REAL_OPEN_SYSTEM_STORE: AtomicUsize = AtomicUsize::new(0);

fn server_certificate_dir() -> std::path::PathBuf {
    let base = std::env::var_os("RETRORA_CONFIG_DIR")
        .map(std::path::PathBuf::from)
        .or_else(|| std::env::var_os("APPDATA").map(|d| std::path::PathBuf::from(d).join("Retrora")))
        .unwrap_or_default();
    base.join("og-certs")
}

/// Prefer the local CA (`og-ca.crt`) so OpenSSL / Crypt32 treat Retrora as a trust *anchor*. Fall back to the
/// leaf (`og-server.crt`) for installs that have not regenerated certs yet.
///
/// When the winsock redirect targets the hosted backend (`RETRORA_REDIRECT_HOST=eu.retrora.org`), chat on
/// port 8453 presents the EU OG leaf. That leaf is signed by this CA, and its names include
/// `*.ol.epicgames.com`, which is the hostname the 28.01 XMPP websocket still dials.
pub(crate) fn server_certificate_file() -> std::path::PathBuf {
    let dir = server_certificate_dir();
    if redirect_is_hosted() {
        let hosted = dir.join("og-hosted.crt");
        if std::fs::write(&hosted, include_str!("../../deploy/vps/og-eu-ca.crt")).is_ok() {
            return hosted;
        }
    }
    let ca = dir.join("og-ca.crt");
    if ca.is_file() {
        ca
    } else {
        dir.join("og-server.crt")
    }
}

fn redirect_is_hosted() -> bool {
    let host = std::env::var("RETRORA_REDIRECT_HOST").unwrap_or_default();
    let host = host.trim().to_ascii_lowercase();
    !host.is_empty()
        && host != "127.0.0.1"
        && host != "localhost"
        && host != "::1"
        && host != "[::1]"
}

fn server_certificate_der() -> Result<Vec<u8>, String> {
    const BASE64_WITH_HEADER: u32 = 0;
    let path = server_certificate_file();
    let pem = std::fs::read(&path).map_err(|e| format!("{} could not be read ({e})", path.display()))?;
    unsafe {
        let mut len = 0u32;
        let null = std::ptr::null_mut();
        if CryptStringToBinaryA(pem.as_ptr(), pem.len() as u32, BASE64_WITH_HEADER, null, &mut len, null as *mut u32, null as *mut u32) == 0 || len == 0 {
            return Err(format!("{} is not a PEM certificate", path.display()));
        }
        let mut der = vec![0u8; len as usize];
        if CryptStringToBinaryA(pem.as_ptr(), pem.len() as u32, BASE64_WITH_HEADER, der.as_mut_ptr(), &mut len, null as *mut u32, null as *mut u32) == 0 {
            return Err(format!("{} is not a PEM certificate", path.display()));
        }
        der.truncate(len as usize);
        Ok(der)
    }
}

unsafe fn encoded_certificate<'a>(context: *const c_void) -> &'a [u8] {
    unsafe {
        let data = *((context as usize + 8) as *const *const u8);
        let len = *((context as usize + 16) as *const u32) as usize;
        if data.is_null() { &[] } else { std::slice::from_raw_parts(data, len) }
    }
}

fn base64_pem(der: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut b64 = String::with_capacity((der.len() + 2) / 3 * 4);
    for chunk in der.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = if chunk.len() > 1 { chunk[1] as u32 } else { 0 };
        let b2 = if chunk.len() > 2 { chunk[2] as u32 } else { 0 };
        let n = (b0 << 16) | (b1 << 8) | b2;
        b64.push(TABLE[((n >> 18) & 0x3f) as usize] as char);
        b64.push(TABLE[((n >> 12) & 0x3f) as usize] as char);
        b64.push(if chunk.len() > 1 { TABLE[((n >> 6) & 0x3f) as usize] as char } else { '=' });
        b64.push(if chunk.len() > 2 { TABLE[(n & 0x3f) as usize] as char } else { '=' });
    }
    let mut out = String::with_capacity(b64.len() + b64.len() / 64 + 64);
    out.push_str("-----BEGIN CERTIFICATE-----\n");
    for line in b64.as_bytes().chunks(64) {
        if let Ok(s) = std::str::from_utf8(line) {
            out.push_str(s);
            out.push('\n');
        }
    }
    out.push_str("-----END CERTIFICATE-----\n");
    out
}

/// Export all Windows ROOT store certificates (including ISRG Root X1 for Let's Encrypt) as PEM
/// so OpenSSL/libcurl builds (`12.41` / `28.01`) keep trusting public hosts alongside Retrora Local CA.
pub(crate) fn windows_root_certificates_pem(skip_der: &[u8]) -> Vec<u8> {
    const SYSTEM_STORE_PROVIDER_W: usize = 10;
    const CURRENT_USER_READONLY: u32 = 0x0001_8000;
    const LOCAL_MACHINE_READONLY: u32 = 0x0002_8000;
    let name: Vec<u16> = "ROOT\0".encode_utf16().collect();
    let mut seen: std::collections::HashSet<Vec<u8>> = std::collections::HashSet::new();
    if !skip_der.is_empty() {
        seen.insert(skip_der.to_vec());
    }
    let mut out = Vec::with_capacity(96 * 1024);
    unsafe {
        for flags in [LOCAL_MACHINE_READONLY, CURRENT_USER_READONLY] {
            let store = CertOpenStore(SYSTEM_STORE_PROVIDER_W, 0, 0, flags, name.as_ptr() as *const c_void);
            if store == 0 {
                continue;
            }
            let mut context = CertEnumCertificatesInStore(store, std::ptr::null());
            while !context.is_null() {
                let encoding = *(context as *const u32);
                if (encoding & 1) != 0 {
                    let der = encoded_certificate(context);
                    if !der.is_empty() && der.len() < 65_536 && der[0] == 0x30 && seen.insert(der.to_vec()) {
                        out.extend_from_slice(base64_pem(der).as_bytes());
                    }
                }
                context = CertEnumCertificatesInStore(store, context);
            }
            CertCloseStore(store, 0);
        }
    }
    out
}

unsafe fn root_with_server_certificate(system: isize) -> Result<isize, String> {
    const MEMORY_PROVIDER: usize = 2;
    const COLLECTION_PROVIDER: usize = 11;
    const ADD_ALWAYS: u32 = 4;
    const ADD_REPLACE_EXISTING: u32 = 3;
    const X509_AND_PKCS7: u32 = 0x0001_0001;
    let der = server_certificate_der()?;
    let add_ours = std::env::var("RETRORA_NO_CERT_TRUST").as_deref() != Ok("1");
    unsafe {
        let copy = CertOpenStore(MEMORY_PROVIDER, 0, 0, 0, std::ptr::null());
        if copy == 0 {
            return Err("no memory store could be made".into());
        }
        let (mut copied, mut skipped) = (0usize, 0usize);
        let mut context = CertEnumCertificatesInStore(system, std::ptr::null());
        while !context.is_null() {
            if encoded_certificate(context) == der.as_slice() {
                skipped += 1;
            } else if CertAddCertificateContextToStore(copy, context, ADD_ALWAYS, std::ptr::null_mut()) != 0 {
                copied += 1;
            }
            context = CertEnumCertificatesInStore(system, context);
        }
        if add_ours && CertAddEncodedCertificateToStore(copy, X509_AND_PKCS7, der.as_ptr(), der.len() as u32, ADD_REPLACE_EXISTING, std::ptr::null_mut()) == 0 {
            CertCloseStore(copy, 0);
            return Err(format!("{} was not accepted as a certificate", server_certificate_file().display()));
        }
        let collection = CertOpenStore(COLLECTION_PROVIDER, 0, 0, 0, std::ptr::null());
        if collection == 0 || CertAddStoreToCollection(collection, copy, 0, 0) == 0 {
            if collection != 0 {
                CertCloseStore(collection, 0);
            }
            CertCloseStore(copy, 0);
            return Err("no collection store could be made".into());
        }
        CertCloseStore(system, 0);
        log(&format!(
            "certificate: the game's root list is {copied} root(s) from Windows{} {}",
            if skipped > 0 { format!(" (its copy of Retrora's certificate left out, {skipped})") } else { String::new() },
            if add_ours { "plus Retrora's server certificate; Windows' store is unchanged" } else { "WITHOUT Retrora's certificate (RETRORA_NO_CERT_TRUST=1)" },
        ));
        Ok(collection)
    }
}

extern "system" fn open_system_store_wrapper(crypt_provider: usize, name: *const u16) -> isize {
    let real: extern "system" fn(usize, *const u16) -> isize = unsafe { std::mem::transmute(REAL_OPEN_SYSTEM_STORE.load(Ordering::Relaxed)) };
    let store = real(crypt_provider, name);
    if store == 0 || name.is_null() {
        return store;
    }
    let mut units = Vec::new();
    unsafe {
        while units.len() < 64 && *name.add(units.len()) != 0 {
            units.push(*name.add(units.len()));
        }
    }
    if !String::from_utf16_lossy(&units).eq_ignore_ascii_case("ROOT") {
        return store;
    }
    match unsafe { root_with_server_certificate(store) } {
        Ok(copy) => copy,
        Err(e) => {
            log(&format!("certificate: {e}; the game uses Windows' root list as it is"));
            store
        }
    }
}

fn install_root_trust() {
    let exe = unsafe { GetModuleHandleW(std::ptr::null()) } as usize;
    if let Ok(original) = unsafe { hook_import(exe, "crypt32.dll", "CertOpenSystemStoreW", open_system_store_wrapper as usize) } {
        REAL_OPEN_SYSTEM_STORE.store(original, Ordering::Relaxed);
        ROOT_TRUST.store(true, Ordering::Relaxed);
    }
}

static ROOT_TRUST: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

// ---- The Epic Games Launcher is never opened ------------------------------------------------------------------------------
//
// With the Epic Games Launcher installed (its `com.epicgames.launcher:` link handler registered), 1.8.1 hands a V-Bucks purchase
// to it (`LauncherPlatformWindows`: `com.epicgames.launcher://%s`) instead of its own checkout window, which is what Retrora's
// checkout fills. The owner's other PC has that launcher (it runs current Fortnite): "it launched another thing, vbucks didn't
// work" (2026-10-30), while this PC, without it, buys V-Bucks in the game. So the game is told the handler is not there
// (`RegOpenKeyExW` on any key naming it answers ERROR_FILE_NOT_FOUND) and any `com.epicgames.launcher:` link it tries to open
// is refused (`ShellExecuteW`/`ShellExecuteExW`). Nothing else in the registry or the shell is touched.

static REAL_REG_OPEN: AtomicUsize = AtomicUsize::new(0);
static REAL_SHELL_EXECUTE: AtomicUsize = AtomicUsize::new(0);
static REAL_SHELL_EXECUTE_EX: AtomicUsize = AtomicUsize::new(0);
static EPIC_LAUNCHER_HIDDEN_LOGGED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Whether a registry key or a link names the Epic Games Launcher's link handler.
fn names_epic_launcher(text: &str) -> bool {
    text.to_ascii_lowercase().contains("com.epicgames.launcher")
}

/// A NUL-terminated UTF-16 string, or empty for null (at most 4096 units).
unsafe fn wide_text(p: *const u16) -> String {
    if p.is_null() {
        return String::new();
    }
    unsafe {
        let mut n = 0;
        while n < 4096 && *p.add(n) != 0 {
            n += 1;
        }
        String::from_utf16_lossy(std::slice::from_raw_parts(p, n))
    }
}

extern "system" fn reg_open_key_ex_w(key: isize, sub_key: *const u16, options: u32, sam: u32, result: *mut isize) -> i32 {
    let name = unsafe { wide_text(sub_key) };
    if names_epic_launcher(&name) {
        if !EPIC_LAUNCHER_HIDDEN_LOGGED.swap(true, Ordering::Relaxed) {
            log(&format!("epic launcher: the game asked for {name}; told it is not installed (purchases stay in the game)"));
        }
        return 2; // ERROR_FILE_NOT_FOUND
    }
    let real: extern "system" fn(isize, *const u16, u32, u32, *mut isize) -> i32 = unsafe { std::mem::transmute(REAL_REG_OPEN.load(Ordering::Relaxed)) };
    real(key, sub_key, options, sam, result)
}

extern "system" fn shell_execute_w(window: isize, verb: *const u16, file: *const u16, params: *const u16, dir: *const u16, show: i32) -> isize {
    let target = unsafe { wide_text(file) };
    if names_epic_launcher(&target) {
        log(&format!("epic launcher: refused to open {target}"));
        return 2; // SE_ERR_FNF: 32 or less is a failure
    }
    let real: extern "system" fn(isize, *const u16, *const u16, *const u16, *const u16, i32) -> isize =
        unsafe { std::mem::transmute(REAL_SHELL_EXECUTE.load(Ordering::Relaxed)) };
    real(window, verb, file, params, dir, show)
}

extern "system" fn shell_execute_ex_w(info: *mut c_void) -> i32 {
    // SHELLEXECUTEINFOW: cbSize 0, fMask 4, hwnd 8, lpVerb 16, lpFile 24.
    let target = if info.is_null() { String::new() } else { unsafe { wide_text(*((info as usize + 24) as *const *const u16)) } };
    if names_epic_launcher(&target) {
        log(&format!("epic launcher: refused to open {target}"));
        return 0;
    }
    let real: extern "system" fn(*mut c_void) -> i32 = unsafe { std::mem::transmute(REAL_SHELL_EXECUTE_EX.load(Ordering::Relaxed)) };
    real(info)
}

/// Installs the three wrappers in the game's imports (`RETRORA_ALLOW_EPIC_LAUNCHER=1` leaves them out).
fn install_epic_launcher_block() {
    if std::env::var("RETRORA_ALLOW_EPIC_LAUNCHER").as_deref() == Ok("1") {
        return;
    }
    let exe = unsafe { GetModuleHandleW(std::ptr::null()) } as usize;
    let hooks: [(&str, &str, usize, &AtomicUsize); 3] = [
        ("advapi32.dll", "RegOpenKeyExW", reg_open_key_ex_w as usize, &REAL_REG_OPEN),
        ("shell32.dll", "ShellExecuteW", shell_execute_w as usize, &REAL_SHELL_EXECUTE),
        ("shell32.dll", "ShellExecuteExW", shell_execute_ex_w as usize, &REAL_SHELL_EXECUTE_EX),
    ];
    let mut done = Vec::new();
    for (dll, function, wrapper, real) in hooks {
        match unsafe { hook_import(exe, dll, function, wrapper) } {
            Ok(original) => {
                real.store(original, Ordering::Relaxed);
                done.push(function);
            }
            Err(e) => log(&format!("epic launcher: {function} not wrapped ({e})")),
        }
    }
    log(&format!("epic launcher: kept out ({})", done.join(", ")));
}

/// Loads the original DLL (if there is one) and finds its four functions, once.
///
/// A build that ships no `xinput1_3.dll` (1.8.1 in 64-bit) has no original to set aside, and every controller then read as
/// unplugged, the Steam Deck's included. So without one the calls go to Windows' own `xinput1_4.dll` (Windows 8 and later,
/// and built into Proton and Wine), found by name, as its ordinals are not promised to be 1.3's.
fn forward_setup() {
    let original = own_dir().join("xinput1_3_orig.dll");
    if original.is_file() {
        let h = unsafe { LoadLibraryW(wide(&original.to_string_lossy()).as_ptr()) };
        if h != 0 {
            REAL.store(h, Ordering::Relaxed);
            // The original is called by ordinal too: 2 = XInputGetState, 3 = SetState, 4 = GetCapabilities, 5 = Enable.
            for (slot, ordinal) in [(&GET_STATE, 2usize), (&SET_STATE, 3), (&GET_CAPS, 4), (&ENABLE, 5)] {
                slot.store(unsafe { GetProcAddress(h, ordinal as *const u8) }, Ordering::Relaxed);
            }
            return;
        }
    }
    let h = unsafe { LoadLibraryW(wide("xinput1_4.dll").as_ptr()) };
    if h == 0 {
        return;
    }
    REAL.store(h, Ordering::Relaxed);
    for (slot, name) in [(&GET_STATE, &b"XInputGetState\0"[..]), (&SET_STATE, b"XInputSetState\0"), (&GET_CAPS, b"XInputGetCapabilities\0"), (&ENABLE, b"XInputEnable\0")] {
        slot.store(unsafe { GetProcAddress(h, name.as_ptr()) }, Ordering::Relaxed);
    }
}

#[unsafe(no_mangle)]
pub extern "system" fn XInputGetState(user: u32, state: *mut c_void) -> u32 {
    // The game polls this every frame on its own thread, which is the one safe place to ask the engine to
    // do something. Armed only in host mode, and it fires once.
    maybe_run_host_command();
    modern::maybe_tick_game_thread();
    match GET_STATE.load(Ordering::Relaxed) {
        0 => NOT_CONNECTED,
        f => unsafe { std::mem::transmute::<usize, extern "system" fn(u32, *mut c_void) -> u32>(f)(user, state) },
    }
}

#[unsafe(no_mangle)]
pub extern "system" fn XInputSetState(user: u32, vibration: *mut c_void) -> u32 {
    match SET_STATE.load(Ordering::Relaxed) {
        0 => NOT_CONNECTED,
        f => unsafe { std::mem::transmute::<usize, extern "system" fn(u32, *mut c_void) -> u32>(f)(user, vibration) },
    }
}

#[unsafe(no_mangle)]
pub extern "system" fn XInputGetCapabilities(user: u32, flags: u32, caps: *mut c_void) -> u32 {
    match GET_CAPS.load(Ordering::Relaxed) {
        0 => NOT_CONNECTED,
        f => unsafe { std::mem::transmute::<usize, extern "system" fn(u32, u32, *mut c_void) -> u32>(f)(user, flags, caps) },
    }
}

#[unsafe(no_mangle)]
pub extern "system" fn XInputEnable(enable: i32) {
    let f = ENABLE.load(Ordering::Relaxed);
    if f != 0 {
        unsafe { std::mem::transmute::<usize, extern "system" fn(i32)>(f)(enable) }
    }
}

fn is_browser_subprocess(path: &str) -> bool {
    path.rsplit(['\\', '/']).next().is_some_and(|name| name.eq_ignore_ascii_case("UnrealCEFSubProcess.exe"))
}

/// The helper's own work, on its own thread (never inside `DllMain`, where the loader lock is held).
fn helper_main() {
    // The release build aborts on a panic (`panic = "abort"`), which ends the game at once with no crash report and no
    // Windows dump. Whatever the panic said goes to retrora-helper.log first, so the launcher's crash report carries it.
    std::panic::set_hook(Box::new(|info| {
        let place = info.location().map(|l| format!(" at {}:{}", l.file(), l.line())).unwrap_or_default();
        let what = info.payload().downcast_ref::<&str>().map(|s| s.to_string()).or_else(|| info.payload().downcast_ref::<String>().cloned()).unwrap_or_default();
        log(&format!("helper panic{place}: {what} (the game is closed by it)"));
    }));
    let exe = unsafe { GetModuleHandleW(std::ptr::null()) };
    log(&format!(
        "retrora-helper {} loaded in process {}: game {} at module base {:#x}; xinput forward: {}",
        env!("CARGO_PKG_VERSION"),
        unsafe { GetCurrentProcessId() },
        module_path(exe),
        exe,
        match REAL.load(Ordering::Relaxed) {
            0 => "none (no controller input)",
            _ if own_dir().join("xinput1_3_orig.dll").is_file() => "to xinput1_3_orig.dll",
            _ => "to Windows' xinput1_4.dll",
        },
    ));
    if std::env::var("RETRORA_PUBLIC_ONLINE").as_deref() == Ok("1") {
        if !rac_service_running() {
            log("RAC: Retrora Anti-Cheat heartbeat is missing; public online launch denied");
            std::process::exit(65);
        }
        log("RAC: Retrora Anti-Cheat heartbeat is live");
    }
    if is_browser_subprocess(&module_path(exe)) {
        log("browser subprocess: game patches are skipped");
        return;
    }
    retrora_settings::maybe_start();
    // A build that redirects inside libcurl instead of by rewritten hostnames: Unreal Engine 5 (Winterfest 2023 is 28.01), and any
    // build with domain pinning (Chapter 2 on, e.g. 12.41 / 13.40), whose hostnames the launcher leaves as Epic's so the pinning
    // check passes. None of the 1.8.1 patches apply to either; the requests go to Retrora through `modern.rs`.
    if modern::release_major(exe as usize).is_some_and(|season| season >= modern::MODERN_FROM) || modern::has_domain_pinning(exe as usize) {
        if std::env::var("RETRORA_NO_ADMIN_PANEL").as_deref() != Ok("1") {
            start_web_view_thread();
        }
        modern::main(exe as usize);
        return;
    }
    if ROOT_TRUST.load(Ordering::Relaxed) {
        log(&format!("certificate: the game reads Windows' root store, so it is given Retrora's certificate from {}; nothing else is changed in this client", server_certificate_file().display()));
        return;
    }
    if std::env::var("RETRORA_NO_IME_FIX").as_deref() != Ok("1") {
        match unsafe { install_ime_thread_fix(exe as usize) } {
            Ok(()) => log("loading: cross-thread IME context guard installed"),
            Err(error) => log(&format!("loading: IME context guard not installed ({error})")),
        }
    }
    if std::env::var("RETRORA_NO_TEXT_FIX").as_deref() != Ok("1") {
        match unsafe { install_text_fix(exe as usize) } {
            Ok(()) => log("text fix installed (price and infinity)"),
            Err(e) => log(&format!("text fix not installed ({e})")),
        }
        match unsafe { install_purchase_flow(exe as usize) } {
            Ok(()) => log("purchase: original native flow with Retrora checkout preparation installed"),
            Err(error) => log(&format!("purchase flow preparation not installed ({error})")),
        }
        if std::env::var("RETRORA_TRACE_FLOW").as_deref() == Ok("1") {
            match unsafe { install_flow_trace(exe as usize) } {
                Ok(()) => log("flow trace installed"),
                Err(e) => log(&format!("flow trace not installed ({e})")),
            }
        }
        if std::env::var("RETRORA_TRACE_MENU").as_deref() == Ok("1") {
            match unsafe { install_menu_trace(exe as usize) } {
                Ok(()) => log("menu trace installed"),
                Err(e) => log(&format!("menu trace not installed ({e})")),
            }
        }
        if std::env::var("RETRORA_TRACE_REGION").as_deref() == Ok("1") {
            match unsafe { install_region_trace(exe as usize) } {
                Ok(()) => log("region trace installed"),
                Err(e) => log(&format!("region trace not installed ({e})")),
            }
        }
        if std::env::var("RETRORA_NO_REGION_BIAS").as_deref() != Ok("1") {
            match unsafe { install_region_bias(exe as usize) } {
                Ok(()) => log("matchmaking region: Europe is the region the game uses"),
                Err(e) => log(&format!("matchmaking region patch not installed ({e})")),
            }
        }
        if std::env::var("RETRORA_TRACE_NET").as_deref() != Ok("1") {
            if let Err(e) = unsafe { install_loading_suppress(exe as usize) } {
                log(&format!("loading screen hook not installed ({e})"));
            }
        }
        start_web_view_thread();
        match unsafe { install_controller_capture(exe as usize) } {
            Ok(()) => log("profile refresh: the front-end controller is captured"),
            Err(e) => log(&format!("profile refresh not installed ({e})")),
        }
        match unsafe { install_text_ref_fix(exe as usize) } {
            Ok(()) => log("text fix (by reference) installed"),
            Err(e) => log(&format!("text fix (by reference) not installed ({e})")),
        }
    }
    if std::env::var("RETRORA_TRACE_NET").as_deref() != Ok("1") && std::env::var("RETRORA_NO_MATCH_SUPPORT").as_deref() != Ok("1") {
        match unsafe { install_match_support(exe as usize) } {
            Ok(()) => log("match support installed"),
            Err(e) => log(&format!("match support not installed ({e})")),
        }
        if std::env::var("RETRORA_NO_LOADING_BAR").as_deref() != Ok("1") {
            match unsafe { install_loading_bar(exe as usize) } {
                Ok(()) => log("loading bar: the match loading screen measures the island's levels"),
                Err(e) => log(&format!("loading bar not installed ({e})")),
            }
        }
        // The class dump also works with match support (the net trace starts its own): `RETRORA_DUMP_CLASSES=1`.
        if std::env::var("RETRORA_DUMP_CLASSES").as_deref() == Ok("1") && THE_MODULE.load(Ordering::Relaxed) != 0 {
            std::thread::spawn(|| {
                unsafe { Sleep(60_000) };
                dump_classes();
            });
        }
    }
    if std::env::var("RETRORA_TRACE_NET").as_deref() == Ok("1") {
        match unsafe { install_net_trace(exe as usize) } {
            Ok(()) => log("net trace: SerializeNewActor is wrapped"),
            Err(e) => log(&format!("net trace not installed: {e}")),
        }
    }
    // The store patch (user-approved) is OFF by default: in the first live test (1.8.1, 2026-10-04) the
    // purchase panel then spun for good instead of closing, which is worse than "cancelled". It stays
    // available with RETRORA_PURCHASE_PATCH=1 for the next step (find what closes the panel).
    if std::env::var("RETRORA_PURCHASE_PATCH").as_deref() == Ok("1") {
        match unsafe { patch_purchase_flow(exe as usize) } {
            Ok(at) => log(&format!("store patch applied at {at:#x}: a finished purchase flow now reports success")),
            Err(e) => log(&format!("store patch not applied ({e}); the game is unchanged")),
        }
    }
    match unsafe { hook_import(exe as usize, "user32.dll", "PeekMessageW", peek_message_w as usize) } {
        Ok(original) => { REAL_PEEK.store(original, Ordering::Relaxed); }
        Err(error) => log(&format!("game message hook not installed: {error}")),
    }
    // Host mode: only when the launcher started the game with `-RetroraHost`. The one command the helper
    // can ever run is `HOST_COMMAND`; nothing read from a file, the network or the environment can change it.
    if !command_line().contains("-RetroraHost") && std::env::var("RETRORA_HOST").as_deref() != Ok("1") {
        log("normal start (no -RetroraHost / RETRORA_HOST=1): the engine is left alone");
        return;
    }
    if std::env::var("RETRORA_HOST_OBSERVE").as_deref() != Ok("0") {
        let delay = std::env::var("RETRORA_HOST_DELAY").ok().and_then(|v| v.parse::<u64>().ok()).unwrap_or(HOST_DELAY_SECONDS as u64);
        match unsafe { install_exec_hook(exe as usize) } {
            Ok(at) => {
                EXEC_AT.store(at, Ordering::Relaxed);
                HOST_ARMED_AT.store(now_ms() + (delay as usize) * 1000, Ordering::Relaxed);
                log(&format!("hooked UEngine::Exec at {at:#x}: its first natural call gives the engine and world; the command runs {delay} s after start"));
            }
            Err(e) => log(&format!("could not hook Exec: {e}")),
        }
        return;
    }
    let delay = std::env::var("RETRORA_HOST_DELAY").ok().and_then(|v| v.parse::<u32>().ok()).unwrap_or(HOST_DELAY_SECONDS);
    log(&format!("host mode: will look for the engine {delay} s after start"));
    unsafe { Sleep(delay * 1000) };
    match unsafe { locate_exec(exe as usize) } {
        Ok(at) => EXEC_AT.store(at, Ordering::Relaxed),
        Err(e) => {
            log(&format!("UEngine::Exec was not found ({e}); nothing was changed"));
            return;
        }
    }
    match unsafe { find_engine_and_world(exe as usize) } {
        Ok((engine, world)) => {
            log(&format!("engine object {engine:#x}, world {world:#x}; the command runs on the game thread at its next input poll"));
            WORLD.store(world, Ordering::Relaxed);
            ENGINE.store(engine, Ordering::Relaxed);
        }
        Err(e) => log(&format!("the engine object was not found ({e}); nothing was changed")),
    }
}

static ENGINE: AtomicUsize = AtomicUsize::new(0);
static GAME_THREAD: AtomicUsize = AtomicUsize::new(0);
static REAL_PEEK: AtomicUsize = AtomicUsize::new(0);
static POLLS: AtomicUsize = AtomicUsize::new(0);
static CAPTURED_THIS: AtomicUsize = AtomicUsize::new(0);
static CAPTURED_WORLD: AtomicUsize = AtomicUsize::new(0);
static CAPTURED_WORLD_VT: AtomicUsize = AtomicUsize::new(0);
static CAPTURED_WORLD_NAME: AtomicUsize = AtomicUsize::new(0);
static HOST_ARMED_AT: AtomicUsize = AtomicUsize::new(0);

static SCAN_STARTED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Runs the host command once, on the game thread, when the engine has been captured and the delay is over.
/// If the game never called `UEngine::Exec` itself by then (it does so only for some saved settings), the engine and
/// world are found by a memory scan on a helper thread instead (`find_engine_and_world`, world named by
/// `RETRORA_HOST_WORLD_NAME`, `Frontend` once signed in).
fn maybe_run_host_command() {
    let armed = HOST_ARMED_AT.load(Ordering::Relaxed);
    if CAPTURED_THIS.load(Ordering::Relaxed) == 0 && armed != 0 && now_ms() >= armed && !SCAN_STARTED.swap(true, Ordering::Relaxed) {
        log("the game has not called UEngine::Exec by itself; looking for the engine and world in memory");
        let _ = std::thread::Builder::new().name("retrora-engine-scan".into()).spawn(|| {
            let exe = unsafe { GetModuleHandleW(std::ptr::null()) } as usize;
            match unsafe { find_engine_and_world(exe) } {
                Ok((engine, world)) => {
                    CAPTURED_WORLD.store(world, Ordering::Relaxed);
                    CAPTURED_WORLD_VT.store(read_u64(world), Ordering::Relaxed);
                    CAPTURED_WORLD_NAME.store(read_u64(world + 0x18) & 0xffff_ffff, Ordering::Relaxed);
                    CAPTURED_THIS.store(engine, Ordering::Relaxed);
                    log(&format!("engine {engine:#x} and world {world:#x} found by scan; the command runs at the next frame"));
                }
                Err(e) => log(&format!("engine scan failed ({e}); nothing was run")),
            }
        });
    }
    if CAPTURED_THIS.load(Ordering::Relaxed) != 0
        && HOST_ARMED_AT.load(Ordering::Relaxed) != 0
        && unsafe { GetCurrentThreadId() } as usize == GAME_THREAD.load(Ordering::Relaxed)
        && now_ms() >= HOST_ARMED_AT.load(Ordering::Relaxed)
        && !HOST_DONE.swap(true, Ordering::Relaxed)
    {
        run_host_command();
    }
}

type PeekFn = extern "system" fn(msg: *mut c_void, hwnd: isize, min: u32, max: u32, remove: u32) -> i32;

fn ignore_cross_thread_ime(message: u32, window_thread: u32, caller_thread: u32) -> bool {
    message == 0x0281 && window_thread != 0 && window_thread != caller_thread
}

extern "system" fn ime_default_window_proc(window: isize, message: u32, w: usize, l: isize) -> isize {
    unsafe {
        if message == 0x0281 {
            let owner = GetWindowThreadProcessId(window, std::ptr::null_mut());
            if ignore_cross_thread_ime(message, owner, GetCurrentThreadId()) {
                return 0;
            }
        }
        DefWindowProcW(window, message, w, l)
    }
}

unsafe fn install_ime_thread_fix(module: usize) -> Result<(), String> {
    let signature = [0x40,0x55,0x56,0x57,0x41,0x56,0x41,0x57,0x48,0x8d,0x6c,0x24,0xd1,0x48,0x81,0xec,0x90,0x00,0x00,0x00,0x83,0x79,0x18,0x01,0x4d,0x8b,0xf9,0x41,0x8b,0xf0,0x4c,0x8b];
    if read_bytes(module + 0x136c580, signature.len()) != signature {
        return Err("the verified 1.8.1 input-method implementation is not present".into());
    }
    unsafe { hook_import(module, "user32.dll", "DefWindowProcW", ime_default_window_proc as usize)? };
    Ok(())
}

#[cfg(test)]
mod ime_tests {
    #[test]
    fn rac_heartbeat_requires_the_live_service_version() {
        assert!(super::rac_heartbeat_ok("OK 1.0.1 42"));
        assert!(super::rac_heartbeat_ok("OK 1.0.0 42"));
        assert!(!super::rac_heartbeat_ok("OK 0.9.0 42"));
        assert!(!super::rac_heartbeat_ok("ERR missing"));
        assert!(!super::rac_heartbeat_ok("Retrora Anti-Cheat"));
    }

    #[test]
    fn only_a_prepared_purchase_replaces_the_original_checkout_destination() {
        let original = "https://launcher-website-prod07.ol.epicgames.com/purchase";
        assert!(super::replace_native_checkout_url(true, original));
        assert!(!super::replace_native_checkout_url(false, original));
        assert!(!super::replace_native_checkout_url(true, "https://example.com/purchase"));
        assert!(!super::replace_native_checkout_url(true, "https://launcher-website-prod07.ol.epicgames.com/purchase-other"));
        assert!("http://127.0.0.1:8457/checkout".encode_utf16().count() <= original.encode_utf16().count());
    }

    #[test]
    fn only_the_exact_loopback_receipt_uses_local_checkout_authentication() {
        assert!(super::local_checkout_page("http://127.0.0.1:8457/checkout"));
        assert!(super::local_checkout_page("http://127.0.0.1:8457/checkout?offers=offer-vbucks-1000"));
        assert!(!super::local_checkout_page("https://launcher-website-prod07.ol.epicgames.com/purchase"));
        assert!(!super::local_checkout_page("http://127.0.0.1:8457/checkout-other"));
        assert!(!super::local_checkout_page("http://127.0.0.1:8457.evil.example/checkout"));
    }

    #[test]
    fn the_lobby_plays_the_emotes_the_chat_names() {
        assert_eq!(super::lobby_emote_index("Dance"), Some(0));
        assert_eq!(super::lobby_emote_index("RideThePony"), Some(1));
        assert_eq!(super::lobby_emote_index("/dance"), Some(0));
        assert_eq!(super::lobby_emote_index("GunShow"), None);
        assert_eq!(super::lobby_emote_index("EID_DanceMoves"), Some(0));
        assert_eq!(super::lobby_emote_index("EID_RideThePony_Athena"), Some(1));
        assert_eq!(super::lobby_emote_index("/hoppin dih"), Some(2));
        assert_eq!(super::lobby_emote_index("/hoppin"), Some(2));
        assert_eq!(super::lobby_emote_index("EID_Hoppin"), Some(2));
        for (_, path) in super::LOBBY_EMOTES {
            let (package, object) = path.split_once('.').unwrap();
            assert!(package.starts_with("/Game/Animation/Game/MainPlayer/Montages/Emotes/"));
            assert_eq!(package.rsplit('/').next(), Some(object), "the montage's object name is its package's last part");
        }
    }

    #[test]
    fn browser_subprocesses_skip_game_address_patches() {
        assert!(super::is_browser_subprocess(r"C:\Build\Engine\UnrealCEFSubProcess.exe"));
        assert!(super::is_browser_subprocess("C:/Build/Engine/UNREALCEFSUBPROCESS.EXE"));
        assert!(!super::is_browser_subprocess("C:/Build/FortniteClient-Win64-Shipping.exe"));
        assert!(!super::is_browser_subprocess("C:/Build/UnrealCEFSubProcess.exe.backup"));
    }

    #[test]
    fn admin_shortcut_uses_the_first_admin_key_message() {
        // Insert by default: F2 stays the game's floor key, for an admin too.
        assert!(super::admin_key_message(0x0100, 0x2d, 1));
        assert!(!super::admin_key_message(0x0100, 0x71, 1));
        assert!(!super::admin_key_message(0x0101, 0x2d, 1));
        assert!(!super::admin_key_message(0x0100, 0x2d, 1 << 30));
        // The key set at admin.retrora.org replaces Insert (one test, as the key is one global).
        super::ADMIN_VK.store(0x77, std::sync::atomic::Ordering::Relaxed);
        let (f8, insert) = (super::admin_key_message(0x0100, 0x77, 1), super::admin_key_message(0x0100, 0x2d, 1));
        super::ADMIN_VK.store(0x2d, std::sync::atomic::Ordering::Relaxed);
        assert!(f8 && !insert);
    }

    #[test]
    fn only_the_epic_launchers_link_handler_is_hidden() {
        assert!(super::names_epic_launcher("com.epicgames.launcher"));
        assert!(super::names_epic_launcher(r"COM.EPICGAMES.LAUNCHER\shell\open\command"));
        assert!(super::names_epic_launcher("com.epicgames.launcher://store/purchase?offers=1"));
        assert!(!super::names_epic_launcher(r"SOFTWARE\Microsoft\DirectX"));
        assert!(!super::names_epic_launcher("http://127.0.0.1:8457/checkout"));
    }

    #[test]
    fn epic_sign_in_and_friend_lookup_text_says_retrora() {
        assert_eq!(super::replacement_for("Signing in to Epic services..."), Some("Signing in to Retrora..."));
        assert_eq!(super::replacement_for("Lookup by Epic Display Name or Email Address"), Some("Look up a Retrora name or email"));
        for (from, to) in super::RETRORA_TEXT {
            assert!(to.len() <= from.len(), "{to} is written over {from} in place");
            assert!(super::may_replace(from.len() as i32 + 1));
        }
        assert!(!super::may_replace(200));
    }

    #[test]
    fn only_ime_context_calls_from_another_thread_are_suppressed() {
        assert!(super::ignore_cross_thread_ime(0x0281, 10, 20));
        assert!(!super::ignore_cross_thread_ime(0x0281, 10, 10));
        assert!(!super::ignore_cross_thread_ime(0x0281, 0, 20));
        assert!(!super::ignore_cross_thread_ime(0x0100, 10, 20));
        assert!(!super::ignore_cross_thread_ime(0x0002, 10, 20));
    }
}

/// `PeekMessageW` as the game sees it: the real one, then a look at whether the host command is due. The game
/// pumps its window messages on its own thread every frame, which makes this the per-frame hook that needs no
/// change to the game's code (only to its import table).
extern "system" fn peek_message_w(msg: *mut c_void, hwnd: isize, min: u32, max: u32, remove: u32) -> i32 {
    let real: PeekFn = unsafe { std::mem::transmute(REAL_PEEK.load(Ordering::Relaxed)) };
    let got = real(msg, hwnd, min, max, remove);
    // The game pumps its messages on its own thread: the first caller is the game thread (the Exec capture says the same).
    if GAME_THREAD.load(Ordering::Relaxed) == 0 {
        GAME_THREAD.store(unsafe { GetCurrentThreadId() } as usize, Ordering::Relaxed);
    }
    maybe_run_host_command();
    if GAME_THREAD.load(Ordering::Relaxed) == unsafe { GetCurrentThreadId() } as usize
        && PURCHASE_REFRESH_READY.swap(false, Ordering::AcqRel)
    {
        let refreshed = force_profile_query();
        log(if refreshed { "purchase: confirmation closed, wallet display refresh requested" } else { "purchase: confirmation closed, wallet display refresh unavailable" });
    }
    let pressed_message = if got != 0 && remove & 1 != 0 && !msg.is_null() {
        unsafe {
            let address = msg as usize;
            if *(address.wrapping_add(8) as *const u32) == 0x8021 && *(address.wrapping_add(16) as *const usize) == 0x52545241 {
                PURCHASE_REFRESH_READY.store(true, Ordering::Release);
            }
            admin_key_message(*(address.wrapping_add(8) as *const u32), *(address.wrapping_add(16) as *const usize), *(address.wrapping_add(24) as *const isize))
        }
    } else {
        false
    };
    poll_admin_key(pressed_message);
    got
}

fn admin_key_message(message: u32, key: usize, flags: isize) -> bool {
    message == 0x0100 && key == ADMIN_VK.load(Ordering::Relaxed) as usize && flags & (1 << 30) == 0
}

/// Points the game's import of `function` from `dll` at `replacement`; returns the original address.
unsafe fn hook_import(module: usize, dll: &str, function: &str, replacement: usize) -> Result<usize, String> {
    unsafe {
        let e_lfanew = *((module + 0x3c) as *const u32) as usize;
        let nt = module + e_lfanew;
        let import_rva = *((nt + 24 + 120) as *const u32) as usize; // data directory 1 (imports) in a PE32+ optional header
        if import_rva == 0 {
            return Err("no import table".into());
        }
        let mut descriptor = module + import_rva;
        loop {
            let name_rva = *((descriptor + 12) as *const u32) as usize;
            if name_rva == 0 {
                return Err(format!("{dll} is not imported"));
            }
            let name = std::ffi::CStr::from_ptr((module + name_rva) as *const std::ffi::c_char).to_string_lossy().to_ascii_lowercase();
            if name == dll {
                let lookup = *(descriptor as *const u32) as usize; // OriginalFirstThunk
                let first = *((descriptor + 16) as *const u32) as usize; // FirstThunk (the IAT)
                let mut i = 0usize;
                loop {
                    let entry = *((module + lookup + i * 8) as *const u64);
                    if entry == 0 {
                        return Err(format!("{function} is not imported from {dll}"));
                    }
                    if entry & (1 << 63) == 0 {
                        let by_name = module + (entry as usize & 0x7fff_ffff) + 2;
                        let candidate = std::ffi::CStr::from_ptr(by_name as *const std::ffi::c_char).to_string_lossy();
                        if candidate == function {
                            let slot = (module + first + i * 8) as *mut usize;
                            let original = *slot;
                            let mut old = 0u32;
                            if VirtualProtect(slot as *mut c_void, 8, 0x04, &mut old) == 0 {
                                return Err("could not make the import table writable".into());
                            }
                            *slot = replacement;
                            VirtualProtect(slot as *mut c_void, 8, old, &mut old);
                            return Ok(original);
                        }
                    }
                    i += 1;
                }
            }
            descriptor += 20;
        }
    }
}

/// [`hook_import`] for a function imported **by ordinal** rather than by name - the Winsock 1.1 calls (`connect` is ws2_32 ordinal
/// 4) are often imported that way, so a by-name search does not find them. Patches the IAT slot and returns the original.
unsafe fn hook_import_ordinal(module: usize, dll: &str, ordinal: u16, replacement: usize) -> Result<usize, String> {
    unsafe {
        let e_lfanew = *((module + 0x3c) as *const u32) as usize;
        let nt = module + e_lfanew;
        let import_rva = *((nt + 24 + 120) as *const u32) as usize;
        if import_rva == 0 {
            return Err("no import table".into());
        }
        let mut descriptor = module + import_rva;
        loop {
            let name_rva = *((descriptor + 12) as *const u32) as usize;
            if name_rva == 0 {
                return Err(format!("{dll} is not imported"));
            }
            let name = std::ffi::CStr::from_ptr((module + name_rva) as *const std::ffi::c_char).to_string_lossy().to_ascii_lowercase();
            if name == dll {
                let lookup = *(descriptor as *const u32) as usize; // OriginalFirstThunk
                let first = *((descriptor + 16) as *const u32) as usize; // FirstThunk (the IAT)
                let mut i = 0usize;
                loop {
                    let entry = *((module + lookup + i * 8) as *const u64);
                    if entry == 0 {
                        return Err(format!("ordinal {ordinal} is not imported from {dll}"));
                    }
                    // By ordinal: the high bit is set and the low 16 bits are the ordinal.
                    if entry & (1 << 63) != 0 && (entry as u16) == ordinal {
                        let slot = (module + first + i * 8) as *mut usize;
                        let original = *slot;
                        let mut old = 0u32;
                        if VirtualProtect(slot as *mut c_void, 8, 0x04, &mut old) == 0 {
                            return Err("could not make the import table writable".into());
                        }
                        *slot = replacement;
                        VirtualProtect(slot as *mut c_void, 8, old, &mut old);
                        return Ok(original);
                    }
                    i += 1;
                }
            }
            descriptor += 20;
        }
    }
}

fn now_ms() -> usize {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as usize).unwrap_or(0)
}
static WORLD: AtomicUsize = AtomicUsize::new(0);
static EXEC_AT: AtomicUsize = AtomicUsize::new(0);
static HOST_DONE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Runs on the game thread (from the input poll): the one host command, through the engine's own `Exec`.
fn run_host_command() {
    let this = CAPTURED_THIS.load(Ordering::Relaxed);
    let world = CAPTURED_WORLD.load(Ordering::Relaxed);
    // The world seen at start may have been replaced by the front end's: it must still be the same object.
    if read_u64(world) != CAPTURED_WORLD_VT.load(Ordering::Relaxed) || (read_u64(world + 0x18) & 0xffff_ffff) != CAPTURED_WORLD_NAME.load(Ordering::Relaxed) {
        log(&format!("the world {world:#x} seen at start is gone; not running the command"));
        return;
    }
    let command = std::env::var("RETRORA_HOST_COMMAND").ok().filter(|c| c.starts_with("open ")).unwrap_or_else(|| HOST_COMMAND.to_string());
    log(&format!("running on the game thread: {command}"));
    let w = wide(&command);
    // `UEngine::Exec` was restored by the detour when it ran once, so the original is at its own address.
    let exec: ExecFn = unsafe { std::mem::transmute(EXEC_AT.load(Ordering::Relaxed)) };
    let handled = exec(this, world, w.as_ptr(), &QUIET);
    log(&format!("command returned {handled}"));
    // Test runs (`RETRORA_HOST_HIDE_LOADING=1`, host mode only): a client sent straight into a match by `open` keeps the match
    // loading screen up (no matchmaking state for it to wait out), so screenshots never show the island. It is answered "no
    // loading screen" from here on, as a purchase's profile refresh already does for a few seconds (`NO_LOADING_SCREEN_UNTIL`).
    if std::env::var("RETRORA_HOST_HIDE_LOADING").as_deref() == Ok("1") {
        NO_LOADING_SCREEN_UNTIL.store(now_ms() + 3_600_000, Ordering::Relaxed);
        log("host mode: the loading screen is kept down for this test run");
    }
}

#[repr(C)]
struct MemInfo {
    base: usize,
    allocation_base: usize,
    allocation_protect: u32,
    _pad1: u32,
    size: usize,
    state: u32,
    protect: u32,
    kind: u32,
    _pad2: u32,
}

/// Every committed, readable range of the process: (start, end, writable, is_image).
fn regions() -> Vec<(usize, usize, bool, bool)> {
    let mut out = Vec::new();
    let mut at = 0usize;
    loop {
        let mut info = MemInfo { base: 0, allocation_base: 0, allocation_protect: 0, _pad1: 0, size: 0, state: 0, protect: 0, kind: 0, _pad2: 0 };
        let got = unsafe { VirtualQuery(at as *const c_void, &mut info, std::mem::size_of::<MemInfo>()) };
        if got == 0 {
            break;
        }
        let readable = info.state == 0x1000 && info.protect & 0x101 == 0 && info.protect & 0xEE != 0;
        let writable = info.protect & 0xCC != 0;
        if readable {
            out.push((info.base, info.base + info.size, writable, info.kind == 0x1000000));
        }
        let next = info.base + info.size;
        if next <= at {
            break;
        }
        at = next;
    }
    out
}

fn is_readable(map: &[(usize, usize, bool, bool)], address: usize, len: usize) -> bool {
    map.iter().any(|r| address >= r.0 && address + len <= r.1)
}

/// Reads one word; 0 when the memory cannot be read (never faults: it goes through the OS).
fn read_u64(address: usize) -> usize {
    let mut value = 0usize;
    let mut got = 0usize;
    let ok = unsafe { ReadProcessMemory(GetCurrentProcess(), address as *const c_void, &mut value as *mut usize as *mut c_void, 8, &mut got) };
    if ok != 0 && got == 8 { value } else { 0 }
}

/// Calls `f(address, word)` for every aligned word of [start, end), reading in blocks through the OS so an
/// unreadable page is skipped instead of crashing the game.
fn scan_words(start: usize, end: usize, mut f: impl FnMut(usize, usize)) {
    const BLOCK: usize = 1 << 18;
    let mut at = start & !7;
    let mut buf = vec![0u8; BLOCK];
    while at < end {
        let len = BLOCK.min(end - at);
        let mut got = 0usize;
        let ok = unsafe { ReadProcessMemory(GetCurrentProcess(), at as *const c_void, buf.as_mut_ptr() as *mut c_void, len, &mut got) };
        if ok != 0 {
            let mut o = 0;
            while o + 8 <= got {
                f(at + o, usize::from_le_bytes(buf[o..o + 8].try_into().unwrap()));
                o += 8;
            }
        }
        at += len;
    }
}

/// Where in the game `UEngine::Exec` begins (its first bytes are unique in 1.8.1).
unsafe fn locate_exec(module: usize) -> Result<usize, String> {
    unsafe {
        let e_lfanew = *((module + 0x3c) as *const u32) as usize;
        let nt = module + e_lfanew;
        let sections = *((nt + 6) as *const u16) as usize;
        let opt_size = *((nt + 20) as *const u16) as usize;
        let table = nt + 24 + opt_size;
        let mut found = None;
        for i in 0..sections {
            let sec = table + i * 40;
            if *((sec + 36) as *const u32) & 0x2000_0000 == 0 {
                continue;
            }
            let va = module + *((sec + 12) as *const u32) as usize;
            let size = *((sec + 8) as *const u32) as usize;
            let code = std::slice::from_raw_parts(va as *const u8, size);
            let mut from = 0usize;
            while let Some(pos) = code[from..].windows(EXEC_SIGNATURE.len()).position(|w| w == EXEC_SIGNATURE) {
                if found.is_some() {
                    return Err("the engine signature is not unique in this build".into());
                }
                found = Some(va + from + pos);
                from += pos + 1;
            }
        }
        found.ok_or_else(|| "the engine signature was not found (a build this helper does not know)".to_string())
    }
}

/// The module's writable data ranges (the globals live there).
unsafe fn writable_sections(module: usize) -> Vec<(usize, usize)> {
    unsafe {
        let e_lfanew = *((module + 0x3c) as *const u32) as usize;
        let nt = module + e_lfanew;
        let sections = *((nt + 6) as *const u16) as usize;
        let opt_size = *((nt + 20) as *const u16) as usize;
        let table = nt + 24 + opt_size;
        let mut out = Vec::new();
        for i in 0..sections {
            let sec = table + i * 40;
            if *((sec + 36) as *const u32) & 0x8000_0000 != 0 {
                let va = module + *((sec + 12) as *const u32) as usize;
                let size = *((sec + 8) as *const u32) as usize;
                out.push((va, va + size));
            }
        }
        out
    }
}

/// The engine's vtable in 1.8.1 (module-relative): the one that holds `UEngine::Exec` (docs/research-servers-and-voice.md).
const ENGINE_VTABLE_RVA: usize = 0x481f828;
/// `UEngine::Exec` is the 356th entry (slot 355) of that vtable.
const EXEC_SLOT: usize = 355;

/// Finds the live `UEngine` and the `UWorld` without any symbol: objects whose first word is the engine's
/// vtable are the candidates (the live engine and its class default object), and the live one is the
/// one a global in the game's data section points at (`GEngine`). The world is found the same way: a
/// pointer inside the engine's world context that a global (`GWorld`) also holds.
unsafe fn find_engine_and_world(module: usize) -> Result<(usize, usize), String> {
    let map = regions();
    let exec = EXEC_AT.load(Ordering::Relaxed);
    let mut tables: Vec<usize> = vec![module + ENGINE_VTABLE_RVA];
    for r in map.iter().filter(|r| r.3 && r.0 >= module && r.0 < module + 0x8000000) {
        scan_words(r.0, r.1, |at, w| {
            if w == exec {
                let start = at.wrapping_sub(EXEC_SLOT * 8);
                if !tables.contains(&start) {
                    tables.push(start);
                }
            }
        });
    }
    // Objects of those classes in the heap, and the name table entry for the world's name.
    let world_name = std::env::var("RETRORA_HOST_WORLD_NAME").unwrap_or_else(|_| "FortniteEntry".to_string());
    let mut needle = world_name.clone().into_bytes();
    needle.push(0);
    let mut candidates = Vec::new();
    let mut name_indexes: Vec<u32> = Vec::new();
    for &(a, b, _w, image) in &map {
        if image {
            continue;
        }
        scan_words(a, b, |at, w| {
            if tables.contains(&w) {
                candidates.push(at);
            }
        });
        // FNameEntry: { int32 Index; <pad>; FNameEntry* HashNext; char Name[] } - the text is 16 bytes in.
        let mut got = 0usize;
        const BLOCK: usize = 1 << 20;
        let mut buf = vec![0u8; BLOCK + needle.len()];
        let mut at = a;
        while at < b {
            let len = (BLOCK + needle.len()).min(b - at);
            let ok = unsafe { ReadProcessMemory(GetCurrentProcess(), at as *const c_void, buf.as_mut_ptr() as *mut c_void, len, &mut got) };
            if ok != 0 && got >= needle.len() {
                for i in 0..=got - needle.len() {
                    if buf[i..i + needle.len()] == needle[..] && at + i >= 16 {
                        let entry = at + i - 16;
                        let idx = ((read_u64(entry) & 0xffff_ffff) as u32) >> 1; // the stored index carries a wide-string bit
                        if idx != 0 && !name_indexes.contains(&idx) {
                            name_indexes.push(idx);
                        }
                    }
                }
            }
            at += BLOCK;
        }
    }
    log(&format!("{} engine candidate(s): {:x?}; name '{world_name}' has table index(es) {:?}", candidates.len(), candidates, name_indexes));
    // Not the class default object (flag RF_ClassDefaultObject = 0x10 in ObjectFlags at +8).
    let flags = |o: usize| (read_u64(o + 8) & 0xffff_ffff) as u32;
    for &c in &candidates {
        log(&format!("candidate {c:#x}: flags {:#x}, internal index {}", flags(c), (read_u64(c + 8) >> 32) as u32));
    }
    // Diagnostic: the names of what these objects are, found by looking their name index up in the name table
    // (FNameEntry: int32 Index, pointer, then the text, 16 bytes in).
    let mut wanted: Vec<(u32, String)> = Vec::new();
    for &c in &candidates {
        if flags(c) & 0xffff0000 != 0 || !is_readable(&map, c, 0x30) {
            continue;
        }
        let class = read_u64(c + 0x10);
        wanted.push(((read_u64(c + 0x18) & 0xffff_ffff) as u32, format!("object {c:#x}")));
        if class > 0x10000 && is_readable(&map, class, 0x30) {
            wanted.push(((read_u64(class + 0x18) & 0xffff_ffff) as u32, format!("its class {class:#x}")));
            let outer = read_u64(c + 0x20);
            if outer > 0x10000 && is_readable(&map, outer, 0x30) {
                wanted.push(((read_u64(outer + 0x18) & 0xffff_ffff) as u32, format!("its outer {outer:#x}")));
            }
        }
    }
    for &(a, b, _w, image) in &map {
        if image {
            continue;
        }
        let mut at = a & !15;
        let mut buf = vec![0u8; 1 << 20];
        while at < b {
            let len = (1usize << 20).min(b - at);
            let mut got = 0usize;
            let ok = unsafe { ReadProcessMemory(GetCurrentProcess(), at as *const c_void, buf.as_mut_ptr() as *mut c_void, len, &mut got) };
            if ok != 0 {
                let mut o = 0;
                while o + 40 <= got {
                    let idx = u32::from_le_bytes(buf[o..o + 4].try_into().unwrap()) >> 1;
                    if idx != 0 && wanted.iter().any(|w| w.0 == idx) {
                        let text = &buf[o + 16..o + 40];
                        let n = text.iter().position(|&c| c == 0).unwrap_or(0);
                        if n >= 3 && text[..n].iter().all(|c| c.is_ascii_graphic()) {
                            for w in wanted.iter().filter(|w| w.0 == idx) {
                                log(&format!("name of {} (index {idx}): {}", w.1, String::from_utf8_lossy(&text[..n])));
                            }
                        }
                    }
                    o += 16;
                }
            }
            at += len;
        }
    }
    let engine = candidates.iter().copied().find(|&c| flags(c) & 0x10 == 0).ok_or("every engine candidate is a class default object")?;
    // The world: a pointer inside the engine's world context whose object carries the world's name.
    let name_of = |o: usize| (read_u64(o + 0x18) & 0xffff_ffff) as u32;
    let mut worlds = Vec::new();
    for off in (0..0x1000).step_by(8) {
        let data = read_u64(engine + off);
        let count = read_u64(engine + off + 8) as u32;
        if data == 0 || !(1..=4).contains(&count) || !is_readable(&map, data, 8 * count as usize) {
            continue;
        }
        for i in 0..count as usize {
            let ctx = read_u64(data + 8 * i);
            if ctx == 0 || !is_readable(&map, ctx, 0x400) {
                continue;
            }
            for f in (0..0x400).step_by(8) {
                let w = read_u64(ctx + f);
                if w > 0x10000 && is_readable(&map, w, 0x28) && name_indexes.contains(&name_of(w)) && !worlds.contains(&w) {
                    log(&format!("world candidate {w:#x} found at engine+{off:#x} -> ctx[{i}]+{f:#x}"));
                    worlds.push(w);
                }
            }
        }
    }
    let world = *worlds.first().ok_or("no world with that name was found in the engine's contexts")?;
    Ok((engine, world))
}

fn command_line() -> String {
    unsafe {
        let p = GetCommandLineW();
        let mut n = 0;
        while *p.add(n) != 0 {
            n += 1;
        }
        String::from_utf16_lossy(std::slice::from_raw_parts(p, n))
    }
}

/// The only command this helper runs: host a Battle Royale match from this client.
const HOST_COMMAND: &str = "open /Game/Athena/Maps/Athena_Terrain?listen";
/// Seconds after start before it is armed (the front end must be up).
const HOST_DELAY_SECONDS: u32 = 90;

// ---------------------------------------------------------------------------------------------
// The engine hook (1.8.1, UE 4.16). `UEngine::Exec(this, UWorld*, const wchar_t* cmd, FOutputDevice&)`
// is what runs console commands such as `open <map>?listen`. The game calls it on its own thread all
// the time (the FPS counter alone does), so the hook learns `this` (GEngine) from the first call and
// runs the host command on that same thread, once, never on the helper's.

static TARGET: AtomicUsize = AtomicUsize::new(0);
static SAVED: Mutex<[u8; STOLEN]> = Mutex::new([0; STOLEN]);
use std::sync::Mutex;

/// `UEngine::Exec` begins with these bytes: three register spills, `push rbp; mov rbp,rsp;
/// sub rsp,30h; cmp qword ptr [rip+..],0`. Unique in 1.8.1 (found by `tools/xrefs.py` from the
/// `OPEN` command string).
const EXEC_SIGNATURE: [u8; 31] = [
    0x48, 0x89, 0x5c, 0x24, 0x08, 0x48, 0x89, 0x74, 0x24, 0x10, 0x48, 0x89, 0x7c, 0x24, 0x20, 0x4c, 0x89, 0x44, 0x24, 0x18, 0x55, 0x48,
    0x8b, 0xec, 0x48, 0x83, 0xec, 0x30, 0x48, 0x83, 0x3d,
];
/// The three register spills are 15 bytes of position-independent code: what the trampoline replays.
const STOLEN: usize = 15;

/// A do-nothing `FOutputDevice`: a vtable pointer and two flags, with every virtual a no-op.
#[repr(C)]
struct OutputDevice {
    vtable: *const [extern "system" fn(); 24],
    flags: [u8; 8],
}
unsafe impl Sync for OutputDevice {}
extern "system" fn nothing() {}
static NOOP_VTABLE: [extern "system" fn(); 24] = [nothing; 24];
static QUIET: OutputDevice = OutputDevice { vtable: &NOOP_VTABLE, flags: [0; 8] };

type ExecFn = extern "system" fn(this: usize, world: usize, cmd: *const u16, ar: *const OutputDevice) -> u8;

extern "system" fn exec_detour(this: usize, world: usize, cmd: *const u16, ar: *const OutputDevice) -> u8 {
    // Take the hook off first: from here on the engine function is the game's own again, so there is
    // no trampoline for anything (an unwinder, a stack walk) to trip over.
    let target = TARGET.load(Ordering::Relaxed);
    unsafe {
        let mut old = 0u32;
        if VirtualProtect(target as *mut c_void, STOLEN, 0x40, &mut old) != 0 {
            let saved = SAVED.lock().unwrap();
            std::ptr::copy_nonoverlapping(saved.as_ptr(), target as *mut u8, STOLEN);
            VirtualProtect(target as *mut c_void, STOLEN, old, &mut old);
        }
    }
    let original: ExecFn = unsafe { std::mem::transmute(target) };
    // Read through the OS: an argument that is not what the signature says must not crash the game.
    let mut raw = [0u8; 160];
    let mut got = 0usize;
    unsafe { ReadProcessMemory(GetCurrentProcess(), cmd as *const c_void, raw.as_mut_ptr() as *mut c_void, raw.len(), &mut got) };
    let units: Vec<u16> = raw[..got & !1].chunks(2).map(|c| u16::from_le_bytes([c[0], c[1]])).take_while(|&u| u != 0).collect();
    let text = String::from_utf16_lossy(&units);
    if CAPTURED_THIS.load(Ordering::Relaxed) == 0 && text.eq_ignore_ascii_case("STAT fps") {
        CAPTURED_WORLD.store(world, Ordering::Relaxed);
        CAPTURED_WORLD_VT.store(read_u64(world), Ordering::Relaxed);
        CAPTURED_WORLD_NAME.store(read_u64(world + 0x18) & 0xffff_ffff, Ordering::Relaxed);
        CAPTURED_THIS.store(this, Ordering::Relaxed);
        GAME_THREAD.store(unsafe { GetCurrentThreadId() } as usize, Ordering::Relaxed);
    }
    log(&format!("UEngine::Exec was called by the game: this={this:#x} world={world:#x} cmd={:#x} ar={:#x} command={text:?} (first words at this: {:#x} {:#x})", cmd as usize, ar as usize, read_u64(this), read_u64(this + 8)));
    original(this, world, cmd, ar)
}

/// Finds `UEngine::Exec` in the game's code and puts a jump to `exec_detour` over its first bytes,
/// keeping the original in a trampoline. Err says why nothing was changed.
unsafe fn install_exec_hook(module: usize) -> Result<usize, String> {
    unsafe {
        // The code section from the PE headers.
        let e_lfanew = *((module + 0x3c) as *const u32) as usize;
        let nt = module + e_lfanew;
        let sections = *((nt + 6) as *const u16) as usize;
        let opt_size = *((nt + 20) as *const u16) as usize;
        let table = nt + 24 + opt_size;
        let mut hit = None;
        for i in 0..sections {
            let sec = table + i * 40;
            let characteristics = *((sec + 36) as *const u32);
            if characteristics & 0x2000_0000 == 0 {
                continue;
            }
            let va = module + *((sec + 12) as *const u32) as usize;
            let size = *((sec + 8) as *const u32) as usize;
            let code = std::slice::from_raw_parts(va as *const u8, size);
            let mut found = None;
            let mut from = 0usize;
            while let Some(pos) = code[from..].windows(EXEC_SIGNATURE.len()).position(|w| w == EXEC_SIGNATURE) {
                if found.is_some() {
                    return Err("the engine signature is not unique in this build".into());
                }
                found = Some(va + from + pos);
                from += pos + 1;
            }
            if let Some(f) = found {
                hit = Some(f);
            }
        }
        let target = hit.ok_or("the engine signature was not found (a build this helper does not know)")?;

        TARGET.store(target, Ordering::Relaxed);
        std::ptr::copy_nonoverlapping(target as *const u8, SAVED.lock().unwrap().as_mut_ptr(), STOLEN);

        // Overwrite the entry with a jump to the detour (14 bytes) plus one nop to the end of the stolen bytes.
        let mut patch = [0x90u8; STOLEN];
        patch[0] = 0xff;
        patch[1] = 0x25;
        // `jmp [rip+0]`: the four displacement bytes must be zero (they were left as the nop filler, which
        // sent the jump to a wild address).
        patch[2..6].copy_from_slice(&[0, 0, 0, 0]);
        patch[6..14].copy_from_slice(&(exec_detour as usize).to_le_bytes());
        let mut old = 0u32;
        if VirtualProtect(target as *mut c_void, STOLEN, 0x40, &mut old) == 0 {
            return Err("could not make the engine code writable".into());
        }
        std::ptr::copy_nonoverlapping(patch.as_ptr(), target as *mut u8, STOLEN);
        VirtualProtect(target as *mut c_void, STOLEN, old, &mut old);
        Ok(target)
    }
}

#[unsafe(no_mangle)]
pub extern "system" fn DllMain(module: isize, reason: u32, _reserved: *mut c_void) -> i32 {
    const PROCESS_ATTACH: u32 = 1;
    if reason == PROCESS_ATTACH {
        SELF.store(module, Ordering::Relaxed);
        forward_setup();
        install_root_trust();
        install_epic_launcher_block();
        let _ = std::thread::Builder::new().name("retrora-helper".into()).spawn(helper_main);
    }
    1
}

// ---------------------------------------------------------------------------------------------
// The store patch. In 1.8.1 the web purchase flow's completion handler (`Purchase Flow failed with
// error`) takes the failure path when the flow produced no result (`cmp qword ptr [rax+0B0h], 0;
// je fail`), which is always the case here because the Epic launcher's purchasing display is not
// there. Turning the `je` into two `nop`s makes the handler take the success path. Found by
// signature (unique in 1.8.1); a build without it is left untouched. See docs/purchase-flow-1.8.1.md.

/// `cmp qword ptr [rax+0B0h],0 ; je +?? ; cmp byte ptr [rip+??],5 ; jb`: `None` is a wildcard.
const PURCHASE_SIGNATURE: [Option<u8>; 18] = [
    Some(0x48), Some(0x83), Some(0xb8), Some(0xb0), Some(0), Some(0), Some(0), Some(0), Some(0x74), None, Some(0x80), Some(0x3d), None,
    None, None, None, Some(0x05), Some(0x72),
];

unsafe fn patch_purchase_flow(module: usize) -> Result<usize, String> {
    unsafe {
        let e_lfanew = *((module + 0x3c) as *const u32) as usize;
        let nt = module + e_lfanew;
        let sections = *((nt + 6) as *const u16) as usize;
        let opt_size = *((nt + 20) as *const u16) as usize;
        let table = nt + 24 + opt_size;
        let mut found: Option<usize> = None;
        for i in 0..sections {
            let sec = table + i * 40;
            if *((sec + 36) as *const u32) & 0x2000_0000 == 0 {
                continue;
            }
            let va = module + *((sec + 12) as *const u32) as usize;
            let size = *((sec + 8) as *const u32) as usize;
            let code = std::slice::from_raw_parts(va as *const u8, size);
            for pos in 0..code.len().saturating_sub(PURCHASE_SIGNATURE.len()) {
                if PURCHASE_SIGNATURE.iter().enumerate().all(|(k, b)| b.is_none_or(|b| code[pos + k] == b)) {
                    if found.is_some() {
                        return Err("the purchase signature is not unique".into());
                    }
                    found = Some(va + pos);
                }
            }
        }
        let at = found.ok_or("the purchase signature was not found (a build this patch does not know)")? + 8;
        let mut old = 0u32;
        if VirtualProtect(at as *mut c_void, 2, 0x40, &mut old) == 0 {
            return Err("could not make the code writable".into());
        }
        *(at as *mut u8) = 0x90;
        *((at + 1) as *mut u8) = 0x90;
        VirtualProtect(at as *mut c_void, 2, old, &mut old);
        Ok(at)
    }
}
