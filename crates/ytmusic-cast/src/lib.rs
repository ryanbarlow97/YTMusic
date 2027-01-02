//! Plays songs on Chromecasts, and on TVs and speakers that take the same protocol. The device fetches a
//! song from YouTube itself, and is told here what to do with it.

mod find;
mod player;
mod wire;

pub use find::Search;
pub use player::{CastEvent, Gone, Order, Player, Song};
