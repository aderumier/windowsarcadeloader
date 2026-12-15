//! The `dotnet11` verb: Microsoft .NET Framework 1.1 in a 64-bit prefix (winetricks' installs
//! nothing there: its package refuses 64-bit Windows). Need for Speed Underground's and
//! Carbon's cabinet frontends and data engine run on it.
//!
//! 1. `dotnetfx.exe` from winetricks' cache (`dotnet11/`), else downloaded there (winetricks'
//!    archived Microsoft URL), its SHA-256 checked;
//! 2. extracted by itself (`/q /c /t:`, an IExpress package): `netfx.msi`;
//! 3. the MSI's only launch condition, the string `NOT (VersionNT64)`, made
//!    `NOT (VersionNT65)` (same length), then `msiexec /i netfx.msi /qn`;
//! 4. the Global Assembly Cache, which Wine's msi leaves empty, filled from the framework's
//!    directory by a small program built with the framework's own `csc.exe`
//!    (`System.EnterpriseServices.Internal.Publish.GacInstall`, its System.EnterpriseServices
//!    copied next to it).
//!
//! The framework's own runtime DLLs are native for the games (`trick_dlls`): mscoree, mscorwks,
//! fusion. A prefix that has it already (unpacked from an archive) is left as it is.
//!
//! Wine's own stubs of the framework's files (`fusion.dll`, `mscorwks.dll`... marked "Wine
//! builtin DLL") and Wine Mono's `mscorlib.dll` can already be in `Framework\v1.1.4322` (a
//! prefix made by another Wine): they are deleted first. The installer keeps a file of a higher
//! version: it replaced `mscorwks.dll` but kept Wine's `fusion.dll`, which the native-only
//! override then refused (`mscorwks.dll could not be loaded`, a dialog at the assembly cache's
//! `csc.exe`), and Mono's `mscorlib.dll` (`Failed to delay load library mscorlib.dll`, a dialog
//! in the installer's custom actions): the install waited for the dialog forever.

use std::fs;
use std::path::Path;
use std::process::Command;

use anyhow::{Context, Result, bail};

use super::Wine;

const URL: &str = "https://web.archive.org/web/20210505032023/http://download.microsoft.com/download/a/a/c/aac39226-8825-44ce-90e3-bf8203e74006/dotnetfx.exe";
const SHA256: &str = "ba0e58ec93f2ffd54fc7c627eeca9502e11ab3c6fc85dcbeff113bd61d995bce";
const LAUNCH_CONDITION: &[u8] = b"NOT (VersionNT64)";
const LAUNCH_CONDITION_NEW: &[u8] = b"NOT (VersionNT65)";
/// The DLLs native while installing and for the games.
pub const DLLS: [&str; 3] = ["mscoree", "mscorwks", "fusion"];
const FRAMEWORK: &str = r"C:\windows\Microsoft.NET\Framework\v1.1.4322";

/// Installs every strong-named assembly of the directory given into the GAC.
const GAC_INSTALL_CS: &str = r#"using System;
using System.IO;
using System.Reflection;
using System.EnterpriseServices.Internal;

class GacInstall
{
    static int Main(string[] args)
    {
        Publish publish = new Publish();
        int count = 0;
        foreach (string file in Directory.GetFiles(args[0], "*.dll"))
        {
            try
            {
                AssemblyName name = AssemblyName.GetAssemblyName(file);
                if (name.GetPublicKeyToken() == null || name.GetPublicKeyToken().Length == 0)
                    continue;
                publish.GacInstall(file);
                count++;
            }
            catch (Exception)
            {
            }
        }
        Console.WriteLine(count + " assemblies installed");
        return count > 0 ? 0 : 1;
    }
}
"#;

impl Wine {
    /// Whether the framework is installed with its assembly cache.
    fn dotnet11_installed(&self) -> bool {
        let windows = self.prefix.join("drive_c/windows");
        let framework = windows.join("Microsoft.NET/Framework/v1.1.4322");
        ["mscorwks.dll", "fusion.dll"].iter().all(|f| framework.join(f).is_file() && !is_wine_stub(&framework.join(f)))
            && windows.join("assembly/GAC/System").is_dir()
    }

    /// A wine command with the framework's DLLs native.
    fn dotnet11_command(&self, program: &str) -> Command {
        let mut cmd = self.command(program);
        let mut overrides = self.overrides.clone();
        overrides.push(format!("{}=n", DLLS.join(",")));
        cmd.env("WINEDLLOVERRIDES", overrides.join(";"));
        cmd
    }

    pub(super) fn install_dotnet11(&self) -> Result<()> {
        if self.dotnet11_installed() {
            eprintln!("wine: .NET 1.1 present in the prefix");
            return Ok(());
        }
        let installer = super::downloads::fetch(&INSTALLER)?;
        let work = self.prefix.join("drive_c/windows/temp/wal-dotnet11");
        if work.exists() {
            fs::remove_dir_all(&work)?;
        }
        fs::create_dir_all(&work)?;
        let removed = remove_wine_stubs(&self.prefix.join("drive_c/windows/Microsoft.NET/Framework/v1.1.4322"))?;
        if removed > 0 {
            eprintln!("wine: .NET 1.1: {removed} file(s) of Wine's (stubs, Mono) deleted from the framework's folder first");
        }
        let result = self.install_dotnet11_in(&installer, &work);
        let _ = fs::remove_dir_all(&work);
        result
    }

    fn install_dotnet11_in(&self, installer: &Path, work: &Path) -> Result<()> {
        eprintln!("wine: .NET 1.1: extracting {}", installer.display());
        let status = self
            .command(installer)
            .args(["/q", "/c", &format!("/t:{}", self.windows_path(work))])
            .status()
            .context("running dotnetfx.exe")?;
        self.wineserver("-w")?;
        let msi = work.join("netfx.msi");
        if !status.success() || !msi.is_file() {
            bail!(".NET 1.1: dotnetfx.exe extraction failed ({status})");
        }
        let mut data = fs::read(&msi)?;
        let at = data
            .windows(LAUNCH_CONDITION.len())
            .position(|w| w == LAUNCH_CONDITION)
            .context(".NET 1.1: netfx.msi launch condition not found")?;
        data[at..at + LAUNCH_CONDITION.len()].copy_from_slice(LAUNCH_CONDITION_NEW);
        fs::write(&msi, data)?;

        eprintln!("wine: .NET 1.1: installing netfx.msi");
        let status = self
            .dotnet11_command("msiexec")
            .args(["/i", &self.windows_path(&msi), "/qn"])
            .status()
            .context("running msiexec")?;
        self.wineserver("-w")?;
        if !status.success() {
            bail!(".NET 1.1: msiexec failed ({status})");
        }

        eprintln!("wine: .NET 1.1: filling the assembly cache");
        fs::write(work.join("gacinstall.cs"), GAC_INSTALL_CS)?;
        let status = self
            .dotnet11_command(&format!(r"{FRAMEWORK}\csc.exe"))
            .args(["/nologo", "/r:System.EnterpriseServices.dll", "/out:gacinstall.exe", "gacinstall.cs"])
            .current_dir(work)
            .status()
            .context("running csc.exe")?;
        self.wineserver("-w")?;
        if !status.success() || !work.join("gacinstall.exe").is_file() {
            bail!(".NET 1.1: building the assembly cache installer failed ({status})");
        }
        // its System.EnterpriseServices next to it once built: not in the cache yet (else the
        // runtime's probing ends in a stack overflow)
        let framework = self.prefix.join("drive_c/windows/Microsoft.NET/Framework/v1.1.4322");
        fs::copy(framework.join("System.EnterpriseServices.dll"), work.join("System.EnterpriseServices.dll"))?;
        let status = self
            .dotnet11_command(&self.windows_path(&work.join("gacinstall.exe")))
            .arg(FRAMEWORK)
            .current_dir(work)
            .status()
            .context("running gacinstall.exe")?;
        self.wineserver("-w")?;
        if !status.success() || !self.dotnet11_installed() {
            bail!(".NET 1.1: filling the assembly cache failed ({status})");
        }
        Ok(())
    }
}

/// Wine's marker of its builtin DLLs and their stubs in a prefix: at 0x40, after the DOS header.
const WINE_STUB_MARKER: &[u8] = b"Wine builtin DLL";
/// A Wine Mono class library's attribute (its mscorlib.dll), not in Microsoft's.
const MONO_MARKER: &[u8] = b"MonoTODOAttribute";

/// Whether the file is Wine's, not the framework's: a builtin DLL stub, or a Wine Mono library.
fn is_wine_stub(path: &Path) -> bool {
    let Ok(data) = fs::read(path) else { return false };
    data.get(0x40..0x40 + WINE_STUB_MARKER.len()) == Some(WINE_STUB_MARKER)
        || data.windows(MONO_MARKER.len()).any(|w| w == MONO_MARKER)
}

/// Deletes Wine's files from the directory (none there: 0), the framework's own files kept.
fn remove_wine_stubs(dir: &Path) -> Result<usize> {
    let Ok(entries) = fs::read_dir(dir) else { return Ok(0) };
    let mut removed = 0;
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_file() && is_wine_stub(&path) {
            fs::remove_file(&path).with_context(|| format!("deleting {}", path.display()))?;
            removed += 1;
        }
    }
    Ok(removed)
}

#[cfg(test)]
mod stub_tests {
    use super::*;

    #[test]
    fn only_wine_stubs_removed() {
        let dir = std::env::temp_dir().join(format!("wal-dotnet11-stubs-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let mut stub = vec![0u8; 0x40];
        stub[..2].copy_from_slice(b"MZ");
        stub.extend_from_slice(WINE_STUB_MARKER);
        stub.extend_from_slice(&[0; 32]);
        fs::write(dir.join("fusion.dll"), &stub).unwrap();
        let mut real = vec![0u8; 0x200];
        real[..2].copy_from_slice(b"MZ");
        fs::write(dir.join("mscorwks.dll"), &real).unwrap();
        fs::write(dir.join("short.dll"), b"MZ").unwrap();
        let mut mono = real.clone();
        mono.extend_from_slice(b"\0System\0MonoTODOAttribute\0");
        fs::write(dir.join("mscorlib.dll"), &mono).unwrap();
        assert!(is_wine_stub(&dir.join("fusion.dll")));
        assert!(is_wine_stub(&dir.join("mscorlib.dll")));
        assert!(!is_wine_stub(&dir.join("mscorwks.dll")));
        assert_eq!(remove_wine_stubs(&dir).unwrap(), 2);
        assert!(!dir.join("fusion.dll").exists() && !dir.join("mscorlib.dll").exists());
        assert!(dir.join("mscorwks.dll").exists() && dir.join("short.dll").exists());
        assert_eq!(remove_wine_stubs(&dir.join("missing")).unwrap(), 0);
        fs::remove_dir_all(&dir).unwrap();
    }
}

/// `dotnetfx.exe`: winetricks' cached copy, else downloaded into its cache.
const INSTALLER: super::downloads::Download = super::downloads::Download { package: "dotnet11", url: URL, sha256: SHA256, file: "dotnetfx.exe" };
