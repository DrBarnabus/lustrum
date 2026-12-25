use std::{process::Command, thread};

use lustrum_dataset::Spec;
use sysinfo::System;

use crate::{error::Error, output::print_table};

pub fn describe(spec: Spec) -> Result<(), Error> {
    let mut system = System::new()?;
    system.refresh_cpu_all();
    system.refresh_memory();
    let processor = system.cpus().first().map(|cpu| cpu.brand().trim().to_owned());
    let commit = Command::new("git")
        .args(["describe", "--always", "--dirty", "--exclude", "*"])
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .output()?;
    let rows = [
        ("Processor", processor.unwrap_or_default()),
        ("Threads", thread::available_parallelism()?.to_string()),
        (
            "Memory",
            format!("{:.0} GiB", system.total_memory() as f64 / f64::from(1 << 30)),
        ),
        ("System", System::long_os_version()?),
        ("Commit", String::from_utf8_lossy(&commit.stdout).trim().to_owned()),
        ("Dataset", format!("{} events, seed {}", spec.events, spec.seed)),
    ];
    print_table(
        2,
        &["Machine", ""],
        rows.map(|(name, value)| vec![name.to_owned(), value]),
    );
    Ok(())
}
