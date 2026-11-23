//! The AutoHotkey script using the rules file and its ahk-http: status and control.
//!
//! The script is found by its hidden main window (class `AutoHotkey`, title
//! `<script path> - AutoHotkey v2...`) and must live next to the rules file,
//! since ResolveKnob.ahk reads `A_ScriptDir\knob_rules.ini`.

use std::ffi::OsStr;
use std::io::{Read as _, Write as _};
use std::net::{Ipv4Addr, Ipv6Addr, SocketAddr, TcpStream};
use std::os::windows::ffi::OsStrExt as _;
use std::path::{Path, PathBuf};
use std::ptr;
use std::time::Duration;

use anyhow::{Result, bail};
use windows_sys::Win32::Foundation::{BOOL, CloseHandle, HWND, LPARAM};
use windows_sys::Win32::System::Threading::{
    OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
};
use windows_sys::Win32::UI::Shell::ShellExecuteW;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GetClassNameW, GetWindowTextLengthW, GetWindowTextW, GetWindowThreadProcessId,
    IsWindowVisible, PostMessageW, SW_SHOWNORMAL, WM_COMMAND,
};

/// Tray menu commands of AutoHotkey main window.
const ID_TRAY_RELOADSCRIPT: usize = 65303;
const ID_TRAY_EXIT: usize = 65307;

/// Script started when none is running.
pub const DEFAULT_SCRIPT: &str = "main.ahk";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Script {
    /// Main window, kept as integer to pass between threads.
    hwnd: isize,
    pub path: PathBuf,
}

impl Script {
    pub fn reload(&self) -> Result<()> {
        self.command(ID_TRAY_RELOADSCRIPT)
    }

    pub fn stop(&self) -> Result<()> {
        self.command(ID_TRAY_EXIT)
    }

    fn command(&self, id: usize) -> Result<()> {
        if unsafe { PostMessageW(self.hwnd as HWND, WM_COMMAND, id, 0) } == 0 {
            bail!("{} に指示を送れません（管理者として動いている？）", self.path.display());
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Status {
    pub script: Option<Script>,
    pub http_v4: bool,
    pub http_v6: bool,
}

pub fn status(rules_file: &Path, http_port: Option<u16>) -> Status {
    let script = rules_file.parent().and_then(find_script);
    let (http_v4, http_v6) = match http_port {
        Some(port) => (
            is_ahk_http(SocketAddr::from((Ipv4Addr::LOCALHOST, port))),
            is_ahk_http(SocketAddr::from((Ipv6Addr::LOCALHOST, port))),
        ),
        None => (false, false),
    };
    Status { script, http_v4, http_v6 }
}

/// Runs script with its file association (AutoHotkey).
pub fn start(script: &Path) -> Result<()> {
    if !script.is_file() {
        bail!("{} がありません", script.display());
    }
    let wide = |s: &OsStr| s.encode_wide().chain([0]).collect::<Vec<u16>>();
    let file = wide(script.as_os_str());
    let dir = wide(script.parent().unwrap_or(Path::new(".")).as_os_str());
    let verb = wide(OsStr::new("open"));
    let result = unsafe { ShellExecuteW(ptr::null_mut(), verb.as_ptr(), file.as_ptr(), ptr::null(), dir.as_ptr(), SW_SHOWNORMAL) };
    // Values up to 32 are errors.
    if result as isize <= 32 {
        bail!("{} を起動できません（エラー {}）", script.display(), result as isize);
    }
    Ok(())
}

/// Running script in `dir`, `main.ahk` first if there are several.
fn find_script(dir: &Path) -> Option<Script> {
    let mut scripts: Vec<Script> = running_scripts().into_iter()
        .filter(|s| s.path.parent().is_some_and(|p| same_path(p, dir)))
        .collect();
    scripts.sort_by_key(|s| s.path.file_name() != Some(OsStr::new(DEFAULT_SCRIPT)));
    scripts.into_iter().next()
}

fn running_scripts() -> Vec<Script> {
    unsafe extern "system" fn add(hwnd: HWND, lparam: LPARAM) -> BOOL {
        let scripts = unsafe { &mut *(lparam as *mut Vec<Script>) };
        let mut class = [0u16; 32];
        let len = unsafe { GetClassNameW(hwnd, class.as_mut_ptr(), class.len() as i32) }.max(0) as usize;
        if String::from_utf16_lossy(&class[..len]) == "AutoHotkey" {
            let mut title = [0u16; 1024];
            let len = unsafe { GetWindowTextW(hwnd, title.as_mut_ptr(), title.len() as i32) }.max(0) as usize;
            if let Some((path, _)) = String::from_utf16_lossy(&title[..len]).rsplit_once(" - AutoHotkey") {
                scripts.push(Script { hwnd: hwnd as isize, path: PathBuf::from(path) });
            }
        }
        1
    }

    let mut scripts = Vec::new();
    unsafe { EnumWindows(Some(add), &mut scripts as *mut Vec<Script> as LPARAM) };
    scripts
}

/// Executable names of visible titled windows, for picking apps of rules.
pub fn window_exes() -> Vec<String> {
    unsafe extern "system" fn add(hwnd: HWND, lparam: LPARAM) -> BOOL {
        let exes = unsafe { &mut *(lparam as *mut Vec<String>) };
        if unsafe { IsWindowVisible(hwnd) } == 0 || unsafe { GetWindowTextLengthW(hwnd) } == 0 {
            return 1;
        }
        let mut pid = 0;
        unsafe { GetWindowThreadProcessId(hwnd, &mut pid) };
        if let Some(exe) = process_exe(pid) {
            exes.push(exe);
        }
        1
    }

    let mut exes: Vec<String> = Vec::new();
    unsafe { EnumWindows(Some(add), &mut exes as *mut Vec<String> as LPARAM) };
    exes.sort_by_key(|e| e.to_lowercase());
    exes.dedup_by(|a, b| a.eq_ignore_ascii_case(b));
    exes
}

/// File name of process executable.
fn process_exe(pid: u32) -> Option<String> {
    let process = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
    if process.is_null() {
        return None;
    }
    let mut path = [0u16; 1024];
    let mut len = path.len() as u32;
    let ok = unsafe { QueryFullProcessImageNameW(process, PROCESS_NAME_WIN32, path.as_mut_ptr(), &mut len) };
    unsafe { CloseHandle(process) };
    if ok == 0 {
        return None;
    }
    let path = PathBuf::from(String::from_utf16_lossy(&path[..len as usize]));
    path.file_name().map(|n| n.to_string_lossy().into_owned())
}

fn same_path(a: &Path, b: &Path) -> bool {
    let normalize = |p: &Path| p.to_string_lossy().trim_end_matches(['\\', '/']).replace('/', "\\").to_lowercase();
    normalize(a) == normalize(b)
}

/// `GET /` answers "ahk-http".
fn is_ahk_http(addr: SocketAddr) -> bool {
    let timeout = Duration::from_millis(300);
    let Ok(mut stream) = TcpStream::connect_timeout(&addr, timeout) else { return false };
    let _ = stream.set_read_timeout(Some(timeout));
    let _ = stream.set_write_timeout(Some(timeout));
    if stream.write_all(b"GET / HTTP/1.0\r\nHost: localhost\r\n\r\n").is_err() {
        return false;
    }
    let mut response = String::new();
    let _ = stream.take(4096).read_to_string(&mut response);
    response.starts_with("HTTP/1.") && response.contains(" 200 ") && response.ends_with("ahk-http\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_compare_like_windows() {
        assert!(same_path(Path::new(r"C:\Users\nomu\ahk"), Path::new(r"c:\users\NOMU\ahk\")));
        assert!(same_path(Path::new("C:/Users/nomu/ahk"), Path::new(r"C:\Users\nomu\ahk")));
        assert!(!same_path(Path::new(r"C:\Users\nomu\ahk"), Path::new(r"C:\Users\nomu\ahk2")));
    }
}
