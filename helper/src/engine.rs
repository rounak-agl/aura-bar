//! The colour engine: music measurements in, colour frames out.
//! It's pure: no I/O, no clocks, so it can be tested by feeding it fake music.
//!
//! What the bar shows:
//! - a gradient of album-art colours (hue always comes from the artwork)
//! - a mirrored "equaliser": bass glows in the centre, treble towards the edges
//! - a ripple that spreads from the centre to the edges on each beat
//! - a soft centre breath on each beat
//! - a "chorus lift": when a song moves into a louder section (chorus, drop),
//!   colours get richer and every effect a bit stronger, easing back afterwards
//!
//! The safety idea: every pixel is a mix between a `base` colour and a `peak`
//! colour. The engine guarantees base and peak are close enough in luminance that
//! no animation can ever produce a WCAG "flash", and that both keep white panel
//! text readable. The shader can then animate freely inside that envelope.

use serde::Serialize;

use crate::audio::BANDS;
use crate::color::{Oklab, Oklch, relative_luminance};
use crate::palette;

/// Hard ceiling on lightness. At OKLab L 0.55 the relative luminance is about
/// 0.17, which keeps white panel text above WCAG's 4.5:1 contrast.
pub const L_MAX: f32 = 0.55;
const L_MIN: f32 = 0.12;
/// WCAG treats saturated red flashes separately and more strictly; keep reds muted.
pub const RED_MAX_C: f32 = 0.05;
/// Most luminance a peak may add over its base. WCAG counts 0.10 as a flash;
/// staying under 0.075 keeps every possible animation well clear of it.
const MAX_PEAK_GAP: f32 = 0.075;
/// A ripple this old (seconds) has faded completely; also means "no ripple".
const NO_RIPPLE: f32 = 9.0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Mode {
    Study,
    Flow,
    Vibe,
}

impl Mode {
    pub fn parse(s: &str) -> Option<Mode> {
        match s.trim() {
            "study" => Some(Mode::Study),
            "flow" => Some(Mode::Flow),
            "vibe" => Some(Mode::Vibe),
            _ => None,
        }
    }
}

struct Params {
    base_l: f32,
    max_c: f32,
    arousal_dl: f32,
    arousal_dc: f32,
    /// How much brighter / more colourful the peak colour is than the base.
    peak_dl: f32,
    peak_dc: f32,
    /// How far (degrees) the peak colour leans toward the neighbouring hue.
    peak_dh: f32,
    /// Strength of the equaliser glow (0..=1).
    react: f32,
    /// Strength of the beat ripple (0..=1).
    ripple: f32,
    /// Shortest gap between two beat pulses, in seconds.
    min_pulse_gap: f32,
    /// How much a chorus lifts everything (0 = not at all, 1 = fully).
    lift: f32,
    opacity: (f32, f32),
}

impl Params {
    fn for_mode(mode: Mode) -> Params {
        match mode {
            Mode::Study => Params {
                base_l: 0.40, max_c: 0.09, arousal_dl: 0.02, arousal_dc: 0.015,
                peak_dl: 0.04, peak_dc: 0.02, peak_dh: 12.0,
                react: 0.45, ripple: 0.35, min_pulse_gap: 1.0, lift: 0.5, opacity: (0.70, 0.88),
            },
            Mode::Flow => Params {
                base_l: 0.43, max_c: 0.13, arousal_dl: 0.025, arousal_dc: 0.025,
                peak_dl: 0.075, peak_dc: 0.035, peak_dh: 25.0,
                react: 0.85, ripple: 0.75, min_pulse_gap: 0.4, lift: 0.85, opacity: (0.82, 0.97),
            },
            Mode::Vibe => Params {
                base_l: 0.45, max_c: 0.16, arousal_dl: 0.03, arousal_dc: 0.03,
                peak_dl: 0.10, peak_dc: 0.045, peak_dh: 35.0,
                react: 1.0, ripple: 1.0, min_pulse_gap: 0.25, lift: 1.0, opacity: (0.90, 1.0),
            },
        }
    }
}

/// Everything the engine is told each tick (gathered from the audio and MPRIS threads).
#[derive(Clone, Copy, Debug, Default)]
pub struct Inputs {
    pub playing: bool,
    pub silent: bool,
    pub loud: f32,
    pub centroid_hz: f32,
    pub onset: bool,
    pub major: Option<bool>,
    /// Energy per frequency band, bass first, each 0..=1.
    pub bands: [f32; BANDS],
}

/// One frame for the extension.
#[derive(Clone, Debug, Serialize, PartialEq)]
pub struct Frame {
    pub on: bool,
    /// Overall opacity.
    pub op: f32,
    /// Centre "breath" for the latest beat, 0..=1.
    pub p: f32,
    /// Equaliser: energy per band (bass first), already scaled by the mode.
    pub bands: [f32; BANDS],
    /// Ages in seconds of the two most recent beat ripples (9 = none).
    pub rip: [f32; 2],
    /// Ripple strength for this mode.
    pub ra: f32,
    /// Song counter: goes up by one on every track change, so the extension can
    /// sweep the new colours in. The colours below jump straight to the new song's.
    pub song: u32,
    /// Chorus lift, 0..=1. Changes slowly (seconds), so the extension can use it
    /// to deepen the glow below the bar without anything flashing.
    pub lift: f32,
    /// 5 gradient stops, left to right, as sRGB 0..=1 ...
    pub base: [[f32; 3]; 5],
    /// ... and the same stops at full reaction.
    pub peak: [[f32; 3]; 5],
}

/// Ripple ring at distance `d` from the centre (0 = centre, 1 = edge) for a beat `age` seconds old.
/// It crosses the half-bar in about 0.55 s and fades as it goes.
fn ring(d: f32, age: f32) -> f32 {
    (-((d - age * 1.8) / 0.10).powi(2)).exp() * (-age / 0.45).exp()
}

impl Frame {
    pub fn visible(&self) -> bool {
        self.on || self.op > 0.003
    }

    /// How strongly the music lights up position x (0..=1). Same maths as the shader.
    pub fn reaction(&self, x: f32) -> f32 {
        let x = x.clamp(0.0, 1.0);
        let d = (x - 0.5).abs() * 2.0;
        let pos = d * (BANDS - 1) as f32;
        let eq: f32 = self.bands.iter().enumerate().map(|(j, b)| b * (1.0 - (pos - j as f32).abs()).max(0.0)).sum();
        let breath = self.p * (-((x - 0.5) / 0.35).powi(2)).exp();
        let ripples = self.ra * (ring(d, self.rip[0]) + ring(d, self.rip[1]));
        (eq + breath + ripples).clamp(0.0, 1.0)
    }

    /// The colour at horizontal position x (0..=1), exactly as the shader computes it
    /// (the shader also adds a thin hairline along the bottom, which uses the same mix).
    pub fn sample(&self, x: f32) -> [f32; 3] {
        let t = x.clamp(0.0, 1.0) * 4.0;
        let i = (t.floor() as usize).min(3);
        let f = t - i as f32;
        let mix = |a: [f32; 3], b: [f32; 3], f: f32| std::array::from_fn(|k| a[k] + (b[k] - a[k]) * f);
        let base = mix(self.base[i], self.base[i + 1], f);
        let peak = mix(self.peak[i], self.peak[i + 1], f);
        mix(base, peak, self.reaction(x))
    }

    fn rounded(mut self) -> Frame {
        let r = |v: f32| (v * 1000.0).round() / 1000.0;
        self.op = r(self.op);
        self.p = r(self.p);
        self.ra = r(self.ra);
        self.lift = r(self.lift);
        self.bands = self.bands.map(r);
        self.rip = self.rip.map(|a| (a * 100.0).round() / 100.0);
        for c in self.base.iter_mut().chain(self.peak.iter_mut()) {
            *c = c.map(r);
        }
        self
    }
}

/// Exponential smoothing that behaves the same at any frame rate.
fn ema(current: f32, target: f32, dt: f32, tau: f32) -> f32 {
    current + (target - current) * (1.0 - (-dt / tau).exp())
}

pub struct Engine {
    prm: Params,
    still: bool,
    palette: [Oklch; 3],
    rotation: usize,
    current: Option<[Oklab; 3]>,
    loud_fast: f32,
    loud_slow: f32,
    loud_short: f32,
    loud_long: f32,
    onset_rate: f32,
    arousal: f32,
    valence: f32,
    bright: f32,
    level: f32,
    bands: [f32; BANDS],
    pulse: f32,
    attack_left: f32,
    since_pulse: f32,
    ripples: [f32; 2],
    since_section: f32,
    lift_on: bool,
    lift: f32,
    /// Seconds of uninterrupted music; the lift waits until the long-term
    /// loudness average has had time to learn what "normal" is for this song.
    playing_secs: f32,
    song: u32,
}

impl Engine {
    /// `still` = GNOME's "reduce animation" is on: show the album colours, no motion.
    pub fn new(mode: Mode, still: bool) -> Engine {
        Engine {
            prm: Params::for_mode(mode),
            still,
            palette: palette::DEFAULT,
            rotation: 0,
            current: None,
            loud_fast: 0.0,
            loud_slow: 0.0,
            loud_short: 0.0,
            loud_long: 0.0,
            onset_rate: 0.0,
            arousal: 0.5,
            valence: 0.0,
            bright: 0.5,
            level: 0.0,
            bands: [0.0; BANDS],
            pulse: 0.0,
            attack_left: 0.0,
            since_pulse: 10.0,
            ripples: [NO_RIPPLE; 2],
            since_section: 0.0,
            lift_on: true,
            lift: 0.0,
            playing_secs: 0.0,
            song: 0,
        }
    }

    /// Turn the chorus lift on or off (on by default).
    pub fn with_lift(mut self, on: bool) -> Engine {
        self.lift_on = on;
        self
    }

    pub fn set_palette(&mut self, colours: &[Oklch]) {
        for (slot, c) in self.palette.iter_mut().zip(colours) {
            *slot = *c;
        }
        self.rotation = 0;
    }

    /// A new track started. With new colours (album art) they replace the palette;
    /// without (a fixed theme, or the same album) the colours rotate instead, so the
    /// song change is still visible. Either way the colours switch at once instead of
    /// gliding: the extension sweeps them in across the bar.
    pub fn new_song(&mut self, colours: Option<&[Oklch]>) {
        match colours {
            Some(c) => self.set_palette(c),
            None => self.rotation = (self.rotation + 1) % 3,
        }
        self.current = None;
        self.song = self.song.wrapping_add(1);
        self.since_section = 0.0;
    }

    pub fn tick(&mut self, dt: f32, i: &Inputs) -> Frame {
        let active = i.playing && !i.silent;
        let moving = active && !self.still;
        let loud = if active { i.loud } else { 0.0 };

        // 1. Smooth the slow measurements so the overall mood doesn't jitter.
        let tau = if loud > self.loud_fast { 0.3 } else { 1.5 }; // quick to rise, slow to fall
        self.loud_fast = ema(self.loud_fast, loud, dt, tau);
        self.loud_slow = ema(self.loud_slow, loud, dt, 2.5);
        self.onset_rate *= (-dt / 3.0).exp();
        if i.onset && active {
            self.onset_rate += 1.0 / 3.0; // ≈ onsets per second
        }
        if active {
            let busy = (self.onset_rate / 3.0).min(1.0);
            self.arousal = ema(self.arousal, 0.6 * self.loud_fast + 0.4 * busy, dt, 4.0);
            let mood = match i.major {
                Some(true) => 1.0,
                Some(false) => -1.0,
                None => 0.0,
            };
            self.valence = ema(self.valence, mood, dt, 8.0);
            let b = ((i.centroid_hz.max(300.0) / 300.0).ln() / 20f32.ln()).clamp(0.0, 1.0); // 300 Hz..6 kHz
            self.bright = ema(self.bright, b, dt, 2.0);
        }
        if self.still {
            (self.arousal, self.valence, self.bright) = (0.5, 0.0, 0.5);
        }
        self.level = ema(self.level, if active { 1.0 } else { 0.0 }, dt, 0.5);

        // 2. Equaliser bands: snap up fast (40 ms) so hits feel immediate, fall back over ~0.2 s.
        for (shown, raw) in self.bands.iter_mut().zip(i.bands) {
            let target = if moving { raw * self.prm.react * (1.0 + 0.35 * self.lift) } else { 0.0 };
            let tau = if target > *shown { 0.04 } else { 0.22 };
            *shown = ema(*shown, target, dt, tau);
        }

        // 3. Big changes in loudness (verse -> chorus) rotate which colour sits where.
        self.since_section += dt;
        self.loud_short = ema(self.loud_short, loud, dt, 2.0);
        // While a song warms up, learn its normal loudness quickly; then average slowly.
        self.playing_secs = if active { self.playing_secs + dt } else { 0.0 };
        let long_tau = if self.playing_secs < 12.0 { 2.0 } else { 15.0 };
        self.loud_long = ema(self.loud_long, loud, dt, long_tau);
        if moving && self.loud_long > 0.1 && self.since_section > 8.0 {
            let ratio = self.loud_short / self.loud_long;
            if !(0.7..=1.35).contains(&ratio) {
                self.rotation = (self.rotation + 1) % 3;
                self.since_section = 0.0;
            }
        }

        // Chorus lift: the last ~2 s are clearly louder than the last ~15 s.
        // Rises over ~1 s, lingers ~3 s after the section ends, so it never flickers.
        let lift_target = if moving && self.lift_on && self.loud_long > 0.1 && self.playing_secs > 12.0 {
            ((self.loud_short / self.loud_long - 1.08) / 0.25).clamp(0.0, 1.0) * self.prm.lift
        } else {
            0.0
        };
        let tau = if lift_target > self.lift { 1.0 } else { 3.0 };
        self.lift = ema(self.lift, lift_target, dt, tau);
        let boost = 1.0 + 0.35 * self.lift;

        // 4. Beats: a centre breath (fast in, slow out) plus a ripple, rate-limited by mode.
        self.since_pulse += dt;
        for age in &mut self.ripples {
            *age = (*age + dt).min(NO_RIPPLE);
        }
        let can_pulse = moving && self.loud_fast > 0.2 && self.since_pulse >= self.prm.min_pulse_gap;
        if i.onset && can_pulse {
            self.attack_left = 0.08;
            self.since_pulse = 0.0;
            self.ripples = [0.0, self.ripples[0]];
        }
        if self.attack_left > 0.0 {
            self.pulse = ema(self.pulse, 1.0, dt, 0.025);
            self.attack_left -= dt;
        } else {
            self.pulse *= (-dt / 0.35).exp();
        }

        // 5. Colours: where each stop should be, then glide there (≈2 s crossfades).
        let targets: [Oklab; 3] = std::array::from_fn(|k| self.modulate(self.palette[(k + self.rotation) % 3], k));
        let current = self.current.get_or_insert(targets);
        for (c, t) in current.iter_mut().zip(targets) {
            *c = c.lerp(t, 1.0 - (-dt / 0.7).exp());
        }
        let stops = [current[0], current[0].lerp(current[1], 0.5), current[1], current[1].lerp(current[2], 0.5), current[2]];
        let peaks: [Oklab; 5] = std::array::from_fn(|s| self.peak_of(stops[s], stops[(s + 1) % 5]));

        Frame {
            on: i.playing,
            op: (self.level * (self.prm.opacity.0 + (self.prm.opacity.1 - self.prm.opacity.0) * self.loud_slow + 0.06 * self.lift)).min(1.0),
            p: if self.still { 0.0 } else { self.pulse },
            bands: self.bands,
            rip: self.ripples,
            ra: if self.still { 0.0 } else { (self.prm.ripple * boost).min(1.0) },
            lift: self.lift,
            song: self.song,
            base: stops.map(|s| s.to_srgb()),
            peak: peaks.map(|s| s.to_srgb()),
        }
        .rounded()
    }

    /// Album colour -> base colour for gradient stop `k` (stops alternate a little in
    /// lightness so the bar has depth instead of one flat shade).
    fn modulate(&self, art: Oklch, k: usize) -> Oklab {
        let p = &self.prm;
        let a2 = 2.0 * self.arousal - 1.0; // -1 calm .. +1 energetic
        let depth = [0.025, -0.03, 0.01][k % 3];
        let l = p.base_l + depth + p.arousal_dl * a2 + 0.015 * self.valence + 0.01 * (2.0 * self.bright - 1.0) + 0.02 * self.lift;
        let c = art.c.clamp(0.05, p.max_c) + p.arousal_dc * a2 + 0.035 * self.lift;
        let h = nudge_hue(art.h, 10.0 * self.valence);
        safe(Oklch { l, c, h }).to_lab()
    }

    /// The colour a stop turns into at full reaction: brighter, richer, and leaning
    /// toward its neighbour's hue, so beats change colour, not just brightness.
    fn peak_of(&self, base: Oklab, neighbour: Oklab) -> Oklab {
        let (b, n) = (base.to_lch(), neighbour.to_lch());
        let diff = (n.h - b.h + 540.0).rem_euclid(360.0) - 180.0;
        let lean = if diff.abs() < 1.0 { self.prm.peak_dh } else { diff.signum() * self.prm.peak_dh.min(diff.abs().max(self.prm.peak_dh * 0.5)) };
        let mut peak = Oklch { l: b.l + self.prm.peak_dl, c: b.c + self.prm.peak_dc, h: (b.h + lean).rem_euclid(360.0) };
        // Enforce the flash budget for any palette: dim the peak until it fits.
        let base_y = relative_luminance(base.to_linear_rgb());
        for _ in 0..40 {
            let y = relative_luminance(safe(peak).to_lab().to_linear_rgb());
            if y - base_y <= MAX_PEAK_GAP {
                break;
            }
            peak.l -= 0.005;
        }
        safe(peak).to_lab()
    }
}

/// Apply every safety cap, then make sure the colour is displayable.
fn safe(mut c: Oklch) -> Oklch {
    c.l = c.l.clamp(L_MIN, L_MAX);
    c.c = c.c.max(0.0);
    if is_red(c.h) {
        c.c = c.c.min(RED_MAX_C);
    }
    c.fit_gamut()
}

pub fn is_red(h: f32) -> bool {
    !(45.0..=340.0).contains(&h)
}

/// Move hue up to `amount` degrees: positive toward warm amber (60°), negative toward cool blue (250°).
fn nudge_hue(h: f32, amount: f32) -> f32 {
    let target = if amount >= 0.0 { 60.0 } else { 250.0 };
    let diff = (target - h + 540.0).rem_euclid(360.0) - 180.0;
    (h + diff.signum() * amount.abs().min(diff.abs())).rem_euclid(360.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    const DT: f32 = 1.0 / 30.0;

    fn run(engine: &mut Engine, secs: f32, mut next: impl FnMut(usize) -> Inputs) -> Vec<Frame> {
        (0..(secs / DT) as usize).map(|n| engine.tick(DT, &next(n))).collect()
    }

    /// Worst case: loud music, a hit every frame, every band slamming 0 -> 1 -> 0.
    fn hammering(n: usize) -> Inputs {
        let b = if n.is_multiple_of(2) { 1.0 } else { 0.0 };
        Inputs { playing: true, loud: 1.0, centroid_hz: 3_000.0, onset: true, major: Some(true), bands: [b; BANDS], ..Default::default() }
    }

    fn luminance(srgb: [f32; 3]) -> f32 {
        relative_luminance(srgb.map(|c| if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }))
    }

    fn vivid_palette() -> [Oklch; 3] {
        [Oklch { l: 0.9, c: 0.3, h: 100.0 }, Oklch { l: 0.9, c: 0.3, h: 150.0 }, Oklch { l: 0.9, c: 0.3, h: 200.0 }]
    }

    const MODES: [Mode; 3] = [Mode::Study, Mode::Flow, Mode::Vibe];

    #[test]
    fn base_and_peak_are_flash_safe() {
        // Everything on screen is a mix of base and peak, so if their luminance
        // differs by less than WCAG's 0.10 flash size, no animation can flash.
        for mode in MODES {
            let mut e = Engine::new(mode, false);
            e.set_palette(&vivid_palette());
            for f in run(&mut e, 10.0, hammering) {
                for (b, p) in f.base.iter().zip(&f.peak) {
                    let gap = (luminance(*p) - luminance(*b)).abs();
                    assert!(gap < 0.08, "{mode:?}: base/peak luminance gap {gap}");
                }
            }
        }
    }

    #[test]
    fn worst_case_swings_stay_below_flash_size() {
        for mode in MODES {
            let mut e = Engine::new(mode, false);
            e.set_palette(&vivid_palette());
            let frames = run(&mut e, 12.0, hammering);
            for x in 0..=40 {
                let ys: Vec<f32> = frames[90..].iter().map(|f| luminance(f.sample(x as f32 / 40.0))).collect();
                for w in ys.windows(30) {
                    let swing = w.iter().cloned().fold(f32::MIN, f32::max) - w.iter().cloned().fold(f32::MAX, f32::min);
                    assert!(swing < 0.10, "{mode:?}: swing {swing} at x={x}");
                }
            }
        }
    }

    #[test]
    fn white_text_stays_readable() {
        // Contrast of white (Y=1) on a background of luminance Y is 1.05 / (Y + 0.05).
        for mode in MODES {
            let mut e = Engine::new(mode, false);
            e.set_palette(&vivid_palette());
            for f in run(&mut e, 10.0, hammering) {
                for c in f.base.iter().chain(&f.peak) {
                    let contrast = 1.05 / (luminance(*c) + 0.05);
                    assert!(contrast >= 4.5, "{mode:?}: contrast {contrast:.2}");
                }
            }
        }
    }

    /// A quiet verse for `verse` seconds, then a loud chorus: loudness jumps 0.3 -> 1.0.
    fn verse_then_chorus(verse: f32) -> impl FnMut(usize) -> Inputs {
        move |n| {
            let chorus = n as f32 * DT >= verse;
            Inputs { loud: if chorus { 1.0 } else { 0.3 }, ..hammering(n) }
        }
    }

    #[test]
    fn chorus_lifts_then_settles() {
        let mut e = Engine::new(Mode::Flow, false);
        let verse = run(&mut e, 20.0, |n| Inputs { loud: 0.3, ..hammering(n) });
        assert!(verse.last().unwrap().lift < 0.05, "steady verse should not lift");
        let chorus = run(&mut e, 4.0, |n| Inputs { loud: 1.0, ..hammering(n) });
        let top = chorus.iter().map(|f| f.lift).fold(0.0, f32::max);
        assert!(top > 0.5, "chorus lift only reached {top}");
        // Once the louder level becomes the new normal, the lift eases away.
        let later = run(&mut e, 40.0, |n| Inputs { loud: 1.0, ..hammering(n) });
        assert!(later.last().unwrap().lift < 0.1, "lift stuck at {}", later.last().unwrap().lift);
        // It changes slowly: never more than ~0.1 between two frames.
        for w in chorus.windows(2) {
            assert!((w[1].lift - w[0].lift).abs() < 0.1);
        }
    }

    #[test]
    fn lifted_chorus_stays_safe() {
        for mode in MODES {
            let mut e = Engine::new(mode, false);
            e.set_palette(&vivid_palette());
            let frames = run(&mut e, 30.0, verse_then_chorus(20.0));
            assert!(frames.iter().any(|f| f.lift > 0.3), "{mode:?}: never lifted");
            for f in &frames {
                for (b, p) in f.base.iter().zip(&f.peak) {
                    let gap = (luminance(*p) - luminance(*b)).abs();
                    assert!(gap < 0.08, "{mode:?}: lifted base/peak gap {gap}");
                    for c in [b, p] {
                        let contrast = 1.05 / (luminance(*c) + 0.05);
                        assert!(contrast >= 4.5, "{mode:?}: lifted contrast {contrast:.2}");
                    }
                }
            }
        }
    }

    #[test]
    fn lift_can_be_switched_off() {
        let mut e = Engine::new(Mode::Vibe, false).with_lift(false);
        assert!(run(&mut e, 30.0, verse_then_chorus(20.0)).iter().all(|f| f.lift == 0.0));
    }

    #[test]
    fn new_song_switches_colours_at_once() {
        let mut e = Engine::new(Mode::Flow, false);
        let playing = |_| Inputs { playing: true, loud: 0.5, ..Default::default() };
        let before = run(&mut e, 5.0, playing).pop().unwrap();
        e.new_song(None);
        let after = e.tick(DT, &playing(0));
        assert_eq!(after.song, before.song + 1);
        let settled = run(&mut e, 5.0, playing).pop().unwrap();
        // The very first frame already shows the new song's colours (no slow glide).
        for (a, b) in after.base.iter().zip(&settled.base) {
            for k in 0..3 {
                assert!((a[k] - b[k]).abs() < 0.03, "{a:?} vs settled {b:?}");
            }
        }
        assert_ne!(before.base, after.base, "rotation should change the colours");
    }

    #[test]
    fn every_theme_is_safe() {
        for (name, theme) in crate::palette::THEMES {
            for mode in MODES {
                let mut e = Engine::new(mode, false);
                e.set_palette(&theme);
                for f in run(&mut e, 30.0, verse_then_chorus(20.0)) {
                    for (b, p) in f.base.iter().zip(&f.peak) {
                        let gap = (luminance(*p) - luminance(*b)).abs();
                        assert!(gap < 0.08, "{name}/{mode:?}: gap {gap}");
                        let contrast = 1.05 / (luminance(*p).max(luminance(*b)) + 0.05);
                        assert!(contrast >= 4.5, "{name}/{mode:?}: contrast {contrast:.2}");
                    }
                }
            }
        }
    }

    #[test]
    fn pulse_rate_is_capped() {
        for (mode, max_per_10s) in [(Mode::Study, 10), (Mode::Flow, 25), (Mode::Vibe, 40)] {
            let mut e = Engine::new(mode, false);
            let frames = run(&mut e, 12.0, hammering);
            let starts = frames[60..].windows(2).filter(|w| w[1].rip[0] < w[0].rip[0]).count();
            assert!(starts <= max_per_10s && starts > 0, "{mode:?}: {starts} beats in 10 s");
        }
    }

    #[test]
    fn bars_follow_the_bands() {
        let mut e = Engine::new(Mode::Flow, false);
        let mut bass_only = [0.0; BANDS];
        bass_only[0] = 1.0;
        let f = run(&mut e, 3.0, |_| Inputs { playing: true, loud: 0.8, bands: bass_only, ..Default::default() }).pop().unwrap();
        assert!(f.reaction(0.5) > 0.6, "centre should glow on bass: {}", f.reaction(0.5));
        assert!(f.reaction(0.02) < 0.1, "edges should stay calm: {}", f.reaction(0.02));
    }

    #[test]
    fn reds_stay_muted() {
        let reds = [Oklch { l: 0.6, c: 0.25, h: 29.0 }; 3];
        let mut e = Engine::new(Mode::Vibe, false);
        e.set_palette(&reds);
        for f in run(&mut e, 5.0, hammering) {
            for c in f.base.iter().chain(f.peak.iter()) {
                let lch = Oklab::from_linear_rgb(c.map(|v| if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) })).to_lch();
                if is_red(lch.h) {
                    assert!(lch.c <= RED_MAX_C + 0.005, "red chroma {}", lch.c);
                }
            }
        }
    }

    #[test]
    fn fades_out_when_paused() {
        let mut e = Engine::new(Mode::Flow, false);
        run(&mut e, 5.0, hammering);
        let after = run(&mut e, 2.0, |_| Inputs::default());
        let last = after.last().unwrap();
        assert!(last.op < 0.05 && !last.on);
    }

    #[test]
    fn still_mode_never_moves() {
        let mut e = Engine::new(Mode::Vibe, true);
        for f in run(&mut e, 5.0, hammering) {
            assert!(f.p == 0.0 && f.ra == 0.0 && f.bands.iter().all(|b| *b == 0.0));
        }
    }

    #[test]
    fn hue_nudge_is_small_and_directional() {
        assert_eq!(nudge_hue(100.0, 10.0), 90.0); // toward amber
        assert_eq!(nudge_hue(100.0, -10.0), 110.0); // toward blue
        assert_eq!(nudge_hue(62.0, 10.0), 60.0); // never overshoots
    }
}
