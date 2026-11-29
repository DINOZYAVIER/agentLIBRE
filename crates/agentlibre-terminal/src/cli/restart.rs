//! `agl restart` (AGL-147, D3): the daemon moves its own unit and ends;
//! this says the word once the daemon has taken it. The engine keeps its
//! weights; the clients wait it out and come back on the new build.

use std::process::ExitCode;

use agentlibre_common::i18n::{Lang, m};
use agentlibre_common::outln;
use agentlibre_common::paths::Paths;
use agentlibre_common::tr;
use agentlibre_surface::daemon;
use agentlibre_proto::Request;

use crate::error::Error;

pub fn run(paths: &Paths, lang: Lang) -> Result<ExitCode, Error> {
    // Nothing to restart when no daemon answers: this starts none (D3).
    let client = daemon::connect(paths, false, lang, false)?;
    // The daemon's `Ok` arrives before its death; a forked daemon's
    // refusal arrives as the error, in its own words.
    client.ask(&Request::DaemonRestart, &mut |_| {}).map_err(Error::from)?;
    outln!("{}", tr!(lang, m::DAEMON_RESTARTS));
    Ok(ExitCode::SUCCESS)
}
