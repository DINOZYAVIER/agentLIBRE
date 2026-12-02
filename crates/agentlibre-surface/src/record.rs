//! Recording the human's voice from the microphone (AGL-016): `ffmpeg`
//! reads the system's default source through the Pulse layer of PipeWire
//! and writes 16 kHz mono WAV, which whisper reads as it is (D4). The live
//! mode (AGL-169, D5) reads the same stream raw and keeps it whole, so
//! whisper can hear any stretch of it while the human speaks; an energy
//! VAD (AGL-122, D6) tells where the voice is; `stop` returns the whole.

use std::fs;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{Receiver, TryRecvError};
use std::thread;
use std::time::{Duration, Instant};

use crate::Error;

/// How long a recording that is stopped is waited for to finish its file.
const FINISH_TIMEOUT: Duration = Duration::from_secs(5);

/// How long a new recording is watched for an immediate failure (no
/// source, no server of sound).
const START_WATCH: Duration = Duration::from_millis(250);

/// A recording in progress.
pub trait Recording: Send {
    /// Whether it ended by itself: the limit was reached, or `ffmpeg`
    /// stopped.
    fn finished(&mut self) -> bool;
    /// Takes in what the microphone gave since the last look, without
    /// waiting, and answers how many milliseconds the recording holds
    /// (AGL-169, D5); `None` — this mode writes a file and is not live.
    fn pull(&mut self) -> Option<u64> {
        None
    }
    /// The first millisecond at `from_ms` or after it where the voice is
    /// (AGL-122, D6), in what `pull` took in; `None` — silence.
    fn voiced_from(&self, _from_ms: u64) -> Option<u64> {
        None
    }
    /// A 16 kHz mono WAV of the recording from `from_ms` to what `pull`
    /// took in.
    fn audio_from(&self, _from_ms: u64) -> Vec<u8> {
        Vec::new()
    }
    /// Ends it and returns the WAV.
    fn stop(self: Box<Self>) -> Result<Vec<u8>, Error>;
    /// Ends it and keeps nothing.
    fn cancel(self: Box<Self>);
}

/// Starts recording the default source for at most `limit` seconds (D4,
/// D5).
pub fn start(limit: u32) -> Result<Box<dyn Recording>, Error> {
    let ffmpeg = agentlibre_common::programs::program("ffmpeg").map_err(agentlibre_common::error::Error::from)?;
    Ffmpeg::start(ffmpeg.as_os_str(), limit).map(|recording| Box::new(recording) as Box<dyn Recording>)
}

/// Starts a live recording of at most `limit` seconds (AGL-169, D5):
/// `pull`, `voiced_from` and `audio_from` give it as it grows, `stop` —
/// the whole recording.
pub fn start_live(limit: u32) -> Result<Box<dyn Recording>, Error> {
    let ffmpeg = agentlibre_common::programs::program("ffmpeg").map_err(agentlibre_common::error::Error::from)?;
    Ffmpeg::start_live(ffmpeg.as_os_str(), limit).map(|recording| Box::new(recording) as Box<dyn Recording>)
}

/// The RMS (of 32767) at or above which a frame is voice (AGL-122, D6):
/// −41 dB ≈ 300 suits a quiet studio mic: the room's hum sits near 200,
/// speech peaks over 700 — measured on the human's own recordings, not on
/// ffmpeg's book-example −30 dB, which their levels never reach.
const VOICE_RMS: i64 = 300;

/// A frame: 20 ms of 16 kHz mono audio.
const FRAME_SAMPLES: usize = 320;

/// The RMS of a whole frame, `None` for a short one.
fn rms(frame: &[i16]) -> Option<i64> {
    if frame.len() < FRAME_SAMPLES {
        return None;
    }
    let sum: i64 = frame.iter().map(|s| (*s as i64) * (*s as i64)).sum();
    Some(((sum / FRAME_SAMPLES as i64) as f64).sqrt() as i64)
}

/// The first millisecond at `from_ms` or after it of a frame of voice in
/// `samples` (16 kHz mono); `None` — silence to the end.
pub fn first_voice(samples: &[i16], from_ms: u64) -> Option<u64> {
    let from = ((from_ms * 16) as usize).min(samples.len());
    samples[from..]
        .chunks(FRAME_SAMPLES)
        .position(|frame| rms(frame).is_some_and(|rms| rms >= VOICE_RMS))
        .map(|frame| from_ms + (frame * FRAME_SAMPLES / 16) as u64)
}

/// The samples of a 16 kHz mono 16-bit WAV: those of its `data` chunk.
pub fn samples_of(wav: &[u8]) -> Vec<i16> {
    let mut at = 12;
    while at + 8 <= wav.len() {
        let size = u32::from_le_bytes([wav[at + 4], wav[at + 5], wav[at + 6], wav[at + 7]]) as usize;
        let body = at + 8;
        if &wav[at..at + 4] == b"data" {
            let end = body.saturating_add(size).min(wav.len());
            return wav[body..end].as_chunks::<2>().0.iter().map(|b| i16::from_le_bytes(*b)).collect();
        }
        at = body.saturating_add(size + size % 2);
    }
    Vec::new()
}

/// A 16 kHz mono WAV of `samples`.
pub fn wav16k(samples: &[i16]) -> Vec<u8> {
    let data = samples.len() * 2;
    let mut out = Vec::with_capacity(44 + data);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&((36 + data) as u32).to_le_bytes());
    out.extend_from_slice(b"WAVEfmt ");
    out.extend_from_slice(&16u32.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&16000u32.to_le_bytes());
    out.extend_from_slice(&32000u32.to_le_bytes());
    out.extend_from_slice(&2u16.to_le_bytes());
    out.extend_from_slice(&16u16.to_le_bytes());
    out.extend_from_slice(b"data");
    out.extend_from_slice(&(data as u32).to_le_bytes());
    for sample in samples {
        out.extend_from_slice(&sample.to_le_bytes());
    }
    out
}

/// The arguments of `ffmpeg` for a live recording: raw PCM to
/// stdout, at most `limit` seconds.
fn ffmpeg_raw_args(limit: u32) -> Vec<std::ffi::OsString> {
    ["-v", "error", "-f", "pulse", "-i", "default", "-ar", "16000", "-ac", "1", "-f", "s16le", "-t"]
        .iter()
        .map(Into::into)
        .chain(std::iter::once(limit.to_string().into()))
        .chain(std::iter::once("-".into()))
        .collect()
}

#[cfg(test)]
mod voice_tests {
    use super::*;

    fn tone(n: usize, level: i16) -> Vec<i16> {
        (0..n).map(|i| if i / 32 % 2 == 0 { level } else { -level }).collect()
    }

    #[test]
    fn the_voice_is_found_after_the_silence() {
        // One second of silence, then speech: the voice starts at 1000 ms.
        let mut samples = vec![0; 16000];
        samples.extend(tone(16000, 6000));
        assert_eq!(first_voice(&samples, 0), Some(1000));
        assert_eq!(first_voice(&samples, 1500), Some(1500));
        assert_eq!(first_voice(&samples[..16000], 0), None, "silence only");
        assert_eq!(first_voice(&samples, 5000), None, "past the end");
    }

    #[test]
    fn the_default_threshold_hears_a_quiet_mic() {
        // The human's levels: speech around 700 RMS, room hum around 190
        // (AGL-122, D6).
        assert_eq!(first_voice(&tone(40 * FRAME_SAMPLES, 700), 0), Some(0));
        assert_eq!(first_voice(&tone(40 * FRAME_SAMPLES, 190), 0), None);
    }

    #[test]
    fn wav16k_carries_the_samples_and_gives_them_back() {
        let bytes = wav16k(&[1, -2]);
        assert_eq!(&bytes[0..4], b"RIFF");
        assert_eq!(&bytes[8..12], b"WAVE");
        assert_eq!(&bytes[12..16], b"fmt ");
        assert_eq!(&bytes[36..40], b"data");
        assert_eq!(&bytes[44..], &[1, 0, 0xfe, 0xff]);
        assert_eq!(samples_of(&bytes), [1, -2]);
        assert!(samples_of(b"RIFF").is_empty());
    }
}

/// The arguments of `ffmpeg` for a recording of `limit` seconds into
/// `path`.
fn ffmpeg_args(limit: u32, path: &Path) -> Vec<std::ffi::OsString> {
    let mut args: Vec<std::ffi::OsString> = [
        "-v", "error", "-y", "-f", "pulse", "-i", "default", "-ar", "16000", "-ac", "1", "-t",
    ]
    .iter()
    .map(Into::into)
    .collect();
    args.push(limit.to_string().into());
    args.push(path.into());
    args
}

struct Ffmpeg {
    child: Option<Child>,
    /// The file of a plain recording; a live one pipes stdout and keeps
    /// the whole in `full` instead (AGL-169, D5).
    path: PathBuf,
    rx: Option<Receiver<Vec<i16>>>,
    live: bool,
    full: Vec<i16>,
}

impl Ffmpeg {
    fn start(program: &std::ffi::OsStr, limit: u32) -> Result<Ffmpeg, Error> {
        use std::sync::atomic::{AtomicUsize, Ordering};
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "agentLIBRE-voice-{}-{n}.wav",
            std::process::id()
        ));
        let mut command = Command::new(program);
        command
            .args(ffmpeg_args(limit, &path))
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped());
        // The thread that starts it may block SIGINT (the REPL's input
        // thread does, D131), or the process may ignore it (`cargo test`
        // without a terminal does), and a child keeps the mask and the
        // disposition of the parent: ffmpeg must get the SIGINT that
        // makes it finish its file.
        unsafe {
            command.pre_exec(|| {
                let mut set: libc::sigset_t = std::mem::zeroed();
                libc::sigemptyset(&mut set);
                libc::sigprocmask(libc::SIG_SETMASK, &set, std::ptr::null_mut());
                let mut action: libc::sigaction = std::mem::zeroed();
                action.sa_sigaction = libc::SIG_DFL;
                libc::sigemptyset(&mut action.sa_mask);
                libc::sigaction(libc::SIGINT, &action, std::ptr::null_mut());
                Ok(())
            });
        }
        let child = command.spawn().map_err(|source| agentlibre_common::media::Error::Ffmpeg {
            detail: source.to_string(),
        })?;
        let mut recording = Ffmpeg {
            child: Some(child),
            path,
            rx: None,
            live: false,
            full: Vec::new(),
        };
        // No source or no sound server: ffmpeg fails at once, and the
        // human is told before speaking.
        let watched = Instant::now();
        while watched.elapsed() < START_WATCH {
            if recording.exited().is_some() {
                return Err(agentlibre_common::media::Error::Ffmpeg {
                    detail: recording.failure(),
                }
                .into());
            }
            thread::sleep(Duration::from_millis(25));
        }
        Ok(recording)
    }

    /// A live recording: raw PCM from stdout, kept whole (AGL-169, D5).
    /// The same SIGINT care as in `start`.
    fn start_live(program: &std::ffi::OsStr, limit: u32) -> Result<Ffmpeg, Error> {
        let mut command = Command::new(program);
        command
            .args(ffmpeg_raw_args(limit))
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        unsafe {
            command.pre_exec(|| {
                let mut set: libc::sigset_t = std::mem::zeroed();
                libc::sigemptyset(&mut set);
                libc::sigprocmask(libc::SIG_SETMASK, &set, std::ptr::null_mut());
                let mut action: libc::sigaction = std::mem::zeroed();
                action.sa_sigaction = libc::SIG_DFL;
                libc::sigemptyset(&mut action.sa_mask);
                libc::sigaction(libc::SIGINT, &action, std::ptr::null_mut());
                Ok(())
            });
        }
        let mut child = command.spawn().map_err(|source| agentlibre_common::media::Error::Ffmpeg {
            detail: source.to_string(),
        })?;
        let stdout = child.stdout.take().ok_or(agentlibre_common::media::Error::Ffmpeg {
            detail: "no stdout of the live recorder".into(),
        })?;
        let (tx, rx) = std::sync::mpsc::channel::<Vec<i16>>();
        thread::spawn(move || {
            use std::io::Read;
            let mut reader = stdout;
            let mut bytes = Vec::with_capacity(64 * 1024);
            let mut buf = [0u8; 8 * 1024];
            loop {
                match reader.read(&mut buf) {
                    Ok(0) => break,
                    Ok(n) => bytes.extend_from_slice(&buf[..n]),
                    Err(_) => break,
                }
                let whole = bytes.len() / 2 * 2;
                if whole >= 2 {
                    let raw: Vec<u8> = bytes.drain(..whole).collect();
                    let samples: Vec<i16> =
                        raw.as_chunks::<2>().0.iter().map(|b| i16::from_le_bytes(*b)).collect();
                    let _ = tx.send(samples);
                }
            }
        });
        let recording = Ffmpeg {
            child: Some(child),
            path: PathBuf::new(),
            rx: Some(rx),
            live: true,
            full: Vec::new(),
        };
        // As in `start`: no source or no sound server fails at once.
        let watched = Instant::now();
        let mut recording = recording;
        while watched.elapsed() < START_WATCH {
            if recording.exited().is_some() {
                return Err(agentlibre_common::media::Error::Ffmpeg {
                    detail: recording.failure(),
                }
                .into());
            }
            thread::sleep(Duration::from_millis(25));
        }
        Ok(recording)
    }

    /// The exit status when the process has ended.
    fn exited(&mut self) -> Option<std::process::ExitStatus> {
        self.child.as_mut()?.try_wait().ok().flatten()
    }

    /// What `ffmpeg` said, after it failed.
    fn failure(&mut self) -> String {
        use std::io::Read;
        let mut text = String::new();
        if let Some(mut child) = self.child.take() {
            let _ = child.wait();
            if let Some(mut stderr) = child.stderr.take() {
                let _ = stderr.read_to_string(&mut text);
            }
        }
        let _ = fs::remove_file(&self.path);
        let text = text.trim();
        if text.is_empty() {
            "ffmpeg stopped without a recording".into()
        } else {
            text.into()
        }
    }
}

impl Recording for Ffmpeg {
    fn finished(&mut self) -> bool {
        self.child.is_none() || self.exited().is_some()
    }

    fn pull(&mut self) -> Option<u64> {
        if !self.live {
            return None;
        }
        if let Some(rx) = self.rx.as_mut() {
            loop {
                match rx.try_recv() {
                    Ok(samples) => self.full.extend(samples),
                    Err(TryRecvError::Empty) => break,
                    Err(TryRecvError::Disconnected) => {
                        self.rx = None;
                        break;
                    }
                }
            }
        }
        Some(self.full.len() as u64 / 16)
    }

    fn voiced_from(&self, from_ms: u64) -> Option<u64> {
        first_voice(&self.full, from_ms)
    }

    fn audio_from(&self, from_ms: u64) -> Vec<u8> {
        let from = ((from_ms * 16) as usize).min(self.full.len());
        wav16k(&self.full[from..])
    }

    fn stop(mut self: Box<Self>) -> Result<Vec<u8>, Error> {
        let Some(mut child) = self.child.take() else {
            return Err(agentlibre_common::media::Error::Ffmpeg {
                detail: "ffmpeg stopped without a recording".into(),
            }
            .into());
        };
        // SIGINT lets ffmpeg finish the file; one that ended by itself
        // at the limit is done already.
        if child.try_wait().ok().flatten().is_none() {
            unsafe { libc::kill(child.id() as libc::pid_t, libc::SIGINT) };
        }
        let waited = Instant::now();
        let status = loop {
            match child.try_wait() {
                Ok(Some(status)) => break Some(status),
                Ok(None) if waited.elapsed() < FINISH_TIMEOUT => {
                    thread::sleep(Duration::from_millis(20));
                }
                _ => {
                    let _ = child.kill();
                    let _ = child.wait();
                    break None;
                }
            }
        };
        // The live mode keeps the whole from the pipe; what is still in it
        // belongs to it too (AGL-169, D5).
        if self.live {
            let drained = Instant::now();
            while let Some(rx) = self.rx.as_mut() {
                match rx.try_recv() {
                    Ok(samples) => {
                        self.full.extend(samples);
                        if drained.elapsed() >= FINISH_TIMEOUT {
                            break;
                        }
                    }
                    Err(TryRecvError::Empty) => {
                        thread::sleep(Duration::from_millis(10));
                        if drained.elapsed() >= FINISH_TIMEOUT {
                            break;
                        }
                    }
                    Err(TryRecvError::Disconnected) => {
                        self.rx = None;
                    }
                }
            }
            let bytes = wav16k(&self.full);
            if bytes.len() > 44 {
                return Ok(bytes);
            }
            return Err(agentlibre_common::media::Error::Ffmpeg {
                detail: "ffmpeg stopped without a recording".into(),
            }
            .into());
        }
        let bytes = fs::read(&self.path);
        let _ = fs::remove_file(&self.path);
        match (status, bytes) {
            (_, Ok(bytes)) if bytes.len() > 44 => Ok(bytes),
            _ => Err(agentlibre_common::media::Error::Ffmpeg {
                detail: "ffmpeg stopped without a recording".into(),
            }
            .into()),
        }
    }

    fn cancel(mut self: Box<Self>) {
        self.kill();
    }
}

impl Ffmpeg {
    fn kill(&mut self) {
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
        let _ = fs::remove_file(&self.path);
    }
}

impl Drop for Ffmpeg {
    fn drop(&mut self) {
        self.kill();
    }
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt;

    use super::*;

    /// A directory with a script that stands for `ffmpeg`.
    struct Fake(PathBuf);

    impl Fake {
        fn new(name: &str, body: &str) -> Fake {
            let dir = std::env::temp_dir().join(format!("agentLIBRE-record-{name}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(&dir).unwrap();
            let script = dir.join("ffmpeg");
            fs::write(&script, format!("#!/bin/sh\nfor last; do :; done\n{body}\n")).unwrap();
            fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();
            Fake(script)
        }
    }

    impl Drop for Fake {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(self.0.parent().unwrap());
        }
    }

    /// Starts the fake. A script that was just written may be busy for a
    /// moment, when another test forks while its file is open; it is tried
    /// again.
    fn start_fake(fake: &Fake, limit: u32) -> Result<Ffmpeg, Error> {
        let mut tries = 0;
        loop {
            match Ffmpeg::start(fake.0.as_os_str(), limit) {
                Err(Error::Media(agentlibre_common::media::Error::Ffmpeg { detail })) if detail.contains("busy") && tries < 50 => {
                    tries += 1;
                    thread::sleep(Duration::from_millis(20));
                }
                other => return other,
            }
        }
    }

    /// A WAV long enough for `stop` to take it for a recording.
    const WRITE: &str = "head -c 100 /dev/zero > \"$last\"";

    #[test]
    fn the_command_records_the_default_source_as_16_khz_mono() {
        let args = ffmpeg_args(60, Path::new("/t/v.wav"));
        let args: Vec<&str> = args.iter().map(|a| a.to_str().unwrap()).collect();
        assert_eq!(
            args,
            ["-v", "error", "-y", "-f", "pulse", "-i", "default", "-ar", "16000", "-ac", "1", "-t", "60", "/t/v.wav"]
        );
    }

    #[test]
    fn stop_finishes_the_file_and_returns_it() {
        // Writes on SIGINT, as ffmpeg finishes its file.
        let fake = Fake::new("stop", &format!("trap '{WRITE}; exit 0' INT\nwhile true; do sleep 0.02; done"));
        let mut recording = start_fake(&fake, 60).unwrap();
        assert!(!recording.finished());
        let path = recording.path.clone();
        let bytes = Box::new(recording).stop().unwrap();
        assert_eq!(bytes.len(), 100);
        assert!(!path.exists());
    }

    #[test]
    fn stop_works_when_the_thread_that_starts_it_blocks_sigint() {
        // As the input thread of the REPL: SIGINT is blocked in it, and a
        // child would keep the mask (the live bug of AGL-016).
        let fake = Fake::new("mask", &format!("trap '{WRITE}; exit 0' INT\nwhile true; do sleep 0.02; done"));
        let program = fake.0.clone();
        let handle = thread::spawn(move || {
            unsafe {
                let mut set: libc::sigset_t = std::mem::zeroed();
                libc::sigemptyset(&mut set);
                libc::sigaddset(&mut set, libc::SIGINT);
                libc::pthread_sigmask(libc::SIG_BLOCK, &set, std::ptr::null_mut());
            }
            let fake = Fake(program);
            let recording = start_fake(&fake, 60).unwrap();
            std::mem::forget(fake);
            let started = Instant::now();
            let bytes = Box::new(recording).stop().unwrap();
            (bytes.len(), started.elapsed())
        });
        let (len, elapsed) = handle.join().unwrap();
        assert_eq!(len, 100);
        // Finished by the signal, not by the timeout that kills it.
        assert!(elapsed < Duration::from_secs(2), "{elapsed:?}");
    }

    #[test]
    fn cancel_keeps_nothing() {
        let fake = Fake::new("cancel", &format!("{WRITE}\nwhile true; do sleep 0.02; done"));
        let recording = start_fake(&fake, 60).unwrap();
        let path = recording.path.clone();
        assert!(path.exists());
        Box::new(recording).cancel();
        assert!(!path.exists());
    }

    #[test]
    fn a_recording_that_ends_at_the_limit_is_finished_and_stops_with_its_file() {
        let fake = Fake::new("limit", &format!("sleep 0.4\n{WRITE}"));
        let mut recording = start_fake(&fake, 1).unwrap();
        let waited = Instant::now();
        while !recording.finished() {
            assert!(waited.elapsed() < Duration::from_secs(5));
            thread::sleep(Duration::from_millis(20));
        }
        assert_eq!(Box::new(recording).stop().unwrap().len(), 100);
    }

    #[test]
    fn an_ffmpeg_that_fails_at_once_says_why_and_a_missing_one_is_an_error() {
        let fake = Fake::new("fail", "echo 'default: Connection refused' >&2\nexit 1");
        let error = start_fake(&fake, 60).map(|_| ()).unwrap_err();
        assert!(matches!(&error, Error::Media(agentlibre_common::media::Error::Ffmpeg { detail }) if detail.contains("Connection refused")));
        let missing = Ffmpeg::start("/no/such/ffmpeg".as_ref(), 60).map(|_| ()).unwrap_err();
        assert!(matches!(missing, Error::Media(agentlibre_common::media::Error::Ffmpeg { .. })));
    }

    #[test]
    fn dropping_a_recording_stops_the_process_and_removes_the_file() {
        let fake = Fake::new("drop", &format!("{WRITE}\nwhile true; do sleep 0.02; done"));
        let recording = start_fake(&fake, 60).unwrap();
        let path = recording.path.clone();
        drop(recording);
        assert!(!path.exists());
    }

    #[test]
    fn a_live_recording_gives_its_audio_while_it_runs_and_the_whole_at_stop() {
        // Stands for ffmpeg (AGL-169, D5): a second of silence from
        // /dev/zero, 0.4 s of voice (0x10 bytes, an RMS far over the
        // threshold), a second of silence, raw s16le to stdout.
        let dir = std::env::temp_dir().join(format!("agentLIBRE-record-pcm-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let loud = dir.join("loud");
        fs::write(&loud, vec![0x10u8; 20 * FRAME_SAMPLES * 2]).unwrap();
        let script = dir.join("ffmpeg");
        fs::write(
            &script,
            format!(
                "#!/bin/sh\ntrap 'exit 0' INT\nhead -c 32000 /dev/zero; cat {loud}; head -c 32000 /dev/zero\nwhile true; do sleep 0.05; done\n",
                loud = loud.to_string_lossy()
            ),
        )
        .unwrap();
        fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();

        let mut recording = Ffmpeg::start_live(script.as_os_str(), 60).unwrap();
        let got = Instant::now();
        let mut held = 0;
        while held < 2400 && got.elapsed() < Duration::from_secs(10) {
            held = recording.pull().unwrap();
            thread::sleep(Duration::from_millis(30));
        }
        assert_eq!(held, 2400);
        assert_eq!(recording.voiced_from(0), Some(1000));
        assert_eq!(recording.voiced_from(1400), None, "silence after the voice");
        let audio = recording.audio_from(1000);
        assert_eq!(&audio[0..4], b"RIFF");
        assert_eq!(audio.len(), 44 + 1400 * 32);
        let whole = Box::new(recording).stop().unwrap();
        assert_eq!(samples_of(&whole).len(), 2400 * 16);
        let _ = fs::remove_dir_all(&dir);
    }
}
