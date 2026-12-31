//! Native X11 only. The connection owns both the input-transparent overlay and
//! XFixes' hide request, so disconnecting releases both even after a crash.
use super::*;
use std::{
    collections::HashMap,
    env,
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};
use x11rb::{
    CURRENT_TIME, NONE,
    connection::Connection,
    protocol::{
        Event,
        shape::{ConnectionExt as _, SK, SO},
        xfixes::{ConnectionExt as _, CursorNotifyMask},
        xinput::{self, ConnectionExt as _, DeviceClassData, EventMask as XIEventMaskEntry, XIEventMask},
        xproto::*,
    },
    rust_connection::RustConnection,
    wrapper::ConnectionExt as _,
};

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

fn current_cursor(c: &RustConnection) -> Result<Option<usize>> {
    let image = c.xfixes_get_cursor_image_and_name()?.reply()?;
    // Applications can hide the pointer with an unnamed transparent ARGB cursor.
    Ok(image.cursor_image.iter().any(|pixel| pixel >> 24 != 0).then(|| cursor(&image.name)))
}

fn cursor(name: &[u8]) -> usize {
    match name {
        b"pointer" | b"hand1" | b"hand2" => HAND,
        b"text" | b"xterm" | b"ibeam" => TEXT,
        b"wait" | b"progress" | b"watch" => LOADER,
        b"move" | b"fleur" | b"all-scroll" => MOVE,
        b"grab" | b"openhand" => OPEN,
        b"grabbing" | b"closedhand" => GRAB,
        b"not-allowed" | b"no-drop" => NO,
        b"crosshair" | b"cross" => CROSS,
        b"help" | b"question_arrow" => HELP,
        b"zoom-in" => ZOOM_IN,
        b"zoom-out" => ZOOM_OUT,
        b"ew-resize" | b"col-resize" | b"e-resize" | b"w-resize" | b"sb_h_double_arrow" => RESIZE_WE,
        b"ns-resize" | b"row-resize" | b"n-resize" | b"s-resize" | b"sb_v_double_arrow" => RESIZE_NS,
        b"nwse-resize" | b"nw-resize" | b"se-resize" => RESIZE_NWSE,
        b"nesw-resize" | b"ne-resize" | b"sw-resize" => RESIZE_NESW,
        _ => ARROW,
    }
}

// Without a compositor, use a one-bit silhouette instead of a black rectangle.
fn silhouette(tile: &Tile) -> Vec<Rectangle> {
    let mut rects = Vec::new();
    for (y, row) in tile.rgba.chunks_exact(tile.w as usize * 4).enumerate() {
        let mut start = None;
        for (x, alpha) in row.chunks_exact(4).map(|p| p[3]).chain([0]).enumerate() {
            if alpha >= 80 {
                start.get_or_insert(x);
            } else if let Some(left) = start.take() {
                rects.push(Rectangle { x: left as i16, y: y as i16, width: (x - left) as u16, height: 1 });
            }
        }
    }
    rects
}

struct Overlay {
    window: Window,
    gc: Gcontext,
    buffer: x11rb::protocol::xproto::Pixmap,
    alpha: bool,
    depth: u8,
    mapped: bool,
}

impl Overlay {
    fn new(c: &RustConnection, screen: &Screen, composited: bool) -> Result<Self> {
        let depth = if composited { 32 } else { screen.root_depth };
        let visual = screen
            .allowed_depths
            .iter()
            .filter(|d| d.depth == depth)
            .flat_map(|d| &d.visuals)
            .find(|v| v.class == VisualClass::TRUE_COLOR && v.red_mask == 0xff0000 && v.green_mask == 0xff00 && v.blue_mask == 255)
            .ok_or("Glide needs a TrueColor X11 visual")?;
        if !c.setup().pixmap_formats.iter().any(|f| f.depth == depth && f.bits_per_pixel == 32) {
            return Err("Glide needs 32 bits per X11 pixel".into());
        }
        let (window, gc, buffer, cmap) = (c.generate_id()?, c.generate_id()?, c.generate_id()?, c.generate_id()?);
        c.create_colormap(ColormapAlloc::NONE, cmap, screen.root, visual.visual_id)?.check()?;
        c.create_pixmap(depth, buffer, screen.root, 768, 768)?.check()?;
        c.create_gc(gc, buffer, &CreateGCAux::new())?.check()?;
        let attrs = CreateWindowAux::new().background_pixmap(buffer).border_pixel(0).override_redirect(1).colormap(cmap);
        c.create_window(depth, window, screen.root, 0, 0, 1, 1, 0, WindowClass::INPUT_OUTPUT, visual.visual_id, &attrs)?.check()?;
        c.change_property8(PropMode::REPLACE, window, AtomEnum::WM_NAME, AtomEnum::STRING, b"Glide cursor")?;
        c.shape_rectangles(SO::SET, SK::INPUT, ClipOrdering::UNSORTED, window, 0, 0, &[])?.check()?;
        if !c.shape_get_rectangles(window, SK::INPUT)?.reply()?.rectangles.is_empty() {
            return Err("Could not make the cursor click-through".into());
        }
        Ok(Self { window, gc, buffer, alpha: composited, depth, mapped: false })
    }

    fn restore(&mut self, c: &RustConnection, root: Window) -> Result<()> {
        if self.mapped {
            c.unmap_window(self.window)?;
            c.xfixes_show_cursor(root)?.check()?;
            self.mapped = false;
        }
        Ok(())
    }

    fn paint(&mut self, c: &RustConnection, root: Window, mut tile: Tile) -> Result<()> {
        if !self.alpha {
            let rects = silhouette(&tile);
            if rects.is_empty() {
                return Err("Empty cursor mask".into());
            }
            c.shape_rectangles(SO::SET, SK::BOUNDING, ClipOrdering::UNSORTED, self.window, 0, 0, &rects)?;
        }
        let little = c.setup().image_byte_order == ImageOrder::LSB_FIRST;
        for px in tile.rgba.chunks_exact_mut(4) {
            let a = px[3] as u32;
            if !self.alpha && a != 0 {
                for v in &mut px[..3] {
                    *v = ((*v as u32 * 255) / a).min(255) as u8;
                }
            }
            px.swap(0, 2);
            if !little {
                px.reverse();
            }
        }
        let stride = 4 * tile.w as usize;
        let rows = 60000 / stride;
        for (n, block) in tile.rgba.chunks(stride * rows).enumerate() {
            c.put_image(
                ImageFormat::Z_PIXMAP,
                self.buffer,
                self.gc,
                tile.w,
                (block.len() / stride) as u16,
                0,
                (n * rows) as i16,
                0,
                self.depth,
                block,
            )?;
        }
        let cfg = ConfigureWindowAux::new().x(tile.x).y(tile.y).width(tile.w as u32).height(tile.h as u32).stack_mode(StackMode::ABOVE);
        c.configure_window(self.window, &cfg)?;
        c.clear_area(false, self.window, 0, 0, 0, 0)?;
        if !self.mapped {
            c.map_window(self.window)?.check()?;
            c.xfixes_hide_cursor(root)?.check()?;
            self.mapped = true;
        }
        c.flush()?;
        Ok(())
    }
}

struct Fullscreen {
    active: Atom,
    state: Atom,
    fullscreen: Atom,
}

impl Fullscreen {
    fn new(c: &RustConnection) -> Result<Self> {
        Ok(Self {
            active: c.intern_atom(false, b"_NET_ACTIVE_WINDOW")?.reply()?.atom,
            state: c.intern_atom(false, b"_NET_WM_STATE")?.reply()?.atom,
            fullscreen: c.intern_atom(false, b"_NET_WM_STATE_FULLSCREEN")?.reply()?.atom,
        })
    }

    fn active(&self, c: &RustConnection, root: Window) -> Result<bool> {
        let reply = c.get_property(false, root, self.active, AtomEnum::WINDOW, 0, 1)?.reply()?;
        let Some(window) = reply.value32().and_then(|mut v| v.next()).filter(|&w| w != NONE) else { return Ok(false) };
        // The active window may have closed between property requests.
        let state = c.get_property(false, window, self.state, AtomEnum::ATOM, 0, 256)?.reply_unchecked()?;
        Ok(state.is_some_and(|s| s.value32().is_some_and(|mut atoms| atoms.any(|a| a == self.fullscreen))))
    }
}

// Internal panel setting; strip it before passing the effect mask to Renderer.
const SCROLL_EFFECT: i32 = 1 << 13;

fn fixed(value: xinput::Fp3232) -> f64 {
    value.integral as f64 + value.frac as f64 / 4_294_967_296.0
}

#[derive(Default)]
struct PointerEvents {
    // Scroll axis increments, keyed by the source device and valuator index.
    scroll_axes: HashMap<(u16, usize), f64>,
    clicked: bool,
    wheel: f64,
    smooth: bool,
}

impl PointerEvents {
    fn subscribe(c: &RustConnection, root: Window) -> Result<Self> {
        let version = c.xinput_xi_query_version(2, 1)?.reply()?;
        if version.major_version < 2 {
            return Err("XI2 raw pointer events are unavailable".into());
        }
        let smooth = version.major_version > 2 || version.minor_version >= 1;
        let mut mask = XIEventMask::RAW_BUTTON_PRESS;
        if smooth {
            mask |= XIEventMask::RAW_MOTION;
        }
        // Raw events are passive observations, not grabs or synthetic input.
        // Listen only to master pointers to avoid a second copy from the source
        // device; never subscribe to raw key events.
        let mut masks = vec![XIEventMaskEntry { deviceid: u16::from(xinput::Device::ALL_MASTER), mask: vec![mask] }];
        if smooth {
            masks.push(XIEventMaskEntry {
                deviceid: u16::from(xinput::Device::ALL),
                mask: vec![XIEventMask::HIERARCHY | XIEventMask::DEVICE_CHANGED],
            });
        }
        c.xinput_xi_select_events(root, &masks)?.check()?;
        let mut events = Self { smooth, ..Self::default() };
        if smooth {
            // Raw clicks remain reliable even if querying scroll valuators
            // fails. In that case keep the compatibility button path.
            let _ = events.refresh(c);
        }
        Ok(events)
    }

    fn refresh(&mut self, c: &RustConnection) -> Result<()> {
        self.scroll_axes.clear();
        let reply = c.xinput_xi_query_device(xinput::Device::ALL)?.reply()?;
        for device in reply.infos {
            for class in &device.classes {
                let DeviceClassData::Scroll(axis) = &class.data else { continue };
                if axis.scroll_type != xinput::ScrollType::VERTICAL {
                    continue;
                }
                // XInput2.1 relative raw valuators supply unaccelerated deltas.
                // Absolute and unknown axes retain the legacy button fallback.
                let relative = device.classes.iter().any(|c| {
                    c.sourceid == class.sourceid
                        && matches!(&c.data, DeviceClassData::Valuator(v)
                            if v.number == axis.number && v.mode == xinput::ValuatorMode::RELATIVE)
                });
                let increment = fixed(axis.increment);
                if relative && increment.is_finite() && increment.abs() > f64::EPSILON {
                    self.scroll_axes.insert((class.sourceid, axis.number as usize), increment);
                }
            }
        }
        Ok(())
    }

    fn button(&mut self, event: &xinput::RawButtonPressEvent) {
        match event.detail {
            1..=3 => self.clicked = true,
            4 | 5 => {
                // A smooth-scroll axis may also emit a compatibility button;
                // count only the original event when the axis is supported.
                let emulated = u32::from(event.flags) & u32::from(xinput::PointerEventFlags::POINTER_EMULATED) != 0;
                let known_axis = self.scroll_axes.keys().any(|(source, _)| *source == event.sourceid);
                if !emulated || !known_axis {
                    self.wheel += if event.detail == 4 { 120.0 } else { -120.0 };
                }
            }
            // Horizontal wheel buttons do not drive the vertical bead.
            _ => {}
        }
    }

    fn motion(&mut self, event: &xinput::RawMotionEvent) {
        // XI2.1 marks the synthetic valuator counterpart of a legacy wheel
        // button. That button was already counted above.
        if u32::from(event.flags) & u32::from(xinput::PointerEventFlags::POINTER_EMULATED) != 0 {
            return;
        }
        let mut values = event.axisvalues_raw.iter();
        for (word, mask) in event.valuator_mask.iter().enumerate() {
            for bit in 0..32 {
                if mask & (1 << bit) == 0 {
                    continue;
                }
                let Some(value) = values.next() else { return };
                if let Some(increment) = self.scroll_axes.get(&(event.sourceid, word * 32 + bit)) {
                    // The renderer expects +120 for one notch upwards; the
                    // XI vertical scroll direction is positive downwards.
                    self.wheel -= 120.0 * fixed(*value) / increment;
                }
            }
        }
    }

    fn drain(&mut self, scroll_enabled: bool) -> (bool, i32) {
        let clicked = std::mem::take(&mut self.clicked);
        if !scroll_enabled {
            self.wheel = 0.0;
            return (clicked, 0);
        }
        // Preserve fractional movement between frames; cap bursts as the
        // shared effect already saturates its pull at one notch per frame.
        let wheel = self.wheel.round().clamp(-120.0, 120.0) as i32;
        if wheel != 0 {
            self.wheel = 0.0;
        }
        (clicked, wheel)
    }

    fn click(&self, observed: bool, buttons: u16, previous: u16) -> bool {
        // XI2.1 delivers raw presses even during grabs. Do not observe the
        // same press again on a later core polling frame: that would draw two
        // ripples for a single click. Keep polling for old/missing XI2 only.
        observed || (!self.smooth && buttons & !previous != 0)
    }

    fn reset(&mut self) {
        self.clicked = false;
        self.wheel = 0.0;
    }
}

type Controls = [i32; 5];

fn options() -> Result<(Controls, Option<mpsc::Receiver<Controls>>)> {
    let mut cfg = [0, 1, 125, 100, STRETCH | TRAIL | RIPPLES | FIND | BREATHE | SCROLL_EFFECT];
    let mut panel = None;
    for arg in env::args().skip(2) {
        match arg.as_str() {
            "--no-shake" => cfg[4] &= !FIND,
            "--panel" => {
                let (tx, rx) = mpsc::channel();
                thread::spawn(move || {
                    for line in io::stdin().lock().lines().map_while(std::result::Result::ok) {
                        let nums: std::result::Result<Vec<i32>, _> = line.split_whitespace().map(str::parse).collect();
                        let Some(values) = nums.ok().and_then(|v| v.try_into().ok()) else { break };
                        if tx.send(values).is_err() {
                            break;
                        }
                    }
                });
                cfg = rx.recv()?;
                panel = Some(rx);
            }
            _ => return Err(format!("Unknown X11 option: {arg}").into()),
        }
    }
    Ok((cfg, panel))
}

pub fn run() -> Result<()> {
    if env::var("XDG_SESSION_TYPE").as_deref() == Ok("wayland") || env::var_os("WAYLAND_DISPLAY").is_some() {
        return Err("Use the GNOME extension on Wayland. XWayland cannot replace the desktop cursor.".into());
    }
    let (mut config, panel) = options()?;
    let (c, index) = x11rb::connect(None)?;
    if c.query_extension(b"XWAYLAND")?.reply()?.present {
        return Err("A native X11 session is required".into());
    }
    let screen = &c.setup().roots[index];
    let root = screen.root;
    if c.xfixes_query_version(5, 0)?.reply()?.major_version < 4 {
        return Err("XFixes 4 or newer is required".into());
    }
    let shape = c.shape_query_version()?.reply()?;
    if (shape.major_version, shape.minor_version) < (1, 1) {
        return Err("Shape 1.1 or newer is required".into());
    }
    let manager = c.intern_atom(false, format!("_NET_WM_CM_S{index}").as_bytes())?.reply()?.atom;
    let selection = c.intern_atom(false, format!("_GLIDE_CURSOR_S{index}").as_bytes())?.reply()?.atom;
    if c.get_selection_owner(selection)?.reply()?.owner != NONE {
        return Err("Glide is already running".into());
    }
    let composited = c.get_selection_owner(manager)?.reply()?.owner != NONE;
    let mut overlay = Overlay::new(&c, screen, composited)?;
    c.set_selection_owner(overlay.window, selection, CURRENT_TIME)?.check()?;
    if c.get_selection_owner(selection)?.reply()?.owner != overlay.window {
        return Err("Another Glide instance is running".into());
    }
    c.xfixes_select_cursor_input(root, CursorNotifyMask::DISPLAY_CURSOR)?.check()?;
    let mut kind = current_cursor(&c)?;
    // Keep core polling as a fallback for older X servers; failure to observe
    // XI2 events must never disable the native pointer or block the desktop.
    let mut pointer = match PointerEvents::subscribe(&c, root) {
        Ok(events) => events,
        Err(error) => {
            eprintln!("Glide: raw pointer effects unavailable: {error}");
            PointerEvents::default()
        }
    };
    let start = Instant::now();
    let mut renderer = Renderer::new(0.0, 0.0, 0.0);
    let mut pressed = 0;
    let mut previous = [0; 15];
    let mut idle = false;
    let mut checked = 0;
    let fullscreen = Fullscreen::new(&c)?;
    let mut next_check = 0;
    let mut suspended = false;
    let (mut right, mut bottom) = (screen.width_in_pixels as i32, screen.height_in_pixels as i32);
    loop {
        let frame = Instant::now();
        let ms = (start.elapsed().as_millis() % 2_000_000_000) as i32;
        if let Some(rx) = &panel {
            match rx.try_recv() {
                Ok(values) => config = values,
                Err(mpsc::TryRecvError::Disconnected) => break,
                _ => {}
            }
        }
        let mut cursor_changed = false;
        while let Some(event) = c.poll_for_event()? {
            match event {
                Event::SelectionClear(_) => return Ok(()),
                Event::Error(e) => return Err(format!("X11 error: {e:?}").into()),
                Event::XfixesCursorNotify(_) => cursor_changed = true,
                Event::XinputRawButtonPress(e) => pointer.button(&e),
                Event::XinputRawMotion(e) => pointer.motion(&e),
                Event::XinputHierarchy(_) | Event::XinputDeviceChanged(_) if pointer.smooth => {
                    // Devices and their valuators may change when a mouse or
                    // touchpad is attached. On failure, legacy events remain.
                    let _ = pointer.refresh(&c);
                }
                _ => {}
            }
        }
        if cursor_changed {
            kind = current_cursor(&c)?;
        }
        if ms < checked || ms - checked >= 1000 {
            if (c.get_selection_owner(manager)?.reply()?.owner != NONE) != composited {
                return Err("Desktop compositor changed. Please restart Glide.".into());
            }
            let geometry = c.get_geometry(root)?.reply()?;
            (right, bottom) = (geometry.width as i32, geometry.height as i32);
            checked = ms;
        }
        if ms >= next_check || ms < previous[0] {
            suspended = fullscreen.active(&c, root)?;
            next_check = ms + 150;
        }
        let Some(kind) = kind.filter(|_| !suspended) else {
            pointer.reset();
            pressed = 0;
            overlay.restore(&c, root)?;
            idle = false;
            thread::sleep(Duration::from_millis(50));
            continue;
        };
        let p = c.query_pointer(root)?.reply()?;
        if !p.same_screen {
            return Err("Multiple independent X screens are unsupported".into());
        }
        let buttons = u16::from(p.mask) & 0x700;
        let [mut material, mode, size, strength, mut flags] = config;
        let (clicked, wheel) = pointer.drain(flags & SCROLL_EFFECT != 0);
        flags &= !SCROLL_EFFECT;
        if !composited && material == GLASS as i32 {
            material = METAL as i32;
        }
        if !overlay.mapped {
            flags |= RESET;
        }
        if buttons != 0 {
            flags |= HELD;
        }
        if pointer.click(clicked, buttons, pressed) {
            flags |= CLICK;
        }
        pressed = buttons;
        let req = [ms, p.root_x as i32, p.root_y as i32, right, bottom, kind as i32, material, mode, size, strength, flags, wheel, 0, 0, 0];
        if !idle
            || clicked
            || wheel != 0
            || req[1..] != previous[1..]
            || (flags & BREATHE != 0 && ms - previous[0] >= 80 && ms as f64 / 1000.0 - renderer.moved < 63.0)
            || ms < previous[0]
        {
            let tile = renderer.frame(req)?;
            idle = tile.idle;
            overlay.paint(&c, root, tile)?;
            previous = req;
        }
        thread::sleep(Duration::from_millis(if idle { 16 } else { 10 }).saturating_sub(frame.elapsed()));
    }
    overlay.restore(&c, root)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn raw_click_has_priority_over_core_poll_and_legacy_fallback_remains() {
        let modern = PointerEvents { smooth: true, ..Default::default() };
        assert!(modern.click(true, 0, 0)); // a very fast press/release
        assert!(modern.click(true, 0x100, 0)); // both observations on one frame
        assert!(!modern.click(false, 0x100, 0)); // no second ripple
        let legacy = PointerEvents::default();
        assert!(legacy.click(false, 0x100, 0)); // poll if XI2.1 is absent
        assert!(!legacy.click(false, 0x100, 0x100)); // held, not a new click
    }

    #[test]
    fn raw_click_and_scroll_capture_handles_short_pulses_and_disables_cleanly() {
        let mut pointer = PointerEvents::default();
        pointer.button(&xinput::RawButtonPressEvent { detail: 1, ..Default::default() });
        pointer.button(&xinput::RawButtonPressEvent { detail: 5, ..Default::default() });
        assert_eq!(pointer.drain(true), (true, -120));
        assert_eq!(pointer.drain(true), (false, 0));
        pointer.button(&xinput::RawButtonPressEvent { detail: 4, ..Default::default() });
        assert_eq!(pointer.drain(false), (false, 0));
        assert_eq!(pointer.drain(true), (false, 0));
    }

    #[test]
    fn smooth_scroll_uses_sparse_valuator_mask_and_skips_legacy_double_counting() {
        let mut pointer = PointerEvents::default();
        pointer.scroll_axes.insert((9, 35), 2.0);
        let motion = xinput::RawMotionEvent {
            sourceid: 9,
            valuator_mask: vec![2, 8],
            axisvalues_raw: vec![xinput::Fp3232 { integral: 30, frac: 0 }, xinput::Fp3232 { integral: 0, frac: 2_147_483_648 }],
            ..Default::default()
        };
        pointer.motion(&motion);
        assert_eq!(pointer.drain(true), (false, -30));
        let mut up = motion.clone();
        up.axisvalues_raw[1] = xinput::Fp3232 { integral: -1, frac: 2_147_483_648 };
        pointer.motion(&up);
        assert_eq!(pointer.drain(true), (false, 30));
        pointer.button(&xinput::RawButtonPressEvent {
            detail: 5,
            sourceid: 9,
            flags: xinput::PointerEventFlags::POINTER_EMULATED,
            ..Default::default()
        });
        assert_eq!(pointer.drain(true), (false, 0));
        pointer.button(&xinput::RawButtonPressEvent { detail: 4, sourceid: 9, ..Default::default() });
        assert_eq!(pointer.drain(true), (false, 120));
    }

    #[test]
    fn non_composited_mask_preserves_gaps_and_right_edge() {
        let tile = Tile { x: 0, y: 0, w: 4, h: 1, idle: true, rgba: [255, 0, 100, 255].into_iter().flat_map(|a| [0, 0, 0, a]).collect() };
        let r = silhouette(&tile);
        assert_eq!(r.len(), 2);
        assert_eq!((r[1].x, r[1].width), (2, 2));
    }
}
