//! EXIF metadata extraction and disk-backed thumbnail cache.
//!
//! Original source files are opened strictly read-only and never modified.
//! Cache keys incorporate both `content_hash` (or path hash) and `modified_at`
//! so modifying a source image automatically invalidates its thumbnail.

use crate::error::AppError;
use crate::scanner::{is_heic_extension, is_raw_extension};
use image::metadata::Orientation;
use image::{DynamicImage, ImageFormat, ImageReader};
use rusqlite::{Connection, params};
use std::cmp::Reverse;
use std::collections::{BinaryHeap, HashMap};
use std::fs::File;
use std::io::{BufReader, Cursor, Read};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::time::UNIX_EPOCH;

const THUMB_MAX_DIM: u32 = 360;
const PREVIEW_MAX_DIM: u32 = 2400;
const MAX_RAW_PREVIEW_SCAN_BYTES: u64 = 32 * 1024 * 1024;
const THUMB_CACHE_VERSION: &str = "v2";
const MAX_CONCURRENT_DECODES: usize = 4;
pub const DEFAULT_THUMB_CACHE_MAX_BYTES: u64 = 2 * 1024 * 1024 * 1024; // 2 GiB

static THUMB_TMP_COUNTER: AtomicU64 = AtomicU64::new(0);

/// Priority levels for bounded image decoding (H-3).
/// Higher numeric value = higher scheduling priority.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
#[allow(dead_code)]
pub enum DecodePriority {
    Background = 1,
    Prefetch = 2,
    Viewport = 3,
}

struct DecodeLimiterState {
    active: usize,
    next_seq: u64,
    waiters: BinaryHeap<(DecodePriority, Reverse<u64>)>,
}

/// Priority-ordered bounded concurrency limiter for CPU/memory-intensive image
/// decodes so visible viewport requests preempt background/prefetch work while
/// capping simultaneous full-frame decodes.
struct DecodeLimiter {
    max_permits: usize,
    state: Mutex<DecodeLimiterState>,
    cvar: Condvar,
}

struct DecodePermit<'a> {
    limiter: &'a DecodeLimiter,
}

impl DecodeLimiter {
    fn new(max_permits: usize) -> Self {
        Self {
            max_permits: max_permits.max(1),
            state: Mutex::new(DecodeLimiterState {
                active: 0,
                next_seq: 0,
                waiters: BinaryHeap::new(),
            }),
            cvar: Condvar::new(),
        }
    }

    fn acquire(&self, priority: DecodePriority) -> DecodePermit<'_> {
        let mut st = self
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if st.active < self.max_permits && st.waiters.is_empty() {
            st.active += 1;
            return DecodePermit { limiter: self };
        }
        let seq = st.next_seq;
        st.next_seq = st.next_seq.wrapping_add(1);
        let key = (priority, Reverse(seq));
        st.waiters.push(key);
        loop {
            if st.active < self.max_permits && st.waiters.peek().copied() == Some(key) {
                st.waiters.pop();
                st.active += 1;
                return DecodePermit { limiter: self };
            }
            st = self
                .cvar
                .wait(st)
                .unwrap_or_else(|poisoned| poisoned.into_inner());
        }
    }
}

impl Drop for DecodePermit<'_> {
    fn drop(&mut self) {
        let mut st = self
            .limiter
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        st.active = st.active.saturating_sub(1);
        // Wake all waiters so the highest-priority waiter at the heap top proceeds immediately.
        self.limiter.cvar.notify_all();
    }
}

fn global_decode_limiter() -> &'static DecodeLimiter {
    static LIMITER: OnceLock<DecodeLimiter> = OnceLock::new();
    LIMITER.get_or_init(|| {
        let cpus = std::thread::available_parallelism()
            .map(|n| n.get())
            .unwrap_or(2);
        DecodeLimiter::new(cpus.clamp(1, MAX_CONCURRENT_DECODES))
    })
}

/// Singleflight gate preventing concurrent duplicate generation of the same
/// thumbnail cache file (H-3).
struct InFlightEntry {
    done: Mutex<bool>,
    cvar: Condvar,
}

struct InFlightThumbGate {
    entries: Mutex<HashMap<String, Arc<InFlightEntry>>>,
}

enum SingleflightRole {
    Leader(InFlightLeaderGuard),
    Follower(Arc<InFlightEntry>),
}

struct InFlightLeaderGuard {
    key: String,
    entry: Arc<InFlightEntry>,
}

impl Drop for InFlightLeaderGuard {
    fn drop(&mut self) {
        if let Ok(mut map) = global_inflight_gate().entries.lock() {
            map.remove(&self.key);
        }
        let mut done = self
            .entry
            .done
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        *done = true;
        self.entry.cvar.notify_all();
    }
}

impl InFlightThumbGate {
    fn new() -> Self {
        Self {
            entries: Mutex::new(HashMap::new()),
        }
    }

    fn enter(&self, key: &str) -> SingleflightRole {
        let mut map = self
            .entries
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(existing) = map.get(key) {
            return SingleflightRole::Follower(Arc::clone(existing));
        }
        let entry = Arc::new(InFlightEntry {
            done: Mutex::new(false),
            cvar: Condvar::new(),
        });
        map.insert(key.to_string(), Arc::clone(&entry));
        SingleflightRole::Leader(InFlightLeaderGuard {
            key: key.to_string(),
            entry,
        })
    }
}

fn global_inflight_gate() -> &'static InFlightThumbGate {
    static GATE: OnceLock<InFlightThumbGate> = OnceLock::new();
    GATE.get_or_init(InFlightThumbGate::new)
}

/// Returns true if a thumbnail cache file is currently being generated by a worker.
pub fn is_thumbnail_in_flight(file_name: &str) -> bool {
    global_inflight_gate()
        .entries
        .lock()
        .map(|map| map.contains_key(file_name))
        .unwrap_or(false)
}

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct PhotoMetadata {
    pub width: Option<i64>,
    pub height: Option<i64>,
    pub camera: Option<String>,
    pub lens: Option<String>,
    pub taken_at: Option<i64>,
    pub editing_software: Option<String>,
    pub metadata_status: String,
    pub hdr_status: String,
    pub metadata_json: Option<String>,
    /// True when dimensions were authoritatively decoded from a readable image header.
    pub dimensions_authoritative: bool,
    /// True when EXIF was authoritatively inspected (either tags parsed or confirmed absent
    /// on a validly decoded standard image container). False on I/O failure or unsupported format.
    pub exif_authoritative: bool,
}

/// Sanitize a camera/lens display string and strip legacy multi-slice EXIF
/// formatting artifacts (e.g. `Model N1", "\x8d...`) produced when camera
/// firmware leaves trailing garbage bytes after the first NUL terminator.
pub fn sanitize_device_text(raw: &str) -> String {
    let primary = raw.split("\", \"").next().unwrap_or(raw);
    let trimmed = primary.trim().trim_matches('"').trim();
    let mut out = String::with_capacity(trimmed.len());
    let mut prev_space = false;
    for ch in trimmed.chars() {
        if ch == '\u{FFFD}' || ch.is_control() {
            continue;
        }
        if ch.is_whitespace() {
            if !prev_space && !out.is_empty() {
                out.push(' ');
                prev_space = true;
            }
        } else {
            out.push(ch);
            prev_space = false;
        }
    }
    out.trim().to_string()
}

/// Extract image dimensions and comprehensive metadata (EXIF/TIFF, IPTC, XMP,
/// ICC, RAW, MakerNotes, Capture Device vs Editing Software) in read-only mode.
pub fn extract_photo_metadata(path: &Path) -> PhotoMetadata {
    extract_photo_metadata_cancellable(path, None)
}

pub fn extract_photo_metadata_cancellable(
    path: &Path,
    cancelled: Option<&AtomicBool>,
) -> PhotoMetadata {
    let intel = crate::metadata::extract_rich_metadata(path, cancelled);
    let metadata_json = intel.metadata_json();
    let hdr_status = intel
        .rich
        .hdr
        .as_ref()
        .map(|h| h.status.as_str())
        .unwrap_or("unknown")
        .to_string();
    PhotoMetadata {
        width: intel.width,
        height: intel.height,
        camera: intel.camera,
        lens: intel.lens,
        taken_at: intel.taken_at,
        editing_software: intel.editing_software,
        metadata_status: intel.rich.extraction_status.as_str().to_string(),
        hdr_status,
        metadata_json,
        dimensions_authoritative: intel.dimensions_authoritative,
        exif_authoritative: intel.exif_authoritative,
    }
}

/// Compute a stable cache filename from content hash (or path fallback) and mtime.
/// Includes `THUMB_CACHE_VERSION` so orientation/encoder fixes invalidate stale cache entries.
pub fn cache_filename(
    source_path: &str,
    content_hash: Option<&str>,
    modified_at: Option<i64>,
) -> String {
    let key_base = match content_hash {
        Some(h) if !h.is_empty() => h.to_string(),
        _ => blake3::hash(source_path.as_bytes()).to_hex().to_string(),
    };
    let short_hash = &key_base[..key_base.len().min(24)];
    let mtime = modified_at.unwrap_or(0);
    format!("{}_{}_{}.jpg", THUMB_CACHE_VERSION, short_hash, mtime)
}

fn read_exif_orientation(path: &Path) -> Option<Orientation> {
    let file = File::open(path).ok()?;
    let mut reader = BufReader::new(file);
    let exif = exif::Reader::new().read_from_container(&mut reader).ok()?;
    let field = exif.get_field(exif::Tag::Orientation, exif::In::PRIMARY)?;
    let val = field.value.get_uint(0)?;
    u8::try_from(val).ok().and_then(Orientation::from_exif)
}

fn apply_source_exif_orientation(mut img: DynamicImage, source_path: &Path) -> DynamicImage {
    if let Some(orientation) = read_exif_orientation(source_path) {
        img.apply_orientation(orientation);
    }
    img
}

#[derive(Debug, Clone)]
pub struct ThumbnailResult {
    pub path: PathBuf,
    #[allow(dead_code)]
    pub from_cache: bool,
}

/// Returns true for image formats that WebView2 cannot render directly in an
/// `<img>` element and therefore need JPEG transcoding/preview extraction.
pub fn needs_transcoded_preview(path: &Path) -> bool {
    let Some(ext) = path.extension().and_then(|e| e.to_str()) else {
        return false;
    };
    let lower = ext.to_ascii_lowercase();
    is_raw_extension(&lower)
        || is_heic_extension(&lower)
        || matches!(lower.as_str(), "tif" | "tiff")
}

/// Decode an image for thumbnail or preview rendering, supporting standard
/// raster formats (`jpeg`, `png`, `webp`, `bmp`, `gif`, `tiff`), embedded JPEG
/// previews in camera RAW files, and Windows Imaging Component (WIC) for
/// HEIC/HEIF and RAW codecs installed on Windows.
pub fn decode_image_for_preview(source_path: &Path) -> Result<DynamicImage, AppError> {
    decode_image_for_preview_with_priority(source_path, DecodePriority::Viewport)
}

pub fn decode_image_for_preview_with_priority(
    source_path: &Path,
    priority: DecodePriority,
) -> Result<DynamicImage, AppError> {
    let _permit = global_decode_limiter().acquire(priority);
    if !source_path.is_file() {
        return Err(AppError::NotFound(format!(
            "Source image not found: {}",
            source_path.display()
        )));
    }

    let ext = source_path
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_default();

    // For camera RAW formats, prefer embedded JPEG preview extraction first
    // (fast and yields full-size camera preview instead of tiny TIFF IFD0 thumbs).
    if is_raw_extension(&ext) {
        if let Some(img) = extract_embedded_jpeg_preview(source_path) {
            return Ok(apply_source_exif_orientation(img, source_path));
        }
        #[cfg(windows)]
        if let Some(img) = decode_with_wic(source_path) {
            return Ok(apply_source_exif_orientation(img, source_path));
        }
        #[cfg(target_os = "macos")]
        if let Some(img) = decode_with_sips(source_path) {
            return Ok(apply_source_exif_orientation(img, source_path));
        }
        if let Ok(img) = decode_with_image_crate(source_path) {
            return Ok(apply_source_exif_orientation(img, source_path));
        }
        return Err(AppError::UnsupportedFormat(format!(
            "Cannot decode RAW preview: {}",
            source_path.display()
        )));
    }

    // For HEIC/HEIF, try native OS decoder first (WIC on Windows, sips on macOS), then image crate.
    if is_heic_extension(&ext) {
        #[cfg(windows)]
        if let Some(img) = decode_with_wic(source_path) {
            return Ok(apply_source_exif_orientation(img, source_path));
        }
        #[cfg(target_os = "macos")]
        if let Some(img) = decode_with_sips(source_path) {
            return Ok(apply_source_exif_orientation(img, source_path));
        }
        if let Ok(img) = decode_with_image_crate(source_path) {
            return Ok(apply_source_exif_orientation(img, source_path));
        }
        return Err(AppError::UnsupportedFormat(format!(
            "Cannot decode HEIC/HEIF image: {}",
            source_path.display()
        )));
    }

    // Standard raster formats (JPEG, PNG, WebP, BMP, GIF, TIFF)
    match decode_with_image_crate(source_path) {
        Ok(img) => Ok(apply_source_exif_orientation(img, source_path)),
        Err(first_err) => {
            #[cfg(windows)]
            if let Some(img) = decode_with_wic(source_path) {
                return Ok(apply_source_exif_orientation(img, source_path));
            }
            Err(first_err)
        }
    }
}

fn decode_with_image_crate(source_path: &Path) -> Result<DynamicImage, AppError> {
    ImageReader::open(source_path)
        .map_err(|e| AppError::InvalidPath(format!("Cannot open image: {}", e)))?
        .with_guessed_format()
        .map_err(|e| AppError::UnsupportedFormat(format!("Cannot detect image format: {}", e)))?
        .decode()
        .map_err(|e| AppError::UnsupportedFormat(format!("Cannot decode image: {}", e)))
}

/// Extract the largest embedded JPEG preview from a RAW container (supports
/// Fujifilm RAF headers, Canon CR2/CR3, Sony ARW/SRF/SR2, Nikon NEF/NRW,
/// Olympus ORF, Panasonic RW2, Pentax PEF, and Adobe DNG).
fn extract_embedded_jpeg_preview(source_path: &Path) -> Option<DynamicImage> {
    let file = File::open(source_path).ok()?;
    let mut buf = Vec::new();
    file.take(MAX_RAW_PREVIEW_SCAN_BYTES)
        .read_to_end(&mut buf)
        .ok()?;
    if buf.len() < 16 {
        return None;
    }

    // Fast path for Fujifilm RAF: header stores embedded JPEG offset at 84..88 and length at 88..92
    if buf.starts_with(b"FUJIFILMCCD-RAW ") && buf.len() >= 92 {
        let off = u32::from_be_bytes([buf[84], buf[85], buf[86], buf[87]]) as usize;
        let len = u32::from_be_bytes([buf[88], buf[89], buf[90], buf[91]]) as usize;
        if let Some(end) = off.checked_add(len)
            && end <= buf.len()
            && len > 16
            && let Ok(img) = image::load_from_memory_with_format(&buf[off..end], ImageFormat::Jpeg)
        {
            return Some(img);
        }
    }

    let mut best: Option<(u64, DynamicImage)> = None;
    let mut decoded_candidates = 0usize;
    let mut i = 0usize;

    while i + 4 < buf.len() && decoded_candidates < 8 {
        if buf[i] == 0xFF && buf[i + 1] == 0xD8 && buf[i + 2] == 0xFF {
            let marker = buf[i + 3];
            let plausible_marker = matches!(marker, 0xE0..=0xEF | 0xDB | 0xC0 | 0xC2 | 0xFE);
            if plausible_marker
                && let Some(end) = find_jpeg_end(&buf, i)
                && end - i >= 256
                && let Ok(img) =
                    image::load_from_memory_with_format(&buf[i..end], ImageFormat::Jpeg)
            {
                decoded_candidates += 1;
                let area = img.width() as u64 * img.height() as u64;
                if best.as_ref().map(|(a, _)| area > *a).unwrap_or(true) {
                    best = Some((area, img));
                }
                i = end;
                continue;
            }
        }
        i += 1;
    }

    best.map(|(_, img)| img)
}

/// Walk JPEG segments starting at `soi` (pointing to `0xFF 0xD8`) and return
/// the byte index immediately past the matching EOI (`0xFF 0xD9`).
fn find_jpeg_end(buf: &[u8], soi: usize) -> Option<usize> {
    let mut pos = soi + 2;
    let len = buf.len();

    while pos + 1 < len {
        if buf[pos] != 0xFF {
            return None;
        }
        while pos < len && buf[pos] == 0xFF {
            pos += 1;
        }
        if pos >= len {
            return None;
        }
        let marker = buf[pos];
        pos += 1;

        match marker {
            0xD9 => return Some(pos),
            0xD8 | 0x00 => return None,
            0x01 | 0xD0..=0xD7 => {
                // Standalone markers without length field
            }
            0xDA => {
                // Start of Scan: skip SOS header then scan entropy data for EOI
                if pos + 2 > len {
                    return None;
                }
                let seg_len = u16::from_be_bytes([buf[pos], buf[pos + 1]]) as usize;
                if seg_len < 2 || pos + seg_len > len {
                    return None;
                }
                pos += seg_len;
                while pos + 1 < len {
                    if buf[pos] == 0xFF {
                        let next = buf[pos + 1];
                        if next == 0x00 || (0xD0..=0xD7).contains(&next) {
                            pos += 2;
                            continue;
                        }
                        if next == 0xFF {
                            pos += 1;
                            continue;
                        }
                        if next == 0xD9 {
                            return Some(pos + 2);
                        }
                        // Another marker inside/after scan (e.g., progressive JPEG)
                        break;
                    }
                    pos += 1;
                }
            }
            _ => {
                if pos + 2 > len {
                    return None;
                }
                let seg_len = u16::from_be_bytes([buf[pos], buf[pos + 1]]) as usize;
                if seg_len < 2 || pos + seg_len > len {
                    return None;
                }
                pos += seg_len;
            }
        }
    }
    None
}

#[cfg(target_os = "macos")]
fn decode_with_sips(source_path: &Path) -> Option<DynamicImage> {
    let n = THUMB_TMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    let tmp_path = std::env::temp_dir().join(format!(
        "picturescan_sips_{}_{}.jpg",
        std::process::id(),
        n
    ));
    let status = std::process::Command::new("/usr/bin/sips")
        .args(["-s", "format", "jpeg", "-Z", "2400"])
        .arg(source_path)
        .arg("--out")
        .arg(&tmp_path)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .ok()?;
    let img = if status.success() {
        image::open(&tmp_path).ok()
    } else {
        None
    };
    let _ = std::fs::remove_file(&tmp_path);
    img
}

#[cfg(windows)]
mod wic_tls {
    use windows::Win32::Graphics::Imaging::{CLSID_WICImagingFactory, IWICImagingFactory};
    use windows::Win32::System::Com::{
        CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx,
        CoUninitialize,
    };

    struct ThreadWicState {
        factory: Option<IWICImagingFactory>,
        co_initialized: bool,
    }

    impl ThreadWicState {
        fn new() -> Self {
            unsafe {
                let hr = CoInitializeEx(None, COINIT_MULTITHREADED);
                let co_initialized = hr.is_ok();
                let factory =
                    CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER).ok();
                Self {
                    factory,
                    co_initialized,
                }
            }
        }
    }

    impl Drop for ThreadWicState {
        fn drop(&mut self) {
            // Release COM interface before uninitializing COM on this thread.
            self.factory = None;
            if self.co_initialized {
                unsafe {
                    CoUninitialize();
                }
            }
        }
    }

    thread_local! {
        static WIC_STATE: ThreadWicState = ThreadWicState::new();
    }

    /// Reuse a per-thread `IWICImagingFactory` instead of re-initializing COM
    /// and instantiating the factory for every image file (M-3).
    pub fn with_wic_factory<T, F>(f: F) -> Option<T>
    where
        F: FnOnce(&IWICImagingFactory) -> Option<T>,
    {
        WIC_STATE.with(|st| st.factory.as_ref().and_then(f))
    }
}

#[cfg(windows)]
fn decode_with_wic_scaled(source_path: &Path, max_dim: Option<u32>) -> Option<DynamicImage> {
    use windows::Win32::Foundation::GENERIC_READ;
    use windows::Win32::Graphics::Imaging::{
        GUID_WICPixelFormat24bppRGB, IWICBitmapSource, WICBitmapDitherTypeNone,
        WICBitmapInterpolationModeFant, WICBitmapPaletteTypeCustom, WICDecodeMetadataCacheOnDemand,
    };
    use windows::core::{HSTRING, Interface};

    wic_tls::with_wic_factory(|factory| unsafe {
        let wide_path = HSTRING::from(source_path.as_os_str());
        let decoder = factory
            .CreateDecoderFromFilename(
                &wide_path,
                None,
                GENERIC_READ,
                WICDecodeMetadataCacheOnDemand,
            )
            .ok()?;
        let frame = decoder.GetFrame(0).ok()?;
        let mut width = 0u32;
        let mut height = 0u32;
        frame.GetSize(&mut width, &mut height).ok()?;
        if width == 0 || height == 0 {
            return None;
        }

        let (target_w, target_h, source): (u32, u32, IWICBitmapSource) = match max_dim {
            Some(cap) if width > cap || height > cap => {
                let scale = (cap as f64) / (width.max(height) as f64);
                let tw = ((width as f64 * scale).round() as u32).max(1);
                let th = ((height as f64 * scale).round() as u32).max(1);
                let scaler = factory.CreateBitmapScaler().ok()?;
                scaler
                    .Initialize(&frame, tw, th, WICBitmapInterpolationModeFant)
                    .ok()?;
                (tw, th, scaler.cast().ok()?)
            }
            _ => (width, height, frame.cast().ok()?),
        };

        let converter = factory.CreateFormatConverter().ok()?;
        converter
            .Initialize(
                &source,
                &GUID_WICPixelFormat24bppRGB,
                WICBitmapDitherTypeNone,
                None,
                0.0,
                WICBitmapPaletteTypeCustom,
            )
            .ok()?;

        let stride = target_w.checked_mul(3)?;
        let buf_len = stride.checked_mul(target_h)? as usize;
        let mut pixels = vec![0u8; buf_len];
        converter
            .CopyPixels(std::ptr::null(), stride, &mut pixels)
            .ok()?;

        image::RgbImage::from_raw(target_w, target_h, pixels).map(DynamicImage::ImageRgb8)
    })
}

#[cfg(windows)]
fn decode_with_wic(source_path: &Path) -> Option<DynamicImage> {
    decode_with_wic_scaled(source_path, None)
}

#[cfg(windows)]
pub(crate) fn wic_image_dimensions(source_path: &Path) -> Option<(u32, u32)> {
    use windows::Win32::Foundation::GENERIC_READ;
    use windows::Win32::Graphics::Imaging::WICDecodeMetadataCacheOnDemand;
    use windows::core::HSTRING;

    wic_tls::with_wic_factory(|factory| unsafe {
        let wide_path = HSTRING::from(source_path.as_os_str());
        let decoder = factory
            .CreateDecoderFromFilename(
                &wide_path,
                None,
                GENERIC_READ,
                WICDecodeMetadataCacheOnDemand,
            )
            .ok()?;
        let frame = decoder.GetFrame(0).ok()?;
        let mut width = 0u32;
        let mut height = 0u32;
        frame.GetSize(&mut width, &mut height).ok()?;
        if width > 0 && height > 0 {
            Some((width, height))
        } else {
            None
        }
    })
}

/// Fast thumbnail-only decode path (M-1): for large JPEGs (`>= 512 KiB`), use
/// Windows WIC `IWICBitmapScaler` to downscale directly to `<= THUMB_MAX_DIM`
/// without allocating a full-resolution 24–60 MP RGB buffer. Falls back to the
/// standard preview decoder on non-Windows or if WIC cannot decode the file.
fn decode_image_for_thumbnail(
    source_path: &Path,
    priority: DecodePriority,
) -> Result<DynamicImage, AppError> {
    #[cfg(windows)]
    {
        const LARGE_JPEG_FAST_THRESHOLD_BYTES: u64 = 512 * 1024;
        let is_jpeg = source_path
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("jpg") || e.eq_ignore_ascii_case("jpeg"));
        if is_jpeg
            && std::fs::metadata(source_path)
                .map(|m| m.len() >= LARGE_JPEG_FAST_THRESHOLD_BYTES)
                .unwrap_or(false)
        {
            let _permit = global_decode_limiter().acquire(priority);
            if let Some(img) = decode_with_wic_scaled(source_path, Some(THUMB_MAX_DIM)) {
                return Ok(apply_source_exif_orientation(img, source_path));
            }
        }
    }

    decode_image_for_preview_with_priority(source_path, priority)
}

/// Render a high-resolution JPEG preview in memory for formats that WebView2
/// cannot natively display (RAW, HEIC/HEIF, TIFF).
pub fn render_web_preview_jpeg(source_path: &Path) -> Result<Vec<u8>, AppError> {
    let img = decode_image_for_preview(source_path)?;
    let resized = if img.width() > PREVIEW_MAX_DIM || img.height() > PREVIEW_MAX_DIM {
        img.thumbnail(PREVIEW_MAX_DIM, PREVIEW_MAX_DIM)
    } else {
        img
    };
    let rgb = resized.to_rgb8();
    let mut out = Cursor::new(Vec::new());
    rgb.write_to(&mut out, ImageFormat::Jpeg)
        .map_err(|e| AppError::Internal(format!("Failed to encode preview JPEG: {}", e)))?;
    Ok(out.into_inner())
}

/// Return the cached thumbnail path if present, otherwise decode, resize to
/// `THUMB_MAX_DIM`, and atomically write a JPEG thumbnail into `cache_dir`.
/// Concurrent requests for the same cache file coalesce via `InFlightThumbGate`
/// so duplicate decoding never occurs (H-3).
pub fn get_or_generate_thumbnail(
    cache_dir: &Path,
    source_path: &Path,
    content_hash: Option<&str>,
    modified_at: Option<i64>,
) -> Result<ThumbnailResult, AppError> {
    get_or_generate_thumbnail_with_priority(
        cache_dir,
        source_path,
        content_hash,
        modified_at,
        DecodePriority::Viewport,
    )
}

pub fn get_or_generate_thumbnail_with_priority(
    cache_dir: &Path,
    source_path: &Path,
    content_hash: Option<&str>,
    modified_at: Option<i64>,
    priority: DecodePriority,
) -> Result<ThumbnailResult, AppError> {
    std::fs::create_dir_all(cache_dir)
        .map_err(|e| AppError::Internal(format!("Cannot create thumbnail cache dir: {}", e)))?;

    let file_name = cache_filename(&source_path.to_string_lossy(), content_hash, modified_at);
    let target = cache_dir.join(&file_name);

    if target.is_file() {
        return Ok(ThumbnailResult {
            path: target,
            from_cache: true,
        });
    }

    let flight_key = format!("{}::{}", cache_dir.to_string_lossy(), file_name);
    let _leader_guard = loop {
        match global_inflight_gate().enter(&flight_key) {
            SingleflightRole::Leader(guard) => {
                // Re-check disk after becoming leader in case another thread just finished
                if target.is_file() {
                    return Ok(ThumbnailResult {
                        path: target,
                        from_cache: true,
                    });
                }
                break guard;
            }
            SingleflightRole::Follower(entry) => {
                let mut done = entry
                    .done
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                while !*done {
                    done = entry
                        .cvar
                        .wait(done)
                        .unwrap_or_else(|poisoned| poisoned.into_inner());
                }
                if target.is_file() {
                    return Ok(ThumbnailResult {
                        path: target,
                        from_cache: true,
                    });
                }
                // Leader failed; retry as leader so caller gets accurate error or succeeds
            }
        }
    };

    let img = decode_image_for_thumbnail(source_path, priority)?;
    let thumb = if img.width() > THUMB_MAX_DIM || img.height() > THUMB_MAX_DIM {
        img.thumbnail(THUMB_MAX_DIM, THUMB_MAX_DIM).to_rgb8()
    } else {
        img.to_rgb8()
    };

    let tmp_seq = THUMB_TMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    let tmp_path = cache_dir.join(format!(
        "{}.{}.{}.tmp",
        file_name,
        std::process::id(),
        tmp_seq
    ));
    thumb
        .save_with_format(&tmp_path, ImageFormat::Jpeg)
        .map_err(|e| AppError::Internal(format!("Failed to write thumbnail: {}", e)))?;

    // Atomic replace (remove destination first on Windows if race occurred)
    if target.exists() {
        let _ = std::fs::remove_file(&target);
    }
    std::fs::rename(&tmp_path, &target)
        .map_err(|e| AppError::Internal(format!("Failed to finalize thumbnail: {}", e)))?;

    Ok(ThumbnailResult {
        path: target,
        from_cache: false,
    })
}

/// Evict oldest thumbnail cache files when `cache_dir` exceeds `max_bytes` (H-4).
/// Evicts down to 85% of `max_bytes` to avoid thrashing on subsequent writes.
pub fn evict_thumbnail_cache_to_budget(
    cache_dir: &Path,
    max_bytes: u64,
) -> Result<usize, AppError> {
    if !cache_dir.is_dir() || max_bytes == 0 {
        return Ok(0);
    }

    let mut entries: Vec<(PathBuf, u64, u64)> = Vec::new();
    let mut total_bytes: u64 = 0;

    if let Ok(read_dir) = std::fs::read_dir(cache_dir) {
        for entry in read_dir.flatten() {
            let p = entry.path();
            if !p.is_file() {
                continue;
            }
            if let Ok(meta) = entry.metadata() {
                let sz = meta.len();
                let mtime = meta
                    .modified()
                    .ok()
                    .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                    .map(|d| d.as_secs())
                    .unwrap_or(0);
                total_bytes = total_bytes.saturating_add(sz);
                entries.push((p, sz, mtime));
            }
        }
    }

    if total_bytes <= max_bytes {
        return Ok(0);
    }

    // Oldest modified thumbnails first
    entries.sort_by_key(|&(_, _, mtime)| mtime);
    let target_bytes = (max_bytes.saturating_mul(85)) / 100;
    let mut removed = 0usize;

    for (path, sz, _) in entries {
        if total_bytes <= target_bytes {
            break;
        }
        if std::fs::remove_file(&path).is_ok() {
            total_bytes = total_bytes.saturating_sub(sz);
            removed += 1;
        }
    }

    Ok(removed)
}

fn parse_cache_filename(name: &str) -> Option<(&str, i64)> {
    let prefix = format!("{}_", THUMB_CACHE_VERSION);
    let rest = name.strip_prefix(&prefix)?.strip_suffix(".jpg")?;
    let (short_hash, mtime_str) = rest.rsplit_once('_')?;
    if short_hash.is_empty() {
        return None;
    }
    let mtime = mtime_str.parse::<i64>().ok()?;
    Some((short_hash, mtime))
}

fn next_prefix_bound(prefix: &str) -> Option<String> {
    let mut bytes = prefix.as_bytes().to_vec();
    while let Some(last) = bytes.pop() {
        if last < u8::MAX {
            bytes.push(last + 1);
            return String::from_utf8(bytes).ok();
        }
    }
    None
}

/// Delete thumbnail files in `cache_dir` that do not match any indexed photo
/// currently present in SQLite. Uses O(1) memory with indexed prefix lookups
/// instead of loading all photo rows into RAM.
pub fn cleanup_orphaned_thumbnails(conn: &Connection, cache_dir: &Path) -> Result<usize, AppError> {
    if !cache_dir.is_dir() {
        return Ok(0);
    }

    let mut hash_range_stmt = conn.prepare(
        "SELECT 1 FROM photos
         WHERE content_hash >= ?1 AND content_hash < ?2
           AND COALESCE(modified_at, 0) = ?3
         LIMIT 1",
    )?;
    let mut hash_exact_stmt = conn.prepare(
        "SELECT 1 FROM photos
         WHERE content_hash = ?1
           AND COALESCE(modified_at, 0) = ?2
         LIMIT 1",
    )?;
    let mut unhashed_stmt = conn.prepare(
        "SELECT path FROM photos
         WHERE (content_hash IS NULL OR content_hash = '')
           AND COALESCE(modified_at, 0) = ?1",
    )?;

    let mut removed = 0usize;
    if let Ok(entries) = std::fs::read_dir(cache_dir) {
        for entry in entries.flatten() {
            let p = entry.path();
            if !p.is_file() {
                continue;
            }
            let name = entry.file_name().to_string_lossy().into_owned();
            let is_valid = match parse_cache_filename(&name) {
                Some((short_hash, mtime)) => {
                    let matched_by_hash = if let Some(upper) = next_prefix_bound(short_hash) {
                        hash_range_stmt.exists(params![short_hash, upper, mtime])?
                    } else {
                        hash_exact_stmt.exists(params![short_hash, mtime])?
                    };

                    if matched_by_hash {
                        true
                    } else {
                        let mut found = false;
                        let rows =
                            unhashed_stmt.query_map(params![mtime], |r| r.get::<_, String>(0))?;
                        for row in rows {
                            let path_str = row?;
                            if cache_filename(&path_str, None, Some(mtime)) == name {
                                found = true;
                                break;
                            }
                        }
                        found
                    }
                }
                None => false,
            };

            if !is_valid && std::fs::remove_file(&p).is_ok() {
                removed += 1;
            }
        }
    }

    Ok(removed)
}

/// Pre-warm cached thumbnails for the most recent `limit` indexed photos using
/// `DecodePriority::Background` so visible viewport decodes always preempt it (L-2).
/// Safe to cancel at any time and idempotent/resumable across restarts.
pub fn prewarm_recent_thumbnails(
    conn: &Connection,
    cache_dir: &Path,
    limit: usize,
    cancel: &AtomicBool,
) -> Result<usize, AppError> {
    if limit == 0 || cancel.load(Ordering::Relaxed) {
        return Ok(0);
    }

    let mut stmt = conn.prepare(
        "SELECT path, content_hash, modified_at
         FROM photos
         ORDER BY COALESCE(taken_at, modified_at, indexed_at) DESC, id ASC
         LIMIT ?1",
    )?;
    let rows: Vec<(String, Option<String>, Option<i64>)> = stmt
        .query_map(params![limit as i64], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?))
        })?
        .collect::<Result<Vec<_>, _>>()?;

    let mut generated = 0usize;
    for (path_str, content_hash, modified_at) in rows {
        if cancel.load(Ordering::Relaxed) {
            break;
        }
        let p = Path::new(&path_str);
        if !p.is_file() {
            continue;
        }
        if let Ok(res) = get_or_generate_thumbnail_with_priority(
            cache_dir,
            p,
            content_hash.as_deref(),
            modified_at,
            DecodePriority::Background,
        ) && !res.from_cache
        {
            generated += 1;
        }
    }
    Ok(generated)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db;
    use crate::roots;
    use image::{Rgb, RgbImage};
    use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

    static THUMB_TEST_COUNTER: AtomicU64 = AtomicU64::new(0);

    struct TempThumbEnv {
        dir: PathBuf,
        cache: PathBuf,
    }

    impl TempThumbEnv {
        fn new(label: &str) -> Self {
            let n = THUMB_TEST_COUNTER.fetch_add(1, Ordering::Relaxed);
            let dir = std::env::temp_dir().join(format!(
                "picturescan_p3_thumb_{}_{}_{}",
                label,
                std::process::id(),
                n
            ));
            let cache = dir.join("thumbs");
            std::fs::create_dir_all(&cache).unwrap();
            Self { dir, cache }
        }

        fn create_sample_png(&self, name: &str, w: u32, h: u32) -> PathBuf {
            let path = self.dir.join(name);
            let mut img = RgbImage::new(w, h);
            for (x, y, px) in img.enumerate_pixels_mut() {
                *px = Rgb([(x % 255) as u8, (y % 255) as u8, 128]);
            }
            img.save(&path).unwrap();
            path
        }
    }

    impl Drop for TempThumbEnv {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    #[test]
    fn p3_thumb_001_002_003_generate_reuse_and_invalidate() {
        let env = TempThumbEnv::new("gen_reuse");
        let src = env.create_sample_png("photo.png", 640, 480);
        let original_bytes = std::fs::read(&src).unwrap();

        // P3-THUMB-001: Generate thumbnail
        let first = get_or_generate_thumbnail(&env.cache, &src, Some("hash_v1"), Some(1000))
            .expect("thumbnail generation should succeed");
        assert!(!first.from_cache);
        assert!(first.path.is_file());
        assert_eq!(
            std::fs::read(&src).unwrap(),
            original_bytes,
            "source must remain unmodified"
        );

        let (tw, th) = image::image_dimensions(&first.path).unwrap();
        assert!(tw <= THUMB_MAX_DIM && th <= THUMB_MAX_DIM);

        // P3-THUMB-002: Cache reuse
        let second = get_or_generate_thumbnail(&env.cache, &src, Some("hash_v1"), Some(1000))
            .expect("cache hit should succeed");
        assert!(second.from_cache);
        assert_eq!(second.path, first.path);

        // P3-THUMB-003: Cache invalidation on modified mtime/hash
        let third = get_or_generate_thumbnail(&env.cache, &src, Some("hash_v2"), Some(2000))
            .expect("new version should regenerate");
        assert!(!third.from_cache);
        assert_ne!(third.path, first.path);
    }

    #[test]
    fn p3_thumb_004_corrupted_and_unsupported_files_fail_gracefully() {
        let env = TempThumbEnv::new("corrupt");
        let corrupt = env.dir.join("broken.jpg");
        std::fs::write(&corrupt, b"not-a-valid-jpeg-header-12345").unwrap();

        let err = get_or_generate_thumbnail(&env.cache, &corrupt, Some("bad"), Some(1));
        assert!(matches!(err, Err(AppError::UnsupportedFormat(_))));
    }

    #[test]
    fn p3_thumb_006_missing_source_returns_not_found() {
        let env = TempThumbEnv::new("missing");
        let missing = env.dir.join("deleted.jpg");

        let err = get_or_generate_thumbnail(&env.cache, &missing, Some("miss"), Some(1));
        assert!(matches!(err, Err(AppError::NotFound(_))));
    }

    #[test]
    fn p3_lib_005_extract_photo_metadata_reads_dimensions() {
        let env = TempThumbEnv::new("meta");
        let src = env.create_sample_png("dims.png", 320, 200);
        let meta = extract_photo_metadata(&src);
        assert_eq!(meta.width, Some(320));
        assert_eq!(meta.height, Some(200));
    }

    #[test]
    fn p3_lib_008_cleanup_orphaned_thumbnails_after_root_removal() {
        let env = TempThumbEnv::new("cleanup");
        let root_dir = env.dir.join("root");
        std::fs::create_dir_all(&root_dir).unwrap();
        let src = env.create_sample_png("root/pic.png", 200, 200);

        let database = db::open(&env.dir.join("test.db")).unwrap();
        let conn = database.conn.lock().unwrap();
        let root = roots::add_scan_root(&conn, &root_dir.to_string_lossy(), None).unwrap();

        conn.execute(
            "INSERT INTO folders (root_id, path, name, photo_count) VALUES (?1, ?2, 'root', 1)",
            rusqlite::params![root.id, root.path],
        )
        .unwrap();
        let folder_id = conn.last_insert_rowid();
        conn.execute(
            "INSERT INTO photos (folder_id, path, file_name, extension, size_bytes, modified_at, content_hash)
             VALUES (?1, ?2, 'pic.png', 'png', 100, 1234, 'abc123')",
            rusqlite::params![folder_id, src.to_string_lossy().to_string()],
        )
        .unwrap();

        let thumb =
            get_or_generate_thumbnail(&env.cache, &src, Some("abc123"), Some(1234)).unwrap();
        assert!(thumb.path.is_file());

        // Still referenced -> 0 cleaned
        assert_eq!(cleanup_orphaned_thumbnails(&conn, &env.cache).unwrap(), 0);
        assert!(thumb.path.is_file());

        // Remove scan root -> photo cascades -> thumbnail becomes orphan -> cleaned
        roots::remove_scan_root(&conn, root.id).unwrap();
        assert_eq!(cleanup_orphaned_thumbnails(&conn, &env.cache).unwrap(), 1);
        assert!(!thumb.path.exists());
    }

    fn encode_rgb_jpeg(w: u32, h: u32) -> Vec<u8> {
        let mut img = RgbImage::new(w, h);
        for (x, y, px) in img.enumerate_pixels_mut() {
            *px = Rgb([(x % 255) as u8, (y % 255) as u8, 200]);
        }
        let mut cursor = Cursor::new(Vec::new());
        img.write_to(&mut cursor, ImageFormat::Jpeg).unwrap();
        cursor.into_inner()
    }

    #[test]
    fn func_001_decode_bmp_gif_tiff_thumbnails() {
        let env = TempThumbEnv::new("formats");
        let mut img = RgbImage::new(400, 300);
        for (x, y, px) in img.enumerate_pixels_mut() {
            *px = Rgb([(x % 255) as u8, (y % 255) as u8, 90]);
        }

        for (name, fmt) in [
            ("sample.bmp", ImageFormat::Bmp),
            ("sample.gif", ImageFormat::Gif),
            ("sample.tiff", ImageFormat::Tiff),
        ] {
            let p = env.dir.join(name);
            img.save_with_format(&p, fmt).unwrap();

            let meta = extract_photo_metadata(&p);
            assert_eq!(meta.width, Some(400), "width for {}", name);
            assert_eq!(meta.height, Some(300), "height for {}", name);

            let res = get_or_generate_thumbnail(&env.cache, &p, Some(name), Some(42))
                .unwrap_or_else(|e| panic!("thumbnail failed for {}: {:?}", name, e));
            assert!(res.path.is_file());
            let (tw, th) = image::image_dimensions(&res.path).unwrap();
            assert!(tw <= THUMB_MAX_DIM && th <= THUMB_MAX_DIM);
        }
    }

    #[test]
    fn func_001_extract_embedded_jpeg_from_raw_and_raf() {
        let env = TempThumbEnv::new("raw_preview");
        let small_thumb = encode_rgb_jpeg(64, 48);
        let large_preview = encode_rgb_jpeg(320, 240);

        // Synthetic CR2 container with both a tiny thumbnail and a larger preview
        let mut cr2_bytes = b"II*\0\x10\0\0\0CR\x02\0\0\0\0\0".to_vec();
        cr2_bytes.extend_from_slice(&small_thumb);
        cr2_bytes.extend_from_slice(&[0u8; 128]);
        cr2_bytes.extend_from_slice(&large_preview);
        cr2_bytes.extend_from_slice(&[0xAB; 64]);

        let cr2_path = env.dir.join("camera.cr2");
        std::fs::write(&cr2_path, &cr2_bytes).unwrap();

        let decoded = decode_image_for_preview(&cr2_path).expect("CR2 preview should decode");
        assert_eq!(decoded.width(), 320);
        assert_eq!(decoded.height(), 240);

        let thumb = get_or_generate_thumbnail(&env.cache, &cr2_path, Some("cr2hash"), Some(1))
            .expect("CR2 thumbnail should succeed");
        assert!(thumb.path.is_file());

        let web_preview =
            render_web_preview_jpeg(&cr2_path).expect("CR2 web preview should succeed");
        assert!(web_preview.starts_with(&[0xFF, 0xD8]));

        // Synthetic Fujifilm RAF container with header offset/length at bytes 84..92
        let raf_jpeg = encode_rgb_jpeg(240, 180);
        let mut raf_bytes = vec![0u8; 128];
        raf_bytes[..16].copy_from_slice(b"FUJIFILMCCD-RAW ");
        raf_bytes[84..88].copy_from_slice(&(128u32).to_be_bytes());
        raf_bytes[88..92].copy_from_slice(&(raf_jpeg.len() as u32).to_be_bytes());
        raf_bytes.extend_from_slice(&raf_jpeg);

        let raf_path = env.dir.join("fuji.raf");
        std::fs::write(&raf_path, &raf_bytes).unwrap();

        let raf_decoded = decode_image_for_preview(&raf_path).expect("RAF preview should decode");
        assert_eq!(raf_decoded.width(), 240);
        assert_eq!(raf_decoded.height(), 180);
    }

    #[test]
    fn func_001_needs_transcoded_preview_classification() {
        for native in ["a.jpg", "a.jpeg", "a.png", "a.webp", "a.bmp", "a.gif"] {
            assert!(!needs_transcoded_preview(Path::new(native)));
        }
        for transcoded in [
            "a.heic", "a.HEIF", "a.tiff", "a.tif", "a.arw", "a.cr2", "a.cr3", "a.nef", "a.nrw",
            "a.raf", "a.dng", "a.srf", "a.sr2", "a.orf", "a.rw2", "a.pef",
        ] {
            assert!(needs_transcoded_preview(Path::new(transcoded)));
        }
    }

    fn create_oriented_jpeg(path: &Path, w: u32, h: u32, orientation: u8) {
        // Fill with blue, paint top-left quadrant red so rotation is verifiable by pixel position
        let mut img = RgbImage::new(w, h);
        for (x, y, px) in img.enumerate_pixels_mut() {
            if x < w / 4 && y < h / 4 {
                *px = Rgb([240, 20, 20]);
            } else {
                *px = Rgb([20, 40, 230]);
            }
        }
        let mut raw = Cursor::new(Vec::new());
        img.write_to(&mut raw, ImageFormat::Jpeg).unwrap();
        let raw_bytes = raw.into_inner();
        assert!(raw_bytes.starts_with(&[0xFF, 0xD8]));

        // Minimal valid EXIF APP1 segment with Orientation tag (0x0112)
        let mut app1: Vec<u8> = vec![
            0xFF,
            0xE1,
            0x00,
            0x22, // APP1 marker + length 34
            b'E',
            b'x',
            b'i',
            b'f',
            0x00,
            0x00, // Exif header
            b'I',
            b'I',
            0x2A,
            0x00,
            0x08,
            0x00,
            0x00,
            0x00, // Little-endian TIFF header
            0x01,
            0x00, // 1 IFD entry
            0x12,
            0x01, // Tag 0x0112 (Orientation)
            0x03,
            0x00, // Type SHORT (3)
            0x01,
            0x00,
            0x00,
            0x00, // Count 1
            orientation,
            0x00,
            0x00,
            0x00, // Orientation value
            0x00,
            0x00,
            0x00,
            0x00, // Next IFD offset 0
        ];
        let mut out = Vec::with_capacity(raw_bytes.len() + app1.len());
        out.extend_from_slice(&raw_bytes[..2]);
        out.append(&mut app1);
        out.extend_from_slice(&raw_bytes[2..]);
        std::fs::write(path, out).unwrap();
    }

    fn is_reddish(px: &Rgb<u8>) -> bool {
        px[0] > 160 && px[2] < 100
    }

    #[test]
    fn func_002_thumbnails_apply_exif_orientation_1_3_6_8() {
        let env = TempThumbEnv::new("exif_orient");

        for (orient, expect_w, expect_h, red_corner) in [
            (1u8, 80u32, 40u32, "top-left"),
            (3u8, 80u32, 40u32, "bottom-right"),
            (6u8, 40u32, 80u32, "top-right"),
            (8u8, 40u32, 80u32, "bottom-left"),
        ] {
            let p = env.dir.join(format!("orient_{}.jpg", orient));
            create_oriented_jpeg(&p, 80, 40, orient);

            let meta = extract_photo_metadata(&p);
            assert_eq!(
                meta.width,
                Some(expect_w as i64),
                "meta width for orient {}",
                orient
            );
            assert_eq!(
                meta.height,
                Some(expect_h as i64),
                "meta height for orient {}",
                orient
            );

            let res = get_or_generate_thumbnail(
                &env.cache,
                &p,
                Some(&format!("orient_{}", orient)),
                Some(100),
            )
            .expect("oriented thumbnail should generate");

            let decoded = image::open(&res.path).unwrap().to_rgb8();
            let (tw, th) = (decoded.width(), decoded.height());
            if expect_w > expect_h {
                assert!(
                    tw > th,
                    "expected landscape thumb for orient {}, got {}x{}",
                    orient,
                    tw,
                    th
                );
            } else {
                assert!(
                    th > tw,
                    "expected portrait thumb for orient {}, got {}x{}",
                    orient,
                    tw,
                    th
                );
            }

            let (sx, sy) = match red_corner {
                "top-left" => (4, 4),
                "top-right" => (tw - 5, 4),
                "bottom-left" => (4, th - 5),
                "bottom-right" => (tw - 5, th - 5),
                _ => unreachable!(),
            };
            assert!(
                is_reddish(decoded.get_pixel(sx, sy)),
                "expected red marker at {} ({},{}) for orient {}, got {:?}",
                red_corner,
                sx,
                sy,
                orient,
                decoded.get_pixel(sx, sy)
            );
        }
    }

    #[test]
    fn decode_limiter_caps_concurrent_decodes() {
        use std::sync::Arc;
        use std::sync::atomic::AtomicUsize;

        let limiter = Arc::new(DecodeLimiter::new(2));
        let in_flight = Arc::new(AtomicUsize::new(0));
        let peak = Arc::new(AtomicUsize::new(0));

        let mut handles = Vec::new();
        for _ in 0..8 {
            let lim = Arc::clone(&limiter);
            let cur = Arc::clone(&in_flight);
            let pk = Arc::clone(&peak);
            handles.push(std::thread::spawn(move || {
                let _permit = lim.acquire(DecodePriority::Viewport);
                let now = cur.fetch_add(1, Ordering::SeqCst) + 1;
                pk.fetch_max(now, Ordering::SeqCst);
                std::thread::sleep(std::time::Duration::from_millis(15));
                cur.fetch_sub(1, Ordering::SeqCst);
            }));
        }
        for h in handles {
            h.join().unwrap();
        }
        assert!(
            peak.load(Ordering::SeqCst) <= 2,
            "concurrent decodes must never exceed permit limit"
        );
        assert_eq!(in_flight.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn h3_priority_decode_limiter_wakes_viewport_before_background() {
        let limiter = Arc::new(DecodeLimiter::new(1));
        let hold = limiter.acquire(DecodePriority::Viewport);
        let order = Arc::new(Mutex::new(Vec::<&'static str>::new()));

        let lim_bg = Arc::clone(&limiter);
        let ord_bg = Arc::clone(&order);
        let bg_handle = std::thread::spawn(move || {
            let _p = lim_bg.acquire(DecodePriority::Background);
            ord_bg.lock().unwrap().push("background");
        });

        // Wait until Background is queued in waiters
        while limiter.state.lock().unwrap().waiters.is_empty() {
            std::thread::yield_now();
        }

        let lim_vp = Arc::clone(&limiter);
        let ord_vp = Arc::clone(&order);
        let vp_handle = std::thread::spawn(move || {
            let _p = lim_vp.acquire(DecodePriority::Viewport);
            ord_vp.lock().unwrap().push("viewport");
        });

        // Wait until both Background and Viewport are queued
        while limiter.state.lock().unwrap().waiters.len() < 2 {
            std::thread::yield_now();
        }

        // Release held permit -> Viewport MUST proceed before Background
        drop(hold);
        vp_handle.join().unwrap();
        bg_handle.join().unwrap();

        let recorded = order.lock().unwrap().clone();
        assert_eq!(recorded, vec!["viewport", "background"]);
    }

    #[test]
    fn h3_singleflight_coalesces_concurrent_thumbnail_requests() {
        let env = TempThumbEnv::new("singleflight");
        let src = env.create_sample_png("shared.png", 320, 240);

        let barrier = Arc::new(std::sync::Barrier::new(6));
        let mut handles = Vec::new();
        for _ in 0..6 {
            let b = Arc::clone(&barrier);
            let cache = env.cache.clone();
            let src_p = src.clone();
            handles.push(std::thread::spawn(move || {
                b.wait();
                get_or_generate_thumbnail(&cache, &src_p, Some("same_sf_hash"), Some(777))
                    .expect("thumbnail must succeed")
            }));
        }

        let results: Vec<ThumbnailResult> =
            handles.into_iter().map(|h| h.join().unwrap()).collect();
        let generated_count = results.iter().filter(|r| !r.from_cache).count();
        assert_eq!(
            generated_count, 1,
            "singleflight must ensure exactly one decode for concurrent identical requests"
        );
        assert!(results.iter().all(|r| r.path.is_file()));
    }

    #[test]
    fn h4_evict_thumbnail_cache_respects_budget_and_keeps_newest() {
        let env = TempThumbEnv::new("lru_evict");
        // Write 5 files of 1,000 bytes each with strictly increasing deterministic mtimes
        let base_time = std::time::SystemTime::now() - std::time::Duration::from_secs(120);
        let mut files = Vec::new();
        for i in 0..5 {
            let p = env.cache.join(format!("v2_hash_{:02}_100.jpg", i));
            std::fs::write(&p, vec![b'x'; 1_000]).unwrap();
            let mtime = base_time + std::time::Duration::from_secs((i as u64) * 10);
            std::fs::File::options()
                .write(true)
                .open(&p)
                .unwrap()
                .set_modified(mtime)
                .unwrap();
            files.push(p);
        }

        // Budget 2,500 bytes -> 85% target = 2,125 bytes -> should keep 2 newest files (2,000 bytes)
        let removed = evict_thumbnail_cache_to_budget(&env.cache, 2_500).unwrap();
        assert_eq!(removed, 3);
        assert!(!files[0].exists());
        assert!(!files[1].exists());
        assert!(!files[2].exists());
        assert!(files[3].exists(), "second-newest thumbnail should be kept");
        assert!(files[4].exists(), "newest thumbnail should be kept");
    }

    #[cfg(windows)]
    #[test]
    fn m1_and_m3_wic_scaled_decode_and_tls_factory_reuse() {
        let env = TempThumbEnv::new("wic_scaled");
        let src = env.dir.join("large_photo.jpg");
        let mut img = RgbImage::new(1600, 1200);
        for (x, y, px) in img.enumerate_pixels_mut() {
            *px = Rgb([(x % 255) as u8, (y % 255) as u8, ((x + y) % 255) as u8]);
        }
        img.save_with_format(&src, ImageFormat::Jpeg).unwrap();

        // M-3: Repeated calls on the same thread reuse thread-local IWICImagingFactory
        for _ in 0..5 {
            assert_eq!(wic_image_dimensions(&src), Some((1600, 1200)));
        }

        // M-1: Scaled WIC decode produces <= THUMB_MAX_DIM preserving 4:3 aspect ratio
        let scaled = decode_with_wic_scaled(&src, Some(THUMB_MAX_DIM))
            .expect("WIC scaled decode should succeed");
        assert_eq!(scaled.width(), THUMB_MAX_DIM);
        assert_eq!(scaled.height(), 270);
    }

    #[test]
    fn l2_prewarm_recent_thumbnails_populates_cache_and_respects_cancel() {
        let env = TempThumbEnv::new("prewarm");
        let root_dir = env.dir.join("root");
        std::fs::create_dir_all(&root_dir).unwrap();
        let p1 = env.create_sample_png("root/a.png", 200, 150);
        let p2 = env.create_sample_png("root/b.png", 200, 150);

        let database = db::open(&env.dir.join("test.db")).unwrap();
        let conn = database.conn.lock().unwrap();
        let root = roots::add_scan_root(&conn, &root_dir.to_string_lossy(), None).unwrap();
        conn.execute(
            "INSERT INTO folders (root_id, path, path_key, name, photo_count) VALUES (?1, ?2, ?3, 'root', 2)",
            rusqlite::params![root.id, root.path, root.path.to_lowercase()],
        )
        .unwrap();
        let fid = conn.last_insert_rowid();
        conn.execute(
            "INSERT INTO photos (folder_id, path, path_key, file_name, extension, size_bytes, modified_at, content_hash)
             VALUES
             (?1, ?2, ?3, 'a.png', 'png', 100, 1000, 'prewarm_h1'),
             (?1, ?4, ?5, 'b.png', 'png', 100, 2000, 'prewarm_h2')",
            rusqlite::params![
                fid,
                p1.to_string_lossy().to_string(),
                p1.to_string_lossy().to_lowercase(),
                p2.to_string_lossy().to_string(),
                p2.to_string_lossy().to_lowercase(),
            ],
        )
        .unwrap();

        // Cancelled before start -> 0 generated
        let cancelled = AtomicBool::new(true);
        assert_eq!(
            prewarm_recent_thumbnails(&conn, &env.cache, 10, &cancelled).unwrap(),
            0
        );

        // Active pre-warm -> generates both thumbnails
        let active = AtomicBool::new(false);
        assert_eq!(
            prewarm_recent_thumbnails(&conn, &env.cache, 10, &active).unwrap(),
            2
        );

        // Subsequent viewport fetch hits warm disk cache immediately
        let hit = get_or_generate_thumbnail(&env.cache, &p1, Some("prewarm_h1"), Some(1000))
            .expect("cached thumb");
        assert!(hit.from_cache);
    }

    #[test]
    fn exif_device_text_strips_trailing_nul_garbage_and_legacy_quotes() {
        // Sanitize legacy values previously stored by display_value()
        assert_eq!(sanitize_device_text(r#"OPPO N1", "\x8d\x00"#), "OPPO N1");
        assert_eq!(
            sanitize_device_text("  Canon EOS R5 \0\x07 "),
            "Canon EOS R5"
        );
        assert_eq!(sanitize_device_text("   "), "");
    }
}
