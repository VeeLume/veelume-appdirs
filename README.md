# veelume-appdirs

One folder layout and one logging setup for every Veelume app, so no app has to invent its own
and every app keeps its files in the same, predictable places.

```toml
[dependencies]
veelume-appdirs = { git = "https://github.com/VeeLume/veelume-appdirs" }
```

```rust
use veelume_appdirs::{AppDirs, fs};

fn main() -> std::io::Result<()> {
    let dirs = AppDirs::new("my-app")?;
    let _log = dirs.logging().version(env!("CARGO_PKG_VERSION")).init()?; // hold it

    let db = dirs.data_file("my-app.db"); // parent folder is created
    let path = dirs.config_file("settings.json");
    let mut settings: Settings = fs::load_json(&path); // missing or broken: defaults
    settings.launches += 1;
    fs::save_json(&path, &settings)?; // atomic
    Ok(())
}
```

## The layout

Every app gets four folders under `<base>/icu.veelume/<folder>`. `icu.veelume` is the reverse-DNS
form of veelume.icu. `<folder>` is:

- `my-app` in a release build
- `my-app-dev` in a debug build, so experiments never touch real data
- `my-app-dev-<profile>` with a dev profile, for running two instances side by side

| folder   | for                                     | Windows                          | macOS                                   | Linux                     |
|----------|-----------------------------------------|----------------------------------|-----------------------------------------|---------------------------|
| `config` | small settings; roams with the profile  | `%APPDATA%\icu.veelume\…`        | `~/Library/Application Support/icu.veelume/…` | `~/.config/icu.veelume/…` |
| `data`   | databases, user content, exports        | `%LOCALAPPDATA%\icu.veelume\…`   | `~/Library/Application Support/icu.veelume/…` | `~/.local/share/icu.veelume/…` |
| `cache`  | anything that can be rebuilt            | `%LOCALAPPDATA%\icu.veelume\…\cache` | `~/Library/Caches/icu.veelume/…`    | `~/.cache/icu.veelume/…`  |
| `logs`   | log files and the crash marker          | `<data>\logs`                    | `<data>/logs`                           | `<data>/logs`             |

`dirs.temp()` is `<cache>/tmp`: scratch space that belongs to the user (unlike a shared `/tmp`)
and sits on the same drive as the data, so a finished file can be renamed into place.
`dirs.clear_cache()` empties the cache, `tmp` included.

Which folder? If losing it would annoy the user, it belongs in `config` or `data`. If it is large
or a database, use `data`, not `config`: roaming profiles copy `config` around. If it can be
downloaded or computed again, use `cache`.

### Environment variables

The prefix is the app name in upper case with `-` and `.` as `_` (`my-app` becomes `MY_APP`).

| variable            | effect                                                                                  |
|---------------------|-----------------------------------------------------------------------------------------|
| `MY_APP_DATA_DIR`   | all four folders go under one directory: `<dir>/config`, `<dir>/data`, `<dir>/cache`, `<dir>/logs`. For tests, portable installs, or pointing a dev build at release data. |
| `MY_APP_PROFILE`    | a side-by-side instance (`my-app-dev-<profile>`). Debug builds only.                     |
| `MY_APP_CHANNEL`    | `release` makes a debug build use the release build's files (`dev` is the default). Debug builds only. The two builds then share data, so a schema change in the debug build reaches real data; the log says so with a warning at start. |
| `RUST_LOG`          | overrides the log level.                                                                 |

The builder does the same in code: `AppDirs::builder("my-app").root(dir)`, `.profile("b")`,
`.channel(Channel::Release)`, `.vendor("…")`, `.ignore_env()`.

### Reading another app's files

`dirs.sibling("other-app")?` gives another app's folders in the same vendor and build channel, so
one app can read what another exports without hard-coding paths. A library that owns a store
shared by several apps uses its own name: `AppDirs::new("my-lib")`.

## Logging

`dirs.logging().init()` installs a global [`tracing`](https://docs.rs/tracing) subscriber and
returns a guard to hold for the life of the process.

- **File** in the `logs` folder. Daily files (`my-app.YYYY-MM-DD.log`), 14 kept. For plugins and
  tools that start often, `.rotation(Rotation::PerRun)` writes one file per start. `.keep(n)` sets
  how many stay.
- **Stderr** in debug builds. CLIs turn it on with `.stderr(true)`.
- **Level** `info` by default, or any `EnvFilter` directives with `.level("warn,my_app=info")`.
  `logging::set_detailed(true)` switches to `debug` while the app runs (for a settings toggle),
  keeping chatty libraries such as `hyper` and `wgpu_core` at `info`.
- **Panics** are logged with a backtrace and leave `last-run-crashed.txt`.
  `dirs.take_last_crash()` returns its text once, so the next start can tell the user.
- **Extra layers** with `.layer(…)`, for example forwarding to a host application. They filter
  themselves; the app's level does not apply to them.
- **Open log folder** buttons call `dirs.reveal(Kind::Logs)`, which opens any of the folders in
  Explorer, Finder or `xdg-open`.

## File helpers

| function                     | does                                                                    |
|------------------------------|-------------------------------------------------------------------------|
| `fs::atomic_write`           | writes a hidden sibling, flushes it to disk, renames it over the target |
| `fs::load_json`              | missing or unreadable file gives `T::default()` (logged)                |
| `fs::load_json_or_set_aside` | same, but a broken file is first moved to `<name>.bad-<time>`           |
| `fs::save_json`              | pretty JSON through `atomic_write`                                      |
| `fs::adopt`                  | moves a file or folder from an old location, see below                  |

## Moving an existing app over

```rust
let dirs = AppDirs::new("my-app")?;
// Adopt before logging starts: init creates the new logs folder.
let db = dirs.adopt(old_root.join("my-app.db"), Kind::Data, "my-app.db");
let logs = dirs.adopt(old_root.join("logs"), Kind::Logs, "");
let _log = dirs.logging().former_names(["app"]).init()?;
db.log(); // now the moves end up in the log
logs.log();
open_database(db.path());
```

`adopt` moves a file or folder from where an older version kept it, unless the new place already
has one; the old copy is then left alone. SQLite's `-wal`, `-shm` and `-journal` files come along
with a database, all or nothing: if any part fails to move, what already moved is moved back, so a
database is never separated from its WAL. Across drives it copies, then deletes.

It returns an `Adoption`: `path()` is where to use the file (the new place, or the old one if the
move failed), `moved()` says whether this run moved it, and `log()` writes the outcome. Because the
moves usually happen before logging starts, `adopt` logs nothing by itself; call `log()` after
`init()`.

If the old logs were written under another file name, `.former_names(["app"])` lets them expire:
on each start they count toward `keep` together with the new files, and the oldest former ones
are deleted.

## Features

| feature   | default | adds                                   |
|-----------|---------|----------------------------------------|
| `logging` | yes     | `AppDirs::logging`, `logging::*`       |
| `json`    | yes     | the JSON helpers in `fs`               |

`cargo run --example basic` prints the folders and writes a log line.

## License

MIT
