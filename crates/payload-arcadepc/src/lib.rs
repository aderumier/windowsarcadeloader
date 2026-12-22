//! Arcade PC payload: PC-based arcade games without a cabinet I/O API of their own to replace.
//!
//! Galaxy Rangers (`WXR.exe`, Unity 2019.4, Mono): the dump's `Assembly-CSharp.dll` is a
//! community build whose `ArcadeControls` class replaces the cabinet's camera guns and serial
//! I/O board with `Controls.ini`: each player aims with an XInput pad's left stick as an
//! absolute screen position (or a raw mouse), shoots with its right trigger, and the operator
//! menu is on the keyboard (`F2`, arrows). The payload is that `xinput1_3.dll` (the class's
//! `DllImport`):
//!
//! * `pads.rs`: four connected pads built from the virtual sticks: the gun position on the left
//!   stick, the trigger, reload, weapon change, start and coin buttons.
//! * `payload-common`'s `input_filter`: the real keyboard and mouse never reach the game
//!   (Unity's window messages and raw input, the class's `GetAsyncKeyState` polling); the
//!   operator keys it polls come from the virtual sticks.
//!
//! Unity loads `xinput1_4.dll` first: the profile disables it, so Unity loads this payload at
//! start too (its own XInput pads are ours) and the filters are in place before the first frame.
//!
//! Top Gun (`WAL_ARCADEPC_BOARD=syfire`): `topgun.rs` emulates its dongle and its serial I/O
//! board (coins, keys, the camera gun's shots); no pads, no keyboard.
//!
//! Happy Water Sprite II (`WAL_ARCADEPC_BOARD=commking`): `commking.rs` emulates its I/O board,
//! HASP dongle and registration.
//!
//! Mech Tornado (`WAL_ARCADEPC_BOARD=gameport`): `gameport.rs` is its I/O DLL's C API.
//! Mech Dinosaur, Wisdom Zombies (`WAL_ARCADEPC_BOARD=jxboard`): `jxboard.rs` emulates their
//! COM1 I/O board. Top Gun 2 (`WAL_ARCADEPC_BOARD=jxcamera`): the same board, its SoftKey
//! dongle (`softkey.rs`) and its camera guns (`jxcamera.rs`).
//!
//! Skull of Shadow (`WAL_ARCADEPC_BOARD=boys`): `boys.rs` emulates its USB board and its gun
//! camera.
//!
//! Bullseye Crack Shot (`WAL_ARCADEPC_BOARD=bullseye`): `bullseye.rs` plays its keyboard and
//! mouse mode with the gun.
//!
//! Zombie Crisis (`WAL_ARCADEPC_BOARD=zombiecrisis`): `zombiecrisis.rs` is its `GamePort.dll`
//! (`GetInstance`'s object).
//!
//! Polar Wars (`WAL_ARCADEPC_BOARD=unrealio`, x86 build): `unrealio.rs` is its `UnrealHid.dll`
//! (the UnrealIO USB board's frames: keys, coins, the guns' aim, tickets).
//!
//! Frenzy Express (`WAL_ARCADEPC_BOARD=xio`, x86 build): `xio.rs` is its `xio.dll` (the
//! handlebar, brake, pedals and keys).
//!
//! Hog Wild (`WAL_ARCADEPC_BOARD=interface`, x86 build): `interface.rs` is its `Interface.dll`
//! (the original library's calls forwarded, its parallel port board emulated).
//!
//! Wasteland Racers 2071 (`WAL_ARCADEPC_BOARD=sdc2`, x86 build): `sdc2.rs` is its `SDC2.dll`
//! (the force feedback wheel board: wheel, pedals, buttons). Its cabinets on other PCs
//! (`WAL_LINK`): the host elected by UDP broadcasts on 2070 (the lowest address hosts), the race
//! in DirectPlay 8 (the profile's Microsoft dpnet), joined by the host's PC name: linked, the
//! election's address is 255.255.255.255 again (alone, the profile's 127.0.0.1), its PC name its
//! address and DirectPlay's sockets the link's.
//!
//! Pigs Might Fly (`WAL_ARCADEPC_BOARD=gamewax`, x86 build): `gamewax.rs` emulates its USB board
//! and overrides its settings (no Shell).
//!
//! Space Warp 66 (`WAL_ARCADEPC_BOARD=spacewarp`): `spacewarp.rs` emulates its two serial boards
//! (coins, the spinner: mouse, stick or keys) and answers its Linux commands.
//!
//! Burning Striker (`WAL_ARCADEPC_BOARD=eolith`, x86 build): `eolith.rs` emulates its COM1 board
//! and hands it its protection's key.
//!
//! Come on Baby! and Come On Baby! 2 (`WAL_ARCADEPC_BOARD=comeonbaby`, x86 build):
//! `comeonbaby.rs` is their parallel port board's reader.
//!
//! Xtom 3D (`WAL_ARCADEPC_BOARD=dosbox`, x86 build, a Glide DOSBox): `dosbox.rs` is DOSBox's
//! SDL keyboard (the virtual sticks' keys) and gives the guest's Glide a window of its own;
//! `music.rs` plays the dump's soundtrack (its sound board is not emulated).
//!
//! Robin Hood (`WAL_ARCADEPC_BOARD=robinhood`, x86 build): `robinhood.rs` emulates its serial
//! board (keys, coins, tickets); its crossbow is the common DirectInput joystick.
//!
//! Shell Game (`WAL_ARCADEPC_BOARD=shellgame`, x86 build): `shellgame.rs` emulates its serial
//! board (the three buttons, coins, tickets), the same engine as Robin Hood.
//!
//! Bounty Hunter (`WAL_ARCADEPC_BOARD=bountyhunter`, x86 build): `bountyhunter.rs` emulates its
//! COM1 board (the pads, coins), replaces its leak-tracking allocator and sets free play.
//!
//! Friction (`WAL_ARCADEPC_BOARD=vsioboard`, x86 build): `vsioboard.rs` is its gun board's
//! `vsIOBoard.dll` (the guns, coins, start and service buttons, through the game's listener); the
//! common crosshair option draws the guns (Direct3D 9).
//!
//! Pop Moto (`WAL_ARCADEPC_BOARD=popmoto`, x86 build): `popmoto.rs` is its `USB_board.dll` (the
//! handlebar, throttle lever, keys, coins) and patches its engine's scripts as the community one.
//!
//! Powerboat GT (`WAL_ARCADEPC_BOARD=powerboat`, x86 build): `powerboat.rs` is its
//! `MemAPI32.dll` (the shared memory its cabinet interface and motion seat programs wrote: the
//! wheel, throttle, buttons, credits, the start / continue / race start handshakes).
//!
//! Senninha GP (`WAL_ARCADEPC_BOARD=senninha`, x86 build): `senninha.rs` is its `s_input.dll`
//! (the wheel, pedals, switches) in each of its engine programs.
//!
//! Monsterous (`WAL_ARCADEPC_BOARD=monsterous`, x86 build): `monsterous.rs` plays its desktop
//! mode (the coin targets aimed with the stick and fired, coins, the operator switches), drops
//! SDL's real input events and stretches its picture.
//!
//! Monster Eye 5D (`WAL_ARCADEPC_BOARD=monstereye`, x86 build): `monstereye.rs` answers the
//! Unity game's I/O plugins through Mono (HunterIO guns, coins and outputs, LightBoardIO,
//! A36Controller, the motionlib dual camera: a motion is the action button).
//!
//! Afterlife Arcade (`WAL_ARCADEPC_BOARD=afterlife`): `afterlife.rs` gives the PC game two full
//! XInput pads (sticks, triggers, buttons; the mouse turns the view) and a coin-op title through
//! Mono (credits, the PC menu and pause menu never opened).
//!
//! Allied Tank Attack (`WAL_ARCADEPC_BOARD=tankattack`, x86 build): `tankattack.rs` takes the
//! game's I/O layer over in Mono (the cabinet's `MemAPI32.dll` registers, `VectorUtility.dll`, the
//! I/O program: controls, coins and credits, starts and continues).
//!
//! Dinosaur Era (`WAL_ARCADEPC_BOARD=dinosaurera`, x86 build): `dinosaurera.rs` takes the
//! removed PC mod's calls out of the game's IL, emulates its `TOPUSB.dll` board (coins, starts,
//! the operator's keys, outputs) and gives the guns' aim and triggers.
//!
//! Dinosaur Era X-Treme (`WAL_ARCADEPC_BOARD=dinosaurerax`, x86 build): `dinosaurerax.rs`
//! emulates its board search (`BoysUSB.dll`) and its `TOPUSB.dll` board (coins, starts, the
//! guns' potentiometers, the operator's keys, outputs), the triggers (the game's debug keys) and
//! its free play; the dump's `Assembly-CSharp.dll` is the game's own (the PC mod removed).
//!
//! Master Sniper (`WAL_ARCADEPC_BOARD=mastersniper`, x86 build): `mastersniper.rs` takes the
//! community mod's calls out of the game's IL and feeds the game's own key controller and gun
//! positions (two guns, starts, coins, the operator's keys), its licence off, free play.
//!
//! Zombie Land (`WAL_ARCADEPC_BOARD=zombieland`, x86 build): `zombieland.rs` feeds its community
//! package's TCP input bridge (four guns, start, coin, the operator's keys) and writes its
//! display settings.
//!
//! Subway Surfers Arcade (`WAL_ARCADEPC_BOARD=subway`): `subway.rs` posts its cabinet's keys and
//! the hoverboard's double tap, and is its lamps' silent Arduino.
//!
//! Extreme Off Road (`WAL_ARCADEPC_BOARD=extremeoffroad`): `extremeoffroad.rs` is its COM1
//! board's `cncommwrapper.dll` (the wheel, pedals, switches, coins) and sets free play.
//!
//! Fix-It Felix Jr. (`WAL_ARCADEPC_BOARD=felix`, x86 build): `felix.rs` posts its keys, fits its
//! window's zoom to the screen and sets free play.
//!
//! In The Groove 2 (`WAL_ARCADEPC_BOARD=itg`, x86 build): `itg.rs` is its DirectInput keyboard
//! (both players' dance pads and menu buttons) and sets its preferences (free play, window).
//!
//! Galaxian 3, Michael Jackson's Scramble Training, P's Attack (`WAL_ARCADEPC_BOARD=mame`, the
//! dumps' `mame.exe`): `mame.rs` is MAME's raw input devices (a keyboard and the players' guns,
//! from the virtual sticks) and its crosshairs option.
//!
//! Akuma Mortis Immortal (`WAL_ARCADEPC_BOARD=ngun`, x86 build): `ngun.rs` is its parallel port
//! gun board (`inpout32.dll`'s `Inp32` / `Out32`); the common crosshair option draws the guns
//! (Direct3D 9).
//!
//! Dream Hunting (`WAL_ARCADEPC_BOARD=dreamhunting`, x86 build): `dreamhunting.rs` is its COM1
//! gun board (gun position, trigger, joystick, coins, test).
//!
//! Bug Busters (`WAL_ARCADEPC_BOARD=bugbusters`, x86 build): `bugbusters.rs` writes its guns and
//! its I/O board's switches into the game; the game draws its own pointers.
//!
//! Hydro Thunder, Offroad Thunder (`WAL_ARCADEPC_BOARD=vcthunder`, x86 build): `vcthunder.rs`
//! feeds the VCThunder runtime's keys and its DirectInput wheel, and sets free play.
//!
//! DCOP (`WAL_ARCADEPC_BOARD=dcop`): `dcop.rs` plays its mouse with the gun and patches the
//! unmodified game through Mono (Arduino ports, outputs, saves, cursor, resolution).
//!
//! Ballistics (`WAL_ARCADEPC_BOARD=ballistics`, x86 build): `ballistics.rs` posts its coin
//! program's coin messages, accepts its display settings dialog and sets free play; its
//! cabinet's GameFrame is the common DirectInput wheel (as a joystick of that name).
//!
//! Arctic Thunder, Ultimate Arctic Thunder (`WAL_ARCADEPC_BOARD=arcticthunder`, x86 build): `arcticthunder.rs` is the
//! cabinet's coin and security manager (`wincsm.exe`) that `goose.dll` reads and writes: the
//! switches, the handlebar and throttle, the credits; and the same for its operator diagnostics
//! (`diag.exe`, started by the test button through the launcher).
//!
//! The House of the Dead 2: Remake (`WAL_ARCADEPC_BOARD=hotd2`, x64 build): `hotd2.rs` plays
//! player 1's mouse with the gun, player 2 on a pad, and puts the crosshairs on the guns (Mono).
//!
//! The House of the Dead: Remake (`WAL_ARCADEPC_BOARD=hotdr`, x64 build): `hotdr.rs` loads our
//! arcade mode (`WAL.HotdArcade.dll`, C#) into the game's Mono, gives it both guns and its
//! settings, posts its keys and sends its outputs.
//!
//! The House of the Dead: Overkill (`WAL_ARCADEPC_BOARD=hotdo`, x86 build): `hotdo.rs` plays its
//! mouse (the cursor, DirectInput's buttons) and its DirectInput keyboard with the gun.
//!
//! Mad Bullets (`WAL_ARCADEPC_BOARD=madbullets`, x86 build): `madbullets.rs` plays its mouse
//! with the gun.
//!
//! Pull The Trigger (`WAL_ARCADEPC_BOARD=pullthetrigger`, x86 build): `pullthetrigger.rs`
//! plays its mouse and keys with the gun (the cabinet's COM2 gun board left absent).
//!
//! The House of the Dead 3 (`WAL_ARCADEPC_BOARD=hotd3`, x86 build): `hotd3.rs` applies the
//! community ArcadeMod's patches itself and writes both guns into the game's input blocks.
//!
//! Plants vs. Zombies: The Last Stand (`WAL_ARCADEPC_BOARD=pvz`, x86 build): `pvz.rs` patches
//! its Shell as the community did and starts the game with the payload, which plays its mouse
//! with the gun.
//!
//! ReRave (`WAL_ARCADEPC_BOARD=rerave`, x86 build): `rerave.rs` is its RaveSvc service (coins,
//! settings), replaces its dongle checks and plays its touch screen (Unity's mouse).
//!
//! Cut The Rope (`WAL_ARCADEPC_BOARD=cuttherope`): `cuttherope.rs` plays the MonoGame mouse
//! (the touches) and keyboard (the operator keys) of this .NET redemption game, whose serial
//! board and HID touch panel only exist on its Linux cabinet.
//!
//! Go Go Drummer Babe (`WAL_ARCADEPC_BOARD=gogodrummer`, x86 build): `gogodrummerbabe.rs`
//! emulates its cnComm drum I/O board (`@<code>#` frames: the four drum sensors, coin, buttons).
//!
//! Wild West Shoot Out (`WAL_ARCADEPC_BOARD=wws`, x86 build): `wws.rs` emulates its COM1 board,
//! stubs its camera and dongle and writes the guns into the game's camera data (no plugin).
//!
//! Savage Quest (`WAL_ARCADEPC_BOARD=savagequest`, x86 build): `savagequest.rs` is the pad
//! the community `winsavage.exe` loader reads into the DOS game's joystick.
//!
//! Games with a DemulShooter BepInEx plugin (Quick Shot Arcade, `WAL_DEMUL_PORT`): `demul.rs` is the plugin's TCP client (guns) and posts its keys (coin,
//! operator buttons); no pads. `xmlset.rs`: a game's XML settings set at start
//! (`WAL_ARCADEPC_XML`, Wild West Shoot Out's free play). Mars Sortie
//! (`WAL_ARCADEPC_BOARD=marssortie`, no plugin): `marssortie.rs` feeds its laser guns and board
//! signals into the game, patches its settings'
//! getters (free play, crosshairs, no photos) and posts its operator menus' keypad keys.
//!
//! Photo Finish Racing (`WAL_ARCADEPC_BOARD=photofinish`, x86 build): `photofinish.rs` gives
//! its three players' ball drop and credit keys and emulates its relay board.
//!
//! Sega Rally 2 (`WAL_ARCADEPC_BOARD=segarally2`, x86 build): `segarally2.rs` hooks its
//! MUSASHI input library's DirectInput (the common fake wheel).
//!
//! Radikal Bikers (`WAL_ARCADEPC_BOARD=radikalbikers`, x86 build): `radikalbikers.rs` skips
//! the community emulator's setup dialog and writes its Gaelco 3D board's inputs.
//!
//! Deathsmiles II (`WAL_ARCADEPC_BOARD=cave`, x86 build): `cave.rs` emulates its COM3 I/O
//! board.
//!
//! Dino King Battle - King of Jurassic (`WAL_ARCADEPC_BOARD=dinoking`, x86 build): `dinoking.rs`
//! emulates its COM1 board (buttons, coins, card dispenser); `dinoking_binder.rs` is each
//! player's card binder drawn over the game, its cards scanned with the game's developer keys
//! (no camera).
//!
//! Omatsuri Yasan Kingyo Sukui and Ganso Takoyaki (`WAL_ARCADEPC_BOARD=omatsuri`, x86 build):
//! `omatsuri.rs` emulates their COM3 I/O board and plays their touch screen (the mouse).
//!
//! SuperSpeed (`WAL_ARCADEPC_BOARD=superspeed`, x86 build): `superspeed.rs` emulates its COM1
//! I/O board (wheel, pedals, buttons, coins, the board's security answers) and its USB dongle.
//!
//! Quake: Arcade Tournament Edition (`WAL_ARCADEPC_BOARD=quakearcade`, x86 build):
//! `quakearcade.rs` plays its keys and mouse look (its GCI board off) and shows its movies'
//! window only while a movie plays.
//!
//! Family Guy Bowling Arcade (`WAL_ARCADEPC_BOARD=teamplay`): `teamplay.rs` is the Linux
//! cabinet's Team Play I/O library (`teamplayio`, `serialio`) for its DllImports.
//!
//! Red Gun (`WAL_ARCADEPC_BOARD=redgun`, x86 build): `redgun.rs` answers its PC repack's mouse
//! and arrow polls (`RGDesktopInput`'s `DllImport`s) with the gun.
//!
//! Tatsunoko vs. Capcom (`WAL_ARCADEPC_BOARD=dolphin`, x64 build, a Dolphin with the RVA arcade
//! board): `dolphin.rs` is Dolphin's DirectInput keyboard, its GameCube pads' keys.
//!
//! Mario Party Challenge World (`WAL_ARCADEPC_BOARD=mpr`, x86 build, Capcom's MT Framework):
//! the satellite's I/O and LED boards (`WAL_MPR_IO_PORT`, `WAL_MPR_LED_PORT`, `mprio.rs`) and
//! the center's, its roulette balls drawn (`mprball.rs`), its backup board (`WAL_ZEND_BACKUP`,
//! `zendbackup.rs`), the second screen (`/multidisplay`, `mprscreens.rs`), the touch panels
//! (`mprtouch.rs`) and the shaders a dump lost (`WAL_MTSHADER`, `mtshader`).
//! 32-bit games get the x86 build (`wal_arcadepc32.dll`). Both: the common crosshair option
//! (`WAL_CROSSHAIR`) draws player 1's crosshair (`pointer_d3d11`;
//! the JX boards' other players' too).

#![allow(non_snake_case)]

mod afterlife;
#[cfg(target_arch = "x86")]
mod arcticthunder;
mod gun_outputs;
#[cfg(target_arch = "x86")]
mod ballistics;
#[cfg(target_arch = "x86")]
mod bountyhunter;
mod boys;
#[cfg(target_arch = "x86")]
mod bugbusters;
mod bullseye;
#[cfg(target_arch = "x86")]
mod cave;
mod commking;
#[cfg(target_arch = "x86")]
mod comeonbaby;
mod cuttherope;
mod dcop;
#[cfg(target_arch = "x86")]
mod dinosaurera;
#[cfg(target_arch = "x86")]
mod dinosaurerax;
mod demul;
#[cfg(target_arch = "x86_64")]
mod dolphin;
#[cfg(target_arch = "x86")]
mod dreamhunting;
#[cfg(target_arch = "x86")]
mod dosbox;
#[cfg(target_arch = "x86")]
mod eolith;
mod extremeoffroad;
#[cfg(target_arch = "x86")]
mod felix;
mod gameport;
#[cfg(target_arch = "x86")]
mod gamewax;
#[cfg(target_arch = "x86")]
mod dinoking;
#[cfg(target_arch = "x86")]
mod dinoking_binder;
#[cfg(target_arch = "x86")]
mod gogodrummerbabe;
#[cfg(target_arch = "x86_64")]
mod hotd2;
#[cfg(target_arch = "x86")]
mod hotd3;
#[cfg(target_arch = "x86")]
mod hotdo;
#[cfg(target_arch = "x86_64")]
mod hotdr;
#[cfg(target_arch = "x86")]
mod hotdo_peer;
#[cfg(target_arch = "x86")]
mod interface;
#[cfg(target_arch = "x86")]
mod itg;
#[cfg(target_arch = "x86")]
mod madbullets;
mod jxboard;
mod jxcamera;
mod mame;
mod marssortie;
#[cfg(target_arch = "x86")]
mod mastersniper;
#[cfg(target_arch = "x86")]
mod mastersniper_wide;
#[cfg(target_arch = "x86")]
mod monsterous;
#[cfg(target_arch = "x86")]
mod mprball;
#[cfg(target_arch = "x86")]
mod mprio;
#[cfg(target_arch = "x86")]
mod mprscreens;
#[cfg(target_arch = "x86")]
mod mprtouch;
#[cfg(target_arch = "x86")]
mod mtshader;
#[cfg(target_arch = "x86")]
mod monstereye;
#[cfg(target_arch = "x86")]
mod monstereye_hud;
#[cfg(target_arch = "x86")]
mod music;
#[cfg(target_arch = "x86")]
mod ngun;
#[cfg(target_arch = "x86")]
mod omatsuri;
#[cfg(target_arch = "x86")]
mod robinhood;
#[cfg(target_arch = "x86")]
mod shellgame;
mod topgun2_landscape;
mod pads;
#[cfg(target_arch = "x86")]
mod photofinish;
#[cfg(target_arch = "x86")]
mod popmoto;
#[cfg(target_arch = "x86")]
mod powerboat;
#[cfg(target_arch = "x86")]
mod pullthetrigger;
#[cfg(target_arch = "x86")]
mod pvz;
#[cfg(target_arch = "x86")]
mod quakearcade;
#[cfg(target_arch = "x86")]
mod radikalbikers;
#[cfg(target_arch = "x86")]
mod redgun;
#[cfg(target_arch = "x86")]
mod frostisland;
#[cfg(target_arch = "x86")]
mod rerave;
#[cfg(target_arch = "x86")]
mod sdc2;
#[cfg(target_arch = "x86")]
mod senninha;
#[cfg(target_arch = "x86")]
mod savagequest;
#[cfg(target_arch = "x86")]
mod segarally2;
mod softkey;
mod spacewarp;
mod subway;
#[cfg(target_arch = "x86")]
mod superspeed;
#[cfg(target_arch = "x86")]
mod tankattack;
mod teamplay;
mod topgun;
mod uaf;
mod unrealio;
#[cfg(target_arch = "x86")]
mod vcthunder;
#[cfg(target_arch = "x86")]
mod vsioboard;
#[cfg(target_arch = "x86")]
mod zendbackup;
#[cfg(target_arch = "x86")]
mod wws;
#[cfg(target_arch = "x86")]
mod xio;
mod xmlset;
mod zombiecrisis;
#[cfg(target_arch = "x86")]
mod zombieland;

use std::ffi::c_void;

use wal_payload_common::mono_imports;

use windows_sys::Win32::Foundation::HINSTANCE;
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::SystemServices::DLL_PROCESS_ATTACH;

pub use pads::*;
pub use zombiecrisis::GetInstance;

#[unsafe(no_mangle)]
pub extern "system" fn DllMain(_module: HINSTANCE, reason: u32, reserved: *mut c_void) -> i32 {
    // the process ending (not FreeLibrary): who ended it, when early or failing (Arctic Thunder's
    // exit code 3)
    if reason == windows_sys::Win32::System::SystemServices::DLL_PROCESS_DETACH && !reserved.is_null() {
        wal_payload_common::crash::at_process_exit();
    }
    // a program of the game folder the game started (payload-common helper.rs): only the
    // cabinet's drives
    if reason == DLL_PROCESS_ATTACH && wal_payload_common::helper::attach("arcadepc helper") {
        return 1;
    }
    if reason == DLL_PROCESS_ATTACH {
        // Top Gun 2 and Master Sniper change their portrait setup and draw a dynamic landscape
        // bezel.
        let board = std::env::var("WAL_ARCADEPC_BOARD").unwrap_or_default();
        if matches!(board.trim(), "jxcamera" | "mastersniper") {
            topgun2_landscape::prepare();
        }
        // DCOP on a screen other than 1920x1080: its 1920x1080 desktop
        if board.trim() == "dcop" {
            dcop::prepare();
        }
        // Dinosaur Era X-Treme on a screen not 16:9: a 16:9 desktop
        #[cfg(target_arch = "x86")]
        if board.trim() == "dinosaurerax" {
            dinosaurerax::prepare();
        }
        #[cfg(target_arch = "x86")]
        if board.trim() == "bugbusters" {
            bugbusters::prepare();
        }
        // Mario Party: before the common hooks (`WAL_INI_KEYS` read there)
        #[cfg(target_arch = "x86")]
        if board.trim() == "mpr" {
            mprscreens::windowed_split_on_windows();
        }
        wal_payload_common::start("arcadepc");
        gun_outputs::init(board.trim());
        xmlset::init();
        // Mars Sortie: free play (its guns are the DemulShooter plugin's, below)
        if board.trim() == "marssortie" {
            marssortie::init();
        }
        let unity = unsafe { GetModuleHandleW(windows_sys::w!("UnityPlayer.dll")) as usize };
        // the common crosshair option: player 1's gun on the picture (Direct3D 11; the
        // reflection packet plugins show the game's own, `WAL_DEMUL_FIELDS`)
        let demul_dot = std::env::var("WAL_DEMUL_PORT").is_ok() && std::env::var("WAL_DEMUL_FIELDS").is_err();
        if (matches!(board.trim(), "syfire" | "jxboard" | "jxcamera" | "bullseye" | "dcop" | "mastersniper" | "dinosaurerax") || demul_dot) && wal_payload_common::crosshairs(false) {
            wal_payload_common::pointer_d3d11::init(wal_payload_common::pointer_d3d11::Dot {
                color: [1.0, 0.15, 0.15],
                size: 0.06,
                position: demul::gun_in_picture,
                crosshair: true,
            });
            // Top Gun 2's and Master Sniper's second gun, Mech Dinosaur's, Wisdom Zombies' and
            // Dinosaur Era X-Treme's guns 2 to 4
            match board.trim() {
                "jxcamera" => wal_payload_common::pointer_d3d11::more_players(2, demul::gun_of_player_in_picture),
                "jxboard" | "dinosaurerax" => wal_payload_common::pointer_d3d11::more_players(4, demul::gun_of_player_in_picture),
                "mastersniper" => wal_payload_common::pointer_d3d11::more_players(2, demul::gun_of_player_in_picture),
                _ => {}
            }
        }
        match std::env::var("WAL_DEMUL_PORT").ok().and_then(|p| p.trim().parse().ok()) {
            _ if board.trim() == "syfire" => {
                pads::disconnect();
                wal_payload_common::input_filter::init(unity, |_| false);
                topgun::init();
            }
            _ if board.trim() == "gameport" => {
                pads::disconnect();
                wal_payload_common::input_filter::init(unity, |_| false);
                gameport::init_board();
            }
            _ if matches!(board.trim(), "jxboard" | "jxcamera") => {
                pads::disconnect();
                wal_payload_common::input_filter::init(unity, |_| false);
                if unity == 0 {
                    // loaded at the start (Top Gun 2's `payload_loader`): Unity's messages once it is loaded
                    std::thread::spawn(|| {
                        let unity = loop {
                            let m = unsafe { GetModuleHandleW(windows_sys::w!("UnityPlayer.dll")) } as usize;
                            if m != 0 {
                                break m;
                            }
                            std::thread::sleep(std::time::Duration::from_millis(1));
                        };
                        wal_payload_common::input_filter::messages(unity);
                    });
                }
                jxboard::init(board.trim() == "jxcamera");
            }
            _ if board.trim() == "zombiecrisis" => {
                pads::disconnect();
                // Unreal's messages: the executable's
                let exe = unsafe { GetModuleHandleW(std::ptr::null()) } as usize;
                wal_payload_common::input_filter::init(exe, |_| false);
            }
            _ if board.trim() == "boys" => {
                pads::disconnect();
                wal_payload_common::input_filter::init(unity, |_| false);
                boys::init();
            }
            _ if board.trim() == "uaf" => {
                pads::disconnect();
                wal_payload_common::input_filter::init(unity, |_| false);
                uaf::init();
            }
            _ if board.trim() == "xio" => {
                pads::disconnect();
                // the profile's code patches (the boot's handlebar and brake calibration)
                wal_payload_common::patches::apply();
                // the game's window messages: the executable's
                let exe = unsafe { GetModuleHandleW(std::ptr::null()) } as usize;
                wal_payload_common::input_filter::init(exe, |_| false);
            }
            _ if matches!(board.trim(), "interface" | "sdc2") => {
                pads::disconnect();
                wal_payload_common::patches::apply();
                if board.trim() == "sdc2" && wal_payload_common::link::init() != 0 {
                    // the election's requests to every cabinet (this one too): its broadcast
                    wal_payload_common::patches::apply_list("0x2FD0B8:3235352E3235352E3235352E32353500");
                    wal_payload_common::link::name_is_address();
                    wal_payload_common::link::hook_module_when_loaded("dpnet.dll");
                }
                // the game's window messages: the executable's
                let exe = unsafe { GetModuleHandleW(std::ptr::null()) } as usize;
                wal_payload_common::input_filter::init(exe, |_| false);
            }
            #[cfg(target_arch = "x86")]
            _ if board.trim() == "gamewax" => {
                pads::disconnect();
                wal_payload_common::patches::apply();
                // the game's window messages: the executable's
                let exe = unsafe { GetModuleHandleW(std::ptr::null()) } as usize;
                wal_payload_common::input_filter::init(exe, |_| false);
                gamewax::init();
            }
            // Monster Eye 5D (Unity 4.6: the player is the executable)
            #[cfg(target_arch = "x86")]
            _ if board.trim() == "monstereye" => {
                pads::disconnect();
                let exe = unsafe { GetModuleHandleW(std::ptr::null()) } as usize;
                wal_payload_common::input_filter::init(exe, |_| false);
                // the HUD and the stage select (their pictures are in the lost files), the
                // guns' crosshairs (the common option) drawn after them
                monstereye_hud::init();
                monstereye::init();
            }
            #[cfg(target_arch = "x86")]
            _ if board.trim() == "eolith" => {
                pads::disconnect();
                // the vault check skipped
                wal_payload_common::patches::apply();
                let exe = unsafe { GetModuleHandleW(std::ptr::null()) } as usize;
                wal_payload_common::input_filter::init(exe, |_| false);
                eolith::init();
            }
            #[cfg(target_arch = "x86")]
            _ if board.trim() == "comeonbaby" => {
                pads::disconnect();
                // the volume serial check skipped
                wal_payload_common::patches::apply();
                let exe = unsafe { GetModuleHandleW(std::ptr::null()) } as usize;
                wal_payload_common::input_filter::init(exe, |_| false);
                comeonbaby::init();
            }
            #[cfg(target_arch = "x86")]
            _ if board.trim() == "robinhood" => {
                pads::disconnect();
                // the dongle's API
                wal_payload_common::patches::apply();
                let exe = unsafe { GetModuleHandleW(std::ptr::null()) } as usize;
                wal_payload_common::input_filter::init(exe, |_| false);
                robinhood::init();
            }
            #[cfg(target_arch = "x86")]
            _ if board.trim() == "shellgame" => {
                pads::disconnect();
                // the dongle's API
                wal_payload_common::patches::apply();
                let exe = unsafe { GetModuleHandleW(std::ptr::null()) } as usize;
                wal_payload_common::input_filter::init(exe, |_| false);
                shellgame::init();
            }
            #[cfg(target_arch = "x86")]
            _ if board.trim() == "bountyhunter" => {
                pads::disconnect();
                let exe = unsafe { GetModuleHandleW(std::ptr::null()) } as usize;
                wal_payload_common::input_filter::init(exe, |_| false);
                bountyhunter::init();
            }
            #[cfg(target_arch = "x86")]
            _ if board.trim() == "vsioboard" => {
                pads::disconnect();
                // the community library's game patches (reboot, DirectInput reading)
                wal_payload_common::patches::apply();
                let exe = unsafe { GetModuleHandleW(std::ptr::null()) } as usize;
                wal_payload_common::input_filter::init(exe, |_| false);
                // the guns' crosshairs (the common option: the game shows none in its levels)
                wal_payload_common::crosshair::init();
                vsioboard::init();
            }
            #[cfg(target_arch = "x86")]
            _ if board.trim() == "arcticthunder" => {
                pads::disconnect();
                wal_payload_common::patches::apply();
                let exe = unsafe { GetModuleHandleW(std::ptr::null()) } as usize;
                wal_payload_common::input_filter::init(exe, |_| false);
                arcticthunder::init();
            }
            #[cfg(target_arch = "x86")]
            _ if board.trim() == "ballistics" => {
                pads::disconnect();
                wal_payload_common::patches::apply();
                let exe = unsafe { GetModuleHandleW(std::ptr::null()) } as usize;
                wal_payload_common::input_filter::init(exe, |_| false);
                ballistics::init();
            }
            #[cfg(target_arch = "x86")]
            _ if board.trim() == "dreamhunting" => {
                pads::disconnect();
                let exe = unsafe { GetModuleHandleW(std::ptr::null()) } as usize;
                wal_payload_common::input_filter::init(exe, |_| false);
                dreamhunting::init();
            }
            #[cfg(target_arch = "x86")]
            _ if board.trim() == "bugbusters" => {
                pads::disconnect();
                // the CD-ROM check
                wal_payload_common::patches::apply();
                let exe = unsafe { GetModuleHandleW(std::ptr::null()) } as usize;
                wal_payload_common::input_filter::init(exe, |_| false);
                bugbusters::init();
            }
            #[cfg(target_arch = "x86")]
            _ if board.trim() == "vcthunder" => {
                pads::disconnect();
                let exe = unsafe { GetModuleHandleW(std::ptr::null()) } as usize;
                wal_payload_common::input_filter::init(exe, vcthunder::key_held);
                vcthunder::init();
            }
            #[cfg(target_arch = "x86")]
            _ if board.trim() == "ngun" => {
                pads::disconnect();
                // the dongle's checks
                wal_payload_common::patches::apply();
                let exe = unsafe { GetModuleHandleW(std::ptr::null()) } as usize;
                wal_payload_common::input_filter::init(exe, |_| false);
                wal_payload_common::crosshair::init();
                ngun::init();
            }
            _ if board.trim() == "spacewarp" => {
                pads::disconnect();
                wal_payload_common::input_filter::init(unity, spacewarp::key_held);
                spacewarp::init();
            }
            _ if board.trim() == "bullseye" => {
                pads::disconnect();
                bullseye::init(unity);
            }
            _ if board.trim() == "dcop" => {
                pads::disconnect();
                dcop::init(unity);
            }
            _ if board.trim() == "unrealio" => {
                pads::disconnect();
                // Unity 5.6: the player is the executable
                let exe = unsafe { GetModuleHandleW(std::ptr::null()) } as usize;
                wal_payload_common::input_filter::init(exe, |_| false);
                unrealio::init();
            }
            #[cfg(target_arch = "x86")]
            _ if board.trim() == "dosbox" => {
                pads::disconnect();
                dosbox::init();
                music::init();
            }
            #[cfg(target_arch = "x86_64")]
            _ if board.trim() == "hotd2" => {
                pads::reload_on_left_trigger();
                wal_payload_common::input_filter::init(unity, hotd2::key_held);
                hotd2::init(unity);
            }
            #[cfg(target_arch = "x86")]
            _ if board.trim() == "hotdo" => {
                pads::disconnect();
                hotdo::init();
            }
            #[cfg(target_arch = "x86_64")]
            _ if board.trim() == "hotdr" => {
                pads::disconnect();
                wal_payload_common::input_filter::init(unity, demul::key_held);
                hotdr::init();
            }
            _ if board.trim() == "teamplay" => {
                pads::disconnect();
                // Unity 5.4: the player is the executable
                let exe = unsafe { GetModuleHandleW(std::ptr::null()) } as usize;
                wal_payload_common::input_filter::init(exe, |_| false);
                teamplay::init();
            }
            #[cfg(target_arch = "x86")]
            _ if board.trim() == "madbullets" => {
                pads::disconnect();
                madbullets::init();
            }
            #[cfg(target_arch = "x86")]
            _ if board.trim() == "hotd3" => {
                pads::disconnect();
                hotd3::init();
            }
            #[cfg(target_arch = "x86")]
            _ if board.trim() == "pullthetrigger" => {
                pads::disconnect();
                pullthetrigger::init();
            }
            #[cfg(target_arch = "x86")]
            _ if board.trim() == "pvz" => {
                pads::disconnect();
                pvz::init();
            }
            #[cfg(target_arch = "x86_64")]
            _ if board.trim() == "dolphin" => {
                pads::disconnect();
                dolphin::init();
            }
            #[cfg(target_arch = "x86")]
            _ if board.trim() == "frostisland" => {
                pads::disconnect();
                frostisland::init();
            }
            #[cfg(target_arch = "x86")]
            _ if board.trim() == "redgun" => {
                pads::disconnect();
                redgun::init();
            }
            #[cfg(target_arch = "x86")]
            _ if board.trim() == "rerave" => {
                pads::disconnect();
                rerave::init();
            }
            #[cfg(target_arch = "x86")]
            _ if board.trim() == "popmoto" => {
                pads::disconnect();
                let exe = unsafe { GetModuleHandleW(std::ptr::null()) } as usize;
                wal_payload_common::input_filter::init(exe, |_| false);
                popmoto::init();
            }
            #[cfg(target_arch = "x86")]
            _ if board.trim() == "powerboat" => {
                pads::disconnect();
                let exe = unsafe { GetModuleHandleW(std::ptr::null()) } as usize;
                wal_payload_common::input_filter::init(exe, |_| false);
                powerboat::init();
            }
            #[cfg(target_arch = "x86")]
            _ if board.trim() == "senninha" => {
                pads::disconnect();
                let exe = unsafe { GetModuleHandleW(std::ptr::null()) } as usize;
                wal_payload_common::input_filter::init(exe, |_| false);
                senninha::init();
            }
            #[cfg(target_arch = "x86")]
            _ if board.trim() == "monsterous" => {
                pads::disconnect();
                monsterous::init();
            }
            _ if board.trim() == "extremeoffroad" => {
                pads::disconnect();
                wal_payload_common::input_filter::init(unity, |_| false);
                extremeoffroad::init();
            }
            _ if board.trim() == "subway" => {
                pads::disconnect();
                subway::init();
            }
            _ if board.trim() == "afterlife" => afterlife::init(unity),
            #[cfg(target_arch = "x86")]
            _ if board.trim() == "tankattack" => tankattack::init(unsafe { GetModuleHandleW(std::ptr::null()) } as usize),
            #[cfg(target_arch = "x86")]
            _ if board.trim() == "dinosaurera" => {
                pads::disconnect();
                // Unity 5.6: the player is the executable
                wal_payload_common::input_filter::init(unsafe { GetModuleHandleW(std::ptr::null()) } as usize, |_| false);
                dinosaurera::init();
            }
            #[cfg(target_arch = "x86")]
            _ if board.trim() == "dinosaurerax" => {
                pads::disconnect();
                // Unity 5.6: the player is the executable
                wal_payload_common::input_filter::init(unsafe { GetModuleHandleW(std::ptr::null()) } as usize, |_| false);
                dinosaurerax::init();
            }
            #[cfg(target_arch = "x86")]
            _ if board.trim() == "mastersniper" => {
                pads::disconnect();
                let player = if unity != 0 { unity } else { unsafe { GetModuleHandleW(windows_sys::w!("UnityPlayer.dll")) as usize } };
                wal_payload_common::input_filter::init(player, |_| false);
                mastersniper::init();
            }
            #[cfg(target_arch = "x86")]
            _ if board.trim() == "zombieland" => {
                pads::disconnect();
                // Unity 5.2: the player is the executable
                zombieland::init(unsafe { GetModuleHandleW(std::ptr::null()) } as usize)
            }
            _ if board.trim() == "mame" => {
                pads::disconnect();
                mame::init();
            }
            #[cfg(target_arch = "x86")]
            _ if board.trim() == "wws" => {
                pads::disconnect();
                // Unity 5.6: the player is the executable
                let player = if unity != 0 { unity } else { unsafe { GetModuleHandleW(std::ptr::null()) as usize } };
                wal_payload_common::input_filter::init(player, |_| false);
                wws::init();
            }
            #[cfg(target_arch = "x86")]
            _ if board.trim() == "felix" => {
                pads::disconnect();
                felix::init();
            }
            #[cfg(target_arch = "x86")]
            _ if board.trim() == "itg" => {
                pads::disconnect();
                itg::init();
            }
            #[cfg(target_arch = "x86")]
            _ if board.trim() == "photofinish" => {
                pads::disconnect();
                photofinish::init();
            }
            #[cfg(target_arch = "x86")]
            _ if board.trim() == "segarally2" => {
                pads::disconnect();
                let exe = unsafe { GetModuleHandleW(std::ptr::null()) } as usize;
                wal_payload_common::input_filter::init(exe, |_| false);
                // MUSASHI\'s DLLs (loaded by SR2.dll, not through a hooked LoadLibrary) hooked as
                // they load: MGNetWk.dll's DirectPlay classes from the loader's DirectPlay
                // (Windows' own: its "install DirectPlay" window, native Windows)
                wal_payload_common::late_hooks::watch_all_loads();
                segarally2::init();
            }
            #[cfg(target_arch = "x86")]
            _ if board.trim() == "savagequest" => {
                pads::custom(savagequest::gamepad);
                // winsavage.exe's keys are the DOS game's keyboard: the real one filtered
                let exe = unsafe { GetModuleHandleW(std::ptr::null()) } as usize;
                wal_payload_common::input_filter::init(exe, |_| false);
            }
            _ if board.trim() == "marssortie" => {
                pads::disconnect();
                // Unity 5.4: the player is the executable
                let player = if unity != 0 { unity } else { unsafe { GetModuleHandleW(std::ptr::null()) as usize } };
                wal_payload_common::input_filter::init(player, demul::key_held);
            }
            #[cfg(target_arch = "x86")]
            _ if board.trim() == "quakearcade" => {
                pads::disconnect();
                quakearcade::init();
            }
            #[cfg(target_arch = "x86")]
            _ if board.trim() == "radikalbikers" => {
                pads::disconnect();
                radikalbikers::init();
            }
            #[cfg(target_arch = "x86")]
            _ if board.trim() == "cave" => {
                pads::disconnect();
                let exe = unsafe { GetModuleHandleW(std::ptr::null()) } as usize;
                wal_payload_common::input_filter::init(exe, |_| false);
                cave::init();
            }
            #[cfg(target_arch = "x86")]
            _ if board.trim() == "omatsuri" => {
                pads::disconnect();
                omatsuri::init();
            }
            _ if board.trim() == "commking" => {
                pads::disconnect();
                // Unity 3.5: the player is the executable
                let exe = unsafe { GetModuleHandleW(std::ptr::null()) } as usize;
                wal_payload_common::input_filter::init(exe, |_| false);
                commking::init();
            }
            _ if board.trim() == "cuttherope" => {
                pads::disconnect();
                cuttherope::init();
                // its OpenTK's glActiveTexture imported from opengl32.dll (native Windows)
                wal_payload_common::gl_exports::init();
            }
            #[cfg(target_arch = "x86")]
            _ if board.trim() == "mpr" => {
                pads::disconnect();
                // the data folder (the center's backup, the shaders' cache)
                wal_payload_common::drive::init("WAL_ARCADEPC_DDRIVE", "WindowsLoader");
                mprio::init();
                mprball::init();
                mprscreens::init();
                mprtouch::init();
                zendbackup::init();
                mtshader::init();
            }
            #[cfg(target_arch = "x86")]
            _ if board.trim() == "dinoking" => {
                pads::disconnect();
                dinoking::init();
            }
            #[cfg(target_arch = "x86")]
            _ if board.trim() == "superspeed" => {
                pads::disconnect();
                superspeed::init();
            }
            #[cfg(target_arch = "x86")]
            _ if board.trim() == "gogodrummer" => {
                pads::disconnect();
                // HGE native exe: the board plays the game's keys (its own input_filter)
                gogodrummerbabe::init();
            }
            Some(port) => {
                pads::disconnect();
                // Unity before 2017.2: the player is the executable
                let player = if unity != 0 { unity } else { unsafe { GetModuleHandleW(std::ptr::null()) as usize } };
                wal_payload_common::input_filter::init(player, demul::key_held);
                demul::start(port);
            }
            None => wal_payload_common::input_filter::init(unity, pads::key_held),
        }
    }
    1
}

/// The 3D GameStudio engine's plugin entry (Pop Moto's `USB_board.dll`, Senninha GP's
/// `s_input.dll`): the plugin SDK version the engine expects.
#[cfg(target_arch = "x86")]
#[unsafe(no_mangle)]
pub extern "C" fn A6_DLLAPI(_a: i32) -> i32 {
    if std::env::var("WAL_ARCADEPC_BOARD").is_ok_and(|b| b.trim() == "popmoto") {
        popmoto::engine_patches();
    }
    630
}
