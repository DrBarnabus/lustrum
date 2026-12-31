//! A release that is newer than what is installed, and how to get it.

use gpui_kit::{App, FocusHandle, IntoElement, ParentElement, SharedString, Styled, Window, div, px};
use lustrum_format::{UPGRADE_COMMAND, UPGRADE_SHELL, release_page};
use lustrum_model::ServiceStatus;
use semver::Version;

use super::row;
use crate::{
    data::{Outgoing, SendOut},
    ui::{Button, Icon, TextStyles, command},
};

const COPY: &str = "Copy command";

/// The version of the latest release, if nothing that is installed is as new. This program can be older than the service,
/// because a window stays open during an upgrade. One of 0.0.0 doesn't know its version.
pub fn newer_release(status: &ServiceStatus, own: &str) -> Option<String> {
    let version = |text: &str| Version::parse(text).ok();
    let latest = version(status.update.as_ref()?.version.as_ref()?)?;
    let is_plain = latest.pre.is_empty() && latest.build.is_empty();
    let own = version(own).filter(|own| own.cmp_precedence(&Version::new(0, 0, 0)).is_gt())?;
    let mut installed = [Some(own), version(&status.program_version)].into_iter().flatten();
    let is_newer = installed.all(|installed| latest.cmp_precedence(&installed).is_gt());
    (is_plain && is_newer).then(|| latest.to_string())
}

fn what(version: &str) -> String {
    format!("Lustrum {version} is available")
}

/// What a screen reader hears by itself: each release once, even if the service is missing for a while.
#[derive(Debug, Default)]
pub struct Announcer {
    announced: Option<String>,
    text: SharedString,
}

impl Announcer {
    pub fn look(&mut self, newer: Option<&str>) -> SharedString {
        match newer {
            None => self.text = SharedString::default(),
            Some(version) if self.announced.as_deref() == Some(version) => {}
            Some(version) => {
                self.text = what(version).into();
                self.announced = Some(version.to_owned());
            }
        }
        self.text.clone()
    }
}

/// Kept while there is no notice, so that it can be told whether one of its buttons had the focus when it went.
#[derive(Debug, Clone)]
pub struct Focus {
    copy: FocusHandle,
    page: FocusHandle,
}

impl Focus {
    pub fn new(cx: &App) -> Self {
        Self {
            copy: cx.focus_handle(),
            page: cx.focus_handle(),
        }
    }

    pub fn is_within(&self, window: &Window) -> bool {
        self.copy.is_focused(window) || self.page.is_focused(window)
    }
}

pub struct Notice {
    pub newer: String,
    pub own: &'static str,
    pub send_out: SendOut,
    pub is_copied: bool,
    pub focus: Focus,
    pub copy: Box<dyn Fn(&mut App)>,
}

impl Notice {
    pub fn draw(self, cx: &App) -> impl IntoElement + use<> {
        let Self {
            newer,
            own,
            send_out,
            is_copied,
            focus,
            copy,
        } = self;
        let what = what(&newer);
        let how = format!("You have {own}. To upgrade, run this in {UPGRADE_SHELL}:");
        let name = format!("{what}. {how} {UPGRADE_COMMAND}");
        let label = if is_copied { "Copied" } else { COPY };
        let copy = Button::new("copy-command", label, move |_, _, cx| copy(cx))
            .room_for(COPY)
            .read_as(COPY)
            .track_focus(&focus.copy);
        let page = Button::new("whats-new", "What’s new", move |_, _, cx| {
            send_out(Outgoing::Address(&release_page(&newer)), cx);
        })
        .track_focus(&focus.page);
        let lines = div()
            .child(div().strong().child(what))
            .child(how)
            .child(command(UPGRADE_COMMAND, cx).mt(px(6.)).mb(px(8.)))
            .child(div().flex().gap(px(8.)).child(copy.prominent()).child(page.prominent()));
        row(Icon::Update, name, lines, cx).pt_0()
    }
}

#[cfg(test)]
mod tests {
    use lustrum_model::UpdateStatus;

    use super::*;
    use crate::data::stand_in::healthy;

    #[test]
    fn only_a_release_newer_than_both_programs_is_offered() {
        let offered = |latest: &str, service: &str, own: &str| {
            let mut status = healthy();
            status.program_version = service.to_owned();
            status.update = Some(UpdateStatus {
                version: Some(latest.to_owned()),
                ..UpdateStatus::default()
            });
            newer_release(&status, own)
        };

        for (service, own) in [
            ("0.2.0", "0.2.0"),
            ("0.9.0", "0.2.0"),
            ("0.10.0-preview.3+b5bcc5f", "0.10.0-preview.3+b5bcc5f"),
            ("not known", "0.2.0"),
        ] {
            assert_eq!(
                offered("0.10.0", service, own).as_deref(),
                Some("0.10.0"),
                "{service}, {own}"
            );
        }
        for (service, own) in [
            ("0.10.0", "0.9.0"),
            ("0.9.0", "0.10.0"),
            ("0.10.0+b5bcc5f", "0.9.0"),
            ("0.9.0", "0.10.1-preview.1"),
            ("0.9.0", "0.0.0"),
            ("0.9.0", "0.0.0+b5bcc5f"),
            ("0.9.0", "not known"),
        ] {
            assert_eq!(offered("0.10.0", service, own), None, "{service}, {own}");
        }
        for nonsense in [
            "",
            "v0.3.0",
            "0.3",
            "0.3.0\n",
            "0.3.0\u{202e}",
            "0.3.0/../../pear",
            "0.3.0-preview.1",
            "0.3.0+b5bcc5f",
        ] {
            assert_eq!(offered(nonsense, "0.2.0", "0.2.0"), None, "{nonsense:?}");
        }
    }

    #[test]
    fn each_release_is_heard_once() {
        let mut announcer = Announcer::default();
        for (newer, heard) in [
            (None, ""),
            (Some("0.2.1"), "Lustrum 0.2.1 is available"),
            (Some("0.2.1"), "Lustrum 0.2.1 is available"),
            (None, ""),
            (Some("0.2.1"), ""),
            (Some("0.3.0"), "Lustrum 0.3.0 is available"),
        ] {
            assert_eq!(announcer.look(newer), heard, "{newer:?}");
        }
    }
}
