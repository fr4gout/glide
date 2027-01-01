//! Click-through ARGB windows. The X server releases the cursor hide and destroys
//! all the windows together when this connection closes, even after SIGKILL.
use super::Result;
use crate::shape::*;
use tiny_skia::Pixmap;
use x11rb::connection::Connection;
use x11rb::protocol::randr;
use x11rb::protocol::render::{self, PictType};
use x11rb::protocol::shape::{self, SK, SO};
use x11rb::protocol::xfixes::{self, CursorNotifyMask, SelectionEventMask};
use x11rb::protocol::xinput::{self, Device, XIEventMask};
use x11rb::protocol::xproto::*;
use x11rb::rust_connection::RustConnection;
use x11rb::wrapper::ConnectionExt as _;
use x11rb::{CURRENT_TIME, NONE};

x11rb::atom_manager! {
    Atoms: AtomsCookie {
        _NET_WM_WINDOW_TYPE,
        _NET_WM_WINDOW_TYPE_DND,
        _NET_ACTIVE_WINDOW,
        _NET_WM_STATE,
        _NET_WM_STATE_FULLSCREEN,
    }
}

pub struct Display {
    pub conn: RustConnection,
    pub root: Window,
    atoms: Atoms,
    visual: Visualid,
    colormap: Colormap,
    pub selection: Atom,
}

impl Display {
    pub fn open() -> Result<Self> {
        let session = std::env::var("XDG_SESSION_TYPE").unwrap_or_default();
        if session.eq_ignore_ascii_case("wayland") || (session != "x11" && std::env::var_os("WAYLAND_DISPLAY").is_some()) {
            return Err("Glide needs a native X11 session. Wayland and XWayland are not supported.".into());
        }
        let (conn, index) = x11rb::connect(None)?;
        if conn.query_extension(b"XWAYLAND")?.reply()?.present {
            return Err("Glide needs a native X11 session. XWayland is not supported.".into());
        }
        let screen = &conn.setup().roots[index];
        let root = screen.root;
        if xfixes::query_version(&conn, 5, 0)?.reply()?.major_version < 4 {
            return Err("Glide needs XFixes 4 or later".into());
        }
        let version = shape::query_version(&conn)?.reply()?;
        if (version.major_version, version.minor_version) < (1, 1) {
            return Err("Glide needs Shape 1.1 for click-through windows".into());
        }
        xinput::xi_query_version(&conn, 2, 0)?.reply()?;
        let compositor = conn.intern_atom(false, format!("_NET_WM_CM_S{index}").as_bytes())?.reply()?.atom;
        let mask = SelectionEventMask::SET_SELECTION_OWNER
            | SelectionEventMask::SELECTION_WINDOW_DESTROY
            | SelectionEventMask::SELECTION_CLIENT_CLOSE;
        xfixes::select_selection_input(&conn, root, compositor, mask)?.check()?;
        if conn.get_selection_owner(compositor)?.reply()?.owner == NONE {
            return Err("Enable desktop compositing before running Glide (no X11 compositor found)".into());
        }
        let formats = render::query_pict_formats(&conn)?.reply()?;
        let visual = formats.screens[index]
            .depths
            .iter()
            .filter(|d| d.depth == 32)
            .flat_map(|d| &d.visuals)
            .find(|v| {
                formats.formats.iter().any(|f| {
                    let d = f.direct;
                    f.id == v.format
                        && f.type_ == PictType::DIRECT
                        && d.alpha_mask == 255
                        && (d.alpha_shift, d.red_shift, d.green_shift, d.blue_shift) == (24, 16, 8, 0)
                })
            })
            .ok_or("No ARGB32 visual for transparent windows")?
            .visual;
        let colormap = conn.generate_id()?;
        conn.create_colormap(ColormapAlloc::NONE, colormap, root, visual)?.check()?;
        let selection = conn.intern_atom(false, format!("_GLIDE_CURSOR_S{index}").as_bytes())?.reply()?.atom;
        let atoms = Atoms::new(&conn)?.reply()?;
        Ok(Self { conn, root, atoms, visual, colormap, selection })
    }

    /// Heuristic only. The user can override this on older accelerated servers.
    pub fn prefer_light(&self) -> Result<bool> {
        Ok(!self.conn.query_extension(b"DRI3")?.reply()?.present && !self.conn.query_extension(b"NV-GLX")?.reply()?.present)
    }

    pub fn refresh_rate(&self) -> Option<f64> {
        let c = &self.conn;
        let screen = randr::get_screen_resources_current(c, self.root).ok()?.reply().ok()?;
        screen
            .crtcs
            .iter()
            .filter_map(|&id| {
                let crtc = randr::get_crtc_info(c, id, screen.config_timestamp).ok()?.reply().ok()?;
                let mode = screen.modes.iter().find(|m| m.id == crtc.mode)?;
                let mut hz = f64::from(mode.dot_clock) / (f64::from(mode.htotal) * f64::from(mode.vtotal));
                if mode.mode_flags.contains(randr::ModeFlag::INTERLACE) {
                    hz *= 2.0;
                }
                if mode.mode_flags.contains(randr::ModeFlag::DOUBLE_SCAN) {
                    hz /= 2.0;
                }
                (24.0..=1000.0).contains(&hz).then_some(hz)
            })
            .reduce(f64::max)
    }

    pub fn listen(&self, cursor: &Layer) -> Result<()> {
        let c = &self.conn;
        if c.get_selection_owner(self.selection)?.reply()?.owner != NONE {
            return Err("Glide is already running on this screen".into());
        }
        c.set_selection_owner(cursor.window, self.selection, CURRENT_TIME)?.check()?;
        xfixes::select_cursor_input(c, self.root, CursorNotifyMask::DISPLAY_CURSOR)?.check()?;
        if let Ok(cookie) = randr::select_input(c, self.root, randr::NotifyMask::SCREEN_CHANGE | randr::NotifyMask::CRTC_CHANGE) {
            let _ = cookie.check();
        }
        let mouse = xinput::EventMask { deviceid: Device::ALL_MASTER.into(), mask: vec![XIEventMask::RAW_BUTTON_PRESS] };
        xinput::xi_select_events(c, self.root, &[mouse])?.check()?;
        Ok(())
    }

    pub fn fullscreen(&self) -> Result<bool> {
        let a = &self.atoms;
        let active = self.conn.get_property(false, self.root, a._NET_ACTIVE_WINDOW, AtomEnum::WINDOW, 0, 1)?.reply()?;
        let Some(window) = active.value32().and_then(|mut v| v.next()).filter(|&v| v != NONE) else { return Ok(false) };
        // The active window can close between the two requests.
        let state = self.conn.get_property(false, window, a._NET_WM_STATE, AtomEnum::ATOM, 0, 64)?.reply();
        Ok(state.as_ref().ok().and_then(|v| v.value32()).is_some_and(|mut v| v.any(|s| s == a._NET_WM_STATE_FULLSCREEN)))
    }

    /// Only sample the top-level window under the pointer. Reading the root
    /// would feed our own composited cursor back into the glass on each frame.
    pub fn sample(&self, window: Window, x: i32, y: i32, radius: i32) -> Option<Behind> {
        if window == NONE {
            return None;
        }
        // The window may move or disappear at any point. Leave the glass clear then.
        let geo = self.conn.get_geometry(window).ok()?.reply().ok()?;
        let left = i32::from(geo.x) + i32::from(geo.border_width);
        let top = i32::from(geo.y) + i32::from(geo.border_width);
        let (x0, y0) = ((x - radius).max(left), (y - radius).max(top));
        let w = (x + radius).min(left + i32::from(geo.width)) - x0;
        let h = (y + radius).min(top + i32::from(geo.height)) - y0;
        if w <= 0 || h <= 0 || !matches!(geo.depth, 24 | 32) {
            return None;
        }
        let image = self
            .conn
            .get_image(ImageFormat::Z_PIXMAP, window, (x0 - left) as i16, (y0 - top) as i16, w as u16, h as u16, u32::MAX)
            .ok()?
            .reply()
            .ok()?;
        if image.data.len() != (w * h * 4) as usize {
            return None;
        }
        let little = self.conn.setup().image_byte_order == ImageOrder::LSB_FIRST;
        let px =
            image.data.as_chunks::<4>().0.iter().map(|&b| if little { u32::from_le_bytes(b) } else { u32::from_be_bytes(b) }).collect();
        Some(Behind { x: x0, y: y0, w, h, px })
    }

    pub fn command(&self, command: u32) -> Result<()> {
        let owner = self.conn.get_selection_owner(self.selection)?.reply()?.owner;
        if owner == NONE {
            return Err("Glide is not running".into());
        }
        let msg = ClientMessageEvent::new(32, owner, self.selection, [command, 0, 0, 0, 0]);
        self.conn.send_event(false, owner, EventMask::NO_EVENT, msg)?.check()?;
        Ok(())
    }

    pub fn changed_cursor(&self, name: Atom) -> Result<Option<usize>> {
        if name == NONE {
            return self.cursor();
        }
        let name = self.conn.get_atom_name(name)?.reply()?.name;
        Ok(cursor_shape(&String::from_utf8_lossy(&name)))
    }

    pub fn cursor(&self) -> Result<Option<usize>> {
        // Some X servers allow cursor notifications but deny reading the
        // image (e.g. after the client that set the root cursor exits).
        let image = match xfixes::get_cursor_image_and_name(&self.conn)?.reply() {
            Ok(image) => image,
            Err(x11rb::errors::ReplyError::X11Error(e)) if e.error_kind == x11rb::protocol::ErrorKind::Access => return Ok(None),
            Err(e) => return Err(e.into()),
        };
        if image.cursor_image.iter().all(|p| p >> 24 == 0) {
            return Ok(None);
        }
        Ok(cursor_shape(&String::from_utf8_lossy(&image.name)))
    }

    pub fn hide_native(&self, hide: bool) -> Result<()> {
        if hide {
            xfixes::hide_cursor(&self.conn, self.root)?.check()?;
        } else {
            xfixes::show_cursor(&self.conn, self.root)?.check()?;
        }
        Ok(())
    }
}

fn cursor_shape(name: &str) -> Option<usize> {
    Some(match name {
        "" | "default" | "arrow" | "left_ptr" | "top_left_arrow" | "right_ptr" => ARROW,
        "pointer" | "hand" | "hand1" | "hand2" | "pointing_hand" => HAND,
        "text" | "xterm" | "ibeam" | "vertical-text" => TEXT,
        "wait" | "watch" | "progress" | "left_ptr_watch" | "busy" => LOADER,
        "ew-resize" | "e-resize" | "w-resize" | "col-resize" | "sb_h_double_arrow" | "size_hor" | "left_side" | "right_side" => RESIZE_WE,
        "ns-resize" | "n-resize" | "s-resize" | "row-resize" | "sb_v_double_arrow" | "size_ver" | "top_side" | "bottom_side" => RESIZE_NS,
        "nwse-resize" | "nw-resize" | "se-resize" | "top_left_corner" | "bottom_right_corner" | "size_fdiag" => RESIZE_NWSE,
        "nesw-resize" | "ne-resize" | "sw-resize" | "top_right_corner" | "bottom_left_corner" | "size_bdiag" => RESIZE_NESW,
        "move" | "fleur" | "all-scroll" | "size_all" => MOVE,
        "not-allowed" | "no-drop" | "forbidden" | "crossed_circle" => NO,
        "crosshair" | "cross" | "tcross" | "plus" => CROSS,
        "help" | "question_arrow" | "whats_this" => HELP,
        "up_arrow" | "center_ptr" => UP,
        "grab" | "openhand" | "open_hand" => OPEN,
        "grabbing" | "closedhand" | "closed_hand" => GRAB,
        "zoom-in" => ZOOM_IN,
        "zoom-out" => ZOOM_OUT,
        _ => return None,
    })
}

pub struct Layer {
    window: Window,
    gc: Gcontext,
    mapped: bool,
    position: Option<(i32, i32)>,
    size: (u32, u32),
}

impl Layer {
    pub fn new(d: &Display) -> Result<Self> {
        let c = &d.conn;
        let window = c.generate_id()?;
        let gc = c.generate_id()?;
        let attrs = CreateWindowAux::new().background_pixel(0).border_pixel(0).override_redirect(1).colormap(d.colormap);
        c.create_window(32, window, d.root, 0, 0, 1, 1, 0, WindowClass::INPUT_OUTPUT, d.visual, &attrs)?.check()?;
        shape::rectangles(c, SO::SET, SK::INPUT, ClipOrdering::UNSORTED, window, 0, 0, &[])?.check()?;
        c.change_property8(PropMode::REPLACE, window, AtomEnum::WM_NAME, AtomEnum::STRING, b"Glide")?;
        c.change_property32(PropMode::REPLACE, window, d.atoms._NET_WM_WINDOW_TYPE, AtomEnum::ATOM, &[d.atoms._NET_WM_WINDOW_TYPE_DND])?;
        c.create_gc(gc, window, &CreateGCAux::new())?.check()?;
        Ok(Self { window, gc, mapped: false, position: None, size: (1, 1) })
    }

    pub fn hide(&mut self, c: &RustConnection) -> Result<()> {
        if self.mapped {
            c.unmap_window(self.window)?;
            self.mapped = false;
        }
        Ok(())
    }

    /// A composited window retains its pixels while it moves. Resizing or
    /// restacking it for every mouse sample can force expensive compositor work.
    pub fn move_to(&mut self, c: &RustConnection, x: i32, y: i32) -> Result<()> {
        if self.position != Some((x, y)) {
            c.configure_window(self.window, &ConfigureWindowAux::new().x(x).y(y))?;
            self.position = Some((x, y));
        }
        Ok(())
    }

    pub fn raise(&self, c: &RustConnection) -> Result<()> {
        // Include unmapped effect windows so the next ripple is above the app.
        c.configure_window(self.window, &ConfigureWindowAux::new().stack_mode(StackMode::ABOVE))?;
        Ok(())
    }

    pub fn paint(&mut self, c: &RustConnection, x: i32, y: i32, mut pic: Pixmap) -> Result<()> {
        let (w, h) = (pic.width(), pic.height());
        if self.size != (w, h) {
            c.configure_window(self.window, &ConfigureWindowAux::new().x(x).y(y).width(w).height(h))?;
            self.position = Some((x, y));
            self.size = (w, h);
        } else {
            self.move_to(c, x, y)?;
        }
        if !self.mapped {
            c.map_window(self.window)?.check()?;
            self.mapped = true;
        }
        let little = c.setup().image_byte_order == ImageOrder::LSB_FIRST;
        for p in pic.data_mut().as_chunks_mut::<4>().0 {
            p.swap(0, 2);
            if !little {
                p.reverse();
            }
        }
        // Split large images on scanline boundaries, including on servers without BIG-REQUESTS.
        let stride = w as usize * 4;
        let rows = (usize::from(c.setup().maximum_request_length) * 4 - 24) / stride;
        if rows == 0 {
            return Err("Image too wide for the X server".into());
        }
        for (n, data) in pic.data().chunks(rows * stride).enumerate() {
            c.put_image(
                ImageFormat::Z_PIXMAP,
                self.window,
                self.gc,
                w as u16,
                (data.len() / stride) as u16,
                0,
                (n * rows) as i16,
                0,
                32,
                data,
            )?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn translates_xcursor_and_css_names() {
        assert_eq!(cursor_shape("left_ptr"), Some(ARROW));
        assert_eq!(cursor_shape("xterm"), Some(TEXT));
        assert_eq!(cursor_shape("pointer"), Some(HAND));
        assert_eq!(cursor_shape("bottom_left_corner"), Some(RESIZE_NESW));
        assert_eq!(cursor_shape("grab"), Some(OPEN));
        assert_eq!(cursor_shape("custom-tool"), None);
    }
}
