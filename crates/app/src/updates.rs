//! What the user sees of the self-updater: in-app toasts driven by `Snapshot::update`.
//!
//! Toasts go to the current toast host — the settings window when it is open, else the small
//! toast window near the notch (`codenotch_ui_notch::toast_host`). The decision of what to show
//! for a state change is pure ([`plan`], unit tested); [`install`] wires it to the model.
//!
//! * a check from the settings button: "Checking…" → "Up to date" / an error; when it finds a
//!   version the loading toast just goes away;
//! * a new version is never announced by a toast: the settings sidebar's Update button (and
//!   the tray menu's "Update to …") show it, with its progress while it downloads;
//! * after **Update**: "Restarting…", or the failure;
//! * a forced update: a sticky, non-dismissable "Required update to 1.1.0… 42 %";
//! * after the restart (`--updated-from=`): "Updated to 1.1.0".

use crate::i18n::tf;
use codenotch_core::model::UpdateState;
use codenotch_core::Lang;
use codenotch_ui_kit::toast::{ToastId, ToastKind, ToastOptions, Toaster};
use codenotch_ui_kit::UiModel;
use gpui::{App, Entity, WeakEntity};
use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

/// How long result toasts stay.
const RESULT_MS: u64 = 5000;
const ERROR_MS: u64 = 8000;
/// Delay of the "Updated to …" toast after start (the notch places itself first).
const WELCOME_DELAY: Duration = Duration::from_millis(1500);

/// One toast to show (or none) for a state change.
#[derive(Debug, Clone, PartialEq)]
pub enum Plan {
    None,
    Loading {
        text: String,
        persistent: bool,
    },
    Success(String),
    Error(String),
    /// Take the update toast on screen away (a manual check found a version: its "Checking…"
    /// is over, and the Update button says the rest).
    Dismiss,
}

/// The toast for the change `prev` → `next`.
pub fn plan(lang: Lang, prev: &UpdateState, next: &UpdateState) -> Plan {
    let pct = |n: &u8| n.to_string();
    match next {
        UpdateState::Idle | UpdateState::Ready { .. } | UpdateState::DevDownloaded { .. } => {
            Plan::None
        }
        UpdateState::Checking { manual } => {
            if *manual {
                Plan::Loading {
                    text: tf(lang, "Checking for updates…", &[]),
                    persistent: false,
                }
            } else {
                Plan::None
            }
        }
        UpdateState::UpToDate { manual, .. } => {
            if *manual {
                Plan::Success(tf(
                    lang,
                    "CodeNotch is up to date ({version}).",
                    &[("version", codenotch_core::VERSION)],
                ))
            } else {
                Plan::None
            }
        }
        UpdateState::Available {
            version, forced, ..
        } => {
            if *forced {
                Plan::Loading {
                    text: tf(
                        lang,
                        "Required update to {version}…",
                        &[("version", version)],
                    ),
                    persistent: true,
                }
            } else if matches!(prev, UpdateState::Checking { manual: true }) {
                Plan::Dismiss
            } else {
                Plan::None
            }
        }
        UpdateState::Downloading {
            version,
            progress,
            forced,
        } => {
            if *forced {
                Plan::Loading {
                    text: tf(
                        lang,
                        "Required update to {version}… {n}%",
                        &[("version", version), ("n", &pct(progress))],
                    ),
                    persistent: true,
                }
            } else {
                // Asked from the Update button: the button shows the progress.
                Plan::None
            }
        }
        UpdateState::Installing { .. } => Plan::Loading {
            text: tf(lang, "Restarting…", &[]),
            persistent: true,
        },
        UpdateState::Failed { message, manual } => {
            let during_update = matches!(
                prev,
                UpdateState::Downloading { .. }
                    | UpdateState::Installing { .. }
                    | UpdateState::Ready { .. }
            );
            // `manual`: a check or an install the user asked for (the updater marks both).
            if !(*manual || during_update) {
                return Plan::None;
            }
            let msg = codenotch_core::tr(lang, message);
            let key = if matches!(prev, UpdateState::Checking { .. }) {
                "Could not check for updates: {msg}"
            } else {
                "Update failed: {msg}"
            };
            Plan::Error(tf(lang, key, &[("msg", msg)]))
        }
    }
}

/// The "Updated to …" text after a restart, `None` when nothing changed.
pub fn welcome(lang: Lang, updated_from: &str) -> Option<String> {
    let from = codenotch_engine::Version::parse(updated_from)?;
    let now = codenotch_engine::Version::parse(codenotch_core::VERSION)?;
    (from != now).then(|| {
        tf(
            lang,
            "Updated to {version}",
            &[("version", codenotch_core::VERSION)],
        )
    })
}

struct Controller {
    model: Entity<UiModel>,
    last: UpdateState,
    /// The update toast on screen: its toaster and id.
    toast: Option<(WeakEntity<Toaster>, ToastId)>,
}

impl Controller {
    fn on_state(&mut self, next: UpdateState, cx: &mut App) {
        if next == self.last {
            return;
        }
        let prev = std::mem::replace(&mut self.last, next.clone());
        let lang = self.model.read(cx).snapshot.lang();
        let p = plan(lang, &prev, &next);
        self.show(p, cx);
    }

    fn options(p: Plan) -> Option<ToastOptions> {
        Some(match p {
            Plan::None | Plan::Dismiss => return None,
            Plan::Loading { text, persistent } => {
                let o = ToastOptions::new(ToastKind::Loading, text).sticky();
                if persistent {
                    o.persistent()
                } else {
                    o
                }
            }
            Plan::Success(text) => ToastOptions::new(ToastKind::Success, text).duration(RESULT_MS),
            Plan::Error(text) => ToastOptions::new(ToastKind::Error, text).duration(ERROR_MS),
        })
    }

    fn show(&mut self, p: Plan, cx: &mut App) {
        if p == Plan::Dismiss {
            if let Some((toaster, id)) = self.toast.take() {
                if let Some(toaster) = toaster.upgrade() {
                    toaster.update(cx, |t, cx| t.dismiss(id, cx));
                }
            }
            return;
        }
        let Some(options) = Self::options(p) else {
            return;
        };
        let current = self
            .toast
            .as_ref()
            .and_then(|(weak, id)| Some((weak.upgrade()?, *id)));
        let (toaster, id) = match current {
            Some((t, id)) => (t, Some(id)),
            None => match codenotch_ui_notch::toast_host(&self.model, cx) {
                Some(t) => (t, None),
                None => return,
            },
        };
        let shown = toaster.update(cx, |t, cx| t.show_or_replace(id, options, cx));
        self.toast = Some((toaster.downgrade(), shown));
    }
}

/// Drive the update toasts from `model`. `updated_from`: the `--updated-from=` flag of a
/// restart after an update.
pub fn install(model: Entity<UiModel>, updated_from: Option<String>, cx: &mut App) {
    let initial = model.read(cx).snapshot.update.clone();
    let controller = Rc::new(RefCell::new(Controller {
        model: model.clone(),
        last: initial,
        toast: None,
    }));
    {
        let controller = controller.clone();
        cx.observe(&model, move |model, cx| {
            let state = model.read(cx).snapshot.update.clone();
            controller.borrow_mut().on_state(state, cx);
        })
        .detach();
    }
    if let Some(from) = updated_from {
        let lang = model.read(cx).snapshot.lang();
        if let Some(text) = welcome(lang, &from) {
            log::info!(
                "update: running {} (updated from {from})",
                codenotch_core::VERSION
            );
            cx.spawn(async move |cx| {
                cx.background_executor().timer(WELCOME_DELAY).await;
                let _ = cx.update(|cx| {
                    let mut c = controller.borrow_mut();
                    c.show(Plan::Success(text), cx);
                });
            })
            .detach();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn available(version: &str, forced: bool, manual: bool) -> UpdateState {
        UpdateState::Available {
            version: version.into(),
            notes: String::new(),
            notes_url: Some("https://github.com/x".into()),
            forced,
            manual,
        }
    }

    #[test]
    fn manual_check_shows_every_outcome() {
        let idle = UpdateState::Idle;
        let checking = UpdateState::Checking { manual: true };
        assert!(matches!(
            plan(Lang::Fr, &idle, &checking),
            Plan::Loading { ref text, persistent: false } if text == "Recherche de mises à jour…"
        ));
        let up = UpdateState::UpToDate {
            checked_at: 0,
            manual: true,
        };
        assert!(
            matches!(plan(Lang::En, &checking, &up), Plan::Success(t) if t.contains("up to date"))
        );
        let failed = UpdateState::Failed {
            message: "No update information published yet.".into(),
            manual: true,
        };
        assert!(matches!(
            plan(Lang::En, &checking, &failed),
            Plan::Error(t) if t.starts_with("Could not check for updates")
        ));
        // Automatic checks stay quiet.
        let auto = UpdateState::Checking { manual: false };
        assert_eq!(plan(Lang::En, &idle, &auto), Plan::None);
        let up_auto = UpdateState::UpToDate {
            checked_at: 0,
            manual: false,
        };
        assert_eq!(plan(Lang::En, &auto, &up_auto), Plan::None);
        let failed_auto = UpdateState::Failed {
            message: "offline".into(),
            manual: false,
        };
        assert_eq!(plan(Lang::En, &auto, &failed_auto), Plan::None);
    }

    /// No toast announces a version: a manual check that finds one only takes its "Checking…"
    /// away; an automatic one shows nothing.
    #[test]
    fn a_new_version_is_never_offered_by_a_toast() {
        let manual = UpdateState::Checking { manual: true };
        assert_eq!(
            plan(Lang::En, &manual, &available("1.1.0", false, true)),
            Plan::Dismiss
        );
        let auto = UpdateState::Checking { manual: false };
        for prev in [UpdateState::Idle, auto] {
            assert_eq!(
                plan(Lang::En, &prev, &available("1.1.0", false, false)),
                Plan::None
            );
        }
    }

    /// An install from the sidebar button shows its progress in the button only; then
    /// "Restarting…", or its failure (the updater marks it `manual`).
    #[test]
    fn requested_install_shows_restart_and_failures_only() {
        let dl = |n| UpdateState::Downloading {
            version: "1.1.0".into(),
            progress: n,
            forced: false,
        };
        assert_eq!(
            plan(Lang::En, &available("1.1.0", false, false), &dl(0)),
            Plan::None
        );
        assert_eq!(plan(Lang::En, &dl(10), &dl(42)), Plan::None);
        let installing = UpdateState::Installing {
            version: "1.1.0".into(),
        };
        assert!(matches!(
            plan(Lang::Fr, &dl(100), &installing),
            Plan::Loading { ref text, persistent: true } if text == "Redémarrage…"
        ));
        let broken = UpdateState::Failed {
            message: "The update package is not valid.".into(),
            manual: true,
        };
        assert!(matches!(
            plan(Lang::En, &dl(40), &broken),
            Plan::Error(t) if t == "Update failed: The update package is not valid."
        ));
        let refused = UpdateState::Failed {
            message: "Self-update is off for development builds.".into(),
            manual: true,
        };
        assert!(matches!(
            plan(Lang::En, &available("1.1.0", false, false), &refused),
            Plan::Error(t) if t.starts_with("Update failed")
        ));
    }

    /// Hot reload: the dry run of an asked install ends without a toast.
    #[test]
    fn a_dev_dry_run_ends_quietly() {
        let dl = UpdateState::Downloading {
            version: "1.1.0".into(),
            progress: 100,
            forced: false,
        };
        let done = UpdateState::DevDownloaded {
            version: "1.1.0".into(),
        };
        assert_eq!(plan(Lang::En, &dl, &done), Plan::None);
    }

    #[test]
    fn forced_update_is_sticky_and_not_dismissable() {
        assert!(matches!(
            plan(Lang::Fr, &UpdateState::Idle, &available("2.0.0", true, false)),
            Plan::Loading { ref text, persistent: true } if text == "Mise à jour obligatoire vers 2.0.0…"
        ));
        let dl = UpdateState::Downloading {
            version: "2.0.0".into(),
            progress: 7,
            forced: true,
        };
        assert!(matches!(
            plan(Lang::En, &available("2.0.0", true, false), &dl),
            Plan::Loading { ref text, persistent: true } if text == "Required update to 2.0.0… 7%"
        ));
    }

    #[test]
    fn welcome_only_after_a_real_change() {
        assert_eq!(welcome(Lang::En, codenotch_core::VERSION), None);
        assert_eq!(welcome(Lang::En, "not a version"), None);
        assert_eq!(
            welcome(Lang::Fr, "0.0.1"),
            Some(format!("Mis à jour vers {}", codenotch_core::VERSION))
        );
    }
}
