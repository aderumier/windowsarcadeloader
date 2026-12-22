//! Writes the shader package the Mario Party Challenge World payload generates
//! (`crates/payload-arcadepc/src/mtshader`), for tests on Linux: `mfxgen <out.mfx>`.

#[path = "../../../crates/payload-arcadepc/src/mtshader/mfx.rs"]
pub mod mfx;
#[path = "../../../crates/payload-arcadepc/src/mtshader/objects.rs"]
mod objects;

mod mtshader {
    pub use super::mfx;
}

fn main() {
    let out = std::env::args().nth(1).expect("output path");
    let data = mfx::build(&objects::objects());
    std::fs::write(&out, &data).unwrap();
    eprintln!("{} bytes", data.len());
}
