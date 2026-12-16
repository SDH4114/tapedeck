//! Media keys and the Now Playing widget in Control Center (MPRemoteCommandCenter
//! via souvlaki). Must be created and updated on the main thread.

use crate::player::{PlayerHandle, PlayerState, Status};
use souvlaki::{MediaControlEvent, MediaControls, MediaMetadata, MediaPlayback, PlatformConfig};
use std::sync::Mutex;

pub struct Media(Mutex<Option<MediaControls>>);

impl Media {
    /// `fallback` gives the station to start when nothing has played yet.
    pub fn new(
        player: PlayerHandle,
        fallback: impl Fn() -> Option<crate::radio::Station> + Send + 'static,
    ) -> Self {
        let config = PlatformConfig {
            display_name: "Tapedeck",
            dbus_name: "tapedeck",
            hwnd: None,
        };
        let controls = MediaControls::new(config).ok().and_then(|mut c| {
            c.attach(move |event| match event {
                MediaControlEvent::Toggle => player.toggle(fallback()),
                MediaControlEvent::Play => {
                    if !matches!(player.state().status, Status::Playing | Status::Connecting) {
                        player.toggle(fallback());
                    }
                }
                MediaControlEvent::Pause | MediaControlEvent::Stop => player.stop(),
                _ => {}
            })
            .ok()?;
            Some(c)
        });
        if controls.is_none() {
            log::warn!("media controls unavailable");
        }
        Self(Mutex::new(controls))
    }

    pub fn update(&self, state: &PlayerState) {
        let mut guard = self.0.lock().unwrap();
        let Some(c) = guard.as_mut() else { return };
        let station = state.station.as_ref().map(|s| s.name.as_str());
        let cover = state
            .station
            .as_ref()
            .map(|s| s.favicon.as_str())
            .filter(|f| f.starts_with("http"));
        let _ = c.set_metadata(MediaMetadata {
            title: state.title.as_deref().or(station),
            artist: station.filter(|_| state.title.is_some()),
            album: None,
            cover_url: cover,
            duration: None,
        });
        let playback = match state.status {
            Status::Playing | Status::Connecting => MediaPlayback::Playing { progress: None },
            Status::Stopped | Status::Error => MediaPlayback::Paused { progress: None },
        };
        let _ = c.set_playback(playback);
    }
}
