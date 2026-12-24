//! Code shared by every system payload DLL.
//!
//! A payload calls [`start`] once when it is loaded, then reads the current
//! virtual arcade sticks with [`input`] from the game threads (lock free) and
//! reports game outputs with [`send_output`].

// the card binders' software canvas (Super Dragon Ball Heroes, Injustice Arcade)
#[cfg(feature = "card-ui")]
pub mod card_ui;
pub mod file_cache;
pub mod shell;
// the ABAAS game server (player data, rankings) of Sega's APM3 and ALLS games
pub mod abaas_gs;
// AimeDB, the Aime card database (the card's Aime id)
#[cfg(windows)]
pub mod aimedb;
pub mod icmp;
#[cfg(windows)]
pub mod iocp;
// `WAL_MAX_CPUS`: the processors the game sees, at most
#[cfg(windows)]
pub mod cpus;
// ALL.Net's server (PowerOn), the connections to it
#[cfg(windows)]
pub mod allnet;
// Sega Nu's AMEX board (JVS, DS, EEPROM, SRAM, GPIO) found by its device interface classes
#[cfg(windows)]
pub mod amex;
pub mod amlog;
pub mod packed;
// AVPro Video's uGUI display played by Unity's VideoPlayer (Android builds without AVPro's backend)
#[cfg(windows)]
pub mod avpro;
// the cabinet's clock: Japan's time zone, never set (Sega's platform)
#[cfg(windows)]
pub mod clock;
#[cfg(windows)]
pub mod codepage;
#[cfg(windows)]
pub mod cg_cache;
#[cfg(windows)]
pub mod crash;
#[cfg(windows)]
pub mod memdiff;
#[cfg(windows)]
pub mod crypto;
#[cfg(windows)]
pub mod bezel;
// the Sinfonia CHC-C310 card printer (chcusb / fwdlusb libraries)
#[cfg(windows)]
pub mod chcusb;
// ALL.Net's billing server (TLS, its dummy PKI)
#[cfg(windows)]
pub mod billing;
#[cfg(windows)]
pub mod border;
#[cfg(windows)]
pub mod border_d3d11;
#[cfg(windows)]
mod border_d3d8;
#[cfg(windows)]
pub mod overlay_d3d8;
#[cfg(windows)]
pub mod rotate;
#[cfg(windows)]
pub mod rotate_d3d8;
#[cfg(windows)]
pub mod rotate_d3d9;
#[cfg(all(windows, target_arch = "x86"))]
pub mod border_ddraw;
#[cfg(all(windows, target_arch = "x86"))]
pub mod ddraw_overlay;
#[cfg(windows)]
pub mod crosshair;
#[cfg(windows)]
pub mod d3d9_quads;
pub mod d3dx;
pub mod desktop;
// the cabinet's DNS: the store's router and ALL.Net's hosts, the virtual router
#[cfg(windows)]
pub mod dns;
// Winsock started before the game's DLL loads (DLLs opening sockets under the loader lock)
#[cfg(windows)]
pub mod winsock_ready;
pub mod dxgi_size;
#[cfg(windows)]
mod crypto_keys;
#[cfg(windows)]
pub mod dinput;
#[cfg(windows)]
pub mod mouse_stick;
#[cfg(windows)]
pub mod drive;
#[cfg(windows)]
pub mod helper;
#[cfg(windows)]
pub mod registry;
#[cfg(windows)]
pub mod ini;
#[cfg(windows)]
pub mod joystick;
#[cfg(windows)]
pub mod font;
#[cfg(windows)]
pub mod jpfont;
#[cfg(windows)]
pub mod stdio;
#[cfg(windows)]
pub mod com_local;
pub mod dsound_speakers;
pub mod dsound_capture;
pub mod peek;
pub mod dshow;
pub mod vmr_position;
#[cfg(windows)]
pub mod preload;
#[cfg(windows)]
pub mod mfcamera;
#[cfg(windows)]
pub mod mfcamera_dshow;
#[cfg(windows)]
pub mod exe_env;
#[cfg(windows)]
pub mod glview;
// NVIDIA assembly programs and Cg shaders on other GPUs (RingEdge, Nu: Project DIVA Arcade, Initial D)
#[cfg(windows)]
pub mod cg;
#[cfg(windows)]
pub mod nvasm;
// an OpenGL game drawn at its own size, scaled to the screen
#[cfg(windows)]
pub mod glscale;
#[cfg(windows)]
pub mod gl_fps;
pub mod gl_exports;
#[cfg(windows)]
pub mod ds3d;
#[cfg(windows)]
pub mod pace;
// Project DIVA Arcade's title server (DivaServlet) and touch panel (Elo 2701), RingEdge and Nu
#[cfg(windows)]
pub mod divaserver;
#[cfg(windows)]
pub mod elo;
// NVIDIA-only OpenGL (bindless, command lists) on other GPUs
#[cfg(windows)]
pub mod nvgl;
#[cfg(windows)]
pub mod late_hooks;
// the game's message boxes logged
#[cfg(windows)]
pub mod msgbox;
// `WAL_D3D10_TRACE=1`: Direct3D 10 device creations logged
#[cfg(windows)]
pub mod d3d10_trace;
// where the players' guns point in the game's window
#[cfg(windows)]
pub mod gun;
// Initial D's 6-speed H shifter from the virtual stick
pub mod hshifter;
#[cfg(windows)]
pub mod iat;
// Unity IL2CPP games' compiled code (GameAssembly.dll's embedding API)
#[cfg(windows)]
pub mod il2cpp;
#[cfg(windows)]
pub mod input_filter;
/// Windows touch input (WM_TOUCH) for a game window without a touch screen (Unity `Input.touches`).
#[cfg(windows)]
pub mod wm_touch;
pub mod wm_touch_screen;
// JSON values (servers' requests and answers)
pub mod json;
pub mod jvs;
#[cfg(windows)]
pub mod jvs_board;
// cabinets linked across PCs (the game's sockets, the master's announcements)
#[cfg(windows)]
pub mod link;
pub mod log;
pub mod mapping;
// cabinet outputs by their MAME names, for the launcher's network outputs
pub mod outputs;
// Unity games' managed code (Mono's embedding API)
#[cfg(windows)]
pub mod mono;
// a Unity game's `DllImport`s resolved to the payload's functions
#[cfg(windows)]
pub mod mono_imports;
// the NESiCAxLive launcher's registry settings (NESiCA payload; Type X games reading them)
#[cfg(windows)]
pub mod nesica_registry;
pub mod paths;
#[cfg(windows)]
pub mod patches;
// the keychip's dummy billing PKI (segatools', public domain)
pub mod pki;
// Sega's 837-15093 / 837-15070 LED boards
#[cfg(windows)]
pub mod led;
// Sega's 837-15345 RFID deck reader
#[cfg(windows)]
pub mod deck;
// the serial ports in the SetupDi device enumeration
#[cfg(windows)]
pub mod comports;
// the 3M MicroTouch multi-touch serial controller
#[cfg(windows)]
pub mod touch3m;
// the cabinet's image information (E:\ICF1, ICF2)
pub mod icf;
// images (elevator doors, a bezel) over Direct3D 11 pictures
#[cfg(windows)]
pub mod canvas_d3d11;
pub mod d3d11_state;
pub mod images_d3d11;
// a touch screen's pointer over Direct3D 11 pictures
#[cfg(windows)]
pub mod pointer_d3d11;
// a second window's picture (a cabinet's second monitor) in the main one, Direct3D 11
#[cfg(windows)]
pub mod subwindow_d3d11;
// parallel port force feedback boards (inpout32 Out32)
pub mod port_ffb;
// Sega's servo board (the wheel's motor board of the driving cabinets) on a serial port
pub mod servoboard;
#[cfg(windows)]
pub mod serial;
// split screen: the game's pictures to the launcher's window
#[cfg(windows)]
pub mod split_capture;
pub mod split_names;
// Sega's Aime NFC card reader on a serial port
#[cfg(windows)]
pub mod sgreader;
#[cfg(windows)]
pub mod screenshot;
// `WAL_SHADER`: FSR / CRT pixel shader passes where the picture is scaled to its window
pub mod shader;
#[cfg(windows)]
pub mod shader_d3d9;
#[cfg(windows)]
pub mod shader_d3d11;
#[cfg(windows)]
pub mod shader_d3d8;
#[cfg(windows)]
pub mod sdl;
pub mod unreal_ini;
#[cfg(windows)]
pub mod vfw;
#[cfg(windows)]
pub mod volume;
#[cfg(windows)]
pub mod d3d11_trace;
#[cfg(windows)]
pub mod mf_trace;
#[cfg(windows)]
pub mod wasapi;
#[cfg(windows)]
pub mod wcase;
#[cfg(windows)]
pub mod webcam;
#[cfg(windows)]
pub mod window;
#[cfg(windows)]
pub mod workarea;

use std::io::Write;
use std::net::TcpStream;
use std::sync::atomic::{AtomicBool, AtomicI16, AtomicU32, Ordering};
use std::sync::{Mutex, Once};
use std::time::Duration;

use wal_protocol::{Axis, InputFrame, MAX_PLAYERS, Message, Output, StickState, VERSION, env};

struct SharedStick {
    buttons: AtomicU32,
    axes: [AtomicI16; Axis::COUNT],
}

impl SharedStick {
    const fn new() -> Self {
        SharedStick {
            buttons: AtomicU32::new(0),
            axes: [const { AtomicI16::new(0) }; Axis::COUNT],
        }
    }
}

static STICKS: [SharedStick; MAX_PLAYERS] = [const { SharedStick::new() }; MAX_PLAYERS];
static CONNECTED: AtomicBool = AtomicBool::new(false);
static WRITER: Mutex<Option<TcpStream>> = Mutex::new(None);
static START: Once = Once::new();

/// Starts the background connection to the launcher. `name` identifies the system.
/// The payload in a game's helper process (a daemon the game starts or needs beside it): the
/// log (tagged with the process name) and crash reports only, no connection to the launcher
/// (the game has it).
pub fn start_helper(name: &'static str) {
    START.call_once(|| {
        log::init();
        log!("{name}: payload loaded in a helper process");
        #[cfg(windows)]
        {
            crash::init();
            // a daemon emulating a board (amdaemon's IO4) without a window: not slowed down
            pace::init();
        }
    });
}

pub fn start(name: &'static str) {
    START.call_once(|| {
        log::init();
        let port = std::env::var(env::PORT)
            .ok()
            .and_then(|p| p.parse().ok())
            .unwrap_or(wal_protocol::DEFAULT_PORT);
        log!("{name}: payload loaded, launcher port {port}");
        #[cfg(windows)]
        {
            crash::init();
            // native Windows: full speed when the game's window is not in front
            pace::init();
            // native Windows: stdout / stderr usable before the game's first print
            stdio::init();
            // this program's own options, before any is read
            exe_env::apply();
            // native Windows: HKLM writes without rights redirected, before any is made
            registry::init();
            // the profile's cabinet drives, before the system's own code opens files on them
            drive::init_drives();
            // before the X11 driver starts (its first window or screen query)
            desktop::unmanaged();
            // native Windows: the screen's real size, not the one display scaling makes up
            desktop::dpi_aware();
            crash::dump_threads_at();
            #[cfg(target_arch = "x86_64")]
            crash::hw_breaks();
            #[cfg(target_arch = "x86")]
            crash::trace_exit();
            dshow::init();
            vmr_position::init();
            // after dshow: its CoCreateInstance hook chained under this one
            com_local::init();
            com_local::track_directplay_peers();
            dsound_speakers::init();
            // native Windows: raw ICMP sockets (AVS's router ping) without administrator rights
            icmp::install_avs();
            // the files bound to completion ports (`WAL_TRACE_IOCP=1`: the ports traced)
            iocp::init();
            // `WAL_MAX_CPUS`: before the game counts the processors
            cpus::init();
            // `WAL_DS3D_HEAD_RELATIVE`: 3D sounds around the listener the game sets
            ds3d::init();
            peek::init();
            peek::init_debug_strings();
            peek::init_sampler();
            if border::config().is_some() || shader::active() { border_d3d11::init(); }
            screenshot::init();
            window::init();
            late_hooks::init_env();
            msgbox::init();
            d3d10_trace::init();
            // the game folder's programs it starts: the cabinet's drives for them too
            helper::hook_children();
            shell::init();
            #[cfg(target_arch = "x86")]
            if std::env::var("WAL_DDRAW_SCALE").is_ok_and(|v| v.trim() == "1") {
                border_ddraw::init();
            }
            // `WAL_DDRAW_OVERLAY=1`: DirectDraw overlays (Sofdec movies) over Direct3D 8
            #[cfg(target_arch = "x86")]
            ddraw_overlay::init();
            // OpenGL pictures of the game's own size scaled to the window (`WAL_GL_SCALE`)
            glscale::init_generic();
            // `WAL_GL_MAX_FPS`: OpenGL swaps paced on native Windows
            gl_fps::init();
            split_capture::init();
            split_names::init();
            workarea::init();
            glview::init();
            desktop::init();
            dxgi_size::init();
            bezel::init();
            font::init();
            jpfont::init();
            sdl::init();
            codepage::init();
            d3dx::init();
            cg_cache::init();
            dinput::init();
            ini::init();
            mouse_stick::init();
            joystick::init();
            wcase::init();
            wasapi::init();
            mf_trace::init();
            d3d11_trace::init();
            volume::init();
            // last: the hooks above already in place for the DLLs it loads
            preload::init();
        }
        std::thread::spawn(move || connection_loop(name, port));
    });
}

fn connection_loop(name: &str, port: u16) {
    loop {
        match TcpStream::connect(("127.0.0.1", port)) {
            Ok(mut stream) => {
                let _ = stream.set_nodelay(true);
                let hello = Message::Hello { version: VERSION, name: name.to_string() };
                if hello.write_to(&mut stream).is_ok() {
                    log!("connected to launcher");
                    *WRITER.lock().unwrap() = stream.try_clone().ok();
                    CONNECTED.store(true, Ordering::Release);
                    outputs::resend();
                    read_loop(&mut stream);
                    CONNECTED.store(false, Ordering::Release);
                    *WRITER.lock().unwrap() = None;
                    store(&InputFrame::default());
                    log!("launcher connection lost");
                }
            }
            Err(_) => std::thread::sleep(Duration::from_millis(500)),
        }
    }
}

fn read_loop(stream: &mut TcpStream) {
    while let Ok(msg) = Message::read_from(stream) {
        match msg {
            Message::Input(frame) => {
                if frame.players[0].buttons != input(0).buttons {
                    log!("input: P1 buttons {:#06x}", frame.players[0].buttons);
                }
                store(&frame)
            }
            Message::Hello { version, name } => log!("launcher hello: {name} v{version}"),
            Message::Touch(points) => *TOUCHES.lock().unwrap() = points,
            // the launcher ends the game: what must be told first, then the answer
            Message::Quit => {
                log!("launcher: the game is ended");
                com_local::close_directplay();
                if let Some(stream) = WRITER.lock().unwrap().as_mut() {
                    let _ = stream.write_all(&Message::Quit.encode());
                }
            }
            Message::Output(_) | Message::Relaunch { .. } | Message::Named { .. } => {}
        }
    }
}

/// The launcher's latest touch points (`Message::Touch`).
static TOUCHES: std::sync::Mutex<Vec<(u16, u16)>> = std::sync::Mutex::new(Vec::new());

/// The fingers on the player's touch surface (the profile's `input.touch`): (x, y), 0 (left /
/// top) to 65535; empty without one.
pub fn touches() -> Vec<(u16, u16)> {
    TOUCHES.lock().unwrap().clone()
}

fn store(frame: &InputFrame) {
    for (shared, p) in STICKS.iter().zip(frame.players.iter()) {
        shared.buttons.store(p.buttons, Ordering::Relaxed);
        for (a, v) in shared.axes.iter().zip(p.axes) {
            a.store(v, Ordering::Relaxed);
        }
    }
}

/// Current virtual stick of `player` (0 based).
pub fn input(player: usize) -> StickState {
    let shared = &STICKS[player];
    let mut s = StickState { buttons: shared.buttons.load(Ordering::Relaxed), ..Default::default() };
    for (v, a) in s.axes.iter_mut().zip(shared.axes.iter()) {
        *v = a.load(Ordering::Relaxed);
    }
    s
}

pub fn connected() -> bool {
    CONNECTED.load(Ordering::Acquire)
}

/// Asks the launcher to start the game again when it exits, with the profile's arguments
/// plus `args`. Dropped while disconnected.
pub fn request_relaunch(args: &str) {
    if let Some(stream) = WRITER.lock().unwrap().as_mut() {
        let _ = stream.write_all(&Message::Relaunch { args: args.to_string() }.encode());
    }
}

/// Started again at the payload's request ([`request_relaunch`]).
pub fn relaunched() -> bool {
    std::env::var(wal_protocol::env::RELAUNCH).is_ok_and(|v| v == "1")
}

/// The common free play option: the system's own variable (`system`, e.g. `WAL_KONAMI_FREEPLAY`)
/// when set, else `WAL_FREEPLAY` (the launcher's default: on; the GUI's Common options and
/// Batocera's FREE PLAY change it); `None` when neither is set (the game's own setting).
pub fn free_play(system: &str) -> Option<bool> {
    let read = |name: &str| std::env::var(name).ok().map(|v| v.trim().to_ascii_lowercase()).filter(|v| !v.is_empty());
    read(system).or_else(|| read("WAL_FREEPLAY")).map(|v| matches!(v.as_str(), "1" | "true" | "on"))
}

/// The common crosshair option, `WAL_CROSSHAIR` (`1`/`0`): the game profile's default, the
/// GUI's or Batocera's choice. Whether the payload shows the players' crosshairs (`default`
/// when unset).
pub fn crosshairs(default: bool) -> bool {
    std::env::var("WAL_CROSSHAIR").map_or(default, |v| matches!(v.trim(), "1" | "true" | "on"))
}

/// Reports a game output to the launcher (dropped while disconnected).
pub fn send_output(player: u8, id: u16, value: i32) {
    if let Some(stream) = WRITER.lock().unwrap().as_mut() {
        let _ = stream.write_all(&Message::Output(Output { player, id, value }).encode());
    }
}
