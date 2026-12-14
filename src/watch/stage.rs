use anyhow::Result;
use cairo::{Context, Filter, FontSlant, FontWeight, Format, ImageSurface, LineCap, LineJoin, Operator};
use std::{
    collections::VecDeque,
    f64::consts::{PI, TAU},
    time::Duration,
};
use wayland_use::{
    Event, Window,
    capture::{self, Frame},
    input::Point,
};

const INK: u32 = 0x121623;
const PAPER: u32 = 0xf6f7fc;
const STEEL: u32 = 0xabb7cf;
pub const COLORS: [u32; wayland_use::MAX_AGENTS] =
    [0x71dcff, 0xffb47b, 0xd7acff, 0x79ecc7, 0xff94bd, 0xf6de80, 0x9eaaff, 0xff877f, 0xbdea85, 0x82e8dc];
const TRAVEL: f64 = 0.175;
const FADE: f64 = 2.5;
type Rect = [f64; 4];

pub struct Track {
    pub window: Window,
    frame: Option<ImageSurface>,
    event: Option<Event>,
    ticks: VecDeque<f64>,
    last: f64,
    moved: f64,
    sampled: f64,
    from: Point,
    to: Point,
}

impl Track {
    pub fn new(window: Window) -> Self {
        Self {
            window,
            frame: None,
            event: None,
            ticks: VecDeque::new(),
            last: -10.,
            moved: -10.,
            sampled: -10.,
            from: [0.5; 2],
            to: [0.5; 2],
        }
    }

    pub fn receive(&mut self, mut event: Event, now: f64) {
        if event.id != self.window.id
            || event.name.len() > 24
            || !event.name.bytes().all(|c| (32..127).contains(&c))
        {
            return;
        }
        if let Some(start) = event.start {
            let end = event.end.unwrap_or(start);
            self.from = if event.op == "drag" || now - self.last > 2.4 || self.moved < 0. {
                start.map(unit)
            } else {
                self.cursor(now)
            };
            self.to = end.map(unit);
            self.moved = now;
        }
        if event.n <= self.event.as_ref().map_or(0, |e| e.n) {
            self.ticks.clear();
        }
        event.start = event.start.or_else(|| self.event.as_ref().and_then(|e| e.start));
        self.event = Some(event);
        self.last = now;
        self.ticks.push_back(now);
        while self.ticks.len() > 96 || self.ticks.front().is_some_and(|t| *t < now - 3.) {
            self.ticks.pop_front();
        }
    }

    fn cursor(&self, now: f64) -> Point {
        let t = 1. - (1. - unit((now - self.moved) / TRAVEL)).powi(3);
        let [dx, dy] = [self.to[0] - self.from[0], self.to[1] - self.from[1]];
        [self.from[0] + t * dx, unit(self.from[1] + t * dy - dx.abs() * 0.09 * (t * PI).sin())]
    }

    fn needs_sample(&mut self, now: f64, movie: bool) -> bool {
        if movie {
            return true;
        }
        if now - self.last >= FADE {
            self.frame = None;
            return false;
        }
        now - self.sampled >= 0.095 && self.sampled <= self.last + 0.23
    }

    fn pointer(&self, c: &Context, now: f64, rect: Rect, size: f64, tint: u32) -> Result<()> {
        let Some(event) = self.event.as_ref().filter(|e| e.start.is_some() && now - self.last < 2.4) else {
            return Ok(());
        };
        let [x, y, w, h] = rect;
        let at = |time| {
            let [u, v] = self.cursor(time);
            [x + w * u, y + h * v]
        };
        let [cx, cy] = at(now);
        let age = now - self.moved;
        let t = unit(age / TRAVEL);
        let hit = unit((age - TRAVEL * 0.70) / 0.42);
        if t < 1. {
            c.set_line_cap(LineCap::Round);
            for i in (1..=9).rev().map(f64::from) {
                let [ax, ay] = at(now - 0.009 * i);
                let [bx, by] = at(now - 0.009 * (i - 1.));
                c.move_to(ax, ay);
                c.line_to(bx, by);
                color(c, tint, (10. - i) * 0.075);
                c.set_line_width(size * (11. - i) * 0.78);
                c.stroke()?;
            }
        }
        if hit > 0. && hit < 1. {
            c.arc(cx, cy, size * (8. + 33. * hit.sqrt()), 0., TAU);
            color(c, tint, (1. - hit) * 0.19);
            c.fill_preserve()?;
            stroke(c, tint, size * 3. * (1. - hit), 1. - hit)?;
        }
        let lean = (self.to[0] - self.from[0]) * (t * PI).sin();
        arrow(c, cx, cy, size * (1. - 0.2 * (PI * unit(hit * 2.8)).sin()), lean * 0.5, tint)?;
        font(c, (15. * size).max(11.), true, false);
        let label = fit(c, &event.name, w - 24. * size)?;
        let lw = c.text_extents(&label)?.x_advance() + 18. * size;
        let lh = 26. * size;
        let mut lx = cx + size * 14.;
        let mut ly = cy + size * 19.;
        if lx + lw > x + w - 3. {
            lx = cx - lw - 5. * size;
        }
        if ly + lh > y + h - 2. {
            ly = cy - lh - 5. * size;
        }
        lx = lx.max(x + 2.);
        ly = ly.max(y + 2.);
        rounded(c, [lx, ly + 2., lw, lh], size * 9.);
        fill(c, INK, 0.32)?;
        rounded(c, [lx, ly, lw, lh], size * 9.);
        color(c, INK, 1.);
        c.set_line_width(2.7 * size);
        c.stroke_preserve()?;
        fill(c, tint, 1.)?;
        text(c, lx + size * 9., ly + lh * 0.7, &label, INK)
    }

    fn viewport(&self, c: &Context, now: f64, rect: Rect, tint: u32, movie: bool) -> Result<()> {
        let [x, y, w, h] = rect;
        let footer = if movie { 48. } else { 30. };
        let space = h - footer;
        rounded(c, [x, y + 3., w, h], 14.);
        fill(c, 0x060b17, 0.35)?;
        rounded(c, rect, 14.);
        fill(c, 0x202838, 1.)?;
        c.save()?;
        rounded(c, rect, 14.);
        c.clip();
        c.rectangle(x, y, w, space);
        fill(c, 0x0d111d, 1.)?;
        if let Some(image) = &self.frame {
            let (iw, ih) = (image.width() as f64, image.height() as f64);
            let scale = if (w - iw).abs() <= 0.5 || (space - ih).abs() <= 0.5 {
                1.
            } else {
                (w / iw).min(space / ih)
            };
            let (dw, dh) = (iw * scale, ih * scale);
            let dx = (x + (w - dw) / 2.).round();
            let dy = (y + (space - dh) / 2.).round();
            c.save()?;
            c.translate(dx, dy);
            c.scale(scale, scale);
            paint(c, image)?;
            c.restore()?;
            let size = if !movie {
                0.73
            } else if w > 700. {
                1.17
            } else {
                1.
            };
            self.pointer(c, now, [dx, dy, dw, dh], size, tint)?;
        } else {
            font(c, if movie { 18. } else { 13. }, false, false);
            text(c, x + 20., y + space / 2., "Preview paused", STEEL)?;
        }
        c.restore()?;
        rounded(c, [x + 0.5, y + 0.5, w - 1., h - 1.], 14.);
        stroke(c, PAPER, 1., 0.13)?;

        let (pad, dot, size) = if movie { (18., 4., 17.) } else { (11., 3., 12.) };
        let base = y + space + footer / 2.;
        let baseline = base + size * 0.36;
        c.arc(x + pad + dot, base, dot, 0., TAU);
        fill(c, tint, if now - self.last > 2. { 0.5 } else { 1. })?;
        let Some(event) = &self.event else {
            font(c, size, false, false);
            return text(c, x + pad + dot * 4., baseline, "Waiting for input", STEEL);
        };
        let (name, op, n) = (event.name.as_str(), event.op.as_str(), event.n);
        let word = match op {
            "click" | "activate" => "Click",
            "drag" => "Drag",
            "type" | "fill" => "Edit",
            "press" => "Key",
            "scroll" => "Scroll",
            _ => "Ready",
        };
        let counter = n.to_string();
        font(c, size, true, true);
        let right = x + w - pad - c.text_extents(&counter)?.x_advance();
        text(c, right, baseline, &counter, tint)?;
        font(c, size, false, false);
        let end = right - pad * 0.7 - c.text_extents(word)?.x_advance();
        text(c, end, baseline, word, STEEL)?;
        font(c, size, true, false);
        let left = x + pad + dot * 4.;
        let label = fit(c, name, end - left - pad)?;
        text(c, left, baseline, &label, PAPER)?;
        let start = left + c.text_extents(&label)?.x_advance() + pad;
        let end = end - pad;
        if end > start {
            c.rectangle(start, base, end - start, 1.);
            fill(c, STEEL, 0.2)?;
            let mut last = f64::INFINITY;
            for tick in self.ticks.iter().rev() {
                let t = 1. - (now - tick) / 3.;
                if !(0.0..=1.0).contains(&t) {
                    continue;
                }
                let at = start + t * (end - start);
                if last - at < 1.5 {
                    continue;
                }
                last = at;
                let bar = if movie { 8. } else { 5. } * (0.6 + 0.4 * t);
                rounded(c, [at, base - bar, if movie { 3. } else { 2. }, 2. * bar], 1.);
                fill(c, tint, 0.25 + t * 0.75)?;
            }
        }
        Ok(())
    }
}

fn thumbnail(f: Frame, width: f64, height: f64, old: Option<ImageSurface>) -> Result<ImageSurface> {
    let (w, h) = (f.width as i32, f.height as i32);
    let image = ImageSurface::create_for_data(f.bytes.make_mut()?, Format::Rgb24, w, h, w * 4)?;
    if w as f64 <= width && h as f64 <= height {
        return Ok(image);
    }
    let (w, h) = (w as f64, h as f64);
    let scale = (width / w).min(height / h);
    let tw = (w * scale).round().max(1.);
    let th = (h * scale).round().max(1.);
    let thumb = match old {
        Some(s) if (s.width(), s.height()) == (tw as i32, th as i32) => s,
        _ => ImageSurface::create(Format::Rgb24, tw as i32, th as i32)?,
    };
    let c = Context::new(&thumb)?;
    c.scale(tw / w, th / h);
    paint(&c, &image)?;
    Ok(thumb)
}

fn unit(t: f64) -> f64 {
    t.clamp(0., 1.)
}

fn color(c: &Context, rgb: u32, alpha: f64) {
    let [_, r, g, b] = rgb.to_be_bytes();
    c.set_source_rgba(r as f64 / 255., g as f64 / 255., b as f64 / 255., unit(alpha));
}

fn fill(c: &Context, rgb: u32, alpha: f64) -> Result<()> {
    color(c, rgb, alpha);
    Ok(c.fill()?)
}
fn stroke(c: &Context, rgb: u32, width: f64, alpha: f64) -> Result<()> {
    color(c, rgb, alpha);
    c.set_line_width(width);
    Ok(c.stroke()?)
}

fn rounded(c: &Context, [x, y, w, h]: Rect, r: f64) {
    let r = r.min(w / 2.).min(h / 2.);
    c.new_sub_path();
    c.arc(x + w - r, y + r, r, -PI / 2., 0.);
    c.arc(x + w - r, y + h - r, r, 0., PI / 2.);
    c.arc(x + r, y + h - r, r, PI / 2., PI);
    c.arc(x + r, y + r, r, PI, 1.5 * PI);
    c.close_path();
}

fn font(c: &Context, size: f64, bold: bool, mono: bool) {
    let family = if mono { "Adwaita Mono" } else { "Adwaita Sans" };
    let weight = if bold { FontWeight::Bold } else { FontWeight::Normal };
    c.select_font_face(family, FontSlant::Normal, weight);
    c.set_font_size(size);
}

fn fit(c: &Context, value: &str, width: f64) -> Result<String> {
    let mut label = value.to_string();
    if c.text_extents(value)?.x_advance() > width {
        while label.pop().is_some() {
            if c.text_extents(&label)?.x_advance() + c.text_extents("…")?.x_advance() <= width {
                break;
            }
        }
        label.push('…');
    }
    Ok(label)
}

fn text(c: &Context, x: f64, y: f64, label: &str, tint: u32) -> Result<()> {
    color(c, tint, 1.);
    c.move_to(x, y);
    Ok(c.show_text(label)?)
}

fn paint(c: &Context, image: &ImageSurface) -> Result<()> {
    c.set_source_surface(image, 0., 0.)?;
    c.source().set_filter(Filter::Bilinear);
    Ok(c.paint()?)
}

fn arrow(c: &Context, x: f64, y: f64, size: f64, angle: f64, tint: u32) -> Result<()> {
    c.save()?;
    c.translate(x, y);
    c.scale(size, size);
    c.rotate(angle);
    c.move_to(0., 0.);
    c.curve_to(-0.7, -1.6, 0.5, -2.6, 2., -1.7);
    c.line_to(21., 10.3);
    c.curve_to(22.8, 11.6, 22.2, 13.2, 20.4, 13.4);
    c.line_to(12.4, 14.6);
    c.line_to(8.6, 22.5);
    c.curve_to(7.8, 24.2, 6.1, 23.8, 5.6, 22.2);
    c.close_path();
    c.set_line_join(LineJoin::Round);
    for (width, alpha) in [(6., 0.28), (3.2, 1.)] {
        color(c, INK, alpha);
        c.set_line_width(width);
        c.stroke_preserve()?;
    }
    fill(c, tint, 1.)?;
    Ok(c.restore()?)
}

pub struct Stage(pub Vec<Track>);

impl Stage {
    pub fn movie_size(&self) -> (i32, i32) {
        match self.0.len() {
            2 => (1280, 528),
            7.. => (1920, 1080),
            _ => (1280, 720),
        }
    }

    fn grid(&self) -> (usize, i32, i32) {
        match self.0.len() {
            1..=3 => (1, 320, 206),
            4..=6 => (2, 320, 206),
            _ => (2, 246, 138),
        }
    }

    pub fn size(&self) -> (i32, i32) {
        let (cols, w, h) = self.grid();
        (cols as i32 * w, self.0.len().div_ceil(cols) as i32 * h)
    }

    fn tile(&self, i: usize, movie: bool) -> Rect {
        if !movie {
            let (cols, w, h) = self.grid();
            return [
                4. + (i % cols) as f64 * w as f64,
                4. + (i / cols) as f64 * h as f64,
                (w - 8) as f64,
                (h - 8) as f64,
            ];
        }
        let count = self.0.len();
        let (width, height) = self.movie_size();
        let columns = match count {
            1 => 1,
            2..=4 => 2,
            5..=9 => 3,
            _ => 4,
        };
        let rows = count.div_ceil(columns);
        let (row, col, across) = match (count, i) {
            (10, 0..=2) => (0, i, 3),
            (10, 3..=6) => (1, i - 3, 4),
            (10, _) => (2, i - 7, 3),
            _ => (i / columns, i % columns, columns.min(count - i / columns * columns)),
        };
        let row_height = (height as f64 - 133.) / rows as f64;
        let space = (width as f64 - 60.) / across as f64 - 20.;
        let h = (row_height - 18.).min(space * 0.548 + 48.);
        let w = space.min((h - 48.) * 1.85);
        let x = (width as f64 - across as f64 * (w + 20.)) / 2. + 10. + col as f64 * (w + 20.);
        let y = 101. + row as f64 * row_height + (row_height - h) / 2.;
        [x, y, w, h]
    }

    pub fn sample(&mut self, now: f64, movie: bool) {
        let indices: Vec<_> = self
            .0
            .iter_mut()
            .enumerate()
            .filter_map(|(i, t)| t.needs_sample(now, movie).then_some(i))
            .collect();
        if indices.is_empty() {
            return;
        }
        let targets: Vec<_> = indices.iter().map(|&i| &self.0[i].window).collect();
        let mut frames = capture::batch(&targets, Duration::from_millis(250)).unwrap_or_default().into_iter();
        for i in indices {
            let [_, _, width, h] = self.tile(i, movie);
            let height = h - if movie { 48. } else { 30. };
            let t = &mut self.0[i];
            t.sampled = now;
            let old = t.frame.take();
            t.frame = frames
                .next()
                .and_then(Result::ok)
                .and_then(|frame| thumbnail(frame, width, height, old).ok());
        }
    }

    pub fn active(&self, now: f64) -> bool {
        self.0.iter().any(|t| now - t.last < FADE)
    }

    pub fn interval(&self, now: f64) -> f64 {
        let moving = self.0.iter().any(|track| {
            let age = now - track.last;
            age < 0.56 || (2.15..FADE).contains(&age)
        });
        if moving { 1. / 30. } else { 0.125 }
    }

    pub fn render(&self, surface: &ImageSurface, now: f64, movie: bool) -> Result<()> {
        let c = &Context::new(surface)?;
        c.set_operator(Operator::Source);
        color(c, INK, if movie { 1. } else { 0. });
        c.paint()?;
        c.set_operator(Operator::Over);
        if movie {
            arrow(c, 44., 49., 1.14, -0.13, COLORS[0])?;
            arrow(c, 68., 51., 0.92, 0.4, COLORS[1])?;
            font(c, 32., true, false);
            text(c, 100., 72., "Wayland Use", PAPER)?;
            let offset = 100. + c.text_extents("Wayland Use")?.x_advance();
            font(c, 21., false, false);
            let count = self.0.len();
            let label = if count == 1 { "1 window".into() } else { format!("{count} windows") };
            text(c, offset + 25., 70., &label, STEEL)?;
            let seconds = now as u32;
            let timer = format!("{:02}:{:02}.{}", seconds / 60, seconds % 60, (now * 10.) as u32 % 10);
            let clock = surface.width() as f64 - 155.;
            c.arc(clock, 61., 5., 0., TAU);
            fill(c, 0xff756b, 1.)?;
            font(c, 21., false, true);
            text(c, clock + 18., 68., &timer, PAPER)?;
        }
        for (i, t) in self.0.iter().enumerate() {
            let age = now - t.last;
            if !movie && age >= FADE {
                continue;
            }
            let [x, y, w, h] = self.tile(i, movie);
            t.viewport(c, now, [x, y, w, h], COLORS[i], movie)?;
            if !movie && age > 2.2 {
                c.save()?;
                c.rectangle(x - 1., y - 1., w + 2., h + 5.);
                c.clip();
                c.set_operator(Operator::DestIn);
                color(c, INK, (FADE - age) / 0.3);
                c.paint()?;
                c.restore()?;
            }
        }
        surface.flush();
        Ok(())
    }
}
