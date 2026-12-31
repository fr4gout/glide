//! Shared Linux renderer. GNOME uses private pipes and X11 presents the same tiles directly.
//! Coordinates are logical stage pixels. Large jumps reset motion instead of allocating a
//! desktop-sized surface, and cropping keeps the cost of moving pixels into Shell down.
use crate::fx::{self, Effects, Scene, Tag, TagInput};
use crate::glide::{Glide, Input, Shake, breath, feel};

mod x11;
use crate::shape::*;
use std::io::{self, BufRead, Write};
use tiny_skia::Pixmap;
pub use x11::run as run_x11;

const HELD: i32 = 1;
const CLICK: i32 = 2;
const STRETCH: i32 = 4;
const TRAIL: i32 = 8;
const RIPPLES: i32 = 16;
const FIND: i32 = 32;
const DOT: i32 = 64;
const BREATHE: i32 = 128;
const CAPS: i32 = 256;
const RESET: i32 = 512;
const MUTED: i32 = 1024;
const COPIED: i32 = 2048;
const TYPING: i32 = 4096;

#[derive(Default)]
pub(crate) struct ShakeToFind {
    horizontal: Shake,
    vertical: Shake,
    last: Option<(f64, f64, f64)>,
}

impl ShakeToFind {
    pub fn size(&mut self, enabled: bool, x: f64, y: f64, now: f64, base: f64) -> f64 {
        if !enabled {
            *self = Self::default();
            return base;
        }
        let (px, py, then) = self.last.replace((x, y, now)).unwrap_or((x, y, now));
        let dt = (now - then).max(0.001);
        let horizontal = self.horizontal.step(x, (x - px).abs() / dt, now);
        let vertical = self.vertical.step(y, (y - py).abs() / dt, now);
        if horizontal || vertical { (base * 3.1).min(4.0) } else { base }
    }
}

struct Renderer {
    artist: Artist,
    motion: Glide,
    tag: Tag,
    shake: ShakeToFind,
    effects: Effects,
    last: f64,
    moved: f64,
    position: (f64, f64),
    focus: bool,
}

impl Renderer {
    fn new(x: f64, y: f64, now: f64) -> Self {
        Self {
            artist: Artist::new(),
            motion: Glide::new(x, y),
            tag: Tag::new(x, y),
            shake: ShakeToFind::default(),
            effects: Effects::default(),
            last: now,
            moved: now,
            position: (x, y),
            focus: false,
        }
    }

    fn frame(&mut self, request: [i32; 15]) -> io::Result<Tile> {
        let [ms, x, y, right, bottom, shape, material, mode, size, strength, flags, wheel, seconds, duration, language] = request;
        let now = ms as f64 / 1000.0;
        let (x, y) = (x as f64, y as f64);
        let has = |mask| flags & mask != 0;
        let material = material.clamp(0, CONTRAST as i32) as usize;
        let shape = shape.clamp(0, SHAPES as i32 - 1) as usize;
        let feel = feel(mode.clamp(0, 2) as usize, material, has(STRETCH), strength.clamp(0, 200) as f64 / 100.0);
        let chosen = size.clamp(50, 300) as f64 / 100.0;
        if has(RESET) || now < self.last || (self.position.0 - x).hypot(self.position.1 - y) > 600.0 {
            *self = Self::new(x, y, now);
            self.motion.size.x = chosen;
        }
        let dt = (now - self.last).clamp(0.001, 0.04);
        self.last = now;
        if (x, y) != self.position || has(CLICK) {
            self.moved = now;
            self.position = (x, y);
        }
        let g = &mut self.motion;
        let size = self.shake.size(has(FIND), x, y, now, chosen);
        let shaking = size > chosen;
        let before = (g.x.x, g.y.x);
        g.step(&Input { x, y, clicked: has(CLICK), held: has(HELD), shape, scale: 1.0, calm: false, size, dark: true }, &feel, dt);
        let c = g.size.x as f32;
        if has(CLICK) && has(RIPPLES) {
            self.effects.click(x, y, now);
        }
        if has(HELD) && has(TRAIL) && (g.x.x - before.0).hypot(g.y.x - before.1) > 0.5 {
            self.effects.drag(g.x.x + 4.0 * c as f64, g.y.x + 6.0 * c as f64, now);
        }
        if wheel != 0 {
            self.effects.scroll(wheel.clamp(-120, 120));
            g.scrolled(&feel);
        }
        let focus = seconds > 0;
        if self.focus && !focus {
            self.effects.burst(self.tag.orb_at(1.0, c), now);
        }
        self.focus = focus;
        self.effects.step(now, dt, (g.x.x + (20.0 * c + 13.0) as f64, g.y.x + (9.0 * c) as f64));
        let mut parts = Vec::new();
        if has(COPIED) {
            parts.push((None, "Copied".into()));
        }
        if has(TYPING) {
            parts.push((None, "Typing".into()));
        }
        if language != 0 {
            let label: String = language.to_le_bytes().into_iter().filter(u8::is_ascii_alphabetic).map(char::from).collect();
            if !label.is_empty() {
                parts.push((None, label));
            }
        }
        if has(CAPS) {
            parts.push((None, "Caps Lock".into()));
        }
        if has(MUTED) {
            parts.push((Some(true), "Muted".into()));
        }
        self.tag.step(
            &TagInput {
                x: g.x.x,
                y: g.y.x,
                vx: g.x.v,
                parts: &parts,
                focus: focus.then(|| (seconds as f32 / duration.max(1) as f32, seconds as u32)),
                side: g.x.x as f32 + self.tag.reach() + 18.0 * c > right as f32,
                up: g.y.x as f32 + 20.0 * c + 50.0 > bottom as f32,
                calm: false,
            },
            dt,
        );

        let (gx, gy) = (g.x.x as f32, g.y.x as f32);
        let radius = (ORIGIN * c).ceil() + 4.0;
        let (mut left, mut top) = ((gx - radius).floor(), (gy - radius).floor());
        let (mut end, mut base) = (gx + radius, gy + radius);
        let distance = (x as f32 - gx).hypot(y as f32 - gy);
        let dot = has(DOT) && fx::dot_strength(distance) > 0.0;
        let point = dot.then(|| fx::Rect { x: x as f32 - 12.0, y: y as f32 - 12.0, w: 24.0, h: 24.0 });
        for r in [self.effects.bounds(1.0), self.tag.bounds(1.0, c), point].into_iter().flatten() {
            left = left.min(r.x.floor());
            top = top.min(r.y.floor());
            end = end.max(r.x + r.w);
            base = base.max(r.y + r.h);
        }
        left = left.max(gx.floor() - 384.0);
        top = top.max(gy.floor() - 384.0);
        let mut tile = Pixmap::new((end - left).ceil().min(768.0) as u32, (base - top).ceil().min(768.0) as u32).unwrap();
        let corner = (left, top);
        let scene = Scene { material, tone: g.tone.x as f32, u: 1.0, c, behind: None, corner };
        self.effects.draw(&mut tile.as_mut(), &scene, now);
        self.tag.draw(&mut tile.as_mut(), &scene);
        let swell = if has(BREATHE) { breath(now - self.moved) as f32 } else { 0.0 };
        let look = Look { material, scale: c * (1.0 + swell), time: now as f32, behind: None, corner };
        self.artist.draw(&mut tile.as_mut(), g, (gx - left, gy - top), &look);
        if dot {
            fx::dot(&mut tile.as_mut(), x as f32 - left, y as f32 - top, 4.0 * c.sqrt());
        }
        let idle = g.at_rest() && self.tag.at_rest(g.x.x, g.y.x) && !self.effects.active() && !shaking;
        crop(&tile, left as i32, top as i32, idle)
    }
}

struct Tile {
    x: i32,
    y: i32,
    w: u16,
    h: u16,
    idle: bool,
    rgba: Vec<u8>,
}

impl Tile {
    fn send(&self, output: &mut impl Write) -> io::Result<()> {
        for n in [self.x, self.y, self.w as i32, self.h as i32, self.idle as i32] {
            output.write_all(&n.to_le_bytes())?;
        }
        output.write_all(&self.rgba)?;
        output.flush()
    }
}

fn crop(tile: &Pixmap, x: i32, y: i32, idle: bool) -> io::Result<Tile> {
    let stride = tile.width() as usize;
    let (mut l, mut t, mut r, mut b) = (stride, tile.height() as usize, 0, 0);
    for (i, row) in tile.pixels().chunks_exact(stride).enumerate() {
        if let Some(start) = row.iter().position(|p| p.alpha() != 0) {
            l = l.min(start);
            t = t.min(i);
            r = r.max(row.iter().rposition(|p| p.alpha() != 0).unwrap() + 1);
            b = i + 1;
        }
    }
    if r == 0 {
        return Err(io::Error::other("Empty cursor"));
    }
    let mut rgba = Vec::with_capacity(4 * (r - l) * (b - t));
    for i in t..b {
        rgba.extend_from_slice(&tile.data()[4 * (i * stride + l)..4 * (i * stride + r)]);
    }
    Ok(Tile { x: x.saturating_add(l as i32), y: y.saturating_add(t as i32), w: (r - l) as u16, h: (b - t) as u16, idle, rgba })
}

pub fn run() -> io::Result<()> {
    let mut renderer = Renderer::new(0.0, 0.0, 0.0);
    let mut out = io::BufWriter::new(io::stdout().lock());
    for line in io::stdin().lock().lines() {
        let input = line?;
        let fields = input.split_whitespace().map(str::parse::<i32>).collect::<Result<Vec<_>, _>>();
        let Some(request) = fields.ok().and_then(|v| v.try_into().ok()) else {
            return Err(io::Error::other("Invalid Glide frame request"));
        };
        renderer.frame(request)?.send(&mut out)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shake_grows_on_either_axis_and_resets_when_disabled() {
        for vertical in [false, true] {
            let mut shake = ShakeToFind::default();
            let mut peak = 0.0_f64;
            for i in 0..30 {
                let v = if (i / 3) % 2 == 0 { 250.0 } else { 100.0 };
                let (x, y) = if vertical { (50.0, v) } else { (v, 50.0) };
                peak = peak.max(shake.size(true, x, y, i as f64 * 0.016, 1.25));
            }
            assert!(peak > 3.0);
            assert_eq!(shake.size(false, 0.0, 0.0, 0.49, 1.25), 1.25);
            assert_eq!(shake.size(true, 0.0, 0.0, 0.50, 1.25), 1.25);
        }
    }

    fn event_frame(renderer: &mut Renderer, ms: i32, x: i32, flags: i32, wheel: i32) -> Tile {
        renderer.frame([ms, x, 200, 1024, 768, ARROW as i32, CONTRAST as i32, 1, 125, 100, flags, wheel, 0, 0, 0]).unwrap()
    }

    #[test]
    fn click_effect_respects_toggle_and_expires() {
        let mut enabled = Renderer::new(200.0, 200.0, 0.0);
        let mut disabled = Renderer::new(200.0, 200.0, 0.0);
        event_frame(&mut enabled, 0, 200, RESET, 0);
        event_frame(&mut disabled, 0, 200, RESET, 0);
        event_frame(&mut enabled, 16, 200, CLICK | RIPPLES, 0);
        event_frame(&mut disabled, 16, 200, CLICK, 0);
        assert!(enabled.effects.active());
        assert!(!disabled.effects.active());
        let visible = event_frame(&mut enabled, 96, 200, RIPPLES, 0);
        let plain = event_frame(&mut disabled, 96, 200, 0, 0);
        assert_ne!((visible.w, visible.h, visible.rgba), (plain.w, plain.h, plain.rgba));
        for i in 7..55 {
            event_frame(&mut enabled, i * 16, 200, RIPPLES, 0);
        }
        assert!(!enabled.effects.active());
    }

    #[test]
    fn scroll_and_drag_effects_follow_events_and_reset_cleanly() {
        for wheel in [-120, 120] {
            let mut renderer = Renderer::new(200.0, 200.0, 0.0);
            event_frame(&mut renderer, 0, 200, RESET, 0);
            event_frame(&mut renderer, 16, 200, 0, wheel);
            assert!(renderer.effects.active());
            assert!(renderer.effects.bounds(1.0).is_some());
            for i in 2..125 {
                event_frame(&mut renderer, i * 16, 200, 0, 0);
            }
            assert!(!renderer.effects.active());
        }
        let mut renderer = Renderer::new(200.0, 200.0, 0.0);
        event_frame(&mut renderer, 0, 200, RESET, 0);
        for i in 1..20 {
            event_frame(&mut renderer, i * 16, 200 + 8 * i, HELD | TRAIL, 0);
        }
        assert!(renderer.effects.active());
        event_frame(&mut renderer, 320, 360, RESET, 0);
        assert!(!renderer.effects.active());
    }

    #[test]
    fn desktop_tiles_preserve_stage_coordinates_and_alpha() {
        let mut renderer = Renderer::new(0.0, 0.0, 0.0);
        for i in 0..40 {
            let mut bytes = vec![];
            let flags = if i == 0 { RESET } else { 511 | MUTED | COPIED | TYPING };
            renderer
                .frame([i * 16, -200 + i, 80, 0, 160, i % 19, i % 5, i % 3, 150, 100, flags, 120, 90, 1500, 0])
                .unwrap()
                .send(&mut bytes)
                .unwrap();
            let header: Vec<i32> = bytes[..20].chunks_exact(4).map(|n| i32::from_le_bytes(n.try_into().unwrap())).collect();
            assert!(header[0] < 0 && header[1] < 100);
            assert_eq!(bytes.len(), 20 + (4 * header[2] * header[3]) as usize);
            assert!(bytes[20..].chunks_exact(4).any(|p| p[3] > 128));
        }
    }
}
