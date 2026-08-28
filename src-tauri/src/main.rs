//! Tauri desktop shell entry. The library crate owns the application so the
//! mobile-style entry macro stays optional and the command module is testable.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    tokenmon_tauri_lib::run()
}