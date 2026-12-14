mod overlay;
mod stage;

use anyhow::{Context, Result, bail, ensure};
use cairo::{Format, ImageSurface};
use clap::Parser;
use overlay::Overlay;
use rustix::{
    event::{PollFd, PollFlags, poll},
    fs::inotify,
    io::Errno,
    process::getuid,
};
use stage::{COLORS, Stage, Track};
use std::{
    fs::{self, File},
    io::{self, Write},
    mem::MaybeUninit,
    os::{
        fd::{FromRawFd, OwnedFd},
        unix::fs::{FileExt, MetadataExt},
    },
    path::{Path, PathBuf},
    process::{Child, Command, ExitCode, Stdio},
    time::{Duration, Instant},
};
use wayland_use::{clients, lock, private_file, slot, window_id};

#[derive(Parser)]
#[command(bin_name = "wayland-use watch", about = "Preview or record up to ten background windows")]
struct Cli {
    #[arg(long="allow-window",value_name="ID",required=true,value_parser=window_id,help="Background window in display order. Repeatable")]
    ids: Vec<String>,
    #[arg(long, value_name = "FILE.mp4", help = "Record all granted windows for the whole clip")]
    record: Option<PathBuf>,
    #[arg(long,default_value_t=6,value_parser=clap::value_parser!(u32).range(1..=60),requires="record",help="Clip length, 1 to 60 seconds")]
    seconds: u32,
    #[arg(long,default_value_t=24,value_parser=clap::value_parser!(u32).range(1..=30),requires="record",help="Recording rate, 1 to 30 frames per second")]
    fps: u32,
    #[arg(long, requires = "record", help = "Record without showing previews on your desktop")]
    no_overlay: bool,
}

struct Slot {
    path: PathBuf,
    file: File,
    wd: i32,
    _lease: File,
}

impl Slot {
    fn new(fd: &OwnedFd, id: &str) -> Result<Self> {
        let lease = lock(&slot(id, "display")?).context("Window has another viewer or a private grant")?;
        let path = slot(id, "preview")?;
        if let Ok(st) = path.symlink_metadata() {
            ensure!(st.is_file() && st.uid() == getuid().as_raw() && st.nlink() == 1, "Invalid preview slot");
            fs::remove_file(&path)?;
        }
        let file = private_file(&path)?;
        file.try_lock()?;
        let wd = inotify::add_watch(fd, &path, inotify::WatchFlags::MODIFY)?;
        Ok(Self { path, file, wd, _lease: lease })
    }
}

impl Drop for Slot {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}

fn receive(fd: &OwnedFd, slots: &[Slot], stage: &mut Stage, now: f64) -> Result<()> {
    let mut dirty = [false; COLORS.len()];
    let mut buf = [MaybeUninit::uninit(); 4096];
    let mut input = inotify::Reader::new(fd, &mut buf);
    loop {
        match input.next() {
            Ok(signal) => {
                for (i, slot) in slots.iter().enumerate() {
                    dirty[i] |= slot.wd == signal.wd() || signal.wd() == -1;
                }
            }
            Err(Errno::AGAIN) => break,
            Err(e) => return Err(e.into()),
        }
    }
    let mut bytes = [0; 512];
    for (i, s) in slots.iter().enumerate() {
        if !dirty[i] {
            continue;
        }
        let n = s.file.read_at(&mut bytes, 0)?;
        if let Some(line) = bytes[..n].split(|&b| b == b'\n').next()
            && let Ok(event) = serde_json::from_slice(line)
        {
            stage.0[i].receive(event, now)
        }
    }
    Ok(())
}

struct Recorder {
    child: Child,
    surface: ImageSurface,
    written: u32,
    samples: u32,
}

impl Recorder {
    fn new(path: &Path, fps: u32, (w, h): (i32, i32)) -> Result<Self> {
        let surface = ImageSurface::create(Format::Rgb24, w, h)?;
        let file = private_file(path).context("Use a new recording path")?;
        let child = Command::new("ffmpeg")
            .args([
                "-loglevel",
                "error",
                "-f",
                "rawvideo",
                "-pixel_format",
                "bgr0",
                "-video_size",
                &format!("{w}x{h}"),
                "-framerate",
                &fps.to_string(),
                "-i",
                "pipe:0",
                "-an",
                "-c:v",
                "libx264",
                "-threads",
                "2",
                "-preset",
                "veryfast",
                "-crf",
                "18",
                "-pix_fmt",
                "yuv420p",
                "-movflags",
                "+frag_keyframe+empty_moov+default_base_moof",
                "-f",
                "mp4",
                "pipe:1",
            ])
            .stdin(Stdio::piped())
            .stdout(file)
            .spawn()
            .inspect_err(|_| {
                let _ = fs::remove_file(path);
            })
            .context("Install ffmpeg with libx264 to record")?;
        Ok(Self { child, surface, written: 0, samples: 0 })
    }

    fn draw(&mut self, stage: &Stage, now: f64, frames: u32) -> Result<()> {
        stage.render(&self.surface, now, true)?;
        self.samples += 1;
        let bytes = self.surface.data().map_err(|e| anyhow::anyhow!("{e}"))?;
        let stream = self.child.stdin.as_mut().context("Encoder closed")?;
        while self.written < frames {
            stream.write_all(&bytes).context("Cannot write to ffmpeg")?;
            self.written += 1;
        }
        Ok(())
    }

    fn finish(&mut self) -> Result<()> {
        self.child.stdin.take();
        ensure!(self.child.wait()?.success(), "Recording failed. Check ffmpeg and libx264");
        Ok(())
    }
}

impl Drop for Recorder {
    fn drop(&mut self) {
        let _ = self.finish();
    }
}

fn shutdown_fd() -> Result<OwnedFd> {
    unsafe {
        let mut set = std::mem::zeroed();
        libc::sigemptyset(&mut set);
        libc::sigaddset(&mut set, libc::SIGINT);
        libc::sigaddset(&mut set, libc::SIGTERM);
        if libc::sigprocmask(libc::SIG_BLOCK, &set, std::ptr::null_mut()) != 0 {
            return Err(io::Error::last_os_error().into());
        }
        let fd = libc::signalfd(-1, &set, libc::SFD_CLOEXEC);
        if fd < 0 {
            return Err(io::Error::last_os_error().into());
        }
        Ok(OwnedFd::from_raw_fd(fd))
    }
}

fn watch(args: Cli) -> Result<()> {
    ensure!(args.ids.len() <= COLORS.len(), "Watch up to ten windows");
    for (i, id) in args.ids.iter().enumerate() {
        ensure!(!args.ids[..i].contains(id), "Window {id} was granted twice");
    }
    let list = clients()?;
    let events = inotify::init(inotify::CreateFlags::NONBLOCK | inotify::CreateFlags::CLOEXEC)?;
    let mut stage = Stage(vec![]);
    let mut slots = vec![];
    for id in &args.ids {
        let window = list.iter().find(|w| w.id == *id).context("Window unavailable")?;
        window.guard()?;
        slots.push(Slot::new(&events, id)?);
        stage.0.push(Track::new(window.clone()));
    }
    let mut view = None;
    let mut recorder =
        args.record.as_deref().map(|path| Recorder::new(path, args.fps, stage.movie_size())).transpose()?;
    let stop = shutdown_fd()?;
    let start = Instant::now();
    let elapsed = || start.elapsed().as_secs_f64();
    let mut next = 0.;
    eprintln!("Wayland Use ready");
    loop {
        let mut now = elapsed();
        if now >= next {
            let tick = now;
            receive(&events, &slots, &mut stage, now)?;
            let active = stage.active(now);
            if active || view.is_some() || recorder.is_some() {
                stage.sample(now, recorder.is_some());
            }
            now = elapsed();
            if !active {
                view = None;
            } else if !args.no_overlay {
                if view.is_none() {
                    view = Some(Overlay::new(stage.size())?);
                }
                if let Some(view) = &mut view {
                    view.draw(&stage, now)?;
                }
            }
            if let Some(clip) = &mut recorder {
                let frames = ((tick * args.fps as f64) as u32 + 1).min(args.seconds * args.fps);
                clip.draw(&stage, now, frames)?;
                if frames >= args.seconds * args.fps {
                    break;
                }
                next = frames as f64 / args.fps as f64;
            } else if active {
                next = now + stage.interval(now);
            } else {
                next = now;
            }
        }
        let rendering = recorder.is_some() || view.is_some();
        let timeout =
            rendering.then(|| Duration::from_secs_f64((next - elapsed()).max(0.)).try_into()).transpose()?;
        let updates = match &view {
            Some(view) => PollFd::new(&view.connection, PollFlags::IN),
            None => PollFd::new(&events, if rendering { PollFlags::empty() } else { PollFlags::IN }),
        };
        let mut fds = [PollFd::new(&stop, PollFlags::IN), updates];
        match poll(&mut fds, timeout.as_ref()) {
            Err(Errno::INTR) => continue,
            Err(e) => bail!("Cannot poll preview: {e}"),
            Ok(_) => {}
        }
        if !fds[0].revents().is_empty() {
            break;
        }
        if !fds[1].revents().is_empty()
            && let Some(view) = &mut view
            && !view.dispatch()?
        {
            break;
        }
    }
    if let Some(clip) = &mut recorder {
        clip.finish()?;
        eprintln!("Recorded {} frames from {} updates", clip.written, clip.samples);
    }
    Ok(())
}

fn main() -> ExitCode {
    match watch(Cli::parse()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("wayland-use watch: {e:#}");
            ExitCode::from(2)
        }
    }
}
