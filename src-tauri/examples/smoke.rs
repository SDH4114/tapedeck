//! Live check without the UI: fetch stations and play the first one.
//! cargo run --example smoke -- [tag | name:<query>] [seconds]

use std::sync::Arc;
use std::time::Duration;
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
    std::thread::sleep(Duration::from_secs(secs));
    player.stop();
    std::thread::sleep(Duration::from_millis(300));
    Ok(())
}
