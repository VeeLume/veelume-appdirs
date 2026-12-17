//! The real global subscriber: one per process, so one test in this file.

#![cfg(feature = "logging")]

use veelume_appdirs::{AppDirs, logging};

#[test]
fn logs_to_a_file_switches_level_and_marks_panics() {
    // SAFETY: the only test in this process; nothing else reads the environment.
    unsafe { std::env::remove_var("RUST_LOG") };
    let tmp = tempfile::tempdir().unwrap();
    let dirs = AppDirs::builder("log-test").root(tmp.path()).build().unwrap();

    let guard = dirs
        .logging()
        .rotation(logging::Rotation::PerRun)
        .keep(3)
        .version("9.9.9")
        .init()
        .unwrap();
    let file = guard.file().unwrap().to_path_buf();
    assert!(file.starts_with(dirs.logs()));
    assert!(dirs.logging().init().is_err(), "a second init is refused");

    tracing::debug!("hidden-at-info");
    logging::set_detailed(true);
    tracing::debug!("shown-when-detailed");
    tracing::debug!(target: "hyper", "quiet-library-debug");
    logging::set_detailed(false);
    tracing::debug!("hidden-again");

    let panicked = std::thread::spawn(|| panic!("kaboom")).join();
    assert!(panicked.is_err());

    drop(guard); // flush
    let log = std::fs::read_to_string(&file).unwrap();
    assert!(log.contains("logging started") && log.contains("9.9.9"), "{log}");
    assert!(log.contains("shown-when-detailed"), "{log}");
    assert!(!log.contains("hidden-at-info"), "{log}");
    assert!(!log.contains("hidden-again"), "{log}");
    assert!(!log.contains("quiet-library-debug"), "{log}");
    assert!(log.contains("kaboom"), "{log}");

    assert!(dirs.take_last_crash().unwrap().contains("kaboom"));
    assert_eq!(dirs.take_last_crash(), None);
}
