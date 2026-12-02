//! The session's half of the daemon: `open`, `tell`, the plain commands (AGL-121, D28): split off `daemon/mod.rs`.

use super::*;

use super::flow::Message;

/// The inbox's messages as the wire names them (AGL-145, D5).
pub(crate) fn inbox_of(entry: &Entry) -> Vec<proto::InboxMessage> {
    entry
        .inbox
        .messages()
        .into_iter()
        .map(|(id, text)| proto::InboxMessage { id, text })
        .collect()
}

/// Tells the session's subscribers, and those of every session, how many
/// messages wait in its run's inbox (AGL-145, D7).
pub(crate) fn tell_inbox(state: &mut State, id: &str) {
    let Some(entry) = state.sessions.get(id) else { return };
    let sent = proto::Sent::Report(proto::Report::Inbox(entry.inbox.count()));
    let mut targets: HashSet<u64> = entry.subscribers.clone();
    targets.extend(state.everyone.iter().copied());
    for client in targets {
        let Some(to) = state.clients.get(&client) else { continue };
        write(&to.out, &Reply::Sent { session: id.to_owned(), sent: sent.clone() });
    }
}

/// Tells the session's subscribers, and those of every session, the
/// countdown of its auto continue (AGL-142, D4): `0` takes the line away.
pub(crate) fn tell_auto(state: &mut State, id: &str, secs: u32) {
    let Some(entry) = state.sessions.get(id) else { return };
    let sent = proto::Sent::Report(proto::Report::Auto(secs));
    let mut targets: HashSet<u64> = entry.subscribers.clone();
    targets.extend(state.everyone.iter().copied());
    for client in targets {
        let Some(to) = state.clients.get(&client) else { continue };
        write(&to.out, &Reply::Sent { session: id.to_owned(), sent: sent.clone() });
    }
}

/// The client of a command agl sends itself (AGL-142, D1): no socket stands
/// behind it, so nothing is written back and no client's `Done` is `yours`.
pub(super) const AUTO: u64 = u64::MAX;

impl Daemon {
    /// A command that is not a turn.
    pub(super) fn plain(&self, client: u64, session: &str, command: Command, lang: Lang) -> Option<Reply> {
        self.accept(client, session, |_| command, false, lang)
    }

    /// Sends the run `client`'s command and answers it: `Ok`, before anything
    /// the command does can be told, its end too; a refusal is the reply.
    pub(super) fn accept(
        &self,
        client: u64,
        session: &str,
        make: impl FnOnce(&mut Entry) -> Command,
        busy: bool,
        lang: Lang,
    ) -> Option<Reply> {
        match self.command(client, session, make, busy, true) {
            Ok(()) => None,
            Err(error) => Some(Reply::Refused { error: error.message(lang) }),
        }
    }

    /// Fires the auto `continue` whose wait ran out (AGL-142, D1): the row
    /// was counted when the server broke the turn, and a word of the human
    /// takes the wait away before it fires (D4). A wait whose session no
    /// client watches is spent without a turn (AGL-164, D1).
    pub(super) fn auto_continue(&self) {
        let (due, unwatched): (Vec<String>, Vec<String>) = {
            let state = self.lock();
            let mut watched: Vec<String> = Vec::new();
            let mut unwatched: Vec<String> = Vec::new();
            for (id, entry) in &state.sessions {
                if entry.auto.is_some_and(|at| at <= Instant::now()) {
                    if entry.subscribers.is_empty() {
                        unwatched.push(id.clone());
                    } else {
                        watched.push(id.clone());
                    }
                }
            }
            (watched, unwatched)
        };
        for id in unwatched {
            if let Some(entry) = self.lock().sessions.get_mut(&id) {
                entry.auto = None;
            }
        }
        for id in due {
            // The wait is spent whether the turn takes it or not (D3).
            {
                let mut state = self.lock();
                if let Some(entry) = state.sessions.get_mut(&id) {
                    entry.auto = None;
                }
                // The fired wait's line goes with it (AGL-142, D4).
                tell_auto(&mut state, &id, 0);
            }
            let say = |entry: &mut Entry| Command::Say {
                message: tr!(Lang::En, m::NOTIFY_CONTINUE_TEXT).into(),
                attached: Vec::new(),
                reasoning: None,
                observer: entry.observer.take(),
            };
            let _ = self.command(AUTO, &id, say, true, false);
        }
    }

    /// Sends the session's run the command `make` gives; `busy` marks a
    /// turn until its end; `answer` says `Ok` to the client under the lock
    /// that `tell` sends under.
    pub(super) fn command(
        &self,
        client: u64,
        session: &str,
        make: impl FnOnce(&mut Entry) -> Command,
        busy: bool,
        answer: bool,
    ) -> Result<(), Error> {
        let mut state = self.lock();
        let entry = state
            .sessions
            .get_mut(session)
            .ok_or_else(|| Error::NoSession { id: session.into() })?;
        // AGL-142, D4: any word of the human takes the wait away, and the
        // countdown on the feed goes with it.
        let cancelled = client != AUTO && entry.auto.take().is_some();
        let command = make(entry);
        // A message keeps its text on the way (AGL-141, D3): the run's
        // entry of it at a step gap is told by this text alone.
        let text = match &command {
            Command::Say { message, .. } => Some(message.clone()),
            _ => None,
        };
        let message = text.is_some();
        entry.push(command);
        entry.busy |= busy;
        entry.origins.push_back(Origin { client, text });
        if answer && let Some(client) = state.clients.get(&client) {
            write(&client.out, &Reply::Ok);
        }
        // AGL-145, D7: the inbox gained a message, and every client that
        // counts them hears the new number.
        if message {
            tell_inbox(&mut state, session);
        }
        // AGL-142, D4: a word of the human took the wait away; the countdown
        // that stood on the feed goes with it.
        if cancelled {
            tell_auto(&mut state, session, 0);
        }
        Ok(())
    }

    /// Loads the session `id` from its file, as `--resume` does, for a client
    /// that follows it and does not hold it (AGL-125, D1); its id.
    pub(super) fn load(self: &Arc<Self>, client: u64, lang: Lang, id: &str) -> Result<String, Error> {
        let session = Session::open(&self.paths.sessions(), id)?;
        let open = proto::Open {
            dir: session.workspace.to_string_lossy().into_owned(),
            resume: Some(session.id.clone()),
            ..proto::Open::default()
        };
        Ok(self.open(client, lang, open, false)?.session.id)
    }

    /// Opens a session's run for `client`, or attaches it to the running
    /// one (D12).
    /// `hold` says whether `client` holds it or only follows it.
    pub(super) fn open(
        self: &Arc<Self>,
        client: u64,
        lang: Lang,
        open: proto::Open,
        hold: bool,
    ) -> Result<proto::Opened, Error> {
        let user = UserFile::load(&self.paths.settings_file())?;
        let cwd = PathBuf::from(&open.dir);
        let auto_rehome = user.forge.auto_rehome.unwrap_or(true);
        let project = forge::project_of(&self.paths, &cwd, auto_rehome, lang, &|options| {
            Err(agentlibre_forge::forge::error::Error::RehomeNoStore {
                stores: options[..options.len().saturating_sub(1)].to_vec(),
            }
            .into())
        })?;
        // A running session is attached to (D12); one that is not is loaded
        // once, whoever asks for it meanwhile (AGL-125, D1).
        let mut _loading = None;
        if let Some(key) = open.resume.as_deref() {
            let sessions = self.paths.sessions();
            let id = match key {
                "last" => Session::latest(&sessions, &project.project, 1)
                    .into_iter()
                    .next()
                    .map(|info| info.id),
                key => Some(
                    Session::id_named(&sessions, &project.project, key)
                        .or_else(|| Session::full_id(&sessions, key).ok())
                        .unwrap_or_else(|| key.into()),
                ),
            };
            _loading = id.as_deref().map(|id| self.load_alone(id));
            let mut state = self.lock();
            if let Some(id) = id.as_deref()
                && let Some(entry) = state.sessions.get(id)
            {
                if entry.holders.is_empty() && entry.subscribers.is_empty() && !entry.busy {
                    // Loaded, but no client holds or follows it and no turn
                    // runs: the run is built again from the Function file as
                    // it is now (AGL-167, D8), as an unload and a load would.
                    // A follower counts: a message's load (`load`) leaves
                    // one, and its turn may not have begun yet.
                    self.drop_loaded(&mut state, id);
                } else if open.function.is_some() {
                    // A client attached or a turn running: its run stays as
                    // it is, and the switch of `--function` waits for its
                    // clients to go (AGL-167, D7).
                    return Err(Error::SessionHeld { id: id.to_owned() });
                }
            }
            if let Some(entry) = id.as_ref().and_then(|id| state.sessions.get_mut(id)) {
                if hold {
                    entry.holders.insert(client);
                }
                entry.subscribers.insert(client);
                // AGL-164, D1: the last watcher's going cancelled the wait;
                // an unfinished turn arms a fresh one for the one that came,
                // as at the load.
                let mut armed = None;
                if entry.auto.is_none()
                    && entry.opened.session.unfinished.is_some()
                    && entry.continue_on.max > 0
                {
                    entry.auto = Some(Instant::now() + entry.continue_on.after);
                    armed = Some((
                        entry.opened.session.id.clone(),
                        entry.continue_on.after.as_secs() as u32,
                    ));
                }
                // It was there before this client, whoever made it.
                let opened = proto::Opened {
                    resumed: true,
                    ..entry.opened.clone()
                };
                // A question that waits is the first thing it sees (AGL-125,
                // D7), before the session's own reply: a terminal asks it
                // while it is plain.
                state.show_questions(client, &opened.session.id);
                if let Some((sid, secs)) = armed {
                    tell_auto(&mut state, &sid, secs);
                }
                return Ok(opened);
            }
        }
        let (human, say) = {
            let state = self.lock();
            let human = state.clients.get(&client).is_some_and(|c| c.human);
            (human, Arc::clone(self))
        };
        // The store is made at the first run, as the terminal did.
        if !project.dir.join(forge::MARKER_FILE).is_file() {
            for line in forge::materialize(&project, lang)? {
                say.line(client, &line);
            }
        }
        let stop = Stop::new();
        let asking = Arc::new(Asking {
            client,
            human,
            idle: Duration::from_secs(user.session_idle.unwrap_or(agentlibre_common::settings::SESSION_IDLE)),
            stop: stop.clone(),
            session: Mutex::new(None),
        });
        let asker = self.asker(&asking, open.yes);
        let engine = Arc::new(Mutex::new(None));
        let reasoning = open.reasoning.as_deref().and_then(ReasoningLevel::parse);
        let env = |name: &str| std::env::var_os(name);
        let opened = Run::open(plane::Opening {
            env: &env,
            paths: &self.paths,
            user: &user,
            cwd: &cwd,
            project: &project,
            resume: open.resume.as_deref(),
            function: open.function.as_deref(),
            plane: open.plane.as_deref(),
            reasoning,
            one_request: open.one_request,
            engine: Arc::clone(&engine),
            lang,
            stop,
            asker,
        })?;
        let plane::Opened {
            mut run,
            resumed,
            settings,
            observer,
        } = opened;
        // A plane of the run is held by the daemon from here (AGL-121, D38):
        // its driver, made once, is the one the run's `flow` tool asks (D17).
        let plane = run.file.clone();
        let flows = plane
            .as_ref()
            .map(|file| self.lock().hold(file, Some(run.workspace.clone()), &self.needs));
        run.flows = flows.clone();
        let plane_name = plane.as_ref().map(|file| file.name.clone());
        let plane_dir = plane.as_ref().map(|file| file.dir.clone());
        // The draft server of the dictation is the daemon's (AGL-127, D4):
        // made here once, with the run's `PATH`.
        let draft = run
            .autostart
            .project
            .unit_key()
            .and_then(|key| {
                Draft::of(
                    &run.autostart.whisper,
                    &run.autostart.models,
                    &key,
                    run.autostart.path_var.clone(),
                )
            })
            .map(Arc::new);
        let reply = proto::Opened {
            session: wire::view(&plane::SessionView::of(&run.session), plane_name.as_deref()),
            resumed,
            function: run.function_name.clone(),
            workspace: run.workspace.to_string_lossy().into_owned(),
            server_url: settings.server_url.clone(),
            context: run.context,
            reasoning: run.reasoning.map(|level| level.name().to_owned()),
            drafts: draft.is_some(),
        };
        let voice = Arc::new(Voice::of(&run.autostart));
        let id = run.session.id.clone();
        asking.set_session(&id);
        let past = plane::Past::of(&run.session.events);
        // The FSM of a run of one request writes to the session from now.
        let observer = open.one_request.then(|| {
            let mut observer = observer;
            observer.attach(&run.session);
            observer
        });
        let parts = run.start().into_parts();
        // The clock of D2: a server stops after `idle_stop` seconds
        // without a turn; 0, an external server (AGL-052, D4) has none.
        // The unit to stop is the id's (AGL-120, D6), as `Autostart::unit`
        // names it: two servers of one project stop their own. The clock is
        // the engine's, keyed by that unit: a session that moved to a fresh
        // port in the middle of a turn, and one opened there after it, share
        // the one clock of the one engine (AGL-121, D43).
        let unit = project.unit_key().map(|_| unit_name(&settings.server));
        let clock_key = unit.clone().unwrap_or_else(|| reply.server_url.clone());
        let clock = settings
            .server
            .idle_stop
            .filter(|seconds| *seconds > 0 && !settings.server.external())
            .map(|seconds| Clock {
                idle: Duration::from_secs(seconds),
                last: Instant::now(),
                unit,
                engine: Arc::clone(&engine),
                dir: project.dir.clone(),
            });
        // AGL-147, D4: resuming a session whose turn was left unfinished
        // arms the wait; its seconds are what the feed is told.
        let auto_secs = (resumed
            && reply.session.unfinished.is_some()
            && settings.continue_on.max > 0)
            .then_some(settings.continue_on.after.as_secs() as u32);
        let entry = Entry {
            inbox: parts.inbox,
            wake: parts.wake,
            stop: parts.stop,
            opened: reply.clone(),
            holders: if hold { HashSet::from([client]) } else { HashSet::new() },
            subscribers: HashSet::from([client]),
            origins: VecDeque::new(),
            busy: false,
            asking,
            last: Instant::now(),
            past,
            observer,
            voice,
            draft,
            engine,
            project_dir: project.dir.clone(),
            clock: clock_key.clone(),
            // AGL-147, D4: a turn the daemon's death cut says so when the
            // session comes back and continues after the wait — the rule,
            // the ceiling and the feed of AGL-142, armed once at the load;
            // a word of the human or a Ctrl-C takes it away as ever.
            auto: auto_secs.map(|_| Instant::now() + settings.continue_on.after),
            auto_row: u32::from(auto_secs.is_some()),
            continue_on: settings.continue_on,
        };
        let mut state = self.lock();
        state.sessions.insert(id.clone(), entry);
        if let Some(secs) = auto_secs {
            // The countdown of the armed wait rides the feed (AGL-142, D4).
            tell_auto(&mut state, &id, secs);
        }
        if let Some(dir) = &plane_dir {
            state.follow(dir, &id, true);
        }
        if let Some(clock) = clock {
            state.clocks.insert(clock_key, clock);
        }
        drop(state);
        // A session of the plane opened: wakes that missed it may land now (D20).
        self.poke(flows.as_ref());
        let daemon = Arc::clone(self);
        let sent = parts.sent;
        thread::spawn(move || {
            let mut id = id;
            while let Ok(item) = sent.recv() {
                id = daemon.tell(&id, item);
            }
            let _ = parts.thread.join();
        });
        Ok(reply)
    }

    /// What a run sent goes to the clients that follow it; a command's
    /// end clears the session's turn and follows a new session's id.
    pub(super) fn tell(&self, id: &str, item: Sent) -> String {
        let mut state = self.lock();
        // The plane this run is on, for the wire's name and its flows (D38).
        let plane = state
            .plane_of(id)
            .map(|plane| (plane.file.dir.clone(), plane.file.name.clone()));
        let plane_name = plane.as_ref().map(|(_, name)| name.clone());
        let Some(clock) = state.sessions.get(id).map(|entry| entry.clock.clone()) else {
            return id.to_owned();
        };
        // AGL-168, D1: a prompt read in full because another session's
        // step came between, told after what the item itself tells.
        let reread = evict::read(&mut state.watch, id, &clock, &item);
        let Some(entry) = state.sessions.get_mut(id) else {
            return id.to_owned();
        };
        let mut targets: HashSet<u64> = entry.subscribers.clone();
        // The key of its server's idle clock (AGL-120, D2), taken before
        // `entry`'s borrow of `state` ends.
        let clock_key = entry.clock.clone();
        let mut next = id.to_owned();
        let mut origin = None;
        let mut turn_ended = false;
        // AGL-142, D4: the countdown of a wait that starts rides the feed.
        let mut auto_secs: Option<u32> = None;
        let sender = entry.origins.front().map(|origin| origin.client);
        // AGL-141, D3: a message that entered the turn that runs did it at
        // a step gap, while an earlier command's turn held the queue; its
        // sender hears `entered`, and does not draw the message again. The
        // queue's first message begins its own turn and enters by no gap.
        let mut entered = None;
        if let Sent::Report(
            agentlibre_core::agent::Report::Event(agentlibre_core::session::Event::User(text)),
        ) = &item
            && let Some(at) = entry
                .origins
                .iter()
                .skip(1)
                .position(|o| o.text.as_deref() == Some(text.as_str()))
        {
            let gone = entry.origins.remove(at + 1).expect("the origin");
            entry.busy = !entry.origins.is_empty();
            entered = Some(gone.client);
        }
        // The one who drew an entered message is its sender, not the
        // queue's first (AGL-141, D3).
        let sender = entered.or(sender);
        entry.past.take(&item);
        let message = match item {
            Sent::Done(done) => {
                turn_ended = true;
                origin = entry.origins.pop_front().map(|origin| origin.client);
                entry.busy = !entry.origins.is_empty();
                entry.last = Instant::now();
                let done = *done;
                // AGL-142, D2, D3: a server's failure starts the wait, and a
                // turn that ended any other way rewinds the row. A failed
                // step ends `Err`, and its reason is the error's kind.
                match &done.turn {
                    Some(Err(error)) if agentlibre_core::agent::Agent::server_failure(error) => {
                        if entry.auto_row < entry.continue_on.max {
                            entry.auto_row += 1;
                            entry.auto = Some(Instant::now() + entry.continue_on.after);
                            auto_secs = Some(entry.continue_on.after.as_secs() as u32);
                        } else {
                            entry.auto = None;
                        }
                    }
                    Some(Ok(_)) => {
                        entry.auto_row = 0;
                        entry.auto = None;
                    }
                    _ => {}
                }
                // `/new`: the entry follows the new session.
                if done.session.id != id {
                    next = done.session.id.clone();
                    entry.asking.set_session(&next);
                    entry.opened.session = wire::view(&done.session, plane_name.as_deref());
                    let entry = state.sessions.remove(id).expect("the entry");
                    state.sessions.insert(next.clone(), entry);
                    // The plane follows the session to its new id (D38).
                    if let Some((dir, _)) = &plane {
                        state.follow(dir, id, false);
                        state.follow(dir, &next, true);
                    }
                } else {
                    entry.opened.session = wire::view(&done.session, plane_name.as_deref());
                }
                Message::Done(Box::new(done))
            }
            sent => match wire::sent(sent) {
                Some(sent) => Message::Sent(sent),
                None => return next,
            },
        };
        targets.extend(state.everyone.iter().copied());
        // The human's message is told to all but the client it came from,
        // which drew it (AGL-126, D11).
        if let (Some(sender), Message::Sent(proto::Sent::Report(proto::Report::Event(proto::Event::User(_))))) =
            (sender, &message)
        {
            targets.remove(&sender);
        }
        for &client in &targets {
            let Some(to) = state.clients.get(&client) else { continue };
            let reply = match &message {
                Message::Sent(sent) => Reply::Sent {
                    session: id.to_owned(),
                    sent: sent.clone(),
                },
                Message::Done(done) => Reply::Done {
                    session: id.to_owned(),
                    done: wire::done(done, plane_name.as_deref(), to.lang),
                    yours: origin == Some(client),
                },
            };
            write(&to.out, &reply);
        }
        // AGL-142, D4: after the turn's end, the countdown of the wait it
        // started; 0 takes the line away when a word or a Stop ends the wait.
        if let Some(secs) = auto_secs {
            let sent = proto::Sent::Report(proto::Report::Auto(secs));
            for &client in &targets {
                let Some(to) = state.clients.get(&client) else { continue };
                write(&to.out, &Reply::Sent {
                    session: id.to_owned(),
                    sent: sent.clone(),
                });
            }
        }
        // AGL-141, D3: to the sender of a message that entered the running
        // turn, the news of the entry; no `Done` — the turn goes on.
        if let Some(client) = entered
            && let Some(to) = state.clients.get(&client)
        {
            write(&to.out, &Reply::Entered { session: id.to_owned() });
        }
        if let Some(reread) = &reread {
            evict::tell(&mut state, reread);
        }
        // A turn of the run ended: its flows look again at what they wait
        // for (D18) — a review's verdict asks through the next poke — and
        // the flow whose woken session just turned gets its `turn.end`
        // through the pair the wake left (D22).
        if turn_ended {
            // Any turn on a server rewinds its idle clock (AGL-120, D2).
            if let Some(clock) = state.clocks.get_mut(&clock_key) {
                clock.last = Instant::now();
            }
            // `state` is held here already: collect the due pairs as owned
            // values, and post to the holders without touching it twice.
            let due: Vec<(PathBuf, String)> = state
                .flow_wakes
                .iter()
                .filter(|(_, session)| *session == id || *session == &next)
                .map(|((dir, flow), _)| (dir.clone(), flow.clone()))
                .collect();
            for (dir, flow) in due {
                state.flow_wakes.remove(&(dir.clone(), flow.clone()));
                // The woken turn is over: its gate goes back (D58).
                self.flow_gate.release();
                if let Some(handle) = state.plane(&dir).map(|plane| plane.holder.clone()) {
                    handle.post(plane::flow::holder::Letter::TurnEnd { flow });
                }
            }
            if let Some((dir, _)) = &plane {
                let holder = state.plane(dir).map(|plane| plane.holder.clone());
                self.poke(holder.as_ref());
            }
        }
        next
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::tests::{Client, daemon, open};
    use agentlibre_common::testutil::TempDir;

    /// A session open in a daemon whose turns go on until they are stopped.
    fn held_turns(dir: &TempDir) -> (PathBuf, PathBuf, Client, String) {
        held_turns_with(dir, "")
    }

    fn held_turns_with(dir: &TempDir, settings: &str) -> (PathBuf, PathBuf, Client, String) {
        let (paths, socket) = daemon(dir);
        let project = dir.0.join("project");
        std::fs::create_dir_all(&project).unwrap();
        std::fs::write(
            paths.config.join("settings.nix"),
            format!(
                r#"{{ agl, ... }}: {{ function = "fixture-minimal"; {settings} server.llama = {{ url = "{}"; external = true; }}; }}"#,
                crate::tests::holding_server()
            ),
        )
        .unwrap();
        let (mut client, _) = Client::new(&socket, proto::VERSION);
        let Reply::Opened(opened) = client.ask(&open(&project, None)) else {
            panic!("not opened")
        };
        (socket, project, client, opened.session.id)
    }

    /// The `settings.nix` for a project session: the Function, the daemon's
    /// `settings`, and an external llama server that holds its turns.
    fn settings_file(settings: &str) -> String {
        format!(
            r#"{{ agl, ... }}: {{ function = "fixture-minimal"; {settings} server.llama = {{ url = "{}"; external = true; }}; }}"#,
            crate::tests::holding_server()
        )
    }

    /// A daemon on `dir` with `project` registered (so a whisper unit key
    /// names it) and the weights `models` in its folder of them; its
    /// `settings.nix` is `settings`. Its paths, socket and project.
    fn daemon_with(dir: &TempDir, settings: &str, models: &[&str]) -> (Paths, PathBuf, PathBuf) {
        let (paths, socket) = daemon(dir);
        let project = dir.0.join("project");
        std::fs::create_dir_all(&project).unwrap();
        // A store of its own gives the project an origin, which names the
        // unit of a draft server (AGL-122, D9).
        let (workspace, _) = agentlibre_forge::forge::resolve(
            &paths.data,
            &project,
            agentlibre_common::i18n::Lang::En,
            true,
            &|_| unreachable!("a fresh project asks nothing"),
        )
        .unwrap();
        agentlibre_forge::forge::materialize(&workspace, agentlibre_common::i18n::Lang::En).unwrap();
        std::fs::create_dir_all(paths.models()).unwrap();
        for model in models {
            std::fs::write(paths.models().join(model), b"weights").unwrap();
        }
        std::fs::write(paths.config.join("settings.nix"), settings_file(settings)).unwrap();
        (paths, socket, project)
    }

    /// What `open` answers in a daemon whose settings are `settings`, with
    /// the weights `models` in its folder of them.
    fn opened_with(dir: &TempDir, settings: &str, models: &[&str]) -> (Client, PathBuf, proto::Opened) {
        let (_, socket, project) = daemon_with(dir, settings, models);
        let (mut client, _) = Client::new(&socket, proto::VERSION);
        let Reply::Opened(opened) = client.ask(&open(&project, None)) else {
            panic!("not opened")
        };
        (client, project, opened)
    }

    fn chunk(session: &str, draft: bool) -> Request {
        Request::Transcribe {
            session: session.into(),
            audio: proto::Attached {
                number: 1,
                kind: proto::MediaKind::Audio,
                name: "chunk.wav".into(),
                ext: "wav".into(),
                base64: proto::base64::encode(b"RIFF"),
            },
            draft,
        }
    }

    #[test]
    fn the_drafts_are_set_with_a_url_a_model_and_the_file() {
        // AGL-127, D4: `Opened.drafts` is true only with `draft_url`,
        // `draft_model` and the weights there.
        let whisper = r#"whisper = { draft_url = "http://127.0.0.1:9"; draft_model = "draft.bin"; };"#;
        let dir = TempDir::new();
        let (_, _, opened) = opened_with(&dir, whisper, &["draft.bin"]);
        assert!(opened.drafts, "url, model and file");
        let dir = TempDir::new();
        let (_, _, opened) = opened_with(&dir, whisper, &[]);
        assert!(!opened.drafts, "no file");
        let dir = TempDir::new();
        let url = r#"whisper = { draft_url = "http://127.0.0.1:9"; };"#;
        let (_, _, opened) = opened_with(&dir, url, &["draft.bin"]);
        assert!(!opened.drafts, "no model");
        let dir = TempDir::new();
        let model = r#"whisper = { draft_model = "draft.bin"; };"#;
        let (_, _, opened) = opened_with(&dir, model, &["draft.bin"]);
        assert!(!opened.drafts, "no url");
        let dir = TempDir::new();
        let (_, _, opened) = opened_with(&dir, "", &[]);
        assert!(!opened.drafts, "no whisper settings");
    }

    #[test]
    fn a_draft_with_none_set_is_refused() {
        // AGL-127, D4.
        let dir = TempDir::new();
        let (mut client, _project, opened) = opened_with(&dir, "", &[]);
        assert!(!opened.drafts);
        let Reply::Refused { error } = client.ask(&chunk(&opened.session.id, true)) else {
            panic!("a draft was taken")
        };
        assert_eq!(error, "no draft server is set for this session's whisper");
    }

    #[test]
    fn a_transcribe_without_its_session_open_is_refused_by_name() {
        // AGL-136, D1: the request names a session; no other session's
        // whisper stands in for one that is not loaded.
        let dir = TempDir::new();
        let (mut client, _project, _opened) = opened_with(&dir, "", &[]);
        let Reply::Refused { error } = client.ask(&chunk("no-such-session", false)) else {
            panic!("a ghost session transcribed")
        };
        assert_eq!(
            error,
            "no session no-such-session is open in the daemon, to transcribe with its settings"
        );
    }

    /// A whisper server that answers every `/inference` with `text`: its url.
    fn whisper_server(text: String) -> String {
        use std::io::{BufRead, Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { continue };
                let text = text.clone();
                thread::spawn(move || {
                    let mut lines = BufReader::new(stream.try_clone().unwrap());
                    loop {
                        let mut first = String::new();
                        if lines.read_line(&mut first).unwrap_or(0) == 0 {
                            return;
                        }
                        let mut length = 0usize;
                        loop {
                            let mut line = String::new();
                            if lines.read_line(&mut line).unwrap_or(0) == 0 {
                                return;
                            }
                            if let Some(rest) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                                length = rest.trim().parse().unwrap_or(0);
                            }
                            if line == "\r\n" {
                                break;
                            }
                        }
                        let mut body = vec![0u8; length];
                        if length > 0 && lines.read_exact(&mut body).is_err() {
                            return;
                        }
                        let body = format!(r#"{{"text":"{text}"}}"#);
                        let reply = format!(
                            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
                            body.len()
                        );
                        if stream.write_all(reply.as_bytes()).is_err() {
                            return;
                        }
                    }
                });
            }
        });
        url
    }

    #[test]
    fn each_session_of_a_workspace_dictates_with_its_own_whisper() {
        // AGL-136, D1: two sessions open on one workspace under different
        // `whisper` settings; each one's audio goes to its own transcriber
        // and draft server, not to the other's.
        let dir = TempDir::new();
        let whisper = |name: &str| {
            format!(
                "whisper = {{ url = \"{}\"; model = \"w.bin\"; draft_url = \"{}\"; draft_model = \"draft.bin\"; }};",
                whisper_server(name.into()),
                whisper_server(format!("{name} draft")),
            )
        };
        let (paths, socket, project) = daemon_with(&dir, &whisper("first"), &["draft.bin", "w.bin"]);
        let (mut client, _) = Client::new(&socket, proto::VERSION);
        let Reply::Opened(one) = client.answer(&open(&project, None)) else {
            panic!("not opened")
        };
        // The settings change while the first session stays loaded (AGL-127).
        std::fs::write(paths.config.join("settings.nix"), settings_file(&whisper("second"))).unwrap();
        let Reply::Opened(two) = client.answer(&open(&project, None)) else {
            panic!("not opened")
        };
        assert_ne!(one.session.id, two.session.id);
        for (id, name) in [(&one.session.id, "first"), (&two.session.id, "second")] {
            let Reply::Transcribed { text } = client.ask(&chunk(id, false)) else {
                panic!("no transcription for {id}")
            };
            assert_eq!(text, name, "the whisper of the session's own");
            let Reply::Transcribed { text } = client.ask(&chunk(id, true)) else {
                panic!("no draft for {id}")
            };
            assert_eq!(text, format!("{name} draft"), "the draft server of the session's own");
        }
    }

    fn say(session: &str, message: &str) -> Request {
        Request::Say {
            session: session.into(),
            message: message.into(),
            attached: Vec::new(),
            reasoning: None,
        }
    }

    #[test]
    fn history_is_answered_while_a_turn_runs() {
        // AGL-126, D10.
        let dir = TempDir::new();
        let (socket, _, mut first, id) = held_turns(&dir);
        proto::send(&mut first.out, &say(&id, "hello")).unwrap();
        // The turn is in its step: its state is told.
        loop {
            let reply = first.next();
            assert!(!matches!(reply, Reply::Done { .. }), "{reply:?}");
            if let Reply::Sent {
                sent: proto::Sent::Report(proto::Report::Prefill),
                ..
            } = reply
            {
                break;
            }
        }
        let (mut second, _) = Client::new(&socket, proto::VERSION);
        let Reply::History { session, events, .. } = second.ask(&Request::History { session: id.clone() }) else {
            panic!("no history")
        };
        assert_eq!(session, id);
        assert!(events.contains(&proto::Event::User("hello".into())), "{events:?}");
        let Reply::Sessions { sessions } = second.ask(&Request::Sessions) else {
            panic!()
        };
        assert!(sessions[0].busy, "the turn runs");
    }

    /// Reads `client` until the turn of its session is in its step.
    fn until_step(client: &mut Client) {
        loop {
            let reply = client.next();
            assert!(!matches!(reply, Reply::Done { .. }), "{reply:?}");
            if let Reply::Sent {
                sent: proto::Sent::Report(proto::Report::Prefill),
                ..
            } = reply
            {
                return;
            }
        }
    }

    #[test]
    fn a_message_sent_while_a_turn_runs_enters_it_and_its_sender_hears_entered() {
        // AGL-141, D3, D5: a second client's message, sent while the first
        // client's turn runs, enters that turn at its next gap; its sender
        // hears `entered` and no `Done` of its own, and the first client
        // sees the message told before the turn's end.
        let dir = TempDir::new();
        let (paths, socket) = crate::tests::daemon(&dir);
        let project = dir.0.join("project");
        std::fs::create_dir_all(&project).unwrap();
        std::fs::write(
            paths.config.join("settings.nix"),
            format!(
                r#"{{ agl, ... }}: {{ function = "fixture-minimal"; server.llama = {{ url = "{}"; external = true; }}; }}"#,
                crate::tests::stepping_server()
            ),
        )
        .unwrap();
        let (mut first, _) = Client::new(&socket, proto::VERSION);
        let Reply::Opened(opened) = first.ask(&open(&project, None)) else {
            panic!("not opened")
        };
        let id = opened.session.id;
        proto::send(&mut first.out, &say(&id, "first")).unwrap();
        until_step(&mut first);
        // The step thinks; the second client's message comes now.
        let (mut second, _) = Client::new(&socket, proto::VERSION);
        proto::send(&mut second.out, &say(&id, "second")).unwrap();
        let Reply::Ok = second.next() else { panic!("no ok") };
        // The first client: the entered message is told, then the turn ends.
        let mut told = Vec::new();
        let done = loop {
            match first.next() {
                Reply::Sent {
                    sent: proto::Sent::Report(proto::Report::Event(proto::Event::User(text))),
                    ..
                } => told.push(text),
                Reply::Done { done, yours, session } => {
                    assert!(yours && session == id, "{done:?}");
                    break done;
                }
                Reply::Refused { error } => panic!("refused: {error}"),
                _ => {}
            }
        };
        assert_eq!(told, ["second"]);
        assert!(matches!(done.turn, Some(Ok(_))), "{done:?}");
        // The second client: `entered`, with no `Done` before it.
        loop {
            match second.next() {
                Reply::Entered { session } => {
                    assert_eq!(session, id);
                    break;
                }
                Reply::Sent { .. } => {}
                other => panic!("not entered: {other:?}"),
            }
        }
    }

    #[test]
    fn the_inbox_lists_what_waits_and_gives_it_up() {
        // AGL-145, D5, D7: a message that waits for a held turn is listed
        // with the id `Unqueue` names, and every client that follows the
        // session hears its count, once for the message and once for its
        // taking out.
        let dir = TempDir::new();
        let (paths, socket) = crate::tests::daemon(&dir);
        let project = dir.0.join("project");
        std::fs::create_dir_all(&project).unwrap();
        std::fs::write(
            paths.config.join("settings.nix"),
            format!(
                r#"{{ agl, ... }}: {{ function = "fixture-minimal"; server.llama = {{ url = "{}"; external = true; }}; }}"#,
                crate::tests::holding_server()
            ),
        )
        .unwrap();
        let (mut first, _) = Client::new(&socket, proto::VERSION);
        let Reply::Opened(opened) = first.ask(&open(&project, None)) else {
            panic!("not opened")
        };
        let id = opened.session.id;
        proto::send(&mut first.out, &say(&id, "first")).unwrap();
        until_step(&mut first);
        let (mut second, _) = Client::new(&socket, proto::VERSION);
        proto::send(&mut second.out, &say(&id, "second")).unwrap();
        let Reply::Ok = second.next() else { panic!("no ok") };
        // The first client, which follows its session, hears the count.
        assert!(inbox_counts(&mut first, 1), "no count of one");
        // The list, and the id that names the message.
        let Reply::Inbox { entries, session } = second.ask(&Request::Queue { session: id.clone() })
        else {
            panic!("no inbox")
        };
        assert_eq!(session, id);
        assert_eq!(entries.len(), 1, "{entries:?}");
        assert_eq!(entries[0].text, "second");
        let waiting = entries[0].id;
        let Reply::Inbox { entries, .. } = second.ask(&Request::Unqueue {
            session: id.clone(),
            target: proto::UnqueueTarget::One { id: waiting },
        }) else {
            panic!("no inbox")
        };
        assert!(entries.is_empty(), "{entries:?}");
        assert!(inbox_counts(&mut first, 0), "no count of none");
    }

    /// Reads `client` until it hears the inbox hold `n` messages; false when
    /// a turn ended first (AGL-145, D7).
    fn inbox_counts(client: &mut Client, n: usize) -> bool {
        loop {
            match client.next() {
                Reply::Sent {
                    sent: proto::Sent::Report(proto::Report::Inbox(what)),
                    ..
                } => {
                    if what == n {
                        return true;
                    }
                }
                Reply::Done { .. } => return false,
                _ => {}
            }
        }
    }

    #[test]
    fn a_turn_goes_on_with_nobody_watching() {
        // AGL-125, D1, D2.
        let dir = TempDir::new();
        let (socket, project, mut first, id) = held_turns(&dir);
        proto::send(&mut first.out, &say(&id, "hello")).unwrap();
        until_step(&mut first);
        drop(first);
        thread::sleep(Duration::from_millis(300));
        let (mut second, _) = Client::new(&socket, proto::VERSION);
        let Reply::Sessions { sessions } = second.ask(&Request::Sessions) else {
            panic!()
        };
        assert!(sessions[0].busy, "the turn runs");
        assert!(sessions[0].pids.is_empty(), "nobody holds it");
        // Whoever comes back has it, and may stop it.
        let Reply::Opened(opened) = second.ask(&open(&project, Some(id.clone()))) else {
            panic!("not attached")
        };
        assert!(opened.resumed);
        proto::send(&mut second.out, &Request::Stop { session: id.clone() }).unwrap();
        let done = loop {
            if let Reply::Done { done, .. } = second.next() {
                break done;
            }
        };
        assert!(done.turn.is_some(), "{done:?}");
    }

    #[test]
    fn a_message_to_a_session_that_is_not_loaded_loads_it_once() {
        // AGL-125, D1, D4.
        let dir = TempDir::new();
        let (socket, _, first, id) = held_turns_with(&dir, "session_idle = 1;");
        drop(first);
        let (mut client, _) = Client::new(&socket, proto::VERSION);
        let since = Instant::now();
        loop {
            let Reply::Sessions { sessions } = client.answer(&Request::Sessions) else {
                panic!()
            };
            if sessions.is_empty() {
                break;
            }
            assert!(since.elapsed() < Duration::from_secs(10), "it was never unloaded");
            thread::sleep(Duration::from_millis(50));
        }
        // Two clients at once, one by the start of the id: one run.
        let (mut other, _) = Client::new(&socket, proto::VERSION);
        proto::send(&mut client.out, &say(&id, "one")).unwrap();
        proto::send(&mut other.out, &say(&id[..24], "two")).unwrap();
        // Its message is taken, whichever the daemon hears first; then one of
        // the two runs (AGL-134, D1).
        loop {
            match client.next() {
                Reply::Ok => break,
                reply => assert!(matches!(reply, Reply::Sent { .. }), "{reply:?}"),
            }
        }
        let since = Instant::now();
        let sessions = loop {
            let Reply::Sessions { sessions } = client.answer(&Request::Sessions) else {
                panic!()
            };
            if sessions.len() == 1 && sessions[0].busy {
                break sessions;
            }
            assert!(since.elapsed() < Duration::from_secs(10), "it never ran: {sessions:?}");
            thread::sleep(Duration::from_millis(50));
        };
        assert_eq!(sessions.len(), 1);
        assert!(sessions[0].busy && sessions[0].pids.is_empty(), "sent, and not held");
        assert!(matches!(
            client.answer(&say("0000", "nothing")),
            Reply::Refused { .. }
        ));
    }

    #[test]
    fn a_message_is_told_to_the_clients_that_did_not_send_it() {
        // AGL-126, D11.
        let dir = TempDir::new();
        let (socket, project, mut first, id) = held_turns(&dir);
        let (mut second, _) = Client::new(&socket, proto::VERSION);
        let Reply::Opened(_) = second.ask(&open(&project, Some(id.clone()))) else {
            panic!("not attached")
        };
        proto::send(&mut first.out, &say(&id, "hello")).unwrap();
        // What each is told until the turn's step begins.
        let users = |client: &mut Client| {
            let mut users = 0;
            loop {
                match client.next() {
                    Reply::Sent {
                        sent: proto::Sent::Report(proto::Report::Event(proto::Event::User(text))),
                        ..
                    } => {
                        assert_eq!(text, "hello");
                        users += 1;
                    }
                    Reply::Sent {
                        sent: proto::Sent::Report(proto::Report::Prefill),
                        ..
                    } => return users,
                    reply => assert!(!matches!(reply, Reply::Done { .. }), "{reply:?}"),
                }
            }
        };
        assert_eq!(users(&mut first), 0, "its own");
        assert_eq!(users(&mut second), 1);
    }

    #[test]
    fn history_gives_a_sessions_past() {
        // AGL-073, D10.
        let dir = TempDir::new();
        let (paths, socket) = daemon(&dir);
        let project = dir.0.join("project");
        std::fs::create_dir_all(&project).unwrap();
        std::fs::write(
            paths.config.join("settings.nix"),
            r#"{ agl, ... }: { function = "fixture-minimal"; server.llama = { url = "http://127.0.0.1:9"; external = true; }; }"#,
        )
        .unwrap();
        let (mut client, _) = Client::new(&socket, proto::VERSION);
        let Reply::Opened(opened) = client.ask(&open(&project, None)) else {
            panic!("not opened")
        };
        let id = opened.session.id.clone();
        let line = proto::CommandLine {
            line: "/help".into(),
            failed: false,
            output: None,
        };
        assert_eq!(
            client.ask(&Request::Record {
                session: id.clone(),
                lines: vec![line.clone()],
            }),
            Reply::Ok
        );
        // The past is the session's as it is, not after what waits in it.
        assert!(matches!(client.next(), Reply::Done { .. }));
        proto::send(&mut client.out, &Request::History { session: id.clone() }).unwrap();
        let events = loop {
            match client.next() {
                Reply::History { session, events, .. } => {
                    assert_eq!(session, id);
                    break events;
                }
                // The ends of the commands, told to none here.
                Reply::Done { .. } | Reply::Ok => {}
                other => panic!("not the history: {other:?}"),
            }
        };
        assert!(events.contains(&proto::Event::Command(line)), "{events:?}");
        // The `Done` of the recorded command can arrive while this answer is
        // on its way, so the read skips what no request asked for.
        proto::send(&mut client.out, &Request::History { session: "none".into() }).unwrap();
        let refused = loop {
            match client.next() {
                Reply::Done { .. } | Reply::Ok => {}
                reply => break reply,
            }
        };
        assert!(matches!(refused, Reply::Refused { .. }), "{refused:?}");
    }

    #[test]
    fn an_end_of_a_lost_terminal_reaches_the_record() {
        // AGL-154, D1, D2: the client's `End` writes an `end` with its
        // reason, not a command of `/quit` the human never typed.
        let dir = TempDir::new();
        let (paths, socket) = daemon(&dir);
        let project = dir.0.join("project");
        std::fs::create_dir_all(&project).unwrap();
        std::fs::write(
            paths.config.join("settings.nix"),
            r#"{ agl, ... }: { function = "fixture-minimal"; server.llama = { url = "http://127.0.0.1:9"; external = true; }; }"#,
        )
        .unwrap();
        let (mut client, _) = Client::new(&socket, proto::VERSION);
        let Reply::Opened(opened) = client.ask(&open(&project, None)) else {
            panic!("not opened")
        };
        let id = opened.session.id.clone();
        assert_eq!(
            client.ask(&Request::End { session: id.clone(), reason: proto::EndReason::Eio }),
            Reply::Ok
        );
        // The `end` is written by the time its `Done` arrives.
        assert!(matches!(client.next(), Reply::Done { .. }));
        proto::send(&mut client.out, &Request::History { session: id.clone() }).unwrap();
        let events = loop {
            match client.next() {
                Reply::History { session, events, .. } => {
                    assert_eq!(session, id);
                    break events;
                }
                Reply::Done { .. } | Reply::Ok => {}
                other => panic!("not the history: {other:?}"),
            }
        };
        assert!(events.contains(&proto::Event::End(proto::EndReason::Eio)), "{events:?}");
    }

    #[test]
    fn a_second_open_of_a_session_attaches_and_its_idle_time_unloads_it() {
        // D12: one run for the session, held by both clients; AGL-125, D6:
        // it is unloaded once nobody has held it for its time.
        let dir = TempDir::new();
        let (paths, socket) = daemon(&dir);
        let project = dir.0.join("project");
        std::fs::create_dir_all(&project).unwrap();
        std::fs::write(
            paths.config.join("settings.nix"),
            r#"{ agl, ... }: { function = "fixture-minimal"; session_idle = 1; server.llama = { url = "http://127.0.0.1:9"; external = true; }; }"#,
        )
        .unwrap();
        let (mut first, _) = Client::new(&socket, proto::VERSION);
        let opened = match first.ask(&open(&project, None)) {
            Reply::Opened(opened) => opened,
            other => panic!("not opened: {other:?}"),
        };
        assert!(!opened.resumed);
        let id = opened.session.id.clone();
        let (mut second, _) = Client::new(&socket, proto::VERSION);
        let Reply::Opened(again) = second.ask(&open(&project, Some(id.clone()))) else {
            panic!("not attached")
        };
        assert_eq!(again.session.id, id);
        assert!(again.resumed, "it was there before");
        let Reply::Sessions { sessions } = first.ask(&Request::Sessions) else {
            panic!()
        };
        assert_eq!(sessions.len(), 1, "one run for both");
        // A command of one is told to both.
        assert_eq!(
            first.ask(&Request::Rename {
                session: id.clone(),
                name: "both".into()
            }),
            Reply::Ok
        );
        for client in [&mut first, &mut second] {
            let Reply::Done { session, done, .. } = client.next() else {
                panic!("no end")
            };
            assert_eq!(session, id);
            assert_eq!(done.session.name.as_deref(), Some("both"));
        }
        assert_eq!(first.ask(&Request::Close { session: id.clone() }), Reply::Ok);
        let Reply::Sessions { sessions } = second.ask(&Request::Sessions) else {
            panic!()
        };
        assert_eq!(sessions.len(), 1, "the second still holds it");
        // Attached by the start of its id, too, and no second run is made.
        let (mut third, _) = Client::new(&socket, proto::VERSION);
        let Reply::Opened(same) = third.ask(&open(&project, Some(id[..20].into()))) else {
            panic!("not attached")
        };
        assert_eq!(same.session.id, id);
        drop(third);
        drop(second);
        thread::sleep(Duration::from_millis(300));
        let held = |client: &mut Client| {
            let Reply::Sessions { sessions } = client.answer(&Request::Sessions) else {
                panic!()
            };
            sessions.len()
        };
        assert_eq!(held(&mut first), 1, "nobody holds it, and it lives");
        let since = Instant::now();
        while held(&mut first) > 0 {
            assert!(since.elapsed() < Duration::from_secs(10), "it was never unloaded");
            thread::sleep(Duration::from_millis(50));
        }
        // Its file is its record.
        let Reply::Opened(again) = first.answer(&open(&project, Some(id.clone()))) else {
            panic!("not loaded again")
        };
        assert!(again.resumed);
        assert_eq!(again.session.name.as_deref(), Some("both"));
    }

    /// A daemon whose turns fail at the server, with the auto continue of
    /// `after` and `max` (AGL-142): its socket, project and opened session.
    fn failing_turns(
        dir: &TempDir,
        after: u32,
        max: u32,
    ) -> (PathBuf, PathBuf, Client, String) {
        let (paths, socket) = crate::tests::daemon(dir);
        let project = dir.0.join("project");
        std::fs::create_dir_all(&project).unwrap();
        std::fs::write(
            paths.config.join("settings.nix"),
            format!(
                r#"{{ agl, ... }}: {{ function = "fixture-minimal"; continue_on_error = {{ after = {after}; max = {max}; }}; server.llama = {{ url = "{}"; external = true; }}; }}"#,
                crate::tests::failing_server()
            ),
        )
        .unwrap();
        let (mut client, _) = Client::new(&socket, proto::VERSION);
        let Reply::Opened(opened) = client.ask(&open(&project, None)) else {
            panic!("not opened")
        };
        (socket, project, client, opened.session.id)
    }

    /// Reads `client` until the wait's countdown is told; its seconds.
    fn until_auto(client: &mut Client) -> u32 {
        loop {
            if let Reply::Sent {
                sent: proto::Sent::Report(proto::Report::Auto(secs)),
                ..
            } = client.next()
            {
                return secs;
            }
        }
    }

    /// Reads `client` until a turn ends; its end.
    fn until_done(client: &mut Client) -> proto::Done {
        loop {
            if let Reply::Done { done, .. } = client.next() {
                return done;
            }
        }
    }

    /// Reads `client` until the human's message `text` is told, before any
    /// turn ends; whether it was.
    fn until_user(client: &mut Client, text: &str) -> bool {
        loop {
            match client.next() {
                Reply::Sent {
                    sent: proto::Sent::Report(proto::Report::Event(proto::Event::User(what))),
                    ..
                } => {
                    if what == text {
                        return true;
                    }
                }
                Reply::Done { .. } => return false,
                _ => {}
            }
        }
    }

    #[test]
    fn a_server_failure_counts_down_and_a_word_takes_the_countdown_away() {
        // AGL-142, D2, D4: a server's failure starts the wait on the feed,
        // and a word of the human takes it away before it fires.
        let dir = TempDir::new();
        let (_socket, _project, mut client, id) = failing_turns(&dir, 60, 3);
        proto::send(&mut client.out, &say(&id, "one")).unwrap();
        let done = until_done(&mut client);
        assert!(matches!(done.turn, Some(Err(_))), "{done:?}");
        assert_eq!(until_auto(&mut client), 60, "no countdown of the wait");
        // The word cancels: its `Auto(0)` is told before the new turn ends.
        proto::send(&mut client.out, &say(&id, "two")).unwrap();
        assert_eq!(until_auto(&mut client), 0, "a word did not take the wait away");
    }

    #[test]
    fn the_wait_fires_by_itself_and_the_row_stops_at_its_ceiling() {
        // AGL-142, D1, D3: the daemon's plane fires the wait with nobody
        // watching, and a row at its ceiling starts no second one.
        let dir = TempDir::new();
        let (_socket, _project, mut client, id) = failing_turns(&dir, 1, 1);
        proto::send(&mut client.out, &say(&id, "one")).unwrap();
        until_done(&mut client);
        assert_eq!(until_auto(&mut client), 1, "no countdown of the wait");
        // The sweep fires it: the turn of the auto continue records its own
        // message, and its failure finds the row spent.
        assert!(until_user(&mut client, "Continue."), "no auto continue");
        until_done(&mut client);
        assert!(client.quiet(700), "a countdown stood past its ceiling");
    }

    /// The wait cancelled by the last watcher's going fires for nobody; a
    /// watcher's arrival arms a fresh one (AGL-164, D1).
    #[test]
    fn a_wait_waits_for_a_watcher() {
        let dir = TempDir::new();
        // `after = 60`: no wait fires while the test runs, so the only Auto
        // the new watcher can find is the one its arrival armed.
        let (socket, project, mut client, id) = failing_turns(&dir, 60, 3);
        proto::send(&mut client.out, &say(&id, "one")).unwrap();
        until_done(&mut client);
        assert_eq!(until_auto(&mut client), 60, "no countdown of the wait");
        // The watcher goes; its going takes the armed wait away with it.
        drop(client);
        thread::sleep(Duration::from_millis(300));
        // The new watcher finds none standing and is armed anew: the Auto it
        // sees is told at its arrival, not a replay of the gone one.
        let (mut again, _) = Client::new(&socket, proto::VERSION);
        proto::send(&mut again.out, &open(&project, Some(id))).unwrap();
        // The fresh wait's Auto rides ahead of the `Opened` word; both say
        // their word before the test stops reading.
        let mut resumed = false;
        let mut armed = None;
        while !(resumed && armed.is_some()) {
            match again.next() {
                Reply::Opened(opened) => resumed = opened.resumed,
                Reply::Sent {
                    sent: proto::Sent::Report(proto::Report::Auto(secs)),
                    ..
                } => armed = Some(secs),
                _ => {}
            }
        }
        assert!(resumed, "not reattached to the running session");
        assert_eq!(armed, Some(60), "no fresh wait for the new watcher");
    }

    /// A turn the daemon's death cut says so when the session comes back
    /// and continues after the wait (AGL-147, D4): the wait of AGL-142,
    /// armed at the load of an unfinished turn, rides the feed and fires.
    #[test]
    fn resuming_an_unfinished_turn_arms_the_continue() {
        let dir = TempDir::new();
        // `session_idle = 1`: the reload below finds no entry, so the wait
        // it arms is the load's own, not a row left in a living one.
        let (paths, socket) = daemon(&dir);
        let project = dir.0.join("project");
        std::fs::create_dir_all(&project).unwrap();
        std::fs::write(
            paths.config.join("settings.nix"),
            format!(
                r#"{{ agl, ... }}: {{ function = "fixture-minimal"; session_idle = 1; continue_on_error = {{ after = 1; max = 3; }}; server.llama = {{ url = "{}"; external = true; }}; }}"#,
                crate::tests::failing_server()
            ),
        )
        .unwrap();
        let (mut client, _) = Client::new(&socket, proto::VERSION);
        let Reply::Opened(opened) = client.ask(&open(&project, None)) else {
            panic!("not opened")
        };
        let id = opened.session.id;
        // The turn fails without an answer: the session is left unfinished.
        proto::send(&mut client.out, &say(&id, "one")).unwrap();
        let done = until_done(&mut client);
        assert!(matches!(done.turn, Some(Err(_))), "{done:?}");
        // The session goes unloaded: the next load reads it off the disk.
        // (The failed turn's own wait rides the feed meanwhile, D4 of AGL-142.)
        assert_eq!(client.answer(&Request::Close { session: id.clone() }), Reply::Ok);
        let since = Instant::now();
        loop {
            let Reply::Sessions { sessions } = client.answer(&Request::Sessions) else {
                panic!()
            };
            if sessions.is_empty() {
                break;
            }
            assert!(since.elapsed() < Duration::from_secs(10), "it was never unloaded");
            thread::sleep(Duration::from_millis(50));
        }
        // The reload of the unfinished turn arms the wait (D4)...
        let (mut again, _) = Client::new(&socket, proto::VERSION);
        // The armed wait's countdown can ride ahead of the `Opened` word.
        let Reply::Opened(resumed) = again.answer(&open(&project, Some(id.clone()))) else {
            panic!("not reloaded")
        };
        assert!(resumed.resumed);
        // The wait armed at the load rides the feed and fires: the cut
        // turn says `continue` by itself (the `Auto` rows below are its
        // countdown, its end and the row of the turn it takes).
        assert!(until_user(&mut again, "Continue."), "no auto continue");
    }

    /// A resume naming a Function (AGL-167, D2, D6-D8).
    fn resume_with(project: &Path, id: &str, function: Option<&str>) -> Request {
        Request::Open(proto::Open {
            dir: project.to_string_lossy().into_owned(),
            resume: Some(id.to_owned()),
            function: function.map(str::to_owned),
            ..proto::Open::default()
        })
    }

    /// A daemon with a project of `fixture-minimal` and a session open in
    /// it by `client`: the paths, the socket, the project, the client, the id.
    fn one_session(dir: &TempDir) -> (Paths, PathBuf, PathBuf, Client, String) {
        let (paths, socket) = daemon(dir);
        let project = dir.0.join("project");
        std::fs::create_dir_all(&project).unwrap();
        std::fs::write(paths.config.join("settings.nix"), settings_file("")).unwrap();
        let (mut client, _) = Client::new(&socket, proto::VERSION);
        let Reply::Opened(opened) = client.ask(&open(&project, None)) else {
            panic!("not opened")
        };
        (paths, socket, project, client, opened.session.id)
    }

    /// `--function` with `--resume` of a session a client holds is refused,
    /// naming it; the run there is left as it was (AGL-167, D7).
    #[test]
    fn a_held_session_is_not_switched() {
        let dir = TempDir::new();
        let (paths, socket, project, _holder, id) = one_session(&dir);
        let (mut other, _) = Client::new(&socket, proto::VERSION);
        let Reply::Refused { error } = other.ask(&resume_with(&project, &id, Some("fixture-high"))) else {
            panic!("not refused")
        };
        assert!(error.contains(&id), "{error}");
        let text = std::fs::read_to_string(paths.sessions().join(format!("{id}.jsonl"))).unwrap();
        assert!(!text.contains(r#""type":"function""#));
        // A plain resume of the held session attaches, under its Function.
        let Reply::Opened(opened) = other.ask(&resume_with(&project, &id, None)) else {
            panic!("not attached")
        };
        assert_eq!(opened.function, "fixture-minimal");
    }

    /// A session loaded that nobody holds is built again at a resume, so
    /// `--function` switches it, and the switch stays for the next plain
    /// resume (AGL-167, D2, D6, D8).
    #[test]
    fn an_unheld_session_is_switched_for_good() {
        let dir = TempDir::new();
        let (paths, socket, project, client, id) = one_session(&dir);
        drop(client);
        thread::sleep(Duration::from_millis(300));
        let (mut again, _) = Client::new(&socket, proto::VERSION);
        let Reply::Opened(opened) = again.ask(&resume_with(&project, &id, Some("fixture-high"))) else {
            panic!("not reopened")
        };
        assert!(opened.resumed);
        assert_eq!(opened.function, "fixture-high");
        let text = std::fs::read_to_string(paths.sessions().join(format!("{id}.jsonl"))).unwrap();
        assert_eq!(text.matches(r#""type":"function""#).count(), 1, "{text}");
        drop(again);
        thread::sleep(Duration::from_millis(300));
        let (mut third, _) = Client::new(&socket, proto::VERSION);
        let Reply::Opened(opened) = third.ask(&resume_with(&project, &id, None)) else {
            panic!("not reopened")
        };
        assert_eq!(opened.function, "fixture-high");
    }

    /// A resume loads the Function file as it is now, not the header's
    /// snapshot: the file gone, the session continues loose and says so
    /// (AGL-167, D1, D3).
    #[test]
    fn a_resume_reads_the_function_file_not_the_snapshot() {
        let dir = TempDir::new();
        let (paths, socket) = daemon(&dir);
        let project = dir.0.join("project");
        std::fs::create_dir_all(&project).unwrap();
        std::fs::create_dir_all(paths.functions()).unwrap();
        let mine = paths.functions().join("mine.nix");
        std::fs::write(
            &mine,
            r#"{ agl, ... }: { policy = agl.policies.minimal; model = agl.models."qwen3.8-27b-iq4_xs"; }"#,
        )
        .unwrap();
        std::fs::write(
            paths.config.join("settings.nix"),
            settings_file("").replace("fixture-minimal", "mine"),
        )
        .unwrap();
        let (mut client, _) = Client::new(&socket, proto::VERSION);
        let Reply::Opened(opened) = client.ask(&open(&project, None)) else {
            panic!("not opened")
        };
        let id = opened.session.id;
        drop(client);
        thread::sleep(Duration::from_millis(300));
        std::fs::remove_file(&mine).unwrap();
        let (mut again, _) = Client::new(&socket, proto::VERSION);
        let Reply::Opened(opened) = again.ask(&resume_with(&project, &id, None)) else {
            panic!("not reopened")
        };
        assert!(opened.resumed);
        let text = std::fs::read_to_string(paths.sessions().join(format!("{id}.jsonl"))).unwrap();
        assert!(text.contains("continuing loose"), "{text}");
    }
}
