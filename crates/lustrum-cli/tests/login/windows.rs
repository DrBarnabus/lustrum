use std::{path::Path, process::Command};

use super::output_of;

const ENTRY: &str = "Get-CimInstance Win32_StartupCommand | Where-Object Name -eq 'Lustrum'";

fn powershell(script: &str) -> String {
    let script =
        format!("$ErrorActionPreference = 'Stop'; [Console]::OutputEncoding = [Text.Encoding]::UTF8; {script}");
    let output = output_of(Command::new("powershell").args(["-NoProfile", "-NonInteractive", "-Command", &script]));
    output.trim_start_matches('\u{feff}').trim_end().to_owned()
}

pub fn is_registered() -> bool {
    !powershell(&format!("({ENTRY}).Command")).is_empty()
}

pub fn assert_is_registered(service: &Path) {
    let command = powershell(&format!("({ENTRY}).Command"));
    assert_eq!(command, format!("\"{}\"", service.display()));
    let place = powershell(&format!("({ENTRY}).Location"));
    assert!(
        place.starts_with("HKU\\") && place.ends_with(r"CurrentVersion\Run"),
        "{place}"
    );
}

/// Nobody logs in here, so this runs the registered command as Windows would: without a terminal, and without the
/// variables of this process.
pub fn start_as_at_login() {
    let script = format!(
        "$command = ({ENTRY}).Command; \
         (Invoke-CimMethod Win32_Process Create -Arguments @{{ CommandLine = $command }}).ReturnValue"
    );
    assert_eq!(powershell(&script), "0");
}

/// A program with a console would have a `conhost` of its own, and a window.
pub fn assert_has_started(service: &Path) {
    let script = "$services = @(Get-Process lustrumd); \
                  $children = @(Get-CimInstance Win32_Process | Where-Object ParentProcessId -in $services.Id); \
                  \"$($services.Count) $($services.MainWindowHandle) $(@($children | \
                  Where-Object Name -eq 'conhost.exe').Count) $($services.Path)\"";
    assert_eq!(powershell(script), format!("1 0 0 {}", service.display()));
}

pub fn start_again() {
    start_as_at_login();
}

pub fn assert_has_found_another() {
    let count = "@(Get-Process lustrumd).Count";
    super::eventually("the second service has ended", || powershell(count) == "1");
}

pub fn forget() {}
