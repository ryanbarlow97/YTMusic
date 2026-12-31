//! The icons of the app, which are Phosphor's, as in Electron.
//!
//! `assets/fonts/icons.py` puts those that are listed here into the fonts.

use iced::widget::{Text, container, text};
use iced::{Color, Element, Font, Padding, Theme};

const REGULAR: Font = Font::with_name("Phosphor");
const BOLD: Font = Font::with_name("Phosphor-Bold");
const FILL: Font = Font::with_name("Phosphor-Fill");

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Icon {
    glyph: &'static str,
    font: Font,
}

impl Icon {
    const fn new(glyph: &'static str) -> Self {
        Self {
            glyph,
            font: REGULAR,
        }
    }

    #[must_use]
    pub const fn bold(self) -> Self {
        Self { font: BOLD, ..self }
    }

    #[must_use]
    pub const fn fill(self) -> Self {
        Self { font: FILL, ..self }
    }

    /// Filled for what is on, such as a song that is liked.
    #[must_use]
    pub const fn fill_if(self, is_on: bool) -> Self {
        if is_on { self.fill() } else { self }
    }

    /// In the colour of the text around it.
    pub fn size<'a>(self, size: f32) -> Text<'a, Theme> {
        text(self.glyph)
            .font(self.font)
            .size(size)
            .line_height(1.0)
            .shaping(text::Shaping::Basic)
            .wrapping(text::Wrapping::None)
    }

    pub fn at<'a>(self, size: f32, color: Color) -> Text<'a, Theme> {
        self.size(size).color(color)
    }
}

/// What a round button in the middle of a cover or of the player shows.
pub fn play_or_pause<'a, Message: 'a>(
    is_playing: bool,
    size: f32,
    color: Color,
) -> Element<'a, Message> {
    if is_playing {
        return PAUSE.fill().at(size, color).into();
    }
    // The triangle is already to the right in its square
    container(PLAY.fill().at(size, color))
        .padding(Padding::ZERO.right(2.0))
        .into()
}

pub const ARROWS_OUT_SIMPLE: Icon = Icon::new("\u{e0a6}");
pub const ARROW_CIRCLE_DOWN: Icon = Icon::new("\u{e028}");
pub const ARROW_CLOCKWISE: Icon = Icon::new("\u{e036}");
pub const ARROW_COUNTER_CLOCKWISE: Icon = Icon::new("\u{e038}");
pub const ARROW_SQUARE_OUT: Icon = Icon::new("\u{e5de}");
pub const BOOKMARK_SIMPLE: Icon = Icon::new("\u{e0ea}");
pub const BOOKS: Icon = Icon::new("\u{e758}");
pub const BROADCAST: Icon = Icon::new("\u{e0f2}");
pub const CARET_DOWN: Icon = Icon::new("\u{e136}");
pub const CARET_LEFT: Icon = Icon::new("\u{e138}");
pub const CARET_RIGHT: Icon = Icon::new("\u{e13a}");
pub const CARET_UP: Icon = Icon::new("\u{e13c}");
pub const CHART_BAR: Icon = Icon::new("\u{e150}");
pub const CHECK: Icon = Icon::new("\u{e182}");
pub const CHECK_CIRCLE: Icon = Icon::new("\u{e184}");
pub const CLOCK_COUNTER_CLOCKWISE: Icon = Icon::new("\u{e1a0}");
pub const CLOUD_SLASH: Icon = Icon::new("\u{e1b6}");
pub const COMPASS: Icon = Icon::new("\u{e1c8}");
pub const COPY_SIMPLE: Icon = Icon::new("\u{e1cc}");
pub const CORNERS_IN: Icon = Icon::new("\u{e1ce}");
pub const CORNERS_OUT: Icon = Icon::new("\u{e1d0}");
pub const DISC: Icon = Icon::new("\u{e564}");
pub const DOTS_SIX_VERTICAL: Icon = Icon::new("\u{eae2}");
pub const DOTS_THREE: Icon = Icon::new("\u{e1fe}");
pub const DOWNLOAD_SIMPLE: Icon = Icon::new("\u{e20c}");
pub const EAR: Icon = Icon::new("\u{e70c}");
pub const FADERS_HORIZONTAL: Icon = Icon::new("\u{e22a}");
pub const FLOPPY_DISK: Icon = Icon::new("\u{e248}");
pub const FOLDER_OPEN: Icon = Icon::new("\u{e256}");
pub const FUNNEL_SIMPLE: Icon = Icon::new("\u{e268}");
pub const GEAR_SIX: Icon = Icon::new("\u{e272}");
pub const HEART: Icon = Icon::new("\u{e2a8}");
pub const HOUSE: Icon = Icon::new("\u{e2c2}");
pub const INFO: Icon = Icon::new("\u{e2ce}");
pub const KEY: Icon = Icon::new("\u{e2d6}");
pub const KEYBOARD: Icon = Icon::new("\u{e2d8}");
pub const LINK_SIMPLE: Icon = Icon::new("\u{e2e6}");
pub const LIST_PLUS: Icon = Icon::new("\u{e2f8}");
pub const MAGNIFYING_GLASS: Icon = Icon::new("\u{e30c}");
pub const MASK_HAPPY: Icon = Icon::new("\u{e9f4}");
pub const MICROPHONE_STAGE: Icon = Icon::new("\u{e75c}");
pub const MINUS: Icon = Icon::new("\u{e32a}");
pub const MONITOR: Icon = Icon::new("\u{e32e}");
pub const MOON: Icon = Icon::new("\u{e330}");
pub const MUSIC_NOTES: Icon = Icon::new("\u{e340}");
pub const PAUSE: Icon = Icon::new("\u{e39e}");
pub const PENCIL_SIMPLE: Icon = Icon::new("\u{e3b4}");
pub const PICTURE_IN_PICTURE: Icon = Icon::new("\u{e64c}");
pub const PLAY: Icon = Icon::new("\u{e3d0}");
pub const PLAYLIST: Icon = Icon::new("\u{e6aa}");
pub const PLUS: Icon = Icon::new("\u{e3d4}");
pub const PLUS_CIRCLE: Icon = Icon::new("\u{e3d6}");
pub const PUSH_PIN: Icon = Icon::new("\u{e3e2}");
pub const QUEUE: Icon = Icon::new("\u{e6ac}");
pub const QUOTES: Icon = Icon::new("\u{e660}");
pub const REPEAT: Icon = Icon::new("\u{e3f6}");
pub const REPEAT_ONCE: Icon = Icon::new("\u{e3f8}");
pub const SHUFFLE: Icon = Icon::new("\u{e422}");
pub const SIDEBAR_SIMPLE: Icon = Icon::new("\u{ec24}");
pub const SIDEBAR_SIMPLE_MIRRORED: Icon = Icon::new("\u{f000}");
pub const SIGN_IN: Icon = Icon::new("\u{e428}");
pub const SIGN_OUT: Icon = Icon::new("\u{e42a}");
pub const SKIP_BACK: Icon = Icon::new("\u{e5a4}");
pub const SKIP_FORWARD: Icon = Icon::new("\u{e5a6}");
pub const SPARKLE: Icon = Icon::new("\u{e6a2}");
pub const SPEAKER_HIGH: Icon = Icon::new("\u{e44a}");
pub const SPEAKER_LOW: Icon = Icon::new("\u{e44c}");
pub const SPEAKER_NONE: Icon = Icon::new("\u{e44e}");
pub const SPEAKER_X: Icon = Icon::new("\u{e45c}");
pub const SPEEDOMETER: Icon = Icon::new("\u{ee74}");
pub const SQUARE: Icon = Icon::new("\u{e45e}");
pub const SUN: Icon = Icon::new("\u{e472}");
pub const THUMBS_DOWN: Icon = Icon::new("\u{e48c}");
pub const TRASH: Icon = Icon::new("\u{e4a6}");
pub const TREND_UP: Icon = Icon::new("\u{e4ae}");
pub const USER: Icon = Icon::new("\u{e4c2}");
pub const VIDEO_CAMERA: Icon = Icon::new("\u{e4da}");
pub const VINYL_RECORD: Icon = Icon::new("\u{ecac}");
pub const WARNING_CIRCLE: Icon = Icon::new("\u{e4e2}");
pub const WIFI_HIGH: Icon = Icon::new("\u{e4ea}");
pub const X: Icon = Icon::new("\u{e4f6}");
pub const X_CIRCLE: Icon = Icon::new("\u{e4f8}");
