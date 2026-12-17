//! Live check of GitHub updates.
//! cargo run --example update -- check
//! cargo run --example update -- install <some/Tapedeck.app>
//!     installs the latest release over that bundle (any version, for testing)

use tapedeck_lib::update;

fn main() -> anyhow::Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let r = update::latest(update::APP_REPO)?;
    println!(
        "latest {} (newer than {}: {}), zip {:?}, sha {:?}",
        r.version,
        env!("CARGO_PKG_VERSION"),
        update::is_newer(&r.version, env!("CARGO_PKG_VERSION")),
        r.zip_url,
        r.zip_sha256
    );
    let y = update::latest(update::YTDLP_REPO)?;
    println!("yt-dlp latest {}", y.version);
    if args.first().map(String::as_str) == Some("install") {
        let target = std::path::PathBuf::from(args.get(1).expect("target .app"));
        let work = std::env::temp_dir().join("tapedeck-update-test");
        update::install(&r, &target, &work, |p| {
            if p >= 1.0 {
                println!("downloaded")
            }
        })?;
        println!("installed into {}", target.display());
    }
    Ok(())
}
