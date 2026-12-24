#!/bin/bash
# Makes the Installer's disk image for macOS: Installer.app beside a
# shortcut to Applications, so that it is installed once by dragging it
# across. After that the Installer updates itself, and every other Neo app,
# in place.
#
#   dist/macos/make-dmg.sh PROGRAM VERSION OUT.dmg
#
# PROGRAM is the built neo-installer. Runs on macOS only (iconutil,
# codesign, hdiutil). The app is signed ad hoc, not by Apple, so macOS asks
# once before it first opens.
set -euo pipefail

program=$1
version=$2
out=$3

here=$(cd "$(dirname "$0")" && pwd)
iconset="$here/../icons/macos/org.neo.Installer.iconset"
work=$(mktemp -d)
stage="$work/stage"
app="$stage/Installer.app"

mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
cp "$program" "$app/Contents/MacOS/neo-installer"
chmod 755 "$app/Contents/MacOS/neo-installer"
iconutil -c icns "$iconset" -o "$app/Contents/Resources/AppIcon.icns"

# The same Info.plist `cargo xtask install` writes (neo-xtask's platform.rs),
# with this release's version.
cat > "$app/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>CFBundleDevelopmentRegion</key><string>en</string>
    <key>CFBundleDisplayName</key><string>Installer</string>
    <key>CFBundleExecutable</key><string>neo-installer</string>
    <key>CFBundleIconFile</key><string>AppIcon</string>
    <key>CFBundleIdentifier</key><string>org.neo.Installer</string>
    <key>CFBundleInfoDictionaryVersion</key><string>6.0</string>
    <key>CFBundleName</key><string>Installer</string>
    <key>CFBundlePackageType</key><string>APPL</string>
    <key>CFBundleShortVersionString</key><string>$version</string>
    <key>CFBundleVersion</key><string>$version</string>
    <key>LSApplicationCategoryType</key><string>public.app-category.utilities</string>
    <key>LSMinimumSystemVersion</key><string>11.0</string>
    <key>NSHighResolutionCapable</key><true/>
    <key>NSSupportsAutomaticGraphicsSwitching</key><true/>
</dict>
</plist>
PLIST
plutil -lint "$app/Contents/Info.plist"

# Ad hoc, named by the app ID, as `cargo xtask install` signs it, so that
# its own updates keep macOS's permissions.
codesign --force --deep --sign - --identifier org.neo.Installer -r '=designated => identifier "org.neo.Installer"' "$app"
codesign --verify --deep --strict "$app"
codesign -dv "$app" 2>&1 | grep -E '^(Identifier|Signature)='

ln -s /Applications "$stage/Applications"

# A writable image first, to lay out its window; then the compressed one.
rw="$work/rw.dmg"
hdiutil create -quiet -volname "Neo Installer" -srcfolder "$stage" -fs HFS+ -format UDRW -ov "$rw"
# Under /Volumes, where Finder sees it as a disk to lay out.
mount=$(hdiutil attach -readwrite -noverify -noautoopen "$rw" | grep -o '/Volumes/.*$' | sed 's/[[:space:]]*$//' | head -n1)
[ -d "$mount" ] || { echo "could not mount $rw"; exit 1; }
volume=$(basename "$mount")
cp "$app/Contents/Resources/AppIcon.icns" "$mount/.VolumeIcon.icns"
SetFile -a C "$mount" 2>/dev/null || true
# Finder lays out the window: the app on the left, Applications on the
# right. Without a Finder (or its permission), the image still works; its
# window is just laid out by Finder's defaults.
osascript - "$volume" <<'OSA' || echo "warning: could not lay out the window; it will use Finder's defaults"
on run argv
tell application "Finder"
    tell disk (item 1 of argv)
        open
        set current view of container window to icon view
        set toolbar visible of container window to false
        set statusbar visible of container window to false
        set the bounds of container window to {200, 120, 740, 460}
        set opts to the icon view options of container window
        set arrangement of opts to not arranged
        set icon size of opts to 128
        set position of item "Installer.app" of container window to {140, 160}
        set position of item "Applications" of container window to {400, 160}
        update without registering applications
        delay 1
        close
    end tell
end tell
end run
OSA
[ -f "$mount/.DS_Store" ] && echo "laid out the window"
ls -la "$mount"
sync
hdiutil detach -quiet "$mount" || { sleep 2; hdiutil detach -force "$mount"; }
rm -f "$out"
hdiutil convert -quiet "$rw" -format UDZO -imagekey zlib-level=9 -o "$out"
hdiutil verify -quiet "$out"
rm -rf "$work"
echo "made $out"
