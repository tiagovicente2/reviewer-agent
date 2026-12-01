#!/usr/bin/env bash
set -euo pipefail

REPO="${REVIEWER_AGENT_REPO:-tiagovicente2/reviewer-agent}"
APP_NAME="reviewer-agent"
INSTALL_DIR="${REVIEWER_AGENT_INSTALL_DIR:-$HOME/.local/share/reviewer-agent}"
BIN_DIR="${REVIEWER_AGENT_BIN_DIR:-$HOME/.local/bin}"
DESKTOP_DIR="${XDG_DATA_HOME:-$HOME/.local/share}/applications"

log() { printf '[reviewer-agent] %s\n' "$*"; }
fail() { printf '[reviewer-agent] error: %s\n' "$*" >&2; exit 1; }

command -v curl >/dev/null 2>&1 || fail "curl is required"
command -v tar >/dev/null 2>&1 || fail "tar is required"

os="$(uname -s | tr '[:upper:]' '[:lower:]')"
arch="$(uname -m)"
case "$os" in
  linux) platform="linux" ;;
  darwin) platform="macos" ;;
  *) fail "unsupported OS: $os" ;;
esac
case "$arch" in
  x86_64|amd64) arch="x64" ;;
  arm64|aarch64) arch="arm64" ;;
  *) fail "unsupported architecture: $arch" ;;
esac

artifact="reviewer-agent-${platform}-${arch}.tar.gz"
url="https://github.com/${REPO}/releases/latest/download/${artifact}"
tmp_dir="$(mktemp -d)"
trap 'rm -rf "$tmp_dir"' EXIT
checksum_url="https://github.com/${REPO}/releases/latest/download/SHA256SUMS"

if [[ -n "${REVIEWER_AGENT_ARTIFACT_PATH:-}" ]]; then
	[[ -f "$REVIEWER_AGENT_ARTIFACT_PATH" ]] || fail "verified update archive not found"
	archive_path="$REVIEWER_AGENT_ARTIFACT_PATH"
	log "using verified update archive: $archive_path"
else
	archive_path="$tmp_dir/$artifact"
	log "downloading ${url}"
	curl -fL "$url" -o "$archive_path"
	curl -fsL "$checksum_url" -o "$tmp_dir/SHA256SUMS" || fail "checksums unavailable"
	expected_checksum="$(awk -v artifact="$artifact" '$2 == artifact || $2 == "*"artifact { print $1 }' "$tmp_dir/SHA256SUMS")"
	[[ -n "$expected_checksum" ]] || fail "checksum file did not include $artifact"
	if command -v sha256sum >/dev/null 2>&1; then
		actual_checksum="$(sha256sum "$archive_path" | awk '{ print $1 }')"
	elif command -v shasum >/dev/null 2>&1; then
		actual_checksum="$(shasum -a 256 "$archive_path" | awk '{ print $1 }')"
	else
		fail "sha256sum or shasum is required"
	fi
	[[ "$actual_checksum" == "$expected_checksum" ]] || fail "checksum verification failed for $artifact"
	log "verified checksum for $artifact"
fi

rm -rf "$INSTALL_DIR"
mkdir -p "$INSTALL_DIR"
tar -xzf "$archive_path" -C "$INSTALL_DIR" --strip-components=1

launcher="$INSTALL_DIR/$APP_NAME"
if [[ ! -x "$launcher" ]]; then
  launcher="$(find "$INSTALL_DIR" -maxdepth 2 -type f -perm -111 \( -name "$APP_NAME" -o -name 'Reviewer Agent' \) | head -n 1 || true)"
fi
[[ -n "$launcher" && -x "$launcher" ]] || fail "app executable not found under $INSTALL_DIR"

mkdir -p "$BIN_DIR"
ln -sfn "$launcher" "$BIN_DIR/$APP_NAME"
log "installed launcher: $BIN_DIR/$APP_NAME"

if [[ "$platform" == "linux" ]]; then
  mkdir -p "$DESKTOP_DIR"
  HICOLOR_DIR="${XDG_DATA_HOME:-$HOME/.local/share}/icons/hicolor"
  APP_ID="dev.local.reviewer-agent"
  installed_hicolor=0
  for sz in 16 32 48 64 128 256 512; do
    src_icon="$INSTALL_DIR/assets/icon-${sz}.png"
    if [[ ! -f "$src_icon" && "$sz" == "512" && -f "$INSTALL_DIR/assets/icon.png" ]]; then
      src_icon="$INSTALL_DIR/assets/icon.png"
    fi
    if [[ -f "$src_icon" ]]; then
      dest_dir="$HICOLOR_DIR/${sz}x${sz}/apps"
      mkdir -p "$dest_dir"
      chmod 755 "$HICOLOR_DIR/${sz}x${sz}" "$dest_dir" 2>/dev/null || true
      cp "$src_icon" "$dest_dir/${APP_NAME}.png"
      ln -sfn "${APP_NAME}.png" "$dest_dir/${APP_ID}.png"
      installed_hicolor=1
    fi
  done
  if [[ "$installed_hicolor" -eq 1 ]]; then
    icon_value="$APP_NAME"
    command -v gtk-update-icon-cache >/dev/null 2>&1 && gtk-update-icon-cache -f -t "$HICOLOR_DIR" >/dev/null 2>&1 || true
  else
    icon_value="$INSTALL_DIR/icon.png"
    if [[ ! -f "$icon_value" ]]; then
      icon_value="$INSTALL_DIR/assets/icon.png"
    fi
    if [[ ! -f "$icon_value" ]]; then
      icon_value="$APP_NAME"
    fi
  fi
  cat > "$DESKTOP_DIR/reviewer-agent.desktop" <<EOF
[Desktop Entry]
Name=Reviewer Agent
Comment=AI-assisted GitHub pull request review drafts
Exec=$launcher
Icon=$icon_value
Terminal=false
Type=Application
Categories=Development;
StartupWMClass=$APP_ID
EOF
  command -v update-desktop-database >/dev/null 2>&1 && update-desktop-database "$DESKTOP_DIR" >/dev/null 2>&1 || true
  log "installed desktop entry: $DESKTOP_DIR/reviewer-agent.desktop (Icon=$icon_value)"
  if [[ -d "$INSTALL_DIR/assets/omarchy-icons" ]] && { command -v omarchy-theme-set-icons >/dev/null 2>&1 || [[ -d "$HOME/.config/omarchy" ]]; }; then
    installed_omarchy_icons=0
    for set_dir in "$INSTALL_DIR/assets/omarchy-icons"/*; do
      [[ -d "$set_dir" && -f "$set_dir/${APP_NAME}.svg.tpl" ]] || continue
      set_name="$(basename "$set_dir")"
      dest_set="$HOME/.config/omarchy/icons/$set_name"
      mkdir -p "$dest_set"
      cp "$set_dir/${APP_NAME}.svg.tpl" "$dest_set/${APP_NAME}.svg.tpl"
      installed_omarchy_icons=1
    done
    if [[ "$installed_omarchy_icons" -eq 1 ]]; then
      if command -v omarchy-theme-set-icons >/dev/null 2>&1; then
        omarchy-theme-set-icons >/dev/null 2>&1 || true
      fi
      log "installed Omarchy theme icon templates"
    fi
  fi
else
  apps_dir="${REVIEWER_AGENT_APPS_DIR:-$HOME/Applications}"
  app_bundle="$(find "$INSTALL_DIR" -maxdepth 1 -name '*.app' -type d | head -n 1 || true)"
  if [[ -n "$app_bundle" ]]; then
    mkdir -p "$apps_dir"
    rm -rf "$apps_dir/$(basename "$app_bundle")"
    cp -R "$app_bundle" "$apps_dir/"
    log "installed app bundle: $apps_dir/$(basename "$app_bundle")"
  else
    log "installed files: $INSTALL_DIR"
  fi
fi

log "done"
