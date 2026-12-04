//! Where Níctalope keeps its own files.
//!
//! State, indexes, notes, hooks, plugins and the rest live under [`data_dir`]; the config file is
//! `config::config_path`. Tests and the UI smoke point it elsewhere with `NICTALOPE_DATA_DIR`.

use std::path::PathBuf;

/// The state folder (`NICTALOPE_DATA_DIR`, or the platform data folder plus `nictalope`, e.g.
/// `~/Library/Application Support/nictalope` on macOS).
pub fn data_dir() -> PathBuf {
    if let Some(p) = std::env::var_os("NICTALOPE_DATA_DIR") {
        return PathBuf::from(p);
    }
    dirs::data_dir().unwrap_or_else(|| PathBuf::from(".")).join("nictalope")
}
