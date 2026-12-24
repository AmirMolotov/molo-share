mod palette;
mod playback;
mod ui;

#[cfg(not(target_os = "android"))]
mod desktop;
#[cfg(windows)]
mod desktop_shell;
#[cfg(windows)]
mod desktop_remote;
#[cfg(windows)]
mod desktop_thumbnail;
#[cfg(target_os = "android")]
mod mobile;
#[cfg(target_os = "android")]
mod peer;

#[cfg(not(target_os = "android"))]
use desktop as platform;
#[cfg(target_os = "android")]
use mobile as platform;

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Page {
    #[default]
    Connect,
    Files,
    Offline,
    Transfers,
    Preferences,
}

pub fn start() {
    let mobile = cfg!(target_os = "android");
    let size = if mobile {
        (390.0, 844.0)
    } else {
        (1080.0, 720.0)
    };
    let spec = rune::AppSpec {
        min_size: (!mobile).then_some((550.0, 520.0)),
        setup: Some(platform::setup),
        poll: Some(platform::poll),
        on_key: Some(platform::on_key),
        ..rune::AppSpec::new("Molo Share", size, platform::State::new, ui::view)
    };
    rune::App::new(spec).run();
}

#[cfg(target_os = "android")]
rune::android_main!(start);
