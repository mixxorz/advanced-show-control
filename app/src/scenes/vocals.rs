use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::SceneConfig;

/// Keys are zero-based input (group 0) numbers, never channel or singer names.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VocalSetup {
    /// Only the keys select mics. Preserve old ASC labels when saving existing shows.
    #[serde(rename = "singers")]
    pub inputs: BTreeMap<i32, String>,
    pub leads: BTreeMap<Uuid, i32>,
    pub lead_db: f64,
    pub backing_db: f64,
}

impl Default for VocalSetup {
    fn default() -> Self {
        Self {
            inputs: BTreeMap::new(),
            leads: BTreeMap::new(),
            lead_db: 0.,
            backing_db: -6.,
        }
    }
}

#[derive(Debug, Clone)]
pub enum VocalEdit {
    Add(i32),
    Remove(i32),
    Lead(Uuid, Option<i32>),
    LeadDb(f64),
    BackingDb(f64),
    Push(VocalPlan),
}

/// The review covers the exact scene identities and stored faders to be overwritten.
/// A Store, relink or setup change between review and submission invalidates it.
#[derive(Debug, Clone, PartialEq)]
pub struct VocalPlan {
    setup: VocalSetup,
    targets: BTreeMap<Uuid, SongTargets>,
}

#[derive(Debug, Clone, PartialEq)]
struct SongTargets {
    index: i32,
    name: String,
    levels: Vec<f64>,
    warning: Option<VocalRecallWarning>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum VocalRecallWarning {
    FadersOff,
    OutOfScope(Vec<i32>),
}

impl VocalPlan {
    pub fn includes(&self, id: Uuid) -> bool {
        self.targets.contains_key(&id)
    }

    pub fn recall_warning(&self, id: Uuid) -> Option<&VocalRecallWarning> {
        self.targets.get(&id)?.warning.as_ref()
    }

    pub fn warning_count(&self) -> usize {
        self.targets
            .values()
            .filter(|song| song.warning.is_some())
            .count()
    }

    pub fn song_count(&self) -> usize {
        self.targets.len()
    }
}

impl VocalSetup {
    pub(crate) fn valid_level(db: f64) -> bool {
        (-144.0..=10.0).contains(&db)
    }

    pub(crate) fn validate(&self) -> Result<(), String> {
        if !Self::valid_level(self.lead_db) || !Self::valid_level(self.backing_db) {
            return Err("Vocal levels must be between −144 and +10 dB.".into());
        }
        if self.inputs.keys().any(|&ch| ch < 0 || ch == i32::MAX)
            || self.leads.values().any(|ch| !self.inputs.contains_key(ch))
        {
            return Err("Invalid vocal input assignment.".into());
        }
        Ok(())
    }

    pub fn plan(&self, scenes: &[SceneConfig]) -> VocalPlan {
        let mut targets = BTreeMap::new();
        for &id in self.leads.keys() {
            let mut matches = scenes.iter().filter(|s| s.internal_scene_id == id);
            let (Some(scene), None) = (matches.next(), matches.next()) else {
                continue;
            };
            let Some(index) = scene.scene_index else {
                continue;
            };
            // Skip the entire song if any mic is absent or ambiguous.
            let levels = self
                .inputs
                .keys()
                .map(|&ch| {
                    let mut inputs = scene
                        .channel_configs
                        .iter()
                        .filter(|c| c.group == 0 && c.channel == ch);
                    let db = inputs.next()?.fader_db?;
                    inputs.next().is_none().then_some(db)
                })
                .collect::<Option<Vec<_>>>();
            if let Some(levels) = levels {
                let warning = if scene.scope_toggles.faders {
                    let excluded: Vec<_> = self
                        .inputs
                        .keys()
                        .copied()
                        .filter(|&ch| {
                            !scene
                                .scoped_channels
                                .iter()
                                .any(|c| c.group == 0 && c.channel == ch)
                        })
                        .collect();
                    (!excluded.is_empty()).then_some(VocalRecallWarning::OutOfScope(excluded))
                } else {
                    Some(VocalRecallWarning::FadersOff)
                };
                targets.insert(
                    id,
                    SongTargets {
                        index,
                        name: scene.scene_name.clone(),
                        levels,
                        warning,
                    },
                );
            }
        }
        VocalPlan {
            setup: self.clone(),
            targets,
        }
    }

    pub(super) fn edit(
        &mut self,
        scenes: &mut [SceneConfig],
        edit: VocalEdit,
    ) -> Result<bool, String> {
        let mut next = self.clone();
        match edit {
            VocalEdit::Add(ch) => {
                if !scenes.iter().any(|s| {
                    s.channel_configs
                        .iter()
                        .any(|c| c.group == 0 && c.channel == ch && c.fader_db.is_some())
                }) {
                    return Err("Store a scene with this input first.".into());
                }
                next.inputs.entry(ch).or_default();
            }
            VocalEdit::Remove(ch) => {
                next.inputs.remove(&ch);
                next.leads.retain(|_, lead| *lead != ch);
            }
            VocalEdit::Lead(id, Some(ch)) => {
                let mut matches = scenes.iter().filter(|s| s.internal_scene_id == id);
                if !matches.next().is_some_and(|s| s.scene_index.is_some())
                    || matches.next().is_some()
                {
                    return Err("Choose a linked scene with a unique identity.".into());
                }
                next.leads.insert(id, ch);
            }
            VocalEdit::Lead(id, None) => {
                next.leads.remove(&id);
            }
            VocalEdit::LeadDb(db) => next.lead_db = db,
            VocalEdit::BackingDb(db) => next.backing_db = db,
            VocalEdit::Push(review) => {
                self.validate()?;
                if review.targets.is_empty() || review != self.plan(scenes) {
                    return Err(
                        "Vocal targets changed or unavailable. Review the scenes again.".into(),
                    );
                }
                let mut changed = false;
                for scene in scenes
                    .iter_mut()
                    .filter(|s| review.includes(s.internal_scene_id))
                {
                    let lead = self.leads[&scene.internal_scene_id];
                    for input in &mut scene.channel_configs {
                        if input.group == 0 && self.inputs.contains_key(&input.channel) {
                            let level = if input.channel == lead {
                                self.lead_db
                            } else {
                                self.backing_db
                            };
                            changed |= input.fader_db != Some(level);
                            input.fader_db = Some(level);
                        }
                    }
                }
                return Ok(changed);
            }
        }
        next.validate()?;
        let changed = *self != next;
        *self = next;
        Ok(changed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scenes::{ChannelConfig, ChannelRef, SceneScopeToggles};

    fn song(index: i32) -> SceneConfig {
        SceneConfig {
            internal_scene_id: Uuid::from_u128(index as u128 + 1),
            scene_index: Some(index),
            scene_name: "Reprise".into(),
            duration_ms: 1300,
            channel_configs: [(0, 2), (0, 1), (1, 1), (0, 3)]
                .into_iter()
                .map(|(group, channel)| ChannelConfig {
                    group,
                    channel,
                    fader_db: Some(-11.),
                    pan: Some(0.3),
                    balance: Some(0.1),
                    width: Some(0.8),
                    pan_mode: Some(crate::lv1::PanMode::Stereo),
                })
                .collect(),
            scoped_channels: vec![ChannelRef {
                group: 0,
                channel: 2,
            }],
            scope_toggles: SceneScopeToggles {
                faders: false,
                pan: true,
            },
        }
    }

    #[test]
    fn legacy_vocal_labels_survive_a_push_and_round_trip_without_naming_new_inputs() {
        let mut songs = [song(1)];
        let id = songs[0].internal_scene_id;
        let old = serde_json::json!({
            "singers": {"1": "Legacy name"},
            "leads": {id.to_string(): 1},
            "leadDb": -1.0, "backingDb": -7.0
        });
        let mut setup: VocalSetup = serde_json::from_value(old).unwrap();
        setup.edit(&mut songs, VocalEdit::Add(2)).unwrap();
        let plan = setup.plan(&songs);
        setup.edit(&mut songs, VocalEdit::Push(plan)).unwrap();
        assert_eq!(songs[0].channel_configs[0].fader_db, Some(-7.));
        assert_eq!(songs[0].channel_configs[1].fader_db, Some(-1.));
        let saved = serde_json::to_value(&setup).unwrap();
        assert_eq!(
            saved["singers"],
            serde_json::json!({"1": "Legacy name", "2": ""})
        );
        assert_eq!(saved["leads"][id.to_string()], 1);
    }

    #[test]
    fn review_flags_inaudible_targets_and_expires_when_scope_changes() {
        let mut songs = [song(1), song(2), song(3)];
        let full = ChannelRef {
            group: 0,
            channel: 1,
        };
        songs[1].scope_toggles.faders = true;
        songs[1].scoped_channels.push(ChannelRef {
            group: 1,
            channel: 1,
        });
        songs[2].scope_toggles.faders = true;
        songs[2].scoped_channels.push(full.clone());
        let mut setup = VocalSetup {
            inputs: [(1, "Sam".into()), (2, "Max".into())].into(),
            leads: songs.iter().map(|s| (s.internal_scene_id, 1)).collect(),
            ..Default::default()
        };
        let plan = setup.plan(&songs);
        assert_eq!(plan.song_count(), 3);
        assert_eq!(plan.warning_count(), 2);
        assert_eq!(
            plan.recall_warning(songs[0].internal_scene_id),
            Some(&VocalRecallWarning::FadersOff)
        );
        assert_eq!(
            plan.recall_warning(songs[1].internal_scene_id),
            Some(&VocalRecallWarning::OutOfScope(vec![1]))
        );
        assert_eq!(plan.recall_warning(songs[2].internal_scene_id), None);
        songs[1].scoped_channels.push(full);
        let expected = songs.clone();
        assert!(setup.edit(&mut songs, VocalEdit::Push(plan)).is_err());
        assert_eq!(songs, expected);
    }

    #[test]
    fn push_only_changes_selected_input_faders_in_complete_assigned_songs() {
        let mut songs: Vec<_> = (0..7).map(song).collect();
        songs[3].scene_index = None;
        songs[4].channel_configs.remove(0);
        songs[5].channel_configs[1].fader_db = None;
        let duplicate = songs[6].channel_configs[0].clone();
        songs[6].channel_configs.push(duplicate);
        let mut expected = songs.clone();
        let mut setup = VocalSetup {
            inputs: [(1, "Sam".into()), (2, "Sam".into())].into(),
            leads: songs
                .iter()
                .skip(1)
                .map(|s| (s.internal_scene_id, 1))
                .collect(),
            lead_db: -1.5,
            backing_db: -7.5,
        };
        setup.leads.insert(Uuid::nil(), 2);
        let plan = setup.plan(&songs);
        assert_eq!(plan.song_count(), 2);
        assert!(setup.edit(&mut songs, VocalEdit::Push(plan)).unwrap());
        for scene in &mut expected[1..=2] {
            scene.channel_configs[0].fader_db = Some(-7.5);
            scene.channel_configs[1].fader_db = Some(-1.5);
        }
        assert_eq!(songs, expected);
        setup.edit(&mut songs, VocalEdit::Remove(1)).unwrap();
        assert_eq!(setup.leads, [(Uuid::nil(), 2)].into());
        assert_eq!(songs, expected);
    }

    #[test]
    fn invalid_or_stale_edits_leave_the_document_alone() {
        let mut setup = VocalSetup::default();
        let mut songs = [song(1), song(1)];
        for edit in [
            VocalEdit::Add(42),
            VocalEdit::Lead(Uuid::nil(), Some(1)),
            VocalEdit::LeadDb(f64::NAN),
            VocalEdit::BackingDb(-145.),
            VocalEdit::LeadDb(11.),
        ] {
            assert!(setup.edit(&mut songs, edit).is_err());
            assert_eq!(setup, VocalSetup::default());
        }
        setup.edit(&mut songs, VocalEdit::Add(1)).unwrap();
        let id = songs[0].internal_scene_id;
        assert!(
            setup
                .edit(&mut songs, VocalEdit::Lead(id, Some(1)))
                .is_err()
        );
        setup.leads.insert(id, 1);
        assert_eq!(setup.plan(&songs).song_count(), 0);
        let plan = setup.plan(&songs[..1]);
        setup.edit(&mut songs, VocalEdit::LeadDb(2.)).unwrap();
        assert!(setup.edit(&mut songs[..1], VocalEdit::Push(plan)).is_err());
        assert_eq!(songs, [song(1), song(1)]);
    }
}
