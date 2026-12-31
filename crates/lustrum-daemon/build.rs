fn main() {
    if let Some(version) = lustrum_version::set_package_version("../..") {
        lustrum_properties::embed("lustrumd", "Lustrum service", &version);
    }
}
