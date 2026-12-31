//! Making a picture of a few lines of lyrics.

use super::*;
use iced::widget::image::{self as iced_image};
use image::RgbaImage;
use image::imageops::{self, FilterType};
use ytmusic_core::light_source;
use ytmusic_ui::card::{Card, draw_card};
use ytmusic_ui::overlays::lyric_card::{CardMaker, ShowChosenLine, shown_width};

/// The sleeve is asked for in this size, and no card shows more of it.
const SLEEVE: u32 = 400;

impl YtMusicApp {
    pub(super) fn make_card(&mut self, line: Option<usize>) -> Task<AppMessage> {
        let palette = self.ui.shell_palette;
        let lyrics = self.ui.lyrics.lyrics.as_ref();
        let maker = lyrics.and_then(|lyrics| CardMaker::new(lyrics, line, palette));
        let Some((mut maker, track)) = maker.zip(self.ui.player.track.as_ref()) else {
            return Task::none();
        };
        maker.title.clone_from(&track.title);
        maker.artist = track_display_artist(track);
        let sleeve = self.resolve_track_artwork_bytes(track);
        let tint = light_source(&track.thumbnails).and_then(|url| self.picture_bytes(&url));
        let decoded = |bytes: Vec<u8>| Some(image::load_from_memory(&bytes).ok()?.into_rgba8());
        maker.tint = tint.and_then(decoded).map(Arc::new);
        maker.sleeve = sleeve.and_then(decoded).map(|sleeve| {
            let is_large = sleeve.width().min(sleeve.height()) > SLEEVE;
            Arc::new(if is_large {
                let share = SLEEVE as f32 / sleeve.width().min(sleeve.height()) as f32;
                let side = |side: u32| (side as f32 * share).round() as u32;
                let (width, height) = (side(sleeve.width()), side(sleeve.height()));
                imageops::resize(&sleeve, width, height, FilterType::Triangle)
            } else {
                sleeve
            })
        });
        self.ui.card = Some(maker);
        Task::batch([
            self.draw_card(),
            iced::advanced::widget::operate(ShowChosenLine::default()),
        ])
    }

    /// Has the picture made anew after a change.
    pub(super) fn draw_card(&mut self) -> Task<AppMessage> {
        let Some(maker) = self.ui.card.as_mut() else {
            return Task::none();
        };
        maker.turn += 1;
        let turn = maker.turn;
        let card = Card {
            lines: maker.text(),
            title: maker.title.clone(),
            artist: maker.artist.clone(),
            sleeve: maker.sleeve.clone(),
            tint: maker.tint.clone(),
            look: maker.look,
            dark: self.ui.shell_palette.dark,
        };
        let zoom = f32::from(self.ui.config.appearance.zoom) / 100.0;
        let width = shown_width(&self.ui) * zoom;
        let scale = self
            .main_window
            .map_or_else(|| Task::done(1.0), window::scale_factor);
        scale.then(move |scale| {
            let card = card.clone();
            Task::perform(
                tokio::task::spawn_blocking(move || {
                    let picture = draw_card(&card);
                    let width = ((width * scale).round() as u32).clamp(1, picture.width());
                    let height = width * picture.height() / picture.width();
                    let small = imageops::resize(&picture, width, height, FilterType::CatmullRom);
                    (Arc::new(picture), small)
                }),
                move |drawn| match drawn {
                    Ok((picture, small)) => AppMessage::CardDrawn {
                        turn,
                        picture,
                        small: iced_image::Handle::from_rgba(
                            small.width(),
                            small.height(),
                            small.into_raw(),
                        ),
                    },
                    Err(error) => {
                        tracing::warn!("The card could not be drawn: {error}");
                        AppMessage::Ui(UiMessage::Noop)
                    }
                },
            )
        })
    }

    pub(super) fn card_drawn(
        &mut self,
        turn: u64,
        picture: Arc<RgbaImage>,
        small: iced_image::Handle,
    ) -> Task<AppMessage> {
        let Some(maker) = self.ui.card.as_mut().filter(|maker| maker.turn == turn) else {
            return Task::none();
        };
        maker.picture = Some(picture);
        iced_image::allocate(small).map(move |shown| AppMessage::CardReady { turn, shown })
    }

    pub(super) fn card_ready(
        &mut self,
        turn: u64,
        shown: Result<iced_image::Allocation, iced_image::Error>,
    ) -> Task<AppMessage> {
        if let Some(maker) = self.ui.card.as_mut().filter(|maker| maker.turn == turn) {
            maker.shown = shown.ok();
        }
        Task::none()
    }

    pub(super) fn copy_card(&self) -> Task<AppMessage> {
        let Some(picture) = self
            .ui
            .card
            .as_ref()
            .and_then(|maker| maker.picture.clone())
        else {
            return Task::none();
        };
        Task::perform(
            tokio::task::spawn_blocking(move || {
                let (width, height) = picture.dimensions();
                ytmusic_integrations::copy_picture(width, height, picture.as_raw())
            }),
            |copied| {
                AppMessage::CardCopied(copied.map_err(|e| e.to_string()).and_then(|done| done))
            },
        )
    }

    pub(super) fn card_copied(&mut self, copied: Result<(), String>) -> Task<AppMessage> {
        match copied {
            Ok(()) => {
                self.ui.card = None;
                self.push_info_toast("Card copied");
            }
            Err(error) => {
                tracing::warn!("The card could not be copied: {error}");
                self.push_error_toast("Could not copy the card");
            }
        }
        Task::none()
    }

    pub(super) fn save_card(&self) -> Task<AppMessage> {
        let Some((maker, picture)) = self
            .ui
            .card
            .as_ref()
            .and_then(|maker| Some((maker, maker.picture.clone()?)))
        else {
            return Task::none();
        };
        let name: String = format!("{} lyrics.png", maker.title)
            .chars()
            .filter(|letter| !r#"\/:*?"<>|"#.contains(*letter))
            .collect();
        let mut dialog = rfd::AsyncFileDialog::new()
            .set_title("Save lyric card")
            .add_filter("PNG image", &["png"])
            .set_file_name(name);
        let folders = directories::UserDirs::new();
        if let Some(folder) = folders.as_ref().and_then(|folders| folders.download_dir()) {
            dialog = dialog.set_directory(folder);
        }
        Task::perform(
            async move {
                let Some(file) = dialog.save_file().await else {
                    return Ok(false);
                };
                let png = tokio::task::spawn_blocking(move || {
                    let mut png = std::io::Cursor::new(Vec::new());
                    let made = picture.write_to(&mut png, image::ImageFormat::Png);
                    made.map(|()| png.into_inner())
                });
                let png = png.await.map_err(|e| e.to_string())?;
                let png = png.map_err(|e| e.to_string())?;
                file.write(&png).await.map_err(|e| e.to_string())?;
                Ok(true)
            },
            AppMessage::CardSaved,
        )
    }

    pub(super) fn card_saved(&mut self, saved: Result<bool, String>) -> Task<AppMessage> {
        match saved {
            Ok(true) => self.push_info_toast("Card saved"),
            // Nobody said where to
            Ok(false) => {}
            Err(error) => {
                tracing::warn!("The card could not be saved: {error}");
                self.push_error_toast("Could not save the card");
            }
        }
        Task::none()
    }
}
