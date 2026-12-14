use serde::{Deserialize, Serialize};

pub type Point = [f64; 2];
pub type Geometry = [f64; 4];

pub const SOCKET: &str = ".wayland-use-v1.sock";
pub const REQUEST: usize = 4096;
pub const REPLY: usize = 512;

#[derive(Serialize, Deserialize)]
pub struct Request {
    pub id: u64,
    pub address: usize,
    pub pid: i32,
    pub input: Input,
}

#[derive(Serialize, Deserialize)]
pub enum Input {
    Geometry,
    Semantic {
        #[serde(default)]
        acting: bool,
    },
    Click {
        geometry: Geometry,
        start: Point,
        button: Button,
    },
    Drag {
        geometry: Geometry,
        start: Point,
        end: Point,
        button: Button,
    },
    Scroll {
        geometry: Geometry,
        start: Point,
        direction: Direction,
    },
    PressKey {
        key: u32,
        modifiers: Vec<u32>,
    },
    TypeText {
        codepoints: Vec<u32>,
    },
}

#[derive(Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Button {
    Left,
    Right,
    Middle,
}

#[derive(Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Direction {
    Up,
    Down,
    Left,
    Right,
}
