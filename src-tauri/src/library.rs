//! Photo library queries, pagination, favorites, format breakdown, and
//! Windows Explorer reveal helper.

use crate::error::AppError;
use rusqlite::{Connection, OptionalExtension, params, types::Value};
use serde::Serialize;

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PhotoItem {
    pub id: i64,
    pub folder_id: i64,
    pub folder_path: String,
    pub folder_name: String,
    pub path: String,
    pub file_name: String,
    pub extension: String,
    pub format_group: String,
    pub size_bytes: i64,
    pub width: Option<i64>,
    pub height: Option<i64>,
    pub modified_at: Option<i64>,
    pub taken_at: Option<i64>,
    pub camera: Option<String>,
    pub lens: Option<String>,
    pub editing_software: Option<String>,
    pub metadata_status: String,
    pub favorite: bool,
    pub duplicate: bool,
    pub content_hash: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LibraryFilterCounts {
    pub all: i64,
    pub favorites: i64,
    pub raw: i64,
    pub jpeg: i64,
    pub heic: i64,
    pub png: i64,
    pub webp: i64,
    pub other: i64,
    pub duplicates: i64,
    pub duplicate_groups: i64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PhotoPageResponse {
    pub items: Vec<PhotoItem>,
    pub total: i64,
    pub total_groups: Option<i64>,
    pub has_more: bool,
    pub next_cursor: Option<String>,
    pub counts: LibraryFilterCounts,
}

#[derive(Debug, Clone, Default)]
pub struct MetadataFilterParams<'a> {
    pub camera: Option<&'a str>,
    pub lens: Option<&'a str>,
    pub editing_software: Option<&'a str>,
    pub hdr_status: Option<&'a str>,
    pub metadata_status: Option<&'a str>,
    pub date_from: Option<i64>,
    pub date_to: Option<i64>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TimelineMonthBucket {
    pub year: i32,
    pub month: u32,
    pub count: i64,
    pub total_bytes: i64,
    pub cover_photo_id: Option<i64>,
    pub start_ts: i64,
    pub end_ts: i64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TimelineYearBucket {
    pub year: i32,
    pub count: i64,
    pub total_bytes: i64,
    pub cover_photo_id: Option<i64>,
    pub start_ts: i64,
    pub end_ts: i64,
    pub months: Vec<TimelineMonthBucket>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TimelineOverviewResponse {
    pub total_photos: i64,
    pub total_bytes: i64,
    pub undated_count: i64,
    pub years: Vec<TimelineYearBucket>,
    pub on_this_day: Vec<PhotoItem>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CatalogExportRow {
    pub id: i64,
    pub file_name: String,
    pub path: String,
    pub folder_name: String,
    pub extension: String,
    pub size_bytes: i64,
    pub width: Option<i64>,
    pub height: Option<i64>,
    pub taken_at: Option<i64>,
    pub modified_at: Option<i64>,
    pub camera: Option<String>,
    pub lens: Option<String>,
    pub editing_software: Option<String>,
    pub metadata_status: String,
    pub favorite: bool,
    pub content_hash: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DuplicateGroupItem {
    #[serde(flatten)]
    pub photo: PhotoItem,
    pub root_id: i64,
    pub root_label: String,
    pub root_path: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DuplicateGroup {
    pub content_hash: String,
    pub copy_count: i64,
    pub file_size_bytes: i64,
    pub total_bytes: i64,
    pub reclaimable_bytes: i64,
    pub items: Vec<DuplicateGroupItem>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DuplicateRootBreakdown {
    pub root_id: i64,
    pub root_label: String,
    pub root_path: String,
    pub copy_count: i64,
    pub group_count: i64,
    pub total_bytes: i64,
    pub reclaimable_bytes: i64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DuplicateGroupsResponse {
    pub groups: Vec<DuplicateGroup>,
    pub total_groups: i64,
    pub total_files: i64,
    pub total_bytes: i64,
    pub reclaimable_bytes: i64,
    pub has_more: bool,
    pub root_breakdown: Vec<DuplicateRootBreakdown>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct InsightBucket {
    pub label: String,
    pub count: i64,
    pub total_bytes: i64,
}

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MetadataHealthSummary {
    pub complete: i64,
    pub partial: i64,
    pub failed: i64,
    pub unsupported: i64,
    pub not_inspected: i64,
}

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HdrBreakdown {
    pub native_hdr: i64,
    pub hdr_capture_sdr: i64,
    pub standard_or_unknown: i64,
}

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct EditingWorkflowSummary {
    pub original_unedited: i64,
    pub edited_count: i64,
    pub top_software: Vec<InsightBucket>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MetadataInsightsResponse {
    pub total_photos: i64,
    pub total_bytes: i64,
    pub cameras: Vec<InsightBucket>,
    pub lenses: Vec<InsightBucket>,
    pub workflow: EditingWorkflowSummary,
    pub hdr: HdrBreakdown,
    pub health: MetadataHealthSummary,
    pub formats: Vec<FormatBreakdownItem>,
    pub roots_needing_deep_scan: Vec<i64>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RecycleDuplicateResult {
    pub deleted_photo_id: i64,
    pub remaining_in_group: i64,
    pub freed_bytes: i64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RenamePhotoResult {
    pub id: i64,
    pub path: String,
    pub file_name: String,
    pub extension: String,
    pub format_group: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BulkFileOpResult {
    pub succeeded: usize,
    pub skipped: usize,
    pub dest_dir: String,
    pub moved_ids: Vec<i64>,
    pub errors: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BulkRecycleResult {
    pub deleted_ids: Vec<i64>,
    pub freed_bytes: i64,
    pub failed_count: usize,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FormatBreakdownItem {
    pub label: String,
    pub count: i64,
    pub total_bytes: i64,
}

fn format_group_for_ext(ext: &str) -> &'static str {
    match ext.to_ascii_lowercase().as_str() {
        "arw" | "cr2" | "cr3" | "nef" | "nrw" | "raf" | "dng" | "srf" | "sr2" | "orf" | "rw2"
        | "pef" => "RAW",
        "jpg" | "jpeg" => "JPEG",
        "heic" | "heif" => "HEIC",
        "png" => "PNG",
        "webp" => "WEBP",
        "tiff" | "tif" => "TIFF",
        "bmp" => "BMP",
        "gif" => "GIF",
        _ => "OTHER",
    }
}

pub fn get_filter_counts(conn: &Connection) -> Result<LibraryFilterCounts, AppError> {
    let (all, favorites, raw, jpeg, heic, png, webp): (i64, i64, i64, i64, i64, i64, i64) =
        conn.query_row(
            "SELECT
                COUNT(*),
                COALESCE(SUM(CASE WHEN favorite = 1 THEN 1 ELSE 0 END), 0),
                COALESCE(SUM(CASE WHEN extension IN ('arw','cr2','cr3','nef','nrw','raf','dng','srf','sr2','orf','rw2','pef') THEN 1 ELSE 0 END), 0),
                COALESCE(SUM(CASE WHEN extension IN ('jpg','jpeg') THEN 1 ELSE 0 END), 0),
                COALESCE(SUM(CASE WHEN extension IN ('heic','heif') THEN 1 ELSE 0 END), 0),
                COALESCE(SUM(CASE WHEN extension = 'png' THEN 1 ELSE 0 END), 0),
                COALESCE(SUM(CASE WHEN extension = 'webp' THEN 1 ELSE 0 END), 0)
             FROM photos",
            [],
            |r| {
                Ok((
                    r.get(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    r.get(3)?,
                    r.get(4)?,
                    r.get(5)?,
                    r.get(6)?,
                ))
            },
        )?;

    let (duplicates, duplicate_groups): (i64, i64) = conn.query_row(
        "SELECT COALESCE(SUM(cnt), 0), COUNT(*) FROM (
             SELECT COUNT(*) AS cnt FROM photos
             WHERE content_hash IS NOT NULL AND content_hash != '' AND size_bytes > 0
             GROUP BY content_hash HAVING COUNT(*) > 1
         )",
        [],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    let other = (all - raw - jpeg - heic - png - webp).max(0);

    Ok(LibraryFilterCounts {
        all,
        favorites,
        raw,
        jpeg,
        heic,
        png,
        webp,
        other,
        duplicates,
        duplicate_groups,
    })
}

fn build_fts_match_expr(raw: &str) -> Option<String> {
    let tokens: Vec<String> = raw
        .split(|c: char| !c.is_alphanumeric() && c != '_')
        .filter(|s| !s.is_empty())
        .map(|s| format!("\"{}\"*", s.replace('"', "")))
        .collect();
    if tokens.is_empty() {
        None
    } else {
        Some(tokens.join(" AND "))
    }
}

/// Apply a comprehensive multi-term search query across all photo attributes:
/// FTS5 index (file_name, path, camera, lens, editing_software, extension, hdr_status,
/// metadata_status, content_hash, metadata_json), substring matches (folder, path,
/// dimensions, formatted date), and smart keywords (`raw`, `hdr`, `favorite`, `edited`).
fn apply_search_query(q: &str, conditions: &mut Vec<String>, values: &mut Vec<Value>) {
    for term in q.split_whitespace().take(12) {
        let like = format!("%{}%", term);
        let lower = term.to_ascii_lowercase();
        let mut ors: Vec<&str> = Vec::with_capacity(14);

        if let Some(fts_expr) = build_fts_match_expr(term) {
            ors.push("p.id IN (SELECT rowid FROM photos_fts WHERE photos_fts MATCH ?)");
            values.push(Value::Text(fts_expr));
        }

        ors.push("p.file_name LIKE ? COLLATE NOCASE");
        values.push(Value::Text(like.clone()));
        ors.push("f.name LIKE ? COLLATE NOCASE");
        values.push(Value::Text(like.clone()));
        ors.push("p.path LIKE ? COLLATE NOCASE");
        values.push(Value::Text(like.clone()));
        ors.push("COALESCE(p.camera, '') LIKE ? COLLATE NOCASE");
        values.push(Value::Text(like.clone()));
        ors.push("COALESCE(p.lens, '') LIKE ? COLLATE NOCASE");
        values.push(Value::Text(like.clone()));
        ors.push("COALESCE(p.editing_software, '') LIKE ? COLLATE NOCASE");
        values.push(Value::Text(like.clone()));
        ors.push("COALESCE(p.extension, '') LIKE ? COLLATE NOCASE");
        values.push(Value::Text(like.clone()));
        ors.push("strftime('%Y-%m-%d', COALESCE(p.taken_at, p.modified_at, p.indexed_at), 'unixepoch') LIKE ?");
        values.push(Value::Text(like.clone()));
        ors.push("(CAST(COALESCE(p.width, 0) AS TEXT) || 'x' || CAST(COALESCE(p.height, 0) AS TEXT)) LIKE ? COLLATE NOCASE");
        values.push(Value::Text(like));

        match lower.as_str() {
            "raw" => {
                ors.push("p.extension IN ('arw','cr2','cr3','nef','nrw','raf','dng','srf','sr2','orf','rw2','pef')");
            }
            "hdr" => {
                ors.push("p.hdr_status IN ('hdr', 'hdr_capture_sdr_output')");
            }
            "favorite" | "favorites" | "starred" => {
                ors.push("p.favorite = 1");
            }
            "edited" => {
                ors.push("(p.editing_software IS NOT NULL AND TRIM(p.editing_software) != '')");
            }
            _ => {}
        }

        conditions.push(format!("({})", ors.join(" OR ")));
    }
}

fn encode_cursor(sort: &str, item: &PhotoItem, sort_ts: i64) -> String {
    match sort {
        "name-asc" => format!("{}:{}", item.id, item.file_name),
        "size-desc" => format!("{}:{}", item.size_bytes, item.id),
        _ => format!("{}:{}", sort_ts, item.id),
    }
}

#[cfg(test)]
pub fn list_photos(
    conn: &Connection,
    query: Option<&str>,
    filter: Option<&str>,
    sort: Option<&str>,
    root_id: Option<i64>,
    limit: usize,
    offset: usize,
) -> Result<PhotoPageResponse, AppError> {
    list_photos_with_cursor(
        conn,
        query,
        filter,
        sort,
        root_id,
        None,
        limit,
        offset,
        None,
        Some(true),
    )
}

#[allow(dead_code, clippy::too_many_arguments)]
pub fn list_photos_with_cursor(
    conn: &Connection,
    query: Option<&str>,
    filter: Option<&str>,
    sort: Option<&str>,
    root_id: Option<i64>,
    folder_id: Option<i64>,
    limit: usize,
    offset: usize,
    cursor: Option<&str>,
    include_counts: Option<bool>,
) -> Result<PhotoPageResponse, AppError> {
    list_photos_with_filters(
        conn,
        query,
        filter,
        sort,
        root_id,
        folder_id,
        limit,
        offset,
        cursor,
        include_counts,
        &MetadataFilterParams::default(),
    )
}

fn append_editing_software_filter(
    conn: &Connection,
    sw: &str,
    conditions: &mut Vec<String>,
    values: &mut Vec<Value>,
) {
    match sw {
        "__original__" => {
            conditions
                .push("(p.editing_software IS NULL OR TRIM(p.editing_software) = '')".into());
        }
        "__edited__" => {
            conditions.push(
                "(p.editing_software IS NOT NULL AND TRIM(p.editing_software) != '')".into(),
            );
        }
        _ => {
            let mut matching_pairs: Vec<(String, String)> = Vec::new();
            if let Ok(mut stmt) = conn.prepare(
                "SELECT DISTINCT TRIM(editing_software), TRIM(COALESCE(camera, ''))
                 FROM photos
                 WHERE editing_software IS NOT NULL AND TRIM(editing_software) != ''",
            ) && let Ok(rows) = stmt.query_map([], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
            }) {
                for row in rows.flatten() {
                    let (raw_sw, raw_cam) = row;
                    let cam_opt = (!raw_cam.is_empty()).then_some(raw_cam.as_str());
                    if raw_sw.eq_ignore_ascii_case(sw)
                        || crate::metadata::format_software_or_firmware_label(&raw_sw, cam_opt)
                            .is_some_and(|(label, _)| label.eq_ignore_ascii_case(sw))
                    {
                        let pair = (raw_sw, raw_cam);
                        if !matching_pairs.contains(&pair) {
                            matching_pairs.push(pair);
                        }
                    }
                }
            }
            if matching_pairs.is_empty() {
                conditions.push("TRIM(COALESCE(p.editing_software, '')) = ?".into());
                values.push(Value::Text(sw.to_string()));
            } else {
                let clauses = vec![
                    "(TRIM(COALESCE(p.editing_software, '')) = ? AND TRIM(COALESCE(p.camera, '')) = ?)";
                    matching_pairs.len()
                ]
                .join(" OR ");
                conditions.push(format!("({})", clauses));
                for (raw_sw, raw_cam) in matching_pairs {
                    values.push(Value::Text(raw_sw));
                    values.push(Value::Text(raw_cam));
                }
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub fn list_photos_with_filters(
    conn: &Connection,
    query: Option<&str>,
    filter: Option<&str>,
    sort: Option<&str>,
    root_id: Option<i64>,
    folder_id: Option<i64>,
    limit: usize,
    offset: usize,
    cursor: Option<&str>,
    include_counts: Option<bool>,
    meta_filters: &MetadataFilterParams<'_>,
) -> Result<PhotoPageResponse, AppError> {
    let sort_key = sort.unwrap_or("date-desc");
    let mut base_conditions: Vec<String> = Vec::new();
    let mut base_values: Vec<Value> = Vec::new();

    if let Some(rid) = root_id {
        base_conditions.push("f.root_id = ?".into());
        base_values.push(Value::Integer(rid));
    }

    if let Some(fid) = folder_id {
        base_conditions.push("p.folder_id = ?".into());
        base_values.push(Value::Integer(fid));
    }

    if let Some(cam) = meta_filters.camera.map(str::trim).filter(|s| !s.is_empty()) {
        base_conditions.push("TRIM(COALESCE(p.camera, '')) = ?".into());
        base_values.push(Value::Text(cam.to_string()));
    }

    if let Some(lens) = meta_filters.lens.map(str::trim).filter(|s| !s.is_empty()) {
        base_conditions.push("TRIM(COALESCE(p.lens, '')) = ?".into());
        base_values.push(Value::Text(lens.to_string()));
    }

    if let Some(sw) = meta_filters
        .editing_software
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        append_editing_software_filter(conn, sw, &mut base_conditions, &mut base_values);
    }

    if let Some(hdr) = meta_filters
        .hdr_status
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        match hdr {
            "hdr" => {
                base_conditions.push("p.hdr_status = 'hdr'".into());
            }
            "hdr_capture_sdr_output" => {
                base_conditions.push("p.hdr_status = 'hdr_capture_sdr_output'".into());
            }
            "unknown" => {
                base_conditions.push(
                    "COALESCE(p.hdr_status, 'unknown') NOT IN ('hdr', 'hdr_capture_sdr_output')"
                        .into(),
                );
            }
            _ => {}
        }
    }

    if let Some(status) = meta_filters
        .metadata_status
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        base_conditions.push("COALESCE(p.metadata_status, 'not_inspected') = ?".into());
        base_values.push(Value::Text(status.to_string()));
    }

    if let Some(from_ts) = meta_filters.date_from {
        base_conditions.push("COALESCE(p.taken_at, p.modified_at, p.indexed_at) >= ?".into());
        base_values.push(Value::Integer(from_ts));
    }

    if let Some(to_ts) = meta_filters.date_to {
        base_conditions.push("COALESCE(p.taken_at, p.modified_at, p.indexed_at) <= ?".into());
        base_values.push(Value::Integer(to_ts));
    }

    if let Some(q) = query.map(str::trim).filter(|s| !s.is_empty()) {
        apply_search_query(q, &mut base_conditions, &mut base_values);
    }

    match filter.unwrap_or("all") {
        "favorites" => base_conditions.push("p.favorite = 1".into()),
        "RAW" => base_conditions.push(
            "p.extension IN ('arw','cr2','cr3','nef','nrw','raf','dng','srf','sr2','orf','rw2','pef')".into(),
        ),
        "JPEG" => base_conditions.push("p.extension IN ('jpg','jpeg')".into()),
        "HEIC" => base_conditions.push("p.extension IN ('heic','heif')".into()),
        "PNG" => base_conditions.push("p.extension = 'png'".into()),
        "WEBP" => base_conditions.push("p.extension = 'webp'".into()),
        "OTHER" => base_conditions.push(
            "(p.extension IS NULL OR p.extension NOT IN ('arw','cr2','cr3','nef','nrw','raf','dng','srf','sr2','orf','rw2','pef','jpg','jpeg','heic','heif','png','webp'))".into(),
        ),
        "duplicates" => base_conditions.push("dup.content_hash IS NOT NULL".into()),
        _ => {}
    }

    let base_where = if base_conditions.is_empty() {
        String::new()
    } else {
        format!("WHERE {}", base_conditions.join(" AND "))
    };

    // Duplicate group pagination: paginate whole `content_hash` groups via keyset
    // cursor (`content_hash > ?`) so a group's members are NEVER split across pages
    // and groups with 2, 3, or many copies are always returned intact.
    if filter == Some("duplicates") {
        return list_duplicate_groups_page(
            conn,
            &base_conditions,
            &base_values,
            limit,
            offset,
            cursor,
            include_counts,
        );
    }

    let total: i64 = if cursor.is_some() {
        0
    } else if base_conditions.is_empty() {
        // Fast path: unfiltered total avoids joining `folders` or scanning `content_hash`
        conn.query_row("SELECT COUNT(*) FROM photos", [], |r| r.get(0))?
    } else {
        let count_sql = format!(
            "SELECT COUNT(*) FROM photos p JOIN folders f ON f.id = p.folder_id {}",
            base_where
        );
        conn.query_row(
            &count_sql,
            rusqlite::params_from_iter(base_values.iter()),
            |r| r.get(0),
        )?
    };

    let mut page_conditions = base_conditions;
    let mut page_values = base_values;
    let mut used_cursor = false;

    if let Some(cur) = cursor.filter(|s| !s.is_empty()) {
        match sort_key {
            "date-asc" => {
                if let Some((ts_s, id_s)) = cur.split_once(':')
                    && let (Ok(ts), Ok(id)) = (ts_s.parse::<i64>(), id_s.parse::<i64>())
                {
                    page_conditions.push(
                        "(COALESCE(p.taken_at, p.modified_at, p.indexed_at) > ? OR (COALESCE(p.taken_at, p.modified_at, p.indexed_at) = ? AND p.id > ?))".into(),
                    );
                    page_values.push(Value::Integer(ts));
                    page_values.push(Value::Integer(ts));
                    page_values.push(Value::Integer(id));
                    used_cursor = true;
                }
            }
            "size-desc" => {
                if let Some((sz_s, id_s)) = cur.split_once(':')
                    && let (Ok(sz), Ok(id)) = (sz_s.parse::<i64>(), id_s.parse::<i64>())
                {
                    page_conditions
                        .push("(p.size_bytes < ? OR (p.size_bytes = ? AND p.id > ?))".into());
                    page_values.push(Value::Integer(sz));
                    page_values.push(Value::Integer(sz));
                    page_values.push(Value::Integer(id));
                    used_cursor = true;
                }
            }
            "name-asc" => {
                if let Some((id_s, name)) = cur.split_once(':')
                    && let Ok(id) = id_s.parse::<i64>()
                {
                    page_conditions.push(
                        "(p.file_name COLLATE NOCASE > ? OR (p.file_name COLLATE NOCASE = ? AND p.id > ?))".into(),
                    );
                    page_values.push(Value::Text(name.to_string()));
                    page_values.push(Value::Text(name.to_string()));
                    page_values.push(Value::Integer(id));
                    used_cursor = true;
                }
            }
            _ => {
                if let Some((ts_s, id_s)) = cur.split_once(':')
                    && let (Ok(ts), Ok(id)) = (ts_s.parse::<i64>(), id_s.parse::<i64>())
                {
                    page_conditions.push(
                        "(COALESCE(p.taken_at, p.modified_at, p.indexed_at) < ? OR (COALESCE(p.taken_at, p.modified_at, p.indexed_at) = ? AND p.id > ?))".into(),
                    );
                    page_values.push(Value::Integer(ts));
                    page_values.push(Value::Integer(ts));
                    page_values.push(Value::Integer(id));
                    used_cursor = true;
                }
            }
        }
    }

    let page_where = if page_conditions.is_empty() {
        String::new()
    } else {
        format!("WHERE {}", page_conditions.join(" AND "))
    };

    let order_clause = match sort_key {
        "date-asc" => "ORDER BY COALESCE(p.taken_at, p.modified_at, p.indexed_at) ASC, p.id ASC",
        "name-asc" => "ORDER BY p.file_name COLLATE NOCASE ASC, p.id ASC",
        "size-desc" => "ORDER BY p.size_bytes DESC, p.id ASC",
        _ => "ORDER BY COALESCE(p.taken_at, p.modified_at, p.indexed_at) DESC, p.id ASC",
    };

    let safe_limit = limit.clamp(1, 500) as i64;
    let safe_offset = if used_cursor { 0i64 } else { offset as i64 };
    let fetch_limit = safe_limit + 1;

    // H-1: Avoid materializing `dup_hashes` across the entire `idx_photos_hash`
    // index on every non-duplicate page. Fetch only the `<= safe_limit` rows first,
    // then check duplicate status for just those fetched rows via O(log N) probes.
    let query_sql = format!(
        "SELECT
            p.id,
            p.folder_id,
            f.path,
            f.name,
            p.path,
            p.file_name,
            COALESCE(p.extension, ''),
            p.size_bytes,
            p.width,
            p.height,
            p.modified_at,
            p.taken_at,
            p.camera,
            p.lens,
            p.favorite,
            COALESCE(p.taken_at, p.modified_at, p.indexed_at) AS sort_ts,
            p.content_hash,
            p.editing_software,
            COALESCE(p.metadata_status, 'not_inspected')
         FROM photos p
         JOIN folders f ON f.id = p.folder_id
         {}
         {}
         LIMIT ? OFFSET ?",
        page_where, order_clause
    );

    page_values.push(Value::Integer(fetch_limit));
    page_values.push(Value::Integer(safe_offset));

    let mut stmt = conn.prepare(&query_sql)?;
    let rows = stmt.query_map(rusqlite::params_from_iter(page_values.iter()), |r| {
        let ext: String = r.get(6)?;
        let format_group = format_group_for_ext(&ext).to_string();
        let sort_ts: i64 = r.get(15)?;
        Ok((
            PhotoItem {
                id: r.get(0)?,
                folder_id: r.get(1)?,
                folder_path: r.get(2)?,
                folder_name: r.get(3)?,
                path: r.get(4)?,
                file_name: r.get(5)?,
                extension: ext.to_ascii_uppercase(),
                format_group,
                size_bytes: r.get(7)?,
                width: r.get(8)?,
                height: r.get(9)?,
                modified_at: r.get(10)?,
                taken_at: r.get(11)?,
                camera: r
                    .get::<_, Option<String>>(12)?
                    .map(|s| crate::thumbnails::sanitize_device_text(&s))
                    .filter(|s| !s.is_empty()),
                lens: r
                    .get::<_, Option<String>>(13)?
                    .map(|s| crate::thumbnails::sanitize_device_text(&s))
                    .filter(|s| !s.is_empty()),
                editing_software: r.get(17)?,
                metadata_status: r.get(18)?,
                favorite: r.get::<_, i64>(14)? != 0,
                duplicate: false,
                content_hash: r.get(16)?,
            },
            sort_ts,
        ))
    })?;

    let mut fetched = Vec::new();
    for row in rows {
        fetched.push(row?);
    }

    let has_more = fetched.len() as i64 > safe_limit;
    if has_more {
        fetched.truncate(safe_limit as usize);
    }

    // Populate `duplicate` for only the <= safe_limit fetched rows (O(page_size * log N))
    if !fetched.is_empty() {
        let mut dup_probe = conn
            .prepare_cached("SELECT 1 FROM photos WHERE content_hash = ?1 AND id != ?2 LIMIT 1")?;
        for (item, _) in &mut fetched {
            if let Some(ref h) = item.content_hash
                && !h.is_empty()
            {
                item.duplicate = dup_probe.exists(params![h, item.id])?;
            }
        }
    }

    let next_cursor = if has_more {
        fetched
            .last()
            .map(|(item, sort_ts)| encode_cursor(sort_key, item, *sort_ts))
    } else {
        None
    };

    let items: Vec<PhotoItem> = fetched.into_iter().map(|(item, _)| item).collect();
    let should_count = include_counts.unwrap_or(!used_cursor);
    let counts = if should_count {
        get_filter_counts(conn)?
    } else {
        LibraryFilterCounts::default()
    };

    Ok(PhotoPageResponse {
        items,
        total,
        total_groups: None,
        has_more,
        next_cursor,
        counts,
    })
}

/// Paginate duplicate photo groups by `content_hash` using keyset cursor pagination
/// (`p.content_hash > ?`), ensuring every returned group contains all its members
/// (`>= 2` distinct files) and no group is split across page boundaries.
fn list_duplicate_groups_page(
    conn: &Connection,
    base_conditions: &[String],
    base_values: &[Value],
    limit: usize,
    offset: usize,
    cursor: Option<&str>,
    include_counts: Option<bool>,
) -> Result<PhotoPageResponse, AppError> {
    let dup_cte = "WITH dup_hashes AS (
        SELECT content_hash FROM photos
        WHERE content_hash IS NOT NULL AND content_hash != '' AND size_bytes > 0
        GROUP BY content_hash HAVING COUNT(*) > 1
    )";

    let base_where = if base_conditions.is_empty() {
        String::new()
    } else {
        format!("WHERE {}", base_conditions.join(" AND "))
    };

    let used_cursor = cursor.is_some_and(|s| !s.is_empty());

    let (total, total_groups): (i64, i64) = if used_cursor {
        (0, 0)
    } else {
        let count_sql = format!(
            "{} SELECT COALESCE(SUM(grp_cnt), 0), COUNT(*) FROM (
                SELECT p.content_hash, COUNT(*) AS grp_cnt
                FROM photos p
                JOIN folders f ON f.id = p.folder_id
                JOIN dup_hashes dup ON dup.content_hash = p.content_hash
                {}
                GROUP BY p.content_hash
                HAVING COUNT(*) >= 2
            )",
            dup_cte, base_where
        );
        conn.query_row(
            &count_sql,
            rusqlite::params_from_iter(base_values.iter()),
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?
    };

    let safe_limit = limit.clamp(1, 500) as i64;
    // Fetch enough candidate groups to reach `safe_limit` photos (plus 1 extra to detect `has_more`).
    // Since every duplicate group has >= 2 photos, at most `(safe_limit / 2) + 2` groups are needed.
    let max_groups_to_scan = (safe_limit / 2).max(1) + 2;

    let mut group_conditions = base_conditions.to_vec();
    let mut group_values = base_values.to_vec();
    if let Some(cur) = cursor.filter(|s| !s.is_empty()) {
        group_conditions.push("p.content_hash > ?".into());
        group_values.push(Value::Text(cur.to_string()));
    }
    let group_where = if group_conditions.is_empty() {
        String::new()
    } else {
        format!("WHERE {}", group_conditions.join(" AND "))
    };

    let group_offset = if used_cursor { 0i64 } else { offset as i64 };
    let group_sql = format!(
        "{} SELECT p.content_hash, COUNT(*) AS grp_cnt
         FROM photos p
         JOIN folders f ON f.id = p.folder_id
         JOIN dup_hashes dup ON dup.content_hash = p.content_hash
         {}
         GROUP BY p.content_hash
         HAVING COUNT(*) >= 2
         ORDER BY p.content_hash ASC
         LIMIT ? OFFSET ?",
        dup_cte, group_where
    );
    group_values.push(Value::Integer(max_groups_to_scan));
    group_values.push(Value::Integer(group_offset));

    let candidate_groups: Vec<(String, i64)> = {
        let mut stmt = conn.prepare(&group_sql)?;
        let rows = stmt.query_map(rusqlite::params_from_iter(group_values.iter()), |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?))
        })?;
        rows.collect::<Result<Vec<_>, _>>()?
    };

    // Accumulate whole groups until we reach `safe_limit` photos, always taking at least
    // 1 complete group (even if that single group has > `safe_limit` copies).
    let mut selected_hashes: Vec<String> = Vec::new();
    let mut acc_photos: i64 = 0;
    for (hash, grp_cnt) in &candidate_groups {
        if !selected_hashes.is_empty() && acc_photos + *grp_cnt > safe_limit {
            break;
        }
        selected_hashes.push(hash.clone());
        acc_photos += *grp_cnt;
        if acc_photos >= safe_limit {
            break;
        }
    }

    let has_more = candidate_groups.len() > selected_hashes.len();
    let next_cursor = if has_more {
        selected_hashes.last().cloned()
    } else {
        None
    };

    let items: Vec<PhotoItem> = if selected_hashes.is_empty() {
        Vec::new()
    } else {
        let placeholders = vec!["?"; selected_hashes.len()].join(", ");
        let mut item_conditions = base_conditions.to_vec();
        let mut item_values = base_values.to_vec();
        item_conditions.push(format!("p.content_hash IN ({})", placeholders));
        for h in &selected_hashes {
            item_values.push(Value::Text(h.clone()));
        }
        let item_where = format!("WHERE {}", item_conditions.join(" AND "));
        let item_sql = format!(
            "{} SELECT
                p.id,
                p.folder_id,
                f.path,
                f.name,
                p.path,
                p.file_name,
                COALESCE(p.extension, ''),
                p.size_bytes,
                p.width,
                p.height,
                p.modified_at,
                p.taken_at,
                p.camera,
                p.lens,
                p.favorite,
                1 AS is_dup,
                p.content_hash,
                p.editing_software,
                COALESCE(p.metadata_status, 'not_inspected')
             FROM photos p
             JOIN folders f ON f.id = p.folder_id
             JOIN dup_hashes dup ON dup.content_hash = p.content_hash
             {}
             ORDER BY p.content_hash ASC, p.file_name COLLATE NOCASE ASC, p.id ASC",
            dup_cte, item_where
        );

        let mut stmt = conn.prepare(&item_sql)?;
        let rows = stmt.query_map(rusqlite::params_from_iter(item_values.iter()), |r| {
            let ext: String = r.get(6)?;
            let format_group = format_group_for_ext(&ext).to_string();
            Ok(PhotoItem {
                id: r.get(0)?,
                folder_id: r.get(1)?,
                folder_path: r.get(2)?,
                folder_name: r.get(3)?,
                path: r.get(4)?,
                file_name: r.get(5)?,
                extension: ext.to_ascii_uppercase(),
                format_group,
                size_bytes: r.get(7)?,
                width: r.get(8)?,
                height: r.get(9)?,
                modified_at: r.get(10)?,
                taken_at: r.get(11)?,
                camera: r
                    .get::<_, Option<String>>(12)?
                    .map(|s| crate::thumbnails::sanitize_device_text(&s))
                    .filter(|s| !s.is_empty()),
                lens: r
                    .get::<_, Option<String>>(13)?
                    .map(|s| crate::thumbnails::sanitize_device_text(&s))
                    .filter(|s| !s.is_empty()),
                editing_software: r.get(17)?,
                metadata_status: r.get(18)?,
                favorite: r.get::<_, i64>(14)? != 0,
                duplicate: r.get::<_, i64>(15)? != 0,
                content_hash: r.get(16)?,
            })
        })?;
        rows.collect::<Result<Vec<_>, _>>()?
    };

    let should_count = include_counts.unwrap_or(!used_cursor);
    let counts = if should_count {
        get_filter_counts(conn)?
    } else {
        LibraryFilterCounts::default()
    };

    Ok(PhotoPageResponse {
        items,
        total,
        total_groups: if used_cursor {
            None
        } else {
            Some(total_groups)
        },
        has_more,
        next_cursor,
        counts,
    })
}

pub fn toggle_favorite(conn: &Connection, photo_id: i64) -> Result<bool, AppError> {
    let current: Option<i64> = conn
        .query_row(
            "SELECT favorite FROM photos WHERE id = ?1",
            params![photo_id],
            |r| r.get(0),
        )
        .optional()?;
    let Some(cur) = current else {
        return Err(AppError::NotFound(format!("Photo {} not found.", photo_id)));
    };
    let next = if cur == 0 { 1 } else { 0 };
    conn.execute(
        "UPDATE photos SET favorite = ?1 WHERE id = ?2",
        params![next, photo_id],
    )?;
    Ok(next != 0)
}

pub fn bulk_set_favorite(
    conn: &mut Connection,
    photo_ids: &[i64],
    favorite: bool,
) -> Result<usize, AppError> {
    if photo_ids.is_empty() {
        return Ok(0);
    }
    let tx = conn.transaction()?;
    let val = if favorite { 1 } else { 0 };
    let mut updated = 0usize;
    for &id in photo_ids {
        updated += tx.execute(
            "UPDATE photos SET favorite = ?1 WHERE id = ?2",
            params![val, id],
        )?;
    }
    tx.commit()?;
    Ok(updated)
}

pub fn get_format_breakdown(conn: &Connection) -> Result<Vec<FormatBreakdownItem>, AppError> {
    let mut stmt = conn.prepare(
        "SELECT
            CASE
                WHEN extension IN ('arw','cr2','cr3','nef','nrw','raf','dng','srf','sr2','orf','rw2','pef') THEN 'RAW'
                WHEN extension IN ('jpg','jpeg') THEN 'JPEG'
                WHEN extension IN ('heic','heif') THEN 'HEIC'
                WHEN extension = 'png' THEN 'PNG'
                WHEN extension = 'webp' THEN 'WEBP'
                WHEN extension IN ('tiff','tif') THEN 'TIFF'
                WHEN extension = 'bmp' THEN 'BMP'
                WHEN extension = 'gif' THEN 'GIF'
                ELSE 'Other'
            END AS grp,
            COUNT(*) AS cnt,
            COALESCE(SUM(size_bytes), 0) AS total_sz
         FROM photos
         GROUP BY grp
         ORDER BY total_sz DESC",
    )?;
    let rows = stmt.query_map([], |r| {
        Ok(FormatBreakdownItem {
            label: r.get(0)?,
            count: r.get(1)?,
            total_bytes: r.get(2)?,
        })
    })?;
    let mut out = Vec::new();
    for row in rows {
        out.push(row?);
    }
    Ok(out)
}

pub fn get_photo_source_info(
    conn: &Connection,
    photo_id: i64,
) -> Result<(String, Option<String>, Option<i64>), AppError> {
    conn.query_row(
        "SELECT path, content_hash, modified_at FROM photos WHERE id = ?1",
        params![photo_id],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
    )
    .optional()?
    .ok_or_else(|| AppError::NotFound(format!("Photo {} not found.", photo_id)))
}

#[derive(Debug, Clone)]
pub struct DuplicateDeleteCandidate {
    pub id: i64,
    pub folder_id: i64,
    pub path: String,
    pub file_name: String,
    pub size_bytes: i64,
    pub content_hash: String,
    #[allow(dead_code)]
    pub sibling_count: i64,
}

/// Validate that `photo_id` belongs to a duplicate cluster with at least 2 copies
/// so the last remaining copy can never be deleted.
pub fn get_duplicate_delete_candidate(
    conn: &Connection,
    photo_id: i64,
) -> Result<DuplicateDeleteCandidate, AppError> {
    let row: Option<(i64, String, String, i64, Option<String>)> = conn
        .query_row(
            "SELECT folder_id, path, file_name, size_bytes, content_hash
             FROM photos WHERE id = ?1",
            params![photo_id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
        )
        .optional()?;

    let Some((folder_id, path, file_name, size_bytes, content_hash_opt)) = row else {
        return Err(AppError::NotFound(format!("Photo {} not found.", photo_id)));
    };

    let content_hash = content_hash_opt
        .filter(|h| !h.trim().is_empty())
        .ok_or_else(|| {
            AppError::InvalidPath(
                "This photo does not have a verified duplicate hash and cannot be deleted here."
                    .into(),
            )
        })?;

    let sibling_count: i64 = conn.query_row(
        "SELECT COUNT(*) FROM photos WHERE content_hash = ?1 AND id != ?2",
        params![&content_hash, photo_id],
        |r| r.get(0),
    )?;

    if sibling_count < 1 {
        return Err(AppError::InvalidPath(
            "Cannot delete the last remaining copy in this duplicate group.".into(),
        ));
    }

    Ok(DuplicateDeleteCandidate {
        id: photo_id,
        folder_id,
        path,
        file_name,
        size_bytes,
        content_hash,
        sibling_count,
    })
}

/// Remove a recycled or catalog-removed duplicate photo from the SQLite catalog,
/// refresh folder counts, and prune empty leaf subfolders without removing the root.
pub fn remove_recycled_duplicate_from_db(
    conn: &mut Connection,
    candidate: &DuplicateDeleteCandidate,
    delete_from_disk: bool,
) -> Result<RecycleDuplicateResult, AppError> {
    let tx = conn.transaction()?;
    let root_id: Option<i64> = tx
        .query_row(
            "SELECT root_id FROM folders WHERE id = ?1",
            params![candidate.folder_id],
            |r| r.get(0),
        )
        .optional()?;

    tx.execute("DELETE FROM photos WHERE id = ?1", params![candidate.id])?;
    tx.execute(
        "UPDATE folders
         SET photo_count = (SELECT COUNT(*) FROM photos WHERE photos.folder_id = folders.id)
         WHERE id = ?1",
        params![candidate.folder_id],
    )?;

    if let Some(rid) = root_id {
        let mut set = std::collections::HashSet::new();
        set.insert(rid);
        let _ = prune_empty_affected_roots(&tx, &set)?;
    }

    let (kind, msg) = if delete_from_disk {
        (
            "duplicate_recycled",
            format!("Moved duplicate copy '{}' to Recycle Bin", candidate.file_name),
        )
    } else {
        (
            "duplicate_removed_from_app",
            format!(
                "Removed duplicate copy '{}' from app catalog (kept on disk)",
                candidate.file_name
            ),
        )
    };
    let _ = tx.execute(
        "INSERT INTO activity_events (kind, message, source, status)
         VALUES (?1, ?2, ?3, 'info')",
        params![kind, msg, candidate.path],
    );
    let remaining_in_group: i64 = tx.query_row(
        "SELECT COUNT(*) FROM photos WHERE content_hash = ?1",
        params![&candidate.content_hash],
        |r| r.get(0),
    )?;
    tx.commit()?;

    Ok(RecycleDuplicateResult {
        deleted_photo_id: candidate.id,
        remaining_in_group,
        freed_bytes: candidate.size_bytes,
    })
}

/// Validate a new filename (no directory traversal, path separators, trailing
/// dots, or Windows reserved device names).
pub fn validate_new_file_name(raw: &str) -> Result<String, AppError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(AppError::InvalidPath("File name cannot be empty.".into()));
    }
    if trimmed == "." || trimmed == ".." || trimmed.ends_with('.') {
        return Err(AppError::InvalidPath("Invalid file name.".into()));
    }
    let forbidden = ['\\', '/', ':', '*', '?', '"', '<', '>', '|'];
    if trimmed.chars().any(|c| forbidden.contains(&c)) {
        return Err(AppError::InvalidPath(
            "File name contains invalid characters (\\ / : * ? \" < > |).".into(),
        ));
    }
    let stem = std::path::Path::new(trimmed)
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or(trimmed)
        .to_ascii_uppercase();
    const RESERVED: &[&str] = &[
        "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7",
        "COM8", "COM9", "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
    ];
    if RESERVED.contains(&stem.as_str()) {
        return Err(AppError::InvalidPath(format!(
            "'{}' is a reserved system file name.",
            trimmed
        )));
    }
    Ok(trimmed.to_string())
}

/// Update a renamed photo's path, path_key, file_name, and extension in SQLite.
pub fn update_renamed_photo_in_db(
    conn: &mut Connection,
    photo_id: i64,
    new_path: &str,
    new_file_name: &str,
) -> Result<RenamePhotoResult, AppError> {
    let ext = std::path::Path::new(new_file_name)
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_default();
    let path_key = crate::roots::path_comparison_key(new_path);

    let tx = conn.transaction()?;
    let updated = tx.execute(
        "UPDATE photos
         SET path = ?1, path_key = ?2, file_name = ?3, extension = ?4
         WHERE id = ?5",
        params![new_path, path_key, new_file_name, ext, photo_id],
    )?;
    if updated == 0 {
        return Err(AppError::NotFound(format!("Photo {} not found.", photo_id)));
    }
    let _ = tx.execute(
        "INSERT INTO activity_events (kind, message, source, status)
         VALUES ('photo_renamed', ?1, ?2, 'info')",
        params![format!("Renamed photo to '{}'", new_file_name), new_path],
    );
    tx.commit()?;

    Ok(RenamePhotoResult {
        id: photo_id,
        path: new_path.to_string(),
        file_name: new_file_name.to_string(),
        extension: ext.to_ascii_uppercase(),
        format_group: format_group_for_ext(&ext).to_string(),
    })
}

/// Prune empty leaf subfolders bottom-up while preserving user-registered
/// `scan_roots` (6.2.4: deleting the last photo in a monitored folder must not
/// silently unregister the folder or stop its live watcher).
fn prune_empty_affected_roots(
    tx: &rusqlite::Transaction<'_>,
    affected_root_ids: &std::collections::HashSet<i64>,
) -> Result<usize, AppError> {
    for &root_id in affected_root_ids {
        // Remove empty leaf subfolders bottom-up while keeping the root intact
        loop {
            let pruned = tx.execute(
                "DELETE FROM folders
                 WHERE root_id = ?1
                   AND parent_id IS NOT NULL
                   AND NOT EXISTS (SELECT 1 FROM photos p WHERE p.folder_id = folders.id)
                   AND NOT EXISTS (SELECT 1 FROM folders c WHERE c.parent_id = folders.id)",
                params![root_id],
            )?;
            if pruned == 0 {
                break;
            }
        }
    }
    Ok(0)
}

/// Remove a batch of recycled or relocated-out photo IDs from SQLite, decrement
/// parent folder counts, and automatically prune any affected scan root or
/// subfolder that now has zero photos remaining.
/// Returns `(freed_bytes, removed_roots_count)`.
pub fn remove_photos_from_db(
    conn: &mut Connection,
    entries: &[(i64, i64, i64)], // (photo_id, folder_id, size_bytes)
    activity_kind: &str,
    activity_message: &str,
) -> Result<(i64, usize), AppError> {
    if entries.is_empty() {
        return Ok((0, 0));
    }
    let tx = conn.transaction()?;
    let mut freed_bytes = 0i64;
    let mut affected_roots = std::collections::HashSet::new();

    for &(photo_id, folder_id, size_bytes) in entries {
        if let Some(root_id) = tx
            .query_row(
                "SELECT root_id FROM folders WHERE id = ?1",
                params![folder_id],
                |r| r.get::<_, i64>(0),
            )
            .optional()?
        {
            affected_roots.insert(root_id);
        }

        let deleted = tx.execute("DELETE FROM photos WHERE id = ?1", params![photo_id])?;
        if deleted > 0 {
            freed_bytes += size_bytes;
            tx.execute(
                "UPDATE folders
                 SET photo_count = (SELECT COUNT(*) FROM photos WHERE photos.folder_id = folders.id)
                 WHERE id = ?1",
                params![folder_id],
            )?;
        }
    }

    let removed_roots = prune_empty_affected_roots(&tx, &affected_roots)?;

    let _ = tx.execute(
        "INSERT INTO activity_events (kind, message, status)
         VALUES (?1, ?2, 'info')",
        params![activity_kind, activity_message],
    );
    tx.commit()?;
    Ok((freed_bytes, removed_roots))
}

/// Basic photo row tuple: `(id, folder_id, path, file_name, size_bytes)`.
pub type PhotoBasicInfo = (i64, i64, String, String, i64);

/// Fetch `(id, folder_id, path, file_name, size_bytes)` for a list of photo IDs.
pub fn get_photos_basic_info(
    conn: &Connection,
    photo_ids: &[i64],
) -> Result<Vec<PhotoBasicInfo>, AppError> {
    let mut out = Vec::with_capacity(photo_ids.len());
    let mut stmt = conn.prepare(
        "SELECT id, folder_id, path, file_name, size_bytes FROM photos WHERE id = ?1",
    )?;
    for &id in photo_ids {
        if let Some(row) = stmt
            .query_row(params![id], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))
            })
            .optional()?
        {
            out.push(row);
        }
    }
    Ok(out)
}

/// Return `(id, folder_id, path, size_bytes)` for every photo matching the active
/// Photo Library query/filter/metadata criteria (ignoring pagination limits).
#[allow(clippy::too_many_arguments)]
pub fn list_matching_photo_entries(
    conn: &Connection,
    query: Option<&str>,
    filter: Option<&str>,
    root_id: Option<i64>,
    folder_id: Option<i64>,
    meta_filters: &MetadataFilterParams<'_>,
) -> Result<Vec<(i64, i64, String, i64)>, AppError> {
    let mut conditions: Vec<String> = Vec::new();
    let mut values: Vec<Value> = Vec::new();

    if let Some(rid) = root_id {
        conditions.push("f.root_id = ?".into());
        values.push(Value::Integer(rid));
    }
    if let Some(fid) = folder_id {
        conditions.push("p.folder_id = ?".into());
        values.push(Value::Integer(fid));
    }
    if let Some(cam) = meta_filters.camera.map(str::trim).filter(|s| !s.is_empty()) {
        conditions.push("TRIM(COALESCE(p.camera, '')) = ?".into());
        values.push(Value::Text(cam.to_string()));
    }
    if let Some(lens) = meta_filters.lens.map(str::trim).filter(|s| !s.is_empty()) {
        conditions.push("TRIM(COALESCE(p.lens, '')) = ?".into());
        values.push(Value::Text(lens.to_string()));
    }
    if let Some(sw) = meta_filters
        .editing_software
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        append_editing_software_filter(conn, sw, &mut conditions, &mut values);
    }
    if let Some(hdr) = meta_filters
        .hdr_status
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        match hdr {
            "hdr" => {
                conditions.push("p.hdr_status = 'hdr'".into());
            }
            "hdr_capture_sdr_output" => {
                conditions.push("p.hdr_status = 'hdr_capture_sdr_output'".into());
            }
            "unknown" => {
                conditions.push(
                    "COALESCE(p.hdr_status, 'unknown') NOT IN ('hdr', 'hdr_capture_sdr_output')"
                        .into(),
                );
            }
            _ => {}
        }
    }
    if let Some(status) = meta_filters
        .metadata_status
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        conditions.push("COALESCE(p.metadata_status, 'not_inspected') = ?".into());
        values.push(Value::Text(status.to_string()));
    }
    if let Some(from_ts) = meta_filters.date_from {
        conditions.push("COALESCE(p.taken_at, p.modified_at, p.indexed_at) >= ?".into());
        values.push(Value::Integer(from_ts));
    }
    if let Some(to_ts) = meta_filters.date_to {
        conditions.push("COALESCE(p.taken_at, p.modified_at, p.indexed_at) <= ?".into());
        values.push(Value::Integer(to_ts));
    }
    if let Some(q) = query.map(str::trim).filter(|s| !s.is_empty()) {
        apply_search_query(q, &mut conditions, &mut values);
    }

    let mut dup_join = "";
    match filter.unwrap_or("all") {
        "favorites" => conditions.push("p.favorite = 1".into()),
        "RAW" => conditions.push(
            "p.extension IN ('arw','cr2','cr3','nef','nrw','raf','dng','srf','sr2','orf','rw2','pef')".into(),
        ),
        "JPEG" => conditions.push("p.extension IN ('jpg','jpeg')".into()),
        "HEIC" => conditions.push("p.extension IN ('heic','heif')".into()),
        "PNG" => conditions.push("p.extension = 'png'".into()),
        "WEBP" => conditions.push("p.extension = 'webp'".into()),
        "OTHER" => conditions.push(
            "(p.extension IS NULL OR p.extension NOT IN ('arw','cr2','cr3','nef','nrw','raf','dng','srf','sr2','orf','rw2','pef','jpg','jpeg','heic','heif','png','webp'))".into(),
        ),
        "duplicates" => {
            dup_join = "JOIN (SELECT content_hash FROM photos WHERE content_hash IS NOT NULL AND content_hash != '' AND size_bytes > 0 GROUP BY content_hash HAVING COUNT(*) > 1) dup ON dup.content_hash = p.content_hash";
        }
        _ => {}
    }

    let where_clause = if conditions.is_empty() {
        String::new()
    } else {
        format!("WHERE {}", conditions.join(" AND "))
    };

    let sql = format!(
        "SELECT p.id, p.folder_id, p.path, p.size_bytes
         FROM photos p
         JOIN folders f ON f.id = p.folder_id
         {}
         {}",
        dup_join, where_clause
    );
    let mut stmt = conn.prepare(&sql)?;
    let rows = stmt.query_map(rusqlite::params_from_iter(values.iter()), |r| {
        Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
    })?;
    let mut out = Vec::new();
    for row in rows {
        out.push(row?);
    }
    Ok(out)
}

fn ensure_folder_hierarchy_in_tx(
    tx: &rusqlite::Transaction<'_>,
    root_id: i64,
    root_path: &str,
    folder_path: &str,
) -> Result<i64, AppError> {
    let folder_key = crate::roots::path_comparison_key(folder_path);
    if let Some(existing_id) = tx
        .query_row(
            "SELECT id FROM folders WHERE path_key = ?1 OR LOWER(path) = ?1",
            params![&folder_key],
            |r| r.get::<_, i64>(0),
        )
        .optional()?
    {
        return Ok(existing_id);
    }

    let root_key = crate::roots::path_comparison_key(root_path);
    let parent_id = if folder_key == root_key {
        None
    } else if let Some(parent) = std::path::Path::new(folder_path).parent() {
        let parent_norm = crate::roots::normalize_path_str(&parent.to_string_lossy())?;
        let parent_key = crate::roots::path_comparison_key(&parent_norm);
        if parent_key.len() >= root_key.len() && parent_key != folder_key {
            Some(ensure_folder_hierarchy_in_tx(
                tx,
                root_id,
                root_path,
                &parent_norm,
            )?)
        } else {
            None
        }
    } else {
        None
    };

    let name = std::path::Path::new(folder_path)
        .file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| folder_path.to_string());

    tx.execute(
        "INSERT INTO folders (root_id, parent_id, path, path_key, name, skipped, skip_reason, scanned_at)
         VALUES (?1, ?2, ?3, ?4, ?5, 0, NULL, unixepoch())
         ON CONFLICT(path_key) DO UPDATE SET
            parent_id = excluded.parent_id,
            path = excluded.path,
            name = excluded.name,
            scanned_at = unixepoch()",
        params![root_id, parent_id, folder_path, folder_key, name],
    )?;

    let id: i64 = tx.query_row(
        "SELECT id FROM folders WHERE path_key = ?1",
        params![folder_key],
        |r| r.get(0),
    )?;
    Ok(id)
}

/// Update a moved photo's folder and path in SQLite if the destination folder is
/// already indexed or lies inside a registered scan root (creating missing folder
/// rows in place so favorites & metadata are preserved), or remove it if moved
/// outside all monitored roots.
/// Returns `true` if the old scan root became empty and was pruned.
pub fn apply_moved_photo_in_db(
    conn: &mut Connection,
    photo_id: i64,
    old_folder_id: i64,
    new_path: &str,
    new_file_name: &str,
    dest_dir_path: &str,
) -> Result<bool, AppError> {
    let dest_folder_key = crate::roots::path_comparison_key(dest_dir_path);
    let new_path_key = crate::roots::path_comparison_key(new_path);

    let tx = conn.transaction()?;
    let old_root_id: Option<i64> = tx
        .query_row(
            "SELECT root_id FROM folders WHERE id = ?1",
            params![old_folder_id],
            |r| r.get(0),
        )
        .optional()?;

    let mut dest_folder_id: Option<i64> = tx
        .query_row(
            "SELECT id FROM folders WHERE path_key = ?1",
            params![dest_folder_key],
            |r| r.get(0),
        )
        .optional()?;

    // 6.2.2: If destination is a newly created subfolder inside a monitored scan root,
    // create its folder hierarchy in place instead of deleting the photo record.
    if dest_folder_id.is_none() {
        let roots_list: Vec<(i64, String)> = {
            let mut stmt = tx.prepare("SELECT id, path FROM scan_roots ORDER BY id ASC")?;
            let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?;
            rows.collect::<Result<Vec<_>, _>>()?
        };
        if let Some((owning_root_id, owning_root_path)) = roots_list.into_iter().find(|(_, rpath)| {
            matches!(
                crate::roots::compare_paths(dest_dir_path, rpath),
                crate::roots::PathRelation::Equal | crate::roots::PathRelation::ChildOf
            )
        }) {
            dest_folder_id = Some(ensure_folder_hierarchy_in_tx(
                &tx,
                owning_root_id,
                &owning_root_path,
                dest_dir_path,
            )?);
        }
    }

    if let Some(new_fid) = dest_folder_id {
        tx.execute(
            "UPDATE photos
             SET folder_id = ?1, path = ?2, path_key = ?3, file_name = ?4
             WHERE id = ?5",
            params![new_fid, new_path, new_path_key, new_file_name, photo_id],
        )?;
        if new_fid != old_folder_id {
            tx.execute(
                "UPDATE folders
                 SET photo_count = (SELECT COUNT(*) FROM photos WHERE photos.folder_id = folders.id)
                 WHERE id = ?1",
                params![old_folder_id],
            )?;
            tx.execute(
                "UPDATE folders
                 SET photo_count = (SELECT COUNT(*) FROM photos WHERE photos.folder_id = folders.id)
                 WHERE id = ?1",
                params![new_fid],
            )?;
        }
    } else {
        tx.execute("DELETE FROM photos WHERE id = ?1", params![photo_id])?;
        tx.execute(
            "UPDATE folders
             SET photo_count = (SELECT COUNT(*) FROM photos WHERE photos.folder_id = folders.id)
             WHERE id = ?1",
            params![old_folder_id],
        )?;
    }

    let mut removed_roots = 0usize;
    if let Some(rid) = old_root_id {
        let mut set = std::collections::HashSet::new();
        set.insert(rid);
        removed_roots = prune_empty_affected_roots(&tx, &set)?;
    }

    tx.commit()?;
    Ok(removed_roots > 0)
}

/// Paginated exact duplicate groups (`content_hash` matches with >= 2 copies),
/// including reclaimable byte totals and a per-scan-root breakdown.
pub fn list_duplicate_groups(
    conn: &Connection,
    offset: usize,
    limit: usize,
    root_id: Option<i64>,
    sort: Option<&str>,
) -> Result<DuplicateGroupsResponse, AppError> {
    let safe_limit = limit.clamp(1, 100) as i64;
    let safe_offset = offset as i64;

    // Global / root-scoped summary across all duplicate clusters (computed on first page only; 5.2.5)
    let (total_groups, total_files, total_bytes, reclaimable_bytes): (i64, i64, i64, i64) =
        if safe_offset > 0 {
            (0, 0, 0, 0)
        } else if let Some(rid) = root_id {
            conn.query_row(
                "WITH dup_hashes AS (
                    SELECT content_hash
                    FROM photos
                    WHERE content_hash IS NOT NULL AND content_hash != '' AND size_bytes > 0
                    GROUP BY content_hash
                    HAVING COUNT(*) > 1
                ),
                matching_hashes AS (
                    SELECT DISTINCT p.content_hash
                    FROM photos p
                    JOIN folders f ON f.id = p.folder_id
                    JOIN dup_hashes d ON d.content_hash = p.content_hash
                    WHERE f.root_id = ?1
                ),
                group_stats AS (
                    SELECT
                        p.content_hash,
                        COUNT(*) AS cnt,
                        COALESCE(SUM(p.size_bytes), 0) AS sum_sz,
                        COALESCE(MAX(p.size_bytes), 0) AS max_sz
                    FROM photos p
                    JOIN matching_hashes m ON m.content_hash = p.content_hash
                    GROUP BY p.content_hash
                )
                SELECT
                    COUNT(*),
                    COALESCE(SUM(cnt), 0),
                    COALESCE(SUM(sum_sz), 0),
                    COALESCE(SUM(CASE WHEN sum_sz > max_sz THEN sum_sz - max_sz ELSE 0 END), 0)
                FROM group_stats",
                params![rid],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )?
        } else {
            conn.query_row(
                "WITH group_stats AS (
                    SELECT
                        content_hash,
                        COUNT(*) AS cnt,
                        COALESCE(SUM(size_bytes), 0) AS sum_sz,
                        COALESCE(MAX(size_bytes), 0) AS max_sz
                    FROM photos
                    WHERE content_hash IS NOT NULL AND content_hash != '' AND size_bytes > 0
                    GROUP BY content_hash
                    HAVING COUNT(*) > 1
                )
                SELECT
                    COUNT(*),
                    COALESCE(SUM(cnt), 0),
                    COALESCE(SUM(sum_sz), 0),
                    COALESCE(SUM(CASE WHEN sum_sz > max_sz THEN sum_sz - max_sz ELSE 0 END), 0)
                FROM group_stats",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )?
        };

    // Per-root breakdown of duplicate files across all scan roots (computed on first page only; 5.2.5)
    let root_breakdown: Vec<DuplicateRootBreakdown> = if safe_offset > 0 {
        Vec::new()
    } else {
        let mut stmt = conn.prepare(
            "WITH dup_hashes AS (
                SELECT content_hash
                FROM photos
                WHERE content_hash IS NOT NULL AND content_hash != '' AND size_bytes > 0
                GROUP BY content_hash
                HAVING COUNT(*) > 1
            ),
            root_group_stats AS (
                SELECT
                    sr.id AS root_id,
                    COALESCE(NULLIF(TRIM(sr.label), ''), sr.path) AS root_label,
                    sr.path AS root_path,
                    p.content_hash,
                    COUNT(*) AS copy_cnt,
                    COALESCE(SUM(p.size_bytes), 0) AS total_sz,
                    COALESCE(MAX(p.size_bytes), 0) AS max_sz
                FROM photos p
                JOIN folders f ON f.id = p.folder_id
                JOIN scan_roots sr ON sr.id = f.root_id
                JOIN dup_hashes d ON d.content_hash = p.content_hash
                GROUP BY sr.id, p.content_hash
            )
            SELECT
                root_id,
                root_label,
                root_path,
                COALESCE(SUM(copy_cnt), 0) AS total_copies,
                COUNT(*) AS grp_count,
                COALESCE(SUM(total_sz), 0) AS total_bytes,
                COALESCE(SUM(CASE WHEN copy_cnt > 1 AND total_sz > max_sz THEN total_sz - max_sz ELSE 0 END), 0) AS intra_reclaimable
            FROM root_group_stats
            GROUP BY root_id
            ORDER BY total_bytes DESC, total_copies DESC",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok(DuplicateRootBreakdown {
                root_id: r.get(0)?,
                root_label: r.get(1)?,
                root_path: r.get(2)?,
                copy_count: r.get(3)?,
                group_count: r.get(4)?,
                total_bytes: r.get(5)?,
                reclaimable_bytes: r.get(6)?,
            })
        })?;
        rows.collect::<Result<Vec<_>, _>>()?
    };

    let order_clause = match sort.unwrap_or("reclaimable-desc") {
        "copies-desc" => "ORDER BY cnt DESC, reclaimable DESC, content_hash ASC",
        "size-desc" => "ORDER BY max_sz DESC, cnt DESC, content_hash ASC",
        _ => "ORDER BY reclaimable DESC, cnt DESC, content_hash ASC",
    };

    let fetch_limit = safe_limit + 1;
    let group_rows: Vec<(String, i64, i64, i64, i64)> = if let Some(rid) = root_id {
        let sql = format!(
            "WITH dup_hashes AS (
                SELECT content_hash
                FROM photos
                WHERE content_hash IS NOT NULL AND content_hash != '' AND size_bytes > 0
                GROUP BY content_hash
                HAVING COUNT(*) > 1
            ),
            matching_hashes AS (
                SELECT DISTINCT p.content_hash
                FROM photos p
                JOIN folders f ON f.id = p.folder_id
                JOIN dup_hashes d ON d.content_hash = p.content_hash
                WHERE f.root_id = ?1
            ),
            group_stats AS (
                SELECT
                    p.content_hash,
                    COUNT(*) AS cnt,
                    COALESCE(MAX(p.size_bytes), 0) AS max_sz,
                    COALESCE(SUM(p.size_bytes), 0) AS sum_sz,
                    CASE WHEN COALESCE(SUM(p.size_bytes), 0) > COALESCE(MAX(p.size_bytes), 0)
                        THEN COALESCE(SUM(p.size_bytes), 0) - COALESCE(MAX(p.size_bytes), 0)
                        ELSE 0 END AS reclaimable
                FROM photos p
                JOIN matching_hashes m ON m.content_hash = p.content_hash
                GROUP BY p.content_hash
            )
            SELECT content_hash, cnt, max_sz, sum_sz, reclaimable
            FROM group_stats
            {}
            LIMIT ?2 OFFSET ?3",
            order_clause
        );
        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt.query_map(params![rid, fetch_limit, safe_offset], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))
        })?;
        rows.collect::<Result<Vec<_>, _>>()?
    } else {
        let sql = format!(
            "WITH group_stats AS (
                SELECT
                    content_hash,
                    COUNT(*) AS cnt,
                    COALESCE(MAX(size_bytes), 0) AS max_sz,
                    COALESCE(SUM(size_bytes), 0) AS sum_sz,
                    CASE WHEN COALESCE(SUM(size_bytes), 0) > COALESCE(MAX(size_bytes), 0)
                        THEN COALESCE(SUM(size_bytes), 0) - COALESCE(MAX(size_bytes), 0)
                        ELSE 0 END AS reclaimable
                FROM photos
                WHERE content_hash IS NOT NULL AND content_hash != '' AND size_bytes > 0
                GROUP BY content_hash
                HAVING COUNT(*) > 1
            )
            SELECT content_hash, cnt, max_sz, sum_sz, reclaimable
            FROM group_stats
            {}
            LIMIT ?1 OFFSET ?2",
            order_clause
        );
        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt.query_map(params![fetch_limit, safe_offset], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))
        })?;
        rows.collect::<Result<Vec<_>, _>>()?
    };

    let has_more = group_rows.len() as i64 > safe_limit;
    let mut group_rows = group_rows;
    if has_more {
        group_rows.truncate(safe_limit as usize);
    }

    let mut groups = Vec::with_capacity(group_rows.len());
    if !group_rows.is_empty() {
        let placeholders = vec!["?"; group_rows.len()].join(", ");
        let item_sql = format!(
            "SELECT
                p.id,
                p.folder_id,
                f.path,
                f.name,
                p.path,
                p.file_name,
                COALESCE(p.extension, ''),
                p.size_bytes,
                p.width,
                p.height,
                p.modified_at,
                p.taken_at,
                p.camera,
                p.lens,
                p.favorite,
                p.content_hash,
                p.editing_software,
                COALESCE(p.metadata_status, 'not_inspected'),
                sr.id,
                COALESCE(NULLIF(TRIM(sr.label), ''), sr.path),
                sr.path
             FROM photos p
             JOIN folders f ON f.id = p.folder_id
             JOIN scan_roots sr ON sr.id = f.root_id
             WHERE p.content_hash IN ({})
             ORDER BY p.favorite DESC, p.path COLLATE NOCASE ASC, p.id ASC",
            placeholders
        );
        let hash_values: Vec<Value> = group_rows
            .iter()
            .map(|(h, _, _, _, _)| Value::Text(h.clone()))
            .collect();
        let mut by_hash: std::collections::HashMap<String, Vec<DuplicateGroupItem>> =
            std::collections::HashMap::new();
        {
            let mut stmt = conn.prepare(&item_sql)?;
            let rows = stmt.query_map(rusqlite::params_from_iter(hash_values.iter()), |r| {
                let ext: String = r.get(6)?;
                let format_group = format_group_for_ext(&ext).to_string();
                let content_hash: Option<String> = r.get(15)?;
                Ok(DuplicateGroupItem {
                    photo: PhotoItem {
                        id: r.get(0)?,
                        folder_id: r.get(1)?,
                        folder_path: r.get(2)?,
                        folder_name: r.get(3)?,
                        path: r.get(4)?,
                        file_name: r.get(5)?,
                        extension: ext.to_ascii_uppercase(),
                        format_group,
                        size_bytes: r.get(7)?,
                        width: r.get(8)?,
                        height: r.get(9)?,
                        modified_at: r.get(10)?,
                        taken_at: r.get(11)?,
                        camera: r
                            .get::<_, Option<String>>(12)?
                            .map(|s| crate::thumbnails::sanitize_device_text(&s))
                            .filter(|s| !s.is_empty()),
                        lens: r
                            .get::<_, Option<String>>(13)?
                            .map(|s| crate::thumbnails::sanitize_device_text(&s))
                            .filter(|s| !s.is_empty()),
                        editing_software: r.get(16)?,
                        metadata_status: r.get(17)?,
                        favorite: r.get::<_, i64>(14)? != 0,
                        duplicate: true,
                        content_hash,
                    },
                    root_id: r.get(18)?,
                    root_label: r.get(19)?,
                    root_path: r.get(20)?,
                })
            })?;
            for row in rows {
                let item = row?;
                if let Some(ref h) = item.photo.content_hash {
                    by_hash.entry(h.clone()).or_default().push(item);
                }
            }
        }

        for (hash, copy_count, file_size_bytes, grp_total_bytes, grp_reclaimable) in group_rows {
            let items = by_hash.remove(&hash).unwrap_or_default();
            groups.push(DuplicateGroup {
                content_hash: hash,
                copy_count,
                file_size_bytes,
                total_bytes: grp_total_bytes,
                reclaimable_bytes: grp_reclaimable,
                items,
            });
        }
    }

    Ok(DuplicateGroupsResponse {
        groups,
        total_groups,
        total_files,
        total_bytes,
        reclaimable_bytes,
        has_more,
        root_breakdown,
    })
}

/// Aggregate camera bodies, lenses, editing software, dynamic range (HDR),
/// metadata extraction health, and format storage distribution across the catalog.
pub fn get_metadata_insights(conn: &Connection) -> Result<MetadataInsightsResponse, AppError> {
    let (total_photos, total_bytes): (i64, i64) = conn.query_row(
        "SELECT COUNT(*), COALESCE(SUM(size_bytes), 0) FROM photos",
        [],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;

    let cameras: Vec<InsightBucket> = {
        let mut stmt = conn.prepare(
            "SELECT TRIM(camera) AS label, COUNT(*) AS cnt, COALESCE(SUM(size_bytes), 0) AS sz
             FROM photos
             WHERE camera IS NOT NULL AND TRIM(camera) != ''
             GROUP BY TRIM(camera)
             ORDER BY cnt DESC, sz DESC
             LIMIT 30",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok(InsightBucket {
                label: r.get(0)?,
                count: r.get(1)?,
                total_bytes: r.get(2)?,
            })
        })?;
        rows.collect::<Result<Vec<_>, _>>()?
    };

    let lenses: Vec<InsightBucket> = {
        let mut stmt = conn.prepare(
            "SELECT TRIM(lens) AS label, COUNT(*) AS cnt, COALESCE(SUM(size_bytes), 0) AS sz
             FROM photos
             WHERE lens IS NOT NULL AND TRIM(lens) != ''
             GROUP BY TRIM(lens)
             ORDER BY cnt DESC, sz DESC
             LIMIT 30",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok(InsightBucket {
                label: r.get(0)?,
                count: r.get(1)?,
                total_bytes: r.get(2)?,
            })
        })?;
        rows.collect::<Result<Vec<_>, _>>()?
    };

    let (original_unedited, edited_count): (i64, i64) = conn.query_row(
        "SELECT
            COALESCE(SUM(CASE WHEN editing_software IS NULL OR TRIM(editing_software) = '' THEN 1 ELSE 0 END), 0),
            COALESCE(SUM(CASE WHEN editing_software IS NOT NULL AND TRIM(editing_software) != '' THEN 1 ELSE 0 END), 0)
         FROM photos",
        [],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;

    let top_software: Vec<InsightBucket> = {
        let mut stmt = conn.prepare(
            "SELECT
                TRIM(editing_software) AS raw_sw,
                TRIM(COALESCE(camera, '')) AS raw_cam,
                COUNT(*) AS cnt,
                COALESCE(SUM(size_bytes), 0) AS sz
             FROM photos
             WHERE editing_software IS NOT NULL AND TRIM(editing_software) != ''
             GROUP BY TRIM(editing_software), TRIM(COALESCE(camera, ''))",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, i64>(2)?,
                r.get::<_, i64>(3)?,
            ))
        })?;
        let mut merged: std::collections::HashMap<String, (i64, i64)> =
            std::collections::HashMap::new();
        for row in rows {
            let (raw_sw, raw_cam, cnt, sz) = row?;
            let cam_opt = (!raw_cam.is_empty()).then_some(raw_cam.as_str());
            let label = crate::metadata::format_software_or_firmware_label(&raw_sw, cam_opt)
                .map(|(lbl, _)| lbl)
                .unwrap_or(raw_sw);
            let entry = merged.entry(label).or_insert((0, 0));
            entry.0 += cnt;
            entry.1 += sz;
        }
        let mut buckets: Vec<InsightBucket> = merged
            .into_iter()
            .map(|(label, (count, total_bytes))| InsightBucket {
                label,
                count,
                total_bytes,
            })
            .collect();
        buckets.sort_by(|a, b| {
            b.count
                .cmp(&a.count)
                .then_with(|| b.total_bytes.cmp(&a.total_bytes))
                .then_with(|| a.label.cmp(&b.label))
        });
        buckets.truncate(20);
        buckets
    };

    let (native_hdr, hdr_capture_sdr, standard_or_unknown): (i64, i64, i64) = conn.query_row(
        "SELECT
            COALESCE(SUM(CASE WHEN hdr_status = 'hdr' THEN 1 ELSE 0 END), 0),
            COALESCE(SUM(CASE WHEN hdr_status = 'hdr_capture_sdr_output' THEN 1 ELSE 0 END), 0),
            COALESCE(SUM(CASE WHEN COALESCE(hdr_status, 'unknown') NOT IN ('hdr', 'hdr_capture_sdr_output') THEN 1 ELSE 0 END), 0)
         FROM photos",
        [],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
    )?;

    let (complete, partial, failed, unsupported, not_inspected): (i64, i64, i64, i64, i64) =
        conn.query_row(
            "SELECT
                COALESCE(SUM(CASE WHEN metadata_status = 'complete' THEN 1 ELSE 0 END), 0),
                COALESCE(SUM(CASE WHEN metadata_status = 'partial' THEN 1 ELSE 0 END), 0),
                COALESCE(SUM(CASE WHEN metadata_status = 'failed' THEN 1 ELSE 0 END), 0),
                COALESCE(SUM(CASE WHEN metadata_status = 'unsupported' THEN 1 ELSE 0 END), 0),
                COALESCE(SUM(CASE WHEN metadata_status IS NULL OR metadata_status = 'not_inspected' THEN 1 ELSE 0 END), 0)
             FROM photos",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
        )?;

    let roots_needing_deep_scan: Vec<i64> = {
        let mut stmt = conn.prepare(
            "SELECT DISTINCT f.root_id
             FROM photos p
             JOIN folders f ON f.id = p.folder_id
             JOIN scan_roots sr ON sr.id = f.root_id
             WHERE sr.enabled = 1
               AND COALESCE(p.metadata_status, 'not_inspected') IN ('partial', 'failed', 'not_inspected')
             ORDER BY f.root_id ASC",
        )?;
        let rows = stmt.query_map([], |r| r.get::<_, i64>(0))?;
        rows.collect::<Result<Vec<_>, _>>()?
    };

    let formats = get_format_breakdown(conn)?;

    Ok(MetadataInsightsResponse {
        total_photos,
        total_bytes,
        cameras,
        lenses,
        workflow: EditingWorkflowSummary {
            original_unedited,
            edited_count,
            top_software,
        },
        hdr: HdrBreakdown {
            native_hdr,
            hdr_capture_sdr,
            standard_or_unknown,
        },
        health: MetadataHealthSummary {
            complete,
            partial,
            failed,
            unsupported,
            not_inspected,
        },
        formats,
        roots_needing_deep_scan,
    })
}

/// Aggregate year & month timeline buckets using `COALESCE(taken_at, modified_at)`
/// plus an "On This Day" strip matching the provided `month` (1..=12) and `day` (1..=31).
pub fn get_timeline_buckets(
    conn: &Connection,
    today_month: Option<u32>,
    today_day: Option<u32>,
) -> Result<TimelineOverviewResponse, AppError> {
    let (total_photos, total_bytes, undated_count): (i64, i64, i64) = conn.query_row(
        "SELECT
            COUNT(*),
            COALESCE(SUM(size_bytes), 0),
            COALESCE(SUM(CASE WHEN COALESCE(taken_at, modified_at) IS NULL THEN 1 ELSE 0 END), 0)
         FROM photos",
        [],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
    )?;

    let mut stmt = conn.prepare(
        "SELECT
            CAST(strftime('%Y', COALESCE(taken_at, modified_at), 'unixepoch', 'localtime') AS INTEGER) AS yr,
            CAST(strftime('%m', COALESCE(taken_at, modified_at), 'unixepoch', 'localtime') AS INTEGER) AS mo,
            COUNT(*) AS cnt,
            COALESCE(SUM(size_bytes), 0) AS sz,
            MAX(id) AS cover_id,
            MIN(COALESCE(taken_at, modified_at)) AS min_ts,
            MAX(COALESCE(taken_at, modified_at)) AS max_ts
         FROM photos
         WHERE COALESCE(taken_at, modified_at) IS NOT NULL
         GROUP BY yr, mo
         ORDER BY yr DESC, mo DESC",
    )?;

    let month_rows: Vec<TimelineMonthBucket> = stmt
        .query_map([], |r| {
            Ok(TimelineMonthBucket {
                year: r.get(0)?,
                month: r.get(1)?,
                count: r.get(2)?,
                total_bytes: r.get(3)?,
                cover_photo_id: r.get(4)?,
                start_ts: r.get(5)?,
                end_ts: r.get(6)?,
            })
        })?
        .collect::<Result<Vec<_>, _>>()?;

    let mut years: Vec<TimelineYearBucket> = Vec::new();
    for m in month_rows {
        if let Some(last) = years.last_mut()
            && last.year == m.year
        {
            last.count += m.count;
            last.total_bytes += m.total_bytes;
            if m.start_ts < last.start_ts {
                last.start_ts = m.start_ts;
            }
            if m.end_ts > last.end_ts {
                last.end_ts = m.end_ts;
            }
            last.months.push(m);
        } else {
            years.push(TimelineYearBucket {
                year: m.year,
                count: m.count,
                total_bytes: m.total_bytes,
                cover_photo_id: m.cover_photo_id,
                start_ts: m.start_ts,
                end_ts: m.end_ts,
                months: vec![m],
            });
        }
    }

    let on_this_day = if let (Some(mo), Some(dy)) = (today_month, today_day) {
        let md_str = format!("{:02}-{:02}", mo.clamp(1, 12), dy.clamp(1, 31));
        let mut otd_stmt = conn.prepare(
            "SELECT
                p.id,
                p.folder_id,
                f.path,
                f.name,
                p.path,
                p.file_name,
                COALESCE(p.extension, ''),
                p.size_bytes,
                p.width,
                p.height,
                p.modified_at,
                p.taken_at,
                p.camera,
                p.lens,
                p.favorite,
                p.content_hash,
                p.editing_software,
                COALESCE(p.metadata_status, 'not_inspected')
             FROM photos p
             JOIN folders f ON f.id = p.folder_id
             WHERE COALESCE(p.taken_at, p.modified_at) IS NOT NULL
               AND strftime('%m-%d', COALESCE(p.taken_at, p.modified_at), 'unixepoch', 'localtime') = ?1
             ORDER BY COALESCE(p.taken_at, p.modified_at) DESC
             LIMIT 12",
        )?;
        let rows = otd_stmt.query_map(params![md_str], |r| {
            let ext: String = r.get(6)?;
            let format_group = format_group_for_ext(&ext).to_string();
            Ok(PhotoItem {
                id: r.get(0)?,
                folder_id: r.get(1)?,
                folder_path: r.get(2)?,
                folder_name: r.get(3)?,
                path: r.get(4)?,
                file_name: r.get(5)?,
                extension: ext.to_ascii_uppercase(),
                format_group,
                size_bytes: r.get(7)?,
                width: r.get(8)?,
                height: r.get(9)?,
                modified_at: r.get(10)?,
                taken_at: r.get(11)?,
                camera: r
                    .get::<_, Option<String>>(12)?
                    .map(|s| crate::thumbnails::sanitize_device_text(&s))
                    .filter(|s| !s.is_empty()),
                lens: r
                    .get::<_, Option<String>>(13)?
                    .map(|s| crate::thumbnails::sanitize_device_text(&s))
                    .filter(|s| !s.is_empty()),
                editing_software: r.get(16)?,
                metadata_status: r.get(17)?,
                favorite: r.get::<_, i64>(14)? != 0,
                duplicate: false,
                content_hash: r.get(15)?,
            })
        })?;
        rows.collect::<Result<Vec<_>, _>>()?
    } else {
        Vec::new()
    };

    Ok(TimelineOverviewResponse {
        total_photos,
        total_bytes,
        undated_count,
        years,
        on_this_day,
    })
}

/// Fetch structured catalog rows for the Read-Only Export & Reports utility.
#[allow(clippy::too_many_arguments)]
pub fn list_catalog_export_rows(
    conn: &Connection,
    scope: &str,
    query: Option<&str>,
    filter: Option<&str>,
    root_id: Option<i64>,
    folder_id: Option<i64>,
    meta_filters: &MetadataFilterParams<'_>,
) -> Result<Vec<CatalogExportRow>, AppError> {
    let effective_filter = match scope {
        "all" => Some("all"),
        "favorites" => Some("favorites"),
        "duplicates" => Some("duplicates"),
        _ => filter,
    };
    let effective_query = if scope == "current" { query } else { None };
    let empty_meta = MetadataFilterParams::default();
    let effective_meta = if scope == "current" {
        meta_filters
    } else {
        &empty_meta
    };

    let matched = list_matching_photo_entries(
        conn,
        effective_query,
        effective_filter,
        if scope == "current" { root_id } else { None },
        if scope == "current" { folder_id } else { None },
        effective_meta,
    )?;

    if matched.is_empty() {
        return Ok(Vec::new());
    }

    let mut stmt = conn.prepare(
        "SELECT
            p.id,
            p.file_name,
            p.path,
            f.name,
            COALESCE(p.extension, ''),
            p.size_bytes,
            p.width,
            p.height,
            p.taken_at,
            p.modified_at,
            p.camera,
            p.lens,
            p.editing_software,
            COALESCE(p.metadata_status, 'not_inspected'),
            p.favorite,
            p.content_hash
         FROM photos p
         JOIN folders f ON f.id = p.folder_id
         WHERE p.id = ?1",
    )?;

    let mut rows = Vec::with_capacity(matched.len().min(50_000));
    for (id, _, _, _) in matched.into_iter().take(50_000) {
        if let Some(row) = stmt
            .query_row(params![id], |r| {
                let ext: String = r.get(4)?;
                Ok(CatalogExportRow {
                    id: r.get(0)?,
                    file_name: r.get(1)?,
                    path: r.get(2)?,
                    folder_name: r.get(3)?,
                    extension: ext.to_ascii_uppercase(),
                    size_bytes: r.get(5)?,
                    width: r.get(6)?,
                    height: r.get(7)?,
                    taken_at: r.get(8)?,
                    modified_at: r.get(9)?,
                    camera: r.get(10)?,
                    lens: r.get(11)?,
                    editing_software: r.get(12)?,
                    metadata_status: r.get(13)?,
                    favorite: r.get::<_, i64>(14)? != 0,
                    content_hash: r.get(15)?,
                })
            })
            .optional()?
        {
            rows.push(row);
        }
    }

    Ok(rows)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db;
    use crate::roots;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};

    static LIB_TEST_COUNTER: AtomicU64 = AtomicU64::new(0);

    struct TempLibEnv {
        dir: PathBuf,
        db: db::Db,
        folder_id: i64,
    }

    impl TempLibEnv {
        fn new(label: &str) -> Self {
            let n = LIB_TEST_COUNTER.fetch_add(1, Ordering::Relaxed);
            let dir = std::env::temp_dir().join(format!(
                "picturescan_p3_lib_{}_{}_{}",
                label,
                std::process::id(),
                n
            ));
            let root_dir = dir.join("photos");
            std::fs::create_dir_all(&root_dir).unwrap();
            let database = db::open(&dir.join("test.db")).unwrap();
            let folder_id = {
                let conn = database.conn.lock().unwrap();
                let root = roots::add_scan_root(&conn, &root_dir.to_string_lossy(), None).unwrap();
                conn.execute(
                    "INSERT INTO folders (root_id, path, name, photo_count) VALUES (?1, ?2, 'photos', 0)",
                    params![root.id, root.path],
                )
                .unwrap();
                conn.last_insert_rowid()
            };
            Self {
                dir,
                db: database,
                folder_id,
            }
        }
    }

    impl Drop for TempLibEnv {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    #[test]
    fn p3_lib_001_paginated_queries_non_overlapping_and_complete() {
        let env = TempLibEnv::new("pagination");
        let conn = env.db.conn.lock().unwrap();

        for i in 0..120 {
            conn.execute(
                "INSERT INTO photos (folder_id, path, file_name, extension, size_bytes, modified_at)
                 VALUES (?1, ?2, ?3, 'jpg', ?4, ?5)",
                params![
                    env.folder_id,
                    format!("C:\\p\\img_{:03}.jpg", i),
                    format!("img_{:03}.jpg", i),
                    1000 + i,
                    1_700_000_000 + i
                ],
            )
            .unwrap();
        }

        let mut seen = std::collections::HashSet::new();
        let mut offset = 0;
        loop {
            let page = list_photos(
                &conn,
                None,
                Some("all"),
                Some("date-desc"),
                None,
                50,
                offset,
            )
            .expect("page query");
            assert_eq!(page.total, 120);
            for item in &page.items {
                assert!(seen.insert(item.id), "duplicate id across pages");
            }
            if !page.has_more {
                break;
            }
            offset += page.items.len();
        }
        assert_eq!(seen.len(), 120);
    }

    #[test]
    fn p3_lib_002_filtering_and_sorting() {
        let env = TempLibEnv::new("filter_sort");
        let conn = env.db.conn.lock().unwrap();

        conn.execute(
            "INSERT INTO photos (folder_id, path, file_name, extension, size_bytes, modified_at, content_hash, favorite, camera)
             VALUES
             (?1, 'C:\\p\\a.arw', 'a.arw', 'arw', 5000, 100, 'h_raw', 1, 'Sony A7'),
             (?1, 'C:\\p\\b.jpg', 'b.jpg', 'jpg', 2000, 300, 'h_dup', 0, 'Canon R6'),
             (?1, 'C:\\p\\c.jpg', 'c.jpg', 'jpg', 2000, 200, 'h_dup', 0, 'Canon R6'),
             (?1, 'C:\\p\\d.heic', 'd.heic', 'heic', 1000, 400, 'h_heic', 0, 'iPhone')",
            params![env.folder_id],
        )
        .unwrap();

        let raw_page = list_photos(&conn, None, Some("RAW"), None, None, 50, 0).unwrap();
        assert_eq!(raw_page.total, 1);
        assert_eq!(raw_page.items[0].file_name, "a.arw");

        let dup_page = list_photos(&conn, None, Some("duplicates"), None, None, 50, 0).unwrap();
        assert_eq!(dup_page.total, 2);

        let fav_page = list_photos(&conn, None, Some("favorites"), None, None, 50, 0).unwrap();
        assert_eq!(fav_page.total, 1);

        let by_size =
            list_photos(&conn, None, Some("all"), Some("size-desc"), None, 50, 0).unwrap();
        assert_eq!(by_size.items[0].file_name, "a.arw");

        let by_search = list_photos(&conn, Some("sony"), Some("all"), None, None, 50, 0).unwrap();
        assert_eq!(by_search.total, 1);
    }

    #[test]
    fn p3_lib_004_favorite_toggle_and_bulk_persistence() {
        let env = TempLibEnv::new("favorites");
        let mut conn = env.db.conn.lock().unwrap();

        conn.execute(
            "INSERT INTO photos (folder_id, path, file_name, extension, size_bytes)
             VALUES (?1, 'C:\\p\\1.jpg', '1.jpg', 'jpg', 100), (?1, 'C:\\p\\2.jpg', '2.jpg', 'jpg', 100)",
            params![env.folder_id],
        )
        .unwrap();

        let ids: Vec<i64> = {
            let mut stmt = conn.prepare("SELECT id FROM photos ORDER BY id").unwrap();
            stmt.query_map([], |r| r.get(0))
                .unwrap()
                .collect::<Result<Vec<_>, _>>()
                .unwrap()
        };

        assert!(toggle_favorite(&conn, ids[0]).unwrap());
        assert!(!toggle_favorite(&conn, ids[0]).unwrap());

        assert_eq!(bulk_set_favorite(&mut conn, &ids, true).unwrap(), 2);
        let favs = list_photos(&conn, None, Some("favorites"), None, None, 50, 0).unwrap();
        assert_eq!(favs.total, 2);
    }

    #[test]
    fn perf_001_keyset_cursor_pagination_and_fts_search() {
        let env = TempLibEnv::new("cursor_fts");
        let conn = env.db.conn.lock().unwrap();

        for i in 0..25 {
            conn.execute(
                "INSERT INTO photos (folder_id, path, file_name, extension, size_bytes, modified_at, taken_at, content_hash, camera)
                 VALUES (?1, ?2, ?3, 'jpg', ?4, ?5, ?5, ?6, ?7)",
                params![
                    env.folder_id,
                    format!("C:\\p\\photo_{:02}.jpg", i),
                    format!("photo_{:02}.jpg", i),
                    1000 + i * 10,
                    1700000000 + i * 60,
                    format!("hash_{:02}", i),
                    if i % 5 == 0 { "Fujifilm X-T5" } else { "Canon R5" }
                ],
            )
            .unwrap();
        }

        // Walk all 25 rows via keyset cursor pagination (page size 10 -> 10 + 10 + 5)
        let mut seen = std::collections::HashSet::new();
        let mut cursor: Option<String> = None;
        let mut pages = 0;
        loop {
            let page = list_photos_with_cursor(
                &conn,
                None,
                Some("all"),
                Some("date-desc"),
                None,
                None,
                10,
                0,
                cursor.as_deref(),
                Some(cursor.is_none()),
            )
            .unwrap();
            pages += 1;
            for item in &page.items {
                assert!(seen.insert(item.id), "duplicate item across cursor pages");
            }
            if !page.has_more {
                assert!(page.next_cursor.is_none());
                break;
            }
            assert!(page.next_cursor.is_some());
            cursor = page.next_cursor;
        }
        assert_eq!(pages, 3);
        assert_eq!(seen.len(), 25);

        // FTS5 search by camera model
        let fuji = list_photos(&conn, Some("Fujifilm"), Some("all"), None, None, 50, 0).unwrap();
        assert_eq!(fuji.total, 5);
    }

    #[test]
    fn ux_001_png_and_webp_filter_separately() {
        let env = TempLibEnv::new("png_webp");
        let conn = env.db.conn.lock().unwrap();

        conn.execute(
            "INSERT INTO photos (folder_id, path, file_name, extension, size_bytes)
             VALUES
             (?1, 'C:\\p\\one.png', 'one.png', 'png', 100),
             (?1, 'C:\\p\\two.webp', 'two.webp', 'webp', 120),
             (?1, 'C:\\p\\three.bmp', 'three.bmp', 'bmp', 140)",
            params![env.folder_id],
        )
        .unwrap();

        let png_page = list_photos(&conn, None, Some("PNG"), None, None, 50, 0).unwrap();
        assert_eq!(png_page.total, 1);
        assert_eq!(png_page.items[0].file_name, "one.png");
        assert_eq!(png_page.counts.png, 1);
        assert_eq!(png_page.counts.webp, 1);
        assert_eq!(png_page.counts.other, 1);

        let webp_page = list_photos(&conn, None, Some("WEBP"), None, None, 50, 0).unwrap();
        assert_eq!(webp_page.total, 1);
        assert_eq!(webp_page.items[0].file_name, "two.webp");

        let other_page = list_photos(&conn, None, Some("OTHER"), None, None, 50, 0).unwrap();
        assert_eq!(other_page.total, 1);
        assert_eq!(other_page.items[0].file_name, "three.bmp");
    }

    #[test]
    fn duplicate_group_pagination_keeps_groups_intact_across_pages() {
        let env = TempLibEnv::new("dup_group_pages");
        let mut conn = env.db.conn.lock().unwrap();

        // Group sizes: 2, 3, 5, 18 (larger than page limit 10!), plus 12 more 2-copy groups
        let group_sizes = [2usize, 3, 5, 18, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2];
        let expected_groups = group_sizes.len() as i64;
        let expected_dup_images: usize = group_sizes.iter().sum();

        {
            let tx = conn.transaction().unwrap();
            let mut idx = 0usize;
            for (g, &copies) in group_sizes.iter().enumerate() {
                let hash = format!("dup_hash_{:03}", g);
                for c in 0..copies {
                    idx += 1;
                    // Vary filenames and timestamps deliberately so date sorting would interleave them
                    tx.execute(
                        "INSERT INTO photos (folder_id, path, path_key, file_name, extension, size_bytes, modified_at, content_hash, favorite)
                         VALUES (?1, ?2, ?3, ?4, 'jpg', ?5, ?6, ?7, ?8)",
                        params![
                            env.folder_id,
                            format!("C:\\p\\dir_{}\\img_{:04}.jpg", c, idx),
                            format!("c:\\p\\dir_{}\\img_{:04}.jpg", c, idx),
                            format!("different_name_{:04}.jpg", idx),
                            5000 + g as i64 * 100,
                            1_700_000_000 + ((idx * 37) % 1000) as i64,
                            hash,
                            if c == 0 { 1 } else { 0 }
                        ],
                    )
                    .unwrap();
                }
            }
            // Add unique files with similar filenames that must NEVER appear in Duplicates
            for u in 0..10 {
                tx.execute(
                    "INSERT INTO photos (folder_id, path, path_key, file_name, extension, size_bytes, modified_at, content_hash)
                     VALUES (?1, ?2, ?3, ?4, 'jpg', 1234, 1700000500, ?5)",
                    params![
                        env.folder_id,
                        format!("C:\\p\\uniq\\IMG_001_{}.jpg", u),
                        format!("c:\\p\\uniq\\img_001_{}.jpg", u),
                        format!("IMG_001 ({}).jpg", u),
                        format!("unique_hash_{:03}", u),
                    ],
                )
                .unwrap();
            }
            tx.commit().unwrap();
        }

        // Paginate with small limit = 10 to force many page boundaries (including the 18-copy group)
        let mut seen_ids = std::collections::HashSet::new();
        let mut seen_hashes = std::collections::HashSet::new();
        let mut cursor: Option<String> = None;
        let mut pages = 0usize;

        loop {
            let page = list_photos_with_cursor(
                &conn,
                None,
                Some("duplicates"),
                Some("date-desc"),
                None,
                None,
                10,
                0,
                cursor.as_deref(),
                Some(cursor.is_none()),
            )
            .unwrap();

            if pages == 0 {
                assert_eq!(page.total, expected_dup_images as i64);
                assert_eq!(page.total_groups, Some(expected_groups));
                assert_eq!(page.counts.duplicates, expected_dup_images as i64);
                assert_eq!(page.counts.duplicate_groups, expected_groups);
            }
            pages += 1;

            // Count per-hash on this page: every hash on this page must be COMPLETE (>= 2)
            // and must NEVER have appeared on an earlier page (zero split groups!)
            let mut page_hash_counts: std::collections::HashMap<String, usize> =
                std::collections::HashMap::new();
            for item in &page.items {
                assert!(item.duplicate);
                assert!(seen_ids.insert(item.id), "duplicate id across pages");
                let h = item.content_hash.clone().expect("content_hash present");
                assert!(
                    !seen_hashes.contains(&h),
                    "group {} was split across pages!",
                    h
                );
                *page_hash_counts.entry(h).or_insert(0) += 1;
            }
            for (h, cnt) in page_hash_counts {
                assert!(cnt >= 2, "every duplicate group must have >= 2 copies");
                seen_hashes.insert(h);
            }

            if !page.has_more {
                assert!(page.next_cursor.is_none());
                break;
            }
            assert!(page.next_cursor.is_some());
            cursor = page.next_cursor;
        }

        assert!(pages >= 4, "should span multiple pages");
        assert_eq!(seen_ids.len(), expected_dup_images);
        assert_eq!(seen_hashes.len(), expected_groups as usize);
    }

    #[test]
    fn large_scale_keyset_pagination_1k_10k_50k_complete_and_consistent() {
        let env = TempLibEnv::new("large_pagination");
        let mut conn = env.db.conn.lock().unwrap();

        let total_photos = 50_000i64;
        {
            let tx = conn.transaction().unwrap();
            let mut stmt = tx
                .prepare(
                    "INSERT INTO photos (folder_id, path, path_key, file_name, extension, size_bytes, modified_at, taken_at, content_hash)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?7, ?8)",
                )
                .unwrap();
            for i in 0..total_photos {
                // First 1,000 photos form 250 duplicate groups of 4 copies each; rest unique
                let hash = if i < 1_000 {
                    format!("grp_{:04}", i / 4)
                } else {
                    format!("uniq_{:06}", i)
                };
                let ext = if i % 5 == 0 { "arw" } else { "jpg" };
                stmt.execute(params![
                    env.folder_id,
                    format!("C:\\lib\\f{:03}\\photo_{:06}.{}", i / 200, i, ext),
                    format!("c:\\lib\\f{:03}\\photo_{:06}.{}", i / 200, i, ext),
                    format!("photo_{:06}.{}", i, ext),
                    ext,
                    1_000 + (i % 9_973),
                    1_700_000_000 + (i % 10_000),
                    hash
                ])
                .unwrap();
            }
            drop(stmt);
            tx.commit().unwrap();
        }

        // 1. Traverse all 50,000 rows via keyset cursor pagination (date-desc)
        let mut seen = std::collections::HashSet::with_capacity(total_photos as usize);
        let mut cursor: Option<String> = None;
        loop {
            let page = list_photos_with_cursor(
                &conn,
                None,
                Some("all"),
                Some("date-desc"),
                None,
                None,
                500,
                0,
                cursor.as_deref(),
                Some(cursor.is_none()),
            )
            .unwrap();
            for item in &page.items {
                assert!(seen.insert(item.id), "duplicate id during 50k pagination");
            }
            if !page.has_more {
                break;
            }
            cursor = page.next_cursor;
        }
        assert_eq!(seen.len(), total_photos as usize);

        // 2. Verify filtered RAW pagination reaches all 10,000 RAW photos with size-desc sort
        let mut seen_raw = std::collections::HashSet::with_capacity(10_000);
        let mut raw_cursor: Option<String> = None;
        loop {
            let page = list_photos_with_cursor(
                &conn,
                None,
                Some("RAW"),
                Some("size-desc"),
                None,
                None,
                500,
                0,
                raw_cursor.as_deref(),
                Some(false),
            )
            .unwrap();
            for item in &page.items {
                assert_eq!(item.format_group, "RAW");
                assert!(seen_raw.insert(item.id));
            }
            if !page.has_more {
                break;
            }
            raw_cursor = page.next_cursor;
        }
        assert_eq!(seen_raw.len(), 10_000);

        // 3. Verify all 250 duplicate groups (1,000 images) paginate intact with zero splits
        let mut seen_dup_ids = std::collections::HashSet::with_capacity(1_000);
        let mut seen_dup_hashes = std::collections::HashSet::with_capacity(250);
        let mut dup_cursor: Option<String> = None;
        loop {
            let page = list_photos_with_cursor(
                &conn,
                None,
                Some("duplicates"),
                Some("date-desc"),
                None,
                None,
                60,
                0,
                dup_cursor.as_deref(),
                Some(dup_cursor.is_none()),
            )
            .unwrap();
            let mut page_hashes = std::collections::HashSet::new();
            for item in &page.items {
                assert!(seen_dup_ids.insert(item.id));
                let h = item.content_hash.clone().unwrap();
                assert!(!seen_dup_hashes.contains(&h), "split group across pages");
                page_hashes.insert(h);
            }
            seen_dup_hashes.extend(page_hashes);
            if !page.has_more {
                break;
            }
            dup_cursor = page.next_cursor;
        }
        assert_eq!(seen_dup_ids.len(), 1_000);
        assert_eq!(seen_dup_hashes.len(), 250);
    }

    #[test]
    fn h1_non_duplicate_page_marks_duplicates_without_materializing_cte() {
        let env = TempLibEnv::new("h1_no_cte");
        let conn = env.db.conn.lock().unwrap();

        conn.execute(
            "INSERT INTO photos (folder_id, path, path_key, file_name, extension, size_bytes, modified_at, content_hash)
             VALUES
             (?1, 'C:\\p\\d1.jpg', 'c:\\p\\d1.jpg', 'd1.jpg', 'jpg', 1000, 300, 'dup_h'),
             (?1, 'C:\\p\\d2.jpg', 'c:\\p\\d2.jpg', 'd2.jpg', 'jpg', 1000, 200, 'dup_h'),
             (?1, 'C:\\p\\u1.jpg', 'c:\\p\\u1.jpg', 'u1.jpg', 'jpg', 1000, 100, 'uniq_h')",
            params![env.folder_id],
        )
        .unwrap();

        let page = list_photos_with_cursor(
            &conn,
            None,
            Some("all"),
            Some("date-desc"),
            None,
            None,
            60,
            0,
            None,
            Some(false),
        )
        .unwrap();

        assert_eq!(page.total, 3);
        assert_eq!(page.items.len(), 3);
        assert!(
            page.items
                .iter()
                .find(|i| i.file_name == "d1.jpg")
                .unwrap()
                .duplicate
        );
        assert!(
            page.items
                .iter()
                .find(|i| i.file_name == "d2.jpg")
                .unwrap()
                .duplicate
        );
        assert!(
            !page
                .items
                .iter()
                .find(|i| i.file_name == "u1.jpg")
                .unwrap()
                .duplicate
        );

        // Verify counts were skipped when include_counts = false (H-2)
        assert_eq!(page.counts.all, 0);
        let async_counts = get_filter_counts(&conn).unwrap();
        assert_eq!(async_counts.all, 3);
        assert_eq!(async_counts.duplicates, 2);
        assert_eq!(async_counts.duplicate_groups, 1);
    }

    #[test]
    fn list_duplicate_groups_computes_clusters_reclaimable_bytes_and_root_breakdown() {
        let env = TempLibEnv::new("dup_groups");
        let conn = env.db.conn.lock().unwrap();

        conn.execute(
            "INSERT INTO photos (folder_id, path, path_key, file_name, extension, size_bytes, modified_at, content_hash, favorite)
             VALUES
             (?1, 'C:\\p\\a1.jpg', 'c:\\p\\a1.jpg', 'a1.jpg', 'jpg', 10000, 300, 'hash_a', 1),
             (?1, 'C:\\p\\a2.jpg', 'c:\\p\\a2.jpg', 'a2.jpg', 'jpg', 10000, 200, 'hash_a', 0),
             (?1, 'C:\\p\\a3.jpg', 'c:\\p\\a3.jpg', 'a3.jpg', 'jpg', 10000, 100, 'hash_a', 0),
             (?1, 'C:\\p\\b1.arw', 'c:\\p\\b1.arw', 'b1.arw', 'arw', 50000, 400, 'hash_b', 0),
             (?1, 'C:\\p\\b2.arw', 'c:\\p\\b2.arw', 'b2.arw', 'arw', 50000, 400, 'hash_b', 0),
             (?1, 'C:\\p\\uniq.jpg', 'c:\\p\\uniq.jpg', 'uniq.jpg', 'jpg', 8000, 500, 'hash_u', 0)",
            params![env.folder_id],
        )
        .unwrap();

        let res = list_duplicate_groups(&conn, 0, 10, None, Some("reclaimable-desc")).unwrap();
        assert_eq!(res.total_groups, 2);
        assert_eq!(res.total_files, 5);
        assert_eq!(res.total_bytes, 130_000);
        assert_eq!(res.reclaimable_bytes, 70_000);
        assert!(!res.has_more);
        assert_eq!(res.groups.len(), 2);
        // hash_b has 50_000 reclaimable vs hash_a 20_000 reclaimable
        assert_eq!(res.groups[0].content_hash, "hash_b");
        assert_eq!(res.groups[0].copy_count, 2);
        assert_eq!(res.groups[0].reclaimable_bytes, 50_000);
        assert_eq!(res.groups[1].content_hash, "hash_a");
        assert_eq!(res.groups[1].copy_count, 3);
        assert_eq!(res.groups[1].reclaimable_bytes, 20_000);
        assert!(res.groups[1].items[0].photo.favorite);
        assert_eq!(res.root_breakdown.len(), 1);
        assert_eq!(res.root_breakdown[0].copy_count, 5);
    }

    #[test]
    fn get_metadata_insights_and_filtered_library_queries_work_together() {
        let env = TempLibEnv::new("insights");
        let conn = env.db.conn.lock().unwrap();

        conn.execute(
            "INSERT INTO photos (folder_id, path, path_key, file_name, extension, size_bytes, modified_at, camera, lens, editing_software, metadata_status, hdr_status, metadata_json)
             VALUES
             (?1, 'C:\\p\\1.arw', 'c:\\p\\1.arw', '1.arw', 'arw', 40000, 100, 'Sony ILCE-7M3', 'FE 35mm F1.4 GM', NULL, 'complete', 'hdr', '{\"hdr\":{\"status\":\"hdr\"}}'),
             (?1, 'C:\\p\\2.jpg', 'c:\\p\\2.jpg', '2.jpg', 'jpg', 12000, 200, 'Sony ILCE-7M3', 'FE 35mm F1.4 GM', 'Adobe Lightroom Classic', 'complete', 'hdr_capture_sdr_output', '{\"hdr\":{\"status\":\"hdr_capture_sdr_output\"}}'),
             (?1, 'C:\\p\\3.jpg', 'c:\\p\\3.jpg', '3.jpg', 'jpg', 9000, 300, 'Nikon D5000', NULL, NULL, 'partial', 'unknown', NULL)",
            params![env.folder_id],
        )
        .unwrap();

        let insights = get_metadata_insights(&conn).unwrap();
        assert_eq!(insights.total_photos, 3);
        assert_eq!(insights.cameras.len(), 2);
        assert_eq!(insights.cameras[0].label, "Sony ILCE-7M3");
        assert_eq!(insights.cameras[0].count, 2);
        assert_eq!(insights.lenses.len(), 1);
        assert_eq!(insights.lenses[0].label, "FE 35mm F1.4 GM");
        assert_eq!(insights.workflow.original_unedited, 2);
        assert_eq!(insights.workflow.edited_count, 1);
        assert_eq!(insights.workflow.top_software[0].label, "Adobe Lightroom Classic");
        assert_eq!(insights.hdr.native_hdr, 1);
        assert_eq!(insights.hdr.hdr_capture_sdr, 1);
        assert_eq!(insights.hdr.standard_or_unknown, 1);
        assert_eq!(insights.health.complete, 2);
        assert_eq!(insights.health.partial, 1);
        assert_eq!(insights.roots_needing_deep_scan.len(), 1);

        // Verify metadata-filtered list_photos_with_filters
        let hdr_page = list_photos_with_filters(
            &conn,
            None,
            Some("all"),
            Some("date-desc"),
            None,
            None,
            60,
            0,
            None,
            Some(false),
            &MetadataFilterParams {
                hdr_status: Some("hdr"),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(hdr_page.total, 1);
        assert_eq!(hdr_page.items[0].file_name, "1.arw");

        let sw_page = list_photos_with_filters(
            &conn,
            None,
            Some("all"),
            Some("date-desc"),
            None,
            None,
            60,
            0,
            None,
            Some(false),
            &MetadataFilterParams {
                editing_software: Some("Adobe Lightroom Classic"),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(sw_page.total, 1);
        assert_eq!(sw_page.items[0].file_name, "2.jpg");
    }

    #[test]
    fn duplicate_delete_candidate_blocks_last_remaining_copy() {
        let env = TempLibEnv::new("recycle_guard");
        let mut conn = env.db.conn.lock().unwrap();

        conn.execute(
            "INSERT INTO photos (folder_id, path, path_key, file_name, extension, size_bytes, modified_at, content_hash)
             VALUES
             (?1, 'C:\\p\\copy1.jpg', 'c:\\p\\copy1.jpg', 'copy1.jpg', 'jpg', 5000, 100, 'dup_hash_1'),
             (?1, 'C:\\p\\copy2.jpg', 'c:\\p\\copy2.jpg', 'copy2.jpg', 'jpg', 5000, 100, 'dup_hash_1')",
            params![env.folder_id],
        )
        .unwrap();

        let id1: i64 = conn
            .query_row(
                "SELECT id FROM photos WHERE file_name = 'copy1.jpg'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        let id2: i64 = conn
            .query_row(
                "SELECT id FROM photos WHERE file_name = 'copy2.jpg'",
                [],
                |r| r.get(0),
            )
            .unwrap();

        let cand = get_duplicate_delete_candidate(&conn, id1).unwrap();
        assert_eq!(cand.sibling_count, 1);

        let res = remove_recycled_duplicate_from_db(&mut conn, &cand, true).unwrap();
        assert_eq!(res.deleted_photo_id, id1);
        assert_eq!(res.remaining_in_group, 1);
        assert_eq!(res.freed_bytes, 5000);

        // Now copy2 is the last remaining copy — must be blocked!
        let err = get_duplicate_delete_candidate(&conn, id2).unwrap_err();
        assert!(matches!(err, AppError::InvalidPath(_)));
    }

    #[test]
    fn crud_helpers_validate_names_rename_and_remove_photos() {
        assert!(validate_new_file_name("").is_err());
        assert!(validate_new_file_name("..").is_err());
        assert!(validate_new_file_name("bad/name.jpg").is_err());
        assert!(validate_new_file_name("CON.jpg").is_err());
        assert!(validate_new_file_name("nul").is_err());
        assert!(validate_new_file_name("trailing.").is_err());
        assert_eq!(validate_new_file_name("  Vacation 01.jpg ").unwrap(), "Vacation 01.jpg");

        let env = TempLibEnv::new("crud_ops");
        let mut conn = env.db.conn.lock().unwrap();
        conn.execute(
            "UPDATE folders SET photo_count = 1 WHERE id = ?1",
            params![env.folder_id],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO photos (folder_id, path, path_key, file_name, extension, size_bytes, modified_at)
             VALUES (?1, 'C:\\p\\old.jpg', 'c:\\p\\old.jpg', 'old.jpg', 'jpg', 4096, 100)",
            params![env.folder_id],
        )
        .unwrap();
        let pid = conn.last_insert_rowid();

        let renamed =
            update_renamed_photo_in_db(&mut conn, pid, "C:\\p\\new_name.jpg", "new_name.jpg")
                .unwrap();
        assert_eq!(renamed.file_name, "new_name.jpg");
        assert_eq!(renamed.path, "C:\\p\\new_name.jpg");

        let (freed, removed_roots) = remove_photos_from_db(
            &mut conn,
            &[(pid, env.folder_id, 4096)],
            "photos_recycled",
            "Moved 1 photo to Recycle Bin",
        )
        .unwrap();
        assert_eq!(freed, 4096);
        assert_eq!(removed_roots, 0);
        let remaining: i64 = conn
            .query_row("SELECT COUNT(*) FROM photos WHERE id = ?1", params![pid], |r| {
                r.get(0)
            })
            .unwrap();
        assert_eq!(remaining, 0);
        let remaining_roots: i64 = conn
            .query_row("SELECT COUNT(*) FROM scan_roots", [], |r| r.get(0))
            .unwrap();
        assert_eq!(remaining_roots, 1);
    }

    #[test]
    fn timeline_buckets_date_range_filter_and_catalog_export_work() {
        let env = TempLibEnv::new("timeline_export");
        let conn = env.db.conn.lock().unwrap();

        // 2025-06-15 12:00:00 UTC = 1749988800, 2026-03-10 12:00:00 UTC = 1773144000
        conn.execute(
            "INSERT INTO photos (folder_id, path, path_key, file_name, extension, size_bytes, taken_at, modified_at, camera, favorite)
             VALUES
             (?1, 'C:\\p\\2025.jpg', 'c:\\p\\2025.jpg', '2025.jpg', 'jpg', 1000, 1749988800, 1749988800, 'Sony A7', 1),
             (?1, 'C:\\p\\2026.jpg', 'c:\\p\\2026.jpg', '2026.jpg', 'jpg', 2000, 1773144000, 1773144000, 'Nikon D5000', 0)",
            params![env.folder_id],
        )
        .unwrap();

        let tl = get_timeline_buckets(&conn, Some(6), Some(15)).unwrap();
        assert_eq!(tl.total_photos, 2);
        assert_eq!(tl.years.len(), 2);
        assert_eq!(tl.years[0].year, 2026);
        assert_eq!(tl.years[1].year, 2025);

        let page_2025 = list_photos_with_filters(
            &conn,
            None,
            Some("all"),
            Some("date-desc"),
            None,
            None,
            60,
            0,
            None,
            Some(false),
            &MetadataFilterParams {
                date_from: Some(tl.years[1].start_ts),
                date_to: Some(tl.years[1].end_ts),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(page_2025.total, 1);
        assert_eq!(page_2025.items[0].file_name, "2025.jpg");

        let fav_rows = list_catalog_export_rows(
            &conn,
            "favorites",
            None,
            None,
            None,
            None,
            &MetadataFilterParams::default(),
        )
        .unwrap();
        assert_eq!(fav_rows.len(), 1);
        assert_eq!(fav_rows[0].file_name, "2025.jpg");
    }

    #[test]
    fn move_into_unindexed_subfolder_inside_monitored_root_preserves_photo_and_favorite() {
        let env = TempLibEnv::new("move_unindexed_sub");
        let mut conn = env.db.conn.lock().unwrap();
        let root_path: String = conn
            .query_row("SELECT path FROM scan_roots LIMIT 1", [], |r| r.get(0))
            .unwrap();
        let old_path = std::path::Path::new(&root_path)
            .join("orig.jpg")
            .to_string_lossy()
            .into_owned();
        conn.execute(
            "INSERT INTO photos (folder_id, path, path_key, file_name, extension, size_bytes, favorite, metadata_status, metadata_json)
             VALUES (?1, ?2, ?3, 'orig.jpg', 'jpg', 4096, 1, 'complete', '{\"extractionStatus\":\"complete\"}')",
            params![
                env.folder_id,
                &old_path,
                crate::roots::path_comparison_key(&old_path)
            ],
        )
        .unwrap();
        let photo_id = conn.last_insert_rowid();

        let new_sub = std::path::Path::new(&root_path)
            .join("NewAlbum")
            .join("Day1")
            .to_string_lossy()
            .into_owned();
        let new_path = std::path::Path::new(&new_sub)
            .join("orig.jpg")
            .to_string_lossy()
            .into_owned();
        let pruned = apply_moved_photo_in_db(
            &mut conn,
            photo_id,
            env.folder_id,
            &new_path,
            "orig.jpg",
            &new_sub,
        )
        .unwrap();
        assert!(!pruned);

        // Photo ID, favorite flag, and metadata_json must all be preserved in the new folder
        let (path_after, fav_after, status_after): (String, i64, String) = conn
            .query_row(
                "SELECT path, favorite, metadata_status FROM photos WHERE id = ?1",
                params![photo_id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .unwrap();
        assert_eq!(path_after, new_path);
        assert_eq!(fav_after, 1);
        assert_eq!(status_after, "complete");
    }

    #[test]
    fn search_query_matches_all_photo_fields_and_metadata() {
        let env = TempLibEnv::new("search_all_fields");
        let conn = env.db.conn.lock().unwrap();
        let p1 = format!("{}\\IMG_001.ARW", env.dir.display());
        let p2 = format!("{}\\sunset_hdr.jpg", env.dir.display());
        // 2026-08-15T10:00:00Z = 1786788000
        conn.execute(
            "INSERT INTO photos (folder_id, path, path_key, file_name, extension, size_bytes, width, height, taken_at, camera, lens, editing_software, favorite, hdr_status, metadata_status, content_hash, metadata_json)
             VALUES (?1, ?2, ?3, 'IMG_001.ARW', 'arw', 24000000, 6000, 4000, 1786788000, 'Sony ILCE-7M4', 'FE 35mm F1.4 GM', 'Adobe Lightroom Classic 13.2', 1, 'unknown', 'complete', 'blake3_alpha_999', '{\"iptc\":{\"keywords\":[\"Kyoto\",\"Temple\"]}}')",
            params![env.folder_id, &p1, crate::roots::path_comparison_key(&p1)],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO photos (folder_id, path, path_key, file_name, extension, size_bytes, width, height, taken_at, camera, lens, editing_software, favorite, hdr_status, metadata_status, content_hash, metadata_json)
             VALUES (?1, ?2, ?3, 'sunset_hdr.jpg', 'jpg', 4000000, 4032, 3024, 1735689600, 'Google Pixel 8', NULL, NULL, 0, 'hdr', 'complete', 'blake3_beta_888', '{\"hdr\":{\"status\":\"hdr\",\"format\":\"UltraHDR\"}}')",
            params![env.folder_id, &p2, crate::roots::path_comparison_key(&p2)],
        )
        .unwrap();

        let search = |q: &str| {
            list_photos(&conn, Some(q), None, None, None, 20, 0)
                .unwrap()
                .items
                .into_iter()
                .map(|p| p.file_name)
                .collect::<Vec<_>>()
        };

        assert_eq!(search("35mm"), vec!["IMG_001.ARW"]);
        assert_eq!(search("Lightroom"), vec!["IMG_001.ARW"]);
        assert_eq!(search("001"), vec!["IMG_001.ARW"]);
        assert_eq!(search("raw"), vec!["IMG_001.ARW"]);
        assert_eq!(search("6000x4000"), vec!["IMG_001.ARW"]);
        assert_eq!(search("2026-08"), vec!["IMG_001.ARW"]);
        assert_eq!(search("Kyoto"), vec!["IMG_001.ARW"]);
        assert_eq!(search("favorite"), vec!["IMG_001.ARW"]);
        assert_eq!(search("sony 35mm 2026"), vec!["IMG_001.ARW"]);
        assert_eq!(search("hdr"), vec!["sunset_hdr.jpg"]);
        assert_eq!(search("UltraHDR"), vec!["sunset_hdr.jpg"]);
        assert_eq!(search("pixel 4032x3024"), vec!["sunset_hdr.jpg"]);
    }
}
