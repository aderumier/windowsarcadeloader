//! Split screen: two to four instances of a game on one PC, one per player, linked through the
//! loopback network as cabinets 1 to 4 (`WAL_SPLITSCREEN`, off by default; how many:
//! `WAL_SPLITSCREEN_PLAYERS`, 2 by default).
//!
//! A game opts in with `splitscreen: true` in its profile (the GUI's Common options then show
//! `WAL_SPLITSCREEN`, Batocera's SPLITSCREEN sets it), and its payload links its
//! cabinets ([`crate::config::LINK_ENV`]).

//! On, `run` starts the launcher again for each instance (`--split-instance <n>`), the second
//! once the first one's game starts (its input server listening: the prefix ready, no two
//! launchers setting it up at once), and ends both when one ends. Each instance ([`apply`]):
//!
//! * its own input port (the profile's, plus n - 1): player n's devices play its player 1
//!   ([`player_frame`], the force feedback back to them: [`player_output`]), each device a
//!   player of its own (a gamepad does not join a wheel on P1);
//! * cabinet n of the link, on its own loopback address (127.0.0.(n + 1)), cabinet 1 the master;
//! * its own wine prefix (`<prefix>-split<n>`, unpacked from the first one's archive), run
//!   directory and game writes (a SquashFS image's overlay, a dump folder's too:
//!   [`crate::squashfs::Mount`] with a `-<n>` suffix);
//! * its window placed by the payload (payload-common `window.rs`): side by side (`vertical`),
//!   one above the other (`horizontal`) or on its own monitor (`monitors`), the game's aspect
//!   (`WAL_SPLITSCREEN_ASPECT`) kept unless `WAL_KEEP_ASPECT_RATIO=0`;
//! * the profile's `splitscreen_env`: `all` for each instance, `"2"` for the second (a card of
//!   its own).

use std::process::{Child, Command};
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use wal_protocol::{InputFrame, Output};

use crate::config::{self, Profile};
use wal_protocol::split::{HEADER, MAGIC, MAX_BYTES, SIZE};

pub const ENV: &str = "WAL_SPLITSCREEN";
pub const INSTANCE_ENV: &str = "WAL_SPLIT_INSTANCE";
/// The pictures' shared files (`<base>-<n>`), from the split screen's launcher to its instances.
const SHM_ENV: &str = "WAL_SPLIT_SHM_BASE";
pub const MODES: &[&str] = &["off", "vertical", "horizontal", "monitors", "overlay"];
/// The players' count (`WAL_SPLITSCREEN_PLAYERS`: 2 to [`MAX`], 2 by default).
pub const PLAYERS_ENV: &str = "WAL_SPLITSCREEN_PLAYERS";
/// The most instances (the cabinets the link games know: Mario Kart Arcade GP DX's 4 PCB-IDs).
pub const MAX: u8 = 4;

/// The profile's instances' count: its players' (`WAL_SPLITSCREEN_PLAYERS`), or with
/// `splitscreen_seats` the playerless instances and those hosting the players.
pub fn players(profile: &Profile) -> u8 {
    let asked: u8 = profile.env.get(PLAYERS_ENV).and_then(|v| v.trim().parse().ok()).unwrap_or(2);
    let seats = profile.splitscreen_seats;
    if seats <= 1 {
        return asked.clamp(2, MAX);
    }
    let playerless = profile.splitscreen_playerless.len() as u8;
    (playerless + seated(profile).div_ceil(seats)).clamp(2, MAX)
}

/// With `splitscreen_seats`: the players (1 up to what the instances can host).
fn seated(profile: &Profile) -> u8 {
    let asked: u8 = profile.env.get(PLAYERS_ENV).and_then(|v| v.trim().parse().ok()).unwrap_or(2);
    let seats = profile.splitscreen_seats.max(1);
    asked.clamp(1, (MAX - profile.splitscreen_playerless.len() as u8) * seats)
}

/// Instance `n`'s first player (0-based, `None`: no player) and how many it hosts.
pub fn seats_of(profile: &Profile, n: u8) -> Option<(usize, usize)> {
    let p = player_of(profile, n)?;
    let seats = profile.splitscreen_seats.max(1) as usize;
    if seats == 1 {
        return Some((p, 1));
    }
    let first = p * seats;
    Some((first, seats.min((seated(profile) as usize).saturating_sub(first)).max(1)))
}

/// The profile's split screen mode, `None` when off.
pub fn mode(profile: &Profile) -> Option<&str> {
    if !profile.splitscreen {
        return None;
    }
    let v = profile.env.get(ENV)?.trim();
    MODES[1..].iter().copied().find(|m| m.eq_ignore_ascii_case(v))
}

/// Instance `n`'s settings over the profile's.
pub fn apply(profile: &mut Profile, n: u8) {
    profile.port += (n - 1) as u16;
    // the mice and guns only for instances with a player, the touch surface only for player 1's:
    // the first instance to open one grabs it, the others read nothing (Mario Party's center
    // took the mouse and touchpad from its satellite)
    let player = player_of(profile, n);
    if player.is_none() {
        profile.input.guns_enabled = false;
    }
    if player != Some(0) {
        profile.input.touch = false;
    }
    let env = &mut profile.env;
    env.insert(INSTANCE_ENV.into(), n.to_string());
    let count = players(profile);
    let env = &mut profile.env;
    env.insert("WAL_SPLIT_PLAYERS".into(), count.to_string());
    env.insert(config::LINK_ENV.into(), "1".into());
    env.insert(config::CABINET_ENV.into(), n.to_string());
    env.insert("WAL_LINK_ADDRESS".into(), format!("127.0.0.{}", n + 1));
    env.insert(config::LINK_MASTER_ENV.into(), "127.0.0.2".into());
    // composed by the split screen's launcher: the picture to its file, the window off the
    // screen (unmanaged: its place kept)
    if let Ok(base) = std::env::var(SHM_ENV) {
        // the game's path of the file: Wine's Z: drive is the Linux root
        let path = if cfg!(windows) { shm_path(&base, n) } else { format!("Z:{}", shm_path(&base, n)).replace('/', "\\") };
        env.insert("WAL_SPLIT_SHM".into(), path);
        env.insert("WAL_DESKTOP_UNMANAGED".into(), "1".into());
    }
    if n > 1 {
        // a wine prefix of its own (a wineserver of its own): games quit when another instance
        // of them runs (Mario Kart Arcade GP DX: both ended as the second started), unpacked
        // from the first one's archive the first time
        if profile.prefix_archive.as_os_str().is_empty() {
            profile.prefix_archive = profile.prefix.clone();
        }
        let mut prefix = profile.prefix.clone().into_os_string();
        prefix.push(format!("-split{n}"));
        profile.prefix = prefix.into();
    }
    // `overlay`: the launcher draws the one pointer (the games' own crosshairs off)
    if mode(profile) == Some("overlay") && profile.splitscreen_seats > 1 {
        profile.env.insert("WAL_CROSSHAIR".into(), "0".into());
    }
    // an instance hosting two players (Mario Party's satellite with both its screens)
    if seats_of(profile, n).is_some_and(|(_, s)| s >= 2) {
        for (k, v) in profile.splitscreen_seats_env.clone() {
            profile.env.insert(k, v);
        }
        if !profile.splitscreen_seats_args.is_empty() {
            profile.args = profile.splitscreen_seats_args.clone();
        }
    }
    for key in ["all".to_string(), n.to_string()] {
        if let Some(env) = profile.splitscreen_env.get(&key) {
            for (k, v) in env {
                profile.env.insert(k.clone(), v.clone());
            }
        }
    }
    if let Some(args) = profile.splitscreen_args.get(&n.to_string()) {
        profile.args = args.clone();
    }
    if let Some(rel) = profile.splitscreen_exe.get(&n.to_string()).cloned() {
        set_exe(profile, &rel);
    }
}

/// The game's executable replaced with `rel` (a path in the dump, `\` or `/` separated).
fn set_exe(profile: &mut Profile, rel: &str) {
    if profile.exe.is_empty() {
        return;
    }
    let mut parts: Vec<&str> = profile.exe.split('\\').collect();
    parts.truncate(parts.len().saturating_sub(profile.exe_depth + 1));
    let rel: Vec<&str> = rel.split(['/', '\\']).filter(|c| !c.is_empty() && *c != "." && *c != "..").collect();
    if rel.is_empty() {
        return;
    }
    profile.exe_depth = rel.len() - 1;
    parts.extend(rel);
    profile.exe = parts.join("\\");
}

/// The player of instance `n` (0-based, `None`: no player), the playerless instances skipped.
pub fn player_of(profile: &Profile, n: u8) -> Option<usize> {
    if profile.splitscreen_playerless.contains(&n) {
        return None;
    }
    Some((n - 1) as usize - profile.splitscreen_playerless.iter().filter(|&&p| p < n).count())
}

/// The directory suffix of instance `n` (run directory, game writes): none for the first.
pub fn suffix(n: Option<u8>) -> String {
    match n {
        Some(n) if n > 1 => format!("-{n}"),
        _ => String::new(),
    }
}

/// Instance `n`'s frame: its player's stick as its player 1 (the others after it); nothing
/// pressed for an instance no player plays.
pub fn player_frame(profile: &Profile, mut frame: InputFrame, n: Option<u8>) -> InputFrame {
    let Some(n) = n else { return frame };
    let mouse = frame.players[0];
    match seats_of(profile, n).map(|(first, _)| first) {
        None => frame = InputFrame::default(),
        Some(p) if p > 0 => {
            let k = p % frame.players.len();
            frame.players.rotate_left(k);
        }
        _ => {}
    }
    if mode(profile) == Some("overlay") && profile.splitscreen_seats > 1 {
        overlay_mouse(profile, n, &mut frame, &mouse);
    }
    frame
}

/// The buttons the mouse brings to the screen it points at (`overlay`): the touch (Mario Party's
/// satellites: `b8`); its coin goes to every seat.
const MOUSE_BUTTONS: u32 = wal_protocol::button::B8 | wal_protocol::button::COIN;

/// `overlay` with `splitscreen_seats`: player 1's mouse (its pointer, the whole screen) on the
/// screen it points at. The playing instances' pictures are rows of the screen, top to bottom,
/// each its seats' screens side by side: the instance under the pointer gets it on the seat
/// under it (its position in that screen, its touch and coin buttons), the others none of it.
fn overlay_mouse(profile: &Profile, n: u8, frame: &mut InputFrame, mouse: &wal_protocol::StickState) {
    use wal_protocol::Axis;
    let Some((first, seats)) = seats_of(profile, n) else { return };
    let per = profile.splitscreen_seats.max(1) as usize;
    let rows = (players(profile) as usize).saturating_sub(profile.splitscreen_playerless.len()).max(1);
    let row = first / per;
    let unit = |v: i16| (v as f32 + 32768.0) / 65535.0;
    // the launcher's pointer (the system mouse on this instance's picture, the dot it draws),
    // else the mouse's own over the rows (tests, headless)
    let (x, local_y, in_row) = match shared_pointer(n) {
        Some(Some((x, y))) => (x, y, true),
        Some(None) => (0.0, 0.0, false),
        None => {
            let (x, y) = (unit(mouse.axes[Axis::LeftX as usize]), unit(mouse.axes[Axis::LeftY as usize]));
            (x, y * rows as f32 - row as f32, (y * rows as f32) as usize == row.min(rows - 1) || (row == rows - 1 && y >= 1.0))
        }
    };
    let y = local_y;
    let seat = if seats >= 2 { ((x * 2.0) as usize).min(1) } else { 0 };
    let local_x = if seats >= 2 { x * 2.0 - seat as f32 } else { x };
    let to = |v: f32| (v.clamp(0.0, 1.0) * 65535.0 - 32768.0).round() as i16;
    // the screen the pointer is on, logged when it changes
    static ON: std::sync::Mutex<Option<(bool, usize)>> = std::sync::Mutex::new(None);
    let mut on = ON.lock().unwrap();
    if *on != Some((in_row, seat)) {
        *on = Some((in_row, seat));
        eprintln!("split screen: instance {n}: the mouse {} (at {x:.2}, {y:.2} of its picture)", if in_row { format!("on seat {}", seat + 1) } else { "elsewhere".into() });
    }
    drop(on);
    for s in 0..seats.min(frame.players.len()) {
        let p = &mut frame.players[s];
        // player 1's mouse buttons only where it points (instance 1's seat 1 had them)
        if first + s == 0 {
            p.buttons &= !MOUSE_BUTTONS;
        }
        // the coin (the right click) to every seat
        p.buttons |= mouse.buttons & wal_protocol::button::COIN;
        if in_row && s == seat {
            p.buttons |= mouse.buttons & MOUSE_BUTTONS;
            p.axes[Axis::LeftX as usize] = to(local_x);
            p.axes[Axis::LeftY as usize] = to(local_y);
        }
    }
}

/// Instance `n`'s output to the hub: its player 1's is its player's.
pub fn player_output(profile: &Profile, mut o: Output, n: Option<u8>) -> Output {
    if let Some(p) = n.and_then(|n| seats_of(profile, n)).map(|(first, _)| first) {
        o.player = (o.player as usize + p).min(wal_protocol::MAX_PLAYERS - 1) as u8;
    }
    o
}

/// TCP `port` listening on this PC (Windows: 127.0.0.1's, the input server's, taken).
#[cfg(windows)]
fn listening(port: u16) -> bool {
    std::net::TcpListener::bind(("127.0.0.1", port)).is_err()
}

/// TCP `port` listening on this PC (`/proc/net/tcp`).
#[cfg(unix)]
fn listening(port: u16) -> bool {
    let wanted = format!(":{port:04X}");
    ["/proc/net/tcp", "/proc/net/tcp6"].iter().filter_map(|f| std::fs::read_to_string(f).ok()).any(|t| {
        t.lines().skip(1).any(|l| {
            let f: Vec<&str> = l.split_whitespace().collect();
            f.len() > 3 && f[1].ends_with(&wanted) && f[3] == "0A"
        })
    })
}

fn terminate(child: &Child) {
    #[cfg(unix)]
    let _ = Command::new("kill").args(["-TERM", &child.id().to_string()]).status();
    // Windows: its stop event (the GUI's stop)
    #[cfg(windows)]
    crate::process::request_stop(child.id());
}

/// The shared picture files' base: `/dev/shm` (Linux), the temporary folder (Windows).
fn shm_base() -> String {
    let name = format!("wal-split-{}", std::process::id());
    if cfg!(windows) { std::env::temp_dir().join(name).to_string_lossy().into_owned() } else { format!("/dev/shm/{name}") }
}

/// The shared picture file of instance `n`, from `base`.
fn shm_path(base: &str, n: u8) -> String {
    format!("{base}-{n}")
}

/// A shared picture file, created and mapped (removed on drop).
struct SharedFile {
    path: std::path::PathBuf,
    data: *mut u8,
    /// Windows: the file and its mapping, closed on drop
    #[cfg(windows)]
    handles: (std::fs::File, usize),
}

impl SharedFile {
    #[cfg(windows)]
    fn create(path: &str) -> Result<SharedFile> {
        use std::os::windows::io::AsRawHandle;
        use windows_sys::Win32::System::Memory::{CreateFileMappingW, FILE_MAP_WRITE, MapViewOfFile, PAGE_READWRITE};
        let file = std::fs::OpenOptions::new().read(true).write(true).create(true).truncate(true).open(path).with_context(|| format!("creating {path}"))?;
        file.set_len(SIZE as u64)?;
        let mapping = unsafe { CreateFileMappingW(file.as_raw_handle(), std::ptr::null(), PAGE_READWRITE, 0, SIZE as u32, std::ptr::null()) };
        if mapping.is_null() {
            anyhow::bail!("mapping {path}: {}", std::io::Error::last_os_error());
        }
        let view = unsafe { MapViewOfFile(mapping, FILE_MAP_WRITE, 0, 0, SIZE) };
        if view.Value.is_null() {
            unsafe { windows_sys::Win32::Foundation::CloseHandle(mapping) };
            anyhow::bail!("mapping {path}: {}", std::io::Error::last_os_error());
        }
        Ok(SharedFile { path: path.into(), data: view.Value as *mut u8, handles: (file, mapping as usize) })
    }

    #[cfg(unix)]
    fn create(path: &str) -> Result<SharedFile> {
        use std::os::fd::AsRawFd;
        let file = std::fs::OpenOptions::new().read(true).write(true).create(true).truncate(true).open(path).with_context(|| format!("creating {path}"))?;
        file.set_len(SIZE as u64)?;
        let data = unsafe { libc::mmap(std::ptr::null_mut(), SIZE, libc::PROT_READ | libc::PROT_WRITE, libc::MAP_SHARED, file.as_raw_fd(), 0) };
        if data == libc::MAP_FAILED {
            anyhow::bail!("mapping {path}");
        }
        Ok(SharedFile { path: path.into(), data: data as *mut u8 })
    }

    fn word(&self, i: usize) -> u32 {
        unsafe { std::ptr::read_volatile((self.data as *const u32).add(i)) }
    }

    fn set_word(&self, i: usize, v: u32) {
        unsafe { std::ptr::write_volatile((self.data as *mut u32).add(i), v) }
    }

    /// The split screen's pointer (`overlay`: the system mouse in the launcher's window), written
    /// by the launcher for its instance: `[4]` 1 on its picture (`[5]` x and `[6]` y, fractions
    /// of the picture, 0..65535), 2 off it.
    fn set_pointer(&self, at: Option<(f32, f32)>) {
        let unit = |v: f32| (v.clamp(0.0, 1.0) * 65535.0) as u32;
        if let Some((x, y)) = at {
            self.set_word(5, unit(x));
            self.set_word(6, unit(y));
        }
        self.set_word(4, if at.is_some() { 1 } else { 2 });
    }

    /// The display aspect the payload asked for its pictures (words 5 and 6 of the last buffer;
    /// `None`: their own).
    /// The game asks to be shown (`[3]`: Mario Party's roulette while a ball rolls).
    fn attention(&self) -> bool {
        self.word(3) == 1
    }

    fn aspect(&self) -> Option<(u32, u32)> {
        let b = self.word(1).checked_sub(1)? as usize;
        let (w, h) = (self.word(8 + 8 * b + 5), self.word(8 + 8 * b + 6));
        (b <= 1 && w > 0 && h > 0).then_some((w, h))
    }

    /// The last complete picture: (buffer sequence, width, height, pitch, format, pixels).
    fn latest(&self) -> Option<(u32, u32, u32, usize, u32, &[u8])> {
        if self.word(0) != MAGIC {
            return None;
        }
        let b = self.word(1).checked_sub(1)? as usize;
        if b > 1 {
            return None;
        }
        let w = 8 + 8 * b;
        let seq = self.word(w);
        std::sync::atomic::fence(Ordering::Acquire);
        let (width, height, pitch, format) = (self.word(w + 1), self.word(w + 2), self.word(w + 3) as usize, self.word(w + 4));
        if seq & 1 == 1 || width == 0 || height == 0 || pitch * height as usize > MAX_BYTES {
            return None;
        }
        let pixels = unsafe { std::slice::from_raw_parts(self.data.add(HEADER + b * MAX_BYTES), pitch * height as usize) };
        Some((seq ^ (b as u32) << 31, width, height, pitch, format, pixels))
    }
}

impl Drop for SharedFile {
    fn drop(&mut self) {
        #[cfg(unix)]
        unsafe { libc::munmap(self.data as *mut libc::c_void, SIZE) };
        #[cfg(windows)]
        unsafe {
            use windows_sys::Win32::System::Memory::{MEMORY_MAPPED_VIEW_ADDRESS, UnmapViewOfFile};
            UnmapViewOfFile(MEMORY_MAPPED_VIEW_ADDRESS { Value: self.data as *mut core::ffi::c_void });
            windows_sys::Win32::Foundation::CloseHandle(self.handles.1 as windows_sys::Win32::Foundation::HANDLE);
        }
        let _ = std::fs::remove_file(&self.path);
    }
}

/// Instance `n`'s view of the split screen's pointer (its shared file, made by the launcher of
/// the split screen, see `set_pointer`): once set, `Some` with where it is in the instance's
/// picture (fractions), `None` in it when off the picture.
fn shared_pointer(n: u8) -> Option<Option<(f32, f32)>> {
    static VIEW: std::sync::OnceLock<usize> = std::sync::OnceLock::new();
    let view = *VIEW.get_or_init(|| {
        #[cfg(unix)]
        {
            use std::os::fd::AsRawFd;
            let Ok(base) = std::env::var(SHM_ENV) else { return 0 };
            let Ok(file) = std::fs::File::open(shm_path(&base, n)) else { return 0 };
            let data = unsafe { libc::mmap(std::ptr::null_mut(), HEADER, libc::PROT_READ, libc::MAP_SHARED, file.as_raw_fd(), 0) };
            if data == libc::MAP_FAILED { 0 } else { data as usize }
        }
        #[cfg(windows)]
        {
            use std::os::windows::io::AsRawHandle;
            use windows_sys::Win32::System::Memory::{CreateFileMappingW, FILE_MAP_READ, MapViewOfFile, PAGE_READONLY};
            let Ok(base) = std::env::var(SHM_ENV) else { return 0 };
            let Ok(file) = std::fs::File::open(shm_path(&base, n)) else { return 0 };
            // kept mapped for the instance's life (the handles with it)
            let mapping = unsafe { CreateFileMappingW(file.as_raw_handle(), std::ptr::null(), PAGE_READONLY, 0, 0, std::ptr::null()) };
            if mapping.is_null() {
                return 0;
            }
            std::mem::forget(file);
            unsafe { MapViewOfFile(mapping, FILE_MAP_READ, 0, 0, HEADER) }.Value as usize
        }
    });
    if view == 0 {
        return None;
    }
    let word = |i: usize| unsafe { std::ptr::read_volatile((view as *const u32).add(i)) };
    match word(4) {
        1 => Some(Some((word(5) as f32 / 65535.0, word(6) as f32 / 65535.0))),
        2 => Some(None),
        _ => None,
    }
}

/// `pic` (w, h) fitted in `area` (x, y, w, h), its aspect kept unless `stretch`.
fn fit(area: (f32, f32, f32, f32), pic: (f32, f32), stretch: bool) -> (f32, f32, f32, f32) {
    let (x, y, w, h) = area;
    if stretch || pic.0 <= 0.0 || pic.1 <= 0.0 {
        return area;
    }
    let scale = (w / pic.0).min(h / pic.1);
    let (fw, fh) = (pic.0 * scale, pic.1 * scale);
    (x + (w - fw) / 2.0, y + (h - fh) / 2.0, fw, fh)
}

/// Instance `n`'s (0-based) part of a `size` window, and its window (0-based), of `players`
/// instances in `windows` windows (`monitors`: the instances shared out among the monitors, in
/// order): one alone fills it, two side by side (`horizontal`: one above the other), three or four
/// in a 2x2 grid.
fn part(mode: &str, windows: usize, players: usize, n: usize, size: (f32, f32)) -> (usize, (f32, f32, f32, f32)) {
    let (w, h) = size;
    let windows = if mode == "monitors" { windows.max(1) } else { 1 };
    let per = players.div_ceil(windows).max(1);
    let (win, i) = (n / per, n % per);
    let here = per.min(players - win * per);
    let rect = match here {
        1 => (0.0, 0.0, w, h),
        2 if mode == "horizontal" => (0.0, i as f32 * h / 2.0, w, h / 2.0),
        2 => (i as f32 * w / 2.0, 0.0, w / 2.0, h),
        _ => ((i % 2) as f32 * w / 2.0, (i / 2) as f32 * h / 2.0, w / 2.0, h / 2.0),
    };
    (win, rect)
}

/// The instances' parts of a `size` window when their pictures differ in shape (`pics`: each
/// one's display size; Mario Party's 8:3 center beside its 4:3 satellites): every picture at the
/// same scale, side by side in one row (`horizontal`: one column), or from three on the first
/// above the others when that shows them bigger; the whole centred.
fn packed(mode: &str, pics: &[(f32, f32)], size: (f32, f32)) -> Vec<(f32, f32, f32, f32)> {
    let n = pics.len();
    let mut layouts: Vec<Vec<Vec<usize>>> = Vec::new();
    if mode == "horizontal" {
        layouts.push((0..n).map(|i| vec![i]).collect());
    } else {
        layouts.push(vec![(0..n).collect()]);
        if n > 2 {
            layouts.push(vec![vec![0], (1..n).collect()]);
        }
    }
    let scale_of = |rows: &Vec<Vec<usize>>| {
        let width = rows.iter().map(|r| r.iter().map(|&i| pics[i].0).sum::<f32>()).fold(0.0, f32::max);
        let height: f32 = rows.iter().map(|r| r.iter().map(|&i| pics[i].1).fold(0.0, f32::max)).sum();
        if width <= 0.0 || height <= 0.0 { 0.0 } else { (size.0 / width).min(size.1 / height) }
    };
    // the bigger, the first (one row) on a tie
    let rows = layouts.iter().fold(None::<(&Vec<Vec<usize>>, f32)>, |best, l| {
        let s = scale_of(l);
        match best {
            Some((_, b)) if b >= s * 0.999 => best,
            _ => Some((l, s)),
        }
    });
    let Some((rows, scale)) = rows else { return Vec::new() };
    let mut out = vec![(0.0, 0.0, 0.0, 0.0); n];
    let height: f32 = rows.iter().map(|r| r.iter().map(|&i| pics[i].1 * scale).fold(0.0, f32::max)).sum();
    let mut y = (size.1 - height) / 2.0;
    for r in rows {
        let width: f32 = r.iter().map(|&i| pics[i].0 * scale).sum();
        let row_h = r.iter().map(|&i| pics[i].1 * scale).fold(0.0, f32::max);
        let mut x = (size.0 - width) / 2.0;
        for &i in r {
            let (w, h) = (pics[i].0 * scale, pics[i].1 * scale);
            out[i] = (x, y + (row_h - h) / 2.0, w, h);
            x += w;
        }
        y += row_h;
    }
    out
}

/// The roulette's circle in the center's picture: its middle and radius (of the picture's width,
/// height and height).
const OVERLAY_CIRCLE: (f32, f32, f32) = (0.5, 0.5, 0.5);
/// The roulette's circle on the screen: its radius (of the window's height).
const OVERLAY_RADIUS: f32 = 0.375;

/// The pointer's dot: its radius (of the window's height).
const POINTER_DOT: f32 = 0.008;

/// The pointer's red dot at `at` (pixels), `radius` pixels.
fn pointer_dot(at: (f32, f32), radius: f32) -> Vec<sdl3::render::Vertex> {
    use sdl3::render::{FPoint, Vertex};
    const SEGMENTS: usize = 24;
    let color = sdl3::pixels::FColor { r: 1.0, g: 0.125, b: 0.125, a: 1.0 };
    let point = |k: usize| {
        let a = k as f32 / SEGMENTS as f32 * std::f32::consts::TAU;
        Vertex { position: FPoint::new(at.0 + radius * a.cos(), at.1 + radius * a.sin()), color, tex_coord: FPoint::new(0.0, 0.0) }
    };
    let middle = Vertex { position: FPoint::new(at.0, at.1), color, tex_coord: FPoint::new(0.0, 0.0) };
    (0..SEGMENTS).flat_map(|k| [middle, point(k), point(k + 1)]).collect()
}

/// `overlay` (Mario Party), two satellites or more: the other instances' pictures in rows, top to bottom, each the
/// window's width (a satellite with `/multidisplay`: its left and right screens side by side), the
/// first instance's circle over the middle ([`overlay_circle`]). `pics`: each instance's display
/// size; the parts: (instance, destination rectangle).
fn overlay(pics: &[(f32, f32)], size: (f32, f32)) -> Vec<(usize, (f32, f32, f32, f32))> {
    let rows = pics.len().saturating_sub(1).max(1) as f32;
    let (w, h) = (size.0, size.1 / rows);
    pics.iter().enumerate().skip(1).map(|(n, &pic)| (n, fit((0.0, (n - 1) as f32 * h, w, h), pic, false))).collect()
}

/// The roulette's circle over the middle of a `size` window: a fan of triangles, their
/// positions and their coordinates in the center's picture.
fn overlay_circle(size: (f32, f32), pic: (f32, f32)) -> Vec<sdl3::render::Vertex> {
    use sdl3::render::{FPoint, Vertex};
    const SEGMENTS: usize = 96;
    let (cx, cy, r) = (size.0 / 2.0, size.1 / 2.0, size.1 * OVERLAY_RADIUS);
    let (u, v, tr) = OVERLAY_CIRCLE;
    let (tu, tv) = (tr * pic.1 / pic.0, tr);
    let color = sdl3::pixels::FColor { r: 1.0, g: 1.0, b: 1.0, a: 1.0 };
    let point = |k: usize| {
        let a = k as f32 / SEGMENTS as f32 * std::f32::consts::TAU;
        Vertex { position: FPoint::new(cx + r * a.cos(), cy + r * a.sin()), color, tex_coord: FPoint::new(u + tu * a.cos(), v + tv * a.sin()) }
    };
    let middle = Vertex { position: FPoint::new(cx, cy), color, tex_coord: FPoint::new(u, v) };
    (0..SEGMENTS).flat_map(|k| [middle, point(k), point(k + 1)]).collect()
}

/// Runs the instances: this launcher's own command line, each with `--split-instance <n>`; their
/// pictures shown in one window (a window per monitor for `monitors`), unless headless.
pub fn run(profile: &Profile, mode: &str) -> Result<()> {
    let exe = std::env::current_exe()?;
    let args: Vec<String> = std::env::args().skip(1).collect();
    let headless = args.iter().any(|a| a == "--headless");
    let stop = crate::stop_flag()?;
    let count = players(profile);
    eprintln!("split screen: {mode}, {count} instances of {}", profile.id);
    // the pictures' files, shown by this launcher
    let base = shm_base();
    let shared: Vec<SharedFile> = if headless {
        Vec::new()
    } else {
        (1..=count).map(|n| SharedFile::create(&shm_path(&base, n))).collect::<Result<_>>()?
    };
    let start = |n: u8| -> Result<Child> {
        let mut cmd = Command::new(&exe);
        cmd.args(&args).arg("--split-instance").arg(n.to_string());
        if !shared.is_empty() {
            cmd.env(SHM_ENV, &base);
        }
        cmd.spawn().with_context(|| format!("starting split screen instance {n}"))
    };
    let mut compositor = if headless { None } else { Some(Compositor::new(mode, count as usize)?) };
    let stretch = profile.env.get("WAL_KEEP_ASPECT_RATIO").is_some_and(|v| v.trim() == "0");
    let mut children: Vec<Child> = vec![start(1)?];
    let mut reported = vec![false; count as usize];
    let first_port = profile.port;
    let started = Instant::now();
    let mut ending = false;
    let mut last_check = Instant::now() - Duration::from_secs(1);
    loop {
        if let Some(c) = &mut compositor {
            if c.frame(&shared, stretch) {
                stop.store(true, Ordering::SeqCst);
            }
        } else {
            std::thread::sleep(Duration::from_millis(100));
        }
        if last_check.elapsed() < Duration::from_millis(200) {
            continue;
        }
        last_check = Instant::now();
        // the next instance once the previous one's game started
        if !ending && children.len() < count as usize {
            let previous_port = first_port + children.len() as u16 - 1;
            if listening(previous_port) {
                children.push(start(children.len() as u8 + 1)?);
            } else if started.elapsed() > Duration::from_secs(600) {
                eprintln!("split screen: instance {} never started its game: stopping", children.len());
                ending = true;
                children.iter().for_each(terminate);
            }
        }
        if stop.load(Ordering::SeqCst) && !ending {
            ending = true;
            children.iter().for_each(terminate);
        }
        let mut any_done = false;
        for (i, c) in children.iter_mut().enumerate() {
            if let Some(status) = c.try_wait()? {
                any_done = true;
                if !reported[i] {
                    eprintln!("split screen: instance {} ended ({status})", i + 1);
                    reported[i] = true;
                }
            }
        }
        if any_done && !ending {
            ending = true;
            children.iter().for_each(terminate);
        }
        if ending && children.iter_mut().all(|c| c.try_wait().ok().flatten().is_some()) {
            return Ok(());
        }
    }
}

/// The window(s) showing the instances' pictures.
struct Compositor {
    /// Per instance: its texture (created on its first picture) and the picture shown. Declared
    /// first: dropped before the renderers they belong to.
    textures: Vec<Option<(sdl3::render::Texture<'static>, (u32, u32, u32), u32)>>,
    /// Per instance: the display aspect its payload asked for (`None`: its pictures' own).
    aspects: Vec<Option<(u32, u32)>>,
    mode: String,
    canvases: Vec<sdl3::render::WindowCanvas>,
    events: sdl3::EventPump,
    /// `overlay`: the gamepads; the roulette shown while the center asks (a ball rolling, a few
    /// seconds after it falls), or as their A or the middle mouse button forced it (shown or
    /// hidden) until the center's ask changes; the center's last ask; the roulette shown.
    pads: Vec<sdl3::gamepad::Gamepad>,
    gamepad: Option<sdl3::GamepadSubsystem>,
    forced: Option<bool>,
    asked: bool,
    /// `overlay`: the system mouse in the window (pixels), the pointer the instances share.
    pointer: Option<(f32, f32)>,
    roulette: bool,
    _sdl: sdl3::Sdl,
    logged: Vec<bool>,
}

impl Compositor {
    fn new(mode: &str, players: usize) -> Result<Compositor> {
        // X11 first (XWayland on a Wayland desktop): GNOME showed the Wayland window black in
        // full screen (its overview thumbnail had the pictures); Batocera is X11
        // (Windows: SDL's defaults, its own video driver and Direct3D renderer)
        let (video, render) = if cfg!(windows) { ("", "") } else { ("x11,wayland", "opengl") };
        if let Some(v) = std::env::var("WAL_SPLIT_VIDEO").ok().or_else(|| (!video.is_empty()).then(|| video.into())) {
            sdl3::hint::set("SDL_VIDEO_DRIVER", &v);
        }
        // OpenGL: GNOME showed the default (GPU) renderer's full screen window black on AMD
        if let Some(r) = std::env::var("WAL_SPLIT_RENDER").ok().or_else(|| (!render.is_empty()).then(|| render.into())) {
            sdl3::hint::set("SDL_RENDER_DRIVER", &r);
        }
        let sdl = sdl3::init().context("SDL")?;
        let video = sdl.video().context("SDL video")?;
        let primary = video.get_primary_display().ok();
        let mut displays = video.displays().unwrap_or_default();
        // the primary first (player 1's)
        if let Some(p) = &primary {
            displays.sort_by_key(|d| d != p);
        }
        let count = if mode == "monitors" { displays.len().clamp(1, players) } else { 1 };
        let mut canvases = Vec::new();
        for d in displays.iter().take(count) {
            let b = d.get_bounds().context("display bounds")?;
            // WAL_SPLIT_WINDOWED=1: a window (80 % of the display) instead of the full screen
            let windowed = std::env::var("WAL_SPLIT_WINDOWED").is_ok_and(|v| v.trim() == "1");
            let builder = if windowed {
                let (w, h) = (b.width() * 4 / 5, b.height() * 4 / 5);
                let mut wb = video.window("Split screen", w, h);
                wb.position(b.x() + (b.width() - w) as i32 / 2, b.y() + (b.height() - h) as i32 / 2).resizable();
                wb
            } else {
                let mut wb = video.window("Split screen", b.width(), b.height());
                wb.position(b.x(), b.y()).borderless().fullscreen();
                wb
            };
            let window = builder.build().context("split screen window")?;
            let canvas = window.into_canvas();
            unsafe { sdl3::sys::render::SDL_SetRenderVSync(canvas.raw(), 1) };
            let name = unsafe { sdl3::sys::render::SDL_GetRendererName(canvas.raw()) };
            if !name.is_null() {
                eprintln!("split screen: renderer {}", unsafe { std::ffi::CStr::from_ptr(name) }.to_string_lossy());
            }
            canvases.push(canvas);
        }
        if canvases.is_empty() {
            anyhow::bail!("split screen: no display");
        }
        sdl.mouse().show_cursor(false);
        let events = sdl.event_pump().context("SDL events")?;
        eprintln!("split screen: {} window(s) showing the instances ({})", canvases.len(), video.current_video_driver());
        let gamepad = if mode == "overlay" { sdl.gamepad().ok() } else { None };
        Ok(Compositor { mode: mode.into(), pads: Vec::new(), gamepad, forced: None, asked: false, pointer: None, roulette: false, _sdl: sdl, events, canvases, textures: (0..players).map(|_| None).collect(), aspects: vec![None; players], logged: vec![false; players] })
    }

    /// One frame of every window; `true`: the window was closed.
    fn frame(&mut self, shared: &[SharedFile], stretch: bool) -> bool {
        let mut closed = false;
        for ev in self.events.poll_iter() {
            match ev {
                sdl3::event::Event::Quit { .. } => closed = true,
                // `overlay`: the gamepads' A and the middle mouse button show or hide the roulette
                sdl3::event::Event::GamepadAdded { which, .. } => {
                    if let Some(Ok(pad)) = self.gamepad.as_ref().map(|g| g.open(which)) {
                        self.pads.push(pad);
                    }
                }
                sdl3::event::Event::MouseMotion { x, y, .. } if self.mode == "overlay" => {
                    self.pointer = Some((x, y));
                }
                sdl3::event::Event::GamepadButtonDown { button: sdl3::gamepad::Button::South, .. }
                | sdl3::event::Event::MouseButtonDown { mouse_btn: sdl3::mouse::MouseButton::Middle, .. }
                    if self.mode == "overlay" =>
                {
                    self.forced = Some(!self.roulette);
                }
                _ => {}
            }
        }
        // new pictures into the textures (the first window's renderer: one window per texture's)
        for (n, file) in shared.iter().enumerate() {
            let Some((seq, w, h, pitch, format, pixels)) = file.latest() else { continue };
            self.aspects[n] = file.aspect();
            let (win, _) = part(&self.mode, self.canvases.len(), self.textures.len(), n, (1.0, 1.0));
            let key = (w, h, format);
            if self.textures[n].as_ref().is_some_and(|(_, k, s)| *k == key && *s == seq) {
                continue;
            }
            if self.textures[n].as_ref().is_none_or(|(_, k, _)| *k != key) {
                // opaque: the games' back buffers often hold alpha 0 (the window was transparent:
                // black in full screen, only GNOME's thumbnails showed it)
                let pf = if format == 1 { sdl3::pixels::PixelFormat::XRGB8888 } else { sdl3::pixels::PixelFormat::XBGR8888 };
                let creator = self.canvases[win].texture_creator();
                match creator.create_texture_streaming(pf, w, h) {
                    Ok(mut t) => {
                        t.set_blend_mode(sdl3::render::BlendMode::None);
                        // the texture outlives this borrow of its creator (SDL keeps the renderer)
                        let t: sdl3::render::Texture<'static> = unsafe { std::mem::transmute(t) };
                        self.textures[n] = Some((t, key, 0));
                    }
                    Err(e) => {
                        eprintln!("split screen: texture {w}x{h}: {e}");
                        continue;
                    }
                }
                if !self.logged[n] {
                    eprintln!("split screen: instance {} pictures {w}x{h}", n + 1);
                    self.logged[n] = true;
                }
            }
            if let Some((t, _, s)) = &mut self.textures[n] {
                let _ = t.update(None, pixels, pitch);
                *s = seq;
            }
        }
        let windows = self.canvases.len();
        let players = self.textures.len();
        let asked = shared.first().is_some_and(SharedFile::attention);
        if asked != self.asked {
            self.asked = asked;
            self.forced = None;
        }
        self.roulette = self.forced.unwrap_or(asked);
        // pictures of different shapes (an instance asking for its aspect) in one window: packed
        let pics: Vec<Option<(f32, f32)>> = self
            .textures
            .iter()
            .zip(&self.aspects)
            .map(|(t, a)| {
                let (_, (w, h, _), _) = t.as_ref()?;
                Some(match a {
                    Some((aw, ah)) => (*h as f32 * *aw as f32 / *ah as f32, *h as f32),
                    None => (*w as f32, *h as f32),
                })
            })
            .collect();
        let pack = windows == 1 && self.aspects.iter().any(Option::is_some);
        // an instance without a picture yet: the size of one without an aspect of its own (4:3)
        let plain = pics.iter().zip(&self.aspects).find_map(|(p, a)| if a.is_none() { *p } else { None }).unwrap_or((4.0, 3.0));
        let pics: Vec<(f32, f32)> = pics.into_iter().map(|p| p.unwrap_or(plain)).collect();
        for (i, canvas) in self.canvases.iter_mut().enumerate() {
            canvas.set_draw_color(sdl3::pixels::Color::RGB(0, 0, 0));
            canvas.clear();
            let size = canvas.output_size().map(|(w, h)| (w as f32, h as f32)).unwrap_or((1920.0, 1080.0));
            // `overlay` with one satellite showing one screen: the roulette shown beside it
            // (packed), else it alone (the whole window)
            if self.mode == "overlay" && windows == 1 && players == 2 && pics[1].0 < pics[1].1 * 3.0 {
                let parts = if self.roulette { packed("vertical", &pics, size) } else { vec![(0.0, 0.0, 0.0, 0.0), fit((0.0, 0.0, size.0, size.1), pics[1], false)] };
                for (n, &(x, y, fw, fh)) in parts.iter().enumerate() {
                    if fw > 0.0
                        && let Some((t, _, _)) = &self.textures[n]
                    {
                        let _ = canvas.copy(t, None, Some(sdl3::render::FRect::new(x, y, fw, fh)));
                    }
                }
                canvas.present();
                continue;
            }
            if self.mode == "overlay" && windows == 1 {
                // the pointer in window pixels (the mouse's place is in the window's units)
                let pointer = self.pointer.map(|(px, py)| {
                    let (ww, wh) = canvas.window().size();
                    (px * size.0 / ww.max(1) as f32, py * size.1 / wh.max(1) as f32)
                });
                for (n, (x, y, fw, fh)) in overlay(&pics, size) {
                    if let Some((t, _, _)) = &self.textures[n] {
                        let _ = canvas.copy(t, None, Some(sdl3::render::FRect::new(x, y, fw, fh)));
                    }
                    // the pointer to the instance it is on, where in its picture
                    if let (Some((px, py)), Some(file)) = (pointer, shared.get(n)) {
                        let (u, v) = ((px - x) / fw, (py - y) / fh);
                        file.set_pointer(((0.0..1.0).contains(&u) && (0.0..1.0).contains(&v)).then_some((u, v)));
                    }
                }
                // the roulette over them, shown or hidden by a gamepad's A
                if self.roulette
                    && let Some((t, _, _)) = &self.textures[0]
                {
                    let _ = canvas.render_geometry(&overlay_circle(size, pics[0]), Some(t), sdl3::render::VertexIndices::Sequential);
                }
                // the pointer: its place to the instances, its dot over everything
                if let Some((px, py)) = pointer {
                    let _ = canvas.render_geometry(&pointer_dot((px, py), size.1 * POINTER_DOT), None, sdl3::render::VertexIndices::Sequential);
                }
                canvas.present();
                continue;
            }
            let parts = if pack { packed(&self.mode, &pics, size) } else { Vec::new() };
            for (n, t) in self.textures.iter().enumerate() {
                let Some((t, (w, h, _), _)) = t else { continue };
                if pack {
                    let (x, y, fw, fh) = parts[n];
                    let _ = canvas.copy(t, None, Some(sdl3::render::FRect::new(x, y, fw, fh)));
                    continue;
                }
                let (win, area) = part(&self.mode, windows, players, n, size);
                if win != i {
                    continue;
                }
                let (x, y, fw, fh) = fit(area, (*w as f32, *h as f32), stretch);
                let _ = canvas.copy(t, None, Some(sdl3::render::FRect::new(x, y, fw, fh)));
            }
            canvas.present();
        }
        closed
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn layouts() {
        let s = (1920.0, 1080.0);
        assert_eq!(part("vertical", 1, 2, 1, s), (0, (960.0, 0.0, 960.0, 1080.0)));
        assert_eq!(part("horizontal", 1, 2, 1, s), (0, (0.0, 540.0, 1920.0, 540.0)));
        assert_eq!(part("vertical", 1, 4, 3, s), (0, (960.0, 540.0, 960.0, 540.0)));
        assert_eq!(part("vertical", 1, 3, 2, s), (0, (0.0, 540.0, 960.0, 540.0)));
        assert_eq!(part("monitors", 2, 2, 1, s), (1, (0.0, 0.0, 1920.0, 1080.0)));
        assert_eq!(part("monitors", 2, 4, 3, s), (1, (960.0, 0.0, 960.0, 1080.0)));
        assert_eq!(part("monitors", 1, 2, 1, s), (0, (960.0, 0.0, 960.0, 1080.0)));
    }

    #[test]
    fn devices_for_players_only() {
        let profile = || {
            let mut v = crate::config::defaults_value();
            crate::config::merge(&mut v, serde_yaml_ng::from_str("system: arcadepc\nsplitscreen_playerless: [1]\ninput: {guns_enabled: true, touch: true}\n").unwrap());
            Profile::from_value(v, std::path::Path::new("/x"), "test/game", vec![]).unwrap()
        };
        let (mut center, mut first, mut second) = (profile(), profile(), profile());
        apply(&mut center, 1);
        apply(&mut first, 2);
        apply(&mut second, 3);
        assert!(!center.input.guns_enabled && !center.input.touch);
        assert!(first.input.guns_enabled && first.input.touch);
        assert!(second.input.guns_enabled && !second.input.touch);
    }

    #[test]
    fn overlay_layout() {
        let s = (1920.0, 1080.0);
        // two satellites with both their screens (32:9): one above the other, the whole width
        assert_eq!(overlay(&[(4.0, 3.0), (32.0, 9.0), (32.0, 9.0)], s), vec![(1, (0.0, 0.0, 1920.0, 540.0)), (2, (0.0, 540.0, 1920.0, 540.0))]);
        let circle = overlay_circle(s, (1024.0, 768.0));
        assert_eq!(circle.len(), 96 * 3);
        assert_eq!((circle[0].position.x, circle[0].position.y), (960.0, 540.0));
        assert_eq!((circle[1].position.x, circle[1].position.y), (960.0 + 405.0, 540.0));
    }

    #[test]
    fn overlay_mouse_routing() {
        use wal_protocol::{Axis, button};
        let yaml = "system: arcadepc\nsplitscreen: true\nenv: {WAL_SPLITSCREEN: overlay, WAL_SPLITSCREEN_PLAYERS: \"4\"}\nsplitscreen_playerless: [1]\nsplitscreen_seats: 2\n";
        let p = crate::config::Profile::test_load(yaml);
        // the pointer at 3/4 of the width, 3/4 of the height: satellite 2 (instance 3), its right
        // seat, the middle of its screen
        let mut f = InputFrame::default();
        f.players[0].buttons = button::B8 | button::B1;
        f.players[0].axes[Axis::LeftX as usize] = 16384;
        f.players[0].axes[Axis::LeftY as usize] = 16384;
        let two = player_frame(&p, f, Some(2));
        assert_eq!(two.players[0].buttons, button::B1);
        let three = player_frame(&p, f, Some(3));
        assert_eq!(three.players[1].buttons & button::B8, button::B8);
        assert_eq!(three.players[0].buttons & button::B8, 0);
        assert!(three.players[1].axes[Axis::LeftX as usize].abs() < 3 && three.players[1].axes[Axis::LeftY as usize].abs() < 3);
        // the right click's coin: every seat of every satellite
        let mut c = InputFrame::default();
        c.players[0].buttons = button::COIN;
        for n in [2, 3] {
            let f = player_frame(&p, c, Some(n));
            assert!(f.players[0].pressed(button::COIN) && f.players[1].pressed(button::COIN), "instance {n}");
        }
    }

    #[test]
    fn packed_layouts() {
        let s = (1920.0, 1080.0);
        let (center, sat) = ((2048.0, 768.0), (1024.0, 768.0));
        // the center and a satellite side by side, each screen 640x480
        assert_eq!(packed("vertical", &[center, sat], s), vec![(0.0, 300.0, 1280.0, 480.0), (1280.0, 300.0, 640.0, 480.0)]);
        // three satellites: the center above them
        let p = packed("vertical", &[center, sat, sat, sat], s);
        assert_eq!(p[0], (320.0, 60.0, 1280.0, 480.0));
        assert_eq!(p[3], (1280.0, 540.0, 640.0, 480.0));
        // one above the other
        let p = packed("horizontal", &[center, sat], s);
        assert_eq!(p[1].1 + p[1].3, p[0].1 + p[0].3 + p[1].3);
    }

    #[test]
    fn second_instance_plays_player_two() {
        let mut v = crate::config::defaults_value();
        crate::config::merge(&mut v, serde_yaml_ng::from_str("system: typex\n").unwrap());
        let p = Profile::from_value(v, std::path::Path::new("/x"), "test/game", vec![]).unwrap();
        let mut f = InputFrame::default();
        f.players[1].buttons = 7;
        assert_eq!(player_frame(&p, f, Some(2)).players[0].buttons, 7);
        assert_eq!(player_frame(&p, f, Some(1)).players[1].buttons, 7);
        assert_eq!(player_frame(&p, f, None).players[1].buttons, 7);
        let o = Output { player: 0, id: 1, value: 5 };
        assert_eq!(player_output(&p, o, Some(2)).player, 1);
        assert_eq!(player_output(&p, o, None).player, 0);
        assert_eq!(suffix(Some(2)), "-2");
        assert_eq!(suffix(Some(1)), "");
    }
}
