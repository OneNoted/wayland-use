mod atspi;
mod bus;

use anyhow::{Context, Result, bail, ensure};
use atspi::*;
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    cell::RefCell,
    collections::{HashMap, VecDeque, hash_map::Entry},
    ffi::CStr,
    rc::Rc,
    thread,
    time::{Duration, Instant},
};
use wayland_use::{
    Window,
    input::{Geometry, Input, Point},
};

const MAX_NODES: usize = 1024;

pub fn available() -> bool {
    bus::Bus::accessibility().is_ok()
}

#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Query {
    name: Option<String>,
    role: Option<String>,
    contains: Option<String>,
    focused: Option<bool>,
    nth: Option<usize>,
    limit: Option<usize>,
    #[serde(skip)]
    password: bool,
}

impl Query {
    fn parse(value: Value) -> Result<Self> {
        if let Value::String(name) = value {
            return Ok(Self { name: Some(name), ..Self::default() });
        }
        let invalid = "Unknown or invalid selector field";
        ensure!(value.as_object().is_some_and(|o| o.values().all(|v| !v.is_null())), invalid);
        let mut q: Self = serde_json::from_value(value).context(invalid)?;
        q.contains = q.contains.map(|s| s.to_lowercase());
        ensure!(
            q.focused != Some(false)
                && q.contains.as_ref().is_none_or(|s| !s.is_empty() && !s.contains('\0')),
            invalid
        );
        Ok(q)
    }

    pub fn list(value: Value) -> Result<Self> {
        let mut q = Self::parse(value)?;
        ensure!(q.nth.is_none(), "Use limit instead of nth in controls()");
        ensure!((1..=100).contains(q.limit.get_or_insert(40)), "controls() limit must be 1 to 100");
        Ok(q)
    }

    pub fn one(value: Value) -> Result<Self> {
        let q = Self::parse(value)?;
        ensure!(
            q.limit.is_none()
                && q.nth.unwrap_or(0) < MAX_NODES
                && (q.name.is_some() || q.role.is_some() || q.contains.is_some()),
            "Select a control by name, contains or role"
        );
        Ok(q)
    }

    pub fn password(name: &str) -> Self {
        Self { name: Some(name.into()), password: true, ..Self::default() }
    }

    fn matches(&self, node: &Node, role: u32) -> Result<Option<(String, String)>> {
        if self.focused.is_some() && node.states()? & FOCUSED == 0 {
            return Ok(None);
        }
        let queried = self.role.as_ref().map(|_| node.role_name(role)).transpose()?;
        if queried != self.role {
            return Ok(None);
        }
        let name = node.name()?;
        if self.name.as_ref().is_some_and(|s| s != &name)
            || (name.is_empty() && self.name.is_none() && self.role.is_none() && self.focused.is_none())
            || self.contains.as_ref().is_some_and(|s| !name.to_lowercase().contains(s))
        {
            return Ok(None);
        }
        let role_name = match queried {
            Some(role) => role,
            None if self.limit.is_some() => node.role_name(role)?,
            None => String::new(),
        };
        Ok(Some((name, role_name)))
    }
}

pub struct Found {
    pub area: Geometry,
    node: Option<Node>,
    items: Vec<Value>,
    more: bool,
}

pub enum Readback {
    Text(Node, String),
    Button(Node),
}

impl Found {
    pub fn node(self) -> Result<Node> {
        self.node.context("No matching control")
    }

    pub fn target(self, track: bool) -> Result<(Node, Option<Point>)> {
        let area = self.area;
        let node = self.node()?;
        let point = if track { node.center(area) } else { None };
        Ok((node, point))
    }

    pub fn list(self) -> Value {
        json!({"items":self.items,"more":self.more})
    }
}

#[derive(Default)]
pub struct Access {
    apps: HashMap<i32, Node>,
    bus: Option<Rc<RefCell<bus::Bus>>>,
}

impl Access {
    fn root(&mut self, w: &Window, q: &Query, deadline: Instant) -> Result<Node> {
        let pid = w.pid;
        let (app, fresh) = match self.apps.entry(pid) {
            Entry::Occupied(app) => (app.into_mut(), false),
            Entry::Vacant(slot) => {
                if self.bus.is_none() {
                    let channel =
                        bus::Bus::accessibility().context("AT-SPI unavailable on the session bus")?;
                    self.bus = Some(Rc::new(RefCell::new(channel)));
                }
                (slot.insert(Node::application(self.bus.as_ref().unwrap(), pid)?), true)
            }
        };
        let mut tops = app.children()?;
        let root = match tops.len() {
            0 => bail!("No AT-SPI window. Capture the window instead"),
            1 => tops.pop().unwrap(),
            _ => {
                // A single mapped window can have separate accessibility trees for popups.
                ensure!(!q.password, "Secret entry requires one AT-SPI window");
                ensure!(tops.len() <= MAX_NODES, "Too many AT-SPI windows");
                let title = w.current()?.title;
                ensure!(!title.trim().is_empty(), "Cannot distinguish untitled AT-SPI windows");
                let mut selected = None;
                for top in tops {
                    ensure!(Instant::now() < deadline, "Program timed out");
                    if top.name()? == title {
                        ensure!(
                            selected.is_none(),
                            "Ambiguous AT-SPI window title. Capture the window instead"
                        );
                        selected = Some(top);
                    }
                }
                selected.context("No AT-SPI window matches the title. Capture the window instead")?
            }
        };
        if fresh {
            root.request_tree()
        }
        Ok(root)
    }

    pub fn find(&mut self, w: &Window, q: &Query, deadline: Instant) -> Result<Found> {
        // A renderer can replace the tree mid-walk. Repeat only the lookup.
        let mut delays = [4, 16].into_iter();
        loop {
            ensure!(Instant::now() < deadline, "Program timed out");
            let area = w.send(Input::Semantic { acting: false })?;
            match search(self.root(w, q, deadline)?, q, area, deadline) {
                Err(e)
                    if e.is::<StaleControl>()
                        && let Some(ms) = delays.next() =>
                {
                    thread::sleep(
                        Duration::from_millis(ms).min(deadline.saturating_duration_since(Instant::now())),
                    );
                }
                result => return result,
            }
        }
    }
}

fn search(root: Node, q: &Query, area: Geometry, deadline: Instant) -> Result<Found> {
    let mut found = Found { area, node: None, items: vec![], more: false };
    let mut queue = VecDeque::from([root]);
    let (mut visited, mut matches) = (0, 0);
    while let Some(node) = queue.pop_front() {
        ensure!(Instant::now() < deadline, "Program timed out");
        visited += 1;
        let role = node.role()?;
        if role == PASSWORD && !q.password {
            continue;
        }
        let hit = if (role == PASSWORD) == q.password { q.matches(&node, role)? } else { None };
        let matched = hit.is_some();
        if let Some((mut name, role)) = hit {
            if let Some(limit) = q.limit {
                if matches == limit {
                    found.more = true;
                    break;
                }
                if name.len() > 512 {
                    name.truncate(name.floor_char_boundary(512));
                    name.push('…');
                }
                found.items.push(json!({"role":role,"name":name}));
            } else if q.nth == Some(matches) {
                found.node = Some(node);
                return Ok(found);
            } else if q.nth.is_none() && found.node.is_some() {
                bail!("Ambiguous control. Specify a role or zero-based nth")
            }
            matches += 1;
        }
        if role != PASSWORD {
            let children = node.children()?;
            for child in children {
                if visited + queue.len() >= MAX_NODES {
                    found.more = true;
                    break;
                }
                queue.push_back(child);
            }
        }
        if matched && q.nth.is_none() && q.limit.is_none() {
            found.node = Some(node)
        }
    }
    ensure!(q.limit.is_some() || !found.more, "Cannot prove a unique match in 1024 nodes. Specify nth");
    Ok(found)
}

fn guard(w: &Window, deadline: Instant) -> Result<()> {
    ensure!(Instant::now() < deadline, "Program timed out");
    w.send(Input::Semantic { acting: true })?;
    Ok(())
}

impl Node {
    pub fn verify_focus(&self, w: &Window, q: &Query, deadline: Instant) -> Result<()> {
        // Activation can return before the app moves focus. Only poll the selected node.
        let end = deadline.min(Instant::now() + Duration::from_millis(250));
        let required = EDITABLE | FOCUSED;
        let mut states = self.states()?;
        while states & required == EDITABLE && Instant::now() < end {
            thread::sleep(Duration::from_millis(8).min(end.saturating_duration_since(Instant::now())));
            states = self.states()?;
        }
        let role = self.role()?;
        ensure!(
            states & required == required && role != PASSWORD && q.matches(self, role)?.is_some(),
            "Target is not the focused editable control. No text was typed."
        );
        guard(w, deadline)
    }

    pub fn fill(&self, w: &Window, text: &str, deadline: Instant) -> Result<()> {
        ensure!(text.len() <= 65536 && !text.contains('\0'), "fill takes up to 64 KiB of text without NUL");
        self.set(text, || guard(w, deadline))
    }

    pub fn fill_password(&self, w: &Window, field: &str, text: &CStr, deadline: Instant) -> Result<()> {
        self.set(text.to_str()?, || {
            ensure!(
                self.role()? == PASSWORD
                    && self.states()? & EDITABLE != 0
                    && self.pid()? == w.pid
                    && self.name()? == field,
                "Expected a password field"
            );
            w.current()?;
            guard(w, deadline)
        })
    }

    pub fn click(&self, w: &Window, deadline: Instant) -> Result<()> {
        self.activate(|| guard(w, deadline))
    }

    pub fn wait_release(&self, deadline: Instant) -> Result<()> {
        if self.role()? == BUTTON {
            let end = deadline.min(Instant::now() + Duration::from_secs(1));
            loop {
                if self.states().unwrap_or_default() & PRESSED == 0 {
                    break;
                }
                ensure!(Instant::now() < end, "Button still pressed. Check the target");
                thread::sleep(Duration::from_millis(10));
            }
        }
        Ok(())
    }
}
