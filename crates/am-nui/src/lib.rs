//! Resource UI pages over the game, FiveM's "NUI" idea.
//!
//! One window on its own thread: transparent, without a frame, always on
//! top, invisible to the mouse and never activated, so the game keeps the
//! keyboard and mouse. It holds one transparent WebView2 page per resource
//! (`wry`, the system's Edge runtime; no bundled browser) and follows the
//! game window's client area, shown only while the game is in front.
//!
//! Pages load from `nui://<resource>/<path>` (served by the host's
//! [`Files`] callback, never from disk paths or the network), and receive
//! messages as `window` `message` events with the JSON as `event.data`:
//!
//! ```js
//! window.addEventListener("message", (e) => console.log(e.data.kmh));
//! ```

/// A resource file's bytes: `(resource, path)`, or `None`.
pub type Files = std::sync::Arc<dyn Fn(&str, &str) -> Option<Vec<u8>> + Send + Sync>;
/// The window to follow (its `HWND`), or `None` while it does not exist.
pub type Target = std::sync::Arc<dyn Fn() -> Option<isize> + Send + Sync>;

#[derive(Debug, Clone, PartialEq)]
pub enum Command {
    /// Shows the page `path` of `resource` (replacing any page it had).
    Open {
        resource: String,
        path: String,
    },
    /// Delivers one JSON message to the resource's page.
    Message {
        resource: String,
        json: String,
    },
    Close {
        resource: String,
    },
    /// Gives the mouse and keyboard to one page (a menu, a console) or,
    /// with `None`, back to the game. While a page has them the overlay
    /// takes clicks and keys instead of letting them through.
    Focus {
        resource: Option<String>,
    },
}

/// What a page sent with `window.ipc.postMessage(text)`: called with the
/// page's resource and the text, on the overlay thread.
pub type Inbox = std::sync::Arc<dyn Fn(&str, String) + Send + Sync>;

/// The script delivered to a page for a message.
pub fn message_script(json: &str) -> String {
    format!("window.dispatchEvent(new MessageEvent('message',{{data:{json}}}));")
}

/// Content type by file extension.
pub fn mime(path: &str) -> &'static str {
    let ext = path.rsplit('.').next().unwrap_or("").to_ascii_lowercase();
    match ext.as_str() {
        "html" | "htm" => "text/html; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "js" | "mjs" => "text/javascript; charset=utf-8",
        "json" => "application/json",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "webp" => "image/webp",
        "gif" => "image/gif",
        "woff" => "font/woff",
        "woff2" => "font/woff2",
        "ttf" => "font/ttf",
        "ogg" => "audio/ogg",
        "mp3" => "audio/mpeg",
        _ => "application/octet-stream",
    }
}

/// `/<resource>/<path>` of a request URL path, decoded; `None` for anything
/// that tries to leave the resource.
pub fn split_request(url_path: &str) -> Option<(String, String)> {
    let decoded = percent_decode(url_path.trim_start_matches('/'))?;
    let (res, path) = decoded.split_once('/')?;
    let ok = !res.is_empty()
        && !path.is_empty()
        && !path
            .split('/')
            .any(|p| p.is_empty() || p == "." || p == "..")
        && !path.contains('\\')
        && !path.contains(':');
    ok.then(|| (res.to_owned(), path.to_owned()))
}

fn percent_decode(s: &str) -> Option<String> {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' {
            let h = std::str::from_utf8(b.get(i + 1..i + 3)?).ok()?;
            out.push(u8::from_str_radix(h, 16).ok()?);
            i += 3;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

#[cfg(windows)]
mod win;
#[cfg(windows)]
pub use win::{Nui, raw_input_targets, start};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn requests_stay_inside_the_resource() {
        assert_eq!(
            split_request("/carhud/html/index.html"),
            Some(("carhud".into(), "html/index.html".into()))
        );
        assert_eq!(
            split_request("/carhud/html/my%20file.css"),
            Some(("carhud".into(), "html/my file.css".into()))
        );
        for bad in [
            "/carhud/../other/x.html",
            "/carhud/%2e%2e/x",
            "/carhud/a//b",
            "/carhud/",
            "/carhud",
            "/carhud/C:/x",
            "/carhud/a\\b",
            "/carhud/%zz",
        ] {
            assert_eq!(split_request(bad), None, "{bad}");
        }
    }

    #[test]
    fn messages_and_types() {
        assert_eq!(
            message_script(r#"{"kmh":90}"#),
            r#"window.dispatchEvent(new MessageEvent('message',{data:{"kmh":90}}));"#
        );
        assert_eq!(mime("a/b.CSS"), "text/css; charset=utf-8");
        assert_eq!(mime("x"), "application/octet-stream");
    }
}

/// The script every page gets before its own: FiveM's page API.
/// `GetParentResourceName()` names the page's resource, and
/// `fetch("https://<resource>/<name>", { method: "POST", body })` becomes a
/// call to that resource's `RegisterNUICallback(name, …)`, answered with
/// what the script passes to `cb`. Other fetches are left alone.
pub fn page_shim(resource: &str) -> String {
    let res = serde_json_str(resource);
    format!(
        r#"(() => {{
  const RES = {res};
  window.GetParentResourceName = () => RES;
  const waiting = new Map();
  let next = 0;
  window.addEventListener("message", (e) => {{
    const d = e.data;
    if (d && typeof d === "object" && "__nuiReply" in d) {{
      const done = waiting.get(d.__nuiReply);
      if (done) {{ waiting.delete(d.__nuiReply); done(d.data); }}
      e.stopImmediatePropagation();
    }}
  }}, true);
  const plain = window.fetch.bind(window);
  window.fetch = (url, opts) => {{
    const m = /^https?:\/\/([^/]+)\/([^?#]+)/.exec(String(url && url.url || url));
    if (!m || m[1] !== RES || !window.ipc) return plain(url, opts);
    const id = ++next;
    let data = null;
    const body = opts && opts.body;
    if (typeof body === "string") {{ try {{ data = JSON.parse(body); }} catch (_) {{ data = body; }} }}
    window.ipc.postMessage(JSON.stringify({{ __nui: decodeURIComponent(m[2]), id, data }}));
    return new Promise((resolve) => waiting.set(id, (v) => resolve(new Response(
      JSON.stringify(v === undefined ? null : v),
      {{ headers: {{ "Content-Type": "application/json" }} }}))));
  }};
}})();"#
    )
}

/// `s` as a JavaScript string literal.
fn serde_json_str(s: &str) -> String {
    let mut out = String::from("\"");
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            c if (c as u32) < 0x20 || c == '\u{2028}' || c == '\u{2029}' || c == '<' => {
                out.push_str(&format!("\\u{:04x}", c as u32))
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

#[cfg(test)]
mod shim_tests {
    use super::*;

    #[test]
    fn the_shim_names_its_resource_safely() {
        let s = page_shim("chat");
        assert!(s.contains(r#"const RES = "chat";"#));
        let escaped = page_shim("a\"</script>");
        assert!(escaped.contains("\"a\\\"\\u003c/script>\""), "{escaped}");
    }
}
