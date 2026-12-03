// Aura Bar: paints a music-reactive glow *behind* the top bar.
//
// All the music analysis happens in a separate program (aura-helper), so the
// desktop never stutters. This file only:
//   1. starts aura-helper and reads one JSON colour frame per line from it
//   2. smooths between frames and hands the colours to a small GPU shader
//   3. stays out of everyone's way: it never touches the panel's left/centre/right
//      boxes (lyrics, RunCat...), and sits underneath the panel, not inside it.
//   4. adds a small top-bar menu so you can control it (saved in GSettings).
//   5. runs an optional focus timer that fills the bar as a session goes by.

import GObject from 'gi://GObject';
import GLib from 'gi://GLib';
import Gio from 'gi://Gio';
import Clutter from 'gi://Clutter';
import St from 'gi://St';
import Shell from 'gi://Shell';

import * as Main from 'resource:///org/gnome/shell/ui/main.js';
import * as PanelMenu from 'resource:///org/gnome/shell/ui/panelMenu.js';
import * as PopupMenu from 'resource:///org/gnome/shell/ui/popupMenu.js';
import {Slider} from 'resource:///org/gnome/shell/ui/slider.js';
import {Extension} from 'resource:///org/gnome/shell/extensions/extension.js';

import {FocusTimer} from './timer.js';

// AURA_HELPER lets a test session swap in a fake helper that sends synthetic music.
const HELPER = GLib.getenv('AURA_HELPER') ?? GLib.build_filenamev([GLib.get_home_dir(), '.local', 'bin', 'aura-helper']);
const PANEL_CLASS = 'aura-bar-panel';
const STOPS = 5;
const BANDS = 8;
const SMOOTH_SECS = 0.05; // extra glide between the helper's 30 fps frames (colours)
const SMOOTH_BANDS_SECS = 0.02; // equaliser needs to stay snappy
const RESTART_SECS = 5;
const NO_RIPPLE = 9;
// The spill below the bar never gets more opaque than this, and its opacity does
// not pulse with the beat (only its colour does), so whatever is underneath
// (window titles, the desktop) never flashes.
const SPILL_ALPHA = 0.55;
// Bass bloom: on a big kick the glow below the bar stretches down and brightens,
// deepest in the middle (where the bass sits), then eases back. Opacity does move
// here, so it is rate-limited instead: at least BLOOM_GAP_SECS apart means at most
// ~2 blooms per second, below WCAG's 3-flashes-per-second limit however strong.
const BLOOM_STRETCH = 2.0;      // how much further down it reaches at full bloom (x glow height)
const BLOOM_ALPHA = 0.8;        // opacity at full bloom (glow is SPILL_ALPHA)
const BLOOM_ONLY_PX = 24;       // reach used when "Glow below bar" is off
const BLOOM_GAP_SECS = 0.45;
const BLOOM_KICK = 0.6;         // bass level (0..1) that counts as a big kick
const BLOOM_ATTACK_SECS = 0.04;
const BLOOM_RELEASE_SECS = 0.3;
// Chorus lift (computed by the helper, changes over seconds): the glow below the
// bar reaches this much further and gets a little more opaque at full lift.
const LIFT_REACH = 0.5;
const LIFT_ALPHA = 0.12;
// Lyric shimmer: when the spotify-lyrics extension shows a new line, a soft comet
// of light sweeps along the bar, left to right like reading. It's a base/peak mix
// like everything else in the bar, so it can't flash.
const LYRICS_ROLE = 'music-lyrics-indicator';
const LYRICS_CLASS = 'MusicLyricsIndicator';
const SHIMMER_SECS = 1.4;
const SHIMMER_GAP_SECS = 0.8;   // ignore line changes closer together than this
const LYRICS_SEARCH_SECS = 3;   // how often to look for the lyrics extension
// Song-change sweep: the new track's colours wipe in from the left, led by a soft
// bright edge. Each pixel changes colour once, so it is not a flash.
const SWEEP_SECS = 1.2;
const THEMES = [
    ['album', 'Album art'], ['wallpaper', 'Wallpaper'], ['aurora', 'Aurora'],
    ['sunset', 'Sunset'], ['ocean', 'Ocean'], ['mono', 'Mono'],
];
// Focus timer colours (sRGB), at the same lightness cap as the music colours so
// white bar text stays readable: calm teal-blue for focus, soft amber for breaks.
const FOCUS_A = 'vec3(0.124, 0.441, 0.441)', FOCUS_B = 'vec3(0.223, 0.373, 0.562)';
const BREAK_A = 'vec3(0.529, 0.379, 0.147)', BREAK_B = 'vec3(0.516, 0.342, 0.244)';
const TIMER_ALPHA = 0.92;
const TIMER_FADE_OP = 0.5; // music this strong fully replaces the timer's own bar
const MODES = [['study', 'Study', 'calm, slow'], ['flow', 'Flow', 'balanced'], ['vibe', 'Vibe', 'lively']];

const DECLARATIONS = `
uniform vec3 uB0; uniform vec3 uB1; uniform vec3 uB2; uniform vec3 uB3; uniform vec3 uB4;
uniform vec3 uP0; uniform vec3 uP1; uniform vec3 uP2; uniform vec3 uP3; uniform vec3 uP4;
uniform float uOpacity;
uniform float uPulse;
uniform vec4 uBandsLow;   // bands 0-3 (bass first)
uniform vec4 uBandsHigh;  // bands 4-7
uniform vec2 uRipple;     // ages (s) of the two latest beat ripples
uniform float uRippleAmp;
uniform float uReact;      // user's reactivity setting (1 = mode default)
uniform float uBright;     // user's brightness setting (1 = brightest safe)
uniform float uPanelFrac;  // share of this layer's height that is the bar itself
uniform float uSpill;      // opacity of the glow below the bar (0 = off)
uniform float uSpillFrac;  // share of this layer's height the resting glow uses
uniform float uBloom;      // bass bloom, 0..1
uniform float uLift;       // chorus lift, 0..1 (slow)
uniform float uShimmer;    // age (s) of the latest lyric shimmer (9 = none)
uniform vec3 uOB0; uniform vec3 uOB1; uniform vec3 uOB2; uniform vec3 uOB3; uniform vec3 uOB4;
uniform vec3 uOP0; uniform vec3 uOP1; uniform vec3 uOP2; uniform vec3 uOP3; uniform vec3 uOP4;
uniform float uSweep;      // age (s) of the song-change sweep (9 = none)
uniform float uTimer;      // focus timer fill 0..1, or -1 when the timer is off
uniform float uTimerBreak; // 1 during a break
uniform float uTimerW;     // 0..1: how much the timer's own bar replaces the music bar

// 5-stop gradient, t in 0..4.
vec3 grad5(vec3 a, vec3 b, vec3 c, vec3 d, vec3 e, float t) {
    if (t < 1.0) return mix(a, b, t);
    if (t < 2.0) return mix(b, c, t - 1.0);
    if (t < 3.0) return mix(c, d, t - 2.0);
    return mix(d, e, t - 3.0);
}

float hat(float pos, float j) { return max(0.0, 1.0 - abs(pos - j)); }
float ring(float d, float age) { return exp(-pow((d - age * 1.8) / 0.10, 2.0)) * exp(-age / 0.45); }
`;

// Same maths as Frame::sample() / Frame::reaction() in the helper, which the
// safety tests check. Every pixel is a mix of base and peak, so it stays safe
// however strong the reaction is (the mix is clamped to 0..1).
const FRAGMENT = `
float x = clamp(cogl_tex_coord_in[0].s, 0.0, 1.0);
float y = clamp(cogl_tex_coord_in[0].t, 0.0, 1.0);
float t = x * 4.0;
vec3 base = grad5(uB0, uB1, uB2, uB3, uB4, t);
vec3 peak = grad5(uP0, uP1, uP2, uP3, uP4, t);

// Song-change sweep: left of the moving edge shows the new song, right the old one.
float sw = uSweep / ${SWEEP_SECS.toFixed(2)};
float wx = -0.1 + 1.2 * sw;
float isNew = sw >= 1.0 ? 1.0 : 1.0 - smoothstep(wx - 0.05, wx + 0.05, x);
base = mix(grad5(uOB0, uOB1, uOB2, uOB3, uOB4, t), base, isNew);
peak = mix(grad5(uOP0, uOP1, uOP2, uOP3, uOP4, t), peak, isNew);
float edge = sw < 1.0 ? exp(-pow((x - wx) / 0.04, 2.0)) : 0.0;

// Mirrored equaliser: bass in the centre, treble at the edges.
float d = abs(x - 0.5) * 2.0;
float pos = d * 7.0;
float eq = uBandsLow.x * hat(pos, 0.0) + uBandsLow.y * hat(pos, 1.0) + uBandsLow.z * hat(pos, 2.0) + uBandsLow.w * hat(pos, 3.0)
         + uBandsHigh.x * hat(pos, 4.0) + uBandsHigh.y * hat(pos, 5.0) + uBandsHigh.z * hat(pos, 6.0) + uBandsHigh.w * hat(pos, 7.0);
float breath = uPulse * exp(-pow((x - 0.5) / 0.35, 2.0));
float ripples = uRippleAmp * (ring(d, uRipple.x) + ring(d, uRipple.y));
// Lyric shimmer: a comet whose bright head leads and whose tail trails behind.
float sx = -0.1 + 1.2 * (uShimmer / ${SHIMMER_SECS.toFixed(2)});
float width = x < sx ? 0.16 : 0.035;
float shimmer = exp(-pow((x - sx) / width, 2.0)) * (1.0 - smoothstep(0.6, 1.0, uShimmer / ${SHIMMER_SECS.toFixed(2)}));
float react = clamp((eq + breath + ripples) * uReact + 0.75 * shimmer + 0.8 * edge, 0.0, 1.0);

vec3 colour = mix(base, peak, react);
vec4 music;
if (y <= uPanelFrac) {
    // The bar itself, with a thin equaliser hairline along its bottom edge.
    float py = y / max(uPanelFrac, 1e-4);
    colour = mix(colour, peak, smoothstep(0.80, 1.0, py) * clamp(0.25 + react, 0.0, 1.0));
    if (uTimer >= 0.0) {
        // Focus timer progress as a line along the bottom edge: lit up to the fill.
        float line = smoothstep(0.84, 0.92, py);
        colour = mix(colour, x <= uTimer ? peak : base * 0.55, line);
    }
    float a = uOpacity;
    music = vec4(colour * uBright * a, a);
} else {
    // Soft glow spilling below the bar. At rest only its colour moves; a bass
    // bloom stretches it further down (most in the middle) and brightens it.
    float b = uBloom * (0.35 + 0.65 * exp(-pow((x - 0.5) / 0.3, 2.0)));
    float s = (y - uPanelFrac) / max(uSpillFrac * (1.0 + ${LIFT_REACH.toFixed(2)} * uLift) * (1.0 + ${BLOOM_STRETCH.toFixed(2)} * b), 1e-4);
    float fade = max(1.0 - s, 0.0);
    float rest = uSpill > 0.0 ? uSpill + ${LIFT_ALPHA.toFixed(2)} * uLift : 0.0;
    float a = uOpacity * mix(rest, ${BLOOM_ALPHA.toFixed(2)}, b) * fade * fade;
    music = vec4(mix(colour, peak, 0.35 + 0.45 * b) * uBright * a, a);
}

// Focus timer with no music: the bar itself fills with calm colour.
vec4 timerBar = vec4(0.0);
if (uTimerW > 0.0 && y <= uPanelFrac) {
    vec3 tc = uTimerBreak > 0.5 ? mix(${BREAK_A}, ${BREAK_B}, x) : mix(${FOCUS_A}, ${FOCUS_B}, x);
    float filled = 1.0 - smoothstep(uTimer - 0.003, uTimer + 0.003, x);
    timerBar = vec4(mix(tc * 0.3, tc, filled) * uBright * ${TIMER_ALPHA}, ${TIMER_ALPHA});
}
cogl_color_out = mix(music, timerBar, uTimerW);
`;

const AuraEffect = GObject.registerClass(
class AuraEffect extends Shell.GLSLEffect {
    _init(params) {
        super._init(params);
        this._base = [...Array(STOPS).keys()].map(i => this.get_uniform_location(`uB${i}`));
        this._peak = [...Array(STOPS).keys()].map(i => this.get_uniform_location(`uP${i}`));
        this._oldBase = [...Array(STOPS).keys()].map(i => this.get_uniform_location(`uOB${i}`));
        this._oldPeak = [...Array(STOPS).keys()].map(i => this.get_uniform_location(`uOP${i}`));
        this._loc = {};
        for (const name of ['uOpacity', 'uPulse', 'uBandsLow', 'uBandsHigh', 'uRipple', 'uRippleAmp', 'uReact', 'uBright', 'uPanelFrac', 'uSpill', 'uSpillFrac', 'uBloom', 'uLift', 'uShimmer', 'uSweep', 'uTimer', 'uTimerBreak', 'uTimerW'])
            this._loc[name] = this.get_uniform_location(name);
    }

    vfunc_build_pipeline() {
        this.add_glsl_snippet(Shell.SnippetHook.FRAGMENT, DECLARATIONS, FRAGMENT, true);
    }

    show(state, look, timer) {
        for (let i = 0; i < STOPS; i++) {
            this.set_uniform_float(this._base[i], 3, state.base[i]);
            this.set_uniform_float(this._peak[i], 3, state.peak[i]);
            this.set_uniform_float(this._oldBase[i], 3, state.oldBase[i]);
            this.set_uniform_float(this._oldPeak[i], 3, state.oldPeak[i]);
        }
        const l = this._loc;
        this.set_uniform_float(l.uOpacity, 1, [state.op]);
        this.set_uniform_float(l.uPulse, 1, [state.p]);
        this.set_uniform_float(l.uBandsLow, 4, state.bands.slice(0, 4));
        this.set_uniform_float(l.uBandsHigh, 4, state.bands.slice(4, 8));
        this.set_uniform_float(l.uRipple, 2, state.rip);
        this.set_uniform_float(l.uRippleAmp, 1, [look.ripples ? state.ra : 0]);
        this.set_uniform_float(l.uReact, 1, [look.reactivity]);
        this.set_uniform_float(l.uBright, 1, [look.brightness]);
        this.set_uniform_float(l.uPanelFrac, 1, [look.panelFrac]);
        this.set_uniform_float(l.uSpill, 1, [look.spill]);
        this.set_uniform_float(l.uSpillFrac, 1, [look.spillFrac]);
        this.set_uniform_float(l.uBloom, 1, [look.bloomOn ? state.bloom : 0]);
        this.set_uniform_float(l.uLift, 1, [state.lift]);
        this.set_uniform_float(l.uShimmer, 1, [state.shimmer]);
        this.set_uniform_float(l.uSweep, 1, [state.sweep]);
        this.set_uniform_float(l.uTimer, 1, [timer.running ? timer.fill : -1]);
        this.set_uniform_float(l.uTimerBreak, 1, [timer.phase === 'break' ? 1 : 0]);
        this.set_uniform_float(l.uTimerW, 1, [timer.running ? Math.min(1, Math.max(0, 1 - state.op / TIMER_FADE_OP)) : 0]);
        this.queue_repaint();
    }
});

// A menu row with a label, a slider and the current value, e.g. "Brightness ──●── 80%".
const SliderItem = GObject.registerClass(
class SliderItem extends PopupMenu.PopupBaseMenuItem {
    _init(label, {min, max, step = 0, format, onChange}) {
        super._init({activate: false});
        this._step = step;
        this._min = min;
        this._max = max;
        this._format = format;
        this.add_child(new St.Label({text: label, style_class: 'aura-bar-slider-label', y_align: Clutter.ActorAlign.CENTER}));
        this.slider = new Slider(0);
        this.slider.x_expand = true;
        // Without a width of its own the slider shrinks to just its handle.
        this.slider.add_style_class_name('aura-bar-slider');
        this.add_child(this.slider);
        this._value = new St.Label({style_class: 'aura-bar-value', y_align: Clutter.ActorAlign.CENTER});
        this.add_child(this._value);
        this.slider.connect('notify::value', () => {
            const v = this.value;
            this._value.text = format(v);
            if (!this._syncing)
                onChange(v);
        });
        // Arrow keys on the row move the slider.
        this.connect('key-press-event', (_actor, event) => this.slider.vfunc_key_press_event(event));
    }

    get value() {
        const v = this._min + this.slider.value * (this._max - this._min);
        return this._step ? Math.round(v / this._step) * this._step : v;
    }

    set value(v) {
        this._syncing = true;
        this.slider.value = (v - this._min) / (this._max - this._min);
        this._value.text = this._format(v);
        this._syncing = false;
    }
});

const AuraIndicator = GObject.registerClass(
class AuraIndicator extends PanelMenu.Button {
    _init(ext) {
        super._init(0.5, 'Aura Bar');
        const settings = ext.getSettings();
        this._settings = settings;
        this._icon = new St.Icon({
            gicon: Gio.icon_new_for_string(`${ext.path}/icons/aura-bar-symbolic.svg`),
            style_class: 'system-status-icon',
        });
        this.add_child(this._icon);

        this._enabled = new PopupMenu.PopupSwitchMenuItem('Aura Bar', true);
        this._enabled.connect('toggled', (_item, on) => settings.set_boolean('enabled', on));
        this.menu.addMenuItem(this._enabled);
        this._status = new PopupMenu.PopupMenuItem('', {reactive: false});
        this._status.label.style = 'font-size: 0.85em; color: rgba(255,255,255,0.55);';
        this.menu.addMenuItem(this._status);

        this.menu.addMenuItem(new PopupMenu.PopupSeparatorMenuItem());
        this._modeMenu = new PopupMenu.PopupSubMenuMenuItem('Mode');
        this._modes = MODES.map(([id, name, hint]) => {
            const item = new PopupMenu.PopupMenuItem(`${name}  ·  ${hint}`);
            item.connect('activate', () => settings.set_string('mode', id));
            this._modeMenu.menu.addMenuItem(item);
            return [id, name, item];
        });
        this.menu.addMenuItem(this._modeMenu);

        this._themeMenu = new PopupMenu.PopupSubMenuMenuItem('Colours');
        this._themes = THEMES.map(([id, name]) => {
            const item = new PopupMenu.PopupMenuItem(name);
            item.connect('activate', () => settings.set_string('theme', id));
            this._themeMenu.menu.addMenuItem(item);
            return [id, name, item];
        });
        this.menu.addMenuItem(this._themeMenu);

        this._timerMenu = new PopupMenu.PopupSubMenuMenuItem('Focus timer');
        this._timerButton = new PopupMenu.PopupMenuItem('Start focus session');
        this._timerButton.connect('activate', () => ext.toggleTimer());
        this._timerMenu.menu.addMenuItem(this._timerButton);
        this.menu.addMenuItem(this._timerMenu);

        this.menu.addMenuItem(new PopupMenu.PopupSeparatorMenuItem('Look'));
        const pct = v => `${Math.round(v * 100)}%`;
        this._sliders = {
            brightness: new SliderItem('Brightness', {min: 0.3, max: 1, format: pct,
                onChange: v => settings.set_double('brightness', v)}),
            reactivity: new SliderItem('Beat reaction', {min: 0, max: 2, format: pct,
                onChange: v => settings.set_double('reactivity', v)}),
            'glow-height': new SliderItem('Glow below bar', {min: 0, max: 48,
                format: v => (Math.round(v) === 0 ? 'off' : `${Math.round(v)} px`),
                onChange: v => settings.set_int('glow-height', Math.round(v))}),
        };
        for (const item of Object.values(this._sliders))
            this.menu.addMenuItem(item);
        // Timer lengths live in the timer submenu.
        const mins = v => `${Math.round(v)} min`;
        this._sliders['focus-minutes'] = new SliderItem('Focus', {min: 5, max: 90, step: 5, format: mins,
            onChange: v => settings.set_int('focus-minutes', v)});
        this._sliders['break-minutes'] = new SliderItem('Break', {min: 1, max: 30, step: 1, format: mins,
            onChange: v => settings.set_int('break-minutes', v)});
        this._timerMenu.menu.addMenuItem(this._sliders['focus-minutes']);
        this._timerMenu.menu.addMenuItem(this._sliders['break-minutes']);
        // Effect switches live in a submenu to keep the menu short.
        this._effectsMenu = new PopupMenu.PopupSubMenuMenuItem('Effects');
        this.menu.addMenuItem(this._effectsMenu);
        const effect = (label, key) => {
            const item = new PopupMenu.PopupSwitchMenuItem(label, true);
            item.connect('toggled', (_item, on) => settings.set_boolean(key, on));
            this._effectsMenu.menu.addMenuItem(item);
            return item;
        };
        this._ripples = effect('Beat ripples', 'ripples');
        this._bloom = effect('Bass bloom', 'bass-bloom');
        this._lift = effect('Chorus lift', 'chorus-lift');
        this._shimmer = effect('Lyric shimmer', 'lyric-shimmer');

        this.menu.addMenuItem(new PopupMenu.PopupSeparatorMenuItem());
        const reset = new PopupMenu.PopupMenuItem('Reset look to defaults');
        reset.connect('activate', () => {
            for (const key of ['brightness', 'reactivity', 'glow-height', 'ripples', 'bass-bloom', 'chorus-lift', 'lyric-shimmer'])
                settings.reset(key);
        });
        this.menu.addMenuItem(reset);

        settings.connectObject('changed', () => this._sync(), this);
        this._sync();
    }

    setStatus(text) {
        this._status.label.text = text;
    }

    setTimer(text, running) {
        this._timerMenu.label.text = text;
        this._timerButton.label.text = running ? 'Stop timer' : 'Start focus session';
    }

    _sync() {
        const s = this._settings;
        const on = s.get_boolean('enabled');
        this._enabled.setToggleState(on);
        this._ripples.setToggleState(s.get_boolean('ripples'));
        this._bloom.setToggleState(s.get_boolean('bass-bloom'));
        this._lift.setToggleState(s.get_boolean('chorus-lift'));
        this._shimmer.setToggleState(s.get_boolean('lyric-shimmer'));
        const effectsOn = ['ripples', 'bass-bloom', 'chorus-lift', 'lyric-shimmer'].filter(k => s.get_boolean(k)).length;
        this._effectsMenu.label.text = `Effects · ${effectsOn} of 4 on`;
        const theme = s.get_string('theme');
        for (const [id, name, item] of this._themes) {
            item.setOrnament(id === theme ? PopupMenu.Ornament.DOT : PopupMenu.Ornament.NO_DOT);
            if (id === theme)
                this._themeMenu.label.text = `Colours · ${name}`;
        }
        const mode = s.get_string('mode');
        for (const [id, name, item] of this._modes) {
            item.setOrnament(id === mode ? PopupMenu.Ornament.DOT : PopupMenu.Ornament.NO_DOT);
            if (id === mode)
                this._modeMenu.label.text = `Mode · ${name}`;
        }
        // Don't fight the user's finger while they drag a slider.
        for (const [key, item] of Object.entries(this._sliders)) {
            const isInt = s.settings_schema.get_key(key).get_value_type().dup_string() === 'i';
            const v = isInt ? s.get_int(key) : s.get_double(key);
            if (!item.slider._dragging && Math.abs(item.value - v) > 0.004)
                item.value = v;
        }
        for (const item of Object.values(this._sliders))
            item._value.text = item._format(item.value);
        if (on)
            this._icon.remove_style_class_name('aura-bar-indicator-off');
        else
            this._icon.add_style_class_name('aura-bar-indicator-off');
    }

    destroy() {
        this._settings.disconnectObject(this);
        super.destroy();
    }
});

// Watches the spotify-lyrics extension's top-bar label and calls onLine() when
// the shown lyric line changes. Read-only: it never changes that extension.
class LyricWatcher {
    constructor(onLine) {
        this._onLine = onLine;
        this._search();
        this._searchId = GLib.timeout_add_seconds(GLib.PRIORITY_LOW, LYRICS_SEARCH_SECS, () => {
            if (!this._label)
                this._search();
            return GLib.SOURCE_CONTINUE;
        });
    }

    _findIndicator() {
        const known = Main.panel.statusArea[LYRICS_ROLE];
        if (known?._label instanceof St.Label)
            return known;
        // It may also have been placed in the left or centre box by its settings.
        for (const box of [Main.panel._leftBox, Main.panel._centerBox, Main.panel._rightBox]) {
            for (const child of box?.get_children() ?? []) {
                for (const actor of [child, child.first_child]) {
                    if (actor?.constructor?.name === LYRICS_CLASS && actor._label instanceof St.Label)
                        return actor;
                }
            }
        }
        return null;
    }

    _search() {
        const indicator = this._findIndicator();
        if (!indicator)
            return;
        this._label = indicator._label;
        this._lastText = this._label.text;
        this._label.connectObject(
            'notify::text', () => {
                const text = this._label.text?.trim() ?? '';
                if (text === this._lastText)
                    return;
                this._lastText = text;
                if (text && text !== 'No music playing')
                    this._onLine();
            },
            'destroy', () => {
                this._label = null; // lyrics extension disabled/reloaded: look again later
            }, this);
    }

    destroy() {
        if (this._searchId)
            GLib.source_remove(this._searchId);
        this._searchId = 0;
        this._label?.disconnectObject(this);
        this._label = null;
    }
}

function emptyState() {
    const black = () => [...Array(STOPS)].map(() => [0, 0, 0]);
    return {on: false, op: 0, p: 0, ra: 0, bands: Array(BANDS).fill(0), rip: [NO_RIPPLE, NO_RIPPLE], bloom: 0, lift: 0, shimmer: NO_RIPPLE, sweep: NO_RIPPLE,
        base: black(), peak: black(), oldBase: black(), oldPeak: black()};
}

export default class AuraBarExtension extends Extension {
    enable() {
        this._target = emptyState();
        this._shown = emptyState();
        this._interface = new Gio.Settings({schema_id: 'org.gnome.desktop.interface'});
        this._background = new Gio.Settings({schema_id: 'org.gnome.desktop.background'});
        this._settings = this.getSettings();
        this._look = {brightness: 1, reactivity: 1, ripples: true, spill: SPILL_ALPHA, panelFrac: 1, spillFrac: 0, bloomOn: false};
        this._bloomTarget = 0;
        this._sinceBloom = BLOOM_GAP_SECS;
        this._lastBass = 0;

        // Our own layer, directly *under* the panel box: nothing inside the panel changes.
        // It is as wide as the bar and a little taller (for the glow below it); it never
        // takes clicks, so windows underneath work normally.
        const panelBox = Main.layoutManager.panelBox;
        this._layer = new St.Widget({name: 'aura-bar-layer', reactive: false, style: 'background-color: black;'});
        this._effect = new AuraEffect();
        this._layer.add_effect(this._effect);
        panelBox.get_parent().insert_child_below(this._layer, panelBox);
        for (const coordinate of [Clutter.BindCoordinate.X, Clutter.BindCoordinate.Y, Clutter.BindCoordinate.WIDTH])
            this._layer.add_constraint(new Clutter.BindConstraint({source: panelBox, coordinate}));

        // Hide with the panel (fullscreen apps) and in the Activities overview.
        panelBox.connectObject(
            'notify::visible', () => this._syncVisibility(),
            'notify::height', () => this._syncLook(), this);
        Main.overview.connectObject('showing', () => this._syncVisibility(), 'hidden', () => this._syncVisibility(), this);
        // "Reduce animation" in Settings -> restart the helper in still mode.
        this._interface.connectObject(
            'changed::enable-animations', () => this._restartHelper(),
            'changed::color-scheme', () => this._wallpaperChanged(), this);
        this._background.connectObject(
            'changed::picture-uri', () => this._wallpaperChanged(),
            'changed::picture-uri-dark', () => this._wallpaperChanged(), this);
        this._settings.connectObject(
            'changed::enabled', () => this._syncEnabled(),
            'changed::mode', () => this._restartHelper(),
            'changed::chorus-lift', () => this._restartHelper(),
            'changed::theme', () => this._restartHelper(),
            'changed', () => this._syncLook(), this);

        this._timeline = new Clutter.Timeline({actor: this._layer, duration: 1000, repeat_count: -1});
        // Time each frame with the real clock: the timeline's own frame times can run
        // ahead of reality (seen in headless sessions), which would rush every animation.
        this._timeline.connect('new-frame', () => {
            const now = GLib.get_monotonic_time();
            const dt = this._lastFrameUs ? Math.min((now - this._lastFrameUs) / 1e6, 0.1) : 0;
            this._lastFrameUs = now;
            this._step(dt);
        });

        this._indicator = new AuraIndicator(this);
        Main.panel.addToStatusArea(this.uuid, this._indicator);
        this._timer = new FocusTimer(this._settings, () => this._onTimer());
        this._onTimer(); // the first update above ran before this._timer was set
        if (GLib.getenv('AURA_OPEN_MENU')) // test sessions only: show the menu for a screenshot
            GLib.timeout_add_seconds(GLib.PRIORITY_DEFAULT, 3, () => this._openMenuForTest(GLib.getenv('AURA_OPEN_MENU')));

        this._syncLook();
        this._syncVisibility();
        this._syncEnabled();

        this._lyrics = new LyricWatcher(() => this._onLyricLine());
    }

    disable() {
        this._lyrics?.destroy();
        this._lyrics = null;
        this._timer?.destroy(); // the timer's state is saved; it carries on next time
        this._timer = null;
        this._stopHelper();
        if (this._restartId) {
            GLib.source_remove(this._restartId);
            this._restartId = 0;
        }
        this._indicator?.destroy();
        this._indicator = null;
        this._timeline?.stop();
        this._timeline = null;
        Main.layoutManager.panelBox.disconnectObject(this);
        Main.overview.disconnectObject(this);
        this._interface?.disconnectObject(this);
        this._interface = null;
        this._background?.disconnectObject(this);
        this._background = null;
        this._settings?.disconnectObject(this);
        this._settings = null;
        Main.panel.remove_style_class_name(PANEL_CLASS);
        this._layer?.destroy();
        this._layer = null;
        this._effect = null;
        this._target = this._shown = null;
    }

    // ---- settings ------------------------------------------------------------

    _syncEnabled() {
        if (this._settings.get_boolean('enabled')) {
            if (!this._proc)
                this._startHelper();
        } else {
            // Stop listening completely (no CPU use) and fade the glow out.
            this._stopHelper();
            this._target = emptyState();
            this._ensureAnimating();
        }
        this._updateStatus();
    }

    _syncLook() {
        const s = this._settings;
        const scale = St.ThemeContext.get_for_stage(global.stage).scale_factor;
        const panelH = Main.layoutManager.panelBox.height;
        const spillPx = s.get_int('glow-height') * scale;
        const bloomOn = s.get_boolean('bass-bloom');
        // The resting glow's reach, plus room for a bloom to stretch into.
        const reachPx = spillPx > 0 ? spillPx : (bloomOn ? BLOOM_ONLY_PX * scale : 0);
        const layerH = panelH + reachPx * (1 + LIFT_REACH) * (bloomOn ? 1 + BLOOM_STRETCH : 1);
        this._layer.height = layerH;
        this._look = {
            brightness: s.get_double('brightness'),
            reactivity: s.get_double('reactivity'),
            ripples: s.get_boolean('ripples'),
            spill: spillPx > 0 ? SPILL_ALPHA : 0,
            panelFrac: layerH > 0 ? panelH / layerH : 1,
            spillFrac: layerH > 0 ? reachPx / layerH : 0,
            bloomOn,
        };
        if (this._timeline?.is_playing())
            return; // next frame picks it up
        this._effect.show(this._shown, this._look, this._timer ?? {running: false});
    }

    // Test sessions only (AURA_OPEN_MENU=1|timer|colours|mode|effects): open the menu for a screenshot.
    _openMenuForTest(which) {
        this._indicator?.menu.open();
        const i = this._indicator;
        const sub = {timer: i?._timerMenu, colours: i?._themeMenu, mode: i?._modeMenu, effects: i?._effectsMenu}[which];
        if (sub)
            GLib.timeout_add_seconds(GLib.PRIORITY_DEFAULT, 1, () => (sub.setSubmenuShown(true), GLib.SOURCE_REMOVE));
        return GLib.SOURCE_REMOVE;
    }

        toggleTimer() {
        if (this._timer.running)
            this._timer.stop();
        else
            this._timer.start();
    }

    _onTimer() {
        if (!this._timer || !this._indicator)
            return;
        this._indicator.setTimer(this._timer.describe(), this._timer.running);
        this._syncVisibility();
        if (!this._timeline?.is_playing())
            this._effect.show(this._shown, this._look, this._timer); // no music: repaint once a second
    }

    _wallpaperUri() {
        const dark = this._interface.get_string('color-scheme') === 'prefer-dark';
        return this._background.get_string(dark ? 'picture-uri-dark' : 'picture-uri') ||
            this._background.get_string('picture-uri');
    }

    _wallpaperChanged() {
        if (this._settings.get_string('theme') === 'wallpaper')
            this._restartHelper();
    }

    _updateStatus() {
        if (!this._indicator)
            return;
        let text;
        if (!this._settings.get_boolean('enabled'))
            text = 'Off — not listening to anything';
        else if (!this._proc)
            text = 'aura-helper not running (run install.sh)';
        else if (this._target.on)
            text = 'Following the music';
        else
            text = 'Waiting for Spotify to play';
        this._indicator.setStatus(text);
    }

    // ---- helper process ------------------------------------------------------

    _startHelper() {
        if (!this._settings.get_boolean('enabled'))
            return;
        if (!GLib.file_test(HELPER, GLib.FileTest.IS_EXECUTABLE)) {
            console.warn(`Aura Bar: ${HELPER} not found; build it with "cargo build --release" in the helper folder`);
            this._updateStatus();
            return;
        }
        const argv = [HELPER, '--mode', this._settings.get_string('mode')];
        if (!this._settings.get_boolean('chorus-lift'))
            argv.push('--no-lift');
        const theme = this._settings.get_string('theme');
        argv.push('--theme', theme);
        if (theme === 'wallpaper')
            argv.push('--wallpaper', this._wallpaperUri());
        this._lastSong = undefined; // a new helper counts songs from 0 again
        if (!this._interface.get_boolean('enable-animations'))
            argv.push('--static');

        this._cancellable = new Gio.Cancellable();
        // stderr is inherited, so helper errors land in the journal next to ours.
        this._proc = Gio.Subprocess.new(argv, Gio.SubprocessFlags.STDOUT_PIPE);
        this._stdout = new Gio.DataInputStream({base_stream: this._proc.get_stdout_pipe(), close_base_stream: true});
        this._readLine(this._cancellable);
        this._updateStatus();

        const cancellable = this._cancellable;
        this._proc.wait_async(cancellable, (proc, res) => {
            try {
                proc.wait_finish(res);
            } catch (e) {
                return; // cancelled because we stopped it on purpose
            }
            if (cancellable.is_cancelled())
                return;
            console.warn(`Aura Bar: helper exited (status ${proc.get_exit_status()}), restarting in ${RESTART_SECS}s`);
            this._proc = null;
            this._target = emptyState();
            this._ensureAnimating();
            this._updateStatus();
            this._restartId = GLib.timeout_add_seconds(GLib.PRIORITY_DEFAULT, RESTART_SECS, () => {
                this._restartId = 0;
                this._startHelper();
                return GLib.SOURCE_REMOVE;
            });
        });
    }

    _stopHelper() {
        this._cancellable?.cancel();
        this._cancellable = null;
        this._proc?.force_exit();
        this._proc = null;
        this._stdout = null;
    }

    _restartHelper() {
        this._stopHelper();
        this._startHelper();
    }

    _readLine(cancellable) {
        this._stdout.read_line_async(GLib.PRIORITY_DEFAULT, cancellable, (stream, res) => {
            let line;
            try {
                [line] = stream.read_line_finish_utf8(res);
            } catch (e) {
                if (!e.matches(Gio.IOErrorEnum, Gio.IOErrorEnum.CANCELLED))
                    console.warn(`Aura Bar: reading helper output failed: ${e.message}`);
                return;
            }
            if (line === null || cancellable.is_cancelled())
                return; // helper closed its output
            try {
                const frame = JSON.parse(line);
                // Ripples move every screen frame (60 fps+), not just every helper frame:
                // only take the helper's ages when a new beat started.
                if (frame.rip[0] < this._shown.rip[0] - 0.05)
                    this._shown.rip = [...frame.rip];
                if (this._lastSong !== undefined && frame.song !== this._lastSong && this._shown.op > 0.05)
                    this._startSweep(frame);
                this._lastSong = frame.song;
                const wasOn = this._target.on;
                this._target = frame;
                if (wasOn !== frame.on)
                    this._updateStatus();
                this._ensureAnimating();
            } catch (e) {
                console.warn(`Aura Bar: ignoring bad frame: ${e.message}`);
            }
            this._readLine(cancellable);
        });
    }

    // ---- drawing -------------------------------------------------------------

    // New song: remember what is on screen now, jump to the new colours, and let
    // the shader wipe from old to new across the bar.
    _startSweep(frame) {
        const s = this._shown;
        const copy = stops => stops.map(c => [...c]);
        s.oldBase = copy(s.base);
        s.oldPeak = copy(s.peak);
        s.base = copy(frame.base);
        s.peak = copy(frame.peak);
        s.sweep = 0;
    }

    _ensureAnimating() {
        this._syncVisibility();
        if (this._timeline && !this._timeline.is_playing()) {
            this._lastFrameUs = 0;
            this._timeline.start();
        }
    }

    _step(dt) {
        const a = 1 - Math.exp(-Math.max(dt, 0) / SMOOTH_SECS);
        const glide = (from, to) => from + (to - from) * a;
        const s = this._shown, t = this._target;
        s.op = glide(s.op, t.op);
        s.p = glide(s.p, t.p);
        s.lift = glide(s.lift, t.lift ?? 0);
        s.shimmer = Math.min(s.shimmer + dt, NO_RIPPLE);
        s.sweep = Math.min(s.sweep + dt, NO_RIPPLE);
        s.ra = t.ra;
        const fast = 1 - Math.exp(-Math.max(dt, 0) / SMOOTH_BANDS_SECS);
        for (let b = 0; b < BANDS; b++)
            s.bands[b] += (t.bands[b] - s.bands[b]) * fast;
        s.rip = s.rip.map(age => Math.min(age + dt, NO_RIPPLE));
        this._stepBloom(dt, t.on ? t.bands[0] : 0);
        for (let i = 0; i < STOPS; i++) {
            for (let k = 0; k < 3; k++) {
                s.base[i][k] = glide(s.base[i][k], t.base[i][k]);
                s.peak[i][k] = glide(s.peak[i][k], t.peak[i][k]);
            }
        }
        this._effect.show(s, this._look, this._timer ?? {running: false});

        // Fully faded out and the music stopped: stop drawing, use no CPU/GPU at all.
        if (!t.on && t.op < 0.003 && s.op < 0.003) {
            this._timeline.stop();
            this._syncVisibility();
        }
    }

    _onLyricLine() {
        const s = this._shown;
        if (!s || !this._target.on || !this._settings.get_boolean('lyric-shimmer'))
            return;
        if (s.shimmer < SHIMMER_GAP_SECS)
            return;
        s.shimmer = 0;
        this._ensureAnimating();
    }

    // A bloom starts when the bass jumps past BLOOM_KICK, never sooner than
    // BLOOM_GAP_SECS after the previous one; it rises fast and eases back.
    _stepBloom(dt, bass) {
        const s = this._shown;
        this._sinceBloom += dt;
        if (bass >= BLOOM_KICK && this._lastBass < BLOOM_KICK && this._sinceBloom >= BLOOM_GAP_SECS) {
            this._sinceBloom = 0;
            this._bloomTarget = Math.min(1, (0.6 + 0.4 * bass) * this._look.reactivity);
        }
        this._lastBass = bass;
        if (this._bloomTarget > 0 && s.bloom >= this._bloomTarget - 0.02)
            this._bloomTarget = 0; // reached the top: start easing back
        const rising = this._bloomTarget > s.bloom;
        const tau = rising ? BLOOM_ATTACK_SECS : BLOOM_RELEASE_SECS;
        const goal = rising ? this._bloomTarget : 0;
        s.bloom += (goal - s.bloom) * (1 - Math.exp(-Math.max(dt, 0) / tau));
    }

    _syncVisibility() {
        if (!this._layer)
            return;
        const panelVisible = Main.layoutManager.panelBox.visible && !Main.overview.visible;
        const hasMusic = this._target.on || this._target.op > 0.003 || this._shown.op > 0.003;
        this._layer.visible = panelVisible && (hasMusic || !!this._timer?.running);
        // Let the glow show through the bar only while music plays; otherwise the
        // bar behaves exactly as before (including transparent-top-bar's rules).
        if (this._layer.visible)
            Main.panel.add_style_class_name(PANEL_CLASS);
        else
            Main.panel.remove_style_class_name(PANEL_CLASS);
    }
}
