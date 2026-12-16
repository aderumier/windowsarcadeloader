# Raw Thrills Injustice Arcade — Findings & Handoff Notes

Status: **WIP**. Target: `games/rawthrills/Injustice Arcade` (Raw Thrills UDK fighting game, Win32 `sdaemon.exe`) running under Wine with our payload + input protocol.

This file is a self-contained handoff for another AI agent to continue the work. Everything below was verified by disassembly, in-run payload logging, and crash dumps.

---

## 1. Goal & priority

1. **Stable boot** (currently crashes ~7 s in, before the frontend window).
2. **Input (user's #1 stated priority, repeated many times):**
   - 2P **fight controls** via our input protocol (port 33700).
   - **Card buttons** (per-player Card Buy / Card Scan, like the TeknoParrot reference).
   - A way to make the game see a **barcode "scan"** for the selected card (forged zbar symbol per player; card data = 8-char lowercase alnum, Code 128; 130 cards known, entries 101–130 post-date the dump).

## 2. Project layout & conventions

- Per-system payload DLL + layered YAML profile + `.windowsloader` dispatch. Game env: `WAL_RAWTHRILLS_GAME=injustice`.
- Launcher entry: `./dist/arcade-launcher run "games/rawthrills/Injustice Arcade"`.
  - argv: `[wine, wal-loader.exe, wal_rawthrills.dll, sdaemon.exe]`.
  - `--dry-run` prints env + argv.
- Build (payload only): `cargo build --profile release --target i686-pc-windows-gnu -p wal-payload-rawthrills`
  then `cp target/i686-pc-windows-gnu/release/wal_rawthrills.dll dist/payloads/wal_rawthrills.dll`.
  Full build: `./build.sh`.
- Conventions to follow:
  - `crates/launcher/src/defaults.yaml` **must cover every trick** we use (rawthrills/injustice entries are **still missing**).
  - Game list for README via `tools/gamelist.py`.
  - Machine-local overrides live in `userprofiles/` (not committed behavior), system-wide in `systemprofiles/`.

## 3. Environment specifics

- **Runner: system wine 11.18 (`/usr`)**, wired via machine-local
  `userprofiles/rawthrills/injustice-arcade.yaml` (`runner: wine-11.18`)
  (windowed 1280x720; `WAL_PATCHES: "0x19CC05:EB"` with comment).
- Screen 1920x1080, `DISPLAY=:0`.
- Physical inputs: `/dev/input/event7` + `/dev/input/event3`.
- Payload protocol v1, port 33700.
- **gdb attach / `/proc/pid/mem` are blocked** (Yama `ptrace_scope=1`) — the payload's own VEH crash handler is the only in-process data source.
- Kill stale `sdaemon`/`wal-loader` processes carefully; **avoid `pkill -f` patterns that match the calling shell**.

### Key files

| Path | What |
|---|---|
| `games/rawthrills/Injustice Arcade/Binaries/Win32/sdaemon.exe` | Game exe. Image base **0x3C0000**; section file→VMA offset **+0x3C0C00**. Also the patch target (file offset 0x19c005). |
| `games/rawthrills/Injustice Arcade/Binaries/Win32/sdaemon_orig.exe` | Unpatched backup. |
| `.../WindowsLoader/Logs/` | Game's own `Launch.log` (+ `Launch-backup-*.log`) and UE crash dumps `unreal-v10499-*.dmp`. |
| `wine-prefix/full/drive_c/wal/rawthrills/injustice-arcade/wal-rawthrills.log` | **Payload log — recreated (truncated) at each run start; line 1 = "payload loaded". Always read from line 1.** |
| `.../Binaries/Win32/TPVirtualCards.dll` | 10 MB, UPX-packed (only packed DLL in the dump). **NOT loaded in our runs** (see §8). |
| `.../Binaries/Win32/EasyHook32.dll`, `teknoparrot.ini` | `[VirtualCards] Enable=1`. Part of TeknoParrot's stack, not ours. |
| `crates/payload-common/src/crash.rs` | VEH handler (fixed, plus new code/slot dumper — **unbuilt**). |
| `crates/payload-common/src/iat.rs` | IAT hooking: `hook` / `hook_module` / `hook_ordinal` / `hook_addr`. |
| `crates/payload-common/src/screenshot.rs` | Existing GetProcAddress hook — **only wraps Direct3DCreate9/9Ex/8 on `game_modules` IATs** (WinSCard names pass through unhooked). Pattern to copy for multi-module IAT hooks. |
| `crates/payload-common/src/workarea.rs` | Home of the `game_modules` helper (locate it there — grep didn't surface it in payload-common/src). |
| `crates/payload-rawthrills/src/injustice.rs` | All 14 hooks + fake SCard; `stack()` helper at line ~79. |
| `systemprofiles/rawthrills/injustice-arcade.yaml` | P1/P2 keyboard maps incl. per-player `card`. |
| `/home/aderumier/code/jurassicpark.wine/drive_c/teknoparrot/GameProfiles/Injustice.xml` | TeknoParrot reference profile (DI inputs, per-player Card Buy/Scan). |
| `/tmp/opencode/dmp.py`, `/tmp/opencode/ab.py` | MDMP parser + scratch scripts. |

---

## 4. The crash (established mechanism, high confidence)

### Timeline (last good data: 17:26 run)

| t | Event |
|---|---|
| 990.537 | payload init |
| 990.888 | Steam `Grid::CLibraryNotInitializedException` — **benign, ignore** (happens every run) |
| 995.243 | C++ exception **caught** on tid 0xe4 (appErrorf/appCrash path; class `.PA_W`; frames 0x4f84a9-thrower / 0x53f4ee / 0x3cae16×4 / 0x4f53c1). Game continues. |
| 996.717 | `SCardEstablishContext` → `SCardListReadersW` → **AV reading 0x0 at 0x12be38c2** |
| 997.010 | `MessageBoxW "Fatal error!"` → process exit code 1 |

Game log: `[0005.37] Bringing up level` → `[0006.59] Critical error, Address = 0x12be38c2`.

### AV details

- tid 0xe4, code 0xC0000005, **reading 0x0**, EIP **0x12be38c2** — inside an **anonymous RWX pool 0x12bd0000–0x12c20000** (offset 0x138c2 into the pool).
- Registers: `eax=4` (check's NO_READERS code, unmodified since), `esi=0` (the NULL being dereferenced), `edi=0xbadc0de` (**our fake SCard ctx — proves the board/virtual-card consumer code consumed it**), `ebp=03e6bb60 esp=03e6bb5c`.
- EIP-2 = 0x12be38c0 → the faulting instruction is almost certainly `mov eax,[esi]` or similar.
- **dmp filename timestamp = file pre-created at process start; mtime = actual crash write** (mystery resolved, so name it by mtime).

### AV raw stack (esp=0x03e6bb5c)

```
03e6bc04  00000000 00000000 01a38c88 00000000 00000000 00000000 12be38c0
03e6bc24  0fdf0480 018ca7b9 0fdf0480 004a7ddb 03e6c0c4 03e6c058 ee800cb2
03e6bc44  0fdf0480 ...
```
Reading: `0x1a38c88` = establish→check return, `0x12be38c0` = EIP-2 (pool code), `0x18ca7b9` = delegate→establish return, `0x4a7ddb` = frontend-init→delegate return, `0x0fdf0480` = heap object (arg1 of 0x18ca790), `0xee800cb2` = pool data (0xEE8xxxxx range seen in earlier runs too).

### Call chain

1. Frontend init at **0x4a7ddb** → card-init delegate **0x18ca790**:
   `{ if ([obj+0x18] byte == 'A' magic) call *0x3007314;  call 0x1a38c10 ; }` (return 0x18ca7b9)
2. **0x1a38c10** (establish): alloc 0x28 via 0x440710; reads board table `[0x24daaa8]` → obj+0x10, `[0x24daaa8+4]` → obj+14; `[0x3150dd4] = obj`; calls `SCardEstablishContext` (IAT) with `&ctx = obj`; `call 0x1a37700` (ret 0x1a38c88); `test eax; jne` → log + ret.
3. Check **0x1a37700** returns: 3 = no ctx, **4 = NO_READERS** (our case), 1 = other error, 0 = success path which would `SCardConnect` (IAT 0x2240eba).
4. **The board/virtual-card consumer code then reads the ctx (edi=0xbadc0de proves it) and executes code in the anonymous RWX pool, which null-reads at 0x12be38c2.**

### Root cause hypothesis

Our fake SCard ctx (0xbadc0de) is **insufficient**: the board layer doesn't just pass the ctx back — it consumes it. The board/virtual-card layer is what TPVirtualCards (or equivalent injected code) provides in a real TeknoParrot run. We need either:

- a **fuller consistent fake SCard**: pointer-like ctx + fake reader(s) + card present + `SCardConnect` / `SCardGetStatusChange` / `SCardRead` returning the selected barcode, so the board consumer sees valid state; **or**
- **populate the board table 0x24daaa8** with our own function pointers; **or**
- a **second one-byte game patch** that skips the board path entirely.

---

## 5. sdaemon card-subsystem map (all VMA, base 0x3C0000)

| Address | What |
|---|---|
| **0x1a38c10** | establish: alloc 0x28 via 0x440710; board table → obj+0x10/0x14; `[0x3150dd4]=obj`; SCardEstablishContext(&ctx=obj); `call 0x1a37700`; ret at 0x1a38c88; `test eax; jne 0x1a38c94` (log+ret) |
| **0x1a37700** | check: 3=no-ctx / **4=NO_READERS** / 1=other error / 0=success → `SCardConnect` at IAT 0x2240eba |
| **0x1a36430** | cleanup |
| **0x1a37800** | card-state function |
| **0x18ca790** | card-init delegate: `{call *0x3007314 (only if [obj+0x18] == 'A' magic); call 0x1a38c10}`; ret 0x18ca7b9 |
| 0x18ca7c0 | sibling calling 0x1a37800 |
| **0x24daaa8** | **board table** — `[+0]` → obj+0x10, `[+4]` → obj+0x14. **Never written by sdaemon code** (only 3 read refs, all in the card cluster). Populated by **external/injected code** (the board/virtual-card layer). In our runs it's zero → card obj+0x10/0x14 = NULL board function pointers. |
| **0x3007314** | delegate slot, target of the `call *` at 0x18ca7ac (the 'A'-magic branch) |
| **0x3150dd4** | card-object global; read at 0x19cc88a/8d0/931/962 (**inside the Unknown-token function**) and the 0x1a42118–0x1a42632 cluster |
| **0x2240ed2 / 0x2240ed8 / 0x2240eba** | WinSCard IAT: ListReadersW / Establish / Connect |
| **0x19c005** | Unknown-token patch site: `74 1c` → `EB` (forces the designed non-fatal path) |
| 0x440710 | object allocator (0x28 allocation) |
| 0x4f8470 | fatal C++ thrower (see §6) |
| 0x4a7ddb | frontend init caller of the card-init delegate |

### Disassembly recipe (verified)

```bash
# file offset → VMA: VMA = file_off + 0x3C0C00   (base 0x3C0000)
dd if=sdaemon.exe of=ch.bin bs=1 skip=<file_off> count=<len_decimal>
i686-w64-mingw32-objdump -D -b binary -m i386 --adjust-vma=$((file_off+0x3C0C00)) ch.bin
```
Payload DLL: base **0x10000000**, VMA = 0x10000000 + file_off + 0xC00.

---

## 6. Other subsystems decoded

### Unknown-token function (patched)

- The `74 1c` at file 0x19c005 (VMA 0x19CC05) is the Unknown-token check. Patching to `EB` (jmp) forces the designed **non-fatal** path instead of an early hard-abort. Already in the userprofile with a comment.

### Fatal C++ thrower (VMA 0x4f8470, file 0x137870)

- Pushes object 0x3054248 (+0x1000, 0xfff, ptrs) → `call 0x55fa70`; then `push 0x2daa3f4` (throwInfo), `call 0x1ed86d8` (CRT dispatch). Frame-1 return = 0x4f84a9.
- Static slots are runtime-populated (zeros on disk).
- The 995.243 throw was the **same path, caught** — the game continued after it (it's the appErrorf/appCrash machinery, not the fatal one).

### winedbg

- **Dead end.** The AV is a first-chance exception handled by UDK's own machinery; winedbg adds no value and the slow WINEDEBUG timing changes the crash (see §8).

---

## 7. crash.rs / VEH handler (current state)

- **Quota bug fixed + verified**: separate `AV_REPORTS`/`CPP_REPORTS` (max 3 each), a `[tid X]` header line, 32-word raw stack dump. The 17:26 run produced the full AV dump (previously suppressed by the shared quota).
- Output shapes:
  - header: `crash: [tid X] …`
  - AV line: `crash: access violation (reading {target:#x}) at {addr:#x} {sym}`
  - 32-word raw stack; EBP walk ≤ 16; symbolized scan ≤ 48.
- **New (edited, NOT yet built):** `log_out_of_module_code(eip)` — called from the AV path when EIP doesn't symbolize into a module. It will hex-dump 160 B before/after EIP (`crash:   code {a:08x}: … <== eip`) and dump board slots base-anchored: `0x24daaa8+8`, `0x3007314+2`, the WinSCard IAT block `0x2240ec0+14`, and `[0x3150dd4]` + 0x30 bytes of the card object. **This is the key to reconstructing the pool function.**

### dmp parser notes (for `/tmp/opencode/dmp.py`)

- type-4 stream (module list) rva **0x71c9**: u32 count, then **108-byte records** (+0 base, +8 size, +0x24 TimeDateStamp).
- type-6 = exception record: tid@+0, code@+8, addr@+0x18, npar@+0x20.
- **No module names, no memory-data stream, thread list unreliable.**
- 17:26 dmp = 106 modules: sdaemon 0x003c0000/0x035d5000, payload 0x10000000/0x0006e000, ntdll 0x7bc80000/0x36d000, kernel32 0x7b510000, MSVCR100 0x78590000, etc. The RWX pool 0x12bd0000 is **covered by no module** → confirms anonymous.

---

## 8. Theories retired (do NOT re-investigate)

- **winedbg** — first-chance AV, handled by UDK; no data gain.
- **TPVirtualCards / EasyHook injection theory** — `sdaemon.exe` has **zero references** to TPVirtualCards/EasyHook. TPVirtualCards.dll (only UPX-packed DLL, 10 MB) is **not loaded in our runs** (only TeknoParrot's own loader uses it; we run our wal-loader).
- **The anonymous RWX pool is not TPVirtualCards and not any module** — 17:26 dmp module list (106 modules) covers nothing in 0x04000000–0x24000000.
- Note: slow WINEDEBUG runs "pass" the crash — it's a **timing race**, not a fix. Don't chase it.

---

## 9. Work state

### Completed & verified
- Barcode→character data: **130 cards**, 8-char lowercase alnum, Code 128; `RawBarcodes` has 100 entries in `UDKGame/Script/InjusticeIOSGame.u`; cards 101–130 are post-dump (v1.74, May 2022).
- All **14 payload hooks install**; fake SCard works in-run (Establish → ctx 0xbadc0de written to [obj+0]; ListReadersW → NO_READERS).
- VEH quota fix (above) — full AV dump now captured.
- 17:26 dmp fully mapped (above).
- Crash mechanism established (§4).
- Card subsystem disassembled (§5).
- dmp filename vs mtime mystery resolved.

### Active (in progress, not built/committed)
1. `crates/payload-common/src/crash.rs`: **edited, NOT built** — `log_out_of_module_code(eip)` added (see §7).
2. `crates/payload-rawthrills/src/injustice.rs`: **pool tracker (interrupted mid-implementation)**. Design:
   - Hook **kernel32!VirtualAlloc + VirtualProtect** in `init()` via the `install!` macro.
   - Log allocations **≥ 0x10000** with execute protection (0x10/0x20/0x40) **with caller stack** (reuse `stack()`; frame order: [0]=inside stack(), [1]=caller, [2]=hook, [3]=real caller → **skip 3**).
   - Cap ~64 entries.
   - Optionally hook LoadLibraryA/W for a module-load timeline.
   - **If the VA log is empty, the allocator is in a DLL** → extend to other modules' IATs via `iat::hook_module`. Pattern: the `game_modules` helper used by the d3d shims (in `workarea.rs`). First locate `game_modules` in payload-common.

### Blocked on
Identifying **what the anonymous RWX pool code is** (who allocates it, what it expects) — the thing that null-reads at 0x12be38c2. Concrete path: pool tracker + the code-byte dump = **one more build + run**.

---

## 10. Next moves (in order)

1. **Finish the VirtualAlloc/VirtualProtect(+LoadLibrary) tracker** in `injustice.rs` (design in §9). Locate `game_modules` if extending to other modules.
2. **Rebuild** (`cargo build --profile release --target i686-pc-windows-gnu -p wal-payload-rawthrills` + cp to `dist/payloads/`), **kill stale game processes**, re-run `./dist/arcade-launcher run "games/rawthrills/Injustice Arcade"` (~10 s to crash).
3. **Read `wal-rawthrills.log`** (from line 1):
   - (a) VA logs → pool allocator (sdaemon stack → file offset → disassemble);
   - (b) `crash: code 12be38xx:` lines → reconstruct the pool bytes, objdump with `--adjust-vma = dump start` → decode the function at 0x12be38c2, find the NULL (probably `mov eax,[esi]`, esi=0);
   - (c) board table 0x24daaa8 / delegate 0x3007314 / WinSCard IAT / card-obj values → what's NULL, what points into the pool.
4. **Implement the fix** (pick from §4 hypotheses):
   - full consistent fake SCard (pointer-like ctx + fake reader + card present + barcode read so the board consumer gets valid state), **or**
   - populate the board table 0x24daaa8, **or**
   - a second one-byte game patch skipping the board path
   → re-run: **pass t+6.6 → real window/frontend**.
5. **Input implementation (user priority)**:
   - board report builder,
   - forged zbar symbol per player,
   - per-player card-presence bit,
   - card-selection option + env,
   - `defaults.yaml` entries (rawthrills/injustice — **still missing**),
   - in-game verification.

---

## 11. Quick reference cheat-sheet

- sdaemon base **0x3C0000**; VMA = file + **0x3C0C00**.
- Payload base **0x10000000**; VMA = 0x10000000 + file + 0xC00.
- AV: reading 0x0 at **0x12be38c2** (pool 0x12bd0000–0x12c20000, off 0x138c2); eax=4 (NO_READERS), esi=0, edi=0xbadc0de (our ctx).
- Fake SCard ctx = **0x0badc0de** (in `injustice.rs`).
- Board table **0x24daaa8** (external-populated, zero in our runs) → obj+0x10/0x14.
- Card obj global **0x3150dd4**; delegate slot **0x3007314**; 'A' magic at obj+0x18.
- WinSCard IAT: ListReadersW 0x2240ed2 / Establish 0x2240ed8 / Connect 0x2240eba.
- Check 0x1a37700 → 3 no-ctx / **4 NO_READERS** / 1 err / 0 success→Connect.
- establish 0x1a38c10; cleanup 0x1a36430; card-state 0x1a37800; delegate 0x18ca790 (ret 0x18ca7b9); frontend init 0x4a7ddb.
- Patch: file 0x19c005 `74 1c`→`EB` (Unknown-token non-fatal).
- Payload log: `wine-prefix/full/drive_c/wal/rawthrills/injustice-arcade/wal-rawthrills.log` (read from line 1; recreated each run).
- Build: `cargo build --profile release --target i686-pc-windows-gnu -p wal-payload-rawthrills` → cp to `dist/payloads/wal_rawthrills.dll`.
- Run: `./dist/arcade-launcher run "games/rawthrills/Injustice Arcade"` (~10–15 s to crash, exit 1 after dialog).
- Inputs: `/dev/input/event7` + `event3`; port **33700**.
- Ignore: Steam `Grid::CLibraryNotInitializedException` (benign, every run).
- gdb attach / `/proc/pid/mem` **blocked** (ptrace_scope=1) → rely on the payload VEH handler.
