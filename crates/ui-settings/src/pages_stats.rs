//! The statistics page, top to bottom: the heading sentence (the API-equivalent cost of the
//! period against the plan price, [`SettingsView::analytics_heading`]); the filters row (the
//! period on the left, provider and model on the right); the overview, one untitled surface of
//! six figures in a 3 × 2 grid (2 × 3 on a narrow page) divided by hairlines, and under it the
//! models without a public price when there are some; then "Evolution", "Activity", "By model"
//! and "Activity hours"; then the "Plans" section (`SettingsView::plans_section`, in
//! `pages.rs`): per Claude Code / Codex plan, used vs paid over the period on one meter next to
//! its monthly price field, and the dollar rate; last the "Machines" section
//! (`pages_remote.rs`). With a remote machine configured, a third select filters every figure
//! on one machine (plans stay per account: no paid comparison then).
//!
//! Opening the page with nothing computed asks the engine once by itself; a refresh keeps the
//! previous figures on screen (dimmed) until the new summary arrives. Refresh lives in the
//! header strip ([`SettingsView::stats_refresh_button`]). Every figure comes from `crate::stats`
//! over `AnalyticsSummary::detail`, filtered client-side by the page's local
//! [`StatsUi`](crate::stats::StatsUi); the page state from `logic::analytics_view`.

use crate::i18n::{t, tf};
use crate::logic::{self, AnalyticsState, AnalyticsView, Edit};
use crate::stats::{self, HeatCell, Kpis, Metric, SeriesKey, StatsUi};
use crate::view::SettingsView;
use crate::widgets::{
    caption, glyph, note, section_card, surface, Btn, BtnKind, ComboBox, Segmented, CAPTION, DESC,
    SECTION_GAP,
};
use codenotch_core::analytics::AnalyticsDetail;
use codenotch_core::format;
use codenotch_core::{AnalyticsSummary, Command, Lang, Snapshot};
use codenotch_ui_kit::metrics::SETTINGS_STATS_MAX_W;
use codenotch_ui_kit::{AreaChart, ChartSeries, HoverGrid, HoverTip, Theme, TipContent, TipRow};
use gpui::prelude::FluentBuilder;
use gpui::{
    div, px, relative, AnyElement, App, Context, Div, Font, FontFeatures, FontWeight, Hsla,
    IntoElement, ParentElement, SharedString, Styled, Window,
};
use std::sync::Arc;

/// Gap between two sections side by side.
const GAP: f32 = 24.0;
/// Padding inside a surface.
const CARD_PAD: f32 = 20.0;
/// Width a surface's outline takes (1 px each side).
const SURFACE_INSET: f32 = 2.0;
/// Width of the weekday labels left of the heat grids.
const ROW_LABEL_W: f32 = 34.0;
/// Row height of the hours grid (one caption line).
const ROW_H: f32 = 18.0;
/// Weekday / month labels of the heat grids (the smallest text of the app).
const HEAT_LABEL: f32 = CAPTION;
/// Models listed in "By model" (the rest is summed up in a caption).
const MODEL_ROWS: usize = 8;
fn s(text: impl Into<String>) -> SharedString {
    SharedString::from(text.into())
}

/// Mark `logic::cost_text` puts before a lower-bound figure ("≥ 12 $").
pub(crate) const LOWER_BOUND: &str = "≥";
/// Mark before an estimated figure (a plan price from public list prices: "≈ 18 €").
pub(crate) const ESTIMATE: &str = "≈";
/// Size of a figure's "≥" / "≈", relative to its number, and its smallest size.
const BOUND_SCALE: f32 = 0.62;
const MARK_MIN_PX: f32 = 12.0;
/// Half of (ascent - descent) per px of font size: gpui centres the glyphs in the line height,
/// so a smaller run in a line box as tall sits this much higher per px of size difference;
/// moving it down by as much puts both on one baseline.
const BASELINE_K: f32 = 0.41;

/// Overview cells: padding, label size and line, value size and line, caption line.
const CELL_PAD_X: f32 = 20.0;
const CELL_PAD_Y: f32 = 16.0;
const CELL_LABEL_PX: f32 = 13.0;
const CELL_LABEL_LH: f32 = 18.0;
const CELL_VALUE_PX: f32 = 22.0;
const CELL_VALUE_LH: f32 = 30.0;
const CELL_CAPTION_LH: f32 = 16.0;
/// Opacity of the previous figures while a refresh runs.
const REFRESHING_OPACITY: f32 = 0.6;

/// The settings text font with tabular numerals (figures keep their width as they change).
fn figure_font(t_: &Theme) -> Font {
    Font {
        features: FontFeatures(Arc::new(vec![("tnum".into(), 1)])),
        ..gpui::font(t_.fonts.text)
    }
}

/// A figure: `size` px `weight`, tabular numerals, truncated. A leading "≥" (lower bound) or
/// "≈" (estimate) is set apart from the number: 62 % of its size (12 px at least), regular
/// weight, 60 % of its opacity, on its baseline, a small gap after it.
fn figure(
    t_: &Theme,
    text: String,
    size: f32,
    line_h: f32,
    weight: FontWeight,
    color: Hsla,
) -> Div {
    let row = div()
        .flex()
        .items_start()
        .min_w(px(0.))
        .overflow_hidden()
        .font(figure_font(t_))
        .text_size(px(size))
        .line_height(px(line_h));
    let number = |text: String| {
        div()
            .min_w(px(0.))
            .truncate()
            .font_weight(weight)
            .text_color(color)
            .child(text)
    };
    let marked = [LOWER_BOUND, ESTIMATE]
        .into_iter()
        .find_map(|m| text.strip_prefix(m).map(|rest| (m, rest)));
    match marked {
        Some((m, rest)) => {
            let mark = (size * BOUND_SCALE).round().max(MARK_MIN_PX);
            row.gap(px((size * 0.14).round()))
                .child(
                    div()
                        .flex_none()
                        .relative()
                        .top(px((BASELINE_K * (size - mark)).round()))
                        .text_size(px(mark))
                        .font_weight(FontWeight::NORMAL)
                        .text_color(color.opacity(0.6))
                        .child(m),
                )
                .child(number(rest.trim_start().to_string()))
        }
        None => row.child(number(text)),
    }
}

/// One overview cell: label (13 px muted), value (22 px semibold, tabular), one caption line
/// (12 px muted, truncated; kept as an empty line so every cell is as tall), the hover card
/// over it when it has one. Every cell has a left hairline, transparent in the first column,
/// so all cells are as wide.
fn overview_cell(t_: &Theme, c: stats::Cell, first_col: bool) -> AnyElement {
    let muted = t_.muted_foreground;
    let body = div()
        .flex()
        .flex_col()
        .gap(px(2.))
        .min_w(px(0.))
        .child(
            div()
                .text_size(px(CELL_LABEL_PX))
                .line_height(px(CELL_LABEL_LH))
                .text_color(muted)
                .truncate()
                .child(c.label),
        )
        .child(figure(
            t_,
            c.value,
            CELL_VALUE_PX,
            CELL_VALUE_LH,
            FontWeight::SEMIBOLD,
            t_.foreground,
        ))
        .child(
            div()
                .h(px(CELL_CAPTION_LH))
                .text_size(px(CAPTION))
                .line_height(px(CELL_CAPTION_LH))
                .text_color(muted)
                .truncate()
                .child(c.caption.unwrap_or_default()),
        );
    let body = match c.tip {
        Some(tip) => HoverTip::new(
            tip.id,
            *t_,
            body,
            TipContent::new(
                tip.title,
                tip.rows
                    .into_iter()
                    .map(|(name, value)| TipRow::new(name, value))
                    .collect(),
            ),
        )
        .into_any_element(),
        None => body.into_any_element(),
    };
    div()
        .flex_1()
        .flex_basis(px(0.))
        .min_w(px(0.))
        .px(px(CELL_PAD_X))
        .py(px(CELL_PAD_Y))
        .border_l_1()
        .border_color(if first_col {
            gpui::transparent_black()
        } else {
            t_.border
        })
        .child(body)
        .into_any_element()
}

/// The overview: one surface, the cells in `cols` columns filled row by row, a hairline between
/// columns and one between rows (never doubled).
fn overview(t_: &Theme, cells: Vec<stats::Cell>, cols: usize) -> Div {
    let cols = cols.max(1);
    let mut grid = div().flex().flex_col();
    for (r, chunk) in cells.chunks(cols).enumerate() {
        let row = div()
            .flex()
            .when(r > 0, |d| d.border_t_1().border_color(t_.border))
            .children(
                chunk
                    .iter()
                    .cloned()
                    .enumerate()
                    .map(|(i, c)| overview_cell(t_, c, i == 0)),
            );
        grid = grid.child(row);
    }
    surface(t_).child(grid)
}

/// Colour of a chart series / model: the provider's hue, a shade of it per model (by its rank
/// in the period), neutral grey for "Others".
fn series_color(
    t_: &Theme,
    key: &SeriesKey,
    ranks: &[((codenotch_core::ProviderKind, String), usize)],
) -> gpui::Hsla {
    match key {
        SeriesKey::Provider(p) => t_.provider_color(p),
        SeriesKey::Model(p, m) => t_.model_color(p, stats::rank_of(ranks, p, m)),
        SeriesKey::Others => t_.chart_others,
        SeriesKey::Total => t_.chart_neutral,
    }
}

/// Legend swatch + name.
fn legend_item(t_: &Theme, color: gpui::Hsla, name: String) -> Div {
    div()
        .flex()
        .items_center()
        .gap(px(6.))
        .child(div().size(px(10.)).rounded(px(2.)).bg(color))
        .child(
            div()
                .text_size(px(CAPTION))
                .text_color(t_.muted_foreground)
                .child(name),
        )
}

impl SettingsView {
    pub(crate) fn page_analytics(
        &mut self,
        snap: &Snapshot,
        t_: &Theme,
        lang: Lang,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let summary = snap.analytics.as_ref();
        if logic::should_auto_refresh(summary, self.analytics_requested, self.analytics_auto) {
            // Opened with nothing computed: ask once, without a toast. A channel send to the
            // engine thread (nothing re-enters this render); `analytics_auto` keeps an engine
            // that is off, silent or failing from being asked again by this window.
            self.analytics_auto = true;
            self.analytics_requested = Some(summary.map_or(0, |s| s.generated_at));
            self.model.read(cx).send(Command::RefreshAnalytics);
        }
        if logic::analytics_state(summary, self.analytics_requested) != AnalyticsState::Loading {
            self.analytics_requested = None;
        }
        let view = logic::analytics_view(summary, self.analytics_requested);
        // The machine first (it narrows the providers and models offered).
        let machines = stats::machine_choices(lang, &self.edited.settings.remote_machines);
        self.stats.reconcile_machine(&machines);
        let models = summary
            .map(|s| stats::models_on(&s.detail, self.stats.machine.as_deref()))
            .unwrap_or_default();
        self.stats.reconcile(&models);

        let mut page = div()
            .flex()
            .flex_col()
            .child(self.stats_filters(&models, &machines, t_, lang, window, cx));
        let error_note = |msg: &str| {
            note(
                t_.destructive,
                tf(
                    lang,
                    "Analytics could not be computed: {msg}",
                    &[("msg", msg)],
                ),
            )
            .pt(px(10.))
        };
        match (&view, summary) {
            (AnalyticsView::Figures { refreshing }, Some(sum)) => {
                if let Some(err) = sum.error.as_deref().filter(|_| !refreshing) {
                    page = page.child(error_note(err));
                }
                page = page.child(self.analytics_body(sum, *refreshing, t_, lang, window, cx));
            }
            (AnalyticsView::Reading, _) => {
                page = page.child(caption(
                    t_,
                    t(lang, "Reading the local transcripts…").to_string(),
                ));
            }
            (AnalyticsView::Failed(err), _) => {
                page = page.child(error_note(err)).child(
                    div().pt(px(8.)).flex().child(
                        Btn::new("analytics-retry", t(lang, "Retry").to_string(), *t_)
                            .kind(BtnKind::Ghost)
                            .small()
                            .on_click(self.on_analytics_refresh(cx)),
                    ),
                );
            }
            (AnalyticsView::Empty { days }, _) => {
                page = page.child(caption(
                    t_,
                    tf(
                        lang,
                        "No usage in the last {n} days: try a longer period.",
                        &[("n", &days.to_string())],
                    ),
                ));
            }
            _ => {
                page = page.child(caption(
                    t_,
                    t(lang, "Press Refresh to load the detailed statistics.").to_string(),
                ));
            }
        }

        // The plans follow the period's figures (none while there are none to trust). The
        // section brings its own SECTION_GAP above it, like every section.
        let plans_summary = match view {
            AnalyticsView::Figures { .. } | AnalyticsView::Empty { .. } => summary,
            _ => None,
        };
        let machine_caption =
            stats::plans_machine_caption(lang, &self.stats, &self.edited.settings.remote_machines);
        page.child(
            self.plans_section(plans_summary, snap, t_, lang, window, cx)
                .children(machine_caption.map(|c| caption(t_, c))),
        )
        .child(self.machines_section(snap, t_, lang, window, cx))
    }

    /// The page heading: the API-equivalent cost of the period against what the plans cost
    /// ("€412 worth of API use for €180 paid", the ×N under it), or the cost alone without a
    /// plan price; plain "Analytics" until there are figures (the previous ones count while a
    /// refresh runs).
    pub(crate) fn analytics_heading(
        &self,
        snap: &Snapshot,
        _window: &Window,
        lang: Lang,
    ) -> (String, Option<String>) {
        let plain = (t(lang, "Analytics").to_string(), None);
        let Some(sum) = snap.analytics.as_ref() else {
            return plain;
        };
        if !matches!(
            logic::analytics_view(Some(sum), self.analytics_requested),
            AnalyticsView::Figures { .. }
        ) {
            return plain;
        }
        let ui = self.stats.clone();
        let k = stats::kpis(&sum.detail, &ui.filter());
        if k.totals.tokens.total() == 0 {
            return plain;
        }
        let eur = |v: f64| stats::money_figure(lang, v, "EUR");
        let comparisons = logic::comparisons(sum, &self.edited, &snap.accounts);
        match stats::plan_ratio(&comparisons, &ui) {
            Some(r) => {
                let used = r.ratio * r.plan_eur;
                let used = if r.lower_bound {
                    format!("{LOWER_BOUND}\u{a0}{}", eur(used))
                } else {
                    eur(used)
                };
                let paid = if r.list_price {
                    format!("{ESTIMATE}\u{a0}{}", eur(r.plan_eur))
                } else {
                    eur(r.plan_eur)
                };
                let title = tf(
                    lang,
                    "{used} worth of API use for {paid} paid",
                    &[("used", &used), ("paid", &paid)],
                );
                let key = if r.ratio >= 1.0 {
                    "{ratio} the plan price over the last {n} days: the plan pays off."
                } else {
                    "{ratio} the plan price over the last {n} days: below the plan price."
                };
                let detail = tf(
                    lang,
                    key,
                    &[
                        ("ratio", &stats::ratio_text(lang, r.ratio, false)),
                        ("n", &k.period_days.to_string()),
                    ],
                );
                (title, Some(detail))
            }
            None => {
                let usd = |v: f64| stats::money_figure(lang, v, "USD");
                let amount = logic::cost_text(k.totals.cost_usd, k.totals.unpriced_tokens, usd)
                    .replacen(LOWER_BOUND, &format!("{LOWER_BOUND}\u{a0}"), 1)
                    .replace("\u{a0} ", "\u{a0}");
                let n = k.period_days.to_string();
                // One machine chosen: its own API-equivalent cost (plans are not per machine).
                let machine = ui.machine.as_deref().map(|id| {
                    if id.is_empty() {
                        t(lang, "this PC").to_string()
                    } else {
                        stats::machine_label(lang, id, &self.edited.settings.remote_machines)
                    }
                });
                let title = match (machine, k.period_days == 1) {
                    (Some(m), true) => tf(
                        lang,
                        "{amount} worth of API use on {machine} in the last 24 hours",
                        &[("amount", &amount), ("machine", &m)],
                    ),
                    (Some(m), false) => tf(
                        lang,
                        "{amount} worth of API use on {machine} in the last {n} days",
                        &[("amount", &amount), ("machine", &m), ("n", &n)],
                    ),
                    (None, true) => tf(
                        lang,
                        "{amount} worth of API use in the last 24 hours",
                        &[("amount", &amount)],
                    ),
                    (None, false) => tf(
                        lang,
                        "{amount} worth of API use in the last {n} days",
                        &[("amount", &amount), ("n", &n)],
                    ),
                };
                (title, None)
            }
        }
    }

    /// Ask the engine for a new run (Refresh, Retry): the loading toast until the summary
    /// changes, the previous figures kept meanwhile.
    fn on_analytics_refresh(&self, cx: &mut Context<Self>) -> impl Fn(&mut Window, &mut App) {
        let view = cx.entity().downgrade();
        let model = self.model.clone();
        move |_, cx| {
            let generated = model
                .read(cx)
                .snapshot
                .analytics
                .as_ref()
                .map(|a| a.generated_at)
                .unwrap_or(0);
            let _ = view.update(cx, |this, cx| {
                this.analytics_requested = Some(generated);
                this.start_analytics_toast(generated, cx);
                cx.notify();
            });
            model.read(cx).send(Command::RefreshAnalytics);
        }
    }

    /// Refresh, as a ghost icon button of the header strip.
    pub(crate) fn stats_refresh_button(
        &self,
        t_: &Theme,
        lang: Lang,
        cx: &mut Context<Self>,
    ) -> Btn {
        Btn::new("analytics-refresh", t(lang, "Refresh").to_string(), *t_)
            .icon(glyph::REFRESH)
            .kind(BtnKind::Ghost)
            .small()
            .on_click(self.on_analytics_refresh(cx))
    }

    /// Filters row: the period as a toggle group on the left (longest first), the provider,
    /// model and machine selects pushed to the right edge (they wrap under it, still on the
    /// right, when the row is too narrow). The machine select is there only with a remote
    /// machine configured. The period folds into a select in a narrow window or when the row
    /// would not fit on one line (`stats::period_folds`). A new period is saved and recomputed.
    fn stats_filters(
        &mut self,
        models: &[(codenotch_core::ProviderKind, String)],
        machines: &[(String, String)],
        t_: &Theme,
        lang: Lang,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let st = &self.edited.settings;
        let providers = stats::providers_of(models);
        let provider_labels: Vec<String> = std::iter::once(t(lang, "All providers").to_string())
            .chain(providers.iter().map(|p| p.display_name().to_string()))
            .collect();
        let pairs = stats::models_of(models, self.stats.provider.as_ref());
        let model_labels: Vec<String> = std::iter::once(t(lang, "All models").to_string())
            .chain(pairs.iter().map(|(_, m)| m.clone()))
            .collect();
        let machine_labels: Vec<String> = std::iter::once(t(lang, "All machines").to_string())
            .chain(machines.iter().map(|(_, l)| l.clone()))
            .collect();
        let mut selects = vec![provider_labels.clone(), model_labels.clone()];
        if !machines.is_empty() {
            selects.push(machine_labels.clone());
        }
        let content_w = self.content_width(window, SETTINGS_STATS_MAX_W);
        let period: AnyElement = {
            let view = cx.entity().downgrade();
            let model = self.model.clone();
            let mut values: Vec<u64> =
                logic::choices_with_current(logic::ANALYTICS_DAY_CHOICES, st.analytics_days);
            values.reverse();
            let selected = values.iter().position(|d| *d == st.analytics_days);
            let labels: Vec<String> = values.iter().map(|d| logic::days_label(lang, *d)).collect();
            let folded = stats::period_folds(content_w, self.narrow, &labels, &selects);
            let pick = move |i: usize, _: &mut Window, cx: &mut gpui::App| {
                let Some(days) = values.get(i).copied() else {
                    return;
                };
                let _ = view.update(cx, |this, cx| {
                    this.commit_quiet(Edit::AnalyticsDays(days), cx);
                    let generated = this
                        .model
                        .read(cx)
                        .snapshot
                        .analytics
                        .as_ref()
                        .map(|a| a.generated_at)
                        .unwrap_or(0);
                    this.analytics_requested = Some(generated);
                    this.start_analytics_toast(generated, cx);
                });
                model.read(cx).send(Command::RefreshAnalytics);
            };
            if folded {
                ComboBox::new("period", labels, selected, *t_)
                    .on_change(pick)
                    .into_any_element()
            } else {
                Segmented::new("period", labels, selected, *t_)
                    .on_change(pick)
                    .into_any_element()
            }
        };

        let provider = {
            let view = cx.entity().downgrade();
            let labels = provider_labels;
            let selected = match &self.stats.provider {
                None => Some(0),
                Some(p) => providers.iter().position(|q| q == p).map(|i| i + 1),
            };
            let values = providers.clone();
            ComboBox::new("stats-provider", labels, selected, *t_)
                .disabled(providers.is_empty())
                .on_change(move |i, _, cx| {
                    let choice = i.checked_sub(1).and_then(|i| values.get(i).cloned());
                    let _ = view.update(cx, |this, cx| {
                        if this.stats.provider != choice {
                            this.stats.provider = choice;
                            this.stats.model = None;
                            cx.notify();
                        }
                    });
                })
        };
        let model = {
            let view = cx.entity().downgrade();
            let labels = model_labels;
            let selected = match (&self.stats.provider, &self.stats.model) {
                (Some(p), Some(m)) => pairs
                    .iter()
                    .position(|(q, n)| q == p && n == m)
                    .map(|i| i + 1),
                _ => Some(0),
            };
            let empty = pairs.is_empty();
            ComboBox::new("stats-model", labels, selected, *t_)
                .disabled(empty)
                .on_change(move |i, _, cx| {
                    let choice = i.checked_sub(1).and_then(|i| pairs.get(i).cloned());
                    let _ = view.update(cx, |this, cx| {
                        match choice {
                            Some((p, m)) => {
                                this.stats.provider = Some(p);
                                this.stats.model = Some(m);
                            }
                            None => this.stats.model = None,
                        }
                        cx.notify();
                    });
                })
        };
        // Every machine, this PC, then the enabled remote machines.
        let machine = (!machines.is_empty()).then(|| {
            let view = cx.entity().downgrade();
            let values: Vec<String> = machines.iter().map(|(id, _)| id.clone()).collect();
            let selected = match &self.stats.machine {
                None => Some(0),
                Some(m) => values.iter().position(|id| id == m).map(|i| i + 1),
            };
            ComboBox::new("stats-machine", machine_labels, selected, *t_).on_change(
                move |i, _, cx| {
                    let choice = i.checked_sub(1).and_then(|i| values.get(i).cloned());
                    let _ = view.update(cx, |this, cx| {
                        if this.stats.machine != choice {
                            this.stats.machine = choice;
                            cx.notify();
                        }
                    });
                },
            )
        });

        div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(stats::FILTER_GAP))
            .child(period)
            .child(
                div()
                    .ml_auto()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .justify_end()
                    .gap(px(stats::FILTER_GAP))
                    .child(provider)
                    .child(model)
                    .children(machine),
            )
    }

    /// The figures of the period: the overview (and the unpriced-models line under it), then
    /// "Evolution", "Activity", "By model" + "Activity hours". `refreshing`: they are the
    /// previous figures while a refresh runs, dimmed.
    fn analytics_body(
        &self,
        sum: &AnalyticsSummary,
        refreshing: bool,
        t_: &Theme,
        lang: Lang,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let d: &AnalyticsDetail = &sum.detail;
        let ui = self.stats.clone();
        let filter = ui.filter();
        let k = stats::kpis(d, &filter);
        let width = self.content_width(window, SETTINGS_STATS_MAX_W);
        let mut page = div().flex().flex_col();

        if !refreshing && u64::from(sum.days) != self.edited.settings.analytics_days {
            page = page.child(caption(
                t_,
                tf(
                    lang,
                    "These figures cover the last {n} days. Press Refresh to recompute.",
                    &[("n", &sum.days.to_string())],
                ),
            ));
        }

        // Overview: no title (the period control says which days), then the unpriced models.
        let fx = logic::fx_rate(&self.edited.settings);
        page = page.child(div().mt(px(16.)).child(overview(
            t_,
            stats::overview_cells(lang, &k, fx),
            stats::overview_columns(width),
        )));
        let shares = stats::model_shares(d, &filter);
        if let Some(line) = stats::unpriced_note(lang, k.totals.unpriced_tokens, &shares) {
            page = page.child(caption(t_, line));
        }

        let ranks = stats::model_ranks(d);
        page = page
            .child(
                div()
                    .mt(px(SECTION_GAP))
                    .child(self.evolution_card(d, &ui, &ranks, t_, lang, width, cx)),
            )
            .child(div().mt(px(SECTION_GAP)).child(heatmap_card(
                d,
                &filter,
                t_,
                lang,
                width,
                self.dev.heat,
            )));

        let shares = models_card(d, &filter, &ranks, t_, lang);
        let hours = hours_card(d, &filter, &k, t_, lang, width, self.dev.hour);
        let row = if width >= 760.0 {
            div()
                .flex()
                .items_start()
                .gap(px(GAP))
                .child(shares.flex_1().flex_basis(px(0.)).min_w(px(0.)))
                .child(hours.flex_1().flex_basis(px(0.)).min_w(px(0.)))
        } else {
            div()
                .flex()
                .flex_col()
                .gap(px(SECTION_GAP))
                .child(shares)
                .child(hours)
        };
        page.child(div().mt(px(SECTION_GAP)).child(row))
            .when(refreshing, |d| d.opacity(REFRESHING_OPACITY))
    }

    /// "Évolution": a section title + description, the metric as a
    /// toggle group at the top right, the stacked area chart full width (250 px).
    #[allow(clippy::too_many_arguments)]
    fn evolution_card(
        &self,
        d: &AnalyticsDetail,
        ui: &StatsUi,
        ranks: &[((codenotch_core::ProviderKind, String), usize)],
        t_: &Theme,
        lang: Lang,
        width: f32,
        cx: &mut Context<Self>,
    ) -> Div {
        let data = stats::chart_data(d, ui, t(lang, "Sessions"), t(lang, "Others"));
        let metric = {
            let view = cx.entity().downgrade();
            let labels: Vec<String> = Metric::ALL
                .iter()
                .map(|m| t(lang, m.label()).to_string())
                .collect();
            let selected = Metric::ALL.iter().position(|m| *m == ui.metric);
            Segmented::new("stats-metric", labels, selected, *t_)
                .small()
                .on_change(move |i, _, cx| {
                    let Some(m) = Metric::ALL.get(i).copied() else {
                        return;
                    };
                    let _ = view.update(cx, |this, cx| {
                        this.stats.metric = m;
                        cx.notify();
                    });
                })
        };
        let desc = match (ui.metric, ui.provider.is_some()) {
            (Metric::Sessions, _) => t(lang, "Sessions per day"),
            (Metric::Cost, false) => t(lang, "API-equivalent cost per day, by provider"),
            (Metric::Cost, true) => t(lang, "API-equivalent cost per day, by model"),
            (Metric::Tokens, false) => t(lang, "Tokens per day, by provider"),
            (Metric::Tokens, true) => t(lang, "Tokens per day, by model"),
        };
        let labels: Vec<SharedString> = data
            .dates
            .iter()
            .map(|date| s(stats::short_date(lang, date)))
            .collect();
        let series: Vec<ChartSeries> = data
            .series
            .iter()
            .zip(&data.keys)
            .map(|((name, values), key)| ChartSeries {
                name: s(name.clone()),
                color: series_color(t_, key, ranks),
                values: values.clone(),
            })
            .collect();
        let legend = (series.len() > 1).then(|| {
            div()
                .flex()
                .flex_wrap()
                .justify_center()
                .gap_x(px(16.))
                .gap_y(px(4.))
                .pt(px(12.))
                .children(
                    series
                        .iter()
                        .map(|s| legend_item(t_, s.color, s.name.to_string())),
                )
        });
        let format: Box<dyn Fn(f64) -> String> = match ui.metric {
            Metric::Cost => Box::new(move |v| format::money(lang, v, "USD")),
            Metric::Tokens => Box::new(move |v| stats::tok(lang, v.max(0.0).round() as u64)),
            Metric::Sessions => Box::new(|v| format!("{:.0}", v.max(0.0))),
        };
        let axis: Box<dyn Fn(f64) -> String> = match ui.metric {
            Metric::Cost => Box::new(move |v| stats::money_axis(lang, v)),
            Metric::Tokens => Box::new(move |v| stats::tok_axis(lang, v)),
            Metric::Sessions => Box::new(|v| {
                if (v - v.round()).abs() < 1e-6 {
                    format!("{:.0}", v.max(0.0))
                } else {
                    format!("{:.1}", v.max(0.0))
                }
            }),
        };
        // Today is still accumulating: its segment is drawn lighter and dashed.
        let chart = AreaChart::new("stats-chart", *t_, labels, series)
            .format(format)
            .axis_format(axis)
            .partial_last(true)
            .total_label(t(lang, "Total").to_string())
            .width_hint(width - SURFACE_INSET - 2.0 * CARD_PAD);
        section_card(
            t_,
            t(lang, "Evolution").to_string(),
            Some(s(desc)),
            Some(metric.into_any_element()),
            div().p(px(CARD_PAD)).child(chart).children(legend),
        )
    }
}

/// GitHub-style heatmap of the last 53 weeks.
/// `forced`: cell index (`col * 7 + row`) whose tooltip is shown without a pointer (dev).
fn heatmap_card(
    d: &AnalyticsDetail,
    filter: &codenotch_core::analytics::UsageFilter,
    t_: &Theme,
    lang: Lang,
    width: f32,
    forced: Option<usize>,
) -> Div {
    let days = d.heatmap(filter);
    // As many weeks as fit with legible cells (≥ 10 px), the most recent ones.
    let avail = width - SURFACE_INSET - 2.0 * CARD_PAD - ROW_LABEL_W;
    let weeks = stats::heat_weeks(avail);
    let cells = stats::heat_grid(&days, weeks);
    let active = days.iter().filter(|(_, t)| t.tokens.total() > 0).count();
    let (cell, gap) = stats::grid_cell(avail, weeks, 18.0);
    let pitch = cell + gap;
    // A month label is ~30 px wide: skip one that would overlap the previous.
    let min_cols = (32.0 / pitch).ceil() as usize;
    let usd = move |v: f64| format::money(lang, v, "USD");

    // Month labels.
    let mut months = div().relative().h(px(16.)).ml(px(ROW_LABEL_W)).mb(px(4.));
    for (col, m) in stats::month_labels(&cells, min_cols) {
        months = months.child(
            div()
                .absolute()
                .left(px(col as f32 * pitch))
                .top_0()
                .text_size(px(HEAT_LABEL))
                .text_color(t_.muted_foreground)
                .whitespace_nowrap()
                .child(format::month_abbr(lang, m)),
        );
    }

    // Columns of 7 cells; days after today are left empty.
    let mut by_col: Vec<[Option<&HeatCell>; 7]> = vec![[None; 7]; weeks];
    for c in &cells {
        if let Some(col) = by_col.get_mut(c.col) {
            col[c.row.min(6)] = Some(c);
        }
    }
    let labels = div()
        .flex_none()
        .w(px(ROW_LABEL_W))
        .flex()
        .flex_col()
        .gap(px(gap))
        .children((0..7).map(|r| {
            div()
                .h(px(cell))
                .flex()
                .items_center()
                .text_size(px(HEAT_LABEL))
                .text_color(t_.muted_foreground)
                .child(if r % 2 == 0 && r < 6 {
                    stats::weekday_short(lang, r)
                } else {
                    ""
                })
        }));
    // Plain cells; one hover grid over them gives the instant tooltip of the hovered day.
    let mut grid = div().flex().gap(px(gap));
    for col in &by_col {
        let mut column = div().flex().flex_col().gap(px(gap));
        for c in col {
            let base = div().size(px(cell)).rounded(px(2.));
            column = column.child(match c {
                None => base,
                Some(c) => base
                    .bg(t_.heat_color(c.level))
                    .border_1()
                    .border_color(t_.heat_border),
            });
        }
        grid = grid.child(column);
    }
    let tips: Vec<[Option<TipContent>; 7]> = by_col
        .iter()
        .map(|col| {
            col.map(|c| {
                c.map(|c| {
                    let title = stats::day_title(lang, &c.date);
                    if c.totals.tokens.total() == 0 {
                        return TipContent::new(
                            title,
                            vec![TipRow::new(t(lang, "No activity").to_string(), "")],
                        );
                    }
                    TipContent::new(
                        title,
                        vec![
                            TipRow::new(
                                t(lang, "Tokens").to_string(),
                                stats::tok(lang, c.totals.tokens.total()),
                            )
                            .swatch(t_.heat_color(c.level.max(1))),
                            TipRow::new(
                                t(lang, "Cost").to_string(),
                                logic::cost_text(c.totals.cost_usd, c.totals.unpriced_tokens, usd),
                            ),
                            TipRow::new(
                                t(lang, "Sessions").to_string(),
                                c.totals.sessions.to_string(),
                            ),
                        ],
                    )
                })
            })
        })
        .collect();
    let grid = HoverGrid::new("heat-grid", *t_, weeks, 7, cell, gap, grid, move |c, r| {
        tips.get(c).and_then(|col| col[r].clone())
    })
    .forced(forced.map(|i| (i / 7, i % 7)));

    let legend = div()
        .flex()
        .items_center()
        .gap(px(3.))
        .text_size(px(CAPTION))
        .text_color(t_.muted_foreground)
        .child(div().mr(px(4.)).child(t(lang, "Less").to_string()))
        .children((0..5u8).map(|l| {
            div()
                .size(px(cell.clamp(10.0, 11.0)))
                .rounded(px(2.))
                .bg(t_.heat_color(l))
                .border_1()
                .border_color(t_.heat_border)
        }))
        .child(div().ml(px(4.)).child(t(lang, "More").to_string()));

    section_card(
        t_,
        t(lang, "Activity").to_string(),
        Some(s(if weeks >= stats::HEAT_COLS {
            t(lang, "Tokens per day over the last 12 months").to_string()
        } else {
            tf(
                lang,
                "Tokens per day over the last {n} weeks",
                &[("n", &weeks.to_string())],
            )
        })),
        None,
        div()
            .p(px(CARD_PAD))
            .child(months)
            .child(div().flex().child(labels).child(grid))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(16.))
                    .pt(px(12.))
                    .child(
                        div()
                            .text_size(px(CAPTION))
                            .text_color(t_.muted_foreground)
                            .child(tf(
                                lang,
                                "{n} active days in the last year",
                                &[("n", &active.to_string())],
                            )),
                    )
                    .child(legend),
            ),
    )
}

/// Token share of each model of the period.
fn models_card(
    d: &AnalyticsDetail,
    filter: &codenotch_core::analytics::UsageFilter,
    ranks: &[((codenotch_core::ProviderKind, String), usize)],
    t_: &Theme,
    lang: Lang,
) -> Div {
    let usd = move |v: f64| stats::money_figure(lang, v, "USD");
    let shares = stats::model_shares(d, filter);
    let mut list = div().flex().flex_col().gap(px(14.)).p(px(CARD_PAD));
    for m in shares.iter().take(MODEL_ROWS) {
        let color = t_.model_color(&m.provider, stats::rank_of(ranks, &m.provider, &m.model));
        let cost = if m.unpriced_tokens > 0 && m.cost_usd <= 0.0 {
            t(lang, "no price").to_string()
        } else {
            logic::cost_text(m.cost_usd, m.unpriced_tokens, usd)
        };
        list = list.child(
            div()
                .flex()
                .flex_col()
                .gap(px(6.))
                .child(
                    div()
                        .flex()
                        .items_baseline()
                        .gap(px(8.))
                        .child(
                            div()
                                .flex_grow()
                                .min_w(px(0.))
                                .flex()
                                .items_baseline()
                                .gap(px(6.))
                                .child(
                                    div()
                                        .text_size(px(DESC))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(t_.foreground)
                                        .truncate()
                                        .child(m.model.clone()),
                                )
                                .child(
                                    div()
                                        .flex_none()
                                        .text_size(px(CAPTION))
                                        .text_color(t_.muted_foreground)
                                        .child(m.provider.display_name().to_string()),
                                ),
                        )
                        .child(
                            div()
                                .flex_none()
                                .text_size(px(CAPTION))
                                .text_color(t_.muted_foreground)
                                .child(format!(
                                    "{} · {} · {}",
                                    tf(
                                        lang,
                                        "{tokens} tokens",
                                        &[("tokens", &stats::tok(lang, m.tokens))]
                                    ),
                                    cost,
                                    stats::pct(lang, m.share)
                                )),
                        ),
                )
                .child(
                    div().h(px(6.)).w_full().rounded_full().bg(t_.muted).child(
                        div()
                            .h_full()
                            .rounded_full()
                            .w(relative(m.share.clamp(0.0, 1.0) as f32))
                            .min_w(px(if m.share > 0.0 { 3. } else { 0. }))
                            .bg(color),
                    ),
                ),
        );
    }
    if shares.len() > MODEL_ROWS {
        let rest = &shares[MODEL_ROWS..];
        let tokens: u64 = rest.iter().map(|m| m.tokens).sum();
        list = list.child(
            div()
                .text_size(px(CAPTION))
                .text_color(t_.muted_foreground)
                .child(tf(
                    lang,
                    "{n} other models · {tokens} tokens",
                    &[
                        ("n", &rest.len().to_string()),
                        ("tokens", &stats::tok(lang, tokens)),
                    ],
                )),
        );
    }
    if shares.is_empty() {
        list = list.child(
            div()
                .text_size(px(DESC))
                .text_color(t_.muted_foreground)
                .child(t(lang, "No usage for this filter.").to_string()),
        );
    }
    section_card(
        t_,
        t(lang, "By model").to_string(),
        Some(s(t(lang, "Share of the tokens of the period"))),
        None,
        list,
    )
}

/// Weekday × hour activity grid of the period.
/// `forced`: cell index (`weekday * 24 + hour`) whose tooltip is shown without a pointer (dev).
#[allow(clippy::too_many_arguments)]
fn hours_card(
    d: &AnalyticsDetail,
    filter: &codenotch_core::analytics::UsageFilter,
    k: &Kpis,
    t_: &Theme,
    lang: Lang,
    width: f32,
    forced: Option<usize>,
) -> Div {
    let grid = d.week_hour_tokens(filter);
    let max = grid.iter().flatten().copied().max().unwrap_or(0);
    let card_w = if width >= 760.0 {
        (width - GAP) / 2.0
    } else {
        width
    };
    let avail = card_w - SURFACE_INSET - 2.0 * CARD_PAD - ROW_LABEL_W;
    let (cell, gap) = stats::grid_cell(avail, 24, 22.0);
    let pitch = cell + gap;
    // Weekday labels, then the plain cells under one hover grid (instant tooltip).
    // Rows as tall as a label line (the cells centred in them), as before the hover grid.
    let row_h = cell.max(ROW_H);
    let row_gap = gap + (row_h - cell);
    let labels = div()
        .flex_none()
        .w(px(ROW_LABEL_W))
        .flex()
        .flex_col()
        .gap(px(gap))
        .children((0..7).map(|wd| {
            div()
                .h(px(row_h))
                .flex()
                .items_center()
                .text_size(px(CAPTION))
                .text_color(t_.muted_foreground)
                .child(stats::weekday_short(lang, wd))
        }));
    let mut cells = div().flex().flex_col().gap(px(row_gap));
    for hours in grid.iter() {
        let mut row = div().flex().gap(px(gap));
        for v in hours.iter() {
            row = row.child(
                div()
                    .flex_none()
                    .size(px(cell))
                    .rounded(px(2.))
                    .bg(t_.heat_color(stats::heat_level(*v, max)))
                    .border_1()
                    .border_color(t_.heat_border),
            );
        }
        cells = cells.child(row);
    }
    let tokens_label = t(lang, "Tokens").to_string();
    let theme = *t_;
    let hover = HoverGrid::new("hour-grid", *t_, 24, 7, cell, gap, cells, move |h, wd| {
        let v = *grid.get(wd)?.get(h)?;
        Some(TipContent::new(
            format!("{} · {h} h", stats::weekday_short(lang, wd)),
            vec![TipRow::new(tokens_label.clone(), stats::tok(lang, v))
                .swatch(theme.heat_color(stats::heat_level(v, max).max(1)))],
        ))
    })
    .row_gap(row_gap)
    .forced(forced.map(|i| (i % 24, i / 24)));
    let rows = div()
        .flex()
        .child(labels)
        .child(div().pt(px((row_h - cell) / 2.0)).child(hover));
    let mut axis = div().relative().h(px(16.)).mt(px(6.)).ml(px(ROW_LABEL_W));
    for h in [0usize, 6, 12, 18] {
        axis = axis.child(
            div()
                .absolute()
                .top_0()
                .left(px(h as f32 * pitch))
                .text_size(px(CAPTION))
                .text_color(t_.muted_foreground)
                .child(format!("{h} h")),
        );
    }
    let desc = match (k.peak_weekday, k.peak_hour) {
        (Some(wd), Some(h)) => tf(
            lang,
            "Busiest on {day} · peak around {h}:00",
            &[
                ("day", stats::weekday_short(lang, wd)),
                ("h", &h.to_string()),
            ],
        ),
        _ => t(lang, "Tokens by weekday and hour over the period").to_string(),
    };
    section_card(
        t_,
        t(lang, "Activity hours").to_string(),
        Some(s(desc)),
        None,
        div().p(px(CARD_PAD)).child(rows).child(axis),
    )
}
