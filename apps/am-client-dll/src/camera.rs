//! The camera the game drew its last frame with (build b99f876b), for
//! scripts: its place, its directions and its field of view.
//!
//! Found on build b99f876b: the rendered camera frame sits at 0xa02cf40 in
//! the image. Its first three rows of four floats are the right, forward
//! and up directions; the fourth row is the position, local to a 32 m cell
//! whose number is that row's w lane (as a car's matrix). The vertical
//! field of view in degrees follows at +0x50.

use am_client_script::Camera;
use am_memscan::Memory;

const FRAME: usize = 0x0a02_cf40;
const FOV: usize = 0x50;

/// The camera now, if the game has drawn one.
pub fn read(image: usize) -> Option<Camera> {
    if image == 0 {
        return None;
    }
    let mut b = [0u8; 0x54];
    if !am_memscan::SelfProcess.read(image + FRAME, &mut b) {
        return None;
    }
    let f = |o: usize| f32::from_le_bytes(b[o..o + 4].try_into().unwrap_or_default());
    let row = |r: usize| [f(r * 16), f(r * 16 + 4), f(r * 16 + 8)];
    let axes = [row(0), row(1), row(2)];
    let cell = u32::from_le_bytes(b[0x3c..0x40].try_into().unwrap_or_default());
    let pos = crate::player::world(row(3), cell, crate::car::CELL);
    let fov = f(FOV);
    let unit = |a: [f32; 3]| ((a[0] * a[0] + a[1] * a[1] + a[2] * a[2]) - 1.0).abs() < 0.01;
    if !axes.iter().all(|a| unit(*a))
        || !pos.iter().all(|v| v.is_finite())
        || !(1.0..179.0).contains(&fov)
    {
        return None;
    }
    Some(Camera {
        pos,
        axes,
        fov,
        aspect: window_aspect()?,
    })
}

/// The game window's width over its height, looked up again twice a second.
#[cfg(windows)]
fn window_aspect() -> Option<f32> {
    use std::sync::Mutex;
    use std::time::{Duration, Instant};
    static LAST: Mutex<Option<(Instant, Option<f32>)>> = Mutex::new(None);
    let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((at, aspect)) = *last
        && at.elapsed() < Duration::from_millis(500)
    {
        return aspect;
    }
    let aspect = look_up_aspect();
    *last = Some((Instant::now(), aspect));
    aspect
}

#[cfg(windows)]
fn look_up_aspect() -> Option<f32> {
    use windows::Win32::Foundation::{HWND, RECT};
    use windows::Win32::UI::WindowsAndMessaging::GetClientRect;
    let hwnd = HWND(crate::game_window()? as *mut _);
    let mut r = RECT::default();
    // SAFETY: a query on the game's window.
    unsafe { GetClientRect(hwnd, &mut r).ok()? };
    let (w, h) = (r.right - r.left, r.bottom - r.top);
    (w > 0 && h > 0).then(|| w as f32 / h as f32)
}

#[cfg(not(windows))]
fn window_aspect() -> Option<f32> {
    None
}
