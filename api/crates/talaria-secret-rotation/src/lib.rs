// One-shot rotation of the data-encryption key (DEK). Generates a fresh
// 256-bit DEK and re-encrypts EVERY stored secret under it in a single
// transaction — the
// operator rotates once and all provider keys, agent secrets, and OAuth
// tokens move to the new key automatically. Optionally re-derives the KEK
// from new root material at the same time (the wrapped DEK then moves under
// the new root).
//
// Every cipher column in the database is listed here; add new ones as secrets
// are introduced so rotation stays complete.

use serde_json::Value;
use sqlx::{PgPool, Row};
use talaria_secretbox::{SecretBox, new_dek};

/// Every table+column holding a secretbox ciphertext, with its primary key.
/// Identifiers here are all code-defined constants, never user input — that
/// is what makes the format! strings below safe.
const CIPHER_TARGETS: &[(&str, &str, &[&str])] = &[
    ("llm_endpoints", "api_key_cipher", &["id"]),
    ("agent_secrets", "value_enc", &["agent_id", "name"]),
    ("google_connections", "access_token_enc", &["user_id"]),
    ("google_connections", "refresh_token_enc", &["user_id"]),
    ("google_org_connection", "access_token_enc", &["id"]),
    ("google_org_connection", "refresh_token_enc", &["id"]),
    ("mcp_servers", "headers_sealed", &["id"]),
    // A board's ClickUp sync token (talaria-board-sync).
    ("board_syncs", "credential_sealed", &["id"]),
];

#[derive(serde::Serialize)]
pub struct RotationResult {
    pub version: u32,
    pub reencrypted: i64,
    #[serde(rename = "rootRewrapped")]
    pub root_rewrapped: bool,
}

/// The pk comparison the sweep's update addresses rows by. The pk values were
/// READ as `"col"::text` (dynamic arity, one code path for every table), so
/// they compare as text = text. The pk columns are NOT all text — uuid, uuid,
/// integer across CIPHER_TARGETS — and a bare `"col" = $N` with a text bind is
/// the port's crash class: sqlx declares the bind's wire type from the Rust
/// value, prepare resolves `uuid = text`, and the operator does not exist.
/// Rotation is a full-table sweep, so the column-side cast costs nothing.
fn pk_where(pk: &[&str]) -> String {
    pk.iter()
        .enumerate()
        .map(|(i, c)| format!("\"{c}\"::text = ${}", i + 2))
        .collect::<Vec<_>>()
        .join(" and ")
}

/// Rotate the DEK and re-encrypt all secrets. `new_root_material` also moves
/// the wrapped DEK under a new operator secret (KEK) in the same pass.
///
/// Returns the NEW key set alongside the counts: the caller installs it into
/// the process only after this returns Ok — the DB transaction commits, then
/// the install — so a failure here leaves the in-memory keys and the database
/// in their old, consistent state.
pub async fn rotate_secrets(
    pg: &PgPool,
    sb: &SecretBox,
    new_root_material: Option<&str>,
) -> Result<(SecretBox, RotationResult), String> {
    let fresh = new_dek().map_err(|e| e.to_string())?;
    let next_version = sb.current_key_version().map_err(|e| e.to_string())? + 1;
    let mut reencrypted: i64 = 0;

    let mut tx = pg.begin().await.map_err(|e| e.to_string())?;

    for (table, column, pk) in CIPHER_TARGETS {
        let cols = pk
            .iter()
            .map(|c| format!("\"{c}\"::text"))
            .chain([format!("\"{column}\"")])
            .collect::<Vec<_>>()
            .join(", ");
        // AssertSqlSafe: every identifier below is a code-defined constant
        // from CIPHER_TARGETS.
        let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
            "select {cols} from \"{table}\" where \"{column}\" is not null"
        )))
        .fetch_all(tx.as_mut())
        .await
        .map_err(|e| e.to_string())?;

        for row in &rows {
            // The pk columns sit at 0..pk.len() as text, the cipher last —
            // dynamic arity (1 or 2 pk columns per target) without a tuple.
            let cipher: String = row
                .try_get(pk.len())
                .map_err(|e| format!("{table}.{column}: {e}"))?;
            let plain = sb.open(&cipher).map_err(|e| e.to_string())?;
            let resealed = sb
                .seal_with(&fresh, next_version, &plain)
                .map_err(|e| e.to_string())?;
            let where_clause = pk_where(pk);
            let mut q = sqlx::query(sqlx::AssertSqlSafe(format!(
                "update \"{table}\" set \"{column}\" = $1 where {where_clause}"
            )))
            .bind(&resealed);
            for i in 0..pk.len() {
                let v: String = row.try_get(i).map_err(|e| e.to_string())?;
                q = q.bind(v);
            }
            q.execute(tx.as_mut()).await.map_err(|e| e.to_string())?;
            reencrypted += 1;
        }
    }

    // app_db_passwords is a JSON map of slug → ciphertext in app_settings,
    // not a cipher column. Rotate each value in place.
    let stored: Option<(Value,)> =
        sqlx::query_as("select value from app_settings where key = 'app_db_passwords' for update")
            .fetch_optional(tx.as_mut())
            .await
            .map_err(|e| e.to_string())?;
    if let Some((mut value,)) = stored {
        let mut changed = false;
        if let Some(obj) = value.as_object_mut() {
            for (_slug, v) in obj.iter_mut() {
                let Some(cipher) = v.as_str().filter(|s| !s.is_empty()) else {
                    continue;
                };
                let plain = sb.open(cipher).map_err(|e| e.to_string())?;
                let resealed = sb
                    .seal_with(&fresh, next_version, &plain)
                    .map_err(|e| e.to_string())?;
                *v = Value::String(resealed);
                reencrypted += 1;
                changed = true;
            }
        }
        if changed {
            sqlx::query("update app_settings set value = $1, updated_at = now() where key = 'app_db_passwords'")
                .bind(&value)
                .execute(tx.as_mut())
                .await
                .map_err(|e| e.to_string())?;
        }
    }

    // agent_web_search keeps its vendor keys as a JSON map of vendor →
    // ciphertext under `keys` (talaria-agent-web-search). Same in-place move.
    let stored: Option<(Value,)> =
        sqlx::query_as("select value from app_settings where key = 'agent_web_search' for update")
            .fetch_optional(tx.as_mut())
            .await
            .map_err(|e| e.to_string())?;
    if let Some((mut value,)) = stored {
        let mut changed = false;
        if let Some(keys) = value.get_mut("keys").and_then(Value::as_object_mut) {
            for (_vendor, v) in keys.iter_mut() {
                let Some(cipher) = v.as_str().filter(|s| !s.is_empty()) else {
                    continue;
                };
                let plain = sb.open(cipher).map_err(|e| e.to_string())?;
                let resealed = sb
                    .seal_with(&fresh, next_version, &plain)
                    .map_err(|e| e.to_string())?;
                *v = Value::String(resealed);
                reencrypted += 1;
                changed = true;
            }
        }
        if changed {
            sqlx::query("update app_settings set value = $1, updated_at = now() where key = 'agent_web_search'")
                .bind(&value)
                .execute(tx.as_mut())
                .await
                .map_err(|e| e.to_string())?;
        }
    }

    // The provider-config rows that keep their key under a top-level
    // `keySealed`: the reranker's one key, and the decision model's — one key
    // on a row not yet upgraded from v1, one per host by host id after
    // (talaria-decide). Neither was rotated before; `key_sealed_leaves` is
    // the walk, pinned by a test.
    for key in ["decide_config", "rag_rerank_config"] {
        let stored: Option<(Value,)> =
            sqlx::query_as("select value from app_settings where key = $1 for update")
                .bind(key)
                .fetch_optional(tx.as_mut())
                .await
                .map_err(|e| e.to_string())?;
        let Some((mut value,)) = stored else {
            continue;
        };
        let mut changed = false;
        for v in key_sealed_leaves(&mut value) {
            let Some(cipher) = v.as_str() else {
                continue;
            };
            let plain = sb.open(cipher).map_err(|e| e.to_string())?;
            let resealed = sb
                .seal_with(&fresh, next_version, &plain)
                .map_err(|e| e.to_string())?;
            *v = Value::String(resealed);
            reencrypted += 1;
            changed = true;
        }
        if changed {
            sqlx::query("update app_settings set value = $1, updated_at = now() where key = $2")
                .bind(&value)
                .bind(key)
                .execute(tx.as_mut())
                .await
                .map_err(|e| e.to_string())?;
        }
    }

    // app_llm_keys holds each app's gateway key as { keyId, sealed } under
    // its slug (talaria-apps `llm_key`). Only `sealed` moves; `keyId` — the
    // field the relay reads through its hot window — is never touched.
    let stored: Option<(Value,)> =
        sqlx::query_as("select value from app_settings where key = 'app_llm_keys' for update")
            .fetch_optional(tx.as_mut())
            .await
            .map_err(|e| e.to_string())?;
    if let Some((mut value,)) = stored {
        let mut changed = false;
        if let Some(apps) = value.as_object_mut() {
            for (_slug, entry) in apps.iter_mut() {
                let Some(v) = entry.get_mut("sealed") else {
                    continue;
                };
                let Some(cipher) = v.as_str().filter(|s| !s.is_empty()) else {
                    continue;
                };
                let plain = sb.open(cipher).map_err(|e| e.to_string())?;
                let resealed = sb
                    .seal_with(&fresh, next_version, &plain)
                    .map_err(|e| e.to_string())?;
                *v = Value::String(resealed);
                reencrypted += 1;
                changed = true;
            }
        }
        if changed {
            sqlx::query(
                "update app_settings set value = $1, updated_at = now() where key = 'app_llm_keys'",
            )
            .bind(&value)
            .execute(tx.as_mut())
            .await
            .map_err(|e| e.to_string())?;
        }
    }

    // push_vapid holds the instance's Web Push identity as { public,
    // private } (talaria-push `vapid_keys`), the private half sealed. Only
    // `private` moves; the public half is what every browser subscribed
    // with, and it does not change (WP-17). The push plane reads the box per
    // delivery and its key cache is keyed by this sealed string, so the next
    // push unseals the re-sealed key under the new version.
    let stored: Option<(Value,)> =
        sqlx::query_as("select value from app_settings where key = 'push_vapid' for update")
            .fetch_optional(tx.as_mut())
            .await
            .map_err(|e| e.to_string())?;
    if let Some((mut value,)) = stored
        && let Some(v) = value.get_mut("private")
        && let Some(cipher) = v.as_str().filter(|s| !s.is_empty())
    {
        let plain = sb.open(cipher).map_err(|e| e.to_string())?;
        let resealed = sb
            .seal_with(&fresh, next_version, &plain)
            .map_err(|e| e.to_string())?;
        *v = Value::String(resealed);
        reencrypted += 1;
        sqlx::query(
            "update app_settings set value = $1, updated_at = now() where key = 'push_vapid'",
        )
        .bind(&value)
        .execute(tx.as_mut())
        .await
        .map_err(|e| e.to_string())?;
    }

    // If the root secret is changing, re-wrap every RETAINED key version under
    // the new KEK so old versions stay unwrappable (old ciphertext keeps working).
    if let Some(material) = new_root_material {
        for v in sb.loaded_versions() {
            let wrapped = sb.rewrap_version(v, material).map_err(|e| e.to_string())?;
            sqlx::query("update secret_keys set wrapped_dek = $1 where version = $2")
                .bind(&wrapped)
                .bind(v as i32)
                .execute(tx.as_mut())
                .await
                .map_err(|e| e.to_string())?;
        }
    }
    // Publish the new active version — prior versions are KEPT (marked
    // inactive) so their ciphertext still decrypts.
    sqlx::query("update secret_keys set active = false where active")
        .execute(tx.as_mut())
        .await
        .map_err(|e| e.to_string())?;
    let wrapped_new = sb
        .wrap_dek_for(&fresh, new_root_material)
        .map_err(|e| e.to_string())?;
    sqlx::query("insert into secret_keys (version, wrapped_dek, active) values ($1, $2, true)")
        .bind(next_version as i32)
        .bind(&wrapped_new)
        .execute(tx.as_mut())
        .await
        .map_err(|e| e.to_string())?;

    tx.commit().await.map_err(|e| e.to_string())?;

    Ok((
        sb.installed(fresh, next_version, new_root_material),
        RotationResult {
            version: next_version,
            reencrypted,
            root_rewrapped: new_root_material.is_some(),
        },
    ))
}

/// THE CIPHERTEXTS A PROVIDER-CONFIG ROW HOLDS under its top-level
/// `keySealed`: one string (the reranker; a decision row not yet upgraded), or
/// a map of them by host id (an upgraded decision row). An empty string is a
/// cleared seal and is no ciphertext.
fn key_sealed_leaves(value: &mut Value) -> Vec<&mut Value> {
    let Some(k) = value.get_mut("keySealed") else {
        return Vec::new();
    };
    let mut out: Vec<&mut Value> = Vec::new();
    match k {
        Value::Object(m) => out.extend(m.values_mut()),
        other => out.push(other),
    }
    out.retain(|v| v.as_str().is_some_and(|s| !s.is_empty()));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_key_a_provider_config_row_holds_is_resealed_and_nothing_else() {
        let reseal = |mut v: Value| {
            for leaf in key_sealed_leaves(&mut v) {
                let old = leaf.as_str().unwrap().to_string();
                *leaf = Value::String(format!("new({old})"));
            }
            v
        };
        // An upgraded decision row: every host's key, an emptied one skipped,
        // and nothing outside `keySealed` touched.
        let v2 = serde_json::json!({"v": 2,
            "hosts": {"a": {"label": "A", "url": "x"}, "b": {"label": "B"}},
            "keySealed": {"a": "seal-a", "b": "seal-b", "c": ""},
            "use": {"host": "a", "model": "m"}});
        assert_eq!(
            reseal(v2),
            serde_json::json!({"v": 2,
                "hosts": {"a": {"label": "A", "url": "x"}, "b": {"label": "B"}},
                "keySealed": {"a": "new(seal-a)", "b": "new(seal-b)", "c": ""},
                "use": {"host": "a", "model": "m"}})
        );
        // A v1 decision row and the reranker's: the one key.
        assert_eq!(
            reseal(serde_json::json!({"provider": "jev", "keySealed": "s"})),
            serde_json::json!({"provider": "jev", "keySealed": "new(s)"})
        );
        // No key, an emptied key, a null: nothing.
        for v in [
            serde_json::json!({"provider": "off"}),
            serde_json::json!({"keySealed": ""}),
            serde_json::json!({"keySealed": null}),
        ] {
            let mut v = v;
            let found = key_sealed_leaves(&mut v).len();
            assert_eq!(found, 0, "{v}");
        }
    }

    /// Every pk column compares as ::text, whatever its real type — the sweep
    /// reads them as ::text and binds them back as strings, so the cast is what
    /// keeps `uuid = text` (and `integer = text`) out of prepare.
    #[test]
    fn pk_comparisons_stay_text_typed() {
        assert_eq!(pk_where(&["id"]), r#""id"::text = $2"#);
        assert_eq!(
            pk_where(&["agent_id", "name"]),
            r#""agent_id"::text = $2 and "name"::text = $3"#
        );
    }
}
