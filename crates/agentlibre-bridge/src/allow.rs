//! The requests a device may send (D9): what the apps need, and `open` only
//! to resume a session — no new session in a directory the phone names.
//! AGL-173 D7 adds the REPL's commands of a session the apps take: `/new`
//! on its plane, `/rename`, `/compact`, the run's inbox, `/memory` and
//! `/remember`.

use agentlibre_proto::Request;

/// Whether `request` goes on to the daemon. Every request is named, so that
/// a new one is refused until it is decided here.
pub fn allowed(request: &Request) -> bool {
    match request {
        Request::Hello { .. }
        | Request::Sessions
        | Request::Subscribe { .. }
        | Request::History { .. }
        | Request::Say { .. }
        | Request::Stop { .. }
        | Request::Answer { .. }
        // A device's dictation is one pass (AGL-127, D5; AGL-169): the
        // live hearing, with its prompt, is the REPL's and the chat's.
        | Request::Transcribe { prompt: None, .. }
        | Request::Close { .. }
        // The list of the past alone, of AGL-126's requests (its D5).
        | Request::Past { .. }
        // A session's own commands (AGL-173, D7).
        | Request::New { .. }
        | Request::Rename { .. }
        | Request::Compact { .. }
        | Request::Queue { .. }
        | Request::Unqueue { .. }
        | Request::Look { .. }
        | Request::Remove { .. }
        | Request::Remember { .. } => true,
        Request::Open(open) => open.resume.is_some(),
        Request::Record { .. }
        | Request::Transcribe { prompt: Some(_), .. }
        | Request::Flow { .. }
        | Request::Planes { .. }
        | Request::Functions { .. }
        | Request::Function { .. }
        // The daemon's own death is no device's command (AGL-147, D3).
        | Request::DaemonRestart
        // A device has no terminal to lose (AGL-154, D1).
        | Request::End { .. } => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use agentlibre_proto::{Attached, FlowVerb, FunctionVerb, Look, MediaKind, Open, UnqueueTarget, VERSION};

    fn audio() -> Attached {
        Attached {
            number: 1,
            kind: MediaKind::Audio,
            name: "voice.m4a".into(),
            ext: "m4a".into(),
            base64: String::new(),
        }
    }

    #[test]
    fn the_first_versions_requests_go_on() {
        let s = || "s".to_owned();
        for request in [
            Request::Hello {
                version: VERSION,
                human: true,
                lang: "en".into(),
                pid: 0,
            },
            Request::Sessions,
            Request::Subscribe { session: None },
            Request::Subscribe { session: Some(s()) },
            Request::History { session: s() },
            Request::Say {
                session: s(),
                message: "hi".into(),
                attached: vec![audio()],
                reasoning: None,
            },
            Request::Stop { session: s() },
            Request::Answer {
                question: 1,
                answer: Some("y".into()),
            },
            Request::Transcribe {
                session: s(),
                audio: audio(),
                prompt: None,
            },
            Request::Close { session: s() },
            Request::Past {
                dir: None,
                plane: None,
                limit: 20,
            },
            Request::Open(Open {
                dir: "/w".into(),
                resume: Some("last".into()),
                ..Open::default()
            }),
        ] {
            assert!(allowed(&request), "{request:?}");
        }
    }

    #[test]
    fn a_live_hearing_is_not_for_a_device() {
        // AGL-127, D5; AGL-169: the one pass goes on, a hearing with a
        // prompt does not.
        let transcribe = |prompt: Option<&str>| Request::Transcribe {
            session: "s".into(),
            audio: audio(),
            prompt: prompt.map(str::to_owned),
        };
        assert!(allowed(&transcribe(None)));
        assert!(!allowed(&transcribe(Some("before"))));
    }

    #[test]
    fn a_sessions_own_commands_go_on() {
        // AGL-173, D7.
        let s = || "s".to_owned();
        for request in [
            Request::New { session: s() },
            Request::Rename {
                session: s(),
                name: "n".into(),
            },
            Request::Compact {
                session: s(),
                reasoning: None,
            },
            Request::Queue { session: s() },
            Request::Unqueue {
                session: s(),
                target: UnqueueTarget::All,
            },
            Request::Look {
                session: s(),
                look: Look::List,
            },
            Request::Remove {
                session: s(),
                name: "n".into(),
            },
            Request::Remember {
                session: s(),
                name: "n".into(),
                text: "t".into(),
                workspace: false,
            },
        ] {
            assert!(allowed(&request), "{request:?}");
        }
    }

    #[test]
    fn a_session_elsewhere_the_functions_and_the_flows_are_refused() {
        let s = || "s".to_owned();
        for request in [
            Request::Open(Open {
                dir: "/etc".into(),
                ..Open::default()
            }),
            Request::Record {
                session: s(),
                lines: Vec::new(),
            },
            Request::Planes {
                dir: "/w".into(),
                name: None,
            },
            Request::Functions {
                dir: "/w".into(),
                plane: None,
            },
            Request::Function {
                dir: "/w".into(),
                plane: None,
                verb: FunctionVerb::Delete { name: "f".into() },
            },
            Request::Flow {
                plane: "p".into(),
                verb: FlowVerb::List,
            },
            Request::DaemonRestart,
        ] {
            assert!(!allowed(&request), "{request:?}");
        }
    }
}
