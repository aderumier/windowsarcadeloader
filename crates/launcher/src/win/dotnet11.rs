//! The `dotnet11` verb on native Windows: Microsoft .NET Framework 1.1 in the loader's own
//! folder (`runtimes/x86/dotnet11`), nothing installed in Windows (its installer refuses Windows
//! 10/11). Global VR's cabinet frontends (Need for Speed Carbon, NASCAR, Redline Rampage, Twisted,
//! Madden's shell) are .NET 1.1 programs or host it, with plug-ins of mixed managed and native
//! C++: on the system's .NET 4 they crashed or never left "Please Wait...".
//!
//! * The framework's files from `dotnetfx.exe` (an IExpress package: `netfx.msi`, `netfx1.cab`
//!   and cabinets inside the MSI): the MSI's tables give each cabinet file's name and folder
//!   ([`layout`]): the framework's folder (`v1.1.4322`, `URTInstallPath`), and the assembly
//!   cache's (`assembly/GAC/<name>/<version>_<culture>_<token>`, the `MsiAssembly` components the
//!   installer puts in the cache).
//! * Windows' .NET shim (`mscoree.dll`) finds the runtimes under `COMPLUS_InstallRoot`: the
//!   folder, with a copy of the system's `mscoreei.dll` (the shim's other half, looked for there
//!   too) in `v4.0.30319`. That copy is a DLL of the loader's runtimes folder: the payload's
//!   registry redirect answers it (`payload-common/src/registry.rs`), where [`registry_keys`] say
//!   1.1 is installed there, and where the framework's assembly cache is
//!   (`Fusion\CacheLocation`).
//! * The machine's security policy ([`SECURITY_CONFIG`]): full trust for all code. The game
//!   runs from the image's network drive, which .NET 1.1 trusts as the intranet only: its mixed
//!   plug-ins (unverifiable code) were refused, the frontend ended at its first plug-in.

use std::collections::HashMap;
use std::io::{Cursor, Read};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};

use super::cabinet;

/// The framework's folder in the runtimes folder of its architecture (x86 only).
pub const DIR: &str = "dotnet11";
/// The framework's version folder.
pub const VERSION: &str = "v1.1.4322";

/// The machine policy: every code group's code fully trusted.
pub const SECURITY_CONFIG: &str = r#"<?xml version="1.0" encoding="utf-8" ?>
<configuration>
   <mscorlib>
      <security>
         <policy>
            <PolicyLevel version="1">
               <SecurityClasses>
                  <SecurityClass Name="AllMembershipCondition" Description="System.Security.Policy.AllMembershipCondition, mscorlib, Version=1.0.5000.0, Culture=neutral, PublicKeyToken=b77a5c561934e089"/>
                  <SecurityClass Name="NamedPermissionSet" Description="System.Security.NamedPermissionSet"/>
                  <SecurityClass Name="UnionCodeGroup" Description="System.Security.Policy.UnionCodeGroup, mscorlib, Version=1.0.5000.0, Culture=neutral, PublicKeyToken=b77a5c561934e089"/>
               </SecurityClasses>
               <NamedPermissionSets>
                  <PermissionSet class="NamedPermissionSet" version="1" Unrestricted="true" Name="FullTrust" Description="Allows full access to all resources"/>
                  <PermissionSet class="NamedPermissionSet" version="1" Name="Nothing" Description="Denies all resources, including the right to execute"/>
               </NamedPermissionSets>
               <CodeGroup class="UnionCodeGroup" version="1" PermissionSetName="FullTrust" Name="All_Code" Description="Full trust to all code: the games run from the loader's network drive">
                  <IMembershipCondition class="AllMembershipCondition" version="1"/>
               </CodeGroup>
               <FullTrustAssemblies/>
            </PolicyLevel>
         </policy>
      </security>
   </mscorlib>
</configuration>
"#;

/// The MSI's rows the layout needs.
#[derive(Default)]
pub struct Tables {
    /// Directory: key -> (parent, DefaultDir).
    pub directories: HashMap<String, (Option<String>, String)>,
    /// Component: key -> (directory, condition).
    pub components: HashMap<String, (String, Option<String>)>,
    /// File: (key, component, FileName).
    pub files: Vec<(String, String, String)>,
    /// The assembly cache's components (`MsiAssembly` without `File_Application`): component ->
    /// `MsiAssemblyName` (name, value).
    pub gac: HashMap<String, Vec<(String, String)>>,
}

/// A `short|long` name's long one.
fn long_name(field: &str) -> &str {
    field.rsplit('|').next().unwrap_or(field)
}

/// A component's condition on this Windows (NT 5+, retail, not 9x): the framework's own
/// conditions; any other is false.
fn condition_holds(condition: Option<&str>) -> bool {
    let Some(condition) = condition else { return true };
    let condition: String = condition.chars().filter(|c| !c.is_whitespace()).collect();
    matches!(condition.as_str(), "" | "VersionNT>499" | "NOTVersion9X" | "BuildType=\"Retail\"")
}

/// A directory's path under the framework's version folder (`URTInstallPath`, set by the
/// installer to `Framework\v1.1.4322`), None outside it.
fn framework_path(dir: &str, directories: &HashMap<String, (Option<String>, String)>) -> Option<PathBuf> {
    let mut parts = Vec::new();
    let mut current = dir;
    for _ in 0..64 {
        if current.split('.').next() == Some("URTInstallPath") {
            return Some(parts.iter().rev().fold(PathBuf::from(VERSION), |p, n: &&str| p.join(n)));
        }
        let (parent, default_dir) = directories.get(current)?;
        // "target:source": the target's long name ("." for the parent itself)
        let name = long_name(default_dir.split(':').next().unwrap_or(default_dir));
        if name != "." {
            parts.push(name);
        }
        current = parent.as_deref()?;
    }
    None
}

/// An assembly cache folder (`assembly/GAC/System/1.0.5000.0__b77a5c561934e089`).
fn gac_path(names: &[(String, String)]) -> Option<PathBuf> {
    let get = |key: &str| names.iter().find(|(n, _)| n.eq_ignore_ascii_case(key)).map(|(_, v)| v.as_str());
    let culture = get("Culture").filter(|c| !c.eq_ignore_ascii_case("neutral")).unwrap_or("");
    let folder = format!("{}_{}_{}", get("Version")?, culture, get("PublicKeyToken")?.to_ascii_lowercase());
    Some(Path::new("assembly").join("GAC").join(get("Name")?).join(folder))
}

/// Each installed file: (file key, path in the framework's folder).
pub fn layout(tables: &Tables) -> Vec<(String, PathBuf)> {
    let mut out = Vec::new();
    for (key, component, file_name) in &tables.files {
        let Some((dir, condition)) = tables.components.get(component) else { continue };
        if !condition_holds(condition.as_deref()) {
            continue;
        }
        let folder = match tables.gac.get(component) {
            Some(names) => gac_path(names),
            None => framework_path(dir, &tables.directories),
        };
        if let Some(folder) = folder {
            out.push((key.clone(), folder.join(long_name(file_name))));
        }
    }
    out
}

fn text(row: &msi::Row, column: &str) -> Option<String> {
    row[column].as_str().map(str::to_string)
}

/// The MSI's tables and its embedded cabinets (`Media`'s `#stream` cabinets).
fn read_msi(data: Vec<u8>) -> Result<(Tables, Vec<Vec<u8>>)> {
    let mut package = msi::Package::open(Cursor::new(data)).context("reading netfx.msi")?;
    let mut tables = Tables::default();
    for row in package.select_rows(msi::Select::table("Directory"))? {
        let key = text(&row, "Directory").unwrap_or_default();
        tables.directories.insert(key, (text(&row, "Directory_Parent"), text(&row, "DefaultDir").unwrap_or_default()));
    }
    for row in package.select_rows(msi::Select::table("Component"))? {
        let key = text(&row, "Component").unwrap_or_default();
        tables.components.insert(key, (text(&row, "Directory_").unwrap_or_default(), text(&row, "Condition")));
    }
    for row in package.select_rows(msi::Select::table("File"))? {
        tables.files.push((text(&row, "File").unwrap_or_default(), text(&row, "Component_").unwrap_or_default(), text(&row, "FileName").unwrap_or_default()));
    }
    let mut gac: Vec<String> = Vec::new();
    for row in package.select_rows(msi::Select::table("MsiAssembly"))? {
        if row["File_Application"].is_null() {
            gac.extend(text(&row, "Component_"));
        }
    }
    for row in package.select_rows(msi::Select::table("MsiAssemblyName"))? {
        let component = text(&row, "Component_").unwrap_or_default();
        if gac.contains(&component) {
            tables.gac.entry(component).or_default().push((text(&row, "Name").unwrap_or_default(), text(&row, "Value").unwrap_or_default()));
        }
    }
    let mut cabinets = Vec::new();
    let streams: Vec<String> = package
        .select_rows(msi::Select::table("Media"))?
        .filter_map(|row| text(&row, "Cabinet"))
        .filter_map(|c| c.strip_prefix('#').map(str::to_string))
        .collect();
    for stream in streams {
        let mut data = Vec::new();
        package.read_stream(&stream).and_then(|mut s| s.read_to_end(&mut data)).with_context(|| format!("reading netfx.msi's cabinet {stream}"))?;
        cabinets.push(data);
    }
    Ok((tables, cabinets))
}

/// The framework's files from `dotnetfx.exe`: (path in the framework's folder, contents), the
/// security policy included.
pub fn files(dotnetfx: &[u8]) -> Result<Vec<(PathBuf, Vec<u8>)>> {
    let package = cabinet::extract(dotnetfx, "*").context("reading dotnetfx.exe")?;
    let find = |name: &str| package.iter().find(|(n, _)| n.eq_ignore_ascii_case(name)).map(|(_, d)| d.clone());
    let msi = find("netfx.msi").context("no netfx.msi in dotnetfx.exe")?;
    let (tables, mut cabinets) = read_msi(msi)?;
    cabinets.push(find("netfx1.cab").context("no netfx1.cab in dotnetfx.exe")?);
    // the cabinets' files by key (cabinet::extract names them in lower case)
    let mut by_key: HashMap<String, Vec<u8>> = HashMap::new();
    for cab in &cabinets {
        for (name, data) in cabinet::extract(cab, "*")? {
            by_key.insert(name, data);
        }
    }
    let mut out: Vec<(PathBuf, Vec<u8>)> =
        layout(&tables).into_iter().filter_map(|(key, path)| by_key.get(&key.to_ascii_lowercase()).map(|data| (path, data.clone()))).collect();
    for needed in ["mscorwks.dll", "mscorlib.dll", "fusion.dll"] {
        if !out.iter().any(|(p, _)| p.parent() == Some(Path::new(VERSION)) && p.file_name().is_some_and(|n| n.eq_ignore_ascii_case(needed))) {
            bail!("dotnetfx.exe: no {needed} found for {VERSION}");
        }
    }
    out.push((Path::new(VERSION).join("CONFIG").join("security.config"), SECURITY_CONFIG.as_bytes().to_vec()));
    Ok(out)
}

/// The keys of an installed framework 1.1 in the folder `root`, under HKLM (written in the
/// payload's redirect): (key, value name, string or DWORD value).
pub fn registry_keys(root: &Path) -> Vec<(&'static str, &'static str, Value)> {
    let root = root.display().to_string();
    vec![
        ("SOFTWARE\\Microsoft\\.NETFramework", "InstallRoot", Value::Str(format!("{}\\", root.trim_end_matches('\\')))),
        ("SOFTWARE\\Microsoft\\.NETFramework\\policy\\v1.1", "4322", Value::Str("3706-4322".into())),
        ("SOFTWARE\\Microsoft\\NET Framework Setup\\NDP\\v1.1.4322", "Install", Value::Dword(1)),
        ("SOFTWARE\\Microsoft\\Fusion", "CacheLocation", Value::Str(root.trim_end_matches('\\').to_string())),
    ]
}

/// [`registry_keys`] written in the payload's HKLM redirect (`HKCU\Software\WindowsArcadeLoader\HKLM`).
#[cfg(windows)]
pub fn register(root: &Path) -> Result<()> {
    use windows_sys::Win32::System::Registry::{HKEY, HKEY_CURRENT_USER, KEY_WRITE, REG_DWORD, REG_OPTION_NON_VOLATILE, REG_SZ, RegCloseKey, RegCreateKeyExW, RegSetValueExW};
    let wide = |s: &str| s.encode_utf16().chain(Some(0)).collect::<Vec<u16>>();
    for (key, name, value) in registry_keys(root) {
        let path = wide(&format!("Software\\WindowsArcadeLoader\\HKLM\\{key}"));
        let mut handle: HKEY = std::ptr::null_mut();
        let st = unsafe { RegCreateKeyExW(HKEY_CURRENT_USER, path.as_ptr(), 0, std::ptr::null(), REG_OPTION_NON_VOLATILE, KEY_WRITE, std::ptr::null(), &mut handle, std::ptr::null_mut()) };
        if st != 0 {
            bail!("creating the registry key {key} in the redirect: error {st}");
        }
        let name = wide(name);
        let st = match &value {
            Value::Str(v) => {
                let v = wide(v);
                unsafe { RegSetValueExW(handle, name.as_ptr(), 0, REG_SZ, v.as_ptr().cast(), (v.len() * 2) as u32) }
            }
            Value::Dword(v) => unsafe { RegSetValueExW(handle, name.as_ptr(), 0, REG_DWORD, (v as *const u32).cast(), 4) },
        };
        unsafe { RegCloseKey(handle) };
        if st != 0 {
            bail!("setting {key}\\{:?}: error {st}", String::from_utf16_lossy(&name));
        }
    }
    Ok(())
}

#[derive(Debug, PartialEq)]
pub enum Value {
    Str(String),
    Dword(u32),
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tables() -> Tables {
        let mut t = Tables::default();
        let d = |t: &mut Tables, k: &str, p: Option<&str>, dd: &str| {
            t.directories.insert(k.into(), (p.map(str::to_string), dd.into()));
        };
        d(&mut t, "TARGETDIR", None, "SourceDir");
        d(&mut t, "WindowsFolder", Some("TARGETDIR"), "Win");
        d(&mut t, "Framework.X", Some("WindowsFolder"), "frmwork|Framework:frmwork|Framework");
        d(&mut t, "URTInstallPath.X", Some("Framework.X"), "urtinstp|URTInstallPath:urtinstp|URTInstallPath");
        d(&mut t, "CONFIG.X", Some("URTInstallPath.X"), "CONFIG:CONFIG");
        d(&mut t, "GAC.X", Some("URTInstallPath.X"), "GAC|GAC:GAC|GAC");
        d(&mut t, "SystemFolder", Some("WindowsFolder"), "System");
        let c = |t: &mut Tables, k: &str, dir: &str, cond: Option<&str>| {
            t.components.insert(k.into(), (dir.into(), cond.map(str::to_string)));
        };
        c(&mut t, "MSCORWKS", "URTInstallPath.X", None);
        c(&mut t, "MACHINE_CONFIG", "CONFIG.X", Some("VersionNT > 499"));
        c(&mut t, "SYSTEM_GAC", "GAC.X", None);
        c(&mut t, "MSCOREE", "SystemFolder", None);
        c(&mut t, "NDPHLPR_VXD", "URTInstallPath.X", Some("Version9X"));
        t.files = [
            ("mscorwks_dll_4", "MSCORWKS", "mscorwks.dll|mscorwks.dll"),
            ("FL_machine_config", "MACHINE_CONFIG", "machine.con|machine.config"),
            ("System_dll_2", "SYSTEM_GAC", "122022|System.dll"),
            ("FL_mscoree_dll", "MSCOREE", "mscoree.dll"),
            ("ndphlpr", "NDPHLPR_VXD", "ndphlpr.vxd"),
        ]
        .iter()
        .map(|(a, b, c)| (a.to_string(), b.to_string(), c.to_string()))
        .collect();
        t.gac.insert(
            "SYSTEM_GAC".into(),
            [("Name", "System"), ("Version", "1.0.5000.0"), ("PublicKeyToken", "B77A5C561934E089"), ("Culture", "neutral")].iter().map(|(a, b)| (a.to_string(), b.to_string())).collect(),
        );
        t
    }

    #[test]
    fn framework_and_cache_files_placed() {
        let layout = layout(&tables());
        assert_eq!(
            layout,
            vec![
                ("mscorwks_dll_4".to_string(), PathBuf::from("v1.1.4322/mscorwks.dll")),
                ("FL_machine_config".to_string(), PathBuf::from("v1.1.4322/CONFIG/machine.config")),
                ("System_dll_2".to_string(), PathBuf::from("assembly/GAC/System/1.0.5000.0__b77a5c561934e089/System.dll")),
            ]
        );
    }

    #[test]
    fn conditions_of_this_windows() {
        assert!(condition_holds(None));
        assert!(condition_holds(Some("VersionNT > 499")));
        assert!(condition_holds(Some("NOT Version9X")));
        assert!(condition_holds(Some("BuildType = \"Retail\"")));
        assert!(!condition_holds(Some("Version9X")));
        assert!(!condition_holds(Some("NOT (VersionNT > 500)")));
        assert!(!condition_holds(Some("BuildType=\"Checked\"")));
    }

    #[test]
    fn installed_framework_keys() {
        let keys = registry_keys(Path::new("C:\\wal\\runtimes\\x86\\dotnet11"));
        assert!(keys.contains(&("SOFTWARE\\Microsoft\\.NETFramework", "InstallRoot", Value::Str("C:\\wal\\runtimes\\x86\\dotnet11\\".into()))));
        assert!(keys.contains(&("SOFTWARE\\Microsoft\\Fusion", "CacheLocation", Value::Str("C:\\wal\\runtimes\\x86\\dotnet11".into()))));
    }

    #[test]
    fn full_trust_policy() {
        assert!(SECURITY_CONFIG.contains("PermissionSetName=\"FullTrust\" Name=\"All_Code\""));
    }

    /// The real installer (winetricks' cache): `cargo test -- --ignored dotnetfx`.
    #[test]
    #[ignore]
    fn dotnetfx_unpacked() {
        let home = std::env::var("WAL_TEST_DOTNETFX").expect("WAL_TEST_DOTNETFX: path of dotnetfx.exe");
        let files = files(&std::fs::read(home).unwrap()).unwrap();
        let has = |p: &str| files.iter().any(|(f, _)| f.to_string_lossy().replace('\\', "/").eq_ignore_ascii_case(p));
        for (f, _) in files.iter().filter(|(f, _)| f.starts_with("assembly")) {
            eprintln!("{}", f.display());
        }
        for p in [
            "v1.1.4322/mscorwks.dll",
            "v1.1.4322/mscorlib.dll",
            "v1.1.4322/fusion.dll",
            "v1.1.4322/CONFIG/machine.config",
            "v1.1.4322/CONFIG/security.config",
            "assembly/GAC/System/1.0.5000.0__b77a5c561934e089/System.dll",
            "assembly/GAC/System.Xml/1.0.5000.0__b77a5c561934e089/System.XML.dll",
        ] {
            assert!(has(p), "{p} missing");
        }
        eprintln!("{} files", files.len());
    }
}
