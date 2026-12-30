//! Pure logic of the settings window: config edits (reducers), validation, the snapshot
//! re-sync rule and the content models of the pages. No gpui here: everything is unit tested.

use crate::i18n::{t, tf};
use codenotch_core::config::{
    Account, AntigravityLimit, AntigravityModel, ColorTransition, Config, Edge, NotchSize,
    RemoteMachine, RemovedAccount, Settings, ShowMode, SshHostError, TaskbarMode, ThemeMode,
    UpdateMode, WeeklyRing,
};
use codenotch_core::format;
use codenotch_core::model::{
    AccountView, AnalyticsSummary, ProviderKind, ReadingStatus, TeamsState, TeamsStatus,
    UpdateState,
};
use codenotch_core::remote::{RemoteState, RemoteStatus, RemoteTest, RemoteTestState};
use codenotch_core::Lang;
use serde_json::Value;
use std::collections::VecDeque;

/// Default warning / critical thresholds (fresh-install values of `Settings`).
pub const WARN_DEFAULT: u8 = 80;
pub const CRIT_DEFAULT: u8 = 95;

/// Preset choices for the segmented controls (the current value is added when it is not one).
pub const POLL_CHOICES: &[u64] = &[30, 60, 120, 300];
pub const HISTORY_CHOICES: &[u64] = &[24, 72, 168, 720];
pub const FORECAST_CHOICES: &[u64] = &[15, 30, 60, 120];
pub const ANALYTICS_DAY_CHOICES: &[u64] = &[7, 30, 90];

// ---------------------------------------------------------------------------------------------
// Edits
// ---------------------------------------------------------------------------------------------

/// One user change to the config. Applied by [`apply`]; kept while debounced so it can be
/// re-applied on top of a newer snapshot.
#[derive(Debug, Clone, PartialEq)]
pub enum Edit {
    Language(Lang),
    Theme(ThemeMode),
    Edge(Edge),
    /// Monitor device name; empty = primary.
    Monitor(String),
    NotchSize(NotchSize),
    ShowMode(ShowMode),
    FoldForFullScreen(bool),
    AdaptivePill(bool),
    GameMode(bool),
    WeeklyRing(WeeklyRing),
    WeeklyRingDashed(bool),
    ShowRemaining(bool),
    ShowUsagePace(bool),
    ShowForecast(bool),
    ColorTransition(ColorTransition),
    TaskbarMode(TaskbarMode),
    WarnPercent(u8),
    CriticalPercent(u8),
    ResetLimits,
    Notifications(bool),
    CriticalInFullscreen(bool),
    ForecastAlerts(bool),
    ForecastMinutes(u64),
    ResetAlerts(bool),
    ResetCards(bool),
    ResetSound(bool),
    TelegramEnabled(bool),
    TelegramChatId(String),
    DiscordEnabled(bool),
    LaunchAtStartup(bool),
    TrayShowsUsage(bool),
    Hotkey(Option<String>),
    PollSeconds(u64),
    HistoryHours(u64),
    UpdateMode(UpdateMode),
    /// `updateManifestUrl` (already validated; empty = the default address).
    UpdateManifestUrl(String),
    AnalyticsDays(u64),
    UsdToEur(f64),
    PlanPrice {
        key: String,
        eur: Option<f64>,
    },
    AccountEnabled {
        id: String,
        on: bool,
    },
    /// "Show in notch" (`hiddenAccounts`).
    AccountVisible {
        id: String,
        on: bool,
    },
    RenameAccount {
        id: String,
        name: String,
    },
    /// Remove an account from CodeNotch (never its provider login or files). A discovered one
    /// gets a `removedAccounts` marker so discovery does not add it back.
    RemoveAccount(String),
    /// Undo of a removal: the account back at its place, hidden flag restored, marker dropped.
    RestoreAccount(Box<Removal>),
    /// "Add back" a removed discovered account: drop its marker (discovery finds it again).
    ForgetRemoved(usize),
    AddAccount(Box<Account>),
    /// New order of the Accounts page (every account id, accounts of one provider together):
    /// sets the provider order and the order of the accounts within each provider (both drive
    /// the notch cells). See [`drop_order`] / [`step_order`].
    ReorderAccounts(Vec<String>),
    AntigravityLimit(AntigravityLimit),
    AntigravityModel(AntigravityModel),
    MarkOnboarded,
    /// Settings window sidebar collapsed to its icon rail (`settingsSidebarCollapsed`).
    SidebarCollapsed(bool),
    /// `teamsSyncEnabled`.
    TeamsSyncEnabled(bool),
    /// `teamsEndpoint` (already validated; empty = the official server).
    TeamsEndpoint(String),
    /// Share an account with the team (`teamsExcludedAccounts` lists the ones not shared).
    TeamsShared {
        id: String,
        on: bool,
    },
    /// Add a remote machine (Analytics over SSH); its host must be valid and not listed yet.
    AddRemoteMachine(Box<RemoteMachine>),
    /// A remote machine read (on) or not (off: figures hidden, its history kept).
    RemoteMachineEnabled {
        id: String,
        on: bool,
    },
    /// "Same subscriptions as this PC" (`samePlans`).
    RemoteMachineSamePlans {
        id: String,
        on: bool,
    },
    RenameRemoteMachine {
        id: String,
        name: String,
    },
    /// Drop a remote machine from the edited copy. The engine's `Command::RemoveRemoteMachine`
    /// does the real removal (config and history file); this keeps a later save from adding it
    /// back.
    RemoveRemoteMachine(String),
}

/// Why an edit was not applied. `message()` is an English i18n key.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refusal {
    LastNotchAccount,
    UnknownAccount,
    EmptyName,
    UnknownMachine,
    DuplicateMachine,
    InvalidHost,
}

impl Refusal {
    pub fn message(self) -> &'static str {
        match self {
            Refusal::LastNotchAccount => "At least one provider stays on the notch",
            Refusal::UnknownAccount => "This account no longer exists",
            Refusal::EmptyName => "Enter a name",
            Refusal::UnknownMachine => "This machine is no longer in the list",
            Refusal::DuplicateMachine => "This machine is already in the list",
            Refusal::InvalidHost => "Use an alias from ~/.ssh/config or user@host",
        }
    }
}

fn set_warn(s: &mut Settings, value: u8) {
    let w = value.clamp(1, 99);
    s.alert_percent = w;
    if s.critical_percent <= w {
        s.critical_percent = w + 1;
    }
}

fn set_critical(s: &mut Settings, value: u8) {
    let c = value.clamp(2, 100);
    s.critical_percent = c;
    if s.alert_percent >= c {
        s.alert_percent = c - 1;
    }
}

/// True when the edit would leave the notch with no account while it had at least one.
fn empties_notch(before: &Config, after: &Config) -> bool {
    !before.notch_accounts().is_empty() && after.notch_accounts().is_empty()
}

/// Apply one edit to `config`. On refusal `config` is left untouched.
pub fn apply(config: &mut Config, edit: &Edit) -> Result<(), Refusal> {
    let mut next = config.clone();
    {
        let s = &mut next.settings;
        match edit {
            Edit::Language(lang) => s.language = lang.code().to_string(),
            Edit::Theme(v) => s.theme = *v,
            Edit::Edge(v) => s.widget_position = *v,
            Edit::Monitor(name) => s.widget_placement.monitor = name.clone(),
            Edit::NotchSize(v) => s.notch_size = *v,
            Edit::ShowMode(v) => {
                s.show_mode = Some(*v);
                // Keep the 0.3 master switch meaningful for older builds reading the file.
                s.widget = *v != ShowMode::Hidden;
            }
            Edit::FoldForFullScreen(v) => s.fold_for_full_screen = *v,
            Edit::AdaptivePill(v) => s.adaptive_pill = *v,
            Edit::GameMode(v) => s.game_mode = *v,
            Edit::WeeklyRing(v) => s.weekly_ring = *v,
            Edit::WeeklyRingDashed(v) => s.weekly_ring_dashed = *v,
            Edit::ShowRemaining(v) => s.show_remaining = *v,
            Edit::ShowUsagePace(v) => s.show_usage_pace = *v,
            Edit::ShowForecast(v) => s.show_forecast = *v,
            Edit::ColorTransition(v) => s.color_transition = *v,
            Edit::TaskbarMode(v) => s.taskbar_mode = *v,
            Edit::WarnPercent(v) => set_warn(s, *v),
            Edit::CriticalPercent(v) => set_critical(s, *v),
            Edit::ResetLimits => {
                s.alert_percent = WARN_DEFAULT;
                s.critical_percent = CRIT_DEFAULT;
            }
            Edit::Notifications(v) => s.notifications = *v,
            Edit::CriticalInFullscreen(v) => s.critical_in_fullscreen = *v,
            Edit::ForecastAlerts(v) => s.forecast_alerts = *v,
            Edit::ForecastMinutes(v) => s.forecast_minutes = (*v).clamp(5, 24 * 60),
            Edit::ResetAlerts(v) => s.reset_alerts = *v,
            Edit::ResetCards(v) => s.reset_cards = *v,
            Edit::ResetSound(v) => s.reset_sound = *v,
            Edit::TelegramEnabled(v) => s.telegram_enabled = *v,
            Edit::TelegramChatId(v) => s.telegram_chat_id = v.trim().into(),
            Edit::DiscordEnabled(v) => s.discord_enabled = *v,
            Edit::LaunchAtStartup(v) => s.launch_at_startup = *v,
            Edit::TrayShowsUsage(v) => s.tray_shows_usage = *v,
            Edit::Hotkey(v) => s.hotkey = v.clone(),
            Edit::PollSeconds(v) => s.poll_seconds = (*v).clamp(30, 300),
            Edit::HistoryHours(v) => s.history_hours = (*v).clamp(1, 24 * 365),
            Edit::UpdateMode(v) => s.set_update_mode(*v),
            Edit::UpdateManifestUrl(v) => s.update_manifest_url = v.trim().to_string(),
            Edit::AnalyticsDays(v) => s.analytics_days = (*v).clamp(1, 365),
            Edit::UsdToEur(v) => {
                if v.is_finite() && *v > 0.0 {
                    s.usd_to_eur = *v;
                }
            }
            Edit::PlanPrice { key, eur } => {
                // One spelling per key: drop case variants (hand-edited files) first.
                s.plan_prices_eur
                    .retain(|k, _| k == key || !k.trim().eq_ignore_ascii_case(key.trim()));
                match eur {
                    Some(v) if v.is_finite() && *v >= 0.0 => {
                        s.plan_prices_eur.insert(key.clone(), Value::from(*v));
                    }
                    _ => {
                        s.plan_prices_eur.remove(key);
                    }
                }
            }
            Edit::AntigravityLimit(v) => s.antigravity_limit = *v,
            Edit::AntigravityModel(v) => s.antigravity_model = *v,
            Edit::MarkOnboarded => s.onboarding_done = Some(true),
            Edit::SidebarCollapsed(v) => s.settings_sidebar_collapsed = *v,
            Edit::TeamsSyncEnabled(v) => s.teams_sync_enabled = *v,
            Edit::TeamsEndpoint(v) => s.teams_endpoint = v.trim().to_string(),
            Edit::TeamsShared { id, on } => {
                s.teams_excluded_accounts.retain(|x| x != id);
                if !*on {
                    s.teams_excluded_accounts.push(id.clone());
                }
            }
            Edit::AccountVisible { id, on } => {
                if !next.accounts.iter().any(|a| &a.id == id) {
                    return Err(Refusal::UnknownAccount);
                }
                if *on {
                    s.hidden_accounts.retain(|h| h != id);
                } else if !s.hidden_accounts.contains(id) {
                    s.hidden_accounts.push(id.clone());
                }
            }
            Edit::ForgetRemoved(index) => {
                if *index < s.removed_accounts.len() {
                    s.removed_accounts.remove(*index);
                }
            }
            Edit::AddRemoteMachine(m) => {
                let host = m.ssh_host.trim();
                if codenotch_core::validate_ssh_host(host).is_err() {
                    return Err(Refusal::InvalidHost);
                }
                if host_listed(&s.remote_machines, host) {
                    return Err(Refusal::DuplicateMachine);
                }
                if !s.remote_machines.iter().any(|x| x.id == m.id) {
                    let mut m = (**m).clone();
                    m.ssh_host = host.to_string();
                    m.name = m.name.trim().to_string();
                    s.remote_machines.push(m);
                }
            }
            Edit::RemoteMachineEnabled { id, on } => {
                remote_machine_mut(s, id)?.enabled = *on;
            }
            Edit::RemoteMachineSamePlans { id, on } => {
                remote_machine_mut(s, id)?.same_plans = *on;
            }
            Edit::RenameRemoteMachine { id, name } => {
                let name = name.trim();
                if name.is_empty() {
                    return Err(Refusal::EmptyName);
                }
                remote_machine_mut(s, id)?.name = name.to_string();
            }
            Edit::RemoveRemoteMachine(id) => s.remote_machines.retain(|m| &m.id != id),
            Edit::AccountEnabled { .. }
            | Edit::RenameAccount { .. }
            | Edit::RemoveAccount(_)
            | Edit::RestoreAccount(_)
            | Edit::AddAccount(_)
            | Edit::ReorderAccounts(_) => {}
        }
    }
    match edit {
        Edit::AccountEnabled { id, on } => {
            let account = next.account_mut(id).ok_or(Refusal::UnknownAccount)?;
            account.enabled = *on;
        }
        Edit::RenameAccount { id, name } => {
            let name = name.trim();
            if name.is_empty() {
                return Err(Refusal::EmptyName);
            }
            let account = next.account_mut(id).ok_or(Refusal::UnknownAccount)?;
            account.name = name.to_string();
        }
        Edit::RemoveAccount(id) => {
            let account = next.account(id).ok_or(Refusal::UnknownAccount)?.clone();
            next.accounts.retain(|a| &a.id != id);
            next.settings.hidden_accounts.retain(|h| h != id);
            if let Some(marker) = RemovedAccount::of(&account) {
                let s = &mut next.settings;
                s.removed_accounts.retain(|m| !m.same_profile(&account));
                s.removed_accounts.push(marker);
            }
        }
        Edit::RestoreAccount(removal) => {
            let r = &**removal;
            if next.account(&r.account.id).is_none() {
                let at = r.index.min(next.accounts.len());
                next.accounts.insert(at, r.account.clone());
            }
            let s = &mut next.settings;
            s.removed_accounts.retain(|m| !m.same_profile(&r.account));
            if r.hidden && !s.hidden_accounts.contains(&r.account.id) {
                s.hidden_accounts.push(r.account.id.clone());
            }
        }
        Edit::AddAccount(account) => {
            if account.name.trim().is_empty() {
                return Err(Refusal::EmptyName);
            }
            if next.account(&account.id).is_none() {
                next.accounts.push((**account).clone());
            }
        }
        Edit::ReorderAccounts(ids) => reorder_accounts(&mut next, ids),
        _ => {}
    }
    if matches!(
        edit,
        Edit::AccountEnabled { .. } | Edit::AccountVisible { .. } | Edit::RemoveAccount(_)
    ) && empties_notch(config, &next)
    {
        return Err(Refusal::LastNotchAccount);
    }
    *config = next;
    Ok(())
}

/// The remote machine with this id, for an edit.
fn remote_machine_mut<'a>(s: &'a mut Settings, id: &str) -> Result<&'a mut RemoteMachine, Refusal> {
    s.remote_machines
        .iter_mut()
        .find(|m| m.id == id)
        .ok_or(Refusal::UnknownMachine)
}

/// A machine with this SSH host is listed already (case and surrounding spaces ignored).
pub fn host_listed(machines: &[RemoteMachine], host: &str) -> bool {
    let host = host.trim();
    machines
        .iter()
        .any(|m| m.ssh_host.trim().eq_ignore_ascii_case(host))
}

/// Apply an Accounts-page order: providers in the order they first appear in `ids` (the
/// others keep their place after them), accounts sorted by their position in `ids` (stable;
/// unknown ones last).
fn reorder_accounts(config: &mut Config, ids: &[String]) {
    let pos = |id: &str| ids.iter().position(|i| i == id).unwrap_or(usize::MAX);
    let mut order: Vec<ProviderKind> = Vec::new();
    for id in ids {
        if let Some(a) = config.account(id) {
            if !order.contains(&a.provider) {
                order.push(a.provider.clone());
            }
        }
    }
    for kind in config.settings.effective_provider_order() {
        if !order.contains(&kind) {
            order.push(kind);
        }
    }
    config.settings.provider_order = order;
    config.accounts.sort_by_key(|a| pos(&a.id));
}

/// Contiguous provider runs of a row list: `(start, end)` (end exclusive) per run.
fn provider_runs(rows: &[ProviderKind]) -> Vec<(usize, usize)> {
    let mut runs: Vec<(usize, usize)> = Vec::new();
    for (i, k) in rows.iter().enumerate() {
        match runs.last_mut() {
            Some((start, end)) if rows[*start] == *k => *end = i + 1,
            _ => runs.push((i, i + 1)),
        }
    }
    runs
}

/// Accounts-page order after dropping row `from` at insertion `slot` (0..=n, a gap between
/// rows of the list as it is). Accounts of a provider stay together: within its own provider
/// the row moves alone; anywhere else its whole provider moves, to the provider boundary
/// nearest to `slot`. `None` when nothing changes.
pub fn drop_order(
    rows: &[(String, ProviderKind)],
    from: usize,
    slot: usize,
) -> Option<Vec<String>> {
    let n = rows.len();
    if from >= n || slot > n {
        return None;
    }
    let kinds: Vec<ProviderKind> = rows.iter().map(|(_, k)| k.clone()).collect();
    let runs = provider_runs(&kinds);
    let (gs, ge) = *runs.iter().find(|(s, e)| (*s..*e).contains(&from))?;
    let ids: Vec<String> = rows.iter().map(|(id, _)| id.clone()).collect();
    let out = if (gs..=ge).contains(&slot) {
        // Within its provider: move the row alone.
        let mut v = ids.clone();
        let id = v.remove(from);
        let at = if slot > from { slot - 1 } else { slot };
        v.insert(at, id);
        v
    } else {
        // Elsewhere: move the whole provider to the nearest boundary.
        let bounds: Vec<usize> = runs.iter().map(|(s, _)| *s).chain([n]).collect();
        let at = bounds
            .iter()
            .copied()
            .min_by_key(|b| (b.abs_diff(slot), *b))
            .unwrap_or(slot);
        let group: Vec<String> = ids[gs..ge].to_vec();
        let mut rest: Vec<String> = ids[..gs].iter().chain(&ids[ge..]).cloned().collect();
        let at = if at > gs { at - (ge - gs) } else { at };
        let at = at.min(rest.len());
        for (k, id) in group.into_iter().enumerate() {
            rest.insert(at + k, id);
        }
        rest
    };
    (out != ids).then_some(out)
}

/// Keyboard move ("Move up" / "Move down" in the "…" menu) of row `from`: past its neighbour
/// within its provider, else its whole provider past the neighbouring provider. `None` at the
/// ends.
pub fn step_order(rows: &[(String, ProviderKind)], from: usize, up: bool) -> Option<Vec<String>> {
    let n = rows.len();
    if from >= n {
        return None;
    }
    let kinds: Vec<ProviderKind> = rows.iter().map(|(_, k)| k.clone()).collect();
    let runs = provider_runs(&kinds);
    let g = runs.iter().position(|(s, e)| (*s..*e).contains(&from))?;
    let (gs, ge) = runs[g];
    if up && from > gs {
        return drop_order(rows, from, from - 1);
    }
    if !up && from + 1 < ge {
        return drop_order(rows, from, from + 2);
    }
    let ids: Vec<String> = rows.iter().map(|(id, _)| id.clone()).collect();
    let (a, b) = if up {
        (runs.get(g.checked_sub(1)?)?.0, ge)
    } else {
        let (_, ne) = *runs.get(g + 1)?;
        (gs, ne)
    };
    // Swap the two provider runs inside [a, b).
    let (first, second) = if up {
        (runs[g - 1], runs[g])
    } else {
        (runs[g], runs[g + 1])
    };
    let mut out: Vec<String> = ids[..a].to_vec();
    out.extend_from_slice(&ids[second.0..second.1]);
    out.extend_from_slice(&ids[first.0..first.1]);
    out.extend_from_slice(&ids[b..]);
    Some(out)
}

/// What a removal took away, to undo it exactly ([`Edit::RestoreAccount`]).
#[derive(Debug, Clone, PartialEq)]
pub struct Removal {
    pub account: Account,
    /// Position in `accounts`.
    pub index: usize,
    /// It was hidden from the notch.
    pub hidden: bool,
}

/// The undo record of removing account `id` from `config` (before the removal).
pub fn removal_of(config: &Config, id: &str) -> Option<Removal> {
    let index = config.accounts.iter().position(|a| a.id == id)?;
    Some(Removal {
        account: config.accounts[index].clone(),
        index,
        hidden: config.settings.hidden_accounts.iter().any(|h| h == id),
    })
}

/// Why account `id` cannot be removed now, if it cannot: the last account on the notch stays
/// (every kind of account can be removed otherwise — it only leaves CodeNotch).
pub fn remove_blocked(config: &Config, id: &str) -> Option<Refusal> {
    let mut probe = config.clone();
    apply(&mut probe, &Edit::RemoveAccount(id.to_string())).err()
}

/// A new custom-endpoint account (bearer token, if any, goes through `SetSecret`).
pub fn new_custom_account(name: &str, url: &str, has_token: bool) -> Account {
    let mut account = Account::new(ProviderKind::Custom, name.trim());
    account.endpoint = url.trim().to_string();
    account.has_secret = has_token;
    account
}

// ---------------------------------------------------------------------------------------------
// Validation
// ---------------------------------------------------------------------------------------------

/// A field validation error. `message()` is an English i18n key.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FieldError {
    NotANumber,
    OutOfRange,
    Url,
    HotkeyFormat,
    ChatId,
    TelegramToken,
    DiscordWebhook,
    EmptyName,
    HttpsOnly,
}

impl FieldError {
    pub fn message(self) -> &'static str {
        match self {
            FieldError::HttpsOnly => "Use an https:// address",
            FieldError::NotANumber => "Enter a number",
            FieldError::OutOfRange => "Value out of range",
            FieldError::Url => "Use an https:// address (http only for localhost)",
            FieldError::HotkeyFormat => "Use a format like Ctrl+Alt+N",
            FieldError::ChatId => "A chat id is a number (or @channel)",
            FieldError::TelegramToken => "A bot token looks like 123456:ABC…",
            FieldError::DiscordWebhook => "Paste the https:// webhook URL",
            FieldError::EmptyName => "Enter a name",
        }
    }
}

/// Parse a user number: "0,92", "0.92", " 1 234,5 € ", "21.6 $". `None` when not a finite number.
pub fn parse_number(text: &str) -> Option<f64> {
    let cleaned: String = text
        .trim()
        .trim_end_matches(['€', '$', '%'])
        .chars()
        .filter(|c| !matches!(c, ' ' | '\u{a0}' | '\u{202f}' | '\''))
        .collect();
    if cleaned.is_empty() {
        return None;
    }
    let normalised = if cleaned.contains(',') && cleaned.contains('.') {
        // "1,234.5" (en) or "1.234,5" (fr): the last separator is the decimal one.
        let last_comma = cleaned.rfind(',').unwrap_or(0);
        let last_dot = cleaned.rfind('.').unwrap_or(0);
        if last_comma > last_dot {
            cleaned.replace('.', "").replace(',', ".")
        } else {
            cleaned.replace(',', "")
        }
    } else {
        cleaned.replace(',', ".")
    };
    normalised.parse::<f64>().ok().filter(|v| v.is_finite())
}

/// Number for an editable field: "0.92" / "0,92", "108" (no trailing zeros, ≤ 4 decimals).
pub fn format_number(lang: Lang, v: f64) -> String {
    if !v.is_finite() {
        return String::new();
    }
    let mut s = format!("{v:.4}");
    if s.contains('.') {
        s = s.trim_end_matches('0').trim_end_matches('.').to_string();
    }
    if lang == Lang::Fr {
        s = s.replace('.', ",");
    }
    s
}

/// Monthly plan price in EUR. Empty = no price.
pub fn parse_price(text: &str) -> Result<Option<f64>, FieldError> {
    if text.trim().is_empty() {
        return Ok(None);
    }
    let v = parse_number(text).ok_or(FieldError::NotANumber)?;
    if !(0.0..=100_000.0).contains(&v) {
        return Err(FieldError::OutOfRange);
    }
    Ok(Some(v))
}

/// USD → EUR rate (0 < rate ≤ 10).
pub fn parse_rate(text: &str) -> Result<f64, FieldError> {
    let v = parse_number(text).ok_or(FieldError::NotANumber)?;
    if v <= 0.0 || v > 10.0 {
        return Err(FieldError::OutOfRange);
    }
    Ok(v)
}

/// Custom endpoint URL: https, or http on localhost only (`core::http::allowed_endpoint`).
pub fn validate_endpoint(text: &str) -> Result<String, FieldError> {
    let url = text.trim();
    if url.contains(char::is_whitespace) || !codenotch_core::http::allowed_endpoint(url) {
        return Err(FieldError::Url);
    }
    Ok(url.to_string())
}

/// Account / endpoint name.
pub fn validate_name(text: &str) -> Result<String, FieldError> {
    let name = text.trim();
    if name.is_empty() {
        return Err(FieldError::EmptyName);
    }
    Ok(name.chars().take(60).collect())
}

/// Telegram chat id: an integer (groups are negative) or an @channel name. Empty is allowed.
pub fn validate_chat_id(text: &str) -> Result<String, FieldError> {
    let id = text.trim();
    if id.is_empty() {
        return Ok(String::new());
    }
    let numeric = {
        let digits = id.strip_prefix('-').unwrap_or(id);
        !digits.is_empty() && digits.len() <= 20 && digits.chars().all(|c| c.is_ascii_digit())
    };
    let channel = id.len() > 1
        && id.starts_with('@')
        && id[1..]
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_');
    if numeric || channel {
        Ok(id.to_string())
    } else {
        Err(FieldError::ChatId)
    }
}

/// Telegram bot token: `<digits>:<at least 20 url-safe chars>`.
pub fn validate_telegram_token(text: &str) -> Result<(), FieldError> {
    let token = text.trim();
    let Some((bot, secret)) = token.split_once(':') else {
        return Err(FieldError::TelegramToken);
    };
    let ok = !bot.is_empty()
        && bot.chars().all(|c| c.is_ascii_digit())
        && secret.len() >= 20
        && secret
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-');
    if ok {
        Ok(())
    } else {
        Err(FieldError::TelegramToken)
    }
}

/// Discord webhook: an https URL without spaces.
pub fn validate_discord_webhook(text: &str) -> Result<(), FieldError> {
    let url = text.trim();
    let lower = url.to_ascii_lowercase();
    if lower.starts_with("https://")
        && url.len() > "https://".len() + 3
        && !url.contains(char::is_whitespace)
    {
        Ok(())
    } else {
        Err(FieldError::DiscordWebhook)
    }
}

/// Normalise a global hotkey: "ctrl + alt + n" → "Ctrl+Alt+N". Empty → `Ok(None)` (no hotkey).
/// Needs Ctrl, Alt or Win (Shift alone would steal typing) and exactly one key: A–Z, 0–9,
/// F1–F24, Space, Insert, Delete, Home, End, PageUp, PageDown or an arrow.
pub fn normalize_hotkey(text: &str) -> Result<Option<String>, FieldError> {
    let text = text.trim();
    if text.is_empty() {
        return Ok(None);
    }
    let (mut ctrl, mut alt, mut shift, mut win) = (false, false, false, false);
    let mut key: Option<String> = None;
    for part in text.split('+').map(str::trim) {
        let lower = part.to_ascii_lowercase();
        let flag = match lower.as_str() {
            "ctrl" | "control" | "ctl" => &mut ctrl,
            "alt" => &mut alt,
            "shift" => &mut shift,
            "win" | "windows" | "super" | "meta" => &mut win,
            _ => {
                if key.is_some() {
                    return Err(FieldError::HotkeyFormat);
                }
                key = Some(hotkey_key(&lower).ok_or(FieldError::HotkeyFormat)?);
                continue;
            }
        };
        if *flag {
            return Err(FieldError::HotkeyFormat);
        }
        *flag = true;
    }
    let key = key.ok_or(FieldError::HotkeyFormat)?;
    if !(ctrl || alt || win) {
        return Err(FieldError::HotkeyFormat);
    }
    let mut parts: Vec<&str> = Vec::new();
    if ctrl {
        parts.push("Ctrl");
    }
    if alt {
        parts.push("Alt");
    }
    if shift {
        parts.push("Shift");
    }
    if win {
        parts.push("Win");
    }
    parts.push(&key);
    Ok(Some(parts.join("+")))
}

fn hotkey_key(lower: &str) -> Option<String> {
    let mut chars = lower.chars();
    if let (Some(c), None) = (chars.next(), chars.next()) {
        if c.is_ascii_alphanumeric() {
            return Some(c.to_ascii_uppercase().to_string());
        }
        return None;
    }
    if let Some(n) = lower.strip_prefix('f').and_then(|n| n.parse::<u8>().ok()) {
        if (1..=24).contains(&n) && !lower.starts_with("f0") {
            return Some(format!("F{n}"));
        }
        return None;
    }
    let named = match lower {
        "space" => "Space",
        "insert" | "ins" => "Insert",
        "delete" | "del" => "Delete",
        "home" => "Home",
        "end" => "End",
        "pageup" | "pgup" => "PageUp",
        "pagedown" | "pgdn" => "PageDown",
        "up" => "Up",
        "down" => "Down",
        "left" => "Left",
        "right" => "Right",
        _ => return None,
    };
    Some(named.to_string())
}

// ---------------------------------------------------------------------------------------------
// Re-sync rule
// ---------------------------------------------------------------------------------------------

/// Keeps the local edited config consistent with the snapshots coming back from the engine.
///
/// * Every immediate save is recorded (`record_sent`). When the engine echoes one of them, the
///   echo is accepted only if nothing newer is still in flight (otherwise a stale echo would
///   undo a click the user just made).
/// * Debounced edits (`record_pending`) are re-applied on top of any adopted snapshot until sent.
/// * A config we did not send (engine-side change: new Claude account, hooks …) is adopted.
#[derive(Debug, Clone)]
pub struct Sync {
    sent: VecDeque<Config>,
    pending: Vec<Edit>,
    seen: Config,
}

impl Sync {
    const MAX_IN_FLIGHT: usize = 16;

    pub fn new(seen: Config) -> Self {
        Self {
            sent: VecDeque::new(),
            pending: Vec::new(),
            seen,
        }
    }

    pub fn record_pending(&mut self, edit: Edit) {
        self.pending.push(edit);
    }

    pub fn has_pending(&self) -> bool {
        !self.pending.is_empty()
    }

    /// True when a pending (unsent) edit touches the thresholds (do not move the sliders).
    pub fn pending_thresholds(&self) -> bool {
        self.pending.iter().any(|e| {
            matches!(
                e,
                Edit::WarnPercent(_) | Edit::CriticalPercent(_) | Edit::ResetLimits
            )
        })
    }

    pub fn record_sent(&mut self, config: Config) {
        self.pending.clear();
        if self.sent.len() >= Self::MAX_IN_FLIGHT {
            self.sent.pop_front();
        }
        self.sent.push_back(config);
    }

    /// A snapshot arrived. Returns true when `edited` was replaced.
    pub fn on_snapshot(&mut self, edited: &mut Config, incoming: &Config) -> bool {
        if *incoming == self.seen {
            return false;
        }
        self.seen = incoming.clone();
        if let Some(pos) = self.sent.iter().position(|c| c == incoming) {
            self.sent.drain(..=pos);
            if !self.sent.is_empty() {
                return false;
            }
        } else {
            self.sent.clear();
        }
        let mut next = incoming.clone();
        for edit in &self.pending {
            let _ = apply(&mut next, edit);
        }
        if next == *edited {
            return false;
        }
        *edited = next;
        true
    }
}

// ---------------------------------------------------------------------------------------------
// Choices
// ---------------------------------------------------------------------------------------------

/// Presets plus the current value when it is not one of them (sorted).
pub fn choices_with_current(presets: &[u64], current: u64) -> Vec<u64> {
    let mut v = presets.to_vec();
    if !v.contains(&current) {
        v.push(current);
        v.sort_unstable();
    }
    v
}

/// "30 s", "1 min", "2 min 30 s".
pub fn seconds_label(secs: u64) -> String {
    match (secs / 60, secs % 60) {
        (0, s) => format!("{s} s"),
        (m, 0) => format!("{m} min"),
        (m, s) => format!("{m} min {s} s"),
    }
}

/// "15 min", "1 h", "1 h 30".
pub fn minutes_label(mins: u64) -> String {
    match (mins / 60, mins % 60) {
        (0, m) => format!("{m} min"),
        (h, 0) => format!("{h} h"),
        (h, m) => format!("{h} h {m:02}"),
    }
}

/// "24 h", "3 d" / "3 j".
pub fn hours_label(lang: Lang, hours: u64) -> String {
    if hours >= 48 && hours.is_multiple_of(24) {
        days_label(lang, hours / 24)
    } else {
        format!("{hours} h")
    }
}

/// "7 d" / "7 j".
pub fn days_label(lang: Lang, days: u64) -> String {
    format!("{days} {}", if lang == Lang::Fr { "j" } else { "d" })
}

/// Monitor choice list: labels "Screen 1 · Main", "Screen 2"…, the selected index and the value
/// to store for each entry (primary = empty string).
pub fn monitor_choices(
    lang: Lang,
    monitors: &[(String, bool)],
    current: &str,
) -> (Vec<String>, usize, Vec<String>) {
    let mut labels = Vec::new();
    let mut values = Vec::new();
    for (i, (name, primary)) in monitors.iter().enumerate() {
        let mut label = tf(lang, "Screen {n}", &[("n", &(i + 1).to_string())]);
        if *primary {
            label = format!("{label} · {}", t(lang, "Main"));
        }
        labels.push(label);
        values.push(if *primary {
            String::new()
        } else {
            name.clone()
        });
    }
    let selected = monitors
        .iter()
        .position(|(name, _)| !current.is_empty() && name == current)
        .or_else(|| monitors.iter().position(|(_, p)| *p))
        .unwrap_or(0);
    (labels, selected, values)
}

// ---------------------------------------------------------------------------------------------
// Accounts page model
// ---------------------------------------------------------------------------------------------

/// Colour family of a status line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tone {
    Normal,
    Muted,
    Warn,
    Error,
}

/// One row of the Accounts page: the name column (name, plan, identity), the usage column (a
/// meter and the line under it, or one plain sentence) and the controls.
#[derive(Debug, Clone, PartialEq)]
pub struct AccountRow {
    pub id: String,
    pub provider: ProviderKind,
    pub name: String,
    pub letters: &'static str,
    /// Plan shown beside the name ("Max", "Pro").
    pub plan: Option<String>,
    /// Sign-in identity, shown once under the name; `None` when the name already contains it.
    pub identity: Option<String>,
    /// The headline window as a meter; `None` without a percentage (no-limit windows, signed
    /// out, turned off, no reading yet).
    pub meter: Option<Meter>,
    /// The line under the meter (forecast or reset), or the row's one sentence without a meter.
    pub note: String,
    pub tone: Tone,
    pub enabled: bool,
    pub visible: bool,
    pub removable: bool,
    pub signed_out: bool,
    pub refreshing: bool,
    pub can_move_up: bool,
    pub can_move_down: bool,
}

/// A usage meter of an account row.
#[derive(Debug, Clone, PartialEq)]
pub struct Meter {
    /// Percent used (colour source, whatever the display mode).
    pub used: f64,
    /// Filled share of the track: what is used, or what is left in remaining mode.
    pub fraction: f32,
    /// "89% used" / "11% left" (the app's used / remaining setting).
    pub figure: String,
    /// The window's name ("Weekly limit").
    pub label: String,
}

/// Upper-case the first letter (a lower-case fragment used as a sentence).
pub fn sentence_case(text: &str) -> String {
    let mut chars = text.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => String::new(),
    }
}

/// The identity worth showing under `name`: none when empty or already part of the name.
pub fn identity_beside(name: &str, identity: Option<&str>) -> Option<String> {
    let id = identity.map(str::trim).filter(|s| !s.is_empty())?;
    (!name.to_lowercase().contains(&id.to_lowercase())).then(|| id.to_string())
}

/// Meter, line under it and its tone for one account (see [`AccountRow`]).
pub fn usage_of<Tz: chrono::TimeZone>(
    lang: Lang,
    view: Option<&AccountView>,
    enabled: bool,
    settings: &Settings,
    now: i64,
    tz: &Tz,
    clock24: bool,
) -> (Option<Meter>, String, Tone) {
    let (status, tone) = status_line(lang, view, enabled, settings.show_remaining, now);
    let reading = view.and_then(|v| v.reading.as_ref());
    let Some(reading) = reading.filter(|r| enabled && r.shows_figures()) else {
        // Turned off, no reading, signed out, not installed, error…: one plain sentence.
        let note = match reading {
            Some(r) if enabled && r.status == ReadingStatus::SignedOut => format!(
                "{}. {}",
                sentence_case(t(lang, "not signed in")),
                t(lang, r.provider.sign_in_hint())
            ),
            _ => sentence_case(&status),
        };
        return (None, note, tone);
    };
    let headline = reading.headline();
    let label = headline
        .map(|w| codenotch_core::i18n::tr_label(lang, &w.label_key).to_string())
        .unwrap_or_default();
    let meter = headline.and_then(|w| {
        let used = w.used_percent.filter(|_| w.count.is_none())?;
        let used = used.clamp(0.0, 100.0);
        let shown = if settings.show_remaining {
            100.0 - used
        } else {
            used
        };
        let p = format::percent(Some(shown))
            .trim_end_matches('%')
            .to_string();
        let key = if settings.show_remaining {
            "{p}% left"
        } else {
            "{p}% used"
        };
        Some(Meter {
            used,
            fraction: (shown / 100.0) as f32,
            figure: tf(lang, key, &[("p", &p)]),
            label: label.clone(),
        })
    });
    if matches!(
        reading.status,
        ReadingStatus::Error | ReadingStatus::RateLimited { .. }
    ) {
        // Not reachable / rate limited: the last figures stay, the line says why they are old.
        return (meter, sentence_case(&status), tone);
    }
    if reading.is_stale(now) {
        return (
            meter,
            sentence_case(t(lang, "last reading is old")),
            Tone::Warn,
        );
    }
    if meter.is_none() {
        // A count or a window without a published limit: say what is known, no fake meter.
        let what = headline.map(|w| match (w.count, w.detail.as_deref()) {
            (Some(n), _) => format!("{label}: ~{n}"),
            (None, Some(d)) if !d.trim().is_empty() => format!("{label}, {d}"),
            _ => label.clone(),
        });
        return (
            None,
            what.unwrap_or_else(|| t(lang, "nothing to report").to_string()),
            Tone::Normal,
        );
    }
    // Under the meter: when a limit runs out before its reset (forecast), else the reset.
    let any_runs_out = reading.windows.iter().any(|w| {
        w.used_percent.is_some_and(|u| u < 100.0) && w.forecast.is_some_and(|f| f.runs_out())
    });
    let runs_out = (settings.show_forecast && any_runs_out)
        .then(|| view.and_then(|v| forecast_suffix(lang, v, now, tz, clock24)))
        .flatten();
    let (note, tone) = match runs_out {
        Some(f) => (sentence_case(&f), Tone::Warn),
        None => (
            headline
                .and_then(|w| format::reset_card(lang, w.resets_at, now, tz, clock24))
                .unwrap_or_default(),
            Tone::Normal,
        ),
    };
    (meter, note, tone)
}

/// Status line for one account (reference wording).
pub fn status_line(
    lang: Lang,
    view: Option<&AccountView>,
    enabled: bool,
    show_remaining: bool,
    now: i64,
) -> (String, Tone) {
    if !enabled {
        return (t(lang, "Turned off").to_string(), Tone::Muted);
    }
    let Some(reading) = view.and_then(|v| v.reading.as_ref()) else {
        return (
            t(lang, "Waiting for the first reading…").to_string(),
            Tone::Muted,
        );
    };
    let tone_of_status = match &reading.status {
        ReadingStatus::SignedOut => Some(("not signed in", Tone::Warn)),
        ReadingStatus::NotInstalled => Some(("not installed", Tone::Muted)),
        ReadingStatus::Empty => Some(("nothing to report", Tone::Muted)),
        ReadingStatus::Error => Some(("not reachable", Tone::Error)),
        ReadingStatus::RateLimited { .. } => Some(("rate limited, trying again soon", Tone::Warn)),
        ReadingStatus::Fresh | ReadingStatus::Stale => None,
    };
    if let Some((key, tone)) = tone_of_status {
        let mut text = t(lang, key).to_string();
        if reading.status == ReadingStatus::SignedOut {
            text = format!("{text} · {}", t(lang, reading.provider.sign_in_hint()));
        }
        return (text, tone);
    }
    let mut parts: Vec<String> = Vec::new();
    if let Some(w) = reading.headline() {
        let used = format::used_line(lang, w.used_percent, show_remaining);
        parts.push(format!("{} · {used}", t(lang, &w.label_key)));
    }
    if reading.is_stale(now) {
        parts.push(t(lang, "last reading is old").to_string());
        return (parts.join(" · "), Tone::Warn);
    }
    (parts.join(" · "), Tone::Normal)
}

/// [`status_line`] plus the forecast of the most pressing window when `settings.show_forecast`
/// and the line is a normal one: " · runs out ~Thu 3:20 PM" (the earliest window that runs out
/// before its reset, labelled when it is not the headline) or " · ≈ 82% at reset" (headline).
/// Local time; 24 h clock in French.
pub fn status_line_full(
    lang: Lang,
    view: Option<&AccountView>,
    enabled: bool,
    settings: &Settings,
    now: i64,
) -> (String, Tone) {
    status_line_tz(
        lang,
        view,
        enabled,
        settings,
        now,
        &chrono::Local,
        format::default_clock24(lang),
    )
}

/// [`status_line_full`] with an explicit time zone and clock style (tests).
pub fn status_line_tz<Tz: chrono::TimeZone>(
    lang: Lang,
    view: Option<&AccountView>,
    enabled: bool,
    settings: &Settings,
    now: i64,
    tz: &Tz,
    clock24: bool,
) -> (String, Tone) {
    let (mut text, tone) = status_line(lang, view, enabled, settings.show_remaining, now);
    if tone == Tone::Normal && settings.show_forecast {
        if let Some(suffix) = view.and_then(|v| forecast_suffix(lang, v, now, tz, clock24)) {
            text.push_str(" · ");
            text.push_str(&suffix);
        }
    }
    (text, tone)
}

/// Forecast part of the status line (see [`status_line_full`]).
pub fn forecast_suffix<Tz: chrono::TimeZone>(
    lang: Lang,
    view: &AccountView,
    now: i64,
    tz: &Tz,
    clock24: bool,
) -> Option<String> {
    let reading = view.reading.as_ref().filter(|r| r.shows_figures())?;
    let headline = reading.headline();
    let first_out = reading
        .windows
        .iter()
        .filter(|w| {
            w.used_percent.is_some_and(|u| u < 100.0) && w.forecast.is_some_and(|f| f.runs_out())
        })
        .min_by_key(|w| w.forecast.and_then(|f| f.exhaust_at));
    if let Some(w) = first_out {
        let short = format::forecast_short(lang, w, now, tz, clock24)?;
        let is_headline = headline.is_some_and(|h| h.id == w.id);
        return Some(if is_headline {
            short
        } else {
            tf(
                lang,
                "{label}: {forecast}",
                &[
                    ("label", &codenotch_core::i18n::tr_label(lang, &w.label_key)),
                    ("forecast", &short),
                ],
            )
        });
    }
    format::forecast_short(lang, headline?, now, tz, clock24)
}

/// All accounts (enabled or not) in provider order, stable within a provider.
pub fn account_rows(
    lang: Lang,
    config: &Config,
    views: &[AccountView],
    now: i64,
) -> Vec<AccountRow> {
    account_rows_tz(
        lang,
        config,
        views,
        now,
        &chrono::Local,
        format::default_clock24(lang),
    )
}

/// [`account_rows`] with an explicit time zone and clock style (tests).
pub fn account_rows_tz<Tz: chrono::TimeZone>(
    lang: Lang,
    config: &Config,
    views: &[AccountView],
    now: i64,
    tz: &Tz,
    clock24: bool,
) -> Vec<AccountRow> {
    let order = config.settings.effective_provider_order();
    let rank = |k: &ProviderKind| order.iter().position(|o| o == k).unwrap_or(usize::MAX);
    let mut accounts: Vec<&Account> = config.accounts.iter().collect();
    accounts.sort_by_key(|a| rank(&a.provider));
    let n = accounts.len();
    // Both rows stay; the hidden one says whose ring shows its usage.
    let shared = codenotch_core::pool::shared_pools_hidden(views, &config.settings.hidden_accounts);
    accounts
        .into_iter()
        .enumerate()
        .map(|(index, a)| {
            let view = views.iter().find(|v| v.account.id == a.id);
            let reading = view.and_then(|v| v.reading.as_ref());
            let plan = reading
                .and_then(|r| r.plan.clone())
                .filter(|p| !p.trim().is_empty());
            let identity = identity_beside(&a.name, reading.and_then(|r| r.identity.as_deref()));
            let (meter, mut note, mut tone) =
                usage_of(lang, view, a.enabled, &config.settings, now, tz, clock24);
            if let Some(shown) = shared.get(&a.id).and_then(|id| config.account(id)) {
                let name = match shown.name.trim() {
                    "" => shown.provider.display_name(),
                    n => n,
                };
                note = tf(lang, "Same usage as {name}, shown once", &[("name", name)]);
                tone = Tone::Muted;
            }
            AccountRow {
                id: a.id.clone(),
                provider: a.provider.clone(),
                name: a.name.clone(),
                letters: a.provider.glyph_letters(),
                plan,
                identity,
                meter,
                note,
                tone,
                enabled: a.enabled,
                visible: !config.settings.hidden_accounts.contains(&a.id),
                removable: remove_blocked(config, &a.id).is_none(),
                signed_out: reading.is_some_and(|r| r.status == ReadingStatus::SignedOut),
                refreshing: view.is_some_and(|v| v.refreshing),
                // Every row moves (alone or with its provider) unless it is at an end.
                can_move_up: index > 0,
                can_move_down: index + 1 < n,
            }
        })
        .collect()
}

/// The Accounts page heading: a sentence from the data, and at most one supporting line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Heading {
    pub title: String,
    pub detail: Option<String>,
}

/// The Accounts heading for now, local time (see [`accounts_heading_tz`]).
pub fn accounts_heading(lang: Lang, config: &Config, views: &[AccountView], now: i64) -> Heading {
    accounts_heading_tz(
        lang,
        config,
        views,
        now,
        &chrono::Local,
        format::default_clock24(lang),
    )
}

/// The Accounts heading: "Cursor has reached its limit" (and when it resets) for an enabled
/// account already at 100 %; else "Codex runs out around 11:07 PM" for the enabled account
/// whose limit runs out first before its reset (the supporting line says how long it stays out, or how
/// many other accounts run out too); "No account runs out before its reset" when forecasts
/// exist and none does; plain "Accounts" with no readings, no forecast, or the forecast turned
/// off.
pub fn accounts_heading_tz<Tz: chrono::TimeZone>(
    lang: Lang,
    config: &Config,
    views: &[AccountView],
    now: i64,
    tz: &Tz,
    clock24: bool,
) -> Heading {
    let plain = Heading {
        title: t(lang, "Accounts").to_string(),
        detail: None,
    };
    // An account whose usage another one shows (same pool) is counted once, as the shown one.
    let shared = codenotch_core::pool::shared_pools_hidden(views, &config.settings.hidden_accounts);
    let counted = |a: &&Account| a.enabled && !shared.contains_key(&a.id);
    // An account already at its limit wins over any forecast (notch order when several).
    let reached = config.accounts.iter().filter(counted).find_map(|a| {
        let r = views
            .iter()
            .find(|v| v.account.id == a.id)?
            .reading
            .as_ref()
            .filter(|r| r.shows_figures())?;
        let full: Vec<_> = r
            .windows
            .iter()
            .filter(|w| w.count.is_none() && w.used_percent.is_some_and(|u| u >= 100.0))
            .collect();
        (!full.is_empty()).then(|| (a, full.iter().filter_map(|w| w.resets_at).max()))
    });
    if let Some((a, resets_at)) = reached {
        return Heading {
            title: tf(
                lang,
                "{name} has reached its limit",
                &[("name", a.name.trim())],
            ),
            detail: resets_at.filter(|at| *at > now).map(|at| {
                tf(
                    lang,
                    "It resets {when}.",
                    &[("when", &format::moment(lang, at, now, tz, clock24, false))],
                )
            }),
        };
    }
    if !config.settings.show_forecast {
        return plain;
    }
    let windows = || {
        config
            .accounts
            .iter()
            .filter(counted)
            .filter_map(|a| {
                let r = views
                    .iter()
                    .find(|v| v.account.id == a.id)?
                    .reading
                    .as_ref()
                    .filter(|r| r.shows_figures())?;
                Some((a, r))
            })
            .flat_map(|(a, r)| r.windows.iter().map(move |w| (a, w)))
            .filter(|(_, w)| w.count.is_none() && w.used_percent.is_some_and(|u| u < 100.0))
    };
    if !windows().any(|(_, w)| w.forecast.is_some()) {
        return plain;
    }
    // First moment each account runs out (its earliest window), soonest first.
    let mut outs: Vec<(&Account, i64, i64)> = Vec::new();
    for (a, w) in windows() {
        let Some(f) = w.forecast.filter(|f| f.runs_out()) else {
            continue;
        };
        let Some(at) = f.exhaust_at else { continue };
        match outs.iter_mut().find(|(b, _, _)| b.id == a.id) {
            Some(slot) if at < slot.1 => *slot = (a, at, f.resets_at),
            Some(_) => {}
            None => outs.push((a, at, f.resets_at)),
        }
    }
    outs.sort_by_key(|(_, at, _)| *at);
    let Some(&(first, at, resets_at)) = outs.first() else {
        return Heading {
            title: t(lang, "No account runs out before its reset").to_string(),
            detail: None,
        };
    };
    let when = format::moment(lang, at, now, tz, clock24, true);
    let title = tf(
        lang,
        "{name} runs out {when}",
        &[("name", first.name.trim()), ("when", &when)],
    );
    let others = outs.len() - 1;
    let detail = match others {
        0 => Some(tf(
            lang,
            "Then {d} without quota until it resets.",
            &[("d", &format::duration(lang, resets_at - at.max(now)))],
        )),
        1 => Some(t(lang, "One other account also runs out before its reset.").to_string()),
        n => Some(tf(
            lang,
            "{n} other accounts also run out before their reset.",
            &[("n", &n.to_string())],
        )),
    };
    Heading { title, detail }
}

/// Accounts worth showing in onboarding: everything except "not installed".
pub fn discovered_accounts(views: &[AccountView]) -> Vec<&AccountView> {
    views
        .iter()
        .filter(|v| {
            !matches!(
                v.reading.as_ref().map(|r| &r.status),
                Some(ReadingStatus::NotInstalled)
            )
        })
        .collect()
}

// ---------------------------------------------------------------------------------------------
// Update line
// ---------------------------------------------------------------------------------------------

/// The update row's and button's text after a hot-reload session's dry-run install.
pub const DEV_DOWNLOADED: &str = "Downloaded, not installed (dev mode)";

/// What the update button does.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UpdateAction {
    Check,
    /// Download (if needed) and install the version on offer.
    Install,
    Busy,
}

/// Status text and button for the update row. Never claims "up to date" before a completed
/// check. `checked_at`: last completed check (any outcome), added when the state lacks it.
pub fn update_line(
    lang: Lang,
    state: &UpdateState,
    checked_at: Option<i64>,
    now: i64,
) -> (String, UpdateAction) {
    let checked = |at: i64| {
        tf(
            lang,
            "checked {age}",
            &[("age", &format::age(lang, at, now))],
        )
    };
    let with_check = |text: String| match checked_at {
        Some(at) => format!("{text} · {}", checked(at)),
        None => text,
    };
    match state {
        UpdateState::Idle => (t(lang, "Not checked yet").to_string(), UpdateAction::Check),
        UpdateState::Checking { .. } => (t(lang, "Checking…").to_string(), UpdateAction::Busy),
        UpdateState::UpToDate { checked_at, .. } => (
            format!("{} · {}", t(lang, "Up to date"), checked(*checked_at)),
            UpdateAction::Check,
        ),
        UpdateState::Available {
            version, forced, ..
        } => {
            let key = if *forced {
                "Version {v} is required"
            } else {
                "Version {v} is available"
            };
            (
                with_check(tf(lang, key, &[("v", version)])),
                UpdateAction::Install,
            )
        }
        UpdateState::Downloading {
            version, progress, ..
        } => (
            tf(
                lang,
                "Downloading version {v}… {n}%",
                &[("v", version), ("n", &progress.to_string())],
            ),
            UpdateAction::Busy,
        ),
        UpdateState::Ready { version, .. } => (
            tf(lang, "Version {v} is ready to install", &[("v", version)]),
            UpdateAction::Install,
        ),
        UpdateState::Installing { .. } => (t(lang, "Installing…").to_string(), UpdateAction::Busy),
        UpdateState::DevDownloaded { .. } => (
            with_check(t(lang, DEV_DOWNLOADED).to_string()),
            UpdateAction::Install,
        ),
        UpdateState::Failed { message, .. } => (
            with_check(tf(
                lang,
                "Update failed: {msg}",
                &[("msg", codenotch_core::tr(lang, message))],
            )),
            UpdateAction::Check,
        ),
    }
}

/// The settings sidebar's update button, above "Quit CodeNotch".
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpdateButton {
    /// First line: "Update", or what runs.
    pub title: String,
    /// Second line: the version and where it stands, or the download percent.
    pub detail: String,
    /// Download progress 0..=100, drawn as a fill inside the button.
    pub progress: Option<u8>,
    /// A download or install runs: shown, not clickable, not a tab stop.
    pub busy: bool,
}

/// The update button for the updater `state` and `version` (`Snapshot::update_version`: the
/// newer version on offer, kept through a re-check or a failure that `state` forgets). Hidden
/// (`None`) without a version, or once up to date.
pub fn update_button(
    lang: Lang,
    state: &UpdateState,
    version: Option<&str>,
) -> Option<UpdateButton> {
    let version = version?;
    let idle = |detail: String| UpdateButton {
        title: t(lang, "Update").to_string(),
        detail,
        progress: None,
        busy: false,
    };
    Some(match state {
        UpdateState::UpToDate { .. } => return None,
        UpdateState::Downloading { progress, .. } => UpdateButton {
            title: t(lang, "Downloading…").to_string(),
            detail: tf(lang, "{n}%", &[("n", &progress.to_string())]),
            progress: Some((*progress).min(100)),
            busy: true,
        },
        UpdateState::Installing { version } => UpdateButton {
            title: t(lang, "Restarting…").to_string(),
            detail: tf(lang, "Version {v}", &[("v", version)]),
            progress: None,
            busy: true,
        },
        UpdateState::Ready { version, .. } => {
            idle(tf(lang, "Version {v} ready to install", &[("v", version)]))
        }
        // Hot reload: the dry run of an install finished; another click runs it again.
        UpdateState::DevDownloaded { .. } => idle(t(lang, DEV_DOWNLOADED).to_string()),
        // Available, and the states that lost the version (a re-check, a failure): still on
        // offer.
        UpdateState::Available { version, .. } => {
            idle(tf(lang, "Version {v} available", &[("v", version)]))
        }
        UpdateState::Idle | UpdateState::Checking { .. } | UpdateState::Failed { .. } => {
            idle(tf(lang, "Version {v} available", &[("v", version)]))
        }
    })
}

/// The update button's tooltip on the collapsed rail: both lines, " · " between them.
pub fn update_button_tip(b: &UpdateButton) -> String {
    format!("{} · {}", b.title, b.detail)
}

/// Validate the Teams server address: empty (the official server), `https://host[:port]`, or
/// `http://` to localhost only. An origin: no user info, path, query or fragment. The engine
/// checks it again before any request.
pub fn validate_teams_endpoint(text: &str) -> Result<String, FieldError> {
    let url = text.trim().trim_end_matches('/');
    if url.is_empty() {
        return Ok(String::new());
    }
    let lower = url.to_ascii_lowercase();
    let (host, local_only) = match (
        lower.strip_prefix("https://"),
        lower.strip_prefix("http://"),
    ) {
        (Some(h), _) => (h, false),
        (None, Some(h)) => (h, true),
        _ => return Err(FieldError::Url),
    };
    let name = if host.starts_with('[') {
        host.split(']')
            .next()
            .map(|h| format!("{h}]"))
            .unwrap_or_default()
    } else {
        host.split(':').next().unwrap_or("").to_string()
    };
    let bad = host.is_empty()
        || name.is_empty()
        || host.contains(['/', '?', '#', '@', '\\'])
        || url.chars().any(|c| c.is_whitespace() || c.is_control())
        || (local_only && !matches!(name.as_str(), "localhost" | "127.0.0.1" | "[::1]"));
    if bad {
        return Err(FieldError::Url);
    }
    Ok(url.to_string())
}

/// Accounts that can be shared with a team: enabled Claude and Codex accounts (others never
/// leave the PC). `(account, shared)` in config order.
pub fn teams_accounts(config: &Config) -> Vec<(&Account, bool)> {
    config
        .ordered_accounts()
        .into_iter()
        .filter(|a| {
            a.enabled
                && !a.uses_custom_endpoint()
                && matches!(a.provider, ProviderKind::Claude | ProviderKind::Codex)
        })
        .map(|a| (a, !config.settings.teams_excludes(&a.id)))
        .collect()
}

/// Status line of the Teams page.
pub fn teams_status_line(lang: Lang, status: &TeamsStatus) -> (String, Tone) {
    let team = status.team_name.as_deref().unwrap_or("");
    let error =
        |default: &str| t(lang, status.last_error.as_deref().unwrap_or(default)).to_string();
    match status.state {
        TeamsState::Off => (t(lang, "Turned off").to_string(), Tone::Muted),
        TeamsState::NotPaired => (t(lang, "Not connected to a team").to_string(), Tone::Normal),
        TeamsState::Active => {
            let mut line = tf(lang, "Connected to {team}", &[("team", team)]);
            if status.queued > 0 {
                line.push_str(" · ");
                line.push_str(&tf(
                    lang,
                    "{n} events waiting",
                    &[("n", &status.queued.to_string())],
                ));
            }
            (line, Tone::Normal)
        }
        TeamsState::Paused => (error("Sync paused, retrying"), Tone::Warn),
        TeamsState::Revoked => (error("Device revoked by the team"), Tone::Error),
        TeamsState::ConsentNeeded => (
            error("The team changed what it sees. Review and accept to resume."),
            Tone::Error,
        ),
        TeamsState::Error => (error("Cannot save Teams sync data"), Tone::Error),
    }
}

/// The device is paired (whatever the sync state).
pub fn teams_paired(status: &TeamsStatus) -> bool {
    status.team_name.is_some() && !matches!(status.state, TeamsState::Off | TeamsState::NotPaired)
}

/// Validate the update manifest address: empty (the official one) or `https://…`.
pub fn validate_update_url(text: &str) -> Result<String, FieldError> {
    let url = text.trim();
    if url.is_empty() {
        return Ok(String::new());
    }
    let lower = url.to_ascii_lowercase();
    let host = lower
        .strip_prefix("https://")
        .map(|r| r.split(['/', '?', '#']).next().unwrap_or(""))
        .unwrap_or("");
    if host.is_empty() || url.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err(FieldError::HttpsOnly);
    }
    Ok(url.to_string())
}

// ---------------------------------------------------------------------------------------------
// Analytics model
// ---------------------------------------------------------------------------------------------

/// A cost for display: the full figure when every token is priced; "≥ figure" when some tokens
/// have no price and something is priced; "—" when nothing is priced. `fmt` formats the number.
pub fn cost_text(cost_usd: f64, unpriced_tokens: u64, fmt: impl Fn(f64) -> String) -> String {
    if unpriced_tokens == 0 {
        fmt(cost_usd)
    } else if cost_usd > 0.0 {
        format!("≥ {}", fmt(cost_usd))
    } else {
        codenotch_core::format::DASH.to_string()
    }
}

/// Key of an account's plan in `planPricesEur`: "Claude Max", or the provider name when the
/// plan is unknown. The one documented format, `codenotch_core::config::plan_price_key`
/// (analytics reads the same keys).
pub fn plan_key(provider: &ProviderKind, plan: Option<&str>) -> String {
    codenotch_core::config::plan_price_key(provider, plan)
}

/// Price stored for a plan key (number or numeric string), EUR per month. Exact key first,
/// then a case-insensitive match (hand-edited files).
pub fn plan_price(settings: &Settings, key: &str) -> Option<f64> {
    let value = settings.plan_prices_eur.get(key).or_else(|| {
        settings
            .plan_prices_eur
            .iter()
            .find(|(k, _)| k.trim().eq_ignore_ascii_case(key.trim()))
            .map(|(_, v)| v)
    })?;
    match value {
        Value::Number(n) => n.as_f64(),
        Value::String(s) => parse_number(s),
        _ => None,
    }
    .filter(|v| v.is_finite() && *v >= 0.0)
}

/// Price of one plan line for the comparison: its own key (`"Claude Max"`), else the older /
/// hand-written forms analytics also accepts — the bare plan name, the provider display name,
/// the provider id (`"claude"`).
pub fn plan_price_any(
    settings: &Settings,
    provider: &ProviderKind,
    plan: Option<&str>,
) -> Option<f64> {
    plan_price(settings, &plan_key(provider, plan))
        .or_else(|| plan.and_then(|p| plan_price(settings, p)))
        .or_else(|| plan_price(settings, &plan_key(provider, None)))
        .or_else(|| plan_price(settings, provider.id()))
}

/// USD → EUR rate of the settings (0.92 when the stored one is unusable).
pub fn fx_rate(settings: &Settings) -> f64 {
    if settings.usd_to_eur.is_finite() && settings.usd_to_eur > 0.0 {
        settings.usd_to_eur
    } else {
        0.92
    }
}

/// Built-in list price of a plan in EUR per month (`codenotch_core::config::LIST_PRICES_USD`
/// converted with the `usdToEur` setting), `None` for a plan without one.
pub fn list_price_eur(
    settings: &Settings,
    provider: &ProviderKind,
    plan: Option<&str>,
) -> Option<f64> {
    codenotch_core::config::list_price_usd(provider, plan).map(|usd| usd * fx_rate(settings))
}

/// The monthly price used for one plan in the comparison.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum PlanPrice {
    /// Typed by the user (EUR / month).
    User(f64),
    /// No price typed: the built-in list price (EUR / month).
    List(f64),
    /// The user typed 0: leave this plan out of the comparison.
    Off,
    /// No price typed and no list price known.
    Unknown,
}

impl PlanPrice {
    /// EUR per month counted in the comparison.
    pub fn eur(self) -> Option<f64> {
        match self {
            PlanPrice::User(v) | PlanPrice::List(v) => Some(v),
            PlanPrice::Off | PlanPrice::Unknown => None,
        }
    }
}

/// Price of a plan: the user's (any accepted key form) always wins — a positive value is used,
/// `0` means "do not compare"; with nothing typed, the built-in list price when there is one.
pub fn resolve_plan_price(
    settings: &Settings,
    provider: &ProviderKind,
    plan: Option<&str>,
) -> PlanPrice {
    match plan_price_any(settings, provider, plan) {
        Some(v) if v > 0.0 => PlanPrice::User(v),
        Some(_) => PlanPrice::Off,
        None => {
            list_price_eur(settings, provider, plan).map_or(PlanPrice::Unknown, PlanPrice::List)
        }
    }
}

/// One plan line of the analytics page (unique key per provider).
#[derive(Debug, Clone, PartialEq)]
pub struct PlanLine {
    pub key: String,
    pub provider: ProviderKind,
    /// How many enabled accounts use this plan.
    pub accounts: usize,
    /// Plan name from the latest reading (`None` = unknown).
    pub plan: Option<String>,
}

/// Plans of the enabled accounts, in provider order, de-duplicated by key.
pub fn plan_lines(config: &Config, views: &[AccountView]) -> Vec<PlanLine> {
    let mut lines: Vec<PlanLine> = Vec::new();
    for account in config.ordered_accounts() {
        if matches!(
            account.provider,
            ProviderKind::Custom | ProviderKind::Other(_)
        ) {
            continue;
        }
        let plan = views
            .iter()
            .find(|v| v.account.id == account.id)
            .and_then(|v| v.reading.as_ref())
            .and_then(|r| r.plan.as_deref());
        let key = plan_key(&account.provider, plan);
        match lines.iter_mut().find(|l| l.key == key) {
            Some(l) => l.accounts += 1,
            None => lines.push(PlanLine {
                key,
                provider: account.provider.clone(),
                accounts: 1,
                plan: plan
                    .map(str::trim)
                    .filter(|p| !p.is_empty())
                    .map(str::to_string),
            }),
        }
    }
    lines
}

/// One provider line: API-equivalent cost vs plan cost over the period, both in EUR.
#[derive(Debug, Clone, PartialEq)]
pub struct Comparison {
    pub provider: ProviderKind,
    pub tokens: u64,
    pub sessions: u32,
    pub api_usd: f64,
    pub api_eur: f64,
    /// Plan cost pro rata over the period; `None` when no price is set for this provider.
    pub plan_eur: Option<f64>,
    /// Some of `plan_eur` comes from built-in list prices (an estimate).
    pub list_price: bool,
    /// Tokens without a known price: `api_*` (and the ratio) are then lower bounds.
    pub unpriced_tokens: u64,
}

/// Providers whose usage is read from logs kept on this PC (Claude Code transcripts, Codex
/// rollouts — the CLIs `codenotch-analytics` indexes): the only ones with an API-equivalent
/// cost, so the only plans ever compared. Cursor, Grok, Copilot … keep no such log.
pub fn keeps_usage_log(provider: &ProviderKind) -> bool {
    matches!(provider, ProviderKind::Claude | ProviderKind::Codex)
}

/// Monthly price (EUR) of every plan line of `provider` together (each line × its accounts),
/// and whether part of it is a built-in list price. `None` when no line has a price that
/// counts (all left out with 0, or unknown).
fn provider_month(
    config: &Config,
    plans: &[PlanLine],
    provider: &ProviderKind,
) -> (Option<f64>, bool) {
    let prices: Vec<PlanPrice> = plans
        .iter()
        .filter(|l| l.provider == *provider)
        .map(
            |l| match resolve_plan_price(&config.settings, &l.provider, l.plan.as_deref()) {
                PlanPrice::User(v) => PlanPrice::User(v * l.accounts as f64),
                PlanPrice::List(v) => PlanPrice::List(v * l.accounts as f64),
                other => other,
            },
        )
        .filter(|price| price.eur().is_some())
        .collect();
    let list_price = prices
        .iter()
        .any(|price| matches!(price, PlanPrice::List(_)));
    let month = (!prices.is_empty()).then(|| prices.iter().filter_map(|p| p.eur()).sum::<f64>());
    (month, list_price)
}

/// Per-provider comparison. `days` = analytics period. Usage of the machines that draw on
/// these plans only (this PC and the remote machines set to the same plans, see
/// `AnalyticsSummary::plan_usage`).
pub fn comparisons(
    summary: &AnalyticsSummary,
    config: &Config,
    views: &[AccountView],
) -> Vec<Comparison> {
    let fx = fx_rate(&config.settings);
    let days = f64::from(summary.days.max(1));
    let plans = plan_lines(config, views);
    summary
        .plan_usage()
        .iter()
        .map(|p| {
            // Only a provider with usage data (Claude Code / Codex transcripts) has an
            // API-equivalent cost: the plans of the others (Cursor, Grok, Copilot …) are never
            // weighed against it — each line only takes the plans of its own provider.
            let has_usage =
                keeps_usage_log(&p.provider) && (p.tokens.total() > 0 || p.cost_usd > 0.0);
            let (month, list_price) = if has_usage {
                provider_month(config, &plans, &p.provider)
            } else {
                (None, false)
            };
            Comparison {
                provider: p.provider.clone(),
                tokens: p.tokens.total(),
                sessions: p.sessions,
                api_usd: p.cost_usd,
                api_eur: p.cost_usd * fx,
                plan_eur: month.map(|m| m * days / codenotch_core::DAYS_PER_MONTH),
                list_price,
                unpriced_tokens: p.unpriced_tokens,
            }
        })
        .collect()
}

/// What one provider's plans gave over the analytics period: the API-equivalent cost of its
/// use against the plan price for the same days, both in EUR.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PlanOutcome {
    /// API-equivalent cost of the period (priced tokens only).
    pub used_eur: f64,
    /// Plan price over the period; `None` when no plan line has a price that counts.
    pub paid_eur: Option<f64>,
    /// Some tokens have no price: `used_eur` and the ratio are lower bounds ("≥").
    pub lower_bound: bool,
    /// Part of `paid_eur` is a built-in list price, an estimate ("≈").
    pub list_price: bool,
}

impl PlanOutcome {
    /// Used / paid ("×N"), when a price counts.
    pub fn ratio(&self) -> Option<f64> {
        self.paid_eur
            .filter(|p| *p > 0.0 && p.is_finite())
            .map(|p| (self.used_eur / p).max(0.0))
    }
    /// Filled share of the meter whose track is the plan price: min(used / paid, 1).
    pub fn fill(&self) -> f32 {
        self.ratio().map_or(0.0, |r| r.clamp(0.0, 1.0) as f32)
    }
    /// The use reached the plan price (the meter turns green).
    pub fn pays_off(&self) -> bool {
        self.ratio().is_some_and(|r| r >= 1.0)
    }
}

/// One provider of the "Plans" section: its outcome once, and the price field of each of its
/// plan lines (several when its accounts are on different plans; usage is never split
/// between plans).
#[derive(Debug, Clone, PartialEq)]
pub struct PlanGroup {
    pub provider: ProviderKind,
    pub lines: Vec<PlanLine>,
    /// `None` before there are figures.
    pub outcome: Option<PlanOutcome>,
}

/// The "Plans" section: the comparable providers, and the providers of the other plan lines
/// (no usage log on this PC, never compared; their saved prices stay in the config).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct PlansModel {
    pub groups: Vec<PlanGroup>,
    pub uncompared: Vec<ProviderKind>,
}

/// Build the "Plans" section. `summary`: the figures of the period (`None` while there are
/// none). It follows the period only: every comparable provider is listed whatever the page's
/// provider / model filter.
pub fn plans_model(
    summary: Option<&AnalyticsSummary>,
    config: &Config,
    views: &[AccountView],
) -> PlansModel {
    let fx = fx_rate(&config.settings);
    let lines = plan_lines(config, views);
    let mut model = PlansModel::default();
    for line in &lines {
        if !keeps_usage_log(&line.provider) {
            if !model.uncompared.contains(&line.provider) {
                model.uncompared.push(line.provider.clone());
            }
            continue;
        }
        if let Some(g) = model
            .groups
            .iter_mut()
            .find(|g| g.provider == line.provider)
        {
            g.lines.push(line.clone());
            continue;
        }
        let outcome = summary.map(|s| {
            let usage = s.plan_usage().iter().find(|p| p.provider == line.provider);
            let (month, list_price) = provider_month(config, &lines, &line.provider);
            let days = f64::from(s.days.max(1));
            PlanOutcome {
                used_eur: usage.map_or(0.0, |u| u.cost_usd * fx),
                paid_eur: month.map(|m| m * days / codenotch_core::DAYS_PER_MONTH),
                lower_bound: usage.is_some_and(|u| u.unpriced_tokens > 0),
                list_price,
            }
        });
        model.groups.push(PlanGroup {
            provider: line.provider.clone(),
            lines: vec![line.clone()],
            outcome,
        });
    }
    model
}

/// Analytics page state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AnalyticsState {
    /// Nothing computed yet and no request made.
    NotComputed,
    /// A refresh was requested and no new summary arrived yet.
    Loading,
    /// A summary with no tokens at all.
    Empty,
    Ready,
}

/// `requested_at`: `generated_at` of the summary shown when the user pressed Refresh
/// (`Some(0)` when there was none).
pub fn analytics_state(
    summary: Option<&AnalyticsSummary>,
    requested_at: Option<i64>,
) -> AnalyticsState {
    let generated = summary.map(|s| s.generated_at).unwrap_or(0);
    if requested_at.is_some_and(|r| r == generated) {
        return AnalyticsState::Loading;
    }
    match summary {
        None => AnalyticsState::NotComputed,
        Some(s) if s.total_tokens.total() == 0 && s.per_day.is_empty() => AnalyticsState::Empty,
        Some(_) => AnalyticsState::Ready,
    }
}

/// What the statistics page shows.
#[derive(Debug, Clone, PartialEq)]
pub enum AnalyticsView {
    /// The figures; `refreshing`: a refresh runs, they are the previous ones (dimmed).
    Figures { refreshing: bool },
    /// A refresh runs and there is nothing to show yet.
    Reading,
    /// The last run failed and there is nothing to show (error and a Retry).
    Failed(String),
    /// A summary without any usage in its period.
    Empty { days: u32 },
    /// Nothing computed (or a summary without the detailed tables) and no request pending.
    Idle,
}

/// The summary has figures to draw (the detailed tables included).
fn has_figures(s: &AnalyticsSummary) -> bool {
    analytics_state(Some(s), None) == AnalyticsState::Ready && !s.detail.facts.is_empty()
}

/// What the page shows for `summary` and a pending request (see [`analytics_state`]): figures
/// already there stay while a refresh runs.
pub fn analytics_view(
    summary: Option<&AnalyticsSummary>,
    requested_at: Option<i64>,
) -> AnalyticsView {
    let loading = analytics_state(summary, requested_at) == AnalyticsState::Loading;
    match summary {
        Some(s) if has_figures(s) => AnalyticsView::Figures {
            refreshing: loading,
        },
        _ if loading => AnalyticsView::Reading,
        Some(s) if s.error.is_some() => AnalyticsView::Failed(s.error.clone().unwrap_or_default()),
        Some(s) if analytics_state(Some(s), None) == AnalyticsState::Empty => {
            AnalyticsView::Empty { days: s.days }
        }
        _ => AnalyticsView::Idle,
    }
}

/// Whether opening the page should ask the engine for a run by itself: nothing to show, no
/// request pending and none asked automatically yet by this window (`already`), so an engine
/// that is off, answers nothing or fails is never asked again in a loop.
pub fn should_auto_refresh(
    summary: Option<&AnalyticsSummary>,
    requested_at: Option<i64>,
    already: bool,
) -> bool {
    !already && requested_at.is_none() && analytics_view(summary, None) == AnalyticsView::Idle
}

/// How an analytics refresh ended, once the summary changed: `Ok(message key)` or
/// `Err(engine message)`. `None` while the summary is still the one shown when Refresh was
/// pressed (`requested_at`).
pub fn analytics_outcome(
    summary: Option<&AnalyticsSummary>,
    requested_at: i64,
) -> Option<Result<&'static str, String>> {
    let s = summary?;
    if s.generated_at == requested_at {
        return None;
    }
    Some(match &s.error {
        Some(err) => Err(err.clone()),
        None => Ok("Statistics updated"),
    })
}

/// Toast kind of an engine notice (`Event::Notice`, already translated).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NoticeKind {
    Success,
    Info,
    Error,
}

/// Notices are plain strings: the few confirmations and the "busy" note are recognised (in
/// either language, with or without the final period); anything else is a failure (sign-in
/// failed, secret not stored, setting refused, shortcut not registered …).
pub fn notice_kind(text: &str) -> NoticeKind {
    // The engine's own wording (crates/engine/src/i18n.rs), both languages.
    const SUCCESS: &[&str] = &[
        "Test message sent",
        "Message de test envoyé",
        "Hooks installed",
        "Hooks installés",
        "Hooks removed",
        "Hooks retirés",
        "Saved",
        "Enregistré",
        "The notch is back in the middle",
    ];
    const INFO: &[&str] = &[
        "Hooks are already being updated; try again in a moment",
        "Les hooks sont déjà en cours de mise à jour ; réessayez dans un instant",
    ];
    let norm = |s: &str| s.trim().trim_end_matches('.').to_lowercase();
    let text = norm(text);
    let matches = |keys: &[&str]| keys.iter().any(|k| norm(k) == text);
    if matches(SUCCESS) || text == norm(t(Lang::Fr, "The notch is back in the middle")) {
        NoticeKind::Success
    } else if matches(INFO) {
        NoticeKind::Info
    } else {
        NoticeKind::Error
    }
}

// ---------------------------------------------------------------------------------------------
// Remote machines (Analytics page, "Machines" section)
// ---------------------------------------------------------------------------------------------

/// A whole count with grouped thousands: "1,234" (en) / "1 234" (fr, no-break space, as the
/// amounts).
pub fn count_text(lang: Lang, n: u64) -> String {
    let digits = n.to_string();
    let sep = if lang == Lang::Fr { "\u{a0}" } else { "," };
    let len = digits.len();
    let mut out = String::with_capacity(len + len / 3 * sep.len());
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (len - i).is_multiple_of(3) {
            out.push_str(sep);
        }
        out.push(c);
    }
    out
}

/// "1 session" / "1,234 sessions".
fn sessions_text(lang: Lang, n: u64) -> String {
    let key = if n == 1 {
        "{n} session"
    } else {
        "{n} sessions"
    };
    tf(lang, key, &[("n", &count_text(lang, n))])
}

/// One line under a machine's name: its text and colour family.
#[derive(Debug, Clone, PartialEq)]
pub struct StatusLine {
    pub text: String,
    pub tone: Tone,
}

impl StatusLine {
    fn new(text: impl Into<String>, tone: Tone) -> Self {
        Self {
            text: text.into(),
            tone,
        }
    }
}

/// An engine message about a machine, `{host}` filled with its SSH host.
pub fn remote_error_text(lang: Lang, kind: codenotch_core::RemoteErrorKind, host: &str) -> String {
    codenotch_core::i18n::fill(kind.message(lang), &[("host", host)])
}

/// The status lines of a machine row: where its reading stands ("Reading…", "First read in
/// progress…", "Read 3m ago · 1,234 sessions", or why the last read failed, in the warning tone,
/// with "Figures from … kept." when an earlier read worked), then the compressed Codex sessions
/// the machine could not read, if any. `status`: the engine's (`None` before the first
/// snapshot that knows the machine).
pub fn remote_status_lines(
    lang: Lang,
    machine: &RemoteMachine,
    status: Option<&RemoteStatus>,
    now: i64,
) -> Vec<StatusLine> {
    if !machine.enabled {
        return vec![StatusLine::new(
            t(
                lang,
                "Off: not read and left out of the figures. Its history stays on this PC.",
            ),
            Tone::Muted,
        )];
    }
    let default = RemoteStatus::default();
    let st = status.unwrap_or(&default);
    let sessions = u64::from(st.sessions);
    let mut lines = Vec::new();
    match st.state {
        RemoteState::Reading { more } if more || st.last_ok_at.is_none() => {
            let mut text = t(lang, "First read in progress…").to_string();
            if sessions > 0 {
                text = tf(
                    lang,
                    "{text} · {sessions} so far",
                    &[
                        ("text", &text),
                        ("sessions", &sessions_text(lang, sessions)),
                    ],
                );
            }
            lines.push(StatusLine::new(text, Tone::Muted));
        }
        RemoteState::Reading { .. } => {
            lines.push(StatusLine::new(t(lang, "Reading…"), Tone::Muted));
        }
        RemoteState::Ok => {
            let when = format::age(lang, st.last_ok_at.unwrap_or(now), now);
            lines.push(StatusLine::new(
                tf(
                    lang,
                    "Read {when} · {sessions}",
                    &[
                        ("when", &when),
                        ("sessions", &sessions_text(lang, sessions)),
                    ],
                ),
                Tone::Muted,
            ));
        }
        RemoteState::Failed => {
            let text = match st.error {
                Some(kind) => remote_error_text(lang, kind, &machine.ssh_host),
                None => t(lang, "The last read failed.").to_string(),
            };
            lines.push(StatusLine::new(text, Tone::Warn));
            if let Some(at) = st.last_ok_at {
                lines.push(StatusLine::new(
                    tf(
                        lang,
                        "Figures from {when} kept.",
                        &[("when", &format::age(lang, at, now))],
                    ),
                    Tone::Muted,
                ));
            }
        }
        RemoteState::Never => {
            lines.push(StatusLine::new(
                t(lang, "Waiting for the first read…"),
                Tone::Muted,
            ));
        }
    }
    if st.skipped_zst > 0 {
        let n = u64::from(st.skipped_zst);
        let key = if n == 1 {
            "1 compressed Codex session could not be read (it needs Python 3.14 or the zstd command on the machine)."
        } else {
            "{n} compressed Codex sessions could not be read (they need Python 3.14 or the zstd command on the machine)."
        };
        lines.push(StatusLine::new(
            tf(lang, key, &[("n", &count_text(lang, n))]),
            Tone::Warn,
        ));
    }
    lines
}

/// "Read now" can start a read: the machine is on and no read is running.
pub fn remote_can_read_now(machine: &RemoteMachine, status: Option<&RemoteStatus>) -> bool {
    machine.enabled && !status.is_some_and(|s| matches!(s.state, RemoteState::Reading { .. }))
}

/// What the add row's SSH field holds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HostInput {
    /// Nothing typed: Test and Add are disabled, no message.
    Empty,
    /// Not a valid SSH host: the message says why (an English i18n key).
    Invalid(&'static str),
    /// A machine with this host is listed already.
    Duplicate,
    /// A valid, new host (trimmed).
    Ok(String),
}

impl HostInput {
    /// The host to test or add.
    pub fn host(&self) -> Option<&str> {
        match self {
            HostInput::Ok(h) => Some(h),
            _ => None,
        }
    }

    /// The inline message under the field (an English i18n key).
    pub fn message(&self) -> Option<&'static str> {
        match self {
            HostInput::Invalid(msg) => Some(msg),
            HostInput::Duplicate => Some(Refusal::DuplicateMachine.message()),
            HostInput::Empty | HostInput::Ok(_) => None,
        }
    }
}

/// Check the add row's field as it is typed (surrounding spaces ignored), with
/// [`codenotch_core::validate_ssh_host`] and against the machines already listed.
pub fn check_host_input(text: &str, machines: &[RemoteMachine]) -> HostInput {
    let host = text.trim();
    match codenotch_core::validate_ssh_host(host) {
        Err(SshHostError::Empty) => HostInput::Empty,
        Err(SshHostError::TooLong) => HostInput::Invalid("Too long: 255 characters at most"),
        Err(SshHostError::BadChar) => {
            HostInput::Invalid("Only letters, digits and . _ @ : - (no spaces or quotes)")
        }
        Err(SshHostError::BadForm) => HostInput::Invalid(Refusal::InvalidHost.message()),
        Ok(()) if host_listed(machines, host) => HostInput::Duplicate,
        Ok(()) => HostInput::Ok(host.to_string()),
    }
}

/// The line under the add row for the last connection test, when it was for `host` (the
/// field's current value; a test of anything else is ignored): "Testing…", "Connected ·
/// Python 3.12.1 · 12 Claude and 34 Codex sessions" (plus the compressed sessions the machine
/// cannot read), or why it failed, in the warning tone.
pub fn remote_test_line(lang: Lang, test: Option<&RemoteTest>, host: &str) -> Option<StatusLine> {
    let test = test.filter(|t| !host.is_empty() && t.ssh_host == host)?;
    Some(match &test.state {
        RemoteTestState::Testing => StatusLine::new(t(lang, "Testing…"), Tone::Muted),
        RemoteTestState::Done { report } => {
            let mut text = tf(
                lang,
                "Connected · Python {version} · {claude} Claude and {codex} Codex sessions",
                &[
                    ("version", &report.python),
                    ("claude", &count_text(lang, u64::from(report.claude_files))),
                    ("codex", &count_text(lang, u64::from(report.codex_files))),
                ],
            );
            if report.zst_files > 0 && !report.zst_supported {
                text = tf(
                    lang,
                    "{text} · {n} compressed ones cannot be read there",
                    &[
                        ("text", &text),
                        ("n", &count_text(lang, u64::from(report.zst_files))),
                    ],
                );
            }
            StatusLine::new(text, Tone::Normal)
        }
        RemoteTestState::Failed { error } => {
            StatusLine::new(remote_error_text(lang, *error, host), Tone::Warn)
        }
    })
}

/// A connection test of `host` is running (its Test button waits).
pub fn remote_testing(test: Option<&RemoteTest>, host: &str) -> bool {
    test.is_some_and(|t| t.ssh_host == host && t.state == RemoteTestState::Testing)
}

#[cfg(test)]
mod tests {
    use super::*;
    use codenotch_core::model::{
        DailyUsage, ModelUsage, ProviderUsage, Reading, Snapshot, TokenCounts,
    };

    fn config_with(kinds: &[ProviderKind]) -> Config {
        let mut c = Config::default();
        for (i, k) in kinds.iter().enumerate() {
            let mut a = Account::new(k.clone(), format!("acc{i}"));
            a.id = format!("id{i}");
            c.accounts.push(a);
        }
        c
    }

    #[test]
    fn thresholds_keep_warn_below_critical() {
        let mut c = Config::default();
        apply(&mut c, &Edit::WarnPercent(97)).unwrap();
        assert_eq!(
            (c.settings.alert_percent, c.settings.critical_percent),
            (97, 98)
        );
        apply(&mut c, &Edit::CriticalPercent(50)).unwrap();
        assert_eq!(
            (c.settings.alert_percent, c.settings.critical_percent),
            (49, 50)
        );
        apply(&mut c, &Edit::WarnPercent(0)).unwrap();
        assert_eq!(c.settings.alert_percent, 1);
        apply(&mut c, &Edit::WarnPercent(255)).unwrap();
        assert_eq!(
            (c.settings.alert_percent, c.settings.critical_percent),
            (99, 100)
        );
        apply(&mut c, &Edit::CriticalPercent(1)).unwrap();
        assert_eq!(
            (c.settings.alert_percent, c.settings.critical_percent),
            (1, 2)
        );
        apply(&mut c, &Edit::ResetLimits).unwrap();
        assert_eq!(
            (c.settings.alert_percent, c.settings.critical_percent),
            (WARN_DEFAULT, CRIT_DEFAULT)
        );
    }

    #[test]
    fn simple_edits_touch_their_key_only() {
        let mut c = Config::default();
        c.settings.extra.insert("futureFlag".into(), Value::from(3));
        c.extra.insert("top".into(), Value::from("keep"));
        let before = c.clone();
        apply(&mut c, &Edit::Theme(ThemeMode::Dark)).unwrap();
        apply(&mut c, &Edit::Language(Lang::Fr)).unwrap();
        apply(&mut c, &Edit::PollSeconds(10)).unwrap();
        assert_eq!(c.settings.theme, ThemeMode::Dark);
        assert_eq!(c.settings.language, "fr");
        assert_eq!(c.settings.poll_seconds, 30, "clamped to the engine's range");
        assert_eq!(c.settings.extra, before.settings.extra);
        assert_eq!(c.extra, before.extra);
        let json = serde_json::to_value(&c).unwrap();
        assert_eq!(json["settings"]["futureFlag"], 3);
        assert_eq!(json["top"], "keep");
    }

    #[test]
    fn show_mode_keeps_legacy_widget_flag() {
        let mut c = Config::default();
        apply(&mut c, &Edit::ShowMode(ShowMode::Hidden)).unwrap();
        assert_eq!(c.settings.show_mode(), ShowMode::Hidden);
        assert!(!c.settings.widget);
        apply(&mut c, &Edit::ShowMode(ShowMode::Always)).unwrap();
        assert!(c.settings.widget);
    }

    #[test]
    fn last_notch_account_cannot_be_turned_off_or_hidden() {
        let mut c = config_with(&[ProviderKind::Claude, ProviderKind::Codex]);
        apply(
            &mut c,
            &Edit::AccountVisible {
                id: "id0".into(),
                on: false,
            },
        )
        .unwrap();
        assert_eq!(c.settings.hidden_accounts, vec!["id0".to_string()]);
        let before = c.clone();
        assert_eq!(
            apply(
                &mut c,
                &Edit::AccountEnabled {
                    id: "id1".into(),
                    on: false
                }
            ),
            Err(Refusal::LastNotchAccount)
        );
        assert_eq!(
            apply(
                &mut c,
                &Edit::AccountVisible {
                    id: "id1".into(),
                    on: false
                }
            ),
            Err(Refusal::LastNotchAccount)
        );
        assert_eq!(c, before, "refused edits leave the config untouched");
        apply(
            &mut c,
            &Edit::AccountVisible {
                id: "id0".into(),
                on: true,
            },
        )
        .unwrap();
        assert!(c.settings.hidden_accounts.is_empty());
        apply(
            &mut c,
            &Edit::AccountEnabled {
                id: "id1".into(),
                on: false,
            },
        )
        .unwrap();
        assert!(!c.accounts[1].enabled);
        assert_eq!(
            apply(
                &mut c,
                &Edit::AccountEnabled {
                    id: "nope".into(),
                    on: false
                }
            ),
            Err(Refusal::UnknownAccount)
        );
    }

    #[test]
    fn empty_config_allows_enabling() {
        let mut c = config_with(&[ProviderKind::Claude]);
        c.accounts[0].enabled = false;
        apply(
            &mut c,
            &Edit::AccountEnabled {
                id: "id0".into(),
                on: true,
            },
        )
        .unwrap();
        assert!(c.accounts[0].enabled);
    }

    #[test]
    fn rename_add_remove_accounts() {
        let mut c = config_with(&[ProviderKind::Claude, ProviderKind::Codex]);
        assert_eq!(
            apply(
                &mut c,
                &Edit::RenameAccount {
                    id: "id0".into(),
                    name: "  ".into()
                }
            ),
            Err(Refusal::EmptyName)
        );
        apply(
            &mut c,
            &Edit::RenameAccount {
                id: "id0".into(),
                name: " Claude · work ".into(),
            },
        )
        .unwrap();
        assert_eq!(c.accounts[0].name, "Claude · work");

        let custom = new_custom_account(" Team ", " https://x.example/usage ", true);
        let id = custom.id.clone();
        assert_eq!(custom.endpoint, "https://x.example/usage");
        assert!(custom.has_secret && custom.secret_env.is_empty());
        apply(&mut c, &Edit::AddAccount(Box::new(custom))).unwrap();
        assert_eq!(c.accounts.len(), 3);
        apply(
            &mut c,
            &Edit::AccountVisible {
                id: id.clone(),
                on: false,
            },
        )
        .unwrap();
        apply(&mut c, &Edit::RemoveAccount(id.clone())).unwrap();
        assert_eq!(c.accounts.len(), 2);
        assert!(!c.settings.hidden_accounts.contains(&id));
    }

    #[test]
    fn remove_marks_discovered_accounts_and_undo_restores_exactly() {
        let mut c = config_with(&[
            ProviderKind::Claude,
            ProviderKind::Claude,
            ProviderKind::Codex,
        ]);
        c.accounts[1].profile_path = "C:\\Users\\x\\.claude-2".into();
        c.accounts[1].name = "Claude (2)".into();
        apply(
            &mut c,
            &Edit::AccountVisible {
                id: "id1".into(),
                on: false,
            },
        )
        .unwrap();
        let before = c.clone();

        let removal = removal_of(&c, "id1").unwrap();
        assert_eq!((removal.index, removal.hidden), (1, true));
        assert_eq!(remove_blocked(&c, "id1"), None);
        apply(&mut c, &Edit::RemoveAccount("id1".into())).unwrap();
        assert!(c.account("id1").is_none());
        assert!(!c.settings.hidden_accounts.contains(&"id1".to_string()));
        // A marker so discovery does not bring it back (provider + folder + name).
        assert_eq!(c.settings.removed_accounts.len(), 1);
        let m = &c.settings.removed_accounts[0];
        assert_eq!(m.provider, ProviderKind::Claude);
        assert_eq!(m.name, "Claude (2)");
        assert!(m.same_profile(&removal.account));
        // Removing it again (same profile, new id) does not stack markers.
        let mut again = removal.account.clone();
        again.id = "id9".into();
        apply(&mut c, &Edit::AddAccount(Box::new(again))).unwrap();
        apply(&mut c, &Edit::RemoveAccount("id9".into())).unwrap();
        assert_eq!(c.settings.removed_accounts.len(), 1);

        // Undo: same place, same hidden flag, marker gone — the config as it was.
        apply(&mut c, &Edit::RestoreAccount(Box::new(removal.clone()))).unwrap();
        assert_eq!(c, before);
        // Restoring twice adds nothing.
        apply(&mut c, &Edit::RestoreAccount(Box::new(removal))).unwrap();
        assert_eq!(c, before);
    }

    #[test]
    fn custom_endpoints_leave_no_marker_and_add_back_drops_one() {
        let mut c = config_with(&[ProviderKind::Claude]);
        let custom = new_custom_account("Team", "https://x.example/usage", false);
        let id = custom.id.clone();
        apply(&mut c, &Edit::AddAccount(Box::new(custom))).unwrap();
        apply(&mut c, &Edit::RemoveAccount(id)).unwrap();
        assert!(c.settings.removed_accounts.is_empty());

        apply(
            &mut c,
            &Edit::AddAccount(Box::new(Account::new(ProviderKind::Codex, "Codex"))),
        )
        .unwrap();
        let codex = c.accounts.last().unwrap().id.clone();
        apply(&mut c, &Edit::RemoveAccount(codex)).unwrap();
        assert_eq!(c.settings.removed_accounts.len(), 1);
        apply(&mut c, &Edit::ForgetRemoved(5)).unwrap(); // out of range: no-op
        assert_eq!(c.settings.removed_accounts.len(), 1);
        apply(&mut c, &Edit::ForgetRemoved(0)).unwrap();
        assert!(c.settings.removed_accounts.is_empty());
    }

    #[test]
    fn the_last_notch_account_cannot_be_removed() {
        let c = config_with(&[ProviderKind::Claude]);
        assert_eq!(remove_blocked(&c, "id0"), Some(Refusal::LastNotchAccount));
        assert_eq!(remove_blocked(&c, "nope"), Some(Refusal::UnknownAccount));
        let mut c2 = c.clone();
        assert_eq!(
            apply(&mut c2, &Edit::RemoveAccount("id0".into())),
            Err(Refusal::LastNotchAccount)
        );
        assert_eq!(c2, c);
    }

    #[test]
    fn plan_prices_round_trip_and_remove() {
        let mut c = Config::default();
        apply(
            &mut c,
            &Edit::PlanPrice {
                key: "Claude Max".into(),
                eur: Some(108.0),
            },
        )
        .unwrap();
        assert_eq!(plan_price(&c.settings, "Claude Max"), Some(108.0));
        c.settings
            .plan_prices_eur
            .insert("Codex Plus".into(), Value::from("21,6"));
        assert_eq!(plan_price(&c.settings, "Codex Plus"), Some(21.6));
        apply(
            &mut c,
            &Edit::PlanPrice {
                key: "Claude Max".into(),
                eur: None,
            },
        )
        .unwrap();
        assert_eq!(plan_price(&c.settings, "Claude Max"), None);
        apply(&mut c, &Edit::UsdToEur(f64::NAN)).unwrap();
        assert_eq!(c.settings.usd_to_eur, 0.92);
        apply(&mut c, &Edit::UsdToEur(0.95)).unwrap();
        assert_eq!(c.settings.usd_to_eur, 0.95);
    }

    #[test]
    fn numbers_accept_french_and_english_decimals() {
        assert_eq!(parse_number("0,92"), Some(0.92));
        assert_eq!(parse_number("0.92"), Some(0.92));
        assert_eq!(parse_number(" 1 234,5 € "), Some(1234.5));
        assert_eq!(parse_number("1\u{202f}234,5"), Some(1234.5));
        assert_eq!(parse_number("1,234.5"), Some(1234.5));
        assert_eq!(parse_number("1.234,5"), Some(1234.5));
        assert_eq!(parse_number("21.6 $"), Some(21.6));
        assert_eq!(parse_number(""), None);
        assert_eq!(parse_number("abc"), None);
        assert_eq!(parse_number("inf"), None);
        assert_eq!(parse_price(""), Ok(None));
        assert_eq!(parse_price("-3"), Err(FieldError::OutOfRange));
        assert_eq!(parse_price("x"), Err(FieldError::NotANumber));
        assert_eq!(parse_rate("0"), Err(FieldError::OutOfRange));
        assert_eq!(parse_rate("0,9"), Ok(0.9));
        assert_eq!(format_number(Lang::Fr, 0.92), "0,92");
        assert_eq!(format_number(Lang::En, 108.0), "108");
        assert_eq!(format_number(Lang::En, 21.599999), "21.6");
        assert_eq!(parse_number(&format_number(Lang::Fr, 1234.5)), Some(1234.5));
    }

    #[test]
    fn endpoint_and_names() {
        assert_eq!(
            validate_endpoint(" https://usage.example.com/q "),
            Ok("https://usage.example.com/q".into())
        );
        assert!(validate_endpoint("http://127.0.0.1:9/u").is_ok());
        assert_eq!(
            validate_endpoint("http://example.com/u"),
            Err(FieldError::Url)
        );
        assert_eq!(
            validate_endpoint("https://exa mple.com"),
            Err(FieldError::Url)
        );
        assert_eq!(validate_endpoint(""), Err(FieldError::Url));
        assert_eq!(validate_name("  "), Err(FieldError::EmptyName));
        assert_eq!(validate_name(&"x".repeat(100)).unwrap().len(), 60);
    }

    #[test]
    fn hotkeys_normalise_or_fail() {
        assert_eq!(
            normalize_hotkey("ctrl + alt + n"),
            Ok(Some("Ctrl+Alt+N".into()))
        );
        assert_eq!(
            normalize_hotkey("Shift+Win+F12"),
            Ok(Some("Shift+Win+F12".into()))
        );
        assert_eq!(
            normalize_hotkey("Win+Shift+F12"),
            Ok(Some("Shift+Win+F12".into()))
        );
        assert_eq!(
            normalize_hotkey("Alt+Control+pgup"),
            Ok(Some("Ctrl+Alt+PageUp".into()))
        );
        assert_eq!(normalize_hotkey(""), Ok(None));
        assert_eq!(normalize_hotkey("N"), Err(FieldError::HotkeyFormat));
        assert_eq!(normalize_hotkey("Shift+N"), Err(FieldError::HotkeyFormat));
        assert_eq!(
            normalize_hotkey("Ctrl+Ctrl+N"),
            Err(FieldError::HotkeyFormat)
        );
        assert_eq!(normalize_hotkey("Ctrl+N+M"), Err(FieldError::HotkeyFormat));
        assert_eq!(normalize_hotkey("Ctrl+"), Err(FieldError::HotkeyFormat));
        assert_eq!(normalize_hotkey("Ctrl+F25"), Err(FieldError::HotkeyFormat));
        assert_eq!(normalize_hotkey("Ctrl+F01"), Err(FieldError::HotkeyFormat));
        assert_eq!(normalize_hotkey("Ctrl+Alt"), Err(FieldError::HotkeyFormat));
        assert_eq!(normalize_hotkey("Ctrl+é"), Err(FieldError::HotkeyFormat));
    }

    #[test]
    fn notification_fields() {
        assert_eq!(validate_chat_id(" -100123 "), Ok("-100123".into()));
        assert_eq!(validate_chat_id("@my_channel"), Ok("@my_channel".into()));
        assert_eq!(validate_chat_id(""), Ok(String::new()));
        assert_eq!(validate_chat_id("12a"), Err(FieldError::ChatId));
        assert_eq!(validate_chat_id("@"), Err(FieldError::ChatId));
        assert!(validate_telegram_token("123456:ABCdefGhIJKlmNoPQRsTUVwxyZ_12").is_ok());
        assert_eq!(
            validate_telegram_token("123456"),
            Err(FieldError::TelegramToken)
        );
        assert_eq!(
            validate_telegram_token("abc:ABCdefGhIJKlmNoPQRsTUVwxyZ"),
            Err(FieldError::TelegramToken)
        );
        assert!(validate_discord_webhook("https://discord.com/api/webhooks/1/x").is_ok());
        assert_eq!(
            validate_discord_webhook("http://discord.com/api/webhooks/1/x"),
            Err(FieldError::DiscordWebhook)
        );
    }

    #[test]
    fn sync_adopts_external_changes_and_keeps_pending_edits() {
        let base = Config::default();
        let mut edited = base.clone();
        let mut sync = Sync::new(base.clone());
        // Same snapshot again: nothing.
        assert!(!sync.on_snapshot(&mut edited, &base));
        // Debounced slider edit, then an engine-side change (new account).
        apply(&mut edited, &Edit::WarnPercent(60)).unwrap();
        sync.record_pending(Edit::WarnPercent(60));
        assert!(sync.pending_thresholds());
        let mut external = base.clone();
        external
            .accounts
            .push(Account::new(ProviderKind::Claude, "new"));
        assert!(sync.on_snapshot(&mut edited, &external));
        assert_eq!(edited.accounts.len(), 1, "external change adopted");
        assert_eq!(edited.settings.alert_percent, 60, "pending edit survives");
        // Sending clears pending.
        sync.record_sent(edited.clone());
        assert!(!sync.has_pending());
    }

    #[test]
    fn sync_ignores_stale_echoes_while_newer_saves_are_in_flight() {
        let base = Config::default();
        let mut edited = base.clone();
        let mut sync = Sync::new(base.clone());
        apply(&mut edited, &Edit::Theme(ThemeMode::Dark)).unwrap();
        let first = edited.clone();
        sync.record_sent(first.clone());
        apply(&mut edited, &Edit::Edge(Edge::Left)).unwrap();
        let second = edited.clone();
        sync.record_sent(second.clone());
        // Echo of the first save: must not undo the edge change.
        assert!(!sync.on_snapshot(&mut edited, &first));
        assert_eq!(edited, second);
        // Echo of the second: consistent, nothing to change.
        assert!(!sync.on_snapshot(&mut edited, &second));
        assert_eq!(edited, second);
    }

    #[test]
    fn choices_and_labels() {
        assert_eq!(
            choices_with_current(POLL_CHOICES, 60),
            vec![30, 60, 120, 300]
        );
        assert_eq!(
            choices_with_current(POLL_CHOICES, 45),
            vec![30, 45, 60, 120, 300]
        );
        assert_eq!(seconds_label(30), "30 s");
        assert_eq!(seconds_label(120), "2 min");
        assert_eq!(seconds_label(90), "1 min 30 s");
        assert_eq!(minutes_label(90), "1 h 30");
        assert_eq!(minutes_label(60), "1 h");
        assert_eq!(hours_label(Lang::Fr, 168), "7 j");
        assert_eq!(hours_label(Lang::En, 24), "24 h");
        assert_eq!(hours_label(Lang::En, 36), "36 h");
    }

    #[test]
    fn monitor_list_marks_primary_and_stores_empty_for_it() {
        let mons = vec![
            (r"\\.\DISPLAY1".to_string(), true),
            (r"\\.\DISPLAY2".to_string(), false),
        ];
        let (labels, sel, values) = monitor_choices(Lang::En, &mons, "");
        assert_eq!(labels, ["Screen 1 · Main", "Screen 2"]);
        assert_eq!(sel, 0);
        assert_eq!(values, ["", r"\\.\DISPLAY2"]);
        assert_eq!(monitor_choices(Lang::En, &mons, r"\\.\DISPLAY2").1, 1);
        assert_eq!(monitor_choices(Lang::En, &mons, r"\\.\GONE").1, 0);
    }

    /// The demo's Grok and Cursor accounts reading one unified pool.
    fn unify(snap: &mut Snapshot) {
        use codenotch_core::model::{LimitWindow, Reading, WindowKind};
        for id in [
            codenotch_core::demo::ids::GROK,
            codenotch_core::demo::ids::CURSOR,
        ] {
            let account = snap.config.account(id).unwrap().clone();
            let mut r = Reading::fresh(
                &account,
                snap.now,
                vec![LimitWindow::new("credits", "Weekly limit", WindowKind::Weekly).used(40.0)],
            );
            r.headline_window = Some("credits".into());
            r.pool_key = Some("xs-00112233aabbccdd".into());
            snap.account_mut(id).unwrap().reading = Some(r);
        }
    }

    #[test]
    fn the_hidden_row_says_whose_ring_shows_its_usage() {
        use codenotch_core::demo::ids;
        let mut snap = Snapshot::demo_at(1_800_000_000);
        unify(&mut snap);
        let utc = chrono::FixedOffset::east_opt(0).unwrap();
        for (lang, text) in [
            (Lang::En, "Same usage as Grok, shown once"),
            (Lang::Fr, "Même usage que Grok, affiché une fois"),
        ] {
            let rows = account_rows_tz(lang, &snap.config, &snap.accounts, snap.now, &utc, false);
            assert_eq!(rows.len(), snap.config.accounts.len(), "both rows stay");
            let cursor = rows.iter().find(|r| r.id == ids::CURSOR).unwrap();
            assert_eq!(cursor.note, text);
            assert_eq!(cursor.tone, Tone::Muted);
            let grok = rows.iter().find(|r| r.id == ids::GROK).unwrap();
            assert_ne!(grok.note, text);
        }
        // At the limit: named once, by the shown account.
        for id in [ids::GROK, ids::CURSOR] {
            let r = snap.account_mut(id).unwrap().reading.as_mut().unwrap();
            r.windows[0].used_percent = Some(100.0);
        }
        snap.config
            .accounts
            .retain(|a| a.id == ids::GROK || a.id == ids::CURSOR);
        let h = accounts_heading_tz(
            Lang::En,
            &snap.config,
            &snap.accounts,
            snap.now,
            &utc,
            false,
        );
        assert_eq!(h.title, "Grok has reached its limit");
    }

    #[test]
    fn account_rows_from_demo() {
        let snap = Snapshot::demo_at(1_800_000_000);
        let utc = chrono::FixedOffset::east_opt(0).unwrap();
        let rows = account_rows_tz(
            Lang::En,
            &snap.config,
            &snap.accounts,
            snap.now,
            &utc,
            false,
        );
        assert_eq!(rows.len(), snap.config.accounts.len());
        assert_eq!(rows[0].provider, ProviderKind::Claude);
        assert!(!rows[0].can_move_up && rows.last().is_some_and(|r| !r.can_move_down));
        let grok = rows
            .iter()
            .find(|r| r.provider == ProviderKind::Grok)
            .unwrap();
        assert!(grok.signed_out && grok.meter.is_none());
        assert_eq!(grok.note, "Not signed in. Run grok login to see usage.");
        assert_eq!(grok.tone, Tone::Warn);
        let custom = rows
            .iter()
            .find(|r| r.provider == ProviderKind::Custom)
            .unwrap();
        assert!(custom.removable);
        // Claude: plan beside the name, identity once, a real meter, the forecast under it.
        let claude = &rows[0];
        assert_eq!(claude.plan.as_deref(), Some("Max"));
        assert_eq!(claude.identity.as_deref(), Some("someone@example.com"));
        let meter = claude.meter.as_ref().unwrap();
        assert_eq!(
            (meter.figure.as_str(), meter.label.as_str()),
            ("61% used", "Current session")
        );
        assert!((meter.fraction - 0.61).abs() < 1e-6);
        assert!(claude.note.starts_with("Runs out "), "{}", claude.note);
        assert_eq!(claude.tone, Tone::Warn);
        let fr = account_rows_tz(Lang::Fr, &snap.config, &snap.accounts, snap.now, &utc, true);
        let grok_fr = fr
            .iter()
            .find(|r| r.provider == ProviderKind::Grok)
            .unwrap();
        assert!(grok_fr.note.starts_with("Non connecté"), "{}", grok_fr.note);
        assert_eq!(fr[0].meter.as_ref().unwrap().figure, "61 % utilisés");
    }

    #[test]
    fn account_rows_follow_the_remaining_setting_and_recede_when_off() {
        let mut snap = Snapshot::demo_at(1_800_000_000);
        snap.config.settings.show_remaining = true;
        snap.config.settings.show_forecast = false;
        snap.config.accounts[0].enabled = false;
        let utc = chrono::FixedOffset::east_opt(0).unwrap();
        let rows = account_rows_tz(
            Lang::En,
            &snap.config,
            &snap.accounts,
            snap.now,
            &utc,
            false,
        );
        // Turned off: no meter, one plain sentence.
        assert!(rows[0].meter.is_none());
        assert_eq!(rows[0].note, "Turned off");
        // Remaining mode: the figure and the fill count what is left; no forecast, the reset.
        let work = rows
            .iter()
            .find(|r| r.id == codenotch_core::demo::ids::CLAUDE_WORK)
            .unwrap();
        let m = work.meter.as_ref().unwrap();
        assert_eq!(m.figure, "12% left");
        assert!((m.fraction - 0.12).abs() < 1e-6 && (m.used - 88.0).abs() < 1e-9);
        assert_eq!(work.note, "Resets in 40 min");
        assert_eq!(work.tone, Tone::Normal);
        // A stale reading keeps its meter and says so.
        let codex = rows
            .iter()
            .find(|r| r.provider == ProviderKind::Codex)
            .unwrap();
        assert!(codex.meter.is_some());
        assert_eq!(
            (codex.note.as_str(), codex.tone),
            ("Last reading is old", Tone::Warn)
        );
    }

    #[test]
    fn identity_is_shown_once() {
        assert_eq!(
            identity_beside("Claude", Some("a@example.com")).as_deref(),
            Some("a@example.com")
        );
        assert_eq!(
            identity_beside("Claude A@Example.com", Some("a@example.com")),
            None
        );
        assert_eq!(identity_beside("Claude", Some("  ")), None);
        assert_eq!(identity_beside("Claude", None), None);
        assert_eq!(sentence_case("épuisé vers 09:12"), "Épuisé vers 09:12");
        assert_eq!(sentence_case(""), "");
    }

    /// A snapshot with forecasts placed by hand: `outs` = (account id, minutes from now to the
    /// moment it runs out, minutes to its reset).
    fn heading_snapshot(outs: &[(&str, i64, i64)]) -> Snapshot {
        use codenotch_core::forecast::{Basis, Confidence, Forecast};
        let now = 1_800_000_000; // 08:00 UTC
        let mut snap = Snapshot::demo_at(now);
        snap.config.settings.show_forecast = true;
        for v in snap.accounts.iter_mut() {
            let id = v.account.id.clone();
            let Some(r) = v.reading.as_mut() else {
                continue;
            };
            for w in r.windows.iter_mut() {
                let resets_at = w.resets_at.unwrap_or(now + 3600);
                // Default: fits before the reset.
                w.forecast = w.used_percent.map(|_| Forecast {
                    exhaust_at: None,
                    at_reset_percent: 70.0,
                    resets_at,
                    confidence: Confidence::Medium,
                    basis: Basis::Trajectory,
                    computed_at: now,
                });
            }
            if let Some((_, out, reset)) = outs.iter().find(|(a, _, _)| *a == id) {
                if let Some(w) = r
                    .windows
                    .iter_mut()
                    .find(|w| w.used_percent.is_some_and(|u| u < 100.0) && w.count.is_none())
                {
                    w.forecast = Some(Forecast {
                        exhaust_at: Some(now + out * 60),
                        at_reset_percent: 130.0,
                        resets_at: now + reset * 60,
                        confidence: Confidence::Medium,
                        basis: Basis::Trajectory,
                        computed_at: now,
                    });
                }
            }
        }
        snap
    }

    fn heading_of(snap: &Snapshot, lang: Lang, clock24: bool) -> Heading {
        let utc = chrono::FixedOffset::east_opt(0).unwrap();
        accounts_heading_tz(lang, &snap.config, &snap.accounts, snap.now, &utc, clock24)
    }

    #[test]
    fn heading_names_the_first_account_to_run_out() {
        use codenotch_core::demo::ids;
        // One account: 15:07 today, resets 3 h 30 min later.
        let snap = heading_snapshot(&[(ids::CODEX, 7 * 60 + 7, 10 * 60 + 37)]);
        // The demo's Codex reading is stale (40 min old) but still shows figures.
        let h = heading_of(&snap, Lang::En, false);
        assert_eq!(h.title, "Codex runs out around 3:07 PM");
        assert_eq!(
            h.detail.as_deref(),
            Some("Then 3 h 30 min without quota until it resets.")
        );
        let h = heading_of(&snap, Lang::Fr, true);
        assert_eq!(h.title, "Codex sera épuisé vers 15:07");
        assert_eq!(
            h.detail.as_deref(),
            Some("Puis 3 h 30 min sans quota jusqu'à la réinitialisation.")
        );
    }

    #[test]
    fn heading_with_several_accounts_running_out() {
        use codenotch_core::demo::ids;
        let snap = heading_snapshot(&[
            (ids::CODEX, 300, 600),
            (ids::CLAUDE, 45, 120),
            (ids::CLAUDE_WORK, 90, 200),
        ]);
        let h = heading_of(&snap, Lang::En, false);
        assert_eq!(h.title, "Claude · perso runs out in ~45 min");
        assert_eq!(
            h.detail.as_deref(),
            Some("2 other accounts also run out before their reset.")
        );
        let h = heading_of(&snap, Lang::Fr, true);
        assert_eq!(h.title, "Claude · perso sera épuisé dans ~45 min");
        assert_eq!(
            h.detail.as_deref(),
            Some("2 autres comptes seront aussi épuisés avant leur réinitialisation.")
        );
        let two = heading_snapshot(&[(ids::CODEX, 300, 600), (ids::CLAUDE, 45, 120)]);
        assert_eq!(
            heading_of(&two, Lang::En, false).detail.as_deref(),
            Some("One other account also runs out before its reset.")
        );
        assert_eq!(
            heading_of(&two, Lang::Fr, true).detail.as_deref(),
            Some("Un autre compte sera aussi épuisé avant sa réinitialisation.")
        );
        // A turned-off account never makes the heading.
        let mut off = two.clone();
        if let Some(a) = off.config.accounts.iter_mut().find(|a| a.id == ids::CLAUDE) {
            a.enabled = false;
        }
        assert_eq!(
            heading_of(&off, Lang::En, false).title,
            "Codex runs out around 1:00 PM"
        );
    }

    #[test]
    fn heading_puts_a_reached_limit_before_any_forecast() {
        use codenotch_core::demo::ids;
        let mut snap = heading_snapshot(&[(ids::CLAUDE, 45, 120)]);
        let now = snap.now;
        let cursor = snap
            .accounts
            .iter_mut()
            .find(|v| v.account.id == ids::CURSOR)
            .and_then(|v| v.reading.as_mut())
            .unwrap();
        cursor.windows[0].used_percent = Some(100.0);
        cursor.windows[0].resets_at = Some(now + 7 * 3600 + 20 * 60); // 15:20 UTC
        let h = heading_of(&snap, Lang::En, false);
        assert_eq!(h.title, "Cursor has reached its limit");
        assert_eq!(h.detail.as_deref(), Some("It resets at 3:20 PM."));
        let h = heading_of(&snap, Lang::Fr, true);
        assert_eq!(h.title, "Cursor a atteint sa limite");
        assert_eq!(h.detail.as_deref(), Some("Réinitialisation à 15:20."));
        // Unknown reset: no supporting line. Not a forecast: shown with the forecast off too.
        let mut unknown = snap.clone();
        if let Some(r) = unknown
            .accounts
            .iter_mut()
            .find(|v| v.account.id == ids::CURSOR)
            .and_then(|v| v.reading.as_mut())
        {
            r.windows[0].resets_at = None;
        }
        unknown.config.settings.show_forecast = false;
        assert_eq!(
            heading_of(&unknown, Lang::En, false),
            Heading {
                title: "Cursor has reached its limit".into(),
                detail: None
            }
        );
        // Turned off: back to the forecast.
        if let Some(a) = snap
            .config
            .accounts
            .iter_mut()
            .find(|a| a.id == ids::CURSOR)
        {
            a.enabled = false;
        }
        assert_eq!(
            heading_of(&snap, Lang::En, false).title,
            "Claude · perso runs out in ~45 min"
        );
    }

    #[test]
    fn heading_is_calm_when_nothing_runs_out_and_plain_without_data() {
        let snap = heading_snapshot(&[]);
        let h = heading_of(&snap, Lang::En, false);
        assert_eq!(h.title, "No account runs out before its reset");
        assert_eq!(h.detail, None);
        assert_eq!(
            heading_of(&snap, Lang::Fr, true).title,
            "Aucun compte ne sera épuisé avant sa réinitialisation"
        );
        // No readings at all.
        let mut empty = snap.clone();
        empty.accounts.clear();
        assert_eq!(
            heading_of(&empty, Lang::En, false),
            Heading {
                title: "Accounts".into(),
                detail: None
            }
        );
        assert_eq!(heading_of(&empty, Lang::Fr, true).title, "Comptes");
        // Readings without any forecast, or the forecast turned off: plain too.
        let mut bare = snap.clone();
        for v in bare.accounts.iter_mut() {
            if let Some(r) = v.reading.as_mut() {
                r.windows.iter_mut().for_each(|w| w.forecast = None);
            }
        }
        assert_eq!(heading_of(&bare, Lang::En, false).title, "Accounts");
        let mut quiet = heading_snapshot(&[(codenotch_core::demo::ids::CODEX, 60, 120)]);
        quiet.config.settings.show_forecast = false;
        assert_eq!(heading_of(&quiet, Lang::En, false).title, "Accounts");
    }

    #[test]
    fn status_lines_cover_every_state() {
        let a = Account::new(ProviderKind::Codex, "x");
        let mut v = AccountView::new(a.clone());
        assert_eq!(
            status_line(Lang::En, Some(&v), false, false, 0).0,
            "Turned off"
        );
        assert_eq!(
            status_line(Lang::En, Some(&v), true, false, 0).0,
            "Waiting for the first reading…"
        );
        v.reading = Some(Reading::error(&a, 0, "boom"));
        assert_eq!(
            status_line(Lang::En, Some(&v), true, false, 0),
            ("not reachable".into(), Tone::Error)
        );
        v.reading = Some(Reading::rate_limited(&a, 0, None));
        assert_eq!(
            status_line(Lang::En, Some(&v), true, false, 0).1,
            Tone::Warn
        );
        v.reading = Some(Reading::fresh(
            &a,
            1,
            vec![codenotch_core::LimitWindow::new(
                "primary",
                "Current session",
                codenotch_core::WindowKind::Session,
            )
            .used(42.0)],
        ));
        assert_eq!(
            status_line(Lang::En, Some(&v), true, false, 10).0,
            "Current session · 42% used · 58% left"
        );
        let (stale, tone) = status_line(Lang::En, Some(&v), true, false, 100_000);
        assert!(stale.ends_with("last reading is old") && tone == Tone::Warn);
    }

    #[test]
    fn status_line_appends_the_forecast() {
        use codenotch_core::demo::ids;
        let now = 1_800_000_000; // 08:00 UTC
        let utc = chrono::FixedOffset::east_opt(0).unwrap();
        let mut s = codenotch_core::Snapshot::demo_at(now);
        let settings = s.config.settings.clone();
        let line = |s: &codenotch_core::Snapshot, lang, settings: &Settings| {
            status_line_tz(
                lang,
                s.account(ids::CLAUDE),
                true,
                settings,
                now,
                &utc,
                true,
            )
            .0
        };
        // The session (headline) runs out first: no label.
        let fr = line(&s, Lang::Fr, &settings);
        assert!(
            fr.starts_with("Session en cours · 61 % utilisés · 39 % restants · épuisé vers 09:"),
            "{fr}"
        );
        // Only the weekly window runs out: labelled.
        if let Some(r) = s.account_mut(ids::CLAUDE).and_then(|v| v.reading.as_mut()) {
            let mut f = r.windows[1].forecast.unwrap();
            f.exhaust_at = Some(now + 26 * 3600);
            r.windows[1].forecast = Some(f);
            let mut g = r.windows[0].forecast.unwrap();
            g.exhaust_at = None;
            g.at_reset_percent = 81.6;
            r.windows[0].forecast = Some(g);
        }
        let en = line(&s, Lang::En, &settings);
        assert!(en.ends_with(" · Weekly limit: runs out ~Sat 10:00"), "{en}");
        // Nothing runs out: the headline's percent at reset.
        if let Some(r) = s.account_mut(ids::CLAUDE).and_then(|v| v.reading.as_mut()) {
            r.windows[1].forecast = None;
        }
        assert!(line(&s, Lang::Fr, &settings).ends_with(" · ≈ 82 % au reset"));
        // Setting off: plain line.
        let mut off = settings.clone();
        off.show_forecast = false;
        assert_eq!(
            line(&s, Lang::En, &off),
            "Current session · 61% used · 39% left"
        );
    }

    #[test]
    fn update_button_follows_the_version_on_offer() {
        let available = UpdateState::Available {
            version: "0.3.0".into(),
            notes: String::new(),
            notes_url: None,
            forced: false,
            manual: false,
        };
        // Hidden without a version on offer, or once up to date.
        assert_eq!(update_button(Lang::En, &available, None), None);
        assert_eq!(update_button(Lang::En, &UpdateState::Idle, None), None);
        let up = UpdateState::UpToDate {
            checked_at: 0,
            manual: true,
        };
        assert_eq!(update_button(Lang::En, &up, Some("0.3.0")), None);

        let b = update_button(Lang::En, &available, Some("0.3.0")).unwrap();
        assert_eq!(
            b,
            UpdateButton {
                title: "Update".into(),
                detail: "Version 0.3.0 available".into(),
                progress: None,
                busy: false,
            }
        );
        assert_eq!(update_button_tip(&b), "Update · Version 0.3.0 available");
        let b = update_button(Lang::Fr, &available, Some("0.3.0")).unwrap();
        assert_eq!(
            (b.title.as_str(), b.detail.as_str()),
            ("Mise à jour", "Version 0.3.0 disponible")
        );
        assert_eq!(
            update_button_tip(&b),
            "Mise à jour · Version 0.3.0 disponible"
        );

        // A re-check or a failure forgets the version in the state: the button keeps it.
        for state in [
            UpdateState::Checking { manual: false },
            UpdateState::Failed {
                message: "offline".into(),
                manual: true,
            },
        ] {
            let b = update_button(Lang::Fr, &state, Some("0.3.0")).unwrap();
            assert_eq!(b.detail, "Version 0.3.0 disponible");
            assert!(!b.busy);
        }

        let ready = UpdateState::Ready {
            version: "0.3.0".into(),
            forced: false,
        };
        let b = update_button(Lang::En, &ready, Some("0.3.0")).unwrap();
        assert_eq!(
            (b.title.as_str(), b.detail.as_str()),
            ("Update", "Version 0.3.0 ready to install")
        );
        assert!(!b.busy);
        let b = update_button(Lang::Fr, &ready, Some("0.3.0")).unwrap();
        assert_eq!(b.detail, "Version 0.3.0 prête à installer");

        let dl = UpdateState::Downloading {
            version: "0.3.0".into(),
            progress: 42,
            forced: false,
        };
        let b = update_button(Lang::En, &dl, Some("0.3.0")).unwrap();
        assert_eq!(
            b,
            UpdateButton {
                title: "Downloading…".into(),
                detail: "42%".into(),
                progress: Some(42),
                busy: true,
            }
        );
        let b = update_button(Lang::Fr, &dl, Some("0.3.0")).unwrap();
        assert_eq!(
            (b.title.as_str(), b.detail.as_str()),
            ("Téléchargement…", "42 %")
        );

        let installing = UpdateState::Installing {
            version: "0.3.0".into(),
        };
        let b = update_button(Lang::En, &installing, Some("0.3.0")).unwrap();
        assert_eq!(
            (b.title.as_str(), b.detail.as_str()),
            ("Restarting…", "Version 0.3.0")
        );
        assert!(b.busy && b.progress.is_none());
        let b = update_button(Lang::Fr, &installing, Some("0.3.0")).unwrap();
        assert_eq!(b.title, "Redémarrage…");
    }

    /// Hot reload: after the dry run of an install the button is clickable again and says what
    /// happened; the General row says the same and still offers the install.
    #[test]
    fn a_dev_dry_run_reads_downloaded_not_installed() {
        let done = UpdateState::DevDownloaded {
            version: "0.3.0".into(),
        };
        let b = update_button(Lang::En, &done, Some("0.3.0")).unwrap();
        assert_eq!(
            (b.title.as_str(), b.detail.as_str()),
            ("Update", "Downloaded, not installed (dev mode)")
        );
        assert!(!b.busy && b.progress.is_none());
        let b = update_button(Lang::Fr, &done, Some("0.3.0")).unwrap();
        assert_eq!(b.detail, "Téléchargée, non installée (mode dev)");
        let (text, action) = update_line(Lang::En, &done, None, 0);
        assert_eq!(text, "Downloaded, not installed (dev mode)");
        assert_eq!(action, UpdateAction::Install);
        let (text, _) = update_line(Lang::Fr, &done, Some(0), 0);
        assert!(
            text.starts_with("Téléchargée, non installée (mode dev) · "),
            "{text}"
        );
    }

    #[test]
    fn update_line_never_claims_up_to_date_before_a_check() {
        let (text, action) = update_line(Lang::En, &UpdateState::Idle, None, 0);
        assert!(!text.contains("Up to date"));
        assert_eq!(action, UpdateAction::Check);
        assert_eq!(
            update_line(Lang::En, &UpdateState::Checking { manual: true }, None, 0).1,
            UpdateAction::Busy
        );
        let (text, _) = update_line(
            Lang::En,
            &UpdateState::UpToDate {
                checked_at: 0,
                manual: false,
            },
            Some(0),
            30,
        );
        assert_eq!(text, "Up to date · checked just now");
        let available = UpdateState::Available {
            version: "1.1.0".into(),
            notes: String::new(),
            notes_url: None,
            forced: false,
            manual: false,
        };
        let (text, action) = update_line(Lang::Fr, &available, None, 0);
        assert_eq!(text, "La version 1.1.0 est disponible");
        assert_eq!(action, UpdateAction::Install);
        let (text, _) = update_line(Lang::En, &available, Some(0), 30);
        assert_eq!(text, "Version 1.1.0 is available · checked just now");
        let (text, action) = update_line(
            Lang::Fr,
            &UpdateState::Downloading {
                version: "1.1.0".into(),
                progress: 42,
                forced: false,
            },
            None,
            0,
        );
        assert_eq!(text, "Téléchargement de la version 1.1.0… 42 %");
        assert_eq!(action, UpdateAction::Busy);
        assert_eq!(
            update_line(
                Lang::En,
                &UpdateState::Ready {
                    version: "1.1.0".into(),
                    forced: false
                },
                None,
                0
            ),
            (
                "Version 1.1.0 is ready to install".to_string(),
                UpdateAction::Install
            )
        );
        assert_eq!(
            update_line(
                Lang::En,
                &UpdateState::Installing {
                    version: "1.1.0".into()
                },
                None,
                0
            )
            .1,
            UpdateAction::Busy
        );
        let (text, action) = update_line(
            Lang::En,
            &UpdateState::Failed {
                message: "offline".into(),
                manual: true,
            },
            None,
            0,
        );
        assert!(text.contains("offline"));
        assert_eq!(action, UpdateAction::Check);
    }

    #[test]
    fn teams_endpoint_edits_and_shared_accounts() {
        assert_eq!(validate_teams_endpoint("  "), Ok(String::new()));
        assert_eq!(
            validate_teams_endpoint(" https://teams.example.test/ "),
            Ok("https://teams.example.test".into())
        );
        assert_eq!(
            validate_teams_endpoint("http://127.0.0.1:8080"),
            Ok("http://127.0.0.1:8080".into())
        );
        assert!(validate_teams_endpoint("http://[::1]:9").is_ok());
        for bad in [
            "http://teams.example.test",
            "ftp://x",
            "https://user@x.test",
            "https://x.test/path",
            "https://x.test?q=1",
            "https://",
            "https://a b",
        ] {
            assert_eq!(validate_teams_endpoint(bad), Err(FieldError::Url), "{bad}");
        }
        let mut c = Config::default();
        let claude = Account::new(ProviderKind::Claude, "C");
        let cursor = Account::new(ProviderKind::Cursor, "Cu");
        c.accounts = vec![claude.clone(), cursor];
        assert!(!c.settings.teams_sync_enabled);
        apply(&mut c, &Edit::TeamsSyncEnabled(true)).unwrap();
        apply(&mut c, &Edit::TeamsEndpoint(" https://t.test ".into())).unwrap();
        assert!(c.settings.teams_sync_enabled);
        assert_eq!(c.settings.teams_endpoint, "https://t.test");
        let only = teams_accounts(&c);
        assert_eq!(only.len(), 1, "only Claude and Codex accounts");
        assert!(only[0].1);
        let off = Edit::TeamsShared {
            id: claude.id.clone(),
            on: false,
        };
        apply(&mut c, &off).unwrap();
        apply(&mut c, &off).unwrap();
        assert_eq!(c.settings.teams_excluded_accounts, vec![claude.id.clone()]);
        assert!(!teams_accounts(&c)[0].1);
        apply(
            &mut c,
            &Edit::TeamsShared {
                id: claude.id.clone(),
                on: true,
            },
        )
        .unwrap();
        assert!(c.settings.teams_excluded_accounts.is_empty());
    }

    #[test]
    fn teams_status_lines() {
        let mut st = TeamsStatus::default();
        assert_eq!(teams_status_line(Lang::En, &st).1, Tone::Muted);
        assert!(!teams_paired(&st));
        st.state = TeamsState::NotPaired;
        assert_eq!(
            teams_status_line(Lang::En, &st).0,
            "Not connected to a team"
        );
        st.state = TeamsState::Active;
        st.team_name = Some("Acme".into());
        st.queued = 3;
        assert!(teams_paired(&st));
        assert_eq!(
            teams_status_line(Lang::En, &st).0,
            "Connected to Acme · 3 events waiting"
        );
        assert_eq!(
            teams_status_line(Lang::Fr, &st).0,
            "Connecté à Acme · 3 événements en attente"
        );
        st.state = TeamsState::Revoked;
        st.last_error = Some("Device revoked by the team".into());
        let (line, tone) = teams_status_line(Lang::Fr, &st);
        assert_eq!(tone, Tone::Error);
        assert_eq!(line, "Appareil révoqué par l'équipe");
    }

    #[test]
    fn update_url_and_mode_edits() {
        assert_eq!(validate_update_url("  "), Ok(String::new()));
        assert_eq!(
            validate_update_url(" https://example.com/update.json "),
            Ok("https://example.com/update.json".into())
        );
        for bad in [
            "http://example.com/u.json",
            "https://",
            "https:///x",
            "file:///C:/u.json",
            "example.com/u.json",
            "https://exa mple.com/u.json",
        ] {
            assert_eq!(
                validate_update_url(bad),
                Err(FieldError::HttpsOnly),
                "{bad}"
            );
        }
        let mut c = Config::default();
        apply(&mut c, &Edit::UpdateMode(UpdateMode::Off)).unwrap();
        assert_eq!(c.settings.update_mode(), UpdateMode::Off);
        assert!(!c.settings.update_checks, "legacy switch kept in sync");
        apply(&mut c, &Edit::UpdateMode(UpdateMode::Auto)).unwrap();
        assert!(c.settings.update_checks);
        apply(
            &mut c,
            &Edit::UpdateManifestUrl(" https://e.com/u.json ".into()),
        )
        .unwrap();
        assert_eq!(c.settings.update_manifest_url, "https://e.com/u.json");
    }

    fn summary() -> AnalyticsSummary {
        let tc = |n| TokenCounts {
            input: n,
            output: 0,
            cache_read: 0,
            cache_write: 0,
        };
        AnalyticsSummary {
            plan_per_provider: None,
            days: 30,
            generated_at: 5,
            total_tokens: tc(600),
            total_cost_usd: 10.0,
            per_provider: vec![ProviderUsage {
                provider: ProviderKind::Claude,
                tokens: tc(600),
                cost_usd: 10.0,
                sessions: 3,
                unpriced_tokens: 100,
            }],
            per_day: vec![
                DailyUsage {
                    date: "2026-11-02".into(),
                    provider: ProviderKind::Claude,
                    tokens: tc(100),
                    cost_usd: 1.0,
                    unpriced_tokens: 100,
                },
                DailyUsage {
                    date: "2026-11-01".into(),
                    provider: ProviderKind::Claude,
                    tokens: tc(200),
                    cost_usd: 2.0,
                    ..Default::default()
                },
                DailyUsage {
                    date: "2026-11-02".into(),
                    provider: ProviderKind::Codex,
                    tokens: tc(300),
                    cost_usd: 3.0,
                    ..Default::default()
                },
            ],
            per_model: vec![
                ModelUsage {
                    model: "opus".into(),
                    provider: ProviderKind::Claude,
                    tokens: tc(500),
                    cost_usd: 10.0,
                    ..Default::default()
                },
                ModelUsage {
                    model: "mystery".into(),
                    provider: ProviderKind::Claude,
                    tokens: tc(100),
                    cost_usd: 0.0,
                    unpriced_tokens: 100,
                },
            ],
            unpriced_tokens: 100,
            error: None,
            detail: Default::default(),
        }
    }

    #[test]
    fn unpriced_and_comparison() {
        let s = summary();
        let mut config = config_with(&[ProviderKind::Claude, ProviderKind::Claude]);
        config.settings.usd_to_eur = 0.9;
        let views: Vec<AccountView> = config
            .accounts
            .iter()
            .cloned()
            .map(AccountView::new)
            .collect();
        // No plan known → key is the provider name; two accounts share it.
        let plans = plan_lines(&config, &views);
        assert_eq!(
            plans,
            vec![PlanLine {
                key: "Claude".into(),
                provider: ProviderKind::Claude,
                accounts: 2,
                plan: None,
            }]
        );
        let c = comparisons(&s, &config, &views);
        assert_eq!(c[0].plan_eur, None);
        assert!((c[0].api_eur - 9.0).abs() < 1e-9);
        apply(
            &mut config,
            &Edit::PlanPrice {
                key: "Claude".into(),
                eur: Some(20.0),
            },
        )
        .unwrap();
        let c = comparisons(&s, &config, &views);
        // 2 accounts × 20 € × 30 days / 30.44 (same month length as the analytics report).
        let plan = 40.0 * 30.0 / codenotch_core::DAYS_PER_MONTH;
        assert!((c[0].plan_eur.unwrap() - plan).abs() < 1e-9);
        assert!((c[0].api_eur / c[0].plan_eur.unwrap() - 9.0 / plan).abs() < 1e-9);
        assert_eq!(plan_key(&ProviderKind::Codex, Some(" Plus ")), "Codex Plus");
        assert_eq!(c[0].unpriced_tokens, 100);
    }

    #[test]
    fn plan_prices_resolve_user_first_then_list_price() {
        let mut st = Settings {
            usd_to_eur: 0.5,
            ..Settings::default()
        };
        let claude = ProviderKind::Claude;
        // Nothing typed: the list price, in euros.
        assert_eq!(
            resolve_plan_price(&st, &claude, Some("Max 20x")),
            PlanPrice::List(100.0)
        );
        assert_eq!(
            resolve_plan_price(&st, &claude, Some("Team")),
            PlanPrice::Unknown
        );
        assert_eq!(resolve_plan_price(&st, &claude, None), PlanPrice::Unknown);
        // A typed price wins, even below the list price.
        apply_settings_price(&mut st, "Claude Max 20x", Some(150.0));
        assert_eq!(
            resolve_plan_price(&st, &claude, Some("Max 20x")),
            PlanPrice::User(150.0)
        );
        // 0 = leave the plan out; clearing the field goes back to the list price.
        apply_settings_price(&mut st, "Claude Max 20x", Some(0.0));
        assert_eq!(
            resolve_plan_price(&st, &claude, Some("Max 20x")),
            PlanPrice::Off
        );
        assert_eq!(PlanPrice::Off.eur(), None);
        apply_settings_price(&mut st, "Claude Max 20x", None);
        assert_eq!(
            resolve_plan_price(&st, &claude, Some("Max 20x")),
            PlanPrice::List(100.0)
        );
        assert_eq!(
            list_price_eur(&st, &ProviderKind::Cursor, Some("Ultra")),
            Some(100.0)
        );
    }

    fn apply_settings_price(st: &mut Settings, key: &str, eur: Option<f64>) {
        let mut c = Config {
            settings: st.clone(),
            ..Config::default()
        };
        apply(
            &mut c,
            &Edit::PlanPrice {
                key: key.into(),
                eur,
            },
        )
        .unwrap();
        *st = c.settings;
    }

    #[test]
    fn comparison_uses_list_prices_only_for_providers_with_usage() {
        let mut s = summary();
        // Cursor appears in the summary without usage: its plan is never compared.
        s.per_provider.push(codenotch_core::model::ProviderUsage {
            provider: ProviderKind::Cursor,
            ..Default::default()
        });
        let mut config = config_with(&[ProviderKind::Claude, ProviderKind::Cursor]);
        config.settings.usd_to_eur = 0.9;
        let views: Vec<AccountView> = config
            .accounts
            .iter()
            .cloned()
            .map(|a| {
                let plan = match a.provider {
                    ProviderKind::Claude => "Max 20x",
                    _ => "Ultra",
                };
                let mut r = codenotch_core::model::Reading::fresh(&a, 1, vec![]);
                r.plan = Some(plan.into());
                let mut v = AccountView::new(a);
                v.reading = Some(r);
                v
            })
            .collect();
        let month = 30.0 / codenotch_core::DAYS_PER_MONTH;
        let c = comparisons(&s, &config, &views);
        assert_eq!(c.len(), 2);
        assert!((c[0].plan_eur.unwrap() - 200.0 * 0.9 * month).abs() < 1e-9);
        assert!(c[0].list_price);
        assert_eq!(c[1].provider, ProviderKind::Cursor);
        assert_eq!(c[1].plan_eur, None, "no usage data, no comparison");
        // The user's price replaces the list price.
        apply(
            &mut config,
            &Edit::PlanPrice {
                key: "Claude Max 20x".into(),
                eur: Some(90.0),
            },
        )
        .unwrap();
        let c = comparisons(&s, &config, &views);
        assert!((c[0].plan_eur.unwrap() - 90.0 * month).abs() < 1e-9);
        assert!(!c[0].list_price);
        // 0 turns the comparison off.
        apply(
            &mut config,
            &Edit::PlanPrice {
                key: "Claude Max 20x".into(),
                eur: Some(0.0),
            },
        )
        .unwrap();
        assert_eq!(comparisons(&s, &config, &views)[0].plan_eur, None);
    }

    fn rows_of(spec: &[(&str, ProviderKind)]) -> Vec<(String, ProviderKind)> {
        spec.iter()
            .map(|(id, k)| (id.to_string(), k.clone()))
            .collect()
    }

    fn ids(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn dropping_moves_a_row_within_its_provider_or_the_whole_provider() {
        use ProviderKind::{Claude, Codex, Cursor};
        // c1 c2 | x | u1 u2
        let rows = rows_of(&[
            ("c1", Claude),
            ("c2", Claude),
            ("x", Codex),
            ("u1", Cursor),
            ("u2", Cursor),
        ]);
        // Same place (before or after itself): nothing.
        assert_eq!(drop_order(&rows, 0, 0), None);
        assert_eq!(drop_order(&rows, 0, 1), None);
        // Within Claude: c1 after c2.
        assert_eq!(
            drop_order(&rows, 0, 2),
            Some(ids(&["c2", "c1", "x", "u1", "u2"]))
        );
        assert_eq!(
            drop_order(&rows, 4, 3),
            Some(ids(&["c1", "c2", "x", "u2", "u1"]))
        );
        // Codex to the top / the end.
        assert_eq!(
            drop_order(&rows, 2, 0),
            Some(ids(&["x", "c1", "c2", "u1", "u2"]))
        );
        assert_eq!(
            drop_order(&rows, 2, 5),
            Some(ids(&["c1", "c2", "u1", "u2", "x"]))
        );
        // A Claude row dropped inside Cursor: all of Claude moves to the nearest provider
        // boundary (before / after Cursor are as near: the first one wins).
        assert_eq!(
            drop_order(&rows, 1, 4),
            Some(ids(&["x", "c1", "c2", "u1", "u2"]))
        );
        // Cursor row dropped between c1 and c2: nearest boundary is the top (slot 0 vs 2 tie
        // goes to the lower one) — Cursor moves above Claude.
        assert_eq!(
            drop_order(&rows, 3, 1),
            Some(ids(&["u1", "u2", "c1", "c2", "x"]))
        );
        // Out of range.
        assert_eq!(drop_order(&rows, 9, 0), None);
        assert_eq!(drop_order(&rows, 0, 9), None);
    }

    #[test]
    fn keyboard_moves_step_past_the_neighbour() {
        use ProviderKind::{Claude, Codex, Cursor};
        let rows = rows_of(&[("c1", Claude), ("c2", Claude), ("x", Codex), ("u1", Cursor)]);
        assert_eq!(step_order(&rows, 0, true), None);
        assert_eq!(step_order(&rows, 3, false), None);
        assert_eq!(
            step_order(&rows, 0, false),
            Some(ids(&["c2", "c1", "x", "u1"]))
        );
        assert_eq!(
            step_order(&rows, 1, true),
            Some(ids(&["c2", "c1", "x", "u1"]))
        );
        // Last Claude row down: Claude swaps with Codex.
        assert_eq!(
            step_order(&rows, 1, false),
            Some(ids(&["x", "c1", "c2", "u1"]))
        );
        // Codex up: past the whole of Claude.
        assert_eq!(
            step_order(&rows, 2, true),
            Some(ids(&["x", "c1", "c2", "u1"]))
        );
        assert_eq!(
            step_order(&rows, 2, false),
            Some(ids(&["c1", "c2", "u1", "x"]))
        );
    }

    #[test]
    fn reorder_sets_provider_and_account_order() {
        let mut c = config_with(&[
            ProviderKind::Claude,
            ProviderKind::Codex,
            ProviderKind::Claude,
        ]);
        let order = |c: &Config| -> Vec<String> {
            account_rows(Lang::En, c, &[], 0)
                .into_iter()
                .map(|r| r.id)
                .collect()
        };
        assert_eq!(order(&c), ids(&["id0", "id2", "id1"]));
        let rows: Vec<(String, ProviderKind)> = account_rows(Lang::En, &c, &[], 0)
            .into_iter()
            .map(|r| (r.id, r.provider))
            .collect();
        // Second Claude account first, then Codex above Claude.
        let next = drop_order(&rows, 1, 0).unwrap();
        apply(&mut c, &Edit::ReorderAccounts(next)).unwrap();
        assert_eq!(order(&c), ids(&["id2", "id0", "id1"]));
        let rows: Vec<(String, ProviderKind)> = account_rows(Lang::En, &c, &[], 0)
            .into_iter()
            .map(|r| (r.id, r.provider))
            .collect();
        let next = drop_order(&rows, 2, 0).unwrap();
        apply(&mut c, &Edit::ReorderAccounts(next)).unwrap();
        assert_eq!(order(&c), ids(&["id1", "id2", "id0"]));
        // The notch follows (enabled accounts, same order).
        let notch: Vec<&str> = c.notch_accounts().iter().map(|a| a.id.as_str()).collect();
        assert_eq!(notch, vec!["id1", "id2", "id0"]);
        let full = c.settings.effective_provider_order();
        assert_eq!(&full[..2], &[ProviderKind::Codex, ProviderKind::Claude]);
        assert!(ProviderKind::CANONICAL_ORDER
            .iter()
            .all(|k| full.contains(k)));
    }

    #[test]
    fn costs_with_unpriced_tokens_are_lower_bounds() {
        let usd = |v: f64| format!("${v:.2}");
        assert_eq!(cost_text(10.0, 0, usd), "$10.00");
        assert_eq!(cost_text(10.0, 5, usd), "≥ $10.00");
        assert_eq!(cost_text(0.0, 5, usd), "—");
        assert_eq!(cost_text(0.0, 0, usd), "$0.00");
    }

    #[test]
    fn plan_prices_accept_older_key_forms() {
        let mut s = Settings::default();
        s.plan_prices_eur.insert("claude".into(), Value::from(90));
        assert_eq!(
            plan_price_any(&s, &ProviderKind::Claude, Some("Max")),
            Some(90.0)
        );
        s.plan_prices_eur.insert("Max".into(), Value::from(100));
        assert_eq!(
            plan_price_any(&s, &ProviderKind::Claude, Some("Max")),
            Some(100.0)
        );
        s.plan_prices_eur
            .insert("claude max".into(), Value::from(180));
        assert_eq!(
            plan_price_any(&s, &ProviderKind::Claude, Some("Max")),
            Some(180.0)
        );
        // Saving through the page writes the canonical key and drops the case variant.
        let mut c = Config {
            settings: s,
            ..Default::default()
        };
        apply(
            &mut c,
            &Edit::PlanPrice {
                key: plan_key(&ProviderKind::Claude, Some("Max")),
                eur: Some(200.0),
            },
        )
        .unwrap();
        assert!(c.settings.plan_prices_eur.contains_key("Claude Max"));
        assert!(!c.settings.plan_prices_eur.contains_key("claude max"));
        assert_eq!(plan_price(&c.settings, "Claude Max"), Some(200.0));
    }

    #[test]
    fn notices_are_classified() {
        assert_eq!(notice_kind("Test message sent."), NoticeKind::Success);
        assert_eq!(notice_kind("Message de test envoyé."), NoticeKind::Success);
        assert_eq!(notice_kind("Hooks installés."), NoticeKind::Success);
        assert_eq!(notice_kind("Hooks removed."), NoticeKind::Success);
        assert_eq!(
            notice_kind("Hooks are already being updated; try again in a moment."),
            NoticeKind::Info
        );
        assert_eq!(notice_kind("Sign-in failed: timeout"), NoticeKind::Error);
        assert_eq!(notice_kind("Unknown account."), NoticeKind::Error);
    }

    #[test]
    fn analytics_outcomes() {
        let mut s = summary();
        let shown = s.generated_at;
        assert_eq!(analytics_outcome(None, 0), None);
        assert_eq!(analytics_outcome(Some(&s), shown), None);
        assert_eq!(
            analytics_outcome(Some(&s), shown - 1),
            Some(Ok("Statistics updated"))
        );
        s.error = Some("disk".into());
        assert_eq!(
            analytics_outcome(Some(&s), shown - 1),
            Some(Err("disk".into()))
        );
    }

    /// A summary with figures (detailed facts) for the page-state tests.
    fn summary_with_facts() -> AnalyticsSummary {
        let mut s = summary();
        s.detail = codenotch_core::analytics::SharedDetail::new(
            codenotch_core::analytics::AnalyticsDetail {
                facts: vec![codenotch_core::analytics::UsageFact {
                    machine: String::new(),
                    date: "2026-11-02".into(),
                    provider: ProviderKind::Claude,
                    model: "opus".into(),
                    tokens: TokenCounts {
                        input: 10,
                        ..Default::default()
                    },
                    ..Default::default()
                }],
                ..Default::default()
            },
        );
        s
    }

    #[test]
    fn page_view_keeps_figures_while_refreshing() {
        let s = summary_with_facts();
        assert_eq!(
            analytics_view(Some(&s), None),
            AnalyticsView::Figures { refreshing: false }
        );
        // Refresh pressed on this summary: the same figures, dimmed.
        assert_eq!(
            analytics_view(Some(&s), Some(s.generated_at)),
            AnalyticsView::Figures { refreshing: true }
        );
        // Nothing yet: "Reading…" only while a request is pending.
        assert_eq!(analytics_view(None, Some(0)), AnalyticsView::Reading);
        assert_eq!(analytics_view(None, None), AnalyticsView::Idle);
        // A summary without the detailed tables.
        assert_eq!(analytics_view(Some(&summary()), None), AnalyticsView::Idle);
        assert_eq!(
            analytics_view(Some(&AnalyticsSummary::default()), None),
            AnalyticsView::Empty { days: 0 }
        );
        // A failure with nothing to show: the error (Retry); with figures: the figures.
        let failed = AnalyticsSummary {
            error: Some("boom".into()),
            ..Default::default()
        };
        assert_eq!(
            analytics_view(Some(&failed), None),
            AnalyticsView::Failed("boom".into())
        );
        assert_eq!(
            analytics_view(Some(&failed), Some(0)),
            AnalyticsView::Reading
        );
        let mut stale = summary_with_facts();
        stale.error = Some("boom".into());
        assert_eq!(
            analytics_view(Some(&stale), None),
            AnalyticsView::Figures { refreshing: false }
        );
    }

    #[test]
    fn the_page_asks_once_by_itself() {
        // Opened with nothing computed: ask.
        assert!(should_auto_refresh(None, None, false));
        // Not twice, whatever the engine did (off, silent, failed).
        assert!(!should_auto_refresh(None, None, true));
        // Not while a request is pending.
        assert!(!should_auto_refresh(None, Some(0), false));
        // Not over figures, an empty period or an error (Retry is manual).
        assert!(!should_auto_refresh(
            Some(&summary_with_facts()),
            None,
            false
        ));
        assert!(!should_auto_refresh(
            Some(&AnalyticsSummary::default()),
            None,
            false
        ));
        let failed = AnalyticsSummary {
            error: Some("boom".into()),
            ..Default::default()
        };
        assert!(!should_auto_refresh(Some(&failed), None, false));
        // A summary without the detailed tables is asked for once too.
        assert!(should_auto_refresh(Some(&summary()), None, false));
    }

    /// Views of `config`'s accounts with the given plan names (by account index).
    #[test]
    fn plans_weigh_only_the_machines_on_the_same_plans() {
        let config = Config::default();
        let mut s = summary();
        // A remote machine on other plans: in the totals, not in the plan usage.
        let mut plan = s.per_provider.clone();
        plan[0].cost_usd = 4.0;
        s.plan_per_provider = Some(plan);
        let c = comparisons(&s, &config, &[]);
        assert!((c[0].api_usd - 4.0).abs() < 1e-9);
        assert!((s.per_provider[0].cost_usd - 10.0).abs() < 1e-9);
        s.plan_per_provider = None;
        let c = comparisons(&s, &config, &[]);
        assert!((c[0].api_usd - 10.0).abs() < 1e-9);
    }

    fn views_with_plans(config: &Config, plans: &[Option<&str>]) -> Vec<AccountView> {
        config
            .accounts
            .iter()
            .cloned()
            .enumerate()
            .map(|(i, a)| {
                let mut v = AccountView::new(a.clone());
                if let Some(Some(plan)) = plans.get(i) {
                    let mut r = codenotch_core::model::Reading::fresh(&a, 1, vec![]);
                    r.plan = Some((*plan).into());
                    v.reading = Some(r);
                }
                v
            })
            .collect()
    }

    #[test]
    fn plans_section_groups_per_provider_and_leaves_out_providers_without_a_log() {
        use ProviderKind::{Claude, Codex, Copilot, Cursor, Grok};
        let mut config = config_with(&[Claude, Claude, Cursor, Codex, Grok, Copilot]);
        config.settings.usd_to_eur = 0.9;
        // Two Claude plans, Codex with an unknown plan; Cursor with a saved price.
        let views = views_with_plans(
            &config,
            &[
                Some("Max 20x"),
                Some("Pro"),
                Some("Ultra"),
                None,
                None,
                None,
            ],
        );
        apply(
            &mut config,
            &Edit::PlanPrice {
                key: "Cursor Ultra".into(),
                eur: Some(200.0),
            },
        )
        .unwrap();
        let s = summary();
        let m = plans_model(Some(&s), &config, &views);
        assert_eq!(m.uncompared, vec![Cursor, Grok, Copilot]);
        assert_eq!(
            config.settings.plan_prices_eur.get("Cursor Ultra"),
            Some(&Value::from(200.0)),
            "the saved price stays"
        );
        assert_eq!(m.groups.len(), 2);
        let claude = &m.groups[0];
        assert_eq!(claude.provider, Claude);
        assert_eq!(
            claude
                .lines
                .iter()
                .map(|l| l.key.as_str())
                .collect::<Vec<_>>(),
            ["Claude Max 20x", "Claude Pro"]
        );
        // One outcome for the provider: its whole use against both plans (list prices).
        let o = claude.outcome.expect("outcome");
        let days = 30.0 / codenotch_core::DAYS_PER_MONTH;
        let month = (200.0 + 20.0) * 0.9;
        assert!((o.used_eur - 9.0).abs() < 1e-9);
        assert!((o.paid_eur.unwrap() - month * days).abs() < 1e-9);
        assert!(o.list_price && o.lower_bound);
        assert!(o.ratio().unwrap() < 1.0 && !o.pays_off());
        assert!((o.fill() as f64 - 9.0 / (month * days)).abs() < 1e-6);
        // Codex: no usage in the period, no plan price known.
        let codex = &m.groups[1];
        assert_eq!(codex.lines[0].key, "Codex");
        let o = codex.outcome.expect("outcome");
        assert_eq!(
            (o.used_eur, o.paid_eur, o.ratio(), o.fill()),
            (0.0, None, None, 0.0)
        );
        // No figures yet: the rows and fields, no outcome.
        let m = plans_model(None, &config, &views);
        assert!(m.groups.iter().all(|g| g.outcome.is_none()));
        assert_eq!(m.groups.len(), 2);
    }

    #[test]
    fn plan_outcome_pays_off_from_ratio_one() {
        let mut config = config_with(&[ProviderKind::Claude]);
        let views = views_with_plans(&config, &[Some("Pro")]);
        let s = summary();
        // 10 $ × 0.5 = 5 € used; a 5 € / month plan over 30 days is a little under 5 €.
        config.settings.usd_to_eur = 0.5;
        apply(
            &mut config,
            &Edit::PlanPrice {
                key: "Claude Pro".into(),
                eur: Some(5.0),
            },
        )
        .unwrap();
        let o = plans_model(Some(&s), &config, &views).groups[0]
            .outcome
            .expect("outcome");
        assert!(!o.list_price);
        assert!(o.ratio().unwrap() >= 1.0 && o.pays_off());
        assert_eq!(o.fill(), 1.0, "the fill stops at the plan price");
        // 0 leaves the plan out: no price, no meter.
        apply(
            &mut config,
            &Edit::PlanPrice {
                key: "Claude Pro".into(),
                eur: Some(0.0),
            },
        )
        .unwrap();
        let o = plans_model(Some(&s), &config, &views).groups[0]
            .outcome
            .expect("outcome");
        assert_eq!((o.paid_eur, o.pays_off()), (None, false));
        // Zero usage against a price: ×0, an empty meter.
        let mut idle = s.clone();
        idle.per_provider.clear();
        apply(
            &mut config,
            &Edit::PlanPrice {
                key: "Claude Pro".into(),
                eur: Some(20.0),
            },
        )
        .unwrap();
        let o = plans_model(Some(&idle), &config, &views).groups[0]
            .outcome
            .expect("outcome");
        assert_eq!(
            (o.ratio(), o.fill(), o.lower_bound),
            (Some(0.0), 0.0, false)
        );
    }

    #[test]
    fn analytics_states() {
        let s = summary();
        assert_eq!(analytics_state(None, None), AnalyticsState::NotComputed);
        assert_eq!(analytics_state(None, Some(0)), AnalyticsState::Loading);
        assert_eq!(analytics_state(Some(&s), Some(5)), AnalyticsState::Loading);
        assert_eq!(analytics_state(Some(&s), Some(1)), AnalyticsState::Ready);
        assert_eq!(
            analytics_state(Some(&AnalyticsSummary::default()), None),
            AnalyticsState::Empty
        );
    }

    #[test]
    fn onboarding_lists_discovered_accounts_only() {
        let snap = Snapshot::demo_at(1_800_000_000);
        let found = discovered_accounts(&snap.accounts);
        assert!(found.len() < snap.accounts.len());
        assert!(found
            .iter()
            .all(|v| v.account.provider != ProviderKind::Qoder));
        let mut c = snap.config.clone();
        c.settings.onboarding_done = None;
        apply(&mut c, &Edit::MarkOnboarded).unwrap();
        assert!(!c.needs_welcome());
    }

    // --- remote machines -----------------------------------------------------------------

    fn remote(id: &str, name: &str, host: &str) -> RemoteMachine {
        let mut m = RemoteMachine::new(name, host);
        m.id = id.into();
        m
    }

    #[test]
    fn remote_machine_edits() {
        let mut c = Config::default();
        let add = |host: &str| Edit::AddRemoteMachine(Box::new(RemoteMachine::new(host, host)));
        apply(
            &mut c,
            &Edit::AddRemoteMachine(Box::new(remote("m-1", " box ", " me@box "))),
        )
        .unwrap();
        let m = &c.settings.remote_machines[0];
        assert_eq!((m.name.as_str(), m.ssh_host.as_str()), ("box", "me@box"));
        assert!(m.enabled && m.same_plans);
        // Same host (any case): refused; an invalid host: refused; nothing changes.
        let before = c.clone();
        assert_eq!(
            apply(&mut c, &add("ME@BOX")),
            Err(Refusal::DuplicateMachine)
        );
        assert_eq!(
            apply(&mut c, &add("-oProxyCommand=x")),
            Err(Refusal::InvalidHost)
        );
        assert_eq!(apply(&mut c, &add("")), Err(Refusal::InvalidHost));
        assert_eq!(c, before);
        apply(&mut c, &add("dev")).unwrap();
        assert_eq!(c.settings.remote_machines.len(), 2);

        let on = |id: &str, on: bool| Edit::RemoteMachineEnabled { id: id.into(), on };
        apply(&mut c, &on("m-1", false)).unwrap();
        assert!(!c.settings.remote_machines[0].enabled);
        apply(
            &mut c,
            &Edit::RemoteMachineSamePlans {
                id: "m-1".into(),
                on: false,
            },
        )
        .unwrap();
        assert!(!c.settings.remote_machines[0].same_plans);
        let rename = |name: &str| Edit::RenameRemoteMachine {
            id: "m-1".into(),
            name: name.into(),
        };
        apply(&mut c, &rename("  build box ")).unwrap();
        assert_eq!(c.settings.remote_machines[0].name, "build box");
        assert_eq!(apply(&mut c, &rename("  ")), Err(Refusal::EmptyName));
        assert_eq!(
            apply(&mut c, &on("m-gone", true)),
            Err(Refusal::UnknownMachine)
        );
        apply(&mut c, &Edit::RemoveRemoteMachine("m-1".into())).unwrap();
        assert_eq!(c.settings.remote_machines.len(), 1);
        assert_eq!(c.settings.remote_machines[0].ssh_host, "dev");
    }

    #[test]
    fn add_row_checks_the_host_as_it_is_typed() {
        let listed = vec![remote("m-1", "box", "me@box")];
        assert_eq!(check_host_input("", &listed), HostInput::Empty);
        assert_eq!(check_host_input("   ", &listed), HostInput::Empty);
        assert_eq!(
            check_host_input("  dev ", &listed),
            HostInput::Ok("dev".into())
        );
        assert_eq!(check_host_input("ME@box", &listed), HostInput::Duplicate);
        assert_eq!(
            check_host_input("ME@box", &listed).message(),
            Some("This machine is already in the list")
        );
        for (bad, msg) in [
            (
                "dev box",
                "Only letters, digits and . _ @ : - (no spaces or quotes)",
            ),
            (
                "host;calc",
                "Only letters, digits and . _ @ : - (no spaces or quotes)",
            ),
            ("-p", "Use an alias from ~/.ssh/config or user@host"),
            ("user@", "Use an alias from ~/.ssh/config or user@host"),
        ] {
            let c = check_host_input(bad, &listed);
            assert_eq!(c.message(), Some(msg), "{bad}");
            assert_eq!(c.host(), None);
        }
        assert_eq!(
            check_host_input(&"a".repeat(256), &[]).message(),
            Some("Too long: 255 characters at most")
        );
        assert_eq!(
            check_host_input("ci@10.0.0.7", &listed).host(),
            Some("ci@10.0.0.7")
        );
    }

    #[test]
    fn machine_status_lines() {
        use codenotch_core::RemoteErrorKind;
        let now = 1_800_000_000;
        let m = remote("m-1", "box", "me@box");
        let st = |state: RemoteState, last_ok_at: Option<i64>, sessions: u32| RemoteStatus {
            id: "m-1".into(),
            state,
            last_ok_at,
            sessions,
            ..Default::default()
        };
        let texts = |lang: Lang, s: &RemoteStatus| -> Vec<(String, Tone)> {
            remote_status_lines(lang, &m, Some(s), now)
                .into_iter()
                .map(|l| (l.text, l.tone))
                .collect()
        };
        assert_eq!(
            texts(Lang::En, &st(RemoteState::Ok, Some(now - 180), 2_417)),
            [("Read 3m ago · 2,417 sessions".to_string(), Tone::Muted)]
        );
        assert_eq!(
            texts(Lang::Fr, &st(RemoteState::Ok, Some(now - 180), 2_417))[0].0,
            "Lue il y a 3 min · 2\u{a0}417 sessions"
        );
        assert_eq!(
            texts(Lang::En, &st(RemoteState::Ok, Some(now - 30), 1))[0].0,
            "Read just now · 1 session"
        );
        // A first read (never read before, or the server has more): its own wording.
        assert_eq!(
            texts(Lang::En, &st(RemoteState::Reading { more: false }, None, 0))[0].0,
            "First read in progress…"
        );
        assert_eq!(
            texts(
                Lang::En,
                &st(RemoteState::Reading { more: true }, Some(now - 60), 312)
            )[0]
            .0,
            "First read in progress… · 312 sessions so far"
        );
        assert_eq!(
            texts(
                Lang::Fr,
                &st(RemoteState::Reading { more: false }, Some(now - 600), 9)
            )[0]
            .0,
            "Lecture…"
        );
        assert_eq!(
            texts(Lang::En, &st(RemoteState::Never, None, 0))[0].0,
            "Waiting for the first read…"
        );
        // A failure: the message with the host filled in, warning tone, the figures kept.
        let mut failed = st(RemoteState::Failed, Some(now - 2 * 3600), 40);
        failed.error = Some(RemoteErrorKind::HostKeyUnknown);
        let lines = texts(Lang::En, &failed);
        assert_eq!(lines.len(), 2);
        assert_eq!(lines[0].1, Tone::Warn);
        assert!(lines[0].0.contains("Run ssh me@box once"), "{}", lines[0].0);
        assert!(!lines[0].0.contains("{host}"));
        assert_eq!(
            lines[1],
            ("Figures from 2h ago kept.".to_string(), Tone::Muted)
        );
        assert_eq!(
            texts(Lang::Fr, &failed)[1].0,
            "Chiffres d'il y a 2 h conservés."
        );
        failed.last_ok_at = None;
        assert_eq!(texts(Lang::En, &failed).len(), 1);
        // Compressed sessions the machine could not read.
        let mut zst = st(RemoteState::Ok, Some(now - 60), 5);
        zst.skipped_zst = 3;
        let lines = texts(Lang::En, &zst);
        assert_eq!(lines[1].1, Tone::Warn);
        assert!(lines[1]
            .0
            .starts_with("3 compressed Codex sessions could not be read"));
        zst.skipped_zst = 1;
        assert!(texts(Lang::Fr, &zst)[1]
            .0
            .starts_with("1 session Codex compressée n'a pas pu être lue"));
        // Off: one muted line whatever the engine said.
        let mut off = m.clone();
        off.enabled = false;
        let lines = remote_status_lines(Lang::En, &off, Some(&failed), now);
        assert_eq!(lines.len(), 1);
        assert_eq!(lines[0].tone, Tone::Muted);
        assert!(lines[0].text.starts_with("Off:"));
        // Read now: only for a machine that is on and not being read.
        assert!(remote_can_read_now(&m, None));
        assert!(remote_can_read_now(&m, Some(&failed)));
        assert!(!remote_can_read_now(&off, None));
        assert!(!remote_can_read_now(
            &m,
            Some(&st(RemoteState::Reading { more: false }, None, 0))
        ));
    }

    #[test]
    fn connection_test_line_follows_the_field() {
        use codenotch_core::{RemoteErrorKind, RemoteTestReport};
        let done = RemoteTest {
            ssh_host: "dev".into(),
            state: RemoteTestState::Done {
                report: RemoteTestReport {
                    python: "3.12.8".into(),
                    claude_files: 1_203,
                    codex_files: 87,
                    zst_files: 0,
                    zst_supported: false,
                },
            },
        };
        assert_eq!(remote_test_line(Lang::En, None, "dev"), None);
        assert_eq!(remote_test_line(Lang::En, Some(&done), "other"), None);
        assert_eq!(remote_test_line(Lang::En, Some(&done), ""), None);
        let line = remote_test_line(Lang::En, Some(&done), "dev").unwrap();
        assert_eq!(
            line.text,
            "Connected · Python 3.12.8 · 1,203 Claude and 87 Codex sessions"
        );
        assert_eq!(line.tone, Tone::Normal);
        assert_eq!(
            remote_test_line(Lang::Fr, Some(&done), "dev").unwrap().text,
            "Connecté · Python 3.12.8 · 1\u{a0}203 sessions Claude et 87 sessions Codex"
        );
        let mut zst = done.clone();
        if let RemoteTestState::Done { report } = &mut zst.state {
            report.zst_files = 12;
        }
        assert!(remote_test_line(Lang::En, Some(&zst), "dev")
            .unwrap()
            .text
            .ends_with(" · 12 compressed ones cannot be read there"));
        let testing = RemoteTest {
            ssh_host: "dev".into(),
            state: RemoteTestState::Testing,
        };
        assert_eq!(
            remote_test_line(Lang::En, Some(&testing), "dev")
                .unwrap()
                .text,
            "Testing…"
        );
        assert!(remote_testing(Some(&testing), "dev"));
        assert!(!remote_testing(Some(&testing), "box"));
        assert!(!remote_testing(Some(&done), "dev"));
        let failed = RemoteTest {
            ssh_host: "me@box".into(),
            state: RemoteTestState::Failed {
                error: RemoteErrorKind::HostKeyUnknown,
            },
        };
        let line = remote_test_line(Lang::Fr, Some(&failed), "me@box").unwrap();
        assert_eq!(line.tone, Tone::Warn);
        assert!(line.text.contains("ssh me@box"));
    }

    #[test]
    fn counts_are_grouped() {
        assert_eq!(count_text(Lang::En, 0), "0");
        assert_eq!(count_text(Lang::En, 999), "999");
        assert_eq!(count_text(Lang::En, 1_000), "1,000");
        assert_eq!(count_text(Lang::En, 1_234_567), "1,234,567");
        assert_eq!(count_text(Lang::Fr, 12_345), "12\u{a0}345");
    }
}
