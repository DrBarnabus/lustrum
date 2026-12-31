use std::env;

const ICON: &str = "icons/logo/lustrum.rc";

fn main() {
    if let Some(version) = lustrum_version::set_package_version("../..") {
        lustrum_properties::embed("lustrum-app", "Lustrum", &version);
    }
    println!("cargo::rerun-if-changed=icons/logo");
    if env::var_os("CARGO_CFG_WINDOWS").is_some()
        && let Err(error) = embed_resource::compile_for(ICON, ["lustrum-app"], embed_resource::NONE).manifest_required()
    {
        println!("cargo::error=the icon can't be put into the program: {error}");
    }
}
