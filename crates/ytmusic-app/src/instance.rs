//! The app runs once for each data folder. Starting it again shows the window that is there, and hands it the
//! link it was started with, or has it do what a [`Command`] says.

use std::hash::{DefaultHasher, Hash, Hasher};
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Duration;
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};

/// Older than the commands, which get the same answer.
const ANSWER: &str = "shown";

/// For scripts and the keys of the desktop.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Command {
    ToggleWindow,
    Miniplayer,
    Like,
    PlayPause,
    Next,
    Previous,
    StartHidden,
}

impl Command {
    /// What each is called, and what it does.
    pub const ALL: [(Self, &str, &str); 7] = [
        (
            Self::ToggleWindow,
            "toggle-window",
            "Bring the window to the front, or put it away if it is there",
        ),
        (
            Self::Miniplayer,
            "miniplayer",
            "Open the miniplayer, or put it away",
        ),
        (
            Self::Like,
            "like",
            "Like the current song, or take the like back",
        ),
        (Self::PlayPause, "play-pause", "Play or pause"),
        (Self::Next, "next", "Play the next song"),
        (Self::Previous, "previous", "Play the previous song"),
        (
            Self::StartHidden,
            "start-hidden",
            "Start in the tray, without a window (Linux and Windows)",
        ),
    ];

    pub fn named(name: &str) -> Option<Self> {
        let mut all = Self::ALL.into_iter();
        all.find_map(|(command, its_name, _)| (its_name == name).then_some(command))
    }

    fn name(self) -> &'static str {
        let mut all = Self::ALL.into_iter();
        all.find_map(|(command, name, _)| (command == self).then_some(name))
            .unwrap_or_default()
    }

    /// The others are about the song that plays, and need an app that runs.
    pub fn can_start_app(self) -> bool {
        matches!(
            self,
            Self::ToggleWindow | Self::Miniplayer | Self::StartHidden
        )
    }
}

/// What a later start asks for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Call {
    /// To see the window, with this link in it.
    Open(Option<String>),
    Do(Command),
}

impl Call {
    /// Up to 0.2.0 the app takes every line for a link and shows its window. Only a line that is no text makes
    /// it hang up, and this byte is in none.
    const MARK: u8 = 0xff;

    fn to_line(&self) -> Vec<u8> {
        let mut line = match self {
            Self::Open(link) => link
                .as_deref()
                .unwrap_or_default()
                .replace('\n', " ")
                .into(),
            Self::Do(command) => [&[Self::MARK], command.name().as_bytes()].concat(),
        };
        line.push(b'\n');
        line
    }

    fn from_line(line: &[u8]) -> Option<Self> {
        if let Some(name) = line.strip_prefix(&[Self::MARK]) {
            let name = std::str::from_utf8(name).ok()?;
            return Command::named(name.trim()).map(Self::Do);
        }
        let link = std::str::from_utf8(line).ok()?.trim();
        Some(Self::Open((!link.is_empty()).then(|| link.to_owned())))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Answer {
    Done,
    /// Someone is there, but did not do it. Older versions know no commands.
    Silence,
    Nobody,
}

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

static CALLS: Mutex<Option<UnboundedReceiver<Call>>> = Mutex::new(None);

/// Asks the one that runs, if there is one.
pub fn ask(data_dir: &Path, call: &Call) -> Answer {
    door(data_dir).map_or(Answer::Nobody, |door| knock(&door, call))
}

/// Takes what later starts ask for from here on.
pub fn take_calls(data_dir: &Path) {
    let Some(door) = door(data_dir) else {
        return;
    };
    let (calls, answered) = unbounded_channel();
    match listen(&door, calls) {
        Ok(()) => *CALLS.lock().unwrap_or_else(|e| e.into_inner()) = Some(answered),
        Err(error) => tracing::warn!("A second start will not find this window: {error}"),
    }
}

/// Lets the next one that starts be the one that runs.
pub fn leave(data_dir: &Path) {
    if let Some(door) = door(data_dir) {
        let _ = std::fs::remove_file(door);
    }
}

/// What later starts ask for, once.
pub fn calls() -> Option<UnboundedReceiver<Call>> {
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

fn knock(door: &Path, call: &Call) -> Answer {
    let Ok(stream) = socket::connect(door) else {
        return Answer::Nobody;
    };
    match say(stream, call) {
        Ok(answer) if answer.trim() == ANSWER => Answer::Done,
        _ => Answer::Silence,
    }
}

fn say(mut stream: socket::Stream, call: &Call) -> std::io::Result<String> {
    stream.set_read_timeout(Some(Duration::from_secs(2)))?;
    stream.set_write_timeout(Some(Duration::from_secs(2)))?;
    stream.write_all(&call.to_line())?;
    let mut answer = String::new();
    BufReader::new(stream).read_line(&mut answer)?;
    Ok(answer)
}

fn listen(door: &Path, calls: UnboundedSender<Call>) -> std::io::Result<()> {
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
                let mut line = Vec::new();
                let heard = BufReader::new(&stream).read_until(b'\n', &mut line);
                let Some(call) = heard.ok().and_then(|_| Call::from_line(&line)) else {
                    continue;
                };
                if calls.send(call).is_err() {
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
        let link = Call::Open(Some("a link".into()));
        assert_eq!(knock(&door, &link), Answer::Nobody);
        let (calls, mut answered) = unbounded_channel();
        listen(&door, calls).unwrap();
        let asked = [link, Call::Open(None), Call::Do(Command::Like)];
        for call in asked {
            assert_eq!(knock(&door, &call), Answer::Done);
            assert_eq!(answered.try_recv().unwrap(), call);
        }
    }

    #[test]
    fn what_a_crash_leaves_behind_is_no_obstacle() {
        let door = new_door("crash");
        drop(socket::bind(&door).unwrap());
        assert!(door.exists() && knock(&door, &Call::Open(None)) == Answer::Nobody);
        listen(&door, unbounded_channel().0).unwrap();
        assert!(socket::connect(&door).is_ok());
    }

    /// Version 0.2.0 reads with `read_line`, and shows its window for whatever that gives it.
    #[test]
    fn an_older_version_does_not_take_a_command_for_a_link() {
        for (command, name, _) in Command::ALL {
            let line = Call::Do(command).to_line();
            assert!(line.as_slice().read_line(&mut String::new()).is_err());
            assert_eq!(Call::from_line(&line), Some(Call::Do(command)), "{name}");
        }
        assert_eq!(Call::from_line(b"\xffof a later version\n"), None);
    }
}
