use crate::{API, helper};
use anyhow::{Context, Result, bail, ensure};
use rustix::{
    fs::{MemfdFlags, memfd_create},
    process::{Resource, getrlimit, setrlimit},
};
use serde_json::json;
use std::{
    env,
    fs::File,
    io::{self, Read, Seek, Write},
    os::{fd::AsRawFd, unix::process::CommandExt},
    path::Path,
    process::{Command, Stdio},
};

pub const MAX_SCRIPT: usize = 256 << 10;
pub const MAX_INPUT: usize = 64 << 10;

pub fn read(path: &Path) -> Result<String> {
    let source: Box<dyn Read> = if path == Path::new("-") {
        Box::new(io::stdin())
    } else {
        Box::new(File::open(path).with_context(|| format!("Cannot open {}", path.display()))?)
    };
    let mut body = String::new();
    source.take((MAX_SCRIPT + 1) as u64).read_to_string(&mut body)?;
    ensure!(body.len() <= MAX_SCRIPT, "Script exceeds 256 KiB");
    Ok(body)
}

pub fn compiler_installed() -> bool {
    helper("typescript/lib/tsc").is_file()
        && env::var_os("PATH")
            .is_some_and(|paths| env::split_paths(&paths).any(|dir| dir.join("bwrap").is_file()))
}

pub fn limit(resource: Resource, cap: u64) -> io::Result<()> {
    let mut lim = getrlimit(resource);
    lim.current = Some(lim.current.unwrap_or(cap).min(cap));
    setrlimit(resource, lim)?;
    Ok(())
}

pub fn prepare(body: &str, ts: bool, check: bool) -> Result<String> {
    ensure!(body.len() <= MAX_SCRIPT, "Script exceeds 256 KiB");
    let source = format!("(async () => {{\n{body}\n}})();");
    if !check && !ts {
        return Ok(source);
    }
    ensure!(compiler_installed(), "Install the optional TypeScript compiler and bubblewrap");
    let file = if ts { "program.ts" } else { "program.js" };
    let config = json!({
        "compilerOptions": {
            "target":"es2022", "lib":["es2022"], "types":[], "allowJs":true, "checkJs":true,
            "strict":true, "noImplicitAny":false, "skipLibCheck":true, "noEmitOnError":true, "outDir":"out"
        }, "files":["wayland-use.d.ts",file]
    })
    .to_string();

    let mut cmd = Command::new("bwrap");
    cmd.args([
        "--unshare-all",
        "--die-with-parent",
        "--new-session",
        "--clearenv",
        "--setenv",
        "GOMAXPROCS",
        "2",
        "--setenv",
        "GOMEMLIMIT",
        "96MiB",
        "--ro-bind",
    ])
    .arg(helper("typescript/lib"))
    .arg("/ts");
    let mut files = Vec::new();
    for (name, data) in [(file, source.as_str()), ("wayland-use.d.ts", API), ("tsconfig.json", &config)] {
        let mut fd = File::from(memfd_create(c"source", MemfdFlags::empty())?);
        fd.write_all(data.as_bytes())?;
        fd.rewind()?;
        cmd.args(["--ro-bind-data", &fd.as_raw_fd().to_string(), &format!("/src/{name}")]);
        files.push(fd);
    }
    let mut out = File::from(memfd_create(c"output", MemfdFlags::CLOEXEC)?);
    cmd.args([
        "--proc",
        "/proc",
        "--symlink",
        "/proc/self/fd/1",
        "/src/out/program.js",
        "--chdir",
        "/src",
        "--",
        "/ts/tsc",
        "-p",
        "tsconfig.json",
        "--pretty",
        "false",
    ])
    .stdin(Stdio::null())
    .stdout(out.try_clone()?)
    .stderr(out.try_clone()?);
    unsafe {
        cmd.pre_exec(|| {
            limit(Resource::Cpu, 4)?;
            limit(Resource::As, 1536 << 20)?;
            limit(Resource::Fsize, 1 << 20)
        });
    }
    let status = cmd.status()?;
    out.rewind()?;
    let mut result = String::new();
    out.read_to_string(&mut result)?;
    ensure!(!result.is_empty(), "TypeScript compiler stopped");
    if !status.success() {
        let diagnostic = result
            .lines()
            .map(|line| {
                let at =
                    line.strip_prefix(file).and_then(|s| s.strip_prefix('(')).and_then(|s| s.split_once(','));
                if let Some((n, rest)) = at
                    && let Ok(n) = n.parse::<u32>()
                {
                    return format!("{file}({},{}", n.saturating_sub(1), rest);
                }
                line.to_owned()
            })
            .collect::<Vec<_>>()
            .join("\n");
        bail!("{}", diagnostic.chars().take(4096).collect::<String>());
    }
    Ok(if ts { result } else { source })
}
