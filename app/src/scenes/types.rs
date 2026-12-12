use serde::{Deserialize, Serialize};
use uuid::Uuid;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChannelRef {
    pub group: i32,
    pub channel: i32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChannelConfig {
    pub group: i32,
    pub channel: i32,
    pub fader_db: Option<f64>,
    pub pan: Option<f64>,
    pub balance: Option<f64>,
    pub width: Option<f64>,
    pub pan_mode: Option<crate::lv1::PanMode>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[serde(default)]
pub struct SceneScopeToggles {
    pub faders: bool,
    pub pan: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SceneConfig {
    pub internal_scene_id: Uuid,
    pub scene_index: Option<i32>,
    pub scene_name: String,
    pub duration_ms: u64,
    pub channel_configs: Vec<ChannelConfig>,
    pub scoped_channels: Vec<ChannelRef>,
    pub scope_toggles: SceneScopeToggles,
}

impl SceneConfig {
    /// Linking/relinking changes only the LV1 locator; the persisted nullable index is the
    /// authoritative two-state link representation and the durable config UUID is unchanged.
    pub(crate) fn link_to(&mut self, index: i32, name: String) {
        self.scene_index = Some(index);
        self.scene_name = name;
    }

    /// Unlinking retains the last known label and all fade settings for an explicit later link.
    pub(crate) fn unlink(&mut self) {
        self.scene_index = None;
    }
}

/// @cc [owner:mixxorz,label:architecture;validation] selected-scene-uuid-boundary
/// Selection MUST be a UUID or absent throughout the scene document, commands, and projections.
/// Scene-document deserialization MUST reject malformed selected IDs rather than retaining raw strings.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SceneDocument {
    #[serde(default)]
    pub vocals: super::VocalSetup,
    pub scene_configs: Vec<SceneConfig>,
    pub selected_scene_internal_id: Option<Uuid>,
}

impl SceneDocument {
    pub fn empty() -> Self {
        Self {
            vocals: Default::default(),
            scene_configs: Vec::new(),
            selected_scene_internal_id: None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn link_transitions_preserve_config_identity_and_unlinked_name() {
        let id = Uuid::new_v4();
        let mut config = SceneConfig {
            internal_scene_id: id,
            scene_index: Some(1),
            scene_name: "Intro".into(),
            duration_ms: 700,
            channel_configs: Vec::new(),
            scoped_channels: Vec::new(),
            scope_toggles: SceneScopeToggles::default(),
        };
        config.unlink();
        assert_eq!(config.scene_index, None);
        assert_eq!(config.scene_name, "Intro");
        config.link_to(9, "Finale".into());
        assert_eq!(config.scene_index, Some(9));
        assert_eq!(config.scene_name, "Finale");
        assert_eq!(config.internal_scene_id, id);
        assert_eq!(config.duration_ms, 700);
        let json = serde_json::to_value(&config).unwrap();
        assert_eq!(json["sceneIndex"], 9);
        assert_eq!(json["sceneName"], "Finale");
    }

    #[test]
    fn scene_config_serializes_internal_id_and_nullable_scene_index() {
        let internal_scene_id = Uuid::parse_str("11111111-1111-4111-8111-111111111111").unwrap();
        let config = SceneConfig {
            internal_scene_id,
            scene_index: None,
            scene_name: "Intro".to_string(),
            duration_ms: 1000,
            channel_configs: Vec::new(),
            scoped_channels: Vec::new(),
            scope_toggles: SceneScopeToggles::default(),
        };

        let json = serde_json::to_value(config).unwrap();

        assert_eq!(json["internalSceneId"], internal_scene_id.to_string());
        assert_eq!(json.get("sceneIndex"), Some(&serde_json::Value::Null));
    }

    #[test]
    fn scene_config_serializes_pan_family_fields_in_camel_case() {
        let config = SceneConfig {
            internal_scene_id: Uuid::parse_str("33333333-3333-4333-8333-333333333333").unwrap(),
            scene_index: Some(0),
            scene_name: "Intro".to_string(),
            duration_ms: 1000,
            channel_configs: vec![ChannelConfig {
                group: 0,
                channel: 1,
                fader_db: Some(-6.0),
                pan: Some(0.25),
                balance: Some(-0.5),
                width: Some(1.0),
                pan_mode: Some(crate::lv1::PanMode::Stereo),
            }],
            scoped_channels: vec![ChannelRef {
                group: 0,
                channel: 1,
            }],
            scope_toggles: SceneScopeToggles {
                faders: true,
                pan: true,
            },
        };

        let json = serde_json::to_value(config).unwrap();

        assert_eq!(json["channelConfigs"][0]["pan"], 0.25);
        assert_eq!(json["channelConfigs"][0]["balance"], -0.5);
        assert_eq!(json["channelConfigs"][0]["width"], 1.0);
        assert_eq!(json["channelConfigs"][0]["panMode"], "stereo");
        assert_eq!(json["scopeToggles"]["pan"], true);
    }

    #[test]
    fn scene_config_serializes_no_pan_mode_in_camel_case() {
        let config = SceneConfig {
            internal_scene_id: Uuid::parse_str("44444444-4444-4444-8444-444444444444").unwrap(),
            scene_index: Some(0),
            scene_name: "Intro".to_string(),
            duration_ms: 1000,
            channel_configs: vec![ChannelConfig {
                group: 12,
                channel: 0,
                fader_db: Some(-6.0),
                pan: None,
                balance: None,
                width: None,
                pan_mode: Some(crate::lv1::PanMode::None),
            }],
            scoped_channels: vec![ChannelRef {
                group: 12,
                channel: 0,
            }],
            scope_toggles: SceneScopeToggles {
                faders: true,
                pan: true,
            },
        };

        let json = serde_json::to_value(config).unwrap();

        assert_eq!(json["channelConfigs"][0]["panMode"], "none");
    }

    #[test]
    fn empty_scene_document_has_no_selected_scene() {
        let snapshot = SceneDocument::empty();

        let json = serde_json::to_value(snapshot).unwrap();

        assert_eq!(json["selectedSceneInternalId"], serde_json::Value::Null);
        assert_eq!(
            serde_json::from_value::<SceneDocument>(json).unwrap(),
            SceneDocument::empty()
        );
    }

    #[test]
    fn scene_document_round_trips_uuid_selection_and_rejects_malformed_ids() {
        let internal_scene_id = Uuid::parse_str("66666666-6666-4666-8666-666666666666").unwrap();
        let document = SceneDocument {
            vocals: Default::default(),
            scene_configs: vec![SceneConfig {
                internal_scene_id,
                scene_index: Some(12),
                scene_name: "Cue".to_string(),
                duration_ms: 2500,
                channel_configs: Vec::new(),
                scoped_channels: Vec::new(),
                scope_toggles: SceneScopeToggles::default(),
            }],
            selected_scene_internal_id: Some(internal_scene_id),
        };

        let mut json = serde_json::to_value(&document).unwrap();

        assert_eq!(
            json["selectedSceneInternalId"],
            internal_scene_id.to_string()
        );
        assert_eq!(
            serde_json::from_value::<SceneDocument>(json.clone()).unwrap(),
            document
        );
        assert_eq!(
            json["sceneConfigs"][0]["internalSceneId"],
            internal_scene_id.to_string()
        );
        assert_eq!(json["sceneConfigs"][0]["sceneIndex"], 12);

        json["selectedSceneInternalId"] = serde_json::json!("scene-123");
        assert!(serde_json::from_value::<SceneDocument>(json).is_err());
    }
}
