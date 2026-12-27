# 28.01 Native `Retrora` Settings Tab & Child Toggles Blueprint (PE-Verified)

Verified read-only against `E:\Retrora\builds\28.01-CL-30313795\28.01-CL-30313795\FortniteGame\Binaries\Win64\FortniteClient-Win64-Shipping.exe` by Neon subagent `8fb7f8a8` for ChatGPT to implement cleanly in `helper/src/modern.rs` (zero duplicate hook conflicts).

---

## 1. Root Cause of Unstyled / Invisible `Retrora` Tab Button

In `UFortSettingsScreen::NativeOnActivated` (`0xa6697e4`), UE5 binds `HandleTabButtonCreated` (`0x9e4d2a0`) and calls `RebuildTabList` (`0xa6570b8`):
1. Iterates `Registry->TopLevelSettings` (`[reg + 0xa0]`).
2. Converts each collection's `DevName` (`FString` at `+0x88`) to `FName` and calls `UFortSettingsTabData::FindTab(TabData, &TabId)` (`0xa661918`).
3. If `FindTab` returns `NULL`, it skips the collection (`0xa65717b`).
4. Sorts matching `FFortSettingsTabInfo*` entries ascending by `*(i32*)(entry + 0x04)` (`TabOrder`, `0xa64ab9a`) and calls `UFortTabListWidgetBase::RegisterTab` (`0x25b1b48`).
5. **`HandleTabButtonCreated` (`0x9e4d358..0x9e4d371`) calls `TabData::FindTab(this->TabData, &TabId)` (`0xa661918`) a second time.** If `NULL`, it returns immediately without invoking `BP_HandleTabButtonCreated` (`0x9e4d3b3`), which is what applies the icon, label, and visual styling!
6. `HandleTabSelected` (`0xa665d04`) uses `Registry->FindSettingByDevName` (`0x25bfc94`) over `Registry->RegisteredSettings` (`[reg + 0xb0]`).

### Fix: Detour `UFortSettingsTabData::FindTab` @ `0xa661918`
- Clean 16-byte prologue, **zero RIP-relative instructions**:
  `[0x8b, 0x02, 0x4c, 0x8b, 0xd1, 0x44, 0x0f, 0xb7, 0xc8, 0x44, 0x8b, 0xc0, 0x41, 0xc1, 0xe8, 0x10]`
- Signature: `extern "C" fn(tab_data: usize, fname_ptr: *const u32) -> usize`
- When `*(fname_ptr as *const u32) == RETRORA_TAB_FNAME_ID` (cached via `FName::from_wide("RetroraCollection", 1)` at `0x10933bc` when `settings.enabled == true`):
  - Lazily initialize a static `0x130`-byte `FFortSettingsTabInfo` buffer cloned from `real_find(tab_data, &account_fname)`:
    - `+0x00` (`u32`): `TabId = RETRORA_TAB_FNAME_ID`
    - `+0x04` (`i32`): `TabOrder = *(account_entry + 0x04) + 1` (sorts **immediately right after Account**)
    - `+0x08..+0x18`: zeroed (empty `TArray<UGameSettingEditCondition*>`, always visible)
    - `+0x20` (`0x108` bytes `FFortTabButtonLabelInfo`): `label_ctor` (`0x25b3880`), `label_copy` (`0x25b3140`) from `account_entry + 0x20`, overwrite `DisplayName` (`FText` at `+0x20`) with `FText::FromString("Retrora")`.
  - Return `&RETRORA_TAB_INFO`.
- **Remove the manual `RegisterTab` call** from `ue5_settings_screen_on_activated_wrapper` so `RetroraCollection` is not double-registered.

---

## 2. Verified `28.01` RVAs & Prologues

| Symbol | RVA | Calling Convention / Notes | First 16 Bytes |
| --- | --- | --- | --- |
| `UGameSettingCollection::AddSetting` | `0x19c57d4` | `extern "C" fn(this: usize, setting: usize, b_insert_at_front: u8)` — pass `0` to append | `48 89 5c 24 08 48 89 6c 24 10 48 89 74 24 18 57` |
| `NewObject<UFortSettingValueDiscreteDynamic_Bool>` | `0x27be6ec` | `extern "C" fn(outer: usize) -> usize` (pass `*(module + 0x117cc588)`). Pre-populates `("false","OFF")` and `("true","ON")`. | `48 89 5c 24 10 55 48 8d 6c 24 a9 48 81 ec c0 00` |
| `NewObject<UFortSettingValueDiscreteDynamic_Enum>` | `0x267c984` | `extern "C" fn(outer: usize) -> usize` (pass `*(module + 0x117cc588)`). Empty options initially. | `48 89 5c 24 10 55 48 8d 6c 24 a9 48 81 ec c0 00` |
| `UFortSettingValueDiscreteDynamic::AddDynamicOption` | `0x1a75ad0` | `extern "C" fn(this: usize, opt_val_fstr: *mut [u64; 2], opt_text_ftext: *mut [u64; 3])` — **BY-VALUE ABI: callee destroys BOTH args; do NOT call dtors afterward!** | `48 89 5c 24 08 48 89 6c 24 10 48 89 74 24 18 57` |
| `UFortSettingValueDiscreteDynamic_Bool::SetDefaultValue` | `0x1a75850` | `extern "C" fn(this: usize, default_val: u8)` | `40 53 48 83 ec 30 8a c2 48 8b d9 84 c0 48 8d 0d` |
| `TOptional<FString>::operator=` | `0x1d2e4d4` | `extern "C" fn(opt_fstr_dst: usize, tmp_fstr_src: *mut [u64; 2]) -> usize` (pass `setting + 0x1a8`) | `48 89 5c 24 08 57 48 83 ec 20 48 8b da 48 8b f9` |
| `FGameSettingDataSourceDynamic::Startup` | `0x19c4db0` | `extern "C" fn(this: usize, local_player: usize, cb_delegate: usize)` — ignores `this`, executes callback `r8` | `40 53 48 83 ec 20 49 8b c8 49 8b d8 e8 af d0 9a` |
| `UFortSettingsTabData::FindTab` | `0xa661918` | `extern "C" fn(tab_data: usize, fname_ptr: *const u32) -> usize` | `8b 02 4c 8b d1 44 0f b7 c8 44 8b c0 41 c1 e8 10` |
| `FString::from_wide` | `0x1503080` | Already `UE5_FSTRING_FROM_WIDE_RVA` in `modern.rs` | `48 89 5c 24 08 48 89 74 24 10 57 48 83 ec 20 33` |
| `UGameSettingRegistry::RegisterSetting` | `0x259f038` | Already in `modern.rs`. Add ALL children **before** calling `RegisterSetting` so `RegisterInnerSetting` (`0x19c5a84`) recurses properly. | `48 85 d2 0f 84 80 00 00 00 48 8b c4 48 89 58 08` |

---

## 3. Verified Struct Offsets (`UGameSetting` / `UFortSettingValueDiscreteDynamic`)

- `+0x70`: `LocalPlayer`
- `+0x78`: `SettingParent`
- `+0x80`: `OwningRegistry`
- `+0x88`: `DevName` (`FString`, assign via `0x3cc2db0`)
- `+0x98`: `DisplayName` (`FText`, assign via `0x3cc322c`)
- `+0xb8`: `DescriptionRichText` (`FText`, assign via `0x3cc322c`)
- `+0x14a`: `bReady`
- `+0x188`: `DataDynamicGetter` (`TSharedPtr<FGameSettingDataSource>`: `[ptr, ref_ctrl]`)
- `+0x198`: `DataDynamicSetter` (`TSharedPtr<FGameSettingDataSource>`: `[ptr, ref_ctrl]`)
- `+0x1a8`: `DefaultValue` (`TOptional<FString>` + `bIsSet` at `+0x1b8`)
- `+0x1c0`: `InitialValue` (`FString`)
- `+0x1d0`: `OptionValues` (`TArray<FString>`)
- `+0x1e0`: `OptionDisplayTexts` (`TArray<FText>`)

### Custom `FGameSettingDataSource` Vtable (6 slots, verified from `0xccf77f8`)
- `+0x00`: `dtor(this, flags) -> this`
- `+0x08`: `Startup` → `module + 0x19c4db0`
- `+0x10`: `Resolve(this, local_player) -> 1`
- `+0x18`: `GetValueAsString(this, out_fstr, local_player) -> out_fstr`
- `+0x20`: `SetValueFromString(this, local_player, in_fstr)` → update `Settings` (preserving `enabled` from `load_settings()`) and call `retrora_settings::save_settings(s)`
- `+0x28`: `ToString(this, out_fstr) -> out_fstr`

### Pinned `FReferenceControllerBase` (prevents GC/shutdown frees)
- `[+0x00]`: dummy vtable ptr `[noop; 3]`
- `[+0x08]`: `SharedReferenceCount: AtomicI32 = 0x4000_0000`
- `[+0x0c]`: `WeakReferenceCount: AtomicI32 = 0x4000_0000`

---

## 4. Recommended Child Toggles Inside `RetroraCollection`

Initialize `col->Initialize(local_player)` (`vtable + 0x2b8`) first, add 2 section header sub-collections (`0x25bfd94`), add children with `AddSetting(sub_col, setting, 0)`, add both headers to `col`, then call `RegisterSetting(this, col)` **last**:

- **`RetroraGameplayHeader` (`"GAMEPLAY"`)**:
  - `Bool` `"RetroraSimpleEdit"` (`"Simple Edit"`, default `false`)
  - `Bool` `"RetroraSimpleBuild"` (`"Simple Build"`, default `false`)
- **`RetroraPerformanceHeader` (`"PERFORMANCE & DISPLAY"`)**:
  - `Bool` `"RetroraZeroLatency"` (`"Zero Latency Mode"`, default `true`)
  - `Bool` `"RetroraShowPing"` (`"Show Ping HUD"`, default `true`)
  - `Enum` `"RetroraStretchedRes"` (`"Stretched Resolution"`: `("off","Off")`, `("1440x1080","1440x1080 (4:3)")`, `("1600x1080","1600x1080")`, `("1720x1080","1720x1080")`, default `"off"`)
  - `Enum` `"RetroraMaxFps"` (`"Max FPS Limit"`: `("0","Unlimited")`, `("60","60 FPS")`, `("120","120 FPS")`, `("144","144 FPS")`, `("165","165 FPS")`, `("240","240 FPS")`, `("360","360 FPS")`, default `"0"`)
