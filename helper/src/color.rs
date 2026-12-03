//! Colour maths. All design decisions happen in OKLab / OKLCH because equal
//! steps there look like equal steps to the eye (RGB blends go muddy).
//! Formulas: https://bottosson.github.io/posts/oklab/

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Oklab {
    pub l: f32,
    pub a: f32,
    pub b: f32,
}

/// Same colour as `Oklab`, but as lightness / chroma (colourfulness) / hue in degrees.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Oklch {
    pub l: f32,
    pub c: f32,
    pub h: f32,
}

fn srgb_to_linear(c: f32) -> f32 {
    if c <= 0.040_45 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
}

fn linear_to_srgb(c: f32) -> f32 {
    let c = c.clamp(0.0, 1.0);
    if c <= 0.003_130_8 { 12.92 * c } else { 1.055 * c.powf(1.0 / 2.4) - 0.055 }
}

/// WCAG relative luminance (0 = black, 1 = white) of a linear-light RGB colour.
pub fn relative_luminance([r, g, b]: [f32; 3]) -> f32 {
    0.2126 * r.clamp(0.0, 1.0) + 0.7152 * g.clamp(0.0, 1.0) + 0.0722 * b.clamp(0.0, 1.0)
}

impl Oklab {
    pub fn from_linear_rgb([r, g, b]: [f32; 3]) -> Self {
        let l = (0.412_221_47 * r + 0.536_332_55 * g + 0.051_445_995 * b).cbrt();
        let m = (0.211_903_5 * r + 0.680_699_5 * g + 0.107_396_96 * b).cbrt();
        let s = (0.088_302_46 * r + 0.281_718_85 * g + 0.629_978_7 * b).cbrt();
        Oklab {
            l: 0.210_454_26 * l + 0.793_617_8 * m - 0.004_072_047 * s,
            a: 1.977_998_5 * l - 2.428_592_2 * m + 0.450_593_7 * s,
            b: 0.025_904_037 * l + 0.782_771_77 * m - 0.808_675_77 * s,
        }
    }

    pub fn to_linear_rgb(self) -> [f32; 3] {
        let l = self.l + 0.396_337_78 * self.a + 0.215_803_76 * self.b;
        let m = self.l - 0.105_561_346 * self.a - 0.063_854_17 * self.b;
        let s = self.l - 0.089_484_18 * self.a - 1.291_485_5 * self.b;
        let (l, m, s) = (l * l * l, m * m * m, s * s * s);
        [
            4.076_741_7 * l - 3.307_711_6 * m + 0.230_969_94 * s,
            -1.268_438 * l + 2.609_757_4 * m - 0.341_319_38 * s,
            -0.004_196_086_3 * l - 0.703_418_6 * m + 1.707_614_7 * s,
        ]
    }

    pub fn from_srgb8([r, g, b]: [u8; 3]) -> Self {
        let f = |v: u8| srgb_to_linear(v as f32 / 255.0);
        Self::from_linear_rgb([f(r), f(g), f(b)])
    }

    /// Gamma-encoded sRGB in 0..=1, which is what screens and shaders expect.
    pub fn to_srgb(self) -> [f32; 3] {
        self.to_linear_rgb().map(linear_to_srgb)
    }

    pub fn lerp(self, o: Oklab, t: f32) -> Oklab {
        Oklab { l: self.l + (o.l - self.l) * t, a: self.a + (o.a - self.a) * t, b: self.b + (o.b - self.b) * t }
    }

    pub fn dist2(self, o: Oklab) -> f32 {
        (self.l - o.l).powi(2) + (self.a - o.a).powi(2) + (self.b - o.b).powi(2)
    }

    pub fn to_lch(self) -> Oklch {
        let h = self.b.atan2(self.a).to_degrees().rem_euclid(360.0);
        Oklch { l: self.l, c: self.a.hypot(self.b), h }
    }
}

impl Oklch {
    pub fn to_lab(self) -> Oklab {
        let (s, c) = self.h.to_radians().sin_cos();
        Oklab { l: self.l, a: self.c * c, b: self.c * s }
    }

    /// Lower chroma until the colour can actually be shown on an sRGB screen.
    pub fn fit_gamut(mut self) -> Oklch {
        for _ in 0..32 {
            let rgb = self.to_lab().to_linear_rgb();
            if rgb.iter().all(|v| (-1e-4..=1.0 + 1e-4).contains(v)) {
                break;
            }
            self.c *= 0.85;
        }
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn srgb_round_trip() {
        for rgb in [[0u8, 0, 0], [255, 255, 255], [200, 30, 90], [12, 150, 240]] {
            let back = Oklab::from_srgb8(rgb).to_srgb();
            for (orig, got) in rgb.iter().zip(back) {
                assert!((*orig as f32 / 255.0 - got).abs() < 0.002, "{rgb:?} -> {back:?}");
            }
        }
    }

    #[test]
    fn white_is_l_one() {
        let w = Oklab::from_srgb8([255, 255, 255]);
        assert!((w.l - 1.0).abs() < 1e-3 && w.a.abs() < 1e-3 && w.b.abs() < 1e-3);
    }
}
