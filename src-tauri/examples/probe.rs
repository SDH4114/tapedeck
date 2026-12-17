//! Live check of a user's own station link (stream, .m3u or .pls).
//! cargo run --example probe -- <url>...

fn main() {
    for url in std::env::args().skip(1) {
        match tapedeck_lib::radio::probe_stream(&url) {
            Ok(p) => println!("ok   {url}\n  -> {} {} {}k", p.url, p.codec, p.bitrate),
            Err(e) => println!("err  {url}\n  -> {e}"),
        }
    }
}
