//! Processus et fenêtres : retrouver l'app qui joue, son exe, et la mettre au premier plan.

use std::collections::HashSet;
use windows::{
    core::PWSTR,
    Win32::{
        Foundation::*,
        System::{Diagnostics::ToolHelp::*, Threading::*},
        UI::WindowsAndMessaging::*,
    },
};

pub struct Proc {
    pub pid: u32,
    pub parent: u32,
    pub exe: String,
}

pub fn list() -> Vec<Proc> {
    let mut out = Vec::new();
    unsafe {
        let Ok(snap) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else { return out };
        let mut e = PROCESSENTRY32W { dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
        if Process32FirstW(snap, &mut e).is_ok() {
            loop {
                let len = e.szExeFile.iter().position(|&c| c == 0).unwrap_or(e.szExeFile.len());
                out.push(Proc {
                    pid: e.th32ProcessID,
                    parent: e.th32ParentProcessID,
                    exe: String::from_utf16_lossy(&e.szExeFile[..len]).to_lowercase(),
                });
                if Process32NextW(snap, &mut e).is_err() {
                    break;
                }
            }
        }
        let _ = CloseHandle(snap);
    }
    out
}

/// Processus racine d'une app multi-processus (Spotify, Chrome…) : son parent n'est pas le même exe.
pub fn root_pid(procs: &[Proc], exe: &str) -> Option<u32> {
    let pids: HashSet<u32> = procs.iter().filter(|p| p.exe == exe).map(|p| p.pid).collect();
    procs.iter().find(|p| p.exe == exe && !pids.contains(&p.parent)).map(|p| p.pid)
}

pub fn exe_path(pid: u32) -> Option<String> {
    unsafe {
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let mut buf = [0u16; 1024];
        let mut n = buf.len() as u32;
        let ok = QueryFullProcessImageNameW(h, PROCESS_NAME_WIN32, PWSTR(buf.as_mut_ptr()), &mut n).is_ok();
        let _ = CloseHandle(h);
        ok.then(|| String::from_utf16_lossy(&buf[..n as usize]))
    }
}

struct Search<'a> {
    pid: u32,
    needle: Option<&'a str>,
    found: Option<HWND>,
}

unsafe extern "system" fn enum_cb(hwnd: HWND, lp: LPARAM) -> BOOL {
    let s = &mut *(lp.0 as *mut Search);
    if !IsWindowVisible(hwnd).as_bool() || GetWindow(hwnd, GW_OWNER).is_ok_and(|o| !o.is_invalid()) {
        return TRUE;
    }
    let mut pid = 0u32;
    GetWindowThreadProcessId(hwnd, Some(&mut pid));
    if pid != s.pid {
        return TRUE;
    }
    let mut buf = [0u16; 512];
    let n = GetWindowTextW(hwnd, &mut buf);
    if n == 0 {
        return TRUE;
    }
    if let Some(needle) = s.needle {
        if !String::from_utf16_lossy(&buf[..n as usize]).contains(needle) {
            return TRUE;
        }
    }
    s.found = Some(hwnd);
    FALSE
}

/// Fenêtre principale visible d'un processus, éventuellement dont le titre contient `needle`.
pub fn find_window(pid: u32, needle: Option<&str>) -> Option<HWND> {
    let mut s = Search { pid, needle, found: None };
    unsafe {
        let _ = EnumWindows(Some(enum_cb), LPARAM(&mut s as *mut _ as isize));
    }
    s.found
}

pub fn focus(hwnd: HWND) {
    unsafe {
        if IsIconic(hwnd).as_bool() {
            let _ = ShowWindow(hwnd, SW_RESTORE);
        }
        let _ = SetForegroundWindow(hwnd);
    }
}
