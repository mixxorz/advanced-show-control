use std::collections::{BTreeMap, BTreeSet};

use gpui_kit::base::FocusTrapElement as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::{Disableable as _, Selectable as _, Sizable as _};
use gpui_kit::{
    AppContext as _, Context, Entity, FocusHandle, InteractiveElement as _, IntoElement,
    MouseButton, ParentElement as _, Render, Role, ScrollHandle, SharedString,
    StatefulInteractiveElement as _, Styled as _, Subscription, TestSupportExt as _, Window, div,
    prelude::FluentBuilder as _, px, rgb,
};
use uuid::Uuid;

use super::state::{DeferredCommit, ProjectedEdit};
use crate::native_ui::CommandDispatcher;
use crate::native_ui::button::bordered_button;
use crate::native_ui::clipped_overlay::vertical_scrollbar_overlay;
use crate::native_ui::numeric_control::editable_numeric_control;
use crate::native_ui::scene_library::{
    format_scene_number, scene_library_columns, scene_library_header, scene_library_panel,
    scene_library_row,
};
use crate::native_ui::theme::{
    ACCENT_ORANGE, CONSOLE_BG, CONSOLE_CONTROL, CONSOLE_CONTROL_HOVER, CONSOLE_LINE, CONSOLE_MUTED,
    CONSOLE_PANEL, CONSOLE_PRIMARY, CONSOLE_SECONDARY, CONSOLE_SECTION, STATUS_CUED,
    STATUS_CURRENT, STATUS_WARNING,
};
use crate::projector::{AppViewState, SceneSummary};
use crate::scenes::{ChannelConfig, SceneConfig};

const GROUP_ORDER: [&str; 6] = ["Inputs", "Groups", "Aux", "Masters", "Matrix", "Link/DCAs"];

#[derive(Clone, Debug, PartialEq, Eq)]
struct PendingOverwrite {
    source_id: Uuid,
    target_index: i32,
    target_name: String,
}

#[derive(Default)]
enum OverwriteConfirmation {
    #[default]
    Closed,
    Awaiting {
        request: PendingOverwrite,
        return_focus: Option<FocusHandle>,
    },
    RestoringFocus(Option<FocusHandle>),
}

impl OverwriteConfirmation {
    fn request(&self) -> Option<&PendingOverwrite> {
        match self {
            Self::Awaiting { request, .. } => Some(request),
            _ => None,
        }
    }

    fn take_request(&mut self) -> Option<PendingOverwrite> {
        if !matches!(self, Self::Awaiting { .. }) {
            return None;
        }
        match std::mem::take(self) {
            Self::Awaiting {
                request,
                return_focus,
            } => {
                *self = Self::RestoringFocus(return_focus);
                Some(request)
            }
            _ => unreachable!("phase checked above"),
        }
    }

    fn finish_focus(&mut self) -> Option<FocusHandle> {
        match std::mem::take(self) {
            Self::RestoringFocus(focus) => focus,
            state => {
                *self = state;
                None
            }
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct SceneRowState {
    current: bool,
    cued: bool,
    selected: bool,
    unlinked: bool,
}

pub struct ScenesView {
    snapshot: AppViewState,
    scene_list_scroll: ScrollHandle,
    scope_scroll: ScrollHandle,
    dispatcher: CommandDispatcher,
    duration_input: Entity<InputState>,
    duration_identity: Option<(Uuid, u64)>,
    duration_edit: DeferredCommit,
    duration_command: ProjectedEdit<(Uuid, u64)>,
    selected_link_target: Option<SceneSummary>,
    link_search: Entity<InputState>,
    link_search_scroll: ScrollHandle,
    _link_search_subscription: Subscription,
    overwrite: OverwriteConfirmation,
    overwrite_focus: FocusHandle,
    _duration_subscription: Subscription,
}

impl ScenesView {
    pub fn new(
        snapshot: AppViewState,
        dispatcher: CommandDispatcher,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let duration_identity =
            selected_scene(&snapshot).map(|scene| (scene.internal_scene_id, scene.duration_ms));
        let duration = duration_identity.map_or(0, |(_, duration)| duration);
        let duration_input =
            cx.new(|cx| InputState::new(window, cx).default_value(format_duration(duration)));
        let subscription = cx.subscribe_in(
            &duration_input,
            window,
            |this, _, event: &InputEvent, window, cx| match event {
                InputEvent::PressEnter { .. } => this.commit_duration(window, cx),
                InputEvent::Blur => {
                    let revision = this.duration_edit.schedule();
                    cx.on_next_frame(window, move |this, window, cx| {
                        if this.duration_edit.take_scheduled(revision) {
                            this.commit_duration(window, cx);
                        }
                    });
                }
                _ => {}
            },
        );
        let link_search =
            cx.new(|cx| InputState::new(window, cx).placeholder("Scene name or number"));
        let link_search_subscription = cx.subscribe(&link_search, |this, _, event, cx| {
            if matches!(event, InputEvent::Change) {
                this.selected_link_target = None;
                this.link_search_scroll
                    .set_offset(gpui_kit::point(px(0.), px(0.)));
                cx.notify();
            }
        });

        Self {
            snapshot,
            scene_list_scroll: ScrollHandle::default(),
            scope_scroll: ScrollHandle::default(),
            dispatcher,
            duration_input,
            duration_identity,
            duration_edit: DeferredCommit::default(),
            duration_command: ProjectedEdit::default(),
            selected_link_target: None,
            link_search,
            link_search_scroll: ScrollHandle::default(),
            _link_search_subscription: link_search_subscription,
            overwrite: OverwriteConfirmation::Closed,
            overwrite_focus: cx.focus_handle(),
            _duration_subscription: subscription,
        }
    }

    pub fn modal_open(&self) -> bool {
        self.overwrite.request().is_some()
    }

    pub fn dismiss_modal(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.overwrite.take_request().is_none() {
            return false;
        }
        self.restore_overwrite_focus(window, cx);
        cx.notify();
        true
    }

    fn restore_overwrite_focus(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(focus) = self.overwrite.finish_focus() {
            focus.focus(window, cx);
        } else {
            window.blur(cx);
        }
    }

    pub fn set_snapshot(
        &mut self,
        snapshot: AppViewState,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let previous_scene_id = self.duration_identity.map(|(id, _)| id);
        let next_duration_identity =
            selected_scene(&snapshot).map(|scene| (scene.internal_scene_id, scene.duration_ms));
        let next_scene_id = next_duration_identity.map(|(id, _)| id);
        let preserve_pending_draft = preserve_pending_duration_draft(
            self.duration_command.value().copied(),
            next_duration_identity,
        );
        if self
            .duration_command
            .value()
            .is_some_and(|&(scene_id, target)| next_duration_identity == Some((scene_id, target)))
        {
            self.duration_command.clear();
        }
        if next_duration_identity != self.duration_identity {
            if !preserve_pending_draft {
                let duration = next_duration_identity.map_or(0, |(_, duration)| duration);
                self.duration_input.update(cx, |input, cx| {
                    input.set_value(format_duration(duration), window, cx)
                });
            }
            self.duration_identity = next_duration_identity;
        }

        if previous_scene_id != next_scene_id {
            self.duration_command.clear();
        }
        if previous_scene_id != next_scene_id
            || selected_scene(&snapshot).is_some_and(|scene| scene.scene_index.is_some())
        {
            self.selected_link_target = None;
            if !self.link_search.read(cx).value().is_empty() {
                self.link_search
                    .update(cx, |input, cx| input.set_value("", window, cx));
            }
        } else if self
            .selected_link_target
            .as_ref()
            .is_some_and(|target| !snapshot.scenes.contains(target))
        {
            self.selected_link_target = None;
        }
        let invalid_overwrite = self.overwrite.request().is_some_and(|pending| {
            !selected_scene(&snapshot).is_some_and(|scene| {
                scene.internal_scene_id == pending.source_id && scene.scene_index.is_none()
            }) || !snapshot.scenes.iter().any(|scene| {
                scene.index == pending.target_index && scene.name == pending.target_name
            })
        });
        if invalid_overwrite {
            self.overwrite.take_request();
            self.restore_overwrite_focus(window, cx);
        }
        self.snapshot = snapshot;
        cx.notify();
    }

    fn commit_duration(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.duration_edit.cancel();
        let Some(scene) = selected_scene(&self.snapshot) else {
            return;
        };
        let projected = scene.duration_ms;
        let scene_id = scene.internal_scene_id;
        let draft = self.duration_input.read(cx).value().to_string();
        let Some(duration_ms) = normalize_duration(&draft) else {
            self.reset_duration(projected, window, cx);
            return;
        };
        let pending_target = self
            .duration_command
            .value()
            .filter(|(pending_scene, _)| *pending_scene == scene_id)
            .map(|(_, target)| *target);
        if !duration_update_requires_dispatch(duration_ms, projected, pending_target) {
            self.reset_duration(duration_ms, window, cx);
            return;
        }
        let command_id = self.dispatch_duration(scene_id, duration_ms);
        self.duration_command
            .submit(command_id, (scene_id, duration_ms));
        self.reset_duration(duration_ms, window, cx);
    }

    fn dispatch_duration(&self, scene_id: Uuid, duration_ms: u64) -> u64 {
        self.dispatcher
            .dispatch_persisted_edit(move |commands| async move {
                commands
                    .set_scene_duration_ms(scene_id, duration_ms)
                    .await
                    .map(|_| ())
            })
    }

    pub fn command_finished(
        &mut self,
        command_id: u64,
        failed: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(&(scene_id, _)) = self.duration_command.value() else {
            return;
        };
        let discarded = self.duration_command.complete(command_id, failed);
        if discarded
            && let Some(scene) = selected_scene(&self.snapshot)
            && scene.internal_scene_id == scene_id
        {
            self.reset_duration(scene.duration_ms, window, cx);
        }
    }

    fn reset_duration(&self, duration_ms: u64, window: &mut Window, cx: &mut Context<Self>) {
        self.duration_input.update(cx, |input, cx| {
            input.set_value(format_duration(duration_ms), window, cx)
        });
    }

    fn discard_duration_draft(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.duration_edit.cancel();
        if let Some(scene) = selected_scene(&self.snapshot) {
            self.reset_duration(scene.duration_ms, window, cx);
        }
    }

    fn select_scene(&self, scene_id: Uuid) {
        self.dispatcher.dispatch_serial(move |commands| async move {
            commands.select_scene_config(scene_id).await.map(|_| ())
        });
    }

    fn render_scene_list(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let duplicate_names = duplicate_scene_names(&self.snapshot.scene_configs);
        let cued_id = cued_scene_id(&self.snapshot);
        let selected_id = selected_scene(&self.snapshot).map(|scene| scene.internal_scene_id);
        let recall_scene_id = selected_scene(&self.snapshot)
            .filter(|scene| scene.scene_index.is_some())
            .map(|scene| scene.internal_scene_id);
        let recall = bordered_button("scene-library-recall")
            .label("RECALL")
            .primary()
            .disabled(recall_scene_id.is_none())
            .on_click(cx.listener(move |this, _, _, _| {
                if let Some(scene_id) = recall_scene_id {
                    this.dispatcher.dispatch(move |commands| async move {
                        commands.recall_scene(scene_id).await.map(|_| ())
                    });
                }
            }));

        scene_library_panel()
            .child(scene_library_header(recall))
            .child(scene_library_columns())
            .when(!duplicate_names.is_empty(), |panel| {
                panel.child(
                    div()
                        .px_3()
                        .py_2()
                        .bg(rgb(CONSOLE_SECTION))
                        .border_b_1()
                        .border_color(rgb(STATUS_WARNING))
                        .text_color(rgb(STATUS_WARNING))
                        .child(format!(
                            "Duplicate scene names: {}",
                            duplicate_names.join(", ")
                        )),
                )
            })
            .child(
                div()
                    .id("scene-list")
                    .relative()
                    .track_scroll(&self.scene_list_scroll)
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .when(self.snapshot.scene_configs.is_empty(), |list| {
                        list.child(
                            div()
                                .p_4()
                                .text_color(rgb(CONSOLE_MUTED))
                                .child("No scenes loaded."),
                        )
                    })
                    .children(self.snapshot.scene_configs.iter().map(|scene| {
                        let scene_id = scene.internal_scene_id;
                        let state = row_state(
                            scene,
                            self.snapshot.current_scene.as_ref(),
                            cued_id,
                            selected_id,
                        );
                        let selection_label = if state.selected {
                            "Selected scene"
                        } else {
                            "Select scene"
                        };
                        scene_library_row(
                            SharedString::from(format!("scene-row-{scene_id}")),
                            scene,
                            row_highlight(state),
                        )
                        .accessibility_label(format!(
                            "{selection_label} {} {}",
                            format_scene_number(scene.scene_index),
                            scene.scene_name
                        ))
                        .selected(state.selected)
                        .when(state.selected, |row| row.bg(rgb(CONSOLE_CONTROL)))
                        .hover(|style| style.bg(rgb(CONSOLE_CONTROL_HOVER)))
                        .on_click(cx.listener(move |this, _, _, _| {
                            this.select_scene(scene_id);
                        }))
                    }))
                    .child(vertical_scrollbar_overlay(&self.scene_list_scroll)),
            )
    }

    fn render_editor(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(scene) = selected_scene(&self.snapshot) else {
            return div()
                .flex_1()
                .h_full()
                .flex()
                .items_center()
                .justify_center()
                .bg(rgb(CONSOLE_PANEL))
                .border_1()
                .border_color(rgb(CONSOLE_LINE))
                .text_color(rgb(CONSOLE_MUTED))
                .child("Select a scene to edit its fade settings.");
        };

        let scene_id = scene.internal_scene_id;
        let unlinked = scene.scene_index.is_none();
        let cued = cued_scene_id(&self.snapshot) == Some(scene_id);
        let current = is_current(scene, self.snapshot.current_scene.as_ref());
        let identity_color = if unlinked {
            STATUS_WARNING
        } else if current {
            STATUS_CURRENT
        } else if cued {
            STATUS_CUED
        } else {
            CONSOLE_PRIMARY
        };

        div()
            .flex_1()
            .h_full()
            .min_w_0()
            .flex()
            .flex_col()
            .gap_3()
            .child(
                div()
                    .px_5()
                    .py_3()
                    .bg(rgb(CONSOLE_BG))
                    .border_1()
                    .border_color(rgb(CONSOLE_LINE))
                    .text_xl()
                    .text_color(rgb(identity_color))
                    .child(format!(
                        "{}  {}",
                        format_scene_number(scene.scene_index),
                        scene.scene_name
                    )),
            )
            .child(self.render_actions(scene, cx))
            .when(unlinked, |editor| {
                editor.child(self.render_link_controls(scene, cx))
            })
            .child(self.render_scope(scene, cx))
            .when_some(self.overwrite.request(), |editor, pending| {
                editor.child(gpui_kit::deferred(self.render_overwrite(pending, cx)))
            })
    }

    fn render_actions(&self, scene: &SceneConfig, cx: &mut Context<Self>) -> impl IntoElement {
        let scene_id = scene.internal_scene_id;
        let unlinked = scene.scene_index.is_none();
        let clipboard = self.snapshot.scene_settings_clipboard_available;
        let duration_draft = self.duration_input.read(cx).value().to_string();
        let duration_base = normalize_duration(&duration_draft).unwrap_or(scene.duration_ms);

        div()
            .flex()
            .items_end()
            .justify_between()
            .gap_3()
            .child(
                div()
                    .flex()
                    .gap_2()
                    .child(action_button(
                        "scene-store",
                        "Store",
                        unlinked,
                        cx,
                        move |this| {
                            this.dispatcher
                                .dispatch_persisted_edit(move |commands| async move {
                                    commands.store_scene_config(scene_id).await.map(|_| ())
                                });
                        },
                    ))
                    .child(action_button(
                        "scene-copy",
                        "Copy",
                        false,
                        cx,
                        move |this| {
                            this.dispatcher.dispatch_serial(move |commands| async move {
                                commands.copy_scene_settings(scene_id).await.map(|_| ())
                            });
                        },
                    ))
                    .child(action_button(
                        "scene-paste",
                        "Paste",
                        unlinked || !clipboard,
                        cx,
                        move |this| {
                            this.dispatcher
                                .dispatch_persisted_edit(move |commands| async move {
                                    commands.paste_scene_settings(scene_id).await.map(|_| ())
                                });
                        },
                    )),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .text_color(rgb(CONSOLE_SECONDARY))
                    .child("X-FADE")
                    .child(editable_numeric_control(
                        "scene-x-fade",
                        "Scene crossfade duration",
                        &self.duration_input,
                        duration_base > 0,
                        duration_base < 120_000,
                        cx.listener(|this, _, window, cx| {
                            this.step_duration_control(-1, window, cx)
                        }),
                        cx.listener(|this, _, window, cx| {
                            this.step_duration_control(1, window, cx)
                        }),
                        cx.listener(|this, event: &gpui_kit::KeyDownEvent, window, cx| {
                            if this.overwrite.request().is_none()
                                && super::keyboard::normalized_physical_key(&event.keystroke)
                                    == "Escape"
                            {
                                this.discard_duration_draft(window, cx);
                                cx.stop_propagation();
                            }
                        }),
                    )),
            )
    }

    fn step_duration_control(
        &mut self,
        direction: i64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(scene) = selected_scene(&self.snapshot) else {
            return;
        };
        let scene_id = scene.internal_scene_id;
        let projected = scene.duration_ms;
        let draft = self.duration_input.read(cx).value().to_string();
        let next = stepped_duration(&draft, projected, direction);
        self.duration_edit.cancel();
        let pending_target = self
            .duration_command
            .value()
            .filter(|(pending_scene, _)| *pending_scene == scene_id)
            .map(|(_, target)| *target);
        if duration_update_requires_dispatch(next, projected, pending_target) {
            let command_id = self.dispatch_duration(scene_id, next);
            self.duration_command.submit(command_id, (scene_id, next));
        }
        self.reset_duration(next, window, cx);
    }

    fn render_link_controls(
        &self,
        scene: &SceneConfig,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let scene_id = scene.internal_scene_id;
        let query = self.link_search.read(cx).value().to_string();
        let targets = link_targets(&self.snapshot.scenes, &scene.scene_name, &query);
        let empty_message = if self.snapshot.scenes.is_empty() {
            "No LV1 scenes available."
        } else {
            "No scenes match your search."
        };

        div()
            .flex_shrink_0()
            .p_3()
            .flex()
            .flex_col()
            .gap_2()
            .bg(rgb(CONSOLE_SECTION))
            .border_1()
            .border_color(rgb(STATUS_WARNING))
            .child(
                div()
                    .text_color(rgb(STATUS_WARNING))
                    .child("Scene is currently unlinked"),
            )
            .child(
                Input::new(&self.link_search)
                    .id("link-scene-search")
                    .aria_label("Search LV1 scenes"),
            )
            .when(targets.is_empty(), |panel| {
                panel.child(div().text_color(rgb(CONSOLE_MUTED)).child(empty_message))
            })
            .when(!targets.is_empty(), |panel| {
                panel.child(
                    div()
                        .id("link-scene-results")
                        .relative()
                        .track_scroll(&self.link_search_scroll)
                        .max_h(px(132.))
                        .overflow_y_scroll()
                        .child(div().pr_3().flex().flex_col().gap_1().children(
                            targets.into_iter().map(|target| {
                                let selected = self.selected_link_target.as_ref() == Some(target);
                                let same_name = target
                                    .name
                                    .trim()
                                    .eq_ignore_ascii_case(scene.scene_name.trim());
                                let occupied = self
                                    .snapshot
                                    .scene_configs
                                    .iter()
                                    .any(|config| config.scene_index == Some(target.index));
                                let number = format_scene_number(Some(target.index));
                                let button = bordered_button(SharedString::from(format!(
                                    "link-target-{}",
                                    target.index
                                )))
                                .small()
                                .w_full()
                                .selected(selected)
                                .accessibility_label(format!(
                                    "{number} {}{}",
                                    target.name,
                                    if occupied { " (has fade settings)" } else { "" },
                                ))
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap_3()
                                        .w_full()
                                        .min_w_0()
                                        .child(div().font_family("Fira Code").child(number))
                                        .child(
                                            div()
                                                .flex_1()
                                                .min_w_0()
                                                .overflow_hidden()
                                                .text_ellipsis()
                                                .child(target.name.clone()),
                                        )
                                        .when(same_name, |row| {
                                            row.child(
                                                div()
                                                    .text_color(rgb(CONSOLE_SECONDARY))
                                                    .child("Same name"),
                                            )
                                        })
                                        .when(occupied, |row| {
                                            row.child(
                                                div()
                                                    .text_color(rgb(STATUS_WARNING))
                                                    .child("Has fade settings"),
                                            )
                                        }),
                                );
                                let target = target.clone();
                                button.on_click(cx.listener(move |this, _, _, cx| {
                                    this.selected_link_target = Some(target.clone());
                                    cx.notify();
                                }))
                            }),
                        ))
                        .child(vertical_scrollbar_overlay(&self.link_search_scroll)),
                )
            })
            .child(
                div()
                    .flex()
                    .gap_2()
                    .child(
                        bordered_button("link-scene")
                            .label("LINK TO SCENE")
                            .primary()
                            .small()
                            .disabled(self.selected_link_target.is_none())
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.request_link(window, cx);
                            })),
                    )
                    .child(
                        bordered_button("delete-unlinked-scene")
                            .label("DELETE")
                            .danger()
                            .small()
                            .on_click(cx.listener(move |this, _, _, _| {
                                this.dispatcher.dispatch_persisted_edit(
                                    move |commands| async move {
                                        commands.delete_scene_config(scene_id).await.map(|_| ())
                                    },
                                );
                            })),
                    ),
            )
            .when(
                self.selected_link_target.is_none() && !self.snapshot.scenes.is_empty(),
                |panel| {
                    panel.child(
                        div()
                            .text_sm()
                            .text_color(rgb(CONSOLE_MUTED))
                            .child("Select a result to enable Link to Scene."),
                    )
                },
            )
    }

    fn request_link(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(source) =
            selected_scene(&self.snapshot).filter(|scene| scene.scene_index.is_none())
        else {
            return;
        };
        let Some(target) = self
            .snapshot
            .scenes
            .iter()
            .find(|scene| Some(*scene) == self.selected_link_target.as_ref())
        else {
            return;
        };
        let source_id = source.internal_scene_id;
        let target_index = target.index;
        if self
            .snapshot
            .scene_configs
            .iter()
            .any(|config| config.scene_index == Some(target_index))
        {
            self.overwrite = OverwriteConfirmation::Awaiting {
                request: PendingOverwrite {
                    source_id,
                    target_index,
                    target_name: target.name.clone(),
                },
                return_focus: window.focused(cx),
            };
            self.overwrite_focus.focus(window, cx);
            cx.notify();
            return;
        }
        self.dispatch_link(source_id, target_index, false);
    }

    fn dispatch_link(&self, source_id: Uuid, target_index: i32, overwrite: bool) {
        self.dispatcher
            .dispatch_persisted_edit(move |commands| async move {
                commands
                    .link_scene_config(source_id, target_index, overwrite)
                    .await
                    .map(|_| ())
            });
    }

    /// @cc [owner:mixxorz,label:accessibility] overwrite-modal-focus
    /// While pending overwrite confirmation, the overlay MUST expose a named dialog, own keyboard
    /// focus, and trap focus within its controls until dismissed or confirmed.
    fn render_overwrite(
        &self,
        pending: &PendingOverwrite,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let source_name = selected_scene(&self.snapshot)
            .map(|scene| scene.scene_name.as_str())
            .unwrap_or("Unknown");
        div()
            .id("scene-overwrite-overlay")
            .role(Role::Dialog)
            .aria_label("Overwrite existing fade settings")
            .test_support()
            .absolute()
            .inset_0()
            .flex()
            .items_center()
            .justify_center()
            .bg(rgb(0x000000).opacity(0.78))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
            .on_key_down(cx.listener(|this, event: &gpui_kit::KeyDownEvent, window, cx| {
                if super::keyboard::normalized_physical_key(&event.keystroke) == "Escape" {
                    this.dismiss_modal(window, cx);
                    cx.stop_propagation();
                }
            }))
            .focus_trap("scene-overwrite", &self.overwrite_focus)
            .child(
                div()
                    .w(px(480.))
                    .p_6()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .bg(rgb(CONSOLE_PANEL))
                    .border_1()
                    .border_color(rgb(CONSOLE_LINE))
                    .child(
                        div()
                            .text_lg()
                            .text_color(rgb(CONSOLE_PRIMARY))
                            .child("OVERWRITE EXISTING FADE SETTINGS?"),
                    )
                    .child(
                        div().text_color(rgb(CONSOLE_SECONDARY)).child(format!(
                            "{} {} already has fade settings. Continue to replace them with the fade settings from {}?",
                            format_scene_number(Some(pending.target_index)),
                            pending.target_name,
                            source_name
                        )),
                    )
                    .child(
                        div().text_color(rgb(CONSOLE_SECONDARY)).child(
                            "Existing cues may lose their scene link, and any lead assignment on the replaced fade is removed. The LV1 scene is unchanged.",
                        ),
                    )
                    .child(
                        div()
                            .flex()
                            .justify_end()
                            .gap_2()
                            .child(
                                bordered_button("cancel-overwrite")
                                    .label("CANCEL")
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.overwrite.take_request();
                                        this.restore_overwrite_focus(window, cx);
                                        cx.notify();
                                    })),
                            )
                            .child(
                                bordered_button("confirm-overwrite")
                                    .label("OVERWRITE")
                                    .danger()
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.confirm_overwrite(window, cx);
                                    })),
                            ),
                    ),
            )
    }

    fn confirm_overwrite(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(pending) = self.overwrite.take_request() else {
            return;
        };
        let exact_target_exists =
            self.snapshot.scenes.iter().any(|scene| {
                scene.index == pending.target_index && scene.name == pending.target_name
            });
        let exact_source_exists = selected_scene(&self.snapshot).is_some_and(|scene| {
            scene.internal_scene_id == pending.source_id && scene.scene_index.is_none()
        });
        if exact_target_exists && exact_source_exists {
            let conflict = self
                .snapshot
                .scene_configs
                .iter()
                .any(|scene| scene.scene_index == Some(pending.target_index));
            self.dispatch_link(pending.source_id, pending.target_index, conflict);
        }
        self.restore_overwrite_focus(window, cx);
        cx.notify();
    }

    fn render_scope(&self, scene: &SceneConfig, cx: &mut Context<Self>) -> impl IntoElement {
        if scene.channel_configs.is_empty() {
            return div()
                .flex_1()
                .p_6()
                .bg(rgb(CONSOLE_PANEL))
                .border_1()
                .border_color(rgb(CONSOLE_LINE))
                .text_color(rgb(CONSOLE_MUTED))
                .child(
                    "Store this scene from the current LV1 state before selecting channel scope.",
                );
        }

        let scene_id = scene.internal_scene_id;
        let scoped: BTreeSet<(i32, i32)> = scene
            .scoped_channels
            .iter()
            .map(|channel| (channel.group, channel.channel))
            .collect();
        let (all_scoped, none_scoped) = aggregate_scope(&scene.channel_configs, &scoped);
        let groups = grouped_channels(&scene.channel_configs);
        let faders = scene.scope_toggles.faders;
        let pan = scene.scope_toggles.pan;

        div()
            .flex_1()
            .min_h_0()
            .p_4()
            .flex()
            .flex_col()
            .gap_3()
            .bg(rgb(CONSOLE_PANEL))
            .border_1()
            .border_color(rgb(CONSOLE_LINE))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .border_b_1()
                    .border_color(rgb(CONSOLE_LINE))
                    .pb_3()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .text_lg()
                            .text_color(rgb(CONSOLE_PRIMARY))
                            .child("SCOPE")
                            .child(scope_toggle(
                                "scope-faders",
                                "Faders",
                                faders,
                                cx,
                                move |this| {
                                    this.dispatcher.dispatch_persisted_edit(
                                        move |commands| async move {
                                            commands
                                                .set_scene_scope_faders_enabled(scene_id, !faders)
                                                .await
                                                .map(|_| ())
                                        },
                                    );
                                },
                            ))
                            .child(scope_toggle("scope-pan", "Pan", pan, cx, move |this| {
                                this.dispatcher.dispatch_persisted_edit(
                                    move |commands| async move {
                                        commands
                                            .set_scene_scope_pan_enabled(scene_id, !pan)
                                            .await
                                            .map(|_| ())
                                    },
                                );
                            })),
                    )
                    .child(
                        div()
                            .flex()
                            .gap_2()
                            .child(scope_toggle(
                                "scope-all",
                                "All",
                                all_scoped,
                                cx,
                                move |this| {
                                    this.dispatcher.dispatch_persisted_edit(
                                        move |commands| async move {
                                            commands
                                                .set_all_channels_scoped(scene_id, true)
                                                .await
                                                .map(|_| ())
                                        },
                                    );
                                },
                            ))
                            .child(scope_toggle(
                                "scope-none",
                                "None",
                                none_scoped,
                                cx,
                                move |this| {
                                    this.dispatcher.dispatch_persisted_edit(
                                        move |commands| async move {
                                            commands
                                                .set_all_channels_scoped(scene_id, false)
                                                .await
                                                .map(|_| ())
                                        },
                                    );
                                },
                            )),
                    ),
            )
            .child(
                div()
                    .id("channel-scope-grid")
                    .relative()
                    .track_scroll(&self.scope_scroll)
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .children(groups.into_iter().map(|(group_name, channels)| {
                        div()
                            .mb_3()
                            .child(
                                div()
                                    .mb_2()
                                    .text_color(rgb(CONSOLE_SECONDARY))
                                    .child(group_name),
                            )
                            .child(div().flex().flex_wrap().gap_2().children(
                                channels.into_iter().map(|channel| {
                                    let active = scoped.contains(&(channel.group, channel.channel));
                                    let group = channel.group;
                                    let channel_number = channel.channel;
                                    bordered_button(SharedString::from(format!(
                                        "scope-channel-{group}-{channel_number}"
                                    )))
                                    .label(channel_label(group, channel_number))
                                    .tooltip(channel_tooltip(channel, &self.snapshot))
                                    .w(px(56.))
                                    .h(px(36.))
                                    .when(active, |button| button.primary())
                                    .selected(active)
                                    .on_click(cx.listener(move |this, _, _, _| {
                                        this.dispatcher.dispatch_persisted_edit(
                                            move |commands| async move {
                                                commands
                                                    .set_channel_scoped(
                                                        scene_id,
                                                        group,
                                                        channel_number,
                                                        !active,
                                                    )
                                                    .await
                                                    .map(|_| ())
                                            },
                                        );
                                    }))
                                }),
                            ))
                    }))
                    .child(vertical_scrollbar_overlay(&self.scope_scroll)),
            )
    }
}

impl Render for ScenesView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .relative()
            .size_full()
            .flex()
            .gap_3()
            .bg(rgb(CONSOLE_BG))
            .text_color(rgb(CONSOLE_PRIMARY))
            .child(self.render_scene_list(cx))
            .child(self.render_editor(cx))
    }
}

fn action_button(
    id: &'static str,
    label: &'static str,
    disabled: bool,
    cx: &mut Context<ScenesView>,
    handler: impl Fn(&ScenesView) + 'static,
) -> Button {
    bordered_button(id)
        .label(label.to_ascii_uppercase())
        .secondary()
        .disabled(disabled)
        .on_click(cx.listener(move |this, _, _, _| handler(this)))
}

fn scope_toggle(
    id: &'static str,
    label: &'static str,
    active: bool,
    cx: &mut Context<ScenesView>,
    handler: impl Fn(&ScenesView) + 'static,
) -> Button {
    bordered_button(id)
        .label(label.to_ascii_uppercase())
        .small()
        .border_color(rgb(if active { ACCENT_ORANGE } else { CONSOLE_LINE }))
        .when(active, |button| button.primary())
        .selected(active)
        .on_click(cx.listener(move |this, _, _, _| handler(this)))
}

fn selected_scene(snapshot: &AppViewState) -> Option<&SceneConfig> {
    let selected = snapshot.selected_scene_internal_id?;
    snapshot
        .scene_configs
        .iter()
        .find(|scene| scene.internal_scene_id == selected)
}

fn cued_scene_id(snapshot: &AppViewState) -> Option<Uuid> {
    let active_list_id = snapshot.active_cue_list_id?;
    let cued_entry_id = snapshot.cued_cue_entry_id?;
    snapshot
        .cue_lists
        .iter()
        .find(|list| list.id == active_list_id)?
        .entries
        .iter()
        .find(|entry| entry.id == cued_entry_id)
        .map(|entry| entry.scene_internal_id)
}

fn is_current(scene: &SceneConfig, current: Option<&SceneSummary>) -> bool {
    current.is_some_and(|current| {
        Some(current.index) == scene.scene_index && current.name == scene.scene_name
    })
}

fn row_state(
    scene: &SceneConfig,
    current: Option<&SceneSummary>,
    cued_id: Option<Uuid>,
    selected_id: Option<Uuid>,
) -> SceneRowState {
    SceneRowState {
        current: is_current(scene, current),
        cued: cued_id == Some(scene.internal_scene_id),
        selected: selected_id == Some(scene.internal_scene_id),
        unlinked: scene.scene_index.is_none(),
    }
}

fn row_highlight(state: SceneRowState) -> Option<u32> {
    if state.unlinked {
        Some(STATUS_WARNING)
    } else if state.current {
        Some(STATUS_CURRENT)
    } else if state.cued {
        Some(STATUS_CUED)
    } else if state.selected {
        Some(ACCENT_ORANGE)
    } else {
        None
    }
}

fn duplicate_scene_names(scenes: &[SceneConfig]) -> Vec<String> {
    let mut counts = BTreeMap::new();
    for scene in scenes {
        *counts.entry(scene.scene_name.as_str()).or_insert(0usize) += 1;
    }
    counts
        .into_iter()
        .filter(|(_, count)| *count > 1)
        .map(|(name, _)| name.to_owned())
        .collect()
}

fn link_targets<'a>(
    scenes: &'a [SceneSummary],
    source_name: &str,
    query: &str,
) -> Vec<&'a SceneSummary> {
    let query = query.trim().to_lowercase();
    let number = query
        .strip_prefix('#')
        .unwrap_or(&query)
        .parse::<i32>()
        .ok();
    let mut targets: Vec<_> = scenes
        .iter()
        .filter(|target| {
            if let Some(number) = number {
                return target.index.checked_add(1) == Some(number);
            }
            let label = format!(
                "{} {}",
                format_scene_number(Some(target.index)),
                target.name.to_lowercase()
            );
            query.split_whitespace().all(|word| label.contains(word))
        })
        .collect();
    targets.sort_by_key(|target| !target.name.trim().eq_ignore_ascii_case(source_name.trim()));
    targets
}

fn normalize_duration(draft: &str) -> Option<u64> {
    let trimmed = draft.trim().trim_end_matches(['s', 'S']);
    if trimmed.is_empty() {
        return None;
    }
    let seconds: f64 = trimmed.parse().ok()?;
    if !seconds.is_finite() || seconds < 0.0 {
        return None;
    }
    if seconds == 0.0 {
        return Some(0);
    }
    Some((seconds.clamp(0.1, 120.0) * 1000.0).round() as u64)
}

fn preserve_pending_duration_draft(
    pending: Option<(Uuid, u64)>,
    projected: Option<(Uuid, u64)>,
) -> bool {
    pending.is_some_and(|(pending_scene, pending_target)| {
        projected
            .is_some_and(|(scene, duration)| scene == pending_scene && duration != pending_target)
    })
}

fn duration_update_requires_dispatch(
    next: u64,
    projected: u64,
    pending_target: Option<u64>,
) -> bool {
    pending_target.map_or(next != projected, |pending| pending != next)
}

fn stepped_duration(draft: &str, projected: u64, direction: i64) -> u64 {
    let duration_ms = normalize_duration(draft).unwrap_or(projected);
    let next = (duration_ms as i128 + direction as i128 * 1000).max(0) as f64 / 1000.0;
    if next == 0.0 {
        0
    } else {
        (next.clamp(0.1, 120.0) * 1000.0).round() as u64
    }
}

fn format_duration(duration_ms: u64) -> String {
    format!("{:.1}s", duration_ms as f64 / 1000.0)
}

fn channel_group(group: i32) -> &'static str {
    match group {
        0 => "Inputs",
        1 => "Groups",
        2 => "Aux",
        6 => "Matrix",
        12 => "Link/DCAs",
        3 | 4 | 5 | 7 | 8 => "Masters",
        _ => "Unknown",
    }
}

fn aggregate_scope(channels: &[ChannelConfig], scoped: &BTreeSet<(i32, i32)>) -> (bool, bool) {
    (
        channels
            .iter()
            .all(|channel| scoped.contains(&(channel.group, channel.channel))),
        scoped.is_empty(),
    )
}

fn grouped_channels(channels: &[ChannelConfig]) -> Vec<(&'static str, Vec<&ChannelConfig>)> {
    let mut sorted: Vec<_> = channels.iter().collect();
    sorted.sort_by_key(|channel| (channel.group, channel.channel));

    GROUP_ORDER
        .into_iter()
        .filter_map(|name| {
            let matching: Vec<_> = sorted
                .iter()
                .copied()
                .filter(|channel| channel_group(channel.group) == name)
                .collect();
            (!matching.is_empty()).then_some((name, matching))
        })
        .collect()
}

fn channel_label(group: i32, channel: i32) -> SharedString {
    match group {
        3 => "LR".into(),
        4 => "C".into(),
        5 => "M".into(),
        7 => "CUE".into(),
        8 => "TB".into(),
        _ => (channel + 1).to_string().into(),
    }
}

fn channel_tooltip(channel: &ChannelConfig, snapshot: &AppViewState) -> String {
    let name = snapshot
        .channels
        .iter()
        .find(|entry| entry.group == channel.group && entry.channel == channel.channel)
        .map(|entry| entry.name.as_str())
        .unwrap_or("Unknown");
    let mut pan = Vec::new();
    if let Some(value) = channel.pan {
        pan.push(format!("pan {value:.1}"));
    }
    if let Some(value) = channel.balance {
        pan.push(format!("balance {value:.1}"));
    }
    if let Some(value) = channel.width {
        pan.push(format!("width {value:.1}"));
    }
    let pan = if pan.is_empty() {
        "No pan values".to_owned()
    } else {
        pan.join(" · ")
    };
    format!(
        "{} · {:.1} dB · {}",
        name,
        channel.fader_db.unwrap_or(0.0),
        pan
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scenes::SceneScopeToggles;

    fn scene(id: Uuid, index: Option<i32>, name: &str) -> SceneConfig {
        SceneConfig {
            internal_scene_id: id,
            scene_index: index,
            scene_name: name.to_owned(),
            duration_ms: 1000,
            channel_configs: vec![],
            scoped_channels: vec![],
            scope_toggles: SceneScopeToggles::default(),
        }
    }

    #[test]
    fn relinking_surfaces_matching_names_and_filters_by_console_number_or_name() {
        let console = [
            SceneSummary {
                index: 0,
                name: "Opening".into(),
            },
            SceneSummary {
                index: 19,
                name: "[SETUP] CANTATA START".into(),
            },
            SceneSummary {
                index: 20,
                name: "[SETUP] Cantata Reset".into(),
            },
            SceneSummary {
                index: 34,
                name: "[SETUP] Cantata Start".into(),
            },
        ];
        let slots = |query| {
            link_targets(&console, "[SETUP] Cantata Start", query)
                .into_iter()
                .map(|scene| scene.index + 1)
                .collect::<Vec<_>>()
        };
        assert_eq!(slots(""), vec![20, 35, 1, 21]);
        assert_eq!(slots("020"), vec![20]);
        assert_eq!(slots("20"), vec![20]);
        assert_eq!(slots("#020"), vec![20]);
        assert_eq!(slots("cantata reset"), vec![21]);
        assert_eq!(slots("  CANTATA start  "), vec![20, 35]);
        assert!(slots("never matches").is_empty());
    }

    #[test]
    fn duration_normalization_matches_scene_editor_contract() {
        assert_eq!(normalize_duration("0s"), Some(0));
        assert_eq!(normalize_duration(".01"), Some(100));
        assert_eq!(normalize_duration("1.2346s"), Some(1235));
        assert_eq!(normalize_duration("999"), Some(120_000));
        assert_eq!(normalize_duration("-1"), None);
        assert_eq!(normalize_duration("NaN"), None);
        assert_eq!(normalize_duration(""), None);
    }

    #[test]
    fn duration_updates_do_not_repeat_an_identical_pending_target() {
        assert!(duration_update_requires_dispatch(2_000, 1_000, None));
        assert!(!duration_update_requires_dispatch(1_000, 1_000, None));
        assert!(!duration_update_requires_dispatch(
            2_000,
            1_000,
            Some(2_000)
        ));
        assert!(duration_update_requires_dispatch(3_000, 1_000, Some(2_000)));
        assert!(duration_update_requires_dispatch(1_000, 1_000, Some(2_000)));
    }

    #[test]
    fn duration_steps_use_the_typed_draft_as_their_base() {
        let first = stepped_duration("1.0s", 1_000, 1);
        let second = stepped_duration(&format_duration(first), 1_000, 1);

        assert_eq!(first, 2_000);
        assert_eq!(second, 3_000);
        assert_eq!(stepped_duration("invalid", 1_000, -1), 0);
        assert!(!duration_update_requires_dispatch(
            2_000,
            1_000,
            Some(2_000)
        ));
    }

    #[test]
    fn intermediate_duration_projection_preserves_the_latest_pending_draft() {
        let scene_id = Uuid::new_v4();
        let other_scene_id = Uuid::new_v4();

        assert!(preserve_pending_duration_draft(
            Some((scene_id, 3_000)),
            Some((scene_id, 2_000)),
        ));
        assert!(!preserve_pending_duration_draft(
            Some((scene_id, 3_000)),
            Some((scene_id, 3_000)),
        ));
        assert!(!preserve_pending_duration_draft(
            Some((scene_id, 3_000)),
            Some((other_scene_id, 2_000)),
        ));
    }

    #[test]
    fn current_scene_requires_exact_index_and_name() {
        let id = Uuid::new_v4();
        let config = scene(id, Some(3), "Verse");
        assert!(is_current(
            &config,
            Some(&SceneSummary {
                index: 3,
                name: "Verse".into()
            })
        ));
        assert!(!is_current(
            &config,
            Some(&SceneSummary {
                index: 3,
                name: "Chorus".into()
            })
        ));
    }

    #[test]
    fn duplicate_names_are_case_sensitive_unique_and_sorted() {
        let scenes = vec![
            scene(Uuid::new_v4(), Some(0), "Zulu"),
            scene(Uuid::new_v4(), Some(1), "Alpha"),
            scene(Uuid::new_v4(), Some(2), "Zulu"),
            scene(Uuid::new_v4(), Some(3), "Alpha"),
            scene(Uuid::new_v4(), Some(4), "alpha"),
        ];
        assert_eq!(duplicate_scene_names(&scenes), ["Alpha", "Zulu"]);
    }

    #[test]
    fn grouped_channels_are_sorted_and_omit_unknown_groups() {
        let channels = vec![
            channel_config(1, 4),
            channel_config(0, 3),
            channel_config(99, 0),
            channel_config(1, 1),
            channel_config(0, 2),
        ];

        let ordered: Vec<_> = grouped_channels(&channels)
            .into_iter()
            .flat_map(|(_, channels)| {
                channels
                    .into_iter()
                    .map(|channel| (channel.group, channel.channel))
            })
            .collect();

        assert_eq!(ordered, [(0, 2), (0, 3), (1, 1), (1, 4)]);
    }

    fn channel_config(group: i32, channel: i32) -> ChannelConfig {
        ChannelConfig {
            group,
            channel,
            fader_db: None,
            pan: None,
            balance: None,
            width: None,
            pan_mode: None,
        }
    }

    #[test]
    fn aggregate_scope_distinguishes_all_partial_and_none_with_duplicate_and_extraneous_pairs() {
        let configs = [channel_config(0, 0), channel_config(0, 1)];
        for (pairs, expected) in [
            (vec![(0, 0), (0, 0), (0, 1), (9, 9)], (true, false)),
            (vec![(0, 0), (0, 0), (9, 9)], (false, false)),
            (vec![(9, 9)], (false, false)),
            (vec![], (false, true)),
        ] {
            assert_eq!(
                aggregate_scope(&configs, &pairs.into_iter().collect()),
                expected
            );
        }
        assert_eq!(aggregate_scope(&[], &BTreeSet::new()), (true, true));
    }
}
