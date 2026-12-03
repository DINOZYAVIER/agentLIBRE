use std::sync::Mutex;

use super::*;
use crate::vad::Vad;

/// The words of `text`, one per 500 ms from `from` (ms of the audio).
fn words(text: &str, from: u32) -> Vec<Word> {
    text.split_whitespace()
        .enumerate()
        .map(|(n, word)| Word {
            text: word.into(),
            start_ms: from + n as u32 * 500,
            end_ms: from + n as u32 * 500 + 400,
        })
        .collect()
}

fn text(live: &Live) -> (String, String) {
    live.text()
}

#[test]
fn two_hearings_confirm_what_they_agree_on_and_the_rest_is_the_tail() {
    let mut live = Live::default();
    live.hear(0, &words("пришел и сел", 0), 2_000);
    assert_eq!(text(&live), (String::new(), "пришел и сел".into()), "one hearing confirms nothing");
    // The second hears the same start, the end otherwise, and more.
    live.hear(0, &words("Пришел, и сел за стол", 0), 3_000);
    assert_eq!(text(&live), ("Пришел, и сел".into(), "за стол".into()));
    // The third disagrees at once: nothing more is confirmed.
    live.hear(0, &words("Пришел, и сел на стул", 0), 4_000);
    assert_eq!(text(&live), ("Пришел, и сел".into(), "на стул".into()));
}

#[test]
fn an_empty_hearing_keeps_the_tail_of_the_one_before() {
    // A short stretch heard as silence answers nothing for the tail; the
    // words of the hearing before stand until a hearing speaks again.
    let mut live = Live::default();
    live.hear(0, &words("пришел и сел", 0), 2_000);
    live.hear(0, &[], 3_000);
    assert_eq!(text(&live), (String::new(), "пришел и сел".into()));
}

#[test]
fn a_hearing_of_the_confirmed_again_adds_nothing_twice() {
    // The stretch is not cut yet: each hearing begins with the confirmed
    // words; by their times and the seam they are left out.
    let mut live = Live::default();
    live.hear(0, &words("one two three", 0), 2_000);
    live.hear(0, &words("one two three four", 0), 3_000);
    assert_eq!(text(&live), ("one two three".into(), "four".into()));
    live.hear(0, &words("one two three four five", 0), 4_000);
    assert_eq!(text(&live), ("one two three four".into(), "five".into()));
    // A word heard again a little late on the seam is the confirmed one.
    let mut live = Live::default();
    live.hear(0, &words("one two three four", 0), 2_000);
    live.hear(0, &words("one two three four", 0), 2_500);
    assert_eq!(text(&live).0, "one two three four");
    live.hear(0, &[words("four", 1_850)[0].clone(), words("five", 2_000)[0].clone()], 3_000);
    assert_eq!(text(&live), ("one two three four".into(), "five".into()));
    live.hear(0, &words("five six", 2_000), 3_500);
    assert_eq!(text(&live), ("one two three four five".into(), "six".into()));
}

#[test]
fn the_stretch_is_cut_at_a_confirmed_word_past_fifteen_seconds() {
    let mut live = Live::default();
    let long = "a b c d e f g h i j k l m n o p q r s t u v w x y z a1 b1 c1 d1";
    live.hear(0, &words(long, 0), 15_000);
    assert_eq!(live.start(), 0, "nothing confirmed, nothing to cut at");
    live.hear(0, &words(long, 0), 15_500);
    // All agreed: the last word ends at 29 * 500 + 400.
    assert_eq!(live.start(), 14_900);
    // A hearing of the stretch from there is placed by its offset.
    live.hear(14_900, &words("e1 f1", 100), 17_000);
    live.hear(14_900, &words("e1 f1 g1", 100), 17_500);
    let (confirmed, tail) = text(&live);
    assert!(confirmed.ends_with("d1 e1 f1"), "{confirmed}");
    assert_eq!(tail, "g1");
}

#[test]
fn the_last_hearing_confirms_all_its_words() {
    let mut live = Live::default();
    live.hear(0, &words("say this", 0), 1_500);
    live.hear(0, &words("say this now", 0), 2_000);
    live.close(0, &words("say this now please", 0));
    assert_eq!(text(&live), ("say this now please".into(), String::new()));
    assert_eq!(live.prompt().as_deref(), Some("say this now please"));
}

#[test]
fn the_prompt_is_the_tail_of_the_confirmed() {
    let mut live = Live::default();
    assert_eq!(live.prompt(), None);
    let many = "слово ".repeat(60);
    live.close(0, &words(&many, 0));
    let prompt = live.prompt().unwrap();
    assert_eq!(prompt.chars().count(), 200);
    assert!(prompt.ends_with("слово"));
}

/// A recording of the tests: `ms` of audio, voice from `voice` on.
struct Tape {
    ms: u64,
    voice: Option<u64>,
}

impl Recording for Tape {
    fn finished(&mut self) -> bool {
        false
    }
    fn pull(&mut self) -> Option<u64> {
        Some(self.ms)
    }
    fn voiced_from(&self, from_ms: u64) -> Option<u64> {
        self.voice.filter(|voice| *voice < self.ms).map(|voice| voice.max(from_ms))
    }
    fn audio_from(&self, from_ms: u64) -> Vec<u8> {
        record::wav16k(&vec![0; ((self.ms - from_ms.min(self.ms)) * 16) as usize])
    }
    fn stop(self: Box<Self>) -> Result<Vec<u8>, Error> {
        Ok(Vec::new())
    }
    fn cancel(self: Box<Self>) {}
}

/// A whisper of the tests: it answers its hearings in turn, and keeps
/// the length (ms) and the prompt of each audio it was asked.
struct Ear {
    answers: Mutex<Vec<Result<Heard, Error>>>,
    asked: Mutex<Vec<(u64, Option<String>)>>,
}

impl Ear {
    fn new(answers: Vec<Result<Heard, Error>>) -> Arc<Ear> {
        Arc::new(Ear { answers: Mutex::new(answers), asked: Mutex::new(Vec::new()) })
    }
}

impl Dictation for Ear {
    fn ready(&self) -> Result<(), Error> {
        Ok(())
    }
    fn warm_up(&self, _: &mut dyn FnMut(&str)) -> Result<(), Error> {
        Ok(())
    }
    fn transcribe(&self, wav: &[u8], prompt: Option<&str>, _: &mut dyn FnMut(&str)) -> Result<Heard, Error> {
        let ms = record::samples_of(wav).len() as u64 / 16;
        self.asked.lock().unwrap().push((ms, prompt.map(str::to_owned)));
        let mut answers = self.answers.lock().unwrap();
        if answers.is_empty() { Ok(Heard::default()) } else { answers.remove(0) }
    }
}

fn heard(text: &str) -> Result<Heard, Error> {
    Ok(Heard { text: text.into(), words: words(text, 0) })
}

/// Ticks until the hearing out came back.
fn settle(live: &mut LiveDictation, tape: &mut Tape) -> Option<(String, String)> {
    let at = Instant::now();
    loop {
        if let Some(text) = live.tick(tape) {
            return Some(text);
        }
        if !live.busy || at.elapsed() > Duration::from_secs(5) {
            return None;
        }
        thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn the_first_hearings_come_at_the_short_step() {
    // Nothing confirmed yet: the short step, and never longer than the
    // settings' own.
    assert_eq!(step(Duration::from_millis(2500), false), Duration::from_millis(1000));
    assert_eq!(step(Duration::from_millis(700), false), Duration::from_millis(700));
    // Once a word stands confirmed the settings' step holds.
    assert_eq!(step(Duration::from_millis(2500), true), Duration::from_millis(2500));
    assert_eq!(step(Duration::from_secs(10), true), Duration::from_secs(10));
}

#[test]
fn the_live_text_grows_and_the_rest_is_heard_at_the_end() {
    let ear = Ear::new(vec![heard("hello there"), heard("hello there friend"), heard("hello there friend of mine")]);
    let mut live = LiveDictation::start(ear.clone(), None, Vad::clock());
    // The voice begins at one second: the silence before it, but a lead,
    // is not heard.
    let mut tape = Tape { ms: 3_000, voice: Some(1_000) };
    assert_eq!(live.tick(&mut tape), None, "asked, not answered yet");
    assert_eq!(settle(&mut live, &mut tape), Some((String::new(), "hello there".into())));
    live.asked = None;
    tape.ms = 5_000;
    live.tick(&mut tape);
    assert_eq!(settle(&mut live, &mut tape), Some(("hello there".into(), "friend".into())));
    assert!(live.live.has_confirmed(), "two hearings agreed");
    // At the end the rest is heard with the confirmed as its prompt.
    let mut whole = vec![0i16; 16 * 1_000];
    whole.extend((0..16 * 5_000).map(|i| if i / 32 % 2 == 0 { 6000 } else { -6000 }));
    assert_eq!(live.finish(&record::wav16k(&whole)).as_deref(), Some("hello there friend of mine"));
    let asked = ear.asked.lock().unwrap().clone();
    assert_eq!(asked[0], (2_300, None));
    assert_eq!(asked[1], (4_300, None));
    assert_eq!(asked[2], (5_300, Some("hello there".into())));
}

#[test]
fn silence_is_not_heard_and_a_failure_hears_the_whole() {
    let ear = Ear::new(vec![Err(agentlibre_client::Error::Gone.into())]);
    let mut live = LiveDictation::start(ear.clone(), None, Vad::clock());
    let mut tape = Tape { ms: 3_000, voice: None };
    assert_eq!(live.tick(&mut tape), None);
    assert!(!live.busy, "silence asks nothing");
    assert_eq!(live.live.start(), 3_000);
    tape.voice = Some(3_500);
    tape.ms = 5_000;
    live.tick(&mut tape);
    settle(&mut live, &mut tape);
    assert!(live.failed);
    assert_eq!(live.finish(&record::wav16k(&[0; 16])), None, "the whole is heard instead");
    // A hearing with text but no times cannot be placed: the same.
    let ear = Ear::new(vec![Ok(Heard { text: "words".into(), words: Vec::new() })]);
    let mut live = LiveDictation::start(ear, None, Vad::clock());
    let mut tape = Tape { ms: 3_000, voice: Some(0) };
    live.tick(&mut tape);
    settle(&mut live, &mut tape);
    assert_eq!(live.finish(&record::wav16k(&[0; 16])), None);
}

#[test]
fn a_silent_recording_is_no_text() {
    let ear = Ear::new(Vec::new());
    let live = LiveDictation::start(ear.clone(), None, Vad::clock());
    assert_eq!(live.finish(&record::wav16k(&vec![0; 16_000])).as_deref(), Some(""));
    assert!(ear.asked.lock().unwrap().is_empty());
}

/// A microphone of the tests for the VAD (AGL-171): the samples it took,
/// loud for voice and zero for silence.
#[derive(Default)]
struct Mic {
    pcm: Vec<i16>,
}

impl Mic {
    fn say(&mut self, ms: u64, voice: bool) {
        let sample = if voice { 8_000 } else { 0 };
        self.pcm.extend(std::iter::repeat_n(sample, (ms * 16) as usize));
    }
}

impl Recording for Mic {
    fn finished(&mut self) -> bool {
        false
    }
    fn pull(&mut self) -> Option<u64> {
        Some(self.pcm.len() as u64 / 16)
    }
    fn pcm(&self) -> &[i16] {
        &self.pcm
    }
    fn audio_from(&self, from_ms: u64) -> Vec<u8> {
        self.audio_range(from_ms, u64::MAX / 16)
    }
    fn audio_range(&self, from_ms: u64, to_ms: u64) -> Vec<u8> {
        let from = ((from_ms * 16) as usize).min(self.pcm.len());
        let to = ((to_ms * 16) as usize).clamp(from, self.pcm.len());
        record::wav16k(&self.pcm[from..to])
    }
    fn stop(self: Box<Self>) -> Result<Vec<u8>, Error> {
        Ok(Vec::new())
    }
    fn cancel(self: Box<Self>) {}
}

/// Ticks until the hearing out came back.
fn settle_mic(live: &mut LiveDictation, mic: &mut Mic) -> Option<(String, String)> {
    let at = Instant::now();
    loop {
        if let Some(text) = live.tick(mic) {
            return Some(text);
        }
        if !live.busy || at.elapsed() > Duration::from_secs(5) {
            return None;
        }
        thread::sleep(Duration::from_millis(5));
    }
}

/// The lengths (ms) of the audios whisper was asked.
fn lengths(ear: &Ear) -> Vec<u64> {
    ear.asked.lock().unwrap().iter().map(|(ms, _)| *ms).collect()
}

#[test]
fn a_phrase_end_is_heard_once_and_confirmed_whole() {
    let ear = Ear::new(vec![heard("hello there")]);
    let mut live = LiveDictation::start(ear.clone(), None, Vad::loudness());
    let mut mic = Mic::default();
    mic.say(1_000, false);
    mic.say(1_500, true);
    mic.say(1_000, false);
    live.tick(&mut mic);
    assert_eq!(settle_mic(&mut live, &mut mic), Some(("hello there".into(), String::new())), "one hearing confirms");
    // The window: the lead before the voice to the tail past its end,
    // the silence after it left out (D1).
    let asked = lengths(&ear);
    assert_eq!(asked.len(), 1);
    assert!((1_900..=2_100).contains(&asked[0]), "{asked:?}");
    // In the silence between phrases no hearing leaves, the clock due or
    // not (D3).
    mic.say(3_000, false);
    live.asked = None;
    assert_eq!(live.tick(&mut mic), None);
    assert!(!live.busy);
    assert_eq!(lengths(&ear).len(), 1);
}

#[test]
fn a_voice_without_a_pause_stays_on_the_clock() {
    let ear = Ear::new(vec![heard("hello there"), heard("hello there friend")]);
    let mut live = LiveDictation::start(ear.clone(), None, Vad::loudness());
    let mut mic = Mic::default();
    mic.say(3_000, true);
    live.tick(&mut mic);
    assert_eq!(settle_mic(&mut live, &mut mic), Some((String::new(), "hello there".into())), "one hearing confirms nothing");
    // The clock is due again: the second hearing agrees on the first
    // words (AGL-169, D5).
    mic.say(500, true);
    live.asked = None;
    live.tick(&mut mic);
    assert_eq!(settle_mic(&mut live, &mut mic), Some(("hello there".into(), "friend".into())));
    assert_eq!(lengths(&ear).len(), 2);
}

#[test]
fn a_phrase_waiting_for_whisper_keeps_its_window_when_the_next_begins() {
    let ear = Ear::new(vec![heard("hello")]);
    let mut live = LiveDictation::start(ear.clone(), None, Vad::loudness());
    let mut mic = Mic::default();
    mic.say(600, true);
    mic.say(700, false);
    mic.say(600, true);
    // Whisper is busy while the VAD finds the end and the next start.
    live.busy = true;
    assert_eq!(live.tick(&mut mic), None);
    live.busy = false;
    live.tick(&mut mic);
    assert_eq!(settle_mic(&mut live, &mut mic), Some(("hello".into(), String::new())));
    // The first phrase from its start, not from the next voice.
    let asked = lengths(&ear);
    assert!((700..=900).contains(&asked[0]), "{asked:?}");
}
