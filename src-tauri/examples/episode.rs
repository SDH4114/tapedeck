//! Live check of episode playback: search, list, play from a position, skip,
//! pause and resume. Needs the internet and an audio device.
//! cargo run --example episode -- podcast "lex fridman" [start_secs]
//! cargo run --example episode -- book sherlock [start_secs]
//! cargo run --example episode -- file /path/to/audio.m4a [start_secs]

use std::sync::Arc;
use std::time::Duration;
use tapedeck_lib::player::{PlayerHandle, PlayerState};
use tapedeck_lib::shelf::{self, Episode, ShowKind};

fn main() -> anyhow::Result<()> {
    let mut args = std::env::args().skip(1);
    let kind = args.next().unwrap_or_else(|| "podcast".into());
    let what = args.next().unwrap_or_else(|| "lex fridman".into());
    let start: f64 = args.next().and_then(|s| s.parse().ok()).unwrap_or(600.0);

    let episode = match kind.as_str() {
        "file" => Episode {
            id: "file".into(),
            show_id: "file".into(),
            show_title: "Local".into(),
            kind: ShowKind::Download,
            title: what.clone(),
            url: what.clone(),
            artwork: String::new(),
            duration_secs: None,
            published: None,
            position_secs: 0.0,
            done: false,
        },
        _ => {
            let shows = if kind == "book" {
                shelf::search_books(&what)?
            } else {
                shelf::search_podcasts(&what)?
            };
            let show = shows
                .first()
                .ok_or_else(|| anyhow::anyhow!("nothing found"))?;
            println!("show: {} — {} ({})", show.title, show.author, show.feed);
            let eps = shelf::episodes(show)?;
            println!(
                "{} episodes; first: {:?}",
                eps.len(),
                eps.first().map(|e| &e.title)
            );
            eps.into_iter()
                .next()
                .ok_or_else(|| anyhow::anyhow!("no episodes"))?
        }
    };
    println!("url: {}", episode.url);

    let player = PlayerHandle::spawn(0.5, Arc::new(|_: PlayerState| {}));
    let show = |label: &str| {
        let s = player.state();
        println!(
            "{label:>8}: {:?} pos {:.1}s of {:?} {}",
            s.status,
            s.position_secs,
            s.duration_secs.map(|d| d.round()),
            s.error.unwrap_or_default()
        );
    };
    player.play_episode(episode, start);
    for _ in 0..8 {
        std::thread::sleep(Duration::from_secs(1));
        show("play");
    }
    player.skip(30.0);
    for _ in 0..4 {
        std::thread::sleep(Duration::from_secs(1));
        show("+30s");
    }
    player.pause();
    std::thread::sleep(Duration::from_secs(1));
    show("pause");
    player.toggle(None);
    for _ in 0..4 {
        std::thread::sleep(Duration::from_secs(1));
        show("resume");
    }
    player.stop();
    std::thread::sleep(Duration::from_millis(300));
    show("stop");
    Ok(())
}
