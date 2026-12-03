//! The voice input of the interactive session (AGL-016): Ctrl-R records
//! the microphone, the second press stops, the model when it hears
//! (AGL-051), or else whisper, turns the recording into text and the text
//! goes into the input line (D2, D3). It works while a turn runs (D7).
//! AGL-123 adds the send mode: Alt-R starts a dictation that asks instead
//! of sending, and upgrades the live one; Ctrl-R auto-sends the transcript.
//! AGL-169: whisper hears the recording while the human speaks, the
//! confirmed text and the tail growing over the dock (D5, D6).

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use super::dock::{Dock, SendMode, VoiceLabel};
use super::editor::Outcome;
use super::term::Key;
use super::card::notice_lines;
use super::transcript::Screen;
use super::Notice;
use agentlibre_surface::Error;
use agentlibre_surface::dictation::{Dictation, LiveDictation};
use agentlibre_surface::vad::Vad;
use agentlibre_common::i18n::{Lang, m};
use agentlibre_surface::record::Recording;
use crate::theme::Theme;
use agentlibre_common::tr;

/// How often a recording is looked at: its time is shown and its end at
/// the limit is seen.
const WATCH: Duration = Duration::from_millis(100);

/// Starts a recording of at most the given number of seconds.
pub type Recorder = Box<dyn Fn(u32) -> Result<Box<dyn Recording>, agentlibre_surface::Error> + Send + Sync>;

/// Makes the VAD for one recording (AGL-171): the model of the settings,
/// or the clock when it is not; `say` tells of the model and its fails.
pub type VadMaker = Box<dyn Fn(&mut dyn FnMut(&str)) -> Vad + Send + Sync>;

/// Queues an auto-sent transcript (AGL-123, D1).
pub type Sender = Arc<dyn Fn(String) + Send + Sync>;

struct Active {
    recording: Box<dyn Recording>,
    since: Instant,
    /// The server being brought up while the human speaks (D6).
    warm: Option<JoinHandle<Result<(), Error>>>,
    /// Tells a recording from the next one, for the thread that watches.
    id: u64,
    /// Whisper hearing the recording as it grows (AGL-169, D5); `None`
    /// when the live recorder could not start.
    live: Option<LiveDictation>,
}

enum State {
    Idle,
    Recording(Box<Active>),
    Transcribing,
}

pub struct VoiceInput {
    dock: Arc<Dock>,
    dictation: Arc<dyn Dictation>,
    recorder: Recorder,
    /// The live recorder (AGL-169, D5).
    recorder_live: Recorder,
    /// The VAD of the boundaries (AGL-171).
    vad: VadMaker,
    /// The steady step of the live hearings (AGL-169, D5): the seconds of
    /// `whisper.hear_every`.
    hear_every: Duration,
    /// The longest recording, in seconds (D5).
    limit: u32,
    lang: Lang,
    theme: Theme,
    /// Whether the live dictation asks before sending (AGL-123, D1, D2).
    ask: AtomicBool,
    /// The callback that queues an auto-send message (AGL-123, D1).
    send: Mutex<Option<Sender>>,
    state: Mutex<State>,
    next_id: Mutex<u64>,
}

impl VoiceInput {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        dock: Arc<Dock>,
        dictation: Arc<dyn Dictation>,
        recorder: Recorder,
        recorder_live: Recorder,
        vad: VadMaker,
        hear_every: Duration,
        limit: u32,
        lang: Lang,
        theme: Theme,
    ) -> VoiceInput {
        VoiceInput {
            dock,
            dictation,
            recorder,
            recorder_live,
            vad,
            hear_every,
            limit,
            lang,
            theme,
            ask: AtomicBool::new(false),
            send: Mutex::new(None),
            state: Mutex::new(State::Idle),
            next_id: Mutex::new(0),
        }
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn notice(&self, text: &str, kind: Notice) {
        let columns = self.dock.columns();
        self.dock
            .print(&notice_lines(&self.theme, text, columns, kind.role()));
    }

    /// Whether a recording is going.
    pub fn recording(&self) -> bool {
        matches!(*self.lock(), State::Recording(_))
    }

    /// The dictation key of `mode` (AGL-123, D1, D2, D11): from idle Ctrl-R
    /// starts auto, Alt-R starts ask; Ctrl-R always stops the recording;
    /// Alt-R flips the live dictation's mode, both ways, recording or
    /// transcribing.
    pub fn press(self: &Arc<Self>, mode: SendMode) {
        let recording = matches!(&*self.lock(), State::Recording(_));
        if recording {
            return match mode {
                SendMode::Auto => self.finish(),
                SendMode::Ask => self.flip_mode(),
            };
        }
        if matches!(&*self.lock(), State::Transcribing) {
            // The text is still being made: only the flip reaches it (D11).
            if matches!(mode, SendMode::Ask) {
                self.flip_mode();
            }
            return;
        }
        self.start(mode);
    }

    /// Alt-R over a live dictation: its mode flips, ask ⇄ auto
    /// (AGL-123, D11).
    fn flip_mode(self: &Arc<Self>) {
        let ask = !self.ask.load(Ordering::Relaxed);
        self.ask.store(ask, Ordering::Relaxed);
        let mode = if ask { SendMode::Ask } else { SendMode::Auto };
        let label = match &*self.lock() {
            State::Recording(active) => {
                Some(VoiceLabel::Recording(active.since.elapsed().as_secs(), mode))
            }
            State::Transcribing => Some(VoiceLabel::Transcribing(mode)),
            State::Idle => None,
        };
        self.dock.set_voice(label);
    }

    fn start(self: &Arc<Self>, mode: SendMode) {
        self.ask.store(matches!(mode, SendMode::Ask), Ordering::Relaxed);
        // What takes the recording must be set up: told before the human
        // speaks.
        if let Err(error) = self.dictation.ready() {
            self.notice(&error.message(self.lang), Notice::Failure);
            return;
        }
        // The recording is live (AGL-169, D5); a live recorder that cannot
        // start falls back to the plain one: the dictation matters more
        // than its live text.
        let mut recording = match (self.recorder_live)(self.limit) {
            Ok(recording) => recording,
            Err(error) => match (self.recorder)(self.limit) {
                Ok(recording) => {
                    self.notice(&error.message(self.lang), Notice::Info);
                    recording
                }
                Err(error) => {
                    self.notice(&error.message(self.lang), Notice::Failure);
                    return;
                }
            },
        };
        let live = recording.pull().is_some();
        let id = {
            let mut next = self.next_id.lock().unwrap_or_else(|e| e.into_inner());
            *next += 1;
            *next
        };
        // The unit starts while the human speaks (D6).
        let warm = {
            let me = self.clone();
            thread::spawn(move || {
                me.dictation
                    .warm_up(&mut |line| me.notice(line, Notice::Info))
            })
        };
        // Whisper hears the recording as it grows; the server-warming
        // thread reports to it before the first hearing. The VAD of the
        // settings keeps the boundaries (AGL-171, D3).
        let (warm, live) = if live {
            let mut say = {
                let me = self.clone();
                move |line: &str| me.notice(line, Notice::Info)
            };
            let vad = (self.vad)(&mut say);
            let live = LiveDictation::start(self.dictation.clone(), Some(warm), vad)
                .hear_every(self.hear_every);
            (None, Some(live))
        } else {
            (Some(warm), None)
        };
        self.dock.set_draft(None);
        *self.lock() = State::Recording(Box::new(Active {
            recording,
            since: Instant::now(),
            warm,
            id,
            live,
        }));
        self.dock.set_voice(Some(VoiceLabel::Recording(0, mode)));
        let me = self.clone();
        thread::spawn(move || me.watch(id));
    }

    /// Shows the time and sees the end at the limit (D5).
    fn watch(self: Arc<Self>, id: u64) {
        let mut shown = 0;
        loop {
            thread::sleep(WATCH);
            let ended = {
                let mut state = self.lock();
                match &mut *state {
                    State::Recording(active) if active.id == id => {
                        let seconds = active.since.elapsed().as_secs();
                        if seconds != shown {
                            shown = seconds;
                            let mode = self.mode();
                            self.dock.set_voice(Some(VoiceLabel::Recording(seconds, mode)));
                        }
                        // The live text (AGL-169, D5, D6): the confirmed
                        // words and the tail, over the dock.
                        let Active { recording, live, .. } = &mut **active;
                        if let Some(text) = live.as_mut().and_then(|live| live.tick(&mut **recording)) {
                            self.dock.set_draft(Some(text));
                        }
                        active.recording.finished()
                    }
                    _ => return,
                }
            };
            if ended {
                self.finish();
                return;
            }
        }
    }

    /// Stops the recording and turns it into text on a thread (D3).
    fn finish(self: &Arc<Self>) {
        let active = {
            let mut state = self.lock();
            match std::mem::replace(&mut *state, State::Transcribing) {
                State::Recording(active) => active,
                other => {
                    *state = other;
                    return;
                }
            }
        };
        // AGL-122, D7: the end of the hearing replaces the live text in
        // place — the block goes, the label says what is happening.
        self.dock.set_draft(None);
        self.dock.set_voice(Some(VoiceLabel::Transcribing(self.mode())));
        let me = self.clone();
        thread::spawn(move || {
            let result = me.text_of(active);
            *me.lock() = State::Idle;
            me.dock.set_voice(None);
            // The mode is read last: an Alt-R during transcription still
            // asks (AGL-123, D2).
            let ask = matches!(me.mode(), SendMode::Ask);
            match result {
                Ok(text) if text.is_empty() => {
                    // Silence never sends (AGL-123, D8).
                    me.notice(tr!(me.lang, m::VOICE_NOTHING_HEARD), Notice::Pending);
                }
                // Ask: the text goes in at the cursor, where the human was
                // writing (D3). Auto: it goes whole and the message sends
                // itself (AGL-123, D1).
                Ok(text) if ask => {
                    me.dock.key(Key::Paste(format!("{text} ")));
                }
                Ok(text) => {
                    me.dock.key(Key::Paste(text));
                    if let Outcome::Submit(message) = me.dock.key(Key::Enter) {
                        let send = me.send.lock().unwrap_or_else(|e| e.into_inner()).clone();
                        if let Some(send) = send {
                            send(message);
                        }
                    }
                }
                Err(error) => me.notice(&error.message(me.lang), Notice::Failure),
            }
        });
    }

    /// The send mode of the live dictation (AGL-123).
    fn mode(&self) -> SendMode {
        if self.ask.load(Ordering::Relaxed) {
            SendMode::Ask
        } else {
            SendMode::Auto
        }
    }

    /// The callback that sends the auto mode's message, wired by the input
    /// loop which owns what queuing takes (AGL-123, D1).
    pub fn on_send(&self, send: Sender) {
        *self.send.lock().unwrap_or_else(|e| e.into_inner()) = Some(send);
    }

    fn text_of(&self, active: Box<Active>) -> Result<String, Error> {
        let Active { recording, warm, live, .. } = *active;
        let wav = recording.stop()?;
        // The rest heard once and confirmed (AGL-169, D6); a hearing that
        // failed: the whole recording answers instead.
        if let Some(text) = live.and_then(|live| live.finish(&wav)) {
            return Ok(text.trim().to_owned());
        }
        if let Some(warm) = warm {
            // The server that was starting must answer first; if it could
            // not start, that is the error.
            match warm.join() {
                Ok(result) => result?,
                Err(_) => return Err(agentlibre_common::media::Error::Ffmpeg { detail: "the thread of the server failed".into() }.into()),
            }
        }
        let text = self
            .dictation
            .transcribe(&wav, None, &mut |line| self.notice(line, Notice::Info))?;
        Ok(text.text.trim().to_owned())
    }

    /// Escape or Ctrl-C while recording, or the end of the session: keeps
    /// nothing (D2).
    pub fn cancel(&self) {
        let active = {
            let mut state = self.lock();
            match std::mem::replace(&mut *state, State::Idle) {
                State::Recording(active) => Some(active),
                State::Transcribing => {
                    *state = State::Transcribing;
                    None
                }
                State::Idle => None,
            }
        };
        if let Some(active) = active {
            active.recording.cancel();
            self.dock.set_draft(None);
            self.dock.set_voice(None);
        }
    }
}
