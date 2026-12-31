fn main() {
    if let Some(version) = lustrum_version::set_package_version("../..") {
        lustrum_properties::embed("lustrum", "Lustrum command line", &version);
    }
}
