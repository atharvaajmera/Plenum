// No console, including debug builds and the elevated child. Tests keep a console.
#![cfg_attr(all(windows, not(test)), windows_subsystem = "windows")]

#[cfg(any(windows, test))]
mod rules;
#[cfg(windows)]
mod windows;

fn main() {
    #[cfg(windows)]
    std::process::exit(windows::run());
    #[cfg(not(windows))]
    {
        eprintln!("Plenum firewall setup is Windows-only.");
        std::process::exit(4);
    }
}
