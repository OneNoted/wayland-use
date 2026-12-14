mod abi;
#[path = "../../src/input.rs"]
mod input;
mod keys;
mod server;

use abi::*;
use input::*;
use std::{ffi::c_void, sync::Mutex, time::Instant};

type Reply = Result<(), &'static str>;
static PENDING: Mutex<Vec<(u64, Instant)>> = Mutex::new(Vec::new());

fn now() -> u32 {
    let mut time = libc::timespec { tv_sec: 0, tv_nsec: 0 };
    unsafe { libc::clock_gettime(libc::CLOCK_MONOTONIC, &mut time) };
    (time.tv_sec as u32).wrapping_mul(1000).wrapping_add((time.tv_nsec / 1_000_000) as u32)
}

fn wake(id: u64) -> Reply {
    let mut pending = PENDING.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((_, last)) = pending.iter_mut().find(|(i, _)| *i == id) {
        *last = Instant::now();
    } else {
        if pending.is_empty() && !unsafe { wu_timer(1) } {
            return Err("Cannot schedule background frames");
        }
        pending.push((id, Instant::now()));
    }
    Ok(())
}

#[unsafe(no_mangle)]
extern "C" fn wu_tick(_: *mut c_void) -> i32 {
    let mut pending = PENDING.lock().unwrap_or_else(|e| e.into_inner());
    pending.retain(|(id, last)| last.elapsed().as_millis() <= 500 && unsafe { wu_frame(*id) });
    if !pending.is_empty() && !unsafe { wu_timer(20) } {
        pending.clear();
    }
    0
}

#[unsafe(no_mangle)]
extern "C" fn wu_reset() {
    *PENDING.lock().unwrap_or_else(|e| e.into_inner()) = Vec::new();
}

enum Gesture {
    Press(Button, Option<Point>),
    Wheel(Direction),
}

fn pointer(t: Target, area: Geometry, expected: Geometry, start: Point, gesture: Gesture) -> Reply {
    if area != expected {
        return Err("Window moved or resized. Capture again");
    }
    let [x, y, w, h] = area;
    let hit = |[u, v]: Point| {
        let mut local = [0.; 2];
        if !(0.0..1.0).contains(&u)
            || !(0.0..1.0).contains(&v)
            || !unsafe { wu_hit(t, x + u * w, y + v * h, local.as_mut_ptr()) }
        {
            return Err("Point outside the target surface");
        }
        Ok(local)
    };
    let [x, y] = hit(start)?;
    let end = match gesture {
        Gesture::Press(_, Some(end)) => Some(hit(end)?),
        _ => None,
    };
    unsafe {
        if !wu_pointer(t) {
            return Err("The client has no pointer");
        }
        wu_begin(t);
        let ms = now();
        loop {
            wu_enter(t, x, y);
            wu_motion(t, ms, x, y);
            wu_sync(t);
            match gesture {
                Gesture::Wheel(dir) => {
                    let horizontal = matches!(dir, Direction::Left | Direction::Right);
                    let sign = if matches!(dir, Direction::Up | Direction::Left) { -1 } else { 1 };
                    wu_axis(t, ms, horizontal, sign);
                }
                Gesture::Press(button, _) => {
                    let code = match button {
                        Button::Left => 272,
                        Button::Right => 273,
                        Button::Middle => 274,
                    };
                    wu_button(t, ms, code, true);
                    wu_sync(t);
                    if let Some([ex, ey]) = end {
                        for i in 1..=8 {
                            let s = i as f64 / 8.;
                            wu_motion(t, ms, x + (ex - x) * s, y + (ey - y) * s);
                            wu_sync(t);
                        }
                    }
                    wu_button(t, ms, code, false);
                }
            }
            wu_sync(t);
            wu_leave(t);
            wu_sync(t);
            if !wu_pointer(t) {
                break;
            }
        }
    }
    Ok(())
}

fn execute(t: Target, request: &[u8]) -> Result<Geometry, &'static str> {
    let Request { id, address: addr, pid, input } =
        serde_json::from_slice(request).map_err(|_| "Invalid Wayland Use request")?;
    let mut view = View::default();
    if !unsafe { wu_bind(t, id, addr, pid, &mut view) } {
        return Err("Target window unavailable for native input");
    }
    if view.focused {
        return Err("The target has the user's focus");
    }
    if view.blocked {
        return Err("Session locked or a pointer gesture is active");
    }
    if view.area.iter().any(|a| !a.is_finite()) || view.area[2] <= 0. || view.area[3] <= 0. {
        return Err("Window geometry unavailable");
    }
    if matches!(input, Input::Semantic { .. }) && view.multiple {
        return Err("Accessibility requires one mapped window per process");
    }
    if !view.visible && !matches!(input, Input::Geometry | Input::Semantic { acting: false }) {
        wake(id)?;
    }
    match input {
        Input::Geometry | Input::Semantic { acting: false } => {}
        Input::Semantic { acting: true } => unsafe { wu_begin(t) },
        Input::PressKey { key, modifiers } => {
            keys::Layout::current()?.send(t, &keys::chord(key, modifiers)?)?
        }
        Input::TypeText { codepoints } => {
            let layout = keys::Layout::current()?;
            layout.send(t, &layout.text(&codepoints)?)?;
        }
        Input::Click { geometry, start, button } => {
            pointer(t, view.area, geometry, start, Gesture::Press(button, None))?
        }
        Input::Drag { geometry, start, end, button } => {
            pointer(t, view.area, geometry, start, Gesture::Press(button, Some(end)))?
        }
        Input::Scroll { geometry, start, direction } => {
            pointer(t, view.area, geometry, start, Gesture::Wheel(direction))?
        }
    }
    Ok(view.area)
}

#[unsafe(no_mangle)]
unsafe extern "C" fn wu_run(t: Target, data: *const u8, len: usize, output: *mut u8) -> usize {
    std::panic::catch_unwind(|| {
        let reply = execute(t, unsafe { std::slice::from_raw_parts(data, len) });
        let mut bytes = unsafe { std::slice::from_raw_parts_mut(output, REPLY) };
        serde_json::to_writer(&mut bytes, &reply).map_or(0, |()| REPLY - bytes.len())
    })
    .unwrap_or(0)
}
