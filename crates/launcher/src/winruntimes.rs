//! The Windows launcher's runtimes folder (`win/runtimes.rs`) filled on Linux: the release's full
//! Windows package (`arcade-loader windows-runtimes`, `.github/workflows/release.yml`). The
//! extraction is the same pure Rust code (cabinets, MSI, NSIS, zip).

#![allow(dead_code)]

#[path = "wine/cabinet.rs"]
mod cabinet;
#[path = "wine/downloads.rs"]
mod downloads;
#[path = "win/dotnet11.rs"]
mod dotnet11;
#[path = "wine/nsis.rs"]
mod nsis;
#[path = "win/runtimes.rs"]
pub mod runtimes;
