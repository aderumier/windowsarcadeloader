//! Wine runner: environment, prefix setup and process launch.
//!
//! Follows batocera-wine: same library order (32-bit system libs, runner i386-unix,
//! 64-bit system libs, runner x86_64-unix, then the runner's own FFmpeg last), GE-Proton
//! prefixes get vkd3d and icu linked in, prefixes are updated when the runner changes.
//! A new prefix is unpacked from `<prefix>.tar.gz` when present (`tools/prefix-archive.sh`).
//! Verbs are installed by the launcher (`tricks.rs`, `dotnet11.rs`): no winetricks, cabextract or
//! 7z on the machine.

use std::ffi::OsStr;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitStatus};

use anyhow::{Context, Result, bail};

use crate::config::{Graphics, Profile};

mod cabinet;
pub mod downloads;
// the Windows launcher's VC++ 2003 installer (win/runtimes.rs); its tests on Linux
#[cfg_attr(unix, allow(dead_code))]
pub mod nsis;
mod dotnet11;
pub mod tricks;

pub struct Wine {
    pub runner: PathBuf,
    /// Runner whose DXVK is used when `runner` ships none (profile `dxvk_from`).
    dxvk_runner: Option<PathBuf>,
    pub prefix: PathBuf,
    /// `<archive>.tar.gz` / `<archive>.version` a new prefix is unpacked from.
    archive: PathBuf,
    /// Compute everything but change nothing on disk.
    pub dry_run: bool,
    env: Vec<(String, String)>,
    overrides: Vec<String>,
    /// Where prefix setup reports its progress (the frontend's prefix window).
    pub progress: Option<std::sync::mpsc::Sender<Progress>>,
}

/// Prefix setup progress.
#[derive(Clone, Debug)]
pub enum Progress {
    /// The prefix archive unpacked: fraction of its bytes read.
    Unpack(f32),
    /// The verb `index` of `total` starts (`done` false) or is installed (`done` true).
    Verb { index: usize, total: usize, verb: String, done: bool },
}

const D3D_DLLS: [&str; 5] = ["d3d8", "d3d9", "d3d10core", "d3d11", "dxgi"];

/// Verbs whose native DLLs break other games: native only for the games listing them
/// (native DirectPlay: kept away from the games that never needed it; Microsoft's scripting
/// (`wsh57`): the other games keep wine's).
const ISOLATED_TRICKS: [&str; 3] = ["dsound", "directplay", "wsh57"];

/// Registry settings applied right after a winetricks verb (`reg add` arguments), for verbs
/// whose defaults would affect the other games of the shared prefix.
const TRICK_SETTINGS: &[(&str, &[&[&str]])] = &[];

const WINEBUS: &str = r"HKLM\System\CurrentControlSet\Services\winebus";

/// Registry settings of every prefix (`reg add` arguments), applied once (`.wal-settings`
/// keeps the ones applied).
///
/// No game controller in Wine: winebus' SDL, evdev and hidraw backends off, so winmm,
/// DirectInput, XInput and HID see no pad. A cabinet has no PC game controller, its controls
/// are the I/O board's, which the payloads feed from the launcher's virtual sticks; a game
/// also reading a pad itself mixed the players (Dariusburst: P1's left stick moved P1 and P2,
/// the d-pads, through the board, were right).
const PREFIX_SETTINGS: &[&[&str]] = &[
    &[WINEBUS, "/v", "Enable SDL", "/t", "REG_DWORD", "/d", "0", "/f"],
    &[WINEBUS, "/v", "DisableInput", "/t", "REG_DWORD", "/d", "1", "/f"],
    &[WINEBUS, "/v", "DisableHidraw", "/t", "REG_DWORD", "/d", "1", "/f"],
];

/// DLLs a winetricks verb sets to native (its `w_override_dlls`).
fn trick_dlls(verb: &str) -> Vec<String> {
    match verb {
        "dmusic" => vec!["dmusic".into(), "dmusic32".into()],
        "xact" => {
            let mut dlls: Vec<String> = (0..8).map(|i| format!("xaudio2_{i}")).collect();
            dlls.extend((0..8).map(|i| format!("x3daudio1_{i}")));
            dlls.extend((1..6).map(|i| format!("xapofx1_{i}")));
            dlls.extend((0..11).map(|i| format!("xactengine2_{i}")));
            dlls.extend((0..8).map(|i| format!("xactengine3_{i}")));
            dlls
        }
        "directplay" => ["dplaysvr.exe", "dplayx", "dpmodemx", "dpnet", "dpnhpast", "dpnhupnp", "dpnsvr.exe", "dpwsockx"]
            .map(String::from)
            .to_vec(),
        // registrations, sound bank, fonts: no DLL override
        "dsdmo" | "gmdls" | "fakejapanese" => vec![],
        "dotnet11" => dotnet11::DLLS.map(String::from).to_vec(),
        "wsh57" => ["jscript", "scrrun", "vbscript", "cscript.exe", "wscript.exe"].map(String::from).to_vec(),
        _ => vec![verb.into()],
    }
}

fn existing_unique(candidates: &[&str]) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = Vec::new();
    for c in candidates {
        let p = Path::new(c);
        if let Ok(real) = p.canonicalize()
            && !out.iter().any(|o| o.canonicalize().ok().as_ref() == Some(&real))
        {
            out.push(p.to_path_buf());
        }
    }
    out
}

/// `<root>/<lib dir>/<component>/<arch>`, across runner layouts.
fn component_in(root: &Path, component: &str, arch: &str) -> Option<PathBuf> {
    ["lib/wine", "lib", "lib64/wine", "lib32/wine"]
        .iter()
        .map(|l| root.join(l).join(component).join(arch))
        .find(|p| p.is_dir())
}

fn join_paths(paths: &[PathBuf]) -> String {
    paths.iter().map(|p| p.display().to_string()).collect::<Vec<_>>().join(":")
}

/// A folder of the prefix holding only links (other games' nested C: folders), or empty.
fn only_links(dir: &Path) -> bool {
    dir.is_dir() && fs::read_dir(dir).is_ok_and(|entries| entries.flatten().all(|e| e.path().is_symlink()))
}

impl Wine {
    pub fn new(config: &Profile, dry_run: bool) -> Result<Wine> {
        let runner = config.path(&config.runners_dir).join(&config.runner);
        if !runner.join("bin/wine").exists() {
            bail!("wine runner not found: {}", runner.display());
        }
        let prefix = config.path(&config.prefix);
        let archive = if config.prefix_archive.as_os_str().is_empty() { prefix.clone() } else { config.path(&config.prefix_archive) };
        let dxvk_runner = (!config.dxvk_from.is_empty()).then(|| config.path(&config.runners_dir).join(&config.dxvk_from));
        let mut wine = Wine { runner, dxvk_runner, prefix, archive, dry_run, env: Vec::new(), overrides: Vec::new(), progress: None };

        let lib32 = if config.lib32_dirs.is_empty() {
            existing_unique(&["/lib32", "/usr/lib32"])
        } else {
            config.lib32_dirs.clone()
        };
        let lib64 = if config.lib64_dirs.is_empty() {
            existing_unique(&["/lib", "/usr/lib", "/lib64", "/usr/lib64"])
        } else {
            config.lib64_dirs.clone()
        };
        let r = &wine.runner;
        let mut ld: Vec<PathBuf> = lib32;
        ld.push(wine.builtin_dir("i386-unix"));
        ld.extend(lib64);
        ld.push(wine.builtin_dir("x86_64-unix"));
        // FFmpeg of the runner for winedmo, last so the system libraries keep priority
        for extra in ["lib/x86_64-linux-gnu", "lib/i386-linux-gnu"] {
            if r.join(extra).is_dir() {
                ld.push(r.join(extra));
            }
        }
        let mut ld = join_paths(&ld);
        if let Ok(user) = std::env::var("LD_LIBRARY_PATH")
            && !user.is_empty()
        {
            ld = format!("{ld}:{user}");
        }

        let ntsync = fs::File::options().read(true).write(true).open("/dev/ntsync").is_ok();
        let path = format!("{}:{}", r.join("bin").display(), std::env::var("PATH").unwrap_or_default());
        let winedllpath = join_paths(&[wine.builtin_dir("i386-windows"), wine.builtin_dir("x86_64-windows")]);
        wine.env = vec![
            ("WINEPREFIX".into(), wine.prefix.display().to_string()),
            // WINEDEBUG set in the shell wins, for debugging a game
            ("WINEDEBUG".into(), std::env::var("WINEDEBUG").unwrap_or_else(|_| config.wine_debug.clone())),
            ("WINEDLLPATH".into(), winedllpath),
            ("LD_LIBRARY_PATH".into(), ld),
            ("PATH".into(), path),
            ("WINEDISABLEFASTSYNC".into(), if ntsync { "0" } else { "1" }.into()),
            ("DXVK_LOG_LEVEL".into(), "none".into()),
            ("VKD3D_DEBUG".into(), "none".into()),
            ("WINE_MONO_OVERRIDES".into(), "Microsoft.Xna.Framework.*,Gac=n".into()),
            // the games were validated with a US locale: the user's own language changes their
            // data (Guitar Hero loads a missing French pak, Rainbow Bomber Girl's CSV numbers
            // need a "." decimal point). A UTF-8 one keeps non-ASCII file names. A profile's
            // `env` can still set another locale.
            ("LC_ALL".into(), "en_US.UTF-8".into()),
            ("LANGUAGE".into(), "en_US".into()),
        ];
        if config.wow64 {
            wine.set_env("WINEARCH", "wow64");
        }
        for (k, v) in &config.env {
            wine.set_env(k, v);
        }
        wine.overrides.push("winemenubuilder.exe=".into());
        Ok(wine)
    }

    /// `WAL_DIRS`: none, the `c_folders` are links of the prefix's drive C: (`map_c_folders`).
    pub fn dir_redirects(&self, _folders: &std::collections::BTreeMap<String, PathBuf>, _run_dir: &Path) -> String {
        String::new()
    }

    /// Graphics DLLs installed next to the executable: none, they are the prefix's.
    /// Windows only (the runtimes a game imports): Wine has them built in.
    pub fn scan_imports(&self, _exe: &Path) {}

    /// A background program's own runtimes in its `PATH`: Windows only (Wine has them built in).
    pub fn program_path(&self, _exe: &Path, _pe64: bool) -> Option<String> {
        None
    }

    pub fn local_dlls(&self, _pe64: bool) -> Vec<(PathBuf, &'static str)> {
        Vec::new()
    }

    /// A process of the game: nothing to do (`wineserver -k` ends them all).
    pub fn adopt(&self, _child: &std::process::Child) {}

    pub fn set_env(&mut self, key: &str, value: &str) {
        self.env.retain(|(k, _)| k != key);
        self.env.push((key.into(), value.into()));
    }

    /// Maps cabinet data drives to persistent folders of this game's dump.
    pub fn map_game_drives(&self, drives: &std::collections::BTreeMap<String, PathBuf>, game_root: &Path) -> Result<()> {
        for (letter, directory) in drives {
            let letter = letter.trim_end_matches(':').to_ascii_lowercase();
            if letter.len() != 1 || !letter.as_bytes()[0].is_ascii_alphabetic() || matches!(letter.as_str(), "c" | "z") {
                bail!("invalid cabinet drive {letter:?}: use a letter other than C or Z");
            }
            if directory.as_os_str().is_empty() || directory.is_absolute()
                || directory.components().any(|c| !matches!(c, std::path::Component::Normal(_)))
            {
                bail!("drive {letter}: directory must be relative to the dump root: {}", directory.display());
            }
            let target = game_root.join(directory);
            eprintln!("wine: drive {letter}: -> {}", target.display());
            if self.dry_run { continue; }
            fs::create_dir_all(&target).with_context(|| format!("creating drive {letter}: directory {}", target.display()))?;
            let target = target.canonicalize()?;
            let link = self.prefix.join("dosdevices").join(format!("{letter}:"));
            if fs::symlink_metadata(&link).is_ok() {
                if !link.is_symlink() { bail!("cabinet drive {} is not a symlink", link.display()); }
                if link.canonicalize().ok().as_ref() == Some(&target) { continue; }
                fs::remove_file(&link)?;
            }
            std::os::unix::fs::symlink(&target, &link).with_context(|| format!("mapping drive {letter}:"))?;
        }
        Ok(())
    }

    /// Maps cabinet drive letters to folders of the run directory (the payloads installed there:
    /// the APM3 cabinets' `X:\lib\apm.dll`).
    pub fn map_run_drives(&self, drives: &std::collections::BTreeMap<String, PathBuf>, run_dir: &Path) -> Result<()> {
        for (letter, directory) in drives {
            let letter = letter.trim_end_matches(':').to_ascii_lowercase();
            if letter.len() != 1 || !letter.as_bytes()[0].is_ascii_alphabetic() || matches!(letter.as_str(), "c" | "z") {
                bail!("invalid run drive {letter:?}: use a letter other than C or Z");
            }
            // "." maps the run directory itself (the cabinet's game drive, BlazBlue Cross Tag Battle's W:)
            let whole = directory.as_os_str() == ".";
            if !whole && (directory.as_os_str().is_empty() || directory.components().any(|c| !matches!(c, std::path::Component::Normal(_)))) {
                bail!("drive {letter}: directory must be relative to the run directory: {}", directory.display());
            }
            let target = if whole { run_dir.to_path_buf() } else { run_dir.join(directory) };
            eprintln!("wine: drive {letter}: -> {}", target.display());
            if self.dry_run {
                continue;
            }
            fs::create_dir_all(&target).with_context(|| format!("creating drive {letter}: directory {}", target.display()))?;
            let link = self.prefix.join("dosdevices").join(format!("{letter}:"));
            if fs::symlink_metadata(&link).is_ok() {
                if !link.is_symlink() {
                    bail!("drive {} is not a symlink", link.display());
                }
                fs::remove_file(&link)?;
            }
            std::os::unix::fs::symlink(&target, &link).with_context(|| format!("mapping drive {letter}:"))?;
        }
        Ok(())
    }

    /// The cabinet drives ([`Self::map_game_drives`], [`Self::map_run_drives`]) for the payload's
    /// own redirect (`WAL_DRIVES`: `<letter>=<Windows path>|...`): Wine's mount manager gives
    /// a letter to each disk it finds and replaces a drive link of that letter (a USB disk took
    /// E:, the AMFS drive of Initial D ARCADE STAGE Zero: amdaemon error 4105).
    pub fn drive_redirects(&self, drives: &std::collections::BTreeMap<String, PathBuf>, game_root: &Path,
        run_drives: &std::collections::BTreeMap<String, PathBuf>, run_dir: &Path) -> String
    {
        let game = drives.iter().map(|(l, d)| (l, game_root.join(d)));
        let run = run_drives.iter().map(|(l, d)| (l, if d.as_os_str() == "." { run_dir.to_path_buf() } else { run_dir.join(d) }));
        game.chain(run)
            .map(|(letter, target)| {
                let target = target.canonicalize().unwrap_or(target);
                format!("{}={}", letter.trim_end_matches(':').to_ascii_uppercase(), self.windows_path(&target))
            })
            .collect::<Vec<_>>()
            .join("|")
    }

    /// Links folders of drive C: a game reaches by absolute paths (`C:\Gvr`) to folders of its
    /// run directory (one game runs at a time: the links follow the game launched). A folder the
    /// dump does not have yet (a save folder, Tekken 7's `C:\perforce\...\Saved`) is made in the
    /// dump (`game_root`), as the drives are.
    pub fn map_c_folders(&self, folders: &std::collections::BTreeMap<String, PathBuf>, run_dir: &Path, game_root: &Path) -> Result<()> {
        for (name, directory) in folders {
            let plain = |p: &Path| !p.as_os_str().is_empty() && p.components().all(|c| matches!(c, std::path::Component::Normal(_)));
            if !plain(Path::new(name)) {
                bail!("invalid C: folder {name:?}: a folder path of C:\\");
            }
            // "." is the dump root itself (NASCAR's C:\NASCAR holds its Game and Shell folders)
            if !plain(directory) && directory != Path::new(".") {
                bail!("C:\\{name}: directory must be relative to the dump root: {}", directory.display());
            }
            let target = run_dir.join(directory);
            eprintln!("wine: C:\\{name} -> {}", target.display());
            if self.dry_run { continue; }
            if !target.exists() && directory != Path::new(".") {
                let dump = game_root.join(directory);
                fs::create_dir_all(&dump).with_context(|| format!("creating C:\\{name} directory {}", dump.display()))?;
                // the run directory's links are made: this new folder's too
                if !target.is_symlink() {
                    std::os::unix::fs::symlink(&dump, &target).with_context(|| format!("linking {}", target.display()))?;
                }
            }
            // a nested folder: its parents, existing ones in any case (C:\Program Files)
            let mut parent = self.prefix.join("drive_c");
            let mut parts: Vec<String> = Path::new(name).components().map(|c| c.as_os_str().to_string_lossy().into_owned()).collect();
            let leaf = parts.pop().unwrap_or_default();
            for part in parts {
                let existing = fs::read_dir(&parent)?.flatten().find(|e| e.file_name().to_string_lossy().eq_ignore_ascii_case(&part));
                parent = match existing {
                    // another game's link of this whole folder (C:\sega -> its dump): replaced by
                    // a folder of the prefix, this game's links never made inside another dump
                    Some(entry) if entry.path().is_symlink() => {
                        fs::remove_file(entry.path())?;
                        fs::create_dir(entry.path())?;
                        entry.path()
                    }
                    Some(entry) => entry.path(),
                    None => {
                        fs::create_dir(parent.join(&part))?;
                        parent.join(&part)
                    }
                };
            }
            // Wine finds C:\gvr in drive_c/Gvr: an entry of another case would hide it
            for entry in fs::read_dir(&parent)?.flatten() {
                if entry.file_name().to_string_lossy().eq_ignore_ascii_case(&leaf) {
                    let link = entry.path();
                    if link.is_symlink() {
                        fs::remove_file(&link)?;
                    } else if only_links(&link) {
                        // the prefix's folder holding another game's nested links (Project
                        // DIVA's C:\Mount\Option, then crossbeats REV. SUNRiSE's whole C:\Mount):
                        // its links removed (never their targets), the folder replaced by the link
                        for inner in fs::read_dir(&link)?.flatten() {
                            fs::remove_file(inner.path())?;
                        }
                        fs::remove_dir(&link)?;
                    } else {
                        bail!("C:\\{name} exists in the prefix and is not a link: {}", link.display());
                    }
                }
            }
            std::os::unix::fs::symlink(&target, parent.join(&leaf)).with_context(|| format!("linking C:\\{name}"))?;
        }
        Ok(())
    }

    /// Links the game's own fonts (files of the dump) in the prefix's `windows/Fonts`, where Wine
    /// loads them at startup: fonts a cabinet installed in Windows (Need for Speed Underground's
    /// frontend draws its menus with them).
    pub fn link_game_fonts(&self, fonts: &[PathBuf], game_root: &Path) -> Result<()> {
        let dst = self.prefix.join("drive_c/windows/Fonts");
        for font in fonts {
            let src = game_root.join(font);
            if !src.is_file() {
                bail!("font {} missing", src.display());
            }
            if self.dry_run { continue; }
            fs::create_dir_all(&dst)?;
            let name = src.file_name().context("font without name")?;
            link(&src, &dst.join(name))?;
        }
        Ok(())
    }

    /// The game's arguments: unchanged (the `c_folders` are folders of the prefix's drive C:).
    pub fn game_args(&self, args: &[String]) -> Vec<String> {
        args.to_vec()
    }

    /// Imports registry files (`regedit /S`, the 32-bit view of the games: WOW6432Node) before
    /// the game starts: values a cabinet's installer wrote.
    pub fn import_registry(&self, files: &[PathBuf]) -> Result<()> {
        for file in files {
            if !file.is_file() {
                bail!("registry file {} missing", file.display());
            }
            eprintln!("wine: registry {}", file.display());
            if self.dry_run { continue; }
            let status = self
                .command("C:\\windows\\syswow64\\regedit.exe")
                .arg("/S")
                .arg(self.windows_path(file))
                .status()
                .with_context(|| format!("importing {}", file.display()))?;
            if !status.success() {
                bail!("regedit {} failed: {status}", file.display());
            }
        }
        Ok(())
    }

    /// `dll[,dll...]=mode` in WINEDLLOVERRIDES. Wine looks up `*<dll>` first, in the
    /// environment then in the registry, before the plain name: winetricks writes `*dsound`
    /// keys, which would win over a plain `dsound=b`. The names get the `*` too.
    pub fn override_dll(&mut self, spec: &str) {
        let (dlls, mode) = spec.split_once('=').unwrap_or((spec, ""));
        let dlls: Vec<String> = dlls.split(',').map(|d| format!("*{}", d.trim_start_matches('*'))).collect();
        self.overrides.push(format!("{}={mode}", dlls.join(",")));
    }

    /// The shared prefix holds every game's verbs and their native DLLs serve every game (as the
    /// old common prefix did: games rely on d3dx9, xact... they do not list), except the
    /// `ISOLATED_TRICKS` ones, native only for the games listing them (native dsound crashes
    /// the CRI audio games). Its `dll_overrides` still have the last word.
    pub fn builtin_unlisted_tricks(&mut self, prefix_tricks: &[String], tricks: &[String], keep: &[&str]) {
        let needed: Vec<String> = tricks.iter().flat_map(|v| trick_dlls(v)).collect();
        let mut builtin: Vec<String> = prefix_tricks
            .iter()
            .filter(|v| ISOLATED_TRICKS.contains(&v.as_str()))
            .flat_map(|v| trick_dlls(v))
            .filter(|d| !needed.contains(d) && !keep.contains(&d.as_str()))
            .collect();
        builtin.sort();
        builtin.dedup();
        if !builtin.is_empty() {
            self.override_dll(&format!("{}=b", builtin.join(",")));
        }
    }

    pub fn env(&self) -> Vec<(String, String)> {
        let mut env = self.env.clone();
        env.push(("WINEDLLOVERRIDES".into(), self.overrides.join(";")));
        env
    }

    /// Wine builtin dll directory (`i386-windows`, `x86_64-unix`...), across runner layouts.
    fn builtin_dir(&self, arch: &str) -> PathBuf {
        ["lib/wine", "lib64/wine", "lib32/wine"]
            .iter()
            .map(|l| self.runner.join(l).join(arch))
            .find(|p| p.is_dir())
            .unwrap_or_else(|| self.runner.join("lib/wine").join(arch))
    }

    /// Optional component shipped by the runner (dxvk, d7vk, vkd3d, icu...).
    fn component_dir(&self, component: &str, arch: &str) -> Option<PathBuf> {
        component_in(&self.runner, component, arch)
    }

    pub fn system32(&self) -> PathBuf {
        self.prefix.join("drive_c/windows/system32")
    }

    pub fn syswow64(&self) -> PathBuf {
        self.prefix.join("drive_c/windows/syswow64")
    }

    /// `wine <program> <args>`, with the runner environment.
    pub fn command(&self, program: impl AsRef<OsStr>) -> Command {
        let mut cmd = Command::new(self.runner.join("bin/wine"));
        cmd.arg(program).envs(self.env());
        cmd
    }

    pub fn wineserver(&self, arg: &str) -> Result<ExitStatus> {
        Ok(Command::new(self.runner.join("bin/wineserver")).arg(arg).envs(self.env()).status()?)
    }

    fn wineboot(&self) -> Result<()> {
        let status = self
            .command("wineboot")
            .arg("-u")
            // no mono/gecko install dialogs
            .env("WINEDLLOVERRIDES", "winemenubuilder.exe=;mscoree=;mshtml=")
            .status()
            .context("running wineboot")?;
        self.wineserver("-w")?;
        if !status.success() {
            bail!("wineboot failed: {status}");
        }
        // mshtml left out of wineboot also misses its registration: the HTML MIME type and the
        // .htm/.html extensions (Internet Explorer's file pages: "Could not find object for MIME
        // text/html", the Global VR shells' blank window)
        let status = self
            .command("regsvr32")
            .args(["/s", "mshtml.dll"])
            .env("WINEDLLOVERRIDES", "winemenubuilder.exe=;mscoree=")
            .status()
            .context("registering mshtml")?;
        self.wineserver("-w")?;
        if !status.success() {
            eprintln!("wine: registering mshtml failed: {status}");
        }
        Ok(())
    }

    /// Creates the prefix (unpacked from `<prefix>.tar.gz` when present), or updates it when the
    /// runner changed.
    /// When the runner last changed: the newest of its `wine.inf` and builtin PE DLLs. The prefix
    /// holds copies of those DLLs, which Wine loads: a hotfixed runner DLL (tools/runner-hotfixes,
    /// rebuilt video DLLs) only reaches the game once the prefix is updated.
    fn runner_stamp(&self) -> String {
        let mtime = |p: &Path| fs::metadata(p).and_then(|m| m.modified()).ok();
        let mut newest = mtime(&self.runner.join("share/wine/wine.inf"));
        for arch in ["i386-windows", "x86_64-windows"] {
            for entry in fs::read_dir(self.runner.join("lib/wine").join(arch)).into_iter().flatten().flatten() {
                newest = newest.max(mtime(&entry.path()));
            }
        }
        newest
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|d| d.as_secs().to_string())
            .unwrap_or_default()
    }

    pub fn prepare_prefix(&self) -> Result<()> {
        if self.dry_run {
            return Ok(());
        }
        self.unpack_prefix()?;
        let inf_stamp = self.runner_stamp();
        let stamp_file = self.prefix.join(".wal-update-timestamp");

        if !self.prefix.join("system.reg").exists() {
            eprintln!("wine: creating prefix {}", self.prefix.display());
            fs::create_dir_all(&self.prefix)?;
            self.wineboot()?;
        } else if fs::read_to_string(&stamp_file).unwrap_or_default().trim() != inf_stamp {
            eprintln!("wine: runner changed, updating prefix {}", self.prefix.display());
            // links are all recreated below
            for dir in [self.system32(), self.syswow64()] {
                for entry in fs::read_dir(&dir).into_iter().flatten().flatten() {
                    if entry.file_type().is_ok_and(|t| t.is_symlink()) {
                        let _ = fs::remove_file(entry.path());
                    }
                }
            }
            self.wineboot()?;
        }
        fs::write(&stamp_file, &inf_stamp)?;
        self.apply_settings()?;

        self.link_fonts()?;

        // GE-Proton does not link vkd3d and icu in its builtin dlls
        for component in ["vkd3d", "icu"] {
            for (arch, dir) in [("x86_64-windows", self.system32()), ("i386-windows", self.syswow64())] {
                if let Some(src) = self.component_dir(component, arch) {
                    link_all(&src, &dir, |_| true)?;
                }
            }
        }
        Ok(())
    }

    /// The runner's fonts (Proton's `share/fonts`: Arial, Courier New, Times New Roman,
    /// Microsoft YaHei, SimSun...) linked in the prefix's `windows/Fonts`, as Proton installs
    /// them: the registry names these files there (`Arial (TrueType)` = `arial.ttf`), and
    /// programs opening them by that path got nothing (Unity's built-in `Arial.ttf` texts, Top
    /// Gun's settings menu, were invisible). The prefix's own fonts are kept.
    fn link_fonts(&self) -> Result<()> {
        let src = self.runner.join("share/fonts");
        let dst = self.prefix.join("drive_c/windows/Fonts");
        let Ok(entries) = fs::read_dir(&src) else { return Ok(()) };
        fs::create_dir_all(&dst)?;
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().to_ascii_lowercase();
            let font = [".ttf", ".ttc", ".otf"].iter().any(|e| name.ends_with(e));
            let target = dst.join(entry.file_name());
            // a real font of the prefix's, or a link to another runner's: replaced only if a link
            if font && fs::symlink_metadata(&target).map_or(true, |m| m.file_type().is_symlink()) {
                link(&entry.path(), &target)?;
            }
        }
        Ok(())
    }

    /// Applies the `PREFIX_SETTINGS` not yet applied to the prefix.
    fn apply_settings(&self) -> Result<()> {
        let stamp = self.prefix.join(".wal-settings");
        let mut done = fs::read_to_string(&stamp).unwrap_or_default();
        let pending: Vec<_> = PREFIX_SETTINGS.iter().map(|a| a.join(" ")).filter(|l| !done.lines().any(|d| d == l)).collect();
        if pending.is_empty() {
            return Ok(());
        }
        for args in PREFIX_SETTINGS.iter().filter(|a| pending.contains(&a.join(" "))) {
            let status = self.command("reg").arg("add").args(*args).status().context("running wine reg")?;
            if !status.success() {
                bail!("reg add {} failed: {status}", args.join(" "));
            }
        }
        // winebus reads its options when it starts: the next wine session
        self.wineserver("-k")?;
        self.wineserver("-w")?;
        for line in pending {
            done.push_str(&line);
            done.push('\n');
        }
        fs::write(&stamp, done)?;
        Ok(())
    }

    /// A prefix built elsewhere (`<prefix>.tar.gz`, or the profile's `prefix_archive`, winetricks
    /// verbs installed), unpacked when
    /// the prefix does not exist yet. Without its runner stamp, the runner update below rewrites
    /// what points into the runner of the machine that built it (font paths, links); verbs
    /// added since are installed by `apply_tricks` (`.wal-tricks` of the archive).
    ///
    /// Versioned archives (`<prefix>.version` next to it, `tools/prefix-archive.sh`): a prefix
    /// unpacked from another version (its `.wal-prefix-version`) is replaced by the archive's,
    /// keeping the old prefix's `drive_c/users` (the games' saves) and `drive_c/wal` (run
    /// directories: files games keep next to their executable). A new archive reaches machines
    /// that have a prefix already, with no winetricks download there.
    fn unpack_prefix(&self) -> Result<()> {
        let name = self.prefix.file_name().unwrap_or_default().to_string_lossy().into_owned();
        let archive_name = self.archive.file_name().unwrap_or_default().to_string_lossy().into_owned();
        let archive = self.archive.with_file_name(format!("{archive_name}.tar.gz"));
        if !archive.is_file() {
            return Ok(());
        }
        let version = fs::read_to_string(self.archive.with_file_name(format!("{archive_name}.version")))
            .ok()
            .map(|v| v.trim().to_string())
            .filter(|v| !v.is_empty());
        let stamp = self.prefix.join(".wal-prefix-version");
        let update = self.prefix.exists();
        if update {
            let current = fs::read_to_string(&stamp).unwrap_or_default();
            match &version {
                Some(v) if current.trim() != v => {
                    eprintln!("wine: prefix archive version {v} (prefix: {}): updating the prefix, saves kept", current.trim())
                }
                _ => return Ok(()),
            }
        } else {
            eprintln!("wine: unpacking prefix {}", archive.display());
        }
        // unpacked aside then renamed: an interrupted unpack leaves no partial prefix
        let tmp = self.prefix.with_file_name(format!("{name}.unpack"));
        if tmp.exists() {
            fs::remove_dir_all(&tmp)?;
        }
        fs::create_dir_all(&tmp)?;
        // files owned by whoever runs the launcher (root on Batocera), not the archive's user;
        // the archive fed to tar here, its bytes read reported
        let mut tar = Command::new("tar")
            .arg("--no-same-owner")
            .arg("-xzf")
            .arg("-")
            .arg("-C")
            .arg(&tmp)
            .stdin(std::process::Stdio::piped())
            .spawn()
            .context("running tar")?;
        let fed = (|| -> std::io::Result<()> {
            use std::io::{Read, Write};
            let mut input = fs::File::open(&archive)?;
            let total = input.metadata()?.len().max(1) as f32;
            let mut stdin = tar.stdin.take().expect("tar stdin");
            let (mut buf, mut read, mut shown) = (vec![0u8; 1 << 20], 0u64, -1i32);
            loop {
                let n = input.read(&mut buf)?;
                if n == 0 {
                    return Ok(());
                }
                stdin.write_all(&buf[..n])?;
                read += n as u64;
                let percent = (read as f32 / total * 100.0) as i32;
                if percent != shown {
                    shown = percent;
                    self.report(Progress::Unpack(read as f32 / total));
                }
            }
        })();
        let status = tar.wait().context("running tar")?;
        if fed.is_err() || !status.success() {
            let _ = fs::remove_dir_all(&tmp);
            bail!("unpacking {} failed: {status}", archive.display());
        }
        let _ = fs::remove_file(tmp.join(".wal-update-timestamp"));
        if update {
            for dir in ["drive_c/users", "drive_c/wal"] {
                let (from, to) = (self.prefix.join(dir), tmp.join(dir));
                if from.exists() {
                    if to.exists() {
                        fs::remove_dir_all(&to)?;
                    }
                    fs::rename(&from, &to).with_context(|| format!("moving {} into the new prefix", from.display()))?;
                }
            }
            let old = self.prefix.with_file_name(format!("{name}.old"));
            if old.exists() {
                fs::remove_dir_all(&old)?;
            }
            fs::rename(&self.prefix, &old)?;
            fs::rename(&tmp, &self.prefix)?;
            fs::remove_dir_all(&old)?;
        } else {
            fs::rename(&tmp, &self.prefix)?;
        }
        if let Some(v) = &version {
            fs::write(&stamp, v)?;
        }
        Ok(())
    }

    /// Applies the winetricks verbs not yet applied to the prefix, installed by the launcher
    /// (`tricks.rs`).
    pub fn apply_tricks(&self, tricks: &[String]) -> Result<()> {
        let stamp = self.prefix.join(".wal-tricks");
        let done = fs::read_to_string(&stamp).unwrap_or_default();
        let installer = tricks::Tricks::new(self);
        let total = tricks.len();
        for (index, verb) in tricks.iter().enumerate() {
            let event = |done| Progress::Verb { index, total, verb: verb.clone(), done };
            if done.lines().any(|l| l.trim() == verb) {
                self.report(event(true));
                continue;
            }
            eprintln!("wine: applying {verb}");
            if self.dry_run {
                continue;
            }
            self.report(event(false));
            if !installer.install(verb).with_context(|| format!("installing {verb}"))? {
                bail!("unknown verb {verb} (wine/tricks.rs installs the verbs)");
            }
            for args in TRICK_SETTINGS.iter().filter(|(v, _)| v == verb).flat_map(|(_, s)| s.iter()) {
                let status = self.command("reg").arg("add").args(*args).status().context("running wine reg")?;
                if !status.success() {
                    bail!("{verb}: reg add {} failed: {status}", args.join(" "));
                }
            }
            self.wineserver("-w")?;
            self.mark_trick(&stamp, verb)?;
            self.report(event(true));
        }
        Ok(())
    }

    fn report(&self, progress: Progress) {
        if let Some(tx) = &self.progress {
            let _ = tx.send(progress);
        }
    }

    /// Records `verb` as applied (`.wal-tricks`).
    fn mark_trick(&self, stamp: &Path, verb: &str) -> Result<()> {
        let mut list = fs::read_to_string(stamp).unwrap_or_default();
        list.push_str(verb);
        list.push('\n');
        fs::write(stamp, list)?;
        Ok(())
    }

    /// d3d8..11/dxgi: the runner's DXVK (or `dxvk_from`'s), or wine's builtin wined3d.
    /// `game_first`: DLLs the game directory provides (ReShade...), loaded before wine's
    /// builtin ones in wined3d mode (DXVK is native already: the game directory comes first).
    pub fn setup_d3d(&mut self, dxvk: bool, game_first: &[String]) -> Result<()> {
        let dry = self.dry_run;
        let dxvk_dir_of = |arch| {
            self.component_dir("dxvk", arch).or_else(|| self.dxvk_runner.as_ref().and_then(|r| component_in(r, "dxvk", arch)))
        };
        let dxvk_dirs = (dxvk_dir_of("x86_64-windows"), dxvk_dir_of("i386-windows"));
        let use_dxvk = dxvk && dxvk_dirs.0.is_some();
        for (arch, dir, dxvk_dir) in
            [("x86_64-windows", self.system32(), dxvk_dirs.0), ("i386-windows", self.syswow64(), dxvk_dirs.1)]
        {
            let src = if use_dxvk { dxvk_dir.unwrap_or_else(|| self.builtin_dir(arch)) } else { self.builtin_dir(arch) };
            if !dry {
                link_all(&src, &dir, |name| D3D_DLLS.iter().any(|d| name.eq_ignore_ascii_case(&format!("{d}.dll"))))?;
            }
        }
        if use_dxvk {
            self.override_dll(&format!("{}=n", D3D_DLLS.join(",")));
            // Direct3D 12 (Mobile Suit Gundam Extreme Vs. 2): the runner's vkd3d-proton, as Proton
            // installs it (wine's own d3d12, on upstream vkd3d, creates no device for it)
            let mut vkd3d = false;
            for (arch, dir) in [("x86_64-windows", self.system32()), ("i386-windows", self.syswow64())] {
                if let Some(src) = self.component_dir("vkd3d-proton", arch) {
                    vkd3d = true;
                    if !dry {
                        link_all(&src, &dir, |name| name.eq_ignore_ascii_case("d3d12.dll") || name.eq_ignore_ascii_case("d3d12core.dll"))?;
                    }
                }
            }
            if vkd3d {
                self.override_dll("d3d12,d3d12core=n");
            }
        } else {
            let first = |d: &&str| game_first.iter().any(|f| f.eq_ignore_ascii_case(&format!("{d}.dll")));
            let (native, builtin): (Vec<&str>, Vec<&str>) = D3D_DLLS.iter().copied().partition(|d| first(&d));
            if !native.is_empty() {
                self.override_dll(&format!("{}=n,b", native.join(",")));
            }
            self.override_dll(&format!("{}=b", builtin.join(",")));
            // a prefix's vkd3d-proton links of a DXVK game: wine's own d3d12 here
            self.override_dll("d3d12,d3d12core=b");
        }
        Ok(())
    }

    /// DirectDraw backend.
    pub fn setup_ddraw(&mut self, graphics: Graphics) -> Result<()> {
        let wow = self.syswow64();
        let builtin = self.builtin_dir("i386-windows").join("ddraw.dll");
        let link = |src: &Path, dst: &Path| if self.dry_run { Ok(()) } else { link(src, dst) };
        if !self.dry_run {
            let _ = fs::remove_file(wow.join("ddraw_.dll"));
        }
        match graphics {
            Graphics::D7vk => {
                let d7vk = self.component_dir("d7vk", "i386-windows").context("this runner has no d7vk")?;
                link(&d7vk.join("ddraw.dll"), &wow.join("ddraw.dll"))?;
                // d7vk hands what it does not implement to wine's ddraw
                link(&builtin, &wow.join("ddraw_.dll"))?;
                self.override_dll("ddraw=n,b");
            }
            Graphics::Wine => {
                link(&builtin, &wow.join("ddraw.dll"))?;
                self.override_dll("ddraw,d3dimm=b");
            }
            Graphics::Dgvoodoo => {
                link(&builtin, &wow.join("ddraw.dll"))?;
                // the game directory's dgVoodoo DDraw.dll/D3DImm.dll
                self.override_dll("ddraw,d3dimm=n,b");
            }
        }
        Ok(())
    }

    /// Unix path of a Windows path (`C:\...`, `Z:\...`, or any drive of the prefix
    /// `dosdevices`). Components are matched case insensitively, like Windows does.
    pub fn unix_path(&self, win: &str) -> Result<PathBuf> {
        let b = win.as_bytes();
        if b.len() < 2 || b[1] != b':' || !b[0].is_ascii_alphabetic() {
            bail!("'{win}' is not an absolute Windows path (C:\\... or Z:\\...)");
        }
        let letter = (b[0] as char).to_ascii_lowercase();
        let mut path = match self.prefix.join("dosdevices").join(format!("{letter}:")).canonicalize() {
            Ok(p) => p,
            Err(_) if letter == 'c' => self.prefix.join("drive_c"),
            Err(_) if letter == 'z' => PathBuf::from("/"),
            Err(_) => bail!("drive {letter}: is not configured in {}/dosdevices", self.prefix.display()),
        };
        for part in win[2..].split(['\\', '/']).filter(|p| !p.is_empty()) {
            let exact = path.join(part);
            path = if exact.exists() {
                exact
            } else {
                fs::read_dir(&path)
                    .into_iter()
                    .flatten()
                    .flatten()
                    .find(|e| e.file_name().to_string_lossy().eq_ignore_ascii_case(part))
                    .map(|e| e.path())
                    .unwrap_or(exact)
            };
        }
        Ok(path)
    }

    /// Windows path of a unix path, for the game process.
    pub fn windows_path(&self, path: &Path) -> String {
        let drive_c = self.prefix.join("drive_c");
        let (drive, rest) = match path.strip_prefix(&drive_c) {
            Ok(rel) => ("C:\\", rel.to_path_buf()),
            Err(_) => ("Z:\\", path.strip_prefix("/").unwrap_or(path).to_path_buf()),
        };
        format!("{drive}{}", rest.display().to_string().replace('/', "\\"))
    }
}

fn link(src: &Path, dst: &Path) -> Result<()> {
    if fs::symlink_metadata(dst).is_ok() {
        fs::remove_file(dst).with_context(|| format!("removing {}", dst.display()))?;
    }
    std::os::unix::fs::symlink(src, dst).with_context(|| format!("linking {}", dst.display()))
}

fn link_all(src_dir: &Path, dst_dir: &Path, filter: impl Fn(&str) -> bool) -> Result<()> {
    fs::create_dir_all(dst_dir)?;
    for entry in fs::read_dir(src_dir)?.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.to_ascii_lowercase().ends_with(".dll") && filter(&name) {
            link(&entry.path(), &dst_dir.join(&name))?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cabinet_drives_preserve_separate_saves_across_launches() {
        let root = std::env::temp_dir().join(format!("wal-cabinet-drives-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let prefix = root.join("prefix");
        let game = root.join("game");
        fs::create_dir_all(prefix.join("dosdevices")).unwrap();
        let wine = Wine { runner: PathBuf::new(), dxvk_runner: None, prefix: prefix.clone(), archive: prefix, dry_run: false, env: vec![], overrides: vec![], progress: None };
        let drives = [("f".into(), PathBuf::from("F")), ("g".into(), PathBuf::from("G"))].into();
        wine.map_game_drives(&drives, &game).unwrap();
        for (letter, data) in [("f", "primary settings"), ("g", "backup settings")] {
            let save = wine.unix_path(&format!("{letter}:\\TestMode\\testmode.bin")).unwrap();
            fs::create_dir_all(save.parent().unwrap()).unwrap();
            fs::write(save, data).unwrap();
        }
        wine.map_game_drives(&drives, &game).unwrap();
        assert_eq!(fs::read_to_string(game.join("F/TestMode/testmode.bin")).unwrap(), "primary settings");
        assert_eq!(fs::read_to_string(game.join("G/TestMode/testmode.bin")).unwrap(), "backup settings");
        for letter in ["c", "z", "bad"] {
            assert!(wine.map_game_drives(&[(letter.into(), PathBuf::from("F"))].into(), &game).is_err());
        }
        assert!(wine.map_game_drives(&[("f".into(), PathBuf::from("../outside"))].into(), &game).is_err());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn c_folders_share_a_parent_with_other_games() {
        let root = std::env::temp_dir().join(format!("wal-c-folders-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let prefix = root.join("prefix");
        let drive_c = prefix.join("drive_c");
        let (pvz, mib) = (root.join("pvz"), root.join("mib"));
        for dir in ["Shell", "ShellData", "pvz", "backup", "Launcher"] {
            fs::create_dir_all(pvz.join(dir)).unwrap();
        }
        fs::create_dir_all(mib.join("ShellData")).unwrap();
        fs::create_dir_all(&drive_c).unwrap();
        // the box's prefix: an older PvZ profile's C:\sega -> its whole dump
        std::os::unix::fs::symlink(&pvz, drive_c.join("sega")).unwrap();
        let wine = Wine { runner: PathBuf::new(), dxvk_runner: None, prefix: prefix.clone(), archive: prefix, dry_run: false, env: vec![], overrides: vec![], progress: None };
        // Men In Black: the link replaced by a folder, PvZ's dump left alone
        wine.map_c_folders(&[("Sega/ShellData".into(), PathBuf::from("ShellData"))].into(), &mib, &mib).unwrap();
        assert!(!drive_c.join("sega").is_symlink() && drive_c.join("sega").is_dir());
        assert_eq!(fs::read_link(drive_c.join("sega/ShellData")).unwrap(), mib.join("ShellData"));
        assert!(pvz.join("ShellData").is_dir() && !pvz.join("ShellData").is_symlink());
        // the game writes its own folder in C:\Sega
        fs::create_dir(drive_c.join("sega/GameData")).unwrap();
        // PvZ: its folders linked beside Men In Black's
        let pvz_folders = ["Launcher", "Shell", "ShellData", "backup", "pvz"]
            .map(|d| (format!("Sega/{d}"), PathBuf::from(d))).into();
        wine.map_c_folders(&pvz_folders, &pvz, &pvz).unwrap();
        for d in ["Launcher", "Shell", "ShellData", "backup", "pvz"] {
            assert_eq!(fs::read_link(drive_c.join("sega").join(d)).unwrap(), pvz.join(d));
        }
        assert!(drive_c.join("sega/GameData").is_dir());
        // and back to Men In Black
        wine.map_c_folders(&[("Sega/ShellData".into(), PathBuf::from("ShellData"))].into(), &mib, &mib).unwrap();
        assert_eq!(fs::read_link(drive_c.join("sega/ShellData")).unwrap(), mib.join("ShellData"));
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn whole_c_folder_over_another_games_nested_one() {
        let root = std::env::temp_dir().join(format!("wal-c-nested-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let prefix = root.join("prefix");
        let drive_c = prefix.join("drive_c");
        let (diva, xb) = (root.join("diva"), root.join("xb"));
        fs::create_dir_all(diva.join("Option")).unwrap();
        fs::create_dir_all(xb.join("Mount/Option")).unwrap();
        fs::create_dir_all(&drive_c).unwrap();
        let wine = Wine { runner: PathBuf::new(), dxvk_runner: None, prefix: prefix.clone(), archive: prefix, dry_run: false, env: vec![], overrides: vec![], progress: None };
        // Project DIVA: C:\Mount\Option, a folder of the prefix with its link
        wine.map_c_folders(&[("Mount/Option".into(), PathBuf::from("Option"))].into(), &diva, &diva).unwrap();
        assert_eq!(fs::read_link(drive_c.join("Mount/Option")).unwrap(), diva.join("Option"));
        // crossbeats REV. SUNRiSE: the whole C:\Mount linked, DIVA's folder untouched
        wine.map_c_folders(&[("Mount".into(), PathBuf::from("Mount"))].into(), &xb, &xb).unwrap();
        assert_eq!(fs::read_link(drive_c.join("Mount")).unwrap(), xb.join("Mount"));
        assert!(diva.join("Option").is_dir());
        // a folder with real files is never removed
        fs::remove_file(drive_c.join("Mount")).unwrap();
        fs::create_dir(drive_c.join("Mount")).unwrap();
        fs::write(drive_c.join("Mount/save.dat"), b"x").unwrap();
        assert!(wine.map_c_folders(&[("Mount".into(), PathBuf::from("Mount"))].into(), &xb, &xb).is_err());
        assert!(drive_c.join("Mount/save.dat").is_file());
        fs::remove_dir_all(root).unwrap();
    }
}
