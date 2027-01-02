//! Work on a thread that has windows too. Windows tells them of a click or a shortcut with a message, which only
//! gets there when their own thread reads it.

use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::pin::pin;
use std::sync::Arc;
use std::task::{Context, Wake, Waker};

use windows::Win32::Foundation::HANDLE;
use windows::Win32::System::Threading::{CreateEventW, INFINITE, SetEvent};
use windows::Win32::UI::WindowsAndMessaging::{
    DispatchMessageW, MSG, MWMO_INPUTAVAILABLE, MsgWaitForMultipleObjectsEx, PM_REMOVE,
    PeekMessageW, QS_ALLINPUT, TranslateMessage,
};
use windows::core::Result;

/// Rings when the work can go on.
struct Bell(OwnedHandle);

impl Bell {
    fn new() -> Result<Self> {
        // SAFETY: the event is new, and nothing else closes it
        unsafe {
            let event = CreateEventW(None, false, false, None)?;
            Ok(Self(OwnedHandle::from_raw_handle(event.0)))
        }
    }

    fn event(&self) -> HANDLE {
        HANDLE(self.0.as_raw_handle())
    }
}

impl Wake for Bell {
    fn wake(self: Arc<Self>) {
        // SAFETY: the event is open for as long as the bell is there
        let _ = unsafe { SetEvent(self.event()) };
    }
}

/// Does the work to its end, and reads the messages of this thread while it waits.
pub fn run(work: impl Future<Output = ()>) -> Result<()> {
    let bell = Arc::new(Bell::new()?);
    let waker = Waker::from(Arc::clone(&bell));
    let mut work = pin!(work);
    while work
        .as_mut()
        .poll(&mut Context::from_waker(&waker))
        .is_pending()
    {
        // SAFETY: the event is open, and the message is one of this thread
        unsafe {
            let events = [bell.event()];
            MsgWaitForMultipleObjectsEx(Some(&events), INFINITE, QS_ALLINPUT, MWMO_INPUTAVAILABLE);
            let mut message = MSG::default();
            while PeekMessageW(&mut message, None, 0, 0, PM_REMOVE).as_bool() {
                let _ = TranslateMessage(&message);
                DispatchMessageW(&message);
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};
    use tokio::sync::Notify;
    use tokio::time::{sleep, timeout};
    use windows::Win32::Foundation::HWND;
    use windows::Win32::UI::WindowsAndMessaging::{KillTimer, SetTimer};

    static HEARD: Notify = Notify::const_new();

    unsafe extern "system" fn hear(_: HWND, _: u32, timer: usize, _: u32) {
        HEARD.notify_one();
        let _ = unsafe { KillTimer(None, timer) };
    }

    #[test]
    fn messages_arrive_while_the_work_waits() {
        const LONG: Duration = Duration::from_secs(5);
        let others = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .enable_all()
            .build()
            .expect("a runtime");
        let _inside = others.enter();
        let start = Instant::now();
        run(async {
            sleep(Duration::from_millis(10)).await;
            // SAFETY: a timer of this thread, which Windows reports with a message
            assert_ne!(unsafe { SetTimer(None, 0, 10, Some(hear)) }, 0);
            let _ = timeout(LONG, HEARD.notified()).await;
        })
        .expect("an event");
        assert!(start.elapsed() < LONG, "only the end of the wait woke it");
    }
}
