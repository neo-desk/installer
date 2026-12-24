//! Project tasks for the Installer: `cargo xtask install`, `install --from
//! stable`, `uninstall`, `icons`, `package` and `manifest`. See `neo_xtask`.

use std::process::ExitCode;

use neo_xtask::catalog;
use neo_xtask::{AppInfo, Project};

/// The Installer as the catalog every Neo app shares lists it, so that the
/// two never differ.
fn apps() -> &'static [AppInfo] {
    static APPS: std::sync::OnceLock<Vec<AppInfo>> = std::sync::OnceLock::new();
    APPS.get_or_init(|| vec![catalog::find("neo-installer").expect("the catalog lists the Installer").app])
}

fn main() -> ExitCode {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).parent().expect("xtask lives in the workspace").to_path_buf();
    neo_xtask::main(Project { root, apps: apps(), repository: env!("CARGO_PKG_REPOSITORY") })
}
