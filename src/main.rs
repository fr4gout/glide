#![windows_subsystem = "windows"]

mod fx;
mod glide;
mod mic;
mod overlay;
mod sense;
#[allow(dead_code)] // the settings window uses the rest
mod settings;
mod shape;
mod text;

use fx::{Effects, Scene, Tag, TagInput};
use glide::{Glide, Input, Shake, breath, feel};
use overlay::{Eye, Overlay, dib, to_bgra};
use settings::{get, is, set};
use shape::*;
use std::os::windows::process::CommandExt;
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicIsize, AtomicU32, AtomicU64, Ordering::Relaxed};
use std::time::Instant;
use tiny_skia::Pixmap;
use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::Graphics::Dwm::DwmFlush;
use windows_sys::Win32::Graphics::Gdi::*;
use windows_sys::Win32::System::Diagnostics::Debug::MessageBeep;
use windows_sys::Win32::System::LibraryLoader::*;
use windows_sys::Win32::System::Power::*;
use windows_sys::Win32::System::SystemInformation::{GetTickCount, GetTickCount64};
use windows_sys::Win32::System::Threading::*;
use windows_sys::Win32::UI::HiDpi::*;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::*;
use windows_sys::Win32::UI::Input::*;
use windows_sys::Win32::UI::Magnification::*;
use windows_sys::Win32::UI::Shell::*;
use windows_sys::Win32::UI::WindowsAndMessaging::*;
use windows_sys::core::w;

const TRAY: u32 = WM_APP + 1;
/// Sent by the settings window: something was saved, and start focus time for so many seconds (0 stops it).
const RELOAD: u32 = WM_APP + 2;
const FOCUS: u32 = WM_APP + 3;
/// Sent by "GlidePanel --check" when there is a newer version.
const NEWER: u32 = WM_APP + 4;

/// What Windows sends when a notification is clicked (NIN_BALLOONUSERCLICK).
const NOTE_CLICKED: u32 = WM_USER + 5;

const TOGGLE: usize = 1;
const QUIT: usize = 2;
const SETTINGS: usize = 3;
const FOCUS_ITEM: usize = 4;
const CONTRAST_ITEM: usize = 5;
const FEEL: usize = 10;
const MATERIAL: usize = 20;
/// Menu ids for sizes are this plus the percentage.
const PERCENT: usize = 1000;
const SIZES: [u32; 5] = [75, 100, 150, 200, 300];

static MENU_ASKED: AtomicBool = AtomicBool::new(false);
/// Wheel movement since the last frame, 120 to a notch.
static WHEEL: AtomicI32 = AtomicI32::new(0);
static TASKBAR_CREATED: AtomicU32 = AtomicU32::new(0);
static ICON: AtomicIsize = AtomicIsize::new(0);
/// When focus time ends, in milliseconds since Windows started (0 when off), and how long it is in total.
static FOCUS_END: AtomicU64 = AtomicU64::new(0);
static FOCUS_LEN: AtomicU64 = AtomicU64::new(1);

#[derive(Clone, Copy, PartialEq)]
enum Place {
    Desktop,
    /// The Start menu, snap layouts and other layers that Windows always keeps above us.
    Above,
    Game,
}

/// Glass over Windows' own menus: a system cursor, drawn again as the mouse moves.
#[derive(Default)]
struct MenuGlass {
    at: (i32, i32),
    moved: Option<Instant>,
    drawn: Option<((i32, i32), u32, u32)>,
    /// The scale at which a cursor turned out to fit.
    fits: Option<(u32, f32)>,
}

impl MenuGlass {
    /// Draws the glass, if there is any, and says whether it is dark there.
    unsafe fn step(&mut self, eye: &Eye, artist: &mut Artist, glass: Option<(usize, u32)>, at: POINT, c: f32, dark: bool) -> bool {
        if self.at != (at.x, at.y) {
            (self.at, self.moved) = ((at.x, at.y), Some(Instant::now()));
        }
        let moving = glass.is_some() && self.moved.is_some_and(|t| t.elapsed().as_millis() < 300);
        let near = (60.0 * c) as i32;
        let around = |r: i32| (at.x - r, at.y - r, 2 * r, 2 * r);
        eye.look_bare(around(near + 100), moving); // some room for a mouse on the move
        let serial = eye.serial();
        let behind = eye.latest();
        if let Some((shape, id)) = glass
            && let view = Some((self.at, serial, id))
            && self.drawn != view
            && overlay::covers(&behind, around(near))
        {
            let c = self.fits.filter(|f| f.0 == id).map_or(c, |f| f.1);
            let (pic, hot, c) = sketch(artist, shape, GLASS, c, dark, Some((&behind, at)));
            unsafe { SetSystemCursor(icon(pic, Some(hot)), id) };
            (self.drawn, self.fits) = (view, Some((id, c)));
        }
        unsafe {
            if !moving {
                MsgWaitForMultipleObjects(0, null(), 0, 30, QS_ALLINPUT);
            } else if DwmFlush() != 0 {
                Sleep(8);
            }
        }
        behind.brightness(at.x, at.y, near / 2).map_or(dark, |b| b < if dark { 140 } else { 115 })
    }
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if let [_, flag, pid] = &args[..]
        && flag == "--guard"
    {
        return guard(pid.parse().unwrap_or(0));
    }
    let quiet = args.iter().any(|a| a == "--quiet");
    unsafe {
        let _only_one = CreateMutexW(null(), 0, w!("Local\\GlideCursor"));
        if GetLastError() == ERROR_ALREADY_EXISTS {
            return panel(&["--window"]); // opened a second time: they are looking for the window
        }
        SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        // While an administrator's program is in front, Windows can take us for hung. It then covers our windows
        // with a frozen copy ("Ghost") that is not see-through: a black box around the cursor.
        DisableProcessWindowsGhosting();
        // Without the guard a crash could leave no cursor at all, so no guard means no Glide.
        let guard = std::env::current_exe().and_then(|exe| {
            let id = std::process::id().to_string();
            std::process::Command::new(exe).args(["--guard", &id]).creation_flags(CREATE_NO_WINDOW).spawn()
        });
        if guard.is_err() {
            return sorry();
        }
        started();
        let first_time = !settings::load();
        set(settings::ON, 1);
        if first_time && !quiet {
            panel(&["--window"]);
        }
        run();
        undress();
        MagShowSystemCursor(1);
        MagUninitialize();
    }
}

fn sorry() {
    let text = w!("Glide could not start safely, so your normal cursor was left alone.");
    unsafe { MessageBoxW(null_mut(), text, w!("Glide"), MB_ICONWARNING) };
}

fn open_settings() {
    panel(&[]);
}

fn panel(args: &[&str]) {
    if let Ok(exe) = std::env::current_exe() {
        _ = std::process::Command::new(exe.with_file_name("GlidePanel.exe")).args(args).spawn();
    }
}

/// Windows shows its "app starting" cursor until a new program first waits for a message, so do that once.
unsafe fn started() {
    unsafe {
        PostThreadMessageW(GetCurrentThreadId(), WM_NULL, 0, 0);
        GetMessageW(&mut std::mem::zeroed(), null_mut(), 0, 0);
    }
}

/// Runs as a second process. Waits for Glide to end, however it ends, then brings the normal cursor back.
fn guard(pid: u32) {
    unsafe {
        started();
        let glide = OpenProcess(PROCESS_SYNCHRONIZE, 0, pid);
        if !glide.is_null() {
            WaitForSingleObject(glide, INFINITE);
        }
        MagInitialize();
        MagShowSystemCursor(1);
        undress();
        MagUninitialize();
    }
}

unsafe fn focus(hwnd: HWND, seconds: u64) {
    let end = if seconds == 0 { 0 } else { (unsafe { GetTickCount64() }) + seconds * 1000 };
    FOCUS_LEN.store(seconds.max(1) * 1000, Relaxed);
    FOCUS_END.store(end, Relaxed);
    // the settings window reads this to show the same countdown
    unsafe { SetPropW(hwnd, w!("GlideFocusEnd"), end as usize as HANDLE) };
}

unsafe fn flip_focus(hwnd: HWND) {
    let minutes = if FOCUS_END.load(Relaxed) == 0 { get(settings::FOCUS) } else { 0 };
    unsafe { focus(hwnd, minutes as u64 * 60) };
}

/// The shortcuts we really have, one bit for each id: another program may have been first.
static TAKEN: AtomicU32 = AtomicU32::new(0);

/// Takes the shortcuts that are switched on, except those that type a letter on this keyboard.
unsafe fn shortcuts(hwnd: HWND, layout: HKL) {
    let keys = [
        ('G' as u16, MOD_NOREPEAT, settings::KEY_GLIDE),
        (VK_OEM_PLUS, 0, settings::KEY_SIZE),
        (VK_OEM_MINUS, 0, settings::KEY_SIZE),
        ('F' as u16, MOD_NOREPEAT, settings::KEY_FOCUS),
        ('M' as u16, MOD_NOREPEAT, settings::KEY_MIC),
    ];
    let mut taken = 0;
    for (id, (key, repeat, switch)) in (1..).zip(keys) {
        unsafe {
            UnregisterHotKey(hwnd, id);
            let wanted = is(settings::SHORTCUTS) && is(switch) && !sense::types_a_letter(key, layout);
            if wanted && RegisterHotKey(hwnd, id, MOD_CONTROL | MOD_ALT | repeat, key as u32) != 0 {
                taken |= 1 << id;
            }
        }
    }
    TAKEN.store(taken, Relaxed);
}

unsafe fn run() {
    unsafe {
        let instance = GetModuleHandleW(null());
        let class = w!("GlideCursor");
        RegisterClassW(&WNDCLASSW { lpfnWndProc: Some(wndproc), lpszClassName: class, hInstance: instance, ..std::mem::zeroed() });
        let extra = w!("GlideExtra");
        RegisterClassW(&WNDCLASSW { lpfnWndProc: Some(DefWindowProcW), lpszClassName: extra, hInstance: instance, ..std::mem::zeroed() });
        // later windows sit above earlier ones
        let mut fx_window = Overlay::new(extra, null(), instance);
        let mut tag_window = Overlay::new(extra, null(), instance);
        let mut cursor = Overlay::new(class, w!("Glide"), instance);
        let mut dot_window = Overlay::new(extra, null(), instance);
        let hwnd = cursor.hwnd;
        if hwnd.is_null() {
            return;
        }
        // raw mouse input wakes us from sleep; the position itself is read each frame
        let devices = [2, 6].map(|usage| RAWINPUTDEVICE { usUsagePage: 1, usUsage: usage, dwFlags: RIDEV_INPUTSINK, hwndTarget: hwnd });
        RegisterRawInputDevices(devices.as_ptr(), devices.len() as u32, size_of::<RAWINPUTDEVICE>() as u32);
        TASKBAR_CREATED.store(RegisterWindowMessageW(w!("TaskbarCreated")), Relaxed);
        let mut artist = Artist::new();
        ICON.store(tray_icon() as isize, Relaxed);
        tray(hwnd, NIM_ADD);
        mic::watch();
        let eye = Eye::new([fx_window.hwnd, tag_window.hwnd, dot_window.hwnd, hwnd]);
        // hiding the normal cursor needs this, and it has to come after the eye
        if MagInitialize() == 0 {
            tray(hwnd, NIM_DELETE);
            return sorry();
        }

        let known = [
            (IDC_ARROW, ARROW),
            (IDC_APPSTARTING, ARROW),
            (IDC_HAND, HAND),
            (IDC_IBEAM, TEXT),
            (IDC_WAIT, LOADER),
            (IDC_SIZEWE, RESIZE_WE),
            (IDC_SIZENS, RESIZE_NS),
            (IDC_SIZENWSE, RESIZE_NWSE),
            (IDC_SIZENESW, RESIZE_NESW),
            (IDC_SIZEALL, MOVE),
            (IDC_NO, NO),
            (IDC_CROSS, CROSS),
            (IDC_HELP, HELP),
            (IDC_UPARROW, UP),
        ]
        .map(|(id, shape)| (LoadCursorW(null_mut(), id), shape, id as usize as u32));
        let mut worn = None;
        let mut menu_glass = MenuGlass::default();

        let mut g = Glide::new(0.0, 0.0);
        let mut tag = Tag::new(0.0, 0.0);
        let (mut effects, mut shake, mut news) = (Effects::default(), Shake::default(), sense::News::new());
        let (mut parts, mut screen) = (vec![], RECT { left: 0, top: 0, right: 0, bottom: 0 });
        let start = Instant::now();
        let (mut last, mut checked) = (0.0, -1.0);
        let (mut game, mut calm, mut hidden, mut dark) = (false, false, false, false);
        let (mut bending, mut waiting, mut tick_until) = (None, None::<f64>, 0.0);
        let (mut dragged, mut scrolled) = ((0.0, 0.0), -1.0);
        let mut seen = None;
        let mut stranger = (null_mut(), None);
        let mut ask_at = 60.0;
        let (mut keyboard, mut switches) = (null_mut(), [0; 5]);
        let (mut snip, mut kept, mut grip) = (sense::Snip::default(), sense::Kept::default(), sense::Grip::default());
        // when the mouse last did something, how far the cursor has swollen, and how visible it is
        let (mut stirred, mut swell, mut fade, mut video) = ((0.0, (0, 0)), 0.0, 1.0f64, false);

        loop {
            let mut msg: MSG = std::mem::zeroed();
            while PeekMessageW(&mut msg, null_mut(), 0, 0, PM_REMOVE) != 0 {
                if msg.message == WM_QUIT {
                    tray(hwnd, NIM_DELETE);
                    return;
                }
                DispatchMessageW(&msg);
            }
            let asked = MENU_ASKED.swap(false, Relaxed);
            let now = start.elapsed().as_secs_f64();

            let mut info = CURSORINFO { cbSize: size_of::<CURSORINFO>() as u32, ..std::mem::zeroed() };
            let readable = GetCursorInfo(&mut info) != 0;
            let at = info.ptScreenPos;
            let scale = scale_at(at);
            let end = FOCUS_END.load(Relaxed);
            let left = end.saturating_sub(GetTickCount64());
            if end != 0 && left == 0 {
                focus(hwnd, 0);
                MessageBeep(MB_OK);
                news.done_until = now + 5.0;
                parts = news.parts(now);
                if cursor.visible && !calm {
                    effects.burst(tag.orb_at(scale, scale * g.size.x as f32), now);
                }
            }
            if now - checked > 0.1 {
                checked = now;
                let layout = Some(sense::layout()).filter(|l| !l.is_null()).unwrap_or(keyboard);
                let now_on = std::array::from_fn(|i| get(settings::SHORTCUTS + i));
                if (layout, now_on) != (keyboard, switches) {
                    (keyboard, switches) = (layout, now_on);
                    shortcuts(hwnd, layout);
                }
                game = fullscreen_game();
                calm = animations_off();
                video = is(settings::VIDEO) && video_playing();
                parts = news.parts(now);
                screen = screen_at(at);
                for w in [&fx_window, &tag_window, &cursor, &dot_window] {
                    w.stay_on_top();
                }
            }
            let place = if game { Place::Game } else { place_of(at) };
            if now > ask_at {
                ask_at = now + 24.0 * 3600.0;
                if is(settings::UPDATES) {
                    panel(&["--check"]);
                }
            }
            let material = if is(settings::CONTRAST) { CONTRAST } else { get(settings::MATERIAL) as usize };
            let corners = get(settings::CORNERS);
            artist.round(corners);
            let bend_wanted = material == GLASS && is(settings::BEND);
            let still = is(settings::SHARE);
            // recordings see us, screenshots do not. Nor do recordings when a picture stands in or the glass
            // would otherwise bend itself
            let out = snip.step(now) || still || bend_wanted && !eye.clean();
            if bending.map(|b: (bool, bool)| b.0) != Some(out) {
                let ok = [&fx_window, &tag_window, &cursor, &dot_window].map(|w| w.leave_out_of_captures(out));
                bending = Some((out, ok == [true; 4]));
            }
            // when neither way works, the glass stays clear
            let alone = eye.clean() || out && bending.is_some_and(|b| b.1);
            let bend = bend_wanted && alone;

            // Anything we cannot draw faithfully keeps the normal cursor: app-made cursors, hidden
            // cursors in games and videos, and when Glide is off.
            let shape = known.iter().find(|k| k.0 == info.hCursor).map(|k| k.1).or_else(|| {
                if stranger.0 != info.hCursor {
                    stranger = (info.hCursor, sense::stranger(info.hCursor));
                }
                stranger.1
            });
            let gone = info.flags == 0 || info.hCursor.is_null();
            let clicks = [VK_LBUTTON, VK_RBUTTON, VK_MBUTTON].map(|k| GetAsyncKeyState(k as i32) as u16);
            let shape = if gone { shape } else { grip.step(shape, clicks[0] & 0x8000 != 0) };
            // hidden because of typing: stay as long as there can be a badge to show
            let shape = kept.step(shape, gone, &sense::Hands::now(), now).filter(|_| !gone || sense::badges() || !parts.is_empty());
            let showing = gone || info.flags == CURSOR_SHOWING;
            let shape = shape.filter(|_| is(settings::ON) && readable && showing && place == Place::Desktop && !asked);
            // recorders draw Windows' own cursor even while it is hidden, so while we draw it wears something else
            // and so it does over Windows' own menus, where we cannot draw
            let stand_in = place == Place::Above && is(settings::ON) && !asked;
            // not while sharing: the menu would stay in the picture afterwards
            let menu_bend = stand_in && bend_wanted && !still;
            let costume = (still || stand_in).then(|| (material, corners, get(settings::SIZE), scale.to_bits(), dark, menu_bend));
            if (shape.is_some() || stand_in) && worn != Some(costume) {
                for (_, shape, id) in known {
                    SetSystemCursor(costume.map_or_else(|| blank(), |_| picture(&mut artist, shape, material, scale, dark)), id);
                }
                worn = Some(costume);
                menu_glass = MenuGlass::default();
            } else if shape.is_none()
                && !stand_in
                && worn.is_some()
                && (asked || place != Place::Desktop || known.iter().any(|k| k.0 == info.hCursor))
            {
                // off the desktop we never draw, so there the cursors go back even if this one is not a Windows one
                undress();
                worn = None;
            }
            let Some(shape) = shape else {
                if hidden {
                    MagShowSystemCursor(1);
                    hidden = false;
                }
                for w in [&mut fx_window, &mut tag_window, &mut cursor, &mut dot_window] {
                    w.hide();
                }
                effects.clear();
                waiting = None;
                if stand_in {
                    let glass = known.iter().find(|k| menu_bend && k.0 == info.hCursor).map(|k| (k.1, k.2));
                    let c = scale * get(settings::SIZE) as f32 / 100.0;
                    dark = menu_glass.step(&eye, &mut artist, glass, at, c, dark);
                    continue;
                }
                eye.close();
                if asked {
                    menu(hwnd); // blocks this loop, which is why the mouse was handed back first
                } else {
                    MsgWaitForMultipleObjects(0, null(), 0, 30, QS_ALLINPUT);
                }
                continue;
            };
            // a finished wait earns a tick
            if shape == LOADER {
                waiting.get_or_insert(now);
            } else if waiting.take().is_some_and(|t| now - t > 0.4) {
                tick_until = now + 0.7;
            }
            let shape = if shape != LOADER && now < tick_until { TICK } else { shape };

            let chosen = get(settings::SIZE) as f64 / 100.0;
            if !cursor.visible {
                g = Glide::new(at.x as f64, at.y as f64);
                g.size.x = chosen;
                g.wear(shape);
                g.tone.x = dark as u8 as f64;
                tag.jump(g.x.x, g.y.x);
                last = now;
                (stirred.0, swell, fade) = (now, 0.0, 1.0);
            }
            let held = clicks.iter().any(|c| c & 0x8000 != 0);
            let clicked = clicks.iter().any(|c| c & 1 != 0);
            let shaking = shake.step(at.x as f64, g.speed, now) && is(settings::SHAKE) && !calm;
            let size = if shaking { (chosen * 3.1).min(4.0) } else { chosen };

            // the screen behind: for the glass to bend, and to know whether we are over something dark
            let serial = eye.serial();
            let behind = eye.latest();
            let c = scale * g.size.x as f32; // pixels per design pixel, for the cursor
            // when our own cursor is in the picture, look just beside its tip instead of under it
            let (from, side) = if alone { (0.0, 24.0) } else { (-22.0, 14.0) };
            let spot = |v: f64| (v + (from * c) as f64) as i32;
            if let Some(b) = behind.brightness(spot(g.x.x), spot(g.y.x), (side * c) as i32 + 1) {
                dark = b < if dark { 140 } else { 115 };
            }

            let wheel = WHEEL.swap(0, Relaxed);
            if (at.x, at.y) != stirred.1 || held || clicked || wheel != 0 {
                (stirred.0, stirred.1) = (now, (at.x, at.y));
            }
            let still = now - stirred.0;
            // a badge or the focus drop would float around alone, so they keep the cursor visible
            let gone = video && still > 2.5 && !tag.visible() && shape != LOADER;
            let breath = if is(settings::BREATHE) && !calm && !gone { breath(still) } else { 0.0 };
            if wheel != 0 {
                scrolled = now;
            }
            let secs = left.div_ceil(1000) as u32;
            let state = Some((
                at.x,
                at.y,
                shape,
                held,
                size.to_bits(),
                scale.to_bits(),
                (material, corners),
                dark,
                secs,
                parts.clone(),
                if bend { serial } else { 0 },
            ));
            // a page keeps sliding after the last notch, and the glass has to keep up with it
            let scrolling = now - scrolled < 0.6;
            let fading = fade != !gone as u8 as f64;
            let moving = !(gone && fade == 0.0)
                && (scrolling || fading || !(state == seen && !clicked && g.at_rest() && tag.at_rest(g.x.x, g.y.x) && !effects.active()));

            // read a little further than the cursor reaches, more so when it is on its way somewhere
            let ahead = (g.speed.min(7000.0) * 0.03) as f32 * scale + 24.0 * scale;
            let (x, y) = ((g.x.x as f32).min(at.x as f32), (g.y.x as f32).min(at.y as f32));
            let (x1, y1) = ((g.x.x as f32).max(at.x as f32), (g.y.x as f32).max(at.y as f32));
            let mut area = [x - 20.0 * c - ahead, y - 20.0 * c - ahead, x1 + 40.0 * c + ahead, y1 + 45.0 * c + ahead];
            if bend && let Some(r) = tag.bounds(scale, c) {
                area = [area[0].min(r.x), area[1].min(r.y), area[2].max(r.x + r.w), area[3].max(r.y + r.h)];
            }
            let area = area.map(|v| (v / 16.0).floor() as i32 * 16);
            // no larger than the magnifier can read, around the cursor
            let most = overlay::most() - 16;
            let (x0, x1) = overlay::fit((area[0], area[2]), g.x.x as i32, most);
            let (y0, y1) = overlay::fit((area[1], area[3]), g.y.x as i32, most);
            let pause = if !bend {
                60
            } else if scrolling {
                4
            } else {
                16
            };
            eye.look((x0, y0, x1 - x0 + 16, y1 - y0 + 16), moving, pause);

            // at rest and nothing new: no redraw, just sleep until the mouse moves. The timeout
            // notices the shape changing under a still mouse.
            let resting = cursor.visible && !moving;
            if resting && breath == 0.0 && swell == 0.0 {
                MsgWaitForMultipleObjects(0, null(), 0, 60, QS_ALLINPUT);
                last = start.elapsed().as_secs_f64();
                continue;
            }
            seen = state;

            let feel = feel(get(settings::FEEL) as usize, material, is(settings::STRETCH), get(settings::STRENGTH) as f64 / 100.0);
            let input = Input { x: at.x as f64, y: at.y as f64, clicked, held, shape, scale: scale as f64, calm, size, dark };
            let dt = now - last;
            last = now;
            g.step(&input, &feel, dt);
            // it lets go of its breath as soon as you move
            swell = if still > 0.0 { breath } else { swell * 0.8 };
            if swell < 0.0005 {
                swell = 0.0;
            }
            fade = if gone { (fade - dt * 2.0).max(0.0) } else { (fade + dt * 9.0).min(1.0) };
            cursor.opacity = (fade * 255.0) as u8;
            let c = scale * g.size.x as f32;
            if clicked {
                if is(settings::CLICKS) && !calm {
                    effects.click(at.x as f64, at.y as f64, now);
                }
                if is(settings::SOUND) {
                    sense::click(material);
                }
            }
            let here = (g.x.x + 4.0 * c as f64, g.y.x + 6.0 * c as f64);
            if held && is(settings::TAIL) && !calm && (here.0 - dragged.0).hypot(here.1 - dragged.1) > 0.5 {
                effects.drag(here.0, here.1, now);
            }
            dragged = here;
            if wheel != 0 && is(settings::SCROLL) && !calm {
                effects.scroll(wheel);
                g.scrolled(&feel);
            }
            effects.step(now, dt, (g.x.x + (20.0 * c + 13.0 * scale) as f64, g.y.x + (9.0 * c) as f64));
            let reach = tag.reach() * scale + 18.0 * c;
            let input = TagInput {
                x: g.x.x,
                y: g.y.x,
                vx: g.x.v / scale as f64,
                parts: &parts,
                focus: (secs > 0).then(|| (left as f32 / FOCUS_LEN.load(Relaxed) as f32, secs)),
                side: g.x.x as f32 + reach > screen.right as f32,
                up: g.y.x as f32 + 20.0 * c + 50.0 * scale > screen.bottom as f32,
                calm,
            };
            tag.step(&input, dt);

            let behind = bend.then_some(&*behind);
            let scene = |r: &fx::Rect| Scene { material, tone: g.tone.x as f32, u: scale, c, behind, corner: (r.x, r.y) };
            // breathing only moves the cursor itself
            if !resting {
                match effects.bounds(scale) {
                    Some(r) => fx_window.paint(r.x as i32, r.y as i32, r.w as i32, r.h as i32, |p| effects.draw(p, &scene(&r), now)),
                    None => fx_window.hide(),
                }
                match tag.bounds(scale, c) {
                    Some(r) => tag_window.paint(r.x as i32, r.y as i32, r.w as i32, r.h as i32, |p| tag.draw(p, &scene(&r))),
                    None => tag_window.hide(),
                }
            }
            // the window sits on whole pixels; the leftover fraction goes into the drawing
            let room = (g.size.x as f32 * 4.0).ceil() / 4.0 * scale;
            let px = (SIZE * room).ceil() as i32;
            let corner = ((g.x.x as f32 - ORIGIN * room).floor(), (g.y.x as f32 - ORIGIN * room).floor());
            let look = Look { material, scale: c * (1.0 + swell as f32), time: now as f32, behind, corner };
            cursor.paint(corner.0 as i32, corner.1 as i32, px, px, |p| {
                artist.draw(p, &g, (g.x.x as f32 - corner.0, g.y.x as f32 - corner.1), &look)
            });
            // where a click lands, while the cursor is still on its way there
            let behind = (at.x as f64 - g.x.x).hypot(at.y as f64 - g.y.x) as f32 / scale;
            let strength = if is(settings::DOT) { fx::dot_strength(behind) } else { 0.0 };
            if strength > 0.0 {
                let r = 4.0 * scale * (g.size.x as f32).max(0.5).sqrt();
                let half = r.ceil() as i32 + 2;
                dot_window.opacity = (strength * 255.0) as u8;
                // the middle of the pixel the mouse points at
                let middle = half as f32 + 0.5;
                dot_window.paint(at.x - half, at.y - half, 2 * half + 1, 2 * half + 1, |p| fx::dot(p, middle, middle, r));
            } else {
                dot_window.hide();
            }
            if !hidden {
                hidden = MagShowSystemCursor(0) != 0;
            }

            if resting {
                // breathing is slow, so a few pictures a second are plenty
                MsgWaitForMultipleObjects(0, null(), 0, 90, QS_ALLINPUT);
            } else if DwmFlush() != 0 {
                Sleep(8);
            }
        }
    }
}

unsafe fn scale_at(at: POINT) -> f32 {
    unsafe {
        let (mut x, mut y) = (96, 96);
        GetDpiForMonitor(MonitorFromPoint(at, MONITOR_DEFAULTTONEAREST), MDT_EFFECTIVE_DPI, &mut x, &mut y);
        x as f32 / 96.0
    }
}

unsafe fn screen_at(at: POINT) -> RECT {
    unsafe {
        let mut info = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..std::mem::zeroed() };
        GetMonitorInfoW(MonitorFromPoint(at, MONITOR_DEFAULTTONEAREST), &mut info);
        info.rcMonitor
    }
}

unsafe fn animations_off() -> bool {
    unsafe {
        let mut on = 1i32;
        SystemParametersInfoW(SPI_GETCLIENTAREAANIMATION, 0, &mut on as *mut i32 as _, 0);
        on == 0
    }
}

unsafe fn fullscreen_game() -> bool {
    let mut state = 0;
    unsafe { SHQueryUserNotificationState(&mut state) == 0 && state == QUNS_RUNNING_D3D_FULL_SCREEN }
}

unsafe fn place_of(at: POINT) -> Place {
    unsafe {
        // GetWindowBand is undocumented; if it ever goes away we just skip this check
        let user32 = GetModuleHandleW(w!("user32.dll"));
        let Some(f) = GetProcAddress(user32, c"GetWindowBand".as_ptr() as _) else {
            return Place::Desktop;
        };
        let get_band: unsafe extern "system" fn(HWND, *mut u32) -> i32 = std::mem::transmute(f);
        let mut band = 0;
        const DESKTOP: u32 = 1;
        let above = get_band(GetAncestor(WindowFromPoint(at), GA_ROOT), &mut band) != 0 && band > DESKTOP;
        if above { Place::Above } else { Place::Desktop }
    }
}

unsafe fn tray_icon() -> HICON {
    unsafe {
        let (w, h) = (GetSystemMetrics(SM_CXSMICON), GetSystemMetrics(SM_CYSMICON));
        let icon = LoadImageW(GetModuleHandleW(null()), 1 as _, IMAGE_ICON, w, h, 0);
        if icon.is_null() { LoadIconW(null_mut(), IDI_APPLICATION) } else { icon }
    }
}

/// An app keeps the screen awake, which is what playing a video does.
unsafe fn video_playing() -> bool {
    let mut state = 0u32;
    unsafe {
        CallNtPowerInformation(SystemExecutionState, null(), 0, &mut state as *mut u32 as _, 4) == 0 && state & ES_DISPLAY_REQUIRED != 0
    }
}

/// An icon, or a cursor when it has a hot spot. Null when Windows is out of memory for pictures.
unsafe fn icon(mut pic: Pixmap, hot: Option<(u32, u32)>) -> HICON {
    unsafe {
        let px = pic.width();
        to_bgra(pic.data_mut());
        let (color, bits) = dib(px as i32, px as i32);
        if color.is_null() {
            return null_mut();
        }
        std::ptr::copy_nonoverlapping(pic.data().as_ptr(), bits, pic.data().len());
        // for old programs that know nothing of see-through colours: one bit for every pixel to leave alone
        let wide = (px.div_ceil(16) * 2) as usize;
        let mut holes = vec![0u8; wide * px as usize];
        for (i, _) in pic.pixels().iter().enumerate().filter(|(_, p)| p.alpha() < 128) {
            let (x, y) = (i % px as usize, i / px as usize);
            holes[y * wide + x / 8] |= 128 >> (x % 8);
        }
        let mask = CreateBitmap(px as i32, px as i32, 1, 1, holes.as_ptr() as _);
        let (x, y) = hot.unwrap_or_default();
        let icon = CreateIconIndirect(&ICONINFO { fIcon: hot.is_none() as i32, xHotspot: x, yHotspot: y, hbmMask: mask, hbmColor: color });
        DeleteObject(color);
        DeleteObject(mask);
        icon
    }
}

/// A cursor with nothing on it. Some recorders draw a black and white one as a white square, so it is a
/// colour one, with a single pixel nobody can see: Windows ignores transparency when there is only nothing.
unsafe fn blank() -> HCURSOR {
    let mut pic = Pixmap::new(32, 32).unwrap();
    pic.data_mut()[3] = 1;
    unsafe { icon(pic, Some((0, 0))) }
}

/// Glide standing still, as a normal Windows cursor.
unsafe fn picture(artist: &mut Artist, shape: usize, material: usize, scale: f32, dark: bool) -> HCURSOR {
    let (pic, hot, _) = sketch(artist, shape, material, scale * get(settings::SIZE) as f32 / 100.0, dark, None);
    unsafe { icon(pic, Some(hot)) }
}

type Under<'a> = Option<(&'a Behind, POINT)>;

/// That picture, where its tip is, and the scale that made it fit. Glass bends what is under it.
fn sketch(artist: &mut Artist, shape: usize, material: usize, mut c: f32, dark: bool, under: Under) -> (Pixmap, (u32, u32), f32) {
    let mut g = Glide::new(0.0, 0.0);
    g.blend.iter_mut().enumerate().for_each(|(i, b)| b.x = (i == shape) as u8 as f64);
    g.tone.x = dark as u8 as f64;
    // Windows squeezes anything larger than this, and the tip would no longer be where the mouse is
    let most = unsafe { GetSystemMetrics(SM_CXCURSOR) }.max(32) as u32;
    loop {
        let hot = (18.0 * c).ceil() as u32;
        let px = hot + (40.0 * c).ceil() as u32;
        let mut pic = Pixmap::new(px, px).unwrap();
        let corner = under.map_or((0.0, 0.0), |(_, at)| ((at.x - hot as i32) as f32, (at.y - hot as i32) as f32));
        let look = Look { material, scale: c, time: 1.2, behind: under.map(|u| u.0), corner };
        artist.draw(&mut pic.as_mut(), &g, (hot as f32, hot as f32), &look);
        let drawn = pic.pixels().iter().enumerate().filter(|(_, p)| p.alpha() > 24).map(|(i, _)| (i as u32 % px, i as u32 / px));
        let (x, y, x1, y1) = drawn.fold((hot, hot, hot, hot), |b, (x, y)| (b.0.min(x), b.1.min(y), b.2.max(x), b.3.max(y)));
        let size = (x1 - x).max(y1 - y) + 1;
        if size > most && c > 0.1 {
            c *= (most as f32 / size as f32).min(0.97);
            continue;
        }
        let mut cut = Pixmap::new(most, most).unwrap();
        cut.draw_pixmap(-(x as i32), -(y as i32), pic.as_ref(), &Default::default(), Default::default(), None);
        return (cut, (hot - x, hot - y), c);
    }
}

/// Gives Windows its own cursors back.
unsafe fn undress() {
    unsafe { SystemParametersInfoW(SPI_SETCURSORS, 0, null_mut(), 0) };
}

/// Adds or removes the icon near the clock. NIM_MODIFY is only used to announce an update.
unsafe fn tray(hwnd: HWND, what: NOTIFY_ICON_MESSAGE) {
    unsafe {
        let mut n: NOTIFYICONDATAW = std::mem::zeroed();
        n.cbSize = size_of::<NOTIFYICONDATAW>() as u32;
        n.hWnd = hwnd;
        n.uID = 1;
        n.uFlags = NIF_ICON | NIF_MESSAGE | NIF_TIP;
        n.uCallbackMessage = TRAY;
        n.hIcon = ICON.load(Relaxed) as HICON;
        for (to, from) in n.szTip.iter_mut().zip("Glide (click for settings)".encode_utf16()) {
            *to = from;
        }
        if what == NIM_MODIFY {
            n.uFlags |= NIF_INFO;
            for (to, from) in n.szInfoTitle.iter_mut().zip("A new Glide is ready".encode_utf16()) {
                *to = from;
            }
            for (to, from) in n.szInfo.iter_mut().zip("Click here, then press Update. Your settings stay.".encode_utf16()) {
                *to = from;
            }
        }
        Shell_NotifyIconW(what, &n);
    }
}

unsafe fn menu(hwnd: HWND) {
    unsafe {
        let m = CreatePopupMenu();
        let tick = |on: bool| if on { MF_CHECKED } else { 0 };
        let line = |m| AppendMenuW(m, MF_SEPARATOR, 0, null());
        // names the shortcut only when it works
        let label = |name: &str, id: u32, keys: &str| -> Vec<u16> {
            let keys = if TAKEN.load(Relaxed) & 1 << id != 0 { keys } else { "" };
            format!("{name}\t{keys}\0").encode_utf16().collect()
        };
        AppendMenuW(m, 0, SETTINGS, w!("Settings"));
        SetMenuDefaultItem(m, SETTINGS as u32, 0);
        AppendMenuW(m, tick(is(settings::ON)), TOGGLE, label("Glide cursor", 1, "Ctrl+Alt+G").as_ptr());
        let focus = if FOCUS_END.load(Relaxed) == 0 { "Start focus time" } else { "Stop focus time" };
        AppendMenuW(m, 0, FOCUS_ITEM, label(focus, 4, "Ctrl+Alt+F").as_ptr());
        line(m);
        for (i, name) in [w!("Glass"), w!("Metal"), w!("Ink"), w!("Clay")].into_iter().enumerate() {
            AppendMenuW(m, tick(!is(settings::CONTRAST) && get(settings::MATERIAL) as usize == i), MATERIAL + i, name);
        }
        AppendMenuW(m, tick(is(settings::CONTRAST)), CONTRAST_ITEM, w!("High contrast"));
        line(m);
        for (i, name) in [w!("Crisp"), w!("Smooth"), w!("Liquid")].into_iter().enumerate() {
            AppendMenuW(m, tick(get(settings::FEEL) as usize == i), FEEL + i, name);
        }
        line(m);
        let sizes = CreatePopupMenu();
        for percent in SIZES {
            let name: Vec<u16> = format!("{percent}%\0").encode_utf16().collect();
            AppendMenuW(sizes, tick(get(settings::SIZE) == percent), PERCENT + percent as usize, name.as_ptr());
        }
        // the parent menu owns this one and destroys it too
        AppendMenuW(m, MF_POPUP, sizes as usize, label("Size", 2, "Ctrl+Alt+Plus / Minus").as_ptr());
        line(m);
        AppendMenuW(m, 0, QUIT, w!("Quit"));
        let mut at = POINT { x: 0, y: 0 };
        GetCursorPos(&mut at);
        SetForegroundWindow(hwnd); // or the menu would not close when clicking elsewhere
        let picked = TrackPopupMenu(m, TPM_RETURNCMD | TPM_NONOTIFY | TPM_BOTTOMALIGN, at.x, at.y, 0, hwnd, null()) as usize;
        DestroyMenu(m);
        match picked {
            SETTINGS => panel(&["--window"]),
            TOGGLE => set(settings::ON, !is(settings::ON) as u32),
            FOCUS_ITEM => flip_focus(hwnd),
            CONTRAST_ITEM => set(settings::CONTRAST, !is(settings::CONTRAST) as u32),
            QUIT => PostQuitMessage(0),
            p if p >= PERCENT => set(settings::SIZE, (p - PERCENT) as u32),
            p if p >= MATERIAL => set(settings::MATERIAL, (p - MATERIAL) as u32),
            p if p >= FEEL => set(settings::FEEL, (p - FEEL) as u32),
            _ => {}
        }
    }
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        match msg {
            WM_HOTKEY => match wp {
                2 => set(settings::SIZE, get(settings::SIZE) + 25),
                3 => set(settings::SIZE, get(settings::SIZE) - 25),
                4 => flip_focus(hwnd),
                5 => mic::flip(),
                _ => set(settings::ON, !is(settings::ON) as u32),
            },
            WM_INPUT => {
                let mut head: RAWINPUTHEADER = std::mem::zeroed();
                let mut size = size_of::<RAWINPUTHEADER>() as u32;
                GetRawInputData(lp as _, RID_HEADER, &mut head as *mut _ as _, &mut size, size);
                if head.dwType == RIM_TYPEKEYBOARD {
                    sense::KEYBOARD.store(GetTickCount(), Relaxed);
                    return DefWindowProcW(hwnd, msg, wp, lp);
                }
                sense::MOUSE.store(GetTickCount(), Relaxed);
                let mut raw: RAWINPUT = std::mem::zeroed();
                let mut size = size_of::<RAWINPUT>() as u32;
                let n = GetRawInputData(lp as _, RID_INPUT, &mut raw as *mut _ as _, &mut size, size_of::<RAWINPUTHEADER>() as u32);
                let button = raw.data.mouse.Anonymous.Anonymous;
                if n != u32::MAX && button.usButtonFlags as u32 & RI_MOUSE_WHEEL != 0 {
                    WHEEL.fetch_add(button.usButtonData as i16 as i32, Relaxed);
                }
                return DefWindowProcW(hwnd, msg, wp, lp); // it frees the input
            }
            RELOAD => _ = settings::load(),
            FOCUS => focus(hwnd, (wp as u64).min(180 * 60)),
            NEWER => {
                // once per run is enough; the panel keeps showing it
                static TOLD: AtomicBool = AtomicBool::new(false);
                if !TOLD.swap(true, Relaxed) {
                    tray(hwnd, NIM_MODIFY);
                }
            }
            TRAY if matches!(lp as u32, WM_LBUTTONUP | NOTE_CLICKED) => open_settings(),
            TRAY if lp as u32 == WM_RBUTTONUP => MENU_ASKED.store(true, Relaxed),
            WM_CLOSE | WM_ENDSESSION => PostQuitMessage(0),
            _ if msg == TASKBAR_CREATED.load(Relaxed) && msg != 0 => tray(hwnd, NIM_ADD),
            _ => return DefWindowProcW(hwnd, msg, wp, lp),
        }
        0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn glass_in_a_picture_bends_what_is_behind_it() {
        let stripes = (0..200 * 200).map(|i| if i % 200 / 4 % 2 == 0 { 0 } else { 0xFFFFFF }).collect();
        let screen = Behind { x: 500, y: 300, w: 200, h: 200, px: stripes };
        let mut artist = Artist::new();
        let mut draw =
            |under: Option<(i32, i32)>| sketch(&mut artist, ARROW, GLASS, 1.0, false, under.map(|(x, y)| (&screen, POINT { x, y })));
        let (plain, tip, _) = draw(None);
        let (bent, same_tip, _) = draw(Some((600, 400)));
        assert_eq!(tip, same_tip);
        let count = |light: std::ops::Range<u8>| bent.pixels().iter().filter(|p| p.alpha() > 250 && light.contains(&p.green())).count();
        assert!(count(0..110) > 40 && count(180..255) > 40, "both stripes show");
        assert!(draw(Some((604, 400))).0 != bent, "it follows the mouse");
        assert!(draw(Some((0, 0))).0 == plain, "nothing was read there");
    }

    #[test]
    fn a_picture_that_fits_is_drawn_the_same_again() {
        let mut artist = Artist::new();
        for shape in 0..SHAPES {
            let (first, tip, c) = sketch(&mut artist, shape, GLASS, 3.0, false, None);
            assert!(c < 3.0, "shape {shape} has to shrink");
            assert!(sketch(&mut artist, shape, GLASS, c, false, None) == (first, tip, c), "shape {shape}");
        }
    }
}
