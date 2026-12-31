use super::*;

#[test]
fn the_four_numbers_leave_out_what_follows_the_version() {
    for (version, numbers) in [
        ("0.1.1-preview.9+b5bcc5f", "0,1,1,0"),
        ("1.20.3", "1,20,3,0"),
        ("70000.0.1", "65535,0,1,0"),
    ] {
        let resource = resource("lustrum-app", "Lustrum", &Version::parse(version).unwrap());
        for line in [
            format!("FILEVERSION {numbers}\n"),
            format!("PRODUCTVERSION {numbers}\n"),
            format!("VALUE \"FileVersion\", \"{version}\"\n"),
            format!("VALUE \"ProductVersion\", \"{version}\"\n"),
        ] {
            assert!(resource.contains(&line), "{line} isn't in {resource}");
        }
    }
}
