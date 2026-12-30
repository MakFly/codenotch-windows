//! Usage pools read by more than one account.
//!
//! Since the Cursor desktop app became Grok Build, one subscription can be read from two
//! accounts: the Grok CLI (provider `grok`) and the desktop app (provider `cursor`). Their
//! providers then put an opaque [`Reading::pool_key`] on the readings, and two enabled
//! Grok/Cursor accounts with the same key are shown as ONE ring. Everything that draws a ring, a
//! taskbar or tray entry or a hover card, raises an alert (threshold, forecast, reset) or a
//! notification, or sends a reading to Teams asks [`shared_pools`] (through
//! [`crate::Snapshot::shared_pools`]), so nothing is shown or alerted twice. Accounts are never
//! deleted, disabled or reordered by this: the Accounts page keeps both rows.
//!
//! A key is `<kind prefix><16 hex>`: [`UNIFIED_PREFIX`] for the weekly X Subscription pool (its
//! Grok account is shown), [`CURSOR_PLAN_PREFIX`] for a legacy Cursor plan seen from both the CLI
//! and the desktop app (its Cursor account is shown). The hex part is a hash of the account
//! subject and the pool kind, so different subjects never merge. A legacy xAI / SuperGrok meter
//! has no key and never merges.

use crate::config::Account;
use crate::model::{AccountView, ProviderKind, Reading, ReadingStatus};
use std::collections::BTreeMap;

/// Key prefix of the unified weekly pool (X Subscription), shown by the Grok account.
pub const UNIFIED_PREFIX: &str = "xs-";
/// Key prefix of a legacy Cursor plan read from both the CLI and the desktop app, shown by the
/// Cursor account.
pub const CURSOR_PLAN_PREFIX: &str = "cp-";
/// Product name of the unified pool (ring label while the account keeps its default name).
pub const UNIFIED_PRODUCT: &str = "Grok Build";

/// `key` is the unified weekly pool.
pub fn is_unified(key: &str) -> bool {
    key.starts_with(UNIFIED_PREFIX)
}

/// The reading measures the unified weekly pool.
pub fn reading_is_unified(reading: Option<&Reading>) -> bool {
    reading
        .and_then(|r| r.pool_key.as_deref())
        .is_some_and(is_unified)
}

/// The provider whose account is shown for this kind of pool; `None` for a key of an unknown
/// kind (never merged).
pub fn preferred_provider(key: &str) -> Option<ProviderKind> {
    if key.starts_with(UNIFIED_PREFIX) {
        Some(ProviderKind::Grok)
    } else if key.starts_with(CURSOR_PLAN_PREFIX) {
        Some(ProviderKind::Cursor)
    } else {
        None
    }
}

/// Providers whose accounts may share a pool.
pub fn can_share(provider: &ProviderKind) -> bool {
    matches!(provider, ProviderKind::Grok | ProviderKind::Cursor)
}

/// One account as the merge rule sees it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Member<'a> {
    pub id: &'a str,
    pub provider: &'a ProviderKind,
    pub enabled: bool,
    /// Pool key of its latest reading (kept through transient failures, see [`keep_pool_key`]).
    pub key: Option<&'a str>,
    /// Its latest reading is good ([`is_good`]).
    pub good: bool,
    /// The user hid it from the notch (`hiddenAccounts`).
    pub notch_hidden: bool,
}

/// The merge rule. `members` in config order. Returns hidden account id → id of the account
/// shown in its place.
///
/// Enabled Grok/Cursor accounts with the same pool key of a known kind form a group; one of
/// them is shown: one the user left visible on the notch before one hidden from it, then a
/// member with a good reading before one without, then the kind's preferred provider (Grok for
/// the unified pool, Cursor for a legacy Cursor plan), then config order. (All hidden: the pool
/// has no notch ring; the tray still lists the one chosen.)
/// Disabled (or removed) accounts are not members, so the other one is shown.
pub fn shown_in_place_of(members: &[Member<'_>]) -> BTreeMap<String, String> {
    let mut groups: BTreeMap<&str, Vec<(usize, &Member<'_>)>> = BTreeMap::new();
    for (i, m) in members.iter().enumerate() {
        if !m.enabled || !can_share(m.provider) {
            continue;
        }
        let Some(key) = m.key.filter(|k| preferred_provider(k).is_some()) else {
            continue;
        };
        groups.entry(key).or_default().push((i, m));
    }
    let mut out = BTreeMap::new();
    for (key, list) in groups {
        if list.len() < 2 {
            continue;
        }
        let preferred = preferred_provider(key);
        let Some((_, shown)) = list.iter().min_by_key(|(i, m)| {
            (
                m.notch_hidden,
                !m.good,
                Some(m.provider) != preferred.as_ref(),
                *i,
            )
        }) else {
            continue;
        };
        for (_, m) in &list {
            if m.id != shown.id {
                out.insert(m.id.to_string(), shown.id.to_string());
            }
        }
    }
    out
}

/// [`shown_in_place_of`] over the account views (config order), none hidden from the notch.
pub fn shared_pools(views: &[AccountView]) -> BTreeMap<String, String> {
    shared_pools_hidden(views, &[])
}

/// [`shown_in_place_of`] over the account views (config order); `notch_hidden` = the ids the
/// user hid from the notch (`Settings::hidden_accounts`).
pub fn shared_pools_hidden(
    views: &[AccountView],
    notch_hidden: &[String],
) -> BTreeMap<String, String> {
    let members: Vec<Member<'_>> = views
        .iter()
        .map(|v| Member {
            id: &v.account.id,
            provider: &v.account.provider,
            enabled: v.account.enabled,
            key: v.reading.as_ref().and_then(|r| r.pool_key.as_deref()),
            good: is_good(v.reading.as_ref()),
            notch_hidden: notch_hidden.contains(&v.account.id),
        })
        .collect();
    shown_in_place_of(&members)
}

/// A reading with figures that did not fail: fresh, or stale without an error (restored at
/// start-up). Failed, rate-limited, signed-out and empty readings are not good.
pub fn is_good(reading: Option<&Reading>) -> bool {
    reading.is_some_and(|r| {
        !r.windows.is_empty()
            && match r.status {
                ReadingStatus::Fresh => true,
                ReadingStatus::Stale => r.error.is_none(),
                _ => false,
            }
    })
}

/// Keep the last known relation: a reading that proves nothing about the pool (failed, rate
/// limited, signed out, carried over) and carries no key takes the previous reading's key, so a
/// transient failure never splits a shared ring in two. A fresh, empty or not-installed reading
/// decides (its key, or none).
pub fn keep_pool_key(previous: Option<&Reading>, reading: &mut Reading) {
    if reading.pool_key.is_some()
        || matches!(
            reading.status,
            ReadingStatus::Fresh | ReadingStatus::Empty | ReadingStatus::NotInstalled
        )
    {
        return;
    }
    if let Some(prev) = previous.filter(|p| p.account_id == reading.account_id) {
        reading.pool_key.clone_from(&prev.pool_key);
    }
}

/// The account still has the name it was created with (empty, or the provider's name).
pub fn has_default_name(account: &Account) -> bool {
    let name = account.name.trim();
    name.is_empty() || name.eq_ignore_ascii_case(account.provider.display_name())
}

/// Product name for titles ("Grok Build Usage", "Grok Build renewed"): "Grok Build" for a
/// reading of the unified pool, else the provider's name.
pub fn product_name<'a>(provider: &'a ProviderKind, reading: Option<&Reading>) -> &'a str {
    if can_share(provider) && reading_is_unified(reading) {
        UNIFIED_PRODUCT
    } else {
        provider.display_name()
    }
}

/// Name of an account on rings, tray entries and alerts: a name the user typed always wins; an
/// account that keeps its default name and reads the unified pool is "Grok Build"; otherwise
/// its name (the provider's when empty).
pub fn shown_name(account: &Account, reading: Option<&Reading>) -> String {
    if has_default_name(account) {
        return product_name(&account.provider, reading).to_string();
    }
    account.name.trim().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{LimitWindow, WindowKind};

    const U: &str = "xs-00112233aabbccdd";
    const U2: &str = "xs-ffeeddcc99887766";
    const C: &str = "cp-00112233aabbccdd";

    fn view(
        provider: ProviderKind,
        name: &str,
        key: Option<&str>,
        status: ReadingStatus,
    ) -> AccountView {
        let account = Account::new(provider, name);
        let mut r = Reading::fresh(
            &account,
            10,
            vec![LimitWindow::new("credits", "Weekly limit", WindowKind::Weekly).used(40.0)],
        );
        r.status = status;
        r.pool_key = key.map(str::to_string);
        let mut v = AccountView::new(account);
        v.reading = Some(r);
        v
    }

    fn ids(views: &[AccountView], map: &BTreeMap<String, String>) -> Vec<(usize, usize)> {
        let pos = |id: &str| views.iter().position(|v| v.account.id == id).unwrap();
        map.iter().map(|(h, s)| (pos(h), pos(s))).collect()
    }

    #[test]
    fn merge_rule_matrix() {
        use ProviderKind::{Claude, Cursor, Grok};
        use ReadingStatus::{Error, Fresh, SignedOut, Stale};
        // Same unified subject: one ring, the Grok account shown (whatever the order).
        let v = [
            view(Cursor, "Cursor", Some(U), Fresh),
            view(Grok, "Grok", Some(U), Fresh),
        ];
        assert_eq!(ids(&v, &shared_pools(&v)), [(0, 1)]);
        // Same legacy Cursor plan: the Cursor account is shown.
        let v = [
            view(Grok, "Grok", Some(C), Fresh),
            view(Cursor, "Cursor", Some(C), Fresh),
        ];
        assert_eq!(ids(&v, &shared_pools(&v)), [(0, 1)]);
        // Different subjects, different kinds, no key: never merged.
        for (a, b) in [
            (Some(U), Some(U2)),
            (Some(U), Some(C)),
            (None, None),
            (Some(U), None),
        ] {
            let v = [
                view(Grok, "Grok", a, Fresh),
                view(Cursor, "Cursor", b, Fresh),
            ];
            assert!(shared_pools(&v).is_empty(), "{a:?} {b:?}");
        }
        // Other providers and unknown kinds never merge.
        let v = [
            view(Claude, "C", Some(U), Fresh),
            view(Grok, "Grok", Some(U), Fresh),
        ];
        assert!(shared_pools(&v).is_empty());
        let v = [
            view(Cursor, "x", Some("zz-1"), Fresh),
            view(Grok, "y", Some("zz-1"), Fresh),
        ];
        assert!(shared_pools(&v).is_empty());
        // Disabled primary: nothing hidden, the other one is shown alone.
        let mut v = [
            view(Grok, "Grok", Some(U), Fresh),
            view(Cursor, "Cursor", Some(U), Fresh),
        ];
        v[0].account.enabled = false;
        assert!(shared_pools(&v).is_empty());
        // Failing (or signed-out) primary while the other is good: the other is shown.
        for bad in [Error, SignedOut] {
            let mut v = [
                view(Grok, "Grok", Some(U), bad.clone()),
                view(Cursor, "Cursor", Some(U), Fresh),
            ];
            v[0].reading.as_mut().unwrap().error = Some("HTTP 500".into());
            assert_eq!(ids(&v, &shared_pools(&v)), [(0, 1)], "{bad:?}");
        }
        // Carried stale reading with an error is failing; a restored one (no error) is good.
        let mut v = [
            view(Grok, "Grok", Some(U), Stale),
            view(Cursor, "Cursor", Some(U), Fresh),
        ];
        v[0].reading.as_mut().unwrap().error = Some("HTTP 500".into());
        assert_eq!(ids(&v, &shared_pools(&v)), [(0, 1)]);
        v[0].reading.as_mut().unwrap().error = None;
        assert_eq!(ids(&v, &shared_pools(&v)), [(1, 0)]);
        // Both failing: the preferred one stays shown.
        let v = [
            view(Cursor, "Cursor", Some(U), Error),
            view(Grok, "Grok", Some(U), Error),
        ];
        assert_eq!(ids(&v, &shared_pools(&v)), [(0, 1)]);
        // A reading still on its way (none yet) keeps nothing merged for that account.
        let mut v = [
            view(Grok, "Grok", Some(U), Fresh),
            view(Cursor, "Cursor", Some(U), Fresh),
        ];
        v[1].reading = None;
        assert!(shared_pools(&v).is_empty());
    }

    #[test]
    fn notch_hidden_matrix() {
        use ProviderKind::{Cursor, Grok};
        use ReadingStatus::{Error, Fresh};
        let v = [
            view(Grok, "Grok", Some(U), Fresh),
            view(Cursor, "Cursor", Some(U), Fresh),
        ];
        let (g, c) = (v[0].account.id.clone(), v[1].account.id.clone());
        let pairs = |hidden: &[String]| ids(&v, &shared_pools_hidden(&v, hidden));
        assert_eq!(pairs(&[]), [(1, 0)], "nothing hidden: the Grok account");
        assert_eq!(
            pairs(std::slice::from_ref(&g)),
            [(0, 1)],
            "Grok hidden: the visible Cursor account"
        );
        assert_eq!(pairs(std::slice::from_ref(&c)), [(1, 0)]);
        assert_eq!(
            pairs(&[g.clone(), c.clone()]),
            [(1, 0)],
            "all hidden: the usual choice"
        );
        // Visible beats good: the user's choice wins over a failing reading.
        let v = [
            view(Grok, "Grok", Some(U), Fresh),
            view(Cursor, "Cursor", Some(U), Error),
        ];
        let g = v[0].account.id.clone();
        assert_eq!(ids(&v, &shared_pools_hidden(&v, &[g])), [(0, 1)]);
    }

    #[test]
    fn transient_failure_keeps_the_relation() {
        let a = Account::new(ProviderKind::Cursor, "Cursor");
        let mut prev = Reading::fresh(&a, 1, Vec::new());
        prev.pool_key = Some(U.into());
        for status in [
            ReadingStatus::Error,
            ReadingStatus::RateLimited { until: None },
            ReadingStatus::SignedOut,
            ReadingStatus::Stale,
        ] {
            let mut r = Reading::with_status(&a, 2, status.clone(), "x");
            keep_pool_key(Some(&prev), &mut r);
            assert_eq!(r.pool_key.as_deref(), Some(U), "{status:?}");
        }
        // A fresh reading decides, with or without a key.
        for status in [
            ReadingStatus::Fresh,
            ReadingStatus::Empty,
            ReadingStatus::NotInstalled,
        ] {
            let mut r = Reading::with_status(&a, 2, status, "x");
            keep_pool_key(Some(&prev), &mut r);
            assert_eq!(r.pool_key, None);
        }
        // Never from another account.
        let other = Account::new(ProviderKind::Cursor, "Cursor");
        let mut r = Reading::with_status(&other, 2, ReadingStatus::Error, "x");
        keep_pool_key(Some(&prev), &mut r);
        assert_eq!(r.pool_key, None);
    }

    #[test]
    fn names() {
        let mut a = Account::new(ProviderKind::Grok, "Grok");
        let mut r = Reading::new(&a, 1);
        assert_eq!(shown_name(&a, Some(&r)), "Grok");
        r.pool_key = Some(U.into());
        assert_eq!(shown_name(&a, Some(&r)), "Grok Build");
        assert_eq!(product_name(&a.provider, Some(&r)), "Grok Build");
        a.name = "Work".into();
        assert_eq!(shown_name(&a, Some(&r)), "Work", "a typed name wins");
        let c = Account::new(ProviderKind::Cursor, "");
        assert_eq!(shown_name(&c, Some(&r)), "Grok Build");
        r.pool_key = Some(C.into());
        assert_eq!(shown_name(&c, Some(&r)), "Cursor");
        let claude = Account::new(ProviderKind::Claude, "Claude");
        r.pool_key = Some(U.into());
        assert_eq!(product_name(&claude.provider, Some(&r)), "Claude");
    }

    #[test]
    fn snapshot_draws_one_cell_per_pool() {
        use crate::demo::ids;
        let mut snap = crate::Snapshot::demo_at(1_800_000_000);
        let before = snap.notch_accounts().len();
        for id in [ids::GROK, ids::CURSOR] {
            let account = snap.config.account(id).unwrap().clone();
            let mut r = Reading::fresh(
                &account,
                snap.now,
                vec![LimitWindow::new("credits", "Weekly limit", WindowKind::Weekly).used(40.0)],
            );
            r.pool_key = Some(U.into());
            snap.account_mut(id).unwrap().reading = Some(r);
        }
        let cells: Vec<&str> = snap
            .notch_accounts()
            .iter()
            .map(|v| v.account.id.as_str())
            .collect();
        assert!(cells.contains(&ids::GROK) && !cells.contains(&ids::CURSOR));
        assert_eq!(
            snap.accounts.len(),
            snap.config.accounts.len(),
            "nothing removed"
        );
        assert!(snap.notch_accounts().len() < before + 1);
        // The Grok account turned off: the desktop app's account is drawn.
        snap.config.account_mut(ids::GROK).unwrap().enabled = false;
        snap.account_mut(ids::GROK).unwrap().account.enabled = false;
        let cells: Vec<&str> = snap
            .notch_accounts()
            .iter()
            .map(|v| v.account.id.as_str())
            .collect();
        assert!(cells.contains(&ids::CURSOR));
    }

    #[test]
    fn the_account_left_visible_draws_the_ring() {
        use crate::demo::ids;
        let mut snap = crate::Snapshot::demo_at(1_800_000_000);
        for id in [ids::GROK, ids::CURSOR] {
            let account = snap.config.account(id).unwrap().clone();
            let mut r = Reading::fresh(
                &account,
                snap.now,
                vec![LimitWindow::new("credits", "Weekly limit", WindowKind::Weekly).used(40.0)],
            );
            r.pool_key = Some(U.into());
            snap.account_mut(id).unwrap().reading = Some(r);
        }
        let cells = |s: &crate::Snapshot| -> Vec<String> {
            s.notch_accounts()
                .iter()
                .map(|v| v.account.id.clone())
                .collect()
        };
        snap.config.settings.hidden_accounts = vec![ids::GROK.into()];
        assert!(cells(&snap).contains(&ids::CURSOR.to_string()));
        assert_eq!(
            snap.shared_pools().get(ids::GROK).map(String::as_str),
            Some(ids::CURSOR)
        );
        // Both hidden: no ring for the pool; the tray's choice is the usual one (Grok).
        snap.config.settings.hidden_accounts = vec![ids::GROK.into(), ids::CURSOR.into()];
        let c = cells(&snap);
        assert!(!c.contains(&ids::GROK.to_string()) && !c.contains(&ids::CURSOR.to_string()));
        assert_eq!(
            snap.shared_pools().get(ids::CURSOR).map(String::as_str),
            Some(ids::GROK)
        );
    }

    #[test]
    fn saved_state_without_the_field_loads() {
        let json = r#"{"accountId":"a","provider":"grok","fetchedAt":5,"windows":[]}"#;
        let r: Reading = serde_json::from_str(json).unwrap();
        assert_eq!(r.pool_key, None);
        assert!(!serde_json::to_string(&r).unwrap().contains("poolKey"));
        let mut r = r;
        r.pool_key = Some(U.into());
        let back: Reading = serde_json::from_str(&serde_json::to_string(&r).unwrap()).unwrap();
        assert_eq!(back.pool_key.as_deref(), Some(U));
    }
}
