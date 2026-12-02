//! The `transcribe` tool (AGL-170): a long audio of the workspace becomes
//! `<name>.transcript.md` beside it, one `[hh:mm:ss] text` line per phrase
//! (D2), heard ten minutes at a time and written as it goes (D3); the
//! model is answered the path, the length and the lines (D1).

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};

use agentlibre_common::i18n::Lang;
use agentlibre_common::media::{Kind, Source, samples_of, wav16k};

use crate::action::Outcome;
use crate::attach::Transcriber;
use crate::backend::ToolCall;

use super::ToolResult;

/// The length of a piece heard at once, in seconds (D3).
const PIECE_SECONDS: usize = 600;

/// How much of the text before a piece goes with it as its prompt.
const PROMPT_CHARS: usize = 200;

/// `seconds` as `h:mm:ss`, or `mm:ss` under an hour.
fn clock(seconds: u64) -> String {
    let (h, m, s) = (seconds / 3600, seconds / 60 % 60, seconds % 60);
    if h > 0 { format!("{h}:{m:02}:{s:02}") } else { format!("{m:02}:{s:02}") }
}

/// `seconds` as `[hh:mm:ss]`, the stamp of a line (D2).
fn stamp(seconds: u64) -> String {
    format!("[{:02}:{:02}:{:02}]", seconds / 3600, seconds / 60 % 60, seconds % 60)
}

/// The transcript's file of `audio`: `talk.mp3` → `talk.transcript.md`.
fn transcript_of(audio: &Path) -> PathBuf {
    let stem = audio.file_stem().map(|stem| stem.to_string_lossy().into_owned()).unwrap_or_default();
    audio.with_file_name(format!("{stem}.transcript.md"))
}

/// Runs the tool: `path` of the workspace.
pub(super) fn tool(call: &ToolCall, workspace: &Path, whisper: &dyn Transcriber) -> ToolResult {
    let fail = |content: String| ToolResult { outcome: Outcome::Fail, content };
    let Some(path) = call.text("path") else {
        return fail("transcribe needs a path.".into());
    };
    let audio = workspace.join(path);
    let source = match Source::from_file(&audio) {
        Ok(source) if source.kind == Kind::Audio => source,
        Ok(_) | Err(agentlibre_common::error::Error::Media(agentlibre_common::media::Error::Kind { .. })) => {
            return fail(format!("{} is not an audio.", audio.display()));
        }
        Err(error) => return fail(error.message(Lang::En)),
    };
    let wav = match crate::media::audio_to_wav(&source.bytes) {
        Ok(wav) => wav,
        Err(error) => return fail(error.message(Lang::En)),
    };
    match transcribe(&source.name, &samples_of(&wav), &transcript_of(&audio), whisper) {
        Ok(content) => ToolResult { outcome: Outcome::Ok, content },
        Err(content) => fail(content),
    }
}

/// Writes the transcript of `samples` (16 kHz mono) of the audio `name`
/// into `out`, piece by piece; the answer, or what went wrong and how far
/// the file reaches.
fn transcribe(name: &str, samples: &[i16], out: &Path, whisper: &dyn Transcriber) -> Result<String, String> {
    let length = samples.len() as u64 / 16000;
    // The file is new or nothing is written (D2).
    let mut file = match OpenOptions::new().write(true).create_new(true).open(out) {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
            return Err(format!("{} is there already: read it, or remove it to transcribe again.", out.display()));
        }
        Err(error) => return Err(format!("{}: {error}", out.display())),
    };
    let written = |file: &mut fs::File, text: &str| {
        file.write_all(text.as_bytes()).and_then(|()| file.flush()).map_err(|error| format!("{}: {error}", out.display()))
    };
    written(&mut file, &format!("# {name} ({})\n\n", clock(length)))?;
    let mut lines = 0;
    let mut before = String::new();
    for (n, piece) in samples.chunks(PIECE_SECONDS * 16000).enumerate() {
        let offset = (n * PIECE_SECONDS) as u64;
        let skip = before.chars().count().saturating_sub(PROMPT_CHARS);
        let prompt: String = before.chars().skip(skip).collect();
        let heard = whisper.hear(&wav16k(piece), (!prompt.is_empty()).then_some(prompt.as_str())).map_err(|error| {
            format!(
                "{} holds the transcript to {} of {}: {}",
                out.display(),
                clock(offset),
                clock(length),
                error.message(Lang::En)
            )
        })?;
        let mut text = String::new();
        for segment in &heard.segments {
            text.push_str(&format!("{} {}\n", stamp(offset + segment.start_ms as u64 / 1000), segment.text));
            lines += 1;
        }
        written(&mut file, &text)?;
        if !heard.text.is_empty() {
            before = if before.is_empty() { heard.text } else { format!("{before} {}", heard.text) };
        }
    }
    Ok(format!("{}: {}, {lines} lines", out.display(), clock(length)))
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;

    use super::*;
    use crate::error::Error;
    use crate::whisper::{Heard, Segment};
    use agentlibre_common::testutil::TempDir;

    /// A whisper that hears each piece as two phrases named by its number,
    /// keeps the prompts, and fails at the piece `fails`.
    struct Ear {
        prompts: RefCell<Vec<Option<String>>>,
        fails: Option<usize>,
    }

    impl Transcriber for Ear {
        fn transcribe(&self, _: &Source, _: &mut dyn FnMut(&str)) -> Result<String, Error> {
            unreachable!()
        }
        fn hear(&self, wav: &[u8], prompt: Option<&str>) -> Result<Heard, Error> {
            let n = self.prompts.borrow().len();
            self.prompts.borrow_mut().push(prompt.map(str::to_owned));
            if self.fails == Some(n) {
                return Err(Error::Whisper(crate::whisper::Error::Transcribe {
                    url: "http://w".into(),
                    detail: "down".into(),
                }));
            }
            let seconds = samples_of(wav).len() / 16000;
            Ok(Heard {
                text: format!("one{n} two{n}"),
                segments: vec![
                    Segment { start_ms: 1_500, text: format!("one{n}") },
                    Segment { start_ms: (seconds as u32 - 1) * 1000, text: format!("two{n}") },
                ],
                ..Heard::default()
            })
        }
    }

    fn ear(fails: Option<usize>) -> Ear {
        Ear { prompts: RefCell::new(Vec::new()), fails }
    }

    #[test]
    fn the_pieces_are_written_at_their_times_each_with_the_text_before() {
        let dir = TempDir::new();
        let out = dir.0.join("talk.transcript.md");
        // 25 minutes: pieces of 10, 10 and 5.
        let samples = vec![0i16; 25 * 60 * 16000];
        let ear = ear(None);
        let answer = transcribe("talk.mp3", &samples, &out, &ear).unwrap();
        assert_eq!(answer, format!("{}: 25:00, 6 lines", out.display()));
        assert_eq!(
            fs::read_to_string(&out).unwrap(),
            "# talk.mp3 (25:00)\n\n\
             [00:00:01] one0\n[00:09:59] two0\n\
             [00:10:01] one1\n[00:19:59] two1\n\
             [00:20:01] one2\n[00:24:59] two2\n"
        );
        let prompts = ear.prompts.borrow();
        assert_eq!(prompts[0], None);
        assert_eq!(prompts[2].as_deref(), Some("one0 two0 one1 two1"));
    }

    #[test]
    fn a_failure_leaves_what_was_written_and_says_where() {
        let dir = TempDir::new();
        let out = dir.0.join("talk.transcript.md");
        let samples = vec![0i16; 65 * 60 * 16000];
        let error = transcribe("talk.mp3", &samples, &out, &ear(Some(1))).unwrap_err();
        assert!(error.ends_with("holds the transcript to 10:00 of 1:05:00: the whisper server at http://w could not transcribe: down"), "{error}");
        assert!(fs::read_to_string(&out).unwrap().ends_with("[00:09:59] two0\n"));
    }

    #[test]
    fn a_transcript_there_already_is_not_overwritten() {
        let dir = TempDir::new();
        let out = dir.0.join("talk.transcript.md");
        fs::write(&out, "mine").unwrap();
        let error = transcribe("talk.mp3", &[0; 16000], &out, &ear(None)).unwrap_err();
        assert!(error.contains("is there already"), "{error}");
        assert_eq!(fs::read_to_string(&out).unwrap(), "mine");
    }

    #[test]
    fn the_transcript_is_named_after_the_audio() {
        assert_eq!(transcript_of(Path::new("/w/rec/talk.mp3")), Path::new("/w/rec/talk.transcript.md"));
        assert_eq!(clock(3_700), "1:01:40");
        assert_eq!(clock(61), "01:01");
        assert_eq!(stamp(3_700), "[01:01:40]");
    }
}
