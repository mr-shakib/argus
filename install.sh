#!/usr/bin/env bash
# Argus installer for GNOME on Ubuntu/Debian (GNOME Shell 48–50, Wayland or X11).
# Builds from source, installs into your home folder only, never touches system files
# except through the apt command it shows you first.
#
#   ./install.sh              full install (voice included)
#   ./install.sh --no-voice   skip the 190 MB speech model and the Super+Alt+A shortcut
set -euo pipefail

VOICE=1
for a in "$@"; do
    case "$a" in
        --no-voice) VOICE=0 ;;
        -h|--help) sed -n '2,8p' "$0"; exit 0 ;;
        *) echo "unknown option: $a"; exit 1 ;;
    esac
done

ROOT="$(cd "$(dirname "$0")" && pwd)"
UUID="argus@bitstreamhq.com"
BIN_DIR="$HOME/.local/bin"
EXT_DIR="$HOME/.local/share/gnome-shell/extensions/$UUID"
DATA_DIR="${XDG_DATA_HOME:-$HOME/.local/share}/argus"
CONF_DIR="${XDG_CONFIG_HOME:-$HOME/.config}/argus"
MODEL_URL="https://huggingface.co/ggerganov/whisper.cpp/resolve/main/ggml-small-q5_1.bin"

bold() { printf '\033[1m%s\033[0m\n' "$*"; }
ok()   { printf '  \033[32m✓\033[0m %s\n' "$*"; }
warn() { printf '  \033[33m!\033[0m %s\n' "$*"; }
die()  { printf '  \033[31m✕\033[0m %s\n' "$*"; exit 1; }
ask()  { local r; read -r -p "  $1 [Y/n] " r; [[ -z "$r" || "$r" =~ ^[Yy] ]]; }

bold "Argus installer"

# ---------------------------------------------------------------- 1. system
command -v gnome-shell >/dev/null || die "GNOME Shell not found. Argus needs GNOME 48, 49 or 50."
GS_VER="$(gnome-shell --version | grep -oE '[0-9]+' | head -1)"
if (( GS_VER < 48 || GS_VER > 50 )); then
    warn "GNOME Shell $GS_VER is untested (tested: 48–50). Continuing anyway."
else
    ok "GNOME Shell $GS_VER, ${XDG_SESSION_TYPE:-unknown} session"
fi

PKGS=(build-essential cmake clang pkg-config curl python3-gi gir1.2-gstreamer-1.0 gstreamer1.0-pipewire
      pipewire-bin libglib2.0-bin zenity libnotify-bin)
MISSING=()
if command -v dpkg-query >/dev/null; then
    for p in "${PKGS[@]}"; do
        dpkg-query -W -f='${Status}' "$p" 2>/dev/null | grep -q "install ok installed" || MISSING+=("$p")
    done
    if ((${#MISSING[@]})); then
        echo "  Missing packages: ${MISSING[*]}"
        if ask "Run: sudo apt install ${MISSING[*]} ?"; then
            sudo apt install -y "${MISSING[@]}"
        else
            die "install them and run ./install.sh again"
        fi
    fi
    ok "system packages"
else
    warn "not a Debian/Ubuntu system: make sure these (or equivalents) are installed: ${PKGS[*]}"
fi

# ---------------------------------------------------------------- 2. rust
if ! command -v cargo >/dev/null && [[ -x "$HOME/.cargo/bin/cargo" ]]; then export PATH="$HOME/.cargo/bin:$PATH"; fi
if ! command -v cargo >/dev/null; then
    echo "  Rust is not installed. The official installer is: curl https://sh.rustup.rs -sSf | sh"
    if ask "Install Rust with rustup now (into ~/.cargo)?"; then
        curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh -s -- -y --profile minimal
        export PATH="$HOME/.cargo/bin:$PATH"
    else
        die "install Rust, then run ./install.sh again"
    fi
fi
ok "Rust $(cargo --version | cut -d' ' -f2)"

# ---------------------------------------------------------------- 3. build
bold "Building (first build takes a few minutes)…"
( cd "$ROOT/agent" && CFLAGS="-march=native" CXXFLAGS="-march=native" cargo build --release --quiet )
mkdir -p "$BIN_DIR"
install -m 755 "$ROOT/agent/target/release/argus" "$BIN_DIR/argus"
ok "installed $BIN_DIR/argus"
case ":$PATH:" in *":$BIN_DIR:"*) ;; *) warn "$BIN_DIR is not on your PATH; add it in ~/.profile" ;; esac

# ---------------------------------------------------------------- 4. GNOME extension
mkdir -p "$EXT_DIR"
cp -r "$ROOT/bridge-extension/$UUID/." "$EXT_DIR/"
glib-compile-schemas "$EXT_DIR/schemas/"
# GNOME only knows extensions it scanned at login, so `gnome-extensions enable` fails for a
# new one: add it to the enabled list directly (it loads at next login).
gnome-extensions enable "$UUID" 2>/dev/null || {
    LIST="$(gsettings get org.gnome.shell enabled-extensions)"
    NEW="$(python3 -c "import ast,sys; l=ast.literal_eval(sys.argv[1].replace('@as ','')); u=sys.argv[2]; print(l if u in l else l+[u])" "$LIST" "$UUID")"
    gsettings set org.gnome.shell enabled-extensions "$NEW"
}
if [[ "$(gsettings get org.gnome.shell disable-user-extensions)" == "true" ]]; then
    warn "user extensions are switched off in GNOME; turning them on"
    gsettings set org.gnome.shell disable-user-extensions false
fi
ok "GNOME extension $UUID (loads at next login)"

# ---------------------------------------------------------------- 4b. app launcher
ICON_DIR="$HOME/.local/share/icons/hicolor/scalable/apps"
APP_DIR="$HOME/.local/share/applications"
mkdir -p "$ICON_DIR" "$APP_DIR"
cp "$ROOT/bridge-extension/$UUID/argus-eye.svg" "$ICON_DIR/argus.svg"
cat > "$APP_DIR/argus.desktop" <<DESKTOP
[Desktop Entry]
Type=Application
Name=Argus
GenericName=Desktop agent
Comment=Tell your desktop what to do, by voice or text
Exec=$BIN_DIR/argus open
Icon=argus
Terminal=false
Categories=Utility;Accessibility;
Keywords=assistant;agent;voice;AI;automation;
StartupNotify=false
DESKTOP
update-desktop-database "$APP_DIR" 2>/dev/null || true
ok "Argus in the app grid (opens the command bar; also Super+Alt+Space)"

# ---------------------------------------------------------------- 5. accessibility
gsettings set org.gnome.desktop.interface toolkit-accessibility true
ok "accessibility bus on (apps expose their buttons and fields)"

# Folders from the prototype (named desktop-agent) move to the new name once.
for pair in "${XDG_CONFIG_HOME:-$HOME/.config}/desktop-agent:$CONF_DIR" "${XDG_DATA_HOME:-$HOME/.local/share}/desktop-agent:$DATA_DIR"; do
    old="${pair%%:*}"; new="${pair##*:}"
    if [[ -d "$old" && ! -e "$new" ]]; then mv "$old" "$new"; ok "moved $old → $new"; fi
done

# ---------------------------------------------------------------- 6. API key
mkdir -p "$CONF_DIR"; chmod 700 "$CONF_DIR"
CONF="$CONF_DIR/config.json"
if [[ ! -f "$CONF" ]] || ! grep -q '"deepseek_api_key"' "$CONF"; then
    echo "  Argus uses DeepSeek as its brain. Get a key at https://platform.deepseek.com/api_keys"
    read -r -s -p "  Paste your DeepSeek API key (Enter to skip): " KEY; echo
    if [[ -n "$KEY" ]]; then
        umask 077
        python3 - "$CONF" "$KEY" <<'PY'
import json, os, sys
path, key = sys.argv[1], sys.argv[2]
cfg = json.load(open(path)) if os.path.exists(path) else {}
cfg["deepseek_api_key"] = key
json.dump(cfg, open(path, "w"), indent=2)
PY
        chmod 600 "$CONF"
        ok "key saved to $CONF (only you can read it)"
    else
        warn "no key: set DEEPSEEK_API_KEY or add \"deepseek_api_key\" to $CONF later"
    fi
else
    ok "DeepSeek key already configured"
fi

# ---------------------------------------------------------------- 7. voice
if (( VOICE )); then
    mkdir -p "$DATA_DIR/models"
    MODEL="$DATA_DIR/models/ggml-small-q5_1.bin"
    if [[ ! -s "$MODEL" ]]; then
        echo "  Downloading the Whisper speech model (190 MB, runs on your machine)…"
        curl -L --fail --progress-bar -o "$MODEL.part" "$MODEL_URL" && mv "$MODEL.part" "$MODEL"
    fi
    ok "speech model $(du -h "$MODEL" | cut -f1)"
    "$BIN_DIR/argus" setup-voice >/dev/null
    ok "voice shortcut Super+Alt+A (listener starts at login)"
fi

# ---------------------------------------------------------------- done
echo
bold "Almost done:"
echo "  1. Log out and log back in (GNOME loads the Argus extension at login)."
echo "  2. Run:  argus grant    → allow remote interaction once (turn ON \"Allow remote interaction\")"
echo "  3. Run:  argus doctor   → every line should say ok"
echo "  4. Press Super+Alt+Space (or click Argus in the app grid) and type a task.
     Or:   argus demo     → plays the on-screen animations"
echo "           argus run \"open Calculator and work out 12 times 34\""
(( VOICE )) && echo "           or press Super+Alt+A, speak, press it again."
echo
echo "  Stop Argus at any time: move the mouse, or press Ctrl+Super+Esc."
