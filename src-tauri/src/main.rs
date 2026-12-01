// Prevents additional console window on Windows in release
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    axome_lib::run(axome_lib::invoke_handler!())
}
