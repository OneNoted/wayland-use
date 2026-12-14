use super::bus::{Args, Bus, Item, string};
use anyhow::{Context, Result, bail, ensure};
use std::{cell::RefCell, rc::Rc};
use wayland_use::input::{Geometry, Point};

const ROOT: &str = "/org/a11y/atspi/accessible/root";
const ACCESSIBLE: &str = "org.a11y.atspi.Accessible";
const TEXT: &str = "org.a11y.atspi.Text";
const PROPERTIES: &str = "org.freedesktop.DBus.Properties";
const ACTION: &str = "org.a11y.atspi.Action";
pub const PASSWORD: u32 = 40;
pub const BUTTON: u32 = 43;
pub const EDITABLE: u32 = 1 << 7;
pub const FOCUSED: u32 = 1 << 12;
pub const PRESSED: u32 = 1 << 20;

type Shared = Rc<RefCell<Bus>>;

#[derive(Debug)]
pub struct StaleControl(pub &'static str);

impl std::fmt::Display for StaleControl {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str(self.0)
    }
}

pub struct Node {
    bus: Shared,
    name: Rc<str>,
    path: String,
}

fn int(v: Item) -> Result<i32> {
    let Item::Int32(n) = v else { bail!("Expected AT-SPI integer") };
    Ok(n)
}

fn children<T>(v: Item, mut to_node: impl FnMut(&str, &str) -> Result<T>) -> Result<Vec<T>> {
    let Item::Array(value) = v else { bail!("Expected AT-SPI children") };
    let mut items = value.items_iter();
    let mut out = Vec::new();
    while let Some(item) = items.try_next()? {
        let Item::Struct(pair) = item else { bail!("Expected AT-SPI reference") };
        let mut fields = pair.fields_iter()?;
        let (Some(Item::String(name)), Some(Item::ObjectPath(path))) =
            (fields.try_next()?, fields.try_next()?)
        else {
            bail!("Expected AT-SPI reference")
        };
        out.push(to_node(name, path)?);
        if out.len() > super::MAX_NODES {
            break;
        }
    }
    Ok(out)
}

impl Node {
    // This first query prompts Chromium to populate the rest of the tree.
    pub fn request_tree(&self) {
        let _ = self.call(ACCESSIBLE, "GetAttributes", Args::Empty, |_| Ok(()));
    }

    pub fn application(bus: &Shared, pid: i32) -> Result<Self> {
        let mut channel = bus.borrow_mut();
        let apps =
            channel.call("org.a11y.atspi.Registry", ROOT, ACCESSIBLE, "GetChildren", Args::Empty, |v| {
                children(v, |name, path| Ok((String::from(name), String::from(path))))
            })?;
        ensure!(apps.len() <= super::MAX_NODES, "Too many accessibility applications");
        let mut apps =
            apps.into_iter().filter(|(name, _)| name.starts_with(':') && channel.pid(name).ok() == Some(pid));
        let (name, path) =
            apps.next().context("No accessible application. Check AT-SPI or capture the window")?;
        ensure!(apps.next().is_none(), "Multiple accessibility apps for the target process");
        Ok(Self { bus: bus.clone(), name: name.into(), path })
    }

    fn call<T>(
        &self,
        interface: &str,
        member: &str,
        args: Args,
        decode: impl FnOnce(Item) -> Result<T>,
    ) -> Result<T> {
        self.bus.borrow_mut().call(&self.name, &self.path, interface, member, args, decode)
    }

    pub fn children(&self) -> Result<Vec<Self>> {
        self.call(ACCESSIBLE, "GetChildren", Args::Empty, |v| {
            children(v, |name, path| {
                ensure!(name == &*self.name, "Control belongs to a different process");
                Ok(Self { bus: self.bus.clone(), name: self.name.clone(), path: path.into() })
            })
        })
    }

    pub fn pid(&self) -> Result<i32> {
        self.bus.borrow_mut().pid(&self.name)
    }
    pub fn name(&self) -> Result<String> {
        self.call(PROPERTIES, "Get", Args::Property(ACCESSIBLE, "Name"), string)
    }
    pub fn role(&self) -> Result<u32> {
        self.call(ACCESSIBLE, "GetRole", Args::Empty, |v| match v {
            Item::UInt32(0) => bail!(StaleControl("The control disappeared during lookup")),
            Item::UInt32(n) => Ok(n),
            _ => bail!("Missing AT-SPI role"),
        })
    }

    pub fn role_name(&self, role: u32) -> Result<String> {
        Ok(match role {
            11 => "combo box",
            18 => "drawing area",
            20 => "filler",
            23 => "frame",
            29 => "label",
            33 => "menu",
            35 => "menu item",
            39 => "panel",
            40 => "password text",
            43 => "button",
            61 => "text",
            73 => "paragraph",
            79 => "entry",
            _ => return self.call(ACCESSIBLE, "GetRoleName", Args::Empty, string),
        }
        .into())
    }

    pub fn states(&self) -> Result<u32> {
        self.call(ACCESSIBLE, "GetState", Args::Empty, |value| {
            let Item::Array(values) = value else { bail!("Missing states") };
            let Some(Item::UInt32(word)) = values.items_iter().try_next()? else {
                bail!("Missing state flags")
            };
            Ok(word)
        })
    }

    fn supports(&self, interface: &str) -> Result<bool> {
        self.call(ACCESSIBLE, "GetInterfaces", Args::Empty, |value| {
            let Item::Array(interfaces) = value else { bail!("Missing interfaces") };
            let mut list = interfaces.items_iter();
            while let Some(Item::String(name)) = list.try_next()? {
                if name == interface {
                    return Ok(true);
                }
            }
            Ok(false)
        })
    }

    pub fn center(&self, [_, _, w, h]: Geometry) -> Option<Point> {
        let [x, y, width, height] = self
            .call("org.a11y.atspi.Component", "GetExtents", Args::Coord(1), |value| {
                let Item::Struct(rect) = value else { bail!("Expected AT-SPI bounds") };
                let mut fields = rect.fields_iter()?;
                let mut out = [0; 4];
                for v in &mut out {
                    *v = int(fields.try_next()?.context("Missing extent")?)?;
                }
                Ok(out)
            })
            .ok()?;
        let u = (x as f64 + width as f64 / 2.) / w;
        let v = (y as f64 + height as f64 / 2.) / h;
        (width > 0 && height > 0 && (0.0..1.).contains(&u) && (0.0..1.).contains(&v)).then_some([u, v])
    }

    pub fn read(&self, limit: usize) -> Result<String> {
        let role = self.role()?;
        ensure!(role != PASSWORD, "Cannot read this control");
        if !self.supports(TEXT)? {
            return self.name();
        }
        let n = self.call(PROPERTIES, "Get", Args::Property(TEXT, "CharacterCount"), int)?;
        ensure!(n >= 0, "Cannot read text");
        ensure!(n as usize <= limit, "Text exceeds the read limit");
        if n == 0 {
            return Ok(String::new());
        }
        let s = self.call(TEXT, "GetText", Args::Range(0, n), string)?;
        if matches!(role, 79 | 11)
            && n <= 128
            && s.chars().all(|c| c == '\u{fffc}')
            && self.states()? & EDITABLE != 0
        {
            let children = self.children()?;
            if children.len() != n as usize {
                return Ok(s);
            }
            let mut plain = String::new();
            for (i, child) in children.into_iter().enumerate() {
                if child.role()? != 73 || child.states()? & EDITABLE == 0 {
                    return Ok(s);
                }
                let line = child.read(limit)?;
                if i > 0 {
                    plain.push('\n');
                }
                if line != "\n" {
                    plain.push_str(&line);
                }
                ensure!(plain.chars().count() <= limit, "Text exceeds the read limit");
            }
            return Ok(plain);
        }
        Ok(s)
    }

    pub(super) fn set(&self, text: &str, guard: impl FnOnce() -> Result<()>) -> Result<()> {
        let edit = "org.a11y.atspi.EditableText";
        if !self.supports(edit)? {
            ensure!(self.role()? != PASSWORD && self.states()? & EDITABLE != 0, "Control cannot be edited");
            bail!("No direct edit. For an empty text field use click(field).type(text, field)")
        }
        guard()?;
        self.call(edit, "SetTextContents", Args::Text(text), |v| {
            ensure!(matches!(v, Item::Bool(true)), "AT-SPI edit failed. Check the target");
            Ok(())
        })
    }

    pub(super) fn activate(&self, guard: impl FnOnce() -> Result<()>) -> Result<()> {
        ensure!(
            self.supports(ACTION)?
                && self.call(PROPERTIES, "Get", Args::Property(ACTION, "NActions"), int)? > 0,
            "Control has no default action"
        );
        guard()?;
        self.call(ACTION, "DoAction", Args::Index(0), |v| {
            ensure!(matches!(v, Item::Bool(true)), "AT-SPI action failed. Check the target");
            Ok(())
        })
    }
}
