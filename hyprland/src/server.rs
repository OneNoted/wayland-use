use crate::input::{REPLY, REQUEST, SOCKET};
use rustix::{
    io::Errno,
    net::{
        self, AddressFamily, RecvFlags, SendFlags, SocketAddrUnix, SocketFlags, SocketType,
        sockopt::socket_peercred,
    },
    process::getuid,
};
use std::{
    ffi::{CStr, c_char, c_void},
    fs::{self, Permissions},
    os::{
        fd::{AsRawFd, OwnedFd},
        unix::{ffi::OsStrExt, fs::PermissionsExt},
    },
    path::{Path, PathBuf},
    ptr::null_mut,
};

type Ptr = *mut c_void;
type Result<T> = std::result::Result<T, Errno>;
type Callback = extern "C" fn(i32, u32, Ptr) -> i32;

unsafe extern "C" {
    fn wl_event_loop_add_fd(event_loop: Ptr, fd: i32, mask: u32, handler: Callback, data: Ptr) -> Ptr;
    fn wl_event_source_remove(event: Ptr) -> i32;
    fn wu_dispatch(request: *const u8, len: usize, reply: *mut u8) -> usize;
}

struct Watch {
    fd: OwnedFd,
    event: Ptr,
}

impl Drop for Watch {
    fn drop(&mut self) {
        unsafe { wl_event_source_remove(self.event) };
    }
}

struct Server {
    path: PathBuf,
    event_loop: Ptr,
    sockets: Vec<Watch>,
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}

const FLAGS: SocketFlags = SocketFlags::CLOEXEC.union(SocketFlags::NONBLOCK);

impl Server {
    fn listen(event_loop: Ptr, dir: &Path) -> Result<Ptr> {
        let path = dir.join(SOCKET);
        let fd = net::socket_with(AddressFamily::UNIX, SocketType::SEQPACKET, FLAGS, None)?;
        net::bind(&fd, &SocketAddrUnix::new(&path)?)?;
        let server = Box::new(Self { path, event_loop, sockets: vec![] });
        fs::set_permissions(&server.path, Permissions::from_mode(0o600)).map_err(|_| Errno::PERM)?;
        net::listen(&fd, 64)?;
        // All callbacks share this pointer until wu_close removes their event sources.
        let owner = Box::into_raw(server);
        if let Err(e) = unsafe { (*owner).watch(fd, owner.cast()) } {
            drop(unsafe { Box::from_raw(owner) });
            return Err(e);
        }
        Ok(owner.cast())
    }

    fn watch(&mut self, fd: OwnedFd, owner: Ptr) -> Result<()> {
        let event = unsafe { wl_event_loop_add_fd(self.event_loop, fd.as_raw_fd(), 1, ready, owner) };
        if event.is_null() {
            return Err(Errno::IO);
        }
        self.sockets.push(Watch { fd, event });
        Ok(())
    }

    fn accept(&mut self, owner: Ptr) -> Result<()> {
        let fd = net::accept_with(&self.sockets[0].fd, FLAGS)?;
        if self.sockets.len() <= 128 && socket_peercred(&fd)?.uid == getuid() {
            self.watch(fd, owner)?;
        }
        Ok(())
    }
}

fn dispatch(fd: &OwnedFd) -> Result<()> {
    let mut input = [0; REQUEST];
    let mut reply = [0; REPLY];
    let (_, n) = net::recv(fd, &mut input, RecvFlags::TRUNC)?;
    if !(1..=input.len()).contains(&n) {
        return Err(Errno::INVAL);
    }
    let size = unsafe { wu_dispatch(input.as_ptr(), n, reply.as_mut_ptr()) };
    if !(1..=reply.len()).contains(&size) || net::send(fd, &reply[..size], SendFlags::NOSIGNAL)? != size {
        return Err(Errno::IO);
    }
    Ok(())
}

// Handle one packet per turn so a burst never holds up foreground input.
extern "C" fn ready(fd: i32, _: u32, data: Ptr) -> i32 {
    let server = unsafe { &mut *data.cast::<Server>() };
    match server.sockets.iter().position(|w| w.fd.as_raw_fd() == fd) {
        Some(0) => {
            let _ = server.accept(data);
        }
        Some(i) if dispatch(&server.sockets[i].fd).is_err() => {
            server.sockets.swap_remove(i);
        }
        _ => {}
    }
    0
}

#[unsafe(no_mangle)]
unsafe extern "C" fn wu_listen(event_loop: Ptr, dir: *const c_char) -> Ptr {
    let dir = std::ffi::OsStr::from_bytes(unsafe { CStr::from_ptr(dir) }.to_bytes());
    Server::listen(event_loop, Path::new(dir)).unwrap_or(null_mut())
}

#[unsafe(no_mangle)]
unsafe extern "C" fn wu_close(server: Ptr) {
    drop(unsafe { Box::from_raw(server.cast::<Server>()) });
}
