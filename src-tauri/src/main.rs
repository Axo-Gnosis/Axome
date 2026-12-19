// Prevents additional console window on Windows in release
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
#![recursion_limit = "256"]

fn main() {
    axome_lib::run(axome_lib::invoke_handler!())
}
