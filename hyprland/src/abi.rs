use crate::input::Geometry;
use std::ffi::c_void;

pub type Target = *mut c_void;
pub type Keymap = *mut c_void;
pub type State = *mut c_void;

#[derive(Default)]
#[repr(C)]
pub struct View {
    pub area: Geometry,
    pub focused: bool,
    pub blocked: bool,
    pub multiple: bool,
    pub visible: bool,
}

unsafe extern "C" {
    pub fn wu_bind(t: Target, id: u64, address: usize, pid: i32, view: &mut View) -> bool;
    pub fn wu_frame(id: u64) -> bool;
    pub fn wu_timer(ms: i32) -> bool;
    pub fn wu_begin(t: Target);
    pub fn wu_hit(t: Target, x: f64, y: f64, local: *mut f64) -> bool;
    pub fn wu_pointer(t: Target) -> bool;
    pub fn wu_enter(t: Target, x: f64, y: f64);
    pub fn wu_motion(t: Target, ms: u32, x: f64, y: f64);
    pub fn wu_button(t: Target, ms: u32, code: u32, down: bool);
    pub fn wu_sync(t: Target);
    pub fn wu_leave(t: Target);
    pub fn wu_axis(t: Target, ms: u32, horizontal: bool, value: i32);
    pub fn wu_keymap(group: &mut u32) -> Keymap;
    pub fn wu_keyboard(t: Target) -> bool;
    pub fn wu_focus(t: Target);
    pub fn wu_mods(t: Target, depressed: u32, latched: u32, locked: u32, group: u32);
    pub fn wu_key(t: Target, ms: u32, code: u32, down: bool);
    pub fn wu_blur(t: Target);

    pub fn xkb_state_new(keymap: Keymap) -> State;
    pub fn xkb_state_unref(state: State);
    pub fn xkb_state_update_key(state: State, key: u32, pressed: u32) -> u32;
    pub fn xkb_state_serialize_mods(state: State, components: u32) -> u32;
    pub fn xkb_state_update_mask(state: State, d: u32, l: u32, k: u32, a: u32, b: u32, group: u32) -> u32;
    pub fn xkb_keymap_min_keycode(keymap: Keymap) -> u32;
    pub fn xkb_keymap_max_keycode(keymap: Keymap) -> u32;
    pub fn xkb_state_key_get_utf32(state: State, key: u32) -> u32;
}
