// SPDX-License-Identifier: GPL-3.0-or-later
//! Input through the operating system (`--input os`): the pointer is moved with `SetCursorPos`,
//! buttons, wheel and keys are sent with `SendInput`, so the events take the whole road a
//! player's hardware takes: the window manager, focus, the DPI scale, winit's translation, the
//! host's cursor capture and then the game's handlers.
//!
//! Windows only. The window is found by process id; it is brought to the front first (a window
//! behind another window gets none of the input). The pointer and the keyboard of the machine
//! are really used while a scenario runs: do not touch them.

use sf_render::LiveKey;

use super::script::Btn;

#[cfg(windows)]
mod imp {
    use super::{Btn, LiveKey};
    use std::ffi::c_void;

    #[repr(C)]
    #[derive(Default, Clone, Copy)]
    struct Point {
        x: i32,
        y: i32,
    }
    #[repr(C)]
    #[derive(Default, Clone, Copy)]
    struct Rect {
        left: i32,
        top: i32,
        right: i32,
        bottom: i32,
    }
    #[repr(C)]
    #[derive(Clone, Copy)]
    struct MouseInput {
        dx: i32,
        dy: i32,
        data: u32,
        flags: u32,
        time: u32,
        extra: usize,
    }
    #[repr(C)]
    #[derive(Clone, Copy)]
    struct KeybdInput {
        vk: u16,
        scan: u16,
        flags: u32,
        time: u32,
        extra: usize,
    }
    #[repr(C)]
    union InputUnion {
        mi: MouseInput,
        ki: KeybdInput,
    }
    #[repr(C)]
    struct Input {
        kind: u32,
        u: InputUnion,
    }

    type Hwnd = *mut c_void;
    type EnumProc = unsafe extern "system" fn(Hwnd, isize) -> i32;

    #[link(name = "user32")]
    extern "system" {
        fn SendInput(count: u32, inputs: *const Input, size: i32) -> u32;
        fn SetCursorPos(x: i32, y: i32) -> i32;
        fn SetForegroundWindow(hwnd: Hwnd) -> i32;
        fn EnumWindows(callback: EnumProc, lparam: isize) -> i32;
        fn GetWindowThreadProcessId(hwnd: Hwnd, pid: *mut u32) -> u32;
        fn IsWindowVisible(hwnd: Hwnd) -> i32;
        fn GetWindow(hwnd: Hwnd, cmd: u32) -> Hwnd;
        fn GetClientRect(hwnd: Hwnd, rect: *mut Rect) -> i32;
        fn ClientToScreen(hwnd: Hwnd, point: *mut Point) -> i32;
        fn GetForegroundWindow() -> Hwnd;
    }
    #[link(name = "kernel32")]
    extern "system" {
        fn GetCurrentProcessId() -> u32;
    }

    const INPUT_MOUSE: u32 = 0;
    const INPUT_KEYBOARD: u32 = 1;
    const KEYEVENTF_EXTENDEDKEY: u32 = 0x1;
    const KEYEVENTF_KEYUP: u32 = 0x2;
    const KEYEVENTF_UNICODE: u32 = 0x4;
    const KEYEVENTF_SCANCODE: u32 = 0x8;
    const GW_OWNER: u32 = 4;

    struct Search {
        pid: u32,
        found: Hwnd,
    }

    unsafe extern "system" fn visit(hwnd: Hwnd, lparam: isize) -> i32 {
        // SAFETY: `lparam` is the address of the `Search` that `find_window` keeps alive for the
        // whole synchronous `EnumWindows` call; the Win32 calls take only the handle given here.
        unsafe {
            let search = &mut *(lparam as *mut Search);
            let mut pid = 0u32;
            GetWindowThreadProcessId(hwnd, &mut pid);
            if pid == search.pid
                && IsWindowVisible(hwnd) != 0
                && GetWindow(hwnd, GW_OWNER).is_null()
            {
                search.found = hwnd;
                return 0;
            }
        }
        1
    }

    pub struct Os {
        hwnd: Hwnd,
        /// Where the last absolute move went (screen pixels), the origin of a relative one.
        last: std::cell::Cell<(i32, i32)>,
        /// The right or the middle button is down: the game clips the pointer to one pixel
        /// then (INPUT-01-24) and reads the raw travel, so a move is sent as relative travel.
        dragging: std::cell::Cell<bool>,
    }

    fn send(inputs: &[Input]) -> Result<(), String> {
        let size = i32::try_from(std::mem::size_of::<Input>()).map_err(|_| "input size")?;
        // SAFETY: `inputs` is a valid slice of correctly laid out INPUT records.
        let sent = unsafe { SendInput(inputs.len() as u32, inputs.as_ptr(), size) };
        if sent as usize == inputs.len() {
            Ok(())
        } else {
            Err(format!(
                "SendInput delivered {sent} of {} events (another process with higher integrity may hold the desktop)",
                inputs.len()
            ))
        }
    }

    fn key_event(scan: u16, flags: u32) -> Input {
        Input {
            kind: INPUT_KEYBOARD,
            u: InputUnion {
                ki: KeybdInput {
                    vk: 0,
                    scan,
                    flags,
                    time: 0,
                    extra: 0,
                },
            },
        }
    }

    fn mouse_event(flags: u32, data: u32) -> Input {
        Input {
            kind: INPUT_MOUSE,
            u: InputUnion {
                mi: MouseInput {
                    dx: 0,
                    dy: 0,
                    data,
                    flags,
                    time: 0,
                    extra: 0,
                },
            },
        }
    }

    /// The set-1 scancode of a key, and whether it is an extended (0xE0) one.
    fn scancode(key: LiveKey) -> (u16, bool) {
        match key {
            LiveKey::Escape => (0x01, false),
            // The top row: scancodes 0x02..=0x0A are 1..9, 0x0B is 0.
            LiveKey::Digit(0) => (0x0B, false),
            LiveKey::Digit(n) => (0x01 + u16::from(n), false),
            LiveKey::Backspace => (0x0E, false),
            LiveKey::Shift => (0x2A, false),
            LiveKey::Ctrl => (0x1D, false),
            LiveKey::Enter => (0x1C, false),
            LiveKey::Space => (0x39, false),
            LiveKey::Q => (0x10, false),
            LiveKey::W => (0x11, false),
            LiveKey::E => (0x12, false),
            LiveKey::I => (0x17, false),
            LiveKey::A => (0x1E, false),
            LiveKey::S => (0x1F, false),
            LiveKey::D => (0x20, false),
            LiveKey::F5 => (0x3F, false),
            LiveKey::F9 => (0x43, false),
            LiveKey::F10 => (0x44, false),
            LiveKey::Up => (0x48, true),
            LiveKey::Left => (0x4B, true),
            LiveKey::Right => (0x4D, true),
            LiveKey::Down => (0x50, true),
            LiveKey::PageUp => (0x49, true),
            LiveKey::PageDown => (0x51, true),
            LiveKey::Insert => (0x52, true),
            LiveKey::Alt => (0x38, false),
            LiveKey::Tab => (0x0F, false),
            LiveKey::Home => (0x47, true),
            LiveKey::End => (0x4F, true),
            LiveKey::Delete => (0x53, true),
            LiveKey::Pause => (0x45, false),
            LiveKey::B => (0x30, false),
            LiveKey::C => (0x2E, false),
            LiveKey::F => (0x21, false),
            LiveKey::G => (0x22, false),
            LiveKey::H => (0x23, false),
            LiveKey::J => (0x24, false),
            LiveKey::K => (0x25, false),
            LiveKey::L => (0x26, false),
            LiveKey::M => (0x32, false),
            LiveKey::N => (0x31, false),
            LiveKey::O => (0x18, false),
            LiveKey::P => (0x19, false),
            LiveKey::R => (0x13, false),
            LiveKey::T => (0x14, false),
            LiveKey::U => (0x16, false),
            LiveKey::V => (0x2F, false),
            LiveKey::X => (0x2D, false),
            LiveKey::Y => (0x15, false),
            LiveKey::Z => (0x2C, false),
            LiveKey::F1 => (0x3B, false),
            LiveKey::F2 => (0x3C, false),
            LiveKey::F3 => (0x3D, false),
            LiveKey::F4 => (0x3E, false),
            LiveKey::F6 => (0x40, false),
            LiveKey::F7 => (0x41, false),
            LiveKey::F8 => (0x42, false),
            LiveKey::F11 => (0x57, false),
            LiveKey::F12 => (0x58, false),
            LiveKey::Numpad(0) => (0x52, false),
            LiveKey::Numpad(1) => (0x4F, false),
            LiveKey::Numpad(2) => (0x50, false),
            LiveKey::Numpad(3) => (0x51, false),
            LiveKey::Numpad(4) => (0x4B, false),
            LiveKey::Numpad(5) => (0x4C, false),
            LiveKey::Numpad(6) => (0x4D, false),
            LiveKey::Numpad(7) => (0x47, false),
            LiveKey::Numpad(8) => (0x48, false),
            LiveKey::Numpad(_) => (0x49, false),
            LiveKey::NumpadPlus => (0x4E, false),
            LiveKey::NumpadMinus => (0x4A, false),
            LiveKey::NumpadStar => (0x37, false),
        }
    }

    impl Os {
        /// Find this process's window and bring it to the front.
        pub fn attach() -> Result<Os, String> {
            let mut search = Search {
                // SAFETY: no arguments, no side effects.
                pid: unsafe { GetCurrentProcessId() },
                found: std::ptr::null_mut(),
            };
            // SAFETY: `search` outlives the call; the callback only casts it back.
            unsafe { EnumWindows(visit, &mut search as *mut Search as isize) };
            if search.found.is_null() {
                return Err("no visible top-level window of this process".into());
            }
            let os = Os {
                hwnd: search.found,
                last: std::cell::Cell::new((0, 0)),
                dragging: std::cell::Cell::new(false),
            };
            // A process may take the foreground only after input: a tap of Alt grants it.
            send(&[
                key_event(0x38, KEYEVENTF_SCANCODE),
                key_event(0x38, KEYEVENTF_SCANCODE | KEYEVENTF_KEYUP),
            ])?;
            // SAFETY: the handle was just found.
            unsafe { SetForegroundWindow(os.hwnd) };
            std::thread::sleep(std::time::Duration::from_millis(300));
            // SAFETY: no arguments.
            if unsafe { GetForegroundWindow() } != os.hwnd {
                return Err("the game window could not be brought to the foreground".into());
            }
            Ok(os)
        }

        /// The client area's size in physical pixels.
        pub fn client_size(&self) -> Result<(u32, u32), String> {
            let mut r = Rect::default();
            // SAFETY: `r` is a valid out-pointer.
            if unsafe { GetClientRect(self.hwnd, &mut r) } == 0 {
                return Err("GetClientRect failed".into());
            }
            Ok((
                u32::try_from(r.right - r.left).unwrap_or(0),
                u32::try_from(r.bottom - r.top).unwrap_or(0),
            ))
        }

        pub fn mouse_move(&self, x: f32, y: f32) -> Result<(), String> {
            let mut p = Point {
                x: x.round() as i32,
                y: y.round() as i32,
            };
            // SAFETY: `p` is a valid in/out pointer.
            if unsafe { ClientToScreen(self.hwnd, &mut p) } == 0 {
                return Err("ClientToScreen failed".into());
            }
            if self.dragging.get() {
                // The clipped pointer cannot be warped; relative travel is what the game reads.
                let (lx, ly) = self.last.get();
                self.last.set((p.x, p.y));
                return send(&[Input {
                    kind: INPUT_MOUSE,
                    u: InputUnion {
                        mi: MouseInput {
                            dx: p.x - lx,
                            dy: p.y - ly,
                            data: 0,
                            flags: 0x1,
                            time: 0,
                            extra: 0,
                        },
                    },
                }]);
            }
            // SAFETY: plain call.
            if unsafe { SetCursorPos(p.x, p.y) } == 0 {
                return Err("SetCursorPos failed".into());
            }
            self.last.set((p.x, p.y));
            Ok(())
        }

        pub fn button(&self, button: Btn, pressed: bool) -> Result<(), String> {
            let flags = match (button, pressed) {
                (Btn::Left, true) => 0x2,
                (Btn::Left, false) => 0x4,
                (Btn::Right, true) => 0x8,
                (Btn::Right, false) => 0x10,
                (Btn::Middle, true) => 0x20,
                (Btn::Middle, false) => 0x40,
            };
            if matches!(button, Btn::Right | Btn::Middle) {
                self.dragging.set(pressed);
            }
            send(&[mouse_event(flags, 0)])
        }

        pub fn wheel(&self, notches: f32) -> Result<(), String> {
            let delta = (notches * 120.0).round() as i32;
            send(&[mouse_event(0x800, delta as u32)])
        }

        pub fn key(&self, key: LiveKey, pressed: bool) -> Result<(), String> {
            let (scan, extended) = scancode(key);
            let mut flags = KEYEVENTF_SCANCODE;
            if extended {
                flags |= KEYEVENTF_EXTENDEDKEY;
            }
            if !pressed {
                flags |= KEYEVENTF_KEYUP;
            }
            send(&[key_event(scan, flags)])
        }

        pub fn text(&self, c: char) -> Result<(), String> {
            let mut units = [0u16; 2];
            let mut events = Vec::new();
            for u in c.encode_utf16(&mut units).iter() {
                events.push(key_event(*u, KEYEVENTF_UNICODE));
                events.push(key_event(*u, KEYEVENTF_UNICODE | KEYEVENTF_KEYUP));
            }
            send(&events)
        }
    }
}

#[cfg(windows)]
pub use imp::Os;

/// Without a Windows desktop there is nothing to send input to.
#[cfg(not(windows))]
pub struct Os;

#[cfg(not(windows))]
impl Os {
    pub fn attach() -> Result<Os, String> {
        Err("--input os is only built for Windows".into())
    }
    pub fn client_size(&self) -> Result<(u32, u32), String> {
        Err("unsupported".into())
    }
    pub fn mouse_move(&self, _x: f32, _y: f32) -> Result<(), String> {
        Err("unsupported".into())
    }
    pub fn button(&self, _b: Btn, _pressed: bool) -> Result<(), String> {
        Err("unsupported".into())
    }
    pub fn wheel(&self, _n: f32) -> Result<(), String> {
        Err("unsupported".into())
    }
    pub fn key(&self, _k: LiveKey, _pressed: bool) -> Result<(), String> {
        Err("unsupported".into())
    }
    pub fn text(&self, _c: char) -> Result<(), String> {
        Err("unsupported".into())
    }
}
