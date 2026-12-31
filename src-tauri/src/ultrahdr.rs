//! Safe Rust FFI wrapper around Google's `libultrahdr` (v1.4.0) for authoritative
//! Ultra HDR (JPEG + embedded gain map + ISO 21496-1 / XMP metadata) detection
//! and header-only probing without decoding full pixels.
//!
//! Strictly read-only and memory-bounded (`MAX_ULTRAHDR_PROBE_BYTES`).

use serde::{Deserialize, Serialize};
use std::ffi::{c_char, c_int, c_void};
use std::fs::File;
use std::io::Read;
use std::path::Path;

/// Maximum JPEG file size read into memory for `libultrahdr` probing (64 MiB).
/// Covers real-world 12–100 MP smartphone & camera Ultra HDR JPEGs where the
/// secondary gain-map JPEG sits after the primary JPEG's EOI marker, while
/// preventing unbounded memory growth on pathological files.
pub const MAX_ULTRAHDR_PROBE_BYTES: u64 = 64 * 1024 * 1024;

/// Nominal SDR diffuse white in nits used by `libultrahdr` (ISO/TS 22028-5).
pub const SDR_WHITE_NITS: f32 = 203.0;

// ============================================================================
// Raw C ABI bindings matching `third_party/libultrahdr/ultrahdr_api.h` v1.4.0
// ============================================================================

const UHDR_CODEC_OK: c_int = 0;
const UHDR_CG_UNSPECIFIED: c_int = -1;
const UHDR_CT_UNSPECIFIED: c_int = -1;
const UHDR_CR_UNSPECIFIED: c_int = -1;

#[repr(C)]
struct UhdrCodecPrivate {
    _private: [u8; 0],
}

#[repr(C)]
struct UhdrErrorInfo {
    error_code: c_int,
    has_detail: c_int,
    detail: [c_char; 256],
}

#[repr(C)]
struct UhdrCompressedImage {
    data: *mut c_void,
    data_sz: usize,
    capacity: usize,
    cg: c_int,
    ct: c_int,
    range: c_int,
}

#[repr(C)]
struct UhdrGainmapMetadata {
    max_content_boost: [f32; 3],
    min_content_boost: [f32; 3],
    gamma: [f32; 3],
    offset_sdr: [f32; 3],
    offset_hdr: [f32; 3],
    hdr_capacity_min: f32,
    hdr_capacity_max: f32,
    use_base_cg: c_int,
}

unsafe extern "C" {
    fn is_uhdr_image(data: *mut c_void, size: c_int) -> c_int;
    fn uhdr_create_decoder() -> *mut UhdrCodecPrivate;
    fn uhdr_release_decoder(dec: *mut UhdrCodecPrivate);
    fn uhdr_dec_set_image(
        dec: *mut UhdrCodecPrivate,
        img: *mut UhdrCompressedImage,
    ) -> UhdrErrorInfo;
    fn uhdr_dec_probe(dec: *mut UhdrCodecPrivate) -> UhdrErrorInfo;
    fn uhdr_dec_get_image_width(dec: *mut UhdrCodecPrivate) -> c_int;
    fn uhdr_dec_get_image_height(dec: *mut UhdrCodecPrivate) -> c_int;
    fn uhdr_dec_get_gainmap_width(dec: *mut UhdrCodecPrivate) -> c_int;
    fn uhdr_dec_get_gainmap_height(dec: *mut UhdrCodecPrivate) -> c_int;
    fn uhdr_dec_get_gainmap_metadata(dec: *mut UhdrCodecPrivate) -> *mut UhdrGainmapMetadata;
}

/// RAII wrapper ensuring `uhdr_release_decoder` is always invoked.
struct DecoderGuard(*mut UhdrCodecPrivate);

impl DecoderGuard {
    fn new() -> Option<Self> {
        // SAFETY: `uhdr_create_decoder` allocates and returns a new opaque decoder handle or NULL.
        let ptr = unsafe { uhdr_create_decoder() };
        if ptr.is_null() {
            None
        } else {
            Some(Self(ptr))
        }
    }

    fn as_ptr(&self) -> *mut UhdrCodecPrivate {
        self.0
    }
}

impl Drop for DecoderGuard {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: `self.0` was created by `uhdr_create_decoder` and is released exactly once.
            unsafe { uhdr_release_decoder(self.0) };
        }
    }
}

/// Structured Ultra HDR gain-map details verified by Google `libultrahdr`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct UltraHdrDetails {
    pub base_width: u32,
    pub base_height: u32,
    pub gainmap_width: u32,
    pub gainmap_height: u32,
    /// Maximum content boost across RGB channels (linear scale, >= 1.0).
    pub max_content_boost: f32,
    /// Minimum content boost across RGB channels (linear scale).
    pub min_content_boost: f32,
    /// Headroom in EV stops (`log2(max_content_boost)`).
    pub max_boost_stops: f32,
    /// Minimum HDR display capacity (linear scale).
    pub hdr_capacity_min: f32,
    /// Maximum HDR display capacity (linear scale).
    pub hdr_capacity_max: f32,
    /// Target peak luminance in nits (`hdr_capacity_max * 203.0`).
    pub peak_luminance_nits: f32,
    /// Gain-map encoding gamma (average across RGB channels).
    pub gamma: f32,
    /// Whether the gain map is applied in the base image color gamut.
    pub use_base_color_gamut: bool,
}

/// Result of probing a JPEG file or byte buffer with Google `libultrahdr`.
#[derive(Debug, Clone, PartialEq)]
pub enum UltraHdrProbeOutcome {
    /// Confirmed valid Ultra HDR image (primary JPEG + gain-map JPEG + gain-map metadata).
    Verified(UltraHdrDetails),
    /// Inspected by `libultrahdr` and confirmed NOT a valid Ultra HDR image.
    NotUltraHdr,
    /// Skipped (e.g., file unreadable, not a JPEG, or exceeds `MAX_ULTRAHDR_PROBE_BYTES`).
    Skipped,
}

/// Probe a JPEG file on disk using Google `libultrahdr` (strictly read-only).
pub fn probe_ultrahdr_file(path: &Path) -> UltraHdrProbeOutcome {
    let Ok(meta) = std::fs::metadata(path) else {
        return UltraHdrProbeOutcome::Skipped;
    };
    let file_len = meta.len();
    if file_len < 4 || file_len > MAX_ULTRAHDR_PROBE_BYTES || file_len > i32::MAX as u64 {
        return UltraHdrProbeOutcome::Skipped;
    }

    let Ok(mut file) = File::open(path) else {
        return UltraHdrProbeOutcome::Skipped;
    };

    // Fast magic check: must start with JPEG SOI (0xFF 0xD8) before allocating full buffer.
    let mut soi = [0u8; 2];
    if file.read_exact(&mut soi).is_err() || soi != [0xFF, 0xD8] {
        return UltraHdrProbeOutcome::Skipped;
    }

    let mut bytes = Vec::with_capacity(file_len as usize);
    bytes.extend_from_slice(&soi);
    if file
        .take(MAX_ULTRAHDR_PROBE_BYTES.saturating_sub(2))
        .read_to_end(&mut bytes)
        .is_err()
    {
        return UltraHdrProbeOutcome::Skipped;
    }

    probe_ultrahdr_bytes(&bytes)
}

/// Probe an in-memory JPEG buffer using Google `libultrahdr`.
pub fn probe_ultrahdr_bytes(bytes: &[u8]) -> UltraHdrProbeOutcome {
    if bytes.len() < 4 || bytes.len() > i32::MAX as usize || bytes[0] != 0xFF || bytes[1] != 0xD8 {
        return UltraHdrProbeOutcome::Skipped;
    }

    // `libultrahdr` takes `void*` (non-const in C signature) even though it only reads the buffer.
    // We still copy/cast safely without mutating any bytes.
    let data_ptr = bytes.as_ptr() as *mut c_void;
    let data_len_i32 = bytes.len() as c_int;

    // 1. Fast authoritative check via `is_uhdr_image`:
    // Verifies primary image, secondary gain-map image, and gain-map metadata.
    // SAFETY: `data_ptr` points to `bytes` which is valid for `data_len_i32` bytes.
    let is_uhdr = unsafe { is_uhdr_image(data_ptr, data_len_i32) };
    if is_uhdr == 0 {
        return UltraHdrProbeOutcome::NotUltraHdr;
    }

    // 2. Header-only probe via `uhdr_dec_probe` (no pixel decompression) to extract
    // exact base/gain-map dimensions and ISO 21496-1 / XMP gain-map metadata.
    let Some(dec) = DecoderGuard::new() else {
        return UltraHdrProbeOutcome::Skipped;
    };

    let mut compressed = UhdrCompressedImage {
        data: data_ptr,
        data_sz: bytes.len(),
        capacity: bytes.len(),
        cg: UHDR_CG_UNSPECIFIED,
        ct: UHDR_CT_UNSPECIFIED,
        range: UHDR_CR_UNSPECIFIED,
    };

    // SAFETY: `dec` is a valid decoder handle and `compressed` stays alive through `uhdr_dec_probe`.
    let set_err = unsafe { uhdr_dec_set_image(dec.as_ptr(), &mut compressed) };
    if set_err.error_code != UHDR_CODEC_OK {
        return UltraHdrProbeOutcome::NotUltraHdr;
    }

    let probe_err = unsafe { uhdr_dec_probe(dec.as_ptr()) };
    if probe_err.error_code != UHDR_CODEC_OK {
        return UltraHdrProbeOutcome::NotUltraHdr;
    }

    let base_w = unsafe { uhdr_dec_get_image_width(dec.as_ptr()) };
    let base_h = unsafe { uhdr_dec_get_image_height(dec.as_ptr()) };
    let gm_w = unsafe { uhdr_dec_get_gainmap_width(dec.as_ptr()) };
    let gm_h = unsafe { uhdr_dec_get_gainmap_height(dec.as_ptr()) };
    let meta_ptr = unsafe { uhdr_dec_get_gainmap_metadata(dec.as_ptr()) };

    if base_w <= 0 || base_h <= 0 || gm_w <= 0 || gm_h <= 0 || meta_ptr.is_null() {
        return UltraHdrProbeOutcome::NotUltraHdr;
    }

    // SAFETY: `meta_ptr` is non-null and owned by `dec` until `DecoderGuard` drops.
    let meta = unsafe { &*meta_ptr };

    let max_boost = meta
        .max_content_boost
        .iter()
        .copied()
        .filter(|v| v.is_finite() && *v > 0.0)
        .fold(1.0f32, f32::max);
    let min_boost = meta
        .min_content_boost
        .iter()
        .copied()
        .filter(|v| v.is_finite() && *v > 0.0)
        .fold(f32::INFINITY, f32::min);
    let min_boost = if min_boost.is_finite() { min_boost } else { 1.0 };

    let gamma_sum: f32 = meta
        .gamma
        .iter()
        .copied()
        .filter(|v| v.is_finite() && *v > 0.0)
        .sum();
    let gamma_cnt = meta
        .gamma
        .iter()
        .filter(|v| v.is_finite() && **v > 0.0)
        .count();
    let gamma = if gamma_cnt > 0 {
        gamma_sum / gamma_cnt as f32
    } else {
        1.0
    };

    let hdr_capacity_min = if meta.hdr_capacity_min.is_finite() && meta.hdr_capacity_min > 0.0 {
        meta.hdr_capacity_min
    } else {
        1.0
    };
    let hdr_capacity_max = if meta.hdr_capacity_max.is_finite() && meta.hdr_capacity_max > 0.0 {
        meta.hdr_capacity_max
    } else {
        max_boost
    };

    let max_boost_stops = if max_boost > 0.0 {
        max_boost.log2()
    } else {
        0.0
    };
    let peak_luminance_nits = (hdr_capacity_max * SDR_WHITE_NITS).round();

    UltraHdrProbeOutcome::Verified(UltraHdrDetails {
        base_width: base_w as u32,
        base_height: base_h as u32,
        gainmap_width: gm_w as u32,
        gainmap_height: gm_h as u32,
        max_content_boost: (max_boost * 100.0).round() / 100.0,
        min_content_boost: (min_boost * 100.0).round() / 100.0,
        max_boost_stops: (max_boost_stops * 100.0).round() / 100.0,
        hdr_capacity_min: (hdr_capacity_min * 100.0).round() / 100.0,
        hdr_capacity_max: (hdr_capacity_max * 100.0).round() / 100.0,
        peak_luminance_nits,
        gamma: (gamma * 100.0).round() / 100.0,
        use_base_color_gamut: meta.use_base_cg != 0,
    })
}

#[cfg(test)]
pub(crate) mod test_helpers {
    use super::*;

    const UHDR_IMG_FMT_32BPP_RGBA8888: c_int = 3;
    const UHDR_IMG_FMT_32BPP_RGBA1010102: c_int = 5;
    const UHDR_CG_DISPLAY_P3: c_int = 1;
    const UHDR_CG_BT_2100: c_int = 2;
    const UHDR_CT_PQ: c_int = 2;
    const UHDR_CT_SRGB: c_int = 3;
    const UHDR_CR_FULL_RANGE: c_int = 1;
    const UHDR_HDR_IMG: c_int = 0;
    const UHDR_SDR_IMG: c_int = 1;

    #[repr(C)]
    struct UhdrRawImage {
        fmt: c_int,
        cg: c_int,
        ct: c_int,
        range: c_int,
        w: u32,
        h: u32,
        planes: [*mut c_void; 3],
        stride: [u32; 3],
    }

    unsafe extern "C" {
        fn uhdr_create_encoder() -> *mut UhdrCodecPrivate;
        fn uhdr_release_encoder(enc: *mut UhdrCodecPrivate);
        fn uhdr_enc_set_raw_image(
            enc: *mut UhdrCodecPrivate,
            img: *mut UhdrRawImage,
            intent: c_int,
        ) -> UhdrErrorInfo;
        fn uhdr_encode(enc: *mut UhdrCodecPrivate) -> UhdrErrorInfo;
        fn uhdr_get_encoded_stream(enc: *mut UhdrCodecPrivate) -> *mut UhdrCompressedImage;
    }

    /// Encode a real Google `libultrahdr` Ultra HDR JPEG (SDR base + PQ HDR intent ->
    /// JPEG + MPF + ISO 21496-1 / XMP gain map) for authentic end-to-end tests.
    pub fn encode_sample_ultrahdr_jpeg(width: u32, height: u32) -> Vec<u8> {
        let enc = unsafe { uhdr_create_encoder() };
        assert!(!enc.is_null(), "uhdr_create_encoder returned null");

        let px_count = (width * height) as usize;
        // 10-bit PQ HDR image (RGBA1010102): bright specular gradient so gain map has real HDR boost.
        let mut hdr_pixels = vec![0u32; px_count];
        for (i, p) in hdr_pixels.iter_mut().enumerate() {
            let v: u32 = if i % 2 == 0 { 900 } else { 400 };
            *p = (3u32 << 30) | (v << 20) | (v << 10) | v;
        }
        // 8-bit sRGB SDR image (RGBA8888)
        let mut sdr_pixels = vec![0u8; px_count * 4];
        for (i, chunk) in sdr_pixels.chunks_exact_mut(4).enumerate() {
            let v = if i % 2 == 0 { 220u8 } else { 100u8 };
            chunk.copy_from_slice(&[v, v, v, 255]);
        }

        let mut hdr_raw = UhdrRawImage {
            fmt: UHDR_IMG_FMT_32BPP_RGBA1010102,
            cg: UHDR_CG_BT_2100,
            ct: UHDR_CT_PQ,
            range: UHDR_CR_FULL_RANGE,
            w: width,
            h: height,
            planes: [
                hdr_pixels.as_mut_ptr() as *mut c_void,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
            ],
            stride: [width, 0, 0],
        };
        let mut sdr_raw = UhdrRawImage {
            fmt: UHDR_IMG_FMT_32BPP_RGBA8888,
            cg: UHDR_CG_DISPLAY_P3,
            ct: UHDR_CT_SRGB,
            range: UHDR_CR_FULL_RANGE,
            w: width,
            h: height,
            planes: [
                sdr_pixels.as_mut_ptr() as *mut c_void,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
            ],
            stride: [width, 0, 0],
        };

        let e1 = unsafe { uhdr_enc_set_raw_image(enc, &mut hdr_raw, UHDR_HDR_IMG) };
        assert_eq!(e1.error_code, UHDR_CODEC_OK, "set HDR raw image failed");
        let e2 = unsafe { uhdr_enc_set_raw_image(enc, &mut sdr_raw, UHDR_SDR_IMG) };
        assert_eq!(e2.error_code, UHDR_CODEC_OK, "set SDR raw image failed");
        let e3 = unsafe { uhdr_encode(enc) };
        assert_eq!(e3.error_code, UHDR_CODEC_OK, "uhdr_encode failed");

        let stream_ptr = unsafe { uhdr_get_encoded_stream(enc) };
        assert!(!stream_ptr.is_null(), "uhdr_get_encoded_stream returned null");
        let bytes = unsafe {
            let stream = &*stream_ptr;
            std::slice::from_raw_parts(stream.data as *const u8, stream.data_sz).to_vec()
        };
        unsafe { uhdr_release_encoder(enc) };
        bytes
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    #[test]
    fn verifies_real_libultrahdr_jpeg_and_rejects_plain_sdr_jpeg() {
        // 1. Real Google libultrahdr-encoded Ultra HDR JPEG
        let uhdr_bytes = test_helpers::encode_sample_ultrahdr_jpeg(64, 64);
        match probe_ultrahdr_bytes(&uhdr_bytes) {
            UltraHdrProbeOutcome::Verified(details) => {
                assert_eq!(details.base_width, 64);
                assert_eq!(details.base_height, 64);
                assert!(details.gainmap_width > 0);
                assert!(details.gainmap_height > 0);
                assert!(details.max_content_boost >= 1.0);
                assert!(details.hdr_capacity_max >= 1.0);
                assert!(details.peak_luminance_nits >= SDR_WHITE_NITS);
            }
            other => panic!("Expected Verified Ultra HDR JPEG, got {:?}", other),
        }

        // 2. Plain SDR JPEG must be rejected as NotUltraHdr
        let img = image::RgbImage::new(32, 32);
        let mut sdr_jpeg = Vec::new();
        img.write_to(&mut Cursor::new(&mut sdr_jpeg), image::ImageFormat::Jpeg)
            .unwrap();
        assert_eq!(
            probe_ultrahdr_bytes(&sdr_jpeg),
            UltraHdrProbeOutcome::NotUltraHdr
        );

        // 3. Non-JPEG bytes must be skipped safely
        assert_eq!(
            probe_ultrahdr_bytes(b"\x89PNG\r\n\x1a\n0000"),
            UltraHdrProbeOutcome::Skipped
        );
    }
}
