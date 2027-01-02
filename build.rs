//! On Windows, gives the program its name and icon: Explorer, the taskbar
//! and Task Manager show NeoToolbox, not the file's name
//! (`neo-installer-windows-x86_64.exe`). Built on Windows only; a build
//! for Windows made elsewhere goes without.

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=dist/icons/hicolor");
    #[cfg(windows)]
    windows::resources();
}

#[cfg(windows)]
mod windows {
    use std::path::PathBuf;

    pub fn resources() {
        if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
            return;
        }
        let out = PathBuf::from(std::env::var("OUT_DIR").expect("OUT_DIR"));
        let ico = out.join("NeoToolbox.ico");
        let mut res = winresource::WindowsResource::new();
        if write_ico(&ico).is_ok() {
            res.set_icon(ico.to_str().expect("a path in UTF-8"));
        }
        res.set("FileDescription", "NeoToolbox");
        res.set("ProductName", "NeoToolbox");
        res.set("InternalName", "NeoToolbox");
        res.set("CompanyName", "Neo");
        if let Err(e) = res.compile() {
            println!("cargo:warning=NeoToolbox's name and icon were not added to the program: {e}");
        }
    }

    /// Packs the PNG icons into an .ico, which Windows reads PNG entries of.
    fn write_ico(to: &std::path::Path) -> std::io::Result<()> {
        let mut pngs = Vec::new();
        for px in [16u32, 24, 32, 48, 64, 256] {
            pngs.push((px, std::fs::read(format!("dist/icons/hicolor/{px}x{px}/apps/org.neo.Installer.png"))?));
        }
        let mut bytes = vec![0, 0, 1, 0];
        bytes.extend_from_slice(&(pngs.len() as u16).to_le_bytes());
        let mut offset = 6 + 16 * pngs.len() as u32;
        for (px, data) in &pngs {
            let dim = if *px >= 256 { 0 } else { *px as u8 };
            bytes.extend_from_slice(&[dim, dim, 0, 0]);
            bytes.extend_from_slice(&1u16.to_le_bytes());
            bytes.extend_from_slice(&32u16.to_le_bytes());
            bytes.extend_from_slice(&(data.len() as u32).to_le_bytes());
            bytes.extend_from_slice(&offset.to_le_bytes());
            offset += data.len() as u32;
        }
        for (_, data) in &pngs {
            bytes.extend_from_slice(data);
        }
        std::fs::write(to, bytes)
    }
}
