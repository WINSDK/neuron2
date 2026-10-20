//! The Windows console: virtual terminal output, keys from console input records.

use super::{Event, Key, Terminal, char_key};
use std::collections::VecDeque;
use std::io::{self, Write as _};
use std::time::Duration;
use windows_sys::Win32::Foundation::{HANDLE, INVALID_HANDLE_VALUE, WAIT_OBJECT_0};
use windows_sys::Win32::System::Console::{
    CONSOLE_MODE, CONSOLE_SCREEN_BUFFER_INFO, CTRL_BREAK_EVENT, CTRL_C_EVENT, ENABLE_ECHO_INPUT,
    ENABLE_LINE_INPUT, ENABLE_MOUSE_INPUT, ENABLE_PROCESSED_INPUT,
    ENABLE_VIRTUAL_TERMINAL_PROCESSING, ENABLE_WINDOW_INPUT, GetConsoleMode,
    GetConsoleScreenBufferInfo, GetStdHandle, INPUT_RECORD, KEY_EVENT, ReadConsoleInputW,
    STD_INPUT_HANDLE, STD_OUTPUT_HANDLE, SetConsoleCtrlHandler, SetConsoleMode,
};
use windows_sys::Win32::System::Threading::WaitForSingleObject;

const VK_PRIOR: u16 = 0x21;
const VK_NEXT: u16 = 0x22;
const VK_END: u16 = 0x23;
const VK_HOME: u16 = 0x24;
const VK_UP: u16 = 0x26;
const VK_DOWN: u16 = 0x28;

/// The key a console key-down record stands for: navigation keys by virtual key code, anything
/// that typed a character by that character (Ctrl+D arrives as U+0004, Esc as U+001B).
fn record_key(virtual_key: u16, unicode: u16) -> Option<Key> {
    match virtual_key {
        VK_UP => Some(Key::LineUp),
        VK_DOWN => Some(Key::LineDown),
        VK_PRIOR => Some(Key::PageUp),
        VK_NEXT => Some(Key::PageDown),
        VK_HOME => Some(Key::Top),
        VK_END => Some(Key::Bottom),
        _ => char::from_u32(u32::from(unicode))
            .filter(|&c| c != '\0')
            .map(char_key),
    }
}

/// The console window's size (columns, rows), when stdout is a console.
pub fn size() -> Option<(usize, usize)> {
    // SAFETY: a read-only query on this process's own stdout handle; the info struct is plain
    // data that the call fills in, and a failed call is reported as zero.
    let info = unsafe {
        let mut info: CONSOLE_SCREEN_BUFFER_INFO = std::mem::zeroed();
        if GetConsoleScreenBufferInfo(GetStdHandle(STD_OUTPUT_HANDLE), &raw mut info) == 0 {
            return None;
        }
        info
    };
    let w = i32::from(info.srWindow.Right) - i32::from(info.srWindow.Left) + 1;
    let h = i32::from(info.srWindow.Bottom) - i32::from(info.srWindow.Top) + 1;
    Some((usize::try_from(w).ok()?, usize::try_from(h).ok()?))
}

/// Ctrl+C and Ctrl+Break must not kill the process while the console is in the pager's state;
/// Ctrl+C is a key (quit) because processed input is off, and Break is swallowed.
unsafe extern "system" fn swallow_break(kind: u32) -> i32 {
    i32::from(kind == CTRL_C_EVENT || kind == CTRL_BREAK_EVENT)
}

fn mode(handle: HANDLE) -> io::Result<CONSOLE_MODE> {
    let mut m: CONSOLE_MODE = 0;
    // SAFETY: `m` is a valid out pointer for the duration of the call.
    if unsafe { GetConsoleMode(handle, &raw mut m) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(m)
}

fn set_mode(handle: HANDLE, m: CONSOLE_MODE) -> io::Result<()> {
    // SAFETY: plain call on a console handle.
    if unsafe { SetConsoleMode(handle, m) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

/// The console in pager state: VT output on, line editing, echo and Ctrl+C processing off.
/// The previous modes come back when this is dropped.
pub struct Console {
    input: HANDLE,
    output: HANDLE,
    saved_input: CONSOLE_MODE,
    saved_output: CONSOLE_MODE,
    pending: VecDeque<Key>,
}

impl Console {
    pub fn open() -> io::Result<Self> {
        // SAFETY: plain handle queries.
        let (input, output) = unsafe {
            (
                GetStdHandle(STD_INPUT_HANDLE),
                GetStdHandle(STD_OUTPUT_HANDLE),
            )
        };
        if input == INVALID_HANDLE_VALUE || output == INVALID_HANDLE_VALUE {
            return Err(io::Error::last_os_error());
        }
        let saved_input = mode(input)?;
        let saved_output = mode(output)?;
        set_mode(output, saved_output | ENABLE_VIRTUAL_TERMINAL_PROCESSING)?;
        let raw = (saved_input
            & !(ENABLE_LINE_INPUT
                | ENABLE_ECHO_INPUT
                | ENABLE_PROCESSED_INPUT
                | ENABLE_MOUSE_INPUT))
            | ENABLE_WINDOW_INPUT;
        if let Err(e) = set_mode(input, raw) {
            let _ = set_mode(output, saved_output);
            return Err(e);
        }
        // SAFETY: registers a handler function that lives for the whole program.
        unsafe { SetConsoleCtrlHandler(Some(swallow_break), 1) };
        Ok(Console {
            input,
            output,
            saved_input,
            saved_output,
            pending: VecDeque::new(),
        })
    }
}

impl Drop for Console {
    fn drop(&mut self) {
        // SAFETY: unregisters the handler added in `open`.
        unsafe { SetConsoleCtrlHandler(Some(swallow_break), 0) };
        let _ = set_mode(self.input, self.saved_input);
        let _ = set_mode(self.output, self.saved_output);
    }
}

impl Terminal for Console {
    fn size(&mut self) -> Option<(usize, usize)> {
        size()
    }

    fn next_event(&mut self, timeout: Duration) -> io::Result<Event> {
        if let Some(k) = self.pending.pop_front() {
            return Ok(Event::Key(k));
        }
        let ms = u32::try_from(timeout.as_millis()).unwrap_or(u32::MAX);
        // SAFETY: waiting on this process's console input handle.
        if unsafe { WaitForSingleObject(self.input, ms) } != WAIT_OBJECT_0 {
            return Ok(Event::Idle);
        }
        // SAFETY: the wait said the input buffer holds at least one record, so the read does
        // not block; the records are plain data the call fills in, and only the first `read`
        // of them are looked at. A key record's union member is the active one when
        // `EventType` is `KEY_EVENT`.
        unsafe {
            let mut records: [INPUT_RECORD; 32] = std::mem::zeroed();
            let mut read: u32 = 0;
            if ReadConsoleInputW(self.input, records.as_mut_ptr(), 32, &raw mut read) == 0 {
                return Err(io::Error::last_os_error());
            }
            for r in records.iter().take(read as usize) {
                if u32::from(r.EventType) == KEY_EVENT {
                    let k = r.Event.KeyEvent;
                    if k.bKeyDown != 0
                        && let Some(key) = record_key(k.wVirtualKeyCode, k.uChar.UnicodeChar)
                    {
                        self.pending.push_back(key);
                    }
                }
            }
        }
        Ok(self.pending.pop_front().map_or(Event::Idle, Event::Key))
    }

    fn write(&mut self, s: &str) -> io::Result<()> {
        let mut out = io::stdout().lock();
        out.write_all(s.as_bytes())?;
        out.flush()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn navigation_keys_come_by_virtual_key_code() {
        assert_eq!(record_key(VK_UP, 0), Some(Key::LineUp));
        assert_eq!(record_key(VK_DOWN, 0), Some(Key::LineDown));
        assert_eq!(record_key(VK_PRIOR, 0), Some(Key::PageUp));
        assert_eq!(record_key(VK_NEXT, 0), Some(Key::PageDown));
        assert_eq!(record_key(VK_HOME, 0), Some(Key::Top));
        assert_eq!(record_key(VK_END, 0), Some(Key::Bottom));
    }

    #[test]
    fn typed_characters_and_control_characters_map_through_char_key() {
        assert_eq!(record_key(0x4A, u16::from(b'j')), Some(Key::LineDown));
        assert_eq!(record_key(0x47, u16::from(b'G')), Some(Key::Bottom));
        assert_eq!(record_key(0x44, 0x04), Some(Key::HalfDown), "ctrl+d");
        assert_eq!(record_key(0x55, 0x15), Some(Key::HalfUp), "ctrl+u");
        assert_eq!(record_key(0x43, 0x03), Some(Key::Quit), "ctrl+c");
        assert_eq!(record_key(0x1B, 0x1B), Some(Key::Quit), "esc");
        assert_eq!(record_key(0x0D, 0x0D), Some(Key::LineDown), "enter");
        assert_eq!(record_key(0x20, 0x20), Some(Key::PageDown), "space");
        assert_eq!(record_key(0x11, 0), None, "a bare modifier");
    }
}
