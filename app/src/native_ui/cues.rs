use std::cell::RefCell;
use std::collections::HashSet;
use std::rc::Rc;

use gpui_kit::base::{Button as BaseButton, FocusTrapElement as _};
use gpui_kit::component::{
    ActiveTheme as _, Disableable, Icon, IconName, Sizable,
    button::ButtonVariants,
    input::{Input, InputEvent, InputState},
};
use gpui_kit::{
    AppContext, BoxShadow, Context, Entity, FocusHandle, Focusable as _, MouseButton, Render, Role,
    ScrollHandle, SharedString, Subscription, TestSupportExt as _, Window, div, prelude::*, px,
    rgb,
};
use uuid::Uuid;

use super::{
    CommandDispatcher,
    button::bordered_button,
    clipped_overlay::{clipped_overlay, vertical_scrollbar_overlay},
    cue_marker::CueMarker,
    cue_search::search_scenes,
    scene_library::{
        format_scene_number, scene_library_columns, scene_library_header, scene_library_panel,
        scene_library_row,
    },
    state::GoSubmissionGuard,
    theme,
};
use crate::{
    cue_lists::{CueEntry, CueList},
    projector::AppViewState,
    scenes::SceneConfig,
};

#[derive(Clone)]
struct SceneDrag {
    scene_id: Uuid,
    name: SharedString,
}

impl Render for SceneDrag {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        drag_badge("SCENE", self.name.clone())
    }
}

#[derive(Clone)]
struct CueEntryDrag {
    entry_id: Uuid,
    name: SharedString,
}

impl Render for CueEntryDrag {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        drag_badge("CUE", self.name.clone())
    }
}

#[derive(Clone)]
struct CueListDrag {
    list_id: Uuid,
    name: SharedString,
}

impl Render for CueListDrag {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        drag_badge("LIST", self.name.clone())
    }
}

fn drag_badge(kind: &'static str, name: SharedString) -> impl IntoElement {
    div()
        .flex()
        .gap_2()
        .items_center()
        .px_3()
        .py_2()
        .bg(rgb(theme::CONSOLE_SECTION))
        .border_1()
        .border_color(rgb(theme::ACCENT_ORANGE))
        .text_color(rgb(theme::CONSOLE_PRIMARY))
        .child(
            div()
                .text_xs()
                .text_color(rgb(theme::ACCENT_ORANGE))
                .child(kind),
        )
        .child(name)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum NameEditor {
    Create,
    Rename(Uuid),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ManageCommand {
    Name(NameEditor),
    Delete(Uuid),
    Activate,
    Reorder,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum CueEditorMode {
    Edit(Uuid),
    Insert,
}

enum CueEditPhase {
    Editing { error: Option<String> },
    Submitting(u64),
}

impl CueEditPhase {
    fn pending(&self) -> Option<u64> {
        match self {
            Self::Submitting(id) => Some(*id),
            Self::Editing { .. } => None,
        }
    }

    fn error(&self) -> Option<&str> {
        match self {
            Self::Editing { error } => error.as_deref(),
            Self::Submitting(_) => None,
        }
    }

    fn clear_error(&mut self) {
        if let Self::Editing { error } = self {
            *error = None;
        }
    }
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum ManagerEditor {
    #[default]
    Idle,
    Naming(NameEditor),
    Deleting(Uuid),
}

#[derive(Clone, Copy, Default)]
enum CueManager {
    #[default]
    Closed,
    Open(ManagerEditor),
    Submitting {
        command_id: u64,
        command: ManageCommand,
        editor: ManagerEditor,
    },
}

impl CueManager {
    fn is_open(self) -> bool {
        !matches!(self, Self::Closed)
    }

    fn editor(self) -> ManagerEditor {
        match self {
            Self::Closed => ManagerEditor::Idle,
            Self::Open(editor) | Self::Submitting { editor, .. } => editor,
        }
    }

    fn name_editor(self) -> Option<NameEditor> {
        match self.editor() {
            ManagerEditor::Naming(editor) => Some(editor),
            _ => None,
        }
    }

    fn pending_delete(self) -> Option<Uuid> {
        match self.editor() {
            ManagerEditor::Deleting(id) => Some(id),
            _ => None,
        }
    }

    fn pending_command(self) -> Option<(u64, ManageCommand)> {
        match self {
            Self::Submitting {
                command_id,
                command,
                ..
            } => Some((command_id, command)),
            _ => None,
        }
    }

    fn set_editor(&mut self, next: ManagerEditor) {
        match self {
            Self::Submitting { editor, .. } => *editor = next,
            _ => *self = Self::Open(next),
        }
    }

    fn clear_editor(&mut self) {
        self.set_editor(ManagerEditor::Idle);
    }

    fn submit(&mut self, command_id: u64, command: ManageCommand) {
        *self = Self::Submitting {
            command_id,
            command,
            editor: self.editor(),
        };
    }

    fn complete(&mut self, command_id: u64) -> Option<ManageCommand> {
        match *self {
            Self::Submitting {
                command_id: expected,
                command,
                editor,
            } if expected == command_id => {
                *self = Self::Open(editor);
                Some(command)
            }
            _ => None,
        }
    }
}

enum CueEditorTarget {
    Existing(Uuid),
    Insertion(CueMarker),
}

impl CueEditorTarget {
    fn mode(&self) -> CueEditorMode {
        match self {
            Self::Existing(id) => CueEditorMode::Edit(*id),
            Self::Insertion(_) => CueEditorMode::Insert,
        }
    }

    fn marker(&self) -> Option<&CueMarker> {
        match self {
            Self::Existing(_) => None,
            Self::Insertion(marker) => Some(marker),
        }
    }

    fn marker_mut(&mut self) -> Option<&mut CueMarker> {
        match self {
            Self::Existing(_) => None,
            Self::Insertion(marker) => Some(marker),
        }
    }
}

struct CueEditor {
    list_id: Uuid,
    target: CueEditorTarget,
    highlighted: usize,
    phase: CueEditPhase,
    drag_commands: HashSet<u64>,
}

pub struct CueListsView {
    snapshot: AppViewState,
    dispatcher: CommandDispatcher,
    go_submissions: Rc<RefCell<GoSubmissionGuard>>,
    selected_entry_id: Option<Uuid>,
    hovered_gap: Option<usize>,
    library_scroll: ScrollHandle,
    entries_scroll: ScrollHandle,
    manager_scroll: ScrollHandle,
    manager: CueManager,
    manage_focus: FocusHandle,
    nested_focus: FocusHandle,
    manage_return_focus: Option<FocusHandle>,
    name_input: Entity<InputState>,
    _name_input_subscription: Subscription,
    cue_editor: Option<CueEditor>,
    cue_focus: FocusHandle,
    editor_focus: FocusHandle,
    cue_input: Entity<InputState>,
    _cue_input_subscription: Subscription,
}

impl CueListsView {
    pub(super) fn new(
        snapshot: AppViewState,
        dispatcher: CommandDispatcher,
        go_submissions: Rc<RefCell<GoSubmissionGuard>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let name_input = cx.new(|cx| InputState::new(window, cx));
        let name_input_subscription =
            cx.subscribe(&name_input, |this, _, event: &InputEvent, cx| match event {
                InputEvent::PressEnter { .. } => this.submit_name_editor(cx),
                InputEvent::Change => cx.notify(),
                InputEvent::Focus | InputEvent::Blur => {}
            });
        let cue_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("Scene name or number…"));
        let cue_input_subscription =
            cx.subscribe(&cue_input, |this, _, event: &InputEvent, cx| match event {
                InputEvent::PressEnter { .. } => this.submit_cue_editor(cx),
                InputEvent::Change => {
                    if let Some(editor) = &mut this.cue_editor {
                        editor.highlighted = 0;
                        editor.phase.clear_error();
                    }
                    cx.notify();
                }
                InputEvent::Focus | InputEvent::Blur => {}
            });
        Self {
            snapshot,
            dispatcher,
            go_submissions,
            selected_entry_id: None,
            hovered_gap: None,
            library_scroll: ScrollHandle::default(),
            entries_scroll: ScrollHandle::default(),
            manager_scroll: ScrollHandle::default(),
            manager: CueManager::Closed,
            manage_focus: cx.focus_handle(),
            nested_focus: cx.focus_handle(),
            manage_return_focus: None,
            name_input,
            _name_input_subscription: name_input_subscription,
            cue_editor: None,
            cue_focus: cx.focus_handle(),
            editor_focus: cx.focus_handle(),
            cue_input,
            _cue_input_subscription: cue_input_subscription,
        }
    }

    pub fn editor_open(&self) -> bool {
        self.cue_editor.is_some()
    }

    pub fn editor_focused(&self, window: &Window, cx: &gpui_kit::App) -> bool {
        self.cue_editor.is_some() && self.cue_input.read(cx).focus_handle(cx).is_focused(window)
    }

    fn close_cue_editor(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.editor_focus.contains_focused(window, cx) {
            self.cue_focus.focus(window, cx);
        }
        self.cue_editor = None;
        self.hovered_gap = None;
        cx.notify();
    }

    pub fn editor_key(&mut self, key: &str, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(editor) = &mut self.cue_editor else {
            return false;
        };
        match key {
            "Escape" => {
                if editor.phase.pending().is_none() {
                    self.close_cue_editor(window, cx);
                }
                true
            }
            "ArrowUp" => {
                editor.highlighted = editor.highlighted.saturating_sub(1);
                cx.notify();
                true
            }
            "ArrowDown" => {
                let query = self.cue_input.read(cx).value().to_string();
                let preferred = match editor.target.mode() {
                    CueEditorMode::Edit(id) => active_cue_list(&self.snapshot)
                        .and_then(|list| list.entries.iter().find(|entry| entry.id == id))
                        .map(|entry| entry.scene_internal_id),
                    CueEditorMode::Insert => None,
                };
                let count = search_scenes(&self.snapshot.scene_configs, &query, preferred).len();
                editor.highlighted = (editor.highlighted + 1).min(count.saturating_sub(1));
                cx.notify();
                true
            }
            _ => false,
        }
    }

    pub fn modal_open(&self) -> bool {
        self.manager.is_open()
    }

    pub fn dismiss_modal(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if !self.manager.is_open() {
            return false;
        }
        if self.manager.pending_command().is_some() {
            return true;
        }
        if self.manager.editor() != ManagerEditor::Idle {
            self.manager.clear_editor();
            self.manage_focus.focus(window, cx);
            cx.notify();
            return true;
        }
        self.close_manager(window, cx);
        true
    }

    fn close_manager(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.manager = CueManager::Closed;
        if let Some(focus) = self.manage_return_focus.take() {
            focus.focus(window, cx);
        } else {
            window.blur(cx);
        }
        cx.notify();
    }

    pub fn set_snapshot(
        &mut self,
        snapshot: AppViewState,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let nested_editor_was_open =
            self.manager.pending_delete().is_some() || self.manager.name_editor().is_some();
        self.snapshot = snapshot;
        if let Some(editor) = &mut self.cue_editor {
            let list = active_cue_list(&self.snapshot);
            if list.is_none_or(|list| list.id != editor.list_id ||
                matches!(editor.target.mode(), CueEditorMode::Edit(id) if !list.entries.iter().any(|entry| entry.id == id))) {
                self.close_cue_editor(window, cx);
            } else if let (Some(marker), Some(list)) = (editor.target.marker_mut(), list) {
                marker.reconcile(&list.entries.iter().map(|entry| entry.id).collect::<Vec<_>>());
            }
        }
        if self
            .selected_entry_id
            .is_some_and(|id| !self.active_entries().iter().any(|entry| entry.id == id))
        {
            self.selected_entry_id = None;
        }
        if self
            .manager
            .pending_delete()
            .is_some_and(|id| !self.snapshot.cue_lists.iter().any(|list| list.id == id))
        {
            self.manager.clear_editor();
        }
        if matches!(self.manager.name_editor(), Some(NameEditor::Rename(id)) if !self.snapshot.cue_lists.iter().any(|list| list.id == id))
        {
            self.manager.clear_editor();
        }
        if self.manager.is_open()
            && nested_editor_was_open
            && self.manager.pending_delete().is_none()
            && self.manager.name_editor().is_none()
        {
            self.manage_focus.focus(window, cx);
        }
        cx.notify();
    }

    fn manager_controls_inert(&self) -> bool {
        manager_controls_inert(
            self.manager.name_editor(),
            self.manager.pending_delete(),
            self.manager.pending_command(),
        )
    }

    fn active_list(&self) -> Option<&CueList> {
        active_cue_list(&self.snapshot)
    }

    fn active_entries(&self) -> &[CueEntry] {
        self.active_list()
            .map_or(&[], |list| list.entries.as_slice())
    }

    pub fn command_finished(
        &mut self,
        command_id: u64,
        failed: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(editor) = &mut self.cue_editor
            && editor.drag_commands.remove(&command_id)
            && failed
            && let Some(marker) = editor.target.marker_mut()
        {
            marker.clear_pending();
            cx.notify();
        }
        if let Some(editor) = &mut self.cue_editor
            && editor.phase.pending() == Some(command_id)
        {
            if failed {
                if let Some(marker) = editor.target.marker_mut() {
                    marker.clear_pending();
                }
                editor.phase = CueEditPhase::Editing {
                    error: Some("Could not save cue edit. Please retry.".into()),
                };
            } else {
                self.close_cue_editor(window, cx);
            }
            cx.notify();
            return;
        }
        let Some(command) = self.manager.complete(command_id) else {
            return;
        };
        if !failed {
            match command {
                ManageCommand::Name(editor) if self.manager.name_editor() == Some(editor) => {
                    self.manager.clear_editor();
                    self.manage_focus.focus(window, cx);
                }
                ManageCommand::Delete(id) if self.manager.pending_delete() == Some(id) => {
                    self.manager.clear_editor();
                    self.manage_focus.focus(window, cx);
                }
                ManageCommand::Activate => {
                    self.manage_focus.focus(window, cx);
                }
                ManageCommand::Reorder => {}
                _ => {}
            }
        }
        cx.notify();
    }

    fn open_cue_editor(
        &mut self,
        mode: CueEditorMode,
        index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(list) = self.active_list() else {
            return;
        };
        let list_id = list.id;
        let value = match mode {
            CueEditorMode::Edit(id) => list
                .entries
                .iter()
                .find(|entry| entry.id == id)
                .and_then(|entry| scene_by_id(&self.snapshot, entry.scene_internal_id))
                .map_or("", |scene| scene.scene_name.as_str())
                .to_string(),
            CueEditorMode::Insert => String::new(),
        };
        let target = match mode {
            CueEditorMode::Edit(id) => CueEditorTarget::Existing(id),
            CueEditorMode::Insert => CueEditorTarget::Insertion(CueMarker::new(
                &list
                    .entries
                    .iter()
                    .map(|entry| entry.id)
                    .collect::<Vec<_>>(),
                index,
            )),
        };
        if let Some(marker) = target.marker() {
            // The insertion editor replaces a gap in the alternating gap/row layout.
            // GPUI measures the expanded editor during prepaint and reveals it once.
            self.entries_scroll.scroll_to_item(marker.index() * 2);
        }
        self.hovered_gap = None;
        self.cue_editor = Some(CueEditor {
            list_id,
            target,
            highlighted: 0,
            phase: CueEditPhase::Editing { error: None },
            drag_commands: HashSet::new(),
        });
        self.cue_input.update(cx, |input, cx| {
            input.set_value(value, window, cx);
            input.select_all(window, cx);
            input.focus(window, cx);
        });
        cx.notify();
    }

    fn editor_order_pending(&self) -> bool {
        self.cue_editor
            .as_ref()
            .and_then(|editor| editor.target.marker())
            .is_some_and(CueMarker::is_pending)
    }

    fn submit_cue_editor(&mut self, cx: &mut Context<Self>) {
        if self.editor_order_pending() {
            return;
        }
        let Some(editor) = &self.cue_editor else {
            return;
        };
        if editor.phase.pending().is_some() {
            return;
        }
        let query = self.cue_input.read(cx).value().to_string();
        let preferred = match editor.target.mode() {
            CueEditorMode::Edit(id) => self
                .active_entries()
                .iter()
                .find(|entry| entry.id == id)
                .map(|entry| entry.scene_internal_id),
            CueEditorMode::Insert => None,
        };
        let Some(scene_id) = search_scenes(&self.snapshot.scene_configs, &query, preferred)
            .get(editor.highlighted)
            .copied()
        else {
            return;
        };
        let list_id = editor.list_id;
        let mode = editor.target.mode();
        let index = editor.target.marker().map(CueMarker::index);
        let order: Vec<_> = self.active_entries().iter().map(|entry| entry.id).collect();
        let command_id = match mode {
            CueEditorMode::Edit(entry_id) => {
                self.dispatcher
                    .dispatch_persisted_edit(move |commands| async move {
                        commands
                            .edit_cue_entry(list_id, entry_id, scene_id)
                            .await
                            .map(|_| ())
                    })
            }
            CueEditorMode::Insert => {
                self.dispatcher
                    .dispatch_persisted_edit(move |commands| async move {
                        commands
                            .insert_cue_entry(list_id, scene_id, index.unwrap_or(0), order)
                            .await
                            .map(|_| ())
                    })
            }
        };
        if let Some(editor) = &mut self.cue_editor {
            editor.phase = CueEditPhase::Submitting(command_id);
        }
        cx.notify();
    }

    fn submit_name_editor(&mut self, cx: &mut Context<Self>) {
        if self.manager.pending_command().is_some() {
            return;
        }
        let Some(editor) = self.manager.name_editor() else {
            return;
        };
        let Some(name) = valid_name_editor_value(
            editor,
            self.name_input.read(cx).value().as_ref(),
            &self.snapshot.cue_lists,
        ) else {
            return;
        };
        let command_id = match editor {
            NameEditor::Create => {
                self.dispatcher
                    .dispatch_persisted_edit(move |commands| async move {
                        commands.create_cue_list(name).await.map(|_| ())
                    })
            }
            NameEditor::Rename(id) => {
                self.dispatcher
                    .dispatch_persisted_edit(move |commands| async move {
                        commands.rename_cue_list(id, name).await.map(|_| ())
                    })
            }
        };
        self.manager.submit(command_id, ManageCommand::Name(editor));
        cx.notify();
    }

    fn activate_cue_list(&mut self, id: Uuid, cx: &mut Context<Self>) {
        if self.manager_controls_inert() {
            return;
        }
        if self.snapshot.active_cue_list_id != Some(id) {
            let command_id = self
                .dispatcher
                .dispatch_persisted_edit(move |commands| async move {
                    commands.set_active_cue_list(Some(id)).await.map(|_| ())
                });
            self.manager.submit(command_id, ManageCommand::Activate);
        }
        cx.notify();
    }

    pub fn cue_selected(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(entry_id) = self.selected_entry_id else {
            return false;
        };
        if !self
            .active_entries()
            .iter()
            .any(|entry| entry.id == entry_id)
        {
            self.selected_entry_id = None;
            cx.notify();
            return false;
        }
        self.cue(entry_id, cx);
        true
    }

    fn cue(&mut self, entry_id: Uuid, cx: &mut Context<Self>) {
        if !self
            .active_entries()
            .iter()
            .any(|entry| entry.id == entry_id)
        {
            return;
        }
        self.dispatcher
            .dispatch_persisted_edit(move |commands| async move {
                commands.cue_entry(Some(entry_id)).await.map(|_| ())
            });
        self.selected_entry_id = None;
        cx.notify();
    }

    pub(super) fn go_submitted(&mut self, cx: &mut Context<Self>) {
        self.selected_entry_id = None;
        cx.notify();
    }

    fn render_scene_library(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let scenes = self.snapshot.scene_configs.clone();
        let recall_scene_id = selected_scene_config(&self.snapshot)
            .filter(|scene| scene.scene_index.is_some())
            .map(|scene| scene.internal_scene_id);
        let recall = bordered_button("cue-scene-library-recall")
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
            .child(
                div()
                    .id("cue-scene-library")
                    .relative()
                    .track_scroll(&self.library_scroll)
                    .flex_1()
                    .overflow_y_scroll()
                    .children(
                        scenes
                            .into_iter()
                            .map(|scene| self.render_scene_row(scene, cx)),
                    )
                    .child(vertical_scrollbar_overlay(&self.library_scroll)),
            )
    }

    fn render_scene_row(&self, scene: SceneConfig, cx: &mut Context<Self>) -> gpui_kit::AnyElement {
        let current = self.snapshot.current_scene.as_ref().is_some_and(|current| {
            scene.scene_index == Some(current.index) && scene.scene_name == current.name
        });
        let scene_id = scene.internal_scene_id;
        let selected = self.snapshot.selected_scene_internal_id == Some(scene_id);
        let name: SharedString = scene.scene_name.clone().into();
        let selection_label = if selected {
            "Selected scene"
        } else {
            "Select scene"
        };
        scene_library_row(
            SharedString::from(format!("cue-scene-{scene_id}")),
            &scene,
            if current {
                Some(theme::STATUS_CURRENT)
            } else if selected {
                Some(theme::ACCENT_ORANGE)
            } else {
                None
            },
        )
        .accessibility_label(format!(
            "{selection_label} {} {}",
            format_scene_number(scene.scene_index),
            scene.scene_name
        ))
        .selected(selected)
        .when(selected, |row| row.bg(rgb(theme::CONSOLE_CONTROL)))
        .hover(|style| style.bg(rgb(theme::CONSOLE_CONTROL_HOVER)))
        .on_click(cx.listener(move |this, _, _, _| {
            this.dispatcher.dispatch_serial(move |commands| async move {
                commands.select_scene_config(scene_id).await.map(|_| ())
            });
        }))
        .on_drag(SceneDrag { scene_id, name }, |payload, _, _, cx| {
            cx.new(|_| payload.clone())
        })
        .into_any_element()
    }

    fn render_cue_pane(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let list = self.active_list().cloned();
        let title = list.as_ref().map_or_else(
            || "NO ACTIVE CUE LIST".to_string(),
            |list| list.name.clone(),
        );
        let selected = self.selected_entry_id.filter(|id| {
            list.as_ref()
                .is_some_and(|list| list.entries.iter().any(|entry| entry.id == *id))
        });
        let entity = cx.entity();
        let cue_button = bordered_button("cue-selected")
            .small()
            .label("CUE")
            .disabled(selected.is_none())
            .on_click(move |_, _, cx| {
                if let Some(id) = selected {
                    entity.update(cx, |this, cx| this.cue(id, cx));
                }
            });
        let entity = cx.entity();
        let manage = bordered_button("manage-cue-lists")
            .small()
            .label("MANAGE CUE LISTS")
            .on_click(move |_, window, cx| {
                entity.update(cx, |this, cx| {
                    this.manage_return_focus = window.focused(cx);
                    this.manager = CueManager::Open(ManagerEditor::Idle);
                    this.manage_focus.focus(window, cx);
                    cx.notify();
                });
            });

        div()
            .track_focus(&self.cue_focus)
            .h_full()
            .flex_1()
            .min_w_0()
            .flex()
            .flex_col()
            .bg(rgb(theme::CONSOLE_PANEL))
            .border_1()
            .border_color(rgb(theme::CONSOLE_LINE))
            .child(
                div()
                    .h(px(54.))
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .px_4()
                    .border_b_1()
                    .border_color(rgb(theme::CONSOLE_LINE))
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .font_family("Fira Code")
                            .text_lg()
                            .text_color(rgb(theme::ACCENT_ORANGE))
                            .child(title),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_shrink_0()
                            .gap_2()
                            .child(cue_button)
                            .child(manage),
                    ),
            )
            .child(
                div()
                    .flex()
                    .pr(px(theme::SCROLLBAR_CONTENT_INSET))
                    .py_2()
                    .border_b_1()
                    .border_color(rgb(theme::CONSOLE_LINE_SOFT))
                    .text_xs()
                    .text_color(rgb(theme::CONSOLE_SECONDARY))
                    .child(div().w(px(theme::CUE_LEFT_BORDER_WIDTH + theme::CUE_ARROW_WIDTH)))
                    .child(div().flex_1().child("SCENE NAME"))
                    .child(
                        div()
                            .id("cue-header-number")
                            .test_support()
                            .w(px(theme::CUE_NUMBER_WIDTH))
                            .text_right()
                            .child("#"),
                    )
                    .child(div().w(px(theme::CUE_ACTION_WIDTH))),
            )
            .child(self.render_active_entries(list, cx))
    }

    fn render_active_entries(
        &self,
        list: Option<CueList>,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let Some(list) = list else {
            return div()
                .flex_1()
                .p_4()
                .text_color(rgb(theme::CONSOLE_SECONDARY))
                .child("No active cue list.")
                .into_any_element();
        };
        let projected_next_entry_id = self.snapshot.cued_cue_entry_id;
        let pending_go_count = self.go_submissions.borrow().presentation_pending_count();
        let pending_entry_ids =
            pending_cue_entry_ids(&list.entries, projected_next_entry_id, pending_go_count);
        let next_entry_id =
            displayed_next_cue_entry_id(&list.entries, projected_next_entry_id, pending_go_count);
        div()
            .id("active-cue-entries")
            .test_support()
            .relative()
            .track_scroll(&self.entries_scroll)
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .overflow_y_scroll()
            .children((0..=list.entries.len()).flat_map(|index| {
                let mut items = Vec::new();
                if self
                    .cue_editor
                    .as_ref()
                    .and_then(|editor| editor.target.marker())
                    .is_some_and(|marker| marker.index() == index)
                {
                    items.push(self.render_cue_editor(cx));
                } else {
                    items.push(self.render_insert_gap(index, cx));
                }
                if let Some(entry) = list.entries.get(index) {
                    let pending = pending_entry_ids.contains(&entry.id);
                    let next = next_entry_id == Some(entry.id);
                    if self
                        .cue_editor
                        .as_ref()
                        .is_some_and(|editor| editor.target.mode() == CueEditorMode::Edit(entry.id))
                    {
                        items.push(self.render_cue_editor(cx));
                    } else {
                        items.push(self.render_entry_row(entry.clone(), index, pending, next, cx));
                    }
                }
                items
            }))
            .child(self.render_trailing_drop_target(cx))
            .child(vertical_scrollbar_overlay(&self.entries_scroll))
            .into_any_element()
    }

    /// @cc [owner:mixxorz,label:product] cue-trailing-blank-drop
    /// Unused space below the last cue MUST accept scene append and cue move-to-end without
    /// adding scroll extent or replacing the end gap's own drop position.
    fn render_trailing_drop_target(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let scene_entity = cx.entity();
        let entry_entity = cx.entity();
        div()
            .id("cue-trailing-drop-target")
            .test_support()
            .flex_1()
            .min_h_0()
            .block_mouse_except_scroll()
            .on_drop(move |payload: &SceneDrag, _, cx| {
                let scene_id = payload.scene_id;
                scene_entity.update(cx, |this, cx| {
                    let len = this.active_entries().len();
                    this.add_scene_at(scene_id, len, cx);
                });
            })
            .on_drop(move |payload: &CueEntryDrag, _, cx| {
                let from = payload.entry_id;
                entry_entity.update(cx, |this, cx| {
                    let entries = this.active_entries();
                    if let Some(ids) = reordered_to_gap(entries, from, entries.len()) {
                        this.move_entry(from, ids, false, cx);
                    }
                });
            })
    }

    fn add_scene_at(&mut self, scene_id: Uuid, index: usize, cx: &mut Context<Self>) {
        if self.editor_order_pending() {
            return;
        }
        if let Some(marker) = self
            .cue_editor
            .as_mut()
            .and_then(|editor| editor.target.marker_mut())
        {
            marker.record_insert(index);
        }
        let command_id = self
            .dispatcher
            .dispatch_persisted_edit(move |commands| async move {
                commands
                    .add_scene_to_active_cue_list(scene_id, index)
                    .await
                    .map(|_| ())
            });
        if let Some(editor) = &mut self.cue_editor {
            editor.drag_commands.insert(command_id);
        }
        cx.notify();
    }

    /// @cc [owner:mixxorz,label:product] insert-marker-serial-drag-admission
    /// While an Insert marker awaits a drag's projected order, another drag MUST NOT replace its
    /// recorded intent and selecting a search result MUST NOT submit an obsolete insertion gap.
    fn move_entry(&mut self, from: Uuid, ids: Vec<Uuid>, at_marker: bool, cx: &mut Context<Self>) {
        if self.editor_order_pending() {
            return;
        }
        let changed = self
            .active_entries()
            .iter()
            .map(|entry| entry.id)
            .ne(ids.iter().copied());
        if let Some(marker) = self
            .cue_editor
            .as_mut()
            .and_then(|editor| editor.target.marker_mut())
        {
            if at_marker {
                marker.record_move_to_marker(from);
            } else if changed {
                let before = ids
                    .iter()
                    .position(|id| *id == from)
                    .and_then(|index| ids.get(index + 1))
                    .copied();
                marker.record_move(from, before);
            }
        }
        if changed {
            let command_id = self
                .dispatcher
                .dispatch_persisted_edit(move |commands| async move {
                    commands.reorder_cue_entries(ids).await.map(|_| ())
                });
            if let Some(editor) = &mut self.cue_editor {
                editor.drag_commands.insert(command_id);
            }
        }
        cx.notify();
    }

    fn render_insert_gap(&self, index: usize, cx: &mut Context<Self>) -> gpui_kit::AnyElement {
        let entity = cx.entity();
        let drop_entity = cx.entity();
        let hover_entity = cx.entity();
        let reorder_entity = cx.entity();
        let empty = self.active_entries().is_empty();
        let active = self.hovered_gap == Some(index) || empty;
        let hit_height = if empty {
            theme::CUE_EMPTY_GAP_HEIGHT
        } else {
            theme::CUE_GAP_HIT_HEIGHT
        };
        let at_start = index == 0;
        let target = div()
            .id(format!("cue-insert-gap-{index}"))
            .test_support()
            .absolute()
            .top(px(if at_start { 0. } else { -hit_height / 2. }))
            .left_0()
            .right(px(theme::SCROLLBAR_WIDTH))
            .h(px(hit_height))
            .block_mouse_except_scroll()
            .flex()
            .items_center()
            .justify_center()
            .when(active, |gap| {
                gap.child(
                    div()
                        .absolute()
                        .left_0()
                        .right_0()
                        .top(px(if at_start && !empty {
                            0.
                        } else {
                            hit_height / 2.
                        }))
                        .h(px(1.))
                        .bg(rgb(theme::ACCENT_ORANGE))
                        .shadow(vec![
                            BoxShadow::new(
                                px(0.),
                                px(0.),
                                rgb(theme::ACCENT_ORANGE)
                                    .opacity(theme::CUE_GAP_GLOW_OPACITY)
                                    .into(),
                            )
                            .blur_radius(px(theme::CUE_GAP_GLOW_RADIUS)),
                        ]),
                )
            })
            .on_hover(move |hovered, _, cx| {
                hover_entity.update(cx, |this, cx| {
                    if *hovered {
                        this.hovered_gap = Some(index);
                    } else if this.hovered_gap == Some(index) {
                        this.hovered_gap = None;
                    }
                    cx.notify();
                });
            })
            .child(
                BaseButton::new(format!("insert-cue-{index}"))
                    .relative()
                    .w_full()
                    .h_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .accessibility_label(format!("Insert cue at position {}", index + 1))
                    .child(
                        div()
                            .relative()
                            .when(at_start && !empty, |label| {
                                label.top(px((theme::CUE_INSERT_CONTROL_HEIGHT - hit_height) / 2.))
                            })
                            .h(px(theme::CUE_INSERT_CONTROL_HEIGHT))
                            .px_2()
                            .flex()
                            .items_center()
                            .gap_1()
                            .bg(rgb(theme::CONSOLE_PANEL))
                            .child(Icon::new(IconName::Plus).size(px(theme::CUE_SMALL_ICON_SIZE)))
                            .child("Insert cue"),
                    )
                    .text_xs()
                    .text_color(rgb(theme::ACCENT_ORANGE))
                    .when(!active, |button| button.invisible())
                    .on_click(move |_, window, cx| {
                        cx.stop_propagation();
                        entity.update(cx, |this, cx| {
                            this.open_cue_editor(CueEditorMode::Insert, index, window, cx)
                        });
                    }),
            )
            .on_drop(move |payload: &SceneDrag, _, cx| {
                let scene_id = payload.scene_id;
                drop_entity.update(cx, |this, cx| {
                    let index = index.min(this.active_entries().len());
                    this.add_scene_at(scene_id, index, cx);
                });
            })
            .on_drop(move |payload: &CueEntryDrag, _, cx| {
                let from = payload.entry_id;
                reorder_entity.update(cx, |this, cx| {
                    if let Some(ids) = reordered_to_gap(this.active_entries(), from, index) {
                        this.move_entry(from, ids, false, cx);
                    }
                });
            });
        div()
            .relative()
            .h_0()
            .flex_shrink_0()
            .child(clipped_overlay(target))
            .into_any_element()
    }

    fn render_cue_editor(&self, cx: &mut Context<Self>) -> gpui_kit::AnyElement {
        let Some(editor) = &self.cue_editor else {
            return div().into_any_element();
        };
        let query = self.cue_input.read(cx).value().to_string();
        let preferred = match editor.target.mode() {
            CueEditorMode::Edit(id) => self
                .active_entries()
                .iter()
                .find(|entry| entry.id == id)
                .map(|entry| entry.scene_internal_id),
            CueEditorMode::Insert => None,
        };
        let results = search_scenes(&self.snapshot.scene_configs, &query, preferred);
        let updating_order = self.editor_order_pending();
        let cancel_entity = cx.entity();
        let cancel = BaseButton::new("cancel-cue-editor")
            .rounded(cx.theme().radius)
            .size(px(theme::CUE_ICON_HIT_SIZE))
            .flex()
            .items_center()
            .justify_center()
            .disabled(editor.phase.pending().is_some())
            .accessibility_label("Cancel scene search")
            .text_color(rgb(theme::CONSOLE_MUTED))
            .hover(|style| {
                style
                    .bg(rgb(theme::CONSOLE_CONTROL_HOVER))
                    .text_color(rgb(theme::CONSOLE_PRIMARY))
            })
            .child(Icon::new(IconName::Close).size(px(theme::CUE_EDITOR_ICON_SIZE)))
            .on_click(move |_, window, cx| {
                cx.stop_propagation();
                cancel_entity.update(cx, |this, cx| this.close_cue_editor(window, cx));
            });
        let mut panel = div()
            .id("cue-inline-editor")
            .track_focus(&self.editor_focus)
            .flex()
            .flex_col()
            .flex_shrink_0()
            .border_l_3()
            .border_color(rgb(theme::ACCENT_ORANGE))
            .bg(rgb(theme::CONSOLE_SECTION))
            .text_size(px(theme::CUE_TEXT_SIZE))
            .pt(px(theme::CUE_EDITOR_PADDING))
            .pr(px(theme::SCROLLBAR_CONTENT_INSET))
            .test_support()
            .child(
                div()
                    .pl(px(theme::CUE_EDITOR_PADDING))
                    .pb(px(theme::CUE_EDITOR_SEARCH_GAP))
                    .child(
                        Input::new(&self.cue_input)
                            .text_size(px(theme::CUE_TEXT_SIZE))
                            .h(px(theme::CUE_EDITOR_INPUT_HEIGHT))
                            .pl(px(theme::CUE_EDITOR_INPUT_TEXT_PADDING))
                            .focus_bordered(false)
                            .suffix(cancel)
                            .disabled(editor.phase.pending().is_some())
                            .id("cue-inline-search")
                            .aria_label("Search scenes"),
                    ),
            );
        if updating_order {
            panel = panel.child(
                div()
                    .pl(px(theme::CUE_ARROW_WIDTH))
                    .py_1()
                    .text_color(rgb(theme::CONSOLE_MUTED))
                    .child("Updating cue order…"),
            );
        }
        if let Some(error) = editor.phase.error() {
            panel = panel.child(
                div()
                    .pl(px(theme::CUE_ARROW_WIDTH))
                    .py_1()
                    .text_color(rgb(theme::STATUS_DANGER))
                    .child(error.to_string()),
            );
        }
        if results.is_empty() {
            panel = panel.child(
                div()
                    .id("cue-search-empty")
                    .test_support()
                    .h(px(theme::CUE_RESULT_HEIGHT))
                    .pl(px(theme::CUE_ARROW_WIDTH))
                    .flex()
                    .items_center()
                    .text_color(rgb(theme::CONSOLE_MUTED))
                    .child(if self.snapshot.scene_configs.is_empty() {
                        "No scenes in this session"
                    } else {
                        "No matching scenes"
                    }),
            );
        }
        for (index, id) in results.into_iter().enumerate() {
            let Some(scene) = scene_by_id(&self.snapshot, id) else {
                continue;
            };
            let entity = cx.entity();
            panel = panel.child(
                BaseButton::new(format!("cue-result-{index}"))
                    .disabled(editor.phase.pending().is_some() || updating_order)
                    .h(px(theme::CUE_RESULT_HEIGHT))
                    .selected(editor.highlighted == index)
                    .accessibility_label(format!(
                        "Choose scene {}: {}",
                        format_scene_number(scene.scene_index),
                        scene.scene_name
                    ))
                    .flex()
                    .items_center()
                    .text_color(rgb(theme::CONSOLE_PRIMARY))
                    .hover(|row| row.bg(rgb(theme::CONSOLE_CONTROL_HOVER)))
                    .when(editor.highlighted == index, |row| {
                        row.bg(rgb(theme::CUE_RESULT_SELECTED))
                    })
                    .child(
                        div()
                            .w(px(theme::CUE_ARROW_WIDTH))
                            .flex_shrink_0()
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_color(rgb(theme::ACCENT_ORANGE))
                            .when(editor.highlighted == index, |gutter| {
                                gutter.child(
                                    Icon::new(IconName::ChevronRight)
                                        .size(px(theme::CUE_EDITOR_ICON_SIZE)),
                                )
                            }),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .overflow_hidden()
                            .text_ellipsis()
                            .child(scene.scene_name.clone()),
                    )
                    .child(
                        div()
                            .id(format!("cue-result-number-{index}"))
                            .test_support()
                            .w(px(theme::CUE_NUMBER_WIDTH))
                            .flex_shrink_0()
                            .text_right()
                            .text_color(rgb(theme::CONSOLE_SECONDARY))
                            .font_family("Fira Code")
                            .child(format_scene_number(scene.scene_index)),
                    )
                    .child(div().w(px(theme::CUE_ACTION_WIDTH)).flex_shrink_0())
                    .on_click(move |_, _, cx| {
                        entity.update(cx, |this, cx| {
                            if let Some(editor) = &mut this.cue_editor {
                                editor.highlighted = index;
                            }
                            this.submit_cue_editor(cx);
                        });
                    }),
            );
        }
        let entity = cx.entity();
        let reorder_entity = cx.entity();
        let editor_mode = editor.target.mode();
        panel
            .when(matches!(editor_mode, CueEditorMode::Edit(_)), |panel| {
                let CueEditorMode::Edit(entry_id) = editor_mode else {
                    unreachable!()
                };
                panel.on_drag(
                    CueEntryDrag {
                        entry_id,
                        name: "Cue".into(),
                    },
                    |payload, _, _, cx| cx.new(|_| payload.clone()),
                )
            })
            .on_drop(move |payload: &CueEntryDrag, _, cx| {
                let from = payload.entry_id;
                reorder_entity.update(cx, |this, cx| {
                    let ids = match editor_mode {
                        CueEditorMode::Edit(id) => reordered_ids(this.active_entries(), from, id),
                        CueEditorMode::Insert => this
                            .cue_editor
                            .as_ref()
                            .and_then(|editor| editor.target.marker())
                            .and_then(|marker| {
                                reordered_to_gap(this.active_entries(), from, marker.index())
                            }),
                    };
                    if let Some(ids) = ids {
                        this.move_entry(from, ids, editor_mode == CueEditorMode::Insert, cx);
                    }
                    cx.notify();
                });
            })
            .on_drop(move |payload: &SceneDrag, _, cx| {
                let scene_id = payload.scene_id;
                entity.update(cx, |this, cx| {
                    let index = match editor_mode {
                        CueEditorMode::Edit(id) => this
                            .active_entries()
                            .iter()
                            .position(|entry| entry.id == id),
                        CueEditorMode::Insert => this
                            .cue_editor
                            .as_ref()
                            .and_then(|editor| editor.target.marker().map(CueMarker::index)),
                    };
                    if let Some(index) = index {
                        this.add_scene_at(scene_id, index, cx);
                    }
                    cx.notify();
                });
            })
            .into_any_element()
    }

    fn render_entry_row(
        &self,
        entry: CueEntry,
        index: usize,
        pending: bool,
        next: bool,
        cx: &mut Context<Self>,
    ) -> gpui_kit::AnyElement {
        let scene = scene_by_id(&self.snapshot, entry.scene_internal_id);
        let missing = scene.is_none();
        let active_scene = scene.is_some_and(|scene| {
            self.snapshot.current_scene.as_ref().is_some_and(|current| {
                scene.scene_index == Some(current.index) && scene.scene_name == current.name
            })
        });
        let current = self.snapshot.current_cue_entry_id == Some(entry.id);
        let arrow = cue_arrow_state(current, next, pending);
        let selected = self.selected_entry_id == Some(entry.id);
        let scene_name = scene.map_or("Missing scene", |scene| scene.scene_name.as_str());
        let display_name: SharedString = scene_name.to_string().into();
        let highlight = cue_entry_highlight(selected, arrow, missing);
        let color = highlight.unwrap_or(theme::CONSOLE_PRIMARY);
        let arrow_color = arrow.map(CueArrowState::color).unwrap_or(color);
        let left_border = highlight.unwrap_or(theme::CONSOLE_PANEL);
        let entry_id = entry.id;
        let drag_name = display_name.clone();
        let select_entity = cx.entity();
        let drop_entity = cx.entity();
        let scene_drop_entity = cx.entity();
        let remove_entity = cx.entity();
        let edit_entity = cx.entity();
        let cue_number = index + 1;
        let select_label = format!("Select cue {cue_number}: {display_name}");
        let remove_label = format!("Remove cue {cue_number}: {display_name}");

        div()
            .id(format!("cue-entry-row-{entry_id}"))
            .test_support()
            .h(px(theme::CUE_ROW_HEIGHT))
            .text_size(px(theme::CUE_TEXT_SIZE))
            .pr(px(theme::SCROLLBAR_CONTENT_INSET))
            .flex_shrink_0()
            .flex()
            .items_center()
            .border_b_1()
            .border_color(rgb(theme::CONSOLE_LINE_SOFT))
            .bg(rgb(if selected {
                theme::CONSOLE_CONTROL
            } else {
                theme::CONSOLE_PANEL
            }))
            .hover(|style| style.bg(rgb(theme::CONSOLE_SECTION)))
            .on_drag(
                CueEntryDrag {
                    entry_id,
                    name: drag_name,
                },
                |payload, _, _, cx| cx.new(|_| payload.clone()),
            )
            .on_drop(move |payload: &CueEntryDrag, _, cx| {
                let from = payload.entry_id;
                drop_entity.update(cx, |this, cx| {
                    if let Some(ids) = reordered_ids(this.active_entries(), from, entry_id) {
                        this.move_entry(from, ids, false, cx);
                    }
                    cx.notify();
                });
            })
            .on_drop(move |payload: &SceneDrag, _, cx| {
                let scene_id = payload.scene_id;
                scene_drop_entity.update(cx, |this, cx| {
                    if let Some(index) = this
                        .active_entries()
                        .iter()
                        .position(|entry| entry.id == entry_id)
                    {
                        this.add_scene_at(scene_id, index, cx);
                    }
                    cx.notify();
                });
            })
            .child(
                div()
                    .w(px(theme::CUE_LEFT_BORDER_WIDTH))
                    .h_full()
                    .bg(rgb(left_border)),
            )
            .child(
                BaseButton::new(format!("select-cue-entry-{entry_id}"))
                    .accessibility_label(select_label)
                    .h_full()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .on_click(move |event, _, cx| {
                        select_entity.update(cx, |this, cx| {
                            if event.click_count() >= 2 {
                                this.cue(entry_id, cx);
                            } else {
                                this.selected_entry_id =
                                    (this.selected_entry_id != Some(entry_id)).then_some(entry_id);
                                cx.notify();
                            }
                        });
                    })
                    .child(
                        div()
                            .w(px(theme::CUE_ARROW_WIDTH))
                            .text_color(rgb(arrow_color))
                            .child(div().ml(px(-2.)).child(if arrow.is_some() {
                                "▶"
                            } else {
                                ""
                            })),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .overflow_hidden()
                            .text_ellipsis()
                            .text_color(rgb(color))
                            .child(display_name),
                    )
                    .child(
                        div()
                            .id(format!("cue-entry-number-{entry_id}"))
                            .test_support()
                            .w(px(theme::CUE_NUMBER_WIDTH))
                            .flex()
                            .items_center()
                            .justify_end()
                            .gap_2()
                            .font_family("Fira Code")
                            .text_color(rgb(theme::CONSOLE_PRIMARY))
                            .child(div().w(px(6.)).child(if active_scene {
                                div()
                                    .id(format!("cue-active-scene-{entry_id}"))
                                    .test_support()
                                    .size(px(6.))
                                    .rounded_full()
                                    .bg(rgb(theme::STATUS_CURRENT))
                                    .into_any_element()
                            } else {
                                div().size(px(6.)).into_any_element()
                            }))
                            .child(format_scene_number(
                                scene.and_then(|scene| scene.scene_index),
                            )),
                    ),
            )
            .child(
                div()
                    .w(px(theme::CUE_ACTION_WIDTH))
                    .flex_shrink_0()
                    .pl_3()
                    .flex()
                    .items_center()
                    .gap_1()
                    .justify_end()
                    .child(
                        BaseButton::new(format!("edit-cue-entry-{entry_id}"))
                            .rounded(cx.theme().radius)
                            .size(px(theme::CUE_ICON_HIT_SIZE))
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(
                                Icon::default()
                                    .data(include_bytes!("../../assets/icons/pencil.svg")),
                            )
                            .accessibility_label(format!("Edit cue {cue_number}: {scene_name}"))
                            .text_color(rgb(theme::CONSOLE_SECONDARY))
                            .hover(|style| {
                                style
                                    .bg(rgb(theme::CONSOLE_CONTROL_HOVER))
                                    .text_color(rgb(theme::CONSOLE_PRIMARY))
                            })
                            .on_click(move |_, window, cx| {
                                cx.stop_propagation();
                                edit_entity.update(cx, |this, cx| {
                                    this.open_cue_editor(
                                        CueEditorMode::Edit(entry_id),
                                        index,
                                        window,
                                        cx,
                                    )
                                });
                            }),
                    )
                    .child(
                        BaseButton::new(format!("remove-cue-entry-{entry_id}"))
                            .rounded(cx.theme().radius)
                            .size(px(theme::CUE_ICON_HIT_SIZE))
                            .flex()
                            .items_center()
                            .justify_center()
                            .disabled(self.editor_order_pending())
                            .text_color(rgb(theme::STATUS_DANGER))
                            .hover(|style| style.bg(rgb(theme::CONSOLE_CONTROL_HOVER)))
                            .child(
                                Icon::default()
                                    .data(include_bytes!("../../assets/icons/trash.svg")),
                            )
                            .accessibility_label(remove_label)
                            .on_click(move |_, _, cx| {
                                cx.stop_propagation();
                                remove_entity.update(cx, |this, cx| {
                                    if this.editor_order_pending() {
                                        return;
                                    }
                                    this.dispatcher.dispatch_persisted_edit(
                                        move |commands| async move {
                                            commands.remove_cue_entry(entry_id).await.map(|_| ())
                                        },
                                    );
                                    if this.selected_entry_id == Some(entry_id) {
                                        this.selected_entry_id = None;
                                    }
                                    cx.notify();
                                });
                            }),
                    ),
            )
            .into_any_element()
    }

    /// @cc [owner:mixxorz,label:accessibility] cue-manager-modal-focus
    /// While open, the cue manager MUST expose a named dialog, own keyboard focus, and trap focus
    /// within the manager until dismissed.
    fn render_manage_overlay(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let manager_inert = self.manager_controls_inert();
        let entity = cx.entity();
        let close = bordered_button("close-cue-manager")
            .small()
            .icon(IconName::Close)
            .accessibility_label("Close cue list manager")
            .disabled(manager_inert)
            .on_click(move |_, window, cx| {
                entity.update(cx, |this, cx| {
                    if this.manager_controls_inert() {
                        return;
                    }
                    this.close_manager(window, cx);
                });
            });
        let entity = cx.entity();
        let create = bordered_button("new-cue-list")
            .small()
            .label("NEW CUE LIST")
            .disabled(manager_inert)
            .on_click(move |_, window, cx| {
                entity.update(cx, |this, cx| {
                    if this.manager_controls_inert() {
                        return;
                    }
                    this.name_input
                        .update(cx, |input, cx| input.set_value("", window, cx));
                    this.manager
                        .set_editor(ManagerEditor::Naming(NameEditor::Create));
                    this.name_input.read(cx).focus_handle(cx).focus(window, cx);
                    cx.notify();
                });
            });

        div()
            .id("cue-list-manager-overlay")
            .role(Role::Dialog)
            .aria_label("Cue list manager")
            .test_support()
            .absolute()
            .inset_0()
            .bg(rgb(0x000000).opacity(0.82))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
            .on_key_down(
                cx.listener(|this, event: &gpui_kit::KeyDownEvent, window, cx| {
                    if super::keyboard::normalized_physical_key(&event.keystroke) == "Escape" {
                        this.dismiss_modal(window, cx);
                        cx.stop_propagation();
                    }
                }),
            )
            .focus_trap("cue-list-manager", &self.manage_focus)
            .flex()
            .items_center()
            .justify_center()
            .child(
                div()
                    .id("cue-list-manager")
                    .w(px(620.))
                    .max_h(px(620.))
                    .flex()
                    .flex_col()
                    .gap_3()
                    .p_5()
                    .bg(rgb(theme::CONSOLE_PANEL))
                    .border_1()
                    .border_color(rgb(theme::CONSOLE_LINE_STRONG))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .text_lg()
                                    .text_color(rgb(theme::CONSOLE_PRIMARY))
                                    .child("CUE LISTS"),
                            )
                            .child(div().flex().gap_2().child(create).child(close)),
                    )
                    .child(
                        div()
                            .id("cue-list-manager-scroll")
                            .relative()
                            .track_scroll(&self.manager_scroll)
                            .flex_1()
                            .min_h_0()
                            .overflow_y_scroll()
                            .children(
                                self.snapshot
                                    .cue_lists
                                    .clone()
                                    .into_iter()
                                    .map(|list| self.render_manage_row(list, cx)),
                            )
                            .when(
                                self.manager.name_editor() == Some(NameEditor::Create),
                                |rows| rows.child(self.render_create_row(cx)),
                            )
                            .child(vertical_scrollbar_overlay(&self.manager_scroll)),
                    )
                    .when_some(self.manager.pending_delete(), |panel, id| {
                        panel.child(self.render_delete_confirmation(id, cx))
                    }),
            )
    }

    fn render_manage_row(&self, list: CueList, cx: &mut Context<Self>) -> gpui_kit::AnyElement {
        let manager_inert = self.manager_controls_inert();
        let active = self.snapshot.active_cue_list_id == Some(list.id);
        let id = list.id;
        let editor = NameEditor::Rename(id);
        let renaming = self.manager.name_editor() == Some(editor);
        let submitting = matches!(
            self.manager.pending_command(),
            Some((_, ManageCommand::Name(pending))) if pending == editor
        );
        let can_save = valid_name_editor_value(
            editor,
            self.name_input.read(cx).value().as_ref(),
            &self.snapshot.cue_lists,
        )
        .is_some();
        let name: SharedString = list.name.clone().into();
        let drag_name = name.clone();
        let rename_label = format!("Rename cue list {name}");
        let delete_label = format!("Delete cue list {name}");
        let input_label = format!("Name for cue list {name}");
        let row_select_entity = cx.entity();
        let select_entity = cx.entity();
        let rename_entity = cx.entity();
        let delete_entity = cx.entity();
        let cancel_entity = cx.entity();
        let save_entity = cx.entity();
        let drop_entity = cx.entity();
        div()
            .id(format!("cue-list-row-{id}"))
            .min_h(px(46.))
            .flex()
            .items_center()
            .gap_2()
            .pr_2()
            .mb_2()
            .bg(rgb(if active {
                theme::CONSOLE_CONTROL
            } else {
                theme::CONSOLE_SECTION
            }))
            .border_1()
            .border_color(rgb(theme::CONSOLE_LINE))
            .hover(|style| style.bg(rgb(theme::CONSOLE_CONTROL_HOVER)))
            .when(!manager_inert, |row| {
                row.on_click(move |_, _, cx| {
                    row_select_entity.update(cx, |this, cx| this.activate_cue_list(id, cx));
                })
                .on_drop(move |payload: &CueListDrag, _, cx| {
                    let from = payload.list_id;
                    drop_entity.update(cx, |this, cx| {
                        if this.manager_controls_inert() {
                            return;
                        }
                        if let Some(ids) = reordered_ids(&this.snapshot.cue_lists, from, id) {
                            let command_id = this.dispatcher.dispatch_persisted_edit(
                                move |commands| async move {
                                    commands.reorder_cue_lists(ids).await.map(|_| ())
                                },
                            );
                            this.manager.submit(command_id, ManageCommand::Reorder);
                        }
                        cx.notify();
                    });
                })
            })
            .child(
                div()
                    .w(px(3.))
                    .self_stretch()
                    .when(active, |bar| bar.bg(rgb(theme::ACCENT_ORANGE))),
            )
            .child(
                div()
                    .id(format!("drag-cue-list-{id}"))
                    .test_support()
                    .w(px(22.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_color(rgb(theme::CONSOLE_MUTED))
                    .on_click(|_, _, cx| cx.stop_propagation())
                    .when(!manager_inert, |handle| {
                        handle
                            .cursor_grab()
                            .active(|style| style.cursor_grabbing())
                            .on_drag(
                                CueListDrag {
                                    list_id: id,
                                    name: drag_name,
                                },
                                |payload, _, _, cx| cx.new(|_| payload.clone()),
                            )
                    })
                    .child(
                        Icon::default()
                            .data(include_bytes!(
                                "../../assets/icons/drag-handle-vertical.svg"
                            ))
                            .small()
                            .text_color(rgb(theme::CONSOLE_MUTED)),
                    ),
            )
            .when(renaming, |row| {
                row.child(
                    Input::new(&self.name_input)
                        .id("cue-list-name")
                        .aria_label(input_label)
                        .flex_1()
                        .min_w_0()
                        .focus_bordered(true)
                        .disabled(submitting),
                )
                .child(
                    bordered_button("cancel-cue-list-name")
                        .small()
                        .label("CANCEL")
                        .disabled(submitting)
                        .on_click(move |_, window, cx| {
                            cancel_entity.update(cx, |this, cx| {
                                if this.manager.pending_command().is_some() {
                                    return;
                                }
                                this.manager.clear_editor();
                                this.manage_focus.focus(window, cx);
                                cx.notify();
                            });
                        }),
                )
                .child(
                    bordered_button("submit-cue-list-name")
                        .small()
                        .primary()
                        .label("SAVE")
                        .disabled(submitting || !can_save)
                        .on_click(move |_, _, cx| {
                            save_entity.update(cx, |this, cx| this.submit_name_editor(cx));
                        }),
                )
            })
            .when(!renaming, |row| {
                row.child(
                    BaseButton::new(format!("activate-cue-list-{id}"))
                        .accessibility_label(format!("Activate cue list {name}"))
                        .disabled(manager_inert)
                        .self_stretch()
                        .flex_1()
                        .justify_start()
                        .px_2()
                        .text_left()
                        .text_color(rgb(theme::CONSOLE_PRIMARY))
                        .focus_visible(|style| {
                            style.border_1().border_color(rgb(theme::ACCENT_ORANGE))
                        })
                        .child(name)
                        .on_click(move |_, _, cx| {
                            cx.stop_propagation();
                            select_entity.update(cx, |this, cx| this.activate_cue_list(id, cx));
                        }),
                )
                .child(
                    bordered_button(format!("rename-cue-list-{id}"))
                        .small()
                        .label("RENAME")
                        .accessibility_label(rename_label)
                        .disabled(manager_inert)
                        .on_click(move |_, window, cx| {
                            cx.stop_propagation();
                            rename_entity.update(cx, |this, cx| {
                                if this.manager_controls_inert() {
                                    return;
                                }
                                let value = this
                                    .snapshot
                                    .cue_lists
                                    .iter()
                                    .find(|list| list.id == id)
                                    .map_or("", |list| list.name.as_str());
                                this.manager
                                    .set_editor(ManagerEditor::Naming(NameEditor::Rename(id)));
                                this.name_input.update(cx, |input, cx| {
                                    input.set_value(value, window, cx);
                                    input.select_all(window, cx);
                                    input.focus(window, cx);
                                });
                                cx.notify();
                            });
                        }),
                )
                .child(
                    bordered_button(format!("delete-cue-list-{id}"))
                        .small()
                        .danger()
                        .label("DELETE")
                        .accessibility_label(delete_label)
                        .disabled(manager_inert)
                        .on_click(move |_, window, cx| {
                            cx.stop_propagation();
                            delete_entity.update(cx, |this, cx| {
                                if this.manager_controls_inert() {
                                    return;
                                }
                                this.manager.set_editor(ManagerEditor::Deleting(id));
                                this.nested_focus.focus(window, cx);
                                cx.notify();
                            });
                        }),
                )
            })
            .into_any_element()
    }

    fn render_create_row(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let entity = cx.entity();
        let cancel_entity = cx.entity();
        let editor = NameEditor::Create;
        let submitting = matches!(
            self.manager.pending_command(),
            Some((_, ManageCommand::Name(pending))) if pending == editor
        );
        let can_save = valid_name_editor_value(
            editor,
            self.name_input.read(cx).value().as_ref(),
            &self.snapshot.cue_lists,
        )
        .is_some();
        div()
            .id("cue-list-name-editor")
            .min_h(px(46.))
            .flex()
            .items_center()
            .gap_2()
            .pr_2()
            .mb_2()
            .bg(rgb(theme::CONSOLE_SECTION))
            .border_1()
            .border_color(rgb(theme::CONSOLE_LINE))
            .child(div().w(px(3.)).self_stretch())
            .child(div().w(px(22.)))
            .child(
                Input::new(&self.name_input)
                    .id("cue-list-name")
                    .aria_label("New cue list name")
                    .flex_1()
                    .min_w_0()
                    .focus_bordered(true)
                    .disabled(submitting),
            )
            .child(
                bordered_button("cancel-cue-list-name")
                    .small()
                    .label("CANCEL")
                    .disabled(submitting)
                    .on_click(move |_, window, cx| {
                        cancel_entity.update(cx, |this, cx| {
                            this.manager.clear_editor();
                            this.manage_focus.focus(window, cx);
                            cx.notify();
                        });
                    }),
            )
            .child(
                bordered_button("submit-cue-list-name")
                    .small()
                    .primary()
                    .label("SAVE")
                    .disabled(submitting || !can_save)
                    .on_click(move |_, _, cx| {
                        entity.update(cx, |this, cx| this.submit_name_editor(cx));
                    }),
            )
    }

    fn render_delete_confirmation(&self, id: Uuid, cx: &mut Context<Self>) -> impl IntoElement {
        let name = self
            .snapshot
            .cue_lists
            .iter()
            .find(|list| list.id == id)
            .map_or("this cue list", |list| list.name.as_str())
            .to_string();
        let cancel_entity = cx.entity();
        let delete_entity = cx.entity();
        let submitting = matches!(
            self.manager.pending_command(),
            Some((_, ManageCommand::Delete(pending))) if pending == id
        );
        div()
            .id("delete-cue-list-confirmation")
            .role(Role::Dialog)
            .aria_label("Delete cue list confirmation")
            .test_support()
            .track_focus(&self.nested_focus)
            .p_3()
            .flex()
            .items_center()
            .justify_between()
            .gap_3()
            .bg(rgb(theme::CONSOLE_CHROME))
            .border_1()
            .border_color(rgb(theme::STATUS_DANGER))
            .child(format!(
                "Delete {name}? This only removes the app-managed cue list."
            ))
            .child(
                div()
                    .flex()
                    .gap_2()
                    .child(
                        bordered_button("cancel-delete-cue-list")
                            .small()
                            .label("CANCEL")
                            .disabled(submitting)
                            .on_click(move |_, window, cx| {
                                cancel_entity.update(cx, |this, cx| {
                                    this.manager.clear_editor();
                                    this.manage_focus.focus(window, cx);
                                    cx.notify();
                                });
                            }),
                    )
                    .child(
                        bordered_button("confirm-delete-cue-list")
                            .small()
                            .danger()
                            .label("DELETE")
                            .disabled(submitting)
                            .on_click(move |_, _, cx| {
                                delete_entity.update(cx, |this, cx| {
                                    if this.manager.pending_command().is_some() {
                                        return;
                                    }
                                    if this.snapshot.cue_lists.iter().any(|list| list.id == id) {
                                        let command_id = this.dispatcher.dispatch_persisted_edit(
                                            move |commands| async move {
                                                commands.delete_cue_list(id).await.map(|_| ())
                                            },
                                        );
                                        this.manager.submit(command_id, ManageCommand::Delete(id));
                                        cx.notify();
                                    }
                                });
                            }),
                    ),
            )
    }
}

impl Render for CueListsView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .gap_3()
            .bg(rgb(theme::CONSOLE_BG))
            .text_color(rgb(theme::CONSOLE_PRIMARY))
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .gap_3()
                    .child(self.render_scene_library(cx))
                    .child(self.render_cue_pane(cx)),
            )
            .when(self.manager.is_open(), |root| {
                root.child(gpui_kit::deferred(self.render_manage_overlay(cx)))
            })
    }
}

fn valid_name_editor_value(
    editor: NameEditor,
    value: &str,
    cue_lists: &[CueList],
) -> Option<String> {
    let value = value.trim();
    if value.is_empty() {
        return None;
    }
    if let NameEditor::Rename(id) = editor
        && cue_lists
            .iter()
            .find(|list| list.id == id)
            .is_none_or(|list| list.name == value)
    {
        return None;
    }
    Some(value.to_string())
}

fn manager_controls_inert(
    name_editor: Option<NameEditor>,
    pending_delete: Option<Uuid>,
    pending_command: Option<(u64, ManageCommand)>,
) -> bool {
    name_editor.is_some() || pending_delete.is_some() || pending_command.is_some()
}

fn active_cue_list(snapshot: &AppViewState) -> Option<&CueList> {
    let active = snapshot.active_cue_list_id?;
    snapshot.cue_lists.iter().find(|list| list.id == active)
}

fn selected_scene_config(snapshot: &AppViewState) -> Option<&SceneConfig> {
    let selected_id = snapshot.selected_scene_internal_id?;
    snapshot
        .scene_configs
        .iter()
        .find(|scene| scene.internal_scene_id == selected_id)
}

fn scene_by_id(snapshot: &AppViewState, scene_id: Uuid) -> Option<&SceneConfig> {
    snapshot
        .scene_configs
        .iter()
        .find(|scene| scene.internal_scene_id == scene_id)
}

trait StableId {
    fn stable_id(&self) -> Uuid;
}

impl StableId for CueEntry {
    fn stable_id(&self) -> Uuid {
        self.id
    }
}

impl StableId for CueList {
    fn stable_id(&self) -> Uuid {
        self.id
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CueArrowState {
    Current,
    Next,
    Pending,
}

impl CueArrowState {
    fn color(self) -> u32 {
        match self {
            Self::Current => theme::STATUS_CURRENT,
            Self::Next => theme::STATUS_CUED,
            Self::Pending => theme::STATUS_WARNING,
        }
    }
}

/// Presentation-pending GO submissions turn the projected Next row and its successors into pending
/// intent. Recomputing from that count closes gaps when a recall fails or when a newer projection
/// acknowledges a successful recall before its command completion arrives.
fn pending_cue_entry_ids(
    entries: &[CueEntry],
    next_entry_id: Option<Uuid>,
    unsettled_go_count: usize,
) -> HashSet<Uuid> {
    let Some(next_index) =
        next_entry_id.and_then(|id| entries.iter().position(|entry| entry.id == id))
    else {
        return HashSet::new();
    };
    entries
        .iter()
        .skip(next_index)
        .take(unsettled_go_count)
        .map(|entry| entry.id)
        .collect()
}

pub(super) fn displayed_next_cue_entry_id(
    entries: &[CueEntry],
    projected_next_entry_id: Option<Uuid>,
    unsettled_go_count: usize,
) -> Option<Uuid> {
    let next_index =
        projected_next_entry_id.and_then(|id| entries.iter().position(|entry| entry.id == id))?;
    entries
        .get(next_index + unsettled_go_count)
        .map(|entry| entry.id)
}

fn cue_arrow_state(current: bool, next: bool, pending: bool) -> Option<CueArrowState> {
    if next {
        Some(CueArrowState::Next)
    } else if pending {
        Some(CueArrowState::Pending)
    } else if current {
        Some(CueArrowState::Current)
    } else {
        None
    }
}

fn cue_entry_highlight(selected: bool, arrow: Option<CueArrowState>, missing: bool) -> Option<u32> {
    if selected {
        Some(theme::ACCENT_ORANGE)
    } else if let Some(arrow) = arrow {
        Some(arrow.color())
    } else if missing {
        Some(theme::STATUS_WARNING)
    } else {
        None
    }
}

fn reordered_to_gap(items: &[CueEntry], from: Uuid, gap: usize) -> Option<Vec<Uuid>> {
    let from_index = items.iter().position(|entry| entry.id == from)?;
    let mut ids: Vec<_> = items.iter().map(|entry| entry.id).collect();
    ids.remove(from_index);
    let destination = gap
        .saturating_sub(usize::from(from_index < gap))
        .min(ids.len());
    ids.insert(destination, from);
    Some(ids)
}

fn reordered_ids<T: StableId>(items: &[T], from: Uuid, to: Uuid) -> Option<Vec<Uuid>> {
    if from == to {
        return None;
    }
    let from_index = items.iter().position(|item| item.stable_id() == from)?;
    let to_index = items.iter().position(|item| item.stable_id() == to)?;
    let mut ids: Vec<_> = items.iter().map(StableId::stable_id).collect();
    let moved = ids.remove(from_index);
    ids.insert(to_index, moved);
    Some(ids)
}

#[cfg(test)]
mod tests {
    use super::super::shell::resolve_next_scene;
    use super::*;

    #[test]
    fn manager_command_retains_retry_context_and_ignores_unrelated_completion() {
        let mut manager = CueManager::Open(ManagerEditor::Naming(NameEditor::Create));
        manager.submit(7, ManageCommand::Name(NameEditor::Create));
        assert!(manager.complete(6).is_none());
        assert!(manager.pending_command().is_some());
        assert!(matches!(
            manager.complete(7),
            Some(ManageCommand::Name(NameEditor::Create))
        ));
        assert_eq!(manager.name_editor(), Some(NameEditor::Create));
        manager.clear_editor();
        assert!(manager.name_editor().is_none());
    }

    #[test]
    fn manager_target_removal_keeps_the_in_flight_command_owned() {
        let mut manager = CueManager::Open(ManagerEditor::Deleting(id(1)));
        manager.submit(8, ManageCommand::Delete(id(1)));
        manager.clear_editor();
        assert!(manager.pending_delete().is_none());
        assert_eq!(manager.pending_command().map(|(id, _)| id), Some(8));
        assert!(matches!(
            manager.complete(8),
            Some(ManageCommand::Delete(_))
        ));
        assert!(manager.is_open());
    }

    #[test]
    fn gap_reorder_places_entry_before_gap_without_shifting_it() {
        let entries = vec![entry(1, 10), entry(2, 20), entry(3, 30)];
        assert_eq!(
            reordered_to_gap(&entries, id(3), 1),
            Some(vec![id(1), id(3), id(2)])
        );
        assert_eq!(
            reordered_to_gap(&entries, id(1), 3),
            Some(vec![id(2), id(3), id(1)])
        );
        assert_eq!(
            reordered_to_gap(&entries, id(2), 1),
            Some(vec![id(1), id(2), id(3)])
        );
        assert_eq!(reordered_to_gap(&entries, id(99), 1), None);
    }

    fn id(value: u128) -> Uuid {
        Uuid::from_u128(value)
    }

    fn entry(entry: u128, scene: u128) -> CueEntry {
        CueEntry {
            id: id(entry),
            scene_internal_id: id(scene),
        }
    }

    #[test]
    fn cue_arrow_state_prioritizes_next_then_pending_then_current() {
        assert_eq!(cue_arrow_state(true, true, true), Some(CueArrowState::Next));
        assert_eq!(
            cue_arrow_state(true, false, true),
            Some(CueArrowState::Pending)
        );
        assert_eq!(
            cue_arrow_state(true, false, false),
            Some(CueArrowState::Current)
        );
        assert_eq!(cue_arrow_state(false, false, false), None);
        assert_eq!(CueArrowState::Current.color(), theme::STATUS_CURRENT);
        assert_eq!(CueArrowState::Next.color(), theme::STATUS_CUED);
        assert_eq!(CueArrowState::Pending.color(), theme::STATUS_WARNING);
    }

    #[test]
    fn pending_cues_begin_with_projected_next_without_queue_position_metadata() {
        let entries = vec![entry(1, 11), entry(2, 12), entry(3, 13), entry(4, 14)];

        assert_eq!(
            pending_cue_entry_ids(&entries, Some(id(1)), 3),
            HashSet::from([id(1), id(2), id(3)])
        );
        assert_eq!(
            pending_cue_entry_ids(&entries, Some(id(2)), 2),
            HashSet::from([id(2), id(3)])
        );
        assert_eq!(
            pending_cue_entry_ids(&entries, Some(id(1)), 1),
            HashSet::from([id(1)])
        );
        assert!(pending_cue_entry_ids(&entries, Some(id(99)), 3).is_empty());

        assert_eq!(
            displayed_next_cue_entry_id(&entries, Some(id(1)), 0),
            Some(id(1))
        );
        assert_eq!(
            displayed_next_cue_entry_id(&entries, Some(id(1)), 1),
            Some(id(2))
        );
        assert_eq!(
            displayed_next_cue_entry_id(&entries, Some(id(1)), 3),
            Some(id(4))
        );
        assert_eq!(displayed_next_cue_entry_id(&entries, Some(id(1)), 4), None);
        assert_eq!(displayed_next_cue_entry_id(&entries, Some(id(99)), 1), None);
    }

    #[test]
    fn row_highlight_preserves_selection_without_changing_arrow_semantics() {
        assert_eq!(
            cue_entry_highlight(true, Some(CueArrowState::Current), false),
            Some(theme::ACCENT_ORANGE)
        );
        assert_eq!(
            cue_entry_highlight(false, Some(CueArrowState::Current), false),
            Some(theme::STATUS_CURRENT)
        );
        assert_eq!(
            cue_entry_highlight(false, Some(CueArrowState::Next), false),
            Some(theme::STATUS_CUED)
        );
        assert_eq!(
            cue_entry_highlight(false, Some(CueArrowState::Pending), false),
            Some(theme::STATUS_WARNING)
        );
        assert_eq!(cue_entry_highlight(false, None, false), None);
        assert_eq!(
            cue_entry_highlight(false, None, true),
            Some(theme::STATUS_WARNING)
        );
    }

    #[test]
    fn reorder_is_a_complete_stable_permutation() {
        let entries = vec![entry(1, 11), entry(2, 12), entry(3, 13)];
        assert_eq!(
            reordered_ids(&entries, id(1), id(3)),
            Some(vec![id(2), id(3), id(1)])
        );
        assert_eq!(reordered_ids(&entries, id(2), id(2)), None);
        assert_eq!(reordered_ids(&entries, id(99), id(2)), None);
        assert_eq!(reordered_ids(&entries, id(1), id(99)), None);
    }

    #[test]
    fn active_and_cued_lookup_requires_exact_nested_ids_and_a_scene_config() {
        let list_id = id(1);
        let cue = entry(2, 3);
        let mut snapshot = AppViewState {
            cue_lists: vec![CueList {
                id: list_id,
                name: "Main".into(),
                entries: vec![cue.clone()],
            }],
            active_cue_list_id: Some(list_id),
            cued_cue_entry_id: Some(cue.id),
            ..Default::default()
        };
        assert!(resolve_next_scene(&snapshot, 0).is_none());
        snapshot.scene_configs.push(SceneConfig {
            internal_scene_id: cue.scene_internal_id,
            scene_index: Some(0),
            scene_name: "Opening".into(),
            duration_ms: 0,
            channel_configs: vec![],
            scoped_channels: vec![],
            scope_toggles: Default::default(),
        });
        assert_eq!(
            resolve_next_scene(&snapshot, 0).map(|scene| scene.internal_scene_id),
            Some(cue.scene_internal_id)
        );
        snapshot.active_cue_list_id = Some(id(99));
        assert!(resolve_next_scene(&snapshot, 0).is_none());
    }

    #[test]
    fn manager_controls_are_inert_for_nested_ui_or_pending_commands() {
        assert!(!manager_controls_inert(None, None, None));
        assert!(manager_controls_inert(Some(NameEditor::Create), None, None));
        assert!(manager_controls_inert(
            Some(NameEditor::Rename(id(1))),
            None,
            None
        ));
        assert!(manager_controls_inert(None, Some(id(1)), None));
        assert!(manager_controls_inert(
            None,
            None,
            Some((7, ManageCommand::Delete(id(1))))
        ));
    }

    #[test]
    fn cue_list_name_editor_trims_values_and_rejects_empty_or_unchanged_names() {
        let lists = vec![CueList {
            id: id(1),
            name: "Main".to_string(),
            entries: Vec::new(),
        }];

        assert_eq!(
            valid_name_editor_value(NameEditor::Create, "  New List  ", &lists),
            Some("New List".to_string())
        );
        assert_eq!(
            valid_name_editor_value(NameEditor::Rename(id(1)), "  Updated  ", &lists),
            Some("Updated".to_string())
        );
        assert_eq!(
            valid_name_editor_value(NameEditor::Rename(id(1)), " Main ", &lists),
            None
        );
        assert_eq!(
            valid_name_editor_value(NameEditor::Rename(id(99)), "Updated", &lists),
            None
        );
        assert_eq!(
            valid_name_editor_value(NameEditor::Create, "   ", &lists),
            None
        );
    }
}
