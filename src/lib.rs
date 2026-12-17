//! One folder layout and one logging setup for every Veelume app.
//!
//! ```no_run
//! let dirs = veelume_appdirs::AppDirs::new("hearth")?;
//! # #[cfg(feature = "logging")]
//! let _log = dirs.logging().init()?; // hold for the whole process
//!
//! let db = dirs.data_file("hearth.db");
//! let settings = dirs.config_file("settings.json");
//! let catalog = dirs.cache().join("catalog");
//! # Ok::<(), std::io::Error>(())
//! ```
//!
//! # The layout
//!
//! Every app gets four roots under `<base>/<vendor>/<folder>`, where `vendor` is
//! `icu.veelume` (veelume.icu, reverse-DNS) unless changed and `folder` is the app name, `<app>-dev` in a debug
//! build, or `<app>-dev-<profile>` with a dev profile (see [`Channel`]):
//!
//! | root       | what goes in it                        | Windows          | macOS                            | Linux                 |
//! |------------|----------------------------------------|------------------|----------------------------------|-----------------------|
//! | `config`   | small settings the user would miss     | `%APPDATA%`      | `~/Library/Application Support`  | `~/.config`           |
//! | `data`     | databases, user content, exports       | `%LOCALAPPDATA%` | `~/Library/Application Support`  | `~/.local/share`      |
//! | `cache`    | anything that can be rebuilt           | `%LOCALAPPDATA%` + `\cache` | `~/Library/Caches`    | `~/.cache`            |
//! | `logs`     | log files and the crash marker         | `<data>/logs`    | `<data>/logs`                    | `<data>/logs`         |
//!
//! `<APP>_DATA_DIR` (the app name upper-cased, `-` as `_`) moves all four under
//! one folder instead: `<dir>/config`, `<dir>/data`, `<dir>/cache`, `<dir>/logs`.
//! That is the escape hatch for tests, portable installs and pointing a dev
//! build at release data.

mod app_dirs;
pub mod fs;
#[cfg(feature = "logging")]
pub mod logging;

pub use app_dirs::{Adoption, AppDirs, Builder, Channel, DEFAULT_VENDOR, Kind};
