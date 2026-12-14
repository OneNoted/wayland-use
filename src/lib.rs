pub mod capture;
pub mod input;

pub const MAX_AGENTS: usize = 10;

use anyhow::{Context, Result, ensure};
use input::{Geometry, Input, REPLY, REQUEST, Request, SOCKET};
use rustix::{
    net::{
        self, AddressFamily, RecvFlags, SendFlags, SocketAddrUnix, SocketFlags, SocketType,
        sockopt::{Timeout, set_socket_timeout, socket_peercred},
    },
    process::getuid,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    cell::Cell,
    env,
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    os::fd::OwnedFd,
    os::unix::{
        fs::{FileTypeExt, MetadataExt, OpenOptionsExt},
        net::UnixStream,
    },
    path::{Path, PathBuf},
    rc::Rc,
    time::Duration,
};

pub fn window_id(s: &str) -> Result<String, String> {
    if (1..=16).contains(&s.len()) && s.bytes().all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase()) {
        Ok(s.into())
    } else {
        Err("Use a lowercase hex window ID from wayland-use windows".into())
    }
}

pub fn private_file(path: &Path) -> Result<File> {
    Ok(OpenOptions::new().create_new(true).read(true).write(true).mode(0o600).open(path)?)
}

pub fn lock(path: &Path) -> Result<File> {
    let file = OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)?;
    let st = file.metadata()?;
    ensure!(st.is_file() && st.uid() == getuid().as_raw() && st.nlink() == 1, "Invalid lease file");
    file.try_lock().context("Target process is busy")?;
    Ok(file)
}

pub fn session() -> Result<PathBuf> {
    let sig = env::var("HYPRLAND_INSTANCE_SIGNATURE").context("Start Wayland Use from Hyprland")?;
    ensure!(!sig.is_empty() && !sig.contains('/') && sig != "." && sig != "..", "Invalid session ID");
    Ok(PathBuf::from(env::var("XDG_RUNTIME_DIR")?).join("hypr").join(sig))
}

fn ipc(command: &[u8]) -> Result<Vec<u8>> {
    let path = session()?.join(".socket.sock");
    let st = fs::symlink_metadata(&path)?;
    ensure!(st.file_type().is_socket() && st.uid() == getuid().as_raw(), "No owned Hyprland socket");
    let mut stream = UnixStream::connect(path)?;
    ensure!(socket_peercred(&stream)?.uid == getuid(), "Unexpected Hyprland socket owner");
    let timeout = Some(Duration::from_secs(2));
    stream.set_read_timeout(timeout)?;
    stream.set_write_timeout(timeout)?;
    stream.write_all(command)?;
    let mut data = Vec::new();
    stream.take(8 * 1024 * 1024 + 1).read_to_end(&mut data)?;
    ensure!(data.len() <= 8 * 1024 * 1024, "Hyprland reply too large");
    Ok(data)
}

#[derive(Clone, Serialize)]
pub struct Window {
    pub id: String,
    pub pid: i32,
    pub title: String,
    pub app: String,
    #[serde(skip)]
    address: usize,
    #[serde(skip)]
    channel: Rc<Cell<Option<OwnedFd>>>,
    pub workspace: String,
}

#[derive(Deserialize)]
struct Client {
    #[serde(rename = "stableId")]
    id: Option<String>,
    address: String,
    title: String,
    class: String,
    pid: i32,
    mapped: bool,
    xwayland: bool,
    workspace: Workspace,
}

#[derive(Deserialize)]
struct Workspace {
    name: String,
}

pub fn plugin_version() -> Result<Option<String>> {
    let list: Vec<Value> = serde_json::from_slice(&ipc(b"j/plugin list")?)?;
    Ok(list
        .into_iter()
        .find(|p| p["name"] == "wayland-use")
        .and_then(|p| p["version"].as_str().map(str::to_owned)))
}

pub fn clients() -> Result<Vec<Window>> {
    let all: Vec<Client> = serde_json::from_slice(&ipc(b"j/clients")?)?;
    let channel = Rc::default();
    Ok(all
        .into_iter()
        .filter(|w| w.mapped && !w.xwayland && w.pid > 0)
        .filter_map(|w| {
            Some(Window {
                id: window_id(&w.id?).ok()?,
                pid: w.pid,
                title: w.title,
                app: w.class,
                address: usize::from_str_radix(w.address.strip_prefix("0x")?, 16).ok()?,
                channel: Rc::clone(&channel),
                workspace: w.workspace.name,
            })
        })
        .collect())
}

pub fn bridge_ready() -> bool {
    connect().is_ok()
}

fn connect() -> Result<OwnedFd> {
    let path = session()?.join(SOCKET);
    let st = fs::symlink_metadata(&path)?;
    ensure!(st.file_type().is_socket() && st.uid() == getuid().as_raw(), "No owned input socket");
    let fd = net::socket_with(AddressFamily::UNIX, SocketType::SEQPACKET, SocketFlags::CLOEXEC, None)?;
    for side in [Timeout::Send, Timeout::Recv] {
        set_socket_timeout(&fd, side, Some(Duration::from_secs(2)))?;
    }
    net::connect(&fd, &SocketAddrUnix::new(&path)?)?;
    ensure!(socket_peercred(&fd)?.uid == getuid(), "Unexpected input socket owner");
    Ok(fd)
}

impl Window {
    pub fn info(&self) -> Value {
        json!({"id":self.id,"app":self.app,"title":self.title})
    }

    pub fn current(&self) -> Result<Self> {
        clients()?
            .into_iter()
            .find(|w| w.id == self.id && w.pid == self.pid && w.address == self.address && w.app == self.app)
            .context("Granted window changed")
    }

    pub fn send(&self, input: Input) -> Result<Geometry> {
        let request =
            Request { id: u64::from_str_radix(&self.id, 16)?, address: self.address, pid: self.pid, input };
        let mut buf = [0; REQUEST];
        let mut rest = &mut buf[..];
        serde_json::to_writer(&mut rest, &request).context("Input request exceeds 4096 bytes")?;
        let n = REQUEST - rest.len();
        let fd = match self.channel.take() {
            Some(fd) => fd,
            None => connect().context("Load the matching Wayland Use plugin. Run wayland-use doctor")?,
        };
        let interrupted = "Input interrupted. Check the target before retrying";
        ensure!(net::send(&fd, &buf[..n], SendFlags::NOSIGNAL).context(interrupted)? == n, interrupted);
        let (_, n) = net::recv(&fd, &mut buf[..REPLY], RecvFlags::TRUNC).context(interrupted)?;
        ensure!((1..=REPLY).contains(&n), interrupted);
        let reply: Result<Geometry, &str> = serde_json::from_slice(&buf[..n])?;
        self.channel.replace(Some(fd));
        reply.map_err(|message| anyhow::anyhow!("{message}"))
    }

    pub fn guard(&self) -> Result<Geometry> {
        self.send(Input::Geometry)
    }
}

#[derive(Serialize, Deserialize)]
pub struct Event {
    pub id: String,
    pub name: String,
    pub n: u32,
    pub op: String,
    pub us: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub start: Option<input::Point>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub end: Option<input::Point>,
}

pub fn slot(id: &str, suffix: &str) -> Result<PathBuf> {
    Ok(session()?.join(format!("wayland-use-{id}.{suffix}")))
}
