//! Private per-user local delivery, two ways.
//!
//! Each app is a server on its own Unix socket in one private directory
//! (`$XDG_RUNTIME_DIR/inca-klay-bridge/`, mode 0700; `INCA_KLAY_BRIDGE_DIR` overrides it
//! for tests): `inca.sock` and `klay.sock`. A request is one JSON line:
//!
//! ```text
//! {"protocol_major":1,"protocol_minor":0,"from":"inca","request":{"op":"push","path":"…/x.incaklay","mode":"new"}}
//! ```
//!
//! - `hello`: is the app there, and which version.
//! - `push`: a package file in the directory (written by the sender) for the receiver to
//!   add (`new`) or to apply to the linked items (`update`, which adds what it does not
//!   know).
//! - `pull`: ask the receiver to push the given links (all its links when empty) back.
//!
//! The reply is one JSON line too. For a push it comes once the package is read and
//! checked; the receiver then applies it on its UI thread (queued while the user is in the
//! middle of an edit). The peer must be the same user (`SO_PEERCRED` on Linux).
use crate::Package;
use serde::{Deserialize, Serialize};
use std::{
    path::{Path, PathBuf},
    sync::{Arc, mpsc},
};

/// One end of the bridge.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Endpoint {
    Inca,
    Klay,
}

impl Endpoint {
    pub fn label(self) -> &'static str {
        match self {
            Endpoint::Inca => "Inca",
            Endpoint::Klay => "Klay",
        }
    }
    pub fn other(self) -> Endpoint {
        match self {
            Endpoint::Inca => Endpoint::Klay,
            Endpoint::Klay => Endpoint::Inca,
        }
    }
    fn socket_name(self) -> &'static str {
        match self {
            Endpoint::Inca => "inca.sock",
            Endpoint::Klay => "klay.sock",
        }
    }
}

/// What a pushed package asks for.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PushMode {
    /// Add every object as a new linked item (Send to Inca, Send to Klay).
    New,
    /// Apply each object to the item with its link id; add those the receiver has no link
    /// for (Update in Inca, a pull's answer).
    Update,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum Request {
    Hello,
    Push { path: PathBuf, mode: PushMode },
    Pull { links: Vec<String> },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct Envelope {
    protocol_major: u32,
    protocol_minor: u32,
    from: Endpoint,
    request: Request,
}

/// The receiver's answer.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Reply {
    pub ok: bool,
    /// Objects accepted (push) or links it will send (pull).
    pub accepted: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    pub app: Endpoint,
    /// "Klay 0.50.2".
    pub producer: String,
    pub protocol_major: u32,
    pub protocol_minor: u32,
}

/// Something that arrived for the app, in order.
#[derive(Debug)]
pub enum Incoming {
    Package { package: Package, mode: PushMode, from: Endpoint },
    Pull { links: Vec<String>, from: Endpoint },
}

#[derive(Debug, Clone, PartialEq)]
pub enum SendError {
    /// Nothing listens on the other app's socket.
    Unavailable(Endpoint),
    /// It answered with an error.
    Rejected(String),
    Transport(String),
}

impl std::fmt::Display for SendError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Unavailable(e) => write!(f, "{} is not running", e.label()),
            Self::Rejected(s) | Self::Transport(s) => write!(f, "{s}"),
        }
    }
}

/// Called after something was queued on `Server::incoming`, to wake the UI thread.
pub type Wake = Arc<dyn Fn() + Send + Sync>;

/// The bridge directory: `INCA_KLAY_BRIDGE_DIR` when set, else
/// `$XDG_RUNTIME_DIR/inca-klay-bridge`, else a per-user folder in the temp directory.
/// Created private (0700) when missing; refused when it is not private to this user.
pub fn directory() -> Result<PathBuf, String> {
    let dir = match std::env::var_os("INCA_KLAY_BRIDGE_DIR") {
        Some(d) => PathBuf::from(d),
        None => platform::runtime_root()?.join("inca-klay-bridge"),
    };
    prepare(&dir)?;
    Ok(dir)
}

/// Make `dir` a private bridge directory (create it 0700) or check that it is one.
pub fn prepare(dir: &Path) -> Result<(), String> {
    platform::secure_directory(dir)
}

/// Whether `to` answers on its socket in `dir`.
pub fn running(dir: &Path, to: Endpoint) -> bool {
    platform::connect(dir, to).is_ok()
}

/// Ask `to` whether it is there and which version it runs.
pub fn hello(dir: &Path, from: Endpoint, to: Endpoint) -> Result<Reply, SendError> {
    platform::request(dir, from, to, &Request::Hello, std::time::Duration::from_secs(3))
}

/// Write `package` into `dir` and push it to `to`; the file is removed afterwards.
/// Returns how many objects `to` accepted.
pub fn push(dir: &Path, from: Endpoint, to: Endpoint, package: &Package, mode: PushMode) -> Result<usize, SendError> {
    let path = dir.join(format!("{}.{}", package.manifest.transfer_id, crate::EXTENSION));
    crate::write_package(&path, package).map_err(SendError::Transport)?;
    let r = platform::request(dir, from, to, &Request::Push { path: path.clone(), mode }, std::time::Duration::from_secs(180));
    let _ = std::fs::remove_file(&path);
    r.map(|r| r.accepted)
}

/// Ask `to` to push these links (all of its links when empty) back to `from`.
pub fn pull(dir: &Path, from: Endpoint, to: Endpoint, links: Vec<String>) -> Result<usize, SendError> {
    platform::request(dir, from, to, &Request::Pull { links }, std::time::Duration::from_secs(10)).map(|r| r.accepted)
}

/// This app's end of the bridge: listens until dropped.
pub struct Server {
    pub incoming: mpsc::Receiver<Incoming>,
    pub dir: PathBuf,
    pub me: Endpoint,
    #[cfg(unix)]
    stop: Arc<std::sync::atomic::AtomicBool>,
}

impl Server {
    /// Listen as `me` in `dir`. A stale socket left by a crashed run is replaced; one an
    /// app still answers on is not (another copy of the app has the bridge).
    pub fn bind(dir: &Path, me: Endpoint, producer: String, wake: Option<Wake>) -> Result<Server, String> {
        platform::bind(dir, me, producer, wake)
    }
}

#[cfg(unix)]
impl Drop for Server {
    fn drop(&mut self) {
        self.stop.store(true, std::sync::atomic::Ordering::Relaxed);
        let socket = self.dir.join(self.me.socket_name());
        let _ = std::os::unix::net::UnixStream::connect(&socket);
        let _ = std::fs::remove_file(socket);
    }
}

const MAX_LINE: u64 = 64 * 1024;

#[cfg(unix)]
mod platform {
    use super::*;
    use std::{
        io::{BufRead, BufReader, Read, Write},
        os::unix::{
            fs::{FileTypeExt, MetadataExt, PermissionsExt},
            net::{UnixListener, UnixStream},
        },
        sync::atomic::{AtomicBool, Ordering},
        time::Duration,
    };

    fn uid() -> u32 {
        // getuid has no memory or process side effects.
        unsafe { libc::getuid() }
    }

    pub fn runtime_root() -> Result<PathBuf, String> {
        Ok(std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from).unwrap_or_else(|| std::env::temp_dir().join(format!("inca-klay-runtime-{}", uid()))))
    }

    pub fn secure_directory(path: &Path) -> Result<(), String> {
        if !path.exists() {
            std::fs::create_dir_all(path).map_err(|e| format!("Cannot create the bridge folder {}: {e}", path.display()))?;
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700)).map_err(|e| e.to_string())?;
        }
        let m = std::fs::symlink_metadata(path).map_err(|e| e.to_string())?;
        if !m.is_dir() || m.uid() != uid() || m.permissions().mode() & 0o077 != 0 {
            return Err(format!("The bridge folder {} must be private (0700) and yours", path.display()));
        }
        Ok(())
    }

    fn same_user(stream: &UnixStream) -> bool {
        #[cfg(target_os = "linux")]
        {
            use std::os::fd::AsRawFd;
            let mut cred = libc::ucred { pid: 0, uid: 0, gid: 0 };
            let mut size = std::mem::size_of::<libc::ucred>() as libc::socklen_t;
            // The kernel writes one ucred into an exactly sized, live stack buffer.
            unsafe { libc::getsockopt(stream.as_raw_fd(), libc::SOL_SOCKET, libc::SO_PEERCRED, (&mut cred as *mut libc::ucred).cast(), &mut size) == 0 && cred.uid == libc::getuid() }
        }
        #[cfg(not(target_os = "linux"))]
        {
            let _ = stream;
            true
        }
    }

    fn line(stream: &mut UnixStream) -> Result<String, String> {
        let mut s = String::new();
        BufReader::new(stream.take(MAX_LINE + 1)).read_line(&mut s).map_err(|e| e.to_string())?;
        if s.len() as u64 > MAX_LINE || !s.ends_with('\n') {
            return Err("Invalid bridge message".into());
        }
        Ok(s)
    }

    pub fn connect(dir: &Path, to: Endpoint) -> std::io::Result<UnixStream> {
        UnixStream::connect(dir.join(to.socket_name()))
    }

    pub fn request(dir: &Path, from: Endpoint, to: Endpoint, request: &Request, wait: Duration) -> Result<Reply, SendError> {
        let mut stream = connect(dir, to).map_err(|e| match e.kind() {
            std::io::ErrorKind::NotFound | std::io::ErrorKind::ConnectionRefused => SendError::Unavailable(to),
            _ => SendError::Transport(e.to_string()),
        })?;
        if !same_user(&stream) {
            return Err(SendError::Transport("The bridge peer is another user".into()));
        }
        let t = |e: std::io::Error| SendError::Transport(e.to_string());
        stream.set_read_timeout(Some(wait)).map_err(t)?;
        stream.set_write_timeout(Some(Duration::from_secs(5))).map_err(t)?;
        let env = Envelope { protocol_major: crate::PROTOCOL_MAJOR, protocol_minor: crate::PROTOCOL_MINOR, from, request: request.clone() };
        let mut bytes = serde_json::to_vec(&env).map_err(|e| SendError::Transport(e.to_string()))?;
        bytes.push(b'\n');
        stream.write_all(&bytes).map_err(t)?;
        let text = line(&mut stream).map_err(|e| SendError::Transport(format!("{} did not answer: {e}", to.label())))?;
        let reply: Reply = serde_json::from_str(&text).map_err(|e| SendError::Transport(e.to_string()))?;
        if reply.protocol_major != crate::PROTOCOL_MAJOR {
            return Err(SendError::Rejected(format!(
                "{} speaks bridge protocol {}.{}, this build {}.{} · update the older app",
                reply.producer,
                reply.protocol_major,
                reply.protocol_minor,
                crate::PROTOCOL_MAJOR,
                crate::PROTOCOL_MINOR
            )));
        }
        match reply.error.clone() {
            Some(e) if !reply.ok => Err(SendError::Rejected(e)),
            _ => Ok(reply),
        }
    }

    pub fn bind(dir: &Path, me: Endpoint, producer: String, wake: Option<Wake>) -> Result<Server, String> {
        secure_directory(dir)?;
        let endpoint = dir.join(me.socket_name());
        if std::fs::symlink_metadata(&endpoint).is_ok() {
            if UnixStream::connect(&endpoint).is_ok() {
                return Err(format!("Another {} already has the bridge", me.label()));
            }
            let m = std::fs::symlink_metadata(&endpoint).map_err(|e| e.to_string())?;
            if !m.file_type().is_socket() || m.uid() != uid() {
                return Err("Unsafe bridge endpoint".into());
            }
            std::fs::remove_file(&endpoint).map_err(|e| e.to_string())?;
        }
        let listener = UnixListener::bind(&endpoint).map_err(|e| e.to_string())?;
        std::fs::set_permissions(&endpoint, std::fs::Permissions::from_mode(0o600)).map_err(|e| e.to_string())?;
        let (tx, rx) = mpsc::channel();
        let stop = Arc::new(AtomicBool::new(false));
        let flag = stop.clone();
        let directory = dir.to_path_buf();
        std::thread::Builder::new()
            .name(format!("{}-bridge", me.label().to_lowercase()))
            .spawn(move || {
                for connection in listener.incoming() {
                    if flag.load(Ordering::Relaxed) {
                        break;
                    }
                    let Ok(mut stream) = connection else { continue };
                    let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
                    let _ = stream.set_write_timeout(Some(Duration::from_secs(5)));
                    let result = serve(&mut stream, &directory, &tx);
                    if let Some(w) = &wake {
                        w();
                    }
                    let reply = Reply {
                        ok: result.is_ok(),
                        accepted: *result.as_ref().unwrap_or(&0),
                        error: result.err(),
                        app: me,
                        producer: producer.clone(),
                        protocol_major: crate::PROTOCOL_MAJOR,
                        protocol_minor: crate::PROTOCOL_MINOR,
                    };
                    if let Ok(mut bytes) = serde_json::to_vec(&reply) {
                        bytes.push(b'\n');
                        let _ = stream.write_all(&bytes);
                    }
                }
            })
            .map_err(|e| e.to_string())?;
        Ok(Server { incoming: rx, dir: dir.to_path_buf(), me, stop })
    }

    /// One connection: check the peer and the message, read a pushed package, queue it.
    fn serve(stream: &mut UnixStream, directory: &Path, tx: &mpsc::Sender<Incoming>) -> Result<usize, String> {
        if !same_user(stream) {
            return Err("The bridge peer is another user".into());
        }
        let env: Envelope = serde_json::from_str(&line(stream)?).map_err(|e| format!("Invalid bridge request: {e}"))?;
        if env.protocol_major != crate::PROTOCOL_MAJOR {
            return Err(format!(
                "Bridge protocol {}.{} is not supported (this build: {}.{}) · update the older app",
                env.protocol_major,
                env.protocol_minor,
                crate::PROTOCOL_MAJOR,
                crate::PROTOCOL_MINOR
            ));
        }
        match env.request {
            Request::Hello => Ok(0),
            Request::Pull { links } => {
                if links.len() > crate::MAX_OBJECTS {
                    return Err("Too many links in one pull".into());
                }
                let n = links.len();
                tx.send(Incoming::Pull { links, from: env.from }).map_err(|_| "The app is closing")?;
                Ok(n)
            }
            Request::Push { path, mode } => {
                let meta = std::fs::symlink_metadata(&path).map_err(|e| format!("Cannot read the package: {e}"))?;
                let inside = path.parent().and_then(|p| p.canonicalize().ok()) == directory.canonicalize().ok();
                if !meta.is_file() || meta.uid() != uid() || path.extension().is_none_or(|e| e != crate::EXTENSION) || !inside {
                    return Err("The package must be a regular file in the private bridge folder".into());
                }
                let package = crate::read_package(&path)?;
                let _ = std::fs::remove_file(&path);
                let n = package.meshes.len();
                tx.send(Incoming::Package { package, mode, from: env.from }).map_err(|_| "The app is closing")?;
                Ok(n)
            }
        }
    }
}

#[cfg(not(unix))]
mod platform {
    use super::*;
    const NO: &str = "The Klay bridge needs Linux or another Unix for now";
    pub fn runtime_root() -> Result<PathBuf, String> {
        Err(NO.into())
    }
    pub fn secure_directory(_: &Path) -> Result<(), String> {
        Err(NO.into())
    }
    pub fn connect(_: &Path, _: Endpoint) -> std::io::Result<()> {
        Err(std::io::Error::other(NO))
    }
    pub fn request(_: &Path, _: Endpoint, _: Endpoint, _: &Request, _: std::time::Duration) -> Result<Reply, SendError> {
        Err(SendError::Transport(NO.into()))
    }
    pub fn bind(_: &Path, _: Endpoint, _: String, _: Option<Wake>) -> Result<Server, String> {
        Err(NO.into())
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use crate::{BridgeObject, Package, Space};
    use std::os::unix::fs::PermissionsExt;
    use std::time::Duration;

    fn dir() -> PathBuf {
        let d = std::env::temp_dir().join(format!("inca-klay-transport-{}", crate::new_id()));
        prepare(&d).unwrap();
        d
    }

    fn package(from: Endpoint) -> Package {
        let mut p = Package::new(from, "test", "doc", Space::Y_UP_METERS);
        p.add(BridgeObject::new("link-1", "object-1", "Cube"), crate::tests::sample()).unwrap();
        p
    }

    #[test]
    fn both_apps_push_pull_and_greet_each_other() {
        let d = dir();
        let woken = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let w = woken.clone();
        let inca = Server::bind(&d, Endpoint::Inca, "Inca test".into(), Some(Arc::new(move || {
            w.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        })))
        .unwrap();
        let klay = Server::bind(&d, Endpoint::Klay, "Klay test".into(), None).unwrap();
        let r = hello(&d, Endpoint::Inca, Endpoint::Klay).unwrap();
        assert!(r.ok && r.app == Endpoint::Klay && r.producer == "Klay test" && r.protocol_major == crate::PROTOCOL_MAJOR);
        // Inca pushes to Klay.
        assert_eq!(push(&d, Endpoint::Inca, Endpoint::Klay, &package(Endpoint::Inca), PushMode::New).unwrap(), 1);
        match klay.incoming.recv_timeout(Duration::from_secs(5)).unwrap() {
            Incoming::Package { package, mode, from } => {
                assert_eq!((mode, from), (PushMode::New, Endpoint::Inca));
                assert_eq!(package.meshes[0], crate::tests::sample());
            }
            other => panic!("{other:?}"),
        }
        // Inca asks Klay for its links back, and Klay pushes an update to Inca.
        assert_eq!(pull(&d, Endpoint::Inca, Endpoint::Klay, vec!["link-1".into()]).unwrap(), 1);
        assert!(matches!(klay.incoming.recv_timeout(Duration::from_secs(5)).unwrap(), Incoming::Pull { links, from: Endpoint::Inca } if links == ["link-1"]));
        assert_eq!(push(&d, Endpoint::Klay, Endpoint::Inca, &package(Endpoint::Klay), PushMode::Update).unwrap(), 1);
        assert!(matches!(inca.incoming.recv_timeout(Duration::from_secs(5)).unwrap(), Incoming::Package { mode: PushMode::Update, from: Endpoint::Klay, .. }));
        assert!(woken.load(std::sync::atomic::Ordering::Relaxed) >= 1);
        // No package files are left behind.
        let left: Vec<_> = std::fs::read_dir(&d).unwrap().flatten().filter(|e| e.path().extension().is_some_and(|x| x == crate::EXTENSION)).collect();
        assert!(left.is_empty(), "{left:?}");
        // A second Klay cannot take the socket; once the first is gone, it can.
        assert!(Server::bind(&d, Endpoint::Klay, "Klay 2".into(), None).is_err());
        drop(klay);
        assert!(!running(&d, Endpoint::Klay));
        assert_eq!(hello(&d, Endpoint::Inca, Endpoint::Klay).unwrap_err(), SendError::Unavailable(Endpoint::Klay));
        let again = Server::bind(&d, Endpoint::Klay, "Klay 2".into(), None).unwrap();
        assert!(running(&d, Endpoint::Klay));
        drop((again, inca));
        std::fs::remove_dir_all(d).ok();
    }

    #[test]
    fn packages_outside_the_folder_and_foreign_versions_are_refused() {
        let d = dir();
        let klay = Server::bind(&d, Endpoint::Klay, "Klay test".into(), None).unwrap();
        // A package anywhere else is not read.
        let elsewhere = std::env::temp_dir().join(format!("outside-{}.{}", crate::new_id(), crate::EXTENSION));
        crate::write_package(&elsewhere, &package(Endpoint::Inca)).unwrap();
        let e = platform::request(&d, Endpoint::Inca, Endpoint::Klay, &Request::Push { path: elsewhere.clone(), mode: PushMode::New }, Duration::from_secs(5)).unwrap_err();
        assert!(matches!(&e, SendError::Rejected(m) if m.contains("private bridge folder")), "{e:?}");
        std::fs::remove_file(elsewhere).ok();
        // A request from a newer protocol is refused with both versions named.
        let mut s = platform::connect(&d, Endpoint::Klay).unwrap();
        use std::io::{BufRead, Write};
        s.write_all(b"{\"protocol_major\":9,\"protocol_minor\":0,\"from\":\"inca\",\"request\":{\"op\":\"hello\"}}\n").unwrap();
        let mut answer = String::new();
        std::io::BufReader::new(s).read_line(&mut answer).unwrap();
        let r: Reply = serde_json::from_str(&answer).unwrap();
        assert!(!r.ok && r.error.unwrap().contains("9.0"));
        assert!(klay.incoming.try_recv().is_err(), "nothing was queued");
        // A folder others can read is refused.
        let open = std::env::temp_dir().join(format!("inca-klay-open-{}", crate::new_id()));
        std::fs::create_dir_all(&open).unwrap();
        std::fs::set_permissions(&open, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert!(prepare(&open).unwrap_err().contains("private"));
        std::fs::remove_dir_all(open).ok();
        drop(klay);
        std::fs::remove_dir_all(d).ok();
    }
}
