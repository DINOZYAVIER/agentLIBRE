//! The dictation of a surface (AGL-016; AGL-127, D2, D4; AGL-169): what
//! turns a recording into text by the daemon's whisper, and the live text
//! that whisper hears while the human speaks, by LocalAgreement (AGL-169,
//! D5): the unconfirmed stretch of the recording is heard again every few
//! seconds, and the words two hearings in a row agree on are confirmed.

use std::sync::mpsc::{self, Receiver, Sender as MpscSender};
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use agentlibre_common::i18n::Lang;
use agentlibre_common::paths::Paths;
use agentlibre_common::settings::UserFile;
use agentlibre_proto::{self as proto, Reply, Request, Word};

use crate::Error;
use crate::daemon::connect;
use crate::record::{self, Recording};
use crate::vad::{Event, Vad};

/// What whisper heard in an audio: its text and the words with their times
/// within it (AGL-169, D3); a model that hears gives no words.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Heard {
    pub text: String,
    pub words: Vec<Word>,
}

/// What the voice input needs of whisper (AGL-016; AGL-127, D2): the
/// daemon's, over the socket.
pub trait Dictation: Send + Sync {
    /// Whether whisper is set up for this project; the error says what is
    /// missing, before the human speaks.
    fn ready(&self) -> Result<(), Error>;
    /// Brings the server up; returns when it answers (D6).
    fn warm_up(&self, say: &mut dyn FnMut(&str)) -> Result<(), Error>;
    /// What a 16 kHz mono WAV says, `prompt` the tail of the text heard
    /// before it when it is the rest of a longer speech (AGL-169, D5).
    fn transcribe(
        &self,
        wav: &[u8],
        prompt: Option<&str>,
        say: &mut dyn FnMut(&str),
    ) -> Result<Heard, Error>;
}

/// How often the unconfirmed stretch is heard again, at the least
/// (AGL-169, D5): a hearing costs whisper about two seconds on the CPU
/// however short its audio.
pub const HEAR_EVERY: Duration = Duration::from_millis(2500);

/// The step of hearings while nothing is confirmed yet, so the first words
/// land early: measured 2026-12-03 with whisper on the GPU, the first
/// confirmed word came at +1.5 s against +3.9 s at the steady 2.5 s, and
/// the short step lasts only until that confirmation.
const HEAR_EVERY_FIRST: Duration = Duration::from_millis(1000);

/// The step of the next hearing: the short one before the first
/// confirmation, `every` after; never longer than `every`.
fn step(every: Duration, confirmed: bool) -> Duration {
    if confirmed {
        every
    } else {
        every.min(HEAR_EVERY_FIRST)
    }
}

/// The step of hearings of the settings: `whisper.hear_every` seconds,
/// `HEAR_EVERY` when it is unset or the settings cannot be read.
pub fn hear_every(paths: &Paths) -> Duration {
    UserFile::load(&paths.settings_file())
        .ok()
        .and_then(|user| user.whisper.hear_every)
        .map_or(HEAR_EVERY, Duration::from_secs)
}

/// The stretch heard again is cut at a confirmed word once it holds this
/// much, so that a hearing stays within whisper's 30 s window (D5).
const TRIM_MS: u64 = 15_000;

/// How much silence before the voice a stretch keeps, so the first word
/// is heard whole.
const LEAD_MS: u64 = 300;

/// How much of the confirmed text goes with a hearing as its prompt.
const PROMPT_CHARS: usize = 200;

/// How much silence past a found edge goes into the phrase's window, so
/// the last word is heard whole (AGL-171, D1).
const TAIL_MS: u64 = 200;

/// A word as two hearings compare it: lowercase, bare of punctuation,
/// which two hearings of the same syllable rarely agree on otherwise.
fn norm(word: &str) -> String {
    word.chars().filter(|c| c.is_alphanumeric()).flat_map(|c| c.to_lowercase()).collect()
}

/// The words of a text, joined.
fn join(words: &[Word]) -> String {
    words.iter().map(|word| word.text.as_str()).collect::<Vec<_>>().join(" ")
}

/// LocalAgreement-2 (whisper_streaming, Macháček et al. 2023; AGL-169, D5):
/// the confirmed words, the start of the stretch still to be heard, and
/// the words the last hearing gave past the confirmed. Times are
/// milliseconds of the recording.
#[derive(Debug, Default)]
pub struct Live {
    confirmed: Vec<Word>,
    tail: Vec<Word>,
    start: u64,
}

impl Live {
    /// Where the stretch still to be heard starts.
    pub fn start(&self) -> u64 {
        self.start
    }

    /// Whether any word is confirmed yet: before the first one the hearings
    /// come at the short step (`step`).
    pub fn has_confirmed(&self) -> bool {
        !self.confirmed.is_empty()
    }

    /// The confirmed text and the tail that may still change (D6).
    pub fn text(&self) -> (String, String) {
        (join(&self.confirmed), join(&self.tail))
    }

    /// The last characters of the confirmed text: the prompt of the next
    /// hearing.
    pub fn prompt(&self) -> Option<String> {
        let text = join(&self.confirmed);
        let skip = text.chars().count().saturating_sub(PROMPT_CHARS);
        let prompt: String = text.chars().skip(skip).collect();
        (!prompt.is_empty()).then_some(prompt)
    }

    /// The words of a hearing of the stretch from `offset`, placed in the
    /// recording; those over the confirmed already are left out: by their
    /// time, and, on the seam, the run of up to five words that repeats
    /// the confirmed end.
    fn fresh(&self, offset: u64, words: &[Word]) -> Vec<Word> {
        let last = self.confirmed.last().map_or(0, |word| word.end_ms as u64);
        let mut fresh: Vec<Word> = words
            .iter()
            .map(|word| Word {
                text: word.text.clone(),
                start_ms: (offset + word.start_ms as u64) as u32,
                end_ms: (offset + word.end_ms as u64) as u32,
            })
            .filter(|word| word.start_ms as u64 + 100 > last)
            .collect();
        if let Some(first) = fresh.first()
            && (first.start_ms as u64) < last + 1000
        {
            let cap = self.confirmed.len().min(fresh.len()).min(5);
            for n in (1..=cap).rev() {
                let old = &self.confirmed[self.confirmed.len() - n..];
                if old.iter().map(|w| norm(&w.text)).eq(fresh[..n].iter().map(|w| norm(&w.text))) {
                    fresh.drain(..n);
                    break;
                }
            }
        }
        fresh
    }

    /// A hearing of the stretch from `offset`, whose end is `now` in the
    /// recording: the words it agrees on with the hearing before, from the
    /// first, are confirmed; the rest is the tail. A stretch that holds
    /// `TRIM_MS` is cut at the last confirmed word.
    pub fn hear(&mut self, offset: u64, words: &[Word], now: u64) {
        let fresh = self.fresh(offset, words);
        // A hearing that gave no word past the confirmed answers nothing
        // for the stretch — whisper often hears silence in a short one.
        // The tail of the hearing before stands until a hearing speaks.
        if fresh.is_empty() {
            return;
        }
        let agreed = fresh
            .iter()
            .zip(&self.tail)
            .take_while(|(new, old)| norm(&new.text) == norm(&old.text))
            .count();
        let mut fresh = fresh.into_iter();
        self.confirmed.extend(fresh.by_ref().take(agreed));
        self.tail = fresh.collect();
        if now.saturating_sub(self.start) >= TRIM_MS
            && let Some(last) = self.confirmed.last()
        {
            self.start = self.start.max(last.end_ms as u64);
        }
    }

    /// The last hearing, at the end of the recording: all its words are
    /// confirmed (D6).
    pub fn close(&mut self, offset: u64, words: &[Word]) {
        let fresh = self.fresh(offset, words);
        self.confirmed.extend(fresh);
        self.tail.clear();
    }

    /// A phrase at its found edge (AGL-171, D1): the window from
    /// `offset`, heard once, is confirmed whole, and the stretch to be
    /// heard starts past `edge`.
    pub fn flush(&mut self, offset: u64, words: &[Word], edge: u64) {
        let fresh = self.fresh(offset, words);
        self.confirmed.extend(fresh);
        self.tail.clear();
        self.start = self.start.max(edge);
    }

    /// The stretch starts at `to` at the latest: the silence before the
    /// voice is not heard.
    pub fn advance(&mut self, to: u64) {
        self.start = self.start.max(to);
    }

    /// The stretch holds no voice up to `to`: it starts there; a tail
    /// heard in silence was whisper's invention.
    pub fn skip(&mut self, to: u64) {
        self.advance(to);
        self.tail.clear();
    }
}

/// A hearing asked of the worker: the WAV of the stretch, where it starts
/// and ends in the recording, and the prompt.
struct Ask {
    wav: Vec<u8>,
    offset: u64,
    end: u64,
    prompt: Option<String>,
    /// The edge of a phrase found by the VAD: what this hearing gives is
    /// confirmed whole at it (AGL-171, D1).
    edge: Option<u64>,
}

/// The live dictation of one recording (AGL-169, D5, D6; AGL-171): a
/// thread asks whisper one hearing at a time; `tick`, called often, feeds
/// the VAD, takes the answers and asks the next hearing — at a phrase's
/// edge at once (D1), else by the clock while the voice runs (D3);
/// `finish` hears the rest.
pub struct LiveDictation {
    dictation: Arc<dyn Dictation>,
    live: Live,
    /// The VAD of the boundaries, or the clock (AGL-171, D3).
    vad: Vad,
    /// How many samples of the recording the VAD has heard.
    fed: usize,
    /// The VAD says the voice runs.
    voice: bool,
    /// A phrase ended at this millisecond and waits for its hearing.
    edge: Option<u64>,
    asks: Option<MpscSender<Ask>>,
    answers: Receiver<(Ask, Result<Heard, Error>)>,
    /// A hearing is out.
    busy: bool,
    asked: Option<Instant>,
    /// The steady step of hearings (AGL-169, D5); before the first
    /// confirmation the step is the short one of `step`.
    hear_every: Duration,
    /// A hearing failed, or came without words: the live text cannot
    /// answer for the recording, the whole is heard at the end (D6).
    failed: bool,
    _thread: JoinHandle<()>,
}

impl LiveDictation {
    /// Starts the worker with the human's VAD; `warm` is the server being
    /// brought up, waited for before the first hearing.
    pub fn start(
        dictation: Arc<dyn Dictation>,
        warm: Option<JoinHandle<Result<(), Error>>>,
        vad: Vad,
    ) -> LiveDictation {
        let clock = vad.is_clock();
        let (asks, asked) = mpsc::channel::<Ask>();
        let (tell, answers) = mpsc::channel();
        let worker = dictation.clone();
        let thread = thread::spawn(move || {
            if let Some(warm) = warm {
                let _ = warm.join();
            }
            for ask in asked.iter() {
                let heard = worker.transcribe(&ask.wav, ask.prompt.as_deref(), &mut |_| {});
                if tell.send((ask, heard)).is_err() {
                    break;
                }
            }
        });
        LiveDictation {
            dictation,
            live: Live::default(),
            vad,
            fed: 0,
            // The clock of AGL-169 always hears; with the VAD the first
            // hearing waits for its Start.
            voice: clock,
            edge: None,
            asks: Some(asks),
            answers,
            busy: false,
            asked: None,
            hear_every: HEAR_EVERY,
            failed: false,
            _thread: thread,
        }
    }

    /// The steady step of hearings, from `whisper.hear_every`
    /// (see the function of that name).
    pub fn hear_every(mut self, every: Duration) -> LiveDictation {
        self.hear_every = every;
        self
    }

    /// A hearing's answer into the live text.
    fn take(&mut self, ask: Ask, heard: Result<Heard, Error>) {
        self.busy = false;
        match heard {
            Ok(heard) if heard.words.is_empty() && !heard.text.trim().is_empty() => self.failed = true,
            Ok(heard) => match ask.edge {
                Some(edge) => self.live.flush(ask.offset, &heard.words, edge),
                None => self.live.hear(ask.offset, &heard.words, ask.end),
            },
            Err(_) => self.failed = true,
        }
    }

    /// Sends a hearing when the worker stands.
    fn send(&mut self, ask: Ask) {
        if let Some(asks) = &self.asks
            && asks.send(ask).is_ok()
        {
            self.busy = true;
            self.asked = Some(Instant::now());
        }
    }

    /// Takes the answers come, feeds the VAD, and asks the next hearing:
    /// at a phrase's edge at once (AGL-171, D1), else by the clock while
    /// the voice runs (D3); the live text `(confirmed, tail)` when it
    /// changed.
    pub fn tick(&mut self, recording: &mut dyn Recording) -> Option<(String, String)> {
        let mut changed = false;
        while let Ok((ask, heard)) = self.answers.try_recv() {
            self.take(ask, heard);
            changed = true;
        }
        let now = recording.pull()?;
        // The VAD hears what came since the last look (AGL-171, D3).
        if !self.vad.is_clock() {
            let pcm = recording.pcm();
            if pcm.len() > self.fed {
                let from = self.fed as u64 / 16;
                for event in self.vad.voice(from, &pcm[self.fed..]) {
                    match event {
                        // A phrase whose edge waits for its hearing keeps
                        // its window: the next voice does not move it.
                        Event::Start(ms) => {
                            self.voice = true;
                            self.asked = None;
                            if self.edge.is_none() {
                                self.live.advance(ms.saturating_sub(LEAD_MS));
                            }
                        }
                        // Between phrases no hearing leaves (D3).
                        Event::End(ms) => {
                            self.voice = false;
                            self.edge = Some(ms);
                        }
                    }
                }
                self.fed = pcm.len();
            }
        }
        if self.busy || self.failed {
            return changed.then(|| self.live.text());
        }
        // A phrase ended: its window, silence past the edge left out, is
        // heard at once and confirmed whole (D1).
        if let Some(silence) = self.edge.take() {
            let offset = self.live.start();
            let edge = (silence + TAIL_MS).min(now);
            if edge > offset {
                self.send(Ask {
                    wav: recording.audio_range(offset, edge),
                    offset,
                    end: edge,
                    prompt: self.live.prompt(),
                    edge: Some(edge),
                });
                return changed.then(|| self.live.text());
            }
        }
        if self.asked.is_some_and(|at| {
            at.elapsed() < step(self.hear_every, self.live.has_confirmed())
        }) {
            return changed.then(|| self.live.text());
        }
        if self.vad.is_clock() {
            match recording.voiced_from(self.live.start()) {
                None => {
                    if !self.live.text().1.is_empty() {
                        changed = true;
                    }
                    self.live.skip(now);
                }
                Some(voice) => {
                    self.live.advance(voice.saturating_sub(LEAD_MS));
                    let offset = self.live.start();
                    self.send(Ask {
                        wav: recording.audio_from(offset),
                        offset,
                        end: now,
                        prompt: self.live.prompt(),
                        edge: None,
                    });
                }
            }
        } else if self.voice {
            // The voice runs without a pause: the clock of AGL-169 keeps
            // the live text growing (D3).
            let offset = self.live.start();
            self.send(Ask {
                wav: recording.audio_from(offset),
                offset,
                end: now,
                prompt: self.live.prompt(),
                edge: None,
            });
        }
        changed.then(|| self.live.text())
    }

    /// The text of the recording whose whole is `wav`: the answer out
    /// waited for, the rest heard once and confirmed (D6); `None` when a
    /// hearing failed and the whole must be heard instead.
    pub fn finish(mut self, wav: &[u8]) -> Option<String> {
        self.asks = None;
        if self.busy {
            let (ask, heard) = self.answers.recv().ok()?;
            self.take(ask, heard);
        }
        if self.failed {
            return None;
        }
        let samples = record::samples_of(wav);
        if let Some(voice) = record::first_voice(&samples, self.live.start()) {
            self.live.advance(voice.saturating_sub(LEAD_MS));
            let offset = self.live.start();
            let from = ((offset * 16) as usize).min(samples.len());
            let rest = record::wav16k(&samples[from..]);
            let heard = self.dictation.transcribe(&rest, self.live.prompt().as_deref(), &mut |_| {}).ok()?;
            if heard.words.is_empty() && !heard.text.trim().is_empty() {
                return None;
            }
            self.live.close(offset, &heard.words);
        } else {
            self.live.skip(samples.len() as u64 / 16);
        }
        Some(self.live.text().0)
    }
}

/// The REPL's voice by the daemon's transcription (D15), on a connection
/// of its own.
pub struct RemoteVoice {
    pub paths: Paths,
    pub session: String,
    pub lang: Lang,
}

impl Dictation for RemoteVoice {
    fn ready(&self) -> Result<(), Error> {
        Ok(())
    }

    fn warm_up(&self, _say: &mut dyn FnMut(&str)) -> Result<(), Error> {
        Ok(())
    }

    fn transcribe(
        &self,
        wav: &[u8],
        prompt: Option<&str>,
        _say: &mut dyn FnMut(&str),
    ) -> Result<Heard, Error> {
        let client = connect(&self.paths, false, self.lang, true)?;
        let request = Request::Transcribe {
            session: self.session.clone(),
            audio: proto::Attached {
                number: 1,
                kind: proto::MediaKind::Audio,
                name: "voice.wav".into(),
                ext: "wav".into(),
                base64: proto::base64::encode(wav),
            },
            prompt: prompt.map(str::to_owned),
        };
        match client.ask(&request, &mut |_| {})? {
            Reply::Transcribed { text, words } => Ok(Heard { text, words }),
            reply => Err(agentlibre_client::Error::Daemon {
                detail: format!("an unexpected reply: {reply:?}"),
            }
            .into()),
        }
    }
}

#[cfg(test)]
mod tests;
