use crate::cue_lists::*;
use crate::runtime::events::{AppEvent, AppEventBus};
use crate::scenes::{SceneConfig, SceneDocument, SceneScopeToggles, ScenesCommand};

pub(crate) async fn replace_scenes(
    handle: &crate::scenes::ScenesHandle,
    scenes: SceneDocument,
    expected_generation: u64,
) {
    let (reply, response) = oneshot::channel();
    handle
        .send(ScenesCommand::GetSessionDocument { reply })
        .await
        .unwrap();
    let mut document = response.await.unwrap();
    document.scenes = scenes;
    let (reply, response) = oneshot::channel();
    handle
        .send(ScenesCommand::ReplaceSessionDocument {
            replacement: crate::session::SessionReplacement::new(document),
            expected_generation,
            reply,
        })
        .await
        .unwrap();
    response.await.unwrap().unwrap();
}
use tokio::sync::oneshot;
use uuid::Uuid;

fn scene(id: Uuid) -> SceneConfig {
    SceneConfig {
        internal_scene_id: id,
        scene_index: None,
        scene_name: "Intro".into(),
        duration_ms: 1_000,
        channel_configs: vec![],
        scoped_channels: vec![],
        scope_toggles: SceneScopeToggles::default(),
    }
}

struct Session {
    cues: CueListsHandle,
    scenes: crate::scenes::ScenesHandle,
    events: AppEventBus,
    lv1_snapshot: tokio::sync::watch::Sender<crate::lv1::Lv1StateSnapshot>,
    recalls: tokio::sync::mpsc::Receiver<crate::lv1::Lv1Command>,
    fade_commands: tokio::sync::mpsc::Receiver<crate::fade::FadeCommand>,
    _show: crate::show::ShowStateHandle,
    generation: crate::runtime::generation::RuntimeGeneration,
}

impl Session {
    async fn new() -> Self {
        Self::with_scenes(vec![]).await
    }

    async fn with_scenes(configs: Vec<SceneConfig>) -> Self {
        let events = AppEventBus::default();
        let (_show, task, show_peers, lockout) = crate::show::build_show_actor(events.clone());
        task.spawn();
        let snapshot = crate::lv1::Lv1StateSnapshot {
            connection: crate::lv1::ConnectionStatus::Connected,
            scene: None,
            scene_list: configs
                .iter()
                .filter_map(|scene| {
                    scene.scene_index.map(|index| crate::lv1::SceneListEntry {
                        index,
                        name: scene.scene_name.clone(),
                    })
                })
                .collect::<Vec<_>>()
                .into(),
            channels: vec![],
            ping_sequence: 0,
        };
        let initial_scene_list = snapshot.scene_list.clone();
        let (lv1_snapshot, snapshot_rx) = tokio::sync::watch::channel(snapshot);
        let (lv1_tx, mut lv1_rx) = tokio::sync::mpsc::channel(8);
        let (recall_tx, recalls) = tokio::sync::mpsc::channel(8);
        tokio::spawn(async move {
            while let Some(command) = lv1_rx.recv().await {
                match command {
                    crate::lv1::Lv1Command::GetState { reply } => {
                        let _ = reply.send(snapshot_rx.borrow().clone());
                    }
                    command => {
                        let _ = recall_tx.send(command).await;
                    }
                }
            }
        });
        let generation = crate::runtime::generation::RuntimeGeneration::default();
        let (scenes, task, peers) = crate::scenes::build_scenes_actor(
            0,
            generation.clone(),
            events.clone(),
            events.subscribe(),
            lockout,
        );
        let cues = task.cue_lists_handle();
        let (fade, fade_commands) = tokio::sync::mpsc::channel(8);
        let lv1 = crate::lv1::test_actor_handle(lv1_tx);
        peers.set_peers_for_generation(0, lv1.clone(), fade);
        show_peers.set_lv1(0, lv1);
        show_peers.set_scenes(scenes.clone());
        task.spawn();
        let session = Self {
            cues,
            scenes,
            events,
            lv1_snapshot,
            recalls,
            fade_commands,
            _show,
            generation,
        };
        session.install(configs).await;
        let (reply, response) = oneshot::channel();
        session
            .scenes
            .send(ScenesCommand::RuntimePeersReady {
                generation: 0,
                initial_scene_list,
                reply,
            })
            .await
            .unwrap();
        response.await.unwrap().unwrap();
        session
    }

    async fn install(&self, configs: Vec<SceneConfig>) {
        replace_scenes(
            &self.scenes,
            SceneDocument {
                vocals: Default::default(),
                scene_configs: configs,
                selected_scene_internal_id: None,
            },
            0,
        )
        .await;
    }

    async fn cue(&self, scene_internal_id: Uuid) -> CueEntry {
        let (reply, response) = oneshot::channel();
        self.cues
            .send(CueListsCommand::CreateCueList {
                name: "Main".into(),
                reply: Some(reply),
            })
            .await
            .unwrap();
        response.await.unwrap().unwrap();
        let (reply, response) = oneshot::channel();
        self.cues
            .send(CueListsCommand::AddSceneToActiveCueList {
                scene_internal_id,
                insert_index: 0,
                reply: Some(reply),
            })
            .await
            .unwrap();
        let entry = response.await.unwrap().unwrap().entry.unwrap();
        let (reply, response) = oneshot::channel();
        self.cues
            .send(CueListsCommand::CueEntry {
                cue_entry_id: Some(entry.id),
                reply: Some(reply),
            })
            .await
            .unwrap();
        response.await.unwrap().unwrap();
        entry
    }

    async fn snapshot(&self) -> crate::session::SessionDocument {
        let (reply, response) = oneshot::channel();
        self.scenes
            .send(ScenesCommand::GetSessionDocument { reply })
            .await
            .unwrap();
        response.await.unwrap()
    }

    async fn replace(
        &self,
        document: crate::session::SessionDocument,
        expected_generation: u64,
    ) -> (
        crate::session::SessionReplacement,
        oneshot::Receiver<Result<crate::session::SessionDocument, String>>,
    ) {
        let replacement = crate::session::SessionReplacement::new(document);
        let (reply, response) = oneshot::channel();
        self.scenes
            .send(ScenesCommand::ReplaceSessionDocument {
                replacement: replacement.clone(),
                expected_generation,
                reply,
            })
            .await
            .unwrap();
        (replacement, response)
    }

    async fn finish_recall_readiness(&mut self, sequence: u64, scene: crate::lv1::SceneState) {
        let mut snapshot = self.lv1_snapshot.borrow().clone();
        snapshot.scene = Some(scene.clone());
        snapshot.ping_sequence = sequence;
        self.lv1_snapshot.send_replace(snapshot);
        self.events.publish_lv1(
            0,
            crate::lv1::Lv1Event::SceneChanged(crate::lv1::SceneObservation { sequence, scene }),
        );
        let crate::fade::FadeCommand::WaitForRecallReadiness {
            mut readiness,
            reply: Some(reply),
            ..
        } = self.fade_commands.recv().await.unwrap()
        else {
            panic!("expected Fade readiness wait");
        };
        reply.send(Ok(())).unwrap();
        readiness.completion.take().unwrap().send(Ok(())).unwrap();
    }

    async fn document(&self) -> CueListDocument {
        let (reply, response) = oneshot::channel();
        self.cues
            .send(CueListsCommand::InitialProjectionState { reply })
            .await
            .unwrap();
        response.await.unwrap().document
    }
}

#[tokio::test]
async fn inline_cue_mutations_publish_only_real_edits_and_preserve_cued_identity() {
    let original = Uuid::from_u128(101);
    let replacement = Uuid::from_u128(102);
    let inserted_scene = Uuid::from_u128(103);
    let session = Session::with_scenes(vec![
        scene(original),
        scene(replacement),
        scene(inserted_scene),
    ])
    .await;
    let entry = session.cue(original).await;
    let before = session.document().await;
    let list = before.active_cue_list_id.unwrap();
    let mut events = session.events.subscribe();

    let (reply, response) = oneshot::channel();
    session
        .cues
        .send(CueListsCommand::EditCueEntry {
            cue_list_id: list,
            cue_entry_id: entry.id,
            scene_internal_id: original,
            reply: Some(reply),
        })
        .await
        .unwrap();
    assert!(!response.await.unwrap().unwrap().changed);
    assert!(
        !std::iter::from_fn(|| events.try_recv().ok())
            .any(|event| matches!(event, AppEvent::CueLists(_)))
    );
    assert_eq!(session.document().await, before);

    for (cue_list_id, cue_entry_id, scene_internal_id) in [
        (Uuid::from_u128(999), entry.id, replacement),
        (list, Uuid::from_u128(998), replacement),
        (list, entry.id, Uuid::from_u128(997)),
    ] {
        let (reply, response) = oneshot::channel();
        session
            .cues
            .send(CueListsCommand::EditCueEntry {
                cue_list_id,
                cue_entry_id,
                scene_internal_id,
                reply: Some(reply),
            })
            .await
            .unwrap();
        assert!(response.await.unwrap().is_err());
        assert!(
            !std::iter::from_fn(|| events.try_recv().ok())
                .any(|event| matches!(event, AppEvent::CueLists(_)))
        );
    }
    assert_eq!(session.document().await, before);

    let (reply, response) = oneshot::channel();
    session
        .cues
        .send(CueListsCommand::EditCueEntry {
            cue_list_id: list,
            cue_entry_id: entry.id,
            scene_internal_id: replacement,
            reply: Some(reply),
        })
        .await
        .unwrap();
    assert!(response.await.unwrap().unwrap().changed);
    let projection = std::iter::from_fn(|| events.try_recv().ok())
        .find_map(|event| match event {
            AppEvent::CueLists(state) => Some(state),
            _ => None,
        })
        .expect("expected persisted cue edit");
    assert_eq!(projection.document.cued_cue_entry_id, Some(entry.id));
    assert_eq!(projection.current_cue_entry_id, None);
    assert_eq!(
        projection.document.cue_lists[0].entries,
        vec![CueEntry {
            id: entry.id,
            scene_internal_id: replacement
        }]
    );

    for (cue_list_id, scene_internal_id, insert_index, expected_entry_ids) in [
        (Uuid::from_u128(999), inserted_scene, 0, vec![entry.id]),
        (list, Uuid::from_u128(997), 0, vec![entry.id]),
        (list, inserted_scene, 2, vec![entry.id]),
        (list, inserted_scene, 0, vec![]),
    ] {
        let (reply, response) = oneshot::channel();
        session
            .cues
            .send(CueListsCommand::InsertCueEntry {
                cue_list_id,
                scene_internal_id,
                insert_index,
                expected_entry_ids,
                reply: Some(reply),
            })
            .await
            .unwrap();
        assert!(response.await.unwrap().is_err());
        assert!(
            !std::iter::from_fn(|| events.try_recv().ok())
                .any(|event| matches!(event, AppEvent::CueLists(_)))
        );
    }
    let (reply, response) = oneshot::channel();
    session
        .cues
        .send(CueListsCommand::InsertCueEntry {
            cue_list_id: list,
            scene_internal_id: inserted_scene,
            insert_index: 0,
            expected_entry_ids: vec![entry.id],
            reply: Some(reply),
        })
        .await
        .unwrap();
    let inserted = response.await.unwrap().unwrap().entry.unwrap();
    let projection = std::iter::from_fn(|| events.try_recv().ok())
        .find_map(|event| match event {
            AppEvent::CueLists(state) => Some(state),
            _ => None,
        })
        .expect("expected persisted insertion");
    assert_eq!(projection.document.cued_cue_entry_id, Some(entry.id));
    assert_eq!(projection.current_cue_entry_id, None);
    assert_eq!(
        projection.document.cue_lists[0].entries,
        vec![
            inserted.clone(),
            CueEntry {
                id: entry.id,
                scene_internal_id: replacement
            }
        ]
    );
    assert_eq!(inserted.scene_internal_id, inserted_scene);
    assert!(session.recalls.is_empty());
    assert!(session.fade_commands.is_empty());
}

#[tokio::test]
async fn only_an_authoritative_list_prunes_unused_scenes_and_repeated_lists_are_clean() {
    use crate::lv1::{Lv1Event, SceneListEntry};
    use crate::scenes::{ScenesEvent, align_scene_configs};

    let session = Session::new().await;
    let entries: Vec<_> = ["Empty", "Cued", "Lead", "Other list", "Old empty"]
        .into_iter()
        .enumerate()
        .map(|(index, name)| SceneListEntry {
            index: index as i32,
            name: name.into(),
        })
        .collect();
    let mut document = session.snapshot().await;
    document.scenes.scene_configs = align_scene_configs(vec![], &entries);
    let configs = &mut document.scenes.scene_configs;
    configs[4].scene_index = None;
    let active = configs[1].internal_scene_id;
    let inactive = configs[3].internal_scene_id;
    document.scenes.selected_scene_internal_id = Some(configs[0].internal_scene_id);
    document.scenes.vocals.singers.insert(0, "Singer".into());
    document
        .scenes
        .vocals
        .leads
        .insert(configs[2].internal_scene_id, 0);
    let (_, response) = session.replace(document, 0).await;
    response.await.unwrap().unwrap();
    session.cue(inactive).await;
    session.cue(active).await;
    let original = session.snapshot().await;

    let notify = |event| async {
        let mut events = session.events.subscribe();
        session.events.publish_lv1(0, event);
        loop {
            if let AppEvent::Scenes {
                event:
                    ScenesEvent::StateChanged {
                        persisted_scene_edit,
                        ..
                    },
                ..
            } = events.recv().await.unwrap()
            {
                return persisted_scene_edit;
            }
        }
    };
    assert!(
        !notify(Lv1Event::Disconnected {
            reason: "test".into()
        })
        .await
    );
    assert_eq!(session.snapshot().await, original);
    let (reply, response) = oneshot::channel();
    session
        .scenes
        .send(ScenesCommand::RuntimePeersReady {
            generation: 0,
            initial_scene_list: None,
            reply,
        })
        .await
        .unwrap();
    response.await.unwrap().unwrap();
    assert_eq!(session.snapshot().await, original);

    assert!(notify(Lv1Event::SceneListChanged(vec![])).await);
    let mut expected = original;
    expected.scenes.selected_scene_internal_id = None;
    expected.scenes.scene_configs = expected.scenes.scene_configs[1..4].to_vec();
    for scene in &mut expected.scenes.scene_configs {
        scene.scene_index = None;
    }
    assert_eq!(session.snapshot().await, expected);
    assert!(!notify(Lv1Event::SceneListChanged(vec![])).await);
    assert_eq!(session.snapshot().await, expected);
    assert!(session.recalls.is_empty());
    assert!(session.fade_commands.is_empty());
}

#[tokio::test]
async fn deleting_a_scene_reconciles_its_cue_before_the_next_document_read() {
    let capture = crate::test_support::TracingCapture::new();
    let _guard = capture.install();
    let session = Session::new().await;
    let id = Uuid::new_v4();
    session.install(vec![scene(id)]).await;
    let entry = session.cue(id).await;
    let mut events = session.events.subscribe();
    let (reply, response) = oneshot::channel();
    session
        .scenes
        .send(ScenesCommand::DeleteSceneConfig {
            internal_scene_id: id,
            reply: Some(reply),
        })
        .await
        .unwrap();
    response.await.unwrap().unwrap();
    let (cue_projection, show_projection) =
        tokio::time::timeout(std::time::Duration::from_secs(1), async {
            let mut cue_projection = None;
            let mut show_projection = None;
            while cue_projection.is_none() || show_projection.is_none() {
                match events.recv().await.unwrap() {
                    AppEvent::CueLists(state) if state.document.cued_cue_entry_id.is_none() => {
                        cue_projection = Some(state);
                    }
                    AppEvent::Show(state) if state.show_file_dirty => {
                        show_projection = Some(state);
                    }
                    _ => {}
                }
            }
            (cue_projection.unwrap(), show_projection.unwrap())
        })
        .await
        .unwrap();
    assert_eq!(cue_projection.document.cued_cue_entry_id, None);
    assert!(show_projection.show_file_dirty);
    let document = session.document().await;
    assert_eq!(document.cued_cue_entry_id, None);
    assert_eq!(document.cue_lists[0].entries, vec![entry.clone()]);
    let logs = capture.matching("cue_cleared_missing_scene", tracing::Level::WARN);
    assert_eq!(logs.len(), 1);
    assert_eq!(
        logs[0].message.as_deref(),
        Some("Cued entry cleared because its scene is unavailable.")
    );
    assert_eq!(
        logs[0].fields.get("scene_internal_id"),
        Some(&id.to_string())
    );
    assert_eq!(
        logs[0].fields.get("cue_entry_id"),
        Some(&entry.id.to_string())
    );
    assert_eq!(
        logs[0].fields.get("cue_list_id"),
        Some(&document.cue_lists[0].id.to_string())
    );
}

#[tokio::test]
async fn projected_facts_and_generation_changes_cannot_mutate_the_owned_cue_document() {
    let session = Session::new().await;
    let id = Uuid::new_v4();
    session.install(vec![scene(id)]).await;
    let entry = session.cue(id).await;
    let mut events = session.events.subscribe();
    session.events.publish(AppEvent::Scenes {
        generation: 0,
        event: crate::scenes::ScenesEvent::StateChanged {
            state: crate::scenes::ScenesProjectionState {
                vocals: Default::default(),
                scene_configs: vec![],
                selected_scene_internal_id: None,
                scene_settings_clipboard_available: false,
                ready_generation: Some(0),
            },
            persisted_scene_edit: true,
        },
    });
    session.events.publish_runtime_generation_changed(8);
    tokio::time::timeout(std::time::Duration::from_secs(1), async {
        loop {
            let event = events.recv().await.unwrap();
            assert!(!matches!(event, AppEvent::CueLists(_)));
            if matches!(event, AppEvent::Scenes { generation: 8, .. }) {
                break;
            }
        }
    })
    .await
    .unwrap();
    assert_eq!(session.document().await.cued_cue_entry_id, Some(entry.id));
}

#[tokio::test]
async fn command_mutation_publishes_persisted_cue_list_edit() {
    let session = Session::new().await;
    let event_bus = session.events.clone();
    let mut events = event_bus.subscribe();
    let handle = session.cues;

    let (reply, rx) = oneshot::channel();
    handle
        .send(CueListsCommand::CreateCueList {
            name: "Main".to_string(),
            reply: Some(reply),
        })
        .await
        .unwrap();
    let result = rx.await.unwrap().unwrap();
    assert!(result.changed);

    loop {
        if let AppEvent::CueLists(state) = events.recv().await.unwrap() {
            assert_eq!(state.document.cue_lists[0].name, "Main");
            break;
        }
    }

    handle.send(CueListsCommand::Shutdown).await.unwrap();
}

#[tokio::test]
async fn set_active_cue_list_publishes_persisted_cue_list_edit() {
    let session = Session::new().await;
    let event_bus = session.events.clone();
    let mut events = event_bus.subscribe();
    let handle = session.cues;

    let (reply, rx) = oneshot::channel();
    handle
        .send(CueListsCommand::CreateCueList {
            name: "Main".to_string(),
            reply: Some(reply),
        })
        .await
        .unwrap();
    rx.await.unwrap().unwrap();
    while events.try_recv().is_ok() {}

    let (reply, rx) = oneshot::channel();
    handle
        .send(CueListsCommand::SetActiveCueList {
            cue_list_id: None,
            reply: Some(reply),
        })
        .await
        .unwrap();
    assert!(rx.await.unwrap().unwrap().changed);

    tokio::time::timeout(std::time::Duration::from_secs(1), async {
        loop {
            if let AppEvent::CueLists(state) = events.recv().await.unwrap() {
                assert!(state.document.active_cue_list_id.is_none());
                break;
            }
        }
    })
    .await
    .unwrap();

    handle.send(CueListsCommand::Shutdown).await.unwrap();
}

#[tokio::test]
async fn session_replacement_preserves_valid_cue_references() {
    let session = Session::new().await;
    let id = Uuid::new_v4();
    session.install(vec![scene(id)]).await;
    let entry = session.cue(id).await;
    let mut document = session.snapshot().await;
    document.cue_lists.cue_lists[0].name = "Updated".into();
    let (_, response) = session.replace(document.clone(), 0).await;
    assert_eq!(response.await.unwrap().unwrap(), document);
    assert_eq!(session.document().await.cued_cue_entry_id, Some(entry.id));
}

#[tokio::test]
async fn session_replacement_clears_invalid_active_list() {
    let session = Session::new().await;
    let id = Uuid::new_v4();
    session.install(vec![scene(id)]).await;
    session.cue(id).await;
    let mut document = session.snapshot().await;
    document.cue_lists.active_cue_list_id = Some(Uuid::new_v4());
    let (_, response) = session.replace(document, 0).await;
    let document = response.await.unwrap().unwrap();
    assert_eq!(document.cue_lists.active_cue_list_id, None);
    assert_eq!(document.cue_lists.cued_cue_entry_id, None);
    assert_eq!(document.cue_lists.cue_lists.len(), 1);
    assert_eq!(session.snapshot().await, document);
}

#[tokio::test]
async fn cue_advances_only_after_successful_lv1_dispatch() {
    for succeeds in [true, false] {
        let id = Uuid::new_v4();
        let mut config = scene(id);
        config.scene_index = Some(1);
        let replacement_id = Uuid::new_v4();
        let mut session = Session::with_scenes(vec![config, scene(replacement_id)]).await;
        let entry = session.cue(id).await;
        let (reply, response) = oneshot::channel();
        session
            .cues
            .send(CueListsCommand::AddSceneToActiveCueList {
                scene_internal_id: id,
                insert_index: 1,
                reply: Some(reply),
            })
            .await
            .unwrap();
        let next = response.await.unwrap().unwrap().entry.unwrap();
        let (reply, mut response) = oneshot::channel();
        session
            .cues
            .send(CueListsCommand::RecallCuedCue { reply })
            .await
            .unwrap();
        let crate::lv1::Lv1Command::RecallScene {
            scene_index,
            reply: Some(reply),
        } = session.recalls.recv().await.unwrap()
        else {
            panic!("expected LV1 recall");
        };
        assert_eq!(scene_index, 1);
        assert_eq!(
            response.try_recv(),
            Err(oneshot::error::TryRecvError::Empty)
        );
        reply
            .send(if succeeds {
                Ok(crate::lv1::RecallSceneDispatch {
                    scene_observation_sequence: 0,
                })
            } else {
                Err(crate::lv1::Lv1ActorError::NotConnected)
            })
            .unwrap();
        let result = response.await.unwrap();
        if succeeds {
            assert_eq!(
                result.unwrap(),
                CueRecallResult {
                    recalled_entry_id: entry.id,
                    next_cued_entry_id: Some(next.id)
                }
            );
        } else {
            assert!(result.is_err());
        }
        assert_eq!(
            session.document().await.cued_cue_entry_id,
            Some(if succeeds { next.id } else { entry.id })
        );
        if succeeds {
            let (reply, projection) = oneshot::channel();
            session
                .cues
                .send(CueListsCommand::InitialProjectionState { reply })
                .await
                .unwrap();
            let projection = projection.await.unwrap();
            assert_eq!(projection.current_cue_entry_id, Some(entry.id));
            let list_id = projection.document.active_cue_list_id.unwrap();

            let (reply, response) = oneshot::channel();
            session
                .cues
                .send(CueListsCommand::EditCueEntry {
                    cue_list_id: list_id,
                    cue_entry_id: entry.id,
                    scene_internal_id: id,
                    reply: Some(reply),
                })
                .await
                .unwrap();
            assert!(!response.await.unwrap().unwrap().changed);

            let (reply, response) = oneshot::channel();
            session
                .cues
                .send(CueListsCommand::EditCueEntry {
                    cue_list_id: list_id,
                    cue_entry_id: entry.id,
                    scene_internal_id: replacement_id,
                    reply: Some(reply),
                })
                .await
                .unwrap();
            assert!(response.await.unwrap().unwrap().changed);

            let (reply, response) = oneshot::channel();
            session
                .cues
                .send(CueListsCommand::InsertCueEntry {
                    cue_list_id: list_id,
                    scene_internal_id: id,
                    insert_index: 2,
                    expected_entry_ids: vec![entry.id, next.id],
                    reply: Some(reply),
                })
                .await
                .unwrap();
            let inserted = response.await.unwrap().unwrap().entry.unwrap();
            let (reply, projection) = oneshot::channel();
            session
                .cues
                .send(CueListsCommand::InitialProjectionState { reply })
                .await
                .unwrap();
            let projection = projection.await.unwrap();
            assert_eq!(projection.current_cue_entry_id, Some(entry.id));
            assert_eq!(projection.document.cued_cue_entry_id, Some(next.id));
            assert_eq!(
                projection.document.cue_lists[0]
                    .entries
                    .iter()
                    .map(|entry| entry.id)
                    .collect::<Vec<_>>(),
                vec![entry.id, next.id, inserted.id]
            );
        }
    }
}

#[tokio::test]
async fn multiple_go_requests_queue_while_the_first_recall_is_unsettled() {
    let scene_ids = [Uuid::new_v4(), Uuid::new_v4(), Uuid::new_v4()];
    let configs = scene_ids
        .iter()
        .enumerate()
        .map(|(offset, id)| {
            let mut config = scene(*id);
            config.scene_index = Some(offset as i32 + 1);
            config.scene_name = format!("Scene {}", offset + 1);
            config
        })
        .collect();
    let mut session = Session::with_scenes(configs).await;
    let first = session.cue(scene_ids[0]).await;
    let mut entries = Vec::new();
    for (insert_index, scene_internal_id) in scene_ids.iter().copied().enumerate().skip(1) {
        let (reply, response) = oneshot::channel();
        session
            .cues
            .send(CueListsCommand::AddSceneToActiveCueList {
                scene_internal_id,
                insert_index,
                reply: Some(reply),
            })
            .await
            .unwrap();
        entries.push(response.await.unwrap().unwrap().entry.unwrap());
    }

    let mut events = session.events.subscribe();
    let mut responses = Vec::new();
    for _ in 0..3 {
        let (reply, response) = oneshot::channel();
        session
            .cues
            .send(CueListsCommand::RecallCuedCue { reply })
            .await
            .unwrap();
        responses.push(response);
    }

    for response in &mut responses {
        assert_eq!(
            response.try_recv(),
            Err(oneshot::error::TryRecvError::Empty)
        );
    }
    let expected_entries = [first.id, entries[0].id, entries[1].id];
    let expected_next_entries = [Some(entries[0].id), Some(entries[1].id), None];
    for offset in 0..3 {
        let crate::lv1::Lv1Command::RecallScene {
            scene_index,
            reply: Some(reply),
        } = session.recalls.recv().await.unwrap()
        else {
            panic!("expected LV1 recall");
        };
        assert_eq!(scene_index, offset as i32 + 1);
        assert!(session.recalls.try_recv().is_err());
        reply
            .send(Ok(crate::lv1::RecallSceneDispatch {
                scene_observation_sequence: offset as u64,
            }))
            .unwrap();
        assert_eq!(
            responses.remove(0).await.unwrap().unwrap(),
            CueRecallResult {
                recalled_entry_id: expected_entries[offset],
                next_cued_entry_id: expected_next_entries[offset],
            }
        );
        tokio::time::timeout(std::time::Duration::from_secs(1), async {
            loop {
                if let AppEvent::CueLists(state) = events.recv().await.unwrap()
                    && state.current_cue_entry_id == Some(expected_entries[offset])
                {
                    assert_eq!(
                        state.document.cued_cue_entry_id,
                        expected_next_entries[offset]
                    );
                    break;
                }
            }
        })
        .await
        .unwrap();
        if offset < 2 {
            session
                .finish_recall_readiness(
                    offset as u64 + 1,
                    crate::lv1::SceneState {
                        index: offset as i32 + 1,
                        name: format!("Scene {}", offset + 1),
                    },
                )
                .await;
        }
    }
}

#[tokio::test]
async fn session_replacement_returns_one_reconciled_document() {
    let session = Session::new().await;
    let id = Uuid::new_v4();
    session.install(vec![scene(id)]).await;
    let entry = session.cue(id).await;
    let original = session.snapshot().await;
    assert_eq!(original.scenes.scene_configs, vec![scene(id)]);
    assert_eq!(original.cue_lists.cued_cue_entry_id, Some(entry.id));

    let mut next = original.clone();
    next.scenes.scene_configs.clear();
    let (replacement, response) = session.replace(next, 0).await;
    let committed = response.await.unwrap().unwrap();
    assert!(committed.scenes.scene_configs.is_empty());
    assert_eq!(committed.cue_lists.cued_cue_entry_id, None);
    assert_eq!(
        committed.cue_lists.cue_lists[0].entries,
        original.cue_lists.cue_lists[0].entries
    );
    assert_eq!(session.snapshot().await, committed);
    assert_eq!(replacement.cancel_or_committed().unwrap(), committed);
}

#[tokio::test]
async fn timed_out_new_session_leaves_documents_intact_and_releases_show_commands() {
    let session = Session::new().await;
    let id = Uuid::new_v4();
    session.install(vec![scene(id)]).await;
    session.cue(id).await;
    let original = session.snapshot().await;
    let gate = session.generation.hold_for_test().await;
    let (reply, response) = oneshot::channel();
    session
        ._show
        .send(crate::show::ShowCommand::NewShowFileFromCurrentLv1 { reply: Some(reply) })
        .await
        .unwrap();
    let result = tokio::time::timeout(std::time::Duration::from_secs(1), response)
        .await
        .unwrap()
        .unwrap();
    assert!(result.unwrap_err().contains("timed out"));
    let (reply, response) = oneshot::channel();
    session
        ._show
        .send(crate::show::ShowCommand::SetLockout {
            enabled: true,
            reply: Some(reply),
        })
        .await
        .unwrap();
    assert!(response.await.unwrap().changed);
    drop(gate);
    assert_eq!(session.snapshot().await, original);
}

#[tokio::test]
async fn stale_session_replacement_changes_neither_document() {
    let session = Session::new().await;
    let id = Uuid::new_v4();
    session.install(vec![scene(id)]).await;
    session.cue(id).await;
    let original = session.snapshot().await;
    let mut next = original.clone();
    next.scenes.scene_configs.clear();
    next.cue_lists.cue_lists.clear();
    let (_, response) = session.replace(next, 1).await;
    assert!(response.await.unwrap().is_err());
    assert_eq!(session.snapshot().await, original);
}

#[tokio::test]
async fn canceled_session_replacement_cannot_commit_after_generation_gate_releases() {
    let session = Session::new().await;
    let id = Uuid::new_v4();
    session.install(vec![scene(id)]).await;
    session.cue(id).await;
    let original = session.snapshot().await;
    let gate = session.generation.hold_for_test().await;
    let next = crate::session::SessionDocument {
        scenes: SceneDocument::empty(),
        cue_lists: CueListDocument::default(),
    };
    let (replacement, response) = session.replace(next, 0).await;
    assert!(replacement.cancel_or_committed().is_err());
    drop(gate);
    assert!(response.await.unwrap().is_err());
    assert_eq!(session.snapshot().await, original);
}

#[tokio::test]
async fn vocals_only_push_changes_stored_targets_and_manual_store_wins() {
    use crate::scenes::{ChannelConfig, VocalEdit};
    use crate::show::ShowCommand;
    let id = Uuid::from_u128(601);
    let mut song = scene(id);
    song.scene_index = Some(0);
    song.channel_configs.push(ChannelConfig {
        group: 0,
        channel: 3,
        fader_db: Some(-14.),
        pan: Some(0.2),
        balance: None,
        width: None,
        pan_mode: None,
    });
    let mut session = Session::with_scenes(vec![song.clone()]).await;
    let edit = |edit| async {
        let (reply, response) = oneshot::channel();
        session
            .scenes
            .send(ScenesCommand::EditVocals {
                edit,
                reply: Some(reply),
            })
            .await
            .unwrap();
        response.await.unwrap()
    };
    for change in [
        VocalEdit::Add(3),
        VocalEdit::Singer(3, "Alex".into()),
        VocalEdit::Lead(id, Some(3)),
        VocalEdit::LeadDb(-2.5),
    ] {
        assert!(edit(change).await.unwrap().changed);
    }
    let (reply, response) = oneshot::channel();
    session
        ._show
        .send(ShowCommand::CurrentSessionState { reply })
        .await
        .unwrap();
    assert!(response.await.unwrap().show_file_dirty);
    let before = session.snapshot().await.scenes;
    assert_eq!(before.scene_configs, [song]);
    let plan = before.vocals.plan(&before.scene_configs);
    assert!(edit(VocalEdit::Push(plan.clone())).await.unwrap().changed);
    let mut expected = before;
    expected.scene_configs[0].channel_configs[0].fader_db = Some(-2.5);
    assert_eq!(session.snapshot().await.scenes, expected);
    assert!(
        !edit(VocalEdit::Push(
            expected.vocals.plan(&expected.scene_configs)
        ))
        .await
        .unwrap()
        .changed
    );

    let mut live = session.lv1_snapshot.borrow().clone();
    live.channels.push(crate::lv1::ChannelInfo {
        group: 0,
        channel: 3,
        name: "Unrelated name".into(),
        gain_db: -9.,
        muted: false,
        pan: None,
        balance: None,
        width: None,
        pan_mode: None,
    });
    session.lv1_snapshot.send_replace(live);
    let (reply, response) = oneshot::channel();
    session
        .scenes
        .send(ScenesCommand::StoreSceneConfigFromCurrentLv1 {
            internal_scene_id: id,
            reply: Some(reply),
        })
        .await
        .unwrap();
    assert!(response.await.unwrap().unwrap().changed);
    expected.scene_configs[0].channel_configs[0].fader_db = Some(-9.);
    assert!(edit(VocalEdit::Push(plan)).await.is_err());
    assert_eq!(session.snapshot().await.scenes, expected);

    let path = std::env::temp_dir().join(format!("vocals-{}.ascs", Uuid::new_v4()));
    let (reply, response) = oneshot::channel();
    session
        ._show
        .send(ShowCommand::SaveShowFileAs {
            path: path.clone(),
            reply: Some(reply),
        })
        .await
        .unwrap();
    response.await.unwrap().unwrap();
    session.install(Vec::new()).await;
    assert_eq!(session.snapshot().await.scenes, SceneDocument::empty());

    let (reply, response) = oneshot::channel();
    session
        ._show
        .send(ShowCommand::LoadShowFileFromPath {
            path: path.clone(),
            reply: Some(reply),
        })
        .await
        .unwrap();
    response.await.unwrap().unwrap();
    std::fs::remove_file(path).unwrap();
    let loaded = session.snapshot().await.scenes;
    assert_eq!(loaded.vocals, expected.vocals);
    assert_eq!(loaded.scene_configs, expected.scene_configs);
    assert!(session.recalls.try_recv().is_err());
    assert!(session.fade_commands.try_recv().is_err());
}
