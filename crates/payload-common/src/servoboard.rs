//! Sega's servo board: the wheel's motor board of the Lindbergh, RingEdge, RingWide, ALLS and
//! Nu driving cabinets (Initial D 6 to 8, K.O. Drive, Sonic & Sega All-Stars Racing, Sega World
//! Drivers Championship, Initial D Zero, Initial D THE ARCADE), on a serial port
//! ([`install`]). One emulation for all of them.
//!
//! The game writes 4-byte frames: a command (bit 7 set), two 7-bit values, a checksum
//! (`(c ^ v1 ^ v2) & 0x7F`). Each frame is answered in the board's answer mode (`FA`):
//! one status byte (`0x00` ready, `0x44` busy, `0x11` after the `81` / `82` settings), or four
//! bytes (below). A 14-bit value is `v1 << 7 | v2`, centered on `0x80` where signed.
//!
//! Commands:
//! * `FF` reset: the board cold (below), the short answers;
//! * `80 a b`: `b` 0 every effect off, else on (on cold); `a` 1 the short mode: the torque
//!   dropped 240 ms after the last frame, whatever the frame;
//! * `81 v`: the most force, both ways (cold `0x40`); `83 v`: the gain (cold `0x40`): the
//!   output is a level (on 127) times the gain / 0x40, held within the most force / 0x40: the
//!   game's full scale is the player's wheel's (a real board's motor gives half of it cold);
//! * `84`: the torque, -128..=127, > 0 to the left;
//! * `85 f a`: a sine, `f` its frequency in half hertz, `a` its amplitude (either 0: none);
//! * `86 s c`: the damper, coefficient `c`, times 16 / `s` above `s` = 0x10 (`s` 0 taken as 1);
//! * `87`: the spring's point, > 0 to the left, 128 counts about 90 degrees (a third of a 270
//!   degree wheel's half travel per 64 counts); `88 v 00`: the spring on (`v` 0) or off;
//!   `8B v`: its stiffness (cold `0x40`: the board centers the wheel), the most it pulls the
//!   board's full output;
//! * `9D i p` selects parameter `i` of page `p` (16 x 16), `9E` writes it (14 bits); `FB 00 p`
//!   plays page `p & 0x0F` (bit `0x10`: the other way): its torques 1 to 15 (around `0x80`)
//!   added to `84`'s one after the other, each for parameter 0's milliseconds (0: 16, at most
//!   1000). Cold: a real board's pages;
//! * `FA 00 m`: the answers' mode: `1F` short (cold); `10` four bytes, `0x80 | m` once set up
//!   (`0xA0 | m` before), the state (`01` reset, `04` looking for the encoder's index for
//!   4.05 s after `FC`, `00` set up), their checksum; `14` the same with the encoder's
//!   position (the center, `0x2000`); `00` to `0F` the values of the last command `80` to `8F`;
//!   `1D` the selected parameter's index and page, `1E` its value;
//! * `FC`: the wheel's bounds test and the encoder's index: busy the first time (short mode);
//! * `FD`: a status asked.
//!
//! The effects go to the launcher as its force feedback outputs ([`output`]): the torque (and
//! a page) as the constant force, the spring (stiffness, point, saturation), the damper and the
//! sine (strength, period), each on change and every second again. The frames also go to the
//! network outputs as they come (`RawDrive`).
//!
//! `WAL_SERVOBOARD_LOG=1` logs each command whose values change (the first of each always).

use std::sync::Mutex;
use std::time::Instant;

use wal_protocol::output;

const READY: u8 = 0x00;
const BUSY: u8 = 0x44;
const SET: u8 = 0x11;

const REPLY_SHORT: u8 = 0x1F;
const REPLY_SELECTED: u8 = 0x1D;
const REPLY_PARAMETER: u8 = 0x1E;
const REPLY_POSITION: u8 = 0x14;

const COLD_LEVEL: i32 = 0x40;
/// The spring's stiffness cold: the board centers the wheel from power on (Sonic & Sega
/// All-Stars Racing turns the spring on and sets its point, never its stiffness; Initial D and
/// Initial D THE ARCADE never touch it, the board centering their wheel).
const COLD_SPRING: i32 = 0x40;
const SHORT_MODE_MS: u64 = 240;
const INDEX_SEARCH_MS: u64 = 4050;

/// A real board's parameter pages, cold: indices 0 to 3 (the others `0x80`).
const COLD_PAGES: [[u16; 4]; 16] = [
    [0x20, 0xC0, 0x80, 0x80],
    [0x20, 0xB0, 0x80, 0x80],
    [0x20, 0xA0, 0x80, 0x80],
    [0x20, 0x90, 0x80, 0x80],
    [0x30, 0xAB, 0x80, 0x80],
    [0x40, 0xA0, 0x80, 0x80],
    [0x40, 0x90, 0x80, 0x80],
    [0x60, 0x95, 0x80, 0x80],
    [0x10, 0xC0, 0x40, 0x80],
    [0x10, 0xA0, 0x60, 0x80],
    [0x10, 0xC0, 0xC0, 0x40],
    [0x10, 0xA0, 0xA0, 0x60],
    [0x10, 0xC0, 0x40, 0x40],
    [0x10, 0xA0, 0x60, 0x60],
    [0x10, 0xC0, 0x40, 0xC0],
    [0x10, 0xA0, 0x60, 0xA0],
];

/// The force feedback outputs, in [`Board::effects`]' order.
pub const OUTPUTS: [u16; 7] = [
    output::FFB_CONSTANT,
    output::FFB_SPRING,
    output::FFB_SPRING_CENTER,
    output::FFB_SPRING_SATURATION,
    output::FFB_DAMPER,
    output::FFB_VIBRATION,
    output::FFB_VIBRATION_PERIOD,
];

/// The board's state; times in milliseconds from any origin.
pub struct Board {
    pending: Vec<u8>,
    reply_mode: u8,
    bounds_tested: bool,
    status: u8,
    set_up: bool,
    /// `FC`'s index search under way: its start.
    index_since: Option<u64>,
    /// The values of the last commands 80 to 8F.
    params: [[u8; 2]; 16],
    pages: [[u16; 16]; 16],
    selected: Option<(usize, usize)>,
    // effects
    enabled: bool,
    short_mode: bool,
    cap: i32,
    gain: i32,
    torque: i32,
    sine: (i32, i32),
    damper: (i32, i32),
    spring_on: bool,
    spring_stiffness: i32,
    spring_point: i32,
    /// `FB`'s page playing: page, the other way, its start.
    page: Option<(usize, bool, u64)>,
    last_frame: u64,
}

impl Default for Board {
    fn default() -> Self {
        let mut b = Board {
            pending: Vec::new(),
            reply_mode: REPLY_SHORT,
            bounds_tested: false,
            status: READY,
            set_up: false,
            index_since: None,
            params: [[0; 2]; 16],
            pages: [[0x80; 16]; 16],
            selected: Some((0, 0)),
            enabled: true,
            short_mode: false,
            cap: COLD_LEVEL,
            gain: COLD_LEVEL,
            torque: 0,
            sine: (0, 0),
            damper: (1, 0),
            spring_on: true,
            spring_stiffness: COLD_SPRING,
            spring_point: 0,
            page: None,
            last_frame: 0,
        };
        b.cold();
        b
    }
}

impl Board {
    /// The board cold (power on, `FF`).
    fn cold(&mut self) {
        for (page, cold) in self.pages.iter_mut().zip(COLD_PAGES) {
            *page = [0x80; 16];
            page[..4].copy_from_slice(&cold);
        }
        self.selected = Some((0, 0));
        self.enabled = true;
        self.short_mode = false;
        self.cap = COLD_LEVEL;
        self.gain = COLD_LEVEL;
        self.torque = 0;
        self.sine = (0, 0);
        self.damper = (1, 0);
        self.spring_on = true;
        self.spring_stiffness = COLD_SPRING;
        self.spring_point = 0;
        self.page = None;
    }

    /// The bytes the game wrote: the answers, and whether older answers are to be dropped
    /// (a reset, a 4-byte mode's first answer).
    pub fn write(&mut self, data: &[u8], now: u64, mut frame_seen: impl FnMut(&[u8; 4])) -> (Vec<u8>, bool) {
        self.pending.extend_from_slice(data);
        let mut out = Vec::new();
        let mut drop_older = false;
        loop {
            // a frame starts with a command, its other bytes 7-bit
            while self.pending.first().is_some_and(|b| b & 0x80 == 0) {
                self.pending.remove(0);
            }
            if self.pending.len() < 4 {
                break;
            }
            let f: [u8; 4] = self.pending[..4].try_into().unwrap();
            self.pending.drain(..4);
            frame_seen(&f);
            let reset = f[0] == 0xFF;
            // the reset answered in the mode it ends
            let before = if reset { Some(self.answer(f[0], now)) } else { None };
            self.frame(&f, now);
            let a = before.unwrap_or_else(|| self.answer(f[0], now));
            if reset || (f[0] == 0xFA && self.reply_mode != REPLY_SHORT) {
                out.clear();
                drop_older = true;
            }
            out.extend(a);
        }
        (out, drop_older)
    }

    fn frame(&mut self, f: &[u8; 4], now: u64) {
        let (v1, v2) = (f[1] & 0x7F, f[2] & 0x7F);
        let value = ((v1 as i32) << 7 | v2 as i32) - 0x80;
        self.last_frame = now;
        if (0x80..=0x8F).contains(&f[0]) {
            self.params[(f[0] & 0x0F) as usize] = [v1, v2];
        }
        match f[0] {
            0x80 => {
                self.short_mode = v1 == 0x01;
                self.enabled = v2 != 0;
            }
            0x81 => self.cap = v1 as i32,
            0x83 => self.gain = v1 as i32,
            0x84 => self.torque = value,
            0x85 => self.sine = (v1 as i32, v2 as i32),
            0x86 => self.damper = (v1.max(1) as i32, v2 as i32),
            0x87 => self.spring_point = value,
            0x88 => self.spring_on = v1 == 0,
            0x8B => self.spring_stiffness = v1 as i32,
            0x9D => self.selected = (v1 < 16 && v2 < 16).then_some((v1 as usize, v2 as usize)),
            0x9E => {
                if let Some((i, p)) = self.selected {
                    self.pages[p][i] = (v1 as u16) << 7 | v2 as u16;
                }
            }
            0xFB => self.page = Some(((v2 & 0x0F) as usize, v2 & 0x10 != 0, now)),
            0xFA => {
                if v2 <= 0x10 || [REPLY_POSITION, REPLY_SELECTED, REPLY_PARAMETER, REPLY_SHORT].contains(&v2) {
                    self.reply_mode = v2;
                }
            }
            0xFC => {
                self.index_since = Some(now);
                self.set_up = false;
                self.status = if self.bounds_tested { READY } else { BUSY };
                self.bounds_tested = true;
                return;
            }
            0xFF => {
                self.cold();
                self.reply_mode = REPLY_SHORT;
                self.set_up = false;
                self.index_since = None;
                self.params = [[0; 2]; 16];
            }
            _ => {}
        }
        self.status = READY;
    }

    /// A frame's answer, in the current mode.
    fn answer(&mut self, command: u8, now: u64) -> Vec<u8> {
        if self.reply_mode == REPLY_SHORT {
            return vec![if command == 0x81 || command == 0x82 { SET } else { self.status }];
        }
        if self.index_since.is_some_and(|t| now.saturating_sub(t) >= INDEX_SEARCH_MS) {
            self.index_since = None;
            self.set_up = true;
        }
        let head = (if self.set_up { 0x80 } else { 0xA0 }) | self.reply_mode;
        let (b1, b2) = match self.reply_mode {
            m @ 0x00..=0x0F => (self.params[m as usize][0], self.params[m as usize][1]),
            REPLY_SELECTED => self.selected.map_or((0, 0), |(i, p)| (i as u8, p as u8)),
            REPLY_PARAMETER => {
                let v = self.selected.map_or(0, |(i, p)| self.pages[p][i]);
                ((v >> 7) as u8 & 0x7F, v as u8 & 0x7F)
            }
            REPLY_POSITION => (0x40, 0x00),
            _ => (0x00, if self.index_since.is_some() { 0x04 } else if self.set_up { 0x00 } else { 0x01 }),
        };
        vec![head, b1, b2, (head ^ b1 ^ b2) & 0x7F]
    }

    /// A level on 127 as the output, a fraction of the player's wheel's strength (-1..=1): the
    /// game's full scale the wheel's (the launcher's gains set the feel), the gain and the most
    /// force relative to their cold values (`81 30`: three quarters at most). The real motor's
    /// half under the cold gain left out: Initial D's centering torques were too weak to feel.
    fn out(&self, level: f64) -> f64 {
        let cap = (self.cap as f64 / COLD_LEVEL as f64).min(1.0);
        (level / 127.0 * self.gain as f64 / COLD_LEVEL as f64).clamp(-cap, cap)
    }

    /// The page's torque now (around 0); the page over: none playing.
    fn page_torque(&mut self, now: u64) -> i32 {
        let Some((page, invert, start)) = self.page else { return 0 };
        let step = match self.pages[page][0] {
            0 => 16,
            s => (s as u64).min(1000),
        };
        let index = 1 + now.saturating_sub(start) / step;
        if index > 15 {
            self.page = None;
            return 0;
        }
        let t = self.pages[page][index as usize] as i32 - 0x80;
        if invert { -t } else { t }
    }

    /// The effects now, protocol scale, in [`OUTPUTS`]' order.
    pub fn effects(&mut self, now: u64) -> [i32; 7] {
        let max = output::FFB_MAX as f64;
        let scale = |v: f64| (v * max).round() as i32;
        if !self.enabled {
            return [0, 0, 0, output::FFB_MAX, 0, 0, 0];
        }
        let t = (self.torque + self.page_torque(now)).clamp(-127, 127);
        let torque = if self.short_mode && now.saturating_sub(self.last_frame) > SHORT_MODE_MS { 0.0 } else { self.out(t as f64) };
        let (spring, saturation) =
            if self.spring_on && self.spring_stiffness != 0 { (self.out(self.spring_stiffness as f64), self.out(127.0)) } else { (0.0, 1.0) };
        // 128 counts about 90 degrees: of a 270 degree wheel's 135 degree half travel
        let point = (self.spring_point as f64 * 90.0 / 128.0 / 135.0).clamp(-1.0, 1.0);
        let (speed, coefficient) = self.damper;
        let damper = self.out(coefficient as f64 * if speed > 0x10 { 16.0 / speed as f64 } else { 1.0 });
        let (frequency, amplitude) = self.sine;
        let (sine, period) = if frequency > 0 && amplitude > 0 { (self.out(amplitude as f64), 2000 / frequency) } else { (0.0, 0) };
        // > 0 to the left on the board, to the right in the outputs
        [scale(-torque), scale(spring), scale(-point), scale(saturation), scale(damper), scale(sine), period]
    }

    /// Effects that change with time alone: the short mode's drop, a page.
    pub fn timed(&self) -> bool {
        self.short_mode || self.page.is_some()
    }
}

#[cfg(windows)]
mod port {
    use super::*;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::OnceLock;

    use crate::{log, send_output, serial};

    static BOARD: Mutex<Option<Board>> = Mutex::new(None);
    static PORT: OnceLock<String> = OnceLock::new();
    static LOG: AtomicBool = AtomicBool::new(false);
    static START: OnceLock<Instant> = OnceLock::new();

    fn now() -> u64 {
        START.get_or_init(Instant::now).elapsed().as_millis() as u64
    }

    /// The servo board on `port` (e.g. `COM1`).
    pub fn install(port: &str) {
        if PORT.set(port.to_string()).is_err() {
            return;
        }
        LOG.store(std::env::var("WAL_SERVOBOARD_LOG").is_ok_and(|v| v.trim() == "1"), Ordering::Relaxed);
        *BOARD.lock().unwrap() = Some(Board::default());
        serial::install(port, write);
        std::thread::spawn(effects_thread);
        log!("servoboard: on {port}");
    }

    fn write(data: &[u8]) -> Vec<u8> {
        // the frames as they come, for the network outputs
        crate::outputs::drive(data);
        let mut guard = BOARD.lock().unwrap();
        let Some(board) = guard.as_mut() else { return Vec::new() };
        let (answers, drop_older) = board.write(data, now(), log_frame);
        let effects = board.effects(now());
        drop(guard);
        if drop_older && let Some(port) = PORT.get() {
            serial::clear(port);
        }
        send(effects, false);
        answers
    }

    fn log_frame(f: &[u8; 4]) {
        static LAST: Mutex<[u16; 256]> = Mutex::new([0; 256]);
        static LOGGED: Mutex<u32> = Mutex::new(0);
        let values = 0x8000 | (f[1] as u16) << 8 | f[2] as u16;
        let previous = std::mem::replace(&mut LAST.lock().unwrap()[f[0] as usize], values);
        if f[0] == 0xFD || previous == values {
            return;
        }
        let mut logged = LOGGED.lock().unwrap();
        if (previous == 0 || LOG.load(Ordering::Relaxed)) && *logged < 1000 {
            *logged += 1;
            log!("servoboard: {f:02X?}");
        }
    }

    /// The effects to the launcher, on change (`all`: every one again).
    fn send(effects: [i32; 7], all: bool) {
        static SENT: Mutex<[Option<i32>; 7]> = Mutex::new([None; 7]);
        let mut sent = SENT.lock().unwrap();
        for (i, (id, value)) in OUTPUTS.into_iter().zip(effects).enumerate() {
            if all || sent[i] != Some(value) {
                sent[i] = Some(value);
                send_output(0, id, value);
            }
        }
    }

    /// The short mode's drop and a page's torques between the frames (every 4 ms), every
    /// effect again each second (a launcher connecting late).
    fn effects_thread() {
        let mut refreshed = Instant::now();
        loop {
            std::thread::sleep(std::time::Duration::from_millis(4));
            let all = refreshed.elapsed().as_secs() >= 1;
            let effects = {
                let mut guard = BOARD.lock().unwrap();
                let Some(board) = guard.as_mut() else { continue };
                if !all && !board.timed() {
                    continue;
                }
                board.effects(now())
            };
            if all {
                refreshed = Instant::now();
            }
            send(effects, all);
        }
    }
}

#[cfg(windows)]
pub use port::install;

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(c: u8, v1: u8, v2: u8) -> [u8; 4] {
        [c, v1, v2, (c ^ v1 ^ v2) & 0x7F]
    }

    fn write(b: &mut Board, frames: &[[u8; 4]], now: u64) -> Vec<u8> {
        b.write(&frames.concat(), now, |_| {}).0
    }

    #[test]
    fn short_answers() {
        let mut b = Board::default();
        assert_eq!(write(&mut b, &[frame(0xFF, 0, 0), frame(0x81, 0x40, 0), frame(0x80, 0, 1)], 0), [READY, SET, READY]);
        // the bounds test busy once
        assert_eq!(write(&mut b, &[frame(0xFC, 0, 0), frame(0xFD, 0, 0), frame(0xFC, 0, 0)], 0), [BUSY, READY, READY]);
    }

    #[test]
    fn long_answers() {
        let mut b = Board::default();
        let (a, drop_older) = b.write(&[frame(0xFA, 0, 0x10), frame(0xFC, 0, 0)].concat(), 0, |_| {});
        assert!(drop_older);
        // not set up, reset; then looking for the index
        assert_eq!(a, [0xB0, 0, 1, 0x31, 0xB0, 0, 4, 0x34]);
        assert_eq!(write(&mut b, &[frame(0xFD, 0, 0)], INDEX_SEARCH_MS), [0x90, 0, 0, 0x10]);
        // the values of 80 read back
        write(&mut b, &[frame(0xFA, 0, 0x00)], 5000);
        assert_eq!(write(&mut b, &[frame(0x80, 1, 1)], 5000), [0x80, 1, 1, 0]);
        // the reset answered in the mode it ends, then short
        assert_eq!(write(&mut b, &[frame(0xFF, 0, 0), frame(0xFD, 0, 0)], 5000), [0x80, 1, 1, 0, READY]);
    }

    #[test]
    fn torque_gain_and_cap() {
        let mut b = Board::default();
        // 84 01 7F: +127 (to the left); cold gain and most force: the wheel's full force, left
        write(&mut b, &[frame(0x84, 0x01, 0x7F)], 0);
        assert_eq!(b.effects(0)[0], -10000);
        // Initial D's most force 0x30: three quarters
        write(&mut b, &[frame(0x81, 0x30, 0x40)], 0);
        assert_eq!(b.effects(0)[0], -7500);
        // half the cold gain
        write(&mut b, &[frame(0x81, 0x40, 0), frame(0x83, 0x20, 0)], 0);
        assert_eq!(b.effects(0)[0], -5000);
        // 84 00 01: -127, to the right
        write(&mut b, &[frame(0x84, 0x00, 0x01)], 0);
        assert_eq!(b.effects(0)[0], 5000);
        // effects off
        write(&mut b, &[frame(0x80, 0, 0)], 0);
        assert_eq!(b.effects(0)[0], 0);
    }

    #[test]
    fn spring_damper_sine() {
        let mut b = Board::default();
        // the cold spring: centered, half the most it pulls
        let e = b.effects(0);
        assert_eq!((e[1], e[2], e[3]), (5039, 0, 10000));
        // stiffness, its point 64 counts to the left: a third of the half travel
        write(&mut b, &[frame(0x8B, 0x7F, 0), frame(0x87, 0x01, 0x40)], 0);
        let e = b.effects(0);
        assert_eq!((e[1], e[2], e[3]), (10000, -3333, 10000));
        write(&mut b, &[frame(0x88, 0x01, 0)], 0);
        assert_eq!(b.effects(0)[1], 0);
        // a reset: the cold spring again
        write(&mut b, &[frame(0xFF, 0, 0)], 0);
        assert_eq!(b.effects(0)[1], 5039);
        // damper 86 40 40: 0x40 * 16 / 0x40, a level of 16
        write(&mut b, &[frame(0x86, 0x40, 0x40)], 0);
        assert_eq!(b.effects(0)[4], 1260);
        // sine at 10 Hz (20 half hertz)
        write(&mut b, &[frame(0x85, 20, 0x7F)], 0);
        assert_eq!(&b.effects(0)[5..], &[10000, 100]);
    }

    #[test]
    fn short_mode_and_page() {
        let mut b = Board::default();
        write(&mut b, &[frame(0x80, 1, 1), frame(0x84, 0x01, 0x7F)], 0);
        assert_eq!(b.effects(100)[0], -10000);
        assert_eq!(b.effects(300)[0], 0);
        // page 0: step 0x20 ms, its torque 1 0xC0 (+64, to the left)
        write(&mut b, &[frame(0x80, 0, 1), frame(0x84, 0x01, 0x00), frame(0xFB, 0, 0)], 1000);
        assert!(b.timed());
        assert_eq!(b.effects(1000)[0], -5039);
        assert_eq!(b.effects(1000 + 0x20)[0], 0);
        b.effects(1000 + 16 * 0x20);
        assert!(!b.timed());
    }

    #[test]
    fn resync() {
        let mut b = Board::default();
        // a stray byte before the frame
        assert_eq!(write(&mut b, &[[0x12, 0x81, 0x40, 0x00]], 0).len(), 0);
        assert_eq!(b.write(&[0x01, 0x80, 0x01], 0, |_| {}).0, [SET]);
    }
}
