//! Where an app keeps its files.

use std::io;
use std::path::{Path, PathBuf};

/// The vendor folder every app sits under unless [`Builder::vendor`] says otherwise.
/// Reverse-DNS of veelume.icu, as the Stream Deck plugin ids (`icu.veelume.*`).
pub const DEFAULT_VENDOR: &str = "icu.veelume";

/// Which build's files: a debug build never touches a release build's data.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Channel {
    /// `<app>`: what users run.
    Release,
    /// `<app>-dev`: debug builds, so a schema experiment or a wiped cache never
    /// reaches real data.
    Dev,
}

impl Channel {
    /// [`Dev`](Self::Dev) when this crate is built with debug assertions, which
    /// follows the app's profile unless the app overrides profiles per package.
    pub fn current() -> Self {
        if cfg!(debug_assertions) {
            Self::Dev
        } else {
            Self::Release
        }
    }
}

/// One of an app's roots.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Kind {
    /// Small settings files; roams with the Windows profile.
    Config,
    /// Databases, user content, exports; stays on the machine.
    Data,
    /// Anything that can be rebuilt; safe to delete.
    Cache,
    /// Log files.
    Logs,
}

impl Kind {
    pub const ALL: [Kind; 4] = [Kind::Config, Kind::Data, Kind::Cache, Kind::Logs];

    /// The folder name under a [`Builder::root`] override.
    pub fn dir_name(self) -> &'static str {
        match self {
            Kind::Config => "config",
            Kind::Data => "data",
            Kind::Cache => "cache",
            Kind::Logs => "logs",
        }
    }
}

/// An app's folders. Cheap to clone; nothing is created until you ask
/// ([`ensure`](Self::ensure), the `*_file` helpers, or logging).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AppDirs {
    app: String,
    vendor: String,
    channel: Channel,
    profile: Option<String>,
    overridden: bool,
    config: PathBuf,
    data: PathBuf,
    cache: PathBuf,
    logs: PathBuf,
}

impl AppDirs {
    /// The folders for `app` with every default: vendor `icu.veelume`, the build's
    /// [`Channel`], `<APP>_PROFILE` (debug builds only) and `<APP>_DATA_DIR`.
    pub fn new(app: &str) -> io::Result<Self> {
        Self::builder(app).build()
    }

    pub fn builder(app: &str) -> Builder {
        Builder::new(app)
    }

    /// Another app's folders under the same vendor and channel, to read what it
    /// shares (an export, a store). Its own `<APP>_DATA_DIR` applies; no profile.
    pub fn sibling(&self, app: &str) -> io::Result<Self> {
        Builder::new(app)
            .vendor(&self.vendor)
            .channel(self.channel)
            .build()
    }

    pub fn app(&self) -> &str {
        &self.app
    }

    pub fn vendor(&self) -> &str {
        &self.vendor
    }

    pub fn channel(&self) -> Channel {
        self.channel
    }

    pub fn profile(&self) -> Option<&str> {
        self.profile.as_deref()
    }

    /// Whether `<APP>_DATA_DIR` or [`Builder::root`] put everything under one folder.
    pub fn is_overridden(&self) -> bool {
        self.overridden
    }

    /// The folder name: `<app>`, `<app>-dev` or `<app>-dev-<profile>`.
    pub fn folder_name(&self) -> String {
        folder_name(&self.app, self.channel, self.profile.as_deref())
    }

    pub fn get(&self, kind: Kind) -> &Path {
        match kind {
            Kind::Config => &self.config,
            Kind::Data => &self.data,
            Kind::Cache => &self.cache,
            Kind::Logs => &self.logs,
        }
    }

    pub fn config(&self) -> &Path {
        &self.config
    }

    pub fn data(&self) -> &Path {
        &self.data
    }

    pub fn cache(&self) -> &Path {
        &self.cache
    }

    pub fn logs(&self) -> &Path {
        &self.logs
    }

    /// Scratch space: `<cache>/tmp`. Not created; [`clear_cache`](Self::clear_cache)
    /// empties it.
    ///
    /// Deliberately not the system temp dir: on Linux and macOS that is shared by
    /// every user, so a predictable folder there could be made (or symlinked) by
    /// someone else first. The cache is the user's own, and on the same volume as
    /// the data, so a file finished here can be renamed into place.
    pub fn temp(&self) -> PathBuf {
        self.cache.join("tmp")
    }

    /// `name` (may contain `/`) under `kind`, with its parent folder created.
    /// A failure to create it is logged; opening the file will report it.
    pub fn file(&self, kind: Kind, name: impl AsRef<Path>) -> PathBuf {
        let path = self.get(kind).join(name);
        if let Some(parent) = path.parent()
            && let Err(error) = std::fs::create_dir_all(parent)
        {
            tracing::warn!(%error, dir = %parent.display(), "could not create folder");
        }
        path
    }

    pub fn config_file(&self, name: impl AsRef<Path>) -> PathBuf {
        self.file(Kind::Config, name)
    }

    pub fn data_file(&self, name: impl AsRef<Path>) -> PathBuf {
        self.file(Kind::Data, name)
    }

    pub fn cache_file(&self, name: impl AsRef<Path>) -> PathBuf {
        self.file(Kind::Cache, name)
    }

    /// Create all four roots.
    pub fn ensure(&self) -> io::Result<()> {
        for kind in Kind::ALL {
            std::fs::create_dir_all(self.get(kind))?;
        }
        Ok(())
    }

    /// Empty the cache folder (it is left in place, empty).
    pub fn clear_cache(&self) -> io::Result<()> {
        match std::fs::remove_dir_all(&self.cache) {
            Ok(()) => {}
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(e),
        }
        std::fs::create_dir_all(&self.cache)
    }

    /// Move a file or folder an older version kept at `old` to `name` under
    /// `kind`, unless something is already there. See [`crate::fs::adopt`].
    ///
    /// Call it before [`logging`](Self::logging) starts (logging creates the new
    /// logs folder, after which old logs can no longer be adopted), keep what it
    /// returns, and call [`Adoption::log`] once logging is up.
    /// [`Adoption::path`] is where to use the file: the new place, or the old one
    /// if the move failed.
    pub fn adopt(&self, old: impl AsRef<Path>, kind: Kind, name: impl AsRef<Path>) -> Adoption {
        let from = old.as_ref().to_path_buf();
        let to = self.get(kind).join(name);
        let result = crate::fs::adopt(&from, &to);
        Adoption { from, to, result }
    }

    /// Open a folder in the system file manager (Explorer, Finder, or
    /// `xdg-open`), creating it first. For "Open log folder" buttons.
    pub fn reveal(&self, kind: Kind) -> io::Result<()> {
        crate::fs::reveal(self.get(kind))
    }
}

/// What [`AppDirs::adopt`] did, kept so it can be logged once logging is up.
#[derive(Debug)]
pub struct Adoption {
    pub from: PathBuf,
    pub to: PathBuf,
    pub result: io::Result<crate::fs::Adopted>,
}

impl Adoption {
    /// Where to use it: the new place, or the old one if the move failed.
    pub fn path(&self) -> &Path {
        if self.result.is_ok() { &self.to } else { &self.from }
    }

    /// Whether this run moved it.
    pub fn moved(&self) -> bool {
        matches!(self.result, Ok(crate::fs::Adopted::Moved))
    }

    /// Log what happened: a move at `info`, a failure at `error`, nothing to do
    /// at `debug`.
    pub fn log(&self) {
        use crate::fs::Adopted;
        let (from, to) = (self.from.display(), self.to.display());
        match &self.result {
            Ok(Adopted::Moved) => tracing::info!(%from, %to, "moved to the new location"),
            Ok(Adopted::NothingThere) => tracing::debug!(%from, "nothing to move"),
            Ok(Adopted::AlreadyThere) => {
                tracing::debug!(%from, %to, "already at the new location; old one left alone")
            }
            Err(error) => {
                tracing::error!(%error, %from, %to, "could not move; using it where it is")
            }
        }
    }
}

/// Settings for [`AppDirs`].
#[derive(Clone, Debug)]
pub struct Builder {
    app: String,
    vendor: String,
    channel: Option<Channel>,
    profile: Option<String>,
    root: Option<PathBuf>,
    read_env: bool,
}

impl Builder {
    pub fn new(app: &str) -> Self {
        Self {
            app: app.to_owned(),
            vendor: DEFAULT_VENDOR.to_owned(),
            channel: None,
            profile: None,
            root: None,
            read_env: true,
        }
    }

    pub fn vendor(mut self, vendor: &str) -> Self {
        self.vendor = vendor.to_owned();
        self
    }

    /// Force a channel, e.g. a debug build reading release data on purpose.
    /// Wins over `<APP>_CHANNEL`, which does the same from the environment
    /// (`release` or `dev`; debug builds only).
    pub fn channel(mut self, channel: Channel) -> Self {
        self.channel = Some(channel);
        self
    }

    /// A side-by-side instance (`<app>-dev-<profile>`, or `<app>-<profile>` in
    /// release). Wins over `<APP>_PROFILE`.
    pub fn profile(mut self, profile: &str) -> Self {
        self.profile = Some(profile.to_owned());
        self
    }

    /// Put all four roots under `root` (`root/config`, `root/data`, …). Wins over
    /// `<APP>_DATA_DIR`.
    pub fn root(mut self, root: impl Into<PathBuf>) -> Self {
        self.root = Some(root.into());
        self
    }

    /// Ignore `<APP>_DATA_DIR` and `<APP>_PROFILE`.
    pub fn ignore_env(mut self) -> Self {
        self.read_env = false;
        self
    }

    pub fn build(self) -> io::Result<AppDirs> {
        validate_segment("app name", &self.app)?;
        validate_segment("vendor", &self.vendor)?;
        let prefix = env_prefix(&self.app);
        let channel = match self.channel {
            Some(channel) => channel,
            // Like profiles, a dev tool: a release build ignores it.
            None if self.read_env && cfg!(debug_assertions) => {
                match std::env::var(format!("{prefix}_CHANNEL")) {
                    Ok(v) if v.eq_ignore_ascii_case("release") => Channel::Release,
                    Ok(v) if v.eq_ignore_ascii_case("dev") || v.is_empty() => Channel::Dev,
                    Ok(v) => {
                        return Err(io::Error::new(
                            io::ErrorKind::InvalidInput,
                            format!("{prefix}_CHANNEL is {v:?}; use \"release\" or \"dev\""),
                        ));
                    }
                    Err(_) => Channel::current(),
                }
            }
            None => Channel::current(),
        };

        let profile = self.profile.or_else(|| {
            // Profiles from the environment are a dev tool: a release user can't
            // land in a shadow profile by accident.
            (self.read_env && cfg!(debug_assertions))
                .then(|| std::env::var(format!("{prefix}_PROFILE")).ok())
                .flatten()
                .filter(|p| !p.is_empty())
        });
        if let Some(profile) = &profile {
            validate_segment("profile", profile)?;
        }

        let root = self.root.or_else(|| {
            self.read_env
                .then(|| std::env::var_os(format!("{prefix}_DATA_DIR")))
                .flatten()
                .filter(|d| !d.is_empty())
                .map(PathBuf::from)
        });

        let folder = folder_name(&self.app, channel, profile.as_deref());
        let (config, data, cache, logs, overridden) = match root {
            Some(root) => (
                root.join(Kind::Config.dir_name()),
                root.join(Kind::Data.dir_name()),
                root.join(Kind::Cache.dir_name()),
                root.join(Kind::Logs.dir_name()),
                true,
            ),
            None => {
                let under = |base: Option<PathBuf>, what: &str| {
                    base.map(|b| b.join(&self.vendor).join(&folder)).ok_or_else(|| {
                        io::Error::new(
                            io::ErrorKind::NotFound,
                            format!("no {what} folder on this system; set {prefix}_DATA_DIR"),
                        )
                    })
                };
                let config = under(dirs::config_dir(), "config")?;
                let data = under(dirs::data_local_dir(), "local data")?;
                let mut cache = under(dirs::cache_dir(), "cache")?;
                // Windows has no cache folder of its own: it is %LOCALAPPDATA%,
                // the data root. Keep the cache in a subfolder so it can be wiped.
                if cache == data {
                    cache.push("cache");
                }
                let logs = data.join("logs");
                (config, data, cache, logs, false)
            }
        };

        Ok(AppDirs {
            app: self.app,
            vendor: self.vendor,
            channel,
            profile,
            overridden,
            config,
            data,
            cache,
            logs,
        })
    }
}

fn folder_name(app: &str, channel: Channel, profile: Option<&str>) -> String {
    match (channel, profile) {
        (Channel::Release, None) => app.to_owned(),
        (Channel::Release, Some(p)) => format!("{app}-{p}"),
        (Channel::Dev, None) => format!("{app}-dev"),
        (Channel::Dev, Some(p)) => format!("{app}-dev-{p}"),
    }
}

/// `sc-holotable` → `SC_HOLOTABLE`.
pub(crate) fn env_prefix(app: &str) -> String {
    app.chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() {
                c.to_ascii_uppercase()
            } else {
                '_'
            }
        })
        .collect()
}

/// A single, portable folder name: no separators, no `.`/`..`, nothing Windows rejects.
fn validate_segment(what: &str, s: &str) -> io::Result<()> {
    const BAD: &[char] = &['/', '\\', ':', '*', '?', '"', '<', '>', '|'];
    let ok = !s.is_empty()
        && s != "."
        && s != ".."
        && !s.contains(BAD)
        && !s.chars().any(char::is_control)
        && !s.ends_with([' ', '.']);
    if ok {
        Ok(())
    } else {
        Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("{what} {s:?} is not a usable folder name"),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folder_names_keep_dev_and_profiles_apart() {
        assert_eq!(folder_name("hearth", Channel::Release, None), "hearth");
        assert_eq!(folder_name("hearth", Channel::Dev, None), "hearth-dev");
        assert_eq!(folder_name("hearth", Channel::Dev, Some("b")), "hearth-dev-b");
        assert_eq!(folder_name("hearth", Channel::Release, Some("b")), "hearth-b");
    }

    #[test]
    fn env_prefix_is_shouty_snake() {
        assert_eq!(env_prefix("sc-holotable"), "SC_HOLOTABLE");
        assert_eq!(env_prefix("icu.veelume.gw2"), "ICU_VEELUME_GW2");
    }

    #[test]
    fn bad_names_are_refused() {
        for bad in ["", ".", "..", "a/b", "a\\b", "a:b", "trail.", "trail "] {
            assert!(Builder::new(bad).ignore_env().build().is_err(), "{bad:?}");
        }
        assert!(Builder::new("ok").vendor("a/b").ignore_env().build().is_err());
        assert!(Builder::new("ok").profile("..").ignore_env().build().is_err());
    }

    #[test]
    fn a_root_puts_everything_under_one_folder() {
        let dirs = Builder::new("hearth").root("/x").build().unwrap();
        assert!(dirs.is_overridden());
        assert_eq!(dirs.config(), Path::new("/x/config"));
        assert_eq!(dirs.data(), Path::new("/x/data"));
        assert_eq!(dirs.cache(), Path::new("/x/cache"));
        assert_eq!(dirs.logs(), Path::new("/x/logs"));
    }

    #[test]
    fn the_platform_layout_is_vendor_then_folder_and_roots_differ() {
        let dirs = Builder::new("hearth")
            .channel(Channel::Release)
            .ignore_env()
            .build()
            .unwrap();
        for kind in [Kind::Config, Kind::Data] {
            let p = dirs.get(kind);
            assert!(p.ends_with(Path::new("icu.veelume").join("hearth")), "{p:?}");
        }
        assert_ne!(dirs.cache(), dirs.data());
        assert!(dirs.cache().starts_with(dirs::cache_dir().unwrap()));
        assert_eq!(dirs.logs(), dirs.data().join("logs"));
        assert_eq!(dirs.temp(), dirs.cache().join("tmp"));
        #[cfg(windows)]
        {
            assert_eq!(dirs.config(), dirs::config_dir().unwrap().join("icu.veelume/hearth"));
            assert_eq!(dirs.data(), dirs::data_local_dir().unwrap().join("icu.veelume/hearth"));
            assert_eq!(dirs.cache(), dirs.data().join("cache"));
        }
    }

    #[test]
    fn a_sibling_shares_vendor_and_channel() {
        let me = Builder::new("sc-langpatch")
            .vendor("Acme")
            .channel(Channel::Dev)
            .profile("b")
            .ignore_env()
            .build()
            .unwrap();
        let hearth = me.sibling("hearth").unwrap();
        assert_eq!(hearth.vendor(), "Acme");
        assert_eq!(hearth.channel(), Channel::Dev);
        assert_eq!(hearth.profile(), None);
        assert_eq!(hearth.folder_name(), "hearth-dev");
    }

    #[test]
    fn adopt_reports_what_it_did_and_where_to_look() {
        let tmp = tempfile::tempdir().unwrap();
        let dirs = Builder::new("t").root(tmp.path().join("new")).build().unwrap();
        let old = tmp.path().join("old/settings.json");
        std::fs::create_dir_all(old.parent().unwrap()).unwrap();
        std::fs::write(&old, "{}").unwrap();

        let first = dirs.adopt(&old, Kind::Config, "settings.json");
        assert!(first.moved());
        assert_eq!(first.path(), dirs.config().join("settings.json"));
        let again = dirs.adopt(&old, Kind::Config, "settings.json");
        assert!(!again.moved());
        assert_eq!(again.path(), dirs.config().join("settings.json"));

        // An empty name adopts a whole folder as the root itself.
        let old_logs = tmp.path().join("old/logs");
        std::fs::create_dir_all(&old_logs).unwrap();
        std::fs::write(old_logs.join("app.2026-12-01.log"), "x").unwrap();
        let logs = dirs.adopt(&old_logs, Kind::Logs, "");
        assert!(logs.moved(), "{:?}", logs.result);
        assert!(dirs.logs().join("app.2026-12-01.log").is_file());
    }

    #[test]
    fn file_creates_the_parent_and_clear_cache_empties() {
        let tmp = tempfile::tempdir().unwrap();
        let dirs = Builder::new("t").root(tmp.path()).build().unwrap();
        let f = dirs.cache_file("a/b/c.bin");
        assert!(f.parent().unwrap().is_dir());
        std::fs::write(&f, b"x").unwrap();
        dirs.clear_cache().unwrap();
        assert!(dirs.cache().is_dir());
        assert!(!f.exists());
    }
}
