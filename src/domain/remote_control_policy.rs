use crate::{
    controls::Control,
    integrations::Permissions,
    presets::{Catalog, Preset},
};

/// Authorization policy independent of network transports and IPC.
#[must_use]
pub fn permits_control(
    access: Permissions,
    home_assistant: bool,
    command: &Control,
    catalog: &Catalog,
    presets: &[Preset],
) -> bool {
    if let Control::Preset {
        preset_id,
        button_id,
    } = command
    {
        if !home_assistant {
            return false;
        }
        return catalog
            .find_plan(presets, preset_id, button_id)
            .is_ok_and(|plan| permits_plan(access, &plan));
    }
    access.grants(command)
}

#[must_use]
pub fn permits_plan(access: Permissions, plan: &[Control]) -> bool {
    plan.iter().all(|action| access.grants(action))
}
