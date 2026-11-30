//! The statistics page ("Statistiques") in the shadcn/ui `dashboard-01` look: filters row
//! (period toggle group, provider, model), the period summary ("Paid vs used": plan price and
//! API-equivalent cost as two bars on one scale, the ×N, six figure rows), the "Évolution" area
//! chart (`ChartAreaInteractive`), the activity heatmap, by-model shares, the hours grid and
//! the plans. Refresh lives in the header bar
//! ([`SettingsView::stats_refresh_button`]). Every figure comes from `crate::stats` over
//! `AnalyticsSummary::detail`, filtered client-side by the page's local
//! [`StatsUi`](crate::stats::StatsUi).

use crate::i18n::{t, tf};
use crate::logic::{self, AnalyticsState, Edit};
use crate::stats::{self, HeatCell, Kpis, Metric, SeriesKey, StatsUi, Trend};
use crate::view::SettingsView;
use crate::widgets::{
    caption, glyph, note, section_card, Btn, BtnKind, ComboBox, Segmented, CAPTION, DESC, FONT,
    SHELL_INSET, SHELL_RADIUS,
};
use codenotch_core::analytics::AnalyticsDetail;
use codenotch_core::format;
use codenotch_core::{AnalyticsSummary, Command, Lang, Snapshot};
use codenotch_ui_kit::metrics::SETTINGS_STATS_MAX_W;
use codenotch_ui_kit::theme::lerp;
use codenotch_ui_kit::{AreaChart, ChartSeries, HoverGrid, HoverTip, Theme, TipContent, TipRow};
use gpui::prelude::FluentBuilder;
use gpui::{
    div, px, relative, AnyElement, Context, Div, Font, FontFeatures, FontWeight, Hsla, IntoElement,
    ParentElement, SharedString, Styled, Window,
};
use std::sync::Arc;

/// Gap between cards of a row / grid (shadcn `gap-4`).
const GAP: f32 = 16.0;
/// Padding inside a card (shadcn `px-6` / `py-6`).
const CARD_PAD: f32 = 24.0;
/// Width of the weekday labels left of the heat grids.
const ROW_LABEL_W: f32 = 30.0;
/// Row height of the hours grid (one caption line).
const ROW_H: f32 = 18.0;
/// Weekday / month labels of the heat grids.
const HEAT_LABEL: f32 = 11.0;
/// Models listed in "By model" (the rest is summed up in a caption).
const MODEL_ROWS: usize = 8;
fn s(text: impl Into<String>) -> SharedString {
    SharedString::from(text.into())
}

/// Mark `logic::cost_text` puts before a lower-bound figure ("≥ 12 $").
const LOWER_BOUND: &str = "≥";
/// Mark before an estimated figure (a plan price from public list prices: "≈ 18 €").
const ESTIMATE: &str = "≈";
/// Size of a figure's "≥" / "≈", relative to its number, and its smallest size (it stays
/// legible next to a 15 px amount).
const BOUND_SCALE: f32 = 0.62;
const MARK_MIN_PX: f32 = 12.0;
/// Half of (ascent - descent) per px of font size (Segoe UI): gpui centres the glyphs in the
/// line height, so a smaller run in a line box as tall sits this much higher per px of size
/// difference; moving it down by as much puts both on one baseline.
const BASELINE_K: f32 = 0.41;

/// The settings text font with tabular numerals (figures keep their width as they change).
fn figure_font(t_: &Theme) -> Font {
    Font {
        features: FontFeatures(Arc::new(vec![("tnum".into(), 1)])),
        ..gpui::font(t_.fonts.text)
    }
}

/// A KPI / metric value: `size` px `weight`, tabular numerals, truncated. A leading "≥" (lower
/// bound) or "≈" (estimate) is set apart from the number: 62 % of its size (12 px at least),
/// regular weight, 60 % of its opacity, on its baseline, a small gap after it.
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

/// Size of the summary's headline figure when there is no plan to compare with (the
/// API-equivalent cost); smaller in a narrow window.
const HERO_PX: f32 = 32.0;
const HERO_PX_NARROW: f32 = 28.0;
/// The summary's "×N": the card's one prominent figure.
const RATIO_PX: f32 = 28.0;
/// Amounts of the paid / used rows and values of the figure rows.
const VALUE_PX: f32 = 15.0;
/// Line height of the paid / used rows and of the figure rows' first line.
const ROW_LH: f32 = 20.0;
/// Paid / used bars: thickness and corner radius (squared off, not pills).
const BAR_H: f32 = 10.0;
const BAR_RADIUS: f32 = 2.0;
/// Paid / used rows: label column, amount column and the gap between columns
/// (wide, narrow window).
const CMP_LABEL_W: (f32, f32) = (88.0, 72.0);
const CMP_AMOUNT_W: (f32, f32) = (112.0, 96.0);
const CMP_GAP: (f32, f32) = (16.0, 12.0);
/// Vertical padding of a figure row (the hairline between rows sits at its edge).
const FIG_ROW_PAD: f32 = 12.0;
/// Space between the two columns of figure rows (their hairline sits in the middle).
const FIG_COL_GAP: f32 = 48.0;

/// Top offset that puts a `size` px line (`line_h` tall) on the baseline of a `hero` px line
/// (`hero_line_h` tall) that starts at the same top (see [`BASELINE_K`]).
fn baseline_pad(hero: f32, hero_line_h: f32, size: f32, line_h: f32) -> f32 {
    ((hero_line_h / 2.0 + BASELINE_K * hero) - (line_h / 2.0 + BASELINE_K * size)).round()
}

/// One figure row of the summary: label, value, an optional caption under the label and an
/// optional hover card with the details that have no row of their own.
struct FigRow {
    label: String,
    value: String,
    caption: Option<String>,
    tip: Option<(&'static str, TipContent)>,
}

impl FigRow {
    fn new(label: &str, value: String) -> Self {
        FigRow {
            label: label.to_string(),
            value,
            caption: None,
            tip: None,
        }
    }
    /// Caption parts, joined with " · " (empty ones dropped).
    fn caption(mut self, parts: impl IntoIterator<Item = Option<String>>) -> Self {
        let parts: Vec<String> = parts
            .into_iter()
            .flatten()
            .filter(|p| !p.is_empty())
            .collect();
        self.caption = (!parts.is_empty()).then(|| parts.join(" · "));
        self
    }
    fn tip(mut self, id: &'static str, content: TipContent) -> Self {
        self.tip = Some((id, content));
        self
    }
}

/// A figure row: label (13 px muted) on the left, value (15 px medium, tabular, foreground)
/// on the right on the label's baseline, the caption (12 px muted, wrapping) under the label.
fn fig_row(t_: &Theme, f: FigRow) -> AnyElement {
    let body = div()
        .flex()
        .flex_col()
        .gap(px(2.))
        .min_w(px(0.))
        .child(
            div()
                .flex()
                .items_start()
                .justify_between()
                .gap(px(16.))
                .child(
                    div()
                        .flex_1()
                        .min_w(px(0.))
                        .pt(px(baseline_pad(VALUE_PX, ROW_LH, DESC, ROW_LH)))
                        .text_size(px(DESC))
                        .line_height(px(ROW_LH))
                        .text_color(t_.muted_foreground)
                        .truncate()
                        .child(f.label),
                )
                .child(div().flex_none().child(figure(
                    t_,
                    f.value,
                    VALUE_PX,
                    ROW_LH,
                    FontWeight::MEDIUM,
                    t_.foreground,
                ))),
        )
        .when_some(f.caption, |d, c| {
            d.child(
                div()
                    .text_size(px(CAPTION))
                    .line_height(px(16.))
                    .text_color(t_.muted_foreground)
                    .child(c),
            )
        });
    match f.tip {
        Some((id, tip)) => HoverTip::new(id, *t_, body, tip).into_any_element(),
        None => body.into_any_element(),
    }
}

/// Figure rows in `cols` columns (1 or 2), filled row by row so the rows of both columns line
/// up. Hairlines between the rows of a column; in 2 columns, a vertical hairline between the
/// columns (the horizontal ones stop short of it).
fn fig_rows(t_: &Theme, rows: Vec<AnyElement>, cols: usize) -> Div {
    let cols = cols.clamp(1, 2);
    let cell = |el: Option<AnyElement>, first: bool| {
        div()
            .flex_1()
            .flex_basis(px(0.))
            .min_w(px(0.))
            .py(px(FIG_ROW_PAD))
            .when(!first, |d| d.border_t_1().border_color(t_.border))
            .children(el)
    };
    let mut list = div().flex().flex_col();
    let mut rows = rows.into_iter().peekable();
    let mut first = true;
    while rows.peek().is_some() {
        let a = rows.next();
        list = list.child(if cols == 1 {
            div().flex().child(cell(a, first))
        } else {
            let b = rows.next();
            div()
                .flex()
                .child(cell(a, first))
                .child(
                    div()
                        .flex_none()
                        .w(px(FIG_COL_GAP / 2.0))
                        .border_r_1()
                        .border_color(t_.border),
                )
                .child(div().flex_none().w(px(FIG_COL_GAP / 2.0 - 1.0)))
                .child(cell(b, first))
        });
        first = false;
    }
    list
}

/// "↗ +12,5 % vs the previous 30 days" (a reliable change only, see `stats::delta_reliable`).
fn delta_line(lang: Lang, delta: Option<f64>, days: u32) -> Option<String> {
    delta.map(|d| {
        let change = match Trend::of(d).arrow() {
            Some(a) => format!("{a}\u{a0}{}", stats::signed_pct(lang, d)),
            None => stats::signed_pct(lang, d),
        };
        format!(
            "{change} {}",
            tf(
                lang,
                "vs the previous {n} days",
                &[("n", &days.to_string())]
            )
        )
    })
}

/// "1,2 M tokens without a price" when some tokens have no known price (the costs then
/// leave them out).
fn unpriced_line(lang: Lang, unpriced: u64) -> Option<String> {
    (unpriced > 0).then(|| {
        tf(
            lang,
            "{n} tokens without a price",
            &[("n", &stats::tok(lang, unpriced))],
        )
    })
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
        let state = logic::analytics_state(summary, self.analytics_requested);
        if state != AnalyticsState::Loading {
            self.analytics_requested = None;
        }
        let models = summary
            .map(|s| s.detail.models_in(&s.detail.period_from, &s.detail.today))
            .unwrap_or_default();
        self.stats.reconcile(&models);

        let mut page = div()
            .flex()
            .flex_col()
            .child(self.stats_filters(&models, t_, lang, cx));

        let failed = summary
            .and_then(|s| s.error.as_deref())
            .filter(|_| state != AnalyticsState::Loading);
        if let Some(err) = failed {
            page = page.child(
                note(
                    t_.destructive,
                    tf(
                        lang,
                        "Analytics could not be computed: {msg}",
                        &[("msg", err)],
                    ),
                )
                .pt(px(10.)),
            );
        }
        match (state, summary) {
            (AnalyticsState::Loading, _) => {
                page = page.child(caption(
                    t_,
                    t(lang, "Reading the local transcripts…").to_string(),
                ));
            }
            (AnalyticsState::Empty, Some(sum)) if sum.error.is_some() => {}
            (AnalyticsState::NotComputed, _) | (_, None) => {
                page = page
                    .child(caption(t_, t(lang, "No data yet").to_string()))
                    .child(caption(t_, t(lang, "Press Refresh to read the Claude Code and Codex transcripts on this PC. Nothing leaves your computer.").to_string()));
            }
            (AnalyticsState::Empty, Some(sum)) => {
                page = page.child(caption(
                    t_,
                    tf(
                        lang,
                        "No usage in the last {n} days.",
                        &[("n", &sum.days.to_string())],
                    ),
                ));
            }
            (AnalyticsState::Ready, Some(sum)) if sum.detail.facts.is_empty() => {
                page = page.child(caption(
                    t_,
                    t(lang, "Press Refresh to load the detailed statistics.").to_string(),
                ));
            }
            (AnalyticsState::Ready, Some(sum)) => {
                page = self.analytics_body(page, sum, snap, t_, lang, window, cx);
            }
        }

        // The page gap, like every block above (the section's own margin is the settings
        // pages' SECTION_GAP).
        page.child(self.plans_section(snap, t_, lang, window, cx).mt(px(GAP)))
    }

    /// Refresh, as a ghost icon button of the header bar.
    pub(crate) fn stats_refresh_button(
        &self,
        t_: &Theme,
        lang: Lang,
        cx: &mut Context<Self>,
    ) -> Btn {
        let view = cx.entity().downgrade();
        let model = self.model.clone();
        Btn::new("analytics-refresh", t(lang, "Refresh").to_string(), *t_)
            .icon(glyph::REFRESH)
            .kind(BtnKind::Ghost)
            .small()
            .on_click(move |_, cx| {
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
            })
    }

    /// Filters row: the period as a toggle group (longest first, like the block's "Last 3
    /// months / 30 days / 7 days"; a select in a narrow window), then the provider and model
    /// selects. A new period is saved and recomputed.
    fn stats_filters(
        &mut self,
        models: &[(codenotch_core::ProviderKind, String)],
        t_: &Theme,
        lang: Lang,
        cx: &mut Context<Self>,
    ) -> Div {
        let st = &self.edited.settings;
        let period: AnyElement = {
            let view = cx.entity().downgrade();
            let model = self.model.clone();
            let mut values: Vec<u64> =
                logic::choices_with_current(logic::ANALYTICS_DAY_CHOICES, st.analytics_days);
            values.reverse();
            let selected = values.iter().position(|d| *d == st.analytics_days);
            let labels: Vec<String> = values.iter().map(|d| logic::days_label(lang, *d)).collect();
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
            if self.narrow {
                ComboBox::new("period", labels, selected, *t_)
                    .on_change(pick)
                    .into_any_element()
            } else {
                Segmented::new("period", labels, selected, *t_)
                    .on_change(pick)
                    .into_any_element()
            }
        };

        let providers = stats::providers_of(models);
        let provider = {
            let view = cx.entity().downgrade();
            let mut labels = vec![t(lang, "All providers").to_string()];
            labels.extend(providers.iter().map(|p| p.display_name().to_string()));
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
            let pairs = stats::models_of(models, self.stats.provider.as_ref());
            let mut labels = vec![t(lang, "All models").to_string()];
            labels.extend(pairs.iter().map(|(_, m)| m.clone()));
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

        div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(8.))
            .child(period)
            .child(provider)
            .child(model)
    }

    #[allow(clippy::too_many_arguments)]
    fn analytics_body(
        &self,
        mut page: Div,
        sum: &AnalyticsSummary,
        snap: &Snapshot,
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

        if u64::from(sum.days) != self.edited.settings.analytics_days {
            page = page.child(caption(
                t_,
                tf(
                    lang,
                    "These figures cover the last {n} days. Press Refresh to recompute.",
                    &[("n", &sum.days.to_string())],
                ),
            ));
        }

        let comparisons = logic::comparisons(sum, &self.edited, &snap.accounts);
        let ratio = stats::plan_ratio(&comparisons, &ui);
        page = page.child(
            div()
                .mt(px(GAP))
                .child(self.summary_card(&k, ratio, &ui, t_, lang, width)),
        );

        let ranks = stats::model_ranks(d);
        page = page
            .child(
                div()
                    .mt(px(GAP))
                    .child(self.evolution_card(d, &ui, &ranks, t_, lang, width, cx)),
            )
            .child(div().mt(px(GAP)).child(heatmap_card(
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
                .gap(px(GAP))
                .child(shares)
                .child(hours)
        };
        page.child(div().mt(px(GAP)).child(row))
    }

    /// The period summary ("Paid vs used"): one card titled with the period, no inner panel.
    /// It answers whether the plan pays off: [`Self::plan_comparison`] when a plan price
    /// applies (otherwise the API-equivalent cost as a headline and a hint to set a price),
    /// then a hairline and six figure rows (2 columns split by a vertical hairline on a wide
    /// page, 1 in a narrow window).
    fn summary_card(
        &self,
        k: &Kpis,
        ratio: Option<stats::PlanRatio>,
        ui: &StatsUi,
        t_: &Theme,
        lang: Lang,
        width: f32,
    ) -> Div {
        let fx = logic::fx_rate(&self.edited.settings);
        let usd = |v: f64| format::money(lang, v, "USD");
        let eur = |v: f64| format::money(lang, v * fx, "EUR");
        let unpriced = k.totals.unpriced_tokens;
        let tk = k.totals.tokens;
        let dash = || format::DASH.to_string();
        let days = k.period_days;

        // --- paid vs used ---
        let comparison = match ratio {
            Some(r) => self.plan_comparison(r, k, t_, lang),
            None => {
                let hero_px = if self.narrow { HERO_PX_NARROW } else { HERO_PX };
                let caption = [
                    Some(tf(
                        lang,
                        "{amount} at public API prices",
                        &[("amount", &eur(k.totals.cost_usd))],
                    )),
                    delta_line(lang, k.cost_delta, days),
                    unpriced_line(lang, unpriced),
                ]
                .into_iter()
                .flatten()
                .collect::<Vec<_>>()
                .join(" · ");
                div()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .text_size(px(DESC))
                            .line_height(px(18.))
                            .text_color(t_.muted_foreground)
                            .child(t(lang, "Used").to_string()),
                    )
                    .child(div().mt(px(4.)).child(figure(
                        t_,
                        logic::cost_text(k.totals.cost_usd, unpriced, usd),
                        hero_px,
                        (hero_px * 1.2).round(),
                        FontWeight::SEMIBOLD,
                        t_.foreground,
                    )))
                    .child(
                        div()
                            .mt(px(4.))
                            .text_size(px(CAPTION))
                            .line_height(px(16.))
                            .text_color(t_.muted_foreground)
                            .child(caption),
                    )
                    .child(
                        div()
                            .mt(px(16.))
                            .flex()
                            .flex_wrap()
                            .items_baseline()
                            .gap_x(px(8.))
                            .gap_y(px(2.))
                            .text_size(px(DESC))
                            .line_height(px(18.))
                            .child(
                                div()
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(t_.foreground)
                                    .child(t(lang, "No plan price yet").to_string()),
                            )
                            .child(
                                div().text_color(t_.muted_foreground).child(
                                    if ui.model.is_some() {
                                        t(lang, "Plans are per provider")
                                    } else {
                                        t(lang, "Set a plan price below")
                                    }
                                    .to_string(),
                                ),
                            ),
                    )
            }
        };

        // --- figures ---
        let busiest_caption = k.busiest_day.as_ref().map(|(_, tokens)| {
            let mut parts = vec![tf(
                lang,
                "{tokens} tokens",
                &[("tokens", &stats::tok(lang, *tokens))],
            )];
            parts.extend(
                k.peak_hour
                    .map(|h| tf(lang, "peak around {h}:00", &[("h", &h.to_string())])),
            );
            parts.join(", ")
        });
        let short_days = |n: u32| tf(lang, "{n} d", &[("n", &n.to_string())]);
        let rows = vec![
            FigRow::new(t(lang, "Tokens"), stats::tok(lang, tk.total())).caption([
                Some(tf(
                    lang,
                    "{input} input, {output} output",
                    &[
                        ("input", &stats::tok(lang, tk.input)),
                        ("output", &stats::tok(lang, tk.output)),
                    ],
                )),
                delta_line(lang, k.tokens_delta, days),
            ]),
            FigRow::new(t(lang, "Sessions"), k.totals.sessions.to_string()).caption([k
                .tokens_per_session
                .map(|n| {
                    tf(
                        lang,
                        "{tokens} tokens / session",
                        &[("tokens", &stats::tok(lang, n))],
                    )
                })]),
            FigRow::new(
                t(lang, "Cache hit rate"),
                k.cache_rate.map_or_else(dash, |r| stats::pct(lang, r)),
            )
            .caption([Some(tf(
                lang,
                "{read} read, {write} written",
                &[
                    ("read", &stats::tok(lang, tk.cache_read)),
                    ("write", &stats::tok(lang, tk.cache_write)),
                ],
            ))]),
            FigRow::new(t(lang, "Monthly projection"), usd(k.monthly_projection))
                .caption([Some(tf(
                    lang,
                    "{eur} per month",
                    &[("eur", &eur(k.monthly_projection))],
                ))])
                .tip(
                    "stats-projection",
                    TipContent::new(
                        tf(
                            lang,
                            "At the pace of the last {n} days",
                            &[("n", &days.to_string())],
                        ),
                        vec![TipRow::new(
                            t(lang, "Cost per active day").to_string(),
                            k.cost_per_active_day.map_or_else(dash, usd),
                        )],
                    ),
                ),
            FigRow::new(
                t(lang, "Active days"),
                format!("{} / {}", k.active_days, k.period_days),
            )
            .caption([Some(tf(
                lang,
                "streak {n}, record {best}",
                &[
                    ("n", &short_days(k.streak)),
                    ("best", &short_days(k.best_streak)),
                ],
            ))])
            .tip(
                "stats-pace",
                TipContent::new(
                    t(lang, "Pace").to_string(),
                    vec![
                        TipRow::new(
                            t(lang, "Tokens per active hour").to_string(),
                            k.tokens_per_active_hour.map_or_else(dash, |n| {
                                tf(lang, "{tokens} / h", &[("tokens", &stats::tok(lang, n))])
                            }),
                        ),
                        TipRow::new(
                            t(lang, "Active time slots").to_string(),
                            k.active_hours.to_string(),
                        ),
                    ],
                ),
            ),
            FigRow::new(
                t(lang, "Busiest day"),
                k.busiest_day
                    .as_ref()
                    .map_or_else(dash, |(date, _)| stats::short_date(lang, date)),
            )
            .caption([busiest_caption]),
        ];
        let cols = if self.narrow {
            1
        } else {
            stats::figure_columns(width)
        };
        let figures = fig_rows(t_, rows.into_iter().map(|f| fig_row(t_, f)).collect(), cols);

        let title = if days == 1 {
            t(lang, "Last 24 hours").to_string()
        } else {
            tf(lang, "Last {n} days", &[("n", &days.to_string())])
        };
        // One card, no inner panel (unlike `section_card`): the title, the comparison, a
        // hairline, the figure rows. The rows bring their own 12 px above and below, so the
        // card's bottom padding is cut by as much.
        div()
            .flex()
            .flex_col()
            .px(px(CARD_PAD))
            .pt(px(CARD_PAD))
            .pb(px(CARD_PAD - FIG_ROW_PAD))
            .rounded(px(SHELL_RADIUS))
            .border_1()
            .border_color(t_.border)
            .bg(t_.card)
            .when(t_.card_shadow, |d| d.shadow_sm())
            .child(
                div()
                    .text_size(px(FONT))
                    .line_height(px(20.))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(t_.foreground)
                    .child(title),
            )
            .child(div().mt(px(16.)).child(comparison))
            .child(
                div()
                    .mt(px(CARD_PAD))
                    .pt(px(CARD_PAD - FIG_ROW_PAD))
                    .border_t_1()
                    .border_color(t_.border)
                    .child(figures),
            )
    }

    /// Paid vs used on one scale: a "Paid" row (the plan price over the period, a quiet bar)
    /// and a "Used" row (the API-equivalent cost of the same providers in EUR, a green bar
    /// when it reaches the plan price, a stronger neutral one below), both bars scaled to the
    /// larger amount and starting at the same edge. Under them, right-aligned, the ×N (the
    /// card's one prominent figure, a hover card details it) and its verdict, then one caption
    /// line: the cost in USD at public API prices, its change, the tokens without a price.
    /// "≥" marks the used amount only (a lower bound); "≈" marks a paid amount that uses list
    /// prices, explained in a hover card on its row.
    fn plan_comparison(&self, r: stats::PlanRatio, k: &Kpis, t_: &Theme, lang: Lang) -> Div {
        let eur = |v: f64| format::money(lang, v, "EUR");
        let pick = |v: (f32, f32)| if self.narrow { v.1 } else { v.0 };
        let (label_w, amount_w, gap) = (pick(CMP_LABEL_W), pick(CMP_AMOUNT_W), pick(CMP_GAP));
        let finite = |v: f64| if v.is_finite() { v.max(0.0) } else { 0.0 };
        let paid = finite(r.plan_eur);
        let used = finite(r.ratio * r.plan_eur);
        let scale = paid.max(used);
        let share = |v: f64| {
            if scale > 0.0 {
                (v / scale).clamp(0.0, 1.0) as f32
            } else {
                0.0
            }
        };
        let pays_off = r.ratio >= 1.0;

        let row = |label: String, amount: String, share: f32, color: Hsla| {
            div()
                .flex()
                .items_center()
                .gap(px(gap))
                .child(
                    div()
                        .flex_none()
                        .w(px(label_w))
                        .text_size(px(DESC))
                        .line_height(px(ROW_LH))
                        .text_color(t_.muted_foreground)
                        .truncate()
                        .child(label),
                )
                .child(
                    div()
                        .flex_none()
                        .w(px(amount_w))
                        .flex()
                        .justify_end()
                        .child(figure(
                            t_,
                            amount,
                            VALUE_PX,
                            ROW_LH,
                            FontWeight::MEDIUM,
                            t_.foreground,
                        )),
                )
                .child(
                    div().flex_1().min_w(px(0.)).h(px(BAR_H)).child(
                        div()
                            .h_full()
                            .w(relative(share))
                            .when(share > 0.0, |d| d.min_w(px(2.)))
                            .rounded(px(BAR_RADIUS))
                            .bg(color),
                    ),
                )
        };
        let paid_amount = if r.list_price {
            format!("{ESTIMATE} {}", eur(paid))
        } else {
            eur(paid)
        };
        let used_amount = if r.lower_bound {
            format!("{LOWER_BOUND} {}", eur(used))
        } else {
            eur(used)
        };
        let paid_row = row(
            t(lang, "Paid").to_string(),
            paid_amount,
            share(paid),
            lerp(t_.card, t_.foreground, if t_.dark { 0.24 } else { 0.16 }),
        );
        let paid_row = if r.list_price {
            HoverTip::new(
                "stats-paid",
                *t_,
                paid_row,
                TipContent::new(
                    t(lang, "Estimated from public list prices").to_string(),
                    vec![
                        TipRow::new(
                            t(lang, "Plans without a price of yours").to_string(),
                            tf(
                                lang,
                                "list price, {date}",
                                &[("date", codenotch_core::config::LIST_PRICES_AS_OF)],
                            ),
                        ),
                        TipRow::new(
                            t(lang, "To leave a plan out").to_string(),
                            t(lang, "enter 0").to_string(),
                        ),
                    ],
                ),
            )
            .into_any_element()
        } else {
            paid_row.into_any_element()
        };
        let used_row = row(
            t(lang, "Used").to_string(),
            used_amount,
            share(used),
            if pays_off {
                t_.success
            } else {
                lerp(t_.card, t_.foreground, if t_.dark { 0.55 } else { 0.45 })
            },
        );

        let ratio_text = stats::ratio_text(lang, r.ratio, false);
        let tip = TipContent::new(
            t(lang, "API-equivalent cost vs plan price").to_string(),
            vec![
                TipRow::new(t(lang, "API-equivalent cost").to_string(), eur(used)),
                TipRow::new(t(lang, "Plan, same period").to_string(), eur(paid)),
                TipRow::new(
                    t(lang, "Above ×1, the plan pays off").to_string(),
                    ratio_text.clone(),
                )
                .strong(),
            ],
        );
        let ratio_lh = (RATIO_PX * 1.2).round();
        let verdict = div()
            .pt(px(baseline_pad(RATIO_PX, ratio_lh, DESC, 18.)))
            .text_size(px(DESC))
            .line_height(px(18.))
            .text_color(t_.muted_foreground)
            .child(
                if pays_off {
                    t(lang, "The plan pays off")
                } else {
                    t(lang, "Below the plan price")
                }
                .to_string(),
            );
        let verdict_row = div()
            .mt(px(8.))
            .flex()
            .flex_wrap()
            .justify_end()
            .items_start()
            .gap_x(px(12.))
            .child(HoverTip::new(
                "stats-plan-ratio",
                *t_,
                figure(
                    t_,
                    ratio_text,
                    RATIO_PX,
                    ratio_lh,
                    FontWeight::SEMIBOLD,
                    if pays_off {
                        t_.analytics_plan_positive
                    } else {
                        t_.foreground
                    },
                ),
                tip,
            ))
            .child(verdict);

        let caption = [
            Some(tf(
                lang,
                "{amount} at public API prices",
                &[("amount", &format::money(lang, r.api_usd, "USD"))],
            )),
            delta_line(lang, k.cost_delta, k.period_days),
            unpriced_line(lang, k.totals.unpriced_tokens),
        ]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join(" · ");

        div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .child(paid_row)
            .child(used_row)
            .child(verdict_row)
            .child(
                div()
                    .text_right()
                    .text_size(px(CAPTION))
                    .line_height(px(16.))
                    .text_color(t_.muted_foreground)
                    .child(caption),
            )
    }

    /// "Évolution" (shadcn `ChartAreaInteractive`): title + description, the metric as a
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
            .width_hint(width - SHELL_INSET - 2.0 * CARD_PAD - 2.0);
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
    let avail = width - SHELL_INSET - 2.0 * CARD_PAD - 2.0 - ROW_LABEL_W;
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
    let usd = move |v: f64| format::money(lang, v, "USD");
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
    let avail = card_w - SHELL_INSET - 2.0 * CARD_PAD - 2.0 - ROW_LABEL_W;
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
