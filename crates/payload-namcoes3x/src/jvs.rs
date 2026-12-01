//! Namco JVS I/O board (`namco ltd.;NA-JV`), on the serial port the game's I/O library opens
//! (`WAJVOpen("COM3")`, `WAJVCom*`).
//!
//! Mario Kart uses this board both for controls and the STR steering board's boot handshake.
//! Mach Storm ([`init_flight`]): control lever x / y on channels 2 / 3, throttle lever on
//! channel 1 (0x80 idle), machine gun / missile / third button in byte 2 (0x02, 0x01, 0x04).
//!
//! The cabinet's test switch latches: `test` toggles it (`WAL_NAMCOES3_TEST_TOGGLE=0`: held).
//! While it is on, up / down also move the test menu cursor. Analog channels 0, 1 and 2
//! are steering, accelerator and brake. Pedals use the cabinet's default calibration range.

use std::sync::Mutex;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use wal_payload_common::jvs::Encoder;
use wal_payload_common::mapping::ButtonMap;
use wal_payload_common::{log, serial};
use wal_protocol::{Axis, StickState, button};
use windows_sys::Win32::System::Diagnostics::Debug::ReadProcessMemory;
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Threading::GetCurrentProcess;

const IDENTIFIER: &[u8] = b"namco ltd.;NA-JV;Ver4.00;JPN,Multipurpose.\0";
const REVISION: u8 = 0x31;
const SYNC: u8 = 0xE0;
const MARK: u8 = 0xD0;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Native {
    Test,
    Service,
    Coin,
    Start,
    Trigger,
    Weapon,
    View,
    Enter,
    MenuUp,
    MenuDown,
    Accelerate,
    Brake,
}

const NATIVES: &[(&str, Native)] = &[
    ("test", Native::Test),
    ("service", Native::Service),
    ("coin", Native::Coin),
    ("start", Native::Start),
    ("trigger", Native::Trigger),
    ("weapon", Native::Weapon),
    ("view", Native::View),
    ("enter", Native::Enter),
    ("menuup", Native::MenuUp),
    ("menudown", Native::MenuDown),
    ("accelerate", Native::Accelerate),
    ("brake", Native::Brake),
];

/// Virtual stick -> board; profiles override it with `native_map`.
const DEFAULT_MAP: &[(&str, &str)] = &[
    ("test", "test"),
    ("service", "service"),
    ("coin", "coin"),
    ("start", "start"),
    ("b1", "trigger"),
    ("b2", "weapon"),
    ("b3", "brake"),
    ("b4", "enter"),
    ("b5", "menuup"),
    ("b6", "menudown"),
    ("b7", "menuup"),
    ("b8", "menudown"),
];

/// Mach Storm's map.
const FLIGHT_MAP: &[(&str, &str)] = &[
    ("test", "test"),
    ("service", "service"),
    ("coin", "coin"),
    ("start", "start"),
    ("b1", "trigger"),
    ("b2", "weapon"),
    ("b3", "view"),
    ("b4", "enter"),
    ("b5", "menuup"),
    ("b6", "menudown"),
    ("b7", "accelerate"),
    ("b8", "brake"),
];

/// Per poll, how far digital steering (and Mach Storm's d-pad and throttle buttons) moves
/// the axes.
const RAMP: i32 = 16;
/// Mach Storm: control lever deadzone (virtual stick units), and the throttle's on the right
/// stick.
const STICK_DEADZONE: i32 = 2500;
const THROTTLE_DEADZONE: i32 = 8689;

/// The STR board performs the steering self-test asynchronously: the result
/// record at offset 0x35 only appears once the check completes. The FFB-off
/// boot stops polling long before that (it never needs the check), while the
/// FFB-on boot waits for it. A delay longer than the FFB-off give-up window
/// (~0.1 s) reproduces both.
const STEER_DELAY: Duration = Duration::from_secs(2);

struct Board {
    map: ButtonMap<Native>,
    /// Raw bytes written by the game, up to a complete packet.
    pending: Vec<u8>,
    coins: i32,
    coin_held: bool,
    test_on: bool,
    test_held: bool,
    test_toggle: bool,
    /// Digital steering position (0x80 = center).
    steering: i32,
    /// Driver state last answered on the STR stream; idle state re-arms the next check.
    str_served: i32,
    /// When the game first polled the steering check (0x35), if it did.
    str_steering_since: Option<Instant>,
    /// Offset the last steering-check record was served at.
    str_steer_off: i32,
    /// Steering-check records served (0..=5).
    str_steer_count: u32,
    /// Mach Storm's layout, its inverted axes and digital x, y, throttle (0x80 = center).
    flight: bool,
    reverse_y: bool,
    reverse_throttle: bool,
    ramp: [i32; 3],
}

static BOARD: Mutex<Option<Board>> = Mutex::new(None);

/// Installs the board on the serial calls of `modules`.
pub(crate) fn init(modules: &[usize]) {
    install(modules, false);
}

/// Mach Storm's board.
pub(crate) fn init_flight(modules: &[usize]) {
    install(modules, true);
}

fn install(modules: &[usize], flight: bool) {
    let flag = |name: &str, default: bool| std::env::var(name).map_or(default, |v| v != "0");
    *BOARD.lock().unwrap() = Some(Board {
        map: ButtonMap::new(NATIVES, if flight { FLIGHT_MAP } else { DEFAULT_MAP }),
        pending: Vec::new(),
        coins: 0,
        coin_held: false,
        test_on: false,
        test_held: false,
        test_toggle: flag("WAL_NAMCOES3_TEST_TOGGLE", true),
        steering: 0x80,
        str_served: -1,
        str_steering_since: None,
        str_steer_off: -1,
        str_steer_count: 0,
        flight,
        reverse_y: flag("WAL_NAMCOES3_REVERSE_Y", false),
        reverse_throttle: flag("WAL_NAMCOES3_REVERSE_THROTTLE", false),
        ramp: [0x80; 3],
    });
    // JVS SENSE/CTS is clear until the host assigns an address, then asserted.
    serial::MODEM_STATUS[0].store(0, Ordering::Relaxed);
    serial::MODEM_STATUS[1].store(0x10, Ordering::Relaxed);
    let ports = std::env::var("WAL_NAMCOES3_JVS_PORT").unwrap_or_else(|_| "COM3".into());
    for port in ports.split(',').map(str::trim).filter(|p| !p.is_empty()) {
        serial::install_in(port, process, modules);
        log!("jvs: Namco I/O board on {port}");
    }
}

/// The STR driver sets this state to 0..4 for each boot check and 6 while idle.
/// Return -2 when the game-owned pointer is unreadable so the transport can use
/// the finite fallback sequence instead of treating a missing read as idle.
fn str_reader_state() -> i32 {
    if super::game_version() != Some(super::MkdxVersion::V11022) { return -2; }
    let base = unsafe { GetModuleHandleW(std::ptr::null()) as usize };
    let mut object = 0u32;
    let ok = unsafe {
        ReadProcessMemory(
            GetCurrentProcess(), (base + 0x00E423D4) as *const _,
            (&mut object as *mut u32).cast(), 4, std::ptr::null_mut(),
        )
    };
    if ok == 0 || object == 0 { return -2; }
    let mut state = 0u32;
    let ok = unsafe {
        ReadProcessMemory(
            GetCurrentProcess(), (object as usize + 4) as *const _,
            (&mut state as *mut u32).cast(), 4, std::ptr::null_mut(),
        )
    };
    if ok == 0 { -2 } else if state == 6 { -1 } else if state > 4 { -2 } else { state as i32 }
}

fn str_record(step: usize) -> Vec<u8> {
    let len = [7, 7, 0x16, 0x0A, 7][step];
    let mut data = vec![0; len];
    data[0] = 0x02; // STX
    data[1] = b'A';
    data[4] = b'1'; // boot check status
    if step == 3 {
        data[2] = 1; // the 10-byte record requires record[2] != 0
        data[5] = 0x38; // card dispenser present / not sold out
        data[6] = b'1';
    }
    if len > 1 { data[len - 1] = 0x03; } // ETX
    data
}

/// Steering-check records: a second round of the STR record stream, read at
/// offsets 0x35, 0x3C, 0x43, 0x59, 0x63 (same lengths as the boot records).
/// The game validates `record[4]=='1'` and, for the 10-byte record,
/// `record[2]!=0`.
fn str_check_record(step: usize) -> Vec<u8> {
    let len = [7, 7, 0x16, 0x0A, 7][step];
    let mut data = vec![0; len];
    data[0] = 0x02; // STX
    data[1] = b'A';
    data[4] = b'1'; // check status: ok
    if step == 3 {
        data[2] = 0x01; // the 10-byte record requires record[2] != 0
        data[5] = 0x38;
        data[6] = b'1';
    }
    if len > 1 { data[len - 1] = 0x03; } // ETX
    data
}

/// Board state for one poll.
struct Inputs {
    test: bool,
    sw: [u8; 3],
    analog: [u16; 4],
}

fn toward(cur: i32, neg: bool, pos: bool) -> i32 {
    let target = match (neg, pos) {
        (true, false) => 0,
        (false, true) => 255,
        _ => 0x80,
    };
    if cur < target { (cur + RAMP).min(target) } else { (cur - RAMP).max(target) }
}

fn poll(board: &mut Board) -> Inputs {
    let stick: StickState = wal_payload_common::input(0);
    let mut n = [false; NATIVES.len()];
    board.map.for_each_pressed(&stick, |p| n[NATIVES.iter().position(|(_, q)| *q == p).unwrap()] = true);
    let on = |p: Native| n[NATIVES.iter().position(|(_, q)| *q == p).unwrap()];

    if board.test_toggle {
        if on(Native::Test) && !board.test_held {
            board.test_on = !board.test_on;
            log!("jvs: test switch {}", if board.test_on { "on" } else { "off" });
        }
        board.test_held = on(Native::Test);
    } else {
        board.test_on = on(Native::Test);
    }
    let coin = on(Native::Coin);
    if board.coin_held && !coin {
        board.coins += 1;
    }
    board.coin_held = coin;

    let (up, down) = (stick.pressed(button::UP), stick.pressed(button::DOWN));
    let menu_up = on(Native::MenuUp) || board.test_on && up;
    let menu_down = on(Native::MenuDown) || board.test_on && down;
    let mut sw = [0u8; 3];
    for (bit, pressed) in [(0x80, on(Native::Start)), (0x40, on(Native::Service)), (0x20, menu_up), (0x10, menu_down), (0x02, on(Native::Enter))] {
        if pressed {
            sw[0] |= bit;
        }
    }
    if board.flight {
        return poll_flight(board, &stick, on(Native::View), on(Native::Accelerate), on(Native::Brake), sw, on(Native::Weapon), on(Native::Trigger));
    }
    if on(Native::View) {
        sw[1] |= 0x80;
    }
    if on(Native::Weapon) {
        sw[2] |= 0x01;
    }
    if on(Native::Trigger) {
        sw[2] |= 0x02;
    }

    board.steering = toward(board.steering, stick.pressed(button::LEFT), stick.pressed(button::RIGHT));
    let steering = if board.steering != 0x80 {
        board.steering as u16 * 257
    } else {
        stick.axis_u16(Axis::LeftX)
    };
    // v1.10.22's default Test Mode calibration (0x5e8ca0) gives both pedals
    // 0xa000 released and 0xd000 fully pressed. Keep their ranges independent:
    // the old flight-stick layout put steering on the brake channel and left
    // channel 0 fixed at center, so the game's handle value never moved.
    let pedal = |axis: Axis, pressed: bool| -> u16 {
        let value = if pressed { u16::MAX } else { stick.axis_u16(axis) };
        (0xa000 + u32::from(value) * 0x3000 / 65535) as u16
    };
    let analog = [steering, pedal(Axis::Accel, on(Native::Accelerate)), pedal(Axis::Brake, on(Native::Brake)), 0x8000];
    Inputs { test: board.test_on, sw, analog }
}

/// Mach Storm: the levers follow the d-pad / throttle buttons (gradually), else the analog
/// axes. Up is a high y, like pushing the control lever forward; throttle: 0x80 idle, the
/// accelerator pedal (or the right stick up) pushes it forward, the brake pulls it back.
#[allow(clippy::too_many_arguments)]
fn poll_flight(board: &mut Board, stick: &StickState, third: bool, accelerate: bool, brake: bool, mut sw: [u8; 3], missile: bool, gun: bool) -> Inputs {
    for (bit, pressed) in [(0x04, third), (0x02, gun), (0x01, missile)] {
        if pressed {
            sw[2] |= bit;
        }
    }
    // the d-pad moves the menu cursor in the test mode, not the lever
    let dpad = |b: u32| !board.test_on && stick.pressed(b);
    let r = &mut board.ramp;
    r[0] = toward(r[0], dpad(button::LEFT), dpad(button::RIGHT));
    r[1] = toward(r[1], dpad(button::DOWN), dpad(button::UP));
    r[2] = toward(r[2], brake, accelerate);
    let centered = |a: Axis| (stick.axis(a) as i32).abs() < STICK_DEADZONE;
    let x = if r[0] != 0x80 || centered(Axis::LeftX) { r[0] as u8 } else { stick.axis_u8(Axis::LeftX) };
    let mut y = if r[1] != 0x80 || centered(Axis::LeftY) { r[1] as u8 } else { 255 - stick.axis_u8(Axis::LeftY) };
    let mut throttle = if r[2] != 0x80 {
        r[2] as u8
    } else {
        let ry = stick.axis(Axis::RightY) as i32;
        let ry = if ry.abs() < THROTTLE_DEADZONE { 0 } else { ry };
        let pedals = stick.axis_u8(Axis::Accel) as i32 - stick.axis_u8(Axis::Brake) as i32;
        (0x80 + pedals / 2 - ry / 256).clamp(0, 255) as u8
    };
    if board.reverse_y {
        y = !y;
    }
    if board.reverse_throttle {
        throttle = !throttle;
    }
    let wide = |v: u8| u16::from(v) << 8 | u16::from(v);
    Inputs { test: board.test_on, sw, analog: [0x8000, wide(throttle), wide(x), wide(y)] }
}

/// Serial handler: raw bytes in, replies to the complete packets out.
fn process(data: &[u8]) -> Vec<u8> {
    // Mario Kart's steering motor board on COM1: its 10-byte commands (FF FF ...), no answer
    if data.len() >= 10 && data[0] == 0xFF && data[1] == 0xFF {
        super::motor_frame(data);
        return Vec::new();
    }
    let mut guard = BOARD.lock().unwrap();
    let Some(board) = guard.as_mut() else { return Vec::new() };
    let mut out = Vec::new();
    for &b in data {
        if b == SYNC {
            board.pending.clear();
        } else if board.pending.is_empty() {
            continue;
        }
        board.pending.push(b);
        // unescaped: node, size, data..., sum (size counts data + sum)
        let mut packet = Vec::with_capacity(board.pending.len());
        let mut escaped = false;
        for &c in &board.pending[1..] {
            if escaped {
                packet.push(c.wrapping_add(1));
                escaped = false;
            } else if c == MARK {
                escaped = true;
            } else {
                packet.push(c);
            }
        }
        if packet.len() == 2 && packet[1] == 0 {
            // size counts the checksum, so 0 is a corrupt packet: drop it
            log!("jvs: dropped zero-size packet {:02X?}", board.pending);
            board.pending.clear();
        } else if packet.len() >= 2 && packet.len() == packet[1] as usize + 2 {
            board.pending.clear();
            out.extend(packet_reply(board, &packet));
        }
    }
    out
}

/// One packet `node size commands... sum`.
fn packet_reply(board: &mut Board, p: &[u8]) -> Vec<u8> {
    let (node, cmds) = (p[0], &p[2..p.len() - 1]);
    if cmds.first() == Some(&0xF0) {
        serial::READY.store(false, Ordering::Relaxed);
        return Vec::new();
    }
    if node != 0xFF && node != 0x01 {
        return Vec::new();
    }
    let io = poll(board);
    let mut rep = Vec::new();
    let mut i = 0;
    while i < cmds.len() {
        let arg = |k: usize| cmds.get(i + k).copied().unwrap_or(0) as usize;
        rep.push(0x01); // report OK
        i += match cmds[i] {
            0xF1 => {
                serial::READY.store(true, Ordering::Relaxed);
                2
            }
            0x10 => {
                rep.extend_from_slice(IDENTIFIER);
                1
            }
            0x11..=0x13 => {
                rep.push(REVISION);
                1
            }
            0x14 => {
                // 1 player x 24 switches, 2 coin slots, 8 analogs (10 bits), 18 outputs
                rep.extend_from_slice(&[0x01, 2, 0x18, 0, 0x02, 2, 0, 0, 0x03, 8, 0x10, 0, 0x12, 0x14, 0, 0, 0x00]);
                1
            }
            0x15 => cmds[i..].iter().position(|b| *b == 0).map_or(cmds.len() - i, |z| z + 1),
            0x20 => {
                rep.push(if io.test { 0x80 } else { 0 });
                for player in 0..arg(1) {
                    for k in 0..arg(2) {
                        rep.push(if player == 0 { io.sw.get(k).copied().unwrap_or(0) } else { 0 });
                    }
                }
                3
            }
            0x21 => {
                for slot in 0..arg(1) {
                    let c = if slot == 0 { board.coins } else { 0 };
                    rep.extend_from_slice(&[((c >> 8) & 0x3F) as u8, c as u8]);
                }
                2
            }
            0x22 => {
                for ch in 0..arg(1) {
                    let v = io.analog.get(ch as usize).copied().unwrap_or(0x8000);
                    rep.extend_from_slice(&v.to_be_bytes());
                }
                2
            }
            0x26 => {
                rep.extend(std::iter::repeat_n(0, arg(1)));
                2
            }
            0x2E => {
                rep.extend_from_slice(&[0; 4]);
                2
            }
            0x2F => 1,
            c @ (0x30 | 0x31) => {
                let count = (arg(2) << 8 | arg(3)) as i32;
                if arg(1) == 1 {
                    board.coins = (board.coins + if c == 0x30 { -count } else { count }).max(0);
                }
                4
            }
            0x32 => {
                // the lamps, to the network outputs (RawLamps..., lamp0...)
                wal_payload_common::outputs::gpo_bytes(cmds.get(i + 2..(i + 2 + arg(1)).min(cmds.len())).unwrap_or(&[]));
                2 + arg(1)
            }
            0x34 => 2 + arg(1),
            0x33 => 2 + 2 * arg(1),
            0x35 | 0x36 => 4,
            0x37 | 0x38 => 3,
            // Namco specific
            0x70 => match arg(1) {
                0x18 => {
                    // Acknowledge one vendor-write byte. The STR board uses a
                    // separate read poll to clock its finite boot handshake.
                    rep.push(0);
                    // The game batches several independent 0x70 writes into
                    // one JVS packet. Each group needs its own report/data
                    // pair; stopping at the first group leaves the rest of
                    // the reply short and makes the I/O self-test fail.
                    cmds[i + 1..].iter().position(|b| *b == 0x70)
                        .map_or(cmds.len() - i, |n| n + 1)
                }
                0x05 => {
                    // 70 05 <n> <n data bytes> (in game: 70 05 06 02 30 00 00 30 03, sent
                    // with the STR poll 70 15 right after it)
                    rep.push(1);
                    3 + arg(2)
                }
                0x03 => {
                    rep.push(0);
                    4
                }
                0x15 => {
                    let form = arg(3) as u8;
                    if form != 0x20 {
                        log!("jvs: 70 15 off {off:02x} form {form:02x} extra {extra:02x}", off = arg(2), extra = arg(4));
                    }
                    if form == 0x20 {
                        let state = str_reader_state();
                        if state == -1 {
                            board.str_served = -1;
                            board.str_steering_since = None;
                            rep.push(0); // no STR record while the driver is idle
                        } else {
                            // The memory probe is version/build dependent. If it
                            // cannot read the driver's state, still answer the
                            // link check with the finite five-record boot stream.
                            let step = if state >= 0 {
                                state
                            } else if board.str_served < 4 {
                                board.str_served + 1
                            } else {
                                -1
                            };
                            if (0..=4).contains(&step) && step != board.str_served {
                                let record = str_record(step as usize);
                                rep.push(record.len() as u8);
                                rep.extend_from_slice(&record);
                                board.str_served = step;
                                log!("jvs: STR boot record {} ({} bytes{})", step, record.len(), if state == -2 { ", fallback" } else { "" });
                            } else if board.str_served >= 4 {
                                // Boot records are done; the game now reads the
                                // steering-check record stream: five records
                                // (7, 7, 22, 10, 7 bytes) at 0x35, 0x3C,
                                // 0x43, 0x59, 0x63, advancing by each record's
                                // length. The real board runs the self-test
                                // asynchronously, so the first record only
                                // appears once STEER_DELAY has passed.
                                let off = arg(2) as i32;
                                let step = board.str_steer_count as usize;
                                if step >= 5 {
                                    rep.push(0); // check stream finished
                                } else if off != board.str_steer_off {
                                    // The game advanced to the next offset;
                                    // serve the next check record. The first
                                    // one waits for the async self-test delay.
                                    let ready = if step == 0 {
                                        let now = Instant::now();
                                        let since = *board.str_steering_since.get_or_insert(now);
                                        now.duration_since(since) >= STEER_DELAY
                                    } else {
                                        true
                                    };
                                    if ready {
                                        let record = str_check_record(step);
                                        rep.push(record.len() as u8);
                                        rep.extend_from_slice(&record);
                                        board.str_steer_off = off;
                                        board.str_steer_count = step as u32 + 1;
                                        log!("jvs: STR check record {} ({} bytes) at off {off:02x}", step, record.len());
                                    } else {
                                        rep.push(0);
                                    }
                                } else {
                                    rep.push(0); // still polling the same offset
                                }
                            } else {
                                rep.push(0);
                            }
                        }
                    } else {
                        rep.push(0); // form A is a presence probe
                    }
                    4
                }
                0x16 => {
                    board.str_served = -1;
                    board.str_steering_since = None;
                    board.str_steer_off = -1;
                    board.str_steer_count = 0;
                    4
                }
                sub => {
                    log!("jvs: unknown Namco command 70 {sub:02x}");
                    rep.push(1);
                    cmds.len() - i
                }
            },
            0x78..=0x80 => {
                // 0x78-0x7A: the cabinet's LEDs (Mario Kart Arcade GP DX), 9 RGB LEDs each, 4 bits
                // a colour from the first byte's high nibble: to the network outputs as
                // led<n>_r / _g / _b (0-15, n 0..26, the colours' order supposed)
                if (0x78..=0x7A).contains(&cmds[i]) && cmds.len() >= i + 15 && wal_payload_common::outputs::enabled() {
                    let first = (cmds[i] - 0x78) as usize * 9;
                    for k in 0..27 {
                        let b = cmds[i + 1 + k / 2];
                        let v = if k % 2 == 1 { b & 0x0F } else { b >> 4 };
                        wal_payload_common::outputs::set(&format!("led{}_{}", first + k / 3, ["r", "g", "b"][k % 3]), v as i32);
                    }
                }
                15
            }
            c => {
                log!("jvs: unknown command {c:02x}");
                *rep.last_mut().unwrap() = 0x02; // parameter error
                cmds.len() - i
            }
        };
    }
    let mut e = Encoder::new();
    e.extend(&rep);
    e.finish()
}
