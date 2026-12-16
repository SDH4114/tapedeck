//! Live check without the UI: fetch stations, play the first one and print
//! the spectrum every second. Halfway through, the "Бас" EQ preset is applied.
//! cargo run --example smoke -- [tag | name:<query>] [seconds]

use std::sync::Arc;
use std::time::Duration;
use tapedeck_lib::analyzer::Analyzer;
use tapedeck_lib::eq::{self, EqSettings};
use tapedeck_lib::player::PlayerHandle;
use tapedeck_lib::radio;

fn main() -> anyhow::Result<()> {
    let mut args = std::env::args().skip(1);
    let what = args.next().unwrap_or_else(|| "lofi".into());
    let secs: u64 = args.next().and_then(|s| s.parse().ok()).unwrap_or(12);

    let stations = match what.strip_prefix("name:") {
        Some(q) => radio::by_name(q)?,
        None => radio::by_tag(&what)?,
    };
    println!("{} stations for '{what}'", stations.len());
    for s in stations.iter().take(5) {
        println!("  {} [{} {}k] {}", s.name, s.codec, s.bitrate, s.url);
    }
    let first = stations
        .first()
        .cloned()
        .ok_or_else(|| anyhow::anyhow!("no stations"))?;

    let player = PlayerHandle::spawn(
        0.3,
        Arc::new(|s| {
            println!(
                "state: {:?} title={:?} err={:?}",
                s.status, s.title, s.error
            )
        }),
    );
    player.play(first);
    let mut analyzer = Analyzer::new(player.taps());
    for sec in 0..secs {
        std::thread::sleep(Duration::from_secs(1));
        if sec == secs / 2 {
            let bass = eq::PRESETS
                .iter()
                .find(|p| p.id == "bass")
                .expect("bass preset");
            player.eq().set(EqSettings {
                bands_db: bass.bands_db,
                ..EqSettings::default()
            });
            println!("eq: {}", bass.label);
        }
        let bars: String = analyzer
            .frame()
            .iter()
            .map(|v| [' ', '▁', '▂', '▃', '▄', '▅', '▆', '▇', '█'][(v * 8.0).round() as usize])
            .collect();
        println!("{sec:>3}s |{bars}|");
    }
    player.stop();
    std::thread::sleep(Duration::from_millis(300));
    Ok(())
}
