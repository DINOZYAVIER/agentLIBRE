//! `whisper` of a settings file (AGL-014, D22).

use std::path::Path;

use super::check_weights_name;
use super::server::is_http_url;
use crate::error::Error;
use crate::settings::error::Error as SettingsError;
use crate::nix::Section;

/// `whisper` of a settings file, the user's or the project's
/// (AGL-014, D22): the whisper.cpp server that turns an audio into text
/// when the model does not hear it. A key that is not set is `None`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct WhisperFile {
    pub url: Option<String>,
    /// A weights file (AGL-039, D24): a file name in the weights folders
    /// or an absolute path.
    pub model: Option<String>,
    /// The VAD model of the dictation (AGL-171, D4): a file name in the
    /// weights folders; empty — no VAD, the dictation asks by clock.
    pub vad_model: Option<String>,
    /// More whisper-server arguments.
    pub args: Option<Vec<String>>,
    /// How often the live dictation hears the unconfirmed stretch again,
    /// in seconds (AGL-169, D5): unset is the built-in 2.5 s.
    pub hear_every: Option<u64>,
    /// The certificate of the CA of an `https://` server (AGL-058, D12).
    pub private_ca: Option<String>,
}

impl WhisperFile {
    const KEYS: &'static [&'static str] =
        &["url", "model", "vad_model", "args", "hear_every", "private_ca"];

    pub fn parse(section: Option<Section>, path: &Path) -> Result<WhisperFile, Error> {
        let Some(mut whisper) = section else {
            return Ok(WhisperFile::default());
        };
        whisper.check_keys(Self::KEYS)?;
        let url = whisper.string("url")?;
        if let Some(url) = &url
            && !is_http_url(url)
        {
            return Err(SettingsError::UnsupportedUrl {
                path: path.into(),
                url: url.clone(),
            }
            .into());
        }
        let model = whisper.string("model")?;
        if let Some(model) = &model {
            check_weights_name(model)?;
        }
        let vad_model = whisper.string("vad_model")?;
        if let Some(vad_model) = &vad_model {
            check_weights_name(vad_model)?;
        }
        // A hearing of less than a second apart is a spinning GPU, not a
        // fresher text.
        let hear_every = match whisper.integer("hear_every")? {
            None => None,
            Some(secs) if secs < 1 => {
                return Err(SettingsError::NotPositive {
                    path: path.into(),
                    key: whisper.key("hear_every"),
                }
                .into());
            }
            Some(secs) => Some(secs as u64),
        };
        Ok(WhisperFile {
            url,
            model,
            vad_model,
            args: whisper.strings("args")?,
            hear_every,
            private_ca: super::server::read_private_ca(&mut whisper)?,
        })
    }

    pub fn is_empty(&self) -> bool {
        *self == WhisperFile::default()
    }

    /// The keys set here, the others from `defaults`; `args` is replaced
    /// as a whole (AGL-015, D11).
    pub fn over(&self, defaults: &WhisperFile) -> WhisperFile {
        WhisperFile {
            url: self.url.clone().or_else(|| defaults.url.clone()),
            model: self.model.clone().or_else(|| defaults.model.clone()),
            vad_model: self.vad_model.clone().or_else(|| defaults.vad_model.clone()),
            args: self.args.clone().or_else(|| defaults.args.clone()),
            hear_every: self.hear_every.or(defaults.hear_every),
            private_ca: self.private_ca.clone().or_else(|| defaults.private_ca.clone()),
        }
    }
}
