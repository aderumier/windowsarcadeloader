fn main() {
    // xinput1_3.dll's export names and ordinals (see xinput1_3.def); the x86 build is also
    // Frenzy Express's xio.dll (xio.def), Hog Wild's Interface.dll (interface.def) and
    // Wasteland Racers 2071's SDC2.dll (sdc2.def) and Powerboat GT's MemAPI32.dll (memapi32.def).
    let dir = &std::path::PathBuf::from(std::env::var_os("CARGO_MANIFEST_DIR").unwrap());
    let def = dir.join("xinput1_3.def");
    let xio = dir.join("xio.def");
    let interface = dir.join("interface.def");
    let sdc2 = dir.join("sdc2.def");
    let memapi = dir.join("memapi32.def");
    println!("cargo:rerun-if-changed={}", def.display());
    println!("cargo:rerun-if-changed={}", xio.display());
    println!("cargo:rerun-if-changed={}", interface.display());
    println!("cargo:rerun-if-changed={}", sdc2.display());
    println!("cargo:rerun-if-changed={}", memapi.display());
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    if std::env::var("CARGO_CFG_TARGET_ARCH").as_deref() == Ok("x86") {
        let both = std::path::Path::new(&std::env::var("OUT_DIR").unwrap()).join("wal_arcadepc32.def");
        let text = std::fs::read_to_string(&def).unwrap() + &std::fs::read_to_string(&xio).unwrap()
            + &std::fs::read_to_string(&interface).unwrap()
            + &std::fs::read_to_string(&sdc2).unwrap()
            + &std::fs::read_to_string(&memapi).unwrap();
        std::fs::write(&both, text).unwrap();
        println!("cargo:rustc-cdylib-link-arg={}", both.display());
    } else {
        println!("cargo:rustc-cdylib-link-arg={}", def.display());
    }
}
