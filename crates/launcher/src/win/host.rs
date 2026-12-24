//! The game's host on Windows: the role of `wine.rs` (runner, prefix, launch) on a real Windows
//! 10/11 x64, under the same name so the launch code is shared.
//!
//! No prefix: `prefix` is only the folder of the run directories (`<prefix>/drive_c/wal/...`,
//! as on Linux). What Wine's prefix did is done here or by the payload:
//! * cabinet drives (`drives`, `run_drives`): the payload's redirect (`WAL_DRIVES`) alone;
//! * folders of drive C: (`c_folders`): the payload's folder redirect (`WAL_DIRS`), to the run
//!   directory;
//! * DXVK, vkd3d-proton and d7vk: their PE DLLs (the runner's, as on Linux) installed in the run
//!   directory next to the executable, where Windows loads them before its own;
//! * game fonts: added to the session (`AddFontResourceW`) while the game runs;
//! * registry files: `reg import` (32-bit view);
//! * winetricks verbs: listed, the runtimes are the PC's own (not installed by the launcher).
//!
//! The game's processes run in a job object: stopping the game ends all of them (as
//! `wineserver -k`), and they end with the launcher.

use std::ffi::OsStr;
use std::fs;
use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus};

use anyhow::{Context, Result, bail};
use windows_sys::Win32::Graphics::Gdi::{AddFontResourceW, RemoveFontResourceW};

use crate::config::{Graphics, Profile};

#[allow(dead_code)]
#[path = "../wine/cabinet.rs"]
mod cabinet;
#[allow(dead_code)]
#[path = "../wine/downloads.rs"]
mod downloads;
#[path = "../wine/nsis.rs"]
mod nsis;
#[path = "dotnet11.rs"]
mod dotnet11;
#[path = "runtimes.rs"]
pub mod runtimes;

const D3D_DLLS: [&str; 5] = ["d3d8", "d3d9", "d3d10core", "d3d11", "dxgi"];

pub struct Wine {
    /// The runner folder, for its PE components (dxvk, vkd3d-proton, d7vk) and `{runner}` files.
    pub runner: PathBuf,
    dxvk_runner: Option<PathBuf>,
    /// Folder of the run directories.
    pub prefix: PathBuf,
    pub dry_run: bool,
    env: Vec<(String, String)>,
    /// `setup_d3d`: DXVK wanted, the DLLs the game folder provides itself (ReShade).
    dxvk: bool,
    /// `windows_dxvk`: DXVK from the runtimes folder when no runner has it.
    windows_dxvk: bool,
    game_first: Vec<String>,
    graphics: Graphics,
    /// The game's processes.
    job: crate::process::Job,
    /// Fonts added to the session, removed at the end.
    fonts: std::cell::RefCell<Vec<Vec<u16>>>,
    /// The loader's runtime DLLs and the profile's verbs (`apply_tricks`).
    runtimes: runtimes::Runtimes,
    tricks: std::cell::RefCell<Vec<String>>,
    /// The executable's imported DLLs ([`Self::scan_imports`]).
    exe_imports: std::cell::RefCell<Vec<String>>,
    /// The executable's embedded manifest (its side-by-side dependencies).
    exe_manifest: std::cell::RefCell<String>,
    /// The `c_folders` (`BH2000_Shell`) and their run directory folders, for registry values
    /// ([`Self::import_registry`]).
    c_folders: std::cell::RefCell<Vec<(String, String)>>,
}

/// `CREATE_NO_WINDOW`: a console program started without a console window.
pub const CREATE_NO_WINDOW: u32 = 0x0800_0000;

fn rundir_imports(path: &Path) -> Vec<String> {
    crate::rundir::pe_imports(path)
}

/// `dir` first in `path` (`;`-separated), once.
fn program_path_value(dir: &str, path: &str) -> String {
    let rest: Vec<&str> = path.split(';').filter(|p| !p.is_empty() && !p.eq_ignore_ascii_case(dir)).collect();
    if rest.is_empty() { dir.to_string() } else { format!("{dir};{}", rest.join(";")) }
}

#[cfg(test)]
mod program_path_tests {
    use super::program_path_value;

    #[test]
    fn own_runtimes_first_once() {
        assert_eq!(program_path_value("C:\\l\\runtimes\\x64", "C:\\l\\runtimes\\x86;C:\\Windows"), "C:\\l\\runtimes\\x64;C:\\l\\runtimes\\x86;C:\\Windows");
        assert_eq!(program_path_value("C:\\l\\runtimes\\x86", "C:\\l\\runtimes\\x86;C:\\Windows"), "C:\\l\\runtimes\\x86;C:\\Windows");
        assert_eq!(program_path_value("C:\\r", ""), "C:\\r");
    }
}

fn wide(s: &OsStr) -> Vec<u16> {
    s.encode_wide().chain([0]).collect()
}

/// An optional component of a runner (`lib/wine/<component>/<arch>`), across runner layouts.
fn component_in(root: &Path, component: &str, arch: &str) -> Option<PathBuf> {
    ["lib/wine", "lib64/wine", "lib32/wine"].iter().map(|l| root.join(l).join(component).join(arch)).find(|p| p.is_dir())
}

/// The file of `dir` named `name` whatever its case.
fn file_in(dir: &Path, name: &str) -> Option<PathBuf> {
    fs::read_dir(dir).ok()?.flatten().find(|e| e.file_name().to_string_lossy().eq_ignore_ascii_case(name)).map(|e| e.path())
}

impl Wine {
    pub fn new(config: &Profile, dry_run: bool) -> Result<Wine> {
        let runner = config.path(&config.runners_dir).join(&config.runner);
        let dxvk_runner = (!config.dxvk_from.is_empty()).then(|| config.path(&config.runners_dir).join(&config.dxvk_from));
        let prefix = config.path(&config.prefix);
        let job = crate::process::Job::new().context("creating the game's job object")?;
        let mut host = Wine {
            runner,
            dxvk_runner,
            prefix,
            dry_run,
            env: Vec::new(),
            dxvk: false,
            windows_dxvk: false,
            game_first: Vec::new(),
            graphics: Graphics::Wine,
            job,
            fonts: Default::default(),
            runtimes: runtimes::Runtimes::new(config.path(Path::new("runtimes"))),
            tricks: Default::default(),
            exe_imports: Default::default(),
            exe_manifest: Default::default(),
            c_folders: Default::default(),
        };
        host.set_env("DXVK_LOG_LEVEL", "none");
        host.set_env("VKD3D_DEBUG", "none");
        // The screen: the desktop keeps its mode (gamescope's role on Linux). Fullscreen devices
        // made windowed at their own size, their window a borderless popup over the screen,
        // Direct3D scaling the picture (aspect kept unless WAL_KEEP_ASPECT_RATIO=0 for a wide
        // game); mode changes not done; no cursor over the game. A profile's own values win
        // (`WAL_WINDOW_SIZE: none` turns the window sizing off).
        // A split screen instance (`WAL_SPLIT_SHM`): its pictures composed by the launcher, its
        // windows off the screen, as on Linux (none of this).
        if !config.env.contains_key("WAL_SPLIT_SHM") {
            host.set_env("WAL_D3D_BORDERLESS", "1");
            host.set_env("WAL_NO_MODE_CHANGE", "1");
            host.set_env("WAL_WINDOW_POPUP", "1");
            host.set_env("WAL_HIDE_CURSOR", "1");
            // OpenGL games drawing at their mode's size in the screen-sized window: scaled up
            host.set_env("WAL_GL_SCALE", "auto");
            // a game desktop of its own (portrait games) sizes the windows itself
            if !config.env.contains_key("WAL_DESKTOP_SIZE") {
                host.set_env("WAL_WINDOW_SIZE", "screen");
            }
        }
        for (k, v) in &config.env {
            host.set_env(k, v);
        }
        Ok(host)
    }

    pub fn set_env(&mut self, key: &str, value: &str) {
        self.env.retain(|(k, _)| k != key);
        self.env.push((key.into(), value.into()));
    }

    /// The game's environment. A profile's `WINEPATH` (Wine's DLL search folders, `C:\\wal\\...`
    /// and `c_folders` paths) is for Wine only: its folders, as their Windows paths, start the
    /// game's `PATH` (Need for Speed Carbon's `AMPlayer.exe` delay-loads `GvrParseXml.dll` from
    /// the game root: not found, 0xc06d007e in a window callback, the frontend gone).
    pub fn env(&self) -> Vec<(String, String)> {
        let folders = self.c_folders.borrow();
        // a value naming a file of the Wine run directory or of a `c_folders` folder
        // (`GVRSQLITE_DB: C:\wal\globalvr\need-for-speed-carbon\CarbonPlus\carbon.db`, the data
        // engine's database: not found, the frontend on "Please Wait..."): its Windows path
        let mut env: Vec<(String, String)> = self
            .env
            .iter()
            .map(|(k, v)| (k.clone(), if k == "WINEPATH" || k == "PATH" { v.clone() } else { c_folder_arg(v, &folders) }))
            .collect();
        drop(folders);
        if let Some(winepath) = env.iter().find(|(k, _)| k == "WINEPATH").map(|(_, v)| v.clone()) {
            let path = env.iter().find(|(k, _)| k == "PATH").map(|(_, v)| v.clone()).unwrap_or_else(|| std::env::var("PATH").unwrap_or_default());
            let path = path_with_winepath(&winepath, &path, &self.c_folders.borrow());
            env.retain(|(k, _)| k != "PATH");
            env.push(("PATH".into(), path));
        }
        env
    }

    /// Cabinet drives: their dump folders made (the payload redirects the letters, `WAL_DRIVES`).
    pub fn map_game_drives(&self, drives: &std::collections::BTreeMap<String, PathBuf>, game_root: &Path) -> Result<()> {
        for (letter, directory) in drives {
            let letter = letter.trim_end_matches(':').to_ascii_lowercase();
            if letter.len() != 1 || !letter.as_bytes()[0].is_ascii_alphabetic() || matches!(letter.as_str(), "c" | "z") {
                bail!("invalid cabinet drive {letter:?}: use a letter other than C or Z");
            }
            if directory.as_os_str().is_empty() || directory.is_absolute() || directory.components().any(|c| !matches!(c, std::path::Component::Normal(_))) {
                bail!("drive {letter}: directory must be relative to the dump root: {}", directory.display());
            }
            let target = game_root.join(directory);
            eprintln!("host: drive {letter}: -> {}", target.display());
            if !self.dry_run {
                fs::create_dir_all(&target).with_context(|| format!("creating drive {letter}: directory {}", target.display()))?;
            }
        }
        Ok(())
    }

    /// Drives of run directory folders: made (the payload redirects them, `WAL_DRIVES`).
    pub fn map_run_drives(&self, drives: &std::collections::BTreeMap<String, PathBuf>, run_dir: &Path) -> Result<()> {
        for (letter, directory) in drives {
            let letter = letter.trim_end_matches(':').to_ascii_lowercase();
            if letter.len() != 1 || !letter.as_bytes()[0].is_ascii_alphabetic() || matches!(letter.as_str(), "c" | "z") {
                bail!("invalid run drive {letter:?}: use a letter other than C or Z");
            }
            let whole = directory.as_os_str() == ".";
            if !whole && (directory.as_os_str().is_empty() || directory.components().any(|c| !matches!(c, std::path::Component::Normal(_)))) {
                bail!("drive {letter}: directory must be relative to the run directory: {}", directory.display());
            }
            let target = if whole { run_dir.to_path_buf() } else { run_dir.join(directory) };
            eprintln!("host: drive {letter}: -> {}", target.display());
            if !self.dry_run {
                fs::create_dir_all(&target).with_context(|| format!("creating drive {letter}: directory {}", target.display()))?;
            }
        }
        Ok(())
    }

    /// `WAL_DRIVES`: the cabinet drives' folders.
    pub fn drive_redirects(
        &self,
        drives: &std::collections::BTreeMap<String, PathBuf>,
        game_root: &Path,
        run_drives: &std::collections::BTreeMap<String, PathBuf>,
        run_dir: &Path,
    ) -> String {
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

    /// Folders of drive C: (`C:\Gvr`): their run directory folders made (a folder the dump does
    /// not have yet is made in the dump and linked, as on Linux); the payload redirects them
    /// ([`Self::dir_redirects`]).
    pub fn map_c_folders(&self, folders: &std::collections::BTreeMap<String, PathBuf>, run_dir: &Path, game_root: &Path) -> Result<()> {
        for (name, directory) in folders {
            let plain = |p: &Path| !p.as_os_str().is_empty() && p.components().all(|c| matches!(c, std::path::Component::Normal(_)));
            if !plain(Path::new(name)) {
                bail!("invalid C: folder {name:?}: a folder path of C:\\");
            }
            if !plain(directory) && directory != Path::new(".") {
                bail!("C:\\{name}: directory must be relative to the dump root: {}", directory.display());
            }
            let target = run_dir.join(directory);
            eprintln!("host: C:\\{name} -> {}", target.display());
            if self.dry_run {
                continue;
            }
            if !target.exists() && directory != Path::new(".") {
                let dump = game_root.join(directory);
                fs::create_dir_all(&dump).with_context(|| format!("creating C:\\{name} directory {}", dump.display()))?;
                // (a game run in its mounted image: the folder made is the target itself)
                if !target.exists() && !crate::fsutil::is_link(&target) {
                    if let Some(parent) = target.parent() {
                        fs::create_dir_all(parent)?;
                    }
                    crate::fsutil::link(&dump, &target)?;
                }
            }
            // the real path (a mounted image's \\mount\z\...: Internet Explorer opens no page of
            // the image's drive letter, Global VR frontends)
            let real = target.canonicalize().map(|t| self.windows_path(&t)).unwrap_or_else(|_| target.display().to_string());
            self.c_folders.borrow_mut().push((name.replace('/', "\\"), real.trim_end_matches('\\').to_string()));
        }
        Ok(())
    }

    /// The Linux run directory's path (`C:\wal\<system>\<game>`, what the profiles' registry
    /// files name: Sega Rally 2's MUSASHI COM servers) given as the real run directory in the
    /// registry values imported ([`Self::import_registry`]).
    pub fn alias_linux_run_dir(&self, id: &str, run_dir: &Path) {
        let real = run_dir.canonicalize().map(|t| self.windows_path(&t)).unwrap_or_else(|_| run_dir.display().to_string());
        self.c_folders.borrow_mut().push((linux_run_dir_name(id), real.trim_end_matches('\\').to_string()));
    }

    /// `WAL_DIRS`: the folders of drive C: and their run directory folders.
    pub fn dir_redirects(&self, folders: &std::collections::BTreeMap<String, PathBuf>, run_dir: &Path) -> String {
        folders
            .iter()
            .map(|(name, directory)| {
                let target = run_dir.join(directory);
                let target = target.canonicalize().unwrap_or(target);
                format!("C:\\{}={}", name.replace('/', "\\"), self.windows_path(&target))
            })
            .collect::<Vec<_>>()
            .join("|")
    }

    /// The game's fonts, added to the session until the launcher ends.
    pub fn link_game_fonts(&self, fonts: &[PathBuf], game_root: &Path) -> Result<()> {
        for font in fonts {
            let src = game_root.join(font);
            if !src.is_file() {
                bail!("font {} missing", src.display());
            }
            if self.dry_run {
                continue;
            }
            let name = wide(src.as_os_str());
            if unsafe { AddFontResourceW(name.as_ptr()) } == 0 {
                eprintln!("host: font {} not added", src.display());
            } else {
                self.fonts.borrow_mut().push(name);
            }
        }
        Ok(())
    }

    /// Registry files: their HKEY_LOCAL_MACHINE keys imported in the payload's registry redirect
    /// (`HKCU\Software\WindowsArcadeLoader\HKLM`, no administrator needed, the PC's own HKLM
    /// untouched); with `WAL_REGISTRY_REDIRECT=0`, in HKLM's 32-bit view (an administrator).
    pub fn import_registry(&self, files: &[PathBuf]) -> Result<()> {
        let redirect = !self.env.iter().any(|(k, v)| k == "WAL_REGISTRY_REDIRECT" && v.trim() == "0");
        for file in files {
            if !file.is_file() {
                bail!("registry file {} missing", file.display());
            }
            eprintln!("host: registry {}", file.display());
            if self.dry_run {
                continue;
            }
            let mut cmd = Command::new("reg");
            std::os::windows::process::CommandExt::creation_flags(&mut cmd, CREATE_NO_WINDOW);
            let tmp = std::env::temp_dir().join(format!("wal-{}.reg", std::process::id()));
            if redirect {
                let data = fs::read(file).with_context(|| format!("reading {}", file.display()))?;
                let data = redirect_reg_folders(&data, &self.c_folders.borrow());
                fs::write(&tmp, redirect_reg(&data)).with_context(|| format!("writing {}", tmp.display()))?;
                cmd.arg("import").arg(&tmp);
                // COM classes in the 32-bit view too (a 32-bit game reads HKCU's classes there)
                if has_user_classes(&redirect_reg(&data)) {
                    let mut cmd32 = Command::new("reg");
                    std::os::windows::process::CommandExt::creation_flags(&mut cmd32, CREATE_NO_WINDOW);
                    let _ = cmd32.arg("import").arg(&tmp).arg("/reg:32").status();
                }
            } else {
                cmd.arg("import").arg(file).arg("/reg:32");
            }
            let status = cmd.status().with_context(|| format!("importing {}", file.display()));
            let _ = fs::remove_file(&tmp);
            let status = status?;
            if !status.success() {
                eprintln!("host: WARNING: reg import {} failed ({status})", file.display());
            }
        }
        Ok(())
    }

    /// Wine DLL overrides: nothing on Windows (DLLs of the run directory come first already).
    pub fn override_dll(&mut self, _spec: &str) {}

    pub fn builtin_unlisted_tricks(&mut self, _prefix_tricks: &[String], _tricks: &[String], _keep: &[&str]) {}

    /// The game's arguments with paths in the `c_folders` (`c:\\TW2002_Shell\\Shell\\...html`, the
    /// Global VR frontends' first page) given as their run directory folders: the payload's
    /// folder redirect never sees a program's arguments (Internet Explorer: "Can't reach this
    /// page").
    pub fn game_args(&self, args: &[String]) -> Vec<String> {
        let folders = self.c_folders.borrow();
        args.iter().map(|a| c_folder_arg(a, &folders)).collect()
    }

    /// `<program> <args>`, with the game's environment.
    pub fn command(&self, program: impl AsRef<OsStr>) -> Command {
        let mut cmd = Command::new(program);
        cmd.envs(self.env());
        // a console program (wal-loader) opens no console window: the launcher has none to share
        std::os::windows::process::CommandExt::creation_flags(&mut cmd, CREATE_NO_WINDOW);
        cmd
    }

    /// A process of the game (started by [`Self::command`]): in the game's job.
    pub fn adopt(&self, child: &Child) {
        if !self.job.adopt(child) {
            eprintln!("host: process {} not in the game's job: {}", child.id(), std::io::Error::last_os_error());
        }
    }

    /// `-k` (wineserver's kill): every process of the game ended. Other arguments: nothing.
    pub fn wineserver(&self, arg: &str) -> Result<ExitStatus> {
        if arg == "-k" {
            self.job.terminate();
        }
        let mut cmd = Command::new("cmd");
        std::os::windows::process::CommandExt::creation_flags(cmd.args(["/c", "exit", "0"]), CREATE_NO_WINDOW);
        Ok(cmd.status()?)
    }

    /// No Wine prefix on Windows: only the folder of the run directories made.
    pub fn prepare_prefix(&self) -> Result<()> {
        if !self.dry_run {
            fs::create_dir_all(&self.prefix).with_context(|| format!("creating {}", self.prefix.display()))?;
        }
        Ok(())
    }

    /// The runtimes the game's executable and the DLLs beside it import (`runtimes::verbs_for_imports`):
    /// Wine has them built in, a profile lists none of them.
    pub fn scan_imports(&self, exe: &Path) {
        let mut dlls = rundir_imports(exe);
        *self.exe_imports.borrow_mut() = dlls.clone();
        *self.exe_manifest.borrow_mut() = runtimes::embedded_manifest(exe);
        if let Some(dir) = exe.parent()
            && let Ok(entries) = fs::read_dir(dir)
        {
            for entry in entries.flatten().take(500) {
                let path = entry.path();
                if path.extension().is_some_and(|e| e.eq_ignore_ascii_case("dll")) {
                    dlls.extend(rundir_imports(&path));
                    // the DLL's own manifest too: its side-by-side runtimes (Crazy Speed
                    // Arcade's AGFTP.dll, loaded later: Microsoft.VC80.MFC; "cann't load
                    // AGFTP.dll", its loading screen never left)
                    let manifest = runtimes::embedded_manifest(&path);
                    if manifest.contains("<dependentAssembly") {
                        let mut all = self.exe_manifest.borrow_mut();
                        all.push('\n');
                        all.push_str(&manifest);
                    }
                }
            }
        }
        let verbs = runtimes::verbs_for_imports(&dlls);
        let mut tricks = self.tricks.borrow_mut();
        let new: Vec<String> = verbs.into_iter().filter(|v| !tricks.contains(v)).collect();
        if !new.is_empty() {
            eprintln!("runtimes: imported by the game: {}", new.join(" "));
            tricks.extend(new);
        }
    }

    /// A background program's `PATH`: the runtimes it imports itself, for its own architecture
    /// (`pe64`), before the game's `PATH`. Kemono Friends 3's 64-bit amdaemon of a 32-bit game
    /// imports the 64-bit `msvcr110.dll`, which the game's dump does not ship and Windows lacks:
    /// it never started (Wine has it built in). None: nothing of the loader's for it.
    pub fn program_path(&self, exe: &Path, pe64: bool) -> Option<String> {
        if self.dry_run {
            return None;
        }
        let verbs = runtimes::verbs_for_imports(&rundir_imports(exe));
        let dir = match self.runtimes.prepare(&verbs, pe64) {
            Ok(Some(dir)) => dir,
            Ok(None) => return None,
            Err(e) => {
                eprintln!("runtimes: not prepared for {}: {e:#}", exe.display());
                return None;
            }
        };
        let game_path = self.env.iter().find(|(k, _)| k == "PATH").map(|(_, v)| v.clone()).unwrap_or_else(|| std::env::var("PATH").unwrap_or_default());
        Some(program_path_value(&dir.display().to_string(), &game_path))
    }

    /// Winetricks verbs: the runtimes the game needs, their DLLs in the loader's `runtimes`
    /// folder once the game's architecture is known ([`Self::local_dlls`]).
    pub fn apply_tricks(&self, tricks: &[String]) -> Result<()> {
        self.tricks.borrow_mut().extend(tricks.iter().cloned());
        Ok(())
    }

    /// D3D8..11: DXVK's DLLs in the run directory when wanted and the runner has them, else
    /// Windows' own Direct3D.
    pub fn setup_d3d(&mut self, dxvk: bool, game_first: &[String]) -> Result<()> {
        self.dxvk = dxvk;
        self.game_first = game_first.to_vec();
        Ok(())
    }

    /// The profile's `windows_dxvk`: DXVK even when no runner holds it (its release in the
    /// runtimes folder), for games Windows' own Direct3D draws wrong.
    pub fn set_windows_dxvk(&mut self, on: bool) {
        self.windows_dxvk = on;
    }

    pub fn setup_ddraw(&mut self, graphics: Graphics) -> Result<()> {
        self.graphics = graphics;
        Ok(())
    }

    /// The loader's .NET Framework 1.1 for the game (`dotnet11.rs`): its install root for the
    /// .NET shim, its keys in the payload's registry redirect.
    fn use_dotnet11(&mut self) {
        let Some(root) = self.runtimes.dotnet11() else {
            eprintln!("host: .NET Framework 1.1 not in the runtimes folder: the game runs on .NET 4");
            return;
        };
        self.set_env("COMPLUS_InstallRoot", &root.display().to_string());
        if let Err(e) = dotnet11::register(&root) {
            eprintln!("host: .NET Framework 1.1 keys not written: {e:#}");
        }
        eprintln!("host: .NET Framework 1.1 from {}", root.display());
    }

    /// The graphics DLLs installed next to the executable (`pe64`: a 64-bit game): (source,
    /// name).
    pub fn local_dlls(&mut self, pe64: bool) -> Vec<(PathBuf, &'static str)> {
        // a program the game starts from the mounted image (Top Gun's BackgroundWin.exe) opened
        // without the "Open File - Security Warning" of files from a network place
        let (key, value) = NO_ZONE_CHECKS;
        self.set_env(key, value);
        // a .NET 1.1 game (32-bit): the loader's own framework (`dotnet11.rs`), not .NET 4
        let dotnet11 = !pe64 && self.tricks.borrow().iter().any(|v| v == "dotnet11");
        // .NET 2.0 / 3.5 programs on the system's .NET 4 (Windows 11 has no 3.5: Top Gun's
        // helpers opened its "install an optional feature" window), nothing installed
        if !dotnet11 {
            let (key, value) = LATEST_CLR;
            self.set_env(key, value);
        }
        // the verbs' runtime DLLs: the loader's folder first in the game's PATH
        // XInput and XACT / XAudio2 2.x: built into Wine, used by many games no profile lists
        let mut verbs = self.tricks.borrow().clone();
        for always in ["xinput", "xact"] {
            if !verbs.iter().any(|v| v == always) {
                verbs.push(always.to_string());
            }
        }
        if !verbs.is_empty() && !self.dry_run {
            match self.runtimes.prepare(&verbs, pe64) {
                Ok(Some(dir)) => {
                    let path = std::env::var("PATH").unwrap_or_default();
                    // DirectPlay's folder too: its dpnsvr.exe, which dpnet starts to host a
                    // session (Chase H.Q. 2: NETWORK SYSTEM ERROR without it); its DLLs stay
                    // the payload's to load (Windows' stubs come first in the DLL search)
                    let directplay = dir.join(runtimes::DIRECTPLAY);
                    let dirs = if directplay.join("dpnsvr.exe").is_file() {
                        format!("{};{}", dir.display(), directplay.display())
                    } else {
                        dir.display().to_string()
                    };
                    self.set_env("PATH", &format!("{dirs};{path}"));
                    // their COM classes (XACT, XAudio2) served by the payload (com_local.rs)
                    self.set_env("WAL_RUNTIMES", &dir.display().to_string());
                }
                Ok(None) => {}
                Err(e) => eprintln!("runtimes: not prepared, the game may miss DLLs: {e:#}"),
            }
            if dotnet11 {
                self.use_dotnet11();
            }
        }
        // the games' DirectShow videos: LAV Filters from the loader's folder (dshow.rs)
        if !self.dry_run {
            let arch = if pe64 { "x64" } else { "x86" };
            let ready = self.runtimes.lavfilters(arch).is_some() || {
                eprintln!("runtimes: lavfilters ({arch})");
                self.runtimes.install(runtimes::LAVFILTERS, arch).map_err(|e| eprintln!("runtimes: no LAV Filters: {e:#}")).is_ok()
            };
            if ready && let Some(dir) = self.runtimes.lavfilters(arch) {
                self.set_env("WAL_LAVFILTERS", &dir.display().to_string());
            }
        }
        let arch = if pe64 { "x86_64-windows" } else { "i386-windows" };
        let mut out = Vec::new();
        let component = |name: &str| component_in(&self.runner, name, arch).or_else(|| self.dxvk_runner.as_ref().and_then(|r| component_in(r, name, arch)));
        if self.dxvk {
            // no runner's: DXVK's release from the runtimes folder when the profile wants it
            let runtime = || {
                let rt_arch = if pe64 { "x64" } else { "x86" };
                if self.dry_run || !self.windows_dxvk {
                    return None;
                }
                if self.runtimes.dxvk(rt_arch).is_none() {
                    eprintln!("runtimes: {} ({rt_arch})", runtimes::DXVK);
                    if let Err(e) = self.runtimes.install(runtimes::DXVK, rt_arch) {
                        eprintln!("runtimes: no DXVK, Windows' own Direct3D: {e:#}");
                    }
                }
                self.runtimes.dxvk(rt_arch)
            };
            match component("dxvk").or_else(runtime) {
                Some(dir) => {
                    for (dll, file) in D3D_DLLS.iter().zip(["d3d8.dll", "d3d9.dll", "d3d10core.dll", "d3d11.dll", "dxgi.dll"]) {
                        // the game's own (ReShade) wins, as on Linux
                        if self.game_first.iter().any(|f| f.eq_ignore_ascii_case(file)) {
                            continue;
                        }
                        if let Some(src) = file_in(&dir, &format!("{dll}.dll")) {
                            out.push((src, file));
                        }
                    }
                    if let Some(vkd3d) = component("vkd3d-proton") {
                        for file in ["d3d12.dll", "d3d12core.dll"] {
                            if let Some(src) = file_in(&vkd3d, file) {
                                out.push((src, file));
                            }
                        }
                    }
                    eprintln!("host: DXVK from {}", dir.display());
                }
                // none in the runner: Windows' own Direct3D, the usual case (no log)
                None => {}
            }
        }
        let mut windows_ddraw = matches!(self.graphics, Graphics::Wine);
        if matches!(self.graphics, Graphics::D7vk) && !pe64 {
            match component("d7vk").and_then(|d| file_in(&d, "ddraw.dll")) {
                Some(src) => {
                    out.push((src, "ddraw.dll"));
                    // d7vk hands what it does not implement to ddraw_.dll: Windows' own
                    let windir = std::env::var("WINDIR").unwrap_or_else(|_| "C:\\Windows".into());
                    out.push((Path::new(&windir).join("SysWOW64\\ddraw.dll"), "ddraw_.dll"));
                }
                None => {
                    eprintln!("host: this runner has no d7vk: Windows' DirectDraw");
                    windows_ddraw = true;
                }
            }
        }
        // Windows' DirectDraw does not scale: a game's picture copied to the primary surface
        // (its display mode refused) is scaled onto the screen by the payload (border_ddraw.rs)
        // (not for a game drawing with another API: Direct3D 8/9/11, OpenGL)
        let other_api = self.exe_imports.borrow().iter().any(|d| {
            ["d3d8.dll", "d3d9.dll", "d3d10.dll", "d3d11.dll", "dxgi.dll", "opengl32.dll"].iter().any(|a| d.eq_ignore_ascii_case(a))
        });
        if windows_ddraw && !other_api && !pe64 && !self.dry_run {
            self.set_env("WAL_DDRAW_SCALE", "1");
        }
        if !self.dry_run {
            out.extend(self.runtimes.private_assemblies(&self.exe_manifest.borrow(), pe64));
        }
        out
    }

    /// The path of a Windows path of the profile: itself (`Z:\` of a Linux dump path has no
    /// meaning here); `C:\...` missing on the PC: in the prefix folder's `drive_c`, as a Wine
    /// prefix holds it.
    pub fn unix_path(&self, win: &str) -> Result<PathBuf> {
        let b = win.as_bytes();
        if b.len() < 2 || b[1] != b':' || !b[0].is_ascii_alphabetic() {
            bail!("'{win}' is not an absolute Windows path (C:\\...)");
        }
        let path = PathBuf::from(win);
        if !path.exists() && b[0].eq_ignore_ascii_case(&b'c') {
            let in_prefix = self.prefix.join("drive_c").join(win[2..].trim_start_matches(['\\', '/']));
            if in_prefix.exists() {
                return Ok(in_prefix);
            }
        }
        Ok(path)
    }

    /// The path as the game sees it (without the `\\?\` of a canonical path).
    pub fn windows_path(&self, path: &Path) -> String {
        let s = path.display().to_string();
        // a folder of the image mounted as a network drive canonicalizes to `\\?\UNC\mount\z\...`:
        // `\\mount\z\...` (`UNC\mount\...` alone was a relative path: Initial D ARCADE STAGE
        // Zero's Y: drive not found, the game's settings copy not made, the game crashed)
        if let Some(rest) = s.strip_prefix(r"\\?\UNC\") {
            return format!(r"\\{rest}");
        }
        s.strip_prefix(r"\\?\").map(str::to_string).unwrap_or(s)
    }
}

/// The run directory's folder of drive C: under Wine for game `id` (`arcadepc/sega-rally-2`).
fn linux_run_dir_name(id: &str) -> String {
    format!("wal\\{}", id.replace('/', "\\"))
}

#[cfg(test)]
mod linux_run_dir_tests {
    #[test]
    fn registry_paths_to_the_run_directory() {
        let name = super::linux_run_dir_name("arcadepc/sega-rally-2");
        assert_eq!(name, "wal\\arcadepc\\sega-rally-2");
        let line = "@=\"C:\\\\wal\\\\arcadepc\\\\sega-rally-2\\\\MUSASHI\\\\MStream.dll\"\n";
        let out = super::folder_values(line, &[(name, "Z:\\".trim_end_matches('\\').to_string())]);
        assert_eq!(out, "@=\"Z:\\\\MUSASHI\\\\MStream.dll\"\n");
    }
}

/// The shell's switch for its zone checks of the files it opens (ShellExecute's
/// `SEE_MASK_NOZONECHECKS` for every call of the process).
const NO_ZONE_CHECKS: (&str, &str) = ("SEE_MASK_NOZONECHECKS", "1");

/// The .NET runtime's switch running every managed program on its latest CLR (a 2.0 one
/// without its configuration file's `supportedRuntime` too).
const LATEST_CLR: (&str, &str) = ("COMPLUS_OnlyUseLatestCLR", "1");

#[cfg(test)]
mod zone_tests {
    #[test]
    fn zone_checks_off() {
        assert_eq!(super::NO_ZONE_CHECKS, ("SEE_MASK_NOZONECHECKS", "1"));
    }

    #[test]
    fn latest_clr() {
        assert_eq!(super::LATEST_CLR, ("COMPLUS_OnlyUseLatestCLR", "1"));
    }
}

/// The payload's registry redirect of HKEY_LOCAL_MACHINE (`payload-common/src/registry.rs`).
const REG_REDIRECT: &str = "HKEY_CURRENT_USER\\Software\\WindowsArcadeLoader\\HKLM";

/// A `.reg` file with its HKEY_LOCAL_MACHINE keys moved to the redirect (no 32/64-bit views
/// there: `Wow6432Node` dropped), in its own encoding (UTF-16 with a BOM, else its bytes kept:
/// REGEDIT4's ANSI strings).
/// Paths of the `c_folders` in a `.reg` file's values (`"c:/BH2000_Shell/Shell/Attract.html"`)
/// given as their run directory folders: what reads them without the payload's folder redirect
/// sees no such folder of C: (Beach Head 2000's frontend pages, opened by Internet Explorer's
/// control: "Can't reach this page").
fn redirect_reg_folders(data: &[u8], folders: &[(String, String)]) -> Vec<u8> {
    if folders.is_empty() {
        return data.to_vec();
    }
    let utf16 = data.starts_with(&[0xFF, 0xFE]);
    let text: String = if utf16 {
        String::from_utf16_lossy(&data[2..].chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect::<Vec<_>>())
    } else {
        data.iter().map(|&b| b as char).collect()
    };
    let out: String = text.split_inclusive('\n').map(|line| if line.trim_start().starts_with('[') { line.to_string() } else { folder_values(line, folders) }).collect();
    if utf16 {
        let mut bytes = vec![0xFF, 0xFE];
        bytes.extend(out.encode_utf16().flat_map(u16::to_le_bytes));
        bytes
    } else {
        out.chars().map(|c| c as u32 as u8).collect()
    }
}

/// One `.reg` line with `C:\\<folder>` / `c:/<folder>` replaced by the folder's target, written
/// with the same separator.
fn folder_values(line: &str, folders: &[(String, String)]) -> String {
    let mut out = line.to_string();
    for (name, target) in folders {
        for sep in ["\\\\", "/"] {
            let from = format!("c:{sep}{}", name.replace('\\', sep));
            let to = target.replace('\\', sep);
            let mut at = 0;
            while let Some(found) = out[at..].to_ascii_lowercase().find(&from.to_ascii_lowercase()) {
                let start = at + found;
                let end = start + from.len();
                let rest = &out[end..];
                if !(rest.is_empty() || rest.starts_with(sep) || rest.starts_with('"') || rest.starts_with('\r') || rest.starts_with('\n')) {
                    at = end;
                    continue;
                }
                out.replace_range(start..end, &to);
                at = start + to.len();
            }
        }
    }
    out
}

/// `PATH` led by the folders of `winepath` (`;` separated), each through [`c_folder_arg`].
fn path_with_winepath(winepath: &str, path: &str, folders: &[(String, String)]) -> String {
    let dirs: Vec<String> = winepath.split(';').map(str::trim).filter(|d| !d.is_empty()).map(|d| c_folder_arg(d, folders))
        // a drive alone (the run directory `Z:`) is its current folder in a PATH: its root
        .map(|d| if d.len() == 2 && d.ends_with(':') { format!("{d}\\") } else { d })
        .collect();
    if dirs.is_empty() {
        return path.to_string();
    }
    if path.is_empty() { dirs.join(";") } else { format!("{};{path}", dirs.join(";")) }
}

#[cfg(test)]
mod winepath_tests {
    #[test]
    fn winepath_folders_lead_the_path() {
        let folders = [("wal\\globalvr\\need-for-speed-carbon".to_string(), "Z:".to_string()), ("GVR".to_string(), "Z:\\_Cabinet\\GVR".to_string())];
        let path = super::path_with_winepath("C:\\wal\\globalvr\\need-for-speed-carbon", "C:\\Windows", &folders);
        assert_eq!(path, "Z:\\;C:\\Windows");
        let path = super::path_with_winepath("C:\\GVR\\DLLs;C:\\Other", "C:\\Windows", &folders);
        assert_eq!(path, "Z:\\_Cabinet\\GVR\\DLLs;C:\\Other;C:\\Windows");
        assert_eq!(super::path_with_winepath(" ; ", "C:\\Windows", &folders), "C:\\Windows");
    }

    #[test]
    fn wine_paths_of_values_mapped() {
        let folders = [("wal\\globalvr\\need-for-speed-carbon".to_string(), "Z:".to_string())];
        let db = super::c_folder_arg("C:\\wal\\globalvr\\need-for-speed-carbon\\CarbonPlus\\carbon.db", &folders);
        assert_eq!(db, "Z:\\CarbonPlus\\carbon.db");
        assert_eq!(super::c_folder_arg("1", &folders), "1");
        assert_eq!(super::c_folder_arg("..\\..\\Hercules", &folders), "..\\..\\Hercules");
    }
}

/// `arg` starting with a `c_folders` folder (`c:\\<name>` or `c:/<name>`): that folder's target.
fn c_folder_arg(arg: &str, folders: &[(String, String)]) -> String {
    let lower = arg.to_ascii_lowercase().replace('/', "\\");
    for (name, target) in folders {
        let from = format!("c:\\{}", name.to_ascii_lowercase());
        if lower.starts_with(&from) && matches!(lower.as_bytes().get(from.len()), None | Some(b'\\')) {
            return format!("{target}{}", &arg[from.len()..]);
        }
    }
    arg.to_string()
}

fn redirect_reg(data: &[u8]) -> Vec<u8> {
    let utf16 = data.starts_with(&[0xFF, 0xFE]);
    let text: String = if utf16 {
        let units: Vec<u16> = data[2..].chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
        String::from_utf16_lossy(&units)
    } else {
        // Latin-1: every byte one char, written back unchanged
        data.iter().map(|&b| b as char).collect()
    };
    let out: String = text.split_inclusive('\n').map(redirect_line).collect();
    if utf16 {
        let mut bytes = vec![0xFF, 0xFE];
        bytes.extend(out.encode_utf16().flat_map(u16::to_le_bytes));
        bytes
    } else {
        out.chars().map(|c| c as u32 as u8).collect()
    }
}

/// A key line (`[HKEY_LOCAL_MACHINE\...]`, `[-HKLM\...]`) moved to the redirect; other lines kept.
/// Whether a rewritten `.reg` file has keys of the user's COM classes ([`redirect_line`]).
fn has_user_classes(data: &[u8]) -> bool {
    let text = if data.starts_with(&[0xFF, 0xFE]) {
        String::from_utf16_lossy(&data[2..].chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect::<Vec<_>>())
    } else {
        data.iter().map(|&b| b as char).collect()
    };
    text.to_ascii_lowercase().contains("[hkey_current_user\\software\\classes")
}

fn redirect_line(line: &str) -> String {
    let trimmed = line.trim_start();
    let Some(rest) = trimmed.strip_prefix('[') else { return line.to_string() };
    let (minus, rest) = match rest.strip_prefix('-') {
        Some(r) => ("-", r),
        None => ("", rest),
    };
    let upper = rest.to_ascii_uppercase();
    let key_end = ["HKEY_LOCAL_MACHINE", "HKLM"].iter().find(|p| upper.starts_with(*p) && matches!(upper.as_bytes().get(p.len()), Some(b'\\' | b']'))).map(|p| p.len());
    let Some(n) = key_end else { return line.to_string() };
    let mut tail = rest[n..].to_string();
    // SOFTWARE\Wow6432Node\X -> SOFTWARE\X
    if let Some(at) = tail.to_ascii_lowercase().find("\\wow6432node") {
        let after = at + "\\wow6432node".len();
        if matches!(tail.as_bytes().get(after), Some(b'\\' | b']')) {
            tail.replace_range(at..after, "");
        }
    }
    // COM classes (an ActiveX control's CLSID): the user's own classes, which Windows merges into
    // HKEY_CLASSES_ROOT (the redirect is the payload's only: Beach Head 2000's frontend control
    // not found, "auxdata.cpp" assertion)
    let lower = tail.to_ascii_lowercase();
    if lower.starts_with("\\software\\classes") && matches!(tail.as_bytes().get("\\software\\classes".len()), Some(b'\\' | b']')) {
        return format!("[{minus}HKEY_CURRENT_USER{tail}");
    }
    format!("[{minus}{REG_REDIRECT}{tail}")
}

impl Drop for Wine {
    fn drop(&mut self) {
        for font in self.fonts.borrow().iter() {
            unsafe { RemoveFontResourceW(font.as_ptr()) };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reg_lines() {
        assert_eq!(redirect_line("[HKEY_LOCAL_MACHINE\\SOFTWARE\\Wow6432Node\\TAITO]\r\n"), format!("[{REG_REDIRECT}\\SOFTWARE\\TAITO]\r\n"));
        assert_eq!(redirect_line("[-HKLM\\SOFTWARE\\Sega]\n"), format!("[-{REG_REDIRECT}\\SOFTWARE\\Sega]\n"));
        assert_eq!(redirect_line("[HKEY_CURRENT_USER\\Software\\X]\n"), "[HKEY_CURRENT_USER\\Software\\X]\n");
        assert_eq!(redirect_line("\"a\"=dword:00000001\n"), "\"a\"=dword:00000001\n");
        assert_eq!(redirect_line("[HKEY_LOCAL_MACHINEX\\Y]\n"), "[HKEY_LOCAL_MACHINEX\\Y]\n");
        assert_eq!(redirect_line("[HKEY_LOCAL_MACHINE\\Software\\Classes\\CLSID\\{1}]\n"), "[HKEY_CURRENT_USER\\Software\\Classes\\CLSID\\{1}]\n");
        assert_eq!(redirect_line("[HKEY_LOCAL_MACHINE\\Software\\ClassesX]\n"), format!("[{REG_REDIRECT}\\Software\\ClassesX]\n"));
        let folders = [("BH2000_Shell".to_string(), "Z:\\BH2000_Shell".to_string())];
        assert_eq!(folder_values("\"Play\"=\"c:/BH2000_Shell/Shell/A.html\"\r\n", &folders), "\"Play\"=\"Z:/BH2000_Shell/Shell/A.html\"\r\n");
        assert_eq!(folder_values("\"M\"=\"C:\\\\BH2000_SHELL\\\\Operator\\\\f.html\"\n", &folders), "\"M\"=\"Z:\\\\BH2000_Shell\\\\Operator\\\\f.html\"\n");
        assert_eq!(folder_values("\"X\"=\"C:\\\\BH2000_ShellX\"\n", &folders), "\"X\"=\"C:\\\\BH2000_ShellX\"\n");
        assert_eq!(c_folder_arg("c:\\BH2000_Shell\\Shell\\A.html", &folders), "Z:\\BH2000_Shell\\Shell\\A.html");
        assert_eq!(c_folder_arg("c:/bh2000_shell", &folders), "Z:\\BH2000_Shell");
        assert_eq!(c_folder_arg("-width", &folders), "-width");
        assert!(has_user_classes(redirect_line("[HKLM\\SOFTWARE\\Classes\\X]\n").as_bytes()));
    }

    #[test]
    fn reg_encodings() {
        let ansi = b"REGEDIT4\r\n\r\n[HKEY_LOCAL_MACHINE\\SOFTWARE\\A]\r\n\"n\"=\"\xe9\"\r\n";
        let out = redirect_reg(ansi);
        assert!(out.ends_with(b"\"n\"=\"\xe9\"\r\n"));
        assert!(String::from_utf8_lossy(&out).contains("WindowsArcadeLoader\\HKLM\\SOFTWARE\\A]"));
        let mut utf16 = vec![0xFF, 0xFE];
        utf16.extend("Windows Registry Editor Version 5.00\r\n[HKLM\\SOFTWARE\\B]\r\n".encode_utf16().flat_map(u16::to_le_bytes));
        let out = redirect_reg(&utf16);
        let units: Vec<u16> = out[2..].chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
        assert!(String::from_utf16_lossy(&units).contains("WindowsArcadeLoader\\HKLM\\SOFTWARE\\B]"));
    }
}
