//! Media keys and the Now Playing widget in Control Center (MPRemoteCommandCenter
//! via souvlaki). Must be created and updated on the main thread.

use crate::player::{PlayerState, Status};
use souvlaki::{
    MediaControlEvent, MediaControls, MediaMetadata, MediaPlayback, MediaPosition, PlatformConfig,
};
use std::sync::Mutex;
use std::time::Duration;

pub use souvlaki::MediaControlEvent as Event;

/// Controls plus what was last sent as metadata: souvlaki fetches the cover
/// again on every metadata call, and the position changes twice a second.
pub struct Media(Mutex<(Option<MediaControls>, String)>);

impl Media {
    /// `on_event` gets every key press and Control Center action.
    pub fn new(on_event: impl Fn(MediaControlEvent) + Send + 'static) -> Self {
        let config = PlatformConfig {
            display_name: "Tapedeck",
            dbus_name: "tapedeck",
            hwnd: None,
        };
        let controls = MediaControls::new(config).ok().and_then(|mut c| {
            c.attach(on_event).ok()?;
            Some(c)
        });
        if controls.is_none() {
            log::warn!("media controls unavailable");
        }
        Self(Mutex::new((controls, String::new())))
    }

    pub fn update(&self, state: &PlayerState) {
        let mut guard = self.0.lock().unwrap();
        let (controls, sent) = &mut *guard;
        let Some(c) = controls.as_mut() else { return };
        let key = metadata_key(state);
        if *sent != key {
            let _ = c.set_metadata(metadata(state));
            *sent = key;
        }
        let progress = state
            .episode
            .as_ref()
            .map(|_| MediaPosition(Duration::from_secs_f64(state.position_secs.max(0.0))));
        let playback = match state.status {
            Status::Playing | Status::Connecting => MediaPlayback::Playing { progress },
            Status::Paused | Status::Stopped | Status::Error => MediaPlayback::Paused { progress },
        };
        let _ = c.set_playback(playback);
    }
}

fn metadata_key(state: &PlayerState) -> String {
    format!(
        "{:?}|{:?}|{:?}|{:?}",
        state.episode.as_ref().map(|e| &e.id),
        state.station.as_ref().map(|s| &s.id),
        state.title,
        state.duration_secs.map(|d| d.round() as u64),
    )
}

fn metadata(state: &PlayerState) -> MediaMetadata<'_> {
    if let Some(ep) = &state.episode {
        return MediaMetadata {
            title: Some(ep.title.as_str()),
            artist: Some(ep.show_title.as_str()),
            album: None,
            cover_url: Some(ep.artwork.as_str()).filter(|a| a.starts_with("http")),
            duration: state.duration_secs.map(Duration::from_secs_f64),
        };
    }
    let station = state.station.as_ref().map(|s| s.name.as_str());
    MediaMetadata {
        title: state.title.as_deref().or(station),
        artist: station.filter(|_| state.title.is_some()),
        album: None,
        cover_url: state
            .station
            .as_ref()
            .map(|s| s.favicon.as_str())
            .filter(|f| f.starts_with("http")),
        duration: None,
    }
}
