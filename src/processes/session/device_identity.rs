pub struct Device {
    pub id: String,
    pub name: String,
}
impl Device {
    pub fn from_machine() -> std::io::Result<Self> {
        let identity = ::application::session::device_identity::identify(
            &crate::platform_device_identity::Machine,
        )
        .ok_or_else(|| std::io::Error::other("stable machine identity unavailable"))?;
        Ok(Self {
            id: identity.id,
            name: identity.name,
        })
    }
}
