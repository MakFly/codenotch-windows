//! The System page: five resource cards (CPU, memory and GPU, then disk and network), the AI agents with
//! everything they started, the busiest apps and the listening ports, with "End" behind the
//! window's confirmation dialog. The page's state and every rule are in `system.rs`.
//!
//! Sampling: one task on the view ([`SettingsView::start_monitor`]), started when the page is
//! shown and dropped when it is left or the window closes. Each second it samples the PC on the
//! background executor, updates the state and repaints once. While the window is minimised it
//! samples nothing and closes the session; on its return a new session starts, so rates begin
//! again from a placeholder (no false spike) and the graphs show a gap.
//!
//! Program icons: the app and port rows show each program's own icon, read from its executable
//! by the source on the background executor, a batch at a time, once per program, only for
//! the rows listed (see `IconCache` in `system.rs`). The textures are released when a program
//! stops, when the scale factor changes and when the page is left.
//!
//! Nothing read here is logged, saved or sent: names, paths and ports only reach the screen.

use crate::i18n::{t, tf};
use crate::system::{self, EndRequest, History, IconState, PortRow, SortBy, SystemState, HISTORY};
use crate::view::SettingsView;
use crate::widgets::{
    caption, eid, fill_rest, glyph, icon as lucide, mark_avatar, mark_for, note, section_title,
    surface, tabular, Btn, BtnKind, Segmented, CAPTION, CARD_RADIUS, DESC, FONT, ROW_PAD_X,
    SECTION_GAP,
};
use crate::Page;
use codenotch_core::format::{DASH, ELLIPSIS};
use codenotch_core::monitor::{
    agent_name, may_end, AgentTree, AppGroup, GpuEngine, GroupKey, IconPixels, MonitorSession,
    Process, ProcessKey, Reading, Sample,
};
use codenotch_core::Lang;
use codenotch_ui_kit::metrics::SETTINGS_STATS_MAX_W;
use codenotch_ui_kit::sparkline::scale_max;
use codenotch_ui_kit::theme::{lerp, Resource};
use codenotch_ui_kit::{ring, sparkline_framed, RingSpec, SparkFrame, SparkSeries, Theme};
use gpui::prelude::FluentBuilder;
use gpui::{
    div, img, px, relative, AnyElement, Context, Div, FontWeight, Hsla, IntoElement, ParentElement,
    RenderImage, Styled, Task, Window,
};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

/// One sample a second.
const TICK: Duration = Duration::from_secs(1);
/// Resource cards: the gap between them, the padding above and beside their text (none under
/// it: the graph reaches the card's edges), the gauge.
const CARD_GAP: f32 = 12.0;
const CARD_PAD: f32 = 16.0;
const GAUGE: f32 = 48.0;
const GAUGE_STROKE: f32 = 5.0;
/// Header line (dot and label, 13 px muted), big value (28 px semibold on a 36 px line), two
/// detail lines (13 px on 18 px lines), the graph (56 px), and the space between them. The
/// height follows, the same for every card and every state.
const LABEL_PX: f32 = 13.0;
const LABEL_H: f32 = 18.0;
const DOT: f32 = 8.0;
const VALUE_PX: f32 = 28.0;
const VALUE_H: f32 = 36.0;
const DETAIL_PX: f32 = 13.0;
const DETAIL_H: f32 = 18.0;
const VALUE_GAP: f32 = 4.0;
const DETAILS_GAP: f32 = 10.0;
const LINE_GAP: f32 = 2.0;
const GRAPH_GAP: f32 = 12.0;
const GRAPH_H: f32 = 56.0;
/// Hairlines across the graph: at a third and two thirds of its scale.
const GRID_LINES: usize = 2;
/// Space between the text and the gauge, and between the parts of a "Most" line.
const GAUGE_GAP: f32 = 12.0;
const PART_GAP: f32 = 6.0;
/// The network's two figures: number size (they share one card), the arrow and unit beside
/// it, the space between the two columns.
const NET_VALUE_PX: f32 = 24.0;
const UNIT_PX: f32 = 14.0;
const NET_COL_GAP: f32 = 16.0;
/// The space between a big percentage and its "%" in French.
const PERCENT_GAP_FR: f32 = 3.0;
/// Opacity of the dashed line over the part of a graph not measured yet.
const LEAD_IN_OPACITY: f32 = 0.25;
/// gpui centres glyphs in their line box: a run `d` px smaller sits `BASELINE_K * d` px too
/// high on the same line (as in `pages_stats.rs`).
const BASELINE_K: f32 = 0.41;
pub(crate) const CARD_H: f32 = 2.0
    + CARD_PAD
    + LABEL_H
    + VALUE_GAP
    + VALUE_H
    + DETAILS_GAP
    + 2.0 * DETAIL_H
    + LINE_GAP
    + GRAPH_GAP
    + GRAPH_H;
/// Under this content width the cards go two, two and one; from it, three then two.
const CARDS_NARROW_W: f32 = 560.0;
/// The narrowest content the window gives: 800 px minus the sidebar expanded over a narrow
/// window (224 px) and the narrow side padding (2 × 24 px).
#[cfg(test)]
const MIN_CONTENT_W: f32 = 528.0;
/// The network graph's scale never drops under 64 KB/s (a quiet line stays low).
const NET_FLOOR: f32 = 64.0 * 1024.0;
/// Table rows: height of a row and of a process under it; columns.
const ROW_H: f32 = 44.0;
const SUB_ROW_H: f32 = 32.0;
const COL_GAP: f32 = 8.0;
const EXPANDER_W: f32 = 28.0;
const COUNT_W: f32 = 72.0;
const CPU_W: f32 = 72.0;
const MEM_W: f32 = 88.0;
/// Room for "End" / "Terminer" (the widest) with [`ACTION_GAP`] before it.
const ACTION_W: f32 = 100.0;
/// The space between the last figure and the End button.
#[cfg(test)]
const ACTION_GAP: f32 = 16.0;
const BAR_W: f32 = 72.0;
const INDENT: f32 = 16.0;
const PORT_W: f32 = 64.0;
const PORT_ROW_H: f32 = 52.0;
/// A program's icon in the app and port rows (a fixed slot, so names never move when it
/// arrives), and the size of the neutral fallback drawn in it.
const ICON: f32 = 20.0;
const FALLBACK_ICON: f32 = 18.0;
/// Search fields' width.
const SEARCH_W: f32 = 200.0;

/// The cards in rows, in reading order, each with its width: CPU, memory and GPU, then disk and
/// network; under [`CARDS_NARROW_W`], CPU and memory, GPU and disk, then network across. Each
/// row fills `width` exactly (the cards share it, [`CARD_GAP`] apart), so no row leaves a hole.
pub(crate) fn card_rows(width: f32) -> Vec<Vec<(Resource, f32)>> {
    use Resource::*;
    let rows: &[&[Resource]] = if width >= CARDS_NARROW_W {
        &[&[Cpu, Memory, Gpu], &[Disk, Network]]
    } else {
        &[&[Cpu, Memory], &[Gpu, Disk], &[Network]]
    };
    rows.iter()
        .map(|row| {
            let n = row.len() as f32;
            let w = (width - CARD_GAP * (n - 1.0)) / n;
            row.iter().map(|r| (*r, w)).collect()
        })
        .collect()
}

/// Width of a card's text: the card less its outline and side padding.
fn card_room(card_w: f32) -> f32 {
    card_w - 2.0 - 2.0 * CARD_PAD
}

/// Advance of a character in em, after Inter's widths and on the wide side: gpui cannot
/// measure text without a window, so the cards pick their wording with this estimate.
fn char_em(c: char) -> f32 {
    match c {
        '0'..='9' => 0.62,
        ' ' => 0.28,
        'i' | 'l' | 'j' | 'í' | 'ï' | 'î' | '\'' | '’' | '|' | '!' => 0.26,
        '.' | ',' | ':' | ';' | '·' => 0.3,
        'f' | 't' | 'r' | 'I' => 0.38,
        '/' | '\\' | '(' | ')' | '-' => 0.42,
        'm' | 'w' => 0.86,
        'M' | 'W' => 0.95,
        'œ' | 'æ' => 0.9,
        '%' => 0.82,
        '…' => 0.9,
        '↓' | '↑' => 0.7,
        c if c.is_uppercase() => 0.7,
        _ => 0.58,
    }
}

/// Estimated width of `text` at `size` px.
pub(crate) fn text_w(text: &str, size: f32) -> f32 {
    text.chars().map(char_em).sum::<f32>() * size
}

/// Index of the first wording whose `references` fits `room` at the detail size, else the
/// last one. A reference is the wording with the widest plausible value in it (9999
/// processes, the longest engine name), never the current one: the choice depends on the card's
/// width and the language only, so it does not change from one second to the next.
fn pick_index(references: &[String], room: f32) -> usize {
    let last = references.len().saturating_sub(1);
    references
        .iter()
        .position(|v| text_w(v, DETAIL_PX) <= room)
        .unwrap_or(last)
}

/// The first of these fixed wordings that fits `room`, else the last one.
fn pick(mut variants: Vec<String>, room: f32) -> String {
    let i = pick_index(&variants, room);
    if variants.is_empty() {
        String::new()
    } else {
        variants.swap_remove(i)
    }
}

fn group_id(key: &GroupKey) -> String {
    match key {
        GroupKey::Path(p) => format!("p:{p}"),
        GroupKey::Name(n) => format!("n:{n}"),
    }
}

fn process_id(key: ProcessKey) -> String {
    format!("{}:{}", key.pid, key.started)
}

impl SettingsView {
    // -----------------------------------------------------------------------------------------
    // Sampling
    // -----------------------------------------------------------------------------------------

    /// Start sampling (the page became visible). Without a source set by the app, the page
    /// says "Not available" and nothing runs.
    pub(crate) fn start_monitor(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.monitor_task.is_some() {
            return;
        }
        let Some(source) = cx.try_global::<crate::Monitor>().map(|m| m.0.clone()) else {
            self.system.unavailable = true;
            // A finished task: the page does not try again every frame.
            self.monitor_task = Some(Task::ready(()));
            return;
        };
        self.system.unavailable = false;
        let own = std::process::id();
        self.monitor_task = Some(cx.spawn_in(window, async move |this, cx| {
            let mut session: Option<Box<dyn MonitorSession>> = None;
            let mut paused = false;
            let mut logged = false;
            loop {
                match cx.update(|window, _| codenotch_ui_kit::window::is_minimized(window)) {
                    Err(_) => break, // the window is gone
                    Ok(true) => {
                        // Minimised: nothing sampled, the session (and its counters) closed.
                        paused |= session.take().is_some();
                        cx.background_executor().timer(TICK).await;
                        continue;
                    }
                    Ok(false) => {}
                }
                let current = session.take();
                let source = source.clone();
                let (open, result) = cx
                    .background_executor()
                    .spawn(async move {
                        let mut s = current.unwrap_or_else(|| source.open());
                        let r = s.sample();
                        (s, r)
                    })
                    .await;
                let sample = match result {
                    Ok(s) => {
                        session = Some(open);
                        Some(s)
                    }
                    Err(e) => {
                        // Retried each second with a new session; said once per visit.
                        if !logged {
                            logged = true;
                            log::warn!("monitor: sample failed: {e}");
                        }
                        None
                    }
                };
                let gap = std::mem::take(&mut paused);
                let alive = this
                    .update(cx, |this, cx| this.on_monitor_sample(sample, gap, own, cx))
                    .is_ok();
                if !alive {
                    break;
                }
                cx.background_executor().timer(TICK).await;
            }
        }));
    }

    /// Stop sampling (the page was left): the task is dropped, the dialog closes, the state
    /// goes (the sort order stays).
    pub(crate) fn stop_monitor(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.monitor_task = None;
        // The icon batch stops with the page; its textures are released.
        self.icon_task = None;
        for image in self.system.icons.clear() {
            cx.drop_image(image, Some(window));
        }
        if self.system.confirm.is_some() {
            self.cancel_remove(window, cx);
        }
        let sort = self.system.sort;
        let ending = self.system.ending;
        self.system = SystemState {
            sort,
            ending,
            ..Default::default()
        };
    }

    fn on_monitor_sample(
        &mut self,
        sample: Option<Sample>,
        resumed: bool,
        own: u32,
        cx: &mut Context<Self>,
    ) {
        if self.page != Page::System {
            return;
        }
        if resumed {
            self.system.gap();
        }
        match sample {
            Some(s) => {
                // Icons of programs that stopped: their textures go too.
                for image in self.system.update(s, own) {
                    cx.drop_image(image, None);
                }
            }
            None => self.system.fail(),
        }
        // One repaint per sample.
        cx.notify();
    }

    // -----------------------------------------------------------------------------------------
    // Ending processes
    // -----------------------------------------------------------------------------------------

    /// Ask before ending (focus on Cancel). `request` was frozen from the row clicked.
    pub(crate) fn open_end_confirm(
        &mut self,
        request: Option<EndRequest>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(request) = request else { return };
        if self.system.ending || self.system.confirm.is_some() || self.page != Page::System {
            return;
        }
        self.confirm_remove = None;
        self.confirm_remove_machine = None;
        self.system.confirm = Some(request);
        window.focus(&self.confirm_cancel);
        cx.notify();
    }

    /// End what the dialog listed, off the UI thread, then say how it went. Called once per
    /// dialog (the request was taken out of the state, so a second Enter does nothing).
    pub(crate) fn confirm_end_now(
        &mut self,
        request: EndRequest,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        window.focus(&self.root_focus);
        cx.notify();
        if self.system.ending {
            return;
        }
        let Some(source) = cx.try_global::<crate::Monitor>().map(|m| m.0.clone()) else {
            return;
        };
        self.system.ending = true;
        cx.spawn(async move |this, cx| {
            let targets = request.targets.clone();
            let results = cx
                .background_executor()
                .spawn(async move { source.end(&targets) })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.system.ending = false;
                let (ok, text) = system::end_summary(this.lang(), &request.name, &results);
                if ok {
                    this.toast_success(text, cx);
                } else {
                    this.toast_error(text, cx);
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// The "End" button of a row. `request` runs on click, against the rows as they are then.
    fn end_button(
        &self,
        id: gpui::ElementId,
        t_: &Theme,
        lang: Lang,
        cx: &Context<Self>,
        request: impl Fn(&SystemState) -> Option<EndRequest> + 'static,
    ) -> AnyElement {
        Btn::new(id, t(lang, "End").to_string(), *t_)
            .small()
            .kind(BtnKind::Destructive)
            .disabled(self.system.ending)
            .on_click(self.on_view(cx, move |this, window, cx| {
                let req = request(&this.system);
                this.open_end_confirm(req, window, cx);
            }))
            .into_any_element()
    }

    // -----------------------------------------------------------------------------------------
    // Page
    // -----------------------------------------------------------------------------------------

    pub(crate) fn page_system(
        &mut self,
        t_: &Theme,
        lang: Lang,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let width = self.content_width(window, SETTINGS_STATS_MAX_W);
        let mut page = div().flex().flex_col();
        if self.system.unavailable {
            return page.child(caption(
                t_,
                t(
                    lang,
                    "Not available: CodeNotch cannot read this PC's activity here.",
                )
                .to_string(),
            ));
        }
        if self.system.failed {
            page = page.child(
                note(
                    t_.destructive,
                    t(lang, "The PC could not be read. Trying again every second.").to_string(),
                )
                .pb(px(10.)),
            );
        }
        // Icons at the window's device size (a new scale drops them); the rows listed ask for
        // theirs.
        let size = (ICON * window.scale_factor()).round().max(1.0) as u32;
        if self.system.icons.size() != size {
            self.icon_task = None;
            for image in self.system.icons.set_size(size) {
                cx.drop_image(image, Some(window));
            }
        }
        self.request_icons(cx);
        page.child(self.resource_cards(t_, lang, width))
            .child(self.agents_section(t_, lang, width, cx))
            .child(self.apps_section(t_, lang, cx))
            .child(self.ports_section(t_, lang, width, cx))
    }

    // -----------------------------------------------------------------------------------------
    // Icons
    // -----------------------------------------------------------------------------------------

    /// The programs of the rows listed now: the busiest apps shown, then the ports' owners.
    fn listed_programs(&self, cx: &gpui::App) -> Vec<GroupKey> {
        let query = self.inputs.app_search.read(cx).value().to_string();
        let (apps, _) = self.system.visible_apps(&query);
        let mut keys: Vec<GroupKey> = apps.iter().map(|g| g.key.clone()).collect();
        if let Some(sample) = self.system.sample.as_ref() {
            let ports = self.inputs.port_search.read(cx).value().to_string();
            if let Some(rows) = system::port_rows(sample, &ports, std::process::id()) {
                keys.extend(
                    rows.iter()
                        .filter_map(|r| r.key)
                        .filter_map(|k| self.system.group_of(k))
                        .map(|g| g.key.clone()),
                );
            }
        }
        keys
    }

    /// Read the icons the listed rows still lack: one batch at a time on the background
    /// executor, one repaint when it is done. Nothing runs while a batch does.
    fn request_icons(&mut self, cx: &mut Context<Self>) {
        if self.icon_task.is_some() || self.system.sample.is_none() {
            return;
        }
        let Some(source) = cx.try_global::<crate::Monitor>().map(|m| m.0.clone()) else {
            return;
        };
        let keys = self.listed_programs(cx);
        let batch = self.system.icons.start(&keys);
        if batch.is_empty() {
            return;
        }
        let jobs: Vec<(GroupKey, Option<PathBuf>)> = batch
            .into_iter()
            .map(|k| {
                let path = self
                    .system
                    .groups
                    .iter()
                    .find(|g| g.key == k)
                    .and_then(|g| g.path.clone());
                (k, path)
            })
            .collect();
        let size = self.system.icons.size();
        let generation = self.system.icons.generation();
        self.icon_task = Some(cx.spawn(async move |this, cx| {
            let results = cx
                .background_executor()
                .spawn(async move {
                    jobs.into_iter()
                        .map(|(key, path)| {
                            let image = path
                                .and_then(|p| source.icon(&p, size))
                                .and_then(render_image);
                            (key, image)
                        })
                        .collect::<Vec<_>>()
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.icon_task = None;
                for image in this.system.icons.finish(generation, results) {
                    cx.drop_image(image, None);
                }
                cx.notify();
            });
        }));
    }

    /// The icon slot of a program's row: its icon, nothing while it loads, the neutral
    /// fallback when it has none (or no program is known, as a port owned by a PID alone).
    fn icon_slot(&self, t_: &Theme, key: Option<&GroupKey>) -> Div {
        let slot = div()
            .size(px(ICON))
            .flex_none()
            .flex()
            .items_center()
            .justify_center();
        let state = key.and_then(|k| self.system.icons.get(k));
        match (state, key) {
            (Some(IconState::Ready(image)), _) => slot.child(img(image.clone()).size(px(ICON))),
            (Some(IconState::Loading), _) | (None, Some(GroupKey::Path(_))) => slot,
            _ => slot.child(lucide(glyph::APP, FALLBACK_ICON, t_.muted_foreground)),
        }
    }

    // -----------------------------------------------------------------------------------------
    // Cards
    // -----------------------------------------------------------------------------------------

    /// The five cards in rows that each fill the content width (see [`card_rows`]); every card
    /// is as tall, whatever its state.
    fn resource_cards(&self, t_: &Theme, lang: Lang, width: f32) -> Div {
        div()
            .flex()
            .flex_col()
            .gap(px(CARD_GAP))
            .children(card_rows(width).into_iter().map(|row| {
                div()
                    .flex()
                    .gap(px(CARD_GAP))
                    .children(row.into_iter().map(|(r, w)| {
                        let room = card_room(w);
                        let card = if r == Resource::Network {
                            self.network_card(t_, lang)
                        } else {
                            self.percent_card(t_, lang, r, room)
                        };
                        // The row shares its width out; `w` only picks the wording.
                        card.flex_1().flex_basis(px(0.)).min_w(px(0.))
                    }))
            }))
    }

    /// CPU, memory, GPU or disk: header, big percentage and the gauge, two detail lines, the
    /// last minute's graph. `room` is the width of its text.
    fn percent_card(&self, t_: &Theme, lang: Lang, r: Resource, room: f32) -> Div {
        let st = &self.system;
        let s = st.sample.as_ref();
        let (value, history) = match r {
            Resource::Cpu => (s.map_or(Reading::Pending, |s| s.cpu), &st.cpu),
            Resource::Memory => (
                s.map_or(Reading::Pending, |s| s.memory.map(|m| m.percent())),
                &st.memory,
            ),
            Resource::Gpu => (
                s.map_or(Reading::Pending, |s| s.gpu.clone().map(|g| g.percent)),
                &st.gpu,
            ),
            _ => (
                s.map_or(Reading::Pending, |s| s.disk.map(|d| d.busy)),
                &st.disk,
            ),
        };
        let (big, muted, lines) = card_text(
            lang,
            value.map(system::percent_number),
            self.card_lines(lang, r, room),
            room,
        );
        let color = t_.resource_color(r);
        let fraction = value.value().map_or(0.0, |v| (v / 100.0).clamp(0.0, 1.0));
        let track = lerp(t_.card, color, 0.2);
        let top = div()
            .h(px(LABEL_H + VALUE_GAP + VALUE_H))
            .flex()
            .items_center()
            .gap(px(GAUGE_GAP))
            .child(
                fill_rest(div().flex().flex_col())
                    .child(card_header(
                        t_,
                        color,
                        t(lang, resource_label(r)).to_string(),
                    ))
                    .child(big_value(t_, lang, big, muted, (!muted).then_some("%"))),
            )
            .child(ring(RingSpec::new(
                GAUGE,
                GAUGE_STROKE,
                fraction,
                track,
                color,
            )));
        let series = vec![SparkSeries {
            values: history.values(),
            color,
            fill: true,
        }];
        card_frame(
            t_,
            div()
                .flex()
                .flex_col()
                .child(top)
                .child(detail_lines(t_, lines)),
            card_graph(t_, series, 100.0),
        )
    }

    /// The two detail lines of a percentage card once it has a value, worded for `room`.
    fn card_lines(&self, lang: Lang, r: Resource, room: f32) -> [Line; 2] {
        let st = &self.system;
        let blank = || [Line::Text(String::new()), Line::Text(String::new())];
        let Some(s) = st.sample.as_ref() else {
            return blank();
        };
        match r {
            Resource::Cpu => {
                let n = s.processes.len().to_string();
                let count = tf(lang, "{n} processes", &[("n", &n)]);
                let first = match s.logical_processors {
                    Some(c) => {
                        let c = c.to_string();
                        let full = |n: &str| {
                            tf(
                                lang,
                                "{n} processes · {c} logical processors",
                                &[("n", n), ("c", &c)],
                            )
                        };
                        // Worded for 9999 processes, whatever runs now.
                        if pick_index(&[full("9999"), String::new()], room) == 0 {
                            full(&n)
                        } else {
                            count
                        }
                    }
                    None => count,
                };
                let top = system::top_cpu(&st.groups)
                    .map(|g| (g.name.clone(), system::cpu_text(lang, g.cpu)));
                [Line::Text(first), top_line(lang, top, room)]
            }
            Resource::Memory => {
                let first = s
                    .memory
                    .value()
                    .map(|m| {
                        tf(
                            lang,
                            "{used} of {total}",
                            &[
                                ("used", &system::bytes_text(lang, m.used)),
                                ("total", &system::bytes_text(lang, m.total)),
                            ],
                        )
                    })
                    .unwrap_or_default();
                let top = system::top_memory(&st.groups)
                    .map(|g| (g.name.clone(), system::bytes_text(lang, g.memory)));
                [Line::Text(first), top_line(lang, top, room)]
            }
            Resource::Gpu => {
                let Some(g) = s.gpu.value() else {
                    return blank();
                };
                let top = system::top_gpu(s, &st.groups).map(|(name, pid, v)| {
                    let name = match name {
                        Some(n) => n.to_string(),
                        None => tf(lang, "PID {pid}", &[("pid", &pid.to_string())]),
                    };
                    (name, system::cpu_text(lang, Some(v)))
                });
                let first = if g.percent < 0.5 && top.is_none() {
                    t(lang, "All engines idle").to_string()
                } else {
                    let wordings = |engine: &str| {
                        [
                            tf(lang, "Busiest engine: {engine}", &[("engine", engine)]),
                            tf(lang, "Engine: {engine}", &[("engine", engine)]),
                            engine.to_string(),
                        ]
                    };
                    // Worded for the longest known engine name, whichever is busiest now.
                    let i = pick_index(&wordings(&widest_engine_name(lang)), room);
                    wordings(&engine_name(lang, &g.engine))
                        .into_iter()
                        .nth(i)
                        .unwrap_or_default()
                };
                [Line::Text(first), top_line(lang, top, room)]
            }
            Resource::Disk => match s.disk.value() {
                Some(d) => [
                    Line::Text(tf(
                        lang,
                        "Read {rate}",
                        &[("rate", &system::rate_text(lang, d.read))],
                    )),
                    Line::Text(tf(
                        lang,
                        "Write {rate}",
                        &[("rate", &system::rate_text(lang, d.write))],
                    )),
                ],
                None => blank(),
            },
            Resource::Network => blank(),
        }
    }

    /// Network: no gauge; what it receives and what it sends as two equal figures, each with
    /// its arrow in its line's colour, its caption and its peak of the last minute; both lines
    /// in the graph.
    fn network_card(&self, t_: &Theme, lang: Lang) -> Div {
        let st = &self.system;
        let net = st.sample.as_ref().map_or(Reading::Pending, |s| s.network);
        let down = t_.resource_color(Resource::Network);
        let up = t_.network_sent_color();
        let peak = |h: &History| match h.peak() {
            Some(p) => tf(
                lang,
                "Peak {rate}",
                &[("rate", &system::rate_text(lang, p.max(0.0) as u64))],
            ),
            None => DASH.to_string(),
        };
        let rate = |bytes: u64| {
            let (number, unit) = system::bytes_parts(lang, bytes);
            (number, format!("{unit}/s"))
        };
        // The figures, then the line under the captions: a peak under each figure, or one
        // line across the card while there is no figure.
        let (received, sent, last) = match net {
            Reading::Value(n) => (
                Some(rate(n.received)),
                Some(rate(n.sent)),
                NetLast::Peaks(peak(&st.net_down), peak(&st.net_up)),
            ),
            Reading::Pending => (
                None,
                None,
                NetLast::Across(t(lang, "Measuring…").to_string()),
            ),
            Reading::Unavailable => (
                None,
                None,
                NetLast::Across(t(lang, "Not available").to_string()),
            ),
        };
        let placeholder = if net.is_unavailable() { DASH } else { ELLIPSIS };
        let column = |arrow: &'static str,
                      color: Hsla,
                      figure: Option<(String, String)>,
                      caption: String| {
            let shift = (BASELINE_K * (NET_VALUE_PX - UNIT_PX)).round();
            let small = |text: String, color: Hsla| {
                div()
                    .flex_none()
                    .relative()
                    .top(px(shift))
                    .text_size(px(UNIT_PX))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(color)
                    .child(text)
            };
            let number = |text: String, color: Hsla| {
                div()
                    .flex_none()
                    .font(tabular(t_))
                    .text_size(px(NET_VALUE_PX))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(color)
                    .child(text)
            };
            let row = div()
                .mt(px(VALUE_GAP))
                .h(px(VALUE_H))
                .flex()
                .items_start()
                .gap(px(4.))
                .whitespace_nowrap()
                .overflow_hidden()
                .line_height(px(VALUE_H))
                .child(small(arrow.to_string(), color));
            let row = match figure {
                Some((n, unit)) => row
                    .child(number(n, t_.foreground))
                    .child(small(unit, t_.foreground)),
                None => row.child(number(placeholder.to_string(), t_.muted_foreground)),
            };
            div()
                .flex_1()
                .flex_basis(px(0.))
                .min_w(px(0.))
                .flex()
                .flex_col()
                .child(row)
                .child(
                    div()
                        .mt(px(DETAILS_GAP))
                        .child(detail_line(t_, Line::Text(caption))),
                )
        };
        let last = match last {
            NetLast::Peaks(a, b) => div()
                .flex()
                .gap(px(NET_COL_GAP))
                .child(
                    div()
                        .flex_1()
                        .flex_basis(px(0.))
                        .min_w(px(0.))
                        .child(detail_line(t_, Line::Text(a))),
                )
                .child(
                    div()
                        .flex_1()
                        .flex_basis(px(0.))
                        .min_w(px(0.))
                        .child(detail_line(t_, Line::Text(b))),
                ),
            NetLast::Across(text) => detail_line(t_, Line::Text(text)),
        };
        let series = vec![
            SparkSeries {
                values: st.net_down.values(),
                color: down,
                fill: true,
            },
            SparkSeries {
                values: st.net_up.values(),
                color: up,
                fill: false,
            },
        ];
        let max = scale_max(&series, None, NET_FLOOR);
        let body = div()
            .flex()
            .flex_col()
            .child(card_header(t_, down, t(lang, "Network").to_string()))
            .child(
                div()
                    .flex()
                    .gap(px(NET_COL_GAP))
                    .child(column("↓", down, received, t(lang, "Received").to_string()))
                    .child(column("↑", up, sent, t(lang, "Sent").to_string())),
            )
            .child(div().mt(px(LINE_GAP)).child(last));
        card_frame(t_, body, card_graph(t_, series, max))
    }

    // -----------------------------------------------------------------------------------------
    // AI agents
    // -----------------------------------------------------------------------------------------

    fn agents_section(&self, t_: &Theme, lang: Lang, width: f32, cx: &mut Context<Self>) -> Div {
        let title = section_title(
            t_,
            t(lang, "AI agents").to_string(),
            Some(t(lang, "Each agent with every process it started.").into()),
            None,
        );
        let body = if self.system.sample.is_none() {
            caption(t_, t(lang, "Measuring…").to_string()).pb(px(10.))
        } else if self.system.agents.is_empty() {
            caption(t_, t(lang, "No AI agent is running.").to_string()).pb(px(10.))
        } else {
            let by_key = self.process_map();
            let busiest = self
                .system
                .agents
                .iter()
                .filter_map(|a| a.cpu)
                .fold(1.0f32, f32::max);
            let show_bar = width >= 640.0;
            let mut rows: Vec<AnyElement> = vec![table_header(t_, lang, true, show_bar, false)];
            for tree in &self.system.agents {
                rows.push(self.agent_row(t_, lang, tree, busiest, show_bar, cx));
                if self.system.expanded_agents.contains(&tree.provider) {
                    for m in &tree.members {
                        if let Some(p) = by_key.get(&m.key) {
                            rows.push(process_row(t_, lang, p, m.depth, None, false, show_bar));
                        }
                    }
                }
            }
            surface(t_).child(divided(t_, rows))
        };
        div().mt(px(SECTION_GAP)).child(title).child(body)
    }

    fn agent_row(
        &self,
        t_: &Theme,
        lang: Lang,
        tree: &AgentTree,
        busiest: f32,
        show_bar: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let kind = tree.provider.clone();
        let open = self.system.expanded_agents.contains(&kind);
        let expander = expander(
            eid("agent-exp", kind.id()),
            open,
            t_,
            lang,
            self.on_view(cx, move |this, _, cx| {
                this.system.toggle_agent(&kind);
                cx.notify();
            }),
        );
        let mark = mark_avatar(
            t_,
            tree.provider.glyph_letters(),
            mark_for(&tree.provider, cx),
            false,
        );
        let mut name = div()
            .flex()
            .items_center()
            .gap(px(8.))
            .min_w(px(0.))
            .child(mark)
            .child(
                div()
                    .min_w(px(0.))
                    .truncate()
                    .font_weight(FontWeight::MEDIUM)
                    .child(agent_name(&tree.provider).to_string()),
            );
        if tree.instances > 1 {
            name = name.child(
                div()
                    .flex_none()
                    .text_size(px(DESC))
                    .text_color(t_.muted_foreground)
                    .child(tf(
                        lang,
                        "{n} running",
                        &[("n", &tree.instances.to_string())],
                    )),
            );
        }
        let share = tree.cpu.map_or(0.0, |c| (c / busiest).clamp(0.0, 1.0));
        row(ROW_H)
            .child(expander)
            .child(fill_rest(div()).child(name))
            .when(show_bar, |d| d.child(bar(t_, share)))
            .child(num(t_, COUNT_W, tree.members.len().to_string()))
            .child(num(t_, CPU_W, system::cpu_text(lang, tree.cpu)))
            .child(num(t_, MEM_W, system::bytes_text(lang, tree.memory)))
            .into_any_element()
    }

    fn process_map(&self) -> HashMap<ProcessKey, &Process> {
        self.system
            .sample
            .as_ref()
            .map(|s| s.processes.iter().map(|p| (p.key, p)).collect())
            .unwrap_or_default()
    }

    // -----------------------------------------------------------------------------------------
    // Busiest apps
    // -----------------------------------------------------------------------------------------

    fn apps_section(&self, t_: &Theme, lang: Lang, cx: &mut Context<Self>) -> Div {
        let query = self.inputs.app_search.read(cx).value().to_string();
        let sort = Segmented::new(
            "system-sort",
            [t(lang, "CPU").to_string(), t(lang, "Memory").to_string()],
            Some(match self.system.sort {
                SortBy::Cpu => 0,
                SortBy::Memory => 1,
            }),
            *t_,
        )
        .small()
        .on_change(self.on_view_index(cx, |this, i| {
            this.system.sort = if i == 1 { SortBy::Memory } else { SortBy::Cpu };
        }));
        let actions = div()
            .flex()
            .items_center()
            .gap(px(8.))
            .child(self.text_box(&self.inputs.app_search, SEARCH_W, t_))
            .child(sort);
        let title = section_title(
            t_,
            t(lang, "Busiest apps").to_string(),
            Some(t(lang, "Processes grouped by program.").into()),
            Some(actions.into_any_element()),
        );
        let body = if self.system.sample.is_none() {
            caption(t_, t(lang, "Measuring…").to_string()).pb(px(10.))
        } else {
            let (apps, hidden) = self.system.visible_apps(&query);
            if apps.is_empty() {
                caption(
                    t_,
                    tf(lang, "No app matches “{q}”.", &[("q", query.trim())]),
                )
                .pb(px(10.))
            } else {
                let by_key = self.process_map();
                let own = std::process::id();
                let mut rows: Vec<AnyElement> = vec![table_header(t_, lang, false, false, true)];
                for g in apps {
                    rows.push(self.app_row(t_, lang, g, cx));
                    if g.processes.len() > 1 && self.system.expanded_apps.contains(&g.key) {
                        for key in &g.processes {
                            let Some(p) = by_key.get(key) else { continue };
                            let end = may_end(p, own).then(|| {
                                let key = *key;
                                self.end_button(
                                    eid("end-proc", process_id(key)),
                                    t_,
                                    lang,
                                    cx,
                                    move |s| s.end_process(key, own),
                                )
                            });
                            rows.push(process_row(t_, lang, p, 1, end, true, false));
                        }
                    }
                }
                let mut list = surface(t_).child(divided(t_, rows));
                if hidden > 0 || self.system.show_all {
                    let more = self.system.show_all;
                    let label = if more {
                        t(lang, "Show fewer").to_string()
                    } else {
                        tf(lang, "Show all ({n} more)", &[("n", &hidden.to_string())])
                    };
                    list = list.child(
                        div()
                            .border_t_1()
                            .border_color(t_.border)
                            .px(px(ROW_PAD_X - 4.))
                            .py(px(6.))
                            .flex()
                            .child(
                                Btn::new("system-show-all", label, *t_)
                                    .kind(BtnKind::Ghost)
                                    .small()
                                    .on_click(self.on_view(cx, move |this, _, cx| {
                                        this.system.show_all = !more;
                                        cx.notify();
                                    })),
                            ),
                    );
                }
                list
            }
        };
        div().mt(px(SECTION_GAP)).child(title).child(body)
    }

    fn app_row(&self, t_: &Theme, lang: Lang, g: &AppGroup, cx: &mut Context<Self>) -> AnyElement {
        let gid = group_id(&g.key);
        let expandable = g.processes.len() > 1;
        let open = self.system.expanded_apps.contains(&g.key);
        let lead = if expandable {
            let key = g.key.clone();
            expander(
                eid("app-exp", &gid),
                open,
                t_,
                lang,
                self.on_view(cx, move |this, _, cx| {
                    this.system.toggle_app(&key);
                    cx.notify();
                }),
            )
        } else {
            div().w(px(EXPANDER_W)).flex_none().into_any_element()
        };
        let hint = self.system.hints.get(&g.key).cloned();
        let name = div()
            .flex()
            .items_baseline()
            .gap(px(8.))
            .min_w(px(0.))
            .overflow_hidden()
            .whitespace_nowrap()
            .child(
                div()
                    .flex_none()
                    .font_weight(FontWeight::MEDIUM)
                    .child(g.name.clone()),
            )
            .when_some(hint, |d, h| {
                d.child(
                    div()
                        .min_w(px(0.))
                        .truncate()
                        .text_size(px(DESC))
                        .text_color(t_.muted_foreground)
                        .child(h),
                )
            });
        let action = if g.can_end {
            let key = g.key.clone();
            self.end_button(eid("end-app", &gid), t_, lang, cx, move |s| {
                s.end_group(&key)
            })
        } else {
            div().into_any_element()
        };
        row(ROW_H)
            .child(lead)
            .child(self.icon_slot(t_, Some(&g.key)))
            .child(fill_rest(div()).child(name))
            .child(num(t_, COUNT_W, g.processes.len().to_string()))
            .child(num(t_, CPU_W, system::cpu_text(lang, g.cpu)))
            .child(num(t_, MEM_W, system::bytes_text(lang, g.memory)))
            .child(action_cell(action))
            .into_any_element()
    }

    /// `Fn(index)` from a control that runs `f` on the view and repaints.
    fn on_view_index(
        &self,
        cx: &Context<Self>,
        f: impl Fn(&mut Self, usize) + 'static,
    ) -> impl Fn(usize, &mut Window, &mut gpui::App) + 'static {
        let view = cx.entity().downgrade();
        move |i, _, cx| {
            let _ = view.update(cx, |this, cx| {
                f(this, i);
                cx.notify();
            });
        }
    }

    // -----------------------------------------------------------------------------------------
    // Ports
    // -----------------------------------------------------------------------------------------

    fn ports_section(&self, t_: &Theme, lang: Lang, width: f32, cx: &mut Context<Self>) -> Div {
        let query = self.inputs.port_search.read(cx).value().to_string();
        let actions = self.text_box(&self.inputs.port_search, SEARCH_W, t_);
        let title = section_title(
            t_,
            t(lang, "Ports").to_string(),
            Some(t(lang, "Programs listening on a TCP port.").into()),
            Some(actions.into_any_element()),
        );
        let own = std::process::id();
        let reach_w = if width >= 700.0 { 180.0 } else { 132.0 };
        let body = match self.system.sample.as_ref() {
            None => caption(t_, t(lang, "Measuring…").to_string()).pb(px(10.)),
            Some(sample) => match system::port_rows(sample, &query, own) {
                None => note(
                    t_.destructive,
                    t(lang, "The list of ports cannot be read.").to_string(),
                )
                .pt(px(4.))
                .pb(px(10.)),
                Some(rows) if rows.is_empty() => {
                    let text = if query.trim().is_empty() {
                        t(lang, "No program listens on a TCP port.").to_string()
                    } else {
                        tf(lang, "No port matches “{q}”.", &[("q", query.trim())])
                    };
                    caption(t_, text).pb(px(10.))
                }
                Some(rows) => {
                    let mut items: Vec<AnyElement> = vec![row(32.)
                        .text_size(px(CAPTION))
                        .text_color(t_.muted_foreground)
                        .child(
                            div()
                                .w(px(PORT_W))
                                .flex_none()
                                .child(t(lang, "Port").to_string()),
                        )
                        // "Program" over the names, not the icons.
                        .child(div().w(px(ICON)).flex_none())
                        .child(fill_rest(div()).child(t(lang, "Program").to_string()))
                        .child(
                            div()
                                .w(px(reach_w))
                                .flex_none()
                                .child(t(lang, "Reach").to_string()),
                        )
                        .child(div().w(px(ACTION_W)).flex_none())
                        .into_any_element()];
                    for r in rows {
                        items.push(self.port_row(t_, lang, r, reach_w, own, cx));
                    }
                    surface(t_).child(divided(t_, items))
                }
            },
        };
        div().mt(px(SECTION_GAP)).child(title).child(body)
    }

    fn port_row(
        &self,
        t_: &Theme,
        lang: Lang,
        r: PortRow,
        reach_w: f32,
        own: u32,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let l = r.listener;
        let program = match &r.name {
            Some(n) => n.clone(),
            None => tf(lang, "PID {pid}", &[("pid", &l.pid.to_string())]),
        };
        let mut detail = match &r.name {
            Some(_) => format!(
                "{} · {}",
                l.address,
                tf(lang, "PID {pid}", &[("pid", &l.pid.to_string())])
            ),
            None => format!("{} · {}", l.address, t(lang, "Program unknown")),
        };
        // Which program, when another one has the same file name (as on the app rows).
        if let Some(hint) = r.key.and_then(|k| self.system.hint_of(k)) {
            detail.push_str(" · ");
            detail.push_str(hint);
        }
        let action = match (r.can_end, r.key) {
            (true, Some(key)) => self.end_button(
                eid("end-port", format!("{}:{}", l.port, process_id(key))),
                t_,
                lang,
                cx,
                move |s| s.end_process(key, own),
            ),
            _ => div().into_any_element(),
        };
        row(PORT_ROW_H)
            .child(
                div()
                    .w(px(PORT_W))
                    .flex_none()
                    .font(tabular(t_))
                    .font_weight(FontWeight::MEDIUM)
                    .child(l.port.to_string()),
            )
            .child(self.icon_slot(
                t_,
                r.key.and_then(|k| self.system.group_of(k)).map(|g| &g.key),
            ))
            .child(
                fill_rest(div().flex().flex_col())
                    .child(
                        div()
                            .truncate()
                            .line_height(px(20.))
                            .when(r.name.is_some(), |d| d.font_weight(FontWeight::MEDIUM))
                            .child(program),
                    )
                    .child(
                        div()
                            .truncate()
                            .font(tabular(t_))
                            .text_size(px(DESC))
                            .line_height(px(16.))
                            .text_color(t_.muted_foreground)
                            .child(detail),
                    ),
            )
            .child(
                div()
                    .w(px(reach_w))
                    .flex_none()
                    .text_size(px(DESC))
                    .line_height(px(16.))
                    .text_color(t_.muted_foreground)
                    .child(t(lang, system::reach_label(l.reach)).to_string()),
            )
            .child(action_cell(action))
            .into_any_element()
    }
}

// ---------------------------------------------------------------------------------------------
// Pieces
// ---------------------------------------------------------------------------------------------

/// The English label of a card (translated where it is shown).
fn resource_label(r: Resource) -> &'static str {
    match r {
        Resource::Cpu => "CPU",
        Resource::Memory => "Memory",
        Resource::Gpu => "GPU",
        Resource::Disk => "Disk",
        Resource::Network => "Network",
    }
}

/// The plain name of a GPU engine's kind ("3D", "Décodage vidéo"); other kinds as Windows names
/// them.
fn engine_name(lang: Lang, e: &GpuEngine) -> String {
    match (system::engine_label(e), e) {
        (Some(key), _) => t(lang, key).to_string(),
        (None, GpuEngine::Other(name)) if !name.is_empty() => name.clone(),
        _ => DASH.to_string(),
    }
}

/// The GPU engine kinds with a name of their own.
const KNOWN_ENGINES: [GpuEngine; 6] = [
    GpuEngine::ThreeD,
    GpuEngine::Compute,
    GpuEngine::Copy,
    GpuEngine::VideoDecode,
    GpuEngine::VideoEncode,
    GpuEngine::VideoProcessing,
];

/// The longest known engine name in `lang`: the reference the GPU line is worded for.
fn widest_engine_name(lang: Lang) -> String {
    KNOWN_ENGINES
        .iter()
        .map(|e| engine_name(lang, e))
        .max_by(|a, b| text_w(a, DETAIL_PX).total_cmp(&text_w(b, DETAIL_PX)))
        .unwrap_or_default()
}

/// One detail line of a card.
#[derive(Debug, Clone, PartialEq)]
enum Line {
    Text(String),
    /// "Most: rustc.exe … 9.5%": the name truncates, the figure keeps its place on the right.
    Top {
        prefix: String,
        name: String,
        figure: String,
    },
}

/// The network card's last line: a peak under each figure, or one line across the card.
enum NetLast {
    Peaks(String, String),
    Across(String),
}

/// A card's big value (muted when it is a placeholder) and its two detail lines for a reading:
/// "…" and "Measuring…" while pending, "—" and "Not available" when the PC does not offer it.
/// The second line says more when it fits `room`.
fn card_text(
    lang: Lang,
    value: Reading<String>,
    lines: [Line; 2],
    room: f32,
) -> (String, bool, [Line; 2]) {
    let placeholder = |value: &str, first: &str, second: &str| {
        (
            value.to_string(),
            true,
            [
                Line::Text(t(lang, first).to_string()),
                Line::Text(pick(vec![t(lang, second).to_string(), String::new()], room)),
            ],
        )
    };
    match value {
        Reading::Value(v) => (v, false, lines),
        Reading::Pending => placeholder(ELLIPSIS, "Measuring…", "Updates every second"),
        Reading::Unavailable => placeholder(DASH, "Not available", "Windows does not report it"),
    }
}

/// The "Most" line for the program using a resource most, `(name, figure)` ("Most:", French
/// "En tête :" on every card at every width); when none does, a line that says so.
fn top_line(lang: Lang, top: Option<(String, String)>, room: f32) -> Line {
    let Some((name, figure)) = top else {
        return Line::Text(pick(
            vec![
                t(lang, "No program is using it").to_string(),
                t(lang, "Not in use").to_string(),
            ],
            room,
        ));
    };
    Line::Top {
        prefix: t(lang, "Most:").to_string(),
        name,
        figure,
    }
}

/// The neutral card every resource sits on (the Analytics surface: `card` fill, one hairline,
/// 12 px radius): its text padded above and beside, the graph edge to edge under it.
fn card_frame(t_: &Theme, body: Div, graph: Div) -> Div {
    div()
        .h(px(CARD_H))
        .flex()
        .flex_col()
        .rounded(px(CARD_RADIUS))
        .border_1()
        .border_color(t_.border)
        .bg(t_.card)
        .overflow_hidden()
        .child(div().pt(px(CARD_PAD)).px(px(CARD_PAD)).child(body))
        .child(graph)
}

/// The graph of the last minute, across the card's whole width down to its bottom edge, with
/// two hairlines over the scale; its bottom corners follow the card's (inner) radius.
fn card_graph(t_: &Theme, series: Vec<SparkSeries>, max: f32) -> Div {
    let frame = SparkFrame {
        grid: Some(t_.border),
        grid_lines: GRID_LINES,
        bottom_radius: CARD_RADIUS - 1.0,
        // The part not measured yet, one faint dashed line in the card's colour.
        lead_in: series.first().map(|s| s.color.opacity(LEAD_IN_OPACITY)),
    };
    div()
        .mt(px(GRAPH_GAP))
        .child(sparkline_framed(series, HISTORY, max, GRAPH_H, frame))
}

/// The header line: the resource's dot and its label, muted as the Analytics labels.
fn card_header(t_: &Theme, color: Hsla, label: String) -> Div {
    div()
        .h(px(LABEL_H))
        .flex()
        .items_center()
        .gap(px(8.))
        .child(div().size(px(DOT)).flex_none().rounded_full().bg(color))
        .child(
            div()
                .whitespace_nowrap()
                .overflow_hidden()
                .text_size(px(LABEL_PX))
                .line_height(px(LABEL_H))
                .text_color(t_.muted_foreground)
                .child(label),
        )
}

/// The big value: the number at 28 px semibold, tabular, on a fixed 36 px line, muted for a
/// placeholder; its `unit` ("%") after it at the unit size on the same baseline, as the
/// network's "Ko/s", [`percent_gap`] apart.
fn big_value(t_: &Theme, lang: Lang, text: String, muted: bool, unit: Option<&str>) -> Div {
    let shift = (BASELINE_K * (VALUE_PX - UNIT_PX)).round();
    div()
        .mt(px(VALUE_GAP))
        .h(px(VALUE_H))
        .flex()
        .items_start()
        .gap(px(percent_gap(lang)))
        .whitespace_nowrap()
        .overflow_hidden()
        .line_height(px(VALUE_H))
        .child(
            div()
                .flex_none()
                .font(tabular(t_))
                .text_size(px(VALUE_PX))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(if muted {
                    t_.muted_foreground
                } else {
                    t_.foreground
                })
                .child(text),
        )
        .children(unit.map(|u| {
            div()
                .flex_none()
                .relative()
                .top(px(shift))
                .text_size(px(UNIT_PX))
                .font_weight(FontWeight::MEDIUM)
                .text_color(t_.foreground)
                .child(u.to_string())
        }))
}

/// Space between a big percentage and its "%": French sets them apart ("41 %"), English
/// writes them as one word ("41%").
fn percent_gap(lang: Lang) -> f32 {
    if lang == Lang::Fr {
        PERCENT_GAP_FR
    } else {
        0.0
    }
}

/// The two detail lines under the value.
fn detail_lines(t_: &Theme, lines: [Line; 2]) -> Div {
    let [first, second] = lines;
    div()
        .mt(px(DETAILS_GAP))
        .flex()
        .flex_col()
        .gap(px(LINE_GAP))
        .child(detail_line(t_, first))
        .child(detail_line(t_, second))
}

/// One detail line: 13 px on a fixed 18 px line, never wrapped. Its short fixed texts are cut
/// by the card, not ellipsised; only a program's name truncates, inside the room its line
/// gives it.
fn detail_line(t_: &Theme, line: Line) -> Div {
    let row = div()
        .h(px(DETAIL_H))
        .text_size(px(DETAIL_PX))
        .line_height(px(DETAIL_H))
        .whitespace_nowrap()
        .overflow_hidden()
        .text_color(t_.muted_foreground);
    match line {
        Line::Text(text) => row.font(tabular(t_)).child(text),
        Line::Top {
            prefix,
            name,
            figure,
        } => row
            .flex()
            .items_center()
            .gap(px(PART_GAP))
            .child(div().flex_none().child(prefix))
            .child(
                fill_rest(div())
                    .truncate()
                    .text_color(t_.foreground)
                    .child(name),
            )
            .child(
                div()
                    .flex_none()
                    .font(tabular(t_))
                    .text_color(t_.foreground)
                    .child(figure),
            ),
    }
}

/// The icon pixels (straight BGRA) as the image gpui paints: `RenderImage` takes straight BGRA
/// (its sprites blend with source alpha), in an RGBA-typed buffer it reads as BGRA.
fn render_image(icon: IconPixels) -> Option<Arc<RenderImage>> {
    let buffer = image::RgbaImage::from_raw(icon.size, icon.size, icon.bgra)?;
    Some(Arc::new(RenderImage::new(vec![image::Frame::new(buffer)])))
}

/// A table row: fixed height, the side padding of a surface's rows, columns `COL_GAP` apart.
fn row(height: f32) -> Div {
    div()
        .h(px(height))
        .px(px(ROW_PAD_X))
        .flex()
        .items_center()
        .gap(px(COL_GAP))
        .text_size(px(FONT))
}

/// Rows divided by hairlines.
fn divided(t_: &Theme, rows: Vec<AnyElement>) -> Div {
    div()
        .flex()
        .flex_col()
        .children(rows.into_iter().enumerate().map(|(i, r)| {
            div()
                .when(i > 0, |d| d.border_t_1().border_color(t_.border))
                .child(r)
        }))
}

/// A right-aligned figure in a fixed column (tabular numerals, never wraps).
fn num(t_: &Theme, width: f32, text: String) -> Div {
    div()
        .w(px(width))
        .flex_none()
        .flex()
        .justify_end()
        .whitespace_nowrap()
        .font(tabular(t_))
        .child(text)
}

fn action_cell(action: AnyElement) -> Div {
    div()
        .w(px(ACTION_W))
        .flex_none()
        .flex()
        .justify_end()
        .child(action)
}

/// Column titles of the agents and apps tables.
fn table_header(t_: &Theme, lang: Lang, agents: bool, bar: bool, action: bool) -> AnyElement {
    let label = |w: f32, key: &str| {
        div()
            .w(px(w))
            .flex_none()
            .flex()
            .justify_end()
            .child(t(lang, key).to_string())
    };
    row(32.)
        .text_size(px(CAPTION))
        .text_color(t_.muted_foreground)
        .child(div().w(px(EXPANDER_W)).flex_none())
        // Apps: "Program" over the names, not the icons.
        .when(!agents, |d| d.child(div().w(px(ICON)).flex_none()))
        .child(
            fill_rest(div()).child(t(lang, if agents { "Agent" } else { "Program" }).to_string()),
        )
        .when(bar, |d| d.child(div().w(px(BAR_W)).flex_none()))
        .child(label(COUNT_W, "Processes"))
        .child(label(CPU_W, "CPU"))
        .child(label(MEM_W, "Memory"))
        .when(action, |d| d.child(div().w(px(ACTION_W)).flex_none()))
        .into_any_element()
}

/// One process under an expanded row: indented by `depth` from its row's name (past the icon
/// slot in the apps table, `app_table`), its name and PID, CPU, memory and, in the apps table,
/// an optional End button.
fn process_row(
    t_: &Theme,
    lang: Lang,
    p: &Process,
    depth: u16,
    end: Option<AnyElement>,
    app_table: bool,
    bar_col: bool,
) -> AnyElement {
    let icon = if app_table { ICON + COL_GAP } else { 0.0 };
    let indent = EXPANDER_W + icon + f32::from(depth.min(8)) * INDENT;
    row(SUB_ROW_H)
        .text_size(px(DESC))
        .child(div().w(px(indent)).flex_none())
        .child(
            fill_rest(div().flex().items_baseline().gap(px(8.)).overflow_hidden())
                .whitespace_nowrap()
                .child(div().flex_none().child(p.name.clone()))
                .child(
                    div()
                        .min_w(px(0.))
                        .truncate()
                        .font(tabular(t_))
                        .text_color(t_.muted_foreground)
                        .child(tf(lang, "PID {pid}", &[("pid", &p.key.pid.to_string())])),
                ),
        )
        .when(bar_col, |d| d.child(div().w(px(BAR_W)).flex_none()))
        .child(div().w(px(COUNT_W)).flex_none())
        .child(num(t_, CPU_W, system::cpu_text(lang, p.cpu)))
        .child(num(t_, MEM_W, system::bytes_text(lang, p.memory)))
        .when(app_table, |d| {
            d.child(action_cell(end.unwrap_or_else(|| div().into_any_element())))
        })
        .into_any_element()
}

/// The expand / collapse button of a row (a ghost icon button: Tab reaches it, Enter or Space
/// toggles it, its name is its tooltip).
fn expander(
    id: gpui::ElementId,
    open: bool,
    t_: &Theme,
    lang: Lang,
    on_click: impl Fn(&mut Window, &mut gpui::App) + 'static,
) -> AnyElement {
    let label = if open {
        t(lang, "Hide processes")
    } else {
        t(lang, "Show processes")
    };
    div()
        .w(px(EXPANDER_W))
        .flex_none()
        .child(
            Btn::new(id, label.to_string(), *t_)
                .small()
                .kind(BtnKind::Ghost)
                .icon(if open {
                    glyph::CHEVRON_UP
                } else {
                    glyph::CHEVRON_DOWN
                })
                .on_click(on_click),
        )
        .into_any_element()
}

/// A small CPU bar: the share of the busiest row.
fn bar(t_: &Theme, share: f32) -> Div {
    let color = t_.resource_color(Resource::Cpu);
    div()
        .w(px(BAR_W))
        .h(px(6.))
        .flex_none()
        .rounded_full()
        .bg(t_.muted)
        .child(
            div()
                .h_full()
                .w(relative(share.clamp(0.0, 1.0)))
                .rounded_full()
                .bg(color),
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every content width the window can give, a pixel apart, with fractions too.
    fn widths() -> impl Iterator<Item = f32> {
        (MIN_CONTENT_W as i32..=SETTINGS_STATS_MAX_W as i32)
            .flat_map(|w| [w as f32, w as f32 + 0.4])
    }

    #[test]
    fn card_rows_fill_the_width_without_holes() {
        use Resource::*;
        let kinds = |w: f32| -> Vec<Vec<Resource>> {
            card_rows(w)
                .iter()
                .map(|row| row.iter().map(|(r, _)| *r).collect())
                .collect()
        };
        assert_eq!(
            kinds(874.0),
            vec![vec![Cpu, Memory, Gpu], vec![Disk, Network]]
        );
        assert_eq!(kinds(560.0), kinds(1000.0));
        assert_eq!(
            kinds(559.0),
            vec![vec![Cpu, Memory], vec![Gpu, Disk], vec![Network]]
        );
        for w in widths() {
            let rows = card_rows(w);
            let order: Vec<Resource> = rows.iter().flatten().map(|(r, _)| *r).collect();
            assert_eq!(order, Resource::ALL.to_vec(), "{w}: reading order");
            for row in &rows {
                let n = row.len() as f32;
                let sum: f32 = row.iter().map(|(_, cw)| cw).sum::<f32>() + CARD_GAP * (n - 1.0);
                assert!((sum - w).abs() < 1e-3, "{w}: a row spans {sum}");
                // Equal cards in a row.
                assert!(row.iter().all(|(_, cw)| (cw - row[0].1).abs() < 1e-4));
            }
        }
        // The default window's content: three cards of 283 px, then two of 431 px.
        let rows = card_rows(874.0);
        assert!((rows[0][0].1 - 283.33).abs() < 0.01);
        assert_eq!(rows[1][0].1, 431.0);
    }

    #[test]
    fn ids_follow_keys_not_positions() {
        let a = ProcessKey {
            pid: 10,
            started: 5,
        };
        let b = ProcessKey {
            pid: 10,
            started: 6,
        };
        assert_ne!(process_id(a), process_id(b), "a reused PID gets another id");
        assert_ne!(
            group_id(&GroupKey::Path("c:\\a\\x.exe".into())),
            group_id(&GroupKey::Name("c:\\a\\x.exe".into()))
        );
    }

    #[test]
    fn placeholders_never_show_zero() {
        let text = |v: &str| Line::Text(v.to_string());
        let two = || [text("x"), text("y")];
        let (v, muted, d) = card_text(Lang::En, Reading::Pending, two(), 300.0);
        assert_eq!((v.as_str(), muted), (ELLIPSIS, true));
        assert_eq!(d, [text("Measuring…"), text("Updates every second")]);
        let (v, muted, d) = card_text(Lang::Fr, Reading::Unavailable, two(), 300.0);
        assert_eq!((v.as_str(), muted), (DASH, true));
        assert_eq!(d[0], text(t(Lang::Fr, "Not available")));
        assert_eq!(d[1], text(t(Lang::Fr, "Windows does not report it")));
        // Too narrow for the second line: an empty line, never a cut one.
        let (_, _, d) = card_text(Lang::Fr, Reading::Pending, two(), 100.0);
        assert_eq!(d[1], text(""));
        let (v, muted, d) = card_text(Lang::En, Reading::Value("12%".into()), two(), 300.0);
        assert_eq!((v.as_str(), muted, d), ("12%", false, two()));
    }

    #[test]
    fn wording_follows_the_room() {
        assert_eq!(
            pick(vec!["a long wording".into(), "short".into()], 400.0),
            "a long wording"
        );
        assert_eq!(
            pick(vec!["a long wording".into(), "short".into()], 50.0),
            "short"
        );
        assert_eq!(
            pick(vec!["only".into()], 1.0),
            "only",
            "the last one at worst"
        );
        assert!(
            text_w("1023", 13.0) > text_w("1111", 13.0) - 1e-3,
            "tabular digits"
        );
        assert!(text_w("mmmm", 13.0) > text_w("iiii", 13.0));
        // "Most": one label whatever the width, the name or the figure.
        let prefix = |lang, room, figure: &str| match top_line(
            lang,
            Some(("rustc.exe".to_string(), figure.to_string())),
            room,
        ) {
            Line::Top { prefix, .. } => prefix,
            Line::Text(t) => panic!("{t}"),
        };
        for room in [100.0, 160.0, 300.0, 600.0] {
            for figure in ["6,4 %", "10,4 %", "1023 Mo"] {
                assert_eq!(prefix(Lang::Fr, room, figure), "En tête :");
                assert_eq!(prefix(Lang::En, room, figure), "Most:");
            }
        }
        // Choices follow the width only: the GPU line is worded for the longest engine name.
        assert_eq!(widest_engine_name(Lang::Fr), "Traitement vidéo");
        assert_eq!(widest_engine_name(Lang::En), "Video processing");
        let refs = ["a long wording".to_string(), "short".to_string()];
        assert_eq!(pick_index(&refs, 400.0), 0);
        assert_eq!(pick_index(&refs, 50.0), 1);
        assert_eq!(pick_index(&refs, 1.0), 1, "the last one at worst");
        // Nobody on top: said, not left empty.
        assert_eq!(
            top_line(Lang::Fr, None, 300.0),
            Line::Text("Aucun programme ne l'utilise".into())
        );
        assert_eq!(
            top_line(Lang::En, None, 60.0),
            Line::Text("Not in use".into())
        );
        assert_eq!(
            engine_name(Lang::Fr, &GpuEngine::VideoDecode),
            "Décodage vidéo"
        );
        assert_eq!(engine_name(Lang::En, &GpuEngine::ThreeD), "3D");
        assert_eq!(
            engine_name(Lang::En, &GpuEngine::Other("Security".into())),
            "Security"
        );
        assert_eq!(
            engine_name(Lang::En, &GpuEngine::Other(String::new())),
            DASH
        );
    }

    /// Every fixed text of the cards fits the narrowest card in both languages, as estimated
    /// from Inter's widths (gpui cannot measure text without a window): the strings were sized
    /// against it (see the T4 notes in tasks.md).
    #[test]
    fn card_text_fits_the_narrowest_card() {
        let narrowest = |pick: fn(Resource) -> bool| {
            widths()
                .flat_map(card_rows)
                .flatten()
                .filter(|(r, _)| pick(*r))
                .map(|(_, w)| w)
                .fold(f32::MAX, f32::min)
        };
        let card = narrowest(|r| r != Resource::Network);
        let net = narrowest(|r| r == Resource::Network);
        // Three cards at 560 px; the network card two to a row at 560 px.
        assert!((card - 178.67).abs() < 0.01, "{card}");
        assert_eq!(net, 274.0);
        let room = card_room(card);
        let fits = |text: &str, size: f32, room: f32| {
            let w = text_w(text, size);
            assert!(w <= room, "{text:?}: {w:.1} px in {room:.1}");
        };
        for lang in [Lang::En, Lang::Fr] {
            let big = text_w(&system::percent_number(100.0), VALUE_PX)
                + percent_gap(lang)
                + text_w("%", UNIT_PX);
            assert!(big <= room - GAUGE - GAUGE_GAP, "100 %: {big:.1}");
            let worst = |bytes: u64| system::bytes_text(lang, bytes);
            let gb = 1024 * 1024 * 1024;
            for line in [
                tf(lang, "{n} processes", &[("n", "9999")]),
                tf(
                    lang,
                    "{used} of {total}",
                    &[
                        ("used", &worst(127 * gb + gb / 2)),
                        ("total", &worst(127 * gb + gb / 2)),
                    ],
                ),
                tf(
                    lang,
                    "Read {rate}",
                    &[("rate", &system::rate_text(lang, 1023 * 1024))],
                ),
                tf(
                    lang,
                    "Write {rate}",
                    &[("rate", &system::rate_text(lang, 1023 * 1024))],
                ),
                tf(
                    lang,
                    "Write {rate}",
                    &[("rate", &system::rate_text(lang, 99 * 1024 * 1024))],
                ),
                t(lang, "All engines idle").to_string(),
                t(lang, "Measuring…").to_string(),
                t(lang, "Not available").to_string(),
                t(lang, "Not in use").to_string(),
                tf(
                    lang,
                    "Engine: {engine}",
                    &[("engine", &engine_name(lang, &GpuEngine::ThreeD))],
                ),
            ] {
                fits(&line, DETAIL_PX, room);
            }
            for e in [
                GpuEngine::ThreeD,
                GpuEngine::Compute,
                GpuEngine::Copy,
                GpuEngine::VideoDecode,
                GpuEngine::VideoEncode,
                GpuEngine::VideoProcessing,
            ] {
                fits(&engine_name(lang, &e), DETAIL_PX, room);
            }
            // "Most": the figure always shows, with room left for the start of a name.
            for figure in ["1023 Mo", "1023 MB", "100,0 %", "12,3 Go"] {
                let line = text_w(t(lang, "Most:"), DETAIL_PX)
                    + text_w(figure, DETAIL_PX)
                    + 2.0 * PART_GAP;
                assert!(room - line >= 20.0, "{lang:?} {figure}: {:.1}", room - line);
            }
            // Network: each figure in its half, the captions and peaks under it.
            let half = (card_room(net) - NET_COL_GAP) / 2.0;
            let (number, unit) = system::bytes_parts(lang, 1023 * 1024);
            let figure = text_w("↓", UNIT_PX)
                + 4.0
                + text_w(&number, NET_VALUE_PX)
                + 4.0
                + text_w(&format!("{unit}/s"), UNIT_PX);
            assert!(figure <= half, "{lang:?}: {figure:.1} in {half:.1}");
            for line in [
                t(lang, "Received").to_string(),
                t(lang, "Sent").to_string(),
                tf(
                    lang,
                    "Peak {rate}",
                    &[("rate", &system::rate_text(lang, 1023 * 1024))],
                ),
            ] {
                fits(&line, DETAIL_PX, half);
            }
        }
        // At the default window (874 px of content) both languages name the logical
        // processors, worded for the 9999 processes reference.
        let room = card_room(card_rows(874.0)[0][0].1);
        for lang in [Lang::En, Lang::Fr] {
            fits(
                &tf(
                    lang,
                    "{n} processes · {c} logical processors",
                    &[("n", "9999"), ("c", "64")],
                ),
                DETAIL_PX,
                room,
            );
        }
        // The End column: "Terminer" (the widest), its 12 px padding and outline, and 16 px
        // from the memory figure (the columns are COL_GAP apart already).
        for lang in [Lang::En, Lang::Fr] {
            let button = text_w(t(lang, "End"), FONT) + 2.0 * 12.0 + 2.0;
            assert!(
                button + ACTION_GAP - COL_GAP <= ACTION_W,
                "{lang:?}: {button:.1}"
            );
        }
        // Every card is as tall: 192 px, the 56 px graph included.
        assert_eq!(CARD_H, 192.0);
    }
}
