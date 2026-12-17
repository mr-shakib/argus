// Desktop Agent Bridge (Argus): the parts of the agent that only the compositor can do on Wayland,
// plus the on-screen animation layer.
// D-Bus: com.bitstreamhq.Argus at /com/bitstreamhq/Argus on the session bus.
import Gio from 'gi://Gio';
import GLib from 'gi://GLib';
import St from 'gi://St';
import Meta from 'gi://Meta';
import Shell from 'gi://Shell';
import * as Main from 'resource:///org/gnome/shell/ui/main.js';
import {Extension} from 'resource:///org/gnome/shell/extensions/extension.js';
import {Overlay} from './overlay.js';

const IFACE = `
<node>
  <interface name="com.bitstreamhq.Argus">
    <method name="Version"><arg type="u" direction="out" name="version"/></method>
    <method name="GetFocusedWindow">
      <arg type="i" direction="out" name="buffer_x"/>
      <arg type="i" direction="out" name="buffer_y"/>
      <arg type="i" direction="out" name="frame_x"/>
      <arg type="i" direction="out" name="frame_y"/>
      <arg type="i" direction="out" name="frame_w"/>
      <arg type="i" direction="out" name="frame_h"/>
      <arg type="s" direction="out" name="title"/>
      <arg type="s" direction="out" name="wm_class"/>
      <arg type="i" direction="out" name="pid"/>
      <arg type="b" direction="out" name="is_x11"/>
    </method>
    <method name="ListWindows"><arg type="s" direction="out" name="json"/></method>
    <method name="ActivateWindow">
      <arg type="u" direction="in" name="id"/>
      <arg type="b" direction="out" name="ok"/>
    </method>
    <method name="ShowStatus"><arg type="s" direction="in" name="text"/></method>
    <method name="HideStatus"/>
    <method name="SetClipboard"><arg type="s" direction="in" name="text"/></method>
    <method name="BeginControl"/>
    <method name="ExpectPointer">
      <arg type="i" direction="in" name="x"/>
      <arg type="i" direction="in" name="y"/>
    </method>
    <method name="EndControl"/>
    <method name="TakeoverPending"><arg type="b" direction="out" name="pending"/></method>
    <!-- animation layer (v3) -->
    <method name="Look">
      <arg type="i" direction="in" name="x"/><arg type="i" direction="in" name="y"/>
      <arg type="i" direction="in" name="w"/><arg type="i" direction="in" name="h"/>
    </method>
    <method name="Target">
      <arg type="i" direction="in" name="x"/><arg type="i" direction="in" name="y"/>
      <arg type="i" direction="in" name="w"/><arg type="i" direction="in" name="h"/>
      <arg type="s" direction="in" name="label"/>
    </method>
    <method name="Glide">
      <arg type="i" direction="in" name="x"/><arg type="i" direction="in" name="y"/>
      <arg type="u" direction="in" name="ms"/>
    </method>
    <method name="Ripple">
      <arg type="i" direction="in" name="x"/><arg type="i" direction="in" name="y"/>
    </method>
    <method name="Typing"><arg type="b" direction="in" name="on"/></method>
    <method name="Finish">
      <arg type="b" direction="in" name="ok"/>
      <arg type="s" direction="in" name="text"/>
    </method>
    <method name="ClearEffects"/>
    <method name="SetOverlayVisible"><arg type="b" direction="in" name="visible"/></method>
    <method name="ReloadOverlay"><arg type="s" direction="out" name="result"/></method>
    <method name="ShowLauncher"/>
    <method name="OverlayInfo"><arg type="s" direction="out" name="info"/></method>
  </interface>
</node>`;

const POLL_MS = 50;
const TOLERANCE_PX = 6;

export default class ArgusBridge extends Extension {
    enable() {
        this._controlling = false;
        this._takeover = false;
        this._expected = [];
        this._pollId = 0;
        this._fx = new Overlay(this.path);
        this._fxInfo = 'bundled overlay.js';

        this._dbus = Gio.DBusExportedObject.wrapJSObject(IFACE, this);
        this._dbus.export(Gio.DBus.session, '/com/bitstreamhq/Argus');
        this._ownerId = Gio.bus_own_name(Gio.BusType.SESSION, 'com.bitstreamhq.Argus',
            Gio.BusNameOwnerFlags.REPLACE, null, null, null);

        try {
            this._settings = this.getSettings('org.gnome.shell.extensions.argus');
            Main.wm.addKeybinding('stop-agent', this._settings, Meta.KeyBindingFlags.NONE,
                Shell.ActionMode.ALL, () => this._markTakeover('Stopped (Ctrl+Super+Esc)'));
            Main.wm.addKeybinding('open-launcher', this._settings, Meta.KeyBindingFlags.NONE,
                Shell.ActionMode.NORMAL | Shell.ActionMode.OVERVIEW, () => this._fx.openLauncher());
            this._keybound = true;
        } catch (e) {
            console.warn(`argus: stop shortcut unavailable: ${e}`);
        }
    }

    disable() {
        if (this._keybound) {
            Main.wm.removeKeybinding('stop-agent');
            Main.wm.removeKeybinding('open-launcher');
        }
        this._keybound = false;
        this._stopPolling();
        if (this._ownerId) Gio.bus_unown_name(this._ownerId);
        this._ownerId = 0;
        this._dbus?.unexport();
        this._dbus = null;
        this._fx?.destroy();
        this._fx = null;
        this._settings = null;
    }

    Version() { return 5; }

    ShowLauncher() { this._fx.openLauncher(); }

    // Loads a fresh copy of overlay.js (a new file name is a new module), so visuals change without a logout.
    ReloadOverlay() {
        const src = Gio.File.new_for_path(`${this.path}/overlay.js`);
        const dir = GLib.build_filenamev([GLib.get_user_runtime_dir(), 'argus-overlay']);
        GLib.mkdir_with_parents(dir, 0o700);
        const stamp = Date.now();
        const dst = Gio.File.new_for_path(`${dir}/overlay-${stamp}.js`);
        try {
            src.copy(dst, Gio.FileCopyFlags.OVERWRITE, null, null);
        } catch (e) {
            return `copy failed: ${e.message}`;
        }
        import(dst.get_uri()).then(mod => {
            const next = new mod.Overlay(this.path);
            this._fx?.destroy();
            this._fx = next;
            this._fxInfo = `reloaded ${new Date(stamp).toISOString()} (overlay v${mod.OVERLAY_VERSION ?? '?'})`;
            try { dst.delete(null); } catch (_e) {}
        }).catch(e => {
            this._fxInfo = `reload FAILED: ${e}`;
            console.error(`argus: overlay reload failed: ${e}`);
        });
        return 'reloading';
    }

    OverlayInfo() { return this._fxInfo; }

    // ---------- window info / control ----------
    GetFocusedWindow() {
        const w = global.display.focus_window;
        if (!w) return [0, 0, 0, 0, 0, 0, '', '', 0, false];
        const b = w.get_buffer_rect();
        const f = w.get_frame_rect();
        return [b.x, b.y, f.x, f.y, f.width, f.height,
            w.get_title() ?? '', w.get_wm_class() ?? '', w.get_pid(),
            w.get_client_type() === Meta.WindowClientType.X11];
    }

    ListWindows() {
        const wins = global.display.list_all_windows()
            .filter(w => !w.skip_taskbar && w.get_window_type() === Meta.WindowType.NORMAL)
            .map(w => {
                const f = w.get_frame_rect();
                return {id: w.get_id(), title: w.get_title() ?? '', wm_class: w.get_wm_class() ?? '',
                    pid: w.get_pid(), focused: w.has_focus(), minimized: w.minimized,
                    x: f.x, y: f.y, w: f.width, h: f.height};
            });
        return JSON.stringify(wins);
    }

    ActivateWindow(id) {
        const w = global.display.list_all_windows().find(x => x.get_id() === id);
        if (!w) return false;
        w.activate(global.get_current_time());
        return true;
    }

    SetClipboard(text) {
        St.Clipboard.get_default().set_text(St.ClipboardType.CLIPBOARD, text);
    }

    BeginControl() {
        this._controlling = true;
        this._takeover = false;
        const [x, y] = global.get_pointer();
        this._expected = [[x, y]];
        this._startPolling();
    }

    ExpectPointer(x, y) {
        this._expected = [this._expected.at(-1) ?? [x, y], [x, y]];
    }

    EndControl() {
        this._controlling = false;
        this._stopPolling();
    }

    TakeoverPending() { return this._takeover; }

    // ---------- visuals: delegated to overlay.js ----------
    ShowStatus(text) { this._fx.status(text); }
    HideStatus() { this._fx.hideStatus(); }
    Finish(ok, text) { this._fx.finish(ok, text); }
    Look(x, y, w, h) { this._fx.look(x, y, w, h); }
    Target(x, y, w, h, label) { this._fx.target(x, y, w, h, label); }
    Glide(x, y, ms) { this._fx.glide(x, y, ms); }
    Ripple(x, y) { this._fx.ripple(x, y); }
    Typing(on) { this._fx.typing(on); }
    ClearEffects() { this._fx.clear(); }
    SetOverlayVisible(visible) { this._fx.setVisible(visible); }

    // ---------- takeover ----------
    _markTakeover(msg) {
        this._takeover = true;
        if (this._controlling) {
            this._controlling = false;
            this._stopPolling();
        }
        this._fx.finish(false, `⏸ ${msg}`);
    }

    _startPolling() {
        if (this._pollId) return;
        this._pollId = GLib.timeout_add(GLib.PRIORITY_DEFAULT, POLL_MS, () => {
            if (!this._controlling) { this._pollId = 0; return GLib.SOURCE_REMOVE; }
            const [x, y] = global.get_pointer();
            const near = this._expected.some(([ex, ey]) =>
                Math.abs(ex - x) <= TOLERANCE_PX && Math.abs(ey - y) <= TOLERANCE_PX);
            if (!near) {
                this._pollId = 0;
                this._markTakeover('Paused: you moved the mouse');
                return GLib.SOURCE_REMOVE;
            }
            return GLib.SOURCE_CONTINUE;
        });
    }

    _stopPolling() {
        if (this._pollId) GLib.source_remove(this._pollId);
        this._pollId = 0;
    }
}
