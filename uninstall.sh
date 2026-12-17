#!/usr/bin/env bash
# Removes Argus from your home folder.
#   ./uninstall.sh          keeps your config (API key) and the speech model
#   ./uninstall.sh --purge  also deletes ~/.config/argus and ~/.local/share/argus
set -euo pipefail
PURGE=0; [[ "${1:-}" == "--purge" ]] && PURGE=1
UUID="argus@bitstreamhq.com"
KB="/org/gnome/settings-daemon/plugins/media-keys/custom-keybindings/argus/"

pkill -x argus 2>/dev/null || true
gnome-extensions disable "$UUID" 2>/dev/null || true
rm -rf "$HOME/.local/share/gnome-shell/extensions/$UUID"
rm -f "$HOME/.local/bin/argus" "$HOME/.config/autostart/argus-listen.desktop" \
      "$HOME/.local/share/applications/argus.desktop" "$HOME/.local/share/icons/hicolor/scalable/apps/argus.svg"

# Remove the Super+Alt+A shortcut from the custom keybinding list.
LIST="$(gsettings get org.gnome.settings-daemon.plugins.media-keys custom-keybindings)"
NEW="$(python3 -c "import ast,sys; l=ast.literal_eval(sys.argv[1].replace('@as ','')); print([x for x in l if x!=sys.argv[2]])" "$LIST" "$KB")"
gsettings set org.gnome.settings-daemon.plugins.media-keys custom-keybindings "$NEW"
gsettings reset-recursively "org.gnome.settings-daemon.plugins.media-keys.custom-keybinding:$KB" 2>/dev/null || true

if (( PURGE )); then
    rm -rf "${XDG_CONFIG_HOME:-$HOME/.config}/argus" "${XDG_DATA_HOME:-$HOME/.local/share}/argus"
    echo "Argus removed, including config and models."
else
    echo "Argus removed. Config (API key) and speech model kept; use --purge to delete them."
fi
echo "Log out and back in to unload the GNOME extension."
