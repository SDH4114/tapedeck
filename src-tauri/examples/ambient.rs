//! Listen to the procedural ambient sounds, or print their loudness.
//! cargo run --release --example ambient -- stats   (loudness and CPU cost)
//! cargo run --example ambient -- rain [seconds]
//! cargo run --example ambient -- chime

use std::time::Duration;
use tapedeck_lib::ambient::{AmbientControls, AmbientMix, Chime, ChimeKind, SAMPLE_RATE, SOUNDS};

fn main() -> anyhow::Result<()> {
    let mut args = std::env::args().skip(1);
    let what = args.next().unwrap_or_else(|| "stats".into());
    let secs: u64 = args.next().and_then(|s| s.parse().ok()).unwrap_or(10);

    if what == "stats" {
        for s in SOUNDS {
            let controls = AmbientControls::new();
            controls.master.set(1.0);
            controls.set_level(s.id, 1.0);
            let n = SAMPLE_RATE as usize * 2 * 20;
            let samples: Vec<f32> = AmbientMix::new(&controls).take(n).skip(n / 10).collect();
            let rms = (samples.iter().map(|x| x * x).sum::<f32>() / samples.len() as f32).sqrt();
            let peak = samples.iter().fold(0.0f32, |m, x| m.max(x.abs()));
            println!(
                "{:>6}: rms {rms:.3}  peak {peak:.3}  ({:.1} dBFS rms)",
                s.id,
                20.0 * rms.log10()
            );
        }
        let controls = AmbientControls::new();
        controls.master.set(1.0);
        for s in SOUNDS {
            controls.set_level(s.id, 1.0);
        }
        let secs = 60;
        let start = std::time::Instant::now();
        let n = AmbientMix::new(&controls)
            .take(SAMPLE_RATE as usize * 2 * secs)
            .count();
        let took = start.elapsed().as_secs_f64();
        println!(
            "all {} sounds: {n} samples, {secs} s of audio in {took:.2} s ({:.1}% of one core)",
            SOUNDS.len(),
            took / secs as f64 * 100.0
        );
        return Ok(());
    }

    let mut sink = rodio::DeviceSinkBuilder::open_default_sink()?;
    sink.log_on_drop(false);
    if what == "chime" {
        sink.mixer().add(Chime::new(ChimeKind::BreakStarts));
        std::thread::sleep(Duration::from_millis(2500));
        sink.mixer().add(Chime::new(ChimeKind::FocusStarts));
        std::thread::sleep(Duration::from_millis(2500));
        return Ok(());
    }
    let controls = AmbientControls::new();
    controls.master.set(0.6);
    for id in what.split(',') {
        controls.set_level(id, 1.0);
    }
    sink.mixer().add(AmbientMix::new(&controls));
    std::thread::sleep(Duration::from_secs(secs));
    Ok(())
}
