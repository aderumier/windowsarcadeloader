//! The profiles' winetricks verbs on Windows: the runtime DLLs Windows 10/11 lacks, taken out of
//! the same Microsoft downloads as on Linux (`wine/downloads.rs`) into the loader's own folder,
//! `runtimes/{x86,x64}`, which the launcher puts first in the game's `PATH`. Nothing is installed
//! in Windows nor written in the dumps. Windows searches `PATH` after its own folders, so only
//! DLLs it does not have are found there: the D3DX / D3DCompiler 42-43 family, `dmusic32`,
//! XACT's plain DLLs (X3DAudio, XAPOFX) and the Visual C++ 2010-2013 runtimes.
//!
//! XACT engines and XAudio2 2.0-2.7 are COM objects: the payload serves their classes from the
//! folder (`com_local.rs`), nothing registered. Verbs Windows itself covers (DirectSound,
//! DirectMusic, `gm.dls`, D3DCompiler 47, MFC 4.2, Windows Script, .NET 4.x) need nothing. Verbs
//! that only an installer sets up (side-by-side Visual C++ 2005/2008, PhysX, OpenAL) are reported
//! for the user to install.
//!
//! Each architecture's folder records the verbs done in `verbs.txt`.

use std::cell::RefCell;
use std::fs;
use std::path::PathBuf;
use std::rc::Rc;

use anyhow::{Context, Result, bail};

use super::cabinet;
use super::downloads::{self, DIRECTX_APR2006, DIRECTX_FEB2010, DIRECTX_JUN2010, Download, VCRUN2003, VCRUN2010, VCRUN2012, VCRUN2013};

pub const ARCHES: [&str; 2] = ["x86", "x64"];
const RECORD: &str = "verbs.txt";

/// LAV Filters (GPL DirectShow splitter and decoders on FFmpeg): the games' videos, created by
/// the payload from `runtimes/<arch>/lavfilters` (`WAL_LAVFILTERS`), never registered in Windows.
pub const LAVFILTERS: &str = "lavfilters";
/// DirectPlay (DirectX February 2010's `dxnt.cab`, 32-bit): Windows 10/11 registers its classes to
/// stubs asking to install the DirectPlay feature; the payload serves them from
/// `runtimes/x86/directplay` instead (`com_local.rs`).
pub const DIRECTPLAY: &str = "directplay";
const DIRECTPLAY_FILES: [&str; 8] = ["dplaysvr.exe", "dplayx.dll", "dpmodemx.dll", "dpnet.dll", "dpnhpast.dll", "dpnhupnp.dll", "dpnsvr.exe", "dpwsockx.dll"];
const LAVFILTERS_ZIP: [Download; 2] = [
    downloads::dl(
        "lavfilters",
        "https://github.com/Nevcairiel/LAVFilters/releases/download/0.83/LAVFilters-0.83-x86.zip",
        "8189505b593f25ff939f4a070135ec09f417d1d505012f79f43cbb247c7f21b2",
    ),
    downloads::dl(
        "lavfilters",
        "https://github.com/Nevcairiel/LAVFilters/releases/download/0.83/LAVFilters-0.83-x64.zip",
        "0126982f47157bb86a6dbb43c4f332f7f98beba9ad552c19b65f9db2e7d4f186",
    ),
];

/// What Windows needs for a verb.
#[derive(Debug, PartialEq, Eq)]
enum Kind {
    /// DLLs in the runtimes folder.
    Local,
    /// Part of Windows 10/11.
    Windows,
    /// An installer the user runs (what to install).
    Installer(&'static str),
}

/// The verbs whose DLLs a game imports (DLL names, lowercase): what Wine has built in and Windows
/// lacks, needed whatever the profile's verbs (Cars imports `xinput1_3.dll`).
pub fn verbs_for_imports(dlls: &[String]) -> Vec<String> {
    let mut verbs: Vec<String> = dlls
        .iter()
        .filter_map(|dll| {
            let stem = dll.strip_suffix(".dll")?;
            let verb = if downloads::jun2010_dll(stem) {
                stem
            } else if stem.starts_with("xinput1_") && stem != "xinput1_4" {
                "xinput"
            } else if stem.starts_with("x3daudio1_") || stem.starts_with("xapofx1_") || stem.starts_with("xaudio2_") && stem < "xaudio2_8" {
                "xact"
            } else {
                match stem {
                    "msvcr100" | "msvcp100" | "vcomp100" | "mfc100" | "mfc100u" => "vcrun2010",
                    "msvcr110" | "msvcp110" | "vcomp110" | "mfc110" | "mfc110u" => "vcrun2012",
                    "msvcr120" | "msvcp120" | "vcomp120" | "mfc120" | "mfc120u" => "vcrun2013",
                    "msvcr90" | "msvcp90" => "vcrun2008",
                    "msvcr80" | "msvcp80" => "vcrun2005",
                    "msvcr71" | "msvcp71" | "mfc71" => "vcrun2003",
                    "physxloader" => "physx",
                    "openal32" => "openal",
                    _ => return None,
                }
            };
            Some(verb.to_string())
        })
        .collect();
    verbs.sort();
    verbs.dedup();
    verbs
}

/// Whether the launcher provides `verb`'s DLLs in the runtimes folder.
pub fn local(verb: &str) -> bool {
    kind(verb) == Kind::Local
}

fn kind(verb: &str) -> Kind {
    if downloads::jun2010_dll(verb) || matches!(verb, "dmusic32" | "xact" | "xinput" | "lavfilters" | "directplay" | "vcrun2003" | "vcrun2010" | "vcrun2012" | "vcrun2013") {
        return Kind::Local;
    }
    match verb {
        "dsound" | "dmband" | "dmcompos" | "dmime" | "dmloader" | "dmscript" | "dmstyle" | "dmsynth" | "dmusic" | "dswave"
        | "dsdmo" | "gmdls" | "d3dcompiler_47" | "mfc42" | "wsh57" | "dotnet40" | "dotnet48" | "sourcehansans"
        | "fakejapanese" => Kind::Windows,
        "vcrun2005" => Kind::Installer("the Visual C++ 2005 redistributable"),
        "vcrun2008" => Kind::Installer("the Visual C++ 2008 redistributable"),
        "vcrun6" => Kind::Installer("the Visual C++ 6 runtime"),
        "vcrun2015" | "vcrun2017" | "vcrun2019" | "vcrun2022" => Kind::Installer("the Visual C++ 2015-2022 redistributable"),
        "physx" => Kind::Installer("NVIDIA PhysX System Software"),
        "openal" => Kind::Installer("OpenAL (oalinst.exe)"),
        "dotnet11" | "dotnet20" | "dotnet20sp2" | "dotnet35" => Kind::Installer(".NET Framework 3.5 (Windows feature, includes 2.0)"),
        _ => Kind::Installer("its runtime (no Windows rule for this verb)"),
    }
}

/// The runtimes folder of the loader and the downloads read.
pub struct Runtimes {
    dir: PathBuf,
    /// Downloaded file last read (the DirectX redistributables are 50-100 MB: one at a time).
    last: RefCell<Option<(PathBuf, Rc<Vec<u8>>)>>,
}

impl Runtimes {
    pub fn new(dir: PathBuf) -> Runtimes {
        Runtimes { dir, last: RefCell::new(None) }
    }

    fn read(&self, download: &Download) -> Result<Rc<Vec<u8>>> {
        let path = downloads::fetch_to(download, &self.dir.join("downloads"))?;
        if let Some((p, data)) = &*self.last.borrow()
            && *p == path
        {
            return Ok(data.clone());
        }
        let data = Rc::new(fs::read(&path).with_context(|| format!("reading {}", path.display()))?);
        *self.last.borrow_mut() = Some((path, data.clone()));
        Ok(data)
    }

    /// Whether `verb`'s DLLs for `arch` ("x86" / "x64") are in the folder.
    pub fn done(&self, verb: &str, arch: &str) -> bool {
        fs::read_to_string(self.dir.join(arch).join(RECORD)).unwrap_or_default().lines().any(|l| l.trim() == verb)
    }

    /// LAV Filters' folder for `arch`, when there.
    pub fn lavfilters(&self, arch: &str) -> Option<PathBuf> {
        let dir = self.dir.join(arch).join(LAVFILTERS);
        (self.done(LAVFILTERS, arch) && dir.join("LAVSplitter.ax").is_file()).then_some(dir)
    }

    /// `verb`'s DLLs for `arch` downloaded and taken out into the folder, recorded.
    pub fn install(&self, verb: &str, arch: &str) -> Result<()> {
        // folders of their own: LAV Filters, DirectPlay (Windows' own stub DLLs of the same names
        // stay first in the DLL search; the payload loads these itself)
        let dir = match verb {
            LAVFILTERS | DIRECTPLAY => self.dir.join(arch).join(verb),
            _ => self.dir.join(arch),
        };
        let files = self.files(verb, arch).with_context(|| format!("runtime {verb} ({arch})"))?;
        fs::create_dir_all(&dir).with_context(|| format!("creating {}", dir.display()))?;
        for (name, data) in &files {
            let path = dir.join(name);
            fs::write(&path, data).with_context(|| format!("writing {}", path.display()))?;
        }
        let record = self.dir.join(arch).join(RECORD);
        let mut list = fs::read_to_string(&record).unwrap_or_default();
        list.push_str(verb);
        list.push('\n');
        fs::write(&record, list)?;
        Ok(())
    }

    /// The verbs' DLLs for a 64-bit (`pe64`) or 32-bit game (the missing ones fetched, when the
    /// GUI did not at its start): the folder for its `PATH` when any. Verbs Windows cannot get
    /// that way are reported.
    pub fn prepare(&self, verbs: &[String], pe64: bool) -> Result<Option<PathBuf>> {
        let arch = if pe64 { "x64" } else { "x86" };
        let mut has_local = false;
        let mut missing = Vec::new();
        for verb in verbs {
            match kind(verb) {
                Kind::Windows => {}
                Kind::Installer(what) => {
                    if !installed(verb, pe64) {
                        missing.push(format!("{verb}: {what}"));
                    }
                }
                Kind::Local => {
                    has_local = true;
                    if !self.done(verb, arch) {
                        eprintln!("runtimes: {verb} ({arch}) into {}", self.dir.join(arch).display());
                        self.install(verb, arch)?;
                    }
                }
            }
        }
        if !missing.is_empty() {
            eprintln!("runtimes: install on this PC if the game needs them: {}", missing.join("; "));
        }
        Ok(has_local.then(|| self.dir.join(arch)))
    }

    /// A verb's DLLs for `arch` ("x86" / "x64"): (file name, contents).
    fn files(&self, verb: &str, arch: &str) -> Result<Vec<(String, Vec<u8>)>> {
        let x64 = arch == "x64";
        let files = match verb {
            v if downloads::jun2010_dll(v) => {
                let redist = self.read(&DIRECTX_JUN2010)?;
                let mut out = Vec::new();
                for (_, cab) in downloads::all(&redist, &format!("*{v}*{arch}*"), "directx_Jun2010_redist.exe")? {
                    out.extend(cabinet::extract(&cab, &format!("{v}.dll"))?);
                }
                out
            }
            "dmusic32" => {
                if x64 {
                    return Ok(Vec::new());
                }
                let cab = downloads::one(&self.read(&DIRECTX_APR2006)?, "directx.cab", "directx_apr2006_redist.exe")?;
                vec![("dmusic32.dll".into(), downloads::one(&cab, "dmusic32.dll", "DirectX.cab")?)]
            }
            "lavfilters" => {
                let zip = self.read(&LAVFILTERS_ZIP[x64 as usize])?;
                let mut archive = zip::ZipArchive::new(std::io::Cursor::new(&zip[..])).context("reading the LAV Filters zip")?;
                let mut out = Vec::new();
                for i in 0..archive.len() {
                    let mut entry = archive.by_index(i)?;
                    let name = entry.name()?.rsplit('/').next().unwrap_or_default().to_string();
                    let lower = name.to_ascii_lowercase();
                    if lower.ends_with(".dll") || lower.ends_with(".ax") || lower.ends_with(".manifest") {
                        let mut data = Vec::new();
                        std::io::Read::read_to_end(&mut entry, &mut data)?;
                        out.push((name, data));
                    }
                }
                out
            }
            "vcrun2003" => {
                // 32-bit only; BZEdit's NSIS installer read, never run (super::nsis)
                if x64 {
                    return Ok(Vec::new());
                }
                const DLLS: [&str; 3] = ["msvcr71.dll", "msvcp71.dll", "mfc71.dll"];
                super::nsis::solid_blocks(&self.read(&VCRUN2003)?)?
                    .into_iter()
                    .filter_map(|block| {
                        let name = super::nsis::pe_export_name(&block)?.to_ascii_lowercase();
                        DLLS.contains(&name.as_str()).then_some((name, block))
                    })
                    .collect()
            }
            "directplay" => {
                if x64 {
                    return Ok(Vec::new());
                }
                let cab = downloads::one(&self.read(&DIRECTX_FEB2010)?, "dxnt.cab", "directx_feb2010_redist.exe")?;
                DIRECTPLAY_FILES.iter().map(|f| Ok((f.to_string(), downloads::one(&cab, f, "dxnt.cab")?))).collect::<Result<Vec<_>>>()?
            }
            "xinput" => {
                let redist = self.read(&DIRECTX_JUN2010)?;
                let mut out = Vec::new();
                for (_, cab) in downloads::all(&redist, &format!("*_xinput_{arch}*"), "directx_Jun2010_redist.exe")? {
                    out.extend(cabinet::extract(&cab, "xinput*.dll")?);
                }
                out
            }
            "xact" => {
                let redist = self.read(&DIRECTX_JUN2010)?;
                let mut out = Vec::new();
                for cabs in ["*_xact_*", "*_x3daudio_*", "*_xaudio_*"] {
                    for (_, cab) in downloads::all(&redist, &format!("{cabs}{arch}*"), "directx_Jun2010_redist.exe")? {
                        for dlls in ["xactengine*.dll", "xaudio*.dll", "x3daudio*.dll", "xapofx*.dll"] {
                            out.extend(cabinet::extract(&cab, dlls)?);
                        }
                    }
                }
                out
            }
            "vcrun2010" | "vcrun2012" | "vcrun2013" => {
                let downloads = match verb {
                    "vcrun2010" => &VCRUN2010,
                    "vcrun2012" => &VCRUN2012,
                    _ => &VCRUN2013,
                };
                vcredist_dlls(&self.read(&downloads[x64 as usize])?, arch)
            }
            _ => bail!("no DLLs for {verb}"),
        };
        if files.is_empty() && !(matches!(verb, "dmusic32" | "directplay" | "vcrun2003") && x64) {
            bail!("no DLLs found for {verb} ({arch})");
        }
        // file names only (the cabinets' paths dropped)
        Ok(files.into_iter().map(|(path, data)| (path.rsplit('/').next().unwrap_or(&path).to_string(), data)).collect())
    }
}

/// Whether Windows already has an installer verb's runtime (only the missing ones reported).
fn installed(verb: &str, pe64: bool) -> bool {
    let windir = PathBuf::from(std::env::var_os("WINDIR").unwrap_or_else(|| "C:\\Windows".into()));
    // the game's DLL folder (a 32-bit game: SysWOW64)
    let system = windir.join(if pe64 { "System32" } else { "SysWOW64" });
    let has = |dll: &str| system.join(dll).is_file();
    // a side-by-side runtime: its publisher policy (any version maps the game's to the newest)
    let sxs = |policy: &str| {
        let prefix = format!("{}_{policy}", if pe64 { "amd64" } else { "x86" });
        fs::read_dir(windir.join("WinSxS").join("Manifests"))
            .map(|d| d.flatten().any(|e| e.file_name().to_string_lossy().to_ascii_lowercase().starts_with(&prefix)))
            .unwrap_or(false)
    };
    match verb {
        "vcrun2005" => sxs("policy.8.0.microsoft.vc80.crt"),
        "vcrun2008" => sxs("policy.9.0.microsoft.vc90.crt"),
        "vcrun2015" | "vcrun2017" | "vcrun2019" | "vcrun2022" => has("vcruntime140.dll") && has("msvcp140.dll"),
        "physx" => has("PhysXLoader.dll"),
        "openal" => has("OpenAL32.dll"),
        "vcrun6" => has("mfc42.dll"),
        _ => false,
    }
}

/// The DLLs of a Visual C++ 2010-2013 redistributable: its MSI cabinet (inside the installer's
/// own cabinet, or a Burn bundle's) names them `F_CENTRAL_<dll>_<arch>`.
fn vcredist_dlls(installer: &[u8], arch: &str) -> Vec<(String, Vec<u8>)> {
    let pattern = format!("f_central_*_{arch}");
    let suffix = format!("_{arch}");
    let dlls = |files: Vec<(String, Vec<u8>)>| -> Vec<(String, Vec<u8>)> {
        files
            .into_iter()
            .filter_map(|(path, data)| {
                let base = path.rsplit('/').next().unwrap_or(&path).to_string();
                let stem = base.strip_prefix("f_central_")?.strip_suffix(&suffix)?.to_string();
                Some((format!("{stem}.dll"), data))
            })
            .collect()
    };
    // the MSI cabinet directly found in the installer, else inside its cabinets
    let mut found = dlls(cabinet::extract(installer, &pattern).unwrap_or_default());
    if found.is_empty() {
        for (_, inner) in cabinet::extract(installer, "*").unwrap_or_default() {
            if inner.starts_with(b"MSCF") {
                found.extend(dlls(cabinet::extract(&inner, &pattern).unwrap_or_default()));
            }
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kinds() {
        assert_eq!(kind("d3dcompiler_43"), Kind::Local);
        assert_eq!(kind("d3dx9_36"), Kind::Local);
        assert_eq!(kind("dmusic"), Kind::Windows);
        assert!(matches!(kind("physx"), Kind::Installer(_)));
        assert_eq!(kind("xinput"), Kind::Local);
        let dlls: Vec<String> = ["xinput1_3.dll", "d3dx9_43.dll", "msvcr90.dll", "kernel32.dll", "xinput1_4.dll", "xaudio2_9.dll"].map(String::from).to_vec();
        assert_eq!(verbs_for_imports(&dlls), ["d3dx9_43", "vcrun2008", "xinput"]);
    }
}
