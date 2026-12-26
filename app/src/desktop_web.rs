use anyhow::{Context, Result, ensure};
use rune::raw_window_handle::{HasWindowHandle, RawWindowHandle};
use std::{
    cell::RefCell,
    path::PathBuf,
    rc::Rc,
    time::{Duration, Instant},
};
use webview2_com::{
    CreateCoreWebView2ControllerCompletedHandler, CreateCoreWebView2EnvironmentCompletedHandler,
    Microsoft::Web::WebView2::Win32::{
        COREWEBVIEW2_PERMISSION_KIND, COREWEBVIEW2_PERMISSION_KIND_CAMERA,
        COREWEBVIEW2_PERMISSION_KIND_MICROPHONE, COREWEBVIEW2_PERMISSION_STATE_ALLOW,
        COREWEBVIEW2_PERMISSION_STATE_DENY,
        CreateCoreWebView2EnvironmentWithOptions, ICoreWebView2, ICoreWebView2Controller,
        ICoreWebView2PermissionRequestedEventArgs3,
    },
    NavigationCompletedEventHandler, PermissionRequestedEventHandler,
    WebMessageReceivedEventHandler, take_pwstr,
};
use windows::{
    Devices::Enumeration::{DeviceClass, DeviceInformation},
    Win32::{
        Foundation::{HWND, RECT},
        System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoUninitialize},
        UI::WindowsAndMessaging::*,
    },
    core::{BOOL, HSTRING, Interface, PCWSTR, PWSTR},
};

pub fn webcams() -> Result<Vec<String>> {
    use windows::Win32::System::Com::COINIT_MULTITHREADED;
    unsafe { CoInitializeEx(None, COINIT_MULTITHREADED).ok()? };
    let result = (|| {
        let list = DeviceInformation::FindAllAsyncDeviceClass(DeviceClass::VideoCapture)?.join()?;
        (0..list.Size()?)
            .map(|index| Ok(list.GetAt(index)?.Name()?.to_string_lossy()))
            .collect()
    })();
    unsafe { CoUninitialize() };
    result
}

pub struct EmbeddedPage {
    pub slot: rune::NativeView,
    launch: Option<(String, PathBuf)>,
    started: Instant,
    view: Rc<RefCell<EmbeddedView>>,
}

#[derive(Default)]
struct EmbeddedView {
    controller: Option<ICoreWebView2Controller>,
    bounds: RECT,
    position: RECT,
    loaded: bool,
    closed: bool,
    error: Option<anyhow::Error>,
}

struct Apartment;

impl Drop for Apartment {
    fn drop(&mut self) {
        unsafe { CoUninitialize() };
    }
}

thread_local! {
    static WEBVIEW_APARTMENT: Result<Apartment, windows::core::Error> =
        unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok().map(|()| Apartment) };
}

impl EmbeddedPage {
    pub fn new(address: String, data: PathBuf) -> Self {
        let slot = rune::NativeView::new();
        slot.set_occupied(true);
        Self {
            slot,
            launch: Some((address, data)),
            started: Instant::now(),
            view: Default::default(),
        }
    }

    pub fn poll(&mut self, waker: Option<rune::Waker>) -> Result<bool> {
        {
            let mut view = self.view.borrow_mut();
            if let Some(error) = view.error.take() {
                return Err(error);
            }
            if view.closed {
                return Ok(false);
            }
            ensure!(
                view.loaded || self.started.elapsed() < Duration::from_secs(15),
                "The page took too long to open."
            );
        }
        let Ok(handle) = self.slot.window_handle() else {
            return Ok(true);
        };
        let RawWindowHandle::Win32(handle) = handle.as_raw() else {
            return Ok(true);
        };
        let parent = HWND(handle.hwnd.get() as _);
        if let Some((address, folder)) = self.launch.take() {
            WEBVIEW_APARTMENT.with(|result| result.as_ref().map(|_| ()).map_err(Clone::clone))?;
            self.start(parent, address, folder, waker)
                .context("Could not start the embedded page")?;
        }
        let mut view = self.view.borrow_mut();
        if let Some(controller) = view.controller.clone() {
            let (mut bounds, mut position) = (RECT::default(), RECT::default());
            unsafe {
                GetClientRect(parent, &mut bounds)?;
                GetWindowRect(parent, &mut position)?;
                if view.bounds != bounds {
                    controller.SetBounds(bounds)?;
                    view.bounds = bounds;
                }
                if view.position != position {
                    controller.NotifyParentWindowPositionChanged()?;
                    view.position = position;
                }
            }
        }
        Ok(true)
    }

    fn start(
        &self,
        parent: HWND,
        address: String,
        folder: PathBuf,
        waker: Option<rune::Waker>,
    ) -> Result<()> {
        let view = Rc::downgrade(&self.view);
        let folder = HSTRING::from(folder.as_os_str());
        let handler = CreateCoreWebView2EnvironmentCompletedHandler::create(Box::new(
            move |result, environment| {
                let Some(state) = view.upgrade() else {
                    return Ok(());
                };
                let finish = || -> Result<()> {
                    result?;
                    let environment =
                        environment.context("WebView2 did not provide an environment")?;
                    let waker = waker.clone();
                    let handler = CreateCoreWebView2ControllerCompletedHandler::create(Box::new(
                        move |result, controller| {
                            let Some(state) = view.upgrade() else {
                                if let Some(controller) = controller {
                                    let _ = unsafe { controller.Close() };
                                }
                                return Ok(());
                            };
                            let finish = || -> Result<()> {
                                result?;
                                let controller =
                                    controller.context("WebView2 did not provide a view")?;
                                state.borrow_mut().controller = Some(controller.clone());
                                setup_page(&state, &controller, &address, waker.clone())
                            };
                            if let Err(error) = finish() {
                                state.borrow_mut().error = Some(error);
                            }
                            if let Some(wake) = waker {
                                wake();
                            }
                            Ok(())
                        },
                    ));
                    unsafe { environment.CreateCoreWebView2Controller(parent, &handler)? };
                    Ok(())
                };
                if let Err(error) = finish() {
                    state.borrow_mut().error = Some(error);
                }
                // The UI also polls while the slot is mounting or loading.
                Ok(())
            },
        ));
        unsafe {
            CreateCoreWebView2EnvironmentWithOptions(PCWSTR::null(), &folder, None, &handler)?
        };
        Ok(())
    }
}

impl Drop for EmbeddedPage {
    fn drop(&mut self) {
        if let Some(controller) = self.view.borrow_mut().controller.take() {
            let _ = unsafe { controller.Close() };
        }
    }
}

fn setup_page(
    state: &Rc<RefCell<EmbeddedView>>,
    controller: &ICoreWebView2Controller,
    address: &str,
    waker: Option<rune::Waker>,
) -> Result<()> {
    let web = unsafe { controller.CoreWebView2()? };
    configure_camera_permission(&web, address)?;
    let origin = url::Url::parse(address)?.origin();
    let view = Rc::downgrade(state);
    let wake = waker.clone();
    let message = WebMessageReceivedEventHandler::create(Box::new(move |_, args| {
        let (Some(state), Some(args)) = (view.upgrade(), args) else {
            return Ok(());
        };
        let mut source = PWSTR::null();
        unsafe { args.Source(&mut source)? };
        let local = url::Url::parse(&take_pwstr(source))
            .is_ok_and(|url| url.origin() == origin && url.path() == "/app/");
        if local {
            let mut message = PWSTR::null();
            unsafe { args.TryGetWebMessageAsString(&mut message)? };
            if take_pwstr(message) == "close-scanner" {
                state.borrow_mut().closed = true;
                if let Some(wake) = &wake {
                    wake();
                }
            }
        }
        Ok(())
    }));
    let view = Rc::downgrade(state);
    let navigation = NavigationCompletedEventHandler::create(Box::new(move |_, args| {
        let (Some(state), Some(args)) = (view.upgrade(), args) else {
            return Ok(());
        };
            if !state.borrow().loaded {
            let mut success = BOOL::default();
            unsafe { args.IsSuccess(&mut success)? };
                if success.as_bool() {
                    let controller = {
                        let mut view = state.borrow_mut();
                        view.loaded = true;
                        view.controller.clone()
                    };
                    if let Some(controller) = controller {
                        if let Err(error) = unsafe { controller.SetIsVisible(true) } {
                            state.borrow_mut().error = Some(error.into());
                        }
                    }
                } else {
                    state.borrow_mut().error =
                        Some(anyhow::anyhow!("Could not load the Molo Share page."));
            }
            if let Some(wake) = &waker {
                wake();
            }
        }
        Ok(())
    }));
    unsafe {
        web.add_WebMessageReceived(&message, &mut 0)?;
        web.add_NavigationCompleted(&navigation, &mut 0)?;
        controller.SetIsVisible(false)?;
        web.Navigate(&HSTRING::from(address))?;
    }
    Ok(())
}

fn camera_origin(address: &str) -> Option<url::Origin> {
    let url = url::Url::parse(address).ok()?;
    let chosen = url
        .query_pairs()
        .any(|(key, value)| key == "scan" && value == "1")
        && url::form_urlencoded::parse(url.fragment().unwrap_or_default().as_bytes())
            .any(|(key, value)| key == "camera" && !value.is_empty());
    (chosen
        && url.scheme() == "http"
        && url.host_str() == Some("127.0.0.1")
        && url.path() == "/app/")
        .then(|| url.origin())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn camera_permission_requires_a_chosen_webcam_on_the_local_scanner() {
        let scanner = "http://127.0.0.1:48732/app/?scan=1";
        assert_eq!(
            camera_origin(&format!("{scanner}#camera=C505e")),
            Some(url::Url::parse(scanner).unwrap().origin())
        );
        assert!(camera_origin(&format!("{scanner}#photo=1")).is_none());
        assert!(camera_origin("http://127.0.0.1:48732/app/#camera=C505e").is_none());
        assert!(camera_origin("http://192.168.1.25:48732/app/?scan=1#camera=C505e").is_none());
    }
}

fn configure_camera_permission(web: &ICoreWebView2, address: &str) -> Result<()> {
    let Some(selected_origin) = camera_origin(address) else {
        return Ok(());
    };
    let handler = PermissionRequestedEventHandler::create(Box::new(move |_, args| {
        let Some(args) = args else { return Ok(()) };
        let mut kind = COREWEBVIEW2_PERMISSION_KIND::default();
        unsafe { args.PermissionKind(&mut kind)? };
        if kind != COREWEBVIEW2_PERMISSION_KIND_CAMERA
            && kind != COREWEBVIEW2_PERMISSION_KIND_MICROPHONE
        {
            return Ok(());
        }
        let mut uri = PWSTR::null();
        unsafe { args.Uri(&mut uri)? };
        let origin = url::Url::parse(&take_pwstr(uri))
            .ok()
            .map(|url| url.origin());
        let allow = kind == COREWEBVIEW2_PERMISSION_KIND_CAMERA
            && origin.as_ref() == Some(&selected_origin);
        // The native webcam choice grants permission only within this scanner window.
        // If the runtime cannot make that decision temporary, leave its default prompt in place.
        if let Ok(temporary) = args.cast::<ICoreWebView2PermissionRequestedEventArgs3>() {
            unsafe {
                temporary.SetSavesInProfile(false)?;
                args.SetState(if allow {
                    COREWEBVIEW2_PERMISSION_STATE_ALLOW
                } else {
                    COREWEBVIEW2_PERMISSION_STATE_DENY
                })?;
            }
        }
        Ok(())
    }));
    let mut token = 0;
    unsafe { web.add_PermissionRequested(&handler, &mut token)? };
    Ok(())
}
