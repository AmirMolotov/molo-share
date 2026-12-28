use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use windows::{
    Win32::{
        Foundation::{LPARAM, RECT},
        Graphics::Gdi::{
            BI_RGB, BITMAPINFO, BITMAPINFOHEADER, CAPTUREBLT, COLORONCOLOR, CreateCompatibleBitmap,
            CreateCompatibleDC, DIB_RGB_COLORS, DeleteDC, DeleteObject, EnumDisplayMonitors, GetDC,
            GetDIBits, GetMonitorInfoW, HBITMAP, HDC, HMONITOR, MONITOR_DEFAULTTONULL,
            MONITORINFOEXW, MonitorFromWindow, ROP_CODE, ReleaseDC, SRCCOPY, SelectObject,
            SetStretchBltMode, StretchBlt,
        },
        UI::{
            HiDpi::{DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetThreadDpiAwarenessContext},
            Input::KeyboardAndMouse::{
                GetActiveWindow, INPUT, INPUT_0, INPUT_KEYBOARD, INPUT_MOUSE, KEYBD_EVENT_FLAGS,
                KEYBDINPUT, KEYEVENTF_EXTENDEDKEY, KEYEVENTF_KEYUP, KEYEVENTF_UNICODE,
                MOUSE_EVENT_FLAGS, MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP,
                MOUSEEVENTF_MIDDLEDOWN, MOUSEEVENTF_MIDDLEUP, MOUSEEVENTF_RIGHTDOWN,
                MOUSEEVENTF_RIGHTUP, MOUSEEVENTF_WHEEL, MOUSEINPUT, SendInput, VIRTUAL_KEY,
                VK_BACK, VK_DELETE, VK_DOWN, VK_ESCAPE, VK_LEFT, VK_RETURN, VK_RIGHT, VK_TAB,
                VK_UP,
            },
            WindowsAndMessaging::{MONITORINFOF_PRIMARY, SetCursorPos},
        },
    },
    core::BOOL,
};

pub fn prepare_thread() {
    unsafe { SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
}

pub fn active_monitor() -> Option<String> {
    let active = unsafe { GetActiveWindow() };
    if active.is_invalid() {
        return None;
    }
    let monitor = unsafe { MonitorFromWindow(active, MONITOR_DEFAULTTONULL) };
    monitor_info(monitor).map(|info| display_id(&info))
}

fn monitor_info(handle: HMONITOR) -> Option<MONITORINFOEXW> {
    let mut info = MONITORINFOEXW::default();
    info.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;
    unsafe { GetMonitorInfoW(handle, &mut info.monitorInfo) }
        .as_bool()
        .then_some(info)
}

fn display_id(info: &MONITORINFOEXW) -> String {
    let end = info
        .szDevice
        .iter()
        .position(|&n| n == 0)
        .unwrap_or(info.szDevice.len());
    String::from_utf16_lossy(&info.szDevice[..end])
}

#[derive(Serialize)]
pub struct Monitor {
    pub id: String,
    name: String,
    pub width: i32,
    pub height: i32,
    primary: bool,
    #[serde(skip)]
    pub bounds: RECT,
}

pub fn monitors() -> Vec<Monitor> {
    unsafe extern "system" fn collect(
        handle: HMONITOR,
        _: HDC,
        _: *mut RECT,
        data: LPARAM,
    ) -> BOOL {
        let displays = unsafe { &mut *(data.0 as *mut Vec<Monitor>) };
        if let Some(info) = monitor_info(handle) {
            let bounds = info.monitorInfo.rcMonitor;
            let width = bounds.right - bounds.left;
            let height = bounds.bottom - bounds.top;
            if width > 0 && height > 0 {
                let id = display_id(&info);
                let name = id
                    .rsplit_once("DISPLAY")
                    .map_or_else(|| id.clone(), |(_, n)| format!("Display {n}"));
                displays.push(Monitor {
                    id,
                    name,
                    width,
                    height,
                    bounds,
                    primary: info.monitorInfo.dwFlags & MONITORINFOF_PRIMARY != 0,
                });
            }
        }
        true.into()
    }
    let mut displays: Vec<Monitor> = Vec::new();
    let _ = unsafe {
        EnumDisplayMonitors(
            None,
            None,
            Some(collect),
            LPARAM((&raw mut displays) as isize),
        )
    };
    displays.sort_by(|left, right| {
        right
            .primary
            .cmp(&left.primary)
            .then(left.id.cmp(&right.id))
    });
    displays
}

struct Capture {
    screen: HDC,
    memory: HDC,
    bitmap: HBITMAP,
}

impl Drop for Capture {
    fn drop(&mut self) {
        unsafe {
            if !self.bitmap.is_invalid() {
                let _ = DeleteObject(self.bitmap.into());
            }
            if !self.memory.is_invalid() {
                let _ = DeleteDC(self.memory);
            }
            if !self.screen.is_invalid() {
                ReleaseDC(None, self.screen);
            }
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Quality {
    Fast,
    Balanced,
    Sharp,
    #[serde(skip)]
    Legacy,
}

#[derive(Default)]
pub struct Frames {
    pixels: Vec<u8>,
    previous: Vec<u8>,
    surface: Option<(i32, i32, Capture)>,
}

impl Frames {
    pub fn invalidate(&mut self) {
        self.previous.clear();
        self.surface = None;
    }

    pub fn capture(
        &mut self,
        bounds: RECT,
        quality: Quality,
        skip_unchanged: bool,
    ) -> Result<Option<Vec<u8>>> {
        let (limit, detail) = match quality {
            Quality::Fast => (1280.0, 60),
            Quality::Balanced => (1920.0, 76),
            Quality::Sharp => (2560.0, 87),
            Quality::Legacy => (1536.0, 66),
        };
        let (width, height) = capture_pixels(bounds, limit, &mut self.pixels, &mut self.surface)?;
        if skip_unchanged && self.pixels == self.previous {
            return Ok(None);
        }
        let mut jpeg = Vec::new();
        let mut encoder = jpeg_encoder::Encoder::new(&mut jpeg, detail);
        if quality == Quality::Sharp {
            encoder.set_sampling_factor(jpeg_encoder::SamplingFactor::R_4_4_4);
        }
        encoder.encode(&self.pixels, width, height, jpeg_encoder::ColorType::Bgra)?;
        if jpeg.len() > 4_194_304 {
            jpeg.clear();
            jpeg_encoder::Encoder::new(&mut jpeg, 72).encode(
                &self.pixels,
                width,
                height,
                jpeg_encoder::ColorType::Bgra,
            )?;
        }
        ensure!(
            jpeg.len() <= 4_194_304,
            "Display frame exceeds the stream limit"
        );
        if skip_unchanged {
            std::mem::swap(&mut self.previous, &mut self.pixels);
        }
        Ok(Some(jpeg))
    }
}

fn capture_pixels(
    bounds: RECT,
    limit: f32,
    pixels: &mut Vec<u8>,
    surface: &mut Option<(i32, i32, Capture)>,
) -> Result<(u16, u16)> {
    let original_width = bounds.right - bounds.left;
    let original_height = bounds.bottom - bounds.top;
    let ratio = (limit / original_width.max(original_height) as f32).min(1.0);
    let width = (original_width as f32 * ratio).round().max(1.0) as i32;
    let height = (original_height as f32 * ratio).round().max(1.0) as i32;
    if !matches!(surface, Some((w, h, _)) if (*w, *h) == (width, height)) {
        let mut capture = Capture {
            screen: unsafe { GetDC(None) },
            memory: HDC::default(),
            bitmap: HBITMAP::default(),
        };
        ensure!(
            !capture.screen.is_invalid(),
            "The Windows desktop cannot be captured"
        );
        capture.memory = unsafe { CreateCompatibleDC(Some(capture.screen)) };
        ensure!(
            !capture.memory.is_invalid(),
            "Could not create the capture context"
        );
        capture.bitmap = unsafe { CreateCompatibleBitmap(capture.screen, width, height) };
        ensure!(
            !capture.bitmap.is_invalid(),
            "Could not allocate the capture frame"
        );
        *surface = Some((width, height, capture));
    }
    let (_, _, capture) = surface.as_ref().unwrap();
    let mut info = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: width,
            biHeight: -height,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };
    pixels.resize((width * height * 4) as usize, 0);
    unsafe {
        let previous = SelectObject(capture.memory, capture.bitmap.into());
        ensure!(!previous.is_invalid(), "Could not select the capture frame");
        SetStretchBltMode(capture.memory, COLORONCOLOR);
        let copied = StretchBlt(
            capture.memory,
            0,
            0,
            width,
            height,
            Some(capture.screen),
            bounds.left,
            bounds.top,
            original_width,
            original_height,
            ROP_CODE(SRCCOPY.0 | CAPTUREBLT.0),
        );
        SelectObject(capture.memory, previous);
        ensure!(copied.as_bool(), "The Windows desktop cannot be captured");
        ensure!(
            GetDIBits(
                capture.memory,
                capture.bitmap,
                0,
                height as u32,
                Some(pixels.as_mut_ptr().cast()),
                &mut info,
                DIB_RGB_COLORS
            ) == height,
            "Could not read the capture frame"
        );
    }
    Ok((width as u16, height as u16))
}

#[derive(Deserialize, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Command {
    Move {
        x: f32,
        y: f32,
    },
    Left {
        x: f32,
        y: f32,
    },
    Right {
        x: f32,
        y: f32,
    },
    Down {
        x: f32,
        y: f32,
        #[serde(default)]
        button: Button,
    },
    Up {
        x: f32,
        y: f32,
        #[serde(default)]
        button: Button,
    },
    Wheel {
        x: f32,
        y: f32,
        steps: i32,
    },
    Text {
        value: String,
    },
    Key {
        value: String,
    },
    KeyEvent {
        vk: u16,
        extended: bool,
        down: bool,
    },
    Release,
}

#[derive(Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Button {
    #[default]
    Left,
    Right,
    Middle,
}

impl Button {
    fn event(self, down: bool) -> INPUT {
        let flags = match (self, down) {
            (Self::Left, true) => MOUSEEVENTF_LEFTDOWN,
            (Self::Left, false) => MOUSEEVENTF_LEFTUP,
            (Self::Right, true) => MOUSEEVENTF_RIGHTDOWN,
            (Self::Right, false) => MOUSEEVENTF_RIGHTUP,
            (Self::Middle, true) => MOUSEEVENTF_MIDDLEDOWN,
            (Self::Middle, false) => MOUSEEVENTF_MIDDLEUP,
        };
        mouse(flags, 0)
    }
}

#[derive(Default)]
pub struct RemoteInput {
    buttons: BTreeSet<Button>,
    keys: BTreeSet<(u16, bool)>,
}

impl RemoteInput {
    pub fn release(&mut self) {
        self.buttons.retain(|button| !send(&[button.event(false)]));
        self.keys
            .retain(|&(vk, extended)| !send(&[physical_key(vk, extended, false)]));
    }

    pub fn apply(&mut self, command: Command, bounds: RECT) -> bool {
        let coordinates = match &command {
            Command::Move { x, y }
            | Command::Left { x, y }
            | Command::Right { x, y }
            | Command::Down { x, y, .. }
            | Command::Up { x, y, .. }
            | Command::Wheel { x, y, .. } => Some((*x, *y)),
            _ => None,
        };
        if let Some((x, y)) = coordinates {
            if !(0.0..=1.0).contains(&x) || !(0.0..=1.0).contains(&y) {
                return false;
            }
            let x = bounds.left + ((bounds.right - bounds.left - 1) as f32 * x).round() as i32;
            let y = bounds.top + ((bounds.bottom - bounds.top - 1) as f32 * y).round() as i32;
            if unsafe { SetCursorPos(x, y) }.is_err() {
                return false;
            }
        }
        match command {
            Command::Move { .. } => true,
            Command::Left { .. } => {
                send(&[mouse(MOUSEEVENTF_LEFTDOWN, 0), mouse(MOUSEEVENTF_LEFTUP, 0)])
            }
            Command::Right { .. } => send(&[
                mouse(MOUSEEVENTF_RIGHTDOWN, 0),
                mouse(MOUSEEVENTF_RIGHTUP, 0),
            ]),
            Command::Down { button, .. } => {
                if !send(&[button.event(true)]) {
                    return false;
                }
                self.buttons.insert(button);
                true
            }
            Command::Up { button, .. } => {
                if self.buttons.contains(&button) && !send(&[button.event(false)]) {
                    return false;
                }
                self.buttons.remove(&button);
                true
            }
            Command::Wheel { steps, .. } => send(&[mouse(
                MOUSEEVENTF_WHEEL,
                (steps.clamp(-12, 12) * 120) as u32,
            )]),
            Command::Text { value } => {
                if value.len() > 8192 {
                    return false;
                }
                let keys: Vec<_> = value
                    .encode_utf16()
                    .flat_map(|unit| {
                        if unit == b'\n' as u16 {
                            named_key("enter").unwrap()
                        } else {
                            [
                                key(0, unit, KEYEVENTF_UNICODE),
                                key(0, unit, KEYEVENTF_UNICODE | KEYEVENTF_KEYUP),
                            ]
                        }
                    })
                    .collect();
                keys.is_empty() || send(&keys)
            }
            Command::Key { value } => named_key(&value).is_some_and(|keys| send(&keys)),
            Command::KeyEvent { vk, extended, down } => {
                if !(1..=254).contains(&vk) {
                    return false;
                }
                let id = (vk, extended);
                if (down || self.keys.contains(&id)) && !send(&[physical_key(vk, extended, down)]) {
                    return false;
                }
                if down {
                    self.keys.insert(id);
                } else {
                    self.keys.remove(&id);
                }
                true
            }
            Command::Release => {
                self.release();
                self.buttons.is_empty() && self.keys.is_empty()
            }
        }
    }
}

impl Drop for RemoteInput {
    fn drop(&mut self) {
        self.release();
    }
}

fn physical_key(vk: u16, extended: bool, down: bool) -> INPUT {
    let mut flags = KEYBD_EVENT_FLAGS::default();
    if extended {
        flags |= KEYEVENTF_EXTENDEDKEY;
    }
    if !down {
        flags |= KEYEVENTF_KEYUP;
    }
    key(vk, 0, flags)
}

fn send(inputs: &[INPUT]) -> bool {
    (unsafe { SendInput(inputs, size_of::<INPUT>() as i32) }) as usize == inputs.len()
}

fn mouse(flags: MOUSE_EVENT_FLAGS, data: u32) -> INPUT {
    INPUT {
        r#type: INPUT_MOUSE,
        Anonymous: INPUT_0 {
            mi: MOUSEINPUT {
                dwFlags: flags,
                mouseData: data,
                ..Default::default()
            },
        },
    }
}

fn key(virtual_key: u16, scan: u16, flags: KEYBD_EVENT_FLAGS) -> INPUT {
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: VIRTUAL_KEY(virtual_key),
                wScan: scan,
                dwFlags: flags,
                ..Default::default()
            },
        },
    }
}

fn named_key(name: &str) -> Option<[INPUT; 2]> {
    let code = match name {
        "backspace" => VK_BACK,
        "delete" => VK_DELETE,
        "enter" => VK_RETURN,
        "escape" => VK_ESCAPE,
        "tab" => VK_TAB,
        "left" => VK_LEFT,
        "right" => VK_RIGHT,
        "up" => VK_UP,
        "down" => VK_DOWN,
        _ => return None,
    };
    let flags = if matches!(name, "delete" | "left" | "right" | "up" | "down") {
        KEYEVENTF_EXTENDEDKEY
    } else {
        Default::default()
    };
    Some([
        key(code.0, 0, flags),
        key(code.0, 0, flags | KEYEVENTF_KEYUP),
    ])
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::UI::Input::KeyboardAndMouse::VK_LWIN;

    #[test]
    fn windows_key_preserves_both_edges_and_extended_flag() {
        for down in [true, false] {
            let json = serde_json::to_string(&Command::KeyEvent {
                vk: VK_LWIN.0,
                extended: true,
                down,
            })
            .unwrap();
            let Command::KeyEvent {
                vk,
                extended,
                down: wire_down,
            } = serde_json::from_str(&json).unwrap()
            else {
                panic!("Expected a key event")
            };
            assert_eq!(wire_down, down);
            let input = physical_key(vk, extended, wire_down);
            assert_eq!(input.r#type, INPUT_KEYBOARD);
            let key = unsafe { input.Anonymous.ki };
            assert_eq!(key.wVk, VK_LWIN);
            assert!(key.dwFlags.contains(KEYEVENTF_EXTENDEDKEY));
            assert_eq!(key.dwFlags.contains(KEYEVENTF_KEYUP), !down);
        }
    }

    #[test]
    fn android_pointer_events_default_to_the_left_button() {
        let event: Command = serde_json::from_str(r#"{"type":"down","x":0.2,"y":0.6}"#).unwrap();
        assert!(matches!(
            event,
            Command::Down {
                button: Button::Left,
                ..
            }
        ));
    }
}
