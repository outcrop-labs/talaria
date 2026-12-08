# API reference — files

> **Generated** by `bun run docs:api` from the Rust router table (`api/src/routes/mod.rs`)
> and the handler modules under `api/src/routes/**` (the TS residents still serving
> `healthz` and the app dispatch excepted) — do not edit by hand.
> Change the route (or its `// doc:` note) and regenerate; `bun run check` fails on drift.
> The **Returns** column is the first success-shaped `json!({…})` literal and is heuristic —
> `…` means the shape is not a literal in source.

20 routes.

| Route | Method | Auth |
| :--- | :--- | :--- |
| [`/api/agent-media/{model}`](#apiagent-mediamodel) | GET | `session` |
| [`/api/agent-media/{model}/save`](#apiagent-mediamodelsave) | POST | `dual` |
| [`/api/artifact-folders`](#apiartifact-folders) | GET | `session` |
| [`/api/artifact-folders`](#apiartifact-folders) | POST | `session` + `perm:artifacts.create` |
| [`/api/artifact-folders/{id}`](#apiartifact-foldersid) | GET | `session` |
| [`/api/artifact-folders/{id}`](#apiartifact-foldersid) | PUT | `session` + `perm:artifacts.create` `perm:artifacts.publish` |
| [`/api/artifact-folders/{id}`](#apiartifact-foldersid) | DELETE | `session` + `perm:artifacts.create` |
| [`/api/artifact-folders/{id}/duplicate`](#apiartifact-foldersidduplicate) | POST | `session` |
| [`/api/artifacts`](#apiartifacts) | GET | `dual` |
| [`/api/artifacts`](#apiartifacts) | POST | `dual` |
| [`/api/artifacts/{id}`](#apiartifactsid) | GET | `dual` |
| [`/api/artifacts/{id}`](#apiartifactsid) | PUT | `dual` |
| [`/api/artifacts/{id}`](#apiartifactsid) | DELETE | `session` |
| [`/api/artifacts/{id}/comments`](#apiartifactsidcomments) | GET | `session` |
| [`/api/artifacts/{id}/comments`](#apiartifactsidcomments) | POST | `session` |
| [`/api/artifacts/{id}/duplicate`](#apiartifactsidduplicate) | POST | `session` |
| [`/api/artifacts/{id}/edit`](#apiartifactsidedit) | POST | `dual` |
| [`/api/artifacts/{id}/export`](#apiartifactsidexport) | GET | `dual` |
| [`/api/artifacts/{id}/export/google`](#apiartifactsidexportgoogle) | POST | `dual` |
| [`/api/artifacts/{id}/links`](#apiartifactsidlinks) | POST | `session` |
| [`/api/artifacts/{id}/links`](#apiartifactsidlinks) | DELETE | `session` |
| [`/api/artifacts/{id}/pull/google`](#apiartifactsidpullgoogle) | POST | `session` |
| [`/api/artifacts/for`](#apiartifactsfor) | GET | `session` |
| [`/api/artifacts/public/{slug}`](#apiartifactspublicslug) | GET | `public` |
| [`/api/artifacts/public/{slug}/download`](#apiartifactspublicslugdownload) | GET | `public` |
| [`/api/uploads`](#apiuploads) | POST | `session` + `perm:files.upload` |
| [`/api/uploads/{id}`](#apiuploadsid) | GET | `dual` |
| [`/api/uploads/{id}/text`](#apiuploadsidtext) | GET | `dual` |

## `/api/agent-media/{model}`

Source: [`api/crates/talaria-routes-knowledge/src/files/agent_media_model.rs`](../../api/crates/talaria-routes-knowledge/src/files/agent_media_model.rs)

> /api/agent-media/{model}.
> GET ?path=/opt/data/ → stream an image out of the agent's container, so
> media agents produce ("MEDIA:<path>" in replies) renders inline in chat.
> Access + path/type guardrails live in agent_media.rs.

| Method | Auth | Body | Returns | Status | Flags |
| :--- | :--- | :--- | :--- | :--- | :--- |
| GET | `session` | — | `…` | 200, 403, 500 | — |

## `/api/agent-media/{model}/save`

Source: [`api/crates/talaria-routes-knowledge/src/files/agent_media_model_save.rs`](../../api/crates/talaria-routes-knowledge/src/files/agent_media_model_save.rs)

> /api/agent-media/{model}/save.
> POST { path, title?, folderId? | folder? } → copy an image out of the
> agent's container into a durable FILE artifact (uploads-backed), optionally
> straight into a folder. For science. And company meme folders. Callable by
> …

| Method | Auth | Body | Returns | Status | Flags |
| :--- | :--- | :--- | :--- | :--- | :--- |
| POST | `dual` | [body](#post-apiagent-mediamodelsave-body) | `{artifact}` | 200, 400, 403, 500 | — |

### POST `/api/agent-media/{model}/save` body

| field | schema | notes |
| :--- | :--- | :--- |
| `path` | `string(1, 1000)` |  |
| `title` | `trimmed_optional` |  |
| `folderId` | `uuid?` |  |
| `folder` | `trimmed_optional` |  |

## `/api/artifact-folders`

Source: [`api/crates/talaria-routes-knowledge/src/files/artifact_folders.rs`](../../api/crates/talaria-routes-knowledge/src/files/artifact_folders.rs)

> /api/artifact-folders.
> Artifact folders. GET → the ones you can read. POST → create one you own.

| Method | Auth | Body | Returns | Status | Flags |
| :--- | :--- | :--- | :--- | :--- | :--- |
| GET | `session` | — | `{folders}` | 200 | — |
| POST | `session` + `perm:artifacts.create` | [body](#post-apiartifact-folders-body) | `{folder}` | 200, 400 | — |

### POST `/api/artifact-folders` body

| field | schema | notes |
| :--- | :--- | :--- |
| `name` | `string(1, 80)` |  |
| `parentId` | `uuid? nullable` |  |
| `visibility` | `enum(private|org|public)?` |  |

## `/api/artifact-folders/{id}`

Source: [`api/crates/talaria-routes-knowledge/src/files/artifact_folders_id.rs`](../../api/crates/talaria-routes-knowledge/src/files/artifact_folders_id.rs)

> /api/artifact-folders/{id}. One artifact folder. GET → the
> folder + its grants (what the Share dialog reads). PUT → rename / icon /
> reparent / re-share. DELETE → remove (its artifacts and child folders fall
> back to the root). A well-formed id that names no folder is a 404 on all
> …

| Method | Auth | Body | Returns | Status | Flags |
| :--- | :--- | :--- | :--- | :--- | :--- |
| GET | `session` | — | `{folder, editors}` | 200, 403, 404 | — |
| PUT | `session` + `perm:artifacts.create` `perm:artifacts.publish` | [body](#put-apiartifact-foldersid-body) | `{folder}` | 200, 400, 403, 404 | — |
| DELETE | `session` + `perm:artifacts.create` | — | `{ok}` | 200, 403, 404 | — |

### PUT `/api/artifact-folders/{id}` body

| field | schema | notes |
| :--- | :--- | :--- |
| `name` | `string(1, 80)` |  |
| `icon` | `string? nullable(16)` |  |
| `parentId` | `uuid? nullable` |  |
| `visibility` | `enum(private|org|public)?` |  |
| `editPolicy` | `enum(owner|org|restricted)?` |  |

## `/api/artifact-folders/{id}/duplicate`

Source: [`api/crates/talaria-routes-knowledge/src/files/artifact_folders_id_duplicate.rs`](../../api/crates/talaria-routes-knowledge/src/files/artifact_folders_id_duplicate.rs)

> /api/artifact-folders/{id}/duplicate. Copy a whole folder tree in one
> transaction — copy/paste's engine on the folder side. Read-level like the
> artifact twin: anyone who can read the folder can copy it; the copy (all of
> it) becomes the caller's, folders keep their visibility (they are org-wide
> …

| Method | Auth | Body | Returns | Status | Flags |
| :--- | :--- | :--- | :--- | :--- | :--- |
| POST | `session` | — | `{folder}` | 200, 403, 404 | — |

## `/api/artifacts`

Source: [`api/crates/talaria-routes-knowledge/src/files/artifacts.rs`](../../api/crates/talaria-routes-knowledge/src/files/artifacts.rs)

> /api/artifacts. The artifact LIST
> (what the Files browser opens on) and CREATE. Read is gated exactly like
> the KB list beside it: org/public visible to all, private only to owner,
> grants — and, for a personal assistant, its owner's own reach (the single-
> …

| Method | Auth | Body | Returns | Status | Flags |
| :--- | :--- | :--- | :--- | :--- | :--- |
| GET | `dual` | — | `{artifacts}` | 200, 400 | — |
| POST | `dual` | [body](#post-apiartifacts-body) | `{artifact}` | 200, 400 | audit |

**GET** — The artifacts the caller may read, newest first. Two optional narrowings, neither of which widens what a caller sees: `?since=<ISO instant>` keeps those updated at or after it, and `?fields=heads` drops the body. A malformed value is a 400.

### POST `/api/artifacts` body

| field | schema | notes |
| :--- | :--- | :--- |
| `kind` | `enum(doc|sheet|microsite|file)?` |  |
| `title` | `string?(200)` |  |
| `body` | `string?(2000)` |  |
| `visibility` | `enum(private|org|public)?` |  |

## `/api/artifacts/{id}`

Source: [`api/crates/talaria-routes-knowledge/src/files/artifacts_id.rs`](../../api/crates/talaria-routes-knowledge/src/files/artifacts_id.rs)

> /api/artifacts/{id}. One artifact: read/edit gated by its audience,
> sharing owner-only, agents (by key) only edit content when granted the
> Editor role — a personal assistant READS its owner's artifacts the way it
> reads their docs (can_read_agent's owner arm), and edit stays grant-only.
> …

| Method | Auth | Body | Returns | Status | Flags |
| :--- | :--- | :--- | :--- | :--- | :--- |
| GET | `dual` | — | `{artifact, editors}` | 200, 403, 404, 500 | — |
| PUT | `dual` | [body](#put-apiartifactsid-body) | `{artifact, editors}` | 200, 400, 403, 404, 409 | audit |
| DELETE | `session` | — | `{ok}` | 200, 403, 404 | — |

### PUT `/api/artifacts/{id}` body

| field | schema | notes |
| :--- | :--- | :--- |
| `title` | `string?(200)` |  |
| `body` | `string?(2000)` |  |
| `icon` | `string? nullable(16)` |  |
| `storageRef` | `uuid? nullable` |  |
| `contentType` | `string? nullable(200)` |  |
| `folderId` | `uuid? nullable` |  |
| `visibility` | `enum(private|org|public)?` |  |
| `editPolicy` | `enum(owner|org|restricted)?` |  |
| `official` | `bool?` |  |
| `ragRouting` | `string?(60)` |  |
| `baseUpdatedAt` | `string?(40)` |  |

## `/api/artifacts/{id}/comments`

Source: [`api/crates/talaria-routes-knowledge/src/files/artifacts_id_comments.rs`](../../api/crates/talaria-routes-knowledge/src/files/artifacts_id_comments.rs)

> /api/artifacts/{id}/comments. Comment threads on a Talaria document. GET →
> all comments (the client assembles threads). POST { content, parentId?,
> quote? } → comment or reply.
>
> …

| Method | Auth | Body | Returns | Status | Flags |
| :--- | :--- | :--- | :--- | :--- | :--- |
| GET | `session` | — | `{comments}` | 200, 404 | — |
| POST | `session` | [body](#post-apiartifactsidcomments-body) | `{comment}` | 200, 400, 404 | — |

### POST `/api/artifacts/{id}/comments` body

| field | schema | notes |
| :--- | :--- | :--- |
| `content` | `string trimmed(1, 8000)` | The same bounds the doc route uses, trimmed-then-validated so the length applies to what is actually stored. |
| `parentId` | `uuid?` |  |
| `quote` | `string trimmed(0, 500)` |  |

## `/api/artifacts/{id}/duplicate`

Source: [`api/crates/talaria-routes-knowledge/src/files/artifacts_id_duplicate.rs`](../../api/crates/talaria-routes-knowledge/src/files/artifacts_id_duplicate.rs)

> /api/artifacts/{id}/duplicate. Copy one artifact — copy/paste's engine on
> the file side. A READ-level act (anyone who can see it can copy it; the
> source is never touched): the copy is the caller's, private, beside its
> source, under a "Copy of" name. See artifacts::duplicate_artifact for the
> …

| Method | Auth | Body | Returns | Status | Flags |
| :--- | :--- | :--- | :--- | :--- | :--- |
| POST | `session` | — | `{artifact}` | 200, 403, 404 | — |

## `/api/artifacts/{id}/edit`

Source: [`api/crates/talaria-routes-knowledge/src/files/artifacts_id_edit.rs`](../../api/crates/talaria-routes-knowledge/src/files/artifacts_id_edit.rs)

> /api/artifacts/{id}/edit — change part of a document without resending it.
>
> WHY THIS IS A SEPARATE ROUTE from the PUT. The PUT's contract is "here is
> the new body", and that is the right contract for a person's editor, which
> …

| Method | Auth | Body | Returns | Status | Flags |
| :--- | :--- | :--- | :--- | :--- | :--- |
| POST | `dual` | [body](#post-apiartifactsidedit-body) | `{changes, artifact}` | 200, 400, 404, 409 | — |

### POST `/api/artifacts/{id}/edit` body

Body is validated imperatively (`obj.get` dispatch / element-wise walks), not
through the `crate::body` member vocabulary — the field set lives in the route
source.

## `/api/artifacts/{id}/export`

Source: [`api/crates/talaria-routes-knowledge/src/files/artifacts_id_export.rs`](../../api/crates/talaria-routes-knowledge/src/files/artifacts_id_export.rs)

> /api/artifacts/{id}/export?format=docx|xlsx. Download an artifact as an
> Office file.
>
> The twin of the Google export without Google: the same read gate, but no
> …

| Method | Auth | Body | Returns | Status | Flags |
| :--- | :--- | :--- | :--- | :--- | :--- |
| GET | `dual` | — | `…` | 400, 403, 404 | — |

## `/api/artifacts/{id}/export/google`

Source: [`api/crates/talaria-routes-knowledge/src/files/artifacts_id_export_google.rs`](../../api/crates/talaria-routes-knowledge/src/files/artifacts_id_export_google.rs)

> /api/artifacts/{id}/export/google. Mirror an artifact into Google Drive.
>
> Whose Drive it lands in depends on the caller (per-user OAuth):
>   human            → their own connected Drive
> …

| Method | Auth | Body | Returns | Status | Flags |
| :--- | :--- | :--- | :--- | :--- | :--- |
| POST | `dual` | — | `{file}` | 200, 400, 403, 404, 409, 502 | audit |

## `/api/artifacts/{id}/links`

Source: [`api/crates/talaria-routes-knowledge/src/files/artifacts_id_links.rs`](../../api/crates/talaria-routes-knowledge/src/files/artifacts_id_links.rs)

> /api/artifacts/{id}/links.
> Attach / detach an artifact to/from a target (KB doc, ticket, channel).
> The caller must be able to read the artifact — a human-only surface, so the
> gate runs before the body is even parsed: a bad body on a link you can't
> …

| Method | Auth | Body | Returns | Status | Flags |
| :--- | :--- | :--- | :--- | :--- | :--- |
| POST | `session` | [body](#post-apiartifactsidlinks-body) | `{ok}` | 200, 400, 403, 404 | — |
| DELETE | `session` | [body](#delete-apiartifactsidlinks-body) | `{ok}` | 200, 400, 403, 404 | — |

### POST `/api/artifacts/{id}/links` body

| field | schema | notes |
| :--- | :--- | :--- |
| `targetType` | `string(1, 40)` |  |
| `targetId` | `string(1, 200)` |  |

### DELETE `/api/artifacts/{id}/links` body

| field | schema | notes |
| :--- | :--- | :--- |
| `targetType` | `string(1, 40)` |  |
| `targetId` | `string(1, 200)` |  |

## `/api/artifacts/{id}/pull/google`

Source: [`api/crates/talaria-routes-knowledge/src/files/artifacts_id_pull_google.rs`](../../api/crates/talaria-routes-knowledge/src/files/artifacts_id_pull_google.rs)

> POST /api/artifacts/{id}/pull/google. Overwrite the Talaria body from the
> Google Doc this artifact was last exported to. The editor confirms first;
> this route is the overwrite, so only someone the PUT lets edit may pull —
> a reader gets 403 before anything reaches Google.
> …

| Method | Auth | Body | Returns | Status | Flags |
| :--- | :--- | :--- | :--- | :--- | :--- |
| POST | `session` | — | `{title, markdown, url}` | 200, 403, 404, 409 | — |

## `/api/artifacts/for`

Source: [`api/crates/talaria-routes-knowledge/src/files/artifacts_for.rs`](../../api/crates/talaria-routes-knowledge/src/files/artifacts_for.rs)

> /api/artifacts/for.
> Artifacts attached to a given target (e.g. a KB doc), filtered to the ones
> the caller can read. GET /api/artifacts/for?targetType=kb-doc&targetId=<id>
> — a static path that must win over /api/artifacts/{id} in the router.

| Method | Auth | Body | Returns | Status | Flags |
| :--- | :--- | :--- | :--- | :--- | :--- |
| GET | `session` | — | `{artifacts}` | 200 | — |

## `/api/artifacts/public/{slug}`

Source: [`api/crates/talaria-routes-knowledge/src/files/artifacts_public_slug.rs`](../../api/crates/talaria-routes-knowledge/src/files/artifacts_public_slug.rs)

> /api/artifacts/public/{slug}.
> Public artifact read — NO AUTH. Only artifacts set to 'public' resolve, and
> the response is a deliberate subset: never the id, the owner, the folder,
> the routing, or anything else the full artifact carries.

| Method | Auth | Body | Returns | Status | Flags |
| :--- | :--- | :--- | :--- | :--- | :--- |
| GET | `public` | — | `{artifact}` | 200, 404 | — |

## `/api/artifacts/public/{slug}/download`

Source: [`api/crates/talaria-routes-knowledge/src/files/artifacts_public_slug_download.rs`](../../api/crates/talaria-routes-knowledge/src/files/artifacts_public_slug_download.rs)

> /api/artifacts/public/{slug}/download.
> Public download for a public *file* artifact — NO AUTH. Serves the stored
> bytes; only resolves
> when the artifact is public and points at an upload. The inline/download
> …

| Method | Auth | Body | Returns | Status | Flags |
| :--- | :--- | :--- | :--- | :--- | :--- |
| GET | `public` | — | `…` | 404 | — |

## `/api/uploads`

Source: [`api/crates/talaria-routes-knowledge/src/files/uploads.rs`](../../api/crates/talaria-routes-knowledge/src/files/uploads.rs)

> /api/uploads.
> POST (multipart/form-data, field "file") → store an attachment, return its
> metadata. Any signed-in user with the upload perm may upload; the file is
> served back from /api/uploads/{id}. The body is read through
> …

| Method | Auth | Body | Returns | Status | Flags |
| :--- | :--- | :--- | :--- | :--- | :--- |
| POST | `session` + `perm:files.upload` | — | `…` | 200, 400, 413, 500 | — |

## `/api/uploads/{id}`

Source: [`api/crates/talaria-routes-knowledge/src/files/uploads_id.rs`](../../api/crates/talaria-routes-knowledge/src/files/uploads_id.rs)

> /api/uploads/{id}.
> GET → serve an attachment's bytes: signed-in users, or fleet agents (agent
> key) pulling ticket/chat attachments they were handed. The inline/download
> decision lives in serve_upload — one allowlist, no route widens it on its
> …

| Method | Auth | Body | Returns | Status | Flags |
| :--- | :--- | :--- | :--- | :--- | :--- |
| GET | `dual` | — | `…` | — | — |

## `/api/uploads/{id}/text`

Source: [`api/crates/talaria-routes-knowledge/src/files/uploads_id_text.rs`](../../api/crates/talaria-routes-knowledge/src/files/uploads_id_text.rs)

> /api/uploads/{id}/text.
> GET ?offset= → one page of an attachment's text: a text file decoded, an
> Office file's extracted words. The read behind a clipped preview — a chat
> turn inlines only a file's opening, and its marker sends the agent here
> …

| Method | Auth | Body | Returns | Status | Flags |
| :--- | :--- | :--- | :--- | :--- | :--- |
| GET | `dual` | — | `…` | 200, 400, 415, 422 | — |

