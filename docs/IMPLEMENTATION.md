# Implementation guide

Developer documentation of the Windows arcade loader: how the code is organised, how the
pieces talk to each other, the non-obvious decisions, and how to extend and debug it.
`DESIGN.md` keeps the original research notes.

## 1. Overview

```
 Linux: arcade-launcher (crates/launcher)          Wine: game.exe + payload DLL (crates/payload-<system>)

 SDL3 pads/wheels --+                              +--> TCP client --> 4 virtual sticks (atomics)
 evdev keyboards ---+--> mapping (YAML profile)    |                         |
                         |                         |                         v
                         v                         |    system emulation: the native I/O API
                    4 virtual arcade sticks --TCP--+    the game calls (e.g. iDmacDrv32 FastIO)
                                       127.0.0.1:33700

 YAML profile --> wine env, prefix, graphics, run directory --> spawn wine game.exe
```

* The launcher owns everything physical: devices, mapping, wine runner, prefix, process.
* The payload owns everything native: it exposes the arcade system's I/O API to the game and
  converts the virtual arcade sticks into native values.
* The two sides only share `crates/protocol`. No system-specific knowledge crosses the socket.

## 2. Repository layout

```
Cargo.toml                 workspace; default members = protocol + launcher (Linux build)
.cargo/config.toml         MinGW linkers for the *-pc-windows-gnu targets
build.sh                   builds everything into dist/
crates/
  protocol/                shared: virtual stick model + wire format (std only, no deps)
  launcher/                Linux binary `arcade-launcher`
    src/main.rs            CLI, run loop
    src/config.rs          layered YAML profiles
    src/defaults.yaml      built-in defaults, documents every profile key (include_str!)
    src/mapping.rs         physical source -> virtual target engine
    src/input.rs           SDL3 + evdev devices, player slots (Hub)
    src/server.rs          TCP server
    src/wine.rs            runner env, prefix, dll links, path conversion
    src/rundir.rs          symlinked run directory
    src/systems/           Linux-side description of each system (payload file, hidden files)
  payload-common/          shared by every payload DLL: TCP client, log, mapping, IAT hooks, paths
    src/crypto.rs          Taito crypto service (NESiCA, Type X)
    src/crypto_keys.rs     built-in crypto service keys
  loader/                  wal-loader.exe: starts a game with a payload loaded before its entry point
  payload-typex/           Taito Type X payload (JVS I/O board on COM2), loaded by wal-loader
  payload-rawthrills/      Raw Thrills PC payload (JAMMA USB board reports), loaded by wal-loader
  payload-ringedge/        Sega RingEdge payload (amLib devices, keychip/master PCP services), loaded by wal-loader
  payload-segashell/       Sega Amusements Shell payload (the Shell's TCP service, the I/O board), loaded by wal-loader
  payload-alls/            Sega ALLS payload (amdaemon's keychip, USB I/O board, network; the LED board), loaded by wal-loader in amdaemon and the game
  payload-seganu/          Sega Nu payload (amLib's AMEX board devices, keychip driver, system registry values; JVS), loaded by wal-loader
  payload-nesica/          NESiCAxLive payload = replacement iDmacDrv32.dll
    iDmacDrv32.def         export ordinals of the original driver (see §6.2)
    src/news.png           NESYS news picture
    build.rs               passes the .def to the linker
systemprofiles/<system>/<game>.yaml   game templates (shipped)
userprofiles/<system>/<gameid>.yaml   user overrides (optional, git-ignored)
tools/fake_launcher.py     scripted stand-in for the launcher (payload tests)
tools/scripts/             input scripts for `--input-script` (coin-start-mash.txt)
dist/                      build output: arcade-launcher, payloads/*.dll
games/, wine-runners/, wine-prefix/   local data (git-ignored)
```

## 3. Toolchain and build

* Launcher: host Rust (x86_64-unknown-linux-gnu), links the system SDL3 (`sdl3` crate,
  dynamic) and reads `/dev/input` (user must be in the `input` group).
* Payloads: `i686-pc-windows-gnu` (32-bit games) via rustup in `~/.cargo` (not in the shell
  PATH: `build.sh` prepends it) + `mingw-w64-gcc`. `x86_64-pc-windows-gnu` is installed too
  for future 64-bit games.
* `./build.sh` (env `PROFILE=dev` for debug builds) produces `dist/arcade-launcher` and
  `dist/payloads/wal_nesica.dll`. A new payload must be added to `build.sh`.
* Wine runner: the default runner is `GE-Proton11-15-x86_64` (`wine-runners/`); **all game
  tests must run on it**. When rebuilding a wine DLL (e.g. `quartz.dll` hotfixes), build from
  the GE-Proton source tree (local clone `~/code/protonge`, GE patch set applied) — never from
  plain upstream wine: the GE video stack (`quartz` + `winedmo`/`msdmo`, GStreamer-backed) only
  works as a matched set of runner DLLs, and a plain-wine build is not a drop-in replacement
  even for the same sources.
* `panic = "abort"` everywhere: no unwinding across the FFI boundary and no libgcc DLL to ship.
  The DLL only imports Windows system DLLs + UCRT api-sets (Wine provides them); check with
  `winedump -j import dist/payloads/<dll>`.
* Known harmless linker warning: `resolving _DllMain by linking to _DllMain@12`.
* Tests: `cargo test -p wal-launcher -p wal-protocol -p wal-payload-common` (host). Keep
  payload logic that can be tested in `payload-common` (pure Rust), not in the Windows-only
  crates.

## 4. Protocol (`crates/protocol`)

### 4.1 Virtual arcade stick

One per player, `MAX_PLAYERS = 4`:

| kind | names | representation |
|---|---|---|
| directions | `up down left right` | bits 0-3 of `buttons` |
| buttons | `b1 b2 b3 b4` (top row), `b5 b6 b7 b8` (bottom row) | bits 4-11 |
| system | `start coin service test` | bits 12-15 |
| card | `card` (toggles the player's card in card readers) | bit 16 |
| card keypad | `kp0`..`kp9` (e-Amusement readers' keypad: the card's PIN; Konami profiles map the numpad) | bits 17-26 |
| sticks | `lx ly rx ry` | i16, centered 0, +y = down |
| pedals | `accel brake` | i16, 0 released .. 32767 pressed |

`StickState::axis_u8()` gives the 0..255 form most arcade I/O boards use (128 = center).
Names are the single vocabulary used by profiles (`button::from_name`, `Axis::from_name`).

### 4.2 Wire format

TCP on 127.0.0.1, launcher = server (`port`, default 33700), payload = client.
Frame: `[u8 kind][u8 0][u16 LE payload_len][payload]`.

| kind | direction | payload |
|---|---|---|
| 1 Hello | both, first message | u16 version, UTF-8 name |
| 2 Input | launcher → game | 4 × (u32 buttons + 6 × i16 axes) = 64 bytes |
| 3 Output | game → launcher | u8 player, u16 id, i32 value |
| 4 Relaunch | game → launcher | UTF-8 arguments, may be empty |
| 5 Touch | launcher → game | up to 10 × (u16 x, u16 y) |
| 6 Named | game → launcher | i32 value, UTF-8 MAME output name (§6.9) |

Relaunch: when the game exits, the launcher starts it again (same run directory, input server
kept) with the profile's arguments plus these (split on spaces), `WAL_RELAUNCH=1` in its
environment (its payload appends to the log). The latest request wins; Esc still stops. The
Swarm: one run of the game per stage (payload `swarm_campaign.rs`).

The launcher sends the full state on every change plus every 100 ms, so a reconnecting payload
is up to date immediately; unknown kinds are skipped (forward compatible). Bump `VERSION` on an
incompatible change. Output ids (`protocol::output`): force feedback states for `player` (0..3),
sent on change (and refreshed every second by the payload): `FFB_CONSTANT` (1,
-10000 pushed left ..= 10000 pushed right), `FFB_SPRING` (2, the spring's stiffness,
0..=10000, below 0 pushing away from its point), `FFB_VIBRATION` (3, 0..=10000), `FFB_DAMPER`
(4, a force against the wheel's speed, 0..=10000), `FFB_SPRING_CENTER` (5, the spring's point,
-10000 full left ..= 10000 full right of the half travel, 0 until sent),
`FFB_SPRING_SATURATION` (6, the most the spring pulls, 0..=10000, full until sent) and
`FFB_VIBRATION_PERIOD` (7, milliseconds, 0: 60 ms). Lamps, recoil and the drive board's bytes
are Named outputs (kind 6, §6.9).

Sega's servo board (payload-common `servoboard.rs`): the wheel motor board of the RingEdge,
RingWide and ALLS driving cabinets (Initial D 6 to 8, K.O. Drive, Sonic & Sega All-Stars
Racing on `WAL_RINGEDGE_FFB=COM1`; Sega World Drivers Championship, Initial D Zero, Initial D
THE ARCADE on COM1), one emulation for all: 4-byte frames (command, two 7-bit values,
checksum) answered in the board's answer mode (`FA`: one status byte, or four bytes with the
set-up state, the encoder position, a command's values or a parameter read back; `FC` the
4.05 s index search); `81` most force and `83` gain (both relative to 0x40, their cold value: the game's full scale
is the wheel's full force; `81 30` three quarters at most), `80`
effects on/off and the short mode (the torque dropped 240 ms after the last frame), `84`
torque, `85` sine (frequency in half hertz, amplitude), `86` damper, `87` / `88` / `8B` the
spring's point, on/off and stiffness (0x40 cold: the board centers the wheel from power on;
Sonic sets its point only, Initial D never touches it), `9D` / `9E` / `FB` parameter pages of torques played in
steps. The board's output becomes the FFB outputs above (on change, every second again);
`WAL_SERVOBOARD_LOG=1` logs the frames.

### 4.3 Environment contract (launcher → payload)

| variable | meaning |
|---|---|
| `WAL_PORT` | TCP port to connect to |
| `WAL_LOG` | Windows path of the payload log file |
| `WAL_MAP` | `virtual=native,...` override of the payload's default mapping (from profile `native_map`; `native+native` presses several) |
| `WAL_GAME_ID` | the game's id (its profile's file name): the linked cabinets' masters of other games told apart (§6.8) |
| `WAL_<SYSTEM>_*` | system options, from profile `env` (see the system module docs) |

## 5. Launcher (`crates/launcher`)

### 5.1 Profiles (`config.rs`, `defaults.yaml`)

Layers, deep-merged in order (maps key by key, scalars/lists replaced):

1. `src/defaults.yaml` (compiled in; the reference for every key)
2. `<root>/launcher.yaml` (optional, machine wide)
3. `<root>/systemprofiles/<system>/<gameid>.yaml` (template)
4. `<root>/userprofiles/<system>/<gameid>.yaml` (user overrides, optional)

Games are launched from their **dump**: `arcade-launcher <dump dir>` (or the file itself). The
dump root holds `<gameid>.windowsloader`, a text file whose first non-comment line is the
executable path relative to the dump root (`game.exe`, `game\Game.exe`; `/` or `\`). The game id
(file name) selects the profile: `systemprofiles/*/<gameid>.yaml`, unique across systems (the
Type X2 builds of games also on NESiCA are `-typex2`, Type X builds `-typex`). Profiles carry no executable path, so the
same profiles work wherever the dumps are. The executable's folder depth below the dump root
replaces the former `exe_depth` (the whole dump root is mirrored into the run directory).
`<root>` is `--root`, else the current directory, else next to the launcher binary. `show` and
`input-test` also take a bare game id. The merged value is deserialized with
`deny_unknown_fields`, so typos fail loudly; `system` is checked first for a clear error.

Adding a profile key: add it to `defaults.yaml` (with a comment) **and** to `Profile` /
`InputConfig`; every key needs a default in the YAML since the struct has no serde defaults.

Mapping tables can disable an inherited entry with the value `none`.

`payload_install: [<path>, ...]`: where the system's payload is installed, paths from the dump
root, in place of its default name (Samurai Shodown loads `NxL2Core.dll` at run time from its
Unreal plugin folder `Onion/Plugins/NxL2CorePlugin/`).

`exe_fixed_base: true`: the run directory gets a copy of the executable without DYNAMIC_BASE, so
Wine maps it at its preferred base (rebuilt executables whose absolute addresses the
relocations miss). `initial_files`: files installed in the dump only when missing (default
settings, calibration the game then updates).

`drives: {f: F, g: G}` maps cabinet drive letters to persistent directories inside the dump
root, creating them when missing. C: and Z: are reserved. Mario Kart Arcade GP DX uses these
two separate volumes for redundant Test Mode saves (`F:\\TestMode`, `G:\\TestMode`),
bookkeeping and other cabinet data. Without the mappings its temporary save files fail to
open, so operator settings revert on every launch. The game creates timestamped settings
files itself; saves do not require a cabinet shutdown.

SQLite (a Unity game's `Mono.Data.Sqlite`: Wisdom Zombies' and Mech Dinosaur's
`D:/SettingData.db`) calls kernel32 through pointers it copied at its load, before any import
hook: its `sqlite3_open` / `_v2` / `16` (resolved through `mono_imports`) rewrite the path as
the file functions do (`drive.rs`). Without it the database opened on Wine's own `d:`, which
its mount manager gives to another disk (`/mnt/test`): another game's settings, the game's
init failed (no coins counted).

Mario Kart's NamCam (players' photos) takes its camera from Media Foundation
(`MFEnumDeviceSources`, then an asynchronous `IMFSourceReader`), which Wine lacks for video
capture (no device ever): `payload-common/src/mfcamera.rs` answers with its own device, source
and reader (RGB32 640x480, real Media Foundation samples), its picture the webcam's through
Wine's DirectShow capture (`mfcamera_dshow.rs`, Sinden cameras skipped) or a placeholder. 1.18.16:
the settings' device bytes (`[[[0xec2a08]+0x190]+0x34]`, the TestMode file after its 2-byte
check) are held: 0x1a IC card vendor (the card dispenser) off, 0x1c NamCam
`WAL_NAMCOES3_NAMCAM` (a new settings file has both on: E08-01 / E23-01 without them); the pedal
and wheel calibration (0x84f5e0) always the JVS board's ranges (pedals 0xa000..0xd000, wheel
centered 0x8000, right 0xf000), whatever the save's. `WAL_NO_MODE_CHANGE`: the game sets the
1360x768 cabinet mode at boot. `dxgi_size::fixed_size`: its swap chain's back buffer kept at
1360x768: the game resized it to the window's client size at boot and on focus changes
(`ResizeBuffers(0, 0)`) while drawing at 1360x768 (jagged picture, slow water levels, and on a
focus change the picture in a corner, white and smeared).

Mario Kart's 32-bit payload identifies v1.10.22 and v1.18.16 by their PE timestamp and
image size before applying dongle patches; each patch also checks its original bytes.
The v1.18.16 dongle persistence helper uses `ret 4`, unlike v1.10.22's `ret`.
Both versions have guarded offline Content Router bypasses. v1.18.16 also skips
the router subsystem's error-registrar calls, including E05-02 when a LAN interface
discovers a non-cabinet router; unrelated device errors still use the normal handler.
Force feedback (`WAL_NAMCOES3_FFB_MODE`, the GUI's "Effect type"): `emulated` (default;
`custom` before) makes effects from the race state in memory (v1.18.16 only); `real` plays the
steering motor board's commands the game sends on COM1 (19200 bauds, every 8 ms, any version):
`FF FF`, the spring's target (low byte, then 6 bits, `0x200` the middle), its stiffness
(0..127), 0, a damper (0..127), 0, a vibration (signed), 0. In a race: the target at the middle
with stiffness `0x23`..`0x32` and damper `0x17`..`0x32`, the target swung `0x080`..`0x380` on
hits, the vibration `+0x3F` / `-0x3F` in turn. Played as the spring (its point
`(target - 0x200) / 0x200`, higher to the right), the damper and the vibration as a constant
force. The JVS handler on COM1 passes these frames to it (`jvs.rs`).

The offline ShareK IPC
adapter exposes the 61-slot dual COM interface from `ipccl.dll` (including the
process-reboot getter v1.18.16 calls during startup); it does not connect to ShareK.

`gamescope.enabled: true` runs the game command in gamescope (`gamescope -w <width> -h
<height> <args> -- wine ...`, default args `-S stretch -f`): an X server of the game's own
screen size, scaled to the real screen. For screen modes the desktop does not have (Wine on
the desktop's Xwayland only offers its modes): Gundam Spirits of Zeon's 2 player mode starts
only on a 1280x480 screen. The stop path is unchanged (`wineserver -k`, gamescope exits with
its client).

ReShade setups of the dumps (`reshade`, `reshade_files`): some dumps rotate vertical games to a
landscape screen with a bezel through ReShade (and what it chains to: d3d8to9, dgVoodoo). The
profile lists those files in `reshade_files`; with `reshade: true` (default) they are used when
the dump has them (DXVK's `n` override already loads the game directory's DLL first; in
wined3d mode these DLLs get `n,b`), `reshade: false` hides them (portrait picture). ReShade
compiles its effects with `d3dcompiler_47`: Wine's (vkd3d) fails the CRT/bezel shaders, so
those profiles add `tricks: [d3dcompiler_47]`.

### 5.2 Input (`mapping.rs`, `input.rs`)

* `mapping.rs` is pure and unit tested. A table `source -> target` compiles into
  `Vec<(Source, Target)>`:
  * `Source` = a `RawKey` (pad button/axis, joystick button/axis/hat, key) + a `Range`
    (digital with mask, full axis, positive or negative half).
  * Source names: SDL positional with Xbox aliases (`a b x y l1 r1 l2 r2 l3 r3 dpup ...`),
    raw joystick (`button3 axis1 +axis2 -axis2 hat0up`), evdev keys (`KEY_Z`).
  * `Target` = a button bit, or an axis with optional inversion (`-ly`, `-accel`).
  * Conversions: digital → stick = full deflection (sign from inversion), digital → pedal = full;
    analog → button = past `deadzone`; full axis → pedal = rescaled to 0..32767; triggers and
    half axes are already 0..32767.
* `DeviceState` keeps the raw state of one device (`HashMap<RawKey, i32>`) and computes its
  contribution on demand. `merge()` ORs buttons and keeps the largest-magnitude axis per player,
  then applies `stick_as_dpad`.
* `Hub` (input.rs):
  * SDL3 runs on the main thread (`wait_event_timeout` 4 ms). `SDL_JOYSTICK_ALLOW_BACKGROUND_EVENTS=1`
    is required: the game window has the focus.
  * Players (`players.rs`): the devices connected at start are added in player order, the ones
    plugged later take the first free player. The order: the GUI's priority list
    (`userprofiles/players.yaml`, SDL GUIDs, P1 first), then the frontend's order
    (`WAL_PLAYER_PADS`: evdev nodes, P1 first, `;` separated, set by the Batocera generator from
    ES's players), then SDL's. Devices sharing a GUID take its entries in the frontend's order.
    A wheel (calibrated, SDL's wheel type, or a raw `input.devices` joystick) is always P1, the
    first gamepad joins it there; the others (and a second wheel) take the first free player.
    An `input.devices` entry's `player` wins.
  * Device add uses `JoyDeviceAdded` only (SDL also emits `GamepadAdded`). Gamepads known to SDL
    use `input.gamepad` (+ the device's `map` extras); other joysticks (wheels) are only opened
    if an `input.devices` entry matches their name, with raw sources. `raw: true` forces raw
    mode on a gamepad. SDL emits both Joy* and Gamepad* events for gamepads: `Hub::set` keeps
    only the kind matching how the device was opened.
  * Calibrated wheels (`wheels.rs`, `userprofiles/wheels.yaml`, machine-wide by SDL joystick
    name, written by the GUI's "Wheel calibration" wizard): opened raw (even when SDL maps them
    as a gamepad, as Batocera's `SDL_GAMECONTROLLERCONFIG` does), their raw events turned into
    gamepad ones and driven by `input.wheel` over `input.gamepad` (the wheel's mapping defaults to
    the gamepad's; the GUI's Wheel tab shows that merged table and saves its changes in
    `input.wheel`, "none" removing a gamepad entry): steering -> `leftx` (calibrated full left / right
    = -32768 / 32767), gas -> `r2`, brake -> `l2`, clutch -> `+righty` (released 0, pressed
    32767: the gamepad triggers' range, the reference of the games' test menu calibrations), each
    end with a 3 % band giving exactly its value; wheel buttons and hat directions -> the gamepad
    buttons chosen. A game's `input.devices` entry for the device wins (raw map, no calibration).
    The GUI reads them as gamepads in its Wheel tab captures (their own SDL gamepad events
    dropped); the Gamepad tab takes only the other gamepads.
  * Initial joystick axes are read at open time (pedals rest at non-zero values).
  * `keyboard_ramp_ms` (default 0): a key driving an axis (sticks, pedals) reaches full
    deflection in that time, as an analog stick or pedal pushed progressively (`Hub::frame`:
    each player's keyboards merged, then `mapping::ramp` per axis); released, the axis is back at
    once, reversed it starts from the center. Super Bikes: 1000 (lean and throttle).
  * Player slots: `devices.<name>.player`, else the lowest slot not used by another SDL device.
    Keyboards are fixed per `input.keyboard.pN` and share one global key state.
  * evdev keyboards: one reader thread per device that has KEY_A and KEY_ENTER, no grab (the
    game still receives keys through X11), autorepeat ignored; events reach the main thread
    over an mpsc channel.
  * `exit_combo` (physical gamepad names) sets `exit_requested`.
  * Force feedback (`ffb.rs`, `input.ffb`: `enabled`, `gain` %, `invert`, `gain_constant` /
    `gain_spring` / `gain_damper` / `gain_vibration` %, 0..=200, over `gain`): the server passes the
    game's outputs to the main loop (mpsc), `Hub::output` plays them on the SDL devices of that
    player. A device whose evdev node (`SDL_GetJoystickPathForID`) supports FF_CONSTANT is a
    wheel: effects through evdev, as linuxloader's evdevFfb.c (constant force at direction
    0x4000, positive levels pulling left; FF_SPRING with the game's stiffness, point and
    saturation, else the wheel's autocenter; FF_DAMPER, uploaded through EVIOCSFF directly as
    the evdev crate's damper carries no conditions, else FF_FRICTION; a sine of the game's
    period for the vibration), each uploaded once then updated in place, its autocenter off (the
    game centers it), FF_GAIN set (else the levels scaled). Gamepads rumble through SDL (strong
    motor: vibration, weak motor: the constant force, 1.5 s, refreshed by the game). Not SDL's
    haptic API for wheels.

### 5.3 Wine (`wine.rs`)

* Environment, following batocera-wine:
  * `LD_LIBRARY_PATH` order matters: 32-bit system libs, runner `i386-unix`, 64-bit system libs,
    runner `x86_64-unix`, then the runner's bundled FFmpeg (`lib/{x86_64,i386}-linux-gnu`) last,
    then any inherited value. System dirs are auto-detected and de-duplicated by canonical path
    (`/lib` vs `/usr/lib`).
  * `WINEDLLPATH`, `WINEPREFIX`, `PATH` (runner bin first), ntsync detection
    (`WINEDISABLEFASTSYNC`), quiet DXVK/VKD3D logs, `WINEDEBUG` (a value in the shell wins
    over the profile, for debugging).
  * `wow64: true` (default) sets `WINEARCH=wow64`: GE-Proton runs 32-bit games with the 64-bit
    host libraries. Without it, the runner's `i386-unix/*.so` need 32-bit host libs
    (pulse/alsa/freetype); on a host without them, audio init fails and XACT games exit (AH2
    exits with status 5).
  * `WINEDLLOVERRIDES` is accumulated by `override_dll()` and joined at the end.
* Prefix (`prepare_prefix`): created with `wineboot -u` (mono/gecko disabled) when
  `system.reg` is missing; updated when the newest mtime of the runner's `share/wine/wine.inf`
  and builtin PE DLLs (`lib/wine/{i386,x86_64}-windows`) differs from
  `<prefix>/.wal-update-timestamp` (symlinks in system32/syswow64 are removed first). Wine
  loads the prefix's copies of the builtin DLLs: a replaced runner DLL (hotfix, rebuild) only
  reaches the games through that update, which copies it in.
  GE-Proton's vkd3d and icu DLLs are always symlinked into system32 (x86_64) / syswow64 (i386).
  `PREFIX_SETTINGS` (`reg add`, applied once, recorded in `<prefix>/.wal-settings`): winebus'
  SDL, evdev and hidraw backends off, so no game of any system sees a game controller
  (winmm, DirectInput, XInput, HID): games read the I/O board the payloads emulate, a pad
  read next to it mixed the players (Dariusburst: P1's stick moved P1 and P2).
* Graphics: `setup_d3d` links DXVK (or wine builtin) d3d8/9/10core/11/dxgi into the prefix and
  sets the override to `n` (or `b`). `setup_ddraw`: `wine` = builtin ddraw; `d7vk` = runner d7vk
  as ddraw.dll plus builtin as `ddraw_.dll`; `dgvoodoo` = the game's DDraw.dll/D3DImm.dll
  (`n,b`). Runner layouts differ: `builtin_dir`/`component_dir` probe several locations.
* Paths: `unix_path()` converts the profile's Windows exe path (drive via
  `<prefix>/dosdevices/<x>:`, falling back to drive_c / `/` for C: and Z:), matching each
  component case-insensitively. `windows_path()` is the reverse (drive_c → `C:\`, else `Z:\`).
* `dry_run` makes every disk-changing step a no-op so `--dry-run` prints the exact env/command.

`dxvk_from` (profile): runner whose DXVK is linked when the game's runner ships none (plain
wine builds, e.g. `wine-9.22-amd64` with `dxvk_from: GE-Proton11-7-x86_64`).

Prefix and tricks: all the games share one prefix, `wine-prefix/full`, with every game's
winetricks verbs preinstalled (`prefix_tricks` in `defaults.yaml`; a unit test checks it holds
every system profile's `tricks`). Each profile still lists the verbs it needs in `tricks`
(installed when missing: the record of each game's needs). Verbs are applied once, recorded
in `<prefix>/.wal-tricks`, by the launcher itself (`wine/tricks.rs`): no winetricks, cabextract,
7z or unzip on the machine (Batocera ships none of the last three, so winetricks verbs taking
files out of an installer failed there). Each verb repeats winetricks' `load_<verb>`: the same
downloads and SHA-256 sums (into winetricks' cache, `~/.cache/winetricks/<package>`, which a
cache filled by winetricks serves too; a failed download is tried once more from the Internet
Archive), the same files, `*<dll>` overrides (a `regedit /S` import in both registry views) and
`regsvr32` registrations. Cabinets are read in Rust (`wine/cabinet.rs`, the `cab` crate: LZX and
MSZIP), every valid `MSCF` header of a file in turn as cabextract does, so the DirectX
redistributables, IExpress packages and Burn bundles (vc_redist 2022's `a10`/`a12`) need no
extraction run; zips through the `zip` crate. A symbolic link in a DLL's place is replaced, never
written through. Differences: `mfc42` takes `vcredist.exe` out of the VC6 setup's cabinet
(winetricks runs the setup); `vcrun2003` installs BZEdit's NSIS package silently into a work
directory, copies its three DLLs and removes BZEdit's keys and Start Menu folder (winetricks
needs 7z for NSIS); `gmdls`' 64-bit `system32/drivers/gm.dls` is a relative link (winetricks'
absolute one pointed into the prefix it was built in: dangling in every unpacked prefix
archive); `vcrun2022` copies `msvcp140.dll_x86` / `_x64` (winetricks' `-F msvcp140.dll` matched
nothing, its Wine bug 57518 fix never applied; the installer put the same 14.44 copy anyway).
Checked against the winetricks archives of 2026-11-23 (`full`, `dotnet11`, `dotnet48`, rebuilt
from scratch and compared file by file and value by value): the same files and registry, apart
from per-install values (installer temp folders, dates, machine ids, ngen images) and the runner
updated since. `dotnet48` (Veggie
Blast's own prefix) is winetricks' too: Wine Mono removed if present, .NET 4.0 as Windows XP
(`fusion=b`, `mscoree` native, the `NDP\v4\Full` and `OnlyUseLatestCLR` keys), then 4.8 as
Windows 7, which stays; no ngen run (winetricks' quoted `"${W_NGEN_CMD}"` never ran it). Winetricks
is not used at all: an unknown verb is an error, and a unit test checks every verb of the
profiles is known.
`arcade-launcher prepare <dump|id>` creates the prefix and installs them without running a game.
A new prefix is unpacked from `<prefix>.tar.gz` (`wine-prefix/full.tar.gz`) when present:
`tools/prefix-archive.sh` builds it (`prepare` into a fresh prefix, packed), so a machine's
first start downloads no winetricks verbs (Batocera: `install.sh` ships it). It is unpacked
aside then renamed (no partial prefix), without its runner stamp: the runner update rewrites
what pointed into the building machine's runner (font paths, vkd3d/icu links). Verbs added
to `prefix_tricks` after it was built are installed as usual (its `.wal-tricks`). Without an archive the
prefix is created from scratch. The archive is versioned: `prefix-archive.sh` writes
`<prefix>.version` (a build timestamp) next to it, the unpacked prefix keeps it in
`.wal-prefix-version`. A prefix of another version is replaced by the archive's at the next
start, the old prefix's `drive_c/users` (the games' saves) and `drive_c/wal` (run directories)
moved into it: a new archive reaches a machine that has a prefix already (Batocera), without
winetricks downloads there.
The frontend's "🍷 Wine prefixes" window (`gui/prefixes.rs`, opened at start when one is
missing) sets up the prefixes that have their own verbs (`prefix_tricks` without
`prefix_archive`: `full`, `dotnet11`, `dotnet48`): unpacked from `<prefix>.tar.gz` when the
machine has it (a progress bar on the archive's bytes, fed to tar by the launcher, then the
runner update and the verbs added since), or fully installed (a new prefix, every verb
downloaded, a progress bar per verb), built in `<prefix>.install` and renamed at the end (an
interrupted install leaves nothing that looks ready; the archive's `.version` written in, else
the next start would replace it by the archive). "Set up all missing" queues them, one at a
time; a game does not launch while one runs. The archives are not downloaded: they hold
installed Microsoft / NVIDIA / Creative runtimes, which their licences let us redistribute only
as their installers.
Verbs whose defaults would affect the other games of the shared prefix get registry settings
right after their install (`TRICK_SETTINGS` in `wine.rs`, none at the moment: ffdshow, tried for
Aliens Extermination's DivX movies, registers DirectShow decoders of high merit for every
game and asked each one whether to use it; the game's movie error boxes are patched out
instead).
The verbs' native DLLs (DirectMusic, xact, d3dx9, d3dcompiler...) serve every game, as the
old common prefix did: many games rely on one they do not list (Chaos Code's d3dx9_37). Native
dsound is the exception, native only for the games listing it (wine's builtin for the others,
in their WINEDLLOVERRIDES): it crashes the CRI audio games (Gaia Attack 4, Haunted Museum,
Street Fighter IV...). Native DirectPlay (`directplay`, Chase H.Q. 2) is kept the same way,
for the games listing it only, and Microsoft's Windows Script Host 5.7 (`wsh57`: VBScript,
JScript, scrrun, UltraPin's tables need its `ExecuteGlobal` / `GetRef`): the other games keep
wine's (its DLLs are `trick_dlls` in `wine.rs`, the isolated verbs `ISOLATED_TRICKS`). `physx` (PhysX system software, legacy 2.x runtimes) serves the
PhysX 2.8.1 games whose `PhysXLoader.dll` looks the runtime up in the registry (Elevator Action
Death Parade: no PhysX scene without it, crash at the first stage). `d3dx9_42`: Million Arthur
Arcana Blood imports it. `dll_overrides` (`<dll>: n | b | ...`) has the last word. The overrides
are written `*<dll>`: wine looks up `*dsound` before `dsound`, in the environment then the
registry, and winetricks writes `*dsound` keys, which a plain `dsound=b` would not beat. A
game that cannot share the prefix sets its own `prefix` (and `prefix_tricks`).

Runner hotfixes: `tools/runner-hotfixes.py [runner...]` patches known bugs of runner builds in
place (exact byte match, `<file>.orig` backup, idempotent), until the fix ships in a release.

GE-Proton11-15 (default runner since 2026-11-30) is the plain GitHub release
(`GE-Proton11-15-x86_64.tar.gz`, sha512 checked) plus `bin/winetricks`, nothing rebuilt: it ships
every runner fix sent since 11-14 too (GE patches 0135 winedmo bottom-up RGB for a negative
default stride, 0136 the `mpg4c32` MS-MPEG4 Video for Windows decoder). The prefix archives
(`full`, `dotnet11`, `dotnet48`) are rebuilt on it.

GE-Proton11-14 (default runner 2026-11-23 to 2026-11-30) was the plain GitHub release
(`GE-Proton11-14-x86_64.tar.gz`, sha512 checked) plus `bin/winetricks`: every runner fix sent to
GE-Proton so far is merged in it (the 11-12 DLL rebuilds below, the qasf / quartz / wmvcore /
winedmo / win32u / kernel32 fixes up to GE patch 0130), no DLL rebuilt or hotfixed.

GE-Proton11-12 (default runner 2026-11-08 to 2026-11-23) was the GitHub release (`GE-Proton11-12-x86_64.tar.gz`,
sha512 checked) plus `bin/winetricks`, with the PE DLLs `winedmo`, `quartz`, `mfreadwrite`,
`mfsrcsnk`, `mfasfsrcsnk`, `mfmp4srcsnk` (i386 and x86_64) rebuilt from the GE-Proton11-12 tree
(`~/code/wal-wine-build-1112`: the wine section of the tag's `protonprep-valve-staging.sh`, the
same `configure` as below, `make dlls/<dll>/all`, `strip --strip-debug`; originals in
`hotfix-backups/<arch>-windows/`). 11-12 ships every earlier fix up to GE patch 0109; added:
0110/0111 (Pokkén Tournament movies), 0112 (Wasteland Racers 2071 attract movie), and from
`~/code/protonge` branch `winedmo-video-decoder-system-memory-fallback`:
* 0113: the MPEG-4 Part 2 decoder's YUY2 D3D11 samples, which DXVK cannot create, replaced by
  system memory samples (`init_allocator` failed with `E_INVALIDARG`, every frame lost).
* 0114: the video processor converts system memory input on the CPU into its D3D output sample
  (its re-enabled D3D11 path failed and fell back to a memory sample: Unity's VideoPlayer wants
  `IMFDXGIBuffer`).
* 0115: a video decoder takes input again once its drain completed (the source reader drained it
  a second time when a sample request raced the seek back to 0: a looped movie stopped on its last
  frame after one to a few loops, 11-10 too).
Big Foot Crush's attract video needs all three. The release's unix `winedmo.so` is kept (same
24-entry unix call table as the tree's build).

GE-Proton11-10 (default runner 2026-10-19 to 2026-11-08, still in rgs for the winebat games pinned
to it) ships every fix of the GE-Proton11-7 list below
(GE patches 0072-0075, 0080, 0091, the upstream demuxer-destroy fix, no mountmgr serial probe);
it only carries `winedmo-sws-padded-output`:
* `winedmo-sws-padded-output` (GE-Proton11-10 `winedmo.so`, x86_64 and i386, rebuilt from the
  GE-Proton11-10 tree: the wine section of `patches/protonprep-valve-staging.sh` with the fix as
  `patches/ge-video-rework/0095`, `configure` per architecture, `make dlls/winedmo/winedmo.so`,
  `strip --strip-debug`; originals in `hotfix-backups/<arch>-unix/winedmo.so.orig`): the video
  conversion ran `sws_scale` straight into the caller's exactly-sized output buffer; swscale's
  SIMD output stores past the last row (24 bytes on a 216x120 RGB24 frame), over the next heap
  block's header: Target Bravo: Operation G.H.O.S.T. crashed in `RtlFreeHeap` (WM reader demux
  thread) entering its stage select. Now scaled into a padded `AVFrame`, then `av_image_copy`.
  Sent to GE-Proton (branch `winedmo-swscale-padded-output`). WoW64 runners load the
  `x86_64-unix` side for 32-bit games: patching only `i386-unix` changes nothing.

GE-Proton11-7 list (previous default runner):
* `winedmo-wow64-demuxer-destroy` (GE-Proton11-7 `winedmo.so`): the WoW64 thunk of
  `demuxer_destroy` used the create params layout, so 32-bit games destroyed a garbage demuxer
  handle; Battle Fantasia aborted with `free(): invalid size` when a coin stops the attract
  movie. Upstream Wine 2110c64d89cc; proposed for GE-Proton as a `wine-hotfixes/pending` backport.
* `quartz-find-filter` (GE-Proton11-7 `quartz.dll`, i386): rebuilt DLL, not a byte patch.
  `FindFilterByName("WMVideo Decoder DMO")` unconditionally returned the async file source
  ("Reader"), a leftover of the gstreamer-reader era: games that look the decoder up by name
  (KOF XII/XIII) got the reader, `FindPin("out0")` failed (reader pins are "Raw Video N") and
  the game's Sample Grabber was autoplug-connected to the reader's raw pin — bypassing the
  decoder, whose transform then died (`DMO_E_TYPE_NOT_SET`): black intro video with audio
  (KOF XII), crash on `GetConnectedMediaType` (KOF XIII, see `WAL_DSHOW_FIND_FILTER`). GE-Proton
  #823 looks the exact name up first and only falls back to "Reader" when no filter has it;
  the runner's `quartz.dll` (`lib/wine/i386-windows/` and the common prefix `syswow64/`) was
  replaced with a build containing that fix (GE-patched tree sources — see the runner rule in §3, not plain wine), original
  kept as `quartz.dll.orig`. Verified: KOF XII intro plays — the game connects
  `WMVideo Decoder DMO:out0 -> sample_grabber` itself and no `0x80040203` occurs.
* `quartz-vmr7-rgb24-getavailable` (same rebuilt `quartz.dll`, on top of the previous fix;
  previous build kept as `quartz.dll.pre-rgb24`): GE-Proton `patches/ge-video-rework/0073`
  + `0074`. (1) The VMR7 refused RGB24 input: its default presenter only allocates surfaces
  at the desktop depth, so `Grabber -> Video Renderer` failed with `E_FAIL`; the VMR now falls
  back to an RGB32 surface and expands the pixels. (2) The filter graph's
  `IMediaSeeking::GetAvailable` was a stub leaving its outputs untouched; games seeking to
  "earliest" seeked to stack garbage and the movie ended at once. Gouketsuji Ichizoku's opening
  needed both (see `docs/GOUKETSUJI-INTRO-VIDEO-DEBUG.md`). Build: the configured GE tree copy
  `/tmp/opencode/wine-11.0` (i386 only), `make dlls/quartz/i386-windows/quartz.dll`, then copy
  to the runner's `lib/wine/i386-windows/` (read-only: `chmod u+w` first) and the common
  prefix's `syswow64/`.
* `ddraw-overlay-emulation` (GE-Proton11-7 `ddraw.dll`, i386, rebuilt the same way: `make
  dlls/ddraw/i386-windows/ddraw.dll`; original kept as `ddraw.dll.pre-overlay`; the prefix's
  `syswow64/ddraw.dll` is a symlink to the runner's): GE-Proton
  `patches/ge-video-rework/0075`. Wine never drew DirectDraw overlays nor reported
  `DDCAPS_OVERLAY`; CRI Sofdec players (KOF Maximum Impact Regulation A) only play movies
  through a YUY2 overlay. The visible overlay is now drawn over its destination when that is
  presented. Needs wined3d on the game window (`dxvk: false` for a D3D8/9 game that also uses
  the overlay). See `docs/KOF-MIRA-INTRO-VIDEO-DEBUG.md`.
* `ge-master-video-dlls` (2026-10-09, supersedes the two `quartz` entries above): the video
  DLLs `winedmo` (PE and `winedmo.so`), `quartz`, `qasf` and `wmvcore`, i386 and x86_64, rebuilt
  from GE-Proton master (fork `aderumier/proton-ge-custom`, branch `windowsloader` = master plus
  the patches not merged yet). Master's patch 0080 stops the DirectShow parsers flushing on
  Run -> Pause: a paused renderer never got its first frame and Music GunGun! 2 hung on a
  black attract movie (`GetState(INFINITE)`). 0073 (VMR7 RGB24) is dropped on that branch: it
  no longer applied after 0067 and Gouketsuji's opening plays without it. Build: a worktree of
  the GE `wine` submodule next to links to the GE `patches`, `wine-staging`, `wineopenxr`; the
  wine section of `patches/protonprep-valve-staging.sh`; `make_vulkan -x vk.xml -X video.xml`
  (Vulkan-Headers registry) and `tools/make_specfiles`; `configure --enable-archs=i386,x86_64`
  with `FFMPEG_CFLAGS` = the GE `ffmpeg` submodule (62.x, the runner's) + its generated
  `libavutil/avconfig.h`, `FFMPEG_LIBS` = the runner's `lib/x86_64-linux-gnu` (`-rpath-link`).
  PE and unix sides must come from the same tree (the unixlib interface changed since 11-7).
  Installed in the runner (previous files `*.pre-ge-master`) **and** in the prefix
  (`syswow64/`, `system32/`): Wine loads the prefix's copies, a runner-only change is ignored.
* `winedmo-seek-flush` (2026-10-11, `winedmo.dll` i386 and x86_64, same tree, previous files
  `*.pre-seek-flush`): GE's DirectShow parser (`dlls/winedmo/winedmo_quartz_parser.c`)
  `dmo_seeking_SetPositions` took each output pin's `flushing_cs` before flushing downstream;
  its stream thread holds that lock during `Receive`, and a renderer may block in `Receive`
  until it is flushed: a seek deadlocked. SNK Heroines (its own renderer, looping movies)
  hung right after START. The downstream BeginFlush now comes first (as Windows and Wine's
  other parsers). Found with the hang watchdog (`crash.rs`, §6.1).
* `winedmo-parser-rewind-after-eos` (2026-11-02, GE-Proton11-10 `winedmo.dll`, i386 only,
  previous file `hotfix-backups/i386-windows/winedmo.dll.pre-0109`): GE patch 0009 (Arcania)
  made `dmo_seeking_SetPositions` take an absolute position equal to `seek.llCurrent` as
  unchanged (recorded, no flush, no seek); but that is the position the streams were last
  sought to, not where they are. Frenzy Express loops its MP3 music with `SetPositions(0)` on
  `EC_COMPLETE`: the parser had sent its EndOfStream, skipped the seek, never delivered again,
  and the graph's next state change waited forever for the DirectSound renderer (the game's
  window thread hung in `xshow.dll`'s window procedure, ~10 s after START). The position is now
  unchanged only while no active pin delivered a sample or EndOfStream since the last seek or
  start. GE patch `0109` on `~/code/protonge` branch `winedmo-parser-rewind-after-eos` (worktree
  `~/code/protonge-wt-parser-rewind`, pushed to the fork for a PR). Built from the
  `~/code/wal-wine-build/build` objects with the parser of the upstream chain (0080, 0091, 0100
  applied: that tree's parser predates them) plus 0109, linked out of tree, stripped. Found with
  the hang watchdog (`crash::heartbeat` called from the payload's `XIO::update`).
* Backups of replaced runner files go to `<runner>/hotfix-backups/<dll dir>/`, never next to
  the runner's DLLs: the prefix update (`wineboot -u`) copies everything in
  `lib/wine/*-windows/` into `system32`/`syswow64` and registers it, and the old
  `qasf.dll.pre-ge-master` became the registered DMO Wrapper Filter and WM ASF Reader
  (`{94297043-...}`, `{187463A0-...}`, 32 and 64 bits): DirectShow movies mixed the old qasf
  with the new winedmo. To repair a prefix: delete the `*.dll.<suffix>` copies in
  `system32`/`syswow64`, then `wine regsvr32 qasf.dll` and
  `wine C:\windows\syswow64\regsvr32.exe qasf.dll` (or let the next prefix update do it).
* Games shipping Wine's own DLLs (e.g. a dump with Wine 10.16's `d3d8/ddraw/wined3d.dll`):
  Wine loads those builtin-format DLLs **from the game dir** even with `=b` overrides, mixing
  Wine versions. `hide:` them in the profile (check with `WINEDEBUG=+loaddll`).

### 5.4 Run directory (`rundir.rs`)

`<prefix>/drive_c/wal/<system>/<game>/`: one symlink per top-level game entry, except hidden
files and the files replaced by payloads; payload DLLs are copied in under the replaced name.
The game is started from there (cwd + `C:\wal\...\game.exe`).

* The game directory is never modified, payloads stay per-game (no global DLL override).
* Old symlinks are removed on every launch; regular files are kept: files the game creates
  next to its exe persist in the run dir. Writes inside symlinked sub directories go to the game
  directory.
* Hidden: profile `hide` + `System::hidden()` + `ddraw.dll`/`d3dimm.dll` for the `wine`/`d7vk`
  graphics modes (otherwise dgVoodoo in the game dir would win the DLL search).
* `files` (profile): `<name>: <source>` files copied into the run directory next to the
  executable in place of the game's own, like the payloads (SFZ3 gets the `config.ini` its
  dump lacks, from `systemprofiles/nesica/files/`).
* Executable below the dump root (The Rumble Fish 2: `.windowsloader` = `game\Game.exe`, loading
  `..\data`). The whole root is mirrored: folders on the way
  to the executable are real directories, everything else is linked, and the game starts in
  the executable's folder.

### 5.5 Run loop (`main.rs`)

`run()`: load profile → system → `Wine::new` → resolve exe → check payload files → prefix +
graphics → run dir → payload env → print summary → (dry run stops here) → TCP server →
input hub → spawn wine (in gamescope when enabled) → loop { poll input 4 ms, broadcast on change / 100 ms, exit combo or
Ctrl-C/SIGTERM → `wineserver -k` (the game still running 5 s later: its process group killed;
the shared prefix extracted again during the run gave the game's server another folder, the
server folder being named after the prefix directory's inode), child exit → break } →
`wineserver -k` for leftovers.

Subcommands: `run` (default), `input-test` (prints the merged sticks; works without a game
profile), `show` (merged profile).

## 6. Payloads

### 6.1 Common (`crates/payload-common`)

* `start(name)`: once; opens the log (`WAL_LOG`), spawns the connection thread (reconnects
  every 500 ms; on disconnect all inputs are released).
* `input(player)`: lock-free read of the stick (atomics); call it from game threads, it never
  blocks. Fields are individually atomic (a frame can tear between two fields, harmless at
  60+ Hz polling).
* `send_output(player, id, value)`.
* `log!(...)`: timestamped lines in the log file; also logs P1 button changes (input tracing).
* `mapping::ButtonMap<N>`: `natives` (name → native id) + defaults (`virtual → native name`),
  then `WAL_MAP` overrides; `for_each_pressed()` iterates the native inputs pressed on a stick.
* `iat::hook(dll, function, replacement)`: patches the **game executable's** import table
  (only the game module's calls are redirected, nothing in system DLLs, no code patching).
  Returns the original pointer. Limits: not for `GetProcAddress`-resolved calls, nor calls from
  other DLLs; use an inline hook library if a system ever needs that.
* `paths::rewrite_drive(path, letter, target)`: generic narrow/wide drive-letter rewrite
  (unit tested), used by the hooked file APIs.
* `dshow`: DirectShow shims for games written against Windows' DirectShow, installed by an IAT
  hook of `ole32!CoCreateInstance` that wraps methods of the graph's shared vtable:
  * `WAL_DSHOW_FIND_FILTER=1` (KOF XIII Climax): `IFilterGraph::FindFilterByName` looks the
    filter up itself by the names filters report (exact, or with Wine's ` 0001` suffix) before
    Wine's. Wine returned the async file reader ("Reader") for `"WMVideo Decoder DMO"`; the game
    then asked it for pin `out0`, connected nothing to its SampleGrabber and crashed reading the
    unchecked `GetConnectedMediaType` (NULL `pbFormat`). With the shim: `Connect(WMVideo Decoder
    DMO:out0 -> SampleGrabber)` and movies play, on Wine's default graph (async reader + winedmo
    ASF splitter + DMO decoders).
  * `WAL_DSHOW_ASF_READER=1`: `RenderFile` of ASF files through the WM ASF Reader (Windows'
    topology). Kept as an option; with Wine's reader the WMA Lossless audio stream of KOF's movies
    is never delivered and playback stalls.
  * `WAL_DSHOW_TRACE=1`: logs FindFilterByName and IGraphBuilder::Connect calls.
  GE-Proton 11 has no GStreamer backend: winedmo (FFmpeg) is the only media path; its
  `demuxer_destroy` faults during probing are caught by Wine.
* `serial`: emulated serial devices (IAT hooks of CreateFile/ReadFile/WriteFile/comm calls,
  a fake handle and reply queue per device, one device per port: each `install` adds one);
  used by the NESiCA card reader, the Type X JVS board and the medal board. Calls passed
  through to Windows keep their last error untouched (no environment lookup or logging after
  them changes it): Unreal's overlapped `ReadFile` returns FALSE with `ERROR_IO_PENDING`, and a
  lazy `WAL_TRACE_FILES` lookup in the hook turned it into 203 (Samurai Shodown: "ReadFile
  Failed! Error code = cb"). Overlapped calls
  complete at once (`OVERLAPPED` result set, event signaled), `ClearCommError` reports the
  queued reply bytes. Logs the first 40 packets (`WAL_SERIAL_TRACE=<n>`: the first n). Any other COM port the
  game opens is absent (open fails, logged), whatever ports the machine has: Wine maps the machine's own
  (Batocera: COM1 = /dev/ttyS0), where nothing answers (D1GP's card reader probe: card error at boot).
* `drive`: `D:\` redirection (moved from NESiCA), folder variable chosen by the system
  (`WAL_NESICA_DDRIVE`, `WAL_TYPEX_DDRIVE`). The kernel32 file imports of the C runtimes
  loaded with the game (`msvcrt`, `msvcr70`-`msvcr120`, `ucrtbase`) are hooked too: games
  doing `fopen("D:/...")` go through the CRT (Chaos Code crashed on `fseek(NULL)`, Ikaruga
  showed a storage error). `winmm!mmioOpenA/W` paths are redirected too (Battle Gear 4 opens its
  music WAVs through them: sound effects but no music otherwise).
  `WAL_GAME_DRIVE=<letter>`: the game runs from the root of that drive, as on the cabinet:
  paths on it go to the game directory, `GetCurrentDirectoryA/W` answer `<letter>:\`,
  `GetLogicalDrives` and `GetDriveTypeA/W` report C:, the redirected drive and it as fixed
  disks (game executable's imports). Battle Gear 4 (`E`) registers the current directory's drive
  and every fixed drive in its file library and loads `\data\...` from there: under Wine it
  polled `C:\data\2D\Effects\sepia.*` forever at boot (white window, "not responding").
  Paths the game passes to Wine itself are redirected too: `winmm!mmioOpenA/W` (Battle Gear 4's
  music) and a DirectShow filter graph's `RenderFile` / `AddSourceFilter` (`CoCreateInstance` of
  CLSID_FilterGraph as IGraphBuilder / IFilterGraph2: vtable methods 13 / 14 patched once): Battle
  Gear 4 (2005) plays `E:/data/Scene/demo/attract/attract_demo.wmv` that way, not found otherwise,
  then crashed ~20 s after boot stopping its never created movie (NULL `IMediaControl`). The
  DirectShow hook is also installed for a redirected drive without a game drive (Winning
  Eleven 2008's attract movies, `D:/HCK/data/movie`); a game DLL's own file functions are
  redirected with `redirect_module`, its `mmioOpen` too (Winning Eleven 2008's sound.dll banks).
* `wasapi`: `WAL_WASAPI_SHARED=1` plays a game's exclusive-mode WASAPI stream in shared mode
  (winepulse.drv has none: Initialize fails, silence): exclusive IsFormatSupported answered for
  PCM / float, Initialize shared with `AUTOCONVERTPCM`, GetBufferSize one device period, the
  game's GetBuffer / ReleaseBuffer through a FIFO given to the device as it has room (spice2x's
  `-wasapishared`). Wine's IAudioClient / IAudioRenderClient vtables patched on the first device
  (Bishi Bashi Channel).
* `patches`: `WAL_PATCHES=<rva>:<hex>,...` game code patches from the profile (keeps game
  knowledge in profiles, e.g. known per-game patches). `WAL_PATCHES_EXE=<file>` limits
  them to one executable: test menus (`TestMode.exe`) load the payload too.
* `crash`: hang watchdog (`heartbeat()`, called by a per-frame game API: the NESiCA 2
  `NxL2Update`): when it stops for 5 s every thread of the game is suspended in turn and its
  stack logged (`hang:` lines; on x64 the exact call stack from the unwind tables, else a
  stack scan). A frozen game ("not responding", no crash) shows what it waits on.
* `memdiff`: `WAL_MEMDIFF=<module>,...` compares those modules' loaded code sections with their
  files 30 s and 90 s after start and logs each changed range (`memdiff: module+rva file ->
  memory`): what another loader's DLL patches in memory (none for the packed NxL2Core.dll
  wrapper tried with Samurai Shodown).
* `crash`: vectored exception handler logging the first access violations and MSVC C++
  exceptions (thrown type, `std::exception` message): address as
  `module+offset`, registers, EBP frame chain, stack scan, and for write overruns the text
  being written (found Cosplay Mahjong's overflow of a D3DX error message).
* `screenshot` (d3d9 and d3d8 shims): `WAL_SCREENSHOT=<s>` writes the back buffer every s seconds
  (`shot-NNNN.bmp` in the run dir, for automated tests; 32-bit and 16-bit back buffers);
  `WAL_MEMDUMP=<rva>-<rva>` also writes that range of the executable's memory with each shot
  (`mem-NNNN.bin`: finding the variables behind what a frame shows); `WAL_D3D9_FULLSCREEN_SIZE=WxH`
  creates/resets fullscreen devices with that size (Type X games ask 1280x768, which Wine does
  not emulate: 1280x800 + Wine's fullscreen scaling; many NESiCA Taito/Type X2 ports do the
  same). Logs the parameters of failing CreateDevice calls. Direct3D 8 games
  (`d3d8!Direct3DCreate8`) get the same shims with the d3d8 vtable slots and layouts
  (CreateImageSurface + CopyRects for the capture). `WAL_D3D9_FULLSCREEN=1` creates windowed
  devices fullscreen (Chaos Code's white window border); it broke SFZ3, which then stops
  presenting after its Reset. A 0x0 back buffer (the window's size, SEGA Golden Gun) takes the
  window's client size first. `WAL_D3D9_WINDOWED_SIZE=WxH` creates/resets every device windowed
  with that back buffer size and drops the `Present` source/destination rectangles, so window
  mode stretches the whole back buffer to the window: games drawing a smaller picture in the
  corner of their back buffer, of a size no fullscreen mode has (Yatagarasu: 854x480 of
  1280x720, presented to 0,0 1280x720). `WAL_D3D9_ASPECT=W:H` presents windowed devices to the
  largest centered rectangle of that aspect in the window (black bars): games stretching a 4:3
  picture over a wide back buffer (Elevator Action: 1280x768). `WAL_D3D9_MAX_FPS=N` paces
  `Present` to N frames per second: windowed devices get no vsync under Xwayland (Elevator
  Action asks interval one and ran at ~400 fps, 6 times too fast; DXVK's maxFrameRate had no
  effect). `WAL_D3D9_TRACE` also logs presents per second. Failing Resets are logged.
  Always on: a fullscreen device that cannot be created (Direct3D 8 and 9) is retried windowed
  with the same back buffer, the game window made a borderless window over the whole screen
  (Direct3D stretches the picture to it), and later devices and resets stay windowed. Under
  Xorg Wine only offers the output's real modes: on a TV without 1280x800 the 1280x768 Type X /
  NESiCA games (`WAL_D3D9_FULLSCREEN_SIZE: 1280x800`) failed `CreateDevice` with
  D3DERR_NOTAVAILABLE and quit at boot (Chaos Breaker's log on an AMD Batocera; Battle
  Fantasia and Block King had the same symptom there, working only with a forced odd video mode).
  Direct3D 8 windowed devices need a `FullScreen_PresentationInterval` of 0: the retry clears
  it (SuperCars asked 1360x768 with interval one, D3DERR_INVALIDCALL windowed otherwise).
* Games loading d3d9/d3d8 at run time (DxLib's Direct3D 9Ex in Crimzon Clover, Magical Beat)
  go through the game's `GetProcAddress`, also hooked: `Direct3DCreate9`, `Direct3DCreate9Ex`
  (`CreateDeviceEx`, `PresentEx`, `ResetEx` wrapped too) and `Direct3DCreate8`.
* Forced fullscreen on a Direct3D 9Ex device passes a `D3DDISPLAYMODEEX` built from the
  present parameters (`CreateDeviceEx`/`ResetEx` require one when not windowed).
* `font`: `gdi32!CreateFontA` hook. `WAL_FONT_CODEPAGE=932` decodes Shift-JIS face names,
  `WAL_FONT_REPLACE=from=to,...` renames faces (wine only knows the Japanese family name of a
  font under a Japanese locale), `WAL_FONT_SCALE=<f>` scales the heights (the CJK font wine
  falls back to can be much larger than the original: Crimzon Clover 0.28). Logs each font.
* `sdl`: `WAL_SDL_FULLSCREEN=1` adds `SDL_FULLSCREEN` to the game's `SDL_SetVideoMode` calls
  (SDL 1.2, Exception).
* `WAL_D3D9_QUERY_FIX=1`: `IDirect3DQuery9::GetData` goes through a scratch buffer and
  copies back only the requested size. KOF '98 UMFE / 2002 UM poll an event query with
  `GetData(&byte, 1, FLUSH)` on the first byte of their stack frame; DXVK writes the whole
  4-byte BOOL (Windows drivers honour the size), overwriting the saved EBP: the next call used
  EBP 0 (`QueryPerformanceCounter(0xffffffc8)`) and the game crashed after its first frame.
* `WAL_D3D9_UPDATE_TEXTURE_FIX=1`: an `UpdateTexture` the device refuses between two 2D
  textures is redone level by level with `UpdateSurface`, from the destination level of the
  source's top level size. Koihime Enbu uploads its 1024x1024 L8 character sprites from 1-level
  system memory textures into 11-level default pool ones: DXVK returns D3DERR_INVALIDCALL
  (source with fewer levels) and the characters stayed invisible. The first refusal is logged
  with both textures' descriptions.
* `d3dx`: the game's `D3DXCompileShader` calls without an include handler get one reading
  `#include` files from the current directory, as native d3dx9 does (Wine's compiler fails
  them: SEGA Golden Gun's blur shaders, a NULL effect, crash at boot). Always on.
* `codepage`: `WAL_ANSI_CODEPAGE=<cp>` makes the game's own `MultiByteToWideChar` /
  `WideCharToMultiByte` calls on CP_ACP use `<cp>` (932): Raiden IV converts its Shift-JIS
  movie name ("raiden4_ｃ50.m1v") itself.
  `WAL_ANSI_CODEPAGE_DLLS=<name>,...` applies those hooks and `GetACP` to named game DLLs
  as they load (up to 60 seconds), for Source engine's text conversion in Cyber Diver.
* `wcase`: `WAL_FAST_WCASE=1` makes the game's own `_wcsicmp`, `_wcsnicmp`, `towlower`,
  `towupper` (C runtime imports) fold ASCII themselves (others: the original functions). Wine's
  `towlower` maps each character with `LCMapStringW`: Fighting EX Layer stopped ~5 s twice after
  each match (GNOME "not responding").
* `dinput`: `WAL_DINPUT_DISABLE=1` gives the game a fake DirectInput (`DirectInputCreateA/W/Ex`,
  `DirectInput8Create` IAT hooks): no devices enumerated, created devices succeed with zeroed
  states and no buffered data. Games that still read the keyboard/joysticks next to their I/O
  board (Raiden IV Type X opened its test menu on the PC keyboard's `2`, also P2 start: the
  launcher does not grab the keyboard) only see the board. A fake rather than a failed creation,
  which some games treat as fatal. `WAL_KEYBOARD_STATE_DISABLE=1`: the game's
  `user32!GetKeyboardState` reports no key pressed (Wacky Races read START / VIEW on Enter /
  Right Shift that way). `WAL_DINPUT_WHEEL=<product name>`: the same fake DirectInput (A or W,
  by the interface asked for) lists one DirectInput 8 driving wheel under that name: X, Y, Z
  absolute axes taking the game's `DIPROP_RANGE`, X player 1's `lx` (`WAL_DINPUT_WHEEL_AXIS`,
  `-` inverts), Y / Z released, no buttons. D1GP Arcade's cabinet wheel is a USB "Immersion
  TouchSense Steering Wheel": it steers with its X axis, loads `<product name>.txt` (spaces
  as `_`, shipped in the dump) and merges the JVS switches only in its per-device loop.
  `WAL_DINPUT_WHEEL_Y_AXIS` / `_Z_` / `_RX_` / `_RY_` / `_RZ_AXIS` map more axes (Rx-Rz listed
  only when mapped), `WAL_DINPUT_WHEEL_BUTTONS=<virtual button>,...` the buttons in order
  (`none`: unused; default b1-b8, start, coin, service, test). The wheel follows the game's
  `SetDataFormat` (each object at the offset the game gives it) and answers
  `DIPROP_LOGICALRANGE` / `DIPROP_PHYSICALRANGE` like `DIPROP_RANGE` (GRID scales its axes by
  the logical range). `WAL_DINPUT_WHEEL_FFB=0`: no force feedback capability,
  `CreateEffect` unsupported (Showdown).
* `mouse_stick`: `WAL_DINPUT_MOUSE_STICK=<speed>` keeps the real DirectInput 8 and wraps the
  system mouse device's `GetDeviceState` (vtable slots patched from `DirectInput8Create` /
  `CreateDevice`): player 1's left stick is added to its relative X / Y, `<speed>` counts per
  poll at full tilt, sub-count remainders kept (Super Monkey Ball Ticket Blitz's trackball).
* `window`: `WAL_WINDOW_SIZE=WxH` (or `screen`: the primary monitor's size) forces the size of the game's top-level windows
  (`SetWindowPos`/`MoveWindow` IAT hooks, at 0,0); in window mode Direct3D stretches the back
  buffer to it (Crimzon Clover's DxLib computed a 5-million-pixel high window: X BadAlloc).
  `WAL_WINDOW_POPUP=1` creates the game's top-level windows as borderless popups
  (`CreateWindowExA/W` IAT hooks: `WS_POPUP`, caption/frame/system menu removed). Shikigami no
  Shiro III makes its fullscreen Direct3D 8 device on a plain overlapped window (style 0, so a
  caption and border): the window manager showed an empty frame with the desktop behind. Their
  menu bars are removed too (`SetMenu` after creation, the game's `SetMenu` dropped): Thrill
  Drive 4's window showed the DirectX sample framework's File menu above the picture.
  `WAL_HIDE_CURSOR=1`: `LoadCursorA/W` return no cursor and `SetCursor` sets none (Battle
  Gear 4's window class showed the arrow over the game).
  Always on: `ShowWindow` minimize requests of DXVK's d3d9 (also behind its d3d8) and wined3d
  are dropped. They minimize a fullscreen window when it is deactivated: a game started while
  another fullscreen window (a terminal) kept the focus was minimized at once, out of the
  taskbar, and stopped presenting.
* `jvs`: JVS packet framing (`E0` sync, `D0` escaping, size, checksum) for emulated I/O
  boards on serial ports (unit tested; output identical to ttx_monitor).
* IAT hooks chain: hooking the same import twice makes the second hook call the first one.
  NESiCA installs the D: hooks, then the card reader's CreateFile hooks in front of them.

DllMain rules (all payloads): only cheap work in `DLL_PROCESS_ATTACH` — spawning threads is
fine (they start after the loader lock is released), registry writes and IAT patching are fine
under Wine. Never wait on a thread from DllMain.

### 6.2 NESiCA (`crates/payload-nesica`)

Battle Fantasia and Spica Adventure's NESiCA releases retain JVS on `COM2` rather than
FastIO. Their profiles live under `systemprofiles/nesica/` but select `system: typex` to
load `wal_typex.dll` through wal-loader. Separate ids `battle-fantasia-nesica` and
`spica-adventure-nesica` keep them distinct from the existing Type X profiles and saves.
Both are user-confirmed working 100%, with picture and audio verified during testing.
Battle Fantasia (`game.exe` CRC32 `0xed6d3c26`) uses the existing A/B/C/D/G button layout
and `WAL_D3D9_FULLSCREEN_SIZE=1280x800`; the older executable's code patches are not
applied. Spica Adventure (`0x739bde93`) uses the standard JVS buttons and needs no patches.

Built as `wal_nesica.dll`, installed as `iDmacDrv32.dll` (Taito Type X FastIO driver). Games
import it statically, so it loads before the game entry point: no injector needed.

* **Ordinals**: games import the driver **by ordinal** (AH2: 1, 2, 5, 6). Rust/MinGW assigns
  ordinals alphabetically (DllMain would be #1), so `iDmacDrv32.def` pins the original ones:
  1 Open, 2 Close, 3 DmaRead, 4 DmaWrite, 5 RegisterRead, 6 RegisterWrite, 7/8 RegisterBuffer
  Read/Write, 9/10 Memory Read/Write, 11/12 MemoryBuffer Read/Write, 13/14 Memory Read/WriteExt.
  Verify with `winedump -j export dist/payloads/wal_nesica.dll`. Any other replacement-DLL
  payload must do the same.
* **FastIO** (`fastio.rs`): `iDmacDrvRegisterRead` answers
  per register; inputs are built on demand from the sticks into the FastIO byte layout:

  | register | value |
  |---|---|
  | 0x4120 | bytes 0..3: P1/P2 (byte0 start/service/test/ext, byte1 dirs, byte2 btn1-4, byte3 btn5-6) |
  | 0x41A0 | bytes 10..13: P3/P4, same layout |
  | 0x4128 | byte8 = P1 `lx`, byte9 = P1 `accel` (0..255) |
  | 0x4140 | coin: 1 once per press (edge), the game acks by writing 0x4140 |
  | 0x400, 0x4000, 0x4004, 0x4124, 0x41A4, 0x4150 | constants |

  Options (profile `env`), for games reading the I/O through Taito's `FIO.dll` (Dariusburst):
  * `WAL_FASTIO_COIN=counter`: 0x4140/0x4144/0x41C0/0x41C4 are coin counters (low 14 bits),
    the game consumes coins by writing `-n`. With one-shot reads FIO never credited a coin.
    Every player's coin feeds 0x4140 (Dariusburst: one credit pool, only 0x4140 consumed).
  * `WAL_FASTIO_BOARDS=2`: 0x4004 reports a second board (players 3/4), `0x00FF00FF`
    ("2nd Fast IO"); Dariusburst shows an I/O error without it.

  P1/P2 share bytes: P2 is the next bit up of each pair; test/ext are cabinet-wide.
  Native names for `native_map`: `up down left right start coin service test btn1..btn6
  ext1..ext3`. Default mapping: b1-b6 → btn1-btn6. Writes set `*DeviceResult = -1` for the
  acknowledged registers (0x4000, 0x4004, 0x4100-0x410C, 0x4180-0x418C).
  `trace()` logs each register the first time and every change of the input registers.
* **Registry** (`registry.rs`): writes `HKLM\SOFTWARE\TAITO\NESiCAxLive` and `...\TYPEX`
  values at load (32-bit view, Wine redirects to Wow6432Node) instead of hooking the registry
  API. Values the game writes back (GameResult, IOError*) are reset each launch.
  `WAL_NESICA_REG=Name=value,...` overrides (e.g. `Resolution=0` for SD).
* **D: drive** (`drive.rs`): IAT hooks on the game's kernel32 file APIs (CreateFile,
  GetFileAttributes(Ex), Create/RemoveDirectory, DeleteFile, FindFirstFile(Ex), SetCurrentDirectory,
  GetDiskFreeSpaceEx, MoveFile(Ex), CopyFile, A and W) rewrite `D:\...` to
  `<exe dir>\WindowsLoader\...` (`WAL_NESICA_DDRIVE`: relative or absolute). The run dir's
  `WindowsLoader` entry is a symlink, so data lands in the game directory (saves).
  Legacy data folders of existing dumps are moved into `WindowsLoader` by the launcher at
  start (`rundir::migrate_data_dir`, merged without overwriting). The hook table is a macro: index, name, path arguments, other arguments.
* **Crypto server** (`payload-common/src/crypto.rs`, also served by the Type X payload when a
  profile sets `WAL_NESICA_KEY`: KOF XIII Climax's Type X2 build): byte-mode pipe
  `\\.\pipe\TtxAppCtyptPipe`. Frames `FF FD <u32 size> <PUBLICKEYBLOB>` (game RSA key) and
  `FF FE <u32 size> <SIMPLEBLOB>` (content key encrypted for the service key); `FF FF` escapes
  `FF` in the size. The service key (PRIVATEKEYBLOB, 308 bytes) is `WAL_NESICA_KEY`: a built-in
  name from `crypto_keys.rs` (built in: magicalbeat, bbcf, persona4arena, bbcp,
  kofxiiiclimax, persona4ultimix, usf4, darius) or a file in the game directory (KOF XIII Climax
  ships `303002.key`, identical to the built-in one). Replies `<u32 len><blob>` (`<u32 0>` on
  error): SIMPLEBLOB for the game key, or for KOF XIII Climax (`WAL_NESICA_CRYPT_REPLY=plaintext`)
  a PLAINTEXTKEYBLOB RSA-encrypted with the game key. Uses CryptoAPI (Wine rsaenh).
  Wine fix: BBCF imports the reply with `CryptImportKey(SIMPLEBLOB, hPubKey = 0)`, which Windows
  resolves to the container's AT_KEYEXCHANGE key but Wine rejects (NTE_BAD_PUBLIC_KEY, then the
  game asserts "Decrypt failed" when a match starts).
  The game's `CryptImportKey` is IAT-hooked to pass `CryptGetUserKey(AT_KEYEXCHANGE)`.
* **NESYS message size**: requests are read whole (`ERROR_MORE_DATA` loop); BBCF uploads a
  ~60 KB play log (`UPLOAD_CONFIG`), which used to break the pipe and show "NESiCA offline".
* **BBCF shop hours**: NESiCA is disabled outside the test menu OPEN/CLOSE TIME (red
  "閉店時間を過ぎました" banner); the profile patches the check (`0x7EA80`) to always open.
  `WAL_TRACE_CRYPT=1` logs the game's CryptoAPI calls (`crypttrace.rs`); `WAL_TRACE_FILES=1`
  logs every file the game opens. BBCF data (`TXAC` .pac): `TXAC`, u32 0x10, u32 0x4C, u32 0,
  76-byte SIMPLEBLOB (RC4 40-bit, 11 zero salt bytes), RC4 data from 0x60 (`FPAC`).
  `WAL_NESICA_CRYPT=0` disables it. Verified with KOF XIII: the game decrypts the 17-byte RC4
  content key and loads its resources.
* **Card reader** (`rfid.rs`): Taito RFID board on `COM2`
  (`WAL_NESICA_RFID_PORT`), JVS framing. IAT hooks on CreateFileA/W (fake handle `0x1337`),
  Read/WriteFile, CloseHandle and the comm functions; written packets are answered into a reply
  queue. Commands: F0 reset, F1 address, 01/03/04/05 Taito, 10 id
  (`TAITO CORP.;RFID CTRL P.C.B.;Ver1.00;`), 11-13 revisions, 14 features
  (`01 07 00 08 00 12 08 00 00 00`), 20 switches, 21 coins, 26 card presence (`0x19`),
  30/31 coins, 32 card data (24 bytes: `04 C2 3D DA 6F 52 80 00` + 16-char card id,
  `WAL_NESICA_CARD_ID`, default `7020392010281502`). The virtual `card` input (F4 by default)
  toggles insertion. `WAL_NESICA_RFID=0` disables it. **Games with a card slot quit by
  themselves when the port cannot be opened** (KOF XIII Climax closed its window ~0.5 s after
  the NESYS connect).
* **Data folder**: the launcher creates `<game>/WindowsLoader` (`System::data_dirs`) before
  building the run dir, the DLL creates it too and writes the built-in `news.png` (NESYS news
  picture, referenced by the CERT_INIT reply) when missing.
* **NESYS** (`nesys.rs`, corrected with
  [FakeNesicaService](https://github.com/ArcadeMachinist/FakeNesicaService) whose layouts come
  from captures of the real service). **The connect sequence must be `CONNECT_REPLY` →
  `NWRECOVER_NOTICE` (0x103, network up) → `CERT_INIT_NOTICE`**: without the 0x103 notice
  KOF XIII Climax stays on ネットワークを初期化しています ("initializing
  network"). Real-capture formats used: LOCALNW_INFO_NOTICE interface block = MAC, IP, gateway,
  DNS, `u32 0x157c`, `u32 0`; GLOBALADDR_REPLY = `{1, 0x1a6, ip[16]}`; CERT_INIT news block
  type 8. (FREE_TICKET_REPLY is 0x12A, not 0x130.)
  Debug knob: `WAL_NESICA_NESYS_EXTRA=0x105,0x10c:01000000` sends extra notices
  after the certificate. message-mode pipe
  `\\.\pipe\nesys_games`, requests `{u32 cmd, u32 len, data}` back to back (next = +8+len),
  replies built with the `Out` helper following the C struct layouts (sizes documented next to
  each reply). Card data: `card_<id>_<type>.bin` in the D: data folder. `WAL_NESICA_NESYS=0`
  disables it; network values via `WAL_NESICA_IP/_MASK/_GATEWAY/_DNS`. AH2 does not use it.
* Not ported (yet): `GetIfEntry` hook, game-specific
  patches from `NesicaGeneric.cpp`. Games also try the NESiCAxLive launcher pipe
  (`\\.\pipe\NxLPipe...`); nobody emulates it and the games tested do not need it. Game detection by CRC is not needed: the profile says which game it is.

#### Left 4 Dead: Survivors (Type X3)

Taito / Valve, 2014: the Source engine (`left4dead2.exe`, 32-bit, Direct3D 9). The engine's
`bin\inputsystem.dll` reads the whole cabinet and loads `bin\iDmacDrv32.dll` itself
(`payload_install: [bin/iDmacDrv32.dll]`). Each device missing gives a "call the staff" screen;
the profile enables what each needs:

* **NESiCA reader** (COM2, opened by `inputsystem.dll`: `WAL_NESICA_RFID_MODULES`, the serial
  hooks on that module too). The reader thread first reads a 16-byte key from
  `C:\TypeX3Temp.dat` (absent: the thread stops before sending anything, "NESiCA reader
  error"), then between polls sends the board a challenge on JVS node `0x80 | n`
  (`WAL_NESICA_RFID_SECURITY=1`, `rfid.rs` `security`: the key file created with zeros when
  missing). The reply is a word and a 16-bit seed: the word XORed with the second output of the
  LCG `x * 0x2253 + 0x11D7` (`>> 11`) seeded with it must have `key[i & 15]` as its low byte,
  `i` the last challenge byte. Two failed answers in a row stop the reader. Its commands differ
  from the other NESiCA games' reader (same option): `32 n ...` drives the lamp (a report only),
  `26 01` is the presence (one byte, 0x19 with a card), `61` reads the card (8 header bytes and
  the 16-character id). `WAL_NESICA_CARD_AUTO=1` (set by the launcher whenever the GUI's NESiCA
  card exists, `nesica_card.rs`, as the Sega games' Aime card): the card always on the reader.
* **Card server**: NESiCA needs `+arcade_NESiCA_Accept 1` (the dump's operator setting is 0:
  "NESiCA cannot be used now"). The game then sends NESYS CARD_SELECT data type 1 and hands the
  reply's data to its `getCardInfo` parser (`CZet_net_HttpParse_getCardInfo`): newline-separated
  positional fields (result below 100, API id, card id, player id, UTF-8 name, title, level,
  classes, clan, home arcade, character, avatar parts with conditional resource/color lines,
  skill items, weapons, experience, logins...). Zeros: "the NESiCA could not be read", read again
  every 7 s. `WAL_NESYS_NEW_CARD=l4ds` answers a card without a save with a new level 1 player
  (`nesys.rs` `new_card`, name `WAL_NESICA_PLAYER_NAME`); a saved `card_<id>_1.bin` wins. Whether
  the game saves its player back (CARD_UPDATE or its HTTP `update_player`) is not verified.
* **FastIO** (`WAL_FASTIO_REGS=<reg>:<hex>,...`, fixed register values): 0x4000's top byte must
  be 1 (the universal board on the hub, else I/O error 2-1), 0x4150's low word the board's
  firmware 0x8258 (2-3); a second board in 0x4004 is an error (1-3). Start is its "ENTER
  BUTTON", which the title ignores.
* **Gun** (a USB mouse): `SetupDiGetClassDevsA(NULL, "HID")` must list a device of class
  `Mouse` (I/O error 4): `hidmouse.rs` (`WAL_NESICA_HID_MOUSE`) answers that enumeration of the
  module with one. The mouse itself (`mouse.rs`, `WAL_NESICA_MOUSE`): `inputsystem.dll`
  subclasses the game window, takes the cursor from `WM_MOUSEMOVE` and recenters it each frame
  with `SetCursorPos` (the look is the motion from the center), and sets every button from the
  `MK_` flags of any button message. The real keyboard and mouse are dropped from both message
  loops (`inputsystem.dll`'s and `engine.dll`'s, `input_filter`); the payload's
  `SetCursorPos` only moves its own center, and it posts the right stick's motion (or the
  mouse's, as a trackball on the pedal axes, the profile's `mouse_wrap`) as cursor moves from it,
  the virtual buttons (`WAL_NESICA_MOUSE_BUTTONS`, `MOUSE1`-`MOUSE5`) as `WM_LBUTTONDOWN` flags,
  wheel notches (`WAL_NESICA_MOUSE_WHEEL`, the item change). The menus point and click with
  the same cursor (from the window's center, kept inside it).
* **Grip** (a USB joystick, `grip.rs`, `WAL_NESICA_GRIP`): without a winmm joystick, I/O error
  3 (the engine's joystick check: `inputsystem.dll` counts a missing joystick up from 120 unless
  started with `-arcadeIO_InitializeSkip`, which also skips the FastIO and the reader).
  Joystick 0 of the module's winmm imports is player 1's left stick (X/Y 0..65535) with
  `WAL_NESICA_GRIP_BUTTONS` as `JOY1`...: the "Joy" controller configuration
  (`cfg\ArcadecontrollerA_Joy.cfg`: JOY8 jump, the title's and menus' decide; JOY9 duck; JOY10
  flashlight). With XInput the game would take `_XCtr`, with neither `_Org`.

`-console` of the cabinet's `load_survivors.bat` is left out (the console opened over the
title); `-w`/`-h` the screen's size. Free play (`WAL_FREEPLAY`) gives the SVP (play time)
purchase for free; NESYS online works (green icon). Verified headless: boot, attract, title,
character select and SVP purchase with the cursor, a stage played (aim, attack, first mission
cleared).

#### Groove Coaster 2: Heavenly Festival (Type X3)

Taito, 2015 (RHYTHMVADERS 2), `game.exe` 2.06.01 (32-bit, Direct3D 9, portrait 720x1280; the
dump's `game.exe` is the decrypted build, `game.exe.original` the encrypted one, the dump's
`dinput8.dll` hidden). Profile `nesica/groove-coaster-2`, `WAL_NESICA_GAME=groovecoaster`
(`groovecoaster.rs`, `groovecoaster_server.rs`):

* **Screen.** A 720x1280 window, then a 720x1280 full screen `Reset` that no monitor mode
  matches (`GW_ERR_DX_DEVICE`, `PCMain.cpp` 403): the Sonic Dash Extreme set
  (`WAL_D3D9_WINDOWED_SIZE`, `WAL_D3D9_KEEP_WINDOW`, `WAL_D3D9_ASPECT=9:16`, a popup window),
  black strips beside it (`WAL_BEZEL=black`).
* **Cabinet link.** The LAN thread (UDP 60100) names the cabinet after the last two bytes of
  the first adapter's MAC (`GetAdaptersInfo`, as hex text): 0 (a VPN or bridge adapter listed
  first under Wine) keeps the main thread waiting before the first frame. The game sees one
  adapter, the first with an IP address, with the NESYS MAC `DE:AD:BA:BE:CA:FE`.
* **DirectInput.** Its debug pad enumeration hung the boot: `WAL_DINPUT_DISABLE=1`.
* **NESiCA reader** (COM2, the Xio bus, node 1): the Type X3 reader with its security
  (`WAL_NESICA_RFID_SECURITY=1`), the key read from `C:\TypeXZEROTemp.dat`
  (`WAL_NESICA_RFID_KEY_FILE`); without it error 302.
* **NOTICE forever.** The NESYS thread starts NESiCAxLive's update downloader once certified
  (`TtxUDLSetInterval` / `TtxUDLInit` of `TtxUpdateDownloader.dll`): under Wine it waits forever
  on a lock of the DLL (an `RtlpWaitForCriticalSection ... blocked by 0000` every 60 s), the
  NESYS thread stops, the attract never leaves NOTICE. Its six imports are answered by the
  payload (started, status idle: no update delivery).
* **Boosters** (two sticks with a button on top, one player): FastIO 0x4120 (the game's
  `GWInputDeviceXioFio_BOOST`, FastIO firmware 0x823C path: the word's bits 12-17 moved to
  16-21). The test menu's I/O test: left booster up / down / left / right = player 1 up,
  player 2 up, player 1 down, player 2 down, its button player 1 button 1; right booster = player
  1 left, player 2 left, player 1 right, player 2 right, its button player 2 button 1; Select =
  player 1 start, Enter = player 2 start; coin, service, test as usual. All from player 1's
  virtual stick (`groovecoaster::switches`, replacing 0x4120's switches): the d-pad or left stick
  and b1 the left booster, the right stick or b5-b8 and b2 the right one, start Enter, b3 Select.
* **Free play** (the common option, declared in the profile): the game is in free play when
  the coins per credit setting is 0, asked of one function (+0x203450): `mov al, 1; ret`.
* **Card server** (`groovecoaster_server.rs`, the Groove Coaster card server's types and answers,
  GC-local-server-rewrite): NESYS card select = read (`<root><info>..</info><data>..</data>`
  documents, data type), card update = write, card insert = registration. Unregistered card:
  read 259 answers 23, the reissue test 27 (no reissue: else "this IC card is scheduled to be
  reissued"), then the name entry and the insert (its fields saved as sent: `fcol3` 20601 is the
  game's version, a card without it is offered the RHYTHMVADERS EX data transfer). Saves in
  `D:\groovecoaster\<card id>\`: `card.xml` (259, write 771), `detail_<pcol1>_<pcol2>_<pcol3>.xml`
  (260 one, 261 all, write 772), `bdata.xml` (264, write 776). Everything unlocked: avatars,
  items (90 each), skins, titles (418/420/422/424, counts from `data/boot/*.dat`), the songs of
  `data/boot/stage_param.dat` (428, `music_id` / `release_date`), coins 900000 (468); sessions
  401 / 402 the card server's fixed session; navigator, event reward, extra / AOU songs empty;
  the other writes (929-980) acknowledged. Rankings (NESYS 0x13) answer none.

Verified headless: boot, attract, test menu and I/O test, free play, guest play (tutorial,
song select, songs), a new card (registration, name entry), a full credit with the card (song
records and settings saved) and the returning card.

#### Puzzle & Dragons Battle Tournament (Type X3)

GungHo / Taito, 2016 (Champions of Lazuli), `game.exe` 2.130.003 JPN (32-bit; the dump's
`game.exe` is the decrypted build, `game.exe.orig` the encrypted one, `d_game.exe` a
development build). Profile `nesica/puzzle-and-dragons-battle-tournament`,
`WAL_NESICA_GAME=puzzledragons` (`puzzledragons.rs`, `wmtouch.rs`):

* **Touch screen** (the cabinet's only control). The touch device (+0x22460) wants
  `GetSystemMetrics(SM_DIGITIZER)` to report a ready integrated multi-touch digitizer (0xC1) and
  `RegisterTouchWindow` to succeed, else "touch monitor error" (checked again every frame,
  +0x22580); it reads `WM_TOUCH` with `GetTouchInputInfo` (+0x226F0, 40-byte `TOUCHINPUT`, the
  contacts by id). `wmtouch.rs` (shared with Tetote X Connect) answers these and posts the
  fingers' presses, moves and releases every 8 ms: the mouse or player 1's gun while `b1` is held
  (the orbs dragged with it), the touchpad's or touchscreen's fingers (`WAL_TOUCH_SURFACE`
  `pad` / `screen`). The real keyboard and mouse are filtered (`input_filter`), its DirectInput
  faked (`WAL_DINPUT_DISABLE`). The test menu also takes touches. The game shows no pointer: a
  red dot where player 1's mouse or gun touches (`WAL_CROSSHAIR`, `pointer_d3d11.rs`: its
  Direct3D 10 is DXVK's, on Direct3D 11).
* **Operator buttons** (FastIO 0x4120): ENTER is start (0x10), SERVICE 0x04, SELECT 0x08 (the
  FastIO native `ext4`, player 2's service bit elsewhere: `WAL_MAP=b3=ext4`). Coins are counters
  (`WAL_FASTIO_COIN=counter`, 0x4140); the game writes other values to 0x41C0 / 0x41C4 every
  frame, which are coin counters only with a second board (`WAL_FASTIO_BOARDS=2`, Dariusburst).
* **NESiCA reader** (COM2): the Type X3 reader with its security, key `C:\TypeX3Temp.dat`; the
  test menu's NESiCA test reads the card.
* **Free play** (the common option): the settings manager loads the play settings (`cost2`,
  `COS2`, 0x218 bytes: the bytes free play and free play tickets, then the continues and costs)
  with one call (+0x3EEDF); the payload takes its destination there and keeps its free play byte
  at 1 (the test menu's play settings show ON). Off: the game's own setting.
* **Title server** (`puzzledragons_server.rs`): the game sends its own HTTPS API
  (`/puzzle/game/registTenpo`, `reportError`, `version`, `getSystemParams`, `chkUpdatable`,
  `lockCard`, `savePlayHistory`, `checkNGWord`, `/puzzle/helper/*`, rankings, missions...: form
  posts `data={json}`, its request table at +0x544AF8) through NESYS command 0x27, a GET
  (`/dist/SimpleVSTeamMasterInfo.csv`) through 0x26 (`nesys.rs` `https_access`: URL, port at
  +0xC46, id at +0xC4C, size at +0xC58, header at +0xC5C, body at +0x105D; the replies those of
  0x1A / 0x1B, 0x121 then 0x122). A reply's body is a result line (1 OK; 9002, 9012-9023 errors:
  the checker +0x5DD70) and the JSON its request's parser reads: every request is answered
  `1` and `{}` (no helpers, rankings, missions: the game's own), the CSV 404 (the game keeps its
  own table). NESYS's server check `http://data.nesys.jp/alive/<n>/Alive.txt` answers `60` (a
  number, alive from 21; the body is copied into a 64-byte stack buffer: a longer one ended the
  game at the start of a credit).
* **NESiCA play**: a card the game has not registered (`WAL_NESYS_REGISTER=1`: status 23, no
  reissue) is a new player (terms, name entry, avatar, team); the card insert's JSON save (type
  1) and the card updates (type 0, after each step: customize, battles, gacha) are kept as
  `card_<id>_<type>.bin` in `WindowsLoader`; the card read (type 0) answers the latest. The
  automatic card (`WAL_NESICA_CARD_TAKE_OFF=10`) is put on the reader by a touch and stays
  there until the end of the credit (NESYS game end, the card's `unlockCard`: also the profile
  screen's timeout or "another card"), then off for 10 s at least: the title reads a card on the
  reader by itself (an always present card started credit after credit), the game ends a credit
  when the card leaves, its last screen ("do not forget your NESiCA") waits until it is off.

Verified headless: boot, attract, test menu (switch test, NESiCA test, play settings), free
play and coins, character / team / puzzle side / mode / story / helper selection by touch, a
story battle (orbs dragged, attacks, enemy turns); online: a new card's registration (name
entry), a credit with the card (customize, story battles, the gacha egg), its saves, the
returning card read back with its progress.

#### Gunslinger Stratos 2 (Type X3, 64-bit)

Square Enix / Taito, 2015, `game.exe` 2.11 JPN (64-bit, Direct3D 11, the dump patched for
jconfig: its `iDmacDrv64.dll` replaced by ours). The first 64-bit game of system `nesica`: it
imports `iDmacDrv64.dll` (by ordinal, the 32-bit driver's ordinals) and gets the payload's x86_64
build (`wal_nesica64.dll`, the system's `payloads64`). Profile `nesica/gunslinger-stratos-2`,
`WAL_NESICA_GAME=gunslinger` (`gunslinger.rs`); Japanese text with `WAL_ANSI_CODEPAGE=932`. One
player, two guns ("G devices": a trigger and a lever each, a stick pushed in too; the jump button
on the right one).

* **2D sensor CPU boards** (error 10000004): the game's built-in `ohmicX2dll` gun library
  opens COM1 (left gun) and COM3 (right gun), 38400 baud odd parity, writes to COM1 only and
  reads both. Answers end with a checksum byte (the bytes' sum 0xFF). `04` the firmware version
  (at least 0x32), `14` / `18` the test menu's board ID 0 / 1 (echoed); every frame `08`: 11
  bytes, X (10 bits from the left), Y (10 bits from the bottom), byte 8 0x80 off screen / 0x20
  trigger, byte 9 0x75 (else retried, then error); `1C`: the gun's 10 light sensors (the G device
  test's cells), all seeing while the gun is on the screen. The aim: player 1's gun or mouse on the
  pedal axes (the profile's `input.gun`), the picture's center until it moved, player 2's gun
  the right gun once it moved. The game maps X/Y through its aim adjustment (10 / 50 / 90 % of
  the screen); its default is the screen's fraction as sent (G device test verified).
* **NESiCA reader** (COM2, error 10000003): two clients on the Xio bus, NESYS then the game's
  own reader thread, each resets (`F0`) and addresses (`F1`) the node; the second one waits after
  its reset for the sense line (CTS) to drop. `rfid.rs`: the reset now clears `serial::READY`
  (the node unaddressed until the next `F1`). Type X3 security with `C:\TypeX3Temp.dat`.
* **FastIO**: the default 0x4000 (status 0x300: no error 10000002). 0x4120 (the G device test):
  bit 16 / 17 left / right lever pushed, 18 side style, 19 jump, 20 tandem style (the guns
  joined), 0x10 ENTER, 0x08 SELECT. 0x4128: the levers, one byte per axis (0x80 at rest, 0xFF
  left / up): left X, right X, left Y, right Y (`gunslinger::analogs`). The coins: 0x4140 a
  counter (`WAL_FASTIO_COIN=counter`). Controls: left stick or d-pad the left lever, right stick
  the right one, b1 / b2 left / right trigger, b7 both (the mouse's left button), b3 jump (right
  button), b4 / b5 lever pushed, b6 side style, b8 tandem style, start ENTER. Two lightguns (the
  cabinet's way): once player 2's gun moved it is the right gun, each gun's b7 fires its own gun,
  player 2's b3 / b4 are jump and the right lever pushed (the right gun's buttons).
* **First boot**: test mode's G device setting (board ID, then the aim adjustment, skipped with
  jump), saved in `D:\testmode.sav`.
* **Free play** (the common option): the system settings object (its pointer at +0x21D0758)
  holds free play (+0xF0) and the time mode (+0xBC, 時間制モード: the factory schedule sells play
  time Monday to Thursday, coins asked even in free play). The payload keeps the time mode off
  and free play as the option says (checked every 250 ms; the constructor's store at +0x31A083
  identifies the build).

* **Movies** (the BYKING intro `byking_logo.wmv`, the attract `gs2_pv*.wmv`, the tutorials): a
  DirectShow graph rendered into a Video Renderer, the WMV decoder then moved to a Sample Grabber
  set to ARGB32 and a Null Renderer (the Video Renderer kept, unconnected); the game copies the
  grabbed buffer into a dynamic Direct3D 11 texture (recorded on its deferred contexts). Three
  runner bugs, fixed in GE (`~/code/protonge` branch `quartz-sample-grabber-movies`, patches
  0123-0125, the runner's quartz.dll / msrle32.dll rebuilt): the Color Space Converter had no
  ARGB32 output (every movie skipped); msrle32 accepted a 24 to 32-bit "conversion" it only copied
  (no sample reached the grabber); the unconnected Video Renderer showed its window, white, over
  the game for the whole movie.

Verified headless: boot without errors, test menu (switch test, G device test: levers, triggers,
pushes, styles, aim at 10 / 50 / 90 %), attract in free play with its movies (the BYKING intro,
gs2_pv1), a guest play (mode and course select, briefing, the mission). NESiCA play shows
"NESiCAを使ったプレイは行えません" (no game server: national battles and card saves unavailable).
Game speed: as the original's (the menus' fast animations compared with YouTube videos).
User: game 100% working on the desktop (2026-11-17).

#### Gunslinger Stratos 3 (Type X3, 64-bit)

Square Enix / Taito, 2017, `game.exe` 2.46 JPN (64-bit, Direct3D 11): Gunslinger Stratos 2's
cabinet and code base. Profile `nesica/gunslinger-stratos-3`, the same `WAL_NESICA_GAME=gunslinger`
(`gunslinger.rs`): the sensor boards, the reader, FastIO, controls and lightguns as above. New:

* **Headset amplifier** (COM4, 9600 baud 8N1, the voice chat's headset): a text protocol, commands
  ending with LF, answers with CR, polled by its own thread. `GNA` the name, `GVE` the version,
  then `GAP` every cycle: `VNddHVddMGddHS0dMS0d` (volume at most 40, headphone volume and
  microphone gain at most 31, headset plugged, microphone on); `SVNdd` / `SHVdd` / `SMGdd` /
  `SMR0|1` set them (any 3-character answer). Without it the game's update stalled: the screen
  froze on the first boot's G device setting (FastIO read, nothing drawn). `gunslinger::amplifier`.
* **Sound device error 10000008**: Silicon Studio's Wwise (v2013.1.2, XAudio2 2.7) opens the
  XAudio2 device whose name contains "スピーカー" (Shift-JIS, the cabinet's speakers; "Digital
  Output" the second device), else its mastering voice fails (device index 0x100), no output
  device is counted and the system check raises 10000008. The profile's `WAL_PATCHES` empties the
  pattern (+0x27703B8): the first device.
* **Free play** (the common option): the credit control shows FREEPLAY when the settings object
  (pointer +0x310BD08, constructor store +0x3F0903) has +0x100 (free play) or +0xBC set; the
  payload keeps +0x100 as the option says. +0xF0 is no longer free play in this build (a 0-9
  level of the sound code), so the settings fields are per executable.
* **First boot**: the G device setting (board ID, then 照準調整に進む), as Gunslinger Stratos 2.
* **Voice chat** (TeamSpeak 3 client, `ts3client_win64.dll`): no server, its HUD showed a red
  "ボイスチャットサーバーに接続できません【ボイスチャット使用不可】" box all the time. The HUD update
  (+0x6BC300) returns at once when voice chat is off (+0xB0 of the object at +0x310BAC8 zero):
  the profile's patch makes that branch unconditional (+0x6BC383 `jmp`). Its own "Realtek Digital
  Output" playback device lookup only affects the chat.

Verified headless: first boot G device setting, test menu (main menu, system settings: free play,
continues), attract in free play with its movies (BYKING intro, gs3_pv1), a guest play (NESiCA
screen, character, mode and course select, briefing, the mission: moving, aiming, shooting).
NESiCA play unavailable (no game server).

#### Love Live! School Idol Festival ~after school ACTIVITY~ Next Stage (Type X4, 64-bit)

Square Enix / Taito, 2018, `ll3.exe` 2.4.1.000 JPN (64-bit, Direct3D 11), the satellite (rhythm
game) cabinet. Profile `nesica/love-live-school-idol-festival-after-school-activity-next-stage`,
`WAL_NESICA_GAME=lovelive` (`lovelive.rs`, `lovelive_server.rs`, `lovelive_player.rs`). The game
imports no Taito driver: `payload_loader` (the payload installed as `iDmacDrv64.dll`, loaded at
the entry point by wal-loader64).

* **I/O board** (error 3 without it): a WinUSB device (static `winusb.dll` imports, hooked),
  the interface {46C3136F-0FD5-4973-BC5A-F4A9F3528139} (`SetupDiGetClassDevsA`, opened with
  `CreateFileA`), device descriptor VID 0x0AE4 PID 0x0901 bcdDevice 0x0032 (read as BCD 32),
  bulk pipes 0x81 / 0x02, 64-byte reports. Read: byte 6 bits 0-6 rhythm buttons 1-7, 0x80
  ENTER; byte 4: 0x01 / 0x02 buttons 8 / 9, 0x04 CANCEL, 0x08 DECIDE, 0x10 SELECT, 0x20 TEST,
  0x40 SERVICE, 0x80 COIN; bytes 12-13 the coin counter (14 bits), 14-15 the last decrement
  applied (the game resends its decrement, written report bytes 0x0C-0x0D, until it is echoed);
  byte 0x28 the NESiCA reader (0x11: a card, its 16-character id at 0x30). Written: byte 0x28 bit
  6 a card read wanted. The board layout matches taitools' `ll3hook` (public domain).
* **COM2** is the Type X4 watchdog (`Tx4Wdt`, JVS framing: `01` status, `05` timeout, `04`
  start, `01` every frame), answered OK by `rfid.rs`'s port; no reader there.
* **NESiCA card**: the game polls the reader in its attract too: the card input's card, or with
  `WAL_NESICA_CARD_AUTO=1` (the GUI's card) the card only within 20 s of a player's button. The
  game then sends NESYS card select data type 0; the reply's data must be exactly the 16
  characters of the card (else the title server's `auth` gets empty ids).
* **Touch**: the game reads Windows touches (`RegisterTouchWindow`, `WM_TOUCH`; contacts cleared
  every frame, id 0 skipped; a touch device check over the HID class), but its satellite screens
  act on none (the touch panel is the center terminal's). The touch surface's fingers (the whole
  touchpad is the picture) and the mouse's left button (`kp0`, its position on the pedal axes)
  press the rhythm button of the note target touched instead: the nine circles of a song's arc,
  button 1 the top left one along the arc to button 9 the top right one (verified: buttons 1-4
  judge the left circles), within 0.11 of the picture height.
* **Free play** (the common option): the settings block (`*(*(+0xB4CD78) + 0x20)`, from
  `D:\LL3\setting_ls4_satellite.dat`), free play at +0x5C, kept every 250 ms.
* **Title server** (`lovelive_server.rs`, port of LLServer, BocuD, MIT): the NESYS certificate's
  trailing string is the server's URL as is (`WAL_NESICA_NESYS_HOST=http://127.0.0.1:37704`, the
  game appends `/basicinfo/`); the terminal id is the NESYS adapter MAC (12 characters, else no
  request). `basicinfo` answers its JSON (`base_url`, `download_url`, `key`, `iv`,
  `tenpo_index`) as one RSA-2048 block (PKCS#1 type 1, private key): the game decrypts it with the
  PEM public key of its executable (+0x596600), replaced at start by LLServer's (same length).
  Then `unlock`, `gameconfig`: the network icon green. Game requests on `/game`: AES-128-CFB
  (key the first 16 characters of `key`, IV `iv`, PKCS#7), JSON `{protocol, param, sessionkey,
  terminal}` answered `{result, response}` by `lovelive_player.rs` (LLServer's 30 protocols: auth,
  userdata get / initialize / set, gameentry, gameresult, gametotalresult, gameexit, travel,
  achievements, gacha, prints...). Players in `D:\lovelive\<card id>.json`. `WAL_LOVELIVE_SERVER=0`:
  no server (guest play, "NESiCA cannot be used now"); `WAL_LOVELIVE_SERVER_LOG=1`: every request.

Verified headless: boot, attract (the server's ranking), test menu, I/O tests (all nine buttons,
DECIDE, CANCEL, SELECT, ENTER), free play, guest play into a song, NESiCA play: a new card's
registration, a credit of two songs (results, total result, exit, the player saved: level, exp,
lives, history) and the returning card (`userdata.get`, no registration).

### 6.2b NESiCAxLive 2 (system `nesica2`, `crates/payload-nesica/src/nxl2.rs`)

NESiCAxLive 2 games (Million Arthur Arcana Blood) import `NxL2Core.dll` instead of the FastIO
driver. The original talks to the cabinet's NESiCAxLive 2 system program (shared memory
`NxLMMF_<guid>`, a launcher mapping `E408D848-...` holding the game settings as an `N2CD` blob of
typed name/value entries, `NxL2Init` fails without it and the game quits), to `iDmacDrv32.dll`
and to the card reader on a COM port. The NESiCA payload exports the 33 `NxL2*` functions (by
name, cdecl; `iDmacDrv32.def`) and the `nesica2` system installs it as `NxL2Core.dll`
(`iDmacDrv32.dll` is then not loaded):
* `NxL2GetInput`: player 1's FastIO switches rearranged as the original does (one player per
  cabinet: the API has a single player; versus is a link between cabinets): service 0x1, start
  0x2, test 0x4, up/down/left/right 0x8-0x40, buttons 1-6 0x80-0x1000. `native_map` applies.
* Coins: the FastIO coin counter, `NxL2DecreaseCoinCount` consumes it; coin and I/O status 0 (OK).
* Settings by name (`NxL2Get/SetGameSetting*`, `NxL2GetSystemSetting*`): `int Get(name, int
  *found)` returns the value (0 when unknown) and writes 1 / 0 to `found` when not NULL (seen in
  the original DLL). It used to be read as a `default` argument: the games pass a pointer (or
  NULL), returned as the value of every unknown setting (Samurai Shodown's
  `IsOnlineMatchEnabled`, `CPUTime`, `WinLimit`... got a pointer value). Values: built-in
  defaults (volumes 100, 1 coin 1 credit...), the profile's `WAL_NXL2_SETTINGS=Name=value,...`,
  then `nxl2-settings.txt` of the D: data folder (written by `NxL2UpdateGameSetting`, test menu
  changes).
* `NxL2GetAutoEndRemainderTime` -1 (0 made the game quit at boot), `NxL2CheckStoreOpenTime` -1
  (no closing announcement), `NxL2GetGameID` the registry `GameKind`.
* Card: `NxL2IsRFIDRead` is true while the `card` virtual input's card is inserted,
  `NxL2GetRFIDID` its 16-character id (`WAL_NESICA_CARD_ID`). `WAL_NESICA_CARD_AUTO=1` inserts it
  when the game starts a card read (`NxL2RequestRFID`; a gamepad has no card input).
* NESYS card requests of Fighting EX Layer, after the card is read: reissue test (0x10) and
  reissue (0x11), answered 0x117 / 0x118 (the replies have no force takeover entry: the request
  number + 0x107 from 0xF on) with a card status (status 1, the client parses 0x111-0x119
  alike; without a reply the game waits on its card screen until its countdown). Then card
  selects by XML (`<root><info>` with card_id, tenpo, mac_addr, game_id), the card server's
  request types: 259 card (`/root/card`: card_id, player_name, score_i1, achieve_status,
  fcol1-3; empty = a new card, NO-NAME), 264 binary data (`/root/card_bdata`), 401 session
  (`/root/session`: card_id, mac_addr, session_id, expires, player_id, answered by the payload;
  empty = "このNESiCAはご利用いただけません", card refused). `WAL_NESYS_HTTP_DUMP=1` also logs
  the card select parameters and card updates.
* Card progress (Fighting EX Layer): the game writes type 771 (`<data>` player_name, score_i1,
  achieve_status, fcol1-3) and 776 (`<data>` bdata: base64 of an encrypted blob, "ZACY" + size,
  fixed key: 77 bytes differ between two saves; bdata_size) after each match. A write is its
  read + 512: its `<data>` is saved as the read's answer (`/root/card`, `/root/card_bdata`, the
  card id added) in `card_<id>_<read type>.bin`. The card screen's wins/losses/rank count
  versus matches between cabinets (not changed by CPU matches).
* The player's card (`crates/launcher/src/nesica_card.rs`, `userprofiles/nesica-card.yaml`,
  the GUI's "NESiCA card" window: card id, "New card" = `7020392` + 9 random digits, player
  name): the launcher sets `WAL_NESICA_CARD_ID` / `WAL_NESICA_PLAYER_NAME` for the nesica and
  nesica2 systems, before the profile's `env` (which wins). The saves are by card id.
* `WAL_NESICA_PLAYER_NAME`: the `<player_name>` of a saved card's answer (a new card is
  registered as NO-NAME; there is no name entry, the card server's web site set it). The game
  then writes the card back with that name.
* Every function logs its first call (`nxl2: <name> called`).
* 64-bit games (The King of Fighters XIV: Direct3D 11, XAudio2.8) get the payload's x86_64
  build, `wal_nesica64.dll` (`System::payloads64`, chosen when the executable is PE32+; same
  source, `build.sh` builds both).
* `WAL_NESICA_NESYS_HOST`: the server list of the NESYS certificate (`CERT_INIT_NOTICE`,
  `key=value,...`, default `card_id=...`). KOF XIV also reads `ms` and `ss` from it and crashed
  on the missing keys (NULL string, `game.exe+0x41d87`) right after the certificate.
* HTTP access through the service (`HTTPACCESS_GET/POST_REQUEST` 0x1A/0x1B, `http_access` in
  `nesys.rs`): request `{url[1024], proxy[1024], auth 32+32, 6 x u32 (port at +0x844, body size
  at +0x854), header[1025], body}`, answered `HTTPACCESS_START` {1} then `HTTPACCESS_REPLY`
  `{header[1025] aligned 4, u32 status 200, error 0, sequence, size, body}`. Million Arthur posts
  card-service reads to the certificate's `ms` server (`card_id=...&command=256&data=<xml>&
  type=8456` / `9220`) and parses the body from its third byte (`1\n` then the XML) with MSXML:
  `/root/match_conf` (its `record` children), a `_com_error` E_POINTER abort ("Runtime Error!")
  when missing. The reply is `1\n` + `<root><match_conf></match_conf></root>` (no online
  match). `WAL_NESYS_HTTP_DUMP=1` writes each request to `http-<seq>.bin` in the data folder.
* `WAL_NESICA_NESYS_OFFLINE=1`: the service answers the start and connect requests, then sends
  `NW_ERROR` (0x101, code 0x20000011 of a real capture) instead of the network notice and the
  certificate: the game plays offline. Without any service (`WAL_NESICA_NESYS=0`) Samurai
  Shodown waits forever on "initializing network". Samurai Shodown runs this way (as other
  loaders do): online, it reads its card object storage before each fight (below) and waits.
* `<module>!<rva>:<hex>` entries of `WAL_PATCHES` patch a DLL loaded after the payload (an
  Unreal plugin's library), applied as soon as it is loaded.
* The second u32 after the reply header is what the games' NESYS libraries read as the
  request's error code (Samurai Shodown's `NxL2NESYSLib.dll`: -1 = failed, 0 = parse the body;
  nothing compares an HTTP status with 200). Samurai Shodown's card object storage (multipart
  posts: `object_data`, `bucket_id`, `index`, `type` 442, read before the first fight) is
  answered 404 for now; its expected reply body is not known yet (the game stays on
  "loading..."). Experiments: `WAL_NESYS_OBJECT_REPLY=<status>:<body>` (`\n` escapes) and
  `WAL_NESYS_HTTP_SWAP=1` (status in the second field, object storage only).
* `WAL_NESYS_TRACE=1` (`nesystrace.rs`): logs the game's messages on the NESYS pipe both ways,
  whatever serves it (finding what a game expects; Million Arthur opens the pipe once at boot).

**NESYS online for a new NESiCAxLive 2 game (how KOF XIV and Million Arthur were brought up).**
These games embed their own NESYS client library (`NxLNesys*` classes in KOF XIV) and talk to
the `nesys_games` pipe themselves (not through `NxL2Core.dll`). Expected sequence, all logged by
`nesys:` lines (`WAL_NESYS_TRACE=1` for the raw bytes): `CLIENT_START` 0x1 -> 0x10D;
`CONNECT_REQUEST` 0x2 -> 0x10E, notices 0x103 (network up) and 0x107 (certificate); then the
game asks the service version 0x18, global address 0x15, adapter 0x17, local network 0x14,
income mode 0x20, and (Million Arthur) HTTP posts 0x1B; later 0x4 game start, 0x1D income start.
* Start with NESYS on and `WAL_NESICA_NESYS_HOST: card_id=7020392010281502,ms=127.0.0.1,ss=127.0.0.1`
  (both games need `ms` and `ss`; the NESiCA 1 games only read `card_id`, hence not the default).
* Nothing sent after the 0x107 certificate, stuck on 初期化中です (the green NESiCA icon only
  means certified): the game's session waits for a value the certificate lacks. Million Arthur:
  its CERT_INIT handler (found through the `card_id` string's references) stores `ms` at
  session +0x20, and the session's state machine (step 1 -> 8, its `+0x1c`, each step gated by
  a field set from a notice, then a request) never leaves step 1 while it is NULL. KOF XIV
  crashed on it instead (NULL `ms`, `game.exe+0x41d87`).
* `crash: access violation` right after a NESYS message: look at the faulting code's string
  arguments (keys looked up in the certificate's list, XML paths...).
* "Microsoft Visual C++ Runtime Library: Runtime Error! ... terminate it in an unusual way":
  an uncaught C++ exception; the crash log names it (`crash: C++ exception .?AV_com_error@@` =
  a COM/MSXML smart-pointer call, HRESULT 0x80004003 = a NULL node) with the return addresses
  of the thrower; the XPath strings next to the call give the node the game wants
  (`/root/match_conf`). 64-bit games too (Tekken 7 Round 2:
  `.?AVConnectionRefusedException@Net@Poco@@`, a server on the wrong port).
* An unanswered request logs `nesys: unhandled command 0x..` and the game waits: the command
  ids (requests 0x1-0x2B, replies and notices 0x101-0x12A) are listed in `nesys.rs` (`cmd`).
* HTTP posts: dump them (`WAL_NESYS_HTTP_DUMP=1`), the form's `type` says what is read; reply
  formats differ per game (Million Arthur skips 2 bytes and wants XML; the Groove Coaster card
  server format is `1\n1,1\n<xml>`). Only the replies the game parses matter: find the parse
  code from the reply handler (0x122: the client copies the body to its session object) and
  its XPath strings.
* NxL2 settings the game reads are logged (`nxl2: setting <name> = ...`): e.g. KOF XIV's
  `Resolution` (0 = 720p, 1 = 1080p).

**Theatrhythm Final Fantasy All-Star Carnival (Unity 5.3 Mono, 64-bit, `theatrhythm.rs`).** No
`NxL2Core.dll`: the C# code DllImports three plugins of `game_Data/Plugins`, all three replaced by
`wal_nesica64.dll` (profile `payload_install`):
* `ismACIO.dll` (I/O board): `GetInputD` bits right lever 0x1-0x8, left lamp switch 0x20, Enter
  0x80, left lever 0x100-0x800, Select 0x1000, Test 0x2000, Service 0x4000, coin 0x8000, right
  lamp switch 0x10000; `GetCoin` / `DecreaseCoin` a coin counter; `GetStatus` 2 (OK). Natives
  for `native_map`: `lup ldown lleft lright llamp rup rdown rleft rright rlamp select enter test
  service coin`; the right lever also follows the right stick (`rx`/`ry` past half way).
* `NESiCAReader.dll`: XIO status idle (1), `Read(timeout)` waits for the `card` input's card
  (the game wants the reader empty when it starts reading: insert the card at the title, not
  with `WAL_NESICA_CARD_AUTO`), `GetID` returns non-zero with the 16 characters.
* `SimpleNesys.dll` (HTTPS REST client, not the `nesys_games` pipe), `theatrhythm_nesys.rs`:
  ONLINE_MODE after `NESYS_START_ONLINE_MODE`, maintenance time -2 (-1 turns the reader off),
  the certificate's `card_server` the payload's own (`127.0.0.1:33702`), `game_server` the
  Photon address (must not be empty); card data `error_number` 0 (2020 would start the NESYS
  registration); requests answered at once (handle > 0, status OK); `NESYS_PARSE_JSON` calls
  back for each wanted key (names ANSI, strings UTF-16, booleans 4-byte). `WAL_THEATRHYTHM_SERVER=0`:
  STANDALONE_MODE, every request -4, guest play only.
* Card server (`theatrhythm_server.rs` HTTP, `theatrhythm_player.rs` answers, records
  `theatrhythm-server/<card>.json`): Unity `JsonUtility`, so every field is sent (no null).
  Errors are HTTP 200 + `result` `NG` + `code` (a non-2xx body is never read); `service/echo`
  must be non-JSON (`OK`; JSON counts as an error); `service/version`'s `serviceVersion` must be
  the game's (`GameVersion` header) or error 31001; `event/musicscoreranking` 404; one
  `info/banner` info URL at least (the Information screen divides by their count); first play =
  `user/profile` NG `#004` (no name entry), the record made at `user/accountlogin`; optional
  services NG (play bonus U011, score ranking U013, domination U006/U004 with `eventInfo:{}`,
  raid boss U019/U018); 3 parties of 4 characters; the song list 0 or >= 11 songs and not 20
  (the client asks for details 10 at a time and divides by zero otherwise): the 171 default
  medleys + the unlocked and played ones; 6 levels per song detail. Saved: `playupdate` (gains
  summed, scores, parties, settings, characters' absolute exp), `playreward` (unlocks, absolute
  medals / crystals, title), `playresult` (titles), `infoupdate`, `shopbuy`. Collection cards'
  rarity is not kept (their table is in an asset bundle).
* Managed code (`theatrhythm_mono.rs`, payload-common `mono.rs` `Mono::replace`: a jump at the
  start of the method's compiled code, `mono_compile_method`; small methods may be inlined, so
  only larger ones): `ServerManager.SetProtcol` does nothing (the card server stays `http://`),
  `PhotonManager.Connect` sets `Online` for the boot / attract checks (no lobby option) and
  `Standalone` for a credit (`GameStart` passes an option, even empty: `Online` would wait for a
  room forever, black screen), `Disconnect` does nothing. The matching server is checked every
  30 s in attract and gates the NESiCA reader.
* Mono loads each plugin by full path: the first copy loaded hooks game.exe's and mono.dll's
  `LoadLibraryW/ExW` so the other names return this module (one state).
* Touch screen = Unity's mouse (Windows player): pointer `accel`/`brake`, touch `b7`, messages
  posted and real ones filtered as Chase Chase Jokers; raw input registration and Unity's
  XInput (`GetProcAddress`) hidden. The pointer is a red dot drawn over the picture
  (payload-common `pointer_d3d11.rs`: DXGI `Present`/`Present1` hooked through a swap chain of
  the payload's own, drawn in a device context state of its own);
  `WAL_THEATRHYTHM_POINTER=arrow` keeps the Windows cursor shown and warped instead, `none` hides it.
* `NanoTS_PTool_win8.exe` (touch panel setup / calibration / `connection:state`, polled) answers
  "Not connected" without the USB controller (error 15001): mono.dll's `CreateProcessW` runs
  `cmd.exe /c echo Connected` instead.
* D:\ (settings, bookkeeping, logs) through mono.dll's file functions (`drive::redirect_module`).
* The dump's `Assembly-CSharp.dll` is another loader's modified build (free play, checks
  removed, data in `.\`): the profile installs `Assembly-CSharp_org.dll` (the original) instead.

**Tetote X Connect (Unity 2018.4 Mono, 64-bit, `tetote.rs`).** `Vision.exe`, a portrait
1080x1920 touch screen rhythm game. The payload is loaded at the entry point (`payload_loader`,
`WAL_DESKTOP_SIZE: 1080x1920`) and answers the plugins' DllImports through `mono_imports`:
* `VisionUSBIO.dll`: the I/O board (`IOBUFFER`: InPort bits Coin 0x8000, Service 0x2000, Test
  0x1000, Enter 0x400, Select 0x800; `Coin`/`CoinDec` handshake: the coins the game consumed taken
  off the counter at once) and its NESiCA reader (`RFID_ID`: 16 ASCII digits, then UID and AMIC
  code zeroed). The auto card is on the reader for 15 s after a touch only: the title polls the
  reader all along.
* `SimpleNesys.dll`: Theatrhythm's (`theatrhythm_nesys.rs`, dispatching on `tetote::active()`):
  the certificate's `game_server` is the payload's title server (`tetote_server.rs`,
  `127.0.0.1:37703`, out of the launchers' input ports); maintenance time -3 (-2 is "maintenance
  will begin shortly" in this game).
* `GWSafeFileDLL.dll`: named strings as files of `tetote/system` (`ReadStr` returns a
  `CoTaskMemAlloc` string, Mono frees it); `SettingValueJson`'s `OperationMode` from the common
  free play, `LanguageSelectEnable` from `WAL_TETOTE_LANGUAGE_SELECT`. `DeviceCheck.dll`: the
  touch panel connected.
* Managed code (thread started at the first `mono_add_internal_call` of UnityPlayer's
  `GetProcAddress`): `DepthCam2.IsCameraConnected` / `get_hasCameraProblems` IL made false,
  `DepthCamera.get_hasCameraProblems` replaced in its compiled code (its IL `ldc.i4.1; ret` is one
  body shared by every `=> true` method: never patch such IL), `DepthCamera.Start`,
  `AeroBootCheck.CheckAndReset` and `ScreenObserver.Update` (full screen + display rotation every
  second) replaced. The pose phases play without the camera.
* Touch: Unity 2018's Windows player reads `WM_TOUCH` (`RegisterTouchWindow`,
  `GetTouchInputInfo`, `CloseTouchInputHandle` resolved at run time; `GetSystemMetrics`
  `SM_DIGITIZER`/`SM_MAXIMUMTOUCHES` must report a ready multi-touch digitizer). The payload posts
  up to 10 fingers per message in the fake desktop's units (Unity takes the `ScreenToClient` point
  in its own 1080x1920 client): players 1-2's guns with `b1`, and the launcher's touch points
  (`input.touch`; the whole touchpad is the picture, `WAL_TETOTE_TOUCH=screen` for a
  touchscreen), ids kept by nearest-finger matching.
* Title server: env, login (token `wal-<card>`), savedata (empty for a new card: the game creates
  the player and asks a name), the saves' changed parts merged by key at savedata / tutorial/end /
  game/end / purchase, `tetote/players/<card>.json`.

**Magician's Dead (Unreal Engine 4.12, 64-bit, `magiciansdead.rs`, `leap.rs`,
`magiciansdead_server.rs`).** No `NxL2Core.dll`. The cabinet is three devices, all the payload:
* I/O board: `BppGame\Binaries\Win64\MAGIDEIO.dll` (`LoadLibraryW` + `GetProcAddress`), replaced
  by the payload (`payload_install`, started by wal-loader: NESYS pipe and input filters before
  the game). `MAGIDEIO_Update(buf)`: +0 status 0x200 (else I/O error), +0x12 / +0x10 the 16 USBIO
  keys from bit 0 (lever up, down, left, right, switches 1-6, START, DUMMY1, TEST, SERVICE, COIN2,
  COIN1), +0x18 / +0x1A coin counters, +0x34 the NESiCA reader (0x11: a card, its 16 characters at
  +0x3C); the game requests a read with bit 0x40 of +0x74 (`WAL_NESICA_CARD_AUTO` then inserts the
  card). `GetStatus` 0x200.
* Grip controller (left hand): an XInput pad (the executable's `XINPUT1_3` ordinals 2 / 3
  hooked): stick, lower button A (jump), upper button LB (lock-on, the menus' decide), L3.
* Leap Motion (right hand): `Leap.dll` (Leap SDK 3.2 C++ API, delay loaded by the plugin) is
  the payload too (`LoadLibrary*` of the executable answered with its module): the 223 imports
  exported under their MSVC names (x64 only: i686 `ld` cannot export them). Objects are the SDK's
  `{vtable, m_object}` with `m_object` a value (kind, hand / finger / bone, list flags, frame
  serial); frames are snapshots in a ring of 256, made on `Controller::frame` (the plugin's game
  thread tick). The right hand is always over the sensor: palm to the screen, fingers up (the
  attract's pose); its position the right stick, a mouse pointer (profile `gun` x/y -> rx/ry) or
  the touchpad's first finger (`input.touch`), at most 250 mm/s (aiming never a speed gesture).
  The skills read hand shapes through the plugin's detectors: the thumb flicked (bend and return
  within 150 ms: detector +0x2856540 wants a value below -7 then above 6), the fist (grab, opened
  on release), the L (thumb + index); fingers move at a curl speed (a shape changing at once is
  dropped as noise). Touchpad: 2 / 3 / 4 fingers = thumb / fist / L. `WAL_LEAP_KEYS=1` also presses
  the game's Leap keys itself (+0x2857fa0 press / +0x2858200 release, one `FKey` reference consumed).
* The dump's executable is another loader's build: free play forced (settings byte +0xEA, read at
  +0x762ACE, set at +0xF029D7: the common free play option written there) and NESiCA turned off
  (the acceptance hours check +0x75F448 made "closed": the card read and ignored);
  `WAL_MAGICIANS_NESICA=1` (default) puts the original `jge` back.
* NESiCA: NESYS card select data type 0. `WAL_NESYS_REGISTER=1` (`nesys.rs`): a card without the
  `card_<id>_registered` marker is unregistered (status 23), the reissue test answers no reissue
  (27), the game asks "register this NESiCA?" and sends a card insert (the marker written). The
  card data (status 1) is 3 characters skipped, then JSON parsed by the JSONQuery plugin:
  `game_server` (host:port) and `user_id`: the payload writes `card_<id>_0.bin` pointing at its
  game server.
* Game server (`magiciansdead_server.rs`): TCP, u32 length + `PbMessage` of the game's
  `message.proto` (its FileDescriptorProto is in the executable: `protoc --decode`): `Ping`,
  `RequestLoginPlayer` (profile: id, card, name `WAL_NESICA_PLAYER_NAME`, play count, last played
  character / mode, battle record), `RequestPlayerInfo` (characters, money, tutorial and mission
  progress), `RequestSetFeeMode` / `RequestSetPlayMode` (`Response` Ok), `RequestEntryMatching`
  (the character; the battle runs on the cabinet with computer players: a `NotifyMatchMade` made
  the card screen's handler crash on a widget it no longer has), `RequestSaveResult` (play count,
  results, character rank, missions, tutorials). Records `magiciansdead\<card>.json` in the D:
  data folder. National matches between cabinets (dedicated servers) are not available.

**Hoshi to Tsubasa no Paradox (Square Enix / Byking, Unreal Engine 4.16, 64-bit, `galaxy.rs`,
`subwindow_d3d11.rs`).** `AcrGame-Win64-Shipping.exe` 1.1.5.0 (its PDB in the dump: the names and
types below). No `NxL2Core.dll`; the game's NESYS client (NesysClientPlugin) talks to the
payload's pipe. Profile `nesica2/hoshi-to-tsubasa-no-paradox`, the D: drive the dump's
`D DRIVE CONTENTS` (`WAL_NESICA_DDRIVE`).
* I/O: the cabinet's two USB boards through `AcrGame\Binaries\Win64\GALAXYIO.dll` (`UGALAXYIOWrapper`,
  `LoadLibrary` + `GetProcAddress`), replaced by the payload (`payload_install`, wal-loader).
  `GALAXYIO_Update(IoBuffer*, int*)`, `GetStatus` 0x200. `IoBuffer`: +0 `InPort` (the 28 `EIoIN`
  switches: SELECT, TEST, SERVICE, ENTER, COIN2/1 at 6/7, wheel encoder A/B, thumb pushes, the
  two switches of each lever 12-15, RESPAWN 16, seat belt / sensor, emergency stop, safety
  A/B/C 20-22, pedals 24-27; the game XORs 0x0F300000: safety and pedals active low), +4
  `InAnalog[16]` (the sub board's [8..15]: thumb sticks, then the levers read inverted, 0xFFFF -
  v, against the test menu's calibration `TestMode\Stick\StickData.json`: the payload sends the
  pad's sticks inside it, signed for the axis mappings of `DefaultInput.ini`: right positive on
  both X axes, forward positive on the left Y axis (`MoveForward`) and negative on the right one
  (`LookUpRate`, scale 1 where the gamepad's is -1)), +0x24 `InEncoder[8]` ([4] the right lever's weapon wheel: the game
  sums |steps| and changes weapon past 8 at once: 12 a press), +0xC0 `Coin[2]` (the count not yet
  decremented: credits = count - credits held) and +0xC4 `CoinDec`, +0xC8 the NESiCA reader
  (command 0xC2 reading, status 0x11 card / 0x20 none, serial at +0xD1). The game's start is
  not a switch: the USBIO switches map only TEST, SERVICE and the coins to its UI; it starts by
  the touch screen (its `OutGameStart` action is the development keyboard's Enter).
* Cabinet check: the boards' tick (`UUSBIOTickableObject`, `UGALAXYIOWrapper::UpdateIOWrapper`:
  the switches and levers turned into Unreal keys `USBIO_*`) starts only on a cabinet:
  `ACPP_GameModeBoot::InitHardware` reads the game instance's flag +0x4B3 ("Not USBIO exist"
  without it), set by `UCPP_GameInstance::OnViewportCreate` only for two monitors
  (`CPP_MonitorResolutions::GetCaps`: `SM_CMONITORS` 2, one of them 1024x768, the main one
  1920x1080). Without it the game read the boards (from its LED and motor setters) but no lever,
  trigger or TEST reached it. The payload sets the flag (+0x2804F92). With it the boot checks
  the motion seat (`ACPP_SeatDataCheck`, "可動シートに着座中です", the servos): the machine IDs 0
  and 2-4 are seat cabinets, `UGALAXYIOWrapper::IsMachineSeat` (+0x2A0FF00) answers no.
* NESiCA reception hours (the test menu's, 8:00 to 20:45 in the dump: "閉店中です" outside
  them): `UTestModeWork::IsNesicaReceptionTime` (+0x27FF360) answers yes. Free play (common
  option): `SystemFreePlay` of `TestMode\System\System.json` written at start. Coins count only
  outside the boot sequence (`UUSBIOTickableObject::IsCreditUpdate`).
* Game server (`galaxy_server.rs`, `WAL_GALAXY_SERVER`, default on): the game server's addresses
  come from the NESYS certificate's server string (`FNesysServerInfoParser`: `key=value` cells,
  `httphost`, `tcphost`, `env`; `nesys::GAME_SERVER` when the profile sets no
  `WAL_NESICA_NESYS_HOST`). Without them the game plays offline: the card screen offers
  "カードを使用せずプレイ" only (guest play, computer players). The payload's server (protocol
  notes of ArcadeMachinist's StarwingParadox mock server, no code from it):
  * HTTP on 127.0.0.1:37705, `POST /<api>`, form bodies (lists as JSON text), JSON answers with
    `X-GALAXY-API-ID` echoed: `version` (client / data 70571), `resource` (the game data tables:
    the cabinet's copies in `D:\Saved\ACRSaved\SaveData`, served as `GET /sw-data/<name>.csv`),
    `player/profile/load` (by `nesys_id`, the card: created on first use, the arcade server's
    defaults), `player/register`, `player/login`, `player/login_bonus`, `game_data/load`,
    `game_data/load/mission`, `game_data/save` (each list merged by its keys: missions by
    `mission_id`, mecha set parts by `mecha_set_id` + `part_id`...), `battle/record*`,
    `matching/server`, `matching/match_id/generate`, `ranking/*` (empty); others `{"result": 1}`.
    Records `galaxy\<card id>.json` in the D: data folder.
  * The matching server (TCP 127.0.0.1:37706, `PbMessage` framing of the game's `message.proto`,
    its descriptor in the executable): `Ping` answered `Pong` (`UOnlineObserverWork`'s WebServer
    bit: offline without it), `RequestEntryMatching`, `RequestCancelMatching`; others `Response`
    Ok.
  * The card screen allows card play only with a network interface (`CheckInfoNESYS`: the shop
    table and the LAN interface's MAC address): NESYS request 0x28 (`CLibMain::RequestNwifInfo`)
    answered as 0x17 (adapter info, reply 0x11F: status, DHCP, gateway, IP, mask, DHCP server,
    DNS, MAC strings of 32 bytes).
  * The card: the GALAXYIO reader (`WAL_NESICA_CARD_AUTO`, default on: touched when the game
    reads); then "このカードでよろしいですか？" (yes), the mode, a new player's warning, how to play,
    player data, introduction and the first tutorial battle.
* Window buttons (`UCPP_WindowButtonWidget`: the card screen's yes / no, the mode select...): a
  type 1 button decides on a release only while hovered (+0x41B, `OnHoveredFunction`) and the
  game listens on its click (+0x3B0, `OnClickedFunction`); Slate never hovers nor clicks it from
  the payload's mouse (its press and release reach it). A press (`OnPressedFunction` +0x1E08910,
  detour) hovers it first, its release (`OnReleasedFunction` +0x1E09480) clicks it, as a finger on
  the cabinet's panel does.
* Two windows: the main one (1920x1080) and the sub monitor's (the touch screen under it,
  1024x768, a child window placed by `MakeChildWindow` on a second monitor when there is one).
  One screen (`WAL_GALAXY_SUB_PLACE`, `WAL_GALAXY_SUB_SIZE`, default top left, 34% of the
  height; `window`: left as the game makes it): the sub window is moved off the screen and its
  picture composed into the main one (`wal_payload_common::subwindow_d3d11`: the source swap
  chain's back buffer copied at its `Present`, drawn as a quad at the main one's). Slate's hit
  test finds no widget in a window off the screen: `FSlateApplication::OnMovedWindow`
  (+0x35024C0, detour) ignores the payload's move, and the sub window's `ClientToScreen` and the
  cursor answer Slate's place for it (where the game made it).
* Touch: the cabinet's panel is a mouse to the game (`SBumButton` acts on the cursor pointer
  only, index 10; the child viewport turns left clicks into `ACPP_ChildPlayerController`
  touches): left button messages posted to the sub window through the input filter
  (`post_mouse`, `own_mouse`). The finger: a touchpad's (`input.touch`, the whole pad the sub
  monitor), else `touch` (START, the mouse's left button `kp0`) at the pointer: the mouse (the
  profile's `input.gun` on the pedal axes, its whole range the sub monitor; the main picture takes
  no clicks; no stick or key moves it), drawn on the sub picture (a white square) for 3 s after a move. `SetWindowFeedbackSetting`
  (absent from Wine, the game aborted) accepted; XInput answers no pad.
* Movies (WmfMedia): the game seeks them while they play; the runner's winedmo emptied the
  demuxer's reads while it seeked and the ASF demuxer lost the keyframe (`CP_HUD_v6.wmv`, one
  keyframe: grey blocks to its end): GE-Proton patch `ge-video-rework/0116` (winedmo.dll rebuilt
  in the runner). The HUD then holds its last frame while the cockpit scene loads (the game's).
* Pad: levers on the sticks, their triggers (ShotL / ShotR) on L1 / R1, their second switches
  (LButton, Step / RButton) on X / Y, pedals on L2 / R2 and A / B (left / right, both sensors),
  the left thumb button (AR skill) on the d-pad's right (the right one is a second RButton), wheel
  on the d-pad's up / down, respawn on left, START touches. Keyboard (profile): I J K L the left
  lever, the arrows the right one, Q the wheel, E respawn, R the AR skill. The launch
  ("レバーを前に倒して出撃！") waits for both levers forward, and the tutorial ignores the levers while its
  instruction panels play. Verified headless (an input script; the tutorial's steps also pass on
  their timers: the controller's `MoveInputMoveForward` / `MoveInputMoveRight` /
  `MoveInputTurnRate` / `MoveInputLookUpRate` / `InputActionShotRPress` logged with each lever and
  trigger): boot, attract (both pictures), the touch screen's start, guest play to the tutorial
  battle, its Move panel's "Check 操作OK", flying, firing.

**Street Fighter V Type Arcade (Unreal Engine 4, 64-bit, `sfv.rs`).** No `NxL2Core.dll`: the
game's USBIOPlugin loads Taito's USB I/O library `StreetFighterV\Plugins\USBIOPlugin\UIO_AMIC.dll`
(cdecl exports, `GetProcAddress`), replaced by the payload (`payload_install`, started by
wal-loader); its NESYS client is `Plugins\NESYSUtil\NESiCAUtilLib.dll` on the payload's pipe.
* `UIO_AMIC_Update(buf)`: +0 status 0x200, +4 the input size 0x80, +0x10 / +0x12 the 16 USBIO
  keys (Magician's Dead's layout: lever, buttons 1-6, START, TEST bit 12, SERVICE bit 13,
  COIN1 bit 15), +0x11 / +0x13 a second word, active low (+0x13 bit 0 EX1, bit 1 EX2, bit 3 a
  game pad on the board: all zero showed both EX buttons pressed and a pad), +0x18 the coin
  counter, +0x34 the NESiCA reader (0x1A with the 16-character id at +0x3C; the 20-character AMIC
  code at +0x6C left zero). The output report at +0x8C: bit 0x40 of +0xB4 asks a card read
  (`WAL_NESICA_CARD_AUTO`). One player per cabinet (versus is cabinet to cabinet): CPU play.
  Pad: punches X Y R1, kicks A B R2, EX1 / EX2 on L1 / L2.
* NESiCAxLive deliveries: the executable mounts `<its drive>\Patch\TitlePlate.Pak` and
  NESiCAUtilLib's title packs `\Patch\Patch.Pak`, `\Patch\patch_chara_stage.Pak`, `_2`-`_5`
  (later characters and stages, the toon shader's data asset...). The dump's `Patch` folder at
  `C:\Patch` (profile `c_folders`); without it the game reads null objects (TitlePlate's
  `TypeXSpec` at +0x23719DE, the toon shader's data asset at +0x4F5EFD) and stops: the payload
  logs the missing paks.
* Text: Scaleform's font library is `fonts_<culture>`; the US locale's English one has no
  Japanese glyph (empty boxes). `-culture=` is not read: the payload writes `Culture=ja` in the
  saved `Engine.ini` (`%LOCALAPPDATA%\StreetFighterV\Saved\Config\WindowsNoEditor`).
* Free play (`WAL_NESICA_FREEPLAY` / `WAL_FREEPLAY`): the settings loader reads `CoinCreditCoin`
  (0 = the test menu's FREE PLAY, `IsFreePlay` = credit state +0x316 or event mode) with a call
  at +0x236A5C6, made `xor eax, eax`.
* NESiCA: `WAL_NESYS_REGISTER=1` (no reissue, unregistered, then "register this card?"). The
  card server XML: the card insert (data type 1; `{id, type, u32, write type 515, size, XML}`)
  carries the new card's `<data>`, saved as the card read's answer (type 259, `/root/card`);
  type 261 reads `/root/card_detail/record` (`<offset>`, `<row_count>`; none for a new card), its
  write 773 sends `<datas>` of `<data>` records merged by `pcol1`-`pcol3` (`xml_detail_write`);
  264 / 776 `card_bdata` as Fighting EX Layer. The player name is the GUI card's
  (`WAL_NESICA_PLAYER_NAME`).
* Input: XInput (`xinput1_3` ordinals 2 / 3) answers no pad, DirectInput disabled, the real
  keyboard and mouse filtered.

**Million Arthur white screen (2026-10-11, offline only).** Not seen with NESYS online (user:
training and story modes fine); offline (NESYS off), with DXVK the picture turns white at the
first coin after the title (~25 s) and stays white through character select: only the HUD
(credits, icons, "Please Wait") draws over it. It is not the .pmt movies: a reference build of
the game (a Wine bottle image) goes on to the selection menu on the Batocera box. Already the
first boot dialogs (初期化中です, the offline notice) are washed out to white/pink with our DXVK,
dark red with wined3d (which goes black later). Tried without effect: `Resolution=2`. That
reference differs from us by:
* its DXVK: Batocera's Wine 9.22 (`wine-tkg` core, `dxvk=1`) with Batocera's DXVK, ours the
  GE-Proton runner's (next test: run with that DXVK build);
* its `NxL2Core.dll` replacement, set from `NXL2Core.ini`: `RESOLUTION=2`,
  `IS_GAME_SELECT_ENABLE=1`, `AMIC_HARDWARE_SUPPORT=1`, `CHARA_SELECT_TIME=1`, volumes 100 (our
  payload reports `IsGameSelectEnable=0`);
* ReShade 4.5.4 as the game folder's `d3d9.dll` (a CRT shader preset), between the game and
  DXVK; it logs a 3840x2160 back buffer;
* XAudio2_5 / XACTEngine3_5 registered with regsvr32 before the run.

### 6.3 Type X (`crates/payload-typex`, `crates/loader`)

Cyber Diver starts `hl2.exe` directly with `-ac -io 1 -nesys 0`; `-io 0` selects
dummy controls. Its serial calls live in the late-loaded `bin/xioman.dll`, loaded and
hooked before startup with `WAL_TYPEX_JVS_DLLS`. Its combined input poll ends with
`25 01`: XIO requires a report byte and four coordinate bytes for that command even
without a touch device. Omitting them rejects the whole switch/coin/analog update.
With the corrected reply, credits work. The start screen (`gamescene.dll`) checks
XIO system switch 1: JVS down (`0x100000` in XIO). JVS button 3 is a handle button.
The cabinet's normalized axes use analog channels
1/2 for aim and 3/4, inverted, for movement; all unused channels are centered at
`0x8000`. `WAL_TYPEX_XIO_CALIBRATION=1` supplies a symmetric `1..65535` range for
each invalid equal min/max pair passed to XIO (this dump loads `0..0`, causing full
deflection at rest); valid calibration is preserved. The `cyber-diver` layout inverts
the two active-low handle buttons (JVS buttons 7/8). Gameplay and controls are
user-confirmed working 100%. Code page 932 hooks are enabled in the Source DLLs, but some
dynamic Japanese labels remain garbled. Test launches `testmode.exe`, absent from this dump;
the failed external-process launch hangs the client.

Half-Life 2: Survivor (Ver2.07J) is the same Taito Source framework (`hl2.exe -game hl2mp
-ac`, `xioman.dll` on COM2, `ac.dll`'s `CHL2Global g_Global` settings). The dumps' `hl2.exe` is
a rebuilt Source 2007 launcher loading `survived.dll` (a debug console window over the game:
hidden, as the dump's Microsoft `d3d9.dll`), and it never calls `Xio_Init`, which the original
did: COM2 stayed closed, no coin, switch or stick. `WAL_TYPEX_XIO_INIT=ac.dll!?HL2IO_Init@@YA_NXZ`
calls it before launcher.dll's `HL2IO_Init`, on the game's thread (late import hook; not in
the payload's `DllMain`, XIO's reader thread would wait on the loader lock). The engine probes
the video memory by creating textures until one fails: on an APU DXVK never fails, about
20 GB of GTT in a second and the kernel's OOM killer (the desktop session went down with it);
`DXVK_CONFIG` `d3d9.memoryTrackTest` with `d3d9.maxAvailableMemory = 1024` fails the default
pool past 1 GB (GTT stays near 250 MB in play). Free play (`WAL_TYPEX_HL2AC=1`, `hl2ac.rs`):
`g_Global`'s `m_bFreePlay` (+0x504) and coin weight `m_CreditWeight` (+0x10, 0) set before
launcher.dll's `NesysIncomeOpen` (right after its `D:\config.bin` read); the flag alone left the
game start screen waiting. Coins, start (JVS down) and the menus' decide (button 1) work
through XIO, but the cabinet's sticks (analog 1/2 the head stick: up / down and its twist, 3/4
movement) and fire / duck / jump switches never moved the player or fired: the arcade client
plays through the engine's PC input. So the payload drives that, and only that (input from the
launcher): the real keyboard and mouse messages are filtered in the late-loaded engine DLLs
(`input_filter::messages_late`), the engine's DirectInput is the fake one (`WAL_DINPUT_DISABLE`
with `WAL_DINPUT_LATE`), player 1's left stick posts the engine's movement keys W / S / A / D
past half way, b1 / b2 its MOUSE1 / MOUSE2 (fire, alt fire), b3 / b4 / b5 Ctrl / Space / R
(duck, jump, reload), all marked for the filter. Aim is the engine's mouse look: it recenters
the cursor (`SetCursorPos`) and polls it (`GetCursorPos`, in tier0.dll, a static import of
launcher.dll the late hooks miss: hooked at `NesysIncomeOpen`); the polls answer the recentered
point plus the launcher's mouse motion (a wrapping counter on the pedal axes,
`WAL_TYPEX_HL2AC_MOUSE` percent, default 800) and the right stick's tilt (fractions of a pixel
kept: the look is very sensitive). Not `-nomouse`: the arcade client reads its input inside the
engine's mouse code (nothing moved or fired with it). launcher.dll's factory stick calibration
is replaced by the full range while uncalibrated (for the test menu's I/O test). The attract
movies' info windows (`movinfowin_top` / `_bottom`, black GDI popups created visible, shown
only when a flag changes) are created hidden: black boxes over the game otherwise. Its 2D
screens follow the window's client size, so a 1360x768 gamescope screen (a screen-sized window
or the engine's fullscreen left them in a corner).
Offline: "NESYS card can't be used now", the game start screen's START plays without a card.
Test switch: `ac.dll` calls `Xio_Exit`, starts `testmode.exe` and terminates the game; its
`CreateProcessA` (hooked in ac.dll once loaded) asks the launcher to start `exe=testmode.exe`
after the game and answers with a fake process. The test menu (`WAL_EXE_ENV`: its own
`xioman_testmode.dll`, which calls `Xio_Init` itself) opens on its stick ADJUSTMENT when no
calibration is saved; its exit restarts the cabinet (`ExitWindowsEx`): the game again (the
switcher's handler). Settings: launcher.dll reads and writes `D:\config.bin` with its own
static C runtime, outside the redirected CRT DLLs: `WAL_DRIVE_LATE_DLLS=1` puts the D: hooks in
the game folder's DLLs loaded later too (`late_hooks`), so the game and the test menu share
`WindowsLoader\config.bin`.
NESYS card (`hl2nesys.rs`): with the GUI's NESiCA card (the launcher passes it to a game whose
profile sets `WAL_NESICA_CARD: "1"`), card play without Taito's servers. `nesys.dll`'s card
functions answer "inserted" with `g_Global`+0x4C6's number (launcher.dll's development
`-cardid`): written there once launcher.dll's start (which clears it) is over, as a NESYS
number (its card thread accepts only 4410 / 4411 / 4420 / 4421 numbers, else "invalid card":
4420 and the NESiCA number's last 12 digits), with `-nesys`'s flags (`m_bNesys`, online). Its
player requests (`Nesys_LoginUser`, `RequestUser`, `RegistUser`, `UpdateUser`, `UpdateCard`,
`VerupCard`, `Attestation`, normally HTTP CGIs of the lobby server from a worker thread) are
replaced by a jump at their entry: answered at once, the state globals (`Nesys_GetState` /
`GetError` / `GetEndState`, addresses from their `mov eax,[addr]`) set as the worker would:
login done for a known card, failed -1 for a new one. Its card thread turns those into the
game's states (`HL2NET_GetState`: -1 new card, 10 player loaded), asks the player after a login
and copies the record to `g_Global`. A player is `WindowsLoader\nesys\<card>.bin`: the record
(`NESYS_USER_DATA`, 0x58 bytes) and `g_Global`'s user data (+0xBC78..+0xC988, +0x5F8..+0x608).
Verified headless: a new card through the NESYS card check, registration screens, terms,
name entry and job select (saved), the card read again as the known player (loaded), a match.
Online battles (cabinet matching) stay unanswered (a CPU match after the matching wait).

Type X / X2 games (and NESiCA games built on Type X I/O like 3D Cosplay Mahjong) talk to a
JVS I/O board on `COM2` and import no driver DLL, so the payload is injected by
**`wal-loader.exe`** (`wal-loader <payload> <game.exe> [args]`): the game is created
suspended, its entry point (from the PEB image base) is replaced by a jump to a stub allocated
in the game that calls `LoadLibraryW(payload)` (address taken locally: Wine maps kernel32 at
the same address), restores the 5 entry bytes and jumps back. No remote thread. The launcher
uses it for systems whose `System::loader()` is set (run dir gets `wal-loader.exe`): Type X,
and Global VR (the payload under its `USBIOExtreme.dll` name, so Far Cry's import of it gets
the same module; Aliens Extermination imports nothing to replace). The game is created with
`SW_SHOWNORMAL`, as `start` does: without it Wine gives `SW_SHOWDEFAULT` (10), and Aliens
Extermination, which passes its `WinMain` show command as `main`'s argc, crashed in
`glutInit` reading 10 arguments.

JVS board (payload-common `jvs_board.rs`, shared with RingEdge) with `TaitoTypeXGeneric` settings: Taito stick mode (features `01 02 10 00 02 02 00 ...`: 2 players,
16 switches, 2 coin slots), JVS version 0x30, identifier
`SEGA CORPORATION;I/O BD JVS;837-14572;Ver1.00;2005/10`, the usual report-byte quirks.
`WAL_TYPEX_JVS_LAYOUT=haunted-museum`: the gun cabinets' switch wiring for `20 01 03` (1 player
x 3 bytes): P1 start on up `0x20`, P2 start on down `0x10`; third byte service `0x08`, P2/P1
action `0x40`/`0x80` active low (the generic reply read up/down as both starts). Coins stay on
the coin counter. `WAL_TYPEX_JVS_ANALOG=v0,v1,...` (hex) sets the analog channels (default 0):
the Haunted Museum games read their volume knob on channel 0, silent at 0 (`C000` in their
profiles).
A bus reset (`F0`) makes the board unaddressed again (sense line, `GetCommModemStatus`): K-On!
resets the bus once more after its first polls and only assigns the address when the sense line
says so (JVS_BOARD_NONE, error 0300, otherwise).
Switches: start 0x80, service 0x40, up/down/left/right 0x20/0x10/0x08/0x04, btn1 0x02, btn2 0x01,
second byte btn3-8 0x80..0x04, third byte (generic `20 01 03` reply) btn9-16 0x80..0x01,
system byte test 0x80; coins counted on release, `30`/`31` decrease/increase. Native names for
`native_map`: `start service test coin up down left right btn1..btn16`.
Other `20` layouts (Gaia Attack 4 asks `20 01 03`: 1 player x 3 bytes) get the requested size,
as a generic reply; `67 xx` (unknown, polled by Gaia Attack 4) is acknowledged so
the commands after it are answered (otherwise I/O ERROR).

Lightgun games (`guns.rs`, `WAL_TYPEX_GUNS=gaia-attack-4|music-gungun-2|haunted-museum|haunted-museum-2|block-king-ball-shooter|elevator-action-death-parade`):
per-game input code. The gun board's port (`WAL_TYPEX_GUN_PORT`, comma separated, default
`COM1`) is a silent serial device (`serial::install_sink`: writes accepted, nothing read; a
`!COMn` entry is absent instead, its open fails as on a PC without it), and a
thread writes every 16 ms each player's trigger, offscreen flag and position (0..=16384) at the
game's RVAs (layout checked against the dumps). Gun = the
player's virtual stick: `lx`/`ly`, trigger `b1`, offscreen = `b2` or the position at a screen
edge. Profiles set `input.guns_enabled: true` (mice act as guns without lightguns).

Write the guns where the game reads them from, not into state the game rebuilds: Haunted
Museum copies its gun board's 20-byte record (`+0x327958` received, `+0x327944` current) into its
gun state every frame, so the guns are written in both records (writing the state alone, as
some loaders do, lost the race: trigger ignored, positions flickering with board junk). A
silent COM3 also fed it junk: `COM1,!COM3`.

Block King Ball Shooter is a touch screen hit by balls (up to 4 players in co-op, the game
cannot tell them apart: any touch fires its cannons): its `lsdrv.dll` sensor driver is answered
as present (`WAL_TYPEX_LSDRV`, `touch.rs`: `OpenDriver` failed, "touch sensor error
(0xffffffff)"), the guns share the touch (a position and a one-frame flag written when a gun
fires; positions 0..65535), the game's own position writes patched out, its DirectInput faked (it reads the PC mouse too:
one click made two touches). Its JVS switches
(`WAL_TYPEX_JVS_LAYOUT=block-king`, found with its switch test): service 0x40, left/right
start 0x20/0x10, cannon 0x08, then SELECT 0x08 / ENTER 0x04 (buttons 4/3).

Music GunGun! 2 has the same 20-byte gun record (received `+0x2B8100`, copied to the game's
`+0x2B80E4` only when a gun board packet is parsed): both are written, axes 0..0x3FF0. A
player starts by shooting the screen: the start keys pull that player's trigger.

Gundam Spirits of Zeon (`gundam-spirits-of-zeon`, its "patched I/O" build) reads its guns
from the JVS data in memory: positions in 640x480 pixels, buttons as bits of its switch bytes
(`bits` per gun: trigger, action, start, service, test), coin counters incremented directly.
Its 2 player mode (`gundam-spirits-of-zeon-2p`: second `.windowsloader` file in the same dump)
patches its player count to 2 and draws both screens side by side on one 1280x480 picture
(player 2's X offset 640); it needs a 1280x480 screen: run in gamescope.

Its intro video was cut on the right: the CRI movie texture is created at the video's size
when the device allows non-power-of-two textures (DXVK, wined3d), but drawn as if rounded
up (640 -> 1024). `WAL_D3D9_POW2=1` (`screenshot.rs`) reports power-of-two textures only
(`D3DPTEXTURECAPS_POW2 | NONPOW2CONDITIONAL`, as the GPUs of the time): a 1024x512 texture.
`WAL_D3D9_TRACE=1` logs the caps, textures from 256 pixels and viewports (how it was found).
The d3d9 shims hook `Direct3DCreate9` in the game's DLLs too (its device comes from
`libIGGfx.dll`).

Work area fix (`payload-common/workarea.rs`, always on when it is wrong): Wine on some
Xwayland desktops reports a work area ~5.4 million pixels high. The game executable and the
DLLs of its directory get the screen size from `GetSystemMetrics`, `SystemParametersInfo`
(`SPI_GETWORKAREA`) and `GetMonitorInfo`, garbage or default `CreateWindowEx` sizes are
replaced, and the window options (`WAL_WINDOW_POPUP`/`_SIZE`) apply to the windows those DLLs
create and resize (Gundam's Alchemy engine, `libIG*.dll`).

Medal games (New Super Mario Bros. Wii Coin World, Capcom on Type X2 hardware, 4 satellites):
* Backup SRAM board (`sram.rs`, always on when the game imports it): the game reads its
  battery-backed SRAM through `TxedLap.dll` (`TXE001_Open/Close/GetSRAMSize/Read/Write`, C++
  names, cdecl) over the board driver `txedctl.dll`. Without the board `Open` fails, its backup
  thread never starts and the boot stays on バックアップＲＡＭ確認中. The imports are answered
  with a 32 KB file, `WindowsLoader/txe001-sram.bin` (settings, bookkeeping, credits; delete it
  to reset the cabinet). `Read`/`Write(offset, count, buffer, width)`: `count` bytes, or with
  `count` 1 one item of `width` 0/2/4 (1/2/4 bytes).
* JVS on COM2 is only a watchdog: Taito commands `01 01` (status), `05 0B B8` (3000 ms),
  `04` (enable), then `01 01` + `08` (kick) every poll; `08` is answered with one data byte.
* Medal I/O board on COM1 (`medal.rs`, `WAL_TYPEX_MEDAL_PORT`): text frames at 115200 baud.
  Game: `:<date> <time>` (first frame), `/S`, a line per unit `<unit>:<satellite>,<command>,
  <value>,0` (`H` hopper, `C` medal selector, `O` lamps with 3 values, `L`, `M`
  electromechanical counters, commands `R` run / `S` stop / `C` clear error), `/E`, ETX. Board:
  `/S`, a line per unit `<unit>:<n>,<state>,<d1>,<d2>,<error>,<detail>`, the switches of each
  satellite `S:<n>,S,0,0,3,<state>,<released>,<pressed>` (hex words: state active low, then the
  edges since the last frame), `/E`, ETX (the game checks `/S`...`/E` and the ETX). No reply:
  "I/O board communication timeout" (7201) after ~7 s.
  * Selector `C`: d2 = medals accepted since the last frame (the game adds it to the
    satellite's credits and echoes it in its value); reported only while the selector runs.
    A cumulative count over-credited, hit the credit cap and started refund payouts.
  * Hopper `H`: the request value is the number of medals to pay; the board answers state `R`,
    d1 = the requested count, d2 = paid so far, then `S` once paid (the game then subtracts
    the paid medals from its request). Paid one per poll (~15/s, the satellite hopper test
    pays its batches of 100). Other units: the commanded state echoed, zeros.
  * Switches (the game's input test, satellite test mode): bits 3/2/0/1 joystick, 4 START,
    5 BET, 6 payout, 8 medal accepted, 7 fake medal, 11 test/enter, 12 select, 13
    cancel/error reset, 10 satellite key (active high, "adjusting" 98xx when on), 9
    maintenance door (low = closed, 99xx "door open" otherwise), 14 hopper count, 15 hopper
    over-current. Satellite N = player N: `coin` inserts a medal, b1 BET, start START, b2
    payout, b3 select, test (F2) the satellite menu, service (F1) cancel/error reset
    (`native_map` names: up down left right bet start payout medal test select cancel key
    door). The game takes the medals as bets by itself (3 per play).

Driving games (Valve Limit R, Chase H.Q. 2, Battle Gear 4 Tuned, Wacky Races, D1GP Arcade):
* Pedals on JVS analog channels: `WAL_TYPEX_JVS_ANALOG_INPUTS=<axis>,...` gives player 1's
  virtual axis read on each channel (`-axis` inverted, `+axis` its positive half only: 0 at the
  center and below, a clutch on a stick axis; empty: the fixed `WAL_TYPEX_JVS_ANALOG` value),
  left-justified 16 bits. The features then report 8 analog channels of 10 bits: the
  game's JVS library polls `22 n` only for the channels the board declares (`n` = the count).
* Other boards: `WAL_TYPEX_JVS_IDENTIFIER` (the `10` identification string) and
  `WAL_TYPEX_JVS_SWITCHES=<players>x<switches>` (the features' switch layout, default `2x16`):
  Let's Go Safari checks for `837-14895` with a 6th field `FE MODE`, 1 player with 22 (or 14)
  switches and 16 outputs (else error 6402). Its wheel is a rotary encoder on 2 switches (a
  step per pulse): `WAL_TYPEX_JVS_PULSE=<button>,...@<ms>` pulses those buttons while held,
  `ms` on then off (toggled on each `20` read, it does not turn).
* Steering board (`wheel.rs`, `WAL_TYPEX_WHEEL_PORT=COM1`): the wheel's motor driver, which
  also reports the wheel position. 2-byte commands at 38400 baud, a 2-byte reply to each:
  `20` reset -> `A0 00`; `1F` motor stop -> `1F 00` (bit 7 clear: already calibrated, the game
  skips its wheel calibration); `11` starts the position reports, then every command (motor
  forces) is answered `0x400 | pos` big endian (10 bits, 0 = full right; full left for Battle
  Gear 4: `WAL_TYPEX_WHEEL_AXIS=-lx`); before that
  `8C A0`. Wheel = player 1's `lx` (`WAL_TYPEX_WHEEL_AXIS`). Force feedback: the board makes
  the forces from the effects the game sets: `01` a constant torque (`0x80` none, above to the
  left), `0D` the game's own torque on the same scale (Battle Gear 4, every frame: with the
  wheel turned left it falls below `0x80`, pushing it back), `02` friction and `04` damper
  (played as the damper), `03` a centering spring (Battle Gear 4: stiffer with the speed,
  `0x80` in its menus), `05` / `06` a vibration's frequency (Hz) and amplitude (on 0x7F;
  Valve Limit R pulses it up to `0x32` at 8 Hz, with small `01` torque pulses). Sent as player
  1's outputs (the two torques added); `WAL_TYPEX_WHEEL_FFB` percent, `WAL_TYPEX_WHEEL_LOG=1`
  logs the commands. Battle Gear 4's profiles choose (`WAL_TYPEX_FFB_MODE`, the GUI's "Effect
  type"): `real` these effects (default), `emulated` the forces made from its memory
  (`WAL_TYPEX_FFB=battle-gear-4`, below).
* Valve Limit R is a 4-cabinet link game: a race takes the cabinets of our link group, and
  without a network the lookup failed alike for every NETWORK-ID, so the three absent cabinets
  joined ("WAIT! CHALLENGER(S) STILL SELECTING" for minutes). Its profile patches the group
  lookup to return the NETWORK-ID itself (standalone cabinet).
* Battle Gear 4 (`WAL_TYPEX_JVS_LAYOUT=battle-gear` / `battle-gear-pro`, I/O mapping found with
  its I/O test and its input table: label, type, mask): key reader on the main board, Taito
  commands `6F` (read), `6D` (status), `70` (UID, last byte non-zero or the game errors), `6A`,
  `6B` (tag data: a space, the 7-character key id, `W_OK` at 41; id kept in `bg4-key.txt` of the
  data folder, random: 2 letters, `T`, 4 digits); these replies carry their own report byte.
  Professional cabinet (`-pro`): a second board answers as node 2 (the sense line reports "all
  addressed" after its address only). The game runs its wide monitor & clutch mode when it is
  there (no test menu setting: FACTORY SETTING only resets): 1360x768, 6-speed H shifter, clutch
  on analog channel 6, the transmission chosen per race. Its shift up / shift down bits (button
  2, button 3) are inverted and give the H shifter rows (top = shift down, bottom = shift up);
  node 2's `26` byte gives the lanes (left 0x80, right 0x40) and the shifter mechanism state
  (0x20 / 0x10 set: not in its 6-speed / sequential configuration, starts in 6-speed), toggled
  once per start of its `32` output (the mechanism motor: the I/O test's MOTOR TEST, VIEW and
  HAZARD; toggled on every packet it flipped 60 times a second). Node 2 also reports the coin
  counters (no credit otherwise) and answers `66` with a report. Gears 1-6 = player 2's virtual
  b1-b6 (one source maps to one target: a gear needs a lane and a row).
* Force feedback from the game's memory (`ffb.rs`, `WAL_TYPEX_FFB=battle-gear-4`): every 16 ms
  the race flag (+0x4A9508), wall / car contact flags (+0x42EBB2 / +0x42EBB3) and speed (float
  +0x3F3000): in a race a centering spring (`WAL_TYPEX_FFB_SPRING` %), a left hit (wall 0x10,
  car 0x08) pushes right and a right hit (0x20, 0x02) left with speed / 180 of full force, a
  car contact (0x01) vibrates. Addresses from FFBArcadePlugin's BG4JP.cpp, not confirmed in a
  race yet (they stay 0 in the attract demo); `WAL_TYPEX_FFB_TRACE=1` logs them. The steering
  board's own motor commands (COM1) are not used.
  `WAL_TYPEX_FFB=battle-gear-4-original` (Battle Gear 4, 2005): the same effects, race flag
  +0x40F2C0 (its code matches Tuned's), contact flags +0x3CF862 / +0x3CF863 (the player's car
  record +0x3CF860, Tuned's +0x42EBB0: same code using it) and speed +0x3CF97C (that record +
  0x11C, km/h): found in races on Batocera from /proc/pid/mem snapshots (race flag 1 in a race,
  contacts changing on hits, the speed following the throttle).
  `WAL_TYPEX_FFB=chase-hq-2`: the wheel motor command in the game's I/O output word (32 bits at
  [+0x130B558] + 0x45, read with `ReadProcessMemory`: the pointer is not set at boot), lamp bits
  cleared, 15 codes each way (as FFBArcadePlugin's ChaseHQ2.cpp): levels 16-30 push right with
  (31 - level) / 15 of full force, 1-15 left with (16 - level) / 15; no spring. Seen in a race:
  levels 24, 17, 16, 2, 1, idle code 0x4000 in between.
  `WAL_TYPEX_FFB=wacky-races`: the same scheme ([+0x7E00590] + 0x45, lamp bits 0x10, 0x400, 0x200,
  0x80, 0x08, 0x100, 0x4000, FFBArcadePlugin's WackyRaces.cpp codes), levels 16-30 pushing left
  and 1-15 right. Seen in a race: levels 9, 24.
  `WAL_TYPEX_FFB=d1gp`: D1GP Arcade drives its TouchSense wheel through the Immersion library
  (`IFC23.dll`, C++ classes): `immersion.rs` answers the game's 23 imports of it (device,
  project, spring; every call succeeds) and keeps the spring (on/off, center, saturation) and
  the named effects of `data/game.ifr` playing. Every frame the game moves the spring's center
  with the car (self-aligning torque, saturation 0.6-0.7): played as a constant force toward
  it, 2 x its distance from the wheel up to the saturation (`WAL_TYPEX_FFB_SPRING` scales it).
  Effects as vibration: `crash*` 70% for 300 ms, `tire1` 50%, `dirt0` 40%, `engine*` 12%, menu
  `select` / `click*` 30% for 150 ms; `tire0` (grip, a slope) and `steer*` (friction) not
  played. Seen in a race: spring on at the start, `engine0`, `tire0`, `crash1` on wall hits,
  forces up to about 2000 with the wheel centered.

Mahjong games (Taisen Hot Gimmick 5, `mahjong.rs`, `WAL_TYPEX_MAHJONG=hot-gimmick-5`): the
game reads its mahjong panel as a keyboard (DirectInput `GetDeviceState`, one call per frame),
the JVS board only gives the coins and service/test. The call is patched: the key states are
rebuilt from the PC keyboard's `A`-`N` (tiles, MAME's layout) and player 1's virtual stick
(start and b1-b5 = kan, pon, chi, reach, ron: keyboard `1`, left Ctrl, left Alt, Space, left
Shift, `Z`), every other key cleared. The game's own keys: tiles `1`-`0` `-` `Q` `W` `E`, start
`O`, calls `Y` `T` `R` `U` `I`.

`WAL_TYPEX_GUN_PLAYERS=2,1` chooses the virtual player of each gun (calibrating gun 2 with a
single mouse).

Reference for new gun games: [DemulShooter](https://github.com/argonlefou/DemulShooter)
(`DemulShooter/Games/Game_<System><Game>.cs`, e.g. `Game_TtxBlockKingBallShooter.cs`,
`Game_TtxHauntedMuseum.cs`, `Game_TtxHauntedMuseum2.cs`, `Game_TtxGundam.cs` /
`_V2`, `Game_TtxGaiaAttack4.cs`, `Game_TtxGungun2.cs`; Global VR, Lindbergh, RingWide... too).
Each module is an external process doing what `guns.rs` does from inside: per game executable,
the RVAs of the gun axes / trigger / offscreen flags it writes (`_AxisX_Offset`...), the game
instructions it NOPs so the game stops overwriting them (`NopStruct(rva, length)`), code caves
for outputs (recoil, damage, lamps: `SetOutputValue(...)` reads). Port those values into a
`WAL_TYPEX_GUNS` game entry; check the RVAs against our dump (DemulShooter targets a given
build: compare the bytes at the NOP addresses before trusting them). Its axis ranges are the
game's native ones (convert from our 0..=16384 / virtual stick range).

Elevator Action Death Parade (`WAL_TYPEX_GUNS=elevator-action-death-parade`): the gun board
record at +0x201BE8 (10 bytes a gun: sensor error flags +0/+1 cleared, offscreen +2/+3, x +4,
y +6 in 0..0x3FF0, trigger +8), board state +0x201C10 = 2 (connected), each gun's button
(`b2`, right click) a byte of its player's state (+0x212235, +0x21228D) and a JVS bit; no reload
button (aiming off the picture reloads). Its JVS board is polled with `7D 00` (unknown,
acknowledged like `67 xx`: unanswered, the analog read after it was lost and the game started
in its gunsight calibration screen) and reads a single 4-byte switch block for the whole
cabinet (`WAL_TYPEX_JVS_LAYOUT=elevator-action`, from its switch test: system 0x80 test; byte 0
service 0x40, elevator panel up 0x20 / down 0x10 / action 0x08, 1P gun button 0x02, 2P gun
button 0x01; byte 1 SELECT 0x08, ENTER 0x04): both players' switches merged, each player's
button 1 its own gun button. Master volume = JVS analog input (the cabinet's volume knob, 0:
silent).

Harikiri Professional Baseball (2005, `launcher.exe` = the cabinet's `game.exe`, `-s`), a
touch screen baseball card game (offline here: the 12 teams, no cards nor saves; 2 coins):
* Touch screen on the JVS screen position input (`25 01`, `WAL_TYPEX_JVS_TOUCH`): x, y big
  endian raw values (reply parser +0x87BBA: `0x8EE006` / `0x8EE008`), the touch switch is switch
  byte 3 bit 0x10 (`native_map` `b4: btn12`). The touch object (`0x8EDE90`) maps the raw point
  through a 4-corner calibration (d:/game.ini `[Caliblation]`, defaults when missing: the test
  menu's inset marks at 280,320 .. 6580,5060, center 3460,2720) onto the display mode
  (`IDirect3DDevice9::GetDisplayMode`, +0x23F3) minus `ClientToScreen` of its window. The
  profile's corners (the picture's corners) were fitted from the positions the game computed for
  a 5x5 grid of raw points (within 5 pixels). The pointer is player 1's `rx`/`ry` (mouse or gun)
  mapped into the picture (`screenshot::to_picture`), drawn as a red dot (common crosshair).
* A 1024x768 game making its back buffer the display mode: `WAL_DESKTOP_SIZE=1024x768` with
  `WAL_DESKTOP_CLIENT=1` (display mode, window and client rectangles, `ClientToScreen` in desktop
  units: the test menu sizes its back buffer and window from them) and `WAL_D3D9_WINDOWED_SIZE`.
* In its window fitted on the screen two mouse loops froze it (endless `WM_MOUSEMOVE`): its window
  procedure moves the Direct3D cursor to the mouse on each mouse message
  (`SetCursorPosition`, call at +0x99E07 removed) and its exclusive DirectInput mouse (Wine
  confines and warps the cursor; `WAL_DINPUT_DISABLE=1`).
* Test menu (`switcher.rs`, `WAL_TYPEX_SWITCHER=switch.exe`): the test switch runs
  `switch.exe test.exe -s`, which closes the game window, starts `test.exe -s` and exits (back:
  `switch.exe game.exe -s`). The program asking asks the launcher to start the next one when it
  exits (`exe=test.exe -s`) and starts the switcher with the payload, whose own start of the next
  program is answered as done. The test menu's EXIT restarts the cabinet (`ExitWindowsEx`): the
  game started again. Its on-screen buttons (↑ ↓ MENU ENTER) are touched; SWITCH TEST: ENTER =
  switch byte 2 0x08 (button 7), SELECT 0x04 (button 8).


Usagi - Yasei no Toupai Online (2005, `mjc.exe`; the cabinet's `game.exe` starts it from a
`launch.conf` missing in the dump), an online mahjong game on a touch screen (offline here:
in-store battles and story mode against the computer, no cards; 2 coins):
* Boot: the game reads `etc/mjcconf.txt` (missing: defaults) and `d:/config/gameconf.txt`
  (missing: written with the defaults; its write thread waits forever when `d:/config` does not
  exist, a black screen). The profile installs it once (`initial_files`) with `FACTORYSETTING
  FALSE`: otherwise the first boot starts with the clock setting screen (years up to 2020).
* Network check (CABINET NO.01 (MASTER): ETHERNET, MASTER, LLB, NESYS, WMR, WLB, PDB, CDB, RKM,
  EVM): the game connects on TCP 52001 to the local message relay `bin/lmrd.exe`, which the lobby
  `bin/llb.exe` also joins (the master flag from `d:/config/gameconf.txt`); `game.exe` starts
  both with `--no_daemon`. Without them it retries forever (MASTER/LLB ERROR). The payload
  starts them (`servers.rs`, `WAL_TYPEX_SERVERS`, in their folder, in a job ending them with the
  game); they run without the payload, D: is a Wine drive (`drives`). The relay's `MRN0 = NESYS`
  asks `nesys.taito.co.jp` (`/server/certify.php?gid=400`) for its world relay host: the
  profile's `etc/lmrd.conf` names a local one (nothing answers, no Internet request; NESYS stays
  ERROR -1029 on the screen). The check's state 9 then waits 10800 frames (+0xD2866, 3 minutes)
  for the world relay before marking WMR..EVM ERROR and going on offline: 60 frames.
* Switches (`20 01 03`, packed big endian with the system byte at +0x9EB5C8): test system 0x80,
  service byte 1 0x40, ENTER / SELECT byte 2 0x08 / 0x04 (buttons 7 / 8), touch byte 3: 0x08 the
  panel's line, 0x04 touching (+0x45A580: the position read while both are on, a release when
  0x08 stays on without 0x04: `WAL_TYPEX_JVS_HELD=btn13`, the touch `b4: btn14`).
* Touch position: the JVS screen position input (`25 01`), raw x, y mapped by +0x45A6A0 with
  `gameconf.txt` CENTERX/Y (3332/2748), CHANGEX/Y (1923/1939) and the TX1/TY1 skew (stored - 5000,
  0 by default): x = (raw - CENTERX) x 100 x CHANGEX / 10^6 + 640, y likewise + 512, on the
  1280x1024 picture; the profile's corners are that mapping's raw values at the picture's
  corners. The game makes a mouse of it (+0x41DC80: position, held, click on the first frame)
  for its 128 touch areas.
Attraction doors (`doors.rs`, `WAL_TYPEX_DOORS=<folder>`): the cabinet is an elevator whose two
physical doors close in front of the screen between stages and shake during some scenes. The
game drives them through `doors(left, right, speed)` (+0xC4B10; 0.0 open .. 1.0 closed, travel
time 4000 - 3000 x speed ms) and `vibration(level, power, time ms)` (+0xC4C40), which return at
once without the door board: their entries are hooked (5-byte jump, first instructions in a
trampoline; prologue bytes checked) and the doors are drawn over the back buffer before each
`Present` (`screenshot::set_overlay`): the dump's `DoorLeft.png` / `DoorRight.png` of
`Attraction Doors Pack/1280x720 alt` (each half of the 720x1280 portrait picture) in system
memory surfaces of the back buffer's format, copied with `UpdateSurface` (kept across resets);
a door moves toward its target at its travel speed, the vibration alternates it by power/200
every 33 ms. Known patches make the door checks of the test menu (+0xC4E20) and of the game
(+0x3EBA0) return true, so the game drives its doors.

Sonic Blast Heroes (`punch.rs`, `WAL_TYPEX_PUNCH=sonic-blast-heroes`), a punching machine:
the dump's `game.exe` is encrypted (the cabinet decrypts it), `game_release.exe` is the
decrypted v1.04. The cabinet's pad is a custom XIO node (`GWXioNode_Hero`: pad sensor switches,
the time the pad takes to pass its speed sensors, force ~ C / time² then a calibration table),
and a light curtain (3 HUMAN-SENSOR switches) guards it: none of them on for 0.2 s is "safety
sensor error, call an attendant", then the test menu. The game also has keyboard versions
(`CPunchingPadEmu`: a punch is F4 held, `CHumanSensorEmu`: broken while F9 is held), used when
XIO is absent: the two adapters' `je` are made `jmp` (both forced), the pad's F4 queries (held,
pressed, released call sites) answered from the virtual sticks (held: `accel` past ~18% or
`b1`), F9 never, and the pad's punch end (its vtable slot, which turned F4's hold time into the
raw value) replaced: the force is the trigger's peak during the punch (b1: full force) times
`WAL_TYPEX_PUNCH_MAX_KGF` (default 200), turned into the raw value by a binary search over the
game's own `GetKgf` (+0x31890, thiscall on a scratch pad; its float conversion overflows to
0x80000000 for the shortest times: counted as beyond any force). Its two buttons are XIO
system bits 0x100000 (Confirm, JVS down) and 0x200000 (Selection, JVS up).

K-On! After School Rhythm Selection sells collectible cards (a card dispenser) and scans up
to 3 of them before a game (a barcode reader). The dispenser is wired to the JVS board
(`WAL_TYPEX_JVS_LAYOUT=k-on`, `jvs_board.rs`): the card-ready line is player 1's switch byte 2
bit 0x80 (jam 0x40, empty 0x20; the game reads the `20 01 03` reply as one dword: system, then
the 3 switch bytes), the dispense pulse general purpose output byte 1 bit 0x08 (`32 03`). At
boot the game wants one of the 3 lines on (else error 0002 DISPENSER_ERROR), the empty and jam
lines off; after a dispense pulse the ready line must drop within 5 s (the card leaving) and
come back after 2 s to 60 s (the next card, else DISPENSER_JAM): it drops for 1 s. The
emulated dispenser is never empty. The game's card reader "connected" check returns true in this
build. The scanner is a keyboard (`kon_cards.rs`, `WAL_TYPEX_KON_CARDS=1`): the window
procedure feeds each `WM_KEYDOWN` to the reader (+0xCE70), which takes 13 digit keys less than
a second apart, then Enter, Ctrl, J; the 13-digit JAN code is looked up in the card table
(+0xBCC4C, 304 entries of 24 bytes; 0x62, 0x67 and 0x6A-0x99 refused: 254 cards). The payload
reads the codes from the table, draws a picker over the game (the game's own
`data\common\card_<n>.tga` pictures: the selected card, its neighbours smaller; drawn with the
common Direct3D 9 quads, `d3d9_quads.rs`, shared with the crosshair), browsed with player 1's
b1/b2 (b3/b4 by 10; `native_map` keeps them off the JVS board) and scans with `card`: the
keys posted to the game window, through the common key filter (`input_filter.rs`, the
executable's `PeekMessageW`: the real keyboard hidden). Selection kept in
`WindowsLoader\kon-card.txt`.

Won!Tertainment Music Channel (Capcom, 2009, version 4) is a kids' rhythm game on a touch
screen with a robot dog toy, a card dispenser and a card scanner (`WAL_TYPEX_WONTERTAINMENT=1`,
`wontertainment.rs`). Its JVS switches (`WAL_TYPEX_JVS_LAYOUT=wontertainment`, `20 02 02`, found
with its I/O test): system byte SELECT 0x80; player 1's first byte ENTER 0x40, door 0x20, the
dispenser's gate sensor 0x10 (labelled ENABLE: a card waits at the gate; off at boot: error
100), JAM 0x08, EMPTY 0x04; its second byte the LEFT / RIGHT buttons 0x80 / 0x40, SERVICE 0x08,
CARD OUT 0x04 (the card in the exit tray), TEST 0x01. A dispense (a phase machine polled every
100 ms, 0x43F480): motor on (output byte 1 bit 0x10) for 0.5 s, then the card must be gone from
the gate, which comes back on with the next card; CARD OUT's release is the card taken. The game
polls its switches irregularly (an input poll for ~10 output packets, gaps up to a second), so
the emulated gate's drop can arrive after the 0.5 s check: that check's jump is patched out
(0x3F552), the later phases still read the gate. Its two I/O threads sometimes write the input
poll's header over the output packet (`06 20 02 a b 33 06 ...`, a bad checksum): a checksum error
reply made it resend the same bytes then stop (error 903), so the packet is answered as it
parses, and the motor bit is read from the outputs before `33 06`.
COM1 is the infrared link to the Idol Puppy toy: frames `FD 02 ~(code+seq) code seq [data]`, a
reply's size from its code; the presence query `7E` wants the toy's `7E` frame (two equal state
bytes, then 0xAA), error 700 otherwise; its other frames get the toy's `AA` ack. COM3 is a
barcode scanner sending 12 digits + CR LF, read as a 48-bit hex value whose low byte of the high
word is the card's family; error 600 without the port. The cards come from the game's tables
(`wontertainment_cards.rs`): Puppy 0x11 (110), Outfit 0x21 (315), Accessory 0x22 (190),
Miracle Power 0x31 (30), the code at +8, the Shift-JIS name at +0x18 (the operators' version
cards 0x23 left out); a picker overlay (the names drawn with GDI into a Direct3D 9 texture,
`d3d9_quads.rs`): up/down browse, left/right the family, `card` scans (pushed on COM3), kept in
`WindowsLoader\won-cards.txt`. The touch screen is the mouse on the cabinet (a touch panel
driver): the window procedure reads `WM_MOUSEMOVE` (`GetCursorPos` over the client size) and the
left button; the gun's place in the letterboxed picture is posted as the mouse
(`input_filter::post_mouse`, `own_mouse`), the touch on b3.

Common payload options used by Type X2 games: `WAL_PIN_CWD=1` (`drive.rs`): the game's
`SetCurrentDirectory` stays in its own directory (`.\sh`, `.\data\sh` -> those folders), for Type X2 games (Gaia Attack 4 steps up with `..\`: SOUND ERROR).
`WAL_VFW_CODECS=vidc.wmv3=WMV9VCM.dll` (`vfw.rs`): registers Video for Windows codecs in
`HKLM\...\Drivers32` at startup, the DLL being in the game directory (Gaia Attack 4's WMV9 AVIs,
codec extracted from the dump's `wmv9VCMsetup.exe`). `WAL_VFW_READ_FIX=1` hooks the game's
`AVIStreamRead` around two Wine avifil32 bugs (`IAVIStream_fnRead`, upstream Wine, not
GE-Proton's) on fixed sample size streams (PCM audio): a size query
(`AVISTREAMREAD_CONVENIENT`, no buffer) answers 0 bytes (asked again with the stream's suggested
buffer size worth of samples), and a convenient read with no `bytes`/`samples` output is refused
(`AVIERR_BADPARAM`; given an output). Storm Racer G's movie audio.

### 6.3b Raw Thrills (`crates/payload-rawthrills`)

Raw Thrills PC cabinets read their JAMMA USB I/O board (HID) themselves: no driver DLL to
replace, the payload is started by `wal-loader`. `D:\` (logs, personal bests) goes to
`WindowsLoader` (`WAL_RAWTHRILLS_DDRIVE`).

The `sdaemon.exe` games, one engine (`sdaemon.rs`, `WAL_RAWTHRILLS_GAME`: `fnf` The Fast and
the Furious 2006 build, `drift` Drift 2010 build, `superbikes` Super Bikes 2010 build,
`h2overdrive` H2O Overdrive 2010 build; an address table per game, each patch site checked
against its expected bytes; the module doc has the details):

* The board is not opened: its init (open + I/O thread) is replaced by a thread building the
  board's 4-byte reports from the virtual sticks and handing them to the game's own parser,
  which keeps the held flags and pressed-once latches of the inputs (`0x1000..0x1010`) and the
  analog bytes; the per-frame board check always finds the board. Reports: `80` switches
  (coins, start, brake / handbrake, service, test, bill) and volume, `A0` gas / brake, `C0`
  wheel or handlebar, keypad key, buttons 1-3, TUNES, gear switches, `E0` DIP switches
  (default 0: networking off, machine 1; `WAL_RAWTHRILLS_DIPS`: before the board answers they
  read 0xFF, networking on, and the game waited for its linked cabinets).
* The base path of its files (the current directory) is left empty: the run directory's long
  path overran its fixed path buffers (a return into a file name's text after "Checking files").
* The dumps' DirectInput keyboard/mouse controls (IO flags `0x700`) are set back to the board
  only and the developer keys always read released (Space ends a race).
* Brake type: the game's (Super Bikes a switch, The Fast and the Furious an analog pedal with a
  separate HANDBRAKE), `WAL_RAWTHRILLS_BRAKE=analog|switch`. Pedals released read 1: the
  calibration skips 0 as the throttle minimum ("Max Must Be Greater Than Min").
* Gears (manual): Super Bikes shifts up on SHIFT (`0x1005`) and has no shift down (the game
  shifts down when braking): its developer key Down is made input `0x1006` (`shiftdown`); in
  the garage SHIFT changes the bike colour, TUNES the character, the neon colour cycles while
  the brake is held (`shiftdown` out of a race, game state not 0xB / 0xC). The Fast and the
  Furious has a 4 position lever (the gear switch held): `shiftup` / `shiftdown` move a lever
  kept by the payload, `gear1`..`gear4` for a real H shifter. Drift: the same, or a 6 speed
  gate from switch pairs with its `-6speed` (column 0x1005 / 0x1006, row 0x1007 / 0x1008).
* Force feedback (The Fast and the Furious, Drift): the game drives its wheel motor through the
  parallel port (PortTalk, absent: the port stays disabled), its force function (`0x46de10`,
  Drift `0x48a830`)
  (float -1..1 -> one byte, under 0x80 pushing left) replaced: the force goes to the launcher
  as `FFB_CONSTANT` (-force x 10000), no port I/O.
* Keypad (12 keys) read from the PC's numeric keypad; player 2's coin is coin 2.

H2O Overdrive (2010 "Triton" build, a later variant of the engine): the JAMMA USB board is a
device object the game allocates and opens. The board's `Open` (SetupAPI/HID, its I/O thread)
is replaced by a fake that keeps the device and marks the board open, and the board's
per-frame poll is replaced in place: it fills the reports from the virtual sticks and hands
each to the game's report parser (device + report in registers). Once the board reads as
present the update reads its state only through `GetStatusBlock`, replaced by that poll then
the original state copy. The game's input device copies the board's 62 byte state block into
named channels: Wheel, Gas (the throttle lever: neutral in the middle, forward / reverse from
the gas / brake), Start (also the boost, its own control too), View1..3 (the `C0` report's
button byte, active low), Gear (its high nibble, unused, sent released), Test / Service and
VolumeUp / VolumeDown (the `80` report, both pairs swapped against the older games), Coin1,
Coin2, Bill, and the keypad: 12 keys in the `C0` report's key nibble (the tracks and boats
selection). The `80` report's brake switch feeds no channel, the `E0` report is not used.
Service and test presses go through the game's press detector, which reads event rings its
gated-off keyboard poller would write: a trampoline at its entry writes the virtual buttons'
edges to those rings; `GetAsyncKeyState` is hooked for the same keys. The boot additionally
needs the board's PortTalk channel: the game opens `\\.\PortTalk` (the Raw Thrills PortTalk
driver) and must get a handle, then fires `DeviceIoControl` calls it does not check; the
driver is absent, so the game's `CreateFileA` / `DeviceIoControl` imports are hooked: the
channel opens as a fake device, every control succeeds (output zeroed). Movies: the game
handed Bink FMOD's sound output handle as a DirectSound object (not one under Wine): the
attract movies crashed at random; the handle is not fetched, Bink opens its own DirectSound.
Force feedback: the game's wheel force float (positive pushing right) and its centering
spring stiffness, read every frame, sent as `FFB_CONSTANT` / `FFB_SPRING` (on change and
every second).

Guitar Hero Arcade EDITION (game 1.0.5 / OS 8.4) is a Guitar Hero III build. Its GHA payload
bridge follows OpenParrot's GHA loader and shared `XInputEmu.cpp`: it emulates two connected
XInput controllers (the executable imports state, capabilities and audio GUIDs by ordinals
2, 4 and 5), disables hardware state writes, feeds the internal controller state from both
virtual sticks, writes `AspyrConfig.xml` and the Local AppData copy,
and selects the unlocked main-menu or attract-mode PAK files. AWL's `HKLM\SOFTWARE\Aspyr\Guitar
Hero III` open/create requests are redirected to a real per-user registry key, avoiding the
invalid-handle/permissions failure under Wine. The payload also grants the Game Explorer
`VerifyAccess` check and preserves OpenParrot's window title, sizing, drag, cursor, and right-click
minimize behavior. Defaults follow the dump's `teknoparrot.ini` (fullscreen, HD resolution patch,
unlocked menu); `WAL_RAWTHRILLS_GHA_WINDOWED`, `WAL_RAWTHRILLS_GHA_HD_PATCH`, and
`WAL_RAWTHRILLS_GHA_UNLOCK_MAIN_MENU` override those options. The launcher disables Escape and
Back + Start exit shortcuts so those inputs remain available to the game. Without the shared
XInput connection emulation, the game ignored the injected state despite the correct memory
writes. Gameplay and controls work (user: 100%).

Frogger (2011 redemption, `WAL_RAWTHRILLS_GAME=frogger`) uses a serial JAMMA board for
cabinet controls and a USBIO watchdog for status. The payload answers the serial probe,
feeds modulo-16 button edge counters in `S` reports for both players' starts and coins,
test, service and volume, and fakes USBIO discovery, version and pipe setup. Watchdog reads
become pending between reports and complete through the game's OVERLAPPED event; returning
an endless stream of synchronous reports trapped its update loop, freezing the animal rows
while water continued animating. The serial `WaitCommEvent` hook uses its three-argument
Win32 ABI, avoiding stack corruption. HASP imports are stubbed, and the rebuilt executable
loads at its preferred base (`exe_fixed_base: true`). Both players complete rounds; holding
Test enters the service menu, volume buttons navigate, and Escape exits. User-confirmed 100%.
See [FROGGER_CRASH_FINDINGS.md](FROGGER_CRASH_FINDINGS.md) for the decoder and report layout.

All Raw Thrills games: the cabinet reboot (`ExitWindowsEx`, H2O Overdrive leaving its service
menu) asks the launcher to start the game again, the process ended at once (its Direct3D
device's teardown crashed in DXVK); `ExitProcess` is logged with the game addresses on the
stack.

The H2O board games (`h2o.rs`, `WAL_RAWTHRILLS_GAME=supercars`: The Fast and the Furious
SuperCars, 2014 build; USB board through libusb): the game keeps its inputs behind
`SetControl(code, value)` (`0x4a9510`): switches `0x10000 + n` (START, buttons 1-2, MUSIC
`0x10003`, gear lever `0x10005..0x10008`, coins, test, service, bill, volume, digital brake
`0x10010`, keypad `0x10080..`), analog `0x10020..0x10022` (wheel, gas, brake, 0..4095). A
thread calls it from the virtual sticks (switches on change, analog every poll). The input
init (DirectInput keyboard/mouse, USB board) is not called, the board counts as present, its
message sender returns at once, the files' base path is left empty. The removed input init
also sets analog full scale (`0x10042`, at `0x477f910`): it is supplied as 4095 every poll.
Without it, the normalized steering and pedals divided by zero even with valid calibration
(locally reproduced: raw left / center / right 0 / 2048 / 4095, full scale 0; fixed: normalized
steering -1 / approximately 0 / +1).
Force feedback: the force
board's `0x402cf0(float)` replaced, the force sent as `FFB_CONSTANT`.

The same `SetControl` engine, later builds (`h2o.rs`, `alpine` Super Alpine Racer 1.50,
`snowboarder` X-Games Snowboarder 1.23, `snocross` Winter X Games SnoCross 1.58): the board's
named inputs (`start1 view1..3 tunes gear1..4 coin1 coin2 test service bill volup voldown
start2 keypad adc1..3`) bound to the same codes. These take the game's own path without a
board ("No I/O Board found. Using keyboard/mouse."; forcing the board present makes the game
wait for it forever): only the input init (DirectInput keyboard/mouse) is removed and the
thread feeds `SetControl`. Ski games: swing `adc1`, edge / tilt `adc3` (calibrated in the test
menu), views `0x10001` / `0x10002`; Super Alpine Racer draws for a vertical monitor (rotated in
its 1360x768 back buffer), X-Games Snowboarder is landscape. Their dumps' `d3d8.dll` (d3d8to9)
crashes assembling shaders with Wine's d3dx9: hidden, DXVK's d3d8. SnoCross: handlebar,
throttle, brake `adc1..3`, START also the nitro, snowballs `0x10001`, view `0x10004`; its dump
carries protection traps, undone (fatal C runtime heap check, a `jmp $` once a counter reaches
2, a feature check made 1), the cabinet mode flag (USB restarts, reboots on board errors) not
set, a graphics crash skipped, the base path left empty. Unlike the ski builds, its no board
path reboots ("Unable to initialize I/O Board!"): the I/O init result is taken as success, the
reboot made its final idle loop, the "I/O BOARD MISSING" displays and the force board init
return at once. It still reads the PC keyboard's developer keys: Space (ends the game) made
Escape. Force feedback: the handlebar force the race computes (`0x99ab6c`, -1.2401..1.2401,
positive pushing left), read every poll, sent as `FFB_CONSTANT`.

The Fast and the Furious Super Bikes 2 (`sb2.rs`, `superbikes2`, 2010 build): the SuperCars
engine, but the dump's input functions read every board code as a keyboard key (`and ecx,
0xff; jmp` in place of the board test): a board code reads the keyboard state byte `code &
0xff` of the game's table (bit 0 held, bit 1 pressed once), its analog codes a dword of the
game's analog table (0..255, turned into floats through the test menu's calibration). The
game's DirectInput keyboard is not created (its input init removed); its input poll is
replaced to write those bytes and dwords from the virtual sticks on the game thread (also
in the test menu's polling loops): START, VIEW, TUNES, SHIFT, the developer key Down
(shift down), coins, test, service, bill, volume, the digital brake (or the brake pedal past
a third), the keypad; lean, throttle, brake. START also drives the developer Space input
used by this dump to leave attract mode. Analog full scale (`0x10042`) is set to 255 (the
removed hardware init left it at zero, causing division by zero). Build fixes: the back
buffer format kept (R5G6B5 crashed), the race-ending Space check uses an unmapped key
(Escape shared its byte with VIEW), no error box on close, no Watson, no
Escape box, files' base path empty.

Dirty Drivin' (`dd.rs`, `dirtydrivin`, 2011 build 1.14): without its cabinet hardware (Raw
Thrills HID board, FTDI coin board, PortTalk) the game drives the truck from its developer
keyboard device: held keys ramp its steering (`0x8ad0fc`, -1..1) and throttle (`0x8ad0f8`)
floats. Those ramps are removed; a thread writes the floats (throttle minus brake), START and
the crank (developer key Space) and VIEW (V) through the game's `GetAsyncKeyState` (hooked in
its imports, every other key up), coins through the coin board's callback (`0x41eef0(type)`:
coin 1, coin 2, bill; audits and credits), TEST / SERVICE / volume through the switch latches
the game copies into its switch table every frame (`0x98c490..`). Its effects are HLSL
compiled at load: Wine's d3dx9_42 / d3dcompiler_42 fail one and the race crashes on the
missing effect (`tricks: [d3dx9_42, d3dcompiler_42]`); its race needs a 4 GB address space
(`WINE_LARGE_ADDRESS_AWARE=1`). Display (2026-10-13): native fullscreen, user confirmed
booting and fullscreen with `args: [-WinPC, -Windowed, -r, 1360x768]` and the rebuilt
payload. This arcade build still creates a 1368x768 fullscreen device with those arguments.
Batocera Xorg at 1920x1080 selected 1280x800 instead, clipping the right-hand crank prompt.
Its machine user profile now enables Gamescope (`width: 1368`, `height: 768`,
`args: [-S, stretch, -f]`): a captured 1920x1080 output shows the whole prompt, and the
device log confirms 1368x768. Local Wayland keeps the native fullscreen configuration.
Removed the forced windowed back buffer and screen-sized window overrides: the experimental
resize path failed a D3D reset (`0x8876086c`), recreated a 680x384 device and rendered black.
Force feedback: the race's wheel force (`0x886ec4`), mirrored
on tracks 8-14 (`0x96f770`). Build fixes: the hardware init result ignored, no reboot or
watchdog, no hang on a missing device.

Cars (`cars.rs`, `cars`, 2012 build 1.42, the dump's 4 GB patched `sdaemon.exe`): the game
reads its I/O board, the RIO (USB `VID_0C70&PID_0780`), through libusb0 (a reader thread of
its own, 64-byte interrupt packets parsed by type). Its libusb0 imports are answered by the
payload: one bus with the RIO, every call succeeding, writes accepted, each read a type 2
packet: switches as 4-bit transition counters (odd: pressed), two a byte, high nibble first
(coin 1 / 2, bill, SERVICE, TEST, volume up / down, START, VIEW, flip, jump, chatter), and the
12-bit analog channels (steering, gas, brake: high nibbles in bytes 11-12, low bytes in
13-16; calibrated in the test menu). Its HASP dongle (the API statically linked: login,
logout, read, write, encrypt, decrypt) is faked: the game encrypts "Flynn Lives" at start and
checks it decrypts back (identity), the serial number read at 0x28 (`WAL_CARS_SERIAL`);
without it the game reboots. The calibrated steering / gas clamp made unsigned (an infinite
scale while calibrating crashed). Its effects need native `d3dx9_43` / `d3dcompiler_43`
(cars not drawn). Display: native 1368x768 back buffer in a borderless screen-sized window
(`WAL_D3D9_WINDOWED_SIZE`, `WAL_WINDOW_POPUP`, `WAL_WINDOW_SIZE=screen`), scaled over the
whole screen (the game's own window left a black frame on larger Xorg modes; user confirmed
the fix). Force feedback: the wheel force the game sets (`[[0x18ae0d8]+0x1b4]+0x258`).

Nicktoons Nitro Racing (`sdaemon.rs`, `nicktoons`): the JAMMA USB board engine of The Fast and
the Furious (same parser, board init, status check, keyboard input functions, motor force
function), a kart: analog gas and brake, no gearbox, view; its IO flags already the board only.
The board device object is supplied for its status paths, lamp/watchdog writes accepted,
and its cabinet feature check emulated. Normal gameplay contains 105 inline AMD 3DNow
math blocks: modern CPUs faulted at `FEMMS` (`0x4b4c10`), leaving a white startup screen.
`nicktoons_3dnow.rs` verifies the complete blocks against fingerprints before replacing
them with SSE2 trampolines, preserving XMM registers, flags, stack operands and 64-bit
memory access widths. Boot, calibration and gameplay are user-confirmed working (100%).
The dump's opening `movies/bump640.ogg` (Theora), `rtlogo.m1v` and `bump2.m2v` contain
video streams only; no embedded audio track was found with ffprobe.

Batman (`batman.rs`, `batman`): Direct3D 11, RIO over libusb bulk transfers through the
shared `rio.rs` transport (Cars continues to use interrupt transfers). Gameplay, calibration
and controls are user-confirmed working. Batman's switch assignments differ from Cars: switch 7
fires, 8 is the digital brake and 9 starts. Default keyboard: 1 start, Left Ctrl fire,
Left Alt view, Space brake button, arrows steer / gas / brake. The brake pedal also presses switch 8 past a
third of its travel. Its type 2 report additionally carries keypad nibbles at payload byte
17 (numeric keypad with NumLock on; decimal/multiply for *, add/Enter for #).
Controls, including the Space brake button and keypad, are user-confirmed. Level loading
then hung in the deliberate spin at `0x12fb710`: the HASP cabinet check (`0x1384dc0`)
returned failure. Both the check and its caller are verified before the check is replaced
with success and cabinet mode `0x1a70c44` set to 3 (the primary cabinet dongle mode).
Mode 2 is a service dongle and draws a green SERVICE overlay; it is not used. Level loading
now starts (user-confirmed); the green overlay is gone with mode 3 (screenshot verified).
Force feedback reads the game's float at image +`0x7ef524` (`0x1abf524` in this build),
normalized by 1.2 and clamped to full scale; positive pushes left. The address and scale
come from [FFB Arcade Plugin's Batman implementation](https://github.com/Boomslangnz/FFBArcadePlugin/blob/master/Game%20Files/Batman.cpp),
verified against this executable's own FFB debug display. Its read instruction is checked
before enabling output. The RIO loop sends constant force through the launcher (gamepad
rumble fallback), including zero when the game releases the force. Runtime output verified
(`ffb: first motor force -499`); physical wheel testing pending.
Batocera at 1920x1080 uses a machine user override at
`userprofiles/rawthrills/batman.yaml`: Gamescope enabled, width 1368, height 768,
`args: [-S, stretch, -f]`. Fullscreen gameplay is screenshot-verified and user-confirmed;
the shared profile keeps the local display settings.

Injustice Arcade (`injustice.rs`, `injustice_cards.rs`, `injustice_overlay.rs`, `injustice`,
2022 UDK build 1.74): the dump's `sdaemon.exe` is the game unwrapped from its HASP envelope
(image base 0x3c0000, a rebuilt import table). The cabinet runs it in UE3's mobile simulation:
`-simmobile` selects its arcade configuration (`Mobile-UDK*.ini`); without it the PC defaults
are generated with the engine's plain `GameViewportClient` where the game's native code
expects its larger `RawGameViewportClient`, writes past it and the garbage collector stops on
an "Unknown token" ~40 s after boot. WinSCard (the NTI smart card reader, absent: free play)
answers a context and no reader; its hooks are stdcall (cdecl ones left the caller's stack 16
bytes off: a crash at the logo). The HASP API linked into the game (login, logout, read,
write, encrypt, decrypt) is redirected to a dongle memory in `WindowsLoader\dongle.bin`: after
6 failed logins the frontend spins on purpose (`jmp $`, the window stops responding); its
dword at 0x30 is the number of cards the operator may still dispense (none: "authorize more
cards", no game starts), refilled at each start. The RIO board is `rio.rs`'s bulk transport
with a second player's map and type 1 status reports (byte 7 0x40: a power-on reset), its 19
switches from the game's button table (coins, bill, test, service, volume, starts, the
players' normal / heavy / block / special, the card dispensers' vend buttons). The card
dispensers' sensor reads answer ready, not empty / low / jammed. Character cards: each player
shows a Code 128 card to a webcam (OpenCV `VideoCapture`, decoded by ZBar). The per-player
device lookup returns the player's camera, the capture calls give blank 640x480 frames, and
while a player's virtual card is on the reader its barcode is drawn into the gray frame handed
to the real `zbar_scan_image`: the game's own decoding runs. The game knows 130 cards
(barcodes from [injustice-arcade-cards](https://github.com/CB9001/injustice-arcade-cards)).
Each player's card binder (`injustice_binder.rs`, payload-common's `card_ui` canvas as for
Super Dragon Ball Heroes) is drawn before `SwapBuffers` (`injustice_overlay.rs`: the canvas
in a texture, one fixed-function OpenGL quad, the game's state saved around it). The card
button opens it (that player's RIO buttons held back meanwhile, `rio::BLOCKED`); its tabs:
all, characters, teams, bosses, gear; A scans the card (held to the camera 3 s, a badge at the
player's side), X turns the cards over, Y the next tab. Both binders open take half the screen
each. The fronts are the game's own card pictures: the script package `InjusticeIOSGame.u`
gives cards 1-100 as `RawBarcodes` / `RawCharacters` (an `ECharacterSelection`) and 101-130 as
`RawTeamBarcodes` 0-29 with `RTTeamDesc[i].TeamCharacter` (teams: three characters; 30 and up
are refused as future cards); a character's `TexturePackageStr` names its package in
`UDKGame\Content\UI\Characters`, whose texture keeps its source PNG (`CharacterCardFront`,
512x512, the card squeezed square): the payload reads that PNG (not the `boss_` one a few
packages also hold) and stretches it back to a card. The backs are drawn with the barcode.
Each player's last card in `WindowsLoader\cards.txt` (its barcode).
The first boot checks all its files (9 GB, minutes) once.
Full screen: a borderless window of the screen's size (the game renders at its window's size).

### 6.3c Namco ES3 (`crates/payload-namcoes3x`)

The 32-bit ES3 payload is installed as the game's Banapass reader DLL (`bngrw.dll`); Mario
Kart Arcade GP DX is its game. Main reference for ES3 games:
[bananatools](https://gitea.tendokyu.moe/TeamTofuShop/bananatools) (public domain,
segatools-style hooks for Bandai Namco PC hardware). Its `mkachook` targets MKDX and its
`dist/mkac/bananatools.ini` gives the game's identity (game id `SBZB`, game cd `MK31`,
ALL.Net version `1.10`, CA config version `18.16`, network `192.168.112.0`). Other useful
parts: `amcus/` (AMAuthd replacement), `board/` (NA-JV JVS board, Banapass serial reader
`bpreader`), `platform/` (dongle, network environment, DNS redirects).

- **AMCUS auth (`amcus.rs`).** The game creates the cabinet auth daemon's COM object
  (`AMCUS/AMAuthd.exe`, interface `IAuth`, CLSID {4603BB03-058D-43D9-B96F-639BE908C1ED},
  local server). Under Wine the call fails: error 0x1a at boot, network treated as down,
  Banapass cards refused ("you can't use the Banapassport card at this time"). The
  `CoCreateInstance` hook returns an in-process object ported from bananatools'
  `amcus/iauth.c`. The game's own wrappers sit at 0x401000-0x401c30 (v1.18.16): slot 9
  `GetUpdaterState` (200-byte state, read by about twenty wrappers), 10 cabinet config, 11
  version info, 14 ALL.Net answer, 18 MUCHA board auth, 19 updater state (must report 1),
  20, 23. Every slot takes one pointer or one dword after `this` in this 32-bit build, so
  bananatools' 64-bit `int64` parameters must not be copied.
- **Card server.** The card-server client talks HTTPS (WinHttp, default port, flag
  `WINHTTP_FLAG_SECURE`) to `192.168.112.254`, paths `/<region>/<api>/<function>`. All
  WinHttp strings are UTF-16. `WAL_NAMCOES3_CARD_SERVER` redirects that host to another
  `host:port` as plain HTTP (`netlog.rs`); `WAL_NAMCOES3_PROFILE_SERVER=1` serves a fully
  unlocked profile there (`profile.rs`, data from
  [MKDX-Unlocked-Profile](https://github.com/Harmmmm/MKDX-Unlocked-Profile):
  `server/getStatus`, `amid/getAmidInfo_bf`, `player/getData`, `judgement/getData`).
- **Test menu.** Two IC card options: the reader, and the card *vendor* (the Banapass
  vending unit behind the STR board). Enabling the vendor without one hangs the boot on
  E23-01 "IC CARD VENDOR DISCONNECT ERROR" (error code 0x62 from 0x6032ea): keep it off.
- **Auto accelerate.** With the accelerator released the race code (0x663400) sets a kart
  flag (`[car+0x9a]`) that forces full throttle ("auto accel is on!"). The payload turns
  the flag's `je` at 0x66389f into a `jmp` unless `WAL_NAMCOES3_AUTO_ACCEL=1`. Found with a
  temporary hardware write watchpoint on the kart's throttle input; pedal values themselves
  were correct.

#### Point Blank X

`PBX100-2-NA-MPR0-A63.exe` (Unity 5.1.3, Mono, 32-bit). The cabinet's I/O is the Mono
`DllImport`s of `BNUsio` (`Assembly-CSharp-firstpass.dll`) into
`PBX100-2-NA-MPR0-A63_Data/Plugins/bnusio.dll` (cdecl, plain names): the USIO board (switches,
coin and service counters, outputs) and the gun board on a COM port (`GUNPORT`). The game uses it
when `Setting.ini` says `CONTROLLER 0`; `1` is a PC keyboard/mouse mode (dumps ship with `1`
and a BepInEx input plugin).

- **Install.** `payload_install` puts `wal_bngrw.dll` in place of `Plugins/bnusio.dll` and
  `payload_loader` loads it at the executable's entry point (wal-loader): the filters are in
  place before Unity's first frame, and Mono's later load of that path gets the same module.
  The payload's `DllMain` takes the PBX path from its own file name (`bnusio.rs`).
- **Board (`bnusio.rs`).** `BNUsioController.update` calls `usio_Communication` once per
  frame, then `usio_GetSwIn` (test 0x80, service 0x4000, up 0x2000, down 0x1000, enter 0x200,
  P1 start `SW_PUSH17` 0x2000000, P2 start `SW_PUSH18` 0x1000000), `usio_GetCoin` /
  `usio_GetService` (counters the game decrements with `usio_DecCoin` / `usio_DecService`) and
  the guns. The virtual sticks are sampled in `usio_Communication` (edges for coin, service,
  test toggle). Boot checks: `usio_GetSystemError` 0, `usio_GetFirmwareVersion` 120..=126,
  `gun_OpenEx` 0. Gun positions are 10-bit values shifted by 6 (the original's `<< 6`),
  divided by 65535 and passed through `EightPointsGunCalibration`, whose default (no saved
  calibration) is the identity with y up: `lx` as is, `ly` flipped, 0 avoided (no position
  for the game). `gun_IsInRange` false while the `offscreen` native is held (b6, the gun's
  off-screen source). Natives for `native_map`: `trigger offscreen start coin service test up
  down enter`.
- **Test switch.** It latches on the cabinet: `test` toggles it (`WAL_NAMCOES3_TEST_TOGGLE=0`:
  held). On: the operator menu (`OperatorScene`); off: back to the game.
- **Crosshairs.** The game draws one per player when `GlobalData.isCrosshairVisible` (false by
  default, the cabinet has none). `WAL_CROSSHAIR=1` (the common option, the profile's default) sets it from
  `usio_Communication` (the game's main thread, Mono attached): the `Singleton<GlobalData>`
  instance is found with `mono_reflection_type_from_name`
  (``Artoncode.Core.Singleton`1[[GlobalData, Assembly-CSharp]]``, `mono.rs`'
  `class_of_type_name`).
- **Serial number.** The boot check shows `HKLM\SOFTWARE\NBGI\SerialNumber` (ERROR when
  missing, not fatal), written at load (`WAL_NAMCOES3_SERIAL`, default `WAL000000001`).
- **Input filter.** Unity reads the keyboard (Escape quits) and, in the simulated mode, the
  mouse: `payload-common`'s `input_filter` (shared with arcade PC, the executable's
  `PeekMessage`/`GetMessage` since Unity 5 has no `UnityPlayer.dll`).
- **Display.** `BootSceneController.Start` sets 1280x720 full screen; the picture is scaled
  to the screen.
- **Not done.** Outputs (gun recoil `gun_StrikeOnce`, start lamps `usio_SetGout` 15/16, player
  lamps 9/10), the ticket dispenser (`TICKET 0`).

#### Mach Storm

`src\game\ACE7_WIN\ACE7_WIN_10.exe` (2013, Direct3D 9, 32-bit, `machstorm.rs`), a dome
cabinet flight game; its data is `..\..\..\boot\WIN_GAME\USRDIR`. It imports no board
DLL: `wal_bngrw.dll` is loaded at the entry point (the system's loader) and the executable's
build (PE timestamp 0x52cfbf33, image size 0xf3a000) selects the Mach Storm code.

- **I/O board.** NA-JV on COM3 (`jvs.rs`, `init_flight`, the Battle Pod layout): analog 1
  throttle lever (0x80 idle), 2 / 3 control lever x / y; byte 0 service 0x40, up 0x20, down
  0x10, enter 0x02; byte 2 machine gun 0x02, missile 0x01, a third button 0x04 (the game's
  input object, 0x470e70, reads one byte per switch from the board state at +0x188).
  `WAL_NAMCOES3_REVERSE_Y` / `_THROTTLE` invert the axes.
- **Patches.** The device error list's push (0x7071e, `add [esi+4],0x10`) is removed: the
  cabinet camera, USB dongle and network errors are never shown. Two boot checks of an extra
  serial device (`RSTALL`, `vST` commands, 0x76430 / 0x76870) wait minutes without it: they
  return 1. The save path `%c:\%s\%s.dat` (drives F and G) becomes `.\%c%s.dat`, the
  `F*.dat` / `G*.dat` files dumps carry next to the executable.
- **Flat screen.** The picture goes through a 1920x1080 RG16 lookup texture made for the dome
  projector. `WAL_NAMCOES3_FLATSCREEN=1` (default): a 9-byte stub in the padding at 0x3d3637
  replaces the data argument of the texture creation called at 0x3d2fed with a flat screen
  map (each half bent toward the center, rows scaled with it; v below 0 wraps).
- **Window.** A 1920x1080 windowed device: the profile's `WAL_WINDOW_POPUP` /
  `WAL_WINDOW_SIZE: screen` make it a borderless full-screen window.
- **Input filter.** XInput (#2-#4) reports no pads; keyboard and mouse messages filtered.
- **Not done.** Outputs (lamps, fans, seat), the cabinet camera (photo).

#### Lost Land Adventure

64-bit (`crates/payload-namcoes3`, `lla.rs`): Unreal Engine 3, 2014, a dome cabinet for two
guns. The dump's `RSLauncher.exe` (cabinet launcher: I/O board, card reader, credits, test
menu) starts `LLA\Binaries\Win64\DomeShooterGame-Win64-Shipping.exe`; they share state through
`RSSharedData`. Both import `hasp_windows_x64_106993.dll`: the profile's `payload_install` puts
`wal_namcoes3.dll` in both places, and that library name selects the Lost Land code.

- **Dongle.** The game's dongle thread (0xa30950) checks, every 3 s, the USB key (the same
  enumeration at 0x20b0 as Battle Pod's, id 0x0c10) or the HASP: 0x40 bytes at 0xd00,
  decrypted, byte 0x3f the complement of 0x3e, then 13 bytes against the run-time serial
  template 0x16b3248 (`27282*15****`, `*` any character). The launcher's own check (0x68ad0,
  else **06-01 GUN CONTROLLER ERROR**, fatal) wants `2728`, characters 8 and 9 `0`, 10 `0`-`4`,
  11 not `0`: both get `272820150001`.
- **Launcher errors.** Its error manager (`[0x40e898]`, codes 1-67 registered at 0x337f0 with
  their texts) keeps a log of the raised codes (+0x1c0: code, tick), saved in
  `ErrorLogData.bin`. A screen "FATAL ERROR" without a code: dump that log.
- **I/O board.** `wajvio.dll` on COM3 (NA-JV, `jvs.rs`). `WAJVGetInput` gives one byte per
  switch (+0x188 player 1, bit 7 of each byte first; +0x187 test): byte 0 service 0x40, up
  0x20, down 0x10, enter 0x02, operator panel 0x01; byte 1 start 1 0x80, start 2 0x40 (names
  from the launcher's test menu variables `varTestStart1`...). The test switch only counts with
  the panel open, so the panel bit is on with the latched test switch.
- **Card reader.** The international ROM (`Data\romVersion.txt` `LLA100-1`; mode
  `[0x40e8b0]` from its 8th character) wants a Banapass reader on COM4 (else 07-12 / 07-11):
  NFC frames `00 00 FF len lcs D4 cmd ... dcs 00` (PN532 style), answered by `bpreader.rs`,
  ported from bananatools' `board/bpreader.c`. No card is ever presented.
- **Projector.** An NEC projector on COM1 (`projector.rs`): the launcher polls error status
  (`00 88`) and running status (`00 BF ... 02`) every 3 s; absent, it reopened the port every
  5 s, showed 09-08 "SERIAL COMMUNICATION WARNING", and GNOME reported it "not responding".
  Answered: no error, running status data byte 2 = 0x04, byte 3 = 0 (1: 09-10).
- **Language.** `-Language=` from the operator setting `[0x341084]` (1 JPN ... 8 THA, else
  none = INT). `WAL_NAMCOES3_LANGUAGE` patches the read at 0x2c28e. The profile uses JPN: the
  community English patch puts its English texts in the JPN files (the launcher adds
  `-voicelanguage=English(US)` for JPN), and the `*_LOC_JPN.upk` packages are the only
  localized ones. Menu captions baked in textures stay Japanese.
- **Flat screen.** The game renders a 3520x1980 back buffer of two 90 degree views yawed 45
  degrees left and right, then draws the screen through a lookup texture of `Startup.upk`
  made for the dome projector. Dumps carry a known patch (`CreateDomeMap`, on the
  uncompressed package) replacing it with a rectilinear view (about 127 degrees wide); the
  payload relies on it (the crosshair mapping below was measured with it). The attract demo's
  fisheye is a separate render, left as is.
- **Guns.** The game reads its gun camera itself on COM2 (115200 bauds, 0xa2eec0): 12-byte
  packets `5F player x y buttons F5` (x, y: f32 camera coordinates, about 0..1; buttons bit 0
  player 1's trigger, bit 2 player 2's: `GunPeripheral1PTriggerMask` 1, `...2PTriggerMask` 4;
  bit 6 camera error), a streaming device in the payload. The game maps them through its dome
  model (0xa2e570: a point on the dome; 0xa2e820: the fisheye projector image position, passed
  to the script's `SetMousePosition`); the crosshair (a 3D actor placed by yaw / pitch) is
  then drawn elsewhere on the flat picture. Measured on a 5x5 grid: a yaw / pitch of the dome
  point seen from (0, 0.375, -0.134) (the config's `DomeEyePositionY` 0.375), yaw x1.0985,
  pitch x1.5159 + 0.4233 rad, then `0.5 + 0.2812 tan(yaw)`, `0.5 - 0.3921 tan(pitch) /
  cos(yaw)`, measured with the patched texture: within about 1% of the screen (2% on the
  edges), in menus and in game. The payload inverts it (Newton steps through the game's own 0xa2e570): each gun aims where it
  points. The game writes 2 bytes back per poll (gun outputs, not used).
- **Test menu.** The launcher's window (created with style 0 at the default size) is a small
  topmost status overlay (network icon) it moves about 30 times a second; in test mode it goes
  full screen (GDI menu) and the game window shrinks to 256x60 (0x62ee0), the reverse when it
  ends (0x62fd0). The overlay took the game's focus and GNOME pinged it ("not responding");
  over the game as a popup it took the game out of full screen. The payload creates it as a
  popup and, while small, moves it off the screen without activation; when the launcher puts
  a window full screen on top (the menu, then the game back), it is activated. The window
  manager still keeps the full-screen game above the menu (a black screen on Batocera): alt-tab
  to see the test menu. Its first show must stay
  (hidden, or shown without activation: the test menu pages were never built, a crash at
  0x48210 on the test switch). The test switch counts only with the operator panel bit
  (byte 0, 0x01) on. Inside gamescope (headless test runs) the menu is not seen.
- **Not done.** Gun outputs (recoil), Banapass cards.

#### Time Crisis 5

64-bit (`tc5.rs`, `usio.rs`): Unreal Engine 3, 2015, one player per PC (a cabinet side).
`RSLauncher.exe` (Lost Land Adventure's launcher: card reader, projector, credits, test menu)
starts `TC5\Binaries\Win64\TimeCrisisGame-Win64-Shipping.exe` (`-NOINI -Language=JPN
-voicelanguage=English(US)`, English texts). Both import `hasp_windows_x64_105293.dll`: the
profile's `payload_install` puts `wal_namcoes3.dll` in both places, that name selects the
Time Crisis 5 code. Unlike Lost Land Adventure the game, not the launcher, owns the I/O.

- **Dongle.** The dongle type (`[0x1861958]`) selects the HASP (0xd00 read as Lost Land
  Adventure's, template 0x16f4360 `2737212499**`: serial `273721249900`) or the USB key (the
  enumeration at 0x20b0, id 0x0c10, template 0x16f4350 `27371*2400**` or the script's at
  0x16f4330). Both are answered.
- **Launcher.** Banapass reader on COM4 (`bpreader.rs`; absent: 07-01 / 07-02) and NEC
  projector on COM1 (`projector.rs`). Its error page is a full-screen topmost window; behind it
  the game window was minimized, and UE3 saved that size (160x31, clamped to 160x120) as
  `ResX` / `ResY` in `My Games\UnrealEngine3\TimeCrisisGame\Config\TimeCrisisSystemSettings.ini`,
  read back at every boot (`-NOINI` does not apply to it): a 160x120 game. The status overlay
  is handled as Lost Land Adventure's. Network errors 05-20 / 05-34 (ALL.Net auth) stay on
  the test menu; the game plays.
- **Window.** The game's own window is 960x540 with a caption (`Fullscreen=false`). The
  launcher payload sets `WAL_WINDOW_POPUP=1` and `WAL_WINDOW_SIZE=screen` in its environment
  after its own window setup: the game it starts inherits them (a borderless window the size of
  the screen, minimize requests dropped), the launcher's windows keep their sizes.
- **I/O board: USIO on USB (`usio.rs`).** The game links the USIO library statically
  (0x140001c00-0x140003800): SetupDi enumeration of the interface
  {E54BF304-66A3-476F-A456-C6DDAB8C7078} (bananatools' `usio_guid`), `CreateFileW`, WinUSB (one
  bulk IN, one bulk OUT pipe). The board's memory is read with `10 00 addr16 len16` then `len`
  bytes, written with `90 xx addr16 len16`, the data, a 1-byte answer. The library's thread
  reads 0x0000 (0x100 bytes: +0x02 status, 0 = no error, else backup / firmware `IRM1` /
  memory errors, the last two hang; +0x28 the game's `81 73` marker), 0x1080 (switches dword,
  0x1090 / 0x1092 coin and service counters, 14 bits), 0x1800 once, and writes the outputs at
  0x1420, `99 99` at 0x0008 (watchdog), 0x220 bytes at 0x2000 at boot. The payload answers
  these calls on the executable's imports. Switches (the operator menu's switch test): test
  0x80, enter 0x200, right pedal 0x400, left pedal 0x800, down 0x1000, up 0x2000, service
  0x4000, gun button 0x800000. No start button: a pedal starts.
- **Gun board.** A serial device the game looks for on COM1, COM2, COM15..COM3 (38400 bauds,
  0x140a54c30), one command byte, a fixed-size answer whose last byte is the complement of the
  sum of the others (table 0x16f2f80): `08` 10 bytes (x, y, two more 16-bit values big endian,
  flags: 0x20 trigger, 0x80 out of screen, 0x10), polled every frame; `1C` 10-bit x / y; `14`,
  `18`, `0C`, `04` one byte; `10` a 31-byte version string starting with `R`. The payload
  answers on COM1. With the default calibration (`testmode.xml`'s `varGunAdjust...`) the gun
  test puts raw (x, y) / 1023 (y up) on the screen at `1.148 x - 0.080`, `1.163 - 1.268 y`
  (measured, residuals under 2%); the payload inverts it.
- **Input filter.** XInput / DirectInput pads, keyboard and mouse hidden from the game (the PC
  build's mouse binds `Fire`).
- **Saved resolution.** UE3 keeps the window's last size as `ResX` / `ResY` in the prefix's
  `My Games\UnrealEngine3\TimeCrisisGame\Config\TimeCrisisSystemSettings.ini`: the game
  payload sets them to the screen size at each start (a minimized window saved 160x31).
- **Banapass (`WAL_NAMCOES3_BANAPASS=1`, the Options tab, off by default: not finished).** The
  launcher's AMCUS `IAuth` is answered in-process (`amcus.rs`, the older layout: slots 6,
  4, 5, 14, 9, 13; identity SBVE / TC51 1.00, the HASP serial). The launcher puts `https://`
  before the ALL.Net uri itself (the answer has none). Its game server is `spp.net` (protocol
  buffers schemas in the launcher, `namcoes3srv/src/spp.rs`, run in the launcher process): `POST`
  of a raw `spp.net.Request`, the answer's body by its `Content-Length`; any certificate is
  accepted. REGISTER_PCB must answer the status INITIALIZED (0) or REPAIR: with NORMAL the
  launcher ends in its "PCB invalid" state (22-02, 05-20, 05-56). Online, the card manager
  polls the reader (game card mode `+0x4f0` 1, the touch sets 2) and reads the card (access
  code, type 0x101). The game's script then never calls `TCArcadeLoadTouchedPlayerData` (mode
  5, the launcher's LOAD_USER): the touch only shows an empty message. To find in the script
  (LZO-compressed `TimeCrisisGame.u`). Off: offline, 05-20 / 05-34 on the test menu.
- **Not done.** Outputs (gun recoil, LEDs at 0x1420), Banapass cards (above), the cabinet link
  (2-player co-op: two PCs).

#### Tekken 7

64-bit (`tekken7.rs`): Unreal Engine 4, 2015, v1.12 (`TekkenGame\Binaries\Win64\
TekkenGame-Win64-Shipping_612.exe`, PE time stamp 0x566C3FBD, the dump's `.windowsloader`).
One player per cabinet (versus is two linked cabinets; the switch test shows P1 only). No
launcher, no dongle: the game imports no cabinet library, so the payload is installed as its
`xinput1_3.dll` (`payload_install`, `xinput1_3=n,b`). The game imports ordinals 2 / 3 of it,
which the loader binds to the payload's HASP exports of the same ordinals; `game_pads_hidden`
rewrites those two entries before the game starts (neutral pads).

- **Boot patches** (applied when the bytes match): the online check at 0x147380 returns 1
  (offline); the pushes to the boot error list at 0x16bc41 and 0x179050 (`add qword [rbx+8],
  4`) are removed. Without them the boot stops on 2-1 FIRST POWER ON, 21-4 FIRST CHECK ERROR,
  22-2 NETWORK ERROR 2, 7-1 CARD R/W DISCONNECT, 19-1 SYSTEM ERROR, 3-1 I/O ERROR 1.
- **I/O board.** The Namco JVS board on COM3 (`jvs.rs`; its Namco command `70 18` must be
  answered, otherwise the game reopens the port and the boot hangs at 16%). Poll `20 02 02
  21 01 22 06 32 02 00 00`. Switches of a player (the operator menu's switch test): byte 0
  start 0x80, service 0x40, up 0x20, down 0x10, left 0x08, right 0x04, left punch 0x02, right
  punch 0x01; byte 1 left kick 0x40, right kick 0x20 (0x80 is none). The operator menu: up /
  down, enter with button 1.
- **Online, Banapass cards (`WAL_NAMCOES3_BANAPASS=1`, default; the Options tab).** The
  "offline" function answers 0 (it is `authtype == "OFFLINE"`: Fated Retribution's dump sets
  it in `tekken.ini`). The game then creates the AMCUS auth daemon (`IAuth`, `amcus.rs`
  in-process, ALL.Net identity SDBS, `TE76` 1.00 / `TER1` 1.50, the dongle serial
  282814450001): Tekken 7's own layout (`OBJECT_TEKKEN`: bananatools' slots minus 2, state 184
  bytes waited on until +176 is 14, cabinet config 152 bytes without the link status), Fated
  Retribution's the newer one (`OBJECT_NEW`). The ALL.Net answer's uri is the game server
  (`https://127.0.0.1:9002`), the Banapass reader is on COM4 (`bpreader.rs`, the `card`
  button, F4; the card made once in the dump's `Saved\banapass.txt`).
  `WAL_NAMCOES3_AUTO_CARD=1` (default): the card is on the reader a second after start, for
  8 s (`bpreader::card_on_start`).
- **Game server ("graphene", `namcoes3srv/src/graphene.rs`).** HTTPS (the game accepts the
  self-signed certificate), `POST /` of a `graphene.protobuf.Request` (1 the `MessageType`, the
  request in the field of the type's name in lower case), answered with a `Response` (1 the
  type, 2 the result: 1 success, anything else is retried every 3 s). The messages are proto2,
  all fields required, numbered differently in each build: the server reads the game's own
  schema (the `graphene.proto` file descriptor in the executable, found in its image by the
  payload) and encodes the answers by field name, the fields not set at their defaults. Boot:
  RegisterPcb, SaveAds, LoadClientSettings, CheckDiagnosis (v1.12), Ping every minute (Fated
  Retribution reads the card only after a Ping answering `acid_status` / `bnid_status` 1). The
  card: LoadUser (a player made at the card's first use, `new_card`), LoadChar per fighter;
  after each fight SaveCResult (CPU) / SaveMResult (versus) and SaveChar (rank, rank points,
  wins / losses, fight money as a signed delta, treasure gauge). The players in the dump's
  `Saved\graphene\users\<bp_amid>`.
- **Game log (`WAL_NAMCOES3_GAMELOG=1`).** The game's printf-like debug log (0x223aa0 /
  0x3319f0, an empty function in these builds) to the payload log: the boot sequence's
  `get...SeqError()=<n>` results (1: done), menu texts.
- **Language.** Tekken 7's menus are Japanese whatever its `tekken.ini` `Language` (`us` read,
  the texts unchanged); Fated Retribution's are English.
- **Saves.** Settings, credits and bookkeeping in the developers' path `C:\perforce\tk7\master\
  ue4\TekkenGame\Saved\Savedatas`, mapped to the dump's `Saved` folder (`c_folders`, made in
  the dump at the first start).
- **Resolution.** The dump's `DefaultGameUserSettings.ini` asks 1280x720: the profile passes
  `-ResX=1920 -ResY=1080`.
- **Input filter.** Keyboard, raw input and the game's `PeekMessageW` filtered (developer
  controls). Unreal Engine's usage reports (`wininet`, etsource.epicgames.com) get no
  connection.

Tekken 7 Fated Retribution (2016, `TekkenGame-Win64-Shipping.exe`, PE time stamp 0x573CBE0E):
the same code (`tekken7.rs`'s build table: online check 0x204af0, error list 0x25e791 /
0x268e00), the same board and switches, 1920x1080 from its own settings. It saves in Tekken
7's folder (`C:\perforce\tk7\master\ue4\TekkenGame\Saved\Savedatas`, `*_75.bin`): the same
`c_folders` entry, to its own dump's `Saved`.

Tekken 7 Fated Retribution Round 2 (2019, PE time stamp 0x5CDB8E5A): the dump's
`TekkenGame-Win64-Shipping.exe` is a patched copy (a jump at the end of `.text` loading another
I/O emulator), its `.windowsloader` runs the untouched `TekkenGame-Win64-Shipping.exe.orig`.
The same code again (online check 0x1ed080, error list 0x244e31 / 0x24d8c0, game log
0x32d470), ALL.Net game code `TR21` 1.00, the newer IAuth. Its game client keeps only the
ALL.Net uri's host (HTTPS on port 443, Poco `ConnectionRefusedException` every 3 s
otherwise): the payload's `connect` (ws2_32 #4) sends the game server host's port 443 to the
server's port. Saves `*_V2.bin` in the same folder, to its dump's `Saved`.
Insignias (Fated Retribution and Round 2, "kenkyu"): the mode select's INSIGNIA RATE BOOST
is offered only to a member, LoadUser's `user_status` non-zero (the menu's set-up copies it
from the answer, 0: the panel greyed out); the server sends it to the builds whose protocol has
SetKenkyuBoost. LoadClientSettings sets the insignia event (`kenkyu_*`, its end a year ahead),
LoadUser the boost's end and the day's free boost (`kenkyu_boost_free_count`, "First try is
free"), SetKenkyuBoost / OsBncoinConsume start a one-hour boost, GetKenkyu adds the insignias
won.

#### Pokkén Tournament

64-bit (`pokken.rs`): Direct3D 11, 2015, `ferrum_app.exe`: update 24.05 (PE time stamp
0x58DDBEF3, online) and 26.02 (0x5C18DFCF, the last one, made offline when the network
service ended); per build the RVAs of the patches below. The cabinet's `init.ps1` starts it
with `fullscreen serverenv=production verboseLevel=0` (the profile's `args`; without
`fullscreen` a window). No launcher, no dongle library: as Tekken 7, the payload is the
game's `xinput1_3.dll` (`payload_install`, `xinput1_3=n,b`), whose ordinals 2 / 3 / 4 the
game imports (bound to HASP exports, rewritten in the import table at attach). The dump's
`dinput8.dll` is another loader's force feedback plugin: hidden.

- **Controller.** The cabinet's Pokkén controller is an XInput pad (USB 0f0d:0073): the game
  reads XInput pad 0 (buttons, triggers, both sticks, subtype from the capabilities) and lists
  the USB controllers (`driverUtil.dll` `driverUtilGetControllerUsbIdPairs`), stopping on any
  other id ("usb controller error"): the payload answers that pair, and the pad from player
  1's virtual stick (b1-b4 X A B Y, b5 / b6 L / R, b7 / b8 ZL / ZR on the triggers, start,
  the d-pad, both sticks). DirectInput: no device (`WAL_DINPUT_DISABLE`).
- **I/O board.** The Namco JVS board on COM3 through `wajvio.dll` (`jvs.rs`, `Game::Pokken`):
  test, service, coins, start; poll `20 01 03 21 01 22 06 32 03 00 00 00` plus `70 18`. The
  test menu (English): up / down (0x20 / 0x10) or service (0x40) choose, enter (0x02) enters:
  start while the test switch is on (the pad's A does nothing there). FREE PLAY is in COIN
  OPTIONS.
- **Boot checks.** The Namco USB dongle enumeration at 0x30b1d0 (the Battle Pod library: a
  0x628-byte block) answers the "USB DONGLE" 0b9a:0c10 (id at +0x22) with the serial
  274713190001 at +0x428 (2747, region 1, role 3, cabinet 19: parsed by the boot). The boot's
  serial step compares its first 8 digits with `F:\WritableConfig.ini` `[RuntimeConfig]`
  `serialID` (the auth daemon's file; written by the payload with `netID` ABGN3190001, as
  ARTEMiS derives it): "19-1 SYSTEM ERROR 1" otherwise. The system check wants Windows
  Embedded Standard 7 SP1 (`GetVersionExA` / `RtlGetVersion` through `GetProcAddress`: 6.1,
  workstation, `VER_SUITE_EMBEDDEDNT`) and the Windows account `arcade` (`GetUserNameA`):
  "19-12 SYSTEM ERROR 12" otherwise. The link check (`GetIfTable2`) wants a hardware interface
  with its cable connected: Wine marks none, the up interfaces but the loopback are ("4-1 LAN
  ERROR 1" otherwise). The gateway ping (0x5f0d30) and the store subnet check (192.168.123.x,
  0x5f1980) succeed; `BlockInput` does nothing.
- **Language.** The game picks its language index from `GetUserDefaultLCID` (Japanese 0,
  English 1, ... Spanish 5: the file suffix of table 0x984940, and the column of its
  multi-language texts) and its region from `GetSystemDefaultUILanguage` / `GetUserGeoID`. It
  carries only the Japanese files; on an English locale the navigator texts are Spanish: the
  three answer Japan (ja-JP 0x0411, GEOID 122). The test menu is English anyway.
- **Saves.** The operator settings and bookkeeping in the dump's `Win32\save_data`
  (`nbamsavdat.dll`); F: / G: / J: (logs) are drives in the dump. Without network the screen
  corner shows 4-1 LAN ERROR 1 (the in-store link), 2-1 FIRST POWER ON at the first start.
- **Movies.** The attract and stage movies (`Win32\movie\master\*.mp4`, H.264 + AAC) go
  through the Media Foundation source reader on the game's own byte stream, read
  synchronously (`ReadSample` of any stream). Two GE-Proton bugs froze them, fixed by patches
  of the runner (§ wine runner): mfreadwrite handed out the stream that was ahead, so the
  game's small video frame pool filled while the audio it plays them on was still to be read
  (patch 0110: the stream that is behind, as Windows); mfsrcsnk read the byte stream holding
  the source lock, while the game's byte stream completes its reads through
  `MFInvokeCallback` on the one-thread standard queue, whose thread waited for that lock
  (patch 0111: demuxing without the source lock): a still title screen, stopping a movie hung.
- **Banapassport cards (24.05).** In process, as the cabinet's AMAuthd: the AMCUS object
  (`amcus.rs`, `OBJECT_NEW` through a `CoCreateInstance` hook; game SDAK / PKF1, the ALL.Net
  uri path `/pokken/`, the reinit's state 0 at `Finalize`), the card reader on COM4
  (`bpreader.rs`; with `WAL_NAMCOES3_AUTO_CARD` the card goes on the reader at the game's
  polls after start, once per game: start also dismisses its messages), the game server
  `namcoes3srv/src/jackal.rs` on 127.1.1.1:9002 (the game `strlen`s the `gethostbyname`
  address: no 0 byte; ARTEMiS's `titles/pokken`: jackal.protobuf through the graphene
  dispatch, the matching JSON and the admission websocket for the online battles against the
  CPU). The game's server library speaks TLS 1.1 (axTLS): its `https://` checks answer "not
  https" (plain HTTP, the server tells by the first byte, `Connection: close`). A new card is
  registered by the server with the profile's name (`WAL_NAMCOES3_PROFILE_NAME`): the game's
  registration asks for the name on a touch keyboard. The card is saved once per credit
  (SaveUser after the last battle), players in the dump's `F\jackal`. The guest's name
  (hard-coded Japanese) is patched to `Player (No Card)`. 26.02 starts no network.
- **Text.** The game loads its texts from `Win32\text\master\resident_ntx_ja.drp` (and the
  navigator's `NAVI_nnn_ja.drp`): DRP archives (encrypted big-endian, zlib), NTXL string
  tables, labels looked up from the code and the layouts (`resident_tlt.drp`). The dumps
  carry a Spanish fan translation; 24.05's resident archive is Pokkén Tournament DX's tables
  (move lists, ...), without the arcade's Card / System / Tips and many labels: empty
  message boxes. `wal-pokken-text` (`crates/pokken-text`) exports the strings and rebuilds
  the archives from a translation memory; the English one is installed in the dumps (the
  originals as `*.orig`), 24.05 with the arcade resident archive of 26.02. The game takes 32
  tables at most in that archive (more: nothing drawn).
- **Closing time.** The test menu's CLOSE TIME SETTING (the shop's): the game warns
  ("N min. until coins can no longer be inserted") and stops taking coins.

#### JoJo's Bizarre Adventure: Last Survivor

64-bit (`jojo.rs`): Unreal Engine 4.20, Direct3D 11, 2019, `AJB-Win64-Shipping.exe`, update
28.02 (`JJL128-1-NA-MPR0-F02`, the dump `JJL10JPN-28`; the PC port of github.com/Aeyth8/AJB
runs the same exe). The payload is the game's `xinput1_3.dll` (`payload_install`,
`xinput1_3=n,b`), as Tekken 7. The game logs to stdout (the launcher's output). Its system
check (serial, I/O board, card reader, backup memory, touch panel, ALL.Net, store network)
passes in full; the game server is not there: national and store battles are off ("network
offline", the test menu's 5-24 / 5-1), the game plays as a guest.

- **Cabinet serial.** `nbamUsbFinder_GetInformation` answers the USB key (`patches::usb_key`)
  with `282713030001`: the game wants model 2827, region 1, type 3-5 and code 03 (found by
  logging its wide string compares). AMCUS (in-process IAuth, `amcus.rs`) gives the matching
  NetID `ABLN3030001` (`ABLN` and the serial's last 7 digits), game id `SDEX` / `JJL1`.
- **AMActivator.** `amactivator.dll`'s imports answered in-process (bananatools'
  `amactivator` stubs, public domain): not busy, statuses ok, generation 1.
- **I/O board.** `winusio.dll` (`CWinUsio`, ANSI SetupDi / `CreateFileA`) on the emulated
  USIO board (`usio.rs`): firmware 126 at board memory 0x12 (the game wants 120-126), the
  board name `NBGI.REAL_USIO` at 0x1800, the switches (test 0x80, service 0x4000, start,
  directions, 11 push buttons) and the analog inputs at 0x10a0 (both sticks; the d-pad drives
  the left one).
- **Card reader.** Sega's `libamw.dll`: its NVRAM `D:\sysfile.dat` (the dump's `D` drive),
  the Aime NFC reader 837-15396 on COM1 (`sgreader.rs`, from bananatools' `sg-*.c`: frames,
  firmware, LED board; no card) and the payment display (VFD) on COM2 (`vfd.rs`, the version
  answer only): the card reader row is NG until the display answers.
- **Touch panel.** The game asks `GetSystemMetrics(SM_TABLETPC)`: 1. The touches are the
  mouse's (or a gun's) left button where the cursor is (`kp0`), posted as mouse messages, a
  red dot where it touches (`WAL_CROSSHAIR`).
- **Store network.** The cabinet sets itself to 192.168.171.2 with `netsh`: replaced by
  `cmd /c exit 0`; from then on `GetAdaptersInfo` / `GetAdaptersAddresses` report that
  address and `IcmpSendEcho` to it replies (before, silence: an early reply sends the game to
  the store update server's mode). IAuth reports the cabinet links ok (the statuses of
  `GetCabinetConfig`) and settles in its idle state 15 (`settle_idle`), which the game waits
  for.
- **English.** The game's texts are keyed `FText`s and string table entries, looked up in
  the current culture's `Content/Localization/Game/<culture>/Game.locres`: the US locale
  (en-US) loads the dump's `en` one, no asset is changed. `wal-jojo-text`
  (`crates/jojo-text`) exports the Japanese texts to a translation memory and writes the
  resource (version 1, `FCrc::StrCrc32` source hashes); titles spelled one text block per
  character are found in the widget trees (a panel's slots, in order) and the English shared
  out over the blocks. The PC port's fan patch (`AJB-ENG-PATCH-ALEXIOR.pak`, 39 replaced
  assets) was adopted into the memory (`adopt`): a pak can't sit beside the loose files
  (Shipping refuses loose `.uasset`s once a pak is mounted), and its English widgets clash
  with the Japanese copies of the same keys. The memory and the fan patch are kept in the
  dump's `translation`. Still Japanese: the catchphrases and pose names (plain strings of the
  `m_words` / `m_pose` data tables) and the text drawn in textures.
- **Game server (always on; the card login unfinished, off: `WAL_JOJO_ONLINE=1`).** Without
  the server's `sys/serveralive` the game saves when it went offline (`OfflineDate`, an
  `FDateTime` in `F:\save_ajb\version.dat`) and stops at the system check once its offline
  period is out ("Offline operating time error", 5-52): the server answers it, the game clears
  the date. `wal_namcoes3srv::jojo` on the ALL.Net uri: HTTPS POST `<api>`
  (`sys/serveralive`, `user/login`, ...), a message is the MD5 of its MessagePack and a hash key (`AJB `) then the MessagePack: a request `[header map,
  parameters]`, an answer `[{result, session}, [result, values...]]` read by position (the
  game's `Response_<Api>`). libcurl checks the certificate: its SAN `127.0.0.1`
  (`tls_config`), `n.VerifyPeer=0` in the saved `Engine.ini`. The player's session comes from
  the answer's header map; a guest (`user/create`) gets none and plays offline (the game's
  `IsOfflineMode`). With `WAL_JOJO_ONLINE=1` the Aime reader holds a card (after a coin,
  until read: MIFARE blocks, `F:\aime.txt`): "play with this card?", the online mode select (national solo with
  `sys/national_match_info`). Not done: the sync server the login names (`UNetSocket`: a
  54-byte header, AES-128-CBC MessagePack, key `0123456789012345`): the game's first message
  (protocol 20000) gets no answer it takes, and it leaves every ~26 s ("disconnected from the
  game server"), even in training. National and store battles also need dedicated game
  servers (`UAJBInGameServerInfo`).

#### Sword Art Online Arcade: Deep Explorer

64-bit (`sao.rs`): Unity 2017.4 / Mono, Direct3D 11, 2019, `game\link.exe` (ROM
`SAO134-1-NA-MPR0-L11`), the BNA1 cabinet's satellite. The game imports nothing of ours:
`wal-loader64` loads the payload at the entry point (profile `payload_loader`,
`payload_install: [game/wal_namcoes3.dll]`). bananatools' `saohook` and `saoio` (public domain)
reproduced:

- **Satellite.** The game is the satellite (game seat) with an Intel processor and 6000 MB or
  more (`SystemInfo`), else the terminal: `UnityPlayer.dll`'s `ProcessorNameString` and
  `GlobalMemoryStatusEx` answered as `systype.c` (`Intel(R) Genuine Snake Oil`, 8000 MB).
- **Plugins.** Their Mono `DllImport`s are resolved through `mono_imports`; each library's first
  function hooks it (`saohook/unity.c` hooks them as Unity loads them): `bnusio.dll` (the real
  library on the emulated WinUSB USIO board, `usio.rs`, firmware 126, `NBGI.REAL_USIO`; bits as
  `saohook/usio.c`: button1-3 0x200000 / 0x100000 / 0x80000, the lever's buttons 0x100 /
  0x800000 / 0x400000, test 0x80, service 0x4000, menu 0x2000 / 0x1000 / 0x200, analog 0 / 1),
  `nbamUsbFinder_sup.dll` (`GetSerialNumber`: `282513040001`, model 2825, 04 the satellite),
  `bnReader.dll` → `libamw.dll` (Aime reader on COM1, its display on COM2, the `SEGA_AM_LOG`
  volume L:), `bnAMUpdater.dll` (`CoCreateInstance` of the AMCUS `IAuth`, `amcus.rs`: SDEW /
  SAO1 33.11, net id `ABLN3040001`, the cabinet at 192.168.170.11: the game wants 170 as the
  address's third byte, error 5-2 "CONTENT ROUTER MISMATCH", bananatools' netenv subnet).
- **Touch panel.** `GetSystemMetrics(SM_DIGITIZER)` = 0xC3 (`hooklib/touch.c`; Unity's
  `Input.touchSupported`, else error 21-1 "TOUCH PANEL DISCONNECT"); the menus are touched: the
  cursor's position, the `touch` native (mouse left button, `kp0`) posts the window's mouse
  messages (`touch.rs`, shared with JoJo).
- **Aime card.** `WAL_NAMCOES3_ACCESS_CODE` or a card kept in `F:\aime.txt`, on the reader for
  20 s after a coin or start (`WAL_NAMCOES3_AUTO_CARD`), 3 s after the card button.
- **Free play.** The common option writes the test mode's coin settings
  (`F:\TestModeData\2825-104_CoinOpt.<n>.bin`: AES-128 key and IV, then AES-128-CBC PKCS#7 of the
  44-byte `SaveCoin`, `freePlay` at +12, bytes 8-9 the byte sum).
- **Game server** (`wal_namcoes3srv::sao`, ARTEMiS' `titles/sao`, WTFPL, Dniel97's fork). The
  game forces the network on and downloads its master data at boot. ALL.Net uri
  `http://127.0.0.1:9002/`; posts to `<uri>2022060701/proto/if/<category>/<command>.php`: a
  40-byte header (command, vendor 5, game 1, version 1, check sum, length) and a Blowfish-CBC
  body (GssSite.dll's `Base_3DES_key`, 8-byte IV first, zero padded); the answer a 24-byte header
  whose length must be the encrypted body's. Messages by field name, encoded by the game's own
  definitions (`schema.rs`, every `GameConnectProt` class: byte, short, int, UTF-16 string,
  lists); the 141 master data commands from ARTEMiS' CSVs (built in, `data/`, typed as its
  `load_data_csv`, read as Python's `csv` module: byte-identical to ARTEMiS' answers), the game
  commands ported from its `base.py`, the players' data as its tables in
  `F:\saosrv\sao.json`. Where ARTEMiS' code cannot work as meant, the intended behaviour
  (noted in `game.rs`): default skills placed, disposal paying the sale price, inverted card
  conditions, properties 3/4, the title id.

#### Mobile Suit Gundam Extreme Vs. 2

64-bit (`exvs2.rs`): Direct3D 12, 2018, `exvs2_exe_Release.exe` 4.00 (ALL.Net SBUZ, MUCHA GX21
29.31, entry point 0x4dad54), the BNA1 cabinet. The game imports nothing of ours: `wal-loader64`
loads the payload at the entry point (profile `payload_loader`, `payload_install:
[wal_namcoes3.dll]`). bananatools' `exvs2hook` (public domain) and EXVS2-POC's client hook
(asesidaa/EXVS2-POC: no license, read as a protocol reference only, nothing copied) reproduced:

- **Direct3D 12.** The runner's vkd3d-proton (`d3d12.dll`, `d3d12core.dll`) is linked in the
  prefix with DXVK (`wine.rs` `setup_d3d`, as Proton does): wine's own d3d12 (upstream vkd3d)
  created no device for the game (a null device at its first `CreateCommittedResource`).
- **Two programs.** The game is a shop's cabinet (client type 1) that needs the shop's live
  monitor (LM, client type 2: the shop's server and display PC) on its network, else error
  21-01 LIVEMONITOR DISCONNECT (TeknoParrot needs two PCs too). The profile's `background`
  starts the same executable as the LM (`-wal-lm`), without player input, its window unactivated,
  out of the taskbar and moved off the screen (GNOME keeps it at 0,0, behind the cabinet's). The
  cabinet is the game played: a borderless screen-sized window (`WAL_WINDOW_POPUP`,
  `WAL_WINDOW_SIZE: screen`; the LM's hooks call user32 itself, not these options), started once
  the LM listens on its P2P port (127.0.0.2:30000 taken; its first boot builds its shader cache,
  a cabinet looking for it earlier stops on 21-01). Each its identity: client
  type patched (EXVS2-POC's `ClientTypePatcher`), dongle serial `28111401nnnn` / `28111101nnnn`
  (`nbamUsbFinderGetSerialNumber`), PCB id `ABLN` + the serial's last 7 digits. Their network is
  the link of instances on one PC (`link.rs`): the LM the master at 127.0.0.2, the cabinet
  127.0.0.3; the game's P2P terminals' broadcasts (UDP 30000+) reach the other program. The LM's
  check of the shop's cabinets 1 and 2 is off (developer option 27, EXVS2-POC's LM mode).
- **Patches of 4.00** (EXVS2-POC's): content router check (`(ip & mask) == 192.168.85.0`, the
  netenv subnet) true, network adapter check skipped, the opening's reminder skipped, developer
  option 6 "server connection after 1 am JST" on (`patches::detour`: its trampoline's jump back
  is absolute, the allocation more than 2 GB away from the code).
- **I/O board.** NA-JV on COM3 through the game's `wajvio.dll` (`jvs.rs`, one player of 16
  switches: start 0x80, service 0x40, up / down / left / right 0x20..0x04, A 0x02, B 0x01; byte
  1 C 0x80, D 0x40).
- **Banapassport.** The game's `bngrw.dll` imports (`bngrw.rs` callback mode): a tap request's
  callback gets the card's record (chip id +0x2c, access code +0x50) every 100 ms while the card
  is on the reader, until the next request; action requests answered through their callback. The
  card (`WAL_NAMCOES3_ACCESS_CODE` or `F:\banapass.txt`): the card button, or start
  (`WAL_NAMCOES3_AUTO_CARD`): the card is touched at the attract screen (start alone begins a
  guest game), start held back from the game for 3 s.
- **AMCUS.** `CoCreateInstance` of `IAuth` in-process (`amcus.rs`, bananatools' layout): game
  version 4.00, cacfg 29.31, place id `JPN1` (the game reads 4 characters, else its network
  information stays empty and an assertion stops it).
- **Free play.** The common option writes the cabinet's test mode settings
  (`testmode_pcb.json`, F: and its mirror G:): `.TestModeParam.coin.freePlay`, `.coin.remoteSetup`
  0 (else the LM's coin settings). `nbamsavdat.dll`'s files: `svd1`, version 1, the data's size,
  0, the SHA-1 of these 16 bytes and the data, then the data (JSON, `storage` of
  `{type, value}` by key); a file of these keys alone keeps the game's defaults for the others.
- **Game server** (`wal_namcoes3srv::exvs2`, EXVS2-POC's `Server-Vanilla` behaviour written
  again): plain HTTP on the ALL.Net uri (`127.0.0.1:9002`), `nue.protocol.exvs` Request /
  Response (proto2, read from the game's own `game_server_nue.proto` descriptor: the schema of
  `graphene.rs`, extended with floats, fixed integers, nested enums and an enum's first value as a
  required field's default), the matching server's ping and node id on `/match`
  (`matchmaking_server_nue.proto`). The game data (every mobile suit and navigator, the 56
  echelons, matching tables, Triad CPU courses); the players in `F:\exvs2srv\players`, each the
  game's own messages (pre-load user and record, pilot data, customizations); battle results
  (versus, Triad) update GP, echelon (downgraded at the threshold: EXVS2-POC's test is
  inverted), navigators' familiarity, mobile suit use counts, the tag team's skill points, the
  win / loss record or the Triad scores, ribbons and courses.

#### Mobile Suit Gundam Extreme Vs. 2 XBoost

The same payload and server (`exvs2.rs`, `wal_namcoes3srv::exvs2`) for XBoost (2021),
`vsac25_Release.exe` 4.50 (SBUZ, MUCHA GXX1 27.35, entry point 0x51e9d4); the build is told by
its entry point. What differs from 4.00:

- **Identity.** Dongle serials `28431411nnnn` (cabinet) / `28431111nnnn` (LM), PCB id `ABLN` +
  the serial's last 7 digits, game version 4.50. Test mode settings in `F:\25\` and `G:\25\`.
- **Patches of 4.50** (EXVS2-POC's offsets, each checked against the original bytes): content
  router (XBoost also wants the address' last number in 64..95) true, client type, the seven
  network adapter checks, the opening's reminder, developer options 6 / 27.
- **Network.** The programs' addresses as the game knows them are 192.168.85.64 (LM) and .65
  (cabinet) (`link::virtual_net`); its P2P terminals on UDP 45000. The LM and the cabinet talk
  on IPv6 (UDP 40000, 50000; the cabinet waits for the LM's 40000: its P2P terminal is up long
  before, a first boot on a desktop opened 40000 95 s later): the game takes its addresses
  from `GetAdaptersAddresses(AF_INET6)` and reads the buffer whatever the answer. Wine fails that
  query without an IPv6 DNS server (DNS_ERROR_NO_DNS_SERVERS, the size left as it was: the LM read
  garbage and crashed at +0x2eba85). `link::ipv6_as_ipv4`: the IPv6 query answered with the IPv4
  cards; the game then copies an IPv4 address in the first 4 bytes of its `sockaddr_in6`
  (`c0a8:5540::`): the link binds and sends those on IPv4-mapped addresses (`::ffff:127.0.0.x`,
  `IPV6_V6ONLY` off) and gives the received ones back in the game's form.
- **Game server.** Told by the protocol (`Response.LoadRankMatch`): `load_rank_match` (a season
  open for a year, rank zone 1), XBoost's game data (400 mobile suits and navigators, game rules
  0..14, CPU courses 1..206, the day's Xross Fes rule, casual / offline points, wanted units,
  score battle), a new card's pilot with its solo / team rank match records; medals, P coin
  tickets and the online battle logs answered.

#### Mobile Suit Gundam Extreme Vs. 2 OverBoost

The same payload and server for OverBoost (2023), `vsac27_Release.exe` 4.80 (SBUZ, MUCHA GOB1
25.11, entry point 0x53c9ac). What differs from XBoost:

- **Identity.** Dongle serials `28681423nnnn` (cabinet) / `28681123nnnn` (LM), game version 4.80,
  test mode settings in `F:\27\` and `G:\27\`; the cabinet's rental (`27\time_rental`) removed
  before it starts (EXVS2-POC).
- **Patches of 4.80** (EXVS2-POC's offsets, each checked against the original bytes): XBoost's
  at their new addresses, and the **PC check** (EXVS2-POC's `PcCheckPatcher`): the game's
  hardware check (+0x452a60, a value of the PC's hardware) answered 0, and the keyboards it counts
  (raw input devices of 30 keys or more, `GetRawInputDeviceInfoW(RIDI_DEVICEINFO)`) answered
  without keys. A PC found (Wine lists the desktop's keyboards), the game wrecks itself once a new
  card is registered: a job (+0x1ad390, run by the job scheduler at +0x125630) came back with a
  garbage register, a crash at +0x125776 two seconds after `register_card`, no exception before
  it, no write to the saved register a hardware watchpoint could catch.
- **AMCUS and AMActivator.** IAuth v3 (`amcus::OBJECT_V3`): the newer IAuth's slots, its MUCHA
  answer 4208 bytes (an auth token at +3808, the division code at +4192, use / consume tokens 11 /
  10, force boot). The game imports `amactivator.dll`: its own object kept (`Create`, USB key,
  requests), `Update` off, the one-time key and the signature done and valid until 2099
  (`amactivator::hook_library`, EXVS2-POC's hooks; JoJo keeps bananatools' stand-in object).
- **Network.** The LM's P2P terminal on UDP 47000, its IPv6 ports 50100 (at once) and 46000 (with
  the cabinet, some seconds later: the cabinet waits for it).
- **Game server.** OverBoost told by `Response.LoadClassMatch` (`Version::OverBoost`): its game
  data (400 mobile suits, 51 navigators, the new and updated ones, game rules 0..24, CPU scenes
  1..7, courses 1..212 and from 250, the day's Xross Fes of EXVS2-POC's week with its blocklist
  and timer, free match tables, player level experience, the Triad's wanted unit 72),
  `load_class_match` (the four classes' rates, the top at 1500, promotion / relegation shares, a
  schedule for a year, the next Monday's class update), a new card's player level 1 and solo /
  team class match records (class 1, rate 1500), the training settings (`save_vst_result`), and
  the battle results' player level (level before / after, experience gained) instead of the
  echelons.

#### Mobile Suit Gundam Extreme Vs. 2 Infinite Boost

The same payload and server for Infinite Boost (2024), `vsac29_Release.exe` 4.90 (SBUZ, MUCHA
GIB1 04.27, entry point 0x542110). What differs from OverBoost:

- **The dump.** IB dumps come with another loader's hook in place of the Banapassport library
  (`bngrw.dll`, the original kept as `bngrw_orig.dll`): the profile puts the original in its
  place (`files:`). The hook's settings files (`config.ini`, `card.ini`, `lmnfig.ini`), its
  server (`Server\`) and its LM copy of the executable are not used.
- **Identity.** Dongle serials `28951428nnnn` (cabinet) / `28951128nnnn` (LM), net ids
  `ABLN4280001` / `ABLN1280001`, game version 4.90, test mode settings in `F:\29\` and `G:\29\`,
  the rental (`29\time_rental`) removed before the cabinet starts.
- **Patches of 4.90** (each checked against the original bytes): the content router
  (+0x6b0a10, the address check answered true), the client type query (+0x6deb20, answered the
  program's type), the `bootparam.bin` check (+0x6da63d), the opening reminder (+0x986718), the
  developer options (+0x6c7780, as OverBoost's), and OverBoost's PC check: the hardware check
  (+0x44cc40) answered 0, the keyboards answered without keys. No adapter check patch: the
  virtual network's cards pass them.
- **Network.** The LM's P2P terminal on UDP 49000, its IPv6 ports 48000 (the cabinet waits for
  it) and 50120.
- **Game server.** Infinite Boost told by `Response.SaveStageResult`
  (`Version::InfiniteBoost`): OverBoost's game data with IB's new (330..335) and updated mobile
  suits, 100 navigators, the route battles' level points and badges and the Xross Fes playable
  all day (the IB fork of EXVS2-POC's server, a protocol reference); OverBoost's new card
  records; `save_practice_result` (player level, navigators, mastery), `save_stage_result`
  received (no route battle high scores nor continue data kept).

#### Synchronica

32-bit (`crates/payload-namcoes3x/src/synchronica.rs`): Direct3D 11, 2015, `app\sync_release.exe`
REV3.67.08 (ROM SYN300-1-NA-MPR0-X08, ALL.Net SDBB, MUCHA SYN1 67.08), the cabinet's 10-point
touch screen. The payload is the game's `bngrw.dll` (the 32-bit module, chosen by the executable's
link time and image size). No ARTEMiS, segatools or bananatools support and no open game server:
the server (`crates/namcoes3srv/src/synchronica.rs`) follows the game's own `sync.proto` (proto2,
recovered from the descriptor embedded in the executable) and its `.xtal` scripts (plain text in
`data/`). Multi play (a second linked cabinet) stays off.

- **Extra configuration.** The cabinet's launch script passes `boot_param.xml`'s `extra_conf`
  as the game's argument: `wal.ini` (profile `files`) is read before `app\user.ini` and
  `app\config.ini` (the developers' settings: offline mode forced, card reader off, last
  authentication off). It sets a window, no cursor, the mouse not a touch, online
  (`enable_force_offline_mode = false`), `auth.enable_last_auth_checker` (off, the last
  authentication reads as failed once online: error 15), `bngrw.enabled`, and
  `debug.enable_file_table` off (its "verify resource 0/75598" never moves under Wine). Saves on
  F: and G: (the save library makes `save` in both, a missing G: is an assertion), dumps H:,
  logs J:.
- **USB dongle.** The Namco key enumeration (0x863890, `(index, out) -> count`, the 0x628-byte
  record: id +0x22, serial +0x428) answers key 0x0c10, serial `273110000001`: the checker
  (0x4e5a50) wants 12 digits, "2731" then "1" (else 19-1).
- **ALL.Net.** The AMCUS daemon (`IAuth`, `CoCreateInstance` of the executable hooked) is the
  32-bit `amcus.rs`, now given the game's identity (`set_identity`: SDBB 1.00, SYN1, cacfg 67.08,
  the dongle's serial in the cabinet config, else "dongle changed" 6, the game server as the
  ALL.Net answer's uri / host). The game builds `https://<host>/sync_v01r03/chassis/<name>.php`.
  The self check pings the content router 192.168.132.49 with ICMP (25-3 without an answer):
  the ping thread's four failure writes (-1, 0x75f729..0x75f8e0) write 0 (success, its
  `is_succeed`). The shop's hours, in the answer's time zone (+0900), turn the network and the
  cards off: closing (0x550dc0, minutes before the test mode's close schedule) and ALL.Net
  maintenance (0x550d90, 2:00-7:00) always false.
- **Game server.** `127.0.0.1:9030` (the other Namco ES3 servers use 9002: a second game's
  requests reached it), HTTPS (rustls, the game accepts the certificate). `result` 1 is the
  success. `heartbeat` 1 / 1 (game and card servers up: else the card icon "カード使用不可"),
  `songbit` every song, `chassisoperation` 16 zero bytes (`operation_info`, a null bit field is a
  script error), `baidcheck` without a BAID for an unknown card (the game asks for a name, sends
  `playerentry`, then `baidcheck` again), its generic counters with one per song at 2000 + id
  (the entrance's check throws without them), `playerinfo` the record's fields 2..136 as they
  are (every level and visible song unlocked, `WAL_SYNCHRONICA_UNLOCK_ALL`), `playerscore` the
  bests of the level, `playresult` (at the end of the credit, after the atelier): sync points
  gained, settings, the items got as ids (bits `id % 8` of byte `id / 8`, the order of the
  game's `bit_string`: `sample_bit_string.xtal`), the stages' bests; the players in the dump's
  `WindowsLoader\F\syncsrv\<baid>`.
- **Banapassport reader.** The 32-bit `bngrw.dll` exports: LED, beep and send-URL requests call
  their callback (the reader was in error without the LED's, the cards refused), the callbacks
  run on the game's thread when it polls `BngRwIsCmdExec` (the commands executing until then;
  100 ms later from a thread when not polled). `WAL_NAMCOES3_BNGRW_TRACE=1` logs the calls.
  `WAL_NAMCOES3_AUTO_CARD=1` (the profile's default): a touch while the game waits for a card
  (the title) puts the card on the reader and never reaches the game (`wm_touch_screen`'s
  `set_intercept`); for 30 s after, the touches are the game's (it waits for a card again once
  logged in, the "Touch to Play" lasts 20 s).
- **Atelier.** After a card player's credit it loads every fragment's `texture/txt_bottle`
  pictures; the dump has none for fragments 12 and 13: the load throws at every frame and the
  credit never ends (the play never saved). The executable's `CreateFile` / `GetFileAttributes`
  open them as fragment 14's. Copies of the files in the run directory instead (with the motif
  movies) hung the boot before the warm-up, every machine.
- **I/O board.** `wajvio.dll` opens COM3 itself: the NA-JV emulation (`jvs.rs`) is installed on
  its serial calls as well as the executable's (else 3-1). The test menu: select b6, enter b4.
- **Touch screen.** `SM_DIGITIZER` / `SM_MAXIMUMTOUCHES` (else 23-2) and the executable's
  imports of `RegisterTouchWindow`, `GetTouchInputInfo`, `CloseTouchInputHandle` are the
  payload's (`wm_touch_screen`, in payload-common; `dwTime` filled). The window procedure
  (0x469b40, its object in `GWLP_USERDATA`) scales the touches by the client size it takes from
  `WM_SIZE`: a `WM_SIZE` is sent once the object is there (else every touch is at infinity;
  `debug.print_raw_touch` is a bit mask: 1 down, 2 up, 4 move).
- **Free play.** The I/O manager's copy of the setting (0x7a0db5, `movzx edx, byte [ecx+4]`)
  is the common option; the setting itself ([[0x11f0b64]]+4) is kept at it for the test menu.

#### Taiko no Tatsujin Nijiro Version

64-bit (`taiko.rs`): Direct3D 12, 2020, `Taiko.exe` 12.00 (ALL.Net SBWY, game code S121, the
v12r00 endpoints), the BNA1 cabinet with its two drums; loaded at the entry point
(`payload_loader`). bananatools' `taikohook` (public domain, written for 12.20) is the reference
for the devices; each piece found in the game (it prints its own log on stdout, in the run log):

- **Devices (AMFrameWork.dll's imports).** `nbamUsbFinder` (dongle serial `284111080001`);
  `bnusio` (the USIO board): the test switch, the coin and service counters, the operator
  menu's up / down / enter, each drum's four zones read as analog inputs 0..7 (P1 left rim,
  left face, right face, right rim; P2 4..7) answered 0xFFFF for 40 ms per hit; `bngrw` (the
  Banapassport reader: the common callbacks, plus `BngRwGetFwVersion` / `BngRwDevReset`, else
  error 7-1); the Yoko QR reader on COM5 (the serial redirect: `31 00 00 00 55 00` per `57 00`
  frame, else 8-1); XInput answered with no pad; `F:\amframework` / `G:\amframework` created
  (else 21-10).
- **Network.** AMFrameWork's `WSAAddressToStringW` loops forever on an adapter address Wine
  leaves null (the watchdog then reboots: `ExitWindowsEx`, `wineboot --kill`): answered
  `0.0.0.0`, and the reboot refused. The in-process AMCUS (ALL.Net uri / host as `host:port`,
  no scheme). OpenSSL 1.0.2's `TLSv1_method` ordinals (170 / 172) moved to `TLSv1_2_method`
  (350 / 341) for rustls, `SSL_CTX_set_verify` mode 0.
- **Patches** (checked against the original bytes): the device check's dongle authentication
  (+0x215d3f, the dongle looked up in the shop's CabinetInfo file, `jg` -> `jmp`, else 5-51);
  the cabinet updater going back to idle after a first boot's startup authentication
  (+0x42fb7: woken again, the initial data asked, CabinetInfo saved); the boot scene's 22-1
  when the updater has not ended 3 s after boot (+0x213e84, the call removed: the updater takes
  about 10 s); the shop's closing time (+0x4bf7d, the CLOSE TIME SETTING read as OFF: by default
  the shop closes at 24:00 and from about 23:30 the Banapassport is refused, its icon NG and
  "communication failed" at the entry).
- **Sound.** WASAPI exclusive mode fails under Wine: no `nuscMain` mixer thread, the sound
  banks never finish loading and every scene after the boot stays black. The sound start
  (+0x552160) gets its settings with the exclusive byte (0x19) cleared: shared mode.
- **Card.** `WAL_NAMCOES3_AUTO_CARD=1` (the profile's default) puts the card on the reader when
  the entry scene starts (the scene logger: the scene manager's loop +0x216450, the current
  scene's RTTI name); then left rim and a don confirm its use, as on the cabinet.
- **Free play.** `PlayDataManager.IsFreePlay` (+0x1f69a0, the test mode's `ItemFreePlay`)
  answers the common option (`WAL_FREEPLAY` / `WAL_NAMCOES3_FREEPLAY`; unset: the operator's
  setting).
- **Game server** (`wal_namcoes3srv::taiko`): HTTPS protobuf, routed by the `.php` name, one
  request per connection (the client's close_notify awaited before ours, else "short read").
  Startup authentication, heartbeat, bookkeeping, initial data (every song's default flag),
  telops, folders, shop folders, song introductions, BAID check (new player: name entry and
  `mydonentry`; known player: the profile, costumes, titles, the achievement panel type 1..5
  and a non-empty generic info flag, else the scripts / game crash), user data (a default
  option setting always present), self bests (an entry for every song asked, zero when never
  played: the song starts only once its best has arrived), crowns (two bits per level per song
  and the donderful crowns, both gzip: the game gunzips them), play results (gzip: bests,
  crowns, recent songs, favourites, options, costume and title kept), challenge competitions,
  AI battle data and scores, tokens, song purchase. Every song, title, tone and costume is
  unlocked. The players in `F:\taikosrv` (one file per BAID).

### 6.3d Sega RingEdge (`crates/payload-ringedge`)

RingEdge games (Virtua Tennis 4; RingEdge 2: Guilty Gear XX Accent Core Plus R) link Sega's amLib statically and import no driver DLL: the
payload is loaded by `wal-loader`. amLib talks to the cabinet's kernel drivers, to the system
services (`mxmaster`, `mxkeychip`) over TCP, and to the JVS board. Each piece found from the
game's amLib (its own error strings name every function):

- **amLib's log (`amlog.rs`).** The release build keeps amLib's log calls, `log(function,
  line, format, ...)`, each gated by its module's level variable. `WAL_RINGEDGE_AMLOG=<rva>`
  replaces the function with a stub writing to the payload log and
  `WAL_RINGEDGE_AMLOG_LEVELS` sets the levels: every remaining failure shows by name
  ("amSramInit(177): CreateFileA Error!!"). Virtua Tennis 4's addresses are in its profile.
  Only the variables compared with 1 (`cmp level, 1; jl`) are levels: amLib's init flags are
  compared with 0 before some log calls, and setting them skips the init (Let's Go Island:
  no SRAM, a division by zero in amSramRead).
- **Devices (`devices.rs`).** `\\.\mxsram` is the save folder's `SRAM.bin` (2 MB; version
  IOCTL `0x9C406000`, size by `IOCTL_DISK_GET_DRIVE_GEOMETRY`, then plain reads and writes).
  The SMBus driver (device interface class `5c49e1fe-...`, SetupDi faked) carries the EEPROM
  (I2C 0x57, `E2PROM.bin`, 32-byte block transfers `0x9C40200C`) and the PCA9535 I/O expander
  (0x20, byte transfers `0x9C402004`): its port 1 holds the main board's TEST (0x04) and
  SERVICE (0x08) push switches, active low, which the test menu reads (the game reads the
  JVS board's); port 0 the DIP switches, also active low, where games read their monitor
  resolution (`WAL_RINGEDGE_DIPSW`, default `FF` all on: 1920x1080 for Virtua Tennis 4, Koihime
  Enbu, Under Night; Ge-Sen Love Plus Pengo! refuses it, "ERROR 0910 Wrong Resolution
  Setting": `8F`, 1280x720). Bit n-1 = switch n; switch 4 = vertical monitor, switches 5-7 the
  resolution (Dream Raiders manual: 5 + 2*6 + 4*7 on = 1 640x480, 2 1024x600, 3 1024x768,
  4 1280x720, 5 1280x1024, 6 1360x768, 7 1920x1080, 0 the game's default). Records the system menu makes, absent from new `E2PROM.bin` /
  `SRAM.bin` files (written by the payload when the profile asks; CRC-32 of bytes 4 on, then
  the data, a copy at +0x200 / +0x1000): the EEPROM's static record (record 0, 32 bytes, the
  main board's region at +12: `WAL_RINGEDGE_REGION=<hex>`; Dream Raiders wants 02, 04 or 08
  matching the keychip's region, else error 0903 "wrong region") and the SRAM's credit
  settings (record 7, 512 bytes: `WAL_RINGEDGE_CREDIT_RECORD=1`, all zero; Dream Raiders
  without it: error 0025 "main board malfunctioning", whose screen then spins on the
  uninitialized amCredit, a black "not responding" window). `\\.\columba` reads physical memory: amPlatform scans 0xF0000 for the
  `_DMI_` entry point, reads 64 KB of SMBIOS structures (the table must start at or below
  0xF0000), and takes the system manufacturer (`NEC`) and the third OEM string as the
  platform id (`AAL` RingEdge). `\\.\mxsuperio` (hardware monitor, Winbond-like): chip id
  registers 0x20/0x21 = `A0 20` (`0x9C402004`), the monitor register file read with
  `0x9C40200C` (0x48 = 0x2D) and written with `0x9C40A010`; most games go on without it
  (amHm "not found"), Transformers: Human Alliance stops on a missing status object. Blank SRAM and EEPROM are formatted by amLib itself.
- **PCP services (`pcp.rs`).** mxmaster on TCP 40100, mxkeychip on 40106 (its binary channel
  40107: the billing keys sent, acknowledged by the client with `$`; data the client sends,
  the billing's new play limit signature after `keychip.billing.playlimit=<hex>` and its
  answer, acknowledged with `$` on the data channel, closed, and with `$` on the request's
  channel, which pcppSendBinary waits for (else ERROR 0008 Keychip Access Failed); the
  `keychip.billing.*` values the game sets are read back as set); for test menus also mxinstaller 40102, mxgdeliver 40108, mxgcatcher
  40110 and mxstorage 40114 (its binary channel 40115; Let's Go Safari's amStorage waits a
  minute on a missing one, then error 1001 "Invalid number of storages for oneself"), answering `request=<name>` with `response=<name>&result=success`
  (with no service, amLib waits for the connection forever); the installer's
  `query_appdata_status` also gives `status=available&id=<game id>` (without them amInstall
  fails: Operation G.H.O.S.T.'s error 3005 on each boot but its first). Text protocol: prompt `>`, request `key=?&cache=1\r\n`, answer
  `key=value\r\n`. Keychip values are text (game id `SBWX`, billing ids) or hex bytes
  (region, flags). `mxmaster.foreground.next=<n>`: the game hands over to another
  application and exits (test button: 3, the test menu = the same executable with `-t`): the
  payload asks the launcher to relaunch with that application's arguments
  (`WAL_RINGEDGE_FOREGROUND`, default `3=-t`; `3=exe=<file> -t`: a separate test menu
  program, which the launcher starts instead of the game). `WAL_RINGEDGE_END_ON_NEXT=1`: a game
  still running 2 s after the request is ended (Teratoma; not by default: Medal no Gunman asks
  for application 0, itself, at boot).
- **Keychip MAC (DS28CN01).** amDongle asks `keychip.ds.compute=<7-byte challenge>&page=<n>`
  every 100 ms and compares the 20-byte answer with MACs it already knows, else error 0949
  "Keychip Not Found": 100 records loaded at random from the game's `SBWX_Table.dat` (10000
  records of 87 bytes: the challenge, then 4 page MACs whose bytes are shuffled, order in
  `MAC_ORDER`; then 10000 32-byte SSD records), and a fixed challenge with its 4 MACs in the
  executable (found by its bytes, else `WAL_RINGEDGE_DS_TABLE`). The payload looks the
  challenge up in both (`WAL_RINGEDGE_DS_FILE`): no keychip secret needed. Newer amDongle
  (1.14) also asks `keychip.ssd.proof=<16-byte challenge>`: answered from the SSD records
  (answer bytes shuffled, `SSD_ORDER`). Dumped executables can hold amDongle's 100 records as
  loaded at dump time and use them as they are (Transformers' test menu): the challenge is
  then found in the executable's image, its MACs or SSD answer right after it. A dump without
  its challenge file (SEGA Golden Gun: empty `fs\table`; amDongleSetAuthConfig fails, error
  0949) gets a generated one (random records, same size) in the save folder, opened in place
  of the missing path (`CreateFileA/W` hooks): amDongle only compares the keychip's answers
  with the file's records, and the keychip answers from the same file.
- **RingEdge 2** (`WAL_RINGEDGE_BOARD=ringedge2`, newer amLib 1.11). amPlatform's board type
  picks amBackup's SRAM layout: with platform `AAL` and maker `NEC` it reads a fifth OEM
  string, `AAL2` for a RingEdge 2 (4-byte aligned backup records; the RingEdge 1 layout's
  512-byte alignment fails with "invalid address"), and amSram's access unit (`0x9C406004`)
  is 4. amAuth (ALL.Net / NESiCA authentication, `nxAuth.exe` on the cabinet) is one more PCP
  service, TCP 40190: replies `<command>=ok` (`app.property=set&id=<sub game id>`,
  `accounting=start&code=100&player=<n>`), `current.status=ok&error=0&icon=normal&exit=false`,
  `system.time=ok&time=YYYYMMDDhhmmss`; without it the game waits forever before its window.
  The fixed DS challenge and its MACs are the same in all these games (an amLib constant).
  amAuth 1.40 (Under Night In-Birth Exe:Late) asks more: `serial.id=ok&keychip=<id>&main=<id>`,
  `close.time=ok&time=alltime`, `place.info=ok&size=206` with the 206-byte shop record on the
  auth data channel (TCP 40191, sent zeroed), `title.server.address=ok&ipaddr=0` (a number;
  no online server, no Aime card play), `card.info` (Aime reader) acknowledged. Its attract
  mode then shows an Aime banner ("offline, no Aime play" after 2 s offline, else the access
  code hint): a profile patch skips the banner choice (`0x32a502:EB31`; Late[st]:
  `0x2baac6:EB31`). Late's amJvs uses the serial port (`WAL_TYPEX_JVS_PORT: COM4`), Late[st]'s
  the `\\.\mxjvs` driver.
- **JVS.** amJvs opens `\\.\mxjvs` (driver mode), configures it with the serial calls and
  exchanges each packet with `DeviceIoControl` `0x9C402000`; the Type X board (Sega
  837-14572, moved to payload-common `jvs_board.rs`) answers through `serial::transact`. The
  sense line is DSR: modem status 0x10 before the address, 0x30 after (with the Type X values
  amJvs assigns 31 boards: error 6401 "JVS I/O board is not connected").
- **Shining Force Cross Raid / Elysion** (`WAL_RINGEDGE_ALLNET=shiningforce`,
  `sfcserver.rs`). Project DIVA Arcade's engine with an online title server: its HTTP client
  (`RINGEDGE-PRJF/1.0`, `/SBVB/` on the router) posts fixed size big-endian structures, zlib
  packed (`x-rd2-*` headers), each starting with the protocol version (Raid `0xC93D8B0E`,
  Elysion `0xDDBC372D`) and its command; the answers must have the exact size of their
  `NetData*Response` class (vtable + 0x30, the command at + 0x34): per-game tables. The
  player's data is the IC card's: `start_response` and `item_response` hand back the
  request's `card_body` (6604 / 8342 bytes on the wire), the game writes the card after a
  quest. The card is the game's development card in files (`iccd::usb::DeviceUSB`:
  `iccard.txt` / `iccard.bin` at a drive's root, the profile's `I:`), handed out by a patched
  card manager getter, inserted / ejected by the development keyboard's Delete key (the card
  input; the profile puts it in on the first start, `WAL_RINGEDGE_SFC_CARD_AUTO`); a blank card of the game's format created when the drive holds none (key record
  twice with a CRC-32 low half, body CRC). The game's `uncompress` call passes an
  uninitialized length (redirected), its network check compares the address with
  `192.168.68.0` (rewritten to the machine's network). Free play: the credit object's
  `is_freeplay` answers yes (Elysion: its vtable slot 0x14; slot 0x10 is `jvs_is_error`,
  error 6401 when it answers yes). Ticket / GP purchase then costs nothing.
- **Shining Force Cross** (2009, the series' first game, SBRT 1.03, profile
  `shining-force-cross`): the same engine, devices and title server with its own protocol
  (`0x65D9ABBB`, 12 commands): bodies not packed, 23 byte request header, 44 byte
  `card_key`, 6328 byte `card_body`, 12 byte answer header; `regist_request` is a new card's
  first game, its answer the card id the game writes on the card (0: the card stays new). The
  card format is a date, `FormatVersion(y, m, d, n)` = `((y * 12 + m - 1) * 31 + d - 1) * 10
  + n` (`ver2009082600` = `0x7212BC`; Raid `ver2011021400`, Elysion 2012-11-05): a new card is
  its `iccard.txt` only, the game makes its own blank key when `iccard.bin` is missing and
  writes the card after registering it (`WAL_RINGEDGE_SFC_NEW_CARD` size 0). Its card task asks
  the keys just pressed (the keyboard's bits at +0x24, the `WAL_RINGEDGE_SFC_CARD` fourth
  field). The shop network string has 3 NUL bytes of padding: room for `192.168.178.0`. Its
  amDongle uploads the billing's new play limit signature at boot (the keychip's data
  channel, `$` on both channels). Free play: CreditMngArcade's vtable slot 0x10. The
  automatic card press comes 3 s after the first start (the top menu up: without a coin, the
  first start's menu transition took it). Open: after a game's end (`end_response`, the
  billing's play count set, a trace record put) ALPB stays in state 6 (`EndCredit`, its
  trace log check never issues the free log count query `keychip.tracedata.put=?`), the
  next `alpbExStartCredit` fails (ALPB's stderr: "FAILED,6"), ERROR 8103 ALL.Net System
  Error (TIMEOUT); the card is written at a game's start, not at its end.

### 6.3e Sega Amusements Shell (`crates/payload-segashell`)

Sega Amusements' Windows PC cabinets (Transformers: Shadows Rising, 2018): the cabinet runs
Sega's `Shell.exe` (coins, credits, settings, bookkeeping, the test menu) and the game beside
it. The dump keeps the cabinet's `C:\sega` tree (`Sega/Transformers2/Transformers2.exe`,
`Sega/ShellData/*.ini` the Shell's settings the game reads, `../ShellData/` from its folder);
the game ships its `.map`/`.pdb`, so every address below has a name. System `segashell`,
payload `wal_segashell.dll` loaded by `wal-loader`.

- **Shell service (`shell.rs`).** The game connects to 127.0.0.1:18888 (`CShellMgr`). Packets:
  `TFM`, command id and data length (2 bytes each, big endian), 4 zero bytes, the data. Game
  commands 0x00-0x1c (`GAME_MSG_KEEPALIVE`, `LAUNCHED_OK`, `ASSETS_LOADED`, `ATTRACT_*`,
  `START_PRESSED` (player), `GAME_START`, `PLAYERS_IN_GAME`, `STAGE_*`, `TRIGGER_RECOIL`,
  `GAME_END`..., `SECURITY_CHALLENGE`) plus 0x1d (lamps, several times a second); Shell
  commands 0x40 `SET_SKU`, 0x41 `SETCREDIT` (data: the credit count), 0x42
  `SECURITY_AUTHENTICATE`, 0x43 `RESET`, 0x44 `EXIT`. The payload logs the game's events and
  owns the credits (a coin press adds one, `SETCREDIT`); the dump's settings are free play.
  Security: the game sends a random 4-byte challenge every few seconds and quits after 5
  unanswered; the answer is a byte-scrambled value the game checks with
  `CShellMgr::AuthenticateData`. A profile patch clears the constructor's "security enabled"
  flag instead.
- **I/O board (`board.rs`).** The "SAE board" is a USB game controller the game reads through
  DirectInput (the first joystick, `DIJOYSTATE`, axes set to -1000..1000) into a record:
  6 buttons in two alternating sets (current / previous, for presses: P1 start 0, P2 start 1,
  P1 trigger 2, P2 trigger 3, lever 4 front / 5 back), the guns 0-255 (`(1000 - axis) * 255 /
  1000`: reversed). `WAL_SEGASHELL_BOARD=<rva>` replaces `CSAEBoard::Update` (thiscall) with
  one filling the record from the virtual sticks (both axes reversed); a patch makes
  `CSAEBoard::IsActive` true (the lever is only read on an active board). Reload is aiming off
  screen. The Shell's gun calibration (`ShellData.ini` `Xmin`/`Xmax`...) is not a range of
  the raw values: the full 0-255 spans the screen.
- **Display.** The resolution comes from `SetInitialResolution(argc, argv)`, whose command line
  names (`-hdtv`...) are overwritten by `DefaultResolution()` (index 15, 1920x1080, when a check
  passes, else 14, 1280x720). `WAL_SEGASHELL_DEFAULT_RESOLUTION=<rva>` makes it return 14
  unless `WAL_SEGASHELL_FULLHD=1` (game option): integrated GPUs drop below 60 frames per
  second in stages at 1080p. The game paces itself (`CFrameRateMgr`: a 300 Hz timer, frames a
  whole number of ticks). Vsync stays on, with the launcher's 60 fps limit: without vsync it
  ran too fast on a Batocera machine at 60 frames per second all the same; at 1080p an
  integrated GPU missed refreshes with vsync (~22 frames per second), 720p holds 60.
  At start it builds its 594 standard shaders a batch per frame ("SYSTEM INITIALIZING...
  LOADING", about a minute).
- **Test menu (`testmenu.rs`).** The game has none (its test mode entry is never called): the
  cabinet's test menu is the Shell's (`Sega/shell/Shell.exe`, 32-bit, Direct3D 9, runs under
  Wine). TEST (F2) in the game asks the launcher to start `WAL_SEGASHELL_TEST_MENU`
  (`../shell/Shell.exe`, relaunch `exe=`) and ends the game; the payload, loaded by
  `wal-loader` in the Shell too, recognizes it by its file name and then only:
  sets the working directory to the Shell's folder, applies `WAL_SEGASHELL_SHELL_PATCHES`
  (`WAL_PATCHES_EXE=Transformers2.exe` keeps the game's patches out), writes the inputs and
  sends the test menu's exit back to the game. The dump's Shell is already patched past its
  security check (state 2) and I/O board wait (state 3). The Shell's main state machine
  (state at 0x5f034c, 34-entry jump table at 0x40d190): state 1 (init) returns 2; the
  profile makes it return 0x21, the test menu (0x428ff0), so the Shell skips its updates,
  Dinkey dongle (DK2WIN32, absent: "NO SECURITY KEY" in its error log, harmless) and game
  launch. Leaving the test menu goes to state 28 (launch the game, call at 0x40d0fd) or 2
  (restart, call at 0x40cfad): `WAL_SEGASHELL_SHELL_EXIT` retargets both calls to the
  payload's return to the game (relaunch with the profile's arguments).
  Inputs: the Shell reads its HID I/O board only once it is found (never here), into a
  15-byte report at 0x13fd030 (byte 1/2 P1 gun Y/X, 3/4 P2 gun Y/X, 0 = left / top; 6/7
  buttons 1-16, bit `n - 1`), turned into its button bitmap at 0x1404980 (button `n` = bit
  `n`; also set by its keyboard: 1-8, Q-I). `WAL_SEGASHELL_SHELL_INPUT=<report rva>,<bitmap
  rva>`: a payload thread writes both every 4 ms. Buttons: 1/2 starts, 3/4 triggers, 5/6
  lever down/up, 13 TEST, 14 SERVICE (`Config.ini` `TEST=13`, `SERVICE=14`). SERVICE moves
  the cursor, TEST selects; a TEST still held from the game's press is ignored until
  released. Its data folders are `game.ini` `[ShellData]` settings whose defaults
  (`c:\Sega\ShellData`, `c:\Sega\GameData`) are patched to `..\ShellData` / `..\GameData`:
  the settings and the gun calibration go to the dump's `ShellData/*.ini`, read by the game
  at start (`CConfigMgr::LoadShellDataAdjust`; `GetAdjstGunPos` clamps each 0-255 axis into
  [min, max] and stretches it to the screen: the dump's 100-200 used only the middle of the
  gun's travel). DEVICE CALIBRATION > CALIBRATION START: min/max widen as the guns move,
  TEST saves. The Shell writes ~50 log files a day in its folder: the profile's `files:`
  copies the dump's own `Sega/shell/Game.ini` into the run tree, which makes that folder a
  real directory there (logs in the prefix, not the dump).

**Showdown** (Codemasters / Sega Amusements, 2014; `Showdown/Showdown.exe`, Direct3D 11, the
Ego engine of DiRT Showdown; no symbols). An earlier Shell protocol and a PC game made arcade:

- **Shell paths.** It reads `c:\sega\Shell` (`Game.ini`) and `c:\sega\ShellData\*.ini`: the
  profile patches the four strings to `..\shell`, `..\ShellData\...` (the dump's folders).
  Its config manager validates `ShellData.ini` (`0x5aeff0`, each value against a maximum):
  the dump's `[Audio] AttractMusic=20` (a later Shell's volume; the game takes 0-3) fails it,
  no Shell manager, a crash at once. `settings.rs`: `WAL_SEGASHELL_INI=<section>/<key>=<value>,...`
  answers the game's `GetPrivateProfileIntA` / `StringA` (`Audio/AttractMusic=2`),
  `WAL_SEGASHELL_FREEPLAY` its `Credit/Freeplay`.
- **Shell protocol (`WAL_SEGASHELL_PROTOCOL=dsw`).** The same packets with the magic `DSW` and
  one numbering both ways (names at `0x594920`): game 0x01 ack, 0x03 `LAUNCHED_OK`, 0x04
  `ASSETS_LOADED`, 0x05 `CREDITUSED`, 0x06/0x07/0x08 game start / end / continue, 0x09
  security challenge, 0x0a event, 0x0b state (attract states every 5 seconds), 0x0c shutdown;
  Shell 0x0d `SETCREDIT` (data byte 0: the count), 0x0e `SECURITY_AUTHENTICATE`, 0x0f `EXIT`,
  0x10 `SET_SKU`, 0x11 keypad, bonus codes, 0x18 motion base, 0x19 QR code, 0x1a spoofed
  button. After `LAUNCHED_OK` the game waits 5 seconds for `SET_SKU` (handler `0x594640`, it
  sets the event the boot waits on), else it sends `GAMESHUTDOWN` and quits. `SET_SKU` data
  (16 bytes, `WAL_SEGASHELL_SKU` hex): 0 ?, 1 surround audio, 2 motion base, 3 seat belt, 4 age
  rating shown, 5 external screen, 6 Blue Ripple logo shown, 8-11 screen preset (u32: 0 legacy,
  1 standard, 2 super deluxe), 12-15 default view (u32: 0 bonnet, 1 chase). The payload sends
  it, then the credits, on `LAUNCHED_OK`.
- **Sound (`rapture3d.rs`).** OpenAL through Blue Ripple's Rapture3D (`OpenAL32.dll` router,
  `rapture3d_oal.dll`; MSVC 2010 runtime: `vcrun2010`). The dump's 2.6.5 crashes; the cabinet
  installs 2.7.4 (`Rapture3D audio installer/rapture3dgame_2.7.4_win.exe`, Inno Setup: its
  `sys/` DLLs, extracted with innoextract, go in the dump's `Showdown/`). Its settings
  (`HKCU\Software\BlueRippleSound`), set on the cabinet by `SetupAudioRegistry.bat`, are
  needed too (without them `BadDataException`s, then a crash): `WAL_SEGASHELL_RAPTURE3D=<format
  library>,<speakers .reg>` writes `Formats\UFL` (the game directory's `showdown.pfl`) and
  `Speakers\Configuration` (the layout of its `Stereo.reg`) at start.
- **I/O board.** A DirectInput game controller "SEGA IO Controller"
  (`win/actionmap/sega_controller.xml`: X wheel, Z brake, Rx gas, buttons 0 start, 1 view, 2
  boost, 3/4 music up/down, 5 reset car): the common fake wheel. The game polls `EnumDevices`
  every 2 seconds and keeps a device only when a raw input HID device of its vendor / product
  exists and is not an XInput pad (`0x961df0`): patched to "not an XInput pad". On a new
  device the force feedback processor's handler (`0xc0c8e0`) takes the processor's lock
  while the processor is gone (a freed lock, a crash): patched to its "no force feedback"
  exit; `WAL_DINPUT_WHEEL_FFB=0` also offers no DirectInput force feedback.
- **Force feedback.** `inpout32.dll`'s `Out32` (imported by ordinal 2; the dump's DLL needs its
  driver): the payload takes the import. Port 0x378, Ford Racing's encoding (`0xd2dd80`), the
  common `port_ffb` decoder (`WAL_SEGASHELL_FFB` percent).
- **PC inputs (`input.rs`, `WAL_SEGASHELL_PC_INPUT_HIDDEN=1`).** Keyboard, mouse and raw input
  messages dropped from its `PeekMessage`, raw input not registered, low level keyboard /
  mouse hooks not installed, XInput without pads.
- The game's own log: `OutputDebugString` (Wine `+debugstr`).

### 6.3f Wahlap (`crates/payload-wahlap`)

Wahlap Technology's Windows PC cabinets (Storm Racer G, 2013, with Sega; Storm Rider below): the game
(`bin/racing.exe`, a debug build) imports `usb_io.dll`, the driver of Wahlap's USB I/O board,
statically. System `wahlap`, payload `wal_wahlap.dll` installed as `usb_io.dll`.

- **Board (`usbio.rs`).** `UsbIO_InitSystem(0)` = 1 (board found; -3 would leave the game on
  the keyboard and XInput). `UsbIO_GetInputdata` fills `{u32 a, u32 b, u8 analog[4]}`; the game
  (`0x49f790`) makes its button word `a | (b & 0x18) << 2 | (b & 4) << 6 | (b & 1) << 9` and the
  analogs `value / 256` (wheel, gas, brake, the boost lever: bit 0x100 when under
  `UsbIO_SetBoostThreshold`). Bits from its `CInput::AddButtonPad` tables: 0x04 the coin switch,
  0x02 start (never set by the real board: start is the game's own Enter key, below), menus
  up 0x20 / down 0x40 / back 0x100, operator menu 0x100 + 0x20 held then released. The board's
  coin counter (`UsbIO_ReadSysCoins` / `DecCoin` / `CleanCoin`) is emulated but not credited by
  this build. Its memory calls are stubs in the real driver too (the game keeps files).
- **Inputs from the launcher only (`keys.rs`).** The game reads the PC keyboard from its
  window messages and pads through XInput: its `PeekMessageW` drops the real key messages and
  returns the key messages of the `key_*` natives (start = Enter), `XInputGetState` reports no
  pad.
- **Force feedback (`ffb.rs`).** `UsbIO_SetSteeringStatu(&{mode, 255, strength, a, b, 3})`: in a
  race the steering motor's centering strength, 0 at a standstill to ~750 at full speed (the
  test menu drives the motor with `x * 500 + 500`): the centering spring, pulling to the middle
  of the window `a`..`b` the motor holds the wheel in (0..255, `0x7F`..`0x80` the center; a
  race sets it -1..-1, unused: the center; the boot `0x7D`..`0x7E`). `UsbIO_SetRoadType`
  (0 road, 1 grass, 2 rough ground, 3 rumble strip) with the speed of
  `UsbIO_OutputCarStatuData` (`{speed 0..1, gear, ..}` floats): a vibration off the road. No
  left/right force is sent by the game. `WAL_WAHLAP_FFB_SPRING` / `_ROAD`: strengths in percent.
- **Movies.** WMV9 AVIs read through AVIFile: `WMV9VCM.dll` (from `wmv9VCMsetup.exe`) in `bin/`,
  `WAL_VFW_CODECS`; `WAL_VFW_READ_FIX` works around two Wine avifil32 bugs on the audio stream
  (6.3 `vfw.rs`). Without the codec the first frame fails and the game crashes.
- **Debug build.** Its asserts wait for a console key forever under Wine (answered "continue",
  `0xc008b`); one fires at each start (34 strings compiled in, 155 in the assets' table). The
  dump's assets are newer than the exe (its `_crc_list` names a missing `racingGold.exe`): the
  race's checkpoint billboards (HUD objects `checkPoint`, `finishPoint`, `checkPole`,
  `checkPole2`) exist in no resource and their per-frame update (`0x41bb20`) crashed on the
  first race frame: it returns at once.
- **Storm Rider (`motobikeio.rs`).** `all_test/game/Gold/motobike.exe`, the unprotected build
  (`motobikeGold.exe`, the 1.2.6 build its PDB belongs to, is encrypted by its dongle envelope);
  working directory `assets`. Its board driver `motobikeio.dll` (used by the game, by
  `moto_coins.dll`: coins, bookkeeping, settings, and by `FirstMotoLightDLL.dll`: lamps) is the
  same payload under that name (the launcher installs `wal_wahlap.dll` as both). Getters over the
  board's HID state: `GetControlButton` (panel bits 0-6), `GetIoKeyData` / `GetIoKeyState` (the
  switch byte, as Storm Racer G's `b`), `GetADData(0..2)` (10-bit handlebar, throttle, brake),
  `GetCoin` / `DecCoin` / `ClearCoin`; the input wrapper (`0x433720`) builds the same button
  word. Bindings: menus up 0x01, down 0x02, left 0x08, right 0x20, enter 0x10 (`0x45e1f0`), race
  0x04 boost (`0x47efe0`). `MemoryRead` / `MemoryWrite(addr, len, buf, 0)`: the board memory
  (`moto_coins.dll`'s settings record at 0x20, logs), `motobikeio.mem` in `assets`; the
  settings hold each channel's calibration (u16 min, max at +8): a fresh board's 0, 0 made the
  handlebar dead, channels never calibrated read 0..1023. Dongle class `Lock::Initialize` /
  `Lock::test` answered true in the game's imports. Keyboard from `PeekMessageA` polling its own
  window (key messages injected for that window). Same WMV9 movies; its full-screen 1360x768
  device fails under Wine: windowed over the whole screen. No force feedback (lamps only).
- **Display.** Its 1360x768 window (`racing.cfg` `fullscreen = 0`) made a borderless
  screen-sized window, the picture stretched, 16:9 kept.

### 6.3g Sega Europa-R (`crates/payload-europar`)

Sega Amusements Europe's Windows PC cabinets (Ford Racing Full Blown, 2006; SEGA Rally 3, 2008; GRID, 2010): the game
(`FordRacing/fordracing.exe`, Direct3D 9, DirectInput and DirectSound loaded at run time) runs
beside the cabinet's GameShell (`GameShell/GameShell.exe`: coins, credits, operator menu,
updates). It imports `inpout32.dll` (the parallel port: the force feedback board) statically.
System `europar` (also `segaeuropa-r`), payload `wal_europar.dll` installed as `inpout32.dll`
(`Inp32` / `Out32` at ordinals 1 / 2).

- **I/O board (`happ.rs`).** A Happ UGCI (`USB\VID_078B&PID_0010`), a HID device with several
  top-level collections. The game (`0x4de1f0`, the "HappAPI" code the shell shares) enumerates
  the HID class with SetupAPI, opens each interface with `CreateFileA`, keeps vendor 0x078b
  product 0x0010 (`HidD_GetAttributes`) and names each collection from `HidP_GetCaps` (table
  `0x53c6b8`: usage page 1 / usage 4 "JOYSTICK", 0x91 / 2 "COIN DROP", 0x91 / 3 "WATCHDOG",
  1 / 0x80 "SYSTEM", ...). Its thread `0x4de030` reads JOYSTICK with `ReadFile`, 8-byte reports:
  byte 1 wheel, 3 gas, 5 brake (0..255, `data/calibration.ini`), 6 buttons (0x01 shift up,
  0x02 shift down, 0x04 start, 0x08 view change; the shell's table at `0x431628` adds 0x10 TEST
  and 0x20 SERVICE; a report whose byte 6 is 7 is dropped). All of it answered by IAT hooks,
  one report per 8 ms read. COIN DROP (4 bytes, bytes 1-2 a coin counter) is read by the
  shell only.
- **GameShell (`shell.rs`).** The shell starts the game with `/h=<window>`; without it the
  game looks for the window "Game Shell - Windowed" (`0x467ba0`), and without one gives itself
  99 credits and free play. They talk with `WM_COPYDATA` (`dwData` the message): game -> shell
  (`0x467720`, its sender thread) 8 its window, 4 a credit spent, 1 acknowledge, 5/6/7/10/11/12
  game states; shell -> game (`0x467a20`) 3 the credit count (a higher one plays the coin
  sound), 9 quit, 13 a coin sound. The payload's hidden window (created when the game looks
  for it) owns the credits: a coin adds one, a game started takes one. The game reads free
  play itself (`[gamesettings] FreePlay`) but starts only with credits: in free play the shell
  gives 99 and never takes them. `WAL_EUROPAR_FREEPLAY` overrides the setting.
- **Force feedback (payload-common `port_ffb.rs`, shared with Showdown).** `0x467990` scales the steering force (-1..1) by the operator's
  strength (`[ForceFeedback] Strength`, 0..31 / 15) to -15..15 and writes one byte to the data
  port 0x378: 0 none, 1..15 positive (1 strongest), 16..30 negative (16 strongest). In a race it
  writes twice per frame, an opposite force then the one that stays (`0x4a20c0`, `0x4a2020`):
  the port is sampled every 4 ms into a constant force (positive: to the right),
  `WAL_EUROPAR_FFB` percent.
- **Settings (`settings.rs`).** `WAL_EUROPAR_RESOLUTION` answers its `Resolution` read
  (`0x466ac5`: 640x480, 800x600, 1024x768, 1280x1024, else 1600x1200), full screen, scaled
  by Wine.
- **Input.** DirectInput (keyboard, joysticks) is the common fake without devices
  (`WAL_DINPUT_DISABLE`, which also covers `DirectInput8Create` resolved by `GetProcAddress`).
- **Test menu (`testmenu.rs`, not enabled yet).** The operator menu is the GameShell's: TEST
  (`WAL_EUROPAR_TEST_MENU`) relaunches into `GameShell.exe`, the payload injected by
  `wal-loader` (the system's `program_loader`). Its security is patched
  (`WAL_EUROPAR_SHELL_PATCHES`: the launcher program's CRC on its command line, `0x406975`;
  the DS1991 iButton through `IBFS32.DLL`, `0x406ac1` and `GotValidIButton` `0x403b60`). Its
  boot (state machine `0x4066cf`, states 2-0x10: update scan, backup copy to `d:\backup`...)
  does not reach its game launch yet; jumping straight to the test menu state (0x14) shows a
  blank page.
- **SEGA Rally 3 (2008).** `Rally/Rally.exe` loads `./inpout32.dll` at run time
  (`LoadLibraryA`, `Out32` by name) and imports `xinput1_3.dll` (ordinals 2-5): the payload is
  installed as `Rally/xinput1_3.dll` (profile `payload_install`, `dll_overrides: xinput1_3: n`
  over Wine's builtin), its XInput exports report no pad, ordinal 2 (`Out32` in the export
  table) is redirected to `XInputGetState` in the game's import table, and `LoadLibraryA` of
  `inpout32.dll` returns the payload. Its board (`WAL_EUROPAR_BOARD=rally3`, `0x57b2f0`): the
  HID device whose attributes read vendor 0x1043 product 0, 15-byte reports (`0x57b640`):
  byte 1 wheel, 3 brake, 4 gas, 6 buttons 0x01 start, 0x02 handbrake, 0x04 view, 0x08 shift
  up, 0x10 shift down. Force feedback (`WAL_EUROPAR_FFB_FORMAT=rally3`, `0x5c8600`): port
  0x1020, low nibble `16 - |force| * 15` (0 none), bit 0x10 a positive force (to the right).
  Credits: no GameShell window; `WAL_EUROPAR_CREDITS=0x741748` (the credit count of the
  object at `0x741738`, a game starts when it is above 0 unless free play) gets one per coin;
  free play from `config.ini` `[Credit] Freeplay` (`WAL_EUROPAR_FREEPLAY`). Resolution
  `[Graphics] HorizontalResolution` / `VerticalResolution` (`WAL_EUROPAR_RESOLUTION`,
  1280x720 or 1920x1080); at 1920 the in-race timer, "time extended", "final lap" and
  countdown x positions (screen width / 2 at `0x5a6f28`, `0x59ea49`, `0x59e806`, `0x5a48e5`)
  replaced by tuned constants (`WAL_EUROPAR_PATCHES_1920`).
- **GRID (2010).** `Sega/Grid/GRID.exe` imports `inpout32.dll` (payload default) beside the
  Sega Shell. Its board is a DirectInput game controller, "SEGA IO Controller"
  (`ActionMap/actionMapSEGAController.xml`): the common fake wheel (6.1 `dinput.rs`) with X the
  wheel, Z the brake, Rx the gas, buttons 0 start, 1 view, 2 reset car, 3/4 gear up/down,
  9 look back. It scales each axis by `DIPROP_LOGICALRANGE` (unanswered: full throttle read as
  ~3%). Shell: the Ford Racing protocol's later version (`WM_COPYDATA`): its window from the
  command line only (`/h=<hex>`, `0x5f4281`; `WAL_EUROPAR_SHELL_ARG=1` appends it to
  `GetCommandLineW/A`), message 12 its window (`WAL_EUROPAR_SHELL_MSGS=window=12`), 4 a credit
  used, 19/21 lamps; shell -> game 3 credits, 13, 0x27, accepted only from the shell's window
  (`wParam`, `0x5e3f30`). Force feedback (`WAL_EUROPAR_FFB_FORMAT=grid`, `0xb9c900`): port
  0x1020, low nibble `15 - |force| * 15` (at least 1; 15 none), bit 0x10 a negative force. A
  deliberate crash at boot (`0x5ab9e5`, `*(0) = 0` when a cabinet flag is clear) is skipped.
  XInput pads are hidden (its xinput1_3 ordinals 2-4 point at the payload's "no pad").
- **Daytona Championship USA (2017) and its New Season Edition (2018).** `Daytona/Daytona.exe`
  (`Sega/Daytona/` for the New Season), Direct3D 11, 32-bit, beside the Sega Shell
  (`shell/Shell.exe`). It imports no DLL of ours: `payload_loader` (wal-loader). The first
  dump's `Daytona.exe` is a modified copy: the profile installs its original `bkp.exe` in its
  place. Its dump's `dinput8.dll` is not Microsoft's (`hide`).
  - *Crash at boot (`qcap`).* The game's photo camera (OpenCV through DirectShow video capture)
    opens the host's webcam through Wine's qcap; its sample grabber corrupts the game's heap a
    few seconds after start (an access violation in its allocator, `0x69xxxx`, a different
    thread each time, `GameData/config.ini` `ENABLE_CAPTURE` changes nothing): `dll_overrides:
    qcap: ""`, the game plays without a camera.
  - *Shader cache.* "データ初期化中" at the first boot is the game compiling its HLSL into
    `GameData/.shaders/shader_cache.bin` with the dump's `d3dcompiler_46.dll` (Wine's refuses
    its shaders, E5000 / E5018, and the game quits); a boot killed during it leaves a broken
    cache that crashes every later boot (restore it from the dump).
  - *Shell (`shell_tcp.rs`, `WAL_EUROPAR_SHELL_TCP=18888`).* The game connects once at start
    (`soc::ShellCommImpl`, `0x582930`) to 127.0.0.1:18888: messages `"DYT"`, the number (u16
    big-endian), the data length (u16 big-endian), 4 zero bytes, the data (names table
    `0x152fbc0`: 0..43 game -> shell, 44..51 shell -> game). The payload's server sends the
    credit count (45, 1 byte; not before the game's 2 assets loaded / 3 attract start: a count
    at its start corrupts its heap), takes one per game started (6) unless free play (99), and
    answers each security challenge (42, 4 bytes every 10 s) with 46. Its check (`0x582500`,
    stdcall, a scramble of the answer compared with the challenge; more than 4 failures stop
    the game, `0x5b9470`) accepts any answer (`WAL_PATCHES`, `mov al,1; ret 8`; the New Season's
    at `0x584600`). The New Season waits for the cabinet SKU (44, handler `0x5844e1`, any data)
    before it starts (`0x4dd18b`, "NETWORK DISCOVERY"): sent when the game says it is launched (1).
  - *I/O board.* The common fake wheel "SEGA IO Controller" (`0x47cdf0`, `0x5d9bb0`): X the
    wheel, Rx the gas, Z the brake (-1000..1000), the buttons through the table of its first
    reader (`0x1584220`, config `0x115c810`) to the switch bits (`0x5b61c0`): 0 START, 1 / 2 /
    6 / 7 the H shifter's gears 1-4 (bits 7-10, held in `0x19b468c`), 3 / 4 shift up / down
    (bits 14 / 13, edges), 8-11 VR 1-4 (the views). Manual cars are offered at car select (steer)
    but the race stays automatic: not found yet (property `0x540027`, forced to 1 by the
    settings object `0x1628c78` +0x2a).
  - *Force feedback (`inpwrapper.rs`, `WAL_EUROPAR_INPWRAPPER=1`).* The game starts
    `c:\sega\shell\InpWrapper.exe -h=<its window> -p=<port>` (`0x528b70`), which registers with
    a `WM_COPYDATA` (`dwData` 3, its window, `0x4dcd90`); the game then sends it each parallel
    port byte (`dwData` 0x20, `0x529570`, again until the answer is 1). The payload does not
    start the program and plays its window: `port_ffb` format `daytona`, the force in the low
    nibble (15 strongest), bit 0x10 to the right, two close values alternated for a texture.
- **Men In Black (2022).** `MIB.exe`, Unity 2020.3 Mono, 64-bit, a two-gun ticket game:
  `wal_europar64.dll` (the system's 64-bit payload) loaded at the entry point by wal-loader64
  (`payload_loader`), `WAL_EUROPAR_BOARD=mib` (`mib.rs`, `shell_mib.rs`). The image holds the
  cabinet's files only: a community pack's Unity Doorstop (`winhttp.dll`), BepInEx with its
  DemulShooter plugin and `MIB_ServiceMenu.exe` (a settings editor) removed.
  - *Shell (`shell_mib.rs`).* `MIB.MIBClient` connects to 127.0.0.1:18888 and quits while not
    connected. Messages: `"MIB"`, the operation (u16 big-endian), the data length (u16
    big-endian), a sequence number (u32 big-endian), the data; each acknowledged (1, its
    sequence number). The payload's server sends the credit count (66: player 0, count, part
    credit, maximum) at launch (101) and per coin (both players' coins in the common count),
    takes one per player started (301) unless free play, and answers each security challenge
    (6, 4 bytes every 10 s; more than 4 unanswered and the game quits) with 67: the 4 bytes
    whose `MIBCore.AuthenticatedData` scramble (an xor, 12 rounds of a keyed left shift with a
    parity bit, a bit reversal, two xors) gives the challenge, each round undone by trying the
    first byte's lost top bit.
  - *Settings.* `C:\Sega\ShellData\ShellData.ini` (`[Credit]` free play and costs, the guns'
    calibration, `MIBCore.SetCalibration`) and `GameSettings.ini` (`MIBGameSettings`): the
    profile's copies (`c_folders` `Sega/ShellData`, `files`): the calibration 0-4096 unclamped
    on both guns (axis -1..1 over the whole screen), `SWIPE CARD TO PLAY=OFF` (coins, not the
    card reader). The payload writes `[Credit] Freeplay` (`WAL_EUROPAR_FREEPLAY`, else
    `WAL_FREEPLAY`) before the game reads it.
  - *Guns.* The board is one Unity joystick (InputManager: `X Axis0` / `Y Axis0` axes 0 / 1,
    `X Axis1` / `Y Axis1` axes 3 / 2, inverted; buttons 5 / 6 `PlayerStart1` / `2`, 7 / 9 the
    triggers), and `MIBCore.Update` takes no input while a joystick has a name. Unity 2020 reads
    joysticks through raw input and HID: UnityPlayer's `GetProcAddress` of
    `mono_add_internal_call` returns the payload's wrapper, which registers its own
    `UnityEngine.Input::GetAxis` / `GetAxisRaw` (the players' guns, `1 - 2 * x` from the
    picture's top left, kept while off screen), `GetButton` / `GetButtonDown` / `GetButtonUp`
    (triggers, starts; edges per frame from `Time::get_frameCount`), `GetJoystickNames` (the
    names emptied) and `GetKey*` / `GetMouseButton*` (nothing pressed: Escape skips a boss).
    The game draws its own crosshairs. Free play: a start sets `CreditsUI.TakingCredit` until a
    lower credit count arrives, which free play ignores (the second player could not join):
    in free play the payload clears it when a start is pressed (`MIBCore.Instance
    .CreditsController`, through Mono's embedding API on the game's main thread).
  - *Lamps.* `RS232` opens the first port of `SerialPort.GetPortNames` at 19200 baud (lamp
    bytes): Mono's `RegOpenKeyExW` of `HARDWARE\DEVICEMAP\SERIALCOMM` fails (no port listed:
    Batocera's serial ports and Sinden guns untouched).
- **Mission: Impossible Arcade (2020).** `Sega/MissionImpossible/MissionImpossible.exe`, Unity
  2018.4 Mono, 64-bit, two players, each gun with two triggers: the same payload as Men In Black
  (`WAL_EUROPAR_BOARD=mig`: `mib.rs`'s Unity input functions, `mig.rs` its keys, guns, unlock and
  shots, `shell_mib.rs`'s `MIG` protocol).
  - *Shell.* `ShellManager` connects to 127.0.0.1:18888 and quits without it: header `"MIG"`,
    the operation, the length, the sequence number always 0, nothing acknowledged. Game ->
    shell: 1 launched, 2 assets loaded, 3 attract, 6 start pressed (the player; a continue too),
    27 security challenge (every 10 s, `AuthenticatedData`: Men In Black's scramble and key);
    shell -> game: 65 credits (count, part credit, part credits per credit: 0 keeps the game's),
    66 the answer, 68 quit. The game takes its credits itself (`CreditManager.Spend`) and a
    count sent replaces its own: the payload sends it from attract on (`CreditManager` does not
    exist yet at launch), counts the coins and takes one per start, none in free play.
  - *Settings.* `..\ShellData\ShellData.ini` from the current directory (the game folder),
    `GameSettings.ini` beside it: the profile's copy of the first (`files`), the calibration
    0-4096 on both guns; `[Credit] Freeplay` written by the payload.
  - *Guns.* `InputGun1` / `InputGun2` (chosen while the shell is connected) read
    `Input.GetKey(KeyCode.JoystickButtonN)`: starts 5 / 6, left triggers 7 / 9, right triggers 8
    / 10 (B1 / B2; either shoots, both together a faster burst, some minigames alternate them);
    `GunAdjust` reads axes `p1y` / `p2y` as the screen's x and `p1x` / `p2x` as its y from the
    top (-1..1 to 0..4096, then the calibration, unclamped). The wrapper's `GetKeyInt` /
    `GetKeyDownInt` / `GetKeyUpInt` answer those key codes (no keyboard key), `GetAxis` the
    guns (`2 * x - 1`, kept while off screen). The game draws its own crosshairs.
  - *Screen size.* `GunAdjust` and the sights use `Screen.width` / `height`, the shots
    (`CameraBufferManager.ViewportPointToRay`) a fixed 1920x1080: in another size the payload
    sets those two constants of its IL to the screen's (at the first `GetAxis`), so the shots hit
    the sights without gamescope. Its interface is laid out for 16:9: Unity at a 4:3 screen's
    size, or at a size other than its window's (the prefix's Unity settings kept 1600x1080 after
    a 1600x1200 screen), cut it on the right. The profile gives the game a 1920x1080 desktop
    (`WAL_DESKTOP_SIZE`, stretched over a 4:3 screen) and Unity `-screen-width 1920
    -screen-height 1080`.
  - *Two guns a player.* The two triggers are the player's two guns (`PlayerGunL` /
    `PlayerGunR`, one aim). The launcher tells the payload how many real lightguns are plugged
    (`WAL_GUN_COUNT`: tagged guns, else untagged absolute pointers; never mice nor touchpads,
    which take the players after the guns). Four: player 1 the guns of launcher players 1 and
    3, player 2 those of 2 and 4 (players 1 and 2 stay the game's players, their pads' start
    and coin too), each gun's trigger one side. Three: player 1 two, player 2 one. Two: one
    each while both play, its trigger firing both sides (merged), both player 1's while player
    2 does not play (`CreditManager.m_startFlag[1]`, or `PlayerManager`'s player 2 in the game,
    the continue or the join queue: `Player.m_playerMode` 1-11 / 16-19, 0 with
    `m_bInWaitQueueFlag`, read once a frame). A player with two guns aims with the one whose
    trigger was pressed last. Without lightguns (mice, pads): B1 the left trigger, B2 the right.
  - *Camera.* The lobby's player photo is OpenCV's `VideoCapture(0)` through DirectShow: the
    first video device, opened and set to 720x540 whatever `config.ini`'s `ENABLE_WEBCAM`
    (`WebCamera.ConnectWebCam`; the flag only hides the picture). On Batocera that device is
    a Sinden gun's camera, held by its driver: the Sinden cameras are hidden from its DirectShow
    device list (payload-common `webcam::skip_sinden`, OpenCvSharpExtern's `CoCreateInstance`;
    OpenCV 3.3.1 built without Media Foundation). Another webcam takes the photo; without one
    the game shows the characters' pictures.
  - *Missions and stages (`WAL_EUROPAR_UNLOCK`, on by default, a GUI option).* Missions 1 and
    2 are open, mission 3 after one is cleared (`ConfigManager.Mission3Unlocked` is never set:
    `GetConfigValue` returns its default, `config.ini` is read nowhere); a mission's stages are
    played in order: the stage select shows the next one for 1.2 s and plays it. Once a frame
    (the guns' axes) the payload opens the locked entries of `UISelectScreen.MissionsState`
    and `StagesState` (0 locked, 1 open, 2 played), copied to the buttons when a select screen
    fades in. The stage select's time is 10 s (the second `ldc.r4 1.2` of
    `UISelectScreen.Update`, patched in its IL by a thread started at the first
    `mono_add_internal_call`: Mono used earlier crashes). The stage buttons never take a shot
    (the mission buttons, still behind them at the same places, take the 2D raycast of
    `UISelectButton.CheckEntry2D`): between the shell's 33 (stage select entered, plus 1 s)
    and 34 (chosen) a trigger pressed chooses the stage of its gun's third of the screen
    (left, middle, right): `GameManager.SelectedStage` set (the stage played at the time's end,
    and the click animation `UISelectScreen` waits for), `UIStageSelectInteract.PlayerClickN`
    called (`Object.FindObjectOfType`).

### 6.3h Konami e-Amusement PC (`crates/payload-konami`)

Konami's Windows XP e-Amusement cabinets on the AVS platform (`libavs-win32.dll`: file systems,
threads, properties). Nobiteke! Byon Byon Daisakusen (2008, game code H24, OpenGL, two
positional guns) starts as `E:\byonbyon\bin\byy.exe D:\byonbyon\ F:\byonbyon\` (game data, then
the writable `dev/`: `nvram`, `raw`); the profile passes the dump root seen from `bin/` (`..\`)
for both. System `konami`, payload `wal_konami.dll` installed as `libacio.dll`, Konami's ACIO
serial bus driver, which gs-system / gamemode / testmode import (cdecl, the open-source spice2x
emulates the same devices).

- **Bus (`acio.rs`).** `ac_io_begin` succeeds, `ac_io_is_active2` reports the node enumeration
  done (status 6), every device present (the game probes 1, the ICCA card reader, and 5, the
  HBHI board), versions zeros.
- **HBHI board (`hbhi.rs`).** `ac_io_hbhi_get_control_status_buffer` fills the 0x40-byte status:
  the 15-byte packet at +4 and what libacio derives from it: +0x14 eight 10-bit analog channels
  (left-aligned; channels 0-3 from packet bytes 0-7, high byte then the next byte's top 2 bits;
  4-7 from bytes 10-13, low bits in byte 9), +0x24/+0x25 the 6-bit coin counters of slots 1/2
  (packet bytes 5/7), +0x28 the packet count, +0x38 the packet time (unchanged for 20 s: an I/O
  error). Switches (test menu INPUT CHECK): byte 1 0x20 test, 0x10 service, 0x04 / 0x02 coin mech
  1 / 2; byte 8 0x01 / 0x02 start 1 / 2; byte 3 0x02 / 0x01 the guns' triggers, 0x20 a further
  switch. Guns (CONTROLLER CHECK): controller 1 x/y/z on channels 0-2, controller 2 on 3-5; x/y
  the aim (y's minimum is the screen's bottom), z the trigger pull (0..100). The pointer is scaled
  onto the default calibration ranges (`gs_setting::ANALOGVOL`, 0x10001190: gun 1 x
  0x4800-0xe800, y 0x0a00-0x6e00, z 0x1800-0x4800; gun 2 x 0x2000-0xc000, y 0x2600-0x8a00, z
  0x5800-0x8800): aimed without `calib.xml`, and a test menu calibration with the pointer keeps
  it. Security plugs: the software plug check (`GLH24JAA`) and the system plug answer found
  (0x12), the ids `0140` + 16 hex digits.
- **Card reader (`icca.rs`).** A slot reader: the `card` control inserts / ejects a card
  (`WAL_KONAMI_CARD_ID`, 8 bytes); `req_uid_isfinished` 9 with a card, 0xb without.
- **Network (`net.rs`).** gs-system sets the cabinet's address (192.168.1.17) with iphlpapi's
  undocumented `SetAdapterIpAddress` (5 arguments, stdcall), looked up with `GetProcAddress`: Wine's
  stub aborts the process. Answered done from gs-system's `GetProcAddress`. The boot waits 10 s
  for a DHCP lease before that (the host's adapter has DHCP on).
- **e-Amusement offline (`eamuse.rs`).** bootmode.dll's boot runs 20 steps (I/O board, software
  security, factory settings, card unit, network, system security, e-Amusement connection, ...).
  The e-AMUSEMENT CONNECTION CHECK (step 13) waits for gs_network's board state to leave
  "connecting" (-3) while the test menu's e-Amusement option (`[settings+0xac]`, factory 1) is
  on: forever without Konami's servers. Its offline branch is taken (`jne` at bootmode +0x231b
  NOPed once the DLL is loaded): the game runs in local mode, its attract says so. On a fresh
  `dev/nvram` (no `testmode.xml`) step 17 shows the backup-initialized notice, which waits for
  TEST: the test menu opens, GAME MODE leaves it, and the settings are saved.
- **Screen (`screen.rs`).** gs-system's screen settings (`/config.xml` `/config/screen/`: frame
  the window, mon the monitor, draw the picture, draw_f) default to 1280x720 (0x1000205f): the
  game drew a 1280x720 picture in the window's corner. Their default becomes the screen size: the
  game renders its layout scaled to it (sharp, any resolution; the guns' coordinates scale alike).
  ek-lib's window (`CreateWindowExA`, `SetWindowLongA` styles) is made a borderless popup.
- **Debugging.** `WAL_KONAMI_AVS_LOG=1` puts the AVS log in the payload log: byy.exe boots AVS
  with `/config/log/level` 0 and a writer dropping every line; the level is made 4 and its
  `avs_boot` import passes ours. `WAL_DUMP_THREADS_AT=<s>,...` (payload-common) dumps every
  thread's stack and samples where they run: it found the boot waiting in bootmode.

#### Gashaaaan Refill! (IG2)

Gashaaaan Refill! (2009, game code IG2, Direct3D 9) is another kind of Konami PC: up to four
players throw real balls at two 640x480 screens and a camera board sees where they hit. The dump
is the cabinet's D: drive; `IG2/exec_root/gasya.exe` runs from its directory. No ACIO: the game
loads its own `ig2ACLib.dll` (`LoadLibraryA` + `GetProcAddress` of 53 functions), which boots AVS
and drives two serial boards, and reaches the BM-System (credits, e-Amusement) through
`libbms.dll`, a client of the cabinet's `bms_IG2.exe` service (`\\.\pipe\bmssvc`). The
profile installs the payload as `libbms.dll` (`payload_install`).

- **Two screens.** `setting.tbl` asks `adapterNum = 2` (one swap chain per monitor) and crashed
  on the missing second one; with `windowed = 1` (the profile's copy) the game draws its
  1280x480 picture, both screens side by side, into one back buffer.
- **In-memory patches only.** gasya.exe's CRC is checked at boot
  (`data/system/ig2system1.crc`, SYSTEM DATA CHECK ERROR 5-1550-0000 otherwise); the patches
  check the code they replace.
- **ig2ACLib (`ig2.rs`).** Its internal objects (`CIg2ACLibIOIob`, the I/O board;
  `CIg2ACLibIOBallio`, the camera board) have a no-hardware mode, their boot's argument 1 (boot
  done, security plug checks passed, nothing read): forced (rva 0x3500 and 0x2570). The master
  volume setup through the winmm mixer (SPEAKER SETTING 5-1570-0186 under Wine) returns done
  (rva 0xfd60). `GetProcAddress` gives the payload's functions for the inputs:
  `ig2ACLibIOGetButton` (24 bytes: 9 TEST, 10 SERVICE, 11 coin mech, 12-15 the start buttons of
  players 1-4), `ig2ACLibIOCoinGetIncrease`, `ig2ACLibIOGetBallPosSensorPosNum` / `Pos` (hits as
  int16 x, y in the 1280x480 picture, the size the game gives `ig2ACLibScreenSetWidth/Height`;
  the test menu's CAMERA CHECK draws them). A player's pointer and throw button make a hit, one
  per press, another every 150 ms while held.
- **Boot warnings.** gasya warns CLOCK 5-2551-0005 and ADJUST SCREEN 5-2551-0006 until the
  operator sets the clock and the picture position in the test menu (settings flags at
  0x6add80 / 0x6add81): both checks skipped (rva 0x2d4fc, 0x2d52c).
- **Save drives.** Settings, stage tables and rankings go to E:/ and F:/ (created from
  `data/system/default_save_root`), ig2ACLib's bookkeeping to D:/E:/F: `BOOKKEEPINGS`: the
  profile maps E: and F: to the dump's `E/` and `F/`. Without them a play crashed (division by
  the size of an empty stage list).
- **BM-System (`bms.rs`).** libbms's requests return 0 (accepted), their `_wait` 0 (done) or 1
  (failed): `bms_init_wait` done, the clock the PC's (ms since 1970), e-Amusement status 2 with
  no error ("operating in offline mode"), no rankings, server messages or keepalive. The credits
  are kept in the payload with the coin options the game sends (`bms_credit_update_option`, 13
  bytes: freeplay, start1-4 the credits each kind of start costs, player1-4 their slot, slot1-4
  coins per credit, `bms_IG2.exe`'s coin.xml layout): a game is start kind 1, 2 credits by
  default (`/coin/p<player>s<kind>a1`).
- **Crosshairs (`crosshair.rs`).** Nothing shows where a throw lands (the real balls did):
  `WAL_CROSSHAIR=1` draws each player's aim before `Present` (payload-common's d3d9
  overlay: alpha-blended quads, the game's states in a state block, its render target and depth
  buffer restored), a built-in shape (`WAL_CROSSHAIR_STYLE`) or the player's PNG
  (`WAL_CROSSHAIR_P1`..`_P4`), in the player's color, `WAL_CROSSHAIR_SIZE` % of
  the screen height. The module is payload-common's (`crosshair.rs`, options `WAL_CROSSHAIR_*`,
  formerly `WAL_KONAMI_CROSSHAIR_*`): the Type X touch screen pointer uses it too; an aim spanning
  the screen is placed in the picture when it is letterboxed (`WAL_D3D9_ASPECT`) or the game's
  desktop is fitted (`WAL_DESKTOP_SIZE`).

#### Castlevania: The Arcade (HCV)

Castlevania: The Arcade (2009, game code HCV, Direct3D 9): two players swing motion-sensing whips
at the screen, an IR camera follows them. `HCV.exe` loads its own `hcvACLib.dll`
(`LoadLibraryA` + `GetProcAddress`: I/O board, camera, bookkeeping, test menu items) and links
`libbms.dll` (the BM-System client, as Gashaaaan Refill!): the profile installs the payload as
`libbms.dll` (`hcv.rs`, its BM-System side is `bms.rs`).

- **No-hardware mode.** The dump's `setting.csv` has the debug switches `emulateIO` and
  `emulateSensor` TRUE: the game boots hcvACLib without hardware (`hcvACLibBoot(1)`), but reads
  no buttons (the I/O update's emulateIO branch clears them), no coins (the coin thread waits
  for a debug counter) and no whip (the emulated sensor only shifts the history). Three
  patches: the button read (`je` -> `jmp` at 0x483978) and the coin read (0x482e66) taken again,
  answered through `GetProcAddress` (`hcvACLibIOGetButton`, `hcvACLibIOCoinGetIncrease`,
  `CoinConsume`); the emulated sensor's call (0x483965) points at the payload, which writes each
  player's current sample after the history shift.
- **Secret character.** `setting.csv`'s `useSecretChara` (FALSE in the dump) opens the Little
  Witch on the CHARACTER SELECT: its read (0x4059b7, the bool reader 0x64a6f0 into the settings
  +0xd0) is replaced with TRUE.
- **Buttons** (`hcvACLibIOGetButton`, 30 bytes; the game's bits): 11 SERVICE 0x1, 12 TEST 0x2,
  14/15 the players' START 0x8/0x10, 16/17 the whips' red buttons 0x80/0x100 (next
  sub-weapon), 18/19 their yellow buttons 0x20/0x40 (menus: point and press; in game: throw the
  sub-weapon at the whip's position). Bytes 10 (0x200) and 13 (0x4) are unknown.
- **Whip samples** (I/O object 0x7280e8 + 0xb8, player 2 + 0x4e14, 0x18 bytes, 30 kept): x, y
  (f32, the 1920x1080 picture), speed, camera x, y (i32), on screen, seen. The game reads only
  the current x, y (0x7281a0): `GAMEPLAY` (30 updates per second) follows it with a
  spring-damped cursor per player (stiffness 350, damping 25, at +0xc44 / +0xc68), whose
  position the whip (`GAMEPLAYERWHIP`, 0x44d0d0) keeps 5 of. The whip cracks when in those
  5 a 2-update move exceeds 300 pixels and the stroke from 4 updates ago to 1 ago crosses the
  whole screen, from beyond one edge to beyond the opposite one (x < 0 and x > width, or the
  same in y): it hits along that line. A short slash does nothing. The payload's swing: the
  target 0.55 screen heights (widths) beyond the top for 2 updates, then beyond the bottom for 3 (or
  up), at the aim's x: a vertical stroke (0.5 is the least that cracks from any aim; each
  swing alternates direction); the aim itself is kept on the screen, so moving
  the gun fast never cracks the whip. Found with hardware read watchpoints on the samples.
- **Controls.** `WAL_KONAMI_WHIP_SHOT=0` (GUI option, default 1): classic movement, with the
  attack control held, a drag longer than 5% of the screen swings the whip in its direction
  (a stroke at the drag's angle through the pointer), the drag goes on from there. The raw pointer can never crack it: its stroke's
  ends must be beyond the screen's edges (the spring doesn't overshoot that far).
  `attack` (the gun's trigger) swings the whip, or presses the yellow button
  after `switch` (toggles the trigger, per player); held, it repeats every 12 updates.
  `subweapon` (yellow) and `select` (red) are the cabinet's own buttons.
- **Unlimited sub-weapons** (`WAL_KONAMI_UNLIMITED_SUBWEAPON=1`, default on): the throw's
  hearts check (`jl` at 0x444a9c) and payment (`sub [status+0x98], cost` at 0x444eb4) removed;
  the hearts stay full (the number under the sub-weapon icon is the throws they allow).
- **Open:** the attract demo movie (`movie/playDemo.wmv`, WMV3, DirectShow into the game's own
  renderer) stays black: winedmo decodes it, quartz logs `get_output_samples Failed to get
  sample for source 0, hr 0x80040211`.

#### Action Deka (GDK)

Action Deka (2008, game code GDK, Direct3D 9, 1024x768, Japanese): two players act out a cop
story holding a motion controller in each hand (punch, shoot, throw, drive). `deka.exe` loads
`libacio.dll` (the payload: the GDKI controllers, devices 7-10, and the card reader, whose
device 2 holds the system plug), links `libbms.dll` (pointed at the payload's BM-System, as
Otomedius), and drives the rest itself: a Cypress EZ-USB I/O board and a 3D sensor (`deka.rs`).

- **EZ-USB board** (CyUSB driver, IOCTL 0x220020/0x220024: switches, coin counter, lamps,
  security, SRAM, the tactile transducers): deka.exe links Konami's EZ-USB library; its flat
  `usb*` functions (0x4829f0-0x482d30, cdecl, 0 done, 0x60 busy, -33 failed; boot error
  5-1502-0967 = 1000 + -33, open failed) are pointed at the payload. Switches (active high):
  TEST 0x8000, SERVICE 0x4000, P1 START 0x800, P2 START 0x400; coins: the board's 16-bit
  counter. The "USB SOUND" is the controllers' tactile effects (`data/tacsound/*.tac`
  uploaded to the board, played per controller): silent.
- **3D sensor** (an ultrasonic hand tracker on COM1, 38400 8N1: commands 0x03, the frequency id
  0xb0-0xb3, 0x0c, then 0x06 / 0x07 polls answered by 10-byte packets, 8 data bytes, 0x75 and
  the complement of their sum): not started, the profile passes the game's own `-no3d` (the
  boot list shows 3D SENSOR BAD). The boot's settings checks then stop on the clock (setting
  0x1d, 5-2503-0000) and the sensor's calibration (setting 0x1c): both `jne` (set) become
  `jmp` (0x4c1670, 0x4c16b8).
- **The hands**: the game's debug input, DebugGameIO (`*0x713084`, keyboard and mouse on the
  developers' PCs), overrides the controller API: its per-frame update (vtable, 0x4cff70) sets
  each controller's motion code (+0x2c, the previous frame's at +0x3c, +0x50 enabled), its
  methods answer the aim (0x4d0160: 1024x768, y down) and the trigger (held 0x4d00f0, pressed
  0x4d00c0). Replaced by the payload for both players from their guns: the right hand aims at
  the pointer and holds the trigger; the left hand reports no aim (0, 0: used, the game asks
  "USE RIGHT"). Motion codes (the game's names): 0x10 GUARD, 0x12 / 0x14 ST_UP_HARD /
  ST_DOWN_HARD (a punch, alternating hands, high or low with the aim), 0x19 HOLD then 0x1b
  THROW on release, 0x1c SPECIAL (both hands). Reload: the aim off the screen (the game's
  on-screen test, 0x4d3330) while the button is held.
- **Steering**: the angle of the line between the player's hands (radians, the engine's
  0x4d3230 has no debug override): pointed at the payload, the d-pad turns it toward ±1.2 at
  2.4 rad/s (beyond ±1.05 the game takes a hard turn), back to 0 on release. Driving is in
  stage 3 (the military base).
- **Controls** (default map): b1 trigger + punch, b2 guard + reload (right click), b3 throw,
  b4 special, left / right steering.
- **Stage 4** (IPO) locked until 1-3 are cleared: `WAL_KONAMI_UNLOCK_FINAL=1` (GUI option,
  default on) clears the select's lock flag (`sete cl` -> `mov cl, 0` at 0x4b76ff).
- Text in Shift-JIS: `WAL_ANSI_CODEPAGE` / `WAL_FONT_CODEPAGE` 932.

#### Hyper Sports 2011 Remake (KC2)

Hyper Sports 2011 Remake (Konami China, 2011, game code KC2, Direct3D 9, 1024x768, Chinese):
ten events (100 m, 110 m hurdles, long jump, javelin, boxing, shooting, vault, weightlifting,
table tennis, fencing) for one or two players, each with three buttons (blue, green, red, left
to right) and no stick. `KC2\AMSports.exe` runs on Konami's `gf.dll` framework (window,
Direct3D, DirectInput, sound, HTTP, the cabinet's boards) and imports no I/O library the
payload could replace: the profile starts it through wal-loader (`payload_loader`, the payload
installed as `python4.dll`), the common hooks go to gf.dll (`iat::set_game_module`: the window,
the Direct3D device and DirectInput are its), and the executable's gf.dll imports are answered
(`hypersports.rs`).

- **Python 4 I/O board** (USB, `GfPython4`, through gf.dll's `GfAcio`): `init` (the board
  thread) is not started; `getState` 2 (ready; 3 busy, 4-5 errors), `getSecurityPlugStart` /
  `setOutputStart` / `setCoinBlockersStart` accepted (a command id), `getSecurity` the two
  plugs (0x28 bytes each, 8-byte id + 32 bytes; the game keeps 20 characters of each as a
  string: plug 0 `KC2:C:A:A`), `getCoinStock` / `consumeCoinStock` the coins (slot 0: the game
  combines the slots). The LED controller (`GfLedController`, the board's serial channel 2):
  ready (state 2), 2 nodes, outputs accepted.
- **Switches**: the game's two `GfuVirtualInput`s (one per player, 16 buttons, table at
  0x5552f8) assign each virtual button to input device 2, the board's (gf.dll's extension
  device, fed by the board thread through `GfInput::pushExtensionInputData(time, type, index,
  value)`), and to the keyboard (device 0, the developers' keys). Board buttons: P1 5 / 6 / 7
  and P2 15 / 16 / 17 (blue, green, red: virtual buttons 2, 1, 0), 20 test, 21 service (virtual
  3, 4), 23 the coin switch (the I/O check's COIN MECH); keys Z / X / C, numpad 1 / 2 / 3, T, S.
  The payload's switch thread (started by `GfPython4::init`) pushes each switch change from
  the virtual sticks, as the board thread does: gf.dll's own pressed / released / repeat
  logic follows. The fake DirectInput (`WAL_DINPUT_DISABLE=1`) has a keyboard without a key
  pressed (gf.dll's input start throws without a keyboard device): the developers' keys, and
  the debug ones the game reads directly (WASD free camera, V...), are never pressed.
- **License check** (error 5-1505-0000 SECURITY ERROR): the game reads `hid.bin` from the
  cabinet's D:, E: or F: drive, decrypts it (RSA, then Blowfish CBC) and compares it with the
  PC's hardware id, at boot (a task, 0x45b0f0) and from a thread while running (0x45f190).
  The dump has no `hid.bin`: both return 1 ("security OK!", `mov eax, 1; ret`).
- **Clock check** (5-2503-0000 "the clock is un-setting up", setting 0x20 set by the test
  menu's CLOCK): the boot's `jne` (set) becomes `jmp` (0x45d35e): the PC's clock is the host's.
- The play log goes to `E:\SPORTS_OPTION\log` (else F:): the profile maps E: to the dump's
  `E` folder. The internet ranking (`hypersports.k573.com`) is not emulated.
- **Controls** (default map): b1 blue (left in the menus), b2 green (OK, start), b3 red
  (right).

#### Silent Hill: The Arcade (GHL)

Silent Hill: The Arcade (2007, game code GHL, Direct3D 9, 640x480): two players with light guns.
`KSHG.exe` links `libbms.dll` (the BM-System client, as Gashaaaan Refill!) and `shaiolib.dll`,
the cabinet's I/O library (button board, the two gun boards, the security plug and card readers
on serial ports): the profile installs the payload as `libbms.dll` (`shg.rs`, its BM-System side
is `bms.rs`), which puts a jump to itself at the entry of each shaiolib function. They are cdecl
and return -1 done (true), 0 failed (false).

- **Buttons** (`shaiolib_BUTTON_status`, 9 bytes, 0x80 held, 0x01 changed since the last read):
  TEST, SERVICE, the coin mechanism, P1 START, P2 START, P1 OPTION L, P1 OPTION R, P2 OPTION L,
  P2 OPTION R (the game's bits 0x1, 0x2, 0x4, 0x8, 0x10, 0x40, 0x80, 0x200, 0x400; the guns'
  triggers are 0x20 / 0x100). The option buttons are read by the game (each player's input
  record bits 1 and 2) besides the test menu's INPUT CHECK.
- **Guns** (`shaiolib_GUN_status`, per gun 16 bytes): x, y (i32, the 640x480 screen), a shot since
  the last read, off the screen. A shot is the trigger's press (and held) bit for that frame:
  one per pull; off the screen, the shot reloads (`offscreen`, the pointer out of the window).
  The game's 5-point calibration (test menu, `Data/TestDat/gun.1`) is skipped: the calibrated
  branch of the gun read (`jne` at 0x4d1303) is removed, the position is the screen's.
- **Coins**: `shaiolib_COIN_count` (coins inserted) then `COIN_consume`; the credits are the
  BM-System's (`bms_credit_coin_throw`). The dump's settings are FREE PLAY.
- **Security plug**: the boot asks `shaiolib_SECURE_check_no_error` for each region's plug id
  (`GNGHLJAA` Japan, `GNGHLAAA` Asia, `GKGHLEAA` Europe, `GKGHLUAA` USA, `GKGHLKAA` Korea,
  `GKGHLABA`): the one of `WAL_KONAMI_REGION` (default E) answers. The SYSINFO ids are hex
  strings (the game groups them by 4).
- **Speaker channel**: without `Data/TestDat/speaker.1` (the test menu's SOUND OPTIONS > SPEAKER
  CHANNEL: one byte, 0 2ch, 1 5.1ch, then its CRC-16 high byte first: CCITT from 0xffff, the
  game's table at 0x688330) the boot stops on 5-2551-0006 "A speaker channel is un-setting up".
  The payload writes it at each boot from `WAL_KONAMI_SPEAKERS` (`2`, default, or `5.1`).
- **Movies** (attract demo, story scenes): raw MPEG-2 video streams (`Data/Movie/*.vid`,
  `Data/eng/Movie/*.vid`, one sequence header at the start of each file) played through
  `RenderFile` into the game's own renderer filter, cued with `IMediaControl::StopWhenReady` then
  run at once. They stayed black with GE-Proton11-10: its quartz stopped the graph after the
  Run (StopWhenReady's deferred stop), winedmo's splitter restarted where it had read ahead
  instead of the file's start (no sequence header: "Invalid frame dimensions 0x0"), and its MPEG
  picture assembly resent a rejected picture for ever. Fixed in the runner (protonge branch
  `winedmo-mpeg-movie-restart`, patches 0099-0101; quartz.dll, winedmo.dll, winedmo.so). The
  dump's `clvsd.ax` (CyberLink decoder, its `FixSilentHillCodec.bat`) is not needed.

#### Gashaaaan (F24)

Gashaaaan (2006, game code F24, OpenGL) is the first game of the series (Gashaaaan Refill! is
its 2009 successor, another dump and profile). `bin/ballshooting.exe` runs `system.dll`, which
boots AVS (BALLS.INI: `/dev/nvram` on `F:\`, `/dev/raw` on `E:\`: the profile maps both) and two
serial boards through the game's own MSVC C++ libraries: `iob.dll` (I/O board) and
`ballio.dll` (camera board, "bs2"). The payload is installed as `bin/iob.dll` (`f24.rs`; its
exports under their MSVC names in `libacio.def`).

- **iob.** `iob_get_status` 3 (ready: 4 asks a firmware update, 5 a hardware error),
  `iob_check_plug` 1 (both plugs; 2 and the missing one otherwise), the ids `0140` + 16 hex
  digits (software, network), `0100` + 6 bytes (hardware). `iob_step` (every frame, the IOSTEP
  task) takes the buttons: `iob_f24_button(n)` 0-3 START of players 1-4, 4 TEST, 5 SERVICE, 6-7
  the coin mechs (the test menu's INPUT CHECK), `_trg` its press this step;
  `iob_f24_nr_coin(slot, &mask)` a 6-bit counter (mask 0x3f) the game counts the steps of. The
  ball supply motors (`ballout_*`, status request then read) report done, no error.
- **ballio.** A jump at each export's entry to the payload (the stage DLLs, loaded later,
  import them too): `ball_io_boot`, `_step`, `_point_get` (int16 x, y per hit, `size` bytes, the
  count returned; nothing while `ball_io_mode_set` is 0), `_enable` / `_disable`,
  `bs2_get_status` 2 (booted: the boot waits for it, <= 0 is a HARDWARE ERROR),
  `bs2_calibration_get_state` 1, `bs2_get_error_code` 0. The hits are in the scene's pixels
  (1248x468, `sfgl_set_screen_size`): a player's pointer and throw button, one per press,
  another every 150 ms while held; a throw outside the picture misses. ballio itself has a
  developer mode without the board (`ball_io_boot`'s second argument 0: mouse clicks as hits,
  `util.dll` `check_kbd_trg` / `mouse_util_get_point`), unused. The test menu's CAMERA CHECK
  shows STATE OK; its ENVIRONMENT CHECK and CALIBRATION still call the original bs2 functions.
- **Two screens as one (`f24_screen.rs`).** The cabinet has two 640x480 projectors side by
  side. The game draws its scene once, 1248x468, in the upper left of its 1280x480 window,
  copies the window to a texture and draws it back as two 640x480 halves (system.dll rva
  0x3f39, `fgl_draw_frame`), the left one 8 pixels to the right, the right one starting 16
  pixels before the left one's end (the projectors overlap) plus the test menu's screen
  offsets: a band shown twice in the middle. `sfgl_get_double_screen_mode` (util.dll) answers
  0 (the halves copied in place) and before fgl.dll's `SwapBuffers` the scene is blitted over
  the borderless screen-sized window (`WAL_WINDOW_POPUP`, `WAL_WINDOW_SIZE: screen`),
  stretched to it (the profile's default) or aspect kept (`WAL_KEEP_ASPECT_RATIO=1`, Batocera's
  KEEP ASPECT RATIO); the pointers are mapped onto that area. The test menu draws in the left 640x480.
- **Crosshairs.** `WAL_CROSSHAIR` as Gashaaaan Refill!'s, drawn after the scaling with
  the fixed-function pipeline (`crosshair::draw_gl`: the game's attributes, matrices, texture
  units and program saved around them).
- A fresh `F/` shows OPTION SETTINGS / BOOKKEEPING BACKUP DATA ERROR: TEST repairs them.
  AVS keeps the times of the `F:\` files in `F:\info.bin`, and takes a file of other times for
  a corrupted one: a SquashFS image keeps whole seconds only, so the times AVS reads are
  rounded down to the second (`f24.rs`, `libavs-win32.dll`'s `GetFileInformationByHandle` /
  `FindFirstFileA`); backup data repaired with it stays valid in an image. Backup data saved
  before (an image's: its times lost) is repaired at once: on the error screen (system.dll's
  boot check, state 6) `iob_f24_button_trg(TEST)` answers the press.
  The attract says local mode (e-Amusement offline), nothing patched for it.

#### Otomedius

Otomedius (2007, game code GGG, Direct3D 9, 1280x1024 fullscreen) imports three Konami
libraries: `libacio.dll` (the ACIO bus with the card reader and a PJEI board), `libbms.dll` (the
BM-System client) and `libtouchpanel.dll` (a serial touch screen). The payload is installed as
`libacio.dll`; its DllMain sees otomedius.exe and points the exe's libbms and libtouchpanel
imports at its own functions of the same names (`otomedius.rs`, walking its export table), so
one payload instance serves the game. The dump's `otomedius_edit.exe` is a community edit (save
paths moved off E:/F:, flags forced): the original exe is run, E: and F: mapped to the dump's
`E/` and `F/` (`nvmem\testmode.bin`, `bookkeep.bin`).

- **PJEI (`pjei.rs`).** The 40-byte status buffer: byte 4 start 0x80, up 0x40, down 0x20, left
  0x10, right 0x08, buttons A 0x04, B 0x02, C 0x01; byte 16 test 0x20, service 0x10, coin 0x04
  (the game's mask tables at 0x5c30a0 / 0x5c30e8; spice2x's Winning Eleven PJEI layout). Coins are
  a stock the game reads and consumes. Security plug `GEGGGJAA`: check status 0x14, missing check
  8. `ac_io_avs_boot` succeeds without AVS (only libacio used it).
- **Touch screen (`touchpanel.rs`).** `ac_touchpanel_new(1280, 1024)`; reads give x, y in that
  space and a touched dword. The touch is player 1's right stick (the profile's mouse or gun
  drives `rx`/`ry`, its button `b4`), mapped into the picture: the 5:4 picture is fitted in the
  screen with its aspect. `ac_touchpanel_check_wait_receive` is true while still waiting (the
  boot's diagnostic; spice2x's Winning Eleven answer is the opposite), the init screen waits for
  the panel's state 3.
- **Data check.** Boot step 0 reads `ChkSum.bin` (the data files and their hashes), missing from
  dumps (FILE BROKEN 5-1504-0000): without the file the step handler is replaced by "step 1" (rva
  0x2d492); a present file is still checked.
- **BM-System.** The older libbms: blocking credit calls (`coin_throw`, `get_status`,
  `confirm(player, kind)`, `consume(player, kind)`, `service`), `time_get_clock_blocking`; card
  management, matching, player data and the cabinets' TCP links fail (no network). A first boot
  initializes the backup files (BACKUP FILE ERROR 5-2502-0003, TEST: test menu, GAME MODE saves).
- **Text.** `WAL_ANSI_CODEPAGE=932`, `WAL_FONT_CODEPAGE=932` (Shift-JIS font names). The menus'
  news ticker stays garbled.

#### Winning Eleven 2008

WORLD SOCCER Winning Eleven ARCADE CHAMPIONSHIP 2008 (game code HCK, Direct3D 8, 1024x768
fullscreen): the dump is the cabinet's D: drive, `HCK/bin/game.exe` imports `libacio.dll` (PJEI
board, PJEC PS2 pad port, card reader), `libtouchpanel.dll` (`ac_touchpanel_new2`), AVS and
`libacweeq.dll` (speaker equalizer). The payload is installed as `libacio.dll`; DllMain sees
libtouchpanel's `ac_touchpanel_new2` loaded and points the touch panel imports at its own
(`winning_eleven.rs`). The dump's `D3D8.dll` is dgVoodoo (Direct3D 12 output): hidden, Wine's is
used. spice2x supports the later Winning Eleven 2012/2014 (KCK, NCK) with the same boards.

- **D: drive.** `D:/HCK/data`, `D:/HCK/save`, `D:\romcheck.bin`: payload-common's D: redirection
  to the dump root (`..\..` from the executable, `WAL_KONAMI_DDRIVE`), also on sound.dll, which
  opens its banks itself (`drive::redirect_module`; "failed not found AudioObjectContextData"
  otherwise), with `mmioOpenA` (the menu music and sounds: silent otherwise; `redirect_module`
  also redirects a module's `mmioOpen`). The attract movies (`D:/HCK/data/movie/demo_<n>.dat`,
  WMV) are a DirectShow graph's `RenderFile`: payload-common's `CoCreateInstance` hook redirects
  the drive's paths there too (it was only installed with `WAL_GAME_DRIVE`).
- **Security plug and devices.** The game tries four software plugs, `G[U|C]HCK[J|H][A|B]A`. The
  `U`/`A` ones are spec A, the Live Monitor PC (the shop's spectator screen, no controls), the
  `C`/`B` ones spec B, a player cabinet; the device check then needs the card reader and the pad
  port with spec B, neither with spec A (error 8 otherwise). Only `GCHCKJBA` is answered present
  (`pjei::set_software_plug`, status 0x12 for the others).
- **ROM check.** Boot checks every file of `romcheck.bin` (CRC32/MD5, function at rva 0x17b40):
  `libacio.dll` is the payload, passed (FILE BROKEN 5-1515-0000 otherwise); the others are
  still checked.
- **Network.** `ags_network` init reads the adapters with `GetAdaptersInfo` into a fixed 2 KB
  buffer (3 adapters): a PC with more got ERROR_BUFFER_OVERFLOW and the game quit at once (exit
  -1). The game's import returns those that fit, the ones with an address first (`net.rs`).
- **Sound.** `fck_set_eq` (libacweeq, the Realtek driver's equalizer through `RtEffect.dll`)
  fails without that driver: SOUND INIT ERROR 5-1511-0101. Answered done.
- **Network options.** e-AMUSEMENT and LIVE MONITOR CONNECT (test menu NETWORK OPTIONS, in the
  test-mode data `D:/HCK/save/weags_config_data.bin`, checksummed) are on by default: the boot
  stops on 5-2002-0000 (center server, SERVICE continues), then 5-2505-0000 (Live Monitor not
  found). After the data is loaded (rva 0x13400, the struct at 0xc83088: e-AMUSEMENT, then LIVE
  MONITOR CONNECT) both are set off unless `WAL_KONAMI_EAMUSEMENT=1` / `WAL_KONAMI_LIVE_MONITOR=1`
  (e-AMUSEMENT also kept with a services host, below): attract in local mode, free play by
  default.
- **e-Amusement server.** `WAL_KONAMI_EASRV=1` (the profile's default): the payload starts the
  fake server (crate `wal-easrv`, 127.0.0.1:33701) and the game boots online. game.exe builds
  its e-Amusement configuration itself (rva 0x715c0): `/ea3/network/services` is
  `services.<the PC's DNS domain>` (its `GetNetworkParams` domain, the shop's network), a host
  AVS posts to as `http://<host>/`; the payload's `property_node_create` import gives
  `127.0.0.1:33701` there (`WAL_KONAMI_SERVICES=<host[:port]>`: an external server's). The
  2008 library (libavs-win32.dll):
  - posts `POST /` with text XML (`<call model=..><services method="get"/>`): the server
    takes the module and method from the call. Its answers stay binary XML, encrypted;
  - reads an answer into the game's 4 KB `sz_xrpc_buf`: the full services list (23 items,
    1608 bytes of binary XML) fails ("read error by mem"): HCK gets its own modules only
    (cardmng, clientlog, facility, goalreplay, message, netconfig, package, pcbevent,
    pcbtracker, playerdata, posevent, ranking, sidmgr, system, takeover, local, keepalive) at
    the server's root;
  - `ea3_get_status` is 1 ("checking the network": notice 3, "e-AMUSEMENT PASS and services
    unavailable") until its `server` keepalive answers: with the services list's `keepalive`
    item it turns 3 (online) after about 10 s and the notice goes.
- **Its own modules** (`easrv/hck.rs`, the `ac_net_*` code of game.exe). Most answers are
  wrapped: the module node holds `data` strings, base64 chunks (≤ 1020 characters) of a
  document whose `/player` node has the fields (restore_recvdata, rva 0x95e20); the session
  and takeover answers are plain fields of the module node:
  - `netconfig.get` (`config_name`): `player/config_value`, base64 text. `SETTING` is the
    shop-to-shop match's settings (`ONLINE_MATCH_SETTING`, five `|`-separated numbers; "GET
    SETTING: FAILED" without), `OSHIRASE` (news), `TABOONAME` (banned names): empty.
  - `dbfunc_call` / `dbfunc_call64` (stored procedures: leagues, tournaments): `result`, base64
    text (the first reads it wrapped, the second in the module node): empty.
  - `ranking.getlist`: `player/result`, `record_num` 0.
  - `playerdata.login` / `logout`: `status` (`invalid` a failure), `comid` (the session id),
    `login` / `logout` s32. `takeover.load` (Winning Eleven 2006 and location test data):
    `flg_comp`, `flg_play_we06`... 13 s32, 0.
  - `playerdata.usergamedatadetail_send` / `_recv`: the player's records by key (`T1I01`,
    `T1S01`... 42), a CSV line each of the columns `vk,i1..i8,d1..d7,l1..l8,s1..s3` (`vk` the
    key) and maybe a `bin`. Sent as `d`: base64 of the text's length (u32) and the text in
    LZSS (Okumura's: 4 KB ring of zeros from 0xfee, flag bytes from the lowest bit, 1 a
    literal, 0 a 12-bit position and length - 3); read back (`_recv`: `vkeycsv` the keys,
    space-padded) as `player/record/d`: base64 of the plain text in the asked columns, or
    `<NODATA>`, `record_num` their count. Kept as `dev/nvram/easrv/<eaid>/HCK/<key>.kbin`
    beside game.exe (the run directory). A card's first login sends its new records after
    `bindmodel`; the next ones load them.
- **Cards.** The reader is the old slot one (`ac_io_icca_req_uid`), no keypad: the card's PIN
  is touched on the screen (ICCardPasswordCheck scene, rva 0x2c740 its start, 0x2c800 its
  end; 20 s). The payload touches its keypad buttons for the player's numpad (`kp0`..`kp9`)
  and, with a configured card (`WAL_KONAMI_CARD_PIN`), the PIN by itself 1.5 s after the
  screen opens (`touchpanel::set_auto_touch`). Then `authpass`, a new card's `bindmodel`, the
  data load, the e-AMUSEMENT PASS notice, ICCardSucceed; a new player names a team (stick,
  A/B) and picks an emblem.
- **In-match sound effects.** CRI ADX (in game.exe, its own DirectSound device) streams the
  commentary and the crowd from `src/wedat/root/*_sound.afs`; the other match effects are
  DirectMusic (`src/wedat/area/0/text/sound/internal` banks). The prefix's native DirectMusic
  (other games' tricks) fails with Wine's dsound (it asks dsound for a private interface): the
  profile uses Wine's. After the performance starts, rva 0x57d1a0 sets the audio path's reverb
  (a DMO effect, not in Wine) and turns the effects off when that fails: kept on. Wine's
  `InitAudio` creates the default audio path inactive, which deactivates the synthesizer's port
  (every note dropped, "Failed to update performance latency"): activated after the setup (rva
  0x57df30). Wine's performance still processes few of the game's messages.
- **Network notice.** "Operating in local mode: e-AMUSEMENT PASS and e-AMUSEMENT service not
  available" (notice 1 of the table at 0xc898c0, set by rva 0x28770, drawn by rva 0x28880 while
  its id is not 0) is the case offline: id 1 is set as 0.
- **Controls.** The player chooses the arcade stick or the home (PS2) controller by touching the
  screen (ControllerSelect scene, a button touched twice is taken); the touch hit test (rva
  0x46670, called at 0x467f6) answers the arcade panel, taken at once: the PJEI board, stick and buttons A-F
  (byte 4 A 0x04, B 0x02, C 0x01, byte 6 D 0x80, E 0x40, F 0x20). The touch panel is never
  touched (every virtual button is a pad button). The PJEC pad (72 bytes, analog controller 7,
  present 0x5a, buttons bytes 4-5, sticks 8-11) is answered from the same stick.
- **Text.** `WAL_ANSI_CODEPAGE=932`, `WAL_FONT_CODEPAGE=932`.
- **Debugging.** `WAL_KONAMI_GAME_LOG=1`: the game's log function (rva 0x30510) is the build's
  shared empty `return 0` (other empty functions land there with other arguments): it jumps to
  the payload, which logs a call whose first argument is a readable text format (a small printf,
  `%s` pointers checked with `VirtualQuery`). AVS's log comes through it too.

#### Winning Eleven 2012

WORLD SOCCER Winning Eleven ARCADE CHAMPIONSHIP 2012 (game code KCK, Direct3D 9, 1920x1080) is
an AVS game like Road Fighters 3D: the dump's `contents/modules/weac12_bootstrap_release.dll`
(the `.windowsloader`), run by `wal-avs-boot.exe` (installed beside it in `modules/`). The boot
moves up to `contents/` (`prop/`, `data/`, `dev/`) when `prop/` is there and not in
`modules/`; the DLLs load from the program's directory. Its AVS is 2.13 (numbered exports:
`XC058ba5...`, ea3 `XEb552d5...`, spice2x's table for 2.13; chosen when `avs_boot` is missing),
its heaps 30 MB (`WAL_KONAMI_AVS_HEAP_MB`). The payload is its `libacio.dll` (`we2012.rs`).

- **Region.** The cabinet runs the game from `D:\KCK-00<n>-<version>\contents`; the game looks
  for `KCK-001` (Japan), `KCK-002` (Asia), `KCK-003` (China) in its current directory (rva
  0xedfef0) and picks with it the language data (`data/convert/ac/j`, `english` or `ctrad`,
  `csimpl`), the attract movies, the touch screen, the LCD monitor. From another directory no
  movie is picked: the first one after the attract's title is a null name (the crash after the
  attract with spice2x, which runs it from `C:\game\contents`). The licence check compares it
  with the soft id code's destination (`J` 2, `A` 1, `C` 0; SECURITY ERROR 5-1512-0006 when they
  differ). `WAL_KONAMI_DEST` sets both: wal-avs-boot gives that destination (in place of the
  dump's `/ea3/soft/dest`), the payload answers the check for its code. This dump is the
  English one (`english` data, `j` renamed `j-old`): `A`.
- **Touch screen.** Player 1's right stick (the profile's mouse or gun) and button 7. Asia and
  China: the serial panel of `libtouchpanel.dll` (`ac_touchpanel_new2(640, 480)`), its imports
  answered, over the whole picture. Japan: a USB touch monitor (an Elo, a mouse for Windows):
  the boot looks for its device among the PC's (rva 0xedb1a0, TOUCH PANEL ERROR 5-1513-0000:
  answered present), the game reads `GetCursorPos` (hooked) and its window's left button
  messages (byte 1 of its key table, written by the payload); the PC's mouse messages are not
  dispatched. The controller and mode choices are touch buttons; untouched, their timers pick
  the arcade stick and the COM match. The controller choice (AcSceneControllerTypeSelect_2012,
  vtable rva 0x14d90ac, slot 5 once a frame) is taken for the player: while it is on screen the
  payload touches the arcade controller's button on the serial panel (Asia, China; the Japan
  USB touch is not driven).
- **LCD monitor (Japan).** COM1: `0<command> <value>\r\n` (`MODEL?`, `BRI`, `CON`, `BL`, `CSM`,
  colors) echoed `9<command> <value>\r\n`, then `9OK \r\n` (spice2x's answer); LCD MONITOR ERROR
  5-1514-0000 without it.
- **Boards.** PJEI as Winning Eleven 2008's (stick, A-F, test, service, coin; coin slot noise
  flag never set), PJEC (the PS2 pad, the touch button left out), I36I (the PS3 pad port: no
  pad, a DualShock 3's USB descriptor, as spice2x). The security plug is the AVS environment's.
- **Offline.** e-Amusement local mode; its notice ("Operating in Local Mode", network notice
  id 1, drawn by rva 0xfe5a00 while the id is not 0) is not drawn (the other notices are); free
  play from the dump's
  `dev/nvram/coin.xml`. The online update fails each minute (`F:\KCK-000\update`), harmless.

- **e-Amusement** (`WAL_KONAMI_EASRV=1`, the profile's default; `WAL_KONAMI_SERVICES` an
  external server). The dump's network options (`dev/nvram/networkopt.xml`, the test menu's
  NETWORK OPTIONS) are all 0: "Operating in Local Mode", no card. With a server, their getter
  (rva 0xf03c70, a trampoline) returns them with the network on. The card's PIN screens
  (AcSceneIcCardConfirmPassword_2012 / RegistPassword_2012, vtable slot 5) shuffle their keypad
  (14 patterns, the scene's +0x234, the game's digit strings at rva 0x172b718): the configured
  PIN (`WAL_KONAMI_CARD_PIN`), else the numpad, is pressed through the keypad's own handlers
  (key press rva 0xfb35a0, esi scene / edi key; commit rva 0xfb3360). The server's `KCK`
  module (`easrv/kck.rs`): `userdata.login` (session, is_new), `load` (the player's data as
  saved, or a new player), `save` (kept in `dev/nvram/easrv/<refid>/KCK.kbin`), `takeover`
  (none), `userenv.get`. The game requires its answers' some 240 values and lists (each
  missing one: "the line is congested", the game ends): while the card's login runs
  (AcCardEntryLoadUserDataSeq_2012, vtable slot 8) and `userenv.get` is parsed (rva 0x10bd150,
  also after a game), the game's libavs `property_node_refer` reads a missing value as 0 (a
  date: the game's release) and `property_search` answers a missing group or list entry with
  the answer's `empty` group (the server's). The player list needs 32 entries (`player/num`).
  A new card: e-Amusement terms (touch YES), the team, a match. Not verified yet: the save at
  a game's end and its reload (user test pending).
- **Touch** (`touchpanel.rs`, screen calibration). The game calibrates its serial panel in
  screen pixels every frame (`ac_touchpanel_caribrate_set`: raw (128, 128) is screen (128, 128),
  raw (1792, 952) is screen (1792, 952), identity until the test menu's TOUCH PANEL CHECK
  calibrates): the panel's raw point is the pointer in screen pixels (`read_on_direct`), its
  point the raw one through that calibration (`read_on`); reading the calibration's size as the
  panel's (as before) put the touch 7% short toward the bottom right. The red touch pointer
  (`WAL_CROSSHAIR`, `crosshair.rs`, `right-stick` axes) skips lost devices: its state
  block kept the game's resources and every `Reset` failed (the game froze).

#### GTI Club: Supermini Festa!

GTI Club: Supermini Festa! (2009, game code HGT, Direct3D 9, 1360x768) runs `gti3.exe` from the
dump root (`gti3japkey.exe` is the Japanese build: plug `GQHGTJAA` instead of `GKHGTEAA`, the
only difference). It imports `libacio.dll` (the HBHI board: switches, coins, security plug; the
card reader) and loads a second libacio, `dllibacio.dll` (`LoadLibraryA` + `GetProcAddress`,
rva 0x403d0), for a second ACIO bus with the HGTH board: the motorized wheel, the pedals. The
payload is installed as `libacio.dll`; the exe's `LoadLibraryA("dllibacio.dll")` loads the
payload again (`gti_club.rs`): one instance for both buses. The dump's `dinput8.dll` (with
`SDL2.dll`, `MetroFramework.dll`) is a third-party force feedback plugin: hidden.

- **HBHI switches.** Packet byte 1: test 0x20, service 0x10, coin mech 0x04 (the coins are a
  stock: `ac_io_hbhi_current_coinstock` / `consume_coinstock`); byte 8 (the test menu's INPUT
  CHECK): 0x01-0x08 SELECT UP / DOWN / LEFT / RIGHT, 0x10 START, 0x20 ACTION, 0x40 / 0x80 the
  lever's SHIFT UP / SHIFT DOWN. The game's switch flags (0xa7e784, built at rva 0x41037) also
  hold the wheel and pedals past half way. Test menu: SELECT UP / DOWN move, START executes;
  INPUT CHECK exits with SHIFT UP + START.
- **HGTH (`hgth.rs`).** `ac_io_hgth_get_recvdata`: 32 bytes, +2 wheel, +4 accelerator, +6 brake
  (16 bits). The game maps them with its calibration (min 0x918c74, max 0x918c68, wheel center
  0x918c14; ANALOG CHECK shows them): the sticks are scaled onto the calibration it has, so no
  calibration is needed. `ac_io_hgth_set_senddata` gets the motor's 4 bytes (0x918cbc, built at
  rva 0x1475d0): byte 0 the torque -127..127 against the wheel's turn (self-centering; wheel
  right, torque negative), byte 1 a decaying vibration level 0..63 (crashes, hits): constant
  force and vibration outputs (`WAL_KONAMI_FFB` percent).
- **Calibration check.** Boot step 0x44ba90 wants the three calibrated flags of the test menu's
  CALIBRATION (ERROR 5-1550-0000 "PERFORM THE I/O CALIBRATION" otherwise): passed in memory
  (rva 0x4bad8). A fresh `CONF/NVRAM` shows 5-1514-0000 (backup initialized) once: TEST opens
  the test menu, GAME MODE saves.
- **Hidden content.** The test menu's GAME APPEARANCE OPTIONS takes a password that sets a
  content level (0x331d71c, saved in the backup, 0..3; the codes, 64-bit values rotated by 4
  bits at 0x692fcc: KXTY8YP2 1, QH84EVVA 2, GZ6LYJD5 3, the U.S. course, Money Run and 2 VS 2
  car football). The backup load (0x51c470) answers level 3, the saved backup's and the fresh
  one's.
- **Boot time.** The boot reads every drive's volume and free space (`GetLogicalDriveStringsA`):
  Wine's Z: (the host's `/`) took over 30 s. The game gets C: alone.
- **Rendering.** DXVK draws the test menu's black background and the HUD's dark panels white:
  wined3d (`dxvk: false`). The fullscreen 1360x768 device fails under Wine, and payload-common's
  windowed retry (the window resized to the screen after it was created) showed the back buffer
  small in the corner, its right side cut. The profile makes the device windowed from the start
  (`WAL_D3D9_WINDOWED_SIZE: 1360x768`) in a borderless screen-sized window
  (`WAL_WINDOW_POPUP`, `WAL_WINDOW_SIZE: screen`): the picture stretched to the screen.
- **Input filtering.** DirectInput (the PC keyboard) disabled; `GetKeyState` (Shift, a debug
  display) answers no key.

#### Contra: Evolution

Contra: Evolution (2011, game code KC1, Direct3D 9, 1920x1080 windowed) is `AMContra.exe` at the
dump root; this dump is the Chinese release (`KC1:C:A:A:2011011801`, GB2312 fonts: code page
936). It imports `libacio.dll`'s functions under their MSVC names (`?ac_io_begin@@YA_NEPBDPAHH@Z`,
cdecl): the payload exports those names too (`libacio.def`, linked by `build.rs`), but this build
never calls them. The cabinet reaches it in other ways, answered in `contra.rs`:

- **Controls: the DirectInput keyboard.** CButtonMan maps DIK codes to actions with a table of
  {DIK, action} pairs (0x55cea8-0x55cfd4): 0/1 start P1/P2, 2/3 left, 4/5 right, 6/7 down, 8/9
  up, 10/11 select (weapon), 12/13 shot, 14/15 jump, 16/17 a fourth button the INPUT CHECK does
  not show, 20 test, 21 service, 38-54 test menu navigation sharing P1's keys (W/S/Enter). The
  game sets up the system keyboard and mouse (`CreateDevice`, `SetDataFormat`, `EnumObjects`,
  `GetDeviceInfo`: a failure throws, boot error 0x81). The fake DirectInput (`WAL_DINPUT_DISABLE`)
  gets a system keyboard (`dinput::set_keyboard`): every key of each pressed action, read from
  the table; the mouse is answered, never moving.
- **Coins: the control panel on COM1** (115200 8N1). The game writes `0x90` (its start); the panel
  sends 2-byte events, `0xB0 0x0a` a coin of slot 1, `0xB0 0x09` slot 2 (code table 0x583d10,
  handled at 0x4c62c0). The INPUT CHECK's COIN MECH switch stays off; the credits count.
- **Clock.** The settings getter (0x463a50, `return settings[index]`) reports setting 0x36, the
  operator clock set, on: the game uses the PC clock (unset: boot error 5-2503 "The clock is
  un-setting up").
- **Fonts.** `GetCharABCWidthsA` with a double-byte character and `first == last`: Wine converts
  both bytes and writes two ABC structures, overwriting the game's stack (crash at 0x43506d, then
  0x43540a in the attract). `WAL_ANSI_CODEPAGE` answers the call per character with the wide
  function (code page 936).
- The USB HID I/O board fallback (VID 055c PID b3ab, SetupDi + HidD) finds no device: unused.
- The dump's `d3d9.dll` (DXVK) is hidden; `d3dx9_42` is a winetrick.

#### Road Fighters 3D

Road Fighters 3D (2010, game code JGT, Direct3D 9, 1920x1080, GTI Club's engine: its file cache
is still `FileCache_Gti3`) has no executable: the game is `jgt.dll` (exports `dll_entry_init`,
`dll_entry_main`), which the cabinet's launcher runs. The dump's `.windowsloader` names the DLL;
the konami system's `dll_host`, `wal-avs-boot.exe` (`crates/loader/src/avs_boot.rs`), is
installed beside it and started as `wal-avs-boot.exe jgt.dll`. It follows the launcher's steps
(spice2x's `avs/core.cpp` and `avs/ea3.cpp` are the reference):

1. `kbt.dll` and `kld.dll` loaded when present: jgt.dll finds kbt's `bt_get_ikey_status` with
   `GetModuleHandleA` (a null call otherwise). The dump's are spice2x's stubs.
2. `avs_boot` (`libavs-win32.dll`, the 7-argument AVS 2 legacy form, two 16 MB heaps) with
   `prop/avs-config.xml`, its `/sntp/ea_on` off and `/time/gmt_offset` the PC's.
3. `libavs-win32-ea3.dll`, then `jgt.dll` loaded (its `libacio.dll` import: the payload).
4. `prop/eamuse-config.xml` (`ea3-config.xml` when there is one): its `/ea3/soft` model, dest,
   spec, rev, ext give the AVS environment's `/env/profile/security_code` (`G*JGTJAA`),
   `soft_id_code` (`JGT:J:A:A:2010072003`), and the system, hardware, software, account ids.
5. `dll_entry_init("JGTJAA2010072003", prop/app-config.xml's /param)`, `ea3_boot(/ea3)`
   (offline: `5-2002-0000 EA3_BOOT_CODE_SERVICES_ERROR`, the game runs in local mode), then
   `dll_entry_main()`.

`WAL_KONAMI_AVS_LOG=1` writes the AVS log to `avs.log` in the run directory. The payload's
hooks go to the game DLL: `wal_payload_common::iat::set_game_module(jgt.dll)` before the common
payload starts (its import hooks, `WAL_PATCHES`, the code page fix use the game module).

- **HBHI switches** (`rf3d.rs`). Packet byte 1: test 0x20, service 0x10, coin mech 0x04; byte 8:
  VIEW 0x04, 2D/3D 0x08, the shift lever's switches up 0x10, down 0x20, left 0x40, right 0x80
  (an H pattern: 1 up-left, 2 down-left, 3 up, 4 down, 5 up-right, 6 down-right). `gear_up` /
  `gear_down` step a sequential gear through it. No START: the accelerator starts and confirms,
  the wheel selects. Test menu: SHIFT UP / DOWN (the lever) move, VIEW executes.
- **HGTH** (`hgth.rs`). jgt.dll loads `libacioEx.dll` (`LoadLibraryA` + a `GetProcAddress`
  table of the generic, HBHI, HGTH and HDXS functions, every one needed): the payload again.
  Wheel and pedals at full range (0..0xffff). Motor: bytes 0-1 a 12-bit torque centered on
  0x800, 0 the motor off (full right 0x8f8, full left 0x708 at low speed): the constant force
  against it, full scale 0x7ff (`WAL_KONAMI_FFB` percent). Bytes 2-3 (10 bits, not following
  the wheel) unused.
- **Card reader.** The workflow API (`ac_io_icca_workflow`, `ac_io_icca_get_status`, 24 bytes:
  state, sensors, id; `ac_io_icca_get_uid_felica`): the `card` control presents the card.
- **Rendering.** DXVK draws the race countdown's digits as black blocks: wined3d.
- **Input filtering.** DirectInput disabled, `GetKeyState` no key, `GetLogicalDriveStringsA`
  C: alone (as GTI Club).

#### Thrill Drive 4: Crazy Streets

Thrill Drive 4: Crazy Streets (2007, game code F04, `F04:E:A:A:20070330` export build, Direct3D
9, 640x480) is `td4/td4.exe` (`td4_go.exe` is a patched copy, unused). It imports `libacio.dll`
(the PJEI board: switches, coins, the wheel's and pedals' potentiometers, security plug
`GKF04EAA`; the card reader) and loads `libtd4io.dll` (`LoadLibraryA` + `GetProcAddress` of 27
functions, rva 0x48cd0) for a second ACIO bus: the D44H board (the wheel's motor) and the D44S
board (the seat, SEATBELT on the boot screen). The payload is installed as `libacio.dll`; the
`libtd4io.dll` load gets it again (`td4.rs`). The dump's `libacio.dll` and `libtd4io.dll` are
third-party stubs, and its `TD4.ini` (`[IO] HANDLE=KEYBOAD`, a development mode reading the PC
keyboard) is hidden.

- **PJEI switches.** Byte 4: START 0x04, the shift lever's UP 0x20 / DOWN 0x40, VIEW 0x80; byte
  16: test 0x20, service 0x10, coin mech 0x04 (the game's switch flags, rva 0x4ac1b). Test menu:
  LEVER UP / DOWN select, START executes; INPUT CHECK exits with LEVER UP + START.
- **Wheel and pedals** at +8 / +10 / +12 of the PJEI status (u16): the game maps them with its
  calibration (min 0x7e3974, max 0x7e39b4, wheel center 0x7e39a8): the sticks are scaled onto it.
  The wheel's potentiometer reads high on the left (default min 0xff40 = left, center 0x7a40,
  max 0 = right): left goes to the calibration's higher end, right to its lower one. The test
  menu's CALIBRATION shows the wheel with a neutral calibration (min 0, center 0x8000, max
  0xffff): following its min / max there showed the wheel inverted.
- **Wheel kind.** td4.ini's `HANDLE` (KONAMI, HAPP, KEYBOAD), else the test menu's setting, else
  the cabinet default, HAPP for this build (a Happ wheel without motor, BOARD2 "NO DEVICE"):
  rva 0x48460 always answers KONAMI, the D44H motor board.
- **D44H motor** (`ac_io_d44h_set_senddata`, 4 bytes, GTI Club's HGTH layout): byte 0 the torque
  -127..127 (in a race +-80 against the wheel's turn: wheel right, torque negative), byte 1 bits
  0-5 a vibration level (crashes), byte 3 0..254 from the speed: the constant force and the
  vibration (`WAL_KONAMI_FFB` percent). `ac_io_d44h_directreq_sendandrecv` takes one argument
  (called every frame).
- **Boot CALIBRATION** (rva 0x49b30, line 7): the motor turns the wheel to each end stop (torque
  ramps to -127 / +127) and reads the potentiometer there, at least 50000 apart (ERROR
  otherwise); the result is the wheel's calibration. While it runs (step 0x7e3b0c 1-5) the
  emulated wheel follows the motor (negative torque: 0xffc0, positive: 0x0040) and no force
  feedback is sent. About 45 s, as on the cabinet.
- **D44S seat** absent: its requests fail, the boot shows SEATBELT OK ( NO DEVICE ).
- **DATA CHECK** sums every file of `data/td4check.bin` (32-bit word sums; libacio.dll and
  libtd4io.dll among them, so BAD with the payload) at a pace of tens of minutes for the 1 GB
  `td4pack.dat`: skipped as HOLD LEVER UP + START does (rva 0xd8a47).
- **Operator settings.** A fresh `CONF/NVRAM` stops at PLEASE SET THE CLOCK (flag 0x98f64c,
  getter rva 0x108640) and PLEASE CALIBRATION (steering, accelerator, brake flags 0x98f59c-e,
  getter rva 0x108610): both reported set (the PC clock; the sticks follow the calibration the
  game has).
- **Rendering.** The game draws 640x480 whatever its window: `WAL_D3D9_WINDOWED_SIZE: 640x480`
  in a borderless screen-sized window. Its window (the DirectX sample framework's) has a menu
  bar (File: Go/stop, Single step, Change device, Exit): `WAL_WINDOW_POPUP` removes top-level
  windows' menu bars (at creation and the game's `SetMenu`).
- **Input filtering.** DirectInput disabled (td4.ini's keyboard mode), `GetLogicalDriveStringsA`
  C: alone.

#### Wartran Troopers

Wartran Troopers (2005, game code D00, Direct3D 8, two 640x480 monitors, four guns) is
`D00/game/game.exe`; it imports no Konami I/O library: its cabinet is two serial links and
`panicdialog.dll` (the fatal error box), which the payload replaces (`payload_install`; the
message goes to the payload log). `wartran.rs`, `two_screens.rs`.

- **I/O chain on COM2** (115200 8N1): the "pcio" hub and the boards behind it. Packets start
  with `AA`, their checksum is the sum of the bytes after the first. The boot syncs (`AA AA AA
  55`, `AA AA 00 00` echoed), counts the boards (`AA AA 00 01 01 ..` -> `AA AA 00 01 01 n sum`,
  4), reads each one's id and firmware version (`AA AA n 02 00`, 28 bytes: id big endian at
  +11, version at +16: equal to the dump's firmware file, else the game uploads it) and status
  (`AA AA n 03 00`, 13 bytes). Boards: 1-2 id 0x201 (`D00.bin`, players 1-2 and 3-4: setup
  commands only), 3 id 0x601 (`C22D_1-0-0.bin`), 4 the hub (0x10000,
  `pcio-20030929-v108.bin`). Then `AA 00 node cmd data sum` requests: the line echoes them,
  the board answers `AA 01 node cmd reply sum`. The reply's length is taken from the game's
  request queue (I/O context `[0x5843b8]`, 0x80c-byte entries at +0x60c, the one sent at
  `[+0x608] & 15`, reply length at +0x808). Command 0 (reset) answers `1 0` (done, no error:
  zeros kept the 0x601 board's boot waiting, IOB initialized check and wait).
- **Switches.** Hub command 0x28 (66 bytes: 2, then the switch bytes): byte 0 START (P1 0x80,
  P2 0x20, P3 0x10, P4 0x08) and SERVICE 0x40, byte 2 TRIGGER (same bits), byte 1 TEST 0x02
  and the coin mech 0x01, bytes 4-5 the coin counter (big endian, the game counts its steps).
  Board 3's command 0x49 (17 bytes: 1, then data): bytes 12-14 OPTION, SHOULDER, SENSE of the
  four guns (bit 3 - player, active low); bytes 0-11 counters shown in a debug screen, 0. The
  test menu opens on TEST's press (an edge) during the attract, P1/P2 trigger move, P1 start
  executes; INPUT CHECK shows the four players.
- **Security plugs.** Hub commands 0x40 / 0x41 select the system / game plug, 0x48 reads its
  64 bytes: the game plug holds the region at bytes 3.. (11 known: `GND00JA`, `GKD00UA`,
  `GKD00EA`...; else SECURITY FAILED 2-1004-0000). `WAL_KONAMI_PLUG` (default `GKD00UA`, US
  English).
- **Gun boards on COM1** (19200 8N1, two units of two guns; silent: GUN BOARD INITIALIZE
  ERROR 2-1003-0006). A request's first byte is the unit | command << 2, written byte by byte
  (buffered to the request length the game set, `0x1a2f20c`); a reply (`0x1a2f210` bytes)
  ends with the complement of its other bytes' sum. Version (command 1): 1. Poll (command 2,
  7 bytes): both guns' raw x, y, their off-screen bits, 0x75 at byte 5. The game's gun read
  (rva 0xb2c00, `gun, &x, &y, &offscreen, &raw_x, &raw_y`) puts the raw bytes through the
  cabinet calibration and smoothing to 0..1 over both screens: replaced by the pointer, mapped
  to the picture's area in the window (off screen outside it, or with the `offscreen` control:
  the guns reload shooting off screen).
- **Two screens** (`two_screens.rs`, shared with Lethal Enforcers 3). `WARTRAN.INI` (absent) `NR_SCREEN` defaults to 2:
  with `GetAdapterCount` >= 2 the game creates one full-screen device per adapter in its own
  window (x 0 and 640), players 1-2 on the left screen, 3-4 on the right; with one adapter it
  plays on the left screen alone. IDirect3D8 reports two adapters (adapter 1 answered by
  adapter 0), both devices are windowed (copy swap, one back buffer) on the first screen's
  window, the second one hidden, and each `Present`s into its half of the 1280x480 picture,
  fitted in the borderless screen-sized window with its aspect. During 3D scenes the game
  slides each screen's picture 8 pixels outwards (rva 0x71f5 / 0x71fe, the cabinet's gap
  between its monitors): a black band in the middle of one window, the offsets made 0.
- **Settings drive.** The settings and bookkeeping are `<second fixed drive>\D00\GxD000.CFG`
  and `GxD001.CFG` (CONFIGRATION FILE IS NOT FOUND otherwise): `GetLogicalDriveStringsA`
  reports C: and E:, the profile maps E: to the dump's `E/`, seeded once with the dump's
  `D00/game/GxD00n.CFG` (free play).
- **Sound.** `sound.dll` plays through DirectMusic: the DirectMusic winetricks.
- **Input filtering.** `GetAsyncKeyState` (debug keys), `GetKeyboardState` (test menu
  shortcuts) answer no key, `GetCursorPos` a still mouse.

#### Lethal Enforcers 3

Lethal Enforcers 3 (2005, game code D22, Direct3D 8, two guns) is `game.exe` at the dump root;
it imports `iob.dll` (the I/O board) and `gunio.dll` (the two gun boards), both MSVC C++
(cdecl, mangled names in `libacio.def`). The payload replaces `iob.dll` (`le3.rs`); its
`DllMain` points `gunio.dll`'s exports at the payload (a jump at each entry: the game imports
both, gunio is mapped by then).

- **I/O board.** Boot: `iob_init(model, 1, 2)`, `iob_boot_wait` 1 (booted), no firmware update
  (`iob_check_need_firm_update` 0), the security checked (`iob_check_initial_security_checked`
  0: the original returns `-1` until done), `iob_check_error` 0. `iob_get_digital_in` fills a
  44-byte record each frame: +0 valid, +4 TEST, +5 the coin switch, +7 SERVICE, +8/+9 START,
  +0xa/+0xb TRIGGER, +0xc/+0xd OPTION (held), +0xe..+0x13 the same six as press counters (the
  game reacts to a change, not a level), +0x26 the coin counter (6 bits, the game adds the
  steps). Lamps, bass shakers, gun reactions, coin counters answer success.
- **Gun boards.** `gunio_boot_status` 1 (CHECKING GUN...OK; 0 waits, 2 BAD), no error, DIP
  switches 0. The game's gun read (rva 0x11d540, thiscall, player, `{x, y, off, raw_x, raw_y}`)
  turns `gunio_read_data`'s raw counts into the player's 640x480 screen through the cabinet
  calibration and smoothing: replaced by the pointer, x/y in screen pixels, off screen
  (-1, -1: the player takes cover, reloads) outside the player's screen or with the `cover`
  control (`b6`, the guns' off-screen shot).
- **Paths.** The data is read from `D:\D22\DATA\...`, the movies (MPEG-1, through DirectShow)
  from `D:\D22\DATA\movies\%s`: the 50 `D:\D22\` strings of the executable are rewritten
  in place to `.\` (the game runs from its folder). Settings, bookkeeping and rankings go to
  `F:\SAVE` / `E:\SAVE`: profile drives `E/`, `F/`.
- **Boot checks.** SYSTEM DATA CHECK1 (2-1005-0001) compares the CRC of `check.a`,
  `game.exe` and the five DLLs with `check.a`'s table: the payload's `iob.dll` fails it, the
  comparison (rva 0x136bb3) is skipped. CLOCK (PLEASE SET THE CLOCK BEFORE OPERATION) is the
  bookkeeping's "clock set" flag, set by the test menu's CLOCK screen (which sets the PC's
  time): the check (rva 0x136cb0) passes, the host's clock is right. GUN CALIBRATION (PLEASE
  CALIBRATE GUN) wants each gun calibrated: unused with the pointer, the check (rva 0x136cc0)
  passes.
- **1 or 2 players.** The cabinet has two monitors, one per player: the game takes
  `IDirect3D8::GetAdapterCount` (at most 2) as its player count and creates one full-screen
  640x480 device per adapter (the window resized to 1280x480). It always gets two, as Wartran
  Troopers (`two_screens.rs`): with one adapter a lone player's CPU rival (the "x m ahead"
  display) reads player 2's missing object at the stage start, a crash (rva 0xf2f9). Both
  screens side by side in one window (`lethal-enforcers-3-2p`, `WAL_KONAMI_PLAYERS=2`), each
  player aiming at their own (player 1 the left half, the other half off screen); or player 1's
  screen alone over the whole window (`lethal-enforcers-3`, `WAL_KONAMI_PLAYERS=1`: the second
  device does not present, player 2's START / TRIGGER / OPTION ignored; with
  `WAL_KONAMI_RIVAL_SCREEN=1`, GUI option "Show the rival's screen", both screens are shown, the
  CPU rival's run on the right). Stretched by default
  (`WAL_KEEP_ASPECT_RATIO=1`: aspect kept). Each game id has its own dump (the same files,
  one `.windowsloader` each: one image per version).
- **Direct3D 8 windowed.** `WAL_D3D9_WINDOWED_SIZE` on a Direct3D 8 full-screen device now
  clears `FullScreen_PresentationInterval` (1 here: D3DERR_INVALIDCALL when windowed), as the
  windowed fallback did.
- **Input filtering.** `game.exe` creates a DirectInput 8 device: the fake one without devices
  (`WAL_DINPUT_DISABLE`).

Headless tests: attract, coins, both players' start, name and stage selection by shooting,
play (scores, reload), test menu (TEST), both modes (1 player: the stage start with the CPU rival).

#### Cooper's 9

Cooper's 9 (2006, Direct3D 9, two guns, one 1280x512 screen) is `game.exe` at the dump root: a
memory dump of the HASP envelope-protected game. Its sections are the running image (the file
is the image size, the envelope's `.protect` section zeros once loaded), the import directory
points into `.protect` (empty: Wine resolves nothing) and the import address table (rva
0x112000-0x1123dc) holds the dumping machine's addresses (Windows XP DLLs at 0x7c80xxxx...,
envelope stubs at 0x0313xxxx). The entry point is the game's ATL `WinMain` (the C runtime
start-up had run when it was dumped). The game imports no DLL the payload could replace: the
profile installs it as `inpout32.dll` and starts the game through wal-loader
(`payload_loader: true`, a launcher option: wal-loader with the profile's first
`payload_install` path, from the game root when it has a folder, as the install); the game loads `inpout32` itself later (`LoadLibraryA`), the same
module. `coopers9.rs`, before the game's code runs:

- **Imports.** A real import directory is written where the header points (descriptors, lookup
  tables, names in `.protect`) and the 214 named slots resolved, so the common hooks find the
  game's imports as in any executable. The names come from the code calling each slot
  (arguments, results, strings passed), helped by a run of another loader's build (its rebuilt
  table read from memory, its addresses mapped back to Wine's exports). msvcr71's slots: from
  the calls (fopen "rb" / fread / fclose, sprintf, the ctype masks of the char classes,
  setlocale + _strdup, longjmp + _setjmp3, the CRT start-up's own...). Slots only the HASP
  library's code calls (bypassed) stay unnamed: a stub that logs the call.
- **WinMain.** Wine calls the entry with the PEB as argument: the instance. wal-loader restores
  the entry's first 5 bytes; the next ones (`push 0; push esi; push <module>`) jump to a thunk
  that sets esi to the image base first.
- **Data.** The cabinet mounted `data\data.bin` as Z: (`system("load.exe ...")`) and read
  `z:/data/bin/`: the dump has the files in `data\bin`, the path is made relative and `system`
  does nothing. Settings and bookkeeping (`expdat`, `extdat`, 2636 bytes each, rewritten by a
  save thread when they change) were in the game's folder: their name pushes point at
  `E:\expdat` / `E:\extdat` (`WAL_KONAMI_SAVE_DRIVE`, profile drive `e: SAVE`).
- **Dongle.** The HASP HL API is linked in: `hasp_login` (feature 0xffff0000), `hasp_logout`,
  `hasp_read`, `hasp_write`, `hasp_encrypt`, `hasp_decrypt` (rva 0xa3730...) are answered.
  The game checks the memory file 0xfff0: "GWP", A1 04 01, the region (index in "JUAKEGF",
  `WAL_KONAMI_REGION`, default E), 04, 0x64 at 9 and 15, 00 01 at 0x2e; a decrypted constant
  with 'C' at 0 and '9' at 7. It checks again at each coin.
- **I/O board** (parallel port, `Inp32`/`Out32`, the game's own poll thread). Commands: data
  port 0x378 gets the command (strobe on 0x37a), the reply is read there. 1/2: player 1's gun
  x/y, 3/4: player 2's (raw 0-255); 5: the shot (per gun nibble: trigger bit 0, on the screen
  bit 2; trigger without "on the screen": no position, the protect/reload shot); 6: triggers
  (bits 0, 4); 7/8 (status bit 5 picks): switches, bit 0/1 START, 2 TEST, 3 SERVICE, 4 COIN.
  Status port 0x379: first read 0x0f (board present, bits 1-2), then bit 7 low while a gun
  fired (the game then reads the positions), 0xdf otherwise. `(v << 4) | 0xd` / `| 0xe`: lamps.
- **Guns.** The game maps the raw positions through each gun's calibration (two points per
  axis) to 0-255, then x5 / x2 to the screen: the calibration is skipped (rva 0x19b57 jumps to
  the clamp), the pointer is reported over the whole picture. The boot's PLEASE CALIBRATE THE
  GUN (the settings' calibrated bit, rva 0x1dc00) passes. The light gun flash (the frame cleared
  to one color when a gun measurement starts, rva 0x190b0) is off (`WAL_KONAMI_GUN_FLASH=1`
  keeps it).
- **Movies.** AVI, MP42 (MS MPEG-4 v2) and WMV9, through DirectShow into the game's own
  texture renderer (RGB24). GE-Proton's winedmo decodes MP42 with FFmpeg but its WMV decoder's
  subtype list (and DMO registration) left MP42 out: quartz found no decoder, the movies stayed
  white. Fixed in the runner: GE patch `0098-winedmo-expose-mp42-video-decoding` (branch
  `winedmo-mp42-video-decoding` of ~/code/protonge); the WMV9 movies play on any runner.
- **Input filtering.** The game reads the keyboard through DirectInput 8 (debug keys: T test, S
  service, C coin...): the fake one without devices (`WAL_DINPUT_DISABLE`). `SetLocalTime`
  (the test menu's clock) does nothing.

Headless tests: attract (movies), coins, both players' start, mode selection by shooting,
story intro movie, play (hits, score, the protect shot), game over, test menu (TEST), saves.

#### Bishi Bashi Channel

Bishi Bashi Channel (2018, game code R66) is `contents/modules/bsch.dll`, a 64-bit AVS2 (2.17.3)
game DLL (Direct3D 9, AFP Flash UI), run by `wal-avs-boot64.exe` (the 64-bit build of
wal-avs-boot: AVS2's `avs2-core.dll` / `avs2-ea3.dll`, spice2x's 2.17 export names, one heap
for `avs_boot`, log writer `(chars, n, ctx)`; 192 MB heap, `WAL_KONAMI_AVS_HEAP_MB`). Four
players, each a red, a green and a blue button and a disk (a dial). The payload is the 64-bit
`wal_konami64.dll`, installed as `libacio.dll` and `libacio_pix.dll` (`bsch.rs`); spice2x's
`acio/bmpu`, `acio/pix`, `games/bbc` were the layout reference.

- **Boot checks.** The game finds `kbt.dll` with `GetModuleHandle` and calls its `k_bt0002`
  (which runs the game's init); the dump has none: the payload answers `GetModuleHandle` of
  `kbt.dll` / `kld.dll` with itself and exports `k_bt0001`, `k_bt0002`, `bt_get_ikey_status`
  (spice2x's stubs).
- **Boards.** BMPU (`libacio.dll`): a 56-byte status, test (`0xf0000000`) and service
  (`0x0f000000`) in each of its first four u32, the coin stock. PIX rvol (`libacio_pix.dll`): a
  60-byte status, the players' buttons by bit (player 1 red 44, green 107, blue 41; players
  2-4's red and blue active low), the disks' positions in bytes 20-23 (players 1, 3, 2, 4).
  The `libacio_pix.dll` copy's exports resolve the game's imports; the `libacio.dll` copy
  points them at its own (one state). HDXS (LEDs) and the newer ICCA calls (crypt init, card
  power, keep-alive) answered. COM1: the LCD monitor (as Winning Eleven 2012's).
- **e-Amusement off.** On (the dump's test menu setting), the boot stops on 5-2000 (no
  router). NETWORK OPTIONS are `/cabinet/net` in `dev/nvram/tm_net.xml` (Konami binary XML),
  e-amusement its first byte: cleared at start unless `WAL_KONAMI_EAMUSEMENT=1`. Off, the boot
  wants no network link (5-1507 "network connection detected": "OFFGETIP", from AVS's IPv4
  addresses, rva 0xdec30): skipped. The attract shows the local mode notice; free play.
- **Sound.** The game's WASAPI stream is exclusive mode (44.1 kHz, 16 bits, 5 ms); without it
  (winepulse.drv has no exclusive mode) the game was silent and its attract stopped on "Please
  wait" after the first demo. `WAL_WASAPI_SHARED=1` (payload-common `wasapi.rs`): shared mode,
  `AUTOCONVERTPCM`, one device period reported as the buffer, the game's full-buffer writes
  queued and given to the device as it has room.
- **Network interfaces.** AVS2 lists the PC's adapters (28 bytes each, `GetAdaptersInfo`,
  counted once and cached) into ess.dll's 112-byte buffer: with 5 adapters (Wi-Fi, VPN,
  containers) each query failed (`ctrl: sz_buf(112) < 140`), ess.dll retried in a new thread
  until its pool was full (`thread_pool_thread_create(): thread full failed`) and AVS stopped the
  game 15-30 s after boot. `avs2-core.dll`'s `GetAdaptersInfo` reports 4 at most (those with an
  address first, `net::adapters_cap`), a count it cached already lowered (rva 0xfa28c).
- **Controls.** Blue starts a game and joins it (the attract's prompt); the disks from the left
  stick (or left / right). The entry screen's language choice is the card reader's keypad (not
  mapped).

#### The Bishi Bashi (IBB)

The Bishi Bashi (2009, game code IBB, Direct3D 9, 1360x768) is `launcher.exe` (the dump's name;
its "All Avatars (Chinese)" copy differs by two data bytes), or the 2010-01-14 build
`BISHIBASHI.exe` (more mini game demos, `kacbookkeeping.dll`): the same code but for its
import table, so `ibb.rs` knows each build by its HBHI status read (`launcher.exe` rva
0x6a0f9, `BISHIBASHI.exe` 0x72279) and has each one's clock check. Up to three players, each a red, a
green, a blue and a yellow button (yellow: start, join, and the mini games' "finish button").
It is built on Action Deka's framework: `libacio.dll` (HBHI board, card reader) is the payload,
the game's `libbms.dll` imports (BM-System) are pointed at the payload's functions of the same
names (`ibb.rs`; the UDP link between cabinets fails to open, the cabinet runs alone).

- **Switches.** The game reads 15 switches from the HBHI status (rva 0x6a0ff): switch `n` is
  player `n / 4`'s color `n % 4` (red, green, blue, yellow; the game's button `color * 3 +
  player`, table 0x49ae30). Switches 0-7 (players 1 and 2) are packet byte 8's bits; switches
  8-11 (player 3) analog channels 0-3, pressed below half way (`<= 0x7fc0`, released at full
  scale); then test (byte 1 0x20), service (0x10), coin mech (0x04, coins through the coin
  stock).
- **Clock check.** The boot stops on 5-2503-0000 "The clock is un-setting up" until the
  operator sets the clock (setting 0x1d): its `jne` (rva 0x2f940, `BISHIBASHI.exe` 0x30ad0) becomes `jmp`, as Action
  Deka's.
- **Input.** The game's DirectInput keyboard (`data/xml/IBBconf.xml`'s debug keys) gets no
  device (`WAL_DINPUT_DISABLE=1`).

#### Bishi Bashi Champ Online (E99)

Bishi Bashi Champ Online (2005 build `E99:J:A:C`, Direct3D 8, 640x480) is
`E99/bin/game.exe` (the dump's `.windowsloader`; the cabinet's `select.exe` copied updates and
started it). Three players, each a start and a red, a green and a blue button. Its I/O board is
an EZ-USB one behind `ezusb.dll`: the payload is installed as that DLL (`e99.rs`) and answers
its `usb*` calls (cdecl).

- **Boot.** `usbStart`, `usbFirmResult` (0: firmware loaded), `usbCheckAlive` (true), the
  security and watchdog calls, `usbGetPCBID` (12 bytes) succeed. The security plug:
  `usbBootSecurity("GQE99")` 0 and `usbGetKEYID` failing (its success is error 0x3c),
  `usbCheckSecurity("GQE99JAA")` 0.
- **Input.** `usbPadRead(&u32)`, active high: DIP switches SW1-SW4 0x800000-0x100000, test
  0x40000 (held at boot: backup clear), service 0x80000; players' start 0x200 / 0x400 / 0x800,
  buttons 1 2 4 / 8 0x10 0x20 / 0x40 0x80 0x100. Coins: `usbCoinGet` returns the count so far.
  `usbLamp`'s mask goes to the network outputs (`lamp0`...).
- **Settings.** The dump's `game.exe` has its built-in `IS_FULLSCREEN`, `IS_USE_NETWORK`,
  `IS_USE_USBIO` and `IS_USE_CAMERA` set to "0" (`game_original.exe`: "1"); without the board
  it reads no input: `IS_USE_USBIO` (defaults table, rva 0x1859a0, value at +0x20) is set back
  to "1" (a `config.txt` would override the table; the dump has none).
- **ROM check.** `rom_check_thread` hashes every file `D:\romcheck.qsv` lists, `ezusb.dll`
  among them: the payload failed it ("the files are broken", error 7). The per-file check's
  call (rva 0xc1501) answers true.
- **Drive D:.** `D:/E99/data`, `D:/E99/save`, `D:\romcheck.*`: redirected to the dump root
  (`WAL_KONAMI_DDRIVE`, default `..\..` from `E99/bin`).

#### Horse Riders 2 (I23)

Horse Riders 2 (2009, `I23:J:B:A:2009051500`, Direct3D 9, 1360x768) is `game.exe`, run twice: the
cabinet's game station and the shop's center station (the races the stations share, its own
screen). The payload is installed as `EloPubIf.dll` (the Elo touch driver's library, three
imports: `EloGetScreenInfo` one screen, `EloGetBeep` / `EloSetBeep` done) (`hr2.rs`). The dump's
`d3d9.dll` / `d3d9_new.dll` (a PC compatibility layer) are hidden.

- **MiCom bus (COM2, 57600 8N1).** `yaqexio/micom`: frames `0xAA node type cmd seq len data
  sum` (sum of the bytes after `0xAA`; `0xAA` / `0xFF` sent as `0xFF, !byte`); answers carry
  `node | 0x80` and the request's type, command and sequence. The bus starts with `0xAA` bytes
  the boards echo (10 in a row). Node 1, the sub I/O board (type 0x300, firmware
  `subio105.dat`), node 2 (type 3, `arw13t100.dat`). Type 0: 1 init (answer 2), 2 version (44
  bytes: type, flag, major/minor/revision, product code, date, time; no firmware update). Node
  1: 0x14 the I/O status (14 bytes: three switch bytes, bit n = byte n/8 bit n%8, 3 coin mech,
  4 service, 5 test, 16 the game station's ACTION button; the two coin counters, 16-bit big
  endian), 0x48 33 zero bytes, 0x62 / 0x72 / 0x92 the card sleeve dispenser (2: ready). Node 2:
  0x34 the asked number of zero bytes. Other commands: `[0]`.
- **Cameras (COM1).** The "creco" card cameras (`data/creco/prog.zin` downloaded at boot):
  frames `0xAA n1 n2 n3 part1 part2 part3 sum` (sum from `0xAA`), the command in part 1;
  answered present and idle (2 version "CRECO", 3 / 5 status, 6 calibration, 0xfc / 0xfb / 1
  echoes). Their boot result is the station's role: answered, the game station; COM1 silent,
  the center (the app object's flag +0xd4); COM1 absent is PCB error 2-1500-0001.
- **Center station.** The profile's background program `game.exe -center`: its drives are
  `nvram_center\D|E|F` (its setting.bin makes it the center), its kernel objects renamed
  (`walhr2c_` prefix), its window hidden, its sound off, no inputs. The stations talk UDP
  15700 (search, broadcast) and 5700: linked on the PC (`link.rs`, game station 127.0.0.10
  cabinet 1, center 127.0.0.11). Each station gets its own card (MAC `00:0c:29:48:52:20/21`,
  e-Amusement's hardware id) and one operational Ethernet interface, index 1 (`GetIfTable`),
  its address on it with a /24 mask (`GetIpAddrTable`): with the PC's cards the center never
  answered (5-2503 "cannot communicate with the center station").
- **Boot.** The cabinet drives of the game's libraries redirected too (AVS's
  `D:\avs_backup\dev\nvram`, mounted from `eam3util`'s `CEamuseUtil::Boot("D:\\")`: else
  "mount /dev/nvram failed" and an AVS abort at the first write). e-Amusement: its adapter
  search without WMI (`CEamuseUtil::SetNoWMIMode`; the WMI search renews the card's DHCP
  lease under Wine and never returns), NETWORK OPTIONS e-AMUSEMENT set off (settings `0xa87e88`
  +0x54; else 5-2002 "cannot communicate with the center server"; `WAL_KONAMI_EAMUSEMENT=1`
  keeps it). Patches: the security plugs present (`0x5ce6d0`), the boot ROM CHECK re-hash
  skipped (`0x462530`), the offline address check passing (`0x5b8a80`), the attract's
  e-AMUSEMENT box hidden (`0x402b60`), the touch calibration off (`0x44e300`).
- **Free play.** COIN OPTIONS FREE PLAY (settings +0x38) set from `WAL_FREEPLAY` once the
  settings are loaded.
- **Touch.** The game reads the window's mouse messages through a `WH_GETMESSAGE` hook: the
  real mouse's become `WM_NULL` there; the touch is player 1's pointer posted as the mouse, in
  the game's 1360x768 pixels (calibration off), once its extra I/O class exists (`0x19758d4`
  +0x30c; a message before it is a null object).
- **Picture.** Windowed 1360x768, stretched to a screen-sized borderless window
  (`WAL_D3D9_WINDOWED_SIZE`). The game's master volume (`mixerSetControlDetails`) is left alone.
- **Logs.** `WAL_KONAMI_AVS_LOG=1`: AVS's and the game's own log (MiCmd, boot steps).

#### Dance Dance Revolution 2013 (MDX)

Dance Dance Revolution (2013, game code MDX, `MDX:J:A:A:2014032700`, Direct3D 9, 1280x720) is
`modules/mdxja_945.dll` (the dump's `.windowsloader`), run by `wal-avs-boot.exe` (AVS 2.15.8:
its `XCd229cc` export names, two heaps, the `(chars, n, ctx)` log writer). The dump also has
`mdxja_hm65.dll`, the P4IO cabinets' build. 945 does not import `libacio.dll`: wal-avs-boot
loads the payload from the game DLL's folder after it. The cabinet's boards (`ddr.rs`;
spice2x's emulation is the reference):

- **P3IO.** SetupAPI's P3IO classes (and P4IO's) answered with one device, `\\.\P3IO`
  (description "Generic Monitor": the HD cabinet), opened as `\\.\P3IO\p3io`; the inputs by
  `DeviceIoControl` (4 bytes, inverted), the commands as `AA <len> <data>` (`FF` escapes):
  version `JDX`, watchdog, lights, security plugs, cabinet type HD, video frequency, coin
  stock, and its serial port: an ACIO bus with the two card readers (ICCA, nodes 1-2) and
  the HD panel's lights (HDXS, node 3). COM1 the pads' lights (FOOT, `11` answers), COM2 the
  satellites (SATE, 7 `DDRS` ACIO nodes), COM3 the USB memory port ("not connected").
- **P4IO** (hm65): `AA <cmd> <seq> <len>` commands, 64-byte answers, 16-byte inputs, the pads'
  arrows from libacio's MDXF boards (`ac_io_mdxf_*`, a 16-entry ring per pad, the game's
  `arkGetTickTime64`). spice2x's P4IO plugs are later DDRs': hm65's SECURITY fails; 945 is run.
- **Security.** The plug's 32 data bytes: a 6-byte signature, then the game code in 6-bit ASCII
  (`c - 0x20`, four per 24-bit little-endian word). spice2x's black plug is DDR X's
  `GCJDXJAA` (libp3io logs `secplug:0 GCJDXJAA`): the payload signs `GCMDXJAA` with the game's
  own function (rva 0x138310: key = table rva 0x1abe08 ^ code ^ (0x7f - i), the reversed plug
  id; checked against spice2x's data first). SECURITY BAD 5-1505 remained: the boot check
  (vtable 0x101f2fe0, rva 0x20c00) also needs the dongles, `kbt.dll`'s `bt_get_ikey_status`
  (`kbt.rs`: both present).
- `/env/profile` ids: `WAL_KONAMI_PCBID`, `WAL_KONAMI_HARDID` (wal-avs-boot) override the dump's.
- **Codecs.** `k-clvsd.dll` and `xactengine2_10.dll` (movies, sounds) registered at start
  (their `DllRegisterServer`, regsvr32's work).
- **e-Amusement.** `WAL_KONAMI_EASRV=1` (the profile's default): the boot's NETWORK check
  passes, the game runs online. The `game` module is bemaniutils' DDR 2013 backend
  (`easrv/mdx.rs`): `common` (256 final event flags, 700 play counts), `shop`, `lock`,
  `tax_info`, `new` / `load` / `save` (the dancer: name, area, play counts, experience, stars,
  options, flags, groove radar, rivals by 8-digit code), `load_m` / `save_m` / `score` /
  `trace` (best score, rank, combo type, the last five scores, the best play's steps),
  `hiscore` / `area_hiscore`, `friend`, `load_daily`, `load_c` / `save_c`; kept in
  `dev/nvram/easrv/<refid>/MDX.kbin`.
- **Cards.** The game reads a reader's card (`0x131`) during the attract, inquires 4 s later,
  its PIN screen 3 s after (15 s): the configured PIN is typed on the reader's keypad 10 s
  after the read (numpad otherwise). A new card: the terms (menu left = yes, START), the
  DANCER NAME grid (90 s). Headless: login, a new dancer, a song (`save_m`), the game's end
  (`save`), reloaded at the next login.

#### Yu-Gi-Oh! 5D's Duel Terminal 6

Yu-Gi-Oh! 5D's Duel Terminal 6 (2011, US, Direct3D 9, 1280x1024) is `contents/exe/game.exe`
(the dump's `.windowsloader`): a card game cabinet played on a touch screen, a camera reading
the players' cards, a card dispenser. `libacio.dll` (HBHI board) is the payload (`ygo.rs`,
detected by `libpenteltp.dll`).

- **Drives.** The cabinet keeps the game in `D:\jd6`: D: is the dump root
  (`WAL_KONAMI_DDRIVE`, `..\..` from the executable), `jd6` skipped (`drive::skip_folder`).
  The AVS and media libraries (libavs, libgraph, libaep, libmv, sound, libamsd, ...) open their
  data themselves: their file functions are redirected too, and Wine's DirectShow quartz and
  winedmo (libmv's WMV previews). E: (`WAL_GAME_DRIVE`, settings `E:\CONF\NVRAM`) is the
  executable's folder.
- **Card dispenser.** The HBHI board's dispenser emulated (`hbhi::set_dispenser`): init and
  disburse finish (status 7), a card is always taken.
- **Touch panel.** Pentel, COM1, libpenteltp's protocol: the start command `81 02` answered with
  the two status responses (`C1 03 00`, `C2 0E 00 00` + 10 bytes), then one 8-byte packet per
  read until the stop command `82 02`: `82`, the touch flag (byte 1 bit 0), X and Y (14 bits,
  7 per byte, low first). The touch: player 1's right stick over the screen (the mouse or a gun
  drives `rx` / `ry`) and button 4, the 5:4 picture fitted in the screen.
  The dump's libpenteltp has two jumps of `CPentelTPObserver::update` (rva 0x25db, 0x2629)
  nopped: every packet after an untouched one was a touch edge whatever its flag and the
  release edge never came (one touch filled both calibration targets, the touch check showed
  nothing). The payload puts them back (bytes checked). Its poll parses one packet per call,
  also after an empty read: hence one packet per read.
- **Calibration.** A new cabinet stops at a notice until the panel is calibrated (test menu,
  TOUCH PANEL CHECK, test + service held 5 s: two targets). The panel being exact here, the
  game's calibration readers (rva 0x1b9b00 values, 0x1b9bf0 calibrated) jump to the payload's:
  with none saved, the two targets (64, 80) and (1216, 944) touched dead on, calibrated. One
  made in the test menu is used as is.
- **Camera.** `libcamera.dll` (DirectShow, none here): its imports answered, one 640x480 RGB24
  camera, blank pictures (no card under it).
- **Touch pointer.** `WAL_CROSSHAIR` (on by default): a small red dot where the mouse
  points (`crosshair.rs`, `WAL_CROSSHAIR_AXES=right-stick`).
- Headless: the attract, coins, mode select, Speed Duel's tutorial (a card dispensed, the duel).
- **Status.** User: 100%. Limits: no card scanning (the camera's pictures are blank: modes
  needing scanned cards untested); the dump lacks `data/sem0` (a few common sound effects fail
  to open, error 3); a black frame where a mode preview clip loops. The previews (segments of
  one WMV, seeked to) need the runner's winedmo.dll with GE patch 0103 (the WM reader's seek
  reads the file while flushing), else they stay grey after the first.

#### Hello! Pop'n Music (JMP)

Hello! Pop'n Music (2011, game code JMP, `JMP:J:A:A:2014122500`, Direct3D 9, 1360x768) is
`PMU/popn.dll` (the dump's `.windowsloader`), run by `wal-avs-boot.exe` (AVS 2.12 plain export
names, 30 MB heaps: spice2x's size for popn.dll). Two players, each an OK button (start) and
four buttons, left to right red, blue, yellow, green (blue / yellow move the menus' cursor).
`libacio.dll` (HBHI board, card reader) is the payload (`hpm.rs`; spice2x's layout).

- **Switches.** Packet byte 1: test 0x20, service 0x10, coin mech 0x04; byte 8: player 1's
  buttons bits 0-3, player 2's bits 4-7; the OK buttons are analog channels 0 and 1, released
  with the high byte's bit 0 set (pressed: 0). The test menu's INPUT CHECK shows them all.
- **kbt.dll.** The game calls `kbt.dll!bt_get_ikey_status` (found with `GetModuleHandleA` +
  `GetProcAddress`, rva 0x7a7e5) without checking it: a null call without the cabinet's
  library. `kbt.rs` (both builds, also Bishi Bashi Channel's) answers `GetModuleHandle` for
  kbt/kld with the payload, which exports the function (two dongles present).
- **DirectInput.** The game asks its DirectInput object for IDirectInputJoyConfig8 and calls
  its `GetConfig`: the fake DirectInput (`WAL_DINPUT_DISABLE=1`) refuses the joystick config
  interfaces (it answered itself, the call landed past its slots).
- `SetCurrentDirectoryW` is a no-op and `mixerSetControlDetails` always succeeds (spice2x's
  patches).
- **e-Amusement.** The test menu's NETWORK OPTIONS e-AMUSEMENT (off in the dump) is the u32 at
  0x28 of `dev/nvram/config.dat` (0x70 bytes, then their MD5): the payload sets it on with an
  e-Amusement server (`WAL_KONAMI_EASRV=1`, the profile's default, or `WAL_KONAMI_SERVICES`),
  off without, and rewrites the MD5. The loader's server (wal-avs-boot) answers the `game`
  module as the open-source Asphyxia CORE plugin `popn-hello@asphyxia` does (`easrv/jmp.rs`;
  answers `<game status="0">`): `common` (`flag id s1 s2 t`, `cnt_music` 36), `shop`, `new`,
  `load` (`last` chara/level/music_id/style, `chara id love`), `load_m` (`music` / `style` /
  `level score clear_type`), `save` (`last`, the character's `love` added), `save_m` (best
  score and clear); kept in `dev/nvram/easrv/<refid>/JMP.kbin`.
- **Cards.** A reader per player, devices 1 (player 1) and 2 (player 2): player 1's card
  (`WAL_KONAMI_CARD_ID`) in reader 1, player 2's (`WAL_KONAMI_CARD2_ID`, the GUI's second card,
  F5) in reader 2 (the same card in both: "同一カードは使用できません"). The game polls a
  reader (`req_uid`, `get_uid_felica`) from character select and its keypad
  (`ac_io_icca_get_status`) only while that reader's PIN screen is up: the configured PIN
  (`WAL_KONAMI_CARD_PIN` / `CARD2_PIN`) is typed 1 s after the keypad polling starts
  (`icca::set_pin_on_poll`); player 1's numpad types too. Then authpass, a new card's terms
  (はい / OK), `game.new`, `load`, `load_m`; each song `save_m`, the game's end `save`.
  Headless: two cards at once, each PIN typed, a full game saved and loaded back.

#### Metal Gear Arcade (I36)

Metal Gear Arcade (2010, game code I36, `I36:J:A:A:2011092900`, Direct3D 9, 1920x1080) is
`game/launch.dll` (the `.windowsloader`), run by `wal-avs-boot.exe`; it loads `system.dll`
(the game) and its modes (`bootmode.dll`, `testmode.dll`, `gamemode.dll`). The dump's `MGA.exe`
(a PyInstaller launcher registering the cabinet on savemga.com, a revival network whose hosts
no longer resolve), `spice.exe` and dgVoodoo (`D3D9.dll`, `DDraw.dll`, `D3DImm.dll`) are hidden.
`libacio.dll` is the payload (`mga.rs`; spice2x's `games/mga` and `acio/i36g` the reference).

- **Boards.** I36G, two ACIO nodes of 88-byte status buffers (`get_control_status_buffer(node,
  out)`; the `ac_io_i36s_*` names are the same functions, node 23 the head tracker of the 3D
  glasses, left empty): node 21 the cabinet (bits 42 coin mech, 44 service, 45 test, 124
  start), node 22 the gun controller (104 side lever, 105 side right, 106 front bottom, 107
  side left, 108 front top, 109 trigger, 124 top, 125 switch; bytes 42-45 the thumb stick's y
  and x, 16 bits centered on 0x7fff, forward 0). The test menu's INPUT CHECK shows them all.
  `ac_io_begin` takes `(port, device, version, out, flags)` here (one more argument than the
  other games): `acio.rs` finds the version pointer.
- **Gun aim.** COM1, the gun board (Team FrontLine gun I/O): a 1-byte command, the answer and
  a checksum (0xff minus the bytes). 0x08 the position (x, y 10 bits big endian, y 0 at the
  bottom: the dump's `calib.xml` L 0 R 1023 U 1023 D 0), 0x04 version, 0x10 frequency DIP
  switches, 0x14 / 0x18 / 0x19 / 0x1a set the frequency, 0x1c LED board check. Menus are
  answered by aiming and pulling the trigger (MG / credit choice, control type).
- **Boot checks.** bootmode.dll's device check (rva 0x19f30, a state machine; state 0 waits
  for `MGO::GetPhase() >= 2`) finds kbt.dll / kld.dll with `GetModuleHandleA` in each mode DLL
  (hooked as system.dll loads them: `kbt.rs`, now also kld's `bt_fcheck_init` / `_main` /
  `_finish`). Its e-AMUSEMENT CONNECTION CHECK (checker poll rva 0x2a00) waits forever on the
  services' error 2000 (the error table marks it fatal; no button continues it, with the
  test menu's e-AMUSEMENT option off too): its sub-state 2 goes to the non-fatal path
  (`GsNetwork::SetEaLicense`, then the network ready flag) with result 1. Skipping the check
  altogether is wrong: ess.dll (e-Amusement services) is started there, and the first credit
  call later blocks on its uninitialized lock. The game then runs in offline mode (the
  "オフラインモードで運営中" notice). With the fake e-Amusement server (`WAL_KONAMI_EASRV=1`, the profile's
  default) the check passes for real and the patch is not applied.
- **e-Amusement server** (crate `wal-easrv`, run by wal-avs-boot before `ea3_boot`: MGA asks for
  the services at once, before its system.dll loads the payload). This older client posts text
  XML (`EAMUSE.Httpac/1.0`, HTTP/1.0, LZ77): `kbin.rs` reads it too. `I36.system.getmaster`
  (spice2x's `S_SRVMSG` / `INFO`, the unlocks; `MAPPAT`, `RK_TERM` `result` 0 as bemaniutils'
  MGA backend), `playerdata.usergamedata_scorerank` (`result`, `rank/rank` s32,
  `rank/updatetime` u64, read by ess.dll), `usergamedata_recv` with the player as `eaid`
  (records `PLAYDATA`, `OUTFIT`, `WEAPON`, `MAINRULE`).
- **Card reader** (`icca.rs` compat mode, spice2x's): a touch reader, its status START (2) while
  a card is on it, the id at byte 2; a touch lasts 2 s (the game then waits for the card to
  leave: "e-AMUSEMENT PASSを忘れずに..."). F4 touches the card; with `WAL_KONAMI_CARD_PIN` set,
  START too (the attract's START opens the player entry). The PIN is asked on the reader's
  keypad (spice2x's key codes: level at 12 << 16 and 20, edge at 16): the configured PIN is
  typed by the reader 10 s after the first touch of a login (later touches do not restart it;
  the login before the PIN screen), again every 4 s until 30 s; or by the player on the
  numpad (`kp0`..`kp9`, player 4's numpad keys off in the profile). Headless: touch, PIN, terms (YES by gun), the card player's MG screens.
- **Sound.** spice2x's patches: the sound engine failure (rva 0x571852, error 500) ignored,
  `setvolume_MGA_dll.dll!setvolume` not called (the cabinet's amplifier).
- **Credits.** The coin mech switch shows in the INPUT CHECK but adds no credit (the game's
  coins come another way, not found): the dump is set to free play in the test menu (COIN
  OPTIONS, saved in `dev/nvram`), e-AMUSEMENT off in NETWORK OPTIONS.
- **3D.** The game draws line-interleaved stereo (`mga_real3d_oddeven`, the cabinet's passive
  3D monitor, `app-config.xml` `draw3d_cx/cy` 1920x540 per eye) by default. The caution screen
  names START the "Start / 2D⇔3D" button; in the tutorial START opens the 3D level selector
  (1-10, default 5). Not forced to 2D yet.
- `WAL_KONAMI_AVS_LOG=1`: wal-avs-boot ignores launch.dll's `log_change_output` /
  `log_change_level` (the game sends the AVS log elsewhere otherwise; spice2x's fix).

#### Steel Chronicle Victroopers (KGG)

Steel Chronicle Victroopers (game code KGG, `KGG:J:A:A:2016062901`, Direct3D 9, 1920x1080) is
`arkkgg.dll` (the `.windowsloader`), run by `wal-avs-boot.exe` (AVS2 2.16.7: `libavs-win32.dll`
with `XCnbrep7...` export names, spice2x's numbering, one heap). arkkgg.dll's I/O library
`lib_acio.dll` drives `libacio.dll`, the payload (`sc.rs`); the game's code is `gamekgg.dll`
(Direct3D 9, the window, DirectInput), which arkkgg loads in `dll_entry_init`: the common
payload starts then, with gamekgg.dll as the game module (arkkgg's own lookups, kbt/kld,
`setvolume`, the LCD, are hooked on arkkgg.dll from `DllMain`). spice2x's `games/sc` and
`acio/hbhi` are the reference.

- **Locale.** The game's text is Shift-JIS throughout its DLLs: the profile runs it with
  `LC_ALL=ja_JP.UTF-8` (code page 932; the error screens are mojibake otherwise; spice2x: other
  locales crash).
- **Fonts.** Its fonts are TrueType collections (`data/common/font/df-heiseigothic-w*.ttc`)
  added with `GdipPrivateAddMemoryFont`: Wine's GDI+ parses plain TrueType only, adds no family,
  and the game then reads an uninitialized family count (crash in `GdipCloneFontFamily`). The
  dump's native gdiplus.dll is not used (a KnownDLL in the prefix). The payload adds each face on
  its own: a copy of the collection with that face's table directory at the start (its table
  offsets count from the file's start).
- **HBHI.** Two flight sticks: packet byte 1 test 0x20, service 0x10; byte 8 L 0x01, L1 0x02,
  L2 0x04, jog left 0x08, jog right 0x10, R 0x20, R1 0x40, R2 0x80; analog channels 0-3 the left
  stick's x (inverted) and y, the right stick's x (inverted) and y. Coins: the board's coin stock.
  `ac_io_get_version` answers firmware 2.0.0 (spice2x's answer, every game).
- **Touch screen.** libtouchpanel3m.dll reads `\\.\TwTouchDriver` (`ReadFile` until nothing is
  left, at most 100 reports): 24-byte reports, type 5, status at 12 (1 touching, 3 released), x
  and y at 16 and 18 (spice2x's factory calibration: offsets -1500 / 3100, both axes flipped). A
  serial streaming device in libtouchpanel3m.dll (serial.rs now hooks each install's modules):
  player 1's `start` at the pointer `accel` / `brake` (the profile's mouse or gun). Without it:
  I/O ERROR 5-1551-2399 (touch panel). The pointer is shown as a small red dot (crosshair.rs: `WAL_CROSSHAIR_AXES=pedals`,
  style `disc`, `_COLOR`, `_HIDE=0`; GUI "Touch pointer" and its size).
- **LCD monitor** on COM1: Winning Eleven 2012's handler.
- **Test menu settings** (`dev/nvram/testmode-v.xml`, a CRC-32 in `testmode-v.crc`): the payload
  marks the touch panel and the sticks calibrated (5-2506-0000 otherwise; the factory
  calibration spans the payload's full ranges), the clock set (5-2503-0000 otherwise) and free
  play (`WAL_KONAMI_FREEPLAY`, default on), and rewrites the CRC. `dev/raw` (AVS's log and share
  cache) is created.
- **e-Amusement.** The boot's network check (5-2000-0000 "cannot communicate with the router",
  no button continues) wants Konami's servers: `WAL_KONAMI_EASRV=1` starts the payload's fake
  server (`easrv.rs`, 127.0.0.1:33701; wal-avs-boot points `/ea3/network/services` at
  `http://127.0.0.1:33701/service/`: `localhost` and `/` are refused, "bad services host /
  URI"). Requests are `?model=..&f=<module>.<method>`, encrypted (`X-Eamuse-Info`): the
  answers must be too ("crypt level not match" otherwise). Answers: spice2x's (services,
  pcbtracker, message, facility, pcbevent, package, tax, eventlog, machine control, KGG
  `system.getmaster` / `hdkoperation.get`), built at start as binary XML (`kbin.rs`: the
  kbin writer, its byte / word packing of small values; `easrv/answers.rs`) and RC4-encrypted
  for spice2x's `X-Eamuse-Info: 1-53d121c7-a8b3` header (key: MD5 of its 6 bytes and
  e-Amusement's secret). The game boots online (`boot_status: 2,0,0`) to its attract.
  `WAL_KONAMI_SERVICES=<url>` (the GUI's "External e-Amusement server"): an external
  server's services URL instead, wal-avs-boot sets it and the fake server is not started.
- **Cards and players.** The fake server decodes every request (`kbin.rs`: RC4 with the key
  of its `X-Eamuse-Info` header, MD5 of its 6 bytes and e-Amusement's secret; LZ77; the
  binary XML reader) and answers (`easrv/cards.rs`, `easrv/playerdata.rs`; data in the dump's
  `dev/nvram/easrv/`):
  - `cardmng`: `inquire` (an unknown card: status 112, the game registers it on its screens:
    terms, a PIN entered twice, `getrefid`), `authpass` (116: wrong PIN), `bindmodel`; cards
    and PINs in `cards.txt`. `WAL_KONAMI_CARD_PIN` (GUI "e-Amusement card PIN") registers the
    card of `WAL_KONAMI_CARD_ID` beforehand: the game only asks its PIN.
  - `system.convcardnumber`: the printed number (`data/card_number`, `result` s32: the ess.dll
    receiver fails without it).
  - `playerdata.usergamedata_recv`: `result` 0, `player/record/d...`, `player/record_num` (0:
    a new player; `result` 1 ends the session). ess.dll sends a record as `<mask hex>,<name>,
    <field hex>,<columns...>` (encoder rva 0x2bf40) and reads it back as `<field hex>,
    <columns...>`, one per bit of the asked mask (decoder rva 0x2b290, bit 32 none): `d` is the
    record without its first two fields, its `bin1` kept (Asphyxia's and bemaniutils'
    answer; sent whole, every column was read one place off);
    `usergamedata_send`: each `d` stored under its name (its base64 text's second field:
    `rl1_bas`, `rl1_cus1`... 35 records, `<refid>/<name>.kbin`); `usergamedata_inheritance`
    (the previous version's `lt2_*` / `lt1_*` records) and `usergamedata_condrecv` (rankings):
    no records.
  - KGG's own modules, their fields read from arkkgg.dll's receivers: `group.getid`
    (`dataid`, `groupid` s32, `date`), `climax.load` (`recordcount` u8 0),
    `soundvoltex.printcount` (`playcount`, `printcount` s32), `soundvoltex.playcheck`.
  - `WAL_KONAMI_EASRV_LOG=1`: every request and answer as XML in `easrv.log` (the protocol of
    a game's next module). Headless: a card logs in, a new player is created (the S.I.V.A.
    story), a second login loads it. `machine.testmodev_send` (the operator settings) is still
    refused by the game's receiver (no effect seen).
- **Flow (headless tests).** Touch → e-AMUSEMENT PASS (SKIP: guest) → story → "Charge Your STE"
  (1-5 credits, touch) → ... (not driven further headless).

#### Silent Scope: Bone Eater (NDD), Widescreen Edition

Silent Scope: Bone Eater (game code NDD, 64-bit, Direct3D 11) runs as its community Widescreen
Edition: the dump's `game/BoneEater.exe` is that edition's runtime (natemac's, GPL-3.0, spice2x
with its own hooks; source at github.com/natemac/SilentScope-BoneEater-WidescreenEdition). It
runs `arkndd.dll` / `gamendd.dll`, emulates the cabinet's boards itself (the gun on the BMPU
status buffer) and draws the portrait main screen, the front LCD and the scope on one 16:9
picture. The `.windowsloader` names `game\BoneEater.exe`, the profile gives it the edition
launcher's arguments (`launch-settings.json` defaults). The payload (`ndd.rs`) is its
`dxva2.dll` import (override `n,b`, the one function forwarded to the system's), loaded before
the runtime's `main`:

- **Setup.** The edition's launcher (`Bone Eater WS-Edition.exe`) refuses the run directory's
  links ("Redirected user-data path refused"); the payload does its setup: `../user` gets a
  copy of the dump's `conf`, `avs-config.xml` with the nvram / raw mounts pointed there,
  `layout-v1.txt`, the cabinet marker `conf/raw/dx` (widescreen aiming), the gun calibration at
  the full 0-4095 range in `testmode-v.xml` (CRC-32 rewritten), the clock set, free play
  (`WAL_KONAMI_FREEPLAY`).
- **Keys.** The controls (`../user/bone-eater-controls.xml`, rewritten each start) are spice2x
  naive keys, one per native input (F13-F23, Q for the scope); `GetAsyncKeyState` /
  `GetKeyState` / `GetKeyboardState` answer them from the virtual sticks, every other key
  released (runtime, arkndd.dll, gamendd.dll); `-inputfocus never`.
- **Gun.** Gun X / Gun Y unbound: the runtime reads the cursor over its main window;
  `GetCursorPos` returns player 1's left stick across the largest visible window of the process
  (not the `MultiDisplay` scope outputs), `SetCursorPos` does nothing.
- **Scope.** The edition makes tap (2x) / hold (10x) from its scope key's window messages
  (`--scope-bindings Q`): the scope button posts `WM_KEYDOWN` / `WM_KEYUP` to the main window
  with lParam bit 25 set; `PeekMessageA` / `GetMessageA` turn real keyboard and mouse button
  messages into `WM_NULL`.
- **Fonts, pads.** gamendd.dll's TrueType collections go to Wine's GDI+ face by face (`ark.rs`,
  shared with Steel Chronicle; otherwise the "No font loaded" assert), its XInput pads read as
  not connected.

#### Chase Chase Jokers

Chase Chase Jokers (2023, game code UJK) is `chaseproject.exe`, a 64-bit Unity (Mono, Direct3D
11) game; its code is managed (`ChaseGameScripts.dll`, `Scenes.dll`, `AioModules.dll`). The dump
also has a BepInEx setup (Unity Doorstop's `winhttp.dll`), hidden: the game runs as shipped. The
payload is the 64-bit build `wal_konami64.dll`. `ccj.rs`, `ccj_trackball.rs`, `ccj_pointer.rs`,
`ccj_mono.rs`; spice2x's `games/ccj` was the layout reference.

- **Local mode.** The cabinet's launcher hands the game `kamunity.dll` (AVS, e-Amusement,
  xrpc) with `-hp`; absent, `KamunityInstance.isActive` is false and every caller has its local
  path: no network, no card login (guest play), "UJK:**kamunity disable**" in the corner of
  the attract. `-no_sioman`: no serial devices (COM1: card reader, unused then).
- **AIO libraries.** The I/O board (BI2X, the TBS variant: `-tbs_mode` is forced on) is driven
  through `DllImport`s of `aio`, `aio-iob` and `aio-iob2_video`. Unity only finds them through
  the DLL search path, the game's folder first (not `Plugins/x86_64`, where the dump has them):
  the payload is installed there under the three names (`payload_install`). Three modules:
  their answers are stateless (opaque objects, node manager and controller always ready, the
  firmware update done at once); `libaio-iob2_video.dll`'s copy runs the payload.
  `aioIob2Bi2xTBS_GetDeviceStatus` fills the TBS INPUT at offset 4 of DEVSTATUS: DevIoCounter
  (a new value each read, else I/O error 1520-14 after 15 s), CoinCount (the game follows its
  steps), bTest, bService, bCoinSw, bHPDetect, StickX/StickY (u16; the game's X is the field
  `StickY`, high = left; its Y the field `StickX`, high = up; default calibration 0..65535,
  center 32768), bTrigger1 (dash), bButton0 (special, lit), bButton1-3 (attack, jump, slide).
- **Trackball** (`ccj_trackball.rs`). A raw input mouse named `VID_1241&PID_1111`: the game
  lists the raw input devices, subclasses its window (`ChaseProject`) and reads the device's
  `WM_INPUT` reports (relative motion). user32's win32u imports (`NtUserGetRawInputDeviceList`,
  `NtUserGetRawInputDeviceInfo`, `NtUserGetRawInputData`) add the device; a thread posts
  `WM_INPUT` with the device's report handle while the right stick turns
  (`WAL_KONAMI_TRACKBALL_SPEED` counts per 10 ms at full tilt, default 12). The real mice and
  keyboards' reports are emptied.
- **Touch screen** (`ccj_pointer.rs`). The main monitor is a touch screen; the menus read it
  as Unity's mouse (`SubTouchInputModule`). UnityPlayer's `GetCursorPos` answers the pointer
  (`accel`, `brake`: a gun's or mouse's position), `PeekMessageA` / `GetMessageA` drop the real
  keyboard and mouse messages and deliver the payload's (tagged `WM_MOUSEMOVE`,
  `WM_LBUTTONDOWN/UP` for the native `touch`), `GetAsyncKeyState` / `GetKeyState` only the left
  button. The title, the card screen's guest start and the credit button are touched; the
  special button decides in the later menus (stick moves).
- **Monitors** (`ccj_mono.rs`). The boot's I/O check wants a 1920x1080 main monitor and a
  1280x1024 sub monitor (5-1525, operable: Service goes on). Its `BootItemIO.processed` static
  is set through Mono's embedding API (`mono_image_loaded`, `mono_class_from_name`,
  `mono_field_static_set_value`) at the board's creation: the check only looks at the board.
  The sub monitor's picture (`-single_monitor` not needed: Unity sees one display) is not shown.
- **Matches.** In local mode the matching scene shows a debug menu (Single / Local / Global
  match, blank buttons); `-nomatchselect` picks the local match: the game hosts it, the lobby's
  timer fills it with COM players.
- **Test menu.** TEST opens it during the attract; TEST moves, SERVICE selects.

#### Rainbow Bomber Girl

Rainbow Bomber Girl (2022, `game.exe`, Unity 2017.2, Mono, 64-bit, Direct3D 11): its code is
managed (`Assembly-CSharp.dll`, the I/O board's `UsbIO.dll`). The cabinet's launcher
(BM-System) runs it with its system library's module handle (`-hp`); without it the game runs
as Unity started it, with its development stand-ins (`DefaultSystemImport_*`): free play, no
test or service switch, a watchdog that quits after a minute. The dump also has a BepInEx setup
(Unity Doorstop's `winhttp.dll`): the payload (`wal_konami64.dll`) takes that file's place
(`payload_install`, `dll_overrides: winhttp=n,b`): UnityPlayer imports winhttp, so the payload
loads before any of the game's code; its one import (`WinHttpGetIEProxyConfigForCurrentUser`) is
forwarded to the system's. `bbg.rs`, `bbg_system.rs`, `bbg_io.rs`, `bbg_screen.rs`, `mono.rs`.

- **System library** (`bbg_system.rs`). The game binds its system interface by export name
  (`SystemImport_System`, ...: `GetProcAddress(module, name)` for each of a module's functions).
  Once the game has created `SystemImport` (its stand-ins), a payload thread attached to Mono
  replaces the System, Io, Consume and Entry modules by the game's own bindings, initialized with the
  payload's handle (`IFSystemImportBase.Initialize`), the backing fields set with
  `mono_field_set_value`. System: boot checks passed, the watchdog's lock function called at
  once and its unlock never (the stand-in calls both: the game quit after ~40 s), `IsAsia`
  (`WAL_KONAMI_REGION=asia`: the export version's English texts and pictures, where it has
  them). Io: test, service, coin (`IoGetBtnPress`). Consume: credits (a coin is one credit; a
  game `WAL_KONAMI_PRICE`, default 1, a gacha 1; `WAL_KONAMI_FREEPLAY=1`), PASELI not offered.
  e-Amusement coin, network, logs and test settings keep the stand-ins.
- **e-Amusement card** (`bbg_entry.rs`, Entry module). Started alone (not by BM-System), the
  game's card entry takes its debug path: its manager (`GameEntryStateManager`) is given the
  card in player 1's reader (`icca.rs`: `WAL_KONAMI_CARD_ID`, F4, a configured card in from the
  start) as `cardID` and `debugCardType` (NEWCARD / CONTINUE), the PIN screen
  (`GameEntrtyState_PassAuthentication.debugPass`, else 0123) the card's PIN, from the Entry
  exports (Unity's main thread, every frame of the entry scene). The entry state returned in
  the game's numbering (its enum has DATA_VER_ERR before END). A new card: terms, PIN twice,
  card number (skip), name: the player created, an empty record (the game's defaults). A known
  card: its PIN, the record (`EntryGetPlayerData`). A configured PIN (`WAL_KONAMI_CARD_PIN`) is
  typed by itself: the keypads' digits move each time, the screen's `OnNum` is called digit by
  digit (`mCurrentState`: PassAuthentication 6, PassRegist 7). The game saves through NetworkV2
  (stand-in kept: lobby, messages); at `EntryPlayerSaveEndNotice` the payload rebuilds that save
  (`ProcessPacketBridge.CreatePlayerSaveCard`, `Marshal.StructureToPtr`: the native layout) and
  applies it to the record: class experience, title, last girl, play count, win streak,
  headphone volume, girls opened (OR), each girl's experience (+ the experience won, the rank
  from `GirlRankData.GetRank`), chat set, skill deck, dress. Not kept: skills, dresses and items
  won, missions, events, titles won, chats, play records. Records: `dev/nvram/bbg/<card>.bin`
  in the run directory (`WALBBG1`, the PIN, the 19232-byte `READ_PLAYER_DATA`; layouts from
  Mono's own `Marshal.OffsetOf`). Ejected card: guest play. `WAL_SCREENSHOT=<s>`: Unity's
  `ScreenCapture` (tests: the composed picture is black in headless gamescope captures).
- **I/O board** (`bbg_io.rs`). UsbIO's `IoManagerMain` talks to the board on COM6 (System.IO.Ports:
  its ANSI `CreateFile` `DllImport`, resolved through Mono's `GetProcAddress`, opens no COM
  port: the board's boot fails at once). Every 10 ms the payload builds the board's 16 status
  bytes (UsbIO's `IoState`, bit fields from the most significant bit: stick channels 1 and 2,
  12 bits each, test / service / coin, byte 9: the three rows of three buttons, push buttons,
  headphone jack, the stick's button) and calls `IoState.SetDataArray` and
  `IoManagerMain.SetBtnState` (the board's packet thread's job), then marks the boot done
  (`m_BootStep` BOOT_SUCCESS_END). The game's default stick type (TYPE_2) reads the stick turned
  a quarter (X = 4096 - channel 2, Y = channel 1): the channels follow `m_StickType`.
- **Touch screen.** `TouchPanelManager`'s touches came from a cabinet library the game no
  longer has: the payload writes touch 0 (`arrPointerInfo[0]`: DOWN on the press, UP on the
  release, the position in the panel's coordinates: x 0..1280, y 0..-720 from the top), the
  pointer being a gun's or the mouse's position over the touch screen's place on the screen.
- **Screens** (`bbg_screen.rs`). The cabinet drives a portrait main monitor and a landscape touch
  screen mounted on its side as one 2160x1920 desktop; the game lays its cameras out for it (at
  the screen's own size its touch screen UI no longer fits its picture). UnityPlayer is shown a
  2160x1920 desktop (screen metrics, monitor info, the current display mode, its window's client
  and window rectangles, `WM_SIZE`, its maximized size), the game runs windowed
  (`-screen-fullscreen 0`, `Screen.SetResolution`'s full screen flag dropped: its internal call
  is wrapped at `mono_add_internal_call`), its window kept the screen's size, borderless
  (`WAL_WINDOW_SIZE=screen`, `WAL_WINDOW_POPUP=1`; every resize clamped at
  `WM_WINDOWPOSCHANGING`). The game draws into a 2160x1920 texture of the payload's own
  (`IDXGISwapChain::GetBuffer` / `ResizeBuffers` / `GetDesc` in DXVK's swap chain vtable), the
  swap chain's real buffers the window's size; before each `Present` the picture is drawn for
  the screen (shaders compiled with `d3dcompiler_47`, in a device context state of its own):
  the main monitor upright at the screen's height on the right, the touch screen turned back
  upright at the bottom left, above it the marquee of the dump's `bezel.png` stretched to the
  space left (`WAL_KONAMI_LAYOUT=main_left`: mirrored, no bezel; `raw`: the game's picture),
  a ring where the pointer is on the touch screen.
- **Input.** The real keyboard and mouse never reach the game's development keys: UnityPlayer's
  window messages dropped, raw input reports emptied, `GetAsyncKeyState` / `GetKeyState` 0.
- **Locale.** The game reads its data tables (CSV) with the user's number format: under a
  locale with a decimal comma (French) the game stopped at its start: `LC_ALL=en_US.UTF-8`.

### 6.3i Arcade PC (`crates/payload-arcadepc`)

PC-based arcade games without a cabinet I/O API to replace. System `arcadepc`, 64-bit payload
`wal_arcadepc.dll` installed as `xinput1_3.dll`.

#### Galaxy Rangers

`WXR.exe` (Unity 2019.4.10, Mono, 4 players, ENGLISH_NT_4P_V5.24.40411). The cabinet aims with
camera guns (`GUNSDK`: MindVision/JHCap cameras, `Calibrate.dll`) and a serial I/O board
(`BaseCom`: coins, the operator buttons, tickets). The dump's `Assembly-CSharp.dll` is a
community build (DemulShooter's "Modded Dump", MD5 860ed661…; the original and decrypted
assemblies are kept beside it) whose `ArcadeControls` class replaces both, configured by
`Controls.ini`: per player an XInput pad (`DllImport("xinput1_3.dll")`) whose left stick is the
aim as an absolute position (-1..1 over the screen, no dead zone, Unity's y up), RT shoots
(held: repeated at the weapon's rate), LB reloads, RB changes the weapon, START starts, BACK
inserts a coin (on their press); or a raw input mouse. `F2` opens the settings (`IntoSetting`),
the arrows browse them (down next, up previous, right/Enter increase or select, left decrease).

- **Pads (`pads.rs`).** Four pads always connected, from the virtual sticks: `lx`, `-ly` the
  left stick (the launcher's gun position), `trigger` RT, `reload` LB, `change` RB, `start`,
  `coin` BACK. A shot with the gun off the screen (`offscreen`, the gun's off-screen source on
  b6) is a reload, as the cabinet's guns. `XInputGetCapabilities`, battery, audio GUIDs answered;
  no keystrokes, rumble ignored.
- **Inputs from the launcher only (`payload-common`'s `input_filter.rs`).** The game reads the keyboard through Unity
  (window messages, raw input) and `ArcadeControls`' own `GetAsyncKeyState` polling of every key
  each frame and raw input thread (keyboard and mice). Wine's user32 functions are jumps through
  its win32u imports (`GetAsyncKeyState` → `NtUserGetAsyncKeyState`): hooked in user32's import
  table, every caller (UnityPlayer's imports, the Mono `DllImport`s) gets ours.
  `GetAsyncKeyState` / `GetKeyState` / `GetKeyboardState`: only player 1's operator keys (natives
  `menu menu_up menu_down menu_left menu_right` = F2 and the arrows, from test and the
  directions) are down; `GetRawInputData`: keyboard reports release no key (virtual key 0xFF),
  mouse reports move nowhere without buttons; UnityPlayer's `PeekMessage` / `GetMessage`:
  keyboard and mouse button messages become `WM_NULL`.
- **Early load.** Unity's input tries `xinput1_4.dll`, then `xinput1_3.dll`: the profile
  disables xinput1_4 (`dll_overrides`), so UnityPlayer loads the payload at start (before
  the Mono class's first call), its own XInput devices being our pads.
- **Display.** The profile's `Controls.ini` (`files`): 1920x1080 full screen (Unity's
  borderless full-screen window, scaled to the screen; the dump's is a 1280x720 window), every
  player on its pad (`AimSource=XInput`, no mouse). Unity's log: `Player.log` in the run
  directory (`-logFile`).
- **Not done.** Outputs (recoil, start lamps, life, ammo: DemulShooter reads them through its
  own Unity plugin), the operator's diagnostics overlay (F1), reloading `Controls.ini` (F5).

#### Top Gun Arcade / Quick Shot Arcade

SpiderZSoft's Top Gun ("BiuBiuGun", Unity 2019.3, Mono, 32-bit: the x86 payload
`wal_arcadepc32.dll`, installed as `xinput1_3.dll` too, xinput1_4 disabled), a portrait cabinet
(1080x1920) with one camera gun. Quick Shot Arcade is the American repack of the same game.

- **Dumps.** The original's `Assembly-CSharp.dll` is encrypted (decrypted by its packed
  `SpiderZSoft.exe`, which exits under Wine); the Quick Shot repack's (a Batocera Wine-prefix
  image, game in `drive_c/Quick Shot Arcade.pc`) is decrypted, with its `Main` changed to a
  608x1080 window. Both dumps are built from it, the repack's launcher, overlays and scripts
  removed, the executable renamed (`TopGun.exe` / `TopGun_Data`, `QuickShot.exe` /
  `QuickShot_Data`: Unity names the data folder after the executable), and `Main`'s
  `SetResolution(608, 1080, false)` patched back to `SetResolution(1080, 1920, true)` (IL at file
  offset 0x144A3: `20 38 04 00 00 20 80 07 00 00 17`).
- **Portrait screen (`WAL_DESKTOP_SIZE=1080x1920`, `payload-common`'s `desktop.rs`).** Unity
  makes no window taller than the desktop (at 1080x1080 the UI, laid out for 1080x1920, was
  cut). The game's modules see a 1080x1920 desktop (`GetSystemMetrics`, monitors, work area,
  display modes) and their top-level windows are fitted onto the real screen (608x1080 at 656,0
  on 1920x1080, centered): Direct3D stretches the 1080x1920 back buffer into it. DXVK's
  `ResizeTarget` (`MoveWindow` from `dxgi.dll`) is hooked too, and the windows are subclassed:
  Unity's procedure puts its 1080x1920 back in `WM_WINDOWPOSCHANGING` and `WM_GETMINMAXINFO`
  (Wine's X size hints: the window manager kept the window 1080x1920), fitted again. Gun
  positions are mapped back (`desktop::from_screen`).
- **Top Gun: the cabinet hardware (`topgun.rs`, `WAL_ARCADEPC_BOARD=syfire`).** The dongle
  `Dog_Ch.dll` (cdecl `open_dog`, `do_something([0,1])` → `[1,0]`) and the SY Fire I/O board on
  COM1 (38400 bauds, Mono's `SerialPort`): board → PC `B5 B6 len cmd data.. sum` (cmd 3 coin,
  7 operator keys: bit 0 settings, 1 up/left button, 2 replenish, 3 down/right button, 7 refill;
  9 doors; 17 a shot at the game's pixels from the top left, (0, 0) off the screen; 6 tickets
  paid), PC → board `A3 A9 len cmd data.. sum` answered `4F 4B cmd`; cmd 5 (tickets to pay) is
  answered paid at once (else a ticket error). Mono resolves its `DllImport`s with
  `GetProcAddress`: hooked in `mono-2.0-bdwgc.dll`'s imports, the dongle and `SerialPort`'s
  kernel32 functions (`serial::replacement`) are ours. Settings: a short press of the settings
  key (held 3 s: refill all). Data: `D:\gametemp` → the dump's `NVRAM`.
- **Quick Shot: the repack's plugins (`demul.rs`, `WAL_DEMUL_PORT=33610`).** Its logo comes
  from a BepInEx plugin (`TopGunCanvasCheck`, `Overlays/QuickShotLogo.png`) that needs
  Argonlefou's DemulShooter plugin, which replaces the dongle, the board and the gun: the
  payload is that plugin's TCP client. Each read is one 37-byte packet: per player (4) the aim
  `x`, `y` (`f32`, the game's pixels, `y` from the bottom), bit masks of trigger, reload,
  action, weapon change, flags (bit 0 hide the crosshairs, bit 7 inputs from the packets); a
  shot off the screen aims at (0, 0). The coin and the operator buttons are the plugin's
  keyboard keys (`5`, `0`, arrows, Enter): natives `key_<name>` (`native_map`) posted to the
  Unity window as `WM_KEYDOWN`/`WM_KEYUP` marked in their `lParam`'s reserved bits, which
  `input_filter` lets through. Other DemulShooter plugins use other packet layouts (the
  Batocera `batocera-wine-guns` bridge lists them).
- **Crosshair.** The common crosshair option (`WAL_CROSSHAIR`, on by default in both
  profiles: the cabinet's camera gun has none) draws player 1's crosshair over the picture
  (`pointer_d3d11`, a ring with arms and a center dot).
- **Bezel (`WAL_BEZEL=<image>`, `payload-common`'s `bezel.rs`).** The image (GDI+, loaded at
  run time), fitted on the screen, is shown by four strip windows around the game's window
  (following it), none over the picture: a full-screen window behind the game was stacked
  above it by GNOME (black screen). Top Gun: `Layer.png` (the original dump's ReShade layer,
  its Gemini watermark removed); Quick Shot: `Overlays/Bezel.png` (the repack's).
- **Fonts.** The settings menu's texts use Unity's built-in `Arial.ttf`, the system's Arial:
  the registry names `arial.ttf` in `C:\windows\Fonts`, which held none (invisible texts). The
  launcher links the runner's fonts (`share/fonts`, as Proton installs them) there at each
  launch, the prefix's own kept.
- **Open.** Recoil and lamps outputs, a real gun on the box.

#### Happy Water Sprite II

SpyderZSoft's "SpriteT2" (yeruigame, Unity 3.5.6, Mono 2.6 `mono.dll`, 32-bit), two water guns
(analog aim, no trigger: the game opens a playing player's valve). "Monsters vs Water Sprite"
is a repack of the same game whose game code skips the repacker's start logo (`CLogo`, the
data folder's `logo1.png`), clears the credits at boot and draws its own loading logo (its
`sharedassets2.assets`) at 600x300. The dump is rebuilt from it without the repacks' BepInEx,
Doorstop, DemulShooter and launchers, with Happy Water Sprite II's `sharedassets2.assets` (the
Water Sprite 2 logo) and `WaterSprite2.exe` (the save path follows the executable's name).

- **Board (`commking.rs`, `WAL_ARCADEPC_BOARD=commking`).** `CommKingDeviceManager` on COM1,
  19200 bauds, the game's own overlapped kernel32 calls (`DllImport`, through Mono's
  `GetProcAddress`: `mono_imports.rs`, `mono.dll` too). Frames `AA len cmd data.. xor 55`
  (`len` = data + 2). Answered: online (1), ID (2), valve (8, player) and pump (9) receipts, water
  level (0x0B: normal), tickets (4 on: 5 player 1 every 150 ms). Sent (`serial::push`, which
  completes the game's pending `WaitCommEvent`): coins (3), keys (0x0E/0x0F: 0 start P1 / its
  big gun, 1 start P2, 2 set, 3 select (the system menu: set enters, select moves), 4..8),
  aim (0x0A: x1 y1 x2 y2 big endian, 40 + 900 * position, y from the top).
- **Calibration.** The game maps the aim through 13 points (sys.dat, the system menu's
  PositionCorrection): the dump's are 900 times each point's place, (0, 0), (450, 0), ...
  (225, 225)..., for both players.
- **Dongle and registration.** HASP HL (`hasp_windows_96625.dll`, the payload installed under
  that name and loaded by `wal-loader`): login, the read/write file (`000` + the text the game
  checks), the session's serial. The game's registration (PlayerPrefs `tmp1`..`tmp5`, MD5s of
  `xbly`, a GUID, the board's ID and the serial; its MD5 starts at 0x67452201) is written by the
  payload at start; Unity 3.5's PlayerPrefs strings are REG_SZ. `ExitWindowsEx` ignored.
- **Display.** 1920x1080 full screen (Direct3D 9); the game shows each gun's aim.

#### Mech Tornado / Fire Hero

ridong's "jixiesheqiu" (Unity 2017.4, Mono `mono.dll`, 32-bit), its I/O DLL `gameport.dll`
(MFC, a serial board behind a C++ object). The dump is rebuilt without the repack's BepInEx,
Doorstop and DemulShooter; the game's ini (`d:\jijiasheqiu.ini`: settings, calibration,
bookkeeping) is on the cabinet's `D:` (the dump's `D` folder).

- **Board (`gameport.rs`, `WAL_ARCADEPC_BOARD=gameport`).** The game's `dllInstance` imports
  the DLL's flat C API (cdecl, the object `GetInstance` returns as first argument): the payload,
  installed as `mecha_Data/Plugins/gameport.dll` and loaded by `wal-loader`, answers them through
  Mono's `GetProcAddress` (`mono_imports.rs`, for that module only): `init` 1, coins buffered per
  player (`GetBufferCoin<n>p`, `SubBufferCoin<n>p`), start keys, the guns' two buttons
  (`Get<P>Frie1/2`: one the laser gun, both the water), the operator's setting / left / right /
  ticket keys, the aim as 10-bit ADC readings (`GetWadc<n>pX/Y`, `Get<P>WadcX/Y`), every other
  getter 0 (no error, no warning), every setter (lamps, motors, pump, tickets) ignored.
- **Aim.** x 1 + 1022 * x, y 1 + 1022 * (1 - y) (0 is ignored); the game maps it through four
  corners per gun (the ini's `gun`, `sgun`, `sdgun` points): the dump's are (1, 1023),
  (1023, 1023), (1, 1), (1023, 1); in laser mode two points (`lgun`: (1, 1023), (1023, 1)).
- **Fire Hero** (Mrcq "xiaofang", same codebase, Unity 2017.4, 64-bit: the payload is
  `xinput1_3.dll`, xinput1_4 disabled, and the dump keeps its `gameport.dll`, whose functions
  Mono resolves to the payload's; every function of the module answered, its camera's
  `OpenCam`, `ShowCamWnd` included). Two water cannons: one button the water, both the bomb.
  The repack's game assembly (ini beside the game, English forced, the serial warning hidden)
  calls a community mod (`HeroFireInputs.dll`, its TCP inputs unused: the hardware path, the
  keyboard and mouse filtered); its backups, script and logs removed, `FireHero.exe`. The
  calibration corners are in the dump's `xiaofang.ini`.
- **Cabinet.** Mech Tornado's ini: laser mode (`mode=2`, the user's choice; 1 water: one button the
  laser, both the water; 0 the ball machine, 2 players), 4 players (`playernum=4`). The game
  draws each gun's crosshair.

#### Mech Dinosaur / Wisdom Zombies

JxSoftWare's "RobotDragon" and "ShotZembies" (Unity 2017.2, Mono `mono.dll`, 64-bit: the payload
as `xinput1_3.dll`, xinput1_4 disabled), four players: guns on pivots (Mech Dinosaur) or water
guns that shoot while their player plays (Wisdom Zombies). The dumps are rebuilt without the
repacks' BepInEx, DemulShooter, dgVoodoo and launchers; the databases (`D:\SettingData.db`:
settings and the guns' calibration, identity; `AcountData.db`, `RankData.db`) on the cabinet's
`D:`; `Game.json`'s per-seat gun angles zeroed (a skew for the cabinet's physical guns).

- **Board (`jxboard.rs`, `WAL_ARCADEPC_BOARD=jxboard`).** `PortManager` on COM1 (`Game.json`:
  115200 bauds), Mono's `SerialPort` (`mono_imports.rs`). Frames `3A len data[len] crc 3B`,
  `data[0]` the command, the game's CRC (CRC-16/MODBUS's table, bytes swapped at each step,
  from 0xFFFF; checked against the game's own frames). The board's command 1 (40 bytes) answers
  each read (at most every 8 ms): 24 key bits (0..3 triggers, 4..7 starts, 19 the water level
  fine, 20..23 menu, OK, up, down: Wisdom Zombies reads up and down the other way, its
  profile's `native_map`), 8 axes (x, y per player, big endian, 0..4094, y up), tickets left
  (0), coins since the last frame. The PC's frames (lamps, motors, tickets) are ignored.
- **Crosshair.** The games draw no gun cursor in play: the common option (Direct3D 11), each
  player's in its color (2 blue, 3 green, 4 yellow) while its gun moves.
- **Maps.** The map select unlocks the maps as the player passes them
  (`SelectMapManager.ShowPassLevel`: `OpenLocked(1..4)`): the dumps' assemblies open all of them
  (each call's `ldc.i4.1/2/3` patched to `ldc.i4.4`; file offsets: Mech Dinosaur 0x5977B,
  0x5978E, 0x597AD; Wisdom Zombies 0x3FBCB, 0x3FBDE, 0x3FC17).

#### Top Gun 2

JXCompany's "ShotRedLight" ("Top Gun 2: War of Gun", V2.0.5_20250325, Unity 2017.2, Mono `mono.dll`,
64-bit: the payload as `xinput1_3.dll`, xinput1_4 disabled), a portrait cabinet (1080x1920)
with two guns seen by a camera. The dump is rebuilt without the repack's BepInEx, DemulShooter
plugin, Doorstop and ReShade (`dxgi.dll`, its shaders and presets), and the copy of the game's
assembly (`Managed/Original.rar`, the same file); the executable renamed (`TopGun2.exe` /
`TopGun2_Data`); the databases (`D:\SettingData.db`: settings, English; `AcountData.db`,
`RankData.db`) on the cabinet's `D:`.

- **Board (`jxboard.rs`, `WAL_ARCADEPC_BOARD=jxcamera`).** Mech Dinosaur's JX board, two
  players, its keys at other bits (player 1: trigger 0, left 1, right 2, weapon change 3, start
  4; player 2: start 5, trigger 6, left 7, right 8, weapon change 9; menu, OK, down, up 20..23:
  up and down swapped in the profile's `native_map`). The left and right buttons choose the
  modes and maps.
- **Dongle (`softkey.rs`).** `GameMain.CheckKey`: a "SoftKey" USB HID dongle (vendor 0x3689,
  product 0x8762) found with `SetupDi*` (ANSI) and `HidD_GetAttributes`, its EEPROM read with
  feature reports (`HidD_SetFeature` report 2: command 0x12, address, length, password;
  `HidD_GetFeature` report 1: status 0, the bytes): the length at 0, then `JXKJ88188188123`.
  Its `DllImport`s are the payload's (`mono_imports.rs`), `CreateFileA` and `CloseHandle`
  chained to the serial ports' replacement (Mono's `SerialPort` asks `CreateFileW`).
- **Camera guns (`jxcamera.rs`).** A camera over the screen (OpenCV's blob detector on a
  `WebCamTexture`) finds each gun's spot, mapped to the screen by `Game.json`'s `Srn*`
  settings: `WebCamTextureToMatHelperExample.GetSrcPos(i)` (the weapons' aim, Unity's pixels,
  y up) and `GetHPos(i)` (from the center: the name entry's cursors) are replaced
  (`Mono::replace`) by each player's gun on the picture. Unity 2017's Mono returns a
  `Vector2` in a buffer of the caller's, its address in RCX before `this` (RDX), the index in
  R8. The camera is never opened (none on the box): `WebCamTextureToMatHelper.Initialize()`
  and the `VideoCapture` settings (`SetCapture`, `SetNormalCapture`, `GetExposure`) do
  nothing.
- **Display.** `WAL_DESKTOP_SIZE=1080x1920` (the game's `SetResolution(1080, 1920, true)`),
  the common crosshair for both guns (the cabinet's guns have no sight; `pointer_d3d11`'s
  `more_players`: player 2's in blue), `WAL_BEZEL=bezel.png` (the repack's ReShade layer, its
  corner mark removed) with `WAL_BEZEL_FIT=1` (its opening, wider than the picture, fitted to
  the game's window). The window not managed (`WAL_DESKTOP_UNMANAGED`, `WAL_DESKTOP_ACTIVE`: a
  desktop's top bar pushed it down), so the payload is loaded at the start (`payload_loader`,
  `wal-loader64.exe`: before Wine's X11 driver), Unity's window messages filtered once
  `UnityPlayer.dll` is loaded.
- **Landscape (`WAL_UNITY_LANDSCAPE=1`, the profile's default; "0": the cabinet's portrait;
  `payload-arcadepc`'s `topgun2_landscape.rs`, the game's level test in `jxcamera.rs`).**
  This dynamic display patch is private to Top Gun 2 (`WAL_ARCADEPC_BOARD=jxcamera`);
  other ArcadePC games use their standard bezel behavior.
  The levels full screen on a 16:9 screen, not stretched; the menus, attract and loading
  screens as on the cabinet, a portrait column in the bezel. Before the common start, the
  portrait setup is undone (`WAL_DESKTOP_SIZE`, `WAL_BEZEL`, `WAL_BEZEL_FIT` removed from the
  environment, the bezel's image kept). `Screen.SetResolution(int, int, bool)` is replaced:
  the screen's size, full screen (the 4-argument overload, compiled: `Mono::compiled`); the
  cameras keep their vertical field of view, the 3D scenes take the wider aspect. The UI
  canvases are constant pixel size, laid out on 1080x1920 around the screen's center (at 1080
  high the levels' scores, time and messages were off the screen): `CanvasScaler.
  HandleConstantPixelSize`'s IL (patched before its first compilation) passes `Screen.height
  / 1920` to `SetScaleFactor` (1 on the cabinet's screen), the portrait layout in the screen's
  middle. The bezel is drawn on the game's picture (`images_d3d11.rs`): the image's parts
  left and right of its opening against the column (9:16 of the height), at the screen's
  height, black beyond; hidden in the levels: `GameMain._State` (the singleton
  `MonoSingletonManager<GameMain>.instance`) PLAYGAME, PAUSEGAME, GAMEOVER, ACCOUNT or
  PLAYERRANK, and no scene loaded for 1.5 s (`LoadManager.Instance.IsLoading`: the level's
  state is set as its loading screen shows, the screen hidden a second after the load).
  Headless: attract, select and loading screens in the bezel, the level full screen with its
  scores, time and "Free Play" lines, aim and hits.
  Tried on Top Gun Arcade (2026-11-05): its canvases are constant pixel size too, but its
  stages' 3D cameras render to a texture shown in the portrait UI and its targets are UI
  elements: the play stays a portrait column (the UI's red background beside it), not kept.

#### Zombie Crisis

SpiderZSoft's "zombie" (Unreal Engine 4.25, 64-bit, `zombie\Binaries\Win64\ZombieCrisis.exe`,
`spiderzsoft.exe` renamed),
two guns. The dump is rebuilt without the repack's launcher, its shipping exe and debug files,
the HASP runtime, the camera tracker's tools and the crash reports; the game's `GamePort.dll` is
the payload.

- **Board (`zombiecrisis.rs`, `WAL_ARCADEPC_BOARD=zombiecrisis`).** The game's
  `ADllActorGameport` loads `GamePort.dll` and calls its only export, `GetInstance`: a C++
  object used through its 113 virtual functions (`this` first). The payload (installed as
  `zombie/Binaries/Win64/gameport.dll`, loaded by the game) answers `init` 1, the coins
  buffered per player (got, subtracted, cleared), the start keys, the guns' `Frie1` (the
  trigger: the level select's cards fill as they are shot; player 4's is slot 77) and `Frie2`
  (the reload; a shot off the screen), the aim in the screen's pixels (1920x1080, top left 0), the operator's
  setting / left / right keys; every other slot (lamps, tickets, motors, the camera) 0.
  Presses are latched until the game reads them.
- **Calibration.** The game maps the aim through six points per gun (the service menu's
  hardware adjust; `Saved/savegames/uiback.sav`: `arr_gun60`, `arr_gun61`, `Vector2D`s: top
  left, middle, right, then the bottom row): the dump's are the screen's own (0, 0), (960, 0),
  (1920, 0), (0, 1080), (960, 1080), (1920, 1080), the aim unchanged. The game draws each
  gun's sight.

#### Skull of Shadow

The "Boys" cabinet ("海盗传说", Unity 2021.3, Mono `mono-2.0-bdwgc.dll`, 64-bit; the repack's
`PirateWar.exe` is a stub calling `UnityPlayer.dll`'s `UnityMain`, the game code decrypted),
four guns. The dump is rebuilt without the repack's BepInEx, DemulShooter plugin, launcher and
logs; its `TopData.db` (SQLite) holds the settings and the guns' aim calibration. English:
`Value_Language` 0, and 0 the default `StreamingAssets/Top/TopMenu1.ini` applies at each start
(the dump's was 1, Chinese).

- **Board (`boys.rs`, `WAL_ARCADEPC_BOARD=boys`).** `Top.Modul.Uart.A` (`TopUart.ini`
  `UartType 1`) through `BoysUSB.dll` (hidapi), resolved by Mono's `GetProcAddress`: 32-byte
  reports, `AA`, the inputs at their `TopUart.ini` places (bit n: `1 << (n - 1)`), the frame
  count at 30, the complement of the sum of the 31 bytes before at 31. Byte 1 the operator's
  keys (up, right, left / service coin, menu / down), byte 2 the coins, 3 the triggers, 4 the
  start keys (player n: bit 8 - n), byte 10 the lasers seen (`GunShot`). The PC's reports
  (lamps, motors, tickets, the lasers' timing, `GameState`) are ignored.
- **Gun camera.** The cabinet films the screen (`JHCap2.dll`, 320x240 grey): each gun's laser
  spot is found when the board says its laser is on, undistorted (the lens's fixed model),
  mapped through `Boys/ConfigGun3.ini`'s screen corners, then through the service menu's
  five-target calibration. The payload's camera answers black pictures (no camera error, the
  Unicode `...W` names Mono asks first included); the tracking of a laser seen
  (`Boys.CamGun3.GunLogic.ProcessRayTracking`) is replaced (`Mono::replace`, once the game's
  `GunLogic` exists) by the payload's: every gun's place on the picture (0..1 from the top
  left) stored where the spot found goes (`RayPointTread`, seen: `IsGetRayPoint` 0.3 s), the
  board reporting player 1's laser on all the time. The dump's calibration
  (`UartMouse_5_<player>`: the targets at 25 % / 75 % of the screen, scale 0.5:
  X 250 750 500 250 750, Y 750 750 500 250 250) maps it unchanged.
- **Dongle.** The developer's switch `C:\Boys` (`HASP.EnvConfig.IsBoys`: no retool request,
  unlimited time): the payload creates it.

#### Hot Shots Fire Rescue

Dacheng's "UAF" framework (`FireHero.exe`, Unity 2019.2, IL2CPP, 32-bit: `GameAssembly.dll`,
the 2022-11-23 v3.3), four water cannons. The dump is rebuilt without the repack's launcher
(memory patches: dongle, keyboard and mouse controls), its scripts and its board trace.
IL2CPP resolves the game's `DllImport`s with `GameAssembly.dll`'s `GetProcAddress`, hooked
like Mono's (`payload-common`'s `mono_imports.rs`). The input places are scene data, read
from the live `UAF_ControlManager` (Il2CppDumper's `dump.cs` offsets).

- **IO board (`uaf.rs`, `WAL_ARCADEPC_BOARD=uaf`).** `io_board.dll`: `openIOBoard` 0
  (opened), `readIOBoard` a 32-byte report the game copies as is (`UAF_Board.UpdateIO`; an
  input is `dataReceived[byte] & bit`), `writeIOBoard` (lamps, motors, pumps, tickets)
  accepted. Byte 2 test 0x20, service 0x40, repair 0x80; byte 3 coins P1 0x01, P2 0x02,
  starts P1 0x40, P2 0x80, the tank's level switches (0x04 low, 0x10 normal, 0x08 high:
  filled 0x14, else "Add Water"); byte 29 coins P3 0x01, P4 0x02, triggers P1..P4 0x04 0x08
  0x10 0x20, starts P3 0x40, P4 0x80. The control board (`control_board.dll`) is not used.
- **SuperDog** (`api_dsp_windows.dll`, stdcall: each function pops its arguments): logged
  in, data file 65524 zeros: `CheckDog` reads a perpetual licence.
- **Aim.** The cannons' potentiometers (bytes 8..24) go through a 13-point grid calibration
  (`Save.ini`, bytes shifted by 7); `UAF_ControlManager.MoveGunController` (RVA 0x42E910,
  prologue checked) jumps to the payload's: the target is the cannon's place on the picture
  in the game's centered pixels (x -960..960, y -540..540 up), its "moved" flag set. The game
  draws each cannon's target ring.
- **Encoding.** `UAF_DataManager.Awake`'s `Encoding.Default` throws (IL2CPP has no code page
  encoding but UTF-8, `CP1252` or `CP936` alike): caught by the game, as on the cabinet.

#### Bullseye Crack Shot

UDC's portrait gun game (Unity 2019.4, Mono `mono-2.0-bdwgc.dll`, 64-bit), one gun. Its
`Assembly-CSharp.dll`'s method bodies are encrypted on disk; the game's own runtime decrypts
each body when it parses its header (the image in memory stays encrypted). A readable copy for
study: every method's IL through Mono's `mono_method_get_header` (the runtime's decryption),
patched back into the file at its body (all 4369 bodies, the headers unchanged).

- **No board.** The dump's game never opens its board (`SerialPortComm`: `$`-prefixed 10-byte
  ASCII frames, `@` separated: `$A5` the trigger, `$A6` the operator's keys, `$Z5` the gun's
  place, `$B5` the coins) and runs the developer's keyboard and mouse mode
  (`GameData.KeyBoard`, `InputCtrl.Update`): the left button shoots at the mouse, `1` inserts
  a coin, `U` the settings, `Y` their menu, `]` back, `A` / `S` / `D` left, OK, right. The
  dongles (SuperDog, HASP) are not checked.
- **Payload (`bullseye.rs`, `WAL_ARCADEPC_BOARD=bullseye`).** The gun is the mouse: its place
  on the window's picture (client pixels) posted as `WM_MOUSEMOVE`, the trigger as the left
  button, the keys posted (`input_filter`: `post_mouse`, marked in `wParam`; `own_mouse`: the
  real mouse's moves dropped too, UnityPlayer's `GetCursorPos` answering the posted place and
  its `SetCursorPos` ignored, since Unity reads `Input.mousePosition` with `GetCursorPos`).
- **Display.** The game asks a 450x800 window (`CompanyLogo`: `Screen.SetResolution(450, 800,
  false)`), but its UI effects (the shots' trails, sparks, the screen's cracks:
  `GameUI.ShowFire`, `KillLife`) are placed at screen pixels on a 1080-wide canvas: off their
  place at any other width. The game runs on a 1080x1920 desktop (`WAL_DESKTOP_SIZE`, fitted on
  the screen) and `Screen.SetResolution(int, int, bool)` is replaced (`Mono::replace`, the
  overloads picked with `mono_method_desc_search_in_class`): the same aspect fitted on the
  desktop's height, full screen (Unity makes no window taller than the real screen: windowed,
  1080x1200 on a 1920x1200 screen). The dump's cabinet art goes around it
  (`WAL_BEZEL=Bezel.png`, converted to RGBA: Wine's GDI+ does not read its palette; the
  bezel's `GdiplusStartupInput` laid out as its C struct, 64-bit included), with the common
  crosshair (the game draws none).
- **Dump.** Rebuilt without the repack's launchers (portrait bezel, cursor), its injected
  helpers (`BullseyeTrace`, `BullseyeOutputs`, Harmony, MonoMod) and the runtime's archive.

#### Frenzy Express

Uniana's scooter game (2001, `xwin.exe`, OpenGL, 32-bit): a handlebar, a brake lever and two
pedals the player pushes by turns. The dump is a community repack whose `xio.dll` (the I/O
library, rebuilt with VC140) reads the keyboard with `GetAsyncKeyState`; its `boot.exe` is a DOS
stub, `_Frenzy Express GameFiles/` the repacker's leftovers.

- **Payload = `xio.dll` (`xio.rs`, `WAL_ARCADEPC_BOARD=xio`, `payload_install`, x86 build).**
  `xwin.exe` imports a C++ class `XIO` (thiscall methods by their MSVC names: the x86 build adds
  `xio.def` to the xinput exports) and reads exported bytes after each `update` (once per
  16 ms tick, then its game logic): `g_bKeyImm` keys held and `g_bKeyExc` keys pressed since
  the last update (bit 0 start, 1 service, 2 test, 3 coin, 4 left, 5 right), `g_bHandle` the
  handlebar (0 left, 0x80 center, 0xFE right), `g_bBrake` (0x80 half, 0xFF full), per pedal its
  position change (`g_bLAccelDif`), whether it grows (`g_bLAccel`) and its position
  (`g_bLAccelEnd`). The game drives with the change of the pedal it expects next and switches
  pedal when the other one moves; its demo writes these bytes (exported data, writable).
  The game never reads the `XIO` object (16 bytes it allocates).
- **Inputs.** The pedals behave as the repack's keys: held, a pedal goes down 2 per update (to
  0xFE), released it comes back 2. `pedal` (b1, or `accel` past a quarter) presses them by turns
  (6 updates each, 18 at a light `accel`); `pedal_left` / `pedal_right` (b3 / b4) one each.
  The left stick steers (absolute), the d-pad moves the handlebar 0x20 per update (back to the
  center released) and is the left / right selection keys, as is the stick past half way.
  `brake` (b2) full, `brake_half` (b5), the `brake` axis analog. Real keyboard and mouse
  filtered (`input_filter` on the executable's messages).
- **Boot calibration (profile `WAL_PATCHES`, applied by the payload).** Every boot calibrates
  the handlebar (center, RIGHT, LEFT, release) then the brake (untouched, pulled fully,
  release): each prompt lasts 300 frames (5 s) and the value is read when it ends; "ERROR THE
  STEERING WHEEL" then "DEFAULT SETTING" unless left < right. The readings are patched to the
  payload's full range (handlebar 0xFE right, 0x00 left; brake 0x00, 0xFF) and the prompts to
  30 frames: no error, the title in about 22 s instead of 45.
- **Flow (headless):** calibration, hardware check, title, 2 coins a credit, START: how to
  play, player select (the handlebar), START, costume select, pedal select, intro, the race
  (about 54 km/h with `pedal`); test: the operator's menu (left / right, START).
- **Music.** `xshow.dll` plays `show/*.mp3` through DirectShow graphs and loops them with
  `SetPositions(0)`: hung on GE's winedmo parser until the runner hotfix
  `winedmo-parser-rewind-after-eos` (§5.3).
- **Force feedback (`setSteeringBar`, `setVibration`, game code at `0x41d250`).** The
  handlebar's motor takes a code every frame of a race: even codes push the handlebar to the
  right, odd ones to the left, the force growing every two codes (`0x06`/`0x07` the weakest,
  `0x16`/`0x17` the strongest, 9 steps; `0` none). The game centers the handlebar with it (left
  of the middle `0x0A`..`0x16` by the angle, its steps closer together with the speed: seen
  `0x14`/`0x16` with the handlebar at `0x1C`, `0x15`/`0x17` at `0xE4`), jolts it on hits (`0x17`
  then `0x16` for 100-300 ms) and shakes it (odd and even codes in turn each frame, `0x06` to
  `0x13` by the speed). Sent as player 1's constant force. `setVibration(mode, on)`: `mode` 3
  off, its bits 0x04 / 0x08 the race's two vibrations (`7`, `0x0B`), both (`0x0F`) the test
  menu's, `on` the operator's vibration setting: 60 % for one bit, full for both
  (`FFB_VIBRATION`). Not felt on a wheel; `WAL_ARCADEPC_FFB_LOG=1` logs the codes.
- **Not done.** Lamps (accepted, ignored).

#### Hog Wild

Uniana's police car chase (*Hog Wild: Chase Up!!*, 2003, `bin/Racing.CRK.exe`, Direct3D 8,
32-bit; the "neoFT3D" engine's `ft3d_*.dll`): a steering wheel, accelerator and brake buttons, a
gear lever, a view button. The dump is a community repack: its executable is cracked (the boot's
checks bypassed), its `Interface.dll` a wrapper reading the keyboard in front of the original
(`Interface.ORI.dll`), its `D3D8.dll` / `DDraw.dll` dgVoodoo (hidden: DXVK's Direct3D 8).

- **Payload = `bin/Interface.dll` (`interface.rs`, `WAL_ARCADEPC_BOARD=interface`,
  `payload_install`, x86 build).** The game imports the C++ class `CInterface` (thiscall
  methods by their MSVC names: `interface.def`, merged into the x86 build's exports), and
  `ft3d_GameEngine.dll` reads its fields inline (the handle's center and limits): the payload
  forwards the 17 methods the game imports to the dump's original library, the object stays
  its own. That library drives the cabinet's board on the parallel port through the PortTalk
  driver: its port routines (`Inputb` 0x15f0, `Outputb` 0x1650) jump to the payload's and
  `OpenInterface` (0x1280) answers 1 without the driver (their first bytes checked: another
  build is left alone, logged).
- **Board (by the control register written before a read of the data port 0x378).** `0x24`
  buttons A, `0x2E` buttons B (a bit at 0 = pressed), `0x26` the protection check (0: the
  cabinet's), `0x2C` the next bit, MSB first, of the handle's ADC0831 (a conversion started by
  the chip select, data bit 2); `GetADC0831Value` gives the reading minus 0x80 (right positive,
  the I/O check's -120..120). `Input_Type` 0..10: coin (A 0x80), start (A 0x04), service (B
  0x04), test (B 0x08), accelerator (A 0x40), gear high (B 0x02), gear low (B 0x01), brake (B
  0x10), view change (A 0x02); 9 and 10 are not read. Lamps (siren, start, view), the handle's
  motor and the vibration are written to the data port: ignored.
- **Inputs.** The left stick steers (the d-pad's left / right fully), b1, the d-pad's up or the
  accelerator pedal past a quarter accelerates, b2, the d-pad's down or the brake pedal brakes,
  b3 / b4 the gears (the game shifts by itself), b5 the view. Real keyboard and mouse filtered
  (`input_filter` on the executable's messages: it also reads the arrows, Enter and the keypad
  with `GetAsyncKeyState`).
- **Patches (profile `WAL_PATCHES`, applied by the payload).** The boot's protection reads C:'s
  volume serial number and label (`GetVolumeInformationA`, 0x433e8c; a result the cracked
  executable ignores): the call never returned in Wine (the main thread waited in
  `GetVolumeInformationW`, the screen black), it is skipped (`add esp, 0x20; xor eax, eax`).
  The executable builds its menu inputs from the keyboard and the board, the handle's menu
  moves from `main_GetHandleValue`'s result: the cracked build stores 0 there (0x433be4
  `mov [esi+0x10], ebx`), its menus moved on the arrows only; the reading is restored
  (`mov [esi+0x10], eax`): turning the handle selects (repeating faster the further it is
  turned), the accelerator confirms.
- **Picture.** The 640x480 full-screen device made windowed (`WAL_D3D9_WINDOWED_SIZE`) in a
  borderless window the size of the screen's centered 4:3 rectangle (`WAL_WINDOW_SIZE=aspect`),
  black sides (`WAL_BEZEL=black`). `ftu_GameWin.dll` sets style 8 on its shown window: no longer
  visible to Wine, the bezel's strips never found it; `WAL_WINDOW_POPUP`'s `SetWindowLong` hooks
  now cover the game directory's DLLs and keep `WS_VISIBLE`. Not managed by the window manager
  (`WAL_DESKTOP_UNMANAGED`): GNOME's top bar pushed the full-height window 32 pixels down.
- **Flow (headless):** warning, Uniana logo, attract (demo replay, title, rankings), FREE PLAY
  (the dump's `mainmenu.cfg`), START: how to play, player select, map select, the chase (auto
  gearbox, ~140 km/h); TEST: the operator's menu, I/O check (handle, other inputs, lamps).
- **Not done.** Force feedback: the motor bytes (a centering spring by the handle's position,
  vibration and collision levels: a low nibble with a direction bit) are not decoded.

#### Wasteland Racers 2071

DND Arcade's racer (`Arcade.exe`, Direct3D 8, 32-bit, dump root), its menus in scripts
(`Data/Menu/Main/main.dsf`), its cabinet a force feedback wheel and pedals on a serial board,
up to 8 linked cabinets.

- **Payload = `SDC2.dll` (`sdc2.rs`, `WAL_ARCADEPC_BOARD=sdc2`, `payload_install`, x86
  build, `payload_loader`).** The game loads the board's library (cdecl exports by name,
  `sdc2.def`) when `Inputs.xml`'s `UseForceFeedbackWheel` is 1 (the profile's `Inputs.xml`).
  `Init(port)` 0, `IsConnected` 1 (else "Force feedback board disconnected", the game ends);
  `GetAxisData(axis)` `(raw - 32767) / 32767`: 0 the wheel (used as is), 1 gas, 2 brake (read
  as `1 - value` and scaled by `Inputs.xml`'s `Min/MaxAxisY/Z`: the profile's 1..2, released
  0, pressed -1; `Min/MaxAxisX` must be in range, -1..1, or "Calibration values out of
  range"); `GetDigitalIn` 16 buttons active low (0 boost, 1 camera, 2..5 cheats, 7 gear, 8
  coin, 11 maintenance, 12 stop); `GetCoin`/`SetCoin`/`ClearCoin` the board's coin counter:
  the credits (free play's buttons set it to a game's price, the start takes it: a stubbed
  counter never started a game); the coin button adds one.
- **Force feedback.** The board's motor is a position servo: `SetForce` its strength
  (0..32767), `SetSteeringPos` the position it holds the wheel at (the effects of
  `Feedback Parameters.xml`: the road's cracks move it +-4500 every 27 ms at strength
  10000). Played as a constant force toward that position from the wheel's reading (full at
  8192 away), every 10 ms on change.
- **Link.** The socket of the cabinets' link (UDP port 2070) is bound with a length the game
  never sets: Windows reads the 16 bytes of the address, Wine copied that many and crashed
  (patched to 16, 0x2ed42). A game starts once the link has elected a host: the request goes
  to 255.255.255.255 and the cabinet answers its own, which Linux does not deliver back to the
  sender ("FINDING SERVER..." forever): the address string is 127.0.0.1 (0x2fd0b8), one
  cabinet.
- **Loading.** The map's object loader presents its loading bar after each object: under
  the 60 fps limit (`WAL_D3D9_MAX_FPS`) the load lasted minutes behind a full bar, the window
  not answering (GNOME's popup); no limit (the game times itself). `WAL_D3D9_WINDOWED_SIZE`
  broke its partial presents (the race drawn in the bar's rectangle): the profile's
  `D3DLocalConfigData.txt` makes the game draw 1920x1080 (the dump's 2560x1440), in a
  borderless screen-sized window.
- **Attract movie** (`attractMode.avi`, MPEG-4 in a windowless VMR-9, `RepaintVideo` every
  frame): Wine's VMR-9 used its device from two threads without `D3DCREATE_MULTITHREADED`,
  DXVK crashed ~12 s in: runner patch 0112 (GE branch `quartz-vmr9-multithreaded-device`).
  Start skips it.
- **Inputs.** Left stick / wheel steers, b1 or the gas pedal accelerates, b2 or the brake
  pedal brakes, b3 boost (start too), b4 camera, b5 gear, test the maintenance menu,
  service stop; keyboard arrows as axes, full in 0.5 s. Quick start: start (movie), start,
  start (car), left (LOW motion), start.
- **Flow (user):** movie, title (free play), car, track, motion select, loading (~15 s),
  race.

#### Polar Wars

Maiqiang's "JiDiDaZhan" (Unity 5.6, Mono `mono.dll`, 32-bit, `UnrealGame/JiDiDaZhan/` below the
dump root: `polar-wars.windowsloader`), a two-player ball cannon cabinet on the "UnrealIO"
board (`CommSetting.ini`: 32-bit protocol over USB).

- **Board (`unrealio.rs`, `WAL_ARCADEPC_BOARD=unrealio`).** `UnrealIO32.CommLogicMain` talks
  to it through `UnrealHid.dll` (cdecl `CreateInstance`, `Open`, `Close`, `Read`, `Write`,
  `SetReadTimeout`, `Release`): the payload, installed as
  `UnrealGame/JiDiDaZhan/JiDiDaZhan_Data/Plugins/UnrealHid.dll` and loaded by `wal-loader`,
  answers them through Mono's `GetProcAddress` (`mono_imports.rs`, that module only). One
  exchange = a 32-byte `Write` (PC `F5`: lamps, motors, tickets, sum) then a 32-byte `Read`
  (0 = done; board `FA`, sum): byte 1 the operator keys (setting / menu down, left, ticket /
  right, up), 2 a coin per player per answer, 3 / 5 a ticket / capsule paid, 7..22 sixteen
  ADC bytes (each gun's x, y as 16-bit big endian), 23..26 the 32 key bits (start 0-1, triggers
  2-3; the ball sensors, motor faults, water level 0). Tickets asked (PC byte 8 nibbles,
  capsules byte 12) are paid one every 10 exchanges.
- **Aim.** 0..4080 over the picture (y from the top). The game maps each gun through 11
  calibration points (`Save/CorrectionData<n>P.txt`, at 10/30/50/70/90 % of the screen): the
  profile's files put them at those fractions of 4080, a linear map (the dump's are a real
  cabinet's).
- **Gun version (profile `Settings/GameSetting.ini`).** The dump's `硬件版本=1` is the ball
  machine (real balls shot at the screen, a shot when the ball sensor fires after the trigger,
  no cursor); the profile's file is the dump's with `硬件版本=0`, the potentiometer gun: shots
  while the trigger is held, each player's cursor drawn by the game. Operator menu changes last
  until the next launch.
- **Last stage unlocked (`unrealio.rs`).** The scenario select (`PS_Selete.StateStart`)
  locks the fifth stage (`level[4].Lock(true)`: chains, played last). At the board's first
  call (a managed thread, before that method is compiled) the payload patches its IL
  (`Mono::il_code`, `mono_method_get_header`): `Lock(false)`, and `PS_SeleteLevel.Lock` (only
  called there) skips its colliders part, so a stage already played stays closed (`Init`). The
  bytes are checked first: another build stays locked (logged).
- **The repack's input layer (`MRG.PolarInput.dll`).** The share's dump is a PC repack: its
  `Assembly-CSharp.dll` asks `MRGBridge` for every key (the board's or its own keyboard / mouse
  bindings, `PolarWars.ini`), which answers nothing for a disabled player (player 2 by default:
  no start) and whose `FixJoin` took player 2 out of a game. At the board's first call the
  payload resolves `MRGBridge` (by type name, loading the assembly) and replaces its methods'
  compiled code (`Mono::replace`; that assembly's IL is mapped read only): `GameKey`, `Setting`
  and `Menu` read `InputManager`'s key arrays (`bKeyStates` / `bKeyDownStates`, the settings'
  pair: the board's keys, held or pressed this frame); at the title screen's start
  `IsEnabled` (the coin start's players: each pays) and `FixJoin` (the game's free play joins
  both players on either start) keep only the players who pressed their start that frame
  (both in the attract's demo, `GameData.isAutoPlay`); a player joins later with its start.
  The dump is laid out as the original (the game below `UnrealGame/JiDiDaZhan/`), the profile's
  files in place.
- **Free play** (the common `WAL_FREEPLAY`, on): `Settings/GameSetting.ini`'s `免费模式`
  (`True` / `False`, the profile's UTF-16 copy) written at start; off: each player's own coins.
- **Boot updater.** The scene before the title flashes the board's firmware
  (`IOUpdate_Data`) with 64-byte bootloader frames: those reads fail, it gives up in about 3 s
  ("Cancel the update").
- **Inputs.** Real keyboard and mouse filtered (`input_filter` on the executable's messages:
  the game also reads keys, F9-F12, the mouse buttons as triggers and debug keys such as Space,
  PageUp autoplay). Two coins a credit; at the scenario select every player with credits joins.
- **Not done.** Outputs (start lamps, vibration, ball motors, water spray). A static "ERROR: IO
  Exception!!" label in the operator menu (no script toggles it).

#### Pigs Might Fly

Gamewax's redemption game (2009, `Sega/PigsMightFly/PigsMightFly.exe`, Direct3D 9, 32-bit, `.windowsloader`
below the dump root): one lever launches a pig at flying saucers, tickets won by what it hits. The
dump keeps the cabinet's `C:\Sega` tree, with Sega Amusements' `Shell.exe` beside the game (coins,
tickets, operator menu). The game runs without it (`gamewax.rs`, `WAL_ARCADEPC_BOARD=gamewax`, x86
build, loaded by `wal-loader`):

- **Board.** The HID device of vendor 0x1043 product 0 (the board of SEGA Rally 3), found with
  SetupAPI (`0x43eaa0`), named "GAMEPAD" from its collection (usage 1 / 5) and read by a thread
  (`0x43ef50`): 15-byte reports, bytes 6 / 7 the buttons (bit 0 start, 4 the lever, 12 TEST, 13
  SERVICE). All answered by IAT hooks; the lamps' output reports are dropped.
- **No Shell.** The game quits without a Shell window on its command line (`/h=<window>`): the
  profile's `/h=1` is a dummy, since `[system] SHELLENABLE=0` makes it send nothing (`0x4400e0`).
  In that mode SERVICE is a credit (`0x43e720`, on its release): the payload's coin.
- **Settings.** `WAL_ARCADEPC_INI=<section>/<key>=<value>,...` answers `GetPrivateProfileStringA`
  (`[system]` is `.\game.ini`, `[GameSettings]` `..\ShellData\GameSettings.ini`, the others
  `..\ShellData\ShellData.ini`); the common `WAL_FREEPLAY` is `Credit/Freeplay`.
- **Tickets.** Tickets are counted by the Shell's messages: without them the game stays on VENDING
  ERROR. Its free play path pays none (`0x43f238`, `0x43f420`: 5 frames, nothing owed); the patch
  `0x3F240:9090` takes that path with coins too.
- **Display.** The cabinet's monitor is on its side: `SCREEN_WIDTH` x `SCREEN_HEIGHT` 1280x768 and
  `RENDER_FLAG=5` turn the picture. Overridden to 768x1280 and 0, upright, windowed
  (`WAL_D3D9_WINDOWED_SIZE`) in a 3:5 borderless window, in the dump's `bezel.png` (`WAL_BEZEL_FIT=1`).
- **Not done.** The operator menu is the Shell's (`Sega/Shell/Shell.exe`, not run): the settings
  are the dump's `ShellData/*.ini`. TEST does nothing here.

#### Space Warp 66

Touchmagix's ticket game (`SpaceWarp.exe`, Unity 2019.3, Mono, 64-bit, OpenGL, portrait): a ship
in a tube turned with one spinner, 66 rings for the jackpot. A Linux cabinet's game in a Windows
build (`spacewarp.rs`, `WAL_ARCADEPC_BOARD=spacewarp`):

- **Linux calls.** `/usr/bin/find /dev -name ttyUSB*` and `/bin/udevadm` are answered by Mono's
  `CreateProcessW` import (their output written to the pipe Mono gave, signaled handles). No disk
  serial and no file in `C:\dev\disk\by-id\`: the licence's two empty serials agree, its key is
  always `66c43ccaa9bc28ef668cac779b4cea2b`, written to `Config.xml` at each start.
- **Settings.** `/touchmagix/config/` is on the current drive: `C:\touchmagix` is the dump's
  `touchmagix` folder (`c_folders`). `Config.xml` is made with the game's defaults when missing (the
  dump's `StreamingAssets/Config.xml` is unused); the common `WAL_FREEPLAY` is `FreePlayMode`.
- **Boards.** Mono's `SerialPort` on `/dev/ttyUSB0` (credits: `G` answers `I`, `play` a coin,
  tickets dropped) and `/dev/ttyUSB1` (the spinner: degrees turned per line, positive to the left).
  Lines end with `\r\n`, its Windows `NewLine`. An empty read must be Mono's pending read over with
  0 bytes (`TimeoutException`): a read returning 0 at once gives an empty line, and in free play any
  line starts a game.
- **Spinner.** The mouse (`mouse_wrap`, `rx`: `WAL_SPACEWARP_MOUSE`, degrees per count), the left
  stick and `left` / `right` (`WAL_SPACEWARP_SPEED`, degrees per second) add up. The game keeps one
  line in a static string its `FixedUpdate` empties: the next one waits until it is (read from
  the payload, 100 ms at most: the attract screen does not empty it), so no turn is lost.
- **Display.** OpenGL's default framebuffer is the window's: a 1080x1920 fake desktop is clipped.
  `Screen.SetResolution` is fitted on the screen's height (Bullseye's replacement) in a 9:16
  borderless window, in the dump's `bezel.png` (`WAL_BEZEL_FIT=stretch`). The window is not managed
  (Wine's `Managed=N` in the profile's registry: a panel pushed it down, the picture cut; the payload
  at the entry point instead stops Unity before its first frame); the payload tells it it has the focus (Unity ignores posted keys otherwise).
- **Operator menu.** `test` posts `C`, the arrows and `service` / `b1` (Enter) drive it.

#### Galaxian 3

Namco's Theater 6 game (two LaserDisc players, six gunners) in the dump's patched MAME 0.289
(`mame.exe gal3`): the laserdiscs play from H.264 (`media\gal3\video-hd.mkv`, decoded to BGRA by
`media\gal3\decoder\reader.exe` into shared memory), the ROMs in `roms\` (`gal3.zip`,
`namcoc67.zip`). The payload is loaded at the entry point (`payload_loader`, `xinput1_3` native),
board `mame` (`mame.rs`):

- **Raw input.** MAME's keyboard and lightgun providers are `rawinput` (no mouse, no joysticks: the
  profile's arguments). The executable's `GetRawInputDeviceList` lists the payload's keyboard and
  one absolute mouse per player (MAME adds them from the list's end: player 1's is gun 1); the real
  devices are not listed, so MAME drops their reports. A thread posts `WM_INPUT` to the window of
  MAME's `RegisterRawInputDevices`, with marked handles `GetRawInputData` answers: each gun's
  position (0..65535 over the window) and buttons, the `key_*` natives' scan codes.
- **Mapping.** `ctrlr\wal.cfg` (the profile's `files`, `-ctrlr wal`): gun n is player n, its buttons
  1-4 trigger 1, trigger 2, start (any player's: the game's single attendant start), coin n; test is
  F2 (the build's default, 5, is coin 1's key too). MAME's menus: the arrows, `b3` Enter (popups),
  `service` Tab. Players 5 and 6 are unmapped (four virtual sticks).
- **Startup popups.** The warnings screen is never skipped while the ROM load reports a missing file
  (the optional `gal3.chd`, replaced by the H.264 media): `WAL_PATCHES` removes the `first_time` test
  of `mame_ui_manager::display_startup_screens` (its later runs' path: no info, no warnings).
- **Display.** DXVK's Direct3D 9; the dump's ReShade (`d3d9.dll`) is off by default (`reshade:
  false`: the game ran far below full speed with its effects). Under wined3d the laserdisc picture
  was green stripes (the emulation's own snapshots were right). `WAL_MAME_STRETCH=1` (GUI option)
  writes `keepaspect 0` to `ini\gal3.ini` at each start: the picture stretched to the screen.

#### Burning Striker

Eolith's two-player football game (2003, "Eoforce" PC, `ewcs.exe`, DirectDraw / Direct3D 7,
32-bit). The payload is loaded at the entry point (`payload_loader`), board `eolith` (`eolith.rs`):

- **Protection.** `0x40a5a0` creates the shared memory `_buring_shared_mem` and runs `vault.exe`
  through `TWIMNET.DLL`, which copies 15 bytes of the cabinet's BIOS (physical 0xFE05E, read with
  the absent `AccessHW.dll`) to its offset 8 and starts the game again; the second instance sets
  the status to 6 and goes on. Those bytes are the IDEA key of `3ddata.pak`'s directory (each 8-byte
  block decrypted, the key changed after each by the ciphertext; the files themselves are
  plaintext). The check returns 1 (`WAL_PATCHES`), the payload's shared memory takes its place
  (`0x565974`): status 6 and the key, read from the dump's `eolith.key` (not in our sources; taken
  from a running cabinet emulation's memory).
- **Board.** COM1, 9600 bauds, frames `00 b1 b2 b3 b4 50` read every 33 ms, active low: `b1` / `b2`
  the players (stick, buttons A/B/C), `b3` the starts, coins (held two frames), service, test.
  Bits kept released so a data byte is never `00` / `50`.
- **DIP switches.** `b4 >> 1`, read once at boot right after the port is opened, before the
  board's first frame: the getter (`0x403820`) is patched to return the payload's value. Level 2,
  one coin per credit, play time 7, mode free play (common `WAL_FREEPLAY`; free play also gives
  the attract its sound) or coins. `eoconfig.ini` is only written by the game, never read.
- **Movies.** `DDrawXCLDLL.dll` plays `EPics\*.avi` (MS-MPEG4) with `IAMMultiMediaStream` into a
  DirectDraw surface. Two GE-Proton qasf (DMO wrapper) fixes, patches 0116 / 0117 (runner
  `qasf.dll` rebuilt): stopping the movie deadlocked (the allocators decommitted after taking the
  streaming lock that the thread waiting in amstream's `GetBuffer` held: black screen, window not
  responding); the movie was upside down (the DirectDraw stream's top-down type, asked through the
  sample's `GetMediaType`, was ignored).
- **Display.** d7vk; the game's 640x480 exclusive full screen in Wine's emulated mode. d7vk hands
  the cooperative level and display mode to Wine's ddraw, whose wined3d (loaded later) minimized
  the window when another window took the focus: `window.rs` hooks d7vk's `LoadLibrary` and drops
  wined3d's minimizes; `WAL_DESKTOP_ACTIVE` / `WAL_DESKTOP_UNMANAGED`. A window of our size or a
  bezel broke the picture (3D unscaled, the bezel over the game in the emulated mode).

#### Come on Baby!

ExtraLine's party game (2000, `COBDEMO.exe`, 32-bit, Glide 2), two players with a stick, two
buttons and a start button. The payload is loaded at the entry point (`payload_loader`,
`xinput1_3` native), board `comeonbaby` (`comeonbaby.rs`):

- **Board.** The cabinet's I/O is on the parallel port: the reader (`0x4126d0`, a group byte)
  writes the group to the data port, strobes the control port and returns the status port's upper
  nibble, active low: groups 0 / 2 the players' sticks, 1 / 3 their buttons (A, B, start), 4 the
  operator's (test, service, coin), 8 the boot's I/O check (5, else `IO_ERROR!`). The dump's
  `in` / `out` instructions are already NOPs and its dgVoodoo `Glide2x.dll` imports
  `cob_patch.dll`, which hooks the reader with the real keyboard; the payload's jump replaces
  either.
- **Picture.** The dump's dgVoodoo 2.53 (`Glide2x.dll`, Direct3D 11 on DXVK, MPRESS-packed:
  its unpacker resolves its `user32` calls) keeps its own window (`WAL_ARCADEPC_GLIDE_WINDOW=0`):
  always windowed, it moved the game's window to 640x480 at 0,0 every 2 s (`SetWindowPos`), out
  of reach of the import hooks (Wine's `SetWindowPos` has no hot patch prologue). The payload
  replaces the pointers to `SetWindowPos` / `MoveWindow` in dgVoodoo's unpacked image: each of
  its sizings lands on the largest centered 4:3 rectangle of the screen, where the window is
  created (`WAL_WINDOW_SIZE=aspect`, `WAL_WINDOW_POPUP`, `WAL_PACKED_IMPORTS=user32.dll` for the
  hot-patchable `CreateWindowEx`), its 640x480 picture stretched into it by DXGI, no display mode
  change (`WAL_NO_MODE_CHANGE`), the black bezel around, the window not managed (GNOME's top bar
  pushed it 48 pixels down). Its `dgVoodoo.conf` byte 0x1c (0: full screen) stretched the
  picture to the screen's 16:9. gxvk (the runner's, `v0.2-WIP-6-gc6d68eae`), used before,
  showed the intro black: the logo animation is drawn with a constant alpha of 0
  (`grConstantColorValue(0x00ffffff)`, alpha combine = constant), irrelevant to a Voodoo (no
  alpha in its frame buffer) but presented by gxvk (a present with alpha forced to 1 showed it).
  The game hands `grSstWinOpen` no window and runs no message loop: for gxvk (the payload's
  default) `grSstWinOpen` gets a window of the payload (that rectangle, a thread and message
  loop of its own, as for Xtom 3D), the game's hidden. dgVoodoo 2.87 hangs at boot under Wine,
  its "Wine fix" build loses the large sprites and the texts. The window's WM_MOVE no longer
  closes the game (`0x4121bc`: on a failed `grSstControl(move)`, dgVoodoo's).
- **Frame timer.** `0x411550` keeps a time budget (`0x512804`, float ms): started from
  `timeGetTime` when 0 (`0x411540`), it adds `GetTickCount` minus that start, an unsigned 32-bit
  difference (`0x4114d0`); each logic frame takes 16.67 ms, the picture is drawn once the budget
  is spent. Under Wine `GetTickCount` steps every ~16 ms while `timeGetTime` is precise: a start
  ahead of the next tick made the difference ~4.29e9 ms and the game ran logic frames without
  drawing (~330000 board reads a second): the attract's title never shown after the intro,
  black until a start (a texture load resets the budget), by chance of the timing. The game's
  `GetTickCount` is `timeGetTime` (the payload's import hook).
- **Operator menu.** Test moves, service selects. The menu's select and the frame update (service:
  a credit) shared one edge detector (`0x4112f0`, its state flipped at each call while held): the
  frame update, called first, took a short press, only a long one selected. The menu's call
  (`0x46fb10`) is the payload's own edge detector.
- **Settings.** `eep.rom` (`COB 2.0`): byte 0x0c the coins per credit to start (1..9, 0 free play),
  0x0d to continue. The dump's: 3 coins. `WAL_FREEPLAY` sets both after the boot reads the file
  (its tail jump to the reader, `0x412c4a`, through the payload): 0 when on, 1 when off.
- **Protection.** `0x412790` compares `c:\windows\win386p.swp` with C:'s volume serial number:
  `WAL_PATCHES` returns 1.

#### Come On Baby! 2 Winter Championship

The sequel (ExtraLine / Expotato, 2003, `Cob2.exe`, 32-bit, DirectDraw / Direct3D 7 HAL at
640x480, 16-bit), same cabinet: two players with a stick, two buttons (green A, blue B) and a
start button (red). Payload at the entry point (`payload_loader`, `xinput1_3` native),
`graphics: d7vk`, board `comeonbaby` (`comeonbaby.rs`, its `BUILDS` table: each game's
addresses, the build picked by the bytes at its reader and settings jump):

- **Board.** The same parallel port reader (`0x41f6c0`, the same groups and bits), whose `in` /
  `out` are real here (privileged instructions under Wine): the payload's jump replaces the
  reader, `WAL_PATCHES` makes the lamps' writers (`0x41f640`, `0x41f690`) return. The coins are
  counted by a thread of the game (`0x41d300`, every 30 ms): the payload's 150 ms coin pulse.
  The operator menu's service select has its own edge state (`0x753470`): no menu hook needed.
- **Settings.** `eep.rom` (`COB 2.1`, 0x5c bytes, read at `0x41fb20` through the jump at
  `0x41fd00`): byte 0x0c the coins to start (`0x953664`), 0x0d to continue (`0x951e50`), as in
  the first game; `WAL_FREEPLAY` overrides both after the read (0 / 1). The operator menu's coin
  page shows 자유 게임 (free play).
- **Protection.** `0x41f6f0` compares bytes of a file with C:'s volume serial number:
  `WAL_PATCHES` returns 1.
- **Movie.** The attract's `movie/title.mpg` (MPEG, DirectShow's video renderer as a child of the
  game's window, `put_Owner`) plays through the runner's decoders (winedmo); the game first asked
  the renderer for `IDirectDrawVideo` (not in Wine: a `pBF->QueryInterface ERROR` box, then calls
  through a null pointer): that setup (`0x41e1e6`) jumps to its end.
- **Operator menu.** Test (F2) enters / moves, service selects (or the green button), 끝내기 /
  저장 및 끝내기 restart the game. Its texts are Korean (CP949 through `MultiByteToWideChar` on
  the ANSI code page, GDI `TextOutW`, font 굴림체 in `HANGEUL_CHARSET`): `WAL_ANSI_CODEPAGE` and
  `WAL_FONT_CODEPAGE` 949 (Wine's font fallback for Hangul: a CJK font on the system).
- **Picture.** The 640x480 exclusive full screen, scaled to the screen by Wine's emulated mode
  (d7vk then wined3d), `WAL_DESKTOP_ACTIVE` / `WAL_DESKTOP_UNMANAGED` as Burning Striker's.

#### Robin Hood

ICE's ticket redemption crossbow game (`data\game.exe`, Direct3D 9, 32-bit, 1280x720), one
player, a lightgun game (the gun's X position aims, `guns_enabled`). The payload is loaded at
the entry point (`payload_loader`, `xinput1_3` native), board `robinhood` (`robinhood.rs`):

- **Working directory.** The game reads `.\game.ini`, `log\PR*.CFG` (the operator settings) and
  `data\game.bin` from the dump's root (the cabinet's `start.bat`); the launcher starts it in
  `data`: the payload goes up one folder first.
- **Board.** The first COM port that opens (COM1-COM4, 9600 bauds, thread `0x490650`). The game
  sends 7-byte packets `cmd, timeGetTime (4 bytes), arg, sum` (sum of the first six) and reads
  the board's packets until the echo of its command: one byte for `00`, `FF`, `94`-`98`, `#`,
  `$`, `)`, `0`, else `cmd, d1-d5, sum`. Once per frame it polls with `%`: one packet per held
  switch (`80` advance, `81` spare, `84` select, `C` admin, `83` start, `D` free credit: the I/O
  check's names; bits 0x01, 0x02, 0x04, 0x08, 0x10, 0x20 of the frame's inputs), `@` per coin
  (`A` the second coin slot), then `%`, which commits them (`0x48f8c0`). The game's other
  commands: `00` / `#` at start, `)` the coin setting, `94` the I/O mode, `95` a lamp, `96`
  tickets to pay (100 at most per command), `0` the dispenser's state every 128 frames while
  tickets are owed: `Q` / `P` the tickets left (low / high byte), `B` a vending error
  (`TICKET VENDING ERROR`). The payload pays at once: `0` gets `Q 0`, `P 0`.
- **Crossbow.** A DirectInput 5 joystick (`jcontrol` 1): X (range -1000..1000, averaged over 16
  frames, `iostlt` / `iostrt` the calibration) the aim across the screen, buttons `jtrigb` (0)
  the trigger and `jstart` (1) start: the common `WAL_DINPUT_PADS=1` (player 1's `lx`, the
  gun's X position, buttons `b1,start`). At the default calibration (`iostlt` -90, `iostrt` 90,
  `iostct` 0) the picture's x is `(X / 0.99 + 1) / 2` of its width (`0x48fa10`): the gun's place.
  The game draws its own sight (`sightmark`). The PC keyboard (`GetKeyboardState`: the mouse's
  left button and space shoot, Enter starts, `T` / Escape admin, the arrows the menu) is hidden
  (`WAL_KEYBOARD_STATE_DISABLE`).
- **Dongle.** A HASP HL (vendor code at `0x61c808`, feature 1), its API linked in the
  executable: at boot (`0x4913c0`, after `game.bin`'s CRC check) the game logs in and reads 32
  bytes of its memory, which must start with `GWRH`; any failure ends the boot on error 12. The
  profile's patches: `hasp_login` returns 0 with handle 1, `hasp_read` the tag, `hasp_logout` 0.
- **Free play.** `coinfree` of the operator settings, loaded at `0x48f1d0` (the dump's: on):
  `WAL_FREEPLAY` replaces the loaded value (`mov ecx, 0/1` at `0x48f1e5`).
- Verified: free play and coins (`INSERT COIN(S)`, a credit), start, aim and shots (the targets
  hit, tickets counted), the collect screen, the payout (`96`, then `0` answered), the admin
  switch's I/O check (the switches' names above); the user played it with a gun.

#### The Price is Right Shell Game

ICE's ticket redemption shell game (`data\game.exe` 1.41, "The Price is Right" licence,
Direct3D 9, 32-bit, 1280x800), one player, three buttons (left, centre / select, right): the
Robin Hood engine. The payload is loaded at the entry point (`payload_loader`, `xinput1_3`
native), board `shellgame` (`shellgame.rs`):

- **Working directory.** `.\game.ini` and `cfg\sg*.CFG` (the operator settings) are read from
  the dump's root: the payload goes up one folder first, as for Robin Hood.
- **Board.** `game.ini`'s `HIDENABLE=1` turns it on: the profile answers it (`WAL_INI_KEYS`;
  the dump's community `game.ini` sets 0 for keyboard play). The game opens `COM1`, `COM2`...
  until a board answers (9600 bauds, thread `0x45e010`). Packets of 10 bytes both ways:
  `55 cmd sub w0 w1 w2 AA`, the words big-endian. Polls: `72 00` while offline (answered `C0`
  with a 6-character version: online), then `64 02` and `71 02` every tick (answered `90 02`,
  the switches, and `B0`, the dispenser). No answer needed for `13 n on` (lamps), `23 02 n`
  (pay `n` tickets), `23 03` / `23 04` (coin meters). Switches (`90 02`, active low, `w1:w2`,
  read at `0x45d690`): bit 3 coin 1, bit 2 coin 2, bit 5 service credit (counted per press by
  the board thread), bit 9 test, bit 16 left, bit 18 centre, bit 19 right. `B0`'s `w1` is the
  tickets still owed (`TICKETS OWED`): the payload pays at once (always 0).
- **Dongle.** A HASP HL, its API linked in the executable (`hasp_login` `0x53bbc0`,
  `hasp_read` `0x53c530`, `hasp_logout` `0x53bc30`, all stdcall), checked at boot (`0x45edc0`)
  and again later (`0x45ef10`): 32 bytes of file `0xfff5` at offset 0x20 must hold `GWSG` at 0
  and `UNIV` at 10, byte 16 the region + 1 (`SECURITY ERROR` otherwise). The profile's patches:
  login returns 0 with handle 1, read writes the tags and region 1, logout returns 0. The dump
  also has a community executable that skips both checks and reads the keyboard when
  `HIDENABLE=0` (its `.pcinput` section): the profile works with either.
- **Free play.** `coinfree` of the operator settings, loaded at `0x45d210`: `WAL_FREEPLAY`
  replaces the loaded value (`mov ecx, 0/1` at `0x45d225`).
- **Display.** DXVK's Direct3D 9 faults the GPU in the attract's 3D scenes (radv page faults
  in `dxvk-submit`, a gfx ring reset, the picture frozen): dgVoodoo 2.79.3's `D3D9.dll` in the
  dump's `data\` (Direct3D 9 on 11, DXVK's), `dgVoodoo.conf` borderless at the screen's size,
  the aspect ratio kept.
- Verified headless (both executables), then by the user (100%): the board online, attract, free play, select starts,
  How to Play skipped, shuffles, picks, WIN / LOSE, tickets paid (`23 02 5`).

#### Akuma Mortis Immortal

A two-player lightgun game (`data\game.exe`, window class `NGUN`, Direct3D 9, 32-bit, 640x480).
Dump: the cabinet's `data\` folder (the executable, `DK2win32.dll`, `expdat` / `extdat`, `bin\`:
the game reads `..\data\bin\`). The payload is loaded at the entry point (`payload_loader`,
`xinput1_3` native), board `ngun` (`ngun.rs`):

- **Board.** A gun board on the parallel port, through `inpout32.dll` (`LoadLibraryA("inpout32")`,
  `Inp32` / `Out32`, stdcall): the payload answers both, the dump's library (a driver installer)
  is never loaded. A command is the data port's byte (0x378) strobed by the control port (0x37a:
  0xd0, 0xd1, 0xd0), its answer read back from the data port in input mode (0xf8, 0xf9). 1 / 2
  player 1's gun x / y, 3 / 4 player 2's, 5 the guns' bits (0 / 4 the triggers, 2 / 6 the gun on
  the screen: a trigger off it is the reload), 6 the triggers alone (read at each frame), 7 / 8
  the switches (bit 0 / 1 the start buttons, 2 test, 3 service, 4 coin). `x << 4 | 0xd` / `0xe`:
  lamps and recoil, ignored. Status (0x379): bits 1-2 the board is there (else no reader
  thread), bit 7 a gun sample (the reader asks 1..5).
- **Flash.** Each gun sample makes the game draw one flash frame, the screen filled with the
  settings' color (cyan) for the gun's sensor: the payload asks a sample at each trigger (or
  reload) press. A sample every few milliseconds left the picture cyan.
- **Aim.** The calibration (`0x590d24`, 0x20 per player: x min / max, y min / max, the
  calibrated center byte -100 / +100, -115 / +115): x = (byte - min) * 3.1875, y = (byte - min)
  * 2.0788 over 640x480. The payload sends the byte of the gun's place in the 4:3 picture
  through the current calibration (the game's calibration keeps its center). The game draws no
  crosshair: the common crosshair option, on (`WAL_CROSSHAIR`).
- **Dongle.** A Dinkey (`DK2win32.dll`), its result an error code (`0x4edfc0`, "HARDWARE ERROR
  (n)" drawn instead of the game): the profile's patches make the boot's check (`0x40147e`,
  ordinal 4) true, the dongle's read (`0x406e50`) and its periodic checks (`0x406da0`,
  `0x406a90`) return at once, and the check of its cabinet flag against the dual screen mode
  (`0x40de56`, error 6) never fail.
- **Settings.** `expdat` / `extdat` (each byte negated, check sums), read into `0x590f10`..:
  free play is bit 0 of `0x590f2c`, copied by `0x418de0` (called at `0x4074ab`): `WAL_FREEPLAY`
  sets the bit before that copy.
- **Display.** Windowed 640x480 device in a borderless window, the screen's centered 4:3
  rectangle (`WAL_WINDOW_SIZE=aspect`, `WAL_D3D9_KEEP_WINDOW`), not managed by the window
  manager (`WAL_DESKTOP_UNMANAGED`: a top bar pushed it down), the dump's `bezel.png` around it
  (its opening fitted, the sides stretched: `WAL_BEZEL_FIT=stretch`).
- Verified: attract, free play, start, aim and shots scoring (headless); the user: 100%.

#### DCOP

Klockworks' one-gun live-action police shooter (`DCOP.exe`, Unity 2020.3, Mono, 64-bit,
Direct3D 11). The dump keeps BepInEx (Unity Doorstop's `winhttp.dll`, native) and Argonlefou's
DemulShooter plugin (`BepInEx\plugins\DCOP_BepInEx_DemulShooter_Plugin.dll` + `.ini`), its
`launch.bat` started DemulShooter first. `.windowsloader`: `DCOP.exe`. Board `dcop` (`dcop.rs`):

- **Game input.** The game plays with the mouse: `GunScript` shoots at `Input.mousePosition` on
  `Fire1` (left button, the machine gun while held), reloads on `Fire2` (right button); any key
  or button starts a game in the attract mode (`AttractMode`: `Input.anyKeyDown`, the "insert
  coin" screen) or continues one (`Continue`: `Input.anyKey`). There is no credit count: free
  play by design (`WAL_FREEPLAY` has nothing to change). The payload plays the mouse with the
  gun (`post_mouse`, Unity's `GetCursorPos` answered: `own_mouse`): its place on the window's
  picture, trigger the left button, `b2` (or a shot off the picture / with the gun off the
  screen) the right one; start, coin, test, up / down are posted keys (Return, 5, 0, arrows).
- **Plugin.** Its TCP input packet (port 33610) is only two bytes here (`TcpData`'s fields sorted
  by name: `EnableInputsHack`, `HideCrosshairs`); the game never reads the plugin's own aim or
  buttons. Its Harmony patches: Uduino's serial port discovery given no port (the cabinet's
  Arduino only drives lamps, recoil and the gun's light: outputs), `persistentDataPath` the
  dump's `NVRAM\` (`SAVE_TO_GAME_FOLDER=1`), the pause menu's `Escape` made `0` (Escape is its
  exit key), `SetMouseCursor` honoring the hidden crosshair, `Screen.SetResolution` from its
  `.ini` (1920x1080 windowed). The payload (`WAL_DEMUL_PORT`) sends it `[0, 1]` once: the game's
  cursor (the system cursor, at the real pointer) hidden; the common crosshair option draws the
  gun (`WAL_CROSSHAIR`, `pointer_d3d11`).
- **Operator menu.** `0` (test) opens "DCOP SERVICE MENU" (high scores, reset, Arduino pin test,
  volume, resume, exit): its items are hovered and clicked with the gun, or the arrows and Return.
- **Display.** The 1920x1080 window made a borderless popup, the screen's largest 16:9 rectangle
  (`WAL_D3D9_ASPECT`, `WAL_WINDOW_SIZE=picture`), no system cursor (`WAL_HIDE_CURSOR`). That is
  all on a 1920x1080 screen. On any other screen Unity letterboxes its 1920x1080 windowed picture
  inside its window (whatever the window's shape: no stretch with `WAL_KEEP_ASPECT_RATIO=0`, and
  the gun / crosshair were off what it showed), and takes the cursor's client coordinates as its
  1920x1080 pixels. There `dcop::prepare` (before `payload-common` starts) gives the game a
  1920x1080 desktop (`WAL_DESKTOP_SIZE`, the window rectangle dropped) fitted on the screen,
  stretched over it with KEEP ASPECT RATIO off (`desktop.rs`'s new `WAL_DESKTOP_STRETCH=1`: each
  axis its own scale, only with `WAL_KEEP_ASPECT_RATIO=0`), and the plugin's
  `Screen.SetResolution(1920, 1080, false)` is made full screen on it (`bullseye.rs`'s Mono
  replacement): a 1920x1080 swap chain, DXVK scales it into the window. The mouse is always posted
  in 1920x1080 units (the gun's fraction of the window's picture).
- Verified headless (2026-11-09): attract, start, shots scoring (241, 567, 1134), reload,
  continue / game over, the service menu opened and resumed with the gun; on a 1280x1024 output
  letterboxed 16:9 (aspect kept) and stretched over the whole screen (`WAL_KEEP_ASPECT_RATIO=0`),
  the menu item under the crosshair highlighted and clicked in both, 1920x1080 unchanged.

#### Ballistics

Grin's tube racer, arcade version (2001, `Ballistics.exe`, Direct3D 8, 32-bit; the dump also
has `Ballistics_NOHUD.exe`, debug builds `*d.exe`, `BallisticsLauncher.exe`, and the D-Box
motion seat's `dbox*.dll`). `.windowsloader`: `Ballistics.exe`. Board `ballistics`
(`ballistics.rs`), loaded at the entry point:

- **Controls.** The cabinet's controls are a USB "HAPP UGCI(tm) USB Driving GameFrame v2.02":
  the input setup (`0x42c920`) takes the DirectInput joystick of that exact name (joystick or
  gamepad type: the enumeration's callback skips driving devices) or throws "Could not find
  HAPP UGCI..." and quits. It binds its axes by their names' first letter: `X` (pitch and roll
  right: the steering), `Y` (roll left: the throttle, full at the top of the axis' range), and
  its buttons by name: `Button 0` select / thrust, `1` and `7` flip, `2` brake, `3` throttle,
  `4` roll right, `9` booster (all but 4 also the menus' "any button"). A DirectInput keyboard
  must exist too ("Could not find Keyboard input device!"; only W and F5 bound). The common fake
  DirectInput's wheel is that joystick, with new opt-in variables in `dinput.rs`:
  `WAL_DINPUT_WHEEL_JOYSTICK=1` (joystick device type), `WAL_DINPUT_WHEEL_BUTTON_BASE=0`
  (`Button 0`.., Windows' names), `WAL_DINPUT_WHEEL_SYSTEM=1` (the system keyboard and mouse
  listed and created next to it). Profile: X `lx`, Y `-accel` (released: no throttle), buttons
  start (select), `b1` throttle, `b2` brake, `b3` flip, `b4` booster; keyboard arrows steer and
  throttle. `Common\Bindings.txt` (the PC version's keyboard / mouse layout, a Swedish keyboard)
  is still parsed; it binds nothing that exists.
- **Coins.** The cabinet's coin program posts the registered message `BALLISTICS ARCADE
  COINDROP` to the game's window (class `Diesel default rendering window`) with the count of
  coins since it started: the window procedure adds the difference to the coin counter, a
  credit per `Price` coins (`Common\Options.txt`: 4). The payload posts it at each coin press
  (the readme's Escape coin is not in this build). Free play (`WAL_FREEPLAY`): the loaded price
  made 0, the game's own free play ("PRESS ANY BUTTON TO PLAY", a button gives a credit).
- **Restart.** After `Restart Time` (3600 s) in the attract loop the game broadcasts `SET OUTPUT`
  and quits (the cabinet's `start.bat` restarted it): the loaded time is made a year.
- **Display settings.** `display_settings.txt` holds the adapter and mode of the settings dialog;
  when it does not match the adapter the boot shows the dialog (the dump's came from another PC): the
  payload's dialog procedure presses OK after the game's set it up (full screen 800x600, 32-bit)
  and the game writes the file into the dump (the SquashFS overlay on Batocera).
- **Direct3D 8.** dgVoodoo 2.79.3's `D3D8.dll` added to the dump (`d3d8` native, Direct3D 8 on
  11, DXVK's), with the profile's `dgVoodoo.conf` (windowed borderless at the screen's size, the
  800x600 picture kept 4:3, black sides, no watermark). DXVK's Direct3D 8 draws Sky Town's
  buildings, its sky and the tubes white. wined3d (used until 2026-11-22, the device windowed
  800x600 in the screen's 4:3 window) drew every picture after the first race's end (and the
  time extended) enlarged by the window's ratio to the back buffer (x1.8 on a 1080 screen), cut
  to its top left corner, the menus and the next races too; the game changes no viewport, render
  target, window or device then (an 800x600 window did not have it).
- **Motion seat.** `dbox.dll` (loaded with `LoadLibraryA`, its functions optional) is not loaded:
  its `programInit` crashed on its absent COM server.
- No operator menu (the settings are `Common\Options.txt`, all of whose entries must exist).
- Verified headless (2026-11-09): attract, coins (credits 4/4, the name entry), free play's
  "PRESS ANY BUTTON TO PLAY", name / track / speeder selection, a Sky Town race (throttle,
  steering off a wall, brake, flip, booster). 2026-11-22 (dgVoodoo): the race's end, the name
  entry, track and speeder selection, the attract and the next race whole, Sky Town textured,
  4:3 with black sides on the screen.

#### Bug Busters

MIZI Production's two-player spray gun game (2001), its PC release (`BBPC.exe`, DirectDraw
640x480, 32-bit; `Config.exe` its settings program, `config\BUSTER.CFG` the operator settings,
`COLOR.CFG`, `score.cfg`). The dump's `BBPC.exe` is the community no-CD build, one byte from
the original `BBPC.exe.old` (the CD check's loop `je` made `jne`); its `launch.bat` started
DemulShooter (`-target=windows -rom=bugbust`: memory writes of the guns, used as the reference)
first. `.windowsloader`: `BBPC.exe`. Loaded at the entry point, board `bugbusters`
(`bugbusters.rs`):

- **CD check.** `0x409f32` (a drive with the game's CD label, else a message box asking for it)
  returns 1 (`WAL_PATCHES`): the original executable runs too.
- **Inputs.** The PC build plays each player from the mouse (window messages, `0x4554e0`'s
  player), the DirectInput keyboard or a joystick (`control.cfg`): all end in the players'
  records (`0x45fba8` + 0x1c: x 0..640, y 0..480, trigger) and the spray's tank (`0x45509c`,
  floats, 1.0 full; a reload press adds 0.25). The arcade cabinet's serial boards are dead code
  (their reader is a `ret`), but each frame's switch check (`0x40a872`) still takes the I/O
  board's flags: `0x49e880` / `0x49ea84` the start buttons, `0x49e870` the test switch, `0x49732c`
  the setup menu's service switch; coins `0x460c1c` (+1 per coin, + the price per service
  credit, with the board reader's coin / credit sounds). The payload writes them from the virtual
  sticks in the game's thread before each frame (the main loop's `Sleep(0)`, an import hook):
  each gun's place in the 4:3 picture (Wine scales the 640x480 mode to the screen, 4:3 kept), its
  trigger (released off the picture), a reload (`b2`, or a trigger off the picture) fills the
  tank, the flags at the presses. A start without a credit is dropped (the title's first phase
  kept it until a coin, which then started a game). The real mouse and keyboard are filtered
  (`Enter` is a start with a free coin, `Esc` the exit, `1` / `2` the starts); the game's
  DirectInput is the fake one without devices (`WAL_DINPUT_DISABLE`). The title's free coins (9
  at each title, `0x44091f`) are not given.
- **Setup menu.** "BUSTER SETUP" (credit, lives, sounds, air compressor, difficulty, gun
  operation, mode select, controller / gun tests, factory default, save / cancel): test enters
  it at the next screen change; the title (which waits for a start, no attract cycle in free
  play) is faded out by the payload as a start does, its exit opens the menu. In it test moves
  to the next item, service changes the item's value or runs it (cancel and exit, the cursor's
  first item).
- **Free play** (`WAL_FREEPLAY`): the price read from `BUSTER.CFG` (`0x411faa`) and at the setup
  menu's exit (`0x43e9b4`) is 0: the game's "FREE PLAY"; the setup keeps the operator's price.
- **Crosshair.** The game draws the players' pointers; the common crosshair option off hides them
  in the game (`0x4263c1`, as for a joystick player), the menus keep them.
- **Display.** Wine's DirectDraw (`graphics: wine`): with d7vk the MPEG-1 movies (attract,
  story intro and cut scenes: amstream's DirectDraw stream surfaces blitted to the game's) stayed
  black ("Blt: Received an unwrapped source surface"). The 640x480 exclusive mode is scaled to
  the screen by Wine, 4:3 kept, centered (verified on an X11 screen without gamescope, Xvfb:
  1920x1080 black sides, 1280x1024 black bands; the guns aimed at the picture's corners and
  center put the game's pointer there). A 4:3 window instead (`WAL_NO_MODE_CHANGE`,
  `WAL_WINDOW_SIZE`) showed the exclusive picture unscaled at the screen's corner.
- **Sinden border** (`WAL_SINDEN_BORDER`, the launcher's `auto`): `payload-common`'s border is
  turned off before it starts (its window path keeps the game's mode and a screen-sized window:
  the 640x480 picture was drawn unscaled in the top left corner, and it draws nothing over
  DirectDraw). The payload draws it into the game's back buffer before each present (the
  present function `0x401a18` jumps to the payload, a trampoline runs its moved instructions):
  the back buffer copied to an offscreen surface of its format, cleared, the copy stretched into
  the frame's picture, the colored ring (and the outer black outline of `big`) color-filled at
  its edges. Wine then scales the framed 640x480 to the screen: the ring frames the 4:3 picture
  (black sides beyond). The picture's place in the surface is the launcher's aim picture
  (`Border::picture` of the screen, as fractions: on 1920x1080 `[68, 38, 1784, 1004]` -> 23,17 -
  617,463 of 640x480), the ring's thickness the screen's (2 % of 1920 = 38 screen pixels, 17
  surface pixels shown 1440 wide): the Sinden's position over its frame, mapped by the launcher
  into that picture, is the place in the game's surface, which the payload then uses whole.
  Verified on Xvfb 1920x1080: the white ring around the 4:3 picture (title, menus, movies, in
  game), the pointers at the picture's corners and center where aimed.
- Verified headless (2026-11-09): title, free play and coins ("CREDIT"), both players' starts,
  story / free select, movies, both guns' aim and shots scoring, the tank emptied and reloaded
  (`b2` and off screen), test into the setup menu, its items and exit, crosshair option off.

#### Hydro Thunder / Offroad Thunder (VCThunder)

Midway's Hydro Thunder (1999, `hydro\HYDRO.EXE`, the Diego I/O board) and Offroad Thunder
(2000, `offroad\offroad3.exe`), both 3dfx Glide cabinets, run by VCThunder 0.5
(<https://github.com/mourix/VCThunder>, MIT, by mourix: `VCThunder.exe <hydro|offroad>`, 32-bit;
its `docs/configuration.md` documents every ini key). Its stub executable reserves the games'
span at 0x100000 and loads `VCThunder.dll`, which maps and unpacks the original executable
there, binds its imports, emulates its board (keys, DirectInput wheel and buttons, XInput),
sound (WASAPI), timing, NVRAM (`save\`) and draws its Glide with `vcglide.dll` (SDL3 GPU on
Direct3D 12, else a CPU rasteriser presented with Direct3D 9). Its launcher (no title on the
command line) is never shown: the profiles run the title. Two dumps, the runtime beside each
game's folder: `Hydro Thunder` (`hydro\`, `hydro-thunder.windowsloader`) and `Offroad Thunder`
(`offroad\`, `offroad-thunder.windowsloader`), profiles `hydro-thunder.yaml` /
`offroad-thunder.yaml` (`args`: the title). 0.1 (the dumps' first runtime) needed two more
payload hooks: its DirectInput axes and `[ffb]` readers took the bare `vcthunder.ini` (the
Windows directory), and its keys were the only digital inputs. Loaded at the entry point, board
`vcthunder` (`vcthunder.rs`):

- **Settings.** The profile's `vcthunder.ini` (`files/vcthunder/`, 0.5 keys) replaces the dump's
  (0.1's, `data_dir` the author's PC): `data_dir = .`, `save_dir = save`, full screen,
  `aspect = 4:3`, the DirectInput wheel, its buttons, no keyboard; the payload sets `[graphics]`
  `aspect` / `widescreen` / `frame_rate` from the options at each start. The dump's logs are
  hidden (the runtime writes its own in the run directory).
- **GPU renderer.** Wine's builtin d3d12 is "unsupported" for SDL's GPU device: the profiles
  install the runner's vkd3d-proton (`{runner}/lib/wine/vkd3d-proton/i386-windows/d3d12.dll`,
  `d3d12core.dll`, native overrides): "D3D12/DXBC backend ready", water, roads and boats drawn
  (0.5 ships its shaders precompiled), a mailbox swapchain. Without them the runtime falls back to
  its CPU renderer (`vcglide_renderer = auto`). `frame_rate = 60` (option `WAL_VCTHUNDER_60FPS`,
  default on): an interpolated picture between each two of the game's ticks; headless, 33
  in-betweens of 2100 skipped for time, the game at 30 ticks a second.
- **Inputs.** The wheel and pedals are the common fake DirectInput wheel (`WAL_DINPUT_WHEEL`: X
  steering, Y gas, Z brake, its range's low end released), hooked into `VCThunder.dll` when it
  loads (`dinput::hook_module`: it resolves `DirectInput8Create` at run time). Its buttons
  (`WAL_DINPUT_WHEEL_BUTTONS`) are the virtual sticks' b1 b2 b3 b4 b6 b5 coin start service test
  up down b7 b8, numbered 1-14, bound by the ini's `[gamepad]`: boost / nitro, the three views /
  cameras, the select screens' previous / next item (b6 / b5, the runtime's `menu_prev` /
  `menu_next`), coin, start, credit, test, volume up / down (the operator menus' cursor). The real
  keyboard is filtered, XInput disabled (`xinput1_4`). The ini's only keys: the second coin slot
  (`6`, player 2's coin) and Offroad's gears (`E F G`): the runtime reads the gear whose key is
  held, neutral without one; its own shift up / down latch starts in neutral (the truck stays
  on the grid until a shift, the automatic transmission too), so the payload latches the gear
  (first at start, b5 / b6 shift up / down, b7 / b8 first / third gear) and holds its key.
- **Force feedback.** The runtime turns the game's motor DAC into a DirectInput constant force;
  the fake wheel sends it to the launcher (`WAL_DINPUT_WHEEL_FFB_OUT=1`: magnitude x gain x
  direction sign, 0 when stopped). Its sign on a real wheel is not verified (`[ffb] direction`).
- **Operator menus.** Test enters them. Hydro's network stack cleans Winsock up when it enters
  them (`WSACleanup` through the runtime): the payload's launcher connection closed and could not
  reconnect (no input in the menus): the payload holds one more Winsock reference. Volume up /
  down move, test selects, credit cancels.
- **Free play** (`WAL_FREEPLAY`): Hydro's `_coins_CreditsToStart` / `_coins_CreditsToContinue`
  (0x134508, 0x134518) answer 0 ("PRESS BOOST BUTTON TO START"); Offroad's free play flag
  (`_money_GetFreePlay` 0x1c4f1c: `[0x410e74] == 0xfeed12f8`) is held set ("FREE PLAY"). The
  code is patched once `VCThunder.dll` copied it, 1 s later (after its checksum of the unmodified
  code). Off: the operator settings' pricing (coins).
- **Display.** The runtime's borderless full screen went back to a 512x400 window under
  gamescope (0.1): its window is a borderless popup over the screen (`WAL_WINDOW_POPUP`,
  `WAL_WINDOW_SIZE=screen`), `aspect = 4:3` centers the cabinet's 4:3 picture. Option
  `WAL_VCTHUNDER_WIDESCREEN`: the runtime's Hor+ 16:9 (`aspect = 16:9`, `widescreen = true`).
- Verified headless with 0.5 (2026-11-10, GPU renderer, 60 fps): both games' attract and splash
  screens, free play and coins, Hydro's boat select and a race (throttle, steering, boost),
  Offroad's track / truck / transmission select and a race from first gear (gas, steering, shifts,
  nitro), both operator menus (navigation, Hydro's volume menu, Offroad's calibration screen),
  both games in widescreen. 0.1 was user-tested (2026-11-09).

#### Arctic Thunder

Midway's snowmobile racer (2001, `snow.exe`, Glide 3, 32-bit, the "goose" game library). The dump
is the cabinet's Windows 2000 disk copied as files; `arctic-thunder.windowsloader` (at the dump
root) names `Artic Thunder\Midway games\Arctic Thunder\snow.exe`, and `c_folders` maps
`C:\Midway Games` to the disk's `Midway games` folder. Payload at the entry point
(`payload_loader`, `xinput1_3` native), board `arcticthunder` (`arcticthunder.rs`):

- **Board.** The I/O board (serial, `magicbus.dll`) belongs to the coin and security manager
  `wincsm.exe`; `goose.dll` finds it by process name, reads
  `HKLM\Software\Midway Games\WinCSM\IOBlock` (the address in wincsm of an I/O block pointer and
  a control block pointer) and reads / writes wincsm's memory. The payload is wincsm: the blocks
  are its memory, the registry value is written at start and goose's search (`0x1000c860`) returns
  a handle of the game's own process. I/O block +8: the 0x330 bytes goose copies when the control
  flag is 0 (switch words, active low; per switch press / release counts that drive the game's
  handlers; four 10-bit analog values), +0x338 the pricing, +0x3cc the credits. Control block:
  +0x18 credits to subtract, +0x24 a service credit, +0x28 the coin lock (1 asked, 2 granted).
- **Inputs.** Players' word: bit 7 attack (the handlebar button), 0-6 directions and A-C. Coin /
  operator word (the diagnostics' names): 0 start, 4 service credit, 5 / 6 volume, 7 test, 8-12
  coins and bill. Analog 0 the handlebar (0..1020, the left stick), 1 the throttle (`accel`, or
  `b2` full). One credit a coin, one to start and to continue (the cabinet's table: four).
- **Free play.** `COIN_FREE_ONLY` of `game.env`: the game reads its settings through `getenv`
  first, the payload sets it (msvcrt `_putenv`) from `WAL_FREEPLAY`. The profile's environment
  also turns off the force feedback and its power-on calibration (it waited for the handlebar to
  follow the motor) and the 60 s DHCP wait.
- **Protection.** All 1741 textures (`*.wms`) are RC4-encrypted with a key from the cabinet's
  hard disk serial number (goose `0x10008f60`, reads it through `winio.sys` / the SCSI miniport,
  its digits a number modulo 2^28; MD5 of its 4 bytes, the base provider's salted 40-bit RC4 key)
  and flagged read-only + hidden, the only files `gobj.dll` decrypts. Without them the fonts were
  blank boxes and the first track texture an assertion. The dump's number, 0x0a6a209a, was found
  by trying the 2^28 values against the known first bytes (`05 80 00 00`): goose's serial reader
  returns it, gobj's `GetFileAttributesA` reports encrypted textures read-only + hidden, and
  goose's `CryptAcquireContextA` without a provider name gets the base provider (Wine's default is
  the enhanced one: 128-bit keys).
- **Floating point.** goose's process loop unmasks invalid / divide by zero (`_control87`, no
  `goose.ini`); Wine's `_control87` also unmasks them in MXCSR, and the Glide wrappers divide by
  zero: goose's `_control87` keeps every exception masked and MXCSR untouched.
- **Picture.** The dump's own `glide3x.dll` (nGlide 2, 2023): `NGLIDE_RESOLUTION=1` (desktop),
  `NGLIDE_ASPECT=1` (4:3 at full height), no splash (values found by trying them with
  `WAL_SCREENSHOT`, it draws through Direct3D 9). The runner's gxvk showed only a white screen
  in headless runs (not investigated further).
- **Operator menu.** The cabinet's test mode is dip switch S2-1 (dip word +6, bit 0, active
  low): wincsm closes the game and runs `diagnostics\diag.exe` (GDI menus, the game's
  `diagdll.dll` tests), which carries its own copy of goose's I/O code. `test` in the game asks
  the launcher for it (relaunch `exe=../diagnostics/diag.exe`) and the game ends; the payload in
  diag.exe answers its wincsm search (`0x40ebf0`) with its own blocks, sets its working directory
  to `C:\Midway Games\diagnostics` (it opens `\Midway Games\...` on the current drive: the
  launcher's was the dump's, on Z:), gives its `RegConnectRegistryA(".")` the local registry
  (Wine accepts only its own name) and registers the game (`WinCSM\Games`, `Default Game`).
  Menus: up / down (or volume down / up) move, a player button (attack) or test enters. S2-1
  reads off there, so Exit ("to the default game") ends diag.exe and the payload asks the launcher
  for the game again, as wincsm did.
  diag.exe's pages wait for a button in `SleepEx` / `Sleep` loops without handling messages:
  Wine put nothing drawn there on the screen (the Monitor color screens stayed black, the switch
  test lagged) until the thread looked at its queue, so its waits peek at the queue first
  (`PM_NOREMOVE`). The Monitor submenu itself was fine (an earlier empty capture was taken
  mid-redraw). Analog values move in the switch test (wheel 0 / 128 / 255, gas 0..255, start
  lit). Its labels and values overlap: the values sit at fixed pixel offsets while the fonts
  scale with the window (640x480 on the cabinet, the full screen here); cosmetic. Calibrate
  Feedback runs (throttle step) but its wheel step needs the feedback motor (none; the game
  takes the emulated, already scaled values and the profile turns the feedback off).
- **Not done.** No feedback motor, lamps, fan, seat shaker.
- Verified headless (2026-11-09): attract (demo races, high scores, tips), free play start,
  coin then start (1 credit used), driver and track select, a race with throttle and steering
  (left stick left turns left); test into the diagnostics, their menus (System Info, Diagnostics,
  Switch Test with moving analog values, Volume Levels, Monitor color screens, Calibrate
  Feedback's throttle step), Exit back to the game.

#### Ultimate Arctic Thunder

The 2004 build (new drivers and tracks, e.g. Haunted Forest), same cabinet and board
(`arcticthunder`, `arcticthunder.rs`'s `BUILDS` table, by `snow.exe`'s PE time stamp). The dump is
the cabinet's `Midway games` folder only: `ultimate-arctic-thunder.windowsloader` names
`Arctic Thunder\snow.exe`, `c_folders` maps `C:\Midway Games` to the dump root (`.`). Its goose,
gobj, diag.exe and wincsm differ from Arctic Thunder's only in their version data (same addresses);
snow.exe is a new build. The profile is Arctic Thunder's (environment settings over the dump's own
`game.env`, nGlide, keyboard mapping).

- **Textures.** Encrypted as Arctic Thunder's with another cabinet disk's number: 0x0cc4cc8d
  (found the same way against `05 80 00 00`).
- **Dongle.** snow.exe adds a parallel port dongle (`\\.\KeyDongle0` / `PARCLASS0`, a KEYLOK-style
  `kfunc(command, a, b, c)` at `0x401030`) and a monitor: `0x401620(0)` starts `ppmon.exe <pid>
  <cookie>` (not in the dump), which has 10 s to clear the cookie, else "Driver not found" and
  `FatalExit`. The payload is `kfunc`: 1 the challenge (0xaaaa 0x9c88 0x162a), the next call (its
  command and arguments built from the answer) answers 0x7fe3b2e0 (checked: 0xb2e0 low or 0x7fe3
  high, else the thread suspends itself and goose's watchdog ends the game, "PROCESSING LOOP
  TIMEOUT"); 4 / 6 read / write a word of the dongle's memory ("Play" at 0..6, which the boot
  checks, and a random word written then read back); 3 a value read twice that must match (else
  the game adds random drift); 2 / 5 no answer used. `0x401620` returns 0 (no monitor).
- Verified headless (2026-11-10): attract ("FREE PLAY"), free play start, coin ("1 CREDITS TO
  START", "1 CREDIT", 1 credit used), driver and track select (Haunted Forest), a race, test into
  the diagnostics, Exit back to the game (its title).

#### The House of the Dead 2: Remake

MegaPixel Studio's 2025 PC remake (`THE HOUSE OF THE DEAD 2 Remake.exe`, Unity 2022.3 HDRP, Mono,
64-bit, DXVK). Board `hotd2` (`hotd2.rs`, x64 build installed as `xinput1_3.dll`). The PC game plays
with the mouse and pads through Unity's Input System; its crosshairs move by the mouse's or the
sticks' motion.

- **Pads.** Unity reads pads with Windows.Gaming.Input, else XInput: the profile disables
  `windows.gaming.input` and `xinput1_4`, so it loads the payload. `pads.rs` (with
  `reload_on_left_trigger`) gives one pad, player 2's: trigger = right trigger, a shot off the
  screen or reload = left trigger, start = A, b2 = B, the stick centered, no BACK (the gamepad
  cursor toggle).
- **Player 1 = the mouse.** `input_filter::own_mouse` + posted moves and buttons (trigger the left
  button, off screen / reload the right one; the move posted again every 250 ms so a new menu sees
  a still pointer); b2 = Escape. The PC menus point and click with the gun; the payload draws a dot
  there (`pointer_d3d11`, while `Cursor.visible`: the game's cursor is the system's, at the real
  mouse).
- **Controllers.** `MP_ControllerManager.Update` (debug display only) is replaced (Mono's compiled
  code jumps to the payload): player 1 kept on `MouseController`, player 2 on the pad
  (`ForceAssignControllerToPlayerAndHandleOthers`, compared by device: the controller objects are
  made again with each level).
- **Crosshairs.** `CR_Player.handleMovingCrosshair` is replaced: the crosshair's transform placed at
  the gun in screen pixels (screen-space overlay canvas; `CR_Crosshair.getRay` shoots through its
  position), while `CR_ReadyCheckPanel.ArePlayersReady` and the player alive. `WAL_CROSSHAIR=0`
  scales it to 0 (shots unchanged).
- **Title screen, no PC menu.** `CR_MainMenu.Open` is replaced by nothing (`WAL_HOTD2_PC_MENU=1`
  keeps it): the game stays on its title screen and attract (`CR_MainMenuMovieController`: any
  input opened the menu), its `CR_SimplePressAnyKeyDisplay` text set to PRESS START (INSERT COIN
  without free play and no credit) twice a second (`TMP_Text.set_text`); player 1's start is the
  quick start, its trigger too (a campaign at most every 10 s: shots while it loads start no
  other). Verified headless: start or trigger begins chapter 1 (three shots, one campaign), INSERT
  COIN turning PRESS START at a coin.
- **Quick start.** Player 1's start while `CR_LevelLoader.IsMainMenuLoaded` (title, attract, menus)
  does what the New Campaign menu, Start New Game and the chapter selection's Play do:
  `CR_NewGampaignMenu` fields (`activeMode` = `WAL_HOTD2_MODE` arcade/original, `multiplayerMode`
  = cooperative, `difficulty` = `WAL_HOTD2_DIFFICULTY`), `prepareSaveDataForNewGame`,
  `MP_GameManager.LevelAborted`, `SetCurrentChapter(Ch1)`, `SetMultiplayerActive(false)` (player 2
  inactive), `CR_LevelLoader.LoadGameplayLevel(Ch1)`. Player 2 joins with A (the game's
  `OnPlayerJoined`, cooperative campaigns). In a chapter, start = `CR_Player.Revive()` (continue).
- **Free play** (`WAL_FREEPLAY`, default on): `CR_Data.UNLIMITED_CREDITS_ENABLED_FROM_CONTROL_PANEL`
  (the game shows FREE PLAY on its continue screen). Off: `DEFAULT_START_TOKEN_AMOUNT` = 0, coins in
  the menus are credits (start takes one, the rest become player 1's continues), coins in a chapter
  `AddPlayerTokens` for that player.
- Verified headless (2026-11-10): boot, quick start, ready check, cutscene, gameplay with both
  crosshairs exactly on the guns (corners and points checked), shots and scores, player 2 joining,
  death, continue with start (free play), coin mode credits; the PC menus clicked through with the
  gun (New Campaign, tutorial, character, chapter: the Original mode's trunk needs Tab to confirm,
  skipped by the quick start).

#### Mad Bullets

Ironbird's 2016 shooting game, the Steam release (`bin_x86\game.exe`, OpenGL legacy context,
32-bit, OpenAL; `steam_api.dll` a Steam emulator, run directly). Board `madbullets`
(`madbullets.rs`, x86 build), loaded by `payload_loader` (the game loads no XInput DLL; the
`xinput1_3` override native so the loader's `LoadLibrary` takes the payload). The profile installs
`openal` (OpenAL32.dll is not in the dump: the game did not start).

- **Input.** The game reads the mouse from its own `PeekMessageA` loop (`WM_MOUSEMOVE`, left
  button) and keys with `GetKeyState`: `input_filter::init(exe)` + `own_mouse`, the gun posted as
  the mouse (client pixels of the window's picture, re-posted every half second), trigger = left
  button, start = Escape (pause / back).
- **Reload.** The game reloads only by a touch of its bullet belt (the HUD's reload buttons,
  `onHudReload`; no key): the gun's reload (b2, its right button) or a shot off the screen (b6)
  clicks the belt (pointer at 0.15, 0.88 of the picture, left button down and up a frame apart,
  pointer back on the gun). Verified headless: an empty belt full again, a full one unchanged.
- **Crosshair.** The game's pointer is the system cursor (`cursor.cur`, at the real mouse): the
  executable's `gdi32!SwapBuffers` is hooked and a red cross drawn at the gun with the fixed
  pipeline (attributes, matrices, program and draw framebuffer saved and put back), the game's
  cursors (`LoadCursorFromFileA`, `LoadCursorA` in the executable) an invisible one;
  `WAL_CROSSHAIR=0` turns it off (the game's cursor back).
- Verified headless (2026-11-10): menu, PLAY clicked with the gun, boosts screen, gameplay with
  shots scoring at the aimed enemies, the crosshair exactly at the gun.

#### Red Gun

A Unity 4 mobile shooting game (`RedGun.exe`, Mono, 32-bit; touches, GameCenter): the dump is a
PC repack for light guns whose `Assembly-CSharp.dll` / `Assembly-CSharp-firstpass.dll` call its
own `RG*.dll` assemblies (input, display stretch and 1.5x supersampling, story scroll, menu
fixes, portable saves in the run folder's `SaveData\profile.dat`). No original assembly exists
without them: they stay; the repack's launcher, AutoHotkey scripts, cursor hider, emblem, log
and its player's save were removed from the dump (`red-gun.windowsloader` = `RedGun.exe`). Board
`redgun` (`redgun.rs`, x86 build), loaded by `payload_loader`.

- **Input.** Every touch goes through `RGDesktopInput`: `MousePosition` (`GetCursorPos`,
  `ScreenToClient`, the active window's client area), the mouse buttons and arrows
  (`GetAsyncKeyState`, only while `GetActiveWindow` is `GetForegroundWindow`). Its `user32.dll`
  `DllImport`s are the payload's (`mono_imports`): `GetCursorPos` answers the gun in client
  pixels (kept at its last place off the screen), `ScreenToClient` keeps them, both window
  queries the game's window, `GetAsyncKeyState` the launcher's buttons: trigger = left button
  (shoot, tap the menus and the story's Play button), b2 or a shot off the screen (b6) = right
  button (to cover and out: the cover reloads), the pad's directions = the arrows (out of cover
  that way). `input_filter::init(exe)`: the real keyboard and mouse never reach the game (the
  repack's F8-F10 Sinden border keys included).
- **Picture.** Direct3D 9 (the repack's launcher forced OpenGL): the common crosshair
  (`WAL_CROSSHAIR`, on: the game draws no pointer) and `WAL_HIDE_CURSOR`. The repack stretches
  the 3:2 cameras over the screen (`-rg-original-aspect` would pillarbox them).
- Verified headless (2026-11-22): title, stage select tapped with the gun, the story's Play
  button, a stage (shots, cover and peek with b2 and a shot off the screen, the enemies' hits),
  the crosshair at the gun.

#### Pull The Trigger

Digital Silkroad's 2003 one-gun shooter (two players are two cabinets linked: LINK PLAY). The dump
runs `PTW-BootTest.exe`, the decrypted build of the WibuKey-protected (`.wkcrypt`) `PTW.exe`
(OpenGL, 640x480, 32-bit), with its community `PttBootTest.dll` (imported by the executable: it
patches the executable's IAT to play the `AVI\*.mp4` videos with MFPlay in place of the MCI
`.avi` ones, stretch the window to the screen and draw FREEPLAY). Board `pullthetrigger`
(`pullthetrigger.rs`, x86 build), loaded by `payload_loader`.

- **Input.** The cabinet's gun board is a serial one on COM2 (MarshallSoft `wsc32.dll`): absent,
  the game logs "iolink setup fail" and goes on. Its window procedure takes the same from the
  mouse and keyboard: the gun is posted as the mouse (client pixels), trigger = left button;
  start = S, coin = Insert, cover = Space held (the pedal: b2, keyboard C's b7), test = Home (the
  SYSTEM MENU, at the title), Page Up / Page Down / Delete / End its navigation from the
  directions (`input_filter::init(exe)` + `own_mouse`: the real keyboard and mouse filtered).
- **Free play.** No setting: the price of a credit (`settings\coinsetting.txt`, game object +0x120
  at 0x4cc340) kept at 0, start then a shot begins a game; the community library shows FREEPLAY.
- **Display.** The library makes the game's popup window its monitor's size (`MonitorFromPoint` /
  `GetMonitorInfoW` in its `CreateWindowExA` hook) and draws the 4:3 picture in its middle: its
  `GetMonitorInfoW` answers the screen's centered 4:3 rectangle, the window is the picture and the
  dump's `bezel.png` (opening 4:3) is drawn around it (`WAL_BEZEL_FIT=stretch`).
- **Its video window.** The library's MP4 player is a child of the game's window, which it learns
  in its `CreateWindowExA` hook of the executable. `workarea.rs` kept one original per function
  for every module it hooked: the executable's call went to user32 directly, the library never saw
  the window, its child window failed ("No parent for child window") and MCI looked for the
  missing `.avi`. A slot another DLL hooked is now left to it (`iat::foreign_hook`).
- **Window manager.** `WAL_DESKTOP_UNMANAGED` / `WAL_DESKTOP_ACTIVE`: GNOME's top bar pushed the
  full-height window down (a black band at the top, the picture cut at the bottom).
- **Crosshair.** The common option (`WAL_CROSSHAIR`, on): drawn before the executable's
  `SwapBuffers` (the library's hook of it after) with `crosshair::draw_gl_window`: the OpenGL
  crosshair of a window on a part of the screen (each aim at its place on the screen, in the
  window; `draw_gl` took the window for the screen).
- **Sound.** DirectMusic: native (winetricks); with Wine's the game stopped on "DirectMusic Device
  Initialize Fail.".
- `d:\dsrinfo` (drive D: = the dump's `WindowsLoader`): the gun calibration and the rankings.
- Verified headless (2026-11-10): title, coin / start / shot to PLAYER SELECT, character and bonus
  screens, the aim at the gun, the operator menu. User 100% on the desktop (2026-11-10).

#### The House of the Dead 3

SEGA's PC release (`exe\hod3pc.exe`, Direct3D 8, 640x480 logic, 32-bit; the dump's executable
is the MYTH release, MD5 0228818e…) with the community "Hotd3pc ArcadeMod" 7.0 (Argonlefou, the
DemulShooter author). `.windowsloader`: `exe\hod3pc.exe`. Board `hotd3` (`hotd3.rs`, x86
build), loaded by `payload_loader`.

- **The mod, applied by the payload.** The mod is a .NET program (`Hotd3Arcade_Launcher.exe`):
  it starts the game under its own debugger, and at the process's first breakpoint writes its
  patches (NOPs, bytes, about 40 code caves: arcade title / attract sprites, coins and credits,
  free play, the continue screen, the PC menu skipped, fast reload without auto reload, the
  rankings and settings saves, its settings instead of the registry's), then detaches. The
  prefix has no .NET: the payload, loaded at the entry point (after the loader, as the mod's
  breakpoint), writes the same patches and caves, byte for byte, at the same RVAs (the mod's
  defaults: the MYTH release). Its settings: the dump's `Hod3Arcade.ini`, then the profile's
  `WAL_HOTD3_*` / `WAL_FREEPLAY` / `WAL_CROSSHAIR`; the display mode from
  `WAL_D3D9_WINDOWED_SIZE`. Its sprite files (the arcade title's logo, the menu extras per
  language: PRESS START, INSERT COIN, CREDITS, the digits, FREE PLAY, RELOAD) and default
  rankings are the launcher's `byte[]` .NET resources, read at start from the dump's
  `Hotd3Arcade_Launcher.exe` (`System.Resources` format, version 2): nothing of the mod in the
  repository. Without the launcher file only the guns are set up.
- **Guns (DemulShooter's `hod3pc` target).** The game's aim writes (0x46be70, 0x46be7b) and its
  trigger / reload / left / right reads (0x4b4c8c, 0x4b4cb1, 0x4b4c54, 0x4b4c0e) removed, its
  per-frame clear of the input block (0x4b4bc1) kept to the bits written by the payload. The
  payload writes each player's aim (0x767aa4 / 0x767ad8: i16 x -320..320, y 240..-240 over the
  window's picture) and buttons (0x7ecf88 / 0x7ed0f0: byte 2 bit 0 trigger, byte 3 bit 0
  reload, byte 0 0x04 / 0x08 route left / right: b3 by the gun's side of the screen, or the
  directions) every 8 ms. A shot off the screen reloads.
- **Start and coin: window keys.** The game reads its keys from `WM_KEYDOWN` (its window
  procedure 0x4b2950 compares the virtual key with each keyboard player's configured scan
  code); both players are set to the keyboard. Start = `1` / `2` (`Keyboard1pStart` /
  `Keyboard2pStart`), coin = `5` (the mod's key: a credit, the continue timers reset, its
  sound). The real keyboard and mouse are filtered (`input_filter::init(exe)`); the mod's own
  start key message at the title (its `PostMessageA`, lParam 0) gets the payload's key mark,
  its cave's two short jumps over it 3 bytes longer. DirectInput is the payload's fake
  (`WAL_DINPUT_DISABLE`).
- **Saves.** The mod's `NVRAM\HOD3.DAT` / `SAVE.DAT` paths moved beside the executable (the run
  directory: kept, the dump's `NVRAM` may be read-only).
- **Display.** The full-screen device made windowed (`WAL_D3D9_WINDOWED_SIZE`, default 1280x960)
  in a borderless window, the screen's centered 4:3 (`WAL_WINDOW_SIZE=aspect`), black around it;
  the guns aim over that picture. The game's crosshairs at the guns (`WAL_CROSSHAIR`, off: the
  mod's hidden crosshairs).
- Verified headless (2026-11-10): the arcade title (PRESS START, FREEPLAY), attract, start and
  player 2's join, the aim at the guns, shots, the score display. User 100% on the desktop
  (2026-11-10); the trigger is start too (the title, joins, continues, the cutscenes' skip:
  always, the in-game pause being disabled).

#### The House of the Dead: Remake

MegaPixel's 2022 PC remake (`The House of the Dead Remake.exe`, Unity 2020.3 HDRP, Mono, 64-bit;
the dump's build is Steam v1.0, `Assembly-CSharp.dll` MD5 70997cdf…) with the community arcade
plugin (Argonlefou's, BepInEx 5 by Unity Doorstop: `winhttp` native; its
`HotdRemake_ArcadePlugin_202204.dll` runs on this build, the 2022-07 one removes itself).
`.windowsloader`: `The House of the Dead Remake.exe`. Board `hotdr` (`hotdr.rs`, x64 build),
loaded by `payload_loader`.

- **The plugin.** Arcade title and attract (its logo, PRESS START / FREEPLAY / INSERT COINS),
  coins and credits, free play, continues with their countdown, the PC menus skipped, the
  name entry and rankings, saves in the dump's `NVRAM\saveData.sav`. Its settings are
  `ArcadeMod_Config.ini`, read at its `Awake`: the profile installs its own copy (the dump's
  untouched), the payload (at the entry point) sets the input type, the resolution, free play
  (`WAL_FREEPLAY`), the crosshairs (`WAL_CROSSHAIR`) and `WAL_HOTDR_*` (difficulty, lives,
  credits, language, blood).
- **Guns: DemulShooter's shared memory.** The plugin's MULTIPLAYER input (`InputType=1`) reads
  both guns each frame from DemulShooter's `DemulShooter_MMF_Hotdra` (mutex
  `DemulShooter_Mutex_Hotdra`): `f32` aim x / y per player (Unity's screen pixels, y from the
  bottom) at 0 / 4 and 8 / 12, trigger bytes 16 / 17, reload bytes 18 / 19, its outputs from
  20 on. The payload creates the same mapping and writes the 20 input bytes every 4 ms from
  the virtual sticks (`demul.rs`'s `player_state`: the window's picture, the resolution's
  pixels): the plugin writes the whole block back each frame, as it read it. A shot off the
  screen (or with the gun off it) only reloads; the right button (b2) reloads.
- **Keys.** Start `1` / `2`, coin `5`: Unity's keys, posted to the window (`demul.rs`'s
  `update_keys`, player 2's start by `WAL_DEMUL_KEYS_P2`); the trigger is start too (game
  start, join, continue, cutscene skip). The real keyboard and mouse are filtered, Rewired's
  DirectInput is the payload's fake (`WAL_DINPUT_DISABLE`).
- **Resolution: 1280x720 (`WAL_HOTDR_RESOLUTION`).** At 1920x1080 the game reset an AMD iGPU
  (Radeon 860M, RADV) at its first loading screen, with or without the plugin: an `amdgpu` gfx
  ring timeout from DXVK's submit thread, no VM fault. `RADV_DEBUG=hang` showed the draw: a
  full screen triangle whose pixel shader loops 8192 samples (a GGX BRDF integration) over a
  1920x1080 target, longer than the kernel's timeout on 8 CUs (not `nodcc`, `syncshaders`,
  `zeroWorkgroupMemory`, `-force-gfx-direct`, the plugin's graphics settings). At 1280x720 no
  reset; Unity scales the picture to the screen and the guns aim in its pixels
  (`WAL_DEMUL_RESOLUTION`, set by the payload). The option offers 1600x900 and 1920x1080 for
  stronger GPUs.
- Verified headless (2026-11-10): the arcade title (PRESS START, FREEPLAY), start and player 2's
  join, the intro's skip by start, gameplay. User 100% on the desktop (2026-11-10).

#### Plants vs. Zombies: The Last Stand

Sega Amusements / Hollywood Gaming's 2014 redemption gun game (one pea shooter, a portrait
1080x1920 monitor). Two programs: `Shell.exe` (Hollywood Gaming's shell 1.4.4i, Direct3D 9,
32-bit) runs the game, `pvz\Pvz.exe` (Unity 4.3, 32-bit) only draws it: the Shell sends every
screen, wave and zombie on `127.0.0.1:18888`, the game answers with its events. The dump is the
cabinet's `C:\sega` (`c_folders: sega: .`); `.windowsloader`: `shell\Shell.exe` (the community
folder; the cabinet's own `Shell` 1.0.0 stops on "ERROR! UPDATE FAILED"). Board `pvz`
(`pvz.rs`, x86 build), loaded by `payload_loader` (`xinput1_3` native: with Wine's own loaded
instead the Shell ran unpatched, and its cleanup deleted the dump's `pvz` folder).

- **The Shell.** The community `dk2win32.dll`'s patches, byte for byte (`WAL_PATCHES`): the
  Dinkey dongle and security key, the install checksum, the encrypted game path, the I/O board,
  the reboot / folder deletion / desktop changes (`0x135f0`), the update errors. The dongle
  library is the cabinet's (`files:`; the community one remaps `C:\SEGA` for `C:\sega\shell`
  only). `backup\pvz` stays: the Shell checks its `Install.ini` against the game's each start.
  The Shell's `CreateProcessA` of `Pvz.exe` goes through `wal-loader`; its windows are hidden
  while the game's (`UnityWndClass`) is shown.
- **Start and coins.** The Shell leaves its attract loop only on a coin or the START button
  (the I/O board's, patched out): the payload writes its board's start byte (`0x1120ca`) and
  increments its coin meter (`u16` at `0x112131`, the main loop adds its increase to the
  credits). The trigger is start too: from the attract, in free play (`ShellData.ini`), the
  "SHOOT TO START" screen, whose button a shot presses.
- **The gun: the mouse.** The community `Game.ini`'s `UseMouseController=1` makes the game aim
  at `Input.mousePosition`, every shot `Fire1`. The payload posts the cursor (in the game's
  1080x1920 pixels, Unity's `GetCursorPos` answered) and the left button (a message and a raw
  report); the dump's BepInEx plugin is not loaded (`winhttp` builtin).
- **Portrait.** `WAL_DESKTOP_SIZE=1080x1920` (fitted on the screen), the Direct3D 9 back
  buffers at that size (`WAL_D3D9_WINDOWED_SIZE`), the dump's `bezel.png` around it.
  `WAL_D3D9_KEEP_WINDOW=desktop` (new): Unity creates its device on its hidden 320x240 window;
  shown at that size its render targets were that small (the background untextured), over the
  whole screen the picture was stretched: shown over the fitted desktop instead.
  `WAL_DESKTOP_ACTIVE` / `WAL_DESKTOP_UNMANAGED`: the Shell kept the focus, Unity then ignored
  the gun.
- Verified headless (2026-11-10): the attract, START, a game (waves, score, results), the aim.
  User 100% on the desktop (2026-11-10). Test and service (the Shell's DirectInput keyboard)
  are not mapped.

#### Savage Quest

Immersia / Angel Studios' 1999 DOS game (DOS4GW, 3dfx Voodoo 2): the player is a T-Rex. The
dump is the cabinet's disk (MS-DOS 6.22, `IMMERSIA\BIN\RUN.BAT`, `SQ05\SQ\BIN\SQ.BAT`) with
the community `winsavage.exe` (`.windowsloader`: `SQ05\SQ\BIN\winsavage.exe`, 32-bit, PE
time stamp 0x612E771B). That loader maps `PSAVAGE.EXE` ("SQ v0.92 May 13 1999") flat, runs it
with the dump's dgVoodoo `Glide2x.dll` (its `dgVoodoo.conf`) and DirectSound, and reads one
XInput pad (`LoadLibraryA("xinput1_3.dll")`). Board `savagequest` (`savagequest.rs`, x86
build), loaded by `payload_loader`.

- **Pad.** Each frame `winsavage.exe` takes the first connected pad into the game's GCI joystick
  (game +0x4fe104, its joystick at +0x3c): +0x79c = LY / 32767 (the game's x, +right), +0x7a4 =
  LX / 32767 (its y, +back), +0x7ac bit 0 A, 1 X, 2 Y, 3 START. The payload's pad: the stick
  (or the directions, at full deflection) with its axes swapped for that, b1 bite (A), b2 roar
  (X), b3 run (Y: the stick's thumb button, double press headbutt), start (START).
- **Keyboard.** The loader's window keys become DOS scancodes in the game's keyboard array; the
  real keyboard is filtered (the executable's `PeekMessageW`).
- **Graphics.** The dump's dgVoodoo (Direct3D 11 on DXVK), not the runner's gxvk: with gxvk the
  foliage, distant creatures and HUD parts were black.
- **Not done.** Coins and the operator menu: they come from the cabinet's Gandalf serial board
  (`ImmCoinOpToolkit`, `PROTOCOL.IDB`), which `winsavage.exe` does not emulate. Free play is
  the dump's own setting (its encrypted `IFF\DATABASE\SETUP.IDB`): `WAL_FREEPLAY` does not change
  it.
- Verified headless (2026-11-10): title, level select, intro, stick, bite, roar. User 100% on
  the desktop (2026-11-10).

#### Bounty Hunter

GCTECH's striking game (`bh.exe`, 2002, Power Render 4 on Direct3D 8, 32-bit, UPX-packed,
640x480 on a vertical monitor): the player punches and kicks eight pads (two rows of punch
pads, two of foot pads, left and right) where the targets light up; bosses picked with the pads
(a punch moves, a foot selects). `.windowsloader`: `bh.exe`. The payload is loaded at the
entry point (`payload_loader`, `xinput1_3` native), board `bountyhunter` (`bountyhunter.rs`):

- **Packed.** UPX: the payload starts before the stub unpacks the program; the stub fills the
  import table with `GetProcAddress`, which the payload hooks (chained to the common
  DirectInput's): the serial functions are the emulation's (`serial::replacement`). Its first
  call comes once the code is unpacked: the code patches are written then.
- **Board.** COM1, 57600 bauds (`0x4129c4`), used when the operator settings
  (`BountyHunter.GC`, `DataSetting.exe`'s, read at `0x4141c0`) say so (`+0x4b0`). The dump's file
  is set for the keyboard: hidden, the game starts with its defaults (board on). Packets of 5
  bytes `xx, cmd, data, xx, sum` (`sum`: the complement of the first four's sum), read once
  per frame (`0x412ae0`, dispatched at `0x412c20`): `4` the pads (bits 0-3 the left pads, 4-7
  the right ones, top to bottom: punch high, punch low, foot high, foot low), latched until the
  frame's end; `1` a coin, `2` a service credit, `3` the setup menu. The game's `FF 06 01 n`
  / `FF 05` commands get no answer. A pad press is sent once (pads are struck; a held button
  repeated every frame: the setup menu ran several steps per press).
- **Keyboard.** The window procedure takes the development keys (`0x413c20`: numpad 8 / 9,
  5 / 6, 2 / 3, down / up the pads, `Tab` coin, `F1` setup, `F2` service, test keys):
  skipped (`0x413c32` jumps to the default procedure). DirectInput keyboard (Escape quits):
  the common fake one (`WAL_DINPUT_DISABLE`).
- **Loading.** The engine's allocations go through a leak tracker (`0x475f30` / `0x476110`): a
  list node per block, each free walking the list from its head; the boot's loading took 2.5
  minutes. Both jump to the payload's: the same blocks (zeroed, two `0xeeeeeeee` guards) from
  the game's C runtime (`0x4a4eaa` / `0x4a4b4e`), no list. Loading: about 10 s.
- **Free play.** `setup.dat` (`coins per credit, credits per coin`, read at `0x415500`, written
  by the setup menu) is copied in the game's object (`[0x4cfd50]`, `+0x1e0`): 0 coins plays
  free (any pad starts, "FREE PLAY" on the title). `WAL_FREEPLAY` writes 0 there once the
  object exists (`[0x4cfd50]` holds packed data until then: its value before the program runs is
  ignored). The dump's `setup.dat` is hidden: the game's default (1 coin, 1 credit), then the
  run folder's.
- **Fights.** Timers on `timeGetTime` (`0x4155d0` sets `[start, unit]`, `0x4155f0` gives the
  units elapsed); the fight's unit is the operator settings' `+0x490` (15 ms, `DataSetting.exe`'s
  target timer; the dump's file and the game's defaults agree) times the opponent's speed (1 to
  4, 2 for the first boss). While the opponent attacks (`0x4022f0`), a target lights every 11
  units, appears for 10 frames, then must be struck within 11 units (330 ms against the first
  boss), else the opponent hits (`0x403a30`: a 42-frame hit, `+0x2d4`); the player's own targets
  last 31 units. A pad struck that is not lit and ready (another pad, or the right one while its
  target still appears) is the opponent's hit too (`0x4021f0`): with a gamepad's eight buttons,
  four to six hits in a second or two. `WAL_BOUNTYHUNTER_FORGIVING` (GUI "Forgiving strikes",
  default 1) ignores those strikes (`0x402292`'s `jz` to the function's end);
  `WAL_BOUNTYHUNTER_TARGET_TIME` (GUI "Target time", percent, profile 300: 1 s against the
  first boss) scales `+0x490` once the game's object exists. The frame-counted parts keep
  60 fps: `DXVK_CONFIG` `dxgi.maxFrameRate = 60` (this DXVK ignores `DXVK_FRAME_RATE`).
- **Display.** The dump's rotation setup (ArcCabView): dgVoodoo's `D3D8.dll` (Direct3D 11),
  ReShade 4.9's `d3d11.dll` rotating the picture into the dump's bezel (`reshade_files`,
  `d3dcompiler_47`), on DXVK: on wined3d, ReShade's OpenGL hooks looped in
  `wglCreateContext` / `wglCreateLayerContext` and the boot hung at random. Without ReShade
  (the picture sideways), wined3d is needed: DXVK's Direct3D 8 crashes in the game's state block
  calls at its device setup (`CaptureStateBlock` / `ApplyStateBlock`).

#### Friction

Venum Spyder's two-gun shooter (`Friction.exe`, 2006, Direct3D 9, 32-bit; the dump's game set to
1920x1080). `.windowsloader`: `Friction.exe`. The game loads its gun board's library
(`LoadLibraryA("vsIOBoard.dll")`, its functions by name, cdecl); the dump has a community
replacement (keyboard / mouse / XInput, DemulShooter's target, its own patches of the game):
the payload is the library instead (`payload_install: [VSIOBOARD.dll]`), board `vsioboard`
(`vsioboard.rs`):

- **Listener.** `vsIOBoard_AddListener` registers a C++ object; the board's thread calls its
  methods (thiscall) every 16 ms: `[0](event)` each gun's state (`{u32 2, u32 player, u16 1,
  u16 x, u16 y, u16 buttons}`: x 160..480 and y 120..360 the picture's width and height, mapped
  by the game through `vsIOBoard_Calibrate`; buttons 5 the trigger, 2 reload), `[1](mech)` a coin
  (1 / 2 the players' slots, 3 a service credit: one coin), `[2](1)` the service button (the
  operator console: next item; start selects), `[3](player)` a start button.
  Each event with the trigger is a shot: a held trigger is reported at its press only, or with
  `vsIOBoard_SetUpGun(player, auto, _, frames)`'s auto fire every `frames` events (reported on
  every event, a held trigger emptied the gun at once). The other functions answer as the
  community library did.
- **Game patches.** The community library's `RebootDisable` / `DInputDisable` patches of the
  game: the profile's `WAL_PATCHES` (the reboot skipped, the game's DirectInput mouse and keyboard
  reading skipped); its DirectInput is the common fake one.
- **Free play.** None in the game (coins per play / continue, `HKLM\Software\VenumSpyder`, read
  at `0x44b680`, default 2): with `WAL_FREEPLAY`, the coin object (`[0x5450c4]`: coins `+0`, a
  play's price `+4`, at most 420) is kept at 99 plays (the game shows CREDITS: 99) and its spend
  (`0x44ba47`) takes nothing (`sub [esi], eax` at `0x44ba64` made `nop`s).
- **Shot = start.** A trigger press is also its player's start (`[3]`, a bit per player): a shot
  starts in the attract, joins player 2, continues. The listener's start does nothing while the
  operator console is open (`[game+0x85]`), where the guns' own trigger acts.
- **Crosshairs.** The common crosshair option (`WAL_CROSSHAIR`, on by default) draws the guns over
  each `Present` (P1 blue, P2 red, hidden after a few seconds without moving); the dump's ReShade
  (`d3d9.dll`, crosshair pictures) is hidden. Off the screen, the trigger reloads
  (`gun.offscreen: b6`).
- **Display.** The game looks for its 1920x1080 mode in the adapter's modes ("Unable to detect
  current video mode.", `0x470c09`, on Batocera's 1600x1200 screen): `WAL_D3D9_WINDOWED_SIZE`
  adds it and makes the device windowed, in a borderless window on a 1920x1080 desktop
  stretched over the screen (`WAL_DESKTOP_SIZE` / `STRETCH`, a wide game on a 4:3 screen). Its
  viewport is the client size of its `WM_SIZE` (`0x473306`), sent while `CreateWindowEx` makes
  the window, before the desktop module subclassed it (1600x1200 of the 1920x1080 back buffer:
  the picture in the left of the screen): with `WAL_DESKTOP_CLIENT` that `WM_SIZE` is sent again
  once subclassed, in desktop units. The crosshairs map the guns onto the whole screen there
  (`picture_rect`: a stretched desktop is not letterboxed).
- `WAL_VSIOBOARD_TRACE=1` logs the guns' events at each button change.

#### Wild West Shoot Out

Yingqi's two-gun western shooter (`CowBoy.exe`, Unity 5.6, Mono, 32-bit, Direct3D 11; the player
is the executable; the cabinet's 16:9 screen). The dump keeps BepInEx 5.4 (Unity Doorstop's
`winhttp.dll`) and Argonlefou's DemulShooter plugin: not loaded (`winhttp` builtin), the
payload is the cabinet's hardware instead. `.windowsloader`: `CowBoy.exe`. Board `wws`
(`wws.rs`, x86 build):

- **The I/O board.** `LSerialPort` opens COM1 (38400 bauds; 8-byte frames `FF <head> <6
  bytes>`) through Mono's `SerialPort` (`kernel32` `DllImport`s): an emulated device
  (`serial.rs` by `mono_imports`). The game's I/O check (`5A` and six random bytes) is echoed;
  the board sends `DD` with each gun's trigger (byte 1 + its number) and the operator buttons in
  byte 1 (16 test: the settings, 128 select) on each change, and `CC <player> <count>` per coin
  (its 16 bits in nibbles; the game sends it back).
- **The camera guns.** `BaseCamera` (the MindVision SDK, whose `MVCAMSDK.dll` does not load under
  Wine: a `DllNotFoundException` stopped the gun system's start) never calls the SDK: its methods
  and property accessors patched in their IL (`Play`, `InitCamera`, `GetFrameData` true, the
  statuses success, the rest `ret`). The guns' places are `BaseData.Point` (per gun,
  `BaseGun.FrameData`): `BaseGun.Update` (the camera frames' parsing) is the payload's
  (`Mono::replace`), writing each gun's place as a fraction of Unity's picture (y from the
  bottom), the invalid point (-1, -1) off the picture. The calibration
  (`BaseCalibrate.GetFinalScreenPoint`) is made the identity. The game's shots, crosshairs and
  reloads follow: a reload is the game's, a shot with the gun pointed away for 6 physics frames;
  the reload button (b2, b3) points the gun away 200 ms, then shoots.
- **The crosshairs.** `BaseData.get_ScreenPoint` (their places) multiplies by `Screen`'s size,
  their canvas being 1920 units wide (the cabinet's screen): its screen size calls made the
  canvas's units (`ldc.r4`; the same at 1920x1080), and its camera jitter filter
  (`MVConfig.Correct`, 8 units: the crosshair moved in steps) removed.
- **The dongle.** `BaseCom.CheckDog` returns at once (IL).
- **Picture.** 1920x1080 full screen (the profile's Unity arguments; its registry default was
  1024x768): the attract's frame and the intros' black bars are laid out for 16:9 (at 1440x1080
  the 3D scene showed around them); the aim is the gun's place in that picture
  (`WAL_DEMUL_RESOLUTION`, `demul.rs`'s mapping).
- **Inputs.** The cabinet has no start buttons: a shot starts (start = the trigger). Coins per
  player (the board's), test opens the settings, service selects.
- **Settings.** The profile installs the dump's `GameConfig.xml` (and `GameCount.xml`, credits
  from zero) at each start; `WAL_ARCADEPC_XML` (`xmlset.rs`) sets `Free` from `WAL_FREEPLAY` and
  `FrontSight` from `WAL_CROSSHAIR`.
- **Doorstop and the payload's hooks** (with the plugin, before): the payload's d3d9 shims hook
  the game modules' `GetProcAddress` imports (`late_hooks.rs`); an import already holding
  another DLL's hook (Doorstop's) is left alone, never the original of the payload's (endless
  recursion, a stack overflow otherwise).
- Verified headless (2026-11-10): the board's check and coins, attract with free play, stage map,
  a level, the crosshairs at the guns (the game's computed points read back). User 100% on the
  desktop without the plugin (2026-11-10): aim, shots, reloads (off screen, right button),
  coins.

#### Mars Sortie

MRCQ's four-gun shooter ("TJZS", `Shooter.exe`, Unity 5.4, Mono `mono.dll`, 64-bit; the player
is the executable). The dump keeps BepInEx (Unity Doorstop's `winhttp.dll`) and Argonlefou's
DemulShooter plugin: not loaded (`winhttp` builtin), the payload is the cabinet's hardware
instead. `.windowsloader`: `Shooter.exe`. Board `marssortie` (`marssortie.rs`):

- **The guns.** The laser camera's spots are `MRCQ.Hardware.GetInputAxis` ("x01".."y04", a
  fraction of the camera's picture, y from the bottom): replaced (`Mono::replace`, the name a
  managed string) by each gun's place on Unity's picture (`demul.rs`'s mapping,
  `WAL_DEMUL_RESOLUTION=1680x1050`), which the game's `LaserLocator` turns into the screen
  through the dump's `LaserCamera.dat` (an identity map but for its offsets). Unity at
  1680x1050 (16:10, the profile's `-screen-width` / `-screen-height`; the cabinet's run.bat had
  1280x800).
- **Buttons: the game's keys.** Each GMB board signal has a keyboard key in the game's signal
  map (`SignalKey`'s simulator, in `sharedassets0.assets`): fire `a s d f` (a station's shot
  starts it: start is that shot), weapon switch `q w e r` (also its start signal's key, which
  does not start it), coins `1 2 3 4`, and space / the arrows for the operator menus: posted to
  the window (`demul.rs`'s `update_keys`, `WAL_DEMUL_KEYS_P2..P4` each station's own).
- **The absent hardware.** `SystemError.SetIOBoardError` / `SetLaserCamError` return at once,
  `SuperDogManager.DoCheckKey` is true (IL; the lookups need a thread attached to Mono, the
  check's nested type loaded).
- **English.** `Localization.get_Language` returns the `"English"` literal of `Load` (its user
  string found with `mono_ldstr`, payload-common's `Mono::user_string`): the dump's default was
  Chinese; the operator menu's language choice no longer changes it.
- **Settings (`marssortie.rs`).** Getters made constants by IL patches before their first call
  (`nop`s, `ldc.i4.<n>`, `ret`, so callers inlining them compile the patch; Unity 5.4's scripts
  run in a child domain, its static fields out of the payload's reach): free play
  (`WAL_FREEPLAY`) as the coins per game / per continue 0 (`GameDataBase.GetCoinsPerGame`,
  `GetCoinsPerGame2` and the instance getters), the crosshairs (`WAL_CROSSHAIR`) as
  `GameData.DisplayHairCross` (the game's own crosses); the players' photos are the
  game's (its webcam when present, blank photos without one: both work). The Sinden lightguns'
  cameras are hidden from its webcams (`webcam::skip_sinden`, payload-common: the DirectShow
  device list's `IEnumMoniker::Next` skips a `FriendlyName` containing "sinden", hooked in the
  game's modules, the DLLs of its directory loaded later too: Unity's `UnityPlayer.dll`): the game takes
  the first webcam, on the box a gun's (held by the Sinden software).
- **Crosshairs of the players only.** The game shows every station's cross (`HairCrossManager`),
  and with free play (price 0) every station plays from a stage's start: `HairCrossManager.Update`
  is rewritten in place (same size) to `SetActive(ScoreManager.IsPlaying(i) &&
  PropWeaponSpawner.IsDefaultWeaponMounted(i))` each frame, the default weapon being given at a
  playing station's first shot: a cross appears from its player's first shot in a stage, none in
  the attract or the stage select. Checked against the shipped body (this build's tokens).
- **Operator menus.** Space (OK) in the attract opens them (Device, Account, Setup, License,
  Leaderboard). They are Unity UI driven by the keypad: `MRCQ.UIInputHelper` calls
  `keybd_event` (keypad 8 5 4 6 +) for the board's up / down / left / right / OK, messages the
  keyboard filter drops: that `DllImport` is the payload's (`mono_imports`), the keys posted as
  the payload's own, a key's per-frame repeats dropped.
- **Records.** `GameRecords1.dat` / `GameRecords2.dat` (credits, accounting, the price) hidden
  from the run folder: the game makes its own there (price 2 coins, 1 a continue), the dump's
  untouched.
- Verified headless (2026-11-10): attract in free play, both players started by a shot, stage
  select, shots scoring for both (30, 30, 10, 20), both crosshairs where aimed, coins counted
  per station with free play off, operator menu opened, navigated, Setup entered (with the
  plugin). Without it: start, stage select in English, shots where aimed headless; user 100% on
  the desktop (2026-11-10), four players.

#### Family Guy Bowling Arcade

Team Play's trackball bowling game (`bowling.exe`, Unity 5.4, Mono, 64-bit). The dump is the
Linux cabinet's game folder (`bowling.x86_64`, `bowling_Data` with `Plugins/x86_64/
libteamplayio.so`, `libserialio.so`) with Unity's Windows player added, and a BepInEx loader
(`winhttp.dll`) the profile disables (`winhttp: b`): the game runs unmodified.
`.windowsloader`: `bowling.exe`. Board `teamplay` (`teamplay.rs`):

- **The I/O library.** The game's `DllImport("teamplayio")` / `("serialio")` have no Windows
  library: stand-in handles (`mono_imports::stand_in`), every function the payload's. The
  board's input state (`IO_GetInputState`: start `0x400`, left `0x200`, right `0x800`, select
  `0x1000`, adjustables `0x40`, service credit `0x8`; the game makes the edges), coins as cash in
  cents (`IO_DefineCoinMech`'s cents a coin, `IO_NewCoinCount`, `IO_CashAvailable`,
  `IO_UseCash`; the game calls `NewCoinCount` with the mech as its board), secure with no
  cabinet flags (`IO_IsSecure`), connected, versions, the time; outputs, tickets, comm links,
  the printer's serial port accepted and dropped.
- **The trackball** (`IO_SpinnerGetCurrentValue`, spinners 8 / 9 read once a frame, times 0.033
  in the game, spinner 8 negated): the mouse's wrapping counters (`mouse_wrap` on `rx` / `ry`:
  a real trackball or a mouse) since the last read, plus the left stick's tilt (up to
  `WAL_TEAMPLAY_STICK` = 45 counts a frame: the back swing wants 0.87 a frame, the throw 0.435
  for 8 frames).
- **Settings.** The profile installs the dump's `Adjustables` (and `.bak`: `key|value|` text)
  at each start, the payload sets its `freePlayOn` from `WAL_FREEPLAY`; the audits are hidden
  (made in the run folder).
- Verified headless (2026-11-10): attract, start, game type, players, bowler select by the
  trackball's x, back swing and throws (pins down), coins (25 cents each) with free play off,
  the operator menu (test) navigated by the trackball, System Information entered.

#### Pop Moto

Tecway's motorbike racing game (`fightmoto.exe`, the 3D GameStudio engine `acknex.dll`,
Direct3D 9, 32-bit; English build `fightmoto_En10_3_19-10`). `.windowsloader`: `fightmoto.exe`.
The dump carries a community `USB_board.dll` (with its source: XInput, keyboard, raw mouse), a
dgVoodoo `D3D9.dll` and ReShade's `d3d11.dll`: the profile hides both renderers (Wine's
Direct3D 9) and installs the payload as `USB_board.dll` (board `popmoto`, `popmoto.rs`), an
engine plugin the game's scripts call (cdecl, by name):

- **Inputs.** `getJoy_x(0)` the balance plate handlebar (0..255, 128 centered: the left stick,
  or full lock with left / right), `getJoy_x(1)` / `getJoy_y` the throttle lever (128 + the
  accelerator - the brake: the pedals, or b1 / b2 full), `isButtonDown` 0 start, 1 item (b3),
  2 test, `getCoinSum` 1 per coin. Tickets, counters and lamps do nothing.
- **Engine patches.** `A6_DLLAPI` (the plugin entry, called when the engine loads the
  library) does what the community library did: the compiled scripts' code (at
  `[acknex.dll+0x21ab1c]`) gets two `sete al` (+0x5283c, +0x17ef7f) replaced by `nop`s, and
  `GS_XSocket_CS.dll`'s `x_connect_to_sever` returns at once (one cabinet, no server).
- **Free play.** `config.ini` `[Config]` `gamemode` (1 free: FREE MODE on the screens) set from
  `WAL_FREEPLAY` at start, the file's other bytes kept (GBK comments, CRLF).
- Verified headless (2026-11-10): attract, coins (CREDIT counter), free mode, start, mode /
  team / mission select with the handlebar, a race (throttle to 260 km/h, steering, the item
  prompt). The boot's WMV logos show black; the test menu not reached yet. User 100%
  (2026-11-10). Pads: the triggers are the throttle lever (r2 forward, l2 back); keyboard:
  Left / Right handlebar, Up / Down throttle (ramped 0.3 s).

#### Senninha GP

DiverBras' kart racing game (2007, Brazil; 3D GameStudio engine `acknex.dll`, Direct3D 9,
32-bit, 800x600). `.windowsloader`: `interface.exe` (the menus). The game is several engine
programs that start one another (the engine's `exec`, `CreateProcessA`) and end: `interface.exe`
(attract, pilot and track select) starts `bin\<track>\seninha.exe -cr<credits> -np<n>` (asia,
america, europa, interlagos), a race ends with `..\winexec\winexec.exe` (the cabinet's helper
that only starts `..\..\interface.exe`), the test button starts `bin\config\config.exe` (the
operator menu), a record its holder's webcam photo (`bin\recordes\recordcam.exe`, then the
menus). The cabinet's `starter.exe` / `SenninhaServer.exe` (RakNet, linked cabinets) are not
needed for one cabinet. Every program loads the cabinet's input library `bin\s_input.dll` (the
dump's is a community one, with its source in `src/`): the payload is installed there (board
`senninha`, `senninha.rs`), cdecl functions by name, values in the engine's 22.10 fixed point:

- **Inputs.** `WheelValue` the wheel (-1..1, left positive: the left stick, left / right full
  lock), `AccelValue` / `BrakeValue` the pedals (0..1: the pedals), `ButtonDown` the switches: bit
  0 service (a credit), 1 test, 2 camera (b3), 4 item (b2), 5 boost (b1), 6 start, 7 coin (the
  operator menu's input test names them; the community library had coin and service swapped).
  Lamps, tickets, shaker and force feedback do nothing. The operator menu: boost / item up and
  down, start confirms, camera back; pilot select confirms with the accelerator.
- **Programs.** The payload's `CreateProcessA` (acknex.dll's import) asks the launcher to start
  the next program (a relaunch `exe=<path from the root> cwd=<its folder> <arguments>`, the root
  being the folder above `bin\s_input.dll`) and tells the engine it started: the launcher follows
  the game from program to program. `winexec.exe` and `recordcam.exe` (no webcam: the rankings
  keep their default picture) are relaunched as `interface.exe`.
- **Free play.** The operator menu's FREE PLAY is `bin\config_senninha.ini` `[Coin]` `value=0`
  (credits) for `part=1` (plays): the screens show JOGO LIVRE. `WAL_FREEPLAY` sets it at start
  (off: back to 1 for 0 when it was free); the engine reads the file before it loads its plugins,
  so when the payload changes it the menus are started again (once).
- `A6_DLLAPI` (the engine's plugin entry) is shared with Pop Moto's library (lib.rs): Pop Moto's
  script patches only on its board.
- Verified headless (2026-11-10): attract, coins (CRÉDITOS), free play (JOGO LIVRE), pilot and
  track select, a race on Ásia (throttle, steering, laps, FIM DE JOGO), back to the menus, the
  operator menu (input test of every switch, wheel and pedals, the credit settings).
  User 100% on the desktop (2026-11-10). There a program ending after its hand-off may crash in
  Wine's native code (SIGSEGV, core dump): the launcher starts the next program all the same.

#### Powerboat GT

Injoy Motion's motion seat boat racing game (2008, the Aquadelic GT engine, Delphi, OpenGL,
32-bit, 1024x768). `.windowsloader`: `AquadelicGT\Run-ENG-V1.7.exe`. On the cabinet Batchrun
started the Z360 motion seat program, the interface program (`PBZ360-GAMEINTERFACE`: the A823
I/O board, wheel, throttle, buttons, coins) and the game, which share `MemAPI32.dll`'s memory
("IOIMAGE2", `IoImage.tab`). The game loads `Memapi32.dll` by name and only uses `GDEGetBit` /
`GDESetBit` on register 0x30 (one dword per index): the payload is that library
(`payload_install: [AquadelicGT/MemAPI32.dll]`, board `powerboat`, `powerboat.rs`, exports
`memapi32.def`) and answers for both programs. The dump's `Aquadelic_GT_Patch.rar` is the PC
retail game (its `Run.exe`, menus, a save): not used.

- **Inputs.** 0x1c0 the wheel (0x8000 centred, higher right; the game's ±10000 dead zone is
  skipped so a pad steers at once), 0x1c1 the throttle (0x8000 at rest, lower forward, the
  interface's 1000..65535), 0x1c4 start / OK, 0x1c5 a second button, 0x1c6 nitro, 0x1c7 the
  camera index (stepped by the view button).
- **Handshakes.** Attract is 0x24 = 0 with 0x25c = 0 (any other pair shows the game's waiting
  picture). Start with credits (or free play): 0x25c = 3 (2 when `System.ini` `GameStatus` bit 1),
  0x24 = 3. Game over (the game's 0x24 = 5): its picture until the game clears 0x25c (3 s), then
  0x24 = 0. Continue screen (0x1c8 = 1): start with credits answers 2. Race start (the game's
  0x1ae = 1, on a restart): the seat is home at once (2); at a game's start it is 2 too (the
  race intro's timer only counts while 0x1ae is 2: at 0 the boat stays held at the start line).
  0x1cf holds credits + 1, 0x1d0 the coins; credits
  per game / continue from the profile (`WAL_POWERBOAT_COINS_GAME` / `_CONTINUE`, 1: the dump's
  `..\OpMenu\GameInfo.db` says 4 / 2 and "Waiting..." shows no coins), free play from
  `WAL_FREEPLAY` (the game has none of its own: the interface program had it). The motion data
  the game writes (0x0c, 0x1e..0x23) and its lamps (0x1de, 0x1df) are not used.
- **CPU check.** A unit initialization (0x5f5788, run before the others) brackets `cpuid` with
  16-bit `pushaw` / `popaw`: the registers' high words keep `cpuid`'s values. A CPU whose leaf
  0x80000001 returns EBX bits above 15 (a Ryzen's package type) leaves the unit loop's counter
  (EBX) past the unit count, the loop ends after unit 66 and the others never initialize (an
  access violation at 0x5d2c3e, reading the fonts of `Engine.ini`). The payload patches them to
  32-bit `pusha` / `popa`; it is loaded at the executable's entry point (`payload_loader`).
- **Focus.** `Engine.ini` `PauseNonActive=1`: the game pauses when its window loses the focus
  (its deactivation handler, 0x5ef570; 0x5ef61c resumes it on activation); on a desktop the
  loading screen stayed still behind another window. The payload never pauses it (`je` -> `jmp`
  at 0x5ef599, the deactivation handler's PauseNonActive test).
- **Idle screen.** The game has no attract of its own (the cabinet's front end had it): its
  idle screen shows `IdleLoading.jpg` ("Loading...") while 0x24 and 0x25c are both 0 (the
  interface program still booting) and `IdleWaiting.jpg` ("Waiting...") for any other pair
  (0x52c118). The payload answered 0 / 0 in attract: "Loading..." stayed until a start, as if
  the boot hung. Attract is 0x24 = 1 now (after a game over too), and a game starts by itself
  there with credits (free play: always), at boot and after a game over: the start the cabinet's
  front end gave.
- **Loading.** The start-up loading took 45-75 s: the textures' JPEG decoding converts each
  coefficient with `System.Trunc` (0x403328), which switches the x87 control word to truncation
  around a `fistp` and back (`fldcw` stalls). The payload replaces its body with SSE3 `fisttp`
  (the same truncation without the control word): attract after about 11 s.
- **Motion seat polling.** The render loop (0x594e54) calls the seat update (0x595c8c: its
  registers through MemAPI, then `Sleep(5)`) on every frame. It is also the race's input
  update: skipping it (28f41cf) left the boat deaf to the wheel and throttle in races (the
  menus read them elsewhere), so it runs.
- **Save.** `Game\Profiles.xml` holds the cabinet's pilots (without one the game asks for a new
  profile with the keyboard). It is signed (`Integrity`): the dump's was edited by hand and ends
  with a second XML declaration (MSXML: EDOMParseError at boot). The payload removes the text
  after `</Profiles>` (once) and makes the signature check pass (`jne` -> `jmp` at 0x536293).
- **Videos.** The boat selection AVIs are MS-MPEG4 v2 (`MP42`, stream handler `ffds`), played
  through Video for Windows by `DirectorAVI.dll` (`AVIStreamGetFrame`): the runner's
  `mpg4c32.dll` (GE-Proton patches `0135-winedmo-output-bottom-up-rgb-for-a-negative-default-
  stride`, `0136-mpg4c32-add-a-microsoft-mpeg-4-video-for-windows-decoder`, branch
  `vfw-mpg4c32-decoder`) decodes them through the WMVideo decoder MFT; the profile registers it
  (`WAL_VFW_CODECS=vidc.MP42=mpg4c32.dll`) for prefixes made before. Without a codec the game
  crashes at the boat selection (a NULL frame).
- Verified headless (2026-11-24, a new prefix): attract, start (free play), pilot and mode
  select, boat select videos, a race (throttle, steering, nitro), results, continue screen,
  name entry.

#### Allied Tank Attack

Injoy Motion's Tank Attack II (`TankII-single.exe`, Unity 3.3, Mono, Direct3D 9, 32-bit, DXVK)
in a community PC package. On the cabinet an I/O program fed the game through `MemAPI32.dll`'s
shared memory (`GDEGetBit` / `GDESetBit`, register 0x30, as Powerboat GT): the controls encoded
at 911-925 and decoded by `VectorUtility.dll` (`Vector3Dot`; `Vector3Normalize` gives the coin
settings, `Vector3Cross` encodes the motion seat's roll and pitch at 30-35), the start /
continue handshake at 456, the page at 36, the seat belts at 457, the emergency button at 458.
The package's `MemAPI32.dll`, `MyMemAPI.dll`, `VectorUtility.dll` and `Plugins\Memapi32.dll`
are one library that is that whole board (coins, credits, starts, continues, the encoding),
reading XInput pads (`xinput1_4.dll`, else `xinput1_3.dll`) and keys (`GetAsyncKeyState`), its
settings `tankattack.ini`. Board `tankattack` (`tankattack.rs`, x86 build, the payload as
`xinput1_3.dll` loaded at the entry point, `xinput1_4` disabled).

- **Pads.** `pads::custom(tankattack::gamepad)`: players 1 and 2 from their virtual sticks, the
  yoke on the left stick (x turns, y the cannon: the library's right stick y, also the right
  stick's; the directions at full deflection), fire = A, machine gun / change weapon = B,
  forward = RT (or the `accel` pedal), brake = LT (or `brake`), start, coin = BACK. The real
  keyboard is filtered (`input_filter` on the executable: its messages, every
  `GetAsyncKeyState`), service = the library's service credit key (F9).
- **Settings.** The profile hides `tankattack.ini` and `ta_io.log`; the payload writes the run
  directory's `tankattack.ini` before the library loads: `CoinPlay` / `CoinContinue`
  (`WAL_TANKATTACK_COIN_PLAY` / `_CONTINUE`), `FreePlay` (`WAL_FREEPLAY`), `SeatBelt=3` (both
  belts fastened), `Gamepad=1`.
- **Screen.** Unity 3.3 has no command line options; it reads its size from the registry
  (`HKCU\Software\InjoyMotion\Tanks_II`, `Screenmanager Resolution Width` / `Height`, `Is
  Fullscreen mode`; the package's launcher patched `mainData`), 16:9 only (a 1280x1024
  fullscreen became 1280x720). The payload writes the screen's largest 16:9 size, windowed; the
  window options (`WAL_WINDOW_POPUP`, `WAL_WINDOW_SIZE=picture`, `WAL_D3D9_ASPECT=16:9`,
  `WAL_KEEP_ASPECT_RATIO=0`) make it a popup over the screen, the game's own `MoveWindow` (a
  Mono `DllImport`, `Procedures.Start`) is the payload's (no move), and a thread puts the window
  back over the screen after Unity sizes it to its picture: stretched on a 4:3 screen.
- Unity 3.3 writes `TankII-single_Data\output_log.txt` (in the dump's data folder).
- User: works (2026-12-06, desktop 1920x1200). Verified headless (2026-12-06): attract (HOW TO PLAY), free play start, coin (credit), main gun
  and mode selection with the yoke and start, the story mission (driving, turning, firing); on a
  1280x1024 screen the 16:9 picture over the whole window. DXVK draws it right (a white frame
  seen once was a fade); dgVoodoo not needed.

#### Afterlife Arcade

Team 5's zombie survival FPS (`Afterlife Arcade.exe`, Unity 2018.2, Mono, 64-bit, DXVK) with a
community coin-op mod: its `Assembly-CSharp.dll` patched to call `CoinOp.dll` (title screen with
INSERT COIN / FREE PLAY, credits, the game started by START, no PC menus or pause, an operator
menu on `F2`, 2 players in split screen), whose `CoinOpInput` reads XInput pads
(XInputDotNetPure's `XInputInterface.dll`, which loads `xinput1_3.dll`), a DualShock 4 over HID,
the keyboard and mouse. Board `afterlife` (`afterlife.rs`, the payload as `xinput1_3.dll`,
`xinput1_4` and `windows.gaming.input` disabled).

- **Pads.** `pads::custom(afterlife::gamepad)`: players 1 and 2 are full XInput pads from their
  virtual sticks (both sticks, triggers, every button; natives `a b x y lb rb lt rt back start
  l3 r3 dup ddown dleft dright menu`). The panel follows the reference pad layout with the PC
  game's own buttons (X reload, Y weapon, A jump, B interact, RT shoot, LT aim) and the stick
  clicks it uses on the free shoulders (R1 knife = R3, L1 run = L3). coin and service = BACK
  (the mod's pad coin), start = START (player 2's at the title starts 2 players).
- **Mouse.** The launcher's mouse is player 1's "gun", its position a wrapping counter on
  `accel` / `brake`; its speed (over at least 10 ms: Unity and the mod both poll) is added to the
  right stick (`WAL_AFTERLIFE_MOUSE_SPEED` pixels a second = full tilt). The real keyboard and
  mouse are filtered (`input_filter`); native `menu` (test) posts `F2` to the Unity window.
- **Unity's Configuration dialog** (the player's resolution dialog, on in the build): a payload
  thread clicks its `Play!` (`#32770` window titled "... Configuration"), as the mod's
  `aa_setup.exe` launcher does.
- **CoinOp.ini.** The mod writes its settings and counters beside the executable (and a scene
  dump, `CoinOp_scene.txt`, from the title screen): the profile hides both from the run
  directory (`hide`), the game's own files are made there. Before Mono starts the payload sets
  `FreePlay` (`WAL_FREEPLAY`), `DS4Direct=0` (the real DualShock never read), `EscQuit=0`,
  `PadCoin=1`, `AutoStart=0` (the mod's default without the file is on), `KeyboardMouse=1`.
  The payload never deletes a file there: Wine's delete of a run directory link removes the
  dump's file (the target), not the link.
- Verified headless (2026-12-06): dialog skipped, FREE PLAY title, start, walk to the door
  (prompt "PRESS B"), view turn and shot, operator menu with test (settings as written), player
  2's start in game: split screen; the dump's files unchanged.

#### Subway Surfers Arcade

An arcade conversion of Kiloo / SYBO's Subway Surfers (`SubwaySurfers.exe`, Unity 2022.3, Mono
BleedingEdge, 64-bit; Portuguese class names). The dump carries a BepInEx loader
(`winhttp.dll`) with a community stub of the cabinet's I/O (`CabinetIOStub`: COM5 disabled):
the profile disables it (`winhttp: b`). `.windowsloader`: `SubwaySurfers.exe`. Board `subway`
(`subway.rs`), loaded at the entry point (`payload_loader`; `xinput1_4` off, `xinput1_3` the
payload), the input filter installed once `UnityPlayer.dll` is loaded:

- **Keys.** The cabinet's controls are keys read with `Input.GetKeyDown`: `Game.Update` calls
  `HandleDebugControls`, where the arrows (or the keypad's 8 / 2 / 4 / 6) are swipes
  (`CharacterState.HandleSwipe`: up jumps, down rolls, left / right change lanes; its letter
  keys are cheats, never posted); `TrocaModeloPersonagem` (character select) left / right;
  `InsiraCreditos`: `5` released (or keypad 5, the `COIN:` button) adds a credit, `1` (keypad
  1, the `Start` button) starts a run with one, Escape quits (never posted). The payload posts
  them (`input_filter::post_key`) from the virtual sticks; the left stick presses an arrow once
  per tilt past half way (again once back near the middle).
- **Hoverboard.** Only the touch screen's double tap (`Game.HandleControls`: Unity's left mouse
  button, `HandleTap`): b2 posts two taps in the picture's middle (mouse messages and raw
  reports).
- **Free play** (the common `WAL_FREEPLAY`): start posts a coin (`5` pressed and released), then
  `1`.
- **Lamps.** `ArduinoController`: COM5 at 115200 bauds, `<pin>.1x` / `<pin>.0x` writes (pin 3:
  the start lamp), nothing read. A silent device of the payload's (Mono's `SerialPort`
  `DllImport`s through `mono_imports`): the port never reaches a real serial port.
- Verified headless (2026-11-10): attract (INSERT CREDIT(S)), free play start, lane changes by
  the d-pad and the stick, jumps, rolls, the hoverboard.
- The user: 100% (2026-11-10, desktop).

#### Extreme Off Road

LuckSheng's off-road racing cabinet ("SurperHummerDemo", Unity 2020.3, IL2CPP, 64-bit). The dump
was a repack: its executable a community launcher stub that loads `UnityPlayer.dll`, renamed to
the game's product name (`SurperHummerDemo_Local.exe`, `SurperHummerDemo_Local_Data`: Unity
names the data folder after the executable); its BepInEx
controls plugin (`winhttp.dll`, Il2Cpp interop) is disabled by the profile (`winhttp: b`).
`.windowsloader`: `SurperHummerDemo_Local.exe`. Board `extremeoffroad` (`extremeoffroad.rs`),
loaded at the entry point (`payload_loader`; `xinput1_4` off, `xinput1_3` the payload):

- **Board ("MT", COM1 at 115200 bauds).** `SerialComForMT` talks to it through the game's
  `cncommwrapper.dll` (`CreateComm`, `Open`, `GetInputSize`, `Read`, `Write`: `DllImport`s
  resolved by `GameAssembly.dll`'s and `baselib.dll`'s `GetProcAddress`, `mono_imports`): the
  payload is that library, no port is opened (Wine's COM1 was the machine's `/dev/ttyS0`).
- **Board to PC** (`SerialComForMT.ReceiveData` / `DealData`, `CommunicationWithMT.DealData`):
  30 bytes, `55 56` (`DealDataHelpper.MThead1/2`), byte 2 the board's version, bytes 10..17
  `10 11 .. 17`, 18..24 the switches (`ByteToBinarySting` + `CharToBool_0True`: a cleared bit
  is pressed, into `MTSerial`'s `Key`s), 25 the wheel, 26 the throttle, 27 the brake (0..255:
  `GameData.ini`'s calibration, wheel 0 / 128 / 255), 28 the byte sum of the bytes before it
  (`DealDataHelpper.ADD`), 29 `ff`. Switches: byte 21 bit 0 coin; 22 bit 0 start, 1 view,
  2 weapon, 3 link, 4 left attack, 5 right attack; 23 bit 0 the seat belt (always buckled),
  4 up, 5 down, 6 left, 7 right; 24 bit 0 menu (held 1 s in the attract: the operator menu,
  `GameWorker.Update`), 1 test. A frame is given each time the game has read the last one (it
  polls every 20 ms); 5 s without a valid one is the COM error.
- **PC to board**: 20 bytes, `55 56`, 2..9 the lamps, 10..13 the wheel's force feedback
  settings (strength, frequency, center, dead zone), 14..17 the seat's valves and the wheel's
  motions, 18 the sum, 19 `ff`: accepted, nothing done (no force feedback yet).
- **Start race.** `OpenSerial` starts its receive thread before it creates the list the frames
  go to: a frame read before then ends that thread (COM error, no inputs; 2 of 3 boots). The
  payload's board stays silent for the first half second after `Open`, as a real one would.
- **Free play** (the common `WAL_FREEPLAY`): the game's `Settings\GameData.ini` (UTF-16)
  `Coin_Rate` (coins per credit, 0 its free play), written at start: 0, or 1 when free play is
  off and it was 0.
- **Service period** (`Player.xyGameEncryptionHelper`, the operator's rental licence):
  `ServiceTime`, the days left, read at start from the game's Easy Save data (PlayerPrefs, AES;
  absent from the dump: 0) less the days since the last start. 0 shows the error 802 ("Device
  Error, Please contact Salesperson") over the attract and checks the licence dongle's SN
  (`Slm_an_Pass` false without it). The payload keeps `ServiceTime` 0xffff (a sold machine:
  "Effective Day: Normal", no dongle check) and `Slm_an_Pass` true, at each board read (every
  20 ms, IL2CPP's `il2cpp_field_static_set_value`: `Il2Cpp::set_static`).
- **4G modem** (`xyspmodule4g.dll`, the game's online link): it looks for a USB serial port
  (SetupAPI's "Ports" devices named `USB ... (COMn)`) and sends it AT commands: its
  `CreateFileA` is hooked when the game resolves its exports, COM ports absent (on Batocera the
  Sinden guns' `/dev/ttyACM*` are such ports, COM33 and COM34).
- **Network**: `GameData.ini` names its servers (`InsideSeverIP` 192.168.1.1, the operator's
  network; `OutSideSeverIP` 114.132.221.242, the maker's). The game's `connect` (GameAssembly.dll
  by ordinal #4, UnityPlayer.dll) only reaches this PC; any other address is refused at once
  (WSAECONNREFUSED): the game behaves the same on any network or none (a user's boot stalled
  after "Update Log Success" on their network; not reproduced: here the boot makes no
  connection, even with `InsideSeverIP` on the PC's own network).
- **Camera** (`MyWebCamera`, Unity's `WebCamTexture`, the players' photos): the Sinden guns'
  cameras hidden (`webcam::skip_sinden`), their pictures held by the Sinden software. The photo
  screen ("Let's take your picture") times out without a webcam.
- Verified headless (2026-11-12): attract, board connected (no COM error, 5 boots of 5), free
  play start to track select, coins with free play off (a coin starts), the operator menu.
- The user: 100% (2026-11-12, desktop).

#### Sega Rally 2

Sega's 1999 PC port (`SEGA RALLY 2.EXE`, DirectDraw / Direct3D 6, 32-bit), the "25th
Anniversary Edition" repack 2.1.0: an Inno Setup 6.3 installer (`installer/`, too recent for
innoextract 1.9: installed with Wine's `/VERYSILENT`, its game folder the dump root, its
uninstaller removed). `.windowsloader`: `SEGA RALLY 2.EXE`. A PC game, not a cabinet; board
`segarally2` (`segarally2.rs`), loaded at the entry point (`payload_loader`).

- **COM libraries.** The game creates its `MUSASHI\*.dll` (input, Direct3D, sound, network...)
  by their CLSIDs: the installer's registration (and its `Sega\SEGA RALLY 2` controls) in the
  profile's `sega-rally-2.reg`, the paths in the run directory (`C:\wal\arcadepc\sega-rally-2`).
- **Picture.** The repack's chain: `wsock32.dll` (its widescreen fix: resolution, aspect ratio
  and field of view patched in memory, `wsock32: n,b`) and `MUSASHI\DDraw.dll` (a proxy
  centering the 2D) in front of dgVoodoo (`DDraw_dgv.dll`, `D3DImm.dll`; `graphics:
  dgvoodoo`). The repack's dgVoodoo fails under Wine (its own Linux readme): the 2.79.3 it ships
  (`Troubleshooting\Linux\dgVoodoo2_79_3.zip`, extracted in the dump) is installed in its place,
  with the repack's settings in a 2.79.3 `dgVoodoo.conf` (it rejects the repack's 0x287 file:
  watermark, no 1067x600 mode; and its own `high_quality` dithering, `auto` render format),
  rendered at the screen's size with 4x antialiasing. ReShade (`dxgi.dll`) is hidden.
- **Aspect ratio** (`WAL_SR2_ASPECT`, the GUI's Game option, `16_9` by default, or `4_3`: no colon, a file name on the box): the
  widescreen fix reads `SegaRally2Resolution.cfg`'s `Aspect ratio=` (3: 1067x600, 1: 800x600)
  in its `DllMain`, before the payload: the profile's `files` source is chosen by the option
  (`SegaRally2Resolution-{WAL_SR2_ASPECT}.cfg`; the launcher expands `{WAL_...}` in `files`
  sources as in `args`).
- **Inputs.** `MUSASHI\MGInput.dll` (DirectInput 5, `DirectInputCreateA`): the common fake
  wheel, hooked in that library (loaded by the payload first: COM loads it later). The library
  takes only DirectInput 5-7 device types (else `IMGameInputDevice::Initialize` fails with
  E_NOINTERFACE and the device is left out): `WAL_DINPUT_LEGACY=1` (the wheel a joystick of the
  wheel subtype, the system keyboard and mouse with their capabilities). The controls are the
  repack's (registry `InputSettings`, codes `0x101`+ the buttons, `0x14d`+ the axes' halves:
  X-, X+, Y-, Y+, Z-, Z+, Rx-, Rx+, Ry-, Ry+): X steering, Ry+ gas and Rx+ brake (pedals from
  the axis' center: `WAL_DINPUT_WHEEL_RX_REST` / `RY_REST` 0.5), Y the menus' up / down (the
  left stick: an unmapped axis rests at its minimum, the cursor ran), buttons 1-4 shift up /
  accept, handbrake / cancel, shift down, view change; the gas accepts too (an added
  binding of the menus' accept, function `0x0a`, to `0x156`: each binding 52 bytes, the
  library reads as many as the value holds; the start / pause function `0x0c` stays on Enter,
  the gas does not pause a race). The game also reads the DirectInput keyboard (Enter starts, pauses, leaves the demo; Esc back; without a keyboard device it
  crashed at the name entry, its keyboard state null): `WAL_DINPUT_WHEEL_SYSTEM=1`, START as
  Enter, b5 as Esc.
- **Force feedback.** The game's constant force effect (created on the wheel when a race
  starts) goes to the launcher's wheel (`WAL_DINPUT_WHEEL_FFB_OUT`).
- Verified headless (2026-11-12): attract, title, mode select, championship, car,
  transmission, name entry, a race (gas to 186 km/h, steering, brake), the pause menu (START)
  closed with b5, force feedback effect created; 16:9 and 4:3 pictures.

#### Fix-It Felix Jr.

The Wreck-It Ralph promotional arcade game (2012, "TOBIKOMI COMPANY 1982" on its title:
`FixitFelixJr.exe`, its "FOCAL" test shell, OpenGL, 32-bit, portrait 240x320 doubled).
`.windowsloader`: `FixitFelixJr.exe`. Board `felix` (`felix.rs`), loaded at the entry point
(`payload_loader`):

- **Keys.** The game reads only its window messages: `WM_KEYDOWN` / `WM_KEYUP` become bits of
  its input words (0x4117a0): the system one (`1` / `2` the players' starts) and player 1's
  (the arrows, `X` / Shift the hammer, `Z` / Space the jump, `C` a coin); players 2 and 3 are
  the network play's (`-network`), the second player plays in turn on player 1's controls. Its
  other keys are debugging ones (Escape leaves full screen, `F5`..`F7`, `F9`, `F11` writes
  `Controls.log`), the mouse its left button and pointer. The payload posts the keys from the
  virtual sticks (`input_filter`: the real keyboard and mouse filtered, its pointer too).
- **Picture.** The shell's window is its zoom (0x418054, a float; its Zoom menu's 33 %, 50 %,
  100 %, 200 %) times 480x640, sized back each frame unless the client area divided by the zoom
  is 480x640, the picture drawn that size from its bottom left. The profile makes it a popup
  without menus, 3:4 at the screen's height (`WAL_WINDOW_SIZE=aspect`, `WAL_D3D9_ASPECT=3:4`,
  black sides); the payload sets the zoom (and the `-zoom` default 0x41803c the window's
  creation copies) to that height: 1.6875 on 1920x1080 (810x1080), 1.875 on 1600x1200.
- **Free play** (the common `WAL_FREEPLAY`, on by default): the game's `-user` argument
  holding `free` keeps the credits at 2 (each frame); the payload points it (0x420288) at
  `free` before the command line is read. Off: a coin per credit.
- No operator menu: the shell's Options menu (`-settings`) is a development one, not shown.
- Verified headless (2026-11-12): boot (RAM OK, ROM OK), attract, coins (CREDITS 02), free
  play, start, the intro, a level (moving, climbing, the hammer fixing windows: 300 points).
- The user: 100% (2026-11-12, desktop).

#### In The Groove 2

Roxor Games' dance game (2005), the dump's OpenITG beta 2 build (`Program\OpenITG.exe`, a
StepMania 3.95 fork, OpenGL, 32-bit; the songs of ITG 1, 2 and 3, the `arcade` theme).
`.windowsloader`: `Program/OpenITG.exe`. Board `itg` (`itg.rs`), loaded at the entry point
(`payload_loader`):

- **Inputs.** The cabinet's boards (ITGIO / PIUIO through `libusb0.dll`, the PIU pump pads
  through HID) are absent; the game then plays on its DirectInput keyboard (`dinput.dll`,
  DirectInput 7 types), mapped by the dump's `Data\KEYMAPS.INI`: player 1's arrows, Enter,
  Escape (back), Delete / Page Down / Home / End (menu buttons), Right Shift (select), F1
  (coin), Scroll Lock (operator); player 2's keypad. The common fake DirectInput
  (`WAL_DINPUT_DISABLE`, `WAL_DINPUT_LEGACY`) gives it the payload's system keyboard, from both
  players' virtual sticks (a pad's face buttons are the arrows too, for jumps). Its device
  opening (0x56e440) lists the keyboard's 256 keys and reads buffered data unless
  `SetProperty(DIPROP_BUFFERSIZE)` returns `DI_POLLEDDEVICE` (2): the fake keyboard does with
  `WAL_DINPUT_KEYBOARD_POLLED=1`, so the game polls its `GetDeviceState`.
- **Preferences.** `Data\StepMania.ini` (read at start, `Data\Static.ini` over it, written
  back): the payload sets `InputDrivers=DirectInput` (the default `DirectInput,Pump,Para`
  took Wine's virtual HID mouse, 845E:0001, for a Pump It Up pad), `CoinMode` (the common
  `WAL_FREEPLAY`, on by default: 2 free play, off 1 pay at the operator's coins per credit, 4
  in the dump), `MemoryCards=0` (no player USB cards: the memory card driver's USB storage scan
  at start-up skipped; a start sometimes stayed on the splash's first text, "Initializing
  hardware...", not reproduced here), `ForceLogFlush=1` (`log.txt` written as it goes: a stalled
  start shows where it stopped) and, `WAL_ITG_WINDOWED=1`, `Windowed=1` with `DisplayWidth` /
  `DisplayHeight` the profile's `WAL_GL_SIZE` (640x480).
- **Code** (2026-11-22; the image's build, "OpenITG PC beta 3 DEV" of 2010-10-19, its bytes
  checked first, another build left alone):
  - SELF-CHECK (`ScreenArcadeStart`) waited 15 s for the memory card USB hub ("The memory card
    hub is not connected", libusb0's device list read every frame) unless START was pressed:
    `DiagnosticsUtil::HubIsConnected` (0x4e25b0) returns true, the screen goes on in 1 s.
  - The polled keyboard's 256 keys a poll exceed `InputHandler::ButtonPressed`'s 100 updates
    without `UpdateTimer`: its warning (0x56a6bf, `jl` made `jmp`) was logged ~150 times a
    frame (145 MB `log.txt` and 70 MB `info.txt` in two minutes, 25-45 fps in the attract).
- **Dongle.** `GetSerialNumber()` / `GetAESKey()` look for the iButton on COM1: the common
  serial hooks (`serial::install_none`) make every COM port absent (Batocera's COM1 is a real
  /dev/ttyS0). Under Wine the build fails before opening it anyway ("failed to acquire
  port", no `CreateFile`).
- **Window.** A borderless screen-sized window (`WAL_WINDOW_SIZE=screen`; one of the 4:3
  rectangle was kept under GNOME's top bar), the game's 640x480 viewports scaled to its
  centered 4:3 rectangle (`WAL_GL_SIZE`, `WAL_D3D9_ASPECT=4:3`: drawn at the screen's
  resolution, black bars). The game creates its window at 0x0 (the common popup creation
  leaves it), then sets its captioned style: `itg.rs` hooks its `SetWindowLongA` and keeps
  it a popup.
- Verified headless (2026-11-12): attract, start, PICK A GAME / STYLE (player 2 joined: 2
  PLAYERS), a song, modifiers, gameplay (both players' steps judged), coins in pay mode
  (CREDIT(S) 1/4), the operator menu (SERVICE OPTIONS, moved with the arrows).
- The user: 100% (2026-11-12, desktop).

#### Monsterous

Game Concepts' coin pusher screen game (2012, UK, V3.54; `PX.exe`, SDL 1.2 `windib`, 32-bit,
1280x768). `.windowsloader`: `PX.exe`. Board `monsterous` (`monsterous.rs`), loaded at the
entry point (`payload_loader`). The cabinet fires the player's coins (shots, one per 10p at the
dump's settings) at ten targets in front of the screen (three rows, `Setup\PinPos.txt`'s pins,
their places `0x412010`); the monster on a hit target is caught (the eight gray ones jailed:
BIG BONUS) or pays coins. Its "Logic" board (COM, 9600 bauds, ASCII lines `H1<cmd>` / `<h1<cmd>`
with a base-64 alphabet and a sum) runs the coin mechs, the hoppers, lift, slides and the
targets' sensors.

- **Desktop mode.** The profile runs the game's own (`NOIO WINDOW NOCURSOR`; without `NOIO`
  the window mode is that too): the board simulated by the game (its hoppers dispense in
  software, no alarms), its debug keys standing in for the cabinet. A digit (`1`-`9`, `0` the
  tenth target, `0x402330`) with credits fires a coin (`0x411ac0`) and hits its target.
- **Aim and fire.** The payload keeps an aimed target (the stick or d-pad: left / right along
  its row, up / down the nearest of the next row; the bottom middle one at start), drawn as a
  yellow ring into the screen surface before `SDL_Flip` (main screen); fire posts its digit
  (again every 250 ms while held, as the cabinet's button). In the instructions (shown at a
  credit's first coin and in the attract) fire is their "fire button to skip": the screen's
  timer ends at once (`0x6077fc` = 1, what the board's fire switch does).
- **Gun.** The gun (or mouse: `guns_enabled`, its place on the pedals, which the game does not
  read, the stick left to the aim) aims too: as it moves, the target whose ring (radius 61 in
  the picture) holds its place is the aimed one; off the targets no ring, the trigger (fire)
  fires nothing. A white cross is drawn at its place (the common `WAL_CROSSHAIR`, on in the
  profile, hidden 5 s after it last moved; `WAL_HIDE_CURSOR`): the launcher's mouse place
  (relative moves added up) drifts from the desktop's cursor, so aiming with that cursor missed.
- **Bonus maze.** The bonus screen (eight monsters jailed: BIG BONUS) is a maze whose character
  the cabinet's joystick steers: the board's joystick bits (`0x602184`, cleared each frame,
  then ORed with the desktop mode's arrow keys `0x607820`; 1 right, 2 down, 4 left, 8 up,
  read by `0x407a70`). Nothing set them (the stick only moved the aim): the payload holds the
  stick's directions in `0x607820` during the bonus (no aim, ring or shots there).
- **Volume.** The operator menu's sound effects and music volumes (`0x6078cc`, `0x6078ca`,
  0 to 100; `Setup\menu.txt`'s default 20, quiet) are set at the first frame (after the saved
  options are read) to `WAL_MONSTEROUS_SFX_VOLUME` / `WAL_MONSTEROUS_MUSIC_VOLUME` (GUI options,
  100 by default) and applied as the menu does (`0x410810` the channels, `0x410780` the music).
- **Coins.** A coin (or the service button) is the game's coin in (`0x40c3c0` with the coin's
  value `0x6078de`). Free play (the common `WAL_FREEPLAY`, on by default): a coin whenever the
  credits (`0x6065d8`) are spent.
- **Operator menu.** The board's operator switches (`0x6021a8`, never written in the desktop
  mode): the menu's key switch (shown while on: the test button turns it on and off), previous
  / next item, select (up, down, fire). The desktop mode's keys for them (`s`, the arrows) are
  read from the key of the frame's last event poll, which the menu's frame polls again
  without: posted keys never reached it.
- **Setup alarm.** Without saved options (`Data\Options*.dat`, `Status*.dat`: the game's
  saves, with `Logs\Log_<date>.txt`) the game shows "Setup Alarm, Please Call the Operator"
  until the menu is left once: the options' check value (`0x6078c8` = `0x2a`) is set at the
  first frame.
- **Input.** `SDL_PollEvent`: the real keyboard's, mouse's and joysticks' events dropped, the
  payload's keys queued; `SDL_GetKeyState` (the volume keys) gives no key down.
- **Picture.** The 1280x768 window on a 1280x768 desktop fitted onto the screen
  (`WAL_DESKTOP_SIZE`, borderless; stretched over a 4:3 screen with KEEP ASPECT RATIO off,
  `WAL_DESKTOP_STRETCH`); SDL's `windib` draws its surface with `BitBlt`, a `StretchBlt` to the
  window's client area here (`COLORONCOLOR`: `HALFTONE` slowed the loading screen's many
  flips several times over). `SDL_SetVideoMode` gets `SDL_NOFRAME`: `windib` creates its
  window 0x0 (which the popup option leaves as it is) with a caption, then sized framed
  (1286x800) and fitted twice on the GNOME desktop (2894x1800, the picture larger than the
  screen); frameless it is fitted once (1920x1152 at 0,24 on 1920x1200). With the Sinden frame
  (the window screen-sized) the picture goes to the largest centered rectangle of its aspect in
  the frame's opening (`border_ddraw::picture`), the frame drawn around it with GDI (the black
  parts clipped out of the ring and the picture: each pixel drawn once, no flicker).
  `WAL_MONSTEROUS_TRACE=1`: the scene, level, credits logged each second, the gun's place as it
  moves.
- Verified headless (2026-11-12): boot (fresh saves: no setup alarm), attract instructions,
  coin, the instructions skipped by fire, shots aimed and fired (monsters hit, jailed, coins
  won), free play refills, the operator menu (on, next item, off), its sound stream playing.
- The user: 100% (2026-11-12, desktop).
- Verified headless (2026-11-22): volumes 20 -> 100 at the first frame; the bonus maze (reached
  with the game's own trigger, `0x4018a0` with the eight jail slots set, in a test build) with
  the stick: left then up, cell by cell (`MazeRouteCalc`, eyes eaten), still when released.
  The Sinden frame (1920x1080: the picture 1673x1004 in its opening), the gun on target 0
  (yellow ring, the cross in it) and between 9 and 0 (the cross alone). The user: 100%
  (2026-11-22, desktop: frameless, the frame, the mouse aiming with the cross).

#### Dream Hunting

A one-player hunting game ("Dream Gun", `DreamGun.exe`, DirectDraw / Direct3D immediate mode,
640x480, 32-bit): a gun aims and shoots, an 8-way joystick walks forward / back and turns.
`.windowsloader`: `DreamGun.exe`. Wine's DirectDraw (`graphics: wine`; the dump's dgVoodoo
hidden): the 640x480 mode scaled to the screen, 4:3 kept. Board `dreamhunting`
(`dreamhunting.rs`), loaded at the entry point (`payload_loader`):

- **Board** (COM1, 9600 bauds): it only talks. The game's reader thread waits for a character,
  reads what is queued and parses each read as one ASCII message, turned into a window message:
  `KT` the trigger (the title's start, the menus' select), `KE` a coin, `KS` the test menu
  (in it: back), `KD` a service credit, `KB` / `KC` the zoom on / off (slower turns), `K0`..`K7`
  the joystick (right, left, back, forward, back right, back left, forward left, forward right:
  the game walks while the last one is under 300 ms old, so a held direction is repeated every
  50 ms; in the test menu, where each moves the cursor, once per press, repeated after 0.4 s).
  A shot is `KT` then `XY` + the gun's raw position (4 + 4 hex digits) + `\r\n`: each `XY` is
  a shot at that place (a bullet spent, the map's arena chosen), so it is sent only then, none
  off the picture (the trigger alone: the empty gun's reload). The game maps the raw position
  to the picture with `DREAMGUN.INI`'s `[gun]` calibration (x wraps at `xmax`, from `left` to
  `right`, y from `min` to `max`, `xcal` / `ycal` offsets): the payload sends the inverse of
  the calibration the game holds, the gun's place in the centered 4:3 picture of the screen.
  One message per poll of an empty port (`serial::install_streaming`'s idle data): two in one
  read would be one for the parser.
- The game's development inputs (window mouse messages, `GetAsyncKeyState` arrows / WASD,
  Ctrl+Shift+Z the test menu) are kept from the real devices (`input_filter`).
- **Free play** (the common `WAL_FREEPLAY`): the game has none (its test menu's coins per
  credit go from 1 to 99): the payload keeps the coin count (`0x674864`) at the price of a game
  and of a continue (`SERVICE.INI`'s `credits` / `c_credits`); the title then asks for the
  trigger.
- **Crosshair** (the common `WAL_CROSSHAIR`, on): drawn into the back buffer before the game's
  `Blt` of it to the primary surface (`crosshair::init_ddraw`: `Blt` hooked in the vtables of
  Wine's surface interfaces 1, 2, 3, 4 and 7, found on a surface of a DirectDraw object of the
  payload's; the game presents through `IDirectDrawSurface4`), alpha-blended in software (16 or
  32 bits per pixel), at the gun's place in the picture; player 1's only.
- **Reticle.** The game also draws a red reticle where its window's mouse points (its
  development input, `WM_MOUSEMOVE` at `0x422a90`: the place and a moved flag), not where its
  shots land (the gun's calibration): the real mouse's moves are dropped
  (`input_filter::own_mouse`). With the payload's crosshair none is posted (no reticle; a mouse
  parked off the picture stopped the walk); with the option off, a move at the gun's place in the
  picture as it moves (the reticle at the shots' place).
- **Sinden border** (`border_ddraw.rs`): with the frame the mode change is not done and the
  window is screen-sized, so the primary is the screen's size and the game's `Blt` of its back
  buffer to `(0, 0, 640, 480)` showed the picture 1:1 in the top left corner, no frame. That
  `Blt` (hooked before the crosshair's) draws instead into a primary-sized surface of the
  payload's holding the frame (drawn at its creation), the back buffer scaled to the largest
  centered 4:3 rectangle of the frame's opening, then copied whole to the primary; the gun is
  mapped to that rectangle (a shot on the frame: the trigger alone, the reload). Verified headless
  (2026-11-22, 1920x1080: the picture 1338x1004 at 291,38 inside the white frame; a shot at the
  screen's (0.25, 0.75) is the game's (88, 368)).
- Verified on Xvfb (2026-11-12, 1920x1080: the picture 4:3, black sides): attract, free play
  title, the trigger's start, arena select, shots landing where aimed (the game's shot place
  logged: corners and center within a pixel), bullets spent, walking and turning, coins with
  free play off (CREDIT 01), the test menu (joystick moves, trigger selects, the I/O test).
- The user: 100% (2026-11-12, desktop).

#### Photo Finish Racing

Competitive Edge Games' horse racing derby (ICE; `run.exe` v1.23, Direct3D 8, 32-bit, three
players: "Version 1.22.1 3 player setup"). `.windowsloader`: `run.exe` (`run.ex_`, another
build, is left alone). The executable links the HASP HL library; it runs without the dongle
(`start.bat` waited for its driver). Board `photofinish` (`photofinish.rs`), loaded at the entry point (`payload_loader`):

- **Keys.** Each player's ball drop and credit switches are keys polled with
  `GetAsyncKeyState` every 10 ms (a `SetTimer` callback), the settings' `PlayerNDropID` /
  `PlayerNCreditID` (default `B` `C` `D`, `K` `L` `M`). A hole is a number of drop pulses,
  counted for half a second after the first one (0x40b7e0), the horse running as many steps:
  red (sprint) 3, blue (gallop) 2, yellow (trot) 1. b1 / b2 / b3 give a hole's pulses (30 ms
  down, 30 ms up), coin the credit key; players 1 to 3 are the first three virtual sticks.
  The operator keys are the window's `WM_KEYDOWN`s (0x40a1f1), posted: `F1` (service) the
  settings / relays screen, `F2` (test) the totals report, `F9` (b5) resets them there; Escape
  quits (never posted). `input_filter`: the real keyboard and mouse never reach the game.
- **Settings.** `D:\CE Games\Photo Finish\PhotoFinish.ini` (`C:` without a `D:`; `key= value`
  lines, the totals in `PhotoFinish.gad`): the profile maps `D:` into the dump.
- **Free play** (the common `WAL_FREEPLAY`): the settings' `FreePlayMode`, written at start.
  The race then waits for Space (0x40bf57 opens the starting gate from the attract, 0x40f8a7
  starts the race), each player's credit key puts their horse in the gate without a credit: a
  player's start posts Space and presses their credit key, start again races.
- **Relay board** (`RelayCommPort`, COM1 at 9600 bauds): the finish and winner signals, 4-byte
  writes `90 02` + the relays' bits, nothing read. Without it the game stops at start ("Failed
  to initialize communications port!", `RelayErrExit`): a device of the payload's, the relays
  logged.
- **Picture.** The 1024x768 full screen device windowed (`WAL_D3D9_WINDOWED_SIZE`) in a
  borderless screen-sized window, presented to its centered 4:3 rectangle (`WAL_D3D9_ASPECT`:
  Direct3D 8's `Present` takes it as Direct3D 9's, the device window recorded at the device's
  creation for the presents without one). A window of the 4:3 rectangle's size was a normal
  window to GNOME, kept under its top bar (the picture 48 pixels low, cut at the bottom).
- Verified headless (2026-11-12): attract (its WMV video), coins for players 1 and 2, the
  starting gate, a race (sprint and trot holes, computer horses), the winner's relay, the final
  results; free play: start joins (players 1 and 3), start again races; the totals report and
  the relays screen.
- The user: 100% (2026-11-12, desktop).

#### ReRave

Step Revolution's touch screen rhythm game (2012; `ReRaveArcade.exe`, Unity 3.5, Mono,
Direct3D 9, 32-bit; players 1 and 2 share the screen). `.windowsloader`: `ReRaveArcade.exe`.
Board `rerave` (`rerave.rs`, x86 build), loaded at the entry point (`payload_loader`):

- **RaveSvc.** The cabinet's service (`RaveSvc.exe`: coins, the operator's coin and network
  settings, bookkeeping, the machine's IDs) is reached through `RaveSvcClient.dll`
  (`ArcadeMgr`'s `DllImport`s): the payload is that service, its `RaveSvc_*` functions resolved
  for Mono (`mono_imports`); `RaveSvc.exe` and `KeyHook.exe` are hidden. `RaveSvc_Listen`
  (polled each frame) answers 3 after a coin (the game then reads `RaveSvc_GetCredits`), 4 for
  the operator menu (test); service adds a service credit. Settings are kept for the run, the
  network disabled (the update screen's "ERROR CONNECTING TO SERVER" passes), no Wi-Fi.
- **Dongle.** Assembly-CSharp-firstpass's `Sense4` checks the SenseLock dongle (`sense4.dll`,
  code run in the dongle with a random challenge) before nearly everything (`ArcadeMgr.Awake`
  loops forever without it) and compares the credits there (`S4Compare`): the checks the
  game calls (`Injection1`, `NestedInjection0`... `Exists`) are replaced (`Mono::replace`) by
  `true`, `S4Compare` by the comparison (`CompareType` EQ NE GT LT GE LE), as soon as Mono has
  loaded that assembly (before the first scene). A `sense4.dll` call is logged (too late).
- **Touch screen.** `GameInput` reads Unity's mouse (`Input.GetMouseButton(0)`,
  `Input.mousePosition`: one touch, the Windows build has no multi-touch): a touch screen's
  first finger (`input.touch`), else the gun or mouse (player 1's `lx` / `ly`) is the cursor,
  b1 / start the touch (messages and raw reports; Unity's `GetCursorPos` answered:
  `input_filter`, the real keyboard and mouse filtered).
- **Touch pointer** (the common `WAL_CROSSHAIR`, on; the GUI's Touch screen options): a small
  red dot where player 1's gun or mouse touches (`crosshair::init`, Direct3D 9: style `disc`,
  1 % of the screen's height, never hidden, `WAL_CROSSHAIR_PLAYERS` 1: no player 2 dot), the
  system cursor hidden (`WAL_HIDE_CURSOR`).
- **Picture.** A 1920x1080 desktop stretched over the screen (`WAL_DESKTOP_SIZE`,
  `WAL_DESKTOP_STRETCH`, the device windowed): on a 1600x1200 screen Unity chose 1600x900. The
  common `dxgi_size` (on a desktop other than the screen) now pins `dxgi.dll`: Unity 3.5 loads
  it to list the adapters and unloads it, its factory's creation crashed in freed code (2 boots
  of 5).
- **Free play** (the common `WAL_FREEPLAY`): the game's Event Mode (`ReRavePrefs.xml`'s
  `EventMode`, EVENT MODE on the screens), written at start; off: 0 (a coin a play: CREDIT
  (0/1), INSERT COIN(S), TOUCH TO START). The game's other free play (no credits a play)
  divides by zero in `CreditsTextSelector`. The game saves its preferences by renaming files:
  through the run directory's link that moved the dump's `ReRavePrefs.xml` out of it, so the
  payload writes a file of the run directory's own (the link removed first).
- Verified headless (2026-11-12): update screen, attract, title, player select, mode, song and
  difficulty select, a song (taps scored, combo, fail, results), coins with free play off, the
  operator menu; 1920x1080 and 1600x1200 (stretched, touches in place).
- The user: 100% (2026-11-12, desktop).

#### Deathsmiles II

Cave's 2009 shooting game (`cvgame.exe`, "2009/10/14 MASTER VER 4.00", Direct3D 9, XAudio2,
32-bit, 640x480: Wine's emulated full screen mode, 4:3 kept). `.windowsloader`: `cvgame.exe`.
The dump's community input library (`ds2_monitor.dll` with its `monitor_input.bin` /
`monitor_opt.bin`, never loaded by the game) is hidden. Board `cave` (`cave.rs`), loaded at the
entry point (`payload_loader`), the game's window messages filtered:

- **I/O board** (COM3, the game's `COM1`-`COM17` table): 4-byte ASCII messages. Start: `@***`,
  20 bytes read (the board's version, not checked), then `&***`, 9 bytes: `&` and 8 serial
  number digits (kept with the network adapter's address in the backup data). Board to PC (read
  4 bytes at a time until the port is empty, each sent when its inputs change, the game's state
  starting released): `Q b1 b2 0` / `R b1 b2 0` players 1 / 2 (`b1` bit 7 start, 6 service, 5
  up, 4 down, 3 left, 2 right, 1 / 0 buttons 1 / 2; `b2` bit 7 button 3), `P ff 0 0` / `P 0 0 0`
  test pressed / released, `S 0 0 0` a coin (one each), `!***` alive. The test switch is held
  2.5 s at least (1 s did not open the test menu, 3 s did). PC to board: `+**n` and 64 bytes and
  a sum, the backup data copied to the board (accepted). The game's input test shows every
  switch (lever, shots, start, service, test, both players).
- **Boot crash.** The game's file loader (`CGMFileLoadMan`, a singleton made at its first use,
  0x475fa0) leaves its load queue's head, tail and count uninitialized until the queue is set
  up: a request before then divided by the queue's size (0, at 0x483801: integer divide by
  zero, the process ended at once, 1 boot of 5 with or without a board) when Wine's heap gave
  the object leftover bytes. The payload's `operator new` call there returns cleared memory
  (8 boots of 8 after). The board also stays silent for 3 s after the start sequence.
- **Free play** (the common `WAL_FREEPLAY`): the SYSTEM menu's COIN MODE (`0x7654f0`: 0 FREE
  PLAY, 1 one coin one credit, 2-9 more coins per credit), loaded from the backup data: kept at
  0 (FREE PLAY on the title, PRESS 1P OR 2P START); off, set back to 1 when it is 0 (the first 2
  minutes).
- **Saves.** The game writes its backup data (settings, rankings, income) in
  `RES\_gdata987.rpm` and a power-on log `RES\err.log`: through the run directory's `RES` link,
  in the dump (a `.squashfs` image: its overlay).
- **Loading.** The game lists the fixed and removable FAT / NTFS drives (`0x45d6c0`,
  `GetDriveTypeA`): with Wine's fixed drives (C:, Z: the whole Linux file system) NOW LOADING
  lasted about a minute, with every drive reported removable (the payload's `GetDriveTypeA`)
  about 10 s.
- **Focus.** The game stops while its window is inactive (NOW LOADING forever when another
  window took the focus on the desktop): `WAL_DESKTOP_ACTIVE`, the window never sees its
  deactivation.
- **Picture.** With DXVK's Direct3D 9 the 3D backgrounds flashed (for a frame the sky dropped,
  buildings stretched), Wine's Direct3D 9 was worse (polygons across the screen): dgVoodoo
  2.79.3's `D3D9.dll` (in the dump, `d3d9: n,b`; Direct3D 9 on 11, DXVK's) draws it right, its
  settings the profile's `dgVoodoo.conf` (windowed borderless at the screen's size, 4:3 kept,
  no watermark).
- Verified headless (2026-11-12): attract, coins (CREDITS), 1P and 2P start, character select,
  the first stage (moves, shots), the test menu (input test, system configuration, income
  data), free play on and off.
- The user: 100% (2026-11-12, desktop).

#### Omatsuri Yasan: Kingyo Sukui, Ganso Takoyaki

Cave's kids' touch screen games (`cvgame.exe`, Direct3D 9, 32-bit, 1024x768 full screen):
Kingyo Sukui (2009, goldfish scooping) and Ganso Takoyaki (2010, takoyaki cooking).
`.windowsloader`: `cvgame.exe` (the dumps' `logo.exe` / `logo.exe1`, a boot logo, not run).
Board `omatsuri` (`omatsuri.rs`), loaded at the entry point (`payload_loader`), the real
keyboard and mouse filtered:

- **Touch screen.** The game reads the touch's position with `GetCursorPos` (the payload's: the
  gun or mouse of player 1 on the picture) and its touches as the DirectInput system mouse's
  buffered left button events (`GetDeviceData`): the fake DirectInput (`WAL_DINPUT_DISABLE`),
  whose system mouse now also reports its button changes as buffered events (`dinput.rs`,
  `DIMOFS_BUTTONn`, before: `GetDeviceState` only). Its keyboard stays silent (the game's
  debug keys: X a coin, Q / A / Z the board's switches).
- **I/O board** (COM3, 9600 baud): 4-byte ASCII messages, read a byte at a time. Start:
  `&***`, 9 bytes read (`&` and 8 serial number digits, then kept with the network adapter's
  address). Board to PC, on change: `#XY ` (the inputs' byte in hex, active low: bit 4 the coin,
  counted on release; bit 3 test, held 3 s for the test menu, which restarts when it is held there;
  bit 2 a button; bit 1 service). PC to board: `%15n` the coin meter's pulses, `%16n` Ganso
  Takoyaki's prize dispenser (`%161` pay one, answered `@***` 0.5 s later; `%160`).
- **Machine check.** At the end of the boot the game reads `common.log` (32 bytes: marker
  letters, the network adapter's address and the board's serial number; written at the first
  boot from a blank template the dumps lack): without it, 20 tries a second apart, then error
  11 (a black screen). The check returns at once when its flag is set (Kingyo Sukui
  `0x5988d4`, Ganso Takoyaki `0x49b6fc`, each found by its `cmp dword [flag], 1`): set by the
  payload.
- **Meshes.** Wine's `d3dx9_36` fails the games' `.X` frame hierarchies
  (`D3DXLoadMeshHierarchyFromXInMemory`: Kingyo Sukui crashed at its aquarium mesh, "Now
  Loading 19%", a blue screen): the native one (`tricks: [d3dx9_36]`, `n,b`; added to the shared
  prefix's verbs).
- **Free play** (the common `WAL_FREEPLAY`, on by default): the games have no free play setting:
  their credits are kept at 1 at least, the title then asks for a touch (Kingyo Sukui: the
  game's count `0x5986b8`, added by the board's coin callback 0x4064f0, spent at the start
  0x4204d6; Ganso Takoyaki: the board object's `+0xf4`, added by its coin callback 0x401600).
  Off: one coin a credit.
- **Test menu.** Test held 3 s: the TEST MENU (BOOKKEEPING, SPEAKER SETTINGS, GAME SETTINGS,
  IO TEST, CLEAR ALL & RESTORE DEFAULTS, SYSTEM LOG), a white screen with a red cross in its top
  left corner shown first at times. Its switches act on release (0x4228d0: the board object's
  +0xef / +0xf0 / +0xf1 release flags): the button enters / confirms, service moves down, test
  up. (The payload first held each test press 3.5 s: in the menu that restarted it.)
  Ganso Takoyaki's IO TEST names its bits: TEST SW bit 2 (its test menu opens at once, the
  switch enters in the menus), SERVICE SW bit 1 (down), TOUCHPANEL SW bit 3 (up), COINSHOOTER
  (coins), TOUCHPANEL (the touch, ON while touched): the payload's test and button bits are
  each game's (Kingyo Sukui: test bit 3, the button bit 2; Ganso Takoyaki: test bit 2, the
  button bit 3, the touch panel switch).
- **Pointer.** The common crosshair option (`WAL_CROSSHAIR`, on in the profiles): the dumps'
  `P1.png` (a pink crosshair) drawn over the picture where the gun or mouse touches.
- **Ganso Takoyaki's play.** The game pours the batter and the octopus itself; a touch on a
  cell turns its ball with the pick, a golden ball dragged (touch held) onto the boat on the
  right is served (the count, いま Nコ).
- Verified headless (2026-11-15): Kingyo Sukui: boot, attract, coins (CREDIT 2), the touch
  start, the mode select's cards by touch, a game (20 fish scooped, the boss), free play, the test menu (BOOKKEEPING entered);
  Ganso Takoyaki: boot, attract, coins, free play's touch start, a game (9 takoyaki turned and dragged onto the boat).
- The user: both 100% (2026-11-15, desktop; the profiles first lacked `guns_enabled`: no mouse attached).

#### Radikal Bikers

Gaelco's pizza delivery motorbike game (1998), the community Windows emulator of its Gaelco 3D
board (`radikalb.exe` 0.9: a 68EC020 core, Direct3D 8, 32-bit; the ROMs in `radikalb.zip`,
the settings and the board's EEPROM in `radikalb.dat`). `.windowsloader`: `radikalb.exe`.
Board `radikalbikers` (`radikalbikers.rs`), loaded at the entry point (`payload_loader`):

- **Setup dialog.** The emulator first shows a dialog (controller keyboard / mouse, windowed,
  full-screen mode; Cancel quits). The payload answers its `DialogBoxParamA` with OK without
  showing it and sets the window: windowed, its back buffer the centered 4:3 rectangle of the
  screen (1440x1080 on 1920x1080; 576x432 by default, the board's picture), the profile's
  borderless popup on that rectangle.
- **Inputs.** The emulator's per-frame reader (0x4027e0: `GetAsyncKeyState` into the board's
  active low input bytes, the handlebar's ADC from the arrows or the mouse) is replaced by a
  `jmp` to the payload's: accelerator, brake, handlebar up, view, start, coin, service coin,
  test from the virtual stick, the handlebar (0x10..0xf0) the left stick, the pads' triggers
  the pedals. The real keyboard and mouse are filtered.
- **Free play** (the common `WAL_FREEPLAY`, on by default): the game has none (its GAME
  ASSIGNMENTS take 1 to 8 coins a credit). A start press out of a game without credits (the
  68020's work RAM: game state 0x755c53b, 0 in the attract and its demo race, 2 from a few
  seconds after the start to GAME OVER; credits 0x755eb0c) inserts a coin first, then presses
  start; no other coin until that game is over (the circuit select's confirm is a start press
  too). A continue takes a coin. Off: coins as the GAME ASSIGNMENTS set.
- **Saves.** The emulator writes `radikalb.dat` (operator settings, bookkeeping, records)
  only on `WM_QUIT` (0x401420); the launcher stops the process. The payload calls that writer
  each time the block changes.
- Verified headless (2026-11-14): boot (version 2.02, RAM OK), attract, coins (CREDITS: 2),
  start, circuit and biker select, a race (accelerating, steering both ways), time out,
  CONTINUE?, GAME OVER, the test menu (input test, game assignments, handle adjust,
  bookkeeping kept across runs), free play over two games.

#### Quake: Arcade Tournament Edition

Lazer-Tron / LBE Systems' Quake cabinet (1998, 1.30 r3: GLQuake 1.07 with the arcade's
accounting, menus, bots and tickets; OpenGL 640x480, 32-bit). `glquake.exe` is wrapped in its
Sentinel dongle's protection; the dump's `glquake_decrypted.exe` (the same program without it)
is the `.windowsloader`. Board `quakearcade` (`quakearcade.rs`), loaded at the entry point
(`payload_loader`); the dump's 3dfx MiniGL `OPENGL32.DLL` hidden (Wine's OpenGL).

- **Arguments.** `-nogci`: the GCI (Game Control Interface) serial board off, its `gciarcade`
  cvar 0 (without the board the game says OUT OF ORDER). `-basedir .`: the map path
  (`<basedir>/id1/maps/<map>.bsp`) is written into a 64-byte buffer of `map` (0x421ea0): the
  run directory's path overflowed it and the first map crashed (its return address
  overwritten). `-nojoy -noipx` as the cabinet's `glquake.bat`.
- **Controls.** The GCI's buttons and joystick were Quake's keys `AUX1`..`AUX32`, bound in
  `ID1/config.cfg` (`AUX1` attack, `AUX2` next weapon, `AUX3` jump, `AUX4`..`AUX7` strafe right,
  back, forward, strafe left, `AUX25` a coin, `AUX30` the operator menu) and the menus' keys
  (`menukey`, arcade keys only: `AUX1` Enter, `AUX2` Escape, the joystick the arrows). The
  keyboard's keys are scan codes through `scantokey` (0x46ec60, 128 bytes, codes 0x59..0x7f
  unused): the payload maps codes 0x60..0x7f to `AUX1`..`AUX32` and posts them from the
  virtual sticks, the cabinet's binds unchanged. The trackball (the look) is the mouse:
  `+mlook` on the command line, the right stick moves the cursor the game polls
  (`GetCursorPos` / `SetCursorPos`; the cabinet's negative `m_pitch` kept, the stick's down
  looks down). The real keyboard and mouse are filtered. In the menus the trackball (right
  stick) moves the cursor, attack plays, jump chooses.
- **Movies.** The attract's movies (`avis\*.avi`, Microsoft Video 1, MCI `avivideo`) play in a
  second full-screen window ("Quake AVI") created visible over the game's: on the cabinet the
  3dfx card drew the game on its own output. The payload creates it hidden, shows it on top
  from `MCI_PLAY` to `MCI_STOP` / `MCI_CLOSE`, and makes each movie opened draw in it
  (`MCI_WINDOW` with its handle: MCIAVI's own window, a new top-level window each movie, was
  placed, decorated and given the focus by GNOME), its destination the window's centered
  `WAL_D3D9_ASPECT` rectangle (`MCI_PUT`: it drew 640x480 in the corner).
- **Focus.** At each movie the game moves the focus to its movies' window ("Recover AVI focus");
  its activation handler (0x41e4d0) blocks the sound and frees the mouse when the game window
  is inactive, and back active unblocks them only when its movie flag (0x82dcf4) is clear: on
  GNOME, after a few minutes of attract, no sound, and no look in the next game. The payload
  makes the inactive branch return at once (0x41e5d0: `ret`): a cabinet's game is never left.
- **Picture.** The 640x480 full-screen mode is not set (`WAL_NO_MODE_CHANGE`): a borderless
  screen-sized window, the lower left 640x480 corner scaled to its centered 4:3 rectangle
  (`WAL_GL_CORNER`, as SiN). A window of the 4:3 rectangle alone (2026-11-23) was pushed under
  GNOME's top bar, the HUD cut at the bottom. `-fullsbar`: GLQuake draws its status bar only
  when it changes and keeps it in the back buffers, cleared by the scaling (the HUD only showed
  when shooting); with it the bar is drawn each frame. A larger mode (`-width 1440 -height
  1080`) stops at a 1080-texel texture ("GL_LoadTexture: too big"); `-window` mode errors at start.
- **Free play** (the common `WAL_FREEPLAY`, off in the profile since 2026-11-23: the attract's
  movies): the operator's free time
  (`a_freetime`, a toggle, 0x47e718: "Free Play" in place of the credits), added to the
  command line; the attract then skips its movies. `a_freeplay` (the other operator key) only
  adds a credit. Off: the operator's pricing (one coin a credit, three lives).
- Verified headless (2026-11-15): boot, attract (LBE movie fitted, demos), coin ("1 Credit"),
  free play, the menu, a single player game (moving, looking both axes, shooting, next weapon,
  checkpoints), the operator menu (accounting data).
- **Mouse look** (the user, 2026-11-15: the desktop's mouse did not look): the mouse is the
  trackball. The launcher's virtual sticks keep each axis's largest deflection of every device:
  a mouse position on the right stick would fight the pads'. So the profile's gun (the mouse,
  `mouse_wrap`, a counter 1 count a unit) is on the pedal axes (`accel` / `brake`, unused here),
  the payload adds their motion (modulo 32768) to the cursor's, vertically inverted (the mouse
  pushed away looks up); its left / right / middle buttons attack, jump, change weapon.
- The user: 100% (2026-11-15, desktop).

#### Tatsunoko vs. Capcom: Cross Generation of Heroes

Capcom's 2008 arcade game on the Wii-based RVA-001 board, run by crediar's Dolphin branch with
the board's devices (`EXI_DeviceRVA`: its JVS I/O, its SRAM; build `BETA-3FRVA`, 64-bit, the
x64 payload). The game is installed in the NAND as the system menu (`User\Wii\title\00000001\
00000002`, its `data\RVA.txt` switching the console to arcade mode), booted with `Dolphin.exe
-b -n 0000000100000002` (`portable.txt`: `User\` beside the executable).

- **Build.** The dump's first Dolphin (an older RVA build, other JVS code) was replaced by
  `BETA-3FRVA` (the same `EXI_DeviceRVA.cpp` as crediar's source, 2025-08-09); the RVA device
  needs MEM1 64 MB and MEM2 128 MB (a message box otherwise: the profile's `Dolphin.ini`
  `MEM1Size = 0x04000000`, the dump's was 0x03200000) and `SlotA = 14` (RVA). The upstream
  Triforce builds (2603-2) have no RVA device.
- **Inputs (`dolphin.rs`, `WAL_ARCADEPC_BOARD=dolphin`).** The RVA JVS I/O reads two GameCube
  pads: Start, A / B / X / Y shots 1 to 4 (Light, Medium, Heavy, Partner), the main stick or
  d-pad the lever, L each player's coin (a press, counted), pad 1's C-stick right the test
  switch, a pad's C-stick up its service switch. Dolphin reads the PC keyboard only through
  DirectInput (`DINPUT8.dll`): the profile's `GCPadNew.ini` binds the pads to keys (player 1
  arrows Q W E R T, coin 5, test 9, service 0; player 2 I J K L A S D F G, coin 6, service 8)
  and the common fake DirectInput (`WAL_DINPUT_DISABLE`) gives it a keyboard whose keys are the
  virtual sticks' (`dinput::set_keyboard`): the real keyboard never reaches it. `Hotkeys.ini`
  binds nothing (Dolphin's defaults on that keyboard: F1-F8 load states, Esc stops). Test menu:
  down moves, shot 1 selects, START leaves a page.
- **Free play.** SYSTEM CONFIGURATION's FREE PLAY is byte 0x806 of `User\Arcade\
  SRAM_TatsunokoVSCapcom.bin` (32 KB); its first two bytes (big endian) are the sum of the
  other bytes less 0x1700. The payload sets the byte from `WAL_FREEPLAY` before Dolphin opens
  the file, the sum moved with it. A dump without the file gets the game's defaults at its
  first boot.
- **Display.** `Dolphin.ini`: Vulkan, full screen, no on-screen messages, no stop confirmation,
  audio stretching. `GFX.ini` per internal resolution (`WAL_DOLPHIN_IR`, default 1: native),
  no MSAA (a 2D game). Measured on a Radeon 860M (Dolphin's speed counter, the attract's
  fights): the dump's 3x with 2x MSAA 53-60% (lag, crackling sound), 2x 57-73% in the fire
  stage, native 100% (short shader compilation dips); asynchronous ubershaders at 2x 39-55%.
- Verified headless (2026-11-23): boot (Eighting logo, title), coins (credits), START to the
  character select, player 2's start and lever, the test menu (system configuration), free
  play set by the payload ("FREE PLAY", START without a coin).

#### Dino King Battle - King of Jurassic

Netdol / D-Gate's Korean dinosaur card battle game (2005, `Game.exe` "KingOfJurassic" 1.0062,
Direct3D 8, 32-bit, 640x480 full screen; English texts). `.windowsloader`: `Game.exe`. Each
player scans a dinosaur card and skill cards under the cabinet's camera, then plays
rock-paper-scissors with three buttons (blue rock, yellow scissors, red paper). Board
`dinoking` (`dinoking.rs`, `dinoking_binder.rs`), loaded at the entry point (`payload_loader`),
the real keyboard and mouse filtered:

- **COM1 board** (9600 8N1; COM1, else COM2), single bytes, received on the serial thread, the
  window told with `0x401`, walked each frame (`0x407890` buttons, `0x407b60` dispenser,
  `0x408830` coins, `0x409fa0` errors). Board to PC: 1P yellow / blue / red `E0 D0 C8`, 2P
  `C4 C2 C1` (a "pressed" event each; no held state on the real board), their releases
  `3C 3A 39` / `34 32 31` (the input test only); `A` the test switch, `B` coin / service, `0` its
  release; dispenser `80` cards there (`85` empty), `88` card out (`82` jam). Never sent: `D`
  (COIN ERROR) and `C0` (SERVICE SWITCH ERROR), which stop the game for good. PC to board:
  `8C` dispenser status, `90` give a card (the starter card at each game start), lamps
  (`A?` / `C?`), attract and coin settings (`20 48 60 1?`, `83 73` at the start).
- **COM2** is a watchdog board (`0x482290`: `05 05DC`, then kicked each second): absent, the
  game does without it.
- **Cards.** The camera (a DirectShow capture graph, `0x429530`) feeds ColorZip's
  `DecoderLib.dll` `czDecoder`: each card's colour code (the `ColorCode` column of
  `Data\DB\DinoDB.txt`, `SkillDB.txt`). The profile's patch makes the camera's setup return
  success without building the graph (no "ColorCode Device could not init" box, no camera
  opened; the reads return nothing). The cards come from the game's own developer scan
  (`0x41fea0`, every frame of the card scan): `GetAsyncKeyState` Shift + a key = dino card n,
  Ctrl + a key = skill card n (`1`..`9`, then `A`..`Z`), answered by the payload for 150 ms. The
  players scan in turn (1P, then 2P), so the keys need no player. Without a dino card the game
  plays Ceratosaurus.
- **Card binders** (`dinoking_binder.rs`): each player's, drawn over the game (the `card`
  button, the game gets none of that player's colored buttons while it is open): the 39 cards
  (18 dinosaurs, 21 skills; English names from the game's name textures) in tabs (all,
  dinosaurs, skills, scissors, rock, paper); stick: move, blue: scan, yellow: next tab, red:
  close. Pictures: the game's `Sprite\dino_NN.jpg` and hand emblems `3d\scan\mark_y/b/r.tga`
  (TGA decoding added to `card_ui`). Drawn by `overlay_d3d8.rs` (new): a back-buffer-sized
  BGRA canvas in a managed texture, alpha blended before each Direct3D 8 `Present`.
- **Free play** (the common `WAL_FREEPLAY`, on by default): the operator menu's EventMode
  (`EVENTMODE = TRUE` in the cabinet's `D:\DKOption.txt`, set at each start): a colored button
  starts a game, no coins ("EVENT MODE" on screen).
- **Display.** The 640x480 full-screen device windowed (`WAL_D3D9_WINDOWED_SIZE`), presented
  4:3 in a borderless screen-sized window, black around.
- Verified headless (2026-12-02): boot, attract, free play, the starter card, one-player easy,
  binder scans (Albertosaurus, Running Power Slam taken by the game; a second dino card refused
  by the game), battles won with the buttons (round 2, Special Skill Chance).
- The user: 100% (2026-12-02, desktop: binder scans, battles).

### 6.3j UNIS (`crates/payload-unis`)

UNIS's PC-based arcade games. System `unis`, payload `wal_unis.dll` (64-bit; `wal_unis32.dll`
for 32-bit games) installed as `xinput1_3.dll`, which Unity loads at start: no pads, the real
keyboard and mouse filtered, the common crosshair option. The Unity games' `DllImport`s are
resolved through Mono's `GetProcAddress` (`payload-common`'s `mono_imports.rs`), the guns'
place on the picture is `payload-common`'s `gun.rs` (both shared with the arcadepc payload).

#### Dino Invasion

The "shunxiang" gun cabinet (Unity 5.4, Mono `mono.dll`, 64-bit; `WAL_UNIS_BOARD=shunxiang`,
the default), four guns. The dump is rebuilt without the repack's BepInEx, DemulShooter
plugins, launcher, logs and the root copies of the plugins; the camera tracker's `FTD2XX.dll`
(the dump's `ftd2xx64.dll`) is in `DinoInvasion_Data/Plugins`, so the real `LC64.dll` loads.

- **Board (`shunxiang.rs`).** `serial_manage_shoulie` on COM3 (19200 bauds), Mono's
  `SerialPort`. Frames `55 5A`, the coins inserted per gun (8 counter bytes), the start,
  trigger and function bits (bytes 10, 11, 12; function 0 the menu, 1 the selection), two
  zeros, the XOR of the 15 bytes before; at most every 16 ms. The PC's `55 5B` frames (the
  guns' blowers) are ignored.
- **Guns.** `LC64.dll`'s `LCGetPoint(gun, x, y, brightness)`: the gun's place on the picture,
  0..1 from the bottom left (the camera's y up). The game maps it through its calibration
  (`Assets/config/game/hwok_tmp/data1.txt`: its first four points the corners (0, 0), (1, 0),
  (0, 1), (1, 1): the aim unchanged). The game draws no gun cursor: the crosshair option on.
- **Dongles.** `DllBindFunc`: present, verified, the licence `dog_check` compares (95 215 208
  249 248 165 248 66); `Sense4`: every call succeeds.
- **The game scene's gun hardware.** The game scene reads its coins, triggers and operator
  keys from `gun_hardware_shiyu`: a separate I/O server's data (`shiyu_gun_work`, a TCP
  client of 127.0.0.1:5000, absent: the boot's "connection refused"); `gun_hardware_shunxiang`
  reads a scene's own `serial_manage_shoulie`, idle (only the boot scene's, kept across
  scenes, runs the port). Both classes' `get_coin_count`, `get_gun_status`, `get_key_func` and
  `is_read_serial_data` are replaced (`Mono::replace`) by the payload's, reading the active
  board manager (`serial_manage_shoulie.myserial_manage_shoulie`). They are replaced once the
  game's domain runs (its board manager started): replaced earlier, the code is the root
  domain's and the game compiles its own.
- **Play.** A coin joins its player (bullets), no start key.

#### After Dark

UNIS's After Dark (1.1, `after-dark`; 2.3, `after-dark-2-3`: the same `GamePlayer.exe` and
profile, another `main.vmo`): a Virtools 3.5 player linked into
`GamePlayer.exe` (32-bit, MFC 9.0: `vcrun2008`), the game in `main.vmo` and `Module/*.nmo`;
`WAL_UNIS_BOARD=afterdark`, two guns. The executable imports none of the payload's names:
`wal-loader` starts it with the payload (`xinput1_3.dll`, native first).

- **Player settings.** `GameConfig` (an ini, `[Settings]`, absent from the dumps; the profile's
  `files`): `FileName=main.vmo` (default `NtmGame.vmo`), `TexturePath=Textures`,
  `SoundPath=Sounds`, the window 1920x1080 (default 800x600, the 16:9 picture letterboxed in
  it), made full screen by `WAL_D3D9_FULLSCREEN`.
- **DirectInput.** The input manager creates it with `CoCreateInstance(CLSID_DirectInput)` and
  `Initialize(GetModuleHandle("ck2.dll"), 0x700)`: the player linked in, no `ck2.dll`, Wine
  refuses the null instance ("Initalization Error"). `WAL_DINPUT_DISABLE`'s fake DirectInput
  also answers `CoCreateInstance` (`dinput.rs`).
- **Serial gun board (COM1, 19200 bauds).** The executable's building blocks (Gun Status,
  Internal Coins) read 26-byte frames `40 80`, gun A's and gun B's buttons (bytes 2, 3: 0x01
  start, 0x02 trigger, 0x04 the motion seat's button, 0x08 the operator menu, 0x10 / 0x20 its
  + / -, 0x80 a coin, counted once per 100 ms held), X and Y of each gun (bytes 7..14, big
  endian, 0..4095 across the screen from the bottom left), `0D`, the XOR of the 25 bytes before.
  The game maps them through `coin.ini`'s calibration (`Gun1xMin` ... `Gun2yMax`, the operator
  menu's gun settings). The PC's frames (`40 80 ..` outputs, `50 90 0D`) are ignored.
- **HID board (`HID\Vid_0471&Pid_485e`).** The dongle and the guns' vibration, behind an
  encrypted feature-report protocol (the executable's driver: session key, MAC). The payload
  replaces the driver's device object instead: the boards' init (`0x415CA0`, "Init Dongle
  Failed !") puts ours in the board table (`0x8983B0`). The dongle block writes 8 bytes
  (command 0x42) and reads them back (command 0x30, sub-command 1); the I/O thread's polls
  (sub-command 2, the vibration) get 16 zero bytes.
- **2.3.** Its dump has no `D3DX9_41.dll` (1.1's has): Wine's draws its materials black,
  the profile installs Microsoft's (`d3dx9_41`).
- **Focus.** The videos (the attract's, the operator menu's) play through DirectShow, whose
  renderer creates 8x8 Direct3D devices on the desktop window: kept windowed
  (`WAL_D3D9_FULLSCREEN` leaves devices under 64x64 alone), they still take the focus, and the
  player pauses without it (`UseFocus`, default 1): `GameConfig`'s `UseFocus=0`.
- **PC keyboard.** The MFC message loop (`mfc90.dll`) is filtered too
  (`input_filter::messages`): the real F1 was MFC's help (WinHelp, the game hung).
- **Fourth stage** (`afterdark_stage4.rs`, `WAL_UNIS_AFTERDARK_STAGE4`, default on). The stage
  select (`Module/UI.nmo`) opens Arena of Terror once the first three stages are cleared in the
  game: its local boolean `开启第四关`, set by `关卡元素` from the stage flags `第一关`..`第三关`,
  reset with them to false at each game's start (`Int Data`'s Identity), tested by the cursor's
  `关卡判断`. The executable's `CreateFileA` of `Module\UI.nmo` opens a copy (`wal-UI.nmo` beside
  it) where that boolean is saved true and the reset's destination is another flag. The
  composition: `Nemo Fi` header (Adler-32 from 0 of the file, its field zeroed; packed and
  unpacked sizes), the zlib object table (id, class, data offset, GBK name per object), the
  zlib data (per object a state chunk: size, header, dwords; a boolean local's value dword 6, a
  parameter output's destinations from dword 9, object indices).
- **Operator menu.** F2; F2 again opens the selected item, + / - change its value. 2.3's menu
  (`1.vmo`) has two more settings than 1.1's, in `coin.ini`: `[CoinContinue] Coin` and
  `[VideoVolume] Volume`. The dumps' `coin.ini` (1.1's) has neither: the menu opened but took
  no button (its script stops on the empty value; it queries no key, gun or HID input). The
  payload appends the missing sections at the menu's values (5, 2) when absent; the game keeps
  the file after (`complete_coin_ini`).
- **Sound.** `CoFramework.dll` (UNIS's framework) opens its own DirectSound device
  (`DirectSoundCreate8` through `GetProcAddress`), sets its primary format to 8-bit mono and
  loops a 4 s 8-bit buffer filled with 0x00 (8-bit silence is 0x80): a constant -1.0 on its own
  stream, summed with the game's by the sound server, clipped every loud sound (1.1 and 2.3;
  2.3's louder sounds the most). The payload hooks the module's `GetProcAddress`: its device is
  ours in front of DirectSound's, its secondary buffers made with a volume control and set to
  the minimum. The profiles' volume (the common option, §6.7) is 60%: the sounds and music are
  mastered at full scale.
- **Play.** Coins, start; the game draws its own gun cursors (the crosshair option off). The
  game has no free play (its coin setting 0 does not give one): `WAL_UNIS_FREEPLAY` (default
  on, a profile option) makes a start press a coin, then the start.

#### Night Hunter: After Dark Chapter II

The "qumo" gun cabinet (Unity 5.5, Mono `mono.dll`, 64-bit, `qumo2_en.exe`;
`WAL_UNIS_BOARD=qumo`), two guns. Dino Invasion's code base: its LC64 camera and COM board are
unused, `gun_manage_qumo` reads everything from a USB HID board (`hid_for_qumo_recv`). Some dumps
carry a mod loader (`winhttp.dll`, BepInEx and a plugin putting the game on the mouse): the
profile takes Wine's `winhttp`, the game unmodified.

- **Board (`qumo.rs`).** STMicroelectronics 0483:5750, version 0200, opened by `USB_HID.dll`
  (Mono): `SetupDiGetClassDevs` / `SetupDiEnumDeviceInterfaces` /
  `SetupDiGetDeviceInterfaceDetail` (the path, UTF-16), `CreateFile` (ANSI) and
  `HidD_GetAttributes`, then a read handle and a write handle, overlapped `ReadFile` /
  `WriteFile` on its threads (`GetOverlappedResult`, the `OVERLAPPED`'s event set). Those
  `DllImport`s are the payload's: one interface, its path's handles the payload's
  (`0x5A12xxxx`), every other handle the real functions'. The game writes a report each
  update (10 ms at most: recoil, lights; accepted), the payload answers each with an input
  report (else every 50 ms): its event manager hands the game one report a frame, a faster
  board would queue them.
- **Input report.** 16 bytes after the report id 0: `AA`; byte 1 the operator's buttons (bit 2
  test, 1 service, 0 reset); byte 2 each gun's buttons (P1 / P2 bits: 7 / 6 coin, 5 / 4 big
  button, 3 / 2 trigger, also the start, 1 / 0 emergency stop); byte 3 bits 7 / 6 the change
  of weapon (the pump); per gun three bytes (P1 5..7, P2 8..10): x's low byte, y's low byte,
  x's high nibble (bits 4..7) and y's (bits 0..3). The game counts a coin on each press.
- **Guns.** 12 bits, 0..4095 from the picture's bottom left (y up), mapped by the game through
  its calibration `Assets/config/game/excel_data/jiaoqiang.csv` (the dump's: a cabinet's
  guns): the profile's file, every corner at 0 / 4095, the aim unchanged. The game draws its
  gun marks (the crosshair option off).
- **Dongle.** `Sense4` (`dog_hardware_sense_4`, verified at start): every call succeeds
  (Dino Invasion's functions).
- **Operator menu.** Test opens it, reset moves (held: repeats), service selects
  (`config_cehua_houtai`: move `FIX_BUTTON`, OK `SERVER_BUTTON`).
- **Free play.** The operator's setting (`Free_Play` in
  `Assets/config/game/excel_data/data_info.csv`, beside the bookkeeping): set at start from
  `WAL_UNIS_FREEPLAY` (default on, a profile option), the rest of the file kept.
- **Play.** The trigger starts a game, the other gun's trigger joins. Natives `trigger big
  change coin stop` (each gun), `test service reset` (the operator's).
- **3.0.2** (`night-hunter-after-dark-chapter-ii-3-0-2`). The same executable and board code,
  four missions (scenes 1, 3, 5, 6: Ice Castle, Misty Swamp, Lost Trails, Mission 4; 2.0.6
  has two: its scenes 2 and 4 are unfinished, no level data). The game plays the first
  mission without the select (`RUN_FIRST_LEVEL_NO_SELECT`, default on) and the fourth last,
  once the others are cleared (`MUST_PASS_LEVEL_4 = NO`): the profile's
  `config/config_game_run_type.txt` (the dump's) sets `RUN_FIRST_LEVEL_NO_SELECT = NO` and
  `MUST_PASS_LEVEL_4 = YES`. Its select scene (`level0`, `Panel_head/select`) shows three
  islands: the fourth's (`image_level4`, `show4`, `label4`) is inactive, over the third.
  `nighthunter_mission4.rs` (`WAL_UNIS_NIGHTHUNTER_MISSION4=1`, the profile's) gives the
  player's `CreateFileW` of `level0` a copy beside the executable: those objects active
  (a `GameObject`'s `m_IsActive` its last byte), the island at the map's bottom right (a
  `RectTransform`'s `m_AnchoredPosition` / `m_SizeDelta` at bytes 84 / 92), each original
  value checked first. After a mission the game picks the next one at random: the fourth,
  it starts it without the select.

#### Raccoon Rampage

UNIS's water-gun cabinet (Unreal Engine 4.26, 64-bit, `RSGame-Win64-Shipping.exe` 1.4, its PDB
in the dump; `WAL_UNIS_BOARD=usbplugins`), four guns. The executable imports `xinput1_3.dll`:
the payload. The game loads `Plugins/UsbPluginsDll.dll` (the I/O board over USB HID, the guns,
the dongle) and looks its `BIND_*` functions up by name (`FWindowsPlatformProcess::GetDllExport`,
the executable's `GetProcAddress`, hooked): for that DLL the payload answers the I/O, coin and
dongle functions, the others (lights, recoil, settings files) are the DLL's own.

- **I/O (`usbplugins.rs`).** `BIND_GetIoData(FCoUnisIoData&)`, 49 bytes read by
  `ABPGameState::ParseIOData`: byte 2 the operator's buttons (bit 2 test: the menu, its move up;
  1 its move down; 0 its enter), byte 5 the triggers (bit 7 - n gun n: a press starts the gun's
  game, the cabinet has no start buttons) and the water tank's sensors (bit 3 low, 2 medium,
  1 high: medium, the normal level; none = no water, coins locked), bytes 6..9 the ticket and
  card dispensers (clear), 10..25 each gun's raw x, y (big endian, unused).
- **Coins.** Counted by the DLL: `BIND_GetCoinNumByPlayer`, `BIND_DecCoins`,
  `BIND_AddKeyboardCoins` are the payload's counters (a coin press one coin). The game's pay
  setting (operator menu, Game Setting; the dump's `Setting_Pay.ini` is empty) is free play.
- **Aim.** The game maps each gun's raw x, y through the operator menu's grid calibration
  (`Setting_Hardware.ini` `Calibrate_<n>P_<cell>_LT_X`..., `ABPGameState::GunDataToScreen`) to
  its 1920x1080 picture (`FPACKET::iX`, `iY`, then `UBPGameInstance::SetMouseLocation`, the
  game's crosshairs). `GunDataToScreen` (RVA 0x9B3110) jumps to the payload's: the gun's place
  on the picture times 1920x1080; `IsGunCalibrate`'s `xor al, al` (0x9B7290) is `mov al, 1`
  (DemulShooter's Raccoon Rampage module patches the same RVAs). Both checked first: another
  version keeps the game's code.
- **Dongle.** `BIND_InitDongle`, `IsDongleExist`, `IsDongleVerify`, `UnInitDongle`: true;
  `BIND_SetLocalTime` (the menu's clock) changes nothing.

Headless checks: attract, two players joined by their triggers, aim and shots, the operator
menu (test, down, enter: Gun Test, every gun "Corrected").

#### Crazy Ride

UNIS's driving cabinet (Unreal Engine 4.19, 64-bit, `CrazyTaxiGame-Win64-Shipping.exe` 1.9, its
PDB in the dump; `WAL_UNIS_BOARD=usbplugins`, the game told by its executable): the same
`GetProcAddress` answers as Raccoon Rampage's, for `Plugins/UsbPluginsDll_R.dll`.

- **I/O.** `BIND_GetIoData`, 33 bytes (`ACTGameState::ParseIOData`): byte 2 the operator's
  buttons (as Raccoon Rampage's), byte 3 bit 0 the start button (in a race, while a mission
  runs, the nitro: `ACTVehiclePlayerController::ApplyIOData` calls `IO_TurnOnWing`, the
  super nitro, one of the charges; also on b1), 1 the seat motion's pause
  (each press toggles it), 2 the seat belt (set: fastened), 7 a coin (unused); byte 6 the
  brake, 7 the gas.
- **Wheel.** `BIND_IsExistSteeringWheel`, `BIND_OpenSteeringWheelDevice`: true;
  `BIND_GetSteeringWheelAngle()`: 255 full left .. 1 full right (the cabinet's wheel: left the
  high values), 128 the centre. The game maps it and the pedals through the operator menu's
  input calibration (`Setting_Test_Input.ini`, read by `IniFile.dll`, CRLF lines only: the LF
  file was ignored, "Steering wheel or gas pedal is not calibrated"): the profile's matches the
  payload's ranges.
- **Coins.** `BIND_GetInternalCoins()` the credits, `BIND_DecCoins(count)`,
  `BIND_AddKeyboardCoins(count)`. The dump's pay setting is free play.
- **One screen.** `Config/DefaultManage_Menu.ini` `bEnableSplitscreen=true` (`AManage_Menu::
  SetSplitscreen`): a 2520x1080 window, the main picture 76 % of it, the cabinet's 600x800
  touch screen (the ranking list) at its right. The profile's copy sets it false: a 16:9
  window, one picture.

- **Force feedback.** `BIND_SetSteeringWheelData(force, centre, shake, 0)` (the DLL's wheel
  motor): the centring force level (`iSteeringWheelForceFeedback`, 0..10, 3 by default, the
  operator menu's; 0 while the game starts), the centre (128), the shaking level
  (`iSteeringWheelShakingForce`, set while the car hits or bumps, 0 otherwise). The payload
  sends the launcher a centring spring and a vibration, a tenth of the full force per level.
- **Full screen.** The game sizes its window from the screen's height (2133x1200 on a
  1920x1200 screen: its right side cut off): a 1920x1080 desktop (`WAL_DESKTOP_SIZE`), its
  window a borderless popup (`WAL_WINDOW_POPUP`) fitted onto the screen, aspect kept.
- **Keyboard.** The arrows steer (left / right: `lx`) and drive (up the gas, down the brake),
  pushed over 500 ms (`keyboard_ramp_ms`); the operator menu opens on test only (up is the
  gas).

Headless checks: attract, start, car select, a race (gas, steering both ways), the operator
menu (Hardware Test, Input Test), the force feedback outputs.

#### Crazy Speed Arcade

UNIS's "game232" driving cabinet (`release/Client_r.exe`, Ogre 1.x, 32-bit, no symbols;
`WAL_UNIS_BOARD=game232`, `crates/payload-unis/src/game232.rs`), started with the payload by
wal-loader.

- **Board.** COM1, 19200 bauds 8N1, overlapped reads of one byte: the board streams `AA AA`,
  10 data bytes, their CRC-16/Modbus (low byte first). Data: three axes (16-bit little endian,
  0..1024, the game's value `1 - raw / 1024`: wheel, gas, brake), 20 buttons (bytes 6..8),
  byte 8 bit 7 a coin (counted on each frame it is set: one frame per press). The axes go
  through `DATABASE/RuntimeSettings/AnalogAdjust.ini`'s calibration (the profile's: 0..1).
  Buttons, through `configure/js_game232_map.dat`: 5 START/NOS (confirm, nitro), 4 VIEW (the
  camera; on the title the game card's renewal), 9 the operator's (it quits the game: not
  mapped), 0 / 1 the menus' up / down (the vertical lists: the d-pad, the keyboard's Page Up
  / Page Down, the game's own keys for them). The wheel selects in the horizontal menus (the
  d-pad's left / right turn it fully); the arrows steer and drive.
- **Display.** The game asks for a 1360x768 full screen mode (constants in its code), which
  Ogre refuses when the screen lacks it: `WAL_D3D9_WINDOWED_SIZE=1360x768` (the mode added to
  the adapter's list, the device made windowed) in a borderless window (`WAL_WINDOW_POPUP`) on
  a 1360x768 desktop (`WAL_DESKTOP_SIZE`) fitted onto the screen, aspect kept. Ogre sizes its
  view from the window's client area: a screen-sized window (`WAL_WINDOW_SIZE: screen`, the
  first setup) zoomed the 1360x768 picture, its right and bottom cut off. Ogre's render
  system (`RenderSystem_Direct3D9.dll`, loaded after the start) makes the window: the fake
  desktop's hooks reach the DLLs of the game's directory loaded later (`late_hooks.rs`), and
  the window's client area answers in desktop units (`WAL_DESKTOP_CLIENT`). Force feedback
  (the game's OIS effects made the board's frames, `CForceFeedbackEffect_Game232`): `AA AA`,
  the length, kind `06` a constant force (two durations in 1/900 s, the force s16
  -10000..10000, > 0 to the right, sent again while it lasts) and kind `07` a vibration (its
  duration, 63000 for until stopped, a second time, its strength s16, its frequency in
  1/25 Hz). A race keeps several vibrations, one per frequency (2.9, 4.3, 7.2 and 9 Hz seen,
  each stopped with a strength of 0): the strongest is played, each effect until its end.
  A wall hit sends constant forces of about 4200 for 135/900 s. A vibration frame without
  duration (both 0) stops every vibration (the race start's 3.6 Hz rumble, until stopped, ends
  only so: kept, it shook the wheel the whole race); `08` stops every effect (the race's end).
  `WAL_UNIS_FFB_LOG=1` logs them.
  The game sends no centering (its OIS effects are only these; its `AutoCenter` settings are
  the car's steering): the wheel's centering spring, `WAL_UNIS_WHEEL_SPRING` (percent, 50, the
  GUI's Wheel centering), sent every second.
  Ogre creates the device from `RenderSystem_Direct3D9.dll`, loaded later by `OgreMain.dll`:
  the d3d9 shim's imports are now late hooks (`late_hooks.rs`), every DLL of the game's
  directory loaded later gets them.
- **Shaders.** The dump's `d3dx9_28.dll` native (Wine's compiler dropped the shaders'
  constants: "Parameter ... does not exist").
- **WMI.** `Win32_LogicalMemoryConfiguration` (absent from Wine) enumerates nothing: the
  checks after `IEnumWbemClassObject::Next` are made `jne` (no object skipped).
- **Machine id.** A licence key bound to the cabinet ("UNIDENTIFIED SYSTEM ID"): its check
  answers valid.
- **Dongle.** The game's actions (64-byte blocks) are RSA-encrypted with a public key in the
  game (OpenSSL) and decrypted by the dongle (`dic32u.dll`, the private key): without it every
  dispatched action came out garbled ("no module process this action", START spending a
  credit, the title staying). Both functions return at once: the actions in clear.
- **Offline.** The network engine's connection thread (to an internet dispatch server, every
  30 s) crashed on its queue (its global overwritten at the engine's start; the crash dialog,
  "CrazyForSpeed", took the screen): it ends at once, and `connect` to non-local addresses is
  refused. The engine's shutdown skips the queue's release (crashed at the exit). The game shows
  OFFLINE and plays Tournament / Time Attack.
- **Rear view mirror.** Its material's empty texture unit drew it white (the game adds the
  mirror's render texture as the next unit): the profile's material has none.

Headless checks: coin, credits, START, game card (timeout: no card), car and course select, a
race (gas, steering both ways, the mirror).

#### Elevator Action Invasion

UNIS / Taito's two-gun elevator cabinet (Unreal Engine 4.26, 64-bit, `ESGame-Win64-Shipping.exe`,
its PDB in the dump; `WAL_UNIS_BOARD=usbplugins`, the game told by its executable): the same
`GetProcAddress` answers as Raccoon Rampage's, for `Plugins/UsbPluginsDll.dll`, its "ESIO"
board and USB guns.

- **I/O.** `BIND_IsExistESIODevice`, `BIND_OpenESIODevice`: true; `BIND_GetESIoData`, 17 bytes
  (`ABPGameState::ParseIOData`, into `FIoData`): byte 2 bit 0 the operator's enter, 1 down,
  2 up (test: the menu), 4 start 2P, 5 start 1P; bytes 3, 4 the left and right doors' sensors
  (low nibble: the door closed, `LeftDoorVal`; bit 7 `bInfraredHit`, bit 6 `bInfraredError`:
  the doors' hand sensors, clear); bytes 5..12 each gun's raw x, y (0..4095, big endian: the
  board's guns, used when the settings' gun type is 1); byte 13 the triggers (bit 1 1P, 0 2P).
- **Guns.** `BIND_GetGunData(player, FPACKET*)` (`ABPGameState::Tick`, the gun type 0, the
  dump's): the payload writes the gun's place on the 1080x1920 portrait picture (`iX`, `iY`;
  the game clamps them to 70..1010, 70..1850 and moves its crosshair there), the trigger
  (`bLeftBtn`: its edges fire), the buttons, `iUSB` 1 (`ABPGameState::IsGun` wants it above 0:
  0 crossed the guns' icons out, a negative one skips the gun) and a calibration (`LeftTop`,
  `Middle`, `RightBotton`: the picture's corners and middle; none, "enter Setting Menu to
  calibrate!" in the attract).
- **Coins.** `BIND_GetCoinNumByPlayer`, `BIND_DecCoins`, `BIND_AddKeyboardCoins`: the payload's
  counters, as Raccoon Rampage's.
- **Doors (`eai_doors.rs`).** The cabinet's elevator doors, in front of the screen, are the
  game's: `ABPPC::SetDoorVal` → `UBPGameInstance::SetDoorData` → `BIND_SetDoorData(left, right)`
  (each door's closed part, 0 open .. 10 closed: closed for each elevator ride, opened at the
  floor). The payload moves them at the cabinet's pace (1.5 s open to closed), reports their
  positions as the sensors and draws them over the picture (`WAL_UNIS_DOORS`: the dump's
  `Attraction Doors Pack/1920x1080/Portrait` pictures, `DoorLeft.png`, `DoorRight.png` and the
  `DoorsBezel.png` frame; `payload-common`'s `images_d3d11.rs`, textured quads drawn at the
  swap chain's `Present` with its own device context state). The game's door video
  (`ShowDoorMV`, cabinets without doors, `bHasDoor` false) is not used.
- **Levels.** After the first mission (the helicopter's) the game shows its mission select.
  The game keeps no progress (no save game: the levels' passed flags are `UGameData`'s, in
  memory). A level is unlocked when every level of its list (`FSelectLevelData`) is passed
  (`UGameData::GetLevelIsUnlock`): its `je` there (RVA 0x7687CE, checked first) is a nop,
  every level unlocked.
- **Focus.** A shot beside the picture (a mouse click on the bezel or the desktop) took the
  game's focus: `WAL_DESKTOP_ACTIVE` (the window never deactivated), the bezel's strips answer
  `WM_MOUSEACTIVATE` with `MA_NOACTIVATE`.
- **Display.** The portrait picture: `WAL_DESKTOP_SIZE=1080x1920` (the game's window that size,
  fitted onto the screen, aspect kept), the landscape set's `Bezel.png` around it
  (`WAL_BEZEL`, `WAL_BEZEL_FIT`).

Headless checks: attract (the doors closing and opening), coins, start, a game (the doors at
each ride, aim, shots, enemies hit).

#### Wicked Tuna

UNIS's four-player fishing cabinet (Unity 2018, Mono, 64-bit, `WickedTuna.exe`;
`WAL_UNIS_BOARD=wickedtuna`, `crates/payload-unis/src/wickedtuna.rs`): four rods (a reel's
handle, the rod turned left and right and raised, a hook button) on one serial board. Unity
tries `xinput1_4.dll` first: disabled, the payload (`xinput1_3.dll`) is loaded at start. The
dump's mod loader (`winhttp.dll`, BepInEx and its input plugin) is not used: Wine's `winhttp`.

- **Board.** `IOBoardControler` scans COM 2..10 (`iobaordCom.dll`'s `exIO_Initiate(port,
  115200)`), then reads 48 bytes (`exIO_ReadData`) after each command (`exIO_SendCmd`, 26
  bytes: lights, the reels' and rods' resistance, shakers, tickets: ignored). The payload
  answers those `DllImport`s (`mono_imports.rs`). Data: four 12-byte records, byte 0 `A1` +
  the player, byte 2 bits 0..2 the reel's position (each change one step of the line: the
  game's `GetRollingRope`), 3 the hook button (cast, confirm; menus move with the reel), 4 a
  coin (counted on each read it is set: one read per press), 5 / 6 / 7 the operator's repair,
  service, test; bytes 3, 4 the rod's direction, 5, 6 its angle (12 bits each, high nibble
  first), 7..9 the tickets left, 11 the complement of the sum of bytes 0..10.
- **Rods on light guns.** The game maps direction and angle through the operator menu's
  per-player ranges (`logs/Data.dat` `AdLeft` / `AdRight`, `AdMin` / `AdMax`; the dump's:
  player 1 a cabinet's, 2..4 min = max), then turns the rod and drops the hook at
  `FishPointRange - dir × 2 FishPointRange` (`PlayerCtrl::StartFlyHook`), and asks for the rod
  raised (≥ 0.7) or lowered during a fight. The payload: the gun's x the direction (the
  board's from the right: 0 the rod turned right; checked headless, the rod's tip follows the
  aim), its y the angle (aimed up: raised), the trigger the hook button, a held button the
  reel (one step per read, the board read every other frame). `WAL_UNIS_TUNA_AIM=column` (the
  default): each gun's x across its player's quarter of the picture (the four players' columns,
  left to right); `screen`: the whole picture (pads, a mouse). The profile's `logs/Data.dat`
  (installed at each start, as the dump's otherwise: free play, English) has every range
  0..4095, its `logs/Data2.dat` the bookkeeping cleared.
- **Sound.** Bass streams opened with a speaker flag per player (`GF_SoundManager::
  InitSound4`: 1 front left, 2 front right, 3 rear left, 4 rear right, music on all): on a
  stereo device BASS refuses the rear ones (`BASS_ERROR_SPEAKER`, 42: players 3 and 4
  silent). The payload's `BASS_StreamCreateFile` (the same `DllImport` hook) opens a refused
  stream again on the front speaker of its side.
- **Online.** `UnisINTR.dll` (UNIS's network service) is off in the game's code
  (`isUseUnisINTR = false`).

Headless checks: coin, join on free play, mode and character select, the fish radar, casts,
fights (the line reeled in, the rod raised and lowered), fish landed (a shark), the rod's
direction both ways, player 3's sounds on the front speakers.

#### Fantasy Soccer

UNIS's four-player football cabinet (Unreal Engine 4, 64-bit, `FB-Win64-Shipping.exe` 2.4,
no PDB; `WAL_UNIS_BOARD=usbplugins`, the game told by its executable): each player has a stick,
a red and a blue button and a real ball kicked against a sensor. The game loads
`Plugins/UsbPluginsDll_R.dll` as Crazy Ride does.

- **Packed executable.** The executable's code is unpacked at run time (sections without
  names): it reaches the DLL's functions past the hooked `GetProcAddress`. Once the DLL is loaded, each export the payload answers is patched to jump to
  the payload's function (`mov rax, f; jmp rax`; every export is 16 bytes or more). The board's
  layout was read from the unpacked image (dumped from memory by the payload during the work):
  the game state's tick reads `BIND_GetIoData` into its 0x511 and parses it.
- **I/O.** 33 bytes. Byte 3: the operator's (bit 7 test: opens the menu, moves down; 6 up,
  the up arrow and the d-pad's up; 5 enter). Byte 4 bit 3 - n: a button of player n's (not on the operator menu's input test).
  Bytes 5, 6: the ticket dispensers (a nibble each player, clear). Byte 11 + n: player n's ball
  sensor, the kick's strength (the game takes it when it rises from 0: one read per kick).
  Byte 15 bits 7 - 2n: the red button (accelerate; any button starts), 6 - 2n: the blue one.
  Bytes 16 + 2n, 17 + 2n: the stick's x and y, 255 full left / up .. 0, 128 the centre (dead
  zone 20). The operator menu's input test (Main Menu, Input Test) shows each part.
- **Calibration.** `Setting_Test_Input.ini` (`IoDataList_iMin_X_%dP`... the sticks' and the
  balls' ranges, `bIsVerify_Rocker` / `bIsVerify_Football`, CRLF lines): without it every slot
  warns "The joystick or the ball or the camera is not verified". The profile's has every
  player's; `Setting_Webcam.ini`'s `bEnableWebcam=false` (the players' photos: no camera).
- **Coins.** `BIND_GetInternalCoins(player)`: the player's coins since the start (the game adds
  each increase to the player's credits; three a game).
- **One screen.** `AManage_Menu`'s `bEnableSplitscreen` (on: a 3840x1080 window, the cabinet's
  second screen's video beside the game, "Video File Missing") is set off in the user's saved
  `Manage_Menu.ini` before the game reads it (`WAL_UNIS_SPLITSCREEN=1`: both screens). The
  engine's `-ini:` command line override did not take.

- **Full screen.** The game sizes its window from the screen's height (cut on 16:10): a
  1920x1080 desktop fitted, its window a borderless popup. The executable's import table is
  filled after the payload's start (packed): `WAL_PACKED_IMPORTS=user32.dll`, its image's
  slots of the hooked functions replaced as they appear (`iat.rs` rescans the image for 20 s).
  The engine's `-fullscreen` did nothing: the game sets its windowed resolution itself
  (`r.SetRes %dx%d%s`, its width the height × 16/9).
- **Keyboard.** The arrows move the player (the stick); the up arrow is also the menu's up.

Headless checks: coins (3/3), two players joined, mode select, a match (moves, accelerate,
kicks), the operator menu and its input test (buttons, calibration).

#### Mighty Moto

UNIS's motorbike cabinet (Unity 2.x, 32-bit, `motobikeV1.0.9.exe`, 2009;
`WAL_UNIS_BOARD=mightymoto`, `crates/payload-unis/src/mightymoto.rs`), started with the payload by
wal-loader (no XInput import; `xinput1_3: "n,b"`, else Wine's builtin is loaded).

- **Keys.** The cabinet's controls are keys (its board a key encoder): the scripts read Unity's
  `Input` (`headScript`: `1` start, `2` the item, `3` a coin, `4` the operator menu, the
  `Horizontal` axis the handlebar, the `d` / `up` buttons the gas, `u` the brake; `myCar`: `s`
  back, space the handbrake; `houtai`, the operator menu: `j` / `l` move, `d` enters). The real
  keyboard is filtered; the payload posts these keys to the game's window as its own key
  messages (`input_filter::post_key`, held for the key state polls) and gives the fake
  DirectInput (`WAL_DINPUT_DISABLE=1`) the same keyboard. The stick's x past a third of its
  travel is the arrows, the gas and brake pedals (`accel`, `brake`) the keys too.
- **Settings.** `SaveData.xml` beside the executable (free play on in the dump), written back by
  the game: the profile installs a copy of the dump's.

- **Keyboard.** The arrows steer and drive (up the gas, down the brake), Page Up / Page Down
  move in the operator menu. No force feedback: the game drives nothing (no board output; its
  network code is SmartFox, the linked cabinets' races).

Headless checks: attract, start, track select, a race (gas, steering both ways, overtakes).


#### Big Foot Crush

Unity 2022.3, Mono, 32-bit (`WAL_UNIS_BOARD=bigfootcrush`, `crates/payload-unis/src/bigfootcrush.rs`),
started with the payload by `wal-loader`. The Windows build of an Android cabinet's game: the board
bridge (`Framework_Call_JNI`) is empty, nothing comes from the MCU.

- **Settings.** The dump lacks the APK's `StreamingAssets/Setting`; the game reads
  `C:\mnt\sdcard\UNIS_GameData\Setting` (`c_folders`, the profile's `files`): `Config.ini`,
  `PlayerSetting.ini`, `Menu0/ConfigReadOnly.ini` and `Menu0/Framework_Menu_Main.ini` are made for
  this cabinet. `GlobalSetting.GetMenuSetting` throws on a key without a menu row, so every key
  the game asks is a row (hidden when it does not apply: tickets, the cabinets' link). An empty
  `BootLoader/BinName.ini` passes the boot's comparison with the missing APK file.
- **Keys.** `W` the gas, `A` / `D` the wheel (`CarAll`), `1` a coin, `M` test, the arrows the
  menu's values (`Framework_Keyboard_Test`), posted from player 1's stick. The wheel is `A` / `D`
  out of the menu: the left arrow is the operator's free coin there. Unity 2022's `KeyCode` is the
  place on a US keyboard of the key a virtual key has in the host's layout (on AZERTY `VK_W` reads
  as `Z`, whatever the message's scan code): each is posted as the virtual key at that place
  (`MapVirtualKey(scan, MAPVK_VSC_TO_VK)`). Headless runs have a US layout:
  `XKB_DEFAULT_LAYOUT=fr` tests another.
- **Operator menu.** Its keys go through the link between a cabinet's two PCs: `GetData` /
  `SetData` of `Framework_UART_Manager` replaced to answer it (`GetFromOther2` = 1, `GetFromOther4`
  echoes `SendToOther4`), the MCU's polling coroutine ended (its IO ERROR). Leaving the menu, an
  Android player restarts; `CallBackState.OnMenuEvent`'s IL is patched to load the game's scene as
  the editor does. `Mono::replace` has a 32-bit jump for this game.
- **Picture.** Portrait (the logo, truck select and counters are laid out on 9:16): a 1080x1920
  fake desktop, fitted on the screen, black around.
- **Attract video.** AVPro Video has only its Android backend here (no native plugin): its
  `DisplayUGUI` stayed grey. `payload-common`'s `avpro.rs` replaces `DisplayUGUI.get_mainTexture`:
  a Unity `VideoPlayer` added to the `MediaPlayer`'s object plays its `m_VideoPath` from the
  streaming assets (`m_Loop`, no sound, `APIOnly`), its texture is the display's (black until the
  first frame; `LateUpdate` sees the change). The movie is MPEG-4 Part 2: the runner's winedmo
  needs GE patches 0113-0115 (GE-Proton11-12 runner, §5.3).
  The payload attaches to Mono only once `Assembly-CSharp` is loaded (attaching while Mono
  started crashed the game).
- **Not in the dump.** The maps' `SLFramework/Inis` tools (`IniManager`'s initializer also fails on `AndroidJavaObject`: the
  update check and these tools are skipped, harmlessly).

### 6.3k Adrenaline Amusements (`crates/payload-adrenaline`)

Adrenaline's PC-based arcade games. System `adrenaline` (Batocera's ES `adrenaline`), payload
`wal_adrenaline.dll` (32-bit) or `wal_adrenaline64.dll` (64-bit games) installed as
`xinput1_3.dll`: no pads, the real keyboard and mouse filtered (the games' own coin, operator
and quit keys). The Unity games' `DllImport`s are resolved through Mono's `GetProcAddress`
(`payload-common`'s `mono_imports.rs`). Both games have the Matrix dongle (`matrix.rs`).

#### Skylanders Cloud Patrol

Unity 4.2 (Mono `mono.dll`, Direct3D 9, 32-bit), a touch screen game (the mobile game's arcade
port). The dump is the cabinet's `DataPC` folder (`Skylanders.bat` updates it with
`Skylanders.jar`, then runs `Skylanders.exe`): `skylanders-cloud-patrol.windowsloader` points at
`Skylanders.exe`. Unity loads `xinput1_3.dll` after its Direct3D device: `payload_loader: true`
loads it at the entry point, so the crosshair overlay hooks the device.

- **Touch frame (`pqmt.rs`).** `PqmtScreenGestures` is the client of a PQ Labs frame's server
  (`PQMTClient.dll`, TCP 127.0.0.1:21555): `ConnectServer`, `SendRequest`,
  `GetServerResolution` (callback), the point frame callback (`SetOnReceivePointFrame`, cdecl:
  `TouchPoint { point_event 0 down / 1 move / 2 up, id, x, y, dx, dy }`; a finger missing from a
  frame is lifted). Each player's finger (id = player) is down where its gun points while
  `touch` (the trigger) is held, frames every 16 ms. The game maps a point to Unity's screen as
  (`x`, `resolution.y - y`) times desktop / resolution in integers: the resolution reported is
  0.6 times the screen's (the factor 1), the points in client pixels. The callbacks come from a
  payload thread attached to the game's Mono domain (`mono_thread_attach`; unattached, Unity 4's
  Mono crashes in the callback's wrapper), started at the game's first
  `SetOnReceivePointFrame`: a thread started before `mono.dll` loads has no slot in its static
  TLS (crash in `mono_thread_attach`).
- **Kaboom board (`kaboom.rs`).** `KaboomComDll.dll` (cdecl, `KABOOM_DLL_ERROR` byte 0 = no
  error): `InitLib(port)` on the first port, two coin counters (`GetCurrentCoinCount`, reset by
  `ResetCoinCount` after crediting: P1 on counter 1, the others on 2), the keypad's four press
  counters (`GetKeypadCount`: any change toggles the operator menu: our `operator`), the ticket
  dispenser (`Set/GetTicketFeederTicketToFeedCount`, `GetTicketFeederCount` fed / empty,
  `ResetTicketFeeder`): a ticket fed every 100 ms, never empty.
- **Dongle.** `matrix32.dll` (stdcall, the online device id only): `Init_MatrixAPI`,
  `Dongle_Count` 1, `Dongle_ReadSerNr` a serial, `Release_MatrixAPI`.
- **Play.** 4 coins a game (operator setting), then touches: element and character select,
  shooting. Natives `touch coin` (each player), `operator`. The common crosshair option (d3d9).

#### Infinity Blade FX

Unreal Engine 3 (Direct3D 9 / 10, 32-bit, a mixed-mode executable run by Wine Mono), the
touch screen sword game: swipes swing the sword, taps block and dodge. The dump's root holds
`infinity-blade-fx.windowsloader` (`Binaries\Win32\SwordGame.exe`), which imports the payload
(`xinput1_3.dll`): no Mono `DllImport`s, the hardware is hooked in the executable's imports.

- **Touch frame.** `PQMTClient.dll` imported (`ConnectServer`, `SendRequest`, `SendThreshold`,
  `SetOnReceivePointFrame`, `SetOnGetDeviceInfo`, `DisconnectServer`): `pqmt.rs`'s client
  through IAT hooks, the callback called from the payload's thread without a Mono attach, the
  points in client pixels (the game never asks the resolution). One player: P1's mouse or gun.
- **Gun swipes.** `WAL_GUN_SWIPE=<gain>` (profile option, default 1): while the trigger is held
  the finger moves `gain` times as far as the gun from where it was pulled. The game's swipe
  zones need 200 px at 900 px/s (`SwordGame.ini`): at gain 5 a flick of 6% of the screen's
  width hits (headless: the boss from 180 to 100 health), at gain 1 the same flicks do nothing.
- **Shield and dodges.** Fixed fingers, wherever the gun points (`pqmt.rs` `FIXED`, ids the
  player + 4 / 8 / 12): native `shield` (profile: `b2`, right click / the gun's second button)
  held on the block zone (`SwordShieldBlock`, x 0.41-0.59, y 0.8-1.0: the shield stays up, its
  count drops per blocked hit), `dodge_left` / `dodge_right` (`left` / `right`: the arrow keys,
  the gun's d-pad) on the dodge arrows (`SwordDodgeLeft` / `Right`, the bottom corners).
- **Kaboom board (`kaboom.rs`).** The board's library is built into the executable
  (`CKaboomCom`, `\\.\COMn`): packets `F10E` request / `B00F` reply, a 16-bit sum of the
  length, command and data bytes, u16 length and command; commands 6 keypad (18 bytes, the
  menu key's count at byte 14), 8 / 9 tickets to feed, 10 fed + empty, 11 feeder reset, 12 / 13
  the coin counters. Answered on any COM port (`serial.rs` `COM*`).
- **Dongle.** `matrix32.dll` imported by ordinal (#40 `Init_MatrixAPI`, #55 `Dongle_Count`,
  #61 `Dongle_ReadSerNr`): `matrix.rs`. The dump's `matrix32.dll` and `dinput8.dll` are a
  third-party loader shim (it asks for another loader's DLL): Wine's `dinput8`, our imports.
- **Engine settings.** The profile's `SwordEngine.ini` (`files`): `AllowJoystickInput=0` (with
  no pad the engine's joystick loop writes through a null device at the title: crash at
  `SwordGame.exe+0x18e488b`) and `AllowD3D10=False` (Direct3D 9: the crosshair, screenshots).
  Full screen from `-ResX= -ResY= -fullscreen` (the Resolution option).
- **Play (headless).** 4 coins a credit, touch: title, single player, the fight.

#### Fruit Ninja FX 2

Halfbrick's own engine ("Mortar", native, 32-bit, Direct3D 9), the touch screen fruit slicing
game. The dump's `DataPC\Fruit Ninja FX 2 Arcade.exe` is an AutoHotkey script running
`FruitNinja_2010_ATeamBuild_patch.exe` (not wrapped by the dongle's envelope):
`fruit-ninja-fx2.windowsloader` points at the latter. It imports no `xinput1_3.dll`:
`payload_loader: true`. Saves (`ArcadeCoins.json`, operator settings...) in `..\` (the dump's
root).

- **Touch frame.** `PQMTClient.dll` imported, as Infinity Blade FX: `pqmt.rs` through IAT
  hooks. The game asks the resolution but takes the points in client pixels (native mode).
  Several players' fingers at once (one per gun), and the touch surface's (`input.touch`, up
  to 10, ids after the guns' and fixed fingers, each kept by the nearest finger of the last
  frame): real multi-touch slices beside the guns' simulated ones; `WAL_PQMT_TOUCH=pad` (the
  whole touchpad is the picture, default) or `screen` (a touchscreen). Fruit Ninja FX as FX 2.
- **Gun slice.** A gun's shot is a point, the fruit is cut by swipes: `WAL_GUN_SLICE=<length>`
  (profile option, default 0.25 of the picture's height) makes each trigger pull a slice
  (`pqmt.rs` `Slicer`): down at the aim, out half the length, back through the aim to the
  other side, back to the aim, 8 frames of 16 ms, run to its end even if the trigger is
  released; held, the finger then follows the gun. Its direction is the gun's move over the
  last 6 frames, else alternate 30° diagonals. Menu buttons (powers, START's melon, the
  operator menu's arrows) get their finger down and up on the aim. Headless: random shots over
  a 60 s round cut 42 fruit.
- **Kaboom board.** Built in, on `\\.\COMn` (COM1-19): the game opens the first port answering
  command 24 (the board's version, two words: `kaboom.rs` answers 2, 2), then polls 6 (keypad:
  the operator menu), 12 / 13 (coins), 11 (feeder). 4 coins a game (operator setting).
- **Dongle.** `matrix32.dll` by ordinal: Infinity Blade's #40 #41 #55 #61 and #36
  `GetVersionAPI`, #50 `Dongle_Find`, #52 `Dongle_Version`.
- **Figurine portal (`fruitninja.rs`).** `NfcReader.dll` (cdecl, C++ names) opens COM19 down
  to COM1 itself (the machine's real ports): its imports answered "no reader" (`NfcOpen` 0).
  The power is picked on the screen instead.
- **Heap slack.** The game's bilinear image scaler (`+0x5b0a10`, at load) reads the next source
  row at the last one, a row past the buffer: on Wine a large block can end at a page's end
  (access violation at start, 2 runs in 7). The executable's `HeapAlloc` / `HeapReAlloc`
  blocks of 64 KB and more get 64 KB more (8 runs in 8 clean).
- **ReShade.** The dump's `d3d9.dll` + `ReShade.ini` (its shaders not in the dump) hidden:
  Wine's Direct3D 9, the common crosshair.
- **Fruit Ninja FX (the first one).** Its original `FruitNinja.exe` is wrapped by the Matrix
  envelope. REA analysis recovered this build's table-derived XTEA key without a dongle:
  its optional dongle key transformation is disabled. `FruitNinja.decrypted.exe` restores
  the three protected sections, imports and original entry point. Reproduction and
  reusable investigation notes: [FRUIT-NINJA-FX-DECRYPTION.md](FRUIT-NINJA-FX-DECRYPTION.md),
  `tools/scripts/fruit-ninja-fx-decrypt.py` (exact input hash enforced).
  `fruit-ninja-fx.windowsloader` points at the decrypted executable; the profile is FX 2's
  without its ReShade `hide` (none in this dump). Same hardware path: `PQMTClient.dll`
  imported (8 functions), the built-in Kaboom board on `\\.\COMn` (commands 13, 6, 11 then 12
  / 6 polled: coins, keypad, feeder). No `matrix32.dll` and no `NfcReader.dll` import (the
  dongle was the envelope's only), so no ordinal hooks, no figurine portal, no heap slack
  (not needed: clean starts). `Sleep(15000)` at start, after the window is created (the
  cabinet's boot wait, `+0x7bd89`): `WAL_PATCHES` makes it `Sleep(0)` (else a white window and
  GNOME's "not responding"). Version 1.4.0.0. Headless: 4 coins a credit, the Single
  Player melon sliced, a 60 s round (34 fruit from random shots), bonus screen, 7 tickets
  fed; F1 operator menu.

#### Jetpack Joyride Arcade

Halfbrick's own engine (native, 32-bit, Direct3D 9). On the cabinet `C:\Joyride\Joyride.bat`
updates `C:\Joyride\DataPC` and runs `mgjp fullscreen` there; `mgjp.exe` is wrapped by the
Matrix dongle's envelope (its code decrypted with the dongle over HID). The dump's
`mgjp_standalone.exe` is the unwrapped executable (dongle check removed, imports rebuilt):
`jetpack-joyride-arcade.windowsloader` points at it, `fullscreen` its argument. It imports no
`xinput1_3.dll`: `payload_loader: true` (and `xinput1_3: n,b`, else Wine's builtin is loaded
under the payload's path).

- **Folders.** The game reads its data from `..\DataPC\` and writes its saves (credits,
  tickets, operator settings: `ArcadeCoins.json`...) in `..\`. The profile's `c_folders` map
  `C:\Joyride` to the dump's `Saves` folder and `C:\Joyride\DataPC` to the dump;
  `WAL_ADRENALINE_CWD=C:\Joyride\DataPC` is set by the payload before the game's code runs.
- **Dongle.** `matrix32.dll` imported by name (`GetVersionAPI`, `Dongle_Find`, `Dongle_Version`
  too): `matrix.rs` `hook_names` (the unwrapped executable no longer checks it).
- **Board (`kaboom.rs`).** `KaboomCOMBoardManager` loads `KaboomComDll.dll` with
  `LoadLibrary` and resolves its 25 functions with `GetProcAddress` (any missing: no board):
  the executable's import hooked (`mono_imports::hook_game`). `InitLib(port, keypad, coins,
  tickets, x)` takes cdecl callbacks, called from the board thread: keypad `(keys)` on a change
  (operator 1, down 2, select 4, up 8), coins `(counter 1, counter 2)` running totals (the
  game credits their increase; `ResetCoinCount` zeroes them). The unwrapped executable had the
  `InitLib` call replaced by `xor eax, eax` and 6 nops (no board opened, no coins): the profile's
  `WAL_PATCHES` puts `mov ecx, [esi+0x10c]; call ecx` back (RVA `0xE552D`). Tickets:
  `SetTicketFeederTicketToFeedCount` / `GetTicketFeederCount` (a ticket every 100 ms); the lamps
  (`SetOutput`, `ClearOutput`, `ClearExtendedOutput`) are ignored.
- **Button.** The jetpack button is on the keypad: any of the down, select and up lines flies
  (button codes 1-3 pressed, 5-7 released), the operator line opens the operator menu from the
  attract and title states (in the menu: down / up / select). The game's DirectInput keyboard
  (it counts the keys held) sees nothing (`WAL_DINPUT_DISABLE`).
- **Play (headless).** 4 coins a game (operator setting), the button: the 45 s run, then the
  tickets (20 fed). Natives `button coin` (P1), `operator up down select`.

#### Rabbids Hollywood

Unity 2017.2 (Mono, Direct3D 11, 64-bit), four guns: Sixense STEM packs (electromagnetic
trackers, position and rotation) around a STEM base. `rabbids-hollywood.windowsloader` points at
`Game.exe`. Some dumps carry a Unity Doorstop proxy `winhttp.dll` loading BepInEx and a mouse
plugin: the profile sets Wine's own `winhttp` (no plugins, the hardware emulated instead). The
game draws its own crosshairs.

- **Trackers (`sixense.rs`).** `sxCore.dll` (cdecl): device 0 the base (`device_type` 14),
  devices 1-4 the guns (`device_type` 4, `device_type_extended` = the gun's number).
  `GunDetection` waits for the enabled guns plus the base
  (`sxCoreGetNumConnectedTrackedDevices`), flashes devices whose firmware differs (base MCU
  01.10, packs MCU CA.18 / DSP DA.17: reported as such), waits for the guns' auto-sync
  (`tracker_id` 7), maps them to the players. `sxCoreGetData` every frame: status, buttons
  (`START`: the trigger), position (mm, Unity flips z), rotation quaternion (Unity flips z and w).
- **Aim.** `InputCollisionMesh` casts a ray from the gun plus the receiver's place
  (`m_ReceiverOffsetY - m_SizeY / 2`, `m_ReceiverOffsetZ`) along the gun's forward axis onto the
  screen plane (`m_SizeX` x `m_SizeY` m, `ControllerBaseConfig.json`), to the viewport. Each gun
  stays at the receiver (position 0: independent of the scene's tracker scale, never "docked")
  and turns towards the point where the player's gun aims.
- **Gun mode.** `NewInputManager.ChooseInput` (its first frame) takes the guns only if
  "GunReady" came first, else the mouse for good; the dump's assembly sets "gun not found" in
  its `Awake` (mouse at once). A second after `GunDetection`'s setup (`sxCoreSoftReset`), from
  `sxCoreGetData` (main thread), the payload clears `m_GunNotFound`, sets `m_GunReady` and calls
  `ChooseInput` (Mono's embedding API) while `m_InputMode` is the mouse.
- **Kaboom Adrio board (`adrio.rs`).** `KaboomAdrioFxPlusFourFeeders64.dll` (cdecl,
  `KABOOM_DLL_ERROR`): `InitLib(port 2..19, keypad, coin, ticket, player button, spinner
  callbacks)`, `GetTargetVersion` 9 / revision 1102 (another revision: error popup), feeders'
  counts 0 after the reset. Callbacks: keypad `un16AllKeys` (operator 1, down 2, select 4, up
  8), coins (16-byte structure by value: its address; four doors of two counters, running
  totals), player buttons (`un16AllButton`: P n's start at bit 2n, button 2 at 2n + 1). They are
  called from `GetTicketFeederCountAdrio5`, which the game's board thread polls after every
  frame (a managed thread). Tickets: `SetTicketFeederCountToFeedAdrio5({ feeder, count })`
  targets, a ticket fed every 100 ms, never empty.
- **Dongle.** `matrix64.dll`: found as above; the save files' AES key is
  `Dongle_DecryptData` of fixed blocks (the dongle's key) checked against an MD5. Our XTEA
  fails the check: the game picks a random key each run, saves are not read back (operator
  settings at their defaults: 4 credits a game, four guns).
- **Play.** Coins, start, the guns shoot the posters (level choice) and the Rabbids. Natives
  `trigger start coin` (each player), `operator up down select`.

#### Tomb Raider

Unity 2017.2 (Mono, Direct3D 11, 64-bit), Rabbids Hollywood's hardware: four Sixense STEM guns
(`sixense.rs`, the same aim), the `KaboomAdrioFxPlusFourFeeders64.dll` board (`adrio.rs`,
version 9 / revision 1102) and the Matrix dongle. `tomb-raider.windowsloader` points at
`Game.exe`. The dump carries a Unity Doorstop proxy `winhttp.dll`: Wine's own in the profile.

- **Trigger and reload.** The trigger is the board's player button 2 (`un16AllButton` bit
  2n + 1, `InputManager.OnKeyEvent`); the tracker's `START` button reloads. Rabbids reads
  either for its trigger: the `trigger` native sets both there, only button 2 here (the payload
  tells the games apart by Rabbids' `NewInputManager` class); the new `reload` native sets
  `START`.
- **Gun mode.** `InputManager` starts with neither "gun not found" nor "gun ready" and takes
  the guns at `GunDetection`'s "gun ready" by itself (no `sxCoreSoftReset` in this game, no
  Mono patch).
- **Display options.** Resolution (`WAL_RESOLUTION`, default 1920x1080) goes into Unity's
  `-screen-width`/`-screen-height` through the profile's `{WAL_RESOLUTION.width}` and
  `{WAL_RESOLUTION.height}` arguments (any profile argument can use `{NAME}` of its
  environment, `.width`/`.height` the sides of a `WxH` value). The game is GPU-bound on an
  integrated Radeon 860M: 35-42 fps at 1920x1080, 47-57 at 1280x720 (it aims at 60).
  `WAL_TOMBRAIDER_POSTPROCESS=0` (the default; `tombraider.rs`) calls the game's own
  `GameplayCamera.EnablePostProcess(false)` every second (cinematics turn it on again): no
  post-processing stack nor volumetric fog, 40-47 fps at 1920x1080.
- **Saves.** The operator settings (free play...) are AES files whose key is the dongle's
  decryption of `SBK.Encryption.DataTransform.KEY` / `IV`, checked against the MD5s
  `m_KeyHash` / `m_VIHash` (a mismatch: a random key each run, the saves never read back, as
  Rabbids Hollywood). At the first `Dongle_DecryptData` (`matrix.rs`, the game's key thread)
  the payload sets those hashes to the MD5s of our decryption: the same key every run.
- **Play.** Coins, start (the game mode and chapter are chosen by timeout or a shot), then
  shots; an empty clip shows RELOAD. Natives `trigger reload start coin` (each player),
  `operator up down select`; the game draws its own crosshairs.

#### Rampage

Unity 2017.2 (Mono, Direct3D 11, 64-bit): three players, a joystick and an attack button each.
`rampage.windowsloader` points at `Game.exe`. The dump's `sxCore.dll` is unused (no Sixense
calls).

- **Board.** The same `KaboomAdrioFxPlusFourFeeders64.dll` as Rabbids Hollywood (`adrio.rs`,
  version 9 / revision 1102, callbacks), but its board thread calls no function every frame:
  the callbacks come from a payload thread started at `InitLib` (Mono loaded) attached to the
  game's Mono domain, every 10 ms. Player n's joystick is on the player buttons' bits 4n (down
  1, up 2, left 4, right 8); the attack buttons are the keypad's lines (P1 down, P2 select, P3
  up; operator 1), the operator menu's keys too. Coins: doors 1-3.
- **Play.** Coins, attack to join, then the monsters. Natives `stick_up stick_down stick_left
  stick_right attack coin` (each player), `operator`; the profile maps them (`native_map`: no
  start nor select, they would be another player's attack).

#### Hot Wheels: Kings of the Road

Unity 2018.3 (Mono, Direct3D 11, 64-bit): six seats, a steering wheel (with its motor), a gas
pedal and a coin door each. `hot-wheels-kings-of-the-road.windowsloader` points at `Game.exe`.
Some dumps carry a Unity Doorstop proxy `winhttp.dll` (a third-party controls patch for
another board emulation): the profile sets Wine's own `winhttp`. The game photographs its
players with a camera (none here: a grey disc).

- **Boards (`hotwheels.rs`).** `KaboomAdrioHotWheels64.dll` (cdecl, the board's id first):
  three boards, two players each. `InitLib(board, port, keyboard, coin, ticket, steering)` on
  the first port whose `GetTargetVersion` is 9 (revision 1143, else a firmware update) and
  whose `GetPlayerId` is under 8 (its first player's global id: 2 * board). The callbacks are
  static and shared, each with a global player id: keypad `(player, 0, keys)` (operator 1,
  down 2, select 4, up 8, accel 16), coins `(first player, 0, total 1, total 2)` (running
  totals), steering both players' `(player, init in progress, init completed, calibrated (as
  BOOLs), max left, centre, max right, wheel, pedal)`. No game call comes every frame: a
  payload thread (started at the first `InitLib`) attached to the game's Mono domain calls
  them every 10 ms. `GetSteeringStatus` reports a calibrated wheel.
- **Wheel and pedal.** Wheel 0..254 around 127. The pedal reads high released, low pressed
  (the game's default calibration 131 to 55; under 110 pressed, 25 and under a stuck pedal):
  140 released to 50 full, from `accel` (or the `gas` native). The launcher's four players are
  seats 1-4; the operator's keypad is player 1's.
- **Play.** Coins, the pedal to accept, a double press to boost. Natives `gas coin` (each
  player, the wheel on `lx` and the pedal on `accel`), `operator up down select`.
- **Force feedback.** The wheel's motor is a position servo (`SetSteeringParameters(board,
  wheel, target, power 0..100)`, `DisengageSteeringWheel`): the game rests it at the centre
  (power 69), shakes it between both ends for bumps (walls, hazards, coins, cars) and sways it
  in attract mode. On the player's wheel: a centre target as the centring spring, any other as
  a constant force towards it (the distance from the wheel times 4, at most the power);
  `WAL_HOTWHEELS_FFB` scales it (percent). The bumps' power is their own times the online remote
  settings' `steeringBumpMultipler`, 0 offline (no bumps): the payload sets the game's default
  0.9 then (Mono's embedding API). FFBArcadePlugin has no module for the game.

#### Need for Speed Heat Takedown

Unity 2021.2 (Mono, Direct3D 11, 64-bit, Sarbakan): one seat, a steering wheel with its motor,
gas and brake pedals, a nitro button. `need-for-speed-heat-takedown.windowsloader` points at
`Game.exe`. Some dumps carry a Unity Doorstop proxy `winhttp.dll` (a third-party controls
patch): the profile sets Wine's own `winhttp`. No Kaboom board: the game's `ControllersManager`
waits for the steering board, the LED strips and spotlight boards (none here: their managers
give up and retry every few seconds) and, on a motion cabinet (machine name `*MOTION*`), the
pneumatic seat.

- **Port (`steering.rs`).** `SteeringManager` lists the ports (`SerialPort.GetPortNames`: the
  registry's `HARDWARE\DEVICEMAP\SERIALCOMM`, Mono's `RegOpenKeyExW`, `RegQueryInfoKeyW`,
  `RegEnumValueW`, `RegQueryValueExW` `DllImport`s: a fake key listing COM3 only), skips COM1
  and opens each with `SerialPort` (115200 bauds; `WinSerialStream`'s kernel32 `DllImport`s,
  ANSI `CreateFile`, are `serial.rs`'s) until one answers `GET_TARGET_INFO` with product 1;
  firmware 5.35 (else `PicProgrammer.exe` flashes it). The LED strips and spotlight managers
  then try COM3 too: refused (access denied) while it is open, as a real port's exclusive open,
  else their probes would read the board's stream.
- **Frames.** `FE src cmd len(u16) payload.. sum`, the xor of `FE` and every byte after it 0;
  the board escapes a `FE` byte as `FE FE`, the PC only its sum. Board to PC: every poll (the
  game's thread, 15 ms) `EVENT_STEERING_POSITION` (14: wheel -1..=1 positive right, gas and
  brake 0..=1, buttons 1 nitro 2 brake), on a change `EVENT_BUTTON` (10: card 0, keys operator
  1, down 2, select 4, up 8) and `EVENT_COIN` (11: player 0, the coin counter; the game credits
  its increase); `GET_INIT_STATUS` (30) no error. The PC's other commands are acknowledged.
- **Play.** Coins, the gas pedal to join (no start button: the lobby waits for the cabinets
  linked, then the race with AI cars). Natives `gas brake nitro coin operator up down select`;
  the wheel on `lx`, the pedals on `accel` and `brake`. The operator menu (test) is driven by
  the wheel (previous / next) and the gas pedal (select).
- **Force feedback.** The board's firmware makes the forces: the game sends `SET_FORCE_FACTOR`
  (20: 1, out of track 0.5, hit obstacle 0.5, differential 1) at the race's start,
  `GET_CAR_INFO` (19, each physics step: speed 0..=1, hit props (destructables, landings: ±11),
  side hit (the car's lateral velocity change, -50..=50), vibration frequency 30 and intensity
  (drift, off road: up to 0.22), off road, vibration on) and turns the motor on and off
  (`ENABLE_WHEEL` 16, `DISABLE_WHEEL` 17). Played on player 1's wheel: a centring spring of
  25% plus 50% times the speed (times the force factor), the side hit / 20 as a constant force
  (held, fading in 120 ms; positive pushes right), the vibration intensity times 4 and the
  props' hits (|props| / 11, fading in 250 ms) as a vibration; `WAL_NFS_FFB` scales them
  (percent; its presence enables the board). The forces are traced in the payload's log (a
  line a second at most).
- **Render scale (`hdrp.rs`).** GPU-bound on small GPUs (HDRP, Radeon 860M at 1920x1080: 27
  frames per second in a race). `WAL_HDRP_RENDER_SCALE` (default 0.67) forces HDRP's dynamic
  resolution: the pipeline asset's `m_RenderPipelineSettings.dynamicResolutionSettings` (found
  from `RenderPipelineManager.s_currentPipeline`'s `m_Asset`, a Mono-attached payload thread,
  again whenever its values come back) set enabled, software, forced at the scale, the FSR 1
  upscaler (`EdgeAdaptiveScalingUpres`); the game's cameras do not allow dynamic resolution:
  `DynamicResolutionHandler.SetCurrentCameraRequest`'s IL patched to store true, at the game's
  first `DllImport` (before HDRP's first frame compiles it). The HUD stays at full resolution.
  0.8: 38-48 frames per second, 0.67: about 50.

#### Hot Wheels: Victory Lap

Unity 6 (6000.0.40, IL2CPP, Direct3D 11, HDRP, 64-bit, Sarbakan): one seat, Need for Speed Heat
Takedown's steering board (wheel, gas and brake, the boost on the nitro button, keypad, coin
door), LED strips and a pneumatic seat. `hot-wheels-victory-lap.windowsloader` points at
`Hotwheels.exe`; the dump's Unity Doorstop proxy `winhttp.dll` (a third-party patch): Wine's
own `winhttp`. The profile's `WAL_NFS_FFB` enables NFS's board (`steering.rs`, COM3 listed).

- **Ports (`rs232.rs`).** The game's `SBK.IOBoardLib.SerialProtocol` (the steering board, the
  LED controllers, the seat) opens its ports with `RS_232_DLL.dll` (Teunis van Beelen's RS-232
  library, cdecl, ports by index: `RS232_GetPortIndexByName("COM3")` 2), not Mono's
  `SerialPort`: its `DllImport`s are the payload's, on `serial.rs`'s port (`CreateFileA`
  through `steering.rs`: exclusive). The LED manager probes COM3 first (`GET_TARGET_INFO`,
  product 1: "Not a LED controller on COM3", closed), then the steering manager keeps it. The
  game writes a frame in pieces (`FE`, header and payload, sum): gathered into one packet.
  `RS232_PollComport` never waits and, after a poll that read data, reads nothing for 10 ms:
  the board's stream is endless (a frame at each empty poll), and the LED probe's read loop,
  reading while bytes come, never ended (the game stuck before its first scene).
- **Play.** As NFS: coins, the gas pedal joins and selects (car, model), the wheel moves; races
  with AI cars ("waiting for other player" times out). The operator menu (test): down next
  tab, select. `GET_CAR_INFO` comes each physics step: NFS's forces.
- **Webcams (`victorylap.rs`).** The cabinet's camera takes the player's picture before the
  race (`SBK.FaceDetection.FDManager`, OpenCV) when the operator's "Take Picture" is on (its
  default). `OperatorUtil.get_TakePicture` is replaced (IL2CPP's API, at the dongle's first
  call): false, no capture (the boxes have no camera; the menu still shows the setting on).

#### Spider-Man Homecoming

Unity 5.5 (Mono `mono.dll`, Direct3D 11, 32-bit), a portrait cabinet: two players, one button
each (the Spider-Sense reflex game). `spider-man-homecoming.windowsloader` points at `Game.exe`.

- **Portrait screen.** `ApplicationManager.Start` sets `Screen.SetResolution(1080, 1920, true)`:
  Unity 5.5 changes the display mode (`ChangeDisplaySettingsA`) to 1080x1920, none of a
  landscape screen's (a black screen from the start on NVIDIA's drivers, native Windows too).
  `WAL_DESKTOP_SIZE: 1080x1920` (`desktop.rs`): a mode change to the desktop's size is done
  without changing anything, `GetDeviceCaps` gives its size, the window is fitted onto the
  screen. Unity reads the screen's size before it loads `xinput1_3.dll`: `payload_loader: true`;
  `-screen-width 1080 -screen-height 1920` (else Unity's size saved in the registry).
- **Kaboom Adrio two-feeder board (`adrio2.rs`).** `KaboomAdrioFxPlusTwoFeeders.dll` (cdecl):
  `InitLib(port 2..19, keyboard, coin, object detected, object not detected, wheel spinner)`.
  The keyboard callback gets the keys held (operator 1, down 2, up 4, select 8), the coin
  callback the two counters' running totals. No game call comes every frame: the callbacks
  come from a payload thread started at `InitLib` (Mono loaded) attached to the game's Mono
  domain. The players' buttons are the keypad's up (P1) and down (P2), which also move in the
  operator menu; coins: P1 on counter 1, P2 on counter 2. Tickets:
  `SetTicketFeederTicketToFeedCount(1, 2)`, `GetTicketFeederCount` fed / empty (a ticket every
  100 ms, never empty), `ResetTicketFeeder`.
- **Older four-feeder library (`adrio.rs`).** The game's `KaboomAdrioFxPlusFourFeeders` (not
  its scene's board) polls `GetReadInputAdrio5` (active low; coins at bit 4 + 2 * door) and
  reads a door's counter on a coin press, adding one: emulated too.
- **Play.** 4 coins a player, the player's button to join, then the button during the
  Spider-Sense. Natives `button coin` (each player), `operator select`.

#### Drakon: Realm Keepers

Sarbakan's Unity 2021.3 game (IL2CPP: `GameAssembly.dll`, Direct3D 11, 64-bit; the dump is the
development build 227996): two turrets on a dragon ride. `drakon-realm-keepers.windowsloader`
points at `Game.exe`. The game's code is compiled: the payload (`drakon.rs`) finds its classes
and methods by name through IL2CPP's embedding API (`payload-common`'s `il2cpp.rs`:
`il2cpp_class_from_name`, `il2cpp_class_get_method_from_name`, a method's code the first field
of its `MethodInfo`), once IL2CPP runs: at the Matrix dongle's first function resolved.

- **DllImports.** Unity 2021's IL2CPP resolves them in `baselib.dll`
  (`Baselib_DynamicLibrary_GetFunction`): its `GetProcAddress` import is hooked too
  (`mono_imports.rs`). The Matrix dongle (`matrix64.dll`) is `matrix.rs`; the save files are
  plain JSON (`AppData/LocalLow/Sarbakan/09038_Adrenaline_Skyride_Turret/savegame`).
- **Serial ports.** The turrets' controllers (`SBK.TurretControllerLib`: yaw / pitch, two
  triggers, LEDs, shaker) and the pneumatic seats talk through `RS_232_DLL.dll` on the ports
  of `HARDWARE\DEVICEMAP\SERIALCOMM`: hidden (`lib.rs`), the game opens none (and
  `RS232_OpenComport` fails). The development build plays without them, in mouse mode. No
  Kaboom board either (the build's `KaboomBase` has no board left).
- **Guns.** `InputsManager.Update` (each player's mouse, every frame) is replaced: the payload
  calls `SendButtonEvent(player, trigger)` and `SendPositionEvent(player, viewport)` for each
  player of `playersData`, the gun's place on the game window from -1 to 1 (y up), as a turret's
  `OnReceiveTurretPosition`; off the screen, the last place. The game draws each turret's
  reticle.
- **Keys.** The cabinet's inputs are keys of the scene's `SBK.InputMapping.KeyboardPressInput`s
  (Unity `KeyCode`s): coin doors `1` `2` (`CoinInput`; Alt with one: its credits cleared),
  the players' buttons `q` `w` (`InactivePlayerState.OnPlayerStartButtonPressed`: join,
  continue; the screen says "press trigger": the trigger presses it too), the operator's keypad `o`
  (operator menu), keypad `1` `2` `3` (up, select, down). `UnityEngine.Input.GetKeyInt`,
  `GetKeyDownInt` and `GetKeyUpInt` are the payload's: the virtual sticks' keys, a press seen
  once a frame (`Time.frameCount`); the game's other keys (development cheats, Escape) never
  down.
- **Menus.** The level choice's turrets (`WindowTurret`) shoot at the turrets' buttons message
  (`EventTurretButtonsState`) or, in the development build, at
  `Input.GetMouseButtonDown(player)`: `GetMouseButton`, `GetMouseButtonDown`, `GetMouseButtonUp`
  are the payload's too, mouse button n player n's trigger.
- **Picture.** GPU-bound on an integrated Radeon 860M at 1920x1080: 10-15 fps at a level's
  start (URP, 4x MSAA, shadows to 800 m; 60 in the menus). The URP asset of the current quality
  (`UniversalRenderPipeline.asset`), checked every second from `InputsManager.Update`:
  `WAL_DRAKON_MSAA` (GUI option, default 1) its `msaaSampleCount`, `WAL_DRAKON_RENDER_SCALE`
  (GUI option, default 0.8) its `renderScale` with `upscalingFilter` FSR. Measured there: 4x
  MSAA at scale 0.8 10-15 fps, at 0.5 46-58; no MSAA 44-60 at scale 1, 52-60 at 0.8. The payload
  logs the frame rate every 10 s (`Time.frameCount`).
- **WiFi.** The operator menu's WiFi tab opens `wlanapi.dll` (`NativeWifi.WlanClient`):
  Wine's `WlanOpenHandle` fails (the development console shown over the menu); the payload's
  has no adapter.
- **Play.** A coin a player (operator setting), the trigger joins, the level chosen by the
  reticle or the timer. The operator menu is played with the guns (target and shoot).
  Natives `trigger start coin` (each player), `operator up down select`.

### 6.3k Sega ALLS APM3 (`crates/payload-apm3`)

APM3 ("ALL.Net P-ras MULTI Version 3") is the ALLS platform for digitally distributed games
(Under Night In-Birth Exe:Late[cl-r]). The game imports `apm_x86.dll`, the client library of the
cabinet's system (`amdaemon`: keychip, ALL.Net, the Type 4 I/O board, Aime reader, credits,
backup), which the dumps do not include. segatools' `apm3hook` (public domain) emulates that
whole stack under the real amdaemon; here the payload replaces the library instead (system
`apm3`, installed as `apm_x86.dll`), like `NxL2Core.dll` for NESiCAxLive 2:

* **Exports.** All 106 (`apm_x86.def`: MSVC stdcall names, `_Input_isOn@4`; the Rust functions
  are `extern "system"`, ld links the decorated names, `--enable-stdcall-fixup`). Every function
  logs its first call. Strings are UTF-16 (the game converts them with code page 932); the
  keychip / board ids are 0x38-byte buffers the game copies.
* **Inputs.** `Input_isOn(id)` / `isOnNow` / `isOffNow` / `isFlipNow`: ids from the library's
  name table: 0 test, 1 service, 2-5 up down left right, 6 start, 7-14 `push01`-`push08` (the
  8-button Vewlix layout, segatools' apm3io: top row 1-4, bottom row 5-8), 15 home (back to the
  system menu: unmapped). Edges are between two `Core_execute` calls (once per frame). One player
  per cabinet: the game's `CPadInput_APM` reads pad 0 only; versus is cabinet to cabinet. Under
  Night: A B C D = push01 push02 push03 push05 (profile: b4 = push05, b5 = push04).
* **Credits.** The `coin` input adds a credit and calls the game's coin hook
  (`Credit_setCoinInHook`); `Sequence_beginPlay` / `continuePlay` pay 1. `Credit_toString` is
  the number only (the game prints `CREDIT(S) %s`, `FREE PLAY` itself). Free play by default (`WAL_APM3_FREEPLAY=0`: coins).
* **Test menu.** The game reads the test switch itself and calls `Core_exitGame(1)`: the payload
  requests a relaunch `exe=TestModeApp.exe` (`WAL_APM3_TEST`, the dump's `gametest.bat`), whose
  `Core_exitGame` relaunches the game. The process is ended 3 s after `Core_exitGame` (the
  system closes it on a cabinet). Settings: the dump's `testmodesavedata.ini`.
* **Network.** `WAL_APM3_ONLINE=1` (Under Night's profile default): `AllnetAuth_isGood` and
  `Aime_isDBAlive` true; otherwise offline (the game's banner: offline, no Aime card, single
  play only). The game embeds SEGA's ABAAS matching client (`am::abaas`, libcurl HTTP + STUN/TURN
  relay, server from `AllnetAuth_getAbaasLinkServerName`): at boot it waits 1800 frames (30 s,
  countdown `0x9bc8f4` set at `0x52edb7`) for the link before the attract mode; without a link
  server (`WAL_APM3_ABAAS_LINK`) the profile's `WAL_APM3_NO_LINK_PATCHES` make it 1 frame (game
  only, never the test program). Network versus needs an ABAAS server: none is public (ARTEMiS
  and minime have no such title, segatools only redirects its DNS); not written yet. Found with
  `WAL_MEMDUMP` dumps every 2 s: a frame counter stopping at 1800 when the attract started.
* **Blade Strangers (APM3)** (`himekaku.exe`, OpenGL, `apm_x86.dll` delay loaded: the payload
  starts at the game's first APM call). What it needs beyond Under Night:
  - the e-money UI window (`emoney.rs`): the boot waits until a top-level window titled
    `emoneyUI` exists (`EnumWindows` + `GetWindowTextW` every 10 ms; the cabinet's
    `emoneyUI.exe`): the payload makes a hidden one (`WAL_APM3_EMONEY_WINDOW=0`: none);
  - the matching group a letter (`ApmSystemSetting_getMatchingGroup`, default `A`,
    `WAL_APM3_MATCHING_GROUP`): the title indexes a picture with `group - 'A'` (0 crashed it:
    animation 0xffbf);
  - the backup (`backup.rs`): `Backup_setupRecords` `{data, size}` pairs (pointer-sized), two
    small records (8 and 3 bytes) the test menu writes (its settings) and the game copies at boot;
    the game imports no save function (the system saves the memory itself). `backup/<index>.bin`
    loaded at setup (status 0; another size than the file's: their common part), status 1
    without a file (the game's defaults: status 0 with memory never written, the game never starts
    a play); a record whose memory changed is written about every 2 s from `Core_execute` and at
    `Core_exitGame`.
  - the test program `gametest.exe` (`WAL_APM3_TEST`; .NET AnyCPU, WPF on Wine Mono): a 64-bit
    process P/Invoking `apm.dll`: the payload's x86_64 build is installed as `apm.dll` too (the
    same exports, undecorated; also the main payload of 64-bit APM3 games).
  - inputs (`0x6a1bf0`): push01-04 bits 0x8-0x40, push05 0x1 | 0x2, push06 0x4 | 0x80000000,
    push07 / 08 0x80 / 0x100, start 0x800; they are read only ~16 s after the boot (the logos).
  - online (`WAL_APM3_ONLINE=1`, the profile's default: Aime cards): without an ABAAS link the
    studio logo scene waits for its connection (the `je` at `0x4f9c24`) and the network state
    (`0x4aa3d0`: 0 with ALL.Net, the Aime DB, the game server's online flag and the link ready;
    1 without the link: the game starts without asking for a card) needs the link (`0x4aa40b`):
    both NOPed by the profile's `WAL_APM3_NO_LINK_PATCHES`. Then START reads the card
    (`LGameMode_aime_cardRead`, "use the Aime card? yes / no") and the game asks the ABAAS game
    server for the player.
  - the ABAAS game server (`gs.rs`, `am::abaas::GsMain`): POSTs to
    `http://<AllnetAuth_getAbaasGsServerName>/api/<api>` (the name a host, port 80 added: the
    payload's `127.0.0.1`, its connect hook moves port 80 to the title server's, which routes
    `/api/`). A body: a 16-byte header, also the IV (`01 01 01 00`, the game id, 8 random
    bytes), then zlib-compressed JSON, AES-256-CBC encrypted with the title key the game gives
    the client (traced from `BCryptGenerateSymmetricKey`, `WAL_APM3_APMS_TRACE=1`). The response
    header: `01 01`, a status (u16 BE, 0 = success), the JSON's CRC32 and length (BE), 4 bytes.
    `server/alive`: `{"control":{"online":1}}` (the online flag, `0x6a3b2e`). `user/load`
    (`{"user":{"user_id":N,"savedata":{"keys":[..]}}}`, keys with `*` / `?` patterns:
    `league*`, `Ch??rank`): the answer must hold `user` (missing: a crash at `0x68d494`, the
    reader at `0x6a3dca`); `{"user":{"user_id":N}}` is a new player; a known one gets its name and
    the requested saved values. `user/save` (the end of a game: `name` and `savedata`, a flat
    object of strings: league, per-character records, play counts): stored as
    `apms/gs-<aime id>.json`. `user/heartbeat` and the rest: `{}`.
  - no network banner (pink "Aime play and national / in-store matching unavailable"; online, the
    access code hint): the profile's `WAL_PATCHES` (`WAL_PATCHES_EXE=himekaku.exe`, not the test
    program) make the banner's switch on the network state (`0x4aa3d0`) jump to the code hiding
    both its texts (`0x49943e`).
* **Aime card** (`aime.rs`). The `card` input (a toggle: on / off the reader) is the card;
  `WAL_APM3_CARD_AUTO=1` (Under Night's profile): always on, the input takes it off. The
  game's `AMU::PlayState` (`0x43ebf0`, states through the byte table `0x43f6f8`): `Aime_start`
  → `Aime_isBusy` true while no card (`Aime_cancel`: START at the "Data Certification" prompt,
  no card) → a card: not busy, `Aime_hasResult`, `Aime_getAccessCode` (`AccessCode`: 10 BCD
  bytes, then the 20 digits as UTF-16, 0x34 bytes), `Aime_getAimeId` → `AppData::startPlay`
  (aime id; -1 = guest, no server). `WAL_APM3_ACCESS_CODE` (default `50000000000000000001`),
  `WAL_APM3_AIME_ID` (default: the code's last 9 digits).
* **Title server** (`apms.rs`, `cts.rs`). The players' data go through SEGA's `libcts`
  (`am::cts::AppData`): HTTP POSTs to `http://<ip>:80/apms-api/<name>` (StartGame, EndGame,
  ContinueGame, UpdateUser, Heartbeat, GetRanking, Get/SetCollection, Alive, CreateAccessCode,
  ConvertCtsId, SetCabinetProperty), `<ip>` from `DnsQuery_A("<game id>.apm.sys-all.net")`
  (game id `SDCM`; `.test-apm.sys-all.net` when `AllnetAuth_isDevelop`). The payload answers that
  name with 127.0.0.1, moves the game's port 80 connections (WS2_32 `connect`, ordinal 4) to its
  server on the launcher's port + 100 (33800 by default; port 80 needs root on the host). The setup step at `0x43e748` tests a flag
  (`+0x2d0`) nothing sets here: `WAL_APM3_ONLINE_PATCHES` NOPs its `je`. Bodies: a 16-byte header
  that is also the AES-128-CBC IV (request `02 01 03 28`, game id, CRC32 of the data, random;
  response `02 01`, u16 status 0 = success, CRC32, data length, any), then the zlib-compressed
  MessagePack data, encrypted (key `8a8df80d…` from `BCryptGenerateSymmetricKey`, logged with
  `WAL_APM3_APMS_TRACE=1`; PKCS#7). Positional arrays: requests `[[keychip, game id, version, 1,
  time], arguments...]`. Answers (decoders: `PlayerData` vtable `0x7531d0` method 2 by request
  type, `GameData` `0x753188`):
  - StartGame `[[aime id, ""], [first slot, 16]]` → `[[aime id, ""], [name, u16, save], [8
    strings, 8 ints]]`; `save` (a MessagePack str holding bytes) is the game's 0x4000-byte block
    (`0x4bbd90` copies it; bytes 4-7 zero: a new player, `0x4bb930`; else checked: `0xaa` magic +
    checksum, `0x4bbca0`); an empty block crashes (`getSlotData` subscript).
  - EndGame / ContinueGame / UpdateUser `[[aime id, ""], [name, u16, save], slots, play logs]`:
    `save` holds only the changed slots (libcts compares the 0x400-byte slots with the block
    StartGame answered), `u16` the first one (none changed: empty, nothing saved). Merged into
    the stored block of `apms/<aime id>.dat` (a launcher data dir of the game folder), returned
    by the next StartGame padded to the requested slots (16: 0x4000). A replaced block lost the
    unchanged last slots: Guilty Gear then reset the player.
  - GetRanking `[kind, [ranking ids], filters]` → `[[[] per id]]` (fewer crashes the attract);
    GetCollection → `[]`; the others: the header alone.
* **ABAAS game server, all games** (`gs.rs`; Blade Strangers above). The title key is learnt at
  run time: the game's `BCryptGenerateSymmetricKey` 256-bit secret (`WAL_APM3_GS_KEY` hex
  instead); a client in its own DLL (Otoshu DX's Unity plugin `abaasgs.dll`,
  `WAL_APM3_GS_MODULE`) gets its `connect` (ordinal 4) and key imports hooked as soon as it is
  loaded (polled every 2 ms). Every answer carries `control.online` (Senxin Aleste throws
  without it): 1 for `server/alive` (the server), 0 elsewhere (the player's: 1 = still playing on
  another cabinet, "the last play did not end normally"). `user/load` for a new player answers
  `"name":""` and an empty `savedata` object when keys were asked (Senxin's reader requires both;
  the games then use their default name), and `user.rankings` (the requested ranking ids) gets the
  player's score, rank and the ranking's total. `user/save`'s `rankings` (`ranking_id`, `score`,
  `sub_score`, `optional_data`) keep each player's best in `apms/gs-ranking-<id>.txt`;
  `ranking/list` (`rankings`: id, count) answers `{"rankings":[{"ranking_id", "total",
  "records":[{"rank", "user_id", "name", "score", "sub_score", "optional_data"}]}]}` (Otoshu's
  `JTest7` / `JTest5` / `JTest6` classes).
* **Exports' `BOOL`s.** The exported functions answer 32-bit 0 / 1 (not a Rust `bool`, which
  only sets `al`): 64-bit C# games P/Invoke them and read the whole `eax` (Otoshu DX).
* **Aime result after cancel.** The last card read stays readable (`Aime_getAimeId`,
  `Aime_getAccessCode`) until the next `Aime_start`: Otoshu DX cancels the reader, then asks
  the id (`g::GetAimeIDAndLoad`; a failure there never loads the player).
* **Senxin Aleste** (`senxin_aleste_apm3.exe -a`, 32-bit Direct3D 9, M2 ShotTriggers): works as
  the generic APM3 game; test mode = the same program with `-t` (`WAL_APM3_TEST` plus
  `WAL_APM3_TEST_ARGS`, the test program recognized by its arguments). Aime cards on the ABAAS
  game server (records, settings, rankings). Japanese only (`config.txt`'s `LANGUAGE` ignored).
* **Otoshu DX** (`otsdx.exe`, Unity 2018.3 IL2CPP, 64-bit: the payload's `apm.dll`, P/Invoked
  by `GameAssembly.dll`). A touch screen game: `WAL_APM3_TOUCH=1` (`touch.rs`) makes player 1's
  gun (the mouse, or the pointer `lx` / `ly`) the screen and its `touch` input (`b1`) the
  touch, posted as the window's left mouse button (Unity's touch screen is its mouse), the real
  mouse and keyboard filtered (`input_filter`, the Unity player's cursor polls). A red dot where it touches (the game shows no cursor): the common crosshair option (`WAL_CROSSHAIR`, on in the profile), drawn over the Direct3D 11 picture (`pointer_d3d11`). Test mode:
  `otsdx.exe -t` (`gl::Start` sets its test flag when the command line has an argument).
  The game also reads the cabinet's lever and three buttons through `Input_isOn` (one poller,
  `0x1804adcc0`, into statics of class `0x180875d40`: lever `+0x15d8`, buttons `+0x15e4`):
  push01 the shot (top left of the 8-button panel), push02 and push05 the slow move; the
  profile maps the pad's left stick and d-pad to the lever, `b1`-`b3` to the buttons, so the
  ship shoots and moves at once (the touch only drags it while touched). The touch pointer is
  the mouse (on the pedals) or the right stick, whichever moved last
  (`WAL_APM3_TOUCH_POINTER=pedals-right-stick`), the touch on `b8`. The rhythm sections (statics
  `+0xddc` 1) judge Unity's `Input.touches` only (`0x1804e1b30`: a touch beginning below y 280
  of 720, within 50 of one of the 11 places at `+0x1358`, 250 + 78 n of 1280), never the
  mouse: `WAL_APM3_WM_TOUCH=1` gives the Unity player a multi-touch screen
  (`wm_touch.rs`: `SM_DIGITIZER`, its `GetProcAddress` of `RegisterTouchWindow` /
  `GetTouchInputInfo` answered) and posts the touches as `WM_TOUCH` too. A touch hits every one
  of the 9 lanes whose span holds it (lane n: x 200 + 78 n to 456 + 78 n of 1280, the lane-hit
  bools at `+0x1380`): three places at the line cover them all, the pad's X / Y or A / B
  (`tap1`-`tap3`, `WAL_APM3_TOUCH_TAPS`, only while `+0xddc` is set:
  `WAL_APM3_TOUCH_TAPS_WHEN`, each its own touch point, held for the long notes). Found
  without a decompiler (Hopper ran out of memory): the IL2CPP metadata (v24.1) types, fields and
  method pointers (`CodeRegistration`'s `methodPointers`, found by its count) read by a script,
  then objdump; `WAL_APM3_TRACE_PINVOKE=1` logs the P/Invoke functions the game resolves,
  `WAL_APM3_PEEK=<module>+<rva>,<offset>...` logs bytes of a pointer chain when they change.
* **More ABAAS game server answers.** The answer of a play's start (`user/load` with
  `control.start_game` 1) carries `seq_id` and `token` strings (a counter: Puyo Puyo e-Sports
  reads `seq_id`, the games send them back; `WAL_APM3_GS_SEQ=0`: none, Nosferatu Lilinor refuses
  the player's data with one, "the play data could not be read"); a
  player answer always has `name` (empty for a new player: Puyo's keyless `start_game` load
  needs it). `data/load` / `data/save` (`free_buckets`: the cabinet's settings, Pengo's
  `conf_*`, Puyo's `rule_*`...) in `apms/gs-data.json`, the requested key patterns answered.
* **Same-program test modes.** A test mode that is the game's own program without arguments
  (Puyo Puyo e-Sports, Koihime Enbu) is started with a marker argument the game ignores
  (`WAL_APM3_TEST_ARGS: "-wal-test"`): the payload recognizes it and `Sequence_isTest` answers
  true there.
* **Kasiori** (Unity, 64-bit, Mono): loads the system library by its path, `X:/lib/apm.dll` (the
  cabinet's system drive; without it the APM3 code is off: no credits). The profile installs the
  payload there too (`payload_install: [apm.dll, X/lib/apm.dll]`) and maps X: to that run
  directory folder (`run_drives`, a launcher key: drive letters to run directory folders, with
  the payloads). Test mode `TestMode`.
* **Nosferatu Lilinor** (Unity, 64-bit; test `-test`), **Milkchan** (32-bit, `gametest.exe` .NET
  test program), **Koihime Enbu RyoRaiRai Version 3** (32-bit, `abaasgs.dll` beside the game):
  the generic APM3 game. **Puyo Puyo e-Sports** (64-bit): a new player accepts the terms (the
  dialog's default is "no"); its built-in link (abaaslink ee20f2d) is never set up: the profile's
  `WAL_APM3_NO_LINK_PATCHES` make the icon green and skip the versus box's link tests once the
  Aime server answers. **Pengo! Online** (64-bit, `pen5_test.exe` test program): its menus
  are touched (`WAL_APM3_TOUCH=1`, native game: the posted mouse messages; `b1` both push01 and
  the touch). Its link client is built in (abaaslink 0f03646): without a link server its "link ready" flag
  (`0x1402d0c6c`) stays 0 and the status (the "Aime / versus unavailable" banner, the network
  icon) counts it; the profile's `WAL_APM3_NO_LINK_PATCHES` make the flag's five reads of the
  status code answer 1 (ALL.Net and the Aime server decide); the red touch dot on (Direct3D 11). **Goonya Fighter** (Unity, 64-bit): the game in `game\`, its test program in
  `gametest\` (`WAL_APM3_TEST: ..\gametest\gametest.exe`, the payload in both folders by
  `payload_install`); a Unity game's main thread ends before its process: with a relaunch asked
  the launcher ends the process and relaunches (no crash stop).
* **The link DLL** (`link.rs`): games with the ABAAS link client in `abaaslink.dll` (Kasiori,
  Goonya Fighter, Koihime Enbu) show "in-store matching unavailable" and a network icon not
  green without a link server; `WAL_APM3_LINK_READY` (default on, unless `WAL_APM3_ABAAS_LINK`)
  patches its `linkIsAvailable` / `linkIsChecked` exports to answer 1 once it is loaded (x86:
  `_name@4`, stdcall): no warning, the games still play against the CPU.
* **Dengeki Bunko: Fighting Climax (APM3)** (`DengekiFCI_APM3.exe`, 32-bit Direct3D 9; id
  `dengeki-bunko-fighting-climax-apm3`, the RingEdge version has the plain one): `gametest.exe`
  (.NET) test program. Its network state (`0x4642d0`) is online only with the built-in link
  ready: the profile's `WAL_APM3_ONLINE_PATCHES` make it online (its early exit's default and
  its result). It reads `Aime_getConfirm` after the card: the payload answers AimeDB (2; NoneDB,
  0, was "the Aime card could not be read"). No player data server (the card's player is
  "NO NAME"); a new card agrees to the Aime terms (up for YES, START).
* **Rolling Gunner** (`game01.exe`, 32-bit SDL2, Senxin Aleste's engine): test mode `-t`; its
  sounds read from `C:\SDGW\sound` (the dump's `game.bat` copies `resource\sound` there): the
  profile's `c_folders` link it. Its music (`C:SDGW/sound/music/%s.ogg`, no backslash) is
  drive-relative: C:'s current directory, `C:\` on the cabinet (`game.bat` starts it from W:),
  the run directory under Wine (no music, silent intro): `C:\wal\apm3\rolling-gunner\SDGW\sound`
  is linked too. Full screen with `-f` (the dump's `fullscreen.bat`; windowed
  without), the test mode too (`-t -f`). The Aime prompt's default is "don't use" (left then
  button 1).
* **Cotton Rock 'n' Roll** (`game.exe`, 32-bit OpenGL, game id SDEM; the ABAAS game server
  client built in): no patch. Test program `gametest.exe` (.NET WPF, 32-bit). The Aime prompt's
  default is neither button (left then button 1 plays with the card); button 1 held on the title
  shows the card's access code.
* **Dead or Alive 6** (`App\muscle_apm3.exe`, 64-bit Direct3D 11, game id SDFM; the ABAAS game
  server and link clients built in; test program `gametest.exe`, .NET WPF). The game reads the
  switches as an Xbox pad's bits (0x140120140) and maps those to its actions by a pad config
  (default at 0x1418c6d00: X Hold, Y Punch, B Kick, LT Special, A H+P, LB P+K, RT H+K, RB
  H+P+K); the profile's `native_map` puts H P K S on b1-b4, the shortcuts on b5-b8. The card
  player is saved only when `user/load` answers `control.online` 1 (`WAL_APM3_GS_ONLINE`, as
  parsed at 0x1401402e3): with 0 the game sends no `user/heartbeat` and no `user/save`. Without a
  link server the network state (0x141731b50: 4 no ALL.Net, 1-2 no Aime / game server, 3 no
  link, 0 all up) is 3: a "network play unavailable" banner and a grey icon;
  `WAL_APM3_NO_LINK_PATCHES` turn that 3 into 0, the default mode becomes in-store versus, the
  CPU fights the player while the game waits for a challenger.
* **Umihara Kawase Fresh! for AC** (`App\umifresh.exe`, 32-bit OpenGL, game id SDGU, the
  profile's `WAL_APM3_GAME_ID`; the ABAAS game server client built in): no patch. Test program
  `gametest.exe` (.NET WPF). The dump's own `apm_x86.dll` (with `apm3_config.exe`,
  `apm3_input.bin`) is replaced by the payload. On the stage list START opens the controls
  settings, button 1 decides. Jump (push05, b5 by default: Z) on b1 (left Ctrl, pad A), b1's
  push01 on b5 (the profile's `native_map`, user's choice).
* **Tapping Skill Test** (`GL_pc.exe`: the dump is the FJ11 update `SDFJ_FJ11_..._1_FJ10`
  flattened, the FJ10 dump's `GS3.PAR` plus `GS3_V10100.PAR`; 64-bit Direct3D 11, game id SDFJ). A touch screen game
  (tap, swipe, pinch): its window procedure takes `WM_POINTER*` (`GetPointerInfo`) and the plain
  mouse messages alike (`WAL_APM3_TOUCH`), and the mouse wheel as the two finger pinch
  (`WM_MOUSEWHEEL` at the cursor: the `pinch_in` / `pinch_out` natives post wheel notches,
  `input_filter::post_wheel`, its mark in `wParam`'s low word, the high word being the delta;
  the launcher's mouse wheel sources `wheel_up` / `wheel_down`, a notch held 64 ms, on them).
  The game zooms the word under the cursor by 15% a notch (its box hit-tested, 0x14015b7e0).
  Some rounds zoom by a real two finger pinch only: `WAL_APM3_POINTER_PINCH=1` (the profile's)
  makes `pinch_in` / `pinch_out` two touch screen fingers instead (`WM_POINTERDOWN` / `UPDATE` /
  `UP` of pointers 2 and 3, 3% to 25% of the picture's height either side of the touch point,
  closing or opening in 240 ms, again while held; the mouse is pointer 1), the game's
  `GetPointerInfo` answered for them (`PT_TOUCH`): its window procedure queues each pointer's
  down / move / up with its id (0x1401a8160 / 0x1401a8220 / 0x1401a81c0).
  The game and its test program `GL_pc_test.exe` never call the switch API: they read the I/O
  board as winmm joystick 0 (`joyGetPosEx` buttons, `WAL_APM3_JOYSTICK=1`, `joystick.rs`: the
  IO4's two button words, test bit 9, service 6, home 28, start 7, up 5 down 4 left 3 right 2,
  push01..08 bits 1, 0, 15..10; segatools' `apm3hook/io4.c`). No ABAAS link: the network status
  functions' reads of the link-ready flags patched (`WAL_APM3_NO_LINK_PATCHES`, no "Aime /
  versus unavailable" banner).
* **Virtua Fighter 3tb Online** (`App\runtime\media\arashi.exe`, 64-bit Direct3D 11, game id
  SDJQ from the dump's `app.json`; the Model 3 game runs in `pre3\pre3-pxd-w64-Retail.dll`): no
  patch. Test mode = the same program (`gametest.bat`): `-wal-test`. The ABAAS game server holds
  the player (`misc_*`, `chara*` keys); a new card agrees to the play terms (default "no": left
  then button 1). Buttons push01-04 = Guard, Punch, Kick, Escape. National / in-store versus
  greyed (no link server): "one player" mode plays the CPU. The network icon (`0x141257470`, its
  state: 1 without ALL.Net, 2 = yellow "!" unless the Aime server, the cabinet flag (`+0xa8`) and
  the link (system object slot `0x2e0`, the link's `+0x1c99`) all answer, 3 = green): the
  profile's `WAL_APM3_NO_LINK_PATCHES` make only the icon's link test answer 1; patching slot
  `0x2e0` itself also enabled the versus menus (a national match waiting for a server). Found by
  a crash probe on the `AllnetAuth_isGood` thunk (`0x1412641a0`): its caller is the icon code.
* **Virtua Fighter eSports** (`eve.exe`, 64-bit Direct3D 11): RGG's Dragon Engine front end (menus,
  Aime screens, fights' presentation) around the VF5 Final Showdown core it loads from `vf5fs\`
  (`vf5fs-pxd-w64-Retail_APM3.dll` + `vf5fs_data.par`). eve.exe itself has no network code: the
  ABAAS game server client is in that core DLL (`WAL_APM3_GS_MODULE`), without it Aime play is
  greyed. A new card agrees to the play terms (default "no": left then button 1). The core draws
  its entry / Aime menus only through a host callback (frame context object `+0x1fe10`, size
  `0x20270`) that eve.exe fills; `vf5fs\vfes.exe`, the core's own loader, leaves it null, so run
  alone it shows the attract and the test menu but a black screen after START. Test mode = that
  loader (`gametest.bat`: `pushd ...\vf5fs`, `vfes.exe`): `-wal-test`, run from `vf5fs\`
  (`WAL_APM3_TEST_CWD`, the launcher's relaunch `exe=<file> cwd=<dir>`; from the game folder it
  boots eve's content instead), our `apm.dll` installed there too. National / in-store / password
  versus unavailable (no link server). The network icon: the core builds a status word for eve.exe
  each frame (`0x180219180`: 1 ALL.Net, 2 Aime server, 4 the link object's alive flag, 8 its
  connection); `WAL_APM3_NO_LINK_PATCHES` (`<module>!` patches of the core DLL) set the link bits:
  green icon, no "versus unavailable" banner, a MATCHING SELECT screen whose versus modes stay
  greyed ("play alone"). Found with `WAL_APM3_TRACE_CALLERS=1` (each new caller of a system
  function logged, `module+offset`): the callers of `AllnetAuth_isGood` / `Aime_isDBAlive`.
* **Guilty Gear Xrd REV 2 (APM3)** (`Binaries\Win32\GuiltyGearXrd.exe`, 32-bit Unreal Engine 3,
  Direct3D 9): the dump's `game.bat` arguments (`-FULLSCREEN -ResX=1920 -ResY=1080 -APM3 ...`);
  test mode = the same program with `-TESTMODE` (`gametest.bat`). Its ABAAS link client is built
  in: without a link server it retried and then ended the online mode ("communication error"), so
  `WAL_APM3_NO_LINK_PATCHES` do not start it (`0x1412736`) and make the boot's "checking the
  connection with the server" wait (3600 frames, `0x12fcfdc`) 1 frame; `WAL_APM3_ONLINE_PATCHES`
  make the network state (`0x140eac0`) and the link's "alive" (`0x1493820`) online. It resolves the
  title server with `gethostbyname` (WS2_32 ordinal 52, `sdcp.apm.sys-all.net`): `apms.rs` hooks it
  as `DnsQuery_A`. It asks 32 save slots (`StartGame`'s `[0, 32]`): with Under Night's 16 KB block
  its end of play compared the slots past it ("invalid vector<T> subscript", "user data
  send/receive failed (-1)", no `EndGame`): the block is now the requested slots x 0x400 bytes.
  `WAL_CRASH_REPORTS` (payload-common, default 8) raises the exception reports a run logs (this
  game's boot uses the 8).
* **Guilty Gear -Strive-** (`WindowsNoEditor\RED\Binaries\Win64\GGST-Win64-Shipping.exe`, 64-bit
  Unreal Engine 4, Direct3D 11; the PDB in the dump gives every symbol and struct): `apm.dll`
  next to the exe (`payload_install`), the dump's `game.bat` argument; test mode = the same
  program with `-testmode`. `-language=` takes the exe's names (`JPN`, `INT`, `FRA`...; anything
  else, the dump's `ja` included, is Japanese): `INT` shows the arcade menus' raw text keys
  (`*Title_PressButton_AC*`), only the EULA has English text, so Japanese stays. No ABAAS server:
  `isABaaSLinkAvailable_apm3` answers true (no "matching unavailable" notice; the link client
  itself must still start, else the game reports Aime unusable), the client's server name
  (`sdem.test-abs-link.sys-all.net`, a real host) is patched to loopback. LOCAL then plays alone
  against a still P2; no network versus. Selecting a character yourself matters: a character
  select that times out plays the fights by itself.
  - The player's data is not on SEGA's title server: Arc System Works' own `TLGameServerAPI`
    (`tl.rs`): WinINet POSTs of `data=<hex MessagePack>` to
    `https://arcade-ggst-game.guiltygear.com/api/<name>`, the URL patched to
    `http://127.0.0.1/api/` (`WAL_APM3_ONLINE_PATCHES`). WinINet is not the game's `connect`
    import: `apms.rs` hooks `InternetConnectW` to move port 80 to the title server, which routes
    a `data=` body to `tl.rs`. Request `[[user id, session, language, version, platform], param]`,
    response `[[session, result, date, appVer, dataVer, serverVer], param]`, positional; shorter
    arrays are accepted, so `[0]` answers news, rankings, items, VIP and results.
  - `user/login` (the Aime id; `WAL_APM3_PLAYER_NAME`, default `PLAYER`); `statistics/ac_get` /
    `ac_set`: JSON text per data type, character and matching value,
    `apms/tl-<user id>-<type>-<chara>-<value>.bin`; `tus/read` / `tus/write`: the compressed save
    (`0xd3b58` bytes unpacked), `apms/tl-<user id>-tus-<slot>.bin` (`apms` next to the exe, the
    program's folder). A known player without a save must get `tus/read` status 1: status 0
    without data is a fatal `BulkData compressed header read error. This package may be corrupt!`
    (`uei::archive::Decompress`, from `UpdateState_SaveDataWait`), which looks like a damaged pak
    and is not. The saves go at game over ("uploading data", about 2 s), the data is read back
    after the Aime prompt ("communicating with the server", about 15 s, one request at a time).
* **Shanghai IV Ryuumon Hiyaku** (Unity, 64-bit, Mono): as Kasiori (`X:/lib/apm.dll` by its path,
  `run_drives`; test mode `TestMode`; `-popupwindow`). Its `apmgamepad.dll` (the cabinet's gamepad
  library, DirectInput / XInput) is never called by the game. The Aime prompt's default is "play
  without linking" (left then button 1 for the card).
* **BlazBlue: Cross Tag Battle** (`Game.exe`, 32-bit Direct3D 9, Arc System Works' AALib; test
  mode `Game.exe -t`, the dump's `gametest.bat`). Its boot wrote `<app root>bblog<date>.dat` into
  a 40-byte stack buffer: the run directory's long path (`C:\wal\apm3\...`) overran it (a
  `__report_gsfailure` fast fail, exit `c0000409`, found by making its `int 0x29` an access
  violation for the crash reporter). The cabinet's root is `W:\` (`cd /d W:\` in `game.bat`):
  `WAL_APM3_APP_ROOT` (payload: `System_getAppRootPath`'s answer) and `run_drives: {w: .}` (`.`,
  the run directory itself). Its network state (`0x485d52`) is "unavailable" (banner
  `NESYS_INFO_NoUseOnlineBattle`) unless the built-in link (abaaslink ee20f2d) is set up and alive:
  the profile's `WAL_APM3_ONLINE_PATCHES` skip that test.
  - The player's data is on Arc System Works' own server (`bb.rs`), WinINet (`InternetConnectA`:
    `apms.rs` moves port 80 of 127.0.0.1 to the title server, which routes `/api/v1/`), the base
    `https://api.bbtag.blazblue.jp/api/v1` patched to `http://127.0.0.1/api/v1`. After a card:
    `GET /prod/150/config.json` (`base_url`), `/IsUserCreated` (`result`, a JSON bool),
    `/session` (`sid`, sent back as `X-SID`), `/GetUserId` (`user_id`), `/GetUserData`: the
    player's 0x314c-byte block read raw (magic `0xfc`, byte sum at +1, word sum at +2 of the bytes
    from +4; anything else is a new player: zeros, the last player's block still in the buffer);
    `/SetMyData` (octet-stream) stores it in `apms/bb-<card>.bin`; `/LogEvent` / `/EndPlay`:
    `{}`. The block's lock: `+0x32c` > 0 less than 900 s after the play time at `+0x324` is "this
    Aime is in use on another cabinet" (`0x5f3fd7`), set at the play's start and 0 at its end: a
    play ended by closing the game locked the card for 15 minutes, so `/GetUserData` answers the
    block unlocked (checksums updated).
  - Play: the card's player (left for YES, button A) then buys points with credits (100 points =
    1 credit; free play gives the credit; a card or not); a national "winner stays" room (50
    points) is a 300 s practice while waiting for a challenger: no network versus (no ABAAS
    server), the play ends when the points run out. Its opponent's state (START's SPARRING SETUP
    menu, `SPA_EnemyStatus`: 0 DUMMY, standing still, 1 Lv.1, 2 Lv.2; the player's `+0x680`) is
    set to DUMMY when a room starts (`0x5f6b94`, every room): the profile makes it 1, a CPU. English: only 144
    of the 664 arcade texts are in `localizeAC/eng_idlist.txt`, Japanese stays.

### 6.3l Sega ALLS with amdaemon (`crates/payload-alls`)

System `alls`: the ALLS games that run beside the cabinet's own `amdaemon.exe` (keychip,
ALL.Net, the "Type 4" USB I/O board, credits) instead of linking APM3 (§6.3k). First game:
Mario & Sonic at the Tokyo 2020 Olympic Games Arcade (SDFV, 64-bit, portrait). segatools
(public domain, `games/tokyohook` + `common/platform`, `common/board`) was the reference.

- Launch: the profile's `background` list starts `amdaemon.exe -c <config files>` (game.bat's
  list plus the profile's `config_wal.json`: video setup off, DHCP), `background_wait_ms`
  later the game; both through `wal-loader64` with `wal_alls.dll` (`payload_loader: true`).
  The game appends to amdaemon's payload log (`WAL_LOG_APPEND`).
- amdaemon (`daemon.rs`): `HKLM\SYSTEM\SEGA\SystemProperty` values written at start
  (`registry.rs`: keychip ids, region, subnet; mounts E: AMFS, Y: app data; `amVideo\name` =
  the payload, which exports `amDllVideo*`); `\??\FddDriver` keychip ioctls (play counters,
  trace log, billing CA/public key: segatools' dummy PKI in `pki.rs`); `\\.\sghwmonitor`,
  `sghwreset`; the IO4 HID board (`io4.rs`: SetupDi/HidD hooks, overlapped 64-byte input reports
  completed by a thread); `sysfile.rs` sets the DIP switches and free play in `E:\sysfile.dat`.
  A new install has no `E:\sysfile.dat`: the amdaemon start that writes it sets up no Aime
  reader. As a cabinet restarting after its first initialization, the payload first runs
  amdaemon once more (its own command line through `wal-loader`, `wal-loader64.exe` beside a
  32-bit game, `WAL_ALLS_PRERUN=1`: that run ends itself 2 s after the file is whole, 2-3 s),
  then goes on with the file there (an empty file, zeros under their sums, was ERROR 0032).
- Network (`netenv.rs`): one adapter at .205 of the keychip's subnet, router/DNS at .1, pings
  answered; DNS: `tenporouter.loc`, `bbrouter.loc` and the ALL.Net hosts resolve to the router,
  `mobirouter.loc` / `dslrouter.loc` do not (else the DNS check waits over a minute; a
  loopback address is refused as ALL.Net's). Connections to port 80 of the router go to the
  payload's server (`allnet.rs`, 127.0.0.1:`WAL_PORT`+102: PowerOn / DownloadOrder, DFI = zlib +
  base64, ARTEMiS formats). PowerOn is refused by default (offline); `WAL_ALLS_ALLNET=1`
  accepts it (no title server: the game's ABAAS GS `/api/...` is not emulated yet).
- Clock (`clock.rs`, both programs): Japan's time zone, clock setting refused quietly.
- Keychip billing type 1 (`nearfull` high word; type 0 gives error 8113 "MODE"). Offline the
  RTC is never synced with ALL.Net and billing stops the game with error 8114 "ALL.Net System
  error (RTC)": the profile patches amRtc's sync test (`WAL_ALLS_DAEMON_PATCHES`
  `0x28f100:B801000000C3`). Found with crash probes (`8B0C2500000000`) on the sites setting
  error 0x1fb2 / 0x1fb1.
- The game (`app.exe`): `-windowed` (its full screen draws the portrait picture for the real
  screen's size, off center), a 1080x1920 desktop fitted on the screen with the dump's
  `Bezel.png`; its window a borderless popup, not managed by the window manager (GNOME placed
  it below its top bar: a black band on top, the picture cut at the bottom). Wine's X11 driver
  read the `Managed` option before the payload set it (app.exe's DLLs start it before its entry
  point): `wal-loader` now sets it for the game's executable before starting it
  (`WAL_DESKTOP_UNMANAGED=1`); real keyboard/pads filtered; the LED board 837-15093-04 on COM1 (`led.rs`). The
  power-on test screens are laid out for 1920 wide: clipped on the left in portrait (the
  game's own layout).
- Controls (tokyo board): b1/left blue, b2/up/start yellow, b3/right red, b4/b5 the left/right
  foot (run: alternate), b6 jump (every jump beam, both feet off); test = test menu, service =
  its cursor.
- Debug: amdaemon's error numbers are in `am_resources/error.english.dll`; a landscape
  `WAL_DESKTOP_SIZE: 1920x1080` layer shows the power-on test screens whole.
- House of the Dead: Scarlet Dawn (SDET, UE 4.18, `WAL_ALLS_BOARD: hotd`): an older (2018)
  amdaemon. Its dump has no ICF: `icf.rs` writes `E:\ICF1`/`ICF2` (system + game entries;
  AES-128-CBC, key/IV built by amdaemon from three obfuscated tables at 0x140268d80; header
  CRC-32 of the bytes after it, then the XOR of the entries' CRC-32s), else the game id stays
  unset ("Game ID is invalid", "Disconnect dongle"). Platform `ACA1` (ACA0, model 0: the dongle
  is refused). `config_wal.json` sets only the video off (this amdaemon requires
  `network.property.save` with a network section).
  - I/O board: per player start (bit 7), the gun's front (4) and side (1) buttons.
  - Gun sensor board on COM1 (`gunsensor.rs`): one byte `08` per frame, answered with both
    guns' 10-bit x/y (y from the bottom), triggers and off-screen flags, the complement of the
    sum; `04` reset, `S P2\r\n` / `S Fn\r\n` settings answered `75 8A`. The LED controller
    (COM22) is absent. The aim's update (0x1401ded89) is hooked: identity calibrations for
    both guns (the factory's targets are inset from the edges) and the screen size: the menus'
    canvas (1920 wide) or the 3D view's in game (DemulShooter's method).
  - Graphics (`hotd.rs`, `unreal_ini.rs`): `[SystemSettings]` console variables in the game's
    `Saved\Config\WindowsNoEditor\Engine.ini` (render scale, sharpening, shadows, AA, AO,
    SSR, motion blur, DoF, bloom; `WAL_HOTD_EXCLUSIVE=1`: exclusive full screen at
    `WAL_RESOLUTION`, Wine's FSR). Radeon 860M, 1920x1080 in game: 13 fps with every effect,
    shadows off 26, everything off 43.
  - Gore (`gore.rs`, `WAL_HOTD_GORE`, default on): Michel Denizob's gore restoration (MIT,
    github.com/MichelDenizob/hotdsd_gorepatch) ported: the 5 edited assets (3 `bGoreFlag`
    flips, `BP_EnemyNormal`'s burned body bound, visible, hidden at death) rebuilt at the
    game's start from the untouched pak into `Content\Paks\Hodzero-WindowsNoEditor_Gore_P.pak`
    (stored entries, the base pak's mount point; `_P`: read before the base pak), removed when
    the option is off. The assets' SHA-1s match the original tool's; Unreal registers the pak
    at the first gameplay load.
  - `--headless` runs: the background amdaemon.exe is not inside gamescope (it opens the
    desktop's display); a Wine call crossing the two displays (ClipCursor's grab, a display
    mode change) ends the game with an X BadWindow error (one display outside headless runs).
    The launcher now starts the `background` programs inside the game's headless gamescope
    (a shell starts them, waits `background_wait_ms`, then runs the game).
- Sega World Drivers Championship (SDDS, UE 4.17, `WAL_ALLS_BOARD: swdc`, amdaemon Nov 2018):
  StartApp.bat's main cabinet (`config_LanServer.json`, `-launch=Cabinet`), no ICF in the dump
  (`icf.rs`). segatools' `swdchook`/`board/ffb.c` (GPL-3, read for the protocols only) helped.
  - amdaemon: `config_wal.json` sets the video off, the e-money terminal off and the Aime
    firmware's path from the game's folder (amdaemon runs from `Binaries\Win64`, not
    `App\Todoroki`: else error 6506 "firmware update failed"). The Aime reader (837-15396) on
    COM3 (`aime.rs`, `WAL_ALLS_AIME_PORT`): namcoes3's `sgreader.rs` moved to payload-common;
    player 1's `card` touches it for 3 s. Error 8114 (RTC): `amRtcIsServerSync` at 0x271a70
    patched (`mov eax,1; ret`).
  - I/O board: wheel adc 0, gas 1, brake 2; player 1 word: up 5, down 4, left 3, right 2,
    start 7, view change 1; player 2 word: the wheel's blue 15, green 14, red 13, yellow 12,
    paddles left 1 / right 0 (amdaemon's `config.json`). The game does not read those: on the
    cabinet the wheel's buttons and paddles are on the indicator board (838-15415, USB), which
    the game reads as XInput pad 0 (`XINPUT1_3.dll` by ordinal, #2 / #3): `swdcpad.rs` answers
    it, as segatools' `zinput.c` (paddles LB / RB, blue X, green A, red B, yellow Y; the test
    menu's input test showed none of them before).
  - The game's boards: COM1 the force feedback board (Sega's servo board, payload-common
    `servoboard.rs`, §4.2: the game sets the short answers, `FA 00 1F`, then the damper
    `86 05 05`), COM2 the 15093 LED board (`led.rs`), COM20
    the dashboard (`dashboard.rs`, the `BP_DashBoard` Blueprint through Unreal's SerialPort
    plugin, first of COM20-29: `pr\r\n` answered `ps` + ten `0` flags, else error 3003
    "indicator LED board").
  - Main cabinet: the game reads `Y:\SDDS\LanServer.dat` too (the payload creates it; else it
    waits for a main cabinet). Its `MainDetector` broadcasts to 192.168.149.255:40257 and must
    hear itself, else the game reports 8404 "LAN install server not found" (the
    `BP_InitializeTestController` Blueprint's, not amdaemon's; a "reset in test mode" error
    amdaemon keeps): `udp.rs` sends the subnet's datagrams to lo (broadcast 127.255.255.255),
    received ones come from the adapter's address.
  - Offline: the attract shows the offline banner; guest play (Aime prompt: START, then left +
    START on "Yes"), team, round, race. Debug: amdaemon's ALL.Net library prints its log on
    stderr with its level globals set (`WAL_ALLS_DAEMON_PATCHES` `0x8a2480:05000000,
    0x8a2490:FFFFFFFF`).
  - Online (default, `WAL_ALLS_ALLNET=1`): ALL.Net accepted, its `uri` the game server's bare
    host name (`WAL_ALLS_TITLE_URI`: the game posts to `http://<uri>:80/api/...`); `aimedb.rs`
    answers amdaemon's AimeDB (TCP 22345, AES-128-ECB `Copyright(C)SEGA`, ARTEMiS formats; the
    Aime id 1000000000 + the access code's last 9 digits: a user id under 9 characters ends the
    play); `gs.rs` runs the game's ABAAS game server in its process (payload-common
    `abaas_gs.rs`, shared with apm3; title key from `BCryptGenerateSymmetricKey`; players in
    `Y:\gs\gs-<aime id>.json`, saves merged: the game's two end-of-play saves). The title data
    its servers held (`free_buckets`, `title_data` in `gs.rs`): JSON strings holding JSON,
    numbers as strings, lists plain (the game turns `[` `]` into Unreal text lists), learnt from
    the game's `UpdatePropertyFromJson` messages: `season_setting` (`NetSeasonSettingData`;
    without it the power-on test crashes), `season_recommend_setting` (`update_time`: the time
    sale period in minutes, a division by zero at the top menu without it), `event_setting1`
    (event base) / `2` (event dates) / `5` (point rules), the penalty limits. Profile patches:
    the main cabinet's LAN announcement every second instead of 30 s (0x43bebc), the matching
    server's connection test reported good (0x303190: `tdrserver.exe` is not in the dumps).
    Verified: power-on test all GOOD, card registration (name entry), a race, the save, the
    returning player's licence.
  - Automatic card (default, `WAL_ALLS_AUTO_CARD=1`, `aime.rs`): after START, sgreader puts the
    card on the reader at amdaemon's polls until it is read (amdaemon polls only while the game
    asks for a card), not again for 3 minutes; START on the attract goes straight to the
    licence.
  - English (`english.rs`, `WAL_SWDC_ENGLISH`, default on): the community "SWDC ENGLISH v2.1"
    release folder copied into the game's folder (any name, found by its `manifest.json`):
    applied at start like its installer (originals checked by SHA-256, moved to
    `Content\WAL-English-backup`, the 26 files copied: `Todoroki-English_P.pak`, voice banks,
    the movie), put back when off.
- Initial D THE ARCADE Season 3 (SDGT 2.30, UE 4.24, `WAL_ALLS_BOARD: idac`, amdaemon 2023):
  the dump's `App\DAC` exe, amdaemon and `IndRun.dll` are the decrypted ones (`*.original` and
  the top `DAC\` folder: still encrypted, `.text` 0x1000 bytes). segatools' `idachook` and
  `platform` (public domain, TeamTofuShop / Dniel97 forks) were the reference; a working
  install's game log (another loader, NVIDIA) was the comparison.
  - Black attract = the cabinets' nightly maintenance hours, Japan 02:00-07:00 (every test ran
    in them, the payload's clock being Japan's): the game holds its logo sequence for the reboot.
    `WAL_ALLS_TIMEWARP=1` (`clock.rs`, segatools' `timewarp`): each day's 24 hours shown as
    Japan's 07:00 to 23:00 (CHUNITHM PLUS closes before midnight: "本日のプレイ受付は終了しました"),
    the hours never reached; ALL.Net's and the game server's times from the same warped clock
    (`clock::unix_now`), else the game's auto reboot check fires at the attract.
  - Cabinet: DIP 0x07 (main, SWDC cabinet: Aime 837-15396 on COM3, single seat), the single
    seat's address 192.168.158.5 with its router .254 (`WAL_ALLS_HOST`, `WAL_ALLS_ROUTER`, the
    game's own iphlpapi too: `WAL_ALLS_GAME_ADAPTER`), platform ACA4 named "ALLS UX"
    (`WAL_ALLS_PLATFORM_NAME`). Error 3002 "Single Seat Setting Failed" (BP_BootCheck: a single
    seat not the LAN server): `UXeLanWrap::FIsCabinetSever` patched true (0x71bcc0). 8114 (RTC):
    `amRtcIsServerSync` 0x288350. amdaemon reaches ALL.Net through ws2's `connect` imported by
    name (`allnet.rs` hooks it by name too); system reboot (`ExitWindowsEx`) blocked, optical
    drives hidden (`QueryDosDeviceW`).
  - The game (`indrun.rs`, segatools' `indrun.c`, in the exe and `IndRun.dll` when loaded): no
    process list, computer `ACAE01A99999999`, user `AppUser`, Windows 10 1809, no mouse buttons,
    current directory `X`. Boards: COM1 the force feedback board (the servo board, `servoboard.rs`), COM2 the
    837-15070 LED board (`led.rs`: ack on/off, board info `15070-04`, EEPROM in
    `Y:\idac\led15070.eeprom`; unanswered, the game polled it and GNOME showed "not
    responding"). I/O: SWDC's wheel and pedals, the 6-speed H shifter's gate on player 2's word
    (b6/b7 sequential, kp1-kp6 an H shifter's positions; on the keyboard the numpad's 1-6, keys 1
    and 5 kept for start and coin). Option data `C:\Mount\Option` (profile `c_folders`). No
    `-UserDir` on the command line: the game then posts to `/Get`. A borderless 16:9 window
    centered on the screen (`WAL_WINDOW_SIZE: picture`): on a 16:10 screen the interface's right
    side (the start prompt) was cut.
  - Game server (`idac.rs` + `idac/`: ARTEMiS Dniel97 `titles/idac` season 2/3 and
    Bayshore_sdgt_legacy reimplemented): ALL.Net's host field is the server URL
    (`WAL_ALLS_TITLE_HOST`, as ARTEMiS answers), JSON POSTs to `<host>initiald/<Category>/<Endpoint>`
    (requests without the URL's folders routed by their endpoint name); players in
    `Y:\idac\<aime id>.json`. ALL.Net accounting off (`config_wal.json`: a fresh cabinet's
    attract showed "It's being processed now", the `Reporting` message, and refused START: no
    billing server on 8443). Alive/Get's `force_reboot_time` a day ago (a later one reboots the
    game). Automatic card 3 s after start or the gas pedal (the game starts on either;
    `WAL_ALLS_AUTO_CARD_DELAY_MS`: a card read on the attract is dropped). Verified headless: new card (terms, registration, name, car), returning
    card ("play with this data"), Story race, result saved (story, mileage, cash), continue.
- Initial D THE ARCADE Season 5 (SDGT 3.10, season 3's update): season 3's profile, the same
  amdaemon (its RTC patch), the same game server. The dump's exe and `IndRun.dll` are decrypted
  memory dumps (Scylla's `.SCY` import section; `.data` and code clean).
  - Not needed any more: the `FIsCabinetSever` patch (the single seat is the LAN server by
    itself, "S" beside the network icon; error 3002 does not appear).
  - The first race crashed ("Fatal error!", an access violation in `IndRun.dll`, the race
    engine) and, past that, the player's car drove itself (steering ignored, the pedals barely
    felt; the input test was fine). The race settings the game hands IndRun carry 3 check values
    (+0x22c/+0x230/+0x234, copied to IndRun's +0x4bc/+0x4c0/+0x4c4): the constants
    0xf5fcfbfa / 0x79 / 0x59 when a flag of the race's manager is set (+0x81, read by
    0x37fa60), else values from a data object, unset here (-1, 0xff, 0x30). IndRun flags the
    player's car with wrong ones (driven by IndRun) and its race start state (2 -> 3) falls back
    each frame: the cars added again into a 4-entry list counted on (8), the next step read
    garbage pointers. Patch: both flag tests at 0x6e23af / 0x6e241d made true (mov al,1).
    Found by a caller-logging hook on IndRun's race start, then a DR0 watchpoint on the field
    (written by IndRun's settings copy at +0x65fe8), back to the game's writer.
  - `IndRun.dll`'s date limit: it compares the local date, packed as
    `(year-2022)<<16 | (month+4)<<8 | day+5`, to 0x4091f (2026-06-26, a year after its
    build). Past it, a check value of its race settings (+0x1014) is spoiled, the check at
    +0x7c8b0 answers 0x8c instead of 0 and every car's physics step adds a penalty term.
    Patch: its `ja` at `IndRun.dll+0x74c98` removed.
  - IndRun steps its race once per frame (`cUE4Interface::OnTick` ignores the frame time):
    the cabinet's 60 fps assumed. Below it the race runs in slow motion while the menus keep
    real time (season 3 too): a Radeon 860M laptop reached 33-36 fps in races, the same at
    1280x720.
  - IndRun's other cabinet checks (computer and user names starting with `A`, the current
    directory starting with `X`, no mouse buttons, the Windows build, crack marker files under
    `Y:\SDGT\`) are passed by `indrun.rs` or do not matter here.
  - Game server: three new endpoints; `User/CheckNgWords` (the name entry's word check: without
    `ng_flag` the name screen waits for its timeout) answered `ng_flag: 0`;
    `User/UpdateExpansionModeResult` and `Team/CustomizeTeamItem` answer the generic OK.
  - The attract reads a card too ("login preview": the player's data shown, then back to the
    attract): the automatic card after a START pressed before the attract is up is spent there
    (not again for 3 minutes). START on the card prompt chooses guest play.
  - Verified headless: new card (terms, registration, name, maker and car), returning card,
    story race driven by the inputs (gas, brake), result saved (UpdateStoryResult).
- Mario & Sonic at the Rio 2016 Olympic Games (SDCH, Nu 1.1 `AAV1`, 64-bit D3D11, portrait;
  amdaemon Dec 2015): a Nu game with amdaemon, profile in `systemprofiles/seganu/` with
  `system: alls`. The Nu's amdaemon is the ALLS one (keychip driver, registry values, ICF,
  ALL.Net) but reads the JVS I/O board through the AMEX board: `WAL_ALLS_JVS=1` starts
  payload-common's `amex.rs` (Sonic Dash Extreme's AMEX devices, §6.3m: SetupDi classes, JVS,
  DS, GPIO DIP switches, EEPROM / SRAM in `Y:\amex`) in amdaemon instead of `io4.rs`.
  - `config_wal.json`: video off, DHCP; this amdaemon needs `"save"` beside `"dhcp"` (else
    `No "save" key.` at start); LAN install off (cabinet 1's config makes it the store's
    install server). Error 8114 (RTC):
    `amRtcIsServerSync` at 0xed890 patched (the same function as SWDC's, found by its bytes).
  - ALL.Net accepted (`WAL_ALLS_ALLNET`); the Aime reader on COM1 as the cabinet's 837-15286
    (`WAL_AIME_READER=15286`: firmware 0x92, the dump's file; as a 837-15396 amdaemon tries a
    firmware update, then never polls it), `WAL_ALLS_AUTO_CARD` (option, default on).
  - GAME SERVER: Sega's CTS (`cts.rs`, `WAL_ALLS_CTS=1`): libcts 2.51 posts to
    `/apms-api/<request>` on ALL.Net's host; bodies: a 16-byte header (the IV), then
    MessagePack, zlib, AES-128-CBC with a fixed key (found by logging CryptImportKey). Answers
    need the message's CRC-32 in the header (else result -201 and the request retried: the
    ranking polled 20 times a second, StartGame "failed to get data"). StartGame returns the
    card's player (name, 2 save slots of 1 KB; a new card: no name, blank slots: the game asks
    for the name and resets the save); EndGame / ContinueGame / UpdateUser carry the name and
    the changed slot, kept in `Y:\cts\`. Rankings answered empty (EndGame's results not used).
    Found with a breakpoint probe on libcts' result conversion (0x49f090) and its own error
    log (its level checks patched, stderr printed through a `vfprintf_s` hook).
  - Open: CONNECT MAIN CABINET (the game's own check: cabinet 1 searched with UDP broadcasts on
    port 20199; without a cabinet id: error 3002 "Cabinet ID 1 Not Found") waits about 30 s,
    then BAD, the game then plays. The broadcasts are heard (`WAL_ALLS_UDP=1`, `udp.rs`); not
    changed by the game's `Config.csv` (`BOOT_CHECK_NETWORK`) or `NetConfig.csv`
    (`NET_USE_LAN`), nor by amdaemon's LAN install.
  - Language: the region (`WAL_ALLS_REGION` option): 1 Japan (default), 4 export: English text,
    but the export game has no Aime screens, no mode select, no game server (amdaemon's Aime
    can be forced on, unused). The English texts (`TxtMessage/data_us`) over the Japanese ones
    change little: the menus are images (`flash/data_jp`, `_us` variants only for the export
    screens).
  - The 15093 LED board on COM12 (`WAL_ALLS_LED_PORT`; else error 3001 "LED Board Not Found").
  - Controls (the game's input test): one player, two levers, each read by 8 photo sensors
    around it (`LLEV-PHO-1..8` clockwise from up: JVS right, left, up, down, buttons 1-4; the
    right lever on player 2's switches), a button on each lever (start), a foot sensor on each
    side (button 5) and six jump sensors (buttons 6-8 of both players). JVS layout `levers`
    (`jvs_board.rs`): the left lever from player 1's directions, the right lever from player
    2's directions or player 1's right stick. Run: the feet in turn (b3 / b4); start dash: both
    levers up; jump (b5): all six jump sensors.

- Initial D ARCADE STAGE Zero (SDDF 1.30, Nu 1.1 `AAV2`, 64-bit D3D11; `initial-d-arcade-stage-zero`,
  `WAL_ALLS_BOARD=idz`): segatools' idzhook (public domain) reimplemented. amdaemon reads the JVS
  I/O board on the AMEX board (`WAL_ALLS_JVS`): wheel / gas / brake on analog channels 0-2, the
  6-speed H shifter's gate on player 2's directions (new JVS layout `h-shifter`, payload-common's
  `hshifter.rs`, shared with IDAC's io4: b7 / b6 shift up / down, kp1-kp6 the positions); the
  game: FFB board on COM1 (SWDC's), 837-15070 LED board on COM11, Aime 837-15286 on COM10
  (amdaemon), `_stat64i32` passed for the unpacked programs (`stat.rs`, idzhook's `crt.c`).
  - amRtcIsServerSync at 0x2479a0 (found by its "amRtcIsServerSync" error string): error 8114.
  - `initialD.ini` says 2560x1440: read as an edited copy in `Y:\` (`inifile.rs`,
    `WAL_ALLS_INI_FILE`: 1920x1080 full screen), else the picture is cut.
  - The store server: cabinet 1 (DIP 1) starts `ServerBoxD8_Nu_x64.exe` itself (CreateProcessA);
    without it error 8306 ("server machine") forever. `child.rs` (`WAL_ALLS_CHILDREN`) starts it
    through wal-loader with the payload: its full screen status window hidden (it covered the
    game: "PC MODE DUMMY" is printed unconditionally, not a state), the subnet's datagrams
    (`udp::init_with_echo`: the game finds it by a broadcast to UDP 51457), TCP to the cabinet's
    own address (.205:51783) sent to the loopback (`allnet.rs`), its accepted peers shown as the
    cabinet's address.
  - Game server (`idz.rs` + `idz/{msg,store}.rs`, by a subagent): ARTEMiS's `titles/idz`
    (handshake, AES, codes per version; WTFPL) completed with the dump's minime v005 layouts for
    1.30 (create / load / save profile, cars, stocker, settings, teams, time attack, top ten):
    TCP router:10000 (ALL.Net host `{router}:10000`, `WAL_ALLS_TITLE_HOST`), RSA-encrypted
    session key then AES-128-ECB, 0x30-byte header + fixed-size message per code; players in
    `Y:\idz\<aime>.json`. UDP echo ports 10001/10003/10009/10010/11 (minime's ping; 10009 the
    game's too), news text on router:80 (`gs::init_plain`).
  - Aime only after ALL.Net accounting checked in: with accounting off (IDAC's config) the attract
    says "national battle mode, Aime unavailable" and a registered card's game stops at the race
    loading with error 8304 (communication failed, GAME). `WAL_ALLS_BILLING=1` serves
    `billing.rs` in amdaemon (TLS 1.2, suite 002f).
  - Names: `WAL_ANSI_CODEPAGE=932` (the name entry's kana were saved as "?").
  - English on the Japanese keychip (`WAL_ALLS_IDZ_ENGLISH=1`, option Language, `idzenglish.rs`):
    the export region (4) has English texts but no Aime / game server. The game's opens under
    `data\` are redirected: `TxtMessage\data_jp\txbn` to the export texts, the menus' picture
    pairs `X.tcd` / `Xtex.pac` to `X_ex.tcd` / `X_extex.pac`, and the community "D0 English patch
    0.85" (PockyWitch, Alexvgz...: made for the export version) in the dump's `english\` folder
    over them. The TXBN text files (`idzenglish/txbn.rs`: entries of 23 u32, line table, UTF-16
    pool; all 105 files round-trip) are rewritten at start into `Y:\idz_english\txbn` with the
    2100 texts the export / patch left in Japanese translated (`idzenglish/strings_[a-d].rs`,
    1824 strings: avatar parts, frames, stickers, titles, result lines, tips...). The font of the
    dynamic texts (the cars' tuning parts, team names) has no half width Latin: the tuning files
    are converted to full width (`Y:\idz_english\info_csv`, Shift-JIS and UTF-8), the server's
    auto team names sent as full width "Speed Stars 001" (`idz/msg.rs`). User: OK (2026-11-10).
    For Zero Ver.2: the tables apply to every identical Japanese text; the start log counts the
    texts left ("idz english: N text files, X translated, Y still in Japanese"), add their
    translations as a new `strings_e.rs` in `strings.rs`'s TABLES.
  - Its full screen mode exits (status 1) on a 1920x1200 desktop: windowed 1920x1080 in a
    borderless 16:9 window (`WAL_WINDOW_POPUP`, `WAL_WINDOW_SIZE=picture`).
  - User: 100% (2026-11-10). Verified headless: steering adjust, attract, guest story race to the result, new card
    (registration, name, auto team, car, createProfile / saveProfile3, story race, results,
    time attack saved), returning card (loadProfile3 and the others), test menu NETWORK TEST all
    GOOD. Open: in-store battle (single cabinet), events / gacha / rankings empty (as ARTEMiS).
- Initial D ARCADE STAGE Zero Ver.2 (SDDF 2.30, `initial-d-arcade-stage-zero-ver-2`): version
  1.30's profile and board (segatools' idzhook covers both versions: same devices, AAV2; Ver.2
  takes Aime MIFARE cards only), its dump with `package\` at the root, amRtcIsServerSync at
  0x265630 (its amdaemon, found by the error string). Game server for protocols 2.10 / 2.30
  (`idz/msg/v2.rs`, profiles in `Y:\idz2`): minime v016's 2.10 layouts (github.com/djhackersdev/
  minime) with ARTEMiS's 2.30 codes / sizes, plus what 2.30 changed, found on the game:
  - loadConfigA must answer server version 230 (minime's 210: no loadConfigB, offline, Aime
    refused with error 6503); loadGeneralReward answered generic (minime's 0x009d answer: the
    login retried 3 times then "[accessStep] FAILED" in the game's IniD0_AppError.log).
  - The profile = 2.10's with 6 more story chapters (rows of 0x7a): save request 0x1190 (rows
    from 0x548, 2.10's fields 0x2d8 further: the car found there), load answer 0x1640 (rows at
    0x534, 2.10's fields 0x2dc further: the Aime id read at 0x9b8, the team id at 0xf3c, found by
    a probe answer (`WAL_ALLS_IDZ_PROBE=1`: each empty slot holds its own offset); the car right
    after the car count (0x1568, the game's answer parser at 0x1402d0b61; a car 4 bytes off read
    as code 0xffff and crashed). `WAL_ALLS_IDZ_RAW=1`: the requests' bytes in the log and
    `Y:\idz_raw_<code>.bin`.
  - Framing: 2.30's unknown request lengths taken whole after 50 ms of quiet; the request sizes
    are logged. Ver.2's ServerBox opens userdb connections the server cannot decrypt ("bad
    magic", answered 0x00 as ARTEMiS does): the game plays without it.
  - The start button held off in amdaemon's JVS board until the game has its configuration
    (`idz::hold_start`, the event `WAL_IDZ_SERVER_READY` set at loadConfigB): it asks for it in
    steps 30 s apart from its attract (about 90 s), pauses them once a player is in its entry,
    and a card read before fails (error 6503, "[accessStep] FAILED").
  - English (`WAL_ALLS_IDZ_ENGLISH`, `WAL_ALLS_IDZ_ENGLISH_DIR=..\english`; no patch for Ver.2):
    its export texts and pictures, the 6564 texts left in Japanese translated (1.30's tables for
    3072, `strings_e-i.rs` for the 3234 others: titles, stamps, missions, story dialogue,
    advice), the cars' tuning texts translated (`strings_j.rs`) and in full width (the files
    UTF-8 or Shift-JIS whatever their name, via code page 932). The pictures the export left in
    Japanese (headings, banners) stay so.
  - User: 100% (2026-11-10), English included. Verified headless: attract, guest story race, new
    Aime player (registration, name, auto team, car, createProfile / saveProfile, Mako & Sayuki
    tutorial race, result), returning player (licence card with name / team / car, story
    race).
- CHUNITHM STAR (SDBT 1.20.00, Nu 1.1 `AAV1`, 32-bit Direct3D 9; `wal_alls32.dll`): amLib and
  the ALL.Net library are linked in `chuniApp.exe`, no amdaemon. `WAL_ALLS_BOARD=chuni`
  (`lib.rs` `chuni_process`): the game's devices first (`chuni.rs`), then the system's
  (`daemon.rs`: registry, keychip, AMEX board with `WAL_ALLS_JVS=1`, network, ALL.Net, AimeDB) in
  the game's own process. segatools' `chunihook` (public domain) was the reference.
  - Ground slider on COM1 (837-15330, `chuni.rs`): frames `FF cmd len data sum` (escape `FD`),
    reset `10`, board info `F0`, auto scan `03` / `04` (32 pressures streamed through the serial
    layer's idle callback, every 2 ms at most, numbered from the right: key 16's two sensors
    first), lights `02` not answered. Air sensors: player 1 and 2's JVS switches 5-7 (beam 0
    player 1's btn5, 1 player 2's btn5, 2 player 1's btn6...), on while clear
    (`jvs_board::set_switches_hook`); a raised hand breaks them from the lowest up, one per read.
  - Controls (player 1): left stick = keys 1-8 by its direction (left, up, right), right stick =
    keys 9-16; d-pad left/down/up/right and b1/b5/b2/b6 (X, A, Y, B) = keys two by two from the
    left; b3/b4/b7/b8 (shoulders) = air. Keyboard (the profiles' `input.keyboard`, segatools'
    layout): S D F G H J K L = keys two by two from the left, Space = air (players 2 and 3's
    default keys freed). Touchpad / touchscreen (`input.touch: true`, the launcher's `touch.rs`:
    the kernel's multi-touch slots, the device grabbed, `Message::Touch` with up to 10 points
    0..65535): each finger the key under it (16 across), a finger in the top third raises the
    hand.
  - JVS (837-14572 as segatools' io3): 24 outputs, 8 analog channels, 4 rotary channels
    (`WAL_TYPEX_JVS_ROTARY`), else error 6402. The game sends `14 11 12 13` in one packet: the
    features' end code is one byte when commands follow (`jvs_board.rs`).
  - LED boards 837-15093-06 on COM10 / COM11 (`led::init_pair`, `WAL_ALLS_LED_BOARD` =
    `15093-06,6710,adf7`: number, chip, firmware sum).
  - Aime reader (837-15286) on COM12 in `aimeReaderHost.exe` (`background`, its options through
    `WAL_EXE_ENV`): it reaches AimeDB itself (`aime.naominet.jp`: `netenv::init_game`,
    `allnet::init_redirect`, the game's AimeDB server). A new card: the game asks to register it
    (yes = left), then the new player's trial / name entry.
  - Backup (AMEX EEPROM `Y:\amex`): the settings record (0x10F0 / copy 0x1558, `TBDS`, CRC-32)
    made the store's distribution server (+0x80 = 0) without cabinet group (+0x81 = 0): the
    default client waits for a server cabinet on the LAN ("配信サーバーを探しています"). Set at
    start and in the game's writes (`amex::set_eeprom_write_filter`); a blank backup gets the
    game's id record (0x1F0 / 0x9F0) and default settings first. Free play: amLib's credit record
    (0x40 / 0x840, +0x0A; `WAL_ALLS_FREEPLAY`, else `WAL_FREEPLAY`, default on).
  - Network: `netenv.rs`'s structures in their 32-bit layouts (`IP_ADAPTER_ADDRESSES`,
    `IP_ADAPTER_INFO`, `DNS_RECORD`) and `GetIfTable`, else "IP ADDRESS CHECKING" forever.
    The title server (`chuni/server.rs`, ARTEMiS's `titles/chuni` base / STAR handlers, WTFPL):
    `WAL_ALLS_TITLE_URI=http://{router}/SDBT/120/`, zlib JSON to `ChuniServlet/<Api>` answered in
    ALL.Net's server (`allnet::set_title`; the router's port 80 and WinHTTP to the router), the
    players in `Y:\chuni\<Aime id>.json` (the game's records merged by their ids), events and
    charge items listed from the data (`event*/Event.xml`, `chargeItem*/ChargeItem.xml` of
    `data\A000` and `C:\mount\Option\*`).
  - Billing (`billing.rs`): the game's OpenSSL 1.0.2h checks in at `ib.naominet.jp:8443` (the
    router's port 8443 to 127.0.0.1:`WAL_PORT`+105) offering RSA key exchange only: a TLS 1.2
    server of `TLS_RSA_WITH_AES_128/256_CBC_SHA` (Montgomery RSA, AES-CBC, HMAC-SHA1, PRF SHA-256;
    TLS 1.0 / 1.1 for older clients: CHUNITHM PLUS's OpenSSL offers 1.0 only, PRF MD5 / SHA-1,
    1.0's chained CBC IVs)
    with segatools' dummy PKI (`server.pem` for `ib.naominet.jp`, signed by the CA the keychip
    gives); answers as ARTEMiS's billing servlet (play limit and near-full signed with
    `billing.key`, RSA PKCS#1 v1.5 SHA-1). `OPENSSL_ia32cap=~0x20000000` (segatools'
    `openssl.c`). Error 8114 "ALL.Net System error (RTC)" was amRtc's `LookupPrivilegeValue`
    (no `SeTimeZonePrivilege` in Wine, 1313): `clock.rs` grants the time privileges; the time
    warp also hooks the C runtime's clock (msvcr110: the RTC check compares both).
  - CHUNITHM STAR PLUS (SDBT 1.25.00, `chunithm-star-plus`): the same profile with the title
    uri `/SDBT/125/` (the server's data version from the uri's version: `1.25.00`).
  - CHUNITHM PLUS (SDBT 1.06.00, `chunithm-plus`): the same profile with the title uri
    `/SDBT/106/`; billing over TLS 1.0, the time warp's day ending at Japan's 23:00.
  - CHUNITHM (SDBT 1.00, ROM 1.00.02, `chunithm`), the series' first: the same profile with the
    title uri `/SDBT/100/`; its boot checks for another distribution server about 100 s.
  - CHUNITHM AIR (SDBT 1.10.00, `chunithm-air`): the same profile with the title uri `/SDBT/110/`.
  - CHUNITHM AIR PLUS (SDBT 1.15.00, `chunithm-air-plus`): the same profile with the title uri
    `/SDBT/115/`.
  - CHUNITHM AMAZON (SDBT 1.30.00, `chunithm-amazon`): the same profile with the title uri `/SDBT/130/`.
  - CHUNITHM AMAZON PLUS (SDBT 1.35.00, `chunithm-amazon-plus`): the same profile with the title uri `/SDBT/135/`.
  - CHUNITHM CRYSTAL (SDBT 1.40.00, `chunithm-crystal`): the same profile with the title uri `/SDBT/140/`.
  - CHUNITHM CRYSTAL PLUS (SDBT 1.45.00, `chunithm-crystal-plus`): protected as PARADISE LOST; runs
    with SEGAguide's `SDBT/145.zip` executables and ICF (the same setup); the title uri `/SDBT/145/`,
    "No TLS" at RVA 0xCE6079 (its file offset 0xCE5479: `.text` at file offset 0x400). Its rebuilt
    imports take `CoCreateInstance` from `combase.dll`: `wasapi.rs` hooks that one too (else the
    exclusive mode stream, no sound).
  - CHUNITHM PARADISE LOST (SDBT 1.50.00, `chunithm-paradise-lost`): runs with SEGAguide's
    unpacked `chuniApp.exe` and `aimeReaderHost.exe` (Dniel97/SEGAguide `SDBT/150.zip`, cloned
    at `~/code/SEGAguide`; its `amfs/ICF1`, `ICF2` too) in place of the dump's protected ones
    (kept as `.orig`). SEGAguide's executable has its title encryption already off; the profile
    clears WinHTTP's secure flag (`WAL_PATCHES` 0xD04D09, SEGAguide's "No TLS": else its title
    requests are HTTPS). Its options re-ship the earlier ones' events (3065 `Event.xml`, 325
    events): the title server lists each id once (every copy listed, the game failed to parse
    the answer, "expected object or array", and stayed on 筐体情報 アップロード中). The game logs
    "No such node (apiName)" after the client upserts (harmless). Headless-tested: boot checks,
    title server, card login (registration prompt), tutorial with the slider.
    The dump's protected executables, for the record: a stub at +0x196c, sections decrypted at
    start into `.tls`, VMware / VirtualPC probes, trap flag checks; under Wine the protector
    reports to `\\.\mailslot\ErrLog-Pec7679` (date, code, path, an encrypted block) and calls
    `ExitProcess(0)` (`chuniApp.exe` `023-01F-000`, `aimeReaderHost.exe` `042-023-004`). Its
    checks, found by hooking its status callback (+0x22257c0: `status = code << 4 | kind`, kind 5
    a failure, the caller's frames logged, the image dumped at the failure):
    - 0x01F, the parent: a parent holding the mutex `HtpecIt.dll::<name>` passes (the name from
      the parent's id inverted, xored with the low half of its creation time, 0x12345678 when 0:
      8 base 13 digits from the lowest, each a hex digit from a 4 x 13 table, row = digits left
      & 3), else the parent's image must be in `<windows>\system32\` (the cabinet's `game.bat`,
      `cmd.exe`), compared with `QueryDosDeviceW`'s device path. Wine's
      `NtQueryInformationProcess(ProcessImageFileName)` answers `\??\C:\...` where Windows
      answers `\Device\HarddiskVolume1\...`: a `cmd.exe` parent fails too. A loader holding
      the mutex passed (tested).
    - 0x017, the boot options: `HKLM\SYSTEM\CurrentControlSet\Control` `SystemStartOptions`
      must be read (none in Wine) and hold no `TESTSIGNING` / `DISABLE_INTEGRITY_CHECKS`; set, it
      passed (tested).
    - 0x019, its kernel driver: `\\.\Htsysm7679` (`Global\HtsysmXX.sys::`) opened, then queried
      with `DeviceIoControl` 0xaa012040 / 0xaa0120c0 / 0xaa0120c4 (hardware values), the
      protector never installing it itself: the blocker (a hardware lock; emulating it would
      need the driver's answers on a real Nu). The community runs patched / unpacked
      `chuniApp.exe` builds.
    Those experiments were reverted (none of them is in the code).
  - Debug: `WAL_CHUNI_DEBUG=1` (STAR 1.20 only: the ALL.Net library's log, its level, categories
    and callback globals set; EEPROM writes; the TLS client hello), `WAL_ALLS_AMLOG=0x7e53d0` with
    `WAL_ALLS_AMLOG_LEVELS` (amLib's log, payload-common's `amlog`), `WAL_ALLS_AIMEDB_DEBUG=1`.
  - Graphics: DXVK's SM3 compiler (dxbc-spirv) asserts on one of the game's pixel shaders (no
    `oC0`: `sm3_io_map.cpp` `getColorValue`), the game aborts at boot: the profile uses
    wined3d (`dxvk: false`).

- crossbeats REV. SUNRiSE (SDCA, Omnimix 1.2 dump, `Rev_v11.exe` 1.03.14, Nu 1.1 `AAV1`, 32-bit
  Direct3D 9; `crossbeats-rev-sunrise`, `WAL_ALLS_BOARD=cxb`, `cxb.rs`): amLib linked in, no
  amdaemon, as CHUNITHM (`daemon.rs` in the game: keychip, AMEX EEPROM / SRAM, ALL.Net, billing).
  segatools' cxbhook (public domain) and ARTEMiS' `titles/cxb` (WTFPL) as references.
  - I/O: the REV I/O board's `CommIo.dll` (COM10, a text protocol: `SW:` held / pressed /
    released switches, `CO:` coins) and the LED board's `CommLamp.dll` (COM11): their exports
    patched with jumps to the payload's (switches: bit 1 up, 2 cancel, 3 down, 4 test, 5 service;
    `GetCoin` the coins since the last call). The Aime reader on COM12 is the TN32MSEC003S
    (`WAL_AIME_READER=tn32`, sgreader generation 1).
  - Touch screen: `RegisterTouchWindow` / `WM_TOUCH` / `GetTouchInputInfo` answered by the
    payload (`SM_DIGITIZER` multi-touch ready); the launcher's touch surface gives one finger
    each, the gun (the mouse, `guns_enabled`) one more while `b1` is held. The common crosshair
    as a red dot (profile: `disc`, 1.5 %, `FF2020`, never hidden), the desktop cursor hidden.
  - Options: the executable lists `C:\Mount\Option\0000` to `0060` only; the Omnimix dump adds
    `0061`-`0067` (its `MusicArchiveList.csv` names songs only they hold: else "Fatal error. Failed
    open file ... takesc_jpn.gmd", a message box). `GetFileAttributes` / `CreateFile` of
    `0060\<file>` take the newest later folder holding the file.
  - ALL.Net: the keychip's billing type 0 (`WAL_ALLS_BILLING_TYPE`, segatools' `billingType=0`):
    with 1 "ALL.Net System error(MODE)" 8113. Its ALL.Net library logs through its own function
    (`WAL_ALLS_ALWLOG=0x2444d0`; amLib's `WAL_ALLS_AMLOG=0x21f520`).
  - Game server (`cxb/server.rs`): `https://rev-ent.ac.capcom.jp` (`WAL_ALLS_TITLE_HOST`) answered
    in ALL.Net's server in plain HTTP (`WinHttpOpenRequest` without `WINHTTP_FLAG_SECURE`).
    `/data` tables by file name (ARTEMiS' `rss2.py`; its CSVs in `cxb/data/`, the song list the
    dump's), `/auth` (usercheck, entry, login with the card's PIN set at sign-up), `/action`
    (`loadrange`, `saveindex`, rankings, energy): the players' records in `Y:\cxb\<aime id>.json`.
    The game asks for the answer (`WinHttpReceiveResponse`) in its send callback before writing
    the body (`WinHttpWriteData`): Wine runs them in order, each request waited 21 s (socket
    timeout) and the game retried; the payload asks once the body is written. `UnlimitedMission`
    is `\r\n`: its parser skips a header line, then reads past an empty text (boot hang one time
    out of two).

- Wonderland Wars (SDAP 5.36, Nu 1.1 `AAV0`, `package\bin\carol_nu.exe`, 32-bit Direct3D 9 with
  NVIDIA's Cg runtime; `wonderland-wars`, `WAL_ALLS_BOARD=wlw`, `wlw.rs`): amLib linked in, no
  amdaemon, as CHUNITHM (`daemon.rs` in the game; `aimeReaderHost.exe -p10 -n` started first, the
  Aime reader 837-15286 on COM10 in it). segatools' carolhook (public domain) as the reference
  for the boards.
  - amVideo: the game's amLib loads the `amVideo\name` library (the payload) and takes its
    functions by ordinal (1 open, 2 close, 3 set resolution, 4 video BIOS version: 0x25358bb):
    `crates/payload-alls/amvideo.def` gives them those ordinals (DllMain was ordinal 1, called as
    open: a jump to 1 at boot). amdaemon finds them by name.
  - COM1: the 3M MicroTouch controller (`\x01` command `\r` answered `\x010\r`, `NM` / `OI` /
    `UT` its name and type), then a report stream (10 touches of 6 bytes: status 0x80, 0x40 while
    touching; X and Y in 7-bit halves over 0..16383, Y from the bottom). The pen: the touch
    surface, else the mouse / gun with `b1`. The common crosshair follows it
    (`WAL_CROSSHAIR_AXES=touch`, new: the touch surface's first finger, kept once lifted until the
    stick moves).
  - COM12: the 837-15312 pen controller board (`E0` frames, the sum from the destination; board
    info `15312   ` / `6699 ` revision 0x90, firmware sum 0x361b). The game first runs
    `15312firm\firmupdate_1113.exe -COM:12 -FirmUpdate ...` and opens the board after its exit
    code 0 or 1 (the table at 0xefb8cc): replaced by `cmd.exe /c exit 0`. Polling (0x81 per
    request): pen button `b2` (bit 0), dodge `b3` (bit 1) at byte 10, the lever's X / Y signed at bytes 18 /
    19 (Y up positive). The game checks the status bytes of the previous answer it kept (bytes 7:
    bits 0-1 set, 8: bit 1 clear), none before the first: its first board initialization always
    fails, the second one plays (the real board's too). COM11: the 837-15070 LED board (`led.rs`).
  - DIP switch 1: the store's server cabinet (else error 3007). Free play: amLib's credit record
    (`chuni::set_free_play`) at start and in the game's writes.
  - Network: its server list `<ALL.Net uri>:80/carol/service/servers.cgi` (WinINet
    `InternetOpenUrlA`) answered at once with an empty `200 OK` by the payload (127.0.0.1:
    `WAL_PORT`+110; the router's address is absent from the network: a TCP timeout, then the list
    asked again every 9 s). No game server (database DtFront, matching Sphingo): guest play only,
    Aime refused offline by the game. The network test's database, matching and game server checks
    wait 1350 frames each for their connection flag (0x1390bd0, 0x1390c40, 0x1390ce0): 60 frames
    (`WAL_PATCHES`). `gethostbyname` (ws2 ordinal 52, `netenv.rs`) answers the network's names as
    `DnsQuery` does.
  - Shaders: about 9700 vertex and pixel programs compiled with `cgCreateProgram` at each boot
    (10 minutes): payload-common's `cg_cache.rs` (`WAL_CG_CACHE=Y:\cgcache`, new) keeps the
    compiled assembly per program (21947 files, 212 MB; the key's SHA-256 names and checks each),
    a fake program serving it. Loading them back still takes about 2 minutes (not the assembling:
    caching `D3DXAssembleShader` too gained nothing). DXVK's SM3 compiler asserts on its shaders
    (`sm3_io_map.cpp:880`, as CHUNITHM): wined3d (`dxvk: false`). Its fullscreen device ends the
    game when it loses the focus: windowed 1920x1080 in a borderless screen window, 16:9.

- CHUNITHM SUPERSTAR (SDGS 1.00.00, international, ALLS `ACA1`; `chunithm-superstar`): WORK IN
  PROGRESS, not running. amdaemon (64-bit, `App\amdaemon`, game.bat's `pushd amdaemon`) runs the
  IO4 board (`WAL_ALLS_BOARD=chusan`: the air sensors on players 1 / 2 bits 13, 12, 11, `chuni::hand`)
  and the Aime reader on COM4; the game (32-bit) the slider on COM1 and the LED boards on COM2 /
  COM3 (DIP switches 07: delivery server, 60 FPS, CVT; segatools' chusanhook); its title
  connections (sockets, WinHTTP to the router) go to amdaemon's ALL.Net server, where the title
  and billing servers run (`allnet::init_title_redirect`, `chuni::init_daemon`). The launcher
  starts a background program of the other architecture with that architecture's loader and
  payload (`wal-loader64.exe`, `wal_payload64.dll`) from its own folder.
  - Blocker: both executables are protected. `chuniApp.exe`: a stub (entry 0x40196c ->
    0x401000: `pop eax; pushal; call 0x401030; popal; test eax,eax; ... push eax; ret`) maps the
    file and decrypts a second stage into `.tls` (RVA 0x200be00, obfuscated protector code),
    which unpacks the program later; its anti-VM check (`0F 3F 07 0B`, Virtual PC) is caught by
    its own SEH frame. `amdaemon.exe` (64-bit): its sections encrypted in the file, the protector
    in `.pdata`'s range (RVA 0xa5xxxx), single-step (trap flag) checks with a handler at
    0x140a5fdd0, then direct system calls (its own copies of the Windows stubs: `test byte
    [7FFE0308h],1; jne; syscall; ret`): under Wine they return garbage, execution lands in the
    next stub (illegal instruction at 0x140a5d488), Wine's unwinder reads -1 (ntdll+0x10efb):
    amdaemon dies at once, also without the payload. The exception directory in memory is empty
    then (the protector's temporary copy freed). Needs either Wine handling of foreign direct
    syscalls (syscall user dispatch, Windows call numbers) or patching every stub; segatools users
    run unpacked executables (none in SEGAguide's packages for SDGS).
  - Tools made for it: payload-common's `packed.rs` (`WAL_PACKED_JUMP=0x100d`: the stub's last
    jump caught, the payload started after it; `WAL_PACKED_DUMP`: the image written then, `{exe}`
    in its path the program's name; 64-bit stubs too since O.N.G.E.K.I. bright MEMORY: their last
    14 bytes at +0x1037, `pop rdi ... pop rcx; test rax,rax; je; push rax; ret; ret`, replaced by
    an absolute `jmp [rip]`),
    `crash.rs` (`WAL_CRASH_DUMP`: the image at the first illegal instruction or access violation,
    the faulting code bytes logged), `WAL_PACKED_IMPORTS` (existing: hooks as hot patches).
  - CHUNITHM SUPERSTAR PLUS (SDGS 1.05.00): the same protected `chuniApp.exe`; its dump has no
    `App\amdaemon` folder.
- CHUNITHM NEW!! (SDHD 2.00.01 dump, ALLS `ACA1`; `chunithm-new`, `WAL_ALLS_BOARD=chusan`,
  `systemprofiles/alls/chunithm-new.yaml`): SUPERSTAR's board with amdaemon beside the game in
  `App\bin` (game.bat's store server CVT command line: `config_common.json config_server.json
  config_cvt.json`, the profile's `config_wal.json` last). The dump's `chusanApp.exe` and
  `amdaemon.exe` are packed with SUPERSTAR's protector: SEGAguide's unpacked 2.02.00 set
  (`SDHD/202.zip`: both programs, its ICF1 / ICF2 in `amfs`) is laid over them, the packed files
  kept as `.orig`; the 2.02 programs run the dump's 2.00 data and its options A111-A151 (data
  2.00.01-2.00.08). The AMFS folder is `amfs` (lower case: drive `e: amfs`).
  - DIP switches 07 (store server, 120 Hz port settings, CVT): the amdaemon start that writes
    `E:\sysfile.dat` has no Aime unit (the game's assert `Aime::getUnit` `unitIndex` out of range,
    40 s into a new install's boot: the user's "crash on start"); the payload's first start run
    (above) writes it first: `config_cvt.json`'s 837-15286 reader on COM4 from the first boot.
  - ALL.Net: this amdaemon authenticates with Auth V2 (`allnet_auth` type `2.0`: HTTPS to
    `at.auth.sys-all.net` / `op.auth.sys-all.net` on the router's 443, a challenge with the A7
    keychip's own AES keys: not emulable), the game then error 8114 (ALL.Net, RTC):
    `config_wal.json` sets type `1.0` (the PowerOn to `naominet.jp`, as O.N.G.E.K.I.). Its LAN
    install left on (a store server cabinet is the delivery server: with it off, the power-on
    stays on 配信サーバーを探しています). `clock.rs` also grants the time zone privilege through
    `LookupPrivilegeValueW` (this amdaemon's import).
  - Title server (`chuni/server.rs`): SEGAguide's 2.02 program has its encryption off already
    (its "No encryption" bytes at file +0x1CD1060 / +0x1CD1064 are 0), so plain zlib JSON to
    `/SDHD/200/ChuniServlet/`. ARTEMiS's `new.py` ported: the game setting's matching fields
    (`romVersion`, match times and limits, `matchingUri` / `matchingUriX` / `udpHolePunchUri` /
    `reflectorUri`: the power-on's cabinet information upload crashed without them), the user
    preview's NEW fields, map areas, symbol chat, net battle data, favorites, rivals (other saved
    players), team courses, tokens, matching rooms (in memory, one cabinet), Card Maker (no
    gachas: their data is Card Maker's; cards, prints); UpsertUserAll keeps the new lists (map
    areas, login bonuses, missions, unlock challenges, linked verses, over power, e-money,
    gachas, the net battle data, the favorite songs, the last 50 plays).
  - The cabinet group: a fresh backup's settings default to group A (its role a member), whose
    power-on waits forever on 設定同期中 Aグループ基準機から設定を取得します. The settings record
    (amdaemon's `Y:\SDHD\appfile.dat`: its CRC-32 over the 0x5FC bytes after it, `DHDS`, the
    settings, the group at +0x80, then role, continue, music select time, advertise volume; the
    same record again 0x3FE000 later) is made group-less where amdaemon reads or writes it
    (`daemon::set_backup_filter`, `chuni::lone_cabinet`), and in the game until it saves them:
    its defaults are globals of the program (`.data`, the body starting with 32 volumes at 20
    and 7), searched every 20 ms for the boot's first 15 minutes (`lone_cabinet_in_game`). The
    backup's shared memory view (amdaemon's 4 MB `MapViewOfFile`: the record as CRC-32 over 0x460
    bytes) is not what the game reads the group from.
  - Controls: the touch surface and the mouse beside it (`input.gun` on the pedals, `x: accel`,
    `y: brake`, the left button `kp0`: the sticks touch the slider halves): while it is held,
    the key under the mouse, the picture's top third the air (`gun::pedals_in_picture`), a red
    dot always shown (`WAL_CROSSHAIR_AXES=pedals`). The keyboard's arrows for the menus: left
    slider keys 1-2 (the menus' left), right keys 5-6 (the menus' right), up nothing.
  - The automatic Aime card: no start button, the slider's touch (keys, air, sticks, touch
    surface, the mouse's `kp0`: `io4::slider_touched`) arms it, 4 s later
    (`WAL_ALLS_AUTO_CARD_DELAY_MS`: the attract reads and drops a card touched at once, the
    login prompt then never gets it).
- O.N.G.E.K.I. (SDDT 1.00, ALLS `ACA1`; `ongeki`, `WAL_ALLS_BOARD=ongeki`): Unity 5.6 (Mono,
  64-bit `mu3.exe`, portrait 1080x1920) beside amdaemon (both in `package\`, game.bat's
  `amdaemon.exe -f -c config_common.json config_server.json config_client.json`, the profile's
  `config_wal.json` last: video and e-money off). segatools' mu3hook (public domain) was the
  reference for the devices, ARTEMiS (WTFPL) for the title server.
  - IO4 (`ongeki.rs`, the game's `JvsButtonIDEnum` table): left red / green / blue player 1 bits
    0 / 5 / 4, right red / blue player 1 bits 1 / 15, right green player 2 bit 0, the menus
    player 2 bit 14 (left) / player 1 bit 13 (right), the walls player 2 bit 15 / player 1 bit 14
    (active low); the lever on adc 0 (`0x7FFF - position`, increasing to the left). The right
    red button decides in the menus (`UIInput.Key.Decision`), the left red goes back: start is
    the right red button (and touches the automatic card).
  - The game's boards: COM3 the 837-15093-06 LED board (the dump's firmware file
    `update_15093-06_6710A_A0_AA53.hex`: `WAL_ALLS_LED_BOARD=15093-06,6710A,aa53,a0`, led.rs's
    identity got a firmware version field; with the 15093-04 default the game reports LED NG),
    COM2 the VFD (segatools' `board/vfd.c`: only its version request `1B 5B` is answered,
    `02 "01.20" 01`). The game opens them from C# (`DllImport("kernel32")`, Mono's
    `GetProcAddress`): `mono_imports::hook` points the serial functions at the payload's. The
    three QR code cameras (card scanning, `WebCamTexture`) are absent: error 3100 at boot,
    skipped by the game's own `mu3.ini` `[AM] IgnoreError=1` (the profile's file; also
    `[Sound] WasapiExclusive=0`).
  - The settings backup (`BackupSettingRecord`, amdaemon's `Y:\SDDT\appfile.dat`): its factory
    values are a linked cabinet's (group A, not the group's reference cabinet: the boot's
    "Aグループの基準機から設定を取得" waits forever for the reference cabinet) and an uncalibrated
    lever (min = max = 32768: "レバー可動範囲 NG", the lever dead). The payload, from a thread
    started at the first `mono_add_internal_call` (the player resolves Mono's exports with
    `GetProcAddress`; Mono touched earlier froze the game), patches `clear()`'s IL (group OFF)
    and `leverClear()`'s (0x1000-0xEFFF), and replaces `BackupSetting.verify()` (a valid record
    read at boot) with a native function fixing those factory values in an existing backup (the
    record saved then); values set in the test menu are kept.
  - Network: ALL.Net accepted; the title server (`ongeki/server.rs`, ARTEMiS's `base.py`,
    `bright.py`, `brightmemory.py` and the versions' game settings: every handler, Card Maker's
    and gacha's included; players in `Y:\ongeki\<aime id>.json`, the song rankings from
    `Y:\ongeki\playlog.json`; events, rewards and cards read from the game's data) runs in
    amdaemon's ALL.Net server. The game's Mono sockets are not redirected (Chrono Regalia's
    case): the title URI is that server itself (`WAL_ALLS_TITLE_URI` `http://{allnet}/SDDT/100/`,
    the new `{allnet}` token). Version 1.00 posts plain JSON (later versions zlib; encrypted
    requests, R.E.D. and later, are not answered). The server's maintenance hours answered are
    the game's default, Japan's 04:00-07:00 (ARTEMiS's "6 hours from now" in UTC falls in the
    play hours: guest play only for an hour, then a reboot). The billing server is needed
    (`WAL_ALLS_BILLING=1`, amdaemon's accounting mode A).
  - Clock: Mono's imports get the payload's clock (Japan, the time warp), as amdaemon's
    (`hkb::mono_clock`): else the game's "today's play is over" banner.
  - Speed: amdaemon's main loop (0x140002586) calls `Sleep(0)` while busy, `Sleep(1)` when
    idle; under Wine it always spins (a core at 100%) and the game's songs ran at 16-19 FPS
    (story scenes 60; the GPU at 30%). The profile makes it always sleep 1 ms
    (`WAL_ALLS_DAEMON_PATCHES` `0x2589:9090,0x258e:9090`): songs at about 50 FPS, amdaemon at
    12%. `mu3.ini` `[Network] UseLocalCollab=0` (the cabinets' local link, its sockets
    polled each frame) added a few FPS. Drawn at 720x1280 (`-screen-width/-height`,
    `WAL_DESKTOP_SIZE`), a black bezel; the player's webcams hidden (`webcam::hide_all`: the
    game opened them all as its QR card readers and decoded their frames).
  - Free play: amdaemon's (the system backup's, and `config_wal.json`'s `credit.config.freeplay`
    written by the payload from the option: amdaemon writes its configuration's credit settings,
    `config_common.json`'s `freeplay: false`, over the backup at start; `sysfile.rs`, every ALLS
    game); the game's own "event mode" (shown as FREE PLAY) is the store's tournament mode (no
    story, 1-3 songs a play): not used.
  - Verified headless (2026-11-15): power-on test all GOOD (ALL.Net, Aime, title server), attract,
    a new Aime card: registration, name entry, profile, news, the story's chapter 0.
  - O.N.G.E.K.I. PLUS (1.05, `ongeki-plus`) and SUMMER (1.10, `ongeki-summer`): the same
    `mu3.exe` and the same backup IL, a newer amdaemon (shared by both): its main loop sleeps
    `bpl ? max(1, ms) : 0` (`xor ecx,ecx; test bpl,bpl; cmovne ecx,r15d` before the call at
    0x140002686), made `mov ecx,1` (`WAL_ALLS_DAEMON_PATCHES` `0x267d:B90100000090909090`);
    title URIs `/SDDT/105/`, `/SDDT/110/` (zlib-packed requests, data versions 1.05.00 /
    1.10.00). Verified headless (2026-11-15): power-on, a new Aime player, registration, story,
    the tutorial song at 55-60 FPS. Option data (each pack's `DataConfig.xml` names its data
    version): PLUS 1.05.01 (`package\option\A001`), SUMMER 1.10.01-1.10.04 (A001, A004, A005,
    A008, A012); the game reads them from `mu3_Data\..\option`, the title server's events and
    rewards from them too (SUMMER: 138 events, 619 rewards).
  - Later versions (bright MEMORY 1.45, Re:Fresh 1.50, 1.52): every program and library of the
    images is packed with CHUNITHM SUPERSTAR's protector (64-bit stub, entry +0x1b5c, its tail at
    +0x1037; the managed assemblies too, with a native stub and the IL-only flag cleared): stage 1
    decrypts (`packed.rs` catches it) only the protector, whose direct system calls die under Wine
    (the same `ntdll+0x10efb` crash). The same builds unpacked (memory images: the PE timestamps
    match) are laid over them, the packed files kept beside (`packed-<version>`):
    - bright MEMORY (`ongeki-bright-memory`, dump 1.45 in `App\package`, options A001-A028 =
      data 1.45.00-1.45.07 moved to `App\package\option`): SEGAguide's SDDT 1.45 set (mu3.exe,
      amdaemon.exe and the assemblies the dump's builds, PE timestamps matching); title URI
      `/SDDT/145/` (data 1.45.00, 934 events); amdaemon's Sleep loop at +0x26fd
      (`B90100000090909090`); requests plain JSON with a `nonce_` (not encrypted). The dump's
      amfs has no ICFs: SEGAguide's (else the payload's 1.00.00 ICF, the players'
      `lastRomVersion` 1.00.00). A new player: the "create user data?" question starts on No (the
      left green button moves to Yes, else a guest play). 912 songs (the 1.37 dump, first used
      with SEGAguide's 1.39 set: 844). Verified headless: a new player saved at the end of the
      credit (`UpsertUserAll`; 1.37: loaded on the next card touch).
    - Re:Fresh 1.50 (1.52's base, no profile): the image's `SDDT 1.50 unpacked` set (amdaemon the
      same build, Sleep loop at +0x26fd), options A001-A016 (1.50.00-01); title URI `/SDDT/150/`
      (data 1.50.00); plain requests (the community's unpacked assembly is MonoMod-patched:
      `NetConfig.EncryptVersion` 0, `UseTLS` false); the community option AOMN (194 songs of other
      versions, data 1.50.01) beside them. Verified headless: a new player through the tutorial to
      the save.
    - Re:Fresh 1.52 (`ongeki-re-fresh-152`): 1.50's folder hard-linked, the 1.52 update's files
      over it (its assemblies already unpacked memory images, IL-only), its ICFs (game 1.50.00,
      patch 1.52.00), options A001-A016 and A033-A052 (1.50.12-16; A033/A034 only their fix
      files) and 1.50's AOMN (1.50.01, loaded after A052: its 7 songs that 1.52 has removed, 187
      left, 1,013 + 187 songs; events 675 to 1,244); title URI `/SDDT/152/`. Its assembly is not
      patched: `Config.initializeAfterAMDaemonReady` sets `NetConfig.EncryptVersion` from the ROM version (1052:
      AES requests to PBKDF2-hashed endpoint names, keys only in the game) and `UseTLS`; the
      title server never reached, the game offline ("guest play only"). `ongeki.rs`
      `plain_requests`: both setters' IL (`ldarg.0; stsfld; ret`) made `nop`s before the game
      runs them (every version; a missing or different setter left as it is). Verified
      headless: the title server reached, a new player through the tutorial to the save.
  - Open: coins. The payload's IO4 counts them (chute 1, `count << 8` as segatools', logged
    `io4: coin N`), the game opens its coin blocker (output 21), but amdaemon never credits
    them (CREDIT(S) stays 0, free play off too; the count in both bytes changes nothing). The
    IO4 coin path was never verified before (Rio's and crossbeats' coins are JVS).
- Kemono Friends 3 Planet Tours (SDFL, Nu SX `AAW0`, Sega 2019; `kemono-friends-3-planet-tours`,
  `WAL_ALLS_BOARD=kemono`, `systemprofiles/seganu/kemono-friends-3-planet-tours.yaml`): a 32-bit
  Mono Unity 2018.3 card game (`App\UnityApp\Parade.exe`, portrait 720x1280) with the 64-bit
  `App\amdaemon.exe` (JVS on the AMEX board, `WAL_ALLS_JVS=1`; the Aime unit on COM1), the
  CHC-C300 card printer, an LED board and two cameras (`kemono.rs`, `kemono/`).
  - Background programs run in the game's folder (`App\UnityApp`), and this amdaemon also reads
    a bare `config.json` from its working directory (else "Invalid app config", the dongle never
    set up): the profile's `files` put the dump's `config.json` and `config_wal.json` there.
  - The keychip: this 2019 amdaemon's amDongle reads its ids from the registry
    (`amsSystemProperty*`, `SystemProperty\keychip`) and takes the model type 1-98 only; the
    registry's `modelType` was the platform id's digit (`AAW0`: 0, "Disconnect dongle" to every
    game request): `registry.rs` writes 1 at least. Each keychip ioctl code is logged once.
  - The cabinet: `AmManager.checkTarget` trusts the running amdaemon only with `USERNAME`
    `AppUser` on Windows 8 / 8.1; elsewhere it kills it (`Core.Kill`) and looks for a
    developer's `amdaemon_emu.exe` (the boot stays on BACKUP): `USERNAME` set in the game's
    process, Mono's `GetVersionExW` 6.3. As a cabinet it keeps its work data in `Y:\SDFL`.
  - The LED board (837-15093-04 on COM10) through the game's `SerialPortAPI.dll`: its
    `serport_*` imports are the payload's (`mono_imports`), `led.rs` behind them; the game checks
    the board info's 16-bit receive buffer size big-endian (`WAL_LED_RXBUF_BE=1`: `00 CC`, else
    LED CONTROL BOARD BAD).
  - The printer: `chcusb.rs` `resolve_c300` (`C300usb.dll`, `C300FWDLusb.dll` through Mono): the
    C310 functions, `startpage` / `setPrintStandby` / `testCardFeed` with the C300's parameters
    (stdcall: their count matters), firmware versions from `StreamingAssets\Printer`.
  - The cameras (`kemono/camera.rs`): Unity's `WebCamTexture::get_devices` internal call
    (replaced at its `mono_add_internal_call`) lists two webcams; `QrCodeDecoder.IsCameraPlaying`
    is true; `QrCodeDecoder.SetDeviceNameFromPos` gives the card camera's decoder, as a code its
    thread decoded, the empty slot's `SDFL_POS_CARD` (the boot's camera check takes that webcam
    for the card camera, the other for the player's) or the next card printed this session.
    The printed cards' QR content is caught at `QrCodeUtil.CalcCRC7` (the encoder checksums the
    whole content before drawing it; the payload's CRC-7 is the game's) and kept in
    `Y:\kemono\cards`. A CameraCheck IL patch was refused by Mono (exception clauses).
  - The title server (`kemono/server.rs`, in amdaemon's ALL.Net server; `WAL_ALLS_TITLE_URI`
    `http://{allnet}/SDFL/`, the game appends `paradesv_arcade/<Command>.do`): no public server
    (ARTEMiS has none). Requests are `param=` the JSON obfuscated by `SGNFW.Http.Connection`
    (the JSON's MD5's first 4 bytes, the JSON XORed with their MD5, an MD5 trailer); answers plain
    JSON. ServerSetting (the game's default settings, the ranking from the players' best
    scores), CheckAlive, GetUserInfo (1: no player), LoginUser (126, logged in, for a new
    player: `UserNotExist` there returns to the attract), UpdateOrLogoutUser (the `UserInfo`
    document kept in `Y:\kemono\<Aime id>.json`), SendLog / SendPrintLog / GetPrintLog.
  - Entry: the agreement and player screens' yes is the green button (b3); the automatic Aime
    card waits 3 s (`WAL_ALLS_AUTO_CARD_DELAY_MS`).
  - Verified headless: power-on self test all GOOD but DB SERVER (no request reaches the title
    server during it; the game uses it fine afterwards), camera check, attract (free play), new Aime player (name entry, tutorial, card
    printed, saved), returning player, card scene, a battle. User (2026-11-16, desktop): "game
    100% working".

### 6.3m Sega Nu (`crates/payload-seganu`)

System `seganu`: Nu / Nu SX games linking Sega's amLib, whose "amy" layer talks to the AMEX
board's drivers instead of RingEdge's `mx*` devices (segatools' `common/amex` and
`common/platform`, public domain, were the reference; Project DIVA Arcade is its Nu example).
First game: Sonic Dash Extreme (SDBX, Nu SX `AAW0`, 2015, 32-bit Direct3D 9, portrait). The
payload is loaded by `wal-loader` (no driver DLL imported).

- Devices (`devices.rs`, IAT hooks: `CreateFileA/W`, `DeviceIoControl`, `CloseHandle`,
  `SetupDiGetClassDevsW` / `EnumDeviceInterfaces` / `GetDeviceInterfaceDetailW`): one device
  per AMEX interface class, its path ours. DS (`279a9f67`: the 32-byte board record, CRC-32,
  region, serial), EEPROM (`b7970f0c`, 8 KB) and SRAM (`741b5fca`, 512 KB) as files of the save
  folder (`sv/EEPROM.bin`, `sv/SRAM.bin`, the game's own overlapped reads and writes; version
  and `IOCTL_DISK_GET_DRIVE_GEOMETRY` answered), GPIO (`e9a26688`: DIP switches
  `WAL_SEGANU_DIPSW`, push switches test / service, LEDs), JVS (`db6bbb45`: payload-common's
  board on port `amex_jvs`, `CTL_CODE(0x8000, 0x802)` one packet each, `0x803` the sense line
  3 / 2, the bus reset completed with `STATUS_NO_DATA_DETECTED`). `\??\FddDriver`: the keychip
  (play counters, trace log, as alls' amdaemon). `\\.\sghwmonitor`: the CPU temperature.
- `HKLM\SYSTEM\SEGA\SystemProperty` written at start: keychip (`WAL_SEGANU_GAME_ID`,
  `WAL_SEGANU_PLATFORM_ID`, `WAL_SEGANU_REGION`, the machine's /24 as its network), `Static`
  (platform id, CPU temperature limits), `Master`, `mount` (Y: application data).
- Logs: `WAL_SEGANU_AMLOG` / `_LEVELS` (amLib's log function and module levels, as RingEdge's),
  `WAL_SEGANU_GAMELOG` (the game's printf-like log: Sonic Dash Extreme `0x2e2b20`, its
  managers' init only). Sonic Dash Extreme's amLib log: `0x1ddb60`, levels `0x76fa78,
  0x76fd08,0x770120,0x782ef0,0x7830ec,0x783128,0x783134,0x783bac,0x783bb0,0x788ac4,0x788ac8,
  0x78aac8,0x78af0c`.
- Sonic Dash Extreme: runs from the dump root (`WAL_SEGANU_CWD=..`, `game.bat`), Y: a dump
  folder. Its DirectInput blocked at boot on a synchronous read of Wine's virtual HID mouse:
  `WAL_DINPUT_DISABLE`. JVS: 24 general purpose outputs (none: error 6402 "JVS I/O board does
  not fulfill the game spec"); output 8 (byte 1, 0x01) is the ticket dispenser's motor, its
  notch sensor player 1's btn4 (byte 2, 0x40), its empty sensor btn2 (byte 1, 0x01; found in
  `TestMode_x86.exe`'s dispenser test: the switch words byte swapped per player, current at
  +0x964, rising edges at +0x968): `WAL_TYPEX_JVS_TICKETS=8,btn4` (payload-common's board:
  notch pulses at 10 tickets/s while the motor runs). Without pulses: TICKET JAM, kept in the
  backup (the next boots resume the payout and stop on it) until the RELEASE button. COM2 is
  the cabinet's lighting controller (a command per game state): absent. Display: its
  1080x1920 windowed device in a 9:16 borderless window (`WAL_WINDOW_SIZE=aspect`) with a
  1080x1920 back buffer (`WAL_D3D9_WINDOWED_SIZE`: sized from the window its 2D screens were
  cut) and `WAL_D3D9_KEEP_WINDOW` (the window, not shown yet at the device's creation, stays
  where it is instead of over the whole screen), in the dump's `bezel.png`
  (`WAL_BEZEL_FIT=1`, a 3:4 opening).
- Test menu: on TEST the game creates `C:\Users\AppUser\gametest` and exits (`game.bat` then
  runs `TestMode_x86.exe` and deletes the file). The marker goes to the save folder and its
  creation asks the launcher to relaunch with `exe=TestMode_x86.exe` (`WAL_SEGANU_TEST_EXE`);
  in the test menu the payload removes it and asks for the game's relaunch, so EXIT starts the
  game again (the cabinet's `game.bat` loop). The test menu accepts only a board with 4 analog
  channels at least ("JVSNode[0] does not satisfies function", then NO JVS NODE in its input
  test): `WAL_TYPEX_JVS_ANALOG_INPUTS=,,,` (declared, fixed). Its input test names the
  switches: the DASH button is START, btn1 the ticket RELEASE button (profile: `b1` start,
  `b2` release). Its amLib log: `0x2d760`, levels `0x770cc 0x770d0 0x77700 0x77708 0x8ad60
  0x8ad70 0x8ad78` (through `WAL_EXE_ENV`: the level list takes spaces there).
- Free play (`WAL_SEGANU_FREEPLAY`, else the common `WAL_FREEPLAY`; `seganu` is in the GUI's
  free play systems): amLib's credit record (backup record 1: EEPROM 0x40, copy 0x840, 0x50
  bytes, CRC-32 of the bytes after it) has the free play flag at +0x0A (the ALLS credit
  block's place; +0x08 = 1 gives error 1000 "Wrong Coin Setting"), set at each start. A blank
  backup makes the game copy the record from its default game data, used for that session:
  `WAL_SEGANU_FREEPLAY_DEFAULT=0x5a51da` sets the flag there too (amLib's own default,
  `0x5d2d10`, is not the one it uses). Verified: FREE PLAY from a blank backup, START alone
  starts a game; off: coins and credits again.

- Luigi's Mansion Arcade (SDCF, Nu `AAV0`, Capcom 2015, 64-bit Direct3D 11, two vacuum guns):
  the payload's 64-bit build (`wal_seganu64.dll`, started by `wal-loader64`: profile
  `payload_loader`), the game run from `exe\x64` (its data `..\..\DataGlobal`). The executable
  is packed by Capcom's protector (`.capcom0` / `.capcom1`): it decrypts the game's sections and
  fills its imports, then checks its environment and ends the process under Wine (exit code
  `0xFD605820`, also without the payload; the process list, the kernel modules and the parent's
  name made like Windows' did not pass it). Its first `NtQuerySystemInformation(
  SystemProcessInformation)` comes after the decryption: `unpack.rs` (`WAL_SEGANU_UNPACK=
  0x30fb70`) hooks ntdll's system call stub and, at that call, writes `WAL_SEGANU_UNPACK_PATCHES`
  (the five functions the protector replaced by jumps into its virtual machine, the calls to the
  first one, the data path string `..\..\DataGlobal\EN\Data\` it decrypts after its checks;
  found by comparing the decrypted memory with an unpacked executable) and calls the entry point
  on the protector's stack. Its exception tables stay encrypted (an exception would end the
  game). I/O board on COM1 (`lmaio.rs`, `WAL_SEGANU_LMAIO`, 115200 bauds, the firmware
  `LMAIO.bin` `game.bat` flashes): ASCII packets every 28 ms, the game's `/s CO: SW: SO: MO: ST:
  /e` (`CO:T,<n>`: the coins taken, repeated until the board reports none), the board's lines up
  to an ETX: `G1:<a1>,<b1>,<a2>,<b2>` the guns (a: x reading, 0x1000 start, 0x2000 action,
  0x4000 trigger, 0x8000 off the screen; b: y reading from the bottom, 0x8000 valid), `CO:` the
  coins, `SW:` three switch words (first: 0x4 test, 0x2 service), `ST:` the vacuum guns' board
  status (not 0: error 3002 "communication error (Poltergust board)"). The game maps the readings
  with the guns' calibration in its board object (`[[exe + 0x4f6c98]]` +0x5c..+0x68, x = (a -
  256 - min) / (max - min) * 1920, y = (1535 - b - 256 - min) / (max - min) * 1080), set to
  0..1024 at each answer (`WAL_SEGANU_LMAIO_OBJECT`): the readings span the picture. Start is the
  gun word's 0x1000 (a rising edge, the join check), the trigger also presses it. COM10 / COM2
  (its LED board, 45 RGB lamps, written only) is absent. Free play: the game writes amLib's credit
  record from its own coin settings (EEPROM record 0x1200, free play at +0x18):
  `WAL_SEGANU_FREEPLAY_BYTE=0x1218`, and in a blank backup the records of a set up one first
  (`WAL_SEGANU_FREEPLAY_RECORD`: its id record at 0x1f0 / 0x9f0, its default coin settings; else
  its first boot sets the backup up, free play off).
- Hatsune Miku Project DIVA Arcade Future Tone (SBZV 7.01.00, AAV0, `diva.exe` 64-bit OpenGL,
  the RingEdge Project DIVA Arcade's engine; `WAL_SEGANU_DIVA=1`, `diva.rs`, per segatools'
  `divahook`): its own ALL.Net client, AimeDB, billing and the local file server's broadcasts as
  KanColle Arcade's (`kancolle.rs`); the title server payload-common `divaserver.rs`, its players
  ARTEMiS' Future Tone handlers ported whole (`divaserver/future_tone.rs`, `sv\diva_ft.txt`);
  COM1 the Elo 2701 touch controller (payload-common `elo.rs`), COM10 the TN32 Aime reader
  (generation 1), COM11 the 837-15275 touch slider (32 cells streamed while scanning; the hands
  slide by themselves from the middle outwards while b5 / b6 are held, as segatools' divaio's
  automatic slides). Its NVIDIA assembly programs through payload-common `cg.rs` / `nvasm.rs`
  (moved from the RingEdge payload with `glscale.rs`, `elo.rs`, `divaserver`): its skinning's
  `!!NVvp5.0` programs read the bone matrices from an NV_parameter_buffer_object buffer
  (`BUFFER4 _mtxpal[] = { program.buffer[0] }`, absent in Mesa: the game's next `glGetError` took
  the error for its first render target's and crashed): rewritten as local parameters
  256..1023 (`nvasm::PALETTE_LOCAL`), the integer index converted from a float read as that float;
  the buffers bound to `GL_VERTEX_PROGRAM_PARAMETER_BUFFER_NV` kept by the payload (`glBindBuffer`,
  `glBufferData`, `glBufferSubData`, `glMapBuffer*`, `glBindBuffer{Base,Range,Offset}NV`,
  `glProgramBufferParameters*NV`; Wine's `wglGetProcAddress` gives the NV ones as NULL) and
  copied into the bound program's local parameters before a draw when changed. All 8140 programs
  of `rom/shader.farc` load in Mesa. Startup: the option data at `C:\Mount\Option` (`c_folders`,
  else EXTENDED DATA waits), the festival info's received flag (`0x140012fd0`, NET PARAM 5/6)
  and the closing time (`0x14020c990`) patched (profile `WAL_PATCHES`). Its sound: one WASAPI
  exclusive stream (44.1 kHz, 4 channels), played in shared mode (`WAL_WASAPI_SHARED`).

### 6.4 Batocera integration

A configgen generator (`windows-arcade-loader`, kept in the rgs Batocera tree, not in this
repository) runs `arcade-launcher run <rom> --root <emulator dir> --profile <es options>`:

* Emulator directory `/userdata/system/rgs/emulators/windows-arcade-loader`:
  `arcade-launcher`, `payloads/`, `systemprofiles/`, `launcher.yaml` (machine layer:
  `runners_dir: /userdata/system/wine/custom`, `runner: GE-Proton11-10-x86_64`,
  `payloads_dir: payloads`; template in `tools/batocera/launcher.yaml`). The Wine prefixes are
  created there. `tools/batocera/install.sh [DEST]` copies a build (and the profiles) into it.
* The GE-Proton runner (with the runner hotfixes) is copied to
  `/userdata/system/wine/custom/GE-Proton11-10-x86_64`: Batocera's own Wine builds lack them.
* Roms: the dump directory's `<gameid>.windowsloader` file (ES extension `.windowsloader`), or
  the dump as a `.squashfs` image: configgen mounts it with a writable overlay
  (`writesToRom`, kept in `/userdata/saves/<system>/<image>`) and hands the mounted directory.
* ES options (`es_features_windowsarcadeloader.cfg`): rotation (`reshade`), renderer (`dxvk`),
  mouse as gun (`input.guns_mouse`), keyboard (`input.keyboard_enabled`), keep aspect ratio
  (`env.WAL_KEEP_ASPECT_RATIO`), crosshairs (`env.WAL_CROSSHAIR`, the common crosshair option),
  free play (`env.WAL_FREEPLAY`, §6.6).
  Only the options set in
  ES are written to the `--profile` layer (merged last), so a game's own value stays otherwise.
* Hotkey exit runs `pkill -TERM -x arcade-launcher` (the launcher stops the game on SIGTERM).

### 6.5 Common crosshair option (`WAL_CROSSHAIR`)

One option for every game able to show the players' crosshairs: `env.WAL_CROSSHAIR` (`1`/`0`).
A game profile setting it declares the game able to, with its default; the payloads read it
through `wal_payload_common::crosshairs(default)`. The GUI's Options tab gets a "Common" group
with a Crosshairs checkbox for these games (`Profile::add_common_options`, unless the profile
declares the key itself, e.g. as "Touch pointer"); Batocera's CROSSHAIRS (ES) writes it in the
`--profile` layer. Games: Point Blank X (the game's own crosshairs, default on), Gashaaaan,
Gashaaaan Refill! (konami `crosshair.rs` overlay, on), Elevator Action Death Parade (the dump's
`P1.png`/`P2.png`, off), and the touch pointers of Winning Eleven 2012, Yu-Gi-Oh! DT6, Steel
Chronicle (on). A new game: set `WAL_CROSSHAIR` in its profile's `env` and read it with
`crosshairs()` in the payload.

### 6.6 Common free play option (`WAL_FREEPLAY`)

`WAL_FREEPLAY` (`1` / `0`; `defaults.yaml`: `1`) makes the games start without coins where the
system's payload can set it: `wal_payload_common::free_play(<system variable>)` answers the
system's own variable when set (`WAL_APM3_FREEPLAY`, `WAL_KONAMI_FREEPLAY`,
`WAL_SEGASHELL_FREEPLAY`, `WAL_EUROPAR_FREEPLAY`, `WAL_UNIS_FREEPLAY`, `WAL_NAMCOES3_FREEPLAY`: a
profile's own option wins), else `WAL_FREEPLAY`, else none (the game's setting kept). Used by
apm3 (`Credit_isFreePlay`), Konami (ARK settings, Bishi Bashi's system), Sega Shell
(`Credit/Freeplay`), Europa-R (`FreePlay`), UNIS (Qumo's `Free_Play`, After Dark) and the WMMT5
terminal. The GUI shows it in the Common options of these systems' games
(`config::FREEPLAY_SYSTEMS`); Batocera's FREE PLAY (`wal_freeplay`) writes it.

### 6.7 Common volume option (`WAL_VOLUME`)

`WAL_VOLUME` (0 to 100 percent; `defaults.yaml`: `100`) is the game's sound level, for every
game: payload-common's `volume.rs` sets the process's default audio session volume (mmdevapi's
`IAudioSessionManager::GetSimpleAudioVolume(GUID_NULL)` -> `ISimpleAudioVolume::SetMasterVolume`,
from a thread at the payload's start; under 100 only). Wine applies it to every stream of the
session (DirectSound and the DirectShow renderer on it, XAudio2, WASAPI) before the sound
leaves the process: the stream's volume in the sound server stays at 100%. A profile sets its
default (After Dark: 60); the GUI shows it in every game's Common options
(`config::VOLUME_ENV`).

### 6.8 Cabinet link across PCs (`WAL_LINK`, payload-common `link.rs`)

Cabinets of a linked game (races between cabinets) on other PCs of the network, each running
the game through the launcher. Off by default (`WAL_LINK` `0`: the game alone, as before, no
hook); a game able to link sets `WAL_LINK: "0"` in its profile `env`, which gives it the GUI's
Common options "Cabinet link", "Cabinet number" (`WAL_CABINET`, `auto` by default:
`defaults.yaml`) and "Master cabinet IP" (`WAL_LINK_MASTER`, empty) (`config::LINK_ENV`); a game
that reads the cabinets' count at its start, before the others have joined, also sets
`WAL_LINK_CABINETS` (its default, 2: "Cabinets in the link", `link::cabinets`).

* **Finding each other.** Starting (`link::init`, from `DllMain`), a cabinet listens 3 s for a
  master of its game (`WAL_GAME_ID`) announcing itself (UDP broadcast `WALLINK1 A <game> <address
  or ->` to port 33791 every half second, a socket with `SO_REUSEADDR`: several cabinets of a PC
  hear it). None heard: it is the master, cabinet 1, and announces itself. One heard: it joins it
  (`WALLINK1 J <game> <number asked, 0 any>` to the master's UDP port 33790, every second); the
  master gives it a number (the one asked for when free, else the first free from 2; a PC joining
  again keeps its own) and answers with the table (`WALLINK1 T you=<k> 2=<address> ...`, the
  cabinets' addresses as the master saw them). `WAL_CABINET` 1 makes the cabinet the master
  without listening, 2..8 joins as that number; `WAL_LINK_MASTER` names the master instead of its
  announcements (a network that does not pass broadcasts). A cabinet's address is the card the
  route to the master takes; `WAL_LINK_ADDRESS` (no GUI) names another one: loopback addresses for
  two instances on one PC (a test). A master started after a cabinet is found later; the
  cabinet's number stays 2 then (the game read it already).
* **The game's sockets** (its executable's `ws2_32` / `wsock32` imports, by name or by number,
  `iphlpapi`): a broadcast (`x.x.x.255`) or a multicast datagram (`sendto`, `WSASendTo`) goes to
  each cabinet's PC, its own too, one datagram each; the PC's cards (`SIO_GET_INTERFACE_LIST`,
  `GetAdaptersInfo`, `GetAdaptersAddresses`) are the card of its address (and the loopback),
  `gethostbyname` of its own name that address alone; `link::virtual_net` makes a game's own
  cabinet addresses (`net.(first + k - 1)`) the PCs both ways (`bind`, `connect`, `recvfrom`,
  `accept`, `getpeername`); `link::name_is_address` makes `gethostname` the address. The game's
  ports under 1024 (Showdown's 1000 / 1001: a user's process cannot bind them on Linux) are
  40000 + port on the network, on every cabinet, translated back in what the game sees
  (`getsockname`, the peers). With loopback addresses the game's binds to every address are made
  the cabinet's own, an unbound socket is bound to it before its first `sendto` / `connect` (the
  system would send from 127.0.0.1: Ford Racing's race search, its host answering there), the
  loopback card is left out, another cabinet's address cannot be bound, and the game's
  connections to 127.0.0.1 on a payload server's port go to its own address, where that server
  listens (`link::local_server(port)`: segashell's Shell on 18888, RingEdge's PCP services; else
  both games reached the first instance's). The log notes the first datagrams with each cabinet, the
  unicast datagrams to other addresses, and every 10 s the datagrams counted with each cabinet.
* **Ford Racing Full Blown** (europar, `settings.rs`): its own protocol (`SEGA_PROTOCOL_*`,
  broadcasts to ports 53001..53003, its card by `SIO_GET_INTERFACE_LIST`), then Netmat's race
  session (a search on its broadcast port, the host on 54002 / 55002). `CabinetPostion`
  (`data/GameSettings.ini`) is the link's cabinet number. Verified with two instances on one PC
  (127.0.0.2 / 127.0.0.3, the second found the first in 40 ms): MULTIPLAYER, each cabinet's
  car seen on the other's screen ("Plyr 2" ahead of player 1), about 75 datagrams per 10 s each
  way during the race.
* **SEGA Rally 3** (europar): Demonware's LAN play (`WSOCK32.dll` by number: the cabinets find
  each other by a broadcast to UDP 50000, then a session on UDP 3074 and TCP 8086, the PC's card
  by `GetAdaptersInfo`); `[Network] CabinetID` of `ShellData.ini` is the link's number (the dump's
  2 kept alone). Verified with two instances: "Quick Race - 1 or 2 Players" (the mode after
  Championship), "WAITING FOR CHALLENGER" / "WAITING FOR PLAYERS", the menus' countdowns the
  same, one 6-car race (5/6 and 6/6, the same clock, each car on the other's screen).
* **GRID** (europar, `grid.rs`): Codemasters' party (searches broadcast to UDP 12001, the party on
  TCP 7343, the race on 7342; its address the first of `gethostbyname` of the PC's name);
  `[Network] CabinetID` is the link's number. Its discovery server answers a search only when the
  search's territory and track pack are its own: its own read as none (`0xFFFFFFFF`), the
  searches' 0, no answer (each cabinet raced alone); linked, its poll (`0xA6CA40`, 1.1's
  prologue checked, a detour) makes them 0 first. Verified with two instances: WAIT TO START
  MULTIPLAYER, MULTIPLAYER WAITING FOR CHALLENGERS, name entry together, one race (6/6 and 5/6),
  about 600 datagrams per 10 s each way.
* **DiRT Showdown** (segashell, `settings.rs`): `[Network] CabinetID` of `ShellData.ini` is the
  link's number; its card by `GetAdaptersAddresses`, discovery broadcast to UDP 1240, the link on
  TCP / UDP 1001 (41001 on the network), the session on 1000 / 1250. Verified with two
  instances (coins inserted: the profile's free play is off): CHALLENGE AVAILABLE on one while the
  other waits for challengers, name entry together, the event vote, both players on the vehicle
  choice, one Demolition event (the same clock, each its own position and score).
* **Daytona Championship USA**, both editions (europar, `daytona.rs`, `settings.rs`): its
  cabinets on 192.168.1.0/24, written in its code: its address the last byte of
  `gethostbyname(gethostname())` (now the game's own address of a `virtual_net`, `getsockname` too),
  cabinet 1 (`CabinetID`, the link's number; `NumCabinets`, `WAL_LINK_CABINETS`) the main PC trying
  .1 to .8 on TCP 26000, then a heart beat, the ranking (TCP 5888) and a broadcast; 192.168.1.k is
  cabinet k's PC. The link sends the players' camera pictures: without a camera each cabinet drops
  the other after "commLink OK", and the profiles keep Wine's video capture away from the game:
  linked, `cv::VideoCapture::VideoCapture(int)` (OpenCV 2.4 in the program, 0x642df0 / NSE
  0x6484f0, the builds told by their time stamps) makes the payload's camera, open, its frames a
  black 320x240 picture. The Shell's TCP service listens on `link::local_server`. Verified with
  two instances of each edition: the network test GOOD, "2/2 READY", the track vote, one race
  (each car on the other's screen, 2/2 and 1/2), about 360 datagrams per 10 s each way.
* **Mario Kart Arcade GP DX** (namcoes3x, 32-bit): each cabinet broadcasts "MK3" 0x12 0x10, its
  mode, group and PCB-ID less one to UDP 20199 every 10 s; a cabinet heard joins, its packets to
  UDP 20100 + group. Cabinet k is 192.168.112.(10 + k) (`link::virtual_net`; the cabinet network's
  fakes, `netlog.rs`, the AMCUS cabinet config's address, PCB id and dongle serial follow the
  cabinet's number; the link's card lists now give the game's own address of its network). Its
  PCB-ID (test menu ゲーム設定 → 基板ID, each cabinet its own: two alike stop on E24-03
  "duplicate PCB-ID") is held at the link's number in 1.18.16's settings (`[[[0xec2a08] + 0x190]
  + 0x34] + 0x70`, PCB-ID less one, read into its link's own index `0xa7af18`); 1.10's is not
  known (its test menu). Verified with two 1.18.16 instances: LOCAL NETWORK CHECK LINK OK, the
  attract in sync ("Versus can be played with 2 players"), b2 on both: "Waiting for other
  players", a four-kart race (the two cabinets' Marios, Yoshi and Luigi), 350 to 700 datagrams
  per 10 s each way.
* **Battle Gear 4**, first edition and Tuned / Tuned Pro (typex, `bg4link.rs`): each cabinet
  broadcasts its state (UDP 8821, every frame), must hear its own, and opens TCP 9573 to the
  others' addresses read in those packets. Its MACHINE NO (the test menu's NETWORK SETTING,
  `D:\config.bin`) is the link's number, set after each read of its settings (Tuned `0x51c980`,
  the first edition `0x4e4870`, a detour, `patches::detour`, the known builds checked). Verified
  with two Tuned instances: the menus waiting for the others, the starting grid with PL 2, one
  race (PL.2 marked on cabinet 1's screen), about 600 datagrams per 10 s each way.
* **Chase H.Q. 2** (typex, `chq2link.rs`): Microsoft's DirectPlay (`dpnet.dll`, the profile's
  `directplay`), 2 cabinets, UDP 13400. Its network ID (bits 17-18 of its settings word
  `0x170bf28`) chooses at its network check (`0x465bf0`): 0 hosts, the others connect to
  `chq2.ini`'s HOSTADDR. Linked (detours, the known build checked): LINKHOST (its number reader
  `0x401fa0`) 1 on cabinet 1 alone, HOSTADDR (its text reader `0x401f30`) cabinet 1's PC, the
  network ID the cabinet's number less one; DirectPlay's own sockets are the link's once it
  loads (`link::hook_module_when_loaded`, its `GetProcAddress` of the PC's cards' functions too:
  else it bound every card of the PC). Verified with two instances: "2-PLAYERS CAN COMPETE" in
  the attract, the start pressed together: the head-to-head rule, YOU 0-0 RIVAL, the rival marked,
  the same clock.
* **D1GP Arcade** (typex, `d1gplink.rs`): Microsoft's DirectPlay, 2 cabinets, UDP 55555, the
  client finding the host by a broadcast. Alone the profile's patches keep its link task from
  hosting (0x84dd0, 0x855b3, 0x856f0); linked they are undone, and who hosts is the link's: its
  CONNECTION METHOD (`0x629086`, 0 HOST / 1 CLIENT) set after each read of its settings
  (`0x4a4120`) and their factory values (`0x4a3fa0`), and held (Mode Select offers LINK BATTLE
  when the other cabinet announces the other method), the jump to the client's search
  (`0x484cb9`) never taken on cabinet 1, always on cabinet 2, whose own port is left to
  DirectPlay (`0x484b6e`); DirectPlay is loaded and hooked by the payload first (its card
  functions are looked up as it starts). Verified with two instances: "Connection : SUCCESS",
  Mode Select — Battle, Town Race, two cars at the start, Order 1/2 and 2/2.
* **Valve Limit R** (typex, `vlrlink.rs`): Microsoft's DirectPlay (now the profile's
  `directplay`: wine's host is a stub; alone it plays the same), 4 cabinets, UDP 13400. Its
  NETWORK-ID (bits 20-22 of `0x581e40`, less one) chooses: 1 hosts, the others connect to
  192.168.64.100 (the odd ones then .102), written in its code. Linked, the NETWORK-ID is the
  cabinet's number after each read of its settings (`0x40afb0`), those addresses the PCs of
  cabinets 1 and 3 (the game told by that code, as other Type X games are `launcher.exe` too).
  Verified with two instances: "2-PLAYER GAME AVAILABLE", the race started together.
* **Wacky Races** (typex, `wackylink.rs`): Microsoft's DirectPlay (now the profile's
  `directplay`), up to 4 cabinets, UDP 13405. Its network ID (`wr.ini`'s LINKID, else the test
  menu's NETWORK-ID, less one): 0 hosts, the others connect to HOSTADDR. Linked, LINKID (its
  number reader `0x403390`) is the cabinet's number less one and HOSTADDR (its text reader
  `0x403320`) cabinet 1's PC. Verified with two instances: "2 PLAYER LINK-PLAY AVAILABLE", the
  other's car RESERVED at car select, one race (2P marked on cabinet 1's screen).
* **GTI Club: Supermini Festa!** (konami, `gti_club.rs`): a broadcast to 255.255.255.255, the
  cabinets' lobby, its address from the PC's cards (`GetAdaptersInfo`), UDP 50002 / 50006. Each
  cabinet needs its own CABINET ID (NETWORK OPTIONS; "THE DUPLICATED CABINET ID EXISTS", error
  5551, otherwise): linked, the live network settings' CABINET ID (`0x33209a4`, the shown number
  less one, the block at `0x332099c` copied at each use) is held at the cabinet's number.
  Verified with two instances: MATCHING / STORE "2 players", the same race with two COM cars,
  each car seen on the other's screen. (A fresh image's first boot shows backup data error 5514:
  the next boot plays.)
* **Wasteland Racers 2071** (arcadepc, `lib.rs`'s `sdc2` board): the host elected by UDP
  broadcasts on 2070 (the lowest address hosts), the race in DirectPlay 8 (now the profile's
  `directplay`: alone it plays the same, checked), joined by the host's PC name. Linked, the
  election's address is 255.255.255.255 again (alone the profile's 127.0.0.1, `0x2fd0b8`), the
  PC name the cabinet's address (`link::name_is_address`), DirectPlay's sockets the link's.
  Verified with two instances: STARTING SERVER / "You joined a multiplayer game", the same
  track, the race 1st and 2nd.
* **Crazy Ride** (unis, `usbplugins.rs`): the matching screen (shown only when
  `Setting_System`'s `bEnableOnline` is true; the file is missing in the dump) opens
  `Plugins\McastUDP.dll`'s sockets: UDP 8888 and its group 234.2.2.1, then TCP 4399. Linked,
  `IniFile.dll`'s `BIND_ReadInI_WChar` reads `bEnableOnline` true, `BIND_ICMPPing` (the start's
  ping, which the game waits for) answers 1 ms, and McastUDP.dll's sockets are the link's from
  the game's first lookup in it. Verified with two instances: "Searching for other players",
  "Linking succeed", TCP connected both ways, the race started together.
* **Storm Racer G** (wahlap): its cabinets found on its multicast group (`racing.cfg`'s
  234.7.7.7, UDP 5002, its card the lowest metric of `GetAdaptersAddresses`), then TCP 5001 to
  the host: the link's sockets (the multicast to each cabinet's PC), nothing else. Verified with
  two instances: TCP connected, both cars in the lobby, one race of 20, 20/20 and 19/20.
* **Storm Rider** (wahlap), up to 4 bikes: a broadcast on UDP 9000, its address from
  `gethostbyname` of the PC's name, then TCP 5001 / UDP 5002; the first to start a race serves
  it, the others join (start on the second cabinet during the first's track select). The link's
  sockets, nothing else. Verified with two instances: NEW CHALLENGER, WAITING OTHER PLAYERS 1P /
  2P, one race (12/12 and 11/12, the other's bike marked).
* **Wangan Midnight Maximum Tune 5 / 5DX / 5DX+ / 6 / 6R / 6RR** (namcoes3, `wmmt5.rs`): the
  cabinets announce themselves to the store group 225.0.0.1:50765 (overlapped `WSASendTo`) and
  count each other by board ID (`setting.lua`'s `mPcbId`, the second byte), their own
  announcement included. Linked, cabinet k is 192.168.92.(10 + k) for the game (its card in
  `GetIpAddrTable`, link.rs), its announcements go to every cabinet (alone: the loopback), its
  board ID is k - 1 (both drives' `setting.lua.gz` rewritten at the start), its dongle serial's
  last digit plus k - 1 (HASP memory, the auth daemon's cabinet config, 6R's USB key: "Duplicate
  Board ID error" / E1905 otherwise); the emulated terminal sends to the cabinet's address and
  the built-in servers listen on `link::local_server`. Instances on one PC: the game's UDP
  socket connected to 8.8.8.8 (to learn its card) is connected to the cabinet's own address.
  Verified with two instances: 5, "1P/2P play available", 乱入歓迎 (VS welcome) on cabinet 1,
  店内乱入対戦しますか？ YES on cabinet 2, the VS screen, the race 1/2 and 2/2 (GUEST marked);
  6RR, both in the attract, "1P/2P play available". 5DX, 5DX+, 6, 6R: the same code, not run
  linked.
* **K.O. Drive** (ringedge, `kodrive.rs`): Sega's link library (UDP 11882, POWER-ON NETWORK
  TEST): node i of TOTAL MACHINE n in group g is 192.168.99.(1 + i + 6 (g + 2 (3 n - 6))). Its LINK
  ID, TOTAL MACHINE and GROUP ID (its test menu's) are read by three functions (`0x4885C0`,
  `0x4885D0`, `0x4885F0`, the known build checked): linked, they answer the cabinet's number less
  one (LINK ID 0 leads the race), `WAL_LINK_CABINETS` (2 to 6) and group A; its 192.168.99
  addresses are the cabinets' PCs, amNetwork gives it its own and a static address
  (`dhcp_status` 0, `pcp::set_game_link_address`; 3, the DHCP's, is "Error 8002 Network setting
  error (SYSTEM)"). Verified with
  two instances: the network test GOOD on both, MULTI PLAY AVAILABLE, track and car chosen
  together, one race (each car marked RIVAL on the other's screen, the same clock, 8/8 and 7/8),
  about 300 frames per 10 s each way. Its one button (START / WEAPON) is the JVS board's button 1:
  the profile's start presses it too (`native_map`), the game never started from the start bit.
* **Sega Racing Classic** (ringedge, `racingclassic.rs`): Sega's comm library (UDP only): node k
  (MAIN 0, a SUB its CAR NUMBER less one) is 192.168.75.(1 + k); the SUBs write to MAIN's UDP
  26666, MAIN answers with the nodes' addresses, then each sends its frames to every node's UDP
  26665. Its test menu's GAME ASSIGNMENTS (START UP MODE, CAR NUMBER, TOTAL NODES) are options of
  its settings object (`0x834dd8`, a slot per option, each option's method 1 its stored choice,
  an index in its table of values; the known build checked): linked, those three get a copy of
  their method table whose method 1 returns the choice of the link's value (cabinet 1 MAIN of
  `WAL_LINK_CABINETS` nodes, 2 to 4, the others SUB, CAR NUMBER their number), so every reader
  (the startup screen, the network, the test menu) sees them; its 192.168.75 addresses are the
  cabinets' PCs, amNetwork gives it its own and a static address. Verified with two instances:
  one race of two (2nd / 2 and 1st / 2 in turn), the results 2nd and 1st, about 600 frames per
  10 s each way.
* **Sonic & Sega All-Stars Racing** (ringedge, `ssasr.rs`): UDP only (its sync on 47616 / 47872
  broadcast to its network, its match presence to 255.255.255.255:48879), from the address
  amNetwork gives it (linked: the cabinet's link address, `pcp.rs`), else, a loopback one being
  refused, its backup 192.168.88.<CABINET ID> (`0x416e48`, its test menu's setting, each cabinet
  its own): linked, the backup is the link's number (the setting made it too, the known build
  checked) and 192.168.88.k is cabinet k's PC. Verified with two instances (the start pressed
  once both were in attract): racer select, the course vote ("WAITING FOR ENTRIES"), one race on
  the same clock (8/8 and 7/8), about 510 datagrams per 10 s each way.
* Two instances of one SquashFS image on a PC share its mount point
  (`/run/user/<uid>/wal-squashfs/<image name>`): the second one breaks the first. A test links
  two names of the image (symbolic links), each with its own `prefix:` and `squashfs_saves:`.

### 6.9 Network outputs (`WAL_OUTPUTS`, payload-common `outputs.rs`, launcher `net_outputs.rs`)

The cabinet's outputs for MAMEHooker, BackForceFeeder or any tool reading MAME's network outputs,
without a plugin in the game (the protocol of njz3's windowsloader, linuxloader and U-Shoot:
MAME's). As with force feedback the payload only reports values; the launcher, a Linux program,
is the server. Common options (every game, `defaults.yaml`): `WAL_OUTPUTS` (`0`: off),
`WAL_OUTPUTS_PORT` (`8000`); `WAL_OUTPUTS_NAME` (a profile's own) the game's name for the tools,
else the profile's file name (`sega-racing-classic`).

* Payload (`outputs::set` / `pulse` / `gpo` / `lamps` / `drive`): each value sent to the launcher
  by its MAME name when it changes (protocol kind 6), every known one again when the payload
  (re)connects; nothing kept or sent with the option off.
* Launcher: a TCP server on `0.0.0.0:WAL_OUTPUTS_PORT` sends each client `name = value\r` lines,
  `mame_start = <game>\r` and every known value when it connects, `mame_stop = 1\r` when the
  game ends; one UDP datagram `mame_start = <game>\rtcp = <port>\r` to 127.0.0.1:8001 at the
  start. Player 1's constant force (`FFB_CONSTANT`) also goes out as a Sega servo board's frames
  on `RawDrive` (80 00 01, 81 7F 7F, 83 7F 00 once, then 84 the torque: 0x80 - force × 127,
  the checksum the three bytes' sum & 0x7F; no torque at the end), unless the game sends a
  drive board's own bytes.
* Unity games through the board the payload emulates, the commands named after the U-Shoot
  plugins' patches of the game's I/O class: Top Gun's SY Fire board (`topgun.rs`: 10 the screen
  side light's mode, 12 the key lights, 13 the gift light, 8 the prize doors, 5 tickets; the
  shot the board reports, the game's `OnFire`, `P1_CtmRecoil`).
* The JX board games (`jxboard.rs`): the PC's command 1 (`PortManager.SendControlCmdInfo`: 24
  output bits, four blink pairs, four motor speeds), named after the game's PortManager callers
  and the U-Shoot plugins: Mech Dinosaur (0-3 the water guns, 10-13 the bonus weapon lamps, 14
  the seat shaker, 16-18 the bonus / water level / waterfall lamps, the motors its ball guns:
  `P1_BallShooter`), Wisdom Zombies (0-3 / 4-6 the small / big water guns, 10-13 the gun
  motors), Top Gun 2 (11 the cabinet lamp, 17 / 18 the guns' lamps); a blinking pair a start
  lamp.
* The gameport board games (`gameport.rs`: Mech Tornado, Fire Hero): its `Set<name>(dll,
  value)` outputs, each to a name (start and player lamps, light belts, gun motors, chair
  shakers, water guns and rotating motors, pump, atomizers).
* The Kaboom Adrio board games (`payload-adrenaline` `adrio.rs`: Tomb Raider, Rabbids Hollywood,
  Rampage, Spider-Man): `SetMotorPwmDutyCycle(motor, duty, ms)` (0..3 each player's big gun
  motor `P1_GunRecoil`, 4..7 its small one `P1_GunMotor`, either `P1_CtmRecoil`, for its
  duration), `Set` / `ClrPlayerButtonLight` (the start lights' bit mask: `P1_LmpStart`...).
* Unity games read in their managed state (`mono::array_items`, the static roots the U-Shoot
  plugins read): Wild West Shoot Out and Galaxy Rangers, the same engine (`gun_outputs.rs`'s
  `game_data_players`: `GameData.playerData`, while `playing` a recoil each `shootNum`
  increase, `P1_Damaged` when `life` goes down (Galaxy Rangers' a float), the coins), Dino Invasion
  (`shunxiang.rs`: `game_players.my_static_game_players.mysubs`, an `ArrayList` of
  `game_player`: while `my_is_user` a recoil each time `mybullet_count` goes down, the coins),
  Mission: Impossible (`mig.rs`: a prefix of `PlayerGunBase.Shoot`, `Mono::prefix`: the
  compiled method's first whole instructions, Mono's x86-64 prologue, moved to a trampoline that
  calls the payload's function with the instance first, its argument registers kept; the gun's
  `Pid` the player).
* The network outputs' game name (`mame_start`, the tools' per game settings): DemulShooter's
  short ROM name in the gun games' profiles (`WAL_OUTPUTS_NAME`: `le3`, `hmuseum`, `sgg`,
  `tsr`...), U-Shoot's for its own games (`topgun`, `marss`, `dino`...), so MAMEHooker's `.ini`
  made for them load as they are.
* The UNIS gun cabinets (`usbplugins.rs`: Raccoon Rampage, Elevator Action Invasion):
  `UsbPluginsDll.dll`'s `BIND_SetGunShock(player, on)` (player from 0: `P1_GunRecoil`,
  `P1_CtmRecoil`) and `BIND_SetGunShakeVal(player, level)` (`P1_GunMotor`) wrapped, sent, then
  the DLL's own.
* Point Blank X (`payload-namcoes3x` `bnusio.rs`, its USIO): `usio_SetGout` 15 / 16 the start
  LEDs, 9 / 10 the guns' LEDs, 5 / 6 the old guns' recoil; `gun_StrikeOnce(player)` the new
  guns' recoil (`P1_GunRecoil`, `P1_CtmRecoil`).
* Happy Water Sprite II (`commking.rs`): the game's board commands (its `CommCMD` classes): 8
  a water gun, 16 a big gun, 9 the pump, 4 a ticket feeder, 13 the key LEDs (keys 0 / 1 the
  start buttons), 17 the game LED, 12 the effect LED, 33 the seat's vibration.
* Top Gun 2 (`jxcamera.rs`): `BlasterWeapon.Fire` (the U-Shoot plugin's) a Mono prefix: a
  recoil for the weapon's `_PlayerID` while `_isEnabled` (its lamps: the JX board's frames).
  The camera thread attaches to Mono once the game's assembly is loaded: attached while Mono
  still started, it aborted the game (Unity's crash dialog, the camera guns never replaced).
* Elevator Action Invasion (`usbplugins.rs`, the DLL's functions wrapped, watched in a game):
  `BIND_SetLightVal(p1, p2)` the start lamps, `BIND_SetGameLightVal(pattern, ..)` the cabinet
  lights' pattern (`GameLight`), `BIND_SetShakeFloorVal(level)` the floor shaker
  (`FloorShake`, -1 off: 0); its USB guns recoil on their own (`BIND_SetGunShakeVal` stays 0):
  a recoil at each trigger pull.
* Drakon: Realm Keepers (`drakon.rs`, IL2CPP: U-Shoot's plugin's hooks as prefixes,
  `mono::prefix_at` on the methods' native code, MSVC prologues): `Turret.FireBullet` a bullet
  (the turret's `arcadePlayer.id`: `P1_CtmRecoil`), `HudWindow.OnPlayerHitByEnemy(_, player)` a
  hit; the turrets' fire breath (the flamethrower: `P1_GunMotor`), the two static flags
  `get_FireBreathEnabled` reads (found in its code).
* Zombie Crisis (`zombiecrisis.rs`, the `GamePort` object's slots watched in a game): 25 / 26
  the start lamps, 45 / 46 the guns' recoil (called each frame: the custom recoil as one
  turns on).
* Dream Hunting (`dreamhunting.rs`): the board only talks, the game sends it nothing: a recoil
  (`P1_CtmRecoil`) with each shot's position the payload sends (a bullet the game spends; the
  title's and menus' selections too).
* Polar Wars (`unrealio.rs`): the PC's 32 output bits (bytes 13..16, the game's `GameOutput`s):
  the start lamps, each gun's vibration low / high (the custom recoil as it starts), its water
  pressure low / high, the water spray.
* Luigi's Mansion Arcade (`lmaio.rs`): the game's packet's `SW:` (the start lamps), `MO:` (the
  vacuum guns' motors: 1 while sucking, 5 at an event; the custom recoil as one starts), `SO:`
  (the solenoids, never set in the game seen).
* Action Deka (`deka.rs`, `gdki.rs`): the EZ-USB lamp function (`0x482b20`: bits 24 / 25 the
  start lamps), the GDKI hand controllers' outputs (device 7 + 2 × player + hand, channels 0 /
  1 / 2 the LED's red, green, blue, 5 the vibration, levels 0..255), named after the operator
  menu's lamp and mechanism checks.
* After Dark 1.1 / 2.3 (`afterdark.rs`): the PC's serial frames' byte 2: bit 0 / 1 the guns'
  vibration on each shot (`P1_GunMotor`, the custom recoil as it starts), 0x04 / 0x08 the
  start lamps; the byte as `RawLamps` (0x20, 0x40 unknown).
* Wicked Tuna (`wickedtuna.rs`, `exIO_SendCmd`'s 26 bytes as `IOBoardControler` builds them):
  byte 2 the ground and border lights and each rod's hook button lamp; per rod the reel's and
  rod's resistance, the rod shaker and its sound shake, the tickets to pay; byte 23 the
  cabinet's sound shake.
* Far Cry Paradise Lost (`farcry.rs`, DemulShooter's caves in the same build as stubs): the
  players joining and leaving (start lamps blinking until then), the life (a hit when it goes
  down), the guns' kill LEDs, the guns' rumble (each shot and grenade: the gun motor and the
  custom recoil).
* Friction (`vsioboard.rs`): the game's data [+0x145088] + 0x28 as DemulShooter reads it: each
  gun's player, playing, life and ammo (a recoil when it goes down, a hit when the life does),
  the start lamps blinking until playing.
* Aliens Extermination (`aliens.rs`, the dump's `aliens.exe`: DemulShooter's dehasped build
  with a few bytes patched, its addresses): the guns' recoil bits, the ammo LEDs; its cave as
  a stub where the game sets its output bits (a recoil each, the custom recoil); in a game the
  players' life (a hit when it goes down) and ammo, the start lamps blinking until playing; the
  credits.
* Block King Ball Shooter (typex `gun_outputs.rs`, 1.05: DemulShooter's addresses hold in this
  build too): the lamps' bytes (start lamps and the cannon's button, dimmed: their brightness;
  the cannon's red, green, blue), the credits.
* Mobile Suit Gundam Spirits of Zeon (typex `gun_outputs.rs`, the patched I/O 1.01 build both
  dumps run): start lamps and gun motors in its output bytes; DemulShooter's caves as stubs:
  the gun rumble calls (the player their first argument) of the shots (recoil) and of a hit
  (damage), the weapon's ammo and the life copied where the game reads them.
* Hot Shots Fire Rescue (`uaf.rs`): DemulShooter's code caves in the same `GameAssembly.dll`
  as stubs: `UAF_ControlManager.OpenLight` / `CloseLight` the lamps (2 blinking, 100 ms),
  the seat and cannon shakers, the water mist, `SgPlayer.PlayEffectHitted` the hits (while
  playing), the managers' instances: the coins, the water pumps (big and small guns).
* Skull of Shadow (`boys.rs`): the PC's HID reports (a report id, then the `TopUart.ini`
  `Write` places): bytes 12..15 each gun's shaker motor (`MotorShakeGun<n>`: `P1_GunMotor`,
  `P1_CtmRecoil` while it runs).
* Mars Sortie (`marssortie.rs`): `MRCQ.Hardware.SetOutputKey(name, on)` / `GetOutputKey(name)`
  replaced (the state kept by the payload: the absent board's bytes were all it fed): `fire01`..
  `fire04` each station's recoil, `start01`..`04` its start lamp, `flashLight`, the rest by name.
* The dumps carrying DemulShooter's own BepInEx plugin (Quick Shot, DCOP): its output packets
  (`u32` length, header 2, the payload) decoded by `demul.rs` (`dcop.rs`'s plugin client too),
  the game told by the payload's size: 13 bytes Top Gun's plugin (`ToByteArray`: playing,
  recoil, ammo, credits, prize doors, key / screen side / gift lights, ticket motor), 9 bytes
  DCOP's (its fields by name: direct hit, green test light, gun light, recoil, ammo, life,
  police light bar, red light, white strobe).
* Games read in memory (DemulShooter's outputs, `outputs::mem` / `poll` / `Falling`): only for
  the builds DemulShooter knows (its `_KnownMd5Prints`, compared with the dumps' executables);
  its `Ctm` outputs are computed from the game's state (`P1_CtmRecoil` when the ammo goes down,
  `P1_Damaged` when the life does), its plugin based games (Unity: Mech Tornado, Wild West
  Shoot Out, Point Blank X) not ported.
* Pulses as DemulShooter's (its `AsyncGameOutput`): `P1_CtmRecoil` and `P1_Damaged` are events,
  any value but 0 a pulse (1, then 0), a new one ignored until its pause ends: the recoil
  `WAL_OUTPUTS_RECOIL_ON` ms on (10) and `WAL_OUTPUTS_RECOIL_OFF` ms of pause (30), a hit
  `WAL_OUTPUTS_DAMAGED` ms on (200) and 100 ms of pause: DemulShooter's settings and defaults,
  the GUI's Common options beside the network outputs'.
* Named JVS outputs: a profile's `WAL_OUTPUTS_LAMPS` (`"0:P1_LmpStart,1:P1_GunRecoil,..."`,
  several names joined by `+`) sends `lamp<n>` by the cabinet's name too (DemulShooter's), a
  `P<n>_GunRecoil` also as `P<n>_CtmRecoil`: Operation G.H.O.S.T. and Target Bravo (start
  lamps, recoil, billboard), Let's Go Island 3D (its gun motors, running on each shot, as the
  custom recoil; the seat's air blowers). Verified headless: Target Bravo 165 recoil pulses,
  Let's Go Island 3D 102. Lost Land Adventure (namcoes3): lamps 0 / 1 the guns' recoil
  (three pulses a pull), 2 / 3 the start lamps, watched with player 1 and with player 2. House
  of the Dead: Scarlet Dawn (IO4): 1 / 4 the start lamps; its guns' vibration (the game's
  `GunVibrationOffOnP1` setting) never showed on the IO4 outputs in a game.
* Names: `RawLamps`, `RawLamps1`... (a JVS board's general purpose output bytes) and `lamp0`,
  `lamp1`... (output n + 1, bit 7 - n % 8 of byte n / 8); `RawDrive` (each byte to a Sega drive
  board); the games' own (U-Shoot's names: `P1_GunRecoil`, `P1_LmpStart`...).
* Sources: the common JVS board (`jvs_board.rs`, command `32`: every Type X, RingEdge, Nu and
  ALLS JVS game) and the Namco JVS boards (`payload-namcoes3` / `payload-namcoes3x` `jvs.rs`:
  Wangan Midnight, Mario Kart Arcade GP DX, Point Blank X...), ALLS's IO4 board (general outputs, report 10 command 04), Wasteland Racers
  2071's SDC2 `SetDigitalOut` (16 lamps), the RingEdge drive board's packets (`WAL_RINGEDGE_FFB`,
  Initial D, SEGA Racing Classic's Model 2 command byte), SiN's gun solenoid (`P1_GunRecoil`);
  Storm Racer G / Storm Rider's USB board (`UsbIO_SetLedLightStatu`: `lamp0`-`lamp5`;
  `UsbIO_SetPWMLightStatu`: `pwm0`-`pwm5`, 0-255), Crazy Ride's lights (UsbPluginsDll_R.dll's
  `BIND_Set*Light` wrapped: `BoxLight_r` / `_g` / `_b`, `EdgeLight_`..., `SideLight_`...,
  `MachineSideLight_`... 0/1, `SpeedLight`, `StopLight`, `BrakeLight` 0-3, `GameStateLight`,
  `StartLight`), GTI Club 3's HBHI lamps (`lamp0`-`lamp7`, brightness `bright0`-`bright7`
  0-31), the Namco JVS LED commands 0x78-0x7A (Mario Kart Arcade GP DX: `led0_r`..`led26_b`,
  0-15, `payload-namcoes3x`; not sent by 1.18 in its attract, unverified); Night Hunter: After Dark Chapter II's
  qumo board report (`qumo.rs`, the game's `hid_for_qumo` layout: `P1_GunRecoil` /
  `P2_GunRecoil` 0-3, `P1_AirFront`, `P2_AirFront`, `P1_AirRear`, `P2_AirRear`, `Blower_Level`,
  `LmpEstop`, `P1_Lmp_R` / `_B`, `P2_Lmp_R` / `_B`); Men In Black's shell message 511
  (`shell_mib.rs`: player from 1, 0, on / off, 0: `P1_GunRecoil`...); Lethal Enforcers 3's
  `iob.dll` (`le3.rs`): `iob_put_start_lamp(bits)` (`P1_LmpStart` bit 0, `P2_LmpStart` bit 1),
  `iob_set_gun_reaction(gun)` (the game's recoil request, `0x51def0`, asked again until it
  returns 0) and each trigger pull after `iob_auto_gun_reaction_on(gun)` pulse
  `P<gun + 1>_GunRecoil` (not called by this build's settings), and read from the game every
  16 ms (DemulShooter's addresses for game.exe 2005-04-15): head / foot / front lamps, each
  player's `P1_Ammo`, `P1_Life`, `P1_Clip`, `P1_CtmRecoil` when the ammo goes down,
  `P1_Damaged` when the life does; Bishi Bashi Channel's
  BMPU start LEDs (`P1_LmpStart`, `P2_LmpStart`), Gashaaaan's `iob_f24_set_lamp_status` /
  `set_black_light_status` (`lamp<n>`, `blacklight<n>`), the PJEI board's lamps (Otomedius,
  Winning Eleven 2008: `lamp0`-`lamp7`); the Type X gun games (`payload-typex`
  `gun_outputs.rs`: Haunted Museum 1 / 2, Gaia Attack 4, Elevator Action Death Parade, Music
  GunGun! 2): their I/O output bytes (start lamps, the players' RGB lamps, gun motors; Haunted
  Museum 2's own recoil bit `P1_GunRecoil`), life, ammo, credits, and DemulShooter's code caves
  as `outputs::hook::player_flag` (a 5-byte site's jump to a stub setting a player's flag, the
  player in a register, the site's call relocated): `P1_CtmRecoil` at the gun reaction call of
  a shot, `P1_Damaged` of a hit. Haunted Museum 2's outputs are at +0x2B140B4 in this build
  (found as the JVS output bytes, reversed), not DemulShooter's +0x29AE434. The Konami ones
  (`payload-konami` `gun_outputs.rs`: Castlevania, Cooper's 9, Wartran Troopers, Silent Hill;
  Silent Hill's recoil its `shaiolib_GUN_reaction(player)`) and the arcade PC ones
  (`payload-arcadepc` `gun_outputs.rs`: Akuma Mortis Immortal, Bug Busters, The House of the
  Dead 3, Robin Hood, Plants vs Zombies, Mad Bullets and The House of the Dead: Overkill with
  their shot / hit code caves as player flags) the same way. Each poller starts only when the
  executable's link time (`outputs::mem::timestamp`, `poll_build`) is the build's. The RingWide
  ones (`payload-ringedge` `gun_outputs.rs`, the game told by that link time: Dream Raiders,
  Let's Go Island, Medal no Gunman, SEGA Golden Gun): their output bytes by name (the guns'
  recoil / motor bits as `P1_CtmRecoil`), life, ammo, credits; the RingEdge Transformers: Human
  Alliance there too (lamps, gun motors, life, its shot code caves of each player); Transformers:
  Shadows Rising (`payload-segashell` `gun_outputs.rs`): every output from its code caves
  (`outputs::hook::stub`, the caller's bytes before the site's instructions with 16 dwords of
  their own: the start lamps' registers, the gun lamps' call arguments; `player_flag` with
  `Player::ByteAt` for the shot and the hit, the player a byte of the game's record).
* Verified headless: SEGA Racing Classic, a client on port 8000: `mame_start =
  sega-racing-classic`, its 24 JVS outputs (the start lamp `lamp2` blinking in the attract),
  `RawDrive` the Model 2 drive commands; Storm Racer G's PWM lights and lamps in its attract;
  Crazy Ride's speed / stop / brake / game state lights; Night Hunter 2 in a mission, a recoil
  pulse a shot (`P1_GunRecoil` 2), the air jets and the wind; Lethal Enforcers 3, Haunted
  Museum, Gaia Attack 4, Elevator Action Death Parade in a game: a recoil pulse a shot, damage,
  life, ammo, lamps; Haunted Museum 2, Music GunGun! 2 their lamps (and recoil bit); Cooper's
  9, Silent Hill (`GUN_reaction`), Akuma Mortis Immortal, Bug Busters, The House of the Dead 3,
  Robin Hood, Plants vs Zombies, Mad Bullets: recoil a shot, their lamps / damage / life / ammo;
  Castlevania its lamps, life, damage. Not seen headless: Wartran Troopers (a black screen after
  its configuration file), The House of the Dead: Overkill (its menus). RingWide: Dream Raiders
  (lamps, gun motors, blower), Let's Go Island (lamps, gun motors, damage, life), Medal no
  Gunman (114 recoil pulses, ammo), SEGA Golden Gun (259 recoil, ammo, damage, life);
  Transformers: Human Alliance (recoil a shot of its machine gun, gun motor, lamps, damage, life),
  Transformers: Shadows Rising (recoil, damage, start and gun lamps); Top Gun (a recoil a shot,
  screen side and key lights); Quick Shot (recoil, ammo, credits, the lights, doors) and DCOP
  (recoil, gun light, ammo, life, red light) from their plugins' packets; Mech Dinosaur (its
  ball gun motor while shooting, bonus weapon lamps, seat shaker); Mech Tornado and Fire Hero
  (water guns, motors, shakers, lamps, pump); Mars Sortie (213 recoil pulses, start lamps,
  lasers); Skull of Shadow (its gun motor a shot, 89); Tomb Raider and Rabbids Hollywood (a gun
  motor pulse a shot, the start lights); Point Blank X (139 recoil pulses, start and gun LEDs);
  Raccoon Rampage (its recoils); Wild West Shoot Out (43 recoil pulses, damage, life, credits);
  Galaxy Rangers (about 100 recoil pulses, damage, life, credits); Happy Water Sprite II (its
  game LED, start LEDs, pump, water gun); Hot Shots Fire Rescue (blinking start lamps, gun
  lamps, seat shake, big gun, a hit, credits); Gundam Spirits of Zeon (17 recoil pulses, ammo,
  life, gun motor); Aliens Extermination (28 recoil pulses, ammo and its LEDs, life, 9 hits,
  start lamps); Friction (9 recoil pulses, 6 hits, ammo, life, start lamps); Block King Ball
  Shooter (its dimmed lamps, the cannon's colours, credits); Far Cry Paradise Lost (413 recoil
  pulses, 30 hits, life, kill digits); Wicked Tuna (rod shaker, rod and reel resistance, hook
  button lamp, cabinet shake); After Dark 2.3 (65 gun vibrations and recoils, start lamps);
  Action Deka (the hands' LEDs and vibration, start lamps); Luigi's Mansion (61 vacuum motor
  changes, 57 recoils, start lamps); Polar Wars (192 vibrations and recoils, water, start
  lamps);
  Dino Invasion (a recoil a shot, its ammo); Mission: Impossible (its Shoot hooked, a recoil
  seen).
  Not seen: Elevator Action Invasion (its shakers at 0 in the
  attract). Not seen: Wisdom Zombies
  (only its bonus lamp in the attract), Top Gun 2 (its board never opened in the headless run).

## 7. Adding a system

1. Payload crate `crates/payload-<system>` (cdylib, depends on `wal-protocol`,
   `wal-payload-common`, `windows-sys`). In `DllMain`: `wal_payload_common::start("<system>")`,
   then the system's init. Implement the native API, read sticks with `input(player)`, map with
   `ButtonMap` (defaults in code, `native_map` in profiles for per-game differences).
2. Choose the injection:
   * the game statically imports a hardware/driver DLL → replace it (best: loads before the game
     code, no injector, works the same under Wine). Copy its export names **and ordinals**.
   * otherwise proxy a system DLL the game imports (dinput8, winmm, version...) and forward the
     real exports, with the matching `WINEDLLOVERRIDES=<dll>=n,b` set by the launcher.
   * a remote-thread/entry-point injector is the last resort (known injectors document it as
     unreliable under Wine).
3. Linux side: `crates/launcher/src/systems/<system>.rs` implementing `System` (name, payload
   files and the DLL they replace, always-hidden files) and register it in `systems::by_name`.
4. Add the crate to the workspace members (not `default-members`) and to `build.sh`.
5. Add `systemprofiles/<system>/<game>.yaml` templates.

Hooks for other APIs: `iat::hook` on the game module. Wine-native alternatives are often
simpler than hooks (registry values written at load, files in the run dir).

## 8. Debugging

* `arcade-launcher <profile> --dry-run`: full env and command, nothing changed on disk.
* `arcade-launcher show <profile>`: merged profile and the layers used.
* `arcade-launcher input-test [profile]`: live virtual sticks, device detection messages.
* Payload log: `<prefix>/drive_c/wal/<system>/<game>/wal-<system>.log` (hooks installed,
  launcher connection, FastIO registers seen and their changes, P1 input changes).
* Wine: `WINEDEBUG=+loaddll,+seh,+process,err+all,warn+module arcade-launcher <profile>`.
  `warn+module` shows missing host libraries (e.g. `ELFCLASS64` = a 64-bit lib picked for a
  32-bit `i386-unix` module → missing lib32 package or use `wow64`).
* Imports/exports of game files and payloads: `winedump -j import|export <file>`.

### Regression test (`tools/regression.py`)

Launches each game of `tools/regression/games.yaml` (the working ones, by dump; options `wait`,
`script`, `skip`) one after the other, with `WAL_SCREENSHOT` on, and checks after `wait`
seconds (default 60):

* started: the payload connected to the launcher (its log);
* running: the game has not exited;
* picture: the last Direct3D 8/9 screenshot is not uniform/black (`-` for other APIs);
* audio: the game's PulseAudio/PipeWire stream peaks above silence. Its streams are moved to a
  temporary null sink looped back to the default one (still heard) and that sink is recorded
  (`pw-record`, `stream.capture.sink`), so only the game counts (`parec --monitor-stream`
  reads silence for wine's streams). A coin and start after 30 s
  (`tools/regression/coin-start.txt`, per game `script`) start the game, as attract modes are
  often silent.

Results in `tools/regression/results/<date>/` (`report.md`, `results.json`, launcher and payload
logs, screenshots per game), compared with the previous run: a check that passed and now
fails is a regression (exit status 1). `--only TEXT` runs a subset, `--compare DIR` picks the
reference run. The prefix is prepared first (`arcade-launcher prepare`). It takes the screen
for ~1 minute per game.

### Screenshots (seeing what the game shows without watching it)

The payload's d3d8/d3d9 shim (`payload-common/src/screenshot.rs`) can dump the game's back
buffer periodically. This is how automated/agent test runs check what is on screen:

```sh
RUN=wine-prefix/full/drive_c/wal/typex/gouketsuji-ichizoku-typex2     # the game's run dir
rm -f $RUN/shot-*.bmp
timeout 120 env WAL_SCREENSHOT=5 dist/arcade-launcher run "games/typex2/Gouketsuji Ichizoku - Matsuri Senzo Kuyou"
ls -l --time-style=+%T $RUN/shot-*.bmp                             # mtime = when it was taken
magick $RUN/shot-0007.bmp -alpha off /tmp/shot-0007.png            # BMP -> PNG to view it
magick $RUN/shot-*.bmp -alpha off -resize 320x +append /tmp/strip.png   # contact strip
```

* `WAL_SCREENSHOT=<seconds>` (min 0.5): in the hooked `Present`/`PresentEx`, when the interval
  has elapsed, the current back buffer is copied (`GetRenderTargetData` into a system-memory
  surface; d3d8: `CreateImageSurface` + `CopyRects`) and written as `shot-NNNN.bmp` (1-based
  counter) in the run dir. `WAL_SCREENSHOT_DIR=<windows dir>` writes them elsewhere.
* Combine with `--input-script tools/scripts/coin-start-mash.txt` to get past attract/title,
  and with `WINEDEBUG=...` to correlate a frame with a trace (match the BMP mtime with the
  log; the payload log `wal-<system>.log` in the run dir is timestamped too).
* Cadence is approximate: a shot is only taken on a `Present`, so expect ~8–10 s between
  shots with `WAL_SCREENSHOT=5` on heavy boots, and none while the game does not present
  (loading, hangs).
* It only sees the **game's own d3d8/d3d9 devices** (created via the hooked
  `Direct3DCreate9(Ex)`/`Direct3DCreate8`, import or `GetProcAddress`). Anything drawn by
  another path is invisible: DirectShow's VMR window (quartz uses its own ddraw), ddraw/GDI
  games, a second device created inside a Wine DLL. A black shot during a movie means "the
  game's back buffer is black", not necessarily "nothing on the monitor"; for those cases
  grab the X screen instead: `import -window root /tmp/screen.png` (or
  `ffmpeg -f x11grab -i $DISPLAY -frames:v 1 /tmp/screen.png`).
* The BMP is 32-bit with an unused 4th byte: tools that read it as alpha report misleading
  statistics (ImageMagick shows a ~25 % "mean" on a black frame). Use `-alpha off`, e.g.
  `magick shot.bmp -alpha off -format '%[fx:mean]' info:` (0 = all black).
* The shell's `WAL_SCREENSHOT` reaches the game through the inherited environment, so no
  profile change is needed — but a profile `env:` entry with the same name overrides the shell
  (only `WINEDEBUG` gives the shell priority).

### Testing a payload without the launcher

`tools/fake_launcher.py` replaces the launcher on the port and plays a scripted P1 sequence
(coins, start, directions, buttons):

```sh
S=$(mktemp -d)
python3 tools/fake_launcher.py &                       # listens on 33700
dist/arcade-launcher "games/nesicax/Arcana Heart 2" --dry-run 2>/dev/null \
  | grep -v '^cd ' | sed 's/^/export "/; s/$/"/' > $S/env.sh
(cd wine-prefix/full/drive_c/wal/nesica/arcana-heart-2 && . $S/env.sh && \
  timeout 40 "$OLDPWD/wine-runners/GE-Proton11-7-x86_64/bin/wine" 'C:\wal\nesica\arcana-heart-2\game.exe')
(. $S/env.sh && wine-runners/GE-Proton11-7-x86_64/bin/wineserver -k)
grep -E 'input:|0x4120|0x4140' wine-prefix/full/drive_c/wal/nesica/arcana-heart-2/wal-nesica.log
```

(Run the launcher once normally before, so the prefix and run dir exist.)

## 9. Status and TODO

Verified (GE-Proton11-7, WoW64 mode):

* Arcana Heart 2 (builtin ddraw): boots to attract mode, payload loaded via iDmacDrv32
  replacement, registry and D: redirection active, FastIO input verified end to end with
  `tools/fake_launcher.py` (coin edge, start, directions, b1 → btn1, b5 → btn6).
* KOF XIII Climax (d3d9 through DXVK): crypto content keys, card reader, full NESYS boot
  sequence (service version, global address, adapter, local network, income mode, card select,
  config upload, rankings, event data), FastIO input verified by the user, movies play with the
  `dshow` find-filter shim, movie audio (verified by the user). The intro had no sound for ~20 s
  because this dump's `opening.wmv` is badly interleaved (first audio packet 26 MB into the file;
  Wine's splitter and WM ASF Reader read in file order, VLC reads ahead): remuxed once with
  `ffmpeg -c copy`, original kept as `opening.wmv.orig`. Card play to verify.

Games status, one row per game id (`<gameid>.windowsloader` in the dump; scripted test
`--input-script tools/scripts/coin-start-mash.txt` + screenshots):

| Game id | Game | System | Result | Needed |
|---|---|---|---|---|
| `mario-kart-arcade-gp-dx` | Mario Kart Arcade GP DX (Namco ES3) | namcoes3 | works (user: 100%); NamCam through the payload's Media Foundation camera (webcam / placeholder); cabinet link across PCs | cabinet link across PCs (§6.8, 1.18.16; 1.10: PCB-ID in the test menu); version-aware dongle skip (v1.10.22 and v1.18.16), offline router/network bypass, 61-slot IPC compatibility object, Namco ES3 JVS steering and pedals, test-menu settings saved on F:/G: game drives, fullscreen DXVK; force feedback from the game's steering-force float (1.18 offsets implemented; physical wheel output unverified) |
| `point-blank-x` | Point Blank X | namcoes3 | works (headless tests: coins, start, aim and shots, operator menu), 2 guns | `PBX100-2-NA-MPR0-A63.exe` (Unity 5.1, Mono, §6.3c): `Plugins/bnusio.dll` replaced (USIO switches and coins, gun board), loaded by wal-loader at the entry point; profile `Setting.ini` (`CONTROLLER 0`); real keyboard/mouse filtered; cabinet serial in the registry; the game's own crosshairs shown; BepInEx (`winhttp.dll`) hidden |
| `mach-storm` | Mach Storm | namcoes3 | works (user: 100%) | `ACE7_WIN_10.exe` (Direct3D 9, 32-bit): `bngrw.dll` payload loaded by wal-loader at the entry point, selected by the build; JVS on COM3 (flight layout: control lever, throttle lever, machine gun, missile, third button), device errors and extra serial device checks patched, dome lookup texture replaced by a flat screen map, saves next to the executable, borderless window fitted on the screen, XInput and real keyboard/mouse filtered |
| `lost-land-adventure` | Lost Land Adventure | namcoes3 | works (user: 100%), 2 guns; test menu behind the game: alt-tab | `RSLauncher.exe` + UE3 game (64-bit, §6.3c): the payload replaces both `hasp_windows_x64_106993.dll` (dongle serial for both checks), JVS on COM3, Banapass reader on COM4 (no card), NEC projector on COM1, the gun camera on COM2 with the crosshair mapping inverted, the dumps' flat screen patch, English patch through JPN, F:/G: save drives |
| `time-crisis-5` | Time Crisis 5 | namcoes3 | works (user: 100%; headless tests: coins, pedals, aim and shots, tutorial, operator menu), 1 gun | `RSLauncher.exe` + UE3 game (64-bit, §6.3c): the payload replaces both `hasp_windows_x64_105293.dll` (HASP and USB key serials), Banapass reader on COM4 (no card), NEC projector on COM1, the USIO board on USB (WinUSB), the gun board on COM1 with the calibration inverted, borderless full-screen game window, F:/G: save drives |
| `tekken-7` | Tekken 7 | namcoes3 | works (user: 100%, online with Banapass cards), 1 player per cabinet | UE4 v1.12 (64-bit, §6.3c): the payload as the game's `xinput1_3.dll`, boot patches, the Namco JVS board on COM3, in-process AMCUS, Banapass reader on COM4, built-in graphene game server, saves in the dump's `Saved`, 1920x1080; no cabinet link |
| `tekken-7-fated-retribution` | Tekken 7 Fated Retribution | namcoes3 | works (user: 100%, online with Banapass cards), 1 player per cabinet | as `tekken-7` (§6.3c): `xinput1_3.dll` payload, the Fated Retribution boot patches, Namco JVS on COM3, newer IAuth, Banapass, graphene server, saves in the dump's `Saved` |
| `tekken-7-fated-retribution-round-2` | Tekken 7 Fated Retribution Round 2 | namcoes3 | works (user: 100%, online with Banapass cards, insignia rate boost), 1 player per cabinet | as `tekken-7-fated-retribution` (§6.3c): runs the dump's `.exe.orig`, Round 2 boot patches, game server port redirect, insignias |
| `pokken-tournament` | Pokkén Tournament | namcoes3 | user 100% (24.05 with Banapassport cards, 26.02 offline), 1 player per cabinet, English text | updates 24.05 and 26.02 (64-bit, §6.3c): the payload as the game's `xinput1_3.dll` (the cabinet controller as XInput pad 0, its USB id), Namco JVS on COM3 (`wajvio.dll`), dongle / cabinet serial, ping and subnet patches, Japanese locale, cards (AMCUS, COM4 reader, jackal server), GE patches 0110 / 0111 (movies), saves in the dump's `Win32\save_data`; no cabinet link |
| `jojos-bizarre-adventure-last-survivor` | JoJo's Bizarre Adventure - Last Survivor | namcoes3 | works offline (headless tests: system check, coins, start, PP purchase, mode select, operator menu), touch with the mouse, English text; no game server: national / store battles off | update 28.02 (64-bit UE4, §6.3c): the payload as the game's `xinput1_3.dll`, cabinet serial and AMActivator, USIO board with sticks, Aime reader (COM1) and display (COM2) of `libamw.dll`, tablet touch panel, store network (netsh, adapters, ping), English `Game.locres` |
| `sword-art-online-deep-explorer` | Sword Art Online Arcade - Deep Explorer | namcoes3 | works (user: 100%), online with the built-in game server and Aime cards; Japanese text | SAO134 (64-bit Unity, §6.3c): `wal-loader64`, bananatools' saohook (USIO, Aime reader and display, dongle, satellite, touch, IAuth), ARTEMiS' SAO server |
| `mobile-suit-gundam-extreme-vs-2` | Mobile Suit Gundam Extreme Vs. 2 | namcoes3 | works (user: 100%), Banapassport cards, free play; Japanese text | 4.00 (64-bit Direct3D 12, §6.3c): `wal-loader64`, vkd3d-proton, LM + cabinet on the one-PC link, bananatools' exvs2hook / EXVS2-POC (dongle, NA-JV, bngrw, IAuth, patches), nue game server |
| `mobile-suit-gundam-extreme-vs-2-xboost` | Mobile Suit Gundam Extreme Vs. 2 XBoost | namcoes3 | works (user: 100%), Banapassport cards, free play; Japanese text | 4.50 (64-bit Direct3D 12, §6.3c): as Extreme Vs. 2, 4.50 patches, LM / cabinet IPv6 through the link (`ipv6_as_ipv4`), rank matches in the nue server |
| `mobile-suit-gundam-extreme-vs-2-overboost` | Mobile Suit Gundam Extreme Vs. 2 OverBoost | namcoes3 | works (user: 100%), Banapassport cards, free play; Japanese text | 4.80 (64-bit Direct3D 12, §6.3c): as XBoost, 4.80 patches, PC check (keyboards, hardware) passed, IAuth v3, AMActivator library, class matches and player levels in the nue server |
| `mobile-suit-gundam-extreme-vs-2-infinite-boost` | Mobile Suit Gundam Extreme Vs. 2 Infinite Boost | namcoes3 | works (user: 100%), Banapassport cards, free play; Japanese text | 4.90 (64-bit Direct3D 12, §6.3c): as OverBoost, 4.90 patches, the dump's original Banapassport library, practice results in the nue server |
| `taiko-no-tatsujin-nijiro-version` | Taiko no Tatsujin Nijiro Version | namcoes3 | works (user: 100%; boot online, card registration and load, songs played and scored, results saved), built-in game server with Banapassport cards, free play | 12.00 (64-bit Direct3D 12, §6.3c): USIO drums, WASAPI shared mode, dongle / updater / 22-1 / closing time patches |
| `synchronica` | Synchronica | namcoes3 | works (user: 100%), Banapassport cards with the built-in game server | REV3.67.08 (32-bit Direct3D 11, §6.3c): USB dongle, NA-JV board, 10-finger WM_TOUCH, in-process ALL.Net (IAuth) and game server (`sync_v01r03`), Banapassport reader, shop hours and content router ping patched, free play |
| `mobile-suit-gundam-uc-card-builder` | Mobile Suit Gundam U.C. Card Builder | namcoes3 | works (user: 100%), Banapassport cards with the built-in game server, virtual card table and binder; Japanese text | SDBR/GCB1 34.04 (64-bit Direct3D 11, §6.3c): two seat monitors composed in one window, USIO, card dispenser / door switches, dongle serial and seat devices, Y3 card reader (camera) replaced by a virtual table (cards checked by the payload's codes), in-process ALL.Net (IAuth) and game server (`nue.protocol.gcb.r55`, schema recovered from the game), free play |
| `star-wars-battle-pod` | Star Wars Battle Pod - The Force Awakens | namcoes3 | boots (2026-10-06), not user-verified | 64-bit payload as the launcher's and the game's `hasp_windows_x64_100610.dll` (by ordinal, §6.3c): HASP serial, NA-JV board on COM3 (flight stick, throttle, trigger/weapon/view), USB key enumeration, projector check skipped, flat screen |
| `wangan-midnight-maximum-tune-5` | Wangan Midnight Maximum Tune 5 | namcoes3 | works (user: game works; headless: cards, new player, car, race, save) | cabinet link across PCs (§6.8); `hasp_windows_x64_109906.dll` payload (§6.3c), JVS on COM3, emulated terminal, Banapass cards on COM4, built-in game server (wm5srv) |
| `wangan-midnight-maximum-tune-5dx` | Wangan Midnight Maximum Tune 5DX | namcoes3 | works (user), full screen; cards and game server | cabinet link across PCs (§6.8); as `wangan-midnight-maximum-tune-5` with the 5DX version table and server schema |
| `wangan-midnight-maximum-tune-5dxp` | Wangan Midnight Maximum Tune 5DX+ | namcoes3 | works (user), English; cards and game server | cabinet link across PCs (§6.8); as 5DX: the 5DX+ version table and server schema |
| `wangan-midnight-maximum-tune-6` | Wangan Midnight Maximum Tune 6 | namcoes3 | works (user: 100%), cards and game server | cabinet link across PCs (§6.8); as 5DX+: the WMMT6 version table, `bngrw.dll` card hooks, Wm6 server schema |
| `wangan-midnight-maximum-tune-6r` | Wangan Midnight Maximum Tune 6R | namcoes3 | works (user: 100%) | cabinet link across PCs (§6.8); as WMMT6: the 6R version table, newer IAuth, nbamUsbFinder serial |
| `wangan-midnight-maximum-tune-6rr` | Wangan Midnight Maximum Tune 6RR | namcoes3 | works (user: 100%) | cabinet link across PCs (§6.8); as 6R: the 6RR dongle serial, cabinet link group 0, Wm6RR server schema |
| `farcry-paradise-lost` | Far Cry Paradise Lost | globalvr | works (user: 100%) | dump built from the game's install disc (unshield), original executable: HASP4 dongle answered in memory (`hasp.rs`), W: drive, USBIO board and gun watchdog patches (`WAL_PATCHES`), operator keys only (`keyboard.rs`); the game's own `msvcr71` / `msvcp71` (Wine's clamps the level dependency CRCs: missing models, statue enemies), initial `systemcfg.lua` |
| `aliens-extermination` | Aliens Extermination | globalvr | works (user: 100%), 2 guns (trigger also starts), movies | wal-loader; payload `aliens.rs` (`WAL_GLOBALVR_ALIENS`): gun reader replaced (trigger, special, flamethrower, X/Y; reload = shot off screen), panel keys' `GetAsyncKeyState` answered from the sticks (start, test F1/F2, select, volume), coins into the board's coin queue; Creative OpenAL from the dump's DATA (`files: {dump}/...`); DivX 5 movies not decoded, their error boxes patched out, 1920x1080 game in a gamescope screen scaled to the real one (`-S fit`: smaller screens showed it cut off) |
| `the-swarm` | The Swarm | globalvr | works (user: 100%), 2 guns (fire, grenade, shield); stage changes: the game started again with the next map (Relaunch message), works (user: 100%); new high scores not saved | PC port dump: `the_swarm_controls.exe` run directly with its adapter's arguments; the payload is its .NET input adapter (`WAL_GLOBALVR_SWARM`: shared memory `Local\SwarmPcInputV1`, console and front end commands; `pc_start_mode.lua` a profile file rewritten before each run, players' state from memory, end of stage from `game.log`; imports the dump left unresolved go to msvcr90, a Lua error no longer crashes the game) |
| `need-for-speed` | Need for Speed | globalvr | works (user: 100%) | the cabinet frontend `UniverShell2.exe` starting Need for Speed Hot Pursuit 2 for each race, both on the payload as their `GVRInputRaw.dll` (`gvrinput.rs`); native Indeo 5 codec for the frontend's movies; 4:3 window stretched or letterboxed |
| `need-for-speed-gt` | Need for Speed GT | globalvr | works (user: 100%) | as `need-for-speed` (`NFSHP2.exe -nofrontend`): `GVRInputRaw.dll` replacement (wheel, pedals, buttons, coins, force feedback), the EA install keys; `c_folders` (C:\Gvr, C:\GvrRoot); native Indeo 5 |
| `need-for-speed-underground` | Need for Speed Underground | globalvr | works (user: 100%) | .NET 1.1 frontend `UniverShell2.exe` + `UndergroundGVR.exe` on the SQLite engine added to the dump; the dotnet11 prefix (shared with Carbon); newer `GVRInputRaw` exports, H shifter, the race's DirectInput 8 keyboard action map; frontend window fit (`frontend_fit.rs`); quartz VMR-9 runner patch |
| `need-for-speed-carbon` | Need for Speed Carbon | globalvr | works (user: 100%); force feedback not tested on a wheel | the Anark frontend `AMPlayer.exe` (`shell.am`, GVR plug-ins) starting `CarbonReleaseorig.exe -race` for each race; `GvrIO.dll` "Zeus" messages (`gvrio.rs`: buttons, axes, H shifter, dongle, force feedback); the dotnet11 prefix |
| `nascar-racing` | NASCAR Racing | globalvr | works (user: 100%) | 1.1, built from the game disc; the Carbon platform (Anark frontend, `NASCAR_GVR.exe`): frontend events declared (message 0x0D), menu selection following the wheel (`WAL_GLOBALVR_SELECTION=position`), Client 3.0 script hooks, a cabinet alone on its link (`netcomm.rs`, `linking.rs`), HASP check patched, frontend in a screen-sized popup |
| `nascar-team-racing` | NASCAR Team Racing | globalvr | works (user: 100%) | 2.0.2, as `nascar-racing` (Client 4.0) |
| `blazing-angels` | Blazing Angels: Squadrons of WWII | globalvr | works (user: 100%) | `MainR.exe`: the GVRIO board as the fake DirectInput joystick (its vendor id, `WAL_DINPUT_WHEEL_VIDPID`), flight joystick bindings; `blazing.rs`: coin and volume monitors, coin bank, dongle record, player profile; real keyboard hidden |
| `beach-head-2000` | Beach Head 2000 | globalvr | works (user: 100%) | the cabinet frontend `UniverShell.exe` (Internet Explorer with the shell's HTML pages and `ShellControl.ocx`) starting `Beach16.exe` for each play (`beachhead.rs`): pages fixed for Wine's browser, the ActiveMovie control (`amovie.rs`), buttons on joystick 0 and the gun on the system mouse, coins in the registry (`beachhead_io.rs`), shell state saved at exit (`beachhead_save.rs`); native Indeo 5; dgVoodoo |
| `beach-head-2002` | Beach Head 2002 | globalvr | works (user: 100%) | the multigame shell (`MULTIGAME_Shell`) starting `BH2.exe`: the shell's license check answered, the older `GVRInputRaw.dll` (ordinal exports, `turret.rs`: turret motion over time, the shell's stepped motion), the difficulty page one row per step; `mfc42`, the cabinet's fonts; dgVoodoo |
| `beach-head-2003-desert-war` | Beach Head 2003 Desert War | globalvr | works (user: 100%), machine gun, cannon, missiles | as `beach-head-2002` (`desertwar.exe`), dump built from the cabinet CHD; Wine's DirectDraw |
| `twisted-nitro-stunt-racing` | Twisted: Nitro Stunt Racing | globalvr | works (user: 100%) | 1.5, dump built from the game disc (unshield) and the recovery disc's system image (motion card library); the Carbon platform (Anark frontend, `NSR_S1.exe` per race); race dongle API answered (`WAL_PATCHES`), Windows XP version for the race, OpenAL from the disc's installer, cabinet database built from its schema |
| `redline-rampage` | Redline Rampage | globalvr | works (user: 100%) | 1.0, dump built from the game disc (unshield); Twisted's frontend platform with Gamepires' Gas Guzzlers as the race: its HASP HL-enveloped `GasGuzzlers.exe` replaced by `wal-gasguzzlers.exe` (loader `gasguzzlers.rs`: boots the Prana engine and the game plug-in through their exports, the frontend's race written to `GasGuzzlers.xml`), GvrIO's newer `Initialize` and the Fire/Drop/Nos1/Nos2 buttons, the board also a DirectInput game controller (`1ab7:7021`: the race binds its actions to it), cabinet database built from its schema; frontend presentation loop's message wait made non-blocking and coins spaced 0.5 s (Start early in the attract froze it) |
| `justice-league-heroes-united` | Justice League: Heroes United | globalvr | works (user: 100%), 2 players | the cabinet's game folder (from the user's wsquashfs: PhysX 2.x, 32-bit OpenAL, dgVoodoo); Direct3D 9 through the dump's dgVoodoo (straight DXVK draws the levels wrong), native d3dx9_32 (Wine's HLSL compiler rejects its shaders), native Indeo 5 for the movies; the two control panels as fake DirectInput joysticks (`WAL_DINPUT_PADS`, hooked in the engine DLL), joystick assignment pinned in its ini reads (`WAL_INI_KEYS`); coins through the Hercules coin monitor started by the payload (`carbon_shell.rs`) |
| `madden-nfl-season-2` | EA SPORTS Madden NFL Football Season 2 | globalvr | works (user: 100%) | 2.0.0.114, dump built from the game discs (unshield): the frontend `shell.exe` (.NET 1.1) starting `mainapp.exe`; `madden.rs`: `MaddenInputRaw.dll` sticks and buttons, HASP dongle, coin/coin sound/stall monitor clients (the game waited for them every frame), the frontend's screen-sized window hidden during the game; PLUSDE on SQLite (add_InfoMessage call removed), cabinet database built from its schema |
| `sin` | SiN | globalvr | works (user: 100%) | the VR pod version (2002, Quake II engine), dump built from the install disc (`SIN.iso`, WinZip installer): the frontend `test.exe` (DirectDraw, Smacker) starting `sin.exe` per play; `sin.rs`: the pod library `ogsdll.dll` kept (configuration, credits in its shared section, bookkeeping), its hardware replaced (gun buttons, head tracker angles turned by the stick, recoil as rumble, coins), the frontend's Hardlock check passed, the game through `wal-loader` with `+set gl_driver opengl32` (default: the 3dfx MiniGL), the renderer's OpenGL extension string reduced to what it knows (a long one overflows its print buffer) |
| `heavy-gear-ii` | Heavy Gear II | globalvr | works (user: 100%) | the VR pod version (2002), dump built from the install disc (`HGX.iso`, WinZip installer) like SiN's: the frontend `HG2Shell.exe` (DirectDraw, Smacker) starting `hgx.exe` per play, whose `GCI_*` exports (read by the game's `hg2sim.dll`) are a front for the pod library `ogsdll.dll`; `sin.rs` (another build of the library: its recoil and credit offsets; the frontend's Hardlock check): buttons (trigger and second button fire, thumb buttons walk), heading turns the gear and picks the arena, pitch aims |
| `pga-tour-golf-championship-edition-iii` | PGA TOUR Golf Championship Edition III | globalvr | works (user: 100%) | 2.2.2.0, dump built from the game CDs (D1 + D2, InstallShield cabinets, `unshield`); the UniverShell frontend (IE pages scripted through `ShellControl.ocx`, Beach Head's family) starting `pga_tour_golf.exe` per play through `wal-loader` (msvcrt's `CreateProcessW` hooked: `_spawnl`); HASP4 API in the control and the game (`pga.rs`: memory with the game code `PGA02.02` and country `CTRY`+`US`); the cabinet's .NET 1.0 database faked: the pages' ActiveX classes (`gvrnet.rs`, XML data sets, configuration from `gvr.net/Country/US`, free play), the game's GvrNet*.dll C++ APIs (`gvrnet_api.rs`, payload copies) and its early-bound typed DataSets (`netds.rs`, AutoDual vtable slots); `GVRInputRaw.dll` loaded by ordinal (20/25), the trackball board `UsbTrackerDll.dll` (`pga_trackball.rs`: Y counter up = swing) rolled by the stick and by the mouse/touchpad (launcher `input.mouse_wrap`: wrapping counters on rx/ry); launcher's wineboot now registers mshtml (blank shell pages otherwise); attract WMV3 movies needed GE winedmo patch 0106 (decoder flushed after a timestamp gap); game window black while loading |
| `pga-tour-golf-championship-edition-ii` | PGA TOUR Golf Championship Edition II | globalvr | works (user: 100%) | 2.1.1, dump built from the 2.1.0 game CDs (D1 + D2) with the 2.1.1 patch CD applied (its `Patch.bat`); Championship Edition III's previous version, the same frontend, game and payload: its dongle code `PGA02.01` in the HASP memory, its data sets' CLSIDs (`netds.rs`), DXWrap's video memory rounding (`(memory + 8 MB) & 0x0F000000`, 0 from 256 MB on: "not enough video memory") patched to 240 MB; `cabinet.reg` from III's (four courses less, the course lists deleted first); the install CD's REG_EXPAND_SZ course values made plain strings in both (the game got UTF-16 text and waited on a never-shown "insert the disc" box) |
| `pga-tour-golf` | PGA TOUR Golf | globalvr | works (user: 100%), trackball: the mouse or touchpad (or stick) | 1.2, dump built from the two install CDs (InstallShield cabinets); the first edition: no .NET database, the game `TW2002.exe` (Tiger Woods PGA TOUR 2002, debug CRT) in `C:\Program Files\EA SPORTS\Tiger Woods PGA TOUR 2002` (nested `c_folders` entry), frontend `TW2002_Shell`; shell pages fixed (`beachhead.rs`): body tag searched after `</head>` (a commented `<body>` in a script), `;` before lines starting with `++`/`--` (Wine's JScript), `<EMBED>` sounds' `play()` guarded; ActiveMovie `SelectionStart`/`SelectionEnd`; Indeo 5 movies with the dump's native `ir50_32.dll`; the 1.2 trackball library has no `Update` (payload thread fills it, buttons at +0x14); shell buttons through `joyGetPosEx` with PGA's bits; HASP4 word reads (services 3/4), its code `PGATOUR1` in the first 8 bytes; the watchdog's shared archives (`WATCHDOG_*.GVR` file mappings) made by the shell; `GVR_Resources.dll`'s date check (archives only in Jan-Feb 2003) answered and the archives built before the payload opened again; `Engine.dll`'s ripple map read above its texture (an access violation in Wine) reads the pixel itself; the loader without a console window |
| `pga-tour-golf-team-challenge` | PGA TOUR Golf Team Challenge | globalvr | works (user: 100%), trackball: the mouse or touchpad (or stick) | 4.0.0, dump built from the three install CDs (InstallShield cabinets) at the cabinet's paths (`C:\PGA_TOUR_GOLF_2006`, `C:\hercules`, `C:\GvrPlus\4`); the Anark frontend (`AMPlayer.exe Shell.am`, Client 3.0 build in `carbon_shell.rs`: script compilations, presentation loop wait) as NASCAR Racing's, .NET 1.1 prefix (`dotnet11`); the cabinet database on SQLite (NASCAR Racing's PLUSDE 1.1.0.7 + GvrSqlite, dump only) built from the decrypted `pgacabinet*.enc` + game `.tbl` files, Instant Online turned off; payload as the frontend's `GvrIO.dll` / `GvrIOd.dll` (dongle PGA 4.0 US, its game name exact, trackball direction events `WAL_GLOBALVR_TRACKBALL_EVENTS`, panel buttons) and the game's `USBIOExtreme.dll` (trackball report in the record, device SPI memory); the dongle's smart device (`DongleStorageDevice.dll`, header zero padded) answered in both (`smartcard.rs`, wrapper hooked on its load notification: the game's accounting needs it); PGAPlugIn's country and CD checks patched; Direct3D 9 on wined3d (faces white with DXVK) |
| `ultrapin` | UltraPin | globalvr | works (user: 100%) | Global VR's pinball cabinet (2007, 12 tables): the game disc's InstallShield install (`unshield`) at `C:\UPin`; the frontend `plfe.exe` (OpenGL, the cabinet's two side-turned monitors in one 2640x1024 window) starts Global VR's Visual Pinball (`VPinball.exe -play`, DirectDraw / D3D7: dgVoodoo) through `wal-loader` per table, VPinMAME a registered COM server; Microsoft's VBScript (`wsh57`, isolated in the shared prefix: wine's lacks `ExecuteGlobal` / `GetRef`); HASP4 stub by its code in both (`ultrapin.rs`), the uShock HID board faked (`ushock.rs`); the control board is the DirectInput wheel named `UltraCade Pinball` (VPinball reads the analog plunger and turns the accelerometer only for that name): buttons in the cabinet's order, buffered events with an axis heartbeat (a table ends after 3 s without one), calibration kept in the registry (the operator menu calibrates, the player reads), axis rests (spring plunger); a release of button 7 toggles VPinball's joystick ball control (no gravity): buttons only reported when they change; `ultrapin_screen.rs`: VPinMAME's DMD (GDI `StretchDIBits`, `ddraw=0`) composed into the table, the table turned upright (`WAL_ULTRAPIN_ROTATE`, default) from the primary surface's `Blt` (dirty tiles), its frames paced to the screen's refresh (it draws ~6500/s), its window kept on top and the editor / DMD windows hidden; `ultrapin_frontend.rs`: the frontend turned upright at `SwapBuffers`, hidden while a table plays; `ultrapin_movie.rs`: the DivX 5 movies (no VFW codec) decoded through `AVIStreamRead` and Media Foundation's MPEG-4 part 2 decoder (given as `MP4V`) |
| `akai-katana-shin` | Akai Katana Shin | nesica | in game (GAME_START) | `tricks: [d3dx9_37]` (Wine fails its .cfx effects, crash) |
| `aquapazza` | Aquapazza: Aquaplus Dream Match | nesica | works (user: 100%) | hide dinput8 (loader hack) |
| `arcana-heart-2` | Arcana Heart 2 | nesica | in game (user) | - |
| `arcana-heart-3-lmss` | Arcana Heart 3 Love Max Six Stars!!!!!! | nesica | in game (user, GAME_START) | D: data in WindowsLoader |
| `suggoi-arcana-heart-2` | Suggoi! Arcana Heart 2 | nesica | works (user: 100%) | as `arcana-heart-2` (its newer version: DirectDraw 7, XACT 3.5), wine's XAudio2 2.5 / XACT 3.5 (`dll_overrides`) |
| `battle-fantasia-nesica` | Battle Fantasia (NESiCAxLive) | nesica | works (user: 100%) | Type X JVS payload through wal-loader, 1280x800, A/B/C/D/G layout; no executable patches needed |
| `spica-adventure-nesica` | Spica Adventure (NESiCAxLive) | nesica | works (user: 100%) | Type X JVS payload through wal-loader, standard attack / jump buttons; no executable patches needed |
| `blazblue-central-fiction` | BlazBlue Central Fiction 2.01 | nesica | in game, NESiCA online | key bbcf, shop hours patch |
| `blazblue-chronophantasma` | BlazBlue Chronophantasma 2.03 | nesica | works (user: 100%) | - |
| `blazblue-continuum-shift-2` | BlazBlue Continuum Shift II | nesica | works (user: 100%) | hide MS dinput8 |
| `chaos-breaker` | Chaos Breaker | nesica | in fight, music | d3d8 1280x800, DirectMusic tricks (native dsound) |
| `chaos-code-103` | Chaos Code: New Sign of Catastrophe 1.03 | nesica | in fight (user) | CRT D: redirection (`fopen("D:/ChaosCode/...")`), `WAL_D3D9_FULLSCREEN` |
| `chaos-code-211` | Chaos Code: New Sign of Catastrophe 2.11 | nesica | in fight (user) | CRT D: redirection (`fopen("D:/ChaosCode/...")`), `WAL_D3D9_FULLSCREEN` |
| `crimzon-clover` | Crimzon Clover | nesica | works fullscreen (user: 100%; 1280x800: pillarboxed on a 16:9 screen) | native dsound (wine dsound caps made DxLib compute a 5-million-pixel window / overrun its mixer), ranking NULL-check patches, `WAL_D3D9_FULLSCREEN` (9Ex display mode), `WAL_FONT_SCALE: 0.28` |
| `daemon-bride` | Daemon Bride: Additional Gain | nesica | in fight | key bbcp |
| `dariusburst-another-chronicle` | Dariusburst Another Chronicle (1.05) | nesica | works (user: 100%) | as EX (previous version): NESiCA I/O despite the typex2 folder; key darius, `WAL_FASTIO_COIN: counter`, `WAL_FASTIO_BOARDS: 2`, `WAL_FASTIO_ANALOG1: FF`, `WAL_ANSI_CODEPAGE: 932`, EX init.ini with JVS on (`files:`), right-screen un-flip patch (1.05 addresses) |
| `dariusburst-another-chronicle-ex` | Dariusburst Another Chronicle EX | nesica | works (user: 100%), 4 players, sound, test menu in Japanese | NESiCA I/O despite the typex2 folder; key darius, `WAL_FASTIO_COIN: counter`, `WAL_FASTIO_BOARDS: 2`, master volume knob at maximum (`WAL_FASTIO_ANALOG1: FF`, silent at 0), `WAL_ANSI_CODEPAGE: 932`, init.ini with JVS on (`files:`), 1.16 right-screen un-flip patch (same addresses); 2720x768 back buffer, fine with GE-Proton without gamescope |
| `dark-awake` | Dark Awake: The King Has No Name | nesica | in fight | same as Chaos Breaker (same engine) |
| `do-not-fall` | Do Not Fall: Run for Your Drink | nesica | works (user) | D: data in WindowsLoader |
| `dragon-dance` | Dragon Dance | nesica | works (user), smoke and sparkle effects correct with d7vk; crash on applying saved display settings fixed by a code patch | run game.exe (NxL stand-in), native DirectMusic/dsound, d7vk (wined3d GL drew the particle effects with an opaque black background), code patch (frame drawn while applying the saved display settings, NULL effect object) |
| `elevator-action` | Elevator Action Death Parade | nesica | works (user: 100%), 4:3 | 4:3 picture stretched over its 1280x768 back buffer: windowed 1280x768 (`WAL_D3D9_WINDOWED_SIZE`) in a screen-sized popup, presented to a centered 4:3 rectangle (`WAL_D3D9_ASPECT: "4:3"`), 60 fps (`WAL_D3D9_MAX_FPS`: no vsync in a window) |
| `en-eins-perfektewelt` | EN-Eins Perfektewelt | nesica | works (user) | 1280x800, native dsound (nothing on screen with wine's dsound) |
| `exception` | Exception | nesica | works fullscreen (user) | native dsound (no picture with wine's dsound), `WAL_SDL_FULLSCREEN` |
| `gouketsuji-ichizoku` | Gouketsuji Ichizoku: Matsuri Senzo Kuyou | nesica | works (user) | hide dgVoodoo D3D8/D3D9 |
| `homura` | Homura | nesica | works (user), sound effects and music in game; attract demo silent, as under Windows (original or dump, not the loader) | native dsound (stuck on NOW LOADING with wine's dsound) |
| `hyper-street-fighter-2` | Hyper Street Fighter II: The Anniversary Edition | nesica | works (user) | NESYS on ("server not connected" when disabled) |
| `ikaruga` | Ikaruga | nesica | in game (user) | CRT D: redirection (storage error), `fakejapanese` |
| `kof-2002-um` | The King of Fighters 2002 Unlimited Match | nesica | works (user) | `WAL_D3D9_QUERY_FIX` (event query polled into a 1-byte variable: DXVK writes 4 bytes over the saved EBP) |
| `kof-98-umfe` | The King of Fighters '98 Ultimate Match Final Edition | nesica | works (user) | `WAL_D3D9_QUERY_FIX` (event query polled into a 1-byte variable: DXVK writes 4 bytes over the saved EBP) |
| `kof-xiii-climax` | The King of Fighters XIII Climax | nesica | in game, movies | key file 303002.key, crypto plaintext reply, dshow find-filter, xact, remuxed opening.wmv |
| `magical-beat` | Magical Beat | nesica | works (user) | key magicalbeat, init wait patch |
| `nitroplus-blasterz` | Nitroplus Blasterz: Heroines Infinite Duel | nesica | works (user) | - |
| `persona-4-arena` | Persona 4 The Ultimate in Mayonaka Arena | nesica | works (user: perfect) | key persona4arena, plaintext reply, NESYS on, shop hours patch 0x6C9D0 |
| `persona-4-ultimax` | Persona 4 The Ultimax Ultra Suplex Hold | nesica | works (user) | shop hours patch |
| `psychic-force-2012` | Psychic Force 2012 | nesica | works (user) | run game.exe (NxL stand-in), native dsound prefix, patch 1280x768 preset -> 1280x720 |
| `puzzle-bobble` | Puzzle Bobble | nesica | works (user) | - |
| `raiden-3` | Raiden III | nesica | in game (user); intro movie black | hide dinput8; TODO: movies are uncompressed BGR24 240x320 AVIs played through amstream (`IAMMultiMediaStream`, MediaStreamFilter): AVI Decompressor is added but most connections to the media stream are refused (`VFW_E_TYPE_NOT_ACCEPTED`) |
| `raiden-4` | Raiden IV | nesica | in game (user), intro movie (with GE-Proton's winedmo MPEG sequence header fix, after 11-7) | `tricks: [d3dx9_31]` (MMShader.fx), hide ReShade, `WAL_ANSI_CODEPAGE: 932` (Shift-JIS movie name); intro: MPEG-1 elementary stream with its only sequence header at the start of the file, consumed by the demuxer while probing: Wine's DirectShow MPEG decoder dropped the one of the media type ("Invalid frame dimensions 0x0" on every picture) — GE-Proton ge-video-rework/0077 passes it |
| `rastan-saga` | Rastan Saga | nesica | works (user) | 1280x800, hide ReShade |
| `senko-no-ronde-duo` | Senko no Ronde DUO: Dis-United Order | nesica | works, sound effects (user) | hide XAudio2_6.dll + manifests (wine's xaudio2) |
| `skullgirls-2nd-encore` | Skullgirls 2nd Encore | nesica | works (user) | - |
| `space-invaders` | Space Invaders | nesica | works (user: 100%) | - |
| `strania` | Strania: The Stella Machina | nesica | works (user), music and sound effects | wine's XAudio2 2.6 / XACT 3.6 (`dll_overrides`: silent with the native ones); the sound effects' XAudio2 comes from the dump's manifests (registration-free COM, as Senko no Ronde DUO): manifests and `XAudio2_6.dll` hidden |
| `street-fighter-3-3rd-strike` | Street Fighter III 3rd Strike: Fight for the Future | nesica | works (user) | NESYS on ("server not connected" when disabled) |
| `street-fighter-zero-3` | Street Fighter Zero 3 | nesica | works fullscreen (user) | dump lacks config.ini: Vampire Savior's installed with `files` |
| `the-rumble-fish-2` | The Rumble Fish 2 | nesica | works (user) | `.windowsloader`: `game\Game.exe` (loads `..\data`) |
| `tottemo-e-mahjong` | Tottemo E Mahjong | nesica | works (user); test menu (TestMode.exe) crashes, TODO | run game.exe (NxL stand-in), patch 1280x768 -> 1280x800 limited to game2.exe (`WAL_PATCHES_EXE`) |
| `trouble-witches-ac` | Trouble Witches AC: Amalgam no Joutachi | nesica | works (user) | - |
| `ultra-street-fighter-4` | Ultra Street Fighter 4 | nesica | works (user: 100%), opening video | key usf4, hide Microsoft dinput8 (blocks on raw HID devices), 6-button map |
| `vampire-savior` | Vampire Savior: The Lord of Vampire | nesica | works (user) | NESYS on ("server not connected" when disabled) |
| `yatagarasu` | Yatagarasu: Attack on Cataclysm | nesica | works (user: 100%), fullscreen with its side portraits, Japanese text | hide ReShade, `WAL_ANSI_CODEPAGE: 932`, language files with "MS Gothic" instead of "ＭＳ ゴシック" (`files`, fakejapanese: squares otherwise), picture drawn 854x480 in a 1280x720 back buffer and presented to 0,0 1280x720: `WAL_D3D9_WINDOWED_SIZE: 854x480` (also turns its fullscreen Reset windowed, drops the Present rectangles) in a screen-sized popup (`WAL_WINDOW_POPUP`, `WAL_WINDOW_SIZE: screen`) |
| `hoshi-to-tsubasa-no-paradox` | Hoshi to Tsubasa no Paradox | nesica2 | works (user: 100%): NESiCA play (the loader's game server) and guest play; the touch screen drawn over the main picture, touched with the mouse (START or its button), shown / hidden with the pad's hotkey or Tab | `AcrGame-Win64-Shipping.exe` (Unreal 4.16, 64-bit) started by wal-loader; payload as `GALAXYIO.dll` (the two USB I/O boards, NESiCA reader); NESiCA hours, free play, the cabinet check and the game server (HTTP API + matching) from the payload; sub monitor window composed into the main one (Direct3D 11), Slate's place for it kept |
| `magicians-dead` | Magician's Dead | nesica2 | works (user: 100%), NESiCA cards (new card registration, the loader's game server: profile and plays saved), tutorial and missions with computer players; Leap Motion hand from the right stick, the mouse or the touchpad | `BppGame-Win64-Shipping.exe` (Unreal 4.12, 64-bit) started by wal-loader; payload as `MAGIDEIO.dll` (I/O board, NESiCA reader) and `Leap.dll` (the Leap SDK 3.2 C++ API, a synthetic hand: shapes for the thumb flick, fist, L); grip controller = XInput pad; free play and NESiCA hours patched back (the dump's executable is another loader's build); game server `message.proto` (protobuf over TCP); no national matches |
| `street-fighter-v` | Street Fighter V Type Arcade | nesica2 | works (user: 100%), NESiCA card (registration, play records saved), free play, arcade against the computer (one player per cabinet) | `StreetFighterV.exe` (Unreal 4, 64-bit) started by wal-loader; payload as `UIO_AMIC.dll` (Taito USB I/O: switches, EX buttons, coins, NESiCA reader); NESiCAxLive delivery paks from the dump's `Patch` folder at `C:\Patch`; `Culture=ja` written (Scaleform fonts); free play by the settings loader; card server XML (card, card_detail records, card_bdata) |
| `million-arthur-arcana-blood` | Million Arthur Arcana Blood | nesica2 | works (user: 100%: training and story modes), NESiCA network connected | NxL2Core.dll replaced by the NESiCA payload (`nxl2.rs`: inputs, coins, settings, card), NESYS on with `ms`/`ss` in the certificate's server list (`WAL_NESICA_NESYS_HOST`), its HTTP card-service reads answered (`/root/match_conf`), native d3dx9_42 |
| `kof-xiv` | The King of Fighters XIV | nesica2 | works (user: 100%), NESiCA network connected | 64-bit NxL2Core.dll replacement (`wal_nesica64.dll`), NESYS on with `ms`/`ss` in the certificate's server list (`WAL_NESICA_NESYS_HOST`), `Resolution=1` (1080p: 1920x1080 window; 0 = 1280x720) |
| `snk-heroines` | SNK Heroines Tag Team Frenzy | nesica2 | works (user: 100%), NESiCA network connected | as KOF XIV (64-bit NxL2Core.dll replacement, NESYS `ms`/`ss`, `Resolution=1`), dump's 32-bit dinput8 hidden; runner fix `winedmo-seek-flush` (hung after START: movie seek deadlock) |
| `samurai-shodown-130` | Samurai Shodown (1.30.00) | nesica2 | works (user: 100%), NESYS offline; a red banner ただいまネットワークを使ったプレイができません。 (network play unavailable) stays on screen: the game's own offline notice | Unreal Engine 4: `Onion-Win64-Shipping.exe` started directly, payload as the plugin's `NxL2Core.dll` (`payload_install`), NESYS offline (`WAL_NESICA_NESYS_OFFLINE`: online it waits for its card object storage before each fight) |
| `samurai-shodown-180` | Samurai Shodown (1.80.00) | nesica2 | works (user: 100%), NESYS offline; a red banner ただいまネットワークを使ったプレイができません。 (network play unavailable) stays on screen: the game's own offline notice | as 1.30.00 |
| `fighting-ex-layer` | Fighting EX Layer | nesica2 | in game (user: card accepted, game starts), NESiCA network connected; card saved (user: name shown, no freeze after a match) | Unreal Engine 4: `EXF-Win64-Shipping.exe` started directly, its `NxL2Core.dll` replaced by the 64-bit payload; NESYS `ms`/`ss`, card reissue replies and session (§6.2b), card inserted automatically (`WAL_NESICA_CARD_AUTO`), card writes saved as their reads, ASCII case folding (`WAL_FAST_WCASE`: Wine's towlower stalled the game ~5 s twice after a match) |
| `theatrhythm-final-fantasy-all-star-carnival` | Theatrhythm Final Fantasy All-Star Carnival | nesica2 | works (user: 100%), NESiCA cards (loader's card server, progress saved), touch screen (mouse, red pointer); right lever on I/J/K/L; no matching with other cabinets | `game.exe` (Unity 5.3, 64-bit); payload as `game_Data/Plugins` ismACIO / NESiCAReader / SimpleNesys (one module); NESYS online with the payload's card server (HTTP, managed `SetProtcol` / Photon `Connect` replaced); touch = Unity's mouse, red dot (Direct3D 11 Present); original `Assembly-CSharp_org.dll` installed |
| `tetote-x-connect` | Tetote X Connect | nesica2 | works (user: 100%), NESiCA cards (loader's title server, progress saved), touch screen (mouse, touchpad multi-touch); no camera (pose phases play without it) | `Vision.exe` (Unity 2018.4, 64-bit), payload at the entry point, portrait 1080x1920 desktop; plugins via `mono_imports`; camera and display rotation code replaced; touches as `WM_TOUCH` |
| `3d-cosplay-mahjong` | 3D Cosplay Mahjong | typex | in game (mahjong hand) | wal-loader, JVS, 1280x800, `tricks: [d3dx9_33]` |
| `battle-fantasia` | Battle Fantasia | typex | works (user: 100%) | wal-loader, JVS, 1280x800, game patches, runner hotfix (winedmo) |
| `cyber-diver` | Cyber Diver | typex | works (user: 100%) | Source client hl2.exe, -io 1, serial hooks in bin/xioman.dll, complete JVS 0x25 reply, cabinet start and active-low switches, fallback axis calibration; offline; some Japanese labels garbled; testmode.exe absent |
| `half-life-2-survivor` | Half-Life 2: Survivor | typex | user 100% (2026-11-22, desktop): WASD, mouse aim, fire; headless: NESYS card registration, returning card, matches, test menu | Source client hl2.exe -ac, `Xio_Init` before `HL2IO_Init` (`WAL_TYPEX_XIO_INIT`), DXVK video memory cap (the engine's probe ate the APU's RAM), free play, test menu, movement / buttons as the engine's binds and aim as its mouse look from the launcher (`WAL_TYPEX_HL2AC`, the cabinet's sticks and switches unused by the client), fake DirectInput and filtered messages in late DLLs, D: redirect in late DLLs (`WAL_DRIVE_LATE_DLLS`: config.bin), survived.dll and Microsoft d3d9.dll hidden, movie info windows hidden, 1360x768 gamescope; NESYS card play with the GUI's NESiCA card (local players, `hl2nesys.rs`) |
| `sonic-blast-heroes` | Sonic Blast Heroes | typex | works (user: 100%) | wal-loader, JVS (Confirm = down, Selection = up), game_release.exe (game.exe encrypted), code page 932, the game's keyboard pad and safety sensor forced, punch from a trigger's pressure or a full force button (`WAL_TYPEX_PUNCH`, punch.rs) |
| `block-king-ball-shooter` | Block King Ball Shooter | typex | works (user: touch, coins, start, test menu; 4-player co-op as DemulShooter) | wal-loader, JVS (`block-king` layout), touch sensor driver answered (`WAL_TYPEX_LSDRV`), shared touch for 4 guns (`WAL_TYPEX_GUNS`), patch of its touch position writes, `WAL_DINPUT_DISABLE` (it also read the PC mouse: a second shot at the cursor for each click) |
| `blazblue-calamity-trigger` | BlazBlue Calamity Trigger | typex | in fight (user) | wal-loader, JVS, 1280x800, patch 0xECFD0 |
| `blazblue-continuum-shift` | BlazBlue Continuum Shift | typex | works (user: 100%) | wal-loader, JVS, no patch (generic Type X2 build) |
| `chase-hq-2` | Chase H.Q. 2 | typex | works (user: 100%, wheel/pedals, switches, Nancy videos); cabinet link across PCs | cabinet link across PCs (§6.8); wal-loader, JVS (wheel, gas, brake on analog channels 2-4; START on btn7, PATO-NITRO btn8, SHIFT up, SHIFT-NITRO down), native DirectPlay 8 (`tricks: [directplay]`: wine's IDirectPlay8Peer::Host is a stub, NETWORK CHECKING forever), its own 800x600 mode (no `WAL_D3D9_FULLSCREEN_SIZE`: it drew an 800x600 viewport in the corner), WMV9 codec (`WAL_VFW_CODECS`), known patch skipping the pedal calibration, force feedback from its motor command (`WAL_TYPEX_FFB`, untested on a wheel) |
| `gigawing-generations` | GigaWing Generations | typex | works (user), Landscape/Bezel dump rotated by its ReShade | wal-loader, JVS, native DirectMusic prefix (exits at start with wine's), `reshade_files` dgVoodoo D3D8 + ReShade dxgi, `tricks: [d3dcompiler_47]`, dgVoodoo.conf with Direct3D 11 output (`files`: the dump asks D3D12, NULL device crash) |
| `chaos-breaker-typex` | Chaos Breaker | typex | works (user: perfect) | wal-loader, JVS, native DirectMusic prefix, its window mode (`args: [-window]`) in a screen-sized popup (`WAL_WINDOW_POPUP`, `WAL_WINDOW_SIZE: screen`): Wine drew its fullscreen 640x480 unscaled in the top-left corner |
| `gaia-attack-4` | Gaia Attack 4 | typex | works (user: 100%, 4 guns, coins, sound, videos) | wal-loader, JVS, guns in the gun board record (4 x 10 bytes, `COM1,!COM3`; no patch of its per-frame gun update, which copies it), volume knob on analog 0 (its volume write not patched out), `WAL_PIN_CWD`, WMV9 + Indeo 5 codecs (`WAL_VFW_CODECS`; ir50_32.dll copied into the dump), `dxvk: false` (first attract video crashed), windowed 1280x720 device in a screen-sized popup window (any screen mode; a 1280x720 window went past an 800x600 screen) |
| `gouketsuji-ichizoku-typex2` | Gouketsuji Ichizoku - Matsuri Senzo Kuyou | typex | works (user: 100%) | wal-loader, JVS (native 640x480, no override); movie blocked: VMR second wined3d GL context fails — see docs/GOUKETSUJI-INTRO-VIDEO-DEBUG.md |
| `kof-98-um-typex` | The King of Fighters '98 Ultimate Match | typex | works (user: perfect) | wal-loader, JVS, `.windowsloader`: `launcher.exe`, `WAL_D3D9_QUERY_FIX`, A/B/C/D map, hide MS dinput8 |
| `kof-sky-stage` | The King of Fighters Sky Stage | typex | works (user), rotated by the dump's ReShade | wal-loader, JVS, hide MS dinput8, `reshade_files` ReShade d3d9, `tricks: [d3dcompiler_47]` |
| `haunted-museum` | Haunted Museum | typex | works (user: 100%, guns, service/test, sound) | wal-loader, JVS (`haunted-museum` layout, volume knob on analog 0), guns in the gun board record (`WAL_TYPEX_GUNS`, `COM1,!COM3`), `WAL_PIN_CWD`, MUSEUM.ini with WindowsLoader paths and a 1280x768 picture (`files`; the dump's 1280x720 left the health bars below the screen), window created 1286x5434821 at CW_USEDEFAULT: windowed 1280x768 device (no such mode) in a screen-sized popup window (`WAL_D3D9_WINDOWED_SIZE`, `WAL_WINDOW_POPUP`, `WAL_WINDOW_SIZE`) |
| `gundam-spirits-of-zeon` | Mobile Suit Gundam: Spirits of Zeon | typex | works (user: guns, inputs, coins; intro video fixed with `WAL_D3D9_POW2`) | wal-loader, JVS, guns in its JVS data (`WAL_TYPEX_GUNS`), known patches (`WAL_PATCHES`), popup 640x480 window, work area fix, power-of-two texture caps |
| `gundam-spirits-of-zeon-2p` | Mobile Suit Gundam: Spirits of Zeon (2 players) | typex | works (user: perfect, in gamescope, guns) | as `gundam-spirits-of-zeon`, 2 player patch, 1280x480 in `gamescope` |
| `haunted-museum-2` | Haunted Museum II | typex | works (user: guns, inputs, sound, video) | wal-loader, JVS (`haunted-museum` layout, volume knob on analog 0), guns in the gun board record (`COM1,!COM3`), `exe_fixed_base` (rebuilt exe: absolute addresses not relocated, imports without lookup table), known patch restoring its JVSENABLE/GUNENABLE reads (hex-edited to run without boards), both guns pre-calibrated (`initial_files` HM20/HM21.CFG + CRC32), `dxvk: false` (Indeo videos: RADV GPU fault with DXVK), popup 1280x720 window |
| `k-on-after-school-rhythm-selection` | K-On! After School Rhythm Selection | typex | works (headless tests: boot, card purchase, 3 virtual cards scanned, song select, rhythm game) | wal-loader, JVS (re-init after bus reset, card dispenser `k-on` layout), virtual card scanner with a card picker overlay (`WAL_TYPEX_KON_CARDS`, kon_cards.rs), window mode in a screen-sized popup, `WAL_ANSI_CODEPAGE: 932` (d3dx9 DrawTextA) |
| `king-of-fighters-maximum-impact-regulation-a` | King of Fighters Maximum Impact Regulation A | typex | works (user: 100%), intro movie | wal-loader, JVS, `dxvk: false`, hide the dump's Wine DLLs, patch 0x447C, runner ddraw overlay emulation (docs/KOF-MIRA-INTRO-VIDEO-DEBUG.md) |
| `king-of-fighters-xii` | The King of Fighters XII | typex | in game, intro video | wal-loader, JVS, 1280x800, A/B/C/D button map, runner quartz fix (#823) |
| `elevator-action-death-parade` | Elevator Action Death Parade | typex | works (user: 100%, perfect), 2 guns, attraction doors and bezel, crosshairs option | wal-loader, JVS (`7D` acknowledged, cabinet switch layout `elevator-action`, volume knob on analog), guns in the gun board record (`WAL_TYPEX_GUNS`, aim relative to the picture), attraction doors and bezel drawn from the dump's pictures in a screen composed over the game's window (`WAL_TYPEX_DOORS`, `doors.rs`; crosshairs `WAL_CROSSHAIR`), PhysX 2.8.1 system runtime (`tricks: [physx]`), portrait 720x1280 windowed device, 60 fps, known patches (door board error, door checks) |
| `king-of-fighters-xiii` | The King of Fighters XIII | typex | works (user: 100%) | wal-loader, JVS (native 1280x720 in a fullscreen window, no override) |
| `kof-xiii-climax-typex2` | The King of Fighters XIII Climax (Type X2) | typex | works (user: 100%) | wal-loader, JVS, Taito crypto service (`WAL_NESICA_KEY: kofxiiiclimax`, plaintext reply: media.kof is encrypted, black screen without it), dshow find-filter, xact, as the NESiCA build |
| `music-gungun-2` | Music GunGun! 2 | typex | works (user: perfect), attract movie, sound, 2 guns | wal-loader, JVS, guns in both gun records (`WAL_TYPEX_GUNS`), `WAL_PIN_CWD`, patches: 0x137C70, 60 Hz-only mode enumeration (screens at 120 Hz), 1920x1080 instead of 1360x768 (no such Xwayland mode), volume knob at maximum (muted otherwise); start keys = trigger; GE-master video DLLs (0080: attract movie hung) |
| `raiden-3-typex` | Raiden III | typex | works (user); intro movie black (as NESiCA) | wal-loader, JVS; Notice screen ~65 s |
| `raiden-4-typex` | Raiden IV | typex | works (user) | wal-loader, JVS, `tricks: [d3dx9_31]` (MMShader.fx), `WAL_DINPUT_DISABLE` (keyboard 2 opened the test menu) |
| `shikigami-no-shiro-3` | Shikigami no Shiro III | typex | works (user), Landscape/Bezel dump rotated by its ReShade | wal-loader, JVS, `WAL_WINDOW_POPUP` (overlapped window: empty frame), `reshade_files` d3d8to9 + ReShade d3d9, `tricks: [d3dcompiler_47]` |
| `samurai-spirits-sen` | Samurai Spirits Sen | typex | works (user: 100%) | wal-loader, JVS, the dump's original `launcher.exe` with known patches in memory (`WAL_PATCHES`, `WAL_PATCHES_EXE`; its `game.exe` is a hex-edited copy), saves on D: |
| `senko-no-ronde-duo-typex2` | Senko no Ronde DUO: Dis-United Order | typex | works (user: perfect) | wal-loader, JVS, native 1280x720, hide xinput1_3 + XAudio2_4 and its manifests (wine's xaudio2), as the NESiCA build |
| `spica-adventure` | Spica Adventure | typex | works (user: 100%) | wal-loader, JVS |
| `new-super-mario-bros-wii-coin-world` | New Super Mario Bros. Wii Coin World | typex | works (user: 100%), 4 satellites, medals, hoppers, satellite test menu | wal-loader, backup SRAM (`TxedLap.dll` answered), JVS watchdog, medal I/O board on COM1 (`WAL_TYPEX_MEDAL_PORT`); XAudio2 2.7 32-bit registration (shared prefix; crashed after the device creation without it), windowed 1920x1080 device in a screen-sized popup window, 16:9 kept (its fullscreen 1920x1080 was refused on a 1600x1200 screen) |
| `taisen-hot-gimmick-5` | Taisen Hot Gimmick 5: Mirai Eigou | typex | works (user: 100%) | wal-loader, JVS (coins, service/test), mahjong panel read as a keyboard (`WAL_TYPEX_MAHJONG`: tiles A-N on keys A-N, start and calls from player 1), hide the dump's dinput8.dll (another loader's input hack: window not responding) |
| `usagi-online` | Usagi - Yasei no Toupai Online | typex | works (user: 100%), offline mode, no cards (Taito G-Net cards: TODO), touch = mouse or gun with a pointer dot | wal-loader, JVS (touch on the screen position input, `WAL_TYPEX_JVS_HELD`), the cabinet's lobby daemons beside the game (`WAL_TYPEX_SERVERS`), D: drive, network check timeout patch 0xD2866 |
| `wontertainment-music-channel` | Won!Tertainment Music Channel | typex | works (user: 100%), touch = mouse or gun with a pointer dot, virtual cards on an overlay | wal-loader, JVS (`wontertainment` switch layout, card dispenser, corrupted output packets read), barcode card scanner on COM3 and Idol Puppy toy on COM1 (`WAL_TYPEX_WONTERTAINMENT`, wontertainment.rs), card picker overlay (wontertainment_cards.rs), touch = posted mouse messages, windowed 640x480 letterboxed 4:3, dispenser check patch 0x3F552 |
| `tetris-the-grand-master-3` | Tetris The Grand Master 3 Terror-Instinct | typex | works (user: perfect) | wal-loader, JVS, OpenGL, `WAL_WINDOW_POPUP` (overlapped window: empty frame), save folder patch, picture height 448 -> 480 (white bars) |
| `street-fighter-iv` | Street Fighter IV | typex | works (user: perfect), intro video plays | wal-loader, JVS, native 1920x1080 (no back buffer override), hide MS dinput8 |
| `super-street-fighter-iv-ae` | Super Street Fighter IV Arcade Edition (export, standalone) | typex | works (user: 100%), intro video plays | wal-loader, JVS, 1280x720 game: windowed 1280x720 device scaled to the screen, 16:9 |
| `super-street-fighter-iv-ae-cabinet` | Super Street Fighter IV Arcade Edition | typex | works (user: 100%) | cabinet build (`launcher.exe`), as the export build: 1280x720 windowed device scaled to the screen, 16:9 |
| `super-street-fighter-iv-ae-2012` | Super Street Fighter IV Arcade Edition Ver. 2012 | typex | works (user: 100%) | cabinet build (`launcher.exe`), asks for 1920x1080 (1280x720 was zoomed): 1920x1080 windowed device, 16:9 |
| `valve-limit-r` | Valve Limit R | typex | works (user), wheel, pedals, races start at once; TODO: option to hide the passenger girl's cut-ins; cabinet link across PCs | cabinet link across PCs (§6.8); wal-loader, JVS (gas/brake on analog channels 1/2), steering board on COM1 (`WAL_TYPEX_WHEEL_PORT`), standalone link patch, `WAL_DINPUT_DISABLE`; `.windowsloader`: `launcher.exe` |
| `d1gp-arcade` | D1GP Arcade | typex | works (user: wheel, pedals, buttons, test menu); TODO: force feedback check on a wheel, magnetic card reader (saves); cabinet link across PCs | cabinet link across PCs (§6.8); wal-loader, JVS (pedals on analog channels 3/4, START on btn7, SHIFT up/down btn1/btn2, side brake right, view btn8), fake DirectInput wheel "Immersion TouchSense Steering Wheel" (`WAL_DINPUT_WHEEL`: steering, and the game merges the JVS switches only with such a device), native DirectPlay 8 (`tricks: [directplay]`), standalone patches (boot network check passes, the link task never hosts nor draws), "Handle Initialize" stage goes on without the TouchSense effect (it stopped forever), no card: no in-game hardware error checks nor "CARD VENDOR / ERROR" (its magnetic card reader/vendor on COM1 is not emulated; the game backs card data up in `d:\card_backup\`), force feedback from its Immersion calls (`WAL_TYPEX_FFB`, untested on a wheel), its 1368x768 layout as a windowed device in a screen-sized popup window, 16:9 kept (it picks its fullscreen mode from the monitor's: 1280x800 at 1920x1080, right side cut) |
| `wacky-races` | Wacky Races | typex | works (user: controls, start, view); cabinet link across PCs | cabinet link across PCs (§6.8); wal-loader, JVS (wheel/gas/brake on analog channels 2/3/4, START/VIEW on buttons 8/7, LEVER on down), the dump's root Launcher.exe (set up to play at once), `WAL_KEYBOARD_STATE_DISABLE` (it read START/VIEW on the PC keyboard's Enter/Right Shift), force feedback from its motor command (`WAL_TYPEX_FFB`, untested on a wheel) |
| `battle-gear-4` | Battle Gear 4 | typex | works (user: 100%); cabinet link across PCs | cabinet link across PCs (§6.8); original Japanese release (2005): as `battle-gear-4-tuned` (same cabinet, inputs, key reader, `WAL_GAME_DRIVE: E`), patches of this executable (clean: no window menu, intro fix), 800x600 windowed in a screen-sized popup, force feedback from its memory (`WAL_TYPEX_FFB=battle-gear-4-original`), attract movie through DirectShow on its game drive (it crashed ~20 s after boot when not found) |
| `battle-gear-4-tuned` | Battle Gear 4 Tuned | typex | works (user: wheel, pedals, buttons, intro, music, coins), test menu; cabinet link across PCs | cabinet link across PCs (§6.8); wal-loader, JVS (gas/brake on analog channels 3/4, shift up/down on buttons 2/3, key reader: `battle-gear` layout), steering board on COM1 (inverted, `WAL_TYPEX_WHEEL_AXIS=-lx`), `WAL_GAME_DRIVE: E` (data found from the current directory's drive; music through `mmioOpenA`), patches: hex-edited entry point and transmission lookup restored, no window menu, intro fix, wide monitor without the clutch type (the cabinet type check sets both flags: patched to set only the wide monitor one); 1360x768 windowed in a screen-sized popup (`WAL_D3D9_WINDOWED_SIZE`), `WAL_HIDE_CURSOR`, `WAL_DINPUT_DISABLE` (it shifted gears on the PC arrows and keypad), force feedback from its memory (`WAL_TYPEX_FFB`, untested on a wheel) |
| `battle-gear-4-tuned-pro` | Battle Gear 4 Tuned (professional) | typex | works (user: H shifter, clutch, coins in the I/O test); cabinet link across PCs | cabinet link across PCs (§6.8); as `battle-gear-4-tuned` (a copy of its dump with this `.windowsloader`), professional cabinet: second JVS board, H shifter (player 2's b1-b6), clutch on analog channel 6 (`+ry`), 1360x768, force feedback as the normal cabinet |
| `harikiri-professional-baseball` | Harikiri Professional Baseball | typex | works (user: 100%), offline mode, touch = mouse or gun with a pointer dot | touch screen from the mouse, its pointer shown with the common crosshair, test menu |
| `fast-and-furious` | The Fast and the Furious | rawthrills | works (user: 100%) | wal-loader, JAMMA USB board reports to the game's parser (§6.3b), files' base path left empty, IO flags back to the board, analog brake + HANDBRAKE, 4 speed lever from shift up/down, keyboard ramp 0.5 s, force feedback from its wheel motor force (untested on a wheel); The Fast and the Furious Drift: dump missing |
| `fast-and-furious-drift` | The Fast and the Furious Drift | rawthrills | works (user: 100%) | wal-loader, as `fast-and-furious` (§6.3b), switch brake, 4 or 6 speed lever, screen size back to 640x480 (`WAL_PATCHES`: the dump's data said 1280x720, menus in the corner), force feedback from its wheel motor force (untested on a wheel) |
| `fast-and-furious-supercars` | The Fast and the Furious SuperCars | rawthrills | works (user: 100%) | wal-loader, H2O board inputs through the game's `SetControl` (§6.3b), analog full scale 4095 (normalized steering / pedals otherwise divided by zero), 4 speed lever from shift up/down, files' base path left empty, its 1360x768 picture in a windowed device over the screen (Direct3D 8 interval fix), force feedback from its force board's force (untested on a wheel) |
| `fast-and-furious-super-bikes` | The Fast and the Furious Super Bikes | rawthrills | works (user: 100%) | wal-loader, JAMMA USB board reports to the game's parser (§6.3b), files' base path left empty, keyboard ramp 1 s (lean, throttle), switch brake, shift down = developer key made a board input |
| `fast-and-furious-super-bikes-2` | The Fast and the Furious Super Bikes 2 | rawthrills | works (user: 100%) | wal-loader, inputs sampled in the game's input poll (§6.3b), Start also drives the developer Space input, analog full scale 255, 4 coins per credit, lean / throttle / brake calibrated in the test menu, back buffer format fix, race-ending Space check disabled |
| `dirty-drivin` | Dirty Drivin' | rawthrills | works (user: 100%) | wal-loader, developer keyboard floats and keys (`GetAsyncKeyState` hooked), coins through the coin board callback, switch latches, `tricks: [d3dx9_42, d3dcompiler_42]` (race crashed on a missing effect), `WINE_LARGE_ADDRESS_AWARE=1`, force feedback |
| `frogger` | Frogger (2011 redemption) | rawthrills | works (user: 100%), two-player controls, service menu, volume | wal-loader, serial JAMMA button edge counters, bounded asynchronous USBIO watchdog reports, HASP stub, fixed-base executable; attract freeze and WaitCommEvent stack corruption fixed |
| `cars` | Cars | rawthrills | in game (user: accel, TEST, calibration) | wal-loader, RIO board emulated behind libusb0, HASP dongle faked, calibration clamp fix, `tricks: [d3dx9_43, d3dcompiler_43]`, force feedback |
| `nicktoons-nitro-racing` | Nicktoons Nitro Racing | rawthrills | works (user: 100%) | wal-loader, JAMMA board and cabinet feature check emulated, 105 verified 3DNow math blocks replaced by SSE2, calibration and gameplay confirmed, opening movie has no embedded audio track, force feedback from its wheel motor force (untested on a wheel) |
| `batman` | Batman | rawthrills | works (user-confirmed gameplay and controls; FFB wheel test pending) | wal-loader, RIO board over libusb bulk transfers, wheel and pedals, fire / start / brake switches corrected, numeric keypad, cabinet check emulated to avoid level-loading spin, force feedback from game float (wheel test pending) |
| `injustice-arcade` | Injustice Arcade | rawthrills | works (user: 100%, virtual card readers) | wal-loader, `-simmobile`, HASP dongle emulated (cards authorized refilled), RIO board over libusb bulk transfers with status reports, card dispensers ready, webcams emulated: virtual barcode cards chosen in a card binder per player (OpenGL overlay, the game's own card pictures, barcode backs), full screen; open: an intermittent crash in the attract movie (Bink) |
| `teenage-mutant-ninja-turtles` | Teenage Mutant Ninja Turtles | rawthrills | works (user: 100%), four-player controls, test menu, variable-height jump, videos | TMNT 1.59 (`TMNT.exe`); run `tools/build-tmnt-direct-input.sh <game directory>` to patch `IOManager.Update` with direct launcher input before `UpdateCombinedInputs` (the bridge `WAL.DirectInput.dll` is also the system's 64-bit payload, built by `build.sh`: installed over the dump's copy, so dumps patched with an older bridge run the current one; on those, Unity's `Input.GetKey*` wrappers are made to return released at run time through the dump's Harmony), including per-frame counter snapshots and hold timers; player N on `GameInput` P0 + N (P0 is the game's combined input); WALInput disabled and TMNTTPPlugin input writer disabled; every `UnityEngine.Input` key / button / mouse button / axis read in `Assembly-CSharp` returns released (input from the launcher only; the level select's W developer key started a level); volume on player 1's b7 / b8 (`native_map` `volup` / `voldown`); `Pawn.UpdateJump` uses a local height/gravity helper instead of the plugin's host call, restoring landing and hold-dependent jump height; the other `UnityNatives` helpers the plugin forwards to its host (absent: each returned its default, so no wave ever completed and the level never scrolled on after the first fight, players took no damage, enemies never attacked) get results through Harmony postfixes from the bridge (`GameNatives`: wave complete once its enemies are dead, enemy attack pacing, player damage modifier rising past the cycle control time, boss hits before invincibility, throw / grab checks, thrown object rest angles, ground circle height, turn speed), on every dump; bundled Windows `OrenVid.dll` playback works; no winhttp override |
| `super-alpine-racer` | Super Alpine Racer | rawthrills | in progress: boots, a race played from scripted inputs (swing, start) | wal-loader, inputs through the game's `SetControl` without a board (§6.3b), DXVK's d3d8 (dump's d3d8to9 hidden), picture rotated for a vertical monitor (no rotation yet) |
| `x-games-snowboarder` | X-Games Snowboarder | rawthrills | in progress: boots, a race played from scripted inputs | as Super Alpine Racer, landscape |
| `winter-x-games-snocross` | Winter X Games SnoCross | rawthrills | works (user: 100%) | wal-loader, inputs through the game's `SetControl` (§6.3b), no board: I/O init taken as success, no reboot, board missing displays off; the dump's protection traps undone, keyboard developer key Space (ends the game) made Escape, base path empty, force feedback from its handlebar force (untested on a wheel) |
| `h2o-overdrive` | H2O Overdrive | rawthrills | works (user: 100%) | wal-loader, JAMMA USB board reports to the game's parser (§6.3b), the board's `Open` faked, its poll and `GetStatusBlock` replaced, service / test edges written to the press detector's rings, throttle lever centered (gas forward, brake reverse), boost its own control, Bink's sound not taken from FMOD (attract movie crash), service menu exit reboot = relaunch, keypad selects the tracks and boats, force feedback from the game's wheel force float (untested on a wheel) |
| `guitar-hero-arcade` | Guitar Hero Arcade EDITION | rawthrills | works (user: 100%) | Guitar Hero III game 1.0.5 / OS 8.4; two connected virtual guitars, OpenParrot GHA input, per-user Aspyr registry redirect, generated config and menu PAK selection, Game Explorer and window behavior |
| `virtua-tennis-4` | Virtua Tennis 4 | ringedge | works (user: 100%), test menu | wal-loader, amLib devices (SRAM, SMBus EEPROM and push switches, SMBIOS platform id), keychip and master PCP services with the DS28CN01 MACs from the game's table, JVS on `\\.\mxjvs` (§6.3d), test button relaunches into the test menu (`-t`) |
| `guilty-gear-xx-accent-core-plus-r` | Guilty Gear XX Accent Core Plus R | ringedge | works (user: 100%) | RingEdge 2 (§6.3d): platform `AAL2`, amAuth PCP service (TCP 40190), 4-byte SRAM access unit, keychip MACs from `SBYG_Table.dat` |
| `under-night-in-birth-exe-late` | Under Night In-Birth Exe:Late | ringedge | works (user: 100%), Aime offline banner removed; no Aime card play | RingEdge 2 (§6.3d), `RingGame.exe.orig` (the dump's `RingGame.exe` is patched), amAuth 1.40 commands, JVS on COM4 |
| `under-night-in-birth-exe-late-st` | Under Night In-Birth Exe:Late[st] | ringedge | works (user: 100%), Aime offline banner removed; no Aime card play | RingEdge 2 (§6.3d), newer version of the same game: `RingGame.exe.orig`, amAuth 1.40 commands, JVS on `\\.\mxjvs` |
| `under-night-in-birth-exe-late-cl-r` | Under Night In-Birth Exe:Late[cl-r] | apm3 | works (user: game fine, 2026-11-05); Aime cards + saves headless (2026-11-05); 1 player per cabinet; no network versus | Sega ALLS APM3 (§6.3k): replacement `apm_x86.dll`, title server in the payload, boot / online patches |
| `blade-strangers-apm3` | Blade Strangers (APM3) | apm3 | user 100% (2026-11-05), network banner removed, test menu, 1 player per cabinet, Aime cards + player data (ABAAS game server, user 100%) | Sega ALLS APM3 (§6.3k): OpenGL, `apm_x86.dll` delay loaded, e-money window, backup records, .NET test menu on the 64-bit `apm.dll` |
| `senxin-aleste` | Senxin Aleste | apm3 | user 100% (2026-11-06); headless: attract, coins, Aime cards (records, settings, rankings saved and reloaded), story play, test mode | Sega ALLS APM3 (§6.3k): 32-bit, the ABAAS game server, test mode `-t` |
| `otoshu-dx` | Otoshu DX | apm3 | user 100% (2026-11-06), free play, touch dot; headless: touch screen (mouse / gun), Aime cards (name entry, login, data reloaded), songs, test mode | Sega ALLS APM3 (§6.3k): Unity IL2CPP 64-bit, `abaasgs.dll` plugin hooked, touch emulation |
| `kasiori` | Kasiori | apm3 | user 100% (2026-11-06), link reported available; headless: Aime cards, story play, test mode | Sega ALLS APM3 (§6.3k): Unity 64-bit, `X:\lib\apm.dll` (`run_drives`) |
| `nosferatu-lilinor` | Nosferatu Lilinor | apm3 | user 100% (2026-11-06), no play sequence id; headless: Aime cards (name entry), play, test mode | Sega ALLS APM3 (§6.3k): Unity 64-bit |
| `pengo-online` | Pengo! Online | apm3 | user 100% (2026-11-06): touch menus (red dot), Aime cards, play, test mode, no link banner | Sega ALLS APM3 (§6.3k): 64-bit, touch, cabinet data |
| `puyo-puyo-e-sports` | Puyo Puyo e-Sports | apm3 | user 100% (2026-11-06), icon green; headless: Aime cards (terms, saved), play, test mode | Sega ALLS APM3 (§6.3k): 64-bit, same-program test mode |
| `milkchan` | Milkchan | apm3 | user 100% (2026-11-06); headless: Aime cards, story, test mode | Sega ALLS APM3 (§6.3k): 32-bit, .NET test program |
| `koihime-enbu-ryorairai-v3` | Koihime Enbu RyoRaiRai Version 3 | apm3 | user 100% (2026-11-06); headless: Aime cards, modes, character select, test mode; no network versus | Sega ALLS APM3 (§6.3k): 32-bit, same-program test mode |
| `goonya-fighter` | Goonya Fighter | apm3 | user 100% (2026-11-06); headless: Aime cards, play, test mode | Sega ALLS APM3 (§6.3k): Unity 64-bit, game and test program in folders |
| `shanghai-iv-ryuumon-hiyaku` | Shanghai IV Ryuumon Hiyaku | apm3 | user 100% (2026-11-06); headless: Aime cards (player saved), play, test mode | Sega ALLS APM3 (§6.3k): Unity 64-bit, `X:\lib\apm.dll` (`run_drives`) |
| `rolling-gunner` | Rolling Gunner | apm3 | user 100% (2026-11-06), full screen (-f); headless: Aime cards, tutorial, test mode | Sega ALLS APM3 (§6.3k): 32-bit SDL2, `C:\SDGW\sound` (`c_folders`) |
| `cotton-rock-n-roll` | Cotton Rock 'n' Roll | apm3 | user 100% (2026-11-07); headless: Aime cards, story, play, game over saved (ranking), test mode | Sega ALLS APM3 (§6.3k): 32-bit OpenGL, test program `gametest.exe` (.NET) |
| `dead-or-alive-6` | Dead or Alive 6 | apm3 | user 100% (2026-11-09); headless: Aime cards (player saved at game over, reloaded), solo and in-store versus against the CPU, test mode and back, network icon green; no network versus | Sega ALLS APM3 (§6.3k): 64-bit Direct3D 11, game id SDFM, `WAL_APM3_GS_ONLINE`, test program `gametest.exe` (.NET) |
| `umihara-kawase-fresh` | Umihara Kawase Fresh! for AC | apm3 | user 100% (2026-11-08), jump on b1 (left Ctrl); headless: Aime cards (player loaded, rankings), Time Attack stage start, test mode | Sega ALLS APM3 (§6.3k): 32-bit OpenGL, game id SDGU, test program `gametest.exe` (.NET) |
| `tapping-skill-test` | Tapping Skill Test | apm3 | user ok (2026-11-08): touch (mouse / gun), pinch = two finger pinch around the touch point (b2 / b3, mouse wheel; 2026-11-29); headless: Aime cards (player loaded), minigames, test mode | Sega ALLS APM3 (§6.3k): 64-bit D3D11 touch game, I/O read as a winmm joystick (`WAL_APM3_JOYSTICK`), pinch = two pointers (`WAL_APM3_POINTER_PINCH`) |
| `virtua-fighter-3tb-online` | Virtua Fighter 3tb Online | apm3 | user 100% (2026-11-07), network icon green; headless: Aime cards (terms, user data, saved), team battle play, test mode and back | Sega ALLS APM3 (§6.3k): 64-bit Direct3D 11, Model 3 game in `pre3`, same-program test mode |
| `virtua-fighter-esports` | Virtua Fighter eSports | apm3 | headless (2026-11-07): Aime cards (terms, new player saved), guest and Aime arcade play, test mode (`vf5fs\vfes.exe`) and back, network icon green; no network versus | Sega ALLS APM3 (§6.3k): Dragon Engine front end + VF5FS core DLL (ABAAS client), test program in `vf5fs\` |
| `dengeki-bunko-fighting-climax-apm3` | Dengeki Bunko: Fighting Climax (APM3) | apm3 | user 100% (2026-11-06); headless: online, Aime cards, CPU fights | Sega ALLS APM3 (§6.3k): 32-bit Direct3D 9, network state patches, `Aime_getConfirm` AimeDB |
| `guilty-gear-xrd-rev2-apm3` | Guilty Gear Xrd REV 2 (APM3) | apm3 | user 100% (2026-11-06): Aime cards, the player saved and reloaded, test menu, full screen | Sega ALLS APM3 (§6.3k): 32-bit Unreal Engine 3, Direct3D 9, built-in link client not started, title server by `gethostbyname` |
| `guilty-gear-strive` | Guilty Gear -Strive- | apm3 | user 100% (2026-11-06): Aime cards, the player saved and reloaded, test menu, full screen; LOCAL plays alone against a still P2, no network versus | Sega ALLS APM3 (§6.3k): Unreal Engine 4, 64-bit, Direct3D 11, Arc System Works' own game server (`tl.rs`, WinINet) |
| `blazblue-cross-tag-battle` | BlazBlue: Cross Tag Battle (APM3) | apm3 | user 100% (2026-11-07): Aime cards, points, practice rooms against the CPU (Lv.1), player saved and reloaded, test menu; no network versus | Sega ALLS APM3 (§6.3k): 32-bit Direct3D 9, Arc System Works' own game server (`bb.rs`, WinINet), app root `W:\` |
| `koihime-enbu` | Koihime Enbu | ringedge | works (user: 100%) | RingEdge 2 (§6.3d), amLib 1.21 (2015 build), JVS on `\\.\mxjvs`, APM network client offline; its sprites are uploaded with an `UpdateTexture` DXVK refuses (1 source level, 11 destination levels): `WAL_D3D9_UPDATE_TEXTURE_FIX` copies level by level (else invisible characters) |
| `blade-arcus-from-shining` | Blade Arcus from Shining (2.10.00) | ringedge | works (user: 100%), Aime offline banner removed; no Aime card play | RingEdge 2 (§6.3d), `crus.exe` (OpenGL), amAime, JVS on `\\.\mxjvs`, profile patch: the attract banner's scene test always hides it (`0x1749b6:EB`) |
| `blade-strangers` | Blade Strangers (1.02.00, 1.3.2) | ringedge | works (user: 100%) | RingEdge 2 (§6.3d), `himekaku.exe` (OpenGL), amLib 1.21 (2015 build), JVS on `\\.\mxjvs`, APM network client offline |
| `caladrius-ac` | Caladrius AC | ringedge | works (user: 100%) | RingEdge 2 (§6.3d), `SILVER_AMP_R_ROM.exe`, JVS on `\\.\mxjvs`; its own init (no amLibInit) gives up on an invalid credit settings record (backup record 7, made by the system menu) and amCredit stays uninitialized (main loop spins): profile patch `0x13fc1:9090` goes on, amCreditInit takes its defaults |
| `melty-blood-actress-again-current-code-re2` | Melty Blood Actress Again Current Code (RE2) | ringedge | works (user: 100%) | RingEdge 2 (§6.3d), `MBAA_RWMasterBuild.exe.orig` (the dump's `.exe` is patched), amLib 1.21, JVS on COM4 |
| `phantom-breaker-another-code` | Phantom Breaker: Another Code | ringedge | works (user: 100%) | RingEdge 2 (§6.3d), `pbac_ringedge2.exe`, JVS on `\\.\mxjvs`; a windowed 800x600 device with its 16:9 picture in the middle 800x450: borderless screen-sized window, `WAL_D3D9_SOURCE` presents that band stretched; in game it also reads per player PC keys (P2 on the arrows, our P1 keys) and winmm joysticks: its keyboard reader patched out, joysticks hidden by default |
| `ge-sen-love-plus-pengo` | Ge-Sen Love Plus Pengo! | ringedge | works (user: 100%) | RingEdge 2 (§6.3d), `glpp.exe`, JVS on COM4, DIP switches `8F` (resolution bits valid: native 1280x720); it also reads winmm joysticks, hidden by default (a pad's axis at rest moved the ship) |
| `transformers-human-alliance` | Transformers: Human Alliance | ringedge | works (user: 100%) | RingEdge 2 (§6.3d), 2 lightguns on the JVS analog channels (`p2:` inputs), 20 general purpose outputs (else Error 6402), super I/O hardware monitor, keychip SSD proof, Wine large address aware; dumped executables with `.rdata` made read-only (R6002); test menu `TestMode_dumped.exe` (JVS on COM4, item fields zeroed by a patch, keychip records from its own image) |
| `guilty-gear-xrd-rev2` | Guilty Gear Xrd Rev 2 | ringedge | works (user: 100%) | RingEdge 2 (§6.3d), Unreal Engine 3, `Binaries/Win32/GuiltyGearXrd.exe` with `game.bat.orig`'s arguments (`-AUTH`), cabinet drive M: = the dump's SAVE folder, JVS on `\\.\mxjvs`; Aime banner (`AIME_OFFLINE`) skipped by a patch |
| `guilty-gear-xrd-sign` | Guilty Gear Xrd -SIGN- | ringedge | works (user: 100%) | as Xrd Rev 2 (same engine and Aime banner code, patch at its own address), `game.bat`'s arguments |
| `guilty-gear-xrd-revelator` | Guilty Gear Xrd -REVELATOR- | ringedge | works (user: 100%) | the version before Rev 2: as Xrd Rev 2 (same engine and Aime banner code, patch at its own address), `game.bat`'s arguments |
| `dengeki-bunko-fighting-climax` | Dengeki Bunko: Fighting Climax | ringedge | works (user: 100%) | RingEdge 2 (§6.3d), `RingGame.exe`, JVS on COM4; Aime banner choice skipped by a patch (as Under Night); vsync off (`DXVK_CONFIG` `d3d9.presentInterval = 0`), paced by the 60 fps limit: its vsync wait plus its own sleeps ran it at ~26 frames per second |
| `dengeki-bunko-fighting-climax-ignition` | Dengeki Bunko: Fighting Climax Ignition | ringedge | works (user: 100%) | as Fighting Climax, but `RingGame.exe.orig` (the .exe is a patched copy) and JVS on `\\.\mxjvs`; banner patch at its own address |
| `dead-or-alive-5-ultimate-arcade` | Dead or Alive 5 Ultimate Arcade | ringedge | works (user: 100%) | RingEdge 2 (§6.3d), `DOA5A.exe`, JVS on `\\.\mxjvs`, nothing game specific |
| `under-defeat-hd-plus` | Under Defeat HD+ | ringedge | works (user: 100%) | RingEdge 2 (§6.3d), `UDX_RINGEDGE.exe`, JVS on `\\.\mxjvs`, nothing game specific |
| `lets-go-island-3d` | Let's Go Island 3D: Lost on the Island of Tropics | ringedge | works (user: 100%) | RingEdge 1 (§6.3d), `LGI.exe`, JVS on `\\.\mxjvs` with 20 outputs and the 2 guns on analog channels 1-4 (Y/X per player, inverted; else Error 6402); test menu `-TestMode`; runs in its 2D mode |
| `lets-go-island-ringwide` | Let's Go Island: Lost on the Island of Tropics (RingWide) | ringedge | works (user: 100%) | RingWide (platform AAM), `LGI_RingW_F_safe.exe`, the RingEdge 3D version's setup: `\\.\mxjvs`, 20 outputs, guns on analog channels 1-4 (Y/X per player, inverted); challenge file `MACtbl/SBUH_Table.dat`; test menu `-TestMode`; the cabinet's 1024x600 window restored in its settings table (`data/Fraw/fwDataDB/fwDataDB_Application.txt`, the dump's says 1920x1080: test menu and crosshairs, laid out in the 1024x600 frontend, drawn far right and low), shown as a borderless screen-sized window (`WAL_WINDOW_SIZE`, `WAL_WINDOW_POPUP`, `WAL_D3D9_WINDOWED_SIZE`) |
| `sega-golden-gun` | SEGA Golden Gun | ringedge | works (user: 100%) | RingWide (platform AAM), `fs\RingGunR_RingWide.exe` (game.bat runs `exe\` from `fs`; same file), JVS on `\\.\mxjvs` (test menu `TestMode.exe -t`: COM4), 20 outputs, guns on analog channels 1-4 (X/Y per player, not inverted); challenge file `SBVE_Table.dat` missing from the dump: generated; shader `#include` (d3dx hook); 1360x768 window forced fullscreen (borderless fallback) |
| `dream-raiders` | Dream Raiders | ringedge | works (user: 100%) | RingWide (platform AAM), `prg\Game.exe` (game.bat's path: the game reads `Game.ini` and `Data` from its folder's parent; a dump with it at the root needs it moved), JVS on `\\.\mxjvs`, 20 outputs, guns on analog channels 1-4 (Y/X per player, inverted); region 04 on the keychip and the EEPROM's static record (else error 0903), a credit settings record in SRAM (else error 0025 and a hang); challenge file `SBXM_Table.dat` generated; test menu `T`; the cabinet's 1280x720 in its `Game.ini` (the dump's says 1920x1080: logos and menus at their 1280x720 pixel size, small in the middle, the picture cut on other screens) and main board DIP switches (`WAL_RINGEDGE_DIPSW` `CF`: switches 5-7 = 1280x720 per the manual; 5-7 on = 1920x1080), shown in a borderless screen-sized window with 16:9 kept (`WAL_WINDOW_SIZE`, `WAL_WINDOW_POPUP`, `WAL_D3D9_WINDOWED_SIZE`, `WAL_D3D9_ASPECT`); the test menu's GAME ENTRY MODE INDEPENDENT (SHARE, the EEPROM's default: one start seats both players, one energy bar), CONTINUATION ON, SEAT MOTION DISABLE written in the EEPROM's game settings record at each boot (`WAL_RINGEDGE_GAME_SETTINGS`); a player's sight only while that player plays (status at +0x118ff60 not 0: patched sight drawer and sprite) |
| `operation-ghost` | Operation G.H.O.S.T. | ringedge | works (user: 100%) | RingWide (platform AAM), `gs2.exe.ori` (the dump's original executable; game.bat's `gs2.exe.bak`), XACT 3 sound (`xact`), JVS on `\\.\mxjvs`, 20 outputs, guns on analog channels 1-4 (X/Y per player); gun buttons trigger, screen out (reload: off screen or right button, with change), action, change; region 01 on the EEPROM's static record and a credit settings record in SRAM (else amCredit not initialized: no credit, then error 3005); 1024x600 fullscreen device made a 1024x600 back buffer in a screen-sized window (else 1024x768, picture in part of it); challenge file `SBWA_Table.dat` generated; test menu `-testmode` |
| `target-bravo-operation-ghost` | Target Bravo: Operation G.H.O.S.T. | ringedge | works (user: 100%) | the newer version of Operation G.H.O.S.T., its setup: `gs2.exe.original`, game id SDDV (the dump's `SDDV_Table.dat`), region 04 (keychip and board, `gs2.ini` Region=4), credit record, 1024x600 back buffer in a screen-sized window, same gun buttons; LED board (COM2/COM3) absent (WARNING NO LED BOARD, one handled exception); its stage select's WMV thumbnails crashed GE-Proton's winedmo (runner hotfix `winedmo-sws-padded-output`, §3) |
| `medal-no-gunman` | Medal no Gunman | ringedge | works (user: mouse) | RingWide (platform AAM) medal game, one satellite standalone (`e_NetMgr_Enable=0`): `exe\gunman_dxF.exe` (final build); 1024x768 (DIP BF), region 01 on the EEPROM's static record, credit record; its 2009 amPlatform needs a SMBIOS table of a real size (padded with inactive structures, else no platform id: amBackup fails, error 0903); guns, gun buttons and medals on the satellite's own I/O board on COM1 (`WAL_RINGEDGE_GUNMAN_BOARD`, payload `gunman.rs`: JVS framing, commands 0x60-0x75), not JVS; coin = 10 medals (`WAL_RINGEDGE_GUNMAN_MEDALS`), Start = payout button (skips gun 2 in the controller adjustment); reload: right button or shooting off screen; without the board the game stores error 3111 in SRAM (delete `exe\sv` to clear); its boot state files (`gunman_initialize.txt`, `gunman_lamp_sate.txt`, `gunman_error_sate.txt`) in the cabinet's `C:\Documents and Settings\AppUser\`, redirected to `exe\sv\AppUser` (without the folder every boot ends on "Error Information" and hands over to the test menu); free play: the credit kept at 100 or more (`WAL_RINGEDGE_GUNMAN_CREDITS`, the u16 behind the credit manager at rva 0x68d378) and reloads free (`WAL_PATCHES`: the credit bullet counter's reload and "can reload" vtable slots, which charge a medal per bullet, pointed at the base counter's) |
| `super-monkey-ball-ticket-blitz` | Super Monkey Ball Ticket Blitz | ringedge | works (user: 100%) | RingWide (platform AAM) ticket game, trackball: `prjMonkey_tv_final.exe` (game.bat: `-noerror -fullscreen`, test menu `-t`); the executable's drive letter selects its mode (X: product: amLib, JVS, `SBVJ_Table.dat.product`; Z: development; else a PC build without I/O), patched to always X:; JVS with 20 outputs (it wants 16 at least: "JVSNode[0] does not satisfies function"); the trackball is DirectInput's system mouse (relative), the left stick / keyboard arrows added to it (`WAL_DINPUT_MOUSE_STICK`); its check for 2 mice in the raw input list (else error 1001) patched; the dump's exe is a 1920x1080 hack whose attract mode 2D stays at 1280x720 positions: the original 1280x720 restored (4 immediates), windowed in a screen-sized popup, 16:9; free play by default (amCreditInit returns -5, defaults) |
| `lets-go-safari` | Let's Go Safari | ringedge | works (user: 100%) | RingWide (platform AAM) kids' driving game: `GameSampR_RingWide.exe` (test menu program `GameTestR_RingWide.exe`); JVS on COM4, the board 837-14895 in "FE MODE" (`WAL_TYPEX_JVS_IDENTIFIER`, 1 player x 22 switches, 20 outputs; else error 6402); amStorage on mxstorage 40114 (else a minute's wait, error 1001); region 04 (English; 08 Chinese; keychip and board), credit record; challenge file `SDAX_Table.dat` generated; course buttons 1-4 = JVS buttons 3-6 (pad A B X Y), wheel = HANDLE R / L (buttons 9 / 10), a rotary encoder pulsed while left / right are held (`WAL_TYPEX_JVS_PULSE`); no analog channel read |
| `lady-luck` | Lady Luck | ringedge | works (user: 100%) | RingWide (platform AAM) medal slot machine satellite (game id SBXF), `App_Release.exe` alone (game.bat's `mbcom.exe`, the network medal bank, and `AimeReader.exe` not needed); 1280x1024 (DIP DF), region 01, credit record, challenge file `Data/amFile/SBXF_Table.dat`; its boards from `Data/script/game_conf.lua` (`IOBoardComPort` 3, `TouchPanelComPort` 1, `CPBoardComPort` 5; 0 = unused, debug): the I/O board on COM3 is Medal no Gunman's protocol with its own switches (`WAL_RINGEDGE_MEDAL_IO`, `satellite.rs`: selector panel / main door closed, reset key = service, transfer; medals counted by `66 0C`, coin = 10 medals), the control panel board on COM5 (`WAL_RINGEDGE_CP_BOARD`: buttons select 1-5, start, payout through command `81`), a 3M MicroTouch EX II on COM1 (`WAL_RINGEDGE_MICROTOUCH`, `microtouch.rs`: the mouse, its left button = b8; format tablet reports streamed through the serial layer's idle callback, Y up; the game's default calibration fits). A fresh backup shows error 3001 until the reset key (service) is turned. The game saves the I/O board's last command list in backup RAM and restores it at boot, then reads the `74` handshake reply against it (its checksum as a report: error 3105 at every boot once a payout saved the list): patched to restore it empty (`WAL_PATCHES` 0x2deac). Payout (b6) pays the medals out |
| `sonic-dash-extreme` | Sonic Dash Extreme | seganu | works (user: 100%); headless tests (2026-11-08): attract, coins, start, character select, play, tickets dispensed during play and at the end, back to attract, test menu and back; not user-verified | Sega Nu SX (§6.3m): AMEX board devices, keychip driver, registry values, JVS with 24 outputs and the ticket dispenser (`WAL_TYPEX_JVS_TICKETS`), portrait window in the dump's bezel |
| `luigis-mansion-arcade` | Luigi's Mansion Arcade | seganu | user (2026-11-08): "game is working perfect" (aim, start, play); headless tests: attract, coins, service, free play from a blank backup; user (2026-11-23): stage 3 plays (its stage select door, locked in this build, opened by a game patch) | Sega Nu (§6.3m), 64-bit: the Capcom protector's game started once unpacked (`WAL_SEGANU_UNPACK`), the I/O board on COM1 (guns, coins, switches; `WAL_SEGANU_LMAIO`), free play in the game's coin settings |
| `project-diva-arcade-future-tone` | Hatsune Miku Project DIVA Arcade Future Tone | seganu | user (2026-11-16): "game working 100%" (picture, sound, play); headless tests: startup checks, attract (3D PVs), touch, new Aime card registration, a song played to its result (level up saved), next stage | Sega Nu (§6.3m), 64-bit OpenGL: NVIDIA assembly translated (NV_gpu_program5 parameter buffer emulated), Elo touch, TN32 Aime, touch slider, ARTEMiS' title server |
| `mario-and-sonic-at-rio-2016-olympic-games` | Mario & Sonic at the Rio 2016 Olympic Games | alls | works (user); headless tests (2026-11-08): power-on test, attract, coins, mode / character / event select, 100m race to the result, test menu input test; user (2026-11-08): Aime name registration, two card sessions, the save kept | Nu 1.1 with amdaemon (§6.3l): AMEX board JVS in amdaemon (`WAL_ALLS_JVS`), LED board on COM12, levers layout, amRtc sync patch, Aime (837-15286) and the CTS game server (player names and saves kept) |
| `initial-d-arcade-stage-zero` | Initial D ARCADE STAGE Zero | alls | user 100% (2026-11-10), English option user OK; headless tests: attract, guest story race, new Aime player (registration, team, car, race, saved), returning player loaded, test menu network test | Nu 1.1 with amdaemon (§6.3l), segatools idzhook reimplemented: AMEX JVS with the H shifter layout, FFB COM1, LED 15070 COM11, its store server (ServerBox) started with the payload, the IDZ game server (ARTEMiS + minime protocol), billing for Aime |
| `initial-d-arcade-stage-zero-ver-2` | Initial D ARCADE STAGE Zero Ver.2 | alls | user 100% (2026-11-10), English; headless tests: guest race, new Aime player saved, returning player loaded | Version 2.30 (§6.3l): Ver.1's board and profile, the game server's 2.10 / 2.30 protocol (minime v016 + ARTEMiS + the game's own parser for the 2.30 profile) |
| `chunithm-star` | CHUNITHM STAR | alls | user (2026-11-09): "working 100%" (Aime login, play, audio, touchpad slider); headless tests: power-on test, card registration, name entry, tutorial | Nu 1.1 without amdaemon (§6.3l, `WAL_ALLS_BOARD=chuni`): slider COM1, air sensors on JVS, LED boards COM10/11, Aime reader in aimeReaderHost, distribution server in the EEPROM, title server, billing TLS server, RTC privileges, WASAPI shared (CRI 24-in-32), windowed device, touchpad slider (`input.touch`) |
| `chunithm-star-plus` | CHUNITHM STAR PLUS | alls | user (2026-11-09): "working 100%"; headless tests: card login, registration, name entry | as CHUNITHM STAR, title uri `/SDBT/125/` |
| `chunithm-plus` | CHUNITHM PLUS | alls | headless tests (2026-11-09): attract, card login, tutorial with the slider, billing over TLS 1.0 | as CHUNITHM STAR, title uri `/SDBT/106/` |
| `chunithm` | CHUNITHM | alls | user (2026-11-12): "game works fine" (Aime card created); headless tests: attract, free play, card login, registration, tutorial with the slider | as CHUNITHM STAR, title uri `/SDBT/100/` |
| `chunithm-air` | CHUNITHM AIR | alls | headless tests (2026-11-12): attract, free play, card login, registration, tutorial with the slider | as CHUNITHM STAR, title uri `/SDBT/110/` |
| `chunithm-air-plus` | CHUNITHM AIR PLUS | alls | headless tests (2026-11-12): attract, free play, card login, registration, trial play, name entry, tutorial | as CHUNITHM STAR, title uri `/SDBT/115/` |
| `chunithm-amazon` | CHUNITHM AMAZON | alls | headless tests (2026-11-12): attract, free play, card login, registration, tutorial with the slider | as CHUNITHM STAR, title uri `/SDBT/130/` |
| `chunithm-amazon-plus` | CHUNITHM AMAZON PLUS | alls | headless tests (2026-11-12): attract, free play, card login, registration, tutorial with the slider | as CHUNITHM STAR, title uri `/SDBT/135/` |
| `chunithm-crystal` | CHUNITHM CRYSTAL | alls | headless tests (2026-11-12): attract, free play, card login, registration, tutorial with the slider | as CHUNITHM STAR, title uri `/SDBT/140/` |
| `chunithm-crystal-plus` | CHUNITHM CRYSTAL PLUS | alls | headless tests (2026-11-12): attract, free play, card login, registration, trial play, name entry, tutorial; with SEGAguide's unpacked executables (the dump's are protected) | as CHUNITHM PARADISE LOST, title uri `/SDBT/145/` |
| `chunithm-paradise-lost` | CHUNITHM PARADISE LOST | alls | headless tests (2026-11-10): title server, card login, tutorial with the slider; with SEGAguide's unpacked executables (the dump's are protected) | as CHUNITHM STAR, title uri `/SDBT/150/` |
| `crossbeats-rev-sunrise` | crossbeats REV. SUNRiSE | alls | user (2026-11-12): "the game seem to work perfectly" (mouse touch, red dot, Aime login with PIN, profile load); headless tests: boot, ALL.Net, game server tables, coins, touch, card sign-up | Nu 1.1 without amdaemon (§6.3l, `WAL_ALLS_BOARD=cxb`): CommIo / CommLamp exports, WM_TOUCH, TN32 Aime reader COM12, options after 0060, billing type 0, ARTEMiS game server (WinHTTP body order fix) |
| `wonderland-wars` | Wonderland Wars | alls | user (2026-11-13, desktop): boots, touchpad pen OK, guest play; headless: power-on and network tests, shader cache | Nu 1.1 without amdaemon (§6.3l, `WAL_ALLS_BOARD=wlw`): 3M touch COM1, 837-15312 pen board COM12, amVideo ordinals, Cg shader cache, server checks shortened; offline (no game server): guest only |
| `chunithm-superstar` | CHUNITHM SUPERSTAR | alls | not running (2026-11-09): protected executables, amdaemon dies under Wine (direct system calls) | ALLS with amdaemon (§6.3l, `WAL_ALLS_BOARD=chusan`): profile, IO4 air sensors, slider, LED boards, title server ready |
| `chunithm-new` | CHUNITHM NEW!! | alls | user (2026-11-16, desktop): "game working 100%" (mouse with red dot, menus, Aime card); headless: power-on from a fresh backup, card login, new player, tutorial with the slider; with SEGAguide's unpacked 2.02 executables (the dump's are protected) | ALLS with amdaemon (§6.3l, `WAL_ALLS_BOARD=chusan`): ALL.Net auth 1.0 (Auth V2 not emulable), ARTEMiS NEW title server (matching, Card Maker), cabinet group off in the backup and the game's defaults |
| `ongeki` | O.N.G.E.K.I. | alls | works (user: 100%); headless tests (2026-11-15): power-on test, attract, new Aime player (registration, name entry, news, story chapter 0) | ALLS with amdaemon (§6.3l, `WAL_ALLS_BOARD=ongeki`): IO4 buttons and lever, LED 15093-06 COM3 and VFD COM2 (Mono DllImports), backup factory settings fixed (group OFF, lever range), ARTEMiS title server in amdaemon (`{allnet}` URI), Mono clock, mu3.ini IgnoreError (no QR cameras) |
| `ongeki-plus` | O.N.G.E.K.I. PLUS | alls | headless tests (2026-11-15): power-on, new Aime player, story, tutorial song (55-60 FPS) | `ongeki`'s (§6.3l), version 1.05: its newer amdaemon's Sleep(0) patch, title URI /SDDT/105/ |
| `ongeki-summer` | O.N.G.E.K.I. SUMMER | alls | headless tests (2026-11-15): power-on, new Aime player, story, tutorial song (57-60 FPS) | `ongeki`'s (§6.3l), version 1.10: the same amdaemon patch as PLUS, title URI /SDDT/110/ |
| `ongeki-bright-memory` | O.N.G.E.K.I. bright MEMORY | alls | headless tests (2026-11-16, dump 1.45): boot, title server (data 1.45.00, options A001-A028), new Aime player (name entry, login bonus, story, tutorial song) to the save | `ongeki`'s (§6.3l): packed images, SEGAguide's unpacked 1.45 set and ICFs, Sleep patch +0x26fd, title URI /SDDT/145/ |
| `ongeki-re-fresh-152` | O.N.G.E.K.I. Re:Fresh 1.52 | alls | headless tests (2026-11-15): boot, title server (data 1.50.00, plain requests), new Aime player to the save | `ongeki`'s (§6.3l): Re:Fresh 1.50's unpacked set with the 1.52 update, options A001-A052 and AOMN, `plain_requests`, Sleep patch +0x26fd, title URI /SDDT/152/ |
| `kemono-friends-3-planet-tours` | Kemono Friends 3 Planet Tours | alls | user (2026-11-16, desktop): "game 100% working"; headless: self test, attract, new Aime player (name, tutorial, card printed, saved), returning player, card scene, battle | Nu SX with amdaemon (§6.3l, `WAL_ALLS_BOARD=kemono`): keychip model type, cabinet user / Windows 8.1, LED board via SerialPortAPI, CHC-C300 printer, two virtual webcams with the printed cards in the card slot, its own title server (players, ranking) |
| `teratoma` | Teratoma: The Last Rebellion | ringedge | works (user: 100%) | Skonec 2014 lightgun game on the Operation G.H.O.S.T. engine (amLib, gs2.ini, game id `SBWA`, RingWide platform AAM). `TT.exe` is packed: `wal-loader` (`WAL_LOADER_TERATOMA`, `crates/loader/src/teratoma.rs`, SHA-256 checked) runs the unpacker past its checks and loads the payload from the game's startup call. Its code calls the system through the packer's stubs: `WAL_PACKED_IMPORTS=kernel32.dll,setupapi.dll,d3d9.dll` hot patches kernelbase's functions (setupapi's and d3d9's: the unpacked import table's pointers). Its 1280x720 fullscreen device (no such mode on a 1600x1200 Xorg screen) made a 1280x720 back buffer in a borderless screen-sized window, stretched (`WAL_D3D9_WINDOWED_SIZE`, `WAL_WINDOW_POPUP`, `WAL_WINDOW_SIZE`). The dump's `root/lua/Sound/Sound.lua` wraps the game's (music and gun shot at 0.25, dialogue doubled): the game's own script, extracted from it, put back (`files`). The dump's gs2.ini (PC mouse mode) replaced by a profile file with `EnableAMLib`, `EnableJvs`, `GunController` on: amLib's JVS on `mxjvs`, the game's own JVS reader (guns, buttons, coins) on the first COM port Windows lists (`COM*`), an overlapped reader (`WaitCommEvent`, reads armed after each reply: `WAL_SERIAL_PENDING_READS`, replies 2 ms after the write's completion, else polled 5 times a second). Test menu: F2 sets `root/TestMode.sac` and asks amMaster for the next application, it stays: the payload ends it after 2 s, the launcher starts it again. The protector's watchdog threads end the game about a minute into a level (`TerminateProcess` from +0x28162a6, not every run): ignored (`WAL_IGNORE_TERMINATE_FROM`). `logo.avi` and the promo movie are WMV2 re-encodes in the dump; the in-game movies WMV3 |
| `chaos-code-ringwide` | Chaos Code (RingWide) | ringedge | works (user: 100%) | RingWide boards in the RingEdge payload |
| `ko-drive` | K.O. Drive | ringedge | works (user: 100%); cabinet link across PCs | RingWide; cabinet link across PCs (§6.8) |
| `sega-racing-classic` | SEGA Racing Classic | ringedge | works (user: 100%); cabinet link across PCs | cabinet link across PCs (§6.8); RingWide |
| `sonic-sega-all-stars-racing` | Sonic & Sega All-Stars Racing | ringedge | works (user: 100%); cabinet link across PCs | cabinet link across PCs (§6.8); RingWide |
| `melty-blood-actress-again-current-code-ringwide` | Melty Blood Actress Again Current Code (RingWide) | ringedge | works (user: 100%), 4:3 | RingWide: fake DirectInput button box (`WAL_DINPUT_BOARD`), EEPROM region record, DIP switches 1024x768 |
| `initial-d-arcade-stage-6` | Initial D Arcade Stage 6 AA | ringedge | works (user: full screen, inputs, cards, offline); force feedback not felt on a wheel | OpenGL Cg shader fix (`WAL_RINGEDGE_CG_FIX`), drive board on COM1, IC card emulated |
| `initial-d-arcade-stage-7` | Initial D Arcade Stage 7 AAX | ringedge | works (full screen, cards, offline) | as Initial D 6: shader cache writes redirected, IC card chip emulated |
| `initial-d-arcade-stage-8` | Initial D Arcade Stage 8 Infinity | ringedge | works (full screen, cards, offline) | as Initial D 7, zeroed heap |
| `pleasant-goat-and-big-big-wolf-happy-happy-playground` | Pleasant Goat and Big Big Wolf Happy Happy Playground | ringedge | title, attract and coins verified; gameplay, sound, payout not verified | JVS dispenser-ready switch (`WAL_TYPEX_JVS_LAYOUT=happy-playground`), board EEPROM and keychip region 04 / model 02 |
| `puyo-puyo-quest-arcade` | Puyo Puyo!! Quest Arcade | ringedge | user 100% (2026-11-13, desktop); headless: coins, login, map | RingEdge 2 |
| `transformers-shadows-rising` | Transformers: Shadows Rising | segashell | works (user: 100%), test menu (user) | Sega Amusements Shell PC (§6.3e), 2 lightguns, lever on right/middle click, free play; native 1280x720 (option: 1920x1080), vsync and 60 fps limit; test menu: the Shell's `Shell.exe` on TEST (straight into its test menu, inputs written in its memory, exit back to the game), gun calibration saved in `ShellData.ini` (read by the game) |
| `revolt` | Re-Volt (Tsunami cabinet) | tsunami | works (user: 100%): the cabinet's shell `Tsunami\TVTSHELL.EXE` (dump `games/arcadepc/revolt`), its console then `ReVolt.exe -coinop`; coin then the gas pedal starts a race; wheel, pedals and cabinet buttons through the TsuInput object (GetJoyInfo) | wal-loader, `TsuInput` + `TsuMotion` (idle motion seat) COM objects emulated in the payload, Wine DirectDraw, Wine DirectInput with host joysticks hidden, dump's `tsunet.dll` registered in-proc + adapter-walk patched; `tvtopcon.rs`: the cabinet software (shell, console `tvtopcon.exe`, `Launch.exe`) — Re-Volt registered in `Software\Tsunami\Apps` (profile's `launch.reg`), hardware version and null motion driver (`mdi_null.dll`) set, the console's adapter walk, license and boot waits patched, its programs started through `wal-loader`, its display mode changes kept to the operator console and undone (a 16-bit desktop hid the car bodies), the shell's reboot ending it; a dump whose `.windowsloader` is `ReVolt.exe` runs `-launchGame` (profile `args`) — see docs/REVOLT-DEBUG.md |
| `storm-racer-g` | Storm Racer G | wahlap | works (user: 100%) | cabinet link across PCs (§6.8); `bin/racing.exe` (debug build), `usb_io.dll` replaced (wheel, gas, brake, coin switch, boost; start = its own Enter key, real keyboard and XInput hidden), force feedback (centering spring by speed, off-road vibration), WMV9 movies (`WMV9VCM.dll` in `bin/`, Wine AVIStreamRead fix), asserts answered, missing checkpoint billboards skipped, full screen |
| `storm-rider` | Storm Rider | wahlap | works (user: 100%) | cabinet link across PCs (§6.8); `all_test/game/Gold/motobike.exe` (unprotected build), `motobikeio.dll` replaced (handlebar, throttle, brake, boost, menu buttons, coin counter, board memory in `assets/motobikeio.mem`, uncalibrated channels full range), dongle class answered, start = its own Enter key (real keyboard and XInput hidden), WMV9 movies, full screen |
| `ford-racing-full-blown` | Ford Racing Full Blown | europar | works (user: 100%); cabinet link across PCs | `FordRacing/fordracing.exe`, `inpout32.dll` replaced: Happ UGCI HID board (wheel, pedals, shift up/down, start, view), the GameShell's credits (coins, free play option), parallel port force feedback, 1024x768 (option); cabinet link across PCs (§6.8); test menu (the GameShell's) not yet |
| `sega-rally-3` | SEGA Rally 3 | europar | works (user: 100%); cabinet link across PCs | cabinet link across PCs (§6.8); `Rally/Rally.exe`, payload as `xinput1_3.dll` (native override; `inpout32.dll` loaded at run time = the payload): HID board vendor 0x1043 (wheel, gas, brake, shift up/down, handbrake, view, start), force feedback port 0x1020, credits counted in the game (coin = 1 credit, free play option), 1280x720 or 1920x1080 (in-race texts recentered) |
| `showdown` | Showdown | segashell | works (user: 100%); cabinet link across PCs | cabinet link across PCs (§6.8); `Showdown/Showdown.exe` (§6.3e), Rapture3D 2.7.4 DLLs in the dump, the Shell's DSW protocol (cabinet configuration, credits, free play option), fake DirectInput "SEGA IO Controller" (wheel, pedals, start, view, boost, reset, music), parallel port force feedback (0x378), Shell paths and settings patched, PC inputs hidden |
| `grid` | GRID | europar | works (user: 100%); cabinet link across PCs | cabinet link across PCs (§6.8); `Sega/Grid/GRID.exe`, payload as `inpout32.dll`: its board a fake DirectInput "SEGA IO Controller" (wheel X, brake Z, gas Rx, start, view, reset, gears, look back), the Sega Shell window on its command line (`/h=`, coins, credits), force feedback port 0x1020, boot crash skipped, XInput hidden |
| `daytona-championship-usa` | Daytona Championship USA | europar | works (user: 100%); the manual gearbox not engaged (the race in automatic); cabinet link across PCs | cabinet link across PCs (§6.8); `Daytona/Daytona.exe` (the dump's original `bkp.exe`), wal-loader: fake DirectInput "SEGA IO Controller" (wheel, gas, brake, start, shift up/down, H gears, views), the Sega Shell over TCP 18888 (credits, free play, security answers), InpWrapper force feedback, Wine's qcap disabled (heap corruption), a borderless window of the screen's size |
| `daytona-championship-usa-new-season-edition` | Daytona Championship USA New Season Edition | europar | works (user: 100%); the manual gearbox not engaged (the race in automatic); cabinet link across PCs | cabinet link across PCs (§6.8); `Sega/Daytona/Daytona.exe`, as the first edition; the shell's cabinet SKU (else NETWORK DISCOVERY) |
| `men-in-black` | Men In Black | europar | works (headless test: attract, coins and free play, both players, guns aimed and shooting; user played on the desktop) | `MIB.exe` (Unity 2020 Mono, 64-bit), wal-loader64: Unity's input functions answered with the guns, the shell over TCP 18888 (credits, free play, security answers), `ShellData` settings from the profile, no lamp board |
| `mission-impossible-arcade` | Mission: Impossible Arcade | europar | works (user: 100%; headless test: attract, coins and free play, both players, guns aimed, both triggers shooting in a mission, mission 3 and a later stage chosen) | `Sega/MissionImpossible/MissionImpossible.exe` (Unity 2018.4 Mono, 64-bit), wal-loader64: Unity's joystick keys and axes answered with the guns (two triggers each), the shell over TCP 18888 ("MIG": credits, free play, security answers), `ShellData.ini` from the profile, every mission and stage selectable (option), Sinden cameras hidden from the lobby photo |
| `nobiteke-byon-byon` | Nobiteke! Byon Byon Daisakusen | konami | works (user: 100%) | `bin/byy.exe ..\ ..\` (§6.3h), `libacio.dll` replaced: HBHI board (switches, coins, two positional guns scaled onto the default calibration, security plugs), ICCA card reader, cabinet IP setup answered, e-Amusement offline (local mode), picture at the screen resolution in a borderless window |
| `gashaaaan` | Gashaaaan | konami | works (user: 100%; headless test) | `bin/ballshooting.exe` (§6.3h), `iob.dll` replaced: I/O board (buttons, coins, ball supply, plugs), ballio's camera board answered (ball hits from the guns), the two overlapping screens shown as one picture, E:/F: save drives, OpenGL crosshairs |
| `gashaaaan-refill` | Gashaaaan Refill! | konami | works (user: 100%) | `IG2/exec_root/gasya.exe` (§6.3h), `libbms.dll` replaced: BM-System (credits, e-Amusement offline), ig2ACLib's boards without hardware and its inputs answered (buttons, coins, ball hits from the guns), two screens in one window, E:/F: save drives, crosshairs |
| `otomedius` | Otomedius | konami | works (user: 100%) | `otomedius.exe` (§6.3h), `libacio.dll` replaced: PJEI board (stick, buttons, coins, security plug), card reader, the libbms imports (BM-System, e-Amusement offline) and libtouchpanel imports (touch screen from the mouse, fitted to the 5:4 picture) answered, missing `ChkSum.bin` data check passed, E:/F: save drives |
| `winning-eleven-2008` | Winning Eleven 2008 | konami | works (user: 100%), e-Amusement cards (loader's server) | `HCK/bin/game.exe` (§6.3h), `libacio.dll` replaced: PJEI board (arcade stick, buttons A-F), PS2 pad port, card reader, the libtouchpanel imports answered (touched only on the PIN screen), security plug of a player cabinet, the payload passed by the ROM check, `GetAdaptersInfo` fitted to the game's buffer, Realtek equalizer answered, Live Monitor off, fake e-Amusement server (services host, its own modules: player records, login, PIN touched), or e-Amusement off, D: (exe and sound.dll) to the dump root |
| `gti-club-supermini-festa` | GTI Club: Supermini Festa! | konami | works (user: 100%) | cabinet link across PCs (§6.8); `gti3.exe` (§6.3h), `libacio.dll` replaced: HBHI board (switches, coin stock, security plug), card reader; `dllibacio.dll` loads the payload: HGTH board (wheel and pedals scaled onto the game's calibration, motor torque and vibration as force feedback); boot calibration check passed, C: the only drive (boot time), wined3d |
| `winning-eleven-2012` | Winning Eleven 2012 | konami | works (user: 100%); e-Amusement cards (login, new player, match; save at a game's end not verified yet) | `contents/modules/weac12_bootstrap_release.dll` run by `wal-avs-boot.exe` (§6.3h, AVS 2.13 names, 30 MB heaps), region `WAL_KONAMI_DEST` (`A`: the product code `KCK-002` answered, English data); `libacio.dll` replaced: PJEI board, PS2 and PS3 pad ports, card reader; touch screen (serial panel in screen pixels, or the Japanese USB one and its COM1 LCD monitor) from the mouse, red pointer; e-Amusement (network on, PIN on the shuffled keypad, `easrv/kck.rs`, missing values read 0 at login) |
| `bishi-bashi-channel` | Bishi Bashi Channel | konami | works (user: 100%; headless: attract, a 1P game) | `contents/modules/bsch.dll` run by `wal-avs-boot64.exe` (§6.3h, AVS2 2.17, 64-bit); `libacio.dll` + `libacio_pix.dll` replaced: BMPU and PIX boards (4 players: R/G/B buttons, disks), card reader, LCD, kbt.dll answered; e-amusement off, network check skipped; exclusive WASAPI played shared |
| `the-bishi-bashi` | The Bishi Bashi | konami | works (user: 100%) | `launcher.exe` (§6.3h), `libacio.dll` replaced: HBHI board (3 players: red, green, blue, yellow buttons; player 3 on the analog channels), card reader, the libbms imports (BM-System offline); clock check skipped |
| `dance-dance-revolution-2013` | Dance Dance Revolution 2013 | konami | works (user: 100%), e-Amusement cards (loader's server) | `modules/mdxja_945.dll` run by `wal-avs-boot.exe` (§6.3h, AVS 2.15.8), payload loaded after it: P3IO (inputs, ACIO card readers, lights), FOOT / SATE / USBMEM serial boards, security plug signed for MDX, kbt dongles, codecs registered; P4IO + MDXF for hm65 |
| `yugioh-duel-terminal-6` | Yu-Gi-Oh! 5D's Duel Terminal 6 | konami | works (user: 100%) | `contents/exe/game.exe`, payload as libacio.dll: HBHI board + card dispenser, Pentel touch panel (COM1, libpenteltp's nopped edge jumps restored), default calibration, blank camera, red touch pointer |
| `hello-popn-music` | Hello! Pop'n Music | konami | works (user: 100%), e-Amusement cards for both players (loader's server) | `PMU/popn.dll` run by `wal-avs-boot.exe` (§6.3h, 30 MB heaps); `libacio.dll` replaced: HBHI board (2 players: OK, red, blue, yellow, green), a card reader per player (PIN typed); kbt.dll answered; DirectInput joystick config refused; e-AMUSEMENT option set with the server (`game` module as Asphyxia's plugin) |
| `metal-gear-arcade` | Metal Gear Arcade | konami | works (user: 100%), gun, e-Amusement cards (loader's server), test menu | `game/launch.dll` run by `wal-avs-boot.exe` (§6.3h); `libacio.dll` replaced: I36G cabinet and gun boards, gun aim (COM1), card reader; fake e-Amusement server (cards: touch, PIN typed by the reader; player data), or offline (boot error taken as non-fatal); free play set in the dump; 3D (line-interleaved) still on by default, START toggles |
| `steel-chronicle-victroopers` | Steel Chronicle Victroopers | konami | works (user: 100%), two flight sticks, touch screen (mouse or gun), e-Amusement cards (loader's server) | `arkkgg.dll` run by `wal-avs-boot.exe` (§6.3h, AVS2 2.16.7), `gamekgg.dll` the game; `libacio.dll` replaced: HBHI board (two flight sticks), card reader; touch screen (TwTouchDriver), LCD (COM1), TTC fonts split per face for Wine's GDI+, Japanese locale, settings marked calibrated, fake e-Amusement server (`WAL_KONAMI_EASRV`) |
| `silent-scope-bone-eater` | Silent Scope: Bone Eater (Widescreen Edition) | konami | works (user: 100%), gun or mouse, scope tap / hold | the edition's `game/BoneEater.exe` (§6.3h, a spice2x runtime: one 16:9 picture), the payload as its `dxva2.dll`: `../user` prepared (NVRAM mounts, full range gun calibration, free play), keys / gun (cursor) / scope key messages from the virtual sticks, real keyboard, mouse buttons and pads hidden, TTC fonts split per face |
| `road-fighters-3d` | Road Fighters 3D | konami | works (headless tests: attract, race, test menu) | `jgt.dll` run by `wal-avs-boot.exe` (§6.3h): AVS and e-Amusement booted from `prop/`, the cabinet's `kbt.dll`/`kld.dll` loaded; `libacio.dll` replaced: HBHI board (switches, H-pattern lever with a sequential gear, coins, security plug), card reader (workflow API); `libacioEx.dll` loads the payload: HGTH board (wheel and pedals, motor torque as force feedback); C: the only drive, wined3d |
| `contra-evolution` | Contra: Evolution | konami | works (user: 100%) | `AMContra.exe` (§6.3h), `libacio.dll` replaced (its MSVC-named imports, never called): controls on a fake DirectInput keyboard from the virtual sticks (the game's key table), coins from the COM1 control panel, clock reported set, GB2312 text (code page 936) |
| `wartran-troopers` | Wartran Troopers | konami | works (user: 100%) | `D00/game/game.exe` (§6.3h), `panicdialog.dll` replaced; COM2 pcio hub chain emulated (4 boards, firmware versions from the dump, switches, coin counter, security plug region `WAL_KONAMI_PLUG`), COM1 gun boards; the gun read replaced by the pointer; two monitors in one window (2 D3D8 devices presenting side by side); E: settings drive seeded from the dump's CFGs; DirectMusic tricks |
| `lethal-enforcers-3` | Lethal Enforcers 3 | konami | works (user: 100%), 1 gun, player 1's screen (rival's screen option), test menu | `game.exe` (§6.3h), `iob.dll` replaced (switches, coins), `gunio.dll` answered (gun boards booted); the gun read replaced by the pointer, off screen = cover/reload; `D:\D22\` paths made relative (data, DirectShow movies); boot CRC, clock and calibration checks skipped; E:/F: save drives; the game's two screens, player 1's alone shown (with one, its CPU rival crashed the stage start) |
| `lethal-enforcers-3-2p` | Lethal Enforcers 3 (2 players) | konami | works (user: 100%), 2 guns, 2 screens side by side, test menu | as `lethal-enforcers-3`, two adapters (`WAL_KONAMI_PLAYERS=2`): one 640x480 screen per player in one window (`two_screens.rs`), each gun aims at its own half |
| `coopers-9` | Cooper's 9 | konami | works (user: 100%), 2 guns, test menu | `game.exe`, a memory dump of the HASP-enveloped game: started by wal-loader with the payload as `inpout32.dll` (`payload_loader`); its imports rebuilt, `WinMain`'s instance fixed, HASP HL API answered, parallel port I/O board and guns (calibration skipped), `z:/data/bin` relative, saves on E: (`SAVE`), MP42 movies need the GE winedmo MP42 patch |
| `rainbow-bombergirl` | Rainbow Bomber Girl | konami | works (user: 100%) | `game.exe` (Unity 2017, 64-bit, §6.3h), the payload as `winhttp.dll`: BM-System's System, Io, Consume and Entry modules bound through Mono (watchdog, credits, test / service, export region, e-Amusement card: player created / loaded / saved by the payload), the I/O board's status handed to UsbIO (COM6 absent), the touch screen's touches; drawn at the cabinet's 2160x1920 desktop into a texture of the payload's, the two monitors and the bezel's marquee composed for the screen; `LC_ALL=en_US.UTF-8` |
| `castlevania-the-arcade` | Castlevania: The Arcade | konami | works (user: 100%), Little Witch unlocked; attract movie black | konami system |
| `silent-hill-the-arcade` | Silent Hill: The Arcade | konami | works (user: 100%) | konami system, GE-Proton movie restart fix |
| `action-deka` | Action Deka | konami | works (user: 100%) | konami system |
| `hyper-sports-2011-remake` | Hyper Sports 2011 Remake | konami | works (user: 100%) | `gf.dll` / Python game |
| `thrill-drive-4` | Thrill Drive 4: Crazy Streets | konami | works (user: 100%) | konami system |
| `chase-chase-jokers` | Chase Chase Jokers | konami | works (user: 100%) | 64-bit konami: libaio TBS board, trackball, touch, Mono field set |
| `galaxy-rangers` | Galaxy Rangers | arcadepc | works (headless tests: coins, start, level select, aim and shots, settings menu), 4 guns | `WXR.exe` (Unity, 64-bit, §6.3i), the dump's community `Assembly-CSharp.dll` (XInput guns): payload = `xinput1_3.dll`, four pads aiming with the guns (absolute left stick), shot off screen = reload; real keyboard/mouse filtered (user32's win32u imports, UnityPlayer's messages), F2 / arrows operator keys from test / directions; xinput1_4 disabled (payload loaded at start); profile `Controls.ini`: 1920x1080 full screen |
| `quick-shot-arcade` | Quick Shot Arcade | arcadepc | user 100% (2026-10-26: display, crosshair, logo, bezel), 1 gun | SpiderZSoft's Top Gun repack (Unity 2019.3, 32-bit, §6.3i): rebuilt dump (`QuickShot.exe`, `Main` patched to 1080x1920), the repack's BepInEx plugins (logo, DemulShooter): the payload is the plugin's TCP client (`WAL_DEMUL_PORT`) and posts its keys; `WAL_DESKTOP_SIZE=1080x1920` fitted on the screen |
| `top-gun-arcade` | Top Gun Arcade | arcadepc | user 100% (2026-10-26: display, crosshair, settings menu, bezel), 1 gun | SpiderZSoft's original (§6.3i), dump rebuilt from the repack's decrypted assembly without BepInEx (`TopGun.exe`, `Main` patched to 1080x1920): the payload emulates the `Dog_Ch.dll` dongle and the SY Fire COM1 board through Mono's `GetProcAddress`; `WAL_DESKTOP_SIZE=1080x1920` fitted on the screen, crosshair, bezel (`WAL_BEZEL=Layer.png`, the dump's cabinet art) |
| `happy-water-sprite-2` | Happy Water Sprite II | arcadepc | user 100% (2026-10-26), 2 water guns | SpyderZSoft's "SpriteT2" (Unity 3.5, 32-bit, §6.3i): rebuilt dump without the repack's BepInEx/DemulShooter; the payload (as `hasp_windows_96625.dll`, `wal-loader`) emulates the CommKing COM1 board, the HASP HL dongle and the registration; calibration in the dump's sys.dat |
| `mech-tornado` | Mech Tornado | arcadepc | user 100% (2026-10-26: laser mode, 4 players), 4 guns | ridong's "jixiesheqiu" (Unity 2017.4, 32-bit, §6.3i): rebuilt dump without the repack's BepInEx/DemulShooter; the payload (as `gameport.dll`, `wal-loader`) is the I/O DLL's C API; calibration in the dump's `D/jijiasheqiu.ini` |
| `fire-hero` | Fire Hero | arcadepc | user 100% (2026-10-26), 2 water cannons | Mrcq's "xiaofang" (Unity 2017.4, 64-bit, §6.3i): rebuilt dump; the payload (`xinput1_3.dll`) answers its `gameport.dll` C API; calibration in the dump's `xiaofang.ini` |
| `zombie-crisis` | Zombie Crisis | arcadepc | user 100% (2026-10-26), 2 guns | SpiderZSoft (Unreal Engine 4.25, 64-bit, §6.3i): rebuilt dump; the payload is its `GamePort.dll` (`GetInstance`'s object); calibration identity in the dump's `uiback.sav` |
| `bullseye-crack-shot` | Bullseye Crack Shot | arcadepc | user 100%, 1 gun | UDC's portrait game (Unity 2019.4, 64-bit, encrypted IL decrypted by its runtime, §6.3i): no board left in the dump: the payload plays its keyboard and mouse mode with the gun (`post_mouse`, `GetCursorPos`); 1080x1920 desktop, `Screen.SetResolution` full screen on it (UI effects at 1080-wide pixels), bezel, crosshair |
| `hot-shots-fire-rescue` | Hot Shots Fire Rescue | arcadepc | user 100% (2026-10-26), 4 water cannons | Dacheng's UAF framework (Unity 2019.2 IL2CPP, 32-bit, §6.3i): rebuilt dump; the payload emulates the `io_board.dll` IO board and the SuperDog (`api_dsp_windows.dll`) through `GameAssembly.dll`'s `GetProcAddress`, `MoveGunController` jumped to the payload's (each cannon's place) |
| `frenzy-express` | Frenzy Express | arcadepc | user 100% (2026-11-02); force feedback not felt on a wheel | Uniana (OpenGL, 32-bit, §6.3i): the payload is its `xio.dll` (`XIO` class, exported input bytes); pedals pushed by turns from one button or the accelerator; handlebar motor and vibration as force feedback; needs the runner's `winedmo-parser-rewind-after-eos` (music loop hang) |
| `hog-wild` | Hog Wild | arcadepc | user 100% (2026-11-05) | Uniana (Direct3D 8, 32-bit, §6.3i): the payload is its `Interface.dll` (the original `CInterface` library forwarded, its parallel port board emulated: buttons, handle ADC); patches: the boot's volume serial check skipped (hung in Wine), the menus' handle reading restored; 4:3 window, black sides; no force feedback |
| `space-warp-66` | Space Warp 66 | arcadepc | user 100% (2026-11-06), 1 spinner, bezel | Touchmagix (Unity 2019.3, Mono, 64-bit, OpenGL, §6.3i): the payload (`xinput1_3.dll`) emulates its two serial boards and answers its Linux commands; the spinner is the mouse, left stick or left / right; 9:16 window at the screen's height, the dump's bezel |
| `pigs-might-fly` | Pigs Might Fly | arcadepc | user 100% (2026-11-06) | Gamewax (Direct3D 9, 32-bit, §6.3i): exe below the dump root (`.windowsloader`); the payload (`wal-loader`) is its USB board (vendor 0x1043), the game run without its Shell (`SHELLENABLE=0`, `/h=1`); upright portrait picture in the dump's bezel; no tickets paid; no operator menu |
| `wasteland-racers-2071` | Wasteland Racers 2071 | arcadepc | user 100% (2026-11-05) | cabinet link across PCs (§6.8); DND Arcade (Direct3D 8, 32-bit, §6.3i): the payload is its `SDC2.dll` force feedback wheel board (axes, buttons, coin counter, motor as constant force); patches: the link's bind length, its host request to 127.0.0.1; no frame limit (loading); 1920x1080 settings; runner patch 0112 (VMR-9 device multithreaded) |
| `polar-wars` | Polar Wars | arcadepc | works (user: 100%, 2026-11-22 again), 2 guns, last stage unlocked | Maiqiang (Unity 5.6, 32-bit, §6.3i): exe below the dump root (`.windowsloader`); the payload (as `UnrealHid.dll`, `wal-loader`) is the UnrealIO USB board; linear calibration and potentiometer gun version from profile files; the scenario select's IL patched (last stage); the repack's MRG input layer replaced (the board's keys, the players who press start); free play |
| `skull-of-shadow` | Skull of Shadow | arcadepc | user 100% (2026-10-26), 4 guns | the "Boys" cabinet (Unity 2021.3, 64-bit, §6.3i): rebuilt dump, English; the payload emulates the BoysUSB HID board and the JHCap2 camera (black pictures), replaces the laser tracking (`Mono::replace`: each gun's place), creates `C:\\Boys` (no HASP); calibration in the dump's `TopData.db` |
| `dino-invasion` | Dino Invasion | unis | user 100% (2026-10-26), 4 guns | UNIS's shunxiang guns (Unity 5.4, 64-bit, §6.3j): rebuilt dump; the payload (`xinput1_3.dll`) emulates the COM3 board, the `LC64.dll` camera tracker and the DllBindFunc / Sense4 dongles through Mono's `GetProcAddress`; the game scene's gun hardware reads the active board (`Mono::replace`); crosshair |
| `after-dark` | After Dark | unis | user 100% (2026-11-03), 2 guns | `GamePlayer.exe` (Virtools 3.5, 32-bit, §6.3j) started by wal-loader with the payload: COM1 gun board (guns, triggers, start, coins, operator keys), the HID board's device object replaced (dongle), `GameConfig` (composition, folders, 1920x1080 full screen), fake DirectInput (COM-created) |
| `after-dark-2-3` | After Dark (2.3) | unis | user ok (2026-11-03), 2 guns; 2026-11-07 user: operator menu, sound without saturation | as `after-dark` (the same executable and profile), Microsoft's `d3dx9_41` (not in the dump) |
| `night-hunter-after-dark-chapter-ii` | Night Hunter: After Dark Chapter II | unis | user 100% (2026-11-03), 2 guns | UNIS's qumo guns (Unity 5.5, 64-bit, §6.3j): the payload (`xinput1_3.dll`) emulates the USB HID board (`SetupDi`, `HidD_GetAttributes`, overlapped reads and writes: Mono `DllImport`s) and the Sense4 dongle; identity gun calibration file; Wine's `winhttp` (no BepInEx) |
| `night-hunter-after-dark-chapter-ii-3-0-2` | Night Hunter: After Dark Chapter II (3.0.2) | unis | user 100% (2026-11-03), 2 guns, 4 missions selectable (Lost Trails) | as `night-hunter-after-dark-chapter-ii` (the same board code), four missions: the mission select at the start and the fourth open (profile config), the fourth island on the select (patched `level0` copy) |
| `raccoon-rampage` | Raccoon Rampage | unis | user 100% (2026-11-05), 4 guns | UE4 4.26 (§6.3j): the payload (`xinput1_3.dll`) answers `UsbPluginsDll.dll`'s I/O, coin and dongle functions through the executable's `GetProcAddress`; `GunDataToScreen` replaced (aim without calibration), `IsGunCalibrate` true |
| `crazy-ride` | Crazy Ride | unis | user 100% (2026-11-05), wheel, force feedback | cabinet link across PCs (§6.8); UE4 4.19 (§6.3j): `UsbPluginsDll_R.dll` answers (I/O, wheel, coins, dongle, wheel motor: spring and vibration), the input calibration (CRLF ini), one 16:9 screen (split screen off), 1920x1080 desktop fitted, arrows steer and drive |
| `crazy-speed-arcade` | Crazy Speed Arcade | unis | user 100% (2026-11-05), wheel | Ogre 32-bit (§6.3j): COM1 game232 board (menu up / down buttons on the d-pad and Page Up / Down, the arrows steer and drive), 1360x768 windowed d3d9 on a 1360x768 desktop fitted, native D3DX, WMI / machine id / dongle action cipher / network thread patches, mirror material |
| `elevator-action-invasion` | Elevator Action Invasion | unis | user 100% (2026-11-05), 2 guns, virtual elevator doors and bezel, every level unlocked | UE4 4.26 (§6.3j): `UsbPluginsDll.dll` answers (ESIO board, USB guns with `iUSB` and a calibration, coins), every level unlocked (`GetLevelIsUnlock` patch), the elevator doors moved as the game commands and drawn over the portrait picture (`WAL_UNIS_DOORS`, Direct3D 11), 1080x1920 desktop, bezel |
| `wicked-tuna` | Wicked Tuna | unis | user 100% (2026-11-05), 4 rods on light guns or pads | Unity 2018 (§6.3j): the payload (`xinput1_3.dll`, `xinput1_4` disabled) answers `iobaordCom.dll` (four rods' serial board): gun x the rod's direction (own column or whole screen), y its angle, trigger the hook, a held button the reel; calibrated `logs/Data.dat`; rear-speaker Bass streams on the front speakers |
| `fantasy-soccer` | Fantasy Soccer | unis | user 100% (2026-11-05), 4 players | UE4 packed executable (§6.3j): `UsbPluginsDll_R.dll`'s exports patched (I/O: sticks, buttons, ball kicks; per-player coins; dongle), every player calibrated, no camera, one screen (`bEnableSplitscreen` off in the saved config), 1920x1080 desktop fitted (packed imports rescanned), arrows move |
| `mighty-moto` | Mighty Moto | unis | user 100% (2026-11-05) | Unity 2.x 32-bit (§6.3j): wal-loader, the cabinet's keys posted to the game window from player 1's stick and pedals (real keyboard filtered), fake DirectInput |
| `big-foot-crush` | Big Foot Crush | unis | user 100% (2026-11-06) | Unity 2022 32-bit (§6.3j): wal-loader, keys posted from player 1's stick, the settings the dump lacks in the profile, the operator menu's link answered, portrait fake desktop |
| `veggie-blast` | Veggie Blast | unis | headless (2026-11-18) | Virtools (§6.3j) run by the dump's .NET 4 host `VeggieBlast.exe` (no cabinet player; the UART board unused): Microsoft .NET 4.8 prefix `wine-prefix/dotnet48` (wine-mono passes its ThisCall delegates as stdcall: CK2.dll crashes in `CKPluginManager::RegisterPlugin`), wal-loader queues the payload as an APC (an IL-only executable's entry point never runs under Wine), board `veggieblast`: the cursor (user32's `NtUserGetCursorPos`), left / right buttons (`GetAsyncKeyState`) and keys 1 / 5 from the gun, every message loop filtered (`input_filter::own_process_input`), `LocalControls.ini` free play / easy / absolute aim; the intro movie (`Intro.mp4`, 10-bit HEVC without audio, WPF `MediaElement` over Windows Media Player): Wine's EVR and dxva2 forced (GE patches 0126 winedmo DirectShow HEVC decoder, 0127 wmp pause / open and play states / rate / PositionChange / IWMPGraphCreation / no audio stream, 0128 evr presenter clock start / pause) |
| `skylanders-cloud-patrol` | Skylanders Cloud Patrol | adrenaline | user 100% (2026-11-02), guns as touches | Adrenaline's touch screen game (Unity 4.2, 32-bit, §6.3k): the payload (`xinput1_3.dll`, loaded at the entry point) is its PQ Labs touch frame client (the guns touch where they point), its Kaboom I/O board and Matrix dongle, through Mono's `GetProcAddress`; crosshair |
| `rabbids-hollywood` | Rabbids Hollywood | adrenaline | user 100% (2026-11-02), 4 guns (Sixense trackers emulated) | Adrenaline's gun game (Unity 2017.2, 64-bit, §6.3k): the payload (`xinput1_3.dll`) emulates its Sixense STEM trackers (each gun turned towards its aim), its Kaboom Adrio board and Matrix dongle, puts `NewInputManager` on the guns; Wine's `winhttp` (no BepInEx) |
| `tomb-raider` | Tomb Raider | adrenaline | user 100% (2026-11-03), 4 guns (Sixense trackers emulated), operator settings saved | Adrenaline's gun game (Unity 2017.2, 64-bit, §6.3k): Rabbids Hollywood's Sixense trackers, Kaboom Adrio board and Matrix dongle; the trigger on the board's player button 2, the tracker's button reloads; Wine's `winhttp` |
| `drakon-realm-keepers` | Drakon: Realm Keepers | adrenaline | user 100% (2026-11-03), 2 turrets | Sarbakan's turret game (Unity 2021.3 IL2CPP, 64-bit, §6.3k): `InputsManager.Update` and Unity's key functions replaced through IL2CPP's API (the guns, the cabinet's keys), Matrix dongle, no serial port, WiFi stubbed |
| `rampage` | Rampage | adrenaline | user 100% (2026-11-02), 3 players | Adrenaline's 3-player monster game (Unity 2017.2, 64-bit, §6.3k): the payload (`xinput1_3.dll`) emulates its Kaboom Adrio board (joysticks, attack buttons on the keypad, callbacks from a Mono-attached thread) and Matrix dongle |
| `hot-wheels-kings-of-the-road` | Hot Wheels: Kings of the Road | adrenaline | works (user: 100%; headless 2026-11-02), 4 of 6 seats | Adrenaline's six-seat driving game (Unity 2018.3, 64-bit, §6.3k): the payload (`xinput1_3.dll`) emulates its three Kaboom Adrio Hot Wheels boards (wheels, pedals, coins, callbacks from a Mono-attached thread) and Matrix dongle; Wine's `winhttp` (no third-party patch) |
| `need-for-speed-heat-takedown` | Need for Speed Heat Takedown | adrenaline | user 100% (2026-11-03), 1 wheel, force feedback, render scale | Sarbakan's driving game (Unity 2021.2, Mono, 64-bit, §6.3k): the payload (`xinput1_3.dll`) emulates its steering board on COM3 (Mono's `SerialPort`: the port listed in the registry, the wheel, pedals, nitro, keypad, coins; the car info played as force feedback) and Matrix dongle; its seat shaker output (Wwise `SystemButt`, the race-long rumble on the speakers) not added unless `WAL_NFS_BUTTKICKER=1`; its sound +`WAL_NFS_GAIN` dB (18: Wwise `SetOutputVolume` on its outputs, the mix made for the cabinet's amplifier with the Master bus at -24.8 dB) and the operator volumes (`MenuOp_GameVol` / `MenuOp_AttractVol`) at their top step; Wine's `winhttp` (no third-party patch) |
| `hot-wheels-victory-lap` | Hot Wheels: Victory Lap | adrenaline | user 100% (2026-11-04), 1 wheel, force feedback | Sarbakan's driving game (Unity 6 IL2CPP, 64-bit, §6.3k): NFS Heat Takedown's steering board on COM3 through the game's `RS_232_DLL.dll` (the payload's), Matrix dongle, webcam pictures off; Wine's `winhttp` (no third-party patch) |
| `infinity-blade-fx` | Infinity Blade FX | adrenaline | works (user: 100%; headless 2026-11-03: coins, start, fight, gun swipes, shield, dodges), 1 player | Adrenaline's touch screen sword game (Unreal Engine 3, 32-bit, §6.3k): the payload (`xinput1_3.dll`, imported by the game) hooks its PQ Labs client and Matrix dongle imports, answers its built-in Kaboom board on the serial port; gun swipe gain option; engine ini without joysticks, Direct3D 9 |
| `fruit-ninja-fx` | Fruit Ninja FX | adrenaline | user 100% (2026-11-05), gun slices, decrypted executable | Fruit Ninja FX 2's hardware path (§6.3k) on the dump's `FruitNinja.decrypted.exe` (the Matrix envelope removed, FRUIT-NINJA-FX-DECRYPTION.md): PQ Labs client and built-in Kaboom board; no dongle or figurine portal imports |
| `fruit-ninja-fx2` | Fruit Ninja FX 2 | adrenaline | user 100% (2026-11-04), gun slices | Halfbrick's touch screen game (native, 32-bit, §6.3k): Infinity Blade FX's PQ Labs client, Matrix ordinals and built-in Kaboom board (version command 24); each gun pull draws a slice (`WAL_GUN_SLICE` option); figurine portal without a reader; heap slack for its scaler; ReShade hidden |
| `jetpack-joyride-arcade` | Jetpack Joyride Arcade | adrenaline | user 100% (2026-11-04), 1 player | Adrenaline's one-button game (Halfbrick's native engine, 32-bit, §6.3k): the dump's unwrapped `mgjp_standalone.exe` (the original is in the Matrix dongle's envelope), run in `C:\Joyride\DataPC` (saves in the dump's `Saves`); the payload (wal-loader) hooks its dongle imports and its `GetProcAddress` for `KaboomComDll.dll` (keypad and coin callbacks), the removed `InitLib` call patched back |
| `spider-man-homecoming` | Spider-Man Homecoming | adrenaline | user 100% (2026-11-02), 2 buttons, portrait | Adrenaline's reflex game (Unity 5.5, 32-bit, §6.3k): the payload (`xinput1_3.dll`, loaded at the entry point) emulates its Kaboom Adrio two-feeder board and Matrix dongle; a 1080x1920 desktop (`WAL_DESKTOP_SIZE`) for its portrait full screen (NVIDIA black screen) |
| `candy-crush-arcade` | Candy Crush Arcade | adrenaline | works (user: 100%), portrait | mouse as TouchScript touches (WM_TOUCH), real cursor and red dot, portrait full screen |
| `crossy-road` | Crossy Road | adrenaline | user 100% (2026-11-03), 2 buttons, portrait (1080x1920 desktop fitted to the screen) | portrait, two-feeder board, stretched bezel, 64-bit wal-loader |
| `disney-crossy-road` | Disney Crossy Road | adrenaline | user 100% (2026-11-03), 2 buttons, portrait (64-bit, wal-loader64), stretched bezel | as Crossy Road |
| `shooty-skies` | Shooty Skies | adrenaline | user 100% (2026-11-03), 2 joysticks (the game's keys) + buttons, portrait (64-bit), stretched bezel | as Crossy Road, stick keys |
| `flappy-tickets` | Flappy Tickets | adrenaline | user 100% (2026-11-03), 2 buttons, portrait, stretched bezel | as Crossy Road |
| `mech-dinosaur` | Mech Dinosaur | arcadepc | user 100% (2026-10-26, all maps open), 4 guns | JxSoftWare's "RobotDragon" (Unity 2017.2, 64-bit, §6.3i): rebuilt dump; the payload emulates the JX COM1 board (`jxboard.rs`) |
| `wisdom-zombies` | Wisdom Zombies | arcadepc | user 100% (2026-10-26, all maps open), 4 water guns | JxSoftWare's "ShotZembies" (§6.3i): same board as Mech Dinosaur, up/down swapped |
| `top-gun-2` | Top Gun 2 | arcadepc | works (headless tests 2026-11-04: coins, start, aim and shots scoring, operator menu; user: display, crosshairs; 2026-11-05 user: levels full screen in landscape; 2026-11-22: aim at any screen size), 2 camera guns, landscape option | JXCompany's "ShotRedLight" (Unity 2017.2, 64-bit, §6.3i): rebuilt dump without BepInEx/ReShade (`TopGun2.exe`); the payload emulates the JX COM1 board (`jxboard.rs`, `jxcamera`), the SoftKey HID dongle and the camera tracker's positions; landscape by default (levels full screen, not stretched; menus, attract and loading in the bezel), portrait 1080x1920 fitted as an option, crosshair |
| `galaxian-3` | Galaxian 3 | arcadepc | user 100% (2026-11-09), 4 guns (of the cabinet's 6) | Namco's Theater 6 LaserDisc game in the dump's patched MAME (`mame.exe gal3`, H.264 laserdiscs, §6.3i): the payload is MAME's raw input devices (a keyboard and one absolute mouse per player, `mame.rs`), `ctrlr\wal.cfg` maps them; startup popups patched out; ReShade off by default; stretch option (`keepaspect`) |
| `burning-striker` | Burning Striker | arcadepc | user 100% (2026-11-09), 2 players (stick, 3 buttons) | Eolith's football game (DirectDraw / D3D7, 32-bit, §6.3i): COM1 board and DIP switches emulated (free play option), the protection's 3ddata.pak key from the dump's `eolith.key`; intro movie needs GE patches 0116/0117 (qasf DMO wrapper); focus loss no longer minimizes (wined3d behind d7vk) |
| `come-on-baby` | Come on Baby! | arcadepc | user 100% (2026-11-14), 2 players (stick, 2 buttons, start) | ExtraLine's party game (Glide 2, 32-bit, §6.3i): the parallel port board's reader replaced (sticks, buttons, operator keys), the menu's service select given its own edge detection, free play option over `eep.rom`'s coins, the C: serial check patched; the frame timer's mixed clocks made one (`GetTickCount` is `timeGetTime`: the title was never drawn); the dump's dgVoodoo 2.53 in its own window, its packed `SetWindowPos` kept on the centered 4:3, black bezel |
| `come-on-baby-2` | Come On Baby! 2 Winter Championship | arcadepc | user 100% (2026-11-09), 2 players (stick, 2 buttons, start) | The sequel (DirectDraw / Direct3D 7 on d7vk, §6.3i): `comeonbaby.rs`'s second build (the parallel port reader, free play over `eep.rom`), the lamps' `out` writers and the C: serial check patched, the attract movie's `IDirectDrawVideo` setup skipped (the MPEG plays), the Korean operator menu in code page 949 |
| `robin-hood` | Robin Hood | arcadepc | user 100% (2026-11-09), 1 gun | ICE's ticket redemption crossbow game (Direct3D 9, 32-bit, §6.3i): the serial board emulated (switches, coins, tickets paid at once), the crossbow's DirectInput joystick X from the gun's X position, the linked HASP HL API patched, free play option over `coinfree`, the dump's root as working directory |
| `shell-game` | The Price is Right Shell Game | arcadepc | user 100% (2026-12-02), 1 player (3 buttons) | ICE's ticket redemption shell game (Direct3D 9, 32-bit, §6.3i): the Robin Hood engine; the serial board emulated (buttons, coins, tickets paid at once), the linked HASP HL API patched, `HIDENABLE` forced on, free play option over `coinfree`; dgVoodoo 2.79.3 (DXVK's Direct3D 9 faults the GPU) |
| `akuma-mortis-immortal` | Akuma Mortis Immortal | arcadepc | user 100% (2026-11-09), 2 guns | Lightgun game (Direct3D 9, 32-bit, §6.3i): the parallel port gun board emulated (`inpout32`'s `Inp32` / `Out32`: aim, triggers, switches, a gun sample per shot), the Dinkey dongle's checks patched, free play option, crosshairs, the dump's bezel |
| `dcop` | DCOP | arcadepc | user 100% (2026-11-09), 1 gun | Klockworks' live-action police shooter (Unity 2020.3, 64-bit, §6.3i): the game plays with the mouse (left shoots, right reloads, any key starts / continues: free play by design), played by the gun (`dcop.rs`: `post_mouse`, `GetCursorPos`); the dump's DemulShooter plugin kept (Uduino serial off, NVRAM saves, pause menu on 0), told to hide the game's cursor; common crosshair, 16:9 borderless window (other screens: a 1920x1080 desktop, fitted or stretched with KEEP ASPECT RATIO off) |
| `ballistics` | Ballistics | arcadepc | user 100% (2026-11-09), 1 player (steering, throttle, buttons) | Grin's tube racer, arcade version (Direct3D 8 through dgVoodoo on DXVK, §6.3i): the cabinet's HAPP UGCI GameFrame as the common fake DirectInput joystick (by name, X steering, Y throttle, buttons by name) next to a DirectInput keyboard, coins as the coin program's `COINDROP` window messages, free play as the game's price 0, no hourly restart, the display settings dialog accepted, the D-Box seat's library not loaded, dgVoodoo's 4:3 picture, black sides |
| `bug-busters` | Bug Busters | arcadepc | user 100% (2026-11-09), 2 guns | MIZI Production's spray gun game, PC release (DirectDraw on wined3d, 32-bit, §6.3i): the guns and the dead serial I/O board's switches written into the game (`bugbusters.rs`: records, tank reloads, start / test / service flags, coins with their sounds), the CD check patched, free play as the game's price 0, test opens the setup menu from the title, the game's own pointers as the crosshair option, 4:3 centered by Wine's mode scaling (aim checked on 16:9 and 5:4), the Sinden border drawn into the game's back buffer before each present |
| `arctic-thunder` | Arctic Thunder | arcadepc | user 100% (2026-11-09), 1 player (handlebar, throttle, attack) | Midway's snowmobile racer (Glide 3 on the dump's nGlide, 32-bit, goose library, §6.3i): the payload is the coin and security manager wincsm whose memory goose reads (switches, handlebar / throttle, credits, coin lock), the textures' disk-serial RC4 key (0x0a6a209a, base provider) and their read-only + hidden marks, FP exceptions kept masked, free play as `COIN_FREE_ONLY`, no feedback calibration, 4:3; test starts the operator diagnostics (`diag.exe`, payload as its wincsm too), Exit returns to the game |
| `ultimate-arctic-thunder` | Ultimate Arctic Thunder | arcadepc | user 100% (2026-11-10), 1 player (handlebar, throttle, attack) | Arctic Thunder's 2004 build (§6.3i): dump = the `Midway games` folder; same board by `snow.exe` build: its own texture key (0x0cc4cc8d), its parallel port dongle (`kfunc` answered by the payload, its `ppmon.exe` monitor not started), diagnostics and Exit as Arctic Thunder's |
| `hydro-thunder` | Hydro Thunder | arcadepc | user 100% with VCThunder 0.5 (2026-11-10), 1 player (wheel, throttle, boost, 3 views) | Midway's powerboat racer on the VCThunder 0.5 runtime (Glide, 32-bit, §6.3i): the fake DirectInput wheel and its buttons from the virtual sticks, constant force to the launcher's wheel, GPU renderer on the runner's vkd3d-proton, 60 fps, free play option, operator menu (Winsock kept), 4:3 full screen, widescreen option |
| `offroad-thunder` | Offroad Thunder | arcadepc | user 100% with VCThunder 0.5 (2026-11-10), 1 player (wheel, pedals, nitro, 3 cameras, shifter) | Midway's off-road racer on the VCThunder 0.5 runtime (its own dump, §6.3i): as Hydro Thunder, the shifter's gear latched by the payload (first gear at start) |
| `wild-west-shoot-out` | Wild West Shoot Out | arcadepc | user 100% (2026-11-10), 2 guns | Yingqi's western shooter (Unity 5.6, 32-bit, §6.3i, board `wws`), no BepInEx plugin: its COM1 I/O board emulated (check, triggers, coins, test, select), the camera guns' SDK stubbed in IL and the guns written into the game's camera data (`BaseGun.Update` replaced, identity calibration), the crosshairs in the canvas' units without the jitter filter, the dongle check skipped, reload = a shot pointed away (right button too), 16:9 1920x1080, a shot starts, free play and crosshairs in its `GameConfig.xml` |
| `mars-sortie` | Mars Sortie | arcadepc | user 100% (2026-11-10), 4 guns | MRCQ's shooter (Unity 5.4, 64-bit, §6.3i, board `marssortie`), no BepInEx plugin: the laser camera's axes (`Hardware.GetInputAxis`) replaced by the guns' places, the board's buttons as the game's own signal keys (fire a s d f = start, weapon q w e r, coins 1..4), the absent board's / camera's errors and the SuperDog check skipped, English forced, free play and the game's crosshairs by IL patches of their getters, the crosshairs of the playing stations only, the players' photos from the webcam when present, the operator menus' keypad `keybd_event` posted past the keyboard filter, records made in the run folder |
| `family-guy-bowling-arcade` | Family Guy Bowling Arcade | arcadepc | user 100% (2026-11-10), 1 trackball | Team Play's bowling game (Linux cabinet folder + Unity 5.4 Windows player, 64-bit, §6.3i): the dump's BepInEx loader disabled, the payload is the cabinet's `teamplayio` / `serialio` libraries for the game's DllImports (buttons, coins in cents, the trackball from the mouse's wrapping counters or the stick), free play in its `Adjustables` |
| `bounty-hunter` | Bounty Hunter | arcadepc | user 100% (2026-11-10), 1 player (8 pads) | GCTECH's striking game (Direct3D 8, UPX, §6.3i): its COM1 pad board emulated (the dump's keyboard settings hidden: the board defaults), the stub's `GetProcAddress` hooked for the serial functions, the development keys skipped, the engine's leak-tracking allocator replaced (loading 2.5 min to 10 s), free play, the dump's ArcCabView rotation on DXVK |
| `friction` | Friction | arcadepc | user 100% (2026-11-10), 2 guns | Venum Spyder's shooter (Direct3D 9, 32-bit, §6.3i): the payload is its gun board's `vsIOBoard.dll` (the game's listener: guns, coins, start, operator console), the community library's game patches in the profile, free play as 99 credits never spent, a shot is also its player's start, the payload's crosshairs (common option) |
| `house-of-the-dead-2-remake` | The House of the Dead 2: Remake | arcadepc | user 100% (2026-11-10), 2 guns | MegaPixel's PC remake (Unity HDRP, Mono, 64-bit, §6.3i): player 1's gun is the mouse, player 2's a pad (Windows.Gaming.Input disabled), crosshairs placed at the guns (Mono method replacement), start = new cooperative campaign from the main menu (PC menus skipped) or continue, player 2 joins with start, free play = the game's unlimited credits, coins as credits/continues otherwise, campaign mode and difficulty options |
| `mad-bullets` | Mad Bullets | arcadepc | user 100% (2026-11-10), 1 gun | Ironbird's PC shooting game (OpenGL, 32-bit, §6.3i): the gun plays its mouse (window messages), the crosshair drawn by the payload over its picture (the game's cursor hidden), OpenAL from winetricks, reload = a click on the bullet belt (b2 or a shot off the screen), Escape on start |
| `pull-the-trigger` | Pull The Trigger | arcadepc | user 100% (2026-11-10), 1 gun | Digital Silkroad's shooter (OpenGL, 32-bit, §6.3i): the dump's decrypted `PTW-BootTest.exe` + community `PttBootTest.dll` (MP4 videos, FREEPLAY), the gun plays its mouse and keys (COM2 board absent), free play = price 0, the library's window on the screen's 4:3 with the dump's bezel (unmanaged), crosshair, native DirectMusic |
| `the-house-of-the-dead-3` | The House of the Dead 3 | arcadepc | user 100% (2026-11-10), 2 guns | SEGA's PC release (Direct3D 8, 32-bit, §6.3i) with the community ArcadeMod 7.0, whose patches the payload applies itself (its sprites read from the dump's .NET launcher); the guns written into the game's input blocks (DemulShooter's), start / coin as its window keys, saves beside the executable, the 4:3 picture windowed on the screen |
| `the-house-of-the-dead-remake` | The House of the Dead: Remake | arcadepc | user 100% (2026-11-10), 2 guns | MegaPixel's PC remake (Unity 2020.3 HDRP, Mono, 64-bit, §6.3i, board `hotdr`) with the community arcade plugin (BepInEx): the guns written into the plugin's DemulShooter shared memory, start / coin as its Unity keys (the trigger is start too, right button reload), its ini set at start (free play, crosshairs, difficulty, lives, credits, language), 1280x720 picture (an iGPU's reset at 1920x1080) |
| `plants-vs-zombies-the-last-stand` | Plants vs. Zombies: The Last Stand | arcadepc | user 100% (2026-11-10), 1 gun | Hollywood Gaming's redemption game (Shell Direct3D 9 + Unity 4.3, 32-bit, §6.3i, board `pvz`): the Shell patched as the community did, the game started with the payload, the gun plays its mouse (no BepInEx plugin), the Shell's START button and coin meter from the sticks (the trigger is start too), portrait 1080x1920 fitted with the dump's bezel |
| `savage-quest` | Savage Quest | arcadepc | user 100% (2026-11-10), 1 player | Immersia's DOS game (DOS4GW, Glide, §6.3i, board `savagequest`) in the community `winsavage.exe` loader with the dump's dgVoodoo: the payload is its XInput pad (stick axes swapped, bite, roar, run, start), the real keyboard filtered; free play from the dump's settings, no coins / operator menu (Gandalf serial board not emulated) |
| `pop-moto` | Pop Moto | arcadepc | user 100% (2026-11-10), 1 player (handlebar, throttle, item) | Tecway's motorbike racing game (3D GameStudio, Direct3D 9, 32-bit, §6.3i): the payload is its `USB_board.dll` (handlebar, throttle lever, keys, coins) and patches the engine's scripts as the community library, no server, free play as the game's free mode |
| `powerboat-gt` | Powerboat GT | arcadepc | works (headless 2026-11-24: start, race, continue, name entry), 1 player (wheel, throttle, nitro) | Injoy Motion's motion seat boat racing game (Aquadelic GT engine, OpenGL, 32-bit, §6.3i): the payload is its `MemAPI32.dll` (the interface and motion seat programs' shared memory: wheel, throttle, buttons, credits, handshakes), fixes its CPU check (16-bit `pushaw` around `cpuid`) and its hand-edited save; MP42 videos through the runner's `mpg4c32.dll` (GE patch 0136) |
| `senninha-gp` | Senninha GP | arcadepc | user 100% (2026-11-10), 1 player (wheel, pedals, boost, item, camera) | DiverBras' kart racing game (3D GameStudio, Direct3D 9, 32-bit, §6.3i): the payload is its `bin\s_input.dll` in each of its engine programs (menus, races, operator menu), their hand-offs started by the launcher (relaunch), the record photo (webcam) skipped, free play as the game's own (JOGO LIVRE) |
| `subway-surfers-arcade` | Subway Surfers Arcade | arcadepc | user 100% (2026-11-10), 1 player | An arcade conversion of Kiloo / SYBO's game (Unity 2022.3, 64-bit, §6.3i): the dump's BepInEx stub disabled, the payload posts the cabinet's keys (arrows, 1 start, 5 coin) and the hoverboard's double tap, the left stick presses the arrows once per tilt, free play as a coin before the start, COM5 (the lamps' Arduino) a silent port |
| `extreme-off-road` | Extreme Off Road | arcadepc | user 100% (2026-11-12), 1 player | LuckSheng's off-road racing cabinet (Unity 2020.3, IL2CPP, 64-bit, §6.3i): the repack's launcher stub renamed to the product name, its BepInEx plugin disabled, the payload is the COM1 board's `cncommwrapper.dll` (wheel, pedals, switches, coins), silent for 0.5 s after open (the game's receive thread race), free play as `GameData.ini`'s `Coin_Rate` |
| `fix-it-felix-jr` | Fix-It Felix Jr. | arcadepc | user 100% (2026-11-12), 1 player (2 in turn) | The Wreck-It Ralph promotional arcade game (OpenGL, 32-bit, portrait, §6.3i, board `felix`): its keys posted from the virtual sticks, its window's zoom fitted to the screen's height (3:4, black sides), free play as its `-user=free` |
| `in-the-groove-2` | In The Groove 2 | arcadepc | user 100% (2026-11-12), 2 players | Roxor's dance game, the OpenITG beta 2 build (StepMania 3.95, OpenGL, 32-bit, §6.3i, board `itg`): the payload is its DirectInput keyboard (both players' pads and menu buttons, polled), sets free play and the window in its `StepMania.ini`; a borderless screen-sized window, its 640x480 viewports scaled to 4:3 (black bars) |
| `monsterous` | Monsterous | arcadepc | user 100% (2026-11-12), 1 player | Game Concepts' coin pusher screen game (SDL 1.2, 32-bit, §6.3i, board `monsterous`): the game's own desktop mode (its board simulated), the payload aims at its ten targets with the stick (a ring drawn), fires them (its digit keys), the gun or mouse aims (a cross, the Sinden frame), the bonus maze, the volumes, the coins, free play, the operator menu's switches; its 1280x768 picture stretched to the window |
| `rerave` | ReRave | arcadepc | user 100% (2026-11-12), 1 touch (player 1 alone) | Step Revolution's touch screen rhythm game (Unity 3.5, 32-bit, §6.3i): the payload is the cabinet's RaveSvc service (coins, settings), replaces the SenseLock dongle checks, plays the touch with a touch screen, the gun or the mouse, free play as the game's Event Mode, a 1920x1080 desktop stretched |
| `deathsmiles-ii` | Deathsmiles II | arcadepc | user 100% (2026-11-12), 2 players | Cave's shooting game (Direct3D 9, 32-bit, 640x480, §6.3i, board `cave`): the payload emulates the COM3 I/O board (4-byte messages on change: sticks, 3 buttons, start, service, test, coins), clears the file loader's allocation (a boot divide by zero), free play as the SYSTEM menu's COIN MODE |
| `dino-king-battle` | Dino King Battle - King of Jurassic | arcadepc | user 100% (2026-12-02), 2 players | Netdol's Korean card battle game (Direct3D 8, 32-bit, 640x480, §6.3i, board `dinoking`): the payload emulates the COM1 board (buttons, coin, card dispenser), the camera card reader replaced by card binders drawn over the game (the game's developer scan keys), free play as the game's Event mode |
| `omatsuri-yasan-kingyo-sukui` | Omatsuri Yasan Kingyo Sukui | arcadepc | user 100% (2026-11-15), 1 player | Cave's goldfish scooping touch game (Direct3D 9, 32-bit, 1024x768, §6.3i, board `omatsuri`): the payload emulates the COM3 I/O board (coins, service, test), plays the touch screen (cursor + DirectInput mouse button events), passes the machine check (`common.log`), native `d3dx9_36` (mesh crash), free play as credits kept at 1 |
| `omatsuri-yasan-ganso-takoyaki` | Omatsuri Yasan Ganso Takoyaki | arcadepc | user 100% (2026-11-15), 1 player | Cave's takoyaki cooking touch game (Direct3D 9, 32-bit, 1024x768, §6.3i, board `omatsuri`): as Kingyo Sukui, plus the prize dispenser's answer |
| `quake-arcade-tournament-edition` | Quake: Arcade Tournament Edition | arcadepc | user 100% (2026-11-15), 1 player | Lazer-Tron / LBE Systems' GLQuake cabinet (OpenGL 640x480, 32-bit, §6.3i, board `quakearcade`): its GCI board off (`-nogci`), the payload posts its arcade keys (`AUX1`..`AUX32` through the scan code table) and the mouse look, shows and fits the attract movies' window, `-basedir .` (a map path overflow), free play as the operator's free time, the mouse as the trackball (pedal axes) |
| `dream-hunting` | Dream Hunting | arcadepc | user 100% (2026-11-12), 1 gun | Dream Gun's hunting game (`DreamGun.exe`, DirectDraw / Direct3D immediate mode 640x480, 32-bit, §6.3i): its COM1 gun board emulated (trigger, coins, test, zoom, walking joystick, the shot's place through the game's calibration), free play by the coin count, the payload's crosshair drawn into its DirectDraw back buffer (the game's mouse reticle hidden), Wine's DirectDraw |
| `photo-finish-racing` | Photo Finish Racing | arcadepc | user 100% (2026-11-12), 3 players | Competitive Edge Games' horse racing derby (Direct3D 8, 32-bit, §6.3i, board `photofinish`): the ball drop holes (pulses) and credit switches given as the keys it polls, its COM1 relay board emulated, free play as `PhotoFinish.ini`'s `FreePlayMode` (start joins, start again races), 4:3 |
| `house-of-the-dead-overkill` | The House of the Dead: Overkill | arcadepc | user 100% (2026-11-10), 2 guns | The Typing of the Dead: Overkill's Steam build (BlitzTech, Direct3D 9, 32-bit, §6.3i, board `hotdo`), with gbe_fork's `steam_api.dll` and `steam_settings\` (the game's interface versions): Overkill's menu opened at start (the Typing of the Dead's menu clicked behind a black screen); player 1's gun is the mouse (`GetCursorPos`, DirectInput's system mouse and keyboard); player 2 is a fake online player inside the same game (`hotdo_peer.rs`: Multi Player, Search for online player, Ready), the host running its score, health, reload and weapons; d-pad weapon switch, gun shop cash kept, every level and game mode unlocked (Director's Cut) |
| `left-4-dead-survivors` | Left 4 Dead: Survivors | nesica | user 100% (2026-11-16), NESiCA card (new player, CPU play), mouse and pad | Type X3 Source engine (§6.2): `bin\inputsystem.dll` loads the payload; Type X3 reader security and commands, FastIO hub/universal board registers, HID mouse and winmm grip emulated, the gun's mouse from the sticks or the mouse (menus point and click), `+arcade_NESiCA_Accept 1`, getCardInfo record for a new card, lobby server answered with no rooms |
| `groove-coaster-2` | Groove Coaster 2: Heavenly Festival | nesica | user 100% (2026-11-16), boosters, NESiCA card (registration, saves), free play | Type X3 portrait rhythm game (§6.2): windowed 9:16 with black bezel, GetAdaptersInfo MAC for the LAN link, update downloader answered (NESYS thread deadlock under Wine), Type X3 reader with C:\TypeXZEROTemp.dat, the boosters on FastIO, free play patch, Groove Coaster card server (registration, player, song records, settings) |
| `puzzle-and-dragons-battle-tournament` | Puzzle & Dragons Battle Tournament | nesica | works (user: 100%); headless (2026-11-23): NESiCA play (registration, saves, returning card), story battles, gacha, free play, test menu; user: free play, red dot | Type X3 touch puzzle game (§6.2): Windows touches (`wmtouch.rs`: digitizer, WM_TOUCH from the mouse / gun / touchpad), SELECT on FastIO 0x08, coin counters, Type X3 reader, free play byte of the play settings kept on; NESYS HTTPS requests (0x26 / 0x27) to its title server (`puzzledragons_server.rs`), NESiCA registration and JSON card saves, Alive.txt answer |
| `gunslinger-stratos-2` | Gunslinger Stratos 2 | nesica | user 100% (2026-11-17), G devices, two lightguns, free play, intro and attract movies; NESiCA play unavailable (no game server) | Type X3 64-bit twin-gun game (§6.2): x86_64 iDmacDrv64.dll, the two 2D sensor boards on COM1/COM3 (aim, triggers), levers and buttons on FastIO, two lightguns, reader bus reset fix, time mode kept off for free play, movies through GE quartz/msrle32 fixes (0123-0125) |
| `gunslinger-stratos-3` | Gunslinger Stratos 3 | nesica | works (headless tests: first boot G device setup, test menu, attract with its movies, free play, guest play into a mission); NESiCA play and voice chat unavailable (no game servers) | Gunslinger Stratos 2's cabinet (§6.2): the same G devices and FastIO, the headset amplifier on COM4 emulated, the sound engine's "スピーカー" device name match patched (sound device error 10000008), the voice chat HUD skipped (no server: red box), free play in its settings object (+0x100) |
| `love-live-school-idol-festival-after-school-activity-next-stage` | Love Live! School Idol Festival ~after school ACTIVITY~ Next Stage | nesica | works (headless tests: test menu and I/O tests, free play, guest play, NESiCA play with the payload's title server: registration, a credit of two songs saved, returning card) | the WinUSB I/O board (buttons, coins, NESiCA reader), the watchdog on COM2, free play in its settings block, the title server (LLServer port: RSA basicinfo with the game's key replaced, AES /game), NESYS card select 16-byte id (§6.2) |
| `mario-and-sonic-at-tokyo-2020-olympic-games` | Mario & Sonic at the Tokyo 2020 Olympic Games | alls | user 100% (2026-11-08) | the first ALLS game with its own amdaemon (§6.3l): SystemProperty registry, keychip ioctls, IO4 board, LED board 15093 COM1, sysfile.dat DIP switches and free play, ALL.Net answers, Japan clock, amRtc sync patch, portrait 1080x1920 with the dump's bezel |
| `house-of-the-dead-scarlet-dawn` | The House of the Dead: Scarlet Dawn | alls | user 100% (2026-11-08), 2 guns | UE 4.18 with its 2018 amdaemon (§6.3l, `WAL_ALLS_BOARD=hotd`): generated ICF (platform ACA1), gun sensor board COM1 (aim, triggers, reload off screen), graphics options in Engine.ini (render scale, FSR), gore restoration rebuilt as a patch pak (`WAL_HOTD_GORE`), 16:9 desktop stretched on 4:3 screens |
| `sega-world-drivers-championship` | Sega World Drivers Championship | alls | user-tested (2026-11-08): power-on test all GOOD, card registration with name entry, a race, the save, the returning player's licence | ALLS with amdaemon (§6.3l, `WAL_ALLS_BOARD=swdc`): wheel I/O board, Aime reader (automatic card), FFB / LED / dashboard boards, main cabinet LAN, English translation, AimeDB and its game server (player saves) |
| `initial-d-the-arcade-season-3` | Initial D THE ARCADE Season 3 | alls | user 100% (2026-11-09), online: Aime cards, saves, story and time trial | ALLS with amdaemon (§6.3l, `WAL_ALLS_BOARD=idac`), SDGT 2.30: maintenance hours skipped (`WAL_ALLS_TIMEWARP`), ALL.Net accounting off, its game server, automatic Aime card after start or the gas, borderless 16:9 window centered |
| `initial-d-the-arcade-season-5` | Initial D THE ARCADE Season 5 | alls | headless tests (2026-11-11): attract, story and time trial races to the finish; user: races slow on an integrated GPU (the game runs one physics step per frame), box test pending | Season 3's profile and game server (§6.3l), SDGT 3.10 from decrypted memory dumps: race settings' check values, IndRun's anti-tamper verdict, the early RetireRace and the goal counters fixed |
| `chrono-regalia` | Chrono Regalia | alls | user 100% (2026-11-10): guest and Aime card play | Unity 64-bit satellite seat (§6.3l, `WAL_ALLS_BOARD=hkb`, keychip ACA2) alone: no matching or store terminal, Unity's mouse from the gun or mouse (touch on b1, red dot), free play, a local game server in the game's process (card players' data saved), automatic Aime card armed by a touch |
| `xtom-3d` | Xtom 3D | arcadepc | user 100% (2026-11-09) | Jamie System DOS / 3dfx game in the dump's Glide DOSBox (§6.3i, board `dosbox`): DOSBox's SDL keyboard from the virtual sticks (the real devices dropped), the runner's gxvk in a payload window, 4:3 centered with a black bezel; the cabinet's YMZ280B sound board not emulated (no samples in the dump): the dump's soundtrack (`music\*.mp3`) looped by the payload (`music.rs`, `WAL_ARCADEPC_MUSIC`: Wine's MP3 codec through `msacm32`, `waveOut`) |
| `sega-rally-2` | Sega Rally 2 | arcadepc | user 100% (2026-11-12), wheel | 25th Anniversary Edition repack 2.1.0 (§6.3i, board `segarally2`): installed with Wine, MUSASHI COM libraries registered, the gas accepts in the menus, FFB, 16:9 / 4:3 (`WAL_SR2_ASPECT`) |
| `cut-the-rope` | Cut The Rope | arcadepc | user 100% (2026-11-13) | ZeptoLab's redemption conversion (.NET MonoGame, portrait 1080x1920, §6.3i, board `cuttherope`): under Wine the game reads the MonoGame mouse (touches) and keyboard (operator keys), played from the gun or mouse and the virtual sticks; free play seeded in `options.dat` (c_folders) |
| `go-go-drummer-babe` | Go Go Drummer Babe | arcadepc | user 100% (2026-11-13) | HGE drum medal game (Direct3D 8, 640x480, §6.3i, board `gogodrummer`): the HGE keyboard answered from the virtual sticks (drums '5'-'8' on L1/L2/R1/R2, coin '1'), free play in `Set.ini` |
| `radikal-bikers` | Radikal Bikers | arcadepc | user 100% (2026-11-14) | Gaelco 3D board emulator `radikalb.exe` (Direct3D 8, §6.3i, board `radikalbikers`): setup dialog answered, its input reader from the virtual stick, `radikalb.dat` saved on change, free play by a coin on start |
| `red-gun` | Red Gun | arcadepc | user 100% (2026-11-22), 1 gun | Unity 4 mobile shooter in a PC light gun repack (§6.3i, board `redgun`): the repack's `RGDesktopInput` user32 imports answered with the gun (trigger, b2 / off-screen shot = cover), crosshair, repack launcher / scripts removed from the dump |
| `project-diva-arcade` | Hatsune Miku Project DIVA Arcade | ringedge | user 100% (2026-11-15, desktop) | RingEdge 2 (§6.3d), SBTY 6.00.01, OpenGL: NVIDIA assembly translated for Mesa, touch panel and pointer, lamp control board (`WAL_RINGEDGE_DIVA_LAMP`), free play, open all day (closing time), automatic card after start or a touch; Y: a folder of its own (the game formats it) |
| `border-break-scramble` | Border Break Scramble | ringedge2 | user (2026-11-15): "working 100% excluding online mode" | RingEdge 2 NRS engine (§6.3d), SBVA 4.5.0, OpenGL: its NV_gpu_program4 shaders translated, JVS left grip and move stick, raw input aim mouse listed, the mouse or stick as touch pointer (red dot), free play, the extended image's markers |
| `shining-force-cross-raid` | Shining Force Cross Raid | ringedge | works (user: 100%); headless tests (2026-11-19): IC card in files, free play tickets, a scenario quest to its end (card saved), input test; user: works on the desktop (2026-11-19) | RingEdge (§6.3d), SBVB 1.05, Project DIVA Arcade's engine (OpenGL, NVIDIA programs translated): its title server (`sfcserver.rs`, binary structures zlib packed, the card's data handed back), the development IC card in files (card input = its Delete key, a blank card created), CTR-251500 touch panel and pointer, JVS stick and buttons, ALL.Net and billing, free play, open all day |
| `shining-force-cross-elysion` | Shining Force Cross Elysion | ringedge | works (user: 100%); headless tests (2026-11-19): IC card in files, free play GP, a scenario quest to its end (card saved); user: works on the desktop (2026-11-19) | Raid's profile and title server (§6.3d), Ver.C 2.06: its own protocol (22 commands), card format and addresses |
| `shining-force-cross` | Shining Force Cross | ringedge | headless tests (2026-11-25): boot, free play, new IC card registered, card read and written at a game's start, scenario quest to its end; open: ERROR 8103 after a game's end (ALPB's end credit never finalized), no save at the end | Raid's profile and title server (§6.3d), SBRT 1.03 (2009): its own protocol (12 commands, not packed), card format (`0x7212BC`, the game's own blank card) and addresses, keychip play limit upload |
| `maimai-green` | maimai GreeN | ringedge | headless tests (2026-11-20): offline, guest play, test menu; user test pending | Chinese edition SBYC 1.01.00, `maimai_dump_.exe` (unpacked), amLib in the game: system, JVS, touch sensors (COM3) and LED boards emulated in the game's process (`WAL_RINGEDGE_MAIMAI`), the two portrait screens side by side (2160x1920) |
| `maimai-finale` | maimai FiNALE | ringedge | user: perfect (2026-11-22, desktop); online (ARTEMiS), both players' Aime cards | SDEY 1.99B, `maimai_dump_.exe` (unpacked), as `maimai-green` plus the touch controller streaming from the start, player 2's Aime reader on COM2 (`WAL_AIME_READER_2P`), the card touched after the entry button |
| `kancolle-arcade` | KanColle Arcade | seganu | user 100% (2026-11-15): guest and Aime card play | Sega Nu (§6.3m), SDBZ 7.40, 64-bit: NVIDIA-only OpenGL translated (`WAL_NVGL`: unified memory, command lists, bindless), WGL_NV_DX_interop for its movies, ALL.Net, billing, ICF, AimeDB, Aime COM10, 3M touch COM1, its title server (admirals, sorties, drops, progress per Aime card) |
| `crossbeats-rev` | crossbeats REV. | alls | user 100% (2026-11-16, desktop): mouse with the red dot, touchpad multi-touch | SUNRiSE's predecessor (§6.3l, `WAL_ALLS_BOARD=cxb`), SDCA: options read up to the executable's last folder, the game server answering requests up to version 10102 (ARTEMiS' REV. tables, songs and events the options hold, REV.'s saves), touches in its 1920x1080 layout (`WAL_CXB_TOUCH`) |

Wine's builtin DirectSound breaks several games in ways that do not look like sound bugs
(Crimzon Clover's window/mixer sizes, Dragon Dance's crash, Homura stuck loading, Exception and
EN-Eins showing nothing, Psychic Force never opening its I/O): they need native dsound and
DirectMusic (winetricks, their `tricks`). The shared prefix has them; the games that do not
list dsound get wine's.

NxL launcher stand-ins: Psychic Force 2012, Tottemo E Mahjong and Dragon Dance ship a small
`game.exe` that creates the NESiCAxLive launcher events/shared memory/pipe (`NxLEvent_*`,
`NxLMMF_*`, `\\.\pipe\NxLPipe*`) and starts the real game (`game2.exe launcher`,
`game_liong.exe -s`): the profiles run that stub, the child loads our iDmacDrv32.dll from the
run directory.

winmm joysticks are hidden from every game (`WAL_JOYSTICK_DISABLE=0` shows them): a cabinet has
none, and games that read them next to their board (Ge-Sen Love Plus Pengo, Phantom Breaker)
got the pads twice.

Gamepads: Back inserts a coin, L3/R3 are the service and test switches (keyboard `F1` / `F2`).

Launcher test helper: `--input-script FILE` replays `<seconds> p<N> <inputs>` lines (OR-ed with
real devices); NESYS `GAME_START` (0x04) in the payload log means a credit started.

TODO, roughly by priority:

* Live play test with keyboard and SDL gamepads; wheel `devices` mapping on real hardware.
* Graphics modes `dgvoodoo` and `d7vk` untested; DXVK path untested with this game.
* Lightgun backend: port `batocera-wine-guns` (evdev `ID_INPUT_GUN` guns, mouse fallback); needs
  gun axes in the virtual stick or a separate gun state in the protocol (protocol version bump).
* Outputs: payload → launcher (lamps, force feedback, recoil) with system-defined ids.
* NESiCA: verify card insertion/NESYS card data in a real play session; per-game patches.
* Settings the batocera script has and the launcher does not: fonts, redistributable installs,
  save-file linking, virtual desktop, FSR, NVAPI, hidraw.
* More systems (Type X JVS, ...).
