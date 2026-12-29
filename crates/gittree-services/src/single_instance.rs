//! One running copy per user: a second start hands its request to the first.

use gittree_core::{Error, Result};
use interprocess::local_socket::{ListenerOptions, Name, Stream, prelude::*};
use serde::{Deserialize, Serialize};
use std::fs::{File, OpenOptions, TryLockError};
use std::io::{BufRead, BufReader, Read, Write};
use std::path::Path;
use std::time::{Duration, Instant};

/// Request of another start.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Message {
    /// Show the window, and open a link when there is one.
    Open(Option<String>),
    /// Another version was started, for example after an update: close, so
    /// that it can take over.
    Leave,
}

/// Holds the place until it is dropped.
#[derive(Debug)]
pub struct Instance {
    _lock: File,
}

#[derive(Serialize, Deserialize)]
struct Request {
    version: String,
    link: Option<String>,
}

const LEAVING: &str = "leaving";
const PATIENCE: Duration = Duration::from_secs(10);

/// None when another copy is running and got the request.
pub fn claim(
    data: &Path,
    version: &str,
    link: Option<String>,
    on_message: impl Fn(Message) + Send + 'static,
) -> Result<Option<Instance>> {
    std::fs::create_dir_all(data)?;
    let lock = OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(data.join("gittree.lock"))?;
    let deadline = Instant::now() + PATIENCE;
    let request = Request {
        version: version.to_owned(),
        link,
    };
    let mut leaving = false;
    loop {
        match lock.try_lock() {
            Ok(()) => {
                listen(data, version.to_owned(), on_message)?;
                return Ok(Some(Instance { _lock: lock }));
            }
            Err(TryLockError::Error(error)) => return Err(error.into()),
            Err(TryLockError::WouldBlock) if Instant::now() > deadline => {
                return Err(Error::Io(
                    "Another copy of GitTree does not answer".to_owned(),
                ));
            }
            Err(TryLockError::WouldBlock) => {}
        }
        // The other copy may still be starting, or closing.
        if !leaving {
            match send(data, &request) {
                Ok(answer) if answer == LEAVING => leaving = true,
                Ok(_) => return Ok(None),
                Err(error) => log::debug!("The other copy does not answer yet: {error}"),
            }
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn send(data: &Path, request: &Request) -> std::io::Result<String> {
    let mut stream = Stream::connect(name(data)?)?;
    writeln!(stream, "{}", serde_json::to_string(request)?)?;
    let mut answer = String::new();
    BufReader::new(stream).read_line(&mut answer)?;
    match answer.trim() {
        "" => Err(std::io::ErrorKind::UnexpectedEof.into()),
        answer => Ok(answer.to_owned()),
    }
}

fn listen(
    data: &Path,
    version: String,
    on_message: impl Fn(Message) + Send + 'static,
) -> Result<()> {
    // Left behind by a copy that crashed: the lock says nobody uses it.
    #[cfg(unix)]
    let _ = std::fs::remove_file(socket(data));
    // Windows frees the name of a closing copy a moment after its lock.
    let deadline = Instant::now() + PATIENCE;
    let listener = loop {
        match ListenerOptions::new().name(name(data)?).create_sync() {
            Err(error)
                if error.kind() == std::io::ErrorKind::PermissionDenied
                    && Instant::now() < deadline =>
            {
                std::thread::sleep(Duration::from_millis(50));
            }
            listener => break listener?,
        }
    };
    std::thread::spawn(move || {
        for stream in listener.incoming().filter_map(Result::ok) {
            let mut stream = BufReader::new(stream);
            let mut line = String::new();
            let read = stream.by_ref().take(64 * 1024).read_line(&mut line);
            let Ok(request) = read.map(|_| serde_json::from_str::<Request>(&line)) else {
                continue;
            };
            let Ok(request) = request else { continue };
            let leave = request.version != version;
            let answer = if leave { LEAVING } else { "ok" };
            if writeln!(stream.get_mut(), "{answer}").is_ok() {
                on_message(if leave {
                    Message::Leave
                } else {
                    Message::Open(request.link)
                });
                // The name is for the new version now.
                if leave {
                    break;
                }
            }
        }
    });
    Ok(())
}

/// Below the data folder, where only the user can connect.
#[cfg(unix)]
fn socket(data: &Path) -> std::path::PathBuf {
    data.join("gittree.sock")
}

#[cfg(unix)]
fn name(data: &Path) -> std::io::Result<Name<'static>> {
    use interprocess::local_socket::GenericFilePath;
    socket(data).to_fs_name::<GenericFilePath>()
}

#[cfg(windows)]
fn name(data: &Path) -> std::io::Result<Name<'static>> {
    use interprocess::local_socket::GenericNamespaced;
    use sha2::Digest;
    let hash = sha2::Sha256::digest(data.to_string_lossy().to_lowercase().as_bytes());
    format!("gittree-{}", &crate::updates::hex(&hash)[..32]).to_ns_name::<GenericNamespaced>()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;

    #[test]
    fn the_second_start_hands_over() {
        let directory = tempfile::tempdir().unwrap();
        let (sender, messages) = mpsc::channel();
        let start = |version: &str, link: Option<&str>| {
            let sender = sender.clone();
            let link = link.map(str::to_owned);
            claim(directory.path(), version, link, move |message| {
                sender.send(message).unwrap()
            })
        };
        let first = start("1", None).unwrap();
        assert!(first.is_some());
        let link = "gittree://open?path=/a";
        assert!(start("1", Some(link)).unwrap().is_none());
        let wait = Duration::from_secs(5);
        assert_eq!(
            messages.recv_timeout(wait).unwrap(),
            Message::Open(Some(link.into()))
        );

        // A new version waits until the old one is gone.
        std::thread::scope(|scope| {
            let new = scope.spawn(|| start("2", None).unwrap());
            assert_eq!(messages.recv_timeout(wait).unwrap(), Message::Leave);
            drop(first);
            assert!(new.join().unwrap().is_some());
        });
    }
}
