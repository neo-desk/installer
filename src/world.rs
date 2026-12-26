//! What the Installer does to this computer and asks of the internet,
//! behind one trait, so that tests and snapshots can stand in for both.

use neo_desktop::control::ipc;
use neo_desktop::update::{Channel, Record, Release};
use neo_xtask::catalog::Listing;
use neo_xtask::launcher::{self, Installed};
use neo_xtask::settings::{self, Setting, Value};
use neo_xtask::uninstall::{self, Trace};
use serde_json::json;

/// NeoToolbox's icon in the tray, once added.
pub trait TrayIcon {
    /// Shows what it found, in its menu.
    fn update(&self, status: &str);
}

impl TrayIcon for crate::tray::Tray {
    fn update(&self, status: &str) {
        crate::tray::Tray::update(self, status);
    }
}

pub trait World: Send + Sync {
    /// The app, if it is on this computer.
    fn installed(&self, app: &Listing) -> Option<Installed>;
    /// The channel the app follows.
    fn channel(&self, app: &Listing, here: Option<&Installed>) -> Channel;
    /// Has the app follow `channel`, in its own settings file.
    fn set_channel(&self, app: &Listing, channel: Channel) -> Result<(), String>;
    /// The newest release of the app on `channel`: slow, so asked from a thread.
    fn latest(&self, app: &Listing, channel: Channel) -> Result<Release, String>;
    /// Installs or updates the app to `release`: slow, so done in a thread.
    fn install(&self, app: &Listing, release: &Release) -> Result<Record, String>;
    /// What the app has left on this computer: every copy, and its settings.
    fn traces(&self, app: &Listing) -> Vec<Trace>;
    /// Removes every copy of the app, and its settings and data when
    /// `with_data`: done in a thread.
    fn uninstall(&self, app: &Listing, with_data: bool) -> Result<(), String>;
    /// Removes the app as `uninstall` does and installs its channel's
    /// release again: slow, so done in a thread.
    fn reinstall(&self, app: &Listing, with_data: bool) -> Result<Record, String>;
    /// The app's settings, each with its value now.
    fn settings(&self, app: &Listing) -> Vec<(Setting, Value)>;
    /// Saves one of the app's settings, in its own settings file.
    fn set_setting(&self, app: &Listing, setting: &Setting, value: &Value) -> Result<(), String>;
    /// The short names of the Neo apps running now.
    fn running(&self) -> Vec<String>;
    /// Whether the running copy of the app is older than the one installed.
    fn restart_due(&self, app: &Listing, here: &Installed) -> bool;
    /// What a restart asked of the running app waits for, if it does.
    fn restart_waiting(&self, app: &Listing) -> Option<String>;
    /// What restarting the running app warns of, if it does: said before a
    /// second press restarts it.
    fn restart_warning(&self, app: &Listing) -> Option<String>;
    /// Asks the running app to start again on the version installed.
    fn restart(&self, app: &Listing) -> Result<(), String>;
    /// Starts NeoToolbox itself again, at once or once nothing would be
    /// lost: then it says what it waits for.
    fn restart_self(&self) -> Option<String>;
    /// Adds the tray icon, showing `status`; what is chosen from it is sent.
    /// An error where there is no tray to show it.
    fn tray(&self, status: &str, send: Box<dyn Fn(crate::tray::TrayAction) + Send + Sync>) -> Result<Box<dyn TrayIcon>, String>;
    /// Asks a running app to look for its update, so that its own Restart
    /// button shows.
    fn nudge(&self, app: &Listing);
}

/// This computer, and the apps' releases on GitHub.
pub struct Real;

impl World for Real {
    fn installed(&self, app: &Listing) -> Option<Installed> {
        launcher::installed(app)
    }

    fn channel(&self, app: &Listing, here: Option<&Installed>) -> Channel {
        launcher::channel(app, here)
    }

    fn set_channel(&self, app: &Listing, channel: Channel) -> Result<(), String> {
        launcher::set_channel(app, channel)
    }

    fn latest(&self, app: &Listing, channel: Channel) -> Result<Release, String> {
        launcher::latest(app, channel)
    }

    fn install(&self, app: &Listing, release: &Release) -> Result<Record, String> {
        launcher::install(app, release)
    }

    fn traces(&self, app: &Listing) -> Vec<Trace> {
        uninstall::traces(app, &uninstall::Places::here())
    }

    fn uninstall(&self, app: &Listing, with_data: bool) -> Result<(), String> {
        uninstall::uninstall(app, with_data).map(|_| ())
    }

    fn reinstall(&self, app: &Listing, with_data: bool) -> Result<Record, String> {
        launcher::reinstall(app, with_data)
    }

    fn settings(&self, app: &Listing) -> Vec<(Setting, Value)> {
        settings::of(app.app.bin).into_iter().map(|s| (s, settings::read(app.app.bin, &s))).collect()
    }

    fn set_setting(&self, app: &Listing, setting: &Setting, value: &Value) -> Result<(), String> {
        settings::write(app.app.bin, setting, value)
    }

    fn running(&self) -> Vec<String> {
        ipc::running()
    }

    fn restart_due(&self, app: &Listing, here: &Installed) -> bool {
        launcher::restart_due(app, here)
    }

    fn restart_waiting(&self, app: &Listing) -> Option<String> {
        launcher::restart_waiting(app)
    }

    fn restart_warning(&self, app: &Listing) -> Option<String> {
        launcher::restart_warning(app)
    }

    fn restart(&self, app: &Listing) -> Result<(), String> {
        launcher::restart(app)
    }

    fn restart_self(&self) -> Option<String> {
        neo_desktop::update::restart_when_free()
    }

    fn tray(&self, status: &str, send: Box<dyn Fn(crate::tray::TrayAction) + Send + Sync>) -> Result<Box<dyn TrayIcon>, String> {
        crate::tray::Tray::new(status, send).map(|t| Box::new(t) as Box<dyn TrayIcon>)
    }

    fn nudge(&self, app: &Listing) {
        let _ = ipc::ask(app.short(), &json!({ "run": format!("{}.updates.check", app.short()), "args": [] }));
    }
}
