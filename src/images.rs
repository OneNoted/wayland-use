use anyhow::{Result, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use serde_json::{Value, json};
use std::{fs::DirBuilder, io::Write, os::unix::fs::DirBuilderExt, path::PathBuf};
use wayland_use::{capture::Frame, private_file, session};

const LIMIT: usize = 4 << 20;
pub type Rect = [usize; 4];

pub fn crop(frame: &Frame, rect: Option<Rect>) -> Result<Rect> {
    let [x, y, w, h] = rect.unwrap_or([0, 0, frame.width, frame.height]);
    ensure!(
        w > 0
            && h > 0
            && w <= frame.width
            && h <= frame.height
            && x <= frame.width - w
            && y <= frame.height - h,
        "Crop is outside the frame"
    );
    Ok([x, y, w, h])
}

pub fn copy_pixels(frame: &Frame, [x, y, w, h]: Rect, out: &mut [u8]) {
    for (j, row) in (y..y + h).zip(out.chunks_exact_mut(4 * w)) {
        let start = 4 * (j * frame.width + x);
        let pixels = frame.bytes[start..start + 4 * w].as_chunks::<4>().0;
        for (&src, dst) in pixels.iter().zip(row.as_chunks_mut::<4>().0) {
            *dst = (u32::from_ne_bytes(src) & 0x00ff_ffff).to_ne_bytes();
        }
    }
}

#[derive(Default)]
pub struct Sink {
    pub images: Vec<Value>,
    bytes: usize,
    parent: Option<PathBuf>,
    folder: Option<PathBuf>,
    inline: bool,
}

impl Sink {
    pub fn local(parent: Option<PathBuf>) -> Self {
        Self { parent, ..Self::default() }
    }
    pub fn mcp() -> Self {
        Self { inline: true, ..Self::default() }
    }

    pub fn show(&mut self, frame: &Frame, rect: Option<Rect>, max: usize) -> Result<Value> {
        ensure!(self.images.len() < 8, "Program image limit reached");
        ensure!((1..=4096).contains(&max), "Expected a maximum width of 1 to 4096");
        let rect @ [x, y, w, h] = crop(frame, rect)?;
        let width = w.min(max);
        let height = ((h * width + w / 2) / w).max(1);
        ensure!(width * height <= LIMIT, "Use a smaller crop or width");
        let mut png = Vec::new();
        let mut encoder = png::Encoder::new(&mut png, width as u32, height as u32);
        encoder.set_color(png::ColorType::Rgb);
        encoder.set_compression(png::Compression::Fast);
        let mut writer = encoder.write_header()?;
        let mut stream = writer.stream_writer_with_size(32 << 10)?;
        let mut row = Vec::with_capacity(width * 3);
        for j in 0..height {
            row.clear();
            let sy = y + j * h / height;
            for i in 0..width {
                let sx = if w == width { x + i } else { x + i * w / width };
                let color = frame.pixel(sx, sy);
                row.extend_from_slice(&color.to_be_bytes()[1..]);
            }
            stream.write_all(&row)?;
        }
        stream.finish()?;
        writer.finish()?;
        ensure!(
            self.bytes + png.len() <= LIMIT,
            "Program exceeds 4 MiB of PNGs. Use a smaller crop or width."
        );
        let index = self.images.len();
        let info = json!({"image":index,"rect":rect,"width":width,"height":height});
        let mut output = info.clone();
        if self.inline {
            output["data"] = STANDARD.encode(&png).into();
        } else {
            if self.folder.is_none() {
                let parent = self.parent.as_ref().map_or_else(session, |p| Ok(p.clone()))?;
                let nonce = getrandom::u64().map_err(|_| anyhow::anyhow!("System randomness unavailable"))?;
                let dir = parent.join(format!("frames-{nonce:016x}"));
                DirBuilder::new().mode(0o700).create(&dir)?;
                self.folder = Some(dir);
            }
            let path = self.folder.as_ref().unwrap().join(format!("{index}.png"));
            private_file(&path)?.write_all(&png)?;
            output["path"] = json!(path);
        }
        self.bytes += png.len();
        self.images.push(output);
        Ok(info)
    }
}
