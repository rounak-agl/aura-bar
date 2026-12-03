//! `--replay`: drive the colour engine from scripted or recorded measurements
//! instead of Spotify. Reads one JSON object per line on stdin and prints the
//! frame the extension would receive, with its time `t`. Runs as fast as it can.
//!
//! Every field is optional, e.g.
//!   {"dt": 0.0333, "loud": 0.8, "onset": true, "bands": [1,0.3,0,0,0,0,0.2,0.4]}
//!   {"palette": "sunset", "new_song": true}
//! `palette` is a theme name or an image path/URL (album art, a wallpaper).

use std::io::{self, BufRead, Write};

use serde::{Deserialize, Serialize};

use crate::audio::BANDS;
use crate::engine::{Engine, Frame, Inputs};
use crate::palette;

#[derive(Deserialize)]
#[serde(default)]
struct Line {
    /// Seconds since the previous line.
    dt: f32,
    playing: bool,
    silent: bool,
    loud: f32,
    centroid_hz: f32,
    onset: bool,
    major: Option<bool>,
    bands: [f32; BANDS],
    palette: Option<String>,
    new_song: bool,
}

impl Default for Line {
    fn default() -> Line {
        Line {
            dt: 1.0 / 30.0,
            playing: true,
            silent: false,
            loud: 0.0,
            centroid_hz: 1500.0,
            onset: false,
            major: None,
            bands: [0.0; BANDS],
            palette: None,
            new_song: false,
        }
    }
}

#[derive(Serialize)]
struct Timed<'a> {
    t: f32,
    #[serde(flatten)]
    frame: &'a Frame,
}

fn colours(spec: &str) -> [crate::color::Oklch; 3] {
    palette::theme(spec).unwrap_or_else(|| {
        let uri = if spec.starts_with('/') { format!("file://{spec}") } else { spec.to_string() };
        palette::from_url_or_default(&uri)
    })
}

pub fn run(engine: &mut Engine) -> anyhow::Result<()> {
    let mut out = io::stdout().lock();
    let mut t = 0.0;
    for line in io::stdin().lock().lines() {
        let line = line?;
        if line.trim().is_empty() {
            continue;
        }
        let l: Line = serde_json::from_str(&line)?;
        match (&l.palette, l.new_song) {
            (Some(p), true) => engine.new_song(Some(&colours(p))),
            (Some(p), false) => engine.set_palette(&colours(p)),
            (None, true) => engine.new_song(None),
            (None, false) => {}
        }
        let inputs = Inputs {
            playing: l.playing,
            silent: l.silent,
            loud: l.loud,
            centroid_hz: l.centroid_hz,
            onset: l.onset,
            major: l.major,
            bands: l.bands,
        };
        t += l.dt;
        let frame = engine.tick(l.dt, &inputs);
        serde_json::to_writer(&mut out, &Timed { t, frame: &frame })?;
        out.write_all(b"\n")?;
    }
    out.flush()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lines_default_sensibly() {
        let l: Line = serde_json::from_str(r#"{"loud": 0.5}"#).unwrap();
        assert!(l.playing && (l.dt - 1.0 / 30.0).abs() < 1e-6 && l.loud == 0.5);
    }
}
