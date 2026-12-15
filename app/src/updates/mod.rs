//! App-lifetime updater owner. Stable uses GitHub's latest-release HTTP assets, avoiding the
//! ten-release GitHub listing limit. Nightly selects the nightly channel (not a merged feed).
//! Turning nightly off waits for a newer stable release; installed versions are never downgraded.
mod actor;
mod backend;
#[cfg(test)]
mod tests;

pub use actor::{UpdatesTask, build_updates_actor};
use serde::Serialize;
use std::sync::{Arc, Mutex};
use tokio::sync::{mpsc, oneshot};

#[derive(Default, Clone, Debug, PartialEq, Serialize)]
pub enum UpdateStatus {
    #[default]
    Idle,
    Checking,
    UpToDate,
    Available,
    Downloading,
    Ready,
    Unavailable,
    Error,
}

#[derive(Default, Clone, Debug, PartialEq, Serialize)]
pub struct UpdateState {
    pub status: UpdateStatus,
    pub download_percent: Option<u8>,
    pub available_release: Option<String>,
    pub available_version: Option<String>,
    pub error: Option<String>,
    pub current_version: Option<String>,
}

pub const RELEASES_URL: &str = "https://github.com/mixxorz/advanced-show-control/releases";

pub type UpdatesHandle = mpsc::Sender<UpdatesCommand>;
#[derive(Debug)]
pub enum UpdatesCommand {
    Check {
        reply: oneshot::Sender<Result<(), String>>,
    },
    Download {
        reply: oneshot::Sender<Result<(), String>>,
    },
    PrepareInstall {
        reply: oneshot::Sender<Result<UpdateInstallPlan, String>>,
    },
}

/// @cc [owner:mixxorz,label:safety] deferred-update-install
/// Creating or preparing a plan MUST NOT launch an installer. Launch MUST wait for process exit,
/// remain non-silent, and restart the application without forwarding process arguments.
/// Preparation MUST retain the staged plan so dropping a prepared copy permits a retry.
#[derive(Clone)]
pub struct UpdateInstallPlan {
    launch: Arc<dyn Fn() -> Result<(), String> + Send + Sync>,
    authority: InstallAuthority,
}
#[derive(Clone)]
enum InstallAuthority {
    Unbound,
    Bound(Arc<PlanAuthority>),
}
#[derive(Clone, Copy, PartialEq, Eq)]
enum UpdateChannel {
    Stable,
    Nightly,
}
impl From<bool> for UpdateChannel {
    fn from(nightly: bool) -> Self {
        if nightly { Self::Nightly } else { Self::Stable }
    }
}
impl UpdateChannel {
    fn nightly(self) -> bool {
        self == Self::Nightly
    }
}

struct PlanAuthority {
    settings: tokio::sync::watch::Receiver<crate::runtime::AppStateSnapshot>,
    channel: UpdateChannel,
}
impl std::fmt::Debug for UpdateInstallPlan {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("UpdateInstallPlan").finish_non_exhaustive()
    }
}
impl UpdateInstallPlan {
    /// @cc [owner:mixxorz,label:safety] issued-update-plan-authority
    /// Launch MUST reject a plan whose channel differs from the current retained update channel.
    /// Returning to the plan's channel MAY make it usable again; intervening toggles are not history.
    pub fn launch_after_exit(self) -> Result<(), String> {
        self.validate()?;
        (self.launch)()
    }

    fn validate(&self) -> Result<(), String> {
        let valid = match &self.authority {
            InstallAuthority::Unbound => false,
            InstallAuthority::Bound(authority) => {
                UpdateChannel::from(authority.settings.borrow().settings.include_nightly_updates)
                    == authority.channel
            }
        };
        if valid {
            Ok(())
        } else {
            Err("The update channel changed; please prepare the update again.".into())
        }
    }

    fn bind(mut self, bus: &crate::runtime::events::AppEventBus, nightly: bool) -> Self {
        self.authority = InstallAuthority::Bound(Arc::new(PlanAuthority {
            settings: bus.state(),
            channel: nightly.into(),
        }));
        self
    }
}

// One bounded in-memory installation intent shared with the native shutdown guard.
// Hosts arm only after successful asynchronous disconnect, inside final dirty-session admission.
// The native quit observer consumes the plan before AppKit exits; event-loop return is not
// guaranteed on macOS. Dropping an unconsumed queue never installs an update.
/// @cc [owner:mixxorz,label:safety;concurrency] bounded-install-admission
/// Arm and take MUST only replace or consume one in-memory plan under a synchronous mutex.
/// Arm MUST synchronously validate backend channel authority before storing a plan.
/// They MUST NOT perform I/O, await an actor, or launch installation.
#[derive(Clone, Default)]
pub struct UpdateInstallQueue(Arc<Mutex<InstallIntent>>);
#[derive(Default)]
enum InstallIntent {
    #[default]
    Unarmed,
    Armed(UpdateInstallPlan),
}
impl UpdateInstallQueue {
    pub fn arm(&self, plan: UpdateInstallPlan) -> Result<(), String> {
        plan.validate()?;
        *self.0.lock().expect("update install queue poisoned") = InstallIntent::Armed(plan);
        Ok(())
    }
    pub fn take(&self) -> Option<UpdateInstallPlan> {
        match std::mem::take(&mut *self.0.lock().expect("update install queue poisoned")) {
            InstallIntent::Unarmed => None,
            InstallIntent::Armed(plan) => Some(plan),
        }
    }
}

#[derive(Debug, PartialEq)]
enum ReleaseSource {
    StableHttp,
    NightlyGithub,
}
struct ReleaseRoute {
    channel: String,
    source: ReleaseSource,
}
fn release_route(nightly: bool, platform: &str) -> ReleaseRoute {
    ReleaseRoute {
        channel: format!("{platform}-{}", if nightly { "nightly" } else { "stable" }),
        source: if nightly {
            ReleaseSource::NightlyGithub
        } else {
            ReleaseSource::StableHttp
        },
    }
}
