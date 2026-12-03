//! The voice of the chat, as the REPL's (AGL-016, AGL-122, AGL-123; AGL-128,
//! D2): Ctrl-R records the microphone and sends the text, Alt-R records and
//! asks, the text going into the field; Alt-R over a recording flips the
//! two, Ctrl-R ends it. The daemon transcribes the recording with the
//! session's whisper (AGL-127, D4; AGL-136), which hears it while the human
//! speaks: the live text grows in the field (AGL-169, D5, D8).

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;

use agentlibre_common::i18n::Lang;
use agentlibre_common::paths::Paths;
use agentlibre_surface::dictation::{Dictation, LiveDictation, RemoteVoice};
use agentlibre_surface::record::{self, Recording};
use agentlibre_surface::vad::Vad;

/// What the text of a dictation does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    /// Ctrl-R: it is sent (AGL-123, D1).
    Send,
    /// Alt-R: it goes into the field, to be read first.
    Ask,
}

/// A recording under way.
struct Under {
    recording: Box<dyn Recording>,
    mode: Mode,
    /// Whisper hearing it as it grows, when there is a session to hear it.
    live: Option<LiveDictation>,
}

/// A recording ended: its WAV, and the live hearing of it.
pub struct Stopped {
    wav: Vec<u8>,
    live: Option<LiveDictation>,
}

/// The microphone of the window.
#[derive(Default, Clone)]
pub struct Voice {
    under: Rc<RefCell<Option<Under>>>,
}

/// What a press of Ctrl-R or Alt-R did.
pub enum Press {
    /// A recording began, in this mode.
    Started(Mode),
    /// Alt-R over a recording: its mode now.
    Flipped(Mode),
    /// Ctrl-R ended the recording, and what its text does.
    Stopped(Stopped, Mode),
    /// It failed: the error, said.
    Failed(String),
}

impl Voice {
    /// A press of Ctrl-R (`alt` false) or Alt-R. A new recording lasts at
    /// most `limit` seconds; with the session `live` whisper hears it as it
    /// goes.
    pub fn press(&self, alt: bool, limit: u32, live: Option<String>, lang: Lang) -> Press {
        let mut slot = self.under.borrow_mut();
        if let Some(under) = slot.as_mut() {
            if alt {
                under.mode = if under.mode == Mode::Ask { Mode::Send } else { Mode::Ask };
                return Press::Flipped(under.mode);
            }
            let under = slot.take().expect("a recording");
            return match under.recording.stop() {
                Ok(wav) => Press::Stopped(Stopped { wav, live: under.live }, under.mode),
                Err(error) => Press::Failed(error.message(lang)),
            };
        }
        let mode = if alt { Mode::Ask } else { Mode::Send };
        // With a session the recording is live (AGL-169, D5); one that
        // cannot be falls back to the plain recording.
        let dictation = live.and_then(|session| {
            let paths = Paths::from_env(|name| std::env::var_os(name)).ok()?;
            Some(Arc::new(RemoteVoice { paths, session, lang }) as Arc<dyn Dictation>)
        });
        let (recording, live) = match dictation {
            Some(dictation) => match record::start_live(limit) {
                Ok(recording) => {
                    // The VAD of the settings, its session kept across
                    // recordings (AGL-171, D3); the field says nothing. The
                    // step of hearings is `whisper.hear_every` too.
                    let (vad, every) = match Paths::from_env(|name| std::env::var_os(name)) {
                        Ok(paths) => (
                            Vad::load(&paths, lang, &mut |_| {}),
                            agentlibre_surface::dictation::hear_every(&paths),
                        ),
                        Err(_) => (
                            Vad::clock(),
                            agentlibre_surface::dictation::HEAR_EVERY,
                        ),
                    };
                    (
                        Ok(recording),
                        Some(LiveDictation::start(dictation, None, vad).hear_every(every)),
                    )
                }
                Err(_) => (record::start(limit), None),
            },
            None => (record::start(limit), None),
        };
        match recording {
            Ok(recording) => {
                *slot = Some(Under { recording, mode, live });
                Press::Started(mode)
            }
            Err(error) => Press::Failed(error.message(lang)),
        }
    }

    /// Whether a recording is under way.
    pub fn recording(&self) -> bool {
        self.under.borrow().is_some()
    }

    /// The live text, the confirmed and the tail as one (D8), when it
    /// changed since the last look.
    pub fn draft(&self) -> Option<String> {
        let mut slot = self.under.borrow_mut();
        let under = slot.as_mut()?;
        let (confirmed, tail) = under.live.as_mut()?.tick(&mut *under.recording)?;
        Some(match (confirmed.is_empty(), tail.is_empty()) {
            (false, false) => format!("{confirmed} {tail}"),
            _ => format!("{confirmed}{tail}"),
        })
    }
}

/// The text of a recording ended: the rest heard by its live hearing
/// (AGL-169, D6), or else the whole by the daemon's transcription of the
/// session `session`; it waits for the daemon, so it runs off the window's
/// thread.
pub fn transcribe(stopped: Stopped, session: String, lang: Lang) -> Result<String, String> {
    let Stopped { wav, live } = stopped;
    if let Some(text) = live.and_then(|live| live.finish(&wav)) {
        return Ok(text);
    }
    let paths = Paths::from_env(|name| std::env::var_os(name)).map_err(|error| error.message(lang))?;
    let voice = RemoteVoice { paths, session, lang };
    voice.transcribe(&wav, None, &mut |_| {}).map(|heard| heard.text).map_err(|error| error.message(lang))
}
