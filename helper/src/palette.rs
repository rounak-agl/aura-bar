//! Album art -> three representative colours.
//! Hue comes from the artwork (not from the sound): research found no reliable
//! link between sounds and specific hues, so each song keeps its own look.

use std::io::Read;
use std::time::Duration;

use anyhow::{Context, ensure};

use crate::color::{Oklab, Oklch};

/// Calm slate/indigo used when the artwork is greyscale or missing.
pub const DEFAULT: [Oklch; 3] = [
    Oklch { l: 0.30, c: 0.06, h: 265.0 },
    Oklch { l: 0.30, c: 0.06, h: 295.0 },
    Oklch { l: 0.30, c: 0.05, h: 225.0 },
];

/// Built-in colour themes, for when you'd rather not follow the album art.
/// Only hue and chroma matter: the engine sets lightness and applies every safety cap.
pub const THEMES: [(&str, [Oklch; 3]); 4] = [
    ("aurora", [Oklch { l: 0.5, c: 0.15, h: 160.0 }, Oklch { l: 0.5, c: 0.12, h: 195.0 }, Oklch { l: 0.5, c: 0.13, h: 295.0 }]),
    ("sunset", [Oklch { l: 0.5, c: 0.15, h: 62.0 }, Oklch { l: 0.5, c: 0.14, h: 325.0 }, Oklch { l: 0.5, c: 0.13, h: 285.0 }]),
    ("ocean", [Oklch { l: 0.5, c: 0.13, h: 230.0 }, Oklch { l: 0.5, c: 0.12, h: 200.0 }, Oklch { l: 0.5, c: 0.12, h: 262.0 }]),
    ("mono", [Oklch { l: 0.5, c: 0.05, h: 250.0 }, Oklch { l: 0.5, c: 0.05, h: 240.0 }, Oklch { l: 0.5, c: 0.05, h: 262.0 }]),
];

pub fn theme(name: &str) -> Option<[Oklch; 3]> {
    THEMES.iter().find(|(n, _)| *n == name).map(|(_, p)| *p)
}

/// Palette from an image file or URL; DEFAULT (with a message) if it can't be read.
pub fn from_url_or_default(url: &str) -> [Oklch; 3] {
    match from_url(url) {
        Ok(p) => std::array::from_fn(|i| p.get(i).copied().unwrap_or(DEFAULT[i])),
        Err(e) => {
            eprintln!("aura-helper: can't read colours from {url}: {e:#}");
            DEFAULT
        }
    }
}

pub fn from_url(url: &str) -> anyhow::Result<Vec<Oklch>> {
    let bytes = fetch(url)?;
    let img = image::load_from_memory(&bytes).context("decoding album art")?.thumbnail(48, 48).to_rgb8();
    let pixels: Vec<Oklab> = img.pixels().map(|p| Oklab::from_srgb8(p.0)).collect();
    Ok(pick(&pixels))
}

fn fetch(url: &str) -> anyhow::Result<Vec<u8>> {
    let url = url.replace("https://open.spotify.com/image/", "https://i.scdn.co/image/");
    if let Some(path) = url.strip_prefix("file://") {
        return Ok(std::fs::read(percent_decode(path))?);
    }
    ensure!(url.starts_with("https://"), "unsupported art url {url}");
    let resp = ureq::get(&url).timeout(Duration::from_secs(6)).call()?;
    let mut buf = Vec::new();
    resp.into_reader().take(8 << 20).read_to_end(&mut buf)?; // cap at 8 MB
    Ok(buf)
}

/// file:// URIs escape spaces and other characters as %XX.
fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%'
            && i + 2 < b.len()
            && let Some(v) = std::str::from_utf8(&b[i + 1..i + 3]).ok().and_then(|h| u8::from_str_radix(h, 16).ok())
        {
            out.push(v);
            i += 3;
            continue;
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// k-means clustering in OKLab, then pick the 3 most characterful, distinct clusters.
pub fn pick(pixels: &[Oklab]) -> Vec<Oklch> {
    const K: usize = 6;
    if pixels.is_empty() {
        return DEFAULT.to_vec();
    }
    let nearest = |p: &Oklab, centers: &[Oklab]| -> (usize, f32) {
        centers
            .iter()
            .enumerate()
            .map(|(i, c)| (i, p.dist2(*c)))
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .unwrap_or((0, 0.0))
    };

    // Deterministic start: the average colour, then repeatedly the pixel farthest from all centres.
    let n = pixels.len() as f32;
    let mut centers = vec![Oklab {
        l: pixels.iter().map(|p| p.l).sum::<f32>() / n,
        a: pixels.iter().map(|p| p.a).sum::<f32>() / n,
        b: pixels.iter().map(|p| p.b).sum::<f32>() / n,
    }];
    while centers.len() < K {
        let far = pixels.iter().max_by(|a, b| nearest(a, &centers).1.total_cmp(&nearest(b, &centers).1));
        centers.push(*far.expect("pixels is not empty"));
    }

    let mut counts = [0usize; K];
    for _ in 0..12 {
        let mut sums = [(0.0f32, 0.0f32, 0.0f32); K];
        counts = [0; K];
        for p in pixels {
            let (i, _) = nearest(p, &centers);
            sums[i].0 += p.l;
            sums[i].1 += p.a;
            sums[i].2 += p.b;
            counts[i] += 1;
        }
        for (i, c) in centers.iter_mut().enumerate() {
            if counts[i] > 0 {
                let m = counts[i] as f32;
                *c = Oklab { l: sums[i].0 / m, a: sums[i].1 / m, b: sums[i].2 / m };
            }
        }
    }

    // Score: big areas and colourful clusters win; near-black / near-white backgrounds lose.
    let mut scored: Vec<(f32, Oklch)> = centers
        .iter()
        .zip(counts)
        .filter(|(_, count)| *count > 0)
        .map(|(c, count)| {
            let lch = c.to_lch();
            let mut score = (count as f32 / n).sqrt() * (0.03 + lch.c);
            if lch.l < 0.18 || lch.l > 0.92 {
                score *= 0.25;
            }
            (score, lch)
        })
        .collect();
    scored.sort_by(|a, b| b.0.total_cmp(&a.0));

    let mut chosen: Vec<Oklch> = Vec::new();
    for (_, c) in scored {
        let distinct = chosen.iter().all(|o| {
            let (x, y) = (o.to_lab(), c.to_lab());
            (x.a - y.a).hypot(x.b - y.b) > 0.08 // clearly different colours only
        });
        if distinct {
            chosen.push(c);
        }
        if chosen.len() == 3 {
            break;
        }
    }
    if chosen.iter().all(|c| c.c < 0.025) {
        return DEFAULT.to_vec(); // greyscale artwork: hue would be meaningless
    }
    while chosen.len() < 3 {
        let base = chosen[0];
        let step = 50.0 * chosen.len() as f32; // invent neighbours: ±50° hue
        chosen.push(Oklch { h: (base.h + step) % 360.0, ..base });
    }
    chosen
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_uris_are_decoded() {
        assert_eq!(percent_decode("/home/me/My%20Pictures/sky%C3%A9.jpg"), "/home/me/My Pictures/skyé.jpg");
        assert_eq!(percent_decode("/odd%2"), "/odd%2");
    }

    #[test]
    fn themes_have_three_distinct_hues() {
        for (name, p) in THEMES {
            assert!(theme(name).is_some());
            assert!((p[0].h - p[1].h).abs() > 5.0 && (p[1].h - p[2].h).abs() > 5.0, "{name}");
        }
        assert!(theme("nope").is_none());
    }

    #[test]
    fn picks_the_colourful_cluster_over_black_background() {
        let mut px = vec![Oklab::from_srgb8([5, 5, 5]); 800];
        px.extend(vec![Oklab::from_srgb8([220, 120, 20]); 150]); // orange
        px.extend(vec![Oklab::from_srgb8([30, 90, 200]); 50]); // blue
        let p = pick(&px);
        assert_eq!(p.len(), 3);
        assert!((40.0..80.0).contains(&p[0].h), "first hue should be orange, got {}", p[0].h);
    }

    #[test]
    fn greyscale_art_uses_default() {
        let px: Vec<Oklab> = (0..=255u8).map(|v| Oklab::from_srgb8([v, v, v])).collect();
        assert_eq!(pick(&px), DEFAULT.to_vec());
    }
}
