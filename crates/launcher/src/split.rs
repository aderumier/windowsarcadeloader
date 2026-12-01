//! Split screen: two instances of a game on one PC, one per player, linked through the
//! loopback network as two cabinets (`WAL_SPLITSCREEN`, off by default).
//!
//! A game opts in with `WAL_SPLITSCREEN: "off"` in its profile's `env` (the GUI's Common
//! options then show it), and its payload links its cabinets ([`crate::config::LINK_ENV`]).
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
pub const MODES: &[&str] = &["off", "vertical", "horizontal", "monitors"];
/// Instances (players).
pub const COUNT: u8 = 2;

/// The profile's split screen mode, `None` when off.
pub fn mode(profile: &Profile) -> Option<&str> {
    let v = profile.env.get(ENV)?.trim();
    MODES[1..].iter().copied().find(|m| m.eq_ignore_ascii_case(v))
}

/// Instance `n`'s settings over the profile's.
pub fn apply(profile: &mut Profile, n: u8) {
    profile.port += (n - 1) as u16;
    let env = &mut profile.env;
    env.insert(INSTANCE_ENV.into(), n.to_string());
    env.insert(config::LINK_ENV.into(), "1".into());
    env.insert(config::CABINET_ENV.into(), n.to_string());
    env.insert("WAL_LINK_ADDRESS".into(), format!("127.0.0.{}", n + 1));
    env.insert(config::LINK_MASTER_ENV.into(), "127.0.0.2".into());
    // composed by the split screen's launcher: the picture to its file, the window off the
    // screen (unmanaged: its place kept)
    if let Ok(base) = std::env::var(SHM_ENV) {
        env.insert("WAL_SPLIT_SHM".into(), format!("Z:{}", shm_path(&base, n)).replace('/', "\\"));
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
    for key in ["all".to_string(), n.to_string()] {
        if let Some(env) = profile.splitscreen_env.get(&key) {
            for (k, v) in env {
                profile.env.insert(k.clone(), v.clone());
            }
        }
    }
}

/// The directory suffix of instance `n` (run directory, game writes): none for the first.
pub fn suffix(n: Option<u8>) -> String {
    match n {
        Some(n) if n > 1 => format!("-{n}"),
        _ => String::new(),
    }
}

/// Instance `n`'s frame: player n's stick as its player 1 (the others after it).
pub fn player_frame(mut frame: InputFrame, n: Option<u8>) -> InputFrame {
    if let Some(n) = n.filter(|&n| n > 1) {
        let k = (n - 1) as usize % frame.players.len();
        frame.players.rotate_left(k);
    }
    frame
}

/// Instance `n`'s output to the hub: its player 1's is player n's.
pub fn player_output(mut o: Output, n: Option<u8>) -> Output {
    if let Some(n) = n.filter(|&n| n > 1) {
        o.player = (o.player as usize + (n - 1) as usize).min(wal_protocol::MAX_PLAYERS - 1) as u8;
    }
    o
}

/// TCP `port` listening on this PC (`/proc/net/tcp`).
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
    let _ = Command::new("kill").args(["-TERM", &child.id().to_string()]).status();
}

/// The shared picture file of instance `n` (`/dev/shm`), from `base`.
fn shm_path(base: &str, n: u8) -> String {
    format!("{base}-{n}")
}

/// A shared picture file, created and mapped (removed on drop).
struct SharedFile {
    path: std::path::PathBuf,
    data: *mut u8,
}

impl SharedFile {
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
        unsafe { libc::munmap(self.data as *mut libc::c_void, SIZE) };
        let _ = std::fs::remove_file(&self.path);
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

/// Instance `n`'s (0-based) part of a `size` window in `mode`, and its window (0-based).
fn part(mode: &str, windows: usize, n: usize, size: (f32, f32)) -> (usize, (f32, f32, f32, f32)) {
    let (w, h) = size;
    match mode {
        "monitors" if windows > 1 => (n.min(windows - 1), (0.0, 0.0, w, h)),
        "horizontal" => (0, (0.0, n as f32 * h / 2.0, w, h / 2.0)),
        _ => (0, (n as f32 * w / 2.0, 0.0, w / 2.0, h)),
    }
}

/// Runs the instances: this launcher's own command line, each with `--split-instance <n>`; their
/// pictures shown in one window (a window per monitor for `monitors`), unless headless.
pub fn run(profile: &Profile, mode: &str) -> Result<()> {
    let exe = std::env::current_exe()?;
    let args: Vec<String> = std::env::args().skip(1).collect();
    let headless = args.iter().any(|a| a == "--headless");
    let stop = crate::stop_flag()?;
    eprintln!("split screen: {mode}, {COUNT} instances of {}", profile.id);
    // the pictures' files, shown by this launcher
    let base = format!("/dev/shm/wal-split-{}", std::process::id());
    let shared: Vec<SharedFile> = if headless {
        Vec::new()
    } else {
        (1..=COUNT).map(|n| SharedFile::create(&shm_path(&base, n))).collect::<Result<_>>()?
    };
    let start = |n: u8| -> Result<Child> {
        let mut cmd = Command::new(&exe);
        cmd.args(&args).arg("--split-instance").arg(n.to_string());
        if !shared.is_empty() {
            cmd.env(SHM_ENV, &base);
        }
        cmd.spawn().with_context(|| format!("starting split screen instance {n}"))
    };
    let mut compositor = if headless { None } else { Some(Compositor::new(mode)?) };
    let stretch = profile.env.get("WAL_KEEP_ASPECT_RATIO").is_some_and(|v| v.trim() == "0");
    let mut children: Vec<Child> = vec![start(1)?];
    let mut reported = [false; COUNT as usize];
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
        if !ending && children.len() < COUNT as usize {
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
    mode: String,
    canvases: Vec<sdl3::render::WindowCanvas>,
    events: sdl3::EventPump,
    _sdl: sdl3::Sdl,
    logged: Vec<bool>,
}

impl Compositor {
    fn new(mode: &str) -> Result<Compositor> {
        // X11 first (XWayland on a Wayland desktop): GNOME showed the Wayland window black in
        // full screen (its overview thumbnail had the pictures); Batocera is X11
        sdl3::hint::set("SDL_VIDEO_DRIVER", &std::env::var("WAL_SPLIT_VIDEO").unwrap_or_else(|_| "x11,wayland".into()));
        // OpenGL: GNOME showed the default (GPU) renderer's full screen window black on AMD
        sdl3::hint::set("SDL_RENDER_DRIVER", &std::env::var("WAL_SPLIT_RENDER").unwrap_or_else(|_| "opengl".into()));
        let sdl = sdl3::init().context("SDL")?;
        let video = sdl.video().context("SDL video")?;
        let primary = video.get_primary_display().ok();
        let mut displays = video.displays().unwrap_or_default();
        // the primary first (player 1's)
        if let Some(p) = &primary {
            displays.sort_by_key(|d| d != p);
        }
        let count = if mode == "monitors" { displays.len().clamp(1, COUNT as usize) } else { 1 };
        let mut canvases = Vec::new();
        for d in displays.iter().take(count) {
            let b = d.get_bounds().context("display bounds")?;
            // WAL_SPLIT_WINDOWED=1: a window (80 % of the display) instead of the full screen
            let windowed = std::env::var("WAL_SPLIT_WINDOWED").is_ok_and(|v| v.trim() == "1");
            let mut builder = if windowed {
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
        Ok(Compositor { mode: mode.into(), _sdl: sdl, events, canvases, textures: (0..COUNT).map(|_| None).collect(), logged: vec![false; COUNT as usize] })
    }

    /// One frame of every window; `true`: the window was closed.
    fn frame(&mut self, shared: &[SharedFile], stretch: bool) -> bool {
        let mut closed = false;
        for ev in self.events.poll_iter() {
            if matches!(ev, sdl3::event::Event::Quit { .. }) {
                closed = true;
            }
        }
        // new pictures into the textures (the first window's renderer: one window per texture's)
        for (n, file) in shared.iter().enumerate() {
            let Some((seq, w, h, pitch, format, pixels)) = file.latest() else { continue };
            let (win, _) = part(&self.mode, self.canvases.len(), n, (1.0, 1.0));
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
        for (i, canvas) in self.canvases.iter_mut().enumerate() {
            canvas.set_draw_color(sdl3::pixels::Color::RGB(0, 0, 0));
            canvas.clear();
            let size = canvas.output_size().map(|(w, h)| (w as f32, h as f32)).unwrap_or((1920.0, 1080.0));
            for (n, t) in self.textures.iter().enumerate() {
                let Some((t, (w, h, _), _)) = t else { continue };
                let (win, area) = part(&self.mode, windows, n, size);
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
    fn second_instance_plays_player_two() {
        let mut f = InputFrame::default();
        f.players[1].buttons = 7;
        assert_eq!(player_frame(f, Some(2)).players[0].buttons, 7);
        assert_eq!(player_frame(f, Some(1)).players[1].buttons, 7);
        assert_eq!(player_frame(f, None).players[1].buttons, 7);
        let o = Output { player: 0, id: 1, value: 5 };
        assert_eq!(player_output(o, Some(2)).player, 1);
        assert_eq!(player_output(o, None).player, 0);
        assert_eq!(suffix(Some(2)), "-2");
        assert_eq!(suffix(Some(1)), "");
    }
}
