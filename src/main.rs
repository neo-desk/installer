//! The Installer: every Neo app, the version of it on this computer and
//! the newest on the channel it follows, with a button to install or
//! update each one, or all of them at once.
//!
//!     cargo run -p neo-installer
//!     cargo run -p neo-installer -- --snapshot target/snapshots
//!
//! The apps still update themselves, and each still has its own Install
//! and Restart buttons in its settings; this is the same done for all of
//! them from one place. Installing an app that is not here yet puts it in
//! the app launcher too, as `cargo xtask install` does. What it does to the
//! computer is in `neo_xtask::launcher`, which `neo install` and `neo
//! update` use as well.

// Release builds on Windows open no console window.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod tray;
mod world;

use std::sync::Arc;
use std::time::Duration;

use neo::frp::{Behavior, Event, Mut};
use neo::prelude::*;
use neo::{Inputs, Outputs, Proxy, Reactive, Size};
use neo_desktop::control::{Commands, Effect, Reply};
use neo_desktop::reactive::Shared;
use neo_desktop::update::{Channel, Record, Release};
use neo_desktop::{Desktop, DesktopMsg};
use neo_xtask::catalog::{self, Listing};
use neo_xtask::launcher::{self, Installed};
use neo_xtask::settings::{self as app_settings, Setting, Value};
use neo_xtask::uninstall::{Kind, Trace};
use serde_json::json;

use tray::TrayAction;
use world::{TrayIcon, World};

#[derive(Clone, Debug)]
enum Msg {
    /// Look at every app's channel again.
    Refresh,
    /// What a look at an app's channel found.
    Looked(usize, Channel, Result<Release, String>),
    /// Install or update the app.
    Install(usize),
    /// Update every app that has an update.
    UpdateAll,
    /// What installing the app came to.
    Installed(usize, Result<Record, String>),
    /// Have the app follow another channel.
    Channel(usize, Channel),
    /// Ask before removing these apps; reinstalling them after if `true`.
    Remove(Vec<usize>, bool),
    /// Ask before reinstalling every installed app.
    ReinstallAll,
    /// Whether settings and data go too, in what is being asked.
    WithData(bool),
    /// Do what was asked.
    Confirm,
    /// Put the question away and do nothing.
    Cancel,
    /// Bring the window into sight.
    Show,
    /// Put the window out of sight, with NeoToolbox still running in the tray.
    Hide,
    /// Chosen from the tray icon's menu, or what became of the tray.
    Tray(TrayAction),
    /// End NeoToolbox.
    Quit,
    /// Restart the app, which was updated while it ran.
    Restart(usize),
    /// What asking the app to restart came to.
    Restarted(usize, Result<(), String>),
    /// Show the app's settings.
    Settings(usize),
    /// Save the setting at this place on the settings page.
    SetValue(usize, Value),
    /// What is typed in a setting's text field, not saved yet.
    Draft(usize, String),
    /// Save what was typed in a setting's text field.
    Commit(usize),
    /// Back to the list of apps.
    Back,
    /// What removing, and reinstalling if asked, came to: the version put
    /// back, or none for an app only removed.
    Removed(usize, Result<Option<Record>, String>),
    /// `installer.apps`, answered with every row as it stands.
    Apps(Reply),
    /// The Settings entry and panel every Neo app has.
    Desktop(DesktopMsg),
}

/// What the Installer can be asked to do by name: from a key in its
/// settings file, a hook, or `neo run installer.…`; and what it says
/// happened, for `neo watch installer` and hooks.
fn commands() -> Commands<Msg> {
    Commands::new("neo-installer", "installer")
        .add("refresh", "Looks at every app's channel again.", || Msg::Refresh)
        .effect(Effect::Read)
        .query("apps", "", &format!("list {APP}"), "Every app NeoToolbox lists: whether it is installed, its version and the newest on its channel, and whether that is an update.", |_, reply| Ok(Msg::Apps(reply)))
        .effect(Effect::Read)
        .with("restart", "app: text", "Starts APP again on the version installed, once it was updated while open.", |a| app_index(&a.text(0)?).map(Msg::Restart))
        .effect(Effect::Change)
        .add("show", "Brings the window into sight.", || Msg::Show)
        .effect(Effect::Change)
        .add("hide", "Puts the window out of sight, with NeoToolbox still running in the tray.", || Msg::Hide)
        .effect(Effect::Change)
        .add("quit", "Ends NeoToolbox.", || Msg::Quit)
        .effect(Effect::Change)
        .with("install", "app: text", "Installs APP (files, code, …), or updates it if it is here.", |a| app_index(&a.text(0)?).map(Msg::Install))
        .effect(Effect::Change)
        .add("update-all", "Updates every app that has an update.", || Msg::UpdateAll)
        .effect(Effect::Change)
        .with("channel", "app: text, channel: stable|nightly", "Has APP follow the stable or the nightly channel.", |a| {
            let channel = a.text(1)?;
            Ok(Msg::Channel(app_index(&a.text(0)?)?, Channel::parse(&channel).ok_or_else(|| format!("{channel} is not a channel: stable or nightly"))?))
        })
        .effect(Effect::Change)
        .with("app-settings", "app: text", "Shows APP's settings.", |a| app_index(&a.text(0)?).map(Msg::Settings))
        .effect(Effect::Change)
        .add("back", "Goes back to the list of apps.", || Msg::Back)
        .effect(Effect::Change)
        // Each only asks first, but what it asks to do can't be undone.
        .with("uninstall", "app: text", "Asks before removing every copy of APP.", |a| app_index(&a.text(0)?).map(|i| Msg::Remove(vec![i], false)))
        .effect(Effect::Outward)
        .with("reinstall", "app: text", "Asks before removing every copy of APP and installing it again.", |a| app_index(&a.text(0)?).map(|i| Msg::Remove(vec![i], true)))
        .effect(Effect::Outward)
        .event("installed", "app: text, version: text, updated: bool", "An app was installed, or updated (updated is true).")
        .event("failed", "app: text, error: text", "Installing or updating an app did not work.")
        .desktop(Msg::Desktop)
}

/// An app, as `installer.apps` answers: `app` is its short name, as the
/// other commands take it; `version` what is installed, `newest` what is
/// out on its channel for this computer.
const APP: &str = "{app: text, name: text, installed: bool, version?: text, newest?: text, channel: stable|nightly, update: bool, running: bool}";

fn app_json(r: &Row) -> serde_json::Value {
    let channel = match r.channel {
        Channel::Stable => "stable",
        Channel::Nightly => "nightly",
    };
    json!({
        "app": r.app.short(),
        "name": r.app.app.name,
        "installed": r.here.is_some(),
        "version": r.here.as_ref().and_then(|i| i.record.as_ref()).map(|rec| rec.version.clone()),
        "newest": r.release().filter(|rel| launcher::built_here(r.app, rel)).map(|rel| rel.version.clone()),
        "channel": channel,
        "update": r.has_update(),
        "running": r.running,
    })
}

/// The place in the catalog of the app `name` names.
fn app_index(name: &str) -> Result<usize, String> {
    catalog::find(name).and_then(|l| catalog::here().position(|x| x.app.bin == l.app.bin)).ok_or_else(|| format!("there is no Neo app called {name}"))
}

/// Where a look at an app's channel stands.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Look {
    Checking,
    Found(Release),
    Failed(String),
}

/// What installing an app has come to, in this run of the Installer.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Work {
    Idle,
    Installing(String),
    /// Put in place: the label of what was installed, and whether the app
    /// was running then, so has to be opened again to use it.
    Done {
        label: String,
        restart: bool,
    },
    Failed(String),
    /// Being removed, and installed again when `true`.
    Removing(bool),
    /// Asking the app to start again failed, and why.
    NotRestarted(String),
    /// Removed, by this run of the Installer.
    Gone,
    /// Removed and installed again: the label of what was put back.
    Reinstalled(String),
    /// Removing it did not work, or reinstalling it.
    NotRemoved(String),
}

/// A question before apps are removed: which, what of them was found,
/// and whether their settings and data go too.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Ask {
    apps: Vec<(usize, Vec<Trace>)>,
    again: bool,
    with_data: bool,
}

/// An app's settings page, while it is open: each setting with its value,
/// what is typed and not saved yet, and what went wrong saving.
#[derive(Clone, Debug, PartialEq)]
struct Open {
    app: usize,
    values: Vec<(Setting, Value)>,
    drafts: std::collections::HashMap<usize, String>,
    error: Option<String>,
}

/// One app, as the Installer shows it.
#[derive(Clone, Debug)]
struct Row {
    app: &'static Listing,
    here: Option<Installed>,
    channel: Channel,
    look: Look,
    work: Work,
    running: bool,
    /// Whether the copy that is running is older than the one installed,
    /// and so can be restarted on it from here.
    restart: Restart,
}

/// Restarting an app that was updated while it ran.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Restart {
    No,
    /// It runs an older version than the one installed.
    Due,
    /// Asked to start again.
    Asked,
    /// Asked, and waiting for what it would lose, as NeoCap waits for a recording.
    Waiting(String),
    /// Pressed once, for an app that warns of restarting, as NeoTerm on
    /// Windows can't always see a command running: the warning shows, and
    /// a second press restarts.
    Warned(String),
}

/// NeoToolbox's own program: its row restarts it here, not over its socket.
const ME: &str = "neo-installer";

/// What NeoToolbox waits for before it restarts, read after "restarts
/// once": an app it is installing or removing would be left half done.
fn restart_hold(rows: &[Row]) -> Option<String> {
    let mut busy = rows.iter().filter(|r| r.busy());
    let first = busy.next()?;
    Some(match (busy.next(), &first.work) {
        (None, Work::Installing(_)) => format!("{} is installed", first.app.app.name),
        (None, _) => format!("{} is removed", first.app.app.name),
        (Some(_), _) => "the apps it is working on are done".to_owned(),
    })
}

/// Said under a row whose restart waits, or warns before it goes.
fn restart_note(r: &Row) -> Option<String> {
    match &r.restart {
        Restart::Waiting(why) => Some(waiting_note(r.app.app.name, why)),
        Restart::Warned(warning) => Some(format!("{warning} Press Restart Anyway to restart now.")),
        _ => None,
    }
}

/// Said on a row whose app waits to restart. NeoCap 0.1.5 says only "the
/// recording"; later apps say what has to happen.
fn waiting_note(name: &str, why: &str) -> String {
    let why = if why == "the recording" { "the recording is saved" } else { why };
    format!("{name} restarts once {why}, so that nothing is lost.")
}

impl PartialEq for Row {
    fn eq(&self, o: &Self) -> bool {
        self.app.app.bin == o.app.app.bin && self.here == o.here && self.channel == o.channel && self.look == o.look && self.work == o.work && self.running == o.running && self.restart == o.restart
    }
}

impl Row {
    fn release(&self) -> Option<&Release> {
        match &self.look {
            Look::Found(r) => Some(r),
            _ => None,
        }
    }

    /// The release to install: one newer than what is here, or any for an
    /// app that is not here.
    fn offer(&self) -> Option<&Release> {
        let r = self.release().filter(|r| launcher::built_here(self.app, r))?;
        match &self.here {
            None => Some(r),
            Some(i) => launcher::is_update(self.app, i, r, self.channel).then_some(r),
        }
    }

    /// The release out on the channel that has no program for this
    /// computer yet: its Mac build comes after the others, once one of
    /// GitHub's Macs is free.
    fn coming(&self) -> Option<&Release> {
        self.release().filter(|r| !launcher::built_here(self.app, r))
    }

    fn has_update(&self) -> bool {
        self.here.is_some() && self.offer().is_some()
    }

    /// Whether the app's channel has had no release yet, as GitHub says of
    /// a repository that has never released.
    fn unreleased(&self) -> bool {
        matches!(&self.look, Look::Failed(e) if e.starts_with("there is no "))
    }

    fn busy(&self) -> bool {
        matches!(self.work, Work::Installing(_) | Work::Removing(_))
    }

    /// Whether it can be uninstalled or reinstalled from here: an app that
    /// is here, other than the Installer, which updates itself.
    fn removable(&self) -> bool {
        self.here.is_some() && self.app.app.bin != "neo-installer" && !self.busy()
    }

    /// An app open in a window, which is to be quit before it is removed;
    /// one running in the background is closed for it.
    fn open_in_a_window(&self) -> bool {
        self.running && !self.app.app.background
    }

    /// The version on this computer, said for the user.
    fn installed_label(&self) -> String {
        match (&self.here, &self.work) {
            (_, Work::Done { label, .. } | Work::Reinstalled(label)) => label.clone(),
            (None, _) => "Not installed".into(),
            (Some(i), _) => i.record.as_ref().map_or_else(|| "Version not known yet".into(), Record::label),
        }
    }
}

/// Every app, and what the Installer is doing about them.
struct Board {
    rows: Vec<Row>,
    world: Arc<dyn World>,
    /// For the threads that look and install to answer through.
    proxy: Option<Proxy<Msg>>,
    /// The question before removing apps, while it is being asked.
    ask: Option<Ask>,
    /// The app whose settings are shown, while they are.
    open: Option<Open>,
    /// The tray icon, where there is a tray to show it.
    tray: Option<Box<dyn TrayIcon>>,
    /// Whether the tray that shows the icon is there now (Linux's can go).
    tray_here: bool,
    /// Whether adding the tray icon was tried.
    tray_tried: bool,
    /// What the tray icon's menu says last.
    tray_said: String,
    /// Whether the window is in sight.
    in_sight: bool,
    /// Asked to end.
    quit: bool,
}

impl Board {
    fn new(world: Arc<dyn World>) -> Self {
        let rows = catalog::here().map(|app| Row { app, here: None, channel: Channel::Stable, look: Look::Checking, work: Work::Idle, running: false, restart: Restart::No }).collect();
        let mut board = Self { rows, world, proxy: None, ask: None, open: None, tray: None, tray_here: false, tray_tried: false, tray_said: String::new(), in_sight: true, quit: false };
        board.scan();
        board
    }

    /// Reads what is installed, the channels and what is running again.
    /// Returns whether any of it changed.
    fn scan(&mut self) -> bool {
        let running = self.world.running();
        let mut changed = false;
        let mut look = vec![];
        for row in &mut self.rows {
            let here = self.world.installed(row.app);
            let channel = self.world.channel(row.app, here.as_ref());
            let is_running = running.iter().any(|r| r == row.app.short());
            let due = is_running && here.as_ref().is_some_and(|h| self.world.restart_due(row.app, h));
            let restart = match (due, self.world.restart_waiting(row.app), &row.restart) {
                (false, _, _) => Restart::No,
                (true, Some(why), _) => Restart::Waiting(why),
                (true, None, Restart::Asked) => Restart::Asked,
                // Shown until the app stops warning, as when it sees what
                // it would stop and waits for it instead.
                (true, None, Restart::Warned(_)) => self.world.restart_warning(row.app).map_or(Restart::Due, Restart::Warned),
                // It waited, and now warns rather than restarting, as
                // NeoTerm does once a program it saw ends: the warning is
                // said, for one press to restart.
                (true, None, Restart::Waiting(_)) => self.world.restart_warning(row.app).map_or(Restart::Due, Restart::Warned),
                (true, None, _) => Restart::Due,
            };
            if row.here != here || row.running != is_running || row.restart != restart {
                (row.here, row.running, row.restart, changed) = (here, is_running, restart, true);
            }
            if row.channel != channel {
                // Changed in the app's own settings, or in Settings: the
                // release found for the old channel is no longer the one.
                (row.channel, row.look, changed) = (channel, Look::Checking, true);
                look.push((row.app, channel));
            }
        }
        for (app, channel) in look {
            self.look_at(app, channel);
        }
        changed
    }

    fn index(&self, app: &Listing) -> usize {
        self.rows.iter().position(|r| r.app.app.bin == app.app.bin).unwrap_or(0)
    }

    /// Looks at the app's channel, in a thread that answers with `Looked`.
    fn look_at(&self, app: &'static Listing, channel: Channel) {
        let Some(proxy) = self.proxy.clone() else { return };
        let (world, i) = (self.world.clone(), self.index(app));
        std::thread::spawn(move || proxy.send(Msg::Looked(i, channel, world.latest(app, channel))));
    }

    fn refresh(&mut self) -> bool {
        self.scan();
        for i in 0..self.rows.len() {
            self.rows[i].look = Look::Checking;
            self.look_at(self.rows[i].app, self.rows[i].channel);
        }
        true
    }

    fn install(&mut self, i: usize) -> bool {
        let Some(row) = self.rows.get(i) else { return false };
        let (Some(release), false, Some(proxy)) = (row.offer().cloned(), row.busy(), self.proxy.clone()) else { return false };
        let (world, app) = (self.world.clone(), row.app);
        self.rows[i].work = Work::Installing(release.label());
        std::thread::spawn(move || proxy.send(Msg::Installed(i, world.install(app, &release))));
        true
    }

    /// What NeoToolbox found, in a line for the tray icon's menu.
    fn status(&self) -> String {
        if self.rows.iter().any(|r| matches!(r.look, Look::Checking)) {
            return "Checking for updates…".to_owned();
        }
        match self.rows.iter().filter(|r| r.has_update()).count() {
            0 => "Everything is up to date".to_owned(),
            1 => "1 update ready".to_owned(),
            n => format!("{n} updates ready"),
        }
    }

    /// Adds the tray icon. No icon is not fatal: closing the window then
    /// ends NeoToolbox, as before, since nothing could bring it back.
    /// Tried once, once the threads can answer.
    fn add_tray(&mut self) {
        if self.tray_tried {
            return;
        }
        let Some(proxy) = self.proxy.clone() else { return };
        self.tray_tried = true;
        self.tray_said = self.status();
        match self.world.tray(&self.tray_said, Box::new(move |action| {
            proxy.send(Msg::Tray(action));
        })) {
            Ok(tray) => {
                self.tray = Some(tray);
                self.tray_here = true;
            }
            Err(e) => eprintln!("neo-installer: no tray icon: {e}"),
        }
    }

    /// Tells the tray icon what was found, when that has changed.
    fn tell_tray(&mut self) {
        let now = self.status();
        if let Some(tray) = &self.tray
            && now != self.tray_said
        {
            tray.update(&now);
            self.tray_said = now;
        }
    }

    /// Closing the window only puts it out of sight while the tray icon
    /// can bring it back; NeoToolbox goes on checking for updates there.
    fn on_close(&self) -> Option<Msg> {
        (self.tray.is_some() && self.tray_here).then_some(Msg::Hide)
    }

    fn step(&mut self, m: Msg) -> bool {
        match m {
            Msg::Show => !std::mem::replace(&mut self.in_sight, true),
            Msg::Hide => std::mem::replace(&mut self.in_sight, false),
            Msg::Quit => !std::mem::replace(&mut self.quit, true),
            Msg::Tray(TrayAction::Open) => self.step(Msg::Show),
            Msg::Tray(TrayAction::Check) => self.refresh(),
            Msg::Tray(TrayAction::Quit) => self.step(Msg::Quit),
            Msg::Tray(TrayAction::Gone) => {
                self.tray_here = false;
                // Out of sight, it could not be reached now.
                self.step(Msg::Show);
                true
            }
            Msg::Tray(TrayAction::Back) => !std::mem::replace(&mut self.tray_here, true),
            Msg::Refresh => self.refresh(),
            Msg::Looked(i, channel, found) => match self.rows.get_mut(i) {
                // An answer for a channel the app has since left is dropped.
                Some(row) if row.channel == channel => {
                    row.look = match found {
                        Ok(r) => Look::Found(r),
                        Err(e) => Look::Failed(e),
                    };
                    true
                }
                _ => false,
            },
            Msg::Install(i) => self.install(i),
            Msg::UpdateAll => {
                let behind: Vec<usize> = (0..self.rows.len()).filter(|&i| self.rows[i].has_update()).collect();
                behind.into_iter().fold(false, |any, i| self.install(i) | any)
            }
            Msg::Installed(i, done) => {
                let Some(row) = self.rows.get_mut(i) else { return false };
                row.work = match done {
                    Ok(record) => {
                        if row.running {
                            self.world.nudge(row.app);
                        }
                        Work::Done { label: record.label(), restart: row.running }
                    }
                    Err(e) => Work::Failed(e),
                };
                self.scan();
                true
            }
            Msg::Channel(i, channel) => {
                let Some(row) = self.rows.get_mut(i) else { return false };
                if row.channel == channel {
                    return false;
                }
                if let Err(e) = self.world.set_channel(row.app, channel) {
                    row.work = Work::Failed(e);
                    return true;
                }
                (row.channel, row.look, row.work) = (channel, Look::Checking, Work::Idle);
                let app = row.app;
                self.look_at(app, channel);
                true
            }
            Msg::Restart(i) => {
                let Some(row) = self.rows.get_mut(i).filter(|r| matches!(r.restart, Restart::Due | Restart::Warned(_))) else { return false };
                row.work = Work::Idle;
                // An app that warns of restarting: the first press says so.
                if row.restart == Restart::Due
                    && let Some(warning) = self.world.restart_warning(row.app)
                {
                    row.restart = Restart::Warned(warning);
                    return true;
                }
                if row.app.app.bin == ME {
                    // Starts again here, or once what it installs is in place.
                    row.restart = match self.world.restart_self() {
                        Some(why) => Restart::Waiting(why),
                        None => Restart::Asked,
                    };
                    return true;
                }
                row.restart = Restart::Asked;
                let (world, app, proxy) = (self.world.clone(), row.app, self.proxy.clone());
                std::thread::spawn(move || {
                    let r = world.restart(app);
                    if let Some(proxy) = proxy {
                        proxy.send(Msg::Restarted(i, r));
                    }
                });
                true
            }
            Msg::Restarted(i, r) => {
                let Some(row) = self.rows.get_mut(i) else { return false };
                if let Err(e) = r {
                    (row.restart, row.work) = (Restart::Due, Work::NotRestarted(e));
                }
                true
            }
            Msg::Settings(i) => {
                let Some(row) = self.rows.get(i).filter(|r| r.here.is_some()) else { return false };
                self.open = Some(Open { app: i, values: self.world.settings(row.app), drafts: Default::default(), error: None });
                true
            }
            Msg::Back => self.open.take().is_some(),
            Msg::Draft(k, text) => match &mut self.open {
                Some(open) => {
                    open.drafts.insert(k, text);
                    true
                }
                None => false,
            },
            Msg::Commit(k) => {
                let Some(text) = self.open.as_mut().and_then(|o| o.drafts.remove(&k)) else { return false };
                self.step(Msg::SetValue(k, Value::Text(text)))
            }
            Msg::SetValue(k, value) => {
                let Some(open) = &mut self.open else { return false };
                let Some((setting, _)) = open.values.get(k).cloned() else { return false };
                let app = self.rows[open.app].app;
                open.error = self.world.set_setting(app, &setting, &value).err();
                // Read back, as the app will read it: a number kept in range.
                open.values = self.world.settings(app);
                open.drafts.remove(&k);
                // A channel changed here is the row's too.
                self.scan();
                true
            }
            Msg::Remove(apps, again) => {
                let apps: Vec<(usize, Vec<Trace>)> = apps.into_iter().filter(|&i| self.rows.get(i).is_some_and(Row::removable)).map(|i| (i, self.world.traces(self.rows[i].app))).collect();
                if apps.is_empty() {
                    return false;
                }
                self.ask = Some(Ask { apps, again, with_data: false });
                true
            }
            Msg::ReinstallAll => {
                let all = (0..self.rows.len()).filter(|&i| self.rows[i].removable()).collect();
                self.step(Msg::Remove(all, true))
            }
            Msg::WithData(on) => match &mut self.ask {
                Some(ask) if ask.with_data != on => {
                    ask.with_data = on;
                    true
                }
                _ => false,
            },
            Msg::Cancel => self.ask.take().is_some(),
            Msg::Confirm => {
                let (Some(ask), Some(proxy)) = (self.ask.take(), self.proxy.clone()) else { return false };
                for (i, _) in ask.apps {
                    let row = &mut self.rows[i];
                    if row.open_in_a_window() || row.busy() {
                        continue;
                    }
                    row.work = Work::Removing(ask.again);
                    let (world, app, proxy, again, with_data) = (self.world.clone(), row.app, proxy.clone(), ask.again, ask.with_data);
                    std::thread::spawn(move || {
                        let done = if again { world.reinstall(app, with_data).map(Some) } else { world.uninstall(app, with_data).map(|()| None) };
                        proxy.send(Msg::Removed(i, done))
                    });
                }
                true
            }
            Msg::Removed(i, done) => {
                let Some(row) = self.rows.get_mut(i) else { return false };
                row.work = match done {
                    Ok(Some(record)) => Work::Reinstalled(record.label()),
                    Ok(None) => Work::Gone,
                    Err(e) => Work::NotRemoved(e),
                };
                self.scan();
                true
            }
            Msg::Desktop(_) | Msg::Apps(_) => false,
        }
    }
}

/// The Installer, as it starts.
struct App {
    desktop: Desktop,
    world: Arc<dyn World>,
}

/// What a running Installer hands back, for tests to look at.
#[allow(dead_code)]
struct Running {
    board: Mut<Board>,
    rows: Behavior<Vec<Row>>,
    title: Behavior<String>,
    shared: Shared<Msg>,
}

/// How often what is installed and running is read again, so that an app
/// that updated itself, or was opened or closed, shows as it is.
const RESCAN: Duration = Duration::from_secs(2);

impl Reactive for App {
    type Message = Msg;
    type Handle = Running;

    fn build(self, io: Inputs<Msg>) -> (Outputs<Msg>, Running) {
        let shared = Shared::with(&io, self.desktop, commands(), io.ui.filter_map(|m| if let Msg::Desktop(d) = m { Some(d) } else { None }));
        let board = Mut::new(Board::new(self.world));
        // Started: the threads can answer now, so every channel is looked at.
        board.on(&io.started, |b, proxy| {
            b.proxy = Some(proxy);
            let changed = b.refresh();
            // On macOS the menu bar icon waits for the event loop to run,
            // which the first message or look shows.
            if !cfg!(target_os = "macos") {
                b.add_tray();
            }
            changed
        });
        board.on(&io.ui, |b, m| {
            let changed = b.step(m);
            neo_desktop::update::hold_restart(restart_hold(&b.rows).as_deref());
            b.add_tray();
            b.tell_tray();
            changed
        });
        board.on(&Event::every(RESCAN), |b, ()| {
            let changed = b.scan();
            b.add_tray();
            b.tell_tray();
            changed
        });
        // Closing the window, while the tray icon can bring it back, hides it.
        let close = io.close_requested.snapshot(&board.map(|b| b.on_close()), |(), m| m).filter_map(|m| m);
        board.on(&close, Board::step);
        // Opened again while running: from the Dock on a Mac.
        board.on(&io.reopened, |b, ()| b.step(Msg::Show));
        let rows = board.map(|b| b.rows.clone());
        let asked = io.ui.filter_map(|m| if let Msg::Apps(r) = m { Some(r) } else { None });
        shared.answer(&asked, &rows, |rows| json!(rows.iter().map(app_json).collect::<Vec<_>>()));

        // What was installed or failed, for `neo watch` and hooks.
        let done = io
            .ui
            .filter_map(|m| if let Msg::Installed(i, r) = m { Some((i, r)) } else { None })
            .snapshot(&rows, |(i, r), rows| (rows.get(i).map(|row| row.app.short()).unwrap_or_default(), rows.get(i).is_some_and(|row| row.here.is_some()), r));
        shared.emit(&done.filter_map(|(app, updated, r)| r.ok().map(|r| (app, updated, r))), "installed", |(app, updated, r)| json!({ "app": app, "version": r.label(), "updated": updated }));
        shared.emit(&done.filter_map(|(app, _, r)| r.err().map(|e| (app, e))), "failed", |(app, error)| json!({ "app": app, "error": error }));

        let view = board.map(|b| page(&b.rows, b.ask.as_ref(), b.open.as_ref()));
        let mut out = Outputs::new(shared.with_settings(&view, "NeoToolbox Settings", Msg::Desktop));
        let title = rows.map(|rows| match rows.iter().filter(|r| r.has_update()).count() {
            0 => "NeoToolbox".to_owned(),
            1 => "NeoToolbox — 1 update".to_owned(),
            n => format!("NeoToolbox — {n} updates"),
        });
        out.title = title.clone();
        out.window = WindowSettings { size: Size::new(880.0, 680.0), min_size: Some(Size::new(640.0, 460.0)), app_id: Some("org.neo.Installer".into()), ..Default::default() };
        out.window_state = board.map(|b| WindowState { visible: b.in_sight, ..WindowState::default() });
        out.keep_open = board.map(|b| b.on_close().is_some());
        out.should_exit = board.map(|b| b.quit);
        // NeoToolbox is ended from its tray icon while it has one; the
        // window's own menu then only puts the window away.
        out.menus = board.map(|b| vec![Menu::new("File").push(if b.on_close().is_some() { MenuEntry::new("Close Window", Msg::Hide).shortcut(Shortcut::command("w")) } else { MenuEntry::new("Quit NeoToolbox", Msg::Quit).shortcut(Shortcut::command("q")) })]);
        out.on_key = shared.on_key(|_| None);
        shared.dress(&mut out, &io, Msg::Desktop);
        // The look Chris asked for: dark, flat, with a warm accent and pill
        // shaped controls, as in the FRP tour; whatever the desktop's scheme.
        neo::themed(&mut out, &shared.theme(&io).map(|t| Theme { scheme: Scheme::Dark, accent: Accent::Custom { light: Color::hex(0xB4532F), dark: Color::hex(0xD97757) }, ..t }));
        (out, Running { board, rows, title, shared })
    }
}

// The look: flat fills with no borders or shadows, and controls shaped as
// rounded pills, in the dark tones of the Claude app.
const WINDOW: u32 = 0x262624;
const CARD: u32 = 0x30302E;
const CHIP: u32 = 0x3D3D3A;
const PILL: f32 = 999.0;

fn card(child: impl Into<Element<Msg>>) -> Container<Msg> {
    container(child).background(Background::Color(Color::hex(CARD))).radius(18.0)
}

/// The main action: a pill filled with the accent.
fn primary(label: &str, msg: Option<Msg>) -> Element<Msg> {
    button(label).kind(ButtonKind::Accent).radius(PILL).padding([18.0, 7.0]).on_press_maybe(msg).into()
}

/// A secondary action: a flat pill.
fn pill(child: impl Into<Element<Msg>>, msg: Option<Msg>) -> Element<Msg> {
    container(Button::new(child).kind(ButtonKind::Ghost).radius(PILL).padding([14.0, 7.0]).on_press_maybe(msg)).background(Background::Color(Color::hex(CHIP))).radius(PILL).into()
}

/// A quiet action: words that can be pressed, for what is done rarely.
fn quiet(label: &str, msg: Msg) -> Element<Msg> {
    Button::new(text(label).role(TextRole::Caption).tone(Tone::Muted)).kind(ButtonKind::Ghost).radius(PILL).padding([8.0, 3.0]).on_press(msg).into()
}

/// Stable or nightly, as a pair of pills in a pill.
fn channel_switch(i: usize, chosen: Channel, enabled: bool) -> Element<Msg> {
    let mut pair = row().spacing(2.0);
    for channel in Channel::ALL {
        let on = channel == chosen;
        let b = Button::new(text(channel.name()).role(TextRole::Caption).tone(if on { Tone::Inherit } else { Tone::Muted }))
            .kind(ButtonKind::Ghost)
            .radius(PILL)
            .padding([11.0, 4.0])
            // The chosen one too, so that it does not look turned off.
            .on_press_maybe(enabled.then_some(Msg::Channel(i, channel)));
        pair = pair.push(container(b).background(if on { Background::Color(Color::hex(0x55554F)) } else { Background::None }).radius(PILL));
    }
    container(pair).background(Background::Color(Color::hex(CHIP))).radius(PILL).padding(3.0).into()
}

/// The app's icon: its glyph on its colour, as a small rounded tile.
fn tile(app: &Listing) -> Element<Msg> {
    container(icon(app.app.glyph).size(22.0)).background(Background::Color(app.app.bottom)).radius(12.0).width(44.0).height(44.0).center().into()
}

fn row_view(i: usize, r: &Row) -> Element<Msg> {
    let name = column().spacing(3.0).width(Length::Fill).push(text(r.app.app.name).role(TextRole::Strong).no_wrap()).push(text(r.app.about()).role(TextRole::Caption).tone(Tone::Muted));

    // The version here, and what is newer, in the shape of the question
    // they answer: is there anything to do?
    let installed = r.installed_label();
    let (versions, tone) = match (&r.look, r.offer(), &r.here) {
        (_, _, _) if r.busy() => (installed, Tone::Muted),
        (Look::Checking, _, _) => (format!("{installed} · checking…"), Tone::Muted),
        (Look::Failed(_), _, _) => (installed, Tone::Muted),
        (Look::Found(_), Some(new), Some(_)) => (format!("{installed}  →  {}", new.label()), Tone::Accent),
        (Look::Found(_), Some(new), None) => (format!("{} available", new.label()), Tone::Muted),
        (Look::Found(_), None, None) if r.coming().is_some() => (format!("{} on its way", r.coming().map(Release::label).unwrap_or_default()), Tone::Muted),
        (Look::Found(_), None, _) => (installed, Tone::Muted),
    };
    let versions = text(versions).role(TextRole::Caption).tone(tone).no_wrap();

    let action: Element<Msg> = match (&r.work, r.offer(), &r.here) {
        (Work::Installing(_), _, _) => pill(row().spacing(6.0).align(Align::Center).push(icon(icons::LOADER_CIRCLE).size(14.0).tone(Tone::Muted)).push(text("Installing").tone(Tone::Muted)), None),
        (Work::Removing(again), _, _) => pill(row().spacing(6.0).align(Align::Center).push(icon(icons::LOADER_CIRCLE).size(14.0).tone(Tone::Muted)).push(text(if *again { "Reinstalling" } else { "Removing" }).tone(Tone::Muted)), None),
        // Updated under it: started again on the new version from here.
        (_, None, Some(_)) if r.restart == Restart::Due => primary("Restart", Some(Msg::Restart(i))),
        (_, None, Some(_)) if matches!(r.restart, Restart::Warned(_)) => Button::new(text("Restart Anyway").no_wrap()).kind(ButtonKind::Accent).radius(PILL).padding([14.0, 7.0]).on_press(Msg::Restart(i)).into(),
        (_, None, Some(_)) if r.restart == Restart::Asked => pill(row().spacing(6.0).align(Align::Center).push(icon(icons::LOADER_CIRCLE).size(14.0).tone(Tone::Muted)).push(text("Restarting").tone(Tone::Muted).no_wrap()), None),
        (_, None, Some(_)) if matches!(r.restart, Restart::Waiting(_)) => pill(text("Waiting").tone(Tone::Muted), None),
        (_, Some(_), Some(_)) => primary("Update", Some(Msg::Install(i))),
        (_, Some(_), None) => primary("Install", Some(Msg::Install(i))),
        (_, None, Some(_)) if r.release().is_some() => {
            container(row().spacing(6.0).align(Align::Center).push(icon(icons::CHECK).size(14.0).tone(Tone::Muted)).push(text("Up to date").role(TextRole::Caption).tone(Tone::Muted)))
                .padding([4.0, 7.0])
                .into()
        }
        // Out for other computers, and still being built for this one.
        (_, None, None) if r.coming().is_some() => container(text("Being built").role(TextRole::Caption).tone(Tone::Faint).no_wrap()).padding([4.0, 7.0]).into(),
        // A channel that has had no release has nothing to install yet.
        (_, None, _) if r.unreleased() => container(text("No release yet").role(TextRole::Caption).tone(Tone::Faint).no_wrap()).padding([4.0, 7.0]).into(),
        (_, _, _) => pill(text("Check again").tone(Tone::Muted), Some(Msg::Refresh)),
    };

    let line = row()
        .spacing(16.0)
        .align(Align::Center)
        .width(Length::Fill)
        .push(tile(r.app))
        .push(name)
        .push(column().spacing(6.0).align(Align::End).push(versions).push(channel_switch(i, r.channel, !r.busy())))
        .push(container(action).width(if matches!(r.restart, Restart::Warned(_)) { 150.0 } else { 128.0 }).align_x(Align::End));

    // A line under it for what needs saying: a restart, or what went wrong.
    let note = match (&r.work, &r.look) {
        (Work::Failed(e), _) => Some((format!("Could not install: {e}."), Tone::Bad)),
        (Work::NotRemoved(e), _) => Some((format!("Could not finish: {e}."), Tone::Bad)),
        (Work::NotRestarted(e), _) => Some((format!("Could not restart {}: {e}.", r.app.app.name), Tone::Bad)),
        (Work::Gone, _) => Some((format!("{} was removed.", r.app.app.name), Tone::Muted)),
        (Work::Reinstalled(label), _) => Some((format!("{label} was installed fresh."), Tone::Accent)),
        _ if matches!(r.restart, Restart::Waiting(_)) => restart_note(r).map(|n| (n, Tone::Accent)),
        _ if matches!(r.restart, Restart::Warned(_)) => restart_note(r).map(|n| (n, Tone::Warn)),
        _ if r.restart == Restart::Due && r.offer().is_none() => Some((format!("{} is open on an older version. Restart it to use {}.", r.app.app.name, r.installed_label()), Tone::Accent)),
        // Open, but with no Restart here: a version from before apps could
        // say what they run (before Dec 26) can't be restarted from here.
        (Work::Done { label, restart: true }, _) => Some((format!("{label} is installed. {0} is still open on its older version: quit {0} and open it again to use it.", r.app.app.name), Tone::Accent)),
        (_, Look::Failed(e)) if !r.unreleased() => Some((format!("Could not look at the {} channel: {e}.", r.channel.key()), Tone::Muted)),
        _ => None,
    };
    let mut body = column().spacing(10.0).width(Length::Fill).push(line);
    let mut under = row().spacing(12.0).align(Align::Center).width(Length::Fill).padding([0.0, 0.0, 0.0, 60.0]);
    let mut any = false;
    if let Some((words, tone)) = note {
        under = under.push(container(text(words).role(TextRole::Caption).tone(tone)).width(Length::Fill));
        any = true;
    } else {
        under = under.push(container(text("")).width(Length::Fill));
    }
    if r.here.is_some() && !r.busy() {
        under = under.push(quiet("Settings", Msg::Settings(i)));
        any = true;
    }
    if r.removable() {
        under = under.push(quiet("Reinstall", Msg::Remove(vec![i], true))).push(quiet("Uninstall", Msg::Remove(vec![i], false)));
        any = true;
    }
    if any {
        body = body.push(under);
    }
    card(body).padding([18.0, 14.0]).width(Length::Fill).into()
}

fn section(title: &str, count: usize) -> Element<Msg> {
    row()
        .spacing(8.0)
        .align(Align::Center)
        .padding([10.0, 6.0, 2.0, 6.0])
        .push(text(title).role(TextRole::Label).tone(Tone::Muted))
        .push(text(count.to_string()).role(TextRole::Caption).tone(Tone::Faint))
        .into()
}

/// The window: a heading with the whole picture and the buttons for all,
/// then the apps, those with something to do first.
fn page(rows: &[Row], ask: Option<&Ask>, open: Option<&Open>) -> Element<Msg> {
    if let Some(ask) = ask {
        return frame(confirm(rows, ask));
    }
    if let Some(open) = open {
        return frame(settings_page(rows, open));
    }
    let installed = rows.iter().filter(|r| r.here.is_some()).count();
    let updates = rows.iter().filter(|r| r.has_update()).count();
    let checking = rows.iter().any(|r| r.look == Look::Checking);
    let summary = match (updates, checking) {
        (0, true) => format!("{installed} of {} installed · checking for updates…", rows.len()),
        (0, false) => format!("{installed} of {} installed · everything is up to date", rows.len()),
        (1, _) => format!("{installed} of {} installed · 1 update", rows.len()),
        (n, _) => format!("{installed} of {} installed · {n} updates", rows.len()),
    };
    let busy = rows.iter().any(Row::busy);
    // Those not already being installed.
    let ready = rows.iter().filter(|r| r.has_update() && !r.busy()).count();
    let mut actions = row()
        .spacing(8.0)
        .align(Align::Center)
        .push(pill(row().spacing(6.0).align(Align::Center).push(icon(icons::REFRESH_CW).size(14.0).tone(Tone::Muted)).push(text("Check again")), (!busy).then_some(Msg::Refresh)));
    if rows.iter().filter(|r| r.removable()).count() > 1 {
        actions = actions.push(pill(text("Reinstall all"), (!busy).then_some(Msg::ReinstallAll)));
    }
    if ready > 0 {
        actions = actions.push(primary(&if ready == 1 { "Update".to_owned() } else { format!("Update all {ready}") }, Some(Msg::UpdateAll)));
    }
    let heading = row()
        .align(Align::Center)
        .width(Length::Fill)
        .push(column().spacing(4.0).width(Length::Fill).push(text("Neo apps").role(TextRole::Heading)).push(text(summary).role(TextRole::Caption).tone(Tone::Muted)))
        .push(actions);

    let mut list = column().spacing(8.0).width(Length::Fill);
    fn behind(r: &Row) -> bool {
        r.has_update() || (r.here.is_some() && r.busy())
    }
    fn current(r: &Row) -> bool {
        r.here.is_some() && !behind(r)
    }
    fn absent(r: &Row) -> bool {
        r.here.is_none()
    }
    type Group = (&'static str, fn(&Row) -> bool);
    let groups: [Group; 3] = [("Updates", behind), ("Installed", current), ("Not installed", absent)];
    for (title, belongs) in groups {
        let members: Vec<usize> = (0..rows.len()).filter(|&i| belongs(&rows[i])).collect();
        if members.is_empty() {
            continue;
        }
        list = list.push(section(title, members.len()));
        for i in members {
            list = list.push(row_view(i, &rows[i]));
        }
    }
    let body = column()
        .spacing(18.0)
        .width(Length::Fill)
        .height(Length::Fill)
        .padding([24.0, 28.0, 0.0, 28.0])
        .push(heading)
        .push(scrollable(container(list).padding([0.0, 0.0, 24.0, 0.0])).height(Length::Fill));
    container(body).background(Background::Color(Color::hex(WINDOW))).width(Length::Fill).height(Length::Fill).into()
}

/// The window around a page of its own.
fn frame(child: impl Into<Element<Msg>>) -> Element<Msg> {
    let body = column().width(Length::Fill).height(Length::Fill).padding([24.0, 28.0, 0.0, 28.0]).push(scrollable(container(child).padding([0.0, 0.0, 24.0, 0.0]).width(Length::Fill)).height(Length::Fill));
    container(body).background(Background::Color(Color::hex(WINDOW))).width(Length::Fill).height(Length::Fill).into()
}

/// An app's settings: each with what it does and a control for it, saved as
/// it is changed, in the app's own settings file, which a running copy of
/// the app reads again within a second or so.
fn settings_page(rows: &[Row], open: &Open) -> Element<Msg> {
    let r = &rows[open.app];
    let name = r.app.app.name;
    let path = neo_desktop::config::app_path(r.app.app.bin);
    let home = neo_desktop::fs::home_dir();
    let shown = path.strip_prefix(&home).map_or_else(|_| path.display().to_string(), |p| format!("~/{}", p.display()));
    let heading = row().spacing(12.0).align(Align::Center).push(tile(r.app)).push(
        column().spacing(4.0).push(text(format!("{name} settings")).role(TextRole::Heading)).push(text(format!("Saved as you change them, in {shown}. {name} takes them up while it is open.")).role(TextRole::Caption).tone(Tone::Muted)),
    );
    let mut list = column().spacing(14.0).width(Length::Fill);
    for (k, (s, value)) in open.values.iter().enumerate() {
        let words = column().spacing(3.0).width(Length::Fill).push(text(s.label).role(TextRole::Strong)).push(text(s.help).role(TextRole::Caption).tone(Tone::Muted));
        let control: Element<Msg> = match (s.kind, value) {
            (app_settings::Kind::Flag(_), Value::Flag(on)) => toggle(*on, move |b| Msg::SetValue(k, Value::Flag(b))).into(),
            (app_settings::Kind::Choice(options, _), Value::Text(now)) => {
                let mut pills = row().spacing(2.0);
                for (v, label) in options {
                    let on = now == v;
                    let b = Button::new(text(*label).role(TextRole::Caption).tone(if on { Tone::Inherit } else { Tone::Muted })).kind(ButtonKind::Ghost).radius(PILL).padding([11.0, 4.0]).on_press(Msg::SetValue(k, Value::Text((*v).to_owned())));
                    pills = pills.push(container(b).background(if on { Background::Color(Color::hex(0x55554F)) } else { Background::None }).radius(PILL));
                }
                container(pills).background(Background::Color(Color::hex(CHIP))).radius(PILL).padding(3.0).into()
            }
            (app_settings::Kind::Number { min, max, step, .. }, Value::Number(n)) => {
                let n = *n;
                let shown = if n.fract() == 0.0 { format!("{n:.0}") } else { format!("{n}") };
                row()
                    .spacing(6.0)
                    .align(Align::Center)
                    .push(pill(text("−"), (n > min).then(|| Msg::SetValue(k, Value::Number((n - step).max(min))))))
                    .push(container(text(shown).no_wrap()).width(64.0).center())
                    .push(pill(text("+"), (n < max).then(|| Msg::SetValue(k, Value::Number((n + step).min(max))))))
                    .into()
            }
            (app_settings::Kind::Text(default), Value::Text(now)) => {
                let typed = open.drafts.get(&k).cloned().unwrap_or_else(|| now.clone());
                container(text_input(if default.is_empty() { "None" } else { default }, typed).on_input(move |t| Msg::Draft(k, t)).on_submit(Msg::Commit(k))).width(260.0).into()
            }
            _ => text("—").into(),
        };
        list = list.push(row().spacing(16.0).align(Align::Center).width(Length::Fill).push(words).push(control));
    }
    let mut page = column().spacing(16.0).width(Length::Fill).push(heading).push(card(list).padding([18.0, 16.0]).width(Length::Fill));
    if open.drafts.keys().any(|k| matches!(open.values.get(*k), Some((s, _)) if matches!(s.kind, app_settings::Kind::Text(_)))) {
        page = page.push(text("Press Return in a text field to save it.").role(TextRole::Caption).tone(Tone::Muted));
    }
    if let Some(e) = &open.error {
        page = page.push(text(format!("Could not save: {e}.")).role(TextRole::Caption).tone(Tone::Bad));
    }
    page.push(row().push(pill(text("Done"), Some(Msg::Back)))).into()
}

/// The question before apps are removed: everything of them that was
/// found, so that it is seen before it goes, and whether their settings
/// and data go too.
fn confirm(rows: &[Row], ask: &Ask) -> Element<Msg> {
    let home = neo_desktop::fs::home_dir();
    let names: Vec<&str> = ask.apps.iter().map(|(i, _)| rows[*i].app.app.name).collect();
    let (verb, title) = match (ask.again, names.as_slice()) {
        (true, [one]) => ("Reinstall", format!("Reinstall {one}?")),
        (false, [one]) => ("Uninstall", format!("Uninstall {one}?")),
        (true, many) => ("Reinstall all", format!("Reinstall {} apps?", many.len())),
        (false, many) => ("Uninstall all", format!("Uninstall {} apps?", many.len())),
    };
    let what = if ask.again {
        "Every copy found below is removed, whether it came from a release or was built from source, and the newest release on each app's channel is installed in its place."
    } else {
        "Every copy found below is removed, whether it came from a release or was built from source."
    };
    let mut page = column().spacing(16.0).width(Length::Fill).push(column().spacing(6.0).push(text(title).role(TextRole::Heading)).push(text(what).role(TextRole::Caption).tone(Tone::Muted)));

    let line = |t: &Trace, tone: Tone| -> Element<Msg> { row().spacing(10.0).push(container(text(t.what).role(TextRole::Caption).tone(tone)).width(200.0)).push(text(t.shown(&home)).role(TextRole::Caption).tone(tone)).into() };
    let mut blocked = vec![];
    let mut has_data = false;
    for (i, traces) in &ask.apps {
        let r = &rows[*i];
        let block = column().spacing(6.0).width(Length::Fill).push(row().spacing(12.0).align(Align::Center).push(tile(r.app)).push(text(r.app.app.name).role(TextRole::Strong)));
        let mut inner = column().spacing(4.0).padding([0.0, 0.0, 0.0, 56.0]);
        let apps: Vec<&Trace> = traces.iter().filter(|t| t.kind == Kind::App).collect();
        let data: Vec<&Trace> = traces.iter().filter(|t| t.kind == Kind::Data).collect();
        for t in &apps {
            inner = inner.push(line(t, Tone::Inherit));
        }
        if apps.is_empty() {
            inner = inner.push(text("Nothing of the app itself was found.").role(TextRole::Caption).tone(Tone::Muted));
        }
        for t in &data {
            inner = inner.push(line(t, if ask.with_data { Tone::Inherit } else { Tone::Faint }));
        }
        has_data |= !data.is_empty();
        if r.open_in_a_window() {
            blocked.push(r.app.app.name);
            inner = inner.push(text(format!("{} is open. Quit it first, then press {verb} again.", r.app.app.name)).role(TextRole::Caption).tone(Tone::Bad));
        } else if r.running {
            inner = inner.push(text(format!("{} is running in the background, and is closed first.", r.app.app.name)).role(TextRole::Caption).tone(Tone::Muted));
        }
        page = page.push(card(block.push(inner)).padding([16.0, 14.0]).width(Length::Fill));
    }
    if has_data {
        page = page.push(checkbox("Also remove their settings and data (shown dimmed above)", ask.with_data, Msg::WithData));
    }
    page = page.push(text("Your own documents, pictures and recordings, and the settings every Neo app shares, are left alone.").role(TextRole::Caption).tone(Tone::Muted));
    let go = (blocked.len() < ask.apps.len()).then_some(Msg::Confirm);
    page.push(row().spacing(8.0).push(pill(text("Cancel"), Some(Msg::Cancel))).push(primary(verb, go))).into()
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if let Some(i) = args.iter().position(|a| a == "--snapshot") {
        snapshots(std::path::PathBuf::from(args.get(i + 1).cloned().unwrap_or_else(|| "target/snapshots".into())));
        return;
    }
    // Opened again while it runs, maybe out of sight in the tray: the copy
    // that is running shows itself, and this one ends.
    if neo_desktop::control::ipc::ask("installer", &json!({ "run": "installer.show" })).is_ok() {
        return;
    }
    // Installed under its earlier name, and now updated: it takes its name.
    // A copy left under the old name beside it, such as Installer.app from
    // an older disk image, goes to the Trash first.
    let me = neo_xtask::catalog::find("neo-installer").expect("the catalog lists NeoToolbox");
    if let Ok(exe) = std::env::current_exe() {
        match neo_xtask::rename::clear_leftovers(&me.app, &exe) {
            Ok(done) => done.iter().for_each(|what| eprintln!("neo-installer: {what}")),
            Err(e) => eprintln!("neo-installer: {e}"),
        }
        match neo_xtask::rename::adopt_name(&me.app, &exe, me.entry) {
            Ok(Some(what)) => eprintln!("neo-installer: {what}"),
            Ok(None) => {}
            Err(e) => eprintln!("neo-installer: could not take the name {}: {e}", me.app.name),
        }
    }
    if let Err(e) = neo::run_reactive(App { desktop: Desktop::load(), world: Arc::new(world::Real) }) {
        eprintln!("neo-installer: {e}");
        std::process::exit(1);
    }
}

/// A computer with some apps installed and releases of all of them, made
/// up, for snapshots and tests: nothing here touches the real one.
#[cfg_attr(not(test), allow(dead_code))]
mod pretend {
    use std::collections::HashMap;
    use std::path::PathBuf;
    use std::sync::Mutex;

    use neo_desktop::update::{Asset, platform};

    use super::*;

    #[derive(Default)]
    pub struct Pretend {
        pub here: Mutex<HashMap<&'static str, Record>>,
        pub channels: Mutex<HashMap<&'static str, Channel>>,
        pub releases: HashMap<(&'static str, Channel), Release>,
        pub running: Vec<String>,
        pub installs: Mutex<Vec<String>>,
        pub nudged: Mutex<Vec<String>>,
        /// What was removed: the app, and whether its data went too.
        pub removed: Mutex<Vec<(String, bool)>>,
        /// Settings saved: the app, the key and the value.
        pub saved: Mutex<Vec<(String, String, Value)>>,
        /// Whether there is a tray to show the icon.
        pub tray: bool,
        /// The apps that run an older version than the one installed.
        pub restart_due_now: Mutex<Vec<&'static str>>,
        /// What a restart asked for waits for.
        pub waiting: Mutex<Option<String>>,
        /// What restarting warns of.
        pub warning: Mutex<Option<String>>,
        /// The apps asked to restart.
        pub restarts: Mutex<Vec<String>>,
        /// How often NeoToolbox restarted itself.
        pub restarted_self: Mutex<usize>,
        /// What the tray icon's menu was told, in turn.
        pub tray_lines: Arc<Mutex<Vec<String>>>,
    }

    /// A release with every app's program for this computer.
    pub fn release(channel: Channel, version: &str, commit: &str, date: &str) -> Release {
        let assets = catalog::ALL
            .iter()
            .map(|l| Asset { app: l.app.bin.into(), name: l.app.name.into(), platform: platform(), file: format!("{}-{}", l.app.bin, platform()), sha256: "00".into(), size: 1 })
            .collect();
        Release { channel, version: version.into(), commit: commit.into(), date: date.into(), assets }
    }

    /// The same, before this computer's programs are built.
    pub fn without_here(mut r: Release) -> Release {
        r.assets.retain(|a| a.platform != platform());
        r
    }

    pub fn record(r: &Release, bin: &str) -> Record {
        Record::of_release(r, &PathBuf::from(format!("/home/you/.local/bin/{bin}")))
    }

    impl World for Pretend {
        fn installed(&self, app: &Listing) -> Option<Installed> {
            self.here.lock().unwrap().get(app.app.bin).map(|r| Installed { program: r.program.clone(), record: Some(r.clone()) })
        }
        fn channel(&self, app: &Listing, _: Option<&Installed>) -> Channel {
            self.channels.lock().unwrap().get(app.app.bin).copied().unwrap_or_default()
        }
        fn set_channel(&self, app: &Listing, channel: Channel) -> Result<(), String> {
            self.channels.lock().unwrap().insert(app.app.bin, channel);
            Ok(())
        }
        fn latest(&self, app: &Listing, channel: Channel) -> Result<Release, String> {
            self.releases.get(&(app.app.bin, channel)).cloned().ok_or_else(|| format!("there is no {} release yet", channel.key()))
        }
        fn install(&self, app: &Listing, release: &Release) -> Result<Record, String> {
            self.installs.lock().unwrap().push(app.app.bin.to_owned());
            let r = record(release, app.app.bin);
            self.here.lock().unwrap().insert(app.app.bin, r.clone());
            Ok(r)
        }
        fn traces(&self, app: &Listing) -> Vec<Trace> {
            use neo_xtask::uninstall::Place;
            let home = neo_desktop::fs::home_dir();
            let mut out = vec![];
            if self.here.lock().unwrap().contains_key(app.app.bin) {
                out.push(Trace { place: Place::Path(home.join(format!("Applications/{}.app", app.app.name))), kind: Kind::App, what: "the app" });
                out.push(Trace { place: Place::Path(home.join(format!("Applications/{}.app", app.app.former))), kind: Kind::App, what: "the app" });
                out.push(Trace { place: Place::Path(home.join(format!(".cargo/bin/{}", app.app.bin))), kind: Kind::App, what: "a copy built with cargo" });
                out.push(Trace { place: Place::Path(home.join(format!(".config/neo/updates/{}.build", app.app.bin))), kind: Kind::App, what: "its version notes" });
                out.push(Trace { place: Place::Path(home.join(format!(".config/neo/apps/{}.toml", app.app.bin))), kind: Kind::Data, what: "its settings" });
            }
            out
        }
        fn uninstall(&self, app: &Listing, with_data: bool) -> Result<(), String> {
            self.removed.lock().unwrap().push((app.app.bin.to_owned(), with_data));
            self.here.lock().unwrap().remove(app.app.bin);
            Ok(())
        }
        fn reinstall(&self, app: &Listing, with_data: bool) -> Result<Record, String> {
            self.uninstall(app, with_data)?;
            let channel = self.channels.lock().unwrap().get(app.app.bin).copied().unwrap_or_default();
            let release = self.releases.get(&(app.app.bin, channel)).cloned().ok_or("no release")?;
            self.install(app, &release)
        }
        fn settings(&self, app: &Listing) -> Vec<(Setting, Value)> {
            let saved = self.saved.lock().unwrap();
            app_settings::of(app.app.bin)
                .into_iter()
                .map(|s| {
                    let key = s.key.join(".");
                    let kept = saved.iter().rev().find(|(a, k, _)| a == app.app.bin && *k == key).map(|(_, _, v)| v.clone());
                    let default = match s.kind {
                        app_settings::Kind::Flag(d) => Value::Flag(d),
                        app_settings::Kind::Choice(_, d) | app_settings::Kind::Text(d) => Value::Text(d.to_owned()),
                        app_settings::Kind::Number { default, .. } => Value::Number(default),
                    };
                    (s, kept.unwrap_or(default))
                })
                .collect()
        }
        fn set_setting(&self, app: &Listing, setting: &Setting, value: &Value) -> Result<(), String> {
            self.saved.lock().unwrap().push((app.app.bin.to_owned(), setting.key.join("."), value.clone()));
            Ok(())
        }
        fn running(&self) -> Vec<String> {
            self.running.clone()
        }
        fn restart_due(&self, app: &Listing, _here: &Installed) -> bool {
            self.restart_due_now.lock().unwrap().contains(&app.app.bin)
        }
        fn restart_waiting(&self, _app: &Listing) -> Option<String> {
            self.waiting.lock().unwrap().clone()
        }
        fn restart_warning(&self, _app: &Listing) -> Option<String> {
            self.warning.lock().unwrap().clone()
        }
        fn restart(&self, app: &Listing) -> Result<(), String> {
            self.restarts.lock().unwrap().push(app.app.bin.to_owned());
            Ok(())
        }
        fn restart_self(&self) -> Option<String> {
            *self.restarted_self.lock().unwrap() += 1;
            None
        }
        fn tray(&self, status: &str, _send: Box<dyn Fn(TrayAction) + Send + Sync>) -> Result<Box<dyn TrayIcon>, String> {
            if !self.tray {
                return Err("no tray here".into());
            }
            struct Shown(Arc<Mutex<Vec<String>>>);
            impl TrayIcon for Shown {
                fn update(&self, status: &str) {
                    self.0.lock().unwrap().push(status.to_owned());
                }
            }
            let shown = Shown(self.tray_lines.clone());
            shown.update(status);
            Ok(Box::new(shown))
        }
        fn nudge(&self, app: &Listing) {
            self.nudged.lock().unwrap().push(app.short().to_owned());
        }
    }

    /// Ten apps installed, two of them behind, one on nightly; NeoCode open.
    pub fn sample() -> Pretend {
        let mut p = Pretend { running: vec!["code".into(), "installer".into()], ..Default::default() };
        let stable = release(Channel::Stable, "0.2.0", "5ab1e00000", "2026-12-20T03:17:00Z");
        let older = release(Channel::Stable, "0.1.0", "0dd0000000", "2026-12-10T03:17:00Z");
        let nightly = release(Channel::Nightly, "0.2.0", "a1b2c3d4e5", "2026-12-24T03:17:00Z");
        for l in catalog::ALL {
            p.releases.insert((l.app.bin, Channel::Stable), stable.clone());
            p.releases.insert((l.app.bin, Channel::Nightly), nightly.clone());
        }
        let mut here = HashMap::new();
        for bin in ["neo-files", "neo-terminal", "neo-photos", "neo-videos", "neo-recorder", "neo-monitor", "neo-settings", "neo-launcher", "neo-shell", "neo-installer"] {
            here.insert(bin, record(&stable, bin));
        }
        here.insert("neo-code", record(&older, "neo-code"));
        here.insert("neo-calculator", record(&older, "neo-calculator"));
        let old_nightly = release(Channel::Nightly, "0.2.0", "77aa000000", "2026-12-22T03:17:00Z");
        here.insert("neo-shell", record(&old_nightly, "neo-shell"));
        p.channels.lock().unwrap().insert("neo-shell", Channel::Nightly);
        *p.here.lock().unwrap() = here;
        p
    }
}

fn harness(world: Arc<dyn World>) -> neo::testing::ReactiveHarness<App> {
    let mut desktop = Desktop::load();
    desktop.appearance.scheme = neo_desktop::SchemePref::Dark;
    neo::testing::reactive(App { desktop, world }, Size::new(880.0, 680.0)).expect("GPU")
}

/// Sends `m` to the running Installer as its own thread would.
#[cfg_attr(not(test), allow(dead_code))]
fn answer(h: &mut neo::testing::ReactiveHarness<App>, m: Msg) {
    h.app_mut().send(m);
}

/// Pictures of the Installer with made-up apps and releases.
fn snapshots(dir: std::path::PathBuf) {
    std::fs::create_dir_all(&dir).expect("create snapshot dir");
    let save = |h: &mut neo::testing::ReactiveHarness<App>, name: &str| {
        let path = dir.join(format!("{name}.png"));
        h.save_png(&path, 1.0).expect("write png");
        println!("wrote {}", path.display());
    };
    let world = Arc::new(pretend::sample());
    let mut h = harness(world.clone());
    // No threads: what they would answer is sent here.
    h.app().handle().board.with_mut(|b| b.proxy = None);
    // Every channel looked at, as the threads would answer.
    let found: Vec<_> = h.app().handle().rows.sample().iter().enumerate().map(|(i, r)| (i, r.channel, world.latest(r.app, r.channel))).collect();
    for (i, c, f) in found {
        answer(&mut h, Msg::Looked(i, c, f));
    }
    save(&mut h, "installer");
    // Every row, Neo Flow's among them, in a window tall enough for all.
    {
        let mut all = neo::testing::reactive(App { desktop: { let mut d = Desktop::load(); d.appearance.scheme = neo_desktop::SchemePref::Dark; d }, world: world.clone() }, Size::new(880.0, 2300.0)).expect("GPU");
        all.app().handle().board.with_mut(|b| b.proxy = None);
        let found: Vec<_> = all.app().handle().rows.sample().iter().enumerate().map(|(i, r)| (i, r.channel, world.latest(r.app, r.channel))).collect();
        for (i, c, f) in found {
            answer(&mut all, Msg::Looked(i, c, f));
        }
        save(&mut all, "installer-every-app");
    }
    // NeoCode updated while open; NeoCal on its way.
    let code = app_index("code").unwrap();
    let rec = world.install(catalog::here().nth(code).unwrap(), &pretend::release(Channel::Stable, "0.2.0", "5ab1e00000", "2026-12-20T03:17:00Z")).unwrap();
    answer(&mut h, Msg::Installed(code, Ok(rec)));
    h.app().handle().board.with_mut(|b| b.rows[app_index("calculator").unwrap()].work = Work::Installing("0.2.0".into()));
    // Something for the window to draw again with.
    answer(&mut h, Msg::Desktop(DesktopMsg::CloseSettings));
    save(&mut h, "installer-updating");

    // A new release out for other computers, still being built for this one.
    let mut world = pretend::sample();
    let newer = pretend::without_here(pretend::release(Channel::Stable, "0.3.0", "c0ffee0000", "2026-12-24T11:00:00Z"));
    for bin in ["neo-files", "neo-apollo", "neo-disk"] {
        world.releases.insert((bin, Channel::Stable), newer.clone());
    }
    let world = Arc::new(world);
    let mut h = harness(world.clone());
    h.app().handle().board.with_mut(|b| b.proxy = None);
    let found: Vec<_> = h.app().handle().rows.sample().iter().enumerate().map(|(i, r)| (i, r.channel, world.latest(r.app, r.channel))).collect();
    for (i, c, f) in found {
        answer(&mut h, Msg::Looked(i, c, f));
    }
    save(&mut h, "installer-being-built");

    // Reinstalling Files: what was found of it, from a release and from source.
    let world = Arc::new(pretend::sample());
    let mut h = harness(world.clone());
    h.app().handle().board.with_mut(|b| b.proxy = None);
    let found: Vec<_> = h.app().handle().rows.sample().iter().enumerate().map(|(i, r)| (i, r.channel, world.latest(r.app, r.channel))).collect();
    for (i, c, f) in found {
        answer(&mut h, Msg::Looked(i, c, f));
    }
    answer(&mut h, Msg::Remove(vec![app_index("files").unwrap(), app_index("code").unwrap()], true));
    save(&mut h, "installer-reinstall");
    answer(&mut h, Msg::WithData(true));
    save(&mut h, "installer-reinstall-data");
    answer(&mut h, Msg::Cancel);
    answer(&mut h, Msg::Settings(app_index("shell").unwrap()));
    save(&mut h, "installer-settings-shell");
    answer(&mut h, Msg::Back);
    answer(&mut h, Msg::Settings(app_index("code").unwrap()));
    save(&mut h, "installer-settings-code");

    // NeoTerm on Windows, updated while open, Restart pressed once: it can't
    // tell whether a command runs, so it warns first.
    let mut world = pretend::sample();
    world.running.push("terminal".into());
    *world.restart_due_now.get_mut().unwrap() = vec!["neo-terminal"];
    *world.warning.get_mut().unwrap() = Some("On Windows, NeoTerm can't always tell whether a command is still running in its terminal, and restarting would stop it.".into());
    let world = Arc::new(world);
    let mut h = harness(world.clone());
    h.app().handle().board.with_mut(|b| b.proxy = None);
    let found: Vec<_> = h.app().handle().rows.sample().iter().enumerate().map(|(i, r)| (i, r.channel, world.latest(r.app, r.channel))).collect();
    for (i, c, f) in found {
        answer(&mut h, Msg::Looked(i, c, f));
    }
    answer(&mut h, Msg::Restart(app_index("terminal").unwrap()));
    // Tall enough for NeoTerm's row, near the end of the list.
    h.resize(Size::new(880.0, 2400.0));
    answer(&mut h, Msg::Desktop(DesktopMsg::CloseSettings));
    save(&mut h, "installer-restart-warning");
}

#[cfg(test)]
mod tests {
    use super::*;

    fn looked(h: &mut neo::testing::ReactiveHarness<App>, world: &pretend::Pretend) {
        let found: Vec<_> = h.app().handle().rows.sample().iter().enumerate().map(|(i, r)| (i, r.channel, world.latest(r.app, r.channel))).collect();
        for (i, c, f) in found {
            answer(h, Msg::Looked(i, c, f));
        }
    }

    fn row(h: &neo::testing::ReactiveHarness<App>, app: &str) -> Row {
        h.app().handle().rows.sample()[app_index(app).unwrap()].clone()
    }

    #[test]
    fn each_app_shows_its_version_and_whether_it_has_an_update() {
        let world = Arc::new(pretend::sample());
        let mut h = harness(world.clone());
        assert!(h.app().handle().rows.sample().iter().all(|r| r.look == Look::Checking), "nothing found before the looks answer");
        looked(&mut h, &world);
        let rows = h.app().handle().rows.sample();
        let updates: Vec<_> = rows.iter().filter(|r| r.has_update()).map(|r| r.app.short()).collect();
        assert_eq!(updates, ["code", "calculator", "shell"], "behind on stable twice, and an older nightly");
        assert_eq!(row(&h, "files").installed_label(), "0.2.0");
        assert_eq!(row(&h, "shell").installed_label(), "nightly of 2026-12-22 (77aa000)");
        assert!(row(&h, "apollo").here.is_none() && row(&h, "apollo").offer().is_some(), "an app not here is offered to install");
        assert!(row(&h, "code").running && !row(&h, "files").running);
        assert_eq!(h.app().handle().title.sample(), "NeoToolbox — 3 updates");
    }

    #[test]
    fn a_release_not_built_for_this_computer_yet_leaves_apps_as_they_are() {
        let mut world = pretend::sample();
        let newer = pretend::without_here(pretend::release(Channel::Stable, "0.3.0", "c0ffee0000", "2026-12-24T11:00:00Z"));
        for bin in ["neo-files", "neo-apollo"] {
            world.releases.insert((bin, Channel::Stable), newer.clone());
        }
        let world = Arc::new(world);
        let mut h = harness(world.clone());
        looked(&mut h, &world);
        let (files, apollo) = (row(&h, "files"), row(&h, "apollo"));
        assert!(files.offer().is_none() && !files.has_update() && files.coming().is_some(), "installed: up to date, not an error");
        assert!(apollo.offer().is_none() && apollo.coming().is_some(), "not installed: nothing to install yet");
        assert!(row(&h, "code").has_update() && row(&h, "code").coming().is_none());
    }

    #[test]
    fn uninstalling_asks_first_shows_what_goes_and_keeps_settings_unless_asked() {
        let world = Arc::new(pretend::sample());
        let mut h = harness(world.clone());
        looked(&mut h, &world);
        let files = app_index("files").unwrap();
        answer(&mut h, Msg::Remove(vec![files], false));
        let ask = h.app().handle().board.with(|b| b.ask.clone()).expect("asked first");
        assert_eq!(ask.apps[0].1.len(), 5, "the copies, from a release and built from source, and its settings");
        assert!(world.removed.lock().unwrap().is_empty(), "nothing is removed before the answer");
        answer(&mut h, Msg::Cancel);
        assert!(h.app().handle().board.with(|b| b.ask.is_none()) && world.removed.lock().unwrap().is_empty());

        answer(&mut h, Msg::Remove(vec![files], false));
        answer(&mut h, Msg::Confirm);
        assert_eq!(row(&h, "files").work, Work::Removing(false));
        // The thread's answer, as it would send it.
        answer(&mut h, Msg::Removed(files, world.uninstall(catalog::here().nth(files).unwrap(), false).map(|()| None)));
        let removed = world.removed.lock().unwrap().clone();
        assert!(!removed.is_empty() && removed.iter().all(|r| r == &("neo-files".to_owned(), false)), "{removed:?}");
        let r = row(&h, "files");
        assert!(r.here.is_none() && r.work == Work::Gone, "removed, and said so");

        // The Installer is not offered, as it updates itself; an app not here is not either.
        assert!(!row(&h, "installer").removable() && !row(&h, "apollo").removable());
        answer(&mut h, Msg::Remove(vec![app_index("installer").unwrap()], false));
        assert!(h.app().handle().board.with(|b| b.ask.is_none()));
    }

    #[test]
    fn reinstalling_all_waits_for_an_app_open_in_a_window_and_can_take_the_data() {
        let world = Arc::new(pretend::sample());
        let mut h = harness(world.clone());
        looked(&mut h, &world);
        answer(&mut h, Msg::ReinstallAll);
        let ask = h.app().handle().board.with(|b| b.ask.clone()).unwrap();
        assert!(ask.again && ask.apps.len() == 11, "every app here but the Installer: {}", ask.apps.len());
        answer(&mut h, Msg::WithData(true));
        answer(&mut h, Msg::Confirm);
        // NeoCode is open in a window: left as it is. The rest are under way.
        assert_eq!(row(&h, "code").work, Work::Idle);
        assert_eq!(row(&h, "files").work, Work::Removing(true));
        let files = app_index("files").unwrap();
        answer(&mut h, Msg::Removed(files, world.reinstall(catalog::here().nth(files).unwrap(), true).map(Some)));
        assert_eq!(row(&h, "files").work, Work::Reinstalled("0.2.0".into()));
        assert!(row(&h, "files").here.is_some());
        // The other apps' threads run alongside, so look for this one's entry.
        assert!(world.removed.lock().unwrap().contains(&("neo-files".to_owned(), true)));
    }

    #[test]
    fn neobar_is_listed_on_linux_only_and_waits_for_its_first_release() {
        let mut p = pretend::sample();
        p.releases.retain(|(bin, _), _| *bin != "neo-bar");
        let world = Arc::new(p);
        let mut h = harness(world.clone());
        looked(&mut h, &world);
        let listed = h.app().handle().rows.sample().iter().any(|r| r.app.app.bin == "neo-bar");
        assert_eq!(listed, cfg!(target_os = "linux"));
        if listed {
            let bar = row(&h, "bar");
            assert!(bar.unreleased() && bar.offer().is_none(), "nothing to install until NeoBar's first release");
        }
    }

    #[test]
    fn neo_flow_is_listed_everywhere_and_can_be_installed() {
        let world = Arc::new(pretend::sample());
        let mut h = harness(world.clone());
        looked(&mut h, &world);
        let flow = row(&h, "flow-editor");
        assert_eq!(flow.app.app.name, "Neo Flow");
        assert!(flow.here.is_none() && flow.offer().is_some(), "offered to install");
        answer(&mut h, Msg::Install(app_index("flow-editor").unwrap()));
        let asked = std::time::Instant::now();
        while world.installs.lock().unwrap().is_empty() && asked.elapsed() < Duration::from_secs(5) {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(world.installs.lock().unwrap().as_slice(), ["neo-flow-editor"]);
    }

    #[test]
    fn neocap_is_restarted_from_its_row_once_updated_under_it_never_losing_a_recording() {
        let mut p = pretend::sample();
        p.running.extend(["recorder".into(), "files".into()]);
        *p.restart_due_now.get_mut().unwrap() = vec!["neo-recorder", "neo-files"];
        let world = Arc::new(p);
        let mut h = harness(world.clone());
        looked(&mut h, &world);
        assert_eq!(row(&h, "recorder").restart, Restart::Due);
        assert_eq!(row(&h, "files").restart, Restart::Due, "every app updated under it is offered a restart");
        answer(&mut h, Msg::Restart(app_index("recorder").unwrap()));
        // Asked from a thread of its own, as it talks to the app.
        let asked = std::time::Instant::now();
        while world.restarts.lock().unwrap().is_empty() && asked.elapsed() < Duration::from_secs(5) {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(world.restarts.lock().unwrap().as_slice(), ["neo-recorder"]);
        assert_eq!(row(&h, "recorder").restart, Restart::Asked);
        // Recording when asked: NeoCap waits for the recording, and the row says so.
        *world.waiting.lock().unwrap() = Some("the recording".into());
        answer(&mut h, Msg::Refresh);
        looked(&mut h, &world);
        assert_eq!(row(&h, "recorder").restart, Restart::Waiting("the recording".into()));
        // Started again on the new version: nothing left to restart.
        world.restart_due_now.lock().unwrap().clear();
        answer(&mut h, Msg::Refresh);
        assert_eq!(row(&h, "recorder").restart, Restart::No);
        // A restart that could not be asked for says why, and can be tried again.
        world.restart_due_now.lock().unwrap().push("neo-recorder");
        *world.waiting.lock().unwrap() = None;
        answer(&mut h, Msg::Refresh);
        answer(&mut h, Msg::Restarted(app_index("recorder").unwrap(), Err("NeoCap is not running".into())));
        let r = row(&h, "recorder");
        assert_eq!(r.restart, Restart::Due);
        assert!(matches!(r.work, Work::NotRestarted(ref e) if e.contains("not running")));
    }

    #[test]
    fn neotoolbox_restarts_itself_from_its_own_row_but_never_while_installing() {
        let p = pretend::sample();
        *p.restart_due_now.lock().unwrap() = vec!["neo-installer"];
        let world = Arc::new(p);
        let mut h = harness(world.clone());
        looked(&mut h, &world);
        let me = app_index("installer").unwrap();
        assert_eq!(row(&h, "installer").restart, Restart::Due, "NeoToolbox runs: its own row offers Restart too");
        answer(&mut h, Msg::Restart(me));
        assert_eq!(world.restarted_self.lock().unwrap().clone(), 1, "itself, at once, not over its own socket");
        assert!(world.restarts.lock().unwrap().is_empty());
        // While it installs or removes an app, restarting would cut that off.
        let mut rows = h.app().handle().board.with_mut(|b| b.rows.clone());
        assert_eq!(restart_hold(&rows), None);
        rows[app_index("calculator").unwrap()].work = Work::Installing("0.2.0".into());
        assert_eq!(restart_hold(&rows).as_deref(), Some("NeoCal is installed"));
        rows[app_index("files").unwrap()].work = Work::Removing(false);
        assert_eq!(restart_hold(&rows).as_deref(), Some("the apps it is working on are done"));
    }

    #[test]
    fn a_restart_the_app_warns_of_asks_to_be_pressed_again() {
        let warning = "On Windows, NeoTerm can't always tell whether a command is still running in its terminal, and restarting would stop it.";
        let mut p = pretend::sample();
        p.running.push("terminal".into());
        *p.restart_due_now.get_mut().unwrap() = vec!["neo-terminal"];
        *p.warning.get_mut().unwrap() = Some(warning.into());
        let world = Arc::new(p);
        let mut h = harness(world.clone());
        looked(&mut h, &world);
        let term = app_index("terminal").unwrap();
        assert_eq!(row(&h, "terminal").restart, Restart::Due);
        answer(&mut h, Msg::Restart(term));
        assert_eq!(row(&h, "terminal").restart, Restart::Warned(warning.into()), "the first press warns");
        assert_eq!(restart_note(&row(&h, "terminal")).as_deref(), Some(format!("{warning} Press Restart Anyway to restart now.").as_str()));
        answer(&mut h, Msg::Refresh);
        assert_eq!(row(&h, "terminal").restart, Restart::Warned(warning.into()), "and keeps warning while the app does");
        assert!(world.restarts.lock().unwrap().is_empty(), "nothing restarted yet");
        answer(&mut h, Msg::Restart(term));
        let asked = std::time::Instant::now();
        while world.restarts.lock().unwrap().is_empty() && asked.elapsed() < Duration::from_secs(5) {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(world.restarts.lock().unwrap().as_slice(), ["neo-terminal"], "the second press restarts");
        assert_eq!(row(&h, "terminal").restart, Restart::Asked);
        // Once the app stops warning, as when it sees a command it waits for,
        // a warning shown goes and one press restarts.
        world.restarts.lock().unwrap().clear();
        answer(&mut h, Msg::Restarted(term, Err("gone".into())));
        answer(&mut h, Msg::Restart(term));
        assert!(matches!(row(&h, "terminal").restart, Restart::Warned(_)));
        *world.warning.lock().unwrap() = None;
        answer(&mut h, Msg::Refresh);
        assert_eq!(row(&h, "terminal").restart, Restart::Due);
        // Waiting for a program it saw; that ended, it warns of what it
        // can't see instead of restarting: one press is enough now.
        *world.waiting.lock().unwrap() = Some("the command running in the terminal finishes".into());
        answer(&mut h, Msg::Refresh);
        assert!(matches!(row(&h, "terminal").restart, Restart::Waiting(_)));
        *world.waiting.lock().unwrap() = None;
        *world.warning.lock().unwrap() = Some(warning.into());
        answer(&mut h, Msg::Refresh);
        assert_eq!(row(&h, "terminal").restart, Restart::Warned(warning.into()));
    }

    #[test]
    fn a_waiting_restart_says_what_it_waits_for() {
        assert_eq!(waiting_note("NeoCode", "your changes are saved"), "NeoCode restarts once your changes are saved, so that nothing is lost.");
        assert_eq!(waiting_note("NeoCap", "the recording"), "NeoCap restarts once the recording is saved, so that nothing is lost.", "as NeoCap 0.1.5 says it");
    }

    fn with_tray() -> Arc<pretend::Pretend> {
        Arc::new(pretend::Pretend { tray: true, ..pretend::sample() })
    }

    #[test]
    fn closing_hides_it_when_there_is_a_tray_and_quits_when_there_is_none() {
        let world = with_tray();
        let mut h = harness(world.clone());
        looked(&mut h, &world);
        assert!(!h.close(), "the window is kept, out of sight");
        assert!(!h.window_state().visible && !h.should_exit());
        // With no tray icon there would be no way back to it, so closing ends it.
        let world = Arc::new(pretend::sample());
        let mut h = harness(world.clone());
        assert!(h.close());
    }

    #[test]
    fn opening_it_again_brings_the_window_back() {
        let world = with_tray();
        let mut h = harness(world.clone());
        h.close();
        h.reopen();
        assert!(h.window_state().visible, "opened from the Dock");
        answer(&mut h, Msg::Hide);
        answer(&mut h, Msg::Tray(TrayAction::Open));
        assert!(h.window_state().visible, "opened from the tray icon");
        answer(&mut h, Msg::Hide);
        answer(&mut h, Msg::Show);
        assert!(h.window_state().visible, "opened again, which a second launch sends");
    }

    #[test]
    fn the_tray_says_what_it_found_checks_again_and_quits_it() {
        let world = with_tray();
        let mut h = harness(world.clone());
        looked(&mut h, &world);
        assert_eq!(world.tray_lines.lock().unwrap().last().map(String::as_str), Some("3 updates ready"));
        answer(&mut h, Msg::Tray(TrayAction::Check));
        assert_eq!(world.tray_lines.lock().unwrap().last().map(String::as_str), Some("Checking for updates…"));
        looked(&mut h, &world);
        answer(&mut h, Msg::Tray(TrayAction::Quit));
        assert!(h.should_exit());
    }

    #[test]
    fn when_the_tray_goes_away_the_window_comes_back() {
        let world = with_tray();
        let mut h = harness(world.clone());
        h.close();
        answer(&mut h, Msg::Tray(TrayAction::Gone));
        assert!(h.window_state().visible, "nothing else could bring it back");
        answer(&mut h, Msg::Tray(TrayAction::Back));
        assert!(!h.close(), "with the tray back, closing hides it again");
        answer(&mut h, Msg::Tray(TrayAction::Gone));
        answer(&mut h, Msg::Show);
        assert!(h.close(), "and while it is away, closing ends it");
    }

    #[test]
    fn settings_show_the_apps_own_and_save_a_change() {
        let world = Arc::new(pretend::sample());
        let mut h = harness(world.clone());
        looked(&mut h, &world);
        let code = app_index("code").unwrap();
        answer(&mut h, Msg::Settings(code));
        let open = h.app().handle().board.with(|b| b.open.clone()).expect("the settings page is open");
        assert_eq!(open.app, code);
        let keys: Vec<_> = open.values.iter().map(|(s, _)| s.key).collect();
        assert!(keys.contains(&&["editor", "tabSize"][..]) && keys.contains(&&["updates", "channel"][..]));
        let tab = keys.iter().position(|k| *k == ["editor", "tabSize"]).unwrap();
        answer(&mut h, Msg::SetValue(tab, Value::Number(2.0)));
        assert_eq!(world.saved.lock().unwrap().last(), Some(&("neo-code".to_owned(), "editor.tabSize".to_owned(), Value::Number(2.0))));
        assert_eq!(h.app().handle().board.with(|b| b.open.as_ref().unwrap().values[tab].1.clone()), Value::Number(2.0), "shown as saved");
        // Text is saved when Enter is pressed, not on each letter.
        let shell = app_index("shell").unwrap();
        answer(&mut h, Msg::Back);
        assert!(h.app().handle().board.with(|b| b.open.is_none()));
        answer(&mut h, Msg::Settings(shell));
        let open = h.app().handle().board.with(|b| b.open.clone()).unwrap();
        let restart = open.values.iter().position(|(s, _)| s.key == ["updates", "restart"]).expect("NeoShell can restart after an update");
        assert_eq!(open.values[restart].1, Value::Flag(false));
        answer(&mut h, Msg::SetValue(restart, Value::Flag(true)));
        assert_eq!(world.saved.lock().unwrap().last(), Some(&("neo-shell".to_owned(), "updates.restart".to_owned(), Value::Flag(true))));
        // An app that is not here has no settings to show.
        answer(&mut h, Msg::Back);
        answer(&mut h, Msg::Settings(app_index("apollo").unwrap()));
        assert!(h.app().handle().board.with(|b| b.open.is_none()));
    }

    #[test]
    fn installing_puts_it_in_place_and_tells_a_running_app() {
        let world = Arc::new(pretend::sample());
        let mut h = harness(world.clone());
        looked(&mut h, &world);
        // The harness has no threads to answer, so the install is done here
        // as the thread would, and its answer sent.
        let code = app_index("code").unwrap();
        h.app().handle().board.with_mut(|b| b.proxy = None);
        let release = row(&h, "code").offer().cloned().unwrap();
        let rec = world.install(catalog::here().nth(code).unwrap(), &release).unwrap();
        answer(&mut h, Msg::Installed(code, Ok(rec)));
        let r = row(&h, "code");
        assert_eq!(r.work, Work::Done { label: "0.2.0".into(), restart: true });
        assert!(!r.has_update(), "up to date once installed");
        assert_eq!(*world.nudged.lock().unwrap(), ["code"], "the open NeoCode is told, so its Restart button shows");
        answer(&mut h, Msg::Installed(app_index("calculator").unwrap(), Err("the network is down".into())));
        assert_eq!(row(&h, "calculator").work, Work::Failed("the network is down".into()));
    }

    #[test]
    fn changing_channel_saves_it_and_looks_again() {
        let world = Arc::new(pretend::sample());
        let mut h = harness(world.clone());
        looked(&mut h, &world);
        let files = app_index("files").unwrap();
        answer(&mut h, Msg::Channel(files, Channel::Nightly));
        assert_eq!(world.channels.lock().unwrap().get("neo-files"), Some(&Channel::Nightly), "kept in the app's own settings");
        assert_eq!(row(&h, "files").look, Look::Checking);
        // A late answer for the old channel is dropped; the new one counts.
        answer(&mut h, Msg::Looked(files, Channel::Stable, world.latest(catalog::here().nth(files).unwrap(), Channel::Stable)));
        assert_eq!(row(&h, "files").look, Look::Checking);
        answer(&mut h, Msg::Looked(files, Channel::Nightly, world.latest(catalog::here().nth(files).unwrap(), Channel::Nightly)));
        assert!(row(&h, "files").has_update(), "a stable build moves to the nightly when the channel changes");
    }

    #[test]
    fn a_typed_command_refuses_a_bad_argument() {
        use neo_desktop::control::{Effect, Invocation};
        let c = commands();
        let why = c.resolve(&Invocation { name: "installer.channel".into(), args: vec!["files".into(), "beta".into()] }).expect_err("there is no beta channel");
        assert!(why.contains("(channel) should be one of stable or nightly"), "{why}");
        let why = c.resolve(&Invocation::new("installer.install")).expect_err("an app is named");
        assert!(why.contains("needs text as its argument 1 (app)"), "{why}");
        for info in c.commands() {
            assert!(info.params.is_some() && info.effect.is_some(), "{} has types and says what it does", info.name);
        }
        assert_eq!(c.info("installer.uninstall").and_then(|i| i.effect), Some(Effect::Outward));
    }

    #[test]
    fn the_apps_query_answers_with_each_apps_version_and_update() {
        use neo_desktop::control::Invocation;
        let world = Arc::new(pretend::sample());
        let mut h = harness(world.clone());
        looked(&mut h, &world);
        let (m, answer) = h.app().handle().shared.control.with(|c| c.commands().resolve_asking(&Invocation::new("installer.apps"))).unwrap();
        h.app_mut().send(m);
        let got = answer.unwrap().wait().unwrap();
        let apps = got.as_array().unwrap();
        assert_eq!(apps.len(), h.app().handle().rows.sample().len());
        let app = |short: &str| apps.iter().find(|a| a["app"] == short).unwrap_or_else(|| panic!("{short} in {got}")).clone();
        let code = app("code");
        assert_eq!((code["installed"].clone(), code["update"].clone(), code["running"].clone(), code["channel"].clone()), (json!(true), json!(true), json!(true), json!("stable")));
        assert!(code["version"].is_string() && code["newest"].is_string() && code["version"] != code["newest"], "{code}");
        let apollo = app("apollo");
        assert_eq!((apollo["installed"].clone(), apollo.get("version")), (json!(false), None));
        assert_eq!(app("shell")["channel"], "nightly");
    }

    #[test]
    fn commands_name_apps_by_their_short_names() {
        assert_eq!(app_index("files"), Ok(0));
        assert_eq!(app_index("System Monitor"), app_index("monitor"));
        assert!(app_index("nothing").is_err());
        let c = commands();
        let names: Vec<_> = c.commands().map(|i| i.name.clone()).collect();
        for n in ["installer.refresh", "installer.install", "installer.update-all", "installer.channel", "installer.settings", "installer.updates.check"] {
            assert!(names.iter().any(|x| x == n), "{n} in {names:?}");
        }
    }
}
