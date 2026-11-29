//! `continue_on_error` of a settings file (AGL-142, D3): after a turn that
//! ended on a server's failure the daemon waits and says `continue` by
//! itself. A key that is not set keeps its default.

use std::path::Path;
use std::time::Duration;

use crate::error::Error;
use crate::nix::Section;

/// The default wait before the auto `continue`, in seconds (D3).
const DEFAULT_AFTER: u64 = 15;
/// The default ceiling of auto-continues in a row, rewound by a good turn (D3).
const DEFAULT_MAX: u32 = 3;

/// `continue_on_error` of a settings file, the user's or the project's.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ContinueFile {
    pub after: Option<u64>,
    pub max: Option<u32>,
}

impl ContinueFile {
    const KEYS: &'static [&'static str] = &["after", "max"];

    pub fn parse(section: Option<Section>, _path: &Path) -> Result<ContinueFile, Error> {
        let Some(mut file) = section else {
            return Ok(ContinueFile::default());
        };
        file.check_keys(Self::KEYS)?;
        Ok(ContinueFile {
            after: file.integer("after")?.map(|n| n.max(0) as u64),
            max: file.integer("max")?.map(|n| n.max(0) as u32),
        })
    }

    /// The project's over the user's (AGL-015, D4).
    pub fn over(&self, other: &ContinueFile) -> ContinueFile {
        ContinueFile {
            after: self.after.or(other.after),
            max: self.max.or(other.max),
        }
    }
}

/// What the daemon obeys: the wait and the ceiling of a row (D3).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ContinueOn {
    pub after: Duration,
    pub max: u32,
}

impl ContinueOn {
    /// The file's values over the defaults of D3.
    pub fn of(file: &ContinueFile) -> ContinueOn {
        ContinueOn {
            after: Duration::from_secs(file.after.unwrap_or(DEFAULT_AFTER)),
            max: file.max.unwrap_or(DEFAULT_MAX),
        }
    }
}
