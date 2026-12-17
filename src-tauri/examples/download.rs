//! Live check of the YouTube audio download, with the app's own yt-dlp.
//! cargo run --example download -- install <bin dir>
//! cargo run --release --example download -- <youtube url> <dir> [compact] [bin dir]

use std::path::PathBuf;
use tapedeck_lib::youtube::{self, Tools};

fn main() -> anyhow::Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().map(String::as_str) == Some("install") {
        let bin = PathBuf::from(args.get(1).expect("bin dir"));
        let path = youtube::install(&bin, |p| {
            if ((p * 100.0) as u32).is_multiple_of(10) {
                println!("install {:.0}%", p * 100.0)
            }
        })?;
        let tools = Tools::find(&bin);
        println!("{} version {:?}", path.display(), tools.version());
        return Ok(());
    }
    let url = args.first().expect("url");
    let dir = args.get(1).expect("dir");
    let compact = args.get(2).map(String::as_str) == Some("compact");
    let bin = PathBuf::from(args.get(3).map(String::as_str).unwrap_or("/nonexistent"));
    let tools = Tools::find(&bin);
    println!("tools: {tools:?} version {:?}", tools.version());
    let done = youtube::download(url, dir.as_ref(), compact, &tools, |stage, p| {
        println!("{stage:?} {:.0}%", p * 100.0)
    })?;
    let size = std::fs::metadata(&done.filepath)?.len();
    println!("{done:?}\nsize: {size} bytes");
    Ok(())
}
