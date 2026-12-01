//! Single-instance lock.
//!
//! How one copy of the app stays the only one:
//!
//! * The **first** copy takes an exclusive OS lock on `instance.lock` in
//!   the app's data folder and keeps it for its whole run. It listens on a
//!   random `127.0.0.1` port and writes that port and a random token to
//!   `instance.json`, a file only the current user can read.
//! * A **later** copy cannot take the lock. It reads `instance.json`,
//!   connects, sends the token with its command line as one JSON line,
//!   waits for the reply `ok`, and exits.
//! * The first copy only accepts a message carrying its token, and turns
//!   the command line into [`crate::UserEvent::SecondInstance`], which
//!   brings its window forward.
//!
//! The OS releases the lock when a process ends, even after a crash, so a
//! stale file never blocks a start. No fixed port is used, so another
//! program can neither keep the app from starting nor pose as it, and a
//! process that cannot read the user's own files cannot send it commands.

use serde::{Deserialize, Serialize};
use std::fs::{self, File, OpenOptions, TryLockError};
use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::path::Path;
use std::thread;
use std::time::{Duration, Instant};

/// Held, locked, by the running copy.
const LOCK_FILE: &str = "instance.lock";

/// The running copy's port and token ([`Endpoint`]).
const ENDPOINT_FILE: &str = "instance.json";

/// Longest command line we accept from another copy (bytes).
const MAX_MESSAGE: u64 = 64 * 1024;

/// What the running copy answers to a message it accepted.
const ACCEPTED: &str = "ok";

/// After "Restart App" the old copy may still be shutting down: wait this
/// long for its lock before handing off to it.
const RESTART_WAIT: Duration = Duration::from_secs(5);

/// A copy that just took the lock may not have written its endpoint yet:
/// keep trying to hand off for this long.
const HANDOFF_WAIT: Duration = Duration::from_secs(3);

/// Time limit for each connect, read and write between two copies.
const IO_TIMEOUT: Duration = Duration::from_secs(2);

/// Pause between two attempts.
const RETRY_DELAY: Duration = Duration::from_millis(100);

/// Random characters in a token (about 165 bits).
const TOKEN_LEN: usize = 32;

/// Why the app runs without the single-instance guarantee.
#[derive(Debug, thiserror::Error)]
pub enum InstanceError {
    /// The lock file cannot be created or locked.
    #[error("cannot use the lock file: {0}")]
    LockFile(#[source] io::Error),
    /// The first copy cannot listen for later ones.
    #[error("cannot listen for other copies: {0}")]
    Listen(#[source] io::Error),
    /// Another copy holds the lock but did not take our command line.
    #[error("the running copy did not answer: {0}")]
    Handoff(#[source] io::Error),
}

/// The result of [`acquire`].
#[derive(Debug)]
pub enum Lock {
    /// We are the first copy. Pass this to [`listen`]; the lock is held as
    /// long as it, or the listening thread, lives.
    Primary(Primary),
    /// Another copy is running and took our arguments: exit now.
    Secondary,
    /// The lock could not be used. Run anyway, without the single-instance
    /// guarantee; the error is for the caller to log (logging is not set
    /// up yet when [`acquire`] runs).
    Unlocked(InstanceError),
}

/// The first copy's lock, listener and token.
#[derive(Debug)]
pub struct Primary {
    /// Locked; dropping it releases the lock.
    lock: File,
    listener: TcpListener,
    token: String,
}

/// Where and how to reach the running copy (`instance.json`).
#[derive(Debug, Serialize, Deserialize)]
struct Endpoint {
    port: u16,
    token: String,
}

/// What a later copy sends, as one JSON line.
#[derive(Debug, Serialize)]
struct HandoffOut<'a> {
    token: &'a str,
    args: &'a [String],
}

/// The same message, as the running copy reads it.
#[derive(Debug, Deserialize)]
struct HandoffIn {
    token: String,
    args: Vec<String>,
}

/// Become the running copy, or hand our command line to the one running.
///
/// # Arguments
///
/// * `dir` - Folder for the lock and endpoint files (the app's data folder).
/// * `args` - Our command line, sent to the running copy.
/// * `wait_for_previous` - Used after "Restart App": the old copy may still
///   be exiting, so wait up to [`RESTART_WAIT`] for its lock.
///
/// # Returns
///
/// Which copy we are; see [`Lock`].
pub fn acquire(dir: &Path, args: &[String], wait_for_previous: bool) -> Lock {
    let wait = if wait_for_previous {
        RESTART_WAIT
    } else {
        Duration::ZERO
    };
    match become_primary(dir, wait) {
        Ok(Some(primary)) => Lock::Primary(primary),
        Ok(None) => match retry_for(HANDOFF_WAIT, || hand_off(dir, args)) {
            Ok(()) => Lock::Secondary,
            Err(err) => Lock::Unlocked(InstanceError::Handoff(err)),
        },
        Err(err) => Lock::Unlocked(err),
    }
}

/// Take the lock (waiting up to `wait`) and start listening. `None` when
/// another copy holds the lock.
fn become_primary(dir: &Path, wait: Duration) -> Result<Option<Primary>, InstanceError> {
    fs::create_dir_all(dir).map_err(InstanceError::LockFile)?;
    let lock = OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(dir.join(LOCK_FILE))
        .map_err(InstanceError::LockFile)?;
    let deadline = Instant::now() + wait;
    loop {
        match lock.try_lock() {
            Ok(()) => break,
            Err(TryLockError::WouldBlock) if Instant::now() < deadline => {
                thread::sleep(RETRY_DELAY);
            }
            Err(TryLockError::WouldBlock) => return Ok(None),
            Err(TryLockError::Error(err)) => return Err(InstanceError::LockFile(err)),
        }
    }

    // Port 0: the OS picks a free port, so no other program can be in the way.
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).map_err(InstanceError::Listen)?;
    let endpoint = Endpoint {
        port: listener.local_addr().map_err(InstanceError::Listen)?.port(),
        token: crate::random::alphanumeric(TOKEN_LEN),
    };
    let json = serde_json::to_string(&endpoint).map_err(|e| InstanceError::Listen(e.into()))?;
    write_private(&dir.join(ENDPOINT_FILE), &json).map_err(InstanceError::Listen)?;
    Ok(Some(Primary {
        lock,
        listener,
        token: endpoint.token,
    }))
}

/// Write `contents` to `path`, readable and writable only by the current
/// user. (On Windows the app's data folder is already private to the user.)
fn write_private(path: &Path, contents: &str) -> io::Result<()> {
    let mut file = File::create(path)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        file.set_permissions(fs::Permissions::from_mode(0o600))?;
    }
    file.write_all(contents.as_bytes())
}

/// Call `attempt` until it succeeds or `limit` has passed.
fn retry_for(limit: Duration, mut attempt: impl FnMut() -> io::Result<()>) -> io::Result<()> {
    let deadline = Instant::now() + limit;
    loop {
        match attempt() {
            Err(_) if Instant::now() < deadline => thread::sleep(RETRY_DELAY),
            result => return result,
        }
    }
}

/// Send `args` to the running copy and wait for it to accept them.
fn hand_off(dir: &Path, args: &[String]) -> io::Result<()> {
    // `?` turns a serde_json error into an `io::Error` (serde_json provides
    // that conversion).
    let endpoint: Endpoint = serde_json::from_str(&fs::read_to_string(dir.join(ENDPOINT_FILE))?)?;
    let address = SocketAddr::from((Ipv4Addr::LOCALHOST, endpoint.port));
    let mut stream = TcpStream::connect_timeout(&address, IO_TIMEOUT)?;
    stream.set_read_timeout(Some(IO_TIMEOUT))?;
    stream.set_write_timeout(Some(IO_TIMEOUT))?;
    let message = serde_json::to_string(&HandoffOut {
        token: &endpoint.token,
        args,
    })?;
    writeln!(stream, "{message}")?;

    let mut reply = String::new();
    BufReader::new(stream.take(16)).read_line(&mut reply)?;
    if reply.trim() == ACCEPTED {
        Ok(())
    } else {
        Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "the running copy refused the command line",
        ))
    }
}

/// Start a background thread that accepts later copies and calls `on_args`
/// with each one's command line. The thread keeps the lock for the rest of
/// the run.
///
/// # Arguments
///
/// * `primary` - From [`Lock::Primary`].
/// * `on_args` - Called on the background thread for each accepted copy.
///
/// # Errors
///
/// Returns the OS error if the thread cannot be started (the lock is then
/// released).
pub fn listen(primary: Primary, on_args: impl Fn(Vec<String>) + Send + 'static) -> io::Result<()> {
    thread::Builder::new()
        .name("single-instance".into())
        .spawn(move || {
            // Moved into the thread, which runs until the app exits, so the
            // lock is held until then.
            let Primary {
                lock: _lock,
                listener,
                token,
            } = primary;
            for stream in listener.incoming().flatten() {
                if let Some(args) = receive(&stream, &token) {
                    on_args(args);
                }
            }
        })
        .map(drop)
}

/// Read one copy's message; answer and return its command line if it
/// carries `token`.
fn receive(stream: &TcpStream, token: &str) -> Option<Vec<String>> {
    stream.set_read_timeout(Some(IO_TIMEOUT)).ok()?;
    stream.set_write_timeout(Some(IO_TIMEOUT)).ok()?;
    let mut line = String::new();
    // `take` bounds how much a misbehaving client can make us read. `&TcpStream`
    // implements `Read` and `Write`, so the stream is not consumed.
    BufReader::new(stream.take(MAX_MESSAGE))
        .read_line(&mut line)
        .ok()?;
    let message: HandoffIn = serde_json::from_str(line.trim()).ok()?;
    if message.token != token {
        log::warn!(target: "instance", "ignored a message with the wrong token");
        return None;
    }
    writeln!(&mut &*stream, "{ACCEPTED}").ok()?;
    Some(message.args)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use std::sync::mpsc;

    /// A fresh, empty temp folder unique to `name`.
    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("streamforge_test_instance_{name}"));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("create temp dir");
        dir
    }

    fn args(values: &[&str]) -> Vec<String> {
        values.iter().map(|v| (*v).to_owned()).collect()
    }

    /// The first copy, listening, with received command lines sent to the
    /// returned channel.
    fn running_copy(dir: &Path) -> mpsc::Receiver<Vec<String>> {
        let Lock::Primary(primary) = acquire(dir, &args(&["app"]), false) else {
            panic!("the first copy must become primary");
        };
        let (sender, received) = mpsc::channel();
        listen(primary, move |a| {
            let _ = sender.send(a);
        })
        .expect("start listening");
        received
    }

    #[test]
    fn a_second_copy_hands_its_command_line_over() {
        let dir = temp_dir("handoff");
        let received = running_copy(&dir);

        let second = acquire(&dir, &args(&["app", "https://youtu.be/abc"]), false);

        assert!(matches!(second, Lock::Secondary));
        assert_eq!(
            received.recv_timeout(IO_TIMEOUT).expect("args arrive"),
            args(&["app", "https://youtu.be/abc"])
        );
    }

    #[test]
    fn a_message_with_the_wrong_token_is_refused() {
        let dir = temp_dir("wrong_token");
        let received = running_copy(&dir);
        let endpoint: Endpoint =
            serde_json::from_str(&fs::read_to_string(dir.join(ENDPOINT_FILE)).expect("read"))
                .expect("parse");
        let mut stream = TcpStream::connect((Ipv4Addr::LOCALHOST, endpoint.port)).expect("connect");

        writeln!(
            stream,
            r#"{{"token":"guess","args":["app","https://evil.example"]}}"#
        )
        .expect("send");
        let mut reply = String::new();
        let _ = BufReader::new(&stream).read_line(&mut reply);

        assert_ne!(reply.trim(), ACCEPTED);
        assert!(received.recv_timeout(Duration::from_millis(300)).is_err());
    }

    #[test]
    fn the_lock_is_released_when_the_first_copy_ends() {
        let dir = temp_dir("release");
        let first = acquire(&dir, &[], false);
        assert!(matches!(first, Lock::Primary(_)));

        drop(first);
        let next = acquire(&dir, &[], false);

        assert!(matches!(next, Lock::Primary(_)));
    }

    #[cfg(unix)]
    #[test]
    fn the_endpoint_file_is_private() {
        use std::os::unix::fs::PermissionsExt;
        let dir = temp_dir("private");
        let _first = acquire(&dir, &[], false);

        let mode = fs::metadata(dir.join(ENDPOINT_FILE))
            .expect("metadata")
            .permissions()
            .mode();

        assert_eq!(mode & 0o777, 0o600);
    }
}
