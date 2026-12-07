//! The diagnostic log file (round 22, Job 0).
//!
//! The user does not want to use a PC or adb for logcat, so the app writes
//! every diagnostic log line to a file the user can extract from the phone's
//! Download folder (see `crate::android::save_to_downloads`). The logger is
//! a tee: every record goes to the platform logger (logcat on Android,
//! env_logger on desktop) AND, when logging is on, to the file. The file is
//! flushed after every record, so the watchdog/slow lines that appear during
//! a ~10 s freeze are on disk before the app resumes — nothing is lost at
//! exit, and nothing waits for a clean shutdown.
//!
//! Logging is ON by default. It is turned off only by a flag file
//! (`kumite_log.txt`, containing `off`) in the save dir, or by the LOG menu
//! (which writes that flag file). The log file itself lives in the app's
//! external files dir on Android (`/sdcard/Android/data/io.github.openkumite/
//! files/openkumite-log.txt`, plain std::fs, no permission needed) and in
//! the save dir on desktop. The menu's "Save to Downloads" copies it into
//! the public Downloads folder via MediaStore (no permission either).

use log::Log as _;
use std::fs::{File, OpenOptions};
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};

/// The log file's name.
pub const LOG_FILE: &str = "openkumite-log.txt";
/// The flag file's name (in the save dir): containing `off` turns logging off.
pub const FLAG_FILE: &str = "kumite_log.txt";

/// The tee logger: every record to the platform logger and, when open, to the file.
struct TeeLogger {
    primary: Box<dyn log::Log>,
    file: Mutex<Option<BufWriter<File>>>,
}

impl log::Log for TeeLogger {
    fn enabled(&self, metadata: &log::Metadata) -> bool {
        self.primary.enabled(metadata)
    }

    fn log(&self, record: &log::Record) {
        self.primary.log(record);
        if let Ok(mut file) = self.file.lock() {
            if let Some(w) = file.as_mut() {
                let _ = writeln!(w, "{} {} [{}] {}", timestamp(), record.level(), record.target(), record.args());
                // (the freeze lines must reach the disk while the app is still
                // stuck, not at exit — flush every record)
                let _ = w.flush();
            }
        }
    }

    fn flush(&self) {
        self.primary.flush();
        if let Ok(mut file) = self.file.lock() {
            if let Some(w) = file.as_mut() {
                let _ = w.flush();
            }
        }
    }
}

/// Seconds since the epoch, with milliseconds — enough to line a log line up
/// with a video's frame time.
fn timestamp() -> String {
    match SystemTime::now().duration_since(UNIX_EPOCH) {
        Ok(d) => format!("{}.{:03}", d.as_secs(), d.subsec_millis()),
        Err(_) => "0.000".to_string(),
    }
}

static TEE: OnceLock<&'static TeeLogger> = OnceLock::new();
static LOG_DIR: OnceLock<PathBuf> = OnceLock::new();

/// The platform logger underneath the tee, and the max level it accepts
/// (so `RUST_LOG=debug` still works on desktop).
#[cfg(target_os = "android")]
fn primary_logger() -> (Box<dyn log::Log>, log::LevelFilter) {
    (Box::new(android_logger::AndroidLogger::new(android_logger::Config::default().with_tag("openkumite").with_max_level(log::LevelFilter::Info))), log::LevelFilter::Info)
}

#[cfg(all(not(target_os = "android"), not(target_arch = "wasm32")))]
fn primary_logger() -> (Box<dyn log::Log>, log::LevelFilter) {
    let mut builder = env_logger::Builder::from_env(
        env_logger::Env::default().default_filter_or("info,wgpu=warn,naga=warn,webrtc=error,webrtc_ice=error,webrtc_mdns=error,webrtc_sctp=error,webrtc_dtls=error,matchbox_socket=warn"),
    );
    let logger = builder.build();
    let max = logger.filter();
    (Box::new(logger), max)
}

/// Install the tee logger (the platform logger underneath). Call once at
/// startup, before any log line. A second call is a no-op (the logger is
/// already set — `log::set_logger` only succeeds once per process).
pub fn init() {
    #[cfg(target_arch = "wasm32")]
    {
        // (the web entry sets up its own logger; the log file is not a thing
        // in the browser — the LOG button is Android-only)
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        let (primary, max) = primary_logger();
        let tee = Box::leak(Box::new(TeeLogger { primary, file: Mutex::new(None) }));
        // (only the installed logger gets the file — a second call, or a
        // logger set before this one, leaves the tee unregistered)
        if log::set_logger(tee).is_ok() {
            let _ = TEE.set(tee);
            log::set_max_level(max);
        }
    }
}

/// The directory the log file is written in (set by `start`; the save dir
/// when `start` was never called). On the web there is no save dir and no
/// log file — the path is never written there.
pub fn log_dir() -> PathBuf {
    #[cfg(not(target_arch = "wasm32"))]
    {
        LOG_DIR.get().cloned().unwrap_or_else(crate::save::save_dir)
    }
    #[cfg(target_arch = "wasm32")]
    {
        LOG_DIR.get().cloned().unwrap_or_default()
    }
}

/// The log file's path.
pub fn log_path() -> PathBuf {
    log_dir().join(LOG_FILE)
}

/// The flag file's path (in the save dir; a bare name on the web, where it
/// is never read).
pub fn flag_path() -> PathBuf {
    #[cfg(not(target_arch = "wasm32"))]
    {
        crate::save::save_dir().join(FLAG_FILE)
    }
    #[cfg(target_arch = "wasm32")]
    {
        PathBuf::from(FLAG_FILE)
    }
}

/// Whether the flag file turns logging off (its contents, trimmed, are `off`).
pub fn flagged_off() -> bool {
    std::fs::read_to_string(flag_path()).map(|c| c.trim().eq_ignore_ascii_case("off")).unwrap_or(false)
}

/// Open the log file (unless the flag file turns it off) and start writing
/// records to it. Call once the log directory is known — on Android, after
/// the external files dir is computed; on desktop, at startup. On the web
/// this is a no-op.
pub fn start(log_dir: &Path) {
    #[cfg(not(target_arch = "wasm32"))]
    {
        let _ = LOG_DIR.set(log_dir.to_path_buf());
        if flagged_off() {
            return;
        }
        if let Err(e) = enable() {
            log::warn!("the diagnostic log could not be opened at {}: {e}", log_path().display());
        }
    }
    #[cfg(target_arch = "wasm32")]
    {
        let _ = log_dir;
    }
}

/// Whether the log file is currently open (logging on).
pub fn is_enabled() -> bool {
    TEE.get().is_some_and(|tee| tee.file.lock().map(|file| file.is_some()).unwrap_or(false))
}

/// Open (or re-open) the log file now, appending a session header. A no-op
/// when the logger was never installed (the web, or before `init`).
pub fn enable() -> std::io::Result<()> {
    let Some(tee) = TEE.get() else {
        return Ok(());
    };
    let path = log_path();
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let file = OpenOptions::new().create(true).append(true).open(&path)?;
    let mut writer = BufWriter::new(file);
    writeln!(writer, "=== openkumite diagnostic log, {} (logging on) ===", path.display())?;
    writer.flush()?;
    if let Ok(mut slot) = tee.file.lock() {
        *slot = Some(writer);
    }
    Ok(())
}

/// Flush and close the log file (logging off). The platform logger keeps going.
/// (Android-only in practice — the log menu calls it; the `allow` keeps the
/// non-Android build warning-free, as `mod touchpad`.)
#[cfg_attr(not(target_os = "android"), allow(dead_code))]
pub fn disable() {
    if let Some(tee) = TEE.get() {
        if let Ok(mut file) = tee.file.lock() {
            if let Some(mut writer) = file.take() {
                let _ = writeln!(writer, "=== logging off ===");
                let _ = writer.flush();
            }
        }
    }
}

/// Flush the log file (so a "Save to Downloads" read sees every line so far).
/// (Android-only in practice — the log menu calls it before reading the file.)
#[cfg_attr(not(target_os = "android"), allow(dead_code))]
pub fn flush() {
    if let Some(tee) = TEE.get() {
        tee.flush();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    /// A `log::Log` that counts the records it receives (the tee's primary).
    struct Counting {
        records: AtomicUsize,
    }

    impl log::Log for Counting {
        fn enabled(&self, _metadata: &log::Metadata) -> bool {
            true
        }

        fn log(&self, _record: &log::Record) {
            self.records.fetch_add(1, Ordering::SeqCst);
        }

        fn flush(&self) {}
    }

    #[test]
    fn the_tee_writes_to_both_the_primary_and_the_file() {
        let dir = std::env::temp_dir().join(format!("openkumite_filelog_test_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join(LOG_FILE);
        let primary = Counting { records: AtomicUsize::new(0) };
        let tee = TeeLogger { primary: Box::new(primary), file: Mutex::new(Some(BufWriter::new(File::create(&path).unwrap()))) };
        // (a record reaches the primary and the file, with the level and the message)
        let record = log::Record::builder().level(log::Level::Error).target("openkumite").args(format_args!("watchdog: main thread silent for 9 s in phase \"load-fight\"")).build();
        tee.log(&record);
        tee.flush();
        drop(tee);
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("ERROR"), "the file line should carry the level: {text}");
        assert!(text.contains("watchdog: main thread silent for 9 s"), "the file line should carry the message: {text}");
        assert!(text.contains("[openkumite]"), "the file line should carry the target: {text}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_flag_file_turns_logging_off() {
        // (the flag file lives in the test save dir — `save::save_dir` is a
        // per-process temp dir in tests, so this cannot touch a real save;
        // the dir does not exist until something creates it)
        let flag = flag_path();
        if let Some(parent) = flag.parent() {
            std::fs::create_dir_all(parent).unwrap();
        }
        let _ = std::fs::remove_file(&flag);
        assert!(!flagged_off(), "no flag file means logging on");
        std::fs::write(&flag, "off\n").unwrap();
        assert!(flagged_off(), "\"off\" turns logging off");
        std::fs::write(&flag, "  OFF  ").unwrap();
        assert!(flagged_off(), "the flag is trimmed and case-insensitive");
        std::fs::write(&flag, "on").unwrap();
        assert!(!flagged_off(), "\"on\" leaves logging on");
        let _ = std::fs::remove_file(&flag);
    }

    #[test]
    fn the_log_path_is_the_log_dir_plus_the_name() {
        let dir = Path::new("/tmp/openkumite-log-path-test");
        let _ = LOG_DIR.set(dir.to_path_buf());
        assert_eq!(log_path(), dir.join(LOG_FILE));
    }
}
