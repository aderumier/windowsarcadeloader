//! Known game executables (`systemprofiles/exe-index.yaml`): each game's executable (the file its
//! `<gameid>.windowsloader` names, a Linux loader game's `.linuxloader`: its ELF) with its size
//! and MD5, read from the game images (`arcade-loader exe-index <folder>...`). The frontend's
//! scan recognises a dump without its dump file from it, and writes the file.

use std::collections::BTreeSet;
use std::fs::File;
use std::io::{BufReader, Read};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use anyhow::{Context, Result};
use backhand::{FilesystemReader, InnerNode};
use md5::{Digest, Md5};
use serde::{Deserialize, Serialize};

use crate::config::{SYSTEM_PROFILES, is_dump_ext};
use crate::squashfs;

pub const FILE: &str = "exe-index.yaml";

/// A known game executable.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct Entry {
    /// Game id (the `.windowsloader` file's name, the profile's file name).
    pub game: String,
    /// Path relative to the dump root, `/` separated.
    pub exe: String,
    pub size: u64,
    pub md5: String,
    /// Games with the same executable (an engine's player): a file of this game's dump, path
    /// relative to the root (`/` separated) and size, that the others do not have.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub marker: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub marker_size: Option<u64>,
}

pub fn path(root: &Path) -> PathBuf {
    root.join(SYSTEM_PROFILES).join(FILE)
}

/// The index (empty when there is none).
pub fn load(root: &Path) -> Result<Vec<Entry>> {
    let path = path(root);
    if !path.exists() {
        return Ok(Vec::new());
    }
    let text = std::fs::read_to_string(&path).with_context(|| format!("reading {}", path.display()))?;
    let entries: Option<Vec<Entry>> = serde_yaml_ng::from_str(&text).with_context(|| format!("parsing {}", path.display()))?;
    Ok(entries.unwrap_or_default())
}

fn save(root: &Path, entries: &BTreeSet<Entry>) -> Result<()> {
    let path = path(root);
    let mut text = String::from(
        "# Known game executables: the file each game's <gameid>.windowsloader (a Linux loader game's\n\
         # .linuxloader: its ELF) names (path in the dump, size, MD5), read from the game images by\n\
         # `arcade-loader exe-index <folder>...`. The frontend's scan recognises a dump without\n\
         # its dump file from it.\n",
    );
    for e in entries {
        // one line per executable (flow mapping)
        text += &format!("- {{game: {}, exe: {}, size: {}, md5: {}", e.game, yaml_str(&e.exe), e.size, e.md5);
        if let (Some(m), Some(size)) = (&e.marker, e.marker_size) {
            text += &format!(", marker: {}, marker_size: {size}", yaml_str(m));
        }
        text += "}\n";
    }
    std::fs::write(&path, text).with_context(|| format!("writing {}", path.display()))
}

/// `s` as a YAML scalar (quoted when it has to be).
fn yaml_str(s: &str) -> String {
    let plain = !s.is_empty()
        && s.chars().all(|c| c.is_alphanumeric() || " ._-/()+&!'~".contains(c))
        && !s.starts_with([' ', '-', '\'', '!', '&'])
        && !s.ends_with(' ');
    if plain { s.to_string() } else { format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\"")) }
}

fn hex(digest: &[u8]) -> String {
    digest.iter().map(|b| format!("{b:02x}")).collect()
}

/// A game's executable checked against the index: the version the dump holds.
#[derive(Clone, Debug)]
pub struct Check {
    /// Path relative to the dump root, `/` separated.
    pub exe: String,
    pub size: u64,
    pub md5: String,
    /// The index's executables of the game (empty: a game not in the index).
    pub known: Vec<Entry>,
}

impl Check {
    /// A version of the index, or a game the index does not list.
    pub fn matches(&self) -> bool {
        self.known.is_empty() || self.known.iter().any(|e| e.md5 == self.md5)
    }

    /// The log line: the executable's size and MD5, and whether the index has them.
    pub fn line(&self) -> String {
        let verdict = if self.known.is_empty() {
            "not in the executable index".to_string()
        } else if self.matches() {
            "a known version".to_string()
        } else {
            format!("UNKNOWN version, known: {}", self.expected())
        };
        format!("{}: size {}, md5 {} ({verdict})", self.exe, self.size, self.md5)
    }

    /// The known versions: MD5 and size of each.
    pub fn expected(&self) -> String {
        self.known.iter().map(|e| format!("{} ({} bytes)", e.md5, e.size)).collect::<Vec<_>>().join(", ")
    }
}

fn check_entry(root: &Path, game: &str, found: Entry) -> Check {
    let game = game.rsplit('/').next().unwrap_or(game).to_ascii_lowercase();
    let known = load(root).unwrap_or_default().into_iter().filter(|e| e.game == game).collect();
    Check { exe: found.exe, size: found.size, md5: found.md5, known }
}

/// The executable `file` (`rel`: its path in the dump) of game `game` (id or slug) checked
/// against the index of the profiles root `root`.
pub fn check_file(root: &Path, game: &str, file: &Path, rel: &str) -> Result<Check> {
    let f = File::open(file).with_context(|| format!("opening {}", file.display()))?;
    let (md5, size) = md5_of(BufReader::new(f)).with_context(|| format!("reading {}", file.display()))?;
    Ok(check_entry(root, game, Entry { game: String::new(), exe: rel.to_string(), size, md5, marker: None, marker_size: None }))
}

/// The executable of a launch target (a dump file or a SquashFS image) of game `game` checked
/// against the index; `None` when the target names no executable of the game.
pub fn check_target(root: &Path, game: &str, target: &Path) -> Result<Option<Check>> {
    let slug = game.rsplit('/').next().unwrap_or(game).to_ascii_lowercase();
    let (entries, _) = if squashfs::is_image(target) { image_entries(target)? } else { folder_entry(target)? };
    Ok(entries.into_iter().find(|e| e.game == slug).map(|e| check_entry(root, game, e)))
}

/// MD5 and size of a stream.
fn md5_of(mut r: impl Read) -> std::io::Result<(String, u64)> {
    let mut h = Md5::new();
    let mut buf = vec![0u8; 1 << 20];
    let mut size = 0u64;
    loop {
        let n = r.read(&mut buf)?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
        size += n as u64;
    }
    Ok((hex(&h.finalize()), size))
}

/// The executable path of a `.windowsloader` file's text, `/` separated.
pub fn exe_line(text: &str) -> Option<String> {
    let line = text.lines().map(str::trim).find(|l| !l.is_empty() && !l.starts_with('#'))?;
    let parts: Vec<&str> = line.split(['/', '\\']).filter(|c| !c.is_empty() && *c != ".").collect();
    (!parts.is_empty() && !parts.contains(&"..")).then(|| parts.join("/"))
}

/// A dump's files: path relative to its root (`/` separated) and size.
type Listing = Vec<(String, u64)>;

/// The executables of an image's `.windowsloader` (`.linuxloader`) files, and the image's files.
fn image_entries(image: &Path) -> Result<(Vec<Entry>, Listing)> {
    let file = File::open(image).with_context(|| format!("opening {}", image.display()))?;
    let fs = FilesystemReader::from_reader(BufReader::new(file))
        .map_err(|e| anyhow::anyhow!("{}: not a SquashFS image ({e})", image.display()))?;
    let mut out = Vec::new();
    for df in squashfs::dump_files(image)? {
        let Some(exe) = exe_line(&df.exe) else { continue };
        let wanted = Path::new("/").join(&exe);
        // the path as written, else ignoring case (Windows paths)
        let node = fs.files().find(|n| n.fullpath == wanted).or_else(|| {
            let lower = wanted.to_string_lossy().to_lowercase();
            fs.files().find(|n| n.fullpath.to_string_lossy().to_lowercase() == lower)
        });
        let Some(InnerNode::File(f)) = node.map(|n| &n.inner) else {
            eprintln!("{}: {} not in the image", image.display(), exe);
            continue;
        };
        let real = node.unwrap().fullpath.strip_prefix("/").unwrap_or(Path::new("")).to_string_lossy().into_owned();
        let (md5, size) = md5_of(fs.file(f).reader()).with_context(|| format!("{}: reading {real}", image.display()))?;
        out.push(Entry { game: df.id.to_ascii_lowercase(), exe: real, size, md5, marker: None, marker_size: None });
    }
    let listing = if out.is_empty() {
        Vec::new()
    } else {
        fs.files()
            .filter_map(|n| match &n.inner {
                InnerNode::File(f) => Some((n.fullpath.strip_prefix("/").ok()?.to_string_lossy().into_owned(), f.file_len() as u64)),
                _ => None,
            })
            .collect()
    };
    Ok((out, listing))
}

/// The executable of a dump folder's `.windowsloader` file, and the folder's files.
fn folder_entry(file: &Path) -> Result<(Vec<Entry>, Listing)> {
    let text = std::fs::read_to_string(file).with_context(|| format!("reading {}", file.display()))?;
    let (Some(exe), Some(root)) = (exe_line(&text), file.parent()) else { return Ok(Default::default()) };
    let Ok(f) = File::open(root.join(&exe)) else { return Ok(Default::default()) };
    let (md5, size) = md5_of(BufReader::new(f))?;
    let game = file.file_stem().unwrap_or_default().to_string_lossy().to_ascii_lowercase();
    let mut listing = Vec::new();
    files(root, "", 8, &mut listing);
    let listing = listing.into_iter().map(|(rel, _, size)| (rel, size)).collect();
    Ok((vec![Entry { game, exe, size, md5, marker: None, marker_size: None }], listing))
}

fn find_sources(dir: &Path, depth: usize, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for e in entries.flatten() {
        let path = e.path();
        let Ok(kind) = e.file_type() else { continue };
        let ext = |x: &str| path.extension().is_some_and(|e| e.eq_ignore_ascii_case(x));
        if kind.is_file() && (path.extension().is_some_and(is_dump_ext) || ext(squashfs::EXT)) {
            out.push(path);
        } else if kind.is_dir() && depth > 0 {
            find_sources(&path, depth - 1, out);
        }
    }
}

/// `arcade-loader exe-index <folder or image>...`: the executables of the images and dump
/// folders under the folders (or of the images, dump files named) (games with a profile only) added to the index.
pub fn build(root: &Path, dirs: &[PathBuf]) -> Result<()> {
    let known: BTreeSet<String> = crate::config::game_ids(root)?
        .iter()
        .map(|id| id.rsplit('/').next().unwrap_or(id).to_ascii_lowercase())
        .collect();
    let mut sources = Vec::new();
    for d in dirs {
        // an image or a dump file itself, else a folder of them
        if d.is_file() {
            sources.push(d.clone());
        } else {
            find_sources(d, 4, &mut sources);
        }
    }
    sources.sort();
    let total = sources.len();
    let found: Mutex<Vec<(Entry, Listing)>> = Mutex::new(Vec::new());
    let next = Mutex::new(sources.into_iter().enumerate());
    // a few at once: the images are usually on a network share
    std::thread::scope(|s| {
        for _ in 0..4 {
            s.spawn(|| {
                loop {
                    let Some((i, src)) = next.lock().unwrap().next() else { return };
                    let is_image = src.extension().is_some_and(|e| e.eq_ignore_ascii_case(squashfs::EXT));
                    let r = if is_image { image_entries(&src) } else { folder_entry(&src) };
                    match r {
                        Ok((entries, listing)) => {
                            let entries: Vec<Entry> = entries.into_iter().filter(|e| known.contains(&e.game)).collect();
                            for e in &entries {
                                eprintln!("[{}/{total}] {}: {} {} ({})", i + 1, e.game, e.md5, e.exe, src.display());
                            }
                            let mut found = found.lock().unwrap();
                            found.extend(entries.into_iter().map(|e| (e, listing.clone())));
                        }
                        Err(e) => eprintln!("[{}/{total}] {e:#}", i + 1),
                    }
                }
            });
        }
    });
    let mut found = found.into_inner().unwrap();
    found.sort_by(|a, b| a.0.cmp(&b.0));
    found.dedup_by(|a, b| a.0 == b.0);
    add_markers(&mut found);
    let mut index: BTreeSet<Entry> = load(root)?.into_iter().collect();
    let before = index.len();
    // an executable read again replaces its entry (its marker)
    for (e, _) in found {
        index.retain(|o| !(o.game == e.game && o.exe == e.exe && o.md5 == e.md5));
        index.insert(e);
    }
    save(root, &index)?;
    for e in index.iter().filter(|e| e.marker.is_none() && index.iter().any(|o| o.md5 == e.md5 && o.game != e.game)) {
        eprintln!("{}: same executable as another game, no file tells them apart", e.game);
    }
    eprintln!("{}: {} executables ({} new)", path(root).display(), index.len(), index.len().saturating_sub(before));
    Ok(())
}

/// How likely a file is to be the same in every copy of the game (lower: more likely):
/// program and data files rather than settings, logs or saves, near the root.
fn marker_rank(path: &str) -> (u8, usize, usize) {
    let lower = path.to_lowercase();
    let ext = lower.rsplit_once('.').map(|(_, e)| e).unwrap_or("");
    let name = lower.rsplit('/').next().unwrap_or(&lower);
    // DLLs other loaders and wrappers put next to a game
    const WRAPPERS: &[&str] = &[
        "d3d8.dll", "d3d9.dll", "d3d10.dll", "d3d11.dll", "dxgi.dll", "ddraw.dll", "dinput.dll", "dinput8.dll", "dsound.dll",
        "winhttp.dll", "winmm.dll", "version.dll", "opengl32.dll", "xinput1_3.dll", "xinput1_4.dll", "iphlpapi.dll",
    ];
    let kind = if WRAPPERS.contains(&name) { 3 } else { match ext {
        "dll" | "exe" | "assets" | "resource" | "pak" | "dat" | "bin" | "pck" | "bnk" | "arc" | "cpk" | "afs" | "pac" => 0,
        "ini" | "cfg" | "log" | "txt" | "xml" | "json" | "sav" | "bak" | "tmp" | "db" | "reg" | "windowsloader" | "linuxloader" => 2,
        _ => 1,
    } };
    (kind, path.matches('/').count(), path.len())
}

/// Each entry sharing its executable with another game's: a file of its dump (path and size)
/// the other games' dumps do not have.
fn add_markers(found: &mut [(Entry, Listing)]) {
    let n = found.len();
    for i in 0..n {
        let others: Vec<usize> =
            (0..n).filter(|&j| j != i && found[j].0.md5 == found[i].0.md5 && found[j].0.game != found[i].0.game).collect();
        if others.is_empty() {
            continue;
        }
        let taken: BTreeSet<(String, u64)> =
            others.iter().flat_map(|&j| found[j].1.iter().map(|(p, s)| (p.to_lowercase(), *s))).collect();
        let best = found[i]
            .1
            .iter()
            .filter(|(p, s)| {
                let ext = p.rsplit_once('.').map(|(_, e)| e);
                *s > 0 && !ext.is_some_and(|e| is_dump_ext(e.as_ref())) && !taken.contains(&(p.to_lowercase(), *s))
            })
            .min_by_key(|(p, _)| marker_rank(p))
            .cloned();
        if let Some((p, s)) = best {
            found[i].0.marker = Some(p);
            found[i].0.marker_size = Some(s);
        }
    }
}

/// A dump recognised from its executable.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Found {
    /// The dump root: where its `.windowsloader` (`.linuxloader`) goes.
    pub root: PathBuf,
    /// The game id, or several: variants of one dump (no file tells them apart), the user
    /// chooses.
    pub games: Vec<String>,
    /// Path relative to the root, as on disk.
    pub exe: String,
}

/// Files under `dir` (relative paths, `/` separated) with their sizes, a few levels deep.
fn files(dir: &Path, rel: &str, depth: usize, out: &mut Vec<(String, PathBuf, u64)>) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for e in entries.flatten() {
        let Ok(kind) = e.file_type() else { continue };
        let name = e.file_name().to_string_lossy().into_owned();
        let r = if rel.is_empty() { name } else { format!("{rel}/{name}") };
        if kind.is_file() {
            if let Ok(m) = e.metadata() {
                out.push((r, e.path(), m.len()));
            }
        } else if kind.is_dir() && depth > 0 {
            files(&e.path(), &r, depth - 1, out);
        }
    }
}

/// A game recognised in a listing: the dump root (path relative to the listing's root, `/`
/// separated, empty: the root itself), the game ids (several: variants of one dump), the
/// executable relative to the dump root and the file's whole path in the listing.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Match {
    prefix: String,
    games: Vec<String>,
    exe: String,
    rel: String,
}

/// The games of a listing (path relative to its root, `/` separated, and size) recognised from
/// their executables: a file whose path ends with a known executable's (ignoring case), of its
/// size and MD5 (`md5` of a path of the listing; `None`: unreadable). Several games with the
/// same executable (the same engine's player): the one whose marker file is there, none when that
/// is not one game; variants of one dump (no markers): all of them, for the user to choose.
fn identify_listing(all: &[(String, u64)], mut md5: impl FnMut(&str) -> Option<String>, index: &[Entry]) -> Vec<Match> {
    let sizes: BTreeSet<u64> = index.iter().map(|e| e.size).collect();
    let sizes_by_path: std::collections::HashMap<String, u64> = all.iter().map(|(r, s)| (r.to_lowercase(), *s)).collect();
    let mut found: Vec<Match> = Vec::new();
    for (rel, size) in all {
        let size = *size;
        if !sizes.contains(&size) {
            continue;
        }
        let lower = rel.to_lowercase();
        let name = lower.rsplit('/').next().unwrap_or(&lower).to_string();
        let candidates: Vec<&Entry> = index
            .iter()
            .filter(|e| e.size == size && e.exe.to_lowercase().rsplit('/').next() == Some(name.as_str()))
            .filter(|e| {
                let exe = e.exe.to_lowercase();
                lower == exe || lower.ends_with(&format!("/{exe}"))
            })
            .collect();
        if candidates.is_empty() {
            continue;
        }
        let Some(md5) = md5(rel) else { continue };
        let mut games: Vec<&Entry> = candidates.into_iter().filter(|e| e.md5 == md5).collect();
        games.sort_by(|a, b| a.game.cmp(&b.game));
        games.dedup_by(|a, b| a.game == b.game);
        if games.len() > 1 {
            // the root's path in the listing, then each game's marker file
            let depth = games[0].exe.split('/').count();
            let parts: Vec<&str> = lower.split('/').collect();
            let prefix = parts[..parts.len() - depth].join("/");
            let has = |m: &str, size: u64| {
                let m = m.to_lowercase();
                let want = if prefix.is_empty() { m } else { format!("{prefix}/{m}") };
                sizes_by_path.get(&want) == Some(&size)
            };
            let marked: Vec<&Entry> = games
                .iter()
                .copied()
                .filter(|e| matches!((&e.marker, e.marker_size), (Some(m), Some(s)) if has(m, s)))
                .collect();
            if marked.len() == 1 {
                games = marked;
            } else if games.iter().any(|e| e.marker.is_some()) {
                games.clear();
            }
            // else variants of one dump (no file tells them apart): every one of them
        }
        let Some(first) = games.first() else { continue };
        // the dump root: the file's path without the executable's
        let depth = first.exe.split('/').count();
        let parts: Vec<&str> = rel.split('/').collect();
        let prefix = parts[..parts.len() - depth].join("/");
        let exe = parts[parts.len() - depth..].join("/");
        let games: Vec<String> = games.iter().map(|e| e.game.clone()).collect();
        if !found.iter().any(|f| f.prefix == prefix && f.games == games) {
            found.push(Match { prefix, games, exe, rel: rel.clone() });
        }
    }
    found
}

/// The games of a dump folder recognised from their executables (see [`identify_listing`]).
pub fn identify(dir: &Path, index: &[Entry]) -> Vec<Found> {
    let mut all = Vec::new();
    files(dir, "", 8, &mut all);
    let listing: Vec<(String, u64)> = all.iter().map(|(r, _, s)| (r.clone(), *s)).collect();
    let paths: std::collections::HashMap<&str, &PathBuf> = all.iter().map(|(r, p, _)| (r.as_str(), p)).collect();
    let md5 = |rel: &str| File::open(paths[rel]).map(BufReader::new).and_then(md5_of).ok().map(|(m, _)| m);
    identify_listing(&listing, md5, index)
        .into_iter()
        .map(|m| {
            let root = m.prefix.split('/').filter(|c| !c.is_empty()).fold(dir.to_path_buf(), |p, c| p.join(c));
            Found { root, games: m.games, exe: m.exe }
        })
        .collect()
}

/// The games of a SquashFS image without a dump file recognised from their executables (read
/// from the image, not mounted): `(game ids, executable path from the image's root, `/`
/// separated)` of each. The dump file goes at the image's root, so the path is the whole one.
pub fn identify_image(image: &Path, index: &[Entry]) -> Result<Vec<(Vec<String>, String)>> {
    let file = File::open(image).with_context(|| format!("opening {}", image.display()))?;
    let fs = FilesystemReader::from_reader(BufReader::new(file))
        .map_err(|e| anyhow::anyhow!("{}: not a SquashFS image ({e})", image.display()))?;
    let mut listing: Listing = Vec::new();
    let mut nodes = std::collections::HashMap::new();
    for n in fs.files() {
        if let InnerNode::File(f) = &n.inner {
            let Ok(rel) = n.fullpath.strip_prefix("/") else { continue };
            let rel = rel.to_string_lossy().replace('\\', "/");
            listing.push((rel.clone(), f.file_len() as u64));
            nodes.insert(rel, f);
        }
    }
    let md5 = |rel: &str| nodes.get(rel).and_then(|f| md5_of(fs.file(f).reader()).ok()).map(|(m, _)| m);
    Ok(identify_listing(&listing, md5, index).into_iter().map(|m| (m.games, m.rel)).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn markers() {
        let e = |game: &str| Entry { game: game.into(), exe: "game.exe".into(), size: 1, md5: "m".into(), marker: None, marker_size: None };
        let l = |files: &[(&str, u64)]| files.iter().map(|(p, s)| (p.to_string(), *s)).collect::<Listing>();
        let mut found = vec![
            (e("a"), l(&[("game.exe", 1), ("a.ini", 3), ("Data/x.dll", 10), ("Data/y.pak", 7)])),
            (e("b"), l(&[("game.exe", 1), ("data/y.pak", 7), ("data/x.dll", 11)])),
            (e("c"), l(&[("game.exe", 1), ("data/y.pak", 7), ("data/x.dll", 10), ("c.windowsloader", 9)])),
        ];
        add_markers(&mut found);
        // a: its ini only (x.dll 10 is c's too); b: x.dll of its size; c: nothing of its own
        assert_eq!((found[0].0.marker.as_deref(), found[0].0.marker_size), (Some("a.ini"), Some(3)));
        assert_eq!((found[1].0.marker.as_deref(), found[1].0.marker_size), (Some("data/x.dll"), Some(11)));
        assert_eq!(found[2].0.marker, None);
    }

    #[test]
    fn exe_lines() {
        assert_eq!(exe_line("# c\n\n bin\\Game.exe \n").as_deref(), Some("bin/Game.exe"));
        assert_eq!(exe_line("./a//b.exe").as_deref(), Some("a/b.exe"));
        assert_eq!(exe_line("../b.exe"), None);
        assert_eq!(exe_line("# only\n"), None);
    }

    #[test]
    fn yaml_round_trip() {
        let dir = std::env::temp_dir().join(format!("wal-exe-index-{}", std::process::id()));
        std::fs::create_dir_all(dir.join(SYSTEM_PROFILES)).unwrap();
        let entries: BTreeSet<Entry> = [
            Entry { game: "a".into(), exe: "bin/My Game.exe".into(), size: 3, md5: "x".into(), marker: Some("a b/c.dll".into()), marker_size: Some(9) },
            Entry { game: "b".into(), exe: "#odd: name, [1].exe".into(), size: 4, md5: "y".into(), marker: None, marker_size: None },
        ]
        .into_iter()
        .collect();
        save(&dir, &entries).unwrap();
        assert_eq!(load(&dir).unwrap(), entries.into_iter().collect::<Vec<_>>());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn identifies_nested_dump() {
        let dir = std::env::temp_dir().join(format!("wal-exe-identify-{}", std::process::id()));
        let game = dir.join("Some Game/extra");
        std::fs::create_dir_all(game.join("Bin")).unwrap();
        std::fs::write(game.join("Bin/Game.EXE"), b"hello").unwrap();
        std::fs::write(game.join("other.exe"), b"hello").unwrap();
        let (md5, size) = md5_of(&b"hello"[..]).unwrap();
        let index = vec![
            Entry { game: "game1".into(), exe: "bin/game.exe".into(), size, md5: md5.clone(), marker: None, marker_size: None },
            Entry { game: "game2".into(), exe: "bin/game.exe".into(), size, md5: "other".into(), marker: None, marker_size: None },
        ];
        let found = identify(&dir.join("Some Game"), &index);
        assert_eq!(found, vec![Found { root: game.clone(), games: vec!["game1".into()], exe: "Bin/Game.EXE".into() }]);
        // the same executable in two games without markers: variants of one dump, both
        let mut twice = index.clone();
        twice.push(Entry { game: "game3".into(), ..index[0].clone() });
        let both = identify(&dir, &twice);
        assert_eq!(both.len(), 1);
        assert_eq!(both[0].games, ["game1", "game3"]);
        // with markers, none there: not recognised
        twice[2].marker = Some("nothere.dll".into());
        twice[2].marker_size = Some(1);
        assert!(identify(&dir, &twice).is_empty());
        // told apart by their marker files
        std::fs::write(game.join("Bin/data.pak"), b"1234").unwrap();
        twice[0].marker = Some("bin/DATA.pak".into());
        twice[0].marker_size = Some(4);
        twice[2].marker = Some("bin/data.pak".into());
        twice[2].marker_size = Some(5);
        assert_eq!(identify(&dir, &twice), found);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn version_check() {
        let dir = std::env::temp_dir().join(format!("wal-exe-check-{}", std::process::id()));
        std::fs::create_dir_all(dir.join(SYSTEM_PROFILES)).unwrap();
        let exe = dir.join("game.exe");
        std::fs::write(&exe, b"abc").unwrap();
        // md5("abc")
        let abc = "900150983cd24fb0d6963f7d28e17f72";
        let index = |md5: &str| {
            let e = Entry { game: "g".into(), exe: "game.exe".into(), size: 3, md5: md5.into(), marker: None, marker_size: None };
            save(&dir, &[e].into_iter().collect()).unwrap();
        };
        index(abc);
        let c = check_file(&dir, "sys/g", &exe, "game.exe").unwrap();
        assert!(c.matches() && c.line().contains("a known version"), "{}", c.line());
        index("0123");
        let c = check_file(&dir, "sys/g", &exe, "game.exe").unwrap();
        assert!(!c.matches() && c.line().contains("UNKNOWN version, known: 0123 (3 bytes)"), "{}", c.line());
        // a game the index does not list: no warning
        let c = check_file(&dir, "sys/other", &exe, "game.exe").unwrap();
        assert!(c.matches() && c.known.is_empty());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// A real image of ./games (skipped without it): its executable a known version.
    #[test]
    fn version_check_image() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let image = root.join("games/adrenaline/Crazy Tower.squashfs");
        if !image.is_file() {
            return;
        }
        let c = check_target(&root, "adrenaline/crazy-tower", &image).unwrap().expect("crazy-tower's executable");
        assert!(c.matches() && !c.known.is_empty(), "{}", c.line());
        eprintln!("{}", c.line());
    }
}
