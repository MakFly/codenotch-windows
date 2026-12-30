//! Grok Build (unified pool, Cursor session) tests: made-up fixtures and scripted HTTP only.

use crate::grok_build::{
    self, allowed, parse_period_usage, parse_plan_info, parse_pool, plan_label, send, Bridge,
    Credential, CursorJwt, Lookup, Secret, PERIOD_USAGE_URL, PLAN_INFO_URL, XAI_TOKEN_URL,
};
use crate::util::NO_SPAWN_ENV;
use crate::{GrokProvider, GROK_BILLING_URL};
use codenotch_core::http::{HttpClient, HttpError, HttpRequest, HttpResponse};
use codenotch_core::model::{ProviderKind, Reading, ReadingStatus, WindowKind};
use codenotch_core::provider::{Env, FetchContext, Provider};
use codenotch_core::Account;
use serde_json::json;
use std::collections::VecDeque;
use std::path::Path;
use std::sync::{Arc, Mutex};

const NOW: i64 = 1_798_000_000; // 2026-12-23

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

/// A made-up Cursor JWT for `sub` (issuer `https://authentication.cursor.sh`).
fn cursor_jwt(sub: &str) -> String {
    jwt(
        &json!({"sub": format!("auth0|{sub}"), "iss": "https://authentication.cursor.sh", "exp": NOW + 86_400}),
    )
}

fn jwt(payload: &serde_json::Value) -> String {
    format!(
        "{}.{}.c2ln",
        b64url(br#"{"alg":"HS256"}"#),
        b64url(payload.to_string().as_bytes())
    )
}

/// Scripted HTTP: per URL prefix a queue of answers (the last one repeats); records requests.
#[derive(Default)]
struct Script {
    routes: Mutex<Vec<(String, VecDeque<HttpResponse>)>>,
    log: Mutex<Vec<HttpRequest>>,
}

impl Script {
    fn new() -> Self {
        Self::default()
    }
    fn on(self, prefix: &str, status: u16, body: &str) -> Self {
        {
            let mut routes = self.routes.lock().unwrap();
            let resp = HttpResponse::new(status, body.as_bytes().to_vec());
            match routes.iter_mut().find(|(p, _)| p == prefix) {
                Some((_, q)) => q.push_back(resp),
                None => routes.push((prefix.to_string(), VecDeque::from([resp]))),
            }
        }
        self
    }
    fn on_response(self, prefix: &str, resp: HttpResponse) -> Self {
        self.routes
            .lock()
            .unwrap()
            .push((prefix.to_string(), VecDeque::from([resp])));
        self
    }
    fn requests(&self) -> Vec<HttpRequest> {
        self.log.lock().unwrap().clone()
    }
    fn count(&self, prefix: &str) -> usize {
        self.requests()
            .iter()
            .filter(|r| r.url.starts_with(prefix))
            .count()
    }
    fn clear(&self) {
        self.log.lock().unwrap().clear();
    }
}

impl HttpClient for Script {
    fn send(&self, request: &HttpRequest) -> Result<HttpResponse, HttpError> {
        self.log.lock().unwrap().push(request.clone());
        let mut routes = self.routes.lock().unwrap();
        let Some((_, q)) = routes
            .iter_mut()
            .find(|(p, _)| request.url.starts_with(p.as_str()))
        else {
            return Err(HttpError::Connect("no scripted route".into()));
        };
        if q.len() > 1 {
            Ok(q.pop_front().unwrap())
        } else {
            Ok(q.front().unwrap().clone())
        }
    }
}

const PLAN_MERGED: &str = r#"{"isMerged":true,"planInfo":{"planName":"premium"}}"#;
const PLAN_LEGACY: &str = r#"{"planInfo":{"planName":"pro"}}"#;
const TOKEN: &str =
    r#"{"outcome":"token","accessToken":"xai-minted-s3cret","expiresInSeconds":21600}"#;
const BROWSER: &str = r#"{"outcome":"use_browser_sign_in"}"#;
const POOL: &str = r#"{"config":{"currentPeriod":{"type":"USAGE_PERIOD_TYPE_WEEKLY",
    "start":"2026-12-21T00:00:00Z","end":"2026-12-28T00:00:00Z"},
    "creditUsagePercent":37.5,"isUnifiedBillingUser":true,
    "prepaidBalance":{"val":"1250"},
    "additionalUsageLimit":{"limit":{"val":"2000"},"spent":{"val":"500"},"resetsAt":"2027-01-01T00:00:00Z"},
    "productUsage":[{"product":"Cursor","usagePercent":20},{"product":"GrokBuild","usagePercent":12.5},
        {"product":"GrokBot","usagePercent":5},{"product":"GrokChat","usagePercent":0}]}}"#;
const NOT_UNIFIED_POOL: &str =
    r#"{"config":{"currentPeriod":{"type":"USAGE_PERIOD_TYPE_MONTHLY"},"creditUsagePercent":3}}"#;
const PERIOD: &str = r#"{"billingCycleStart":"1796083200000","billingCycleEnd":"1798761600000",
    "planUsage":{"totalPercentUsed":61,"autoPercentUsed":40,"apiPercentUsed":21},
    "spendLimitUsage":{"individualLimit":5000,"individualUsed":1250}}"#;

fn unified_script() -> Script {
    Script::new()
        .on(PLAN_INFO_URL, 200, PLAN_MERGED)
        .on(XAI_TOKEN_URL, 200, TOKEN)
        .on(GROK_BILLING_URL, 200, POOL)
}

fn token_of(r: &HttpRequest) -> Option<&str> {
    r.header_value("authorization")
        .and_then(|v| v.strip_prefix("Bearer "))
}

// ---------------------------------------------------------------------------------------------
// Boundary, claims, redaction
// ---------------------------------------------------------------------------------------------

#[test]
fn host_boundary() {
    let s = Secret::new("t");
    let cur = Credential::CursorBearer(&s);
    let xai = Credential::XaiBearer(&s);
    let cookie = Credential::CursorCookie("WorkosCursorSessionToken=a::b");
    assert!(allowed(&cur, PLAN_INFO_URL) && allowed(&cur, XAI_TOKEN_URL));
    assert!(allowed(&xai, GROK_BILLING_URL));
    assert!(allowed(&cookie, "https://cursor.com/api/usage-summary"));
    for (cred, url) in [
        (&cur, GROK_BILLING_URL),
        (&cur, "https://cursor.com/api/usage-summary"),
        (&cur, "http://api2.cursor.sh/x"),
        (&cur, "https://api2.cursor.sh.evil.test/x"),
        (&cur, "https://user@api2.cursor.sh/x"),
        (&cur, "https://api2.cursor.sh:444/x"),
        (&cur, "https://evil.test/?h=api2.cursor.sh"),
        (&xai, PLAN_INFO_URL),
        (&xai, "https://cursor.com/"),
        (&xai, "https://x.cli-chat-proxy.grok.com/v1"),
        (&cookie, PLAN_INFO_URL),
        (&cookie, GROK_BILLING_URL),
    ] {
        assert!(!allowed(cred, url), "{url}");
    }
    // A refused host: nothing is sent.
    let http = Script::new().on("https://", 200, "{}");
    assert!(send(&http, xai, HttpRequest::get(PLAN_INFO_URL)).is_err());
    assert!(send(&http, cur, HttpRequest::get(GROK_BILLING_URL)).is_err());
    assert!(http.requests().is_empty());
    assert!(send(&http, cur, HttpRequest::get(PLAN_INFO_URL)).is_ok());
    assert_eq!(token_of(&http.requests()[0]), Some("t"));
}

#[test]
fn jwt_claims_issuer_and_redaction() {
    let token = cursor_jwt("user_claims");
    let j = CursorJwt::parse(&token, true).unwrap();
    assert_eq!(
        j.subject.as_deref(),
        Some("user_claims"),
        "provider prefix dropped"
    );
    assert_eq!(j.expires_at, Some(NOW + 86_400));
    let dbg = format!("{j:?}");
    assert!(!dbg.contains(&token) && !dbg.contains("user_claims"));
    assert_eq!(format!("{:?}", Secret::new("s3cret")), "Secret(<redacted>)");
    // Issuers: Cursor's hosts or subdomains only; no issuer is fine.
    for iss in [
        "https://cursor.com",
        "https://authenticator.cursor.sh/",
        "cursor.sh",
        "https://a.b.cursor.com/x",
    ] {
        assert!(
            CursorJwt::parse(&jwt(&json!({"sub":"u","iss":iss})), true).is_some(),
            "{iss}"
        );
    }
    for iss in [
        "https://auth.x.ai",
        "https://cursor.sh.evil.test",
        "https://evilcursor.sh",
        "http://cursor.sh",
        "https://u@cursor.sh",
    ] {
        assert!(
            CursorJwt::parse(&jwt(&json!({"sub":"u","iss":iss})), true).is_none(),
            "{iss}"
        );
    }
    assert!(CursorJwt::parse(&jwt(&json!({"sub":"u","iss":7})), true).is_none());
    assert!(CursorJwt::parse(&jwt(&json!({"sub":"u"})), true).is_some());
    // Not a JWT: accepted without claims only when not strict.
    assert!(CursorJwt::parse("opaque", true).is_none());
    let o = CursorJwt::parse("opaque", false).unwrap();
    assert_eq!((o.subject.clone(), o.unified_key()), (None, None));
    assert!(CursorJwt::parse("  ", false).is_none());
    // Keys: per subject and per kind, never the subject itself.
    let a = CursorJwt::parse(&cursor_jwt("user_a"), true).unwrap();
    let b = CursorJwt::parse(&cursor_jwt("user_b"), true).unwrap();
    let ua = a.unified_key().unwrap();
    assert!(ua.starts_with("xs-") && ua.len() == 19 && !ua.contains("user_a"));
    assert!(a.plan_key().unwrap().starts_with("cp-"));
    assert_ne!(ua, b.unified_key().unwrap());
    assert_ne!(ua[3..], a.plan_key().unwrap()[3..]);
    let other_provider =
        CursorJwt::parse(&jwt(&json!({"sub":"google-oauth2|user_a"})), true).unwrap();
    assert_eq!(other_provider.unified_key(), a.unified_key());
}

// ---------------------------------------------------------------------------------------------
// Parsing
// ---------------------------------------------------------------------------------------------

#[test]
fn pool_answer_full() {
    let a = parse_pool(POOL).unwrap();
    assert!(a.unified);
    assert_eq!(a.prepaid_usd, Some(12.5));
    let w = &a.windows[0];
    assert_eq!(
        (w.id.as_str(), w.label_key.as_str()),
        ("credits", "Weekly limit")
    );
    assert_eq!(w.kind, WindowKind::Weekly);
    assert_eq!(w.used_percent, Some(37.5));
    assert_eq!(w.window_seconds, Some(7 * 86_400));
    // Cursor + GrokBuild are one product (summed); zero shares left out; never own windows.
    assert_eq!(w.detail.as_deref(), Some("Grok Build 33% · Grok Bot 5%"));
    let x = &a.windows[1];
    assert_eq!(
        (x.id.as_str(), x.label_key.as_str()),
        ("additional", "Additional usage")
    );
    assert_eq!(x.detail.as_deref(), Some("$5.00 of $20.00"));
    assert_eq!(x.used_percent, Some(25.0));
    assert_eq!(a.windows.len(), 2);
}

#[test]
fn pool_answer_partial_and_malformed() {
    // No percentage: the product shares are the pool (their sum).
    let a = parse_pool(
        r#"{"config":{"productUsage":[{"product":"Cursor","usagePercent":"4"},
        {"product":"GrokBuild","usagePercent":6}]}}"#,
    )
    .unwrap();
    assert!(!a.unified);
    assert_eq!(a.windows[0].used_percent, Some(10.0));
    assert_eq!(a.windows[0].label_key, "Usage limit");
    assert_eq!(a.windows[0].detail.as_deref(), Some("Grok Build 10%"));
    // Nothing to read: no figure, never 0 %.
    for body in [
        r#"{"config":{}}"#,
        r#"{"config":{"currentPeriod":{"type":"USAGE_PERIOD_TYPE_WEEKLY"},"isUnifiedBillingUser":true}}"#,
        r#"{"config":{"creditUsagePercent":null,"productUsage":"x","additionalUsageLimit":{"limit":{"val":0}}}}"#,
        r#"{"config":{"creditUsagePercent":"NaN","productUsage":[{"usagePercent":4},{"product":7}]}}"#,
    ] {
        assert!(parse_pool(body).unwrap().windows.is_empty(), "{body}");
    }
    // Spend left out by proto3 = $0; a percentage above 100 is clamped.
    let a = parse_pool(
        r#"{"config":{"creditUsagePercent":140,"additionalUsageLimit":{"limit":{"val":1000}}}}"#,
    )
    .unwrap();
    assert_eq!(a.windows[0].used_percent, Some(100.0));
    assert_eq!(a.windows[1].detail.as_deref(), Some("$0.00 of $10.00"));
    for body in ["", "x", "[]", r#"{"other":1}"#, r#"{"config":3}"#] {
        assert!(parse_pool(body).is_err(), "{body}");
    }
}

#[test]
fn period_usage_and_plan_info() {
    let v: serde_json::Value = serde_json::from_str(PERIOD).unwrap();
    let w = parse_period_usage(&v);
    assert_eq!(
        w.iter().map(|w| w.id.as_str()).collect::<Vec<_>>(),
        ["included", "api", "on_demand"]
    );
    assert_eq!(w[0].used_percent, Some(61.0));
    assert_eq!(w[0].kind, WindowKind::Monthly);
    assert_eq!(w[0].resets_at, Some(1_798_761_600));
    assert_eq!(w[0].window_seconds, Some(1_798_761_600 - 1_796_083_200));
    assert_eq!(w[2].detail.as_deref(), Some("$12.50 of $50.00"));
    assert!(parse_period_usage(&json!({})).is_empty());
    assert!(parse_period_usage(
        &json!({"planUsage":{"apiPercentUsed":0},"spendLimitUsage":{"individualLimit":0}})
    )
    .is_empty());
    assert!(parse_period_usage(&json!([1, 2])).is_empty());

    assert_eq!(
        parse_plan_info(&json!({"isMerged":true,"planInfo":{"planName":"PREMIUM"}})),
        Some(grok_build::PlanInfo {
            merged: true,
            plan: Some("Premium".into())
        })
    );
    let p = parse_plan_info(&json!({})).unwrap();
    assert!(!p.merged && p.plan.is_none());
    assert_eq!(parse_plan_info(&json!("x")), None);
    for (raw, label) in [
        ("plus", "Plus"),
        ("Super", "Super"),
        ("ultra", "Ultra"),
        ("pro+", "Pro+"),
        ("pro_plus", "Pro+"),
        ("PRO", "Pro"),
    ] {
        assert_eq!(plan_label(raw).as_deref(), Some(label), "{raw}");
    }
    assert_eq!(plan_label("SuperGrok Business"), None, "unknown: no plan");
}

// ---------------------------------------------------------------------------------------------
// The shared reader
// ---------------------------------------------------------------------------------------------

#[test]
fn unified_read_caches_the_exchange_and_the_billing_answer() {
    let bridge = Bridge::default();
    let token = cursor_jwt("user_cache");
    let j = CursorJwt::parse(&token, true).unwrap();
    let http = unified_script();
    let Lookup::Unified(pool) = bridge.read(&http, &j, NOW) else {
        panic!("unified expected");
    };
    assert_eq!(pool.plan.as_deref(), Some("Premium"));
    assert_eq!(pool.key, j.unified_key());
    // Each host got only its own token; Connect headers on the RPC.
    let reqs = http.requests();
    assert_eq!(reqs.len(), 3);
    for r in &reqs {
        let expect = if r.url.starts_with(GROK_BILLING_URL) {
            "xai-minted-s3cret"
        } else {
            token.as_str()
        };
        assert_eq!(token_of(r), Some(expect), "{}", r.url);
    }
    assert_eq!(reqs[0].header_value("connect-protocol-version"), Some("1"));
    assert_eq!(reqs[1].header_value("x-cursor-client-type"), Some("cli"));
    assert!(
        !format!("{pool:?} {reqs:?}").contains("s3cret"),
        "Debug redacts"
    );
    // Within the billing TTL: nothing sent. Later: the billing only (plan info cached 1 h).
    http.clear();
    assert!(matches!(
        bridge.read(&http, &j, NOW + 10),
        Lookup::Unified(_)
    ));
    assert!(http.requests().is_empty());
    assert!(matches!(
        bridge.read(&http, &j, NOW + 300),
        Lookup::Unified(_)
    ));
    assert_eq!(http.requests().len(), 1);
    assert_eq!(http.count(GROK_BILLING_URL), 1);
    // Plan info renews after its TTL; the minted token lives until shortly before it expires.
    http.clear();
    assert!(matches!(
        bridge.read(&http, &j, NOW + 3_700),
        Lookup::Unified(_)
    ));
    assert_eq!(
        (http.count(PLAN_INFO_URL), http.count(XAI_TOKEN_URL)),
        (1, 0)
    );
    http.clear();
    assert!(matches!(
        bridge.read(&http, &j, NOW + 21_600 - 200),
        Lookup::Unified(_)
    ));
    assert_eq!(
        http.count(XAI_TOKEN_URL),
        1,
        "expired token: one new exchange"
    );
}

#[test]
fn unified_by_billing_flag_or_merged_plan() {
    let j = CursorJwt::parse(&cursor_jwt("user_flag"), true).unwrap();
    let http = Script::new()
        .on(PLAN_INFO_URL, 200, PLAN_LEGACY)
        .on(XAI_TOKEN_URL, 200, TOKEN)
        .on(GROK_BILLING_URL, 200, POOL);
    assert!(matches!(
        Bridge::default().read(&http, &j, NOW),
        Lookup::Unified(_)
    ));
    let http = Script::new()
        .on(PLAN_INFO_URL, 200, PLAN_MERGED)
        .on(XAI_TOKEN_URL, 200, TOKEN)
        .on(GROK_BILLING_URL, 200, NOT_UNIFIED_POOL);
    let Lookup::Unified(p) = Bridge::default().read(&http, &j, NOW) else {
        panic!()
    };
    assert_eq!(p.windows[0].label_key, "Monthly limit");
}

#[test]
fn not_unified_is_remembered() {
    let bridge = Bridge::default();
    let j = CursorJwt::parse(&cursor_jwt("user_legacy"), true).unwrap();
    let http = Script::new()
        .on(PLAN_INFO_URL, 200, PLAN_LEGACY)
        .on(XAI_TOKEN_URL, 200, TOKEN)
        .on(GROK_BILLING_URL, 200, NOT_UNIFIED_POOL);
    assert_eq!(
        bridge.read(&http, &j, NOW),
        Lookup::NotUnified {
            plan: Some("Pro".into())
        }
    );
    http.clear();
    assert_eq!(
        bridge.read(&http, &j, NOW + 600),
        Lookup::NotUnified {
            plan: Some("Pro".into())
        }
    );
    assert!(http.requests().is_empty(), "verdict cached");
    assert!(matches!(
        bridge.read(&http, &j, NOW + 3_700),
        Lookup::NotUnified { .. }
    ));
    assert!(!http.requests().is_empty(), "checked again after an hour");
}

#[test]
fn exchange_refusals() {
    let j = CursorJwt::parse(&cursor_jwt("user_refused"), true).unwrap();
    // 401 on plan info or on the exchange: the Cursor session is refused.
    let http = Script::new().on(PLAN_INFO_URL, 401, "");
    assert_eq!(Bridge::default().read(&http, &j, NOW), Lookup::Rejected);
    assert_eq!(http.requests().len(), 1);
    let http = Script::new()
        .on(PLAN_INFO_URL, 200, PLAN_MERGED)
        .on(XAI_TOKEN_URL, 403, "");
    assert_eq!(Bridge::default().read(&http, &j, NOW), Lookup::Rejected);
    let http = Script::new().on(
        PLAN_INFO_URL,
        200,
        r#"{"code":"unauthenticated","message":"x"}"#,
    );
    assert_eq!(Bridge::default().read(&http, &j, NOW), Lookup::Rejected);
    // use_browser_sign_in: sign in again when merged; the legacy meter when not.
    let http = Script::new()
        .on(PLAN_INFO_URL, 200, PLAN_MERGED)
        .on(XAI_TOKEN_URL, 200, BROWSER);
    let bridge = Bridge::default();
    assert_eq!(bridge.read(&http, &j, NOW), Lookup::SignInAgain);
    http.clear();
    assert_eq!(bridge.read(&http, &j, NOW + 60), Lookup::SignInAgain);
    assert_eq!(http.count(XAI_TOKEN_URL), 0, "no new exchange for an hour");
    let http = Script::new()
        .on(PLAN_INFO_URL, 200, PLAN_LEGACY)
        .on(XAI_TOKEN_URL, 200, BROWSER);
    assert_eq!(
        Bridge::default().read(&http, &j, NOW),
        Lookup::NotUnified {
            plan: Some("Pro".into())
        }
    );
    // Odd or failed answers: a failure, never a guess.
    for (status, body) in [
        (200, "{}"),
        (200, "x"),
        (200, r#"{"outcome":"token"}"#),
        (500, ""),
    ] {
        let http =
            Script::new()
                .on(PLAN_INFO_URL, 200, PLAN_MERGED)
                .on(XAI_TOKEN_URL, status, body);
        assert!(
            matches!(Bridge::default().read(&http, &j, NOW), Lookup::Failed(_)),
            "{body}"
        );
    }
}

#[test]
fn exchange_429_backs_off() {
    let bridge = Bridge::default();
    let j = CursorJwt::parse(&cursor_jwt("user_429"), true).unwrap();
    let http = Script::new()
        .on(PLAN_INFO_URL, 200, PLAN_MERGED)
        .on_response(
            XAI_TOKEN_URL,
            HttpResponse::new(429, Vec::new()).with_header("Retry-After", "60"),
        );
    let Lookup::RateLimited { until } = bridge.read(&http, &j, NOW) else {
        panic!()
    };
    assert_eq!(until, NOW + 900, "at least 15 min, more than Retry-After");
    http.clear();
    assert_eq!(
        bridge.read(&http, &j, NOW + 600),
        Lookup::RateLimited { until }
    );
    assert_eq!(http.count(XAI_TOKEN_URL), 0, "no hammering");
    // The next 429 waits twice as long.
    let Lookup::RateLimited { until } = bridge.read(&http, &j, NOW + 1_000) else {
        panic!()
    };
    assert_eq!(until, NOW + 1_000 + 1_800);
}

#[test]
fn revoked_minted_token_is_exchanged_again_once() {
    let bridge = Bridge::default();
    let j = CursorJwt::parse(&cursor_jwt("user_revoked"), true).unwrap();
    // A token minted earlier (cached), then revoked: one new exchange, one more try.
    let http = Script::new()
        .on(PLAN_INFO_URL, 200, PLAN_MERGED)
        .on(XAI_TOKEN_URL, 200, TOKEN)
        .on(GROK_BILLING_URL, 200, POOL)
        .on(GROK_BILLING_URL, 401, "")
        .on(GROK_BILLING_URL, 200, POOL);
    assert!(matches!(bridge.read(&http, &j, NOW), Lookup::Unified(_)));
    assert!(matches!(
        bridge.read(&http, &j, NOW + 300),
        Lookup::Unified(_)
    ));
    assert_eq!(
        (http.count(XAI_TOKEN_URL), http.count(GROK_BILLING_URL)),
        (2, 3)
    );
    // A token minted just now refused: the refusal, no second token in the same refresh.
    let http = Script::new()
        .on(PLAN_INFO_URL, 200, PLAN_MERGED)
        .on(XAI_TOKEN_URL, 200, TOKEN)
        .on(GROK_BILLING_URL, 401, "");
    assert_eq!(Bridge::default().read(&http, &j, NOW), Lookup::Rejected);
    assert_eq!(
        (http.count(XAI_TOKEN_URL), http.count(GROK_BILLING_URL)),
        (1, 1)
    );
}

#[test]
fn billing_refusing_every_token_is_bounded() {
    // Merged account whose minted tokens are always refused, refreshed every 5 min for 2 h.
    let bridge = Bridge::default();
    let j = CursorJwt::parse(&cursor_jwt("user_double_refusal"), true).unwrap();
    let http = Script::new()
        .on(PLAN_INFO_URL, 200, PLAN_MERGED)
        .on(XAI_TOKEN_URL, 200, TOKEN)
        .on(GROK_BILLING_URL, 401, "");
    for step in 0..24 {
        // The status never alternates: always the refusal, waiting or not.
        assert_eq!(
            bridge.read(&http, &j, NOW + step * 300),
            Lookup::Rejected,
            "{step}"
        );
    }
    let exchanges = http.count(XAI_TOKEN_URL);
    assert!((2..=5).contains(&exchanges), "{exchanges} exchanges in 2 h");
    // A refused exchange: same outcome while waiting (not an error in between).
    let bridge = Bridge::default();
    let http = Script::new()
        .on(PLAN_INFO_URL, 200, PLAN_MERGED)
        .on(XAI_TOKEN_URL, 401, "");
    for step in 0..6 {
        assert_eq!(bridge.read(&http, &j, NOW + step * 60), Lookup::Rejected);
    }
    assert_eq!(
        http.count(XAI_TOKEN_URL),
        2,
        "refusal backs off (5 min, then 10)"
    );
}

#[test]
fn a_legacy_account_costs_one_check_an_hour_whatever_fails() {
    let not_unified = NOT_UNIFIED_POOL;
    type Routes = Vec<(&'static str, u16, &'static str)>;
    let cases: Vec<(&str, Routes)> = vec![
        ("500", vec![(XAI_TOKEN_URL, 500, "")]),
        ("429", vec![(XAI_TOKEN_URL, 429, "")]),
        ("401", vec![(XAI_TOKEN_URL, 401, "")]),
        ("403", vec![(XAI_TOKEN_URL, 403, "")]),
        ("browser", vec![(XAI_TOKEN_URL, 200, BROWSER)]),
        ("odd", vec![(XAI_TOKEN_URL, 200, "{}")]),
        (
            "bill500",
            vec![(XAI_TOKEN_URL, 200, TOKEN), (GROK_BILLING_URL, 500, "")],
        ),
        (
            "bill403",
            vec![(XAI_TOKEN_URL, 200, TOKEN), (GROK_BILLING_URL, 403, "")],
        ),
        (
            "bill429",
            vec![(XAI_TOKEN_URL, 200, TOKEN), (GROK_BILLING_URL, 429, "")],
        ),
        (
            "billodd",
            vec![(XAI_TOKEN_URL, 200, TOKEN), (GROK_BILLING_URL, 200, "[]")],
        ),
        (
            "notunified",
            vec![
                (XAI_TOKEN_URL, 200, TOKEN),
                (GROK_BILLING_URL, 200, not_unified),
            ],
        ),
    ];
    for (name, routes) in cases {
        let bridge = Bridge::default();
        let j = CursorJwt::parse(&cursor_jwt(&format!("user_legacy_{name}")), true).unwrap();
        let mut http = Script::new().on(PLAN_INFO_URL, 200, PLAN_LEGACY);
        for (url, status, body) in routes {
            http = http.on(url, status, body);
        }
        for step in 0..12 {
            assert_eq!(
                bridge.read(&http, &j, NOW + step * 300),
                Lookup::NotUnified {
                    plan: Some("Pro".into())
                },
                "{name} {step}"
            );
        }
        assert_eq!(
            http.count(XAI_TOKEN_URL),
            1,
            "{name}: one exchange in the hour"
        );
        assert!(http.count(GROK_BILLING_URL) <= 1, "{name}");
        assert_eq!(http.count(PLAN_INFO_URL), 1, "{name}");
    }
}

#[test]
fn a_prior_unified_verdict_stands_through_failures() {
    // Unified through isUnifiedBillingUser alone (GetPlanInfo: not merged).
    let bridge = Bridge::default();
    let j = CursorJwt::parse(&cursor_jwt("user_flag_only"), true).unwrap();
    let ok = Script::new()
        .on(PLAN_INFO_URL, 200, PLAN_LEGACY)
        .on(XAI_TOKEN_URL, 200, TOKEN)
        .on(GROK_BILLING_URL, 200, POOL);
    assert!(matches!(bridge.read(&ok, &j, NOW), Lookup::Unified(_)));
    // Hours later (verdict older than VERDICT_TTL, token expired): failures stay failures.
    let later = NOW + 30_000;
    for (status, body) in [(500, ""), (429, ""), (200, "{}")] {
        let http =
            Script::new()
                .on(PLAN_INFO_URL, 200, PLAN_LEGACY)
                .on(XAI_TOKEN_URL, status, body);
        let got = Bridge::read(&bridge, &http, &j, later);
        assert!(
            matches!(got, Lookup::Failed(_) | Lookup::RateLimited { .. }),
            "{status}: {got:?}"
        );
    }
    let http = Script::new()
        .on(PLAN_INFO_URL, 200, PLAN_LEGACY)
        .on(XAI_TOKEN_URL, 200, TOKEN)
        .on(GROK_BILLING_URL, 500, "");
    let bridge = Bridge::default();
    assert!(matches!(bridge.read(&ok, &j, NOW), Lookup::Unified(_)));
    assert!(matches!(
        bridge.read(&http, &j, NOW + 60),
        Lookup::Failed(_)
    ));
    // An answer that disproves it (billing says not unified, plan not merged) decides.
    let http = Script::new()
        .on(PLAN_INFO_URL, 200, PLAN_LEGACY)
        .on(XAI_TOKEN_URL, 200, TOKEN)
        .on(GROK_BILLING_URL, 200, NOT_UNIFIED_POOL);
    assert!(matches!(
        bridge.read(&http, &j, NOW + 120),
        Lookup::NotUnified { .. }
    ));
    assert!(!bridge.known_unified(&j));
}

#[test]
fn case_c_with_a_refused_xai_side_shows_the_cursor_plan() {
    for (name, extra) in [
        ("x403", vec![(XAI_TOKEN_URL, 403, "")]),
        (
            "b403",
            vec![(XAI_TOKEN_URL, 200, TOKEN), (GROK_BILLING_URL, 403, "")],
        ),
    ] {
        let (_root, env) =
            grok_env(json!({"cursor::session": {"key": cursor_jwt(&format!("user_c_{name}"))}}));
        let mut script =
            Script::new()
                .on(PLAN_INFO_URL, 200, PLAN_LEGACY)
                .on(PERIOD_USAGE_URL, 200, PERIOD);
        for (url, status, body) in extra {
            script = script.on(url, status, body);
        }
        let r = fetch(&env, Arc::new(script), NOW, None);
        assert_eq!(r.status, ReadingStatus::Fresh, "{name}");
        assert_eq!(r.headline_percent(), Some(61.0), "{name}");
        assert!(r.pool_key.as_deref().is_some_and(|k| k.starts_with("cp-")));
    }
}

#[test]
fn billing_failures() {
    let j = CursorJwt::parse(&cursor_jwt("user_billfail"), true).unwrap();
    let http = Script::new()
        .on(PLAN_INFO_URL, 200, PLAN_MERGED)
        .on(XAI_TOKEN_URL, 200, TOKEN)
        .on(GROK_BILLING_URL, 429, "");
    assert!(matches!(
        Bridge::default().read(&http, &j, NOW),
        Lookup::RateLimited { .. }
    ));
    let http = Script::new()
        .on(PLAN_INFO_URL, 200, PLAN_MERGED)
        .on(XAI_TOKEN_URL, 200, TOKEN)
        .on(GROK_BILLING_URL, 200, r#"{"no":"config"}"#);
    assert!(matches!(
        Bridge::default().read(&http, &j, NOW),
        Lookup::Failed(_)
    ));
    // A redirect is not followed: a failure.
    let http = Script::new()
        .on(PLAN_INFO_URL, 200, PLAN_MERGED)
        .on(XAI_TOKEN_URL, 200, TOKEN)
        .on(GROK_BILLING_URL, 302, "");
    assert_eq!(
        Bridge::default().read(&http, &j, NOW),
        Lookup::Failed("HTTP 302".into())
    );
    assert_eq!(http.requests().len(), 3);
}

// ---------------------------------------------------------------------------------------------
// The Grok provider, cases (a)–(d)
// ---------------------------------------------------------------------------------------------

fn grok_env(entries: serde_json::Value) -> (tempfile::TempDir, Env) {
    let root = tempfile::tempdir().unwrap();
    let env = Env::for_test(root.path()).with_var(NO_SPAWN_ENV, "1");
    let path = env.home_path(".grok/auth.json");
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(&path, entries.to_string()).unwrap();
    (root, env)
}

fn fetch(env: &Env, http: Arc<Script>, now: i64, previous: Option<Reading>) -> Reading {
    let mut ctx = FetchContext::new(now, http, env.clone());
    ctx.previous = previous;
    GrokProvider.fetch(&grok_account(), &ctx)
}

fn grok_account() -> Account {
    let mut a = Account::new(ProviderKind::Grok, "Grok");
    a.id = "grok-1".into();
    a
}

fn legacy_entry() -> serde_json::Value {
    json!({"key":"xai-legacy-s3cret","email":"me@x.test","expires_at":"2099-01-01T00:00:00Z"})
}

#[test]
fn case_a_unified_weekly_pool() {
    let token = cursor_jwt("user_case_a");
    let (_root, env) = grok_env(json!({
        "cursor::session": {"key": token},
        "https://auth.x.ai::c": legacy_entry(),
    }));
    let http = Arc::new(unified_script());
    let r = fetch(&env, http.clone(), NOW, None);
    assert_eq!(r.status, ReadingStatus::Fresh);
    assert_eq!(r.headline().map(|w| w.id.as_str()), Some("credits"));
    assert_eq!(r.headline_percent(), Some(37.5));
    assert_eq!(r.plan.as_deref(), Some("Premium"));
    assert!(r.pool_key.as_deref().is_some_and(|k| k.starts_with("xs-")));
    assert_eq!(
        r.note.as_deref(),
        Some("Premium · via Grok Build · $12.50 prepaid")
    );
    // The legacy session is not used, and the CLI is not run.
    assert!(http
        .requests()
        .iter()
        .all(|q| token_of(q) != Some("xai-legacy-s3cret")));
    let dump = format!("{r:?}");
    assert!(!dump.contains("s3cret") && !dump.contains(&token));
    // Never "SuperGrok" from the CLI's cache for a unified account.
    let settings = env.home_path(".grok/settings_cache.json");
    std::fs::write(
        &settings,
        r#"{"payload":{"settings":{"subscription_tier_display":"SuperGrok"}}}"#,
    )
    .unwrap();
    let mut filled = r.clone();
    filled.plan = None;
    GrokProvider
        .local_identity(&grok_account(), &env)
        .fill(&mut filled);
    assert_eq!(filled.plan, None);
    assert_eq!(filled.identity.as_deref(), Some("me@x.test"));
}

#[test]
fn case_b_not_unified_with_a_legacy_entry_reads_supergrok() {
    let (_root, env) = grok_env(json!({
        "cursor::session": {"key": cursor_jwt("user_case_b")},
        "https://auth.x.ai::c": legacy_entry(),
    }));
    let legacy = r#"{"config":{"creditUsagePercent":8,"productUsage":[{"product":"GrokBuild","usagePercent":8}]}}"#;
    let http = Arc::new(
        Script::new()
            .on(PLAN_INFO_URL, 200, PLAN_LEGACY)
            .on(XAI_TOKEN_URL, 200, BROWSER)
            .on(GROK_BILLING_URL, 200, legacy),
    );
    let r = fetch(&env, http.clone(), NOW, None);
    assert_eq!(r.status, ReadingStatus::Fresh);
    assert_eq!(r.headline_percent(), Some(8.0));
    assert_eq!(r.pool_key, None, "a SuperGrok meter never merges");
    assert_eq!(r.note.as_deref(), Some("me@x.test · via Grok CLI"));
    let billing: Vec<_> = http
        .requests()
        .into_iter()
        .filter(|q| q.url.starts_with(GROK_BILLING_URL))
        .collect();
    assert_eq!(billing.len(), 1);
    assert_eq!(token_of(&billing[0]), Some("xai-legacy-s3cret"));
    assert_eq!(
        billing[0].header_value("x-xai-token-auth"),
        Some("xai-grok-cli")
    );
}

#[test]
fn case_c_not_unified_without_legacy_reads_the_cursor_plan() {
    let (_root, env) = grok_env(json!({"cursor::session": {"key": cursor_jwt("user_case_c")}}));
    let http = Arc::new(
        Script::new()
            .on(PLAN_INFO_URL, 200, PLAN_LEGACY)
            .on(XAI_TOKEN_URL, 200, BROWSER)
            .on(PERIOD_USAGE_URL, 200, PERIOD),
    );
    let r = fetch(&env, http.clone(), NOW, None);
    assert_eq!(r.status, ReadingStatus::Fresh);
    assert_eq!(r.headline().map(|w| w.id.as_str()), Some("included"));
    assert_eq!(r.headline_percent(), Some(61.0));
    assert_eq!(r.plan.as_deref(), Some("Pro"));
    assert!(r.pool_key.as_deref().is_some_and(|k| k.starts_with("cp-")));
    assert_eq!(r.note.as_deref(), Some("Pro · Cursor plan via Grok CLI"));
    assert_eq!(http.count(GROK_BILLING_URL), 0);
    // Steady state: the monthly usage only (verdict cached).
    http.clear();
    let r2 = fetch(&env, http.clone(), NOW + 300, Some(r));
    assert_eq!(r2.status, ReadingStatus::Fresh);
    assert_eq!(http.requests().len(), 1);
    assert_eq!(http.count(PERIOD_USAGE_URL), 1);
}

#[test]
fn case_d_refused_session() {
    // With a legacy entry: that meter.
    let (_root, env) = grok_env(json!({
        "cursor::session": {"key": cursor_jwt("user_case_d1")},
        "https://auth.x.ai::c": legacy_entry(),
    }));
    let http = Arc::new(Script::new().on(PLAN_INFO_URL, 401, "").on(
        GROK_BILLING_URL,
        200,
        r#"{"config":{"creditUsagePercent":9}}"#,
    ));
    let r = fetch(&env, http, NOW, None);
    assert_eq!(
        (r.status.clone(), r.headline_percent()),
        (ReadingStatus::Fresh, Some(9.0))
    );
    assert_eq!(r.pool_key, None);
    // Without: signed out with the "Run grok login" note.
    for (plan, exchange) in [(401, TOKEN), (200, BROWSER)] {
        // A fresh subject per round (the process-wide cache remembers answers per subject).
        let sub = format!("user_case_d2_{plan}");
        let (_root, env) = grok_env(json!({"cursor::session": {"key": cursor_jwt(&sub)}}));
        let http = Arc::new(Script::new().on(PLAN_INFO_URL, plan, PLAN_MERGED).on(
            XAI_TOKEN_URL,
            200,
            exchange,
        ));
        let r = fetch(&env, http, NOW, None);
        assert_eq!(r.status, ReadingStatus::SignedOut);
        assert_eq!(r.note.as_deref(), Some(crate::grok::NOTE_SIGNED_OUT));
    }
}

#[test]
fn exchange_429_keeps_the_last_reading() {
    let (_root, env) = grok_env(json!({"cursor::session": {"key": cursor_jwt("user_keep429")}}));
    let ok = Arc::new(unified_script());
    let first = fetch(&env, ok, NOW, None);
    assert_eq!(first.status, ReadingStatus::Fresh);
    // Hours later the token has expired and the exchange is rate limited.
    let limited = Arc::new(Script::new().on(PLAN_INFO_URL, 200, PLAN_MERGED).on(
        XAI_TOKEN_URL,
        429,
        "",
    ));
    let r = fetch(&env, limited, NOW + 30_000, Some(first.clone()));
    assert!(matches!(
        r.status,
        ReadingStatus::RateLimited { until: Some(_) }
    ));
    assert_eq!(r.fetched_at, NOW, "the last reading stands");
    assert_eq!(r.headline_percent(), Some(37.5));
    assert_eq!(r.pool_key, first.pool_key);
}

#[test]
fn foreign_issuer_session_is_never_sent() {
    let foreign = jwt(&json!({"sub":"auth0|user_foreign","iss":"https://idp.corp.test"}));
    let (_root, env) = grok_env(json!({
        "cursor::session": {"key": foreign},
        "https://auth.x.ai::c": legacy_entry(),
    }));
    let http = Arc::new(Script::new().on(
        GROK_BILLING_URL,
        200,
        r#"{"config":{"creditUsagePercent":2}}"#,
    ));
    let r = fetch(&env, http.clone(), NOW, None);
    assert_eq!(r.headline_percent(), Some(2.0));
    assert!(http
        .requests()
        .iter()
        .all(|q| token_of(q) != Some(foreign.as_str())));
    assert!(http
        .requests()
        .iter()
        .all(|q| q.url.starts_with(GROK_BILLING_URL)));
}

#[test]
fn unified_without_a_figure_is_empty_not_zero() {
    let (_root, env) = grok_env(json!({"cursor::session": {"key": cursor_jwt("user_nofig")}}));
    let http = Arc::new(
        Script::new()
            .on(PLAN_INFO_URL, 200, PLAN_MERGED)
            .on(XAI_TOKEN_URL, 200, TOKEN)
            .on(
                GROK_BILLING_URL,
                200,
                r#"{"config":{"isUnifiedBillingUser":true}}"#,
            ),
    );
    let r = fetch(&env, http, NOW, None);
    assert_eq!(r.status, ReadingStatus::Empty);
    assert_eq!(r.headline_percent(), None);
    assert!(r.pool_key.is_some());
}

#[test]
fn auth_file_path_is_only_read() {
    // Nothing is written next to the CLI's files.
    let (root, env) = grok_env(json!({"cursor::session": {"key": cursor_jwt("user_ro")}}));
    let before = std::fs::read_to_string(env.home_path(".grok/auth.json")).unwrap();
    let _ = fetch(&env, Arc::new(unified_script()), NOW, None);
    assert_eq!(
        std::fs::read_to_string(env.home_path(".grok/auth.json")).unwrap(),
        before
    );
    let files: Vec<_> = std::fs::read_dir(Path::new(&root.path().join("home/.grok")))
        .unwrap()
        .collect();
    assert_eq!(files.len(), 1);
}
