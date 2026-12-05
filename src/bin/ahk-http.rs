//! LAN から HTTP で受けたアクション名を、常駐している AutoHotkey スクリプト（HttpBridge.ahk）へ
//! WM_COPYDATA で渡す。スクリプトは knob_rules.ini のトリガー `http:<name>` のルールを実行する。
//!
//!   ahk-http <knob_rules.ini>   [Http] の Port で待ち受け、Token で認証する
//!
//!   POST /action/<name>        押してすぐ離す。Authorization: Bearer <token>（または ?token=<token>）
//!   POST /action/<name>/down   押す。押している間は送り直す（途切れると AHK が離した扱いにする）
//!   POST /action/<name>/up     離す
//!   GET  /panel?token=<token>  タブレット用のボタンパネル（src/panel.rs）
//!
//! 204 実行した / 401 トークン違い / 404 ルールが無い / 503 スクリプトが動いていない
//!
//! 起動と終了は HttpBridge.ahk が行う。ini が変わると AHK が再読み込みし、そのとき起動し直される。

#[allow(dead_code)]
#[path = "../ahk.rs"]
mod ahk;
#[allow(dead_code)]
#[path = "../panel.rs"]
mod panel;

use std::{collections::HashSet, env, io::Cursor, path::PathBuf, ptr, sync::Arc};

use anyhow::{Context as _, anyhow, bail};
use tiny_http::{Header, Method, Request, Response, Server};
use windows_sys::Win32::{
    System::DataExchange::COPYDATASTRUCT,
    UI::WindowsAndMessaging::{FindWindowW, SMTO_ABORTIFHUNG, SendMessageTimeoutW, WM_COPYDATA},
};

use crate::ahk::{AhkRules, HTTP_PREFIX, is_http_name};

/// HttpBridge.ahk が作る隠しウィンドウのタイトル
const WINDOW_TITLE: &str = "ahk-http bridge";
/// 他の WM_COPYDATA と区別するための dwData（"AHKH"）
const COPYDATA_MAGIC: usize = 0x4148_4B48;
const SEND_TIMEOUT_MS: u32 = 2000;

fn main() -> anyhow::Result<()> {
    let path = PathBuf::from(env::args_os().nth(1).context("usage: ahk-http <knob_rules.ini>")?);
    let rules = AhkRules::load(&path)?;
    let token = rules.http_token.trim().to_owned();
    if token.is_empty() {
        bail!("[Http] Token is empty in {}", path.display());
    }
    // AHK が再読み込みすると起動し直されるので、ルールの有無は起動時のもので足りる
    let used: HashSet<&str> = rules.all_rules()
        .flat_map(|r| r.trigger_keys())
        .filter_map(|key| key.strip_prefix(HTTP_PREFIX))
        .collect();
    let site = Arc::new(Site { panel: panel::html(|name| used.contains(name)), token });

    // <pc>.local resolves to IPv6 addresses first, and clients that don't fall
    // back to IPv4 fail unless we listen there too. On Windows `[::]` is
    // IPv6-only, so IPv4 needs its own socket.
    let v4 = listen(&format!("0.0.0.0:{}", rules.http_port))?;
    match listen(&format!("[::]:{}", rules.http_port)) {
        Ok(v6) => {
            let site = site.clone();
            std::thread::spawn(move || serve(&v6, &site));
        }
        // IPv4 alone still works when IPv6 is disabled on this PC.
        Err(e) => eprintln!("{e:#}"),
    }
    serve(&v4, &site);
    Ok(())
}

struct Site {
    token: String,
    panel: String,
}

fn listen(bind: &str) -> anyhow::Result<Server> {
    let server = Server::http(bind).map_err(|e| anyhow!("cannot listen on {bind}: {e}"))?;
    println!("ahk-http listening on http://{bind}");
    Ok(server)
}

fn serve(server: &Server, site: &Site) {
    for request in server.incoming_requests() {
        handle(request, site);
    }
}

fn text(status: u16, body: impl Into<String>) -> Response<Cursor<Vec<u8>>> {
    Response::from_string(body).with_status_code(status)
}

fn handle(request: Request, site: &Site) {
    let remote = request.remote_addr().map(|a| a.to_string()).unwrap_or_default();
    let (path, query) = request.url().split_once('?').unwrap_or((request.url(), ""));
    let path = path.to_owned();
    let get = request.method() == &Method::Get;

    let response = if get && path == "/" {
        // 届くかどうかの確認用。認証なし
        text(200, "ahk-http\n")
    } else if path == "/panel" {
        if !get {
            text(405, "use GET\n")
        } else if !authorized(&request, query, &site.token) {
            text(401, "bad token: open /panel?token=<token>\n")
        } else {
            let header = |name: &str, value: &str| Header::from_bytes(name, value).unwrap();
            Response::from_string(site.panel.as_str())
                .with_header(header("Content-Type", "text/html; charset=utf-8"))
                .with_header(header("Cache-Control", "no-store"))
        }
    } else if let Some(action) = path.strip_prefix("/action/") {
        let (name, op) = match action.rsplit_once('/') {
            Some((name, "down")) => (name, Some("down")),
            Some((name, "up")) => (name, Some("up")),
            Some(_) => (action, None),
            None => (action, Some("tap")),
        };
        if request.method() != &Method::Post {
            text(405, "use POST\n")
        } else if !authorized(&request, query, &site.token) {
            text(401, "bad token\n")
        } else if !is_http_name(name) || op.is_none() {
            text(400, "bad action name\n")
        } else {
            match fire(op.unwrap(), name) {
                Ok(true) => text(204, ""),
                Ok(false) => text(404, format!("no rule for http:{name}\n")),
                Err(FireError::NotRunning) => text(503, "AutoHotkey script is not running\n"),
                Err(FireError::Timeout) => text(504, "AutoHotkey script did not answer\n"),
            }
        }
    } else {
        text(404, "not found\n")
    };

    println!("{remote} {} {path} -> {}", request.method(), response.status_code().0);
    let _ = request.respond(response);
}

fn authorized(request: &Request, query: &str, token: &str) -> bool {
    let from_header = request
        .headers()
        .iter()
        .find(|h| h.field.equiv("Authorization"))
        .and_then(|h| h.value.as_str().strip_prefix("Bearer "));
    let from_query = query.split('&').find_map(|kv| kv.strip_prefix("token="));
    from_header
        .or(from_query)
        .is_some_and(|given| constant_time_eq(given.trim().as_bytes(), token.as_bytes()))
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0, |acc, (x, y)| acc | (x ^ y)) == 0
}

enum FireError {
    NotRunning,
    Timeout,
}

/// スクリプトに `http:<name>` を使うルールがあれば true（up は常に true）。
/// スクリプトには "<op> <name>"（op は tap / down / up）を送る。
fn fire(op: &str, name: &str) -> Result<bool, FireError> {
    let title: Vec<u16> = WINDOW_TITLE.encode_utf16().chain([0]).collect();
    let hwnd = unsafe { FindWindowW(ptr::null(), title.as_ptr()) };
    if hwnd.is_null() {
        return Err(FireError::NotRunning);
    }

    let data: Vec<u16> = format!("{op} {name}").encode_utf16().collect();
    let cds = COPYDATASTRUCT {
        dwData: COPYDATA_MAGIC,
        cbData: (data.len() * 2) as u32,
        lpData: data.as_ptr() as *mut _,
    };
    let mut result = 0usize;
    let ok = unsafe {
        SendMessageTimeoutW(
            hwnd,
            WM_COPYDATA,
            0,
            &cds as *const _ as isize,
            SMTO_ABORTIFHUNG,
            SEND_TIMEOUT_MS,
            &mut result,
        )
    };
    if ok == 0 {
        return Err(FireError::Timeout);
    }
    Ok(result == 1)
}
