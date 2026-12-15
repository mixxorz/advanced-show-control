use std::collections::{HashMap, HashSet};

use crate::lv1::SceneListEntry;
use crate::scenes::{SceneConfig, SceneScopeToggles};
use uuid::Uuid;

fn entries_from_configs(configs: &[SceneConfig]) -> Vec<SceneListEntry> {
    configs
        .iter()
        .filter_map(|scene| {
            scene.scene_index.map(|index| SceneListEntry {
                index,
                name: scene.scene_name.clone(),
            })
        })
        .collect()
}

fn default_scene_config(entry: &SceneListEntry) -> SceneConfig {
    SceneConfig {
        internal_scene_id: Uuid::new_v4(),
        scene_index: Some(entry.index),
        scene_name: entry.name.clone(),
        duration_ms: 0,
        channel_configs: Vec::new(),
        scoped_channels: Vec::new(),
        scope_toggles: SceneScopeToggles::default(),
    }
}

fn update_scene_locator(config: &mut SceneConfig, entry: &SceneListEntry) {
    config.link_to(entry.index, entry.name.clone());
}

fn describe_entries(entries: &[SceneListEntry]) -> String {
    entries
        .iter()
        .map(|entry| format!("{}:{:?}", entry.index, entry.name))
        .collect::<Vec<_>>()
        .join(" | ")
}

fn name_counts(entries: &[SceneListEntry]) -> Vec<String> {
    let mut duplicates = scene_entry_name_counts(entries)
        .into_iter()
        .filter_map(|(name, count)| (count > 1).then(|| format!("{name}x{count}")))
        .collect::<Vec<_>>();
    duplicates.sort();
    duplicates
}

fn scene_entry_name_counts(entries: &[SceneListEntry]) -> HashMap<String, usize> {
    let mut counts = HashMap::new();
    for entry in entries {
        *counts.entry(entry.name.clone()).or_default() += 1;
    }
    counts
}

/**
 * @cc [owner:mixxorz,label:persistence] conservative-scene-alignment
 * Alignment MUST preserve a config's durable UUID and fade metadata only for an exact index/name
 * match, a name unique in both old and new lists, or the sole same-index rename in equal-length
 * lists. Ambiguous or missing matches MUST create default linked configs and retain unmatched old
 * configs as unlinked rather than guessing identity.
 */
pub(crate) fn align_scene_configs(
    configs: Vec<SceneConfig>,
    entries: &[SceneListEntry],
) -> Vec<SceneConfig> {
    let (mut remaining, unlinked): (Vec<_>, Vec<_>) = configs
        .into_iter()
        .partition(|scene| scene.scene_index.is_some());
    let old_name_counts = scene_config_name_counts(&remaining);
    let new_name_counts = scene_entry_name_counts(entries);
    let renamed_index = single_same_index_rename(&remaining, entries);
    let mut next = Vec::with_capacity(entries.len() + remaining.len());
    for entry in entries {
        if let Some(position) = remaining.iter().position(|scene| {
            scene.scene_index == Some(entry.index) && scene.scene_name == entry.name
        }) {
            next.push(remaining.remove(position));
        } else if let Some(position) =
            unique_name_match_position(&remaining, entry, &old_name_counts, &new_name_counts)
        {
            let mut scene = remaining.remove(position);
            update_scene_locator(&mut scene, entry);
            next.push(scene);
        } else if renamed_index == Some(entry.index) {
            if let Some(position) = remaining
                .iter()
                .position(|scene| scene.scene_index == Some(entry.index))
            {
                let mut scene = remaining.remove(position);
                update_scene_locator(&mut scene, entry);
                next.push(scene);
            } else {
                next.push(default_scene_config(entry));
            }
        } else {
            next.push(default_scene_config(entry));
        }
    }
    for mut scene in remaining {
        scene.unlink();
        next.push(scene);
    }
    next.extend(unlinked);
    next
}

/// Run only with an authoritative LV1 list. Match first, then discard unused placeholders
/// from both this alignment and earlier sessions without disturbing linked defaults.
pub(crate) fn reconcile_scene_configs(
    configs: Vec<SceneConfig>,
    entries: &[SceneListEntry],
    cue_lists: &[crate::cue_lists::CueList],
    vocals: &super::VocalSetup,
) -> Vec<SceneConfig> {
    let mut aligned = align_scene_configs(configs, entries);
    let referenced: HashSet<_> = cue_lists
        .iter()
        .flat_map(|list| &list.entries)
        .map(|entry| entry.scene_internal_id)
        .chain(vocals.leads.keys().copied())
        .collect();
    aligned.retain(|scene| {
        scene.scene_index.is_some()
            || scene.duration_ms != 0
            || !scene.channel_configs.is_empty()
            || !scene.scoped_channels.is_empty()
            || scene.scope_toggles != SceneScopeToggles::default()
            || referenced.contains(&scene.internal_scene_id)
    });
    aligned
}

fn unique_name_match_position(
    remaining: &[SceneConfig],
    entry: &SceneListEntry,
    old_name_counts: &HashMap<String, usize>,
    new_name_counts: &HashMap<String, usize>,
) -> Option<usize> {
    if old_name_counts.get(&entry.name) == Some(&1) && new_name_counts.get(&entry.name) == Some(&1)
    {
        remaining
            .iter()
            .position(|scene| scene.scene_name == entry.name)
    } else {
        None
    }
}

fn single_same_index_rename(configs: &[SceneConfig], entries: &[SceneListEntry]) -> Option<i32> {
    if configs.len() != entries.len() {
        return None;
    }
    let mut renamed = None;
    for scene in configs {
        let entry = entries
            .iter()
            .find(|entry| scene.scene_index == Some(entry.index))?;
        if scene.scene_name != entry.name {
            if renamed.is_some() {
                return None;
            }
            renamed = Some(entry.index);
        }
    }
    renamed
}

fn scene_config_name_counts(configs: &[SceneConfig]) -> HashMap<String, usize> {
    let mut counts = HashMap::new();
    for scene in configs {
        *counts.entry(scene.scene_name.clone()).or_default() += 1;
    }
    counts
}

pub(crate) fn scene_alignment_diagnostic(
    old: &[SceneConfig],
    new: &[SceneConfig],
    lv1_scenes: &[SceneListEntry],
) -> String {
    let old_entries = entries_from_configs(old);
    let new_entries = entries_from_configs(new);
    format!(
        "scene alignment preview: old=[{}] new=[{}] lv1=[{}] duplicate_names=[{}] strategy=exact-unique-name-single-rename",
        describe_entries(&old_entries),
        describe_entries(&new_entries),
        describe_entries(lv1_scenes),
        name_counts(lv1_scenes).join(","),
    )
}

#[cfg(test)]
mod tests {
    use uuid::Uuid;

    use crate::lv1::SceneListEntry;

    use super::{align_scene_configs, scene_alignment_diagnostic};
    use crate::scenes::{SceneConfig, SceneScopeToggles};

    fn scene(id: u128, index: Option<i32>, name: &str, duration_ms: u64) -> SceneConfig {
        SceneConfig {
            internal_scene_id: Uuid::from_u128(id),
            scene_index: index,
            scene_name: name.to_string(),
            duration_ms,
            channel_configs: Vec::new(),
            scoped_channels: Vec::new(),
            scope_toggles: SceneScopeToggles::default(),
        }
    }

    fn lv1_scene(index: i32, name: &str) -> SceneListEntry {
        SceneListEntry {
            index,
            name: name.to_string(),
        }
    }

    #[test]
    fn exact_index_name_match_preserves_uuid_and_fade_data() {
        let old = vec![scene(1, Some(1), "Verse", 1_500)];
        let new = vec![lv1_scene(1, "Verse")];

        let aligned = align_scene_configs(old.clone(), &new);

        assert_eq!(aligned, old);
    }

    #[test]
    fn single_same_index_rename_preserves_uuid_and_updates_name() {
        let old = vec![scene(1, Some(1), "Verse", 1_500)];
        let new = vec![lv1_scene(1, "Verse Big")];

        let aligned = align_scene_configs(old, &new);

        assert_eq!(aligned[0].internal_scene_id, Uuid::from_u128(1));
        assert_eq!(aligned[0].scene_index, Some(1));
        assert_eq!(aligned[0].scene_name, "Verse Big");
        assert_eq!(aligned[0].duration_ms, 1_500);
    }

    #[test]
    fn single_move_preserves_uuid_and_updates_index() {
        let old = vec![
            scene(1, Some(1), "Intro", 1_000),
            scene(2, Some(2), "Verse", 2_000),
        ];
        let new = vec![lv1_scene(2, "Verse"), lv1_scene(1, "Intro")];

        let aligned = align_scene_configs(old, &new);

        assert_eq!(aligned[0].internal_scene_id, Uuid::from_u128(2));
        assert_eq!(aligned[0].scene_index, Some(2));
        assert_eq!(aligned[0].scene_name, "Verse");
        assert_eq!(aligned[0].duration_ms, 2_000);
        assert_eq!(aligned[1].internal_scene_id, Uuid::from_u128(1));
        assert_eq!(aligned[1].scene_index, Some(1));
        assert_eq!(aligned[1].scene_name, "Intro");
        assert_eq!(aligned[1].duration_ms, 1_000);
    }

    #[test]
    fn missing_config_gets_new_uuid_and_default_duration() {
        let old = vec![scene(1, Some(1), "Intro", 1_000)];
        let new = vec![lv1_scene(2, "Verse")];

        let aligned = align_scene_configs(old, &new);

        assert_eq!(aligned[0].scene_index, Some(2));
        assert_eq!(aligned[0].scene_name, "Verse");
        assert_eq!(aligned[0].duration_ms, 0);
        assert_ne!(aligned[0].internal_scene_id, Uuid::from_u128(1));
        assert!(aligned[0].channel_configs.is_empty());
        assert!(aligned[0].scoped_channels.is_empty());
        assert!(!aligned[0].scope_toggles.faders);
        assert!(!aligned[0].scope_toggles.pan);
    }

    #[test]
    fn diagnostic_includes_duplicates_and_strategy() {
        let old = vec![scene(1, Some(1), "Intro", 1_000)];
        let new = vec![
            lv1_scene(1, "Intro"),
            lv1_scene(2, "Intro"),
            lv1_scene(3, "Verse"),
        ];

        let diagnostic = scene_alignment_diagnostic(&old, &old, &new);

        assert!(diagnostic.contains("duplicate_names=[Introx2]"));
        assert!(diagnostic.contains("strategy=exact-unique-name-single-rename"));
        assert!(diagnostic.contains("lv1=[1:\"Intro\" | 2:\"Intro\" | 3:\"Verse\"]"));
    }

    #[test]
    fn deleted_configs_are_preserved_in_original_order() {
        let old = vec![
            scene(1, Some(1), "Intro", 1_000),
            scene(2, Some(2), "Bridge", 2_000),
            scene(3, Some(3), "Verse", 3_000),
            scene(4, Some(4), "Chorus", 4_000),
        ];
        let new = vec![lv1_scene(1, "Intro")];

        let aligned = align_scene_configs(old, &new);

        assert_eq!(aligned[1].internal_scene_id, Uuid::from_u128(2));
        assert_eq!(aligned[2].internal_scene_id, Uuid::from_u128(3));
        assert_eq!(aligned[3].internal_scene_id, Uuid::from_u128(4));
        assert!(aligned[1..].iter().all(|scene| scene.scene_index.is_none()));
    }

    #[test]
    fn ambiguous_multi_rename_unlinks_old_and_defaults_new() {
        let old = vec![scene(1, Some(1), "A", 1_000), scene(2, Some(2), "B", 2_000)];
        let new = vec![lv1_scene(1, "A2"), lv1_scene(2, "B2")];

        let aligned = align_scene_configs(old, &new);

        assert_eq!(aligned.len(), 4);
        assert_ne!(aligned[0].internal_scene_id, Uuid::from_u128(1));
        assert_ne!(aligned[1].internal_scene_id, Uuid::from_u128(2));
        assert_eq!(aligned[0].scene_index, Some(1));
        assert_eq!(aligned[0].scene_name, "A2");
        assert_eq!(aligned[1].scene_index, Some(2));
        assert_eq!(aligned[1].scene_name, "B2");
        assert_eq!(aligned[2].scene_index, None);
        assert_eq!(aligned[2].scene_name, "A");
        assert_eq!(aligned[3].scene_index, None);
        assert_eq!(aligned[3].scene_name, "B");
    }

    #[test]
    fn ambiguous_duplicate_names_do_not_fifo_guess() {
        let old = vec![
            scene(1, Some(1), "Intro", 1_000),
            scene(2, Some(2), "Intro", 2_000),
        ];
        let new = vec![lv1_scene(1, "Intro"), lv1_scene(3, "Intro")];

        let aligned = align_scene_configs(old, &new);

        assert_eq!(aligned.len(), 3);
        assert_eq!(aligned[0].internal_scene_id, Uuid::from_u128(1));
        assert_eq!(aligned[0].scene_index, Some(1));
        assert_ne!(aligned[1].internal_scene_id, Uuid::from_u128(2));
        assert_eq!(aligned[1].scene_index, Some(3));
        assert_eq!(aligned[2].internal_scene_id, Uuid::from_u128(2));
        assert_eq!(aligned[2].scene_index, None);
    }

    #[test]
    fn existing_unlinked_config_remains_unlinked() {
        let old = vec![
            scene(1, Some(1), "Intro", 1_000),
            scene(2, None, "Draft", 2_000),
        ];
        let new = vec![lv1_scene(1, "Intro")];

        let aligned = align_scene_configs(old, &new);

        assert_eq!(aligned[0].scene_index, Some(1));
        assert_eq!(aligned[1].scene_index, None);
    }

    #[test]
    fn empty_library_retains_linked_then_unlinked_configs_without_resetting_metadata() {
        let draft = scene(1, None, "Draft", 1_500);
        let linked = scene(2, Some(4), "Stored", 2_500);
        let other_draft = scene(3, None, "Other draft", 3_500);
        let mut expected_unlinked = linked.clone();
        expected_unlinked.scene_index = None;

        let aligned = align_scene_configs(vec![draft.clone(), linked, other_draft.clone()], &[]);

        assert_eq!(aligned, vec![expected_unlinked, draft, other_draft]);
    }

    #[test]
    fn unlinked_config_with_unique_current_name_does_not_relink() {
        let old = vec![
            scene(1, None, "Song 1", 1_000),
            scene(2, Some(2), "Song 2", 2_000),
            scene(3, Some(3), "Song 3", 3_000),
        ];
        let new = vec![lv1_scene(5, "Song 1"), lv1_scene(6, "Song 2")];

        let aligned = align_scene_configs(old, &new);

        assert_ne!(aligned[0].internal_scene_id, Uuid::from_u128(1));
        assert_eq!(aligned[0].scene_index, Some(5));
        assert_eq!(aligned[1].internal_scene_id, Uuid::from_u128(2));
        assert_eq!(aligned[1].scene_index, Some(6));
        assert_eq!(aligned[2].internal_scene_id, Uuid::from_u128(3));
        assert_eq!(aligned[2].scene_index, None);
        assert_eq!(aligned[3].internal_scene_id, Uuid::from_u128(1));
        assert_eq!(aligned[3].scene_index, None);
    }

    #[test]
    fn unlinked_config_before_rename_remains_unlinked() {
        let old = vec![
            scene(1, None, "Draft", 2_000),
            scene(2, Some(1), "Verse", 1_000),
        ];
        let new = vec![lv1_scene(1, "Verse Big")];

        let aligned = align_scene_configs(old, &new);

        assert_eq!(aligned[0].internal_scene_id, Uuid::from_u128(2));
        assert_eq!(aligned[0].scene_index, Some(1));
        assert_eq!(aligned[0].scene_name, "Verse Big");
        assert_eq!(aligned[1].internal_scene_id, Uuid::from_u128(1));
        assert_eq!(aligned[1].scene_index, None);
        assert_eq!(aligned[1].scene_name, "Draft");
    }

    #[test]
    fn duplicate_names_preserve_exact_matches_before_default_insert() {
        let old = vec![
            scene(1, Some(1), "Intro", 1_000),
            scene(2, Some(2), "Intro", 2_000),
        ];
        let new = vec![
            lv1_scene(1, "Intro"),
            lv1_scene(2, "Intro"),
            lv1_scene(3, "Verse"),
        ];

        let aligned = align_scene_configs(old, &new);

        assert_eq!(aligned[0].internal_scene_id, Uuid::from_u128(1));
        assert_eq!(aligned[1].internal_scene_id, Uuid::from_u128(2));
        assert_eq!(aligned[2].scene_name, "Verse");
        assert_eq!(aligned[2].duration_ms, 0);
    }
}
