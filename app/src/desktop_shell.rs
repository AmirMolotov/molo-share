use crate::desktop::display_path;
use anyhow::{Context, Result};
use std::{path::Path, thread, time::Duration};
use windows::{
    Win32::{
        Foundation::{ERROR_NO_ASSOCIATION, HANDLE, HWND, LPARAM, RECT},
        Graphics::Gdi::{
            GetMonitorInfoW, HMONITOR, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromWindow,
        },
        System::{
            Com::{
                CLSCTX_ALL, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
                CoTaskMemFree, CoUninitialize, IBindCtx,
            },
            Variant::VARIANT,
        },
        UI::{
            Input::KeyboardAndMouse::GetActiveWindow,
            Shell::{
                IShellFolderViewDual, IShellWindows, IWebBrowser2, OAIF_EXEC, OPENASINFO,
                SE_ERR_NOASSOC, SEE_MASK_FLAG_NO_UI, SEE_MASK_HMONITOR, SHELLEXECUTEINFOW,
                SHELLEXECUTEINFOW_0, SHOpenFolderAndSelectItems, SHOpenWithDialog,
                SHParseDisplayName, ShellExecuteExW, ShellWindows,
            },
            WindowsAndMessaging::{
                EnumWindows, GetForegroundWindow, GetWindowPlacement, GetWindowTextW,
                IsWindowVisible, SW_SHOWMAXIMIZED, SW_SHOWNORMAL, SetForegroundWindow,
                SetWindowPlacement, ShowWindowAsync, WINDOWPLACEMENT, WPF_ASYNCWINDOWPLACEMENT,
            },
        },
    },
    core::{BOOL, Interface, PCWSTR},
};

struct Apartment;

impl Drop for Apartment {
    fn drop(&mut self) {
        unsafe { CoUninitialize() };
    }
}

pub fn open_received(path: &Path) -> Result<()> {
    let owner = unsafe { GetActiveWindow() };
    let monitor = owner_monitor(owner);
    let caption = DocumentCaption::new(path);
    let existing = caption
        .as_ref()
        .map(|name| document_windows(name))
        .unwrap_or_default();
    let name: Vec<_> = display_path(path).encode_utf16().chain([0]).collect();
    let mut launch = SHELLEXECUTEINFOW {
        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_FLAG_NO_UI
            | if monitor.is_invalid() {
                0
            } else {
                SEE_MASK_HMONITOR
            },
        hwnd: owner,
        lpFile: PCWSTR(name.as_ptr()),
        nShow: SW_SHOWNORMAL.0,
        Anonymous: SHELLEXECUTEINFOW_0 {
            hMonitor: HANDLE(monitor.0),
        },
        ..Default::default()
    };
    if let Err(error) = unsafe { ShellExecuteExW(&mut launch) } {
        if launch.hInstApp.0 as usize != SE_ERR_NOASSOC as usize
            && error.code() != ERROR_NO_ASSOCIATION.to_hresult()
        {
            return Err(error).context("Windows could not open this file");
        }
        let ask = OPENASINFO {
            pcszFile: launch.lpFile,
            pcszClass: PCWSTR::null(),
            oaifInFlags: OAIF_EXEC,
        };
        unsafe { SHOpenWithDialog(owner_option(owner), &ask) }
            .context("Windows could not show an app for this file")?;
    }

    // Store apps and reused application windows can ignore the shell's monitor hint.
    if let Some(caption) = caption {
        let owner_id = owner.0 as usize;
        place_after_launch(owner, monitor, move || {
            let foreground = unsafe { GetForegroundWindow() }.0 as usize;
            let mut windows = document_windows(&caption);
            windows.retain(|&window| window != owner_id);
            windows
                .iter()
                .copied()
                .find(|&window| window == foreground)
                .or_else(|| {
                    windows
                        .into_iter()
                        .find(|window| !existing.contains(window))
                })
        });
    }
    Ok(())
}

pub fn reveal_received(path: &Path) -> Result<()> {
    let owner = unsafe { GetActiveWindow() };
    let monitor = owner_monitor(owner);
    let path = display_path(path);
    let name: Vec<_> = path.encode_utf16().chain([0]).collect();
    let mut item = std::ptr::null_mut();
    unsafe {
        SHParseDisplayName(PCWSTR(name.as_ptr()), None::<&IBindCtx>, &mut item, 0, None)
            .context("File Explorer could not find this file")?;
        let result = SHOpenFolderAndSelectItems(item, None, 0);
        CoTaskMemFree(Some(item.cast()));
        result.context("File Explorer could not select this file")?;
    }
    place_after_launch(owner, monitor, move || {
        let shell = unsafe { CoCreateInstance(&ShellWindows, None, CLSCTX_ALL) }.ok()?;
        selected_explorer(&shell, &path)
    });
    Ok(())
}

fn owner_option(owner: HWND) -> Option<HWND> {
    (!owner.is_invalid()).then_some(owner)
}

fn owner_monitor(owner: HWND) -> HMONITOR {
    owner_option(owner)
        .map(|window| unsafe { MonitorFromWindow(window, MONITOR_DEFAULTTONEAREST) })
        .unwrap_or_default()
}

fn place_after_launch(
    owner: HWND,
    monitor: HMONITOR,
    mut find: impl FnMut() -> Option<usize> + Send + 'static,
) {
    if monitor.is_invalid() {
        return;
    }
    let owner = owner.0 as usize;
    let monitor = monitor.0 as usize;
    thread::spawn(move || {
        if unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }.is_err() {
            return;
        }
        let _apartment = Apartment;
        for _ in 0..24 {
            if let Some(found) = find() {
                let window = HWND(found as _);
                move_to_monitor(window, HMONITOR(monitor as _));
                let foreground = unsafe { GetForegroundWindow() };
                if foreground.0 as usize == owner {
                    let _ = unsafe { SetForegroundWindow(window) };
                }
                break;
            }
            thread::sleep(Duration::from_millis(100));
        }
    });
}

struct DocumentCaption {
    name: String,
    stem: String,
}

impl DocumentCaption {
    fn new(path: &Path) -> Option<Self> {
        Some(Self {
            name: path.file_name()?.to_str()?.to_lowercase(),
            stem: path.file_stem()?.to_str()?.to_lowercase(),
        })
    }

    fn matches(&self, title: &str) -> bool {
        let title = title.to_lowercase();
        [&self.name, &self.stem].into_iter().any(|name| {
            title
                .strip_prefix(name)
                .is_some_and(|suffix| suffix.is_empty() || suffix.starts_with(" - "))
        })
    }
}

fn document_windows(caption: &DocumentCaption) -> Vec<usize> {
    struct Search<'a> {
        caption: &'a DocumentCaption,
        windows: Vec<usize>,
    }

    unsafe extern "system" fn visit(window: HWND, parameter: LPARAM) -> BOOL {
        let search = unsafe { &mut *(parameter.0 as *mut Search<'_>) };
        if unsafe { IsWindowVisible(window) }.as_bool() {
            let mut title = [0; 512];
            let length = unsafe { GetWindowTextW(window, &mut title) } as usize;
            if length > 0
                && search
                    .caption
                    .matches(&String::from_utf16_lossy(&title[..length]))
            {
                search.windows.push(window.0 as usize);
            }
        }
        true.into()
    }

    let mut search = Search {
        caption,
        windows: Vec::new(),
    };
    let _ = unsafe { EnumWindows(Some(visit), LPARAM((&raw mut search) as isize)) };
    search.windows
}

fn selected_explorer(shell: &IShellWindows, path: &str) -> Option<usize> {
    let foreground = unsafe { GetForegroundWindow() }.0 as usize;
    let count = unsafe { shell.Count() }.ok()?;
    let matches = (0..count).filter_map(|index| {
        let window: IWebBrowser2 = unsafe { shell.Item(&VARIANT::from(index)) }
            .ok()?
            .cast()
            .ok()?;
        let view: IShellFolderViewDual = unsafe { window.Document() }.ok()?.cast().ok()?;
        let items = unsafe { view.SelectedItems() }.ok()?;
        if unsafe { items.Count() }.ok()? != 1 {
            return None;
        }
        let item = unsafe { items.Item(&VARIANT::from(0_i32)) }.ok()?;
        let selected = unsafe { item.Path() }.ok()?.to_string();
        if selected.to_lowercase() != path.to_lowercase() {
            return None;
        }
        let handle = unsafe { window.HWND() }.ok()?.0 as usize;
        unsafe { IsWindowVisible(HWND(handle as _)) }
            .as_bool()
            .then_some(handle)
    });
    matches.min_by_key(|&window| window != foreground)
}

fn move_to_monitor(window: HWND, monitor: HMONITOR) {
    if unsafe { MonitorFromWindow(window, MONITOR_DEFAULTTONEAREST) } == monitor {
        return;
    }
    let mut info = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    let mut placement = WINDOWPLACEMENT {
        length: size_of::<WINDOWPLACEMENT>() as u32,
        ..Default::default()
    };
    if !unsafe { GetMonitorInfoW(monitor, &mut info) }.as_bool()
        || unsafe { GetWindowPlacement(window, &mut placement) }.is_err()
    {
        return;
    }
    let work_width = info.rcWork.right - info.rcWork.left;
    let work_height = info.rcWork.bottom - info.rcWork.top;
    let previous = placement.rcNormalPosition;
    let width = (previous.right - previous.left).min(work_width);
    let height = (previous.bottom - previous.top).min(work_height);
    // WINDOWPLACEMENT expects workspace points, excluding the monitor's taskbar inset.
    let left = info.rcMonitor.left + (work_width - width) / 2;
    let top = info.rcMonitor.top + (work_height - height) / 2;
    placement.rcNormalPosition = RECT {
        left,
        top,
        right: left + width,
        bottom: top + height,
    };
    placement.flags |= WPF_ASYNCWINDOWPLACEMENT;
    // Explorer can retain its original monitor if asked to move while maximized.
    let maximized = placement.showCmd == SW_SHOWMAXIMIZED.0 as u32;
    if maximized {
        placement.showCmd = SW_SHOWNORMAL.0 as u32;
    }
    if unsafe { SetWindowPlacement(window, &placement) }.is_ok() && maximized {
        for _ in 0..10 {
            if unsafe { MonitorFromWindow(window, MONITOR_DEFAULTTONEAREST) } == monitor {
                break;
            }
            thread::sleep(Duration::from_millis(25));
        }
        let _ = unsafe { ShowWindowAsync(window, SW_SHOWMAXIMIZED) };
    }
}
