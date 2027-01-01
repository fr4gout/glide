//! Linux desktop integration. Motion, artwork and effects are shared with Windows.
mod x11;

use crate::fx::{self, Effects, Scene, Tag, TagInput};
use crate::glide::{Glide, Input, Shake, breath, feel};
use crate::settings::{self, get, is};
use crate::shape::{Artist, CONTRAST, GLASS, Look};
use std::time::{Duration, Instant};
use tiny_skia::Pixmap;
use x11::{Display, Layer};
use x11rb::connection::Connection;
use x11rb::protocol::Event;
use x11rb::protocol::xproto::{ConnectionExt, KeyButMask};

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

const FOCUS: u32 = 1;
const QUIT: u32 = 2;
const OPTIONS: &[usize] = &[
    settings::ON,
    settings::RENDER,
    settings::MATERIAL,
    settings::CONTRAST,
    settings::FEEL,
    settings::SIZE,
    settings::STRENGTH,
    settings::INSTANT,
    settings::BEND,
    settings::STRETCH,
    settings::TAIL,
    settings::CLICKS,
    settings::SHAKE,
    settings::SCROLL,
    settings::BREATHE,
    settings::DOT,
    settings::FOCUS,
];

pub fn main() -> Result<()> {
    settings::load();
    let args: Vec<_> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        None => run(Display::open()?),
        Some("--help" | "-h") => {
            println!(
                "Glide for X11 (requires a compositor)
  Glide                   Run until Ctrl+C or --quit
  Glide --check           Check the display without hiding the cursor
  Glide --auto-render     Show the renderer chosen by Auto
  Glide --status          Report whether Glide is running
  Glide --settings        List settings and their ranges
  Glide --set NAME VALUE  Save a setting and apply it live
  Glide --toggle          Enable or disable Glide
  Glide --focus           Start or stop the focus timer
  Glide --quit            Stop the running instance
  GlidePanel              Open the GTK settings window"
            );
            Ok(())
        }
        Some("--check") => {
            let d = Display::open()?;
            Layer::new(&d)?;
            println!("X11 ready: compositing, ARGB32, Shape, XFixes and XInput2 available.");
            let light = lightweight(get(settings::RENDER), d.prefer_light()?);
            let mode = if light { "Lightweight" } else { "Full" };
            println!("{mode} rendering, target {:.0} fps", frame_rate(d.refresh_rate(), light));
            Ok(())
        }
        Some("--auto-render") => {
            println!("{}", if Display::open()?.prefer_light()? { "Lightweight" } else { "Full" });
            Ok(())
        }
        Some("--status") => {
            let display = Display::open()?;
            let owner = display.conn.get_selection_owner(display.selection)?.reply()?.owner;
            let status = if owner == x11rb::NONE {
                "stopped"
            } else if is(settings::ON) {
                "running"
            } else {
                "paused"
            };
            println!("{status}");
            Ok(())
        }
        Some("--settings") => {
            for &key in OPTIONS {
                let (name, _, low, high) = settings::KEYS[key];
                println!("{name} {} {low} {high}", get(key));
            }
            Ok(())
        }
        Some("--set") if args.len() == 3 => {
            let &key = OPTIONS.iter().find(|&&i| settings::KEYS[i].0 == args[1]).ok_or("Unknown setting. See --settings")?;
            save(key, args[2].parse()?)
        }
        Some("--toggle") => save(settings::ON, 1 - get(settings::ON)),
        Some("--quit") => Display::open()?.command(QUIT),
        Some("--focus") => Display::open()?.command(FOCUS),
        _ => Err("Invalid arguments. See Glide --help".into()),
    }
}

fn save(key: usize, value: u32) -> Result<()> {
    let (_, _, low, high) = settings::KEYS[key];
    if !(low..=high).contains(&value) {
        return Err(format!("Expected a value in {low}..={high}").into());
    }
    settings::set(key, value);
    if !settings::load() || get(key) != value {
        return Err("Failed to save Glide settings".into());
    }
    Ok(())
}

fn lightweight(setting: u32, prefer_light: bool) -> bool {
    setting == 2 || (setting == 0 && prefer_light)
}

fn frame_rate(refresh: Option<f64>, light: bool) -> f64 {
    refresh.unwrap_or(120.0).clamp(30.0, if light { 60.0 } else { 360.0 })
}

/// A drag can already require a full desktop repaint on software compositors.
/// Hand off to the native cursor until release, without flickering on plain clicks.
#[derive(Default)]
struct Drag {
    start: Option<(i16, i16)>,
    dragging: bool,
}

impl Drag {
    fn update(&mut self, held: bool, x: i16, y: i16) -> bool {
        if !held {
            *self = Self::default();
        } else {
            let (a, b) = *self.start.get_or_insert((x, y));
            self.dragging |= x.abs_diff(a).max(y.abs_diff(b)) >= 4;
        }
        self.dragging
    }
}

fn run(d: Display) -> Result<()> {
    let c = &d.conn;
    let mut splashes = Layer::new(&d)?;
    let mut badge = Layer::new(&d)?;
    let mut cursor = Layer::new(&d)?;
    let mut dot = Layer::new(&d)?;
    d.listen(&cursor)?;
    let mut shape = d.cursor()?;
    let prefer_light = d.prefer_light()?;
    let mut refresh = d.refresh_rate();
    let mut drag = Drag::default();
    let mut cached = None;
    let mut under = None;
    let mut background = None;
    let mut sampled = -1.0;
    let mut next_frame = Instant::now();
    let mut artist = Artist::new();
    let mut g = Glide::new(0.0, 0.0);
    let mut tag = Tag::new(0.0, 0.0);
    let mut effects = Effects::default();
    let mut shake = Shake::default();
    let mut focus: Option<(f64, f64)> = None;
    let mut active = false;
    let mut fullscreen = false;
    let mut dark = false;
    let start = Instant::now();
    let (mut last, mut checked, mut stirred, mut drawn) = (0.0, -1.0, 0.0, -1.0);
    let mut seen = None;
    let mut modified = None;
    let config = settings::file();
    let mut screen = c.get_geometry(d.root)?.reply()?;

    loop {
        let frame = Instant::now();
        let now = (frame - start).as_secs_f64();
        let dt = now - last;
        last = now;
        let (mut clicked, mut wheel, mut changed) = (false, 0, None);
        while let Some(event) = c.poll_for_event()? {
            match event {
                Event::Error(error) => return Err(format!("X11 error: {error:?}").into()),
                Event::SelectionClear(_) => return Ok(()),
                Event::XfixesSelectionNotify(_) => return Err("The X11 compositor changed. Restart Glide.".into()),
                Event::RandrNotify(_) | Event::RandrScreenChangeNotify(_) => {
                    refresh = d.refresh_rate();
                    screen = c.get_geometry(d.root)?.reply()?;
                    seen = None;
                }
                Event::XfixesCursorNotify(e) => changed = Some(e.name),
                Event::XinputRawButtonPress(e) => match e.detail {
                    1..=3 => clicked = true,
                    4 => wheel += 120,
                    5 => wheel -= 120,
                    _ => {}
                },
                Event::ClientMessage(e) if e.type_ == d.selection && e.format == 32 => match e.data.as_data32()[0] {
                    QUIT => return Ok(()),
                    FOCUS => {
                        let duration = f64::from(get(settings::FOCUS)) * 60.0;
                        focus = if focus.is_none() { Some((now + duration, duration)) } else { None };
                        seen = None;
                    }
                    _ => {}
                },
                _ => {}
            }
        }
        if let Some(name) = changed {
            shape = d.changed_cursor(name)?;
        }
        if now - checked >= 0.2 {
            checked = now;
            fullscreen = d.fullscreen()?;
            let stamp = config.as_ref().and_then(|p| p.metadata().ok()?.modified().ok());
            if modified != stamp {
                modified = stamp;
                settings::load();
                seen = None;
                cached = None;
                background = None;
                sampled = -1.0;
                dark = false;
            }
        }
        let light = lightweight(get(settings::RENDER), prefer_light);
        let step = Duration::from_secs_f64(1.0 / frame_rate(refresh, light));
        let mouse = c.query_pointer(d.root)?.reply()?;
        let held = mouse.mask.intersects(KeyButMask::BUTTON1 | KeyButMask::BUTTON2 | KeyButMask::BUTTON3);
        let dragging = drag.update(held, mouse.root_x, mouse.root_y);
        let Some(shape) = shape.filter(|_| mouse.same_screen && is(settings::ON) && !fullscreen && !(light && dragging)) else {
            if active {
                d.hide_native(false)?;
                for layer in [&mut cursor, &mut badge, &mut splashes, &mut dot] {
                    layer.hide(c)?;
                }
                c.flush()?;
                effects.clear();
                background = None;
                cached = None;
                under = None;
                active = false;
            }
            std::thread::sleep(Duration::from_millis(if dragging { 8 } else { 30 }));
            continue;
        };
        let (x, y) = (f64::from(mouse.root_x), f64::from(mouse.root_y));
        let chosen = f64::from(get(settings::SIZE)) / 100.0;
        if !active {
            g = Glide::new(x, y);
            g.size.x = chosen;
            tag.jump(x, y);
            seen = None;
        }
        let raise = under != Some(mouse.child);
        if raise {
            under = Some(mouse.child);
            background = None;
            sampled = -1.0;
        }
        let state = Some((mouse.root_x, mouse.root_y, shape, held));
        let moved = raise || state != seen || clicked || wheel != 0;
        if moved {
            stirred = now;
        }
        seen = state;
        let resting = !moved && g.at_rest() && !effects.active() && tag.at_rest(g.x.x, g.y.x);
        let still = now - stirred;
        let breathing = !light && is(settings::BREATHE) && (2.0..62.0).contains(&still);
        let interval = if breathing { 0.045 } else { 0.25 };
        if resting && ((light && focus.is_none()) || now - drawn < interval) {
            std::thread::sleep(step.min(Duration::from_millis(8)));
            continue;
        }
        drawn = now;
        let material = if is(settings::CONTRAST) { CONTRAST } else { get(settings::MATERIAL) as usize };
        let strength = f64::from(get(settings::STRENGTH)) / 100.0;
        let feel =
            feel(get(settings::FEEL) as usize, material, !light && is(settings::STRETCH), if light { strength * 0.4 } else { strength });
        let shaking = is(settings::SHAKE) && shake.step(x, g.speed, now);
        let size = if shaking { (chosen * 3.1).min(4.0) } else { chosen };
        let input = Input { x, y, clicked, held, shape, scale: 1.0, calm: false, exact: is(settings::INSTANT), size, dark };
        let previous = (g.x.x, g.y.x);
        g.step(&input, &feel, dt);
        let scale = g.size.x as f32;
        let tip = (g.x.x as f32, g.y.x as f32);
        if clicked && is(settings::CLICKS) {
            effects.click(x, y, now);
        }
        if !light && held && is(settings::TAIL) && (previous.0 - g.x.x).hypot(previous.1 - g.y.x) > 0.5 {
            effects.drag(g.x.x + 4.0 * scale as f64, g.y.x + 6.0 * scale as f64, now);
        }
        if wheel != 0 && is(settings::SCROLL) {
            effects.scroll(wheel);
            if !light {
                g.scrolled(&feel);
            }
        }
        if focus.is_some_and(|(end, _)| now >= end) {
            effects.burst(tag.orb_at(1.0, scale), now);
            focus = None;
        }
        effects.step(now, dt, (g.x.x + 20.0 * scale as f64 + 13.0, g.y.x + 9.0 * scale as f64));
        tag.step(
            &TagInput {
                x: g.x.x,
                y: g.y.x,
                vx: g.x.v,
                parts: &[],
                calm: false,
                focus: focus.map(|(end, len)| (((end - now) / len) as f32, (end - now).ceil() as u32)),
                side: tip.0 + tag.reach() + 18.0 * scale > screen.width as f32,
                up: tip.1 + 20.0 * scale + 50.0 > screen.height as f32,
            },
            dt,
        );

        let bend = material == GLASS && is(settings::BEND);
        // XGetImage can synchronise the whole graphics pipeline. Never request
        // pixels during drags or in lightweight mode, and reuse recent samples.
        if !light && !held && now - sampled >= if bend { 1.0 / 30.0 } else { 0.1 } {
            let radius = if bend { (64.0 * scale).ceil() as i32 } else { 16 };
            background = d.sample(mouse.child, tip.0 as i32, tip.1 as i32, radius);
            sampled = now;
        }
        let behind = background.as_ref().filter(|_| !held);
        if let Some(b) = behind.and_then(|v| v.brightness(tip.0 as i32 - 6, tip.1 as i32 - 6, 12)) {
            dark = b < if dark { 140 } else { 115 };
        }
        let behind = behind.filter(|_| bend);
        for (layer, rect, draw_tag) in [(&mut splashes, effects.bounds(1.0), false), (&mut badge, tag.bounds(1.0, scale), true)] {
            // A pointer warp can spread the trail across several monitors.
            let Some(r) = rect.filter(|r| r.w * r.h <= 128_000.0 && r.w < 8192.0 && r.h < 8192.0) else {
                layer.hide(c)?;
                continue;
            };
            let mut pic = Pixmap::new(r.w as u32, r.h as u32).ok_or("Invalid effect size")?;
            let scene = Scene { material, tone: g.tone.x as f32, u: 1.0, c: scale, behind, corner: (r.x, r.y) };
            if draw_tag {
                tag.draw(&mut pic.as_mut(), &scene);
            } else {
                effects.draw(&mut pic.as_mut(), &scene, now);
            }
            layer.paint(c, r.x as i32, r.y as i32, pic)?;
        }
        // Keep the cursor bitmap on the X server in lightweight mode. A move
        // then costs one small ConfigureWindow request and no pixel upload.
        let key = (shape, material, size.to_bits());
        if let Some((_, dx, dy)) = cached.filter(|(old, _, _)| light && *old == key) {
            cursor.move_to(c, tip.0.round() as i32 + dx, tip.1.round() as i32 + dy)?;
        } else {
            let mut pose;
            let (model, scale, tip) = if light {
                pose = Glide::new(0.0, 0.0);
                pose.blend.fill(Default::default());
                pose.blend[shape].x = 1.0;
                (&pose, size as f32, (tip.0.round(), tip.1.round()))
            } else {
                (&g, scale, tip)
            };
            let swell = if breathing { breath(still) as f32 } else { 0.0 };
            let mut look = Look { material, scale: scale * (1.0 + swell), time: now as f32, behind, corner: (0.0, 0.0), shadow: true };
            let [l, t, r, b] = artist.reach(model, &look);
            look.corner = (tip.0.floor() + l as f32, tip.1.floor() + t as f32);
            let mut pic = Pixmap::new((r - l + 1) as u32, (b - t + 1) as u32).ok_or("Invalid cursor size")?;
            artist.draw(&mut pic.as_mut(), model, (tip.0 - look.corner.0, tip.1 - look.corner.1), &look);
            cursor.paint(c, look.corner.0 as i32, look.corner.1 as i32, pic)?;
            cached = light.then_some((key, l, t));
        }
        let opacity = fx::dot_strength((x - g.x.x).hypot(y - g.y.x) as f32);
        if is(settings::DOT) && opacity > 0.0 {
            let mut pic = Pixmap::new(25, 25).unwrap();
            fx::dot(&mut pic.as_mut(), 12.5, 12.5, 4.0 * scale.sqrt());
            for byte in pic.data_mut() {
                *byte = (*byte as f32 * opacity) as u8;
            }
            dot.paint(c, x as i32 - 12, y as i32 - 12, pic)?;
        } else {
            dot.hide(c)?;
        }
        if raise {
            for layer in [&splashes, &badge, &cursor, &dot] {
                layer.raise(c)?;
            }
        }
        if !active {
            d.hide_native(true)?;
            active = true;
        }
        c.flush()?;
        // Anchor to the previous deadline so scheduler jitter does not accumulate.
        if next_frame + step <= frame {
            next_frame = frame;
        }
        next_frame += step;
        std::thread::sleep(next_frame.saturating_duration_since(Instant::now()));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn refresh_and_mode_limits() {
        assert_eq!(frame_rate(Some(239.96), false), 239.96);
        assert_eq!(frame_rate(Some(239.96), true), 60.0);
        assert_eq!(frame_rate(None, false), 120.0);
        assert!(lightweight(0, true));
        assert!(!lightweight(0, false));
        assert!(!lightweight(1, true));
        assert!(lightweight(2, false));
    }

    #[test]
    fn native_drag_lasts_until_release() {
        let mut drag = Drag::default();
        assert!(!drag.update(true, 100, 100));
        assert!(!drag.update(true, 102, 99));
        assert!(drag.update(true, 100, 94));
        assert!(drag.update(true, 100, 100));
        assert!(!drag.update(false, 100, 100));
    }
}
