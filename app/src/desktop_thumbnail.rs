use molo_share_core::server;
use rune::{Pixels, Waker};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
        mpsc,
    },
};
use windows::{
    Foundation::TimeSpan,
    Media::Editing::{MediaClip, MediaComposition, VideoFramePrecision},
    Storage::{StorageFile, Streams::DataReader},
    Win32::{
        Foundation::SIZE,
        Graphics::Gdi::{
            BI_RGB, BITMAP, BITMAPINFO, BITMAPINFOHEADER, CreateCompatibleDC, DIB_RGB_COLORS,
            DeleteDC, DeleteObject, GetDIBits, GetObjectW, HBITMAP, HDC,
        },
        System::Com::{
            COINIT_APARTMENTTHREADED, COINIT_MULTITHREADED, CoInitializeEx, CoUninitialize,
            IBindCtx,
        },
        UI::Shell::{IShellItemImageFactory, SHCreateItemFromParsingName, SIIGBF_THUMBNAILONLY},
    },
    core::{HSTRING, PCWSTR},
};

struct Apartment;

impl Drop for Apartment {
    fn drop(&mut self) {
        unsafe { CoUninitialize() };
    }
}

struct Bitmap(HBITMAP);

impl Drop for Bitmap {
    fn drop(&mut self) {
        let _ = unsafe { DeleteObject(self.0.into()) };
    }
}

struct BitmapContext(HDC);

impl Drop for BitmapContext {
    fn drop(&mut self) {
        let _ = unsafe { DeleteDC(self.0) };
    }
}

pub fn network_thumbnail(path: &Path, time_ms: Option<u64>) -> Option<(&'static str, Vec<u8>)> {
    if let Some(time_ms) = time_ms {
        return seek_frame(path, time_ms);
    }
    Some(("image/png", thumbnail(path)?.to_png().ok()?))
}

fn seek_frame(path: &Path, time_ms: u64) -> Option<(&'static str, Vec<u8>)> {
    unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }
        .ok()
        .ok()?;
    let _apartment = Apartment;
    let file =
        StorageFile::GetFileFromPathAsync(&HSTRING::from(crate::desktop::display_path(path)))
            .ok()?
            .join()
            .ok()?;
    let clip = MediaClip::CreateFromFileAsync(&file).ok()?.join().ok()?;
    let composition = MediaComposition::new().ok()?;
    composition.Clips().ok()?.Append(&clip).ok()?;
    let duration = composition.Duration().ok()?.Duration;
    let time = (time_ms.saturating_mul(10_000)).min(duration.saturating_sub(1).max(0) as u64);
    let image = composition
        .GetThumbnailAsync(
            TimeSpan {
                Duration: time as i64,
            },
            256,
            0,
            VideoFramePrecision::NearestFrame,
        )
        .ok()?
        .join()
        .ok()?;
    let size = u32::try_from(image.Size().ok()?).ok()?;
    if !(1..=2_097_152).contains(&size) {
        return None;
    }
    let reader = DataReader::CreateDataReader(&image.GetInputStreamAt(0).ok()?).ok()?;
    if reader.LoadAsync(size).ok()?.join().ok()? != size {
        return None;
    }
    let mut bytes = vec![0; size as usize];
    reader.ReadBytes(&mut bytes).ok()?;
    let content_type = match bytes.as_slice() {
        [0xff, 0xd8, 0xff, ..] => "image/jpeg",
        [0x89, b'P', b'N', b'G', ..] => "image/png",
        _ => return None,
    };
    Some((content_type, bytes))
}

fn thumbnail(path: &Path) -> Option<Pixels> {
    // Shell returns a decoded image or a representative video frame using installed codecs.
    unsafe {
        CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok().ok()?;
        let _apartment = Apartment;
        let path: Vec<u16> = crate::desktop::display_path(path)
            .encode_utf16()
            .chain([0])
            .collect();
        let item: IShellItemImageFactory =
            SHCreateItemFromParsingName(PCWSTR(path.as_ptr()), None::<&IBindCtx>).ok()?;
        let bitmap = Bitmap(
            item.GetImage(SIZE { cx: 192, cy: 192 }, SIIGBF_THUMBNAILONLY)
                .ok()?,
        );
        let mut size = BITMAP::default();
        if GetObjectW(
            bitmap.0.into(),
            size_of::<BITMAP>() as i32,
            Some((&raw mut size).cast()),
        ) == 0
        {
            return None;
        }
        let (width, height) = (size.bmWidth, size.bmHeight);
        if !(1..=512).contains(&width) || !(1..=512).contains(&height) {
            return None;
        }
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
        let context = BitmapContext(CreateCompatibleDC(None));
        if context.0.is_invalid() {
            return None;
        }
        let mut rgba = vec![0; (width * height * 4) as usize];
        if GetDIBits(
            context.0,
            bitmap.0,
            0,
            height as u32,
            Some(rgba.as_mut_ptr().cast()),
            &mut info,
            DIB_RGB_COLORS,
        ) != height
        {
            return None;
        }
        for pixel in rgba.chunks_exact_mut(4) {
            pixel.swap(0, 2);
            pixel[3] = 255;
        }
        Some(Pixels::from_rgba(width as u32, height as u32, rgba))
    }
}

type CoverRequest = (u64, PathBuf, String, bool);
type CoverResult = (u64, String, Option<Pixels>);

#[derive(Default)]
pub struct GalleryPreviews {
    generation: Arc<AtomicU64>,
    cached: HashMap<String, Option<Pixels>>,
    worker: Option<(mpsc::Sender<CoverRequest>, mpsc::Receiver<CoverResult>)>,
}

impl GalleryPreviews {
    pub fn start(&mut self, waker: Waker) {
        let (send, requests) = mpsc::channel::<CoverRequest>();
        let (results, receive) = mpsc::channel();
        let generation = self.generation.clone();
        std::thread::spawn(move || {
            for (id, root, path, directory) in requests {
                if generation.load(Ordering::Relaxed) != id {
                    continue;
                }
                let preview = |relative: &str| thumbnail(&server::resolve(&root, relative).ok()?);
                let pixels = if directory {
                    server::list(&root, &path).ok().and_then(|mut entries| {
                        entries.sort_by_key(|entry| !entry.video);
                        entries
                            .iter()
                            .filter(|entry| !entry.directory && entry.previewable())
                            .find_map(|entry| preview(&entry.path))
                    })
                } else {
                    preview(&path)
                };
                if results.send((id, path, pixels)).is_err() {
                    break;
                }
                waker();
            }
        });
        self.worker = Some((send, receive));
    }

    pub fn reset(&mut self) {
        self.generation.fetch_add(1, Ordering::Relaxed);
        self.cached.clear();
    }

    pub fn get(&self, path: &str) -> Option<&Pixels> {
        self.cached.get(path).and_then(Option::as_ref)
    }

    pub fn request(&mut self, root: PathBuf, path: &str, directory: bool) {
        if self.cached.contains_key(path) {
            return;
        }
        if let Some((sender, _)) = &self.worker {
            let id = self.generation.load(Ordering::Relaxed);
            if sender.send((id, root, path.to_owned(), directory)).is_ok() {
                self.cached.insert(path.to_owned(), None);
            }
        }
    }

    pub fn poll(&mut self) -> bool {
        let mut changed = false;
        if let Some((_, receiver)) = &self.worker {
            for (id, path, pixels) in receiver.try_iter() {
                if id == self.generation.load(Ordering::Relaxed) {
                    self.cached.insert(path, pixels);
                    changed = true;
                }
            }
        }
        changed
    }
}
