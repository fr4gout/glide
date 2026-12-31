//! Interactive Linux renderer preview. Only the preview window owns its cursor.
use crate::fx::{Effects, Scene};
use crate::glide::{Glide, Input, feel};
use crate::shape::*;
use minifb::{Key, KeyRepeat, MouseButton, MouseMode, Window, WindowOptions};
use std::time::Instant;
use tiny_skia::{Pixmap, PremultipliedColorU8};

const W: usize = 800;
const H: usize = 480;

fn background() -> (Pixmap, Behind) {
    let mut image = Pixmap::new(W as u32, H as u32).unwrap();
    let mut pixels = Vec::with_capacity(W * H);
    for (i, pixel) in image.pixels_mut().iter_mut().enumerate() {
        let x = (i % W) as f32 / W as f32;
        let y = (i / W) as f32 / H as f32;
        let wave = (x * 6.0 + y * 3.0).sin();
        let band = (y * 8.0 + wave * 1.5).rem_euclid(1.0);
        let light = (1.0 - band).powi(5) * 0.55 + x * 0.35;
        let r = (22.0 + light * 180.0) as u8;
        let g = (30.0 + light * 200.0) as u8;
        let b = (56.0 + light * 195.0) as u8;
        *pixel = PremultipliedColorU8::from_rgba(r, g, b, 255).unwrap();
        pixels.push(u32::from_be_bytes([0, r, g, b]));
    }
    (image, Behind { x: 0, y: 0, w: W as i32, h: H as i32, px: pixels })
}

pub fn main() -> Result<(), minifb::Error> {
    let mut window = Window::new("Glide preview  |  1-5 Material    Space Shape    S Shake    Esc Quit", W, H, WindowOptions::default())?;
    window.set_target_fps(90);
    window.set_cursor_visibility(false);
    let (back, behind) = background();
    let mut frame = back.clone();
    let mut buffer = behind.px.clone();
    let mut artist = Artist::new();
    let mut effects = Effects::default();
    let mut cursor = None;
    let mut shake = crate::desktop::ShakeToFind::default();
    let mut find = true;
    let (mut material, mut shape, mut pressed) = (GLASS, ARROW, false);
    let start = Instant::now();
    let mut last = 0.0;
    while window.is_open() && !window.is_key_down(Key::Escape) {
        let now = start.elapsed().as_secs_f64();
        let dt = (now - last).min(0.05);
        last = now;
        for (i, key) in [Key::Key1, Key::Key2, Key::Key3, Key::Key4, Key::Key5].into_iter().enumerate() {
            if window.is_key_pressed(key, KeyRepeat::No) {
                material = i;
            }
        }
        if window.is_key_pressed(Key::Space, KeyRepeat::No) {
            shape = (shape + 1) % SHAPES;
        }
        if window.is_key_pressed(Key::S, KeyRepeat::No) {
            find = !find;
            window.set_title(&format!(
                "Glide preview  |  1-5 Material    Space Shape    S Shake {}    Esc Quit",
                if find { "on" } else { "off" }
            ));
        }
        let held = window.get_mouse_down(MouseButton::Left);
        let clicked = held && !pressed;
        pressed = held;
        if let Some((x, y)) = window.get_mouse_pos(MouseMode::Discard) {
            let (x, y) = (x as f64, y as f64);
            let g = cursor.get_or_insert_with(|| Glide::new(x, y));
            let feel = feel(1, material, true, 1.0);
            let dark = behind.brightness(x as i32, y as i32, 24).unwrap_or(0) < 125;
            let size = shake.size(find, x, y, now, 2.0);
            g.step(&Input { x, y, clicked, held, shape, scale: 1.0, calm: false, size, dark }, &feel, dt);
            if clicked {
                effects.click(x, y, now);
            }
            if let Some((_, wheel)) = window.get_scroll_wheel().filter(|w| w.1 != 0.0) {
                effects.scroll((wheel.signum() * 120.0) as i32);
                g.scrolled(&feel);
            }
            effects.step(now, dt, (g.x.x + 53.0, g.y.x + 18.0));
            frame.data_mut().copy_from_slice(back.data());
            let scene = Scene { material, tone: g.tone.x as f32, u: 1.0, c: g.size.x as f32, behind: Some(&behind), corner: (0.0, 0.0) };
            effects.draw(&mut frame.as_mut(), &scene, now);
            let look = Look { material, scale: g.size.x as f32, time: now as f32, behind: Some(&behind), corner: (0.0, 0.0) };
            artist.draw(&mut frame.as_mut(), g, (g.x.x as f32, g.y.x as f32), &look);
            for (out, p) in buffer.iter_mut().zip(frame.pixels()) {
                *out = u32::from_be_bytes([0, p.red(), p.green(), p.blue()]);
            }
        } else if cursor.take().is_some() {
            effects.clear();
            buffer.copy_from_slice(&behind.px);
        }
        window.update_with_buffer(&buffer, W, H)?;
    }
    Ok(())
}
