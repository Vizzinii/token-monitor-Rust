//! Tauri desktop shell entry. The library crate owns the application so the
//! mobile-style entry macro stays optional and the command module is testable.
//! Always a GUI subsystem app (debug included) so double-clicking any build
//! never flashes a console window.
#![cfg_attr(windows, windows_subsystem = "windows")]

fn main() {
    tokenmon_tauri_lib::run()
}