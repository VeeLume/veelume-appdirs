//! One logging setup for every app: log files in [`AppDirs::logs`], stderr in
//! debug builds, a level the user can switch while the app runs, and panics
//! written to the log (plus a marker so the next start can say so).
//!
//! ```no_run
//! # fn main() -> std::io::Result<()> {
//! let dirs = veelume_appdirs::AppDirs::new("hearth")?;
//! let _log = dirs.logging().init()?; // keep it alive: dropping it flushes and stops the file
//! if let Some(panic) = dirs.take_last_crash() {
//!     tracing::warn!(%panic, "the last run ended in a crash");
//! }
//! veelume_appdirs::logging::set_detailed(true); // from a settings toggle
//! # Ok(()) }
//! ```
//!
//! `RUST_LOG`, when set, overrides the level (file and stderr alike).

use std::io;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use tracing_appender::non_blocking::WorkerGuard;
use tracing_subscriber::{
    EnvFilter, Layer, Registry, layer::SubscriberExt as _, reload, util::SubscriberInitExt as _,
};

use crate::AppDirs;

/// A layer added beside the app's own ([`LogBuilder::layer`]), e.g. forwarding
/// to a host. It brings its own filter; the app's level doesn't apply to it.
pub type BoxedLayer = Box<dyn Layer<Registry> + Send + Sync + 'static>;

/// How log files are split.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Rotation {
    /// `<name>.YYYY-MM-DD.log`, a new file each day. For apps that run for days.
    Daily,
    /// `<name>-YYYYMMDD-HHMMSS-<pid>.log`, a new file each start (UTC). For
    /// plugins and tools that start often, so each run reads on its own.
    PerRun,
    /// `<name>.log`, appended to forever. `keep` doesn't apply.
    Never,
}

/// Libraries that say too much at `debug`: with detailed logging they stay at `info`.
pub const DEFAULT_QUIET: &[&str] = &[
    "h2",
    "hyper",
    "hyper_util",
    "reqwest",
    "rustls",
    "mio",
    "tokio",
    "tungstenite",
    "tokio_tungstenite",
    "naga",
    "wgpu_core",
    "wgpu_hal",
    "cosmic_text",
    "usvg",
    "sqlx",
];

/// The marker a panic leaves in the logs folder: the panic's text.
pub const CRASH_FILE: &str = "last-run-crashed.txt";

/// What [`set_detailed`] needs to rebuild the filter.
struct Level {
    handle: reload::Handle<EnvFilter, Registry>,
    normal: String,
    quiet: Vec<String>,
}

static LEVEL: OnceLock<Level> = OnceLock::new();

impl AppDirs {
    /// Set up logging for this app; see [`LogBuilder`] for the defaults.
    pub fn logging(&self) -> LogBuilder<'_> {
        LogBuilder {
            dirs: self,
            file_name: self.app().to_owned(),
            rotation: Rotation::Daily,
            keep: 14,
            stderr: cfg!(debug_assertions),
            level: "info".to_owned(),
            quiet: DEFAULT_QUIET.iter().map(|s| (*s).to_owned()).collect(),
            detailed: false,
            panic_hook: true,
            crash_marker: true,
            version: None,
            former_names: Vec::new(),
            layers: Vec::new(),
        }
    }

    /// What the last run's panic said, if it ended in one. The marker is removed,
    /// so this answers once.
    pub fn take_last_crash(&self) -> Option<String> {
        let marker = self.logs().join(CRASH_FILE);
        let text = std::fs::read_to_string(&marker).ok()?;
        if let Err(error) = std::fs::remove_file(&marker) {
            tracing::warn!(%error, "could not remove the crash marker");
        }
        Some(text)
    }
}

/// Logging settings. Defaults: daily files named after the app, 14 kept, stderr
/// in debug builds, level `info`, panics logged and marked.
#[must_use = "call .init()"]
pub struct LogBuilder<'a> {
    dirs: &'a AppDirs,
    file_name: String,
    rotation: Rotation,
    keep: usize,
    stderr: bool,
    level: String,
    quiet: Vec<String>,
    detailed: bool,
    panic_hook: bool,
    crash_marker: bool,
    version: Option<String>,
    former_names: Vec<String>,
    layers: Vec<BoxedLayer>,
}

impl LogBuilder<'_> {
    /// The file name before the date (default: the app name).
    pub fn file_name(mut self, name: &str) -> Self {
        self.file_name = name.to_owned();
        self
    }

    pub fn rotation(mut self, rotation: Rotation) -> Self {
        self.rotation = rotation;
        self
    }

    /// How many log files to keep (default 14); older ones are deleted.
    pub fn keep(mut self, files: usize) -> Self {
        self.keep = files.max(1);
        self
    }

    /// Also log to stderr (default: in debug builds only). CLIs want `true`.
    pub fn stderr(mut self, on: bool) -> Self {
        self.stderr = on;
        self
    }

    /// The normal level as `EnvFilter` directives, e.g. `"info"` or
    /// `"warn,hearth=info"`. Detailed logging is `debug` regardless.
    pub fn level(mut self, directives: &str) -> Self {
        self.level = directives.to_owned();
        self
    }

    /// Targets kept at `info` in detailed mode (default [`DEFAULT_QUIET`]).
    pub fn quiet<I, S>(mut self, targets: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        self.quiet = targets.into_iter().map(Into::into).collect();
        self
    }

    /// Start in detailed (`debug`) mode, e.g. from a saved setting.
    pub fn detailed(mut self, on: bool) -> Self {
        self.detailed = on;
        self
    }

    /// Log panics (default on).
    pub fn panic_hook(mut self, on: bool) -> Self {
        self.panic_hook = on;
        self
    }

    /// Leave [`CRASH_FILE`] on a panic, for [`AppDirs::take_last_crash`]
    /// (default on). Turn off for test and tooling runs.
    pub fn crash_marker(mut self, on: bool) -> Self {
        self.crash_marker = on;
        self
    }

    /// File names an older version logged under (e.g. `["app"]` for
    /// `app.YYYY-MM-DD.log`). Their files count toward [`keep`](Self::keep)
    /// together with the current ones, and on each start the oldest of them are
    /// deleted, so adopted old logs expire instead of staying forever. Only
    /// former files are ever deleted here; the current ones are pruned as usual.
    pub fn former_names<I, S>(mut self, names: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        self.former_names = names.into_iter().map(Into::into).collect();
        self
    }

    /// The app's version for the first line of each run's log; pass
    /// `env!("CARGO_PKG_VERSION")`.
    pub fn version(mut self, version: &str) -> Self {
        self.version = Some(version.to_owned());
        self
    }

    /// Add a layer beside the file and stderr; it filters itself.
    pub fn layer(mut self, layer: BoxedLayer) -> Self {
        self.layers.push(layer);
        self
    }

    /// Install the global subscriber. Fails only if one is already installed; a
    /// log file that can't be opened is reported on stderr and logging goes on
    /// without it.
    pub fn init(self) -> io::Result<LogGuard> {
        let dir = self.dirs.logs().to_path_buf();
        if !self.former_names.is_empty() {
            prune_former(&dir, &self.file_name, &self.former_names, self.keep);
        }
        let mut file_error = None;
        let (file, guard, path) = match open_writer(&dir, &self.file_name, self.rotation, self.keep)
        {
            Ok((writer, path)) => {
                let (writer, guard) = tracing_appender::non_blocking(writer);
                let layer = tracing_subscriber::fmt::layer()
                    .with_ansi(false)
                    .with_writer(writer)
                    .boxed();
                (Some(layer), Some(guard), path)
            }
            Err(error) => {
                file_error = Some(error);
                (None, None, None)
            }
        };
        let stderr = self
            .stderr
            .then(|| tracing_subscriber::fmt::layer().with_writer(io::stderr).boxed());

        let own: Vec<BoxedLayer> = file.into_iter().chain(stderr).collect();
        let (level, handle) = reload::Layer::new(filter(&self.level, &self.quiet, self.detailed));
        let mut layers: Vec<BoxedLayer> = vec![own.with_filter(level).boxed()];
        layers.extend(self.layers);

        tracing_subscriber::registry()
            .with(layers)
            .try_init()
            .map_err(|e| io::Error::new(io::ErrorKind::AlreadyExists, e))?;

        let _ = LEVEL.set(Level {
            handle,
            normal: self.level,
            quiet: self.quiet,
        });
        if let Some(error) = file_error {
            eprintln!("[{}] no log file in {}: {error}", self.dirs.app(), dir.display());
        }
        if self.panic_hook {
            install_panic_hook(self.crash_marker.then(|| dir.join(CRASH_FILE)));
        }
        tracing::info!(
            app = self.dirs.app(),
            version = self.version.as_deref().unwrap_or("?"),
            channel = ?self.dirs.channel(),
            logs = %dir.display(),
            "logging started"
        );
        if cfg!(debug_assertions) && self.dirs.channel() == crate::Channel::Release {
            tracing::warn!("debug build using the release build's files");
        }
        Ok(LogGuard {
            _guard: guard,
            dir,
            file: path,
        })
    }
}

/// Keeps the log file writing. Hold it for the life of the process: buffered
/// lines are flushed when it drops.
#[must_use = "dropping the guard stops the log file"]
pub struct LogGuard {
    _guard: Option<WorkerGuard>,
    dir: PathBuf,
    file: Option<PathBuf>,
}

impl LogGuard {
    /// The logs folder.
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// This run's file, where it is known ([`Rotation::PerRun`] and [`Rotation::Never`]).
    pub fn file(&self) -> Option<&Path> {
        self.file.as_deref()
    }
}

/// Switch detailed (`debug`) logging on or off while the app runs. `RUST_LOG`,
/// if set, stays in charge. Does nothing before [`LogBuilder::init`].
pub fn set_detailed(detailed: bool) {
    let Some(level) = LEVEL.get() else { return };
    if let Err(error) = level
        .handle
        .reload(filter(&level.normal, &level.quiet, detailed))
    {
        tracing::warn!(%error, "could not change the log level");
        return;
    }
    tracing::info!(detailed, "log level changed");
}

fn filter(normal: &str, quiet: &[String], detailed: bool) -> EnvFilter {
    if let Ok(filter) = EnvFilter::try_from_default_env() {
        return filter;
    }
    let directives = directives(normal, quiet, detailed);
    EnvFilter::try_new(&directives).unwrap_or_else(|error| {
        eprintln!("bad log level {directives:?}: {error}; using info");
        EnvFilter::new("info")
    })
}

fn directives(normal: &str, quiet: &[String], detailed: bool) -> String {
    if !detailed {
        return normal.to_owned();
    }
    std::iter::once("debug".to_owned())
        .chain(quiet.iter().map(|t| format!("{t}=info")))
        .collect::<Vec<_>>()
        .join(",")
}

type Writer = Box<dyn io::Write + Send + 'static>;

fn open_writer(
    dir: &Path,
    name: &str,
    rotation: Rotation,
    keep: usize,
) -> io::Result<(Writer, Option<PathBuf>)> {
    use tracing_appender::rolling;

    std::fs::create_dir_all(dir)?;
    match rotation {
        Rotation::Daily => {
            let appender = rolling::Builder::new()
                .rotation(rolling::Rotation::DAILY)
                .filename_prefix(name)
                .filename_suffix("log")
                .max_log_files(keep)
                .build(dir)
                .map_err(io::Error::other)?;
            Ok((Box::new(appender), None))
        }
        Rotation::Never => {
            let path = dir.join(format!("{name}.log"));
            let file = std::fs::OpenOptions::new().create(true).append(true).open(&path)?;
            Ok((Box::new(file), Some(path)))
        }
        Rotation::PerRun => {
            let prefix = format!("{name}-");
            // Keep `keep` including the one about to be made.
            prune_runs(dir, &prefix, keep.saturating_sub(1));
            let path = dir.join(format!("{prefix}{}-{}.log", utc_stamp(), std::process::id()));
            let file = std::fs::OpenOptions::new().create(true).append(true).open(&path)?;
            Ok((Box::new(file), Some(path)))
        }
    }
}

/// Delete the oldest `<prefix>*.log` files until `keep` are left.
fn prune_runs(dir: &Path, prefix: &str, keep: usize) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    let mut runs: Vec<(std::time::SystemTime, PathBuf)> = entries
        .flatten()
        .filter(|e| {
            let name = e.file_name();
            let name = name.to_string_lossy();
            name.starts_with(prefix) && name.ends_with(".log")
        })
        .map(|e| {
            let modified = e
                .metadata()
                .and_then(|m| m.modified())
                .unwrap_or(std::time::UNIX_EPOCH);
            (modified, e.path())
        })
        .collect();
    runs.sort();
    let excess = runs.len().saturating_sub(keep);
    for (_, path) in runs.into_iter().take(excess) {
        let _ = std::fs::remove_file(path);
    }
}

/// Whether `file` is a log file written under `name` (`name.….log` or `name-….log`).
fn is_log_of(file: &str, name: &str) -> bool {
    file.ends_with(".log")
        && file
            .strip_prefix(name)
            .is_some_and(|rest| rest.starts_with('.') || rest.starts_with('-'))
}

/// Keep the newest `keep` of the current and former log files together; delete
/// the former ones beyond that.
fn prune_former(dir: &Path, current: &str, former: &[String], keep: usize) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    let mut logs: Vec<(std::time::SystemTime, bool, PathBuf)> = entries
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            // A former name can be a prefix of the current one (`gw2` and
            // `gw2-companion`): the current name decides first.
            let is_former = if is_log_of(&name, current) {
                false
            } else if former.iter().any(|f| is_log_of(&name, f)) {
                true
            } else {
                return None;
            };
            let modified = e
                .metadata()
                .and_then(|m| m.modified())
                .unwrap_or(std::time::UNIX_EPOCH);
            Some((modified, is_former, e.path()))
        })
        .collect();
    logs.sort_by_key(|l| std::cmp::Reverse(l.0)); // newest first
    for (_, is_former, path) in logs.into_iter().skip(keep) {
        if is_former {
            let _ = std::fs::remove_file(path);
        }
    }
}

/// `YYYYMMDD-HHMMSS` in UTC, without a date crate.
fn utc_stamp() -> String {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    let (days, rem) = (secs / 86_400, secs % 86_400);
    let (y, m, d) = civil_from_days(days as i64);
    format!(
        "{y:04}{m:02}{d:02}-{:02}{:02}{:02}",
        rem / 3600,
        rem % 3600 / 60,
        rem % 60
    )
}

/// Howard Hinnant's days-since-1970 → (year, month, day).
fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (yoe + era * 400 + i64::from(m <= 2), m, d)
}

fn install_panic_hook(marker: Option<PathBuf>) {
    let default_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let backtrace = std::backtrace::Backtrace::force_capture();
        let thread = std::thread::current();
        tracing::error!(
            panic = %info,
            thread = thread.name().unwrap_or("<unnamed>"),
            %backtrace,
            "panic"
        );
        if let Some(marker) = &marker {
            let _ = std::fs::write(marker, info.to_string());
        }
        default_hook(info);
    }));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detailed_is_debug_with_chatty_libraries_at_info() {
        let quiet = vec!["hyper".to_owned()];
        assert_eq!(directives("warn,hearth=info", &quiet, false), "warn,hearth=info");
        assert_eq!(directives("info", &quiet, true), "debug,hyper=info");
        let all: Vec<String> = DEFAULT_QUIET.iter().map(|s| (*s).to_owned()).collect();
        EnvFilter::try_new(directives("info", &all, true)).unwrap();
    }

    #[test]
    fn civil_dates() {
        assert_eq!(civil_from_days(0), (1970, 1, 1));
        assert_eq!(civil_from_days(19_782), (2024, 2, 29));
        assert_eq!(civil_from_days(20_804), (2026, 12, 17));
    }

    #[test]
    fn per_run_files_are_pruned_to_keep() {
        let tmp = tempfile::tempdir().unwrap();
        for i in 0..5 {
            std::fs::write(tmp.path().join(format!("plugin-{i}.log")), "").unwrap();
            std::thread::sleep(std::time::Duration::from_millis(15));
        }
        std::fs::write(tmp.path().join("other-0.log"), "").unwrap();
        prune_runs(tmp.path(), "plugin-", 2);
        let mut left: Vec<_> = std::fs::read_dir(tmp.path())
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        left.sort();
        assert_eq!(left, ["other-0.log", "plugin-3.log", "plugin-4.log"]);
    }

    #[test]
    fn former_log_files_expire_with_the_current_ones() {
        let tmp = tempfile::tempdir().unwrap();
        let write = |name: &str| {
            std::fs::write(tmp.path().join(name), "").unwrap();
            std::thread::sleep(std::time::Duration::from_millis(15));
        };
        // Oldest first.
        write("app.2026-12-01.log");
        write("app.2026-12-02.log");
        write("gw2.2026-12-02.log"); // a former name that prefixes the current one
        write("gw2-companion.2026-12-03.log");
        write("unrelated.log");
        write("gw2-companion.2026-12-04.log");
        prune_former(tmp.path(), "gw2-companion", &["app".into(), "gw2".into()], 3);

        let mut left: Vec<_> = std::fs::read_dir(tmp.path())
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        left.sort();
        assert_eq!(
            left,
            [
                "gw2-companion.2026-12-03.log",
                "gw2-companion.2026-12-04.log",
                "gw2.2026-12-02.log",
                "unrelated.log",
            ]
        );
    }

    #[test]
    fn a_crash_marker_is_read_once() {
        let tmp = tempfile::tempdir().unwrap();
        let dirs = AppDirs::builder("t").root(tmp.path()).build().unwrap();
        assert_eq!(dirs.take_last_crash(), None);
        std::fs::create_dir_all(dirs.logs()).unwrap();
        std::fs::write(dirs.logs().join(CRASH_FILE), "boom").unwrap();
        assert_eq!(dirs.take_last_crash().as_deref(), Some("boom"));
        assert_eq!(dirs.take_last_crash(), None);
    }
}
