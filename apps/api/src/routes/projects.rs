//! Cloud projects with immutable versions and optimistic concurrency: an
//! upload names the version it was based on and fails with 409 when the
//! project moved on, so newer work is never overwritten silently.

use axum::body::Body;
use axum::extract::{Path, Request, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use serde::{Deserialize, Serialize};
use serde_json::json;
use utoipa::ToSchema;
use uuid::Uuid;

use super::account::hex;
use super::{ErrorBody, rfc3339};
use crate::audit;
use crate::auth::CurrentUser;
use crate::error::{AppError, AppResult, Json};
use crate::middleware::ClientIp;
use crate::ratelimit::Bucket;
use crate::state::AppState;
use crate::storage::{self, StagedObject};

const MAX_THUMBNAIL_BYTES: usize = 1024 * 1024;

#[derive(Serialize, ToSchema, sqlx::FromRow)]
pub struct ProjectDto {
    pub id: Uuid,
    pub title: String,
    pub width: i32,
    pub height: i32,
    pub size_bytes: i64,
    pub current_version: i32,
    pub has_thumbnail: bool,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(sqlx::FromRow)]
struct ProjectRow {
    id: Uuid,
    title: String,
    width: i32,
    height: i32,
    size_bytes: i64,
    current_version: i32,
    thumbnail_key: Option<String>,
    created_at: time::OffsetDateTime,
    updated_at: time::OffsetDateTime,
}

impl From<ProjectRow> for ProjectDto {
    fn from(r: ProjectRow) -> Self {
        Self {
            id: r.id,
            title: r.title,
            width: r.width,
            height: r.height,
            size_bytes: r.size_bytes,
            current_version: r.current_version,
            has_thumbnail: r.thumbnail_key.is_some(),
            created_at: rfc3339(r.created_at),
            updated_at: rfc3339(r.updated_at),
        }
    }
}

const COLUMNS: &str =
    "id, title, width, height, size_bytes, current_version, thumbnail_key, created_at, updated_at";

/// Loads a project owned by `owner`; other users' projects are reported as
/// missing (no existence oracle).
async fn owned(state: &AppState, owner: Uuid, id: Uuid) -> AppResult<ProjectRow> {
    sqlx::query_as::<_, ProjectRow>(sqlx::AssertSqlSafe(format!(
        "SELECT {COLUMNS} FROM projects WHERE id = $1 AND owner_id = $2"
    )))
    .bind(id)
    .bind(owner)
    .fetch_optional(&state.db)
    .await?
    .ok_or_else(AppError::not_found)
}

fn validate_title(t: &str) -> AppResult<String> {
    let t = t.trim();
    if t.is_empty() || t.chars().count() > 200 || t.chars().any(char::is_control) {
        return Err(AppError::bad_request(
            "invalid_title",
            "Titles must be 1–200 characters.",
        ));
    }
    Ok(t.to_owned())
}

fn validate_dims(w: i64, h: i64) -> AppResult<(i32, i32)> {
    let ok = |v: i64| (1..=100_000).contains(&v);
    if ok(w) && ok(h) {
        Ok((w as i32, h as i32))
    } else {
        Err(AppError::bad_request(
            "invalid_dimensions",
            "Width and height must be between 1 and 100000.",
        ))
    }
}

#[utoipa::path(get, path = "/api/v1/projects", tag = "projects", responses((status = 200, body = Vec<ProjectDto>), (status = 401, body = ErrorBody)))]
pub async fn list(
    State(state): State<AppState>,
    cu: CurrentUser,
) -> AppResult<axum::Json<Vec<ProjectDto>>> {
    let rows = sqlx::query_as::<_, ProjectRow>(sqlx::AssertSqlSafe(format!(
        "SELECT {COLUMNS} FROM projects WHERE owner_id = $1 ORDER BY updated_at DESC LIMIT 1000"
    )))
    .bind(cu.user.id)
    .fetch_all(&state.db)
    .await?;
    Ok(axum::Json(rows.into_iter().map(ProjectDto::from).collect()))
}

#[derive(Deserialize, ToSchema)]
pub struct CreateProject {
    pub title: String,
    pub width: i64,
    pub height: i64,
}

#[utoipa::path(post, path = "/api/v1/projects", tag = "projects", request_body = CreateProject,
    responses((status = 201, body = ProjectDto), (status = 400, body = ErrorBody), (status = 403, body = ErrorBody)))]
pub async fn create(
    State(state): State<AppState>,
    cu: CurrentUser,
    Json(req): Json<CreateProject>,
) -> AppResult<impl IntoResponse> {
    if cu.user.email_verified_at.is_none() {
        return Err(AppError::forbidden(
            "Confirm your email address before saving projects to the cloud.",
        )
        .with_details(json!({ "reason": "email_unverified" })));
    }
    let title = validate_title(&req.title)?;
    let (w, h) = validate_dims(req.width, req.height)?;
    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM projects WHERE owner_id = $1")
        .bind(cu.user.id)
        .fetch_one(&state.db)
        .await?;
    if count >= state.config.max_projects_per_user {
        return Err(AppError::conflict(
            "project_limit",
            format!(
                "Accounts can hold up to {} cloud projects.",
                state.config.max_projects_per_user
            ),
        ));
    }
    let row = sqlx::query_as::<_, ProjectRow>(sqlx::AssertSqlSafe(format!("INSERT INTO projects (id, owner_id, title, width, height) VALUES ($1, $2, $3, $4, $5) RETURNING {COLUMNS}")))
        .bind(Uuid::now_v7())
        .bind(cu.user.id)
        .bind(title)
        .bind(w)
        .bind(h)
        .fetch_one(&state.db)
        .await?;
    Ok((StatusCode::CREATED, axum::Json(ProjectDto::from(row))))
}

#[utoipa::path(get, path = "/api/v1/projects/{id}", tag = "projects", params(("id" = Uuid, Path)), responses((status = 200, body = ProjectDto), (status = 404, body = ErrorBody)))]
pub async fn get(
    State(state): State<AppState>,
    cu: CurrentUser,
    Path(id): Path<Uuid>,
) -> AppResult<axum::Json<ProjectDto>> {
    Ok(axum::Json(owned(&state, cu.user.id, id).await?.into()))
}

#[derive(Deserialize, ToSchema)]
pub struct RenameProject {
    pub title: String,
}

#[utoipa::path(patch, path = "/api/v1/projects/{id}", tag = "projects", params(("id" = Uuid, Path)), request_body = RenameProject,
    responses((status = 200, body = ProjectDto), (status = 404, body = ErrorBody)))]
pub async fn rename(
    State(state): State<AppState>,
    cu: CurrentUser,
    Path(id): Path<Uuid>,
    Json(req): Json<RenameProject>,
) -> AppResult<axum::Json<ProjectDto>> {
    let title = validate_title(&req.title)?;
    let row = sqlx::query_as::<_, ProjectRow>(sqlx::AssertSqlSafe(format!("UPDATE projects SET title = $3, updated_at = now() WHERE id = $1 AND owner_id = $2 RETURNING {COLUMNS}")))
        .bind(id)
        .bind(cu.user.id)
        .bind(title)
        .fetch_optional(&state.db)
        .await?
        .ok_or_else(AppError::not_found)?;
    Ok(axum::Json(row.into()))
}

#[utoipa::path(delete, path = "/api/v1/projects/{id}", tag = "projects", params(("id" = Uuid, Path)), responses((status = 204), (status = 404, body = ErrorBody)))]
pub async fn delete(
    State(state): State<AppState>,
    cu: CurrentUser,
    ip: ClientIp,
    Path(id): Path<Uuid>,
) -> AppResult<StatusCode> {
    let mut tx = state.db.begin().await?;
    let found: Option<Uuid> =
        sqlx::query_scalar("SELECT id FROM projects WHERE id = $1 AND owner_id = $2 FOR UPDATE")
            .bind(id)
            .bind(cu.user.id)
            .fetch_optional(&mut *tx)
            .await?;
    if found.is_none() {
        return Err(AppError::not_found());
    }
    sqlx::query(
        "INSERT INTO storage_deletions (storage_key)
         SELECT storage_key FROM project_versions WHERE project_id = $1
         UNION SELECT thumbnail_key FROM projects WHERE id = $1 AND thumbnail_key IS NOT NULL
         ON CONFLICT DO NOTHING",
    )
    .bind(id)
    .execute(&mut *tx)
    .await?;
    sqlx::query("DELETE FROM projects WHERE id = $1")
        .bind(id)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    audit::record(
        &state.db,
        Some(cu.user.id),
        "project_deleted",
        Some(ip),
        json!({ "project": id }),
    )
    .await;
    crate::maintenance::process_deletions(&state).await;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Serialize, ToSchema)]
pub struct VersionDto {
    pub version: i32,
    pub size_bytes: i64,
    /// Hex-encoded SHA-256 of the project file.
    pub sha256: String,
    pub created_at: String,
}

#[utoipa::path(get, path = "/api/v1/projects/{id}/versions", tag = "projects", params(("id" = Uuid, Path)), responses((status = 200, body = Vec<VersionDto>), (status = 404, body = ErrorBody)))]
pub async fn versions(
    State(state): State<AppState>,
    cu: CurrentUser,
    Path(id): Path<Uuid>,
) -> AppResult<axum::Json<Vec<VersionDto>>> {
    owned(&state, cu.user.id, id).await?;
    let rows: Vec<(i32, i64, Vec<u8>, time::OffsetDateTime)> = sqlx::query_as("SELECT version, size_bytes, sha256, created_at FROM project_versions WHERE project_id = $1 ORDER BY version DESC").bind(id).fetch_all(&state.db).await?;
    Ok(axum::Json(
        rows.into_iter()
            .map(|(v, s, h, c)| VersionDto {
                version: v,
                size_bytes: s,
                sha256: hex(&h),
                created_at: rfc3339(c),
            })
            .collect(),
    ))
}

fn header_str<'a>(h: &'a HeaderMap, name: &str) -> Option<&'a str> {
    h.get(name).and_then(|v| v.to_str().ok()).map(str::trim)
}

fn parse_sha256(s: &str) -> Option<[u8; 32]> {
    if s.len() != 64 {
        return None;
    }
    let mut out = [0u8; 32];
    for (i, chunk) in s.as_bytes().chunks(2).enumerate() {
        let hexs = std::str::from_utf8(chunk).ok()?;
        out[i] = u8::from_str_radix(hexs, 16).ok()?;
    }
    Some(out)
}

/// Validates the container structure (header and index checksums) and
/// extracts the embedded thumbnail, if any.
fn inspect_project(bytes: &[u8]) -> Result<Option<Vec<u8>>, String> {
    engine_project::container::Reader::open(bytes).map_err(|e| e.to_string())?;
    let thumb = engine_project::read_thumbnail(bytes).map_err(|e| e.to_string())?;
    Ok(thumb.filter(|t| t.len() <= MAX_THUMBNAIL_BYTES && t.starts_with(b"\x89PNG\r\n\x1a\n")))
}

/// Uploads a new version (`application/x-rasterveil` body).
///
/// Required headers: `X-Base-Version` (the version the client edited, 0 for
/// the first upload) and `X-Content-SHA256`. Optional: `X-Image-Width`,
/// `X-Image-Height`.
#[utoipa::path(post, path = "/api/v1/projects/{id}/versions", tag = "projects", params(("id" = Uuid, Path)),
    request_body(content = Vec<u8>, content_type = "application/x-rasterveil"),
    responses((status = 201, body = VersionDto), (status = 400, body = ErrorBody), (status = 409, body = ErrorBody, description = "version_conflict or quota_exceeded"), (status = 413, body = ErrorBody)))]
pub async fn upload(
    State(state): State<AppState>,
    cu: CurrentUser,
    ip: ClientIp,
    Path(id): Path<Uuid>,
    req: Request,
) -> AppResult<Response> {
    state
        .limits
        .check(Bucket::Upload, &cu.user.id.to_string())?;
    if cu.user.email_verified_at.is_none() {
        return Err(AppError::forbidden(
            "Confirm your email address before saving projects to the cloud.",
        ));
    }
    let h = req.headers().clone();
    if header_str(&h, "content-type") != Some("application/x-rasterveil") {
        return Err(AppError::new(
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
            "unsupported_media_type",
            "Expected a RasterVeil project (application/x-rasterveil).",
        ));
    }
    let base: i32 = header_str(&h, "x-base-version")
        .and_then(|v| v.parse().ok())
        .filter(|v| *v >= 0)
        .ok_or_else(|| {
            AppError::bad_request("missing_base_version", "X-Base-Version is required.")
        })?;
    let expected = header_str(&h, "x-content-sha256")
        .and_then(parse_sha256)
        .ok_or_else(|| {
            AppError::bad_request(
                "missing_checksum",
                "X-Content-SHA256 must be a hex SHA-256.",
            )
        })?;
    let dims = match (
        header_str(&h, "x-image-width").and_then(|v| v.parse::<i64>().ok()),
        header_str(&h, "x-image-height").and_then(|v| v.parse::<i64>().ok()),
    ) {
        (Some(w), Some(hh)) => Some(validate_dims(w, hh)?),
        _ => None,
    };
    if let Some(len) = header_str(&h, "content-length").and_then(|v| v.parse::<u64>().ok())
        && len > state.config.max_upload_bytes
    {
        return Err(AppError::new(
            StatusCode::PAYLOAD_TOO_LARGE,
            "payload_too_large",
            format!(
                "Uploads are limited to {} MiB.",
                state.config.max_upload_bytes / (1024 * 1024)
            ),
        ));
    }

    // Cheap early rejection before receiving the body.
    let project = owned(&state, cu.user.id, id).await?;
    if project.current_version != base {
        return Err(conflict(project.current_version));
    }

    let _permit = state
        .upload_permits
        .clone()
        .acquire_owned()
        .await
        .map_err(AppError::internal)?;
    let staged = state
        .storage
        .stage(
            req.into_body().into_data_stream(),
            state.config.max_upload_bytes,
        )
        .await?;
    let result = finish_upload(&state, &cu, id, base, expected, dims, &staged).await;
    if result.is_err() {
        state.storage.discard(&staged).await;
    }
    let v = result?;
    audit::record(
        &state.db,
        Some(cu.user.id),
        "project_version_uploaded",
        Some(ip),
        json!({ "project": id, "version": v.version, "bytes": v.size_bytes }),
    )
    .await;
    crate::maintenance::process_deletions(&state).await;
    Ok((StatusCode::CREATED, axum::Json(v)).into_response())
}

fn conflict(current: i32) -> AppError {
    AppError::conflict(
        "version_conflict",
        "The cloud copy has a newer version than the one you edited.",
    )
    .with_details(json!({ "current_version": current }))
}

async fn finish_upload(
    state: &AppState,
    cu: &CurrentUser,
    id: Uuid,
    base: i32,
    expected: [u8; 32],
    dims: Option<(i32, i32)>,
    staged: &StagedObject,
) -> AppResult<VersionDto> {
    if staged.size == 0 {
        return Err(AppError::bad_request(
            "empty_upload",
            "The upload was empty.",
        ));
    }
    if staged.sha256 != expected {
        return Err(AppError::bad_request(
            "checksum_mismatch",
            "The upload was corrupted in transit (checksum mismatch). Please retry.",
        ));
    }
    let bytes = tokio::fs::read(&staged.path).await?;
    let thumb = tokio::task::spawn_blocking(move || inspect_project(&bytes))
        .await
        .map_err(AppError::internal)?
        .map_err(|e| {
            AppError::bad_request(
                "invalid_project",
                format!("Not a valid RasterVeil project: {e}"),
            )
        })?;
    let thumb_len = thumb.as_ref().map_or(0, |t| t.len() as i64);
    let size = i64::try_from(staged.size).map_err(AppError::internal)?;

    let mut tx = state.db.begin().await?;
    let current: Option<(i32, Option<String>)> = sqlx::query_as("SELECT current_version, thumbnail_key FROM projects WHERE id = $1 AND owner_id = $2 FOR UPDATE").bind(id).bind(cu.user.id).fetch_optional(&mut *tx).await?;
    let Some((current, old_thumb)) = current else {
        return Err(AppError::not_found());
    };
    if current != base {
        return Err(conflict(current));
    }
    let version = current + 1;
    let keep = state.config.max_versions_per_project.max(1);
    // Versions that will be pruned after this upload.
    let pruned: Vec<(String, i64)> = sqlx::query_as("SELECT storage_key, size_bytes FROM project_versions WHERE project_id = $1 ORDER BY version DESC OFFSET $2").bind(id).bind(keep - 1).fetch_all(&mut *tx).await?;
    let pruned_bytes: i64 = pruned.iter().map(|p| p.1).sum();
    let used: i64 = sqlx::query_scalar(
        "SELECT COALESCE(SUM(size_bytes), 0)::bigint FROM projects WHERE owner_id = $1",
    )
    .bind(cu.user.id)
    .fetch_one(&mut *tx)
    .await?;
    let old_thumb_bytes: i64 =
        sqlx::query_scalar("SELECT thumbnail_bytes FROM projects WHERE id = $1")
            .bind(id)
            .fetch_one(&mut *tx)
            .await?;
    let projected = used - pruned_bytes - old_thumb_bytes + size + thumb_len;
    if projected > state.config.user_quota_bytes {
        return Err(AppError::conflict(
            "quota_exceeded",
            "This upload would exceed your cloud storage quota. Delete old projects to free space.",
        )
        .with_details(
            json!({ "used_bytes": used, "quota_bytes": state.config.user_quota_bytes }),
        ));
    }

    let version_id = Uuid::now_v7();
    let key = storage::version_key(id, version_id);
    sqlx::query("INSERT INTO project_versions (id, project_id, version, storage_key, sha256, size_bytes) VALUES ($1, $2, $3, $4, $5, $6)").bind(version_id).bind(id).bind(version).bind(&key).bind(staged.sha256.to_vec()).bind(size).execute(&mut *tx).await?;
    for (k, _) in &pruned {
        sqlx::query("DELETE FROM project_versions WHERE storage_key = $1")
            .bind(k)
            .execute(&mut *tx)
            .await?;
        sqlx::query(
            "INSERT INTO storage_deletions (storage_key) VALUES ($1) ON CONFLICT DO NOTHING",
        )
        .bind(k)
        .execute(&mut *tx)
        .await?;
    }
    let new_thumb = match &thumb {
        Some(t) => {
            let k = storage::thumbnail_key(id, Uuid::new_v4());
            state.storage.put_bytes(&k, t).await?;
            if let Some(old) = &old_thumb {
                sqlx::query("INSERT INTO storage_deletions (storage_key) VALUES ($1) ON CONFLICT DO NOTHING").bind(old).execute(&mut *tx).await?;
            }
            Some(k)
        }
        None => old_thumb.clone(),
    };
    let thumb_bytes = if thumb.is_some() {
        thumb_len
    } else {
        old_thumb_bytes
    };
    sqlx::query(
        "UPDATE projects SET current_version = $2, thumbnail_key = $3, thumbnail_bytes = $4,
             size_bytes = (SELECT COALESCE(SUM(size_bytes), 0) FROM project_versions WHERE project_id = $1) + $4,
             width = COALESCE($5, width), height = COALESCE($6, height), updated_at = now()
         WHERE id = $1",
    )
    .bind(id)
    .bind(version)
    .bind(&new_thumb)
    .bind(thumb_bytes)
    .bind(dims.map(|d| d.0))
    .bind(dims.map(|d| d.1))
    .execute(&mut *tx)
    .await?;

    // Make the object durable before the version becomes visible.
    state.storage.commit(staged, &key).await?;
    if let Err(e) = tx.commit().await {
        let _ = state.storage.delete(&key).await;
        if let Some(t) = &new_thumb
            && Some(t) != old_thumb.as_ref()
        {
            let _ = state.storage.delete(t).await;
        }
        return Err(e.into());
    }
    Ok(VersionDto {
        version,
        size_bytes: size,
        sha256: hex(&staged.sha256),
        created_at: rfc3339(time::OffsetDateTime::now_utc()),
    })
}

#[utoipa::path(get, path = "/api/v1/projects/{id}/versions/{version}/content", tag = "projects", params(("id" = Uuid, Path), ("version" = i32, Path)),
    responses((status = 200, content_type = "application/x-rasterveil", description = "Project file"), (status = 404, body = ErrorBody)))]
pub async fn download(
    State(state): State<AppState>,
    cu: CurrentUser,
    Path((id, version)): Path<(Uuid, i32)>,
) -> AppResult<Response> {
    owned(&state, cu.user.id, id).await?;
    let row: Option<(String, Vec<u8>)> = sqlx::query_as(
        "SELECT storage_key, sha256 FROM project_versions WHERE project_id = $1 AND version = $2",
    )
    .bind(id)
    .bind(version)
    .fetch_optional(&state.db)
    .await?;
    let (key, sha) = row.ok_or_else(AppError::not_found)?;
    let (file, len) = state.storage.open_read(&key).await?;
    let body = Body::from_stream(tokio_util_stream(file));
    let mut res = Response::new(body);
    let hd = res.headers_mut();
    hd.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/x-rasterveil"),
    );
    hd.insert(header::CONTENT_LENGTH, HeaderValue::from(len));
    hd.insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("private, no-store"),
    );
    hd.insert(
        header::CONTENT_DISPOSITION,
        HeaderValue::from_static("attachment"),
    );
    if let Ok(v) = HeaderValue::from_str(&hex(&sha)) {
        hd.insert("x-content-sha256", v);
    }
    Ok(res)
}

#[utoipa::path(get, path = "/api/v1/projects/{id}/thumbnail", tag = "projects", params(("id" = Uuid, Path)),
    responses((status = 200, content_type = "image/png", description = "PNG thumbnail"), (status = 404, body = ErrorBody)))]
pub async fn thumbnail(
    State(state): State<AppState>,
    cu: CurrentUser,
    Path(id): Path<Uuid>,
) -> AppResult<Response> {
    let p = owned(&state, cu.user.id, id).await?;
    let key = p.thumbnail_key.ok_or_else(AppError::not_found)?;
    let (file, len) = state.storage.open_read(&key).await?;
    let mut res = Response::new(Body::from_stream(tokio_util_stream(file)));
    let hd = res.headers_mut();
    hd.insert(header::CONTENT_TYPE, HeaderValue::from_static("image/png"));
    hd.insert(header::CONTENT_LENGTH, HeaderValue::from(len));
    hd.insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("private, max-age=300"),
    );
    Ok(res)
}

/// Streams a file in 64 KiB chunks.
fn tokio_util_stream(
    file: tokio::fs::File,
) -> impl futures_util::Stream<Item = std::io::Result<axum::body::Bytes>> {
    use tokio::io::AsyncReadExt;
    futures_util::stream::unfold(file, |mut f| async move {
        let mut buf = vec![0u8; 64 * 1024];
        match f.read(&mut buf).await {
            Ok(0) => None,
            Ok(n) => {
                buf.truncate(n);
                Some((Ok(axum::body::Bytes::from(buf)), f))
            }
            Err(e) => Some((Err(e), f)),
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sha256_header_parsing() {
        let h = "00".repeat(31) + "ff";
        assert_eq!(parse_sha256(&h).map(|b| b[31]), Some(255));
        assert!(parse_sha256("abc").is_none());
        assert!(parse_sha256(&"zz".repeat(32)).is_none());
    }

    #[test]
    fn rejects_non_projects() {
        assert!(inspect_project(b"not a project").is_err());
        assert!(inspect_project(&[0u8; 128]).is_err());
    }

    #[test]
    fn title_and_dimension_rules() {
        assert!(validate_title("  My image ").is_ok());
        assert!(validate_title("").is_err());
        assert!(validate_title(&"x".repeat(201)).is_err());
        assert!(validate_dims(1, 100_000).is_ok());
        assert!(validate_dims(0, 10).is_err());
    }
}
