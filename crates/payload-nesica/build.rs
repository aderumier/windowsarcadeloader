fn main() {
    // Pin the export ordinals of the original driver (see iDmacDrv32.def).
    // at run time: a build script compiled for another checkout keeps its own path otherwise
    let def = std::path::PathBuf::from(std::env::var_os("CARGO_MANIFEST_DIR").unwrap()).join("iDmacDrv32.def");
    println!("cargo:rerun-if-changed={}", def.display());
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        println!("cargo:rustc-cdylib-link-arg={}", def.display());
    }
}
