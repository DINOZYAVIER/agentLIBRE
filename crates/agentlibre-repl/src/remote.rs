//! The terminal as a client of the daemon (AGL-076, D5): its session
//! opened there, the questions of its plane asked of the human, its
//! Ctrl-C sent as `stop`, and its voice transcribed there (D15).

use std::path::Path;
use std::sync::Arc;
use std::thread;
use std::time::Duration;

use agentlibre_client::Remote;
use agentlibre_proto::{self as proto, Ask, Reply, Request};

use agentlibre_common::reasoning::ReasoningLevel;
use crate::error::Error;
use agentlibre_common::i18n::Lang;
use crate::interrupt;
use agentlibre_common::paths::Paths;

/// What the terminal opens.
pub struct Opening<'a> {
    pub cwd: &'a Path,
    pub plane: Option<&'a str>,
    pub resume: Option<&'a str>,
    pub function: Option<&'a str>,
    pub reasoning: Option<ReasoningLevel>,
    pub yes: bool,
    pub one_request: bool,
    pub start_server: bool,
}

/// Opens the session in the daemon, started when none answers (D6); the
/// lines of the opening go to stderr and its questions to the human on the
/// plain terminal when there is one (D11).
pub fn open(paths: &Paths, opening: Opening, lang: Lang) -> Result<(Arc<Remote>, proto::Opened), Error> {
    let human = agentlibre_common::tty::is_interactive();
    let client = agentlibre_surface::daemon::connect(paths, human, lang, true)?;
    let request = Request::Open(proto::Open {
        dir: opening.cwd.to_string_lossy().into_owned(),
        plane: opening.plane.map(str::to_owned),
        resume: opening.resume.map(str::to_owned),
        function: opening.function.map(str::to_owned),
        reasoning: opening.reasoning.map(|level| level.name().to_owned()),
        yes: opening.yes,
        one_request: opening.one_request,
        start_server: opening.start_server,
    });
    let reply = client.ask(&request, &mut |reply| match reply {
        Reply::Sent {
            sent: proto::Sent::Line(line),
            ..
        } => eprintln!("{line}"),
        Reply::Question { question, ask, text, .. } => {
            let answer = if human { asked(ask, &text, lang) } else { None };
            let _ = client.send(&Request::Answer { question, answer });
        }
        _ => {}
    })?;
    let Reply::Opened(opened) = reply else {
        return Err(Error::Surface(agentlibre_surface::Error::Client(agentlibre_client::Error::Daemon {
            detail: format!("an unexpected reply: {reply:?}"),
        })));
    };
    let mut remote = Remote::new(client, opened.session.id.clone());
    // A question of a turn of `-p` is asked on the plain terminal, as the
    // opening's; the REPL's terminal is its own, and the stdin session has
    // none: theirs are not answered (D11).
    if human && opening.one_request {
        remote.answer = Box::new(move |ask, text| asked(ask, text, lang));
    }
    Ok((Arc::new(remote), opened))
}

/// A question asked of the human on the plain terminal.
pub fn asked(ask: Ask, text: &str, lang: Lang) -> Option<String> {
    match ask {
        Ask::Yes => Some(if agentlibre_common::tty::ask_yes(text, lang) { "y" } else { "n" }.into()),
        Ask::Line => agentlibre_common::tty::ask_line(text),
    }
}

/// The REPL's second connection to the daemon (AGL-141, D6; AGL-145, D5, D6):
/// a message sent while a turn runs goes to the plane's inbox at once, and
/// the inbox is listed, deleted and cleared over this connection, so the
/// session's own read of its replies stays whole.
pub struct Extra {
    client: Option<agentlibre_client::Client>,
}

impl Extra {
    /// A connection beside the session's own, to the daemon it works in;
    /// none when the daemon cannot be reached, which leaves the REPL with
    /// the queue of its own thread.
    pub fn new(paths: &Paths, lang: Lang) -> Extra {
        Extra {
            client: agentlibre_surface::daemon::connect(paths, false, lang, false).ok(),
        }
    }

    /// No connection: every ask of the inbox answers nothing (the tests').
    #[cfg(test)]
    pub fn offline() -> Extra {
        Extra { client: None }
    }

    /// A message to the inbox, no reply read: the daemon tells its `Ok` and
    /// the turn's reports to the subscribers, and this connection is not one
    /// (AGL-141, D6).
    pub fn say(&self, session: &str, message: String, attached: Vec<proto::Attached>) {
        if let Some(client) = &self.client {
            let _ = client.send(&Request::Say {
                session: session.to_owned(),
                message,
                attached,
                reasoning: None,
            });
        }
    }

    /// What waits in the inbox now, with the ids `Unqueue` names (D5).
    pub fn inbox(&self, session: &str) -> Vec<proto::InboxMessage> {
        self.ask(Request::Queue { session: session.to_owned() })
    }

    /// Takes messages out of the inbox; what waits after it (D5, D6).
    pub fn unqueue(&self, session: &str, target: proto::UnqueueTarget) -> Vec<proto::InboxMessage> {
        self.ask(Request::Unqueue { session: session.to_owned(), target })
    }

    fn ask(&self, request: Request) -> Vec<proto::InboxMessage> {
        let Some(client) = &self.client else { return Vec::new() };
        match client.ask(&request, &mut |_| {}) {
            Ok(Reply::Inbox { entries, .. }) => entries,
            _ => Vec::new(),
        }
    }
}

/// The terminal's Ctrl-C, its stop's flag, is sent as `stop` (D5).
pub fn forward_stop(remote: &Arc<Remote>) {
    let remote = Arc::clone(remote);
    thread::spawn(move || {
        loop {
            if interrupt::requested() {
                remote.stop();
                // The next Ctrl-C asks again; a second during a turn exits
                // as before (D111 to D113).
                while interrupt::requested() {
                    thread::sleep(Duration::from_millis(50));
                }
            }
            thread::sleep(Duration::from_millis(50));
        }
    });
}
