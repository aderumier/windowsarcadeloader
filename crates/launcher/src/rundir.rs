//! Game run directory: symlinks to every game file, minus the hidden ones, plus the
//! payload DLLs. The game directory itself is never modified.
//!
//! Files the game creates next to its executable land in the run directory and are kept
//! between launches; files inside the game's sub directories go to the game directory.
//!
//! Sub directories holding the executable or a payload are real directories built the same
//! way (links plus payloads), the other ones are links.

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};

use crate::fsutil;

/// Legacy names of the `D:` data folder in existing dumps, moved to the current one on start.
const LEGACY_DATA_DIRS: [&str; 2] = [concat!("Open", "Parrot"), concat!("Tekno", "Parrot")];

/// Moves the legacy data folders of `game_dir` into `game_dir/<name>`: a legacy folder becomes
/// `<name>` when that does not exist, the others are merged in without overwriting anything
/// (a file already present stays in its legacy folder, reported). Empty legacy folders are
/// removed.
pub fn migrate_data_dir(game_dir: &Path, name: &str) -> Result<()> {
    let target = game_dir.join(name);
    for legacy in LEGACY_DATA_DIRS {
        let old = game_dir.join(legacy);
        if !old.is_dir() || old.is_symlink() {
            continue;
        }
        let has_files = fs::read_dir(&old)?.next().is_some();
        if !target.exists() && has_files {
            fs::rename(&old, &target).with_context(|| format!("renaming {} to {name}", old.display()))?;
            eprintln!("launcher: data folder {legacy} renamed to {name}");
            continue;
        }
        fs::create_dir_all(&target)?;
        merge(&old, &target)?;
        if fs::read_dir(&old)?.next().is_none() {
            fs::remove_dir(&old)?;
        } else {
            eprintln!("launcher: {} kept: files also present in {name}", old.display());
        }
    }
    Ok(())
}

/// Moves every file of `from` into `to` unless `to` has it; empty folders are removed.
fn merge(from: &Path, to: &Path) -> Result<()> {
    for entry in fs::read_dir(from)?.flatten() {
        let (src, dst) = (entry.path(), to.join(entry.file_name()));
        if entry.file_type()?.is_dir() && !entry.file_type()?.is_symlink() {
            if !dst.exists() {
                fs::rename(&src, &dst)?;
                continue;
            }
            if dst.is_dir() {
                merge(&src, &dst)?;
                if fs::read_dir(&src)?.next().is_none() {
                    fs::remove_dir(&src)?;
                }
            }
        } else if !dst.exists() {
            fs::rename(&src, &dst)?;
        }
    }
    Ok(())
}

/// The record of an in-place install ([`install_in_place`]), next to the image's overlay.
pub const IN_PLACE_RECORD: &str = "wal-installed.txt";
/// The profile's `hide` paths already hidden in an image's overlay (`install_in_place`).
const HIDDEN_ONCE: &str = "wal-hidden-once.txt";

/// A game run in its own writable tree (Windows: a SquashFS image mounted with its overlay by
/// mount.exe): no run directory. The payloads (`(source, path from the game root)`) are copied
/// into the game's tree, the hidden files (`hide`, in the folders holding the executable and the
/// payloads, `levels`) deleted (the overlay keeps a whiteout), and both written to `record` (in
/// the save folder, outside the overlay) for [`undo_in_place`] before the next mount: the
/// overlay keeps only the game's own writes.
pub fn install_in_place(game_dir: &Path, hide: &[String], levels: &[PathBuf], payloads: &[(&Path, PathBuf)], record: &Path) -> Result<()> {
    let mut lines = Vec::new();
    let installed: Vec<String> = payloads.iter().map(|(_, rel)| rel.to_string_lossy().replace('\\', "/").to_ascii_lowercase()).collect();
    for level in levels {
        let dir = game_dir.join(level);
        let Ok(entries) = fs::read_dir(&dir) else { continue };
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            let rel = level.join(&name);
            let rel_s = rel.to_string_lossy().replace('\\', "/");
            if !hide.iter().any(|h| h.eq_ignore_ascii_case(&name)) || installed.contains(&rel_s.to_ascii_lowercase()) {
                continue;
            }
            let path = entry.path();
            let removed = if path.is_dir() { fs::remove_dir_all(&path) } else { fs::remove_file(&path) };
            removed.with_context(|| format!("hiding {}", path.display()))?;
            lines.push(format!("hide\t{rel_s}"));
        }
    }
    // paths from the game's root (`data/default/free.dat`: a dump's leftover settings): hidden
    // once per image (`wal-hidden-once.txt` next to the record), what the game writes there
    // afterwards is its own and stays
    let once_list = record.with_file_name(HIDDEN_ONCE);
    let mut once: Vec<String> = fs::read_to_string(&once_list).unwrap_or_default().lines().map(str::to_string).collect();
    let before = once.len();
    for h in hide.iter().filter(|h| h.contains(['/', '\\'])) {
        let rel_s = h.replace('\\', "/");
        if once.iter().any(|o| o.eq_ignore_ascii_case(&rel_s)) {
            continue;
        }
        let path = game_dir.join(&rel_s);
        if path.exists() {
            let removed = if path.is_dir() { fs::remove_dir_all(&path) } else { fs::remove_file(&path) };
            removed.with_context(|| format!("hiding {}", path.display()))?;
            eprintln!("launcher: {rel_s} hidden (once for this image)");
        }
        once.push(rel_s);
    }
    if once.len() != before {
        fs::write(&once_list, once.iter().map(|l| format!("{l}\n")).collect::<String>()).with_context(|| format!("writing {}", once_list.display()))?;
    }
    for (src, rel) in payloads {
        let dst = game_dir.join(rel);
        if let Some(parent) = dst.parent() {
            fs::create_dir_all(parent).with_context(|| format!("creating {}", parent.display()))?;
        }
        // copied over (no delete first: the overlay would keep a whiteout), read and
        // written: CopyFile writes through a mapping the mount's Windows cache keeps a
        // moment, the copied exe could not be started at once (ERROR_SHARING_VIOLATION)
        let data = fs::read(src).with_context(|| format!("reading {}", src.display()))?;
        fs::write(&dst, data).with_context(|| format!("installing {}", dst.display()))?;
        lines.push(format!("file\t{}", rel.to_string_lossy().replace('\\', "/")));
    }
    // (written as it goes: the executable's patched copy is added by [`record_in_place`])
    fs::write(record, lines.iter().map(|l| format!("{l}\n")).collect::<String>()).with_context(|| format!("writing {}", record.display()))?;
    eprintln!("launcher: {} payload file(s) installed in the image, {} hidden", payloads.len(), lines.len() - payloads.len());
    Ok(())
}

/// One more file of the game's tree written by the launcher (a patched executable), for
/// [`undo_in_place`].
pub fn record_in_place(record: &Path, rel: &Path) -> Result<()> {
    use std::io::Write;
    let mut f = fs::OpenOptions::new().append(true).create(true).open(record).with_context(|| format!("writing {}", record.display()))?;
    writeln!(f, "file\t{}", rel.to_string_lossy().replace('\\', "/"))?;
    Ok(())
}

/// The entry of `dir` named `name` whatever its case.
#[cfg_attr(unix, allow(dead_code))]
fn entry_ci(dir: &Path, name: &str) -> Option<PathBuf> {
    fs::read_dir(dir).ok()?.flatten().find(|e| e.file_name().to_string_lossy().eq_ignore_ascii_case(name)).map(|e| e.path())
}

/// Undoes the previous [`install_in_place`] in the overlay's upper folder `upper` (the image
/// not mounted): its payload copies removed, its whiteouts (`.wh.<name>`) too: the image's own
/// files show again. The record is removed. (Called by the Windows SquashFS mount.)
#[cfg_attr(unix, allow(dead_code))]
pub fn undo_in_place(record: &Path, upper: &Path) -> Result<()> {
    let Ok(text) = fs::read_to_string(record) else { return Ok(()) };
    let mut undone = 0;
    for line in text.lines() {
        let Some((kind, rel)) = line.split_once('\t') else { continue };
        let rel = Path::new(rel);
        let (Some(parent), Some(name)) = (rel.parent(), rel.file_name().map(|n| n.to_string_lossy().into_owned())) else { continue };
        let dir = upper.join(parent);
        // a file's copy (and a whiteout a delete before writing it may have left), a hidden
        // file's whiteout
        let targets = match kind {
            "file" => vec![entry_ci(&dir, &name), entry_ci(&dir, &format!(".wh.{name}"))],
            "hide" => vec![entry_ci(&dir, &format!(".wh.{name}"))],
            _ => Vec::new(),
        };
        for path in targets.into_iter().flatten() {
            let removed = if path.is_dir() { fs::remove_dir_all(&path) } else { fs::remove_file(&path) };
            removed.with_context(|| format!("removing {}", path.display()))?;
            undone += 1;
        }
    }
    fs::remove_file(record).with_context(|| format!("removing {}", record.display()))?;
    if undone > 0 {
        eprintln!("launcher: previous install removed from the image's overlay ({undone} file(s))");
    }
    Ok(())
}

/// Files [`fsutil::link`] could not put in the run directory: (their run directory path, the
/// dump's file), for the payload (`WAL_RUN_FALLBACK`).
pub type Skipped = Vec<(PathBuf, PathBuf)>;

fn build_skipping(run_dir: &Path, game_dir: &Path, hide: &[String], payloads: &[(&Path, &str)], skipped: &mut Skipped) -> Result<()> {
    fs::create_dir_all(run_dir).with_context(|| format!("creating {}", run_dir.display()))?;
    // previous links, the game files may have changed
    for entry in fs::read_dir(run_dir)?.flatten() {
        if fsutil::is_link(&entry.path()) {
            fsutil::remove_link(&entry.path())?;
        }
    }
    let excluded = |name: &str| {
        hide.iter().any(|h| h.eq_ignore_ascii_case(name)) || payloads.iter().any(|(_, n)| n.eq_ignore_ascii_case(name))
    };
    // a folder only the profile files have: nothing of the game to link
    let game_files = if game_dir.exists() { Some(fs::read_dir(game_dir)) } else { None };
    for entry in game_files.transpose().with_context(|| format!("reading {}", game_dir.display()))?.into_iter().flatten().flatten() {
        let name = entry.file_name();
        let name_str = name.to_string_lossy();
        if excluded(&name_str) {
            continue;
        }
        let dst = run_dir.join(&name);
        if fs::symlink_metadata(&dst).is_ok() {
            eprintln!("rundir: keeping {} created by the game", dst.display());
            continue;
        }
        if fsutil::link(&entry.path(), &dst)? == fsutil::Linked::Skipped {
            skipped.push((dst, entry.path()));
        }
    }
    for (src, name) in payloads {
        let dst = run_dir.join(name);
        let _ = fs::remove_file(&dst);
        fs::copy(src, &dst).with_context(|| format!("installing {}", dst.display()))?;
    }
    Ok(())
}

/// Builds the run directory of the game root `game_dir`: `real` (relative paths: the
/// executable's folder, payload folders) are real directories down to them, and each payload
/// `(source, path relative to the game root)` is installed in its folder.
/// Returns the files that could not be linked ([`Skipped`]).
pub fn build_tree(run_dir: &Path, game_dir: &Path, hide: &[String], real: &[PathBuf], payloads: &[(&Path, PathBuf)]) -> Result<Skipped> {
    // every folder on the way to a real one or to a payload
    let mut dirs: BTreeSet<PathBuf> = BTreeSet::new();
    let parents = payloads.iter().filter_map(|(_, p)| p.parent().map(Path::to_path_buf));
    for d in real.iter().cloned().chain(parents) {
        let mut cur = PathBuf::new();
        for part in d.iter() {
            cur.push(part);
            dirs.insert(cur.clone());
        }
    }
    let installed: BTreeSet<PathBuf> = payloads.iter().map(|(_, p)| p.clone()).collect();
    remove_stale(run_dir, &installed, &dirs)?;
    let mut skipped = Vec::new();
    level(run_dir, game_dir, Path::new(""), hide, &dirs, payloads, &mut skipped)?;
    let list: String = installed.iter().map(|p| format!("{}\n", p.display())).collect();
    fs::write(run_dir.join(INSTALLED), list).with_context(|| format!("writing {}", run_dir.join(INSTALLED).display()))?;
    Ok(skipped)
}

/// Files installed by the previous build (payloads, profile files), one path per line.
const INSTALLED: &str = ".wal-installed";

/// Removes what the previous build installed and this one does not (a profile file dropped
/// from the profile would otherwise stay, kept as a file of the game), then the real folders
/// no longer needed that hold nothing of the game's (links only): they become links again.
fn remove_stale(run_dir: &Path, installed: &BTreeSet<PathBuf>, dirs: &BTreeSet<PathBuf>) -> Result<()> {
    let Ok(list) = fs::read_to_string(run_dir.join(INSTALLED)) else { return Ok(()) };
    for rel in list.lines().filter(|l| !l.is_empty()).map(PathBuf::from) {
        if installed.contains(&rel) {
            continue;
        }
        if fs::symlink_metadata(run_dir.join(&rel)).is_ok_and(|m| m.is_file()) {
            fs::remove_file(run_dir.join(&rel))?;
            eprintln!("rundir: removed {}, no longer installed", rel.display());
        }
        // its folders, deepest first
        for dir in rel.ancestors().skip(1).filter(|d| !d.as_os_str().is_empty()) {
            let path = run_dir.join(dir);
            if dirs.contains(dir) || !fs::symlink_metadata(&path).is_ok_and(|m| m.is_dir()) || !links_only(&path)? {
                break;
            }
            fs::remove_dir_all(&path)?;
        }
    }
    Ok(())
}

/// The folder holds links and folders of links only.
fn links_only(dir: &Path) -> Result<bool> {
    for entry in fs::read_dir(dir)?.flatten() {
        let kind = entry.file_type()?;
        if !fsutil::is_link(&entry.path()) && !(kind.is_dir() && links_only(&entry.path())?) {
            return Ok(false);
        }
    }
    Ok(true)
}

fn level(run_dir: &Path, game_dir: &Path, rel: &Path, hide: &[String], dirs: &BTreeSet<PathBuf>, payloads: &[(&Path, PathBuf)], skipped: &mut Skipped) -> Result<()> {
    let children: Vec<&PathBuf> = dirs.iter().filter(|d| d.parent() == Some(rel)).collect();
    let mut level_hide = hide.to_vec();
    level_hide.extend(children.iter().filter_map(|d| d.file_name()).map(|n| n.to_string_lossy().into_owned()));
    let here: Vec<(&Path, &str)> = payloads
        .iter()
        .filter(|(_, p)| p.parent().unwrap_or(Path::new("")) == rel)
        .filter_map(|(src, p)| Some((*src, p.file_name()?.to_str()?)))
        .collect();
    let dst = run_dir.join(rel);
    // a real directory replaces a link left by a previous layout
    if fsutil::is_link(&dst) {
        fsutil::remove_link(&dst)?;
    }
    build_skipping(&dst, &game_dir.join(rel), &level_hide, &here, skipped)?;
    for child in children {
        level(run_dir, game_dir, child, hide, dirs, payloads, skipped)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {


    #[test]
    fn in_place_install_and_undo() {
        let root = tmp("inplace");
        let (game, upper, save) = (root.join("game"), root.join("upper"), root.join("save"));
        for d in [&game, &upper, &save] {
            fs::create_dir_all(d).unwrap();
        }
        fs::write(game.join("game.exe"), "exe").unwrap();
        fs::write(game.join("DDraw.dll"), "dgvoodoo").unwrap();
        fs::write(game.join("iDmacDrv32.dll"), "original").unwrap();
        let payload = root.join("wal_nesica.dll");
        fs::write(&payload, "payload").unwrap();
        let record = save.join(IN_PLACE_RECORD);
        install_in_place(&game, &["ddraw.dll".into(), "idmacdrv32.dll".into()], &[PathBuf::new()], &[(payload.as_path(), PathBuf::from("iDmacDrv32.dll"))], &record).unwrap();
        // hidden: deleted; the payload's name hidden too is installed, not hidden
        assert!(!game.join("DDraw.dll").exists());
        assert_eq!(fs::read_to_string(game.join("iDmacDrv32.dll")).unwrap(), "payload");
        assert_eq!(fs::read_to_string(&record).unwrap(), "hide\tDDraw.dll\nfile\tiDmacDrv32.dll\n");
        record_in_place(&record, Path::new("game.exe")).unwrap();
        // what the overlay kept in its upper folder (mount.exe's whiteout naming)
        fs::write(upper.join(".wh.DDraw.dll"), "").unwrap();
        fs::write(upper.join("idmacdrv32.dll"), "payload").unwrap();
        fs::write(upper.join("game.exe"), "patched").unwrap();
        fs::write(upper.join("save.dat"), "the game's own").unwrap();
        undo_in_place(&record, &upper).unwrap();
        let left: Vec<String> = fs::read_dir(&upper).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
        assert_eq!(left, vec!["save.dat".to_string()]);
        assert!(!record.exists());
        // nothing recorded: nothing to undo
        undo_in_place(&record, &upper).unwrap();
    }

    use super::*;

    const A: &str = LEGACY_DATA_DIRS[0];
    const B: &str = LEGACY_DATA_DIRS[1];

    fn tmp(name: &str) -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("wal-migrate-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn renames_and_merges_legacy_data() {
        let g = tmp("merge");
        fs::create_dir_all(g.join(A).join("sub")).unwrap();
        fs::write(g.join(A).join("save.bin"), "op").unwrap();
        fs::write(g.join(A).join("sub/a"), "a").unwrap();
        fs::create_dir_all(g.join(B).join("sub")).unwrap();
        fs::write(g.join(B).join("save.bin"), "tp").unwrap();
        fs::write(g.join(B).join("sub/b"), "b").unwrap();
        fs::write(g.join(B).join("news.png"), "n").unwrap();
        migrate_data_dir(&g, "WindowsLoader").unwrap();
        let w = g.join("WindowsLoader");
        assert_eq!(fs::read_to_string(w.join("save.bin")).unwrap(), "op");
        assert_eq!(fs::read_to_string(w.join("sub/a")).unwrap(), "a");
        assert_eq!(fs::read_to_string(w.join("sub/b")).unwrap(), "b");
        assert_eq!(fs::read_to_string(w.join("news.png")).unwrap(), "n");
        assert!(!g.join(A).exists());
        // the conflicting file stays in its legacy folder
        assert_eq!(fs::read_to_string(g.join(B).join("save.bin")).unwrap(), "tp");
        fs::remove_dir_all(&g).unwrap();
    }

    #[test]
    fn dropped_profile_file_removed() {
        let t = tmp("stale");
        let (game, run, src) = (t.join("game"), t.join("run"), t.join("Settings.sw"));
        fs::create_dir_all(game.join("Data/Loader")).unwrap();
        fs::write(game.join("Data/Loader/Settings.sw"), "game").unwrap();
        fs::write(game.join("game.exe"), "").unwrap();
        fs::write(&src, "profile").unwrap();
        let file = PathBuf::from("Data/Loader/Settings.sw");
        build_tree(&run, &game, &[], &[PathBuf::new()], &[(src.as_path(), file.clone())]).unwrap();
        assert_eq!(fs::read_to_string(run.join(&file)).unwrap(), "profile");
        assert!(!run.join("Data").is_symlink());
        build_tree(&run, &game, &[], &[PathBuf::new()], &[]).unwrap();
        assert_eq!(fs::read_to_string(run.join(&file)).unwrap(), "game");
        assert!(run.join("Data").is_symlink());
        fs::remove_dir_all(&t).unwrap();
    }

    #[test]
    fn profile_file_in_new_folder() {
        let t = tmp("newdir");
        let (game, run, src) = (t.join("game"), t.join("run"), t.join("effect.fx"));
        fs::create_dir_all(&game).unwrap();
        fs::write(game.join("game.exe"), "").unwrap();
        fs::write(&src, "fx").unwrap();
        let file = PathBuf::from("Shaders/Sub/effect.fx");
        build_tree(&run, &game, &[], &[PathBuf::new()], &[(src.as_path(), file.clone())]).unwrap();
        assert_eq!(fs::read_to_string(run.join(&file)).unwrap(), "fx");
        assert!(run.join("game.exe").is_symlink());
        fs::remove_dir_all(&t).unwrap();
    }

    #[test]
    fn empty_legacy_folder_removed() {
        let g = tmp("empty");
        fs::create_dir_all(g.join(A)).unwrap();
        fs::create_dir_all(g.join(B)).unwrap();
        fs::write(g.join(B).join("x"), "x").unwrap();
        migrate_data_dir(&g, "WindowsLoader").unwrap();
        assert_eq!(fs::read_to_string(g.join("WindowsLoader/x")).unwrap(), "x");
        assert!(!g.join(A).exists() && !g.join(B).exists());
        fs::remove_dir_all(&g).unwrap();
    }
}

/// Whether `exe` is a 64-bit (x86-64) PE executable.
pub fn is_pe64(exe: &Path) -> bool {
    let mut head = [0u8; 0x400];
    let Ok(n) = fs::File::open(exe).and_then(|mut f| std::io::Read::read(&mut f, &mut head)) else { return false };
    let pe = u32::from_le_bytes(head[0x3C..0x40].try_into().unwrap()) as usize;
    n >= pe + 6 && &head[pe..pe + 4] == b"PE\0\0" && u16::from_le_bytes([head[pe + 4], head[pe + 5]]) == 0x8664
}

/// Whether `dir` holds a `DDraw.dll` (any case).
pub fn ships_ddraw(dir: &Path) -> bool {
    let Ok(entries) = fs::read_dir(dir) else { return false };
    entries.flatten().any(|e| e.file_name().to_string_lossy().eq_ignore_ascii_case("ddraw.dll"))
}

/// The DLL names a PE file imports (import and delay-load tables), lowercase; empty when it is
/// not a PE file.
#[cfg_attr(unix, allow(dead_code))]
pub fn pe_imports(path: &Path) -> Vec<String> {
    let Ok(data) = fs::read(path) else { return Vec::new() };
    pe_imports_of(&data)
}

#[cfg_attr(unix, allow(dead_code))]
fn pe_imports_of(data: &[u8]) -> Vec<String> {
    let u16_at = |at: usize| data.get(at..at + 2).map(|b| u16::from_le_bytes([b[0], b[1]]) as usize);
    let u32_at = |at: usize| data.get(at..at + 4).map(|b| u32::from_le_bytes(b.try_into().unwrap()) as usize);
    let mut out = Vec::new();
    let Some(pe) = u32_at(0x3C) else { return out };
    if data.get(pe..pe + 4) != Some(b"PE\0\0") {
        return out;
    }
    let (Some(sections), Some(opt_size)) = (u16_at(pe + 6), u16_at(pe + 20)) else { return out };
    let opt = pe + 24;
    let dirs = match u16_at(opt) {
        Some(0x10b) => opt + 96,
        Some(0x20b) => opt + 112,
        _ => return out,
    };
    // (virtual address, virtual size, raw size, raw offset) of each section
    let table: Vec<(usize, usize, usize, usize)> = (0..sections)
        .filter_map(|i| {
            let at = opt + opt_size + i * 40;
            Some((u32_at(at + 12)?, u32_at(at + 8)?, u32_at(at + 16)?, u32_at(at + 20)?))
        })
        .collect();
    let offset = |rva: usize| {
        table.iter().find(|(va, vs, rs, _)| rva >= *va && rva < va + (*vs).max(*rs)).map(|(va, _, _, raw)| rva - va + raw)
    };
    let name_at = |rva: usize| -> Option<String> {
        let start = offset(rva)?;
        let end = start + data.get(start..)?.iter().take(260).position(|b| *b == 0)?;
        Some(String::from_utf8_lossy(&data[start..end]).to_ascii_lowercase())
    };
    // (directory index, descriptor size, name field offset)
    for (dir, size, name_field) in [(1usize, 20usize, 12usize), (13, 32, 4)] {
        let Some(mut at) = u32_at(dirs + dir * 8).filter(|r| *r != 0).and_then(offset) else { continue };
        for _ in 0..512 {
            match u32_at(at + name_field) {
                Some(rva) if rva != 0 => {
                    if let Some(name) = name_at(rva) {
                        out.push(name);
                    }
                }
                _ => break,
            }
            at += size;
        }
    }
    out.sort();
    out.dedup();
    out
}

/// Copies the PE executable `src` to `dst` (replacing the link) without the DYNAMIC_BASE flag:
/// Wine then maps it at its preferred base instead of relocating it.
pub fn copy_fixed_base(src: &Path, dst: &Path) -> Result<()> {
    let mut data = fs::read(src).with_context(|| format!("reading {}", src.display()))?;
    let pe = data.get(0x3C..0x40).map(|b| u32::from_le_bytes(b.try_into().unwrap()) as usize).context("not a PE file")?;
    // DllCharacteristics: optional header (PE + 24) + 70, same offset in PE32 and PE32+
    let at = pe + 24 + 70;
    if data.get(pe..pe + 4) != Some(b"PE\0\0") || data.len() < at + 2 {
        bail!("{}: not a PE file", src.display());
    }
    let flags = u16::from_le_bytes([data[at], data[at + 1]]) & !0x0040;
    data[at..at + 2].copy_from_slice(&flags.to_le_bytes());
    let _ = fs::remove_file(dst);
    fs::write(dst, data).with_context(|| format!("writing {}", dst.display()))?;
    eprintln!("launcher: {} loads at its preferred base", dst.display());
    Ok(())
}

/// Clears IMAGE_SCN_MEM_WRITE of the sections `names` (e.g. `.rdata`) in the run directory's
/// executable `dst`: a copy of `src`, or (`copied`) the copy another option made in this launch.
/// A copy left by a previous launch is never reused: it may be truncated (the box powered off
/// while writing it) or come from an older dump.
pub fn readonly_sections(src: &Path, dst: &Path, names: &[String], copied: bool) -> Result<()> {
    let mut data = fs::read(if copied { dst } else { src }).with_context(|| format!("reading {}", src.display()))?;
    let pe = data.get(0x3C..0x40).map(|b| u32::from_le_bytes(b.try_into().unwrap()) as usize).context("not a PE file")?;
    if data.get(pe..pe + 4) != Some(b"PE\0\0") || data.len() < pe + 24 {
        bail!("{}: not a PE file", src.display());
    }
    let count = u16::from_le_bytes([data[pe + 6], data[pe + 7]]) as usize;
    let optional = u16::from_le_bytes([data[pe + 20], data[pe + 21]]) as usize;
    let table = pe + 24 + optional;
    let mut changed = Vec::new();
    for i in 0..count {
        let at = table + 40 * i;
        let Some(header) = data.get(at..at + 40) else { break };
        let name = String::from_utf8_lossy(&header[..8]).trim_end_matches('\0').to_string();
        if names.iter().any(|n| *n == name) {
            let flags = u32::from_le_bytes(header[36..40].try_into().unwrap()) & !0x8000_0000;
            data[at + 36..at + 40].copy_from_slice(&flags.to_le_bytes());
            changed.push(name);
        }
    }
    let iat = add_iat_directory(&mut data, pe, table, count);
    let _ = fs::remove_file(dst);
    fs::write(dst, data).with_context(|| format!("writing {}", dst.display()))?;
    eprintln!("launcher: {} sections read-only: {}", dst.display(), changed.join(", "));
    if let Some((rva, size)) = iat {
        eprintln!("launcher: {} import address table directory {rva:#x} ({size:#x} bytes)", dst.display());
    }
    Ok(())
}

/// Sets the import address table directory (data directory 12) of a PE whose header has none,
/// from its import descriptors' thunk arrays. Windows' loader makes only that directory
/// writable while it binds the imports (Wine any thunk array): without it, the thunks of a
/// section made read-only ([`readonly_sections`]: the dumped Initial D / Transformers
/// executables) cannot be written, an access violation in ntdll before the entry point.
/// Returns the directory set.
fn add_iat_directory(data: &mut [u8], pe: usize, table: usize, count: usize) -> Option<(u32, u32)> {
    let u32_at = |data: &[u8], at: usize| data.get(at..at + 4).map(|b| u32::from_le_bytes(b.try_into().unwrap()));
    // data directories: PE32 optional header +96, PE32+ +112
    let magic = u16::from_le_bytes(data.get(pe + 24..pe + 26)?.try_into().unwrap());
    let (directories, thunk) = match magic {
        0x10B => (pe + 24 + 96, 4),
        0x20B => (pe + 24 + 112, 8),
        _ => return None,
    };
    if u32_at(data, directories + 12 * 8)? != 0 {
        return None;
    }
    let offset = |rva: u32| {
        (0..count).find_map(|i| {
            let at = table + 40 * i;
            let (size, va, raw_size, raw) = (u32_at(data, at + 8)?, u32_at(data, at + 12)?, u32_at(data, at + 16)?, u32_at(data, at + 20)?);
            (va <= rva && rva < va + size.max(raw_size)).then(|| (raw + rva - va) as usize)
        })
    };
    let imports = u32_at(data, directories + 8)?;
    let mut descriptor = offset(imports)?;
    let (mut start, mut end) = (u32::MAX, 0u32);
    // IMAGE_IMPORT_DESCRIPTOR: OriginalFirstThunk, TimeDateStamp, ForwarderChain, Name, FirstThunk
    while let (Some(name), Some(first)) = (u32_at(data, descriptor + 12), u32_at(data, descriptor + 16)) {
        if name == 0 && first == 0 {
            break;
        }
        let mut at = offset(first)?;
        let mut rva = first;
        while data.get(at..at + thunk)?.iter().any(|&b| b != 0) {
            at += thunk;
            rva += thunk as u32;
        }
        start = start.min(first);
        end = end.max(rva + thunk as u32);
        descriptor += 20;
    }
    if start >= end {
        return None;
    }
    let at = directories + 12 * 8;
    data[at..at + 4].copy_from_slice(&start.to_le_bytes());
    data[at + 4..at + 8].copy_from_slice(&(end - start).to_le_bytes());
    Some((start, end - start))
}

/// A copy of the dgVoodoo configuration `src` at `dst` (they may be the same file) with its
/// `OutputAPI` set to `api`: false (nothing written) when it has no such line.
pub fn copy_dgvoodoo_output(src: &Path, dst: &Path, api: &str) -> Result<bool> {
    let text = fs::read(src).with_context(|| format!("reading {}", src.display()))?;
    let Some(changed) = with_output_api(&String::from_utf8_lossy(&text), api) else {
        return Ok(false);
    };
    let _ = fs::remove_file(dst);
    fs::write(dst, changed).with_context(|| format!("writing {}", dst.display()))?;
    Ok(true)
}

/// The configuration `text` with its `OutputAPI` value replaced (the line's layout kept).
fn with_output_api(text: &str, api: &str) -> Option<String> {
    let mut found = false;
    let lines: Vec<String> = text
        .split_inclusive('\n')
        .map(|line| {
            let Some((key, _)) = line.split_once('=') else { return line.to_string() };
            if found || !key.trim().eq_ignore_ascii_case("OutputAPI") {
                return line.to_string();
            }
            found = true;
            let end = if line.ends_with("\r\n") { "\r\n" } else if line.ends_with('\n') { "\n" } else { "" };
            format!("{key}= {api}{end}")
        })
        .collect();
    found.then(|| lines.concat())
}

#[cfg(test)]
mod dgvoodoo_tests {
    #[test]
    fn output_api_replaced() {
        let conf = "Version = 0x275\r\n[General]\r\nOutputAPI                            = d3d11_fl11_0\r\nAdapters = all\r\n";
        assert_eq!(
            super::with_output_api(conf, "d3d12_fl11_0").unwrap(),
            "Version = 0x275\r\n[General]\r\nOutputAPI                            = d3d12_fl11_0\r\nAdapters = all\r\n"
        );
        assert_eq!(super::with_output_api("[General]\nAdapters = all\n", "d3d12_fl11_0"), None);
        let dir = std::env::temp_dir().join(format!("wal-dgvoodoo-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("dgVoodoo.conf");
        std::fs::write(&file, conf).unwrap();
        // in place: the run directory is the image's
        assert!(super::copy_dgvoodoo_output(&file, &file, "d3d12_fl11_0").unwrap());
        assert!(std::fs::read_to_string(&file).unwrap().contains("= d3d12_fl11_0\r\n"));
        std::fs::remove_dir_all(&dir).unwrap();
    }
}

/// Enables IMAGE_FILE_LARGE_ADDRESS_AWARE in a copy of a PE32 executable.
#[cfg_attr(unix, allow(dead_code))]
pub fn copy_large_address_aware(src: &Path, dst: &Path) -> Result<()> {
    copy_with_pe_flags(src, dst, true, false)
}

/// A copy of the executable `src` at `dst`: Large Address Aware (`laa`) and/or without the
/// NX_COMPAT flag (`dep_off`: no Data Execution Prevention, native Windows).
pub fn copy_with_pe_flags(src: &Path, dst: &Path, laa: bool, dep_off: bool) -> Result<()> {
    // read first: `dst` may be `src` itself (a game run in its mounted image)
    let mut exe = fs::read(src).with_context(|| format!("reading {}", src.display()))?;
    let _ = fs::remove_file(dst);
    if exe.len() < 0x40 || &exe[0..2] != b"MZ" {
        bail!("{} is not a PE executable", src.display());
    }
    let pe = u32::from_le_bytes(exe[0x3c..0x40].try_into().unwrap()) as usize;
    if pe + 24 > exe.len() || &exe[pe..pe + 4] != b"PE\0\0" {
        bail!("{} has an invalid PE header", src.display());
    }
    let magic = u16::from_le_bytes(exe[pe + 24..pe + 26].try_into().unwrap());
    if magic != 0x10b { bail!("{} is not a 32-bit PE executable", src.display()); }
    set_pe_flags(&mut exe, pe, laa, dep_off);
    fs::write(dst, exe).with_context(|| format!("patching the PE flags of {}", dst.display()))
}

/// The PE header at `pe`: Large Address Aware (Characteristics 0x20) set with `laa`,
/// NX_COMPAT (DllCharacteristics 0x100, optional header + 70) cleared with `dep_off`.
fn set_pe_flags(exe: &mut [u8], pe: usize, laa: bool, dep_off: bool) {
    if laa {
        let at = pe + 22;
        let flags = u16::from_le_bytes(exe[at..at + 2].try_into().unwrap()) | 0x20;
        exe[at..at + 2].copy_from_slice(&flags.to_le_bytes());
    }
    if dep_off && pe + 24 + 72 <= exe.len() {
        let at = pe + 24 + 70;
        let flags = u16::from_le_bytes(exe[at..at + 2].try_into().unwrap()) & !0x100;
        exe[at..at + 2].copy_from_slice(&flags.to_le_bytes());
    }
}

#[cfg(test)]
mod pe_flag_tests {
    #[test]
    fn nx_compat_cleared_large_address_set() {
        let pe = 0x40;
        let mut exe = vec![0u8; pe + 24 + 96];
        exe[pe + 24 + 70..pe + 24 + 72].copy_from_slice(&0x8140u16.to_le_bytes());
        super::set_pe_flags(&mut exe, pe, true, true);
        assert_eq!(u16::from_le_bytes([exe[pe + 22], exe[pe + 23]]), 0x20);
        assert_eq!(u16::from_le_bytes([exe[pe + 24 + 70], exe[pe + 24 + 71]]), 0x8040);
        let mut kept = vec![0u8; pe + 24 + 96];
        kept[pe + 24 + 70] = 0x40;
        kept[pe + 24 + 71] = 0x01;
        super::set_pe_flags(&mut kept, pe, false, false);
        assert_eq!(u16::from_le_bytes([kept[pe + 22], kept[pe + 23]]), 0);
        assert_eq!(u16::from_le_bytes([kept[pe + 24 + 70], kept[pe + 24 + 71]]), 0x140);
    }
}
