#!/bin/sh
# termchat installer for macOS and Linux.
#
#   curl -fsSL https://raw.githubusercontent.com/prophecy1345/termchat.app/main/scripts/install.sh | sh
#
# The desktop app (ADR-018) instead:
#
#   curl -fsSL https://raw.githubusercontent.com/prophecy1345/termchat.app/main/scripts/install.sh | TERMCHAT_GUI=1 sh
#
# macOS: termchat.app into ~/Applications. Linux: termchat-gui into the
# install folder, a menu entry and an icon into ~/.local/share. Files fetched
# this way are not quarantined, so macOS opens the unsigned app without the
# Gatekeeper prompt (ADR-018, section 6).
#
# Downloads the release archive for this system, checks it against the
# release's SHA256SUMS, and installs the `termchat` binary, with lyrebird next
# to it for Tor bridges (ADR-015). Nothing else is
# changed. The checksum catches broken or truncated downloads. If the GitHub CLI
# is installed and signed in, the archive's build attestation is checked too:
# it says who built the archive, and without a valid one nothing is installed.
#
# Settings (environment variables):
#   TERMCHAT_VERSION      release tag, e.g. v0.1.1 (default: latest)
#   TERMCHAT_INSTALL_DIR  where to put the binary (default: ~/.local/bin)
#   TERMCHAT_BASE_URL     download from here instead of GitHub (mirrors, tests)
#   TERMCHAT_GUI          1: the desktop app instead of the terminal client
#   TERMCHAT_RELAY        1: termchat-relay, the server, as well
#   TERMCHAT_APP_DIR      macOS, with TERMCHAT_GUI: where termchat.app goes
#                         (default: ~/Applications)
set -eu

repo=prophecy1345/termchat.app
dest=${TERMCHAT_INSTALL_DIR:-$HOME/.local/bin}

case "$(uname -s)/$(uname -m)" in
    Darwin/arm64) target=aarch64-apple-darwin ;;
    Darwin/x86_64) target=x86_64-apple-darwin ;;
    Linux/x86_64 | Linux/amd64) target=x86_64-unknown-linux-musl ;;
    Linux/aarch64 | Linux/arm64) target=aarch64-unknown-linux-musl ;;
    Linux/armv7l | Linux/armv8l) target=armv7-unknown-linux-musleabihf ;;
    *) echo "termchat: no build for $(uname -s) $(uname -m)" >&2; exit 1 ;;
esac

tag=${TERMCHAT_VERSION:-latest}
if [ "$tag" = latest ]; then
    # GitHub redirects /releases/latest to /releases/tag/<tag>.
    tag=$(curl -fsSLI -o /dev/null -w '%{url_effective}' "https://github.com/$repo/releases/latest")
    tag=${tag##*/}
fi
base=${TERMCHAT_BASE_URL:-https://github.com/$repo/releases/download/$tag}
name=termchat
if [ -n "${TERMCHAT_GUI:-}" ]; then
    name=termchat-gui
    # A static musl program cannot load the system's OpenGL and X11/Wayland
    # libraries, so the desktop app is built against glibc.
    target=${target%-musl}
    case $target in
    armv7*) echo "termchat: no desktop app for 32-bit ARM; the terminal client has a build" >&2; exit 1 ;;
    *linux*) target=$target-gnu ;;
    esac
fi
archive="$name-$tag-$target.tar.gz"

tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
echo "Downloading $archive"
curl -fsSL "$base/$archive" -o "$tmp/$archive"
curl -fsSL "$base/SHA256SUMS" -o "$tmp/SHA256SUMS"

# `*name` is how sha256sum marks binary mode on some systems.
expected=$(awk -v f="$archive" '$2 == f || $2 == "*" f { print $1 }' "$tmp/SHA256SUMS")
if command -v sha256sum >/dev/null 2>&1; then
    actual=$(sha256sum "$tmp/$archive" | awk '{ print $1 }')
else
    actual=$(shasum -a 256 "$tmp/$archive" | awk '{ print $1 }')
fi
if [ -z "$expected" ] || [ "$expected" != "$actual" ]; then
    echo "termchat: checksum mismatch for $archive, nothing installed" >&2
    exit 1
fi

# stdin is this script when it comes from `curl | sh`: gh must not read it.
attested() {
    GH_HOST=github.com gh attestation verify "$tmp/$archive" --repo "$1" </dev/null >/dev/null
}
if gh auth status --hostname github.com </dev/null >/dev/null 2>&1 &&
    gh attestation verify --help </dev/null >/dev/null 2>&1; then
    # Releases up to 0.78.0 were built under the repository's first name.
    if ! attested "$repo" 2>"$tmp/why" && ! attested prophecy1345/termchat 2>/dev/null; then
        cat "$tmp/why" >&2
        echo "termchat: could not verify who built $archive, nothing installed" >&2
        exit 1
    fi
    echo "Build attestation verified"
fi

tar -xzf "$tmp/$archive" -C "$tmp"
src="$tmp/$name-$tag-$target"
if [ "$name" = termchat-gui ]; then
    case $target in
    *apple-darwin)
        apps=${TERMCHAT_APP_DIR:-$HOME/Applications}
        mkdir -p "$apps"
        # Copied beside the old one first: a failed copy leaves it working.
        rm -rf "$apps/.termchat.app.new" "$apps/.termchat.app.old"
        cp -R "$src/termchat.app" "$apps/.termchat.app.new"
        if [ -e "$apps/termchat.app" ]; then
            mv "$apps/termchat.app" "$apps/.termchat.app.old"
        fi
        if ! mv "$apps/.termchat.app.new" "$apps/termchat.app"; then
            mv "$apps/.termchat.app.old" "$apps/termchat.app" 2>/dev/null
            echo "termchat: could not install termchat.app; the old one stays" >&2
            exit 1
        fi
        rm -rf "$apps/.termchat.app.old"
        echo "Installed termchat $tag to $apps/termchat.app"
        echo "Open it from Launchpad or Spotlight: termchat.app"
        ;;
    *)
        mkdir -p "$dest"
        install -m 755 "$src/termchat-gui" "$dest/termchat-gui"
        for license in LICENSE.Hack.txt OFL.PTSerif.txt; do
            if [ -f "$src/$license" ]; then
                install -m 644 "$src/$license" "$dest/$license"
            fi
        done
        install -m 755 "$src/lyrebird" "$dest/lyrebird"
        share=${XDG_DATA_HOME:-$HOME/.local/share}
        mkdir -p "$share/applications" "$share/icons/hicolor/512x512/apps"
        cp "$src/termchat.png" "$share/icons/hicolor/512x512/apps/termchat.png"
        sed "s|^Exec=.*|Exec=$dest/termchat-gui|" "$src/termchat.desktop" > "$share/applications/termchat.desktop"
        if command -v update-desktop-database >/dev/null 2>&1; then
            update-desktop-database "$share/applications" 2>/dev/null || true
        fi
        echo "Installed termchat $tag to $dest/termchat-gui, with a menu entry"
        # The one library it cannot start without (ADR-098).
        if "$dest/termchat-gui" --version 2>&1 | grep -q libasound; then
            echo "It needs ALSA's library to start: install libasound2 (alsa-lib on Fedora and Arch)"
        fi
        ;;
    esac
    exit 0
fi
mkdir -p "$dest"
install -m 755 "$tmp/termchat-$tag-$target/termchat" "$dest/termchat"
# Releases before 0.3.0 have no lyrebird.
lyrebird="$tmp/termchat-$tag-$target/lyrebird"
[ -f "$lyrebird" ] && install -m 755 "$lyrebird" "$dest/lyrebird"
echo "Installed termchat $tag to $dest/termchat"
if [ -n "${TERMCHAT_RELAY:-}" ]; then
    install -m 755 "$tmp/termchat-$tag-$target/termchat-relay" "$dest/termchat-relay"
    echo "Installed the relay to $dest/termchat-relay"
fi

case ":$PATH:" in
    *":$dest:"*) echo "Run: termchat" ;;
    *)
        echo "$dest is not in your PATH. Add this line to ~/.zshrc or ~/.bashrc:"
        echo "    export PATH=\"$dest:\$PATH\""
        echo "or run it directly: $dest/termchat"
        ;;
esac
