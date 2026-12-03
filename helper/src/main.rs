//! aura-helper: listens to Spotify and prints one colour frame per line (JSON, ~30/s)
//! for the Aura Bar GNOME extension. `--preview` draws the bar in your terminal instead.

mod audio;
mod color;
mod engine;
mod mpris;
mod palette;

use std::io::{self, Write};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};

use engine::{Engine, Frame, Inputs, Mode};

const USAGE: &str = "usage: aura-helper [--mode study|flow|vibe] [--static] [--no-lift] [--preview]
  --mode     how lively the colours are (default: ~/.config/aura-bar/mode, else flow)
  --static   no motion: album colours only (used when GNOME's animations are off)
  --no-lift  don't lift the colours when a song gets louder (chorus, drop)
  --preview  draw the bar in the terminal instead of printing JSON";

struct Args {
    mode: Mode,
    still: bool,
    lift: bool,
    preview: bool,
}

fn die(msg: &str) -> ! {
    eprintln!("aura-helper: {msg}\n{USAGE}");
    std::process::exit(2);
}

fn mode_from_config() -> Option<Mode> {
    let dir = std::env::var("XDG_CONFIG_HOME")
        .map(std::path::PathBuf::from)
        .or_else(|_| std::env::var("HOME").map(|h| std::path::Path::new(&h).join(".config")))
        .ok()?;
    Mode::parse(&std::fs::read_to_string(dir.join("aura-bar/mode")).ok()?)
}

fn parse_args() -> Args {
    let mut args = Args { mode: mode_from_config().unwrap_or(Mode::Flow), still: false, lift: true, preview: false };
    let mut it = std::env::args().skip(1);
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "--mode" => args.mode = it.next().as_deref().and_then(Mode::parse).unwrap_or_else(|| die("--mode needs study, flow or vibe")),
            "--static" => args.still = true,
            "--no-lift" => args.lift = false,
            "--preview" => args.preview = true,
            "-h" | "--help" => {
                println!("{USAGE}");
                std::process::exit(0);
            }
            other => die(&format!("unknown argument {other}")),
        }
    }
    args
}

fn main() {
    let args = parse_args();
    let playing = Arc::new(AtomicBool::new(false));
    let (mpris_tx, mpris_rx) = mpsc::channel();
    let (audio_tx, audio_rx) = mpsc::channel();
    mpris::spawn(mpris_tx);
    audio::spawn(audio_tx, Arc::clone(&playing));

    let mut engine = Engine::new(args.mode, args.still).with_lift(args.lift);
    let mut inputs = Inputs::default();
    let mut title = String::new();
    let mut last_tick = Instant::now();
    let mut last_sound = Instant::now();
    let mut idle_reported = false;
    let mut out = io::stdout().lock();

    loop {
        let now = Instant::now();
        for event in mpris_rx.try_iter() {
            match event {
                mpris::Event::Status { playing: p, title: t } => {
                    inputs.playing = p;
                    playing.store(p, Ordering::Relaxed);
                    title = t;
                }
                mpris::Event::Palette(colours) => engine.set_palette(&colours),
            }
        }
        // ~3 audio frames arrive per tick: keep the latest values, but don't miss an onset.
        inputs.onset = false;
        inputs.bands = [0.0; audio::BANDS];
        for f in audio_rx.try_iter() {
            // Several audio frames per tick: keep each band's strongest moment so short hits aren't lost.
            for (b, v) in inputs.bands.iter_mut().zip(f.bands) {
                *b = b.max(v);
            }
            inputs.loud = f.loud;
            inputs.centroid_hz = f.centroid_hz;
            inputs.major = f.major;
            inputs.onset |= f.onset;
            if !f.silent {
                last_sound = now;
            }
        }
        // Short gaps between tracks shouldn't blink the bar off.
        inputs.silent = last_sound.elapsed() > Duration::from_millis(1500);

        let dt = (now - last_tick).as_secs_f32().min(0.25);
        last_tick = now;
        let frame = engine.tick(dt, &inputs);

        let written = if frame.visible() {
            idle_reported = false;
            if args.preview { draw_preview(&mut out, &frame, &title) } else { write_json(&mut out, &frame) }
        } else if !idle_reported {
            idle_reported = true; // one final "off" frame, then silence until music returns
            if args.preview { draw_preview(&mut out, &frame, "(paused)") } else { write_json(&mut out, &frame) }
        } else {
            Ok(())
        };
        if written.is_err() {
            return; // whoever reads our output has gone away (e.g. extension disabled)
        }

        let period = if frame.visible() || inputs.playing { Duration::from_millis(33) } else { Duration::from_millis(250) };
        std::thread::sleep(period.saturating_sub(now.elapsed()));
    }
}

fn write_json(out: &mut impl Write, frame: &Frame) -> io::Result<()> {
    serde_json::to_writer(&mut *out, frame)?;
    out.write_all(b"\n")?;
    out.flush()
}

/// Paint the bar with 24-bit colour blocks, blended over a dark panel like the real one.
fn draw_preview(out: &mut impl Write, frame: &Frame, title: &str) -> io::Result<()> {
    const WIDTH: usize = 64;
    const BACKDROP: [f32; 3] = [0.07, 0.07, 0.09];
    let mut line = String::from("\r");
    for i in 0..WIDTH {
        let c = frame.sample(i as f32 / (WIDTH - 1) as f32);
        let px: [u8; 3] = std::array::from_fn(|k| ((BACKDROP[k] + (c[k] - BACKDROP[k]) * frame.op) * 255.0).round() as u8);
        line += &format!("\x1b[48;2;{};{};{}m ", px[0], px[1], px[2]);
    }
    let short: String = title.chars().take(30).collect();
    line += &format!("\x1b[0m op {:.2} beat {:.2} lift {:.2}  {short:<30}", frame.op, frame.p, frame.lift);
    out.write_all(line.as_bytes())?;
    out.flush()
}
