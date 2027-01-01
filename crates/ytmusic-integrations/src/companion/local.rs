//! The way in for programs on this computer: a socket, or a pipe on Windows, that tells them what plays. It
//! speaks YTMDesktop's language and takes no commands, so nobody has to be allowed first.
//!
//! All numbers are four bytes, the lowest first. A program says which version it wants and hears every change
//! from then on. It has to say that it is still there every 30 seconds.

use super::api::state_of;
use super::{API_VERSION, Shared};
use serde_json::Value;
use std::io::{Error, ErrorKind, Result};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::time::timeout;

const HELLO: i32 = 0;
const SELECT_VERSION: i32 = 1;
const EVENT: i32 = 2;
const PING: i32 = 3;
const PONG: i32 = 4;
const LONGEST_VERSION: i32 = 255;
const PING_WITHIN: Duration = Duration::from_secs(30);
const TRIES: usize = 10;
const TRY_AGAIN: Duration = Duration::from_millis(200);

/// Where programs look for YTMDesktop.
pub(super) fn place() -> PathBuf {
    if cfg!(windows) {
        return PathBuf::from(r"\\.\pipe\ytmdesktop-ipc");
    }
    let folders = ["XDG_RUNTIME_DIR", "TMPDIR", "TMP", "TEMP"];
    let folder = folders.into_iter().filter_map(std::env::var_os);
    let folder = folder
        .map(PathBuf::from)
        .find(|folder| folder.is_absolute());
    let folder = folder.unwrap_or_else(|| PathBuf::from("/tmp"));
    folder.join("ytmdesktop-ipc")
}

pub(super) async fn listen(place: PathBuf, shared: Arc<Shared>) {
    let mut stop = shared.stop.clone();
    let let_in = async {
        let mut door = open(&place).await?;
        loop {
            let program = door.next().await?;
            tokio::spawn(talk(program, Arc::clone(&shared)));
        }
    };
    let ended: Result<()> = tokio::select! {
        ended = let_in => ended,
        _ = stop.wait_for(|stop| *stop) => return,
    };
    if let Err(why) = ended {
        tracing::warn!("programs on this computer do not get in: {why}");
    }
}

/// The server before this one may take a moment to leave.
async fn open(place: &Path) -> Result<door::Door> {
    for _ in 0..TRIES {
        if let Ok(door) = door::Door::new(place) {
            return Ok(door);
        }
        tokio::time::sleep(TRY_AGAIN).await;
    }
    door::Door::new(place)
}

async fn talk(program: impl AsyncRead + AsyncWrite, shared: Arc<Shared>) {
    let (mut hear, mut say) = tokio::io::split(program);
    let (tell, mut said) = tokio::sync::mpsc::channel(8);
    let listen = async {
        while let Ok(words) = Said::read(&mut hear).await {
            if tell.send(words).await.is_err() {
                break;
            }
        }
        // It has gone, or says what nobody understands
        drop(tell);
    };
    let answer = async {
        let mut now = shared.now.clone();
        let mut listens = false;
        let mut is_there = true;
        let mut checks = tokio::time::interval(PING_WITHIN);
        checks.reset();
        loop {
            tokio::select! {
                words = said.recv() => match words {
                    Some(Said::Version(version)) if !listens && version == API_VERSION => {
                        listens = true;
                        now.mark_changed();
                    }
                    Some(Said::Ping) => {
                        is_there = true;
                        timeout(PING_WITHIN, say.write_all(&PONG.to_le_bytes())).await??;
                    }
                    Some(Said::Hello) => {}
                    Some(Said::Version(_)) | None => break,
                },
                changed = now.changed(), if listens => {
                    if changed.is_err() {
                        break;
                    }
                    let state = state_of(&now.borrow_and_update());
                    timeout(PING_WITHIN, say.write_all(&event("state-update", &state))).await??;
                }
                _ = checks.tick() => if !std::mem::take(&mut is_there) {
                    break;
                },
            }
        }
        say.shutdown().await
    };
    let mut stop = shared.stop.clone();
    tokio::select! {
        () = async { listen.await; std::future::pending().await } => {}
        // It may not be listening any more, so nothing waits for it for long
        _ = answer => {}
        _ = stop.wait_for(|stop| *stop) => {}
    }
}

fn event(name: &str, about: &Value) -> Vec<u8> {
    let about = about.to_string();
    let long = |words: &str| i32::try_from(words.len()).unwrap_or(i32::MAX).to_le_bytes();
    let head = [EVENT.to_le_bytes(), long(name), long(&about)].concat();
    [&head, name.as_bytes(), about.as_bytes()].concat()
}

enum Said {
    Hello,
    Version(String),
    Ping,
}

impl Said {
    async fn read(from: &mut (impl AsyncRead + Unpin)) -> Result<Self> {
        match from.read_i32_le().await? {
            HELLO => Ok(Self::Hello),
            PING => Ok(Self::Ping),
            SELECT_VERSION => {
                let long = from.read_i32_le().await?;
                let long = Some(long).filter(|long| (0..=LONGEST_VERSION).contains(long));
                let long = long.ok_or(ErrorKind::InvalidData)?;
                let mut version = vec![0; long as usize];
                from.read_exact(&mut version).await?;
                let version = String::from_utf8(version);
                version.map(Self::Version).map_err(Error::other)
            }
            _ => Err(ErrorKind::InvalidData.into()),
        }
    }
}

#[cfg(unix)]
mod door {
    use std::io::{ErrorKind, Result};
    use std::os::unix::fs::PermissionsExt;
    use std::path::{Path, PathBuf};
    use tokio::net::{UnixListener, UnixStream};

    pub(super) struct Door {
        listener: UnixListener,
        place: PathBuf,
    }

    impl Door {
        pub(super) fn new(place: &Path) -> Result<Self> {
            // YTMDesktop itself may be running
            if std::os::unix::net::UnixStream::connect(place).is_ok() {
                return Err(ErrorKind::AddrInUse.into());
            }
            // Left behind by one that is gone
            let _ = std::fs::remove_file(place);
            let listener = UnixListener::bind(place)?;
            std::fs::set_permissions(place, PermissionsExt::from_mode(0o600))?;
            let place = place.to_owned();
            Ok(Self { listener, place })
        }

        pub(super) async fn next(&mut self) -> Result<UnixStream> {
            Ok(self.listener.accept().await?.0)
        }
    }

    impl Drop for Door {
        fn drop(&mut self) {
            let _ = std::fs::remove_file(&self.place);
        }
    }
}

#[cfg(windows)]
mod door {
    use std::ffi::OsString;
    use std::io::Result;
    use std::path::Path;
    use tokio::net::windows::named_pipe::{NamedPipeServer, ServerOptions};

    /// The pipe that the next program gets. There always has to be one.
    pub(super) struct Door {
        pipe: NamedPipeServer,
        place: OsString,
    }

    impl Door {
        pub(super) fn new(place: &Path) -> Result<Self> {
            let place = place.as_os_str().to_owned();
            let mut first = ServerOptions::new();
            let pipe = first.first_pipe_instance(true).create(&place)?;
            Ok(Self { pipe, place })
        }

        pub(super) async fn next(&mut self) -> Result<NamedPipeServer> {
            self.pipe.connect().await?;
            let after = ServerOptions::new().create(&self.place)?;
            Ok(std::mem::replace(&mut self.pipe, after))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::duplex;
    use tokio::sync::watch;
    use ytmusic_core::PlayerSnapshot;

    async fn heard(program: &mut (impl AsyncRead + Unpin)) -> Value {
        assert_eq!(program.read_i32_le().await.unwrap(), EVENT);
        let name = program.read_i32_le().await.unwrap();
        let about = program.read_i32_le().await.unwrap();
        let mut words = vec![0; (name + about) as usize];
        program.read_exact(&mut words).await.unwrap();
        let (name, about) = words.split_at(name as usize);
        assert_eq!(name, b"state-update");
        serde_json::from_slice(about).unwrap()
    }

    fn version(name: &str) -> Vec<u8> {
        let long = (name.len() as i32).to_le_bytes();
        [&SELECT_VERSION.to_le_bytes(), &long, name.as_bytes()].concat()
    }

    #[tokio::test]
    async fn a_program_hears_every_change() {
        let (now, seen) = watch::channel(PlayerSnapshot::default());
        let (stop, stopped) = watch::channel(false);
        let shared = Arc::new(Shared::for_tests(seen, stopped));
        let (mut program, app) = duplex(1 << 16);
        let talking = tokio::spawn(talk(app, Arc::clone(&shared)));
        // In two pieces
        let wanted = version("v1");
        program.write_all(&wanted[..6]).await.unwrap();
        tokio::task::yield_now().await;
        program.write_all(&wanted[6..]).await.unwrap();
        assert_eq!(heard(&mut program).await["player"]["volume"], 0);
        now.send_modify(|now| now.volume = 0.4);
        assert_eq!(heard(&mut program).await["player"]["volume"], 40);
        program.write_all(&PING.to_le_bytes()).await.unwrap();
        assert_eq!(program.read_i32_le().await.unwrap(), PONG);
        drop(program);
        talking.await.unwrap();

        let (mut program, app) = duplex(1 << 16);
        tokio::spawn(talk(app, Arc::clone(&shared)));
        program.write_all(&version("v9")).await.unwrap();
        assert!(program.read_i32_le().await.is_err());

        // One that never reads what it asked for does not keep the server from ending
        let (mut program, app) = duplex(16);
        let talking = tokio::spawn(talk(app, shared));
        program.write_all(&version("v1")).await.unwrap();
        tokio::time::sleep(Duration::from_millis(20)).await;
        stop.send_replace(true);
        timeout(Duration::from_secs(1), talking)
            .await
            .unwrap()
            .unwrap();
    }
}
