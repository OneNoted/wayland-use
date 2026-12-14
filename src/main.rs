mod access;
mod control;
mod images;
mod mcp;
mod runtime;
mod script;
mod secret;

use anyhow::{Context, Result, ensure};
use clap::{Args, Parser, Subcommand};
use runtime::Program;
use std::{
    env,
    ffi::OsString,
    io::{self, Read},
    os::unix::process::CommandExt,
    path::{Path, PathBuf},
    process::{Command, ExitCode, Stdio},
};
use wayland_use::{clients, private_file, window_id};

const API: &str = include_str!("wayland-use.d.ts");

#[derive(Parser)]
#[command(version, about)]
struct Cli {
    #[command(subcommand)]
    command: Mode,
}

#[derive(Subcommand)]
enum Mode {
    #[command(about = "List native windows and stable IDs")]
    Windows,
    #[command(about = "Print the scripting API")]
    Api,
    #[command(about = "Run a JS or TS function body from a file or stdin")]
    Run {
        #[command(flatten)]
        grant: Grant,
        #[command(flatten)]
        source: Source,
        #[arg(
            long,
            default_value = "{}",
            value_name = "JSON",
            help = "desktop.input object, or - for stdin"
        )]
        input: String,
        #[arg(long, help = "Type-check JavaScript before running")]
        check: bool,
        #[arg(long, value_name = "FILE", help = "Create a private action trace")]
        trace: Option<PathBuf>,
        #[arg(
            long,
            value_name = "DIR",
            conflicts_with = "text_only",
            help = "Parent for a new private PNG directory"
        )]
        images: Option<PathBuf>,
    },
    #[command(about = "Type-check without desktop access")]
    Check(Source),
    #[command(about = "Serve one run tool over stdio")]
    Mcp {
        #[command(flatten)]
        grant: Grant,
        #[arg(long = "script", value_name = "FILE", help = "Register a .js or .ts file by name. Repeatable")]
        scripts: Vec<PathBuf>,
    },
    #[command(
        about = "Preview or record up to ten windows. See watch --help",
        disable_help_flag = true,
        trailing_var_arg = true
    )]
    Watch {
        #[arg(allow_hyphen_values = true)]
        args: Vec<OsString>,
    },
    #[command(about = "Seal a value for one application and password field")]
    Secret(secret::Seal),
    #[command(about = "Check local desktop support")]
    Doctor,
}

#[derive(Args, Clone)]
pub struct Grant {
    #[arg(long="allow-window",value_name="ID",value_parser=window_id,help="Grant a background window. Repeatable")]
    ids: Vec<String>,
    #[arg(long,default_value="Agent",value_parser=agent_name,help="Label in the viewer and trace")]
    name: String,
    #[arg(long,default_value_t=30000,value_parser=clap::value_parser!(u32).range(1..=120000),help="Time per program, up to 120000 ms")]
    timeout_ms: u32,
    #[arg(long,default_value_t=4096,value_parser=clap::value_parser!(u32).range(1..=16384),help="Host calls per program, up to 16384")]
    max_calls: u32,
    #[arg(long, help = "Keep pixels local and return text only")]
    text_only: bool,
    #[command(flatten)]
    secrets: secret::Grants,
}

impl Grant {
    fn images(&self) -> bool {
        !self.text_only && !self.secrets.enabled()
    }

    fn validate(&mut self) -> Result<()> {
        self.ids.sort_unstable();
        self.ids.dedup();
        self.secrets.validate(&self.ids)
    }
}

#[derive(Args)]
struct Source {
    #[arg(long, help = "Read TypeScript. Automatic for .ts files")]
    ts: bool,
    #[arg(default_value = "-")]
    file: PathBuf,
}

impl Source {
    fn typescript(&self) -> bool {
        self.ts || self.file.extension().is_some_and(|s| s == "ts")
    }
}

fn agent_name(s: &str) -> Result<String, String> {
    if !s.trim().is_empty()
        && s.len() <= 24
        && s.bytes().all(|c| c.is_ascii_alphanumeric() || b" .-_".contains(&c))
    {
        Ok(s.into())
    } else {
        Err("Use 1 to 24 ASCII letters, numbers, spaces, dots, dashes or underscores".into())
    }
}

fn helper(name: &str) -> PathBuf {
    let exe = env::current_exe().expect("Current executable");
    let sibling = exe.with_file_name(name);
    if sibling.exists() { sibling } else { exe.with_file_name("../lib/wayland-use").join(name) }
}

fn execute() -> Result<ExitCode> {
    match Cli::parse().command {
        Mode::Windows => println!("{}", serde_json::to_string(&clients()?)?),
        Mode::Api => print!("{API}"),
        Mode::Watch { args } => {
            return Err(Command::new(helper("wayland-use-watch")).args(args).exec())
                .context("Install wayland-use-watch and Cairo");
        }
        Mode::Check(source) => {
            script::prepare(&script::read(&source.file)?, source.typescript(), true)?;
            println!("OK");
        }
        Mode::Run { mut grant, source, mut input, check, trace, images } => {
            grant.validate()?;
            if input == "-" {
                ensure!(source.file != Path::new("-"), "Use --input - with a script file");
                input.clear();
                io::stdin().take((script::MAX_INPUT + 1) as u64).read_to_string(&mut input)?;
            }
            let code = script::read(&source.file)?;
            let trace =
                trace.as_deref().map(private_file).transpose().context("Use a new private trace path")?;
            let program = Program::Inline { code: &code, ts: source.typescript(), check };
            let reply = runtime::run(grant, program, &input, trace, images::Sink::local(images));
            println!("{reply}");
            if reply.get("error").is_some() {
                return Ok(ExitCode::FAILURE);
            }
        }
        Mode::Mcp { mut grant, scripts } => {
            grant.validate()?;
            mcp::serve(grant, &scripts)?;
        }
        Mode::Secret(seal) => seal.create()?,
        Mode::Doctor => doctor()?,
    }
    Ok(ExitCode::SUCCESS)
}

fn doctor() -> Result<()> {
    let viewer = Command::new(helper("wayland-use-watch"))
        .arg("--help")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success());
    let plugin = helper("wayland-use-hyprland.so");
    let available = |lib: &str| unsafe { libloading::Library::new(lib) }.is_ok();
    for (name, ok, missing) in [
        ("JavaScript", true, ""),
        ("TypeScript", script::compiler_installed(), "optional, install with --typescript and bubblewrap"),
        ("Viewer", viewer, "install the viewer and Cairo"),
        ("Controls", access::available(), "AT-SPI bus unavailable"),
        ("Key names", available("libevdev.so.2"), "install libevdev"),
        ("Bridge file", plugin.is_file(), "run ./install --plugin with matching Hyprland headers"),
    ] {
        println!("{name:<16}{}", if ok { "ready" } else { missing });
    }
    if env::var_os("HYPRLAND_INSTANCE_SIGNATURE").is_none() {
        println!("{:<16}no active session", "Hyprland");
        return Ok(());
    }
    println!("{:<16}{} native windows", "Hyprland", clients()?.len());
    match wayland_use::plugin_version()? {
        Some(version) if version == env!("CARGO_PKG_VERSION") && wayland_use::bridge_ready() => {
            println!("{:<16}loaded ({version})", "Input")
        }
        Some(version) => println!("{:<16}version {version} loaded, rebuild and reload", "Input"),
        None => println!("{:<16}plugin not loaded", "Input"),
    }
    Ok(())
}

fn main() -> ExitCode {
    execute().unwrap_or_else(|e| {
        eprintln!("wayland-use: {e:#}");
        ExitCode::from(2)
    })
}
