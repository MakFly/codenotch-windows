//! Private controls drawn with gpui primitives, one family in T3 Code's visual language:
//! Switch (30 × 18, blue when on), Select (outline trigger + popover list with a check mark),
//! Segmented (a quiet well with a raised chip), Button (primary blue / outline / ghost /
//! destructive), "…" dropdown menu, flat sections (a title on the page and one raised surface
//! of hairline-divided rows), Lucide icons. Colours come from [`Theme`] (both appearances); the
//! window keeps the Windows layout (caption buttons, left navigation).
//!
//! Why not gpui-component's `Switch`/`Button`/`Select`: in 0.5.0 the switch takes no keyboard
//! focus and all of them use their own sizes/colours. These take focus (Tab), react to
//! Enter/Space (gpui turns them into clicks on a focused element) and draw the focus ring
//! (2 px of the primary, 1 px off the control) only after keyboard navigation
//! ([`codenotch_ui_kit::controls::focus_visible`]).

use codenotch_ui_kit::controls::focus_visible;
use codenotch_ui_kit::Theme;
use gpui::prelude::FluentBuilder;
use gpui::{
    anchored, deferred, div, px, App, AppContext, Div, ElementId, FocusHandle, Font, FontFeatures,
    FontWeight, Hsla, InteractiveElement, IntoElement, KeyDownEvent, ParentElement, RenderOnce,
    SharedString, Stateful, StatefulInteractiveElement, Styled, Window,
};
use std::rc::Rc;
use std::sync::Arc;

pub type OnBool = Rc<dyn Fn(bool, &mut Window, &mut App)>;
pub type OnIndex = Rc<dyn Fn(usize, &mut Window, &mut App)>;
pub type OnClick = Rc<dyn Fn(&mut Window, &mut App)>;

/// Page heading (semibold sentence).
pub const HEADING: f32 = 20.0;
/// Section title (semibold).
pub const TITLE: f32 = 16.0;
/// Body text size.
pub const FONT: f32 = 14.0;
/// Secondary text: descriptions under a setting's label, row details.
pub const DESC: f32 = 12.0;
/// Small text (statuses, captions, chart labels). Nothing is drawn smaller.
pub const CAPTION: f32 = 12.0;
/// Corner radius of controls (buttons, inputs, selects, popovers, nav items).
pub const RADIUS: f32 = 8.0;
/// Corner radius of small things: menu / list items, tooltips, segmented chips.
pub const ITEM_RADIUS: f32 = 6.0;
/// Corner radius of the raised surface holding a section's rows (the rows inside are square).
pub const CARD_RADIUS: f32 = 12.0;
/// Standard control height: buttons, selects, inputs.
pub const CONTROL_H: f32 = 32.0;
/// Small control height: icon buttons in rows, menu items.
pub const CONTROL_H_SM: f32 = 28.0;
/// Select trigger width range (it sizes to its longest choice in between).
pub const COMBO_MIN_W: f32 = 120.0;
pub const COMBO_MAX_W: f32 = 240.0;
/// Space between two sections of a page.
pub const SECTION_GAP: f32 = 32.0;
/// Space between a section's title and its surface.
pub const TITLE_GAP: f32 = 10.0;
/// Side padding of a row inside a surface.
pub const ROW_PAD_X: f32 = 16.0;
/// Icon size (Lucide, as T3 Code draws them).
pub const ICON: f32 = 16.0;
/// Focus ring: stroke and its distance from the control.
const RING_W: f32 = 2.0;
const RING_GAP: f32 = 1.0;

/// The settings text font with tabular numerals (figures keep their width as they change).
pub fn tabular(t: &Theme) -> Font {
    Font {
        features: FontFeatures(Arc::new(vec![("tnum".into(), 1)])),
        ..gpui::font(t.fonts.text)
    }
}

/// Bundled icon names (`codenotch_ui_kit::assets`: Lucide, plus Tabler's grip), and the Segoe
/// glyphs kept for the native window caption buttons.
pub mod glyph {
    pub const ACCOUNTS: &str = "user-round";
    pub const APPEARANCE: &str = "palette";
    pub const NOTIFICATIONS: &str = "bell";
    pub const ANALYTICS: &str = "chart-column";
    pub const SYSTEM: &str = "activity";
    pub const CHEVRON_UP: &str = "chevron-up";
    /// "Back to top" on a long page.
    pub const BACK_TO_TOP: &str = "arrow-up";
    /// A program without an icon of its own (System page).
    pub const APP: &str = "app-window";
    pub const TEAMS: &str = "users";
    pub const GENERAL: &str = "settings-2";
    pub const QUIT: &str = "power";
    /// The sidebar's update button.
    pub const UPDATE: &str = "download";
    pub const CHEVRON_DOWN: &str = "chevron-down";
    pub const CHECK: &str = "check";
    pub const MORE: &str = "ellipsis";
    pub const ERROR: &str = "circle-alert";
    pub const REFRESH: &str = "refresh-cw";
    pub const SIDEBAR: &str = "panel-left";
    /// The account rows' drag handle (Tabler `grip-vertical`, as in shadcn's tables).
    pub const GRIP: &str = "grip-vertical";
    /// Segoe Fluent Icons code points of the caption buttons.
    pub const MINIMIZE: &str = "\u{E921}";
    pub const MAXIMIZE: &str = "\u{E922}";
    pub const RESTORE: &str = "\u{E923}";
    pub const CLOSE: &str = "\u{E8BB}";
}

/// A bundled icon, `size` px square, in `color` (an SVG takes no colour from its parent: give
/// it a `group_hover` to follow a hovered row).
pub fn icon(name: &str, size: f32, color: Hsla) -> gpui::Svg {
    gpui::svg()
        .path(codenotch_ui_kit::assets::icon_path(name))
        .size(px(size))
        .flex_none()
        .text_color(color)
}

/// Focus handle kept across frames for an element id.
fn focus_for(id: &ElementId, window: &mut Window, cx: &mut App) -> FocusHandle {
    window
        .use_keyed_state(id.clone(), cx, |_, cx| cx.focus_handle())
        .read(cx)
        .clone()
}

/// Keyboard focus visual shown for this handle (focused + last input was keyboard).
fn shows_focus(focus: &FocusHandle, window: &Window, cx: &App) -> bool {
    focus.is_focused(window) && focus_visible(cx)
}

/// Make an id from a prefix and a string key.
pub fn eid(prefix: &str, key: impl std::fmt::Display) -> ElementId {
    ElementId::Name(SharedString::from(format!("{prefix}:{key}")))
}

fn child_id(parent: &ElementId, name: impl Into<SharedString>) -> ElementId {
    ElementId::NamedChild(Box::new(parent.clone()), name.into())
}

/// The focus ring: 2 px of the primary, 1 px outside an element with corner `radius` (3:1 or
/// better on every surface). An absolutely positioned overlay, so it never changes the
/// element's size (a margin-based ring once made taffy measure flex rows holding such a control
/// as 0 px wide).
pub fn focus_ring(t: &Theme, radius: f32) -> Div {
    let out = RING_W + RING_GAP;
    div()
        .absolute()
        .top(px(-out))
        .left(px(-out))
        .right(px(-out))
        .bottom(px(-out))
        .border(px(RING_W))
        .rounded(px(radius + out))
        .border_color(t.ring)
}

/// The focus ring of a text box: 3 px of the primary at 24 %, flush around its border (which
/// turns to the primary itself).
pub fn input_ring(t: &Theme, radius: f32) -> Div {
    const W: f32 = 3.0;
    div()
        .absolute()
        .top(px(-W))
        .left(px(-W))
        .right(px(-W))
        .bottom(px(-W))
        .border(px(W))
        .rounded(px(radius + W))
        .border_color(t.ring.opacity(0.24))
}

/// Wrap `control` so the focus ring can be drawn around it when `shown`.
fn framed(
    outer: Stateful<Div>,
    t: &Theme,
    shown: bool,
    radius: f32,
    control: impl IntoElement,
) -> Stateful<Div> {
    outer
        .relative()
        .flex()
        .flex_shrink_0()
        .child(control)
        .when(shown, |d| d.child(focus_ring(t, radius)))
}

/// A popover surface (dropdown lists, menus): opaque popover fill, a 10 % text-colour
/// outline, 8 px radius, a soft shadow, 4 px padding.
fn popover(t: &Theme, id: ElementId) -> Stateful<Div> {
    div()
        .id(id)
        .occlude()
        .flex()
        .flex_col()
        .p(px(4.))
        .rounded(px(RADIUS))
        .border_1()
        .border_color(t.popover_border)
        .bg(t.popover)
        .shadow_lg()
        .font_family(t.fonts.text)
        .text_color(t.foreground)
}

/// One item of a popover list: 28 px, 6 px radius, the accent fill on hover.
fn popover_item(t: &Theme, id: ElementId) -> Stateful<Div> {
    div()
        .id(id)
        .relative()
        .flex()
        .items_center()
        .h(px(CONTROL_H_SM))
        .pl(px(8.))
        .rounded(px(ITEM_RADIUS))
        .text_size(px(FONT))
        .whitespace_nowrap()
        .hover(|s| s.bg(t.accent))
}

// ---------------------------------------------------------------------------------------------
// Switch
// ---------------------------------------------------------------------------------------------

/// Switch: 30 × 18 fully rounded track, 14 px thumb 2 px in. On: the blue primary. Off: the
/// control-border tone. The same light thumb in both; its side says on / off. No On/Off text.
#[derive(IntoElement)]
pub struct Toggle {
    id: ElementId,
    on: bool,
    disabled: bool,
    small: bool,
    theme: Theme,
    on_change: Option<OnBool>,
}

impl Toggle {
    pub fn new(id: impl Into<ElementId>, on: bool, theme: Theme) -> Self {
        Self {
            id: id.into(),
            on,
            disabled: false,
            small: false,
            theme,
            on_change: None,
        }
    }
    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }
    /// Kept for call sites listing switches in a column: the switch has one size.
    pub fn small(mut self) -> Self {
        self.small = true;
        self
    }
    pub fn on_change(mut self, f: impl Fn(bool, &mut Window, &mut App) + 'static) -> Self {
        self.on_change = Some(Rc::new(f));
        self
    }
}

/// Track and thumb colours of a switch.
fn switch_colors(t: &Theme, on: bool) -> (Hsla, Hsla) {
    let thumb = gpui::white();
    if on {
        (t.primary, thumb)
    } else {
        (switch_off_track(t), thumb)
    }
}

/// The off track: the control border tone, flattened on the raised surface.
pub(crate) fn switch_off_track(t: &Theme) -> Hsla {
    let mut input = t.input;
    let a = input.a;
    input.a = 1.0;
    codenotch_ui_kit::theme::lerp(t.card, input, if t.dark { (a * 2.0).min(1.0) } else { a })
}

impl RenderOnce for Toggle {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let t = self.theme;
        let on = self.on;
        let enabled = !self.disabled;
        let focus = focus_for(&self.id, window, cx);
        let shown = enabled && shows_focus(&focus, window, cx);
        let (track_c, thumb_c) = switch_colors(&t, on);
        let (w, h) = (30., 18.);
        let knob = h - 4.;
        let track = div()
            .w(px(w))
            .h(px(h))
            .rounded_full()
            .relative()
            .flex_shrink_0()
            .bg(track_c)
            .when(enabled, |d| d.hover(|s| s.opacity(0.92)))
            .child(
                div()
                    .absolute()
                    .top(px(2.))
                    .left(px(if on { w - knob - 2. } else { 2. }))
                    .size(px(knob))
                    .rounded_full()
                    .bg(thumb_c),
            );
        framed(div().id(self.id.clone()), &t, shown, h / 2., track)
            .when(self.disabled, |d| d.opacity(0.5))
            .when(enabled, |d| {
                d.track_focus(&focus.tab_stop(true)).cursor_pointer()
            })
            .when_some(self.on_change.filter(|_| enabled), |d, f| {
                d.on_click(move |_, window, cx| f(!on, window, cx))
            })
    }
}

// ---------------------------------------------------------------------------------------------
// Select
// ---------------------------------------------------------------------------------------------

/// Select: an outline trigger (32 px, 8 px radius, `input` border, chevron) with the
/// current choice; the list opens below in a popover, the chosen item marked with a check.
/// Up/Down/Home/End change the choice while it is focused (open or closed); Enter/Space
/// open/close it; Escape closes it.
#[derive(IntoElement)]
pub struct ComboBox {
    id: ElementId,
    labels: Vec<SharedString>,
    selected: Option<usize>,
    disabled: bool,
    theme: Theme,
    on_change: Option<OnIndex>,
}

impl ComboBox {
    pub fn new(
        id: impl Into<ElementId>,
        labels: impl IntoIterator<Item = impl Into<SharedString>>,
        selected: Option<usize>,
        theme: Theme,
    ) -> Self {
        Self {
            id: id.into(),
            labels: labels.into_iter().map(Into::into).collect(),
            selected,
            disabled: false,
            theme,
            on_change: None,
        }
    }
    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }
    pub fn on_change(mut self, f: impl Fn(usize, &mut Window, &mut App) + 'static) -> Self {
        self.on_change = Some(Rc::new(f));
        self
    }
}

/// Whether clicking entry `i` is a change (re-picking the selected entry is not).
pub(crate) fn combo_picks(i: usize, selected: Option<usize>) -> bool {
    selected != Some(i)
}

/// Next index for a navigation key in a list of `n` choices (`None` = key not handled).
pub(crate) fn combo_step(key: &str, current: Option<usize>, n: usize) -> Option<usize> {
    if n == 0 {
        return None;
    }
    let last = n - 1;
    match key {
        "up" | "left" => Some(current.map_or(0, |i| i.saturating_sub(1))),
        "down" | "right" => Some(current.map_or(0, |i| (i + 1).min(last))),
        "home" | "pageup" => Some(0),
        "end" | "pagedown" => Some(last),
        _ => None,
    }
}

impl RenderOnce for ComboBox {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let t = self.theme;
        let enabled = !self.disabled;
        let focus = focus_for(&self.id, window, cx);
        let shown = enabled && shows_focus(&focus, window, cx);
        let open_state = window.use_keyed_state(child_id(&self.id, "open"), cx, |_, _| false);
        let hover_state = window.use_keyed_state(child_id(&self.id, "hover"), cx, |_, _| false);
        let open = enabled && *open_state.read(cx);
        let handler = self.on_change.clone().filter(|_| enabled);
        let current = self
            .selected
            .and_then(|i| self.labels.get(i).cloned())
            .unwrap_or_default();

        let field = div()
            .id(child_id(&self.id, "face"))
            .flex()
            .items_center()
            .gap(px(8.))
            .h(px(CONTROL_H))
            // As wide as its longest choice, within 120..240 px.
            .min_w(px(COMBO_MIN_W))
            .max_w(px(COMBO_MAX_W))
            .pl(px(12.))
            .pr(px(10.))
            .rounded(px(RADIUS))
            .border_1()
            .border_color(if open { t.ring } else { t.input })
            .bg(t.control)
            .text_size(px(FONT))
            .text_color(t.foreground)
            .whitespace_nowrap()
            .when(enabled, |d| d.hover(|s| s.bg(t.control_hover)))
            .child(
                // Grows (basis = widest label) and may shrink under the max width, then
                // the shown label is cut with an ellipsis.
                div().flex_grow().min_w(px(0.)).overflow_hidden().child(
                    div()
                        .flex()
                        .flex_col()
                        .child(div().truncate().child(current))
                        .children(
                            self.labels
                                .iter()
                                .map(|l| div().h(px(0.)).overflow_hidden().child(l.clone())),
                        ),
                ),
            )
            .child(icon(
                glyph::CHEVRON_DOWN,
                14.,
                t.muted_foreground.opacity(0.7),
            ));

        let menu = open.then(|| {
            let close = open_state.clone();
            let hovered = hover_state.clone();
            let mut list = popover(&t, child_id(&self.id, "menu"))
                .min_w(px(COMBO_MIN_W))
                .on_mouse_down_out(move |_, _, cx| {
                    // A press on the field itself is handled by its click (toggle).
                    if !*hovered.read(cx) {
                        close.update(cx, |open, cx| {
                            *open = false;
                            cx.notify();
                        });
                    }
                });
            let selected_now = self.selected;
            for (i, label) in self.labels.iter().cloned().enumerate() {
                let selected = self.selected == Some(i);
                let close = open_state.clone();
                let handler = handler.clone();
                list = list.child(
                    popover_item(&t, child_id(&self.id, format!("opt{i}")))
                        // Room for the check mark on the right (~ the trigger's width).
                        .pr(px(32.))
                        .cursor_pointer()
                        .when(selected, |d| {
                            d.child(
                                div()
                                    .absolute()
                                    .right(px(8.))
                                    .top_0()
                                    .bottom_0()
                                    .flex()
                                    .items_center()
                                    .child(icon(glyph::CHECK, ICON, t.foreground)),
                            )
                        })
                        .on_click(move |_, window, cx| {
                            close.update(cx, |open, cx| {
                                *open = false;
                                cx.notify();
                            });
                            // Re-picking the current entry only closes the menu (no edit,
                            // no SaveConfig, no RefreshAnalytics from the period box).
                            if let Some(f) =
                                handler.as_ref().filter(|_| combo_picks(i, selected_now))
                            {
                                f(i, window, cx);
                            }
                        })
                        .child(label),
                );
            }
            // Left-aligned with the field, 4 px below it.
            div().absolute().left(px(0.)).top(px(CONTROL_H + 4.)).child(
                deferred(anchored().snap_to_window_with_margin(px(8.)).child(list))
                    .with_priority(1),
            )
        });

        let n = self.labels.len();
        let selected = self.selected;
        let toggle = open_state.clone();
        let keys = open_state.clone();
        let key_handler = handler.clone();
        framed(div().id(self.id.clone()), &t, shown, RADIUS, field)
            .relative()
            .when(self.disabled, |d| d.opacity(0.5))
            .when(enabled, |d| {
                let hovered = hover_state.clone();
                d.track_focus(&focus.tab_stop(true))
                    .cursor_pointer()
                    .on_hover(move |h, _, cx| {
                        let h = *h;
                        hovered.update(cx, |v, _| *v = h);
                    })
                    .on_click(move |_, _, cx| {
                        toggle.update(cx, |open, cx| {
                            *open = !*open;
                            cx.notify();
                        });
                    })
                    .on_key_down(move |e: &KeyDownEvent, window, cx| {
                        let key = e.keystroke.key.as_str();
                        if key == "escape" {
                            if *keys.read(cx) {
                                keys.update(cx, |open, cx| {
                                    *open = false;
                                    cx.notify();
                                });
                                cx.stop_propagation();
                            }
                            return;
                        }
                        if e.keystroke.modifiers.modified() {
                            return;
                        }
                        if let Some(next) = combo_step(key, selected, n) {
                            cx.stop_propagation();
                            if Some(next) != selected {
                                if let Some(f) = &key_handler {
                                    f(next, window, cx);
                                }
                            }
                        }
                    })
            })
            .children(menu)
    }
}

// ---------------------------------------------------------------------------------------------
// Toggle group
// ---------------------------------------------------------------------------------------------

/// Segmented control (one choice among a few): a quiet well (the control border tone at 40 %,
/// 8 px radius, 2 px inset) holding the choices; the selected one is a raised chip (white with
/// a soft shadow in light, the control tone in dark), the others muted text with a hover fill. Tab focuses the group;
/// Left/Right/Home/End move the choice; a click on the selected item does nothing.
#[derive(IntoElement)]
pub struct Segmented {
    id: ElementId,
    labels: Vec<SharedString>,
    selected: Option<usize>,
    small: bool,
    theme: Theme,
    on_change: Option<OnIndex>,
}

impl Segmented {
    pub fn new(
        id: impl Into<ElementId>,
        labels: impl IntoIterator<Item = impl Into<SharedString>>,
        selected: Option<usize>,
        theme: Theme,
    ) -> Self {
        Self {
            id: id.into(),
            labels: labels.into_iter().map(Into::into).collect(),
            selected,
            small: false,
            theme,
            on_change: None,
        }
    }
    /// [`CONTROL_H_SM`] tall instead of [`CONTROL_H`].
    pub fn small(mut self) -> Self {
        self.small = true;
        self
    }
    pub fn on_change(mut self, f: impl Fn(usize, &mut Window, &mut App) + 'static) -> Self {
        self.on_change = Some(Rc::new(f));
        self
    }
}

impl RenderOnce for Segmented {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let t = self.theme;
        let focus = focus_for(&self.id, window, cx);
        let shown = shows_focus(&focus, window, cx);
        let h = if self.small { CONTROL_H_SM } else { CONTROL_H };
        let n = self.labels.len();
        let selected = self.selected;
        let (chip, hover) = if t.dark {
            (t.input.opacity(0.72), t.input.opacity(0.32))
        } else {
            (t.card, t.card.opacity(0.55))
        };
        let mut group = div()
            .flex()
            .items_center()
            .gap(px(2.))
            .h(px(h))
            .p(px(2.))
            .rounded(px(RADIUS))
            .bg(t.input.opacity(0.4));
        for (i, label) in self.labels.into_iter().enumerate() {
            let on = selected == Some(i);
            let handler = self.on_change.clone();
            group = group.child(
                div()
                    .id(child_id(&self.id, format!("seg{i}")))
                    .h_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .px(px(if self.small { 10. } else { 12. }))
                    .rounded(px(ITEM_RADIUS))
                    .text_size(px(if self.small { DESC } else { FONT }))
                    .font_weight(FontWeight::MEDIUM)
                    .whitespace_nowrap()
                    .cursor_pointer()
                    .map(|d| {
                        if on {
                            d.bg(chip).shadow_xs().text_color(t.foreground)
                        } else {
                            d.text_color(t.muted_foreground)
                                .hover(|s| s.bg(hover).text_color(t.foreground))
                        }
                    })
                    .when_some(handler.filter(|_| !on), |d, f| {
                        d.on_click(move |_, window, cx| f(i, window, cx))
                    })
                    .child(label),
            );
        }
        let key_handler = self.on_change.clone();
        framed(div().id(self.id.clone()), &t, shown, RADIUS, group)
            .track_focus(&focus.tab_stop(true))
            .on_key_down(move |e: &KeyDownEvent, window, cx| {
                if e.keystroke.modifiers.modified() {
                    return;
                }
                let key = e.keystroke.key.as_str();
                // Left/Right only: Up/Down keep scrolling the page.
                if matches!(key, "up" | "down" | "pageup" | "pagedown") {
                    return;
                }
                if let Some(next) = combo_step(key, selected, n) {
                    cx.stop_propagation();
                    if Some(next) != selected {
                        if let Some(f) = &key_handler {
                            f(next, window, cx);
                        }
                    }
                }
            })
    }
}

// ---------------------------------------------------------------------------------------------
// Button
// ---------------------------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BtnKind {
    /// Secondary: an outline (`input` border, the control fill), the accent fill on hover.
    Outline,
    /// The view's one primary action: blue fill.
    Primary,
    /// A destructive action among others: the outline with destructive text.
    Destructive,
    /// The confirming button of a destructive dialog: destructive fill.
    DestructiveSolid,
    /// No frame, a quiet fill on hover.
    Ghost,
}

#[derive(IntoElement)]
pub struct Btn {
    id: ElementId,
    label: SharedString,
    kind: BtnKind,
    disabled: bool,
    theme: Theme,
    on_click: Option<OnClick>,
    /// Square icon button: `label` is the accessible name shown as a tooltip.
    icon: Option<&'static str>,
    /// [`CONTROL_H_SM`] tall instead of [`CONTROL_H`].
    small: bool,
    /// Focus handle owned by the caller (to focus the button from code), instead of a keyed one.
    focus: Option<FocusHandle>,
}

impl Btn {
    pub fn new(id: impl Into<ElementId>, label: impl Into<SharedString>, theme: Theme) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            kind: BtnKind::Outline,
            disabled: false,
            theme,
            on_click: None,
            icon: None,
            small: false,
            focus: None,
        }
    }
    /// [`CONTROL_H_SM`] tall (a square icon button), as in a header bar.
    pub fn small(mut self) -> Self {
        self.small = true;
        self
    }
    /// Square icon button showing the Lucide icon `glyph`; the label becomes its tooltip.
    pub fn icon(mut self, glyph: &'static str) -> Self {
        self.icon = Some(glyph);
        self
    }
    pub fn kind(mut self, kind: BtnKind) -> Self {
        self.kind = kind;
        self
    }
    pub fn primary(self) -> Self {
        self.kind(BtnKind::Primary)
    }
    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }
    pub fn on_click(mut self, f: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.on_click = Some(Rc::new(f));
        self
    }

    /// Use `focus` as the button's focus handle (e.g. the default button of a dialog).
    pub fn focus(mut self, focus: FocusHandle) -> Self {
        self.focus = Some(focus);
        self
    }
}

/// Colours of a button variant in its four states.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct BtnColors {
    pub fill: Hsla,
    pub hover: Hsla,
    pub pressed: Hsla,
    pub text: Hsla,
    pub border: Option<Hsla>,
}

/// Colours of a button variant.
pub(crate) fn button_colors(t: &Theme, kind: BtnKind) -> BtnColors {
    let clear = gpui::transparent_black();
    match kind {
        BtnKind::Outline => BtnColors {
            fill: t.control,
            hover: t.control_hover,
            pressed: t.accent,
            text: t.foreground,
            border: Some(t.input),
        },
        BtnKind::Primary => BtnColors {
            fill: t.primary,
            hover: t.primary_hover,
            pressed: t.primary_active,
            text: t.primary_foreground,
            border: None,
        },
        BtnKind::Destructive => BtnColors {
            fill: t.control,
            hover: t.destructive.opacity(0.08),
            pressed: t.destructive.opacity(0.14),
            text: t.destructive,
            border: Some(t.input),
        },
        BtnKind::DestructiveSolid => BtnColors {
            fill: t.destructive_fill,
            hover: t.destructive_fill.opacity(0.9),
            pressed: codenotch_ui_kit::theme::lerp(t.destructive_fill, gpui::black(), 0.12),
            text: t.primary_foreground,
            border: None,
        },
        BtnKind::Ghost => BtnColors {
            fill: clear,
            hover: t.accent,
            pressed: t.accent,
            text: t.foreground,
            border: None,
        },
    }
}

impl RenderOnce for Btn {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let t = self.theme;
        let enabled = !self.disabled;
        let focus = match self.focus.clone() {
            Some(f) => f,
            None => focus_for(&self.id, window, cx),
        };
        let shown = enabled && shows_focus(&focus, window, cx);
        let c = button_colors(&t, self.kind);
        let h = if self.small { CONTROL_H_SM } else { CONTROL_H };
        let control = div()
            .id(child_id(&self.id, "face"))
            .flex()
            .items_center()
            .justify_center()
            .h(px(h))
            .px(px(12.))
            .text_size(px(FONT))
            .font_weight(FontWeight::MEDIUM)
            .rounded(px(RADIUS))
            .bg(c.fill)
            .text_color(c.text)
            .whitespace_nowrap()
            .when_some(c.border, |d, s| d.border_1().border_color(s))
            .when(enabled, |d| {
                d.hover(|s| s.bg(c.hover)).active(|s| s.bg(c.pressed))
            });
        let group: SharedString = format!("btn-{:?}", self.id).into();
        let control = match self.icon {
            Some(glyph) => control.group(group.clone()).w(px(h)).px(px(0.)).child(
                icon(glyph, ICON, t.muted_foreground)
                    .group_hover(group, |s| s.text_color(t.foreground)),
            ),
            None => control.child(self.label.clone()),
        };
        let tip = self.icon.map(|_| self.label.clone());
        framed(div().id(self.id.clone()), &t, shown, RADIUS, control)
            .when_some(tip, |d, tip| {
                d.tooltip(move |_, cx| tip_view(tip.clone(), t, cx))
            })
            .when(self.disabled, |d| d.opacity(0.5))
            .when(enabled, |d| {
                d.track_focus(&focus.tab_stop(true)).cursor_pointer()
            })
            .when_some(self.on_click.filter(|_| enabled), |d, f| {
                d.on_click(move |_, window, cx| f(window, cx))
            })
    }
}

// ---------------------------------------------------------------------------------------------
// "More options" button + dropdown menu
// ---------------------------------------------------------------------------------------------

/// One entry of a [`MoreMenu`] dropdown.
pub enum MenuEntry {
    Item {
        label: SharedString,
        disabled: bool,
        on_click: OnClick,
        /// Drawn in `destructive` (delete actions).
        destructive: bool,
        /// Tooltip (why a disabled entry is disabled).
        hint: Option<SharedString>,
        /// A check item: `Some(on)` draws the check mark on the right while on.
        checked: Option<bool>,
    },
    Separator,
}

impl MenuEntry {
    pub fn item(
        label: impl Into<SharedString>,
        disabled: bool,
        on_click: impl Fn(&mut Window, &mut App) + 'static,
    ) -> Self {
        MenuEntry::Item {
            label: label.into(),
            disabled,
            on_click: Rc::new(on_click),
            destructive: false,
            hint: None,
            checked: None,
        }
    }

    /// A check item (shadcn's `DropdownMenuCheckboxItem`): the check mark on the right while
    /// `on`; a click flips it (`on_click` gets the new value).
    pub fn check(
        label: impl Into<SharedString>,
        on: bool,
        on_click: impl Fn(bool, &mut Window, &mut App) + 'static,
    ) -> Self {
        MenuEntry::Item {
            label: label.into(),
            disabled: false,
            on_click: Rc::new(move |window, cx| on_click(!on, window, cx)),
            destructive: false,
            hint: None,
            checked: Some(on),
        }
    }

    /// A destructive entry (red text); `hint` explains why it is disabled.
    pub fn destructive(
        label: impl Into<SharedString>,
        disabled: bool,
        hint: Option<SharedString>,
        on_click: impl Fn(&mut Window, &mut App) + 'static,
    ) -> Self {
        MenuEntry::Item {
            label: label.into(),
            disabled,
            on_click: Rc::new(on_click),
            destructive: true,
            hint,
            checked: None,
        }
    }
}

/// Tooltip bubble in the popover material (see `codenotch_ui_kit::tooltip::plain_tip`).
struct TipView {
    text: SharedString,
    theme: Theme,
}

impl gpui::Render for TipView {
    fn render(&mut self, _: &mut Window, _: &mut gpui::Context<Self>) -> impl IntoElement {
        let t = self.theme;
        div()
            .px(px(8.))
            .py(px(4.))
            .rounded(px(ITEM_RADIUS))
            .border_1()
            .border_color(t.popover_border)
            .bg(t.popover)
            .shadow_md()
            .font_family(t.fonts.text)
            .text_size(px(CAPTION))
            .text_color(t.foreground)
            .child(self.text.clone())
    }
}

/// A tooltip view for `.tooltip(…)`.
pub fn tip_view(text: impl Into<SharedString>, theme: Theme, cx: &mut App) -> gpui::AnyView {
    let text = text.into();
    cx.new(|_| TipView { text, theme }).into()
}

/// Ghost square "More options" icon button (Lucide ellipsis) opening a dropdown menu under it,
/// right-aligned to the button. Enter/Space open/close it, Escape or a click outside closes
/// it, a click on an entry runs it and closes the menu.
#[derive(IntoElement)]
pub struct MoreMenu {
    id: ElementId,
    label: SharedString,
    entries: Vec<MenuEntry>,
    theme: Theme,
}

impl MoreMenu {
    /// `label` is the tooltip ("More options").
    pub fn new(
        id: impl Into<ElementId>,
        label: impl Into<SharedString>,
        entries: Vec<MenuEntry>,
        theme: Theme,
    ) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            entries,
            theme,
        }
    }
}

impl RenderOnce for MoreMenu {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let t = self.theme;
        let focus = focus_for(&self.id, window, cx);
        let shown = shows_focus(&focus, window, cx);
        let open_state = window.use_keyed_state(child_id(&self.id, "open"), cx, |_, _| false);
        let hover_state = window.use_keyed_state(child_id(&self.id, "hover"), cx, |_, _| false);
        let open = *open_state.read(cx);

        let face = div()
            .id(child_id(&self.id, "face"))
            .flex()
            .items_center()
            .justify_center()
            .size(px(CONTROL_H_SM))
            .rounded(px(RADIUS))
            .group("more-face")
            .when(open, |d| d.bg(t.accent))
            .hover(|s| s.bg(t.accent))
            .active(|s| s.bg(t.accent))
            .child(
                icon(
                    glyph::MORE,
                    ICON,
                    if open {
                        t.foreground
                    } else {
                        t.muted_foreground
                    },
                )
                .group_hover("more-face", |s| s.text_color(t.foreground)),
            );

        let menu = open.then(|| {
            let close = open_state.clone();
            let hovered = hover_state.clone();
            let mut list = popover(&t, child_id(&self.id, "menu"))
                .min_w(px(176.))
                .on_mouse_down_out(move |_, _, cx| {
                    // A press on the button itself is handled by its click (toggle).
                    if !*hovered.read(cx) {
                        close.update(cx, |open, cx| {
                            *open = false;
                            cx.notify();
                        });
                    }
                });
            for (i, entry) in self.entries.into_iter().enumerate() {
                match entry {
                    MenuEntry::Separator => {
                        list = list.child(div().mx(px(-4.)).my(px(4.)).h(px(1.)).bg(t.border));
                    }
                    MenuEntry::Item {
                        label,
                        disabled,
                        on_click,
                        destructive,
                        hint,
                        checked,
                    } => {
                        let close = open_state.clone();
                        list = list.child(
                            popover_item(&t, child_id(&self.id, format!("item{i}")))
                                // A check item keeps room for its mark (as the select's list).
                                .pr(px(if checked.is_some() { 32. } else { 24. }))
                                .when(checked == Some(true), |d| {
                                    d.child(
                                        div()
                                            .absolute()
                                            .right(px(8.))
                                            .top_0()
                                            .bottom_0()
                                            .flex()
                                            .items_center()
                                            .child(icon(glyph::CHECK, ICON, t.foreground)),
                                    )
                                })
                                .map(|d| {
                                    if disabled {
                                        d.opacity(0.5)
                                    } else {
                                        d.cursor_pointer().on_click(move |_, window, cx| {
                                            close.update(cx, |open, cx| {
                                                *open = false;
                                                cx.notify();
                                            });
                                            on_click(window, cx);
                                        })
                                    }
                                })
                                .when(destructive, |d| d.text_color(t.destructive))
                                .when_some(hint, |d, hint| {
                                    d.tooltip(move |_, cx| tip_view(hint.clone(), t, cx))
                                })
                                .child(label),
                        );
                    }
                }
            }
            div()
                .absolute()
                .right(px(0.))
                .top(px(CONTROL_H_SM + 4.))
                .child(
                    deferred(
                        anchored()
                            .anchor(gpui::Corner::TopRight)
                            .snap_to_window_with_margin(px(8.))
                            .child(list),
                    )
                    .with_priority(1),
                )
        });

        let toggle = open_state.clone();
        let keys = open_state.clone();
        let hovered = hover_state.clone();
        let tip = self.label.clone();
        framed(div().id(self.id.clone()), &t, shown, RADIUS, face)
            .relative()
            .track_focus(&focus.tab_stop(true))
            .cursor_pointer()
            .when(!open, |d| {
                d.tooltip(move |_, cx| {
                    cx.new(|_| TipView {
                        text: tip.clone(),
                        theme: t,
                    })
                    .into()
                })
            })
            .on_hover(move |h, _, cx| {
                let h = *h;
                hovered.update(cx, |v, _| *v = h);
            })
            .on_click(move |_, _, cx| {
                toggle.update(cx, |open, cx| {
                    *open = !*open;
                    cx.notify();
                });
            })
            .on_key_down(move |e: &KeyDownEvent, _, cx| {
                if e.keystroke.key == "escape" && *keys.read(cx) {
                    keys.update(cx, |open, cx| {
                        *open = false;
                        cx.notify();
                    });
                    cx.stop_propagation();
                }
            })
            .children(menu)
    }
}

// ---------------------------------------------------------------------------------------------
// Layout helpers (page heading, flat sections, setting rows)
// ---------------------------------------------------------------------------------------------

/// The page heading: a sentence (20 px semibold), optionally one supporting line under it
/// (14 px, muted). It opens every page; the header strip above it carries no title.
pub fn heading(t: &Theme, title: impl Into<SharedString>, sub: Option<SharedString>) -> Div {
    div()
        .flex()
        .flex_col()
        .gap(px(4.))
        .child(
            div()
                .font(tabular(t))
                .text_size(px(HEADING))
                .line_height(px(28.))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(t.foreground)
                .child(title.into()),
        )
        .when_some(sub, |d, sub| {
            d.child(
                div()
                    .text_size(px(FONT))
                    .line_height(px(20.))
                    .text_color(t.muted_foreground)
                    .child(sub),
            )
        })
}

/// The raised surface holding a group of rows: `card` fill, one hairline, 12 px radius, no
/// shadow (depth comes from the tone).
pub fn surface(t: &Theme) -> Div {
    div()
        .flex()
        .flex_col()
        .rounded(px(CARD_RADIUS))
        .border_1()
        .border_color(t.border)
        .bg(t.card)
}

/// A section's title on the page: 16 px semibold, an optional description (12 px muted)
/// and optional right-aligned `actions` (a segmented control, a button).
pub fn section_title(
    t: &Theme,
    title: impl Into<SharedString>,
    desc: Option<SharedString>,
    actions: Option<gpui::AnyElement>,
) -> Div {
    div()
        .flex()
        .flex_wrap()
        .items_end()
        .gap_x(px(16.))
        .gap_y(px(8.))
        .pb(px(TITLE_GAP))
        .child(
            fill_rest(div().flex().flex_col().gap(px(2.)))
                .child(
                    div()
                        .text_size(px(TITLE))
                        .line_height(px(24.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(t.foreground)
                        .child(title.into()),
                )
                .when_some(desc, |d, desc| {
                    d.child(
                        div()
                            .text_size(px(DESC))
                            .line_height(px(16.))
                            .text_color(t.muted_foreground)
                            .child(desc),
                    )
                }),
        )
        .children(actions.map(|a| div().flex_none().flex().items_center().child(a)))
}

/// A section: its title on the page ([`section_title`]) and, beneath, one flat [`surface`]
/// holding `body`. No shell, no card in a card.
pub fn section_card(
    t: &Theme,
    title: impl Into<SharedString>,
    desc: Option<SharedString>,
    actions: Option<gpui::AnyElement>,
    body: impl IntoElement,
) -> Div {
    div()
        .flex()
        .flex_col()
        .child(section_title(t, title, desc, actions))
        .child(surface(t).child(body))
}

/// A settings section: [`section_card`] whose surface lists `items` as rows divided by
/// hairlines. `first`: no space above (otherwise [`SECTION_GAP`]).
pub fn section(
    t: &Theme,
    title: impl Into<SharedString>,
    desc: Option<SharedString>,
    items: Vec<gpui::AnyElement>,
    first: bool,
) -> Div {
    section_card(t, title, desc, None, rows(t, items)).when(!first, |d| d.mt(px(SECTION_GAP)))
}

/// Rows stacked in one surface, divided by 1 px hairlines (square rows: only the surface is
/// rounded).
pub fn rows(t: &Theme, items: Vec<gpui::AnyElement>) -> Div {
    div()
        .flex()
        .flex_col()
        .children(items.into_iter().enumerate().map(|(i, row)| {
            div()
                .when(i > 0, |d| d.border_t_1().border_color(t.border))
                .child(row)
        }))
}

/// A group of rows without a title: one [`surface`] of hairline-divided rows.
pub fn group(t: &Theme, items: Vec<gpui::AnyElement>) -> Div {
    surface(t).child(rows(t, items))
}

/// One setting row: label (14 px medium) and description (12 px, muted) on the left, the
/// control right-aligned and vertically centred; 12 px vertical padding, min height 56 px. The text column takes the
/// remaining width and wraps; the control keeps its natural width (never shrunk, never pushed
/// past the surface's right edge).
pub fn item(
    t: &Theme,
    label: impl Into<SharedString>,
    desc: Option<SharedString>,
    control: impl IntoElement,
) -> Div {
    div()
        .flex()
        .items_center()
        .gap(px(32.))
        .px(px(ROW_PAD_X))
        .py(px(12.))
        .min_h(px(56.))
        .child(text_column(t, label.into(), desc))
        .child(
            div()
                .flex_none()
                .flex()
                .items_center()
                .justify_end()
                .gap(px(8.))
                .child(control),
        )
}

/// Take the free width of a flex row, and only that: grow and shrink from a 0 px basis, min
/// width 0, so long text wraps instead of widening the row.
pub fn fill_rest(d: Div) -> Div {
    d.flex_grow().flex_shrink().flex_basis(px(0.)).min_w(px(0.))
}

/// Label + description column of a row (takes the free width, wraps its text).
fn text_column(t: &Theme, label: SharedString, desc: Option<SharedString>) -> Div {
    fill_rest(div().flex().flex_col().gap(px(4.)))
        .child(
            div()
                .text_size(px(FONT))
                .line_height(px(20.))
                .font_weight(FontWeight::MEDIUM)
                .text_color(t.foreground)
                .child(label),
        )
        .when_some(desc, |d, desc| {
            d.child(
                div()
                    .text_size(px(DESC))
                    .line_height(px(16.))
                    .text_color(t.muted_foreground)
                    .child(desc),
            )
        })
}

/// Same as [`item`] with a disabled look.
pub fn item_disabled(
    t: &Theme,
    label: impl Into<SharedString>,
    desc: Option<SharedString>,
    control: impl IntoElement,
    disabled: bool,
) -> Div {
    item(t, label, desc, control).when(disabled, |d| d.opacity(0.5))
}

/// Distance scrolled down (px) from which a long page offers "Back to top".
pub const BACK_TO_TOP_AFTER: f32 = 300.0;
/// "Back to top" sits this far above the bottom of the scrolling pane, and its right edge
/// this far from the pane's right edge: in the side gutter (4 px clear of the content in the
/// 40 px gutter; in the narrow 24 px one it reaches only the tables' own 16 px right padding,
/// never an End button). The pane draws no scrollbar there.
pub const BACK_TO_TOP_BOTTOM: f32 = 16.0;
pub const BACK_TO_TOP_RIGHT: f32 = 4.0;
/// Room a page with "Back to top" keeps under its last row (the button, and as much again
/// around it), so the last row can always be scrolled clear of it.
pub const BACK_TO_TOP_ROOM: f32 = BACK_TO_TOP_BOTTOM + CONTROL_H + 16.0;

/// Whether "Back to top" shows for the pane's scroll offset (gpui's: 0 at the top, negative
/// once scrolled down): from [`BACK_TO_TOP_AFTER`] px down.
pub fn shows_back_to_top(offset_y: f32) -> bool {
    offset_y.is_finite() && -offset_y >= BACK_TO_TOP_AFTER
}

/// "Back to top": a square outline icon button (arrow up, `label` as its tooltip, Tab /
/// Enter / Space like every button) on an opaque card with a soft shadow, [`BACK_TO_TOP_RIGHT`]
/// px from the right edge and [`BACK_TO_TOP_BOTTOM`] from the bottom of a `relative` parent
/// laid over the pane `scroll` tracks. `None` near the top (see [`shows_back_to_top`]): it follows the pane's
/// actual offset, read each frame. A click jumps to the top (the app has no smooth-scroll
/// pattern). The page under it keeps [`BACK_TO_TOP_ROOM`] below its last row.
pub fn back_to_top(
    t: &Theme,
    label: impl Into<SharedString>,
    scroll: &gpui::ScrollHandle,
) -> Option<Div> {
    if !shows_back_to_top(f32::from(scroll.offset().y)) {
        return None;
    }
    let scroll = scroll.clone();
    Some(
        div()
            .absolute()
            .right(px(BACK_TO_TOP_RIGHT))
            .bottom(px(BACK_TO_TOP_BOTTOM))
            .rounded(px(RADIUS))
            .bg(t.card)
            .shadow_md()
            .child(
                Btn::new("back-to-top", label, *t)
                    .icon(glyph::BACK_TO_TOP)
                    .on_click(move |window, _| {
                        scroll.set_offset(gpui::point(px(0.), px(0.)));
                        // Hide the button and show the top now, not at the next repaint.
                        window.refresh();
                    }),
            ),
    )
}

/// Caption under a surface (12 px, muted).
pub fn caption(t: &Theme, text: impl Into<SharedString>) -> Div {
    div()
        .pt(px(10.))
        .text_size(px(DESC))
        .line_height(px(16.))
        .text_color(t.muted_foreground)
        .child(text.into())
}

/// Small coloured note (validation error, warning).
pub fn note(color: Hsla, text: impl Into<SharedString>) -> Div {
    div()
        .text_size(px(CAPTION))
        .line_height(px(16.))
        .text_color(color)
        .child(text.into())
}

/// An error under the page heading: a raised surface with the destructive icon and text.
pub fn error_strip(t: &Theme, text: impl Into<SharedString>) -> Div {
    div()
        .flex()
        .items_center()
        .gap(px(12.))
        .min_h(px(48.))
        .px(px(16.))
        .py(px(12.))
        .rounded(px(CARD_RADIUS))
        .border_1()
        .border_color(t.border)
        .bg(t.card)
        .text_color(t.destructive)
        .text_size(px(FONT))
        .child(icon(glyph::ERROR, ICON, t.destructive))
        .child(div().flex_1().child(text.into()))
}

#[cfg(test)]
mod style_tests {
    use super::*;

    #[test]
    fn back_to_top_shows_from_300_px_down() {
        assert!(!shows_back_to_top(0.0), "at the top");
        assert!(!shows_back_to_top(-299.0));
        assert!(shows_back_to_top(-300.0));
        assert!(shows_back_to_top(-2400.0));
        assert!(!shows_back_to_top(f32::NAN));
        // The page keeps room under its last row: the 32 px button, 16 px under and over it.
        assert_eq!(BACK_TO_TOP_ROOM, 64.0);
        // In the gutter: 4 px clear of the content in the 40 px one; in the 24 px one it
        // overlaps only the tables' 16 px right padding.
        assert_eq!(40.0 - BACK_TO_TOP_RIGHT - CONTROL_H, 4.0);
        assert_eq!(BACK_TO_TOP_RIGHT + CONTROL_H - 24.0, 12.0);
        assert_eq!(ROW_PAD_X, 16.0);
    }

    #[test]
    fn switch_is_blue_when_on() {
        for t in [Theme::light(), Theme::dark()] {
            let (on, thumb) = switch_colors(&t, true);
            assert_eq!(on, t.primary);
            let (off, thumb_off) = switch_colors(&t, false);
            assert_ne!(off, t.primary);
            assert_eq!(off.a, 1.0, "the off track is opaque");
            assert_eq!(thumb, thumb_off, "the thumb's side says on / off");
            // The thumb stands out from the blue track.
            assert!(contrast(thumb, on) >= 3.0, "{:.2}", contrast(thumb, on));
        }
    }

    #[test]
    fn button_variants() {
        let t = Theme::light();
        let c = button_colors(&t, BtnKind::Primary);
        assert_eq!(
            (c.fill, c.text, c.border),
            (t.primary, t.primary_foreground, None)
        );
        assert_ne!(c.hover, c.fill);
        assert_ne!(c.pressed, c.hover);
        let c = button_colors(&t, BtnKind::Outline);
        assert_eq!(
            (c.fill, c.hover, c.border),
            (t.control, t.control_hover, Some(t.input))
        );
        let c = button_colors(&t, BtnKind::Ghost);
        assert_eq!((c.fill.a, c.hover, c.border), (0.0, t.accent, None));
        // Destructive among others is an outline; only the dialog's confirm is filled.
        let c = button_colors(&t, BtnKind::Destructive);
        assert_eq!((c.fill, c.text), (t.control, t.destructive));
        for t in [Theme::light(), Theme::dark()] {
            let c = button_colors(&t, BtnKind::DestructiveSolid);
            assert_eq!(c.fill, t.destructive_fill);
            assert!(contrast(c.text, c.fill) >= 4.5);
        }
    }

    fn contrast(a: Hsla, b: Hsla) -> f32 {
        let lum = |h: Hsla| {
            let r: gpui::Rgba = h.into();
            let lin = |c: f32| {
                if c <= 0.04045 {
                    c / 12.92
                } else {
                    ((c + 0.055) / 1.055).powf(2.4)
                }
            };
            0.2126 * lin(r.r) + 0.7152 * lin(r.g) + 0.0722 * lin(r.b)
        };
        let (la, lb) = (lum(a), lum(b));
        (la.max(lb) + 0.05) / (la.min(lb) + 0.05)
    }
}

#[cfg(test)]
mod combo_tests {
    use super::{combo_picks, combo_step};

    #[test]
    fn repicking_the_selected_entry_is_not_a_change() {
        assert!(!combo_picks(1, Some(1)));
        assert!(combo_picks(0, Some(1)));
        assert!(combo_picks(0, None));
    }

    #[test]
    fn arrow_keys_move_and_clamp() {
        assert_eq!(combo_step("down", Some(0), 3), Some(1));
        assert_eq!(combo_step("down", Some(2), 3), Some(2));
        assert_eq!(combo_step("up", Some(0), 3), Some(0));
        assert_eq!(combo_step("up", None, 3), Some(0));
        assert_eq!(combo_step("end", Some(0), 3), Some(2));
        assert_eq!(combo_step("a", Some(0), 3), None);
        assert_eq!(combo_step("down", None, 0), None);
    }
}

/// Provider mark size in a row (whole pixels on the 24-unit grid of the marks).
pub const LOGO: f32 = 24.0;

/// Provider fallback letters in the logo box (no disc).
pub fn avatar(t: &Theme, letters: &'static str, dim: bool) -> Div {
    div()
        .size(px(LOGO))
        .flex_shrink_0()
        .flex()
        .items_center()
        .justify_center()
        .text_color(t.foreground)
        .text_size(px(if letters.len() > 2 { CAPTION } else { DESC }))
        .font_weight(FontWeight::SEMIBOLD)
        .when(dim, |d| d.opacity(0.5))
        .child(letters)
}

/// Asset path prefix of the provider marks served by the notch's asset source
/// (`codenotch_ui_notch::Assets`, registered application-wide by the app with
/// `Application::with_assets`): `codenotch-glyphs/<glyph id>.svg`.
pub const MARK_PREFIX: &str = "codenotch-glyphs/";

/// Candidate asset paths of a provider mark, in lookup order: the provider's glyph id, then
/// the file name the mark ships under (Antigravity → `gemini.svg`). Same rule as the notch.
pub fn mark_paths(kind: &codenotch_core::ProviderKind) -> Vec<String> {
    let mut names = vec![kind.glyph_id().to_string()];
    if *kind == codenotch_core::ProviderKind::Antigravity {
        names.push("gemini".into());
    }
    names
        .into_iter()
        .map(|n| format!("{MARK_PREFIX}{n}.svg"))
        .collect()
}

/// Which marks the registered asset source can serve (probed once per provider and process,
/// so rendering never touches the disk again).
#[derive(Default)]
struct MarkCache(std::collections::HashMap<String, Option<SharedString>>);

impl gpui::Global for MarkCache {}

/// The mark of `kind` when the app registered the glyph assets, else `None` (letters).
pub fn mark_for(kind: &codenotch_core::ProviderKind, cx: &mut App) -> Option<SharedString> {
    let id = kind.id().to_string();
    if let Some(hit) = cx.default_global::<MarkCache>().0.get(&id) {
        return hit.clone();
    }
    let found = mark_paths(kind)
        .into_iter()
        .find(|p| matches!(cx.asset_source().load(p), Ok(Some(_))))
        .map(SharedString::from);
    cx.default_global::<MarkCache>().0.insert(id, found.clone());
    found
}

/// Claude's own orange, as T3 Code draws its mark; every other mark is in the text colour.
pub const CLAUDE_ORANGE: u32 = 0xD97757;

/// Colour of a provider mark at `path`.
pub fn mark_color(t: &Theme, path: &str) -> Hsla {
    if path.ends_with("/claude.svg") {
        gpui::rgb(CLAUDE_ORANGE).into()
    } else {
        t.foreground
    }
}

/// The provider's SVG mark when available ([`avatar`] letters otherwise).
pub fn mark_avatar(t: &Theme, letters: &'static str, mark: Option<SharedString>, dim: bool) -> Div {
    match mark {
        Some(path) => div()
            .size(px(LOGO))
            .flex_shrink_0()
            .flex()
            .items_center()
            .justify_center()
            .when(dim, |d| d.opacity(0.5))
            .child(
                gpui::svg()
                    .size(px(LOGO))
                    .text_color(mark_color(t, &path))
                    .path(path),
            ),
        None => avatar(t, letters, dim),
    }
}

#[cfg(test)]
mod mark_tests {
    use super::*;
    use codenotch_core::ProviderKind;

    #[test]
    fn mark_paths_follow_the_notch_convention() {
        assert_eq!(
            mark_paths(&ProviderKind::Claude),
            ["codenotch-glyphs/claude.svg"]
        );
        assert_eq!(
            mark_paths(&ProviderKind::Antigravity),
            [
                format!(
                    "codenotch-glyphs/{}.svg",
                    ProviderKind::Antigravity.glyph_id()
                ),
                "codenotch-glyphs/gemini.svg".into()
            ]
        );
    }
}
