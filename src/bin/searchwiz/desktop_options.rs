//! What only the desktop app remembers for a profile. The command line and the
//! indexer do not read it, so it stays out of the shared settings.

use std::io;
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
        let data = serde_json::to_vec_pretty(&self).map_err(io::Error::other)?;
        wiz_base::save::replace(&directory.join(FILE_NAME), &data)
    }

    fn validate(self) -> io::Result<Self> {
        if RESULT_LIMITS.contains(&self.result_limit) {
            Ok(self)
        } else {
            Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "The saved result limit is not one SearchWiz offers.",
            ))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_stay_unwritten_until_saved_and_can_be_replaced() {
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

    #[test]
    fn a_limit_outside_the_choices_is_neither_saved_nor_loaded() {
        let fixture = tempfile::tempdir().unwrap();
        let folder = fixture.path();
        for result_limit in [0, 251, usize::MAX] {
            assert!(DesktopOptions { result_limit }.save(folder).is_err());
        }
        assert!(!folder.join(FILE_NAME).exists());
        std::fs::write(folder.join(FILE_NAME), r#"{"result_limit":1000000}"#).unwrap();
        assert!(DesktopOptions::load(folder).is_err());
        std::fs::write(folder.join(FILE_NAME), "{}").unwrap();
        assert_eq!(
            DesktopOptions::load(folder).unwrap(),
            DesktopOptions::default()
        );
    }
}
