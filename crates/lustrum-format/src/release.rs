/// Puts the latest release in place of the one that is installed. To be run in [`UPGRADE_SHELL`].
pub const UPGRADE_COMMAND: &str = if cfg!(windows) {
    concat!(
        "irm ",
        env!("CARGO_PKG_REPOSITORY"),
        "/releases/latest/download/install.ps1 | iex"
    )
} else {
    concat!(
        "curl -fsSL ",
        env!("CARGO_PKG_REPOSITORY"),
        "/releases/latest/download/install.sh | bash"
    )
};

/// To go on "run this in".
pub const UPGRADE_SHELL: &str = if cfg!(windows) { "PowerShell" } else { "a terminal" };

/// What is new in the release with this version.
pub fn release_page(version: &str) -> String {
    concat!(env!("CARGO_PKG_REPOSITORY"), "/releases/tag/v").to_owned() + version
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_command_and_the_page_are_those_of_the_real_repository() {
        let (command, shell) = if cfg!(windows) {
            (
                "irm https://github.com/DrBarnabus/lustrum/releases/latest/download/install.ps1 | iex",
                "PowerShell",
            )
        } else {
            (
                "curl -fsSL https://github.com/DrBarnabus/lustrum/releases/latest/download/install.sh | bash",
                "a terminal",
            )
        };

        assert_eq!((UPGRADE_COMMAND, UPGRADE_SHELL), (command, shell));
        assert_eq!(
            release_page("0.2.1"),
            "https://github.com/DrBarnabus/lustrum/releases/tag/v0.2.1"
        );
    }
}
