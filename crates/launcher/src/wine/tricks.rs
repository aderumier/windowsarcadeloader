//! The winetricks verbs of the profiles, installed by the launcher itself: no winetricks, no
//! cabextract / 7z / unzip on the machine (Batocera has none of them). Each verb does what
//! winetricks' `load_<verb>` does (same downloads, same checksums, same files, overrides and
//! registrations), with the cabinets and zips read in Rust (`cabinet.rs`, the zip crate).
//!
//! Downloads go to winetricks' cache (`$XDG_CACHE_HOME/winetricks/<package>/`, else
//! `~/.cache/winetricks`), so a cache filled by winetricks serves too; a download that fails
//! is tried once more from the Internet Archive, as winetricks does.
//!
//! The prefixes are 64-bit (WoW64 or classic): winetricks' `W_SYSTEM32_DLLS`, the 32-bit
//! DLLs, is `syswow64`, its `W_SYSTEM64_DLLS` is `system32`.

use std::cell::RefCell;
use std::collections::HashMap;
use std::fs;
use std::io::{Cursor, Read};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::rc::Rc;

use anyhow::{Context, Result, bail};
use sha2::{Digest, Sha256};

use super::{Wine, cabinet};

/// A file winetricks downloads: its cache package, URL, SHA-256 and file name (empty: the
/// URL's last part).
pub(super) struct Download {
    pub package: &'static str,
    pub url: &'static str,
    pub sha256: &'static str,
    pub file: &'static str,
}

impl Download {
    fn file_name(&self) -> &str {
        if self.file.is_empty() { self.url.rsplit('/').next().unwrap_or(self.url) } else { self.file }
    }
}

const fn dl(package: &'static str, url: &'static str, sha256: &'static str) -> Download {
    Download { package, url, sha256, file: "" }
}

const DIRECTX_FEB2010: Download = dl(
    "directx9",
    "https://files.holarse-linuxgaming.de/mirrors/microsoft/directx_feb2010_redist.exe",
    "f6d191e89a963d7cca34f169d30f49eab99c1ed3bb92da73ec43617caaa1e93f",
);
const DIRECTX_JUN2010: Download = dl(
    "directx9",
    "https://files.holarse-linuxgaming.de/mirrors/microsoft/directx_Jun2010_redist.exe",
    "8746ee1a84a083a90e37899d71d50d5c7c015e69688a466aa80447f011780c0d",
);
const DIRECTX_APR2006: Download = dl(
    "directx9",
    "https://web.archive.org/web/20100920035904/https://download.microsoft.com/download/3/9/7/3972f80c-5711-4e14-9483-959d48a2d03b/directx_apr2006_redist.exe",
    "dd8c3d401efe4561b67bd88475201b2f62f43cd23e4acc947bb34a659fa74952",
);
const D3DCOMPILER_47_32: Download = dl(
    "d3dcompiler_47",
    "https://raw.githubusercontent.com/mozilla/fxc2/master/dll/d3dcompiler_47_32.dll",
    "2ad0d4987fc4624566b190e747c9d95038443956ed816abfd1e2d389b5ec0851",
);
const D3DCOMPILER_47_64: Download = dl(
    "d3dcompiler_47",
    "https://raw.githubusercontent.com/mozilla/fxc2/master/dll/d3dcompiler_47.dll",
    "4432bbd1a390874f3f0a503d45cc48d346abc3a8c0213c289f4b615bf0ee84f3",
);
const VCRUN6: Download = dl(
    "vcrun6",
    "https://download.microsoft.com/download/vc60pro/Update/2/W9XNT4/EN-US/VC6RedistSetup_deu.exe",
    "c2eb91d9c4448d50e46a32fecbcc3b418706d002beab9b5f4981de552098cee7",
);
const VCRUN2003: Download = dl(
    "vcrun2003",
    "https://downloads.sourceforge.net/project/bzflag/bzedit%20win32/1.6.5/BZEditW32_1.6.5.exe",
    "84d1bda5dbf814742898a2e1c0e4bc793e9bc1fba4b7a93d59a7ef12bd0fd802",
);
const VCRUN2005: [Download; 2] = [
    dl(
        "vcrun2005",
        "https://download.microsoft.com/download/8/B/4/8B42259F-5D70-43F4-AC2E-4B208FD8D66A/vcredist_x86.EXE",
        "8648c5fc29c44b9112fe52f9a33f80e7fc42d10f3b5b42b2121542a13e44adfd",
    ),
    dl(
        "vcrun2005",
        "https://download.microsoft.com/download/8/B/4/8B42259F-5D70-43F4-AC2E-4B208FD8D66A/vcredist_x64.EXE",
        "4487570bd86e2e1aac29db2a1d0a91eb63361fcaac570808eb327cd4e0e2240d",
    ),
];
const VCRUN2008: [Download; 2] = [
    dl(
        "vcrun2008",
        "https://download.microsoft.com/download/5/D/8/5D8C65CB-C849-4025-8E95-C3966CAFD8AE/vcredist_x86.exe",
        "8742bcbf24ef328a72d2a27b693cc7071e38d3bb4b9b44dec42aa3d2c8d61d92",
    ),
    dl(
        "vcrun2008",
        "https://download.microsoft.com/download/5/D/8/5D8C65CB-C849-4025-8E95-C3966CAFD8AE/vcredist_x64.exe",
        "c5e273a4a16ab4d5471e91c7477719a2f45ddadb76c7f98a38fa5074a6838654",
    ),
];
const VCRUN2010: [Download; 2] = [
    dl(
        "vcrun2010",
        "https://download.microsoft.com/download/5/B/C/5BC5DBB3-652D-4DCE-B14A-475AB85EEF6E/vcredist_x86.exe",
        "31d32fa39d52cac9a765a43660431f7a127eee784b54b2f5e2af3e2b763a1af8",
    ),
    dl(
        "vcrun2010",
        "https://download.microsoft.com/download/A/8/0/A80747C3-41BD-45DF-B505-E9710D2744E0/vcredist_x64.exe",
        "2fddbc3aaaab784c16bc673c3bae5f80929d5b372810dbc28649283566d33255",
    ),
];
const VCRUN2012: [Download; 2] = [
    dl(
        "vcrun2012",
        "https://download.microsoft.com/download/1/6/B/16B06F60-3B20-4FF2-B699-5E9B7962F9AE/VSU_4/vcredist_x86.exe",
        "b924ad8062eaf4e70437c8be50fa612162795ff0839479546ce907ffa8d6e386",
    ),
    dl(
        "vcrun2012",
        "https://download.microsoft.com/download/1/6/B/16B06F60-3B20-4FF2-B699-5E9B7962F9AE/VSU_4/vcredist_x64.exe",
        "681be3e5ba9fd3da02c09d7e565adfa078640ed66a0d58583efad2c1e3cc4064",
    ),
];
const VCRUN2013: [Download; 2] = [
    dl(
        "vcrun2013",
        "https://download.microsoft.com/download/0/5/6/056dcda9-d667-4e27-8001-8a0c6971d6b1/vcredist_x86.exe",
        "89f4e593ea5541d1c53f983923124f9fd061a1c0c967339109e375c661573c17",
    ),
    dl(
        "vcrun2013",
        "https://download.microsoft.com/download/0/5/6/056dcda9-d667-4e27-8001-8a0c6971d6b1/vcredist_x64.exe",
        "20e2645b7cd5873b1fa3462b99a665ac8d6e14aae83ded9d875fea35ffdd7d7e",
    ),
];
const VCRUN2022: [Download; 2] = [
    dl("vcrun2022", "https://aka.ms/vs/17/release/vc_redist.x86.exe", "0c09f2611660441084ce0df425c51c11e147e6447963c3690f97e0b25c55ed64"),
    dl("vcrun2022", "https://aka.ms/vs/17/release/vc_redist.x64.exe", "cc0ff0eb1dc3f5188ae6300faef32bf5beeba4bdd6e8e445a9184072096b713b"),
];
const WSH57: Download = dl(
    "wsh57",
    "https://download.microsoft.com/download/4/4/d/44de8a9e-630d-4c10-9f17-b9b34d3f6417/scripten.exe",
    "63c781b9e50bfd55f10700eb70b5c571a9bedfd8d35af29f6a22a77550df5e7b",
);
const PHYSX: Download = dl(
    "physx",
    "https://us.download.nvidia.com/Windows/9.23.1019/PhysX_9.23.1019_SystemSoftware.exe",
    "9b42b84e881769d681e09f62a1b51532616b2e6a2d5d99d0ccae6eb5fbbc208c",
);
const OPENAL: Download =
    dl("openal", "https://www.openal.org/downloads/oalinst.zip", "d165bcb7628fd950d14847585468cc11943b2a1da92a59a839d397c68f9d4b06");
const SOURCEHANSANS: Download = dl(
    "sourcehansans",
    "https://github.com/adobe-fonts/source-han-sans/releases/download/2.004R/SourceHanSans.ttc.zip",
    "6f59118a9adda5a7fe4e9e6bb538309f7e1d3c5411f9a9d32af32a79501b7e4f",
);

const DOTNET40: Download = dl(
    "dotnet40",
    "https://download.microsoft.com/download/9/5/A/95A9616B-7A37-4AF6-BC36-D6EA96C8DAAE/dotNetFx40_Full_x86_x64.exe",
    "65e064258f2e418816b304f646ff9e87af101e4c9552ab064bb74d281c38659f",
);
const DOTNET48: Download = dl(
    "dotnet48",
    "https://download.visualstudio.microsoft.com/download/pr/7afca223-55d2-470a-8edc-6a1739ae3252/abd170b4b0ec15ad0222a809b761a036/ndp48-x86-x64-allos-enu.exe",
    "95889d6de3f2070c07790ad6cf2000d33d9a1bdfc6a381725ab82ab1c314fd53",
);

/// DirectMusic / DirectSound verbs of `dxnt.cab` (DirectX February 2010): the DLL native,
/// registered.
const DXNT_REGISTERED: [&str; 9] = ["dmband", "dmcompos", "dmime", "dmloader", "dmscript", "dmstyle", "dmsynth", "dmusic", "dswave"];
const DIRECTPLAY: [&str; 8] = ["dplaysvr.exe", "dplayx.dll", "dpmodemx.dll", "dpnet.dll", "dpnhpast.dll", "dpnhupnp.dll", "dpnsvr.exe", "dpwsockx.dll"];

/// Microsoft installers' exit codes that are a success (winetricks' `w_try_ms_installer`):
/// restart now / later, a newer version present.
const MS_INSTALLER_OK: [i32; 4] = [0, 105, 194, 236];

/// Whether the launcher installs `verb` itself.
pub fn known(verb: &str) -> bool {
    DXNT_REGISTERED.contains(&verb)
        || jun2010_dll(verb)
        || matches!(
            verb,
            "dsound"
                | "dsdmo"
                | "directplay"
                | "dmusic32"
                | "gmdls"
                | "xact"
                | "d3dcompiler_47"
                | "vcrun2003"
                | "vcrun2005"
                | "vcrun2008"
                | "vcrun2010"
                | "vcrun2012"
                | "vcrun2013"
                | "vcrun2022"
                | "mfc42"
                | "wsh57"
                | "physx"
                | "openal"
                | "sourcehansans"
                | "fakejapanese"
                | "dotnet11"
                | "dotnet40"
                | "dotnet48"
        )
}

/// The DLL verbs of the DirectX June 2010 redistributable (winetricks' `helper_d3dx9_xx` and
/// its d3dx10 / d3dx11 / d3dcompiler copies): x86 and x64 DLLs, native.
fn jun2010_dll(verb: &str) -> bool {
    let num = |p: &str| verb.strip_prefix(p).and_then(|n| n.parse::<u32>().ok());
    num("d3dx9_").is_some_and(|n| (24..=43).contains(&n))
        || num("d3dx10_").is_some_and(|n| (33..=43).contains(&n))
        || matches!(verb, "d3dx11_42" | "d3dx11_43" | "d3dcompiler_42" | "d3dcompiler_43")
}

fn cache_dir() -> Result<PathBuf> {
    Ok(std::env::var_os("XDG_CACHE_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".cache")))
        .context("no cache directory (HOME unset)")?
        .join("winetricks"))
}

pub(super) fn sha256_file(file: &Path) -> Result<String> {
    let mut hasher = Sha256::new();
    let mut f = fs::File::open(file).with_context(|| format!("reading {}", file.display()))?;
    std::io::copy(&mut f, &mut hasher)?;
    Ok(hasher.finalize().iter().map(|b| format!("{b:02x}")).collect())
}

/// `download`'s file in the cache: checked, else downloaded (then from the Internet Archive).
pub(super) fn fetch(download: &Download) -> Result<PathBuf> {
    let dir = cache_dir()?.join(download.package);
    let file = dir.join(download.file_name());
    if file.is_file() && sha256_file(&file)? == download.sha256 {
        return Ok(file);
    }
    fs::create_dir_all(&dir).with_context(|| format!("creating {}", dir.display()))?;
    let part = dir.join(format!("{}.part", download.file_name()));
    let archived = format!("https://web.archive.org/web/2000/{}", download.url);
    for url in [download.url, archived.as_str()] {
        eprintln!("wine: downloading {url}");
        let curl = Command::new("curl").args(["-fL", "--retry", "3", "-o"]).arg(&part).arg(url).status();
        let ok = match curl {
            Ok(s) => s.success(),
            Err(_) => Command::new("wget").arg("-O").arg(&part).arg(url).status().context("running curl / wget")?.success(),
        };
        if ok {
            let sum = sha256_file(&part)?;
            if sum == download.sha256 {
                fs::rename(&part, &file)?;
                return Ok(file);
            }
            eprintln!("wine: {url}: checksum {sum}, expected {}", download.sha256);
        }
        let _ = fs::remove_file(&part);
    }
    bail!("downloading {} failed (no internet? copy it to {})", download.url, file.display())
}

/// One run of verbs: the work directory and the archives already read.
pub(super) struct Tricks<'a> {
    wine: &'a Wine,
    /// Work directory, inside the prefix (installers see it as C:).
    work: PathBuf,
    /// Downloaded file last read (the DirectX redistributables are 50-110 MB: one at a time).
    last: RefCell<Option<(PathBuf, Rc<Vec<u8>>)>>,
    /// Cabinets taken out of an archive (`dxnt.cab`...), by archive and name.
    inner: RefCell<HashMap<(PathBuf, String), Rc<Vec<u8>>>>,
}

impl Drop for Tricks<'_> {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.work);
    }
}

impl<'a> Tricks<'a> {
    pub fn new(wine: &'a Wine) -> Tricks<'a> {
        let work = wine.prefix.join("drive_c/windows/temp/wal-tricks");
        Tricks { wine, work, last: RefCell::new(None), inner: RefCell::new(HashMap::new()) }
    }

    /// 32-bit DLL directory.
    fn sys32(&self) -> PathBuf {
        let wow = self.wine.syswow64();
        if wow.is_dir() { wow } else { self.wine.system32() }
    }

    /// 64-bit DLL directory (none in a 32-bit prefix).
    fn sys64(&self) -> Option<PathBuf> {
        self.wine.syswow64().is_dir().then(|| self.wine.system32())
    }

    fn work_dir(&self, sub: &str) -> Result<PathBuf> {
        let dir = self.work.join(sub);
        if dir.exists() {
            fs::remove_dir_all(&dir)?;
        }
        fs::create_dir_all(&dir)?;
        Ok(dir)
    }

    /// A downloaded file's contents.
    fn read(&self, download: &Download) -> Result<Rc<Vec<u8>>> {
        let path = fetch(download)?;
        if let Some((p, data)) = &*self.last.borrow()
            && *p == path
        {
            return Ok(data.clone());
        }
        let data = Rc::new(fs::read(&path).with_context(|| format!("reading {}", path.display()))?);
        *self.last.borrow_mut() = Some((path, data.clone()));
        Ok(data)
    }

    /// The single file `name` of a downloaded archive's cabinets (`dxnt.cab`...), kept.
    fn inner(&self, download: &Download, name: &str) -> Result<Rc<Vec<u8>>> {
        let key = (cache_dir()?.join(download.package).join(download.file_name()), name.to_string());
        if let Some(data) = self.inner.borrow().get(&key) {
            return Ok(data.clone());
        }
        let data = Rc::new(one(&self.read(download)?, name, download.file_name())?);
        self.inner.borrow_mut().insert(key, data.clone());
        Ok(data)
    }

    /// Writes files (a symbolic link in their place is replaced, never written through).
    fn write(&self, dir: &Path, files: &[(String, Vec<u8>)]) -> Result<()> {
        fs::create_dir_all(dir)?;
        for (name, data) in files {
            let path = dir.join(name);
            if let Some(parent) = path.parent() {
                fs::create_dir_all(parent)?;
            }
            if fs::symlink_metadata(&path).is_ok() {
                fs::remove_file(&path).with_context(|| format!("removing {}", path.display()))?;
            }
            fs::write(&path, data).with_context(|| format!("writing {}", path.display()))?;
        }
        Ok(())
    }

    /// `wine <program> <args>`, waited for, its status checked (`ms`: an installer's success
    /// codes too). No menu entries or desktop files on the host.
    fn run(&self, program: impl AsRef<std::ffi::OsStr>, args: &[&str], ms: bool) -> Result<()> {
        self.run_with(program, args, ms, &[])
    }

    /// `run` with more DLL overrides (`dll=mode`).
    fn run_with(&self, program: impl AsRef<std::ffi::OsStr>, args: &[&str], ms: bool, extra: &[&str]) -> Result<()> {
        let program = program.as_ref();
        let status = self
            .command(program, extra)
            .args(args)
            .status()
            .with_context(|| format!("running {}", program.to_string_lossy()))?;
        self.wine.wineserver("-w")?;
        let code = status.code().unwrap_or(-1);
        if code != 0 && !(ms && MS_INSTALLER_OK.contains(&code)) {
            bail!("{} {} failed: {status}", program.to_string_lossy(), args.join(" "));
        }
        Ok(())
    }

    /// `wine <program>` in the work directory, no menu entries or desktop files on the host.
    fn command(&self, program: &std::ffi::OsStr, extra: &[&str]) -> Command {
        let mut overrides = self.wine.overrides.clone();
        overrides.push("winemenubuilder.exe=".into());
        overrides.extend(extra.iter().map(|o| o.to_string()));
        let mut cmd = self.wine.command(program);
        cmd.env("WINEDLLOVERRIDES", overrides.join(";")).current_dir(&self.work);
        cmd
    }

    /// A wine program's standard output.
    fn output(&self, program: &str, args: &[&str]) -> Result<String> {
        let out = self.command(program.as_ref(), &[]).args(args).output().with_context(|| format!("running {program}"))?;
        self.wine.wineserver("-w")?;
        Ok(String::from_utf8_lossy(&out.stdout).replace('\r', ""))
    }

    /// `winecfg -v <version>` (winetricks' `w_set_winver`).
    fn set_winver(&self, version: &str) -> Result<()> {
        self.run("winecfg", &["-v", version], false)
    }

    fn regsvr32(&self, dlls: &[&str]) -> Result<()> {
        let mut args = vec!["/S"];
        args.extend_from_slice(dlls);
        self.run(r"C:\windows\syswow64\regsvr32.exe", &args, false)
    }

    /// Imports registry values in both views (winetricks' `w_try_regedit`): `(key, name,
    /// value)`, `value` None deletes it.
    fn reg(&self, values: &[(&str, &str, Option<&str>)]) -> Result<()> {
        let mut text = String::from("Windows Registry Editor Version 5.00\r\n");
        let mut key = "";
        for (k, name, value) in values {
            if *k != key {
                key = k;
                text.push_str(&format!("\r\n[{k}]\r\n"));
            }
            let quote = |s: &str| s.replace('\\', "\\\\").replace('"', "\\\"");
            match value {
                Some(v) => text.push_str(&format!("\"{}\"=\"{}\"\r\n", quote(name), quote(v))),
                None => text.push_str(&format!("\"{}\"=-\r\n", quote(name))),
            }
        }
        let file = self.work.join("tricks.reg");
        fs::create_dir_all(&self.work)?;
        let mut bytes = vec![0xff, 0xfe];
        bytes.extend(text.encode_utf16().flat_map(|u| u.to_le_bytes()));
        fs::write(&file, bytes)?;
        let path = self.wine.windows_path(&file);
        self.run(r"C:\windows\regedit.exe", &["/S", &path], false)?;
        if self.sys64().is_some() {
            self.run(r"C:\windows\syswow64\regedit.exe", &["/S", &path], false)?;
        }
        Ok(())
    }

    /// `w_override_dlls <mode> <dlls>`: `*<dll>` keys of `HKCU\Software\Wine\DllOverrides`.
    fn overrides(&self, mode: &str, dlls: &[&str]) -> Result<()> {
        let names: Vec<String> = dlls.iter().map(|d| format!("*{d}")).collect();
        let values: Vec<(&str, &str, Option<&str>)> =
            names.iter().map(|n| (r"HKEY_CURRENT_USER\Software\Wine\DllOverrides", n.as_str(), Some(mode))).collect();
        self.reg(&values)
    }

    /// Installs `verb`; false: an unknown verb (`known`).
    pub fn install(&self, verb: &str) -> Result<bool> {
        if !known(verb) {
            return Ok(false);
        }
        fs::create_dir_all(&self.work)?;
        let sys32 = self.sys32();
        let sys64 = self.sys64();
        match verb {
            v if DXNT_REGISTERED.contains(&v) => {
                let dll = format!("{v}.dll");
                self.write(&sys32, &self.dxnt(&[&dll])?)?;
                self.overrides("native", &[v])?;
                self.regsvr32(&[&dll])?;
            }
            "dsound" => {
                // native dsound exports no DllRegisterServer
                self.write(&sys32, &self.dxnt(&["dsound.dll"])?)?;
                self.overrides("native,builtin", &["dsound"])?;
            }
            "dsdmo" => {
                self.write(&sys32, &self.dxnt(&["dsdmo.dll", "dsdmoprp.dll"])?)?;
                self.regsvr32(&["dsdmo.dll", "dsdmoprp.dll"])?;
            }
            "directplay" => {
                self.write(&sys32, &self.dxnt(&DIRECTPLAY)?)?;
                let dlls: Vec<&str> = DIRECTPLAY.iter().map(|f| f.trim_end_matches(".dll")).collect();
                self.overrides("native", &dlls)?;
                self.regsvr32(&["dplayx.dll", "dpnet.dll", "dpnhpast.dll", "dpnhupnp.dll"])?;
            }
            "dmusic32" => {
                let cab = self.inner(&DIRECTX_APR2006, "directx.cab")?;
                self.write(&sys32, &[("dmusic32.dll".into(), one(&cab, "dmusic32.dll", "DirectX.cab")?)])?;
                self.overrides("native", &["dmusic32"])?;
            }
            "gmdls" => {
                let cab = self.inner(&DIRECTX_APR2006, "directx.cab")?;
                let dls = one(&cab, "gm16.dls", "DirectX.cab")?;
                let drivers = sys32.join("drivers");
                self.write(&drivers, &[("gm.dls".into(), dls)])?;
                if let Some(sys64) = &sys64 {
                    let link = sys64.join("drivers/gm.dls");
                    fs::create_dir_all(sys64.join("drivers"))?;
                    if fs::symlink_metadata(&link).is_ok() {
                        fs::remove_file(&link)?;
                    }
                    // relative: winetricks' absolute link pointed into the prefix it was
                    // built in, dangling once the prefix archive was unpacked elsewhere
                    std::os::unix::fs::symlink("../../syswow64/drivers/gm.dls", &link)?;
                }
            }
            v if jun2010_dll(v) => {
                let dll = format!("{v}.dll");
                self.write(&sys32, &self.jun2010(&format!("*{v}*x86*"), &dll)?)?;
                if let Some(sys64) = &sys64 {
                    self.write(sys64, &self.jun2010(&format!("*{v}*x64*"), &dll)?)?;
                }
                self.overrides("native", &[v])?;
            }
            "xact" => self.xact(&sys32)?,
            "d3dcompiler_47" => {
                self.write(&sys32, &[("d3dcompiler_47.dll".into(), fs::read(fetch(&D3DCOMPILER_47_32)?)?)])?;
                if let Some(sys64) = &sys64 {
                    self.write(sys64, &[("d3dcompiler_47.dll".into(), fs::read(fetch(&D3DCOMPILER_47_64)?)?)])?;
                }
                self.overrides("native", &["d3dcompiler_47"])?;
            }
            "vcrun2003" => self.vcrun2003(&sys32)?,
            "vcrun2005" | "vcrun2008" | "vcrun2010" | "vcrun2012" | "vcrun2013" | "vcrun2022" => self.vcrun(verb, &sys32, sys64.as_deref())?,
            "mfc42" => {
                let vcredist = self.vcrun6_vcredist()?;
                self.write(&sys32, &all(&vcredist, "mfc42*.dll", "vcredist.exe")?)?;
            }
            "wsh57" => {
                self.write(&sys32, &all(&self.read(&WSH57)?, "*", "scripten.exe")?)?;
                self.overrides("native,builtin", &["jscript", "scrrun", "vbscript", "cscript.exe", "wscript.exe"])?;
                self.regsvr32(&["dispex.dll", "jscript.dll", "scrobj.dll", "scrrun.dll", "vbscript.dll", "wshcon.dll", "wshext.dll"])?;
            }
            "physx" => {
                let apex = self.wine.prefix.join("drive_c/Program Files (x86)/NVIDIA Corporation/PhysX/Engine/86C5F4F22ECD/APEX_Particles_x64.dll");
                if apex.is_file() && sha256_file(&apex)? == "10bc05958e874739064d1acaf7720a9bb4f5bdc0f219e6aeb6ece6f202d194a1" {
                    eprintln!("wine: physx already installed");
                } else {
                    self.run(fetch(&PHYSX)?, &["/s"], false)?;
                }
            }
            "openal" => {
                let dir = self.work_dir("openal")?;
                let files = unzip(&fs::read(fetch(&OPENAL)?)?, "oalinst.exe")?;
                self.write(&dir, &files)?;
                self.run(self.wine.windows_path(&dir.join("oalinst.exe")), &["/silent"], false)?;
            }
            "sourcehansans" => self.sourcehansans()?,
            "fakejapanese" => {
                self.sourcehansans()?;
                const ALIASES: [&str; 18] = [
                    "Meiryo", "Meiryo UI", "MS Gothic", "MS PGothic", "MS Mincho", "MS PMincho", "MS UI Gothic",
                    "UD Digi KyoKasho N-R", "UD Digi KyoKasho NK-R", "UD Digi KyoKasho NP-R", "Yu Gothic", "Yu Gothic UI",
                    "Yu Mincho", "メイリオ", "ＭＳ ゴシック", "ＭＳ Ｐゴシック", "ＭＳ 明朝", "ＭＳ Ｐ明朝",
                ];
                let values: Vec<(&str, &str, Option<&str>)> = ALIASES
                    .iter()
                    .map(|a| (r"HKEY_CURRENT_USER\Software\Wine\Fonts\Replacements", *a, Some("Source Han Sans")))
                    .collect();
                self.reg(&values)?;
            }
            "dotnet11" => self.wine.install_dotnet11()?,
            "dotnet40" => self.dotnet40()?,
            "dotnet48" => self.dotnet48()?,
            _ => unreachable!("known() lists {verb}"),
        }
        self.wine.wineserver("-w")?;
        Ok(true)
    }

    /// Wine Mono uninstalled, its registry keys and `mscoree.dll` removed (winetricks'
    /// `remove_mono internal`): the framework's installer would see a .NET 4 already there.
    /// The launcher's prefixes are made without Wine Mono (wineboot with mscoree disabled), so
    /// usually nothing to do.
    fn remove_mono(&self) -> Result<()> {
        let list = self.output("uninstaller", &["--list"])?;
        let mut found = false;
        for desc in ["Wine Mono Windows Support", "Wine Mono Runtime", "Wine Mono"] {
            for line in list.lines().filter(|l| l.contains(desc)) {
                let uuid = line.split('|').next().unwrap_or_default().trim();
                if !uuid.is_empty() {
                    eprintln!("wine: removing {desc}");
                    self.run("uninstaller", &["--remove", uuid], false)?;
                    found = true;
                }
            }
        }
        if found {
            for key in [r"HKLM\Software\Microsoft\NET Framework Setup\NDP\v3.5", r"HKLM\Software\Microsoft\NET Framework Setup\NDP\v4"] {
                let _ = self.run("reg", &["delete", key, "/f"], false);
            }
            for dir in [Some(self.sys32()), self.sys64()].into_iter().flatten() {
                let mscoree = dir.join("mscoree.dll");
                if fs::read(&mscoree).is_ok_and(|d| d.windows(19).any(|w| w == b"WINE_MONO_OVERRIDES")) {
                    fs::remove_file(&mscoree)?;
                }
            }
        }
        Ok(())
    }

    /// .NET Framework 4.0 (winetricks' `load_dotnet40`), installed as Windows XP, the Windows
    /// version put back after. Its queued native images are not compiled: winetricks' quoted
    /// `"${W_NGEN_CMD}"` names no program, its ngen never ran.
    fn dotnet40(&self) -> Result<()> {
        let installer = fetch(&DOTNET40)?;
        self.remove_mono()?;
        let winver = self.output("winecfg", &["/v"])?.trim().to_string();
        self.set_winver(if self.sys64().is_some() { "winxp64" } else { "winxp" })?;
        self.run_with(&installer, &["/q", "/c:install.exe /q"], true, &["fusion=b"])?;
        self.overrides("native", &["mscoree"])?;
        let ndp = r"HKLM\Software\Microsoft\NET Framework Setup\NDP\v4\Full";
        self.run("reg", &["add", ndp, "/v", "Install", "/t", "REG_DWORD", "/d", "0001", "/f"], false)?;
        self.run("reg", &["add", ndp, "/v", "Version", "/t", "REG_SZ", "/d", "4.0.30319", "/f"], false)?;
        self.run("reg", &["add", r"HKLM\Software\Microsoft\.NETFramework", "/v", "OnlyUseLatestCLR", "/t", "REG_DWORD", "/d", "0001", "/f"], false)?;
        if self.sys64().is_some() {
            self.run(
                "reg",
                &["add", r"HKLM\Software\Wow6432Node\.NETFramework", "/v", "OnlyUseLatestCLR", "/t", "REG_DWORD", "/d", "0001", "/f"],
                false,
            )?;
        }
        self.set_winver(if winver.is_empty() { "win10" } else { &winver })
    }

    /// .NET Framework 4.8 (winetricks' `load_dotnet48`): 4.0 first, then 4.8's installer as
    /// Windows 7, which stays the prefix's version (as winetricks leaves it).
    fn dotnet48(&self) -> Result<()> {
        let installer = fetch(&DOTNET48)?;
        self.remove_mono()?;
        self.dotnet40()?;
        self.set_winver("win7")?;
        self.run_with(&installer, &["/sfxlang:1027", "/q", "/norestart"], true, &["fusion=b"])?;
        self.overrides("native", &["mscoree"])?;
        fs::write(self.wine.prefix.join("drive_c/windows/dotnet48.installed.workaround"), "")?;
        Ok(())
    }

    /// Files of `dxnt.cab` (DirectX February 2010).
    fn dxnt(&self, names: &[&str]) -> Result<Vec<(String, Vec<u8>)>> {
        let cab = self.inner(&DIRECTX_FEB2010, "dxnt.cab")?;
        names.iter().map(|n| Ok((n.to_string(), one(&cab, n, "dxnt.cab")?))).collect()
    }

    /// `file` from the DirectX June 2010 cabinets named `cabs`.
    fn jun2010(&self, cabs: &str, file: &str) -> Result<Vec<(String, Vec<u8>)>> {
        let redist = self.read(&DIRECTX_JUN2010)?;
        let mut out = Vec::new();
        for (name, cab) in all(&redist, cabs, "directx_Jun2010_redist.exe")? {
            out.extend(cabinet::extract(&cab, file).with_context(|| format!("reading {name}"))?);
        }
        if out.is_empty() {
            bail!("no {file} in the DirectX June 2010 cabinets {cabs}");
        }
        Ok(out)
    }

    /// XAudio2, X3DAudio, XAPOFX and XACT: 32-bit only (winetricks: the 64-bit ones are broken
    /// in Wine).
    fn xact(&self, sys32: &Path) -> Result<()> {
        let redist = self.read(&DIRECTX_JUN2010)?;
        let mut files = Vec::new();
        for cabs in ["*_xact_*x86*", "*_x3daudio_*x86*", "*_xaudio_*x86*"] {
            for (_, cab) in all(&redist, cabs, "directx_Jun2010_redist.exe")? {
                for dlls in ["xactengine*.dll", "xaudio*.dll", "x3daudio*.dll", "xapofx*.dll"] {
                    files.extend(cabinet::extract(&cab, dlls)?);
                }
            }
        }
        self.write(sys32, &files)?;
        let mut dlls: Vec<String> = (0..8).map(|i| format!("xaudio2_{i}")).collect();
        dlls.extend((0..8).map(|i| format!("x3daudio1_{i}")));
        dlls.extend((1..6).map(|i| format!("xapofx1_{i}")));
        dlls.extend((0..11).map(|i| format!("xactengine2_{i}")));
        dlls.extend((0..8).map(|i| format!("xactengine3_{i}")));
        self.overrides("native,builtin", &dlls.iter().map(String::as_str).collect::<Vec<_>>())?;
        let mut register: Vec<String> = files.iter().map(|(n, _)| n.clone()).filter(|n| n.starts_with("xactengine")).collect();
        register.sort();
        register.dedup();
        register.extend((0..8).map(|i| format!("xaudio2_{i}")));
        self.regsvr32(&register.iter().map(String::as_str).collect::<Vec<_>>())
    }

    /// MFC 7.1 and its C runtime, from BZEdit's NSIS installer (winetricks takes them out with
    /// 7z): installed silently in the work directory, the three DLLs copied.
    fn vcrun2003(&self, sys32: &Path) -> Result<()> {
        let dir = self.work_dir("bzedit")?;
        let target = format!("/D={}", self.wine.windows_path(&dir));
        self.run(fetch(&VCRUN2003)?, &["/S", &target], false)?;
        let mut files = Vec::new();
        for dll in ["mfc71.dll", "msvcp71.dll", "msvcr71.dll"] {
            let path = dir.join(dll);
            files.push((dll.to_string(), fs::read(&path).with_context(|| format!("vcrun2003: {} not installed", path.display()))?));
        }
        self.write(sys32, &files)?;
        // BZEdit's own traces: its keys (32-bit view) and Start Menu folder
        for key in [
            r"HKLM\Software\BZEdit1.6.5",
            r"HKLM\Software\Microsoft\Windows\CurrentVersion\Uninstall\BZEdit1.6.5",
            r"HKLM\Software\Microsoft\Windows\CurrentVersion\Uninstall\BZFEdit1.6.5",
        ] {
            let _ = self.run(r"C:\windows\syswow64\reg.exe", &["delete", key, "/f"], false);
        }
        if let Ok(users) = fs::read_dir(self.wine.prefix.join("drive_c/users")) {
            for user in users.flatten() {
                let _ = fs::remove_dir_all(user.path().join("AppData/Roaming/Microsoft/Windows/Start Menu/Programs/BZEdit1.6.5"));
            }
        }
        Ok(())
    }

    /// The Visual C++ runtimes: their installers, x86 then x64, with winetricks' overrides and
    /// its fixes.
    fn vcrun(&self, verb: &str, sys32: &Path, sys64: Option<&Path>) -> Result<()> {
        let (downloads, dlls, dlls64): (&[Download; 2], &[&str], &[&str]) = match verb {
            "vcrun2005" => (&VCRUN2005, &["atl80", "msvcm80", "msvcp80", "msvcr80", "vcomp"], &[]),
            "vcrun2008" => (&VCRUN2008, &["atl90", "msvcm90", "msvcp90", "msvcr90", "vcomp90"], &[]),
            "vcrun2010" => (&VCRUN2010, &["msvcp100", "msvcr100", "vcomp100", "atl100"], &[]),
            "vcrun2012" => (&VCRUN2012, &["atl110", "msvcp110", "msvcr110", "vcomp110"], &[]),
            "vcrun2013" => (&VCRUN2013, &["atl120", "msvcp120", "msvcr120", "vcomp120"], &[]),
            _ => (
                &VCRUN2022,
                &[
                    "concrt140", "msvcp140", "msvcp140_1", "msvcp140_2", "msvcp140_atomic_wait", "msvcp140_codecvt_ids",
                    "vcamp140", "vccorlib140", "vcomp140", "vcruntime140",
                ],
                // only shipped on x64
                &["vcruntime140_1"],
            ),
        };
        // the manifests of Wine's own copies, which the runtimes' would lose to
        let manifests: &[&str] = match verb {
            "vcrun2005" => &[
                "amd64_microsoft.vc80.atl_1fc8b3b9a1e18e3b_8.0.50727.4053_none_deadbeef.manifest",
                "amd64_microsoft.vc80.crt_1fc8b3b9a1e18e3b_8.0.50727.4053_none_deadbeef.manifest",
                "x86_microsoft.vc80.atl_1fc8b3b9a1e18e3b_8.0.50727.4053_none_deadbeef.manifest",
                "x86_microsoft.vc80.crt_1fc8b3b9a1e18e3b_8.0.50727.4053_none_deadbeef.manifest",
                "x86_microsoft.vc80.mfc_1fc8b3b9a1e18e3b_8.0.50727.6195_none_deadbeef.manifest",
                "x86_microsoft.vc80.mfcloc_1fc8b3b9a1e18e3b_8.0.50727.6195_none_deadbeef.manifest",
                "x86_microsoft.vc80.openmp_1fc8b3b9a1e18e3b_8.0.50727.6195_none_deadbeef.manifest",
            ],
            "vcrun2008" => &[
                "amd64_microsoft.vc90.atl_1fc8b3b9a1e18e3b_9.0.30729.6161_none_deadbeef.manifest",
                "amd64_microsoft.vc90.crt_1fc8b3b9a1e18e3b_9.0.30729.6161_none_deadbeef.manifest",
                "x86_microsoft.vc90.atl_1fc8b3b9a1e18e3b_9.0.30729.6161_none_deadbeef.manifest",
                "x86_microsoft.vc90.crt_1fc8b3b9a1e18e3b_9.0.30729.6161_none_deadbeef.manifest",
                "x86_microsoft.vc90.mfc_1fc8b3b9a1e18e3b_9.0.30729.6161_none_deadbeef.manifest",
                "x86_microsoft.vc90.mfcloc_1fc8b3b9a1e18e3b_9.0.30729.6161_none_deadbeef.manifest",
                "x86_microsoft.vc90.openmp_1fc8b3b9a1e18e3b_9.0.30729.6161_none_deadbeef.manifest",
            ],
            _ => &[],
        };
        let winsxs = self.wine.prefix.join("drive_c/windows/winsxs/manifests");
        for m in manifests {
            let _ = fs::remove_file(winsxs.join(m));
        }
        self.overrides("native,builtin", dlls)?;
        for (i, download) in downloads.iter().enumerate() {
            let dir = match (i, sys64) {
                (0, _) => sys32,
                (_, Some(d)) => d,
                _ => break,
            };
            if i == 1 && !dlls64.is_empty() {
                self.overrides("native,builtin", dlls64)?;
            }
            let installer = fetch(download)?;
            if verb == "vcrun2013" {
                // the installer keeps Wine's (newer version numbers)
                for f in ["msvcp120.dll", "msvcr120.dll", "vcomp120.dll"] {
                    let _ = fs::remove_file(dir.join(f));
                }
            }
            if verb == "vcrun2022" {
                // the installer refuses to replace Wine's msvcp140 (a higher version number):
                // copied from its payload cabinet (a10 in x86's, a12 in x64's), Wine bug 57518
                // (named msvcp140.dll_x86 / _x64 there: winetricks' -F msvcp140.dll copies nothing)
                let data = fs::read(&installer)?;
                let payload = one(&data, if i == 0 { "a10" } else { "a12" }, download.file_name())?;
                self.write(dir, &[("msvcp140.dll".into(), one(&payload, "msvcp140.dll*", "a10/a12")?)])?;
            }
            self.run(&installer, &["/q"], true)?;
        }
        Ok(())
    }

    /// `vcredist.exe` of the Visual C++ 6 runtime: winetricks' cached copy, else out of the
    /// German setup's cabinet (winetricks runs the setup to extract it).
    fn vcrun6_vcredist(&self) -> Result<Vec<u8>> {
        let cached = cache_dir()?.join("vcrun6/vcredist.exe");
        if let Ok(data) = fs::read(&cached)
            && !cabinet::cabinets(&data).is_empty()
        {
            return Ok(data);
        }
        let data = one(&self.read(&VCRUN6)?, "vcredist.exe", VCRUN6.file_name())?;
        let _ = fs::write(&cached, &data);
        Ok(data)
    }

    /// Source Han Sans (`sourcehansans.ttc` in the Fonts directory), registered.
    fn sourcehansans(&self) -> Result<()> {
        let font = unzip(&fs::read(fetch(&SOURCEHANSANS)?)?, "SourceHanSans.ttc")?.remove(0).1;
        self.write(&self.wine.prefix.join("drive_c/windows/Fonts"), &[("sourcehansans.ttc".into(), font)])?;
        let mut names = Vec::new();
        for family in ["Source Han Sans SC", "Source Han Sans TC", "Source Han Sans", "Source Han Sans K"] {
            for weight in ["ExtraLight", "Light", "Normal", "", "Medium", "Bold", "Heavy"] {
                let name = if weight.is_empty() { family.to_string() } else { format!("{family} {weight}") };
                names.push(format!("{name} (TrueType)"));
            }
        }
        let mut values = Vec::new();
        for key in [r"HKEY_LOCAL_MACHINE\Software\Microsoft\Windows NT\CurrentVersion\Fonts", r"HKEY_LOCAL_MACHINE\Software\Microsoft\Windows\CurrentVersion\Fonts"] {
            values.extend(names.iter().map(|n| (key, n.as_str(), Some("sourcehansans.ttc"))));
        }
        self.reg(&values)
    }
}

/// Every file matching `pattern` in `data`'s cabinets, at least one.
fn all(data: &[u8], pattern: &str, what: &str) -> Result<Vec<(String, Vec<u8>)>> {
    let files = cabinet::extract(data, pattern).with_context(|| format!("reading {what}"))?;
    if files.is_empty() {
        bail!("no {pattern} in {what}");
    }
    Ok(files)
}

/// The file `name` of `data`'s cabinets.
fn one(data: &[u8], name: &str, what: &str) -> Result<Vec<u8>> {
    Ok(all(data, name, what)?.remove(0).1)
}

/// The files of a zip whose name (last path part) is `name`, case insensitive.
fn unzip(data: &[u8], name: &str) -> Result<Vec<(String, Vec<u8>)>> {
    let mut zip = zip::ZipArchive::new(Cursor::new(data)).context("reading a zip")?;
    let mut out = Vec::new();
    for i in 0..zip.len() {
        let mut entry = zip.by_index(i)?;
        let base = entry.name()?.rsplit('/').next().unwrap_or_default().to_string();
        if base.eq_ignore_ascii_case(name) {
            let mut contents = Vec::new();
            entry.read_to_end(&mut contents)?;
            out.push((base, contents));
        }
    }
    if out.is_empty() {
        bail!("no {name} in the zip");
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn jun2010_verbs() {
        assert!(jun2010_dll("d3dx9_36") && jun2010_dll("d3dx10_43") && jun2010_dll("d3dcompiler_43"));
        assert!(!jun2010_dll("d3dx9_44") && !jun2010_dll("d3dcompiler_47") && known("dotnet48") && !known("ffdshow"));
    }
}
