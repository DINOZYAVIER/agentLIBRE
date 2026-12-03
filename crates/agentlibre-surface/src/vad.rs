//! The VAD of the dictation (AGL-171): Silero v6, a model of 2.3 MB
//! loaded once for the process and kept, listens to 32 ms frames and
//! gives the start of the voice and the end of a phrase, so that whisper
//! is asked at the boundaries and not by the clock (D1, D3). Where the
//! model is not, the dictation lives by the clock of AGL-169.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex, OnceLock};

use ort::session::Session;
use ort::value::TensorRef;

use agentlibre_common::i18n::{Lang, Msg};
use agentlibre_common::paths::Paths;
use agentlibre_common::settings::UserFile;
use agentlibre_common::tr;

/// The default model's name (D4): what `whisper.vad_model` names when it
/// does not say.
pub const MODEL: &str = "silero_vad_v6.onnx";
/// Its source, pinned to the version of the file (D4).
const SOURCE: Source = Source {
    url: "https://github.com/snakers4/silero-vad/raw/v6.0/src/silero_vad/data/silero_vad.onnx",
    sha256: "597d30b3ec076608d059477bb14cfeffdf951bf5cae370d38f65d33bbfe82004",
    size: 2_327_524,
};

/// Where a model comes from, and what it must be.
struct Source {
    url: &'static str,
    sha256: &'static str,
    size: u64,
}

/// A frame: 32 ms of 16 kHz mono, the window Silero v6 takes.
const FRAME: usize = 512;
const FRAME_MS: u64 = 32;
/// The samples of the frame before that go with a frame, as Silero's own
/// wrapper gives them at 16 kHz.
const CONTEXT: usize = 64;
/// The state tensor of the model, `[2, 1, 128]`.
const STATE: usize = 2 * 128;
/// The probability above which a frame is voice and below which it is
/// silence; between them the state holds.
const ON: f32 = 0.5;
const OFF: f32 = 0.35;
/// The tensor shapes of a hearing: one frame, and the state.
const SHAPE_FRAME: &[usize] = &[1, CONTEXT + FRAME];
const SHAPE_STATE: &[usize] = &[2, 1, STATE / 2];
/// How long the voice must hold before its start, and the silence before
/// the end of a phrase (D1, D3).
const SPEAK_MS: u64 = 500;
const SILENCE_MS: u64 = 600;

/// What the VAD saw since the last look, in milliseconds of the
/// recording.
#[derive(Debug, PartialEq)]
pub enum Event {
    /// The voice began here.
    Start(u64),
    /// The silence began here: the phrase ended before it.
    End(u64),
}

/// `Vad::load`: the model is not there or will not load, and the
/// dictation lives by the clock.
const CLOCK: Msg = Msg {
    en: "{detail}: dictation asks whisper by clock",
    uk: "{detail}: диктівка питає whisper за годинником",
};
/// `Vad::load`: the model of the settings is not on disk and comes now (D4).
const DOWN: Msg = Msg {
    en: "downloading {name} ({size})",
    uk: "завантаження {name} ({size})",
};

/// The state machine of the boundaries, apart from the model so that the
/// tests can feed it probabilities.
#[derive(Debug, Default)]
struct Sm {
    speaking: bool,
    voice_run: u64,
    voice_start: u64,
    silence_run: u64,
    silence_start: u64,
}

impl Sm {
    /// A frame of `FRAME_MS` starting at `t`, heard with probability `p`.
    fn frame(&mut self, t: u64, p: f32, events: &mut Vec<Event>) {
        if p > ON {
            if self.voice_run == 0 {
                self.voice_start = t;
            }
            self.voice_run += FRAME_MS;
            self.silence_run = 0;
            if !self.speaking && self.voice_run >= SPEAK_MS {
                self.speaking = true;
                events.push(Event::Start(self.voice_start));
            }
        } else if p < OFF {
            if self.silence_run == 0 {
                self.silence_start = t;
            }
            self.silence_run += FRAME_MS;
            self.voice_run = 0;
            if self.speaking && self.silence_run >= SILENCE_MS {
                self.speaking = false;
                events.push(Event::End(self.silence_start));
            }
        }
    }
}

/// The session of the model: made once for the process and kept for its
/// life — the model loaded in parallel with whisper (AGL-171, D3).
static SESSION: OnceLock<Result<Arc<Mutex<Session>>, String>> = OnceLock::new();

fn session(path: &Path) -> Result<Arc<Mutex<Session>>, String> {
    SESSION
        .get_or_init(|| -> Result<Arc<Mutex<Session>>, String> {
            static ENV: OnceLock<Result<Arc<ort::environment::Environment>, String>> = OnceLock::new();
            let env = ENV
                .get_or_init(|| ort::init().build().map(Arc::new).map_err(|e| e.to_string()))
                .clone()
                .map_err(|e| e.clone())?;
            Session::builder(env.as_ref())
                .and_then(|mut builder| builder.commit_from_file(path))
                .map(|session| Arc::new(Mutex::new(session)))
                .map_err(|e| e.to_string())
        })
        .clone()
        .map_err(|e| e.clone())
}

/// What gives a frame its probability of voice.
enum Model {
    /// The Silero session, and the state and the context it carries from
    /// frame to frame.
    Silero(Arc<Mutex<Session>>, Vec<f32>, Vec<f32>),
    /// The tests' model: a frame is voice when it is loud.
    #[cfg(test)]
    Loudness,
}

impl Model {
    fn probability(&mut self, frame: &[f32]) -> f32 {
        match self {
            Model::Silero(session, state, context) => {
                let input: Vec<f32> = context.iter().chain(frame).copied().collect();
                context.copy_from_slice(&frame[FRAME - CONTEXT..]);
                heard(session, state, &input).unwrap_or(0.0)
            }
            #[cfg(test)]
            Model::Loudness => {
                let mean = frame.iter().map(|s| s.abs()).sum::<f32>() / frame.len() as f32;
                if mean > 0.05 { 0.9 } else { 0.1 }
            }
        }
    }
}

/// The VAD of one recording: the Silero model, or nothing — the clock.
pub struct Vad {
    model: Option<Model>,
    /// The samples of no whole frame yet, and the millisecond of their
    /// first in the recording.
    carry: Vec<i16>,
    base_ms: u64,
    sm: Sm,
}

impl Vad {
    /// Today's clock: no boundaries, the voice always on (AGL-169).
    pub fn clock() -> Vad {
        Vad {
            model: None,
            carry: Vec::new(),
            base_ms: 0,
            sm: Sm::default(),
        }
    }

    /// A VAD of the tests that hears loud samples as voice.
    #[cfg(test)]
    pub(crate) fn loudness() -> Vad {
        Vad { model: Some(Model::Loudness), ..Vad::clock() }
    }

    /// The VAD of the settings (D4): `whisper.vad_model` of the weights
    /// folders, the default name fetched on first use; the clock when it
    /// is off, absent, or will not load — `say` tells which.
    pub fn load(paths: &Paths, lang: Lang, say: &mut dyn FnMut(&str)) -> Vad {
        let user = UserFile::load(&paths.settings_file()).unwrap_or_default();
        let name = match &user.whisper.vad_model {
            None => MODEL.to_string(),
            Some(name) if name.is_empty() => return Vad::clock(),
            Some(name) => name.clone(),
        };
        let dirs = std::iter::once(paths.models()).chain(user.models.iter().cloned());
        let path = match dirs.clone().find(|dir| dir.join(&name).is_file()) {
            Some(dir) => dir.join(&name),
            // The pinned fetch answers for the default name only; a name
            // of the human's own is theirs to place.
            None if name == MODEL => match fetch(&paths.models(), &SOURCE, lang, say) {
                Ok(path) => path,
                Err(detail) => {
                    say(&tr!(lang, CLOCK, detail = detail));
                    return Vad::clock();
                }
            },
            None => {
                say(&tr!(
                    lang,
                    CLOCK,
                    detail = format!("{name} is not in the weights folders")
                ));
                return Vad::clock();
            }
        };
        match session(&path) {
            Ok(s) => Vad { model: Some(Model::Silero(s, vec![0.0; STATE], vec![0.0; CONTEXT])), ..Vad::clock() },
            Err(detail) => {
                say(&tr!(lang, CLOCK, detail = detail));
                Vad::clock()
            }
        }
    }

    /// Whether it gives no boundaries and the voice is always on.
    pub fn is_clock(&self) -> bool {
        self.model.is_none()
    }

    /// The frames of the samples past `from_ms` of the recording: what
    /// the VAD saw since the last look.
    pub fn voice(&mut self, from_ms: u64, samples: &[i16]) -> Vec<Event> {
        let Some(model) = self.model.as_mut() else {
            return Vec::new();
        };
        if self.carry.is_empty() {
            self.base_ms = from_ms;
        }
        self.carry.extend_from_slice(samples);
        let mut events = Vec::new();
        let mut off = 0;
        while self.carry.len() - off >= FRAME {
            let t = self.base_ms + (off as u64) / 16;
            let frame: Vec<f32> = self.carry[off..off + FRAME]
                .iter()
                .map(|s| *s as f32 / 32768.0)
                .collect();
            off += FRAME;
            self.sm.frame(t, model.probability(&frame), &mut events);
        }
        self.carry.drain(..off);
        events
    }
}

/// One frame, its context before it, through the model; `None` when the
/// model fails, which the caller takes for silence.
fn heard(session: &Mutex<Session>, state: &mut Vec<f32>, frame: &[f32]) -> Option<f32> {
    let sr = [16_000i64];
    let mut session = session.lock().unwrap_or_else(|e| e.into_inner());
    let (p, next) = {
        let input = TensorRef::from_array_view((SHAPE_FRAME, frame)).ok()?;
        let st = TensorRef::from_array_view((SHAPE_STATE, state.as_slice())).ok()?;
        let rate = TensorRef::from_array_view(((), &sr[..])).ok()?;
        let out = session
            .run(ort::inputs!["input" => input, "state" => st, "sr" => rate])
            .ok()?;
        let p = out["output"]
            .try_extract_tensor::<f32>()
            .ok()
            .and_then(|(_, d)| d.first().copied())
            .unwrap_or(0.0);
        let (_, next) = out["stateN"].try_extract_tensor::<f32>().ok()?;
        (p, next.to_vec())
    };
    *state = next;
    Some(p)
}

/// The model of the source into `dir`: `curl` into a `.part`, its sha256
/// checked, and its name only after the check (D4); a `.part` that fails
/// is removed.
fn fetch(dir: &Path, source: &Source, lang: Lang, say: &mut dyn FnMut(&str)) -> Result<PathBuf, String> {
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let part = dir.join(format!("{MODEL}.part"));
    say(&tr!(lang, DOWN, name = MODEL, size = format!("{:.1} MB", source.size as f64 / 1e6)));
    let fetched = download(&part, source, lang);
    if fetched.is_err() {
        let _ = std::fs::remove_file(&part);
    }
    fetched?;
    std::fs::rename(&part, dir.join(MODEL)).map_err(|e| e.to_string())?;
    Ok(dir.join(MODEL))
}

/// The source into `part`, and its sha256 checked.
fn download(part: &Path, source: &Source, lang: Lang) -> Result<(), String> {
    let curl = agentlibre_common::programs::program("curl").map_err(|e| e.message(lang))?;
    let out = Command::new(curl)
        .args(["--fail", "--silent", "--show-error", "--location", "--output"])
        .arg(part)
        .arg(source.url)
        .output()
        .map_err(|e| e.to_string())?;
    if !out.status.success() {
        return Err(format!("curl: {}", String::from_utf8_lossy(&out.stderr).trim()));
    }
    let sha = agentlibre_common::programs::program("sha256sum").map_err(|e| e.message(lang))?;
    let out = Command::new(sha).arg(part).output().map_err(|e| e.to_string())?;
    let got = String::from_utf8_lossy(&out.stdout);
    if got.split(' ').next() != Some(source.sha256) {
        return Err(format!("the sha256 of the downloaded {MODEL} is not the pinned one"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A second of silence, a second of voice, 1.2 s of silence, a
    /// second of voice: one start, one end, one start.
    #[test]
    fn phrases_begin_with_the_voice_and_end_with_the_silence() {
        let mut sm = Sm::default();
        let mut events = Vec::new();
        let feed = |sm: &mut Sm, events: &mut Vec<Event>, from: u64, p: f32| {
            let mut t = from;
            while t < from + 1000 {
                sm.frame(t, p, events);
                t += FRAME_MS;
            }
        };
        feed(&mut sm, &mut events, 0, 0.1);
        feed(&mut sm, &mut events, 1000, 0.9);
        feed(&mut sm, &mut events, 2000, 0.1);
        feed(&mut sm, &mut events, 3200, 0.9);
        assert_eq!(
            events,
            vec![Event::Start(1000), Event::End(2000), Event::Start(3200)]
        );
    }

    /// A voice of less than `SPEAK_MS` — a cough — is no phrase.
    #[test]
    fn a_voice_too_short_is_nothing() {
        let mut sm = Sm::default();
        let mut events = Vec::new();
        sm.frame(0, 0.9, &mut events);
        sm.frame(FRAME_MS, 0.9, &mut events);
        sm.frame(2 * FRAME_MS, 0.1, &mut events);
        assert!(events.is_empty());
    }

    /// Between the thresholds the state holds: neither run grows, so a
    /// wavering voice neither starts nor ends.
    #[test]
    fn the_band_between_the_thresholds_holds() {
        let mut sm = Sm::default();
        let mut events = Vec::new();
        for t in 0..40 {
            sm.frame(t * FRAME_MS, 0.42, &mut events);
        }
        assert!(events.is_empty());
        assert!(!sm.speaking);
    }

    /// A download whose sha256 is not the pinned one leaves no model and
    /// no `.part`; one that matches is the model (D4).
    #[test]
    fn the_download_keeps_only_the_pinned_file() {
        let tmp = std::env::temp_dir().join(format!("agl-vad-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).unwrap();
        let origin = tmp.join("origin.onnx");
        std::fs::write(&origin, b"not silero").unwrap();
        let url: &'static str = Box::leak(format!("file://{}", origin.display()).into_boxed_str());
        let dir = tmp.join("models");
        let mut said = Vec::new();
        let bad = Source { url, sha256: SOURCE.sha256, size: 10 };
        let err = fetch(&dir, &bad, Lang::En, &mut |line| said.push(line.to_string())).unwrap_err();
        assert!(err.contains("sha256"), "{err}");
        assert!(!dir.join(MODEL).exists() && !dir.join(format!("{MODEL}.part")).exists());
        assert_eq!(said, ["downloading silero_vad_v6.onnx (0.0 MB)"]);
        // The sha256 of b"not silero".
        let good = Source {
            url,
            sha256: "e73a5ca5e2b142a6bd2e52b5d8b5fdafdb234af637596899b274b5323db68d63",
            size: 10,
        };
        let path = fetch(&dir, &good, Lang::En, &mut |_| {}).unwrap();
        assert_eq!(path, dir.join(MODEL));
        assert_eq!(std::fs::read(&path).unwrap(), b"not silero");
        assert!(!dir.join(format!("{MODEL}.part")).exists());
        std::fs::remove_dir_all(&tmp).unwrap();
    }
}
