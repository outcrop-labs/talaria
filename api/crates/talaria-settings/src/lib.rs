// app_settings — the settings door. Everything configured at runtime lives in
// this one table as jsonb: guardrails, budgets, learned params, capabilities.

use sqlx::PgPool;
use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

/// Read one setting; `fallback` when the key is absent or unreadable.
pub async fn get_setting(pg: &PgPool, key: &str, fallback: serde_json::Value) -> serde_json::Value {
    match try_get_setting(pg, key).await {
        Ok(Some(v)) => v,
        _ => fallback,
    }
}

/// Read one setting and say when the read failed: `Ok(None)` for an absent
/// key, `Err` for a database that could not answer. For a reader whose
/// fallback would be a wrong answer rather than a safe default — the enabled
/// apps behind a member's view grants (talaria-users `app_view_routes`),
/// where "no apps" read off a failed query once opened every app to everyone.
pub async fn try_get_setting(
    pg: &PgPool,
    key: &str,
) -> Result<Option<serde_json::Value>, sqlx::Error> {
    sqlx::query_scalar::<_, serde_json::Value>("select value from app_settings where key = $1")
        .bind(key)
        .fetch_optional(pg)
        .await
}

// ── The hot-settings serve window ────────────────────────────────────────────
//
// A few keys sit on the per-completion hot path (guardrails, budgets, the
// unmetered/agent-loop key lists) and are written ONLY through `set_setting`
// by their admin routes. For those, this 15s window takes the checkout off
// the hot path; `set_setting` drops the key so an in-process write lands on
// the very next read.
//
// LAW: OPT-IN PER KEY, by name, at the call site. app_settings has writers
// that go around `set_setting` (approvals, gaps, and secret_health's
// setting-leaf clear write raw UPDATEs), and a key one of those touches
// must NEVER read through this window — a blanket caching of `get_setting`
// would serve those keys stale. The writers that DO serve an opted-in key:
// `set_setting`, `set_setting_if_changed` and `update_setting_locked`, which
// drop the key themselves; secret_health's leaf clear, which can name any key
// and drops it through `forget_hot`; and secret rotation's re-seal, which
// drops nothing and needs nothing dropped — it rewrites a ciphertext to
// another ciphertext of the same plaintext, and the old one still opens for
// the 15s the window can serve it.

const HOT_TTL: Duration = Duration::from_secs(15);

fn hot_cache() -> &'static Mutex<HashMap<String, (Instant, serde_json::Value)>> {
    static C: OnceLock<Mutex<HashMap<String, (Instant, serde_json::Value)>>> = OnceLock::new();
    C.get_or_init(|| Mutex::new(HashMap::new()))
}

/// The hot-path read: the named key's 15s serve window. Only call for a key
/// whose every writer is `set_setting` (see the law above) — the fallback
/// is served and cached exactly like a stored value, so an absent key costs
/// one checkout per window, not per completion.
pub async fn get_setting_hot(
    pg: &PgPool,
    key: &str,
    fallback: serde_json::Value,
) -> serde_json::Value {
    {
        let c = hot_cache().lock().expect("hot settings cache");
        if let Some((at, hit)) = c.get(key)
            && at.elapsed() < HOT_TTL
        {
            return hit.clone();
        }
    }
    // The fallback resolves through the plain read: an absent key must not
    // cache the CALLER's fallback object forever — a later caller with a
    // different fallback still gets its own.
    let stored = get_setting(pg, key, serde_json::Value::Null).await;
    let v = if stored.is_null() { fallback } else { stored };
    hot_cache()
        .lock()
        .expect("hot settings cache")
        .insert(key.to_string(), (Instant::now(), v.clone()));
    v
}

pub async fn set_setting(
    pg: &PgPool,
    key: &str,
    value: &serde_json::Value,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "insert into app_settings (key, value) values ($1, $2) \
         on conflict (key) do update set value = excluded.value, updated_at = now()",
    )
    .bind(key)
    .bind(value)
    .execute(pg)
    .await
    .map(|_| ())?;
    // The write is visible in-process immediately — every hot key's writer
    // is this function (the law above), so one drop covers them all.
    hot_cache().lock().expect("hot settings cache").remove(key);
    Ok(())
}

/// Drop one key's serve window, for a writer that goes around the functions
/// here (secret_health's leaf clear): the next hot read goes to the row.
pub fn forget_hot(key: &str) {
    hot_cache().lock().expect("hot settings cache").remove(key);
}

/// WHY AN UPDATE THAT FAILED, kept apart: the fold refusing (its own sentence,
/// for the caller to answer with) is not the database failing.
#[derive(Debug)]
pub enum UpdateError {
    /// The fold said no; nothing was written.
    Refused(String),
    Db(sqlx::Error),
}

impl std::fmt::Display for UpdateError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            UpdateError::Refused(why) => f.write_str(why),
            UpdateError::Db(e) => write!(f, "{e}"),
        }
    }
}

impl From<sqlx::Error> for UpdateError {
    fn from(e: sqlx::Error) -> Self {
        UpdateError::Db(e)
    }
}

/// READ, FOLD AND WRITE ONE SETTING UNDER ITS ROW LOCK, so two edits made at
/// once (two tabs, a route and a background task) cannot each read the same
/// row and the second write lose the first. The row is created from `default`
/// when absent, locked `for update`, handed to `fold`, and written back with
/// whatever the fold left in it — all in one transaction. A fold that answers
/// `Err` writes nothing and its sentence comes back as `Refused`. The key's
/// hot window is dropped after the commit, like every writer here.
///
/// The pattern secret rotation already uses for the rows it re-seals; this is
/// the same thing for a caller that is not rotating.
pub async fn update_setting_locked<T>(
    pg: &PgPool,
    key: &str,
    default: serde_json::Value,
    fold: impl FnOnce(&mut serde_json::Value) -> Result<T, String>,
) -> Result<T, UpdateError> {
    let mut tx = pg.begin().await?;
    sqlx::query(
        "insert into app_settings (key, value) values ($1, $2) on conflict (key) do nothing",
    )
    .bind(key)
    .bind(&default)
    .execute(tx.as_mut())
    .await?;
    let mut value: serde_json::Value =
        sqlx::query_scalar("select value from app_settings where key = $1 for update")
            .bind(key)
            .fetch_one(tx.as_mut())
            .await?;
    let out = match fold(&mut value) {
        Ok(out) => out,
        Err(why) => {
            // Dropping the transaction rolls the default's insert back too.
            return Err(UpdateError::Refused(why));
        }
    };
    sqlx::query("update app_settings set value = $2, updated_at = now() where key = $1")
        .bind(key)
        .bind(&value)
        .execute(tx.as_mut())
        .await?;
    tx.commit().await?;
    forget_hot(key);
    Ok(out)
}

/// [`set_setting`] for a writer that saves the same value over and over (a
/// job's state, at the end of every pass): written only when it differs from
/// the stored one, as jsonb compares (key order never counts). An equal
/// value takes no row lock and no transaction id, so it commits nothing and
/// waits on no WAL flush; `updated_at` then keeps meaning "last changed".
/// True when it wrote. Not for an admin's save: `set_setting` bumps
/// `updated_at` on every save, and secret-health shows that as "set at".
pub async fn set_setting_if_changed(
    pg: &PgPool,
    key: &str,
    value: &serde_json::Value,
) -> Result<bool, sqlx::Error> {
    // A plain UPDATE whose WHERE fails takes no lock (an `ON CONFLICT ...
    // WHERE` would lock the row it skips); the INSERT runs only for a key
    // that is not there yet, and its ON CONFLICT covers a writer that
    // inserted the key in between.
    let wrote: i64 = sqlx::query_scalar(
        "with upd as ( \
           update app_settings set value = $2, updated_at = now() \
            where key = $1 and value is distinct from $2 \
           returning 1 \
         ), ins as ( \
           insert into app_settings (key, value) \
           select $1, $2 where not exists (select 1 from app_settings where key = $1) \
           on conflict (key) do update set value = excluded.value, updated_at = now() \
           returning 1 \
         ) \
         select (select count(*) from upd) + (select count(*) from ins)",
    )
    .bind(key)
    .bind(value)
    .fetch_one(pg)
    .await?;
    hot_cache().lock().expect("hot settings cache").remove(key);
    Ok(wrote > 0)
}

// ── The redacted view of a row that holds a sealed secret ────────────────────

/// A settings row as a CLIENT may see it: the row's own keys in their own
/// order, `keySealed` removed, and a derived `hasKey` appended last.
///
/// WHY IT LIVES HERE rather than beside either of its callers. Several
/// provider-config rows in this table follow one shape — an operator picks a
/// service, supplies a key, and the key is sealed into the row — and each of
/// them needs exactly this fold before the row reaches a panel. The reranker
/// grew it first and the decision-model port needed the same thing; a second
/// copy is how the two come to disagree about whether an explicit `null` key
/// counts as "a key is set" (it does not, and that is the whole reason `hasKey`
/// is derived from presence AND non-nullness rather than from presence alone).
///
/// A PASSTHROUGH, NOT A RESHAPE: the wire's key order is the jsonb row's order,
/// because the panels carry the row through verbatim rather than parsing it
/// onto a struct.
pub fn public_of(stored: serde_json::Value) -> serde_json::Value {
    let mut map = match stored {
        serde_json::Value::Object(m) => m,
        _ => serde_json::Map::new(),
    };
    let has_key = map.get("keySealed").is_some_and(|k| !k.is_null());
    map.remove("keySealed");
    map.insert("hasKey".into(), serde_json::json!(has_key));
    serde_json::Value::Object(map)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn the_public_view_drops_the_seal_keeps_the_rows_order_and_appends_haskey_last() {
        let pubv = public_of(json!({"provider": "x", "keySealed": "sealed", "model": "m"}));
        assert!(pubv.get("keySealed").is_none());
        let keys: Vec<&str> = pubv
            .as_object()
            .expect("an object")
            .keys()
            .map(|k| k.as_str())
            .collect();
        assert_eq!(keys, vec!["provider", "model", "hasKey"]);
        assert_eq!(pubv["hasKey"], json!(true));
    }

    #[test]
    fn an_explicit_null_seal_is_not_a_key_which_is_the_whole_reason_haskey_is_derived() {
        assert_eq!(
            public_of(json!({"keySealed": null}))["hasKey"],
            json!(false)
        );
        assert_eq!(public_of(json!({}))["hasKey"], json!(false));
    }

    #[test]
    fn a_non_object_row_folds_to_an_empty_one_rather_than_panicking() {
        assert_eq!(public_of(json!("corrupt")), json!({"hasKey": false}));
    }
}
