use crate::presets::{Catalog, ObservedPresetControls};

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PresetContext {
    pub catalog: Catalog,
    pub observed: ObservedPresetControls,
}
