//! Click-through windows to draw in, and a look at the screen behind them for the glass to bend.

use crate::shape::Behind;
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::Relaxed};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tiny_skia::{Color, PixmapMut};
use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::Graphics::Gdi::*;
use windows_sys::Win32::System::Threading::*;
use windows_sys::Win32::UI::Magnification::*;
use windows_sys::Win32::UI::WindowsAndMessaging::*;
use windows_sys::core::w;

pub fn to_bgra(data: &mut [u8]) {
    data.as_chunks_mut::<4>().0.iter_mut().for_each(|p| p.swap(0, 2));
}

pub unsafe fn dib(w: i32, h: i32) -> (HBITMAP, *mut u8) {
    unsafe {
        let mut info: BITMAPINFO = std::mem::zeroed();
        let size = size_of::<BITMAPINFOHEADER>() as u32;
        info.bmiHeader = BITMAPINFOHEADER { biSize: size, biWidth: w, biHeight: -h, biPlanes: 1, biBitCount: 32, ..std::mem::zeroed() };
        let mut bits = null_mut();
        let bitmap = CreateDIBSection(null_mut(), &info, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
        (bitmap, bits as *mut u8)
    }
}

/// A picture in memory that Windows can also draw into. Only ever grows, in steps.
struct Canvas {
    dc: HDC,
    bitmap: HBITMAP,
    bits: *mut u8,
    w: i32,
    h: i32,
}

impl Canvas {
    unsafe fn new() -> Self {
        Canvas { dc: unsafe { CreateCompatibleDC(null_mut()) }, bitmap: null_mut(), bits: null_mut(), w: 0, h: 0 }
    }

    unsafe fn fit(&mut self, w: i32, h: i32) -> bool {
        if w <= self.w && h <= self.h && w * h * 6 > self.w * self.h {
            return true;
        }
        let up = |n: i32| (n + 63) / 64 * 64;
        let (w, h) = (up(w), up(h));
        unsafe {
            let (bitmap, bits) = dib(w, h);
            if bitmap.is_null() {
                return false;
            }
            SelectObject(self.dc, bitmap);
            if !self.bitmap.is_null() {
                DeleteObject(self.bitmap);
            }
            (self.bitmap, self.bits, self.w, self.h) = (bitmap, bits, w, h);
        }
        true
    }
}

/// A click-through window that Windows blends over everything else.
pub struct Overlay {
    pub hwnd: HWND,
    canvas: Canvas,
    pub visible: bool,
    /// 0 to 255.
    pub opacity: u8,
}

impl Overlay {
    pub unsafe fn new(class: *const u16, title: *const u16, instance: HINSTANCE) -> Self {
        let style = WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE;
        unsafe {
            let hwnd = CreateWindowExW(style, class, title, WS_POPUP, 0, 0, 1, 1, null_mut(), null_mut(), instance, null());
            Overlay { hwnd, canvas: Canvas::new(), visible: false, opacity: 255 }
        }
    }

    /// Lets `draw` fill a clear picture `w` by `h`, then shows it with its corner at `x`, `y`.
    pub unsafe fn paint(&mut self, x: i32, y: i32, w: i32, h: i32, draw: impl FnOnce(&mut PixmapMut)) {
        unsafe {
            if w < 1 || h < 1 || !self.canvas.fit(w, h) {
                return;
            }
            GdiFlush();
            let wide = self.canvas.w;
            let data = std::slice::from_raw_parts_mut(self.canvas.bits, (wide * h * 4) as usize);
            let Some(mut pic) = PixmapMut::from_bytes(data, wide as u32, h as u32) else { return };
            pic.fill(Color::TRANSPARENT);
            draw(&mut pic);
            to_bgra(data);
            let (op, alpha) = (AC_SRC_OVER as u8, AC_SRC_ALPHA as u8);
            let blend = BLENDFUNCTION { BlendOp: op, BlendFlags: 0, SourceConstantAlpha: self.opacity, AlphaFormat: alpha };
            let (at, size, zero) = (POINT { x, y }, SIZE { cx: w, cy: h }, POINT { x: 0, y: 0 });
            UpdateLayeredWindow(self.hwnd, null_mut(), &at, &size, self.canvas.dc, &zero, 0, &blend, ULW_ALPHA);
            if !self.visible {
                ShowWindow(self.hwnd, SW_SHOWNOACTIVATE);
                self.visible = true;
            }
        }
    }

    pub unsafe fn hide(&mut self) {
        if self.visible {
            unsafe { ShowWindow(self.hwnd, SW_HIDE) };
            self.visible = false;
        }
    }

    /// Other apps keep raising themselves, so this has to be repeated.
    pub unsafe fn stay_on_top(&self) {
        if self.visible {
            unsafe { SetWindowPos(self.hwnd, HWND_TOPMOST, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE) };
        }
    }

    /// Keeps this window out of everything that reads the screen: us, screenshots and recordings.
    pub unsafe fn leave_out_of_captures(&self, out: bool) -> bool {
        unsafe { SetWindowDisplayAffinity(self.hwnd, if out { WDA_EXCLUDEFROMCAPTURE } else { WDA_NONE }) != 0 }
    }
}

#[derive(Clone, Copy, Default)]
struct Want {
    on: bool,
    moving: bool,
    /// Copy the screen as it is, instead of looking through our windows.
    bare: bool,
    pause: u32,
    area: (i32, i32, i32, i32),
    /// The part of the area that shows at this moment. The rest is only there for a mouse on the move.
    under: (i32, i32, i32, i32),
}

struct Shared {
    want: Mutex<Want>,
    /// A Windows event, so that the thread can wait for this and for window messages at once.
    asked: usize,
    shot: Mutex<Arc<Behind>>,
    /// The picture is without our own windows, although recorders can see them.
    clean: AtomicBool,
    /// The magnifier was asked and has never given a real picture on this computer.
    blind: AtomicBool,
    /// Goes up whenever what lies under the cursor is different.
    serial: AtomicU32,
}

/// Reads the screen around the cursor. A read takes about 10 ms, so it runs beside the animation.
/// Nothing is stored or sent anywhere: each picture replaces the last one in memory.
pub struct Eye(Arc<Shared>);

impl Eye {
    /// `ours` are the windows to look through. The last one is told when something changes under a still cursor.
    pub fn new(ours: [HWND; 4]) -> Self {
        let asked = unsafe { CreateEventW(null(), 0, 0, null()) } as usize;
        let shared = Arc::new(Shared {
            want: Default::default(),
            asked,
            shot: Default::default(),
            clean: AtomicBool::new(false),
            blind: AtomicBool::new(false),
            serial: AtomicU32::new(0),
        });
        // window handles may be used from any thread, but only numbers may travel there
        let (theirs, ours) = (shared.clone(), ours.map(|w| w as usize));
        let (ready, started) = std::sync::mpsc::channel();
        std::thread::spawn(move || unsafe {
            let ours = ours.map(|w| w as HWND);
            MagInitialize();
            _ = ready.send(());
            watch(&theirs, ours)
        });
        // the magnifier only gives pictures to the first thread that starts it, so nobody may go before
        _ = started.recv();
        Eye(shared)
    }

    /// `under` is the part of the area that shows at this moment: a still cursor only hears of changes in there.
    pub fn look(&self, area: (i32, i32, i32, i32), under: (i32, i32, i32, i32), moving: bool, pause: u32) {
        self.ask(Want { on: true, moving, bare: false, pause, area, under });
    }

    /// Without the magnifier, and so without its memory. Sees our own windows too, and Windows' own menus.
    pub fn look_bare(&self, area: (i32, i32, i32, i32), under: (i32, i32, i32, i32), moving: bool, pause: u32) {
        self.ask(Want { on: true, moving, bare: true, pause, area, under });
    }

    fn ask(&self, want: Want) {
        let was = std::mem::replace(&mut *self.0.want.lock().unwrap(), want);
        // a new area is read at once. The glass cannot wait for it, light and dark can
        if want.moving && (!was.moving || want.pause < 60 && want.area != was.area) || !was.on {
            unsafe { SetEvent(self.0.asked as HANDLE) };
        }
    }

    pub fn clean(&self) -> bool {
        self.0.clean.load(Relaxed)
    }

    pub fn blind(&self) -> bool {
        self.0.blind.load(Relaxed)
    }

    pub fn close(&self) {
        self.0.want.lock().unwrap().on = false;
    }

    pub fn latest(&self) -> Arc<Behind> {
        self.0.shot.lock().unwrap().clone()
    }

    pub fn serial(&self) -> u32 {
        self.0.serial.load(Relaxed)
    }
}

/// The widest area the magnifier can read: Windows' magnifier copies past the end of its picture of the
/// screen, and crashes us, when its block is larger than the main screen (2048 on a 1920 by 1080 one did).
pub fn most() -> i32 {
    let m = |i| unsafe { GetSystemMetrics(i) };
    m(SM_CXSCREEN).min(m(SM_CYSCREEN)) / 256 * 256
}

/// How large a magnifier it takes to read `size` pixels. Windows uses 15 to 30 MB for each one and never gives all
/// of it back, and a small one is no quicker. So there is a single one until a cursor does not fit in it.
pub fn block(size: i32) -> i32 {
    ((size + 255) / 256 * 256).max(512)
}

/// Cuts a span from `lo` to `hi` that is longer than `most` down to `most`, around `mid` where it can.
pub fn fit((lo, hi): (i32, i32), mid: i32, most: i32) -> (i32, i32) {
    if hi - lo <= most {
        return (lo, hi);
    }
    let lo = (mid - most / 2).clamp(lo, hi - most);
    (lo, lo + most)
}

/// What the magnifier saw last. It hands over its pictures through a function without any context.
static SEEN: Mutex<Option<Behind>> = Mutex::new(None);
/// The piece to keep of it: x, y, width, height. The rest is never copied.
static PIECE: Mutex<[usize; 4]> = Mutex::new([0; 4]);

#[rustfmt::skip]
unsafe extern "system" fn seen(
    _: HWND, from: *mut core::ffi::c_void, head: MAGIMAGEHEADER, _: *mut core::ffi::c_void, _: MAGIMAGEHEADER, _: RECT, _: RECT, _: HRGN,
) -> i32 {
    let (w, h, wide) = (head.width as usize, head.height as usize, head.stride as usize);
    let [x, y, pw, ph] = *PIECE.lock().unwrap();
    if !from.is_null() && x + pw <= w && y + ph <= h && wide >= w * 4 && head.offset as usize + wide * h <= head.cbSize {
        // SAFETY: the header says how large the picture is, and that was just checked
        let bytes = unsafe { std::slice::from_raw_parts((from as *const u8).add(head.offset as usize), wide * h) };
        let row = |r: &[u8]| r[x * 4..(x + pw) * 4].as_chunks::<4>().0.iter().map(|p| u32::from_le_bytes(*p) & 0xFFFFFF).collect::<Vec<_>>();
        let px = bytes.chunks(wide).skip(y).take(ph).flat_map(row).collect();
        *SEEN.lock().unwrap() = Some(Behind { x: 0, y: 0, w: pw as i32, h: ph as i32, px });
    }
    1
}

/// Windows' magnifier control, never shown. It is the only way to read the screen without our own
/// windows while screenshots and recordings still see them.
/// ponytail: its picture callback is marked as old by Microsoft. If it ever goes away we are back to
/// hiding from recordings while the glass bends; Windows.Graphics.Capture would be the next thing to try.
struct Lens {
    hwnd: HWND,
    side: i32,
    /// The last picture, with its corner measured from the block it was cut from, and where that block was.
    last: (Behind, (i32, i32)),
}

/// Asked twice within one frame of the screen, the magnifier gives its last picture again, although that was of another
/// place. Then both are the same wherever they overlap. In an even area that says nothing, and does no harm either.
fn is_old(new: &Behind, last: &Behind) -> bool {
    let (x, y) = (new.x.max(last.x), new.y.max(last.y));
    let (x1, y1) = ((new.x + new.w).min(last.x + last.w), (new.y + new.h).min(last.y + last.h));
    if x1 <= x || y1 <= y {
        return false;
    }
    let row = |b: &Behind, line: i32| {
        let from = ((line - b.y) * b.w + x - b.x) as usize;
        from..from + (x1 - x) as usize
    };
    let first = new.px[row(new, y).start];
    (y..y1).all(|n| new.px[row(new, n)] == last.px[row(last, n)]) && (y..y1).any(|n| new.px[row(new, n)].iter().any(|p| *p != first))
}

unsafe fn magnifier(mut ours: [HWND; 4], side: i32) -> Option<Lens> {
    unsafe {
        let style = WS_EX_LAYERED | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE;
        let host = CreateWindowExW(style, w!("Static"), null(), WS_POPUP, 0, 0, side, side, null_mut(), null_mut(), null_mut(), null());
        SetLayeredWindowAttributes(host, 0, 255, LWA_ALPHA);
        let lens =
            CreateWindowExW(0, w!("Magnifier"), null(), WS_CHILD | WS_VISIBLE, 0, 0, side, side, host, null_mut(), null_mut(), null());
        let ready = !lens.is_null()
            && MagSetImageScalingCallback(lens, Some(seen)) != 0
            && MagSetWindowFilterList(lens, MW_FILTERMODE_EXCLUDE, ours.len() as i32, ours.as_mut_ptr()) != 0;
        if !ready {
            DestroyWindow(host); // takes the lens with it
        }
        ready.then_some(Lens { hwnd: lens, side, last: Default::default() })
    }
}

/// Pumps window messages for up to `pause` milliseconds, or until the event is set.
unsafe fn rest(asked: HANDLE, pause: u32) {
    unsafe {
        MsgWaitForMultipleObjects(1, &asked, 0, pause, QS_ALLINPUT);
        let mut msg: MSG = std::mem::zeroed();
        while PeekMessageW(&mut msg, null_mut(), 0, 0, PM_REMOVE) != 0 {
            DispatchMessageW(&msg);
        }
    }
}

unsafe fn watch(s: &Shared, ours: [HWND; 4]) {
    unsafe {
        let mut lenses = vec![]; // none before glass has to bend something: the first one takes over 10 MB
        let mut canvas = Canvas::new();
        let (mut last, mut under, mut missed) = (Arc::new(Behind::default()), Default::default(), false);
        let mut retry = Instant::now();
        let mut trusted = false;
        loop {
            let want = *s.want.lock().unwrap();
            if !want.on {
                rest(s.asked as HANDLE, INFINITE);
                continue;
            }
            let Some(area) = on_desktop(want.area) else {
                rest(s.asked as HANDLE, 120);
                continue;
            };
            let shot = if want.bare {
                grab(&mut canvas, area)
            } else {
                let clear = if Instant::now() >= retry { look_through(&mut lenses, ours, area) } else { None };
                let clear = clear.filter(|shot| believable(shot, &mut trusted));
                if clear.is_none() && Instant::now() >= retry {
                    retry = Instant::now() + Duration::from_secs(3);
                }
                s.clean.store(clear.is_some(), Relaxed);
                s.blind.store(!trusted, Relaxed);
                clear.unwrap_or_else(|| grab(&mut canvas, area))
            };
            let same;
            (same, missed) = no_news(&shot, &last, want.under, want.under != under, missed);
            (last, under) = (Arc::new(shot), want.under);
            *s.shot.lock().unwrap() = last.clone();
            if !same {
                s.serial.fetch_add(1, Relaxed);
                if !want.moving {
                    PostMessageW(ours[3], WM_NULL, 0, 0); // something changed under a still cursor
                }
            }
            // at rest, look now and then, and more often while something moves behind the glass
            let pause = if want.moving {
                want.pause
            } else if same {
                120
            } else {
                33
            };
            rest(s.asked as HANDLE, pause);
        }
    }
}

/// Stays on the desktop: outside it there is only black.
unsafe fn on_desktop((x, y, w, h): (i32, i32, i32, i32)) -> Option<(i32, i32, i32, i32)> {
    let m = |i| unsafe { GetSystemMetrics(i) };
    let (left, top) = (m(SM_XVIRTUALSCREEN), m(SM_YVIRTUALSCREEN));
    let (right, bottom) = (left + m(SM_CXVIRTUALSCREEN), top + m(SM_CYVIRTUALSCREEN));
    let (x1, y1) = ((x + w).min(right), (y + h).min(bottom));
    let (x, y) = (x.max(left), y.max(top));
    (x1 - x > 1 && y1 - y > 1).then_some((x, y, x1 - x, y1 - y))
}

/// Whether a picture shows all of an area that is on the desktop.
pub fn covers(shot: &Behind, area: (i32, i32, i32, i32)) -> bool {
    unsafe { on_desktop(area) }
        .is_some_and(|(x, y, w, h)| shot.x <= x && shot.y <= y && shot.x + shot.w >= x + w && shot.y + shot.h >= y + h)
}

/// Whether a still cursor can stay as it is drawn. What changed beside it is `missed` then, and told once it has `moved`:
/// it may have been drawn at its new place from a picture that was just being replaced.
fn no_news(shot: &Behind, last: &Behind, under: (i32, i32, i32, i32), moved: bool, missed: bool) -> (bool, bool) {
    let same = alike(shot, last, under) && !(moved && missed);
    (same, same && (missed || shot != last))
}

/// Whether two pictures show the same in a part of the screen.
fn alike(a: &Behind, b: &Behind, (x, y, w, h): (i32, i32, i32, i32)) -> bool {
    // the piece of it that a picture has: left, top, right, bottom
    let piece = |s: &Behind| (x.max(s.x), y.max(s.y), (x + w).min(s.x + s.w), (y + h).min(s.y + s.h));
    let (x0, y0, x1, y1) = piece(a);
    let row = |s: &Behind, line: i32| {
        let from = ((line - s.y) * s.w + x0 - s.x) as usize;
        from..from + (x1 - x0) as usize
    };
    piece(a) == piece(b) && (x1 <= x0 || (y0..y1).all(|n| a.px[row(a, n)] == b.px[row(b, n)]))
}

/// Some graphics drivers only ever give the magnifier black pictures. So black means nothing until
/// it has shown something else once; after that it is a black screen.
fn believable(shot: &Behind, trusted: &mut bool) -> bool {
    *trusted = *trusted || shot.px.iter().any(|p| p & 0xF8F8F8 != 0);
    *trusted
}

/// Always reads a block as large as the lens and cuts the wanted piece out of it: Windows crashes when
/// a magnifier is resized while it works, so there is one for each size that was ever needed.
unsafe fn look_through(lenses: &mut Vec<Lens>, mut ours: [HWND; 4], (x, y, w, h): (i32, i32, i32, i32)) -> Option<Behind> {
    let m = |i| unsafe { GetSystemMetrics(i) };
    let (left, top, wide, tall) = (m(SM_XVIRTUALSCREEN), m(SM_YVIRTUALSCREEN), m(SM_CXVIRTUALSCREEN), m(SM_CYVIRTUALSCREEN));
    unsafe {
        let side = block(w.max(h)).min(most());
        // the app asks for no more than this, so it is only a guard
        if w.max(h) > side {
            return None;
        }
        if !lenses.iter().any(|l| l.side == side) {
            lenses.push(magnifier(ours, side)?);
        }
        let lens = lenses.iter_mut().find(|l| l.side == side)?;
        // slide the block so that it stays on the desktop
        let (bx, by) = (x.min(left + wide - side).max(left), y.min(top + tall - side).max(top));
        *PIECE.lock().unwrap() = [x - bx, y - by, w, h].map(|v| v as usize);
        // hiding the normal cursor makes Windows forget this list, so say it every time
        MagSetWindowFilterList(lens.hwnd, MW_FILTERMODE_EXCLUDE, ours.len() as i32, ours.as_mut_ptr());
        let mut tries = 0;
        let shot = loop {
            *SEEN.lock().unwrap() = None;
            MagSetWindowSource(lens.hwnd, RECT { left: bx, top: by, right: bx + side, bottom: by + side });
            let shot = Behind { x: x - bx, y: y - by, ..SEEN.lock().unwrap().take()? };
            tries += 1;
            // the next one is new. More than that only in case some screen is even faster
            if tries == 3 || lens.last.1 == (bx, by) || !is_old(&shot, &lens.last.0) {
                break shot;
            }
        };
        let px = shot.px.clone();
        lens.last = (shot, (bx, by));
        Some(Behind { x, y, w, h, px })
    }
}

unsafe fn grab(canvas: &mut Canvas, (x, y, w, h): (i32, i32, i32, i32)) -> Behind {
    unsafe {
        if !canvas.fit(w, h) {
            return Behind::default();
        }
        let screen = GetDC(null_mut());
        let ok = BitBlt(canvas.dc, 0, 0, w, h, screen, x, y, SRCCOPY) != 0;
        ReleaseDC(null_mut(), screen);
        GdiFlush();
        if !ok {
            return Behind::default();
        }
        let all = std::slice::from_raw_parts(canvas.bits as *const u32, (canvas.w * h) as usize);
        let px = all.chunks(canvas.w as usize).flat_map(|row| &row[..w as usize]).map(|p| p & 0xFFFFFF).collect();
        Behind { x, y, w, h, px }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows_sys::Win32::UI::HiDpi::*;

    /// Needs a real screen: `cargo test --release -- --ignored recordings`. Shows a red square for a moment.
    /// One test for everything, because Windows gives magnifier pictures to one thread per program.
    #[test]
    #[ignore]
    fn recordings_see_us_but_the_glass_does_not() {
        unsafe {
            // like the app, or Windows shows a scaled screen and the sizes below mean something else
            SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
            let mut ours = [0; 4].map(|_| Overlay::new(w!("Static"), null(), null_mut()));
            let eye = Eye::new([ours[0].hwnd, ours[1].hwnd, ours[2].hwnd, ours[3].hwnd]);
            assert_ne!(MagInitialize(), 0); // like the app: after the eye, never before
            looking_around_wildly_is_safe(&eye);
            wider_than_the_screen_is_safe(&eye);
            a_new_area_is_read_at_once(&eye);
            every_picture_is_of_the_place_it_names(&eye);
            a_change_beside_the_cursor_is_kept_but_wakes_nobody(&eye);
            assert_ne!(MagShowSystemCursor(0), 0);
            assert_ne!(MagShowSystemCursor(1), 0);
            let (x, y, n) = (300, 300, 200);
            ours[2].paint(x, y, n, n, |p| p.fill(Color::from_rgba8(255, 0, 0, 255)));
            std::thread::sleep(Duration::from_millis(200));
            let red = |b: &Behind| b.px.iter().filter(|p| **p == 0xFF0000).count();
            let start = Instant::now();
            while start.elapsed() < Duration::from_secs(2) {
                let all = (x - 50, y - 50, n + 100, n + 100);
                eye.look(all, all, true, 4);
                std::thread::sleep(Duration::from_millis(5));
            }
            let glass = eye.latest();
            let recorder = grab(&mut Canvas::new(), (x, y, n, n));
            println!("glass sees {} red pixels of {}, a recorder {}", red(&glass), glass.px.len(), red(&recorder));
            assert!(eye.clean());
            assert_eq!((glass.w, glass.h), (n + 100, n + 100));
            assert!(red(&glass) < 400);
            // the piece cut out has to be the right one: compare what is above the square
            let above = grab(&mut Canvas::new(), (x - 50, y - 50, n + 100, 40));
            let same = glass.px.iter().zip(&above.px).filter(|(a, b)| a == b).count();
            println!("{same} of {} pixels above it match", above.px.len());
            assert!(same * 10 > above.px.len() * 9);
            assert_eq!(red(&recorder), (n * n) as usize);
        }
    }

    #[test]
    fn only_a_large_cursor_needs_a_larger_magnifier() {
        assert_eq!([0, 200, 512, 513, 900].map(block), [512, 512, 512, 768, 1024]);
    }

    /// A fast mouse across two screens asks for an area wider than the main screen, which once crashed
    /// Windows' magnifier.
    fn wider_than_the_screen_is_safe(eye: &Eye) {
        let (left, wide) = unsafe { (GetSystemMetrics(SM_XVIRTUALSCREEN), GetSystemMetrics(SM_CXVIRTUALSCREEN)) };
        let widths = (1000..wide).step_by(200);
        let too_wide = widths.clone().any(|w| (w + 255) / 256 * 256 > most());
        for w in widths {
            eye.look((left, 100, w, 200), (left, 100, w, 200), true, 4);
            // each one has to be read before the next, or the dangerous sizes could be skipped
            let start = Instant::now();
            while eye.latest().w != w && start.elapsed() < Duration::from_secs(2) {
                std::thread::sleep(Duration::from_millis(5));
            }
            assert_eq!(eye.latest().w, w);
        }
        if too_wide {
            assert!(!eye.clean(), "areas the magnifier cannot take are read the slower way");
        }
        // back to a normal area, which the magnifier takes again after its pause
        eye.look((left + 100, 100, 200, 200), (left + 100, 100, 200, 200), true, 4);
        let start = Instant::now();
        while !eye.clean() && start.elapsed() < Duration::from_secs(5) {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(eye.clean());
    }

    /// However long it would wait otherwise, or the glass shows the place the cursor came from.
    fn a_new_area_is_read_at_once(eye: &Eye) {
        let mut took: Vec<u128> = (0..15)
            .map(|n| {
                let x = 200 + n * 16;
                // long enough for it to have read the last one and gone to sleep
                std::thread::sleep(Duration::from_millis(40));
                let start = Instant::now();
                eye.look((x, 200, 200, 200), (x, 200, 200, 200), true, 59);
                while eye.latest().x != x && start.elapsed() < Duration::from_secs(1) {
                    std::thread::sleep(Duration::from_millis(1));
                }
                start.elapsed().as_millis()
            })
            .collect();
        took.sort();
        println!("a new area is there after {} ms, at worst {}", took[7], took[14]);
        assert!(took[7] < 16, "{took:?}");
    }

    /// The glass jumps about when it is given the picture of another place (#30).
    fn every_picture_is_of_the_place_it_names(eye: &Eye) {
        // every place has a colour of its own: x in red and blue, y in green
        let mut paper = unsafe { Overlay::new(w!("Static"), null(), null_mut()) };
        unsafe {
            paper.paint(0, 0, 1400, 500, |p| {
                let wide = p.width() as usize;
                for (i, c) in p.pixels_mut().iter_mut().enumerate() {
                    let (x, y) = (i % wide, i / wide);
                    let [r, g, b] = [x / 16 * 2, y / 16 * 4, x % 16 * 16].map(|v| v as u8);
                    *c = tiny_skia::PremultipliedColorU8::from_rgba(r, g, b, 255).unwrap();
                }
            });
        }
        std::thread::sleep(Duration::from_millis(200));
        let (mut wrong, mut seen, mut serial) = (0, 0, eye.serial());
        // at the pace of a screen with 144 Hz, from a slow cursor to a fast one
        for (n, speed) in (0..600).map(|n| (n, [1.5f32, 4.0, 16.0][n as usize / 200])) {
            let x = 100 + ((n % 200) as f32 * speed % 1000.0) as i32 / 16 * 16;
            eye.look((x, 96, 208, 208), (x, 96, 208, 208), true, 16);
            std::thread::sleep(Duration::from_millis(7));
            if std::mem::replace(&mut serial, eye.serial()) != serial {
                let shot = eye.latest();
                let p = shot.px[0];
                let is = ((p >> 16 & 255) / 2 * 16 + (p & 255) / 16) as i32;
                (seen, wrong) = (seen + 1, wrong + ((is - shot.x).abs() > 1) as u32);
            }
        }
        unsafe { paper.hide() };
        println!("{wrong} of {seen} pictures were of another place");
        assert!(seen > 50 && wrong * 100 <= seen, "the glass would jump");
    }

    /// A video beside a still cursor is no reason to draw it again, but the picture has to be there when the mouse moves on.
    fn a_change_beside_the_cursor_is_kept_but_wakes_nobody(eye: &Eye) {
        // one sheet beside the cursor and one under it, each in a grey of its own
        let mut sheets = [0; 2].map(|_| unsafe { Overlay::new(w!("Static"), null(), null_mut()) });
        let mut told = |greys: [u8; 2]| {
            let serial = eye.serial();
            for (n, v) in greys.into_iter().enumerate() {
                unsafe { sheets[n].paint(200 + 100 * n as i32, 200, 100, 200, |p| p.fill(Color::from_rgba8(v, v, v, 255))) };
            }
            eye.look((200, 200, 200, 200), (300, 200, 100, 200), false, 16);
            std::thread::sleep(Duration::from_millis(400));
            let shot = eye.latest();
            assert_eq!([shot.px[0], shot.px[199]].map(|p| p as u8), greys, "the picture is an old one");
            eye.serial() != serial
        };
        told([0, 0]);
        assert!(!told([90, 0]) && !told([180, 0]), "a change beside the cursor");
        assert!(told([180, 90]), "a change under it");
        sheets.iter_mut().for_each(|s| unsafe { s.hide() });
    }

    #[test]
    fn a_picture_of_another_place_is_noticed() {
        let of = |x: i32, y: i32, w: i32, place: i32| {
            let px = (0..w * 20).map(|i| ((x + i % w + place) * 7 + (y + i / w) * 1000) as u32).collect();
            Behind { x, y, w, h: 20, px }
        };
        assert!(is_old(&of(0, 0, 30, 0), &of(0, 0, 30, 0)));
        assert!(is_old(&of(4, 2, 30, 0), &of(0, 0, 50, 0)), "also when another piece is cut out of it");
        assert!(!is_old(&of(0, 0, 30, 16), &of(0, 0, 30, 0)));
        assert!(!is_old(&of(40, 0, 30, 0), &of(0, 0, 30, 0)), "nothing to compare");
        let even = || Behind { x: 0, y: 0, w: 9, h: 9, px: vec![5; 81] };
        assert!(!is_old(&even(), &even()));
        assert!(!is_old(&even(), &Behind::default()));
    }

    /// A video beside a still cursor must not keep it busy, and one under it must.
    #[test]
    fn only_a_change_in_its_part_makes_two_pictures_differ() {
        // 30 by 20 pixels of the screen from x, y on, one of them lit
        let of = |x: i32, y: i32, lit: (i32, i32)| {
            let px = (0..600).map(|i| ((x + i % 30, y + i / 30) == lit) as u32).collect();
            Behind { x, y, w: 30, h: 20, px }
        };
        let (part, dark) = ((10, 5, 8, 6), (-1, -1));
        for beside in [(0, 0), (9, 5), (18, 10), (10, 4), (17, 11), (29, 19)] {
            assert!(alike(&of(0, 0, beside), &of(0, 0, dark), part), "{beside:?}");
        }
        for under in [(10, 5), (17, 5), (10, 10), (17, 10)] {
            assert!(!alike(&of(0, 0, under), &of(0, 0, dark), part), "{under:?}");
            assert!(alike(&of(4, 2, under), &of(0, 0, under), part), "{under:?} in pictures of two places");
        }
        assert!(!alike(&of(12, 0, dark), &of(0, 0, dark), part), "one of them has only some of it");
        assert!(alike(&of(12, 0, dark), &of(12, 2, dark), part), "both have the same piece of it, as beside the screen's edge");
        assert!(!alike(&of(12, 0, (12, 5)), &of(12, 2, dark), part));
        assert!(!alike(&Behind::default(), &of(0, 0, dark), part));
        assert!(alike(&Behind::default(), &Behind::default(), part));
    }

    /// Moving over a still screen is no news. But what changed beside the cursor is, as soon as it moves.
    #[test]
    fn what_changed_beside_the_cursor_is_told_once_it_moves() {
        let of = |x: i32, lit: i32| Behind { x, y: 0, w: 30, h: 1, px: (x..x + 30).map(|i| (i == lit) as u32).collect() };
        let (still, video, part) = (of(0, 25), of(0, 26), (5, 0, 5, 1));
        assert_eq!(no_news(&still, &still, part, true, false), (true, false), "nothing changed");
        assert_eq!(no_news(&video, &still, part, false, false), (true, true), "a change beside it");
        assert_eq!(no_news(&video, &video, part, false, true), (true, true), "it has not moved yet");
        assert_eq!(no_news(&video, &video, part, true, true), (false, false), "now it has");
        assert_eq!(no_news(&of(0, 7), &still, part, false, true), (false, false), "a change under it");
        // pictures of two places: what the older one did not have is a change too
        assert_eq!(no_news(&of(3, 25), &still, part, false, false), (true, true), "both have all of it");
        assert_eq!(no_news(&still, &of(6, 25), part, false, false), (false, false), "the older one had only some of it");
    }

    #[test]
    fn black_is_not_believed_until_something_else_was_seen() {
        let shot = |px: [u32; 2]| Behind { x: 0, y: 0, w: 2, h: 1, px: px.to_vec() };
        let mut trusted = false;
        assert!(!believable(&shot([0, 0x020202]), &mut trusted));
        assert!(believable(&shot([0, 0x000040]), &mut trusted));
        assert!(believable(&shot([0, 0]), &mut trusted), "now it is a black screen");
    }

    #[test]
    fn long_areas_are_cut_around_the_cursor() {
        assert_eq!(fit((0, 500), 100, 1000), (0, 500));
        assert_eq!(fit((0, 3000), 1500, 1000), (1000, 2000));
        assert_eq!(fit((0, 3000), 2900, 1000), (2000, 3000));
        assert_eq!(fit((0, 3000), 10, 1000), (0, 1000));
    }

    /// A fast mouse makes the area jump and change size all the time, which once crashed Windows' magnifier.
    fn looking_around_wildly_is_safe(eye: &Eye) {
        let (mut n, mut missed, start) = (7u32, 0, Instant::now());
        while start.elapsed() < Duration::from_secs(20) {
            n = n.wrapping_mul(1664525).wrapping_add(1013904223);
            let r = |shift: u32, most: i32| (n >> shift & 0xFFF) as i32 * most / 4096;
            let area = (r(4, 2100) - 100, r(12, 1200) - 80, 60 + r(8, 900), 60 + r(16, 900));
            eye.look(area, area, true, 4);
            std::thread::sleep(Duration::from_millis(7));
            missed += (start.elapsed().as_secs() > 0 && !eye.clean()) as u32;
        }
        assert_eq!(missed, 0);
    }
}
