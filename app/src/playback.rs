use crate::{platform::State, ui::*};
use anyhow::{Context, Result};
use molo_share_core::optical::{Broadcast, FRAME_SIZES};
use qrcode::{Color as Module, EcLevel, QrCode};
use rune::{El, Pixels, Tx, col, el, row};
use std::sync::{Arc, mpsc};

const FPS: [u32; 10] = [1, 2, 4, 6, 8, 12, 16, 24, 30, 60];
pub const DEFAULT_FRAME_BYTES: u64 = 480;

pub struct Playback {
    pub transfer: Arc<Broadcast>,
    pixels: Pixels,
    frames: mpsc::Receiver<Result<(u64, Pixels)>>,
    cursor: u64,
    next_frame: f64,
    fps: u32,
    paused: bool,
    setup: bool,
}

impl Playback {
    pub fn new(transfer: Arc<Broadcast>, fps: u32) -> Result<Self> {
        let pixels = qr_pixels(&transfer.setup_code()?)?;
        let (send, frames) = mpsc::sync_channel(4);
        let source = transfer.clone();
        std::thread::Builder::new()
            .name("molo-qr-frames".into())
            .spawn(move || {
                let count = source.frames_per_loop();
                let mut cursor = 0;
                loop {
                    let result = pixels_for_frame(&source, cursor).map(|pixels| (cursor, pixels));
                    let failed = result.is_err();
                    if send.send(result).is_err() || failed {
                        break;
                    }
                    cursor = (cursor + 1) % count;
                }
            })?;
        Ok(Self {
            transfer,
            pixels,
            frames,
            cursor: 0,
            next_frame: 0.0,
            fps,
            paused: false,
            setup: true,
        })
    }

    pub fn tick(&mut self, now: f64, tx: &mut Tx) -> Result<bool> {
        if self.setup && !self.transfer.started() {
            if self.transfer.manifest.repair.is_some() {
                tx.wake_at_key(rune::WakeKey::new(1), now + 0.15);
            }
            return Ok(false);
        }
        if self.paused {
            return Ok(false);
        }
        let interval = 1.0 / f64::from(self.fps);
        let mut changed = false;
        if self.next_frame == 0.0 && !self.setup {
            self.next_frame = now + interval;
        } else if now + 1e-6 >= self.next_frame {
            match self.frames.try_recv() {
                Ok(frame) => {
                    (self.cursor, self.pixels) = frame?;
                    self.setup = false;
                    self.next_frame = (self.next_frame + interval).max(now);
                    if self.next_frame == now {
                        self.next_frame += interval;
                    }
                    changed = true;
                    tx.instant();
                }
                Err(mpsc::TryRecvError::Empty) => self.next_frame = now + interval,
                Err(error) => return Err(error).context("QR playback stopped unexpectedly"),
            }
        }
        tx.wake_at_key(rune::WakeKey::new(1), self.next_frame);
        Ok(changed)
    }

    pub fn toggle_pause(&mut self) {
        if self.setup {
            self.transfer.start();
            return;
        }
        self.paused = !self.paused;
        self.next_frame = 0.0;
    }

    pub fn set_speed(&mut self, fps: u32) {
        self.fps = fps;
        if !self.setup {
            self.next_frame = 0.0;
        }
    }
}

fn pixels_for_frame(transfer: &Broadcast, cursor: u64) -> Result<Pixels> {
    qr_pixels(&transfer.frame(cursor)?.encode()?)
}

pub fn qr_pixels(value: &str) -> Result<Pixels> {
    let code = QrCode::with_error_correction_level(value, EcLevel::M)?;
    let width = code.width() + 8;
    let mut rgba = vec![255; width * width * 4];
    for (index, module) in code.into_colors().into_iter().enumerate() {
        if module == Module::Dark {
            let y = index / (width - 8);
            let x = index % (width - 8);
            let at = ((y + 4) * width + x + 4) * 4;
            rgba[at..at + 3].fill(0);
        }
    }
    Ok(Pixels::from_rgba(width as u32, width as u32, rgba))
}

pub fn qr_view(key: &str, pixels: &Pixels, size: f32, description: &str) -> El {
    el().key(key)
        .size(size, size)
        .fill(WHITE)
        .pixels(pixels)
        .image_filter(rune::ImageFilter::Nearest)
        .label(description)
}

pub fn frame_size_controls(selected: u64, set_size: fn(&mut State, u64)) -> El {
    let mut choices = row().w_full().gap(8.0).flex_wrap();
    for size in FRAME_SIZES {
        choices = choices.child(button(
            format!("frame-bytes-{size}"),
            format!("{size} B"),
            "",
            size == selected,
            move |state, _| set_size(state, size),
        ));
    }
    col()
        .gap(8.0)
        .w_full()
        .child(label("Bytes per QR data frame", 14.0, ink()))
        .child(choices)
        .child(body(
            "Use 240 B for older app versions or if the camera misses denser codes.",
        ))
}

pub fn interface(
    playback: &Playback,
    compact: bool,
    scale: f32,
    choose: fn(&mut State, &mut Tx),
    toggle: fn(&mut State, &mut Tx),
    stop: fn(&mut State, &mut Tx),
    set_speed: fn(&mut State, u32),
) -> El {
    let transfer = &playback.transfer;
    let info = if playback.setup {
        "Scan to start the transfer".into()
    } else {
        format!(
            "Frame {} of {} · {} fps",
            playback.cursor + 1,
            transfer.frames_per_loop(),
            playback.fps
        )
    };
    let index = FPS.iter().position(|&fps| fps == playback.fps).unwrap_or(0);
    let mut speeds =
        row()
            .w_full()
            .gap(6.0)
            .center_y()
            .flex_wrap()
            .child(label("Speed", 13.0, muted()));
    if index > 0 {
        speeds = speeds.child(icon_button(
            "slower",
            "Slower QR playback",
            "previous",
            move |state, _| set_speed(state, FPS[index - 1]),
        ));
    }
    speeds = speeds.child(label(format!("{} fps", playback.fps), 14.0, ink()));
    if index + 1 < FPS.len() {
        speeds = speeds.child(icon_button(
            "faster",
            "Faster QR playback",
            "next",
            move |state, _| set_speed(state, FPS[index + 1]),
        ));
    }
    if playback.fps != 60 {
        speeds = speeds.child(button("speed-60", "60 fps", "", false, move |state, _| {
            set_speed(state, 60)
        }));
    }

    let play = if playback.setup {
        button("start-optical", "Start playback", "play", true, toggle)
    } else {
        icon_button(
            "pause",
            if playback.paused {
                "Resume playback"
            } else {
                "Pause playback"
            },
            if playback.paused { "play" } else { "pause" },
            toggle,
        )
    };
    let controls = panel()
        .padding(10.0)
        .gap(7.0)
        .child(label(&transfer.manifest.name, 16.0, ink()).truncate())
        .child(label(data_amount(transfer.manifest.bytes), 12.0, muted()))
        .child(
            row()
                .w_full()
                .gap(6.0)
                .flex_wrap()
                .child(play)
                .child(icon_button(
                    "choose-optical",
                    "Choose another file",
                    "folder",
                    choose,
                ))
                .child(icon_button("end-optical", "End transfer", "stop", stop)),
        )
        .child(speeds);
    let size = if compact { 190.0 } else { 284.0 };
    let modules = playback.pixels.size().0 as f32;
    let pixels_per_module = (size * scale / modules).floor();
    // Keep dense QR modules uniform so a scanner can sample the entire code from its corners.
    let code_size = if pixels_per_module >= 2.0 {
        modules * pixels_per_module / scale
    } else {
        size
    };
    let code = row()
        .size(size, size)
        .radius(10.0)
        .justify_center()
        .center_y()
        .fill(WHITE)
        .child(qr_view(
            "optical-code",
            &playback.pixels,
            code_size,
            if playback.setup {
                "Start QR code"
            } else {
                "Transfer QR code"
            },
        ));
    let mut picture = panel()
        .padding(10.0)
        .gap(6.0)
        .fill(accent_surface())
        .child(row().w_full().justify_center().child(code))
        .child(label(info, 14.0, ink()).wrap());
    if playback.setup {
        picture = picture.child(body(if transfer.manifest.repair.is_some() {
            "Scans start playback over Wi-Fi. With camera only, tap Start playback after scanning."
        } else {
            "Scan with the receiving phone, then start playback here."
        }));
    }
    let picture = picture.child(
        label(
            format!(
                "{} estimated · {} per frame",
                data_rate(transfer.payload_bytes_per_second(playback.fps)),
                data_amount(transfer.manifest.chunk_bytes),
            ),
            11.0,
            muted(),
        )
        .wrap(),
    );
    if compact {
        col().w_full().gap(8.0).child(picture).child(controls)
    } else {
        row()
            .w_full()
            .gap(24.0)
            .items_start()
            .child(controls.w(0.0).grow(1.0))
            .child(picture.w(374.0))
    }
}
