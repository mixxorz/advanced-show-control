use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

use gpui_kit::component::notification::Notification;
use gpui_kit::component::{Root, WindowExt as _};
use gpui_kit::{
    AppContext as _, Context, Entity, FocusHandle, InteractiveElement as _, IntoElement,
    KeyDownEvent, ParentElement as _, PathPromptOptions, PromptLevel, Render, Styled as _, Window,
    div, prelude::FluentBuilder as _,
};
use tokio::sync::mpsc;

use crate::projector::{AppViewState, ProjectionSubscription};
use crate::updates::{UpdateInstallPlan, UpdateStatus};

use super::connection::{
    ConnectionFocusRestore, ConnectionState, apply_latency_result, begin_automatic_latency_probes,
    render_connection_overlay,
};
use super::cues::CueListsView;
use super::keyboard::{
    InteractionState, RoutedAction, global_key_context, normalized_physical_key, route_action,
};
use super::logs::LogsView;
use super::menu::{
    About, NewShow, NewShowFromTemplate, OpenShow, Quit, SaveShow, SaveShowAs, SoftwareUpdates,
};
#[cfg(target_os = "macos")]
use super::menu::{Hide, HideOthers};
use super::scenes::ScenesView;
use super::session_guard::{GuardChoice, GuardEffect, SessionAction, SessionGuard, SessionStatus};
use super::settings_view::SettingsView;
use super::shell::AppShell;
use super::state::{GoSubmissionGuard, session_display_name};
use super::{CommandDispatcher, MainTab, PresentationState, UiEvent};

/// The install plan has exactly one owner at each restart phase.
#[derive(Default)]
enum UpdateRestart {
    #[default]
    Idle,
    Preparing {
        command_id: u64,
    },
    AwaitingSession(UpdateInstallPlan),
    Disconnecting {
        command_id: u64,
    },
}

impl UpdateRestart {
    fn preparing_finished(&mut self, command_id: u64) -> bool {
        if !matches!(self, Self::Preparing { command_id: current } if *current == command_id) {
            return false;
        }
        *self = Self::Idle;
        true
    }

    fn disconnect_finished(&mut self, command_id: u64) -> bool {
        if !matches!(self, Self::Disconnecting { command_id: current } if *current == command_id) {
            return false;
        }
        *self = Self::Idle;
        true
    }

    fn worker_pending(&self) -> bool {
        matches!(self, Self::Preparing { .. } | Self::Disconnecting { .. })
    }

    fn take_plan(&mut self) -> Option<UpdateInstallPlan> {
        if !matches!(self, Self::AwaitingSession(_)) {
            return None;
        }
        match std::mem::take(self) {
            Self::AwaitingSession(plan) => Some(plan),
            _ => unreachable!("phase checked above"),
        }
    }
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum OrdinarySave {
    #[default]
    Idle,
    Saving(u64),
    ChoosingDestination,
}

pub struct AppRoot {
    presentation: PresentationState,
    dispatcher: CommandDispatcher,
    focus: FocusHandle,
    shell: Entity<AppShell>,
    cue_lists: Entity<CueListsView>,
    connection: Rc<RefCell<ConnectionState>>,
    connection_focus: FocusHandle,
    connection_return_focus: Rc<RefCell<Option<FocusHandle>>>,
    latest_snapshot: Rc<RefCell<AppViewState>>,
    go_submissions: Rc<RefCell<GoSubmissionGuard>>,
    ordinary_save: Cell<OrdinarySave>,
    session_guard: RefCell<SessionGuard>,
    update_restart: RefCell<UpdateRestart>,
}

impl AppRoot {
    /// @cc [owner:mixxorz,label:accessibility;keyboard] session-action-focus
    /// AppRoot MUST establish a live tracked action context before the startup modal can open. After
    /// that modal closes, fixed session and Quit shortcuts and in-app session-menu actions MUST
    /// reach AppRoot without requiring another pointer or focus event.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn new(
        dispatcher: CommandDispatcher,
        projections: ProjectionSubscription,
        ui_events: mpsc::UnboundedReceiver<UiEvent>,
        scenes: Entity<ScenesView>,
        cue_lists: Entity<CueListsView>,
        settings: Entity<SettingsView>,
        go_submissions: Rc<RefCell<GoSubmissionGuard>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        dispatcher.bridge_projections(projections);
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        let initial = AppViewState::default();
        let connection = Rc::new(RefCell::new(ConnectionState::startup()));
        let connection_focus = cx.focus_handle();
        let connection_return_focus = Rc::new(RefCell::new(Some(focus.clone())));
        connection_focus.focus(window, cx);
        let latest_snapshot = Rc::new(RefCell::new(initial.clone()));
        let open_connection_state = connection.clone();
        let open_connection_focus = connection_focus.clone();
        let open_connection_return_focus = connection_return_focus.clone();
        let open_snapshot = latest_snapshot.clone();
        let open_dispatcher = dispatcher.clone();
        let open_connection_fallback_focus = focus.clone();
        let shell = cx.new(|cx| {
            AppShell::new(
                initial.clone(),
                dispatcher.clone(),
                scenes,
                cue_lists.clone(),
                cx.new(|cx| super::vocals::VocalsView::new(dispatcher.clone(), window, cx)),
                settings,
                cx.new(|_| LogsView::new(initial)),
                go_submissions.clone(),
                focus.clone(),
                move |window, cx| {
                    if !open_connection_state.borrow().is_visible() {
                        *open_connection_return_focus.borrow_mut() = Some(
                            window
                                .focused(cx)
                                .unwrap_or_else(|| open_connection_fallback_focus.clone()),
                        );
                    }
                    open_connection_state.borrow_mut().open_manual();
                    open_connection_focus.focus(window, cx);
                    let systems = open_snapshot.borrow().discovered_lv1_systems.clone();
                    begin_automatic_latency_probes(
                        &open_connection_state,
                        &systems,
                        |session_id, attempt_id, identity| {
                            open_dispatcher.probe_latency(session_id, attempt_id, identity, None);
                        },
                    );
                    window.refresh();
                },
                cx,
            )
        });

        Self::spawn_event_pump(ui_events, cx);
        Self::spawn_discovery_refresh(dispatcher.clone(), connection.clone(), cx);

        dispatcher.dispatch(|commands| async move {
            commands.startup_auto_connect_lv1().await.map(|_| ())
        });

        window.set_window_title(&super::format_session_window_title(
            "Untitled Session",
            false,
        ));

        let session_guard = SessionGuard::new(dispatcher.session_transition_indicator());
        Self {
            presentation: PresentationState::default(),
            dispatcher,
            focus,
            shell,
            cue_lists,
            connection,
            connection_focus,
            connection_return_focus,
            latest_snapshot,
            go_submissions,
            ordinary_save: Cell::new(OrdinarySave::Idle),
            session_guard: RefCell::new(session_guard),
            update_restart: RefCell::new(UpdateRestart::Idle),
        }
    }

    fn spawn_event_pump(mut ui_events: mpsc::UnboundedReceiver<UiEvent>, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            while let Some(event) = ui_events.recv().await {
                if this
                    .update_in(cx, |this, window, cx| this.handle_event(event, window, cx))
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();
    }

    fn spawn_discovery_refresh(
        dispatcher: CommandDispatcher,
        connection: Rc<RefCell<ConnectionState>>,
        cx: &mut Context<Self>,
    ) {
        let executor = cx.background_executor().clone();
        cx.spawn(async move |_, _| {
            loop {
                if connection.borrow().is_visible() {
                    dispatcher.dispatch(|commands| async move {
                        commands.refresh_lv1_discovery(None).await.map(|_| ())
                    });
                }
                executor.timer(Duration::from_secs(5)).await;
            }
        })
        .detach();
    }

    fn handle_event(&mut self, event: UiEvent, window: &mut Window, cx: &mut Context<Self>) {
        match event {
            UiEvent::Snapshot(snapshot) => {
                let snapshot = *snapshot;
                if !self.presentation.accept_snapshot(snapshot.clone()) {
                    return;
                }
                let previous_update_status = self.latest_snapshot.borrow().updates.status.clone();
                if previous_update_status != snapshot.updates.status {
                    let message = match snapshot.updates.status {
                        UpdateStatus::Available => Some(
                            "An update is available. Open Software Updates in the session menu to download it.",
                        ),
                        UpdateStatus::Ready => Some(
                            "The update is downloaded. Open Software Updates to update and restart.",
                        ),
                        UpdateStatus::UpToDate => Some("Advanced Show Control is up to date."),
                        _ => None,
                    };
                    if let Some(message) = message {
                        window.push_notification(Notification::info(message), cx);
                    }
                }
                let connection_was_visible = self.connection.borrow().is_visible();
                self.connection
                    .borrow_mut()
                    .close_startup_if_connected(&snapshot);
                if connection_was_visible && !self.connection.borrow().is_visible() {
                    self.restore_connection_focus(window, cx);
                }
                self.go_submissions.borrow_mut().observe_snapshot(&snapshot);
                *self.latest_snapshot.borrow_mut() = snapshot.clone();
                window.set_window_title(&self.presentation.window_title());
                self.shell
                    .update(cx, |shell, cx| shell.set_snapshot(snapshot, window, cx));
                self.sync_connection_dialog(window, cx);
            }
            UiEvent::CommandStarted { command_id } => {
                self.presentation.command_started(command_id);
                let mut connection = self.connection.borrow_mut();
                if connection.pending_command_id() == Some(command_id) {
                    connection.command_error = None;
                }
                drop(connection);
                window.refresh();
                cx.notify();
            }
            UiEvent::CommandFinished { command_id, result } => {
                let guard_effect = self
                    .session_guard
                    .borrow_mut()
                    .command_finished(command_id, result.is_ok());
                self.finish_command_event(command_id, result, window, cx);
                self.apply_guard_effect(guard_effect, window, cx);
            }
            UiEvent::CueRecallFinished { command_id, result } => {
                let snapshot = self.latest_snapshot.borrow();
                let recalled_entry_id = result.as_ref().ok().map(|result| result.recalled_entry_id);
                if !self.go_submissions.borrow_mut().finish(
                    command_id,
                    recalled_entry_id,
                    &snapshot,
                ) {
                    return;
                }
                drop(snapshot);
                self.cue_lists.update(cx, |_, cx| cx.notify());
                self.shell.update(cx, |_, cx| cx.notify());
                self.finish_command_event(command_id, result.map(|_| ()), window, cx);
            }
            UiEvent::SaveDestinationRequired { command_id } => {
                if self.ordinary_save.get() == OrdinarySave::Saving(command_id) {
                    self.ordinary_save.set(OrdinarySave::Idle);
                    if !window.has_active_prompt()
                        && !self.shell.read(cx).shortcut_capture_active(cx)
                        && !self.modal_open(window, cx)
                    {
                        self.prompt_to_save(false, cx);
                    }
                }
            }
            UiEvent::SessionStateQueryFinished { query_id, result } => {
                let result = result.map(|state| SessionStatus {
                    path: state.show_file_path,
                    name: state.show_file_name,
                    dirty: state.show_file_dirty,
                });
                let effect = self
                    .session_guard
                    .borrow_mut()
                    .state_query_finished(query_id, result);
                if effect == GuardEffect::None {
                    return;
                }
                if modal_surface_active(
                    window.has_active_prompt(),
                    window.has_active_dialog(cx),
                    self.connection.borrow().is_visible() || self.shell.read(cx).modal_open(cx),
                ) {
                    self.session_guard.borrow_mut().cancel_pending();
                    self.apply_guard_effect(
                        GuardEffect::Error(
                            "The session action was cancelled because another dialog opened."
                                .to_string(),
                        ),
                        window,
                        cx,
                    );
                } else {
                    self.apply_guard_effect(effect, window, cx);
                }
            }
            UiEvent::UpdateInstallPrepared { command_id, result } => {
                if !self
                    .update_restart
                    .borrow_mut()
                    .preparing_finished(command_id)
                {
                    return;
                }
                self.finish_command_event(
                    command_id,
                    result.as_ref().map(|_| ()).map_err(Clone::clone),
                    window,
                    cx,
                );
                match result {
                    Ok(plan) if !self.action_blocked(window, cx) => {
                        *self.update_restart.borrow_mut() = UpdateRestart::AwaitingSession(plan);
                        self.request_session_action(SessionAction::UpdateAndRestart, window, cx);
                    }
                    Ok(_) => window.push_notification(
                        Notification::error(
                            "The update was cancelled because another dialog opened.",
                        ),
                        cx,
                    ),
                    Err(_) => {}
                }
            }
            UiEvent::UpdateShutdownPrepared { command_id, result } => {
                if !self
                    .update_restart
                    .borrow_mut()
                    .disconnect_finished(command_id)
                {
                    return;
                }
                self.finish_command_event(
                    command_id,
                    result.as_ref().map(|_| ()).map_err(Clone::clone),
                    window,
                    cx,
                );
                match result {
                    Ok(plan)
                        if !window.has_active_prompt()
                            && !self.modal_open(window, cx)
                            && !self.shell.read(cx).shortcut_capture_active(cx) =>
                    {
                        self.arm_update_and_quit(plan, window, cx);
                    }
                    Ok(_) => {
                        self.session_guard.borrow_mut().cancel_pending();
                        window.push_notification(
                            Notification::error(
                                "The update was cancelled because another dialog opened.",
                            ),
                            cx,
                        );
                    }
                    Err(_) => {
                        self.session_guard.borrow_mut().cancel_pending();
                    }
                }
            }

            UiEvent::LatencyMeasured {
                session_id,
                attempt_id,
                identity,
                result,
            } => {
                apply_latency_result(
                    &self.connection,
                    session_id,
                    attempt_id,
                    &identity,
                    result,
                    window,
                );
                self.sync_connection_dialog(window, cx);
            }
        }
    }

    fn finish_command_event(
        &mut self,
        command_id: u64,
        result: Result<(), String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.ordinary_save.get() == OrdinarySave::Saving(command_id) {
            self.ordinary_save.set(OrdinarySave::Idle);
        }
        let was_connection_command =
            self.connection.borrow().pending_command_id() == Some(command_id);
        let completed_error = result.as_ref().err().cloned();
        self.connection.borrow_mut().finish_command(command_id);
        let failed = result.is_err();
        let is_latest_command = self.presentation.complete_command(command_id, result);
        self.shell.update(cx, |shell, cx| {
            shell.command_finished(command_id, failed, window, cx)
        });
        if was_connection_command {
            self.connection.borrow_mut().command_error = completed_error.clone();
        }
        if is_latest_command && let Some(error) = completed_error {
            window.push_notification(Notification::error(error), cx);
        }
        self.sync_connection_dialog(window, cx);
        cx.notify();
    }

    fn sync_connection_dialog(&self, window: &mut Window, cx: &mut Context<Self>) {
        let visible = self.connection.borrow().is_visible();
        if !visible {
            return;
        }

        let systems = self.latest_snapshot.borrow().discovered_lv1_systems.clone();
        let dispatcher = self.dispatcher.clone();
        begin_automatic_latency_probes(
            &self.connection,
            &systems,
            move |session_id, attempt_id, identity| {
                dispatcher.probe_latency(session_id, attempt_id, identity, None);
            },
        );

        window.refresh();
        cx.notify();
    }

    pub fn open_connection(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.connection.borrow().is_visible() {
            *self.connection_return_focus.borrow_mut() =
                Some(window.focused(cx).unwrap_or_else(|| self.focus.clone()));
        }
        self.connection.borrow_mut().open_manual();
        self.connection_focus.focus(window, cx);
        self.sync_connection_dialog(window, cx);
    }

    fn restore_connection_focus(&self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(focus) = self.connection_return_focus.borrow_mut().take() {
            focus.focus(window, cx);
        } else {
            self.focus.focus(window, cx);
        }
    }

    pub(super) fn handle_close_request(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.update_restart.borrow().worker_pending()
            || modal_surface_active(
                window.has_active_prompt(),
                window.has_active_dialog(cx),
                self.connection.borrow().is_visible() || self.shell.read(cx).modal_open(cx),
            )
        {
            return false;
        }
        let (accept, effect) = self.session_guard.borrow_mut().request_close();
        self.apply_guard_effect(effect, window, cx);
        accept
    }

    fn request_session_action(
        &mut self,
        action: SessionAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let effect = self.session_guard.borrow_mut().request(action);
        self.apply_guard_effect(effect, window, cx);
    }

    fn apply_guard_effect(
        &mut self,
        effect: GuardEffect,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match effect {
            GuardEffect::None => {}
            GuardEffect::QueryState => {
                let query_id = self.dispatcher.query_show_session_state();
                self.session_guard.borrow_mut().query_started(query_id);
            }
            GuardEffect::Prompt(name) => self.prompt_for_dirty_session(&name, window, cx),
            GuardEffect::ChooseSaveDestination => self.prompt_for_guarded_save_destination(cx),
            GuardEffect::SaveCurrent => {
                let command_id = self.dispatcher.dispatch_serial(|commands| async move {
                    if commands.save_show_file(None).await?.is_none() {
                        return Err("The session no longer has a save destination.".to_string());
                    }
                    Ok(())
                });
                self.session_guard.borrow_mut().save_started(command_id);
            }
            GuardEffect::SaveTo(path) => {
                let command_id = self.dispatcher.dispatch_serial(move |commands| async move {
                    commands.save_show_file(Some(path)).await.map(|_| ())
                });
                self.session_guard.borrow_mut().save_started(command_id);
            }
            GuardEffect::Continue(action) => match action {
                SessionAction::New => self.new_show(),
                SessionAction::NewFromTemplate => self.prompt_for_show_file(true, cx),
                SessionAction::Open => self.prompt_for_show_file(false, cx),
                SessionAction::Quit => {
                    self.session_guard.borrow_mut().cancel_pending();
                    cx.quit();
                }
                SessionAction::UpdateAndRestart => self.continue_update_restart(window, cx),
            },
            GuardEffect::Error(message) => {
                window.push_notification(Notification::error(message), cx);
            }
        }
        if !self.session_guard.borrow().is_pending()
            && matches!(
                *self.update_restart.borrow(),
                UpdateRestart::AwaitingSession(_)
            )
        {
            *self.update_restart.borrow_mut() = UpdateRestart::Idle;
        }
    }

    /// @cc [owner:mixxorz,label:product;presentation] dirty-session-prompt-names-authoritative-session
    /// The unsaved-changes prompt MUST name the Show session returned by the accepted authoritative
    /// preflight and offer Save, Don’t Save, and Cancel in that order; it MUST NOT use a stale
    /// projected session name.
    fn prompt_for_dirty_session(&self, name: &str, window: &mut Window, cx: &mut Context<Self>) {
        let response = window.prompt(
            PromptLevel::Warning,
            &dirty_session_prompt_title(name),
            None,
            &DIRTY_SESSION_PROMPT_CHOICES,
            cx,
        );
        cx.spawn(async move |this, cx| {
            let choice = match response.await {
                Ok(0) => GuardChoice::Save,
                Ok(1) => GuardChoice::Discard,
                _ => GuardChoice::Cancel,
            };
            let _ = this.update_in(cx, |this, window, cx| {
                let effect = this.session_guard.borrow_mut().choose(choice);
                this.apply_guard_effect(effect, window, cx);
            });
        })
        .detach();
    }

    fn prompt_for_guarded_save_destination(&self, cx: &mut Context<Self>) {
        let folder = crate::show_file::default_show_folder();
        let file_name = suggested_save_file_name(self.presentation.snapshot(), false);
        let response = cx.prompt_for_new_path(&folder, Some(&file_name));
        cx.spawn(async move |this, cx| match response.await {
            Ok(Ok(path)) => {
                let path = path.map(ensure_show_file_extension);
                let _ = this.update_in(cx, |this, window, cx| {
                    let effect = this.session_guard.borrow_mut().save_destination(path);
                    this.apply_guard_effect(effect, window, cx);
                });
            }
            Ok(Err(error)) => {
                let _ = this.update_in(cx, |this, window, cx| {
                    let effect = this.session_guard.borrow_mut().save_destination(None);
                    this.apply_guard_effect(effect, window, cx);
                    window.push_notification(
                        Notification::error(format!("Could not open the save picker: {error}")),
                        cx,
                    );
                });
            }
            Err(error) => {
                let _ = this.update_in(cx, |this, window, cx| {
                    let effect = this.session_guard.borrow_mut().save_destination(None);
                    this.apply_guard_effect(effect, window, cx);
                    window.push_notification(
                        Notification::error(format!(
                            "The save picker did not return a result: {error}"
                        )),
                        cx,
                    );
                });
            }
        })
        .detach();
    }

    fn new_show(&self) {
        self.ordinary_save.set(OrdinarySave::Idle);
        let command_id = self
            .dispatcher
            .dispatch_serial(|commands| async move { commands.new_show_file().await.map(|_| ()) });
        self.session_guard
            .borrow_mut()
            .continuation_started(command_id);
    }

    fn prompt_for_show_file(&self, from_template: bool, cx: &mut Context<Self>) {
        self.ordinary_save.set(OrdinarySave::Idle);
        let response = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some(
                if from_template {
                    "Open Template"
                } else {
                    "Open Session"
                }
                .into(),
            ),
        });
        cx.spawn(async move |this, cx| {
            let kind = if from_template { "template" } else { "session" };
            let result = match response.await {
                Ok(Ok(paths)) => Ok(paths.and_then(|paths| paths.into_iter().next())),
                Ok(Err(error)) => Err(format!("Could not open the {kind} picker: {error}")),
                Err(error) => Err(format!(
                    "The {kind} picker did not return a result: {error}"
                )),
            };
            let _ = this.update_in(cx, |this, window, cx| {
                if !this.session_guard.borrow().is_continuing() {
                    return;
                }
                let result = if window.has_active_prompt() || this.modal_open(window, cx) {
                    Err(
                        "The session action was cancelled because another dialog opened."
                            .to_string(),
                    )
                } else {
                    result
                };
                match result {
                    Ok(Some(path)) if is_show_file_path(&path) => {
                        let command_id =
                            this.dispatcher.dispatch_serial(move |commands| async move {
                                if from_template {
                                    commands
                                        .new_show_file_from_template(Some(path))
                                        .await
                                        .map(|_| ())
                                } else {
                                    commands.open_show_file(Some(path)).await.map(|_| ())
                                }
                            });
                        this.session_guard
                            .borrow_mut()
                            .continuation_started(command_id);
                    }
                    result => {
                        this.session_guard.borrow_mut().cancel_pending();
                        let error = match result {
                            Ok(Some(_)) => {
                                Some(format!("Select an Advanced Show Control {kind} (.ascs)."))
                            }
                            Ok(None) => None,
                            Err(error) => Some(error),
                        };
                        if let Some(error) = error {
                            window.push_notification(Notification::error(error), cx);
                        }
                    }
                }
            });
        })
        .detach();
    }

    pub fn save_show(&self) {
        self.ordinary_save
            .set(OrdinarySave::Saving(self.dispatcher.save_show()));
    }

    pub fn save_show_as(&self, cx: &mut Context<Self>) {
        self.ordinary_save.set(OrdinarySave::Idle);
        self.prompt_to_save(true, cx);
    }

    fn prompt_to_save(&self, save_as: bool, cx: &mut Context<Self>) {
        self.ordinary_save.set(OrdinarySave::ChoosingDestination);
        let folder = crate::show_file::default_show_folder();
        let file_name = suggested_save_file_name(self.presentation.snapshot(), save_as);
        let response = cx.prompt_for_new_path(&folder, Some(&file_name));
        let dispatcher = self.dispatcher.clone();
        cx.spawn(async move |this, cx| {
            let response = response.await;
            let _ = this.update(cx, |this, _| this.ordinary_save.set(OrdinarySave::Idle));
            match response {
                Ok(Ok(Some(path))) => {
                    let path = ensure_show_file_extension(path);
                    let command_id = dispatcher.dispatch_serial(move |commands| async move {
                        if save_as {
                            commands.save_show_file_as(Some(path)).await.map(|_| ())
                        } else {
                            commands.save_show_file(Some(path)).await.map(|_| ())
                        }
                    });
                    let _ = this.update(cx, |this, _| {
                        this.ordinary_save.set(OrdinarySave::Saving(command_id));
                    });
                }
                Ok(Ok(None)) => {}
                Ok(Err(error)) => Self::push_async_error(
                    &this,
                    format!("Could not open the save picker: {error}"),
                    cx,
                ),
                Err(error) => Self::push_async_error(
                    &this,
                    format!("The save picker did not return a result: {error}"),
                    cx,
                ),
            }
        })
        .detach();
    }

    fn push_async_error(
        this: &gpui_kit::WeakEntity<Self>,
        message: String,
        cx: &mut gpui_kit::AsyncApp,
    ) {
        let _ = this.update_in(cx, |_, window, cx| {
            window.push_notification(Notification::error(message), cx)
        });
    }

    fn modal_open(&self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        self.connection.borrow().is_visible()
            || window.has_active_dialog(cx)
            || self.shell.read(cx).modal_open(cx)
    }

    /// Session actions MUST remain blocked while shortcut capture, a native prompt/dialog, an app
    /// modal, or another destructive-session guard is active.
    fn action_blocked(&self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.shell.read(cx).shortcut_capture_active(cx) {
            // Let Settings capture the key without running the menu action.
            cx.propagate();
            return true;
        }
        window.has_active_prompt()
            || self.modal_open(window, cx)
            || self.session_guard.borrow().is_pending()
            || self.update_restart.borrow().worker_pending()
    }

    /// @cc [owner:mixxorz,label:product;persistence] update-restart-uses-session-guard
    /// An update MUST be armed only by an explicit UpdateAndRestart continuation after the existing
    /// dirty-session guard admits it. The guard MUST remain busy through the asynchronous disconnect
    /// and installer handoff; cancellation, disconnect failure, or modal interference MUST NOT arm
    /// the update and MUST release the pending action.
    fn continue_update_restart(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let plan = self.update_restart.borrow_mut().take_plan();
        if let Some(plan) = plan {
            let command_id = self.dispatcher.disconnect_for_update(plan);
            *self.update_restart.borrow_mut() = UpdateRestart::Disconnecting { command_id };
            self.session_guard
                .borrow_mut()
                .continuation_started(command_id);
        } else {
            self.session_guard.borrow_mut().cancel_pending();
            window.push_notification(
                Notification::error("The downloaded update is no longer available."),
                cx,
            );
        }
    }

    fn arm_update_and_quit(
        &mut self,
        plan: UpdateInstallPlan,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let result = self.dispatcher.arm_update_install(plan);
        self.session_guard.borrow_mut().cancel_pending();
        match result {
            Ok(()) => cx.quit(),
            Err(error) => window.push_notification(Notification::error(error), cx),
        }
    }

    fn on_software_updates(
        &mut self,
        _: &SoftwareUpdates,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.action_blocked(window, cx) {
            return;
        }
        let update = self.latest_snapshot.borrow().updates.clone();
        match update.status {
            UpdateStatus::Ready => {
                let version = update
                    .available_version
                    .as_deref()
                    .unwrap_or("the new version");
                let detail = format!(
                    "Install {version}? Advanced Show Control will disconnect from LV1, quit, and restart. You will be asked to save any unsaved session changes."
                );
                let response = window.prompt(
                    PromptLevel::Warning,
                    "Update and restart?",
                    Some(&detail),
                    &["Update and restart", "Cancel"],
                    cx,
                );
                cx.spawn(async move |this, cx| {
                    if response.await != Ok(0) {
                        return;
                    }
                    let _ = this.update_in(cx, |this, window, cx| {
                        if !this.action_blocked(window, cx) {
                            *this.update_restart.borrow_mut() = UpdateRestart::Preparing {
                                command_id: this.dispatcher.prepare_update_install(),
                            };
                        }
                    });
                })
                .detach();
            }
            UpdateStatus::Available => {
                let version = update
                    .available_version
                    .as_deref()
                    .unwrap_or("a new version");
                let detail = format!(
                    "Version {version} is available. Downloading will not close the app; installation requires a separate Update and restart confirmation."
                );
                let response = window.prompt(
                    PromptLevel::Info,
                    "Update available",
                    Some(&detail),
                    &["Download update", "Cancel"],
                    cx,
                );
                cx.spawn(async move |this, cx| {
                    if response.await != Ok(0) {
                        return;
                    }
                    let _ = this.update_in(cx, |this, window, cx| {
                        if !this.action_blocked(window, cx) {
                            this.dispatcher.dispatch(|commands| async move {
                                commands.download_update().await
                            });
                        }
                    });
                })
                .detach();
            }
            UpdateStatus::Checking | UpdateStatus::Downloading => {
                let detail = if update.status == UpdateStatus::Checking {
                    "Checking for updates…"
                } else {
                    "Downloading the update. You can continue using the app."
                };
                let _response = window.prompt(
                    PromptLevel::Info,
                    "Software Updates",
                    Some(detail),
                    &["OK"],
                    cx,
                );
            }
            UpdateStatus::Unavailable => {
                let detail = update.error.as_deref().unwrap_or("Updates are unavailable in this copy of Advanced Show Control. Install the latest release from GitHub to enable updates.");
                let _response = window.prompt(
                    PromptLevel::Info,
                    "Software Updates",
                    Some(detail),
                    &["OK"],
                    cx,
                );
            }
            _ => {
                self.dispatcher
                    .dispatch(|commands| async move { commands.check_for_updates().await });
            }
        }
    }

    fn on_about(&mut self, _: &About, window: &mut Window, cx: &mut Context<Self>) {
        if !self.action_blocked(window, cx) {
            let _response = window.prompt(
                PromptLevel::Info,
                "Advanced Show Control",
                Some(about_detail()),
                &["OK"],
                cx,
            );
        }
    }

    fn on_new_show(&mut self, _: &NewShow, window: &mut Window, cx: &mut Context<Self>) {
        if !self.action_blocked(window, cx) {
            self.request_session_action(SessionAction::New, window, cx);
        }
    }

    fn on_new_show_from_template(
        &mut self,
        _: &NewShowFromTemplate,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.action_blocked(window, cx) {
            self.request_session_action(SessionAction::NewFromTemplate, window, cx);
        }
    }

    fn on_open_show(&mut self, _: &OpenShow, window: &mut Window, cx: &mut Context<Self>) {
        if !self.action_blocked(window, cx) {
            self.request_session_action(SessionAction::Open, window, cx);
        }
    }

    fn on_save_show(&mut self, _: &SaveShow, window: &mut Window, cx: &mut Context<Self>) {
        if !self.action_blocked(window, cx) {
            self.save_show();
        }
    }

    fn on_save_show_as(&mut self, _: &SaveShowAs, window: &mut Window, cx: &mut Context<Self>) {
        if !self.action_blocked(window, cx) {
            self.save_show_as(cx);
        }
    }

    #[cfg(target_os = "macos")]
    fn on_hide(&mut self, _: &Hide, _: &mut Window, cx: &mut Context<Self>) {
        if self.shell.read(cx).shortcut_capture_active(cx) {
            cx.propagate();
        } else {
            cx.hide();
        }
    }

    #[cfg(target_os = "macos")]
    fn on_hide_others(&mut self, _: &HideOthers, _: &mut Window, cx: &mut Context<Self>) {
        if self.shell.read(cx).shortcut_capture_active(cx) {
            cx.propagate();
        } else {
            cx.hide_other_apps();
        }
    }

    fn on_quit(&mut self, _: &Quit, window: &mut Window, cx: &mut Context<Self>) {
        if !self.action_blocked(window, cx) {
            self.request_session_action(SessionAction::Quit, window, cx);
        }
    }

    /// @cc [owner:mixxorz,label:safety;keyboard] go-shortcut-routing
    /// A matching GO keydown MUST be consumed and each distinct non-held press with a resolvable
    /// projected cue MUST dispatch while fewer than eight GO commands are unsettled, including while
    /// earlier recalls are pending. Repeats and key events owned by editable controls, dialogs, or an
    /// open session menu MUST NOT dispatch.
    fn on_key_down(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let connection_modal_open = self.connection.borrow().is_visible();
        let custom_modal_open = self.shell.read(cx).modal_open(cx);
        let key = normalized_physical_key(&event.keystroke);
        if connection_modal_open && key == "Escape" {
            self.connection.borrow_mut().close();
            self.restore_connection_focus(window, cx);
            cx.stop_propagation();
            cx.notify();
            return;
        }
        if custom_modal_open && key == "Escape" {
            self.shell.update(cx, |shell, cx| {
                shell.dismiss_modal(window, cx);
            });
            cx.stop_propagation();
            return;
        }
        if !connection_modal_open
            && !custom_modal_open
            && !window.has_active_dialog(cx)
            && !self.shell.read(cx).session_menu_open()
            && self.shell.read(cx).active_tab() == MainTab::CueLists
            && (self.cue_lists.read(cx).editor_focused(window, cx)
                || (key == "Escape" && self.cue_lists.read(cx).editor_open()))
        {
            if self
                .cue_lists
                .update(cx, |view, cx| view.editor_key(&key, window, cx))
            {
                cx.stop_propagation();
            }
            return;
        }
        let interaction = InteractionState {
            modal_open: connection_modal_open
                || window.has_active_dialog(cx)
                || custom_modal_open
                || self.shell.read(cx).session_menu_open(),
            editable_focused: event.prefer_character_input,
        };
        let capture_active = self.shell.read(cx).shortcut_capture_active(cx);
        let snapshot = self.presentation.snapshot();
        let Some(action) = route_action(
            event,
            capture_active,
            interaction,
            &snapshot.settings.keyboard_shortcuts.go,
            &snapshot.settings.keyboard_shortcuts.cue,
        ) else {
            return;
        };

        match action {
            RoutedAction::Go => {
                cx.stop_propagation();
                if event.is_held {
                    return;
                }
                self.shell.update(cx, |shell, cx| {
                    shell.submit_go(window, cx);
                });
            }
            RoutedAction::Cue => {
                cx.stop_propagation();
                if event.is_held || self.shell.read(cx).active_tab() != MainTab::CueLists {
                    return;
                }
                self.cue_lists
                    .update(cx, |cue_lists, cx| cue_lists.cue_selected(cx));
            }
        }
    }
}

const DIRTY_SESSION_PROMPT_CHOICES: [&str; 3] = ["Save", "Don’t Save", "Cancel"];

fn dirty_session_prompt_title(show_file_name: &str) -> String {
    format!(
        "Do you want to save changes to “{}”?",
        session_display_name(show_file_name)
    )
}

fn modal_surface_active(native_prompt: bool, native_dialog: bool, custom_modal: bool) -> bool {
    native_prompt || native_dialog || custom_modal
}

fn about_detail() -> &'static str {
    concat!(
        "Release ",
        env!("ASC_RELEASE_ID"),
        " (",
        env!("ASC_RELEASE_VERSION"),
        ")",
        "\n\nGPUI Kit desktop control for Waves eMotion LV1 scene fades.",
        "\n\nGPL-3.0-or-later",
        "\nhttps://mitchel.me/advanced-show-control/"
    )
}

fn is_show_file_path(path: &std::path::Path) -> bool {
    path.extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| extension.eq_ignore_ascii_case("ascs"))
}

fn suggested_save_file_name(snapshot: &AppViewState, save_as: bool) -> String {
    if !save_as {
        return "Untitled Session.ascs".to_string();
    }
    if snapshot.show_file_name.ends_with(".ascs") {
        snapshot.show_file_name.clone()
    } else {
        format!("{}.ascs", snapshot.show_file_name)
    }
}

fn ensure_show_file_extension(mut path: std::path::PathBuf) -> std::path::PathBuf {
    if !is_show_file_path(&path) {
        path.set_extension("ascs");
    }
    path
}

impl Render for AppRoot {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let root = div()
            .id("advanced-show-control")
            .relative()
            .size_full()
            .key_context(global_key_context())
            .track_focus(&self.focus)
            .on_action(cx.listener(Self::on_about))
            .on_action(cx.listener(Self::on_software_updates))
            .on_action(cx.listener(Self::on_new_show))
            .on_action(cx.listener(Self::on_new_show_from_template))
            .on_action(cx.listener(Self::on_open_show))
            .on_action(cx.listener(Self::on_save_show))
            .on_action(cx.listener(Self::on_save_show_as))
            .on_action(cx.listener(Self::on_quit));
        #[cfg(target_os = "macos")]
        let root = root
            .on_action(cx.listener(Self::on_hide))
            .on_action(cx.listener(Self::on_hide_others));
        let connection_visible = self.connection.borrow().is_visible();
        root.on_key_down(cx.listener(Self::on_key_down))
            .child(self.shell.clone())
            .when(connection_visible, |root| {
                root.child(render_connection_overlay(
                    self.latest_snapshot.borrow().clone(),
                    self.connection.clone(),
                    self.dispatcher.clone(),
                    &self.connection_focus,
                    ConnectionFocusRestore::new(
                        self.connection_return_focus.clone(),
                        self.focus.clone(),
                    ),
                    cx,
                ))
            })
            .children(Root::render_sheet_layer(window, cx))
            .children(Root::render_dialog_layer(window, cx))
            .children(Root::render_notification_layer(window, cx))
    }
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};

    use super::{
        DIRTY_SESSION_PROMPT_CHOICES, UpdateRestart, dirty_session_prompt_title,
        ensure_show_file_extension, is_show_file_path, modal_surface_active,
        suggested_save_file_name,
    };
    use crate::projector::AppViewState;

    #[test]
    fn restart_worker_results_must_match_both_phase_and_command() {
        let mut restart = UpdateRestart::Preparing { command_id: 4 };
        assert!(!restart.disconnect_finished(4));
        assert!(!restart.preparing_finished(3));
        assert!(restart.worker_pending());
        assert!(restart.preparing_finished(4));
        assert!(!restart.worker_pending());
        restart = UpdateRestart::Disconnecting { command_id: 5 };
        assert!(!restart.preparing_finished(5));
        assert!(restart.disconnect_finished(5));
        assert!(!restart.disconnect_finished(5));
    }

    #[test]
    fn dirty_session_prompt_names_the_session_and_uses_standard_choices() {
        assert_eq!(
            dirty_session_prompt_title("Tour.Show.ascs"),
            "Do you want to save changes to “Tour.Show”?"
        );
        assert_eq!(
            dirty_session_prompt_title("Untitled Session"),
            "Do you want to save changes to “Untitled Session”?"
        );
        assert_eq!(
            DIRTY_SESSION_PROMPT_CHOICES,
            ["Save", "Don’t Save", "Cancel"]
        );
    }

    #[test]
    fn close_request_is_blocked_while_any_modal_surface_is_active() {
        assert!(!modal_surface_active(false, false, false));
        assert!(modal_surface_active(true, false, false));
        assert!(modal_surface_active(false, true, false));
        assert!(modal_surface_active(false, false, true));
    }

    #[test]
    fn show_file_paths_require_the_session_extension_case_insensitively() {
        assert!(is_show_file_path(Path::new("show.ascs")));
        assert!(is_show_file_path(Path::new("show.ASCS")));
        assert!(!is_show_file_path(Path::new("show.json")));
        assert!(!is_show_file_path(Path::new("show")));
    }

    #[test]
    fn save_paths_gain_the_session_extension_only_when_missing() {
        assert_eq!(
            ensure_show_file_extension(PathBuf::from("show")),
            PathBuf::from("show.ascs")
        );
        assert_eq!(
            ensure_show_file_extension(PathBuf::from("show.txt")),
            PathBuf::from("show.ascs")
        );
    }

    #[test]
    fn ordinary_save_uses_an_untitled_suggestion_when_the_authoritative_path_is_empty() {
        let stale_snapshot = AppViewState {
            show_file_name: "Source Template.ascs".to_string(),
            ..Default::default()
        };

        assert_eq!(
            suggested_save_file_name(&stale_snapshot, false),
            "Untitled Session.ascs"
        );
        assert_eq!(
            suggested_save_file_name(&stale_snapshot, true),
            "Source Template.ascs"
        );
    }
}
