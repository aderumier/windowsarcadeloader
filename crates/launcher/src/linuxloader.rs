//! The Linux loader's games (system `linuxloader`, `docs/LINUXLOADER-INTEGRATION.md`): Lindbergh,
//! Raw Thrills, IGS... ELF games, run by the Linux loader program instead of Wine. The launcher
//! keeps everything in front of the game (profile, GUI, image, input, outputs): the Linux loader
//! connects to its TCP server as a payload does (`INPUT_MODE = 3`), reads the virtual sticks and
//! sends its force feedback and lamps back.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::{Child, Command};

use anyhow::{Context, Result, bail};
use serde_yaml_ng::Value;

use crate::config::{Profile, expand_env};
use crate::{RunOptions, gamescope, headless_gamescope, input, own_group, screen_placeholders, screen_size, server, session, split, stretched};

pub const SYSTEM: &str = "linuxloader";
/// The configuration file the launcher writes in the game's run directory.
const INI: &str = "linuxloader.ini";
/// The Linux loader's TCP input (INPUT_MODE = 3): the launcher's port, and the virtual sticks'
/// inputs to its actions (`b1=Trigger,lx=GunX`: the profile's native_map).
const TCP_PORT: &str = "TCP_PORT";
const TCP_MAP: &str = "TCP_MAP";

/// The dump's executable as a path of this machine (Linux: the profile's Wine `Z:` path).
fn exe_path(exe: &str) -> PathBuf {
    if cfg!(windows) {
        PathBuf::from(exe)
    } else {
        PathBuf::from(exe.strip_prefix("Z:").unwrap_or(exe).replace('\\', "/"))
    }
}

/// The Linux loader program (Windows: its `.exe`).
fn bin_path(profile: &Profile) -> PathBuf {
    let bin = profile.path(&profile.linuxloader.bin);
    if cfg!(windows) && bin.extension().is_none() { bin.with_extension("exe") } else { bin }
}

/// A configuration value: a scalar, `{VAR}` expanded from `env`, then the screen placeholders
/// (`expand`).
fn ini_value(v: &Value, env: &BTreeMap<String, String>, expand: &dyn Fn(&str) -> String) -> Option<String> {
    let text = match v {
        Value::String(s) => s.clone(),
        Value::Number(n) => n.to_string(),
        Value::Bool(b) => b.to_string(),
        _ => return None,
    };
    Some(expand(&expand_env(&text, env)))
}

/// The Linux loader's configuration file: `[Section]` then `KEY = value` lines. A `{VAR}` left
/// (no such variable) is an error: the Linux loader would read it as 0.
pub fn ini_text(
    ini: &BTreeMap<String, BTreeMap<String, Value>>,
    env: &BTreeMap<String, String>,
    expand: &dyn Fn(&str) -> String,
) -> Result<String> {
    let mut out = String::from("# Written by the launcher at each start: change the game's profile instead.\n");
    for (section, keys) in ini {
        out.push_str(&format!("\n[{section}]\n"));
        for (key, value) in keys {
            if value.is_null() {
                continue;
            }
            let value = ini_value(value, env, expand).with_context(|| format!("linuxloader.ini.{section}.{key}: not a scalar"))?;
            if let Some(start) = value.find('{')
                && value[start..].contains('}')
            {
                bail!("linuxloader.ini.{section}.{key}: {value:?}: no such variable in env");
            }
            out.push_str(&format!("{key} = {value}\n"));
        }
    }
    Ok(out)
}

/// The game's own command on this machine (`[]`: the Linux loader): on Windows,
/// `windows_command` when set.
fn platform_command(config: &crate::config::LinuxLoaderConfig, windows: bool) -> &[String] {
    match &config.windows_command {
        Some(command) if windows => command,
        _ => &config.command,
    }
}

/// The configuration's sections for this machine: on Windows, `windows_ini` over `ini`.
fn platform_ini(config: &crate::config::LinuxLoaderConfig, windows: bool) -> BTreeMap<String, BTreeMap<String, Value>> {
    let mut ini = config.ini.clone();
    if windows {
        for (section, keys) in &config.windows_ini {
            ini.entry(section.clone()).or_default().extend(keys.iter().map(|(k, v)| (k.clone(), v.clone())));
        }
    }
    ini
}

/// The Linux loader's LD_LIBRARY_PATH: the profile's `library_path_first`, `library_path` and
/// `library_path_last` folders that exist (`{game}`, `{dump}`, `{loader}`: the Linux loader's
/// folder, relative to the root), then `inherited` (the profile's env).
fn library_path(profile: &Profile, game: &Path, dump: &Path, loader: &Path, inherited: Option<&str>) -> String {
    let l = &profile.linuxloader;
    let mut dirs: Vec<String> = l
        .library_path_first
        .iter()
        .chain(&l.library_path)
        .chain(&l.library_path_last)
        .map(|d| {
            let d = d
                .replace("{game}", &game.to_string_lossy())
                .replace("{dump}", &dump.to_string_lossy())
                .replace("{loader}", &loader.to_string_lossy());
            profile.path(Path::new(&d)).to_string_lossy().into_owned()
        })
        .filter(|d| Path::new(d).is_dir())
        .collect();
    dirs.extend(inherited.into_iter().filter(|v| !v.is_empty()).map(String::from));
    dirs.join(":")
}

/// `{lib:NAME}` in a command: NAME's path in the first `library_path` folder holding it (a
/// system library preloaded by its path, not found through the game's own RPATH first); NAME
/// alone when none has it.
fn library_files(v: &str, library_path: &str) -> String {
    let mut out = String::new();
    let mut rest = v;
    while let Some(start) = rest.find("{lib:") {
        let Some(len) = rest[start..].find('}') else { break };
        let name = &rest[start + 5..start + len];
        out.push_str(&rest[..start]);
        let found = library_path.split(':').map(|d| Path::new(d).join(name)).find(|p| p.exists());
        out.push_str(&found.map_or_else(|| name.to_string(), |p| p.to_string_lossy().into_owned()));
        rest = &rest[start + len + 1..];
    }
    out.push_str(rest);
    out
}

/// The game's processes killed: its process group (Linux), its process tree (Windows).
fn kill_tree(child: &Child, signal: &str) {
    #[cfg(unix)]
    let _ = Command::new("kill").args([signal, "--", &format!("-{}", child.id())]).stderr(std::process::Stdio::null()).status();
    #[cfg(windows)]
    {
        let _ = signal;
        let _ = Command::new("taskkill").args(["/F", "/T", "/PID", &child.id().to_string()]).output();
    }
}

pub fn run(profile: &Profile, opts: &RunOptions, script: Option<crate::script::Script>) -> Result<()> {
    if cfg!(windows) && opts.headless {
        bail!("--headless needs gamescope: Linux only");
    }
    if profile.exe.is_empty() {
        bail!("{}: launch a game from its dump (directory or <gameid>.linuxloader file)", profile.id);
    }
    let exe = exe_path(&profile.exe);
    if !exe.is_file() {
        bail!("game executable not found: {}", exe.display());
    }
    let exe_dir = exe.parent().context("executable without directory")?;
    let bin = bin_path(profile);
    let command = platform_command(&profile.linuxloader, cfg!(windows));
    let own_command = !command.is_empty();
    if !own_command && !bin.is_file() && !opts.dry_run {
        bail!("Linux loader not found: {} (linuxloader.bin)", bin.display());
    }

    // the screen's size placeholders (headless: gamescope's screen)
    let real_screen = screen_size();
    let use_gamescope = cfg!(unix)
        && profile.gamescope.enabled
        && (!profile.gamescope.narrow_screen_only
            || real_screen.is_some_and(|(w, h)| profile.gamescope.width > 0 && w * profile.gamescope.height < profile.gamescope.width * h));
    let screen = if opts.headless {
        let conf = headless_gamescope(&profile.gamescope);
        (conf.width, conf.height)
    } else if use_gamescope && profile.gamescope.width > 0 && profile.gamescope.height > 0 {
        (profile.gamescope.width, profile.gamescope.height)
    } else {
        real_screen.unwrap_or((1920, 1080))
    };
    let game_env: BTreeMap<String, String> =
        profile.env.iter().map(|(k, v)| (k.clone(), screen_placeholders(v, screen, &profile.env))).collect();

    // its configuration, written at each start in the game's run directory
    let run_dir = profile.path(&profile.linuxloader.run_dir).join(profile.slug() + &split::suffix(opts.instance));
    let ini_file = run_dir.join(INI);
    let mut sections = platform_ini(&profile.linuxloader, cfg!(windows));
    // the Sinden border (WAL_SINDEN_BORDER, its size): the Linux loader's white frame, unless the
    // profile sets it (its own BORDER_ENABLED = AUTO finds no gun with the launcher's TCP input)
    {
        let display = sections.entry("Display".into()).or_default();
        if !display.contains_key("BORDER_ENABLED") {
            let border = crate::sinden::select(profile)?;
            display.insert("BORDER_ENABLED".into(), Value::from(i64::from(border.is_some())));
            if let Some(border) = border {
                display.entry("WHITE_BORDER_PERCENTAGE".into()).or_insert_with(|| Value::from(border.percent));
                display.entry("BLACK_BORDER_PERCENTAGE".into()).or_insert_with(|| Value::from(border.black_percent));
                eprintln!("sinden: border {}% (Linux loader)", border.percent);
            }
        }
    }
    // --debug: the Linux loader's debug messages
    if opts.debug {
        sections.entry("System".into()).or_default().insert("DEBUG_MSGS".into(), Value::from(1));
    }
    let ini = ini_text(&sections, &game_env, &|v| screen_placeholders(v, screen, &profile.env))?;

    let exe_name = exe.file_name().context("executable without name")?;
    let dump_root = {
        let mut root = exe_dir;
        for _ in 0..profile.exe_depth {
            root = root.parent().unwrap_or(root);
        }
        root
    };
    let loader_dir = bin.parent().unwrap_or(exe_dir);
    let library_path = library_path(profile, exe_dir, dump_root, loader_dir, game_env.get("LD_LIBRARY_PATH").map(String::as_str));
    let mut cmd = if own_command {
        // a game the Linux loader does not run: the profile's command
        let place = |v: &str| {
            screen_placeholders(
                &library_files(v, &library_path)
                    .replace("{game}", &exe_dir.to_string_lossy())
                    .replace("{dump}", &dump_root.to_string_lossy())
                    .replace("{exe}", &exe.to_string_lossy())
                    .replace("{loader}", &loader_dir.to_string_lossy())
                    .replace("{library_path}", &library_path),
                screen,
                &profile.env,
            )
        };
        let argv: Vec<String> = command.iter().map(|a| place(a)).collect();
        let mut cmd = Command::new(&argv[0]);
        cmd.args(&argv[1..]).args(profile.args.iter().map(|a| screen_placeholders(a, screen, &profile.env)));
        let dir = &profile.linuxloader.command_dir;
        cmd.current_dir(if dir.is_empty() { exe_dir.to_path_buf() } else { PathBuf::from(place(dir)) });
        cmd
    } else {
        let mut cmd = Command::new(&bin);
        cmd.args(&profile.linuxloader.args)
            .args(profile.args.iter().map(|a| screen_placeholders(a, screen, &profile.env)))
            .arg("-c")
            .arg(&ini_file)
            // the game's folder and its ELF there (as Batocera's generator, `-g`: the Linux loader's
            // Windows build hands a Unity game over to its launcher from it); the name, not its own
            // search among its known file names
            .arg("-g")
            .arg(exe_dir)
            .arg(exe_name)
            // from its own folder (as Batocera's generator): it finds linuxloader.so there
            .current_dir(bin.parent().unwrap_or(exe_dir));
        cmd
    };
    cmd
        // the profile's environment, but the launcher's own options (WAL_*: in the ini)
        .envs(game_env.iter().filter(|(k, _)| !k.starts_with("WAL_")))
        .envs(&profile.linuxloader.env)
        // the game's libraries, the loader's runtimes
        .env("LD_LIBRARY_PATH", &library_path)
        // the Linux loader's TCP input (its input/tcpInput.c)
        .env(TCP_PORT, profile.port.to_string())
        // the virtual sticks' inputs to the Linux loader's actions (`b1=Trigger,lx=GunX`)
        .env(TCP_MAP, profile.native_map.iter().map(|(k, v)| format!("{k}={v}")).collect::<Vec<_>>().join(","));
    if opts.debug {
        // its 64-bit Windows bridge's log
        cmd.env("LL64_LOG", "1");
    }
    if profile.input.guns_enabled && !opts.no_input {
        let count = crate::guns::count();
        eprintln!("launcher: {count} lightgun(s) (WAL_GUN_COUNT)");
        cmd.env("WAL_GUN_COUNT", count.to_string());
    }
    let stretch = profile.env.get("WAL_KEEP_ASPECT_RATIO").is_some_and(|v| v.trim() == "0");
    if opts.headless {
        cmd = gamescope(&stretched(&headless_gamescope(&profile.gamescope), stretch), cmd);
    } else if use_gamescope {
        cmd = gamescope(&stretched(&profile.gamescope, stretch), cmd);
    }
    // own process group: whatever the game leaves is killed with it at the end
    own_group(&mut cmd);
    // its messages (standard output) with the launcher's: in the game's log
    if !opts.dry_run {
        cmd.stdout(std::io::stderr());
    }

    eprintln!("game: {} ({}), Linux loader", profile.name.as_deref().unwrap_or(&profile.id), profile.id);
    eprintln!("profile layers: {:?}", profile.sources);
    eprintln!("game directory: {}", exe_dir.display());
    eprintln!("run directory: {}", run_dir.display());
    if opts.dry_run {
        for (k, v) in cmd.get_envs() {
            if let Some(v) = v {
                println!("{}={}", k.to_string_lossy(), v.to_string_lossy());
            }
        }
        println!("# {}\n{ini}", ini_file.display());
        let argv: Vec<_> = std::iter::once(cmd.get_program()).chain(cmd.get_args()).collect();
        println!("cd {:?} && {:?}", cmd.get_current_dir().unwrap_or(exe_dir), argv);
        return Ok(());
    }
    std::fs::create_dir_all(&run_dir).with_context(|| format!("creating {}", run_dir.display()))?;
    std::fs::write(&ini_file, ini).with_context(|| format!("writing {}", ini_file.display()))?;

    let stop = crate::stop_flag()?;
    let server = server::Server::start(profile.port)?;
    let net_outputs = crate::start_net_outputs(profile);
    let mut hub = input::Hub::new(profile)?;
    #[cfg(windows)]
    let _gamebar = crate::gamebar::GameBarOff::new();
    #[cfg(windows)]
    let _awake = crate::awake::Awake::new();
    let child = cmd.spawn().with_context(|| format!("starting {}", cmd.get_program().to_string_lossy()))?;
    let host = session::Host {
        // the Linux loader's own exit first (its board files, eeprom and sram, saved)
        stop: Box::new(|child| kill_tree(child, "-TERM")),
        kill: Box::new(|child| kill_tree(child, "-KILL")),
        adopt: Box::new(|_| {}),
        relaunch: None,
        quit_first: false,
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

#[cfg(test)]
mod tests {
    #[test]
    fn windows_ini_over_ini() {
        let yaml = |t: &str| serde_yaml_ng::from_str::<BTreeMap<String, BTreeMap<String, Value>>>(t).unwrap();
        let config = crate::config::LinuxLoaderConfig {
            bin: "linuxloader/linuxloader".into(),
            run_dir: "run".into(),
            args: vec![],
            command: vec!["runner".into()],
            windows_command: Some(vec![]),
            command_dir: String::new(),
            ini: yaml("Display: {WIDTH: '{screen_width}', FULLSCREEN: 0, HIDE_CURSOR: 1}"),
            windows_ini: yaml("Display: {WIDTH: null, FULLSCREEN: 1}"),
            library_path: vec![],
            library_path_first: vec![],
            library_path_last: vec![],
            env: BTreeMap::new(),
        };
        let text = |w| ini_text(&platform_ini(&config, w), &BTreeMap::new(), &|v| v.replace("{screen_width}", "1366")).unwrap();
        assert!(text(false).contains("FULLSCREEN = 0\nHIDE_CURSOR = 1\nWIDTH = 1366\n"));
        assert!(text(true).contains("[Display]\nFULLSCREEN = 1\nHIDE_CURSOR = 1\n") && !text(true).contains("WIDTH"));
        // its own command, the Linux loader on Windows
        assert_eq!(platform_command(&config, false), ["runner"]);
        assert!(platform_command(&config, true).is_empty());
    }

    use super::*;

    #[test]
    fn library_file_placeholder() {
        let dir = std::env::temp_dir().join("wal-lib-placeholder");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("libX.so.1"), b"").unwrap();
        let path = format!("/nonexistent:{}", dir.display());
        assert_eq!(library_files("a:{lib:libX.so.1}:{lib:libY.so}", &path), format!("a:{}:libY.so", dir.join("libX.so.1").display()));
    }

    #[test]
    fn exe_from_wine_path() {
        if cfg!(unix) {
            assert_eq!(exe_path("Z:\\games\\Nerf Arcade\\nerf"), PathBuf::from("/games/Nerf Arcade/nerf"));
        }
    }

    #[test]
    fn ini() {
        let yaml = "Input: {INPUT_MODE: 3}\nDisplay: {FULLSCREEN: true, WIDTH: '{WAL_W}'}\n";
        let ini: BTreeMap<String, BTreeMap<String, Value>> = serde_yaml_ng::from_str(yaml).unwrap();
        let env = BTreeMap::from([("WAL_W".to_string(), "1280".to_string())]);
        let screen = |v: &str| v.replace("{screen_height}", "720");
        let text = ini_text(&ini, &env, &screen).unwrap();
        assert!(text.ends_with("\n[Display]\nFULLSCREEN = true\nWIDTH = 1280\n\n[Input]\nINPUT_MODE = 3\n"), "{text}");
        let height: BTreeMap<String, BTreeMap<String, Value>> = serde_yaml_ng::from_str("Display: {HEIGHT: '{screen_height}'}").unwrap();
        assert!(ini_text(&height, &env, &screen).unwrap().ends_with("HEIGHT = 720\n"));
        for bad in ["Input: {X: [1]}", "Emulation: {FREEPLAY: '{WAL_NOPE}'}"] {
            let bad: BTreeMap<String, BTreeMap<String, Value>> = serde_yaml_ng::from_str(bad).unwrap();
            assert!(ini_text(&bad, &env, &screen).is_err(), "{bad:?}");
        }
    }
}
