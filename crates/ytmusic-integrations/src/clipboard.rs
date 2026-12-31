//! Pictures for the clipboard, which iced only fills with text.

use std::sync::{Mutex, PoisonError};

use arboard::{Clipboard, ImageData};

/// Whoever pastes gets the picture from here, so this lives as long as the app.
static CLIPBOARD: Mutex<Option<Clipboard>> = Mutex::new(None);

/// Puts a picture of `width` by `height` RGBA pixels on the clipboard. Takes a moment.
pub fn copy_picture(width: u32, height: u32, pixels: &[u8]) -> Result<(), String> {
    let mut open = CLIPBOARD.lock().unwrap_or_else(PoisonError::into_inner);
    let clipboard = match open.as_mut() {
        Some(clipboard) => clipboard,
        None => open.insert(Clipboard::new().map_err(|error| error.to_string())?),
    };
    let picture = ImageData {
        width: width as usize,
        height: height as usize,
        bytes: pixels.into(),
    };
    clipboard.set_image(picture).map_err(|e| e.to_string())
}
