//! `PerformHttpRequest(url, cb, method?, data?, headers?)`, FiveM's way for
//! server scripts to call web services. The request runs on a thread of its
//! own; a script thread waits for it and calls `cb(status, body, headers,
//! errorData)` on a later tick, so a slow service never holds the server.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use mlua::{Lua, Table};

/// Requests one resource may have in flight.
const MAX_IN_FLIGHT: usize = 32;
/// The most a response body may hold.
const MAX_BODY: u64 = 16 << 20;
const TIMEOUT: Duration = Duration::from_secs(30);

/// What came back: status (0 when there was no answer), body, headers,
/// error text.
type Outcome = (u16, Option<String>, Vec<(String, String)>, Option<String>);

#[derive(Default)]
struct Requests {
    next: u64,
    /// In flight (`None`) or done.
    slots: HashMap<u64, Option<Outcome>>,
}

const HTTP_LUA: &str = r#"
local start, poll = ...
function PerformHttpRequest(url, cb, method, data, headers)
    if type(url) ~= "string" then error("PerformHttpRequest needs a URL", 2) end
    if cb ~= nil and type(cb) ~= "function" then error("PerformHttpRequest: the callback must be a function", 2) end
    local id = start(url, method or "GET", data or "", headers or {})
    CreateThread(function()
        while true do
            local done, status, body, hdrs, err = poll(id)
            if done then
                if cb then cb(status, body, hdrs, err) end
                return
            end
            Wait(0)
        end
    end)
end
"#;

/// Puts `PerformHttpRequest` into `lua`'s globals.
pub fn install(lua: &Lua) -> mlua::Result<()> {
    let reqs: Arc<Mutex<Requests>> = Arc::default();
    let r = reqs.clone();
    let start = lua.create_function(
        move |_, (url, method, data, headers): (String, String, mlua::String, Table)| {
            if !(url.starts_with("http://") || url.starts_with("https://")) {
                return Err(mlua::Error::RuntimeError(format!(
                    "PerformHttpRequest: {url:?} is not an http(s) URL"
                )));
            }
            let mut hs = Vec::new();
            for pair in headers.pairs::<String, String>() {
                hs.push(pair?);
            }
            let data = data.as_bytes().to_vec();
            let mut g = r.lock().unwrap();
            let busy = g.slots.values().filter(|s| s.is_none()).count();
            if busy >= MAX_IN_FLIGHT {
                return Err(mlua::Error::RuntimeError(format!(
                    "PerformHttpRequest: {MAX_IN_FLIGHT} requests already in flight"
                )));
            }
            g.next += 1;
            let id = g.next;
            g.slots.insert(id, None);
            drop(g);
            let done = r.clone();
            let spawned = std::thread::Builder::new()
                .name("americanm-http".into())
                .spawn(move || {
                    let out = request(&url, &method.to_ascii_uppercase(), data, &hs);
                    if let Some(slot) = done.lock().unwrap().slots.get_mut(&id) {
                        *slot = Some(out);
                    }
                });
            if let Err(e) = spawned {
                r.lock()
                    .unwrap()
                    .slots
                    .insert(id, Some((0, None, Vec::new(), Some(e.to_string()))));
            }
            Ok(id)
        },
    )?;
    let poll = lua.create_function(move |lua, id: u64| {
        let mut g = reqs.lock().unwrap();
        if !matches!(g.slots.get(&id), Some(Some(_))) {
            return Ok(mlua::MultiValue::from_vec(vec![mlua::Value::Boolean(
                false,
            )]));
        }
        let (status, body, headers, err) = g.slots.remove(&id).flatten().expect("checked above");
        drop(g);
        let h = lua.create_table()?;
        for (k, v) in headers {
            h.set(k, v)?;
        }
        Ok(mlua::MultiValue::from_vec(vec![
            mlua::Value::Boolean(true),
            mlua::Value::Integer(status.into()),
            body.map_or(Ok(mlua::Value::Nil), |b| {
                lua.create_string(b).map(mlua::Value::String)
            })?,
            mlua::Value::Table(h),
            err.map_or(Ok(mlua::Value::Nil), |e| {
                lua.create_string(e).map(mlua::Value::String)
            })?,
        ]))
    })?;
    lua.load(HTTP_LUA)
        .set_name("=http")
        .call::<()>((start, poll))
}

fn request(url: &str, method: &str, data: Vec<u8>, headers: &[(String, String)]) -> Outcome {
    let fail = |e: String| (0, None, Vec::new(), Some(e));
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(TIMEOUT))
        .http_status_as_error(false)
        .allow_non_standard_methods(true)
        .build()
        .into();
    let mut req = ureq::http::Request::builder().method(method).uri(url);
    for (k, v) in headers {
        req = req.header(k, v);
    }
    let req = match req.body(data) {
        Ok(r) => r,
        Err(e) => return fail(e.to_string()),
    };
    let mut resp = match agent.run(req) {
        Ok(r) => r,
        Err(e) => return fail(e.to_string()),
    };
    let status = resp.status().as_u16();
    let headers = resp
        .headers()
        .iter()
        .filter_map(|(k, v)| Some((k.as_str().to_owned(), v.to_str().ok()?.to_owned())))
        .collect();
    let body = match resp
        .body_mut()
        .with_config()
        .limit(MAX_BODY)
        .read_to_string()
    {
        Ok(b) => b,
        Err(e) => return (status, None, headers, Some(e.to_string())),
    };
    if (200..400).contains(&status) {
        (status, Some(body), headers, None)
    } else {
        (status, None, headers, Some(body))
    }
}

#[cfg(test)]
mod tests {
    use crate::{Action, LuaResource};
    use std::io::{BufRead, BufReader, Read, Write};
    use std::time::{Duration, Instant};

    /// Answers `n` requests: `/echo` with the method and body, others 404.
    fn serve(n: usize) -> String {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = l.local_addr().unwrap();
        std::thread::spawn(move || {
            for s in l.incoming().take(n) {
                let mut s = s.unwrap();
                let mut r = BufReader::new(s.try_clone().unwrap());
                let mut first = String::new();
                r.read_line(&mut first).unwrap();
                let mut len = 0;
                let mut token = String::new();
                loop {
                    let mut h = String::new();
                    r.read_line(&mut h).unwrap();
                    let h = h.trim_end();
                    if h.is_empty() {
                        break;
                    }
                    let (k, v) = h.split_once(": ").unwrap();
                    match k.to_ascii_lowercase().as_str() {
                        "content-length" => len = v.parse().unwrap(),
                        "x-token" => token = v.into(),
                        _ => {}
                    }
                }
                let mut body = vec![0; len];
                r.read_exact(&mut body).unwrap();
                let mut parts = first.split(' ');
                let (method, path) = (parts.next().unwrap(), parts.next().unwrap());
                let (code, text) = if path == "/echo" {
                    (
                        "200 OK",
                        format!("{method} {token} {}", String::from_utf8_lossy(&body)),
                    )
                } else {
                    ("404 Not Found", "nope".into())
                };
                write!(
                    s,
                    "HTTP/1.1 {code}\r\nContent-Length: {}\r\nX-Kind: test\r\nConnection: close\r\n\r\n{text}",
                    text.len()
                )
                .unwrap();
            }
        });
        format!("http://{addr}")
    }

    #[test]
    fn requests_call_back_on_a_later_tick() {
        let base = serve(2);
        let r = LuaResource::new("web").unwrap();
        r.exec(
            "s.lua",
            &format!(
                r#"PerformHttpRequest("{base}/echo", function(code, body, headers, err)
                       print(code, body, headers["x-kind"], err)
                   end, "POST", json.encode({{ a = 1 }}), {{ ["X-Token"] = "t1" }})
                   PerformHttpRequest("{base}/missing", function(code, body, headers, err)
                       print(code, body, err)
                   end)
                   print(pcall(PerformHttpRequest, "ftp://x", print))"#
            ),
        )
        .unwrap();
        let mut lines = Vec::new();
        let t0 = Instant::now();
        while lines.len() < 2 && t0.elapsed() < Duration::from_secs(10) {
            std::thread::sleep(Duration::from_millis(10));
            let (acts, errs) = r.tick(Instant::now());
            assert!(errs.is_empty(), "{errs:?}");
            lines.extend(acts.into_iter().filter_map(|a| match a {
                Action::Log { text, .. } => Some(text),
                _ => None,
            }));
        }
        lines.sort();
        assert_eq!(
            lines,
            ["200\tPOST t1 {\"a\":1}\ttest\tnil", "404\tnil\tnope",]
        );
        assert_eq!(r.threads(), 0);
    }
}
