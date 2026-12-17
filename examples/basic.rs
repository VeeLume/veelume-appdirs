//! `cargo run --example basic` prints the folders and writes one log line.
//! Try `BASIC_DATA_DIR=./portable` or (debug) `BASIC_PROFILE=b`.

use serde::{Deserialize, Serialize};
use veelume_appdirs::{AppDirs, fs};

#[derive(Serialize, Deserialize, Default, Debug)]
struct Settings {
    launches: u32,
}

fn main() -> std::io::Result<()> {
    let dirs = AppDirs::new("basic")?;
    let log = dirs
        .logging()
        .version(env!("CARGO_PKG_VERSION"))
        .stderr(true)
        .init()?;
    if let Some(panic) = dirs.take_last_crash() {
        tracing::warn!(%panic, "the last run crashed");
    }

    let path = dirs.config_file("settings.json");
    let mut settings: Settings = fs::load_json(&path);
    settings.launches += 1;
    fs::save_json(&path, &settings)?;

    println!("channel  {:?}", dirs.channel());
    println!("config   {}", dirs.config().display());
    println!("data     {}", dirs.data().display());
    println!("cache    {}", dirs.cache().display());
    println!("logs     {}", log.dir().display());
    tracing::info!(launches = settings.launches, "hello");
    Ok(())
}
