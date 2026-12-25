//! NeoToolbox's icon in the menu bar or system tray, with a small menu.
//!
//! Closing NeoToolbox's window leaves it running here, so that it goes on
//! checking for updates; the icon opens the window again, and its menu
//! quits it.
//!
//! macOS and Windows use the `tray-icon` crate. Linux uses the
//! StatusNotifierItem protocol over D-Bus, which KDE, and GNOME with the
//! AppIndicator extension, show in their trays. Where no tray is there to
//! show it, there is no icon, and closing the window quits as before.

/// What the user chose from the menu, or what became of the tray.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TrayAction {
    /// Show the window.
    Open,
    /// Look for updates now.
    Check,
    Quit,
    /// The tray that showed the icon went away (Linux), so the icon cannot
    /// be reached until it is back.
    #[cfg_attr(not(all(unix, not(target_os = "macos"))), allow(dead_code))]
    Gone,
    /// It is back.
    #[cfg_attr(not(all(unix, not(target_os = "macos"))), allow(dead_code))]
    Back,
}

pub use imp::Tray;

#[cfg(any(target_os = "macos", windows))]
mod imp {
    use super::*;
    use tray_icon::menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem};
    use tray_icon::{Icon, TrayIcon, TrayIconBuilder};

    pub struct Tray {
        // Kept so that the icon stays.
        _icon: TrayIcon,
        status: MenuItem,
    }

    /// Decodes the PNG drawn by `cargo xtask icons`.
    fn icon(png: &[u8]) -> Result<Icon, String> {
        let mut reader = png::Decoder::new(std::io::Cursor::new(png)).read_info().map_err(|e| e.to_string())?;
        let mut pixels = vec![0; reader.output_buffer_size().ok_or("the tray icon is too large")?];
        let info = reader.next_frame(&mut pixels).map_err(|e| e.to_string())?;
        if info.color_type != png::ColorType::Rgba || info.bit_depth != png::BitDepth::Eight {
            return Err("the tray icon is not 8-bit RGBA".into());
        }
        pixels.truncate(info.buffer_size());
        Icon::from_rgba(pixels, info.width, info.height).map_err(|e| e.to_string())
    }

    impl Tray {
        /// Adds the icon. On macOS this must run on the main thread once the
        /// app's event loop has started.
        pub fn new(status: &str, send: impl Fn(TrayAction) + Send + Sync + 'static) -> Result<Self, String> {
            let open = MenuItem::new("Open NeoToolbox", true, None);
            // What it found: said, not something to choose.
            let line = MenuItem::new(status, false, None);
            let check = MenuItem::new("Check for Updates", true, None);
            let quit = MenuItem::new("Quit NeoToolbox", true, None);
            let menu = Menu::new();
            menu.append_items(&[&open, &PredefinedMenuItem::separator(), &line, &check, &PredefinedMenuItem::separator(), &quit]).map_err(|e| e.to_string())?;
            let (open_id, check_id, quit_id) = (open.id().clone(), check.id().clone(), quit.id().clone());
            let chosen = move |id: &tray_icon::menu::MenuId| {
                let action = if *id == open_id {
                    TrayAction::Open
                } else if *id == check_id {
                    TrayAction::Check
                } else if *id == quit_id {
                    TrayAction::Quit
                } else {
                    return;
                };
                send(action);
            };
            // On macOS the framework has the program's one menu handler, for the
            // menu bar, and passes on what is chosen; elsewhere it is ours to set.
            if cfg!(target_os = "macos") {
                neo::on_menu_chosen(move |id| chosen(&tray_icon::menu::MenuId::new(id)));
            } else {
                MenuEvent::set_event_handler(Some(move |e: MenuEvent| chosen(e.id())));
            }
            let glyph = icon(include_bytes!("../dist/icons/tray/installer.png"))?;
            let icon = TrayIconBuilder::new().with_menu(Box::new(menu)).with_tooltip("NeoToolbox");
            // A template icon is tinted by the system to suit a light or dark menu bar.
            #[cfg(target_os = "macos")]
            let icon = icon.with_icon_templated(glyph);
            #[cfg(not(target_os = "macos"))]
            let icon = icon.with_icon(glyph);
            Ok(Self { _icon: icon.build().map_err(|e| e.to_string())?, status: line })
        }

        pub fn update(&self, status: &str) {
            self.status.set_text(status);
        }
    }
}

#[cfg(all(unix, not(target_os = "macos")))]
mod imp {
    use super::*;
    use ksni::blocking::TrayMethods;
    use ksni::menu::StandardItem;

    struct Item {
        status: String,
        send: Box<dyn Fn(TrayAction) + Send + Sync>,
    }

    impl ksni::Tray for Item {
        fn id(&self) -> String {
            "org.neo.Installer".into()
        }

        fn title(&self) -> String {
            "NeoToolbox".into()
        }

        fn icon_name(&self) -> String {
            // The app's own icon, installed with it.
            "org.neo.Installer".into()
        }

        fn activate(&mut self, _x: i32, _y: i32) {
            (self.send)(TrayAction::Open);
        }

        fn menu(&self) -> Vec<ksni::MenuItem<Self>> {
            let item = |label: &str, action: TrayAction| -> ksni::MenuItem<Self> { StandardItem { label: label.into(), activate: Box::new(move |t: &mut Self| (t.send)(action)), ..Default::default() }.into() };
            vec![
                item("Open NeoToolbox", TrayAction::Open),
                ksni::MenuItem::Separator,
                StandardItem { label: self.status.clone(), enabled: false, ..Default::default() }.into(),
                item("Check for Updates", TrayAction::Check),
                ksni::MenuItem::Separator,
                item("Quit NeoToolbox", TrayAction::Quit),
            ]
        }

        fn watcher_online(&self) {
            (self.send)(TrayAction::Back);
        }

        fn watcher_offline(&self, _reason: ksni::OfflineReason) -> bool {
            // Kept, to come back with the tray; meanwhile the window shows.
            (self.send)(TrayAction::Gone);
            true
        }
    }

    pub struct Tray(ksni::blocking::Handle<Item>);

    impl Tray {
        /// Adds the icon, or says why not: with no tray to show it (no
        /// StatusNotifierWatcher on the session bus), there is none.
        pub fn new(status: &str, send: impl Fn(TrayAction) + Send + Sync + 'static) -> Result<Self, String> {
            Item { status: status.to_owned(), send: Box::new(send) }.spawn().map(Tray).map_err(|e| e.to_string())
        }

        pub fn update(&self, status: &str) {
            let status = status.to_owned();
            self.0.update(move |t| t.status = status);
        }
    }
}

#[cfg(not(any(unix, windows)))]
mod imp {
    use super::*;

    pub struct Tray;

    impl Tray {
        pub fn new(_status: &str, _send: impl Fn(TrayAction) + Send + Sync + 'static) -> Result<Self, String> {
            Err("this platform has no tray".into())
        }

        pub fn update(&self, _status: &str) {}
    }
}
