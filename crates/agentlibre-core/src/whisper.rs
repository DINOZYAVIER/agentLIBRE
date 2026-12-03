//! The whisper.cpp server of a project as a transient systemd user unit,
//! and the client that sends it an audio (AGL-014, D4, D17, D22): the unit
//! is `agentLIBRE-whisper-server-<key>`, started the way llama-server is. A
//! dictation goes to the model instead when it hears (AGL-051).

use std::collections::HashMap;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Mutex;

use crate::attach::Transcriber;
use crate::backend::Backend;
use crate::backend::llama::Llama;
use crate::engine::{
    Autostart, Health, certificate_refused, find_program, health, local_address, port_open,
    unit_active, wait_ready,
};
use crate::error;
use agentlibre_forge::forge::Workspace;
use agentlibre_common::i18n::{Lang, Msg, m};
use crate::media;
use agentlibre_common::media::Source;
use agentlibre_common::settings::{ServerKind, WhisperFile};
use agentlibre_common::tr;
use agentlibre_proto::Word;

/// What can go wrong with the whisper server (AGL-014, D22; AGL-121, D66).
#[derive(Debug)]
pub enum Error {
    /// An audio needs whisper and `whisper` lacks `url` or `model`
    /// (AGL-014, D22).
    NotSet { user_path: PathBuf, project_path: PathBuf },
    /// The whisper server answered an error or nothing.
    Transcribe { url: String, detail: String },
    /// An audio too long to be transcribed into the conversation
    /// (AGL-170, D4): its length in seconds.
    TooLong { seconds: u64 },
}

impl Error {
    /// The message of `self` in `lang`.
    pub fn message(&self, lang: Lang) -> String {
        match self {
            Self::NotSet { user_path, project_path } => tr!(
                lang,
                NOT_SET,
                user_path = user_path.display(),
                project_path = project_path.display()
            ),
            Self::Transcribe { url, detail } => {
                tr!(lang, TRANSCRIBE, url = url, detail = detail)
            }
            Self::TooLong { seconds } => {
                tr!(lang, TOO_LONG, minutes = seconds.div_ceil(60), most = LONGEST_HEARD / 60)
            }
        }
    }
}

/// `Error::NotSet`.
const NOT_SET: Msg = Msg {
    en: "an audio needs the whisper server, and `url` and `model` of `whisper` are not both set; add to {project_path} (this project) or {user_path} (the default of every project):\n\nwhisper = {{ url = \"http://127.0.0.1:18081\"; model = \"ggml-large-v3-turbo-q5_0.bin\"; }};",
    uk: "аудіо потребує whisper-сервера, а `url` і `model` у `whisper` задано не обидва; додай у {project_path} (цей проєкт) або {user_path} (типове для всіх проєктів):\n\nwhisper = {{ url = \"http://127.0.0.1:18081\"; model = \"ggml-large-v3-turbo-q5_0.bin\"; }};",
};

/// `Error::Transcribe`.
const TRANSCRIBE: Msg = Msg {
    en: "the whisper server at {url} could not transcribe: {detail}",
    uk: "whisper-сервер за {url} не зміг розпізнати: {detail}",
};

/// `Error::TooLong`: read by the model, in a tool's result or in place of a
/// transcript (AGL-170, D4).
const TOO_LONG: Msg = Msg {
    en: "the audio is {minutes} min long, over {most}: transcribe it into a file with the `transcribe` tool",
    uk: "аудіо триває {minutes} хв, понад {most}: розпізнай його у файл інструментом `transcribe`",
};

/// The longest audio transcribed into the conversation, in seconds
/// (AGL-170, D4).
pub const LONGEST_HEARD: u64 = 600;

/// The name every unit of a whisper server starts with (D22).
pub const UNIT_PREFIX: &str = "agentLIBRE-whisper-server";

/// The whisper server of the project: its unit and settings.
#[derive(Debug)]
pub struct WhisperServer {
    pub unit: String,
    pub url: String,
    /// The certificate of the CA of an `https://` server (AGL-058, D12).
    pub private_ca: Option<String>,
    pub model: String,
    pub args: Vec<String>,
}

impl WhisperServer {
    /// The server of `project`, with `settings` the project's `[whisper]`
    /// over the user's. A project that is not registered has no unit
    /// (AGL-015, D14); `url` and `model` must be set.
    pub fn of(
        project: &Workspace,
        settings: &WhisperFile,
        user_path: &Path,
    ) -> Result<WhisperServer, error::Error> {
        let key = project.unit_key().ok_or_else(|| error::Error::from(crate::engine::error::Error::ProjectNotRegistered {
            project: project.project.clone(),
        }))?;
        let (Some(url), Some(model)) = (&settings.url, &settings.model) else {
            return Err(error::Error::Whisper(Error::NotSet {
                user_path: user_path.into(),
                project_path: project.dir.join(agentlibre_common::settings::SETTINGS_FILE),
            }));
        };
        Ok(WhisperServer {
            unit: format!("{UNIT_PREFIX}-{key}"),
            url: url.clone(),
            private_ca: settings.private_ca.clone(),
            model: model.clone(),
            args: settings.args.clone().unwrap_or_default(),
        })
    }
}

/// The arguments of `systemd-run` for the unit: whisper-server with the
/// model, the address, the language auto-detected (D22), then the
/// settings' `args`, which may set another language.
fn systemd_run_args(
    server: &WhisperServer,
    program: &Path,
    model: &Path,
    host: &str,
    port: u16,
) -> Vec<OsString> {
    let mut args: Vec<OsString> = [
        "--user",
        &format!("--unit={}", server.unit),
        "--collect",
        "--quiet",
        "--",
    ]
    .iter()
    .map(OsString::from)
    .collect();
    args.push(program.into());
    args.push("-m".into());
    args.push(model.into());
    for arg in ["--host", host, "--port", &port.to_string(), "-l", "auto"] {
        args.push(arg.into());
    }
    args.extend(server.args.iter().map(OsString::from));
    args
}

/// Brings the whisper server up when it does not answer (D10 of AGL-015).
pub fn ensure(
    server: &WhisperServer,
    models: &Path,
    path_var: Option<OsString>,
    say: &mut dyn FnMut(&str),
    lang: Lang,
) -> Result<(), error::Error> {
    let probe =
        Llama::with_ca(&server.url, server.private_ca.as_deref())?.naming_ca("whisper.private_ca");
    match health(&probe) {
        Health::Ready => return Ok(()),
        Health::Loading => return wait_ready(&probe, None, "whisper-server", say, lang),
        // A remote whisper whose certificate is not trusted says so, not
        // that it is not local (AGL-121, D4).
        Health::Down => {
            if let Some(error) = certificate_refused(&probe) {
                return Err(error);
            }
        }
    }
    if unit_active(&server.unit)? {
        return wait_ready(&probe, Some(&server.unit), "whisper-server", say, lang);
    }
    let (host, port) = local_address(&server.url).ok_or_else(|| error::Error::from(crate::engine::error::Error::NotLocalServer {
        url: server.url.clone(),
    }))?;
    if port_open(&host, port) {
        return Err(crate::engine::error::Error::PortBusy {
            url: server.url.clone(),
            units: Vec::new(),
        }
        .into());
    }
    let model = models.join(&server.model);
    if !model.is_file() {
        return Err(crate::engine::error::Error::WeightsFileMissing {
            key: "whisper.model".into(),
            path: model,
        }
        .into());
    }
    let program = find_program("whisper-server", path_var).ok_or_else(|| {
        error::Error::from(crate::engine::error::Error::EngineNotFound {
            engine: "whisper-server".into(),
        })
    })?;
    let output = Command::new("systemd-run")
        .args(systemd_run_args(server, &program, &model, &host, port))
        .stdin(Stdio::null())
        .output()
        .map_err(|source| error::Error::from(crate::engine::error::Error::Systemd {
            detail: source.to_string(),
        }))?;
    if !output.status.success() {
        return Err(crate::engine::error::Error::Systemd {
            detail: String::from_utf8_lossy(&output.stderr).trim().into(),
        }
        .into());
    }
    say(&tr!(
        lang,
        m::WHISPER_STARTING,
        model = server.model,
        url = server.url,
        unit = server.unit
    ));
    wait_ready(&probe, Some(&server.unit), "whisper-server", say, lang)
}

/// What whisper heard in an audio: its text and, when the server timed
/// them, its words (AGL-169, D3) and its phrases (AGL-170, D2).
#[derive(Debug, Default, PartialEq)]
pub struct Heard {
    pub text: String,
    pub words: Vec<Word>,
    pub segments: Vec<Segment>,
}

/// A phrase whisper heard, from `start_ms` of the audio (AGL-170, D2).
#[derive(Debug, Default, PartialEq)]
pub struct Segment {
    pub start_ms: u32,
    pub text: String,
}

/// What `wav` (16 kHz mono) says, by the whisper server at `url`.
/// The language each whisper server has heard (AGL-122, D11): from the
/// first answer that names one at the address, every request there says
/// it up front, and whisper stops hearing the language over again — the
/// detection costs the human three seconds a time.
static HEARD: std::sync::LazyLock<Mutex<HashMap<String, String>>> =
    std::sync::LazyLock::new(|| Mutex::new(HashMap::new()));

/// The language heard from the server at `url`, if any.
fn heard(url: &str) -> Option<String> {
    let map = HEARD.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    map.get(url).cloned()
}

/// The language named by an answer of the server at `url`.
fn remember(url: &str, language: &str) {
    let mut map = HEARD.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    map.insert(url.to_owned(), language.to_owned());
}

pub fn transcribe(
    url: &str,
    private_ca: Option<&str>,
    prompt: Option<&str>,
    wav: &[u8],
) -> Result<Heard, error::Error> {
    let boundary = "----agentLIBREwhisper7f3a9c";
    let mut body: Vec<u8> = Vec::new();
    // The verbose answer names the language and times the words (AGL-169,
    // D3); once the language is known it goes with every request, and
    // whisper stops hearing it over again (AGL-122, D11), nor weighs every
    // language for the answer.
    let language = heard(url);
    let mut fields: Vec<(&str, &str)> = vec![
        ("response_format", "verbose_json"),
        ("token_timestamps", "true"),
        ("no_language_probabilities", "true"),
        ("temperature", "0.0"),
    ];
    if let Some(language) = language.as_deref() {
        fields.push(("language", language));
    }
    // The tail of what came before, so the rest of a dictation keeps its
    // punctuation and its words (AGL-169, D5).
    if let Some(prompt) = prompt.filter(|p| !p.is_empty()) {
        fields.push(("prompt", prompt));
    }
    for (name, value) in fields {
        body.extend_from_slice(
            format!("--{boundary}\r\nContent-Disposition: form-data; name=\"{name}\"\r\n\r\n{value}\r\n")
                .as_bytes(),
        );
    }
    body.extend_from_slice(
        format!(
            "--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"audio.wav\"\r\n\
             Content-Type: audio/wav\r\n\r\n"
        )
        .as_bytes(),
    );
    body.extend_from_slice(wav);
    body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
    let fail = |detail: String| Error::Transcribe {
        url: url.into(),
        detail,
    };
    let mut response = crate::backend::agent(url, private_ca)?
        .post(format!("{}/inference", url.trim_end_matches('/')))
        .header(
            "Content-Type",
            format!("multipart/form-data; boundary={boundary}"),
        )
        .send(&body[..])
        .map_err(|error| fail(error.to_string()))?;
    let status = response.status().as_u16();
    let text = response
        .body_mut()
        .read_to_string()
        .map_err(|error| fail(error.to_string()))?;
    if status != 200 {
        return Err(fail(format!("{status}: {}", text.trim())).into());
    }
    let json: serde_json::Value = serde_json::from_str(&text).map_err(|error| fail(error.to_string()))?;
    if let Some(error) = json["error"].as_str() {
        return Err(fail(error.into()).into());
    }
    if let Some(detected) = json["language"].as_str() {
        remember(url, detected);
    }
    let text = json["text"]
        .as_str()
        .map(|text| text.split_whitespace().collect::<Vec<_>>().join(" "))
        .ok_or_else(|| fail("no `text` in the reply".into()))?;
    Ok(Heard { text, words: words_of(&json), segments: segments_of(&json) })
}

/// The phrases of a `verbose_json` answer (AGL-170, D2): each segment's
/// text, trimmed, from its start; the empty ones left out.
fn segments_of(json: &serde_json::Value) -> Vec<Segment> {
    json["segments"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|segment| {
            let text = segment["text"].as_str()?.split_whitespace().collect::<Vec<_>>().join(" ");
            let start = segment["start"].as_f64().unwrap_or(0.0);
            (!text.is_empty()).then(|| Segment { start_ms: (start * 1000.0).round().max(0.0) as u32, text })
        })
        .collect()
}

/// The timed words of a `verbose_json` answer (AGL-169, D3): whisper's
/// tokens, joined into a word from one that starts with a space to the
/// next such; a word starts with its first token and ends with its last.
/// An answer with a token not timed has no words.
fn words_of(json: &serde_json::Value) -> Vec<Word> {
    let mut words: Vec<Word> = Vec::new();
    let tokens = json["segments"]
        .as_array()
        .into_iter()
        .flatten()
        .flat_map(|segment| segment["words"].as_array().into_iter().flatten());
    for token in tokens {
        let (Some(piece), Some(start), Some(end)) =
            (token["word"].as_str(), token["start"].as_f64(), token["end"].as_f64())
        else {
            return Vec::new();
        };
        let ms = |seconds: f64| (seconds * 1000.0).round().max(0.0) as u32;
        let open = piece.starts_with(char::is_whitespace);
        let piece = piece.trim();
        if piece.is_empty() {
            continue;
        }
        match words.last_mut() {
            Some(word) if !open => {
                word.text.push_str(piece);
                word.end_ms = word.end_ms.max(ms(end));
            }
            _ => words.push(Word { text: piece.into(), start_ms: ms(start), end_ms: ms(end) }),
        }
    }
    words
}

/// Who turns a recording into text (AGL-051): the model of the Function when
/// it hears, whisper otherwise.
#[derive(Debug, PartialEq, Eq)]
enum Route {
    Model,
    /// The server of the Function still loads: whether it hears is not known.
    ModelLoading,
    Whisper,
}

/// The servers of a dictation, owned so that the REPL's input thread can hold
/// them (AGL-016, AGL-051).
pub struct Voice {
    /// The llama-server of the Function and its name for the human; the other
    /// kind does not take a recording.
    model: Option<(Llama, String)>,
    project: Workspace,
    settings: WhisperFile,
    user_path: PathBuf,
    models: PathBuf,
    path_var: Option<OsString>,
    lang: Lang,
}

impl Voice {
    /// The server `autostart` brings up for audio, as an owned value.
    pub fn of(autostart: &Autostart) -> Voice {
        let model = (autostart.effective.kind() == ServerKind::Llama)
            .then(|| autostart.what().ok())
            .flatten()
            .and_then(|what| {
                let ca = autostart.effective.llama_private_ca.as_deref();
                Some((Llama::with_ca(autostart.llama.url(), ca).ok()?, what))
            });
        Voice {
            model,
            project: autostart.project.clone(),
            settings: autostart.whisper.clone(),
            user_path: autostart.user_path.clone(),
            models: autostart.models.clone(),
            path_var: autostart.path_var.clone(),
            lang: autostart.lang,
        }
    }

    fn server(&self) -> Result<WhisperServer, error::Error> {
        WhisperServer::of(&self.project, &self.settings, &self.user_path)
    }

    fn route(&self) -> Result<Route, error::Error> {
        let Some((model, _)) = &self.model else {
            return Ok(Route::Whisper);
        };
        Ok(match health(model) {
            Health::Ready if model.hears_audio()? => Route::Model,
            Health::Loading => Route::ModelLoading,
            Health::Ready | Health::Down => Route::Whisper,
        })
    }
}

impl Voice {
    /// Whether whisper is set up for this project; the error says what is
    /// missing, before the human speaks.
    pub fn ready(&self) -> Result<(), error::Error> {
        match self.route()? {
            Route::Whisper => self.server().map(|_| ()),
            Route::Model | Route::ModelLoading => Ok(()),
        }
    }

    /// Brings the server up; returns when it answers (D6).
    pub fn warm_up(&self, say: &mut dyn FnMut(&str)) -> Result<(), error::Error> {
        match (self.route()?, &self.model) {
            (Route::ModelLoading, Some((model, what))) => {
                wait_ready(model, None, what, say, self.lang)
            }
            (Route::Whisper, _) => {
                let server = self.server()?;
                ensure(&server, &self.models, self.path_var.clone(), say, self.lang)
            }
            _ => Ok(()),
        }
    }

    /// What a 16 kHz mono WAV says, `prompt` the tail of the text that
    /// came before it when the WAV is the rest of a longer speech (AGL-169,
    /// D5). The model that hears gives no times of its words.
    pub fn transcribe(
        &self,
        wav: &[u8],
        prompt: Option<&str>,
        say: &mut dyn FnMut(&str),
    ) -> Result<Heard, error::Error> {
        if let (Route::Model, Some((model, _))) = (self.route()?, &self.model) {
            return Ok(Heard { text: model.transcribe(wav)?, ..Heard::default() });
        }
        let server = self.server()?;
        ensure(&server, &self.models, self.path_var.clone(), say, self.lang)?;
        transcribe(&server.url, server.private_ca.as_deref(), prompt, wav)
    }
}

impl Transcriber for Autostart {
    /// An audio over `LONGEST_HEARD` is `TooLong`, whisper not asked
    /// (AGL-170, D4).
    fn transcribe(&self, source: &Source, say: &mut dyn FnMut(&str)) -> Result<String, error::Error> {
        let wav = media::audio_to_wav(&source.bytes)?;
        let seconds = agentlibre_common::media::samples_of(&wav).len() as u64 / 16000;
        if seconds > LONGEST_HEARD {
            return Err(error::Error::Whisper(Error::TooLong { seconds }));
        }
        let server = WhisperServer::of(&self.project, &self.whisper, &self.user_path)?;
        ensure(&server, &self.models, self.path_var.clone(), say, self.lang)?;
        say(&tr!(self.lang, m::TRANSCRIBING, name = source.name));
        transcribe(&server.url, server.private_ca.as_deref(), None, &wav)
            .map(|heard| heard.text)
    }

    fn hear(&self, wav: &[u8], prompt: Option<&str>) -> Result<Heard, error::Error> {
        let server = WhisperServer::of(&self.project, &self.whisper, &self.user_path)?;
        ensure(&server, &self.models, self.path_var.clone(), &mut |_| {}, self.lang)?;
        transcribe(&server.url, server.private_ca.as_deref(), prompt, wav)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    fn registered(whisper: WhisperFile) -> (Workspace, WhisperFile) {
        let origin = format!("sha256:60af300abea6{}", "0".repeat(52));
        (
            Workspace {
                project: PathBuf::from("/p/agl-lite"),
                identity: "sha256:aa".into(),
                key: "agl-lite-60af300abea6".into(),
                dir: PathBuf::from("/d/agl-lite-60af300abea6"),
                function: None,
                server: Default::default(),
                whisper: WhisperFile::default(),
                search: Default::default(),
                origin: Some(origin),
            },
            whisper,
        )
    }

    #[test]
    fn the_unit_is_named_by_the_project_and_needs_url_and_model() {
        let (ws, settings) = registered(WhisperFile {
            url: Some("http://127.0.0.1:18081".into()),
            model: Some("w.bin".into()),
            args: Some(vec!["-t".into(), "12".into()]),
            ..WhisperFile::default()
        });
        let server = WhisperServer::of(&ws, &settings, Path::new("/c/settings.nix")).unwrap();
        assert_eq!(server.unit, "agentLIBRE-whisper-server-60af300abea6");
        assert_eq!(server.args, ["-t", "12"]);
        let (ws, partial) = registered(WhisperFile {
            url: Some("http://127.0.0.1:18081".into()),
            ..WhisperFile::default()
        });
        assert!(matches!(
            WhisperServer::of(&ws, &partial, Path::new("/c/settings.nix")),
            Err(error::Error::Whisper(Error::NotSet { .. }))
        ));
        // Not registered: no unit, as for llama-server (AGL-015, D14).
        let (mut ws, settings) = registered(WhisperFile::default());
        ws.origin = None;
        assert!(matches!(
            WhisperServer::of(&ws, &settings, Path::new("/c/settings.nix")),
            Err(error::Error::Engine(crate::engine::error::Error::ProjectNotRegistered { .. }))
        ));
    }

    #[test]
    fn the_voice_input_is_ready_only_when_whisper_is_set() {
        let (ws, settings) = registered(WhisperFile::default());
        let mut voice = Voice {
            model: None,
            project: ws,
            settings,
            user_path: PathBuf::from("/c/settings.nix"),
            models: PathBuf::from("/m"),
            path_var: None,
            lang: Lang::En,
        };
        assert!(matches!(voice.ready(), Err(error::Error::Whisper(Error::NotSet { .. }))));
        voice.settings = WhisperFile {
            url: Some("http://127.0.0.1:18081".into()),
            model: Some("w.bin".into()),
            ..WhisperFile::default()
        };
        assert!(voice.ready().is_ok());
    }

    /// A llama-server that answers `/health` with `status`, `/props` with
    /// `audio`, and the transcription with `heard`, and keeps the request.
    fn model_server(status: u16, audio: bool, heard: &'static str) -> (String, Arc<Mutex<String>>) {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let kept = Arc::new(Mutex::new(String::new()));
        let keep = kept.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { return };
                let mut request = Vec::new();
                let mut buffer = [0u8; 65536];
                loop {
                    let n = stream.read(&mut buffer).unwrap_or(0);
                    request.extend_from_slice(&buffer[..n]);
                    let text = String::from_utf8_lossy(&request);
                    let Some(head) = text.find("\r\n\r\n") else {
                        if n == 0 { break } else { continue }
                    };
                    let length = text[..head]
                        .lines()
                        .find_map(|line| line.to_lowercase().strip_prefix("content-length: ").map(str::to_owned))
                        .and_then(|value| value.trim().parse::<usize>().ok())
                        .unwrap_or(0);
                    if n == 0 || request.len() >= head + 4 + length {
                        break;
                    }
                }
                let text = String::from_utf8_lossy(&request).into_owned();
                let (code, body) = if text.starts_with("GET /health") {
                    (status, "{}".to_owned())
                } else if text.starts_with("GET /props") {
                    (200, format!("{{\"modalities\":{{\"audio\":{audio}}}}}"))
                } else {
                    *keep.lock().unwrap() = text;
                    (200, format!("{{\"choices\":[{{\"message\":{{\"content\":\"{heard}\"}}}}]}}"))
                };
                let _ = write!(stream, "HTTP/1.1 {code} X\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
            }
        });
        (url, kept)
    }

    fn voice_of(url: Option<&str>, settings: WhisperFile) -> Voice {
        let (ws, settings) = registered(settings);
        Voice {
            model: url.map(|url| (Llama::new(url), "the model".to_owned())),
            project: ws,
            settings,
            user_path: PathBuf::from("/c/settings.nix"),
            models: PathBuf::from("/m"),
            path_var: None,
            lang: Lang::En,
        }
    }

    #[test]
    fn a_model_that_hears_takes_the_dictation_with_no_whisper_set() {
        let (url, kept) = model_server(200, true, "words");
        let voice = voice_of(Some(&url), WhisperFile::default());
        assert_eq!(voice.route().unwrap(), Route::Model);
        assert!(voice.ready().is_ok());
        assert!(voice.warm_up(&mut |_| {}).is_ok());
        assert_eq!(voice.transcribe(b"RIFF", None, &mut |_| {}).unwrap(), Heard { text: "words".into(), ..Heard::default() });
        let request = kept.lock().unwrap().clone();
        assert!(request.starts_with("POST /v1/chat/completions"), "{request}");
        assert!(request.contains("input_audio") && request.contains(&crate::media::base64(b"RIFF")));
    }

    #[test]
    fn a_model_that_does_not_hear_leaves_the_dictation_to_whisper() {
        let (url, _) = model_server(200, false, "");
        let voice = voice_of(Some(&url), WhisperFile::default());
        assert_eq!(voice.route().unwrap(), Route::Whisper);
        assert!(matches!(voice.ready(), Err(error::Error::Whisper(Error::NotSet { .. }))));
        // The other kind of server, and one that is down, the same.
        let voice = voice_of(None, WhisperFile::default());
        assert_eq!(voice.route().unwrap(), Route::Whisper);
        let voice = voice_of(Some("http://127.0.0.1:9"), WhisperFile::default());
        assert_eq!(voice.route().unwrap(), Route::Whisper);
    }

    #[test]
    fn a_server_that_still_loads_lets_the_human_speak() {
        let (url, _) = model_server(503, true, "");
        let voice = voice_of(Some(&url), WhisperFile::default());
        assert_eq!(voice.route().unwrap(), Route::ModelLoading);
        assert!(voice.ready().is_ok());
    }

    #[test]
    fn the_unit_runs_whisper_server_with_the_language_auto_and_the_args_after() {
        let server = WhisperServer {
            unit: "agentLIBRE-whisper-server-60af300abea6".into(),
            url: "http://127.0.0.1:18081".into(),
            private_ca: None,
            model: "w.bin".into(),
            args: vec!["-t".into(), "12".into(), "-l".into(), "uk".into()],
        };
        let args = systemd_run_args(
            &server,
            Path::new("/bin/whisper-server"),
            Path::new("/m/w.bin"),
            "127.0.0.1",
            18081,
        );
        let args: Vec<&str> = args.iter().map(|a| a.to_str().unwrap()).collect();
        assert_eq!(
            args,
            [
                "--user",
                "--unit=agentLIBRE-whisper-server-60af300abea6",
                "--collect",
                "--quiet",
                "--",
                "/bin/whisper-server",
                "-m",
                "/m/w.bin",
                "--host",
                "127.0.0.1",
                "--port",
                "18081",
                "-l",
                "auto",
                "-t",
                "12",
                "-l",
                "uk"
            ]
        );
    }

    /// A one-request HTTP server that answers with `reply`; returns the
    /// URL and what the request was.
    fn one_reply(status: u16, reply: &'static str) -> (String, std::thread::JoinHandle<Vec<u8>>) {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let handle = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut request = Vec::new();
            let mut buffer = [0u8; 4096];
            // Read the head, then as much body as the length says.
            loop {
                let n = stream.read(&mut buffer).unwrap();
                request.extend_from_slice(&buffer[..n]);
                let text = String::from_utf8_lossy(&request).to_string();
                if let Some(end) = text.find("\r\n\r\n") {
                    let length = text[..end]
                        .lines()
                        .find_map(|line| line.to_lowercase().strip_prefix("content-length: ").and_then(|v| v.trim().parse::<usize>().ok()))
                        .unwrap_or(0);
                    if request.len() >= end + 4 + length {
                        break;
                    }
                }
                if n == 0 {
                    break;
                }
            }
            let _ = write!(
                stream,
                "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{reply}",
                reply.len()
            );
            request
        });
        (url, handle)
    }

    /// The URL of a two-request fake server and its thread, which gives
    /// back both requests in their order.
    type TwoReplies = (String, std::thread::JoinHandle<(Vec<u8>, Vec<u8>)>);

    /// A two-request HTTP server that answers `first`, then `second`;
    /// returns the URL and both requests in their order.
    fn two_replies(first: &'static str, second: &'static str) -> TwoReplies {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let handle = std::thread::spawn(move || {
            let mut requests = Vec::new();
            for reply in [first, second] {
                let (mut stream, _) = listener.accept().unwrap();
                let mut request = Vec::new();
                let mut buffer = [0u8; 4096];
                loop {
                    let n = stream.read(&mut buffer).unwrap_or(0);
                    request.extend_from_slice(&buffer[..n]);
                    let text = String::from_utf8_lossy(&request).to_string();
                    if let Some(end) = text.find("\r\n\r\n") {
                        let length = text[..end]
                            .lines()
                            .find_map(|line| line.to_lowercase().strip_prefix("content-length: ").and_then(|v| v.trim().parse::<usize>().ok()))
                            .unwrap_or(0);
                        if request.len() >= end + 4 + length {
                            break;
                        }
                    }
                    if n == 0 {
                        break;
                    }
                }
                let _ = write!(
                    stream,
                    "HTTP/1.1 200 X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{reply}",
                    reply.len()
                );
                requests.push(request);
            }
            let second = requests.pop().unwrap();
            (requests.pop().unwrap(), second)
        });
        (url, handle)
    }

    #[test]
    fn the_audio_goes_as_a_multipart_form_and_the_text_comes_back_trimmed() {
        let (url, handle) = one_reply(200, "{\"text\":\" And so my fellow Americans,\\n ask not\\n\"}");
        let heard = transcribe(&url, None, None, b"RIFFwav").unwrap();
        assert_eq!(heard.text, "And so my fellow Americans, ask not");
        assert!(heard.words.is_empty());
        let request = String::from_utf8_lossy(&handle.join().unwrap()).to_string();
        assert!(request.starts_with("POST /inference HTTP/1.1"), "{request}");
        assert!(request.contains("multipart/form-data; boundary="));
        assert!(request.contains("name=\"file\"; filename=\"audio.wav\""));
        assert!(request.contains("name=\"response_format\"\r\n\r\nverbose_json"));
        assert!(request.contains("name=\"token_timestamps\"\r\n\r\ntrue"));
        assert!(!request.contains("name=\"prompt\""), "{request}");
        assert!(request.contains("RIFFwav"));
    }

    #[test]
    fn a_heard_language_goes_with_every_request_afterwards() {
        // AGL-122, D11: the server names its language once, every request
        // to that address after that says it up front and saves the
        // three-second re-hearing.
        let (url, handle) =
            two_replies("{\"text\":\" hi\",\"language\":\"russian\"}", "{\"text\":\" again\"}");
        transcribe(&url, None, None, b"x").unwrap();
        transcribe(&url, None, None, b"x").unwrap();
        let (first, second) = handle.join().unwrap();
        let first = String::from_utf8_lossy(&first).to_string();
        let second = String::from_utf8_lossy(&second).to_string();
        assert!(!first.contains("name=\"language\""), "{first}");
        assert!(second.contains("name=\"language\"\r\n\r\nrussian"), "{second}");
        assert!(second.contains("name=\"response_format\"\r\n\r\nverbose_json"));
    }

    #[test]
    fn the_prompt_goes_with_the_audio() {
        let (url, handle) = one_reply(200, "{\"text\":\" more\"}");
        transcribe(&url, None, Some("said before"), b"x").unwrap();
        let request = String::from_utf8_lossy(&handle.join().unwrap()).to_string();
        assert!(request.contains("name=\"prompt\"\r\n\r\nsaid before"), "{request}");
    }

    #[test]
    fn the_segments_are_the_phrases_with_their_starts() {
        // AGL-170, D2.
        let json: serde_json::Value = serde_json::from_str(
            r#"{"segments":[{"text":" And so,\n my fellow","start":0.32},{"text":"  ","start":2.0},{"text":" ask not","start":3.49}]}"#,
        )
        .unwrap();
        assert_eq!(
            segments_of(&json),
            [
                Segment { start_ms: 320, text: "And so, my fellow".into() },
                Segment { start_ms: 3490, text: "ask not".into() },
            ]
        );
    }

    #[test]
    fn the_tokens_join_into_timed_words() {
        // AGL-169, D3: whisper-server 1.9.5's answer for jfk.wav, cut;
        // a token without a leading space belongs to the word before.
        let json: serde_json::Value = serde_json::from_str(
            r#"{"text":" And so, my fellow","segments":[
                {"words":[{"word":" And","start":0.32,"end":0.37},{"word":" so","start":0.37,"end":0.53},
                          {"word":",","start":0.69,"end":0.86}]},
                {"words":[{"word":" my","start":0.86,"end":1.11},{"word":" fel","start":1.11,"end":1.5},
                          {"word":"low","start":1.5,"end":1.85}]}]}"#,
        )
        .unwrap();
        let word = |text: &str, start_ms, end_ms| Word { text: text.into(), start_ms, end_ms };
        assert_eq!(
            words_of(&json),
            [word("And", 320, 370), word("so,", 370, 860), word("my", 860, 1110), word("fellow", 1110, 1850)]
        );
        // A token without its times: no words at all, not half of them.
        let json: serde_json::Value =
            serde_json::from_str(r#"{"segments":[{"words":[{"word":" a","start":0.1,"end":0.2},{"word":" b"}]}]}"#).unwrap();
        assert!(words_of(&json).is_empty());
    }

    #[test]
    fn a_whisper_error_is_an_error_with_its_text() {
        let (url, handle) = one_reply(500, "{\"error\":\"boom\"}");
        let error = transcribe(&url, None, None, b"x").unwrap_err();
        handle.join().unwrap();
        assert!(matches!(&error, error::Error::Whisper(Error::Transcribe { detail, .. }) if detail.contains("500") && detail.contains("boom")));
        let (url, handle) = one_reply(200, "{\"error\":\"no audio\"}");
        let error = transcribe(&url, None, None, b"x").unwrap_err();
        handle.join().unwrap();
        assert!(matches!(&error, error::Error::Whisper(Error::Transcribe { detail, .. }) if detail == "no audio"));
    }
}
