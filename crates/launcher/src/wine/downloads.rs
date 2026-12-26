//! Microsoft's runtime downloads the profiles' winetricks verbs use (same URLs and checksums as
//! winetricks), their cache and their cabinets: shared by the Wine prefixes' verbs (`tricks.rs`)
//! and the Windows host's runtime DLLs (`win/runtimes.rs`).

use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use sha2::{Digest, Sha256};

use super::cabinet;

/// A file winetricks downloads: its cache package, URL, SHA-256 and file name (empty: the
/// URL's last part).
pub struct Download {
    pub package: &'static str,
    pub url: &'static str,
    pub sha256: &'static str,
    pub file: &'static str,
}

impl Download {
    pub fn file_name(&self) -> &str {
        if self.file.is_empty() { self.url.rsplit('/').next().unwrap_or(self.url) } else { self.file }
    }
}

pub const fn dl(package: &'static str, url: &'static str, sha256: &'static str) -> Download {
    Download { package, url, sha256, file: "" }
}

/// Microsoft .NET Framework 1.1 (`dotnetfx.exe`, an IExpress package: `netfx.msi` and its
/// cabinet `netfx1.cab`), winetricks' archived URL: the Wine prefixes' `dotnet11` verb
/// (`dotnet11.rs`) and the Windows host's own copy of the framework (`win/dotnet11.rs`).
pub const DOTNET11: Download = Download {
    package: "dotnet11",
    url: "https://web.archive.org/web/20210505032023/http://download.microsoft.com/download/a/a/c/aac39226-8825-44ce-90e3-bf8203e74006/dotnetfx.exe",
    sha256: "ba0e58ec93f2ffd54fc7c627eeca9502e11ab3c6fc85dcbeff113bd61d995bce",
    file: "dotnetfx.exe",
};

/// The Visual C++ 2005 SP1 redistributable (its ATL security update, 8.0.50727.6195), x86 then
/// x64: `vcredist.msi`, whose cabinet holds the side-by-side assemblies' files
/// (`<file>.8.0.50727.6195.<component id>`).
pub const VCRUN2005: [Download; 2] = [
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
pub const DIRECTX_FEB2010: Download = dl(
    "directx9",
    "https://files.holarse-linuxgaming.de/mirrors/microsoft/directx_feb2010_redist.exe",
    "f6d191e89a963d7cca34f169d30f49eab99c1ed3bb92da73ec43617caaa1e93f",
);
pub const DIRECTX_JUN2010: Download = dl(
    "directx9",
    "https://files.holarse-linuxgaming.de/mirrors/microsoft/directx_Jun2010_redist.exe",
    "8746ee1a84a083a90e37899d71d50d5c7c015e69688a466aa80447f011780c0d",
);
pub const DIRECTX_APR2006: Download = dl(
    "directx9",
    "https://web.archive.org/web/20100920035904/https://download.microsoft.com/download/3/9/7/3972f80c-5711-4e14-9483-959d48a2d03b/directx_apr2006_redist.exe",
    "dd8c3d401efe4561b67bd88475201b2f62f43cd23e4acc947bb34a659fa74952",
);
pub const D3DCOMPILER_47_32: Download = dl(
    "d3dcompiler_47",
    "https://raw.githubusercontent.com/mozilla/fxc2/master/dll/d3dcompiler_47_32.dll",
    "2ad0d4987fc4624566b190e747c9d95038443956ed816abfd1e2d389b5ec0851",
);
pub const D3DCOMPILER_47_64: Download = dl(
    "d3dcompiler_47",
    "https://raw.githubusercontent.com/mozilla/fxc2/master/dll/d3dcompiler_47.dll",
    "4432bbd1a390874f3f0a503d45cc48d346abc3a8c0213c289f4b615bf0ee84f3",
);
pub const VCRUN2003: Download = dl(
    "vcrun2003",
    "https://downloads.sourceforge.net/project/bzflag/bzedit%20win32/1.6.5/BZEditW32_1.6.5.exe",
    "84d1bda5dbf814742898a2e1c0e4bc793e9bc1fba4b7a93d59a7ef12bd0fd802",
);
pub const VCRUN2010: [Download; 2] = [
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
pub const VCRUN2012: [Download; 2] = [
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
/// Visual C++ 2008 SP1 (ATL update, 9.0.30729.6161): its `vc_red.cab` holds the side-by-side
/// assemblies' files (`<file>.30729.6161.Microsoft_VC90_<CRT|MFC>_<x86|x64>.QFE`).
#[cfg_attr(not(windows), allow(dead_code))]
pub const VCRUN2008: [Download; 2] = [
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
pub const VCRUN2013: [Download; 2] = [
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

/// The DLL verbs of the DirectX June 2010 redistributable (winetricks' `helper_d3dx9_xx` and
/// its d3dx10 / d3dx11 / d3dcompiler copies): x86 and x64 DLLs, native.
pub fn jun2010_dll(verb: &str) -> bool {
    let num = |p: &str| verb.strip_prefix(p).and_then(|n| n.parse::<u32>().ok());
    num("d3dx9_").is_some_and(|n| (24..=43).contains(&n))
        || num("d3dx10_").is_some_and(|n| (33..=43).contains(&n))
        || matches!(verb, "d3dx11_42" | "d3dx11_43" | "d3dcompiler_42" | "d3dcompiler_43")
}

pub fn cache_dir() -> Result<PathBuf> {
    Ok(std::env::var_os("XDG_CACHE_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".cache")))
        .context("no cache directory (HOME unset)")?
        .join("winetricks"))
}

pub fn sha256_file(file: &Path) -> Result<String> {
    let mut hasher = Sha256::new();
    let mut f = fs::File::open(file).with_context(|| format!("reading {}", file.display()))?;
    std::io::copy(&mut f, &mut hasher)?;
    Ok(hasher.finalize().iter().map(|b| format!("{b:02x}")).collect())
}

/// `url` into `part`, in Rust (no curl / wget: absent from Windows before 10 1803, and
/// curl.exe from the GUI opened a console per download): redirects followed, what `part` already
/// holds kept (the rest asked), `progress` told the fraction done. A stalled or cut transfer goes
/// on from where it stopped; 3 tries in a row without a new byte fail.
// ring's provider: deprecated only for lacking post-quantum key exchange (the files are
// checksummed anyway)
#[allow(deprecated)]
pub fn http_get(url: &str, part: &Path, progress: &mut dyn FnMut(f32)) -> Result<()> {
    let tls = ureq::tls::TlsConfig::builder()
        .provider(ureq::tls::TlsProvider::Rustls)
        .unversioned_rustls_crypto_provider(std::sync::Arc::new(rustls::crypto::ring::default_provider()))
        .root_certs(ureq::tls::RootCerts::WebPki)
        .build();
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .tls_config(tls)
        .timeout_connect(Some(std::time::Duration::from_secs(30)))
        .timeout_recv_response(Some(std::time::Duration::from_secs(60)))
        // the whole body's, not a read's: a longer transfer is resumed
        .timeout_recv_body(Some(std::time::Duration::from_secs(60)))
        .build()
        .into();
    let size = || fs::metadata(part).map_or(0, |m| m.len());
    let mut failures = 0;
    loop {
        let start = size();
        match http_get_once(&agent, url, part, start, progress) {
            Ok(()) => return Ok(()),
            Err(_) if size() > start => failures = 0,
            Err(e) => {
                failures += 1;
                eprintln!("{url}: try {failures}: {e:#}");
                if failures == 3 {
                    return Err(e);
                }
            }
        }
    }
}

fn http_get_once(agent: &ureq::Agent, url: &str, part: &Path, start: u64, progress: &mut dyn FnMut(f32)) -> Result<()> {
    use std::io::{Read, Write};
    let mut request = agent.get(url);
    if start > 0 {
        // (as it is: a compressed answer's ranges are not the file's)
        request = request.header("Range", format!("bytes={start}-")).header("Accept-Encoding", "identity");
    }
    let mut response = match request.call() {
        // nothing after `start`: whole already, or not this file (its checksum tells)
        Err(ureq::Error::StatusCode(416)) if start > 0 => return Ok(()),
        response => response?,
    };
    let resumed = response.status().as_u16() == 206;
    let mut done = if resumed { start } else { 0 };
    let total = response.body().content_length().map(|n| n + done);
    let mut out = fs::OpenOptions::new()
        .create(true)
        .write(true)
        .append(resumed)
        .truncate(!resumed)
        .open(part)
        .with_context(|| format!("creating {}", part.display()))?;
    let mut body = response.body_mut().as_reader();
    let mut buf = vec![0u8; 1 << 16];
    loop {
        let n = body.read(&mut buf)?;
        if n == 0 {
            break;
        }
        out.write_all(&buf[..n])?;
        done += n as u64;
        if let Some(total) = total {
            progress(done as f32 / total.max(1) as f32);
        }
    }
    if total.is_some_and(|total| done < total) {
        bail!("cut at {done} bytes");
    }
    Ok(())
}

/// `download`'s file in winetricks' cache: checked, else downloaded (then from the Internet
/// Archive).
pub fn fetch(download: &Download) -> Result<PathBuf> {
    fetch_to(download, &cache_dir()?)
}

/// `download`'s file in the cache `cache`.
pub fn fetch_to(download: &Download, cache: &Path) -> Result<PathBuf> {
    let dir = cache.join(download.package);
    let file = dir.join(download.file_name());
    if file.is_file() && sha256_file(&file)? == download.sha256 {
        return Ok(file);
    }
    fs::create_dir_all(&dir).with_context(|| format!("creating {}", dir.display()))?;
    let part = dir.join(format!("{}.part", download.file_name()));
    let archived = format!("https://web.archive.org/web/2000/{}", download.url);
    for url in [download.url, archived.as_str()] {
        eprintln!("downloading {url}");
        let _ = fs::remove_file(&part);
        if http_get(url, &part, &mut |_| ()).is_ok() {
            let sum = sha256_file(&part)?;
            if sum == download.sha256 {
                fs::rename(&part, &file)?;
                return Ok(file);
            }
            eprintln!("{url}: checksum {sum}, expected {}", download.sha256);
        }
        let _ = fs::remove_file(&part);
    }
    bail!("downloading {} failed (no internet? copy it to {})", download.url, file.display())
}

/// Every file matching `pattern` in `data`'s cabinets, at least one.
pub fn all(data: &[u8], pattern: &str, what: &str) -> Result<Vec<(String, Vec<u8>)>> {
    let files = cabinet::extract(data, pattern).with_context(|| format!("reading {what}"))?;
    if files.is_empty() {
        bail!("no {pattern} in {what}");
    }
    Ok(files)
}

/// The file `name` of `data`'s cabinets.
pub fn one(data: &[u8], name: &str, what: &str) -> Result<Vec<u8>> {
    Ok(all(data, name, what)?.remove(0).1)
}
