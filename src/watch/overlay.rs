use crate::stage::Stage;
use anyhow::{Result, ensure};
use cairo::{Format, ImageSurface};
use memmap2::MmapMut;
use rustix::fs::{MemfdFlags, memfd_create};
use std::{fs::File, os::fd::AsFd};
use wayland_client::{
    Connection, Dispatch, EventQueue, QueueHandle as Q, delegate_noop,
    globals::{GlobalListContents, registry_queue_init},
    protocol::{
        wl_buffer,
        wl_compositor::WlCompositor,
        wl_region::WlRegion,
        wl_registry,
        wl_shm::{self, WlShm},
        wl_shm_pool::WlShmPool,
        wl_surface::WlSurface,
    },
};
use wayland_protocols_wlr::layer_shell::v1::client::{
    zwlr_layer_shell_v1::{Layer, ZwlrLayerShellV1 as Shell},
    zwlr_layer_surface_v1 as layer,
};

type LayerSurface = layer::ZwlrLayerSurfaceV1;

#[derive(Default)]
struct State {
    busy: [bool; 2],
    configured: bool,
    closed: bool,
}

impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for State {
    fn event(
        _: &mut Self,
        _: &wl_registry::WlRegistry,
        _: wl_registry::Event,
        _: &GlobalListContents,
        _: &Connection,
        _: &Q<Self>,
    ) {
    }
}

impl Dispatch<wl_buffer::WlBuffer, usize> for State {
    fn event(
        s: &mut Self,
        _: &wl_buffer::WlBuffer,
        e: wl_buffer::Event,
        i: &usize,
        _: &Connection,
        _: &Q<Self>,
    ) {
        if let wl_buffer::Event::Release = e {
            s.busy[*i] = false;
        }
    }
}

impl Dispatch<LayerSurface, ()> for State {
    fn event(s: &mut Self, l: &LayerSurface, e: layer::Event, _: &(), _: &Connection, _: &Q<Self>) {
        match e {
            layer::Event::Configure { serial, .. } => {
                l.ack_configure(serial);
                s.configured = true;
            }
            layer::Event::Closed => s.closed = true,
            _ => {}
        }
    }
}

delegate_noop!(State:ignore WlCompositor);
delegate_noop!(State:ignore WlRegion);
delegate_noop!(State:ignore WlSurface);
delegate_noop!(State:ignore WlShm);
delegate_noop!(State:ignore WlShmPool);
delegate_noop!(State:ignore Shell);

pub struct Overlay {
    pub connection: Connection,
    queue: EventQueue<State>,
    state: State,
    surface: WlSurface,
    buffers: Vec<(wl_buffer::WlBuffer, ImageSurface)>,
}

impl Overlay {
    pub fn new((w, h): (i32, i32)) -> Result<Self> {
        let connection = Connection::connect_to_env()?;
        let (globals, mut queue) = registry_queue_init::<State>(&connection)?;
        let q = &queue.handle();
        let compositor: WlCompositor = globals.bind(q, 1..=1, ())?;
        let shell: Shell = globals.bind(q, 1..=1, ())?;
        let shm: WlShm = globals.bind(q, 1..=1, ())?;
        let surface = compositor.create_surface(q, ());
        let empty = compositor.create_region(q, ());
        surface.set_input_region(Some(&empty));
        empty.destroy();
        let layer =
            shell.get_layer_surface(&surface, None, Layer::Overlay, "wayland-use-watch".into(), q, ());
        layer.set_size(w as u32, h as u32);
        layer.set_anchor(layer::Anchor::Top | layer::Anchor::Right);
        layer.set_margin(14, 14, 0, 0);
        layer.set_keyboard_interactivity(layer::KeyboardInteractivity::None);
        surface.commit();
        let mut state = State::default();
        queue.roundtrip(&mut state)?;
        ensure!(state.configured, "Compositor did not configure the preview");
        let mut buffers = Vec::new();
        for i in 0..2 {
            let fd = File::from(memfd_create(c"preview", MemfdFlags::CLOEXEC)?);
            fd.set_len((w * h * 4) as u64)?;
            let map = unsafe { MmapMut::map_mut(&fd)? };
            let pool = shm.create_pool(fd.as_fd(), w * h * 4, q, ());
            let buffer = pool.create_buffer(0, w, h, w * 4, wl_shm::Format::Argb8888, q, i);
            pool.destroy();
            buffers.push((buffer, ImageSurface::create_for_data(map, Format::ARgb32, w, h, w * 4)?));
        }
        Ok(Self { connection, queue, state, surface, buffers })
    }

    pub fn dispatch(&mut self) -> Result<bool> {
        if let Some(read) = self.connection.prepare_read() {
            wayland_use::capture::read_events(read)?;
        }
        self.queue.dispatch_pending(&mut self.state)?;
        self.connection.flush()?;
        Ok(!self.state.closed)
    }

    pub fn draw(&mut self, stage: &Stage, now: f64) -> Result<()> {
        let Some(i) = self.state.busy.iter().position(|v| !*v) else { return Ok(()) };
        let (buffer, surface) = &self.buffers[i];
        stage.render(surface, now, false)?;
        self.state.busy[i] = true;
        self.surface.attach(Some(buffer), 0, 0);
        self.surface.damage(0, 0, surface.width(), surface.height());
        self.surface.commit();
        self.connection.flush()?;
        Ok(())
    }
}
