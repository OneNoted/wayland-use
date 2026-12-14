use anyhow::{Context, Result, ensure};
use rustix::{
    fs::{MemfdFlags, memfd_create},
    time::{ClockId, clock_gettime},
};
use std::{
    env,
    fs::File,
    io::{self, Read, Seek, Write},
    os::{fd::AsFd, unix::net::UnixStream},
    process::Command,
    thread,
    time::Duration,
};
use wayland_client::{
    Connection, Dispatch, Proxy, QueueHandle, delegate_noop,
    protocol::{wl_pointer::ButtonState, wl_registry, wl_seat::WlSeat},
};
use wayland_protocols_misc::zwp_virtual_keyboard_v1::client::{
    zwp_virtual_keyboard_manager_v1::ZwpVirtualKeyboardManagerV1 as Keys,
    zwp_virtual_keyboard_v1::ZwpVirtualKeyboardV1,
};
use wayland_protocols_wlr::virtual_pointer::v1::client::{
    zwlr_virtual_pointer_manager_v1::ZwlrVirtualPointerManagerV1 as Pointers,
    zwlr_virtual_pointer_v1::ZwlrVirtualPointerV1,
};

#[derive(Default)]
struct Seat {
    seat: Option<WlSeat>,
    keys: Option<Keys>,
    pointers: Option<Pointers>,
}

impl Dispatch<wl_registry::WlRegistry, ()> for Seat {
    fn event(
        s: &mut Self,
        r: &wl_registry::WlRegistry,
        e: wl_registry::Event,
        _: &(),
        _: &Connection,
        q: &QueueHandle<Self>,
    ) {
        if let wl_registry::Event::Global { name, interface, .. } = e {
            if interface == WlSeat::interface().name {
                s.seat = Some(r.bind(name, 1, q, ()));
            }
            if interface == Keys::interface().name {
                s.keys = Some(r.bind(name, 1, q, ()));
            }
            if interface == Pointers::interface().name {
                s.pointers = Some(r.bind(name, 1, q, ()));
            }
        }
    }
}

delegate_noop!(Seat:ignore WlSeat);
delegate_noop!(Seat:ignore Keys);
delegate_noop!(Seat:ignore Pointers);
delegate_noop!(Seat:ignore ZwpVirtualKeyboardV1);
delegate_noop!(Seat:ignore ZwlrVirtualPointerV1);

fn main() -> Result<()> {
    ensure!(
        env::var("XDG_RUNTIME_DIR")? == "/run/sandbox" && env::var("WAYLAND_DISPLAY")? == "wayland-1",
        "Run through tests/desktop/isolated"
    );
    let conn = Connection::from_socket(UnixStream::connect("/run/sandbox/wayland-1")?)?;
    let mut queue = conn.new_event_queue::<Seat>();
    let q = &queue.handle();
    let mut s = Seat::default();
    conn.display().get_registry(q, ());
    queue.roundtrip(&mut s)?;
    let seat = s.seat.take().context("Missing seat")?;
    let keyboard = s.keys.take().context("Missing virtual keyboard")?.create_virtual_keyboard(&seat, q, ());
    let keymap =
        Command::new("xkbcli").args(["compile-keymap", "--layout", "us", "--format", "1"]).output()?;
    ensure!(keymap.status.success(), "Cannot compile the test keymap");
    let mut file = File::from(memfd_create(c"test-map", MemfdFlags::CLOEXEC)?);
    file.write_all(&keymap.stdout)?;
    file.write_all(&[0])?;
    file.rewind()?;
    keyboard.keymap(1, file.as_fd(), keymap.stdout.len() as u32 + 1);
    queue.roundtrip(&mut s)?;
    let input = env::args().nth(1);
    if input.is_none() || input.as_deref() == Some("--hold") {
        let pointer =
            s.pointers.take().context("Missing virtual pointer")?.create_virtual_pointer(Some(&seat), q, ());
        pointer.frame();
        queue.roundtrip(&mut s)?;
        if input.is_none() {
            loop {
                thread::park()
            }
        }
        pointer.button(1, 272, ButtonState::Pressed);
        pointer.frame();
        queue.roundtrip(&mut s)?;
        io::stdout().write_all(b"1")?;
        io::stdout().flush()?;
        let _ = io::stdin().read(&mut [0])?;
        pointer.button(2, 272, ButtonState::Released);
        pointer.frame();
        queue.roundtrip(&mut s)?;
    } else if let Some(text) = input {
        let rows = [
            ("1234567890-", 2),
            ("qwertyuiop", 16),
            ("asdfghjkl", 30),
            ("zxcvbnm,.", 44),
            ("\n", 28),
            (" ", 57),
        ];
        for ch in text.chars() {
            let code = rows
                .iter()
                .find_map(|(row, n)| row.find(ch).map(|i| *n + i as u32))
                .context("Unsupported test key")?;
            let now = clock_gettime(ClockId::Monotonic);
            let ms = (now.tv_sec * 1000 + now.tv_nsec / 1000000) as u32;
            keyboard.key(ms, code, 1);
            keyboard.key(ms.wrapping_add(1), code, 0);
            queue.roundtrip(&mut s)?;
            thread::sleep(Duration::from_millis(48));
        }
    }
    keyboard.destroy();
    queue.roundtrip(&mut s)?;
    Ok(())
}
