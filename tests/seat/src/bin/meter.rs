use anyhow::{Result, ensure};
use std::{env, io, mem::MaybeUninit, process::Command};

fn main() -> Result<()> {
    // wait4 in Python also counts the interpreter's resident pages before exec.
    let mut args = env::args_os().skip(1);
    let status = Command::new(args.next().unwrap()).args(args).status()?;
    ensure!(status.success(), "runner {status}");
    let mut usage = MaybeUninit::uninit();
    if unsafe { libc::getrusage(libc::RUSAGE_CHILDREN, usage.as_mut_ptr()) } != 0 {
        return Err(io::Error::last_os_error().into());
    }
    let u = unsafe { usage.assume_init() };
    let micros = |t: libc::timeval| t.tv_sec * 1_000_000 + t.tv_usec;
    eprintln!("{} {}", micros(u.ru_utime) + micros(u.ru_stime), u.ru_maxrss);
    Ok(())
}
