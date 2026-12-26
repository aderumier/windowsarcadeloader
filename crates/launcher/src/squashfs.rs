//! Game dumps packed as a SquashFS image (`<name>.squashfs`, as Batocera packs them): the
//! `<gameid>.windowsloader` files at the image's root read without mounting it, and the image
//! mounted read-only with an overlay for the game's writes (settings, saves), as Batocera's
//! configgen does: `<saves>/<image folder name>/<image name>/{upper,work}` (Batocera:
//! `/userdata/saves/<system>/<image name>`, the same save data).
//!
//! As root: kernel squashfs (loop) and overlayfs mounts. Else the same kernel mounts through
//! `sudo -n <launcher folder>/squashfs-mount` (`tools/linux/squashfs-mount`: FUSE made
//! Magician's Dead's boot over 2 minutes instead of 35 s, its 32,000 loose files looked up
//! through two user-space daemons), unless `WAL_KERNEL_MOUNT=0` (the launcher's environment). When sudo refuses, the
//! helper is missing or the image has files of another owner: FUSE, squashfuse (`squashfuse_ll`
//! when installed) and fuse-overlayfs, the image's files shown as the user's
//! (`squash_to_uid`/`gid`: files of another owner could not be copied up).

use std::fs::File;
use std::io::{BufReader, Read};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use anyhow::{Context, Result, bail};
use backhand::{FilesystemReader, InnerNode};

use crate::config::{DUMP_EXT, is_dump_ext};

/// fuse-overlayfs's inode numbers fitted in 32 bits (still unique: its own are its layers'
/// small numbers moved above 2^32): a 32-bit game's stat / readdir fail with EOVERFLOW on
/// larger ones (the Linux loader's: The Act's release lookup, Rockin Bowl-O-Rama's jukebox).
const FUSE_INO32: &str = "ino32_t";

pub const EXT: &str = "squashfs";

pub fn is_image(path: &Path) -> bool {
    path.is_file() && path.extension().is_some_and(|e| e.eq_ignore_ascii_case(EXT))
}

/// A `<gameid>.windowsloader` (or `.linuxloader`) file of an image: the game id and its executable
/// path.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DumpFile {
    pub id: String,
    pub exe: String,
}

/// The `.windowsloader` and `.linuxloader` files at the root of an image (its metadata only, no
/// mount).
pub fn dump_files(image: &Path) -> Result<Vec<DumpFile>> {
    let file = File::open(image).with_context(|| format!("opening {}", image.display()))?;
    let fs = FilesystemReader::from_reader(BufReader::new(file))
        .map_err(|e| anyhow::anyhow!("{}: not a SquashFS image ({e})", image.display()))?;
    let mut out = Vec::new();
    for node in fs.files() {
        let path = &node.fullpath;
        let at_root = path.parent().is_some_and(|p| p == Path::new("/"));
        let ext = path.extension().is_some_and(is_dump_ext);
        let InnerNode::File(f) = &node.inner else { continue };
        if !at_root || !ext {
            continue;
        }
        let mut text = String::new();
        fs.file(f).reader().take(64 * 1024).read_to_string(&mut text).with_context(|| format!("reading {}", path.display()))?;
        let exe = text.lines().map(str::trim).find(|l| !l.is_empty() && !l.starts_with('#')).unwrap_or_default();
        let id = path.file_stem().unwrap_or_default().to_string_lossy().into_owned();
        out.push(DumpFile { id, exe: exe.to_string() });
    }
    Ok(out)
}

/// The dump files of an image: those at its root, else (an image packed without one) those in
/// its overlay's `upper` folder (`<saves>/<image folder>/<image name>/upper`, outside the image,
/// shown at the mounted root), else the file written there for the one game its executable is
/// (`exe_index`, size and MD5, read without mounting): `.linuxloader` for a Linux loader game,
/// `.windowsloader` for the others. Nothing is written when the image's games are not
/// recognised or are several (variants no file tells apart). The image itself is never changed.
pub fn dump_files_or_recognise(image: &Path, root: &Path) -> Result<Vec<DumpFile>> {
    let files = dump_files(image)?;
    if !files.is_empty() {
        return Ok(files);
    }
    let saves = crate::config::Profile::without_game(root)?;
    let upper = save_dir(image, &saves.path(&saves.squashfs_saves), "").join("upper");
    let written = overlay_dump_files(&upper);
    if !written.is_empty() {
        return Ok(written);
    }
    let index = crate::exe_index::load(root)?;
    let found = crate::exe_index::identify_image(image, &index)?;
    let [(games, exe)] = found.as_slice() else { return Ok(Vec::new()) };
    let [game] = games.as_slice() else { return Ok(Vec::new()) };
    let ext = crate::config::game_dump_ext(root, game);
    std::fs::create_dir_all(&upper).with_context(|| format!("creating {}", upper.display()))?;
    let file = upper.join(format!("{game}.{ext}"));
    std::fs::write(&file, format!("{exe}\n")).with_context(|| format!("writing {}", file.display()))?;
    eprintln!("launcher: {}: no dump file in the image, {} written in its overlay for {game}", image.display(), file.display());
    Ok(vec![DumpFile { id: game.clone(), exe: exe.clone() }])
}

/// A later split screen instance's overlay (`suffix`, `-2`...) gets the dump files of the first
/// instance's (written by [`dump_files_or_recognise`]): its mount shows the image and its own
/// `upper` only. Nothing when the image has its dump file.
pub fn share_dump_file(image: &Path, saves: &Path, suffix: &str) -> Result<()> {
    if suffix.is_empty() || !dump_files(image)?.is_empty() {
        return Ok(());
    }
    let (first, own) = (save_dir(image, saves, "").join("upper"), save_dir(image, saves, suffix).join("upper"));
    let Ok(entries) = std::fs::read_dir(&first) else { return Ok(()) };
    for e in entries.flatten().filter(|e| e.path().is_file() && e.path().extension().is_some_and(is_dump_ext)) {
        let dst = own.join(e.file_name());
        if !dst.exists() {
            std::fs::create_dir_all(&own).with_context(|| format!("creating {}", own.display()))?;
            std::fs::copy(e.path(), &dst).with_context(|| format!("writing {}", dst.display()))?;
        }
    }
    Ok(())
}

/// The dump files in an overlay's `upper` folder (its root only).
fn overlay_dump_files(upper: &Path) -> Vec<DumpFile> {
    let Ok(entries) = std::fs::read_dir(upper) else { return Vec::new() };
    let mut out: Vec<DumpFile> = entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_file() && p.extension().is_some_and(is_dump_ext))
        .filter_map(|p| {
            let text = std::fs::read_to_string(&p).ok()?;
            let exe = text.lines().map(str::trim).find(|l| !l.is_empty() && !l.starts_with('#'))?;
            Some(DumpFile { id: p.file_stem()?.to_string_lossy().into_owned(), exe: exe.to_string() })
        })
        .collect();
    out.sort_by(|a, b| a.id.cmp(&b.id));
    out
}

/// The image's only game id (`root`: the profiles' root, for an image without a dump file).
pub fn game_id(image: &Path, root: &Path) -> Result<String> {
    let mut files = dump_files_or_recognise(image, root)?;
    match files.len() {
        1 => Ok(files.remove(0).id),
        0 => bail!("{}: no <gameid>.{DUMP_EXT} file at the image's root, and its game is not recognised", image.display()),
        _ => bail!("{}: several .{DUMP_EXT} files: {:?}", image.display(), files.iter().map(|f| &f.id).collect::<Vec<_>>()),
    }
}

/// An image mounted with its overlay, unmounted on drop.
#[cfg(unix)]
pub struct Mount {
    lower: PathBuf,
    merged: PathBuf,
    fuse: bool,
    /// Mounted by the sudo helper (`squashfs-mount`), unmounted by it.
    helper: Option<PathBuf>,
}

#[cfg(unix)]
fn is_root() -> bool {
    unsafe { libc::geteuid() == 0 }
}

#[cfg(windows)]
fn is_root() -> bool {
    false
}

#[cfg(unix)]
fn ids() -> (u32, u32) {
    unsafe { (libc::getuid(), libc::getgid()) }
}

#[cfg(windows)]
fn ids() -> (u32, u32) {
    (0, 0)
}

/// Mounts and overlay directories: `$XDG_RUNTIME_DIR/wal-squashfs/<image name><suffix>`.
fn mount_base(image: &Path, suffix: &str) -> PathBuf {
    let runtime = std::env::var_os("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| std::env::temp_dir().join(format!("wal-{}", ids().0)));
    let mut name = image.file_stem().unwrap_or_default().to_os_string();
    name.push(suffix);
    runtime.join("wal-squashfs").join(name)
}

/// The image's save directory (overlay upper and work): `<saves>/<image folder>/<image
/// name><suffix>` (a suffix: a later split screen instance's own writes).
pub fn save_dir(image: &Path, saves: &Path, suffix: &str) -> PathBuf {
    let folder = image.parent().and_then(Path::file_name).unwrap_or_default();
    let mut name = image.file_stem().unwrap_or_default().to_os_string();
    name.push(suffix);
    saves.join(folder).join(name)
}

/// `lowerdir=...,upperdir=...,workdir=...` (commas in paths escaped).
fn overlay_options(lower: &Path, upper: &Path, work: &Path) -> String {
    let esc = |p: &Path| p.display().to_string().replace(',', "\\,");
    format!("lowerdir={},upperdir={},workdir={}", esc(lower), esc(upper), esc(work))
}

/// `squashfuse_ll` (the low-level, multithreaded FUSE API: faster lookups) when installed, else
/// `squashfuse`.
#[cfg(unix)]
fn squashfuse() -> &'static str {
    let on_path = |bin: &str| {
        std::env::var_os("PATH").is_some_and(|p| std::env::split_paths(&p).any(|d| d.join(bin).is_file()))
    };
    if on_path("squashfuse_ll") { "squashfuse_ll" } else { "squashfuse" }
}

/// The kernel mount helper next to the launcher, unless `WAL_KERNEL_MOUNT=0`.
#[cfg(unix)]
fn kernel_helper() -> Option<PathBuf> {
    if std::env::var("WAL_KERNEL_MOUNT").is_ok_and(|v| v.trim() == "0") {
        return None;
    }
    let helper = std::env::current_exe().ok()?.parent()?.join("squashfs-mount");
    helper.is_file().then_some(helper)
}

/// `sudo -n <helper> <args>`: whether it succeeded (its error on stderr when it ran).
#[cfg(unix)]
fn helper_run(helper: &Path, args: &[&std::ffi::OsStr]) -> std::result::Result<(), String> {
    let out = Command::new("sudo")
        .arg("-n")
        .arg(helper)
        .args(args)
        .stdin(Stdio::null())
        .output()
        .map_err(|e| format!("sudo: {e}"))?;
    if out.status.success() {
        Ok(())
    } else {
        Err(String::from_utf8_lossy(&out.stderr).trim().to_string())
    }
}

fn run(cmd: &mut Command) -> Result<()> {
    let out = cmd.stdin(Stdio::null()).output().with_context(|| format!("running {:?}", cmd.get_program()))?;
    if !out.status.success() {
        bail!("{:?} failed ({}): {}", cmd.get_program(), out.status, String::from_utf8_lossy(&out.stderr).trim());
    }
    Ok(())
}

fn unmount(dir: &Path, fuse: bool) {
    if !dir.exists() {
        return;
    }
    // a process the game left can keep it busy for a moment: detach it lazily then
    let ok = |c: &mut Command| c.stdout(Stdio::null()).stderr(Stdio::null()).status().is_ok_and(|s| s.success());
    if fuse {
        for bin in ["fusermount3", "fusermount"] {
            if ok(Command::new(bin).arg("-u").arg(dir)) || ok(Command::new(bin).arg("-uz").arg(dir)) {
                return;
            }
        }
    } else if !ok(Command::new("umount").arg(dir)) {
        ok(Command::new("umount").arg("-l").arg(dir));
    }
}

#[cfg(unix)]
impl Mount {
    /// Mounts `image` read-only and an overlay over it whose writes go to
    /// `save_dir(image, saves)`.
    /// `suffix`: a later split screen instance's mount and writes, apart from the first's.
    pub fn new(image: &Path, saves: &Path, suffix: &str) -> Result<Mount> {
        let image = std::path::absolute(image)?;
        let base = mount_base(&image, suffix);
        let (lower, merged) = (base.join("lower"), base.join("merged"));
        let save = save_dir(&image, saves, suffix);
        let (upper, work) = (save.join("upper"), save.join("work"));
        let fuse = !is_root();
        let helper = if fuse { kernel_helper() } else { None };
        // left mounted by a launcher that was killed (the helper's kernel mounts too)
        if let Some(h) = &helper {
            let _ = helper_run(h, &["umount".as_ref(), merged.as_os_str(), lower.as_os_str()]);
        }
        unmount(&merged, fuse);
        unmount(&lower, fuse);
        // the kernel overlay's own work folder: it leaves root-owned entries in it, which
        // fuse-overlayfs could not use
        let kwork = save.join("kwork");
        for d in [&lower, &merged, &upper, &work] {
            std::fs::create_dir_all(d).with_context(|| format!("creating {}", d.display()))?;
        }
        if let Some(h) = &helper {
            std::fs::create_dir_all(&kwork).with_context(|| format!("creating {}", kwork.display()))?;
            let args = ["mount".as_ref(), image.as_os_str(), lower.as_os_str(), merged.as_os_str(), upper.as_os_str(), kwork.as_os_str()];
            match helper_run(h, &args) {
                Ok(()) => {
                    eprintln!("launcher: {} mounted on {} (kernel, writes in {})", image.display(), merged.display(), save.display());
                    return Ok(Mount { lower, merged, fuse: false, helper: helper.clone() });
                }
                Err(e) => eprintln!("launcher: no kernel mount ({}), FUSE", if e.is_empty() { "squashfs-mount failed" } else { &e }),
            }
        }
        let mount = Mount { lower, merged, fuse, helper: None };
        let options = overlay_options(&mount.lower, &upper, &work);
        if fuse {
            run(Command::new(squashfuse()).arg(&image).arg(&mount.lower))
                .context("mounting the image (install squashfuse, or run as root)")?;
            // the image's files as the user's: a non-root overlay cannot copy up a file of
            // another owner (an image packed on a NAS, uid 1026: Dream Raiders' EEPROM)
            let options = format!("{options},squash_to_uid={},squash_to_gid={},{FUSE_INO32}", ids().0, ids().1);
            run(Command::new("fuse-overlayfs").arg("-o").arg(&options).arg(&mount.merged))
                .context("mounting its overlay (install fuse-overlayfs, or run as root)")?;
        } else {
            run(Command::new("mount").args(["-t", "squashfs", "-o", "ro,loop"]).arg(&image).arg(&mount.lower))
                .context("mounting the image")?;
            run(Command::new("mount").args(["-t", "overlay", "overlay", "-o"]).arg(&options).arg(&mount.merged))
                .context("mounting its overlay")?;
        }
        eprintln!("launcher: {} mounted on {} (writes in {})", image.display(), mount.merged.display(), save.display());
        Ok(mount)
    }

    /// A dump folder with an overlay whose writes go to `save_dir(dir, saves, suffix)` (a later
    /// split screen instance: the first one plays in the folder itself). FUSE (fuse-overlayfs)
    /// unless root.
    pub fn folder(dir: &Path, saves: &Path, suffix: &str) -> Result<Mount> {
        let dir = std::path::absolute(dir)?;
        let base = mount_base(&dir, suffix);
        let merged = base.join("merged");
        let save = save_dir(&dir, saves, suffix);
        let (upper, work) = (save.join("upper"), save.join("work"));
        let fuse = !is_root();
        unmount(&merged, fuse);
        for d in [&merged, &upper, &work] {
            std::fs::create_dir_all(d).with_context(|| format!("creating {}", d.display()))?;
        }
        let options = overlay_options(&dir, &upper, &work);
        if fuse {
            let options = format!("{options},{FUSE_INO32}");
            run(Command::new("fuse-overlayfs").arg("-o").arg(&options).arg(&merged))
                .context("mounting the dump's overlay (install fuse-overlayfs, or run as root)")?;
        } else {
            run(Command::new("mount").args(["-t", "overlay", "overlay", "-o"]).arg(&options).arg(&merged))
                .context("mounting the dump's overlay")?;
        }
        eprintln!("launcher: {} with an overlay on {} (writes in {})", dir.display(), merged.display(), save.display());
        // (no lower mount of its own: an empty directory, removed with the others)
        Ok(Mount { lower: base.join("lower"), merged, fuse, helper: None })
    }

    /// The game dump (writable).
    pub fn dir(&self) -> &Path {
        &self.merged
    }
}

#[cfg(unix)]
impl Drop for Mount {
    fn drop(&mut self) {
        if let Some(h) = &self.helper {
            if let Err(e) = helper_run(h, &["umount".as_ref(), self.merged.as_os_str(), self.lower.as_os_str()]) {
                eprintln!("launcher: unmounting {}: {e}", self.merged.display());
            }
        } else {
            unmount(&self.merged, self.fuse);
            unmount(&self.lower, self.fuse);
        }
        let _ = std::fs::remove_dir(&self.merged);
        let _ = std::fs::remove_dir(&self.lower);
        // <image name>, then wal-squashfs when no other image is mounted
        for dir in self.lower.ancestors().skip(1).take(2) {
            let _ = std::fs::remove_dir(dir);
        }
    }
}

#[cfg(windows)]
pub use win::Mount;

/// Windows: the image mounted as a drive letter by `mount.exe` (squashoverlay: WinFsp, the
/// image read in place, a writable overlay directory with OCI whiteouts), next to the launcher
/// or in the PATH. Unmounted by ending that process.
#[cfg(windows)]
mod win {
    use std::path::{Path, PathBuf};
    use std::os::windows::process::CommandExt;
    use std::process::{Child, Command, Stdio};
    use std::time::{Duration, Instant};

    use anyhow::{Context, Result, bail};
    use windows_sys::Win32::Storage::FileSystem::GetLogicalDrives;

    use super::save_dir;

    pub struct Mount {
        root: PathBuf,
        /// The image's save folder (its overlay `upper` inside, the in-place install's record).
        save: PathBuf,
        child: Child,
        /// mount.exe ends with the launcher, even a killed one (the drive unmounted)
        _job: Option<crate::process::Job>,
    }

    /// `mount.exe` (or `squashoverlay.exe`) next to the launcher, else the PATH's.
    fn program() -> PathBuf {
        let dir = std::env::current_exe().ok().and_then(|e| e.parent().map(Path::to_path_buf));
        for name in ["mount.exe", "squashoverlay.exe"] {
            if let Some(p) = dir.as_ref().map(|d| d.join(name)).filter(|p| p.is_file()) {
                return p;
            }
        }
        PathBuf::from("mount.exe")
    }

    /// A drive letter no volume uses, from Z: down (the cabinets' D:, E:... stay free).
    fn free_letter() -> Option<char> {
        let used = unsafe { GetLogicalDrives() };
        (b'G'..=b'Z').rev().find(|l| used & (1 << (l - b'A')) == 0).map(|l| l as char)
    }

    impl Mount {
        /// `image` mounted with its writes in `<save_dir>/upper` (the folder Linux's overlay uses).
        pub fn new(image: &Path, saves: &Path, suffix: &str) -> Result<Mount> {
            let image = std::path::absolute(image)?;
            let save = save_dir(&image, saves, suffix);
            let upper = save.join("upper");
            std::fs::create_dir_all(&upper).with_context(|| format!("creating {}", upper.display()))?;
            // the previous launch's payloads and hidden files out of the overlay (not mounted)
            crate::rundir::undo_in_place(&save.join(crate::rundir::IN_PLACE_RECORD), &upper)?;
            let letter = free_letter().context("no free drive letter for the image")?;
            let drive = format!("{letter}:");
            let program = program();
            let mut command = Command::new(&program);
            command.arg("-drive").arg(&drive).arg("-overlay").arg(&upper);
            // mount.exe mounts a network drive (`\\mount\<letter>`), which Windows Defender's
            // exclusions can name (`\\mount\`: `win/defender.rs`), reported to the game as a
            // fixed disk. `WAL_MOUNT_NETWORK=0` (the launcher's environment): a local disk
            // (`-local`; its files are `\Device\Volume{<GUID>}\...` for Defender, a new GUID at
            // every mount: the exclusion `\Device\Volume{*}\*`). Either way the payload is told
            // the image's letter (WAL_MOUNT_DRIVE): an overlapped read of one of its files still
            // pending when ReadFile returns is completed before returning, the first read of a
            // file can be on either disk (Unreal Engine 4.12 games took it as an empty file:
            // "Invalid Json Token").
            let network = !std::env::var("WAL_MOUNT_NETWORK").is_ok_and(|v| v.trim() == "0");
            // `WAL_MOUNT_LOG=<file>` (the launcher's environment): mount.exe's debug log
            if let Ok(log) = std::env::var("WAL_MOUNT_LOG") {
                command.arg("-log").arg(log);
            }
            // the network drive: mount.exe's default (no argument: older versions' arguments)
            if !network {
                command.arg("-local");
            }
            // SAFETY: set before the game starts, no other thread reads it yet
            unsafe { std::env::set_var("WAL_MOUNT_DRIVE", letter.to_string()) };
            let mut child = command
                .arg(&image)
                .stdin(Stdio::null())
                .creation_flags(crate::wine::CREATE_NO_WINDOW)
                .spawn()
                .with_context(|| format!("starting {} (squashoverlay, needs WinFsp)", program.display()))?;
            let job = crate::process::Job::new().ok().filter(|j| j.adopt(&child));
            let root = PathBuf::from(format!("{drive}\\"));
            let start = Instant::now();
            while !root.is_dir() {
                if let Some(status) = child.try_wait()? {
                    bail!("{} ended ({status}) before mounting {} (is WinFsp installed?)", program.display(), image.display());
                }
                if start.elapsed() > Duration::from_secs(20) {
                    let _ = child.kill();
                    bail!("{} not mounted on {drive} after 20 s", image.display());
                }
                std::thread::sleep(Duration::from_millis(50));
            }
            eprintln!("launcher: {} mounted on {drive} (writes in {})", image.display(), upper.display());
            crate::defender::ensure_excluded(network);
            Ok(Mount { root, save, child, _job: job })
        }

        /// Split screen instances' dump folders: not mounted on Windows (each instance's run
        /// directory is its own).
        #[allow(dead_code)]
        pub fn folder(dir: &Path, _saves: &Path, _suffix: &str) -> Result<Mount> {
            bail!("{}: split screen instances are not supported on Windows yet", dir.display())
        }

        /// The game dump (writable).
        pub fn dir(&self) -> &Path {
            &self.root
        }

        /// The image's save folder: the game runs in the image itself (no run directory), the
        /// record of what the launcher installed in it written there (`rundir::install_in_place`).
        pub fn save_dir(&self) -> &Path {
            &self.save
        }
    }

    impl Drop for Mount {
        fn drop(&mut self) {
            let _ = self.child.kill();
            let _ = self.child.wait();
            // the drive gone before the next launch reuses the letter
            let start = Instant::now();
            while self.root.is_dir() && start.elapsed() < Duration::from_secs(5) {
                std::thread::sleep(Duration::from_millis(50));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn save_dir_as_batocera() {
        let d = save_dir(Path::new("/userdata/roms/typex/Valve Limit R.squashfs"), Path::new("/userdata/saves"), "");
        assert_eq!(d, Path::new("/userdata/saves/typex/Valve Limit R"));
        let d = save_dir(Path::new("/userdata/roms/typex/Valve Limit R.squashfs"), Path::new("/userdata/saves"), "-2");
        assert_eq!(d, Path::new("/userdata/saves/typex/Valve Limit R-2"));
    }

    #[test]
    fn overlay_options_escape_commas() {
        let o = overlay_options(Path::new("/a,b"), Path::new("/u"), Path::new("/w"));
        assert_eq!(o, "lowerdir=/a\\,b,upperdir=/u,workdir=/w");
    }

    /// `WAL_TEST_IMAGE=<image.squashfs>`: its .windowsloader files.
    #[test]
    fn reads_image_dump_files() {
        let Some(image) = std::env::var_os("WAL_TEST_IMAGE") else { return };
        let files = dump_files(Path::new(&image)).unwrap();
        eprintln!("{files:?}");
        assert!(!files.is_empty());
    }

    /// A SquashFS image with `files` (path, bytes), written to `path`.
    fn make_image(path: &Path, files: &[(&str, &[u8])]) {
        use backhand::{FilesystemWriter, NodeHeader};
        let mut w = FilesystemWriter::default();
        let header = NodeHeader::new(0o755, 0, 0, 0);
        for (name, data) in files {
            // each parent folder, once
            let mut dir = PathBuf::new();
            for part in Path::new(name).parent().into_iter().flat_map(|p| p.iter()) {
                dir.push(part);
                let _ = w.push_dir(&dir, header);
            }
            w.push_file(std::io::Cursor::new(data.to_vec()), name, header).unwrap();
        }
        w.write(File::create(path).unwrap()).unwrap();
    }

    fn md5_hex(data: &[u8]) -> String {
        use md5::{Digest, Md5};
        Md5::digest(data).iter().map(|b| format!("{b:02x}")).collect()
    }

    /// An image without a dump file: recognised from its executable, the file written in its
    /// overlay (`.linuxloader` for a Linux loader game, else `.windowsloader`), the image untouched.
    #[test]
    fn recognises_an_image_without_a_dump_file() {
        let dir = std::env::temp_dir().join(format!("wal-image-recognise-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let profiles = dir.join("profiles");
        std::fs::create_dir_all(profiles.join("systemprofiles/linuxloader")).unwrap();
        std::fs::write(profiles.join("systemprofiles/linuxloader/lin-game.yaml"), "system: linuxloader\n").unwrap();
        let (lin, win) = (vec![1u8; 5000], vec![2u8; 7000]);
        std::fs::write(
            profiles.join("systemprofiles/exe-index.yaml"),
            format!(
                "- {{game: lin-game, exe: game, size: {}, md5: {}}}\n- {{game: win-game, exe: bin/Game.exe, size: {}, md5: {}}}\n",
                lin.len(),
                md5_hex(&lin),
                win.len(),
                md5_hex(&win)
            ),
        )
        .unwrap();
        let roms = dir.join("roms/sys");
        std::fs::create_dir_all(&roms).unwrap();
        let (lin_img, win_img, other_img) = (roms.join("Lin.squashfs"), roms.join("Win.squashfs"), roms.join("Other.squashfs"));
        make_image(&lin_img, &[("game", &lin), ("data/a.pak", b"x")]);
        make_image(&win_img, &[("Game/bin/Game.exe", &win)]);
        make_image(&other_img, &[("game", b"not a known executable")]);
        let before = std::fs::read(&lin_img).unwrap();

        let files = dump_files_or_recognise(&lin_img, &profiles).unwrap();
        assert_eq!(files, vec![DumpFile { id: "lin-game".into(), exe: "game".into() }]);
        let upper = profiles.join("saves/sys/Lin/upper");
        assert_eq!(std::fs::read_to_string(upper.join("lin-game.linuxloader")).unwrap(), "game\n");
        // read again from the overlay (nothing recognised twice)
        assert_eq!(dump_files_or_recognise(&lin_img, &profiles).unwrap(), files);
        assert_eq!(game_id(&lin_img, &profiles).unwrap(), "lin-game");
        assert_eq!(std::fs::read(&lin_img).unwrap(), before, "the image is never changed");

        // the executable in a folder of the image: the path from the image's root
        let files = dump_files_or_recognise(&win_img, &profiles).unwrap();
        assert_eq!(files, vec![DumpFile { id: "win-game".into(), exe: "Game/bin/Game.exe".into() }]);
        assert!(profiles.join("saves/sys/Win/upper/win-game.windowsloader").is_file());

        // a later split screen instance's overlay gets the file too
        let saves = profiles.join("saves");
        share_dump_file(&lin_img, &saves, "-2").unwrap();
        assert_eq!(std::fs::read_to_string(saves.join("sys/Lin-2/upper/lin-game.linuxloader")).unwrap(), "game\n");
        // an image with its own dump file: nothing copied
        share_dump_file(&win_img, &saves, "").unwrap();

        // not recognised: nothing written, no game
        assert!(dump_files_or_recognise(&other_img, &profiles).unwrap().is_empty());
        assert!(!profiles.join("saves/sys/Other").exists());
        assert!(game_id(&other_img, &profiles).is_err());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// An image with its dump file keeps it: nothing recognised, nothing written.
    #[test]
    fn keeps_the_dump_file_of_an_image() {
        let dir = std::env::temp_dir().join(format!("wal-image-keeps-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let data = vec![3u8; 3000];
        std::fs::create_dir_all(dir.join("systemprofiles")).unwrap();
        std::fs::write(
            dir.join("systemprofiles/exe-index.yaml"),
            format!("- {{game: other-game, exe: game, size: {}, md5: {}}}\n", data.len(), md5_hex(&data)),
        )
        .unwrap();
        std::fs::create_dir_all(dir.join("roms")).unwrap();
        let image = dir.join("roms/Mine.squashfs");
        make_image(&image, &[("game", &data), ("mine.windowsloader", b"game\n")]);
        let files = dump_files_or_recognise(&image, &dir).unwrap();
        assert_eq!(files, vec![DumpFile { id: "mine".into(), exe: "game".into() }]);
        assert!(!dir.join("saves").exists());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
