use ::application::session::preference_changes::PreferenceCommand;
use interprocess_communication::preference_server::Mutation;

pub fn translate(mutation: Mutation) -> PreferenceCommand {
    match mutation {
        Mutation::Setting(change) => PreferenceCommand::Setting(change),
        Mutation::SavePresets { revision, presets } => {
            PreferenceCommand::SavePresets { revision, presets }
        }
        Mutation::ResetPresets { revision } => PreferenceCommand::ResetPresets { revision },
        Mutation::ResetPreferences { revision } => PreferenceCommand::ResetPreferences { revision },
    }
}
