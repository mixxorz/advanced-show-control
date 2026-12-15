use super::{AppRoot, SoftwareUpdates, UpdateRestart, UpdateStatus};
use crate::native_ui::theme::{ACCENT_ORANGE, CONSOLE_MUTED, CONSOLE_PANEL, CONSOLE_SECONDARY};
use gpui_kit::component::WindowExt as _;
use gpui_kit::component::{
    IconName,
    button::{Button, ButtonVariants as _},
    progress::Progress,
};
use gpui_kit::{
    Context, InteractiveElement as _, ParentElement as _, PromptLevel, Styled as _, Window,
    prelude::FluentBuilder as _,
};
use gpui_kit::{TestSupportExt as _, div, px, rgb};

use crate::updates::{RELEASES_URL, UpdateState};

// A command can be rejected before the actor publishes anything. Show that failure
// here, and bridge the short gap before the first projected progress snapshot.
#[derive(Default)]
pub(super) enum UpdateRequest {
    #[default]
    Idle,
    Pending(u64, UpdateStatus),
    Projected(u64),
    Failed(String),
}

impl UpdateRequest {
    pub(super) fn projected(&mut self) {
        *self = match *self {
            Self::Pending(id, _) | Self::Projected(id) => Self::Projected(id),
            _ => Self::Idle,
        };
    }

    pub(super) fn finish(&mut self, command_id: u64, error: Option<&str>) -> bool {
        match self {
            Self::Pending(id, _) if *id == command_id => {
                *self = error.map_or(Self::Idle, |reason| Self::Failed(reason.into()));
            }
            Self::Projected(id) if *id == command_id => *self = Self::Idle,
            _ => return false,
        }
        true
    }
}

impl AppRoot {
    pub(super) fn on_software_updates(
        &mut self,
        _: &SoftwareUpdates,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.action_blocked(window, cx) {
            return;
        }
        let latest = self.latest_snapshot.clone();
        let request = self.update_request.clone();
        let root = cx.weak_entity();
        if matches!(
            latest.borrow().updates.status,
            UpdateStatus::Idle | UpdateStatus::UpToDate | UpdateStatus::Error
        ) {
            self.start_update_check(cx);
        }
        window.open_dialog(cx, move |dialog, _, _| {
            let snapshot = latest.borrow();
            let update = &snapshot.updates;
            let request = request.borrow();
            let (status, error) = match &*request {
                UpdateRequest::Pending(_, status) => (status, None),
                UpdateRequest::Failed(reason) => (&UpdateStatus::Error, Some(reason.as_str())),
                _ => (&update.status, update.error.as_deref()),
            };
            let nightly = snapshot.settings.include_nightly_updates;
            let channel = if nightly { "Nightly" } else { "Stable" };
            let installed = installed_label(env!("ASC_RELEASE_ID"), update.current_version.as_deref());
            let available = match &update.available_release {
                Some(tag) => format!("ASC {tag} is available"),
                None => "An update is available".to_string(),
            };
            let (heading, detail, action) = match status {
                UpdateStatus::Idle => (
                    "Check for a newer build",
                    "Only newer builds on this channel will be offered.",
                    Some(("check-updates", "Check for Updates…")),
                ),
                UpdateStatus::Checking => (
                    "Checking for updates…",
                    "You can close this window while the check runs.",
                    None,
                ),
                UpdateStatus::UpToDate => (
                    "You’re up to date",
                    "There’s no newer build on this channel.",
                    Some(("check-updates", "Check Again")),
                ),
                UpdateStatus::Available => (
                    available.as_str(),
                    "You can keep working while the update downloads.",
                    Some(("download-update", "Download Update")),
                ),
                UpdateStatus::Downloading => (
                    "Downloading update…",
                    "You’ll choose when to install and restart.",
                    None,
                ),
                UpdateStatus::Ready => (
                    "Ready to install",
                    "Installation disconnects LV1 and restarts Advanced Show Control. You’ll be asked to save any changes.",
                    Some(("install-update", "Install & Restart")),
                ),
                UpdateStatus::Error => (
                    "Update failed",
                    error.unwrap_or("Please try again."),
                    Some(("retry-update", "Retry")),
                ),
                UpdateStatus::Unavailable => (
                    "Updates unavailable",
                    update.error.as_deref().unwrap_or("Install a packaged release to enable updates."),
                    None,
                ),
            };
            let offered = matches!(status, UpdateStatus::Available | UpdateStatus::Downloading | UpdateStatus::Ready);
            let busy = matches!(status, UpdateStatus::Checking | UpdateStatus::Downloading);
            let dismiss = if offered { "Later" } else { "Close" };
            let heading = heading.to_string();
            let root = root.clone();
            let status = status.clone();
            dialog
                .title("Software Updates")
                .w(px(480.))
                .bg(rgb(CONSOLE_PANEL))
                .overlay_closable(false)
                .on_ok(|_, _, _| false)
                .child(div().flex().flex_col().gap_3()
                    .child(div().text_lg().child(heading.clone()))
                    .child(div().text_sm().text_color(rgb(CONSOLE_SECONDARY)).child(detail.to_owned()))
                    .when(busy, |body| body.child(progress(heading, update.download_percent)))
                    .child(div().flex().justify_between().text_sm().text_color(rgb(CONSOLE_MUTED))
                        .child(format!("Installed  {installed}"))
                        .child(format!("Channel  {channel}")))
                    .when(offered, |body| {
                        let url = match update.available_release.as_deref() {
                            Some(tag) => format!("{RELEASES_URL}/tag/{tag}"),
                            None if nightly => RELEASES_URL.to_owned(),
                            None => format!("{RELEASES_URL}/latest"),
                        };
                        body.child(
                            div().flex().items_center().justify_between()
                                .child(format!("New version  {}", offered_label(update)))
                                .child(
                                    Button::new("release-notes")
                                        .ghost()
                                        .icon(IconName::ExternalLink)
                                        .label("What’s New")
                                        .on_click(move |_, _, cx| cx.open_url(&url)),
                                ),
                        )
                    }))
                .footer(div().flex().justify_end().gap_2()
                    .child(Button::new("dismiss-update").label(dismiss)
                        .on_click(|_, window, cx| window.close_dialog(cx)))
                    .when_some(action, |row, (id, label)| row.child(
                        Button::new(id).primary().label(label).on_click(move |_, window, cx| {
                            let _ = root.update(cx, |app, cx| match status {
                                UpdateStatus::Ready => app.confirm_restart(window, cx),
                                UpdateStatus::Available => {
                                    let id = app.dispatcher.dispatch(|commands| async move {
                                        commands.download_update().await
                                    });
                                    *app.update_request.borrow_mut() = UpdateRequest::Pending(id, UpdateStatus::Downloading);
                                    cx.notify();
                                }
                                _ => app.start_update_check(cx),
                            });
                        }))))
        });
    }

    fn start_update_check(&mut self, cx: &mut Context<Self>) {
        let mut request = self.update_request.borrow_mut();
        if matches!(
            *request,
            UpdateRequest::Pending(..) | UpdateRequest::Projected(_)
        ) {
            return;
        }
        let id = self
            .dispatcher
            .dispatch(|commands| async move { commands.check_for_updates().await });
        *request = UpdateRequest::Pending(id, UpdateStatus::Checking);
        cx.notify();
    }

    fn confirm_restart(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let update = self.latest_snapshot.borrow().updates.clone();
        if update.status != UpdateStatus::Ready {
            return;
        }
        let version = offered_label(&update);
        let detail = format!(
            "Install {version}? Advanced Show Control will disconnect from LV1, quit, and restart. You will be asked to save any unsaved session changes."
        );
        let response = window.prompt(
            PromptLevel::Warning,
            "Update and restart?",
            Some(&detail),
            &["Update and restart", "Cancel"],
            cx,
        );
        cx.spawn(async move |this, cx| {
            if response.await != Ok(0) {
                return;
            }
            let _ = this.update_in(cx, |this, window, cx| {
                if this.latest_snapshot.borrow().updates != update {
                    return;
                }
                window.close_dialog(cx);
                if !this.action_blocked(window, cx) {
                    *this.update_restart.borrow_mut() = UpdateRestart::Preparing {
                        command_id: this.dispatcher.prepare_update_install(),
                    };
                }
            });
        })
        .detach();
    }
}

fn installed_label(release: &str, version: Option<&str>) -> String {
    match (release, version) {
        ("local", None) => "Development build".into(),
        ("local", Some(version)) => format!("Build {version}"),
        (_, Some(version)) => format!("{release} ({version})"),
        (_, None) => release.to_string(),
    }
}

fn offered_label(update: &UpdateState) -> String {
    match (&update.available_release, &update.available_version) {
        (Some(tag), Some(version)) => format!("{tag} ({version})"),
        (_, Some(version)) => version.clone(),
        _ => "the new version".into(),
    }
}

fn progress(heading: String, percent: Option<u8>) -> impl gpui_kit::IntoElement {
    let bar = Progress::new("update-bar")
        .accessibility_label(heading)
        .color(rgb(ACCENT_ORANGE))
        .loading(percent.is_none())
        .when_some(percent, |bar, value| bar.value(f32::from(value)));
    div()
        .id("update-progress")
        .test_support()
        .flex()
        .items_center()
        .gap_3()
        .child(div().flex_1().child(bar))
        .when_some(percent, |row, value| row.child(format!("{value}%")))
}
