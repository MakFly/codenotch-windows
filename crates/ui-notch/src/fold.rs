//! Fold state machine and fold/unfold choreography.
//!
//! Time is a monotonic `f64` of milliseconds supplied by the caller, so everything here is pure.

use crate::easing::{progress, Bezier};
use codenotch_core::config::ShowMode;

/// Fold (open clip → rest rect) duration.
pub const FOLD_MS: f64 = 360.0;
/// Show-on-hover: fold this long after the pointer left.
pub const HOVER_FOLD_DELAY_MS: f64 = codenotch_ui_kit::metrics::FOLD_DELAY_MS as f64;
/// Extra wait when the grip was out (the orb turns back first).
pub const GRIP_TURN_BACK_MS: f64 = 500.0;
const CELL_FADE_MS: f32 = 180.0;
const CELL_SLIDE_MS: f32 = 300.0;
const CELL_STAGGER_MS: f32 = 28.0;
pub const CELL_SLIDE_PX: f32 = 10.0;
const REST_IN_DELAY_MS: f32 = 180.0;
const REST_IN_MS: f32 = 200.0;
const REST_OUT_MS: f32 = 160.0;
const HANDLES_OUT_DELAY_MS: f32 = 230.0;
const HANDLES_OUT_MS: f32 = 40.0;
const HANDLES_IN_MS: f32 = 10.0;

/// What decides whether the notch is open.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FoldInputs {
    pub show_mode: ShowMode,
    /// A full-screen app is in front and `foldForFullScreen` is on.
    pub fullscreen_fold: bool,
    /// The pointer is over the notch (open hot region, or the wake zone while folded).
    pub hovered: bool,
    /// Something forbids folding: drag, context menu, a press in progress, an open card.
    pub hold: bool,
    /// The grip dots were out when the pointer left.
    pub grip_was_out: bool,
    /// A press outside dismissed the open notch (see [`outside_press`]): fold now, whatever
    /// gpui's hover flag says, until the pointer comes back ([`reopens_after_dismissal`]).
    pub dismissed: bool,
}

/// Desired state.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Want {
    Open,
    /// Fold once the pointer has been away this long.
    Fold {
        delay_ms: f64,
    },
}

pub fn want(i: FoldInputs) -> Want {
    if i.hold {
        return Want::Open;
    }
    // A dismissal beats the hover: the press may have landed inside the window's region, or
    // gpui's hover flag may be stale (a lost `WM_MOUSELEAVE`).
    if i.dismissed && folds_when_left(i.show_mode, i.fullscreen_fold) {
        return Want::Fold { delay_ms: 0.0 };
    }
    if i.hovered {
        return Want::Open;
    }
    if i.fullscreen_fold {
        return Want::Fold { delay_ms: 0.0 };
    }
    match i.show_mode {
        ShowMode::Always => Want::Open,
        ShowMode::Hover => Want::Fold {
            delay_ms: HOVER_FOLD_DELAY_MS
                + if i.grip_was_out {
                    GRIP_TURN_BACK_MS
                } else {
                    0.0
                },
        },
        ShowMode::Hidden => Want::Fold { delay_ms: 0.0 },
    }
}

/// While the notch counts as hovered, re-check the pointer this often (see [`effective_hover`]).
pub const HOVER_RECHECK_MS: u64 = 250;

/// Hover as the fold logic sees it. `os` is gpui's flag (`WM_MOUSEMOVE` / `WM_MOUSELEAVE`),
/// which stays `true` for good when a leave is lost: gpui re-arms `TrackMouseEvent` only after
/// a leave it saw, so a leave cancelled by a popup menu's mouse capture, a window hidden under
/// the pointer, or a hover callback gpui could not deliver ("window not found") leaves the notch
/// open forever. `pointer_in` (is the cursor inside the window's region; `None` = unknown)
/// overrides it. A drag and the `--preview-card` demo always count as hovered.
pub fn effective_hover(os: bool, pointer_in: Option<bool>, drag: bool, preview: bool) -> bool {
    drag || preview || (os && pointer_in.unwrap_or(true))
}

/// The notch folds once the pointer is away (hover and hidden modes, or a full-screen app with
/// `foldForFullScreen`); in "always" mode the bar stays.
pub fn folds_when_left(show_mode: ShowMode, fullscreen_fold: bool) -> bool {
    fullscreen_fold || show_mode != ShowMode::Always
}

// ---------------------------------------------------------------------------------------------
// Press outside
// ---------------------------------------------------------------------------------------------

/// Poll period of the outside-press watch.
pub const OUTSIDE_POLL_MS: u64 = 30;

/// The mouse buttons the outside-press watch looks at — left, right, middle, in that order —
/// as one poll of `GetAsyncKeyState` reads them. Physical buttons: swapped buttons do not
/// matter since any of them counts.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Buttons {
    /// Held now (the high bit).
    pub down: [bool; 3],
    /// Went down since the previous read (the low bit): a click shorter than one poll.
    pub pressed: [bool; 3],
}

/// A new press between two polls: a button up at the previous poll and down now, or one that
/// went down (and maybe up again) in between. A button already held at the previous poll does
/// not count by itself, so the first poll's reading (taken when the watch starts, which also
/// clears stale low bits) makes a press already in progress harmless.
pub fn press_edge(prev_down: [bool; 3], now: Buttons) -> bool {
    (0..3).any(|i| (now.down[i] && !prev_down[i]) || now.pressed[i])
}

/// What decides whether a press outside the notch closes something.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OutsideInputs {
    pub show_mode: ShowMode,
    /// See [`FoldInputs::fullscreen_fold`].
    pub fullscreen_fold: bool,
    /// The notch is shown and its fold target is open.
    pub unfolded: bool,
    /// A usage card is open.
    pub card_open: bool,
    /// The notch's context menu is open (its own outside click closes it, nothing more).
    pub menu_open: bool,
    /// The notch is being dragged.
    pub drag: bool,
    /// `--preview-card` (the card stays open on purpose).
    pub preview: bool,
}

/// What a mouse press outside the notch's visible shape does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OutsidePress {
    /// Nothing to close (or a press must not count now): no watch runs.
    Ignore,
    /// "Always" mode: the bar stays, the card closes.
    CloseCard,
    /// Hover and hidden modes: fold at once (the animation still plays), the card closes.
    FoldAndClose,
}

/// The effect of a press outside; also whether the watch runs at all (not for
/// [`OutsidePress::Ignore`]), so it only lives while the notch is open and foldable or a card
/// is open.
pub fn outside_press(i: OutsideInputs) -> OutsidePress {
    if i.preview || i.menu_open || i.drag {
        OutsidePress::Ignore
    } else if i.unfolded && folds_when_left(i.show_mode, i.fullscreen_fold) {
        OutsidePress::FoldAndClose
    } else if i.card_open {
        OutsidePress::CloseCard
    } else {
        OutsidePress::Ignore
    }
}

/// A dismissed notch opens again once the pointer is over its folded rest pill (`in_wake`:
/// inside the wake zone): it has really come back. Not before the fold has started, nor from a
/// pointer still on the open notch's empty corners (where a dismissing press may have landed).
pub fn reopens_after_dismissal(folded: bool, in_wake: bool) -> bool {
    folded && in_wake
}

/// The taskbar strip's card closes on a press outside both the strip (`in_strip`, `None` =
/// unknown: keep it) and the card window.
pub fn closes_strip_card(in_strip: Option<bool>, in_card: bool) -> bool {
    in_strip == Some(false) && !in_card
}

/// Should the notch be folded at `now`, given the wish and when the pointer left?
pub fn folded_target(w: Want, left_at_ms: Option<f64>, now_ms: f64) -> bool {
    match w {
        Want::Open => false,
        Want::Fold { delay_ms } => match left_at_ms {
            Some(t) => now_ms - t >= delay_ms,
            None => true,
        },
    }
}

/// Fold animation. `progress` 0 = open, 1 = folded.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FoldAnim {
    folded: bool,
    /// Virtual time into the current direction's choreography at `start_ms`.
    offset_ms: f64,
    start_ms: f64,
    cells: usize,
}

impl FoldAnim {
    pub fn new(folded: bool, cells: usize) -> Self {
        // A settled state: far past the end of its choreography.
        Self {
            folded,
            offset_ms: 1e9,
            start_ms: 0.0,
            cells,
        }
    }

    pub fn folded(&self) -> bool {
        self.folded
    }

    pub fn set_cells(&mut self, cells: usize) {
        self.cells = cells;
    }

    /// Head toward `folded`. Reversing mid-way continues from the current clip position.
    pub fn set_target(&mut self, folded: bool, now_ms: f64) {
        if folded == self.folded {
            return;
        }
        let p = self.linear(now_ms) as f64; // 0 open .. 1 folded
        self.folded = folded;
        let remaining = if folded { p } else { 1.0 - p };
        self.offset_ms = remaining * FOLD_MS;
        self.start_ms = now_ms;
    }

    /// Jump to a state with no animation (reduced motion, first frame).
    pub fn snap(&mut self, folded: bool) {
        *self = Self::new(folded, self.cells);
    }

    fn tau(&self, now_ms: f64) -> f32 {
        (self.offset_ms + (now_ms - self.start_ms).max(0.0)) as f32
    }

    /// Linear clip progress (0 open, 1 folded).
    fn linear(&self, now_ms: f64) -> f32 {
        let t = (self.tau(now_ms) / FOLD_MS as f32).clamp(0.0, 1.0);
        if self.folded {
            t
        } else {
            1.0 - t
        }
    }

    /// Eased clip progress for [`crate::geom::NotchLayout::fold_clip`].
    pub fn clip(&self, now_ms: f64) -> f32 {
        let t = (self.tau(now_ms) / FOLD_MS as f32).clamp(0.0, 1.0);
        let e = Bezier::FOLD.at(t);
        if self.folded {
            e
        } else {
            1.0 - e
        }
    }

    /// Total choreography length in the current direction.
    fn total_ms(&self) -> f32 {
        let stagger = CELL_STAGGER_MS * self.cells.saturating_sub(1) as f32;
        if self.folded {
            (FOLD_MS as f32)
                .max(stagger + CELL_SLIDE_MS)
                .max(REST_IN_DELAY_MS + REST_IN_MS)
        } else {
            (FOLD_MS as f32)
                .max(stagger + CELL_SLIDE_MS)
                .max(REST_OUT_MS)
        }
    }

    pub fn animating(&self, now_ms: f64) -> bool {
        self.tau(now_ms) < self.total_ms()
    }

    /// Fully folded and settled: draw only the rest pill.
    pub fn at_rest(&self, now_ms: f64) -> bool {
        self.folded && !self.animating(now_ms)
    }

    /// Fully open and settled.
    #[cfg(test)]
    pub fn fully_open(&self, now_ms: f64) -> bool {
        !self.folded && !self.animating(now_ms)
    }

    /// Cell `i`: (opacity, slide toward the edge in px at scale 1).
    pub fn cell(&self, i: usize, now_ms: f64) -> (f32, f32) {
        let tau = self.tau(now_ms) - CELL_STAGGER_MS * i as f32;
        let fade = progress(tau, 0.0, CELL_FADE_MS);
        let slide = Bezier::FOLD.at(progress(tau, 0.0, CELL_SLIDE_MS));
        if self.folded {
            (1.0 - fade, CELL_SLIDE_PX * slide)
        } else {
            (fade, CELL_SLIDE_PX * (1.0 - slide))
        }
    }

    /// Rest outline opacity.
    pub fn rest_opacity(&self, now_ms: f64) -> f32 {
        let tau = self.tau(now_ms);
        if self.folded {
            Bezier::EASE.at(progress(tau, REST_IN_DELAY_MS, REST_IN_MS))
        } else {
            1.0 - Bezier::EASE.at(progress(tau, 0.0, REST_OUT_MS))
        }
    }

    /// Orb / grip opacity.
    pub fn handles_opacity(&self, now_ms: f64) -> f32 {
        let tau = self.tau(now_ms);
        if self.folded {
            1.0 - progress(tau, HANDLES_OUT_DELAY_MS, HANDLES_OUT_MS)
        } else {
            progress(tau, 0.0, HANDLES_IN_MS)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn inputs(mode: ShowMode) -> FoldInputs {
        FoldInputs {
            show_mode: mode,
            fullscreen_fold: false,
            hovered: false,
            hold: false,
            grip_was_out: false,
            dismissed: false,
        }
    }

    const UP: [bool; 3] = [false; 3];
    const LEFT: [bool; 3] = [true, false, false];
    const RIGHT: [bool; 3] = [false, true, false];
    const MIDDLE: [bool; 3] = [false, false, true];

    fn held(down: [bool; 3]) -> Buttons {
        Buttons { down, pressed: UP }
    }

    #[test]
    fn a_press_is_an_up_to_down_edge_or_a_short_click_between_polls() {
        // Up → down, for any of the three buttons.
        for b in [LEFT, RIGHT, MIDDLE] {
            assert!(press_edge(UP, held(b)));
        }
        // Held since the previous poll (or since the watch started): not a new press.
        assert!(!press_edge(LEFT, held(LEFT)));
        assert!(!press_edge(UP, held(UP)));
        // A release is not a press.
        assert!(!press_edge(LEFT, held(UP)));
        // Down and up again within one poll: only the low bit tells.
        let quick = Buttons {
            down: UP,
            pressed: RIGHT,
        };
        assert!(press_edge(UP, quick));
        // Released and pressed again within one poll: still held, the low bit says it is new.
        let again = Buttons {
            down: LEFT,
            pressed: LEFT,
        };
        assert!(press_edge(LEFT, again));
        // Left held (a drag elsewhere), then the middle button goes down.
        assert!(press_edge(LEFT, held([true, false, true])));
    }

    fn outside(mode: ShowMode) -> OutsideInputs {
        OutsideInputs {
            show_mode: mode,
            fullscreen_fold: false,
            unfolded: true,
            card_open: false,
            menu_open: false,
            drag: false,
            preview: false,
        }
    }

    #[test]
    fn a_press_outside_folds_in_hover_and_hidden_modes_and_closes_the_card_in_always() {
        for mode in [ShowMode::Hover, ShowMode::Hidden] {
            assert_eq!(outside_press(outside(mode)), OutsidePress::FoldAndClose);
            let card = OutsideInputs {
                card_open: true,
                ..outside(mode)
            };
            assert_eq!(outside_press(card), OutsidePress::FoldAndClose);
            // Folded (or folding) with nothing open: no watch.
            let folded = OutsideInputs {
                unfolded: false,
                ..outside(mode)
            };
            assert_eq!(outside_press(folded), OutsidePress::Ignore);
        }
        // Always: only an open card gives the watch something to do.
        assert_eq!(
            outside_press(outside(ShowMode::Always)),
            OutsidePress::Ignore
        );
        let card = OutsideInputs {
            card_open: true,
            ..outside(ShowMode::Always)
        };
        assert_eq!(outside_press(card), OutsidePress::CloseCard);
        // ...unless a full-screen app folds it anyway.
        let fs = OutsideInputs {
            fullscreen_fold: true,
            ..outside(ShowMode::Always)
        };
        assert_eq!(outside_press(fs), OutsidePress::FoldAndClose);
        // A drag, the context menu and the card preview never count.
        for blocked in [
            OutsideInputs { drag: true, ..card },
            OutsideInputs {
                menu_open: true,
                ..card
            },
            OutsideInputs {
                preview: true,
                ..card
            },
            OutsideInputs {
                menu_open: true,
                ..outside(ShowMode::Hover)
            },
        ] {
            assert_eq!(outside_press(blocked), OutsidePress::Ignore);
        }
    }

    #[test]
    fn a_dismissal_folds_at_once_and_holds_until_the_pointer_comes_back() {
        let hover = inputs(ShowMode::Hover);
        let dismissed = FoldInputs {
            dismissed: true,
            // gpui's flag stale after a lost leave, or the press inside the region.
            hovered: true,
            ..hover
        };
        let w = want(dismissed);
        assert_eq!(w, Want::Fold { delay_ms: 0.0 });
        assert!(
            folded_target(w, None, 0.0),
            "no delay, even with no leave time"
        );
        // It does not reopen by itself: only the pointer over the rest pill clears it.
        assert!(
            !reopens_after_dismissal(false, true),
            "not before the fold starts"
        );
        assert!(!reopens_after_dismissal(true, false));
        assert!(reopens_after_dismissal(true, true));
        // Once cleared, hovering opens it as usual.
        assert_eq!(
            want(FoldInputs {
                dismissed: false,
                ..dismissed
            }),
            Want::Open
        );
        // A drag or the menu still hold it open.
        assert_eq!(
            want(FoldInputs {
                hold: true,
                ..dismissed
            }),
            Want::Open
        );
        // Hidden mode folds the same way; always mode ignores a dismissal (only the card
        // closes there).
        assert_eq!(
            want(FoldInputs {
                show_mode: ShowMode::Hidden,
                ..dismissed
            }),
            Want::Fold { delay_ms: 0.0 }
        );
        assert_eq!(
            want(FoldInputs {
                show_mode: ShowMode::Always,
                ..dismissed
            }),
            Want::Open
        );
    }

    #[test]
    fn the_strip_card_closes_on_a_press_outside_strip_and_card() {
        assert!(closes_strip_card(Some(false), false));
        assert!(!closes_strip_card(Some(false), true));
        assert!(!closes_strip_card(Some(true), false));
        assert!(!closes_strip_card(None, false));
    }

    #[test]
    fn lost_leave_does_not_keep_the_notch_open() {
        // gpui still says hovered, but the pointer is outside: not hovered.
        assert!(!effective_hover(true, Some(false), false, false));
        assert!(effective_hover(true, Some(true), false, false));
        // unknown pointer position: trust gpui
        assert!(effective_hover(true, None, false, false));
        assert!(!effective_hover(false, None, false, false));
        // gpui's flag never invents a hover
        assert!(!effective_hover(false, Some(true), false, false));
        // drag / preview always hold it open
        assert!(effective_hover(false, Some(false), true, false));
        assert!(effective_hover(false, Some(false), false, true));

        // End to end in hover mode: the pointer leaves at t = 1000 and the leave is lost.
        let mode = inputs(ShowMode::Hover);
        let hovered = effective_hover(true, Some(false), false, false);
        let w = want(FoldInputs { hovered, ..mode });
        assert!(!folded_target(w, Some(1000.0), 1449.0));
        assert!(folded_target(w, Some(1000.0), 1450.0));
    }

    #[test]
    fn show_modes() {
        assert_eq!(want(inputs(ShowMode::Always)), Want::Open);
        assert_eq!(
            want(inputs(ShowMode::Hover)),
            Want::Fold { delay_ms: 450.0 }
        );
        let grip = FoldInputs {
            grip_was_out: true,
            ..inputs(ShowMode::Hover)
        };
        assert_eq!(want(grip), Want::Fold { delay_ms: 950.0 });
        let hovered = FoldInputs {
            hovered: true,
            ..inputs(ShowMode::Hover)
        };
        assert_eq!(want(hovered), Want::Open);
        // full screen folds at once, whatever the mode, but hovering still opens
        let fs = FoldInputs {
            fullscreen_fold: true,
            ..inputs(ShowMode::Always)
        };
        assert_eq!(want(fs), Want::Fold { delay_ms: 0.0 });
        assert_eq!(
            want(FoldInputs {
                hovered: true,
                ..fs
            }),
            Want::Open
        );
        // never folds while held (drag, menu)
        assert_eq!(want(FoldInputs { hold: true, ..fs }), Want::Open);
    }

    #[test]
    fn fold_after_delay() {
        let w = Want::Fold { delay_ms: 450.0 };
        assert!(!folded_target(w, Some(1000.0), 1400.0));
        assert!(folded_target(w, Some(1000.0), 1450.0));
        assert!(folded_target(w, None, 0.0));
        assert!(!folded_target(Want::Open, None, 0.0));
    }

    #[test]
    fn choreography() {
        let mut f = FoldAnim::new(false, 3);
        assert!(f.fully_open(0.0));
        assert_eq!(f.clip(0.0), 0.0);
        f.set_target(true, 1000.0);
        assert!(f.animating(1000.0));
        assert_eq!(f.clip(1000.0), 0.0);
        assert_eq!(f.clip(1360.0), 1.0);
        // cell 0 fades over 180 ms, cell 2 starts 56 ms later
        assert_eq!(f.cell(0, 1000.0), (1.0, 0.0));
        assert!((f.cell(0, 1090.0).0 - 0.5).abs() < 1e-4);
        assert!((f.cell(2, 1146.0).0 - 0.5).abs() < 1e-4);
        assert_eq!(f.cell(0, 1400.0).0, 0.0);
        assert!((f.cell(0, 1400.0).1 - 10.0).abs() < 1e-4);
        // rest outline after 180 ms delay over 200 ms
        assert_eq!(f.rest_opacity(1170.0), 0.0);
        assert_eq!(f.rest_opacity(1380.0), 1.0);
        // handles vanish 230..270 ms
        assert_eq!(f.handles_opacity(1229.0), 1.0);
        assert_eq!(f.handles_opacity(1270.0), 0.0);
        assert!(f.at_rest(1400.0));
        assert!(!f.at_rest(1300.0));
    }

    #[test]
    fn reversal_continues_from_current_position() {
        let mut f = FoldAnim::new(false, 1);
        f.set_target(true, 0.0);
        let mid = f.clip(180.0);
        f.set_target(false, 180.0);
        // same linear position (half folded), now heading open
        assert!((f.linear(180.0) - 0.5).abs() < 1e-3);
        assert!(f.clip(180.0) > 0.0 && mid > 0.0);
        assert!(f.linear(270.0) < 0.5);
        assert!(f.fully_open(180.0 + 400.0));
        assert_eq!(f.clip(180.0 + 400.0), 0.0);
        // setting the same target is a no-op
        let before = f;
        f.set_target(false, 999.0);
        assert_eq!(f, before);
    }
}
