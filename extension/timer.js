// Focus timer (Pomodoro): a focus session, then a break, shown on the top bar.
//
// The state lives in GSettings (phase + end time), so it keeps running across a
// GNOME Shell reload or a log out/in. Wall-clock based: suspending the laptop
// for ten minutes counts as ten minutes.

import GLib from 'gi://GLib';
import * as Main from 'resource:///org/gnome/shell/ui/main.js';

const nowSecs = () => Math.floor(GLib.get_real_time() / 1e6);

export class FocusTimer {
    /** @param {Gio.Settings} settings  @param {() => void} onChange called every second while running */
    constructor(settings, onChange) {
        this._settings = settings;
        this._onChange = onChange;
        this._settings.connectObject('changed::timer-phase', () => this._sync(), this);
        this._sync();
    }

    get phase() {
        return this._settings.get_string('timer-phase');
    }

    get running() {
        return this.phase !== 'off';
    }

    /** Seconds left in the current phase (0 when off). */
    get remaining() {
        return this.running ? Math.max(0, this._settings.get_int64('timer-end') - nowSecs()) : 0;
    }

    /** How full the bar should be, 0..1: fills up during focus, drains during the break. */
    get fill() {
        if (!this.running)
            return 0;
        const total = 60 * this._settings.get_int(this.phase === 'focus' ? 'focus-minutes' : 'break-minutes');
        const done = Math.min(1, Math.max(0, 1 - this.remaining / total));
        return this.phase === 'focus' ? done : 1 - done;
    }

    /** Short text for the menu, e.g. "Focus · 12 min left". */
    describe() {
        if (!this.running)
            return 'Focus timer';
        const mins = Math.ceil(this.remaining / 60);
        return `${this.phase === 'focus' ? 'Focus' : 'Break'} · ${mins} min left`;
    }

    start() {
        this._begin('focus');
    }

    stop() {
        this._settings.set_string('timer-phase', 'off');
    }

    _begin(phase) {
        const minutes = this._settings.get_int(phase === 'focus' ? 'focus-minutes' : 'break-minutes');
        this._settings.set_int64('timer-end', nowSecs() + 60 * minutes);
        this._settings.set_string('timer-phase', phase);
    }

    _sync() {
        if (this.running && !this._tickId) {
            this._tickId = GLib.timeout_add_seconds(GLib.PRIORITY_DEFAULT, 1, () => this._tick());
        } else if (!this.running && this._tickId) {
            GLib.source_remove(this._tickId);
            this._tickId = 0;
        }
        this._onChange();
    }

    _tick() {
        if (this.remaining <= 0) {
            if (this.phase === 'focus') {
                const mins = this._settings.get_int('break-minutes');
                Main.notify('Focus session done', `Nice work. Take a ${mins}-minute break.`);
                this._begin('break');
            } else {
                Main.notify('Break over', 'Ready for another focus session? Start it from the Aura Bar menu.');
                this.stop();
            }
        }
        this._onChange();
        return this.running ? GLib.SOURCE_CONTINUE : (this._tickId = 0, GLib.SOURCE_REMOVE);
    }

    destroy() {
        this._settings.disconnectObject(this);
        if (this._tickId)
            GLib.source_remove(this._tickId);
        this._tickId = 0;
    }
}
