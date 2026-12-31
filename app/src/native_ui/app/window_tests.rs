use super::*;
use crate::application::ApplicationCommandContext;
use crate::lifecycle::AppLifecycle;
use crate::native_ui::{menu, ui_event_channel};
use crate::projector::{AppConnectionState, projection_channel};
use crate::runtime::events::AppEventBus;
use crate::updates::{UpdateState, UpdatesCommand};
use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{InputEvent as _, ScrollDelta, point, px, size};

struct TestApp {
    handle: gpui_kit::WindowHandle<Root>,
    events: mpsc::UnboundedSender<UiEvent>,
    requests: mpsc::Receiver<UpdatesCommand>,
    _show: crate::show::ShowActorTask,
    cues: Entity<CueListsView>,
    _settings: mpsc::Receiver<crate::settings::SettingsCommand>,
}

fn open_app(cx: &mut gpui_kit::TestAppContext, runtime: &tokio::runtime::Runtime) -> TestApp {
    let bus = AppEventBus::default();
    let (show, show_task, peers, lockout) = crate::show::build_show_actor(bus.clone());
    let (settings, settings_rx) = mpsc::channel(8);
    let lifecycle = AppLifecycle::new(bus, show.clone(), peers, lockout, settings.clone());
    let (logs, _) = tokio::sync::broadcast::channel(8);
    let (updates, requests) = mpsc::channel(8);
    let commands = ApplicationCommandContext::new(lifecycle, show, settings, logs)
        .with_updates(updates, Default::default());
    let (events, receiver) = ui_event_channel();
    let dispatcher = CommandDispatcher::new(runtime.handle().clone(), commands, events.clone());
    cx.update(|cx| {
        gpui_kit::init(cx);
        menu::install(cx);
        cx.set_reduce_motion(true);
    });
    let mut cue_view = None;
    let handle = cx.open_window(size(px(1180.), px(900.)), |window, cx| {
        let initial = AppViewState::default();
        let go = Rc::new(RefCell::new(GoSubmissionGuard::default()));
        let scenes = cx.new(|cx| ScenesView::new(initial.clone(), dispatcher.clone(), window, cx));
        let cues = cx.new(|cx| {
            CueListsView::new(initial.clone(), dispatcher.clone(), go.clone(), window, cx)
        });
        cue_view = Some(cues.clone());
        let settings = cx.new(|cx| SettingsView::new(initial, dispatcher.clone(), window, cx));
        let app = cx.new(|cx| {
            AppRoot::new(
                dispatcher,
                projection_channel().1,
                receiver,
                scenes,
                cues,
                settings,
                go,
                window,
                cx,
            )
        });
        Root::new(app, window, cx)
    });
    // Headless windows start inactive. Settle OS activation before exercising controls.
    cx.update_window(handle.into(), |_, window, _| window.activate_window())
        .unwrap();
    cx.run_until_parked();
    TestApp {
        handle,
        events,
        requests,
        _show: show_task,
        cues: cue_view.unwrap(),
        _settings: settings_rx,
    }
}

#[gpui_kit::test]
fn window_activation_tracks_the_os_not_in_app_focus(cx: &mut gpui_kit::TestAppContext) {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let _entered = runtime.enter();
    let app = open_app(cx, &runtime);
    let TestApp { handle, events, .. } = app;
    let mut window_cx = gpui_kit::VisualTestContext::from_window(handle.into(), cx);
    let frame = |cx: &mut gpui_kit::TestAppContext, action: fn(&mut Window, &mut gpui_kit::App)| {
        cx.run_until_parked();
        cx.update_window(handle.into(), |_, window, cx| {
            window.render_frame(cx);
            action(window, cx);
        })
        .unwrap();
    };
    let activate = |w: &mut Window, _: &mut gpui_kit::App| w.activate_window();
    frame(cx, activate);
    frame(cx, |w, cx| {
        w.find("connection-focus-trap");
        assert!(w.try_find("window-not-focused").is_none());
        w.press("escape", cx);
    });
    frame(cx, |w, cx| {
        w.click("session-menu", cx);
        w.find("popup-menu");
        assert!(w.try_find("window-not-focused").is_none());
        w.press("escape", cx);
    });
    window_cx.deactivate_window();
    frame(cx, |w, cx| {
        let overlay = w.find("inactive-window-overlay").bounds();
        assert_eq!(overlay.origin, point(px(0.), px(0.)));
        assert_eq!(overlay.size, w.viewport_size());
        let notice = w.find("window-not-focused").bounds();
        assert!((notice.center().x - overlay.center().x).abs() <= px(0.5));
        assert!((notice.center().y - overlay.center().y).abs() <= px(0.5));
        // The first click must only activate the window.
        w.click("tab-Settings", cx);
    });
    frame(cx, |w, cx| {
        assert!(w.is_window_active());
        assert!(w.try_find("window-not-focused").is_none());
        assert!(w.try_find("dim-window-when-unfocused").is_none());
        // macOS can send the focusing press after activation and a redraw.
        let position = w.find("tab-Settings").bounds().center();
        w.dispatch_event(
            gpui_kit::MouseDownEvent {
                position,
                button: gpui_kit::MouseButton::Left,
                first_mouse: true,
                click_count: 1,
                modifiers: Default::default(),
            }
            .to_platform_input(),
            cx,
        );
        w.dispatch_event(
            gpui_kit::MouseUpEvent {
                position,
                button: gpui_kit::MouseButton::Left,
                click_count: 1,
                modifiers: Default::default(),
            }
            .to_platform_input(),
            cx,
        );
        w.render_frame(cx);
        assert!(w.try_find("dim-window-when-unfocused").is_none());
        w.click("tab-Settings", cx);
        w.render_frame(cx);
        w.find("dim-window-when-unfocused");
    });
    window_cx.deactivate_window();
    for (version, enabled) in [(1, false), (2, true)] {
        let mut snapshot = AppViewState {
            state_version: version,
            ..Default::default()
        };
        snapshot.settings.dim_window_when_unfocused = enabled;
        events.send(UiEvent::Snapshot(Box::new(snapshot))).unwrap();
        cx.run_until_parked();
        cx.update_window(handle.into(), |_, window, cx| {
            window.render_frame(cx);
            assert_eq!(window.try_find("window-not-focused").is_some(), enabled);
            if !enabled {
                window.click("tab-Scenes", cx);
                window.render_frame(cx);
                assert!(window.try_find("dim-window-when-unfocused").is_none());
            }
        })
        .unwrap();
    }
}

#[gpui_kit::test]
fn software_updates_from_session_settings_and_one_click_icon(cx: &mut gpui_kit::TestAppContext) {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let _entered = runtime.enter();
    let app = open_app(cx, &runtime);
    let TestApp {
        handle,
        events,
        mut requests,
        ..
    } = app;
    let mut version = 0;
    let mut project = |status, percent| {
        version += 1;
        let offered = matches!(
            status,
            UpdateStatus::Available | UpdateStatus::Downloading | UpdateStatus::Ready
        );
        let mut snapshot = AppViewState {
            state_version: version,
            connection: AppConnectionState::Connected,
            ..Default::default()
        };
        snapshot.updates = UpdateState {
            current_version: Some("13.9.46422".into()),
            available_version: offered.then(|| "13.15.2200".into()),
            available_release: offered.then(|| "v12".into()),
            error: (status == UpdateStatus::Error).then(|| "Offline".into()),
            download_percent: percent,
            status,
        };
        events.send(UiEvent::Snapshot(Box::new(snapshot))).unwrap();
    };
    let frame = |cx: &mut gpui_kit::TestAppContext, action: fn(&mut Window, &mut gpui_kit::App)| {
        runtime.block_on(tokio::task::yield_now());
        cx.run_until_parked();
        cx.update_window(handle.into(), |_, window, cx| {
            window.render_frame(cx);
            action(window, cx);
        })
        .unwrap();
    };

    let check_from_menu = |w: &mut Window, cx: &mut gpui_kit::App| {
        w.click("session-menu", cx);
        w.within("popup-menu").click(7usize, cx);
    };

    project(UpdateStatus::Idle, None);
    frame(cx, check_from_menu);
    frame(cx, |w, _| {
        w.find("update-progress");
    });
    let UpdatesCommand::Check { reply } = requests.try_recv().unwrap() else {
        panic!("expected check")
    };
    reply.send(Err("Offline".into())).unwrap();
    project(UpdateStatus::Error, None);
    frame(cx, |w, cx| {
        assert!(w.notifications(cx).is_empty());
        w.click("retry-update", cx);
    });
    frame(cx, |w, _| {
        w.find("update-progress");
    });
    let UpdatesCommand::Check { reply } = requests.try_recv().unwrap() else {
        panic!("expected retry")
    };
    reply.send(Ok(())).unwrap();
    project(UpdateStatus::UpToDate, None);
    frame(cx, |w, cx| {
        w.find("check-updates");
        w.click("dismiss-update", cx);
    });

    // A manual check after a previous result or a dismissed error starts a fresh request.
    for result in [Err("Offline".to_string()), Ok(())] {
        frame(cx, check_from_menu);
        frame(cx, |w, _| {
            w.find("update-progress");
        });
        let UpdatesCommand::Check { reply } = requests.try_recv().unwrap() else {
            panic!("expected a fresh check")
        };
        let status = if result.is_err() {
            UpdateStatus::Error
        } else {
            UpdateStatus::UpToDate
        };
        reply.send(result).unwrap();
        project(status, None);
        frame(cx, |w, cx| w.click("dismiss-update", cx));
    }

    let scenes_bounds = |cx: &mut gpui_kit::TestAppContext| {
        cx.update_window(handle.into(), |_, w, cx| {
            w.render_frame(cx);
            w.find("tab-Scenes").bounds()
        })
        .unwrap()
    };
    let initial_tab = scenes_bounds(cx);
    project(UpdateStatus::Available, None);
    frame(cx, |w, cx| {
        assert!(!w.has_active_dialog(cx));
        assert!(w.notifications(cx).is_empty());
        let icon = w.find("update-icon");
        assert_eq!(
            icon.label(),
            Some("Update available. Open Software Updates")
        );
        let menu = w.find("session-menu").bounds();
        let hit = icon.bounds();
        let dot = w.find("update-dot").bounds();
        assert_eq!(dot.size, size(px(6.), px(6.)));
        assert!(hit.size.width >= px(24.) && hit.size.height >= px(24.));
        assert!(hit.left() > menu.center().x && hit.right() <= menu.right());
        assert!(hit.top() >= menu.top() && hit.bottom() <= menu.center().y);
        assert!(dot.center().x > menu.center().x && dot.center().x <= menu.center().x + px(10.));
        assert!(dot.center().y < menu.center().y && dot.center().y >= menu.center().y - px(10.));
        assert_eq!(menu.right(), w.find("tab-Scenes").bounds().left());
        w.click("session-menu", cx);
        w.find("popup-menu");
        assert!(!w.has_active_dialog(cx));
        w.press("escape", cx);
    });
    frame(cx, |w, cx| {
        assert!(w.try_find("popup-menu").is_none());
        w.click("update-dot", cx);
    });
    assert_eq!(scenes_bounds(cx), initial_tab);
    frame(cx, |w, cx| {
        assert!(w.try_find("popup-menu").is_none());
        w.click("release-notes", cx);
        w.click("download-update", cx);
    });
    assert_eq!(
        cx.opened_url().as_deref(),
        Some("https://github.com/mixxorz/advanced-show-control/releases/tag/v12")
    );
    project(UpdateStatus::Downloading, Some(42));
    frame(cx, |w, _| {
        assert!(w.try_find("update-icon").is_none());
        w.find("update-progress");
    });
    assert_eq!(scenes_bounds(cx), initial_tab);
    frame(cx, |w, cx| w.click("dismiss-update", cx));
    frame(cx, check_from_menu);
    frame(cx, |w, _| {
        w.find("update-progress");
    });
    let UpdatesCommand::Download { reply } = requests.try_recv().unwrap() else {
        panic!("expected download")
    };
    reply.send(Ok(())).unwrap();
    project(UpdateStatus::Ready, None);
    frame(cx, |w, cx| {
        w.find("install-update");
        w.click("dismiss-update", cx);
    });
    assert_eq!(scenes_bounds(cx), initial_tab);
    frame(cx, |w, cx| {
        assert_eq!(
            w.find("update-icon").label(),
            Some("Ready to install. Open Software Updates")
        );
        assert_eq!(w.find("update-dot").bounds().size, size(px(6.), px(6.)));
        // The badge accepts a click outside the visible dot.
        w.click_at("update-icon", point(px(12.), px(12.)), cx);
    });
    frame(cx, |w, cx| {
        assert!(!w.has_active_prompt());
        w.click("install-update", cx);
    });
    cx.run_until_parked();
    assert_eq!(cx.pending_prompt().unwrap().0, "Update and restart?");
    cx.simulate_prompt_answer("Cancel");
    frame(cx, |w, cx| {
        w.click("dismiss-update", cx);
        w.click("tab-Settings", cx);
    });
    frame(cx, |w, cx| {
        w.scroll(
            "settings-view",
            ScrollDelta::Pixels(point(px(0.), px(-600.))),
            cx,
        );
        w.click("settings-updates", cx);
    });
    frame(cx, |w, _| {
        w.find("install-update");
    });
    assert!(requests.try_recv().is_err());
    project(UpdateStatus::Idle, None);
    frame(cx, |w, _| {
        assert!(w.try_find("install-update").is_none());
        assert!(w.try_find("update-icon").is_none());
        w.find("check-updates");
    });
    frame(cx, |w, cx| w.click("dismiss-update", cx));
    for status in [UpdateStatus::Available, UpdateStatus::Ready] {
        project(status, None);
        frame(cx, check_from_menu);
        frame(cx, |w, cx| {
            w.find("release-notes");
            w.click("dismiss-update", cx);
        });
    }
    assert!(requests.try_recv().is_err());
}

#[gpui_kit::test]
fn narrow_window_keeps_show_controls_in_reach(cx: &mut gpui_kit::TestAppContext) {
    use crate::connection_state::Lv1SystemIdentity;
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let _entered = runtime.enter();
    let app = open_app(cx, &runtime);
    let handle = app.handle;
    cx.update(|cx| crate::native_ui::theme::install(cx).unwrap());
    app.events
        .send(UiEvent::Snapshot(Box::new(AppViewState {
            state_version: 1,
            connection: AppConnectionState::Connected,
            connected_lv1_identity: Some(Lv1SystemIdentity {
                uuid: None,
                host: Some("Front of House Console with a long name".into()),
                address: "192.0.2.1".into(),
                port: 1234,
            }),
            ..Default::default()
        })))
        .unwrap();
    for (width, height) in [(740., 640.), (768., 800.), (960., 640.), (1280., 800.)] {
        cx.simulate_window_resize(handle.into(), size(px(width), px(height)));
        cx.run_until_parked();
        cx.update_window(handle.into(), |_, w, cx| {
            w.render_frame(cx);
            let bar = w.find("top-bar").bounds();
            let mut left = bar.left();
            for id in [
                "session-menu",
                "tab-Scenes",
                "tab-Cue Lists",
                "tab-Vocals",
                "tab-Logs",
                "tab-Settings",
                "connection-status-label",
                "open-connection",
                "toggle-lockout",
            ] {
                let control = w.find(id).bounds();
                assert!(
                    control.left() >= left
                        && control.right() <= bar.right()
                        && control.size.width > px(0.),
                    "{id} at {control:?} outside {bar:?} or overlapping another control"
                );
                left = control.right();
            }
            assert!(
                w.find("status-time").bounds().right() <= w.find("bottom-status").bounds().right()
            );
        })
        .unwrap();
    }
}

#[gpui_kit::test]
fn insertion_at_bottom_reveals_the_focused_editor_once(cx: &mut gpui_kit::TestAppContext) {
    use crate::cue_lists::{CueEntry, CueList};
    use uuid::Uuid;
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let _entered = runtime.enter();
    let app = open_app(cx, &runtime);
    let list = CueList {
        id: Uuid::new_v4(),
        name: "Long list".into(),
        entries: (0..40)
            .map(|_| CueEntry {
                id: Uuid::new_v4(),
                scene_internal_id: Uuid::new_v4(),
            })
            .collect(),
    };
    let mut snapshot = AppViewState {
        state_version: 1,
        active_cue_list_id: Some(list.id),
        cue_lists: vec![list],
        ..Default::default()
    };
    app.events
        .send(UiEvent::Snapshot(Box::new(snapshot.clone())))
        .unwrap();
    cx.run_until_parked();
    let handle = app.handle;
    cx.simulate_window_resize(handle.into(), size(px(740.), px(640.)));
    cx.run_until_parked();
    cx.update_window(handle.into(), |_, w, cx| {
        w.render_frame(cx);
        w.press("escape", cx);
        w.click("tab-Cue Lists", cx);
        w.render_frame(cx);
        w.scroll(
            "active-cue-entries",
            ScrollDelta::Pixels(point(px(0.), px(-20000.))),
            cx,
        );
        w.render_frame(cx);
        let viewport = w.find("active-cue-entries").bounds();
        let position = point(viewport.center().x, viewport.bottom() - px(2.));
        w.dispatch_event(
            gpui_kit::MouseMoveEvent {
                position,
                ..Default::default()
            }
            .to_platform_input(),
            cx,
        );
        w.render_frame(cx);
        let insert = w.find("insert-cue-40").bounds();
        w.click_at("insert-cue-40", position - insert.origin, cx);
        w.render_frame(cx);
        let input = w.find("cue-inline-search").bounds();
        assert!(
            input.top() >= viewport.top() && input.bottom() <= viewport.bottom(),
            "{input:?} outside {viewport:?}"
        );
        assert!(app.cues.read(cx).editor_focused(w, cx));
        w.scroll(
            "active-cue-entries",
            ScrollDelta::Pixels(point(px(0.), px(300.))),
            cx,
        );
        w.render_frame(cx);
    })
    .unwrap();
    snapshot.state_version += 1;
    snapshot.current_cue_entry_id = Some(snapshot.cue_lists[0].entries[1].id);
    app.events
        .send(UiEvent::Snapshot(Box::new(snapshot)))
        .unwrap();
    cx.run_until_parked();
    cx.update_window(handle.into(), |_, w, cx| {
        w.render_frame(cx);
        let viewport = w.find("active-cue-entries").bounds();
        assert!(w.find("cue-inline-search").bounds().top() > viewport.bottom());
        assert!(app.cues.read(cx).editor_focused(w, cx));
    })
    .unwrap();
}
