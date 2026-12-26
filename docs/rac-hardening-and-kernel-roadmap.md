# Retrora Anti-Cheat (RAC): Hardening & Kernel Driver Roadmap

Updated: 2026-12-26

## 1. Current Active Focus (Native Windows)

Browser webports (`1.8.1` and `28.01` Winterfest) are **paused / set aside**. Active engineering focus is strictly:

1. **`28.01`** (Chapter 5 Season 1, Winterfest 2023) - installed locally (`E:\Retrora\builds\28.01-CL-30313795`)
2. **`12.41`** (Chapter 2 Season 2) - installed locally (`E:\Retrora\builds\12.41-CL-12905909`)
3. **`13.40`** (Chapter 2 Season 3) - server version table wired; needs local download for live QA
4. **`11.31` / `11.40`** (Chapter 2 Season 1) - server version table wired; needs local download for live QA
5. **`1.8.1`** (Chapter 1 Season 1) - installed locally (`%LOCALAPPDATA%\Retrora\builds\1.8.1-CL-3729133`)

---

## 2. Reality Check: Kernel-Level & "Not Decompilable"

### Why an unsigned kernel driver cannot ship today
On normal Windows 10/11 x64 PCs with **Secure Boot** and **Driver Signature Enforcement (DSE)** enabled, Windows refuses to load any unsigned `.sys` kernel driver. Loading an unsigned driver would force players to disable Secure Boot and enable `bcdedit /set testsigning on` (which breaks commercial games like Fortnite, Valorant, and Warzone and weakens OS security).

### Why no client binary is literally un-decompilable
Any machine code executed on a player's own CPU can be dumped or analyzed with enough time and tooling. Commercial anti-cheats (EAC, BattlEye, Vanguard) do not rely on "impossible to decompile" code; they combine:
- Binary hardening & obfuscation to raise reverse-engineering cost.
- Multi-layer integrity & anti-tamper checks inside a privileged process/driver.
- Cryptographic session/heartbeat attestation.
- **Authoritative server-side validation** (the only layer a client cannot bypass).

---

## 3. What RAC v1.0.0 Implements Right Now (Ring-3 + Server)

Public online matches require `RetroraAntiCheat` (`rac/`); offline mode and private/friends servers do **not** require RAC.

### Binary & Static Hardening
- Workspace `[profile.release]` configured with **`lto = "thin"`**, **`codegen-units = 1`**, **`strip = "symbols"`**, **`debug = false`** (no exported symbols or PDB paths; stack unwinding kept enabled for `catch-unwind` in launcher zip extraction).
- Compile-time **XOR string/signature obfuscation** (`rac/src/obf.rs`) so sensitive driver/process/module checks do not sit as trivial plaintext literals.
- Dynamic `ntdll.dll` resolution for low-level process inspection APIs (reduces obvious IAT hints).

### Runtime Anti-Tamper & Cheat Detection (`rac/src/integrity.rs`)
- **Anti-debug**: `IsDebuggerPresent`, `CheckRemoteDebuggerPresent` (on both RAC and game PID), plus dynamic `NtQueryInformationProcess(ProcessDebugPort, ProcessDebugFlags)`.
- **Hardware breakpoint detection**: inspects current thread `DR0..DR3` via `GetThreadContext`.
- **Self & helper SHA-256 attestation**: hashes `RetroraAntiCheat.exe` and `xinput1_3.dll` loaded by the game.
- **Process / injector / debugger scan**: known cheat engines, injectors, memory dumpers, and debuggers (hard signal); macro/auto-clicker tools reported separately as soft observational signals only.
- **Read-only kernel BYOVD driver scan**: `EnumDeviceDrivers` checks loaded driver names against known vulnerable/mapper drivers (`iqvw64e.sys`, `capcom.sys`, `dbutil_2_3.sys`, `dbk64.sys`, `blackbone.sys`, `gdrv.sys`, `ksdumper.sys`, `kdmapper.sys`, `mhyprot2.sys`, `rtcore64.sys`, `asio2.sys`, `asio3.sys`, `glckio2.sys`, `msio64.sys`, `winio64.sys`, `phymemx64.sys`, `speedfan.sys`, `eneio64.sys`).
- **Module injection scan**: flags known cheat DLL substrings or DLLs loaded directly from volatile user folders (`\Temp\`, `\Downloads\`, `\Desktop\`).
- **Unbacked RWX memory scan**: counts `MEM_PRIVATE | MEM_COMMIT` `PAGE_EXECUTE_READWRITE` regions >= 4 KiB in the game process (soft observational anomaly signal, catches reflective DLLs / manual-mapped shellcode without false-positive-banning legitimate JITs).
- **External ESP overlay geometry check**: detects topmost, layered, click-through windows covering >= 70% of the game window outside an allowlist (Discord, NVIDIA, OBS, Xbox Game Bar, Steam, RTSS, AMD, Overwolf, etc.) as a soft signal only.
- **Named pipe ACL hardening**: `D:(A;;GRGW;;;AU)(A;;GA;;;SY)(A;;GA;;;BA)S:(ML;;NW;;;LW)` so unprivileged processes cannot hijack the pipe.
- **HMAC-SHA256 admission tickets** (`RAC1`): short-TTL (`120s`), nonce-bound, constant-time MAC compare.
- **Server-side authority**: account bans, mutes, rate limits, chat moderation, and match/stat enforcement live in `retrora-server` (`server/src/rac.rs` / `moderation.rs`).

### Manual Install & Repair
- Automated install during `RetroraSetup` (`installer/src/install.rs` runs `RAC\RetroraAntiCheatSetup.exe install` with UAC self-elevation).
- Standalone manual install & SHA-256 verification: `https://rac.retrora.org/lol` and `https://rac.retrora.lol/lol`.

---

## 4. Roadmap to a Real Ring-0 Kernel Driver (`.sys`)

When Retrora is ready to fund and maintain a production kernel anti-cheat driver:

1. **Legal Entity & EV Code-Signing Certificate**
   - Register a formal business/organization entity (required by CAs and Microsoft Partner Center).
   - Purchase an Extended Validation (EV) code-signing certificate on a FIPS 140-2 hardware token / HSM.
2. **Microsoft Partner Center & Attestation Signing**
   - Enroll in the Windows Hardware Compatibility Program (WHCP).
   - Submit the compiled `.sys` driver + INF/cat package for **Microsoft Attestation Signing** (or full HLK certification for broad Windows Server/enterprise compatibility).
3. **KMDF Kernel Driver Architecture (separate crate/repo, e.g., `rac-drv/`)**
   - Built with WDK / KMDF (`windows-drivers-rs` or C/C++), strictly **PatchGuard** and **HVCI** (Hypervisor-Protected Code Integrity) compliant.
   - `ObRegisterCallbacks`: strip `PROCESS_VM_READ`, `PROCESS_VM_WRITE`, `PROCESS_VM_OPERATION`, and `PROCESS_CREATE_THREAD` from unauthorized external handles targeting `FortniteClient-Win64-Shipping.exe`.
   - `PsSetLoadImageNotifyRoutine`: log/block unsigned or blacklisted DLLs mapping into the game process.
   - `PsSetCreateProcessNotifyRoutineEx`: detect suspended/hollowed launcher spawns.
   - Signed, authenticated IOCTL / inverted-call channel between `rac-drv.sys` and `RetroraAntiCheat.exe` service (never accept unauthenticated user-mode commands).
   - Independent security audit + kernel crash testing with Driver Verifier before any public rollout.
4. **Commercial Binary Protection (Optional)**
   - Consider VM/mutation protectors (e.g., VMProtect/Themida) or LLVM obfuscation passes strictly on the signed `RetroraAntiCheat.exe` + `rac-drv.sys` binaries — keeping AV false-positive testing in the release pipeline.
