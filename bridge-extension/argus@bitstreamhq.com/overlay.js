// Argus overlay: every visual effect lives here so it can be hot-reloaded
// (bridge D-Bus method ReloadOverlay) without logging out.
// Style: one accent colour, solid strokes, no blur or glow.
import Gio from 'gi://Gio';
import GLib from 'gi://GLib';
import St from 'gi://St';
import Clutter from 'gi://Clutter';
import Shell from 'gi://Shell';
import * as Main from 'resource:///org/gnome/shell/ui/main.js';

export const OVERLAY_VERSION = 7;

const ACCENT = '#2EC4B6';
const INK = '#0F1416';
const FAIL = '#E5534B';
const ASK = '#E3A008';
const EASE = Clutter.AnimationMode.EASE_OUT_CUBIC;

const pillStyle = border => `background-color: rgba(15,20,22,0.95); color: #EDF2F2; font-size: 14px;
    padding: 8px 16px 8px 12px; border-radius: 999px; border: 1px solid ${border}; spacing: 10px;`;

class Brackets {
    constructor(parent, {thickness = 3, alpha = 1}) {
        this.rect = null;
        this.corners = ['tl', 'tr', 'bl', 'br'].map(pos => {
            const sides = {tl: ['top', 'left'], tr: ['top', 'right'], bl: ['bottom', 'left'], br: ['bottom', 'right']}[pos];
            const c = new St.Widget({reactive: false, opacity: 0});
            c.set_style(`border-color: ${ACCENT}; ` + sides.map(s => `border-${s}-width: ${thickness}px;`).join(' '));
            c._pos = pos;
            c._alpha = Math.round(255 * alpha);
            parent.add_child(c);
            return c;
        });
    }

    show(x, y, w, h, {spread = 0, duration = 200, maxLen = 22} = {}) {
        this.rect = [x, y, w, h];
        const L = Math.max(10, Math.min(maxLen, Math.floor(Math.min(w, h) / 3)));
        for (const c of this.corners) {
            const cx = c._pos.endsWith('l') ? x : x + w - L;
            const cy = c._pos.startsWith('t') ? y : y + h - L;
            c.remove_all_transitions();
            c.set_size(L, L);
            if (spread > 0) {
                c.set_position(cx + (c._pos.endsWith('l') ? -spread : spread), cy + (c._pos.startsWith('t') ? -spread : spread));
                c.opacity = 0;
            }
            c.ease({x: cx, y: cy, opacity: c._alpha, duration, mode: EASE});
        }
    }

    pulse(low, period) {
        for (const c of this.corners) {
            c.remove_all_transitions();
            c.opacity = c._alpha;
            c.ease({opacity: low, duration: period, mode: Clutter.AnimationMode.EASE_IN_OUT_SINE,
                repeatCount: -1, autoReverse: true});
        }
    }

    steady() {
        for (const c of this.corners) { c.remove_all_transitions(); c.opacity = c._alpha; }
    }

    hide(duration = 160) {
        this.rect = null;
        for (const c of this.corners) { c.remove_all_transitions(); c.ease({opacity: 0, duration, mode: EASE}); }
    }
}

// Status pill at the top: an eye whose pupil shows what Argus is doing, the current step text,
// and a small step counter.
//   think  → pupil glances around        listen → pupil swells like a level meter
//   act    → pupil looks toward target   ask    → amber border, steady pupil
//   finish → eye turns into ✓ / ✕ / ⏸
class Pill {
    constructor(parent, extPath) {
        this.box = new St.BoxLayout({reactive: false, opacity: 0});
        this.box.set_style(pillStyle('rgba(46,196,182,0.55)'));
        parent.add_child(this.box);

        this.eye = new St.Widget({width: 24, height: 24, y_align: Clutter.ActorAlign.CENTER});
        this.eye.set_pivot_point(0.5, 0.5);
        const outline = Gio.File.new_for_path(`${extPath}/argus-eye-outline.svg`);
        this.eye.add_child(new St.Icon({gicon: new Gio.FileIcon({file: outline}), icon_size: 24}));
        this.pupil = new St.Widget({width: 9, height: 9, x: 7.5, y: 7.5});
        this.pupil.set_style(`background-color: ${ACCENT}; border-radius: 999px;`);
        this.pupil.set_pivot_point(0.5, 0.5);
        this.eye.add_child(this.pupil);
        this.box.add_child(this.eye);

        this.mark = new St.Label({text: '', visible: false, y_align: Clutter.ActorAlign.CENTER});
        this.mark.set_pivot_point(0.5, 0.5);
        this.box.add_child(this.mark);

        this.label = new St.Label({text: '', y_align: Clutter.ActorAlign.CENTER});
        this.label.set_style('font-weight: 500;');
        this.box.add_child(this.label);

        this.step = new St.Label({text: '', visible: false, y_align: Clutter.ActorAlign.CENTER});
        this.step.set_style('font-size: 12px; color: rgba(237,242,242,0.5);');
        this.box.add_child(this.step);

        this.shown = false;
        this.mode = '';
        this._glanceId = 0;
        this._blinkId = 0;
    }

    destroy() {
        this._stopGlance();
        this._stopBlink();
    }

    _monitor() {
        return Main.layoutManager.primaryMonitor ?? {x: 0, y: 0, width: global.stage.width, height: global.stage.height};
    }

    // Measure the natural width for the new content and ease size + position to it.
    _resize(instant) {
        const oldW = this.box.width;
        this.box.set_width(-1);
        const [, natW] = this.box.get_preferred_width(-1);
        const mon = this._monitor();
        const x = mon.x + Math.floor((mon.width - natW) / 2);
        if (instant) {
            this.box.set_width(natW);
            this.box.x = x;
        } else {
            this.box.set_width(oldW);
            this.box.ease({width: natW, x, duration: 220, mode: EASE});
        }
    }

    _setText(text, style) {
        if (this.label.text === text) { this.box.set_style(style); this._resize(false); return; }
        this.label.remove_all_transitions();
        this.label.ease({opacity: 0, translation_y: -6, duration: 90, mode: Clutter.AnimationMode.EASE_IN_QUAD,
            onComplete: () => {
                this.label.text = text;
                this.box.set_style(style);
                this.label.translation_y = 6;
                this._resize(false);
                this.label.ease({opacity: 255, translation_y: 0, duration: 160, mode: EASE});
            }});
    }

    show(text, {mode = 'act', step = null, symbol = null, border = null} = {}) {
        if (step !== null) { this.step.text = `step ${step}`; this.step.visible = true; }
        const style = pillStyle(border ?? (mode === 'ask' ? ASK : 'rgba(46,196,182,0.55)'));
        this._setSymbol(symbol);
        this._setMode(mode);
        if (!this.shown) {
            this.label.remove_all_transitions();
            this.label.opacity = 255;
            this.label.translation_y = 0;
            this.label.text = text;
            this.box.set_style(style);
            this._resize(true);
            const y = this._monitor().y + 38;
            this.box.remove_all_transitions();
            this.box.y = y - 28;
            this.box.opacity = 0;
            this.box.ease({y, opacity: 255, duration: 280, mode: Clutter.AnimationMode.EASE_OUT_BACK});
            this.shown = true;
            this._startBlink();
        } else {
            this._setText(text, style);
        }
    }

    hide() {
        if (!this.shown) return;
        this.shown = false;
        this._stopGlance();
        this._stopBlink();
        this.box.remove_all_transitions();
        this.box.ease({y: this.box.y - 22, opacity: 0, duration: 220, mode: EASE,
            onComplete: () => {
                if (this.shown) return;
                this.step.visible = false;
                this.step.text = '';
                this.mode = '';
            }});
    }

    // ---------- eye states ----------
    _setSymbol(symbol) {
        if (!symbol) {
            this.mark.visible = false;
            this.eye.visible = true;
            return;
        }
        const color = {'✓': ACCENT, '✕': FAIL, '⏸': ASK}[symbol] ?? ACCENT;
        this.mark.set_style(`font-size: 17px; font-weight: 800; color: ${color};`);
        this.mark.text = symbol;
        this.eye.visible = false;
        this.mark.visible = true;
        this.mark.scale_x = this.mark.scale_y = 0.3;
        this.mark.ease({scale_x: 1, scale_y: 1, duration: 260, mode: Clutter.AnimationMode.EASE_OUT_BACK});
    }

    _setMode(mode) {
        if (mode === this.mode) return;
        this.mode = mode;
        this._stopGlance();
        this.pupil.remove_all_transitions();
        this.pupil.ease({translation_x: 0, translation_y: 0, scale_x: 1, scale_y: 1, duration: 150, mode: EASE});
        if (mode === 'think') this._startGlance();
        if (mode === 'listen') {
            this.pupil.ease({scale_x: 1.45, scale_y: 1.45, duration: 420, delay: 150,
                mode: Clutter.AnimationMode.EASE_IN_OUT_SINE, repeatCount: -1, autoReverse: true});
        }
    }

    // Pupil glances to a few spots in turn, like someone reading.
    _startGlance() {
        const spots = [[-4, -1], [4, -1], [-3, 2], [3, 1], [0, 0]];
        let i = 0;
        const move = () => {
            const [dx, dy] = spots[i++ % spots.length];
            this.pupil.ease({translation_x: dx, translation_y: dy, duration: 170, mode: Clutter.AnimationMode.EASE_OUT_QUAD});
        };
        move();
        this._glanceId = GLib.timeout_add(GLib.PRIORITY_DEFAULT, 520, () => { move(); return GLib.SOURCE_CONTINUE; });
    }

    _stopGlance() {
        if (this._glanceId) GLib.source_remove(this._glanceId);
        this._glanceId = 0;
    }

    // Look toward a point on screen (the element about to be used).
    lookAt(px, py) {
        if (!this.shown || this.mode === 'think') return;
        const [ex, ey] = this.eye.get_transformed_position();
        const dx = px - (ex + 12), dy = py - (ey + 12);
        const len = Math.hypot(dx, dy) || 1;
        this.pupil.remove_all_transitions();
        this.pupil.ease({translation_x: 4 * dx / len, translation_y: 2.5 * dy / len, duration: 180, mode: EASE});
    }

    _startBlink() {
        if (this._blinkId) return;
        this._blinkId = GLib.timeout_add(GLib.PRIORITY_DEFAULT, 3400, () => {
            if (this.mode !== 'listen' && this.eye.visible) {
                this.eye.ease({scale_y: 0.1, duration: 80, mode: Clutter.AnimationMode.EASE_IN_QUAD,
                    onComplete: () => this.eye.ease({scale_y: 1, duration: 120, mode: Clutter.AnimationMode.EASE_OUT_QUAD})});
            }
            return GLib.SOURCE_CONTINUE;
        });
    }

    _stopBlink() {
        if (this._blinkId) GLib.source_remove(this._blinkId);
        this._blinkId = 0;
        this.eye.scale_y = 1;
    }
}

// Command bar (Super+Alt+Space or the Argus app icon): type a task, Enter runs it.
class CommandBar {
    constructor(parent, extPath) {
        this._history = [];
        this._pos = -1;
        this._grab = null;

        this.backdrop = new St.Widget({reactive: true, visible: false, opacity: 0});
        this.backdrop.set_style('background-color: rgba(0,0,0,0.18);');
        this.backdrop.connect('button-press-event', () => { this.close(); return Clutter.EVENT_STOP; });
        parent.add_child(this.backdrop);

        this.card = new St.BoxLayout({vertical: true, reactive: true, visible: false, opacity: 0, width: 620});
        this.card.set_style(`background-color: rgba(15,20,22,0.97); border: 1px solid rgba(46,196,182,0.55);
            border-radius: 18px; padding: 14px 16px 10px 16px; spacing: 8px;`);
        parent.add_child(this.card);

        const row = new St.BoxLayout({style: 'spacing: 12px;'});
        const eyeFile = Gio.File.new_for_path(`${extPath}/argus-eye.svg`);
        row.add_child(new St.Icon({gicon: new Gio.FileIcon({file: eyeFile}), icon_size: 26, y_align: Clutter.ActorAlign.CENTER}));
        this.entry = new St.Entry({hint_text: 'Tell Argus what to do…', can_focus: true, x_expand: true,
            y_align: Clutter.ActorAlign.CENTER});
        this.entry.set_style(`font-size: 17px; color: #EDF2F2; background-color: transparent; border: none;
            box-shadow: none; padding: 6px 2px; caret-color: ${ACCENT};`);
        row.add_child(this.entry);
        this.mic = new St.Button({can_focus: true, y_align: Clutter.ActorAlign.CENTER,
            child: new St.Icon({icon_name: 'audio-input-microphone-symbolic', icon_size: 18})});
        this.mic.set_style(`color: ${ACCENT}; border: 1px solid rgba(46,196,182,0.55); border-radius: 999px; padding: 7px;`);
        this.mic.connect('clicked', () => this._talk());
        row.add_child(this.mic);
        this.card.add_child(row);

        const hint = new St.Label({text: 'Enter to run  ·  Esc to close  ·  ↑ earlier commands  ·  Super+Alt+A to talk'});
        hint.set_style('font-size: 11px; color: rgba(237,242,242,0.45); padding-left: 38px;');
        this.card.add_child(hint);

        this.entry.clutter_text.connect('activate', () => this._submit());
        this.entry.clutter_text.connect('key-press-event', (_a, ev) => {
            const k = ev.get_key_symbol();
            if (k === Clutter.KEY_Escape) { this.close(); return Clutter.EVENT_STOP; }
            if (k === Clutter.KEY_Up || k === Clutter.KEY_Down) { this._recall(k === Clutter.KEY_Up ? 1 : -1); return Clutter.EVENT_STOP; }
            return Clutter.EVENT_PROPAGATE;
        });
    }

    get isOpen() { return this._grab !== null; }

    open() {
        if (this.isOpen) return;
        if (Main.overview.visible) Main.overview.hide();
        const mon = Main.layoutManager.primaryMonitor ?? {x: 0, y: 0, width: global.stage.width, height: global.stage.height};
        this.backdrop.set_position(0, 0);
        this.backdrop.set_size(global.stage.width, global.stage.height);
        this.card.set_position(mon.x + Math.floor((mon.width - 620) / 2), mon.y + Math.floor(mon.height * 0.22));
        this.entry.text = '';
        this._pos = -1;
        for (const a of [this.backdrop, this.card]) {
            a.remove_all_transitions();
            a.visible = true;
        }
        this.card.translation_y = -10;
        this.backdrop.ease({opacity: 255, duration: 140, mode: EASE});
        this.card.ease({opacity: 255, translation_y: 0, duration: 180, mode: EASE});
        this._grab = Main.pushModal(this.backdrop.get_parent(), {actionMode: Shell.ActionMode.POPUP});
        this.entry.grab_key_focus();
    }

    close() {
        if (!this.isOpen) return;
        Main.popModal(this._grab);
        this._grab = null;
        this.backdrop.ease({opacity: 0, duration: 120, mode: EASE, onComplete: () => { this.backdrop.visible = false; }});
        this.card.ease({opacity: 0, translation_y: -6, duration: 120, mode: EASE, onComplete: () => { this.card.visible = false; }});
    }

    destroy() { this.close(); }

    _recall(dir) {
        if (!this._history.length) return;
        this._pos = Math.max(-1, Math.min(this._history.length - 1, this._pos + dir));
        this.entry.text = this._pos < 0 ? '' : this._history[this._pos];
        this.entry.clutter_text.set_cursor_position(-1);
    }

    _submit() {
        const text = this.entry.text.trim();
        if (!text) return;
        this._history = [text, ...this._history.filter(h => h !== text)].slice(0, 30);
        this.close();
        runArgus(['task', text]);
    }

    _talk() {
        this.close();
        runArgus(['ptt']);
    }
}

function runArgus(args) {
    const local = GLib.build_filenamev([GLib.get_home_dir(), '.local', 'bin', 'argus']);
    const exe = GLib.file_test(local, GLib.FileTest.IS_EXECUTABLE) ? local : GLib.find_program_in_path('argus');
    if (!exe) {
        Main.notify('Argus', 'The argus program was not found (run install.sh).');
        return;
    }
    try {
        Gio.Subprocess.new([exe, ...args], Gio.SubprocessFlags.STDOUT_SILENCE | Gio.SubprocessFlags.STDERR_SILENCE);
    } catch (e) {
        Main.notify('Argus', `Could not start argus: ${e.message}`);
    }
}

// What the agent's status strings mean for the pill.
function parseStatus(text) {
    let m;
    if ((m = text.match(/^Looking…\s*\(step (\d+)\)/))) return {text: 'Thinking', mode: 'think', step: m[1]};
    if ((m = text.match(/^🎙\s*(.*)$/u))) return {text: m[1], mode: 'listen'};
    if (/^…\s*transcribing/i.test(text)) return {text: 'Transcribing', mode: 'think'};
    if ((m = text.match(/^Waiting for your OK:\s*(.*)$/u))) return {text: `Needs your OK · ${m[1]}`, mode: 'ask'};
    if ((m = text.match(/^([✓✕⏸])\s*(.*)$/u))) return {text: m[2], mode: 'done', symbol: m[1]};
    return {text, mode: 'act'};
}

export class Overlay {
    constructor(extPath) {
        this._root = new St.Widget({reactive: false, x: 0, y: 0});
        Main.uiGroup.add_child(this._root);

        this._target = new Brackets(this._root, {thickness: 3});

        this._chip = new St.Label({reactive: false, opacity: 0});
        this._chip.set_style(`background-color: ${ACCENT}; color: ${INK}; font-size: 12px; font-weight: 700;
            padding: 2px 8px; border-radius: 4px;`);
        this._root.add_child(this._chip);

        this._cursor = new St.Widget({reactive: false, width: 16, height: 16, opacity: 0});
        this._cursor.set_style(`background-color: ${ACCENT}; border: 2px solid #FFFFFF; border-radius: 999px;`);
        this._cursor.set_pivot_point(0.5, 0.5);
        this._root.add_child(this._cursor);
        this._cursorPos = null;

        this._pill = new Pill(this._root, extPath);
        this._finishId = 0;

        // The command bar sits in its own layer above the overlay.
        this._barLayer = new St.Widget({reactive: false, x: 0, y: 0});
        Main.uiGroup.add_child(this._barLayer);
        this._bar = new CommandBar(this._barLayer, extPath);
    }

    openLauncher() {
        Main.uiGroup.set_child_above_sibling(this._barLayer, null);
        if (this._bar.isOpen) this._bar.close();
        else this._bar.open();
    }

    destroy() {
        if (this._finishId) GLib.source_remove(this._finishId);
        this._finishId = 0;
        this._pill.destroy();
        this._bar.destroy();
        this._barLayer.destroy();
        this._root.destroy();
        this._root = null;
    }

    _raise() { Main.uiGroup.set_child_above_sibling(this._root, null); }

    _monitor() {
        return Main.layoutManager.primaryMonitor ?? {x: 0, y: 0, width: global.stage.width, height: global.stage.height};
    }

    setVisible(v) { this._root.opacity = v ? 255 : 0; }

    // ---------- status pill ----------
    status(text) {
        if (this._finishId) { GLib.source_remove(this._finishId); this._finishId = 0; }
        this._raise();
        const s = parseStatus(text);
        this._pill.show(s.text, s);
    }

    hideStatus() {
        this._pill.hide();
        this.clear();
    }

    finish(ok, text) {
        const s = parseStatus(text);
        const symbol = s.symbol ?? (ok ? '✓' : '✕');
        const border = {'✓': ACCENT, '✕': FAIL, '⏸': ASK}[symbol];
        if (this._finishId) { GLib.source_remove(this._finishId); this._finishId = 0; }
        this._raise();
        this._pill.show(s.text, {mode: 'done', symbol, border});
        if (ok && this._target.rect) {
            const [x, y, w, h] = this._target.rect;
            this._target.show(x - 6, y - 6, w + 12, h + 12, {duration: 220});
        }
        this._finishId = GLib.timeout_add(GLib.PRIORITY_DEFAULT, 2800, () => {
            this._finishId = 0;
            if (this._root) this.hideStatus();
            return GLib.SOURCE_REMOVE;
        });
    }

    // Reading a window: only the pill shows it now (no window brackets, no scan line).
    look(_x, _y, _w, _h) {
        this._raise();
        this._target.hide();
        this._hideChip();
    }

    // ---------- acting on an element ----------
    target(x, y, w, h, label) {
        this._raise();
        this._target.show(x, y, w, h, {spread: 26, duration: 230});
        this._pill.lookAt(x + w / 2, y + h / 2);
        if (label) {
            this._chip.text = label.length > 40 ? `${label.slice(0, 39)}…` : label;
            const [, cw] = this._chip.get_preferred_width(-1);
            const [, ch] = this._chip.get_preferred_height(-1);
            const mon = this._monitor();
            const cy = y - ch - 8 >= mon.y ? y - ch - 8 : y + h + 8;
            const cx = Math.min(Math.max(x, mon.x), mon.x + mon.width - cw);
            this._chip.remove_all_transitions();
            this._chip.set_position(cx, cy + 6);
            this._chip.opacity = 0;
            this._chip.ease({y: cy, opacity: 255, duration: 200, delay: 90, mode: EASE});
        } else {
            this._hideChip();
        }
    }

    _hideChip() {
        this._chip.remove_all_transitions();
        this._chip.ease({opacity: 0, duration: 120, mode: EASE});
    }

    glide(x, y, ms) {
        this._raise();
        const r = 8;
        this._cursor.remove_all_transitions();
        if (!this._cursorPos) {
            const [px, py] = global.get_pointer();
            this._cursor.set_position(px - r, py - r);
        }
        this._cursor.opacity = 255;
        this._cursor.ease({x: x - r, y: y - r, duration: Math.max(60, Math.min(ms, 1200)),
            mode: Clutter.AnimationMode.EASE_IN_OUT_CUBIC});
        this._cursorPos = [x, y];
    }

    ripple(x, y) {
        this._raise();
        const size = 64;
        const ring = new St.Widget({reactive: false, width: size, height: size, x: x - size / 2, y: y - size / 2,
            opacity: 255, scale_x: 0.15, scale_y: 0.15});
        ring.set_style(`border: 3px solid ${ACCENT}; border-radius: 999px;`);
        ring.set_pivot_point(0.5, 0.5);
        this._root.add_child(ring);
        ring.ease({scale_x: 1, scale_y: 1, opacity: 0, duration: 480, mode: Clutter.AnimationMode.EASE_OUT_QUAD,
            onComplete: () => ring.destroy()});
        this._cursor.ease({scale_x: 0.7, scale_y: 0.7, duration: 70, mode: EASE,
            onComplete: () => this._cursor?.ease({scale_x: 1, scale_y: 1, duration: 140, mode: Clutter.AnimationMode.EASE_OUT_BACK})});
    }

    typing(on) {
        if (!this._target.rect) return;
        if (on) this._target.pulse(110, 420);
        else this._target.steady();
    }

    clear() {
        this._target.hide();
        this._hideChip();
        this._cursor.remove_all_transitions();
        this._cursor.ease({opacity: 0, duration: 200, mode: EASE});
        this._cursorPos = null;
    }
}
