//! Live check of the YouTube account: lists read with a browser's cookies,
//! search, and streaming one video. Needs the internet, yt-dlp and (for play)
//! an audio device. Prints titles only with `-v`, counts otherwise.
//! cargo run --example youtube -- list liked|music|later|playlists|mixes|subs|search:<q>|ch:<id>|pl:<id> [browser pref] [bin dir] [-v]
//! cargo run --example youtube -- play <video id> [secs] [browser pref] [bin dir]
//! cargo run --example youtube -- ahead <video id> [secs] [browser pref] [bin dir]  (resolved 10 s before playing)
//! cargo run --example youtube -- soak <video id> [secs] [browser pref] [bin dir]  (plays at 3x, prints every status change)
//! The browser pref is "auto" (default), "none" or a --cookies-from-browser value.
//! The bin dir defaults to the app's own: ~/Library/Application Support/com.amikolabs.tapedeck/bin

use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tapedeck_lib::browsers;
use tapedeck_lib::player::{PlayerHandle, PlayerState};
use tapedeck_lib::shelf::{Episode, ShowKind};
use tapedeck_lib::youtube::{Resolver, Tools};
use tapedeck_lib::ytlist::{self, Item, Source};

/// Shows the player's warnings (why a video is tried again).
struct Warnings;

impl log::Log for Warnings {
    fn enabled(&self, m: &log::Metadata) -> bool {
        m.level() <= log::Level::Warn
    }
    fn log(&self, r: &log::Record) {
        if self.enabled(r.metadata()) {
            println!("  ! {}", r.args());
        }
    }
    fn flush(&self) {}
}

fn main() -> anyhow::Result<()> {
    let _ = log::set_logger(&Warnings).map(|()| log::set_max_level(log::LevelFilter::Warn));
    let args: Vec<String> = std::env::args().skip(1).collect();
    let verbose = args.iter().any(|a| a == "-v");
    let args: Vec<&String> = args.iter().filter(|a| *a != "-v").collect();
    let home = PathBuf::from(std::env::var("HOME")?);
    let cmd = args.first().map_or("list", |s| s.as_str());
    let what = args.get(1).map_or("liked", |s| s.as_str());
    let (pref_at, bin_at) = if cmd != "list" { (3, 4) } else { (2, 3) };
    let pref = args.get(pref_at).map_or("auto", |s| s.as_str());
    let bin = args.get(bin_at).map_or_else(
        || home.join("Library/Application Support/com.amikolabs.tapedeck/bin"),
        PathBuf::from,
    );
    let cookies = browsers::resolve(pref, &home);
    let tools = Tools::find(&bin);
    println!(
        "yt-dlp: {:?} (slow: {}), cookies: {}",
        tools.ytdlp,
        tools.slow,
        cookies
            .as_deref()
            .map_or("none", |c| c.split(':').next().unwrap_or(c))
    );

    match cmd {
        "list" => {
            let source = match what {
                "liked" => Source::Liked,
                "music" => Source::LikedMusic,
                "later" => Source::WatchLater,
                "playlists" => Source::Playlists,
                "mixes" => Source::Mixes,
                "subs" => Source::Subscriptions,
                q if q.starts_with("ch:") => Source::Channel(q[3..].to_string()),
                q if q.starts_with("pl:") => Source::Playlist(q[3..].to_string()),
                q => Source::Search(q.strip_prefix("search:").unwrap_or(q).to_string()),
            };
            let started = Instant::now();
            let items = ytlist::list(&tools, cookies.as_deref(), &source, 0)?.items;
            let videos = items
                .iter()
                .filter(|i| matches!(i, Item::Video { .. }))
                .count();
            let live = items
                .iter()
                .filter(|i| matches!(i, Item::Video { live: true, .. }))
                .count();
            println!(
                "{} items ({videos} videos, {live} live, {} folders) in {:.1}s",
                items.len(),
                items.len() - videos,
                started.elapsed().as_secs_f32()
            );
            if verbose {
                for item in items.iter().take(5) {
                    match item {
                        Item::Video { episode, live } => println!(
                            "  {} — {} ({:?}s){}",
                            episode.title,
                            episode.show_title,
                            episode.duration_secs,
                            if *live { " LIVE" } else { "" }
                        ),
                        Item::Folder { title, source, .. } => println!("  [{title}] {source:?}"),
                    }
                }
            }
        }
        "play" | "ahead" | "soak" => {
            let secs: u64 = args.get(2).and_then(|s| s.parse().ok()).unwrap_or(20);
            Resolver::configure(bin.clone(), cookies);
            // LINKS=<file> keeps addresses between runs, as the app does.
            if let Ok(file) = std::env::var("LINKS") {
                let now = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)?
                    .as_secs();
                Resolver::global().remember_in(file.into(), now);
            }
            if cmd == "ahead" {
                Resolver::global().prefetch(&[what.to_string()]);
                std::thread::sleep(Duration::from_secs(10));
            }
            let episode = Episode {
                id: format!("yt|{what}"),
                show_id: "yt:check".into(),
                show_title: "YouTube".into(),
                kind: ShowKind::Youtube,
                title: what.to_string(),
                url: format!("yt:{what}"),
                artwork: String::new(),
                duration_secs: None,
                published: None,
                position_secs: 0.0,
                done: false,
            };
            let player = PlayerHandle::spawn(0.4, Arc::new(|_: PlayerState| {}));
            let started = Instant::now();
            player.play_episode(episode, 0.0);
            while player.state().position_secs <= 0.0 && started.elapsed().as_secs() < 30 {
                std::thread::sleep(Duration::from_millis(50));
            }
            println!("sound after {:.1}s", started.elapsed().as_secs_f32());
            if cmd == "soak" {
                player.set_speed(3.0);
                let mut last = String::new();
                while started.elapsed().as_secs() < secs {
                    std::thread::sleep(Duration::from_millis(50));
                    let s = player.state();
                    let now = format!("{:?} ended={}", s.status, s.ended);
                    if now != last {
                        println!(
                            "{:>5.1}s {now} at {:.0} of {:?}",
                            started.elapsed().as_secs_f32(),
                            s.position_secs,
                            s.duration_secs
                        );
                        last = now;
                    }
                }
                println!("stopped at {:.0}", player.state().position_secs);
                return Ok(());
            }
            for i in 0..secs {
                std::thread::sleep(Duration::from_secs(1));
                if i == secs / 2 {
                    // Far seeks must not read the file up to there.
                    let len = player.state().duration_secs.unwrap_or(90.0);
                    for part in [0.66, 0.1, 0.9, 0.5] {
                        let to = len * part;
                        let asked = Instant::now();
                        player.seek(to);
                        while !(to + 0.05..to + 5.0).contains(&player.state().position_secs)
                            && asked.elapsed().as_secs() < 30
                        {
                            std::thread::sleep(Duration::from_millis(50));
                        }
                        println!(
                            "seek to {to:.0} s: sound after {:.1}s",
                            asked.elapsed().as_secs_f32()
                        );
                    }
                    // A speed change opens the file again at the same spot.
                    let before = player.state().position_secs;
                    player.set_speed(1.5);
                    std::thread::sleep(Duration::from_secs(4));
                    let s = player.state();
                    println!(
                        "4 s at 1.5x moved by {:.1}s ({:?})",
                        s.position_secs - before,
                        s.status
                    );
                }
                let s = player.state();
                println!(
                    "{:>5.1}s {:?} pos {:.1}s of {:?} {}",
                    started.elapsed().as_secs_f32(),
                    s.status,
                    s.position_secs,
                    s.duration_secs.map(|d| d.round()),
                    s.error.unwrap_or_default()
                );
            }
            player.stop();
        }
        other => anyhow::bail!("unknown command {other}"),
    }
    Ok(())
}
