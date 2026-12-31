//! The app runs once for each data folder. Starting it again shows the window that is there, and hands it the
//! link it was started with.

use std::hash::{DefaultHasher, Hash, Hasher};
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Duration;
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};

const ANSWER: &str = "shown";

static CALLS: Mutex<Option<UnboundedReceiver<Option<String>>>> = Mutex::new(None);

/// Whether another one runs already, which has taken over.
pub fn is_taken_over(data_dir: &Path, link: Option<&str>) -> bool {
    let Some(door) = door(data_dir) else {
        return false;
    };
    if knock(&door, link).is_ok_and(|answer| answer == ANSWER) {
        return true;
    }
    let (calls, answered) = unbounded_channel();
    match listen(&door, calls) {
        Ok(()) => *CALLS.lock().unwrap_or_else(|e| e.into_inner()) = Some(answered),
        Err(error) => tracing::warn!("A second start will not find this window: {error}"),
    }
    false
}

/// What later starts ask for, once.
pub fn calls() -> Option<UnboundedReceiver<Option<String>>> {
    CALLS.lock().unwrap_or_else(|e| e.into_inner()).take()
}

fn door(data_dir: &Path) -> Option<PathBuf> {
    let mut hasher = DefaultHasher::new();
    data_dir.hash(&mut hasher);
    let folder = PathBuf::from(std::env::var_os("XDG_RUNTIME_DIR")?);
    Some(folder.join(format!("ytmusic-{:016x}.sock", hasher.finish())))
}

fn knock(door: &Path, link: Option<&str>) -> std::io::Result<String> {
    let mut stream = UnixStream::connect(door)?;
    stream.set_read_timeout(Some(Duration::from_secs(2)))?;
    stream.set_write_timeout(Some(Duration::from_secs(2)))?;
    writeln!(stream, "{}", link.unwrap_or_default().replace('\n', " "))?;
    let mut answer = String::new();
    BufReader::new(stream).read_line(&mut answer)?;
    Ok(answer.trim().to_owned())
}

fn listen(door: &Path, calls: UnboundedSender<Option<String>>) -> std::io::Result<()> {
    // Left behind by one that is gone
    if UnixStream::connect(door).is_err() {
        let _ = std::fs::remove_file(door);
    }
    let listener = UnixListener::bind(door)?;
    std::thread::Builder::new()
        .name("ytmusic-instance".into())
        .spawn(move || {
            for stream in listener.incoming().flatten() {
                let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
                let mut link = String::new();
                if BufReader::new(&stream).read_line(&mut link).is_err() {
                    continue;
                }
                let link = Some(link.trim().to_owned()).filter(|link| !link.is_empty());
                if calls.send(link).is_err() {
                    return;
                }
                let _ = writeln!(&stream, "{ANSWER}");
            }
        })?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn new_door(name: &str) -> PathBuf {
        let door = std::env::temp_dir().join(format!("ytmusic-{name}-{}", std::process::id()));
        let _ = std::fs::remove_file(&door);
        door
    }

    #[test]
    fn a_second_start_reaches_the_first() {
        let door = new_door("first");
        assert!(knock(&door, None).is_err());
        let (calls, mut answered) = unbounded_channel();
        listen(&door, calls).unwrap();
        assert_eq!(knock(&door, Some("a link")).unwrap(), ANSWER);
        assert_eq!(knock(&door, None).unwrap(), ANSWER);
        assert_eq!(answered.try_recv().unwrap().as_deref(), Some("a link"));
        assert_eq!(answered.try_recv().unwrap(), None);
    }

    #[test]
    fn what_a_crash_leaves_behind_is_no_obstacle() {
        let door = new_door("crash");
        drop(UnixListener::bind(&door).unwrap());
        assert!(door.exists() && knock(&door, None).is_err());
        listen(&door, unbounded_channel().0).unwrap();
        assert!(UnixStream::connect(&door).is_ok());
    }
}
