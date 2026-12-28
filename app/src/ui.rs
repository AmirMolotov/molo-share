use crate::{
    Page,
    platform::{self, State},
};
use molo_share_core::{Entry, Transfer};
use rune::{Color, Cx, El, Icon, Spring, TextStyle, Tx, col, el, icon, row, text};

pub use crate::palette::*;

macro_rules! stroke_icon {
    ($name:ident, $path:literal) => {
        static $name: Icon = Icon {
            name: stringify!($name),
            view: 24.0,
            body: concat!(r#"<path fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round" d=""#, $path, r#""/>"#),
        };
    };
}

stroke_icon!(SHARE, "M3 8h17m-4-4 4 4-4 4M21 16H4m4-4-4 4 4 4");
stroke_icon!(
    FOLDER,
    "M3 7a2 2 0 0 1 2-2h4l2 2h8a2 2 0 0 1 2 2v9a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2z"
);
stroke_icon!(
    QR,
    "M3 3h7v7H3zM14 3h7v7h-7zM3 14h7v7H3zM14 14h3v3h4m-7 0v4h3m4-1v1"
);
stroke_icon!(
    SCAN,
    "M3 8V5a2 2 0 0 1 2-2h3m8 0h3a2 2 0 0 1 2 2v3m0 8v3a2 2 0 0 1-2 2h-3m-8 0H5a2 2 0 0 1-2-2v-3m1-4h16"
);
stroke_icon!(
    INBOX,
    "M3 13l3-7h12l3 7v5a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2zm0 0h5l2 3h4l2-3h5"
);
stroke_icon!(COPY, "M8 8h12v13H8zM16 5V3H4v13h1");
stroke_icon!(REFRESH, "M20 6v5h-5m5 0a8 8 0 1 0-1 6");
stroke_icon!(STOP, "M6 6h12v12H6z");
stroke_icon!(FILE, "M6 3h8l4 4v14H6zM14 3v5h4");
stroke_icon!(DOCUMENT, "M5 3h9l5 5v13H5zM14 3v5h5M8 12h8m-8 4h8");
stroke_icon!(ANDROID_APP, "M4 17v-2a8 8 0 0 1 16 0v2zM7 8 5 5m12 3 2-3M8.5 13h.1m6.8 0h.1");
stroke_icon!(WINDOWS_APP, "M3 5l8-1v7H3zm0 8h8v7l-8-1zm10-9 8-1v8h-8zm0 9h8v8l-8-1z");
stroke_icon!(APP_PACKAGE, "M3 7l9-4 9 4v10l-9 4-9-4zM3 7l9 4 9-4m-9 4v10M7 5l9 4");
stroke_icon!(ARCHIVE, "M3 4h18v5H3zm2 5v11h14V9M9 13h6m-4 3h2");
stroke_icon!(AUDIO, "M9 18V6l11-3v12M9 18c0 3-6 4-6 1s6-4 6-1zm11-3c0 3-6 4-6 1s6-4 6-1z");
stroke_icon!(SHEET, "M4 4h16v16H4zm0 6h16M4 15h16M10 10v10M15 10v10");
stroke_icon!(SLIDES, "M3 4h18v12H3zm9 12v4m-4 0h8M7 12l3-3 3 2 4-4");
stroke_icon!(CODE, "M8 7l-5 5 5 5m8-10 5 5-5 5m-2-13-4 16");
stroke_icon!(VIDEO, "M3 6h12v12H3zM15 10l6-3v10l-6-3");
stroke_icon!(PHOTO, "M3 4h18v16H3zM3 16l5-5 4 4 3-3 6 6M16 8h.1");
stroke_icon!(BLUETOOTH, "M7 7l10 10-5 4V3l5 4L7 17");
stroke_icon!(
    WIFI,
    "M3 8a14 14 0 0 1 18 0M6 12a9 9 0 0 1 12 0m-9 4a5 5 0 0 1 6 0m-3 4h.1"
);
stroke_icon!(ARROW, "M5 12h14m-5-5 5 5-5 5");
stroke_icon!(BACK, "M19 12H5m5-5-5 5 5 5");
stroke_icon!(CHEVRON_LEFT, "M15 5l-7 7 7 7");
stroke_icon!(CHEVRON_RIGHT, "M9 5l7 7-7 7");
stroke_icon!(OPEN, "M14 4h6v6m0-6-8 8m5 1v6H5V7h6");
stroke_icon!(SETTINGS, "M4 7h16M8 3v8m-4 6h16m-4-4v8");
stroke_icon!(
    SUN,
    "M12 2v3m0 14v3M2 12h3m14 0h3M5 5l2 2m10 10 2 2M5 19l2-2M17 7l2-2M16 12a4 4 0 1 1-8 0 4 4 0 1 1 8 0"
);
stroke_icon!(MOON, "M20 15a8 8 0 0 1-11-11 8.5 8.5 0 1 0 11 11z");
stroke_icon!(PLAY, "M8 4l12 8-12 8z");
stroke_icon!(PAUSE, "M9 5v14m6-14v14");
stroke_icon!(DOWNLOAD, "M12 3v12m-5-5 5 5 5-5M4 16v4h16v-4");
stroke_icon!(UPLOAD, "M12 16V4m-5 5 5-5 5 5M4 16v4h16v-4");

fn glyph(name: &str, size: f32, color: Color) -> El {
    let shape = match name {
        "folder" => &FOLDER,
        "qr" => &QR,
        "scan" => &SCAN,
        "inbox" => &INBOX,
        "copy" => &COPY,
        "refresh" => &REFRESH,
        "stop" => &STOP,
        "file" => &FILE,
        "document" => &DOCUMENT,
        "android-app" => &ANDROID_APP,
        "windows-app" => &WINDOWS_APP,
        "app-package" => &APP_PACKAGE,
        "archive" => &ARCHIVE,
        "audio" => &AUDIO,
        "sheet" => &SHEET,
        "slides" => &SLIDES,
        "code" => &CODE,
        "video" => &VIDEO,
        "photo" => &PHOTO,
        "bluetooth" => &BLUETOOTH,
        "wifi" => &WIFI,
        "arrow" => &ARROW,
        "back" => &BACK,
        "previous" => &CHEVRON_LEFT,
        "next" => &CHEVRON_RIGHT,
        "open" => &OPEN,
        "settings" => &SETTINGS,
        "sun" => &SUN,
        "moon" => &MOON,
        "play" => &PLAY,
        "pause" => &PAUSE,
        "download" => &DOWNLOAD,
        "upload" => &UPLOAD,
        _ => &SHARE,
    };
    icon(shape, size).color(color)
}

pub fn label(value: impl Into<String>, size: f32, color: Color) -> El {
    text(value.into())
        .font(TextStyle::new(size, 600.0).lh(size * 1.28))
        .color(color)
}

pub fn body(value: impl Into<String>) -> El {
    text(value.into())
        .font(TextStyle::new(14.0, 400.0).lh(21.0))
        .color(muted())
        .wrap()
        .wrap_anywhere()
}

pub fn heading(title: &str, subtitle: &str) -> El {
    let size = if cfg!(target_os = "android") {
        29.0
    } else {
        34.0
    };
    col()
        .w_full()
        .gap(7.0)
        .child(
            text(title)
                .font(TextStyle::new(size, 650.0).lh(size + 7.0).tracking(-0.8))
                .color(ink()),
        )
        .child(body(subtitle))
}

pub fn icon_badge(name: &str) -> El {
    row()
        .size(42.0, 42.0)
        .justify_center()
        .center_y()
        .radius(11.0)
        .fill(accent_surface())
        .child(glyph(name, 22.0, accent()))
}

pub fn panel() -> El {
    panel_with_radius(20.0)
}

pub fn panel_with_radius(radius: f32) -> El {
    let panel = col()
        .w_full()
        .min_w(0.0)
        .padding(20.0)
        .gap(13.0)
        .radius(radius)
        .fill(surface());
    // The fill rounds only the background. Keep first-frame child paint inside it too.
    #[cfg(windows)]
    let panel = panel.clip_rounded(radius);
    panel
}

pub fn party_graph(devices: &[String]) -> El {
    let count = devices.len();
    let status = match count {
        0 => "Waiting for guests".into(),
        1 => "1 guest connected".into(),
        _ => format!("{count} guests connected"),
    };
    let line = || el().fill(accent());
    let mut graph = col()
        .w_full()
        .min_w(0.0)
        .padding(10.0)
        .radius(12.0)
        .fill(surface())
        .child(
            row()
                .w_full()
                .h(32.0)
                .center_y()
                .gap(8.0)
                .child(
                    row()
                        .size(32.0, 32.0)
                        .center()
                        .radius(9.0)
                        .fill(accent_surface())
                        .child(glyph("wifi", 18.0, accent())),
                )
                .child(label("This device · Host", 14.0, ink()).truncate()),
        );

    for (index, device) in devices.iter().enumerate() {
        let mut branch = col()
            .w(14.0)
            .h(42.0)
            .child(line().w(2.0).h(20.0))
            .child(line().w_full().h(2.0));
        if index + 1 < count {
            branch = branch.child(line().w(2.0).h(20.0));
        }
        graph = graph.child(
            row()
                .w_full()
                .h(42.0)
                .center_y()
                .pl(15.0)
                .child(branch)
                .child(
                    row()
                        .w(0.0)
                        .min_w(0.0)
                        .grow(1.0)
                        .h(34.0)
                        .px(10.0)
                        .center_y()
                        .gap(8.0)
                        .radius(8.0)
                        .fill(rail())
                        .help(device.clone())
                        .child(el().size(6.0, 6.0).radius(3.0).fill(accent()))
                        .child(
                            label(device, 13.0, ink())
                                .w(0.0)
                                .min_w(0.0)
                                .grow(1.0)
                                .truncate(),
                        ),
                ),
        );
    }

    col()
        .w_full()
        .gap(6.0)
        .child(label("Connections", 14.0, ink()))
        .child(graph)
        .child(body(status))
}

pub fn icon_button(
    key: impl Into<String>,
    title: impl Into<String>,
    shape: &str,
    action: impl Fn(&mut State, &mut Tx) + 'static,
) -> El {
    let title = title.into();
    action_row(key, action)
        .label(title.clone())
        .help(title)
        .size(44.0, 44.0)
        .radius(15.0)
        .fill(accent_surface())
        .hover(accent_hover())
        .child(glyph(shape, 19.0, accent()))
}

pub fn button(
    key: impl Into<String>,
    title: impl Into<String>,
    icon: &str,
    primary: bool,
    action: impl Fn(&mut State, &mut Tx) + 'static,
) -> El {
    let title = title.into();
    let foreground = if primary { WHITE } else { accent() };
    button_shell(key, &title, icon, primary, action).child(label(title, 13.0, foreground))
}

#[cfg(not(target_os = "android"))]
pub fn bounded_menu_button(
    key: impl Into<String>,
    title: impl Into<String>,
    icon: &str,
    action: impl Fn(&mut State, &mut Tx) + 'static,
) -> El {
    let title = title.into();
    button_shell(key, &title, icon, false, action).w_full().min_w(0.0).h(46.0).justify_start()
        .child(label(title, 13.0, accent()).w(0.0).grow(1.0).min_w(0.0)
            .wrap().wrap_anywhere().max_lines(2))
}

fn button_shell(
    key: impl Into<String>,
    title: &str,
    icon: &str,
    primary: bool,
    action: impl Fn(&mut State, &mut Tx) + 'static,
) -> El {
    let foreground = if primary { WHITE } else { accent() };
    let mut button = action_row(key, action)
        .label(title.to_owned())
        .px(15.0)
        .gap(7.0)
        .radius(if cfg!(target_os = "android") {
            24.0
        } else {
            12.0
        })
        .fill(if primary { primary_fill() } else { surface() })
        .hover(if primary {
            primary_hover()
        } else {
            surface_hover()
        })
        .border(1.0, if primary { primary_fill() } else { outline() });
    if !icon.is_empty() {
        button = button.child(glyph(icon, 17.0, foreground));
    }
    button
}

#[cfg(not(target_os = "android"))]
pub fn qr_tabs(
    generating: bool,
    scan: fn(&mut State, &mut Tx),
    generate: fn(&mut State, &mut Tx),
) -> El {
    row().key("qr-tabs").w_full().gap(8.0).flex_wrap()
        .child(button("scan-qr", "Scan QR", "scan", !generating, scan))
        .child(button("generate-qr", "Generate QR", "qr", generating, generate).a11y_selected(generating))
}

#[cfg(not(target_os = "android"))]
pub fn open_generate_qr(state: &mut State, tx: &mut Tx) {
    state.generate_menu = true;
    tx.focus("party-qr", false);
}

#[cfg(not(target_os = "android"))]
fn generate_qr_menu(state: &State, view: El) -> El {
    if !state.generate_menu {
        return view;
    }
    let choose = |page| move |state: &mut State, tx: &mut Tx| {
        state.generate_menu = false;
        state.page = page;
        tx.scroll_to_instant("content-scroll", 0.0, 0.0);
    };
    let menu = panel().key("generate-qr-menu").role("menu")
        .anchored_fit("generate-qr", rune::Side::Bottom, rune::Align::Start, 6.0)
        .modal(true, |state: &mut State| state.generate_menu = false)
        .w(240.0).padding(10.0).gap(6.0).fill(surface()).border(1.0, outline())
        .child(bounded_menu_button("party-qr", "Party invite", "wifi", choose(Page::PartyQr)));
    #[cfg(windows)]
    let menu = menu.child(bounded_menu_button("remote-qr-choice", "Remote Control", "windows-app", choose(Page::RemoteQr)));
    view.child(menu.child(bounded_menu_button("offline", "Offline file", "qr", choose(Page::Offline))))
}

fn action_row(key: impl Into<String>, action: impl Fn(&mut State, &mut Tx) + 'static) -> El {
    row()
        .key(key.into())
        .h(if cfg!(target_os = "android") {
            46.0
        } else {
            42.0
        })
        .center_y()
        .justify_center()
        .press_scale(0.96)
        .press_scale_snap_reduced_motion(true)
        .motion(Spring::new(0.15, 0.0))
        .on_press(action)
}

pub fn entry_tile_with_action(entry: &Entry, action: Option<El>) -> El {
    let icon = if entry.directory {
        "folder"
    } else if entry.video {
        "video"
    } else if entry.previewable() {
        "photo"
    } else {
        file_type_icon(&entry.name)
    };
    let fill = if entry.directory {
        gold()
    } else if entry.video {
        rose()
    } else if entry.previewable() {
        jade()
    } else {
        apricot()
    };
    let cover = row()
        .w_full()
        .h(58.0)
        .justify_center()
        .center_y()
        .radius(16.0)
        .fill(fill)
        .child(glyph(icon, 28.0, ink()));
    entry_tile_with_cover(entry, cover, action)
}

fn file_type_icon(name: &str) -> &'static str {
    let Some((_, extension)) = name.rsplit_once('.') else {
        return "file";
    };
    match extension.to_ascii_lowercase().as_str() {
        "apk" | "apks" | "xapk" | "aab" => "android-app",
        "exe" | "msi" | "msix" | "appx" | "msixbundle" | "appxbundle" => "windows-app",
        "app" | "ipa" | "dmg" | "pkg" | "deb" | "rpm" | "appimage" => "app-package",
        "zip" | "rar" | "7z" | "tar" | "gz" | "xz" | "bz2" | "zst" => "archive",
        "mp3" | "wav" | "flac" | "aac" | "m4a" | "ogg" | "opus" | "wma" | "aiff" => "audio",
        "pdf" | "txt" | "rtf" | "doc" | "docx" | "odt" | "md" | "epub" => "document",
        "csv" | "tsv" | "xls" | "xlsx" | "ods" => "sheet",
        "ppt" | "pptx" | "odp" | "key" => "slides",
        "rs" | "kt" | "java" | "py" | "js" | "ts" | "json" | "toml" | "xml" | "yml" | "yaml"
        | "html" | "css" | "sh" | "ps1" | "bat" | "cmd" => "code",
        "svg" | "heic" | "heif" | "tif" | "tiff" | "ico" | "raw" | "dng" => "photo",
        _ => "file",
    }
}

fn entry_tile_with_cover(entry: &Entry, cover: El, action: Option<El>) -> El {
    let details = if entry.directory {
        "Folder".into()
    } else {
        bytes(entry.bytes)
    };
    let mut footer = row().w_full().h(44.0).center_y().gap(4.0).child(
        col()
            .w(0.0)
            .min_w(0.0)
            .grow(1.0)
            .gap(2.0)
            .child(label(&entry.name, 15.0, ink()).truncate())
            .child(label(details, 11.0, muted())),
    );
    if let Some(action) = action {
        footer = footer.child(action);
    }
    panel()
        .padding(8.0)
        .w_full()
        .gap(5.0)
        .child(cover)
        .child(footer)
}

pub fn media_tile(entry: &Entry, cover: El, action: El) -> El {
    entry_tile_with_cover(entry, cover, Some(action))
}

pub fn media_cover(pixels: Option<&rune::Pixels>, video: bool) -> El {
    let mut cover = row()
        .w_full()
        .h(72.0)
        .radius(16.0)
        .fill(if video { rose() } else { jade() })
        .justify_center()
        .center_y();
    if let Some(pixels) = pixels {
        cover = cover.pixels_fit(pixels, rune::SurfaceFit::Fill);
    }
    if video {
        cover.child(
            row()
                .size(38.0, 38.0)
                .radius(19.0)
                .fill(VIDEO_OVERLAY)
                .justify_center()
                .center_y()
                .child(glyph("play", 20.0, WHITE)),
        )
    } else if pixels.is_none() {
        cover.child(glyph("photo", 26.0, accent()))
    } else {
        cover
    }
}

pub fn folder_cover(pixels: Option<&rune::Pixels>) -> El {
    let cover = row().w_full().h(72.0).radius(16.0).fill(gold()).center();
    if let Some(pixels) = pixels {
        cover.pixels_fit(pixels, rune::SurfaceFit::Fill).child(
            row()
                .size(30.0, 27.0)
                .radius(8.0)
                .fill(gold())
                .center()
                .child(glyph("folder", 17.0, ink())),
        )
    } else {
        cover.child(glyph("folder", 28.0, ink()))
    }
}

#[cfg(not(target_os = "android"))]
pub fn folder_tile(entry: &Entry, cover: El, action: impl Fn(&mut State, &mut Tx) + 'static) -> El {
    entry_tile_with_cover(entry, cover, None)
        .key(format!("open-{}", entry.path))
        .label(format!("Open folder {}", entry.name))
        .hover_fill(accent_surface())
        .press_scale(0.98)
        .press_scale_snap_reduced_motion(true)
        .on_press(action)
}

pub fn gallery_entries(entries: &[Entry]) -> Vec<&Entry> {
    let mut ordered: Vec<_> = entries.iter().collect();
    ordered.sort_by_cached_key(|entry| (letter_group(&entry.name), entry.name.to_lowercase()));
    ordered
}

fn letter_group(name: &str) -> usize {
    let first = name
        .trim_start()
        .chars()
        .next()
        .unwrap_or('#')
        .to_ascii_uppercase();
    if first.is_ascii_uppercase() {
        (first as u8 - b'A') as usize
    } else {
        26
    }
}

pub fn file_grid(tiles: impl IntoIterator<Item = El>, columns: usize) -> El {
    let mut tiles = tiles.into_iter().enumerate().peekable();
    let mut grid = col().w_full().gap(10.0);
    while tiles.peek().is_some() {
        let mut line = row().w_full().gap(10.0);
        for _ in 0..columns {
            let tile = tiles.next().map_or_else(el, |(i, tile)| {
                col().key(format!("gallery-item-{i}")).child(tile)
            });
            line = line.child(tile.w(0.0).min_w(0.0).grow(1.0));
        }
        grid = grid.child(line);
    }
    grid
}

pub fn expire_gallery_letter(state: &mut State) -> bool {
    if state.gallery_letter_until.is_some_and(|until| std::time::Instant::now() >= until) {
        state.gallery_letter_until = None;
        return state.gallery_letter.take().is_some();
    }
    false
}

fn alphabet_index(entries: &[Entry], selected: Option<usize>, compact: bool) -> El {
    let mut targets = [None; 27];
    for (index, entry) in gallery_entries(entries).into_iter().enumerate() {
        let letter = letter_group(&entry.name);
        targets[letter].get_or_insert(index);
    }
    let letters: Vec<_> = targets
        .into_iter()
        .enumerate()
        .filter_map(|(letter, item)| item.map(|index| (letter, index)))
        .collect();
    let compact = compact && letters.len() > 14;
    let first_column = if compact {
        letters.len().div_ceil(2)
    } else {
        letters.len()
    };
    let selection = letters.clone();
    let mut rail = col()
        .key("gallery-index")
        .label("Jump to a letter")
        .w(if compact { 50.0 } else { 38.0 })
        .h_full()
        .max_h((first_column as f32 * 23.0).min(520.0))
        .min_h(0.0)
        .radius(15.0)
        .fill(surface())
        .touch_drags_at_once()
        .on_drag(move |state: &mut State, drag, tx| {
            if drag.phase == rune::Phase::Up {
                state.gallery_letter_until = Some(std::time::Instant::now() + std::time::Duration::from_millis(500));
                return;
            }
            if drag.h <= 0.0 {
                return;
            }
            let column = if compact && drag.x >= drag.w / 2.0 {
                &selection[first_column..]
            } else {
                &selection[..first_column]
            };
            let slot = (drag.y / drag.h * column.len() as f32) as usize;
            let Some(&(letter, index)) = column.get(slot.min(column.len().saturating_sub(1)))
            else {
                return;
            };
            let held = state.gallery_letter_until.take().is_none();
            if held && state.gallery_letter == Some(letter) {
                return;
            }
            state.gallery_letter = Some(letter);
            #[cfg(target_os = "android")]
            crate::mobile::gallery_tick();
            tx.animated();
            tx.scroll_center_in("content-scroll", format!("gallery-item-{index}"));
        });
    let cell = |i: usize| {
        let active = selected == Some(i);
        let name = if i == 26 {
            '#'
        } else {
            (b'A' + i as u8) as char
        };
        let mut cell = row().w_full().h(0.0).grow(1.0).min_h(0.0).center();
        if active {
            cell = cell.fill(accent_surface()).radius(8.0);
        }
        cell.child(label(
            name.to_string(),
            if active { 17.0 } else { 11.0 },
            accent(),
        ))
    };
    if compact {
        let mut columns = row().w_full().h_full();
        for column in [&letters[..first_column], &letters[first_column..]] {
            let mut column_view = col().w(0.0).grow(1.0).h_full().min_h(0.0);
            for &(letter, _) in column {
                column_view = column_view.child(cell(letter));
            }
            columns = columns.child(column_view);
        }
        rail = rail.child(columns);
    } else {
        for (letter, _) in letters {
            rail = rail.child(cell(letter));
        }
    }
    if let Some(letter) = selected {
        let name = if letter == 26 { '#' } else { (b'A' + letter as u8) as char };
        rail = rail.child(
            row().key("gallery-selected-letter").absolute(-68.0, 0.0).size(60.0, 60.0)
                .radius(17.0).center().fill(primary_fill())
                .child(label(name.to_string(), 37.0, WHITE)),
        );
    }
    rail
}

#[derive(Clone, Copy)]
pub struct Workspace {
    pub width: f32,
    pub scale: f32,
}

impl Workspace {
    pub fn compact(self) -> bool {
        self.width < 630.0
    }

    pub fn columns(self) -> usize {
        if self.width >= 810.0 {
            4
        } else if self.width >= 540.0 {
            3
        } else {
            2
        }
    }
}

pub fn transfer_progress(item: &Transfer) -> El {
    let fraction = item
        .total
        .filter(|&total| total > 0)
        .map(|total| (item.received as f64 / total as f64).clamp(0.0, 1.0) as f32);
    let remaining = item.total.map_or_else(
        || "Size unavailable".into(),
        |total| format!("{} left", data_amount(total.saturating_sub(item.received))),
    );
    let mut track = row().w_full().h(6.0).radius(3.0).fill(accent_surface());
    if let Some(value) = fraction.filter(|&value| value > 0.0) {
        track = track.child(el().w(0.0).grow(value).h_full().radius(3.0).fill(accent()));
        if value < 1.0 {
            track = track.child(el().w(0.0).grow(1.0 - value));
        }
    }
    col()
        .w_full()
        .gap(4.0)
        .child(label(&item.name, 13.0, ink()).truncate())
        .child(track)
        .child(
            label(
                format!("{} received · {remaining}", data_amount(item.received)),
                11.0,
                muted(),
            )
            .wrap(),
        )
        .child(label(data_rate(item.speed), 11.0, accent()))
}

pub fn recent_row(
    key: impl Into<String>,
    name: &str,
    bytes: u64,
    action: impl Fn(&mut State, &mut Tx) + 'static,
) -> El {
    action_row(key, action)
        .label(format!("Open {name}"))
        .w_full()
        .h(44.0)
        .gap(8.0)
        .radius(13.0)
        .px(8.0)
        .fill(surface())
        .hover(surface_hover())
        .child(
            row()
                .size(28.0, 28.0)
                .radius(10.0)
                .fill(jade())
                .center()
                .child(glyph("download", 15.0, ink())),
        )
        .child(
            col()
                .w(0.0)
                .min_w(0.0)
                .grow(1.0)
                .child(label(name, 12.0, ink()).truncate())
                .child(label(data_amount(bytes), 10.0, muted())),
        )
        .child(glyph("open", 15.0, accent()))
}

pub fn preferences(state: &State) -> El {
    let mode = state.dark_mode;
    col()
        .w_full()
        .gap(12.0)
        .child(label("Preferences", 27.0, ink()))
        .child(
            panel()
                .max_w(450.0)
                .gap(8.0)
                .child(label("Appearance", 17.0, ink()))
                .child(
                    row()
                        .w_full()
                        .gap(8.0)
                        .child(
                            button("theme-light", "Light", "sun", !mode, |state, tx| {
                                platform::change_appearance(state, false);
                                tx.instant();
                            })
                            .a11y_selected(!mode),
                        )
                        .child(
                            button("theme-dark", "Dark", "moon", mode, |state, tx| {
                                platform::change_appearance(state, true);
                                tx.instant();
                            })
                            .a11y_selected(mode),
                        ),
                ),
        )
}

pub fn bytes(value: u64) -> String {
    if value < 1024 {
        format!("{value} B")
    } else if value < 1024 * 1024 {
        format!("{:.1} KiB", value as f64 / 1024.0)
    } else if value < 1024 * 1024 * 1024 {
        format!("{:.1} MiB", value as f64 / (1024.0 * 1024.0))
    } else {
        format!("{:.1} GiB", value as f64 / (1024.0 * 1024.0 * 1024.0))
    }
}

pub fn data_amount(bytes: u64) -> String {
    format!("{} B", grouped(bytes))
}

pub fn data_rate(bytes_per_second: u64) -> String {
    format!("{} B/s", grouped(bytes_per_second))
}

fn grouped(value: u64) -> String {
    let digits = value.to_string();
    let mut formatted = String::new();
    for (index, digit) in digits.bytes().enumerate() {
        if index != 0 && (digits.len() - index).is_multiple_of(3) {
            formatted.push(',');
        }
        formatted.push(char::from(digit));
    }
    formatted
}

pub fn view(state: &State, cx: &mut Cx<State>) -> El {
    set_dark_mode(state.dark_mode);
    let mobile = cfg!(target_os = "android");
    let [top, right, bottom, left] = cx.safe_area();
    #[cfg(windows)]
    if let Some(scanner) = platform::scanner_view(state, [top, right, bottom, left]) {
        return scanner;
    }
    #[cfg(windows)]
    if let Some(workspace) = platform::workspace_view(state, [top, right, bottom, left]) {
        return workspace;
    }
    let (width, height) = cx.window_size();
    let width = width - left - right;
    let with_rail = !mobile && width >= 820.0;
    let activity_rail = with_rail && width >= 1020.0 && state.page != Page::Offline;
    let gallery = platform::gallery_files(state);
    let workspace = Workspace {
        width: width
            - if with_rail { 180.0 } else { 24.0 }
            - if activity_rail { 244.0 } else { 0.0 }
            - if gallery.is_empty() {
                0.0
            } else if height - top - bottom < 460.0 {
                56.0
            } else {
                44.0
            },
        scale: cx.env().scale,
    };
    cx.focus_ring(2.0, 3.0, accent());
    let (status, active) = platform::status(state);
    let party = platform::party_name(state);
    let mut topbar = row()
        .key("molo-topbar")
        .w_full()
        .h(54.0)
        .px(15.0)
        .gap(8.0)
        .center_y()
        .fill(surface())
        .child(
            row()
                .size(32.0, 32.0)
                .radius(11.0)
                .fill(accent())
                .center()
                .child(glyph("share", 19.0, on_accent())),
        )
        .child(label("Molo Share", 16.0, ink()))
        .child(
            row()
                .w(0.0)
                .grow(1.0)
                .min_w(0.0)
                .center_y()
                .justify_end()
                .child(row().min_w(0.0).max_w(width.min(440.0) * 0.4)
                    .center_y().gap(5.0).px(8.0).h(25.0).radius(12.0)
                    .fill(if active { jade() } else { paper() })
                    .child(el().size(6.0, 6.0).radius(3.0).fill(if active { accent() } else { muted() }))
                    .child(label(party.as_deref().unwrap_or(status), 11.0, ink()).truncate())),
        );
    #[cfg(not(target_os = "android"))]
    if party.is_some() {
        topbar = topbar.child(button(
            "disconnect-party", "Disconnect", "", false, platform::disconnect_party,
        ).h(34.0).px(9.0));
    }

    #[cfg(target_os = "android")]
    {
        topbar = topbar.child(icon_button("phone-inbox", "Inbox", "inbox", platform::open_inbox))
            .child(icon_button("phone-settings", "Settings", "settings", |state, tx| {
                platform::open_page(state, tx, Page::Preferences);
            }));
    }

    #[cfg(target_os = "android")]
    let tabs = [
        (Page::Connect, "connect", "Connect", "scan"),
        (Page::Host, "host", "Host", "wifi"),
    ];
    #[cfg(not(target_os = "android"))]
    let tabs = [
        (Page::Connect, "connect", "Connect", "scan"),
        (Page::Files, "files", "Files", "folder"),
        (Page::Preferences, "preferences", "Settings", "settings"),
    ];
    let mut nav = if with_rail {
        col()
            .w(150.0)
            .padding(10.0)
            .gap(5.0)
            .radius(19.0)
            .fill(rail())
    } else {
        row()
            .w_full()
            .gap(4.0)
            .padding(5.0)
            .radius(20.0)
            .fill(rail())
    };
    for (page, key, title, shape) in tabs {
        #[cfg(target_os = "android")]
        let selected = state.page == page
            || (page == Page::Connect && state.page == Page::Files)
            || (page == Page::Host && state.page == Page::Offline);
        #[cfg(not(target_os = "android"))]
        let selected = state.page == page || page == Page::Connect
            && (state.page == Page::Transfers || state.page.is_qr_detail());
        let select = move |state: &mut State, tx: &mut Tx| {
            #[cfg(target_os = "android")]
            platform::open_page(state, tx, page);
            #[cfg(not(target_os = "android"))]
            if state.page != page {
                state.page = page;
                state.notice = None;
                tx.instant();
                tx.scroll_to_instant("content-scroll", 0.0, 0.0);
            }
        };
        let tab = if mobile {
            col()
                .key(key)
                .label(title)
                .w(0.0)
                .grow(1.0)
                .min_h(44.0)
                .gap(1.0)
                .center()
                .child(
                    row()
                        .size(46.0, 25.0)
                        .radius(12.0)
                        .center()
                        .fill(if selected { accent() } else { rail() })
                        .child(glyph(
                            shape,
                            17.0,
                            if selected { on_accent() } else { muted() },
                        )),
                )
                .child(label(
                    title,
                    10.0,
                    if selected { accent() } else { muted() },
                ))
                .press_scale(0.97)
                .press_scale_snap_reduced_motion(true)
                .on_press(select)
        } else {
            let item = action_row(key, select)
                .label(title)
                .radius(12.0)
                .gap(8.0)
                .px(10.0)
                .fill(if selected { accent_surface() } else { rail() })
                .hover(if selected {
                    accent_hover()
                } else {
                    surface_hover()
                })
                .child(glyph(
                    shape,
                    16.0,
                    if selected { accent() } else { muted() },
                ))
                .child(label(title, 12.0, if selected { accent() } else { ink() }));
            if with_rail {
                item.w_full().justify_start()
            } else {
                item.w(0.0).grow(1.0).px(3.0)
            }
        };
        nav = nav.child(tab.a11y_selected(selected));
    }

    // The library scrolls independently of navigation and transfer activity.
    let scroll = col()
        .key("content-scroll")
        .w(0.0)
        .min_h(0.0)
        .grow(1.0)
        .scroll(rune::ScrollSpec::default())
        .child(platform::content(state, workspace)
            .key(format!("page-{}", state.page as u8))
            .transition(rune::Transition::none()));
    let mut content = row().key("page-scroll-frame")
        .w_full().min_h(0.0).grow(1.0).gap(6.0).child(scroll);
    if !gallery.is_empty() {
        content = content.child(alphabet_index(
                gallery,
                state.gallery_letter,
                height - top - bottom < 460.0,
            ).key("file-letter-index"));
    }

    let nav = nav.key("primary-navigation");
    let mut layout = col().key("main-layout").w_full().grow(1.0).min_h(0.0).gap(8.0).padding(10.0);
    if with_rail {
        let mut center = col().key("main-center").w(0.0).grow(1.0).h_full().gap(8.0).child(content);
        if !activity_rail {
            center = center.child(platform::activity(state, true).key("main-activity"));
        }
        let mut main = row()
            .key("main-columns")
            .w_full()
            .grow(1.0)
            .min_h(0.0)
            .gap(12.0)
            .child(nav)
            .child(center);
        if activity_rail {
            main = main.child(platform::activity(state, false).key("main-activity").w(228.0).self_start());
        }
        layout = layout.child(main);
    } else {
        if mobile {
            layout = layout.child(content);
            #[cfg(target_os = "android")]
            if platform::has_activity(state) {
                layout = layout.child(platform::activity(state, true).key("main-activity"));
            }
            layout = layout.child(nav);
        } else {
            layout = layout
                .child(nav)
                .child(content)
                .child(platform::activity(state, true).key("main-activity"));
        }
    }

    let view = col()
        .w_full()
        .h_full()
        .fill(paper())
        .pt(top)
        .pb(bottom)
        .pl(left)
        .pr(right)
        .child(topbar);
    #[cfg(windows)]
    let view = if let Some(remote) = platform::remote_indicator(state) { view.child(remote.key("remote-indicator")) } else { view };
    let mut view = view.child(layout);
    if let Some(message) = platform::direct_notice_text(state) {
        view = view.child(row().key("direct-notice").role("status")
            .anchored_fit("molo-topbar", rune::Side::Bottom, rune::Align::Start, 6.0)
            .transition(rune::Transition::none())
            .w((width - 20.0).clamp(120.0, 390.0)).padding(8.0).gap(8.0).center_y().radius(12.0)
            .fill(accent_surface()).border(1.0, outline())
            .child(label(message, 13.0, ink()).w(0.0).grow(1.0).min_w(0.0).wrap().wrap_anywhere().max_lines(3))
            .child(button("open-direct-notice", "View file", "", true, platform::open_direct_notice))
            .child(icon_button("dismiss-direct-notice", "Dismiss direct file notification", "stop", platform::dismiss_direct_notice).size(32.0, 32.0)));
    }
    if let Some((notice, error)) = &state.notice {
        view = view.child(row().key("top-notice").role("status")
            .anchored_fit("molo-topbar", rune::Side::Bottom, rune::Align::End, 6.0)
            .transition(rune::Transition::none())
            .w((width - 20.0).clamp(120.0, 375.0)).padding(8.0).gap(5.0).center_y().radius(12.0)
            .fill(if *error { error_surface() } else { accent_surface() })
            .border(1.0, outline())
            .child(label(notice, 12.0, if *error { error_text() } else { accent() })
                .w(0.0).grow(1.0).min_w(0.0).wrap().wrap_anywhere().max_lines(3))
            .child(icon_button("dismiss-notice", "Dismiss message", "stop", |state, _| state.notice = None)
                .size(32.0, 32.0)));
    }
    #[cfg(not(target_os = "android"))]
    let view = generate_qr_menu(state, view);
    #[cfg(not(target_os = "android"))]
    let view = platform::inbox_menu(state, view);
    #[cfg(windows)]
    let view = platform::camera_menu(state, view);
    view
}

#[cfg(all(test, windows))]
#[test]
fn first_frame_keeps_child_paint_inside_panel_corners() {
    use rune::{Env, Runtime, render::cpu_boot};

    // At 125% scaling a 16-point foreground tile must not fill the panel's outer corner.
    let mut rt = Runtime::new((), |_, _| {
        col().size(80.0, 80.0).fill(Color::BLACK).child(
            panel().size(80.0, 80.0).padding(0.0)
                .child(el().size(16.0, 16.0).fill(WHITE)),
        )
    }, (80.0, 80.0), Env::new(true, 1.25));
    rt.frame(0.0);
    let scene = cpu_boot::Scene::new(
        &rt.instances, &rt.text.atlas, &rt.images, (100, 100), [0.0; 4],
    );
    let mut rgba = vec![0; 100 * 100 * 4];
    cpu_boot::paint(&scene, &mut cpu_boot::Target::new(&mut rgba, 100, 100), 1).unwrap();
    let red = |x: usize, y: usize| rgba[4 * (y * 100 + x)];
    assert_eq!(red(2, 2), 0);
    assert_eq!(red(15, 15), 255);
}
