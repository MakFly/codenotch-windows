//! Grok Build: reading a Cursor session, shared by the Grok provider (Grok Build CLI 2.x writes
//! `"cursor::session": {"key": "<Cursor JWT>"}` in `~\.grok\auth.json`) and the Cursor provider
//! (the desktop app's own sign-in, now under the Grok Build name).
//!
//! Since 2026-11-30 an account on the new X Subscription has ONE weekly usage pool shared by the
//! desktop app, the CLI, Grok Bot and the Grok apps ("unified"). Legacy Cursor plans keep their
//! monthly pools. What these endpoints answer is not documented: shapes come from public code of
//! another tracker (read as data, nothing copied) and are covered by simulated answers only.
//!
//! **Token boundary** — enforced in one place, [`send`]:
//! * a Cursor JWT (issuer host `cursor.com` / `cursor.sh` or a subdomain, when the JWT names an
//!   issuer) only ever goes to `https://api2.cursor.sh`, and the desktop app's cookie only to
//!   `https://cursor.com`;
//! * an xAI token (minted here, or issued by `https://auth.x.ai`) only to
//!   `https://cli-chat-proxy.grok.com`.
//!
//! The HTTP client follows no redirect. Tokens and JWT payloads are never logged, never written
//! anywhere and redacted in `Debug`; the JWT payload is decoded for `sub`, `exp` and `iss` only.
//! The minted xAI token lives in memory only ([`Bridge`], one per process, shared by both
//! providers: one token exchange serves both).
//!
//! **Requests** for one session, in [`Bridge::read`]:
//! 1. `POST https://api2.cursor.sh/aiserver.v1.DashboardService/GetPlanInfo` (Connect JSON, `{}`)
//!    → `isMerged`, `planInfo.planName`. Cached [`PLAN_TTL`].
//! 2. `GET https://api2.cursor.sh/auth/grok-build-xai-token` → `{outcome:"token", accessToken,
//!    expiresInSeconds}` or `{outcome:"use_browser_sign_in"}`. Strictly rate limited: the token is
//!    cached until shortly before it expires, a refusal or a 429 backs off.
//! 3. `GET https://cli-chat-proxy.grok.com/v1/billing?format=credits` with the minted token →
//!    the weekly pool and `isUnifiedBillingUser`. Cached [`BILLING_TTL`] so both providers
//!    refreshing together send one.
//!
//! A session found not unified is remembered for [`VERDICT_TTL`]: no exchange, no billing until
//! then. The caller then reads the legacy meter (SuperGrok, or the desktop app's usage
//! summary) or, for the CLI without a legacy entry, the Cursor plan's monthly usage
//! ([`Bridge::period_usage`], `GetCurrentPeriodUsage`). "Not unified" is decided when
//! `GetPlanInfo` says not merged and the account was never seen unified, whatever the xAI side
//! answers (refused, failed, rate limited, unusable): a legacy account costs one check per
//! [`VERDICT_TTL`]. A "unified" verdict stands, however old, until an answer disproves it: a
//! failure then stays a failure (never a flip to the legacy meter).

use crate::i18n::tf;
use crate::util::{self, num, rfc3339_secs, short, split_camel, text};
use codenotch_core::http::{HttpClient, HttpError, HttpRequest, HttpResponse};
use codenotch_core::i18n::Lang;
use codenotch_core::model::{clamp_percent, LimitWindow, Reading, ReadingStatus, WindowKind};
use codenotch_core::pool::{CURSOR_PLAN_PREFIX, UNIFIED_PREFIX};
use codenotch_core::Account;
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

/// Cursor's API host (the only host a Cursor bearer JWT is sent to).
pub const CURSOR_API_HOST: &str = "api2.cursor.sh";
/// The desktop app's web host (only its session cookie goes there).
pub const CURSOR_WEB_HOST: &str = "cursor.com";
/// The Grok CLI billing host (the only host an xAI token is sent to).
pub const XAI_BILLING_HOST: &str = "cli-chat-proxy.grok.com";
pub const XAI_TOKEN_URL: &str = "https://api2.cursor.sh/auth/grok-build-xai-token";
pub const PLAN_INFO_URL: &str = "https://api2.cursor.sh/aiserver.v1.DashboardService/GetPlanInfo";
pub const PERIOD_USAGE_URL: &str =
    "https://api2.cursor.sh/aiserver.v1.DashboardService/GetCurrentPeriodUsage";
/// `x-cursor-client-type` the Grok Build CLI sends.
const CURSOR_CLIENT_TYPE: &str = "cli";
const REQUEST_TIMEOUT: Duration = Duration::from_secs(15);

/// Plan info is asked again after this long.
pub const PLAN_TTL: i64 = 3600;
/// A session found not unified is checked again after this long.
pub const VERDICT_TTL: i64 = 3600;
/// One billing answer serves every reader for this long.
pub const BILLING_TTL: i64 = 30;
/// A minted token is renewed this long before it expires.
const TOKEN_MARGIN: i64 = 300;
/// Life of a minted token whose answer gives none (short on purpose).
const TOKEN_DEFAULT_LIFE: i64 = 3600;
/// After `use_browser_sign_in`: no exchange before this long.
const BROWSER_RETRY: i64 = 3600;
/// After a failed exchange: no exchange before this long.
const FAIL_RETRY: i64 = 300;
/// First wait after a 429 on the exchange (doubles, capped at [`RATE_CAP`]).
const RATE_FIRST: i64 = 900;
const RATE_CAP: i64 = 6 * 3600;

pub(crate) const LABEL_ADDITIONAL: &str = "Additional usage";
pub(crate) const LABEL_USAGE_LIMIT: &str = "Usage limit";
pub(crate) const TPL_PREPAID: &str = "{amount} prepaid";

// ---------------------------------------------------------------------------------------------
// Secrets and the token boundary
// ---------------------------------------------------------------------------------------------

/// A token. `Debug` never shows it; there is no `Display`.
#[derive(Clone, PartialEq, Eq)]
pub struct Secret(String);

impl Secret {
    pub(crate) fn new(value: impl Into<String>) -> Self {
        Self(value.into())
    }
    pub(crate) fn expose(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Debug for Secret {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Secret(<redacted>)")
    }
}

/// What a request carries, and so where it may go.
#[derive(Debug, Clone, Copy)]
pub enum Credential<'a> {
    /// `Authorization: Bearer <Cursor JWT>` → `https://api2.cursor.sh` only.
    CursorBearer(&'a Secret),
    /// `Cookie: WorkosCursorSessionToken=…` (the desktop app's session) → `https://cursor.com` only.
    CursorCookie(&'a str),
    /// `Authorization: Bearer <xAI token>` → `https://cli-chat-proxy.grok.com` only.
    XaiBearer(&'a Secret),
}

/// Host of an `https://` URL without user-info, port or odd characters (`None` otherwise).
fn https_host(url: &str) -> Option<String> {
    let rest = url.strip_prefix("https://")?;
    let authority = rest.split(['/', '?', '#']).next()?;
    if authority.is_empty()
        || authority
            .chars()
            .any(|c| matches!(c, '@' | ':' | '\\' | '%') || c.is_whitespace() || c.is_control())
    {
        return None;
    }
    Some(authority.to_ascii_lowercase())
}

/// The token boundary: may `credential` be sent to `url`?
pub fn allowed(credential: &Credential<'_>, url: &str) -> bool {
    let Some(host) = https_host(url) else {
        return false;
    };
    match credential {
        Credential::CursorBearer(_) => host == CURSOR_API_HOST,
        Credential::CursorCookie(_) => host == CURSOR_WEB_HOST,
        Credential::XaiBearer(_) => host == XAI_BILLING_HOST,
    }
}

/// Send `request` with `credential` attached, after the boundary check. A refused host is an
/// error and nothing is sent. Redirects are never followed (the client has none): a 3xx comes
/// back as a plain response and callers treat it as a failure.
pub fn send(
    http: &dyn HttpClient,
    credential: Credential<'_>,
    request: HttpRequest,
) -> Result<HttpResponse, HttpError> {
    if !allowed(&credential, &request.url) {
        log::warn!("grok build: a credential was refused for a host outside its boundary");
        return Err(HttpError::BadUrl(
            "credential not allowed for this host".into(),
        ));
    }
    let request = match credential {
        Credential::CursorBearer(t) | Credential::XaiBearer(t) => request.bearer(t.expose()),
        Credential::CursorCookie(c) => request.header("Cookie", c),
    };
    http.send(&request)
}

// ---------------------------------------------------------------------------------------------
// Cursor JWT
// ---------------------------------------------------------------------------------------------

/// A Cursor session token and the three claims read from it. `Debug` hides the token.
#[derive(Clone)]
pub struct CursorJwt {
    token: Secret,
    /// `sub` (the user id after its `provider|` prefix), when the token is a JWT that has one.
    pub subject: Option<String>,
    /// `exp` (unix secs).
    pub expires_at: Option<i64>,
}

impl std::fmt::Debug for CursorJwt {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CursorJwt")
            .field("has_subject", &self.subject.is_some())
            .field("expires_at", &self.expires_at)
            .finish()
    }
}

/// Issuer host is `cursor.com` / `cursor.sh` or a subdomain (`https://` or no scheme).
fn cursor_issuer(iss: &str) -> bool {
    let iss = iss.trim();
    let rest = match iss.split_once("://") {
        Some(("https", rest)) => rest,
        Some(_) => return false,
        None => iss,
    };
    let host = rest
        .split(['/', '?', '#'])
        .next()
        .unwrap_or("")
        .to_ascii_lowercase();
    if host.contains(['@', ':']) {
        return false;
    }
    ["cursor.com", "cursor.sh"]
        .iter()
        .any(|d| host == *d || host.ends_with(&format!(".{d}")))
}

impl CursorJwt {
    /// Accept a Cursor session token. `None` when it is empty or a JWT naming an issuer that is
    /// not Cursor's (such a token is never sent). A token that is not a JWT is accepted without
    /// claims (`strict == false`) or refused (`strict == true`).
    pub fn parse(token: &str, strict: bool) -> Option<Self> {
        let token = token.trim();
        if token.is_empty() {
            return None;
        }
        let claims = util::jwt_payload(token);
        if claims.is_none() && strict {
            return None;
        }
        let claim = |k: &str| claims.as_ref().and_then(|c| c.get(k));
        if let Some(iss) = claim("iss") {
            if !iss.as_str().is_some_and(cursor_issuer) {
                return None;
            }
        }
        let subject = claim("sub")
            .and_then(Value::as_str)
            .map(|s| s.rsplit('|').next().unwrap_or(s).trim().to_string())
            .filter(|s| !s.is_empty());
        let expires_at = num(claim("exp")).and_then(util::epoch_secs);
        Some(Self {
            token: Secret::new(token),
            subject,
            expires_at,
        })
    }

    /// Pool key of this account's unified weekly pool (needs a subject).
    pub fn unified_key(&self) -> Option<String> {
        self.subject.as_deref().map(|s| pool_key(UNIFIED_PREFIX, s))
    }

    /// Pool key of this account's legacy Cursor plan (needs a subject).
    pub fn plan_key(&self) -> Option<String> {
        self.subject
            .as_deref()
            .map(|s| pool_key(CURSOR_PLAN_PREFIX, s))
    }

    fn cache_key(&self) -> String {
        match &self.subject {
            Some(s) => hex16(&["sub", s]),
            None => hex16(&["tok", self.token.expose()]),
        }
    }
}

fn hex16(parts: &[&str]) -> String {
    let mut h = Sha256::new();
    h.update(b"codenotch-grok-build");
    for p in parts {
        h.update([0u8]);
        h.update(p.as_bytes());
    }
    h.finalize()[..8]
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// `<prefix><16 hex>`: a hash of the pool kind and the subject (no e-mail, no token).
fn pool_key(prefix: &str, subject: &str) -> String {
    format!("{prefix}{}", hex16(&["pool", prefix, subject]))
}

// ---------------------------------------------------------------------------------------------
// Parsing
// ---------------------------------------------------------------------------------------------

/// `GetPlanInfo`: merged account (`isMerged`; proto3 JSON leaves `false` out) and plan.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct PlanInfo {
    pub merged: bool,
    /// "Plus", "Premium", "Super", "Ultra", "Pro", "Pro+" …; `None` when unknown.
    pub plan: Option<String>,
}

/// Plan name as the apps show it; `None` for a name not in the table (better no plan than a
/// wrong one).
pub(crate) fn plan_label(raw: &str) -> Option<String> {
    let lower = raw.trim().to_ascii_lowercase();
    let key: String = if lower == "pro+" {
        "proplus".into()
    } else {
        lower.chars().filter(char::is_ascii_alphanumeric).collect()
    };
    Some(
        match key.as_str() {
            "free" => "Free",
            "plus" => "Plus",
            "premium" => "Premium",
            "super" => "Super",
            "ultra" => "Ultra",
            "pro" => "Pro",
            "proplus" => "Pro+",
            "business" => "Business",
            "team" | "teams" => "Teams",
            "enterprise" => "Enterprise",
            _ => return None,
        }
        .to_string(),
    )
}

pub(crate) fn parse_plan_info(v: &Value) -> Option<PlanInfo> {
    v.as_object()?;
    Some(PlanInfo {
        merged: v.get("isMerged").and_then(Value::as_bool) == Some(true),
        plan: v
            .get("planInfo")
            .and_then(|p| text(p.get("planName")))
            .and_then(|p| plan_label(&p)),
    })
}

/// A Connect error body (`{"code":"unauthenticated",…}`) that means the session is refused.
fn refused_code(v: &Value) -> bool {
    let code = v
        .get("code")
        .or_else(|| v.get("error").and_then(|e| e.get("code")))
        .and_then(Value::as_str)
        .map(|c| c.trim().to_ascii_lowercase());
    matches!(
        code.as_deref(),
        Some("unauthenticated" | "permission_denied")
    )
}

/// USD from a `{val: <cents>}` (or bare cents) value.
fn usd(v: Option<&Value>) -> Option<f64> {
    let v = v?;
    num(v.get("val"))
        .or_else(|| num(Some(v)))
        .map(|c| c / 100.0)
}

/// What the billing answer says about the unified pool.
#[derive(Debug, Clone, PartialEq)]
pub struct PoolAnswer {
    /// `config.isUnifiedBillingUser`.
    pub unified: bool,
    /// The pool (`credits`) and the paid additional usage (`additional`); empty = no figure.
    pub windows: Vec<LimitWindow>,
    /// Prepaid balance (USD), when positive.
    pub prepaid_usd: Option<f64>,
}

/// `GET /v1/billing?format=credits`, read as the unified weekly pool. `productUsage` rows are
/// shares of the one pool (product `Cursor` is Grok Build, summed with `GrokBuild`), never
/// limits of their own: they go in the pool's `detail`. No percentage and no product share = no
/// figure (never a made-up 0 %).
pub fn parse_pool(body: &str) -> Result<PoolAnswer, String> {
    let v: Value =
        serde_json::from_str(body).map_err(|_| "unreadable billing answer".to_string())?;
    let Some(cfg) = v.get("config").filter(|c| c.is_object()) else {
        return Err(crate::grok::NOTE_NO_CONFIG.into());
    };
    let unified = cfg.get("isUnifiedBillingUser").and_then(Value::as_bool) == Some(true);
    let period = cfg.get("currentPeriod").filter(|p| p.is_object());
    let field = |k: &str| period.and_then(|p| p.get(k)).and_then(Value::as_str);
    let kind_text = field("type").unwrap_or("").to_ascii_uppercase();
    let kind = if kind_text.contains("WEEKLY") {
        WindowKind::Weekly
    } else if kind_text.contains("MONTHLY") {
        WindowKind::Monthly
    } else {
        WindowKind::Other
    };
    let end = field("end").and_then(rfc3339_secs);
    let start = field("start").and_then(rfc3339_secs);
    let label = match kind {
        WindowKind::Weekly => "Weekly limit",
        WindowKind::Monthly => "Monthly limit",
        _ => LABEL_USAGE_LIMIT,
    };

    let mut shares: Vec<(String, f64)> = Vec::new();
    for p in cfg
        .get("productUsage")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        let (Some(name), Some(pct)) = (text(p.get("product")), num(p.get("usagePercent"))) else {
            continue;
        };
        let name = if matches!(name.as_str(), "Cursor" | "GrokBuild") {
            "Grok Build".to_string()
        } else {
            split_camel(&name)
        };
        match shares.iter_mut().find(|(n, _)| *n == name) {
            Some((_, sum)) => *sum += pct,
            None => shares.push((name, pct)),
        }
    }
    let percent = num(cfg.get("creditUsagePercent"))
        .or_else(|| (!shares.is_empty()).then(|| shares.iter().map(|(_, p)| p).sum()))
        .and_then(clamp_percent);
    let detail: Vec<String> = shares
        .iter()
        .filter(|(_, p)| *p > 0.0)
        .map(|(n, p)| format!("{n} {}%", p.round()))
        .collect();

    let mut windows = Vec::new();
    if let Some(pct) = percent {
        let mut w = LimitWindow::new("credits", label, kind).used(pct);
        w.resets_at = end;
        w.window_seconds = match (start, end) {
            (Some(s), Some(e)) if e > s => Some(e - s),
            _ => None,
        };
        if !detail.is_empty() {
            w.detail = Some(detail.join(" · "));
        }
        windows.push(w);
    }
    if let Some(extra) = cfg.get("additionalUsageLimit").filter(|x| x.is_object()) {
        let limit = usd(extra.get("limit")).filter(|l| *l > 0.0);
        if let Some(limit) = limit {
            // proto3 JSON leaves a zero spend out.
            let spent = usd(extra.get("spent")).unwrap_or(0.0).max(0.0);
            let mut w = LimitWindow::new("additional", LABEL_ADDITIONAL, WindowKind::Other)
                .used(spent / limit * 100.0)
                .detail(format!("${spent:.2} of ${limit:.2}"));
            w.resets_at = extra
                .get("resetsAt")
                .and_then(Value::as_str)
                .and_then(rfc3339_secs)
                .or(end);
            windows.push(w);
        }
    }
    Ok(PoolAnswer {
        unified,
        windows,
        prepaid_usd: usd(cfg.get("prepaidBalance")).filter(|b| *b > 0.0),
    })
}

/// `GetCurrentPeriodUsage` → the legacy Cursor plan's monthly windows, with the ids the
/// desktop app's reading uses (`included`, `api`, `on_demand`).
pub fn parse_period_usage(v: &Value) -> Vec<LimitWindow> {
    let time = |k: &str| num(v.get(k)).and_then(util::epoch_secs);
    let (start, end) = (time("billingCycleStart"), time("billingCycleEnd"));
    let len = match (start, end) {
        (Some(s), Some(e)) if e > s => Some(e - s),
        _ => None,
    };
    let shape = |mut w: LimitWindow| {
        w.resets_at = end;
        w.window_seconds = len;
        w
    };
    let plan = v.get("planUsage").filter(|p| p.is_object());
    let mut out = Vec::new();
    if let Some(total) = num(plan.and_then(|p| p.get("totalPercentUsed"))).and_then(clamp_percent) {
        out.push(shape(
            LimitWindow::new("included", "Included usage", WindowKind::Monthly).used(total),
        ));
    }
    if let Some(api) = num(plan.and_then(|p| p.get("apiPercentUsed")))
        .and_then(clamp_percent)
        .filter(|p| *p > 0.0)
    {
        out.push(shape(
            LimitWindow::new("api", "API usage", WindowKind::Monthly).used(api),
        ));
    }
    if let Some(spend) = v.get("spendLimitUsage").filter(|s| s.is_object()) {
        let limit = num(spend.get("individualLimit"))
            .map(|c| c / 100.0)
            .filter(|l| *l > 0.0);
        if let Some(limit) = limit {
            let used = num(spend.get("individualUsed"))
                .map_or(0.0, |c| c / 100.0)
                .max(0.0);
            out.push(shape(
                LimitWindow::new("on_demand", "On demand", WindowKind::Monthly)
                    .used(used / limit * 100.0)
                    .detail(format!("${used:.2} of ${limit:.2}")),
            ));
        }
    }
    out
}

// ---------------------------------------------------------------------------------------------
// The shared reader
// ---------------------------------------------------------------------------------------------

/// The unified pool of one account.
#[derive(Debug, Clone, PartialEq)]
pub struct Pool {
    pub windows: Vec<LimitWindow>,
    pub plan: Option<String>,
    /// [`CursorJwt::unified_key`] (`None` without a subject: then nothing merges).
    pub key: Option<String>,
    pub prepaid_usd: Option<f64>,
}

/// Outcome of [`Bridge::read`].
#[derive(Debug, Clone, PartialEq)]
pub enum Lookup {
    /// The account is unified: its weekly pool.
    Unified(Pool),
    /// Not unified: read the legacy meter. `plan` from `GetPlanInfo` when known.
    NotUnified { plan: Option<String> },
    /// The Cursor session (or the token minted from it, twice) was refused.
    Rejected,
    /// The account must sign in again in the browser (`use_browser_sign_in`).
    SignInAgain,
    /// Rate limited: nothing more before `until` (unix secs).
    RateLimited { until: i64 },
    /// Anything else (short, secret-free).
    Failed(String),
}

#[derive(Default)]
struct Entry {
    plan: Option<(i64, PlanInfo)>,
    /// (decided at, unified?)
    verdict: Option<(i64, bool)>,
    /// Minted xAI token and when it expires.
    xai: Option<(Secret, i64)>,
    no_exchange_before: i64,
    /// Why there is no exchange before `no_exchange_before` (reported meanwhile, so the status
    /// does not alternate).
    waiting: Waiting,
    exchange_429s: u32,
    /// Refused exchanges, or minted tokens refused twice by billing, in a row.
    refusals: u32,
    /// (fetched at, body)
    billing: Option<(i64, String)>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq)]
enum Waiting {
    #[default]
    Failed,
    Browser,
    RateLimited,
    Rejected,
}

/// `first`·2^(n−1), capped at [`RATE_CAP`].
fn doubling(first: i64, n: u32) -> i64 {
    first
        .saturating_mul(1i64 << n.saturating_sub(1).min(8))
        .min(RATE_CAP)
}

enum Exchange {
    /// The token, and whether it was minted by this call.
    Token(Secret, bool),
    Rejected,
    Browser,
    RateLimited(i64),
    Failed(String),
}

enum Billing {
    Body(String),
    Rejected,
    RateLimited(i64),
    Failed(String),
}

/// In-memory cache of plan info, verdicts, minted tokens and billing answers, keyed by a hash of
/// the account subject. One per process ([`bridge`]); tests may build their own.
#[derive(Default)]
pub struct Bridge {
    entries: Mutex<HashMap<String, Entry>>,
}

/// The process-wide [`Bridge`] both providers use.
pub fn bridge() -> &'static Bridge {
    static BRIDGE: OnceLock<Bridge> = OnceLock::new();
    BRIDGE.get_or_init(Bridge::default)
}

fn connect_post(url: &str) -> HttpRequest {
    HttpRequest::post(url)
        .header("Content-Type", "application/json")
        .header("Connect-Protocol-Version", "1")
        .header("x-cursor-client-type", CURSOR_CLIENT_TYPE)
        .header("Accept", "application/json")
        .timeout(REQUEST_TIMEOUT)
}

fn rate_until(resp: &HttpResponse, now: i64, floor: i64) -> i64 {
    now + resp.retry_after_secs(now).unwrap_or(0).max(floor)
}

impl Bridge {
    fn with<R>(&self, key: &str, f: impl FnOnce(&mut Entry) -> R) -> R {
        let mut map = self
            .entries
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        f(map.entry(key.to_string()).or_default())
    }

    /// Read a Cursor session: the unified pool, or why not (see [`Lookup`]).
    pub fn read(&self, http: &dyn HttpClient, jwt: &CursorJwt, now: i64) -> Lookup {
        let ck = jwt.cache_key();
        // A recent "not unified": nothing to ask.
        let (known, was_unified) = self.with(&ck, |e| match (e.verdict, &e.plan) {
            (Some((at, false)), plan) if now - at < VERDICT_TTL => {
                (Some(plan.as_ref().and_then(|(_, p)| p.plan.clone())), false)
            }
            (Some((_, true)), _) => (None, true),
            _ => (None, false),
        });
        if let Some(plan) = known {
            return Lookup::NotUnified { plan };
        }
        let plan = match self.plan_info(http, jwt, &ck, now) {
            Ok(p) => Some(p),
            Err(Lookup::Rejected) => return Lookup::Rejected,
            Err(_) => None,
        };
        let merged = plan.as_ref().map(|p| p.merged);
        let plan_name = plan.as_ref().and_then(|p| p.plan.clone());
        let verdict = |unified: bool| {
            self.with(&ck, |e| e.verdict = Some((now, unified)));
        };
        // The Cursor session is valid (GetPlanInfo answered), the account is not merged and was
        // never seen unified: whatever goes wrong on the xAI side (refused, rate limited,
        // failed, unusable answer), it is a legacy account. Remembered for VERDICT_TTL.
        let legacy = merged == Some(false) && !was_unified;
        let legacy_or = |outcome: Lookup| {
            if legacy {
                verdict(false);
                Lookup::NotUnified {
                    plan: plan_name.clone(),
                }
            } else {
                outcome
            }
        };
        // Known (or said) to be unified, or unknown: a failure stays a failure.
        let exchange_failed = |x: Exchange| match x {
            Exchange::Token(..) => unreachable!("handled by the caller"),
            Exchange::Rejected => legacy_or(Lookup::Rejected),
            Exchange::Browser if legacy || merged == Some(true) || was_unified => {
                legacy_or(Lookup::SignInAgain)
            }
            Exchange::Browser => Lookup::Failed("Grok Build could not be read".into()),
            Exchange::RateLimited(until) => legacy_or(Lookup::RateLimited { until }),
            Exchange::Failed(m) => legacy_or(Lookup::Failed(m)),
        };
        let (mut token, mut fresh) = match self.xai_token(http, jwt, &ck, now) {
            Exchange::Token(t, fresh) => (t, fresh),
            other => return exchange_failed(other),
        };
        let body = loop {
            match self.billing(http, &token, &ck, now) {
                Billing::Body(b) => break b,
                // A cached token refused (revoked): one new exchange, one more try.
                Billing::Rejected if !fresh => {
                    self.with(&ck, |e| e.xai = None);
                    match self.xai_token(http, jwt, &ck, now) {
                        Exchange::Token(t, f) => (token, fresh) = (t, f),
                        other => return exchange_failed(other),
                    }
                }
                // A token minted just now refused: back off like a refused exchange (no new
                // token on every refresh), and report the refusal meanwhile.
                Billing::Rejected => {
                    self.with(&ck, |e| {
                        e.xai = None;
                        e.refusals = e.refusals.saturating_add(1);
                        e.waiting = Waiting::Rejected;
                        e.no_exchange_before = now + doubling(FAIL_RETRY, e.refusals);
                    });
                    return legacy_or(Lookup::Rejected);
                }
                Billing::RateLimited(until) => return legacy_or(Lookup::RateLimited { until }),
                Billing::Failed(m) => return legacy_or(Lookup::Failed(m)),
            }
        };
        let answer = match parse_pool(&body) {
            Ok(a) => a,
            Err(m) => return legacy_or(Lookup::Failed(m)),
        };
        if answer.unified || merged == Some(true) {
            verdict(true);
            return Lookup::Unified(Pool {
                windows: answer.windows,
                plan: plan_name,
                key: jwt.unified_key(),
                prepaid_usd: answer.prepaid_usd,
            });
        }
        // Billing says not unified. With GetPlanInfo agreeing, that decides. Without it, a prior
        // "unified" (perhaps from GetPlanInfo) is not disproved: a failure, not a flip.
        match merged {
            Some(false) => verdict(false),
            _ if was_unified => {
                return Lookup::Failed("Grok Build plan info could not be read".into())
            }
            _ => {}
        }
        Lookup::NotUnified { plan: plan_name }
    }

    /// The account was found unified (a verdict that stands until an answer disproves it).
    pub fn known_unified(&self, jwt: &CursorJwt) -> bool {
        self.with(&jwt.cache_key(), |e| matches!(e.verdict, Some((_, true))))
    }

    /// `GetPlanInfo` (cached). `Err(Lookup::Rejected)` when the session is refused.
    fn plan_info(
        &self,
        http: &dyn HttpClient,
        jwt: &CursorJwt,
        ck: &str,
        now: i64,
    ) -> Result<PlanInfo, Lookup> {
        let cached = self.with(ck, |e| {
            e.plan
                .as_ref()
                .filter(|(at, _)| now - at < PLAN_TTL)
                .map(|(_, p)| p.clone())
        });
        if let Some(p) = cached {
            return Ok(p);
        }
        let resp = send(
            http,
            Credential::CursorBearer(&jwt.token),
            connect_post(PLAN_INFO_URL).json(&serde_json::json!({})),
        )
        .map_err(|e| Lookup::Failed(short(&e.to_string())))?;
        match resp.status {
            401 | 403 => return Err(Lookup::Rejected),
            429 => {
                return Err(Lookup::RateLimited {
                    until: rate_until(&resp, now, 60),
                })
            }
            200..=299 => {}
            s => return Err(Lookup::Failed(format!("HTTP {s}"))),
        }
        let v: Value = resp
            .json()
            .map_err(|_| Lookup::Failed("unreadable plan info".into()))?;
        if refused_code(&v) {
            return Err(Lookup::Rejected);
        }
        let info = parse_plan_info(&v).ok_or_else(|| Lookup::Failed("odd plan info".into()))?;
        self.with(ck, |e| e.plan = Some((now, info.clone())));
        Ok(info)
    }

    /// The minted xAI token: cached until shortly before it expires; otherwise one exchange,
    /// unless an earlier refusal, failure or 429 says to wait.
    fn xai_token(&self, http: &dyn HttpClient, jwt: &CursorJwt, ck: &str, now: i64) -> Exchange {
        let waiting = self.with(ck, |e| {
            let live = e
                .xai
                .as_ref()
                .filter(|(_, exp)| exp - TOKEN_MARGIN > now)
                .map(|(t, _)| t.clone());
            if let Some(t) = live {
                return Some(Exchange::Token(t, false));
            }
            e.xai = None;
            (now < e.no_exchange_before).then(|| match e.waiting {
                Waiting::Browser => Exchange::Browser,
                Waiting::RateLimited => Exchange::RateLimited(e.no_exchange_before),
                Waiting::Rejected => Exchange::Rejected,
                Waiting::Failed => {
                    Exchange::Failed("waiting before the next token exchange".into())
                }
            })
        });
        if let Some(w) = waiting {
            return w;
        }
        let req = HttpRequest::get(XAI_TOKEN_URL)
            .header("Accept", "application/json")
            .header("x-cursor-client-type", CURSOR_CLIENT_TYPE)
            .timeout(REQUEST_TIMEOUT);
        let outcome = match send(http, Credential::CursorBearer(&jwt.token), req) {
            Err(e) => Exchange::Failed(short(&e.to_string())),
            Ok(resp) => match resp.status {
                401 | 403 => Exchange::Rejected,
                429 => {
                    let n = self.with(ck, |e| {
                        e.exchange_429s = e.exchange_429s.saturating_add(1);
                        e.exchange_429s
                    });
                    Exchange::RateLimited(rate_until(&resp, now, doubling(RATE_FIRST, n)))
                }
                200 => match resp.json::<Value>() {
                    Err(_) => Exchange::Failed("unreadable token answer".into()),
                    Ok(v) if refused_code(&v) => Exchange::Rejected,
                    Ok(v) => match (
                        v.get("outcome").and_then(Value::as_str),
                        text(v.get("accessToken")),
                    ) {
                        (Some("token"), Some(token)) => {
                            let life = num(v.get("expiresInSeconds"))
                                .filter(|s| *s > 0.0)
                                .map_or(TOKEN_DEFAULT_LIFE, |s| s.min(86_400.0) as i64);
                            let secret = Secret::new(token);
                            self.with(ck, |e| {
                                e.xai = Some((secret.clone(), now + life));
                                e.exchange_429s = 0;
                                e.waiting = Waiting::Failed;
                                e.no_exchange_before = 0;
                            });
                            return Exchange::Token(secret, true);
                        }
                        (Some("use_browser_sign_in"), _) => Exchange::Browser,
                        _ => Exchange::Failed("unexpected token answer".into()),
                    },
                },
                s => Exchange::Failed(format!("HTTP {s}")),
            },
        };
        self.with(ck, |e| {
            e.xai = None;
            let (why, until) = match &outcome {
                Exchange::RateLimited(until) => (Waiting::RateLimited, *until),
                Exchange::Browser => (Waiting::Browser, now + BROWSER_RETRY),
                Exchange::Rejected => {
                    e.refusals = e.refusals.saturating_add(1);
                    (Waiting::Rejected, now + doubling(FAIL_RETRY, e.refusals))
                }
                _ => (Waiting::Failed, now + FAIL_RETRY),
            };
            e.waiting = why;
            e.no_exchange_before = until;
        });
        log::info!(
            "grok build: token exchange {}",
            match &outcome {
                Exchange::Token(..) => "ok",
                Exchange::Rejected => "refused",
                Exchange::Browser => "asks for a browser sign-in",
                Exchange::RateLimited(_) => "rate limited",
                Exchange::Failed(_) => "failed",
            }
        );
        outcome
    }

    /// The billing answer with the minted token (one answer serves for [`BILLING_TTL`]).
    fn billing(&self, http: &dyn HttpClient, token: &Secret, ck: &str, now: i64) -> Billing {
        let cached = self.with(ck, |e| {
            e.billing
                .as_ref()
                .filter(|(at, _)| (0..BILLING_TTL).contains(&(now - at)))
                .map(|(_, b)| b.clone())
        });
        if let Some(body) = cached {
            return Billing::Body(body);
        }
        let req = HttpRequest::get(crate::grok::GROK_BILLING_URL)
            .header("Accept", "application/json")
            .timeout(REQUEST_TIMEOUT);
        match send(http, Credential::XaiBearer(token), req) {
            Err(e) => Billing::Failed(short(&e.to_string())),
            Ok(resp) => match resp.status {
                200..=299 => {
                    let body = resp.text();
                    self.with(ck, |e| {
                        e.billing = Some((now, body.clone()));
                        e.refusals = 0;
                    });
                    Billing::Body(body)
                }
                401 | 403 => Billing::Rejected,
                429 => Billing::RateLimited(rate_until(&resp, now, 60)),
                s => Billing::Failed(format!("HTTP {s}")),
            },
        }
    }

    /// `GetCurrentPeriodUsage`: the legacy Cursor plan's monthly usage of this session.
    pub fn period_usage(
        &self,
        http: &dyn HttpClient,
        jwt: &CursorJwt,
        now: i64,
    ) -> Result<Vec<LimitWindow>, Lookup> {
        let resp = send(
            http,
            Credential::CursorBearer(&jwt.token),
            connect_post(PERIOD_USAGE_URL).json(&serde_json::json!({})),
        )
        .map_err(|e| Lookup::Failed(short(&e.to_string())))?;
        match resp.status {
            401 | 403 => return Err(Lookup::Rejected),
            429 => {
                return Err(Lookup::RateLimited {
                    until: rate_until(&resp, now, 60),
                })
            }
            200..=299 => {}
            s => return Err(Lookup::Failed(format!("HTTP {s}"))),
        }
        let v: Value = resp
            .json()
            .map_err(|_| Lookup::Failed("unreadable usage answer".into()))?;
        if refused_code(&v) {
            return Err(Lookup::Rejected);
        }
        Ok(parse_period_usage(&v))
    }

    /// The pool key this account's previous reading may keep through a failed lookup: only one
    /// of this subject's own keys.
    pub fn own_key(jwt: &CursorJwt, previous: Option<&str>) -> Option<String> {
        let prev = previous?;
        [jwt.unified_key(), jwt.plan_key()]
            .into_iter()
            .flatten()
            .find(|k| k == prev)
    }
}

/// The reading of a unified pool: the pool window is the headline, the plan from `GetPlanInfo`
/// (never a cached legacy plan), the note says where it comes from. No figure at all → `Empty`
/// (never a made-up 0 %), still carrying the pool key.
pub fn pool_reading(account: &Account, now: i64, pool: Pool, lang: Lang) -> Reading {
    let mut r = if pool.windows.is_empty() {
        Reading::with_status(account, now, ReadingStatus::Empty, NOTE_NO_FIGURE)
    } else {
        let mut r = Reading::fresh(account, now, pool.windows);
        let mut note = match &pool.plan {
            Some(p) => format!("{p} · via Grok Build"),
            None => "via Grok Build".to_string(),
        };
        if let Some(b) = pool.prepaid_usd {
            note.push_str(" · ");
            note.push_str(&tf(lang, TPL_PREPAID, &[("amount", &format!("${b:.2}"))]));
        }
        r.note = Some(note);
        r
    };
    if r.window("credits").is_some() {
        r.headline_window = Some("credits".into());
    }
    r.plan = pool.plan;
    r.pool_key = pool.key;
    r
}

pub(crate) const NOTE_NO_FIGURE: &str = "Grok Build reported no usage figure yet";
