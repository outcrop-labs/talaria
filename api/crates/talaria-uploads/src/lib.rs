// Uploads — file blobs and their canonical metadata. The metadata a message
// stamps when it references files (resolve_attachments), the BYTES a
// transcript rebuild re-reads from a textual attachment (get_upload +
// attachment_text_blocks), and the write/serve plane the routes exercise
// (save_upload, the streamed capped form read, and serve_upload's
// inline/download decision). Metadata sits in `uploads`, bytes wherever the
// storage config says (local disk default, or any S3-compatible bucket);
// each row's `path` records where ITS bytes live, so changing the mode never
// strands existing files. The admin storage console's stats and detached
// migrate/sync jobs live here too.

use axum::extract::multipart::Multipart;
use axum::http::header;
use axum::http::{HeaderMap, StatusCode};
use axum::response::Response;
use sqlx::PgPool;
use std::sync::LazyLock;
use uuid::Uuid;

use talaria_boards::{agent_board_policy_sql, board_visibility_sql};
use talaria_office::{extract_text, office_kind};
use talaria_secretbox::SecretBox;
use talaria_storage::{self as storage, read_blob};

use futures_util::future::BoxFuture;
use std::sync::{Arc, OnceLock};

pub static KB_DOC_ALLOWS_READ: OnceLock<
    Arc<
        dyn Fn(sqlx::PgPool, String, String, Option<String>) -> BoxFuture<'static, bool>
            + Send
            + Sync,
    >,
> = OnceLock::new();

pub const MAX_BYTES: usize = 25 * 1024 * 1024;

/// An upload's canonical metadata. `refType` is set only on
/// knowledge/artifact reference chips (refs.rs); upload rows never carry it.
#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Attachment {
    pub id: String,
    pub filename: String,
    pub mime: String,
    pub size: i64,
}

/// The `image/` prefix — the mime that may be referenced as an image block.
pub fn is_image(mime: &str) -> bool {
    mime.starts_with("image/")
}

/// Env override, else `.uploads` under the process cwd.
pub fn uploads_dir() -> std::path::PathBuf {
    std::env::var("TALARIA_UPLOADS_DIR")
        .ok()
        .filter(|v| !v.is_empty())
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| std::env::current_dir().unwrap_or_default().join(".uploads"))
}

/// Validate that a set of attachment ids exist (before stamping them on a
/// message) and return their canonical metadata, preserving caller order —
/// including duplicates, which the caller's list asked for twice. Unknown ids
/// are dropped silently: a missing row is not worth failing a whole patch
/// over.
pub async fn resolve_attachments(
    pg: &PgPool,
    ids: &[String],
) -> Result<Vec<Attachment>, sqlx::Error> {
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    let rows: Vec<(String, String, String, i64)> = sqlx::query_as(
        // size is int4 in the schema and Attachment.size is i64 — the cast is
        // not decoration. Without it the decode of every row errors, the
        // caller's fail-open turns that into "no attachments", and every
        // attachment on every message platform-wide silently vanishes —
        // exactly the stamp leg the attachments fix missed.
        "select id::text, filename, mime, size::bigint from uploads \
         where id = any($1::uuid[])",
    )
    .bind(ids.to_vec())
    .fetch_all(pg)
    .await?;
    let by_id: std::collections::HashMap<String, Attachment> = rows
        .into_iter()
        .map(|(id, filename, mime, size)| {
            (
                id.clone(),
                Attachment {
                    id,
                    filename,
                    mime,
                    size,
                },
            )
        })
        .collect();
    Ok(ids.iter().filter_map(|id| by_id.get(id).cloned()).collect())
}

// ── The byte read ──────────────────────────────────────────────────────────

/// One upload's bytes, wherever the row's `path` says they live: the row's
/// metadata plus read_blob — disk, the configured bucket, or the replica
/// behind it. A blob that cannot be found is None; the callers that
/// shape transcripts treat a missing file as context that quietly isn't
/// there, never as a failed read. `(bytes, mime, filename)`.
pub async fn get_upload(
    pg: &PgPool,
    sb: &SecretBox,
    id: &str,
) -> Result<Option<(Vec<u8>, String, String)>, sqlx::Error> {
    let row: Option<(String, String, String)> =
        sqlx::query_as("select filename, mime, path from uploads where id = $1::uuid")
            .bind(id)
            .fetch_optional(pg)
            .await?;
    let Some((filename, mime, path)) = row else {
        return Ok(None);
    };
    // The blob read is not a database concern: a lost blob (file deleted,
    // bucket rehomed) is a missing upload, not a failed query.
    Ok(read_blob(pg, sb, &path)
        .await
        .map(|bytes| (bytes, mime, filename)))
}

/// The mimes whose bytes become prompt context.
static TEXT_MIME: LazyLock<regex::Regex> = LazyLock::new(|| {
    regex::Regex::new(
        r"^text/|^application/(json|xml|javascript|x-yaml|yaml|csv|toml|sql|markdown)|(\+json|\+xml)$",
    )
    .unwrap()
});

/// How much of a file's text rides in one block: a transcript is context, not
/// an archive. A longer file arrives as its opening plus a marker that says
/// how much is missing and where the rest is read (read_text_page).
const FILE_CLIP: usize = 6_000;

/// How much of a file's text one page of the full read carries — the agent
/// toolkit's `fetch_attachment` pages through a long file at this size. Most
/// attachments fit in one call; a 25 MB log never lands in one tool result.
pub const TEXT_PAGE: usize = 50_000;

/// An attachment chip's declared mime and filename. Both are the UPLOADER's
/// word, which is exactly why office_kind wants the pair: a .docx posted from a
/// browser routinely arrives as application/octet-stream, and then the
/// extension is the only evidence of what the file is.
fn declared(a: &serde_json::Value) -> (&str, &str) {
    (
        a.get("mime").and_then(|m| m.as_str()).unwrap_or(""),
        a.get("filename").and_then(|f| f.as_str()).unwrap_or(""),
    )
}

/// Which members of an attachments array contribute text to a prompt: a file
/// upload (never a ref chip) whose mime says text — or whose mime/filename
/// pair says Office. A .docx, .xlsx or .pptx carries its text inside a zip, so
/// no mime pattern can admit it; without this arm a user's attached report
/// reaches the model as nothing at all.
fn file_candidates(attachments: &serde_json::Value) -> Vec<&serde_json::Value> {
    let Some(arr) = attachments.as_array() else {
        return Vec::new();
    };
    arr.iter()
        .filter(|a| {
            let Some(o) = a.as_object() else {
                return false;
            };
            if o.contains_key("refType") {
                return false;
            }
            let (mime, filename) = declared(a);
            TEXT_MIME.is_match(mime) || office_kind(mime, filename).is_some()
        })
        .collect()
}

/// One image upload as a `data:<mime>;base64` URL — the block a vision model
/// sees. A missing row or a lost blob is None, never an error.
pub async fn attachment_as_data_url(pg: &PgPool, sb: &SecretBox, id: &str) -> Option<String> {
    let (bytes, mime, _filename) = get_upload(pg, sb, id).await.ok()??;
    use base64::Engine as _;
    let mut url = format!("data:{mime};base64,");
    base64::engine::general_purpose::STANDARD.encode_string(bytes, &mut url);
    Some(url)
}

/// Why an upload's bytes did not become text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Undecodable {
    /// Neither a text mime nor an Office file: an image, a PDF, any other
    /// binary. Its bytes are served as they are, never as text.
    NotText,
    /// An Office file whose words could not be extracted; the extension
    /// names the format it failed to read as.
    Office(&'static str),
}

/// An upload's bytes as text — the one decode the prompt block and the full
/// read share, so the words a clipped preview shows are the words the full
/// read pages through. The ROW's mime and filename decide, not a chip's: the
/// row is what the upload was recorded as, and a chip is a copy that a later
/// edit can have left behind.
async fn decode_text(
    id: &str,
    bytes: Vec<u8>,
    mime: &str,
    filename: &str,
) -> Result<String, Undecodable> {
    match office_kind(mime, filename) {
        // Off the executor: inflating and walking up to 20 MiB of XML is CPU
        // work, and a prompt being assembled must not stall every other turn
        // on this thread while it happens.
        Some(kind) => tokio::task::spawn_blocking(move || extract_text(&bytes, kind))
            .await
            .unwrap_or_else(|e| Err(talaria_office::OfficeError::Malformed(e.to_string())))
            .map_err(|e| {
                let ext = kind.extension();
                tracing::warn!("[uploads] {ext} extract failed for {id}: {e}");
                Undecodable::Office(ext)
            }),
        // Bytes become text lossily — invalid sequences turn into U+FFFD
        // rather than failing the read.
        None if TEXT_MIME.is_match(mime) => Ok(String::from_utf8_lossy(&bytes).into_owned()),
        None => Err(Undecodable::NotText),
    }
}

/// The window of `text` that starts at the first char boundary at or after
/// `offset` and spans at most `len` UTF-16 units — the unit the agent's JS
/// counts as characters. A surrogate pair is never split: a char belongs to
/// the window only when all of it fits — except a window's first char, which
/// always rides, so paging cannot stall on a pair wider than the window.
/// Answers the slice, where it actually starts, and where the next window
/// starts (None when this one reaches the end of the text).
fn text_window(text: &str, offset: usize, len: usize) -> (&str, usize, Option<usize>) {
    let mut units = 0;
    let mut start: Option<(usize, usize)> = None;
    for (i, c) in text.char_indices() {
        if start.is_none() && units >= offset {
            start = Some((i, units));
        }
        let width = c.len_utf16();
        if let Some((byte, from)) = start
            && units > from
            && units + width > from + len
        {
            return (&text[byte..i], from, Some(units));
        }
        units += width;
    }
    match start {
        Some((byte, from)) => (&text[byte..], from, None),
        None => ("", units, None),
    }
}

/// One file's prompt block. A file longer than FILE_CLIP is cut, and the cut
/// says so in numbers and names the upload: a bare "[clipped]" left a model
/// holding half a report with no way to know how much was gone, or to ask for
/// the rest.
fn file_block(id: &str, filename: &str, text: &str) -> String {
    let (head, _, next) = text_window(text, 0, FILE_CLIP);
    let body = match next {
        Some(shown) => format!(
            "{head}\n[clipped: this is the first {shown} of {} characters. Read the whole file with fetch_attachment, uploadId \"{id}\".]",
            talaria_body::utf16_len(text)
        ),
        None => head.to_string(),
    };
    format!("\n\n--- Attached file: \"{filename}\" ---\n{body}")
}

/// The prompt block a message's readable file uploads contribute: up to
/// `max_files` attachments — text mimes and Office documents alike — each
/// re-read from storage and clipped. Ref chips are NOT file uploads (they
/// carry their content inline — ref_blocks); a non-array or a row whose blob
/// is gone contributes nothing.
pub async fn attachment_text_blocks(
    pg: &PgPool,
    sb: &SecretBox,
    attachments: &serde_json::Value,
    max_files: usize,
) -> String {
    let files = file_candidates(attachments);
    let mut blocks: Vec<String> = Vec::new();
    for f in files.iter().take(max_files) {
        let id = f.get("id").and_then(|i| i.as_str()).unwrap_or("");
        let Ok(Some((bytes, mime, filename))) = get_upload(pg, sb, id).await else {
            continue;
        };
        match decode_text(id, bytes, &mime, &filename).await {
            Ok(text) => blocks.push(file_block(id, &filename, &text)),
            // A document we could not open still contributes a line. Silence
            // would tell the model the attachment was never there, and it
            // would answer about a message that is missing its subject; this
            // way it can say what went wrong and ask for another copy.
            Err(Undecodable::Office(ext)) => blocks.push(format!(
                "\n\n--- Attached file: \"{filename}\" ---\n[this file could not be read as {ext}]"
            )),
            // The chip said text and the row says otherwise — the row wins.
            Err(Undecodable::NotText) => {}
        }
    }
    blocks.join("")
}

/// One page of an upload's text, as the full read serves it. Every count is
/// in UTF-16 units, the characters the agent's JS counts.
#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TextPage {
    pub id: String,
    pub filename: String,
    pub mime: String,
    /// The stored file's size in bytes.
    pub size: usize,
    /// The whole text's length.
    pub total_chars: usize,
    /// Where this page starts.
    pub offset: usize,
    pub content: String,
    /// Where the next page starts; null when this page reaches the end.
    pub next_offset: Option<usize>,
}

/// What a full read of one upload found.
#[derive(Debug)]
pub enum TextRead {
    /// No such row, or its blob is gone.
    Missing,
    Undecodable(Undecodable),
    Page(TextPage),
}

/// The full read behind a clipped preview: the page of an upload's text that
/// starts at `offset`, TEXT_PAGE long, through the same decode the prompt
/// block used. An offset past the end answers an empty last page.
pub async fn read_text_page(
    pg: &PgPool,
    sb: &SecretBox,
    id: &str,
    offset: usize,
) -> Result<TextRead, sqlx::Error> {
    let Some((bytes, mime, filename)) = get_upload(pg, sb, id).await? else {
        return Ok(TextRead::Missing);
    };
    let size = bytes.len();
    let text = match decode_text(id, bytes, &mime, &filename).await {
        Ok(text) => text,
        Err(why) => return Ok(TextRead::Undecodable(why)),
    };
    let (content, from, next_offset) = text_window(&text, offset, TEXT_PAGE);
    Ok(TextRead::Page(TextPage {
        id: id.to_string(),
        filename,
        mime,
        size,
        total_chars: talaria_body::utf16_len(&text),
        offset: from,
        content: content.to_string(),
        next_offset,
    }))
}

// ── Serving: the inline/download decision ──────────────────────────────────

/// The ONLY types the app will ever render INLINE. `image/svg+xml` and every
/// `text/*` are deliberately absent: both execute as HTML in a browser, an
/// upload's MIME is whatever the uploader's client declared, and an inline
/// response is SAME-ORIGIN — script in it runs with the viewer's session.
/// Raster images are inert data; PDF renders inside the browser's own viewer
/// sandbox.
const INLINE_MIME: [&str; 6] = [
    "image/jpeg",
    "image/png",
    "image/gif",
    "image/webp",
    "image/avif",
    "application/pdf",
];

/// The upload's bytes as served — the single place the inline/download
/// decision is made, so no route can widen it on its own.
/// Downloads additionally carry a sandbox CSP: even a type mislisted above
/// stays inert when navigated to directly, on top of the attachment
/// disposition.
pub fn serve_upload(bytes: Vec<u8>, mime: &str, filename: &str, cache: &str) -> Response {
    let inline = INLINE_MIME.contains(&mime);
    // CR/LF would smuggle extra header lines; a quote would break out of the
    // quoted-string. The filename is display metadata, never a path.
    let name: String = filename
        .chars()
        .filter(|c| !matches!(c, '\r' | '\n' | '"' | '\\'))
        .collect();
    let mut res = Response::new(axum::body::Body::from(bytes));
    let headers = res.headers_mut();
    headers.insert(
        header::CONTENT_TYPE,
        header::HeaderValue::from_str(mime).expect("mime is header-safe"),
    );
    headers.insert(
        header::CONTENT_DISPOSITION,
        header::HeaderValue::from_str(&format!(
            "{}; filename=\"{name}\"",
            if inline { "inline" } else { "attachment" }
        ))
        .expect("disposition is header-safe"),
    );
    headers.insert(
        header::CACHE_CONTROL,
        header::HeaderValue::from_str(cache).expect("cache is header-safe"),
    );
    headers.insert(
        header::HeaderName::from_static("x-content-type-options"),
        header::HeaderValue::from_static("nosniff"),
    );
    if !inline {
        headers.insert(
            header::CONTENT_SECURITY_POLICY,
            header::HeaderValue::from_static("default-src 'none'; sandbox"),
        );
    }
    res
}

// ── Reading the body without trusting its size (#266) ─────────────────────

/// Multipart envelope beyond the file bytes: boundaries, field names, a
/// margin for incidental fields. The stream cap is file + envelope — anything
/// bigger is refused before the form has a reason to finish parsing.
const FORM_ENVELOPE_BYTES: usize = 64 * 1024;

/// The ROUTE-level body cap, one envelope beyond the form read's own ceiling.
/// axum ships a hidden default 2 MB `DefaultBodyLimit` that caps the Multipart
/// extractor mid-stream — a bigger upload dies as `Malformed`, answering the
/// misleading 400 `no file` before read_upload_form's accounting ever runs.
/// Raising the route's limit to this value keeps the handler's running total
/// (and its clean 413) the check that actually trips for every body under the
/// real ceiling. Bodies past this one meet the extractor's abort and the
/// route's 400 instead — a cliff only an UNSIZED (chunked) sender can reach,
/// because every request that carries a content-length is answered by the
/// pre-check in read_upload_form before any byte is buffered, and browsers
/// size their FormData posts.
pub const ROUTE_BODY_LIMIT: usize = MAX_BYTES + 2 * FORM_ENVELOPE_BYTES;

/// The form read's outcome. The first `file`-named part decides — if it
/// carries no filename it is a plain string field, never skipped over for a
/// later one. Both failure reasons map to the same 400 (`no file`) at the
/// route, so Malformed and NoFile stay distinct only for the log line.
pub enum FormRead {
    File(String, String, Vec<u8>),
    TooLarge,
    Malformed,
    NoFile,
}

/// Content-length is checked first — the free win, refusing a sized attack at
/// connect time — but a streamed multipart body (what every browser FormData
/// POST is) carries no usable content-length, so the read itself is capped:
/// the running total crosses the cap and the answer is TooLarge having read
/// `cap` bytes instead of whatever the client felt like sending.
pub async fn read_upload_form(headers: &HeaderMap, mut multipart: Multipart) -> FormRead {
    let cap = MAX_BYTES + FORM_ENVELOPE_BYTES;
    if let Some(len) = headers
        .get(header::CONTENT_LENGTH)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.parse::<usize>().ok())
        && len > cap
    {
        return FormRead::TooLarge;
    }
    let mut total: usize = 0;
    let mut file: Option<(String, String, Vec<u8>)> = None;
    let mut saw_file_key = false;
    let mut no_file = false;
    while let Ok(Some(mut field)) = multipart.next_field().await {
        let name = field.name().unwrap_or("").to_string();
        let is_file_part = field.file_name().is_some();
        let mut data = Vec::new();
        let mut malformed = false;
        loop {
            match field.chunk().await {
                Ok(Some(chunk)) => {
                    total += chunk.len();
                    if total > cap {
                        return FormRead::TooLarge;
                    }
                    data.extend_from_slice(&chunk);
                }
                Ok(None) => break,
                Err(_) => {
                    malformed = true;
                    break;
                }
            }
        }
        if name != "file" || saw_file_key {
            continue;
        }
        saw_file_key = true;
        if malformed {
            return FormRead::Malformed;
        }
        if !is_file_part {
            no_file = true;
            continue;
        }
        let mime = field.content_type().map(str::to_string).unwrap_or_default();
        let filename = field.file_name().unwrap_or("").to_string();
        file = Some((filename, mime, data));
    }
    if let Some((filename, mime, bytes)) = file {
        return FormRead::File(filename, mime, bytes);
    }
    if no_file {
        return FormRead::NoFile;
    }
    FormRead::NoFile
}

// ── Write ────────────────────────────────────────────────────────────────────

/// Keep only `.` and alphanumerics, ≤12 chars — the safe tail of the
/// original name. A leading dot is the dotfile convention, not an extension.
fn safe_ext(filename: &str) -> String {
    let Some(dot) = filename.rfind('.') else {
        return String::new();
    };
    if dot == 0 {
        return String::new();
    }
    filename[dot..]
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '.')
        .take(12)
        .collect()
}

/// Id first (the key and the disk name derive from it), bytes to the active
/// target or disk, a detached replica mirror that must never fail the
/// upload, then the row. Returns the FULL input filename/mime (the row
/// stores the sliced forms; the wire answers what the caller sent).
pub async fn save_upload(
    pg: &PgPool,
    sb: &SecretBox,
    filename: &str,
    mime: &str,
    bytes: &[u8],
    user_id: Option<&str>,
) -> Result<Attachment, String> {
    if bytes.len() > MAX_BYTES {
        return Err("file too large (max 25 MB)".into());
    }
    let id = Uuid::new_v4().to_string();
    let ext = safe_ext(filename);
    let cfg = storage::get_storage_config(pg, sb).await;
    let active = storage::active_target(&cfg).await?;
    let path = match active {
        Some((target, internal)) => {
            let key = format!("{}uploads/{id}{ext}", target.prefix);
            storage::s3_put(&target, &key, bytes, mime).await?;
            format!(
                "{}://{}/{key}",
                if internal { "s3+internal" } else { "s3" },
                target.bucket
            )
        }
        None => {
            let dir = uploads_dir();
            tokio::fs::create_dir_all(&dir)
                .await
                .map_err(|e| e.to_string())?;
            let path = dir.join(format!("{id}{ext}"));
            tokio::fs::write(&path, bytes)
                .await
                .map_err(|e| e.to_string())?;
            path.to_string_lossy().into_owned()
        }
    };
    // Mirror to the replica off the request path — a replica outage must
    // never fail an upload. The full sync catches anything missed here.
    if let Some(replica) = storage::replica_target(&cfg) {
        let key = format!("{}uploads/{id}{ext}", replica.prefix);
        let bytes = bytes.to_vec();
        let mime = mime.to_string();
        tokio::spawn(async move {
            if let Err(e) = storage::s3_put(&replica, &key, &bytes, &mime).await {
                tracing::error!("[storage] replica write failed: {e}");
            }
        });
    }
    // The row is part of the upload, not a postscript to it: an id handed
    // back with no row behind it 404s on every later fetch, forever. A
    // failed insert is a failed upload — the blob may already sit in
    // storage, but an orphaned object beats a ghost id on the wire.
    if let Err(e) = sqlx::query(
        "insert into uploads (id, filename, mime, size, path, uploaded_by) \
         values ($1::uuid, $2, $3, $4, $5, $6::uuid)",
    )
    .bind(&id)
    .bind(talaria_body::truncate_utf16(filename, 300))
    .bind(talaria_body::truncate_utf16(mime, 120))
    .bind(bytes.len() as i64)
    .bind(&path)
    .bind(user_id)
    .execute(pg)
    .await
    {
        tracing::error!("[uploads] row insert failed for {id}: {e}");
        return Err("upload could not be recorded".into());
    }
    Ok(Attachment {
        id,
        filename: filename.to_string(),
        mime: mime.to_string(),
        size: bytes.len() as i64,
    })
}

// ── Access ──────────────────────────────────────────────────────────────────

/// Who is asking to fetch an upload's bytes.
pub enum UploadViewer<'a> {
    Agent {
        model: &'a str,
    },
    Human {
        user_id: &'a str,
        who: Option<&'a str>,
        is_admin: bool,
    },
}

/// Owner and admins always; anyone else only when the upload is REACHABLE
/// through a container they can read (a conversation they're in,
/// a channel they're a member of, a ticket on a board they belong to, or an
/// artifact they can read). Agents mirror that through their own access model.
/// Fail closed.
pub async fn can_access_upload(pg: &PgPool, upload_id: &str, viewer: UploadViewer<'_>) -> bool {
    // The containment probe — the exact JSON an attachments column holds.
    let r#ref = format!(r#"[{{"id":"{upload_id}"}}]"#);

    if let UploadViewer::Agent { model } = viewer {
        // Ticket on a board that allows the agent.
        // AssertSqlSafe: the interpolated fragment is boards.rs's
        // agent_board_policy_sql.
        let task_sql = format!(
            "select 1 as ok from tasks t join boards b on b.id = t.board_id \
             where t.attachments @> $1::jsonb and {} limit 1",
            agent_board_policy_sql("$2")
        );
        let task: Option<(i32,)> = sqlx::query_as(sqlx::AssertSqlSafe(task_sql.as_str()))
            .bind(&r#ref)
            .bind(model)
            .fetch_optional(pg)
            .await
            .ok()
            .flatten();
        if task.is_some() {
            return true;
        }
        // Message in a channel the agent belongs to.
        let ch: Option<(i32,)> = sqlx::query_as(
            "select 1 as ok from channel_messages cm \
             where cm.attachments @> $1::jsonb \
             and exists(select 1 from channel_agents ca where ca.channel_id = cm.channel_id and ca.agent_model = $2) \
             limit 1",
        )
        .bind(&r#ref)
        .bind(model)
        .fetch_optional(pg)
        .await
        .ok()
        .flatten();
        if ch.is_some() {
            return true;
        }
        // A conversation's own agent reads what was attached in it — its
        // prompt already carried those files, and a clipped one names its
        // upload so the agent can fetch the rest. A personal assistant also
        // reads through any of its owner's conversations.
        let conv: Option<(i32,)> = sqlx::query_as(
            "select 1 as ok from messages m \
             join conversations c on c.id = m.conversation_id \
             where m.attachments @> $1::jsonb \
             and (c.agent_model = $2 \
                  or exists(select 1 from agent_defs d \
                            where d.owner_user_id = c.user_id and d.model = $2)) \
             limit 1",
        )
        .bind(&r#ref)
        .bind(model)
        .fetch_optional(pg)
        .await
        .ok()
        .flatten();
        return conv.is_some();
    }

    let UploadViewer::Human {
        user_id,
        who,
        is_admin,
    } = viewer
    else {
        return false;
    };
    if is_admin {
        return true;
    }
    let own: Option<(i32,)> = sqlx::query_as(
        "select 1 as ok from uploads where id = $1::uuid and uploaded_by = $2::uuid limit 1",
    )
    .bind(upload_id)
    .bind(user_id)
    .fetch_optional(pg)
    .await
    .ok()
    .flatten();
    if own.is_some() {
        return true;
    }
    // An image embedded in a KB doc: readable by whoever can read the doc.
    let docs: Vec<(String,)> =
        sqlx::query_as("select id::text from kb_docs where body like $1 limit 5")
            .bind(format!("%{upload_id}%"))
            .fetch_all(pg)
            .await
            .unwrap_or_default();
    for (doc_id,) in docs {
        if let Some(f) = KB_DOC_ALLOWS_READ.get()
            && f(
                pg.clone(),
                doc_id,
                user_id.to_string(),
                who.map(str::to_string),
            )
            .await
        {
            return true;
        }
    }

    // AssertSqlSafe: the interpolated fragment is boards.rs's
    // board_visibility_sql.
    //
    // The conversation leg admits the same readers `accessible_conversation`
    // does for a shared thread: the owner, and a plan's or work session's
    // members — by name or through a team. A screenshot an agent stamps on a
    // work-session turn is a thing every collaborator in that session can see
    // in the thread, so it is a thing they can open.
    let reach_sql = format!(
        "select 1 as ok where \
         exists(\
           select 1 from messages m join conversations c on c.id = m.conversation_id \
           where m.attachments @> $1::jsonb \
             and (c.user_id = $2::uuid \
               or (c.kind in ('plan', 'work') and (\
                 exists(select 1 from conversation_members cm where cm.conversation_id = c.id and cm.user_id = $2::uuid) \
                 or exists(select 1 from conversation_teams ct join team_members tm on tm.team_id = ct.team_id \
                           where ct.conversation_id = c.id and tm.user_id = $2::uuid))))\
         ) \
         or exists(\
           select 1 from channel_messages cm \
           where cm.attachments @> $1::jsonb \
             and exists(select 1 from channel_members x where x.channel_id = cm.channel_id and x.user_id = $2::uuid)\
         ) \
         or exists(\
           select 1 from tasks t join boards b on b.id = t.board_id \
           where t.attachments @> $1::jsonb and {}\
         ) limit 1",
        board_visibility_sql("$2", "$2", false)
    );
    let reach: Option<(i32,)> = sqlx::query_as(sqlx::AssertSqlSafe(reach_sql.as_str()))
        .bind(&r#ref)
        .bind(user_id)
        .fetch_optional(pg)
        .await
        .ok()
        .flatten();
    if reach.is_some() {
        return true;
    }
    // Artifact whose file IS this upload — visible per the artifact's own ACL.
    let arts: Vec<(String, Option<String>, Option<String>, String)> = sqlx::query_as(
        "select id::text, owner_user_id::text, created_by::text, visibility \
         from artifacts where storage_ref = $1 limit 3",
    )
    .bind(upload_id)
    .fetch_all(pg)
    .await
    .unwrap_or_default();
    for (id, owner_user_id, created_by, visibility) in arts {
        if visibility != "private" {
            return true;
        }
        if owner_user_id.as_deref() == Some(user_id) {
            return true;
        }
        if let Some(who) = who
            && created_by.as_deref() == Some(who)
        {
            return true;
        }
        let grant: Option<(i32,)> = sqlx::query_as(
            "select 1 as ok from kb_editors where item_type = 'artifact' and item_id = $1::uuid \
             and ( \
               (principal_type = 'user' and principal_id = $2) \
               or (principal_type = 'team' and principal_id in ( \
                 select team_id::text from team_members where user_id = $2::uuid \
               )) \
             ) limit 1",
        )
        .bind(&id)
        .bind(user_id)
        .fetch_optional(pg)
        .await
        .ok()
        .flatten();
        if grant.is_some() {
            return true;
        }
    }
    false
}

/// The `not found` both upload routes answer — house envelope, 404.
pub fn upload_not_found() -> Response {
    talaria_error::house_error(StatusCode::NOT_FOUND, "not found")
}

// ── The admin storage console: stats + detached migrate/sync ───────────────

/// Where every blob lives, by path prefix: `s3://…` external,
/// `s3+internal://…` the bundled bucket, anything else local disk — plus the
/// local-disk byte total.
pub async fn upload_stats(pg: &PgPool) -> serde_json::Value {
    let row: Result<(i64, i64, i64, i64), _> = sqlx::query_as(
        "select count(*) filter (where path like 's3://%'), \
                count(*) filter (where path like 's3+internal://%'), \
                count(*) filter (where path not like 's3%'), \
                coalesce(sum(size) filter (where path not like 's3%'), 0)::bigint \
         from uploads",
    )
    .fetch_one(pg)
    .await;
    match row {
        Ok((s3, internal, local, local_bytes)) => serde_json::json!({
            "local": local,
            "s3": s3,
            "internal": internal,
            "localBytes": local_bytes,
        }),
        Err(_) => serde_json::json!({ "local": 0, "s3": 0, "internal": 0, "localBytes": 0 }),
    }
}

/// One detached job's progress, as the console polls it. Hand-built so
/// `error`/`finishedAt` are OMITTED until they exist.
#[derive(Clone)]
struct JobStatus {
    running: bool,
    moved: i64,
    failed: i64,
    total: i64,
    error: Option<String>,
    finished_ms: Option<i64>,
}

impl JobStatus {
    fn to_json(&self) -> serde_json::Value {
        let mut f = serde_json::Map::new();
        f.insert("running".into(), self.running.into());
        f.insert("moved".into(), self.moved.into());
        f.insert("failed".into(), self.failed.into());
        f.insert("total".into(), self.total.into());
        if let Some(e) = &self.error {
            f.insert("error".into(), e.clone().into());
        }
        if let Some(ms) = self.finished_ms {
            f.insert(
                "finishedAt".into(),
                talaria_agent_auth::epoch_ms_to_iso(ms).into(),
            );
        }
        serde_json::Value::Object(f)
    }

    async fn save(&self, pg: &PgPool, key: &str) {
        let _ = talaria_gateway::settings::set_setting(pg, key, &self.to_json()).await;
    }
}

const MIGRATE_KEY: &str = "storage_migrate_status";
const SYNC_KEY: &str = "storage_sync_status";

/// The last recorded migrate status, or null when it never ran.
pub async fn migrate_status(pg: &PgPool) -> serde_json::Value {
    talaria_gateway::settings::get_setting(pg, MIGRATE_KEY, serde_json::Value::Null).await
}

/// The last recorded sync status, or null when it never ran.
pub async fn sync_status(pg: &PgPool) -> serde_json::Value {
    talaria_gateway::settings::get_setting(pg, SYNC_KEY, serde_json::Value::Null).await
}

/// Move every local-disk blob into the active bucket (internal or external).
/// Runs DETACHED; the caller polls migrate_status(). Local files are left in
/// place (the row's path is the source of truth) — uploads-dir cleanup is the
/// operator's call. A job already running is returned, not double-started.
pub async fn migrate_uploads_to_s3(
    pg: &PgPool,
    sb: &SecretBox,
) -> Result<serde_json::Value, String> {
    let prior = migrate_status(pg).await;
    if prior.get("running") == Some(&serde_json::Value::Bool(true)) {
        return Ok(prior);
    }
    let cfg = storage::get_storage_config(pg, sb).await;
    let Some((target, internal)) = storage::active_target(&cfg).await? else {
        return Err("object storage is not configured".into());
    };
    let scheme = if internal { "s3+internal" } else { "s3" };
    let rows: Vec<(String, String, String)> = sqlx::query_as(
        "select id::text, path, mime from uploads where path not like 's3%' order by created_at asc",
    )
    .fetch_all(pg)
    .await
    .map_err(|e| e.to_string())?;
    let status = JobStatus {
        running: true,
        moved: 0,
        failed: 0,
        total: rows.len() as i64,
        error: None,
        finished_ms: None,
    };
    status.save(pg, MIGRATE_KEY).await;
    let initial = status.to_json();
    let pg = pg.clone();
    let mut job = status.clone();
    tokio::spawn(async move {
        for (id, path, mime) in rows {
            let step = async {
                let bytes = tokio::fs::read(&path).await.map_err(|e| e.to_string())?;
                let key = format!("{}uploads/{}{}", target.prefix, id, safe_ext(&path));
                storage::s3_put(&target, &key, &bytes, &mime).await?;
                let recorded = format!("{scheme}://{}/{}", target.bucket, key);
                sqlx::query("update uploads set path = $1 where id = $2::uuid")
                    .bind(&recorded)
                    .bind(&id)
                    .execute(&pg)
                    .await
                    .map_err(|e| e.to_string())?;
                Ok::<(), String>(())
            };
            match step.await {
                Ok(()) => job.moved += 1,
                Err(_) => job.failed += 1,
            }
            if (job.moved + job.failed) % 10 == 0 {
                job.save(&pg, MIGRATE_KEY).await;
            }
        }
        job.running = false;
        job.finished_ms = Some(talaria_agent_auth::now_ms());
        job.save(&pg, MIGRATE_KEY).await;
    });
    Ok(initial)
}

/// The last path segment, for a disk path or an s3:// URI alike.
fn blob_basename(path: &str) -> &str {
    match path.rfind('/') {
        Some(i) => &path[i + 1..],
        None => path,
    }
}

/// Copy EVERY blob (disk, internal, external — wherever each lives) into the
/// replica bucket, keyed canonically so per-upload mirror writes and this
/// full sync land on the same objects. Runs DETACHED; poll sync_status().
pub async fn sync_uploads_to_replica(
    pg: &PgPool,
    sb: &SecretBox,
) -> Result<serde_json::Value, String> {
    let prior = sync_status(pg).await;
    if prior.get("running") == Some(&serde_json::Value::Bool(true)) {
        return Ok(prior);
    }
    let cfg = storage::get_storage_config(pg, sb).await;
    let Some(replica) = storage::replica_target(&cfg) else {
        return Err("replica is not configured (enable it and fill in every field)".into());
    };
    let rows: Vec<(String, String, String)> =
        sqlx::query_as("select id::text, path, mime from uploads order by created_at asc")
            .fetch_all(pg)
            .await
            .map_err(|e| e.to_string())?;
    let status = JobStatus {
        running: true,
        moved: 0,
        failed: 0,
        total: rows.len() as i64,
        error: None,
        finished_ms: None,
    };
    status.save(pg, SYNC_KEY).await;
    let initial = status.to_json();
    let pg = pg.clone();
    let sb = sb.clone();
    let mut job = status.clone();
    tokio::spawn(async move {
        for (_id, path, mime) in rows {
            let step = async {
                let bytes = storage::read_blob(&pg, &sb, &path)
                    .await
                    .ok_or_else(|| "unreadable".to_string())?;
                let key = format!("{}uploads/{}", replica.prefix, blob_basename(&path));
                storage::s3_put(&replica, &key, &bytes, &mime).await?;
                Ok::<(), String>(())
            };
            match step.await {
                Ok(()) => job.moved += 1,
                Err(_) => job.failed += 1,
            }
            if (job.moved + job.failed) % 10 == 0 {
                job.save(&pg, SYNC_KEY).await;
            }
        }
        job.running = false;
        job.finished_ms = Some(talaria_agent_auth::now_ms());
        job.save(&pg, SYNC_KEY).await;
    });
    Ok(initial)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn text_mime_matches_the_js_regex() {
        for m in [
            "text/plain",
            "text/csv",
            "application/json",
            "application/xml",
            "application/javascript",
            "application/x-yaml",
            "application/yaml",
            "application/csv",
            "application/toml",
            "application/sql",
            "application/markdown",
            "application/vnd.api+json",
            "application/ld+json",
            "image/svg+xml",
            "application/xhtml+xml",
            // The ^-anchored alternatives have no end anchor, so a PREFIX
            // matches: "jsonl" starts with "json".
            "application/jsonl",
        ] {
            assert!(TEXT_MIME.is_match(m), "should match {m}");
        }
        for m in [
            "image/png",
            "application/pdf",
            "application/octet-stream",
            "textish/plain",
            "application/fooxml",
        ] {
            assert!(!TEXT_MIME.is_match(m), "should not match {m}");
        }
    }

    /// The FILTER is the whole testable surface without storage: which array
    /// members are file candidates at all. The bytes come from read_blob,
    /// which storage's own suite covers.
    #[test]
    fn file_candidates_exclude_refs_nonobjects_and_nontext() {
        let a = json!([
            { "id": "1", "mime": "text/plain", "filename": "a.txt" },
            { "id": "2", "mime": "image/png" },
            { "refType": "kb-doc", "mime": "text/plain", "content": "x" },
            { "mime": "text/plain" },
            "not an object",
            { "id": "3", "mime": "application/json" }
        ]);
        let c = file_candidates(&a);
        // Three candidates: the id-less text entry DOES pass the filter —
        // its read then misses (no id to fetch), so the filter itself must
        // keep it.
        assert_eq!(c.len(), 3);
        assert_eq!(c[0].get("id").unwrap(), "1");
        assert!(c[1].get("id").is_none());
        assert_eq!(c[2].get("id").unwrap(), "3");
        // A non-array answers no candidates at all (refBlocks' shape rule).
        assert!(file_candidates(&json!(null)).is_empty());
        assert!(file_candidates(&json!({})).is_empty());
    }

    /// Office files join the text mimes as candidates, and the EXTENSION has
    /// to be enough: an upload posted from a browser carries whatever mime the
    /// client felt like declaring, which for a .docx is routinely
    /// application/octet-stream.
    #[test]
    fn file_candidates_admit_office_files_by_mime_or_extension() {
        let a = json!([
            { "id": "1", "mime": "application/vnd.openxmlformats-officedocument.wordprocessingml.document", "filename": "report.docx" },
            { "id": "2", "mime": "application/octet-stream", "filename": "book.xlsx" },
            { "id": "3", "mime": "application/zip", "filename": "deck.pptx" },
            { "id": "4", "mime": "", "filename": "memo.docx" },
            // A generic mime with no office extension is still just bytes.
            { "id": "5", "mime": "application/octet-stream", "filename": "firmware.bin" },
            // An office extension cannot override a mime that already says
            // what the file is.
            { "id": "6", "mime": "image/png", "filename": "screenshot.docx" },
            // A ref chip is never a file upload, office extension or not.
            { "refType": "artifact", "mime": "application/octet-stream", "filename": "a.docx" }
        ]);
        let ids: Vec<&str> = file_candidates(&a)
            .iter()
            .map(|c| c.get("id").and_then(|i| i.as_str()).unwrap_or(""))
            .collect();
        assert_eq!(ids, vec!["1", "2", "3", "4"]);
    }

    /// The inline/download allowlist, and the header hygiene on both sides.
    #[test]
    fn serve_upload_decides_inline_by_allowlist_only() {
        let res = serve_upload(
            vec![1, 2, 3],
            "image/png",
            "a\"b\nc.png",
            "private, max-age=1",
        );
        assert_eq!(
            res.headers().get(header::CONTENT_TYPE).unwrap(),
            "image/png"
        );
        assert_eq!(
            res.headers().get(header::CONTENT_DISPOSITION).unwrap(),
            "inline; filename=\"abc.png\""
        );
        assert!(res.headers().get(header::CONTENT_SECURITY_POLICY).is_none());

        // Everything not on the list downloads, sandboxed and nosniffed.
        let res = serve_upload(vec![1], "image/svg+xml", "x.svg", "no-store");
        assert_eq!(
            res.headers().get(header::CONTENT_DISPOSITION).unwrap(),
            "attachment; filename=\"x.svg\""
        );
        assert_eq!(
            res.headers().get(header::CONTENT_SECURITY_POLICY).unwrap(),
            "default-src 'none'; sandbox"
        );
        assert_eq!(
            res.headers().get("x-content-type-options").unwrap(),
            "nosniff"
        );
    }

    #[test]
    fn safe_ext_keeps_the_inert_tail() {
        assert_eq!(safe_ext("a.tar.gz"), ".gz");
        assert_eq!(safe_ext("noext"), "");
        assert_eq!(safe_ext("x./weird\\name.png"), ".png");
        // A dotfile's dot is the name, not an extension.
        assert_eq!(safe_ext(".hidden"), "");
    }

    /// The full read is only as good as its paging: every page, chained by
    /// the offset the previous one answered, has to put the text back
    /// together exactly — with surrogate pairs sitting on the boundaries,
    /// where a unit-counted cut would split one.
    #[test]
    fn text_window_pages_reassemble_the_text_exactly() {
        let text = "ab\u{1F600}cd\u{1F600}\u{1F600}e".repeat(7);
        for len in 1..=9 {
            let mut joined = String::new();
            let mut offset = 0;
            let mut pages = 0;
            loop {
                let (page, from, next) = text_window(&text, offset, len);
                assert_eq!(from, offset, "a chained offset is always a boundary");
                assert!(talaria_body::utf16_len(page) <= len.max(2));
                joined.push_str(page);
                pages += 1;
                assert!(pages < 200, "paging never ends at len {len}");
                match next {
                    Some(n) => offset = n,
                    None => break,
                }
            }
            assert_eq!(joined, text, "len {len} lost or doubled text");
        }
    }

    #[test]
    fn text_window_never_splits_a_pair_and_rounds_a_bad_offset_up() {
        let text = "a\u{1F600}b";
        // A two-unit window holds the "a" but not the emoji's two units
        // after it: it stops short and hands the emoji over whole.
        assert_eq!(text_window(text, 0, 2), ("a", 0, Some(1)));
        // A window narrower than the pair still carries it, or paging stalls.
        assert_eq!(text_window(text, 1, 1), ("\u{1F600}", 1, Some(3)));
        assert_eq!(text_window(text, 1, 2), ("\u{1F600}", 1, Some(3)));
        // An offset inside the pair starts at the next boundary.
        assert_eq!(text_window(text, 2, 10), ("b", 3, None));
        // Past the end: an empty last page at the end.
        assert_eq!(text_window(text, 99, 10), ("", 4, None));
        assert_eq!(text_window("", 0, 10), ("", 0, None));
    }

    /// The bug this marker exists for: a report attached to a chat arrived
    /// as its first half and a bare "[clipped]", so the agent could neither
    /// tell how much was gone nor fetch the rest.
    #[test]
    fn a_clipped_block_says_how_much_is_missing_and_where_the_rest_is() {
        let short = file_block("u1", "notes.md", "all of it");
        assert_eq!(short, "\n\n--- Attached file: \"notes.md\" ---\nall of it");

        let long = "x".repeat(FILE_CLIP + 500);
        let block = file_block("0b7c", "report.md", &long);
        assert!(block.contains(&format!("{}\n[clipped:", "x".repeat(FILE_CLIP))));
        assert!(!block.contains(&"x".repeat(FILE_CLIP + 1)));
        assert!(
            block.ends_with(&format!(
                "[clipped: this is the first {FILE_CLIP} of {} characters. Read the whole file with fetch_attachment, uploadId \"0b7c\".]",
                FILE_CLIP + 500
            )),
            "{block}"
        );
    }

    /// One decode serves the preview and the full read. The row's mime is
    /// the word: text decodes, an Office file is extracted, anything else is
    /// not text, and an Office file that cannot be opened names its format.
    #[tokio::test]
    async fn decode_text_reads_text_and_office_and_refuses_the_rest() {
        assert_eq!(
            decode_text("t", b"plain \xff words".to_vec(), "text/markdown", "a.md").await,
            Ok("plain \u{FFFD} words".to_string())
        );
        let docx = talaria_office::markdown_to_docx("Brief", "# Brief\n\nThe words inside.");
        let text = decode_text("d", docx, "application/octet-stream", "brief.docx")
            .await
            .expect("a .docx decodes by its extension");
        assert!(text.contains("The words inside."), "{text}");
        assert_eq!(
            decode_text("i", vec![0x89, b'P'], "image/png", "a.png").await,
            Err(Undecodable::NotText)
        );
        assert_eq!(
            decode_text("b", b"not a zip".to_vec(), "", "broken.docx").await,
            Err(Undecodable::Office("docx"))
        );
    }
}
