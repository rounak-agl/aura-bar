//! Asks Spotify (over D-Bus, using the standard MPRIS interface) whether it is
//! playing, what the track is called and where its album art lives.

use std::collections::HashMap;
use std::sync::mpsc::Sender;
use std::thread::sleep;
use std::time::Duration;

use zbus::blocking::{Connection, Proxy};
use zbus::zvariant::OwnedValue;

use crate::color::Oklch;
use crate::palette;

pub enum Event {
    Status { playing: bool, title: String },
    Palette(Vec<Oklch>),
}

pub fn spawn(tx: Sender<Event>) {
    std::thread::Builder::new()
        .name("mpris".into())
        .spawn(move || run(tx))
        .expect("failed to start mpris thread");
}

struct Snapshot {
    playing: bool,
    title: String,
    art_url: Option<String>,
}

fn connect() -> zbus::Result<Connection> {
    // AURA_DBUS_ADDRESS lets a nested test GNOME session still reach the real Spotify.
    match std::env::var("AURA_DBUS_ADDRESS") {
        Ok(addr) => zbus::blocking::connection::Builder::address(addr.as_str())?.build(),
        Err(_) => Connection::session(),
    }
}

fn read(conn: &Connection) -> Option<Snapshot> {
    let player = Proxy::new(conn, "org.mpris.MediaPlayer2.spotify", "/org/mpris/MediaPlayer2", "org.mpris.MediaPlayer2.Player").ok()?;
    let status: String = player.get_property("PlaybackStatus").ok()?;
    let meta: HashMap<String, OwnedValue> = player.get_property("Metadata").unwrap_or_default();
    let text = |key: &str| meta.get(key).and_then(|v| <&str>::try_from(&**v).ok()).map(str::to_owned);
    Some(Snapshot {
        playing: status == "Playing",
        title: text("xesam:title").unwrap_or_default(),
        art_url: text("mpris:artUrl").filter(|u| !u.is_empty()),
    })
}

fn run(tx: Sender<Event>) {
    let mut last_status: Option<(bool, String)> = None;
    let mut last_art: Option<String> = None;
    loop {
        let conn = match connect() {
            Ok(c) => c,
            Err(e) => {
                eprintln!("aura-helper: D-Bus unavailable: {e}");
                sleep(Duration::from_secs(5));
                continue;
            }
        };
        loop {
            // Spotify not running counts as "not playing".
            let snap = read(&conn).unwrap_or(Snapshot { playing: false, title: String::new(), art_url: None });

            let status = (snap.playing, snap.title.clone());
            if last_status.as_ref() != Some(&status) {
                last_status = Some(status);
                if tx.send(Event::Status { playing: snap.playing, title: snap.title }).is_err() {
                    return;
                }
            }

            if snap.art_url.is_some() && snap.art_url != last_art {
                last_art = snap.art_url.clone();
                let url = last_art.as_deref().unwrap_or_default();
                match palette::from_url(url) {
                    Ok(p) => {
                        if tx.send(Event::Palette(p)).is_err() {
                            return;
                        }
                    }
                    Err(e) => eprintln!("aura-helper: no palette from album art: {e:#}"),
                }
            }
            sleep(Duration::from_millis(400));
        }
    }
}
