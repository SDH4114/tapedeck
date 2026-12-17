//! Checks of local files without the UI.
//! cargo run --example local -- chapters <file>      chapter marks (M4B, MP4, MP3)
//! cargo run --example local -- tags <file>          title, artist, album, length
//! cargo run --example local -- scan <dir>           music index of a folder
//! cargo run --example local -- book <file or dir>   a local audiobook and its chapters
//! cargo run --example local -- speed <file> <x> [trim] [secs]
//!     plays at a speed and prints how far the position moved per second of wall time
//! cargo run --release --example local -- switch <file> 1,2,0.75,3 [secs]
//!     changes the speed mid-play and prints the rate each second

use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tapedeck_lib::player::{PlayerHandle, PlayerState, Status};
use tapedeck_lib::shelf::{Episode, ShowKind};
use tapedeck_lib::{chapters, local};

fn main() -> anyhow::Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let cmd = args.first().map(String::as_str).unwrap_or("");
    let path = args.get(1).cloned().unwrap_or_default();
    match cmd {
        "chapters" => {
            let mut f = std::fs::File::open(&path)?;
            for c in chapters::read(&mut f)? {
                println!("{:>9.3}s  {}", c.start_secs, c.title);
            }
        }
        "tags" => println!("{:?}", local::read_tags(Path::new(&path))?),
        "scan" => {
            let t = Instant::now();
            let (index, _) = local::rescan(&[path.into()], &Default::default());
            for tr in &index.tracks {
                println!(
                    "{} | {} | {} | #{:?} | {:?}s",
                    tr.artist, tr.album, tr.title, tr.track_no, tr.duration_secs
                );
            }
            println!("{} tracks in {:?}", index.tracks.len(), t.elapsed());
            let t = Instant::now();
            let (_, changed) = local::rescan(
                &[args[1].clone().into()],
                &local::rescan(&[args[1].clone().into()], &Default::default()).0,
            );
            println!("rescan unchanged={} in {:?}", !changed, t.elapsed());
        }
        "book" => {
            let show = local::book_show(Path::new(&path))?;
            println!("{show:?}");
            for e in local::book_episodes(&show)? {
                println!("  {} | {} | {:?}", e.id, e.title, e.duration_secs);
            }
        }
        "speed" => {
            let speed: f32 = args.get(2).and_then(|s| s.parse().ok()).unwrap_or(1.5);
            let trim = args.get(3).is_some_and(|s| s == "trim");
            let secs: u64 = args.get(4).and_then(|s| s.parse().ok()).unwrap_or(8);
            let player = PlayerHandle::spawn(0.4, Arc::new(|_: PlayerState| {}));
            player.set_speed(speed);
            player.set_trim_silence(trim);
            player.play_episode(
                Episode {
                    id: "x".into(),
                    show_id: "x".into(),
                    show_title: "x".into(),
                    kind: ShowKind::Download,
                    title: path.clone(),
                    url: path.clone(),
                    artwork: String::new(),
                    duration_secs: None,
                    published: None,
                    position_secs: 0.0,
                    done: false,
                },
                0.0,
            );
            while player.state().status != Status::Playing {
                std::thread::sleep(Duration::from_millis(20));
            }
            let (t0, p0) = (Instant::now(), player.state().position_secs);
            std::thread::sleep(Duration::from_secs(secs));
            let s = player.state();
            let rate = (s.position_secs - p0) / t0.elapsed().as_secs_f64();
            println!(
                "speed {speed} trim {trim}: {:.2}s of file per second, chapters {}",
                rate,
                s.chapters.len()
            );
        }
        "switch" => {
            // Speeds changed mid-play, e.g. "1,2,0.75,3": file seconds per second, each second.
            let speeds: Vec<f32> = args
                .get(2)
                .map_or("1,2,0.75,3", String::as_str)
                .split(',')
                .filter_map(|v| v.parse().ok())
                .collect();
            let hold: u64 = args.get(3).and_then(|s| s.parse().ok()).unwrap_or(4);
            let player = PlayerHandle::spawn(0.4, Arc::new(|_: PlayerState| {}));
            player.set_speed(speeds[0]);
            player.play_episode(
                Episode {
                    id: "x".into(),
                    show_id: "x".into(),
                    show_title: "x".into(),
                    kind: ShowKind::Download,
                    title: path.clone(),
                    url: path.clone(),
                    artwork: String::new(),
                    duration_secs: None,
                    published: None,
                    position_secs: 0.0,
                    done: false,
                },
                0.0,
            );
            while player.state().status != Status::Playing {
                std::thread::sleep(Duration::from_millis(20));
            }
            for (i, &speed) in speeds.iter().enumerate() {
                if i > 0 {
                    player.set_speed(speed);
                }
                let mut rates = Vec::new();
                for _ in 0..hold {
                    let (t0, p0) = (Instant::now(), player.state().position_secs);
                    std::thread::sleep(Duration::from_secs(1));
                    let p1 = player.state().position_secs;
                    rates.push(format!("{:.2}", (p1 - p0) / t0.elapsed().as_secs_f64()));
                }
                println!(
                    "set {speed}: per second {} (at {:.1}s)",
                    rates.join(" "),
                    player.state().position_secs
                );
            }
        }
        _ => eprintln!("see the comment at the top of examples/local.rs"),
    }
    Ok(())
}
