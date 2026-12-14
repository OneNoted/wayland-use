use crate::{Window, input::Geometry};
use anyhow::{Context, Result, ensure};
use memmap2::Mmap;
use rustix::{
    event::{PollFd, PollFlags, poll},
    fs::{MemfdFlags, memfd_create},
};
use std::{
    fs::File,
    os::fd::AsFd,
    time::{Duration, Instant},
};
use wayland_client::{
    Connection, Dispatch, Proxy, QueueHandle as Q, WEnum,
    backend::{ReadEventsGuard, WaylandError},
    delegate_noop, event_created_child,
    protocol::{wl_buffer, wl_callback, wl_output, wl_registry, wl_shm, wl_shm_pool},
};
use wayland_protocols::ext::{
    foreign_toplevel_list::v1::client::{
        ext_foreign_toplevel_handle_v1 as top, ext_foreign_toplevel_list_v1 as list,
    },
    image_capture_source::v1::client::{
        ext_foreign_toplevel_image_capture_source_manager_v1::ExtForeignToplevelImageCaptureSourceManagerV1 as Sources,
        ext_image_capture_source_v1::ExtImageCaptureSourceV1 as Source,
    },
    image_copy_capture::v1::client::{
        ext_image_copy_capture_frame_v1 as copy, ext_image_copy_capture_manager_v1 as manager,
        ext_image_copy_capture_session_v1 as session,
    },
};

type Handle = top::ExtForeignToplevelHandleV1;
type Manager = manager::ExtImageCopyCaptureManagerV1;
type Session = session::ExtImageCopyCaptureSessionV1;
type CopyFrame = copy::ExtImageCopyCaptureFrameV1;
type List = list::ExtForeignToplevelListV1;

#[derive(Default)]
struct Shot {
    source: Option<Sources>,
    manager: Option<Manager>,
    shm: Option<wl_shm::WlShm>,
    targets: Vec<Target>,
    synced: bool,
    copying: bool,
}

#[derive(Default)]
struct Target {
    id: String,
    handle: Option<Handle>,
    size: (u32, u32),
    xrgb: bool,
    ready: bool,
    stopped: bool,
}

impl Dispatch<wl_registry::WlRegistry, ()> for Shot {
    fn event(
        s: &mut Self,
        r: &wl_registry::WlRegistry,
        e: wl_registry::Event,
        _: &(),
        _: &Connection,
        q: &Q<Self>,
    ) {
        if let wl_registry::Event::Global { name, interface, .. } = e {
            let ty = interface.as_str();
            if ty == List::interface().name {
                r.bind::<List, _, _>(name, 1, q, ());
            }
            if ty == Sources::interface().name {
                s.source = Some(r.bind(name, 1, q, ()));
            }
            if ty == Manager::interface().name {
                s.manager = Some(r.bind(name, 1, q, ()));
            }
            if ty == wl_shm::WlShm::interface().name {
                s.shm = Some(r.bind(name, 1, q, ()));
            }
        }
    }
}

impl Dispatch<List, ()> for Shot {
    fn event(_: &mut Self, _: &List, _: list::Event, _: &(), _: &Connection, _: &Q<Self>) {}
    event_created_child!(Shot,List,[list::EVT_TOPLEVEL_OPCODE => (Handle,())]);
}
impl Dispatch<Handle, ()> for Shot {
    fn event(s: &mut Self, h: &Handle, e: top::Event, _: &(), _: &Connection, _: &Q<Self>) {
        match e {
            top::Event::Identifier { identifier } => {
                if let Some(t) = s.targets.iter_mut().find(|t| t.id == identifier) {
                    t.handle = Some(h.clone());
                }
            }
            top::Event::Closed => {
                if let Some(t) = s.targets.iter_mut().find(|t| t.handle.as_ref() == Some(h)) {
                    t.stopped = true;
                }
            }
            _ => {}
        }
    }
}
impl Dispatch<Session, usize> for Shot {
    fn event(s: &mut Self, _: &Session, e: session::Event, index: &usize, _: &Connection, _: &Q<Self>) {
        let target = &mut s.targets[*index];
        match e {
            session::Event::BufferSize { width, height } => target.size = (width, height),
            session::Event::ShmFormat { format: WEnum::Value(wl_shm::Format::Xrgb8888) } => {
                target.xrgb = true
            }
            session::Event::Done if !s.copying => target.ready = true,
            session::Event::Stopped => target.stopped = true,
            _ => {}
        }
    }
}
impl Dispatch<CopyFrame, usize> for Shot {
    fn event(s: &mut Self, _: &CopyFrame, e: copy::Event, index: &usize, _: &Connection, _: &Q<Self>) {
        let s = &mut s.targets[*index];
        match e {
            copy::Event::Ready => s.ready = true,
            copy::Event::Failed { .. } => s.stopped = true,
            copy::Event::Transform { transform }
                if transform != WEnum::Value(wl_output::Transform::Normal) =>
            {
                s.stopped = true
            }
            _ => {}
        }
    }
}
impl Dispatch<wl_callback::WlCallback, ()> for Shot {
    fn event(
        s: &mut Self,
        _: &wl_callback::WlCallback,
        _: wl_callback::Event,
        _: &(),
        _: &Connection,
        _: &Q<Self>,
    ) {
        s.synced = true;
    }
}
delegate_noop!(Shot: ignore Sources);
delegate_noop!(Shot: ignore Manager);
delegate_noop!(Shot: ignore Source);
delegate_noop!(Shot: ignore wl_shm::WlShm);
delegate_noop!(Shot: ignore wl_shm_pool::WlShmPool);
delegate_noop!(Shot: ignore wl_buffer::WlBuffer);

pub struct Frame {
    pub width: usize,
    pub height: usize,
    pub bytes: Mmap,
    pub area: Geometry,
}

impl Window {
    pub fn capture(&self, timeout: Duration) -> Result<Frame> {
        batch(&[self], timeout)?.pop().context("Missing frame")?
    }
}

impl Target {
    fn request(&mut self, shm: &wl_shm::WlShm, session: &Session, q: &Q<Shot>, index: usize) -> Result<File> {
        let (w, h) = self.size;
        let pixels = u64::from(w) * u64::from(h);
        ensure!(
            w > 0 && h > 0 && pixels <= 16 * 1024 * 1024 && self.xrgb,
            "Unsupported buffer size or format"
        );
        let file = File::from(memfd_create(c"wayland-use", MemfdFlags::CLOEXEC)?);
        file.set_len(4 * pixels)?;
        let pool = shm.create_pool(file.as_fd(), (4 * pixels) as i32, q, ());
        let buffer = pool.create_buffer(0, w as i32, h as i32, 4 * w as i32, wl_shm::Format::Xrgb8888, q, ());
        let copy = session.create_frame(q, index);
        copy.attach_buffer(&buffer);
        copy.damage_buffer(0, 0, w as i32, h as i32);
        copy.capture();
        self.ready = false;
        Ok(file)
    }
}

// The backend can consume a wakeup entirely on internal Wayland messages.
pub fn read_events(guard: ReadEventsGuard) -> Result<()> {
    match guard.read() {
        Ok(_) => Ok(()),
        Err(WaylandError::Io(e)) if e.kind() == std::io::ErrorKind::WouldBlock => Ok(()),
        Err(e) => Err(e.into()),
    }
}

// One compositor refresh can satisfy the whole batch. Never serialize the frame waits.
pub fn batch(windows: &[&Window], timeout: Duration) -> Result<Vec<Result<Frame>>> {
    ensure!((1..=crate::MAX_AGENTS).contains(&windows.len()), "Invalid capture count");
    let areas: Vec<_> = windows.iter().map(|w| w.guard()).collect();
    if areas.iter().all(Result::is_err) {
        return Ok(areas.into_iter().filter_map(Result::err).map(Err).collect());
    }
    let deadline = Instant::now() + timeout.min(Duration::from_secs(3));
    let conn = Connection::connect_to_env()?;
    let mut queue = conn.new_event_queue::<Shot>();
    let q = &queue.handle();
    let mut s = Shot {
        targets: windows.iter().map(|w| Target { id: w.id.clone(), ..Target::default() }).collect(),
        ..Shot::default()
    };
    let mut wait = |s: &mut Shot, ready: fn(&Shot) -> bool| -> Result<bool> {
        loop {
            queue.dispatch_pending(s)?;
            if ready(s) {
                return Ok(true);
            }
            conn.flush()?;
            if let Some(read) = conn.prepare_read() {
                let left = deadline.saturating_duration_since(Instant::now()).try_into()?;
                if poll(&mut [PollFd::new(&conn, PollFlags::IN)], Some(&left))? == 0 {
                    return Ok(false);
                }
                read_events(read)?;
            }
        }
    };
    conn.display().get_registry(q, ());
    for _ in 0..2 {
        s.synced = false;
        conn.display().sync(q, ());
        ensure!(wait(&mut s, |s| s.synced)?, "Capture timed out");
    }
    let sources = s.source.take().context("Missing toplevel capture source")?;
    let manager = s.manager.take().context("Missing ext-image-copy-capture")?;
    let shm = s.shm.take().context("Missing wl_shm")?;
    let ready = |s: &Shot| s.targets.iter().all(|t| t.ready || t.stopped);
    let sessions: Vec<_> = s
        .targets
        .iter_mut()
        .enumerate()
        .zip(areas)
        .map(|((i, t), area)| {
            t.stopped |= t.handle.is_none() || area.is_err();
            let area = area?;
            let source = sources.create_source(t.handle.as_ref().context("Toplevel not found")?, q, ());
            let session = manager.create_session(&source, manager::Options::empty(), q, i);
            Ok::<_, anyhow::Error>((area, session))
        })
        .collect();
    wait(&mut s, ready)?;
    s.copying = true;
    let files: Vec<_> = s
        .targets
        .iter_mut()
        .zip(sessions)
        .enumerate()
        .map(|(i, (t, session))| {
            let (area, session) = session?;
            ensure!(!t.stopped && t.ready, "Toplevel closed or capture refused");
            let file = t.request(&shm, &session, q, i)?;
            Ok((area, t.size, file))
        })
        .collect();
    wait(&mut s, ready)?;
    Ok(s.targets
        .into_iter()
        .zip(files)
        .zip(windows)
        .map(|((t, file), w)| {
            let (area, (width, height), file) = file?;
            ensure!(!t.stopped && t.ready, "Toplevel closed, transformed or capture timed out");
            ensure!(t.size == (width, height) && w.guard()? == area, "Window changed during capture");
            let bytes = unsafe { Mmap::map(&file)? };
            Ok(Frame { width: width as usize, height: height as usize, bytes, area })
        })
        .collect())
}

impl Frame {
    pub fn pixel(&self, x: usize, y: usize) -> u32 {
        let start = 4 * (y * self.width + x);
        u32::from_ne_bytes(self.bytes[start..start + 4].try_into().unwrap()) & 0x00ff_ffff
    }

    pub fn difference(&self, prior: Option<&Self>) -> Option<[usize; 4]> {
        let (w, h) = (self.width, self.height);
        let Some(old) = prior.filter(|f| f.width == w && f.height == h) else { return Some([0, 0, w, h]) };
        let (mut l, mut r, mut t, mut b) = (w, 0, h, 0);
        for (y, (row, last)) in self.bytes.chunks_exact(4 * w).zip(old.bytes.chunks_exact(4 * w)).enumerate()
        {
            if row == last {
                continue;
            }
            let mut cols = (0..w).filter(|&x| self.pixel(x, y) != old.pixel(x, y));
            if let Some(x) = cols.next() {
                l = l.min(x);
                r = r.max(cols.next_back().unwrap_or(x) + 1);
                t = t.min(y);
                b = y + 1;
            }
        }
        (r > l).then(|| [l, t, r - l, b - t])
    }
}

#[test]
fn empty_wayland_wakeup_is_not_a_disconnect() {
    let (a, b) = std::os::unix::net::UnixStream::pair().unwrap();
    a.set_nonblocking(true).unwrap();
    let connection = Connection::from_socket(a).unwrap();
    read_events(connection.prepare_read().unwrap()).unwrap();
    drop(b);
    assert!(read_events(connection.prepare_read().unwrap()).is_err());
}
