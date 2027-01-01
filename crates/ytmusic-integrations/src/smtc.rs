//! Shuffle and repeat in the media panel of Windows, which `souvlaki` leaves out. Windows has one panel for
//! each window, so these are the same controls as `souvlaki`'s.

use crate::types::IntegrationEvent;
use std::ffi::c_void;
use tokio::sync::mpsc::UnboundedSender;
use windows::Foundation::TypedEventHandler;
use windows::Media::{
    AutoRepeatModeChangeRequestedEventArgs, MediaPlaybackAutoRepeatMode,
    ShuffleEnabledChangeRequestedEventArgs, SystemMediaTransportControls,
};
use windows::Win32::Foundation::HWND;
use windows::Win32::System::WinRT::ISystemMediaTransportControlsInterop;
use windows::core::{Ref, Result, factory};
use ytmusic_core::RepeatMode;

#[derive(Debug)]
pub struct Modes {
    controls: SystemMediaTransportControls,
    shuffle: i64,
    repeat: i64,
}

impl Modes {
    pub fn new(window: *mut c_void, events: UnboundedSender<IntegrationEvent>) -> Result<Self> {
        let of_window =
            factory::<SystemMediaTransportControls, ISystemMediaTransportControlsInterop>()?;
        // SAFETY: the window is one of this app, and a window that has gone is an error
        let controls: SystemMediaTransportControls =
            unsafe { of_window.GetForWindow(HWND(window))? };
        let tell = events.clone();
        let shuffle = controls.ShuffleEnabledChangeRequested(&TypedEventHandler::new(
            move |_, asked: Ref<ShuffleEnabledChangeRequestedEventArgs>| {
                let on = asked.ok()?.RequestedShuffleEnabled()?;
                let _ = tell.send(IntegrationEvent::SetShuffle(on));
                Ok(())
            },
        ))?;
        let repeat = controls.AutoRepeatModeChangeRequested(&TypedEventHandler::new(
            move |_, asked: Ref<AutoRepeatModeChangeRequestedEventArgs>| {
                let mode = match asked.ok()?.RequestedAutoRepeatMode()? {
                    MediaPlaybackAutoRepeatMode::Track => RepeatMode::One,
                    MediaPlaybackAutoRepeatMode::List => RepeatMode::All,
                    _ => RepeatMode::None,
                };
                let _ = events.send(IntegrationEvent::SetRepeat(mode));
                Ok(())
            },
        ))?;
        Ok(Self {
            controls,
            shuffle,
            repeat,
        })
    }

    pub fn show(&self, shuffle: bool, repeat: RepeatMode) {
        let repeat = match repeat {
            RepeatMode::None => MediaPlaybackAutoRepeatMode::None,
            RepeatMode::One => MediaPlaybackAutoRepeatMode::Track,
            RepeatMode::All => MediaPlaybackAutoRepeatMode::List,
        };
        let shown = self.controls.SetShuffleEnabled(shuffle);
        if let Err(why) = shown.and_then(|()| self.controls.SetAutoRepeatMode(repeat)) {
            tracing::debug!("the media panel does not show shuffle or repeat: {why}");
        }
    }
}

impl Drop for Modes {
    fn drop(&mut self) {
        let _ = self
            .controls
            .RemoveShuffleEnabledChangeRequested(self.shuffle);
        let _ = self
            .controls
            .RemoveAutoRepeatModeChangeRequested(self.repeat);
    }
}
