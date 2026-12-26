use super::{Command, Pairing, Shared, exchange};
use crate::desktop_remote::display::{self, Button};
use anyhow::{Context, Result, ensure};
use std::{
    cell::{Cell, RefCell},
    ptr::null,
    sync::Arc,
    thread,
};
use windows::{
    Win32::{
        Foundation::{COLORREF, HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM},
        Graphics::{
            Gdi::{
                BITMAPINFO, BITMAPINFOHEADER, BLACK_BRUSH, BeginPaint, DIB_RGB_COLORS, EndPaint,
                FillRect, GetStockObject, HBRUSH, InvalidateRect, PAINTSTRUCT, SRCCOPY,
                ScreenToClient, SetBkMode, SetTextColor, StretchDIBits, TRANSPARENT, TextOutW,
            },
            Imaging::{
                CLSID_WICImagingFactory, GUID_ContainerFormatJpeg, GUID_WICPixelFormat32bppBGR,
                IWICImagingFactory, IWICPalette, WICBitmapDitherTypeNone,
                WICBitmapPaletteTypeCustom, WICDecodeMetadataCacheOnDemand,
            },
        },
        System::{
            Com::{
                CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx,
                CoUninitialize,
            },
            LibraryLoader::GetModuleHandleW,
        },
        UI::{
            Input::KeyboardAndMouse::{ReleaseCapture, SetCapture},
            Shell::SHCreateMemStream,
            WindowsAndMessaging::*,
        },
    },
    core::{PCWSTR, w},
};

const CLASS: PCWSTR = w!("MoloShareRemoteViewer");
const NEXT_DISPLAY: usize = 1;
const DISCONNECT: usize = 2;

thread_local! {
    static WINDOW: RefCell<Option<RemoteWindow>> = const { RefCell::new(None) };
}

struct RemoteWindow {
    hwnd: HWND,
    shared: Arc<Shared>,
    local_ui: Cell<bool>,
    buttons: Cell<u8>,
    wheel_delta: Cell<i32>,
    painted: RefCell<Option<Arc<Image>>>,
    status: RefCell<String>,
}

pub(super) fn open(pairing: Pairing, shared: Arc<Shared>) -> Result<()> {
    display::prepare_thread();
    let instance = HINSTANCE(unsafe { GetModuleHandleW(None)? }.0);
    let class = WNDCLASSW {
        lpfnWndProc: Some(window_proc),
        hInstance: instance,
        hCursor: unsafe { LoadCursorW(None, IDC_ARROW)? },
        lpszClassName: CLASS,
        ..Default::default()
    };
    // The class stays registered for subsequent sessions in this process.
    unsafe { RegisterClassW(&class) };
    let hwnd = unsafe {
        CreateWindowExW(
            WINDOW_EX_STYLE::default(),
            CLASS,
            w!("Molo Share · Remote Control"),
            WS_OVERLAPPEDWINDOW,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            1000,
            670,
            None,
            None,
            Some(instance),
            None,
        )?
    };
    let result = run_window(hwnd, instance, pairing, shared);
    WINDOW.with_borrow_mut(|window| *window = None);
    if unsafe { IsWindow(Some(hwnd)) }.as_bool() {
        let _ = unsafe { DestroyWindow(hwnd) };
    }
    result
}

fn run_window(
    hwnd: HWND,
    instance: HINSTANCE,
    pairing: Pairing,
    shared: Arc<Shared>,
) -> Result<()> {
    let menu = unsafe { CreateMenu()? };
    let menu_result = unsafe {
        AppendMenuW(
            menu,
            MF_STRING | MF_GRAYED,
            NEXT_DISPLAY,
            w!("Next display"),
        )
        .and_then(|_| AppendMenuW(menu, MF_STRING, DISCONNECT, w!("Disconnect")))
        .and_then(|_| SetMenu(hwnd, Some(menu)))
    };
    if let Err(error) = menu_result {
        let _ = unsafe { DestroyMenu(menu) };
        return Err(error.into());
    }
    WINDOW.with_borrow_mut(|slot| {
        *slot = Some(RemoteWindow {
            hwnd,
            shared: shared.clone(),
            local_ui: Cell::new(false),
            buttons: Cell::new(0),
            wheel_delta: Cell::new(0),
            painted: RefCell::new(None),
            status: RefCell::new(String::new()),
        });
    });
    let hook = unsafe { SetWindowsHookExW(WH_KEYBOARD_LL, Some(keyboard), Some(instance), 0) }
        .context("Windows could not enable keyboard forwarding")?;
    let result = run_loop(hwnd, pairing, shared);
    let _ = unsafe { UnhookWindowsHookEx(hook) };
    result
}

fn run_loop(hwnd: HWND, pairing: Pairing, shared: Arc<Shared>) -> Result<()> {
    ensure!(
        unsafe { SetTimer(Some(hwnd), 1, 16, None) } != 0,
        "Could not start the display window."
    );
    thread::Builder::new()
        .name("molo-remote-client".into())
        .spawn(move || {
            if let Err(error) = exchange(pairing, &shared) {
                let mut view = shared.view.lock().unwrap();
                if !view.closed {
                    view.ready = false;
                    view.input.clear();
                    view.frame = None;
                    view.displays.clear();
                    view.status = error.to_string();
                }
            }
        })?;
    unsafe {
        let _ = ShowWindow(hwnd, SW_SHOWNORMAL);
        let _ = SetForegroundWindow(hwnd);
        let mut msg = MSG::default();
        loop {
            match GetMessageW(&mut msg, None, 0, 0).0 {
                -1 => return Err(windows::core::Error::from_thread().into()),
                0 => return Ok(()),
                _ => {
                    let _ = TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
            }
        }
    }
}

unsafe extern "system" fn keyboard(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32
        && WINDOW.with_borrow(|slot| {
            let Some(window) = slot else { return false };
            if !window.active() {
                return false;
            }
            let key = unsafe { &*(lparam.0 as *const KBDLLHOOKSTRUCT) };
            // Only forward physical events. In particular, never forward SendInput events.
            if key.flags.contains(LLKHF_INJECTED) || !(1..=254).contains(&key.vkCode) {
                return false;
            }
            window.shared.send(Command::KeyEvent {
                vk: key.vkCode as u16,
                extended: key.flags.contains(LLKHF_EXTENDED),
                down: !key.flags.contains(LLKHF_UP),
            })
        })
    {
        return LRESULT(1);
    }
    unsafe { CallNextHookEx(None, code, wparam, lparam) }
}

unsafe extern "system" fn window_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let handled = WINDOW.with_borrow(|slot| {
        let Some(window) = slot else { return false };
        match msg {
            WM_PAINT => window.paint(),
            WM_TIMER => window.refresh(),
            WM_ACTIVATE if wparam.0 & 0xffff == WA_INACTIVE as usize => window.release(),
            WM_ENTERSIZEMOVE | WM_ENTERMENULOOP => {
                window.local_ui.set(true);
                window.release();
            }
            WM_EXITSIZEMOVE | WM_EXITMENULOOP => window.local_ui.set(false),
            WM_CANCELMODE | WM_CAPTURECHANGED if window.buttons.get() != 0 => window.release(),
            WM_COMMAND if wparam.0 == NEXT_DISPLAY => window.next_display(),
            WM_COMMAND if wparam.0 == DISCONNECT => {
                let _ = unsafe { DestroyWindow(hwnd) };
            }
            WM_DESTROY => {
                let mut view = window.shared.view.lock().unwrap();
                view.closed = true;
                view.status.clear();
                window.shared.pending.notify_one();
                unsafe { PostQuitMessage(0) };
            }
            WM_MOUSEMOVE | WM_MOUSEWHEEL | WM_LBUTTONDOWN | WM_LBUTTONUP | WM_RBUTTONDOWN
            | WM_RBUTTONUP | WM_MBUTTONDOWN | WM_MBUTTONUP => window.pointer(msg, wparam, lparam),
            _ => return false,
        }
        true
    });
    if handled {
        LRESULT(0)
    } else {
        unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
    }
}

impl RemoteWindow {
    fn active(&self) -> bool {
        !self.local_ui.get() && unsafe { GetForegroundWindow() } == self.hwnd
    }

    fn release(&self) {
        self.shared.release();
        self.wheel_delta.set(0);
        if self.buttons.replace(0) != 0 {
            let _ = unsafe { ReleaseCapture() };
        }
    }

    fn refresh(&self) {
        let view = self.shared.view.lock().unwrap();
        if view.closed {
            drop(view);
            let _ = unsafe { DestroyWindow(self.hwnd) };
            return;
        }
        let refresh = match (&view.frame, &*self.painted.borrow()) {
            (Some(current), Some(shown)) => !Arc::ptr_eq(current, shown),
            (None, None) => false,
            _ => true,
        } || view.status != *self.status.borrow();
        let multiple = view.displays.len() > 1;
        drop(view);
        unsafe {
            let menu = GetMenu(self.hwnd);
            let flags = MF_BYCOMMAND | if multiple { MF_ENABLED } else { MF_GRAYED };
            if GetMenuState(menu, NEXT_DISPLAY as u32, MF_BYCOMMAND) & MF_GRAYED.0
                != flags.0 & MF_GRAYED.0
            {
                let _ = EnableMenuItem(menu, NEXT_DISPLAY as u32, flags);
                let _ = DrawMenuBar(self.hwnd);
            }
            if refresh {
                let _ = InvalidateRect(Some(self.hwnd), None, false);
            }
        }
    }

    fn next_display(&self) {
        self.release();
        let mut view = self.shared.view.lock().unwrap();
        if view.displays.len() < 2 {
            return;
        }
        let next = view
            .displays
            .iter()
            .position(|monitor| monitor.id == view.selected)
            .map_or(0, |index| (index + 1) % view.displays.len());
        let monitor = &view.displays[next];
        view.status = format!("Switching to {}…", monitor.name);
        view.target = Some(view.displays[next].id.clone());
        view.ready = false;
        view.frame = None;
        self.shared.pending.notify_one();
    }

    fn paint(&self) {
        let (image, status, selected) = {
            let view = self.shared.view.lock().unwrap();
            (
                view.frame.clone(),
                view.status.clone(),
                view.selected.clone(),
            )
        };
        let client = self.client();
        let mut paint = PAINTSTRUCT::default();
        unsafe {
            let dc = BeginPaint(self.hwnd, &mut paint);
            FillRect(dc, &client, HBRUSH(GetStockObject(BLACK_BRUSH).0));
            if let Some(image) = &image {
                let bounds = image.fit(client);
                let info = BITMAPINFO {
                    bmiHeader: BITMAPINFOHEADER {
                        biSize: size_of::<BITMAPINFOHEADER>() as u32,
                        biWidth: image.width,
                        biHeight: -image.height,
                        biPlanes: 1,
                        biBitCount: 32,
                        ..Default::default()
                    },
                    ..Default::default()
                };
                StretchDIBits(
                    dc,
                    bounds.left,
                    bounds.top,
                    bounds.right - bounds.left,
                    bounds.bottom - bounds.top,
                    0,
                    0,
                    image.width,
                    image.height,
                    Some(image.pixels.as_ptr().cast()),
                    &info,
                    DIB_RGB_COLORS,
                    SRCCOPY,
                );
            }
            if !status.is_empty() {
                let banner = RECT {
                    bottom: 42,
                    ..client
                };
                FillRect(dc, &banner, HBRUSH(GetStockObject(BLACK_BRUSH).0));
                SetTextColor(dc, COLORREF(0x00ffffff));
                SetBkMode(dc, TRANSPARENT);
                let text: Vec<_> = status.encode_utf16().collect();
                let _ = TextOutW(dc, 16, 13, &text);
            }
            let _ = EndPaint(self.hwnd, &paint);
        }
        let mut view = self.shared.view.lock().unwrap();
        if view.selected == selected
            && status.is_empty()
            && view.status.is_empty()
            && let (Some(shown), Some(current)) = (&image, &view.frame)
            && (shown.width, shown.height) == (current.width, current.height)
        {
            view.ready = true;
        }
        self.painted.replace(image);
        self.status.replace(status);
    }

    fn client(&self) -> RECT {
        let mut bounds = RECT::default();
        let _ = unsafe { GetClientRect(self.hwnd, &mut bounds) };
        bounds
    }

    fn pointer(&self, msg: u32, wparam: WPARAM, lparam: LPARAM) {
        if !self.active() {
            return;
        }
        let buttons = self.buttons.get();
        let mut pos = POINT {
            x: lparam.0 as i16 as i32,
            y: (lparam.0 >> 16) as i16 as i32,
        };
        if msg == WM_MOUSEWHEEL {
            let _ = unsafe { ScreenToClient(self.hwnd, &mut pos) };
        }
        let bounds = match &*self.painted.borrow() {
            Some(image) => image.fit(self.client()),
            None => return,
        };
        if bounds.right <= bounds.left || bounds.bottom <= bounds.top {
            return;
        }
        let drag = buttons != 0 && !matches!(msg, WM_LBUTTONDOWN | WM_RBUTTONDOWN | WM_MBUTTONDOWN);
        if !drag
            && (pos.x < bounds.left
                || pos.x >= bounds.right
                || pos.y < bounds.top
                || pos.y >= bounds.bottom)
        {
            return;
        }
        let x = ((pos.x - bounds.left) as f32 / (bounds.right - bounds.left - 1).max(1) as f32)
            .clamp(0.0, 1.0);
        let y = ((pos.y - bounds.top) as f32 / (bounds.bottom - bounds.top - 1).max(1) as f32)
            .clamp(0.0, 1.0);
        let (button, mask) = match msg {
            WM_LBUTTONDOWN | WM_LBUTTONUP => (Button::Left, 1),
            WM_RBUTTONDOWN | WM_RBUTTONUP => (Button::Right, 2),
            WM_MBUTTONDOWN | WM_MBUTTONUP => (Button::Middle, 4),
            WM_MOUSEWHEEL => {
                let delta = self.wheel_delta.get() + (wparam.0 >> 16) as i16 as i32;
                self.wheel_delta.set(delta % 120);
                if delta / 120 != 0 {
                    self.shared.send(Command::Wheel {
                        x,
                        y,
                        steps: delta / 120,
                    });
                }
                return;
            }
            _ => {
                self.shared.send(Command::Move { x, y });
                return;
            }
        };
        if matches!(msg, WM_LBUTTONDOWN | WM_RBUTTONDOWN | WM_MBUTTONDOWN) {
            if self.shared.send(Command::Down { x, y, button }) {
                self.buttons.set(buttons | mask);
                unsafe { SetCapture(self.hwnd) };
            }
        } else if buttons & mask != 0 {
            self.shared.send(Command::Up { x, y, button });
            self.buttons.set(buttons & !mask);
            if self.buttons.get() == 0 {
                let _ = unsafe { ReleaseCapture() };
            }
        }
    }
}

pub(super) struct Image {
    pub width: i32,
    pub height: i32,
    pixels: Vec<u8>,
}

impl Image {
    fn fit(&self, client: RECT) -> RECT {
        let scale = (client.right as f32 / self.width as f32)
            .min(client.bottom as f32 / self.height as f32);
        let width = (scale * self.width as f32).round() as i32;
        let height = (scale * self.height as f32).round() as i32;
        let left = (client.right - width) / 2;
        let top = (client.bottom - height) / 2;
        RECT {
            left,
            top,
            right: left + width,
            bottom: top + height,
        }
    }
}

struct Apartment;

impl Drop for Apartment {
    fn drop(&mut self) {
        unsafe { CoUninitialize() };
    }
}

pub(super) struct Decoder {
    factory: IWICImagingFactory,
    _apartment: Apartment,
}

impl Decoder {
    pub(super) fn new() -> Result<Self> {
        unsafe { CoInitializeEx(None, COINIT_MULTITHREADED).ok()? };
        let apartment = Apartment;
        let factory =
            unsafe { CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)? };
        Ok(Self {
            factory,
            _apartment: apartment,
        })
    }

    pub(super) fn decode(&self, jpeg: &[u8]) -> Result<Image> {
        unsafe {
            let stream =
                SHCreateMemStream(Some(jpeg)).context("Could not read the display frame")?;
            let decoder = self
                .factory
                .CreateDecoder(&GUID_ContainerFormatJpeg, null())?;
            decoder.Initialize(&stream, WICDecodeMetadataCacheOnDemand)?;
            let frame = decoder.GetFrame(0)?;
            let (mut width, mut height) = (0, 0);
            frame.GetSize(&mut width, &mut height)?;
            ensure!(
                (1..=2560).contains(&width) && (1..=2560).contains(&height),
                "The other PC sent invalid display dimensions."
            );
            let converter = self.factory.CreateFormatConverter()?;
            converter.Initialize(
                &frame,
                &GUID_WICPixelFormat32bppBGR,
                WICBitmapDitherTypeNone,
                None::<&IWICPalette>,
                0.0,
                WICBitmapPaletteTypeCustom,
            )?;
            let mut pixels = vec![0; (width * height * 4) as usize];
            converter.CopyPixels(null(), width * 4, &mut pixels)?;
            Ok(Image {
                width: width as i32,
                height: height as i32,
                pixels,
            })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_the_hosts_jpeg_into_a_windows_frame() {
        let mut jpeg = Vec::new();
        jpeg_encoder::Encoder::new(&mut jpeg, 76)
            .encode(&[0; 24], 4, 2, jpeg_encoder::ColorType::Rgb)
            .unwrap();
        let image = Decoder::new().unwrap().decode(&jpeg).unwrap();
        assert_eq!((image.width, image.height, image.pixels.len()), (4, 2, 32));
        let bounds = image.fit(RECT {
            right: 100,
            bottom: 100,
            ..Default::default()
        });
        assert_eq!(
            (bounds.left, bounds.top, bounds.right, bounds.bottom),
            (0, 25, 100, 75)
        );
    }
}
