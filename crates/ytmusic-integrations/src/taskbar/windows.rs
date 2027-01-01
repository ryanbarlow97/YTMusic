//! The button in the taskbar, and the three small ones below the picture of the window.

use super::{STEPS, Seen};
use crate::types::IntegrationEvent;
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use tokio::sync::mpsc::UnboundedSender;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
};
use windows::Win32::UI::Shell::{
    DefSubclassProc, ITaskbarList3, RemoveWindowSubclass, SetWindowSubclass, TBPF_NOPROGRESS,
    TBPF_NORMAL, TBPF_PAUSED, THB_FLAGS, THB_ICON, THB_TOOLTIP, THBF_DISABLED, THBF_ENABLED,
    THBN_CLICKED, THUMBBUTTON, TaskbarList,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateIcon, DestroyIcon, HICON, RegisterWindowMessageW, WM_COMMAND, WM_NCDESTROY,
};
use windows::core::{Result, w};

const ID: usize = 0x5954;
/// Each way, in pixels.
const ICON: usize = 32;

#[derive(Debug)]
pub struct Place {
    events: UnboundedSender<IntegrationEvent>,
    buttons: Option<Rc<Buttons>>,
}

impl Place {
    pub fn new(events: UnboundedSender<IntegrationEvent>) -> Self {
        Self {
            events,
            buttons: None,
        }
    }

    pub fn belongs_to(&mut self, window: isize, now: Seen) {
        let window = HWND(window as *mut _);
        match Buttons::new(window, now, self.events.clone()) {
            Ok(buttons) => self.buttons = Some(buttons),
            Err(why) => tracing::warn!("the taskbar shows nothing of the song: {why}"),
        }
    }

    pub fn show(&mut self, seen: Seen) {
        if let Some(buttons) = &self.buttons {
            buttons.now.set(seen);
            buttons.draw();
        }
    }
}

#[derive(Debug)]
struct Buttons {
    window: HWND,
    taskbar: ITaskbarList3,
    icons: Icons,
    now: Cell<Seen>,
    /// Windows takes buttons once for each button in the taskbar.
    are_there: Cell<bool>,
    /// The window, and its button with it.
    is_gone: Cell<bool>,
    events: UnboundedSender<IntegrationEvent>,
    /// What Windows says when the button in the taskbar is there, or there again.
    is_made: u32,
    last_error: RefCell<Option<String>>,
}

#[derive(Debug)]
struct Icons {
    previous: HICON,
    play: HICON,
    pause: HICON,
    next: HICON,
}

impl Drop for Icons {
    fn drop(&mut self) {
        for icon in [self.previous, self.play, self.pause, self.next] {
            // SAFETY: nobody else has it
            let _ = unsafe { DestroyIcon(icon) };
        }
    }
}

impl Buttons {
    fn new(window: HWND, now: Seen, events: UnboundedSender<IntegrationEvent>) -> Result<Rc<Self>> {
        // SAFETY: this is the thread that made the window and gets its messages. `hear` takes back the
        // count that `into_raw` gives away, when the window goes.
        unsafe {
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
            let taskbar: ITaskbarList3 =
                CoCreateInstance(&TaskbarList, None, CLSCTX_INPROC_SERVER)?;
            taskbar.HrInit()?;
            let buttons = Rc::new(Self {
                window,
                taskbar,
                icons: Icons {
                    previous: icon(Shape::Previous)?,
                    play: icon(Shape::Play)?,
                    pause: icon(Shape::Pause)?,
                    next: icon(Shape::Next)?,
                },
                now: Cell::new(now),
                are_there: Cell::new(false),
                is_gone: Cell::new(false),
                events,
                is_made: RegisterWindowMessageW(w!("TaskbarButtonCreated")),
                last_error: RefCell::default(),
            });
            let given = Rc::into_raw(Rc::clone(&buttons));
            if !SetWindowSubclass(window, Some(hear), ID, given as usize).as_bool() {
                drop(Rc::from_raw(given));
                return Err(windows::core::Error::from_thread());
            }
            // The button may have been made before anyone listened
            buttons.draw();
            Ok(buttons)
        }
    }

    fn draw(&self) {
        if self.is_gone.get() {
            return;
        }
        let told = self.tell();
        let why = told.err().map(|why| why.to_string());
        if *self.last_error.borrow() != why {
            if let Some(why) = &why {
                tracing::debug!("the taskbar did not take it: {why}");
            }
            self.last_error.replace(why);
        }
    }

    fn tell(&self) -> Result<()> {
        let now = self.now.get();
        let (toggle, words) = if now.is_playing {
            (self.icons.pause, "Pause")
        } else {
            (self.icons.play, "Play")
        };
        let flags = if now.has_song {
            THBF_ENABLED
        } else {
            THBF_DISABLED
        };
        let button = |id, icon, words: &str| {
            let mut button = THUMBBUTTON {
                dwMask: THB_ICON | THB_TOOLTIP | THB_FLAGS,
                iId: id,
                hIcon: icon,
                dwFlags: flags,
                ..THUMBBUTTON::default()
            };
            for (to, letter) in button.szTip.iter_mut().zip(words.encode_utf16()) {
                *to = letter;
            }
            button
        };
        let buttons = [
            button(0, self.icons.previous, "Previous"),
            button(1, toggle, words),
            button(2, self.icons.next, "Next"),
        ];
        // SAFETY: the window and the icons are there as long as this is
        unsafe {
            if self.are_there.get() {
                self.taskbar.ThumbBarUpdateButtons(self.window, &buttons)?;
            } else {
                self.taskbar.ThumbBarAddButtons(self.window, &buttons)?;
                self.are_there.set(true);
            }
            let state = match now.share {
                None => TBPF_NOPROGRESS,
                Some(_) if now.is_playing => TBPF_NORMAL,
                Some(_) => TBPF_PAUSED,
            };
            if let Some(share) = now.share {
                self.taskbar
                    .SetProgressValue(self.window, share.into(), STEPS as u64)?;
            }
            self.taskbar.SetProgressState(self.window, state)
        }
    }

    fn press(&self, id: usize) -> bool {
        let event = match id {
            0 => IntegrationEvent::Previous,
            1 => IntegrationEvent::TogglePlayPause,
            2 => IntegrationEvent::Next,
            _ => return false,
        };
        self.events.send(event).is_ok()
    }
}

unsafe extern "system" fn hear(
    window: HWND,
    message: u32,
    about: WPARAM,
    more: LPARAM,
    _: usize,
    given: usize,
) -> LRESULT {
    let given = given as *const Buttons;
    // SAFETY: Windows calls this on the thread of the window, and with what `new` gave it until the window
    // goes, which is the last message
    unsafe {
        // More messages come while the taskbar is being told something, and the last one may be among them
        Rc::increment_strong_count(given);
        let buttons = Rc::from_raw(given);
        if message == buttons.is_made {
            buttons.are_there.set(false);
            buttons.draw();
        } else if message == WM_COMMAND && (about.0 >> 16) & 0xffff == THBN_CLICKED as usize {
            if buttons.press(about.0 & 0xffff) {
                return LRESULT(0);
            }
        } else if message == WM_NCDESTROY {
            buttons.is_gone.set(true);
            let _ = RemoveWindowSubclass(window, Some(hear), ID);
            drop(Rc::from_raw(given));
        }
        DefSubclassProc(window, message, about, more)
    }
}

#[derive(Debug, Clone, Copy)]
enum Shape {
    Previous,
    Play,
    Pause,
    Next,
}

impl Shape {
    /// Whether a point is in it, both from 0 to 1.
    fn has(self, x: f32, y: f32) -> bool {
        let bar = |from: f32, to: f32| (from..to).contains(&x) && (0.2..0.8).contains(&y);
        // It points to the right
        let arrow = |from: f32, to: f32| {
            (from..to).contains(&x) && (y - 0.5).abs() < 0.3 * (to - x) / (to - from)
        };
        match self {
            Self::Previous => Self::Next.has(1.0 - x, y),
            Self::Play => arrow(0.27, 0.8),
            Self::Pause => bar(0.25, 0.42) || bar(0.58, 0.75),
            Self::Next => arrow(0.2, 0.68) || bar(0.69, 0.8),
        }
    }
}

/// White with a faint dark edge, as the bar behind it is light or dark.
fn icon(shape: Shape) -> Result<HICON> {
    const FINE: usize = 4;
    const EDGE: f32 = 0.04;
    let mut pixels = vec![0u8; ICON * ICON * 4];
    for (place, pixel) in pixels.as_chunks_mut::<4>().0.iter_mut().enumerate() {
        let (mut inside, mut near) = (0.0, 0.0);
        for fine in 0..FINE * FINE {
            let at = |cell: usize, part: usize| {
                (cell as f32 + (part as f32 + 0.5) / FINE as f32) / ICON as f32
            };
            let (x, y) = (at(place % ICON, fine % FINE), at(place / ICON, fine / FINE));
            let around = [(EDGE, 0.0), (-EDGE, 0.0), (0.0, EDGE), (0.0, -EDGE)];
            if shape.has(x, y) {
                inside += 1.0;
            } else if around.iter().any(|(dx, dy)| shape.has(x + dx, y + dy)) {
                near += 0.45;
            }
        }
        let all = inside + near;
        let light = if all > 0.0 { inside / all } else { 0.0 };
        let light = (light * 255.0) as u8;
        let strength = all / (FINE * FINE) as f32;
        *pixel = [light, light, light, (strength * 255.0) as u8];
    }
    let mask: Vec<u8> = pixels
        .as_chunks::<4>()
        .0
        .iter()
        .map(|pixel| pixel[3].wrapping_sub(255))
        .collect();
    let size = ICON as i32;
    // SAFETY: both have as many bytes as an icon of this size takes
    unsafe { CreateIcon(None, size, size, 1, 32, mask.as_ptr(), pixels.as_ptr()) }
}
