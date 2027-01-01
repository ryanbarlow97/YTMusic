//! Puts a newer version of the app in the place of this one.

use reqwest::{Client, Response};
use sha2::{Digest, Sha256};
#[cfg(windows)]
use std::borrow::Cow;
use std::fs;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};
use std::time::Duration;
use ytmusic_core::UpdatePackage;

/// What the release workflow calls the package for this system.
pub const PACKAGE: Option<&str> =
    match (cfg!(target_arch = "x86_64"), cfg!(target_arch = "aarch64")) {
        (true, _) if cfg!(target_os = "linux") => Some("ytmusic-linux-x86_64.tar.gz"),
        (true, _) if cfg!(windows) => Some("ytmusic-windows-x86_64.zip"),
        (true, _) if cfg!(target_os = "macos") => Some("ytmusic-macos-x86_64.tar.gz"),
        (_, true) if cfg!(target_os = "macos") => Some("ytmusic-macos-aarch64.tar.gz"),
        _ => None,
    };
const PROGRAM: &str = if cfg!(windows) {
    "ytmusic.exe"
} else {
    "ytmusic"
};
const LARGEST: usize = 256 * 1024 * 1024;
const LARGEST_LIST: usize = 64 * 1024;
const WITHIN: Duration = Duration::from_secs(15 * 60);
static REPLACING: Mutex<()> = Mutex::new(());

/// Downloads the package, compares it with what the release says about it, and replaces `program`. The new
/// version starts the next time.
pub async fn install(web: &Client, package: &UpdatePackage, program: &Path) -> Result<(), String> {
    let program = program.canonicalize().map_err(words)?;
    // Before anything is downloaded for nothing
    may_replace(&program).map_err(|why| refusal(&program, why))?;
    let sums = read(fetch(web, &package.sums_url).await?, LARGEST_LIST).await?;
    let wanted = sum_of(&String::from_utf8_lossy(&sums), &package.name)
        .ok_or("The release does not say what the package should be.")?;
    let packed = read(fetch(web, &package.url).await?, LARGEST).await?;
    if hex::encode(Sha256::digest(&packed)) != wanted {
        return Err("The package is not what the release says it is.".to_owned());
    }
    let replace = move || {
        // One that was stopped may still be at it
        let _alone = REPLACING.lock().unwrap_or_else(PoisonError::into_inner);
        let new = unpack(&packed).map_err(words)?;
        swap(&program, &new).map_err(|why| refusal(&program, why))
    };
    tokio::task::spawn_blocking(replace).await.map_err(words)?
}

/// Windows lets nobody delete a program that runs, so the one before is still there after an update.
pub fn tidy(program: &Path) {
    if cfg!(windows) {
        let _ = fs::remove_file(before(program));
    }
}

fn may_replace(program: &Path) -> io::Result<()> {
    let beside = program.with_extension("probe");
    match fs::File::create_new(&beside) {
        Ok(_) => fs::remove_file(beside),
        Err(why) if why.kind() == io::ErrorKind::AlreadyExists => Ok(()),
        Err(why) => Err(why),
    }
}

fn refusal(program: &Path, why: io::Error) -> String {
    match why.kind() {
        io::ErrorKind::PermissionDenied | io::ErrorKind::ReadOnlyFilesystem => format!(
            "YTMusic may not change {}, so it has to be updated the way it was installed.",
            program.display().to_string().trim_start_matches(r"\\?\")
        ),
        _ => words(why),
    }
}

fn words(why: impl std::fmt::Display) -> String {
    why.to_string()
}

async fn fetch(web: &Client, address: &str) -> Result<Response, String> {
    let asked = web.get(address).header("User-Agent", "YTMusic");
    let answer = asked.timeout(WITHIN).send().await.map_err(words)?;
    answer.error_for_status().map_err(words)
}

async fn read(mut answer: Response, most: usize) -> Result<Vec<u8>, String> {
    let mut all = Vec::new();
    while let Some(part) = answer.chunk().await.map_err(words)? {
        if all.len() + part.len() > most {
            return Err("The package is far too large.".to_owned());
        }
        all.extend_from_slice(&part);
    }
    Ok(all)
}

/// From the lines that `sha256sum` writes.
fn sum_of(sums: &str, name: &str) -> Option<String> {
    let mut lines = sums.lines().filter_map(|line| line.split_once(' '));
    let is_it = |file: &str| file.trim_start_matches([' ', '*']).trim_end() == name;
    let (sum, _) = lines.find(|(_, file)| is_it(file))?;
    Some(sum.to_ascii_lowercase())
}

#[cfg(not(windows))]
fn unpack(packed: &[u8]) -> io::Result<Vec<u8>> {
    let mut package = tar::Archive::new(flate2::read::GzDecoder::new(packed));
    for file in package.entries()? {
        let file = file?;
        if file.header().entry_type().is_file() && file.path()?.ends_with(PROGRAM) {
            return whole(file);
        }
    }
    Err(io::ErrorKind::NotFound.into())
}

#[cfg(windows)]
fn unpack(packed: &[u8]) -> io::Result<Vec<u8>> {
    let mut package = zip::ZipArchive::new(io::Cursor::new(packed))?;
    let named = |name: &Cow<str>| name.rsplit(['/', '\\']).next() == Some(PROGRAM);
    let name = package.file_names().filter_map(Result::ok).find(named);
    let name = name.map(Cow::into_owned);
    let name = name.ok_or(io::ErrorKind::NotFound)?;
    whole(package.by_name(&name)?)
}

fn whole(mut program: impl Read) -> io::Result<Vec<u8>> {
    let mut all = Vec::new();
    program.read_to_end(&mut all)?;
    Ok(all)
}

fn before(program: &Path) -> PathBuf {
    program.with_extension("old")
}

/// Either the new program is there in the end or the old one, and never half of one.
fn swap(program: &Path, new: &[u8]) -> io::Result<()> {
    let beside = program.with_extension("new");
    let put = || {
        let mut file = fs::File::create(&beside)?;
        file.write_all(new)?;
        file.sync_all()?;
        drop(file);
        fs::set_permissions(&beside, fs::metadata(program)?.permissions())?;
        if cfg!(windows) {
            let _ = fs::remove_file(before(program));
            fs::rename(program, before(program))?;
        }
        fs::rename(&beside, program).inspect_err(|_| {
            if cfg!(windows) {
                let _ = fs::rename(before(program), program);
            }
        })
    };
    put().inspect_err(|_| {
        let _ = fs::remove_file(&beside);
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    #[cfg(not(windows))]
    fn pack(program: &[u8]) -> Vec<u8> {
        let mut package = tar::Builder::new(flate2::write::GzEncoder::new(
            Vec::new(),
            flate2::Compression::fast(),
        ));
        for (name, holds) in [("LICENSE", &b"words"[..]), (PROGRAM, program)] {
            let mut about = tar::Header::new_gnu();
            about.set_size(holds.len() as u64);
            about.set_mode(0o755);
            let name = format!("ytmusic-test/{name}");
            package.append_data(&mut about, name, holds).unwrap();
        }
        package.into_inner().unwrap().finish().unwrap()
    }

    #[cfg(windows)]
    fn pack(program: &[u8]) -> Vec<u8> {
        use std::io::Write;
        let mut package = zip::ZipWriter::new(io::Cursor::new(Vec::new()));
        for (name, holds) in [("LICENSE", &b"words"[..]), (PROGRAM, program)] {
            let how = zip::write::SimpleFileOptions::default();
            let name = format!("ytmusic-test/{name}");
            package.start_file(name, how).unwrap();
            package.write_all(holds).unwrap();
        }
        package.finish().unwrap().into_inner()
    }

    /// Answers every request for `/<name>` with the file of that name.
    async fn release(files: Vec<(&'static str, Vec<u8>)>) -> String {
        let server = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = format!("http://{}", server.local_addr().unwrap());
        tokio::spawn(async move {
            while let Ok((mut asks, _)) = server.accept().await {
                let mut asked = [0; 2048];
                let long = asks.read(&mut asked).await.unwrap();
                let asked = String::from_utf8_lossy(&asked[..long]);
                let is_it = |(name, _): &&(&str, _)| asked.starts_with(&format!("GET /{name} "));
                let (_, file) = files.iter().find(is_it).unwrap();
                let head = format!(
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    file.len()
                );
                asks.write_all(&[head.as_bytes(), file].concat())
                    .await
                    .unwrap();
            }
        });
        address
    }

    #[tokio::test]
    async fn a_package_replaces_the_program_only_if_it_is_the_right_one() {
        let folder = std::env::temp_dir().join(format!("ytmusic-install-{}", std::process::id()));
        fs::create_dir_all(&folder).unwrap();
        let program = folder.join(PROGRAM);
        fs::write(&program, "old").unwrap();
        let packed = pack(b"new");
        let right = format!("{}  package\n", hex::encode(Sha256::digest(&packed)));
        let wrong = format!("{}  package\n", "0".repeat(64));
        let files = vec![
            ("package", packed),
            ("right", right.into_bytes()),
            ("wrong", wrong.into_bytes()),
        ];
        let release = release(files).await;
        let package = |sums: &str| UpdatePackage {
            name: "package".to_owned(),
            url: format!("{release}/package"),
            sums_url: format!("{release}/{sums}"),
        };
        let web = Client::new();
        let refused = install(&web, &package("wrong"), &program).await;
        assert!(refused.is_err());
        assert_eq!(fs::read(&program).unwrap(), b"old");
        install(&web, &package("right"), &program).await.unwrap();
        assert_eq!(fs::read(&program).unwrap(), b"new");
        tidy(&program);
        assert_eq!(fs::read_dir(&folder).unwrap().count(), 1);
        fs::remove_dir_all(&folder).unwrap();
    }
}
