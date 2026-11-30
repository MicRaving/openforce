// SPDX-License-Identifier: GPL-3.0-or-later
//! The Windows pieces of a GUI programme: the folder picker, and the console a command-line run
//! borrows from its parent (the programme itself never opens one: it is a `windows` subsystem
//! exe, the owner's rule of 11-08).

use std::path::PathBuf;
use std::sync::mpsc::Receiver;

/// What a picker may return.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PickKind {
    /// A folder.
    Folder,
    /// A folder or a file in it (a mod pack's `.pak`/`.zip` or the folder holding it).
    FolderOrFile,
}

/// Open the picker on its own thread (the window keeps drawing); the answer arrives on the
/// receiver, `None` when the player cancelled.
pub fn pick(kind: PickKind, title: &str, start: Option<PathBuf>) -> Receiver<Option<PathBuf>> {
    let (tx, rx) = std::sync::mpsc::channel();
    let title = title.to_string();
    let spawned = std::thread::Builder::new()
        .name("openforce-setup-picker".to_string())
        .spawn(move || {
            let _ = tx.send(browse(kind, &title, start));
        });
    if spawned.is_err() {
        let (tx, rx) = std::sync::mpsc::channel();
        let _ = tx.send(None);
        return rx;
    }
    rx
}

#[cfg(windows)]
fn wide(text: &str) -> Vec<u16> {
    use std::os::windows::ffi::OsStrExt;
    std::ffi::OsStr::new(text)
        .encode_wide()
        .chain(std::iter::once(0))
        .collect()
}

/// The shell's folder browser (`SHBrowseForFolderW`), with files shown for a pack picker.
#[cfg(windows)]
fn browse(kind: PickKind, title: &str, start: Option<PathBuf>) -> Option<PathBuf> {
    use windows_sys::Win32::Foundation::{HWND, LPARAM};
    use windows_sys::Win32::System::Com::{
        CoInitializeEx, CoTaskMemFree, COINIT_APARTMENTTHREADED,
    };
    use windows_sys::Win32::UI::Shell::{
        SHBrowseForFolderW, SHGetPathFromIDListW, BFFM_INITIALIZED, BFFM_SETSELECTIONW,
        BIF_BROWSEINCLUDEFILES, BIF_NEWDIALOGSTYLE, BIF_RETURNONLYFSDIRS, BROWSEINFOW,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::SendMessageW;

    unsafe extern "system" fn on_event(hwnd: HWND, msg: u32, _lparam: LPARAM, data: LPARAM) -> i32 {
        if msg == BFFM_INITIALIZED && data != 0 {
            // SAFETY: `data` is the NUL-terminated start path the caller keeps alive for the
            // whole dialog; BFFM_SETSELECTIONW with wparam 1 reads it as a path string.
            unsafe {
                SendMessageW(hwnd, BFFM_SETSELECTIONW, 1, data);
            }
        }
        0
    }

    let title = wide(title);
    let start = start
        .filter(|p| p.exists())
        .map(|p| wide(&p.display().to_string()));
    let mut flags = BIF_NEWDIALOGSTYLE | BIF_RETURNONLYFSDIRS;
    if kind == PickKind::FolderOrFile {
        flags = BIF_NEWDIALOGSTYLE | BIF_BROWSEINCLUDEFILES;
    }
    let mut display = vec![0u16; 260];
    let info = BROWSEINFOW {
        hwndOwner: std::ptr::null_mut(),
        pidlRoot: std::ptr::null_mut(),
        pszDisplayName: display.as_mut_ptr(),
        lpszTitle: title.as_ptr(),
        ulFlags: flags,
        lpfn: Some(on_event),
        lParam: start.as_ref().map_or(0, |s| s.as_ptr() as LPARAM),
        iImage: 0,
    };
    // SAFETY: the dialog runs on this thread, which is initialised for COM (the new dialog style
    // needs an apartment); every pointer in `info` outlives the call; the returned item list is
    // freed with CoTaskMemFree as the shell documents.
    unsafe {
        CoInitializeEx(std::ptr::null(), COINIT_APARTMENTTHREADED as u32);
        let list = SHBrowseForFolderW(&info);
        if list.is_null() {
            return None;
        }
        let mut path = vec![0u16; 1024];
        let ok = SHGetPathFromIDListW(list, path.as_mut_ptr());
        CoTaskMemFree(list as *const core::ffi::c_void);
        if ok == 0 {
            return None;
        }
        let len = path.iter().position(|&c| c == 0).unwrap_or(path.len());
        Some(PathBuf::from(String::from_utf16_lossy(
            path.get(..len).unwrap_or(&[]),
        )))
    }
}

#[cfg(not(windows))]
fn browse(_kind: PickKind, _title: &str, _start: Option<PathBuf>) -> Option<PathBuf> {
    None
}

/// A command-line run (`--run`, `--list`, `--help`) writes to the console it was started from:
/// attach to the parent's console when the output is not already redirected. No console is
/// ever created, so a double-clicked setup opens none.
#[cfg(windows)]
pub fn attach_parent_console() {
    use windows_sys::Win32::Foundation::{GENERIC_READ, GENERIC_WRITE, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::Storage::FileSystem::{
        CreateFileW, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING,
    };
    use windows_sys::Win32::System::Console::{
        AttachConsole, GetStdHandle, SetStdHandle, ATTACH_PARENT_PROCESS, STD_ERROR_HANDLE,
        STD_OUTPUT_HANDLE,
    };
    // SAFETY: plain Win32 calls on this process's own standard handles; the console output
    // handle opened here stays open for the life of the process, as a standard handle must.
    unsafe {
        let out = GetStdHandle(STD_OUTPUT_HANDLE);
        let err = GetStdHandle(STD_ERROR_HANDLE);
        let unset =
            |h: windows_sys::Win32::Foundation::HANDLE| h.is_null() || h == INVALID_HANDLE_VALUE;
        if !unset(out) && !unset(err) {
            // Both redirected (a pipe or a file): nothing to attach.
            return;
        }
        if AttachConsole(ATTACH_PARENT_PROCESS) == 0 {
            return;
        }
        let name = wide("CONOUT$");
        let console = CreateFileW(
            name.as_ptr(),
            GENERIC_READ | GENERIC_WRITE,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            std::ptr::null(),
            OPEN_EXISTING,
            0,
            std::ptr::null_mut(),
        );
        if unset(console) {
            return;
        }
        if unset(out) {
            SetStdHandle(STD_OUTPUT_HANDLE, console);
        }
        if unset(err) {
            SetStdHandle(STD_ERROR_HANDLE, console);
        }
    }
}

#[cfg(not(windows))]
pub fn attach_parent_console() {}

/// Open a folder in the shell's file manager (the launcher's "Open folder").
pub fn open_folder(path: &std::path::Path) {
    #[cfg(windows)]
    {
        let _ = std::process::Command::new("explorer.exe").arg(path).spawn();
    }
    #[cfg(not(windows))]
    {
        let _ = std::process::Command::new("xdg-open").arg(path).spawn();
    }
}

/// Start this programme again as administrator, for an apply the install folder refuses (`runas`
/// through the shell). The game never calls this: elevation is the launcher's alone.
#[cfg(windows)]
pub fn restart_elevated(exe: &std::path::Path, args: &[String]) -> Result<(), String> {
    use windows_sys::Win32::UI::Shell::ShellExecuteW;
    use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
    let program = wide(&exe.display().to_string());
    // The parameters stay one string, quoted the way the shell expects.
    let parameters = wide(
        &args
            .iter()
            .map(|a| format!("\"{}\"", a.replace('"', "\\\"")))
            .collect::<Vec<_>>()
            .join(" "),
    );
    let verb = wide("runas");
    // SAFETY: every string is NUL-terminated and lives for the call; the shell copies them.
    let result = unsafe {
        ShellExecuteW(
            std::ptr::null_mut(),
            verb.as_ptr(),
            program.as_ptr(),
            parameters.as_ptr(),
            std::ptr::null(),
            SW_SHOWNORMAL,
        )
    };
    // ShellExecuteW answers a value greater than 32 on success.
    if result as isize > 32 {
        Ok(())
    } else {
        Err(format!(
            "the administrator prompt did not start (code {})",
            result as isize
        ))
    }
}

#[cfg(not(windows))]
pub fn restart_elevated(_exe: &std::path::Path, _args: &[String]) -> Result<(), String> {
    Err("elevation is not offered on this platform".to_string())
}
