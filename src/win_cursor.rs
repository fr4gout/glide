//! Captures Windows' real system cursors (multi-resolution `.cur`, animated `.ani`, monochrome XOR
//! cursors like I-beam/crosshair, browser cursors, and accessibility themes) and automatically
//! traces each cursor's exact 90-point outer silhouette so shape changes morph smoothly through
//! `DROP` while steady frames stay 100% pixel-faithful to Windows' original cursors.

use crate::glide::Glide;
use crate::shape::{
    ARROW, CROSS, DROP, HAND, HELP, HOLD, LOADER, MOVE, NO, Outline, RESIZE_NESW, RESIZE_NS, RESIZE_NWSE, RESIZE_WE, SHAPES, TEXT, TICK,
    UP, mix, rgba, solid,
};
use std::ptr::null_mut;
use tiny_skia::*;
use windows_sys::Win32::Graphics::Gdi::*;
use windows_sys::Win32::System::Registry::*;
use windows_sys::Win32::UI::WindowsAndMessaging::*;
use windows_sys::core::w;

/// Extra pixels around each cropped cursor for its blurred drop shadow.
const SHADOW_PAD: u32 = 4;

/// Standard Windows system cursors that Glide replaces, paired with their registry value names.
const SYSTEM: [(*const u16, usize, &str); 13] = [
    (IDC_ARROW, ARROW, "Arrow"),
    (IDC_HAND, HAND, "Hand"),
    (IDC_IBEAM, TEXT, "IBeam"),
    (IDC_WAIT, LOADER, "Wait"),
    (IDC_SIZEWE, RESIZE_WE, "SizeWE"),
    (IDC_SIZENS, RESIZE_NS, "SizeNS"),
    (IDC_SIZENWSE, RESIZE_NWSE, "SizeNWSE"),
    (IDC_SIZENESW, RESIZE_NESW, "SizeNESW"),
    (IDC_SIZEALL, MOVE, "SizeAll"),
    (IDC_NO, NO, "No"),
    (IDC_CROSS, CROSS, "Crosshair"),
    (IDC_HELP, HELP, "Help"),
    (IDC_UPARROW, UP, "UpArrow"),
];

#[derive(Clone)]
pub struct Frame {
    /// Premultiplied RGBA for light backgrounds (XOR-inverted pixels appear black).
    pub light: Pixmap,
    /// Present only when the cursor contains XOR-inverted pixels (rendered white for dark backgrounds).
    pub dark: Option<Pixmap>,
    /// Pre-blurred black drop shadow, padded by `SHADOW_PAD` pixels on every side of `light`.
    pub shadow: Pixmap,
}

#[derive(Clone)]
pub struct Mip {
    pub frames: Vec<Frame>,
    /// Hotspot in `light` pixmap pixels.
    pub hot: (f32, f32),
    /// Captured pixels per design pixel (1.0 for 32px, 2.0 for 64px, 4.0 for 128px).
    pub px_per_design: f32,
    /// Nominal uncropped cursor size in pixels (32, 48, 64, 96, 128).
    pub size_px: u32,
}

#[derive(Clone)]
pub struct CapturedCursor {
    mips: Vec<Mip>,
    /// Exact 90-point clockwise outer silhouette traced from the highest-res mip, in design pixels
    /// relative to the hotspot.
    outline: Outline,
    /// Sampled interior fill and border colours of the real cursor, used during DROP morphing.
    fill: Color,
    border: Color,
    /// True if the cursor uses XOR-inverted pixels (adapts light/dark to background).
    inverted: bool,
}

impl CapturedCursor {
    fn from_mips(mut mips: Vec<Mip>) -> Option<Self> {
        if mips.is_empty() {
            return None;
        }
        mips.sort_by_key(|m| m.size_px);
        let best = mips.last().unwrap();
        let frame = &best.frames[0];
        let outline = trace_outline(best)?;
        let (fill, border) = sample_colors(&frame.light, best.px_per_design);
        let inverted = frame.dark.is_some();
        Some(CapturedCursor { mips, outline, fill, border, inverted })
    }

    #[cfg(test)]
    pub fn from_pixmap(pic: Pixmap, hot: (f32, f32), px_per_design: f32) -> Self {
        let shadow = make_shadow(&pic, px_per_design);
        let size_px = (32.0 * px_per_design).round().max(1.0) as u32;
        let mip = Mip { frames: vec![Frame { light: pic, dark: None, shadow }], hot, px_per_design, size_px };
        Self::from_mips(vec![mip]).expect("test pixmap should produce a valid outline")
    }

    /// Picks the crispest captured resolution for `scale` (pixels per design pixel) without mip popping.
    pub fn pick(&self, scale: f32) -> &Mip {
        let want = 32.0 * scale * 0.94;
        self.mips.iter().find(|m| m.size_px as f32 >= want).unwrap_or_else(|| self.mips.last().unwrap())
    }
}

pub struct WindowsCursors {
    slots: [Option<CapturedCursor>; SHAPES],
    drop_outline: Outline,
    morph: bool,
}

impl Default for WindowsCursors {
    fn default() -> Self {
        WindowsCursors { slots: std::array::from_fn(|_| None), drop_outline: droplet_outline((4.5, 9.0), 5.6), morph: true }
    }
}

impl WindowsCursors {
    pub fn set_morph(&mut self, on: bool) {
        self.morph = on;
    }
    /// Captures all standard Windows system cursors. Must be called while Windows' real cursors are
    /// active (at startup before `SetSystemCursor`, or right after `SPI_SETCURSORS`).
    pub fn capture_system(&mut self) {
        self.slots = std::array::from_fn(|_| None);
        let custom_accessibility = accessibility_cursor_type() != 0;
        for (id, shape, reg_name) in SYSTEM {
            let captured = if !custom_accessibility { capture_from_registry(reg_name) } else { None };
            let captured = captured.or_else(|| unsafe {
                let h = LoadCursorW(null_mut(), id);
                capture_handle(h, None).and_then(|mip| CapturedCursor::from_mips(vec![mip]))
            });
            if captured.is_some() {
                self.slots[shape] = captured;
            }
        }
        // Centre the transition droplet on the real captured arrow's visual centroid & mass
        if let Some(arrow) = &self.slots[ARROW] {
            let (mut cx, mut cy) = (0.0f32, 0.0f32);
            for &(x, y) in &arrow.outline {
                cx += x;
                cy += y;
            }
            let n = arrow.outline.len() as f32;
            let center = (cx / n, cy / n);
            let mean_r: f32 = arrow.outline.iter().map(|&(x, y)| (x - center.0).hypot(y - center.1)).sum::<f32>() / n;
            self.drop_outline = droplet_outline(center, (mean_r * 0.72).clamp(4.0, 9.0));
        }
    }

    /// True when the active Windows system cursor scheme has a dark body and light border
    /// (such as Windows Default Dark / Aero-Dark or Accessibility Black).
    fn is_dark_scheme(&self) -> bool {
        let Some(arrow) = self.slots[ARROW].as_ref() else {
            return false;
        };
        let fill_luma = color_luma(arrow.fill);
        let border_luma = color_luma(arrow.border);
        fill_luma < 0.45 && border_luma > fill_luma + 0.15
    }

    /// Captures a browser/app-provided cursor handle (such as open hand or zoom magnifier) on the fly.
    /// When the active Windows cursor scheme is dark, light-bodied foreign cursors are darkened with
    /// the same chroma-preserving neutral inversion used for Aero-Dark system cursors.
    pub fn capture_foreign(&mut self, shape: usize, cursor: HCURSOR) {
        if shape >= SHAPES || cursor.is_null() {
            return;
        }
        let dark_scheme = self.is_dark_scheme();
        let captured = unsafe { capture_handle(cursor, None) }.and_then(|mut mip| {
            if dark_scheme && should_invert_foreign(&mip) {
                invert_mip_neutral(&mut mip);
            }
            CapturedCursor::from_mips(vec![mip])
        });
        if let Some(captured) = captured {
            self.slots[shape] = Some(captured);
        }
    }

    #[cfg(test)]
    pub fn set_for_test(&mut self, shape: usize, cursor: CapturedCursor) {
        self.slots[shape] = Some(cursor);
    }

    /// Resolves a Glide shape index to its captured Windows cursor (if captured).
    fn resolve(&self, shape: usize) -> Option<(usize, &CapturedCursor)> {
        let canonical = match shape {
            HOLD => HAND,
            TICK => ARROW,
            s => s,
        };
        if let Some(c) = self.slots.get(canonical).and_then(|s| s.as_ref()) {
            return Some((canonical, c));
        }
        self.slots[ARROW].as_ref().map(|c| (ARROW, c))
    }

    /// Collects active (canonical_shape, cursor, opacity_weight) entries for direct bitmap cross-fade (when morph is off).
    fn active_bitmaps<'a>(&'a self, g: &Glide) -> Vec<(usize, &'a CapturedCursor, f32)> {
        let mut out: Vec<(usize, &'a CapturedCursor, f32)> = Vec::with_capacity(2);
        for (shape, b) in g.blend.iter().enumerate() {
            let w = (b.x as f32).clamp(0.0, 1.0);
            if w < 0.015 {
                continue;
            }
            let shape = if shape == DROP { ARROW } else { shape };
            if let Some((canon, cursor)) = self.resolve(shape) {
                if let Some(existing) = out.iter_mut().find(|e| e.0 == canon) {
                    existing.2 = (existing.2 + w).min(1.0);
                } else {
                    out.push((canon, cursor, w));
                }
            }
        }
        let sum: f32 = out.iter().map(|e| e.2).sum();
        if sum > 1.0 {
            out.iter_mut().for_each(|e| e.2 /= sum);
        }
        out
    }

    /// Returns the single steady cursor when no shape transition is in progress.
    fn steady<'a>(&'a self, g: &Glide) -> Option<&'a CapturedCursor> {
        if g.blend[DROP].x > 0.015 {
            return None;
        }
        let mut found: Option<(usize, &'a CapturedCursor, f32)> = None;
        for (shape, b) in g.blend.iter().enumerate() {
            let w = (b.x as f32).clamp(0.0, 1.0);
            if w < 0.015 {
                continue;
            }
            let (canon, cursor) = self.resolve(shape)?;
            match &mut found {
                Some((c, _, total)) if *c == canon => *total += w,
                Some(_) => return None, // two different shapes active -> morphing
                None => found = Some((canon, cursor, w)),
            }
        }
        found.filter(|(_, _, total)| *total >= 0.985).map(|(_, cursor, _)| cursor)
    }

    /// Computes the morphed 90-point contour, blended colours, and any near-steady bitmap to cross-fade on top.
    fn morph_state<'a>(
        &'a self,
        g: &Glide,
        at: (f32, f32),
        scale: f32,
    ) -> Option<(Outline, Color, Color, Option<(&'a CapturedCursor, f32)>)> {
        let drop_w = (g.blend[DROP].x as f32).clamp(0.0, 1.0);
        let mut outlines: Vec<(&Outline, f32)> = Vec::with_capacity(3);
        let mut colors: Vec<(&CapturedCursor, f32)> = Vec::with_capacity(2);
        let mut top_cursor: Option<(&'a CapturedCursor, f32)> = None;

        for (shape, b) in g.blend.iter().enumerate() {
            let w = (b.x as f32).clamp(0.0, 1.0);
            if w < 0.005 {
                continue;
            }
            if shape == DROP {
                outlines.push((&self.drop_outline, w));
                continue;
            }
            let Some((_, cursor)) = self.resolve(shape) else { continue };
            outlines.push((&cursor.outline, w));
            colors.push((cursor, w));
            if top_cursor.is_none_or(|(_, best)| w > best) {
                top_cursor = Some((cursor, w));
            }
        }
        let sum_w: f32 = outlines.iter().map(|(_, w)| *w).sum();
        if sum_w < 0.01 {
            return None;
        }
        // Need at least one real captured cursor (otherwise let Artist fall back to vector shapes in tests)
        if colors.is_empty() && self.slots[ARROW].is_none() {
            return None;
        }

        let t = cursor_transform(g, at, scale, 1.0, (0.0, 0.0));
        let edge: Outline = std::array::from_fn(|i| {
            let (mut x, mut y) = (0.0, 0.0);
            for (o, w) in &outlines {
                let k = *w / sum_w;
                x += o[i].0 * k;
                y += o[i].1 * k;
            }
            let mut pt = Point::from_xy(x, y);
            t.map_point(&mut pt);
            (pt.x, pt.y)
        });

        let tone = (g.tone.x as f32).clamp(0.0, 1.0);
        let color_for = |c: &CapturedCursor| {
            if c.inverted {
                (mix(rgba(0, 0, 0, 1.0), rgba(255, 255, 255, 1.0), tone), mix(rgba(0, 0, 0, 1.0), rgba(255, 255, 255, 1.0), tone))
            } else {
                (c.fill, c.border)
            }
        };
        let (fill, border) = if colors.is_empty() {
            color_for(self.slots[ARROW].as_ref().unwrap())
        } else {
            let mut f_rgba = [0.0f32; 4];
            let mut b_rgba = [0.0f32; 4];
            let c_sum: f32 = colors.iter().map(|(_, w)| *w).sum();
            for (c, w) in &colors {
                let k = *w / c_sum;
                let (fc, bc) = color_for(c);
                for (dst, v) in f_rgba.iter_mut().zip([fc.red(), fc.green(), fc.blue(), fc.alpha()]) {
                    *dst += v * k;
                }
                for (dst, v) in b_rgba.iter_mut().zip([bc.red(), bc.green(), bc.blue(), bc.alpha()]) {
                    *dst += v * k;
                }
            }
            let to_col = |v: [f32; 4]| {
                Color::from_rgba(v[0].clamp(0.0, 1.0), v[1].clamp(0.0, 1.0), v[2].clamp(0.0, 1.0), v[3].clamp(0.0, 1.0))
                    .unwrap_or(Color::WHITE)
            };
            (to_col(f_rgba), to_col(b_rgba))
        };

        // Cross-fade the real bitmap's internal details only once the silhouette nearly matches (zero ghosting)
        let overlay = top_cursor.and_then(|(c, w)| {
            let alpha = ((w - 0.88) / 0.12).clamp(0.0, 1.0) * (1.0 - (drop_w * 8.0).min(1.0));
            (alpha > 0.02).then_some((c, alpha))
        });

        Some((edge, fill, border, overlay))
    }

    /// Bounding box around the hotspot `(0, 0)` in whole pixels: `[left, top, right, bottom]`.
    pub fn reach(&self, g: &Glide, scale: f32, shadow: bool) -> Option<[i32; 4]> {
        let mut bounds = [f32::MAX, f32::MAX, f32::MIN, f32::MIN];
        let include_quad = |bounds: &mut [f32; 4], w: f32, h: f32, t: Transform| {
            for (x, y) in [(0.0, 0.0), (w, 0.0), (0.0, h), (w, h)] {
                let mut pt = Point::from_xy(x, y);
                t.map_point(&mut pt);
                *bounds = [bounds[0].min(pt.x), bounds[1].min(pt.y), bounds[2].max(pt.x), bounds[3].max(pt.y)];
            }
        };
        let include_cursor = |bounds: &mut [f32; 4], cursor: &CapturedCursor| {
            let mip = cursor.pick(scale);
            let frame = &mip.frames[0];
            let t = cursor_transform(g, (0.0, 0.0), scale, mip.px_per_design, mip.hot);
            include_quad(bounds, frame.light.width() as f32, frame.light.height() as f32, t);
            if shadow {
                let pad = SHADOW_PAD as f32;
                let st = cursor_transform(g, (1.2 * scale, 2.4 * scale), scale, mip.px_per_design, (mip.hot.0 + pad, mip.hot.1 + pad));
                include_quad(bounds, frame.shadow.width() as f32, frame.shadow.height() as f32, st);
            }
        };

        if let Some(cursor) = self.steady(g) {
            include_cursor(&mut bounds, cursor);
        } else if !self.morph {
            let active = self.active_bitmaps(g);
            if active.is_empty() {
                return None;
            }
            for (_, cursor, _) in active {
                include_cursor(&mut bounds, cursor);
            }
        } else {
            let (edge, _, _, overlay) = self.morph_state(g, (0.0, 0.0), scale)?;
            let pad = 2.0 * scale + 2.0;
            let drop = if shadow { 4.8 * scale + 2.0 } else { 0.0 };
            for &(x, y) in &edge {
                bounds = [
                    bounds[0].min(x - pad),
                    bounds[1].min(y - pad),
                    bounds[2].max(x + pad.max(drop)),
                    bounds[3].max(y + pad.max(drop)),
                ];
            }
            if let Some((cursor, _)) = overlay {
                include_cursor(&mut bounds, cursor);
            }
        }
        if bounds[0] >= bounds[2] || bounds[1] >= bounds[3] {
            return None;
        }
        Some([
            (bounds[0] - 2.0).floor() as i32,
            (bounds[1] - 2.0).floor() as i32,
            (bounds[2] + 2.0).ceil() as i32,
            (bounds[3] + 2.0).ceil() as i32,
        ])
    }

    /// Draws the 100% real Windows cursor when steady, or its traced-silhouette DROP morph during transitions.
    pub fn draw(&self, out: &mut PixmapMut, g: &Glide, at: (f32, f32), scale: f32, time: f32, shadow: bool) -> bool {
        let tone = (g.tone.x as f32).clamp(0.0, 1.0);
        if let Some(cursor) = self.steady(g) {
            draw_bitmap(out, cursor, g, at, scale, time, tone, shadow, 1.0);
            return true;
        }
        if !self.morph {
            let active = self.active_bitmaps(g);
            if active.is_empty() {
                return false;
            }
            for (_, cursor, weight) in &active {
                draw_bitmap(out, cursor, g, at, scale, time, tone, shadow, *weight);
            }
            return true;
        }
        let Some((edge, fill, border, overlay)) = self.morph_state(g, at, scale) else {
            return false;
        };
        let mut pb = PathBuilder::new();
        pb.move_to(edge[0].0, edge[0].1);
        edge[1..].iter().for_each(|p| pb.line_to(p.0, p.1));
        pb.close();
        if let Some(path) = pb.finish()
            && let Some(mut inside) = Mask::new(out.width(), out.height())
        {
            let id = Transform::identity();
            inside.fill_path(&path, FillRule::Winding, true, id);
            if shadow {
                let mut outside = inside.clone();
                outside.invert();
                for (d, a) in [(1.5, 0.11), (3.0, 0.08), (4.5, 0.04)] {
                    let t = Transform::from_translate(d * 0.5 * scale, d * scale);
                    out.fill_path(&path, &solid(rgba(0, 0, 0, a)), FillRule::Winding, t, Some(&outside));
                }
            }
            out.fill_path(&path, &solid(fill), FillRule::Winding, id, None);
            // Stroke inside the traced outer boundary so the silhouette width matches the real .cur to 0 px
            let stroke = Stroke { width: 2.2 * scale, line_join: LineJoin::Round, ..Stroke::default() };
            out.stroke_path(&path, &solid(border), &stroke, id, Some(&inside));
        }
        if let Some((cursor, alpha)) = overlay {
            draw_bitmap(out, cursor, g, at, scale, time, tone, false, alpha);
        }
        true
    }
}

fn draw_bitmap(
    out: &mut PixmapMut,
    cursor: &CapturedCursor,
    g: &Glide,
    at: (f32, f32),
    scale: f32,
    time: f32,
    tone: f32,
    shadow: bool,
    opacity: f32,
) {
    let mip = cursor.pick(scale);
    let frame = pick_frame(&mip.frames, time);
    if shadow {
        let pad = SHADOW_PAD as f32;
        let st = cursor_transform(
            g,
            (at.0 + 1.2 * scale, at.1 + 2.4 * scale),
            scale,
            mip.px_per_design,
            (mip.hot.0 + pad, mip.hot.1 + pad),
        );
        let paint = PixmapPaint {
            opacity: 0.24 * opacity,
            blend_mode: BlendMode::SourceOver,
            quality: FilterQuality::Bilinear,
        };
        out.draw_pixmap(0, 0, frame.shadow.as_ref(), &paint, st, None);
    }
    let k = (scale / mip.px_per_design.max(0.1)) * g.press.x as f32;
    let exact_1x = (k - 1.0).abs() < 0.01
        && (g.lean.x as f32).abs() < 0.1
        && g.stretch.iter().all(|s| (s.x as f32).abs() < 0.002);
    let quality = if exact_1x { FilterQuality::Bilinear } else { FilterQuality::Bicubic };
    let t = cursor_transform(g, at, scale, mip.px_per_design, mip.hot);
    match &frame.dark {
        Some(dark) if tone > 0.99 => {
            let paint = PixmapPaint { opacity, blend_mode: BlendMode::SourceOver, quality };
            out.draw_pixmap(0, 0, dark.as_ref(), &paint, t, None);
        }
        Some(dark) if tone > 0.01 => {
            let p_light = PixmapPaint { opacity: opacity * (1.0 - tone), blend_mode: BlendMode::SourceOver, quality };
            let p_dark = PixmapPaint { opacity: opacity * tone, blend_mode: BlendMode::SourceOver, quality };
            out.draw_pixmap(0, 0, frame.light.as_ref(), &p_light, t, None);
            out.draw_pixmap(0, 0, dark.as_ref(), &p_dark, t, None);
        }
        _ => {
            let paint = PixmapPaint { opacity, blend_mode: BlendMode::SourceOver, quality };
            out.draw_pixmap(0, 0, frame.light.as_ref(), &paint, t, None);
        }
    }
}

fn pick_frame(frames: &[Frame], time: f32) -> &Frame {
    if frames.len() <= 1 {
        &frames[0]
    } else {
        let idx = ((time.max(0.0) * 18.0) as usize) % frames.len();
        &frames[idx]
    }
}

/// Clockwise 90-point circle starting at 12 o'clock, matching traced cursor outlines so DROP morphs never twist.
fn droplet_outline(center: (f32, f32), radius: f32) -> Outline {
    std::array::from_fn(|i| {
        let a = -std::f32::consts::FRAC_PI_2 + std::f32::consts::TAU * i as f32 / 90.0;
        (center.0 + a.cos() * radius, center.1 + a.sin() * radius)
    })
}

/// Traces the exact outermost clockwise silhouette of a captured cursor bitmap using pixel-edge boundary
/// walking, smooths pixel staircases gently, starts at 12 o'clock, and resamples evenly to 90 design-pixel points.
fn trace_outline(mip: &Mip) -> Option<Outline> {
    let pic = &mip.frames[0].light;
    let (w, h) = (pic.width() as usize, pic.height() as usize);
    let data = pic.data();
    let is_solid = |x: isize, y: isize| -> bool {
        x >= 0 && y >= 0 && (x as usize) < w && (y as usize) < h && data[(y as usize * w + x as usize) * 4 + 3] >= 96
    };

    let mut visited_top = vec![false; w * h];
    let mut best_loop: Vec<(f32, f32)> = Vec::new();
    let mut best_area = 0.0f32;
    const DIRS: [(isize, isize); 4] = [(1, 0), (0, 1), (-1, 0), (0, -1)];

    for sy in 0..h {
        for sx in 0..w {
            let (ix, iy) = (sx as isize, sy as isize);
            if !is_solid(ix, iy) || is_solid(ix, iy - 1) || visited_top[sy * w + sx] {
                continue;
            }
            let mut poly: Vec<(f32, f32)> = Vec::new();
            let (mut vx, mut vy, mut dir) = (ix, iy, 0usize);
            let limit = (w + 2) * (h + 2) * 4;
            for _ in 0..limit {
                if dir == 0 && vx >= 0 && vy >= 0 && (vx as usize) < w && (vy as usize) < h {
                    visited_top[vy as usize * w + vx as usize] = true;
                }
                poly.push((vx as f32, vy as f32));
                vx += DIRS[dir].0;
                vy += DIRS[dir].1;
                let (fl, fr) = match dir {
                    0 => ((vx, vy - 1), (vx, vy)),
                    1 => ((vx, vy), (vx - 1, vy)),
                    2 => ((vx - 1, vy), (vx - 1, vy - 1)),
                    _ => ((vx - 1, vy - 1), (vx, vy - 1)),
                };
                if is_solid(fl.0, fl.1) {
                    dir = (dir + 3) % 4;
                } else if !is_solid(fr.0, fr.1) {
                    dir = (dir + 1) % 4;
                }
                if vx == ix && vy == iy && dir == 0 {
                    break;
                }
            }
            if poly.len() < 4 {
                continue;
            }
            // Positive shoelace area in +Y-down screen coordinates means an outer clockwise boundary
            let mut area2 = 0.0f32;
            for i in 0..poly.len() {
                let a = poly[i];
                let b = poly[(i + 1) % poly.len()];
                area2 += a.0 * b.1 - b.0 * a.1;
            }
            if area2 > best_area {
                best_area = area2;
                best_loop = poly;
            }
        }
    }
    if best_loop.len() < 4 {
        return None;
    }

    // Two gentle Laplacian passes turn pixel staircases into smooth curves while keeping corners crisp
    for _ in 0..2 {
        let prev = best_loop.clone();
        let n = prev.len();
        for i in 0..n {
            let a = prev[(i + n - 1) % n];
            let b = prev[i];
            let c = prev[(i + 1) % n];
            best_loop[i] = (0.25 * a.0 + 0.5 * b.0 + 0.25 * c.0, 0.25 * a.1 + 0.5 * b.1 + 0.25 * c.1);
        }
    }

    // Start at the top-most point (12 o'clock) so every traced cursor aligns with DROP without twisting
    let top_idx = best_loop
        .iter()
        .enumerate()
        .min_by(|(_, a), (_, b)| a.1.total_cmp(&b.1).then_with(|| a.0.total_cmp(&b.0)))
        .map(|(i, _)| i)
        .unwrap_or(0);
    best_loop.rotate_left(top_idx);
    let closed_first = best_loop[0];
    best_loop.push(closed_first);

    // Resample evenly by arc length to 90 points in design pixels relative to hotspot
    let seg_len = |w: &[(f32, f32)]| (w[1].0 - w[0].0).hypot(w[1].1 - w[0].1);
    let total: f32 = best_loop.windows(2).map(seg_len).sum();
    if total < 1e-4 {
        return None;
    }
    let scale = mip.px_per_design.max(0.1);
    let (mut seg, mut before) = (0usize, 0.0f32);
    Some(std::array::from_fn(|i| {
        let target = total * i as f32 / 90.0;
        while seg + 2 < best_loop.len() && before + seg_len(&best_loop[seg..seg + 2]) < target {
            before += seg_len(&best_loop[seg..seg + 2]);
            seg += 1;
        }
        let (a, b) = (best_loop[seg], best_loop[seg + 1]);
        let u = ((target - before) / seg_len(&best_loop[seg..seg + 2]).max(1e-6)).min(1.0);
        let px = a.0 + (b.0 - a.0) * u;
        let py = a.1 + (b.1 - a.1) * u;
        ((px - mip.hot.0) / scale, (py - mip.hot.1) / scale)
    }))
}

/// Samples the dominant interior fill and outer border colours of a captured cursor bitmap.
/// Uses an erosion margin and colour histogram mode so thick borders or internal detail lines
/// (like finger seams on `aero_link.cur`) never tint the sampled fill colour.
fn sample_colors(pic: &Pixmap, px_per_design: f32) -> (Color, Color) {
    let (w, h) = (pic.width() as usize, pic.height() as usize);
    let data = pic.data();
    let alpha = |x: isize, y: isize| -> u8 {
        if x >= 0 && y >= 0 && (x as usize) < w && (y as usize) < h {
            data[(y as usize * w + x as usize) * 4 + 3]
        } else {
            0
        }
    };
    let margin = (px_per_design * 1.6).ceil().clamp(1.0, 8.0) as isize;
    let mut fill_bins = vec![(0u32, [0u64; 3]); 16 * 16 * 16];
    let (mut edge_sum, mut edge_n) = ([0u64; 3], 0u64);
    for y in 0..h {
        for x in 0..w {
            let i = (y * w + x) * 4;
            let a = data[i + 3];
            if a < 210 {
                continue;
            }
            let r = (data[i] as u64 * 255 / a as u64).min(255);
            let g = (data[i + 1] as u64 * 255 / a as u64).min(255);
            let b = (data[i + 2] as u64 * 255 / a as u64).min(255);
            let (ix, iy) = (x as isize, y as isize);
            let on_edge = [(-1, 0), (1, 0), (0, -1), (0, 1)].iter().any(|&(dx, dy)| alpha(ix + dx, iy + dy) < 64);
            if on_edge {
                edge_sum[0] += r;
                edge_sum[1] += g;
                edge_sum[2] += b;
                edge_n += 1;
                continue;
            }
            let deep_inside = [
                (-margin, 0),
                (margin, 0),
                (0, -margin),
                (0, margin),
                (-margin, -margin),
                (margin, -margin),
                (-margin, margin),
                (margin, margin),
            ]
            .iter()
            .all(|&(dx, dy)| alpha(ix + dx, iy + dy) >= 210);
            if deep_inside {
                let idx = (((r >> 4) << 8) | ((g >> 4) << 4) | (b >> 4)) as usize;
                let bin = &mut fill_bins[idx];
                bin.0 += 1;
                bin.1[0] += r;
                bin.1[1] += g;
                bin.1[2] += b;
            }
        }
    }
    let avg = |sum: [u64; 3], n: u64, fallback: Color| {
        if n == 0 {
            fallback
        } else {
            rgba((sum[0] / n) as u8, (sum[1] / n) as u8, (sum[2] / n) as u8, 1.0)
        }
    };
    let border = avg(edge_sum, edge_n, rgba(16, 18, 22, 1.0));
    let best = fill_bins.into_iter().max_by_key(|b| b.0).unwrap_or((0, [0; 3]));
    let fill = avg(best.1, best.0 as u64, border);
    (fill, border)
}

fn color_luma(c: Color) -> f32 {
    0.299 * c.red() + 0.587 * c.green() + 0.114 * c.blue()
}

/// Converts a single straight RGB pixel using the same chroma-thresholded inversion as
/// `windows-aero-inverted-cursors/tools/koyulastir.py`: neutral pixels (white body, black border)
/// are inverted (`255 - c`), while saturated colours are preserved with a smooth transition.
fn invert_neutral_rgb(r: u8, g: u8, b: u8) -> (u8, u8, u8) {
    const CHROMA_LOW: f32 = 24.0;
    const CHROMA_HIGH: f32 = 80.0;
    let chroma = (r.max(g).max(b) - r.min(g).min(b)) as f32;
    let w = ((chroma - CHROMA_LOW) / (CHROMA_HIGH - CHROMA_LOW)).clamp(0.0, 1.0);
    let map = |c: u8| ((255.0 - c as f32) * (1.0 - w) + c as f32 * w).round().clamp(0.0, 255.0) as u8;
    (map(r), map(g), map(b))
}

/// Inverts neutral pixels in a premultiplied RGBA `Pixmap` in place, leaving alpha and
/// transparent (`alpha == 0`) pixels untouched.
fn invert_pixmap_neutral(pic: &mut Pixmap) {
    for px in pic.data_mut().chunks_exact_mut(4) {
        let a = px[3];
        if a == 0 {
            continue;
        }
        let au = a as u32;
        let r = ((px[0] as u32 * 255 + au / 2) / au).min(255) as u8;
        let g = ((px[1] as u32 * 255 + au / 2) / au).min(255) as u8;
        let b = ((px[2] as u32 * 255 + au / 2) / au).min(255) as u8;
        let (nr, ng, nb) = invert_neutral_rgb(r, g, b);
        px[0] = ((nr as u32 * au + 127) / 255).min(au) as u8;
        px[1] = ((ng as u32 * au + 127) / 255).min(au) as u8;
        px[2] = ((nb as u32 * au + 127) / 255).min(au) as u8;
    }
}

/// Returns true when a captured foreign cursor is a standard light-bodied, dark-bordered bitmap
/// (not an XOR-inverted cursor and not already dark-bodied).
fn should_invert_foreign(mip: &Mip) -> bool {
    let Some(frame) = mip.frames.first() else {
        return false;
    };
    if frame.dark.is_some() {
        return false;
    }
    let pic = &frame.light;
    let (w, h) = (pic.width() as usize, pic.height() as usize);
    let data = pic.data();
    let alpha = |x: isize, y: isize| -> u8 {
        if x >= 0 && y >= 0 && (x as usize) < w && (y as usize) < h {
            data[(y as usize * w + x as usize) * 4 + 3]
        } else {
            0
        }
    };
    let (mut edge_sum, mut edge_n) = (0.0f64, 0u64);
    let (mut inner_sum, mut inner_n) = (0.0f64, 0u64);
    for y in 0..h {
        for x in 0..w {
            let i = (y * w + x) * 4;
            let a = data[i + 3];
            if a < 210 {
                continue;
            }
            let r = (data[i] as f64 / a as f64).min(1.0);
            let g = (data[i + 1] as f64 / a as f64).min(1.0);
            let b = (data[i + 2] as f64 / a as f64).min(1.0);
            let luma = 0.299 * r + 0.587 * g + 0.114 * b;
            let (ix, iy) = (x as isize, y as isize);
            let on_edge = [(-1, 0), (1, 0), (0, -1), (0, 1)].iter().any(|&(dx, dy)| alpha(ix + dx, iy + dy) < 64);
            if on_edge {
                edge_sum += luma;
                edge_n += 1;
            } else {
                inner_sum += luma;
                inner_n += 1;
            }
        }
    }
    if edge_n == 0 || inner_n == 0 {
        return false;
    }
    let edge_luma = edge_sum / edge_n as f64;
    let inner_luma = inner_sum / inner_n as f64;
    inner_luma > 0.55 && inner_luma > edge_luma + 0.15
}

fn invert_mip_neutral(mip: &mut Mip) {
    for frame in &mut mip.frames {
        if frame.dark.is_none() {
            invert_pixmap_neutral(&mut frame.light);
        }
    }
}

/// Affine transform matching `Artist::place`: maps `(hot.0, hot.1)` to `at` with press, lean and elliptical stretch.
pub fn cursor_transform(g: &Glide, at: (f32, f32), scale: f32, px_per_design: f32, hot: (f32, f32)) -> Transform {
    let k = (scale / px_per_design.max(0.1)) * g.press.x as f32;
    let (sin, cos) = (g.lean.x as f32).to_radians().sin_cos();
    let e = [0, 1].map(|n| (g.stretch[n].x as f32).clamp(-0.42, 0.42));
    let sx = ((1.0 + e[0]) * cos + e[1] * sin) * k;
    let kx = (-(1.0 + e[0]) * sin + e[1] * cos) * k;
    let ky = (e[1] * cos + (1.0 - e[0]) * sin) * k;
    let sy = (-e[1] * sin + (1.0 - e[0]) * cos) * k;
    let tx = at.0 - (sx * hot.0 + kx * hot.1);
    let ty = at.1 - (ky * hot.0 + sy * hot.1);
    Transform::from_row(sx, ky, kx, sy, tx, ty)
}

/// Watches `HKCU\Control Panel\Cursors` for any scheme or cursor change (including tools like
/// Windhawk's Cursor Theme Sync that call `SPI_SETCURSORS` without `SPIF_SENDCHANGE`) and calls
/// `on_change` once the burst of registry writes settles.
pub fn watch_registry(on_change: impl Fn() + Send + 'static) {
    std::thread::spawn(move || unsafe {
        let mut key: HKEY = null_mut();
        if RegOpenKeyExW(HKEY_CURRENT_USER, w!("Control Panel\\Cursors"), 0, KEY_NOTIFY, &mut key) != 0 {
            return;
        }
        loop {
            if RegNotifyChangeKeyValue(key, 0, REG_NOTIFY_CHANGE_LAST_SET, null_mut(), 0) != 0 {
                break;
            }
            // Let multi-value scheme writers (e.g. 17 cursor roles + ReloadCursors) finish before recapturing
            std::thread::sleep(std::time::Duration::from_millis(120));
            on_change();
        }
        RegCloseKey(key);
    });
}

/// Windows Accessibility pointer style: 0 = default (white/theme), 1 = black, 2 = inverted, 3 = custom color.
fn accessibility_cursor_type() -> u32 {
    let (mut kind, mut len) = (0u32, 4u32);
    let into = &mut kind as *mut u32 as _;
    unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            w!("Software\\Microsoft\\Accessibility"),
            w!("CursorType"),
            RRF_RT_REG_DWORD,
            null_mut(),
            into,
            &mut len,
        );
    }
    kind
}

/// Reads the configured `.cur` / `.ani` file path from `HKCU\Control Panel\Cursors\<name>`.
fn cursor_registry_path(name: &str) -> Option<String> {
    let wide_name: Vec<u16> = name.encode_utf16().chain([0]).collect();
    let mut buf = [0u16; 512];
    let mut len = (buf.len() * 2) as u32;
    let ok = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            w!("Control Panel\\Cursors"),
            wide_name.as_ptr(),
            RRF_RT_REG_SZ | RRF_RT_REG_EXPAND_SZ | RRF_NOEXPAND,
            null_mut(),
            buf.as_mut_ptr() as _,
            &mut len,
        )
    };
    if ok != 0 || len < 4 {
        return None;
    }
    let count = (len as usize / 2).saturating_sub(1);
    let raw = String::from_utf16_lossy(&buf[..count]).trim().to_string();
    if raw.is_empty() {
        return None;
    }
    Some(expand_env_vars(&raw))
}

fn expand_env_vars(path: &str) -> String {
    let mut out = String::with_capacity(path.len());
    let mut rest = path;
    while let Some(start) = rest.find('%') {
        out.push_str(&rest[..start]);
        let after = &rest[start + 1..];
        if let Some(end) = after.find('%') {
            let var = &after[..end];
            if let Ok(val) = std::env::var(var) {
                out.push_str(&val);
            } else {
                out.push('%');
                out.push_str(var);
                out.push('%');
            }
            rest = &after[end + 1..];
        } else {
            out.push_str(&rest[start..]);
            return out;
        }
    }
    out.push_str(rest);
    out
}

/// Parses a `.cur` file header and returns sorted unique square resolutions (up to 128px) natively stored in it.
fn cur_native_sizes(path: &str) -> Vec<u32> {
    let Ok(bytes) = std::fs::read(path) else { return vec![] };
    if bytes.len() < 6 {
        return vec![];
    }
    let kind = u16::from_le_bytes([bytes[2], bytes[3]]);
    let count = u16::from_le_bytes([bytes[4], bytes[5]]) as usize;
    if kind != 2 || count == 0 || bytes.len() < 6 + count * 16 {
        return vec![];
    }
    let mut sizes: Vec<u32> = (0..count)
        .filter_map(|i| {
            let off = 6 + i * 16;
            let w = if bytes[off] == 0 { 256 } else { bytes[off] as u32 };
            let h = if bytes[off + 1] == 0 { 256 } else { bytes[off + 1] as u32 };
            (w == h && (16..=128).contains(&w)).then_some(w)
        })
        .collect();
    sizes.sort_unstable();
    sizes.dedup();
    sizes
}

/// Loads all native mip sizes from a `.cur` file (or animated frames from an `.ani` file).
fn capture_from_registry(reg_name: &str) -> Option<CapturedCursor> {
    let path = cursor_registry_path(reg_name)?;
    if !std::path::Path::new(&path).is_file() {
        return None;
    }
    let wide: Vec<u16> = path.encode_utf16().chain([0]).collect();
    let lower = path.to_ascii_lowercase();
    let sizes = if lower.ends_with(".cur") { cur_native_sizes(&path) } else { vec![] };

    let mut mips = Vec::new();
    if !sizes.is_empty() {
        for sz in sizes {
            unsafe {
                let h = LoadImageW(null_mut(), wide.as_ptr(), IMAGE_CURSOR, sz as i32, sz as i32, LR_LOADFROMFILE);
                if !h.is_null() {
                    if let Some(mip) = capture_handle(h, Some(sz)) {
                        mips.push(mip);
                    }
                    DestroyCursor(h);
                }
            }
        }
    } else {
        // Animated .ani or non-standard file: load at a crisp native/64px size
        let req = if lower.ends_with(".ani") { 64 } else { 0 };
        let flags = if req == 0 { LR_LOADFROMFILE | LR_DEFAULTSIZE } else { LR_LOADFROMFILE };
        unsafe {
            let h = LoadImageW(null_mut(), wide.as_ptr(), IMAGE_CURSOR, req, req, flags);
            if !h.is_null() {
                if let Some(mip) = capture_handle(h, (req > 0).then_some(req as u32)) {
                    mips.push(mip);
                }
                DestroyCursor(h);
            }
        }
    }
    CapturedCursor::from_mips(mips)
}

/// Allocates a top-down 32-bit DIB section for capturing cursor frames.
unsafe fn dib(w: i32, h: i32) -> (HBITMAP, *mut u8) {
    unsafe {
        let mut info: BITMAPINFO = std::mem::zeroed();
        info.bmiHeader = BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: w,
            biHeight: -h,
            biPlanes: 1,
            biBitCount: 32,
            ..std::mem::zeroed()
        };
        let mut bits = null_mut();
        let bitmap = CreateDIBSection(null_mut(), &info, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
        (bitmap, bits as *mut u8)
    }
}

/// Captures a Win32 `HCURSOR` (static or animated, alpha or monochrome XOR) using dual-background
/// rendering onto solid black and solid white DIBs so alpha and inverted pixels are recovered exactly.
unsafe fn capture_handle(cursor: HCURSOR, nominal: Option<u32>) -> Option<Mip> {
    if cursor.is_null() {
        return None;
    }
    unsafe {
        let mut info: ICONINFO = std::mem::zeroed();
        if GetIconInfo(cursor, &mut info) == 0 {
            return None;
        }
        let mut bm: BITMAP = std::mem::zeroed();
        let (bw, bh) = if !info.hbmColor.is_null() {
            let ok = GetObjectW(info.hbmColor, size_of::<BITMAP>() as i32, &mut bm as *mut _ as _) != 0;
            if ok { (bm.bmWidth, bm.bmHeight) } else { (0, 0) }
        } else if !info.hbmMask.is_null() {
            let ok = GetObjectW(info.hbmMask, size_of::<BITMAP>() as i32, &mut bm as *mut _ as _) != 0;
            if ok { (bm.bmWidth, bm.bmHeight / 2) } else { (0, 0) }
        } else {
            (0, 0)
        };
        if !info.hbmColor.is_null() {
            DeleteObject(info.hbmColor);
        }
        if !info.hbmMask.is_null() {
            DeleteObject(info.hbmMask);
        }
        if bw <= 0 || bh <= 0 || bw > 256 || bh > 256 {
            return None;
        }
        let (w, h) = (bw as u32, bh as u32);
        let (hx, hy) = (info.xHotspot as f32, info.yHotspot as f32);

        let (bmp_b, bits_b) = dib(bw, bh);
        let (bmp_w, bits_w) = dib(bw, bh);
        if bmp_b.is_null() || bmp_w.is_null() {
            if !bmp_b.is_null() {
                DeleteObject(bmp_b);
            }
            if !bmp_w.is_null() {
                DeleteObject(bmp_w);
            }
            return None;
        }
        let dc_b = CreateCompatibleDC(null_mut());
        let dc_w = CreateCompatibleDC(null_mut());
        let old_b = SelectObject(dc_b, bmp_b);
        let old_w = SelectObject(dc_w, bmp_w);

        let count = (w * h) as usize;
        let mut raw_frames: Vec<(Vec<u8>, Option<Vec<u8>>)> = Vec::new();
        for step in 0..32u32 {
            let slice_b = std::slice::from_raw_parts_mut(bits_b as *mut u32, count);
            let slice_w = std::slice::from_raw_parts_mut(bits_w as *mut u32, count);
            slice_b.fill(0x0000_0000);
            slice_w.fill(0x00FF_FFFF);

            let ok_b = DrawIconEx(dc_b, 0, 0, cursor, bw, bh, step, null_mut(), DI_NORMAL) != 0;
            let ok_w = DrawIconEx(dc_w, 0, 0, cursor, bw, bh, step, null_mut(), DI_NORMAL) != 0;
            if !ok_b || !ok_w {
                break;
            }
            GdiFlush();

            let bytes_b = std::slice::from_raw_parts(bits_b, count * 4);
            let bytes_w = std::slice::from_raw_parts(bits_w, count * 4);
            let (light, dark) = decode_dual_bgra(bytes_b, bytes_w);
            if step > 0 && raw_frames[0].0 == light {
                break;
            }
            raw_frames.push((light, dark));
        }

        SelectObject(dc_b, old_b);
        SelectObject(dc_w, old_w);
        DeleteObject(bmp_b);
        DeleteObject(bmp_w);
        DeleteDC(dc_b);
        DeleteDC(dc_w);

        if raw_frames.is_empty() {
            return None;
        }

        // Union tight bounding box across all frames so animated cursors stay rock-steady
        let (mut min_x, mut min_y, mut max_x, mut max_y) = (w, h, 0u32, 0u32);
        for (light, _) in &raw_frames {
            for y in 0..h {
                for x in 0..w {
                    if light[((y * w + x) * 4 + 3) as usize] > 0 {
                        min_x = min_x.min(x);
                        min_y = min_y.min(y);
                        max_x = max_x.max(x);
                        max_y = max_y.max(y);
                    }
                }
            }
        }
        if min_x > max_x || min_y > max_y {
            return None;
        }

        let crop_w = max_x - min_x + 1 + 2; // 1 px transparent border on every side
        let crop_h = max_y - min_y + 1 + 2;
        let size_px = nominal.unwrap_or_else(|| w.max(h));
        let px_per_design = (size_px as f32 / 32.0).max(0.5);

        let crop = |src: &[u8]| -> Option<Pixmap> {
            let mut pic = Pixmap::new(crop_w, crop_h)?;
            let dst = pic.data_mut();
            for y in min_y..=max_y {
                let dy = (y - min_y + 1) as usize;
                let src_row = ((y * w + min_x) * 4) as usize;
                let dst_row = ((dy * crop_w as usize + 1) * 4) as usize;
                let span = ((max_x - min_x + 1) * 4) as usize;
                dst[dst_row..dst_row + span].copy_from_slice(&src[src_row..src_row + span]);
            }
            Some(pic)
        };

        let mut frames = Vec::with_capacity(raw_frames.len());
        for (light_raw, dark_raw) in raw_frames {
            let light = crop(&light_raw)?;
            let dark = dark_raw.as_deref().and_then(crop);
            let shadow = make_shadow(&light, px_per_design);
            frames.push(Frame { light, dark, shadow });
        }

        Some(Mip {
            frames,
            hot: (hx - min_x as f32 + 1.0, hy - min_y as f32 + 1.0),
            px_per_design,
            size_px,
        })
    }
}

/// Recovers premultiplied RGBA (and optional dark-background variant for XOR-inverted pixels)
/// from two 32-bit BGRA captures rendered over solid black and solid white backgrounds.
fn decode_dual_bgra(on_black: &[u8], on_white: &[u8]) -> (Vec<u8>, Option<Vec<u8>>) {
    let n = on_black.len();
    let mut light = vec![0u8; n];
    let mut dark = vec![0u8; n];
    let mut has_inverted = false;
    for i in (0..n).step_by(4) {
        let (bb, bg, br) = (on_black[i], on_black[i + 1], on_black[i + 2]);
        let (wb, wg, wr) = (on_white[i], on_white[i + 1], on_white[i + 2]);
        let b_sum = br as i32 + bg as i32 + bb as i32;
        let w_sum = wr as i32 + wg as i32 + wb as i32;
        if b_sum > w_sum + 12 {
            has_inverted = true;
            let a = (((b_sum - w_sum) + 1) / 3).clamp(0, 255) as u8;
            light[i..i + 4].copy_from_slice(&[0, 0, 0, a]);
            dark[i..i + 4].copy_from_slice(&[a, a, a, a]);
        } else {
            let diff = wr.saturating_sub(br) as u32 + wg.saturating_sub(bg) as u32 + wb.saturating_sub(bb) as u32;
            let a = 255u8.saturating_sub(((diff + 1) / 3).min(255) as u8);
            let px = [br.min(a), bg.min(a), bb.min(a), a];
            light[i..i + 4].copy_from_slice(&px);
            dark[i..i + 4].copy_from_slice(&px);
        }
    }
    (light, has_inverted.then_some(dark))
}

/// Builds a soft blurred black drop shadow from `pic`'s alpha channel.
fn make_shadow(pic: &Pixmap, px_per_design: f32) -> Pixmap {
    let (w, h) = (pic.width() as usize, pic.height() as usize);
    let pad = SHADOW_PAD as usize;
    let (sw, sh) = (w + pad * 2, h + pad * 2);
    let mut alpha = vec![0u8; sw * sh];
    let src = pic.data();
    for y in 0..h {
        for x in 0..w {
            alpha[(y + pad) * sw + (x + pad)] = src[(y * w + x) * 4 + 3];
        }
    }
    let radius = (px_per_design * 1.2).round().clamp(1.0, 3.0) as usize;
    let mut tmp = vec![0u8; sw * sh];
    for _ in 0..2 {
        blur_h(&alpha, &mut tmp, sw, sh, radius);
        blur_v(&tmp, &mut alpha, sw, sh, radius);
    }
    let mut out = Pixmap::new(sw as u32, sh as u32).unwrap();
    let dst = out.data_mut();
    for (i, &a) in alpha.iter().enumerate() {
        dst[i * 4 + 3] = a;
    }
    out
}

fn blur_h(src: &[u8], dst: &mut [u8], w: usize, h: usize, r: usize) {
    let div = (2 * r + 1) as u32;
    for y in 0..h {
        let row = y * w;
        for x in 0..w {
            let mut sum = 0u32;
            for dx in -(r as isize)..=(r as isize) {
                let xi = (x as isize + dx).clamp(0, w as isize - 1) as usize;
                sum += src[row + xi] as u32;
            }
            dst[row + x] = (sum / div) as u8;
        }
    }
}

fn blur_v(src: &[u8], dst: &mut [u8], w: usize, h: usize, r: usize) {
    let div = (2 * r + 1) as u32;
    for y in 0..h {
        for x in 0..w {
            let mut sum = 0u32;
            for dy in -(r as isize)..=(r as isize) {
                let yi = (y as isize + dy).clamp(0, h as isize - 1) as usize;
                sum += src[yi * w + x] as u32;
            }
            dst[y * w + x] = (sum / div) as u8;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::glide::Spring;

    #[test]
    fn dual_bgra_recovers_transparent_alpha_and_xor_inverted_pixels() {
        let on_black = [
            0, 0, 0, 0, // transparent on black
            255, 255, 255, 0, // opaque white on black
            0, 0, 0, 0, // 50% black on black
            255, 255, 255, 0, // XOR inverted on black -> white
        ];
        let on_white = [
            255, 255, 255, 0, // transparent on white
            255, 255, 255, 0, // opaque white on white
            127, 127, 127, 0, // 50% black on white
            0, 0, 0, 0, // XOR inverted on white -> black
        ];
        let (light, dark) = decode_dual_bgra(&on_black, &on_white);
        let dark = dark.expect("inverted pixel should produce dark variant");
        assert_eq!(&light[0..4], &[0, 0, 0, 0]);
        assert_eq!(&light[4..8], &[255, 255, 255, 255]);
        assert_eq!(light[8..11], [0, 0, 0]);
        assert!((light[11] as i32 - 128).abs() <= 1);
        assert_eq!(&light[12..16], &[0, 0, 0, 255]);
        assert_eq!(&dark[12..16], &[255, 255, 255, 255]);
    }

    #[test]
    fn hotspot_stays_exact_under_lean_stretch_and_press() {
        let mut g = Glide::new(0.0, 0.0);
        g.lean = Spring::at(15.0);
        g.stretch = [Spring::at(0.35), Spring::at(-0.22)];
        g.press = Spring::at(0.84);
        let at = (123.5, 87.25);
        let hot = (14.0, 6.0);
        let t = cursor_transform(&g, at, 1.5, 2.0, hot);
        let mut pt = Point::from_xy(hot.0, hot.1);
        t.map_point(&mut pt);
        assert!((pt.x - at.0).abs() < 1e-4 && (pt.y - at.1).abs() < 1e-4, "mapped to {pt:?}");
    }

    #[test]
    fn reach_contains_every_drawn_pixel_of_captured_cursor_and_morph() {
        let mut pic = Pixmap::new(24, 30).unwrap();
        let mut pb = PathBuilder::new();
        pb.move_to(2.0, 2.0);
        pb.line_to(20.0, 18.0);
        pb.line_to(11.0, 19.0);
        pb.line_to(6.0, 27.0);
        pb.close();
        pic.fill_path(&pb.finish().unwrap(), &solid(Color::WHITE), FillRule::Winding, Transform::identity(), None);

        let mut win = WindowsCursors::default();
        win.set_for_test(ARROW, CapturedCursor::from_pixmap(pic, (2.0, 2.0), 1.0));

        for (scale, shadow, lean, stretch, drop_w) in [
            (1.0f32, false, 0.0, [0.0, 0.0], 0.0f64),
            (1.5, true, 18.0, [0.42, -0.3], 0.0),
            (2.5, true, -18.0, [-0.42, 0.42], 0.5),
            (3.0, true, 12.0, [0.3, 0.2], 1.0),
        ] {
            let mut g = Glide::new(0.0, 0.0);
            g.blend[ARROW].x = 1.0 - drop_w;
            g.blend[DROP].x = drop_w;
            g.lean = Spring::at(lean);
            g.stretch = stretch.map(Spring::at);
            let [x, y, x1, y1] = win.reach(&g, scale, shadow).unwrap();
            let mut out = Pixmap::new((x1 - x) as u32, (y1 - y) as u32).unwrap();
            assert!(win.draw(&mut out.as_mut(), &g, (-x as f32, -y as f32), scale, 0.0, shadow));
            let (w, h) = (out.width(), out.height());
            let seen = |px: u32, py: u32| out.pixel(px, py).unwrap().alpha() > 0;
            let cut = (0..w).any(|px| seen(px, 0) || seen(px, h - 1)) || (0..h).any(|py| seen(0, py) || seen(w - 1, py));
            assert!(!cut, "clipped at scale {scale} shadow {shadow} lean {lean} drop {drop_w}");
            assert!((0..w * h).any(|i| seen(i % w, i / w)), "drawn pixmap is empty");
        }
    }

    #[test]
    fn real_windows_cursors_capture_mips_and_morph_through_drop() {
        let mut win = WindowsCursors::default();
        win.capture_system();
        let arrow = win.slots[ARROW].as_ref().expect("Arrow should capture");
        let hand = win.slots[HAND].as_ref().expect("Hand should capture");
        assert!(arrow.mips.len() >= 2, "expected multiple mip sizes for Arrow");
        assert!(hand.mips.len() >= 2, "expected multiple mip sizes for Hand");

        // Render real aero_arrow -> DROP -> real aero_link morph strip for visual verification
        let steps: [(usize, f64, usize, f64); 9] = [
            (ARROW, 1.0, DROP, 0.0),
            (ARROW, 0.8, DROP, 0.2),
            (ARROW, 0.5, DROP, 0.5),
            (ARROW, 0.2, DROP, 0.8),
            (ARROW, 0.0, DROP, 1.0),
            (DROP, 0.8, HAND, 0.2),
            (DROP, 0.5, HAND, 0.5),
            (DROP, 0.2, HAND, 0.8),
            (DROP, 0.0, HAND, 1.0),
        ];
        let mut sheet = Pixmap::new(96 * steps.len() as u32, 110).unwrap();
        sheet.fill(rgba(36, 42, 54, 1.0));
        for (i, &(a, wa, b, wb)) in steps.iter().enumerate() {
            let mut g = Glide::new(0.0, 0.0);
            g.blend = [Spring::default(); SHAPES];
            g.blend[a].x = wa;
            g.blend[b].x = wb;
            assert!(win.draw(&mut sheet.as_mut(), &g, (44.0 + i as f32 * 96.0, 28.0), 2.0, 0.0, true));
        }
        sheet.save_png("target/win_real_morph.png").unwrap();
    }

    #[test]
    fn neutral_inversion_matches_aero_dark_rules() {
        // Pure white -> pure black, pure black -> pure white
        assert_eq!(invert_neutral_rgb(255, 255, 255), (0, 0, 0));
        assert_eq!(invert_neutral_rgb(0, 0, 0), (255, 255, 255));
        // Slightly tinted Aero black outline (chroma 15 <= 24) still inverts cleanly
        assert_eq!(invert_neutral_rgb(16, 2, 1), (239, 253, 254));
        // Saturated colour (chroma >= 80) is preserved
        assert_eq!(invert_neutral_rgb(20, 120, 230), (20, 120, 230));
        assert_eq!(invert_neutral_rgb(220, 30, 30), (220, 30, 30));

        // Premultiplied RGBA: alpha == 0 untouched, 50% white -> 50% black, 50% black -> 50% white
        let mut pic = Pixmap::new(3, 1).unwrap();
        pic.data_mut().copy_from_slice(&[
            0, 0, 0, 0, // transparent
            128, 128, 128, 128, // 50% white (premultiplied)
            0, 0, 0, 128, // 50% black (premultiplied)
        ]);
        invert_pixmap_neutral(&mut pic);
        assert_eq!(&pic.data()[0..4], &[0, 0, 0, 0]);
        assert_eq!(&pic.data()[4..8], &[0, 0, 0, 128]);
        assert_eq!(&pic.data()[8..12], &[128, 128, 128, 128]);
    }

    #[test]
    fn dark_scheme_and_foreign_cursor_detection() {
        let make_box = |fill: Color, border: Color| -> Pixmap {
            let mut pic = Pixmap::new(16, 16).unwrap();
            let rect = Rect::from_xywh(2.0, 2.0, 12.0, 12.0).unwrap();
            pic.fill_rect(rect, &solid(border), Transform::identity(), None);
            let inner = Rect::from_xywh(4.0, 4.0, 8.0, 8.0).unwrap();
            pic.fill_rect(inner, &solid(fill), Transform::identity(), None);
            pic
        };
        let light_box = make_box(Color::WHITE, Color::BLACK);
        let dark_box = make_box(Color::BLACK, Color::WHITE);

        let light_mip = Mip {
            frames: vec![Frame { light: light_box.clone(), dark: None, shadow: make_shadow(&light_box, 1.0) }],
            hot: (8.0, 8.0),
            px_per_design: 1.0,
            size_px: 32,
        };
        let dark_mip = Mip {
            frames: vec![Frame { light: dark_box.clone(), dark: None, shadow: make_shadow(&dark_box, 1.0) }],
            hot: (8.0, 8.0),
            px_per_design: 1.0,
            size_px: 32,
        };
        let xor_mip = Mip {
            frames: vec![Frame {
                light: light_box.clone(),
                dark: Some(dark_box.clone()),
                shadow: make_shadow(&light_box, 1.0),
            }],
            hot: (8.0, 8.0),
            px_per_design: 1.0,
            size_px: 32,
        };

        assert!(should_invert_foreign(&light_mip));
        assert!(!should_invert_foreign(&dark_mip));
        assert!(!should_invert_foreign(&xor_mip));

        let mut win = WindowsCursors::default();
        win.set_for_test(ARROW, CapturedCursor::from_pixmap(dark_box, (2.0, 2.0), 1.0));
        assert!(win.is_dark_scheme());
        win.set_for_test(ARROW, CapturedCursor::from_pixmap(light_box, (2.0, 2.0), 1.0));
        assert!(!win.is_dark_scheme());
    }

    #[test]
    #[ignore = "needs a browser"]
    fn real_browser_grab_cursors_invert_on_dark_scheme() {
        use windows_sys::Win32::System::LibraryLoader::*;
        let mut win = WindowsCursors::default();
        win.capture_system();
        let arrow = win.slots[ARROW].as_ref().expect("Arrow should capture");
        println!(
            "system arrow fill={:?} (luma={:.3}) border={:?} (luma={:.3}) dark_scheme={}",
            arrow.fill,
            color_luma(arrow.fill),
            arrow.border,
            color_luma(arrow.border),
            win.is_dark_scheme()
        );
        let path: Vec<u16> = std::env::var("GLIDE_BROWSER").unwrap().encode_utf16().chain([0]).collect();
        unsafe {
            let dll = LoadLibraryExW(path.as_ptr(), null_mut(), LOAD_LIBRARY_AS_DATAFILE | LOAD_LIBRARY_AS_IMAGE_RESOURCE);
            assert!(!dll.is_null());
            let mut tested = 0usize;
            for id in 1..=u16::MAX as usize {
                let h = LoadImageW(dll, id as _, IMAGE_CURSOR, 32, 32, 0);
                if h.is_null() {
                    continue;
                }
                if let Some(shape) = crate::sense::stranger(h)
                    && matches!(shape, crate::shape::OPEN | crate::shape::GRAB)
                {
                    let before = capture_handle(h, None).expect("capture raw foreign");
                    let will_invert = should_invert_foreign(&before);
                    win.capture_foreign(shape, h);
                    let after = win.slots[shape].as_ref().expect("slot filled");
                    println!(
                        "id={id} shape={shape} will_invert={will_invert} after_fill={:?} (luma={:.3}) after_border={:?} (luma={:.3})",
                        after.fill,
                        color_luma(after.fill),
                        after.border,
                        color_luma(after.border)
                    );
                    if win.is_dark_scheme() {
                        assert!(will_invert, "expected foreign hand {shape} to invert");
                        assert!(color_luma(after.fill) < 0.35, "expected dark fill after invert");
                        assert!(color_luma(after.border) > 0.65, "expected light border after invert");
                    }
                    tested += 1;
                }
                DestroyCursor(h);
            }
            assert!(tested >= 2, "expected OPEN and GRAB cursors from browser, got {tested}");
        }
    }
}
