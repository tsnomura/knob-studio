//! The AutoHotkey runtime using the rules file and its ahk-http: status and control.
//!
//! Bundled `runtime/KnobStudio.ahk` receives the rules file path as its first
//! argument and creates a hidden window titled `knob-studio runtime: <path>`,
//! so we can match a running AutoHotkey instance to its rules file regardless
//! of where the script lives. Legacy setups running `main.ahk` next to
//! `knob_rules.ini` are still detected as a fallback.

use std::ffi::OsStr;
use std::io::{Read as _, Write as _};
use std::net::{Ipv4Addr, Ipv6Addr, SocketAddr, TcpStream};
use std::os::windows::ffi::OsStrExt as _;
use std::path::{Path, PathBuf};
use std::process::Command;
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

/// Bundled entry script under `runtime/`.
pub const BUNDLED_SCRIPT_NAME: &str = "KnobStudio.ahk";
/// Legacy script next to `knob_rules.ini`.
pub const LEGACY_SCRIPT: &str = "main.ahk";
/// Title prefix of hidden marker window created by `runtime/ResolveKnob.ahk`.
const RUNTIME_WINDOW_PREFIX: &str = "knob-studio runtime: ";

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
    let script = find_script(rules_file);
    let (http_v4, http_v6) = match http_port {
        Some(port) => (
            is_ahk_http(SocketAddr::from((Ipv4Addr::LOCALHOST, port))),
            is_ahk_http(SocketAddr::from((Ipv6Addr::LOCALHOST, port))),
        ),
        None => (false, false),
    };
    Status { script, http_v4, http_v6 }
}

/// Locates bundled `runtime/KnobStudio.ahk` next to executable (Scoop / release zip)
/// or in the source tree (`cargo run` / local build).
pub fn bundled_script() -> Option<PathBuf> {
    if let Ok(exe) = std::env::current_exe()
        && let Some(exe_dir) = exe.parent()
    {
        let direct = exe_dir.join("runtime").join(BUNDLED_SCRIPT_NAME);
        if direct.is_file() {
            return Some(direct);
        }
        if let Some(repo_root) = exe_dir.parent().and_then(Path::parent) {
            let dev = repo_root.join("runtime").join(BUNDLED_SCRIPT_NAME);
            if dev.is_file() {
                return Some(dev);
            }
        }
    }
    let manifest = Path::new(env!("CARGO_MANIFEST_DIR")).join("runtime").join(BUNDLED_SCRIPT_NAME);
    manifest.is_file().then_some(manifest)
}

/// Label of script that `start_for_rules` will launch.
pub fn start_label() -> &'static str {
    if bundled_script().is_some() { BUNDLED_SCRIPT_NAME } else { LEGACY_SCRIPT }
}

/// Starts bundled `KnobStudio.ahk "<rules_file>"`, falling back to legacy `main.ahk`
/// next to `rules_file` if the bundled runtime is not present.
pub fn start_for_rules(rules_file: &Path) -> Result<PathBuf> {
    if let Some(script) = bundled_script() {
        launch_script(&script, Some(rules_file))?;
        return Ok(script);
    }
    let legacy = rules_file.with_file_name(LEGACY_SCRIPT);
    launch_script(&legacy, None)?;
    Ok(legacy)
}

/// Candidate AutoHotkey v2 executables in priority order.
///
/// Launching `AutoHotkey64.exe` directly ensures command-line arguments such as
/// the `knob_rules.ini` path are preserved (unlike `ShellExecuteW`, which drops
/// `lpParameters` when opening a document association).
fn find_ahk_v2_candidates() -> Vec<PathBuf> {
    let mut candidates = vec![PathBuf::from("AutoHotkey64.exe")];
    if let Some(scoop) = std::env::var_os("SCOOP") {
        candidates.push(PathBuf::from(scoop).join(r"apps\autohotkey\current\v2\AutoHotkey64.exe"));
    }
    if let Some(profile) = std::env::var_os("USERPROFILE") {
        candidates.push(PathBuf::from(profile).join(r"scoop\apps\autohotkey\current\v2\AutoHotkey64.exe"));
    }
    candidates.push(PathBuf::from(r"C:\Program Files\AutoHotkey\v2\AutoHotkey64.exe"));
    candidates.push(PathBuf::from(r"C:\Program Files\AutoHotkey\AutoHotkey64.exe"));
    if let Some(local) = std::env::var_os("LOCALAPPDATA") {
        candidates.push(PathBuf::from(local).join(r"Programs\AutoHotkey\v2\AutoHotkey64.exe"));
    }
    candidates.push(PathBuf::from("AutoHotkey32.exe"));
    candidates
}

/// Runs an `.ahk` script with AutoHotkey v2 directly so arguments are preserved,
/// falling back to the `.ahk` file association only if no executable is found.
fn launch_script(script: &Path, rules_file: Option<&Path>) -> Result<()> {
    if !script.is_file() {
        bail!("{} がありません", script.display());
    }
    let work_dir = rules_file
        .and_then(Path::parent)
        .or_else(|| script.parent())
        .unwrap_or(Path::new("."));

    for exe in find_ahk_v2_candidates() {
        if exe.components().count() > 1 && !exe.is_file() {
            continue;
        }
        let mut cmd = Command::new(&exe);
        cmd.arg(script).current_dir(work_dir);
        if let Some(rules) = rules_file {
            cmd.arg(rules);
        }
        if cmd.spawn().is_ok() {
            return Ok(());
        }
    }

    let wide = |s: &OsStr| s.encode_wide().chain([0]).collect::<Vec<u16>>();
    let file = wide(script.as_os_str());
    let dir = wide(work_dir.as_os_str());
    let verb = wide(OsStr::new("open"));
    let params = rules_file.map(|p| wide(OsStr::new(&format!("\"{}\"", p.display()))));
    let params_ptr = params.as_ref().map_or(ptr::null(), |v| v.as_ptr());

    let result = unsafe {
        ShellExecuteW(
            ptr::null_mut(),
            verb.as_ptr(),
            file.as_ptr(),
            params_ptr,
            dir.as_ptr(),
            SW_SHOWNORMAL,
        )
    };
    if result as isize > 32 {
        return Ok(());
    }

    bail!("{} を起動できません（エラー {}。AutoHotkey v2 が必要です）", script.display(), result as isize);
}

/// Finds running AutoHotkey script handling `rules_file`.
///
/// First matches the hidden marker window `knob-studio runtime: <rules_file>` by PID
/// to its `AutoHotkey` main window; if none, falls back to any running script living
/// in the same directory as `rules_file` (`main.ahk` preferred).
fn find_script(rules_file: &Path) -> Option<Script> {
    let (ahk_windows, markers) = enum_ahk_windows();

    if let Some((pid, _)) = markers.into_iter().find(|(_, target)| same_path(target, rules_file))
        && let Some((_, script)) = ahk_windows.iter().find(|(p, _)| *p == pid)
    {
        return Some(script.clone());
    }

    let dir = rules_file.parent()?;
    let mut scripts: Vec<Script> = ahk_windows
        .into_iter()
        .map(|(_, s)| s)
        .filter(|s| s.path.parent().is_some_and(|p| same_path(p, dir)))
        .collect();
    scripts.sort_by_key(|s| s.path.file_name() != Some(OsStr::new(LEGACY_SCRIPT)));
    scripts.into_iter().next()
}

fn enum_ahk_windows() -> (Vec<(u32, Script)>, Vec<(u32, PathBuf)>) {
    type Pair = (Vec<(u32, Script)>, Vec<(u32, PathBuf)>);

    unsafe extern "system" fn visit(hwnd: HWND, lparam: LPARAM) -> BOOL {
        let (scripts, markers) = unsafe { &mut *(lparam as *mut Pair) };
        let mut class = [0u16; 32];
        let clen = unsafe { GetClassNameW(hwnd, class.as_mut_ptr(), class.len() as i32) }.max(0) as usize;
        let class_name = String::from_utf16_lossy(&class[..clen]);

        let mut title = [0u16; 1024];
        let tlen = unsafe { GetWindowTextW(hwnd, title.as_mut_ptr(), title.len() as i32) }.max(0) as usize;
        if tlen == 0 {
            return 1;
        }
        let title_str = String::from_utf16_lossy(&title[..tlen]);

        if class_name == "AutoHotkey" {
            if let Some((path, _)) = title_str.rsplit_once(" - AutoHotkey") {
                let mut pid = 0;
                unsafe { GetWindowThreadProcessId(hwnd, &mut pid) };
                scripts.push((pid, Script { hwnd: hwnd as isize, path: PathBuf::from(path) }));
            }
        } else if let Some(rules_path) = title_str.strip_prefix(RUNTIME_WINDOW_PREFIX) {
            let mut pid = 0;
            unsafe { GetWindowThreadProcessId(hwnd, &mut pid) };
            markers.push((pid, PathBuf::from(rules_path)));
        }
        1
    }

    let mut pair: Pair = (Vec::new(), Vec::new());
    unsafe { EnumWindows(Some(visit), &mut pair as *mut Pair as LPARAM) };
    pair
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

    #[test]
    fn bundled_runtime_exists_in_repo() {
        let script = bundled_script().expect("runtime/KnobStudio.ahk should exist");
        assert!(script.ends_with(r"runtime\KnobStudio.ahk"));
    }

    #[test]
    fn ahk_v2_candidates_include_scoop_path() {
        let candidates = find_ahk_v2_candidates();
        if let Some(profile) = std::env::var_os("USERPROFILE") {
            let expected = PathBuf::from(profile).join(r"scoop\apps\autohotkey\current\v2\AutoHotkey64.exe");
            assert!(candidates.contains(&expected), "{candidates:?}");
        }
        assert_eq!(candidates.first().map(PathBuf::as_path), Some(Path::new("AutoHotkey64.exe")));
    }
}
