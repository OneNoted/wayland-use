use anyhow::{Context, Result, bail, ensure};
pub use mini_sansio_dbus::IncomingValue as Item;
use mini_sansio_dbus::{
    DBusConnection, DBusConnector, DBusConnectorWants, DBusSerial, MessageType, OutgoingQueue,
    SliceMessageEncoder as Encoder, dbus_body,
};
use std::{
    io::{Read, Write},
    os::{
        linux::net::SocketAddrExt,
        unix::net::{SocketAddr, UnixStream},
    },
    time::Duration,
};
use zeroize::Zeroizing;

const DBUS: &str = "org.freedesktop.DBus";
const ROOT: &str = "/org/freedesktop/DBus";

pub enum Args<'a> {
    Empty,
    Text(&'a str),
    Property(&'a str, &'a str),
    Index(i32),
    Coord(u32),
    Range(i32, i32),
}

pub struct Bus {
    stream: UnixStream,
    wire: DBusConnection,
    serial: DBusSerial,
    buffer: Vec<u8>,
}

// Requests are synchronous. Writes go straight to the socket.
struct NoQueue;
impl OutgoingQueue for NoQueue {
    fn push_raw(&mut self, _: &[u8]) -> u32 {
        unreachable!()
    }
    fn peek(&self) -> Option<&[u8]> {
        None
    }
    fn pop(&mut self) {
        unreachable!()
    }
}

pub fn string(item: Item) -> Result<String> {
    let Item::String(s) = item else { bail!("Expected D-Bus string") };
    Ok(s.into())
}

impl Bus {
    pub fn accessibility() -> Result<Self> {
        let session = std::env::var("DBUS_SESSION_BUS_ADDRESS")
            .or_else(|_| std::env::var("XDG_RUNTIME_DIR").map(|dir| format!("unix:path={dir}/bus")))?;
        let addr = Self::connect(&session)?.call(
            "org.a11y.Bus",
            "/org/a11y/bus",
            "org.a11y.Bus",
            "GetAddress",
            Args::Empty,
            string,
        )?;
        Self::connect(&addr)
    }

    fn connect(address: &str) -> Result<Self> {
        let path = address.split([',', ';']).next().unwrap_or_default();
        let addr = if let Some(path) = path.strip_prefix("unix:path=") {
            SocketAddr::from_pathname(path)?
        } else {
            SocketAddr::from_abstract_name(
                path.strip_prefix("unix:abstract=").context("Expected a local session bus")?,
            )?
        };
        let mut stream = UnixStream::connect_addr(&addr)?;
        let timeout = Some(Duration::from_millis(1500));
        stream.set_read_timeout(timeout)?;
        stream.set_write_timeout(timeout)?;
        let mut auth = DBusConnector::new();
        let mut scratch = [0; 1024];
        let seq = loop {
            match auth.wants(&mut scratch)? {
                DBusConnectorWants::Read { buf, .. } => {
                    let n = stream.read(buf)?;
                    ensure!(n > 0, "Session bus closed");
                    auth.satisfy_read(n, &scratch)?;
                }
                DBusConnectorWants::Write { buf, .. } => {
                    let n = stream.write(buf)?;
                    ensure!(n > 0, "Session bus closed");
                    if let Some(seq) = auth.satisfy_write(n)? {
                        break seq;
                    }
                }
            }
        };
        let mut bus = Self {
            stream,
            wire: DBusConnection::new(seq),
            serial: DBusSerial::new(),
            buffer: vec![0; 264 << 10],
        };
        bus.call(DBUS, ROOT, DBUS, "Hello", Args::Empty, string)?;
        Ok(bus)
    }

    pub fn pid(&mut self, name: &str) -> Result<i32> {
        self.call(DBUS, ROOT, DBUS, "GetConnectionUnixProcessID", Args::Text(name), |v| match v {
            Item::UInt32(n) => Ok(n as i32),
            _ => bail!("Expected application PID"),
        })
    }

    pub fn call<T>(
        &mut self,
        to: &str,
        path: &str,
        interface: &str,
        member: &str,
        args: Args,
        decode: impl FnOnce(Item) -> Result<T>,
    ) -> Result<T> {
        let mut data = Zeroizing::new(Vec::new());
        let buf = if let Args::Text(s) = args {
            data.resize(2048 + path.len() + s.len(), 0);
            &mut **data
        } else {
            &mut self.buffer[..]
        };
        let mut message = Encoder::new(buf, MessageType::MethodCall)?;
        message.set_destination(to)?;
        message.set_path(path)?;
        message.set_interface(interface)?;
        message.set_member(member)?;
        match args {
            Args::Empty => (),
            Args::Text(s) => dbus_body!(message, { str(s) }),
            Args::Property(i, k) => dbus_body!(message,{str(i),str(k)}),
            Args::Coord(i) => dbus_body!(message, { u32(i) }),
            Args::Index(i) => dbus_body!(message, { i32(i) }),
            Args::Range(a, b) => dbus_body!(message,{i32(a),i32(b)}),
        }
        let len = message.finish()?;
        let id = self.serial.current();
        self.serial.advance();
        DBusSerial::write_to_message(&mut buf[..len], id)?;
        self.stream.write_all(&buf[..len])?;
        drop(data);
        loop {
            let (read, _) = self.wire.wants(&NoQueue, &mut self.buffer)?;
            let n = self.stream.read(read.buf)?;
            ensure!(n > 0, "Accessibility bus closed");
            let Some(reply) = self.wire.satisfy_read(n, &self.buffer)? else { continue };
            if reply.reply_serial != Some(id) {
                continue;
            }
            ensure!(reply.message_type == MessageType::MethodReturn, "AT-SPI {member} failed");
            let mut first = reply
                .body
                .context("Empty AT-SPI response")?
                .try_next()?
                .context("Missing AT-SPI response")?;
            if let Item::Variant(v) = first {
                first = v.materialize()?;
            }
            return decode(first);
        }
    }
}
