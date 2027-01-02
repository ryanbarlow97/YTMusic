use crate::message::AppMessage;
use crate::{instance, services};
use futures_util::Stream;
use iced::event::{self, Event, Status};
use iced::{Subscription, keyboard, mouse, system, time, window};
use std::path::PathBuf;
use std::pin::Pin;
use std::time::Duration;
use ytmusic_ui::UiMessage;

#[derive(Debug, Hash)]
struct Stylesheet(PathBuf);

const LOOK_AT_STYLESHEET: Duration = Duration::from_secs(1);
/// The app may stay in the tray for weeks.
const LOOK_FOR_UPDATES: Duration = Duration::from_secs(6 * 60 * 60);

#[derive(Debug, Clone, Copy, Hash, PartialEq, Eq)]
struct StreamKey(u8);

/// Builds the active Iced 0.14 `Subscription` graph.
/// Keeps idle CPU/GPU usage near zero by subscribing to `window::frames()` ONLY
/// when visual animation (Stage shader, playing bars, or glow crossfade) is active.
pub fn build_subscriptions(
    animate_frames: bool,
    need_periodic_tick: bool,
    looks_for_updates: bool,
    taking_over: Option<window::Id>,
    stylesheet: Option<&str>,
) -> Subscription<AppMessage> {
    let mut subs = vec![
        window::resize_events().map(|(id, size)| AppMessage::WindowResized(id, size)),
        window::close_requests().map(AppMessage::WindowCloseRequested),
        window::close_events().map(AppMessage::WindowClosed),
        system::theme_changes().map(AppMessage::SystemThemeDetected),
        event::listen_with(filter_keyboard_event),
        Subscription::run_with(StreamKey(1), audio_event_stream),
        Subscription::run_with(StreamKey(2), downloads_snapshot_stream),
        Subscription::run_with(StreamKey(3), integration_event_stream),
        Subscription::run_with(StreamKey(4), call_stream),
    ];

    if let Some(stylesheet) = stylesheet {
        let file = Stylesheet(PathBuf::from(stylesheet));
        subs.push(Subscription::run_with(file, stylesheet_stream));
    }

    if animate_frames {
        subs.push(window::frames().map(AppMessage::AnimationTick));
    }

    if let Some(new) = taking_over {
        // Not of the old one: every message has all windows drawn, and Windows would serve the one in front
        // again and again, and the new one behind it never
        let drawn = event::listen_raw(drawn_window).with(new);
        subs.push(drawn.filter_map(|(new, id)| (id == new).then_some(AppMessage::WindowDrawn(id))));
    }

    if need_periodic_tick {
        subs.push(time::every(Duration::from_secs(1)).map(AppMessage::PeriodicTick));
    }

    if looks_for_updates {
        subs.push(time::every(LOOK_FOR_UPDATES).map(|_| AppMessage::LookForUpdates));
    }

    Subscription::batch(subs)
}

fn drawn_window(event: Event, _: Status, window: window::Id) -> Option<window::Id> {
    let is_drawn = matches!(event, Event::Window(window::Event::RedrawRequested(_)));
    is_drawn.then_some(window)
}

fn filter_keyboard_event(event: Event, status: Status, window: window::Id) -> Option<AppMessage> {
    if let Event::Window(event) = event {
        return match event {
            window::Event::Moved(_) => Some(AppMessage::WindowMoved(window)),
            window::Event::Focused => Some(AppMessage::WindowFocused(window, true)),
            window::Event::Unfocused => Some(AppMessage::WindowFocused(window, false)),
            _ => None,
        };
    }
    // Hardware mouse Back / Forward buttons (Linux Wayland/X11, Windows, macOS)
    // should always navigate history even when hovering interactive widgets.
    if let Event::Mouse(mouse::Event::ButtonPressed(button)) = event {
        return match button {
            mouse::Button::Back | mouse::Button::Other(8) => {
                Some(AppMessage::Ui(UiMessage::GoBack))
            }
            mouse::Button::Forward | mouse::Button::Other(9) => {
                Some(AppMessage::Ui(UiMessage::GoForward))
            }
            _ => None,
        };
    }

    if let Event::Keyboard(keyboard::Event::ModifiersChanged(held)) = event {
        return Some(AppMessage::ModifiersHeld(held));
    }

    if status == Status::Captured {
        // Still allow Escape and Ctrl/Cmd shortcuts even if a text input captured regular typing
        if let Event::Keyboard(keyboard::Event::KeyPressed { key, modifiers, .. }) = event {
            let is_escape = matches!(key, keyboard::Key::Named(keyboard::key::Named::Escape));
            let is_cmd_shortcut = modifiers.command()
                && matches!(
                    key.as_ref(),
                    keyboard::Key::Character("k" | "K" | "p" | "P" | "f" | "F")
                );
            if is_escape || is_cmd_shortcut {
                return Some(AppMessage::KeyPressed(key, modifiers));
            }
        }
        return None;
    }

    if let Event::Keyboard(keyboard::Event::KeyPressed {
        key,
        modified_key,
        modifiers,
        repeat,
        ..
    }) = event
    {
        if repeat && !goes_on_when_held(&key, modifiers) {
            return None;
        }
        // Marks are where the keyboard has them, on some only with shift
        let is_mark = matches!(
            modified_key.as_ref(),
            keyboard::Key::Character("?" | "/" | "[" | "]" | "\\")
        );
        let key = if is_mark { modified_key } else { key };
        return Some(AppMessage::KeyPressed(key, modifiers));
    }

    None
}

/// Steps through a menu, the volume and a song, and nothing else.
fn goes_on_when_held(key: &keyboard::Key, modifiers: keyboard::Modifiers) -> bool {
    use keyboard::key::Named;
    match key {
        keyboard::Key::Named(Named::ArrowUp | Named::ArrowDown) => true,
        keyboard::Key::Named(Named::ArrowLeft | Named::ArrowRight) => {
            modifiers.shift() && !modifiers.command() && !modifiers.alt()
        }
        _ => false,
    }
}

fn audio_event_stream(_: &StreamKey) -> Pin<Box<dyn Stream<Item = AppMessage> + Send>> {
    Box::pin(futures_util::stream::unfold(
        None::<tokio::sync::broadcast::Receiver<ytmusic_audio::AudioEvent>>,
        |mut rx_opt| async move {
            if rx_opt.is_none()
                && let Some(hub) = services::live_streams()
            {
                rx_opt = hub.audio_rx.lock().await.take();
            }
            let Some(mut rx) = rx_opt else {
                std::future::pending::<()>().await;
                unreachable!()
            };
            loop {
                match rx.recv().await {
                    Ok(ev) if services::matters(&ev) => {
                        return Some((AppMessage::Audio(ev), Some(rx)));
                    }
                    Ok(_) | Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => {
                        std::future::pending::<()>().await;
                    }
                }
            }
        },
    ))
}

/// What is in the file, now and each time it is saved.
fn stylesheet_stream(
    Stylesheet(file): &Stylesheet,
) -> Pin<Box<dyn Stream<Item = AppMessage> + Send>> {
    let start = (file.clone(), None::<Option<String>>);
    Box::pin(futures_util::stream::unfold(
        start,
        |(file, before)| async move {
            loop {
                let now = tokio::fs::read_to_string(&file).await.ok();
                if before.as_ref() != Some(&now) {
                    return Some((AppMessage::StylesheetRead(now.clone()), (file, Some(now))));
                }
                tokio::time::sleep(LOOK_AT_STYLESHEET).await;
            }
        },
    ))
}

fn downloads_snapshot_stream(_: &StreamKey) -> Pin<Box<dyn Stream<Item = AppMessage> + Send>> {
    Box::pin(futures_util::stream::unfold(
        None::<tokio::sync::watch::Receiver<ytmusic_core::DownloadSnapshot>>,
        |mut rx_opt| async move {
            if rx_opt.is_none()
                && let Some(hub) = services::live_streams()
            {
                rx_opt = hub.downloads_rx.lock().await.take();
            }
            let Some(mut rx) = rx_opt else {
                std::future::pending::<()>().await;
                unreachable!()
            };
            if rx.changed().await.is_err() {
                std::future::pending::<()>().await;
            }
            let snap = rx.borrow().clone();
            Some((AppMessage::DownloadsSnapshot(snap), Some(rx)))
        },
    ))
}

/// Later starts of the app.
fn call_stream(_: &StreamKey) -> Pin<Box<dyn Stream<Item = AppMessage> + Send>> {
    let Some(calls) = instance::calls() else {
        return Box::pin(futures_util::stream::pending());
    };
    Box::pin(futures_util::stream::unfold(
        calls,
        |mut calls| async move { Some((AppMessage::StartedAgain(calls.recv().await?), calls)) },
    ))
}

fn integration_event_stream(_: &StreamKey) -> Pin<Box<dyn Stream<Item = AppMessage> + Send>> {
    Box::pin(futures_util::stream::unfold(
        None::<tokio::sync::mpsc::UnboundedReceiver<ytmusic_integrations::IntegrationEvent>>,
        |mut rx_opt| async move {
            if rx_opt.is_none()
                && let Some(hub) = services::live_streams()
            {
                rx_opt = hub.integrations_rx.lock().await.take();
            }
            let Some(mut rx) = rx_opt else {
                std::future::pending::<()>().await;
                unreachable!()
            };
            match rx.recv().await {
                Some(ev) => Some((AppMessage::Integration(ev), Some(rx))),
                None => {
                    std::future::pending::<()>().await;
                    unreachable!()
                }
            }
        },
    ))
}
