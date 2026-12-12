//! Logging setup shared by the `rigd` and `rig` binaries.

use tracing_subscriber::EnvFilter;

/// Starts logging to stderr.
///
/// `RUST_LOG` wins when set; otherwise `default_level` (for example `info`)
/// applies. Calling it twice is harmless: the second call does nothing.
pub fn init(default_level: &str) {
    let filter =
        EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new(default_level));
    let _ = tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_writer(std::io::stderr)
        .with_target(false)
        .try_init();
}
