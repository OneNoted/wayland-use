use crate::{Reply, abi::*, now};
use std::collections::HashMap;

const SHIFT: u32 = 42;

pub struct Layout {
    map: Keymap,
    state: State,
    group: u32,
}

impl Drop for Layout {
    fn drop(&mut self) {
        unsafe { xkb_state_unref(self.state) }
    }
}

impl Layout {
    pub fn current() -> Result<Self, &'static str> {
        let mut group = 0;
        let map = unsafe { wu_keymap(&mut group) };
        if map.is_null() || group == u32::MAX {
            return Err("The active keyboard layout is unavailable");
        }
        let state = unsafe { xkb_state_new(map) };
        if state.is_null() {
            return Err("Cannot allocate keyboard state");
        }
        unsafe { xkb_state_update_mask(state, 0, 0, 0, 0, 0, group) };
        Ok(Self { map, state, group })
    }

    pub fn text(&self, points: &[u32]) -> Result<Vec<(u32, bool)>, &'static str> {
        if !(1..=256).contains(&points.len())
            || points.iter().any(|&p| char::from_u32(p).is_none_or(char::is_control))
        {
            return Err("Type 1 to 256 printable characters");
        }
        let mut lookup: HashMap<u32, Option<(u32, bool)>> = points.iter().map(|&c| (c, None)).collect();
        let mut remaining = lookup.len();
        unsafe {
            let first = xkb_keymap_min_keycode(self.map).max(9);
            let last = xkb_keymap_max_keycode(self.map).min(0x2ff + 8);
            for shift in [false, true] {
                if shift {
                    xkb_state_update_key(self.state, SHIFT + 8, 1);
                }
                for code in first..=last {
                    let c = xkb_state_key_get_utf32(self.state, code);
                    if let Some(slot @ None) = lookup.get_mut(&c) {
                        *slot = Some((code - 8, shift));
                        remaining -= 1;
                        if remaining == 0 {
                            break;
                        }
                    }
                }
                if shift {
                    xkb_state_update_key(self.state, SHIFT + 8, 0);
                }
                if remaining == 0 {
                    break;
                }
            }
        }
        let mut stream = Vec::with_capacity(points.len() * 2);
        for c in points {
            let (key, shift) = lookup[c].ok_or("The keyboard layout cannot type all of this text")?;
            if shift {
                stream.push((SHIFT, true));
            }
            stream.extend([(key, true), (key, false)]);
            if shift {
                stream.push((SHIFT, false));
            }
        }
        Ok(stream)
    }

    pub fn send(&self, target: Target, keys: &[(u32, bool)]) -> Reply {
        unsafe {
            if !wu_keyboard(target) {
                return Err("The client has no keyboard");
            }
            wu_begin(target);
            loop {
                wu_focus(target);
                wu_mods(target, 0, 0, 0, self.group);
                for &(code, down) in keys {
                    xkb_state_update_key(self.state, code + 8, down.into());
                    wu_key(target, now(), code, down);
                    let mods = |mask| xkb_state_serialize_mods(self.state, mask);
                    wu_mods(target, mods(1), mods(2), mods(4), self.group);
                }
                wu_blur(target);
                if !wu_keyboard(target) {
                    break;
                }
                xkb_state_update_mask(self.state, 0, 0, 0, 0, 0, self.group);
            }
        }
        Ok(())
    }
}

pub fn chord(key: u32, mut modifiers: Vec<u32>) -> Result<Vec<(u32, bool)>, &'static str> {
    if !(1..=0x2ff).contains(&key)
        || modifiers.len() > 4
        || modifiers.iter().any(|k| !matches!(k, 29 | 42 | 56 | 125))
    {
        return Err("Invalid key or modifier");
    }
    modifiers.sort_unstable();
    modifiers.dedup();
    modifiers.retain(|&m| m != key);
    modifiers.push(key);
    Ok(modifiers.iter().map(|&k| (k, true)).chain(modifiers.iter().rev().map(|&k| (k, false))).collect())
}
