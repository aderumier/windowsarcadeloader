# Open Arcade Loader

**Play PC-based arcade games on Linux, and natively on Windows, from their original dumps.**

Most arcade cabinets of the last twenty years are PCs inside: a Windows (or Linux) game that
talks to cabinet hardware a home PC does not have, such as JVS I/O boards, a dongle or keychip,
card readers, light guns, force feedback drive boards, lamps, and the arcade's network services.
Open Arcade Loader runs these games on an ordinary PC by emulating that hardware and those
services, so a game boots, takes coins, plays and saves as it does on its cabinet, with your
keyboard, gamepad, wheel or light gun.

It has three parts:

* a **launcher** (`arcade-loader`, Rust): reads the inputs (keyboard, gamepads, wheels, light
  guns), prepares the Wine prefix and runner (or runs natively on Windows), mounts SquashFS game
  images, starts the game and its servers, and forwards the inputs to the game over TCP;
* **per-system payload DLLs**, loaded into the game process: they emulate each cabinet's I/O,
  dongle, card readers and network services, and fix the display (any desktop resolution,
  aspect ratio, scaling, bezels, shaders, frame rate);
* a **GUI frontend** (`arcade-loader` without a game): the game list, per-device control
  mapping, wheel calibration, player order, cards and per-game options.

The Linux loader's native Linux games (Lindbergh, Raw Thrills, IGS, Namco N2 / ES1, Global VR,
Gaelco...) start from the same launcher, GUI and images, without Wine.

## Features

* **Systems**: Taito Type X / X2, NESiCAxLive 1 / 2, Global VR, Namco ES3, Tsunami, Sega
  RingEdge / RingWide, Sega Nu, ALLS and APM3, Sega Amusements Shell PCs, Sega Europa-R,
  Konami e-Amusement PC, Wahlap, UNIS, Adrenaline, Raw Thrills and other arcade PCs; Sega
  Lindbergh and more through the Linux loader. 600+ games, listed in the Games table below.
* **Inputs**: keyboard, gamepads, wheels (calibrated, with an H shifter), light guns (Sinden
  frame, multiple guns), touch from a mouse or a pad stick; a common pad layout for every game;
  the game only sees the launcher's inputs.
* **Cabinet hardware**: JVS and other I/O boards, keychips and dongles, coin and free play,
  service / test menus, card readers (Aime, Banapass, NESiCA, e-Amusement), cameras and
  microphones without a real device.
* **Network services**: local ALL.Net, NESiCAxLive, e-Amusement and per-game servers, so online
  games boot, keep their players' cards and progress; cabinet link across PCs of the network.
* **Force feedback and outputs**: wheel force feedback, rumble, gun recoil, lamps and LEDs sent
  over the network (MAME's output protocol, for MAMEHooker, BackForceFeeder...).
* **Display**: any desktop resolution, 4:3 games kept 4:3, bezels, shader chain (FSR, CRT,
  scanlines), frame rate limit, screen rotation.
* **Packaging**: read-only SquashFS game images with a writable overlay; saves kept outside the
  dump; Batocera integration.

## Quick start

* Build: `./build.sh` (`dist/arcade-loader`, `dist/payloads/*.dll`)
* Run: `dist/arcade-loader run <dump>/<gameid>.windowsloader`
* Frontend: `dist/arcade-loader` without a game opens the GUI.
* Wine (Linux): nothing to install. The runner the games are tested on (GE-Proton, about 600 MB)
  is downloaded into `wine-runners/` when missing, at the first prefix setup or game start; the
  system's Wine is not used. `runner_install: false` in `launcher.yaml` turns this off. Run the
  loader as your own user, not with `sudo`.

## Usage

* Frontend: `dist/arcade-loader` without a game opens the GUI: every game, its controls mapped
  per device (keyboard, gamepad, wheel) into `userprofiles/`, its dump folder, launch. Esc (any
  keyboard) or Back+Start stops the game. "Wheel calibration" and "Players": see
  [Wheel calibration](#wheel-calibration) and [Players and devices](#players-and-devices).
  "NESiCA card" sets the player's card of every NESiCA game (`userprofiles/nesica-card.yaml`):
  card id ("New card": a fresh one) and player name (games whose card has one: Fighting EX
  Layer); each game keeps its own progress on it.
  "e-Amusement card" sets the player's card of every Konami game
  (`userprofiles/eamuse-card.yaml`): card id and PIN (with a PIN, the loader's e-Amusement
  server registers the card: the game only asks the PIN); each game keeps its own progress.
* Linux loader games: system `linuxloader`, `<gameid>.linuxloader` in the dump: see
  [Linux loader games](#linux-loader-games).
* Native Windows (10/11 x64, WIP): `WINDOWS_LAUNCHER=1 ./build.sh` also builds
  `dist/arcade-loader.exe`. Same dumps, profiles and payloads, no Wine: squashfs images are
  mounted by `mount.exe` (WinFsp), a dump's own DLLs are used first (no DXVK or d7vk), the
  loader's runtimes and codecs stay in its folder (nothing installed in Windows). See
  [docs/IMPLEMENTATION.md §5.6](docs/IMPLEMENTATION.md).
* SquashFS game images on Linux: the kernel's squashfs and overlayfs (fast: Magician's Dead
  boots in 30 s, 2+ min through FUSE) through `squashfs-mount`, installed next to the launcher
  and run with `sudo -n`. It needs a sudoers rule for that file, kept root-owned (a rule naming
  a file the user can write is root for that user), e.g. `/etc/sudoers.d/openarcadeloader`:
  `<user> ALL=(root) NOPASSWD: /opt/openarcadeloader/squashfs-mount`. Without one (or
  `WAL_KERNEL_MOUNT=0`, or an image whose files belong to another user), FUSE: squashfuse
  (squashfuse_ll when installed) and fuse-overlayfs.
* Regression test: `tools/regression.py` (see its header), then `tools/gamelist.py` to refresh
  the list below
* Documentation: [docs/IMPLEMENTATION.md](docs/IMPLEMENTATION.md) (implementation),
  [DESIGN.md](DESIGN.md) (research notes)

### Players and devices

Every device is found at launch, and the players are given out with no setup; the GUI's
"Players" window only changes the order.

* **Gamepads and wheels** (SDL): the frontend's order first (Batocera's generator passes its
  players' pads in `WAL_PLAYER_PADS`), then SDL's. A priority list set in "Players"
  (`userprofiles/players.yaml`, by SDL GUID) goes before both: its connected devices take P1,
  P2... in its order. Two identical pads share a GUID and take its entries in the frontend's
  order. A device plugged in during the game takes the first free player.
* **A wheel is always P1**, and the first gamepad joins it there, so the driver also
  navigates the menus and presses the cabinet buttons; a second wheel takes the first free
  player.
* **Lightguns** (gun games): devices udev tags `ID_INPUT_GUN=1` (Batocera's gun rules,
  Sinden...); with no tagged device, any absolute pointer (`ABS_X` /
  `ABS_Y` + left button) that is not a touchpad or a streaming client's virtual pointer. They
  take P1, P2... in device order. Guns are grabbed (`input.guns_grab`): a Sinden's
  off-screen reload never clicks the desktop and steals the game window's focus.
* **Mice** fill the remaining players as guns or pointers, USB mice before a laptop's
  touchpad and TrackPoint; a touchpad's never-moving mouse node is skipped. One physical mouse
  is one pointer even when it has several mouse nodes (Razer Viper), and a keyboard's macro
  mouse node (Razer BlackWidow) is no player's. `input.guns_mice` limits how many mice aim.
* **Lightgun and mouse priority**: a second list in "Players" (`userprofiles/pointers.yaml`,
  by USB `vendor:product`) goes first, as the gamepads' one does.
* **Keyboard**: the cabinet panel layout (top row Ctrl Alt Space C, bottom row Shift Z X V),
  F1 service, F2 test, Esc stops the game.
* Only the launcher's inputs reach the game: the payloads hide the real keyboard, mouse,
  DirectInput, XInput and winmm joysticks from it, so a device never acts twice.

### Wheel calibration

"Wheel calibration" in the GUI calibrates a wheel and its pedals once per machine
(`userprofiles/wheels.yaml`, by device name). The wizard asks you to:

1. center the wheel and release every pedal;
2. turn it fully left, then fully right, to its stops (the wheel's rotation between the stops
   is known for common models, e.g. 1080 degrees for a Logitech PRO, and can be edited);
3. press the gas, brake and clutch pedals fully (each can be skipped);
4. press the wheel's button for each gamepad button (the paddles as R1 / L1 for shift up /
   down, A, B, X, Y, Start, Back as coin...; each can be skipped);
5. put an H shifter, if plugged into the wheel, in gears 1 to 7 and reverse ("Shifter..." does
   this step alone on a calibrated wheel).

The wheel is then read as a gamepad: steering on the left stick, gas on R2, brake on L2,
clutch on the right stick, each end with a small dead band so a jittery sensor still reaches
0 and full scale. Every game's gamepad mapping drives it with no per-game wheel table (each
game's Wheel tab can still change it). A game steers over its cabinet's lock
(`input.wheel_lock`, 270 degrees by default), not the wheel's whole turn: the rest of the turn
is held at the end. A wheel its Linux driver already locks (Batocera sets the range) is used
as it is. The H shifter drives the H shifter games (Daytona Championship USA, SEGA Racing
Classic, Initial D Zero / THE ARCADE); no gear held is neutral. Force feedback goes to the
wheel through evdev (constant force, spring, damper), rumble to gamepads through SDL.

### Sinden lightgun frame

Lightgun games automatically enable a native Sinden frame when a Sinden is connected at
launch. The gun driver must already be running. The game's **Common** options include
**Sinden border** (`auto`, `1` always on, `0` off), **Border size**, and **Border color**.
These can also be set globally in `launcher.yaml` or per game in `userprofiles/`:

```yaml
env:
  WAL_SINDEN_BORDER: "auto"
  WAL_SINDEN_BORDER_SIZE: "medium"
  WAL_SINDEN_BORDER_COLOR: "white"
```

Size accepts Batocera's `thin` (1%), `medium` (2%), `big` (2% color plus 1% outer black),
or a decimal percentage of the screen width, from `0.1` to `10`. Color accepts `white`,
`red`, `green`, `blue`, or a quoted `#RRGGBB` value. The frame covers the monitor; the
complete game picture is scaled into its interior with its aspect preserved. Physical
gun and mouse aim is transformed to match. Existing aspect/stretch settings still apply
to the game picture inside that frame.

Bezel artwork and the game are composed together inside the frame, including Top Gun 2's
dynamic landscape bezel and separate portrait bezels.

Presentation uses the payload's native Direct3D 8/9/11 or OpenGL hooks, following
linuxloader's clean-frame approach. It adds GPU copies and a scaled draw while enabled;
there is no CPU pixel readback and no gamescope requirement. A performance impact has
not yet been measured on real games. A profile that already explicitly enables gamescope
continues to use its existing setting; the border itself never enables it.

Batocera's generator passes `controllers.guns.borderssize`,
`controllers.guns.borderscolor`, and `controllers.guns.bordersmode` (plus the game-specific
`bordersmode`) from system config. `hidden` disables the frame and `force` enables it;
auto activates only for a gun game with a detected Sinden. Optional overrides are
`wal_sinden_border`, `wal_sinden_border_size`, and `wal_sinden_border_color`.
`tools/batocera/install-openarcadeloader.sh` also updates the generator when installing into an RGS tree.

## Windows games: Wine, payload and TCP input

A Windows game runs in Wine (or natively on Windows) with a **payload DLL** inside its
process. The launcher owns everything physical (devices, mapping, Wine runner and prefix, the
game's process); the payload owns everything native: it answers the cabinet hardware and
service APIs the game calls. The two talk over TCP on 127.0.0.1 (`crates/protocol`, port
`WAL_PORT`, 33700 by default); no system-specific knowledge crosses the socket.

```text
 arcade-loader (Rust, Linux)                     Wine: game.exe + payload DLL (crates/payload-*)
 ┌──────────────────────────────┐ TCP 127.0.0.1  ┌────────────────────────────────────────┐
 │ SDL3 pads / wheels, evdev    │ WAL_PORT 33700 │ payload-common TCP client              │
 │ keyboards, guns, mice, touch │                │   ─► 4 virtual arcade sticks           │
 │   ─► profile mapping         │                │   ─► the system's emulation: JVS on a  │
 │   ─► 4 virtual arcade sticks ┼─ Input, Touch ►│      COM port, iDmacDrv, amLib, ACIO.. │
 │                              │                │   ─► the game reads its cabinet's I/O  │
 │ FFB on wheels / pads,        │                │                                        │
 │ network outputs (MAME proto) ◄ Output, Named ─┼ drive board FFB, lamps, gun recoil     │
 │ Wine env, prefix, run dir    │                │ keychip, dongle, cards, servers, video │
 └──────────────┬───────────────┘                └────────────────────────────────────────┘
                └─ starts: wine wal-loader.exe <payload.dll> <game.exe>  (or the game, whose
                   driver DLL is the payload: NESiCAxLive's iDmacDrv32.dll)
```

1. **Launch**: from the game's profile (`systemprofiles/<system>/<game>.yaml`, overridden by
   `userprofiles/`), the launcher picks the Wine runner and prefix, builds a run directory
   linking the dump (read-only images: a writable overlay), and sets the payload's options in
   the environment (`WAL_*`: free play, drives, resolution, shaders...).
2. **Payload loading**: `wal-loader.exe` (or `wal-loader64.exe`) starts the game suspended and
   patches its entry point to load the payload before any of the game's code runs. A game that
   imports a cabinet driver DLL gets the payload in its place instead.
3. **Hooks**: the payload hooks the game's imports (Win32, Direct3D, DirectInput, COM ports,
   sockets, files) to emulate the cabinet: JVS and other I/O boards, keychip and dongle, card
   readers, the drive board, the arcade's network services, and the display (any resolution,
   aspect ratio, bezels, shaders, frame rate limit, Sinden frame). The real keyboard, mouse
   and joysticks are hidden from the game.
4. **Input**: both sides send `Hello`, then the launcher sends the full state of 4 virtual
   arcade sticks (d-pad, 8 buttons, start, coin, card, service, test, two sticks, two pedals)
   on connection and at every change, and touch points (several processes may connect: ALLS'
   amdaemon and its game); the payload turns them into the native I/O the game
   reads (a JVS switch frame, an analog channel, a gun position...).
5. **Outputs**: the payload sends force feedback (`Output`) and lamps and recoil by their MAME
   names (`Named`): the launcher plays them on the wheel or pad and forwards them to the
   network outputs. A game can also ask to be relaunched with other arguments (`Relaunch`).
6. **Stop**: Esc or Back+Start: the launcher sends `Quit` (the game closes its network
   sessions), then ends the game and its Wine processes.

On native Windows the same payloads, profiles and protocol are used, without Wine.

## Linux loader games

The Linux loader (a separate project, in C) runs the arcade games that are Linux programs:
Sega Lindbergh, Raw Thrills, IGS, Namco N2 / ES1, Global VR, Gaelco... It loads the game's ELF,
hooks it, and emulates its boards (JVS, drive board, RIO...), graphics and sound. Open Arcade
Loader starts it in place of Wine, so these games get the same front as the Windows ones:
GUI, profiles, options, SquashFS images, inputs and outputs. The two programs share no code
(this one is GPL-3.0, the Linux loader CC BY-NC-SA 4.0): they talk over the same TCP protocol as
the Windows payloads (`crates/protocol`).

```text
 arcade-loader (Rust)                           linuxloader (C)
 ┌───────────────────────────┐   TCP 127.0.0.1  ┌──────────────────────────────┐
 │ profiles / GUI / squashfs │   TCP_PORT       │ tcpInput.c (INPUT_MODE = 3)  │
 │ inputs ─────────────────► ┼── Input, Touch ─►│ frame ─► game actions ─► JVS │
 │ FFB / network outputs ◄── ┼── Output, Named ◄│ force feedback, lamps, recoil│
 └───────────────────────────┘                  └──────────────────────────────┘
```

1. **Finding the game**: a dump (or image) holds `<gameid>.linuxloader` instead of
   `.windowsloader` (same format), naming the game's ELF; its profile is
   `systemprofiles/linuxloader/<gameid>.yaml` (161 games). The GUI also recognises a dump
   without the marker from the ELF's MD5 (`systemprofiles/exe-index.yaml`) and writes it.
   A `.squashfs` image without the marker is recognised the same way (its executable's size
   and MD5, read without mounting) and the file is written in the image's overlay,
   `saves/<image folder>/<image name>/upper/<gameid>.linuxloader` (`.windowsloader` for the other
   systems): outside the image, shown at the mounted root. Nothing is written when the game is
   not in the index or several games share the executable.
2. **Launch**: the launcher writes `linuxloader.ini` in the game's run folder (the profile's
   `linuxloader: ini:` section filled with the GUI's options, plus `[Input] INPUT_MODE = 3`),
   then starts `linuxloader [args] -c <ini> -g <ELF folder> <ELF>` from the ELF's folder, in its own
   process group, with `TCP_PORT`, `TCP_MAP` and the profile's `env` (in gamescope when the
   profile asks). `arcade-loader run --dry-run` prints the configuration and the command.
3. **Inputs**: the launcher reads every device (pads, keyboard, wheels, guns, touch, players'
   order, pad layout) and sends virtual stick frames over TCP. The Linux loader opens no real
   device in this mode: `TCP_MAP` (from the profile's `native_map`, e.g.
   `b1=Trigger,lx=GunX`) turns each frame into the game's actions, by their `controls.ini`
   names, which then go through its JVS and other emulated boards.
4. **Outputs**: the Linux loader sends force feedback back (`FFB_CONSTANT`, `FFB_SPRING`,
   `FFB_DAMPER`, `FFB_VIBRATION`) and lamps and gun recoil (MAME output names): the launcher
   plays them on the wheel or pad and forwards them to the network outputs, as it does for a
   Windows game.
5. **Stop**: Esc or Back+Start, as for every game: the launcher ends the Linux loader's process
   group.

This is in progress (game-by-game input modules, per-game library paths):
[docs/LINUXLOADER-INTEGRATION.md](docs/LINUXLOADER-INTEGRATION.md).

## Games (602)

Status: as verified by hand (docs/IMPLEMENTATION.md). Regression test: the game's latest
automated run (started, still running, a window, a picture, sound; attract mode, coin and start
after 30 s). Picture and sound checks can miss a dark or silent moment of an attract mode: a
"fail" there is to be confirmed by hand. Network play: linked cabinets on other PCs of the
network (the GUI's Common options, "Cabinet link"). Outputs: what the network outputs send
(the GUI's Common options, "Network outputs": MAME's protocol on TCP port 8000, for MAMEHooker,
BackForceFeeder...); every game with force feedback also sends it as a Sega drive board's
frames (`RawDrive`); "not seen": wired, not seen working in a test. Windows: the game on native
Windows (`tools/windows-status.json`), from the latest batch run of the Windows test PC (each
game from a clean save, about a minute: attract mode or title screen, no play); "not tested":
not run on Windows yet (only the Type X / X2, NESiCAxLive 1 / 2, Raw Thrills, RingWide and
RingEdge dumps so far).
Linux regression test: every loader image of the roms share booted headless on a Linux desktop
with the current loader (read-only image, writable overlay, about 90 s: attract mode or title
screen), with the run's date (`tools/linux-retest-status.json`); "to recheck": a second, longer
run to come; "not tested yet": not reached by the run yet. The Linux loader games (System: their roms share
folder, `lindbergh` for those with no image yet): each share image started on the Batocera box
as EmulationStation does (120 s), checked for attract mode at full screen or its own shape.

<!-- GAMELIST BEGIN (tools/gamelist.py) -->
| Game id | Game | System | Status | Windows | Linux regression test | Network play | Outputs | Regression test | Run |
|---|---|---|---|---|---|---|---|---|---|
| `mario-kart-arcade-gp-dx` | Mario Kart Arcade GP DX (Namco ES3) | namcoes3 | works (user: 100%); Namcam and Banapass card reader not implemented; cabinet link across PCs | runs: attract mode / title screen | attract mode (2026-12-15) | cabinet link | lamps, LEDs (not seen) | not in the test |  |
| `point-blank-x` | Point Blank X | namcoes3 | works (headless tests: coins, start, aim and shots, operator menu), 2 guns | runs: attract mode / title screen | attract mode (2026-12-15) |  | lamps (JVS), start and gun LEDs, recoil | not in the test |  |
| `mach-storm` | Mach Storm | namcoes3 | works (user: 100%) | runs: attract mode / title screen | attract mode (2026-12-15) |  | lamps (JVS) | not in the test |  |
| `lost-land-adventure` | Lost Land Adventure | namcoes3 | works (user: 100%), 2 guns; test menu behind the game: alt-tab | runs: attract mode / title screen | attract mode (2026-12-15) |  | lamps, recoil | not in the test |  |
| `time-crisis-5` | Time Crisis 5 | namcoes3 | works (user: 100%; headless tests: coins, pedals, aim and shots, tutorial, operator menu), 1 gun | runs: attract mode / title screen | attract mode (GPU memory watchdog raised to 12 GB) (2026-12-16) |  | lamps (JVS) | not in the test |  |
| `tekken-7` | Tekken 7 | namcoes3 | works (user: 100%, online with Banapass cards), 1 player per cabinet | runs: attract mode / title screen | runs: attract mode, title after a ~130 s boot (2026-12-16) |  | lamps (JVS) | not in the test |  |
| `tekken-7-fated-retribution` | Tekken 7 Fated Retribution | namcoes3 | works (user: 100%, online with Banapass cards), 1 player per cabinet | runs: attract mode / title screen | attract mode (240 s run) (2026-12-16) |  | lamps (JVS) | not in the test |  |
| `tekken-7-fated-retribution-round-2` | Tekken 7 Fated Retribution Round 2 | namcoes3 | works (user: 100%, online with Banapass cards, insignia rate boost), 1 player per cabinet | runs: attract mode / title screen | runs: attract mode, title (2026-12-16) |  | lamps (JVS) | not in the test |  |
| `pokken-tournament` | Pokkén Tournament | namcoes3 | user 100% (24.05 with Banapassport cards, 26.02 offline), 1 player per cabinet, English text | runs: attract mode with its movies (stereo mix format, WAL_WASAPI_STEREO) | attract mode (2026-12-15) |  | lamps (JVS) | not in the test |  |
| `jojos-bizarre-adventure-last-survivor` | JoJo's Bizarre Adventure - Last Survivor | namcoes3 | works offline (headless tests: system check, coins, start, PP purchase, mode select, operator menu), touch with the mouse, English text; no game server: national / store battles off | runs: attract mode / title screen | attract mode (2026-12-15) |  | lamps (JVS) | not in the test |  |
| `sword-art-online-deep-explorer` | Sword Art Online Arcade - Deep Explorer | namcoes3 | works (user: 100%), online with the built-in game server and Aime cards, menus touched with the mouse; Japanese text | runs: BANDAI NAMCO logo after 5 min | not tested yet |  | not yet | not in the test |  |
| `mobile-suit-gundam-extreme-vs-2` | Mobile Suit Gundam Extreme Vs. 2 | namcoes3 | works (user: 100%), the shop's live monitor started beside the cabinet, built-in game server with Banapassport cards, free play; Japanese text | runs: attract mode / title screen | attract mode (GPU memory watchdog raised to 12 GB) (2026-12-16) |  | not yet | not in the test |  |
| `mobile-suit-gundam-extreme-vs-2-xboost` | Mobile Suit Gundam Extreme Vs. 2 XBoost | namcoes3 | works (user: 100%; live monitor + cabinet, card registration and load, Triad CPU battles saved, rank match season), built-in game server with Banapassport cards, free play; Japanese text | runs: attract mode / title screen | attract mode (GPU memory watchdog raised to 12 GB) (2026-12-16) |  | not yet | not in the test |  |
| `mobile-suit-gundam-extreme-vs-2-overboost` | Mobile Suit Gundam Extreme Vs. 2 OverBoost | namcoes3 | works (user: 100%; live monitor + cabinet, card registration and load, Triad CPU battles saved with player levels, class matches), built-in game server with Banapassport cards, free play; Japanese text | runs: attract mode / title screen | attract mode (GPU memory watchdog raised to 12 GB) (2026-12-16) |  | not yet | not in the test |  |
| `mobile-suit-gundam-extreme-vs-2-infinite-boost` | Mobile Suit Gundam Extreme Vs. 2 Infinite Boost | namcoes3 | works (user: 100%; live monitor + cabinet, card registration and load, practice and route battles), built-in game server with Banapassport cards, free play; Japanese text | runs: attract mode / title screen | attract mode (GPU memory watchdog raised to 12 GB) (2026-12-16) |  | not yet | not in the test |  |
| `taiko-no-tatsujin-nijiro-version` | Taiko no Tatsujin Nijiro Version | namcoes3 | works (user: 100%; boot online, card registration and load, songs played and scored, results saved), built-in game server with Banapassport cards, every song unlocked, free play | runs: attract mode / title screen | attract mode (2026-12-15) |  | not yet | not in the test |  |
| `synchronica` | Synchronica | namcoes3 | works (user: 100%, 2026-12-03; headless: boot checks, Banapassport cards with the built-in game server (registration, name entry, login, a 3-track credit saved: scores, titles, crowns, reloaded on the next login), guest play, coins, free play, test menu); touch screen = mouse or gun (red dot), touchpad / touchscreen fingers, pad stick pointer; the first title touch puts the card in | runs: attract mode / title screen | runs: title and song select, also with the clock between 2:00 and 7:00 (2026-12-16, 315b149) |  | not yet | not in the test |  |
| `mobile-suit-gundam-uc-card-builder` | Mobile Suit Gundam U.C. Card Builder | namcoes3 | works (user: 100%, 2026-12-03; headless: boot checks, Banapassport card registration and login, deck building, mission battles in auto pilot and manual, results and tutorial progress saved, reloaded on the next login), built-in game server, free play; the two screens split in one window (a key cycles both / main / touch screen), virtual card table with a card binder of the game's 392 cards (its own pictures), cards dragged with the mouse or touchpad / touchscreen fingers (red dot); Japanese text | runs: attract mode / title screen | attract mode (2026-12-15) |  | not yet | not in the test |  |
| `pac-man-battle-royale-chompionship` | Pac-Man Battle Royale Chompionship | namcoes3 | works (user: 100%, 2026-11-28), 4 players (the corner stations), free play | runs: attract mode / title screen | attract mode (2026-12-15) |  |  | not in the test |  |
| `star-wars-battle-pod` | Star Wars Battle Pod - The Force Awakens | namcoes3 | boots (2026-10-06), not user-verified | runs: attract mode / title screen | attract mode (2026-12-15) |  | lamps (JVS) | not in the test |  |
| `wangan-midnight-maximum-tune-5` | Wangan Midnight Maximum Tune 5 | namcoes3 | works (user: game works; headless: cards, new player, car, race, save) | runs: attract mode / title screen | attract mode (2026-12-15) | cabinet link | lamps (JVS) | not in the test |  |
| `wangan-midnight-maximum-tune-5dx` | Wangan Midnight Maximum Tune 5DX | namcoes3 | works (user), full screen; cards and game server | runs: attract mode / title screen | attract mode (2026-12-15) | cabinet link | lamps (JVS) | not in the test |  |
| `wangan-midnight-maximum-tune-5dxp` | Wangan Midnight Maximum Tune 5DX+ | namcoes3 | works (user), English; cards and game server | runs: attract mode / title screen | attract mode (2026-12-15) | cabinet link | lamps (JVS) | not in the test |  |
| `wangan-midnight-maximum-tune-6` | Wangan Midnight Maximum Tune 6 | namcoes3 | works (user: 100%), cards and game server | runs: attract mode / title screen | attract mode (2026-12-15) | cabinet link | lamps (JVS) | not in the test |  |
| `wangan-midnight-maximum-tune-6r` | Wangan Midnight Maximum Tune 6R | namcoes3 | works (user: 100%) | runs: attract mode / title screen | attract mode (2026-12-15) | cabinet link | lamps (JVS) | not in the test |  |
| `wangan-midnight-maximum-tune-6rr` | Wangan Midnight Maximum Tune 6RR | namcoes3 | works (user: 100%) | runs: attract mode / title screen | attract mode (240 s run) (2026-12-16) | cabinet link | lamps (JVS) | not in the test |  |
| `farcry-paradise-lost` | Far Cry Paradise Lost | globalvr | works (user: 100%) | runs: attract mode / title screen | attract mode (2026-12-15) |  | lamps, recoil, gun motors, kill LEDs, damage, life | not in the test |  |
| `aliens-extermination` | Aliens Extermination | globalvr | works (user: 100%), 2 guns (trigger also starts), movies | runs: attract mode / title screen | attract mode (2026-12-15) |  | lamps, recoil, ammo LEDs, damage, ammo, life, credits | not in the test |  |
| `the-swarm` | The Swarm | globalvr | works (user: 100%), 2 guns (fire, grenade, shield); stage changes: the game started again with the next map (Relaunch message), works (user: 100%); new high scores not saved | runs: attract mode / title screen | attract mode (2026-12-15) |  |  | not in the test |  |
| `need-for-speed` | Need for Speed | globalvr | works (user: 100%) | runs: frontend attract | attract mode (2026-12-15) |  |  | not in the test |  |
| `need-for-speed-gt` | Need for Speed GT | globalvr | works (user: 100%) | runs: attract mode / title screen | attract mode (2026-12-15) |  |  | not in the test |  |
| `need-for-speed-underground` | Need for Speed Underground | globalvr | works (user: 100%) | runs | attract mode (2026-12-15) |  |  | not in the test |  |
| `need-for-speed-carbon` | Need for Speed Carbon | globalvr | works (user: 100%); force feedback not tested on a wheel | runs | runs: attract mode on the default runner GE-Proton11-19 with its win32u fix (GE branch winex11-fullscreen-child-gl d6dff6b0; stock GE-Proton11-15..11-19: white window, GE commit 86f86f86), fresh dotnet11 prefix (2026-12-16) |  |  | not in the test |  |
| `nascar-racing` | NASCAR Racing | globalvr | works (user: 100%) | runs | attract mode (scheduled restart screen fixed in 057acff) (2026-12-15) |  |  | not in the test |  |
| `nascar-team-racing` | NASCAR Team Racing | globalvr | works (user: 100%) | runs | runs: attract mode on the default runner GE-Proton11-19 with its win32u fix (GE branch winex11-fullscreen-child-gl d6dff6b0; stock GE-Proton11-15..11-19: white window, GE commit 86f86f86), fresh dotnet11 prefix (2026-12-16) |  |  | not in the test |  |
| `blazing-angels` | Blazing Angels: Squadrons of WWII | globalvr | works (user: 100%) | runs: attract mode / title screen | attract mode (2026-12-15) |  |  | not in the test |  |
| `beach-head-2000` | Beach Head 2000 | globalvr | works (user: 100%) | runs: attract mode | attract mode (2026-12-15) |  |  | not in the test |  |
| `beach-head-2002` | Beach Head 2002 | globalvr | works (user: 100%) | runs: attract mode | attract mode (2026-12-15) |  |  | not in the test |  |
| `beach-head-2003-desert-war` | Beach Head 2003 Desert War | globalvr | works (user: 100%), machine gun, cannon, missiles | runs: attract mode | attract mode (2026-12-15) |  |  | not in the test |  |
| `twisted-nitro-stunt-racing` | Twisted: Nitro Stunt Racing | globalvr | works (user: 100%) | runs | runs: attract mode on the default runner GE-Proton11-19 with its win32u fix (GE branch winex11-fullscreen-child-gl d6dff6b0; stock GE-Proton11-15..11-19: white window, GE commit 86f86f86), fresh dotnet11 prefix (2026-12-16) |  |  | not in the test |  |
| `redline-rampage` | Redline Rampage | globalvr | works (user: 100%) | runs | runs: attract mode on the default runner GE-Proton11-19 with its win32u fix (GE branch winex11-fullscreen-child-gl d6dff6b0; stock GE-Proton11-15..11-19: white window, GE commit 86f86f86), fresh dotnet11 prefix (2026-12-16) |  |  | not in the test |  |
| `justice-league-heroes-united` | Justice League: Heroes United | globalvr | works (user: 100%), 2 players | runs | attract mode (high scores), run from an extracted copy: the image's Hercules folder is root-only, unreadable to the user-run test mount (2026-12-16) |  |  | not in the test |  |
| `madden-nfl-season-2` | EA SPORTS Madden NFL Football Season 2 | globalvr | works (user: 100%) | runs | attract mode (2026-12-15) |  |  | not in the test |  |
| `sin` | SiN | globalvr | works (user: 100%) | runs: attract mode / title screen | attract mode (2026-12-15) |  | recoil | not in the test |  |
| `heavy-gear-ii` | Heavy Gear II | globalvr | works (user: 100%) | runs: attract mode / title screen | attract mode (2026-12-15) |  |  | not in the test |  |
| `pga-tour-golf-championship-edition-iii` | PGA TOUR Golf Championship Edition III | globalvr | works (user: 100%) | runs: attract mode (course movies) | attract mode (2026-12-15) |  |  | not in the test |  |
| `pga-tour-golf-championship-edition-ii` | PGA TOUR Golf Championship Edition II | globalvr | works (user: 100%) | runs: attract mode (course movies) | attract mode (2026-12-15) |  |  | not in the test |  |
| `pga-tour-golf` | PGA TOUR Golf | globalvr | works (user: 100%), trackball: the mouse or touchpad (or stick) | runs: attract mode (course movies) | attract mode (2026-12-15) |  |  | not in the test |  |
| `pga-tour-golf-team-challenge` | PGA TOUR Golf Team Challenge | globalvr | works (user: 100%), trackball: the mouse or touchpad (or stick) | runs | attract mode (scheduled restart screen fixed in 057acff) (2026-12-15) |  |  | not in the test |  |
| `ultrapin` | UltraPin | globalvr | works (user: 100%) | runs: attract mode / title screen | attract mode (2026-12-15) |  |  | not in the test |  |
| `akai-katana-shin` | Akai Katana Shin | nesica | in game (GAME_START) | runs: attract mode / title screen | attract mode (2026-12-15) |  |  | not in the test |  |
| `aquapazza` | Aquapazza: Aquaplus Dream Match | nesica | works (user: 100%) | runs: attract mode / title screen | attract mode (2026-12-15) |  |  | not in the test |  |
| `arcana-heart-2` | Arcana Heart 2 | nesica | in game (user) | runs: attract mode / title screen | attract mode (2026-12-15) |  |  | not in the test |  |
| `arcana-heart-3-lmss` | Arcana Heart 3 Love Max Six Stars!!!!!! | nesica | in game (user, GAME_START) | runs: attract mode / title screen | attract mode (2026-12-15) |  |  | not in the test |  |
| `suggoi-arcana-heart-2` | Suggoi! Arcana Heart 2 | nesica | works (user: 100%) | runs: attract mode / title screen | attract mode (2026-12-15) |  |  | not in the test |  |
| `battle-fantasia-nesica` | Battle Fantasia (NESiCAxLive) | nesica | works (user: 100%) | runs: attract mode / title screen | attract mode (2026-12-15) |  |  | not in the test |  |
| `spica-adventure-nesica` | Spica Adventure (NESiCAxLive) | nesica | works (user: 100%) | runs: attract mode / title screen | attract mode (2026-12-15) |  |  | not in the test |  |
| `blazblue-central-fiction` | BlazBlue Central Fiction 2.01 | nesica | in game, NESiCA online | runs: attract mode / title screen | attract mode (2026-12-15) |  |  | not in the test |  |
| `blazblue-chronophantasma` | BlazBlue Chronophantasma 2.03 | nesica | works (user: 100%) | runs: attract mode / title screen | attract mode (2026-12-15) |  |  | not in the test |  |
| `blazblue-continuum-shift-2` | BlazBlue Continuum Shift II | nesica | works (user: 100%) | runs: attract mode / title screen | attract mode (2026-12-15) |  |  | not in the test |  |
| `chaos-breaker` | Chaos Breaker | nesica | in fight, music | runs: attract mode / title screen | attract mode (2026-12-15) |  |  | not in the test |  |
| `chaos-code-103` | Chaos Code: New Sign of Catastrophe 1.03 | nesica | in fight (user) | runs: attract mode / title screen | attract mode (2026-12-15) |  |  | not in the test |  |
| `chaos-code-211` | Chaos Code: New Sign of Catastrophe 2.11 | nesica | in fight (user) | runs: attract mode / title screen | attract mode (2026-12-15) |  |  | not in the test |  |
| `crimzon-clover` | Crimzon Clover | nesica | works fullscreen (user: 100%; 1280x800: pillarboxed on a 16:9 screen) | runs: attract mode / title screen | attract mode (2026-12-15) |  |  | not in the test |  |
| `daemon-bride` | Daemon Bride: Additional Gain | nesica | in fight | runs: attract mode / title screen | attract mode (2026-12-15) |  |  | not in the test |  |
| `dariusburst-another-chronicle` | Dariusburst Another Chronicle (1.05) | nesica | works (user: 100%) | runs: attract mode / title screen | attract mode (2026-12-16) |  |  | not in the test |  |
| `dariusburst-another-chronicle-ex` | Dariusburst Another Chronicle EX | nesica | works (user: 100%), 4 players, sound, test menu in Japanese | runs: attract mode / title screen | attract mode (2026-12-16) |  |  | not in the test |  |
| `dark-awake` | Dark Awake: The King Has No Name | nesica | in fight | runs: attract mode / title screen | attract mode (2026-12-15) |  |  | not in the test |  |
| `do-not-fall` | Do Not Fall: Run for Your Drink | nesica | works (user) | runs: attract mode / title screen | attract mode (2026-12-15) |  |  | not in the test |  |
| `dragon-dance` | Dragon Dance | nesica | works (user), smoke and sparkle effects correct with d7vk; crash on applying saved display settings fixed by a code patch | runs: attract mode / title screen | attract mode (2026-12-15) |  |  | not in the test |  |
| `elevator-action` | Elevator Action Death Parade | nesica | works (user: 100%), 4:3 | runs: attract mode / title screen | attract mode (2026-12-15) |  |  | not in the test |  |
| `en-eins-perfektewelt` | EN-Eins Perfektewelt | nesica | works (user) | runs: attract mode / title screen | attract mode (2026-12-15) |  |  | not in the test |  |
| `exception` | Exception | nesica | works fullscreen (user) | runs: attract mode / title screen | attract mode (2026-12-15) |  |  | not in the test |  |
| `gouketsuji-ichizoku` | Gouketsuji Ichizoku: Matsuri Senzo Kuyou | nesica | works (user) | runs: attract mode / title screen | attract mode (2026-12-15) |  |  | not in the test |  |
| `homura` | Homura | nesica | works (user), sound effects and music in game; attract demo silent, as under Windows (original or dump, not the loader) | runs: attract mode / title screen | attract mode (2026-12-15) |  |  | not in the test |  |
| `hyper-street-fighter-2` | Hyper Street Fighter II: The Anniversary Edition | nesica | works (user) | runs: attract mode / title screen | attract mode (2026-12-15) |  |  | not in the test |  |
| `ikaruga` | Ikaruga | nesica | in game (user) | runs: attract mode / title screen | attract mode (2026-12-15) |  |  | not in the test |  |
| `kof-2002-um` | The King of Fighters 2002 Unlimited Match | nesica | works (user) | runs: attract mode / title screen | attract mode (2026-12-15) |  |  | not in the test |  |
| `kof-98-umfe` | The King of Fighters '98 Ultimate Match Final Edition | nesica | works (user) | runs: attract mode / title screen | attract mode (2026-12-15) |  |  | not in the test |  |
| `kof-xiii-climax` | The King of Fighters XIII Climax | nesica | in game, movies | runs: attract mode / title screen | attract mode (2026-12-15) |  |  | not in the test |  |
| `magical-beat` | Magical Beat | nesica | works (user) | runs: attract mode / title screen | attract mode (2026-12-15) |  |  | not in the test |  |
| `nitroplus-blasterz` | Nitroplus Blasterz: Heroines Infinite Duel | nesica | works (user) | runs: attract mode / title screen | attract mode (2026-12-15) |  |  | not in the test |  |
| `persona-4-arena` | Persona 4 The Ultimate in Mayonaka Arena | nesica | works (user: perfect) | runs: attract mode / title screen | attract mode (2026-12-15) |  |  | not in the test |  |
| `persona-4-ultimax` | Persona 4 The Ultimax Ultra Suplex Hold | nesica | works (user) | runs: attract mode / title screen | attract mode (2026-12-15) |  |  | not in the test |  |
| `psychic-force-2012` | Psychic Force 2012 | nesica | works (user) | runs: attract mode / title screen | attract mode (2026-12-15) |  |  | not in the test |  |
| `puzzle-bobble` | Puzzle Bobble | nesica | works (user) | runs: attract mode / title screen | attract mode (2026-12-15) |  |  | not in the test |  |
| `raiden-3` | Raiden III | nesica | in game (user); intro movie black | runs: attract mode / title screen | attract mode (2026-12-15) |  |  | not in the test |  |
| `raiden-4` | Raiden IV | nesica | in game (user), intro movie (with GE-Proton's winedmo MPEG sequence header fix, after 11-7) | runs: attract mode / title screen | attract mode (2026-12-15) |  |  | not in the test |  |
| `rastan-saga` | Rastan Saga | nesica | works (user) | runs: attract mode / title screen | attract mode (2026-12-15) |  |  | not in the test |  |
| `senko-no-ronde-duo` | Senko no Ronde DUO: Dis-United Order | nesica | works, sound effects (user) | runs: attract mode / title screen | attract mode (2026-12-15) |  |  | not in the test |  |
| `skullgirls-2nd-encore` | Skullgirls 2nd Encore | nesica | works (user) | runs: attract mode / title screen | attract mode (2026-12-15) |  |  | not in the test |  |
| `space-invaders` | Space Invaders | nesica | works (user: 100%) | runs: attract mode / title screen | attract mode (2026-12-15) |  |  | not in the test |  |
| `strania` | Strania: The Stella Machina | nesica | works (user), music and sound effects | runs: attract mode / title screen | attract mode (2026-12-15) |  |  | not in the test |  |
| `street-fighter-3-3rd-strike` | Street Fighter III 3rd Strike: Fight for the Future | nesica | works (user) | runs: attract mode / title screen | attract mode (2026-12-15) |  |  | not in the test |  |
| `street-fighter-zero-3` | Street Fighter Zero 3 | nesica | works fullscreen (user) | runs: attract mode / title screen | attract mode (2026-12-15) |  |  | not in the test |  |
| `the-rumble-fish-2` | The Rumble Fish 2 | nesica | works (user) | runs: attract mode / title screen | attract mode (2026-12-15) |  |  | not in the test |  |
| `tottemo-e-mahjong` | Tottemo E Mahjong | nesica | works (user); test menu (TestMode.exe) crashes, TODO | runs: attract mode / title screen | attract mode (2026-12-15) |  |  | not in the test |  |
| `trouble-witches-ac` | Trouble Witches AC: Amalgam no Joutachi | nesica | works (user) | runs: attract mode / title screen | attract mode (2026-12-15) |  |  | not in the test |  |
| `ultra-street-fighter-4` | Ultra Street Fighter 4 | nesica | works (user: 100%), opening video | runs: attract mode / title screen | attract mode (2026-12-15) |  |  | not in the test |  |
| `vampire-savior` | Vampire Savior: The Lord of Vampire | nesica | works (user) | runs: attract mode / title screen | attract mode (2026-12-15) |  |  | not in the test |  |
| `yatagarasu` | Yatagarasu: Attack on Cataclysm | nesica | works (user: 100%), fullscreen with its side portraits, Japanese text | runs: attract mode / title screen | attract mode (2026-12-15) |  |  | not in the test |  |
| `hoshi-to-tsubasa-no-paradox` | Hoshi to Tsubasa no Paradox | nesica2 | works (user: 100%): NESiCA play (the loader's game server) and guest play; the touch screen drawn over the main picture, touched with the mouse (START or its button), shown / hidden with the pad's hotkey or Tab | runs: attract mode / title screen | attract mode (240 s run, GPU memory watchdog raised to 12 GB) (2026-12-16) |  |  | not in the test |  |
| `magicians-dead` | Magician's Dead | nesica2 | works (user: 100%), NESiCA cards (new card registration, the loader's game server: profile and plays saved), tutorial and missions with computer players; Leap Motion hand from the right stick, the mouse or the touchpad; English (option Language, default; original: Japanese) | runs: attract mode / title screen | attract mode (2026-12-15) |  |  | not in the test |  |
| `street-fighter-v` | Street Fighter V Type Arcade | nesica2 | works (user: 100%), NESiCA card (registration, play records saved), free play, arcade against the computer (one player per cabinet) | runs: attract mode (no dialog) | attract mode (2026-12-15) |  |  | not in the test |  |
| `million-arthur-arcana-blood` | Million Arthur Arcana Blood | nesica2 | works (user: 100%: training and story modes), NESiCA network connected | runs: attract mode / title screen | attract mode (2026-12-15) |  |  | not in the test |  |
| `kof-xiv` | The King of Fighters XIV | nesica2 | works (user: 100%), NESiCA network connected | runs: attract mode / title screen | attract mode (2026-12-15) |  |  | not in the test |  |
| `snk-heroines` | SNK Heroines Tag Team Frenzy | nesica2 | works (user: 100%), NESiCA network connected | runs: attract mode / title screen | attract mode (2026-12-15) |  |  | not in the test |  |
| `samurai-shodown-130` | Samurai Shodown (1.30.00) | nesica2 | works (user: 100%), NESYS offline; a red banner ただいまネットワークを使ったプレイができません。 (network play unavailable) stays on screen: the game's own offline notice | not tested | not tested yet |  |  | not in the test |  |
| `samurai-shodown-180` | Samurai Shodown (1.80.00) | nesica2 | works (user: 100%), NESYS offline; a red banner ただいまネットワークを使ったプレイができません。 (network play unavailable) stays on screen: the game's own offline notice | runs: attract mode / title screen | attract mode (2026-12-15) |  |  | not in the test |  |
| `fighting-ex-layer` | Fighting EX Layer | nesica2 | in game (user: card accepted, game starts), NESiCA network connected; card saved (user: name shown, no freeze after a match) | runs: attract mode / title screen | attract mode (2026-12-15) |  |  | not in the test |  |
| `theatrhythm-final-fantasy-all-star-carnival` | Theatrhythm Final Fantasy All-Star Carnival | nesica2 | works (user: 100%), NESiCA cards (loader's card server, progress saved), touch screen (mouse, red pointer); right lever on I/J/K/L; no matching with other cabinets | runs: attract mode / title screen | attract mode (2026-12-15) |  |  | not in the test |  |
| `tetote-x-connect` | Tetote X Connect | nesica2 | works (user: 100%), NESiCA cards (loader's title server, progress saved), touch screen (mouse, touchpad multi-touch); no camera (pose phases play without it) | runs: attract mode / title screen | attract mode (2026-12-15) |  |  | not in the test |  |
| `3d-cosplay-mahjong` | 3D Cosplay Mahjong | typex | in game (mahjong hand) | runs: attract mode / title screen | attract mode (2026-12-15) |  | lamps (JVS) | not in the test |  |
| `battle-fantasia` | Battle Fantasia | typex | works (user: 100%) | runs: attract mode / title screen | attract mode (2026-12-16) |  | lamps (JVS) | not in the test |  |
| `cyber-diver` | Cyber Diver | typex | works (user: 100%) | runs: attract mode / title screen | attract mode (2026-12-16) |  | lamps (JVS) | not in the test |  |
| `half-life-2-survivor` | Half-Life 2: Survivor | typex | user 100% (2026-11-22, desktop): WASD, mouse aim, fire; headless: NESYS card registration, returning card, matches, test menu | runs: attract mode (movies, demo play) | attract mode (2026-12-16) |  | lamps (JVS) | not in the test |  |
| `sonic-blast-heroes` | Sonic Blast Heroes | typex | works (user: 100%) | runs: attract mode / title screen | attract mode (2026-12-16) |  | lamps (JVS) | not in the test |  |
| `block-king-ball-shooter` | Block King Ball Shooter | typex | works (user: touch, coins, start, test menu; 4-player co-op as DemulShooter) | runs: attract mode / title screen | attract mode (2026-12-16) |  | lamps (dimmed), cannon RGB, credits | not in the test |  |
| `blazblue-calamity-trigger` | BlazBlue Calamity Trigger | typex | in fight (user) | runs: attract mode / title screen | attract mode (2026-12-16) |  | lamps (JVS) | not in the test |  |
| `blazblue-continuum-shift` | BlazBlue Continuum Shift | typex | works (user: 100%) | runs: attract mode / title screen | attract mode (2026-12-16) |  | lamps (JVS) | not in the test |  |
| `chase-hq-2` | Chase H.Q. 2 | typex | works (user: 100%, wheel/pedals, switches, Nancy videos); cabinet link across PCs | runs: attract mode / title screen | attract mode (2026-12-16) | cabinet link | lamps (JVS) | not in the test |  |
| `gigawing-generations` | GigaWing Generations | typex | works (user), Landscape/Bezel dump rotated by its ReShade | runs: attract mode / title screen | attract mode (2026-12-16) |  | lamps (JVS) | not in the test |  |
| `chaos-breaker-typex` | Chaos Breaker | typex | works (user: perfect) | runs: attract mode / title screen | attract mode (2026-12-16) |  | lamps (JVS) | not in the test |  |
| `gaia-attack-4` | Gaia Attack 4 | typex | works (user: 100%, 4 guns, coins, sound, videos) | runs: attract mode / title screen | attract mode (2026-12-16) |  | lamps, recoil, damage, life | not in the test |  |
| `gouketsuji-ichizoku-typex2` | Gouketsuji Ichizoku - Matsuri Senzo Kuyou | typex | works (user: 100%) | runs: attract mode / title screen | attract mode (2026-12-16) |  | lamps (JVS) | not in the test |  |
| `kof-98-um-typex` | The King of Fighters '98 Ultimate Match | typex | works (user: perfect) | runs: attract mode / title screen | attract mode (2026-12-16) |  | lamps (JVS) | not in the test |  |
| `kof-sky-stage` | The King of Fighters Sky Stage | typex | works (user), rotated by the dump's ReShade | runs: attract mode / title screen | attract mode (2026-12-16) |  | lamps (JVS) | not in the test |  |
| `haunted-museum` | Haunted Museum | typex | works (user: 100%, guns, service/test, sound) | runs: attract mode / title screen | attract mode (2026-12-16) |  | lamps, recoil, damage, life | not in the test |  |
| `gundam-spirits-of-zeon` | Mobile Suit Gundam: Spirits of Zeon | typex | works (user: guns, inputs, coins; intro video fixed with `WAL_D3D9_POW2`) | runs: attract mode / title screen | attract mode (2026-12-16) |  | lamps, recoil, gun motors, damage, ammo, life | not in the test |  |
| `gundam-spirits-of-zeon-2p` | Mobile Suit Gundam: Spirits of Zeon (2 players) | typex | works (user: perfect, in gamescope, guns) | runs: attract mode / title screen | attract mode (2026-12-16) |  | lamps, recoil, gun motors, damage, ammo, life | not in the test |  |
| `haunted-museum-2` | Haunted Museum II | typex | works (user: guns, inputs, sound, video) | runs: attract mode / title screen | attract mode (2026-12-16) |  | lamps, recoil | not in the test |  |
| `k-on-after-school-rhythm-selection` | K-On! After School Rhythm Selection | typex | works (headless tests: boot, card purchase, 3 virtual cards scanned, song select, rhythm game) | runs: attract mode / title screen | attract mode (2026-12-16) |  | lamps (JVS) | not in the test |  |
| `king-of-fighters-maximum-impact-regulation-a` | King of Fighters Maximum Impact Regulation A | typex | works (user: 100%), intro movie | runs: attract mode after a long intro (about 2.5 min) | attract mode (2026-12-16) |  | lamps (JVS) | not in the test |  |
| `king-of-fighters-xii` | The King of Fighters XII | typex | in game, intro video | runs: attract mode / title screen | attract mode (2026-12-16) |  | lamps (JVS) | not in the test |  |
| `elevator-action-death-parade` | Elevator Action Death Parade | typex | works (user: 100%, perfect), 2 guns, attraction doors and bezel, crosshairs option | runs: attract mode / title screen | attract mode (2026-12-16) |  | lamps, recoil, damage, life, ammo | not in the test |  |
| `king-of-fighters-xiii` | The King of Fighters XIII | typex | works (user: 100%) | runs: attract mode / title screen | attract mode (2026-12-16) |  | lamps (JVS) | not in the test |  |
| `kof-xiii-climax-typex2` | The King of Fighters XIII Climax (Type X2) | typex | works (user: 100%) | runs: attract mode / title screen | attract mode (2026-12-16) |  | lamps (JVS) | not in the test |  |
| `music-gungun-2` | Music GunGun! 2 | typex | works (user: perfect), attract movie, sound, 2 guns | runs: attract mode / title screen | attract mode (2026-12-16) |  | lamps | not in the test |  |
| `raiden-3-typex` | Raiden III | typex | works (user); intro movie black (as NESiCA) | runs: attract mode / title screen | attract mode (2026-12-16) |  | lamps (JVS) | not in the test |  |
| `raiden-4-typex` | Raiden IV | typex | works (user) | runs: attract mode / title screen | attract mode (2026-12-16) |  | lamps (JVS) | not in the test |  |
| `shikigami-no-shiro-3` | Shikigami no Shiro III | typex | works (user), Landscape/Bezel dump rotated by its ReShade | runs: attract mode / title screen | attract mode (2026-12-16) |  | lamps (JVS) | not in the test |  |
| `samurai-spirits-sen` | Samurai Spirits Sen | typex | works (user: 100%) | runs: attract mode / title screen | attract mode (2026-12-16) |  | lamps (JVS) | not in the test |  |
| `senko-no-ronde-duo-typex2` | Senko no Ronde DUO: Dis-United Order | typex | works (user: perfect) | runs: attract mode / title screen | attract mode (2026-12-16) |  | lamps (JVS) | not in the test |  |
| `spica-adventure` | Spica Adventure | typex | works (user: 100%) | runs: attract mode / title screen | attract mode, demo play (two reruns, 120 s and 240 s; the earlier NOW LOADING stop not reproduced) (2026-12-16) |  | lamps (JVS) | not in the test |  |
| `new-super-mario-bros-wii-coin-world` | New Super Mario Bros. Wii Coin World | typex | works (user: 100%), 4 satellites, medals, hoppers, satellite test menu | runs: attract mode / title screen | attract mode in two reruns (the main run's exit at 45 s did not come back) (2026-12-16) |  | lamps (JVS) | not in the test |  |
| `taisen-hot-gimmick-5` | Taisen Hot Gimmick 5: Mirai Eigou | typex | works (user: 100%) | runs: attract mode / title screen | attract mode (2026-12-16) |  | lamps (JVS) | not in the test |  |
| `usagi-online` | Usagi - Yasei no Toupai Online | typex | works (user: 100%), offline mode, no cards (Taito G-Net cards: TODO), touch = mouse or gun with a pointer dot | runs: attract mode / title screen | attract mode (2026-12-16) |  | lamps (JVS) | not in the test |  |
| `wontertainment-music-channel` | Won!Tertainment Music Channel | typex | works (user: 100%), touch = mouse or gun with a pointer dot, virtual cards on an overlay | runs: attract mode / title screen | attract mode (2026-12-16) |  | lamps (JVS) | not in the test |  |
| `tetris-the-grand-master-3` | Tetris The Grand Master 3 Terror-Instinct | typex | works (user: perfect) | runs: attract mode / title screen | attract mode (2026-12-16) |  | lamps (JVS) | not in the test |  |
| `street-fighter-iv` | Street Fighter IV | typex | works (user: perfect), intro video plays | runs: attract mode / title screen | attract mode (2026-12-16) |  | lamps (JVS) | not in the test |  |
| `super-street-fighter-iv-ae` | Super Street Fighter IV Arcade Edition (export, standalone) | typex | works (user: 100%), intro video plays | runs: attract mode / title screen | attract mode (2026-12-16) |  | lamps (JVS) | not in the test |  |
| `super-street-fighter-iv-ae-cabinet` | Super Street Fighter IV Arcade Edition | typex | works (user: 100%) | runs: attract mode / title screen | attract mode (2026-12-16) |  | lamps (JVS) | not in the test |  |
| `super-street-fighter-iv-ae-2012` | Super Street Fighter IV Arcade Edition Ver. 2012 | typex | works (user: 100%) | runs: attract mode / title screen | attract mode (2026-12-16) |  | lamps (JVS) | not in the test |  |
| `valve-limit-r` | Valve Limit R | typex | works (user), wheel, pedals, races start at once; TODO: option to hide the passenger girl's cut-ins; cabinet link across PCs | runs: attract mode / title screen | attract mode (2026-12-16) | cabinet link | lamps (JVS) | not in the test |  |
| `d1gp-arcade` | D1GP Arcade | typex | works (user: wheel, pedals, buttons, test menu); TODO: force feedback check on a wheel, magnetic card reader (saves); cabinet link across PCs | runs: attract mode / title screen | attract mode (2026-12-16) | cabinet link | lamps (JVS) | not in the test |  |
| `wacky-races` | Wacky Races | typex | works (user: controls, start, view); cabinet link across PCs | runs: attract mode / title screen | attract mode (2026-12-16) | cabinet link | lamps (JVS) | not in the test |  |
| `battle-gear-4` | Battle Gear 4 | typex | works (user: 100%); cabinet link across PCs | runs: attract mode / title screen | attract mode (2026-12-16) | cabinet link | lamps (JVS) | not in the test |  |
| `battle-gear-4-tuned` | Battle Gear 4 Tuned | typex | works (user: wheel, pedals, buttons, intro, music, coins), test menu; cabinet link across PCs | runs: attract mode / title screen | attract mode (2026-12-16) | cabinet link | lamps (JVS) | not in the test |  |
| `battle-gear-4-tuned-pro` | Battle Gear 4 Tuned (professional) | typex | works (user: H shifter, clutch, coins in the I/O test); cabinet link across PCs | runs: attract mode / title screen | attract mode (2026-12-16) | cabinet link | lamps (JVS) | not in the test |  |
| `harikiri-professional-baseball` | Harikiri Professional Baseball | typex | works (user: 100%), offline mode, touch = mouse or gun with a pointer dot, free play (start) | runs: attract mode / title screen | attract mode (2026-12-16) |  | lamps (JVS) | not in the test |  |
| `fast-and-furious` | The Fast and the Furious | rawthrills | works (user: 100%) | runs: attract mode / title screen | attract mode (2026-12-15) |  |  | not in the test |  |
| `fast-and-furious-drift` | The Fast and the Furious Drift | rawthrills | works (user: 100%) | runs: attract mode / title screen | attract mode (2026-12-15) |  |  | not in the test |  |
| `fast-and-furious-supercars` | The Fast and the Furious SuperCars | rawthrills | works (user: 100%) | runs: attract mode / title screen | attract mode (2026-12-15) |  |  | not in the test |  |
| `fast-and-furious-super-bikes` | The Fast and the Furious Super Bikes | rawthrills | works (user: 100%) | runs: attract mode / title screen | attract mode (2026-12-15) |  |  | not in the test |  |
| `fast-and-furious-super-bikes-2` | The Fast and the Furious Super Bikes 2 | rawthrills | works (user: 100%) | runs: attract mode / title screen | attract mode (2026-12-15) |  |  | not in the test |  |
| `dirty-drivin` | Dirty Drivin' | rawthrills | works (user: 100%) | runs: attract mode / title screen | attract mode (2026-12-15) |  |  | not in the test |  |
| `frogger` | Frogger (2011 redemption) | rawthrills | works (user: 100%), two-player controls, service menu, volume | runs: attract mode / title screen | attract mode (2026-12-15) |  |  | not in the test |  |
| `cars` | Cars | rawthrills | in game (user: accel, TEST, calibration) | runs: attract mode / title screen | attract mode (2026-12-15) |  |  | not in the test |  |
| `nicktoons-nitro-racing` | Nicktoons Nitro Racing | rawthrills | works (user: 100%) | runs: attract mode / title screen | attract mode (2026-12-15) |  |  | not in the test |  |
| `batman` | Batman | rawthrills | works (user-confirmed gameplay and controls; FFB wheel test pending) | runs: attract mode / title screen | attract mode (2026-12-15) |  |  | not in the test |  |
| `injustice-arcade` | Injustice Arcade | rawthrills | works (user: 100%, virtual card readers) | runs: attract mode / title screen | attract mode (2026-12-15) |  |  | not in the test |  |
| `teenage-mutant-ninja-turtles` | Teenage Mutant Ninja Turtles | rawthrills | works (user: 100%), four-player controls, turtle chosen by each player (left / right on the character screen), Shredder's Hideout selectable from the start (WAL_TMNT_HIDEOUT_OPEN), test menu, variable-height jump, videos, unmodified game (dongle, RIO 2 board and game rules from the payload) | runs: attract mode / title screen | attract mode (2026-12-15) |  |  | not in the test |  |
| `super-alpine-racer` | Super Alpine Racer | rawthrills | in progress: boots, a race played from scripted inputs (swing, start) | runs: attract mode / title screen | attract mode (2026-12-15) |  |  | not in the test |  |
| `x-games-snowboarder` | X-Games Snowboarder | rawthrills | in progress: boots, a race played from scripted inputs | runs: attract mode / title screen | attract mode (2026-12-15) |  |  | not in the test |  |
| `winter-x-games-snocross` | Winter X Games SnoCross | rawthrills | works (user: 100%) | runs: attract mode / title screen | attract mode (2026-12-15) |  |  | not in the test |  |
| `h2o-overdrive` | H2O Overdrive | rawthrills | works (user: 100%) | runs: attract mode / title screen | attract mode (2026-12-15) |  |  | not in the test |  |
| `guitar-hero-arcade` | Guitar Hero Arcade EDITION | rawthrills | works (user: 100%) | runs: attract mode / title screen | attract mode (2026-12-15) |  |  | not in the test |  |
| `virtua-tennis-4` | Virtua Tennis 4 | ringedge | works (user: 100%), test menu | runs: attract mode / title screen | attract mode (2026-12-16) |  | lamps (JVS) | not in the test |  |
| `guilty-gear-xx-accent-core-plus-r` | Guilty Gear XX Accent Core Plus R | ringedge | works (user: 100%) | runs: attract mode / title screen | attract mode (2026-12-16) |  | lamps (JVS) | not in the test |  |
| `under-night-in-birth-exe-late` | Under Night In-Birth Exe:Late | ringedge | works (user: 100%), Aime offline banner removed; no Aime card play | runs: attract mode / title screen | attract mode (2026-12-16) |  | lamps (JVS) | not in the test |  |
| `under-night-in-birth-exe-late-st` | Under Night In-Birth Exe:Late[st] | ringedge | works (user: 100%), Aime offline banner removed; no Aime card play | runs: attract mode / title screen | attract mode (2026-12-16) |  | lamps (JVS) | not in the test |  |
| `under-night-in-birth-exe-late-cl-r` | Under Night In-Birth Exe:Late[cl-r] | apm3 | works (user: game fine, 2026-11-05); Aime cards + saves headless (2026-11-05); 1 player per cabinet; no network versus | runs: attract mode / title screen | attract mode (2026-12-15) |  |  | not in the test |  |
| `blade-strangers-apm3` | Blade Strangers (APM3) | apm3 | user 100% (2026-11-05), network banner removed, test menu, 1 player per cabinet, Aime cards + player data (ABAAS game server, user 100%) | runs: attract mode / title screen | attract mode (2026-12-15) |  |  | not in the test |  |
| `senxin-aleste` | Senxin Aleste | apm3 | user 100% (2026-11-06); headless: attract, coins, Aime cards (records, settings, rankings saved and reloaded), story play, test mode | runs: attract mode / title screen | attract mode (2026-12-15) |  |  | not in the test |  |
| `otoshu-dx` | Otoshu DX | apm3 | user 100% (2026-11-06), free play, touch dot; headless: touch screen (mouse / right stick), Aime cards (name entry, login, data reloaded), songs, test mode; 2026-11-28: lever + 3 buttons on the pad (shot while moving), rhythm sections judged (WM_TOUCH), rhythm lanes on X / Y-A / B | runs: attract mode / title screen | attract mode (2026-12-15) |  |  | not in the test |  |
| `kasiori` | Kasiori | apm3 | user 100% (2026-11-06), link reported available; headless: Aime cards, story play, test mode | runs: attract mode / title screen | attract mode (2026-12-15) |  |  | not in the test |  |
| `nosferatu-lilinor` | Nosferatu Lilinor | apm3 | user 100% (2026-11-06), no play sequence id; headless: Aime cards (name entry), play, test mode | runs: attract mode / title screen | attract mode (2026-12-15) |  |  | not in the test |  |
| `pengo-online` | Pengo! Online | apm3 | user 100% (2026-11-06): touch menus (red dot), Aime cards, play, test mode, no link banner | runs: attract mode / title screen | attract mode (2026-12-15) |  |  | not in the test |  |
| `puyo-puyo-e-sports` | Puyo Puyo e-Sports | apm3 | user 100% (2026-11-06), icon green; headless: Aime cards (terms, saved), play, test mode | runs: attract mode / title screen | attract mode (2026-12-15) |  |  | not in the test |  |
| `milkchan` | Milkchan | apm3 | user 100% (2026-11-06); headless: Aime cards, story, test mode | runs: attract mode / title screen | attract mode (2026-12-15) |  |  | not in the test |  |
| `koihime-enbu-ryorairai-v3` | Koihime Enbu RyoRaiRai Version 3 | apm3 | user 100% (2026-11-06); headless: Aime cards, modes, character select, test mode; no network versus | runs: attract mode / title screen | attract mode (2026-12-15) |  |  | not in the test |  |
| `goonya-fighter` | Goonya Fighter | apm3 | user 100% (2026-11-06); headless: Aime cards, play, test mode | runs: attract mode / title screen | attract mode (2026-12-15) |  |  | not in the test |  |
| `shanghai-iv-ryuumon-hiyaku` | Shanghai IV Ryuumon Hiyaku | apm3 | user 100% (2026-11-06); headless: Aime cards (player saved), play, test mode | runs: attract mode / title screen | attract mode (2026-12-15) |  |  | not in the test |  |
| `rolling-gunner` | Rolling Gunner | apm3 | user 100% (2026-11-06), full screen (-f); headless: Aime cards, tutorial, test mode | runs: attract mode / title screen | attract mode (2026-12-15) |  |  | not in the test |  |
| `cotton-rock-n-roll` | Cotton Rock 'n' Roll | apm3 | user 100% (2026-11-07); headless: Aime cards, story, play, game over saved (ranking), test mode | runs: attract mode / title screen | attract mode (2026-12-15) |  |  | not in the test |  |
| `dead-or-alive-6` | Dead or Alive 6 | apm3 | user 100% (2026-11-09); headless: Aime cards (player saved at game over, reloaded), solo and in-store versus against the CPU, test mode and back, network icon green; no network versus | runs: attract mode / title screen | attract mode (2026-12-15) |  |  | not in the test |  |
| `umihara-kawase-fresh` | Umihara Kawase Fresh! for AC | apm3 | user 100% (2026-11-08), jump on b1 (left Ctrl); headless: Aime cards (player loaded, rankings), Time Attack stage start, test mode | runs: attract mode / title screen | attract mode (2026-12-15) |  |  | not in the test |  |
| `tapping-skill-test` | Tapping Skill Test | apm3 | user ok (2026-11-08): touch (mouse / gun), pinch = mouse wheel on the word (b2 / b3); headless: Aime cards (player loaded), minigames, test mode | runs: attract mode / title screen | attract mode (2026-12-15) |  |  | not in the test |  |
| `virtua-fighter-3tb-online` | Virtua Fighter 3tb Online | apm3 | user 100% (2026-11-07), network icon green; headless: Aime cards (terms, user data, saved), team battle play, test mode and back | runs: attract mode / title screen | attract mode (2026-12-15) |  |  | not in the test |  |
| `virtua-fighter-esports` | Virtua Fighter eSports | apm3 | headless (2026-11-07): Aime cards (terms, new player saved), guest and Aime arcade play, test mode (`vf5fs\vfes.exe`) and back, network icon green; no network versus | runs: attract mode / title screen | attract mode (2026-12-15) |  |  | not in the test |  |
| `dengeki-bunko-fighting-climax-apm3` | Dengeki Bunko: Fighting Climax (APM3) | apm3 | user 100% (2026-11-06); headless: online, Aime cards, CPU fights | runs: attract mode / title screen | attract mode (2026-12-15) |  |  | not in the test |  |
| `guilty-gear-xrd-rev2-apm3` | Guilty Gear Xrd REV 2 (APM3) | apm3 | user 100% (2026-11-06): Aime cards, the player saved and reloaded, test menu, full screen | runs: attract mode / title screen | attract mode (2026-12-15) |  |  | not in the test |  |
| `guilty-gear-strive` | Guilty Gear -Strive- | apm3 | user 100% (2026-11-06): Aime cards, the player saved and reloaded, test menu, full screen; LOCAL plays alone against a still P2, no network versus | runs: attract mode / title screen | attract mode (2026-12-15) |  |  | not in the test |  |
| `blazblue-cross-tag-battle` | BlazBlue: Cross Tag Battle (APM3) | apm3 | user 100% (2026-11-07): Aime cards, points, practice rooms against the CPU (Lv.1), player saved and reloaded, test menu; no network versus | runs: attract mode / title screen | attract mode (2026-12-15) |  |  | not in the test |  |
| `koihime-enbu` | Koihime Enbu | ringedge | works (user: 100%) | runs: attract mode / title screen | attract mode (2026-12-16) |  | lamps (JVS) | not in the test |  |
| `blade-arcus-from-shining` | Blade Arcus from Shining (2.10.00) | ringedge | works (user: 100%), Aime offline banner removed; no Aime card play | runs: attract mode / title screen | attract mode (2026-12-16) |  | lamps (JVS) | not in the test |  |
| `blade-strangers` | Blade Strangers (1.02.00, 1.3.2) | ringedge | works (user: 100%) | runs: attract mode / title screen | attract mode (2026-12-16) |  | lamps (JVS) | not in the test |  |
| `caladrius-ac` | Caladrius AC | ringedge | works (user: 100%) | runs: attract mode / title screen | attract mode (2026-12-16) |  | lamps (JVS) | not in the test |  |
| `melty-blood-actress-again-current-code-re2` | Melty Blood Actress Again Current Code (RE2) | ringedge | works (user: 100%) | runs: attract mode / title screen | attract mode (2026-12-16) |  | lamps (JVS) | not in the test |  |
| `phantom-breaker-another-code` | Phantom Breaker: Another Code | ringedge | works (user: 100%) | runs: attract mode / title screen | attract mode (2026-12-16) |  | lamps (JVS) | not in the test |  |
| `ge-sen-love-plus-pengo` | Ge-Sen Love Plus Pengo! | ringedge | works (user: 100%) | runs: attract mode / title screen | attract mode (2026-12-16) |  | lamps (JVS) | not in the test |  |
| `transformers-human-alliance` | Transformers: Human Alliance | ringedge | works (user: 100%) | runs: attract mode / title screen | attract mode (2026-12-16) |  | lamps, recoil, gun motors, damage, life | not in the test |  |
| `guilty-gear-xrd-rev2` | Guilty Gear Xrd Rev 2 | ringedge | works (user: 100%) | runs: attract mode / title screen | attract mode (2026-12-16) |  | lamps (JVS) | not in the test |  |
| `guilty-gear-xrd-sign` | Guilty Gear Xrd -SIGN- | ringedge | works (user: 100%) | runs: attract mode / title screen | attract mode (2026-12-16) |  | lamps (JVS) | not in the test |  |
| `guilty-gear-xrd-revelator` | Guilty Gear Xrd -REVELATOR- | ringedge | works (user: 100%) | runs: attract mode / title screen | attract mode (2026-12-16) |  | lamps (JVS) | not in the test |  |
| `dengeki-bunko-fighting-climax` | Dengeki Bunko: Fighting Climax | ringedge | works (user: 100%) | runs: attract mode / title screen | attract mode (2026-12-16) |  | lamps (JVS) | not in the test |  |
| `dengeki-bunko-fighting-climax-ignition` | Dengeki Bunko: Fighting Climax Ignition | ringedge | works (user: 100%) | runs: attract mode / title screen | attract mode (2026-12-16) |  | lamps (JVS) | not in the test |  |
| `dead-or-alive-5-ultimate-arcade` | Dead or Alive 5 Ultimate Arcade | ringedge | works (user: 100%) | runs: attract mode / title screen | attract mode (2026-12-16) |  | lamps (JVS) | not in the test |  |
| `under-defeat-hd-plus` | Under Defeat HD+ | ringedge | works (user: 100%) | runs: attract mode / title screen | attract mode (2026-12-16) |  | lamps (JVS) | not in the test |  |
| `lets-go-island-3d` | Let's Go Island 3D: Lost on the Island of Tropics | ringedge | works (user: 100%) | runs: attract mode / title screen | attract mode (2026-12-16) |  | lamps, recoil, gun motors, air blowers | not in the test |  |
| `lets-go-island-ringwide` | Let's Go Island: Lost on the Island of Tropics (RingWide) | ringedge | works (user: 100%) | runs: attract mode / title screen | attract mode (2026-12-16) |  | lamps, recoil, gun motors, damage, life | not in the test |  |
| `sega-golden-gun` | SEGA Golden Gun | ringedge | works (user: 100%) | runs: attract mode / title screen | attract mode (2026-12-16) |  | lamps, recoil, damage, life, ammo | not in the test |  |
| `dream-raiders` | Dream Raiders | ringedge | works (user: 100%) | runs: attract mode / title screen | attract mode (2026-12-16) |  | lamps, gun motors, blower, damage, life | not in the test |  |
| `operation-ghost` | Operation G.H.O.S.T. | ringedge | works (user: 100%) | runs: attract mode (boot screens about 30 s) | attract mode (2026-12-16) |  | lamps, recoil | not in the test |  |
| `target-bravo-operation-ghost` | Target Bravo: Operation G.H.O.S.T. | ringedge | works (user: 100%) | runs: attract mode (boot screens about 30 s) | attract mode (2026-12-16) |  | lamps, recoil | not in the test |  |
| `medal-no-gunman` | Medal no Gunman | ringedge | works (user: mouse) | runs: attract mode / title screen | attract mode with the launcher's own image mount (squashfuse + fuse-overlayfs, files as the user's); the test's root overlay left the image's E2PROM.bin unwritable: ERROR 0010 (2026-12-16) |  | lamps (JVS), recoil, ammo | not in the test |  |
| `super-monkey-ball-ticket-blitz` | Super Monkey Ball Ticket Blitz | ringedge | works (user: 100%) | runs: attract mode / title screen | attract mode (2026-12-16) |  | lamps (JVS) | not in the test |  |
| `lets-go-safari` | Let's Go Safari | ringedge | works (user: 100%) | runs: attract mode / title screen | attract mode (2026-12-16) |  | lamps (JVS) | not in the test |  |
| `lady-luck` | Lady Luck | ringedge | works (user: 100%) | runs: attract mode / title screen | attract mode (2026-12-16) |  | lamps (JVS) | not in the test |  |
| `sonic-dash-extreme` | Sonic Dash Extreme | seganu | works (user: 100%); headless tests (2026-11-08): attract, coins, start, character select, play, tickets dispensed during play and at the end, back to attract, test menu and back; not user-verified | runs: attract mode / title screen | attract mode (2026-12-16) |  | lamps (JVS) | not in the test |  |
| `luigis-mansion-arcade` | Luigi's Mansion Arcade | seganu | user (2026-11-08): "game is working perfect" (aim, start, play); headless tests: attract, coins, service, free play from a blank backup; user (2026-11-23): stage 3 plays (its stage select door, locked in this build, opened by a game patch) | runs: attract mode / title screen | attract mode (2026-12-16) |  | lamps, recoil, gun motors | not in the test |  |
| `project-diva-arcade-future-tone` | Hatsune Miku Project DIVA Arcade Future Tone | seganu | user (2026-11-16): "game working 100%" (picture, sound, play); headless tests: startup checks, attract (3D PVs), touch, new Aime card registration, a song played to its result (level up saved), next stage | runs: attract mode / title screen | title screen (touch prompt, free play) after the extended data install (240 s run) (2026-12-16) |  | lamps (JVS) | not in the test |  |
| `mario-and-sonic-at-rio-2016-olympic-games` | Mario & Sonic at the Rio 2016 Olympic Games | alls | works (user); headless tests (2026-11-08): power-on test, attract, coins, mode / character / event select, 100m race to the result, test menu input test; user (2026-11-08): Aime name registration, two card sessions, the save kept | runs: attract mode / title screen | attract mode (2026-12-16) |  | lamps (IO4) | not in the test |  |
| `initial-d-arcade-stage-zero` | Initial D ARCADE STAGE Zero | alls | user 100% (2026-11-10), English option user OK; headless tests: attract, guest story race, new Aime player (registration, team, car, race, saved), returning player loaded, test menu network test | runs: attract mode / title screen | attract mode (2026-12-16) |  | lamps (IO4) | not in the test |  |
| `initial-d-arcade-stage-zero-ver-2` | Initial D ARCADE STAGE Zero Ver.2 | alls | user 100% (2026-11-10), English; headless tests: guest race, new Aime player saved, returning player loaded | runs: attract mode / title screen | attract mode (2026-12-16) |  | lamps (IO4) | not in the test |  |
| `chunithm-star` | CHUNITHM STAR | alls | user (2026-11-09): "working 100%" (Aime login, play, audio, touchpad slider); headless tests: power-on test, card registration, name entry, tutorial | runs: attract mode / title screen | attract mode (240 s run) (2026-12-16) |  | lamps (IO4) | not in the test |  |
| `chunithm-star-plus` | CHUNITHM STAR PLUS | alls | user (2026-11-09): "working 100%"; headless tests: card login, registration, name entry | runs: title screen (free play) after a ~90 s delivery server check (240 s run) | attract mode (240 s run) (2026-12-16) |  | lamps (IO4) | not in the test |  |
| `chunithm-plus` | CHUNITHM PLUS | alls | headless tests (2026-11-09): attract, card login, tutorial with the slider, billing over TLS 1.0 | runs: attract mode / title screen | attract mode (2026-12-16) |  | lamps (IO4) | not in the test |  |
| `chunithm` | CHUNITHM | alls | user (2026-11-12): "game works fine" (Aime card created); headless tests: attract, free play, card login, registration, tutorial with the slider | runs: attract mode / title screen | attract mode (2026-12-16) |  | lamps (IO4) | not in the test |  |
| `chunithm-air` | CHUNITHM AIR | alls | headless tests (2026-11-12): attract, free play, card login, registration, tutorial with the slider | runs: attract mode / title screen | attract mode (2026-12-15) |  | lamps (IO4) | not in the test |  |
| `chunithm-air-plus` | CHUNITHM AIR PLUS | alls | headless tests (2026-11-12): attract, free play, card login, registration, trial play, name entry, tutorial | runs: attract mode / title screen | attract mode (2026-12-15) |  | lamps (IO4) | not in the test |  |
| `chunithm-amazon` | CHUNITHM AMAZON | alls | headless tests (2026-11-12): attract, free play, card login, registration, tutorial with the slider | runs: attract mode / title screen | attract mode (240 s run) (2026-12-16) |  | lamps (IO4) | not in the test |  |
| `chunithm-amazon-plus` | CHUNITHM AMAZON PLUS | alls | headless tests (2026-11-12): attract, free play, card login, registration, tutorial with the slider | runs: attract mode / title screen | attract mode (240 s run) (2026-12-16) |  | lamps (IO4) | not in the test |  |
| `chunithm-crystal` | CHUNITHM CRYSTAL | alls | headless tests (2026-11-12): attract, free play, card login, registration, tutorial with the slider | runs: attract mode / title screen | attract mode (240 s run) (2026-12-16) |  | lamps (IO4) | not in the test |  |
| `chunithm-crystal-plus` | CHUNITHM CRYSTAL PLUS | alls | headless tests (2026-11-12): attract, free play, card login, registration, trial play, name entry, tutorial; with SEGAguide's unpacked executables (the dump's are protected) | runs: attract mode / title screen | attract mode (240 s run) (2026-12-16) |  | lamps (IO4) | not in the test |  |
| `chunithm-paradise-lost` | CHUNITHM PARADISE LOST | alls | headless tests (2026-11-10): title server, card login, tutorial with the slider; with SEGAguide's unpacked executables (the dump's are protected) | runs: attract mode (boot about 2.5 min) | attract mode (240 s run) (2026-12-16) |  | lamps (IO4) | not in the test |  |
| `crossbeats-rev-sunrise` | crossbeats REV. SUNRiSE | alls | user (2026-11-12): "the game seem to work perfectly" (mouse touch, red dot, Aime login with PIN, profile load); headless tests: boot, ALL.Net, game server tables, coins, touch, card sign-up | runs: attract mode / title screen | attract mode (after the C:\Mount fix d82e301) (2026-12-16) |  | lamps (IO4) | not in the test |  |
| `wonderland-wars` | Wonderland Wars | alls | user (2026-11-13, desktop): boots, touchpad pen OK, guest play; headless: power-on and network tests, shader cache | runs: attract mode (offline; first boot builds shaders about 5 min) | attract mode (240 s run) (2026-12-16) |  | lamps (IO4) | not in the test |  |
| `chunithm-superstar` | CHUNITHM SUPERSTAR | alls | not running (2026-11-09): protected executables, amdaemon dies under Wine (direct system calls) | not tested | not tested yet |  | lamps (IO4) | not in the test |  |
| `chunithm-new` | CHUNITHM NEW!! | alls | user (2026-11-16, desktop): "game working 100%" (mouse with red dot, menus, Aime card); headless: power-on from a fresh backup, card login, new player, tutorial with the slider; with SEGAguide's unpacked 2.02 executables (the dump's are protected) | runs: attract mode (first boot about 2 min: shader compiling) | attract mode (2026-12-15) |  | lamps (IO4) | not in the test |  |
| `ongeki` | O.N.G.E.K.I. | alls | works (user: 100%); headless tests (2026-11-15): power-on test, attract, new Aime player (registration, name entry, news, story chapter 0) | runs: attract mode / title screen | title screen (rerun without WAL_BEZEL: the bezel's gamescope capture is black, the game draws) (2026-12-16) |  | lamps (IO4) | not in the test |  |
| `ongeki-plus` | O.N.G.E.K.I. PLUS | alls | headless tests (2026-11-15): power-on, new Aime player, story, tutorial song (55-60 FPS) | runs: attract mode / title screen | title screen (rerun without WAL_BEZEL: the bezel's gamescope capture is black, the game draws) (2026-12-16) |  | lamps (IO4) | not in the test |  |
| `ongeki-summer` | O.N.G.E.K.I. SUMMER | alls | headless tests (2026-11-15): power-on, new Aime player, story, tutorial song (57-60 FPS) | runs: attract mode / title screen | title screen (rerun without WAL_BEZEL: the bezel's gamescope capture is black, the game draws) (2026-12-16) |  | lamps (IO4) | not in the test |  |
| `ongeki-bright-memory` | O.N.G.E.K.I. bright MEMORY | alls | headless tests (2026-11-16, dump 1.45): boot, title server (data 1.45.00, options A001-A028), new Aime player (name entry, login bonus, story, tutorial song) to the save | runs: attract mode / title screen | runs: attract mode after a 200-260 s boot (2026-12-16; the black headless capture is the WAL_BEZEL window in gamescope) |  | lamps (IO4) | not in the test |  |
| `ongeki-re-fresh-152` | O.N.G.E.K.I. Re:Fresh 1.52 | alls | headless tests (2026-11-15): boot, title server (data 1.50.00, plain requests), new Aime player to the save | runs: attract mode / title screen | attract mode after a ~270 s boot (rerun without WAL_BEZEL: the bezel's gamescope capture is black, the game draws) (2026-12-16) |  | lamps (IO4) | not in the test |  |
| `kemono-friends-3-planet-tours` | Kemono Friends 3 Planet Tours | alls | user (2026-11-16, desktop): "game 100% working"; headless: self test, attract, new Aime player (name, tutorial, card printed, saved), returning player, card scene, battle | runs: attract mode / title screen | runs: attract mode (2026-12-16; the black headless capture is the WAL_BEZEL window in gamescope) |  | lamps (IO4) | not in the test |  |
| `teratoma` | Teratoma: The Last Rebellion | ringedge | works (user: 100%) | runs: attract mode / title screen | attract mode (2026-12-16) |  | lamps (JVS) | not in the test |  |
| `chaos-code-ringwide` | Chaos Code (RingWide) | ringedge | works (user: 100%) | runs: attract mode / title screen | attract mode (2026-12-16) |  | lamps (JVS) | not in the test |  |
| `ko-drive` | K.O. Drive | ringedge | works (user: 100%); cabinet link across PCs | runs: attract mode (drive board init about 1 min) | attract mode (2026-12-16) | cabinet link | lamps (JVS), drive board | not in the test |  |
| `sega-racing-classic` | SEGA Racing Classic | ringedge | works (user: 100%); cabinet link across PCs | runs: attract mode / title screen | attract mode (2026-12-16) | cabinet link | lamps (JVS), drive board | not in the test |  |
| `sonic-sega-all-stars-racing` | Sonic & Sega All-Stars Racing | ringedge | works (user: 100%); cabinet link across PCs | runs: attract mode / title screen | attract mode (2026-12-16) | cabinet link | lamps (JVS), drive board | not in the test |  |
| `melty-blood-actress-again-current-code-ringwide` | Melty Blood Actress Again Current Code (RingWide) | ringedge | works (user: 100%), 4:3 | runs: attract mode / title screen | attract mode (2026-12-16) |  | lamps (JVS) | not in the test |  |
| `initial-d-arcade-stage-6` | Initial D Arcade Stage 6 AA | ringedge | works (user: full screen, inputs, cards, offline); force feedback not felt on a wheel | runs: steering calibration screen (don't touch the wheel) | attract mode (2026-12-16) |  | lamps (JVS), drive board | not in the test |  |
| `initial-d-arcade-stage-7` | Initial D Arcade Stage 7 AAX | ringedge | works (full screen, cards, offline) | runs: attract mode / title screen | attract mode (2026-12-16) |  | lamps (JVS), drive board | not in the test |  |
| `initial-d-arcade-stage-8` | Initial D Arcade Stage 8 Infinity | ringedge | works (full screen, cards, offline) | runs: attract mode / title screen | attract mode (2026-12-16) |  | lamps (JVS), drive board | not in the test |  |
| `pleasant-goat-and-big-big-wolf-happy-happy-playground` | Pleasant Goat and Big Big Wolf Happy Happy Playground | ringedge | title, attract and coins verified; gameplay, sound, payout not verified | runs: attract mode / title screen | attract mode (2026-12-16) |  | lamps (JVS) | not in the test |  |
| `puyo-puyo-quest-arcade` | Puyo Puyo!! Quest Arcade | ringedge | user 100% (2026-11-13, desktop); headless: coins, login, map | runs: attract mode / title screen | attract mode (2026-12-16) |  | lamps (JVS) | not in the test |  |
| `transformers-shadows-rising` | Transformers: Shadows Rising | segashell | works (user: 100%), test menu (user) | runs: attract mode (loads ~2 min) | attract mode (GPU memory watchdog raised to 12 GB) (2026-12-16) |  | lamps, recoil, damage | not in the test |  |
| `revolt` | Re-Volt (Tsunami cabinet) | tsunami | works (user: 100%): the cabinet's shell `Tsunami\TVTSHELL.EXE` (dump `games/arcadepc/revolt`), its console then `ReVolt.exe -coinop`; coin then the gas pedal starts a race; wheel, pedals and cabinet buttons through the TsuInput object (GetJoyInfo) | runs: menus and races | attract mode (2026-12-15) |  |  | not in the test |  |
| `storm-racer-g` | Storm Racer G | wahlap | works (user: 100%) | runs: attract mode / title screen | attract mode (2026-12-16) | cabinet link | lamps, PWM lights | not in the test |  |
| `storm-rider` | Storm Rider | wahlap | works (user: 100%) | runs: attract mode / title screen | attract mode (2026-12-16) | cabinet link | lamps, PWM lights | not in the test |  |
| `ford-racing-full-blown` | Ford Racing Full Blown | europar | works (user: 100%); cabinet link across PCs | runs: attract mode / title screen | attract mode (2026-12-15) | cabinet link |  | not in the test |  |
| `sega-rally-3` | SEGA Rally 3 | europar | works (user: 100%); cabinet link across PCs | runs: attract mode / title screen | attract mode (2026-12-15) | cabinet link |  | not in the test |  |
| `showdown` | Showdown | segashell | works (user: 100%); cabinet link across PCs | runs: attract mode / title screen | attract mode (2026-12-15) | cabinet link |  | not in the test |  |
| `grid` | GRID | europar | works (user: 100%); cabinet link across PCs | runs: attract mode / title screen | attract mode (2026-12-15) | cabinet link |  | not in the test |  |
| `daytona-championship-usa` | Daytona Championship USA | europar | works (user: 100%); the manual gearbox not engaged (the race in automatic); cabinet link across PCs | runs: attract mode / title screen | attract mode (GPU memory watchdog raised to 12 GB) (2026-12-16) | cabinet link |  | not in the test |  |
| `daytona-championship-usa-new-season-edition` | Daytona Championship USA New Season Edition | europar | works (user: 100%); the manual gearbox not engaged (the race in automatic); cabinet link across PCs | runs: attract mode / title screen | attract mode (GPU memory watchdog raised to 12 GB) (2026-12-16) | cabinet link |  | not in the test |  |
| `men-in-black` | Men In Black | europar | works (headless test: attract, coins and free play, both players, guns aimed and shooting; user played on the desktop) | runs: attract mode / title screen | attract mode (2026-12-15) |  | recoil | not in the test |  |
| `mission-impossible-arcade` | Mission: Impossible Arcade | europar | works (user: 100%; headless test: attract, coins and free play, both players, guns aimed, both triggers shooting in a mission, mission 3 and a later stage chosen) | runs: attract mode / title screen | attract mode (2026-12-15) |  | recoil | not in the test |  |
| `drone-racing-genesis` | Drone Racing Genesis | europar | works (headless test: attract, free play, a quick race with stick, throttle, boost and view, the test mode's menus and I/O test) | not tested | not tested yet |  |  | not in the test |  |
| `nobiteke-byon-byon` | Nobiteke! Byon Byon Daisakusen | konami | works (user: 100%) | not tested | not tested yet |  |  | not in the test |  |
| `gashaaaan` | Gashaaaan | konami | works (user: 100%; headless test) | runs: attract mode / title screen | attract mode (2026-12-15) |  | lamps (not seen) | not in the test |  |
| `gashaaaan-refill` | Gashaaaan Refill! | konami | works (user: 100%) | runs: attract mode / title screen | attract mode (2026-12-15) |  |  | not in the test |  |
| `otomedius` | Otomedius | konami | works (user: 100%) | runs: attract mode / title screen | attract mode (2026-12-15) |  | lamps (not seen) | not in the test |  |
| `winning-eleven-2008` | Winning Eleven 2008 | konami | works (user: 100%), e-Amusement cards (loader's server) | runs: attract mode / title screen | attract mode, online (rerun on input port 33703: the built-in e-Amusement server's fixed port 33701 clashed with the test's) (2026-12-15) |  | lamps (not seen) | not in the test |  |
| `gti-club-supermini-festa` | GTI Club: Supermini Festa! | konami | works (user: 100%) | runs: attract mode / title screen | attract mode (2026-12-15) | cabinet link | lamps, brightness (not seen) | not in the test |  |
| `winning-eleven-2012` | Winning Eleven 2012 | konami | works (user: 100%); e-Amusement cards (login, new player, match; save at a game's end not verified yet) | runs: attract mode / title screen | attract mode, online (rerun on input port 33703) (2026-12-15) |  |  | not in the test |  |
| `bishi-bashi-channel` | Bishi Bashi Channel | konami | works (user: 100%; headless: attract, a 1P game) | runs: attract mode / title screen | attract mode (2026-12-15) |  | start lamps | not in the test |  |
| `the-bishi-bashi` | The Bishi Bashi | konami | works (user: 100%; the 2010 build `BISHIBASHI.exe`: headless, attract, coin, name, character and mode select) | runs: attract mode / title screen | attract mode (2026-12-15) |  |  | not in the test |  |
| `bishi-bashi-champ-online` | Bishi Bashi Champ Online | konami | works (headless: attract, coins, start, a game against the computer), 3 players | runs: attract mode / title screen | attract mode (2026-12-15) |  | lamps | not in the test |  |
| `horse-riders-2` | Horse Riders 2 | konami | works (headless: boot checks, the shop's center station started hidden and linked, coins, free play, mode select, in-shop battle race entry and training, test menu; play: ACTION, then in-shop battle (single play / national need e-Amusement or horse cards on the camera readers, not emulated)); touch screen = mouse, gun or pad pointer; Japanese text; e-Amusement off | runs: attract mode / title screen | attract mode (2026-12-15) |  |  | not in the test |  |
| `mocap-sports` | Mocap Sports | konami | headless (2026-12-06): boot to attract, coins, free play, test menu, menus, baseball and tennis (serve and return); 2 motion controllers (stick, buttons, swings) | runs: attract mode / title screen | attract mode (2026-12-15) |  |  | not in the test |  |
| `dance-dance-revolution-2013` | Dance Dance Revolution 2013 | konami | works (user: 100%), e-Amusement cards (loader's server) | runs: attract mode / title screen | attract mode, online (rerun on input port 33703: the built-in e-Amusement server's fixed port 33701 clashed with the test's) (2026-12-15) |  |  | not in the test |  |
| `yugioh-duel-terminal-6` | Yu-Gi-Oh! 5D's Duel Terminal 6 | konami | works (user: 100%) | runs: attract mode / title screen | attract mode (2026-12-15) |  |  | not in the test |  |
| `hello-popn-music` | Hello! Pop'n Music | konami | works (user: 100%), e-Amusement cards for both players (loader's server) | runs: attract mode / title screen | attract mode, online (rerun on input port 33703: the built-in e-Amusement server's fixed port 33701 clashed with the test's) (2026-12-15) |  |  | not in the test |  |
| `metal-gear-arcade` | Metal Gear Arcade | konami | works (user: 100%), gun, e-Amusement cards (loader's server), test menu | runs: attract mode / title screen | attract mode (boot crash fixed in 615e782) (2026-12-15) |  |  | not in the test |  |
| `steel-chronicle-victroopers` | Steel Chronicle Victroopers | konami | works (user: 100%), two flight sticks, touch screen (mouse or gun), e-Amusement cards (loader's server) | runs: attract mode / title screen | attract mode, online (rerun on input port 33703: the built-in e-Amusement server's fixed port 33701 clashed with the test's) (2026-12-15) |  |  | not in the test |  |
| `monster-retsuden-oreca-battle` | Monster Retsuden Oreca Battle | konami | headless (2026-12-23): boot online, free play, battles, cards printed; card binder (card, F4): printed cards and a new card of any monster | runs: attract mode / title screen |  |  |  | not in the test |  |
| `otoca-d-or` | Otoca D'or | konami | headless (2026-12-24): boot online, free play, doll cards scanned, rhythm battles, dress-up, cards printed; players, dolls and cards kept by the loader's server; card binder (card, F4): printed cards and a fresh card of each doll | not in the test |  |  |  | not in the test |  |
| `silent-scope-bone-eater-native` | Silent Scope: Bone Eater | konami | works (user OK; story and Score Attack), gun or mouse, scope held, any screen size; e-Amusement card | not in the test |  |  |  | not in the test |  |
| `silent-scope-bone-eater` | Silent Scope: Bone Eater (Widescreen Edition) | konami | works (user: 100%), gun or mouse, scope tap / hold | runs: attract mode / title screen | attract mode (2026-12-15) |  |  | not in the test |  |
| `road-fighters-3d` | Road Fighters 3D | konami | works (headless tests: attract, race, test menu) | runs: attract mode / title screen | attract mode (2026-12-15) |  |  | not in the test |  |
| `contra-evolution` | Contra: Evolution | konami | works (user: 100%) | runs: attract mode / title screen | attract mode (2026-12-15) |  |  | not in the test |  |
| `wartran-troopers` | Wartran Troopers | konami | works (user: 100%) | runs: attract mode / title screen | attract mode (2026-12-15) |  | lamps, recoil, damage, life, ammo | not in the test |  |
| `lethal-enforcers-3` | Lethal Enforcers 3 | konami | works (user: 100%), 1 gun, player 1's screen (rival's screen option), test menu | runs: attract mode / title screen | attract mode (2026-12-15) |  | lamps, recoil, damage, life, ammo | not in the test |  |
| `lethal-enforcers-3-2p` | Lethal Enforcers 3 (2 players) | konami | works (user: 100%), 2 guns, 2 screens side by side, test menu | runs: attract mode / title screen | attract mode (2026-12-15) |  | lamps, recoil, damage, life, ammo | not in the test |  |
| `coopers-9` | Cooper's 9 | konami | works (user: 100%), 2 guns, test menu | runs: attract mode / title screen | attract mode (2026-12-15) |  | lamps, recoil, damage, life, ammo | not in the test |  |
| `rainbow-bombergirl` | Rainbow Bomber Girl | konami | works (user: 100%) | runs: attract mode / title screen | attract mode (2026-12-15) |  |  | not in the test |  |
| `castlevania-the-arcade` | Castlevania: The Arcade | konami | works (user: 100%), Little Witch unlocked; attract movie black | runs: attract mode / title screen | attract mode (2026-12-15) |  | lamps, damage, life, ammo | not in the test |  |
| `silent-hill-the-arcade` | Silent Hill: The Arcade | konami | works (user: 100%) | runs: attract mode / title screen | attract mode (2026-12-15) |  | lamps, recoil | not in the test |  |
| `action-deka` | Action Deka | konami | works (user: 100%) | runs: attract mode / title screen | attract mode (2026-12-15) |  | lamps, hand controllers' RGB LEDs and vibration | not in the test |  |
| `hyper-sports-2011-remake` | Hyper Sports 2011 Remake | konami | works (user: 100%) | runs: attract mode / title screen | attract mode (2026-12-15) |  |  | not in the test |  |
| `thrill-drive-4` | Thrill Drive 4: Crazy Streets | konami | works (user: 100%) | runs: attract mode / title screen | attract mode (2026-12-15) |  |  | not in the test |  |
| `chase-chase-jokers` | Chase Chase Jokers | konami | works (user: 100%) | runs: attract mode / title screen | attract mode (2026-12-15) |  |  | not in the test |  |
| `galaxy-rangers` | Galaxy Rangers | arcadepc | works (headless tests: coins, start, level select, aim and shots, settings menu), 4 guns | runs: attract mode / title screen | attract mode (2026-12-15) |  | recoil, damage, life | not in the test |  |
| `quick-shot-arcade` | Quick Shot Arcade | arcadepc | user 100% (2026-10-26: display, crosshair, logo, bezel), 1 gun | not tested | not tested yet |  | lamps, recoil, ammo, prize doors, tickets | not in the test |  |
| `top-gun-arcade` | Top Gun Arcade | arcadepc | user 100% (2026-10-26: display, crosshair, settings menu, bezel), 1 gun | runs: attract mode / title screen | attract mode (2026-12-15) |  | lamps, recoil, prize doors, tickets | not in the test |  |
| `happy-water-sprite-2` | Happy Water Sprite II | arcadepc | user 100% (2026-10-26), 2 water guns | runs: attract mode / title screen | attract mode (2026-12-15) |  | lamps, water guns, big guns, pump, tickets | not in the test |  |
| `mech-tornado` | Mech Tornado | arcadepc | user 100% (2026-10-26: laser mode, 4 players), 4 guns | runs: attract mode / title screen | attract mode (2026-12-15) |  | lamps, water guns, motors, shaker, pump | not in the test |  |
| `fire-hero` | Fire Hero | arcadepc | user 100% (2026-10-26), 2 water cannons | runs: attract mode / title screen | attract mode (2026-12-15) |  | lamps, water guns, gun motors, chair shaker, pump | not in the test |  |
| `zombie-crisis` | Zombie Crisis | arcadepc | user 100% (2026-10-26), 2 guns | runs: attract mode / title screen | attract mode (2026-12-15) |  | lamps, recoil | not in the test |  |
| `bullseye-crack-shot` | Bullseye Crack Shot | arcadepc | user 100%, 1 gun | runs: attract mode / title screen | attract mode (2026-12-15) |  |  | not in the test |  |
| `hot-shots-fire-rescue` | Hot Shots Fire Rescue | arcadepc | user 100% (2026-10-26), 4 water cannons | runs: attract mode / title screen | attract mode (2026-12-15) |  | lamps, water guns, seat and gun motors, mist, damage, credits | not in the test |  |
| `frenzy-express` | Frenzy Express | arcadepc | user 100% (2026-11-02); force feedback not felt on a wheel | runs: attract mode / title screen | attract mode (2026-12-15) |  |  | not in the test |  |
| `hog-wild` | Hog Wild | arcadepc | user 100% (2026-11-05) | runs: attract mode / title screen | attract mode (2026-12-15) |  |  | not in the test |  |
| `space-warp-66` | Space Warp 66 | arcadepc | user 100% (2026-11-06), 1 spinner, bezel | runs: attract mode / title screen | attract mode (2026-12-15) |  |  | not in the test |  |
| `pigs-might-fly` | Pigs Might Fly | arcadepc | user 100% (2026-11-06) | runs: attract mode / title screen | attract mode (2026-12-15) |  |  | not in the test |  |
| `wasteland-racers-2071` | Wasteland Racers 2071 | arcadepc | user 100% (2026-11-05) | runs: attract mode / title screen | attract mode (2026-12-15) | cabinet link | lamps | not in the test |  |
| `polar-wars` | Polar Wars | arcadepc | works (user: 100%, 2026-11-22 again), 2 guns, last stage unlocked | runs: attract mode / title screen | attract mode (2026-12-15) |  | lamps, recoil, gun motors, water | not in the test |  |
| `skull-of-shadow` | Skull of Shadow | arcadepc | user 100% (2026-10-26), 4 guns | runs: attract mode / title screen | runs: attract mode, free play (2026-12-16; the earlier quits were the test's 6 GB GPU memory watchdog) |  | gun motors (recoil) | not in the test |  |
| `dinosaur-era` | Dinosaur Era | arcadepc | headless tests (2026-12-11): free play attract, start, stage select, player 1 aims, shoots and scores; the dump's PC mod removed (its calls taken out of the IL by the payload) | runs: attract mode / title screen | attract mode (2026-12-15) |  | start and gun lamps, gun motors, water guns | not in the test |  |
| `dinosaur-era-x-treme` | Dinosaur Era X-Treme | arcadepc | headless tests (2026-12-11): free play attract, operator menu, start, stage select, player 1 aims, shoots and scores, 1920x1080 and 1280x1024 (16:9 letterboxed); the dump's PC mod removed (the game's own Assembly-CSharp restored) | runs: attract mode / title screen | attract mode (2026-12-15) |  | start and gun lamps, water guns, seat motors, fog | not in the test |  |
| `frost-island` | Frost Island | arcadepc | headless tests (2026-12-11): free play attract, both players start, aim and score, coins, operator menu; played by the loader's Virtools player (the dump has no player), the PC repack removed | runs: attract mode / title screen | attract mode (2026-12-15) |  | start lamps, water guns, shakers | not in the test |  |
| `master-sniper` | Master Sniper | arcadepc | headless tests (2026-12-11): free play attract, start, game mode, stage, player 1 aims, shoots, scope hits; the dump's PC mod removed (its calls taken out of the IL by the payload); attract movies black (runner) | runs: attract mode / title screen | attract mode (2026-12-15) |  | recoil | not in the test |  |
| `dino-invasion` | Dino Invasion | unis | user 100% (2026-10-26), 4 guns | runs: attract mode / title screen | attract mode (2026-12-16) |  | recoil, ammo | not in the test |  |
| `after-dark` | After Dark | unis | user 100% (2026-11-03), 2 guns | runs: attract mode / title screen | attract mode (2026-12-16) |  | lamps, recoil, gun motors | not in the test |  |
| `after-dark-2-3` | After Dark (2.3) | unis | user ok (2026-11-03), 2 guns; 2026-11-07 user: operator menu, sound without saturation | runs: attract mode / title screen | attract mode (2026-12-16) |  | lamps, recoil, gun motors | not in the test |  |
| `night-hunter-after-dark-chapter-ii` | Night Hunter: After Dark Chapter II | unis | user 100% (2026-11-03), 2 guns | not tested | not tested yet |  | recoil, gun lights, air jets, wind | not in the test |  |
| `night-hunter-after-dark-chapter-ii-3-0-2` | Night Hunter: After Dark Chapter II (3.0.2) | unis | user 100% (2026-11-03), 2 guns, 4 missions selectable (Lost Trails) | runs: attract mode / title screen | attract mode (2026-12-16) |  | recoil, gun lights, air jets, wind | not in the test |  |
| `raccoon-rampage` | Raccoon Rampage | unis | user 100% (2026-11-05), 4 guns | runs: attract mode / title screen | attract mode (2026-12-16) |  | recoil, gun shakers | not in the test |  |
| `crazy-ride` | Crazy Ride | unis | user 100% (2026-11-05), wheel, force feedback | runs: attract mode / title screen | attract mode (2026-12-16) | cabinet link | lights | not in the test |  |
| `crazy-speed-arcade` | Crazy Speed Arcade | unis | user 100% (2026-11-05), wheel | runs: attract mode / title screen | attract mode (2026-12-16) |  |  | not in the test |  |
| `elevator-action-invasion` | Elevator Action Invasion | unis | user 100% (2026-11-05), 2 guns, virtual elevator doors and bezel, every level unlocked | runs: attract mode / title screen | attract mode (2026-12-16) |  | lamps, recoil, light patterns, floor shaker | not in the test |  |
| `wicked-tuna` | Wicked Tuna | unis | user 100% (2026-11-05), 4 rods on light guns or pads | runs: attract mode / title screen | attract mode (120 s and 300 s reruns on GE-Proton11-19: the 77 s crash in Unity's video playback, seen on GE-Proton11-17, not reproduced) (2026-12-16) |  | lamps, rod and reel resistance, rod shakers, tickets, cabinet shake | not in the test |  |
| `fantasy-soccer` | Fantasy Soccer | unis | user 100% (2026-11-05), 4 players | runs: attract mode / title screen | attract mode (2026-12-16) |  |  | not in the test |  |
| `mighty-moto` | Mighty Moto | unis | user 100% (2026-11-05) | runs: attract mode / title screen | attract mode (2026-12-16) |  |  | not in the test |  |
| `big-foot-crush` | Big Foot Crush | unis | user 100% (2026-11-06) | runs: attract mode / title screen | runs: attract mode (2026-12-16; the black headless capture is the WAL_BEZEL window in gamescope) |  |  | not in the test |  |
| `veggie-blast` | Veggie Blast | unis | headless (2026-11-18) | runs: attract mode | attract mode (2026-12-16) |  |  | not in the test |  |
| `skylanders-cloud-patrol` | Skylanders Cloud Patrol | adrenaline | user 100% (2026-11-02), guns as touches | runs: attract mode / title screen | attract mode (2026-12-15) |  |  | not in the test |  |
| `rabbids-hollywood` | Rabbids Hollywood | adrenaline | user 100% (2026-11-02), 4 guns (Sixense trackers emulated) | runs: attract mode / title screen | attract mode (2026-12-15) |  | start lamps, recoil motors | not in the test |  |
| `tomb-raider` | Tomb Raider | adrenaline | user 100% (2026-11-03), 4 guns (Sixense trackers emulated), operator settings saved | runs: attract mode / title screen | attract mode (2026-12-15) |  | start lamps, recoil motors | not in the test |  |
| `drakon-realm-keepers` | Drakon: Realm Keepers | adrenaline | user 100% (2026-11-03), 2 turrets | runs: attract mode / title screen | attract mode (2026-12-15) |  | recoil, gun motors, damage | not in the test |  |
| `rampage` | Rampage | adrenaline | user 100% (2026-11-02), 3 players | runs: attract mode / title screen | attract mode (2026-12-15) |  |  | not in the test |  |
| `hot-wheels-kings-of-the-road` | Hot Wheels: Kings of the Road | adrenaline | works (user: 100%; headless 2026-11-02), 4 of 6 seats | runs: attract mode / title screen | attract mode (2026-12-15) |  |  | not in the test |  |
| `need-for-speed-heat-takedown` | Need for Speed Heat Takedown | adrenaline | user 100% (2026-11-03), 1 wheel, force feedback, render scale | runs: attract mode / title screen | attract mode (2026-12-15) |  |  | not in the test |  |
| `hot-wheels-victory-lap` | Hot Wheels: Victory Lap | adrenaline | user 100% (2026-11-04), 1 wheel, force feedback | runs: attract mode / title screen | attract mode (2026-12-15) |  |  | not in the test |  |
| `disney-speedstorm-arcade` | Disney Speedstorm Arcade | adrenaline | user 100% (2026-12-25), 1 wheel, force feedback | runs: attract mode / title screen | not tested yet |  |  | not in the test |  |
| `infinity-blade-fx` | Infinity Blade FX | adrenaline | works (user: 100%; headless 2026-11-03: coins, start, fight, gun swipes, shield, dodges), 1 player | runs: attract mode / title screen | attract mode (2026-12-15) |  |  | not in the test |  |
| `fruit-ninja-fx` | Fruit Ninja FX | adrenaline | user 100% (2026-11-05), gun slices, decrypted executable | runs, black picture (VMR9 attract movies) | attract mode (2026-12-15) |  |  | not in the test |  |
| `fruit-ninja-fx2` | Fruit Ninja FX 2 | adrenaline | user 100% (2026-11-04), gun slices | runs: attract mode / title screen | attract mode (2026-12-15) |  |  | not in the test |  |
| `jetpack-joyride-arcade` | Jetpack Joyride Arcade | adrenaline | user 100% (2026-11-04), 1 player | runs: attract mode / title screen | attract mode (2026-12-15) |  |  | not in the test |  |
| `spider-man-homecoming` | Spider-Man Homecoming | adrenaline | user 100% (2026-11-02), 2 buttons, portrait | runs: attract mode / title screen | attract mode (2026-12-15) |  |  | not in the test |  |
| `candy-crush-arcade` | Candy Crush Arcade | adrenaline | works (user: 100%), portrait | runs: attract mode / title screen | attract mode (2026-12-15) |  |  | not in the test |  |
| `crossy-road` | Crossy Road | adrenaline | user 100% (2026-11-03), 2 buttons, portrait (1080x1920 desktop fitted to the screen) | runs: attract mode / title screen | attract mode (2026-12-15) |  |  | not in the test |  |
| `disney-crossy-road` | Disney Crossy Road | adrenaline | user 100% (2026-11-03), 2 buttons, portrait (64-bit, wal-loader64), stretched bezel | runs: attract mode / title screen | attract mode (2026-12-15) |  |  | not in the test |  |
| `shooty-skies` | Shooty Skies | adrenaline | user 100% (2026-11-03), 2 joysticks (the game's keys) + buttons, portrait (64-bit), stretched bezel | runs: attract mode / title screen | attract mode (2026-12-15) |  |  | not in the test |  |
| `flappy-tickets` | Flappy Tickets | adrenaline | user 100% (2026-11-03), 2 buttons, portrait, stretched bezel | runs: attract mode / title screen | attract mode (2026-12-15) |  |  | not in the test |  |
| `crazy-tower` | Crazy Tower | adrenaline | user OK (2026-12-21), 4 players, one button each, free play | not tested yet | attract mode (2026-12-21) |  |  | not in the test |  |
| `snaky-tickets` | Snaky Tickets | adrenaline | headless (2026-12-21), 2 joysticks (the game's keys), free play | not tested yet | attract mode (2026-12-21) |  |  | not in the test |  |
| `mech-dinosaur` | Mech Dinosaur | arcadepc | user 100% (2026-10-26, all maps open), 4 guns | runs: attract mode / title screen | attract mode (2026-12-15) |  | lamps, ball / water guns, seat shaker | not in the test |  |
| `wisdom-zombies` | Wisdom Zombies | arcadepc | user 100% (2026-10-26, all maps open), 4 water guns | runs: attract mode / title screen | attract mode (2026-12-15) |  | lamps, water guns, gun motors, seat shaker | not in the test |  |
| `top-gun-2` | Top Gun 2 | arcadepc | works (headless tests 2026-11-04: coins, start, aim and shots scoring, operator menu; user: display, crosshairs; 2026-11-05 user: levels full screen in landscape; 2026-11-22: aim at any screen size), 2 camera guns, landscape option | runs: attract mode / title screen | attract mode (2026-12-15) |  | lamps, recoil | not in the test |  |
| `galaxian-3` | Galaxian 3 | arcadepc | user 100% (2026-11-09), 4 guns (of the cabinet's 6) | runs: attract mode / title screen | attract mode (its acknowledgements screen closed by itself, 307b195) (2026-12-16) |  |  | not in the test |  |
| `michael-jackson-scramble-training` | Michael Jackson's Scramble Training | arcadepc | headless OK (2026-12-06), 4 seats (of the ride's 8) | runs: attract mode / title screen | attract mode (2026-12-15) |  |  | not in the test |  |
| `ps-attack` | P's Attack | arcadepc | headless tests (2026-12-11): free play (first boot and saved settings), both players start, aim (the operator menu's gun check), shoot, off-screen reload, coins, operator menu, 2 guns | runs: attract mode / title screen | attract mode (2026-12-15) |  |  | not in the test |  |
| `burning-striker` | Burning Striker | arcadepc | user 100% (2026-11-09), 2 players (stick, 3 buttons) | runs: attract mode / title screen | attract mode (2026-12-15) |  |  | not in the test |  |
| `come-on-baby` | Come on Baby! | arcadepc | user 100% (2026-11-14), 2 players (stick, 2 buttons, start) | runs: attract mode / title screen | attract mode (2026-12-15) |  |  | not in the test |  |
| `come-on-baby-2` | Come On Baby! 2 Winter Championship | arcadepc | user 100% (2026-11-09), 2 players (stick, 2 buttons, start) | runs: attract mode / title screen | attract mode (2026-12-15) |  |  | not in the test |  |
| `robin-hood` | Robin Hood | arcadepc | user 100% (2026-11-09), 1 gun | runs: attract mode / title screen | attract mode (2026-12-15) |  | recoil | not in the test |  |
| `shell-game` | The Price is Right Shell Game | arcadepc | user 100% (2026-12-02), 1 player (3 buttons) | not tested | not tested yet |  |  | not in the test |  |
| `dino-king-battle` | Dino King Battle - King of Jurassic | arcadepc | user 100% (2026-12-02), 2 players (3 buttons each); English text | runs: attract mode / title screen | not tested yet |  |  | not in the test |  |
| `afterlife-arcade` | Afterlife Arcade | arcadepc | user: works (2026-12-06, with the community coin-op mod); 2026-12-10 the mod removed (original game), coin-op title through Mono: headless INSERT COIN, credits, 1 player and 2 players split screen, no PC or pause menu; pads (twin stick), mouse turns the view | runs: attract mode / title screen | attract mode (2026-12-15) |  |  | not in the test |  |
| `superspeed` | SuperSpeed | arcadepc | user 100% (2026-12-06), wheel | runs: attract mode / title screen | attract mode (2026-12-15) |  | FFB (spring, damper, collision kicks, vibration) | not in the test |  |
| `allied-tank-attack` | Allied Tank Attack | arcadepc | user: works (2026-12-10, the community package removed: the payload is the I/O program in Mono); headless: attract, coins, start, gun / mode select, story mission, continue; 2 players (yoke, pedals, buttons) | runs: attract mode / title screen | attract mode (2026-12-15) |  |  | not in the test |  |
| `zombie-land` | Zombie Land | arcadepc | headless (2026-12-06): attract, coin, free play, start, a 1P game, gun aim and trigger; 4 guns; outputs (start / gun lamps, gun motor and recoil, cabinet lights); all stages open (option) | runs: attract mode / title screen | attract mode (2026-12-15) |  |  | not in the test |  |
| `tatsunoko-vs-capcom` | Tatsunoko vs. Capcom: Cross Generation of Heroes | arcadepc | headless (2026-11-23): boot, coins, start, character select, player 2, test menu, free play; Dolphin RVA build; full screen on Batocera (2026-11-29) | runs: attract mode / title screen | attract mode (2026-12-15) |  |  | not in the test |  |
| `akuma-mortis-immortal` | Akuma Mortis Immortal | arcadepc | user 100% (2026-11-09), 2 guns | runs: attract mode / title screen | attract mode (2026-12-15) |  | lamps, recoil, damage, life | not in the test |  |
| `dcop` | DCOP | arcadepc | user 100% (2026-11-09), 1 gun | runs: attract mode / title screen | attract mode (2026-12-15) |  | lamps, recoil, gun light, life, ammo | not in the test |  |
| `ballistics` | Ballistics | arcadepc | user 100% (2026-11-09), 1 player (steering, throttle, buttons) | runs: attract mode / title screen | runs: attract mode (2026-12-16; the 12-15 error 2 not reproduced) |  |  | not in the test |  |
| `bug-busters` | Bug Busters | arcadepc | user 100% (2026-11-09), 2 guns | runs: attract mode / title screen | attract mode (2026-12-15) |  | lamps, air blowers, recoil, damage, life, ammo | not in the test |  |
| `arctic-thunder` | Arctic Thunder | arcadepc | user 100% (2026-11-09), 1 player (handlebar, throttle, attack) | runs: attract mode / title screen | attract mode (2026-12-15) |  |  | not in the test |  |
| `ultimate-arctic-thunder` | Ultimate Arctic Thunder | arcadepc | user 100% (2026-11-10), 1 player (handlebar, throttle, attack) | runs: attract mode / title screen | attract mode (2026-12-15) |  |  | not in the test |  |
| `hydro-thunder` | Hydro Thunder | arcadepc | user 100% with VCThunder 0.5 (2026-11-10), 1 player (wheel, throttle, boost, 3 views) | runs: attract mode / title screen | attract mode (2026-12-15) |  |  | not in the test |  |
| `offroad-thunder` | Offroad Thunder | arcadepc | user 100% with VCThunder 0.5 (2026-11-10), 1 player (wheel, pedals, nitro, 3 cameras, shifter) | runs: attract mode / title screen | attract mode (2026-12-15) |  |  | not in the test |  |
| `wild-west-shoot-out` | Wild West Shoot Out | arcadepc | user 100% (2026-11-10), 2 guns | runs: attract mode / title screen | attract mode (2026-12-15) |  | recoil, damage, life | not in the test |  |
| `mars-sortie` | Mars Sortie | arcadepc | user 100% (2026-11-10), 4 guns | runs: attract mode / title screen | attract mode (2026-12-15) |  | start lamps, recoil, flashlight, lasers | not in the test |  |
| `family-guy-bowling-arcade` | Family Guy Bowling Arcade | arcadepc | user 100% (2026-11-10), 1 trackball | runs: attract mode / title screen | attract mode (2026-12-15) |  |  | not in the test |  |
| `bounty-hunter` | Bounty Hunter | arcadepc | user 100% (2026-11-10), 1 player (8 pads) | runs: attract mode / title screen | attract mode (2026-12-15) |  |  | not in the test |  |
| `friction` | Friction | arcadepc | user 100% (2026-11-10), 2 guns | runs: attract mode / title screen | attract mode (2026-12-15) |  | lamps, recoil, damage, ammo, life | not in the test |  |
| `house-of-the-dead-2-remake` | The House of the Dead 2: Remake | arcadepc | user 100% (2026-11-10), 2 guns | runs: attract mode / title screen | attract mode (2026-12-15) |  |  | not in the test |  |
| `mad-bullets` | Mad Bullets | arcadepc | user 100% (2026-11-10), 1 gun | runs: attract mode / title screen | attract mode (2026-12-15) |  | recoil, damage, life, ammo | not in the test |  |
| `pull-the-trigger` | Pull The Trigger | arcadepc | user 100% (2026-11-10), 1 gun | runs: attract mode / title screen | attract mode (2026-12-15) |  |  | not in the test |  |
| `the-house-of-the-dead-3` | The House of the Dead 3 | arcadepc | user 100% (2026-11-10), 2 guns | runs: attract mode / title screen | attract mode (2026-12-15) |  | start lamps, recoil, damage, life, ammo | not in the test |  |
| `the-house-of-the-dead-remake` | The House of the Dead: Remake | arcadepc | user 100% (2026-11-10), 2 guns | runs: attract mode / title screen | attract mode (2026-12-15) |  | start lamps, recoil, damage, life, ammo, credits | not in the test |  |
| `plants-vs-zombies-the-last-stand` | Plants vs. Zombies: The Last Stand | arcadepc | user 100% (2026-11-10), 1 gun | runs: attract mode (portrait, fitted) | attract mode (2026-12-15) |  | lamps, recoil, ticket motor | not in the test |  |
| `savage-quest` | Savage Quest | arcadepc | user 100% (2026-11-10), 1 player | runs: attract mode / title screen | attract mode (2026-12-15) |  |  | not in the test |  |
| `pop-moto` | Pop Moto | arcadepc | user 100% (2026-11-10), 1 player (handlebar, throttle, item) | runs: attract mode / title screen | attract mode (2026-12-15) |  |  | not in the test |  |
| `powerboat-gt` | Powerboat GT | arcadepc | works (headless 2026-11-24), 1 player (wheel, throttle, nitro) | runs: attract mode / title screen | attract mode (2026-12-15) |  | motion seat, lamps | not in the test |  |
| `senninha-gp` | Senninha GP | arcadepc | user 100% (2026-11-10), 1 player (wheel, pedals, boost, item, camera) | runs: attract mode / title screen | attract mode (2026-12-15) |  |  | not in the test |  |
| `subway-surfers-arcade` | Subway Surfers Arcade | arcadepc | user 100% (2026-11-10), 1 player | runs: attract mode / title screen | attract mode (2026-12-15) |  |  | not in the test |  |
| `extreme-off-road` | Extreme Off Road | arcadepc | user 100% (2026-11-12), 1 player | runs: attract mode / title screen | attract mode (2026-12-15) |  |  | not in the test |  |
| `fix-it-felix-jr` | Fix-It Felix Jr. | arcadepc | user 100% (2026-11-12), 1 player (2 in turn) | runs: attract mode / title screen | attract mode (2026-12-15) |  |  | not in the test |  |
| `in-the-groove-2` | In The Groove 2 | arcadepc | user 100% (2026-11-12), 2 players | runs: attract mode / title screen | attract mode (2026-12-15) |  |  | not in the test |  |
| `monsterous` | Monsterous | arcadepc | user 100% (2026-11-12), 1 player | runs: attract mode / title screen | attract mode (2026-12-15) |  |  | not in the test |  |
| `rerave` | ReRave | arcadepc | user 100% (2026-11-12), 1 touch (player 1 alone) | runs: attract mode / title screen | attract mode (2026-12-15) |  |  | not in the test |  |
| `deathsmiles-ii` | Deathsmiles II | arcadepc | user 100% (2026-11-12), 2 players | runs: attract mode / title screen | attract mode (2026-12-15) |  |  | not in the test |  |
| `omatsuri-yasan-kingyo-sukui` | Omatsuri Yasan Kingyo Sukui | arcadepc | user 100% (2026-11-15), 1 player | runs: attract mode / title screen | attract mode (2026-12-15) |  |  | not in the test |  |
| `omatsuri-yasan-ganso-takoyaki` | Omatsuri Yasan Ganso Takoyaki | arcadepc | user 100% (2026-11-15), 1 player | runs: attract mode / title screen | attract mode (2026-12-15) |  |  | not in the test |  |
| `quake-arcade-tournament-edition` | Quake: Arcade Tournament Edition | arcadepc | user 100% (2026-11-15), 1 player | runs: attract mode / title screen | attract mode (2026-12-15) |  |  | not in the test |  |
| `dream-hunting` | Dream Hunting | arcadepc | user 100% (2026-11-12), 1 gun | runs: attract mode / title screen | attract mode (2026-12-15) |  | recoil | not in the test |  |
| `photo-finish-racing` | Photo Finish Racing | arcadepc | user 100% (2026-11-12), 3 players | runs: attract mode / title screen | attract mode (2026-12-15) |  |  | not in the test |  |
| `house-of-the-dead-overkill` | The House of the Dead: Overkill | arcadepc | user 100% (2026-11-10), 2 guns | runs: attract mode / title screen | attract mode (2026-12-15) |  | recoil, damage, life, ammo (not seen) | not in the test |  |
| `left-4-dead-survivors` | Left 4 Dead: Survivors | nesica | user 100% (2026-11-16), NESiCA card (new player, CPU play), mouse and pad | runs: attract mode / title screen | attract mode (2026-12-15) |  |  | not in the test |  |
| `groove-coaster-2` | Groove Coaster 2: Heavenly Festival | nesica | user 100% (2026-11-16), boosters, NESiCA card (registration, saves), free play | runs: attract mode / title screen | attract mode (2026-12-15) |  |  | not in the test |  |
| `groove-coaster-4` | Groove Coaster 4 MAX Diamond Galaxy 4.74 | nesica | user OK (2026-12-21), boosters, NESiCA card (registration prompt, name entry); no free play | runs: attract mode / title screen (image, headless 2026-12-21) |  |  |  | not in the test |  |
| `groove-coaster-ex` | Groove Coaster EX | nesica | works (headless tests 2026-12-22, Linux and Windows: attract, coin, guest play, NESiCA card read -> registration and name entry), boosters, reader on COM1, portrait; saves across cards not tested; no free play | runs: attract mode / title screen | attract mode (2026-12-22) |  |  | not in the test |  |
| `puzzle-and-dragons-battle-tournament` | Puzzle & Dragons Battle Tournament | nesica | works (user: 100%); headless (2026-11-23): NESiCA play (registration, saves, returning card), story battles, gacha, free play, test menu; user: free play, red dot | runs: attract mode / title screen | attract mode (the earlier .NET dialog did not come back) (240 s run) (2026-12-16) |  |  | not in the test |  |
| `gunslinger-stratos-2` | Gunslinger Stratos 2 | nesica | user 100% (2026-11-17), G devices, two lightguns, free play, intro and attract movies; NESiCA play unavailable (no game server) | runs: first boot's G device setup screen (set once, as on the cabinet) | stops at the first boot G device setup screen (set once, as on the cabinet) (2026-12-15) |  |  | not in the test |  |
| `gunslinger-stratos-3` | Gunslinger Stratos 3 | nesica | works (headless tests: first boot G device setup, test menu, attract with its movies, free play, guest play into a mission); NESiCA play and voice chat unavailable (no game servers) | runs: first boot's G device setup screen (set once, as on the cabinet) | stops at the first boot G device setup screen (set once, as on the cabinet) (2026-12-15) |  |  | not in the test |  |
| `love-live-school-idol-festival-after-school-activity-next-stage` | Love Live! School Idol Festival ~after school ACTIVITY~ Next Stage | nesica | works (headless tests: test menu and I/O tests, free play, guest play, NESiCA play with the payload's title server: registration, a credit of two songs saved, returning card) | runs: attract mode / title screen | attract mode (2026-12-15) |  |  | not in the test |  |
| `mario-and-sonic-at-tokyo-2020-olympic-games` | Mario & Sonic at the Tokyo 2020 Olympic Games | alls | user 100% (2026-11-08) | runs: attract mode / title screen | attract mode (2026-12-15) |  | lamps (IO4) | not in the test |  |
| `house-of-the-dead-scarlet-dawn` | The House of the Dead: Scarlet Dawn | alls | user 100% (2026-11-08), 2 guns | runs: attract mode / title screen | attract mode (2026-12-15) |  | lamps | not in the test |  |
| `sega-world-drivers-championship` | Sega World Drivers Championship | alls | user-tested (2026-11-08): power-on test all GOOD, card registration with name entry, a race, the save, the returning player's licence | runs: network test all good, waits for the main cabinet | reaches the first boot's steering adjustment screen (waits for START) (GPU memory watchdog raised to 12 GB) (2026-12-16) |  | lamps (IO4) | not in the test |  |
| `initial-d-the-arcade-season-3` | Initial D THE ARCADE Season 3 | alls | user 100% (2026-11-09), online: Aime cards, saves, story and time trial | runs | reaches the first boot's steering adjustment screen (waits for START; error 4102 fixed by 890294b) (2026-12-16) |  | lamps (IO4) | not in the test |  |
| `initial-d-the-arcade-season-5` | Initial D THE ARCADE Season 5 | alls | headless tests (2026-11-11): attract, story and time trial races to the finish; user: races slow on an integrated GPU (the game runs one physics step per frame), box test pending | runs | reaches the first boot's steering adjustment screen (waits for START; error 4102 fixed by 890294b) (2026-12-16) |  | lamps (IO4) | not in the test |  |
| `chrono-regalia` | Chrono Regalia | alls | user 100% (2026-11-10): guest and Aime card play | runs: attract mode / title screen | attract mode (after the ALLS first-start fix 890294b) (2026-12-16) |  | lamps (IO4) | not in the test |  |
| `xtom-3d` | Xtom 3D | arcadepc | user 100% (2026-11-09) | runs: attract mode / title screen | boots into its Glide picture (gxvk restored in the runner: lost with the GE-Proton11-14+ releases; headless captures cannot see gxvk) (2026-12-16) |  |  | not in the test |  |
| `sega-rally-2` | Sega Rally 2 | arcadepc | user 100% (2026-11-12), wheel | runs: attract mode / title screen | attract mode (2026-12-15) |  |  | not in the test |  |
| `cut-the-rope` | Cut The Rope | arcadepc | user 100% (2026-11-13) | runs: attract mode (portrait, fitted) | attract mode (2026-12-15) |  |  | not in the test |  |
| `go-go-drummer-babe` | Go Go Drummer Babe | arcadepc | user 100% (2026-11-13) | runs: attract mode / title screen | attract mode (2026-12-15) |  |  | not in the test |  |
| `radikal-bikers` | Radikal Bikers | arcadepc | user 100% (2026-11-14) | runs: attract mode / title screen | attract mode (2026-12-15) |  |  | not in the test |  |
| `red-gun` | Red Gun | arcadepc | user 100% (2026-11-22), 1 gun | runs: attract mode / title screen | attract mode (2026-12-15) |  |  | not in the test |  |
| `project-diva-arcade` | Hatsune Miku Project DIVA Arcade | ringedge | user 100% (2026-11-15, desktop) | runs: attract mode / title screen | attract mode (2026-12-16) |  | lamps (JVS) | not in the test |  |
| `border-break-scramble` | Border Break Scramble | ringedge2 | user (2026-11-15): "working 100% excluding online mode" | runs: attract mode / title screen | attract mode (2026-12-16) |  | lamps (JVS) | not in the test |  |
| `border-break-air-burst` | Border Break Air Burst | ringedge2 | headless tests (2026-12-10): boot checks (GeForce 9600 GS id faked), attract, free play, coins, touch, IC card (new pilot registered, loaded, saved at game over) or no card, GP, practice (個人演習) battle: moving, turning, firing | runs: attract mode / title screen | attract mode (2026-12-16) |  | lamps (JVS) | not in the test |  |
| `shining-force-cross-raid` | Shining Force Cross Raid | ringedge | works (user: 100%); headless tests (2026-11-19): IC card in files, free play tickets, a scenario quest to its end (card saved), input test; user: works on the desktop (2026-11-19) | runs: attract mode | attract mode (2026-12-16) |  | lamps (JVS) | not in the test |  |
| `shining-force-cross-elysion` | Shining Force Cross Elysion | ringedge | works (user: 100%); headless tests (2026-11-19): IC card in files, free play GP, a scenario quest to its end (card saved); user: works on the desktop (2026-11-19) | runs: attract mode (ERROR 6401 not seen in the 2026-12-16 reruns, seen at times before) | attract mode (2026-12-16) |  | lamps (JVS) | not in the test |  |
| `shining-force-cross-exlesia` | Shining Force Cross Exlesia | ringedge2 | user tested on the desktop (2026-12-06); headless tests: boot, card, character creation, scenario quest to its end, card saved; lit objects unlit (texture color) | runs: attract mode (ERROR 6401 not seen in the 2026-12-16 reruns, seen at times before) | attract mode (2026-12-16) |  | lamps (JVS) | not in the test |  |
| `shining-force-cross-exlesia-zenith` | Shining Force Cross Exlesia Zenith Ver. 2.0 | ringedge2 | headless tests (2026-12-08): boot, card, character creation, GP, scenario quest started; lit objects unlit (texture color) | runs: boot screens (ERROR 6401 not seen in the 2026-12-16 rerun, seen at times before) | attract mode (2026-12-16) |  | lamps (JVS) | not in the test |  |
| `shining-force-cross` | Shining Force Cross | ringedge | headless tests (2026-11-25): boot, free play, new IC card registered, card read and written at a game's start, scenario quest to its end; open: ERROR 8103 after a game's end (ALPB's end credit never finalized), no save at the end | runs: attract mode | attract mode (2026-12-16) |  | lamps (JVS) | not in the test |  |
| `maimai-green` | maimai GreeN | ringedge | headless tests (2026-11-20): offline, guest play, test menu; user test pending | runs: attract mode / title screen | attract mode in two reruns (the main run's relaunch loop did not come back) (2026-12-16) |  | lamps (JVS) | not in the test |  |
| `maimai-finale` | maimai FiNALE | ringedge | user: perfect (2026-11-22, desktop); online (ARTEMiS), both players' Aime cards | runs: attract mode / title screen | attract mode (2026-12-16) |  | lamps (JVS) | not in the test |  |
| `kancolle-arcade` | KanColle Arcade | seganu | user 100% (2026-11-15): guest and Aime card play | runs: attract mode / title screen | attract mode (2026-12-16) |  | lamps (JVS) | not in the test |  |
| `crossbeats-rev` | crossbeats REV. | alls | user 100% (2026-11-16, desktop): mouse with the red dot, touchpad multi-touch | runs: attract mode / title screen | attract mode (2026-12-16) |  | lamps (IO4) | not in the test |  |
| `abc` | After Burner Climax | lindbergh | not tested: no image on the roms share yet | not tested | no image to test |  |  | not in the test |  |
| `abc-rev-a` | After Burner Climax Rev A | lindbergh | not tested: no image on the roms share yet | not tested | no image to test |  |  | not in the test |  |
| `abc-rev-b` | After Burner Climax Rev B | lindbergh | not tested: no image on the roms share yet | not tested | no image to test |  |  | not in the test |  |
| `abc-sdx` | After Burner Climax SDX | lindbergh | not tested: no image on the roms share yet | not tested | no image to test |  |  | not in the test |  |
| `abc-sdx-rev-a` | After Burner Climax SDX Rev A | lindbergh | not tested: no image on the roms share yet | not tested | no image to test |  |  | not in the test |  |
| `abc-se` | After Burner Climax SE | lindbergh | not tested: no image on the roms share yet | not tested | no image to test |  |  | not in the test |  |
| `abc-se-rev-a` | After Burner Climax SE Rev A | lindbergh | not tested: no image on the roms share yet | not tested | no image to test |  |  | not in the test |  |
| `hod-ex` | Ai Sareruyori Ai Shitai: The House of the Dead EX | lindbergh | not tested: no image on the roms share yet | not tested | no image to test |  |  | not in the test |  |
| `aliens-armageddon` | Aliens Armageddon | rawthrills | boots to attract mode on the Batocera box (2026-12-20, EmulationStation launch); play not tested | not tested | attract mode (2026-12-20, Batocera box) |  |  | not in the test |  |
| `americas-army` | America's Army | globalvr | boots to attract mode on the Batocera box (2026-12-20, EmulationStation launch); play not tested | not tested | attract mode (4:3 kept) (2026-12-20, Batocera box) |  |  | not in the test |  |
| `angry-birds` | Angry Birds Arcade | rawthrills | boots to attract mode on the Batocera box (2026-12-20, EmulationStation launch); play not tested | not tested | attract mode (2026-12-20, Batocera box) |  |  | not in the test |  |
| `barrel-of-monkeys` | Barrel of Monkeys | rawthrills | boots to attract mode, a game played with scripted presses (2026-12-25, desktop, headless) | works (user: 100%, 2026-12-25) | not tested |  |  | not in the test |  |
| `big-buck-hd-wild` | Big Buck HD Wild | rawthrills | boots to attract mode on the Batocera box (2026-12-20, EmulationStation launch); play not tested | not tested | attract mode; at the screen's size (2026-12-20, Batocera box) |  |  | not in the test |  |
| `big-buck-hd-wild-840` | Big Buck HD Wild v8.40 | rawthrills | boots to attract mode on the Batocera box (2026-12-20, EmulationStation launch); play not tested | not tested | attract mode; at the screen's size (2026-12-20, Batocera box) |  |  | not in the test |  |
| `big-buck-hunter-pro` | Big Buck Hunter Pro | rawthrills | boots to attract mode on the Batocera box (2026-12-20, EmulationStation launch); play not tested | not tested | attract mode (4:3 kept) (2026-12-20, Batocera box) |  |  | not in the test |  |
| `big-buck-hunter-reloaded` | Big Buck Hunter Reloaded | rawthrills | boots to attract mode on the Batocera box (2026-12-20, EmulationStation launch); play not tested | not tested | attract mode; at the screen's size (2026-12-20, Batocera box) |  |  | not in the test |  |
| `big-buck-safari` | Big Buck Safari | rawthrills | boots to attract mode on the Batocera box (2026-12-20, EmulationStation launch); play not tested | not tested | attract mode (2026-12-20, Batocera box) |  |  | not in the test |  |
| `big-buck-world` | Big Buck World | rawthrills | boots to attract mode on the Batocera box (2026-12-20, EmulationStation launch); play not tested | not tested | attract mode (4:3 kept) (2026-12-20, Batocera box) |  |  | not in the test |  |
| `centipede-chaos` | Centipede Chaos | rawthrills | boots to attract mode on the Batocera box (2026-12-20, EmulationStation launch); play not tested | not tested | attract mode (2026-12-20, Batocera box) |  |  | not in the test |  |
| `csneo` | Counter Strike NEO | namcoes3 | boots to attract mode on the Batocera box (2026-12-20, EmulationStation launch); play not tested | not tested | attract mode (4:3 kept) (2026-12-20, Batocera box) |  |  | not in the test |  |
| `crazy-shoot` | Crazy Shoot | igspc | boots to attract mode on the Batocera box (2026-12-20, EmulationStation launch); play not tested | not tested | attract mode (2026-12-20, Batocera box) |  |  | not in the test |  |
| `crossfire` | Crossfire Maximum Paintball | arcadepc | boots to attract mode on the Batocera box (2026-12-20, EmulationStation launch); play not tested | not tested | attract mode (4:3 kept) (2026-12-20, Batocera box) |  |  | not in the test |  |
| `cruisn-blast` | Cruis'n Blast | rawthrills | boots to attract mode on the Batocera box (2026-12-20, EmulationStation launch); play not tested | not tested | attract mode (2026-12-20, Batocera box) |  |  | not in the test |  |
| `cruisn-blast-231` | Cruis'n Blast (2.31 bonus cars) | rawthrills | boots to attract mode on the Batocera box (2026-12-20, EmulationStation launch); play not tested | not tested | attract mode (2026-12-20, Batocera box) |  |  | not in the test |  |
| `deadheat` | Dead Heat | namcoes3 | boots to attract mode on the Batocera box (2026-12-20, EmulationStation launch); play not tested | not tested | attract mode (2026-12-20, Batocera box) |  |  | not in the test |  |
| `dhriders` | Dead Heat Riders | namcoes3 | boots to attract mode on the Batocera box (2026-12-20, EmulationStation launch); play not tested | not tested | attract mode; 1600x1200 video mode pinned in batocera.conf (2026-12-20, Batocera box) |  |  | not in the test |  |
| `deal-or-no-deal` | Deal or No Deal | rawthrills | boots to attract mode on the Batocera box (2026-12-20, EmulationStation launch); play not tested | not tested | attract mode (2026-12-20, Batocera box) |  |  | not in the test |  |
| `deal-or-no-deal-deluxe` | Deal or No Deal Deluxe | rawthrills | boots to attract mode on the Batocera box (2026-12-20, EmulationStation launch); play not tested | not tested | attract mode (2026-12-20, Batocera box) |  |  | not in the test |  |
| `deal-or-no-deal-uk` | Deal or No Deal UK | rawthrills | boots to attract mode on the Batocera box (2026-12-20, EmulationStation launch); play not tested | not tested | attract mode (2026-12-20, Batocera box) |  |  | not in the test |  |
| `demon-hunter` | Demon Hunter | igspc | boots to attract mode on the Batocera box (2026-12-20, EmulationStation launch); play not tested | not tested | attract mode (2026-12-20, Batocera box) |  |  | not in the test |  |
| `doodle-jump` | Doodle Jump | rawthrills | boots to attract mode on the Batocera box (2026-12-20, EmulationStation launch); play not tested | not tested | attract mode (2026-12-20, Batocera box) |  |  | not in the test |  |
| `ez-touch` | EZ Touch | igspc | boots to attract mode on the Batocera box (2026-12-20, EmulationStation launch); play not tested | not tested | attract mode (4:3 kept) (2026-12-20, Batocera box) |  |  | not in the test |  |
| `fish-hunter-skl-2` | Fish Hunter SKL 2 | igspc | boots to attract mode on the Batocera box (2026-12-20, EmulationStation launch); play not tested | not tested | attract mode (2026-12-20, Batocera box) |  |  | not in the test |  |
| `tuning-race` | Gaelco Championship Tuning Race | gaelco | boots to attract mode on the Batocera box (2026-12-20, EmulationStation launch); play not tested | not tested | attract mode (4:3 kept) (2026-12-20, Batocera box) |  |  | not in the test |  |
| `galaga-assault` | Galaga Assault | rawthrills | boots to attract mode on the Batocera box (2026-12-20, EmulationStation launch); play not tested | not tested | attract mode (2026-12-20, Batocera box) |  |  | not in the test |  |
| `gsevo` | Ghost Squad Evolution | lindbergh | not tested: no image on the roms share yet | not tested | no image to test |  |  | not in the test |  |
| `ghostbusters` | Ghostbusters Arcade | rawthrills | boots to attract mode on the Batocera box (2026-12-20, EmulationStation launch); play not tested | not tested | attract mode (2026-12-20, Batocera box) |  |  | not in the test |  |
| `go-go-ball-2-dx` | Go Go Ball 2 DX | igspc | boots to attract mode on the Batocera box (2026-12-20, EmulationStation launch); play not tested | not tested | attract mode (4:3 kept); sound on the loader's /dev/dsp (130d95e5) (2026-12-20, Batocera box) |  |  | not in the test |  |
| `go-go-strike` | Go Go Strike | arcadepc | boots to attract mode on the Batocera box (2026-12-20, EmulationStation launch); play not tested | not tested | attract mode (4:3 kept) (2026-12-20, Batocera box) |  |  | not in the test |  |
| `gold-captain` | Gold Captain | igspc | boots to attract mode on the Batocera box (2026-12-20, EmulationStation launch); play not tested | not tested | attract mode (4:3 kept); its sound on the loader's /dev/dsp (130d95e5) (2026-12-20, Batocera box) |  |  | not in the test |  |
| `halo-fireteam-raven` | Halo: Fireteam Raven | rawthrills | boots to attract mode on the Batocera box (2026-12-20, EmulationStation launch); play not tested | not tested | attract mode (2026-12-20, Batocera box) |  |  | not in the test |  |
| `harley` | Harley-Davidson: King of the Road | lindbergh | not tested: no image on the roms share yet | not tested | no image to test |  |  | not in the test |  |
| `hero-of-robots` | Hero of Robots | igspc | boots to attract mode on the Batocera box (2026-12-20, EmulationStation launch); play not tested | not tested | attract mode (2026-12-20, Batocera box) |  |  | not in the test |  |
| `hummer` | Hummer | lindbergh | not tested: no image on the roms share yet | not tested | no image to test |  |  | not in the test |  |
| `hummer-ext` | Hummer Extreme | lindbergh | not tested: no image on the roms share yet | not tested | no image to test |  |  | not in the test |  |
| `hummer-ext-mdx` | Hummer Extreme MDX | lindbergh | not tested: no image on the roms share yet | not tested | no image to test |  |  | not in the test |  |
| `hummer-sdlx` | Hummer SDLX | lindbergh | not tested: no image on the roms share yet | not tested | no image to test |  |  | not in the test |  |
| `id4-exp-rev-b` | Initial D Arcade Stage 4 Export Rev B | lindbergh | not tested: no image on the roms share yet | not tested | no image to test |  |  | not in the test |  |
| `id4-exp-rev-c` | Initial D Arcade Stage 4 Export Rev C | lindbergh | not tested: no image on the roms share yet | not tested | no image to test |  |  | not in the test |  |
| `id4-exp-rev-d` | Initial D Arcade Stage 4 Export Rev D | lindbergh | not tested: no image on the roms share yet | not tested | no image to test |  |  | not in the test |  |
| `id4-rev-a` | Initial D Arcade Stage 4 Rev A | lindbergh | not tested: no image on the roms share yet | not tested | no image to test |  |  | not in the test |  |
| `id4-rev-b` | Initial D Arcade Stage 4 Rev B | lindbergh | not tested: no image on the roms share yet | not tested | no image to test |  |  | not in the test |  |
| `id4-rev-c` | Initial D Arcade Stage 4 Rev C | lindbergh | not tested: no image on the roms share yet | not tested | no image to test |  |  | not in the test |  |
| `id4-rev-d` | Initial D Arcade Stage 4 Rev D | lindbergh | not tested: no image on the roms share yet | not tested | no image to test |  |  | not in the test |  |
| `id4-rev-d-serverbox` | Initial D Arcade Stage 4 Rev D Serverbox | lindbergh | not tested: no image on the roms share yet | not tested | no image to test |  |  | not in the test |  |
| `id4-rev-g` | Initial D Arcade Stage 4 Rev G | lindbergh | not tested: no image on the roms share yet | not tested | no image to test |  |  | not in the test |  |
| `id4-rev-z` | Initial D Arcade Stage 4 Rev Z | lindbergh | not tested: no image on the roms share yet | not tested | no image to test |  |  | not in the test |  |
| `id5-jap-rev-a` | Initial D Arcade Stage 5 Rev A | lindbergh | not tested: no image on the roms share yet | not tested | no image to test |  |  | not in the test |  |
| `id5-jap-rev-c` | Initial D Arcade Stage 5 Rev C | lindbergh | not tested: no image on the roms share yet | not tested | no image to test |  |  | not in the test |  |
| `id5-jap-rev-f` | Initial D Arcade Stage 5 Rev F | lindbergh | not tested: no image on the roms share yet | not tested | no image to test |  |  | not in the test |  |
| `id5-jap-serverbox` | Initial D Arcade Stage 5 ServerBox | lindbergh | not tested: no image on the roms share yet | not tested | no image to test |  |  | not in the test |  |
| `id5-exp-20a` | Initial D5 5 EXP 2.0 | lindbergh | not tested: no image on the roms share yet | not tested | no image to test |  |  | not in the test |  |
| `id5-exp` | Initial D5 EXP | lindbergh | not tested: no image on the roms share yet | not tested | no image to test |  |  | not in the test |  |
| `id5-exp-20` | Initial D5 EXP 2.0 | lindbergh | not tested: no image on the roms share yet | not tested | no image to test |  |  | not in the test |  |
| `iq-paradise-2008` | IQ Paradise 2008 | igspc | boots to attract mode on the Batocera box (2026-12-20, EmulationStation launch); play not tested | not tested | attract mode (4:3 kept) (2026-12-20, Batocera box) |  |  | not in the test |  |
| `iq-paradise-4` | IQ Paradise Part 4 | igspc | boots to attract mode on the Batocera box (2026-12-20, EmulationStation launch); play not tested | not tested | attract mode (2026-12-20, Batocera box) |  |  | not in the test |  |
| `iqnet` | IQnet | igspc | boots to attract mode on the Batocera box (2026-12-20, EmulationStation launch); play not tested | not tested | attract mode (4:3 kept) (2026-12-20, Batocera box) |  |  | not in the test |  |
| `ice-age-icebreaker` | Ice Age: Icebreaker | rawthrills | boots to attract mode, both players' five columns hit with scripted presses (2026-12-25, desktop, headless) | attract mode, both players' columns hit with scripted presses (2026-12-25, Windows box) | not tested |  |  | not in the test |  |
| `jurassic-park` | Jurassic Park Arcade | rawthrills | boots to attract mode on the Batocera box (2026-12-20, EmulationStation launch); play not tested | not tested | attract mode; 1600x1200 video mode pinned in batocera.conf (2026-12-20, Batocera box) |  |  | not in the test |  |
| `kung-fu-panda` | Kung Fu Panda: Dojo Mojo | rawthrills | boots to attract mode, two rounds and the bonus played with scripted presses, all six pads (2026-12-25, desktop, headless) | attract mode, a round played with scripted presses (2026-12-25, Windows box) | not tested |  |  | not in the test |  |
| `lgj` | Let's Go Jungle! Lost on the Island of Spice! | lindbergh | not tested: no image on the roms share yet | not tested | no image to test |  |  | not in the test |  |
| `lgj-rev-a` | Let's Go Jungle! Lost on the Island of Spice! Rev A | lindbergh | not tested: no image on the roms share yet | not tested | no image to test |  |  | not in the test |  |
| `lgj-sp` | Let's Go Jungle! Special! | lindbergh | not tested: no image on the roms share yet | not tested | no image to test |  |  | not in the test |  |
| `marvel-contest-of-champions` | Marvel Contest of Champions | rawthrills | boots to attract mode on the Batocera box (2026-12-20, EmulationStation launch); play not tested | not tested | attract mode (2026-12-20, Batocera box) |  |  | not in the test |  |
| `maximumheat3d` | Maximum Heat 3D | namcoes3 | boots to attract mode on the Batocera box (2026-12-20, EmulationStation launch); play not tested | not tested | attract mode (2026-12-20, Batocera box) |  |  | not in the test |  |
| `minecraft-dungeons-arcade` | Minecraft Dungeons Arcade | rawthrills | boots to attract mode on the Batocera box (2026-12-20, EmulationStation launch); play not tested | not tested | attract mode (2026-12-20, Batocera box) |  |  | not in the test |  |
| `gundam-kizuna` | Mobile Suit Gundam: Bonds of the Battlefield | namcoes3 | boots to attract mode on the Batocera box (2026-12-20, EmulationStation launch); play not tested | not tested | attract mode (2026-12-20, Batocera box) |  |  | not in the test |  |
| `motogp` | MotoGP | rawthrills | boots to attract mode on the Batocera box (2026-12-20, EmulationStation launch); play not tested | not tested | attract mode (2026-12-20, Batocera box) |  |  | not in the test |  |
| `muzibox` | MuziBox | igspc | boots to attract mode on the Batocera box (2026-12-20, EmulationStation launch); play not tested | not tested | attract mode; portrait, fitted (2026-12-20, Batocera box) |  |  | not in the test |  |
| `nerf-arcade` | Nerf Arcade | rawthrills | boots to attract mode on the Batocera box (2026-12-20, EmulationStation launch); play not tested | not tested | attract mode (2026-12-20, Batocera box) |  |  | not in the test |  |
| `axa` | Network Taisen Quiz Answer x Answer (SBMS 1.30) | lindbergh | not tested: no image on the roms share yet | not tested | no image to test |  |  | not in the test |  |
| `axalive` | Network Taisen Quiz Answer x Answer Live! (SBUR 3.530) | lindbergh | not tested: no image on the roms share yet | not tested | no image to test |  |  | not in the test |  |
| `nirin` | Nirin | namcoes3 | boots to attract mode on the Batocera box (2026-12-20, EmulationStation launch); play not tested | not tested | attract mode (2026-12-20, Batocera box) |  |  | not in the test |  |
| `nitro-trucks` | Nitro Trucks | rawthrills | boots to attract mode on the Batocera box (2026-12-20, EmulationStation launch); play not tested | not tested | attract mode (2026-12-20, Batocera box) |  |  | not in the test |  |
| `ocean-party` | Ocean Party | igspc | boots to attract mode on the Batocera box (2026-12-20, EmulationStation launch); play not tested | not tested | attract mode (2026-12-20, Batocera box) |  |  | not in the test |  |
| `occ-pinball` | Orange County Choppers Pinball | arcadepc | boots to attract mode on the Batocera box (2026-12-20, EmulationStation launch); play not tested | not tested | attract mode; portrait, fitted (2026-12-20, Batocera box) |  |  | not in the test |  |
| `outrun2` | Outrun 2 SP SDX | lindbergh | not tested: no image on the roms share yet | not tested | no image to test |  |  | not in the test |  |
| `outrun2-rev-a` | Outrun 2 SP SDX Rev A | lindbergh | not tested: no image on the roms share yet | not tested | no image to test |  |  | not in the test |  |
| `pacman-chomp-mania` | Pac-Man Chomp Mania | rawthrills | boots to attract mode on the Batocera box (2026-12-20, EmulationStation launch); play not tested | not tested | attract mode (2026-12-20, Batocera box) |  |  | not in the test |  |
| `panda-family` | Panda Family | igspc | boots to attract mode on the Batocera box (2026-12-20, EmulationStation launch); play not tested | not tested | attract mode (2026-12-20, Batocera box) |  |  | not in the test |  |
| `percussion-master` | Percussion Master | igspc | boots to attract mode on the Batocera box (2026-12-20, EmulationStation launch); play not tested | not tested | attract mode (4:3 kept); its sound on the loader's /dev/dsp (130d95e5); no webcam needed (2026-12-20, Batocera box) |  |  | not in the test |  |
| `pm2` | Percussion Master 2 | igspc | boots to attract mode on the Batocera box (2026-12-20, EmulationStation launch); play not tested | not tested | attract mode (4:3 kept); sound on the loader's /dev/dsp (130d95e5) (2026-12-20, Batocera box) |  |  | not in the test |  |
| `pm2008` | Percussion Master 2008 | igspc | boots to attract mode on the Batocera box (2026-12-20, EmulationStation launch); play not tested | not tested | attract mode; sound on the loader's /dev/dsp (130d95e5) (2026-12-20, Batocera box) |  |  | not in the test |  |
| `pm3` | Percussion Master 3 | igspc | boots to attract mode on the Batocera box (2026-12-20, EmulationStation launch); play not tested | not tested | attract mode; camera stood in for (no webcam needed) (2026-12-20, Batocera box) |  |  | not in the test |  |
| `percussion-master-kids` | Percussion Master Kids | igspc | boots to attract mode on the Batocera box (2026-12-20, EmulationStation launch); play not tested | not tested | attract mode (2026-12-20, Batocera box) |  |  | not in the test |  |
| `pm-plus` | Percussion Master Plus | igspc | boots to attract mode on the Batocera box (2026-12-20, EmulationStation launch); play not tested | not tested | attract mode (4:3 kept); its sound on the loader's /dev/dsp (130d95e5) (2026-12-20, Batocera box) |  |  | not in the test |  |
| `pink-panther` | Pink Panther Jewel Heist | rawthrills | boots to attract mode on the Batocera box (2026-12-20, EmulationStation launch); play not tested | not tested | attract mode (2026-12-20, Batocera box) |  |  | not in the test |  |
| `pirate-revenge` | Pirate Revenge | igspc | boots to attract mode on the Batocera box (2026-12-20, EmulationStation launch); play not tested | not tested | attract mode (4:3 kept); its sound on the loader's /dev/dsp (130d95e5) (2026-12-20, Batocera box) |  |  | not in the test |  |
| `police-trainer-2` | Police Trainer 2 | arcadepc | boots to attract mode on the Batocera box (2026-12-20, EmulationStation launch); play not tested | not tested | attract mode (4:3 kept) (2026-12-20, Batocera box) |  |  | not in the test |  |
| `power-truck` | Power Truck | igspc | boots to attract mode on the Batocera box (2026-12-20, EmulationStation launch); play not tested | not tested | attract mode (2026-12-20, Batocera box) |  |  | not in the test |  |
| `power-truck-s` | Power Truck S | igspc | boots to attract mode on the Batocera box (2026-12-20, EmulationStation launch); play not tested | not tested | attract mode (2026-12-20, Batocera box) |  |  | not in the test |  |
| `ph` | Primeval Hunt | lindbergh | not tested: no image on the roms share yet | not tested | no image to test |  |  | not in the test |  |
| `puck-off` | Puck Off | globalvr | fails on the Batocera box (2026-12-20): black screen, as with Batocera's linuxloader emulator | not tested | fail: black screen, the game running (2026-12-20, Batocera box) |  |  | not in the test |  |
| `r-tuned` | R-Tuned: Ultimate Street Racing | lindbergh | not tested: no image on the roms share yet | not tested | no image to test |  |  | not in the test |  |
| `rambo` | Rambo | lindbergh | not tested: no image on the roms share yet | not tested | no image to test |  |  | not in the test |  |
| `rambo-cn` | Rambo | lindbergh | not tested: no image on the roms share yet | not tested | no image to test |  |  | not in the test |  |
| `ring-riders` | Ring Riders | gaelco | boots to attract mode on the Batocera box (2026-12-20, EmulationStation launch); play not tested | not tested | attract mode (4:3 kept); fixed: its wait for its window's MapNotify (loader 508822b82) (2026-12-20, Batocera box) |  |  | not in the test |  |
| `rock-fever-4` | Rock Fever 4 | igspc | boots to attract mode on the Batocera box (2026-12-20, EmulationStation launch); play not tested | not tested | attract mode (4:3 kept); its sound on the loader's /dev/dsp; loader local patch (not in git) (2026-12-20, Batocera box) |  |  | not in the test |  |
| `rf5` | Rock Fever 5 | igspc | boots to attract mode on the Batocera box (2026-12-20, EmulationStation launch); play not tested | not tested | attract mode (4:3 kept); sound on the loader's /dev/dsp (130d95e5) (2026-12-20, Batocera box) |  |  | not in the test |  |
| `rockin-bowl-o-rama` | Rockin' Bowl-O-Rama | arcadepc | boots to attract mode on the Batocera box (2026-12-20, EmulationStation launch); play not tested | not tested | attract mode (4:3 kept) (2026-12-20, Batocera box) |  |  | not in the test |  |
| `scratch` | Scratch | igspc | boots to attract mode on the Batocera box (2026-12-20, EmulationStation launch); play not tested | not tested | attract mode; libmikmod.so.2 missing (its module music?) (2026-12-20, Batocera box) |  |  | not in the test |  |
| `seawolf` | Sea Wolf: The Next Mission | arcadepc | boots to attract mode on the Batocera box (2026-12-20, EmulationStation launch); play not tested | not tested | attract mode (2026-12-20, Batocera box) |  |  | not in the test |  |
| `mj4-rev-g` | SEGA Network Taisen Mahjong MJ4 | lindbergh | not tested: no image on the roms share yet | not tested | no image to test |  |  | not in the test |  |
| `mj4-evo` | SEGA Network Taisen Mahjong MJ4 Evolution | lindbergh | not tested: no image on the roms share yet | not tested | no image to test |  |  | not in the test |  |
| `srtv` | SEGA Race TV | lindbergh | not tested: no image on the roms share yet | not tested | no image to test |  |  | not in the test |  |
| `skycurser` | Skycurser | arcadepc | boots to attract mode on the Batocera box (2026-12-20, EmulationStation launch); play not tested | not tested | attract mode (2026-12-20, Batocera box) |  |  | not in the test |  |
| `space-invaders-frenzy` | Space Invaders Frenzy | rawthrills | boots to attract mode on the Batocera box (2026-12-20, EmulationStation launch); play not tested | not tested | attract mode (2026-12-20, Batocera box) |  |  | not in the test |  |
| `speed-driver` | Speed Driver | igspc | boots to attract mode on the Batocera box (2026-12-20, EmulationStation launch); play not tested | not tested | attract mode (4:3 kept) (2026-12-20, Batocera box) |  |  | not in the test |  |
| `speed-driver-2` | Speed Driver 2 | igspc | boots to attract mode on the Batocera box (2026-12-20, EmulationStation launch); play not tested | not tested | attract mode (2026-12-20, Batocera box) |  |  | not in the test |  |
| `speed-driver-3` | Speed Driver 3 | igspc | boots to attract mode on the Batocera box (2026-12-20, EmulationStation launch); play not tested | not tested | attract mode (2026-12-20, Batocera box) |  |  | not in the test |  |
| `speed-driver-4` | Speed Driver 4 | igspc | boots to attract mode on the Batocera box (2026-12-20, EmulationStation launch); play not tested | not tested | attract mode (2026-12-20, Batocera box) |  |  | not in the test |  |
| `speed-rider` | Speed Rider | igspc | boots to attract mode on the Batocera box (2026-12-20, EmulationStation launch); play not tested | not tested | attract mode (2026-12-20, Batocera box) |  |  | not in the test |  |
| `speed-rider-2` | Speed Rider 2 | igspc | boots to attract mode on the Batocera box (2026-12-20, EmulationStation launch); play not tested | not tested | attract mode (2026-12-20, Batocera box) |  |  | not in the test |  |
| `spongebob-bowling` | SpongeBob SquarePants Bikini Bottom Bowling | rawthrills | boots to attract mode on the Batocera box (2026-12-20, EmulationStation launch); play not tested | not tested | attract mode (2026-12-20, Batocera box) |  |  | not in the test |  |
| `star-trek-voyager` | Star Trek: Voyager | arcadepc | boots to attract mode on the Batocera box (2026-12-20, EmulationStation launch); play not tested | not tested | attract mode (4:3 kept) (2026-12-20, Batocera box) |  |  | not in the test |  |
| `super-bikes-3` | Super Bikes 3 | rawthrills | boots to attract mode on the Batocera box (2026-12-20, EmulationStation launch); play not tested | not tested | attract mode (2026-12-20, Batocera box) |  |  | not in the test |  |
| `tanktanktank` | Tank! Tank! Tank! | namcoes3 | boots to attract mode on the Batocera box (2026-12-20, EmulationStation launch); play not tested | not tested | attract mode (2026-12-20, Batocera box) |  |  | not in the test |  |
| `target-terror-gold` | Target: Terror Gold | rawthrills | boots to attract mode on the Batocera box (2026-12-20, EmulationStation launch); play not tested | not tested | attract mode (4:3 kept) (2026-12-20, Batocera box) |  |  | not in the test |  |
| `temple-run` | Temple Run | arcadepc | boots to attract mode on the Batocera box (2026-12-20, EmulationStation launch); play not tested | not tested | attract mode; portrait, turned (FBSD_ROTATE) (2026-12-20, Batocera box) |  |  | not in the test |  |
| `terminator-salvation` | Terminator Salvation | rawthrills | boots to attract mode on the Batocera box (2026-12-20, EmulationStation launch); play not tested | not tested | attract mode (2026-12-20, Batocera box) |  |  | not in the test |  |
| `the-act` | The Act | arcadepc | boots to attract mode on the Batocera box (2026-12-20, EmulationStation launch); play not tested | not tested | attract mode (4:3 kept) (2026-12-20, Batocera box) |  |  | not in the test |  |
| `hod4-rev-a` | The House of the Dead 4 Rev A | lindbergh | not tested: no image on the roms share yet | not tested | no image to test |  |  | not in the test |  |
| `hod4-rev-b` | The House of the Dead 4 Rev B | lindbergh | not tested: no image on the roms share yet | not tested | no image to test |  |  | not in the test |  |
| `hod4-rev-c` | The House of the Dead 4 Rev C | lindbergh | not tested: no image on the roms share yet | not tested | no image to test |  |  | not in the test |  |
| `hod4-sp` | The House of the Dead 4 Special | lindbergh | not tested: no image on the roms share yet | not tested | no image to test |  |  | not in the test |  |
| `hod4-sp-rev-b` | The House of the Dead 4 Special Rev B | lindbergh | not tested: no image on the roms share yet | not tested | no image to test |  |  | not in the test |  |
| `walking-dead` | The Walking Dead | rawthrills | boots to attract mode on the Batocera box (2026-12-20, EmulationStation launch); play not tested | not tested | attract mode (2026-12-20, Batocera box) |  |  | not in the test |  |
| `tippin-bloks` | Tippin' Bloks | rawthrills | boots to attract mode on the Batocera box (2026-12-20, EmulationStation launch); play not tested | not tested | attract mode (2026-12-20, Batocera box) |  |  | not in the test |  |
| `tokyo-cop` | Tokyo Cop | gaelco | boots to attract mode on the Batocera box (2026-12-20, EmulationStation launch); play not tested | not tested | attract mode (4:3 kept) (2026-12-20, Batocera box) |  |  | not in the test |  |
| `2spicy` | Too Spicy | lindbergh | not tested: no image on the roms share yet | not tested | no image to test |  |  | not in the test |  |
| `tux-racer` | Tux Racer | arcadepc | boots to attract mode on the Batocera box (2026-12-20, EmulationStation launch); play not tested | not tested | attract mode (4:3 kept) (2026-12-20, Batocera box) |  |  | not in the test |  |
| `vibraphone` | Vibraphone | igspc | boots to attract mode on the Batocera box (2026-12-20, EmulationStation launch); play not tested | not tested | attract mode (2026-12-20, Batocera box) |  |  | not in the test |  |
| `vf5` | Virtua Fighter 5 | lindbergh | not tested: no image on the roms share yet | not tested | no image to test |  |  | not in the test |  |
| `vf5-exp` | Virtua Fighter 5 Export | lindbergh | not tested: no image on the roms share yet | not tested | no image to test |  |  | not in the test |  |
| `vf5-fs-rev-a` | Virtua Fighter 5 Final Showdown REV A | lindbergh | not tested: no image on the roms share yet | not tested | no image to test |  |  | not in the test |  |
| `vf5-fs-rev-b` | Virtua Fighter 5 Final Showdown REV B | lindbergh | not tested: no image on the roms share yet | not tested | no image to test |  |  | not in the test |  |
| `vf5-fs-rev-b-6000` | Virtua Fighter 5 Final Showdown REV B ver 6.0000 | lindbergh | not tested: no image on the roms share yet | not tested | no image to test |  |  | not in the test |  |
| `vf5-r` | Virtua Fighter 5 R | lindbergh | not tested: no image on the roms share yet | not tested | no image to test |  |  | not in the test |  |
| `vf5-r-rev-d` | Virtua Fighter 5 R Rev D | lindbergh | not tested: no image on the roms share yet | not tested | no image to test |  |  | not in the test |  |
| `vf5-r-rev-g` | Virtua Fighter 5 R Rev G | lindbergh | not tested: no image on the roms share yet | not tested | no image to test |  |  | not in the test |  |
| `vf5-rev-a` | Virtua Fighter 5 Rev A | lindbergh | not tested: no image on the roms share yet | not tested | no image to test |  |  | not in the test |  |
| `vf5-rev-b` | Virtua Fighter 5 Rev B | lindbergh | not tested: no image on the roms share yet | not tested | no image to test |  |  | not in the test |  |
| `vf5-rev-e` | Virtua Fighter 5 Rev E (Public Version C) | lindbergh | not tested: no image on the roms share yet | not tested | no image to test |  |  | not in the test |  |
| `vt3` | Virtua Tennis 3 | lindbergh | not tested: no image on the roms share yet | not tested | no image to test |  |  | not in the test |  |
| `vt3-rev-a` | Virtua Tennis 3 Rev A | lindbergh | not tested: no image on the roms share yet | not tested | no image to test |  |  | not in the test |  |
| `vt3-rev-b` | Virtua Tennis 3 Rev B | lindbergh | not tested: no image on the roms share yet | not tested | no image to test |  |  | not in the test |  |
| `vt3-rev-c` | Virtua Tennis 3 Rev C | lindbergh | not tested: no image on the roms share yet | not tested | no image to test |  |  | not in the test |  |
| `wmmt3` | Wangan Midnight Maximum Tune 3 | namcoes3 | boots to attract mode on the Batocera box (2026-12-20, EmulationStation launch); play not tested | not tested | attract mode; fixed: SIGALRM kept from the loader's threads (2026-12-20, Batocera box) |  |  | not in the test |  |
| `wmmt3dxp` | Wangan Midnight Maximum Tune 3DX+ | namcoes3 | boots to attract mode on the Batocera box (2026-12-20, EmulationStation launch); play not tested | not tested | attract mode; fixed: SIGALRM kept from the loader's threads (2026-12-20, Batocera box) |  |  | not in the test |  |
| `wmmt4` | Wangan Midnight Maximum Tune 4 | namcoes3 | boots to attract mode on the Batocera box (2026-12-20, EmulationStation launch); play not tested | not tested | attract mode (2026-12-20, Batocera box) |  |  | not in the test |  |
| `wmmt5dxp` | Wangan Midnight Maximum Tune 5DX+ | namcoes3 | boots to attract mode on the Batocera box (2026-12-20, EmulationStation launch); play not tested | not tested | attract mode (2026-12-20, Batocera box) |  |  | not in the test |  |
| `we-dancing-online-2` | We Dancing Online 2 | igspc | boots to attract mode on the Batocera box (2026-12-20, EmulationStation launch); play not tested | not tested | attract mode (2026-12-20, Batocera box) |  |  | not in the test |  |
| `wheel-of-fortune` | Wheel of Fortune | rawthrills | boots to attract mode on the Batocera box (2026-12-20, EmulationStation launch); play not tested | not tested | attract mode (2026-12-20, Batocera box) |  |  | not in the test |  |
| `worlds-largest-pacman` | World's Largest Pac-Man | rawthrills | boots to attract mode on the Batocera box (2026-12-20, EmulationStation launch); play not tested | not tested | attract mode (2026-12-20, Batocera box) |  |  | not in the test |  |
<!-- GAMELIST END -->

## Thanks

Thanks to tovarichtch (https://github.com/tovarichtch/) for a prototype of light gun input over
TCP: it gave the idea of this loader's input design, read on the Linux side and forwarded over
TCP to the game in Wine.

Thanks to these projects, used as documentation and implementation references:

* Loaders and I/O
  * spice2x (Konami e-Amusement loader: ACIO devices, AVS, per-game hooks): https://github.com/spice2x/spice2x.github.io
  * bananatools (Bandai Namco ES3: AMCUS, Banapass reader, NA-JV): https://gitea.tendokyu.moe/TeamTofuShop/bananatools
  * segatools (Sega ALLS / Nu / RingEdge: keychip, Aime reader, JVS): https://gitea.tendokyu.moe/TeamTofuShop/segatools
  * taitools (Taito Type X3 / NESiCAxLive): https://gitea.tendokyu.moe/TeamTofuShop/taitools
  * DemulShooter (light gun games): https://github.com/argonlefou/DemulShooter
  * FFBArcadePlugin (force feedback): https://github.com/Boomslangnz/FFBArcadePlugin
  * windowsloader (Sega servo board force feedback, cross-PC cabinet link): https://github.com/njz3/windowsloader
  * OpenBanapassW5P (Banapass for Wangan Midnight Maximum Tune 5): https://github.com/kritbualad/OpenBanapassW5P
* Game servers
  * ARTEMiS (ALL.Net server and per-title game servers): https://gitea.tendokyu.moe/Hay1tsme/artemis
  * AquaDX: https://github.com/MewoLab/AquaDX
  * OIAS: https://github.com/OtogameLab/OIAS
  * Bayshore (Wangan Midnight Maximum Tune servers): https://github.com/ProjectAsakura/Bayshore
    and its forks https://github.com/shiroikitsu8/Bayshore_legacy,
    https://github.com/kritbualad/Bayshore_WM5DX-PLUS, https://github.com/shadany7824/Bayshore_5,
    https://github.com/RumiHasegawa/Bayshore_WM5, https://github.com/anthonyng43/Bayshore_6r,
    https://github.com/JoeKoh27/Bayshore_6RR
  * FakeNesicaService (NESiCAxLive services): https://github.com/ArcadeMachinist/FakeNesicaService
  * GC-local-server-rewrite (NESiCA card server): https://github.com/asesidaa/GC-local-server-rewrite
  * Asphyxia CORE and its plugins (e-Amusement): https://github.com/asphyxia-core/core,
    https://github.com/asphyxia-core/plugins
  * bemaniutils (e-Amusement): https://github.com/DragonMinded/bemaniutils
  * hiiragi (e-Amusement): https://github.com/nennneko5787/hiiragi
  * IaSoC e-Amusement server: https://github.com/IaSoC/iasoc-eamusement-server
* Game data
  * MKDX-Unlocked-Profile (Mario Kart Arcade GP DX): https://github.com/Harmmmm/MKDX-Unlocked-Profile
  * injustice-arcade-cards (Injustice arcade): https://github.com/CB9001/injustice-arcade-cards
* Runtime
  * Wine: https://www.winehq.org
  * GE-Proton: https://github.com/GloriousEggroll/proton-ge-custom
  * DXVK: https://github.com/doitsujin/dxvk
  * gamescope: https://github.com/ValveSoftware/gamescope
  * dgVoodoo2: https://dege.freeweb.hu/dgVoodoo2/
  * ReShade: https://reshade.me

