use std::io::{self, Write};
use std::path::Path;

use searchwiz::service;
use serde::{Deserialize, Serialize};

const FILE_NAME: &str = "desktop-settings.json";
const DEFAULT_RESULT_LIMIT: usize = 250;
pub(super) const RESULT_LIMITS: [usize; 5] = [50, 100, DEFAULT_RESULT_LIMIT, 500, 1000];

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(default)]
pub(super) struct DesktopOptions {
    pub(super) result_limit: usize,
}

impl Default for DesktopOptions {
    fn default() -> Self {
        Self {
            result_limit: DEFAULT_RESULT_LIMIT,
        }
    }
}

impl DesktopOptions {
    pub(super) fn load(directory: &Path) -> io::Result<Self> {
        let data = match std::fs::read(directory.join(FILE_NAME)) {
            Ok(data) => data,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Self::default()),
            Err(error) => return Err(error),
        };
        let options: Self = serde_json::from_slice(&data).map_err(io::Error::other)?;
        options.validate()
    }

    pub(super) fn save(self, directory: &Path) -> io::Result<()> {
        self.validate()?;
        service::prepare_state_dir(directory)?;
        let mut file = tempfile::NamedTempFile::new_in(directory)?;
        serde_json::to_writer_pretty(&mut file, &self).map_err(io::Error::other)?;
        file.write_all(b"\n")?;
        file.as_file().sync_all()?;
        file.persist(directory.join(FILE_NAME))
            .map_err(|error| error.error)?;
        Ok(())
    }

    fn validate(self) -> io::Result<Self> {
        if RESULT_LIMITS.contains(&self.result_limit) {
            Ok(self)
        } else {
            Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "The saved desktop result limit is invalid.",
            ))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn desktop_options_keep_defaults_until_explicitly_saved_and_can_be_replaced() {
        let fixture = tempfile::tempdir().unwrap();
        let folder = fixture.path().join("profile");
        assert_eq!(
            DesktopOptions::load(&folder).unwrap(),
            DesktopOptions::default()
        );
        assert!(!folder.exists());
        for result_limit in [100, 500] {
            let options = DesktopOptions { result_limit };
            options.save(&folder).unwrap();
            assert_eq!(DesktopOptions::load(&folder).unwrap(), options);
        }
        assert!(!service::settings_path(&folder).exists());
    }
}
