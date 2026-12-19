# Linux loader games in the launcher

Goal: run the Linux loader's games (Lindbergh, Raw Thrills, IGS, Namco N2/ES1, Global VR,
FreeBSD...: `~/code/linuxloader`, branch `rawthrills-windows`) from this launcher, with the
launcher's whole front: profiles, GUI, options, SquashFS images, and above all its input
(pads, keyboard panel, wheels, guns, players' priority, pad layout, touch) and outputs (force
feedback, network outputs). The Linux loader keeps the game side: ELF loading, its hooks, the
emulated boards (JVS, drive board, RIO...), graphics and sound.

The two stay separate programs: the launcher starts `linuxloader`, both talk over the same TCP
protocol as the Windows payloads (`crates/protocol`, port `WAL_PORT`). No code is shared or
copied between the projects (this one is GPL-3.0, the Linux loader CC BY-NC-SA 4.0).

```text
 launcher (Rust)                                linuxloader (C)
 ┌───────────────────────────┐   TCP 127.0.0.1  ┌──────────────────────────────┐
 │ profiles / GUI / squashfs │   WAL_PORT       │ walInput.c (INPUT_MODE = 3)   │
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
   * the dump's `.windowsloader` file names the game's ELF (or its starter), as for the Windows
     games: the launcher's dump, image and GUI code is unchanged;
   * `linuxloader:` profile section: `bin` (the Linux loader, relative to the root;
     `.exe` added on Windows), `run_dir` (where the launcher writes the generated
     configuration), `args` (more Linux loader arguments: `-t` test mode...), `ini`
     (`Section: {KEY: value}`, `{VAR}` from `env` and `{screen_width}`...: the GUI's options);
   * the launcher writes `<run_dir>/<game><instance>/linuxloader.ini` (the profile's `ini`, with
     `[Input] INPUT_MODE = 3`: the launcher's input) and starts
     `linuxloader <exe> -c <ini> [args]` from the executable's folder (the full ELF path,
     not `-g`: `-g` refuses paths with spaces), with `WAL_PORT`, `WAL_GAME_ID`, `WAL_LOG` and
     the profile's `env`, in gamescope when the profile asks, in its own process group;
   * `--dry-run` prints the environment, the configuration and the command.
3. **Outputs**: the Linux loader's force feedback arrives as `FFB_CONSTANT` / `FFB_SPRING` /
   `FFB_DAMPER` / `FFB_VIBRATION` (`Output`), lamps and recoil as `Named` (MAME names): the
   session loop plays them like a payload's.
4. Later: per-system Linux loader profiles (`lindbergh`, `rawthrills-linux`...) if their saves
   or GUI grouping need it; relaunch requests; split screen.

## Linux loader side

1. `INPUT_MODE = 3` (WAL): `input/walInput.c`, a thread connected to `127.0.0.1:$WAL_PORT`
   (Hello, then Input/Touch frames; Output/Named sent back).
2. Frame to `LogicalAction` per player (virtual stick bits and axes), then their own dispatch
   (`addActionToDirtyList` → `processChangedActions` → JVS): the games' `remapPerGame` keep
   working. Coins on the button's press (`incrementCoin`), guns from `lx`/`ly` scaled to
   `gunXMax`/`gunYMax`, pedals from `accel`/`brake`.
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

## Order

1. Launcher: session loop shared, `linuxloader` launch, dry run. *(done 2026-12-19, not committed: tested with a stub loader, Hello + input frames received, stop kills its group)*
2. Linux loader: `walInput.c` + `desktopInput` facade + force feedback outputs.
3. First games: one JVS-only Lindbergh game, then a simple Raw Thrills `desktopInput` game.
4. Then the games with their own SDL / X input, one at a time.
