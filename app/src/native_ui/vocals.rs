use std::collections::{BTreeMap, BTreeSet};

use gpui_kit::component::button::ButtonVariants as _;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::{Disableable as _, Sizable as _};
use gpui_kit::{
    AppContext as _, Context, Entity, InteractiveElement as _, IntoElement, ParentElement as _,
    Render, ScrollHandle, SharedString, StatefulInteractiveElement as _, Styled as _, Subscription,
    Window, div, prelude::FluentBuilder as _, px, rgb,
};

use super::CommandDispatcher;
use super::button::bordered_button;
use super::clipped_overlay::vertical_scrollbar_overlay;
use super::panel::{panel_header, panel_header_with_action};
use super::scene_library::{format_scene_number, scene_library_panel};
use super::theme::{
    ACCENT_ORANGE, CONSOLE_LINE, CONSOLE_LINE_SOFT, CONSOLE_MUTED, CONSOLE_PANEL,
    CONSOLE_SECONDARY, NARROW_WINDOW_BREAKPOINT, SCROLLBAR_CONTENT_INSET, STATUS_WARNING,
};
use crate::projector::{AppViewState, ChannelSummary};
use crate::scenes::{SceneConfig, VocalEdit, VocalPlan, VocalRecallWarning, VocalSetup};

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Field {
    Lead,
    Backing,
}

struct Editor {
    projected: String,
    input: Entity<InputState>,
    _subscription: Subscription,
}

pub(super) struct VocalsView {
    snapshot: AppViewState,
    dispatcher: CommandDispatcher,
    editors: BTreeMap<Field, Editor>,
    mics: ScrollHandle,
    songs: ScrollHandle,
    review: Option<VocalPlan>,
    pushed: Option<u64>,
    message: Option<String>,
}

fn mic_label(channels: &[ChannelSummary], ch: i32) -> String {
    let number = format!("CH {:02}", ch + 1);
    match channels
        .iter()
        .find(|entry| entry.group == 0 && entry.channel == ch)
        .map(|entry| entry.name.trim())
        .filter(|name| !name.is_empty())
    {
        Some(name) => format!("{number}  {name}"),
        None => number,
    }
}

fn submit(dispatcher: &CommandDispatcher, edit: VocalEdit) -> u64 {
    dispatcher.dispatch_persisted_edit(move |commands| async move {
        commands.edit_vocals(edit).await.map(|_| ())
    })
}

impl VocalsView {
    pub fn new(dispatcher: CommandDispatcher, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut view = Self {
            snapshot: AppViewState::default(),
            dispatcher,
            editors: BTreeMap::new(),
            mics: ScrollHandle::default(),
            songs: ScrollHandle::default(),
            review: None,
            pushed: None,
            message: None,
        };
        view.sync_inputs(window, cx);
        view
    }

    pub fn set_snapshot(
        &mut self,
        snapshot: AppViewState,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let changed = self.snapshot.vocals != snapshot.vocals;
        if changed || self.snapshot.scene_configs != snapshot.scene_configs {
            self.review = None;
            if changed {
                self.message = None;
            }
        }
        self.snapshot = snapshot;
        if changed {
            self.sync_inputs(window, cx);
        }
        cx.notify();
    }

    pub fn command_finished(&mut self, id: u64, failed: bool, cx: &mut Context<Self>) {
        if self.pushed == Some(id) {
            self.pushed = None;
            self.message = (!failed).then(|| "Vocal levels applied to stored scenes.".into());
            cx.notify();
        }
    }

    pub fn cancel_review(&mut self) {
        self.review = None;
    }

    fn sync_inputs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let setup = &self.snapshot.vocals;
        let fields = [
            (Field::Lead, setup.lead_db.to_string()),
            (Field::Backing, setup.backing_db.to_string()),
        ];
        for (field, value) in fields {
            let editor = self.editors.entry(field).or_insert_with(|| {
                let input = cx.new(|cx| InputState::new(window, cx).default_value(value.clone()));
                let subscription = cx.subscribe_in(
                    &input,
                    window,
                    move |this, input, event: &InputEvent, window, cx| match event {
                        InputEvent::PressEnter { .. } | InputEvent::Blur => {
                            let text = input.read(cx).value().trim().to_owned();
                            if text == this.editors[&field].projected {
                                return;
                            }
                            let Some(db) = text
                                .parse::<f64>()
                                .ok()
                                .filter(|&db| VocalSetup::valid_level(db))
                            else {
                                this.message = Some("Enter a level from −144 to +10 dB.".into());
                                input.update(cx, |input, cx| {
                                    input.set_value(
                                        this.editors[&field].projected.clone(),
                                        window,
                                        cx,
                                    )
                                });
                                cx.notify();
                                return;
                            };
                            let edit = match field {
                                Field::Lead => VocalEdit::LeadDb(db),
                                Field::Backing => VocalEdit::BackingDb(db),
                            };
                            submit(&this.dispatcher, edit);
                        }
                        InputEvent::Change => {
                            this.review = None;
                            this.message = None;
                            cx.notify();
                        }
                        _ => {}
                    },
                );
                Editor {
                    projected: value.clone(),
                    input,
                    _subscription: subscription,
                }
            });
            if editor.projected != value {
                editor.projected = value.clone();
                editor
                    .input
                    .update(cx, |input, cx| input.set_value(value, window, cx));
            }
        }
    }

    fn mic_panel(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let setup = &self.snapshot.vocals;
        let available: Vec<_> = self
            .snapshot
            .scene_configs
            .iter()
            .flat_map(|s| &s.channel_configs)
            .filter(|c| {
                c.group == 0
                    && (0..i32::MAX).contains(&c.channel)
                    && c.fader_db.is_some()
                    && !setup.inputs.contains_key(&c.channel)
            })
            .map(|c| c.channel)
            .collect::<BTreeSet<_>>()
            .into_iter()
            .map(|ch| (ch, mic_label(&self.snapshot.channels, ch)))
            .collect();
        let dispatcher = self.dispatcher.clone();
        let add = bordered_button("add-mic")
            .label("ADD MIC")
            .small()
            .dropdown_caret(true)
            .disabled(available.is_empty())
            .dropdown_menu(move |mut menu, _, _| {
                for (ch, label) in &available {
                    let ch = *ch;
                    let dispatcher = dispatcher.clone();
                    menu = menu.item(PopupMenuItem::new(label.clone()).on_click(move |_, _, _| {
                        submit(&dispatcher, VocalEdit::Add(ch));
                    }));
                }
                menu.scrollable(true)
            });
        scene_library_panel()
            .child(panel_header_with_action("VOCAL MICS", add))
            .child(
                div()
                    .px_4()
                    .py_3()
                    .text_sm()
                    .text_color(rgb(CONSOLE_MUTED))
                    .child("Channel names come from LV1."),
            )
            .child(
                div()
                    .id("vocal-mics")
                    .relative()
                    .track_scroll(&self.mics)
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .when(setup.inputs.is_empty(), |list| {
                        list.child(
                            div()
                                .p_4()
                                .child("Store scenes in ASC, then add vocal inputs here."),
                        )
                    })
                    .children(setup.inputs.keys().map(|&ch| {
                        let label = mic_label(&self.snapshot.channels, ch);
                        div()
                            .flex()
                            .items_center()
                            .gap_3()
                            .pl_4()
                            .pr(px(SCROLLBAR_CONTENT_INSET))
                            .py_2()
                            .child(div().flex_1().min_w_0().truncate().child(label.clone()))
                            .child(
                                bordered_button(("remove-mic", ch as u64))
                                    .small()
                                    .label("×")
                                    .accessibility_label(format!("Remove {label} and its leads"))
                                    .on_click(cx.listener(move |this, _, _, _| {
                                        submit(&this.dispatcher, VocalEdit::Remove(ch));
                                    })),
                            )
                    }))
                    .child(vertical_scrollbar_overlay(&self.mics)),
            )
            .child(panel_header("FADER LEVELS"))
            .child(div().flex().gap_4().p_4().children(
                [(Field::Lead, "Lead (dB)"), (Field::Backing, "Backing (dB)")].map(
                    |(field, label)| {
                        div()
                            .flex_1()
                            .flex()
                            .flex_col()
                            .gap_2()
                            .text_color(rgb(CONSOLE_SECONDARY))
                            .child(label)
                            .child(
                                Input::new(&self.editors[&field].input)
                                    .id(label)
                                    .aria_label(label),
                            )
                    },
                ),
            ))
    }

    fn lead_selector(&self, scene: &SceneConfig, narrow: bool) -> impl IntoElement {
        let id = scene.internal_scene_id;
        let linked = scene.scene_index.is_some();
        let setup = &self.snapshot.vocals;
        let lead = setup.leads.get(&id).copied();
        let label = |ch| mic_label(&self.snapshot.channels, ch);
        let selected = lead.map(label).unwrap_or_else(|| "No lead".to_owned());
        let options: Vec<_> = std::iter::once((None, "No lead".to_owned()))
            .chain(setup.inputs.keys().map(|&ch| (Some(ch), label(ch))))
            .collect();
        let dispatcher = self.dispatcher.clone();
        bordered_button(SharedString::from(format!("vocal-lead-{id}")))
            .w(px(if narrow { 160. } else { 224. }))
            .dropdown_caret(true)
            .accessibility_label(format!("Lead for {}, {selected}", scene.scene_name))
            .tooltip(selected.clone())
            .label(selected)
            .disabled(setup.inputs.is_empty() || (!linked && lead.is_none()))
            .when(lead.is_some(), |b| b.text_color(rgb(ACCENT_ORANGE)))
            .dropdown_menu(move |mut menu, _, _| {
                for (ch, label) in &options {
                    let dispatcher = dispatcher.clone();
                    let ch = *ch;
                    let item = PopupMenuItem::new(label.clone())
                        .checked(lead == ch)
                        .disabled(!linked && ch.is_some())
                        .on_click(move |_, _, _| {
                            submit(&dispatcher, VocalEdit::Lead(id, ch));
                        });
                    menu = menu.item(item);
                }
                menu.min_w(px(224.)).scrollable(true)
            })
    }

    fn songs_panel(&self, plan: &VocalPlan, narrow: bool) -> impl IntoElement {
        let rows = self.snapshot.scene_configs.iter().map(|scene| {
            let id = scene.internal_scene_id;
            let warning = if scene.scene_index.is_none() {
                Some("Unlinked".to_owned())
            } else if self.snapshot.vocals.leads.contains_key(&id) && !plan.includes(id) {
                Some("Skipped · check stored inputs".to_owned())
            } else {
                plan.recall_warning(id).map(|warning| match warning {
                    VocalRecallWarning::FadersOff => {
                        "Faders off · no vocal levels recalled".to_owned()
                    }
                    VocalRecallWarning::OutOfScope(channels) => {
                        let inputs = channels
                            .iter()
                            .map(|&ch| mic_label(&self.snapshot.channels, ch))
                            .collect::<Vec<_>>()
                            .join(", ");
                        format!("Outside recall scope · {inputs}")
                    }
                })
            };
            div()
                .flex()
                .items_center()
                .gap_3()
                .pl_4()
                .pr(px(SCROLLBAR_CONTENT_INSET))
                .py_2()
                .border_b_1()
                .border_color(rgb(CONSOLE_LINE_SOFT))
                .child(
                    div()
                        .w(px(38.))
                        .font_family("Fira Code")
                        .text_color(rgb(CONSOLE_MUTED))
                        .child(format_scene_number(scene.scene_index)),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(div().truncate().child(scene.scene_name.clone()))
                        .when_some(warning, |column, text| {
                            column
                                .child(div().text_color(rgb(STATUS_WARNING)).text_sm().child(text))
                        }),
                )
                .child(self.lead_selector(scene, narrow))
        });
        let hint = "Other vocal mics get the backing level. Scenes without a lead stay unchanged.";
        div()
            .flex_1()
            .min_w_0()
            .flex()
            .flex_col()
            .bg(rgb(CONSOLE_PANEL))
            .border_1()
            .border_color(rgb(CONSOLE_LINE))
            .child(panel_header("LEAD BY SCENE"))
            .child(
                div()
                    .px_4()
                    .py_3()
                    .text_sm()
                    .text_color(rgb(CONSOLE_MUTED))
                    .child(hint),
            )
            .child(
                div()
                    .id("vocal-songs")
                    .relative()
                    .track_scroll(&self.songs)
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .when(self.snapshot.scene_configs.is_empty(), |list| {
                        list.child(div().p_4().child("No scenes loaded."))
                    })
                    .children(rows)
                    .child(vertical_scrollbar_overlay(&self.songs)),
            )
    }
}

impl Render for VocalsView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let setup = &self.snapshot.vocals;
        let plan = setup.plan(&self.snapshot.scene_configs);
        let count = plan.song_count();
        let warnings = plan.warning_count();
        let skipped = setup.leads.len() - count;
        let review = self.review.is_some();
        let summary = format!(
            "{count} scenes  ·  {} mics  ·  Lead {} dB  /  Backing {} dB",
            setup.inputs.len(),
            setup.lead_db,
            setup.backing_db
        );
        let hint = self.message.as_deref().unwrap_or(if review {
            "Replace stored faders in ASC? No LV1 changes. A later Store can overwrite these levels."
        } else {
            "Push edits ASC only. Recall scope stays unchanged. Store can overwrite these levels."
        });
        let panels = div()
            .flex()
            .flex_1()
            .min_h_0()
            .gap_3()
            .child(self.mic_panel(cx))
            .child(self.songs_panel(
                &plan,
                window.viewport_size().width < px(NARROW_WINDOW_BREAKPOINT),
            ));
        let push = bordered_button("push-vocals")
            .primary()
            .label(if review { "CONFIRM PUSH" } else { "PUSH" })
            .disabled(count == 0 || self.pushed.is_some())
            .on_click(
                cx.listener(move |this, event: &gpui_kit::ClickEvent, _, cx| {
                    if event.click_count() > 1 {
                        return;
                    }
                    this.message = None;
                    if let Some(plan) = this.review.take() {
                        this.pushed = Some(submit(&this.dispatcher, VocalEdit::Push(plan)));
                    } else {
                        this.review = Some(plan.clone());
                    }
                    cx.notify();
                }),
            );
        let cancel = bordered_button("cancel-vocals")
            .label("CANCEL")
            .on_click(cx.listener(|this, _, _, cx| {
                this.cancel_review();
                cx.notify();
            }));
        let footer = div()
            .flex()
            .items_center()
            .gap_3()
            .px_4()
            .py_3()
            .bg(rgb(CONSOLE_PANEL))
            .border_1()
            .border_color(rgb(CONSOLE_LINE))
            .child(
                div()
                    .flex_1()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(
                        div()
                            .flex()
                            .gap_3()
                            .child(summary)
                            .when(warnings > 0, |row| {
                                row.child(
                                    div()
                                        .text_color(rgb(STATUS_WARNING))
                                        .child(format!("Check recall scope ({warnings})")),
                                )
                            })
                            .when(skipped > 0, |row| {
                                row.child(
                                    div()
                                        .text_color(rgb(STATUS_WARNING))
                                        .child(format!("{skipped} skipped")),
                                )
                            }),
                    )
                    .child(
                        div()
                            .text_sm()
                            .text_color(rgb(CONSOLE_SECONDARY))
                            .child(hint.to_owned()),
                    ),
            )
            .when(review, |row| row.child(cancel))
            .child(push);
        div()
            .size_full()
            .flex()
            .flex_col()
            .gap_3()
            .child(panels)
            .child(footer)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vocal_labels_follow_input_metadata_even_with_duplicate_or_missing_names() {
        let mut channels = vec![ChannelSummary {
            group: 1,
            channel: 2,
            name: "Group".into(),
        }];
        assert_eq!(mic_label(&channels, 2), "CH 03");
        for channel in [2, 3] {
            channels.push(ChannelSummary {
                group: 0,
                channel,
                name: "  Vox  ".into(),
            });
        }
        assert_eq!(mic_label(&channels, 2), "CH 03  Vox");
        assert_eq!(mic_label(&channels, 3), "CH 04  Vox");
        channels[1].name = "Tenor".into();
        channels[2].name = "  ".into();
        assert_eq!(mic_label(&channels, 2), "CH 03  Tenor");
        assert_eq!(mic_label(&channels, 3), "CH 04");
        channels.clear();
        assert_eq!(mic_label(&channels, 2), "CH 03");
    }
}
