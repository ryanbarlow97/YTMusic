//! The app runs once for each data folder. Starting it again shows the window that is there, and hands it the
//! link it was started with.

use std::hash::{DefaultHasher, Hash, Hasher};
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Duration;
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};

const ANSWER: &str = "shown";

#[cfg(unix)]
mod socket {
    pub use std::os::unix::net::{UnixListener as Listener, UnixStream as Stream};
    use std::{io::Result, path::Path};

    pub fn connect(door: &Path) -> Result<Stream> {
        Stream::connect(door)
    }

    pub fn bind(door: &Path) -> Result<Listener> {
        Listener::bind(door)
    }
}

/// Windows has no sockets with a file name here, so the file says at which port of this computer to knock.
#[cfg(not(unix))]
mod socket {
    use std::io::{Error, Result};
    pub use std::net::{TcpListener as Listener, TcpStream as Stream};
    use std::{net::Ipv4Addr, path::Path, time::Duration};

    /// Windows keeps trying for two seconds if nobody is there.
    const WITHIN: Duration = Duration::from_millis(200);

    pub fn connect(door: &Path) -> Result<Stream> {
        let port = std::fs::read_to_string(door)?;
        let port: u16 = port.trim().parse().map_err(Error::other)?;
        Stream::connect_timeout(&(Ipv4Addr::LOCALHOST, port).into(), WITHIN)
    }

    pub fn bind(door: &Path) -> Result<Listener> {
        let listener = Listener::bind((Ipv4Addr::LOCALHOST, 0))?;
        std::fs::write(door, listener.local_addr()?.port().to_string())?;
        Ok(listener)
    }
}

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

/// Lets the next one that starts be the one that runs.
pub fn leave(data_dir: &Path) {
    if let Some(door) = door(data_dir) {
        let _ = std::fs::remove_file(door);
    }
}

/// What later starts ask for, once.
pub fn calls() -> Option<UnboundedReceiver<Option<String>>> {
    CALLS.lock().unwrap_or_else(|e| e.into_inner()).take()
}

fn door(data_dir: &Path) -> Option<PathBuf> {
    let mut hasher = DefaultHasher::new();
    data_dir.hash(&mut hasher);
    // Elsewhere the temporary folder belongs to the user alone
    let of_user = || (!cfg!(target_os = "linux")).then(std::env::temp_dir);
    let folder = std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from);
    let folder = folder.or_else(of_user)?;
    Some(folder.join(format!("ytmusic-{:016x}.sock", hasher.finish())))
}

fn knock(door: &Path, link: Option<&str>) -> std::io::Result<String> {
    let mut stream = socket::connect(door)?;
    stream.set_read_timeout(Some(Duration::from_secs(2)))?;
    stream.set_write_timeout(Some(Duration::from_secs(2)))?;
    writeln!(stream, "{}", link.unwrap_or_default().replace('\n', " "))?;
    let mut answer = String::new();
    BufReader::new(stream).read_line(&mut answer)?;
    Ok(answer.trim().to_owned())
}

fn listen(door: &Path, calls: UnboundedSender<Option<String>>) -> std::io::Result<()> {
    // Left behind by one that is gone
    if socket::connect(door).is_err() {
        let _ = std::fs::remove_file(door);
    }
    let listener = socket::bind(door)?;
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
        drop(socket::bind(&door).unwrap());
        assert!(door.exists() && knock(&door, None).is_err());
        listen(&door, unbounded_channel().0).unwrap();
        assert!(socket::connect(&door).is_ok());
    }
}
