//! The "Machines" section of the Analytics page: the other machines whose Claude Code and Codex
//! usage is read over SSH (`settings.remoteMachines`). One hairline row per machine — its name
//! (the SSH host muted beside it when different), where its reading stands, the on/off switch
//! and a "…" menu (Read now, Same subscriptions as this PC, Rename, Remove…) — then the add
//! row: one SSH host field checked as it is typed, Test (secondary) and Add (primary). Under the
//! surface, what leaves the machine. Texts and rules come from `logic` (`remote_status_lines`,
//! `check_host_input`, `remote_test_line`); removal asks first (`SettingsView::
//! open_remove_machine_confirm`).

use crate::i18n::t;
use crate::logic::{self, Edit, HostInput};
use crate::pages::{s, tone_color};
use crate::view::{Field, SettingsView};
use crate::widgets::{
    caption, eid, fill_rest, note, Btn, MenuEntry, MoreMenu, Toggle, DESC, FONT, ROW_PAD_X,
    SECTION_GAP,
};
use codenotch_core::{Command, Lang, RemoteMachine, Snapshot};
use codenotch_ui_kit::Theme;
use gpui::prelude::FluentBuilder;
use gpui::{
    div, px, AnyElement, Context, Div, FontWeight, IntoElement, ParentElement, Styled, Window,
};
use std::rc::Rc;

/// Width of the add row's SSH host field.
const HOST_FIELD_W: f32 = 240.0;

impl SettingsView {
    pub(crate) fn machines_section(
        &mut self,
        snap: &Snapshot,
        t_: &Theme,
        lang: Lang,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let machines = self.edited.settings.remote_machines.clone();
        let mut items: Vec<AnyElement> = machines
            .iter()
            .map(|m| {
                let status = snap.remote.iter().find(|st| st.id == m.id);
                self.machine_row(m, status, snap.now, t_, lang, cx)
                    .into_any_element()
            })
            .collect();
        items.push(
            self.add_machine_row(snap, &machines, t_, lang, cx)
                .into_any_element(),
        );
        crate::widgets::section_card(
            t_,
            t(lang, "Machines").to_string(),
            Some(s(t(
                lang,
                "Count the Claude Code and Codex usage of another machine you reach over SSH.",
            ))),
            None,
            crate::widgets::rows(t_, items),
        )
        .mt(px(SECTION_GAP))
        .child(caption(
            t_,
            t(
                lang,
                "Only token counts, model names, times, project folders and technical ids leave the machine, never prompts or code. Nothing is installed or written there. It needs an SSH key that works without typing anything.",
            )
            .to_string(),
        ))
    }

    /// One machine: name and host, status lines, the switch and the "…" menu; the rename
    /// field under it while it is renamed.
    fn machine_row(
        &self,
        m: &RemoteMachine,
        status: Option<&codenotch_core::RemoteStatus>,
        now: i64,
        t_: &Theme,
        lang: Lang,
        cx: &mut Context<Self>,
    ) -> Div {
        let id = m.id.clone();
        let label = m.label().to_string();
        let host = m.ssh_host.trim().to_string();
        let renaming = self.renaming_machine.as_deref() == Some(id.as_str());

        let enable = {
            let id = id.clone();
            Toggle::new(eid("machine-on", &id), m.enabled, *t_).on_change(self.on_edit(
                cx,
                move |on| Edit::RemoteMachineEnabled { id: id.clone(), on },
            ))
        };

        let mut entries: Vec<MenuEntry> = Vec::new();
        let can_read = logic::remote_can_read_now(m, status);
        let read_hint = (!can_read).then(|| {
            s(if m.enabled {
                t(lang, "A read is already running")
            } else {
                t(lang, "Turn the machine on first")
            })
        });
        let read = self.on_command(Command::RefreshAnalytics);
        entries.push(MenuEntry::Item {
            label: s(t(lang, "Read now")),
            disabled: !can_read,
            on_click: Rc::new(read),
            destructive: false,
            hint: read_hint,
            checked: None,
        });
        {
            let id = id.clone();
            let view = cx.entity().downgrade();
            entries.push(MenuEntry::check(
                t(lang, "Same subscriptions as this PC").to_string(),
                m.same_plans,
                move |on, _, cx| {
                    let id = id.clone();
                    let _ = view.update(cx, |this, cx| {
                        this.commit(Edit::RemoteMachineSamePlans { id, on }, cx)
                    });
                },
            ));
        }
        entries.push(MenuEntry::Separator);
        {
            let (rid, rname) = (id.clone(), label.clone());
            entries.push(MenuEntry::item(
                t(lang, "Rename").to_string(),
                false,
                self.on_view(cx, move |this, w, cx| {
                    this.start_rename_machine(rid.clone(), rname.clone(), w, cx)
                }),
            ));
        }
        entries.push(MenuEntry::Separator);
        {
            let did = id.clone();
            entries.push(MenuEntry::destructive(
                t(lang, "Remove machine…").to_string(),
                false,
                None,
                self.on_view(cx, move |this, w, cx| {
                    this.open_remove_machine_confirm(did.clone(), w, cx)
                }),
            ));
        }
        let more = MoreMenu::new(
            eid("machine-more", &id),
            t(lang, "More options").to_string(),
            entries,
            *t_,
        );

        let name_line = div()
            .flex()
            .items_baseline()
            .gap(px(8.))
            .min_w(px(0.))
            .child(
                div()
                    .min_w(px(0.))
                    .text_size(px(FONT))
                    .line_height(px(20.))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(t_.foreground)
                    .truncate()
                    .child(label.clone()),
            )
            .when(!host.is_empty() && host != label, |d| {
                d.child(
                    div()
                        .min_w(px(0.))
                        .text_size(px(DESC))
                        .line_height(px(20.))
                        .text_color(t_.muted_foreground)
                        .truncate()
                        .child(host.clone()),
                )
            });
        let lines = logic::remote_status_lines(lang, m, status, now);
        let text_col = fill_rest(div().flex().flex_col().gap(px(2.)))
            .child(name_line)
            .children(lines.into_iter().map(|line| {
                div()
                    .text_size(px(DESC))
                    .line_height(px(16.))
                    .text_color(tone_color(t_, line.tone))
                    .child(line.text)
            }));

        let editor = renaming.then(|| {
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap(px(8.))
                .child(self.input(Field::Rename, 220., t_))
                .child(
                    Btn::new(
                        eid("machine-rename-ok", &id),
                        t(lang, "Save").to_string(),
                        *t_,
                    )
                    .primary()
                    .on_click(self.on_view(cx, |this, w, cx| this.commit_rename(w, cx))),
                )
                .child(
                    Btn::new(
                        eid("machine-rename-cancel", &id),
                        t(lang, "Cancel").to_string(),
                        *t_,
                    )
                    .on_click(self.on_view(cx, |this, w, cx| this.cancel_rename(w, cx))),
                )
                .children(self.field_error(Field::Rename, t_, lang))
        });

        div()
            .flex()
            .flex_col()
            .gap(px(12.))
            .px(px(ROW_PAD_X))
            .py(px(12.))
            .min_h(px(56.))
            .justify_center()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(16.))
                    .child(text_col.when(!m.enabled, |d| d.opacity(0.6)))
                    .child(
                        div()
                            .flex_none()
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .child(enable)
                            .child(more),
                    ),
            )
            .children(editor)
    }

    /// The add row: the SSH host field (checked as it is typed), Test and Add, and one line
    /// under them: why the host is refused, else the last test of this very host.
    fn add_machine_row(
        &self,
        snap: &Snapshot,
        machines: &[RemoteMachine],
        t_: &Theme,
        lang: Lang,
        cx: &mut Context<Self>,
    ) -> Div {
        let text = self.inputs.remote_host.read(cx).value().to_string();
        let check = logic::check_host_input(&text, machines);
        let host = check.host().unwrap_or_default().to_string();
        let testing = logic::remote_testing(snap.remote_test.as_ref(), &host);
        let valid = matches!(check, HostInput::Ok(_));
        let message: Option<Div> = match check.message() {
            Some(msg) => Some(note(t_.destructive, t(lang, msg).to_string())),
            None => logic::remote_test_line(lang, snap.remote_test.as_ref(), &host).map(|line| {
                div()
                    .text_size(px(DESC))
                    .line_height(px(16.))
                    .text_color(tone_color(t_, line.tone))
                    .child(line.text)
            }),
        };
        let test = Btn::new("machine-test", t(lang, "Test").to_string(), *t_)
            .disabled(!valid || testing)
            .on_click(self.on_view(cx, |this, _, cx| this.test_remote_machine(cx)));
        let add = Btn::new("machine-add", t(lang, "Add").to_string(), *t_)
            .primary()
            .disabled(!valid)
            .on_click(self.on_view(cx, |this, w, cx| this.add_remote_machine(w, cx)));
        div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .px(px(ROW_PAD_X))
            .py(px(12.))
            .child(
                div()
                    .text_size(px(FONT))
                    .line_height(px(20.))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(t_.foreground)
                    .child(t(lang, "SSH name or user@host").to_string()),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(px(8.))
                    .child(self.input(Field::RemoteHost, HOST_FIELD_W, t_))
                    .child(test)
                    .child(add),
            )
            .children(message)
    }
}
