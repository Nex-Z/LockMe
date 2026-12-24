//! Service runtime only. No setup, desktop entry point or credential access.
#![windows_subsystem = "windows"]

mod binding;
mod check;
mod os;
mod radio;
mod registry;
mod service;
mod signal;
mod target;

fn main() {
    let mut args = std::env::args_os().skip(1);
    if args.next().as_deref() != Some(std::ffi::OsStr::new("--service")) || args.next().is_some() {
        std::process::exit(87);
    }
    std::process::exit(service::dispatch() as i32);
}
