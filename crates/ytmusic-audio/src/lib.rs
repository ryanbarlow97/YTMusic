pub mod dsp;
pub mod engine;
pub mod source;
pub mod types;
pub mod video;

pub use engine::AudioEngine;
pub use source::{
    AudioError, HttpRangeMediaSource, OpenedTrack, open_audio_source, register_codecs,
};
pub use types::*;
pub use video::{Picture, VideoScreen};

pub fn crate_ready() -> &'static str {
    "ytmusic-audio"
}
