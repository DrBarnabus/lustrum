//! Opens real windows again and again, on a desktop of their own that nobody sees.

#[cfg(windows)]
#[macro_use]
#[path = "../../lustrum-daemon/tests/support/trials.rs"]
mod trials;
#[cfg(windows)]
#[path = "window_place/on_windows.rs"]
mod on_windows;

#[cfg(windows)]
fn main() {
    on_windows::main();
}

#[cfg(not(windows))]
fn main() {
    libtest_mimic::run(&libtest_mimic::Arguments::from_args(), Vec::new()).exit();
}
