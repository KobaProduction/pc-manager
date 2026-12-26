pub struct OsEntropy;

impl ::application::session::integration_settings::EntropySource for OsEntropy {
    fn fill(&self, bytes: &mut [u8]) -> std::io::Result<()> {
        getrandom::fill(bytes).map_err(|_| std::io::Error::other("random-source-unavailable"))
    }
}

pub fn credential() -> std::io::Result<String> {
    ::application::session::integration_settings::credential(&OsEntropy)
}
