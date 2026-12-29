use std::time::Instant;

fn main() {
    let started_at = Instant::now();
    tracing_subscriber::fmt().with_writer(std::io::stderr).init();
    lustrum_app::run(started_at);
}
