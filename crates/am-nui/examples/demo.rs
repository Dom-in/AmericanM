//! Shows a resource's UI page over the desktop (or a window whose title
//! contains the given text) and feeds it made-up vehicle messages.
//!
//! ```text
//! demo <resource-dir> <resource-name> [window-title-part] [seconds] [focus]
//! ```
//! Set `AMERICANM_NUI_ALWAYS=1` to show it without that window in front.

#[cfg(windows)]
fn main() {
    use std::sync::Arc;
    use windows::Win32::UI::WindowsAndMessaging::{FindWindowW, GetDesktopWindow};
    let args: Vec<String> = std::env::args().skip(1).collect();
    let dir = std::path::PathBuf::from(&args[0]);
    let name = args[1].clone();
    let title = args.get(2).cloned().filter(|t| t != "-");
    let secs: u64 = args.get(3).and_then(|s| s.parse().ok()).unwrap_or(8);
    // `focus` as the fifth argument: the page takes the keyboard after 4 s.
    let focus = args.get(4).is_some_and(|a| a == "focus");
    let mut focused = false;
    let page = {
        let m = std::fs::read_to_string(dir.join("resource.toml")).unwrap();
        m.lines()
            .find_map(|l| {
                l.strip_prefix("ui_page = ")
                    .map(|v| v.trim_matches('"').to_owned())
            })
            .expect("ui_page")
    };
    let root = dir.clone();
    let files: am_nui::Files = Arc::new(move |_, p| std::fs::read(root.join(p)).ok());
    let target: am_nui::Target = Arc::new(move || {
        // SAFETY: plain window lookups.
        unsafe {
            match &title {
                Some(t) => FindWindowW(None, &windows::core::HSTRING::from(t.as_str()))
                    .ok()
                    .map(|h| h.0 as isize),
                None => Some(GetDesktopWindow().0 as isize),
            }
        }
    });
    let tmp = std::env::temp_dir().join("americanm-nui-demo");
    let nui = am_nui::start(
        tmp,
        files,
        target,
        std::sync::Arc::new(|res, text| println!("{res}: {text}")),
    )
    .expect("overlay");
    nui.send(am_nui::Command::Open {
        resource: name.clone(),
        path: page,
    });
    let start = std::time::Instant::now();
    while start.elapsed().as_secs() < secs {
        std::thread::sleep(std::time::Duration::from_millis(50));
        let t = start.elapsed().as_secs_f32();
        if focus && !focused && t >= 4.0 {
            focused = true;
            nui.send(am_nui::Command::Focus {
                resource: Some(name.clone()),
            });
        }
        let kmh = (t * 30.0) as i32 % 260;
        let json = format!(
            r#"{{"show":true,"speed":{kmh},"units":"kmh","dir":"NE","deg":{},"seat":"driver"}}"#,
            (t * 20.0) as i32 % 360
        );
        nui.send(am_nui::Command::Message {
            resource: name.clone(),
            json,
        });
    }
}

#[cfg(not(windows))]
fn main() {}
