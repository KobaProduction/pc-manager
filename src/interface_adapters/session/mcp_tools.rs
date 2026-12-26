use serde_json::{Value, json};

pub(super) struct Tool {
    pub(super) name: &'static str,
    pub(super) action: &'static str,
    capability: &'static str,
    description: &'static str,
    property: &'static str,
}

impl Tool {
    pub(super) fn allowed(&self, view: &Value, read: bool) -> bool {
        if self.capability.is_empty() {
            read
        } else {
            view["capabilities"][self.capability] == true
        }
    }

    fn property_schema(&self) -> Option<Value> {
        match self.property {
            "percent" => Some(json!({"type": "integer", "minimum": 0, "maximum": 100})),
            "muted" => Some(json!({"type": "boolean"})),
            "profile" => {
                Some(json!({"type": "string", "enum": ["balanced", "quiet", "performance"]}))
            }
            "id" => Some(json!({"type": "string", "minLength": 38, "maxLength": 38})),
            _ => None,
        }
    }
    pub(super) fn schema(&self) -> Value {
        let input = match self.property_schema() {
            Some(kind) => {
                json!({"type": "object", "properties": {(self.property): kind}, "required": [self.property], "additionalProperties": false})
            }
            None => json!({"type": "object", "properties": {}, "additionalProperties": false}),
        };
        json!({
            "name": self.name, "description": self.description, "inputSchema": input,
            "annotations": {"readOnlyHint": self.action.is_empty(), "destructiveHint": self.capability == "shutdown",
                "idempotentHint": matches!(self.action.rsplit_once('.'),Some((_,"set"))), "openWorldHint": false},
        })
    }
}

pub(super) const TOOLS: [Tool; 12] = [
    Tool {
        name: "koba_pc_status",
        action: "",
        capability: "",
        description: "Read device state and available controls.",
        property: "",
    },
    Tool {
        name: "koba_pc_set_brightness",
        action: "brightness.set",
        capability: "brightness",
        description: "Set internal display brightness.",
        property: "percent",
    },
    Tool {
        name: "koba_pc_set_volume",
        action: "volume.set",
        capability: "volume",
        description: "Set playback volume.",
        property: "percent",
    },
    Tool {
        name: "koba_pc_set_mute",
        action: "volume.mute",
        capability: "mute",
        description: "Mute or unmute audio output.",
        property: "muted",
    },
    Tool {
        name: "koba_pc_media_play",
        action: "media.play",
        capability: "media_play",
        description: "Start media playback.",
        property: "",
    },
    Tool {
        name: "koba_pc_media_pause",
        action: "media.pause",
        capability: "media_pause",
        description: "Pause media playback.",
        property: "",
    },
    Tool {
        name: "koba_pc_media_next",
        action: "media.next",
        capability: "media_next",
        description: "Play the next track.",
        property: "",
    },
    Tool {
        name: "koba_pc_media_previous",
        action: "media.previous",
        capability: "media_previous",
        description: "Play the previous track.",
        property: "",
    },
    Tool {
        name: "koba_pc_set_firmware_profile",
        action: "firmware_profile.set",
        capability: "firmware_profile",
        description: "Select a firmware performance mode.",
        property: "profile",
    },
    Tool {
        name: "koba_pc_set_power_scheme",
        action: "power_scheme.set",
        capability: "power_scheme",
        description: "Select a Windows power scheme by ID.",
        property: "id",
    },
    Tool {
        name: "koba_pc_lock",
        action: "session.lock",
        capability: "lock",
        description: "Lock the active Windows session.",
        property: "",
    },
    Tool {
        name: "koba_pc_shutdown",
        action: "system.shutdown",
        capability: "shutdown",
        description: "Request an orderly shutdown.",
        property: "",
    },
];
