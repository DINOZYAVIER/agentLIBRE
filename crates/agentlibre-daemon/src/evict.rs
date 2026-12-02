//! Two sessions that push each other out of one engine (AGL-168): the engine
//! parks a conversation it switches away from only when the snapshot fits
//! the RAM; when it does not, the session that comes back reads its whole
//! prompt again. The daemon sees that after the fact in the prompt's
//! progress (D1) and tells the human once per pair (D3): a line in the
//! session's record and its clients, and a desktop card (D2), with the
//! figures and the advice to compact the bigger one (D4).

use super::*;

use agentlibre_common::i18n::Msg;
use agentlibre_core::agent::Report;
use agentlibre_core::session::Event;

/// The least prompt whose re-read is told (D5): one prefill chunk of the
/// Function; a shorter one is read again in seconds.
pub(crate) const LEAST_PROMPT: usize = 16384;

/// The share of the prompt under which the cache counts as having given
/// nothing (D5): a tenth.
const CACHE_SHARE: usize = 10;

/// A re-read of a session's prompt that another session caused (D1, D4).
#[derive(Debug, PartialEq)]
pub(crate) struct Reread {
    /// The session that read its prompt again, and its tokens.
    pub session: String,
    pub tokens: usize,
    /// The session whose step came between, and its last prompt's tokens.
    pub other: String,
    pub other_tokens: usize,
    /// The tokens read again, and the seconds it took.
    pub read: usize,
    pub secs: u64,
}

/// What the daemon keeps of the engines' reads (D1, D3).
#[derive(Default)]
pub(crate) struct Watch {
    /// The tokens of each session's last prompt, once the engine read one.
    prompts: HashMap<String, usize>,
    /// By engine (a session's `clock`), the session of its last read.
    last: HashMap<String, String>,
    /// The pairs already told, each in one order.
    told: HashSet<(String, String)>,
}

/// What `item` of the session `id`, on the engine `clock`, says of the
/// engine's cache: a prompt read in full after another session's step on
/// the same engine is a `Reread`, told once per pair (D3); a compaction
/// forgets the pairs of the session.
pub(crate) fn read(watch: &mut Watch, id: &str, clock: &str, item: &Sent) -> Option<Reread> {
    let progress = match item {
        Sent::Report(Report::Event(Event::Compact { .. })) => {
            forget(watch, id);
            return None;
        }
        Sent::Report(Report::PromptProgress(progress)) => progress,
        _ => return None,
    };
    // Only the progress of the read's end counts: `processed` holds `cache`.
    if progress.processed < progress.total {
        return None;
    }
    // A session the engine has not served in this daemon reads in full anyway.
    let served = watch.prompts.insert(id.to_owned(), progress.total).is_some();
    let before = watch.last.insert(clock.to_owned(), id.to_owned());
    let other = before.filter(|other| other != id)?;
    if !served
        || progress.total < LEAST_PROMPT
        || progress.cache * CACHE_SHARE >= progress.total
    {
        return None;
    }
    let other_tokens = *watch.prompts.get(&other)?;
    if !watch.told.insert(pair(id, &other)) {
        return None;
    }
    Some(Reread {
        session: id.to_owned(),
        tokens: progress.total,
        other,
        other_tokens,
        read: progress.total - progress.cache,
        secs: progress.time_ms.div_ceil(1000),
    })
}

/// The pairs of `id` are forgotten: it unloaded or compacted (D3).
pub(crate) fn forget(watch: &mut Watch, id: &str) {
    watch.told.retain(|(a, b)| a != id && b != id);
    watch.last.retain(|_, last| last != id);
    watch.prompts.remove(id);
}

/// The pair of two sessions, in one order.
fn pair(a: &str, b: &str) -> (String, String) {
    if a <= b {
        (a.to_owned(), b.to_owned())
    } else {
        (b.to_owned(), a.to_owned())
    }
}

/// The re-read told (D2): a line of the session's record, after what its
/// run does now; the same line to its clients at once; a card to the
/// clients that watch every session. Each in its client's language.
pub(crate) fn tell(state: &mut State, reread: &Reread) {
    let label = |id: &str| {
        state
            .sessions
            .get(id)
            .and_then(|entry| entry.opened.session.name.clone())
            .unwrap_or_else(|| id.chars().take(8).collect())
    };
    let (bigger, _) = if reread.tokens >= reread.other_tokens {
        (label(&reread.session), reread.tokens)
    } else {
        (label(&reread.other), reread.other_tokens)
    };
    let other = label(&reread.other);
    let text = |lang: Lang| {
        tr!(
            lang,
            REREAD,
            read = reread.read,
            secs = reread.secs,
            other = other,
            other_tokens = reread.other_tokens,
            tokens = reread.tokens,
            bigger = bigger
        )
        .to_string()
    };
    let Some(entry) = state.sessions.get_mut(&reread.session) else {
        return;
    };
    // The record's language is a client's of the session; English else.
    let lang = entry
        .holders
        .iter()
        .chain(entry.subscribers.iter())
        .find_map(|client| state.clients.get(client).map(|c| c.lang))
        .unwrap_or(Lang::En);
    entry.push(Command::Append(vec![Event::System {
        text: text(lang),
        failed: false,
    }]));
    entry.origins.push_back(Origin {
        client: NO_CLIENT,
        text: None,
    });
    let subscribers = entry.subscribers.clone();
    for client in &subscribers {
        let Some(to) = state.clients.get(client) else { continue };
        let sent = proto::Sent::Report(proto::Report::Event(proto::Event::System {
            text: text(to.lang),
            failed: false,
        }));
        write(&to.out, &Reply::Sent {
            session: reread.session.clone(),
            sent,
        });
    }
    for client in state.everyone.iter() {
        let Some(to) = state.clients.get(client) else { continue };
        write(&to.out, &Reply::Sent {
            session: reread.session.clone(),
            sent: proto::Sent::Notice(text(to.lang)),
        });
    }
}

/// `tell`'s line (D4).
const REREAD: Msg = Msg {
    en: "the engine read {read} tokens of this session's prompt again ({secs} s): session {other} ({other_tokens} tokens) pushed it out of the engine's memory, and with this one ({tokens} tokens) they do not fit together. Compact the bigger one, {bigger}, with /compact, or close one of them",
    uk: "рушій знову прочитав {read} токенів промпту цієї сесії ({secs} с): сесія {other} ({other_tokens} токенів) витіснила її з пам'яті рушія, і разом з цією ({tokens} токенів) вони не вміщаються. Стисни більшу, {bigger}, через /compact, або закрий одну з них",
};

#[cfg(test)]
mod tests {
    use super::*;
    use agentlibre_core::backend::PromptProgress;

    /// The end of a prompt's read: `total` tokens, `cache` of them kept.
    fn read_of(total: usize, cache: usize) -> Sent {
        Sent::Report(Report::PromptProgress(PromptProgress {
            total,
            cache,
            processed: total,
            time_ms: 61_500,
        }))
    }

    /// `read` of `item` by a session named `id@engine`: `a@e` is the
    /// session `a` on the engine `e`.
    fn probe(watch: &mut Watch, id: &str, item: Sent) -> Option<Reread> {
        let (id, clock) = id.split_once('@').expect("id@engine");
        read(watch, id, clock, &item)
    }

    #[test]
    fn a_full_read_after_another_sessions_step_is_told_once() {
        let mut state = Watch::default();
        assert_eq!(probe(&mut state, "a@e", read_of(90_000, 0)), None);
        assert_eq!(probe(&mut state, "b@e", read_of(20_000, 0)), None);
        let reread = probe(&mut state, "a@e", read_of(91_000, 1_000)).expect("a re-read");
        assert_eq!(
            reread,
            Reread {
                session: "a".into(),
                tokens: 91_000,
                other: "b".into(),
                other_tokens: 20_000,
                read: 90_000,
                secs: 62,
            }
        );
        // The same pair is told once (D3), whichever of them reads again.
        assert_eq!(probe(&mut state, "b@e", read_of(21_000, 0)), None);
        assert_eq!(probe(&mut state, "a@e", read_of(92_000, 0)), None);
    }

    #[test]
    fn a_kept_cache_a_short_prompt_or_the_same_session_is_not_told() {
        let mut state = Watch::default();
        probe(&mut state, "a@e", read_of(90_000, 0));
        // The same session again: no other step came between.
        assert_eq!(probe(&mut state, "a@e", read_of(91_000, 0)), None);
        probe(&mut state, "b@e", read_of(20_000, 0));
        // The cache gave the prompt back.
        assert_eq!(probe(&mut state, "a@e", read_of(92_000, 90_000)), None);
        probe(&mut state, "b@e", read_of(21_000, 0));
        // Under one chunk, read again in seconds (D5): not told.
        let mut short = Watch::default();
        probe(&mut short, "x@e", read_of(10_000, 0));
        probe(&mut short, "y@e", read_of(10_000, 0));
        assert_eq!(probe(&mut short, "x@e", read_of(10_500, 0)), None);
        // Another engine's step is no other step of this one.
        probe(&mut state, "c@f", read_of(50_000, 0));
        assert_eq!(probe(&mut state, "c@f", read_of(50_500, 0)), None);
    }

    #[test]
    fn a_compaction_forgets_the_pair() {
        let mut state = Watch::default();
        probe(&mut state, "a@e", read_of(90_000, 0));
        probe(&mut state, "b@e", read_of(20_000, 0));
        assert!(probe(&mut state, "a@e", read_of(91_000, 0)).is_some());
        let compact = Sent::Report(Report::Event(Event::Compact {
            summary: "s".into(),
            question: None,
        }));
        assert_eq!(probe(&mut state, "a@e", compact), None);
        // After it the pair is told again, by the first re-read: b's.
        probe(&mut state, "a@e", read_of(30_000, 0));
        let again = probe(&mut state, "b@e", read_of(21_000, 0)).expect("told again");
        assert_eq!((again.session.as_str(), again.other.as_str()), ("b", "a"));
    }
}
