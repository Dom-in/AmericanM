//! The overlay window and its pages (Windows, WebView2).

use std::borrow::Cow;
use std::collections::HashMap;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use tao::event::Event;
use tao::event_loop::{ControlFlow, EventLoopBuilder, EventLoopProxy};
use tao::platform::run_return::EventLoopExtRunReturn;
use tao::platform::windows::{
    EventLoopBuilderExtWindows, WindowBuilderExtWindows, WindowExtWindows,
};
use tao::window::WindowBuilder;
use windows::Win32::Foundation::{HWND, POINT, RECT};
use windows::Win32::Graphics::Gdi::ClientToScreen;
use windows::Win32::UI::WindowsAndMessaging::{
    GW_HWNDPREV, GWL_EXSTYLE, GWL_STYLE, GetClientRect, GetForegroundWindow, GetWindow,
    GetWindowLongPtrW, HWND_TOP, HWND_TOPMOST, IsIconic, IsWindowVisible, SWP_HIDEWINDOW,
    SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_SHOWWINDOW, SetParent, SetWindowLongPtrW,
    SetWindowPos, WS_CHILD, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TRANSPARENT,
    WS_POPUP,
};
use wry::dpi::{PhysicalPosition, PhysicalSize};
use wry::http::{
    Response, StatusCode,
    header::{CACHE_CONTROL, CONTENT_TYPE},
};
use wry::{Rect, WebContext, WebView, WebViewBuilder};

use crate::{Command, Files, Inbox, Target, message_script, mime, page_shim, split_request};

/// How often the window follows the game.
const FOLLOW: Duration = Duration::from_millis(100);

/// Handle to the overlay thread.
#[derive(Clone)]
pub struct Nui {
    proxy: EventLoopProxy<Command>,
}

impl Nui {
    /// False once the overlay thread has ended.
    pub fn send(&self, c: Command) -> bool {
        self.proxy.send_event(c).is_ok()
    }
}

/// Starts the overlay thread. `data_dir` holds WebView2's profile (cache,
/// local storage). Returns once the window exists, or with the reason it
/// could not be made (for example, no WebView2 runtime).
pub fn start(data_dir: PathBuf, files: Files, target: Target, inbox: Inbox) -> Result<Nui, String> {
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::Builder::new()
        .name("americanm-nui".into())
        .spawn(move || run(data_dir, files, target, inbox, tx))
        .map_err(|e| e.to_string())?;
    rx.recv().map_err(|_| "the UI thread ended".to_owned())?
}

/// Makes `ours` a child of the game window `game`; false if it failed.
fn embed(ours: HWND, game: isize) -> bool {
    let game = HWND(game as *mut _);
    // SAFETY: style changes on our own window, then parenting it.
    unsafe {
        let style = GetWindowLongPtrW(ours, GWL_STYLE);
        SetWindowLongPtrW(
            ours,
            GWL_STYLE,
            (style & !(WS_POPUP.0 as isize)) | WS_CHILD.0 as isize,
        );
        let ex = GetWindowLongPtrW(ours, GWL_EXSTYLE);
        SetWindowLongPtrW(ours, GWL_EXSTYLE, ex & !(WS_EX_TOOLWINDOW.0 as isize));
        SetParent(ours, Some(game)).is_ok()
    }
}

/// Lets clicks and keys reach the overlay (`on`), or makes it see-through
/// to them again so they go to the game.
fn set_input(hwnd: HWND, on: bool) {
    // Our own bits only: tao's `set_ignore_cursor_events` would rewrite
    // the whole style from its own record, which says "not visible" (we
    // show the window ourselves) and knows nothing of the child setup, so
    // the window went hidden for good.
    let flags = (WS_EX_NOACTIVATE.0 | WS_EX_TRANSPARENT.0) as isize;
    // SAFETY: our own window's extended style.
    unsafe {
        let ex = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
        SetWindowLongPtrW(hwnd, GWL_EXSTYLE, if on { ex & !flags } else { ex | flags });
    }
}

/// Whether `ours` is above `game` in the z-order.
fn above(ours: HWND, game: isize) -> bool {
    let mut h = HWND(game as *mut _);
    // SAFETY: z-order queries; a stale handle ends the walk.
    unsafe {
        for _ in 0..4096 {
            match GetWindow(h, GW_HWNDPREV) {
                Ok(prev) if !prev.is_invalid() => {
                    if prev == ours {
                        return true;
                    }
                    h = prev;
                }
                _ => return false,
            }
        }
    }
    false
}

fn client_rect(hwnd: isize) -> Option<(i32, i32, u32, u32)> {
    let h = HWND(hwnd as *mut _);
    let mut r = RECT::default();
    let mut p = POINT::default();
    // SAFETY: plain queries on a window handle; a stale handle just fails.
    unsafe {
        if IsIconic(h).as_bool()
            || GetClientRect(h, &mut r).is_err()
            || !ClientToScreen(h, &mut p).as_bool()
        {
            return None;
        }
    }
    let (w, ht) = ((r.right - r.left) as u32, (r.bottom - r.top) as u32);
    (w > 0 && ht > 0).then_some((p.x, p.y, w, ht))
}

fn run(
    data_dir: PathBuf,
    files: Files,
    target: Target,
    inbox: Inbox,
    ready: std::sync::mpsc::Sender<Result<Nui, String>>,
) {
    // Raw input goes to one window per process and device type: the event
    // loop registers its own window for the mouse and keyboard, which takes
    // the game's raw mouse (its mouse camera) away. What was registered
    // before is put back.
    let raw_before = raw_input::registered();
    let mut event_loop = EventLoopBuilder::<Command>::with_user_event()
        .with_any_thread(true)
        .build();
    raw_input::restore(&raw_before);
    let window = match WindowBuilder::new()
        .with_title("AmericanM UI")
        .with_decorations(false)
        .with_transparent(true)
        .with_always_on_top(true)
        .with_visible(false)
        .with_focused(false)
        .with_skip_taskbar(true)
        .with_undecorated_shadow(false)
        .with_inner_size(tao::dpi::PhysicalSize::new(800, 600))
        .build(&event_loop)
    {
        Ok(w) => w,
        Err(e) => {
            let _ = ready.send(Err(format!("window: {e}")));
            return;
        }
    };
    let hwnd = HWND(window.hwnd() as *mut _);
    // Never activated, invisible to the mouse, not in Alt+Tab.
    // SAFETY: our own window's extended style.
    unsafe {
        let ex = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
        let add = (WS_EX_NOACTIVATE.0 | WS_EX_TRANSPARENT.0 | WS_EX_LAYERED.0 | WS_EX_TOOLWINDOW.0)
            as isize;
        SetWindowLongPtrW(hwnd, GWL_EXSTYLE, ex | add);
    }
    let _ = window.set_ignore_cursor_events(true);
    // Inside the game window: a child of it, so the pages are part of the
    // game's window (they move, hide and minimise with it and never sit
    // above other programs). `AMERICANM_NUI_TOPLEVEL=1` keeps the old
    // separate window that follows the game.
    let toplevel = std::env::var_os("AMERICANM_NUI_TOPLEVEL").is_some_and(|v| v == "1");
    let mut parent: Option<isize> = None;
    if !toplevel {
        let t0 = Instant::now();
        while parent.is_none() && t0.elapsed() < Duration::from_secs(120) {
            match target() {
                Some(g) if embed(hwnd, g) => parent = Some(g),
                _ => std::thread::sleep(Duration::from_millis(100)),
            }
        }
    }
    let mut context = WebContext::new(Some(data_dir));
    let _ = ready.send(Ok(Nui {
        proxy: event_loop.create_proxy(),
    }));

    let mut pages: HashMap<String, WebView> = HashMap::new();
    // The page that has the mouse and keyboard, if one does.
    let mut focused: Option<String> = None;
    let mut size = PhysicalSize::new(800u32, 600u32);
    let mut shown = false;
    let mut placed: Option<(i32, i32, u32, u32)> = None;
    let mut last_follow = Instant::now() - FOLLOW;
    // Debug aid: show whenever the target is visible, even behind other
    // windows (for checking a page without taking the focus).
    let always = std::env::var_os("AMERICANM_NUI_ALWAYS").is_some_and(|v| v == "1");
    let full = |s: PhysicalSize<u32>| Rect {
        position: PhysicalPosition::new(0, 0).into(),
        size: s.into(),
    };

    event_loop.run_return(|event, _, flow| {
        *flow = ControlFlow::WaitUntil(Instant::now() + FOLLOW);
        match event {
            Event::UserEvent(Command::Open { resource, path }) => {
                pages.remove(&resource);
                let files = files.clone();
                let (inbox, from) = (inbox.clone(), resource.clone());
                let url = format!("http://nui.localhost/{resource}/{path}");
                let built = WebViewBuilder::new_with_web_context(&mut context)
                    .with_transparent(true)
                    .with_bounds(full(size))
                    .with_custom_protocol("nui".into(), move |_, req| {
                        let found = split_request(req.uri().path())
                            .and_then(|(r, p)| files(&r, &p).map(|b| (b, mime(&p))));
                        match found {
                            Some((bytes, ty)) => Response::builder()
                                .header(CONTENT_TYPE, ty)
                                // Pages change with every build and a resource's
                                // files with every start: never from the cache.
                                .header(CACHE_CONTROL, "no-store")
                                .body(Cow::Owned(bytes)),
                            None => Response::builder()
                                .status(StatusCode::NOT_FOUND)
                                .body(Cow::Borrowed(&b""[..])),
                        }
                        .unwrap_or_else(|_| Response::new(Cow::Borrowed(&b""[..])))
                    })
                    .with_initialization_script(page_shim(&resource))
                    .with_ipc_handler(move |req| inbox(&from, req.into_body()))
                    .with_url(url)
                    .build_as_child(&window);
                if let Ok(w) = built {
                    if focused.as_ref() == Some(&resource) {
                        let _ = w.focus();
                    }
                    pages.insert(resource, w);
                }
            }
            Event::UserEvent(Command::Message { resource, json }) => {
                if let Some(w) = pages.get(&resource) {
                    let _ = w.evaluate_script(&message_script(&json));
                }
            }
            Event::UserEvent(Command::Close { resource }) => {
                pages.remove(&resource);
                if focused.as_ref() == Some(&resource) {
                    focused = None;
                    set_input(hwnd, false);
                }
            }
            Event::UserEvent(Command::Focus { resource }) => {
                set_input(hwnd, resource.is_some());
                match resource.as_ref().and_then(|r| pages.get(r)) {
                    Some(w) => {
                        let _ = w.focus();
                    }
                    None => {
                        if let Some(w) = focused.as_ref().and_then(|r| pages.get(r)) {
                            let _ = w.focus_parent();
                        }
                    }
                }
                focused = resource;
            }
            _ => {}
        }
        if last_follow.elapsed() < FOLLOW {
            return;
        }
        last_follow = Instant::now();
        if let Some(g) = parent {
            // A game window made anew (the old one gone): move in there.
            if let Some(now) = target()
                && now != g
                && embed(hwnd, now)
            {
                parent = Some(now);
                placed = None;
            }
            let g = parent.unwrap_or(g);
            let mut r = RECT::default();
            // SAFETY: queries on the game window; a stale handle just fails.
            let ok = unsafe { GetClientRect(HWND(g as *mut _), &mut r).is_ok() };
            let (w, h) = (
                (r.right - r.left).max(0) as u32,
                (r.bottom - r.top).max(0) as u32,
            );
            if ok && w > 0 && h > 0 && !pages.is_empty() {
                if size != PhysicalSize::new(w, h) {
                    size = PhysicalSize::new(w, h);
                    for p in pages.values() {
                        let _ = p.set_bounds(full(size));
                    }
                }
                // SAFETY: a query on our own window.
                let visible = unsafe { IsWindowVisible(hwnd).as_bool() };
                if placed != Some((0, 0, w, h)) || !shown || !visible {
                    placed = Some((0, 0, w, h));
                    // SAFETY: our child window, placed over the parent's client area.
                    unsafe {
                        let _ = SetWindowPos(
                            hwnd,
                            Some(HWND_TOP),
                            0,
                            0,
                            w as i32,
                            h as i32,
                            SWP_NOACTIVATE | SWP_SHOWWINDOW,
                        );
                    }
                    shown = true;
                }
            } else if shown {
                // SAFETY: as above.
                unsafe {
                    let _ = SetWindowPos(
                        hwnd,
                        None,
                        0,
                        0,
                        0,
                        0,
                        SWP_NOACTIVATE | SWP_HIDEWINDOW | SWP_NOMOVE | SWP_NOSIZE,
                    );
                }
                shown = false;
                placed = None;
            }
            return;
        }
        // Follow the game: same client rectangle, shown only while the game
        // (or this window) is in front and there is a page to show.
        // SAFETY: window queries and positioning without activation.
        let fg = unsafe { GetForegroundWindow() };
        let game = target();
        let place = game
            .filter(|&g| !pages.is_empty() && (always || fg.0 as isize == g || fg == hwnd))
            .and_then(client_rect);
        match place {
            Some((x, y, w, h)) => {
                if size != PhysicalSize::new(w, h) {
                    size = PhysicalSize::new(w, h);
                    for p in pages.values() {
                        let _ = p.set_bounds(full(size));
                    }
                }
                // Moved or raised only when needed: re-raising a topmost
                // window over the game every pass fights the game's own
                // topmost window and makes both flicker.
                let moved = placed != Some((x, y, w, h));
                let game = game.unwrap_or_default();
                // SAFETY: a query on our own window.
                let visible = unsafe { IsWindowVisible(hwnd).as_bool() };
                if !moved && shown && visible && above(hwnd, game) {
                    return;
                }
                placed = Some((x, y, w, h));
                // SAFETY: as above.
                unsafe {
                    let _ = SetWindowPos(
                        hwnd,
                        Some(HWND_TOPMOST),
                        x,
                        y,
                        w as i32,
                        h as i32,
                        SWP_NOACTIVATE | SWP_SHOWWINDOW,
                    );
                }
                shown = true;
            }
            None if shown => {
                // SAFETY: as above.
                unsafe {
                    let _ = SetWindowPos(
                        hwnd,
                        None,
                        0,
                        0,
                        0,
                        0,
                        SWP_NOACTIVATE | SWP_HIDEWINDOW | SWP_NOMOVE | SWP_NOSIZE,
                    );
                }
                shown = false;
                placed = None;
            }
            None => {}
        }
    });
}

/// The process's raw input registrations (see [`run`]).
mod raw_input {
    use windows::Win32::Foundation::HWND;
    use windows::Win32::UI::Input::{
        GetRegisteredRawInputDevices, RAWINPUTDEVICE, RIDEV_REMOVE, RegisterRawInputDevices,
    };

    const SIZE: u32 = size_of::<RAWINPUTDEVICE>() as u32;

    /// What is registered now.
    pub fn registered() -> Vec<RAWINPUTDEVICE> {
        let mut n = 0u32;
        // SAFETY: a size query (no buffer).
        unsafe { GetRegisteredRawInputDevices(None, &mut n, SIZE) };
        if n == 0 {
            return Vec::new();
        }
        let mut v = vec![RAWINPUTDEVICE::default(); n as usize];
        // SAFETY: room for `n` entries.
        let got = unsafe { GetRegisteredRawInputDevices(Some(v.as_mut_ptr()), &mut n, SIZE) };
        if got == u32::MAX {
            return Vec::new();
        }
        v.truncate(got as usize);
        v
    }

    /// Puts `before` back: its entries as they were, and anything registered
    /// since for another device type removed.
    pub fn restore(before: &[RAWINPUTDEVICE]) {
        let now = registered();
        let mut put: Vec<RAWINPUTDEVICE> = before.to_vec();
        for d in &now {
            let known = before
                .iter()
                .any(|b| b.usUsagePage == d.usUsagePage && b.usUsage == d.usUsage);
            if !known {
                put.push(RAWINPUTDEVICE {
                    usUsagePage: d.usUsagePage,
                    usUsage: d.usUsage,
                    dwFlags: RIDEV_REMOVE,
                    hwndTarget: HWND::default(),
                });
            }
        }
        if !put.is_empty() {
            // SAFETY: valid entries; a removal has no target window, as the
            // call requires.
            let _ = unsafe { RegisterRawInputDevices(&put, SIZE) };
        }
    }
}

/// The process's raw input registrations: (usage page, usage, target
/// window), for checking that the game kept its mouse.
pub fn raw_input_targets() -> Vec<(u16, u16, isize)> {
    raw_input::registered()
        .iter()
        .map(|d| (d.usUsagePage, d.usUsage, d.hwndTarget.0 as isize))
        .collect()
}
