use crate::{
    API, Grant,
    access::{Access, Query, Readback},
    images::{self, Rect, Sink},
};
use anyhow::{Context, Result, bail, ensure};
use libloading::Library;
use rustix::{
    process::getuid,
    time::{ClockId, clock_gettime},
};
use serde::{Deserialize, de::DeserializeOwned};
use serde_json::{Value, json};
use std::{
    collections::{HashMap, hash_map::Entry},
    ffi::CString,
    fs::{File, OpenOptions, TryLockError},
    io::Write,
    os::unix::fs::{FileExt, MetadataExt, OpenOptionsExt},
    sync::LazyLock,
    thread,
    time::{Duration, Instant},
};
use wayland_use::{
    Event, Window,
    capture::Frame,
    clients,
    input::{Button, Direction, Input, Point},
    lock, slot,
};

struct Target {
    window: Window,
    frame: Option<Frame>,
    preview: Option<File>,
    last: Option<Point>,
    _private: Option<File>,
}

impl Target {
    fn frame(&self) -> Result<&Frame> {
        self.frame.as_ref().context("Call app.capture() before using window coordinates")
    }
}

fn preview(id: &str) -> Option<File> {
    let file = OpenOptions::new()
        .write(true)
        .custom_flags(libc::O_NONBLOCK | libc::O_NOFOLLOW)
        .open(slot(id, "preview").ok()?)
        .ok()?;
    let st = file.metadata().ok()?;
    (st.is_file()
        && st.uid() == getuid().as_raw()
        && st.nlink() == 1
        && st.mode() & 0o777 == 0o600
        && matches!(file.try_lock_shared(), Err(TryLockError::WouldBlock)))
    .then_some(file)
}

fn key(chord: &str) -> Result<Input> {
    static EVDEV: LazyLock<Option<Library>> = LazyLock::new(|| unsafe { Library::new("libevdev.so.2") }.ok());
    let chord = chord.to_ascii_uppercase();
    let mut keys = chord.split('+');
    let key = match keys.next_back().unwrap_or_default() {
        "ESCAPE" => "ESC",
        "RETURN" => "ENTER",
        "ARROWUP" => "UP",
        "ARROWDOWN" => "DOWN",
        "ARROWLEFT" => "LEFT",
        "ARROWRIGHT" => "RIGHT",
        key => key,
    };
    let name = CString::new(format!("KEY_{key}"))?;
    let mut modifiers = Vec::new();
    for key in keys {
        modifiers.push(match key {
            "CTRL" => 29,
            "SHIFT" => 42,
            "ALT" => 56,
            "SUPER" | "META" => 125,
            _ => bail!("Expected Ctrl, Shift, Alt or Super before +"),
        });
    }
    let code = unsafe {
        let lib = EVDEV.as_ref().context("Install libevdev to use press")?;
        let lookup = lib
            .get::<unsafe extern "C" fn(u32, *const libc::c_char) -> i32>(b"libevdev_event_code_from_name")?;
        lookup(1, name.as_ptr())
    };
    ensure!(code > 0, "Unknown key. Use a Linux key name such as Enter, A or PageDown");
    Ok(Input::PressKey { key: code as u32, modifiers })
}

#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
enum Call {
    Help,
    Windows,
    Open(String),
    Sleep(f64),
    Window(String, Command),
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
enum Command {
    Capture,
    Pixel(Pixel),
    Show(Option<Rect>, usize),
    Click(Pixel, Button),
    Drag(Pixel, Pixel, Button),
    Scroll(Pixel, Direction),
    Press(String),
    Type(String),
    TypeInto(String, Value),
    Secret(String),
    Controls(Value),
    Read(Value),
    Center(Value),
    Activate(Value),
    Fill(Value, String),
}

#[derive(Deserialize)]
struct Pixel(i64, i64);

impl Pixel {
    fn check(&self, frame: &Frame) -> Result<[usize; 2]> {
        let [x, y] = [self.0 as usize, self.1 as usize];
        ensure!(x < frame.width && y < frame.height, "Expected an integer point inside the last frame");
        Ok([x, y])
    }

    fn point(&self, frame: &Frame) -> Result<Point> {
        let [x, y] = self.check(frame)?;
        Ok([(x as f64 + 0.5) / frame.width as f64, (y as f64 + 0.5) / frame.height as f64])
    }
}

fn type_text(window: &Window, text: &str, deadline: Instant) -> Result<()> {
    ensure!(Instant::now() < deadline, "Program timed out");
    let codepoints: Vec<_> = text.chars().take(257).map(u32::from).collect();
    ensure!(
        (1..=256).contains(&codepoints.len()),
        "type takes 1 to 256 characters. Use fill for larger edits"
    );
    window.send(Input::TypeText { codepoints })?;
    Ok(())
}

pub struct Host {
    grant: Grant,
    deadline: Instant,
    pub calls: u32,
    pub actions: u32,
    pub sink: Sink,
    trace: Option<File>,
    targets: HashMap<String, Target>,
    leases: HashMap<i32, File>,
    access: Access,
}

impl Host {
    pub fn new(grant: Grant, deadline: Instant, trace: Option<File>, sink: Sink) -> Self {
        Self {
            grant,
            deadline,
            trace,
            sink,
            calls: 0,
            actions: 0,
            targets: HashMap::new(),
            leases: HashMap::new(),
            access: Access::default(),
        }
    }

    fn open(&mut self, id: &str) -> Result<Value> {
        let id = match (id, self.grant.ids.as_slice()) {
            ("", []) => bail!("No window granted. Start with --allow-window ID"),
            ("", [id]) => id.as_str(),
            ("", _) => bail!("Select a granted ID from desktop.windows()"),
            _ => id,
        };
        ensure!(self.grant.ids.iter().any(|k| k == id), "Window is outside the grant");
        if let Some(t) = self.targets.get(id) {
            return Ok(t.window.info());
        }
        let window = clients()?.into_iter().find(|w| w.id == id).context("Granted window is unavailable")?;
        window.guard()?;
        let private = self
            .grant
            .secrets
            .enabled()
            .then(|| lock(&slot(id, "display")?))
            .transpose()
            .context("A viewer is using the secret window")?;
        if let Entry::Vacant(entry) = self.leases.entry(window.pid) {
            entry.insert(lock(&slot(&window.pid.to_string(), "lock")?)?);
        }
        let info = window.info();
        self.targets.insert(
            id.into(),
            Target { window, frame: None, preview: preview(id), last: None, _private: private },
        );
        Ok(info)
    }

    fn parse<T: DeserializeOwned>(&mut self, s: &str) -> Result<T> {
        ensure!(Instant::now() < self.deadline, "Program timed out");
        self.calls += 1;
        ensure!(self.calls <= self.grant.max_calls, "Program exceeded its host call limit");
        ensure!(s.len() <= 128 << 10, "Call exceeds 128 KiB");
        Ok(serde_json::from_str(s)?)
    }

    pub fn region(&mut self, s: &str) -> Result<(&Frame, Rect)> {
        let (id, rect): (String, Rect) = self.parse(s)?;
        let t = self.targets.get(&id).context("Open the window first")?;
        let frame = t.frame()?;
        let rect = images::crop(frame, Some(rect))?;
        ensure!(rect[2] * rect[3] <= 4 << 20, "Read a region of 1 to 4,194,304 pixels");
        Ok((frame, rect))
    }

    pub fn call(&mut self, s: &str) -> Result<Value> {
        match self.parse(s)? {
            Call::Help => Ok(API.into()),
            Call::Windows => {
                let mut windows = Vec::new();
                if !self.grant.ids.is_empty() {
                    windows.extend(
                        clients()?.iter().filter(|w| self.grant.ids.contains(&w.id)).map(Window::info),
                    );
                }
                Ok(windows.into())
            }
            Call::Sleep(ms) => {
                ensure!((0.0..=120000.0).contains(&ms), "Invalid sleep duration");
                let remaining = self.deadline.saturating_duration_since(Instant::now());
                thread::sleep(remaining.min(Duration::from_secs_f64(ms / 1000.)));
                ensure!(Instant::now() < self.deadline, "Program timed out");
                Ok(Value::Null)
            }
            Call::Open(id) => self.open(&id),
            Call::Window(id, command) => self.window(&id, command),
        }
    }

    fn window(&mut self, id: &str, command: Command) -> Result<Value> {
        use Command::*;
        let target = self.targets.get_mut(id).context("Open the window first")?;
        let w = &target.window;
        let track = self.trace.is_some() || target.preview.is_some();
        let deadline = self.deadline;
        let mut find = |selector| self.access.find(w, &Query::one(selector)?, deadline);
        let mut start = None;
        let mut end = None;
        let mut readback = None;
        let op = match command {
            Capture => {
                ensure!(!self.grant.secrets.enabled(), "Capture is disabled for secret grants");
                let next = w.capture(deadline.saturating_duration_since(Instant::now()))?;
                let changed = next.difference(target.frame.as_ref());
                let info = json!({"width":next.width,"height":next.height,"changed":changed});
                target.frame = Some(next);
                return Ok(info);
            }
            Pixel(point) => {
                let frame = target.frame()?;
                let [x, y] = point.check(frame)?;
                return Ok(frame.pixel(x, y).into());
            }
            Show(rect, max) => {
                ensure!(
                    self.grant.images(),
                    "Images disabled. Use controls(), read() or capture().pixels() and return JSON."
                );
                return self.sink.show(target.frame()?, rect, max);
            }
            Click(point, button) => {
                let f = target.frame()?;
                let p = point.point(f)?;
                w.send(Input::Click { geometry: f.area, start: p, button })?;
                start = Some(p);
                "click"
            }
            Drag(first, last, button) => {
                let f = target.frame()?;
                let (p, q) = (first.point(f)?, last.point(f)?);
                w.send(Input::Drag { geometry: f.area, start: p, end: q, button })?;
                start = Some(p);
                end = Some(q);
                "drag"
            }
            Scroll(point, direction) => {
                let f = target.frame()?;
                let p = point.point(f)?;
                w.send(Input::Scroll { geometry: f.area, start: p, direction })?;
                start = Some(p);
                "scroll"
            }
            Press(chord) => {
                w.send(key(&chord)?)?;
                start = target.last;
                "press"
            }
            Type(text) => {
                type_text(w, &text, deadline)?;
                start = target.last;
                "type"
            }
            TypeInto(text, selector) => {
                let query = Query::one(selector)?;
                let node;
                (node, start) = self.access.find(w, &query, deadline)?.target(track)?;
                node.verify_focus(w, &query, deadline)?;
                type_text(w, &text, deadline)?;
                "type"
            }
            Secret(alias) => {
                let secret = self.grant.secrets.get(&alias, &w.app)?;
                let node = self.access.find(w, &Query::password(&secret.field), deadline)?.node()?;
                node.fill_password(w, &secret.field, secret.value(), deadline)?;
                "secret"
            }
            Controls(filter) => return Ok(self.access.find(w, &Query::list(filter)?, deadline)?.list()),
            Read(selector) => return Ok(find(selector)?.node()?.read(16384)?.into()),
            Center(selector) => {
                let frame = target.frame()?;
                let found = find(selector)?;
                ensure!(found.area == frame.area, "Call app.capture() after moving or resizing the window");
                let [x, y] =
                    found.node()?.center(frame.area).context("Control has no window-local center")?;
                return Ok(json!([(x * frame.width as f64) as u32, (y * frame.height as f64) as u32]));
            }
            Fill(selector, text) => {
                let node;
                (node, start) = find(selector)?.target(track)?;
                node.fill(w, &text, deadline)?;
                readback = Some(Readback::Text(node, text));
                "fill"
            }
            Activate(selector) => {
                let node;
                (node, start) = find(selector)?.target(track)?;
                node.click(w, deadline)?;
                readback = Some(Readback::Button(node));
                "activate"
            }
        };
        self.actions += 1;
        if track {
            let now = clock_gettime(ClockId::Monotonic);
            let event = Event {
                id: id.into(),
                name: self.grant.name.clone(),
                op: op.into(),
                n: self.actions,
                us: now.tv_sec * 1_000_000 + now.tv_nsec / 1000,
                start,
                end,
            };
            target.last = end.or(event.start);
            let mut line = serde_json::to_vec(&event)?;
            line.push(b'\n');
            if let Some(file) = &target.preview
                && file.write_at(&line, 0).ok() != Some(line.len())
            {
                target.preview = None;
            }
            if let Some(file) = &mut self.trace {
                file.write_all(&line).context("Trace failed after input. Check the window")?;
            }
        }
        match readback {
            Some(Readback::Text(node, text)) => {
                ensure!(node.read(65536)? == text, "Edited text did not match readback")
            }
            Some(Readback::Button(node)) => node.wait_release(deadline)?,
            None => {}
        }
        Ok(Value::Null)
    }
}
