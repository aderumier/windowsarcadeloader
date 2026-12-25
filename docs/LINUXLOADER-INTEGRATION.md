# Linux loader games in the launcher

Goal: run the Linux loader's games (Lindbergh, Raw Thrills, IGS, Namco N2/ES1, Global VR,
FreeBSD...: `~/code/linuxloader`, branch `rawthrills-windows`) from this launcher, with the
launcher's whole front: profiles, GUI, options, SquashFS images, and above all its input
(pads, keyboard panel, wheels, guns, players' priority, pad layout, touch) and outputs (force
feedback, network outputs). The Linux loader keeps the game side: ELF loading, its hooks, the
emulated boards (JVS, drive board, RIO...), graphics and sound.

The two stay separate programs: the launcher starts `linuxloader`, both talk over the same TCP
protocol as the Windows payloads (`crates/protocol`, port `TCP_PORT`). No code is shared or
copied between the projects (this one is GPL-3.0, the Linux loader CC BY-NC-SA 4.0).

```text
 launcher (Rust)                                linuxloader (C)
 ┌───────────────────────────┐   TCP 127.0.0.1  ┌──────────────────────────────┐
 │ profiles / GUI / squashfs │   TCP_PORT       │ tcpInput.c (INPUT_MODE = 3)   │
 │ input::Hub ──► Server ────┼── Input frames ─►│  frame ─► LogicalAction ─►   │
 │                           │   Touch          │  JVSIO / desktopInput facade  │
 │ ffb / net outputs ◄───────┼── Output, Named ◄│  evdevFfb*, sdlFfb*, GPO lamps│
 └───────────────────────────┘                  └──────────────────────────────┘
```

## Launcher side

1. **Shared session loop** (`session.rs`): the input/output loop of `run()` (input hub, server,
   touch, focus, script, outputs, network outputs, exit, relaunch, crash check), apart from
   how a game is stopped, killed or started again (a `Host`: Wine's `wineserver -k`, or the
   Linux loader's process group). Wine launches behave exactly as before.
2. **Linux loader launch** (`linuxloader.rs`): a profile of system `linuxloader`
   (`systemprofiles/linuxloader/<game>.yaml`) runs without Wine:
   * the dump's `<game>.linuxloader` file (instead of `.windowsloader`, same format) names the
     game's ELF, relative to the dump root: the launcher's dump, image and GUI code reads both;
   * `linuxloader:` profile section: `bin` (the Linux loader, relative to the root;
     `.exe` added on Windows), `run_dir` (where the launcher writes the generated
     configuration), `args` (more Linux loader arguments: `-t` test mode...), `ini`
     (`Section: {KEY: value}`, `{VAR}` from `env` and `{screen_width}`...: the GUI's options);
   * the launcher writes `<run_dir>/<game><instance>/linuxloader.ini` (the profile's `ini`, with
     `[Input] INPUT_MODE = 3`: the launcher's input) and starts
     `linuxloader [args] -c <ini> -g <ELF folder> <ELF name>` from the ELF's folder (as
     Batocera's generator, `-g`), with `TCP_PORT`, `TCP_MAP` and
     the profile's `env` (not the launcher's `WAL_*` options: they fill the ini), in gamescope
     when the profile asks, in its own process group;
   * a game with its own `command` (the FreeBSD games' runner) can name another one for Windows,
     `windows_command` (`[]`: the Linux loader, whose Windows build runs the FreeBSD games itself
     and hands the 64-bit ones to `linuxloader64.exe` beside it);
   * `--dry-run` prints the environment, the configuration and the command.
3. **Outputs**: the Linux loader's force feedback arrives as `FFB_CONSTANT` / `FFB_SPRING` /
   `FFB_DAMPER` / `FFB_VIBRATION` (`Output`), lamps and recoil as `Named` (MAME names): the
   session loop plays them like a payload's.
4. Still to do, from Batocera's generator (rgs `generators/linuxloader/linuxloaderGenerator.py`):
   the per-game library path (`LD_LIBRARY_PATH`: the dump's `lib/`, `lib_extra/`, `libso/`,
   the IGS games' own folders first, Batocera's `/lib32` ones), its own commands (Counter
   Strike NEO's `hlds_amd`, Temple Run's and Sea Wolf's FreeBSD players), Police Trainer 2's
   sound daemon mode fixed.
5. Later: per-system Linux loader profiles (`lindbergh`, `rawthrills-linux`...) if their saves
   or GUI grouping need it; relaunch requests; split screen.

### The images

The roms share's Linux loader images (arcadepc, gaelco, globalvr, igspc, namcoes3,
rawthrills; none in lindbergh) carry `<id>.linuxloader` at their root since 2026-12-19,
appended (`mksquashfs <marker> <image>` with the root's mode, owner and time kept): 96
images. Its ELF is the one Batocera's generator and the Linux loader pick: the generator's
folder (`game/`, `pm/`, `System/`, `decaf/bin`, Gaelco's `salidas`...), then the Linux loader's
first known file name there (`games[]`, `findGameElf`; of several, the one its Raw Thrills
table knows: Space Invaders Frenzy's and World's Largest Pac-Man's `game_dump.exec`, Doodle
Jump's `game`). The five encrypted IGS dumps (Full Attack, Ocean King, Poseidon, Soul of Gun,
West Trip) have none: no game to run.

`systemprofiles/exe-index.yaml` has their ELFs too (`arcade-loader exe-index` over those
folders: the file each `.linuxloader` names, its size and MD5): the GUI's scan recognises a
Linux loader dump folder without its `.linuxloader` and writes it.

## Linux loader side

1. `INPUT_MODE = 3` (TCP input): `input/tcpInput.c`, a thread connected to `127.0.0.1:$TCP_PORT`
   (Hello, then Input/Touch frames; Output/Named sent back).
2. Frame to `LogicalAction` per player (virtual stick bits and axes), then their own dispatch
   (`addActionToDirtyList` → `processChangedActions` → JVS): the games' `remapPerGame` keep
   working. Coins on the button's press (`incrementCoin`), guns from `lx`/`ly` scaled to
   `gunXMax`/`gunYMax`, pedals from `accel`/`brake`. The mapping is the profile's
   `native_map`, in `TCP_MAP` (`b1=Trigger,lx=GunX,up=none`): see *Mapping* below.
3. `common/desktopInput.c` answers from the same frame in that mode (`desktopInputState`,
   `desktopKeyboardState`, `desktopGamepadAxis`, `desktopWheelAxes`, pointer buttons...): the
   ~15 modules reading it need no change.
4. No real device opened in that mode: no SDL joysticks, evdev, X key map or pointer reads, no
   Esc / Alt+F4 quit (the launcher ends the game).
5. `evdevFfbConstant/Spring/Damper/Vibration` and `sdlFfb*` → `Output` messages (float to
   ±10000); `setJVSGpoHandler` lamps and gun recoil → `Named`.
6. Game by game, the modules reading devices themselves (about 40 files): the games' SDL
   event hooks (`rtSdl.c`, Unity, the g7 binders, `mcocBinder`, `sb3Plugins`), the X11 bridges
   (`x11Bridge.c`, `graphicsBridge.cpp`, `win64/x11win.c`), Cecropia, Paokai, IGS A27/SD2/SD3,
   and the force feedback called from games (WMMT4/5, `namcoFfb`, N2 Kickback, Nitro Trucks,
   `rtMgpFfb`).

## Mapping (`TCP_MAP`)

`<virtual>=<action>` pairs: a virtual stick input (`up` ... `b8`, `start`, `coin`, `service`,
`test`, `card`, `lx` `ly` `rx` `ry` `accel` `brake`) and the Linux loader's action, by its
`controls.ini` name (`gActionNameMap`: `Button1`, `Steer`, `GunX`, `Trigger`, `Flying_X`,
`ButtonReach`...).

* Inputs absent from `TCP_MAP`: `up`/`down`/`left`/`right` → `Up`/`Down`/`Left`/`Right`,
  `b1`..`b8` → `Button1`..`Button8`, `start` → `Start`, `coin` → `Coin`, `service` →
  `Service`, `test` → `Test`. `none`: the input does nothing.
* The virtual player's own action (P2's `b1=Trigger`: `P2_Trigger`), except for an action the
  game type's default bindings give to one player only (driving `GearUp`/`GearDown`/`Boost`
  on P2, `ViewChange` on P1; flying, `Test`): that player's, whichever virtual player presses.
* `Pedal`: `PedalLeft` for player 1, `PedalRight` for player 2 (Too Spicy's two pedals).
* An analog input to a digital action (`accel=Throttle_Accelerate`): pressed past half travel.

The profiles (`systemprofiles/linuxloader/`, 161 games: the Linux loader's table without its
test and Segaboot builds, and the share's games it lacks: Halo, Centipede Chaos, Nitro
Trucks, Minecraft Dungeons, Contest of Champions, Nerf, Super Bikes 3, Temple Run, Sea Wolf,
Rock Fever 4, Cruis'n Blast 2.31) were written by game type from its `gameData.c` table and its
default bindings; their labels and the per-game details (VF5's buttons, the Raw Thrills and
IGS panels) are refined as each game is tested.

## Order

1. Launcher: session loop shared, `linuxloader` launch, dry run. *(done 2026-12-19, 22343859 + e0e7d9c4: tested with a stub loader, Hello + input frames received, stop kills its group)*
2. Game profiles: one per working game, by type (driving, gun, flight, panel, mahjong / quiz
   touchscreen), common free play and crosshair options. *(done 2026-12-19)*
3. Linux loader: `tcpInput.c` + `desktopInput` facade + force feedback outputs.
4. First games: one JVS-only Lindbergh game, then a simple Raw Thrills `desktopInput` game.
5. Then the games with their own SDL / X input, one at a time.
