//! Satellite I/O board of Mario Party Fushigi no Challenge World (`WAL_TYPEX_MPR_IO_PORT`, COM1).
//!
//! Text protocol, lines ending with LF, one frame each way per poll. The game
//! (`cMprSatelliteMechaSerial`) sends `/S`, then once set up `LP:<a>,<b>` (lamps),
//! `SW:<a>,<b>`, `ST:0,<a>,<b>`, `C<n>:<a>,<b>`, `Y<n>:<a>,<b>`, `H<n>:<command>,<medals>`
//! (hopper request) for both seats `n` = 1-2, then `/E` and ETX (0x03). The board answers
//! `/S`, `:V,<board>,<version>`, `DP:<lo>,<hi>` (DIP switches, hex), `S<n>:<state>,<on>,<off>`
//! (switch words, hex: state, edges since the last frame), `C<n>:0,<medals>` and
//! `Y<n>:0,<coins>` (accepted since the last frame: a counter change is added once),
//! `H<n>:<command>,<medals>,<paid>,<error>` (hopper), `ST:0,0,0` (errors), `/E`, ETX.
//!
//! Switch bits (`tagSwBit`): 0 JUMP, 1 PAY, 2 medal sensor, 3 medal error, 4 hopper sensor,
//! 5 hopper error, 6 TEST, 7 SEND, 8 BACK, 9 CANCEL, 10 satellite key, 11 door, 12 coin,
//! 13 debug. Seat 2 (the satellite's screen) is played by player 1, seat 1 by player 2.
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

use wal_payload_common::mapping::ButtonMap;
use wal_payload_common::{log, serial};

const SEATS: usize = 2;

const NATIVES: &[(&str, u32)] = &[
    ("jump", 1 << 0),
    ("pay", 1 << 1),
    ("medal", 1 << 2),
    ("test", 1 << 6),
    ("send", 1 << 7),
    ("back", 1 << 8),
    ("cancel", 1 << 9),
    ("key", 1 << 10),
    ("door", 1 << 11),
    ("coin", 1 << 12),
];

/// Virtual stick -> switch; games override with `WAL_MAP` (profile `native_map`).
const DEFAULT_MAP: &[(&str, &str)] = &[
    ("b1", "jump"),
    ("start", "jump"),
    ("b2", "pay"),
    ("coin", "medal"),
    ("test", "test"),
    ("b3", "send"),
    ("b4", "back"),
    ("service", "cancel"),
];

const MEDAL: u32 = 1 << 2;
const COIN: u32 = 1 << 12;

struct Board {
    map: ButtonMap<u32>,
    rx: Vec<u8>,
    pressed: [u32; SEATS],
    /// Medals / coins inserted, reported once then cleared.
    medals: [u32; SEATS],
    coins: [u32; SEATS],
    /// Hopper: request being paid, medals paid.
    hopper: [(u32, u32, u32); SEATS],
    dip: u32,
    last: std::collections::HashMap<String, String>,
}

static BOARD: Mutex<Option<Board>> = Mutex::new(None);
static TRACE: AtomicUsize = AtomicUsize::new(0);

pub(crate) fn init() {
    state_trace::init();
    center::init();
    // the center and its satellites on other PCs (WAL_LINK): the MT network's UDP broadcasts
    if wal_payload_common::link::init() > 0 {
        log!("mprio: linked, cabinet {}", wal_payload_common::link::cabinet());
    }
    satellite_number();
    // the satellite's LED board (`cMprLedControl`): a frame of 4-byte LED records (the LED's
    // number * 2 + 1, then its colour, every byte even) ended by 0xFF, sent when the LEDs
    // change; the board acknowledges each frame with ACK (0x06), awaited 200 ms (15 missing:
    // error 5101, the COM2 port's)
    if let Some(port) = std::env::var("WAL_TYPEX_MPR_LED_PORT").ok().filter(|p| !p.trim().is_empty()) {
        serial::install(port.trim(), led);
    }
    let Some(port) = std::env::var("WAL_TYPEX_MPR_IO_PORT").ok().filter(|p| !p.trim().is_empty()) else { return };
    let dip = std::env::var("WAL_TYPEX_MPR_DIPSW").ok().and_then(|v| u32::from_str_radix(v.trim().trim_start_matches("0x"), 16).ok()).unwrap_or(0);
    *BOARD.lock().unwrap() = Some(Board {
        map: ButtonMap::new(NATIVES, DEFAULT_MAP),
        rx: Vec::new(),
        pressed: [0; SEATS],
        medals: [0; SEATS],
        coins: [0; SEATS],
        hopper: [(0, 0, 0); SEATS],
        dip,
        last: Default::default(),
    });
    serial::install(port.trim(), process);
    log!("mprio: satellite I/O board on {port}, DIP {dip:#06x}");
}

/// The switches of seat `seat` (0-based): the satellite's screen and touch panel are seat 2's
/// (player 1 inserting medals into seat 1 saw no credit, its PAY paid them back), so player 1
/// plays seat 2, player 2 seat 1.
/// Medals a press of the medal button inserts (`WAL_TYPEX_MPR_MEDALS_PER_COIN`, default 10).
fn medals_per_coin() -> u32 {
    static N: std::sync::OnceLock<u32> = std::sync::OnceLock::new();
    *N.get_or_init(|| std::env::var("WAL_TYPEX_MPR_MEDALS_PER_COIN").ok().and_then(|v| v.trim().parse().ok()).filter(|&n| n > 0).unwrap_or(10))
}

fn pressed(map: &ButtonMap<u32>, seat: usize) -> u32 {
    let stick = wal_payload_common::input(SEATS - 1 - seat);
    let mut bits = 0;
    map.for_each_pressed(&stick, |b| bits |= b);
    bits
}

/// `WAL_TYPEX_MPR_SATELLITE` (1-3): this satellite's number (seats 1-2, 3-4, 5-6), an operator
/// setting of its backup (bits 1 and 2 of its first word), answered by its getter (the split
/// screen's satellites on one PC, each its own).
fn satellite_number() {
    use windows_sys::Win32::System::Memory::{PAGE_EXECUTE_READWRITE, VirtualProtect};
    let Some(n) = std::env::var("WAL_TYPEX_MPR_SATELLITE").ok().and_then(|v| v.trim().parse::<u8>().ok()).filter(|n| (1..=3).contains(n)) else {
        return;
    };
    // mov eax,[ecx+4]; mov eax,[eax]; test al,4; je +6; mov eax,3; ret
    const GETTER: [u8; 15] = [0x8B, 0x41, 0x04, 0x8B, 0x00, 0xA8, 0x04, 0x74, 0x06, 0xB8, 0x03, 0x00, 0x00, 0x00, 0xC3];
    let img = unsafe {
        let base = windows_sys::Win32::System::LibraryLoader::GetModuleHandleW(std::ptr::null()) as *const u8;
        let pe = base.add(*(base.add(0x3C) as *const u32) as usize);
        std::slice::from_raw_parts(base, *(pe.add(0x50) as *const u32) as usize)
    };
    let Some(at) = img.windows(GETTER.len()).position(|w| w == GETTER) else {
        return log!("mprio: satellite number getter not found");
    };
    let p = (img.as_ptr() as usize + at) as *mut u8;
    let code = [0xB8, n, 0, 0, 0, 0xC3];
    let mut old = 0;
    unsafe {
        VirtualProtect(p.cast(), code.len(), PAGE_EXECUTE_READWRITE, &mut old);
        std::ptr::copy_nonoverlapping(code.as_ptr(), p, code.len());
        VirtualProtect(p.cast(), code.len(), old, &mut old);
    }
    log!("mprio: satellite {n} (getter at {:#x})", p as usize);
}

fn led(data: &[u8]) -> Vec<u8> {
    if data.contains(&0xFF) { vec![0x06] } else { Vec::new() }
}

fn process(data: &[u8]) -> Vec<u8> {
    let mut guard = BOARD.lock().unwrap();
    let Some(board) = guard.as_mut() else { return Vec::new() };
    board.rx.extend_from_slice(data);
    let Some(end) = board.rx.iter().position(|b| *b == 0x03) else { return Vec::new() };
    let frame: Vec<u8> = board.rx.drain(..=end).collect();
    let text = String::from_utf8_lossy(&frame[..end]).into_owned();

    for line in text.split('\n').map(str::trim).filter(|l| l.len() > 2 && !l.starts_with('/')) {
        let (key, value) = line.split_once(':').unwrap_or((line, ""));
        if board.last.insert(key.to_string(), value.to_string()).as_deref() != Some(value) && TRACE.fetch_add(1, Ordering::Relaxed) < 400 {
            log!("mprio: <- {line}");
        }
        // hopper request: H<n>:<command>,<medals>
        if let Some(n) = key.strip_prefix('H').and_then(|n| n.parse::<usize>().ok()).filter(|n| (1..=SEATS).contains(n)) {
            let mut f = value.split(',').map(|v| v.trim().parse::<u32>().unwrap_or(0));
            let (command, medals) = (f.next().unwrap_or(0), f.next().unwrap_or(0));
            let h = &mut board.hopper[n - 1];
            if (command, medals) != (h.0, h.1) {
                *h = (command, medals, 0);
                if command != 0 && medals != 0 {
                    log!("mprio: seat {n} hopper pays {medals} medals (command {command})");
                }
            } else if command != 0 && h.2 < medals {
                h.2 += 1;
            }
        }
    }

    let mut out = format!("/S\n:V,MPRIO,1.00\nDP:{:x},{:x}\n", board.dip & 0xFF, board.dip >> 8);
    for seat in 0..SEATS {
        let now = pressed(&board.map, seat);
        let before = std::mem::replace(&mut board.pressed[seat], now);
        let (on, off) = (now & !before, before & !now);
        if on & MEDAL != 0 {
            board.medals[seat] += medals_per_coin();
        }
        if on & COIN != 0 {
            board.coins[seat] += 1;
        }
        let n = seat + 1;
        out.push_str(&format!("S{n}:{now:x},{on:x},{off:x}\n"));
        out.push_str(&format!("C{n}:0,{}\n", std::mem::take(&mut board.medals[seat])));
        out.push_str(&format!("Y{n}:0,{}\n", std::mem::take(&mut board.coins[seat])));
        let (command, medals, paid) = board.hopper[seat];
        out.push_str(&format!("H{n}:{command},{medals},{paid},0\n"));
    }
    out.push_str("ST:0,0,0\n/E\n\u{3}");
    out.into_bytes()
}

/// Research (`WAL_TYPEX_MPR_STATE_TRACE=<address>`, hex): the boot sequence's update method at
/// this address (`push ebp; mov ebp,esp; sub esp,imm8`, thiscall, no argument) logs its state
/// (`this + 0x28`) when it changes.
mod state_trace {
    use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering};
    use wal_payload_common::log;
    type P = *mut std::ffi::c_void;
    static ORIG: AtomicUsize = AtomicUsize::new(0);
    static LAST: AtomicU32 = AtomicU32::new(u32::MAX);
    unsafe extern "thiscall" fn update(this: P) {
        let state = unsafe { *((this as usize + 0x28) as *const u32) };
        if LAST.swap(state, Ordering::Relaxed) != state {
            log!("mprio: boot state {state:#x} ({this:p})");
        }
        let f: unsafe extern "thiscall" fn(P) = unsafe { std::mem::transmute(ORIG.load(Ordering::Relaxed)) };
        unsafe { f(this) }
    }
    pub(super) fn init() {
        let Some(at) = std::env::var("WAL_TYPEX_MPR_STATE_TRACE").ok().and_then(|v| usize::from_str_radix(v.trim().trim_start_matches("0x"), 16).ok()) else { return };
        let prologue = unsafe { std::slice::from_raw_parts(at as *const u8, 6) }.to_vec();
        if prologue[..5] != [0x55, 0x8B, 0xEC, 0x83, 0xEC] {
            log!("mprio: no update method at {at:#x}");
            return;
        }
        if let Some(orig) = unsafe { wal_payload_common::patches::detour(at, &prologue, update as *const () as usize) } {
            ORIG.store(orig, Ordering::Relaxed);
            log!("mprio: boot state traced at {at:#x}");
        }
    }
}

/// The center PC's two I/O boards (`WAL_TYPEX_MPR_CENTER_IO=COM1,COM2`): the medal field's
/// mechanics (roulette "kurun", lifter, mixer, pockets, the medal channels between stations).
/// Text frames like the satellite's, lines ending with CR LF: the center sends `/V` (version)
/// or `/S`, unit lines `<unit>:<hex>,...`, `/E`, then ETX; the board answers `/S`, its lines,
/// `/E`, ETX. A version answer is `V:<board name>`, `<version>`, `<hex number>` on three lines.
/// Units (`EIO_UNIT_NAME`): KR roulette, KS roulette speed, ME meters, SW switches, DB debug,
/// E1 errors, KM mixer, KX roulette cover, LX LEDs, SX / DX / E2 second board's switches, debug,
/// errors, BX balls.
pub(crate) use center::{ROLL, ball_state};

mod center {
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use wal_payload_common::{log, serial};

    static RX: [Mutex<Vec<u8>>; 2] = [Mutex::new(Vec::new()), Mutex::new(Vec::new())];
    static LAST: Mutex<Vec<String>> = Mutex::new(Vec::new());
    static TRACE: AtomicUsize = AtomicUsize::new(0);

    pub(super) fn init() {
        let Ok(ports) = std::env::var("WAL_TYPEX_MPR_CENTER_IO") else { return };
        let mut ports = ports.split(',').map(str::trim);
        if let Some(p) = ports.next() {
            serial::install(p, board1);
        }
        if let Some(p) = ports.next() {
            serial::install(p, board2);
        }
        log!("mprio: center I/O boards emulated ({})", std::env::args().skip(1).collect::<Vec<_>>().join(" "));
        // the split screen's roulette (`overlay`): shown while a ball rolls and a few seconds
        // after it falls
        if wal_payload_common::split_capture::active() {
            std::thread::spawn(|| loop {
                let rolling = BALLS.lock().unwrap().next.is_some();
                let fell = LAST_FALL.lock().unwrap().is_some_and(|t| t.elapsed() < SHOWN_AFTER_FALL);
                wal_payload_common::split_capture::set_attention(rolling || fell);
                std::thread::sleep(std::time::Duration::from_millis(100));
            });
        }
    }

    /// When the last ball fell, and how long the roulette stays shown after.
    static LAST_FALL: Mutex<Option<std::time::Instant>> = Mutex::new(None);
    const SHOWN_AFTER_FALL: std::time::Duration = std::time::Duration::from_secs(5);

    /// Each board's units and the center's last command line for each (hex values).
    const UNITS: [&[&str]; 2] = [&["KR", "KS", "ME", "E1", "KM"], &["KX", "E2", "BX", "DX"]];
    static COMMANDS: Mutex<Vec<(usize, String, Vec<u32>)>> = Mutex::new(Vec::new());

    /// The board's answer for one unit (formats of the firmware): the center's two command
    /// values first (the command acknowledged), then the unit's state, idle.
    fn unit(board: usize, key: &str, arg: &dyn Fn(usize) -> u32) -> String {
        let (a, b) = (arg(0), arg(1));
        match (board, key) {
            // roulette: the command it runs (9: turning, the balls falling into its pockets,
            // `b` of them awaited), else 8: stopped and ready
            (0, "KR") => {
                // the last command (`KR:0,0` on the polls after it: none), the status, the balls
                // launched (the center's pockets count no more balls than launched: else error
                // 2101-2118, MAIN POCKET n ERROR; back to 0: its counts reset)
                let balls = BALLS.lock().unwrap();
                let (a, b) = balls.command;
                let launched = if a == 9 { (balls.fallen + 1).min(b) } else { 0 };
                format!("KR:{a:x},{b:x},{:x},{launched:x},0,0", if a == 9 { 9 } else { 8 })
            }
            (0, "KM") => format!("KM:{a:x},{b:x}"),
            (0, "KS") => format!("KS:{a:x},{b:x},0"),
            (0, "ME") => format!("ME:{a:x},{b:x},0"),
            (0, "E1") => format!("E1:{a:x},{b:x},0"),
            (1, "E2") => format!("E2:{a:x},{b:x},0"),
            // roulette cover: at the commanded position
            (1, "KX") => format!("KX:{a:x},{b:x},{b:x}"),
            // balls: a ball fallen into a pocket, once ([`balls`]), else none (sequence 0x10)
            (1, "BX") => balls(),
            (1, "DX") => format!("DX:{a:x},{b:x},0,0,0,0,0"),
            _ => String::new(),
        }
    }

    /// The roulette's balls: while the roulette turns for `n` balls (`KR:9,n`), one is launched,
    /// falls into a pocket a few seconds later, the next launched, until `n` fell
    /// (`BX:<pocket 'A'..>,0,0,<sequence>,0`, the sequence one more each ball; the center counts
    /// the balls, `+0x454` of its board object).
    /// Pockets 0-17 (18-20 are the lucky gates).
    struct Balls {
        command: (u32, u32),
        fallen: u32,
        /// The rolling ball: when it falls, its pocket (chosen at launch: [`crate::mprball`]
        /// rolls it there).
        next: Option<(std::time::Instant, u32)>,
        /// The pocket of the last fallen ball (shown until the next ball is launched).
        pockets: Vec<u32>,
        sequence: u32,
        seed: u32,
    }
    static BALLS: Mutex<Balls> = Mutex::new(Balls { command: (0, 0), fallen: 0, next: None, pockets: Vec::new(), sequence: 0, seed: 0x1234_5678 });

    /// The roulette's balls for [`crate::mprball`]: the rolling one (when it falls, its pocket),
    /// the pocket of the last fallen one until the next is launched.
    pub(crate) fn ball_state() -> (Option<(std::time::Instant, u32)>, Vec<u32>) {
        let balls = BALLS.lock().unwrap();
        (balls.next, balls.pockets.clone())
    }

    impl Balls {
        /// Launches the next ball: its pocket drawn (xorshift on the clock).
        fn launch(&mut self) {
            let mut x = self.seed ^ std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.subsec_nanos());
            x ^= x << 13;
            x ^= x >> 17;
            x ^= x << 5;
            self.seed = x;
            // the previous ball leaves the picture: only the one in play is drawn
            self.pockets.clear();
            self.next = Some((std::time::Instant::now() + ROLL, x % 18));
        }
    }
    /// How long a ball rolls before it falls into a pocket.
    pub(crate) const ROLL: std::time::Duration = std::time::Duration::from_secs(4);

    /// The center's roulette command: sent once (`KR:9,1`), `KR:0,0` (none) on the next polls.
    fn roulette_command(a: u32, b: u32) {
        let mut balls = BALLS.lock().unwrap();
        if (a, b) == (0, 0) || balls.command == (a, b) {
            return;
        }
        balls.command = (a, b);
        log!("mprio: roulette command {a:x},{b:x} ({} balls fallen)", balls.fallen);
        if a == 9 {
            // a round counts its balls up (`9,1` .. `9,n`) and ends with `9,0`: the next round
            // starts again from `9,1` (counting on, no ball fell: error 2400, ROULETTE BALL STACK)
            if b == 0 || b <= balls.fallen {
                balls.fallen = 0;
                balls.next = None;
                balls.pockets.clear();
            }
            if balls.fallen < b {
                balls.launch();
            }
        } else {
            balls.fallen = 0;
            balls.next = None;
            balls.pockets.clear();
        }
    }

    fn balls() -> String {
        let mut balls = BALLS.lock().unwrap();
        let Some((_, pocket)) = balls.next.filter(|&(d, _)| std::time::Instant::now() >= d) else {
            return "BX:@,0,0,10,0".into();
        };
        balls.fallen += 1;
        balls.pockets.push(pocket);
        *LAST_FALL.lock().unwrap() = Some(std::time::Instant::now());
        balls.sequence = (balls.sequence + 1) & 0xF;
        balls.next = None;
        if balls.fallen < balls.command.1 {
            balls.launch();
        }
        log!("mprio: ball {} of {} into pocket {pocket}", balls.fallen, balls.command.1);
        format!("BX:{},0,0,{:x},0", (b'A' + pocket as u8) as char, balls.sequence)
    }

    fn board1(data: &[u8]) -> Vec<u8> {
        process(0, data)
    }
    fn board2(data: &[u8]) -> Vec<u8> {
        process(1, data)
    }

    fn process(board: usize, data: &[u8]) -> Vec<u8> {
        let mut rx = RX[board].lock().unwrap();
        rx.extend_from_slice(data);
        let Some(end) = rx.iter().position(|b| *b == 0x03) else { return Vec::new() };
        let frame: Vec<u8> = rx.drain(..=end).collect();
        let text = String::from_utf8_lossy(&frame[..end]).into_owned();
        let lines: Vec<&str> = text.split("\r\n").map(str::trim).filter(|l| !l.is_empty()).collect();
        let mut out = String::from("/S\r\n");
        let name = ["MPRA", "MPRB"][board];
        for line in &lines {
            if *line == "/V" {
                // the firmware's identity (IoBD\MPRA.bin / MPRB.bin), its version, a sum
                out.push_str(&format!("V:{name}(C) CAPCOM BUILD 2017/06/10\r\n1.00A\r\n0\r\n"));
                continue;
            }
            if line.starts_with('/') {
                continue;
            }
            let key = format!("{board}{line}");
            let mut last = LAST.lock().unwrap();
            if !last.contains(&key) && TRACE.fetch_add(1, Ordering::Relaxed) < 400 {
                log!("mprio: center {} <- {line}", board + 1);
                last.push(key);
            }
            drop(last);
            if let Some((key, value)) = line.split_once(':') {
                let v: Vec<u32> = value.split(',').map(|x| u32::from_str_radix(x.trim(), 16).unwrap_or(0)).collect();
                let mut commands = COMMANDS.lock().unwrap();
                if board == 0 && key == "KR" {
                    roulette_command(v.first().copied().unwrap_or(0), v.get(1).copied().unwrap_or(0));
                }
                match commands.iter_mut().find(|(b, k, _)| *b == board && k == key) {
                    Some(c) => c.2 = v,
                    None => commands.push((board, key.to_string(), v)),
                }
            }
        }
        if lines.iter().any(|l| *l == "/S") {
            let commands = COMMANDS.lock().unwrap();
            for key in UNITS[board] {
                let v = commands.iter().find(|(b, k, _)| *b == board && k == key).map(|c| c.2.clone()).unwrap_or_default();
                let arg = |i: usize| v.get(i).copied().unwrap_or(0);
                out.push_str(&unit(board, key, &arg));
                out.push_str("\r\n");
            }
        }
        if lines.iter().any(|l| *l == "/S") {
            // the switches, every frame (the firmware's formats)
            out.push_str(if board == 0 { "SW:36360080,0,0,64,0,0\r\n" } else { "SX:80000000,0,0\r\n" });
        }
        out.push_str("/E\r\n\u{3}");
        out.into_bytes()
    }
}
