//! `wal-avs-boot64.exe` without high-entropy ASLR: Silent Scope: Bone Eater keeps heap pointers
//! in 32 bits (gamendd.dll rva 0x8c21a: `mov ecx, [rbx+38h]`), Windows' heaps then start under
//! 4 GB as on its cabinet (at 0x1fc'xxxxxxxx otherwise: an access violation at its start).

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    let var = |name: &str| std::env::var(name).unwrap_or_default();
    if var("CARGO_CFG_TARGET_ARCH") == "x86_64" && var("CARGO_CFG_TARGET_ENV") == "gnu" {
        println!("cargo:rustc-link-arg-bin=wal-avs-boot=-Wl,--disable-high-entropy-va");
    }
}
