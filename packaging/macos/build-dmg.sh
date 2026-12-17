#!/usr/bin/env bash
# Build the macOS application bundle and wrap it in a disk image.
#
# Run this ON a Mac. Everything it uses (hdiutil, iconutil, sips, lipo,
# codesign) ships with macOS and the Xcode command line tools; there is no
# cross-compiling to Apple platforms from Linux, because the SDK may not be
# redistributed.
#
#   packaging/macos/build-dmg.sh
#
# Needs: Xcode command line tools   xcode-select --install
#        Rust                       https://rustup.rs
#
# Signing is optional and off by default. Without it the disk image still
# works, but see "Opening it the first time" at the end of the run.
#
#   SIGN_ID="Developer ID Application: Your Name (TEAMID)" \
#   NOTARY_PROFILE=alterion \
#     packaging/macos/build-dmg.sh

set -euo pipefail

here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
root="$(cd "$here/../.." && pwd)"
# The shared app shell the editor is built on, and where the assistant bridge
# lives. It sits beside this repository, as Cargo.toml expects.
shell="${ALTERION_SHELL_DIR:-$root/../alterion-open-app-shell}"
[ -f "$shell/Cargo.toml" ] || { echo "alterion-open-app-shell not found at $shell (set ALTERION_SHELL_DIR)" >&2; exit 1; }
version="$(sed -n 's/^version = "\(.*\)"/\1/p' "$root/Cargo.toml" | head -1)"
# CFBundleVersion has to be numeric, so a pre-release suffix is dropped from it
# and kept in the version people actually read.
build_number="${version%%-*}"

app_name="Alterion Open Project"
bin_name="alterion-open-project"
# The splash launcher. It goes into Contents/MacOS beside the editor, which is
# where it looks for it, but it is not the bundle's executable: see Info.plist.
launcher_name="alterion-launcher"
# The bridge an AI assistant starts. Beside the launcher, which it starts when
# the editor is not running; an assistant is pointed at it by its full path,
# Contents/MacOS/alterion-mcp inside the installed bundle.
bridge_name="alterion-mcp"
staging="$here/stage"
dist="$here/dist"
app="$staging/$app_name.app"

step() { printf '\n\033[36m==>\033[0m %s\n' "$1"; }
warn() { printf '\033[33mwarning:\033[0m %s\n' "$1" >&2; }
die()  { printf '\033[31merror:\033[0m %s\n' "$1" >&2; exit 1; }

step "Checking the machine"
[ "$(uname -s)" = "Darwin" ] || die "this has to run on macOS; Apple's SDK cannot be redistributed, so there is no cross-compile from Linux"
command -v cargo    >/dev/null || die "cargo not found; install Rust from https://rustup.rs"
command -v hdiutil  >/dev/null || die "hdiutil not found; install the Xcode command line tools with: xcode-select --install"
command -v iconutil >/dev/null || die "iconutil not found; install the Xcode command line tools with: xcode-select --install"

step "Building universal binaries"
# Both architectures, joined with lipo, so one download runs on an Apple
# silicon Mac and on an Intel one without Rosetta. The editor and the launcher
# come from the one workspace, so the splash always matches the editor.
targets=(aarch64-apple-darwin x86_64-apple-darwin)
built=()
built_launcher=()
built_bridge=()
for target in "${targets[@]}"; do
  if ! rustup target list --installed | grep -qx "$target"; then
    echo "  adding $target"
    rustup target add "$target"
  fi
  echo "  building $target"
  ( cd "$root" && cargo build --release --target "$target" --package aop-app --package aop-launcher )
  # The bridge is the shell's, shared by every Alterion application.
  ( cd "$shell" && cargo build --release --target "$target" --package alterion-mcp )
  built+=("$root/target/$target/release/$bin_name")
  built_launcher+=("$root/target/$target/release/$launcher_name")
  built_bridge+=("$shell/target/$target/release/$bridge_name")
done

step "Assembling the bundle"
rm -rf "$staging"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources" "$dist"

lipo -create -output "$app/Contents/MacOS/$bin_name" "${built[@]}"
chmod +x "$app/Contents/MacOS/$bin_name"
lipo -info "$app/Contents/MacOS/$bin_name" | sed 's/^/  /'
lipo -create -output "$app/Contents/MacOS/$launcher_name" "${built_launcher[@]}"
chmod +x "$app/Contents/MacOS/$launcher_name"
lipo -info "$app/Contents/MacOS/$launcher_name" | sed 's/^/  /'
lipo -create -output "$app/Contents/MacOS/$bridge_name" "${built_bridge[@]}"
chmod +x "$app/Contents/MacOS/$bridge_name"
lipo -info "$app/Contents/MacOS/$bridge_name" | sed 's/^/  /'

sed -e "s/__VERSION__/$version/" -e "s/__BUILD__/$build_number/" \
  "$here/Info.plist" > "$app/Contents/Info.plist"
printf 'APPL????' > "$app/Contents/PkgInfo"

step "Building the icons"
# Two of them. One .icns holds every size the Finder, the Dock and Spotlight
# ask for, and a .aprj in a folder should look like a document rather than
# like a second copy of the application.

render_1024() {
  local svg="$1" out="$2"
  # Already a raster: sips resizes from it directly, so nothing has to render
  # an SVG at all.
  case "$svg" in
    *.png) cp "$svg" "$out"; return ;;
  esac
  if command -v rsvg-convert >/dev/null; then
    rsvg-convert -w 1024 -h 1024 "$svg" -o "$out"
  elif command -v magick >/dev/null; then
    magick -background none "$svg" -resize 1024x1024 "$out"
  elif command -v qlmanage >/dev/null; then
    # Nothing installed, so fall back to what macOS itself can already do.
    qlmanage -t -s 1024 -o "$(dirname "$out")" "$svg" >/dev/null 2>&1 || true
    [ -f "$(dirname "$out")/$(basename "$svg").png" ] \
      && mv "$(dirname "$out")/$(basename "$svg").png" "$out"
  fi
}

make_icns() {
  local svg="$1" name="$2"
  local iconset="$staging/$name.iconset"
  local source_png="$staging/$name-1024.png"
  mkdir -p "$iconset"
  render_1024 "$svg" "$source_png"
  if [ -f "$source_png" ]; then
    for size in 16 32 64 128 256 512; do
      sips -z $size $size "$source_png" --out "$iconset/icon_${size}x${size}.png" >/dev/null
      sips -z $((size * 2)) $((size * 2)) "$source_png" \
        --out "$iconset/icon_${size}x${size}@2x.png" >/dev/null
    done
    iconutil -c icns "$iconset" -o "$app/Contents/Resources/$name.icns"
    echo "  $name built"
  else
    warn "could not render $(basename "$svg"), so $name will fall back"
    warn "install librsvg (brew install librsvg) and run again to fix it"
  fi
  rm -rf "$iconset" "$source_png"
}

# Either format, a PNG preferred when both are there.
artwork() {
  local base="$root/packaging/linux/$1"
  for candidate in "$base.png" "$base.svg"; do
    [ -f "$candidate" ] && { printf '%s' "$candidate"; return 0; }
  done
  # Explicit, because the loop's last act is a test that failed, and under
  # `set -e` a function returning that status kills the script at the
  # assignment rather than leaving an empty string to be checked.
  return 0
}
icon_src="$(artwork "$bin_name")"
make_icns "$icon_src" AppIcon
# Until the document artwork exists the application icon stands in, so this
# never fails a build; it simply looks like it does today.
doc_src="$(artwork alterion-project-document)"
[ -n "$doc_src" ] || doc_src="$icon_src"
make_icns "$doc_src" DocumentIcon

step "Signing"
if [ -n "${SIGN_ID:-}" ]; then
  # The hardened runtime is what notarisation requires. gpui draws the window
  # itself and nothing runs outside this bundle, so no extra entitlements are
  # needed. Inside out: every executable in Contents/MacOS (the app, its
  # launcher and the MCP bridge) gets its own signature with a timestamp,
  # since the notary rejects helpers that `--deep` alone covered, then the
  # bundle is sealed over them.
  for exe in "$app/Contents/MacOS/"*; do
    [ -f "$exe" ] && [ -x "$exe" ] || continue
    codesign --force --options runtime --timestamp --sign "$SIGN_ID" "$exe"
  done
  codesign --force --options runtime --timestamp \
    --sign "$SIGN_ID" "$app"
  codesign --verify --strict --verbose=2 "$app" 2>&1 | sed 's/^/  /'
  echo "  signed as $SIGN_ID"
else
  # An ad hoc signature is not a substitute for a real one, but an entirely
  # unsigned bundle is refused outright on Apple silicon, so this at least
  # lets the person who built it run it.
  codesign --force --deep --sign - "$app" 2>/dev/null && echo "  signed ad hoc (SIGN_ID was not set)"
fi

step "Building the disk image"
dmg="$dist/AlterionOpenProject-$version.dmg"
rm -f "$dmg"
# A symlink to /Applications is the whole of the install: the user drags the
# bundle across. Nothing is written outside the folder they choose.
ln -s /Applications "$staging/Applications"
hdiutil create -volname "$app_name" -srcfolder "$staging" \
  -ov -format UDZO -quiet "$dmg"
rm -f "$staging/Applications"

if [ -n "${SIGN_ID:-}" ]; then
  codesign --force --sign "$SIGN_ID" "$dmg"
fi

step "Notarising"
if [ -n "${NOTARY_PROFILE:-}" ] && [ -n "${SIGN_ID:-}" ]; then
  # Apple staples its verdict onto the image so Gatekeeper can check it
  # without going online.
  # NOTARY_KEYCHAIN names the keychain holding the profile when it is not the
  # login one (the release workflow keeps it in a throwaway keychain).
  out="$(xcrun notarytool submit "$dmg" --keychain-profile "$NOTARY_PROFILE" \
    ${NOTARY_KEYCHAIN:+--keychain "$NOTARY_KEYCHAIN"} --wait 2>&1)" || true
  printf '%s\n' "$out" | sed 's/^/  /'
  if ! printf '%s\n' "$out" | grep -q "status: Accepted"; then
    # The log says which binary or signature Apple refused.
    id="$(printf '%s\n' "$out" | sed -n 's/^ *id: //p' | head -1)"
    [ -n "$id" ] && xcrun notarytool log "$id" --keychain-profile "$NOTARY_PROFILE" \
      ${NOTARY_KEYCHAIN:+--keychain "$NOTARY_KEYCHAIN"} || true
    die "notarisation was not accepted"
  fi
  xcrun stapler staple "$dmg"
  echo "  notarised and stapled"
elif [ -n "${SIGN_ID:-}" ]; then
  warn "signed but not notarised; set NOTARY_PROFILE to do that too"
else
  warn "not signed, so Gatekeeper will refuse it on another Mac"
fi

step "Done"
ls -lh "$dmg"

if [ -z "${NOTARY_PROFILE:-}" ]; then
  cat <<'NOTE'

Opening it the first time
-------------------------
This image is not notarised, so macOS will say the application "cannot be
opened because the developer cannot be verified". That is Gatekeeper refusing
an unknown signature, not a problem with the build.

To open it anyway: right click the application and choose Open, then confirm.
That only has to be done once per machine.

To stop it happening at all, the build needs an Apple Developer account
(99 USD a year), then:

  SIGN_ID="Developer ID Application: Your Name (TEAMID)" \
  NOTARY_PROFILE=alterion \
    packaging/macos/build-dmg.sh

where NOTARY_PROFILE is a keychain profile made once with:

  xcrun notarytool store-credentials alterion \
    --apple-id you@example.com --team-id TEAMID --password APP_SPECIFIC_PASSWORD
NOTE
fi
