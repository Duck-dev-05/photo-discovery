//! Comprehensive read-only metadata intelligence & deep extraction engine.
//!
//! Inspects EXIF/TIFF, IPTC-IIM, XMP (Dublin Core, XMP Core, Photoshop,
//! Camera Raw / Lightroom), ICC color profiles, PNG text chunks, RAW containers
//! (distinguishing container metadata from embedded JPEG previews), and
//! manufacturer MakerNotes headers — strictly read-only and bounded in memory.
//!
//! Core invariants:
//! - Original photo files are never modified.
//! - Capture Device identity is strictly separated from Editing Software.
//! - Raw extracted values, normalized values, and source provenance are preserved.
//! - Extraction failure is never treated as authoritative absence.

use crate::scanner::is_raw_extension;
use crate::thumbnails::sanitize_device_text;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs::File;
use std::io::{BufReader, Cursor, Read, Seek, SeekFrom};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

/// Maximum bytes read from a container when scanning for embedded XMP/IPTC/ICC/PNG
/// metadata segments. Keeps memory strictly bounded even on 100 MB+ RAW/TIFF files.
const MAX_METADATA_SCAN_BYTES: usize = 2 * 1024 * 1024;
const MAX_RAW_PREVIEW_HEADER_BYTES: usize = 512 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum ExtractionStatus {
    Complete,
    Partial,
    Unsupported,
    Failed,
    #[default]
    NotInspected,
}

impl ExtractionStatus {
    pub fn as_str(&self) -> &'static str {
        match self {
            ExtractionStatus::Complete => "complete",
            ExtractionStatus::Partial => "partial",
            ExtractionStatus::Unsupported => "unsupported",
            ExtractionStatus::Failed => "failed",
            ExtractionStatus::NotInspected => "not_inspected",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct FieldProvenance {
    pub field: String,
    pub selected_value: String,
    pub raw_value: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub raw_field_name: Option<String>,
    pub source: String,
    pub state: String, // "direct" | "normalized" | "resolved"
    pub resolution_reason: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub alternates: Vec<AlternateValue>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct AlternateValue {
    pub source: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub field_name: Option<String>,
    pub value: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CameraFieldKind {
    Manufacturer,
    Model,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CameraAliasCandidate {
    pub source: String,
    pub raw_field_name: String,
    pub value: String,
}

/// Classify a metadata field name (EXIF, TIFF, XMP, DNG, PNG, Windows Properties,
/// or external reader alias) into a canonical camera manufacturer or model role.
pub fn classify_camera_alias(raw_field_name: &str) -> Option<CameraFieldKind> {
    let key: String = raw_field_name
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .map(|c| c.to_ascii_lowercase())
        .collect();
    match key.as_str() {
        "make"
        | "cameramaker"
        | "cameramanufacturer"
        | "manufacturer"
        | "exifmake"
        | "tiffmake"
        | "xmpmake"
        | "auxmake"
        | "rawmake"
        | "systemphotocameramanufacturer" => Some(CameraFieldKind::Manufacturer),
        "model"
        | "cameramodel"
        | "cameramodelname"
        | "cameraname"
        | "uniquecameramodel"
        | "localizedcameramodel"
        | "exifmodel"
        | "tiffmodel"
        | "xmpmodel"
        | "auxmodel"
        | "auxcameramodel"
        | "crscameramodel"
        | "dnguniquecameramodel"
        | "rawmodel"
        | "systemphotocameramodel" => Some(CameraFieldKind::Model),
        _ => None,
    }
}

/// Resolve camera manufacturer and model from a priority-ordered list of
/// alias candidates across all metadata sources.
pub fn resolve_camera_from_aliases(
    candidates: &[CameraAliasCandidate],
    body_serial: Option<String>,
    owner_name: Option<String>,
    provenance: &mut Vec<FieldProvenance>,
) -> Option<CaptureDeviceInfo> {
    let mut make_candidates: Vec<(&str, &str, &str)> = Vec::new();
    let mut model_candidates: Vec<(&str, &str, &str)> = Vec::new();

    for c in candidates {
        let cleaned = sanitize_device_text(&c.value);
        if cleaned.is_empty() || is_software_not_camera(&cleaned) {
            continue;
        }
        match classify_camera_alias(&c.raw_field_name) {
            Some(CameraFieldKind::Manufacturer) => {
                make_candidates.push((&c.source, &c.raw_field_name, &c.value));
            }
            Some(CameraFieldKind::Model) => {
                model_candidates.push((&c.source, &c.raw_field_name, &c.value));
            }
            None => {}
        }
    }

    let resolved_make = resolve_field_with_provenance(
        "manufacturer",
        &make_candidates,
        normalize_manufacturer,
        provenance,
    );

    let resolved_make_norm = resolved_make.as_ref().map(|(_, norm, _)| norm.clone());
    let resolved_model = resolve_field_with_provenance(
        "cameraModel",
        &model_candidates,
        |raw| normalize_camera_model(resolved_make_norm.as_deref(), raw),
        provenance,
    );

    match (&resolved_make, &resolved_model) {
        (Some((raw_m, norm_m, src_m)), Some((raw_mod, norm_mod, src_mod))) => {
            Some(CaptureDeviceInfo {
                raw_make: Some(raw_m.clone()),
                raw_model: Some(raw_mod.clone()),
                normalized_manufacturer: Some(norm_m.clone()),
                normalized_model: Some(norm_mod.clone()),
                display_name: Some(norm_mod.clone()),
                body_serial,
                owner_name,
                source: Some(src_mod.clone().max(src_m.clone())),
            })
        }
        (Some((raw_m, norm_m, src_m)), None) => Some(CaptureDeviceInfo {
            raw_make: Some(raw_m.clone()),
            raw_model: None,
            normalized_manufacturer: Some(norm_m.clone()),
            normalized_model: None,
            display_name: Some(norm_m.clone()),
            body_serial,
            owner_name,
            source: Some(src_m.clone()),
        }),
        (None, Some((raw_mod, norm_mod, src_mod))) => Some(CaptureDeviceInfo {
            raw_make: None,
            raw_model: Some(raw_mod.clone()),
            normalized_manufacturer: None,
            normalized_model: Some(norm_mod.clone()),
            display_name: Some(norm_mod.clone()),
            body_serial,
            owner_name,
            source: Some(src_mod.clone()),
        }),
        (None, None) => None,
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct CaptureDeviceInfo {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub raw_make: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub raw_model: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub normalized_manufacturer: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub normalized_model: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub display_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub body_serial: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub owner_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct LensInfo {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub make: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub serial: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SoftwareEntry {
    pub raw: String,
    pub normalized: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    pub source: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct CameraSettings {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub exposure_time: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub f_number: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub iso: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub focal_length: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub focal_length_35mm: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub exposure_program: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub exposure_mode: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub exposure_bias: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub metering_mode: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub flash: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub white_balance: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub scene_capture_type: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub digital_zoom_ratio: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct CaptureTimeInfo {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub date_time_original: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub date_time_digitized: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub date_time: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub offset_time_original: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sub_sec_time_original: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub xmp_create_date: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub xmp_modify_date: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct GpsInfo {
    pub latitude: f64,
    pub longitude: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub altitude_meters: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub date_stamp: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub processing_method: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct TechnicalInfo {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub orientation: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub color_space: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub icc_profile: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bits_per_sample: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub compression: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub x_resolution: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub y_resolution: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct IptcInfo {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub headline: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub caption: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub keywords: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub creator: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub copyright: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub credit: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub date_created: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub city: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub state: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub country: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub instructions: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub job_id: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct XmpInfo {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub creator_tool: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub creator: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rights: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rating: Option<i32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub subjects: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub hierarchical_subjects: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub process_version: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub camera_profile: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub has_develop_settings: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub has_crop: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub exposure_adjustment: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub white_balance_mode: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct RawContainerInfo {
    pub format: String,
    pub container_exif_found: bool,
    pub embedded_preview_inspected: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub embedded_preview_camera: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct MakerNotesInfo {
    pub present: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub vendor: Option<String>,
    pub byte_length: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum HdrStatus {
    /// Confirmed HDR output encoding (PQ/ST 2084, HLG, HDR gain map, or HDR headroom).
    Hdr,
    /// Native camera HDR capture mode producing an SDR output image.
    HdrCaptureSdrOutput,
    /// No reliable HDR evidence found.
    #[default]
    Unknown,
}

impl HdrStatus {
    pub fn as_str(&self) -> &'static str {
        match self {
            HdrStatus::Hdr => "hdr",
            HdrStatus::HdrCaptureSdrOutput => "hdr_capture_sdr_output",
            HdrStatus::Unknown => "unknown",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct HdrEvidence {
    pub source: String,
    pub indicator: String,
    /// `"capture_mode"` | `"output_encoding"` | `"gain_map"` | `"transfer_function"`
    pub kind: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub raw_value: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct HdrInfo {
    pub status: HdrStatus,
    pub is_hdr: bool,
    pub hdr_capture_mode: bool,
    pub hdr_output_encoding: bool,
    pub has_gain_map: bool,
    #[serde(default)]
    pub verified_by_libultrahdr: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub transfer_function: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub gain_map_format: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ultrahdr: Option<crate::ultrahdr::UltraHdrDetails>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub evidence: Vec<HdrEvidence>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct RichPhotoMetadata {
    pub extraction_status: ExtractionStatus,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sources: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub capture_device: Option<CaptureDeviceInfo>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub lens_info: Option<LensInfo>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub editing_software: Vec<SoftwareEntry>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hdr: Option<HdrInfo>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub camera_settings: Option<CameraSettings>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub capture_time: Option<CaptureTimeInfo>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub gps: Option<GpsInfo>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub technical: Option<TechnicalInfo>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub iptc: Option<IptcInfo>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub xmp: Option<XmpInfo>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub raw_info: Option<RawContainerInfo>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub maker_notes: Option<MakerNotesInfo>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub png_text: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub provenance: Vec<FieldProvenance>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub warnings: Vec<String>,
}

/// Output of the unified metadata extraction pipeline, combining indexed SQLite
/// summary columns with the structured `RichPhotoMetadata` payload.
#[derive(Debug, Default, Clone)]
pub struct ExtractedPhotoIntelligence {
    pub width: Option<i64>,
    pub height: Option<i64>,
    pub camera: Option<String>,
    pub lens: Option<String>,
    pub taken_at: Option<i64>,
    pub editing_software: Option<String>,
    pub dimensions_authoritative: bool,
    pub exif_authoritative: bool,
    pub rich: RichPhotoMetadata,
}

impl ExtractedPhotoIntelligence {
    pub fn metadata_json(&self) -> Option<String> {
        serde_json::to_string(&self.rich).ok()
    }
}

/// Normalize well-known camera manufacturer names while preserving original raw values.
pub fn normalize_manufacturer(raw: &str) -> String {
    let cleaned = sanitize_device_text(raw);
    let upper = cleaned.to_ascii_uppercase();
    if upper.contains("NIKON") {
        "Nikon".into()
    } else if upper.contains("CANON") {
        "Canon".into()
    } else if upper.contains("SONY") {
        "Sony".into()
    } else if upper.contains("FUJIFILM") || upper == "FUJI" {
        "Fujifilm".into()
    } else if upper.contains("OM DIGITAL") || upper.contains("OM SYSTEM") {
        "OM System".into()
    } else if upper.contains("OLYMPUS") {
        "Olympus".into()
    } else if upper.contains("PANASONIC") || upper.contains("LUMIX") {
        "Panasonic".into()
    } else if upper.contains("APPLE") {
        "Apple".into()
    } else if upper.contains("SAMSUNG") {
        "Samsung".into()
    } else if upper.contains("GOOGLE") {
        "Google".into()
    } else if upper.contains("LEICA") {
        "Leica".into()
    } else if upper.contains("PENTAX") {
        "Pentax".into()
    } else if upper.contains("RICOH") {
        "Ricoh".into()
    } else if upper.contains("HASSELBLAD") {
        "Hasselblad".into()
    } else if upper.contains("SIGMA") {
        "Sigma".into()
    } else if upper.contains("DJI") {
        "DJI".into()
    } else if upper.contains("GOPRO") {
        "GoPro".into()
    } else if upper.contains("XIAOMI") {
        "Xiaomi".into()
    } else if upper.contains("OPPO") {
        "OPPO".into()
    } else {
        cleaned
    }
}

/// Normalize a camera model display string (e.g., `NIKON D5000` -> `Nikon D5000`,
/// avoiding duplicate prefixes when paired with `manufacturer`).
pub fn normalize_camera_model(make: Option<&str>, raw_model: &str) -> String {
    let cleaned = sanitize_device_text(raw_model);
    if cleaned.is_empty() {
        return String::new();
    }
    let Some(norm_make) = make.map(normalize_manufacturer).filter(|s| !s.is_empty()) else {
        return cleaned;
    };
    let lower_model = cleaned.to_ascii_lowercase();
    let lower_make = norm_make.to_ascii_lowercase();
    if lower_model.starts_with(&lower_make) {
        let rest = cleaned[norm_make.len()..].trim();
        if rest.is_empty() {
            norm_make
        } else {
            format!("{} {}", norm_make, rest)
        }
    } else {
        format!("{} {}", norm_make, cleaned)
    }
}

/// Extract a clean brand name from a camera model string (e.g. `"Apple iPhone 15"` -> `"Apple"`).
fn extract_brand_from_camera_hint(camera_hint: Option<&str>) -> Option<String> {
    let raw = camera_hint?.trim();
    if raw.is_empty() {
        return None;
    }
    let norm = normalize_manufacturer(raw);
    let upper = raw.to_ascii_uppercase();
    if upper.contains("IPHONE") || upper.contains("IPAD") || upper.contains("APPLE") {
        return Some("Apple".into());
    }
    if upper.contains("PIXEL") || upper.contains("GOOGLE") {
        return Some("Google".into());
    }
    if norm != raw {
        return Some(norm);
    }
    raw.split_whitespace().next().map(ToOwned::to_owned)
}

/// Format an EXIF/XMP `Software` value into a clean, detailed human-readable label
/// paired with `is_editor` (`true` for real editing apps, `false` for camera/phone
/// OS or firmware versions such as `Apple iPhone 15 iOS 17.4`, `Nikon D5000 Firmware 1.00`,
/// `Lenovo Vibe K5 Camera`).
pub fn format_software_or_firmware_label(
    raw: &str,
    camera_hint: Option<&str>,
) -> Option<(String, bool)> {
    let cleaned = sanitize_device_text(raw);
    if cleaned.is_empty() {
        return None;
    }
    let lower = cleaned.to_ascii_lowercase();
    let trimmed = lower.trim();
    let device = camera_hint
        .map(sanitize_device_text)
        .filter(|s| !s.is_empty());

    // 1. Pure numeric version strings (e.g. "12.3.1", "26.3", "12.4.1", "7.3.7")
    if trimmed
        .chars()
        .all(|c| c.is_ascii_digit() || c == '.' || c == '_' || c == '-' || c == ' ')
    {
        let ver = cleaned.trim();
        let label = if let Some(dev) = device.as_deref() {
            let cam_upper = dev.to_ascii_uppercase();
            if cam_upper.contains("IPAD") {
                format!("{} iPadOS {}", dev, ver)
            } else if cam_upper.contains("APPLE") || cam_upper.contains("IPHONE") {
                format!("{} iOS {}", dev, ver)
            } else {
                format!("{} Firmware {}", dev, ver)
            }
        } else {
            format!("iOS / Firmware {}", ver)
        };
        return Some((label, false));
    }

    // 2. Camera firmware prefixes (e.g. "Ver.1.00", "Ver 2.10", "v1.02", "Firmware 1.3")
    if let Some(rest) = trimmed
        .strip_prefix("ver.")
        .or_else(|| trimmed.strip_prefix("ver "))
        .or_else(|| trimmed.strip_prefix("version "))
        .or_else(|| trimmed.strip_prefix("firmware "))
        .or_else(|| {
            trimmed
                .strip_prefix('v')
                .filter(|r| r.chars().next().is_some_and(|c| c.is_ascii_digit()))
        })
    {
        let ver = rest.trim();
        if !ver.is_empty()
            && ver.chars().all(|c| {
                c.is_ascii_digit()
                    || c == '.'
                    || c == '_'
                    || c == '-'
                    || (c.is_ascii_alphabetic() && ver.len() <= 8)
            })
        {
            let label = if let Some(dev) = device.as_deref() {
                format!("{} Firmware {}", dev, ver)
            } else {
                format!("Camera Firmware {}", ver)
            };
            return Some((label, false));
        }
    }

    // 3. Standalone OS / camera-pipeline tags or values matching the photo's own camera brand/model
    match trimmed {
        "ios" => {
            let label = device
                .as_deref()
                .map(|dev| format!("{} Camera", dev))
                .unwrap_or_else(|| "iOS Camera".to_string());
            return Some((label, false));
        }
        "android" => {
            let label = device
                .as_deref()
                .map(|dev| format!("{} Camera", dev))
                .unwrap_or_else(|| "Android Camera".to_string());
            return Some((label, false));
        }
        "hdr+" => {
            let label = device
                .as_deref()
                .map(|dev| format!("{} HDR+ Camera", dev))
                .unwrap_or_else(|| "HDR+ Camera".to_string());
            return Some((label, false));
        }
        _ => {}
    }
    if let Some(dev) = device.as_deref() {
        let brand = extract_brand_from_camera_hint(Some(dev));
        let matches_brand = brand
            .as_deref()
            .is_some_and(|b| trimmed.eq_ignore_ascii_case(b));
        let matches_camera = trimmed.eq_ignore_ascii_case(dev);
        if matches_brand || matches_camera {
            return Some((format!("{} Camera", dev), false));
        }
    }

    // 4. Mobile OS version strings (e.g. "iOS 17.4", "Android 14")
    if let Some(rest) = trimmed.strip_prefix("ios ")
        && rest
            .trim()
            .chars()
            .all(|c| c.is_ascii_digit() || c == '.' || c == ' ')
    {
        let ver = rest.trim();
        let label = device
            .as_deref()
            .map(|dev| format!("{} iOS {}", dev, ver))
            .unwrap_or_else(|| format!("iOS {}", ver));
        return Some((label, false));
    }
    if let Some(rest) = trimmed.strip_prefix("android ")
        && rest
            .trim()
            .chars()
            .all(|c| c.is_ascii_digit() || c == '.' || c == ' ')
    {
        let ver = rest.trim();
        let label = device
            .as_deref()
            .map(|dev| format!("{} Android {}", dev, ver))
            .unwrap_or_else(|| format!("Android {}", ver));
        return Some((label, false));
    }

    // 5. Known photo-editing software (cleaned & grouped)
    let (normalized, version) = if lower.contains("lightroom classic") {
        (
            "Adobe Lightroom Classic".to_string(),
            extract_version_token(&cleaned),
        )
    } else if lower.contains("lightroom") {
        (
            "Adobe Lightroom".to_string(),
            extract_version_token(&cleaned),
        )
    } else if lower.contains("photoshop") {
        (
            "Adobe Photoshop".to_string(),
            extract_version_token(&cleaned),
        )
    } else if lower.contains("camera raw") {
        (
            "Adobe Camera Raw".to_string(),
            extract_version_token(&cleaned),
        )
    } else if lower.contains("capture one") {
        ("Capture One".to_string(), extract_version_token(&cleaned))
    } else if lower.contains("affinity photo") {
        (
            "Affinity Photo".to_string(),
            extract_version_token(&cleaned),
        )
    } else if lower.contains("darktable") {
        ("darktable".to_string(), extract_version_token(&cleaned))
    } else if lower.contains("rawtherapee") {
        ("RawTherapee".to_string(), extract_version_token(&cleaned))
    } else if lower.contains("dxo photolab") {
        ("DxO PhotoLab".to_string(), extract_version_token(&cleaned))
    } else if lower.contains("gimp") {
        ("GIMP".to_string(), extract_version_token(&cleaned))
    } else if lower.contains("apple photos") || lower.starts_with("photos ") {
        ("Apple Photos".to_string(), extract_version_token(&cleaned))
    } else if lower.contains("canva") {
        // Strip per-document Canva renderer/lightspeed IDs (doc=... user=... brand=...)
        ("Canva".to_string(), None)
    } else if lower.contains("windows photo viewer") {
        ("Windows Photo Viewer".to_string(), None)
    } else if lower.contains("picasa") {
        ("Google Picasa".to_string(), None)
    } else if lower.contains("snapseed") {
        ("Snapseed".to_string(), None)
    } else if lower.contains("vsco") {
        ("VSCO".to_string(), None)
    } else if lower.contains("luminar") {
        ("Luminar".to_string(), extract_version_token(&cleaned))
    } else if lower.contains("pixelmator") {
        ("Pixelmator".to_string(), extract_version_token(&cleaned))
    } else if lower.contains("photomator") {
        ("Photomator".to_string(), extract_version_token(&cleaned))
    } else if lower.contains("paint.net") {
        ("Paint.NET".to_string(), None)
    } else {
        (cleaned.clone(), extract_version_token(&cleaned))
    };

    let display = match version {
        Some(v) if !normalized.contains(&v) => format!("{} {}", normalized, v),
        _ => normalized,
    };
    Some((display, true))
}

/// Normalize known photo-editing software names while preserving raw strings and versions.
/// Filters out bare camera/phone firmware strings when used for pure editing-software extraction.
pub fn normalize_software_entry(
    raw: &str,
    source: &str,
    camera_hint: Option<&str>,
) -> Option<SoftwareEntry> {
    let cleaned = sanitize_device_text(raw);
    let (display, is_editor) = format_software_or_firmware_label(&cleaned, camera_hint)?;
    if !is_editor {
        return None;
    }
    let version = extract_version_token(&display);
    let normalized = match &version {
        Some(v) if display.ends_with(&format!(" {}", v)) => {
            display[..display.len() - v.len() - 1].to_string()
        }
        _ => display,
    };
    Some(SoftwareEntry {
        raw: cleaned,
        normalized,
        version,
        source: source.to_string(),
    })
}

fn extract_version_token(s: &str) -> Option<String> {
    s.split_whitespace()
        .find(|tok| {
            let trimmed = tok.trim_matches(|c: char| !c.is_ascii_alphanumeric() && c != '.');
            !trimmed.is_empty()
                && trimmed.chars().next().is_some_and(|c| c.is_ascii_digit())
                && trimmed
                    .chars()
                    .all(|c| c.is_ascii_digit() || c == '.' || c == '_')
        })
        .map(|tok| {
            tok.trim_matches(|c: char| !c.is_ascii_alphanumeric() && c != '.')
                .to_string()
        })
}

fn is_software_not_camera(value: &str) -> bool {
    let lower = value.to_ascii_lowercase();
    lower.contains("photoshop")
        || lower.contains("lightroom")
        || lower.contains("capture one")
        || lower.contains("affinity photo")
        || lower.contains("camera raw")
        || lower.contains("gimp")
}

/// Public entry point for comprehensive read-only metadata extraction.
pub fn extract_rich_metadata(
    path: &Path,
    cancelled: Option<&AtomicBool>,
) -> ExtractedPhotoIntelligence {
    let mut out = ExtractedPhotoIntelligence::default();
    if cancelled.is_some_and(|c| c.load(Ordering::Relaxed)) {
        out.rich.extraction_status = ExtractionStatus::NotInspected;
        return out;
    }

    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_default();
    let is_raw = is_raw_extension(&ext);

    let mut sources: Vec<String> = Vec::new();
    let push_source = |sources: &mut Vec<String>, s: &str| {
        if !sources.iter().any(|existing| existing == s) {
            sources.push(s.to_string());
        }
    };

    // 1. Dimensions via image crate (header-only, never decodes full pixel buffer)
    let raw_dims_from_image = if let Ok((w, h)) = image::image_dimensions(path) {
        out.width = Some(w as i64);
        out.height = Some(h as i64);
        out.dimensions_authoritative = true;
        true
    } else {
        false
    };

    // Candidate fields per source for transparent field-level conflict resolution
    let mut exif_make: Option<String> = None;
    let mut exif_model: Option<String> = None;
    let mut exif_unique_camera_model: Option<String> = None;
    let mut exif_localized_camera_model: Option<String> = None;
    let mut exif_lens_make: Option<String> = None;
    let mut exif_lens_model: Option<String> = None;
    let mut exif_lens_serial: Option<String> = None;
    let mut exif_body_serial: Option<String> = None;
    let mut exif_owner: Option<String> = None;
    let mut exif_software: Option<String> = None;
    let mut exif_taken_at: Option<i64> = None;
    let mut exif_parse_ok = false;
    let mut exif_io_failed = false;

    let mut settings = CameraSettings::default();
    let mut capture_time = CaptureTimeInfo::default();
    let mut technical = TechnicalInfo::default();
    let mut gps: Option<GpsInfo> = None;
    let mut maker_notes: Option<MakerNotesInfo> = None;
    let mut xmp_packet: Option<String> = None;
    let mut iptc_bytes: Option<Vec<u8>> = None;
    let mut icc_bytes: Option<Vec<u8>> = None;
    let mut png_text: BTreeMap<String, String> = BTreeMap::new();
    let mut hdr_evidence: Vec<HdrEvidence> = Vec::new();
    let mut hdr_transfer: Option<String> = None;
    let mut hdr_gain_map_format: Option<String> = None;
    let mut hdr_capture_mode = false;
    let mut hdr_output_encoding = false;
    let mut hdr_has_gain_map = false;
    let mut hdr_verified_by_libultrahdr = false;
    let mut hdr_ultrahdr: Option<crate::ultrahdr::UltraHdrDetails> = None;

    // 2. EXIF / TIFF / MakerNotes extraction via kamadak-exif
    match File::open(path) {
        Ok(file) => {
            let mut reader = BufReader::new(file);
            match exif::Reader::new().read_from_container(&mut reader) {
                Ok(exif) => {
                    exif_parse_ok = true;
                    out.exif_authoritative = true;
                    push_source(&mut sources, if is_raw { "RAW" } else { "EXIF" });
                    if matches!(ext.as_str(), "tif" | "tiff") {
                        push_source(&mut sources, "TIFF");
                    }

                    exif_make = exif
                        .get_field(exif::Tag::Make, exif::In::PRIMARY)
                        .and_then(extract_exif_text)
                        .or_else(|| {
                            exif.fields()
                                .find(|f| f.tag == exif::Tag::Make)
                                .and_then(extract_exif_text)
                        });
                    exif_model = exif
                        .get_field(exif::Tag::Model, exif::In::PRIMARY)
                        .and_then(extract_exif_text)
                        .or_else(|| {
                            exif.fields()
                                .find(|f| f.tag == exif::Tag::Model)
                                .and_then(extract_exif_text)
                        });
                    // DNG / TIFF UniqueCameraModel (0xC614 = 50708) & LocalizedCameraModel (0xC615 = 50709)
                    exif_unique_camera_model = exif
                        .get_field(exif::Tag(exif::Context::Tiff, 50708), exif::In::PRIMARY)
                        .and_then(extract_exif_text)
                        .or_else(|| {
                            exif.fields()
                                .find(|f| f.tag == exif::Tag(exif::Context::Tiff, 50708))
                                .and_then(extract_exif_text)
                        });
                    exif_localized_camera_model = exif
                        .get_field(exif::Tag(exif::Context::Tiff, 50709), exif::In::PRIMARY)
                        .and_then(extract_exif_text)
                        .or_else(|| {
                            exif.fields()
                                .find(|f| f.tag == exif::Tag(exif::Context::Tiff, 50709))
                                .and_then(extract_exif_text)
                        });
                    exif_body_serial = exif
                        .get_field(exif::Tag::BodySerialNumber, exif::In::PRIMARY)
                        .and_then(extract_exif_text);
                    exif_owner = exif
                        .get_field(exif::Tag::CameraOwnerName, exif::In::PRIMARY)
                        .and_then(extract_exif_text);
                    exif_lens_make = exif
                        .get_field(exif::Tag::LensMake, exif::In::PRIMARY)
                        .and_then(extract_exif_text);
                    exif_lens_model = exif
                        .get_field(exif::Tag::LensModel, exif::In::PRIMARY)
                        .and_then(extract_exif_text);
                    exif_lens_serial = exif
                        .get_field(exif::Tag::LensSerialNumber, exif::In::PRIMARY)
                        .and_then(extract_exif_text);
                    exif_software = exif
                        .get_field(exif::Tag::Software, exif::In::PRIMARY)
                        .and_then(extract_exif_text);

                    // Dimensions + orientation
                    if out.width.is_none()
                        && let Some(w) =
                            exif.get_field(exif::Tag::PixelXDimension, exif::In::PRIMARY)
                        && let Some(v) = w.value.get_uint(0)
                    {
                        out.width = Some(v as i64);
                        out.dimensions_authoritative = true;
                    }
                    if out.height.is_none()
                        && let Some(h) =
                            exif.get_field(exif::Tag::PixelYDimension, exif::In::PRIMARY)
                        && let Some(v) = h.value.get_uint(0)
                    {
                        out.height = Some(v as i64);
                        out.dimensions_authoritative = true;
                    }
                    if let Some(orient) = exif.get_field(exif::Tag::Orientation, exif::In::PRIMARY)
                        && let Some(val) = orient.value.get_uint(0)
                    {
                        technical.orientation = Some(val);
                        if raw_dims_from_image && matches!(val, 5..=8) {
                            std::mem::swap(&mut out.width, &mut out.height);
                        }
                    }

                    // Technical EXIF/TIFF fields
                    technical.color_space = exif
                        .get_field(exif::Tag::ColorSpace, exif::In::PRIMARY)
                        .map(|f| f.display_value().to_string());
                    technical.bits_per_sample = exif
                        .get_field(exif::Tag::BitsPerSample, exif::In::PRIMARY)
                        .map(|f| f.display_value().to_string());
                    technical.compression = exif
                        .get_field(exif::Tag::Compression, exif::In::PRIMARY)
                        .map(|f| f.display_value().to_string());
                    technical.x_resolution = exif
                        .get_field(exif::Tag::XResolution, exif::In::PRIMARY)
                        .map(|f| f.display_value().to_string());
                    technical.y_resolution = exif
                        .get_field(exif::Tag::YResolution, exif::In::PRIMARY)
                        .map(|f| f.display_value().to_string());

                    // Capture dates
                    capture_time.date_time_original = exif
                        .get_field(exif::Tag::DateTimeOriginal, exif::In::PRIMARY)
                        .and_then(extract_exif_text);
                    capture_time.date_time_digitized = exif
                        .get_field(exif::Tag::DateTimeDigitized, exif::In::PRIMARY)
                        .and_then(extract_exif_text);
                    capture_time.date_time = exif
                        .get_field(exif::Tag::DateTime, exif::In::PRIMARY)
                        .and_then(extract_exif_text);
                    capture_time.offset_time_original = exif
                        .get_field(exif::Tag::OffsetTimeOriginal, exif::In::PRIMARY)
                        .and_then(extract_exif_text);
                    capture_time.sub_sec_time_original = exif
                        .get_field(exif::Tag::SubSecTimeOriginal, exif::In::PRIMARY)
                        .and_then(extract_exif_text);

                    if let Some(ref dto) = capture_time.date_time_original {
                        exif_taken_at = parse_exif_datetime_with_offset(
                            dto,
                            capture_time.offset_time_original.as_deref(),
                        );
                    }

                    // Exposure & camera settings
                    settings.exposure_time = exif
                        .get_field(exif::Tag::ExposureTime, exif::In::PRIMARY)
                        .map(|f| format!("{} s", f.display_value()));
                    settings.f_number = exif
                        .get_field(exif::Tag::FNumber, exif::In::PRIMARY)
                        .map(|f| f.display_value().to_string());
                    settings.iso = exif
                        .get_field(exif::Tag::PhotographicSensitivity, exif::In::PRIMARY)
                        .and_then(|f| f.value.get_uint(0));
                    settings.focal_length = exif
                        .get_field(exif::Tag::FocalLength, exif::In::PRIMARY)
                        .map(|f| f.display_value().to_string());
                    settings.focal_length_35mm = exif
                        .get_field(exif::Tag::FocalLengthIn35mmFilm, exif::In::PRIMARY)
                        .map(|f| format!("{} mm", f.display_value()));
                    settings.exposure_program = exif
                        .get_field(exif::Tag::ExposureProgram, exif::In::PRIMARY)
                        .map(|f| f.display_value().to_string());
                    settings.exposure_mode = exif
                        .get_field(exif::Tag::ExposureMode, exif::In::PRIMARY)
                        .map(|f| f.display_value().to_string());
                    settings.exposure_bias = exif
                        .get_field(exif::Tag::ExposureBiasValue, exif::In::PRIMARY)
                        .map(|f| f.display_value().to_string());
                    settings.metering_mode = exif
                        .get_field(exif::Tag::MeteringMode, exif::In::PRIMARY)
                        .map(|f| f.display_value().to_string());
                    settings.flash = exif
                        .get_field(exif::Tag::Flash, exif::In::PRIMARY)
                        .map(|f| f.display_value().to_string());
                    settings.white_balance = exif
                        .get_field(exif::Tag::WhiteBalance, exif::In::PRIMARY)
                        .map(|f| f.display_value().to_string());
                    settings.scene_capture_type = exif
                        .get_field(exif::Tag::SceneCaptureType, exif::In::PRIMARY)
                        .map(|f| f.display_value().to_string());
                    settings.digital_zoom_ratio = exif
                        .get_field(exif::Tag::DigitalZoomRatio, exif::In::PRIMARY)
                        .map(|f| f.display_value().to_string());

                    // GPS (validated strictly; never fabricated)
                    gps = extract_gps(&exif);

                    // Native EXIF HDR capture indicator (CustomRendered: 2/3/4 = HDR)
                    if let Some(cr) = exif.get_field(exif::Tag::CustomRendered, exif::In::PRIMARY)
                        && let Some(val) = cr.value.get_uint(0)
                        && matches!(val, 2..=4)
                    {
                        hdr_capture_mode = true;
                        let desc = match val {
                            2 => "HDR (no original saved / Apple)",
                            3 => "HDR (no original saved)",
                            4 => "HDR (original saved)",
                            _ => "HDR",
                        };
                        hdr_evidence.push(HdrEvidence {
                            source: if is_raw { "RAW" } else { "EXIF" }.into(),
                            indicator: format!("EXIF CustomRendered = {}", desc),
                            kind: "capture_mode".into(),
                            raw_value: Some(val.to_string()),
                        });
                    }

                    // MakerNotes header inspection (safe, non-speculative)
                    if let Some(mn) = exif.get_field(exif::Tag::MakerNote, exif::In::PRIMARY)
                        && let exif::Value::Undefined(ref bytes, _) = mn.value
                        && !bytes.is_empty()
                    {
                        push_source(&mut sources, "MakerNotes");
                        let vendor = detect_makernote_vendor(bytes, exif_make.as_deref());
                        inspect_makernote_hdr(
                            bytes,
                            vendor.as_deref(),
                            &mut hdr_capture_mode,
                            &mut hdr_output_encoding,
                            &mut hdr_evidence,
                        );
                        maker_notes = Some(MakerNotesInfo {
                            present: true,
                            vendor,
                            byte_length: bytes.len(),
                        });
                    }

                    // Embedded XMP in TIFF/RAW tag 700 (0x02BC)
                    if let Some(xmp_f) =
                        exif.get_field(exif::Tag(exif::Context::Tiff, 700), exif::In::PRIMARY)
                    {
                        match &xmp_f.value {
                            exif::Value::Byte(b) | exif::Value::Undefined(b, _)
                                if !b.is_empty() =>
                            {
                                let cap = b.len().min(MAX_METADATA_SCAN_BYTES);
                                xmp_packet = Some(String::from_utf8_lossy(&b[..cap]).into_owned());
                            }
                            _ => {}
                        }
                    }

                    // Embedded ICC profile in TIFF tag 34675 (0x8773)
                    if let Some(icc_f) =
                        exif.get_field(exif::Tag(exif::Context::Tiff, 34675), exif::In::PRIMARY)
                    {
                        match &icc_f.value {
                            exif::Value::Byte(b) | exif::Value::Undefined(b, _)
                                if !b.is_empty() =>
                            {
                                icc_bytes = Some(b[..b.len().min(512 * 1024)].to_vec());
                            }
                            _ => {}
                        }
                    }
                }
                Err(exif::Error::NotFound(_)) if raw_dims_from_image => {
                    out.exif_authoritative = true;
                }
                Err(exif::Error::Io(_)) => {
                    exif_io_failed = true;
                    out.rich
                        .warnings
                        .push("I/O error while reading EXIF container".into());
                }
                Err(_) => {
                    // Unsupported container or malformed EXIF; do not mark authoritative
                }
            }
        }
        Err(_) => {
            out.rich.extraction_status = ExtractionStatus::Failed;
            out.rich
                .warnings
                .push("Could not open image file for metadata extraction".into());
            return out;
        }
    }

    if cancelled.is_some_and(|c| c.load(Ordering::Relaxed)) {
        out.rich.extraction_status = ExtractionStatus::Partial;
        return out;
    }

    // 3. Container-specific metadata segments (JPEG APP1/APP2/APP13, PNG chunks, HEIF/RAW XMP & HDR)
    let mut fallback_exif_tiff: Option<Vec<u8>> = None;
    if matches!(ext.as_str(), "jpg" | "jpeg") {
        if let Some(segs) = scan_jpeg_segments(path) {
            if !exif_parse_ok {
                fallback_exif_tiff = segs.exif_tiff;
            }
            if xmp_packet.is_none() {
                xmp_packet = segs.xmp;
            }
            if iptc_bytes.is_none() {
                iptc_bytes = segs.iptc;
            }
            if icc_bytes.is_none() {
                icc_bytes = segs.icc;
            }
            if segs.has_iso_gain_map {
                push_source(&mut sources, "JPEG");
                hdr_has_gain_map = true;
                hdr_output_encoding = true;
                hdr_gain_map_format.get_or_insert_with(|| "ISO 21496-1 Gain Map".into());
                hdr_evidence.push(HdrEvidence {
                    source: "JPEG".into(),
                    indicator: "ISO 21496-1 HDR Gain Map (APP2)".into(),
                    kind: "gain_map".into(),
                    raw_value: Some("urn:iso:std:iso:ts:21496:-1".into()),
                });
            }
        }

        // Authoritative Google libultrahdr verification for JPEG Ultra HDR images
        // (validates primary image, embedded gain-map JPEG even past the 2 MiB prefix,
        // and ISO 21496-1 / XMP gain-map metadata without decompressing pixels).
        if let crate::ultrahdr::UltraHdrProbeOutcome::Verified(details) =
            crate::ultrahdr::probe_ultrahdr_file(path)
        {
            push_source(&mut sources, "libultrahdr");
            hdr_has_gain_map = true;
            hdr_output_encoding = true;
            hdr_verified_by_libultrahdr = true;
            hdr_gain_map_format = Some("Ultra HDR (libultrahdr verified)".into());
            if out.width.is_none() && details.base_width > 0 {
                out.width = Some(details.base_width as i64);
            }
            if out.height.is_none() && details.base_height > 0 {
                out.height = Some(details.base_height as i64);
            }
            hdr_evidence.push(HdrEvidence {
                source: "libultrahdr".into(),
                indicator: format!(
                    "Verified Ultra HDR gain map ({}x{}, +{:.2} EV, ~{} nits)",
                    details.gainmap_width,
                    details.gainmap_height,
                    details.max_boost_stops,
                    details.peak_luminance_nits.round() as u32,
                ),
                kind: "gain_map".into(),
                raw_value: Some(format!(
                    "max_boost={:.2},hdr_capacity_max={:.2}",
                    details.max_content_boost, details.hdr_capacity_max
                )),
            });
            hdr_ultrahdr = Some(details);
        }
    } else if ext == "png" {
        if let Some(png) = scan_png_metadata(path) {
            if !exif_parse_ok && png.exif_tiff.is_some() {
                fallback_exif_tiff = png.exif_tiff;
            }
            if xmp_packet.is_none() {
                xmp_packet = png.xmp;
            }
            if !png.text.is_empty() {
                push_source(&mut sources, "PNG");
                png_text = png.text;
            }
            if let Some((tf_label, raw_tc)) = png.cicp_hdr_transfer {
                push_source(&mut sources, "PNG");
                hdr_output_encoding = true;
                hdr_transfer.get_or_insert_with(|| tf_label.clone());
                hdr_evidence.push(HdrEvidence {
                    source: "PNG".into(),
                    indicator: format!("PNG cICP transfer: {}", tf_label),
                    kind: "transfer_function".into(),
                    raw_value: Some(format!("transfer_characteristics={}", raw_tc)),
                });
            }
        }
    } else {
        if !exif_parse_ok
            && (is_raw || matches!(ext.as_str(), "tif" | "tiff"))
            && let Ok(f) = File::open(path)
        {
            let mut hdr_buf = Vec::new();
            if f.take(256 * 1024).read_to_end(&mut hdr_buf).is_ok()
                && (hdr_buf.starts_with(b"MM\x00\x2A") || hdr_buf.starts_with(b"II\x2A\x00"))
            {
                fallback_exif_tiff = Some(hdr_buf);
            }
        }
        if xmp_packet.is_none() {
            // Bounded XMP packet scan for HEIC/HEIF/WebP/RAW/TIFF
            xmp_packet = scan_bounded_xmp_packet(path);
        }
        if matches!(ext.as_str(), "heic" | "heif" | "cr3" | "avif") {
            let bmff_hdr = scan_isobmff_hdr_indicators(path);
            let container_src = if ext == "cr3" {
                "RAW"
            } else if ext == "avif" {
                "AVIF"
            } else {
                "HEIF"
            };
            if bmff_hdr.transfer.is_some() || bmff_hdr.gain_map_format.is_some() {
                push_source(&mut sources, container_src);
            }
            if let Some((tf_label, raw_tc)) = bmff_hdr.transfer {
                hdr_output_encoding = true;
                hdr_transfer.get_or_insert_with(|| tf_label.clone());
                hdr_evidence.push(HdrEvidence {
                    source: container_src.into(),
                    indicator: format!("{} colr/nclx transfer: {}", container_src, tf_label),
                    kind: "transfer_function".into(),
                    raw_value: Some(format!("transfer_characteristics={}", raw_tc)),
                });
            }
            if let Some(gm_fmt) = bmff_hdr.gain_map_format {
                hdr_has_gain_map = true;
                hdr_output_encoding = true;
                hdr_gain_map_format.get_or_insert_with(|| gm_fmt.clone());
                hdr_evidence.push(HdrEvidence {
                    source: container_src.into(),
                    indicator: format!("{} native HDR Gain Map ({})", container_src, gm_fmt),
                    kind: "gain_map".into(),
                    raw_value: Some(gm_fmt),
                });
            }
        } else if matches!(ext.as_str(), "heic" | "heif") && xmp_packet.is_some() {
            push_source(&mut sources, "HEIF");
        }
    }

    // 3b. Tolerant pure-Rust TIFF/EXIF fallback when strict kamadak-exif fails
    // (e.g. Adobe Lightroom Classic 15.1 exports whose ExifIFD overlaps NextIFD).
    if !exif_parse_ok
        && let Some(ref tiff_bytes) = fallback_exif_tiff
        && let Some(fb) = parse_tolerant_tiff_exif(tiff_bytes)
    {
        exif_parse_ok = true;
        out.exif_authoritative = true;
        push_source(&mut sources, if is_raw { "RAW" } else { "EXIF" });
        if matches!(ext.as_str(), "tif" | "tiff") {
            push_source(&mut sources, "TIFF");
        }
        exif_make = fb.make;
        exif_model = fb.model;
        exif_unique_camera_model = fb.unique_camera_model;
        exif_localized_camera_model = fb.localized_camera_model;
        exif_body_serial = fb.body_serial;
        exif_owner = fb.owner_name;
        exif_lens_make = fb.lens_make;
        exif_lens_model = fb.lens_model;
        exif_lens_serial = fb.lens_serial;
        exif_software = fb.software;
        if out.width.is_none() && fb.pixel_x.is_some() {
            out.width = fb.pixel_x;
            out.dimensions_authoritative = true;
        }
        if out.height.is_none() && fb.pixel_y.is_some() {
            out.height = fb.pixel_y;
            out.dimensions_authoritative = true;
        }
        if let Some(orient) = fb.orientation {
            technical.orientation = Some(orient);
            if raw_dims_from_image && matches!(orient, 5..=8) {
                std::mem::swap(&mut out.width, &mut out.height);
            }
        }
        if technical.color_space.is_none() {
            technical.color_space = fb.color_space;
        }
        if technical.x_resolution.is_none() {
            technical.x_resolution = fb.x_resolution;
        }
        if technical.y_resolution.is_none() {
            technical.y_resolution = fb.y_resolution;
        }
        capture_time.date_time_original = fb.date_time_original;
        capture_time.date_time_digitized = fb.date_time_digitized;
        capture_time.date_time = fb.date_time;
        capture_time.offset_time_original = fb.offset_time_original;
        capture_time.sub_sec_time_original = fb.sub_sec_time_original;
        if let Some(ref dto) = capture_time.date_time_original {
            exif_taken_at = parse_exif_datetime_with_offset(
                dto,
                capture_time.offset_time_original.as_deref(),
            );
        }
        settings = fb.settings;
        if gps.is_none() {
            gps = fb.gps;
        }
        if let Some(cr) = fb.custom_rendered
            && matches!(cr, 2..=4)
        {
            hdr_capture_mode = true;
            hdr_evidence.push(HdrEvidence {
                source: if is_raw { "RAW" } else { "EXIF" }.into(),
                indicator: "EXIF CustomRendered = HDR".into(),
                kind: "capture_mode".into(),
                raw_value: Some(cr.to_string()),
            });
        }
        if let Some(mn_bytes) = fb.maker_note
            && !mn_bytes.is_empty()
        {
            push_source(&mut sources, "MakerNotes");
            let vendor = detect_makernote_vendor(&mn_bytes, exif_make.as_deref());
            inspect_makernote_hdr(
                &mn_bytes,
                vendor.as_deref(),
                &mut hdr_capture_mode,
                &mut hdr_output_encoding,
                &mut hdr_evidence,
            );
            maker_notes = Some(MakerNotesInfo {
                present: true,
                vendor,
                byte_length: mn_bytes.len(),
            });
        }
        if xmp_packet.is_none() {
            xmp_packet = fb.xmp_packet;
        }
        if icc_bytes.is_none() {
            icc_bytes = fb.icc_bytes;
        }
    }

    // 4. RAW container vs embedded JPEG preview distinction
    let mut raw_preview_make: Option<String> = None;
    let mut raw_preview_model: Option<String> = None;
    let mut raw_info: Option<RawContainerInfo> = None;
    if is_raw {
        let mut info = RawContainerInfo {
            format: ext.to_ascii_uppercase(),
            container_exif_found: exif_parse_ok,
            embedded_preview_inspected: false,
            embedded_preview_camera: None,
        };
        if let Some((pmake, pmodel)) = inspect_raw_embedded_preview_camera(path) {
            info.embedded_preview_inspected = true;
            if let Some(ref m) = pmodel {
                info.embedded_preview_camera = Some(normalize_camera_model(pmake.as_deref(), m));
            }
            raw_preview_make = pmake;
            raw_preview_model = pmodel;
        }
        raw_info = Some(info);
    }

    // 5. Parse XMP if found
    let mut xmp_camera_aliases: Vec<CameraAliasCandidate> = Vec::new();
    let mut xmp_lens: Option<String> = None;
    let mut xmp_software: Option<String> = None;
    let mut xmp_creator_tool: Option<String> = None;
    let mut parsed_xmp: Option<XmpInfo> = None;

    if let Some(ref xml) = xmp_packet {
        let parsed = parse_xmp_packet(xml);
        if parsed.has_any_data {
            push_source(&mut sources, "XMP");
            xmp_camera_aliases = parsed.camera_aliases;
            xmp_lens = parsed.lens;
            xmp_software = parsed.software;
            xmp_creator_tool = parsed.info.creator_tool.clone();
            if capture_time.xmp_create_date.is_none() {
                capture_time.xmp_create_date = parsed.create_date;
            }
            if capture_time.xmp_modify_date.is_none() {
                capture_time.xmp_modify_date = parsed.modify_date;
            }
            parsed_xmp = Some(parsed.info);
        }
        inspect_xmp_hdr(
            xml,
            &mut hdr_has_gain_map,
            &mut hdr_output_encoding,
            &mut hdr_capture_mode,
            &mut hdr_gain_map_format,
            &mut hdr_evidence,
        );
        if !hdr_evidence.is_empty() && hdr_evidence.iter().any(|e| e.source == "XMP") {
            push_source(&mut sources, "XMP");
        }
    }

    // 6. Parse IPTC-IIM if found
    let parsed_iptc = iptc_bytes.as_deref().and_then(|bytes| {
        let info = parse_iptc_iim(bytes);
        if has_any_iptc(&info) {
            push_source(&mut sources, "IPTC");
            Some(info)
        } else {
            None
        }
    });

    // 7. Parse ICC profile description & explicit PQ/HLG transfer characteristics
    if let Some(ref bytes) = icc_bytes {
        if let Some(desc) = parse_icc_description(bytes) {
            push_source(&mut sources, "ICC");
            if let Some(tf) = detect_icc_hdr_transfer(bytes, Some(&desc)) {
                hdr_output_encoding = true;
                hdr_transfer.get_or_insert_with(|| tf.clone());
                hdr_evidence.push(HdrEvidence {
                    source: "ICC".into(),
                    indicator: format!("ICC HDR transfer: {}", tf),
                    kind: "transfer_function".into(),
                    raw_value: Some(desc.clone()),
                });
            }
            technical.icc_profile = Some(desc);
        } else if let Some(tf) = detect_icc_hdr_transfer(bytes, None) {
            push_source(&mut sources, "ICC");
            hdr_output_encoding = true;
            hdr_transfer.get_or_insert_with(|| tf.clone());
            hdr_evidence.push(HdrEvidence {
                source: "ICC".into(),
                indicator: format!("ICC cicp HDR transfer: {}", tf),
                kind: "transfer_function".into(),
                raw_value: Some(tf),
            });
        }
    }

    // 8. Dimensions fallback via Windows WIC (for HEIC/RAW when image crate couldn't read)
    if out.width.is_none() || out.height.is_none() {
        #[cfg(windows)]
        if let Some((w, h)) = crate::thumbnails::wic_image_dimensions(path) {
            out.width.get_or_insert(w as i64);
            out.height.get_or_insert(h as i64);
            out.dimensions_authoritative = true;
        }
    }

    // 9. Field-level Capture Device alias resolution with provenance & conflict tracking
    let mut provenance: Vec<FieldProvenance> = Vec::new();
    let exif_source_label = if is_raw { "RAW" } else { "EXIF" };

    // Collect camera manufacturer & model candidates across all supported sources & aliases
    // in priority order: EXIF/RAW -> DNG UniqueCameraModel -> XMP -> PNG text -> RAW preview
    let mut camera_candidates: Vec<CameraAliasCandidate> = Vec::new();
    if let Some(ref v) = exif_make {
        camera_candidates.push(CameraAliasCandidate {
            source: exif_source_label.into(),
            raw_field_name: "Make".into(),
            value: v.clone(),
        });
    }
    if let Some(ref v) = exif_model {
        camera_candidates.push(CameraAliasCandidate {
            source: exif_source_label.into(),
            raw_field_name: "Model".into(),
            value: v.clone(),
        });
    }
    if let Some(ref v) = exif_unique_camera_model {
        camera_candidates.push(CameraAliasCandidate {
            source: exif_source_label.into(),
            raw_field_name: "UniqueCameraModel".into(),
            value: v.clone(),
        });
    }
    if let Some(ref v) = exif_localized_camera_model {
        camera_candidates.push(CameraAliasCandidate {
            source: exif_source_label.into(),
            raw_field_name: "LocalizedCameraModel".into(),
            value: v.clone(),
        });
    }
    camera_candidates.extend(xmp_camera_aliases);
    for (k, v) in &png_text {
        if classify_camera_alias(k).is_some() {
            camera_candidates.push(CameraAliasCandidate {
                source: "PNG".into(),
                raw_field_name: k.clone(),
                value: v.clone(),
            });
        }
    }
    if let Some(ref v) = raw_preview_make {
        camera_candidates.push(CameraAliasCandidate {
            source: "RAW_PREVIEW".into(),
            raw_field_name: "Make".into(),
            value: v.clone(),
        });
    }
    if let Some(ref v) = raw_preview_model {
        camera_candidates.push(CameraAliasCandidate {
            source: "RAW_PREVIEW".into(),
            raw_field_name: "Model".into(),
            value: v.clone(),
        });
    }

    let capture_device = resolve_camera_from_aliases(
        &camera_candidates,
        exif_body_serial,
        exif_owner,
        &mut provenance,
    );
    if let Some(ref dev) = capture_device {
        out.camera = dev.display_name.clone();
    }

    // Resolve Lens (priority: EXIF/RAW -> XMP)
    let lens_candidates: Vec<(&str, &str, &str)> = [
        exif_lens_model
            .as_deref()
            .map(|v| (exif_source_label, "LensModel", v)),
        xmp_lens.as_deref().map(|v| ("XMP", "aux:Lens", v)),
    ]
    .into_iter()
    .flatten()
    .collect();
    let resolved_lens = resolve_field_with_provenance(
        "lensModel",
        &lens_candidates,
        sanitize_device_text,
        &mut provenance,
    );
    let lens_info = resolved_lens.map(|(_, norm, src)| {
        out.lens = Some(norm.clone());
        LensInfo {
            make: exif_lens_make,
            model: Some(norm),
            serial: exif_lens_serial,
            source: Some(src),
        }
    });

    // 10. Editing Software identification (strictly independent of Capture Device)
    let camera_hint = out.camera.as_deref().or_else(|| {
        capture_device
            .as_ref()
            .and_then(|d| d.normalized_manufacturer.as_deref())
    });
    let mut editing_software: Vec<SoftwareEntry> = Vec::new();
    let mut push_sw = |raw: Option<&str>, src: &str| {
        if let Some(r) = raw
            && let Some(entry) = normalize_software_entry(r, src, camera_hint)
            && !editing_software
                .iter()
                .any(|e| e.raw.eq_ignore_ascii_case(&entry.raw) && e.source == entry.source)
        {
            editing_software.push(entry);
        }
    };
    push_sw(xmp_creator_tool.as_deref(), "XMP");
    push_sw(exif_software.as_deref(), exif_source_label);
    push_sw(xmp_software.as_deref(), "XMP");
    if let Some(png_sw) = png_text.get("Software") {
        push_sw(Some(png_sw.as_str()), "PNG");
    }

    if let Some(primary_sw) = editing_software.first() {
        out.editing_software = Some(match &primary_sw.version {
            Some(v) if !primary_sw.normalized.contains(v) => {
                format!("{} {}", primary_sw.normalized, v)
            }
            _ => primary_sw.normalized.clone(),
        });
    }

    // Resolve capture timestamp (EXIF DateTimeOriginal -> XMP CreateDate)
    out.taken_at = exif_taken_at.or_else(|| {
        capture_time
            .xmp_create_date
            .as_deref()
            .and_then(parse_iso_or_exif_datetime)
    });

    // 11. Finalize native HDR classification (strictly independent of Editing Software;
    // never guesses from bit depth or wide color gamut alone).
    let hdr_status = if hdr_output_encoding {
        HdrStatus::Hdr
    } else if hdr_capture_mode {
        HdrStatus::HdrCaptureSdrOutput
    } else {
        HdrStatus::Unknown
    };
    let hdr = Some(HdrInfo {
        status: hdr_status,
        is_hdr: hdr_status == HdrStatus::Hdr,
        hdr_capture_mode,
        hdr_output_encoding,
        has_gain_map: hdr_has_gain_map,
        verified_by_libultrahdr: hdr_verified_by_libultrahdr,
        transfer_function: hdr_transfer,
        gain_map_format: hdr_gain_map_format,
        ultrahdr: hdr_ultrahdr,
        evidence: hdr_evidence,
    });

    // 12. Determine overall ExtractionStatus
    let extraction_status = if exif_io_failed && sources.is_empty() {
        ExtractionStatus::Failed
    } else if !sources.is_empty() && !exif_io_failed {
        ExtractionStatus::Complete
    } else if !sources.is_empty() && exif_io_failed {
        ExtractionStatus::Partial
    } else if out.exif_authoritative || out.dimensions_authoritative {
        ExtractionStatus::Complete
    } else {
        ExtractionStatus::Unsupported
    };

    out.rich = RichPhotoMetadata {
        extraction_status,
        sources,
        capture_device,
        lens_info,
        editing_software,
        hdr,
        camera_settings: has_any_settings(&settings).then_some(settings),
        capture_time: has_any_time(&capture_time).then_some(capture_time),
        gps,
        technical: has_any_technical(&technical).then_some(technical),
        iptc: parsed_iptc,
        xmp: parsed_xmp,
        raw_info,
        maker_notes,
        png_text,
        provenance,
        warnings: out.rich.warnings,
    };

    out
}

fn resolve_field_with_provenance<F>(
    field_name: &str,
    candidates: &[(&str, &str, &str)],
    normalize: F,
    provenance: &mut Vec<FieldProvenance>,
) -> Option<(String, String, String)>
where
    F: Fn(&str) -> String,
{
    let (primary_src, primary_tag, primary_raw) = *candidates.first()?;
    let primary_norm = normalize(primary_raw);
    if primary_norm.is_empty() {
        return None;
    }

    let mut alternates: Vec<AlternateValue> = Vec::new();
    let mut has_conflict = false;
    for &(src, tag, raw) in candidates.iter().skip(1) {
        let norm = normalize(raw);
        if norm.is_empty() {
            continue;
        }
        if !norm.eq_ignore_ascii_case(&primary_norm)
            && !alternates
                .iter()
                .any(|a| a.source == src && a.value.eq_ignore_ascii_case(raw))
        {
            has_conflict = true;
            alternates.push(AlternateValue {
                source: src.to_string(),
                field_name: Some(tag.to_string()),
                value: raw.to_string(),
            });
        }
    }

    let state = if has_conflict {
        "resolved"
    } else if primary_norm != primary_raw {
        "normalized"
    } else {
        "direct"
    };
    let reason = if has_conflict {
        format!(
            "Selected {} ({}) over {} conflicting source(s) by field priority",
            primary_src,
            primary_tag,
            alternates.len()
        )
    } else {
        format!("Extracted from {} ({})", primary_src, primary_tag)
    };

    provenance.push(FieldProvenance {
        field: field_name.to_string(),
        selected_value: primary_norm.clone(),
        raw_value: primary_raw.to_string(),
        raw_field_name: Some(primary_tag.to_string()),
        source: primary_src.to_string(),
        state: state.to_string(),
        resolution_reason: reason,
        alternates,
    });

    Some((
        primary_raw.to_string(),
        primary_norm,
        primary_src.to_string(),
    ))
}

fn extract_exif_text(field: &exif::Field) -> Option<String> {
    match &field.value {
        exif::Value::Ascii(slices) => {
            for raw in slices {
                let upto_nul = raw.split(|&b| b == 0).next().unwrap_or(raw);
                let decoded = String::from_utf8_lossy(upto_nul);
                let cleaned = sanitize_device_text(&decoded);
                if !cleaned.is_empty() {
                    return Some(cleaned);
                }
            }
            None
        }
        _ => {
            let cleaned = sanitize_device_text(&field.display_value().to_string());
            if cleaned.is_empty() {
                None
            } else {
                Some(cleaned)
            }
        }
    }
}

fn detect_makernote_vendor(bytes: &[u8], make_hint: Option<&str>) -> Option<String> {
    if bytes.starts_with(b"Nikon") {
        return Some("Nikon".into());
    }
    if bytes.starts_with(b"SONY") {
        return Some("Sony".into());
    }
    if bytes.starts_with(b"FUJIFILM") {
        return Some("Fujifilm".into());
    }
    if bytes.starts_with(b"OLYMP") || bytes.starts_with(b"OM SYSTEM") {
        return Some("Olympus / OM System".into());
    }
    if bytes.starts_with(b"Panasonic") {
        return Some("Panasonic".into());
    }
    if bytes.starts_with(b"Apple iOS") {
        return Some("Apple".into());
    }
    if bytes.starts_with(b"AOC\0") || bytes.starts_with(b"PENTAX") {
        return Some("Pentax / Ricoh".into());
    }
    if bytes.starts_with(b"LEICA") {
        return Some("Leica".into());
    }
    make_hint.map(normalize_manufacturer)
}

fn extract_gps(exif: &exif::Exif) -> Option<GpsInfo> {
    let lat_f = exif.get_field(exif::Tag::GPSLatitude, exif::In::PRIMARY)?;
    let lon_f = exif.get_field(exif::Tag::GPSLongitude, exif::In::PRIMARY)?;
    let lat_ref = exif
        .get_field(exif::Tag::GPSLatitudeRef, exif::In::PRIMARY)
        .and_then(extract_exif_text)
        .unwrap_or_else(|| "N".into());
    let lon_ref = exif
        .get_field(exif::Tag::GPSLongitudeRef, exif::In::PRIMARY)
        .and_then(extract_exif_text)
        .unwrap_or_else(|| "E".into());

    let mut lat = parse_gps_dms(&lat_f.value)?;
    let mut lon = parse_gps_dms(&lon_f.value)?;
    if lat_ref.eq_ignore_ascii_case("S") {
        lat = -lat;
    }
    if lon_ref.eq_ignore_ascii_case("W") {
        lon = -lon;
    }
    if !lat.is_finite()
        || !lon.is_finite()
        || !(-90.0..=90.0).contains(&lat)
        || !(-180.0..=180.0).contains(&lon)
    {
        return None;
    }
    // Reject invalid (0.0, 0.0) null-island placeholders when status is void
    if let Some(status) = exif
        .get_field(exif::Tag::GPSStatus, exif::In::PRIMARY)
        .and_then(extract_exif_text)
        && status.eq_ignore_ascii_case("V")
    {
        return None;
    }

    let altitude_meters = exif
        .get_field(exif::Tag::GPSAltitude, exif::In::PRIMARY)
        .and_then(|f| match &f.value {
            exif::Value::Rational(v) if !v.is_empty() && v[0].denom != 0 => {
                let mut alt = v[0].num as f64 / v[0].denom as f64;
                if let Some(aref) = exif.get_field(exif::Tag::GPSAltitudeRef, exif::In::PRIMARY)
                    && aref.value.get_uint(0) == Some(1)
                {
                    alt = -alt;
                }
                alt.is_finite().then_some((alt * 10.0).round() / 10.0)
            }
            _ => None,
        });

    Some(GpsInfo {
        latitude: (lat * 1_000_000.0).round() / 1_000_000.0,
        longitude: (lon * 1_000_000.0).round() / 1_000_000.0,
        altitude_meters,
        date_stamp: exif
            .get_field(exif::Tag::GPSDateStamp, exif::In::PRIMARY)
            .and_then(extract_exif_text),
        processing_method: exif
            .get_field(exif::Tag::GPSProcessingMethod, exif::In::PRIMARY)
            .and_then(extract_exif_text),
    })
}

fn parse_gps_dms(val: &exif::Value) -> Option<f64> {
    if let exif::Value::Rational(rats) = val
        && rats.len() >= 3
        && rats[0].denom != 0
        && rats[1].denom != 0
        && rats[2].denom != 0
    {
        let deg = rats[0].num as f64 / rats[0].denom as f64;
        let min = rats[1].num as f64 / rats[1].denom as f64;
        let sec = rats[2].num as f64 / rats[2].denom as f64;
        let dd = deg + min / 60.0 + sec / 3600.0;
        if dd.is_finite() {
            return Some(dd);
        }
    }
    None
}

struct JpegSegments {
    exif_tiff: Option<Vec<u8>>,
    xmp: Option<String>,
    iptc: Option<Vec<u8>>,
    icc: Option<Vec<u8>>,
    has_iso_gain_map: bool,
}

fn scan_jpeg_segments(path: &Path) -> Option<JpegSegments> {
    let file = File::open(path).ok()?;
    let mut buf = Vec::new();
    file.take(MAX_METADATA_SCAN_BYTES as u64)
        .read_to_end(&mut buf)
        .ok()?;
    if buf.len() < 4 || buf[0] != 0xFF || buf[1] != 0xD8 {
        return None;
    }

    let mut exif_tiff: Option<Vec<u8>> = None;
    let mut xmp: Option<String> = None;
    let mut ext_xmp_parts: Vec<String> = Vec::new();
    let mut iptc: Option<Vec<u8>> = None;
    let mut icc_chunks: Vec<(u8, Vec<u8>)> = Vec::new();
    let mut has_iso_gain_map = false;
    let mut has_mpf = false;
    let mut pos = 2usize;

    while pos + 4 <= buf.len() {
        if buf[pos] != 0xFF {
            break;
        }
        while pos < buf.len() && buf[pos] == 0xFF {
            pos += 1;
        }
        if pos >= buf.len() {
            break;
        }
        let marker = buf[pos];
        pos += 1;
        if marker == 0xDA || marker == 0xD9 {
            break; // Start of Scan or EOI
        }
        if pos + 2 > buf.len() {
            break;
        }
        let seg_len = u16::from_be_bytes([buf[pos], buf[pos + 1]]) as usize;
        if seg_len < 2 || pos + seg_len > buf.len() {
            break;
        }
        let payload = &buf[pos + 2..pos + seg_len];
        pos += seg_len;

        match marker {
            // APP1: EXIF, standard XMP, or Extended XMP
            0xE1 => {
                const EXIF_HDR: &[u8] = b"Exif\0\0";
                const XMP_HDR: &[u8] = b"http://ns.adobe.com/xap/1.0/\0";
                const EXT_XMP_HDR: &[u8] = b"http://ns.adobe.com/xmp/extension/\0";
                if exif_tiff.is_none() && payload.starts_with(EXIF_HDR) && payload.len() > 14 {
                    exif_tiff = Some(payload[EXIF_HDR.len()..].to_vec());
                } else if xmp.is_none() && payload.starts_with(XMP_HDR) {
                    xmp = Some(String::from_utf8_lossy(&payload[XMP_HDR.len()..]).into_owned());
                } else if payload.starts_with(EXT_XMP_HDR)
                    && payload.len() > EXT_XMP_HDR.len() + 40
                    && ext_xmp_parts.len() < 16
                {
                    // Extended XMP layout: header + 32-byte GUID + 4-byte total len + 4-byte offset + XML
                    let body = &payload[EXT_XMP_HDR.len() + 40..];
                    ext_xmp_parts.push(String::from_utf8_lossy(body).into_owned());
                }
            }
            // APP2: ICC_PROFILE, ISO 21496-1 HDR Gain Map, or MPF (Multi-Picture Format)
            0xE2 => {
                const ICC_HDR: &[u8] = b"ICC_PROFILE\0";
                const ISO_GM_HDR: &[u8] = b"urn:iso:std:iso:ts:21496:-1";
                const MPF_HDR: &[u8] = b"MPF\0";
                if payload.len() > ICC_HDR.len() + 2 && payload.starts_with(ICC_HDR) {
                    let seq = payload[ICC_HDR.len()];
                    icc_chunks.push((seq, payload[ICC_HDR.len() + 2..].to_vec()));
                } else if payload.starts_with(ISO_GM_HDR) {
                    has_iso_gain_map = true;
                } else if payload.starts_with(MPF_HDR) {
                    has_mpf = true;
                }
            }
            // APP13: Photoshop 3.0 -> 8BIM 0x0404 IPTC-IIM
            0xED => {
                const PS_HDR: &[u8] = b"Photoshop 3.0\0";
                if iptc.is_none()
                    && payload.starts_with(PS_HDR)
                    && let Some(block) = extract_8bim_iptc(&payload[PS_HDR.len()..])
                {
                    iptc = Some(block);
                }
            }
            _ => {}
        }
    }

    if !ext_xmp_parts.is_empty() {
        let mut combined_xmp = xmp.unwrap_or_default();
        for part in ext_xmp_parts {
            if combined_xmp.len() + part.len() <= MAX_METADATA_SCAN_BYTES {
                combined_xmp.push_str(&part);
            }
        }
        xmp = (!combined_xmp.is_empty()).then_some(combined_xmp);
    }

    // 4.2.3: When APP2 MPF is present, scan bounded trailing bytes after SOS for
    // secondary gain-map JPEG headers (`urn:iso:std:iso:ts:21496:-1` or `hdrgm`).
    if has_mpf && !has_iso_gain_map && pos < buf.len() {
        let tail = &buf[pos..];
        if let Some(sec_rel) = find_bytes(tail, b"\xFF\xD8\xFF") {
            let sec = &tail[sec_rel..];
            if find_bytes(sec, b"urn:iso:std:iso:ts:21496:-1").is_some()
                || find_bytes(sec, b"http://ns.adobe.com/hdr-gain-map/1.0/").is_some()
                || find_bytes(sec, b"hdrgm:Version").is_some()
            {
                has_iso_gain_map = true;
            }
        }
    }

    let icc = if !icc_chunks.is_empty() {
        icc_chunks.sort_by_key(|(seq, _)| *seq);
        let mut combined = Vec::new();
        for (_, chunk) in icc_chunks {
            if combined.len() + chunk.len() <= 512 * 1024 {
                combined.extend_from_slice(&chunk);
            }
        }
        (!combined.is_empty()).then_some(combined)
    } else {
        None
    };

    Some(JpegSegments {
        exif_tiff,
        xmp,
        iptc,
        icc,
        has_iso_gain_map,
    })
}

#[derive(Default)]
struct TolerantExifResult {
    make: Option<String>,
    model: Option<String>,
    unique_camera_model: Option<String>,
    localized_camera_model: Option<String>,
    software: Option<String>,
    body_serial: Option<String>,
    owner_name: Option<String>,
    lens_make: Option<String>,
    lens_model: Option<String>,
    lens_serial: Option<String>,
    pixel_x: Option<i64>,
    pixel_y: Option<i64>,
    orientation: Option<u32>,
    color_space: Option<String>,
    x_resolution: Option<String>,
    y_resolution: Option<String>,
    date_time_original: Option<String>,
    date_time_digitized: Option<String>,
    date_time: Option<String>,
    offset_time_original: Option<String>,
    sub_sec_time_original: Option<String>,
    custom_rendered: Option<u32>,
    maker_note: Option<Vec<u8>>,
    xmp_packet: Option<String>,
    icc_bytes: Option<Vec<u8>>,
    settings: CameraSettings,
    gps: Option<GpsInfo>,
}

/// Tolerant pure-Rust TIFF/EXIF IFD parser used as a fallback when strict
/// `kamadak-exif` rejects real-world exports (such as Adobe Lightroom Classic
/// 15.1 JPEGs where ExifIFD omits/overlaps its trailing 4-byte NextIFD field).
fn parse_tolerant_tiff_exif(tiff: &[u8]) -> Option<TolerantExifResult> {
    if tiff.len() < 14 {
        return None;
    }
    let big_endian = if &tiff[0..2] == b"MM" {
        true
    } else if &tiff[0..2] == b"II" {
        false
    } else {
        return None;
    };

    let r16 = |off: usize| -> Option<u16> {
        let s = tiff.get(off..off + 2)?;
        Some(if big_endian {
            u16::from_be_bytes([s[0], s[1]])
        } else {
            u16::from_le_bytes([s[0], s[1]])
        })
    };
    let r32 = |off: usize| -> Option<u32> {
        let s = tiff.get(off..off + 4)?;
        Some(if big_endian {
            u32::from_be_bytes([s[0], s[1], s[2], s[3]])
        } else {
            u32::from_le_bytes([s[0], s[1], s[2], s[3]])
        })
    };

    if r16(2)? != 0x002A {
        return None;
    }
    let ifd0_off = r32(4)? as usize;

    let read_ascii = |entry_off: usize, count: usize| -> Option<String> {
        if count == 0 || count > 4096 {
            return None;
        }
        let raw = if count <= 4 {
            tiff.get(entry_off + 8..entry_off + 8 + count)?
        } else {
            let val_off = r32(entry_off + 8)? as usize;
            tiff.get(val_off..val_off.checked_add(count)?)?
        };
        let upto_nul = raw.split(|&b| b == 0).next().unwrap_or(raw);
        let s = sanitize_device_text(&String::from_utf8_lossy(upto_nul));
        (!s.is_empty()).then_some(s)
    };

    let read_u32_val = |entry_off: usize, typ: u16| -> Option<u32> {
        match typ {
            3 => r16(entry_off + 8).map(|v| v as u32), // SHORT
            4 => r32(entry_off + 8),                   // LONG
            _ => None,
        }
    };

    let read_rational = |entry_off: usize, signed: bool| -> Option<(i64, i64)> {
        let val_off = r32(entry_off + 8)? as usize;
        let num = r32(val_off)?;
        let den = r32(val_off + 4)?;
        if den == 0 {
            return None;
        }
        if signed {
            Some((num as i32 as i64, den as i32 as i64))
        } else {
            Some((num as i64, den as i64))
        }
    };

    let mut res = TolerantExifResult::default();
    let mut exif_ifd_off: Option<usize> = None;
    let mut gps_ifd_off: Option<usize> = None;
    let mut parsed_any = false;

    // 1. Walk IFD0
    if let Some(cnt) = r16(ifd0_off) {
        let max_entries = (cnt as usize).min(256);
        for i in 0..max_entries {
            let off = ifd0_off + 2 + i * 12;
            if off + 12 > tiff.len() {
                break;
            }
            let Some(tag) = r16(off) else { break };
            let Some(typ) = r16(off + 2) else { break };
            let Some(count) = r32(off + 4).map(|v| v as usize) else {
                break;
            };
            parsed_any = true;
            match tag {
                0x010F => res.make = read_ascii(off, count),
                0x0110 => res.model = read_ascii(off, count),
                0x0112 => res.orientation = read_u32_val(off, typ),
                0x011A => {
                    if let Some((n, d)) = read_rational(off, false) {
                        res.x_resolution = Some(format!("{}", n / d));
                    }
                }
                0x011B => {
                    if let Some((n, d)) = read_rational(off, false) {
                        res.y_resolution = Some(format!("{}", n / d));
                    }
                }
                0x0131 => res.software = read_ascii(off, count),
                0x0132 => res.date_time = read_ascii(off, count),
                0x02BC if count > 0 && count <= MAX_METADATA_SCAN_BYTES => {
                    if let Some(val_off) = r32(off + 8).map(|v| v as usize)
                        && let Some(slice) = tiff.get(val_off..val_off.saturating_add(count))
                    {
                        res.xmp_packet = Some(String::from_utf8_lossy(slice).into_owned());
                    }
                }
                0x8769 => exif_ifd_off = read_u32_val(off, typ).map(|v| v as usize),
                0x8825 => gps_ifd_off = read_u32_val(off, typ).map(|v| v as usize),
                0x8773 if count > 0 && count <= 512 * 1024 => {
                    if let Some(val_off) = r32(off + 8).map(|v| v as usize)
                        && let Some(slice) = tiff.get(val_off..val_off.saturating_add(count))
                    {
                        res.icc_bytes = Some(slice.to_vec());
                    }
                }
                0xC614 => res.unique_camera_model = read_ascii(off, count),
                0xC615 => res.localized_camera_model = read_ascii(off, count),
                _ => {}
            }
        }
    }

    // 2. Walk ExifIFD (intentionally never following NextIFD)
    if let Some(eoff) = exif_ifd_off
        && let Some(cnt) = r16(eoff)
    {
        let max_entries = (cnt as usize).min(256);
        for i in 0..max_entries {
            let off = eoff + 2 + i * 12;
            if off + 12 > tiff.len() {
                break;
            }
            let Some(tag) = r16(off) else { break };
            let Some(typ) = r16(off + 2) else { break };
            let Some(count) = r32(off + 4).map(|v| v as usize) else {
                break;
            };
            match tag {
                0x829A => {
                    if let Some((n, d)) = read_rational(off, false) {
                        let s = if n > 0 && d > n && d % n == 0 {
                            format!("1/{} s", d / n)
                        } else if d == 1 {
                            format!("{} s", n)
                        } else if n < d {
                            format!("{}/{} s", n, d)
                        } else {
                            format!("{:.2} s", n as f64 / d as f64)
                        };
                        res.settings.exposure_time = Some(s);
                    }
                }
                0x829D => {
                    if let Some((n, d)) = read_rational(off, false) {
                        let val = n as f64 / d as f64;
                        let formatted = if (val.fract()).abs() < 0.05 {
                            format!("f/{:.0}", val)
                        } else {
                            format!("f/{:.1}", val)
                        };
                        res.settings.f_number = Some(formatted);
                    }
                }
                0x8822 => {
                    res.settings.exposure_program = read_u32_val(off, typ).map(|v| {
                        match v {
                            1 => "Manual",
                            2 => "Normal program",
                            3 => "Aperture priority",
                            4 => "Shutter priority",
                            5 => "Creative program",
                            6 => "Action program",
                            7 => "Portrait mode",
                            8 => "Landscape mode",
                            _ => "Not defined",
                        }
                        .into()
                    });
                }
                0x8827 => res.settings.iso = read_u32_val(off, typ),
                0x9003 => res.date_time_original = read_ascii(off, count),
                0x9004 => res.date_time_digitized = read_ascii(off, count),
                0x9011 => res.offset_time_original = read_ascii(off, count),
                0x9204 => {
                    if let Some((n, d)) = read_rational(off, true) {
                        let ev = n as f64 / d as f64;
                        res.settings.exposure_bias = Some(if ev.abs() < 0.01 {
                            "0 EV".into()
                        } else {
                            format!("{:+.1} EV", ev)
                        });
                    }
                }
                0x9207 => {
                    res.settings.metering_mode = read_u32_val(off, typ).map(|v| {
                        match v {
                            1 => "Average",
                            2 => "Center-weighted average",
                            3 => "Spot",
                            4 => "Multi-spot",
                            5 => "Pattern",
                            6 => "Partial",
                            _ => "Unknown",
                        }
                        .into()
                    });
                }
                0x9209 => {
                    res.settings.flash = read_u32_val(off, typ).map(|v| {
                        if (v & 1) != 0 {
                            "Flash fired".into()
                        } else {
                            "No flash".into()
                        }
                    });
                }
                0x920A => {
                    if let Some((n, d)) = read_rational(off, false) {
                        let mm = n as f64 / d as f64;
                        res.settings.focal_length = Some(if (mm.fract()).abs() < 0.05 {
                            format!("{:.0} mm", mm)
                        } else {
                            format!("{:.1} mm", mm)
                        });
                    }
                }
                0x927C if count > 0 && count <= 512 * 1024 => {
                    if let Some(val_off) = r32(off + 8).map(|v| v as usize)
                        && let Some(slice) = tiff.get(val_off..val_off.saturating_add(count))
                    {
                        res.maker_note = Some(slice.to_vec());
                    }
                }
                0x9291 => res.sub_sec_time_original = read_ascii(off, count),
                0xA001 => {
                    res.color_space = read_u32_val(off, typ).map(|v| match v {
                        1 => "sRGB".into(),
                        0xFFFF => "Uncalibrated".into(),
                        _ => format!("{}", v),
                    });
                }
                0xA002 => res.pixel_x = read_u32_val(off, typ).map(|v| v as i64),
                0xA003 => res.pixel_y = read_u32_val(off, typ).map(|v| v as i64),
                0xA401 => res.custom_rendered = read_u32_val(off, typ),
                0xA402 => {
                    res.settings.exposure_mode = read_u32_val(off, typ).map(|v| {
                        match v {
                            0 => "Auto exposure",
                            1 => "Manual exposure",
                            2 => "Auto bracket",
                            _ => "Unknown",
                        }
                        .into()
                    });
                }
                0xA403 => {
                    res.settings.white_balance = read_u32_val(off, typ).map(|v| {
                        match v {
                            0 => "Auto white balance",
                            1 => "Manual white balance",
                            _ => "Unknown",
                        }
                        .into()
                    });
                }
                0xA404 => {
                    if let Some((n, d)) = read_rational(off, false) {
                        res.settings.digital_zoom_ratio =
                            Some(format!("{:.2}x", n as f64 / d as f64));
                    }
                }
                0xA405 => {
                    if let Some(v) = read_u32_val(off, typ)
                        && v > 0
                    {
                        res.settings.focal_length_35mm = Some(format!("{} mm", v));
                    }
                }
                0xA406 => {
                    res.settings.scene_capture_type = read_u32_val(off, typ).map(|v| {
                        match v {
                            0 => "Standard",
                            1 => "Landscape",
                            2 => "Portrait",
                            3 => "Night scene",
                            _ => "Unknown",
                        }
                        .into()
                    });
                }
                0xA430 => res.owner_name = read_ascii(off, count),
                0xA431 => res.body_serial = read_ascii(off, count),
                0xA432 => {}
                0xA433 => res.lens_make = read_ascii(off, count),
                0xA434 => res.lens_model = read_ascii(off, count),
                0xA435 => res.lens_serial = read_ascii(off, count),
                _ => {}
            }
        }
    }

    // 3. Walk GPS Info IFD (0x8825) if present
    if let Some(goff) = gps_ifd_off
        && let Some(cnt) = r16(goff)
    {
        let read_gps_dms = |entry_off: usize, count: usize| -> Option<f64> {
            if count < 3 {
                return None;
            }
            let val_off = r32(entry_off + 8)? as usize;
            let mut vals = [0.0f64; 3];
            for (k, slot) in vals.iter_mut().enumerate() {
                let n = r32(val_off + k * 8)?;
                let d = r32(val_off + k * 8 + 4)?;
                if d == 0 {
                    return None;
                }
                *slot = n as f64 / d as f64;
            }
            let dd = vals[0] + vals[1] / 60.0 + vals[2] / 3600.0;
            dd.is_finite().then_some(dd)
        };

        let mut lat: Option<f64> = None;
        let mut lon: Option<f64> = None;
        let mut lat_ref = "N".to_string();
        let mut lon_ref = "E".to_string();
        let mut alt: Option<f64> = None;
        let mut alt_below = false;
        let mut status_void = false;
        let mut date_stamp: Option<String> = None;
        let mut processing_method: Option<String> = None;

        let max_entries = (cnt as usize).min(64);
        for i in 0..max_entries {
            let off = goff + 2 + i * 12;
            if off + 12 > tiff.len() {
                break;
            }
            let Some(tag) = r16(off) else { break };
            let Some(count) = r32(off + 4).map(|v| v as usize) else {
                break;
            };
            match tag {
                0x0001 => {
                    if let Some(s) = read_ascii(off, count) {
                        lat_ref = s;
                    }
                }
                0x0002 => lat = read_gps_dms(off, count),
                0x0003 => {
                    if let Some(s) = read_ascii(off, count) {
                        lon_ref = s;
                    }
                }
                0x0004 => lon = read_gps_dms(off, count),
                0x0005 => {
                    if let Some(&b) = tiff.get(off + 8) {
                        alt_below = b == 1;
                    }
                }
                0x0006 => {
                    if let Some((n, d)) = read_rational(off, false) {
                        let v = n as f64 / d as f64;
                        if v.is_finite() {
                            alt = Some(v);
                        }
                    }
                }
                0x0009 => {
                    if let Some(s) = read_ascii(off, count)
                        && s.eq_ignore_ascii_case("V")
                    {
                        status_void = true;
                    }
                }
                0x001B => processing_method = read_ascii(off, count),
                0x001D => date_stamp = read_ascii(off, count),
                _ => {}
            }
        }

        if !status_void
            && let (Some(mut lat_v), Some(mut lon_v)) = (lat, lon)
        {
            if lat_ref.eq_ignore_ascii_case("S") {
                lat_v = -lat_v;
            }
            if lon_ref.eq_ignore_ascii_case("W") {
                lon_v = -lon_v;
            }
            if lat_v.is_finite()
                && lon_v.is_finite()
                && (-90.0..=90.0).contains(&lat_v)
                && (-180.0..=180.0).contains(&lon_v)
            {
                let altitude_meters = alt.map(|a| {
                    let signed = if alt_below { -a } else { a };
                    (signed * 10.0).round() / 10.0
                });
                res.gps = Some(GpsInfo {
                    latitude: (lat_v * 1_000_000.0).round() / 1_000_000.0,
                    longitude: (lon_v * 1_000_000.0).round() / 1_000_000.0,
                    altitude_meters,
                    date_stamp,
                    processing_method,
                });
            }
        }
    }

    parsed_any.then_some(res)
}

fn extract_8bim_iptc(data: &[u8]) -> Option<Vec<u8>> {
    let mut pos = 0usize;
    while pos + 12 <= data.len() {
        if &data[pos..pos + 4] != b"8BIM" {
            break;
        }
        pos += 4;
        let res_id = u16::from_be_bytes([data[pos], data[pos + 1]]);
        pos += 2;
        let name_len = data[pos] as usize;
        pos += 1 + name_len;
        if (1 + name_len) % 2 == 1 {
            pos += 1; // pad to even
        }
        if pos + 4 > data.len() {
            break;
        }
        let size =
            u32::from_be_bytes([data[pos], data[pos + 1], data[pos + 2], data[pos + 3]]) as usize;
        pos += 4;
        if pos + size > data.len() {
            break;
        }
        if res_id == 0x0404 && size > 0 {
            return Some(data[pos..pos + size].to_vec());
        }
        pos += size + (size % 2 );
    }
    None
}

struct PngMetadata {
    exif_tiff: Option<Vec<u8>>,
    xmp: Option<String>,
    text: BTreeMap<String, String>,
    cicp_hdr_transfer: Option<(String, u8)>,
}

fn scan_png_metadata(path: &Path) -> Option<PngMetadata> {
    let file = File::open(path).ok()?;
    let mut buf = Vec::new();
    file.take(MAX_METADATA_SCAN_BYTES as u64)
        .read_to_end(&mut buf)
        .ok()?;
    if buf.len() < 8 || &buf[0..8] != b"\x89PNG\r\n\x1a\n" {
        return None;
    }

    let mut exif_tiff: Option<Vec<u8>> = None;
    let mut xmp: Option<String> = None;
    let mut text = BTreeMap::new();
    let mut cicp_hdr_transfer: Option<(String, u8)> = None;
    let mut pos = 8usize;

    while pos + 12 <= buf.len() {
        let len = u32::from_be_bytes([buf[pos], buf[pos + 1], buf[pos + 2], buf[pos + 3]]) as usize;
        let chunk_type = &buf[pos + 4..pos + 8];
        pos += 8;
        if pos + len + 4 > buf.len() {
            break;
        }
        let data = &buf[pos..pos + len];
        pos += len + 4; // skip CRC

        if chunk_type == b"IDAT" || chunk_type == b"IEND" {
            break;
        }
        if chunk_type == b"eXIf" && exif_tiff.is_none() && data.len() >= 14 {
            exif_tiff = Some(data.to_vec());
        } else if chunk_type == b"cICP" && data.len() >= 4 {
            if let Some(label) = hdr_transfer_label(data[1] as u16) {
                cicp_hdr_transfer = Some((label.to_string(), data[1]));
            }
        } else if chunk_type == b"tEXt"
            && let Some(nul) = data.iter().position(|&b| b == 0)
        {
            let k = sanitize_device_text(&String::from_utf8_lossy(&data[..nul]));
            let v = sanitize_device_text(&String::from_utf8_lossy(&data[nul + 1..]));
            if !k.is_empty() && !v.is_empty() && text.len() < 32 {
                text.insert(k, v);
            }
        } else if chunk_type == b"iTXt"
            && let Some(nul) = data.iter().position(|&b| b == 0)
        {
            let keyword = String::from_utf8_lossy(&data[..nul]);
            if nul + 3 < data.len() {
                let comp_flag = data[nul + 1];
                if comp_flag == 0 {
                    // Skip lang tag + translated keyword (2 NULs)
                    let rest = &data[nul + 3..];
                    if let Some(n1) = rest.iter().position(|&b| b == 0)
                        && let Some(n2) = rest[n1 + 1..].iter().position(|&b| b == 0)
                    {
                        let body = &rest[n1 + 1 + n2 + 1..];
                        if keyword == "XML:com.adobe.xmp" && xmp.is_none() {
                            xmp = Some(String::from_utf8_lossy(body).into_owned());
                        } else {
                            let k = sanitize_device_text(&keyword);
                            let v = sanitize_device_text(&String::from_utf8_lossy(body));
                            if !k.is_empty() && !v.is_empty() && text.len() < 32 {
                                text.insert(k, v);
                            }
                        }
                    }
                }
            }
        }
    }

    Some(PngMetadata {
        exif_tiff,
        xmp,
        text,
        cicp_hdr_transfer,
    })
}

fn hdr_transfer_label(transfer_characteristics: u16) -> Option<&'static str> {
    match transfer_characteristics {
        16 => Some("PQ (SMPTE ST 2084)"),
        18 => Some("HLG (ARIB STD-B67)"),
        _ => None,
    }
}

#[derive(Default)]
struct IsoBmffHdrIndicators {
    transfer: Option<(String, u16)>,
    gain_map_format: Option<String>,
}

/// Inspect ISO BMFF containers (HEIC/HEIF/CR3/AVIF) in bounded read-only mode for:
/// - `colr` box with `nclx` transfer characteristics 16 (PQ / ST 2084) or 18 (HLG)
/// - Native Apple HDR gain-map URN (`urn:com:apple:photo:2020:aux:hdrgainmap`)
/// - ISO 21496-1 HDR gain-map URN (`urn:iso:std:iso:ts:21496:-1`)
///
/// Walks top-level ISO BMFF box headers using `Seek` to skip `mdat` payloads so
/// trailing `meta`/`moov` boxes beyond 2 MiB are still inspected in bounded memory.
fn scan_isobmff_hdr_indicators(path: &Path) -> IsoBmffHdrIndicators {
    let mut out = IsoBmffHdrIndicators::default();
    let Ok(mut file) = File::open(path) else {
        return out;
    };
    let file_len = file.metadata().map(|m| m.len()).unwrap_or(0);

    // Collect metadata boxes (skipping `mdat`) up to MAX_METADATA_SCAN_BYTES
    let mut buf: Vec<u8> = Vec::new();
    let mut pos = 0u64;
    let mut walked_boxes = 0usize;
    while pos + 8 <= file_len && buf.len() < MAX_METADATA_SCAN_BYTES && walked_boxes < 128 {
        if file.seek(SeekFrom::Start(pos)).is_err() {
            break;
        }
        let mut hdr = [0u8; 8];
        if file.read_exact(&mut hdr).is_err() {
            break;
        }
        let size32 = u32::from_be_bytes([hdr[0], hdr[1], hdr[2], hdr[3]]) as u64;
        let fourcc = &hdr[4..8];
        let (box_size, header_len) = if size32 == 1 {
            let mut ext = [0u8; 8];
            if file.read_exact(&mut ext).is_err() {
                break;
            }
            (u64::from_be_bytes(ext), 16u64)
        } else if size32 == 0 {
            (file_len.saturating_sub(pos), 8u64)
        } else {
            (size32, 8u64)
        };
        if box_size < header_len || pos + box_size > file_len {
            // Non-standard framing (e.g. minimal synthetic fixture) -> fall back below
            break;
        }
        walked_boxes += 1;
        if fourcc != b"mdat" {
            let payload_len = (box_size - header_len) as usize;
            let cap = (MAX_METADATA_SCAN_BYTES - buf.len()).min(payload_len);
            if cap > 0 {
                let start_len = buf.len();
                buf.resize(start_len + cap, 0);
                if file.read_exact(&mut buf[start_len..]).is_err() {
                    buf.truncate(start_len);
                    break;
                }
            }
        }
        pos += box_size;
    }

    // Fallback for minimal synthetic fixtures or truncated/non-standard containers
    if (buf.is_empty() || (pos < file_len && buf.len() < MAX_METADATA_SCAN_BYTES))
        && file.seek(SeekFrom::Start(0)).is_ok()
    {
        buf.clear();
        let _ = file
            .take(MAX_METADATA_SCAN_BYTES as u64)
            .read_to_end(&mut buf);
    }

    // 1. Scan for `colr` + `nclx` (8 bytes) followed by primaries (u16), transfer (u16), matrix (u16)
    let mut scan_pos = 0usize;
    while scan_pos + 14 <= buf.len() {
        if let Some(rel) = find_bytes(&buf[scan_pos..], b"colrnclx") {
            let idx = scan_pos + rel;
            if idx + 14 <= buf.len() {
                let transfer = u16::from_be_bytes([buf[idx + 10], buf[idx + 11]]);
                if let Some(label) = hdr_transfer_label(transfer) {
                    out.transfer = Some((label.to_string(), transfer));
                    break;
                }
            }
            scan_pos = idx + 8;
        } else {
            break;
        }
    }

    // 2. Native Apple or ISO 21496-1 HDR gain map auxiliary item URNs
    if find_bytes(&buf, b"urn:com:apple:photo:2020:aux:hdrgainmap").is_some() {
        out.gain_map_format = Some("Apple HDR Gain Map".into());
    } else if find_bytes(&buf, b"urn:iso:std:iso:ts:21496:-1").is_some() {
        out.gain_map_format = Some("ISO 21496-1 Gain Map".into());
    }

    out
}

/// Inspect XMP packets for native or exported HDR gain-map and HDR indicators.
fn inspect_xmp_hdr(
    xml: &str,
    has_gain_map: &mut bool,
    hdr_output_encoding: &mut bool,
    hdr_capture_mode: &mut bool,
    gain_map_format: &mut Option<String>,
    evidence: &mut Vec<HdrEvidence>,
) {
    // 1. Ultra HDR / Adobe / ISO hdrgm namespace
    if xml.contains("http://ns.adobe.com/hdr-gain-map/1.0/")
        || xml.contains("hdrgm:Version")
        || xml.contains("hdrgm:GainMapMax")
        || xml.contains("hdrgm:HDRCapacityMax")
    {
        *has_gain_map = true;
        *hdr_output_encoding = true;
        gain_map_format.get_or_insert_with(|| "Ultra HDR / hdrgm Gain Map".into());
        evidence.push(HdrEvidence {
            source: "XMP".into(),
            indicator: "HDR Gain Map metadata (hdrgm)".into(),
            kind: "gain_map".into(),
            raw_value: xmp_tag_or_attr(xml, "hdrgm:Version")
                .or_else(|| xmp_tag_or_attr(xml, "hdrgm:HDRCapacityMax")),
        });
    }

    // 2. Google GContainer GainMap semantic item
    if xml.contains("Item:Semantic=\"GainMap\"") || xml.contains("Semantic=\"GainMap\"") {
        *has_gain_map = true;
        *hdr_output_encoding = true;
        gain_map_format.get_or_insert_with(|| "Ultra HDR (GContainer GainMap)".into());
        evidence.push(HdrEvidence {
            source: "XMP".into(),
            indicator: "GContainer GainMap item".into(),
            kind: "gain_map".into(),
            raw_value: Some("GainMap".into()),
        });
    }

    // 3. Apple HDR Gain Map in XMP (apdi / HDRGainMap)
    if xml.contains("urn:com:apple:photo:2020:aux:hdrgainmap")
        || xml.contains("HDRGainMapVersion")
        || xml.contains("HDRGainMapHeadroom")
    {
        *has_gain_map = true;
        *hdr_output_encoding = true;
        gain_map_format.get_or_insert_with(|| "Apple HDR Gain Map".into());
        evidence.push(HdrEvidence {
            source: "XMP".into(),
            indicator: "Apple HDR Gain Map".into(),
            kind: "gain_map".into(),
            raw_value: xmp_tag_or_attr(xml, "HDRGainMapHeadroom"),
        });
    }

    // 4. Adobe Camera Raw / Lightroom HDR Edit Mode: record as edit_mode evidence
    // without forcing `hdr_output_encoding = true` alone (4.2.2), because SDR exports
    // retain `crs:HDREditMode="1"` in XMP even without a gain map or PQ/HLG transfer.
    if let Some(hdr_edit) = xmp_tag_or_attr(xml, "crs:HDREditMode")
        && (hdr_edit == "1" || hdr_edit.eq_ignore_ascii_case("true"))
    {
        evidence.push(HdrEvidence {
            source: "XMP".into(),
            indicator: "Camera Raw / Lightroom HDR Edit Mode".into(),
            kind: "edit_mode".into(),
            raw_value: Some(hdr_edit),
        });
    }

    // 5. Camera HDR capture indicator in XMP (e.g., exif:CustomRendered = 3 or 4)
    if let Some(cr) = xmp_tag_or_attr(xml, "exif:CustomRendered")
        && matches!(cr.as_str(), "2" | "3" | "4")
    {
        *hdr_capture_mode = true;
        evidence.push(HdrEvidence {
            source: "XMP".into(),
            indicator: "XMP exif:CustomRendered = HDR".into(),
            kind: "capture_mode".into(),
            raw_value: Some(cr),
        });
    }
}

/// Detect explicit PQ (ST 2084) or HLG (STD-B67) transfer function in an ICC profile.
/// Wide color gamut alone (e.g. Display P3, Adobe RGB, Rec.2020 SDR) returns `None`.
fn detect_icc_hdr_transfer(data: &[u8], desc: Option<&str>) -> Option<String> {
    if data.len() >= 132 && &data[36..40] == b"acsp" {
        let tag_count = u32::from_be_bytes([data[128], data[129], data[130], data[131]]) as usize;
        let max_tags = tag_count.min(128);
        for i in 0..max_tags {
            let base = 132 + i * 12;
            if base + 12 > data.len() {
                break;
            }
            if &data[base..base + 4] == b"cicp" {
                let offset = u32::from_be_bytes([
                    data[base + 4],
                    data[base + 5],
                    data[base + 6],
                    data[base + 7],
                ]) as usize;
                // ICC cicp tag: 'cicp' (4) + reserved (4) + primaries (1) + transfer (1) + matrix (1) + full_range (1)
                if offset + 12 <= data.len() && &data[offset..offset + 4] == b"cicp" {
                    let transfer = data[offset + 9] as u16;
                    if let Some(label) = hdr_transfer_label(transfer) {
                        return Some(label.to_string());
                    }
                }
            }
        }
    }

    if let Some(d) = desc {
        let upper = d.to_ascii_uppercase();
        if upper.contains("ST 2084")
            || upper.contains("ST2084")
            || upper.contains(" PQ")
            || upper.ends_with("PQ")
            || upper.contains("PQ ")
        {
            return Some("PQ (SMPTE ST 2084)".into());
        }
        if upper.contains("HLG") || upper.contains("STD-B67") || upper.contains("BT.2100 HLG") {
            return Some("HLG (ARIB STD-B67)".into());
        }
    }
    None
}

/// Safe, non-speculative MakerNotes HDR header/tag inspection (currently Apple iOS IFD).
/// Never panics or aborts extraction on malformed MakerNotes.
fn inspect_makernote_hdr(
    bytes: &[u8],
    vendor: Option<&str>,
    hdr_capture_mode: &mut bool,
    hdr_output_encoding: &mut bool,
    evidence: &mut Vec<HdrEvidence>,
) {
    // Apple iOS MakerNote starts with "Apple iOS\0" (10 bytes) + 2 bytes version + 2 bytes endian ("MM"/"II") + TIFF IFD
    if vendor == Some("Apple") && bytes.starts_with(b"Apple iOS\0") && bytes.len() >= 16 {
        let big_endian = if &bytes[12..14] == b"II" {
            false
        } else {
            true
        };
        let r16 = |off: usize| -> Option<u16> {
            let s = bytes.get(off..off + 2)?;
            Some(if big_endian {
                u16::from_be_bytes([s[0], s[1]])
            } else {
                u16::from_le_bytes([s[0], s[1]])
            })
        };
        let r32 = |off: usize| -> Option<u32> {
            let s = bytes.get(off..off + 4)?;
            Some(if big_endian {
                u32::from_be_bytes([s[0], s[1], s[2], s[3]])
            } else {
                u32::from_le_bytes([s[0], s[1], s[2], s[3]])
            })
        };

        let ifd_start = 14usize;
        let Some(count) = r16(ifd_start).map(|c| c as usize) else {
            return;
        };
        let max_entries = count.min(128);
        for i in 0..max_entries {
            let off = ifd_start + 2 + i * 12;
            if off + 12 > bytes.len() {
                break;
            }
            let Some(tag) = r16(off) else { break };
            let Some(typ) = r16(off + 2) else { break };
            let Some(val_u32) = r32(off + 8) else { break };

            // Tag 0x0021 = Apple HDRImageType (3 = HDR Image)
            if tag == 0x0021 {
                let hdr_type = if typ == 3 {
                    r16(off + 8).map(|v| v as u32).unwrap_or(val_u32)
                } else {
                    val_u32
                };
                if hdr_type == 3 {
                    *hdr_capture_mode = true;
                    evidence.push(HdrEvidence {
                        source: "MakerNotes".into(),
                        indicator: "Apple MakerNote HDRImageType = HDR".into(),
                        kind: "capture_mode".into(),
                        raw_value: Some("3".into()),
                    });
                }
            }

            // Tag 0x0030 = Apple HDRHeadroom: only classifies as HDR output encoding when
            // decoded headroom is strictly > 1.0 (SDR iPhone photos commonly write 0.0 or 1.0).
            if tag == 0x0030 {
                let headroom: Option<f64> = match typ {
                    // RATIONAL (unsigned 2x u32)
                    5 => {
                        let voff = val_u32 as usize;
                        r32(voff).zip(r32(voff + 4)).and_then(|(n, d)| {
                            (d != 0).then_some(n as f64 / d as f64)
                        })
                    }
                    // SRATIONAL (signed 2x i32)
                    10 => {
                        let voff = val_u32 as usize;
                        r32(voff).zip(r32(voff + 4)).and_then(|(n, d)| {
                            let di = d as i32;
                            (di != 0).then_some((n as i32) as f64 / di as f64)
                        })
                    }
                    // FLOAT (4-byte IEEE-754 inline)
                    11 => Some(f32::from_bits(val_u32) as f64),
                    // DOUBLE (8-byte IEEE-754 at offset)
                    12 => {
                        let voff = val_u32 as usize;
                        bytes.get(voff..voff + 8).map(|s| {
                            if big_endian {
                                f64::from_be_bytes([s[0], s[1], s[2], s[3], s[4], s[5], s[6], s[7]])
                            } else {
                                f64::from_le_bytes([s[0], s[1], s[2], s[3], s[4], s[5], s[6], s[7]])
                            }
                        })
                    }
                    // SHORT / LONG / SLONG inline
                    3 => r16(off + 8).map(|v| v as f64),
                    4 => Some(val_u32 as f64),
                    9 => Some((val_u32 as i32) as f64),
                    _ => None,
                };
                if let Some(hr) = headroom
                    && hr.is_finite()
                    && hr > 1.0
                {
                    *hdr_output_encoding = true;
                    evidence.push(HdrEvidence {
                        source: "MakerNotes".into(),
                        indicator: "Apple MakerNote HDRHeadroom".into(),
                        kind: "output_encoding".into(),
                        raw_value: Some(format!("{:.2}", hr)),
                    });
                }
            }
        }
    }
}

fn scan_bounded_xmp_packet(path: &Path) -> Option<String> {
    let file = File::open(path).ok()?;
    let mut buf = Vec::new();
    file.take(MAX_METADATA_SCAN_BYTES as u64)
        .read_to_end(&mut buf)
        .ok()?;
    let start = find_bytes(&buf, b"<x:xmpmeta").or_else(|| find_bytes(&buf, b"<rdf:RDF"))?;
    let end_tag: &[u8] = if buf[start..].starts_with(b"<x:xmpmeta") {
        b"</x:xmpmeta>"
    } else {
        b"</rdf:RDF>"
    };
    let rel_end = find_bytes(&buf[start..], end_tag)?;
    let end = start + rel_end + end_tag.len();
    Some(String::from_utf8_lossy(&buf[start..end]).into_owned())
}

fn find_bytes(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() || needle.len() > haystack.len() {
        return None;
    }
    haystack.windows(needle.len()).position(|w| w == needle)
}

fn inspect_raw_embedded_preview_camera(path: &Path) -> Option<(Option<String>, Option<String>)> {
    let file = File::open(path).ok()?;
    let mut buf = Vec::new();
    file.take(MAX_RAW_PREVIEW_HEADER_BYTES as u64)
        .read_to_end(&mut buf)
        .ok()?;
    // Find first embedded JPEG SOI (0xFF 0xD8 0xFF) after offset 16 (skip primary header)
    let start = buf
        .windows(3)
        .enumerate()
        .skip(16)
        .find(|(_, w)| w == &[0xFF, 0xD8, 0xFF])
        .map(|(idx, _)| idx)?;
    let mut cursor = Cursor::new(&buf[start..]);
    let exif = exif::Reader::new().read_from_container(&mut cursor).ok()?;
    let make = exif
        .get_field(exif::Tag::Make, exif::In::PRIMARY)
        .and_then(extract_exif_text);
    let model = exif
        .get_field(exif::Tag::Model, exif::In::PRIMARY)
        .and_then(extract_exif_text);
    if make.is_some() || model.is_some() {
        Some((make, model))
    } else {
        None
    }
}

struct ParsedXmp {
    has_any_data: bool,
    camera_aliases: Vec<CameraAliasCandidate>,
    lens: Option<String>,
    software: Option<String>,
    create_date: Option<String>,
    modify_date: Option<String>,
    info: XmpInfo,
}

const XMP_CAMERA_ALIAS_TAGS: &[&str] = &[
    "tiff:Make",
    "exif:Make",
    "xmp:Make",
    "aux:Make",
    "CameraMaker",
    "CameraManufacturer",
    "Manufacturer",
    "tiff:Model",
    "exif:Model",
    "dng:UniqueCameraModel",
    "crs:CameraModel",
    "aux:CameraModel",
    "xmp:Model",
    "CameraModel",
    "CameraModelName",
    "CameraName",
    "UniqueCameraModel",
];

fn parse_xmp_packet(xml: &str) -> ParsedXmp {
    let mut info = XmpInfo {
        creator_tool: xmp_tag_or_attr(xml, "xmp:CreatorTool"),
        title: xmp_first_li_or_text(xml, "dc:title"),
        description: xmp_first_li_or_text(xml, "dc:description"),
        creator: xmp_first_li_or_text(xml, "dc:creator"),
        rights: xmp_first_li_or_text(xml, "dc:rights"),
        rating: xmp_tag_or_attr(xml, "xmp:Rating").and_then(|s| s.parse::<i32>().ok()),
        label: xmp_tag_or_attr(xml, "xmp:Label"),
        subjects: xmp_list_items(xml, "dc:subject"),
        hierarchical_subjects: xmp_list_items(xml, "lr:hierarchicalSubject"),
        process_version: xmp_tag_or_attr(xml, "crs:ProcessVersion")
            .or_else(|| xmp_tag_or_attr(xml, "crs:Version")),
        camera_profile: xmp_tag_or_attr(xml, "crs:CameraProfile"),
        has_develop_settings: xmp_tag_or_attr(xml, "crs:HasSettings")
            .map(|s| s.eq_ignore_ascii_case("true")),
        has_crop: xmp_tag_or_attr(xml, "crs:HasCrop").map(|s| s.eq_ignore_ascii_case("true")),
        exposure_adjustment: xmp_tag_or_attr(xml, "crs:Exposure2012")
            .or_else(|| xmp_tag_or_attr(xml, "crs:Exposure")),
        white_balance_mode: xmp_tag_or_attr(xml, "crs:WhiteBalance"),
    };
    if info.title.is_none() {
        info.title = xmp_tag_or_attr(xml, "photoshop:Headline");
    }

    let mut camera_aliases = Vec::new();
    for &tag in XMP_CAMERA_ALIAS_TAGS {
        if let Some(val) = xmp_tag_or_attr(xml, tag) {
            camera_aliases.push(CameraAliasCandidate {
                source: "XMP".into(),
                raw_field_name: tag.into(),
                value: val,
            });
        }
    }
    let lens =
        xmp_tag_or_attr(xml, "aux:Lens").or_else(|| xmp_tag_or_attr(xml, "exifEX:LensModel"));
    let software = xmp_tag_or_attr(xml, "tiff:Software");
    let create_date = xmp_tag_or_attr(xml, "xmp:CreateDate")
        .or_else(|| xmp_tag_or_attr(xml, "photoshop:DateCreated"));
    let modify_date = xmp_tag_or_attr(xml, "xmp:ModifyDate");

    let has_any_data = !camera_aliases.is_empty()
        || lens.is_some()
        || software.is_some()
        || create_date.is_some()
        || info.creator_tool.is_some()
        || info.title.is_some()
        || info.description.is_some()
        || info.creator.is_some()
        || info.rights.is_some()
        || info.rating.is_some()
        || info.label.is_some()
        || !info.subjects.is_empty()
        || !info.hierarchical_subjects.is_empty()
        || info.process_version.is_some()
        || info.has_develop_settings.is_some();

    ParsedXmp {
        has_any_data,
        camera_aliases,
        lens,
        software,
        create_date,
        modify_date,
        info,
    }
}

fn xmp_tag_or_attr(xml: &str, name: &str) -> Option<String> {
    // 1. Check double-quoted attribute form: `name="value"`
    let attr_dq = format!("{}=\"", name);
    if let Some(pos) = xml.find(&attr_dq) {
        let rest = &xml[pos + attr_dq.len()..];
        if let Some(end) = rest.find('"') {
            let val = sanitize_device_text(&unescape_xml(&rest[..end]));
            if !val.is_empty() {
                return Some(val);
            }
        }
    }
    // 1b. Check single-quoted attribute form: `name='value'` (3.2.4)
    let attr_sq = format!("{}='", name);
    if let Some(pos) = xml.find(&attr_sq) {
        let rest = &xml[pos + attr_sq.len()..];
        if let Some(end) = rest.find('\'') {
            let val = sanitize_device_text(&unescape_xml(&rest[..end]));
            if !val.is_empty() {
                return Some(val);
            }
        }
    }
    // 2. Check element form: `<name>value</name>`
    let open = format!("<{}", name);
    if let Some(start) = xml.find(&open) {
        let after_open = &xml[start + open.len()..];
        if let Some(gt) = after_open.find('>') {
            let body = &after_open[gt + 1..];
            let close = format!("</{}>", name);
            if let Some(end) = body.find(&close) {
                let inner = &body[..end];
                if !inner.contains('<') {
                    let val = sanitize_device_text(&unescape_xml(inner));
                    if !val.is_empty() {
                        return Some(val);
                    }
                }
            }
        }
    }
    None
}

fn xmp_first_li_or_text(xml: &str, name: &str) -> Option<String> {
    let items = xmp_list_items(xml, name);
    if let Some(first) = items.into_iter().next() {
        return Some(first);
    }
    xmp_tag_or_attr(xml, name)
}

fn xmp_list_items(xml: &str, name: &str) -> Vec<String> {
    let open = format!("<{}", name);
    let close = format!("</{}>", name);
    let Some(start) = xml.find(&open) else {
        return Vec::new();
    };
    let rest = &xml[start..];
    let Some(end) = rest.find(&close) else {
        return Vec::new();
    };
    let block = &rest[..end];
    let mut out = Vec::new();
    let mut cursor = block;
    while let Some(li_start) = cursor.find("<rdf:li") {
        let after = &cursor[li_start + 7..];
        let Some(gt) = after.find('>') else { break };
        let body = &after[gt + 1..];
        let Some(li_end) = body.find("</rdf:li>") else {
            break;
        };
        let val = sanitize_device_text(&unescape_xml(&body[..li_end]));
        if !val.is_empty() && !out.contains(&val) && out.len() < 64 {
            out.push(val);
        }
        cursor = &body[li_end + 9..];
    }
    out
}

fn unescape_xml(s: &str) -> String {
    s.replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
}

fn parse_iptc_iim(data: &[u8]) -> IptcInfo {
    let mut info = IptcInfo::default();
    let mut pos = 0usize;
    while pos + 5 <= data.len() {
        if data[pos] != 0x1C {
            pos += 1;
            continue;
        }
        let record = data[pos + 1];
        let dataset = data[pos + 2];
        let size_raw = u16::from_be_bytes([data[pos + 3], data[pos + 4]]) as usize;
        pos += 5;
        if (size_raw & 0x8000) != 0 {
            // Extended dataset length — skip safely
            break;
        }
        if pos + size_raw > data.len() {
            break;
        }
        let slice = &data[pos..pos + size_raw];
        pos += size_raw;

        if record != 2 {
            continue;
        }
        let text = sanitize_device_text(&String::from_utf8_lossy(slice));
        if text.is_empty() {
            continue;
        }
        match dataset {
            5 => info.title = Some(text),
            25 => {
                if !info.keywords.contains(&text) && info.keywords.len() < 64 {
                    info.keywords.push(text);
                }
            }
            40 => info.instructions = Some(text),
            55 => info.date_created = Some(text),
            80 => info.creator = Some(text),
            90 => info.city = Some(text),
            95 => info.state = Some(text),
            101 => info.country = Some(text),
            103 => info.job_id = Some(text),
            105 => info.headline = Some(text),
            110 => info.credit = Some(text),
            115 => info.source = Some(text),
            116 => info.copyright = Some(text),
            120 => info.caption = Some(text),
            _ => {}
        }
    }
    info
}

fn parse_icc_description(data: &[u8]) -> Option<String> {
    if data.len() < 132 || &data[36..40] != b"acsp" {
        return None;
    }
    let tag_count = u32::from_be_bytes([data[128], data[129], data[130], data[131]]) as usize;
    let max_tags = tag_count.min(128);
    for i in 0..max_tags {
        let base = 132 + i * 12;
        if base + 12 > data.len() {
            break;
        }
        if &data[base..base + 4] == b"desc" {
            let offset = u32::from_be_bytes([
                data[base + 4],
                data[base + 5],
                data[base + 6],
                data[base + 7],
            ]) as usize;
            let size = u32::from_be_bytes([
                data[base + 8],
                data[base + 9],
                data[base + 10],
                data[base + 11],
            ]) as usize;
            if offset + 12 <= data.len() && offset + size <= data.len() {
                let tag = &data[offset..offset + size];
                if tag.starts_with(b"desc") && tag.len() >= 12 {
                    let ascii_len = u32::from_be_bytes([tag[8], tag[9], tag[10], tag[11]]) as usize;
                    let end = (12 + ascii_len).min(tag.len());
                    let s = sanitize_device_text(&String::from_utf8_lossy(&tag[12..end]));
                    if !s.is_empty() {
                        return Some(s);
                    }
                } else if tag.starts_with(b"mluc") && tag.len() >= 28 {
                    let str_len = u32::from_be_bytes([tag[20], tag[21], tag[22], tag[23]]) as usize;
                    let str_off = u32::from_be_bytes([tag[24], tag[25], tag[26], tag[27]]) as usize;
                    if str_off + str_len <= tag.len() && str_len >= 2 {
                        let utf16: Vec<u16> = tag[str_off..str_off + str_len]
                            .as_chunks::<2>()
                            .0
                            .iter()
                            .map(|c| u16::from_be_bytes([c[0], c[1]]))
                            .collect();
                        let s = sanitize_device_text(&String::from_utf16_lossy(&utf16));
                        if !s.is_empty() {
                            return Some(s);
                        }
                    }
                }
            }
        }
    }
    None
}

fn parse_tz_offset_seconds(raw: &str) -> Option<i64> {
    let trimmed = raw.trim().trim_matches('"');
    if trimmed.eq_ignore_ascii_case("Z") {
        return Some(0);
    }
    let sign = if trimmed.starts_with('+') {
        1i64
    } else if trimmed.starts_with('-') {
        -1i64
    } else {
        return None;
    };
    let rest = &trimmed[1..];
    let (hh, mm): (i64, i64) = if let Some((h, m)) = rest.split_once(':') {
        (h.parse().ok()?, m.parse().ok()?)
    } else if rest.len() == 4 {
        (rest[..2].parse().ok()?, rest[2..4].parse().ok()?)
    } else if rest.len() == 2 {
        (rest.parse().ok()?, 0)
    } else {
        return None;
    };
    if !(0..=14).contains(&hh) || !(0..=59).contains(&mm) {
        return None;
    }
    Some(sign * (hh * 3600 + mm * 60))
}

fn parse_exif_datetime_with_offset(raw: &str, offset_raw: Option<&str>) -> Option<i64> {
    let base = parse_exif_datetime(raw)?;
    if let Some(off_str) = offset_raw
        && let Some(off_secs) = parse_tz_offset_seconds(off_str)
    {
        return Some(base - off_secs);
    }
    Some(base)
}

pub fn parse_exif_datetime(raw: &str) -> Option<i64> {
    let cleaned = raw.trim().trim_matches('"');
    let parts: Vec<&str> = cleaned.split_whitespace().collect();
    if parts.len() < 2 {
        return None;
    }
    let date_parts: Vec<i64> = parts[0]
        .split([':', '-'])
        .filter_map(|s| s.parse().ok())
        .collect();
    let time_parts: Vec<i64> = parts[1].split(':').filter_map(|s| s.parse().ok()).collect();
    if date_parts.len() != 3 || time_parts.len() < 2 {
        return None;
    }
    civil_to_unix(
        date_parts[0],
        date_parts[1],
        date_parts[2],
        time_parts[0],
        time_parts[1],
        *time_parts.get(2).unwrap_or(&0),
    )
}

fn parse_iso_or_exif_datetime(raw: &str) -> Option<i64> {
    if let Some(ts) = parse_exif_datetime(raw) {
        return Some(ts);
    }
    let cleaned = raw.trim();
    let (date_str, time_str) = cleaned.split_once('T')?;
    let date_parts: Vec<i64> = date_str.split('-').filter_map(|s| s.parse().ok()).collect();
    let tz_start = time_str.find(['Z', 'z', '+', '-']);
    let time_core = tz_start.map(|i| &time_str[..i]).unwrap_or(time_str);
    let time_clean = time_core.split('.').next().unwrap_or(time_core);
    let time_parts: Vec<i64> = time_clean
        .split(':')
        .filter_map(|s| s.parse().ok())
        .collect();
    if date_parts.len() != 3 || time_parts.len() < 2 {
        return None;
    }
    let base = civil_to_unix(
        date_parts[0],
        date_parts[1],
        date_parts[2],
        time_parts[0],
        time_parts[1],
        *time_parts.get(2).unwrap_or(&0),
    )?;
    if let Some(idx) = tz_start
        && let Some(off_secs) = parse_tz_offset_seconds(&time_str[idx..])
    {
        return Some(base - off_secs);
    }
    Some(base)
}

fn civil_to_unix(y: i64, m: i64, d: i64, hh: i64, mm: i64, ss: i64) -> Option<i64> {
    if y < 1970 || !(1..=12).contains(&m) || !(1..=31).contains(&d) {
        return None;
    }
    let y_adj = if m <= 2 { y - 1 } else { y };
    let era = y_adj.div_euclid(400);
    let yoe = y_adj - era * 400;
    let m_adj = if m > 2 { m - 3 } else { m + 9 };
    let doy = (153 * m_adj + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    Some(days * 86_400 + hh * 3600 + mm * 60 + ss)
}

fn has_any_settings(s: &CameraSettings) -> bool {
    s.exposure_time.is_some()
        || s.f_number.is_some()
        || s.iso.is_some()
        || s.focal_length.is_some()
        || s.focal_length_35mm.is_some()
        || s.exposure_program.is_some()
        || s.exposure_mode.is_some()
        || s.exposure_bias.is_some()
        || s.metering_mode.is_some()
        || s.flash.is_some()
        || s.white_balance.is_some()
        || s.scene_capture_type.is_some()
        || s.digital_zoom_ratio.is_some()
}

fn has_any_time(t: &CaptureTimeInfo) -> bool {
    t.date_time_original.is_some()
        || t.date_time_digitized.is_some()
        || t.date_time.is_some()
        || t.offset_time_original.is_some()
        || t.xmp_create_date.is_some()
        || t.xmp_modify_date.is_some()
}

fn has_any_technical(t: &TechnicalInfo) -> bool {
    t.orientation.is_some()
        || t.color_space.is_some()
        || t.icc_profile.is_some()
        || t.bits_per_sample.is_some()
        || t.compression.is_some()
        || t.x_resolution.is_some()
        || t.y_resolution.is_some()
}

fn has_any_iptc(i: &IptcInfo) -> bool {
    i.title.is_some()
        || i.headline.is_some()
        || i.caption.is_some()
        || !i.keywords.is_empty()
        || i.creator.is_some()
        || i.copyright.is_some()
        || i.credit.is_some()
        || i.source.is_some()
        || i.date_created.is_some()
        || i.city.is_some()
        || i.state.is_some()
        || i.country.is_some()
        || i.instructions.is_some()
        || i.job_id.is_some()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn capture_device_normalization_and_lightroom_photoshop_separation() {
        assert_eq!(normalize_manufacturer("NIKON CORPORATION"), "Nikon");
        assert_eq!(
            normalize_camera_model(Some("NIKON CORPORATION"), "NIKON D5000"),
            "Nikon D5000"
        );
        assert_eq!(
            normalize_camera_model(Some("Canon"), "Canon EOS 700D"),
            "Canon EOS 700D"
        );
        assert_eq!(
            normalize_camera_model(Some("SONY"), "ILCE-7M4"),
            "Sony ILCE-7M4"
        );

        let lr =
            normalize_software_entry("Adobe Photoshop Lightroom Classic 13.2", "XMP", None)
                .unwrap();
        assert_eq!(lr.normalized, "Adobe Lightroom Classic");
        assert_eq!(lr.version.as_deref(), Some("13.2"));

        let ps = normalize_software_entry("Adobe Photoshop 2026 (Windows)", "EXIF", None).unwrap();
        assert_eq!(ps.normalized, "Adobe Photoshop");
        assert_eq!(ps.version.as_deref(), Some("2026"));

        // Camera/phone firmware & OS strings must NOT be treated as editing software
        for firmware in ["Ver.1.00", "12.3.1", "26.3", "12.4.1", "7.3.7", "iOS 17.4", "iOS", "Android", "HDR+"] {
            assert!(
                normalize_software_entry(firmware, "EXIF", None).is_none(),
                "expected '{}' to be filtered as firmware/OS",
                firmware
            );
        }

        // Software values matching the photo's own camera/firmware use the real device name
        for (sw, cam, expected_label) in [
            ("Lenovo", "Lenovo Vibe K5", "Lenovo Vibe K5 Camera"),
            ("Google", "Google Pixel 8", "Google Pixel 8 Camera"),
            ("Nothing", "Nothing Phone (2)", "Nothing Phone (2) Camera"),
            ("Ver.1.00", "Nikon D5000", "Nikon D5000 Firmware 1.00"),
            ("17.4.1", "Apple iPhone 15 Pro", "Apple iPhone 15 Pro iOS 17.4.1"),
            ("17.4", "Apple iPad Pro", "Apple iPad Pro iPadOS 17.4"),
            ("HDR+", "Google Pixel 8", "Google Pixel 8 HDR+ Camera"),
        ] {
            assert!(
                normalize_software_entry(sw, "EXIF", Some(cam)).is_none(),
                "expected '{}' with camera '{}' to be filtered as camera firmware",
                sw,
                cam
            );
            assert_eq!(
                format_software_or_firmware_label(sw, Some(cam)),
                Some((expected_label.to_string(), false))
            );
        }

        // Real editors sharing a brand prefix (e.g. Apple Photos on an iPhone) are still preserved
        let ap = normalize_software_entry("Apple Photos 8.0", "EXIF", Some("Apple iPhone 15"))
            .unwrap();
        assert_eq!(ap.normalized, "Apple Photos");

        // Canva renderer IDs & Windows Photo Viewer build numbers collapse cleanly
        let canva1 = normalize_software_entry(
            "Canva (Renderer) doc=DAHWXJfaxIA user=UAEsDjx3bq8 brand=BAEsDjVcauQ",
            "EXIF",
            None,
        )
        .unwrap();
        assert_eq!(canva1.normalized, "Canva");
        assert_eq!(canva1.version, None);

        let canva2 = normalize_software_entry("Canva (Lightspeed Local)", "EXIF", None).unwrap();
        assert_eq!(canva2.normalized, "Canva");

        let wpv = normalize_software_entry(
            "Microsoft Windows Photo Viewer 6.1.7600.16385",
            "EXIF",
            None,
        )
        .unwrap();
        assert_eq!(wpv.normalized, "Windows Photo Viewer");
        assert_eq!(wpv.version, None);

        assert!(is_software_not_camera("Adobe Photoshop 2026"));
        assert!(!is_software_not_camera("NIKON D5000"));
    }

    #[test]
    fn xmp_parser_extracts_dc_xmp_lightroom_and_camera_fields() {
        let xml = r#"<x:xmpmeta xmlns:x="adobe:ns:meta/">
            <rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
              <rdf:Description
                tiff:Make="NIKON CORPORATION"
                tiff:Model="NIKON D5000"
                xmp:CreatorTool="Adobe Photoshop Lightroom Classic 13.2"
                xmp:Rating="4"
                xmp:Label="Green"
                xmp:CreateDate="2026-08-15T10:30:00Z"
                aux:Lens="AF-S DX Zoom-Nikkor 18-55mm"
                crs:ProcessVersion="15.4"
                crs:HasSettings="True"
                crs:HasCrop="False"
                crs:Exposure2012="+0.50"
                crs:WhiteBalance="As Shot">
                <dc:subject><rdf:Bag><rdf:li>Wedding</rdf:li><rdf:li>Portrait</rdf:li></rdf:Bag></dc:subject>
                <dc:creator><rdf:Seq><rdf:li>Alex Photographer</rdf:li></rdf:Seq></dc:creator>
                <lr:hierarchicalSubject><rdf:Bag><rdf:li>Events|Wedding</rdf:li></rdf:Bag></lr:hierarchicalSubject>
              </rdf:Description>
            </rdf:RDF>
          </x:xmpmeta>"#;

        let parsed = parse_xmp_packet(xml);
        assert!(parsed.has_any_data);
        assert!(
            parsed
                .camera_aliases
                .iter()
                .any(|a| a.raw_field_name == "tiff:Make" && a.value == "NIKON CORPORATION")
        );
        assert!(
            parsed
                .camera_aliases
                .iter()
                .any(|a| a.raw_field_name == "tiff:Model" && a.value == "NIKON D5000")
        );
        assert_eq!(parsed.lens.as_deref(), Some("AF-S DX Zoom-Nikkor 18-55mm"));
        assert_eq!(
            parsed.info.creator_tool.as_deref(),
            Some("Adobe Photoshop Lightroom Classic 13.2")
        );
        assert_eq!(parsed.info.rating, Some(4));
        assert_eq!(parsed.info.label.as_deref(), Some("Green"));
        assert_eq!(parsed.info.subjects, vec!["Wedding", "Portrait"]);
        assert_eq!(parsed.info.hierarchical_subjects, vec!["Events|Wedding"]);
        assert_eq!(parsed.info.process_version.as_deref(), Some("15.4"));
        assert_eq!(parsed.info.has_develop_settings, Some(true));
        assert_eq!(parsed.info.has_crop, Some(false));
        assert_eq!(parsed.info.exposure_adjustment.as_deref(), Some("+0.50"));
    }

    #[test]
    fn iptc_iim_parser_extracts_standard_datasets() {
        let mut bytes = Vec::new();
        let mut push_ds = |ds: u8, val: &str| {
            bytes.push(0x1C);
            bytes.push(2);
            bytes.push(ds);
            let len = val.len() as u16;
            bytes.extend_from_slice(&len.to_be_bytes());
            bytes.extend_from_slice(val.as_bytes());
        };
        push_ds(5, "Sunset Pier");
        push_ds(25, "Ocean");
        push_ds(25, "Golden Hour");
        push_ds(80, "Jane Doe");
        push_ds(90, "Seattle");
        push_ds(101, "USA");
        push_ds(116, "Copyright 2026 Jane Doe");
        push_ds(120, "Edited sunset capture");

        let iptc = parse_iptc_iim(&bytes);
        assert_eq!(iptc.title.as_deref(), Some("Sunset Pier"));
        assert_eq!(iptc.keywords, vec!["Ocean", "Golden Hour"]);
        assert_eq!(iptc.creator.as_deref(), Some("Jane Doe"));
        assert_eq!(iptc.city.as_deref(), Some("Seattle"));
        assert_eq!(iptc.country.as_deref(), Some("USA"));
        assert_eq!(iptc.copyright.as_deref(), Some("Copyright 2026 Jane Doe"));
        assert_eq!(iptc.caption.as_deref(), Some("Edited sunset capture"));
    }

    #[test]
    fn field_conflict_resolution_preserves_provenance_and_alternates() {
        let mut prov = Vec::new();
        let candidates = vec![
            ("EXIF", "Model", "NIKON D5000"),
            ("XMP", "tiff:Model", "NIKON D7500"),
        ];
        let res = resolve_field_with_provenance(
            "cameraModel",
            &candidates,
            |raw| normalize_camera_model(Some("Nikon"), raw),
            &mut prov,
        )
        .unwrap();

        assert_eq!(res.1, "Nikon D5000");
        assert_eq!(prov.len(), 1);
        assert_eq!(prov[0].state, "resolved");
        assert_eq!(prov[0].source, "EXIF");
        assert_eq!(prov[0].raw_field_name.as_deref(), Some("Model"));
        assert_eq!(prov[0].alternates.len(), 1);
        assert_eq!(prov[0].alternates[0].source, "XMP");
        assert_eq!(
            prov[0].alternates[0].field_name.as_deref(),
            Some("tiff:Model")
        );
        assert_eq!(prov[0].alternates[0].value, "NIKON D7500");
    }

    #[test]
    fn edited_jpeg_with_xmp_lightroom_preserves_nikon_capture_device() {
        let dir = std::env::temp_dir().join(format!("picturescan_meta_xmp_{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let path = dir.join("lr_export.jpg");

        // Build a minimal valid JPEG with an APP1 XMP segment carrying Nikon camera + Lightroom CreatorTool
        let mut img = image::RgbImage::new(16, 12);
        img.put_pixel(0, 0, image::Rgb([200, 100, 50]));
        let mut jpeg = Vec::new();
        img.write_to(&mut Cursor::new(&mut jpeg), image::ImageFormat::Jpeg)
            .unwrap();

        let xmp_xml = r#"<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#"><rdf:Description tiff:Make="NIKON CORPORATION" tiff:Model="NIKON D5000" xmp:CreatorTool="Adobe Photoshop Lightroom Classic 14.0" crs:HasSettings="True"/></rdf:RDF></x:xmpmeta>"#;
        let mut app1_payload = b"http://ns.adobe.com/xap/1.0/\0".to_vec();
        app1_payload.extend_from_slice(xmp_xml.as_bytes());
        let seg_len = (app1_payload.len() + 2) as u16;

        let mut with_xmp = Vec::new();
        with_xmp.extend_from_slice(&jpeg[..2]); // SOI
        with_xmp.extend_from_slice(&[0xFF, 0xE1]);
        with_xmp.extend_from_slice(&seg_len.to_be_bytes());
        with_xmp.extend_from_slice(&app1_payload);
        with_xmp.extend_from_slice(&jpeg[2..]);
        std::fs::write(&path, &with_xmp).unwrap();

        let intel = extract_rich_metadata(&path, None);
        assert_eq!(intel.rich.extraction_status, ExtractionStatus::Complete);
        assert_eq!(intel.camera.as_deref(), Some("Nikon D5000"));
        assert_eq!(
            intel.editing_software.as_deref(),
            Some("Adobe Lightroom Classic 14.0")
        );
        assert!(intel.rich.sources.contains(&"XMP".to_string()));
        assert_eq!(
            intel
                .rich
                .capture_device
                .as_ref()
                .and_then(|d| d.normalized_manufacturer.as_deref()),
            Some("Nikon")
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn editing_software_only_never_fabricates_capture_device() {
        let dir =
            std::env::temp_dir().join(format!("picturescan_meta_sw_only_{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let path = dir.join("ps_only.jpg");

        let img = image::RgbImage::new(8, 8);
        let mut jpeg = Vec::new();
        img.write_to(&mut Cursor::new(&mut jpeg), image::ImageFormat::Jpeg)
            .unwrap();

        let xmp_xml = r#"<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#"><rdf:Description xmp:CreatorTool="Adobe Photoshop 2026" tiff:Software="Adobe Photoshop 2026"/></rdf:RDF></x:xmpmeta>"#;
        let mut app1_payload = b"http://ns.adobe.com/xap/1.0/\0".to_vec();
        app1_payload.extend_from_slice(xmp_xml.as_bytes());
        let seg_len = (app1_payload.len() + 2) as u16;

        let mut with_xmp = Vec::new();
        with_xmp.extend_from_slice(&jpeg[..2]);
        with_xmp.extend_from_slice(&[0xFF, 0xE1]);
        with_xmp.extend_from_slice(&seg_len.to_be_bytes());
        with_xmp.extend_from_slice(&app1_payload);
        with_xmp.extend_from_slice(&jpeg[2..]);
        std::fs::write(&path, &with_xmp).unwrap();

        let intel = extract_rich_metadata(&path, None);
        assert_eq!(
            intel.camera, None,
            "must never substitute Photoshop for camera"
        );
        assert!(intel.rich.capture_device.is_none());
        assert_eq!(
            intel.editing_software.as_deref(),
            Some("Adobe Photoshop 2026")
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn icc_profile_and_corrupted_truncated_and_cancelled_handling() {
        let dir =
            std::env::temp_dir().join(format!("picturescan_meta_edge_{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);

        // 1. Minimal ICC profile with 'acsp' signature and ASCII 'desc' tag ("Display P3")
        let mut icc = vec![0u8; 200];
        icc[36..40].copy_from_slice(b"acsp");
        icc[128..132].copy_from_slice(&1u32.to_be_bytes()); // 1 tag
        icc[132..136].copy_from_slice(b"desc");
        icc[136..140].copy_from_slice(&144u32.to_be_bytes()); // offset
        icc[140..144].copy_from_slice(&32u32.to_be_bytes()); // size
        icc[144..148].copy_from_slice(b"desc");
        let label = b"Display P3\0";
        icc[152..156].copy_from_slice(&(label.len() as u32).to_be_bytes());
        icc[156..156 + label.len()].copy_from_slice(label);
        assert_eq!(parse_icc_description(&icc).as_deref(), Some("Display P3"));

        // 2. Truncated / corrupted file does not panic and marks unsupported
        let corrupt = dir.join("corrupt.jpg");
        std::fs::write(&corrupt, b"\xFF\xD8\xFF\xE1\x00\x05bad").unwrap();
        let corrupt_intel = extract_rich_metadata(&corrupt, None);
        assert_eq!(
            corrupt_intel.rich.extraction_status,
            ExtractionStatus::Unsupported
        );
        assert!(corrupt_intel.camera.is_none());

        // 3. Cancellation flag short-circuits extraction cleanly
        let cancel = AtomicBool::new(true);
        let cancelled_intel = extract_rich_metadata(&corrupt, Some(&cancel));
        assert_eq!(
            cancelled_intel.rich.extraction_status,
            ExtractionStatus::NotInspected
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn png_text_and_xmp_chunks_preserve_camera_and_software() {
        let dir = std::env::temp_dir().join(format!("picturescan_meta_png_{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let path = dir.join("edited.png");

        let img = image::RgbImage::new(8, 8);
        let mut png_bytes = Vec::new();
        img.write_to(&mut Cursor::new(&mut png_bytes), image::ImageFormat::Png)
            .unwrap();

        // Inject a tEXt chunk ("Software\0Adobe Photoshop 2026") right after IHDR (offset 33)
        let text_data = b"Software\0Adobe Photoshop 2026";
        let mut text_chunk = Vec::new();
        text_chunk.extend_from_slice(&(text_data.len() as u32).to_be_bytes());
        text_chunk.extend_from_slice(b"tEXt");
        text_chunk.extend_from_slice(text_data);
        text_chunk.extend_from_slice(&0u32.to_be_bytes()); // CRC not checked by scanner

        // Inject an uncompressed iTXt chunk carrying XMP with Canon camera
        let xmp = r#"<x:xmpmeta><rdf:RDF><rdf:Description tiff:Make="Canon" tiff:Model="Canon EOS 700D"/></rdf:RDF></x:xmpmeta>"#;
        let mut itxt_data = b"XML:com.adobe.xmp\0\0\0\0\0".to_vec();
        itxt_data.extend_from_slice(xmp.as_bytes());
        let mut itxt_chunk = Vec::new();
        itxt_chunk.extend_from_slice(&(itxt_data.len() as u32).to_be_bytes());
        itxt_chunk.extend_from_slice(b"iTXt");
        itxt_chunk.extend_from_slice(&itxt_data);
        itxt_chunk.extend_from_slice(&0u32.to_be_bytes());

        let mut combined = Vec::new();
        combined.extend_from_slice(&png_bytes[..33]);
        combined.extend_from_slice(&text_chunk);
        combined.extend_from_slice(&itxt_chunk);
        combined.extend_from_slice(&png_bytes[33..]);
        std::fs::write(&path, &combined).unwrap();

        let intel = extract_rich_metadata(&path, None);
        assert_eq!(intel.camera.as_deref(), Some("Canon EOS 700D"));
        assert_eq!(
            intel.editing_software.as_deref(),
            Some("Adobe Photoshop 2026")
        );
        assert!(intel.rich.sources.contains(&"PNG".to_string()));
        assert!(intel.rich.sources.contains(&"XMP".to_string()));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn camera_alias_resolution_covers_all_required_field_variants_and_partial_cases() {
        let cand = |source: &str, field: &str, val: &str| CameraAliasCandidate {
            source: source.into(),
            raw_field_name: field.into(),
            value: val.into(),
        };

        // 1. Camera maker + Camera model (concrete Canon EOS R8 example)
        let mut prov = Vec::new();
        let dev = resolve_camera_from_aliases(
            &[
                cand("EXIF", "Camera maker", "Canon"),
                cand("EXIF", "Camera model", "Canon EOS R8"),
            ],
            None,
            None,
            &mut prov,
        )
        .expect("Camera maker + Camera model must resolve");
        assert_eq!(dev.display_name.as_deref(), Some("Canon EOS R8"));
        assert_eq!(dev.normalized_manufacturer.as_deref(), Some("Canon"));
        assert_eq!(dev.normalized_model.as_deref(), Some("Canon EOS R8"));

        // 2. Manufacturer + Camera Name
        let mut prov = Vec::new();
        let dev = resolve_camera_from_aliases(
            &[
                cand("XMP", "Manufacturer", "SONY"),
                cand("XMP", "Camera Name", "ILCE-7M4"),
            ],
            None,
            None,
            &mut prov,
        )
        .unwrap();
        assert_eq!(dev.display_name.as_deref(), Some("Sony ILCE-7M4"));
        assert_eq!(dev.normalized_manufacturer.as_deref(), Some("Sony"));

        // 3. Make only & Camera maker only
        let mut prov = Vec::new();
        let make_only = resolve_camera_from_aliases(
            &[cand("EXIF", "Make", "NIKON CORPORATION")],
            None,
            None,
            &mut prov,
        )
        .unwrap();
        assert_eq!(make_only.display_name.as_deref(), Some("Nikon"));
        assert!(make_only.normalized_model.is_none());

        let maker_only = resolve_camera_from_aliases(
            &[cand("PNG", "Camera maker", "Canon")],
            None,
            None,
            &mut prov,
        )
        .unwrap();
        assert_eq!(maker_only.display_name.as_deref(), Some("Canon"));

        // 4. Model only, Camera model only, and UniqueCameraModel only
        let model_only = resolve_camera_from_aliases(
            &[cand("EXIF", "Model", "Nikon D5000")],
            None,
            None,
            &mut prov,
        )
        .unwrap();
        assert_eq!(model_only.display_name.as_deref(), Some("Nikon D5000"));

        let cam_model_only = resolve_camera_from_aliases(
            &[cand("XMP", "Camera model", "Canon EOS 700D")],
            None,
            None,
            &mut prov,
        )
        .unwrap();
        assert_eq!(
            cam_model_only.display_name.as_deref(),
            Some("Canon EOS 700D")
        );

        let unique_only = resolve_camera_from_aliases(
            &[cand("RAW", "UniqueCameraModel", "Fujifilm X-T5")],
            None,
            None,
            &mut prov,
        )
        .unwrap();
        assert_eq!(unique_only.display_name.as_deref(), Some("Fujifilm X-T5"));
        assert_eq!(unique_only.source.as_deref(), Some("RAW"));

        // 5. Duplicate aliases containing the same device produce ONE clean device with zero conflicts
        let mut dup_prov = Vec::new();
        let dup_dev = resolve_camera_from_aliases(
            &[
                cand("EXIF", "EXIF:Make", "Canon"),
                cand("XMP", "Camera maker", "Canon Inc."),
                cand("EXIF", "EXIF:Model", "Canon EOS R8"),
                cand("XMP", "Camera Model Name", "Canon EOS R8"),
                cand("RAW", "UniqueCameraModel", "Canon EOS R8"),
            ],
            None,
            None,
            &mut dup_prov,
        )
        .unwrap();
        assert_eq!(dup_dev.display_name.as_deref(), Some("Canon EOS R8"));
        assert!(
            dup_prov.iter().all(|p| p.alternates.is_empty()),
            "equivalent duplicate aliases must not be flagged as conflicts"
        );
    }

    #[test]
    fn png_camera_maker_and_camera_model_aliases_extracted_end_to_end() {
        let dir =
            std::env::temp_dir().join(format!("picturescan_meta_alias_png_{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let path = dir.join("canon_r8.png");

        let img = image::RgbImage::new(8, 8);
        let mut png_bytes = Vec::new();
        img.write_to(&mut Cursor::new(&mut png_bytes), image::ImageFormat::Png)
            .unwrap();

        let make_chunk = |k: &str, v: &str| {
            let mut data = Vec::new();
            data.extend_from_slice(k.as_bytes());
            data.push(0);
            data.extend_from_slice(v.as_bytes());
            let mut chunk = Vec::new();
            chunk.extend_from_slice(&(data.len() as u32).to_be_bytes());
            chunk.extend_from_slice(b"tEXt");
            chunk.extend_from_slice(&data);
            chunk.extend_from_slice(&0u32.to_be_bytes());
            chunk
        };

        let mut combined = Vec::new();
        combined.extend_from_slice(&png_bytes[..33]);
        combined.extend_from_slice(&make_chunk("Camera maker", "Canon"));
        combined.extend_from_slice(&make_chunk("Camera model", "Canon EOS R8"));
        combined.extend_from_slice(&make_chunk("Software", "Adobe Photoshop 2026"));
        combined.extend_from_slice(&png_bytes[33..]);
        std::fs::write(&path, &combined).unwrap();

        let intel = extract_rich_metadata(&path, None);
        assert_eq!(intel.camera.as_deref(), Some("Canon EOS R8"));
        assert_eq!(
            intel
                .rich
                .capture_device
                .as_ref()
                .and_then(|d| d.normalized_manufacturer.as_deref()),
            Some("Canon")
        );
        assert_eq!(
            intel.editing_software.as_deref(),
            Some("Adobe Photoshop 2026")
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn native_hdr_recognition_covers_all_eight_scenarios_and_rejects_wide_gamut_alone() {
        let dir = std::env::temp_dir().join(format!("picturescan_meta_hdr_{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);

        let make_base_jpeg = || {
            let img = image::RgbImage::new(8, 8);
            let mut jpeg = Vec::new();
            img.write_to(&mut Cursor::new(&mut jpeg), image::ImageFormat::Jpeg)
                .unwrap();
            jpeg
        };

        let inject_jpeg_segment = |jpeg: &[u8], marker: u8, payload: &[u8]| {
            let seg_len = (payload.len() + 2) as u16;
            let mut out = Vec::new();
            out.extend_from_slice(&jpeg[..2]);
            out.extend_from_slice(&[0xFF, marker]);
            out.extend_from_slice(&seg_len.to_be_bytes());
            out.extend_from_slice(payload);
            out.extend_from_slice(&jpeg[2..]);
            out
        };

        // Scenario 1: Original camera HDR capture + Apple MakerNotes HDRHeadroom > 1.0 (no editing software)
        {
            let mut mn = Vec::new();
            mn.extend_from_slice(b"Apple iOS\0");
            mn.extend_from_slice(&[0x00, 0x01, 0x4D, 0x4D]); // header + big-endian "MM" up to IFD at offset 14
            mn.extend_from_slice(&2u16.to_be_bytes()); // 2 IFD entries
            let rat_off = (14 + 2 + 2 * 12) as u32;
            // Tag 0x0021 (HDRImageType = 3)
            mn.extend_from_slice(&0x0021u16.to_be_bytes());
            mn.extend_from_slice(&4u16.to_be_bytes());
            mn.extend_from_slice(&1u32.to_be_bytes());
            mn.extend_from_slice(&3u32.to_be_bytes());
            // Tag 0x0030 (HDRHeadroom = 250 / 100 = 2.50 > 1.0)
            mn.extend_from_slice(&0x0030u16.to_be_bytes());
            mn.extend_from_slice(&5u16.to_be_bytes());
            mn.extend_from_slice(&1u32.to_be_bytes());
            mn.extend_from_slice(&rat_off.to_be_bytes());
            mn.extend_from_slice(&250u32.to_be_bytes());
            mn.extend_from_slice(&100u32.to_be_bytes());

            let mut cap = false;
            let mut enc = false;
            let mut ev = Vec::new();
            inspect_makernote_hdr(&mn, Some("Apple"), &mut cap, &mut enc, &mut ev);
            assert!(cap && enc && ev.len() == 2);

            // Negative case (4.2.1): SDR iPhone photo with HDRHeadroom == 1.0 (or 0.0) in little-endian "II"
            // must NOT be misclassified as native HDR output encoding.
            let mut mn_sdr = Vec::new();
            mn_sdr.extend_from_slice(b"Apple iOS\0");
            mn_sdr.extend_from_slice(&[0x00, 0x01, 0x49, 0x49]); // little-endian "II"
            mn_sdr.extend_from_slice(&1u16.to_le_bytes());
            let sdr_rat_off = (14 + 2 + 12) as u32;
            mn_sdr.extend_from_slice(&0x0030u16.to_le_bytes());
            mn_sdr.extend_from_slice(&5u16.to_le_bytes());
            mn_sdr.extend_from_slice(&1u32.to_le_bytes());
            mn_sdr.extend_from_slice(&sdr_rat_off.to_le_bytes());
            mn_sdr.extend_from_slice(&100u32.to_le_bytes());
            mn_sdr.extend_from_slice(&100u32.to_le_bytes()); // 1.0 (SDR)

            let mut cap2 = false;
            let mut enc2 = false;
            let mut ev2 = Vec::new();
            inspect_makernote_hdr(&mn_sdr, Some("Apple"), &mut cap2, &mut enc2, &mut ev2);
            assert!(!cap2 && !enc2 && ev2.is_empty());
        }

        // Scenario 2: Original camera photo with HDR encoding (PNG cICP PQ = 16) and NO editing metadata
        {
            let p = dir.join("native_pq.png");
            let img = image::RgbImage::new(8, 8);
            let mut png = Vec::new();
            img.write_to(&mut Cursor::new(&mut png), image::ImageFormat::Png)
                .unwrap();
            let mut cicp = Vec::new();
            cicp.extend_from_slice(&4u32.to_be_bytes());
            cicp.extend_from_slice(b"cICP");
            cicp.extend_from_slice(&[9, 16, 0, 1]); // BT.2020 primaries, PQ (16) transfer
            cicp.extend_from_slice(&0u32.to_be_bytes());
            let mut combined = Vec::new();
            combined.extend_from_slice(&png[..33]);
            combined.extend_from_slice(&cicp);
            combined.extend_from_slice(&png[33..]);
            std::fs::write(&p, &combined).unwrap();

            let intel = extract_rich_metadata(&p, None);
            assert!(intel.editing_software.is_none());
            let hdr = intel.rich.hdr.expect("hdr info");
            assert_eq!(hdr.status, HdrStatus::Hdr);
            assert!(hdr.is_hdr && hdr.hdr_output_encoding);
            assert_eq!(hdr.transfer_function.as_deref(), Some("PQ (SMPTE ST 2084)"));
        }

        // Scenario 3: Original RAW (.cr3) containing native HDR PQ colr/nclx (no editing software)
        {
            let p = dir.join("canon_hdr_pq.cr3");
            let mut cr3 = b"\x00\x00\x00\x18ftypcrx ".to_vec();
            cr3.extend_from_slice(b"colrnclx");
            cr3.extend_from_slice(&9u16.to_be_bytes()); // BT.2020
            cr3.extend_from_slice(&16u16.to_be_bytes()); // PQ (ST 2084)
            cr3.extend_from_slice(&9u16.to_be_bytes());
            std::fs::write(&p, &cr3).unwrap();

            let intel = extract_rich_metadata(&p, None);
            assert!(intel.editing_software.is_none());
            let hdr = intel.rich.hdr.expect("hdr info");
            assert_eq!(hdr.status, HdrStatus::Hdr);
            assert!(hdr.is_hdr);
            assert_eq!(hdr.transfer_function.as_deref(), Some("PQ (SMPTE ST 2084)"));
            assert!(hdr.evidence.iter().any(|e| e.source == "RAW"));
        }

        // Scenario 4: Original HEIF / HEIC HDR photo (HLG transfer=18 + Apple HDR gain map)
        {
            let p = dir.join("iphone_native.heic");
            let mut heic = b"\x00\x00\x00\x18ftypheic".to_vec();
            heic.extend_from_slice(b"colrnclx");
            heic.extend_from_slice(&9u16.to_be_bytes());
            heic.extend_from_slice(&18u16.to_be_bytes()); // HLG (ARIB STD-B67)
            heic.extend_from_slice(&9u16.to_be_bytes());
            heic.extend_from_slice(b"urn:com:apple:photo:2020:aux:hdrgainmap");
            std::fs::write(&p, &heic).unwrap();

            let intel = extract_rich_metadata(&p, None);
            assert!(intel.editing_software.is_none());
            let hdr = intel.rich.hdr.expect("hdr info");
            assert_eq!(hdr.status, HdrStatus::Hdr);
            assert!(hdr.is_hdr && hdr.has_gain_map);
            assert_eq!(hdr.transfer_function.as_deref(), Some("HLG (ARIB STD-B67)"));
            assert_eq!(hdr.gain_map_format.as_deref(), Some("Apple HDR Gain Map"));
        }

        // Scenario 5: Original JPEG containing native HDR gain-map (APP2 ISO 21496-1 + XMP hdrgm, no software)
        {
            let p = dir.join("ultrahdr_native.jpg");
            let base = make_base_jpeg();
            let with_app2 =
                inject_jpeg_segment(&base, 0xE2, b"urn:iso:std:iso:ts:21496:-1\0\x00\x00");
            let mut app1 = b"http://ns.adobe.com/xap/1.0/\0".to_vec();
            app1.extend_from_slice(
                br#"<x:xmpmeta><rdf:RDF><rdf:Description xmlns:hdrgm="http://ns.adobe.com/hdr-gain-map/1.0/" hdrgm:Version="1.0" hdrgm:GainMapMax="2.3"/></rdf:RDF></x:xmpmeta>"#,
            );
            let final_jpg = inject_jpeg_segment(&with_app2, 0xE1, &app1);
            std::fs::write(&p, &final_jpg).unwrap();

            let intel = extract_rich_metadata(&p, None);
            assert!(intel.editing_software.is_none());
            let hdr = intel.rich.hdr.expect("hdr info");
            assert_eq!(hdr.status, HdrStatus::Hdr);
            assert!(hdr.is_hdr && hdr.has_gain_map);
        }

        // Scenario 6: Original camera HDR capture producing an SDR output
        {
            let p = dir.join("hdr_capture_sdr_out.jpg");
            let base = make_base_jpeg();
            let mut app1 = b"http://ns.adobe.com/xap/1.0/\0".to_vec();
            app1.extend_from_slice(
                br#"<x:xmpmeta><rdf:RDF><rdf:Description tiff:Make="Nikon" tiff:Model="Nikon Z8" exif:CustomRendered="3"/></rdf:RDF></x:xmpmeta>"#,
            );
            std::fs::write(&p, inject_jpeg_segment(&base, 0xE1, &app1)).unwrap();

            let intel = extract_rich_metadata(&p, None);
            let hdr = intel.rich.hdr.expect("hdr info");
            assert_eq!(hdr.status, HdrStatus::HdrCaptureSdrOutput);
            assert!(!hdr.is_hdr);
            assert!(hdr.hdr_capture_mode);
            assert!(!hdr.hdr_output_encoding);
        }

        // Scenario 7: SDR photo processed into HDR in Lightroom with HDR gain map output,
        // AND negative check that standalone `crs:HDREditMode="1"` without HDR output encoding
        // does NOT misclassify an SDR export as native HDR (4.2.2).
        {
            let p = dir.join("sdr_to_hdr_lr.jpg");
            let base = make_base_jpeg();
            let mut app1 = b"http://ns.adobe.com/xap/1.0/\0".to_vec();
            app1.extend_from_slice(
                br#"<x:xmpmeta><rdf:RDF><rdf:Description tiff:Make="Canon" tiff:Model="Canon EOS R5" xmp:CreatorTool="Adobe Photoshop Lightroom Classic 14.0" crs:HDREditMode="1" hdrgm:Version="1.0"/></rdf:RDF></x:xmpmeta>"#,
            );
            std::fs::write(&p, inject_jpeg_segment(&base, 0xE1, &app1)).unwrap();

            let intel = extract_rich_metadata(&p, None);
            let hdr = intel.rich.hdr.expect("hdr info");
            assert_eq!(hdr.status, HdrStatus::Hdr);
            assert_eq!(intel.camera.as_deref(), Some("Canon EOS R5"));
            assert_eq!(
                intel.editing_software.as_deref(),
                Some("Adobe Lightroom Classic 14.0")
            );

            // Standalone crs:HDREditMode="1" on an SDR export (no gain map / PQ / HLG)
            let p_sdr_export = dir.join("lr_hdr_edit_sdr_export.jpg");
            let mut app1_sdr = b"http://ns.adobe.com/xap/1.0/\0".to_vec();
            app1_sdr.extend_from_slice(
                br#"<x:xmpmeta><rdf:RDF><rdf:Description tiff:Make="Canon" tiff:Model="Canon EOS R5" crs:HDREditMode="1"/></rdf:RDF></x:xmpmeta>"#,
            );
            std::fs::write(&p_sdr_export, inject_jpeg_segment(&base, 0xE1, &app1_sdr)).unwrap();
            let intel_sdr = extract_rich_metadata(&p_sdr_export, None);
            let hdr_sdr = intel_sdr.rich.hdr.expect("hdr info");
            assert_eq!(hdr_sdr.status, HdrStatus::Unknown);
            assert!(!hdr_sdr.is_hdr);
        }

        // Scenario 8: HDR image subsequently edited in Photoshop (both native HDR evidence and Photoshop preserved)
        {
            let p = dir.join("hdr_edited_ps.jpg");
            let base = make_base_jpeg();
            let mut app1 = b"http://ns.adobe.com/xap/1.0/\0".to_vec();
            app1.extend_from_slice(
                br#"<x:xmpmeta><rdf:RDF><rdf:Description tiff:Make="Sony" tiff:Model="ILCE-7M4" exif:CustomRendered="3" hdrgm:Version="1.0" xmp:CreatorTool="Adobe Photoshop 2026"/></rdf:RDF></x:xmpmeta>"#,
            );
            std::fs::write(&p, inject_jpeg_segment(&base, 0xE1, &app1)).unwrap();

            let intel = extract_rich_metadata(&p, None);
            let hdr = intel.rich.hdr.expect("hdr info");
            assert_eq!(hdr.status, HdrStatus::Hdr);
            assert!(hdr.hdr_capture_mode && hdr.hdr_output_encoding && hdr.has_gain_map);
            assert_eq!(intel.camera.as_deref(), Some("Sony ILCE-7M4"));
            assert_eq!(
                intel.editing_software.as_deref(),
                Some("Adobe Photoshop 2026")
            );
        }

        // Negative rule: Wide color gamut alone (Display P3 SDR) must NOT be classified as HDR
        {
            let mut icc = vec![0u8; 200];
            icc[36..40].copy_from_slice(b"acsp");
            assert_eq!(detect_icc_hdr_transfer(&icc, Some("Display P3")), None);
            assert_eq!(
                detect_icc_hdr_transfer(&icc, Some("Adobe RGB (1998)")),
                None
            );
            assert_eq!(
                detect_icc_hdr_transfer(&icc, Some("Display P3 PQ")).as_deref(),
                Some("PQ (SMPTE ST 2084)")
            );

            let plain = dir.join("plain_sdr.jpg");
            std::fs::write(&plain, make_base_jpeg()).unwrap();
            let intel = extract_rich_metadata(&plain, None);
            let hdr = intel.rich.hdr.expect("hdr info");
            assert_eq!(hdr.status, HdrStatus::Unknown);
            assert!(!hdr.is_hdr);
        }

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn tolerant_exif_fallback_reads_lightroom_overlapped_exif_ifd() {
        // Reproduce Adobe Lightroom Classic 15.1 EXIF layout where ExifIFD omits/overlaps
        // its trailing 4-byte NextIFD pointer with the first tag's rational value.
        let mut tiff = Vec::new();
        tiff.extend_from_slice(b"MM"); // Big-endian
        tiff.extend_from_slice(&0x002Au16.to_be_bytes());
        tiff.extend_from_slice(&8u32.to_be_bytes()); // IFD0 offset = 8

        // IFD0: 4 entries (Make, Model, Software, ExifIFD) -> 2 + 4*12 + 4 = 54 bytes (8..62)
        tiff.extend_from_slice(&4u16.to_be_bytes());
        let make = b"SONY\0";
        let model = b"ILCE-7M3\0";
        let sw = b"Adobe Photoshop Lightroom Classic 15.1\0";
        let make_off = 62u32;
        let model_off = make_off + make.len() as u32;
        let sw_off = model_off + model.len() as u32;
        let exif_ifd_off = sw_off + sw.len() as u32;

        let push_entry = |buf: &mut Vec<u8>, tag: u16, typ: u16, count: u32, val: u32| {
            buf.extend_from_slice(&tag.to_be_bytes());
            buf.extend_from_slice(&typ.to_be_bytes());
            buf.extend_from_slice(&count.to_be_bytes());
            buf.extend_from_slice(&val.to_be_bytes());
        };
        push_entry(&mut tiff, 0x010F, 2, make.len() as u32, make_off);
        push_entry(&mut tiff, 0x0110, 2, model.len() as u32, model_off);
        push_entry(&mut tiff, 0x0131, 2, sw.len() as u32, sw_off);
        push_entry(&mut tiff, 0x8769, 4, 1, exif_ifd_off);
        tiff.extend_from_slice(&0u32.to_be_bytes()); // IFD0 NextIFD = 0

        tiff.extend_from_slice(make);
        tiff.extend_from_slice(model);
        tiff.extend_from_slice(sw);
        assert_eq!(tiff.len() as u32, exif_ifd_off);

        // ExifIFD: 5 entries (ExposureTime, FNumber, ISO, FocalLength, FocalLength35mm)
        // Intentionally NO 4-byte NextIFD zero — rational data starts immediately at exif_ifd_off + 2 + 5*12!
        let rat_off = exif_ifd_off + 2 + 5 * 12;
        tiff.extend_from_slice(&5u16.to_be_bytes());
        push_entry(&mut tiff, 0x829A, 5, 1, rat_off); // ExposureTime 1/320
        push_entry(&mut tiff, 0x829D, 5, 1, rat_off + 8); // FNumber 5/1
        push_entry(&mut tiff, 0x8827, 3, 1, 320u32 << 16); // ISO 320 (big-endian SHORT in upper 16 bits)
        push_entry(&mut tiff, 0x920A, 5, 1, rat_off + 16); // FocalLength 31/1
        push_entry(&mut tiff, 0xA405, 3, 1, 30u32 << 16); // 35mm equiv 30
        // Values immediately overlap where NextIFD would be:
        tiff.extend_from_slice(&1u32.to_be_bytes());
        tiff.extend_from_slice(&320u32.to_be_bytes());
        tiff.extend_from_slice(&5u32.to_be_bytes());
        tiff.extend_from_slice(&1u32.to_be_bytes());
        tiff.extend_from_slice(&31u32.to_be_bytes());
        tiff.extend_from_slice(&1u32.to_be_bytes());

        // Embed into a real JPEG APP1 Exif segment and run full extract_rich_metadata
        let dir = std::env::temp_dir().join(format!(
            "picturescan_lr_overlapped_exif_{}",
            std::process::id()
        ));
        let _ = std::fs::create_dir_all(&dir);
        let path = dir.join("lr15_sony.jpg");

        let img = image::RgbImage::new(8, 8);
        let mut jpeg = Vec::new();
        img.write_to(&mut Cursor::new(&mut jpeg), image::ImageFormat::Jpeg)
            .unwrap();
        let mut app1 = b"Exif\0\0".to_vec();
        app1.extend_from_slice(&tiff);
        let seg_len = (app1.len() + 2) as u16;
        let mut full = Vec::new();
        full.extend_from_slice(&jpeg[..2]);
        full.extend_from_slice(&[0xFF, 0xE1]);
        full.extend_from_slice(&seg_len.to_be_bytes());
        full.extend_from_slice(&app1);
        full.extend_from_slice(&jpeg[2..]);
        std::fs::write(&path, &full).unwrap();

        let intel = extract_rich_metadata(&path, None);
        assert_eq!(intel.camera.as_deref(), Some("Sony ILCE-7M3"));
        assert_eq!(
            intel.editing_software.as_deref(),
            Some("Adobe Lightroom Classic 15.1")
        );
        let settings = intel.rich.camera_settings.expect("camera settings");
        assert_eq!(settings.exposure_time.as_deref(), Some("1/320 s"));
        assert_eq!(settings.f_number.as_deref(), Some("f/5"));
        assert_eq!(settings.iso, Some(320));
        assert_eq!(settings.focal_length.as_deref(), Some("31 mm"));
        assert_eq!(settings.focal_length_35mm.as_deref(), Some("30 mm"));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn tolerant_exif_fallback_extracts_gps_and_owner_name() {
        let mut tiff = Vec::new();
        tiff.extend_from_slice(b"MM");
        tiff.extend_from_slice(&0x002Au16.to_be_bytes());
        tiff.extend_from_slice(&8u32.to_be_bytes());

        let push_entry = |buf: &mut Vec<u8>, tag: u16, typ: u16, count: u32, val: u32| {
            buf.extend_from_slice(&tag.to_be_bytes());
            buf.extend_from_slice(&typ.to_be_bytes());
            buf.extend_from_slice(&count.to_be_bytes());
            buf.extend_from_slice(&val.to_be_bytes());
        };

        // IFD0: 3 entries (Make, ExifIFD, GPSIFD) -> 2 + 3*12 + 4 = 42 bytes (8..50)
        let make = b"Canon\0";
        let owner = b"Jane Photographer\0";
        let make_off = 50u32;
        let owner_off = make_off + make.len() as u32;
        let exif_ifd_off = owner_off + owner.len() as u32;
        // ExifIFD: 1 entry (CameraOwnerName 0xA430) -> 2 + 12 = 14 bytes
        let gps_ifd_off = exif_ifd_off + 14;
        // GPSIFD: 6 entries (LatRef, Lat, LonRef, Lon, AltRef, Alt) -> 2 + 6*12 = 74 bytes
        let gps_data_off = gps_ifd_off + 74;

        tiff.extend_from_slice(&3u16.to_be_bytes());
        push_entry(&mut tiff, 0x010F, 2, make.len() as u32, make_off);
        push_entry(&mut tiff, 0x8769, 4, 1, exif_ifd_off);
        push_entry(&mut tiff, 0x8825, 4, 1, gps_ifd_off);
        tiff.extend_from_slice(&0u32.to_be_bytes());

        tiff.extend_from_slice(make);
        tiff.extend_from_slice(owner);
        assert_eq!(tiff.len() as u32, exif_ifd_off);

        // ExifIFD
        tiff.extend_from_slice(&1u16.to_be_bytes());
        push_entry(&mut tiff, 0xA430, 2, owner.len() as u32, owner_off);
        assert_eq!(tiff.len() as u32, gps_ifd_off);

        // GPSIFD: 37°46'30" N, 122°25'10" W, Alt 15.5m
        tiff.extend_from_slice(&6u16.to_be_bytes());
        push_entry(&mut tiff, 0x0001, 2, 2, u32::from_be_bytes(*b"N\0\0\0"));
        push_entry(&mut tiff, 0x0002, 5, 3, gps_data_off);
        push_entry(&mut tiff, 0x0003, 2, 2, u32::from_be_bytes(*b"W\0\0\0"));
        push_entry(&mut tiff, 0x0004, 5, 3, gps_data_off + 24);
        push_entry(&mut tiff, 0x0005, 1, 1, 0);
        push_entry(&mut tiff, 0x0006, 5, 1, gps_data_off + 48);
        assert_eq!(tiff.len() as u32, gps_data_off);

        // Latitude: 37/1, 46/1, 30/1
        for (n, d) in [(37u32, 1u32), (46, 1), (30, 1)] {
            tiff.extend_from_slice(&n.to_be_bytes());
            tiff.extend_from_slice(&d.to_be_bytes());
        }
        // Longitude: 122/1, 25/1, 10/1
        for (n, d) in [(122u32, 1u32), (25, 1), (10, 1)] {
            tiff.extend_from_slice(&n.to_be_bytes());
            tiff.extend_from_slice(&d.to_be_bytes());
        }
        // Altitude: 155/10
        tiff.extend_from_slice(&155u32.to_be_bytes());
        tiff.extend_from_slice(&10u32.to_be_bytes());

        let parsed = parse_tolerant_tiff_exif(&tiff).expect("tolerant parse");
        assert_eq!(parsed.owner_name.as_deref(), Some("Jane Photographer"));
        let gps = parsed.gps.expect("gps extracted");
        assert!((gps.latitude - 37.775).abs() < 0.001);
        assert!((gps.longitude - (-122.419444)).abs() < 0.001);
        assert_eq!(gps.altitude_meters, Some(15.5));
    }

    #[test]
    fn extract_rich_metadata_verifies_real_ultrahdr_jpeg_with_libultrahdr() {
        let dir = std::env::temp_dir().join(format!(
            "picturescan_meta_libultrahdr_{}",
            std::process::id()
        ));
        let _ = std::fs::create_dir_all(&dir);

        // 1. Real Google libultrahdr-encoded Ultra HDR JPEG
        let uhdr_path = dir.join("real_ultrahdr.jpg");
        let uhdr_bytes = crate::ultrahdr::test_helpers::encode_sample_ultrahdr_jpeg(96, 64);
        std::fs::write(&uhdr_path, &uhdr_bytes).unwrap();

        let intel = extract_rich_metadata(&uhdr_path, None);
        assert_eq!(intel.width, Some(96));
        assert_eq!(intel.height, Some(64));
        assert!(intel.rich.sources.iter().any(|s| s == "libultrahdr"));

        let hdr = intel.rich.hdr.expect("expected HdrInfo");
        assert_eq!(hdr.status, HdrStatus::Hdr);
        assert!(hdr.is_hdr);
        assert!(hdr.has_gain_map);
        assert!(hdr.hdr_output_encoding);
        assert!(hdr.verified_by_libultrahdr);
        assert_eq!(
            hdr.gain_map_format.as_deref(),
            Some("Ultra HDR (libultrahdr verified)")
        );
        assert!(hdr.evidence.iter().any(|e| e.source == "libultrahdr"));

        let details = hdr.ultrahdr.expect("expected UltraHdrDetails");
        assert_eq!(details.base_width, 96);
        assert_eq!(details.base_height, 64);
        assert!(details.gainmap_width > 0);
        assert!(details.gainmap_height > 0);
        assert!(details.max_content_boost >= 1.0);
        assert!(details.peak_luminance_nits >= crate::ultrahdr::SDR_WHITE_NITS);

        // 2. Plain SDR JPEG must NOT be marked verified_by_libultrahdr or Hdr
        let sdr_path = dir.join("plain_sdr.jpg");
        let img = image::RgbImage::new(32, 32);
        let mut sdr_bytes = Vec::new();
        img.write_to(&mut Cursor::new(&mut sdr_bytes), image::ImageFormat::Jpeg)
            .unwrap();
        std::fs::write(&sdr_path, &sdr_bytes).unwrap();

        let sdr_intel = extract_rich_metadata(&sdr_path, None);
        let sdr_hdr = sdr_intel.rich.hdr.expect("expected HdrInfo");
        assert_eq!(sdr_hdr.status, HdrStatus::Unknown);
        assert!(!sdr_hdr.is_hdr);
        assert!(!sdr_hdr.verified_by_libultrahdr);
        assert!(sdr_hdr.ultrahdr.is_none());

        let _ = std::fs::remove_dir_all(&dir);
    }
}
