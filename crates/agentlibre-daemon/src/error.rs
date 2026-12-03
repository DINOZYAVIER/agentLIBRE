//! What can go wrong in the daemon: the core's errors, its socket, one
//! taken, a session or a transcriber it does not hold, audio it cannot read
//! (AGL-121, D66; AGL-131, D2).

use std::path::PathBuf;

use agentlibre_common::i18n::{Lang, Msg, m};
use agentlibre_common::tr;
use agentlibre_core::error::Error as CoreError;

/// The daemon's error: the core's, wrapped, and its own.
#[derive(Debug)]
pub enum Error {
    /// An error of the core, of a run or of the stores the daemon reads.
    Core(CoreError),
    /// The socket cannot be made, taken over or reached.
    Socket { detail: String },
    /// There is no runtime directory, so no place for the socket (D7).
    NoRuntime,
    /// Another daemon answers on the socket.
    Running { path: PathBuf },
    /// No session of that id is open in the daemon.
    NoSession { id: String },
    /// `--resume <id> --function <name>` of a session a client holds or
    /// whose turn runs (AGL-167, D7).
    SessionHeld { id: String },
    /// `transcribe` for a session that is not open in the daemon
    /// (AGL-076, D15; AGL-136, D1).
    NoTranscriber { id: String },
    /// `transcribe`'s audio is not base64.
    BadAudio,
    /// `DaemonRestart` of a daemon the user manager does not hold, so there
    /// is no unit to move (AGL-147, D3).
    NoUnit,
    /// The engine is parked (AGL-165, D7): a human's line, or a review's
    /// turn, asked while a flow of a plane stands in a parked state.
    EngineParked { plane: String, flow: String },
}

impl Error {
    /// The message of `self` in `lang`.
    pub fn message(&self, lang: Lang) -> String {
        match self {
            Self::Core(error) => error.message(lang),
            Self::Socket { detail } => tr!(lang, m::DAEMON_FAILED, detail = detail),
            Self::NoRuntime => tr!(lang, m::DAEMON_NO_RUNTIME).to_string(),
            Self::Running { path } => tr!(lang, RUNNING, path = path.display()),
            Self::NoSession { id } => tr!(lang, NO_SESSION, id = id),
            Self::SessionHeld { id } => tr!(lang, SESSION_HELD, id = id),
            Self::NoTranscriber { id } => tr!(lang, NO_TRANSCRIBER, id = id),
            Self::BadAudio => tr!(lang, BAD_AUDIO).to_string(),
            Self::NoUnit => tr!(lang, NO_UNIT).to_string(),
            Self::EngineParked { plane, flow } => tr!(lang, PARKED, plane = plane, flow = flow),
        }
    }
}

/// `Error::Running`.
const RUNNING: Msg = Msg {
    en: "another agl daemon answers on {path}",
    uk: "на {path} уже відповідає інший agl daemon",
};

/// `Error::NoSession`.
const NO_SESSION: Msg = Msg {
    en: "no session {id} is open in the daemon",
    uk: "сесія {id} не відкрита в демоні",
};

/// `Error::SessionHeld`.
const SESSION_HELD: Msg = Msg {
    en: "session {id} is open in another client or runs a turn: close its clients (/quit) first, then resume it with `--function`",
    uk: "сесія {id} відкрита в іншому клієнті або виконує хід: спершу закрий її клієнти (/quit), потім відкрий з `--function`",
};

/// `Error::NoTranscriber`.
const NO_TRANSCRIBER: Msg = Msg {
    en: "no session {id} is open in the daemon, to transcribe with its settings",
    uk: "сесія {id} не відкрита в демоні, щоб розпізнати з її налаштуваннями",
};

/// `Error::BadAudio`.
const BAD_AUDIO: Msg = Msg {
    en: "the audio is not base64",
    uk: "аудіо не в base64",
};

/// `Error::NoUnit`.
const NO_UNIT: Msg = Msg {
    en: "the daemon runs outside a user unit, so it cannot be restarted by itself",
    uk: "демон поза юнітом користувача, тож сам себе перезапустити не може",
};

/// `Error::EngineParked` (AGL-165, D7).
const PARKED: Msg = Msg {
    en: "the engine is parked by flow `{flow}` of plane `{plane}`; it says no until the flow lets it go",
    uk: "двиг припарковано flow `{flow}` площини `{plane}`; він каже «ні», доки flow не відпустить",
};

impl From<CoreError> for Error {
    fn from(source: CoreError) -> Error {
        Error::Core(source)
    }
}

/// A core module's own error is the core's, and so the daemon's.
macro_rules! from_core {
    ($($path:path),* $(,)?) => {
        $(impl From<$path> for Error {
            fn from(source: $path) -> Error {
                Error::Core(source.into())
            }
        })*
    };
}

from_core!(
    agentlibre_core::plane::error::Error,
    agentlibre_core::session::error::Error,
    agentlibre_core::engine::error::Error,
    agentlibre_core::function::error::Error,
    agentlibre_core::backend::error::Error,
    agentlibre_core::machine::error::Error,
    agentlibre_core::whisper::Error,
    agentlibre_core::media::Error,
    agentlibre_forge::forge::error::Error,
    agentlibre_forge::memory::Error,
    agentlibre_forge::Error,
    agentlibre_common::error::Error,
    agentlibre_common::programs::Error,
);
