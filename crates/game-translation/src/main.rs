//! Game translations: one module per game, each exporting the game's texts to a translation
//! memory (a TSV file) and building the translated resources from it.
//!
//! ```text
//! wal-game-translation jojo <command> ...       JoJo's Bizarre Adventure: Last Survivor
//! wal-game-translation magicians <command> ...  Magician's Dead
//! wal-game-translation pokken <command> ...     Pokken Tournament
//! ```
//!
//! Shared by the games: the memory's escaping (`tsv`) and Unreal Engine 4's localization
//! resource (`ue4`).

mod jojo;
mod magicians;
mod pokken;
mod tsv;
mod ue4;

use anyhow::{Result, bail};

const USAGE: &str = "usage: wal-game-translation <jojo | magicians | pokken> <command> ... (no command: the game's usage)";

fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    match args[..] {
        ["jojo", ref rest @ ..] => jojo::run(rest),
        ["magicians", ref rest @ ..] => magicians::run(rest),
        ["pokken", ref rest @ ..] => pokken::run(rest),
        _ => bail!(USAGE),
    }
}
