//! Cursor / Grok Build (the desktop app, renamed Grok Build on 2026-11-30).
//!
//! The desktop app's own sign-in, borrowed read-only from VS Code's global state database
//! `%APPDATA%\Cursor\User\globalStorage\state.vscdb` while it exists, else the renamed app's
//! `%APPDATA%\Grok Build\…` (see `codenotch_core::paths::cursor_user_data`; an explicit
//! profile path wins) (`ItemTable(key, value)`):
//! `cursorAuth/accessToken` + `cursorAuth/stripeMembershipAuthId` form the session cookie
//! `WorkosCursorSessionToken=<authId>::<token>`; `cursorAuth/stripeMembershipType` is the plan and
//! `cursorAuth/cachedEmail` the identity shown on the card. Re-read on every fetch (the editor
//! rotates the token). Since `cursor.storage.authTokenEncryptionAtRest`, the token is stored as
//! `cursor-safe-storage:v1:<base64>`: an Electron safeStorage value, decrypted in memory with the
//! key in Cursor's `Local State` (DPAPI, current user; see `codenotch_providers::safe_storage`).
//! `GET https://cursor.com/api/usage-summary` answers:
//! `{billingCycleStart, billingCycleEnd, membershipType, isUnlimited,
//!   individualUsage:{plan:{totalPercentUsed, apiPercentUsed}, onDemand:{enabled, used, limit}}}`.
//!
//! When the token is a Cursor JWT, the shared Grok Build reader (`codenotch_providers::
//! grok_build`) first asks whether the account is unified (one exchange and its cache serve the
//! Grok provider too). Unified → the weekly X Subscription pool, as the Grok account reads it.
//! Not unified, or the lookup failed → exactly the usage-summary path above.

use crate::i18n::tf;
use crate::util;
use codenotch_core::i18n::Lang;
use codenotch_core::model::{LimitWindow, Reading, ReadingStatus, WindowKind};
use codenotch_core::provider::{Env, FetchContext, LocalIdentity};
use codenotch_core::{Account, HttpRequest};
use codenotch_providers::grok_build::{self, Bridge, Credential, CursorJwt, Lookup};
use codenotch_providers::safe_storage::SafeStorage;
use serde_json::Value;
use std::path::{Path, PathBuf};

pub(crate) const ENDPOINT: &str = "https://cursor.com/api/usage-summary";
pub(crate) const NOTE_SIGN_IN: &str =
    "Sign in to Cursor / Grok Build (the desktop app) to see usage.";
pub(crate) const NOTE_REJECTED: &str = "Cursor session was rejected — sign in again in the editor";
pub(crate) const NOTE_RATE_LIMITED: &str = "Cursor is rate limiting; the last reading stands";
pub(crate) const NOTE_BAD_JSON: &str = "Cursor answered with unreadable JSON";
pub(crate) const NOTE_UNDECRYPTABLE: &str =
    "The saved Cursor / Grok Build session could not be decrypted — reopen the app, or sign in again";
/// Marker of a token Cursor encrypted at rest; the rest is a base64 Electron safeStorage value.
const ENCRYPTED_MARKER: &str = "cursor-safe-storage:";
const ENCRYPTED_V1: &str = "cursor-safe-storage:v1:";
pub(crate) const LABEL_ON_DEMAND: &str = "On demand";
// Templates translated at fetch time.
pub(crate) const TPL_UNLIMITED: &str = "Unlimited on the {plan} plan — nothing to meter";
pub(crate) const TPL_NOTHING: &str = "The {plan} plan has nothing for Cursor to meter yet";

/// A state database holding a stored session (`cursorAuth/accessToken`).
fn has_session(db: &Path) -> bool {
    util::open_sqlite_ro(db, "SELECT 1 FROM ItemTable LIMIT 1")
        .is_some_and(|c| item(&c, "cursorAuth/accessToken").is_some())
}

/// The default user-data folder: Cursor's, else Grok Build's (see
/// `codenotch_core::paths::cursor_user_data`).
fn default_user_data(env: &Env) -> PathBuf {
    codenotch_core::paths::cursor_user_data(&env.appdata, has_session)
}

/// The state database: the account's `profile_path` (the file itself, a folder holding it, or a
/// Cursor user-data folder), else the default location.
pub(crate) fn db_path(env: &Env, account: Option<&Account>) -> PathBuf {
    if let Some(p) = account
        .map(|a| a.profile_path.trim())
        .filter(|p| !p.is_empty())
    {
        let p = PathBuf::from(p);
        if p.is_file() {
            return p;
        }
        let direct = p.join("state.vscdb");
        if direct.is_file() {
            return direct;
        }
        return p.join("User").join("globalStorage").join("state.vscdb");
    }
    codenotch_core::paths::vscdb_in(&default_user_data(env))
}

struct Creds {
    /// Cookie forms to try, in order (see [`cookie_forms`]).
    cookies: Vec<String>,
    /// The token when it is a Cursor JWT (for the Grok Build lookup).
    jwt: Option<CursorJwt>,
    plan: Option<String>,
    email: Option<String>,
}

/// The session cookie in the form the reference uses (`<authId>::<token>`), then the form the
/// web dashboard sets: the bare user id (the auth id after its `provider|` prefix, e.g.
/// `google-oauth2|user_…`) and the separator URL-encoded.
fn cookie_forms(auth_id: &str, token: &str) -> Vec<String> {
    let mut v = vec![format!("WorkosCursorSessionToken={auth_id}::{token}")];
    let user = auth_id.rsplit('|').next().unwrap_or(auth_id);
    let alt = format!("WorkosCursorSessionToken={user}%3A%3A{token}");
    if !v.contains(&alt) {
        v.push(alt);
    }
    v
}

fn item(conn: &rusqlite::Connection, key: &str) -> Option<String> {
    use rusqlite::types::ValueRef;
    // VS Code stores values as TEXT, some builds as BLOB: accept both.
    conn.query_row("SELECT value FROM ItemTable WHERE key = ?1", [key], |r| {
        Ok(match r.get_ref(0)? {
            ValueRef::Text(t) | ValueRef::Blob(t) => String::from_utf8_lossy(t).into_owned(),
            _ => String::new(),
        })
    })
    .ok()
    .map(|s| s.trim().trim_matches('"').to_string())
    .filter(|s| !s.is_empty())
}

/// The `Local State` of the same profile (holds the safeStorage key): the user-data folder three
/// levels above `User\globalStorage\state.vscdb`, else the default user-data folder's.
fn local_state_path(env: &Env, db: &Path) -> PathBuf {
    db.ancestors()
        .nth(3)
        .map(|d| d.join("Local State"))
        .filter(|p| p.is_file())
        .unwrap_or_else(|| default_user_data(env).join("Local State"))
}

/// The usable token: a plain stored value as is, a `cursor-safe-storage:v1:` value decrypted.
/// `None` when it is encrypted and cannot be decrypted (unknown version, wrong key).
pub(crate) fn plain_token(
    stored: &str,
    key: impl FnOnce() -> Option<SafeStorage>,
) -> Option<String> {
    if let Some(b64) = stored.strip_prefix(ENCRYPTED_V1) {
        return key()?
            .decrypt_base64(b64.trim())
            .map(|t| t.trim().to_string())
            .filter(|t| !t.is_empty());
    }
    if stored.starts_with(ENCRYPTED_MARKER) {
        return None;
    }
    Some(stored.to_string())
}

enum CredsError {
    /// No database or no session in it.
    SignedOut,
    /// A session is stored but could not be decrypted.
    Undecryptable,
}

fn read_creds(env: &Env, path: &Path) -> Result<Creds, CredsError> {
    let conn = util::open_sqlite_ro(path, "SELECT 1 FROM ItemTable LIMIT 1")
        .ok_or(CredsError::SignedOut)?;
    let stored = item(&conn, "cursorAuth/accessToken").ok_or(CredsError::SignedOut)?;
    let auth_id = item(&conn, "cursorAuth/stripeMembershipAuthId").ok_or(CredsError::SignedOut)?;
    let token = plain_token(&stored, || {
        SafeStorage::from_local_state(&local_state_path(env, path))
    })
    .ok_or_else(|| {
        log::warn!("cursor: the stored session is encrypted and could not be decrypted");
        CredsError::Undecryptable
    })?;
    Ok(Creds {
        jwt: CursorJwt::parse(&token, true),
        cookies: cookie_forms(&auth_id, &token),
        plan: item(&conn, "cursorAuth/stripeMembershipType"),
        email: item(&conn, "cursorAuth/cachedEmail"),
    })
}

/// `pro` → "Pro", `free_trial` → "Free trial".
fn plan_label(p: &str) -> String {
    util::capitalize(&p.replace('_', " "))
}

/// The editor's cached e-mail and plan (`cursorAuth/cachedEmail`,
/// `cursorAuth/stripeMembershipType`), signed in or not. The token is never read.
pub(crate) fn local_identity(env: &Env, account: &Account) -> LocalIdentity {
    let Some(conn) = util::open_sqlite_ro(
        &db_path(env, Some(account)),
        "SELECT 1 FROM ItemTable LIMIT 1",
    ) else {
        return LocalIdentity::default();
    };
    LocalIdentity {
        identity: item(&conn, "cursorAuth/cachedEmail"),
        plan: item(&conn, "cursorAuth/stripeMembershipType").map(|p| plan_label(&p)),
    }
}

/// usage-summary → windows, or the reason there is nothing to meter (in `lang`).
pub(crate) fn parse_summary(v: &Value, lang: Lang) -> Result<Vec<LimitWindow>, String> {
    let resets_at = util::json_rfc3339(v.get("billingCycleEnd"));
    let len = util::span(util::json_rfc3339(v.get("billingCycleStart")), resets_at);
    let usage = v.get("individualUsage");
    let plan = usage.and_then(|u| u.get("plan"));
    let decorate = |mut w: LimitWindow| {
        w.resets_at = resets_at;
        w.window_seconds = len;
        w
    };
    let mut out = Vec::new();
    // The dashboard's "Included usage · N% used". 0 is a reading, not a gap.
    if let Some(total) = util::json_f64(plan.and_then(|p| p.get("totalPercentUsed"))) {
        out.push(decorate(
            LimitWindow::new("included", "Included usage", WindowKind::Monthly).used(total),
        ));
    }
    if let Some(api) =
        util::json_f64(plan.and_then(|p| p.get("apiPercentUsed"))).filter(|p| *p > 0.0)
    {
        out.push(decorate(
            LimitWindow::new("api", "API usage", WindowKind::Monthly).used(api),
        ));
    }
    if let Some(od) = usage.and_then(|u| u.get("onDemand")) {
        let enabled = od.get("enabled").and_then(Value::as_bool) == Some(true);
        let limit = util::json_f64(od.get("limit")).filter(|l| *l > 0.0);
        let used = util::json_f64(od.get("used"));
        if let (true, Some(limit), Some(used)) = (enabled, limit, used) {
            out.push(decorate(
                LimitWindow::new("on_demand", LABEL_ON_DEMAND, WindowKind::Monthly)
                    .used(used / limit * 100.0)
                    .detail(format!("${used:.2} of ${limit:.2}")),
            ));
        }
    }
    if !out.is_empty() {
        return Ok(out);
    }
    let membership = v
        .get("membershipType")
        .and_then(Value::as_str)
        .unwrap_or("this");
    let template = if v.get("isUnlimited").and_then(Value::as_bool) == Some(true) {
        TPL_UNLIMITED
    } else {
        TPL_NOTHING
    };
    Err(tf(lang, template, &[("plan", membership)]))
}

/// Cursor's or the renamed app's state database exists.
pub(crate) fn discover(env: &Env) -> bool {
    db_path(env, None).is_file()
}

pub(crate) fn fetch(account: &Account, ctx: &FetchContext) -> Reading {
    let path = db_path(&ctx.env, Some(account));
    if !path.is_file() {
        return Reading::not_installed(account, ctx.now);
    }
    let creds = match read_creds(&ctx.env, &path) {
        Ok(c) => c,
        Err(CredsError::SignedOut) => {
            return Reading::with_status(account, ctx.now, ReadingStatus::SignedOut, NOTE_SIGN_IN)
        }
        Err(CredsError::Undecryptable) => {
            return Reading::with_status(
                account,
                ctx.now,
                ReadingStatus::Error,
                NOTE_UNDECRYPTABLE,
            );
        }
    };
    let mut key = None;
    if let Some(jwt) = &creds.jwt {
        let bridge = grok_build::bridge();
        let lookup = bridge.read(&*ctx.http, jwt, ctx.now);
        let previous = ctx.previous.as_ref().filter(|p| p.account_id == account.id);
        let previous_key = previous.and_then(|p| p.pool_key.as_deref());
        let unified_key = jwt.unified_key();
        // Known to be unified: its last reading was this subject's weekly pool, or the shared
        // reader decided so. Then the monthly usage summary is never read in its place.
        let known_unified = bridge.known_unified(jwt)
            || (previous_key.is_some() && previous_key == unified_key.as_deref());
        match lookup {
            Lookup::Unified(pool) => {
                let mut r = grok_build::pool_reading(account, ctx.now, pool, ctx.settings.lang());
                r.identity.clone_from(&creds.email);
                return r;
            }
            // A legacy Cursor plan: the same pool as the Grok CLI's reading of it (case c).
            Lookup::NotUnified { .. } => key = jwt.plan_key(),
            other if known_unified => {
                let mut r = unified_failure(account, ctx, other, previous, unified_key.as_deref());
                r.identity.clone_from(&creds.email);
                return r;
            }
            // Lookup failed, not known to be unified: the usage summary, keeping this subject's
            // previous legacy-plan key (no flicker). Never a weekly-pool key on monthly windows.
            _ => {
                key = Bridge::own_key(jwt, previous_key)
                    .filter(|k| !codenotch_core::pool::is_unified(k));
            }
        }
    }
    let mut reading = usage_summary(account, ctx, creds);
    if reading
        .pool_key
        .as_deref()
        .is_none_or(codenotch_core::pool::is_unified)
    {
        reading.pool_key = key;
    }
    reading
}

/// A failed lookup for an account known to be unified: the previous weekly-pool reading carried
/// over with the matching status (no usage summary in its place), key kept.
fn unified_failure(
    account: &Account,
    ctx: &FetchContext,
    lookup: Lookup,
    previous: Option<&Reading>,
    unified_key: Option<&str>,
) -> Reading {
    // Only a reading of this weekly pool is carried (never monthly windows).
    let carried = previous.filter(|p| {
        p.pool_key.as_deref() == unified_key && !p.windows.is_empty() && p.shows_figures()
    });
    let carry = |status: ReadingStatus, note: &str, error: Option<String>| {
        let mut r = match carried {
            Some(p) => {
                let mut r = p.clone();
                r.account_id = account.id.clone();
                r
            }
            None => Reading::new(account, ctx.now),
        };
        r.status = status;
        r.note = Some(note.to_string());
        r.error = error;
        r
    };
    let mut r = match lookup {
        Lookup::Rejected => {
            Reading::with_status(account, ctx.now, ReadingStatus::SignedOut, NOTE_REJECTED)
        }
        Lookup::SignInAgain => {
            Reading::with_status(account, ctx.now, ReadingStatus::SignedOut, NOTE_SIGN_IN)
        }
        Lookup::RateLimited { until } => carry(
            ReadingStatus::RateLimited { until: Some(until) },
            NOTE_RATE_LIMITED,
            Some("HTTP 429".into()),
        ),
        Lookup::Failed(m) => {
            let m = util::short(&m);
            let status = if carried.is_some() {
                ReadingStatus::Stale
            } else {
                ReadingStatus::Error
            };
            carry(status, &m, Some(m.clone()))
        }
        Lookup::Unified(_) | Lookup::NotUnified { .. } => unreachable!("handled by fetch"),
    };
    r.pool_key = unified_key.map(str::to_string);
    r
}

/// `GET https://cursor.com/api/usage-summary` with the session cookie (both forms).
fn usage_summary(account: &Account, ctx: &FetchContext, creds: Creds) -> Reading {
    let mut resp = None;
    for cookie in &creds.cookies {
        let req = HttpRequest::get(ENDPOINT)
            .header("Accept", "application/json")
            .timeout(util::HTTP_TIMEOUT);
        match grok_build::send(&*ctx.http, Credential::CursorCookie(cookie), req) {
            // A rejected cookie form: try the next one.
            Ok(r) if matches!(r.status, 401 | 403) => resp = Some(r),
            Ok(r) => {
                resp = Some(r);
                break;
            }
            Err(e) => return util::failed(account, ctx, &e.to_string()),
        }
    }
    let Some(resp) = resp else {
        return Reading::with_status(account, ctx.now, ReadingStatus::SignedOut, NOTE_SIGN_IN);
    };
    match resp.status {
        401 | 403 => {
            return Reading::with_status(account, ctx.now, ReadingStatus::SignedOut, NOTE_REJECTED)
        }
        429 => {
            let wait = util::retry_after(&resp, ctx.now).unwrap_or(300).max(60);
            return util::rate_limited(account, ctx, wait, 1, NOTE_RATE_LIMITED);
        }
        s if !resp.is_success() => return util::failed(account, ctx, &format!("HTTP {s}")),
        _ => {}
    }
    let Ok(v) = resp.json::<Value>() else {
        return util::failed(account, ctx, NOTE_BAD_JSON);
    };
    let plan = v
        .get("membershipType")
        .and_then(Value::as_str)
        .map(str::to_string)
        .or(creds.plan)
        .map(|p| plan_label(&p));
    let mut reading = match parse_summary(&v, ctx.settings.lang()) {
        Ok(windows) => {
            let mut r = Reading::fresh(account, ctx.now, windows);
            r.note = Some(match &plan {
                Some(p) => format!("{p} · via Cursor"),
                None => "via Cursor".into(),
            });
            r
        }
        Err(note) => Reading::with_status(account, ctx.now, ReadingStatus::Empty, note),
    };
    reading.plan = plan;
    reading.identity = creds.email;
    reading
}

#[cfg(test)]
mod tests {
    use super::*;
    use codenotch_core::model::ProviderKind;
    use codenotch_core::FakeHttp;
    use serde_json::json;
    use std::sync::Arc;

    fn make_db(env: &Env, rows: &[(&str, &str)]) {
        let p = db_path(env, None);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        let c = rusqlite::Connection::open(&p).unwrap();
        c.execute_batch("CREATE TABLE IF NOT EXISTS ItemTable (key TEXT UNIQUE ON CONFLICT REPLACE, value BLOB)").unwrap();
        for (k, v) in rows {
            c.execute("INSERT INTO ItemTable VALUES (?1, ?2)", [k, v])
                .unwrap();
        }
    }

    #[test]
    fn plain_and_encrypted_tokens() {
        use codenotch_providers::safe_storage::base64_encode;
        let key = || Some(SafeStorage::from_key([4u8; 32]));
        assert_eq!(
            plain_token("plain-jwt", || None).as_deref(),
            Some("plain-jwt")
        );
        let blob = SafeStorage::from_key([4u8; 32]).encrypt_for_test(b"the-jwt", [6u8; 12]);
        let stored = format!("cursor-safe-storage:v1:{}", base64_encode(&blob));
        assert_eq!(plain_token(&stored, key).as_deref(), Some("the-jwt"));
        assert_eq!(plain_token(&stored, || None), None, "no key, no token");
        assert_eq!(
            plain_token(&stored, || Some(SafeStorage::from_key([1u8; 32]))),
            None,
            "wrong key"
        );
        assert_eq!(
            plain_token("cursor-safe-storage:v2:abcd", key),
            None,
            "unknown format is never sent as a token"
        );
    }

    #[test]
    fn fetch_decrypts_a_session_encrypted_at_rest() {
        use codenotch_providers::safe_storage::base64_encode;
        let dir = tempfile::tempdir().unwrap();
        let env = Env::for_test(dir.path());
        let account = Account::new(ProviderKind::Cursor, "Cursor");
        let key = SafeStorage::from_key([2u8; 32]);
        let local_state = env.appdata.join("Cursor").join("Local State");
        std::fs::create_dir_all(local_state.parent().unwrap()).unwrap();
        std::fs::write(&local_state, key.local_state_for_test()).unwrap();
        let blob = key.encrypt_for_test(b"jwt-value", [9u8; 12]);
        let stored = format!("cursor-safe-storage:v1:{}", base64_encode(&blob));
        make_db(
            &env,
            &[
                ("cursorAuth/accessToken", stored.as_str()),
                ("cursorAuth/stripeMembershipAuthId", "google-oauth2|user_01"),
            ],
        );
        let http = Arc::new(FakeHttp::new().on(
            ENDPOINT,
            200,
            r#"{"membershipType":"ultra","individualUsage":{"plan":{"totalPercentUsed":75}}}"#,
        ));
        let r = fetch(&account, &FetchContext::new(1, http.clone(), env.clone()));
        assert_eq!(r.status, ReadingStatus::Fresh);
        assert_eq!(r.headline_percent(), Some(75.0));
        assert_eq!(
            http.requests()[0].header_value("cookie"),
            Some("WorkosCursorSessionToken=google-oauth2|user_01::jwt-value")
        );
        // A key that does not open it: an error, and nothing is sent.
        std::fs::write(
            &local_state,
            SafeStorage::from_key([3u8; 32]).local_state_for_test(),
        )
        .unwrap();
        let http = Arc::new(FakeHttp::new());
        let r = fetch(&account, &FetchContext::new(1, http.clone(), env));
        assert_eq!(r.status, ReadingStatus::Error);
        assert_eq!(r.note.as_deref(), Some(NOTE_UNDECRYPTABLE));
        assert!(http.requests().is_empty());
    }

    #[test]
    fn local_identity_reads_plan_and_email_without_a_token() {
        let dir = tempfile::tempdir().unwrap();
        let env = Env::for_test(dir.path());
        let account = Account::new(ProviderKind::Cursor, "Cursor");
        assert_eq!(local_identity(&env, &account), LocalIdentity::default());
        make_db(
            &env,
            &[
                ("cursorAuth/cachedEmail", "me@example.com"),
                ("cursorAuth/stripeMembershipType", "ultra"),
                ("cursorAuth/stripeSubscriptionStatus", "active"),
            ],
        );
        let local = local_identity(&env, &account);
        assert_eq!(local.identity.as_deref(), Some("me@example.com"));
        assert_eq!(local.plan.as_deref(), Some("Ultra"));
        assert_eq!(plan_label("free_trial"), "Free trial");
    }

    #[test]
    fn summary_windows_share_the_billing_cycle() {
        let ws = parse_summary(&json!({
            "billingCycleStart": "2024-02-24T03:32:15.933Z", "billingCycleEnd": "2024-03-24T04:32:15.933+01:00",
            "individualUsage": {"plan": {"totalPercentUsed": 10, "apiPercentUsed": 20},
                "onDemand": {"enabled": true, "used": 5, "limit": 10}}
        }), Lang::En)
        .unwrap();
        assert_eq!(
            ws.iter().map(|w| w.id.as_str()).collect::<Vec<_>>(),
            ["included", "api", "on_demand"]
        );
        assert!(ws.iter().all(|w| w.window_seconds == Some(29 * 86_400)));
        assert_eq!(ws[0].used_percent, Some(10.0));
        assert_eq!(ws[2].used_percent, Some(50.0));
        assert_eq!(ws[0].resets_at, util::rfc3339_secs("2024-03-24T03:32:15Z"));
    }

    #[test]
    fn zero_is_a_reading_and_missing_is_nothing() {
        let ws = parse_summary(
            &json!({"individualUsage": {"plan": {"totalPercentUsed": 0, "apiPercentUsed": 0}}}),
            Lang::En,
        )
        .unwrap();
        assert_eq!(ws.len(), 1);
        assert_eq!(ws[0].used_percent, Some(0.0));
        assert_eq!(ws[0].window_seconds, None);
        let disabled = parse_summary(
            &json!({"individualUsage": {"plan": {"totalPercentUsed": 3},
            "onDemand": {"enabled": false, "used": 5, "limit": 10}}}),
            Lang::En,
        )
        .unwrap();
        assert_eq!(disabled.len(), 1);
        let err = parse_summary(
            &json!({"membershipType": "enterprise", "isUnlimited": true}),
            Lang::En,
        )
        .unwrap_err();
        assert_eq!(err, "Unlimited on the enterprise plan — nothing to meter");
        assert!(parse_summary(&json!({}), Lang::En)
            .unwrap_err()
            .contains("nothing for Cursor to meter"));
        let err = parse_summary(
            &json!({"membershipType": "enterprise", "isUnlimited": true}),
            Lang::Fr,
        )
        .unwrap_err();
        assert_eq!(err, "Illimité avec l'offre enterprise — rien à mesurer");
    }

    #[test]
    fn french_plan_note_at_fetch_time_and_fixed_note_at_display_time() {
        use codenotch_core::i18n::tr_in;
        let dir = tempfile::tempdir().unwrap();
        let env = Env::for_test(dir.path());
        let account = Account::new(ProviderKind::Cursor, "Cursor");
        make_db(
            &env,
            &[
                ("cursorAuth/accessToken", "tok"),
                ("cursorAuth/stripeMembershipAuthId", "auth"),
            ],
        );
        let http = Arc::new(FakeHttp::new().on(ENDPOINT, 200, r#"{"membershipType":"free"}"#));
        let mut ctx = FetchContext::new(1, http, env.clone());
        ctx.settings.language = "fr".into();
        let r = fetch(&account, &ctx);
        assert_eq!(r.status, ReadingStatus::Empty);
        assert_eq!(
            r.note.as_deref(),
            Some("L'offre free n'a encore rien que Cursor puisse mesurer")
        );
        // A fixed note stays English in the reading; the UI translates it with the table.
        let http = Arc::new(FakeHttp::new().on(ENDPOINT, 401, ""));
        let mut ctx = FetchContext::new(1, http, env);
        ctx.settings.language = "fr".into();
        let note = fetch(&account, &ctx).note.unwrap();
        assert_eq!(note, NOTE_REJECTED);
        assert_eq!(
            tr_in(Lang::Fr, &note, crate::FR),
            "Session Cursor refusée — reconnectez-vous dans l'éditeur"
        );
    }

    #[test]
    fn fetch_reads_the_editor_session_and_parses() {
        let dir = tempfile::tempdir().unwrap();
        let env = Env::for_test(dir.path());
        let account = Account::new(ProviderKind::Cursor, "Cursor");
        let http = Arc::new(FakeHttp::new());
        let ctx = FetchContext::new(1_000, http.clone(), env.clone());
        assert_eq!(fetch(&account, &ctx).status, ReadingStatus::NotInstalled);
        assert!(!discover(&env));

        make_db(&env, &[("cursorAuth/cachedEmail", "me@example.com")]);
        assert!(discover(&env));
        assert_eq!(fetch(&account, &ctx).status, ReadingStatus::SignedOut);

        make_db(
            &env,
            &[
                ("cursorAuth/accessToken", "tok"),
                ("cursorAuth/stripeMembershipAuthId", "auth"),
                ("cursorAuth/stripeMembershipType", "pro"),
            ],
        );
        let http = Arc::new(FakeHttp::new().on(
            ENDPOINT,
            200,
            r#"{"membershipType":"pro","individualUsage":{"plan":{"totalPercentUsed":42.5}}}"#,
        ));
        let ctx = FetchContext::new(1_000, http.clone(), env.clone());
        let r = fetch(&account, &ctx);
        assert_eq!(r.status, ReadingStatus::Fresh);
        assert_eq!(r.headline_percent(), Some(42.5));
        assert_eq!(r.plan.as_deref(), Some("Pro"));
        assert_eq!(r.identity.as_deref(), Some("me@example.com"));
        let req = &http.requests()[0];
        assert_eq!(
            req.header_value("cookie"),
            Some("WorkosCursorSessionToken=auth::tok")
        );
        assert!(!format!("{r:?}").contains("tok"), "no token in the reading");

        let http = Arc::new(FakeHttp::new().on(ENDPOINT, 401, ""));
        assert_eq!(
            fetch(&account, &FetchContext::new(1, http.clone(), env.clone())).status,
            ReadingStatus::SignedOut
        );
        assert_eq!(
            http.requests().len(),
            2,
            "both cookie forms are tried before giving up"
        );
        assert_eq!(
            http.requests()[1].header_value("cookie"),
            Some("WorkosCursorSessionToken=auth%3A%3Atok")
        );
        assert_eq!(
            cookie_forms("google-oauth2|user_01", "t"),
            [
                "WorkosCursorSessionToken=google-oauth2|user_01::t",
                "WorkosCursorSessionToken=user_01%3A%3At"
            ]
        );
        let http = Arc::new(FakeHttp::new().on(ENDPOINT, 200, r#"{"membershipType":"free"}"#));
        assert_eq!(
            fetch(&account, &FetchContext::new(1, http, env.clone())).status,
            ReadingStatus::Empty
        );
        let http = Arc::new(FakeHttp::new().on(ENDPOINT, 500, ""));
        let mut ctx = FetchContext::new(2_000, http, env);
        ctx.previous = Some(r);
        let stale = fetch(&account, &ctx);
        assert_eq!(stale.status, ReadingStatus::Stale);
        assert_eq!(stale.fetched_at, 1_000);
    }
}

#[cfg(test)]
mod grok_build_tests {
    //! The renamed app's folder and the unified pool read through the desktop app's session.
    use super::*;
    use codenotch_core::http::{HttpClient, HttpError, HttpResponse};
    use codenotch_core::model::ProviderKind;
    use codenotch_core::provider::Provider;
    use codenotch_providers::grok_build::{PLAN_INFO_URL, XAI_TOKEN_URL};
    use codenotch_providers::GROK_BILLING_URL;
    use serde_json::json;
    use std::sync::{Arc, Mutex};

    const NOW: i64 = 1_798_000_000;

    fn b64url(bytes: &[u8]) -> String {
        const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
        let mut out = String::new();
        for chunk in bytes.chunks(3) {
            let b = [
                chunk[0],
                *chunk.get(1).unwrap_or(&0),
                *chunk.get(2).unwrap_or(&0),
            ];
            let n = ((b[0] as u32) << 16) | ((b[1] as u32) << 8) | b[2] as u32;
            for i in 0..=chunk.len() {
                out.push(T[((n >> (18 - 6 * i)) & 63) as usize] as char);
            }
        }
        out
    }

    /// A made-up Cursor JWT for `sub`.
    fn cursor_jwt(sub: &str) -> String {
        let payload =
            json!({"sub": format!("auth0|{sub}"), "iss": "https://authentication.cursor.sh"});
        format!(
            "{}.{}.c2ln",
            b64url(br#"{"alg":"HS256"}"#),
            b64url(payload.to_string().as_bytes())
        )
    }

    /// Answers by URL prefix (first match), records requests.
    struct Http {
        routes: Vec<(&'static str, u16, &'static str)>,
        log: Mutex<Vec<HttpRequest>>,
    }

    impl Http {
        fn new(routes: Vec<(&'static str, u16, &'static str)>) -> Arc<Self> {
            Arc::new(Self {
                routes,
                log: Mutex::new(Vec::new()),
            })
        }
        fn count(&self, prefix: &str) -> usize {
            self.log
                .lock()
                .unwrap()
                .iter()
                .filter(|r| r.url.starts_with(prefix))
                .count()
        }
    }

    impl HttpClient for Http {
        fn send(&self, request: &HttpRequest) -> Result<HttpResponse, HttpError> {
            self.log.lock().unwrap().push(request.clone());
            self.routes
                .iter()
                .find(|(p, _, _)| request.url.starts_with(p))
                .map(|(_, s, b)| HttpResponse::new(*s, b.as_bytes().to_vec()))
                .ok_or_else(|| HttpError::Connect("no route".into()))
        }
    }

    const PLAN_MERGED: &str = r#"{"isMerged":true,"planInfo":{"planName":"super"}}"#;
    const PLAN_LEGACY: &str = r#"{"planInfo":{"planName":"pro"}}"#;
    const TOKEN: &str =
        r#"{"outcome":"token","accessToken":"xai-minted-s3cret","expiresInSeconds":21600}"#;
    const BROWSER: &str = r#"{"outcome":"use_browser_sign_in"}"#;
    const POOL: &str = r#"{"config":{"currentPeriod":{"type":"USAGE_PERIOD_TYPE_WEEKLY","end":"2026-12-28T00:00:00Z"},
        "creditUsagePercent":44,"isUnifiedBillingUser":true}}"#;
    const SUMMARY: &str =
        r#"{"membershipType":"pro","individualUsage":{"plan":{"totalPercentUsed":12}}}"#;

    fn unified_routes() -> Vec<(&'static str, u16, &'static str)> {
        vec![
            (PLAN_INFO_URL, 200, PLAN_MERGED),
            (XAI_TOKEN_URL, 200, TOKEN),
            (GROK_BILLING_URL, 200, POOL),
            (ENDPOINT, 200, SUMMARY),
        ]
    }

    fn make_db_in(dir: &Path, rows: &[(&str, &str)]) {
        let p = codenotch_core::paths::vscdb_in(dir);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        let c = rusqlite::Connection::open(&p).unwrap();
        c.execute_batch("CREATE TABLE IF NOT EXISTS ItemTable (key TEXT UNIQUE ON CONFLICT REPLACE, value BLOB)").unwrap();
        for (k, v) in rows {
            c.execute("INSERT INTO ItemTable VALUES (?1, ?2)", [k, v])
                .unwrap();
        }
    }

    fn session(token: &str) -> Vec<(&'static str, String)> {
        vec![
            ("cursorAuth/accessToken", token.to_string()),
            (
                "cursorAuth/stripeMembershipAuthId",
                "auth0|user".to_string(),
            ),
            ("cursorAuth/cachedEmail", "me@example.test".to_string()),
        ]
    }

    fn rows<'a>(v: &'a [(&'static str, String)]) -> Vec<(&'static str, &'a str)> {
        v.iter().map(|(k, s)| (*k, s.as_str())).collect()
    }

    fn account() -> Account {
        let mut a = Account::new(ProviderKind::Cursor, "Cursor");
        a.id = "cursor-1".into();
        a
    }

    #[test]
    fn folder_choice_follows_the_renamed_app() {
        let dir = tempfile::tempdir().unwrap();
        let env = Env::for_test(dir.path());
        let cursor = env.appdata.join("Cursor");
        let grok = env.appdata.join("Grok Build");
        assert!(!discover(&env));
        make_db_in(&grok, &rows(&session("tok-g")));
        assert!(discover(&env), "the renamed app's folder is found");
        assert_eq!(db_path(&env, None), codenotch_core::paths::vscdb_in(&grok));
        // Both: Cursor's while it holds a session; Grok Build's when it does not.
        make_db_in(&cursor, &[("cursorAuth/cachedEmail", "old@example.test")]);
        assert_eq!(db_path(&env, None), codenotch_core::paths::vscdb_in(&grok));
        make_db_in(&cursor, &rows(&session("tok-c")));
        assert_eq!(
            db_path(&env, None),
            codenotch_core::paths::vscdb_in(&cursor)
        );
        let http = Http::new(vec![(ENDPOINT, 200, SUMMARY)]);
        let r = fetch(
            &account(),
            &FetchContext::new(NOW, http.clone(), env.clone()),
        );
        assert_eq!(r.status, ReadingStatus::Fresh);
        assert_eq!(
            http.log.lock().unwrap()[0].header_value("cookie"),
            Some("WorkosCursorSessionToken=auth0|user::tok-c")
        );
        // An explicit profile path still wins.
        let mut a = account();
        a.profile_path = grok.to_string_lossy().into_owned();
        assert_eq!(
            db_path(&env, Some(&a)),
            codenotch_core::paths::vscdb_in(&grok)
        );
        let http = Http::new(vec![(ENDPOINT, 200, SUMMARY)]);
        fetch(&a, &FetchContext::new(NOW, http.clone(), env));
        assert_eq!(
            http.log.lock().unwrap()[0].header_value("cookie"),
            Some("WorkosCursorSessionToken=auth0|user::tok-g")
        );
    }

    #[test]
    fn encrypted_token_in_the_new_folder() {
        use codenotch_providers::safe_storage::base64_encode;
        let dir = tempfile::tempdir().unwrap();
        let env = Env::for_test(dir.path());
        let grok = env.appdata.join("Grok Build");
        let key = SafeStorage::from_key([5u8; 32]);
        std::fs::create_dir_all(&grok).unwrap();
        std::fs::write(grok.join("Local State"), key.local_state_for_test()).unwrap();
        let blob = key.encrypt_for_test(b"jwt-in-grok-build", [7u8; 12]);
        let stored = format!("cursor-safe-storage:v1:{}", base64_encode(&blob));
        make_db_in(
            &grok,
            &[
                ("cursorAuth/accessToken", stored.as_str()),
                ("cursorAuth/stripeMembershipAuthId", "auth0|user_02"),
            ],
        );
        let http = Http::new(vec![(ENDPOINT, 200, SUMMARY)]);
        let r = fetch(&account(), &FetchContext::new(NOW, http.clone(), env));
        assert_eq!(r.status, ReadingStatus::Fresh);
        assert_eq!(
            http.log.lock().unwrap()[0].header_value("cookie"),
            Some("WorkosCursorSessionToken=auth0|user_02::jwt-in-grok-build")
        );
    }

    #[test]
    fn unified_account_reads_the_weekly_pool_with_the_grok_key() {
        let dir = tempfile::tempdir().unwrap();
        let env = Env::for_test(dir.path());
        let token = cursor_jwt("user_cursor_unified");
        make_db_in(&env.appdata.join("Grok Build"), &rows(&session(&token)));
        let http = Http::new(unified_routes());
        let r = fetch(&account(), &FetchContext::new(NOW, http.clone(), env));
        assert_eq!(r.status, ReadingStatus::Fresh);
        assert_eq!(r.headline().map(|w| w.id.as_str()), Some("credits"));
        assert_eq!(r.headline_percent(), Some(44.0));
        assert_eq!(r.plan.as_deref(), Some("Super"));
        assert_eq!(r.identity.as_deref(), Some("me@example.test"));
        let grok_key = CursorJwt::parse(&token, true).unwrap().unified_key();
        assert_eq!(r.pool_key, grok_key);
        assert_eq!(http.count(ENDPOINT), 0, "no usage summary");
        assert!(!format!("{r:?}").contains("s3cret") && !format!("{r:?}").contains(&token));
    }

    #[test]
    fn not_unified_or_failed_lookup_uses_the_usage_summary() {
        let dir = tempfile::tempdir().unwrap();
        let env = Env::for_test(dir.path());
        let token = cursor_jwt("user_cursor_legacy");
        make_db_in(&env.appdata.join("Cursor"), &rows(&session(&token)));
        let jwt = CursorJwt::parse(&token, true).unwrap();
        let http = Http::new(vec![
            (PLAN_INFO_URL, 200, PLAN_LEGACY),
            (XAI_TOKEN_URL, 200, BROWSER),
            (ENDPOINT, 200, SUMMARY),
        ]);
        let r = fetch(
            &account(),
            &FetchContext::new(NOW, http.clone(), env.clone()),
        );
        assert_eq!(
            (r.status.clone(), r.headline_percent()),
            (ReadingStatus::Fresh, Some(12.0))
        );
        assert_eq!(r.plan.as_deref(), Some("Pro"));
        assert_eq!(
            r.pool_key,
            jwt.plan_key(),
            "legacy plan: same key as the CLI's case (c)"
        );
        assert_eq!(http.count(ENDPOINT), 1);

        // Lookup failed, not known to be unified: usage summary, keeping the subject's previous
        // legacy-plan key; a weekly-pool key (own or foreign) never goes on monthly windows.
        let token = cursor_jwt("user_cursor_fail");
        make_db_in(&env.appdata.join("Cursor"), &rows(&session(&token)));
        let jwt = CursorJwt::parse(&token, true).unwrap();
        let http = Http::new(vec![
            (PLAN_INFO_URL, 500, ""),
            (XAI_TOKEN_URL, 500, ""),
            (ENDPOINT, 200, SUMMARY),
        ]);
        let mut prev = Reading::new(&account(), NOW - 300);
        prev.pool_key = jwt.plan_key();
        let mut ctx = FetchContext::new(NOW, http.clone(), env.clone());
        ctx.previous = Some(prev.clone());
        let r = fetch(&account(), &ctx);
        assert_eq!(r.status, ReadingStatus::Fresh);
        assert_eq!(r.pool_key, jwt.plan_key());
        prev.pool_key = Some("xs-0000000000000000".into());
        ctx.previous = Some(prev);
        assert_eq!(fetch(&account(), &ctx).pool_key, None);
    }

    /// A usage summary answering 0 %: must never be read or shown for a unified account.
    const SUMMARY_ZERO: &str =
        r#"{"membershipType":"pro","individualUsage":{"plan":{"totalPercentUsed":0}}}"#;

    /// A unified reading at NOW, then a fetch 30 000 s later (token and plan info expired).
    fn unified_then(
        sub: &str,
        routes: Vec<(&'static str, u16, &'static str)>,
    ) -> (Reading, Reading, Arc<Http>) {
        let dir = tempfile::tempdir().unwrap();
        let env = Env::for_test(dir.path());
        let token = cursor_jwt(sub);
        make_db_in(&env.appdata.join("Cursor"), &rows(&session(&token)));
        let first = fetch(
            &account(),
            &FetchContext::new(NOW, Http::new(unified_routes()), env.clone()),
        );
        assert_eq!(first.status, ReadingStatus::Fresh);
        let http = Http::new(routes);
        let mut ctx = FetchContext::new(NOW + 30_000, http.clone(), env);
        ctx.previous = Some(first.clone());
        let r = fetch(&account(), &ctx);
        (first, r, http)
    }

    #[test]
    fn a_unified_account_never_shows_the_monthly_summary_after_a_failed_lookup() {
        // 500 everywhere: the weekly reading carried over, stale.
        let (first, r, http) = unified_then(
            "user_known_unified_500",
            vec![
                (PLAN_INFO_URL, 500, ""),
                (XAI_TOKEN_URL, 500, ""),
                (ENDPOINT, 200, SUMMARY_ZERO),
            ],
        );
        assert_eq!(http.count(ENDPOINT), 0, "usage summary never asked");
        assert_eq!(r.status, ReadingStatus::Stale);
        assert_eq!(r.headline_percent(), Some(44.0));
        assert_eq!((r.fetched_at, &r.pool_key), (NOW, &first.pool_key));
        assert!(
            !codenotch_core::pool::is_good(Some(&r)),
            "a failing reading is not good"
        );
        // 429 on the exchange: rate limited, the weekly reading kept.
        let (first, r, http) = unified_then(
            "user_known_unified_429",
            vec![
                (PLAN_INFO_URL, 200, PLAN_MERGED),
                (XAI_TOKEN_URL, 429, ""),
                (ENDPOINT, 200, SUMMARY_ZERO),
            ],
        );
        assert_eq!(http.count(ENDPOINT), 0);
        assert!(matches!(
            r.status,
            ReadingStatus::RateLimited { until: Some(_) }
        ));
        assert_eq!(r.headline_percent(), Some(44.0));
        assert_eq!(r.pool_key, first.pool_key);
        // Refused: signed out with the rejection note, no monthly figure.
        let (first, r, http) = unified_then(
            "user_known_unified_401",
            vec![(PLAN_INFO_URL, 401, ""), (ENDPOINT, 200, SUMMARY_ZERO)],
        );
        assert_eq!(http.count(ENDPOINT), 0);
        assert_eq!(r.status, ReadingStatus::SignedOut);
        assert_eq!(r.note.as_deref(), Some(NOTE_REJECTED));
        assert_eq!(r.headline_percent(), None);
        assert_eq!(r.pool_key, first.pool_key);
        // Sign in again in the browser: signed out, no monthly figure.
        let (_, r, http) = unified_then(
            "user_known_unified_browser",
            vec![
                (PLAN_INFO_URL, 200, PLAN_MERGED),
                (XAI_TOKEN_URL, 200, BROWSER),
                (ENDPOINT, 200, SUMMARY_ZERO),
            ],
        );
        assert_eq!(http.count(ENDPOINT), 0);
        assert_eq!(r.status, ReadingStatus::SignedOut);
    }

    #[test]
    fn known_unified_after_a_restart_from_the_saved_key() {
        // A fresh process (subject unknown to the shared reader) with the saved weekly reading.
        let dir = tempfile::tempdir().unwrap();
        let env = Env::for_test(dir.path());
        let token = cursor_jwt("user_restart_unified");
        make_db_in(&env.appdata.join("Cursor"), &rows(&session(&token)));
        let jwt = CursorJwt::parse(&token, true).unwrap();
        let mut prev = Reading::fresh(
            &account(),
            NOW - 300,
            vec![LimitWindow::new("credits", "Weekly limit", WindowKind::Weekly).used(30.0)],
        );
        prev.pool_key = jwt.unified_key();
        prev.headline_window = Some("credits".into());
        prev.status = ReadingStatus::Stale;
        let http = Http::new(vec![
            (PLAN_INFO_URL, 500, ""),
            (XAI_TOKEN_URL, 500, ""),
            (ENDPOINT, 200, SUMMARY_ZERO),
        ]);
        let mut ctx = FetchContext::new(NOW, http.clone(), env);
        ctx.previous = Some(prev);
        let r = fetch(&account(), &ctx);
        assert_eq!(http.count(ENDPOINT), 0);
        assert_eq!(r.headline_percent(), Some(30.0));
        assert_eq!(r.pool_key, jwt.unified_key());
    }

    #[test]
    fn one_token_exchange_serves_both_providers() {
        let dir = tempfile::tempdir().unwrap();
        let env = Env::for_test(dir.path()).with_var("CODENOTCH_NO_SPAWN", "1");
        let token = cursor_jwt("user_shared_exchange");
        make_db_in(&env.appdata.join("Cursor"), &rows(&session(&token)));
        let auth = env.home_path(".grok/auth.json");
        std::fs::create_dir_all(auth.parent().unwrap()).unwrap();
        std::fs::write(
            &auth,
            json!({"cursor::session": {"key": token}}).to_string(),
        )
        .unwrap();
        let http = Http::new(unified_routes());
        let grok = codenotch_providers::GrokProvider.fetch(
            &Account::new(ProviderKind::Grok, "Grok"),
            &FetchContext::new(NOW, http.clone(), env.clone()),
        );
        let cursor = fetch(&account(), &FetchContext::new(NOW + 5, http.clone(), env));
        assert_eq!(grok.pool_key, cursor.pool_key);
        assert!(grok.pool_key.is_some());
        assert_eq!(http.count(XAI_TOKEN_URL), 1, "one exchange for both");
        assert_eq!(
            http.count(GROK_BILLING_URL),
            1,
            "one billing answer for both"
        );
        assert_eq!(http.count(PLAN_INFO_URL), 1);
    }

    #[test]
    fn a_plain_token_never_goes_to_cursor_api() {
        let dir = tempfile::tempdir().unwrap();
        let env = Env::for_test(dir.path());
        make_db_in(&env.appdata.join("Cursor"), &rows(&session("opaque-token")));
        let http = Http::new(unified_routes());
        let r = fetch(&account(), &FetchContext::new(NOW, http.clone(), env));
        assert_eq!(r.pool_key, None);
        assert_eq!(http.count("https://api2.cursor.sh"), 0);
        assert_eq!(http.count(ENDPOINT), 1);
    }
}
