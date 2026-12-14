use crate::{
    Grant,
    images::Sink,
    runtime::{self, Program},
    script,
};
use anyhow::{Context, Result, ensure};
use rustix::{
    event::{PollFd, PollFlags, poll},
    io::{read, retry_on_intr},
};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    fs::File,
    io::{self, Read, Write},
    os::{fd::AsRawFd, unix::net::UnixStream},
    path::PathBuf,
};

const VERSIONS: [&str; 5] = ["2026-07-28", "2025-11-25", "2025-06-18", "2025-03-26", "2024-11-05"];
const VERSION: &str = "io.modelcontextprotocol/protocolVersion";
const INFO: &str = "io.modelcontextprotocol/serverInfo";
const CLIENT: &str = "io.modelcontextprotocol/clientInfo";
const CAPS: &str = "io.modelcontextprotocol/clientCapabilities";
const MAX_LINE: usize = 2 << 20;
const CACHE_MS: u32 = 60_000;

struct Script {
    source: String,
    hint: String,
}
type Scripts = BTreeMap<String, Script>;

fn load(paths: &[PathBuf]) -> Result<Scripts> {
    let mut scripts = Scripts::new();
    for path in paths {
        let name = path.file_stem().and_then(|s| s.to_str()).context("Expected a script filename")?;
        let ext = path.extension().and_then(|s| s.to_str());
        ensure!(
            matches!(ext, Some("js" | "ts"))
                && (1..=64).contains(&name.len())
                && name.bytes().all(|c| c.is_ascii_alphanumeric() || b"-_".contains(&c)),
            "Use a short .js or .ts filename"
        );
        ensure!(!scripts.contains_key(name), "Duplicate script name {name}");
        let body = script::read(path)?;
        let hint = body.strip_prefix("// @usage ").and_then(|s| s.lines().next()).unwrap_or_default();
        ensure!(hint.len() <= 200, "Use up to 200 bytes for @usage");
        let source = script::prepare(&body, ext == Some("ts"), false)?;
        scripts.insert(name.to_owned(), Script { source, hint: hint.into() });
    }
    Ok(scripts)
}

fn tool(scripts: &Scripts, typed: bool, grant: &Grant) -> Value {
    let mut props = json!({"code":{"type":"string","maxLength":script::MAX_SCRIPT}});
    let mut schema = json!({"type":"object","additionalProperties":false});
    if typed {
        props["language"] = json!({"type":"string","enum":["javascript","typescript"]});
        props["check"] = json!({"type":"boolean","description":"Type-check JS first"});
    }
    if scripts.is_empty() {
        schema["required"] = json!(["code"]);
    } else {
        let hints = scripts
            .iter()
            .filter(|(_, s)| !s.hint.is_empty())
            .map(|(name, s)| format!("{name} {}", s.hint))
            .collect::<Vec<_>>()
            .join("\n");
        props["script"] = json!({"type":"string","enum":scripts.keys().collect::<Vec<_>>()});
        if !hints.is_empty() {
            props["script"]["description"] = hints.into();
        }
        props["input"] = json!({"type":"object","description":"desktop.input"});
        props["code"]["description"] = "Pass either code or a saved script name".into();
    }
    schema["properties"] = props;
    let frames = if grant.secrets.enabled() {
        "Capture is off for private fields. Use w.fillSecret(alias)."
    } else if grant.images() {
        "w.capture() keeps pixels local. w.screenshot([x,y,width,height]) attaches a PNG."
    } else {
        "Text only. Inspect w.capture().changed or .pixels() locally."
    };
    let description = format!(
        "JavaScript body for background windows. Return JSON. Batch actions without sleeps. \
         const w=desktop.window(); return w.controls({{limit:8}}); \
         Wait only for required state. w.click('Save'); desktop.waitFor(()=>w.read('Status')==='Saved'). \
         w.fill('Message',text) replaces text. w.press('Ctrl+K'), desktop.windows(), desktop.window(id). {frames} \
         Verify effects before retrying. return desktop.help() for types."
    );
    json!({"name":"run","description":description,"inputSchema":schema})
}

fn arguments<'a>(args: &'a Value, scripts: &'a Scripts, typed: bool) -> Result<(Program<'a>, String)> {
    let obj = args.as_object().context("Pass a code string in arguments")?;
    let input = match obj.get("input") {
        Some(v) => {
            ensure!(
                !scripts.is_empty() && v.is_object(),
                "input needs a registered script and a JSON object"
            );
            v.to_string()
        }
        None => "{}".into(),
    };
    let len = obj.len() - usize::from(obj.contains_key("input"));
    let program = if let Some(name) = obj.get("script") {
        ensure!(len == 1, "Pass script alone or with input");
        let body = name
            .as_str()
            .and_then(|n| scripts.get(n))
            .context("Unknown script. See tools/list for registered names")?;
        Program::Saved(&body.source)
    } else {
        let code = obj.get("code").and_then(Value::as_str).context("Pass a code string")?;
        let check = obj.get("check");
        let language = obj.get("language");
        ensure!(
            len == 1 + usize::from(check.is_some()) + usize::from(language.is_some()),
            "Unknown argument. See tools/list"
        );
        ensure!(typed || len == 1, "Only code is available. Install TypeScript for language and check");
        let ts = match language.and_then(Value::as_str) {
            None if language.is_none() => false,
            Some("javascript") => false,
            Some("typescript") => true,
            _ => anyhow::bail!("language must be javascript or typescript"),
        };
        let check = match check {
            None => false,
            Some(v) => v.as_bool().context("check must be a boolean")?,
        };
        Program::Inline { code, ts, check }
    };
    Ok((program, input))
}

fn identity() -> Value {
    json!({"name":env!("CARGO_PKG_NAME"),"version":env!("CARGO_PKG_VERSION")})
}
fn error(id: &Value, code: i32, message: &str) -> Value {
    let mut response = json!({"jsonrpc":"2.0","error":{"code":code,"message":message}});
    if id.is_string() || id.is_i64() || id.is_u64() {
        response["id"] = id.clone()
    }
    response
}

fn reply(id: &Value, mut result: Value, current: bool) -> Value {
    if current {
        result["resultType"] = "complete".into();
        result["_meta"][INFO] = identity();
    }
    let mut response = json!({"jsonrpc":"2.0","id":id});
    response["result"] = result;
    response
}

fn content(mut value: Value) -> Value {
    let images = value.as_object_mut().unwrap().remove("images");
    let mut blocks = vec![json!({"type":"text","text":value.to_string()})];
    if let Some(Value::Array(images)) = images {
        for mut image in images {
            let mut block = json!({"type":"image","mimeType":"image/png"});
            block["data"] = image["data"].take();
            blocks.push(block);
        }
    }
    let mut result = json!({"isError":value.get("error").is_some()});
    result["content"] = Value::Array(blocks);
    result
}

struct Worker {
    id: Value,
    current: bool,
    pid: i32,
    reader: UnixStream,
    data: Vec<u8>,
}

impl Worker {
    fn launch(grant: &Grant, id: &Value, current: bool, program: Program, input: &str) -> Result<Self> {
        let (reader, mut writer) = UnixStream::pair()?;
        let null = File::options().read(true).write(true).open("/dev/null")?;
        let parent = std::process::id() as i32;
        // The parent stays single threaded. Each child owns its VM, AT-SPI connection and leases.
        let pid = unsafe { libc::fork() };
        if pid < 0 {
            return Err(io::Error::last_os_error().into());
        }
        if pid == 0 {
            unsafe {
                if libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL) != 0
                    || libc::getppid() != parent
                    || libc::dup2(null.as_raw_fd(), 0) < 0
                    || libc::dup2(null.as_raw_fd(), 1) < 0
                {
                    libc::_exit(1)
                }
            }
            drop(reader);
            let result = runtime::run(grant.clone(), program, input, None, Sink::mcp());
            let packet = reply(id, content(result), current);
            let ok = serde_json::to_writer(&mut writer, &packet).is_ok();
            unsafe { libc::_exit(i32::from(!ok)) }
        }
        Ok(Self { id: id.clone(), current, pid, reader, data: vec![] })
    }

    fn cancel(&mut self) {
        unsafe {
            libc::kill(self.pid, libc::SIGKILL);
        }
        self.id = Value::Null;
    }

    fn reap(&mut self) -> bool {
        let mut status = 0;
        while unsafe { libc::waitpid(self.pid, &mut status, 0) } < 0 {
            if io::Error::last_os_error().kind() != io::ErrorKind::Interrupted {
                return false;
            }
        }
        self.pid = 0;
        status == 0
    }

    fn drain(&mut self, buf: &mut [u8]) -> Result<bool> {
        let n = self.reader.read(buf)?;
        if n > 0 {
            self.data.extend_from_slice(&buf[..n]);
            ensure!(self.data.len() <= 7 << 20, "Worker response too large");
            return Ok(false);
        }
        let ok = self.reap();
        if self.id.is_null() {
            return Ok(true);
        }
        if !ok || self.data.is_empty() {
            let failure = content(json!({"error":"Worker stopped. Check the target before retrying"}));
            self.data = serde_json::to_vec(&reply(&self.id, failure, self.current))?;
        }
        self.data.push(b'\n');
        io::stdout().write_all(&self.data)?;
        Ok(true)
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        if self.pid > 0 {
            self.cancel();
            self.reap();
        }
    }
}

struct Server {
    grant: Grant,
    scripts: Scripts,
    typed: bool,
    initialized: bool,
    workers: Vec<Worker>,
}

impl Server {
    fn dispatch(&mut self, line: &[u8]) -> Option<Value> {
        let Ok(request) = serde_json::from_slice::<Value>(line) else {
            return Some(error(&Value::Null, -32700, "Parse error"));
        };
        let Some(method) = request["method"].as_str() else {
            return Some(error(&request["id"], -32600, "Invalid request"));
        };
        let params = &request["params"];
        if request["jsonrpc"] != "2.0" || !runtime::within_depth(&request, 64) {
            return Some(error(&request["id"], -32600, "Invalid request"));
        }
        let Some(id) = request.get("id") else {
            if method == "notifications/cancelled"
                && let Some(id) = params.get("requestId")
                && let Some(worker) = self.workers.iter_mut().find(|w| w.id == *id)
            {
                worker.cancel();
            }
            return None;
        };
        if !id.is_string() && !id.is_i64() && !id.is_u64() {
            return Some(error(&Value::Null, -32600, "Invalid request ID"));
        }
        if request.get("params").is_some() && !params.is_object() {
            return Some(error(id, -32602, "Expected a params object"));
        }
        if self.workers.iter().any(|w| w.id == *id) {
            return Some(error(id, -32600, "Duplicate active request ID"));
        }
        let meta = &params["_meta"];
        let current = meta.get(VERSION).is_some();
        let respond = |result| Some(reply(id, result, current));
        if current && !meta[VERSION].is_string() {
            return Some(error(id, -32602, "Expected a protocol version string"));
        }
        if current && meta[VERSION] != VERSIONS[0] {
            let mut bad = error(id, -32022, "Unsupported protocol version");
            bad["error"]["data"] = json!({"supported":VERSIONS,"requested":meta[VERSION]});
            return Some(bad);
        }
        if current
            && (!meta[CAPS].is_object()
                || meta.get(CLIENT).is_some_and(|c| !c["name"].is_string() || !c["version"].is_string()))
        {
            return Some(error(
                id,
                -32602,
                "Expected clientCapabilities and optional clientInfo with name and version",
            ));
        }
        if !current && (meta.get(CAPS).is_some() || meta.get(CLIENT).is_some()) {
            return Some(error(id, -32602, "Missing protocol version in request metadata"));
        }
        let caps = json!({"tools":{}});
        match method {
            "server/discover" if current => respond(json!({"supportedVersions":VERSIONS,"capabilities":caps,
                "ttlMs":CACHE_MS,"cacheScope":"private"})),
            "initialize" if !current => {
                let version = params["protocolVersion"]
                    .as_str()
                    .filter(|v| VERSIONS[1..].contains(v))
                    .unwrap_or(VERSIONS[1]);
                self.initialized = true;
                respond(json!({"protocolVersion":version,"capabilities":caps,"serverInfo":identity()}))
            }
            "ping" => respond(json!({})),
            _ if !current && !self.initialized => {
                Some(error(id, -32600, "Provide protocol metadata or initialize first"))
            }
            "tools/list" => {
                let mut list = json!({"tools":[tool(&self.scripts,self.typed,&self.grant)]});
                if current {
                    list["ttlMs"] = CACHE_MS.into();
                    list["cacheScope"] = "private".into();
                }
                respond(list)
            }
            "tools/call" if params["name"] == "run" => {
                if params.get("arguments").is_some_and(|a| !a.is_object()) {
                    return Some(error(id, -32602, "Expected an arguments object"));
                }
                let (program, input) = match arguments(&params["arguments"], &self.scripts, self.typed) {
                    Ok(args) => args,
                    Err(e) => return respond(content(json!({"error":e.to_string()}))),
                };
                if self.workers.len() >= wayland_use::MAX_AGENTS {
                    return respond(content(json!({"error":"Too many concurrent programs"})));
                }
                match Worker::launch(&self.grant, id, current, program, &input) {
                    Ok(w) => {
                        self.workers.push(w);
                        None
                    }
                    Err(_) => Some(error(id, -32603, "Cannot start worker")),
                }
            }
            "tools/call" => Some(error(id, -32602, "Unknown tool")),
            _ => Some(error(id, -32601, "Method not found")),
        }
    }
}

pub fn serve(grant: Grant, paths: &[PathBuf]) -> Result<()> {
    let mut server = Server {
        grant,
        scripts: load(paths)?,
        typed: script::compiler_installed(),
        initialized: false,
        workers: vec![],
    };
    let mut line = Vec::new();
    let mut buf = [0; 32768];
    let stdin = io::stdin();
    loop {
        let count = server.workers.len() + 1;
        let mut fds: [_; wayland_use::MAX_AGENTS + 1] =
            std::array::from_fn(|_| PollFd::new(&stdin, PollFlags::IN));
        for (fd, worker) in fds[1..].iter_mut().zip(&server.workers) {
            *fd = PollFd::new(&worker.reader, PollFlags::IN);
        }
        retry_on_intr(|| poll(&mut fds[..count], None))?;
        let ready = fds.map(|fd| !fd.revents().is_empty());
        if ready[0] {
            let n = retry_on_intr(|| read(&stdin, &mut buf[..]))?;
            if n == 0 {
                return Ok(());
            }
            for &byte in &buf[..n] {
                if byte == b'\n' {
                    let answer = if line.len() > MAX_LINE {
                        Some(error(&Value::Null, -32600, "Request exceeds 2 MiB"))
                    } else if !line.is_empty() {
                        server.dispatch(&line)
                    } else {
                        None
                    };
                    if let Some(reply) = answer {
                        writeln!(io::stdout(), "{reply}")?;
                    }
                    line.clear();
                } else if line.len() <= MAX_LINE {
                    line.push(byte)
                }
            }
        }
        for i in (1..count).rev() {
            if ready[i] && server.workers[i - 1].drain(&mut buf)? {
                server.workers.swap_remove(i - 1);
            }
        }
    }
}
