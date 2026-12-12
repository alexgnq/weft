//! Optional microsecond timing log enabled by `WEFT_TIMING=<file>`.
//! Zero-cost (a single `OnceLock` check) when the env var is unset.

use std::fs::File;
use std::io::Write;
use std::sync::{Mutex, OnceLock};
use std::time::Instant;

struct Logger {
    start: Instant,
    file: Mutex<File>,
}

static LOG: OnceLock<Option<Logger>> = OnceLock::new();

fn logger() -> Option<&'static Logger> {
    LOG.get_or_init(|| {
        let path = std::env::var_os("WEFT_TIMING")?;
        if path.is_empty() {
            return None;
        }
        let file = File::create(path).ok()?;
        Some(Logger { start: Instant::now(), file: Mutex::new(file) })
    })
    .as_ref()
}

/// Initializes the t=0 clock if `WEFT_TIMING` is set.
pub fn init() {
    let _ = logger();
}

/// True when `WEFT_TIMING` is active.
pub fn enabled() -> bool {
    logger().is_some()
}

/// Writes one tab-separated line: `<elapsed_us>\t<event>\t<detail>`.
pub fn mark(event: &str, detail: &str) {
    let Some(l) = logger() else { return };
    let us = l.start.elapsed().as_micros();
    if let Ok(mut f) = l.file.lock() {
        let _ = writeln!(f, "{us}\t{event}\t{detail}");
    }
}
