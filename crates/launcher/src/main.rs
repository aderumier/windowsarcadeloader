//! Windows arcade game launcher for Linux and Windows.
//!
//! Reads physical inputs (SDL3 gamepads/wheels, evdev or Raw Input keyboards), maps them to
//! virtual arcade sticks, serves them over TCP to the payload DLL running inside the game, and
//! runs the game with a wine runner (Linux) or directly (Windows 10/11 x64: `win/`).

// Linux-only parts (Wine settings, evdev) are unused on Windows
#![cfg_attr(windows, allow(dead_code, unused_imports))]
// Windows: no console window of its own (the GUI); a command prompt's console is attached
// back (`attach_parent_console`)
#![cfg_attr(windows, windows_subsystem = "windows")]

mod config;
#[cfg_attr(windows, path = "win/ffb.rs")]
mod ffb;
#[cfg_attr(windows, path = "win/focus.rs")]
mod focus;
mod fsutil;
#[cfg(all(target_os = "linux", target_env = "gnu"))]
mod glibc_compat;
#[cfg_attr(windows, path = "win/guns.rs")]
mod guns;
mod gui;
mod input;
mod keys;
mod linuxloader;
#[cfg(windows)]
#[path = "win/defender.rs"]
mod defender;
#[cfg(windows)]
#[path = "win/awake.rs"]
mod awake;
#[cfg(windows)]
#[path = "win/gamebar.rs"]
mod gamebar;
#[cfg(windows)]
#[path = "win/keyboard.rs"]
mod keyboard;
mod logs;
mod mapping;
mod net_outputs;
mod eamuse_card;
mod exe_index;
mod nesica_card;
mod pad_layout;
mod players;
#[cfg(windows)]
#[path = "win/process.rs"]
mod process;
mod rundir;
mod screens;
mod script;
mod server;
mod session;
mod sinden;
mod split;
mod squashfs;
mod systems;
#[cfg_attr(windows, path = "win/touch.rs")]
mod touch;
mod wheels;
#[cfg_attr(windows, path = "win/host.rs")]
mod wine;
#[cfg(unix)]
mod winruntimes;

use std::process::Command;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use anyhow::{Context, Result, bail};

use config::{Graphics, Profile};
use wal_protocol::{InputFrame, env};

const USAGE: &str = "\
usage:
  arcade-loader [gui] [--root DIR]
      Without a game: the frontend window (every game, its controls mapped per device into
      its user profile, its dump folder, launch).
  arcade-loader [run] <dump> [--root DIR] [--profile FILE]... [--dry-run] [--input-script FILE]
                  [--no-input] [--headless] [--debug] [--no-bezel]
                  [--bezel IMAGE]
      Launch a game. <dump> is a game dump directory holding a <gameid>.windowsloader
      file (the executable path relative to the dump root), that file, or the dump packed
      as a SquashFS image (<name>.squashfs, mounted with an overlay for its writes in
      squashfs_saves/<image folder>/<name>: the kernel's squashfs and overlayfs through
      sudo -n squashfs-mount next to the launcher, else squashfuse and fuse-overlayfs, or
      root). The game id selects systemprofiles/<system>/<gameid>.yaml, merged with
      userprofiles/.
      --root: where systemprofiles/ is (default: the current directory, else next to
      the launcher). --profile merges a YAML layer last (frontend options, e.g. reshade:
      false), repeatable. --input-script replays timed virtual stick inputs
      (`<seconds> p<N> <inputs...>` per line, `-` releases), for tests. --no-input: no
      physical device drives the game (keyboards, pads, guns, exit keys), only the script.
      --headless: the game in gamescope's headless backend, no window on the desktop (its
      gamescope screen size, else 1920x1080). Both for background test runs.
      --debug: debug logs (Wine's errors and exceptions, DXVK's and vkd3d's messages, the
      game's own debug messages) in the game's log.
      --no-bezel: no bezel artwork, plain black around the picture (also WAL_NO_BEZEL=1 in
      the launcher's environment).
      --bezel IMAGE: that image (PNG, JPEG, a 16:9 frame with a transparent or black opening)
      as the game's bezel, over the profile's (and over --no-bezel). Shown where the game's
      picture does not fill the screen.
  arcade-loader input-test [<dump> | <gameid>] [--root DIR]
      Print the virtual arcade sticks while you press buttons.
  arcade-loader show <dump> | <gameid> [--root DIR]
      Print the merged profile.
  arcade-loader prepare <dump> | <gameid> [--root DIR] [--profile FILE]...
      Create the game's wine prefix and install its winetricks verbs (prefix_tricks and
      tricks), without running the game (Linux only).
  arcade-loader exe-index <folder or image>... [--root DIR]
      Add the executables of the game images and dump folders under the folders, or of the
      images and dump files named (their <gameid>.windowsloader files), to
      systemprofiles/exe-index.yaml: the frontend's scan
      recognises a dump without its .windowsloader file from its executable's MD5.
  arcade-loader windows-runtimes [DIR] [--root DIR]
      Fill the Windows launcher's runtimes folder (default: runtimes beside systemprofiles)
      with every runtime it can hold, both architectures, ready without the Internet (the
      release's full Windows package; runs on Linux too).";

struct Args {
    command: String,
    profile: Option<String>,
    root: Option<PathBuf>,
    layers: Vec<PathBuf>,
    dry_run: bool,
    script: Option<PathBuf>,
    no_input: bool,
    headless: bool,
    debug: bool,
    no_bezel: bool,
    bezel: Option<PathBuf>,
    /// Split screen: this launcher runs that instance (`--split-instance <n>`, started by the
    /// split screen's own launcher).
    split_instance: Option<u8>,
    /// The positional arguments after the first.
    rest: Vec<String>,
}

fn parse_args() -> Result<Args> {
    let mut args = Args { command: "run".into(), profile: None, root: None, layers: Vec::new(), dry_run: false, script: None, no_input: false, headless: false, debug: false, no_bezel: false, bezel: None, split_instance: None, rest: Vec::new() };
    let mut positional = Vec::new();
    let mut it = std::env::args().skip(1);
    while let Some(a) = it.next() {
        match a.as_str() {
            "--root" => args.root = Some(it.next().context("--root needs a directory")?.into()),
            "--profile" => args.layers.push(it.next().context("--profile needs a file")?.into()),
            "--dry-run" => args.dry_run = true,
            "--no-input" => args.no_input = true,
            "--headless" => args.headless = true,
            "--debug" => args.debug = true,
            "--no-bezel" => args.no_bezel = true,
            "--bezel" => {
                let image = PathBuf::from(it.next().context("--bezel needs an image")?);
                if !image.is_file() {
                    bail!("--bezel: {} not found", image.display());
                }
                args.bezel = Some(std::path::absolute(&image)?);
            }
            "--split-instance" => {
                let n: u8 = it.next().context("--split-instance needs a number")?.parse().context("--split-instance")?;
                if !(1..=split::MAX).contains(&n) {
                    bail!("--split-instance: 1 to {}", split::MAX);
                }
                args.split_instance = Some(n);
            }
            "--input-script" => args.script = Some(it.next().context("--input-script needs a file")?.into()),
            "-h" | "--help" => {
                println!("{USAGE}");
                std::process::exit(0);
            }
            _ if a.starts_with("--") => bail!("unknown option {a}\n{USAGE}"),
            _ => positional.push(a),
        }
    }
    let mut positional = positional.into_iter();
    match positional.next() {
        Some(c) if ["run", "input-test", "show", "prepare", "gui", "exe-index", "windows-runtimes"].contains(&c.as_str()) => {
            args.command = c;
            args.profile = positional.next();
        }
        Some(other) => args.profile = Some(other),
        None => args.command = "gui".into(),
    }
    args.rest = positional.collect();
    Ok(args)
}

/// Windows (a GUI-subsystem program): output to the command prompt that started the launcher,
/// when its standard handles are not redirected (a frontend's pipes, the GUI's) already.
#[cfg(windows)]
fn attach_parent_console() {
    use windows_sys::Win32::Foundation::{GENERIC_READ, GENERIC_WRITE, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::Storage::FileSystem::{CreateFileW, FILE_SHARE_WRITE, OPEN_EXISTING};
    use windows_sys::Win32::System::Console::{ATTACH_PARENT_PROCESS, AttachConsole, GetStdHandle, STD_ERROR_HANDLE, STD_OUTPUT_HANDLE, SetStdHandle};
    unsafe {
        let redirected = |which| {
            let h = GetStdHandle(which);
            !h.is_null() && h != INVALID_HANDLE_VALUE
        };
        if redirected(STD_ERROR_HANDLE) && redirected(STD_OUTPUT_HANDLE) {
            return;
        }
        if AttachConsole(ATTACH_PARENT_PROCESS) == 0 {
            return;
        }
        let out = CreateFileW(windows_sys::w!("CONOUT$"), GENERIC_READ | GENERIC_WRITE, FILE_SHARE_WRITE, std::ptr::null(), OPEN_EXISTING, 0, std::ptr::null_mut());
        if out != INVALID_HANDLE_VALUE {
            for which in [STD_OUTPUT_HANDLE, STD_ERROR_HANDLE] {
                if !redirected(which) {
                    SetStdHandle(which, out);
                }
            }
        }
    }
}

fn main() {
    #[cfg(windows)]
    attach_parent_console();
    if let Err(e) = real_main() {
        eprintln!("error: {e:#}");
        std::process::exit(1);
    }
}

fn real_main() -> Result<()> {
    let args = parse_args()?;
    let dump = || args.profile.as_deref().with_context(|| format!("missing <dump>\n{USAGE}"));
    // a SquashFS image: its game's profile (read from the image, not mounted)
    let load = || -> Result<Profile> {
        let p = dump()?;
        let p = if squashfs::is_image(Path::new(p)) { squashfs::game_id(Path::new(p), &config::profiles_root(args.root.as_deref())?)? } else { p.to_string() };
        Profile::load(&p, args.root.as_deref(), &args.layers)
    };
    match args.command.as_str() {
        "gui" => gui::run(&config::profiles_root(args.root.as_deref())?),
        "exe-index" => {
            let dirs: Vec<PathBuf> = args.profile.iter().chain(&args.rest).map(PathBuf::from).collect();
            if dirs.is_empty() {
                bail!("exe-index: missing <folder>\n{USAGE}");
            }
            exe_index::build(&config::profiles_root(args.root.as_deref())?, &dirs)
        }
        "windows-runtimes" => {
            #[cfg(unix)]
            use winruntimes::runtimes::Runtimes;
            #[cfg(windows)]
            use wine::runtimes::Runtimes;
            let dir = match &args.profile {
                Some(d) => PathBuf::from(d),
                None => config::profiles_root(args.root.as_deref())?.join("runtimes"),
            };
            Runtimes::new(dir).prefill()
        }
        "show" => {
            let p = load()?;
            println!("# {} from {:?}\n{p:#?}", p.id, p.sources);
            Ok(())
        }
        "prepare" if cfg!(windows) => bail!("prepare: Wine prefixes are Linux only (the Windows launcher runs the games directly)"),
        "prepare" => {
            // the game's prefix, ready (created, its winetricks verbs installed)
            let p = load()?;
            if p.system == linuxloader::SYSTEM {
                bail!("prepare: {} is a Linux loader game, without a Wine prefix", p.id);
            }
            let wine = wine::Wine::new(&p, false)?;
            wine.prepare_prefix()?;
            wine.apply_tricks(&p.prefix_tricks)?;
            wine.apply_tricks(&p.tricks)?;
            // registry written to disk (tools/prefix-archive.sh packs it next)
            wine.wineserver("-w")?;
            eprintln!("prefix ready: {}", wine.prefix.display());
            Ok(())
        }
        "input-test" => {
            let profile = match &args.profile {
                Some(_) => load()?,
                None => Profile::without_game(args.root.as_deref().unwrap_or(Path::new(".")))?,
            };
            input_test(&profile)
        }
        _ => {
            let script = args.script.as_deref().map(script::Script::load).transpose()?;
            #[cfg_attr(unix, allow(unused_mut))]
            let mut opts = RunOptions { dry_run: args.dry_run, no_input: args.no_input, headless: args.headless, debug: args.debug, no_bezel: args.no_bezel || std::env::var(NO_BEZEL_ENV).is_ok_and(|v| matches!(v.trim(), "1" | "true" | "on")), bezel: args.bezel.clone(), instance: args.split_instance, in_image: None };
            let image = Path::new(dump()?);
            // split screen: an instance of the game per player, each a launcher of its own
            if args.split_instance.is_none() && !args.dry_run {
                let profile = load()?;
                if let Some(mode) = split::mode(&profile) {
                    return split::run(&profile, mode);
                }
            }
            let instance = |mut p: Profile| {
                if let Some(n) = args.split_instance {
                    split::apply(&mut p, n);
                }
                p
            };
            let suffix = split::suffix(args.split_instance);
            if !squashfs::is_image(image) {
                // (Windows: each instance's run directory is its own, `split::apply`'s prefix)
                if suffix.is_empty() || cfg!(windows) {
                    return run(&instance(load()?), &opts, script);
                }
                // a later split screen instance: the dump folder's writes of its own
                let dump_dir = config::Dump::find(&image.to_string_lossy())?.context("not a game dump")?.root;
                let saves = load()?.path(&load()?.squashfs_saves);
                let mount = squashfs::Mount::folder(&dump_dir, &saves, &suffix)?;
                let rel = Path::new(dump()?).strip_prefix(&dump_dir).unwrap_or(Path::new(""));
                let profile = Profile::load(&mount.dir().join(rel).to_string_lossy(), args.root.as_deref(), &args.layers)?;
                return run(&instance(profile), &opts, script);
            }
            // mounted with its overlay for the time of the game
            let saves = load()?.path(&load()?.squashfs_saves);
            // (a later split screen instance's overlay has no dump file yet)
            squashfs::share_dump_file(image, &saves, &suffix)?;
            let mount = squashfs::Mount::new(image, &saves, &suffix)?;
            let profile = Profile::load(&mount.dir().to_string_lossy(), args.root.as_deref(), &args.layers)?;
            // Windows: the game runs in the mounted image itself (a writable overlay): no run
            // directory, no links across volumes
            #[cfg(windows)]
            {
                opts.in_image = Some(mount.save_dir().to_path_buf());
            }
            run(&instance(profile), &opts, script)
        }
    }
}

/// The process' main thread has exited (zombie state) while it is not reaped yet.
#[cfg(windows)]
fn main_thread_dead(_pid: u32) -> bool {
    false
}

#[cfg(unix)]
fn main_thread_dead(pid: u32) -> bool {
    std::fs::read_to_string(format!("/proc/{pid}/stat"))
        .ok()
        .and_then(|s| s.rsplit_once(')').map(|(_, rest)| rest.trim_start().starts_with('Z')))
        .unwrap_or(false)
}

fn stop_flag() -> Result<Arc<AtomicBool>> {
    let stop = Arc::new(AtomicBool::new(false));
    let s = stop.clone();
    ctrlc::set_handler(move || s.store(true, Ordering::SeqCst))?;
    // Windows: the GUI's stop request (SIGTERM's role)
    #[cfg(windows)]
    process::watch_stop(stop.clone());
    Ok(stop)
}

fn describe(frame: &InputFrame) -> String {
    let mut out = String::new();
    for (i, p) in frame.players.iter().enumerate() {
        if p.buttons == 0 && p.axes.iter().all(|a| *a == 0) {
            continue;
        }
        let pressed: Vec<&str> =
            wal_protocol::button::NAMES.iter().filter(|(_, b)| p.pressed(*b)).map(|(n, _)| *n).collect();
        let axes: Vec<String> = wal_protocol::Axis::ALL
            .iter()
            .filter(|a| p.axis(**a) != 0)
            .map(|a| format!("{}={}", a.name(), p.axis(*a)))
            .collect();
        out += &format!("P{}: [{}] {}   ", i + 1, pressed.join(" "), axes.join(" "));
    }
    if out.is_empty() { "(idle)".into() } else { out }
}

fn input_test(profile: &Profile) -> Result<()> {
    let stop = stop_flag()?;
    let mut hub = input::Hub::new(profile)?;
    eprintln!("input-test: press buttons, Ctrl+C to quit");
    let mut last = InputFrame::default();
    while !stop.load(Ordering::SeqCst) {
        hub.poll(Duration::from_millis(10));
        let frame = hub.frame();
        if frame != last {
            println!("{}", describe(&frame));
            last = frame;
        }
        if hub.exit_requested {
            println!("(exit combo pressed)");
            hub.exit_requested = false;
        }
    }
    Ok(())
}

/// The gamescope of a headless run: the profile's screen size (else 1920x1080, the Batocera
/// box's), its scaler, no window or display output.
fn headless_gamescope(conf: &config::GamescopeConfig) -> config::GamescopeConfig {
    let (width, height) = if conf.enabled && conf.width > 0 && conf.height > 0 { (conf.width, conf.height) } else { (1920, 1080) };
    let mut args: Vec<String> = if conf.enabled { conf.args.iter().filter(|a| *a != "-f").cloned().collect() } else { Vec::new() };
    args.extend(["--backend".to_string(), "headless".to_string()]);
    config::GamescopeConfig { enabled: true, bin: conf.bin.clone(), width, height, args, narrow_screen_only: false }
}

/// The primary screen's size.
#[cfg(windows)]
fn screen_size() -> Option<(u32, u32)> {
    use windows_sys::Win32::UI::WindowsAndMessaging::{GetSystemMetrics, SM_CXSCREEN, SM_CYSCREEN};
    let (w, h) = unsafe { (GetSystemMetrics(SM_CXSCREEN), GetSystemMetrics(SM_CYSCREEN)) };
    (w > 0 && h > 0).then_some((w as u32, h as u32))
}

/// The X screen's size (`xrandr`'s current size, else the root window's size: desktops without
/// xrandr installed, e.g. GNOME on Wayland), none without one.
#[cfg(unix)]
fn screen_size() -> Option<(u32, u32)> {
    let xrandr = || {
        let out = Command::new("xrandr").arg("--current").output().ok()?;
        let text = String::from_utf8_lossy(&out.stdout);
        // "Screen 0: minimum 8 x 8, current 1600 x 1200, maximum ..."
        let current = text.lines().next()?.split(", ").find_map(|p| p.strip_prefix("current "))?;
        let (w, h) = current.split_once(" x ")?;
        Some((w.trim().parse().ok()?, h.trim().parse().ok()?))
    };
    let root = || {
        use x11rb::connection::Connection;
        let (conn, screen) = x11rb::connect(None).ok()?;
        let s = conn.setup().roots.get(screen)?;
        (s.width_in_pixels > 0 && s.height_in_pixels > 0).then_some((s.width_in_pixels as u32, s.height_in_pixels as u32))
    };
    xrandr().or_else(root)
}

/// `arg` with `{screen_width}` / `{screen_height}` (the screen's size), `{picture_width}` /
/// `{picture_height}` (the largest centered `WAL_D3D9_ASPECT` rectangle of the screen, the whole
/// screen without it or with `WAL_KEEP_ASPECT_RATIO=0`) and `{aspect_width}` / `{aspect_height}`
/// (that rectangle whatever `WAL_KEEP_ASPECT_RATIO`) replaced. For players sized from their
/// command line: PGA TOUR Team Challenge's Anark frontend draws its 800x600 presentation at its
/// `-pwidth` / `-pheight` (no gamescope). The profile's environment values too: Justice League:
/// Heroes United's screen size in `WAL_INI_KEYS`.
fn screen_placeholders(arg: &str, (sw, sh): (u32, u32), env: &std::collections::BTreeMap<String, String>) -> String {
    if !arg.contains('{') {
        return arg.to_string();
    }
    let keep = !env.get("WAL_KEEP_ASPECT_RATIO").is_some_and(|v| v.trim() == "0");
    let aspect = env.get("WAL_D3D9_ASPECT").and_then(|v| {
        let (w, h) = v.split_once(':')?;
        Some((w.trim().parse::<u64>().ok()?, h.trim().parse::<u64>().ok()?))
    });
    let fit = |aspect: Option<(u64, u64)>| match aspect.filter(|&(w, h)| w > 0 && h > 0) {
        Some((aw, ah)) if sw as u64 * ah > sh as u64 * aw => ((sh as u64 * aw / ah) as u32, sh),
        Some((aw, ah)) => (sw, (sw as u64 * ah / aw) as u32),
        None => (sw, sh),
    };
    let (pw, ph) = fit(aspect.filter(|_| keep));
    let (aw, ah) = fit(aspect);
    arg.replace("{screen_width}", &sw.to_string())
        .replace("{aspect_width}", &aw.to_string())
        .replace("{aspect_height}", &ah.to_string())
        .replace("{screen_height}", &sh.to_string())
        .replace("{picture_width}", &pw.to_string())
        .replace("{picture_height}", &ph.to_string())
}

/// The gamescope arguments with the `fit` scaler (`-S fit`, `--scaler fit`) made `stretch`
/// when `stretch` (the profile's `WAL_KEEP_ASPECT_RATIO=0`, Batocera ES's KEEP ASPECT RATIO
/// off) and the game's screen is not 4:3: wide games fill a 4:3 screen, 4:3 games (Beach Head's
/// 640x480 shells, Need for Speed's 800x600) keep their aspect, black bars on a wide screen.
fn stretched(conf: &config::GamescopeConfig, stretch: bool) -> config::GamescopeConfig {
    let mut args = conf.args.clone();
    let four_three = conf.width > 0 && conf.width * 3 == conf.height * 4;
    if stretch && !four_three {
        for i in 1..args.len() {
            if matches!(args[i - 1].as_str(), "-S" | "--scaler") && args[i] == "fit" {
                args[i] = "stretch".to_string();
            }
        }
    }
    config::GamescopeConfig { enabled: conf.enabled, bin: conf.bin.clone(), width: conf.width, height: conf.height, args, narrow_screen_only: conf.narrow_screen_only }
}

/// `cmd` run inside gamescope, with its environment and directory.
/// `cmd` started by a shell after the `background` programs (left running) and `wait_ms`.
fn with_background(cmd: Command, background: Vec<Command>, wait_ms: u64) -> Command {
    let quote = |s: &std::ffi::OsStr| format!("'{}'", s.to_string_lossy().replace('\'', "'\\''"));
    let mut script = String::new();
    for bg in &background {
        if let Some(dir) = bg.get_current_dir() {
            script += &format!("(cd {} && ", quote(dir.as_os_str()));
        } else {
            script += "(";
        }
        script += &std::iter::once(bg.get_program()).chain(bg.get_args()).map(quote).collect::<Vec<_>>().join(" ");
        script += ") & ";
    }
    // the game's lines appended to the payload log the background program created
    script += &format!("sleep {}; WAL_LOG_APPEND=1 exec \"$@\"", wait_ms as f64 / 1000.0);
    let mut sh = Command::new("sh");
    sh.arg("-c").arg(script).arg("sh").arg(cmd.get_program()).args(cmd.get_args());
    for (k, v) in cmd.get_envs() {
        match v {
            Some(v) => sh.env(k, v),
            None => sh.env_remove(k),
        };
    }
    if let Some(dir) = cmd.get_current_dir() {
        sh.current_dir(dir);
    }
    sh
}

fn gamescope(conf: &config::GamescopeConfig, cmd: Command) -> Command {
    let mut gs = Command::new(&conf.bin);
    if conf.width > 0 && conf.height > 0 {
        gs.arg("-w").arg(conf.width.to_string()).arg("-h").arg(conf.height.to_string());
    }
    gs.args(&conf.args).arg("--").arg(cmd.get_program()).args(cmd.get_args());
    for (k, v) in cmd.get_envs() {
        match v {
            Some(v) => gs.env(k, v),
            None => gs.env_remove(k),
        };
    }
    if let Some(dir) = cmd.get_current_dir() {
        gs.current_dir(dir);
    }
    gs
}

#[cfg(windows)]
fn raise_open_files_limit() {}

/// The game's processes killed: its process group (Linux), its job (Windows).
fn kill_game(wine: &wine::Wine, child: &std::process::Child) {
    #[cfg(unix)]
    {
        let _ = wine;
        let _ = Command::new("kill").args(["-KILL", "--", &format!("-{}", child.id())]).stderr(std::process::Stdio::null()).status();
    }
    #[cfg(windows)]
    {
        let _ = child;
        let _ = wine.wineserver("-k");
    }
}

/// `cmd` in a process group of its own (Linux): whatever the game leaves is killed with it.
fn own_group(cmd: &mut Command) {
    #[cfg(unix)]
    std::os::unix::process::CommandExt::process_group(cmd, 0);
    #[cfg(windows)]
    let _ = cmd;
}

/// Open files limit of the game (wine with ntsync: a descriptor per synchronization object).
/// Batocera starts games with 1024 (4096 hard): Crimzon Clover (DxLib) could not start its
/// loading threads and quit. The kernel's maximum (fs.nr_open) as root, else the hard limit.
#[cfg(unix)]
fn raise_open_files_limit() {
    let wanted: libc::rlim_t = std::fs::read_to_string("/proc/sys/fs/nr_open")
        .ok()
        .and_then(|s| s.trim().parse().ok())
        .unwrap_or(1_048_576);
    let mut lim = libc::rlimit { rlim_cur: 0, rlim_max: 0 };
    if unsafe { libc::getrlimit(libc::RLIMIT_NOFILE, &mut lim) } != 0 || lim.rlim_cur >= wanted {
        return;
    }
    let before = lim.rlim_cur;
    if lim.rlim_max < wanted {
        let raised = libc::rlimit { rlim_cur: wanted, rlim_max: wanted };
        // root only (CAP_SYS_RESOURCE)
        if unsafe { libc::setrlimit(libc::RLIMIT_NOFILE, &raised) } == 0 {
            eprintln!("launcher: open files limit {before} -> {wanted}");
            return;
        }
    }
    lim.rlim_cur = lim.rlim_max;
    if lim.rlim_cur > before && unsafe { libc::setrlimit(libc::RLIMIT_NOFILE, &lim) } == 0 {
        eprintln!("launcher: open files limit {before} -> {}", lim.rlim_cur);
    }
}

/// Launch options of `run` (command line).
struct RunOptions {
    dry_run: bool,
    /// Windows, a SquashFS image: the game runs in its mount (the payloads installed in its
    /// overlay, `rundir::install_in_place`); the image's save folder (the install's record).
    in_image: Option<PathBuf>,
    /// Only the input script drives the game.
    no_input: bool,
    /// The game in a headless gamescope.
    headless: bool,
    /// Debug logs (`--debug`).
    debug: bool,
    /// No bezel artwork (`--no-bezel`): black around the picture.
    no_bezel: bool,
    /// The user's bezel image (`--bezel`), over the profile's.
    bezel: Option<PathBuf>,
    /// Split screen: the instance this launcher runs.
    instance: Option<u8>,
}

/// `--debug`: Wine's errors and exceptions (a `WINEDEBUG` set in the shell still wins), DXVK's
/// and vkd3d's messages, the game's `OutputDebugString` messages, all in the game's log. A
/// profile's `env` can still set them.
fn debug_logs(wine: &mut wine::Wine) {
    if std::env::var_os("WINEDEBUG").is_none() {
        wine.set_env("WINEDEBUG", "err+all,warn+seh,+loaddll");
    }
    wine.set_env("DXVK_LOG_LEVEL", "info");
    wine.set_env("DXVK_LOG_PATH", "none");
    wine.set_env("VKD3D_DEBUG", "warn");
    wine.set_env("WAL_DEBUG_STRINGS", "1");
    eprintln!("launcher: debug logs");
}

/// `--no-bezel` set in the launcher's environment (a frontend's global setting).
const NO_BEZEL_ENV: &str = "WAL_NO_BEZEL";

/// `--no-bezel`: the profile's bezel artwork replaced by black. `WAL_BEZEL`'s image becomes
/// plain black strips (its window or border composition kept: the picture stays where the
/// bezel put it), the Direct3D 9 letterbox's (`WAL_D3D9_BEZEL`, maimai's) is dropped (black
/// bars), Type X's elevator wall off; the payloads' own artwork (`WAL_NO_BEZEL`: Bishi Bashi
/// Channel's `bezel.png`) skipped.
fn no_bezel(wine: &mut wine::Wine, env: &std::collections::BTreeMap<String, String>) {
    let set = |k: &str| env.get(k).is_some_and(|v| !matches!(v.trim(), "" | "0" | "black"));
    if set("WAL_BEZEL") {
        wine.set_env("WAL_BEZEL", "black");
        wine.set_env("WAL_BEZEL_FIT", "0");
    }
    for k in ["WAL_D3D9_BEZEL", "WAL_RINGEDGE_MAIMAI_BEZEL"] {
        if env.contains_key(k) {
            wine.set_env(k, "");
        }
    }
    wine.set_env("WAL_TYPEX_BEZEL", "0");
    wine.set_env(NO_BEZEL_ENV, "1");
    eprintln!("launcher: no bezel (black)");
}

/// `--bezel <image>`: the user's image as the game's bezel, over the profile's (its opening fit
/// off: a frontend's 16:9 frame, its opening already where the picture is): the strips around
/// the game's window (`WAL_BEZEL`), the Direct3D 9 letterbox's (`WAL_D3D9_BEZEL`, the profiles
/// letterboxing with `WAL_D3D9_ASPECT`).
fn custom_bezel(wine: &mut wine::Wine, env: &std::collections::BTreeMap<String, String>, image: &Path) {
    let path = wine.windows_path(image);
    wine.set_env("WAL_BEZEL", &path);
    wine.set_env("WAL_BEZEL_FIT", "0");
    if env.contains_key("WAL_D3D9_ASPECT") || env.contains_key("WAL_D3D9_BEZEL") || env.contains_key("WAL_RINGEDGE_MAIMAI_BEZEL") {
        wine.set_env("WAL_D3D9_BEZEL", &path);
        if env.contains_key("WAL_RINGEDGE_MAIMAI_BEZEL") {
            wine.set_env("WAL_RINGEDGE_MAIMAI_BEZEL", &path);
        }
    }
    eprintln!("launcher: bezel {}", image.display());
}

/// The game's executable in the log: its size and MD5, and whether the executable index knows
/// that version (another version of the dump: the profile may not fit it).
fn log_exe_version(profile: &Profile) {
    if profile.exe.is_empty() {
        return;
    }
    // the dump file's path: Windows' own, else Wine's Z: drive (the Linux root)
    let file = if cfg!(windows) {
        PathBuf::from(&profile.exe)
    } else {
        PathBuf::from(profile.exe.strip_prefix("Z:").unwrap_or(&profile.exe).replace('\\', "/"))
    };
    let parts: Vec<String> = file.components().map(|c| c.as_os_str().to_string_lossy().into_owned()).collect();
    let rel = parts[parts.len().saturating_sub(profile.exe_depth + 1)..].join("/");
    match exe_index::check_file(&profile.root, &profile.id, &file, &rel) {
        Ok(check) => {
            eprintln!("launcher: executable {}", check.line());
            if !check.matches() {
                eprintln!("launcher: WARNING: this game's executable is not a version the loader was made for: it may not work");
            }
        }
        Err(e) => eprintln!("launcher: executable not checked: {e:#}"),
    }
}

fn run(profile: &Profile, opts: &RunOptions, script: Option<script::Script>) -> Result<()> {
    // the game's log (the launcher's messages, the payload's lines)
    let log = if opts.dry_run { None } else { logs::start(&format!("{}{}", profile.slug(), split::suffix(opts.instance))) };
    if !opts.dry_run {
        log_exe_version(profile);
        screens::log();
    }
    // a Linux loader game: no Wine
    if profile.system == linuxloader::SYSTEM {
        if opts.bezel.is_some() || opts.no_bezel {
            eprintln!("launcher: --bezel / --no-bezel: not for Linux loader games");
        }
        return linuxloader::run(profile, opts, script);
    }
    let border = sinden::select(profile)?;
    let dry_run = opts.dry_run;
    if cfg!(windows) && opts.headless {
        bail!("--headless needs gamescope: Linux only");
    }
    raise_open_files_limit();
    if profile.exe.is_empty() {
        bail!("{}: launch a game from its dump (directory or <gameid>.windowsloader file)\n{USAGE}", profile.id);
    }
    let system = systems::by_name(&profile.system)?;
    let mut wine = wine::Wine::new(profile, dry_run)?;
    if opts.debug {
        debug_logs(&mut wine);
    }

    let exe = wine.unix_path(&profile.exe)?;
    let game_dir = exe.parent().context("executable without directory")?;
    let exe_name = exe.file_name().context("executable without name")?;
    let mut game_root = game_dir;
    for _ in 0..profile.exe_depth {
        game_root = game_root.parent().context("exe_depth goes above the filesystem root")?;
    }
    // path of the executable folder inside the game root
    let exe_subdir = game_dir.strip_prefix(game_root)?;
    // the executable's file: the dump's, else a profile file installed in its place (a player
    // the dump lacks: Frost Island's wal-virtools.exe)
    let exe = if exe.is_file() {
        exe.clone()
    } else {
        let rel = exe_subdir.join(exe_name).to_string_lossy().replace('\\', "/");
        match profile.files.get(&rel).map(|src| (src.strip_prefix("{payloads}"), src)) {
            Some((Ok(file), _)) => profile.path(&profile.payloads_dir).join(file),
            Some((_, src)) => profile.path(src),
            None => bail!("game executable not found: {} ({})", profile.exe, exe.display()),
        }
    };

    let payload_dir = profile.path(&profile.payloads_dir);
    let system_payloads = match system.payloads64() {
        Some(p) if rundir::is_pe64(&exe) => p,
        _ => system.payloads(),
    };
    let mut payloads: Vec<(PathBuf, &str)> = match system_payloads.first() {
        // the profile's install paths, for the system's payload file
        Some(p) if !profile.payload_install.is_empty() => {
            profile.payload_install.iter().map(|path| (payload_dir.join(p.file), path.as_str())).collect()
        }
        _ => system_payloads.iter().map(|p| (payload_dir.join(p.file), p.install_as)).collect(),
    };
    // A system may have no payload for one executable architecture. In that case run the game
    // directly instead of starting wal-loader with a payload from the other architecture.
    // wal-loader is built for 32-bit games, and for the 64-bit games of `payload_loader`
    // (wal-loader64.exe: Disney Crossy Road, whose screen Unity reads before it loads the
    // payload). Other 64-bit payloads (Namco ES3 Battle Pod) are loaded through the game's own
    // imports.
    let loader = if system_payloads.is_empty() {
        None
    } else if profile.payload_loader {
        payloads.first().map(|(_, at)| *at)
    } else if rundir::is_pe64(&exe) {
        None
    } else if !profile.payload_install.is_empty() {
        // the game imports the payload under the profile's names; on native Windows, with
        // registry files, the payload from the start too (see `loads_payload_at_start`)
        loads_payload_at_start(cfg!(windows), !profile.registry.is_empty()).then(|| payloads.first().map(|(_, at)| *at)).flatten()
    } else {
        system.loader()
    };
    // the payload of the programs a relaunch starts (`exe=`), when the game's own is imported
    let program_loader = if loader.is_none() && !rundir::is_pe64(&exe) { system.program_loader() } else { None };
    if loader.is_some() || program_loader.is_some() {
        let file = if rundir::is_pe64(&exe) { "wal-loader64.exe" } else { "wal-loader.exe" };
        payloads.push((payload_dir.join(file), "wal-loader.exe"));
    }
    // a background program of the other architecture (CHUNITHM SUPERSTAR: a 32-bit game, its
    // 64-bit amdaemon): that architecture's loader and payload too, under their own names
    let game64 = rundir::is_pe64(&exe);
    let (other_loader, other_payload) = if game64 { ("wal-loader32.exe", "wal_payload32.dll") } else { ("wal-loader64.exe", "wal_payload64.dll") };
    let other_arch = loader.is_some()
        && profile.background.iter().any(|b| b.split_whitespace().next().is_some_and(|e| rundir::is_pe64(&game_dir.join(e)) != game64));
    if other_arch {
        let other_payloads = if game64 { system.payloads() } else { system.payloads64().unwrap_or(&[]) };
        if let Some(p) = other_payloads.first() {
            payloads.push((payload_dir.join(p.file), other_payload));
            payloads.push((payload_dir.join(if game64 { "wal-loader.exe" } else { "wal-loader64.exe" }), other_loader));
        }
    }
    // a game DLL (Konami AVS): run by the system's host program
    let dll_host = if exe.extension().is_some_and(|e| e.eq_ignore_ascii_case("dll")) {
        let host = system.dll_host().with_context(|| format!("{}: a DLL, and system {} runs no game DLL", profile.exe, system.name()))?;
        // a 64-bit game DLL: the host's 64-bit build (`<host>64.exe`), installed under its name
        let file = match host.strip_suffix(".exe") {
            Some(stem) if rundir::is_pe64(&exe) => format!("{stem}64.exe"),
            _ => host.to_string(),
        };
        payloads.push((payload_dir.join(file), host));
        Some(host)
    } else {
        None
    };
    if let Some(p) = program_loader {
        payloads.push((payload_dir.join(p), p));
    }
    for (src, _) in &payloads {
        if !src.exists() {
            bail!("payload {} missing: build it with ./build.sh", src.display());
        }
    }
    // profile files are installed like the payloads: copied in place of the game's file
    for (name, src) in &profile.files {
        if native_windows_skips(&src.to_string_lossy().replace('\\', "/"), game_root.join(name).is_file(), cfg!(windows)) {
            eprintln!("launcher: {name} from the runner not installed: the dump's or Windows' own");
            continue;
        }
        let src = match (src.strip_prefix("{dump}"), src.strip_prefix("{payloads}"), src.strip_prefix("{runner}")) {
            (Ok(rel), _, _) => game_root.join(rel),
            // a program built with the payloads (a dongle-wrapped executable's replacement)
            (_, Ok(file), _) => payload_dir.join(file),
            // a component the wine runner ships (gxvk's Glide DLLs, downloaded when it does not)
            #[cfg(unix)]
            (_, _, Ok(rel)) => wine::runner::component_file(profile, &wine.runner, rel, dry_run)?,
            #[cfg(windows)]
            (_, _, Ok(rel)) => wine.runner.join(rel),
            _ => profile.path(src),
        };
        if !src.is_file() {
            bail!("profile file {} missing", src.display());
        }
        payloads.push((src, name.as_str()));
    }

    wine.prepare_prefix()?;
    wine.map_game_drives(&profile.drives, game_root)?;
    wine.apply_tricks(&profile.prefix_tricks)?;
    wine.apply_tricks(&profile.tricks)?;
    let keep: Vec<&str> = profile.dll_overrides.keys().map(|d| d.trim_start_matches('*')).collect();
    wine.builtin_unlisted_tricks(&profile.prefix_tricks, &profile.tricks, &keep);
    for (dll, mode) in &profile.dll_overrides {
        wine.override_dll(&format!("{dll}={mode}"));
    }
    // a ReShade setup is used when the dump has all of its files (dumps without one, or with
    // only some of them, run the game's own picture)
    let use_reshade = profile.reshade && {
        let names: Vec<String> = std::fs::read_dir(&game_dir)
            .into_iter()
            .flatten()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().to_ascii_lowercase())
            .collect();
        let missing: Vec<&String> =
            profile.reshade_files.iter().filter(|f| !names.contains(&f.to_ascii_lowercase())).collect();
        if !missing.is_empty() && missing.len() < profile.reshade_files.len() {
            eprintln!("launcher: ReShade setup incomplete ({missing:?} missing): not used");
        }
        missing.is_empty()
    };
    let reshade: &[String] = if use_reshade { &profile.reshade_files } else { &[] };
    wine.setup_d3d(profile.dxvk, reshade)?;
    #[cfg(windows)]
    wine.set_windows_dxvk(profile.dxvk && profile.windows_dxvk);
    // Windows: the dump's own DLLs first. A DirectDraw game takes the ddraw.dll its dump ships
    // (dgVoodoo: Direct3D 11, scaled and borderless; DDrawCompat), not Windows' DirectDraw (no
    // scaling, its mode changes refused; Dragon Dance drew to a surface nothing showed). The
    // runner never has d7vk on Windows. A profile's `hide: [ddraw.dll]` still keeps it out.
    let own_ddraw = cfg!(windows)
        && matches!(profile.graphics, Graphics::Wine | Graphics::D7vk)
        && !profile.hidden().any(|h| h.eq_ignore_ascii_case("ddraw.dll"))
        && rundir::ships_ddraw(game_dir);
    let graphics = if own_ddraw {
        eprintln!("launcher: the game's own ddraw.dll for DirectDraw (Windows)");
        Graphics::Dgvoodoo
    } else {
        profile.graphics
    };
    wine.setup_ddraw(graphics)?;
    // Windows: DXVK / d7vk next to the executable (Linux: in the prefix)
    wine.scan_imports(&exe);
    payloads.extend(wine.local_dlls(rundir::is_pe64(&exe)).into_iter().map(|(p, n)| (p, exe_relative(n, &exe_subdir))));

    let mut hide: Vec<String> = profile.hidden().cloned().collect();
    if !use_reshade {
        hide.extend(profile.reshade_files.iter().cloned());
    }
    hide.extend(system.hidden().iter().map(|s| s.to_string()));
    if matches!(graphics, Graphics::Wine | Graphics::D7vk) {
        // dgVoodoo shipped with the game would take precedence
        hide.extend(["ddraw.dll".into(), "d3dimm.dll".into()]);
    }
    // (a later split screen instance: its own)
    let in_image = opts.in_image.as_deref();
    let run_dir = match in_image {
        Some(_) => game_root.to_path_buf(),
        None => wine.prefix.join("drive_c/wal").join(system.name()).join(profile.slug() + &split::suffix(opts.instance)),
    };
    // payload names: next to the executable, or a path from the game root ("dir/file.dll",
    // "./file.dll")
    let payload_refs: Vec<(&Path, PathBuf)> = payloads
        .iter()
        .map(|(p, n)| (p.as_path(), payload_at(n, &exe_subdir)))
        .collect();
    // files the run directory could not hold (Windows: another volume, no Developer Mode)
    let mut skipped: rundir::Skipped = Vec::new();
    if !dry_run {
        for dir in system.data_dirs() {
            rundir::migrate_data_dir(game_dir, dir)?;
            std::fs::create_dir_all(game_dir.join(dir))
                .with_context(|| format!("creating {}", game_dir.join(dir).display()))?;
        }
        for (name, src) in &profile.initial_files {
            let dst = game_root.join(name);
            if !dst.exists() {
                if let Some(dir) = dst.parent() {
                    std::fs::create_dir_all(dir)?;
                }
                let src = match src.strip_prefix("{dump}") {
                    Ok(rel) => game_root.join(rel),
                    Err(_) => profile.path(src),
                };
                std::fs::copy(&src, &dst).with_context(|| format!("initial file {} -> {}", src.display(), dst.display()))?;
                eprintln!("launcher: {name} installed in the dump");
            }
        }
        // folders on the way to the executable and to the payloads are real directories, the
        // rest are links
        let record = in_image.map(|save| save.join(rundir::IN_PLACE_RECORD));
        match &record {
            Some(record) => {
                // the folders holding the executable and the payloads: where files are hidden
                let mut levels: Vec<PathBuf> = exe_subdir.ancestors().map(Path::to_path_buf).collect();
                levels.extend(payload_refs.iter().filter_map(|(_, p)| p.parent().map(Path::to_path_buf)));
                levels.sort();
                levels.dedup();
                rundir::install_in_place(game_root, &hide, &levels, &payload_refs, record)?;
            }
            None => skipped = rundir::build_tree(&run_dir, game_root, &hide, &[exe_subdir.to_path_buf()], &payload_refs)?,
        }
        // a patched executable: the run directory's copy, or the image's file patched in place
        // (its original back at the next mount)
        let patched = |rel: &Path| record.as_ref().map_or(Ok(()), |r| rundir::record_in_place(r, rel));
        if profile.exe_fixed_base {
            rundir::copy_fixed_base(&exe, &run_dir.join(exe_subdir).join(exe_name))?;
            patched(&exe_subdir.join(exe_name))?;
        } else if profile.large_address_aware || (profile.dep_off && cfg!(windows)) {
            let dep_off = profile.dep_off && cfg!(windows);
            rundir::copy_with_pe_flags(&exe, &run_dir.join(exe_subdir).join(exe_name), profile.large_address_aware, dep_off)?;
            if dep_off {
                eprintln!("launcher: {} without NX_COMPAT (no Data Execution Prevention)", exe_name.to_string_lossy());
            }
            patched(&exe_subdir.join(exe_name))?;
        }
        // Windows: the game's dgVoodoo on another output API (Justice League: on Direct3D 11
        // Windows removed its device as the main menu loaded)
        if let Some(api) = profile.windows_dgvoodoo_output.as_deref().filter(|_| cfg!(windows)) {
            let rel = exe_subdir.join("dgVoodoo.conf");
            let conf = game_root.join(&rel);
            if conf.is_file() && rundir::copy_dgvoodoo_output(&conf, &run_dir.join(&rel), api)? {
                eprintln!("launcher: dgVoodoo output {api} (Windows)");
                patched(&rel)?;
            }
        }
        for (file, sections) in &profile.readonly_sections {
            let src = game_root.join(file);
            let copied = (profile.exe_fixed_base || profile.large_address_aware || (profile.dep_off && cfg!(windows))) && src == exe;
            rundir::readonly_sections(&src, &run_dir.join(file), sections, copied)?;
            patched(Path::new(file))?;
        }
    }
    wine.map_c_folders(&profile.c_folders, &run_dir, game_root)?;
    wine.map_run_drives(&profile.run_drives, &run_dir)?;
    wine.link_game_fonts(&profile.fonts, game_root)?;
    #[cfg(windows)]
    wine.alias_linux_run_dir(&profile.id, &run_dir);
    wine.import_registry(&profile.registry.iter().map(|f| profile.path(f)).collect::<Vec<_>>())?;
    let run_exe_dir = run_dir.join(exe_subdir);

    wine.set_env(env::PORT, &profile.port.to_string());
    wine.set_env(env::GAME_ID, profile.id.rsplit('/').next().unwrap_or(&profile.id));
    // the game's log (the payload appends to it, the launcher wrote there first), else (no logs
    // folder) the run directory's (a game run in its image: the image's save folder, not its
    // overlay)
    let log = match log {
        Some(log) => {
            wine.set_env("WAL_LOG_APPEND", "1");
            log
        }
        None => in_image.unwrap_or(&run_dir).join(format!("wal-{}.log", system.name())),
    };
    wine.set_env(env::LOG, &wine.windows_path(&log));
    // native Windows: the cabinet's Windows folder of the ini files named alone (Wine: the
    // prefix's, writable)
    #[cfg(windows)]
    wine.set_env(env::WINDOWS_DIR, &wine.windows_path(&run_dir.join("WINDOWS")));
    let drives = wine.drive_redirects(&profile.drives, game_root, &profile.run_drives, &run_dir);
    if !drives.is_empty() {
        wine.set_env(env::DRIVES, &drives);
    }
    if !skipped.is_empty() {
        eprintln!("launcher: {} large file(s) not linked (another drive, no Developer Mode): opened in the dump by the payload", skipped.len());
        let map: Vec<String> = skipped.iter().map(|(run, dump)| format!("{}={}", wine.windows_path(run), wine.windows_path(dump))).collect();
        wine.set_env(env::RUN_FALLBACK, &map.join("|"));
    }
    let dirs = wine.dir_redirects(&profile.c_folders, &run_dir);
    if !dirs.is_empty() {
        wine.set_env(env::DIRS, &dirs);
    }
    if !profile.native_map.is_empty() {
        let map: Vec<String> = profile.native_map.iter().map(|(k, v)| format!("{k}={v}")).collect();
        wine.set_env(env::MAP, &map.join(","));
    }
    // the player's NESiCA card (GUI), before the profile's own values; a game of another
    // system opts in (`WAL_NESICA_CARD: "1"`: Half-Life 2: Survivor's NESYS card)
    if matches!(system.name(), "nesica" | "nesica2") || profile.env.get("WAL_NESICA_CARD").is_some_and(|v| v == "1") {
        match nesica_card::load(&profile.root) {
            Ok(Some(card)) => nesica_card::env(&card).into_iter().for_each(|(k, v)| wine.set_env(k, &v)),
            Ok(None) => {}
            Err(e) => eprintln!("launcher: {e:#}"),
        }
    }
    // the player's e-Amusement card (GUI), before the profile's own values
    if system.name() == "konami" {
        match eamuse_card::load(&profile.root) {
            Ok(Some(card)) => eamuse_card::env(&card).into_iter().for_each(|(k, v)| wine.set_env(k, &v)),
            Ok(None) => {}
            Err(e) => eprintln!("launcher: {e:#}"),
        }
    }
    // the screen's size placeholders of the arguments and the environment (headless:
    // gamescope's screen)
    let real_screen = screen_size();
    // the profile's gamescope: with `narrow_screen_only`, on a screen narrower than its size
    let use_gamescope = cfg!(unix) && profile.gamescope.enabled
        && (!profile.gamescope.narrow_screen_only
            || real_screen.is_some_and(|(w, h)| profile.gamescope.width > 0 && w * profile.gamescope.height < profile.gamescope.width * h));
    if profile.gamescope.narrow_screen_only && !opts.headless {
        eprintln!("launcher: gamescope {} (narrow screens only, screen {:?})", if use_gamescope { "on" } else { "off" }, real_screen);
    }
    let screen = if opts.headless {
        let conf = headless_gamescope(&profile.gamescope);
        (conf.width, conf.height)
    } else if use_gamescope && profile.gamescope.width > 0 && profile.gamescope.height > 0 {
        // gamescope's X screen
        (profile.gamescope.width, profile.gamescope.height)
    } else {
        real_screen.unwrap_or((1920, 1080))
    };
    for (k, v) in &profile.env {
        wine.set_env(k, &screen_placeholders(v, screen, &profile.env));
    }
    if let Some(image) = &opts.bezel {
        custom_bezel(&mut wine, &profile.env, image);
    } else if opts.no_bezel {
        no_bezel(&mut wine, &profile.env);
    }
    // native Windows: no gamescope, the payload's window takes its place (see
    // `gamescope_window`)
    if cfg!(windows)
        && profile.gamescope.enabled
        && let Some((size, aspect)) = gamescope_window(profile.env.get("WAL_WINDOW_SIZE").map(String::as_str), (profile.gamescope.width, profile.gamescope.height))
    {
        wine.set_env("WAL_WINDOW_SIZE", size);
        if !profile.env.contains_key("WAL_D3D9_ASPECT") {
            wine.set_env("WAL_D3D9_ASPECT", &aspect);
        }
        eprintln!("launcher: gamescope's {}x{} screen as a {aspect} window over the screen", profile.gamescope.width, profile.gamescope.height);
    }
    // native Windows: a portrait gamescope screen is the game's desktop, fitted on the screen
    if cfg!(windows) && profile.gamescope.enabled {
        for (k, v) in portrait_gamescope((profile.gamescope.width, profile.gamescope.height)) {
            if !profile.env.contains_key(k) {
                wine.set_env(k, &v);
            }
        }
    }

    // Linux: the shader chain draws at the window's size, a 640x480 fullscreen device's window
    // was stretched by gamescope outside the game (KOF '98 UM: the CRT ran 1:1): the window made a
    // borderless one over the screen, as on native Windows (`win/host.rs`)
    if !cfg!(windows) && config::shader_on(&profile.env) && !profile.env.contains_key("WAL_D3D_BORDERLESS") {
        wine.set_env("WAL_D3D_BORDERLESS", "1");
    }
    wine.set_env("WAL_SINDEN_BORDER", if border.is_some() { "1" } else { "0" });
    if let Some(border) = border {
        // Physical geometry is shared with the renderer even if a game changes its mode.
        wine.set_env("WAL_SINDEN_SCREEN", &format!("{}x{}", screen.0, screen.1));
        eprintln!("sinden: border {}% color #{:06x}", border.percent, border.rgb);
    }
    let game_exe = wine.windows_path(&run_exe_dir.join(exe_name));
    let screen_args = |args: &[String]| -> Vec<String> { args.iter().map(|a| screen_placeholders(a, screen, &profile.env)).collect() };
    // a program of the profile's `background` list (its command line from the game directory)
    let background_command = |program: &str| -> Option<Command> {
        let words: Vec<String> = screen_args(&program.split(' ').filter(|w| !w.is_empty()).map(String::from).collect::<Vec<_>>());
        let (exe, args) = words.split_first()?;
        let exe_path = wine.windows_path(&run_exe_dir.join(exe));
        // the other architecture's loader and payload for a program of it
        let other = other_arch && rundir::is_pe64(&run_exe_dir.join(exe)) != game64;
        let mut cmd = match loader {
            Some(_) if other => {
                let mut cmd = wine.command(wine.windows_path(&run_exe_dir.join(other_loader)));
                cmd.arg(wine.windows_path(&run_exe_dir.join(other_payload))).arg(&exe_path);
                cmd
            }
            Some(payload) => {
                let mut cmd = wine.command(wine.windows_path(&run_exe_dir.join("wal-loader.exe")));
                let at = if payload.contains(['/', '\\']) { run_dir.join(payload) } else { run_exe_dir.join(payload) };
                cmd.arg(wine.windows_path(&at)).arg(&exe_path);
                cmd
            }
            None => wine.command(&exe_path),
        };
        // from the game's folder, as the cabinets' start scripts: the profiles' relative paths
        // (amdaemon's configuration files) are from there
        cmd.args(args).current_dir(&run_exe_dir);
        // the runtimes it imports itself, of its architecture (Windows)
        let program = run_exe_dir.join(exe);
        if let Some(path) = wine.program_path(&program, rundir::is_pe64(&program)) {
            cmd.env("PATH", path);
        }
        Some(cmd)
    };
    // the game command with these arguments; `relaunched`: started again at the payload's
    // request (WAL_RELAUNCH=1)
    // `exe`: another executable of the game directory (a relaunch to the test menu program)
    let game_command = |args: &[String], relaunched: bool, exe: Option<&str>| {
        let args = wine.game_args(&screen_args(args));
        let args = args.as_slice();
        let game_exe = exe.map_or_else(|| game_exe.clone(), |e| wine.windows_path(&run_exe_dir.join(e)));
        let mut cmd = match loader.or(exe.and(program_loader)) {
            // wal-loader <payload> <game> [args]: payload loaded before the game entry point
            Some(payload) => {
                let mut cmd = wine.command(wine.windows_path(&run_exe_dir.join("wal-loader.exe")));
                // where the payload was installed (`payload_at`), not a game file left under
                // that name (Need for Speed Carbon: the cabinet's GvrIO.dll loaded as the
                // payload, the game's import then that one)
                let at = run_dir.join(payload_at(payload, &exe_subdir));
                cmd.arg(wine.windows_path(&at)).arg(&game_exe);
                cmd
            }
            None => match dll_host.filter(|_| exe.is_none()) {
                Some(host) => {
                    let mut cmd = wine.command(wine.windows_path(&run_exe_dir.join(host)));
                    cmd.arg(exe_name);
                    cmd
                }
                None => wine.command(&game_exe),
            },
        };
        cmd.args(args).current_dir(&run_exe_dir);
        if relaunched {
            cmd.env(env::RELAUNCH, "1");
        }
        // KEEP ASPECT RATIO off: gamescope's fit scaler stretches instead
        let stretch = profile.env.get("WAL_KEEP_ASPECT_RATIO").is_some_and(|v| v.trim() == "0");
        if opts.headless {
            // the background programs in the same gamescope (one X display: a Wine call crossing
            // two, e.g. ClipCursor, ends the game with an X BadWindow error)
            if !relaunched && !profile.background.is_empty() {
                cmd = with_background(cmd, profile.background.iter().filter_map(|p| background_command(p)).collect(), profile.background_wait_ms);
            }
            cmd = gamescope(&stretched(&headless_gamescope(&profile.gamescope), stretch), cmd);
        } else if use_gamescope {
            // the background programs in its X display too (as headless)
            if !relaunched && !profile.background.is_empty() {
                cmd = with_background(cmd, profile.background.iter().filter_map(|p| background_command(p)).collect(), profile.background_wait_ms);
            }
            cmd = gamescope(&stretched(&profile.gamescope, stretch), cmd);
        }
        // own process group: whatever the game leaves (gamescope's reaper and its children) is
        // killed with it at the end
        own_group(&mut cmd);
        cmd
    };
    let mut cmd = game_command(&profile.args, false, None);

    eprintln!("game: {} ({})", profile.name.as_deref().unwrap_or(&profile.id), profile.id);
    eprintln!("profile layers: {:?}", profile.sources);
    eprintln!("game directory: {}", game_dir.display());
    eprintln!("run directory: {}", run_dir.display());
    if dry_run {
        for (k, v) in wine.env() {
            println!("{k}={v}");
        }
        let argv: Vec<_> = std::iter::once(cmd.get_program()).chain(cmd.get_args()).collect();
        println!("cd {:?} && {:?}", run_exe_dir, argv);
        return Ok(());
    }

    let stop = stop_flag()?;
    let server = server::Server::start(profile.port)?;
    // network outputs (MAMEHooker, BackForceFeeder): the game's lamps, recoil and force
    let net_outputs = start_net_outputs(profile);
    let mut hub = input::Hub::new(profile)?;
    hub.border = border.map(|b| (b, [screen.0, screen.1]));
    for helper in &profile.pre_launch {
        let helper_path = run_exe_dir.join(helper);
        let helper_path = wine.windows_path(&helper_path);
        eprintln!("launcher: running pre-launch helper {helper}");
        // native Windows: with the game's payload (the cabinet's drives and folders, Mario Kart
        // Arcade GP DX's PreprocessAmAuth.exe writing WritableConfig.ini in the Windows folder)
        // and the runtimes it imports, as a background program; Wine: the prefix is the cabinet
        let cmd = if cfg!(windows) { background_command(helper) } else { None };
        let mut cmd = helper_command(cmd.unwrap_or_else(|| wine.command(&helper_path)), &run_exe_dir);
        // native Windows: its output in the launcher's log (Wine: printed as it goes, a pipe
        // read to its end would wait for the wineserver it starts)
        let status = if cfg!(windows) {
            let out = cmd.output().with_context(|| format!("running pre-launch helper {helper}"))?;
            for line in helper_lines(&out.stdout).chain(helper_lines(&out.stderr)) {
                eprintln!("{helper}: {line}");
            }
            out.status
        } else {
            cmd.status().with_context(|| format!("running pre-launch helper {helper}"))?
        };
        if !status.success() {
            bail!("pre-launch helper {helper} failed: {status}");
        }
    }
    // programs left running beside the game (Sega ALLS's amdaemon.exe), with the game's payload
    // when the system starts it through wal-loader; ended with the game's leftovers (headless:
    // started inside the game's gamescope instead)
    if !opts.headless && !use_gamescope {
        for mut cmd in profile.background.iter().filter_map(|p| background_command(p)) {
            own_group(&mut cmd);
            eprintln!("launcher: starting background program {:?}", cmd.get_program());
            let child = cmd.spawn().with_context(|| format!("starting background program {:?}", cmd.get_program()))?;
            wine.adopt(&child);
        }
    }
    if !profile.background.is_empty() && !opts.headless && !use_gamescope {
        std::thread::sleep(Duration::from_millis(profile.background_wait_ms));
        // the payload log the background program created: the game's lines appended to it
        cmd.env("WAL_LOG_APPEND", "1");
    }
    // the touch surface's kind (`input.touch`), for games mapping a touchpad differently from a
    // touchscreen (maimai: the touchpad is the round screen itself)
    if profile.input.touch && !opts.no_input && let Some(screen) = touch::surface() {
        cmd.env("WAL_TOUCH_SURFACE", if screen { "touchscreen" } else { "touchpad" });
    }
    // the lightguns plugged (`input.guns_enabled`), for games giving a player several guns
    if profile.input.guns_enabled && !opts.no_input {
        let count = guns::count();
        eprintln!("launcher: {count} lightgun(s) (WAL_GUN_COUNT)");
        cmd.env("WAL_GUN_COUNT", count.to_string());
    }
    // no "ms-gamingoverlay" window over the game (restored when the run ends)
    #[cfg(windows)]
    let _gamebar = gamebar::GameBarOff::new();
    // the display not blanked by its idle timeout during the game
    #[cfg(windows)]
    let _awake = awake::Awake::new();
    let child = cmd.spawn().context("starting the game")?;
    let host = session::Host {
        stop: Box::new(|_| {
            let _ = wine.wineserver("-k");
        }),
        kill: Box::new(|child| kill_game(&wine, child)),
        adopt: Box::new(|child| wine.adopt(child)),
        // `exe=<file> [cwd=<dir>] args`: that executable of the game directory, with only these
        // arguments (the test menu program), run from that folder of the game directory (its
        // batch file's pushd: Virtua Fighter eSports' vf5fs\vfes.exe); otherwise the game with
        // its own plus these
        relaunch: Some(Box::new(|args: &str| {
            let words: Vec<&str> = args.split(' ').filter(|a| !a.is_empty()).collect();
            let (exe, cwd, args): (Option<&str>, Option<&str>, Vec<String>) = match words.first().and_then(|w| w.strip_prefix("exe=")) {
                Some(exe) => {
                    let cwd = words.get(1).and_then(|w| w.strip_prefix("cwd="));
                    (Some(exe), cwd, words[1 + cwd.is_some() as usize..].iter().map(|a| a.to_string()).collect())
                }
                None => (None, None, profile.args.iter().cloned().chain(words.iter().map(|a| a.to_string())).collect()),
            };
            let mut cmd = game_command(&args, true, exe);
            if let Some(cwd) = cwd {
                cmd.current_dir(run_exe_dir.join(cwd));
            }
            Ok(cmd.spawn()?)
        })),
        quit_first: true,
    };
    let s = session::Session {
        opts,
        server: &server,
        hub: &mut hub,
        net_outputs: net_outputs.as_ref(),
        script: script.as_ref(),
        stop: &stop,
        touch: profile.input.touch,
    };
    session::drive(s, &host, child)?;
    Ok(())
}

/// The network outputs (MAMEHooker, BackForceFeeder) when the profile turns them on.
fn start_net_outputs(profile: &Profile) -> Option<net_outputs::NetOutputs> {
    profile.env.get(net_outputs::ENV).is_some_and(|v| matches!(v.trim(), "1" | "true" | "on")).then(|| {
        let port = profile.env.get(net_outputs::PORT_ENV).and_then(|p| p.trim().parse().ok()).unwrap_or(8000);
        let name = profile.env.get(net_outputs::NAME_ENV).map(|n| n.trim().to_string()).filter(|n| !n.is_empty()).unwrap_or_else(|| profile.slug());
        net_outputs::NetOutputs::start(&name, port)
    })?
}

/// Whether a 32-bit game whose payload is one of its own DLLs (`payload_install`) gets it from
/// its start too, through wal-loader: on native Windows with registry files, whose HKLM keys are
/// in the payload's registry redirect (HKCU), which the game's first reads have to go through
/// (Need for Speed Underground's .NET shell read its data engine's key before loading
/// GVRInputRaw.dll, found nothing in the PC's HKLM, and quit: a NullReferenceException at
/// `RegistryKey.Close`). Under Wine the keys are in the prefix's own HKLM.
/// Native Windows: a profile window of its gamescope's size (`WAL_WINDOW_SIZE: 640x480`, the
/// game's picture gamescope fitted to the screen) made the `aspect` window of that ratio,
/// centered over the screen; `None` for any other window size. Beach Head 2000 / 2002 / 2003's
/// frontends were a 640x480 window in the screen's corner.
fn gamescope_window(window: Option<&str>, gamescope: (u32, u32)) -> Option<(&'static str, String)> {
    let (w, h) = window?.trim().split_once('x')?;
    let size: (u32, u32) = (w.trim().parse().ok()?, h.trim().parse().ok()?);
    if size != gamescope || size.0 == 0 || size.1 == 0 {
        return None;
    }
    fn gcd(a: u32, b: u32) -> u32 {
        if b == 0 { a } else { gcd(b, a % b) }
    }
    let g = gcd(size.0, size.1);
    Some(("aspect", format!("{}:{}", size.0 / g, size.1 / g)))
}

#[cfg(test)]
mod gamescope_window_tests {
    #[test]
    fn gamescope_sized_windows_fitted() {
        assert_eq!(super::gamescope_window(Some("640x480"), (640, 480)), Some(("aspect", "4:3".into())));
        assert_eq!(super::gamescope_window(Some("1280x720"), (1280, 720)), Some(("aspect", "16:9".into())));
        assert_eq!(super::gamescope_window(Some("screen"), (640, 480)), None);
        assert_eq!(super::gamescope_window(Some("800x600"), (640, 480)), None);
        assert_eq!(super::gamescope_window(None, (640, 480)), None);
    }
}

/// Native Windows: the settings standing for a portrait gamescope screen (`<w>x<h>`, taller than
/// wide), none for another. The game sees a `<w>x<h>` desktop (its window's client size in those
/// units too), its window is the centered rectangle of that ratio, black beside it, and its OpenGL
/// viewports of that size are fitted into it. Cut The Rope (MonoGame / OpenTK, 1080x1920 full
/// screen) laid its portrait picture out in a 1920x1080 window: its top in the left part.
fn portrait_gamescope((w, h): (u32, u32)) -> Vec<(&'static str, String)> {
    if w == 0 || h <= w {
        return Vec::new();
    }
    fn gcd(a: u32, b: u32) -> u32 {
        if b == 0 { a } else { gcd(b, a % b) }
    }
    let g = gcd(w, h);
    vec![
        ("WAL_DESKTOP_SIZE", format!("{w}x{h}")),
        ("WAL_DESKTOP_CLIENT", "1".into()),
        ("WAL_WINDOW_SIZE", "aspect".into()),
        ("WAL_D3D9_ASPECT", format!("{}:{}", w / g, h / g)),
        ("WAL_GL_SIZE", format!("{w}x{h}")),
    ]
}

#[cfg(test)]
mod portrait_gamescope_tests {
    #[test]
    fn portrait_screens_only() {
        let env = super::portrait_gamescope((1080, 1920));
        assert!(env.contains(&("WAL_DESKTOP_SIZE", "1080x1920".into())));
        assert!(env.contains(&("WAL_D3D9_ASPECT", "9:16".into())));
        assert!(env.contains(&("WAL_WINDOW_SIZE", "aspect".into())));
        assert!(super::portrait_gamescope((1920, 1080)).is_empty());
        assert!(super::portrait_gamescope((0, 0)).is_empty());
    }
}

/// A payload or profile file name's path from the game root: next to the executable
/// (`file.dll`), or a path from the game root (`dir/file.dll`, `./file.dll`: the root itself).
/// Twisted's and Need for Speed Carbon's races (`NSR_S1.exe`, in the root) need `./GvrIO.dll`,
/// `./OpenAL32.dll` there, not next to the frontend (`_Cabinet/Shell/bin/AMPlayer.exe`): put
/// there, the race did not start ("OpenAL32.dll not found").
fn payload_at(name: &str, exe_subdir: &Path) -> PathBuf {
    if name.contains(['/', '\\']) {
        name.split(['/', '\\']).filter(|c| !c.is_empty() && *c != ".").collect()
    } else {
        exe_subdir.join(name)
    }
}

/// A name relative to the executable's folder (`local_dlls`: Windows' private assemblies
/// `Microsoft.VC90.MFC/mfc90.dll`, DXVK's DLLs) as a `payload_at` name.
fn exe_relative(name: &str, exe_subdir: &Path) -> &'static str {
    if exe_subdir.as_os_str().is_empty() || !name.contains(['/', '\\']) {
        // plain names are next to the executable already; a path then is one from the root
        return Box::leak(name.to_string().into_boxed_str());
    }
    let joined = exe_subdir.join(name).to_string_lossy().replace('\\', "/");
    Box::leak(joined.into_boxed_str())
}

#[cfg(test)]
mod payload_at_tests {
    use std::path::{Path, PathBuf};

    #[test]
    fn dot_paths_from_the_root() {
        let sub = Path::new("_Cabinet/Shell/bin");
        assert_eq!(super::payload_at("./GvrIO.dll", sub), PathBuf::from("GvrIO.dll"));
        assert_eq!(super::payload_at("GvrIO.dll", sub), PathBuf::from("_Cabinet/Shell/bin/GvrIO.dll"));
        assert_eq!(super::payload_at("_Cabinet/Hercules/USBIOExtreme.dll", sub), PathBuf::from("_Cabinet/Hercules/USBIOExtreme.dll"));
        assert_eq!(super::payload_at("./x64/a.dll", sub), PathBuf::from("x64/a.dll"));
    }

    #[test]
    fn executable_relative_names() {
        let sub = Path::new("bin");
        let at = |n| super::payload_at(super::exe_relative(n, sub), sub);
        assert_eq!(at("Microsoft.VC90.MFC/mfc90.dll"), PathBuf::from("bin/Microsoft.VC90.MFC/mfc90.dll"));
        assert_eq!(at("d3d9.dll"), PathBuf::from("bin/d3d9.dll"));
        let root = Path::new("");
        assert_eq!(super::payload_at(super::exe_relative("Microsoft.VC90.MFC/mfc90.dll", root), root), PathBuf::from("Microsoft.VC90.MFC/mfc90.dll"));
    }
}

fn loads_payload_at_start(windows: bool, registry: bool) -> bool {
    windows && registry
}

#[cfg(test)]
mod payload_at_start_tests {
    #[test]
    fn windows_registry_games_only() {
        assert!(super::loads_payload_at_start(true, true));
        assert!(!super::loads_payload_at_start(true, false));
        assert!(!super::loads_payload_at_start(false, true));
        assert!(!super::loads_payload_at_start(false, false));
    }
}

/// A profile file not installed on native Windows: the runner's vkd3d-proton (Hydro Thunder's
/// d3d12.dll), Windows has its own Direct3D 12; another runner component the dump has a file of
/// that name for (Xtom 3D's dgVoodoo Glide2x.dll, not gxvk's): the dump's DLLs win there.
fn native_windows_skips(src: &str, in_dump: bool, windows: bool) -> bool {
    windows && src.strip_prefix("{runner}").is_some_and(|rel| rel.contains("/vkd3d-proton/") || in_dump)
}

#[cfg(test)]
mod native_windows_file_tests {
    #[test]
    fn vkd3d_skipped_on_windows_only() {
        let d3d12 = "{runner}/lib/wine/vkd3d-proton/i386-windows/d3d12.dll";
        assert!(super::native_windows_skips(d3d12, false, true));
        assert!(!super::native_windows_skips(d3d12, false, false));
        let glide = "{runner}/lib/wine/gxvk/i386-windows/glide2x.dll";
        assert!(!super::native_windows_skips(glide, false, true));
        assert!(super::native_windows_skips(glide, true, true));
        assert!(!super::native_windows_skips(glide, true, false));
        assert!(!super::native_windows_skips("files/vcthunder/vcthunder.ini", true, true));
    }
}

/// A pre-launch helper's command: from the game's folder, without input (its output logged) (Mario Kart Arcade GP
/// DX's PreprocessAmAuth.exe waits for a key after its messages, `getchar`: forever on native
/// Windows with the launcher's open stdin).
fn helper_command(mut cmd: Command, dir: &Path) -> Command {
    cmd.current_dir(dir).stdin(std::process::Stdio::null());
    cmd
}

/// A helper's printed lines, the empty ones left out.
fn helper_lines(out: &[u8]) -> impl Iterator<Item = String> + '_ {
    out.split(|&b| b == b'\n').map(|l| String::from_utf8_lossy(l).trim().to_string()).filter(|l| !l.is_empty())
}

#[cfg(test)]
mod helper_lines_tests {
    #[test]
    fn printed_lines() {
        let lines: Vec<String> = super::helper_lines(b"Checking....\r\n\r\nNG!\r\n").collect();
        assert_eq!(lines, ["Checking....", "NG!"]);
    }
}

#[cfg(all(test, unix))]
mod helper_command_tests {
    #[test]
    fn a_helper_reading_its_input_ends() {
        let dir = std::env::temp_dir();
        let out = super::helper_command(std::process::Command::new("cat"), &dir).output().unwrap();
        assert!(out.status.success() && out.stdout.is_empty());
    }
}
