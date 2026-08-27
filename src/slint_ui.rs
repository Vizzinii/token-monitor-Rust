//! Slint GUI — session 1 (B0) skeleton: `include_modules!` opens the empty
//! window from `ui/tokenmon.slint`. Reaches the app through the temporary
//! `dev-gui` subcommand; the eframe GUI is replaced here at milestone B5.

use crate::config;

slint::include_modules!();

/// Opens the empty Slint window.
///
/// NOTE (session 1): `cfg`/`interval_secs` are unused placeholders; later
/// sessions drive scanning, the refresh timer, and the bindings from them.
#[allow(unused_variables)]
pub fn run(cfg: config::Config, interval_secs: u64) -> Result<(), String> {
    let window = MainWindow::new()
        .map_err(|err| format!("could not open the Slint window: {err}"))?;
    window.run().map_err(|err| format!("Slint window error: {err}"))?;
    Ok(())
}