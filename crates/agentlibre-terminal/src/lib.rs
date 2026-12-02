//! agentLIBRE: free and open-source agentic system.

mod cli;
mod error;

// The core's modules under the names the terminal's code always used.
pub(crate) use agentlibre_common::{paths, settings, tty};
pub(crate) use agentlibre_core::{
    about,
    action,
    backend,
    engine,
    function,
    i18n,
    plane,
    session,
    weights,
    wsl,
};
// The media a listed session names (AGL-014), in the session listing's tests.
#[cfg(test)]
pub(crate) use agentlibre_core::media;
pub(crate) use agentlibre_forge::{forge, memory};

use std::ffi::OsString;
use std::io::{self, Write};
use std::process::ExitCode;

use cli::args::Command;
use error::{CoreError, Error};
use function::Function;
use agentlibre_common::i18n::{Lang, m};
use agentlibre_common::tr;
use paths::Paths;
use session::Session;
use settings::{function_name, ReplSettings, UserFile};

/// The auto-init of the Run path (AGL-026, D2): the workspace the cwd
/// resolved to is materialized when its marker is missing — the same
/// code `agl init` runs — so the store (the engine log, the forge, the
/// memory, the project settings) exists from the first turn, and the
/// first message in an unregistered directory launches the engine
/// instead of dying on the engine log's missing parent directory. The
/// marker's line goes to stderr; the commands keep their own behavior.
fn auto_init(project: &forge::Workspace, lang: Lang) -> Result<(), Error> {
    if project.dir.join(forge::MARKER_FILE).is_file() {
        return Ok(());
    }
    for line in forge::materialize(project, lang)? {
        eprintln!("{line}");
    }
    Ok(())
}

/// How many sessions `agl --resume` lists (AGL-058, D20).
const SESSIONS_LISTED: usize = 20;

/// The tmux session an interactive run lives in (AGL-149, D2): one per
/// machine, named for the tool, the point `respawn-pane` aims at.
const TMUX_SESSION: &str = "agl";

/// Whether this launch goes into tmux (AGL-149, D1): the interactive
/// REPL only (no `-p`, no session list), a real tty, no tmux of one's
/// own, and neither opt-out set.
fn into_tmux_wanted(
    args: &cli::args::Args,
    env: &impl Fn(&str) -> Option<OsString>,
    interactive: bool,
) -> bool {
    interactive
        && args.prompt.is_none()
        && !args.list_sessions
        && !args.no_tmux
        && env("TMUX").is_none()
        && env("AGL_NO_TMUX").is_none()
}

/// An argument quoted for the shell tmux runs the command through: single
/// quotes, an embedded one closing them, quoted, reopened.
fn shell_quote(arg: &std::ffi::OsStr) -> String {
    format!("'{}'", arg.to_string_lossy().replace('\'', "'\\''"))
}

/// The tmux arguments of a wrapped launch (AGL-149, D1): attach to the
/// session when it stands, else start it; the program and its arguments
/// reach tmux quoted, as tmux joins them into one shell command.
fn tmux_command(program: &std::ffi::OsStr, raw: &[OsString]) -> Vec<String> {
    tmux_run(
        &["new-session", "-A", "-s", TMUX_SESSION],
        program,
        raw,
    )
}

/// The tmux arguments of D4 (AGL-149): a window of the standing session,
/// for a launch `-A` would take apart (see [`tmux_stands`]).
fn tmux_window_command(program: &std::ffi::OsStr, raw: &[OsString]) -> Vec<String> {
    tmux_run(&["new-window", "-t", TMUX_SESSION], program, raw)
}

/// The tmux arguments that join the standing session (AGL-149, D4).
fn tmux_attach() -> Vec<String> {
    vec!["attach".into(), "-t".into(), TMUX_SESSION.into()]
}

/// The tmux arguments of a command: `prefix`, then `--` and the program
/// with its arguments, then the chained options (see [`pane_command`]).
fn tmux_run(prefix: &[&str], program: &std::ffi::OsStr, raw: &[OsString]) -> Vec<String> {
    let mut command: Vec<String> = prefix.iter().map(|arg| (*arg).to_owned()).collect();
    command.push("--".into());
    command.push(pane_command(program, raw));
    // D4 (AGL-154): a pane whose `agl` died stays for reading — its own
    // screen, not tmux's message over it; a clean exit closes as ever.
    command.extend([";".into(), "set-option".into(), "remain-on-exit".into(), "on".into()]);
    command.extend([";".into(), "set-option".into(), "remain-on-exit-format".into(), String::new()]);
    command
}

/// The pane's command: the program and its arguments quoted, and, when it
/// dies by its own code, one key's wait over its last screen before the
/// pane closes; with stdin gone too, `remain-on-exit` keeps that screen
/// (AGL-154, D4). A clean exit closes the pane as ever. The exit code
/// travels with it.
fn pane_command(program: &std::ffi::OsStr, raw: &[OsString]) -> String {
    let mut pane = shell_quote(program);
    for arg in raw {
        pane.push(' ');
        pane.push_str(&shell_quote(arg));
    }
    pane.push_str("; rc=$?; if [ $rc -eq 0 ]; then tmux kill-pane; elif read -r _; then tmux kill-pane; fi; exit $rc");
    pane
}

/// Whether the session of the machine stands (AGL-149, D4): `tmux
/// has-session` answers, saying nothing of its own to the terminal.
fn tmux_stands() -> bool {
    std::process::Command::new("tmux")
        .args(["has-session", "-t", TMUX_SESSION])
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .is_ok_and(|status| status.success())
}

/// The pane of the standing session that is dead, by its id (AGL-154, D5):
/// `remain-on-exit` keeps such a pane for reading its last screen, and a
/// launch that attaches to it gets no prompt at all. `None` when nothing of
/// the session is dead, and when tmux does not answer.
fn dead_pane() -> Option<String> {
    let out = std::process::Command::new("tmux")
        .args(["display-message", "-p", "-t", TMUX_SESSION, "#{pane_dead} #{pane_id}"])
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    dead_pane_of(&String::from_utf8_lossy(&out.stdout))
}

/// The pane's id inside tmux's answer, when its pane is dead (the pure half
/// of [`dead_pane`], testable without a server).
fn dead_pane_of(answer: &str) -> Option<String> {
    let (dead, id) = answer.trim().split_once(' ')?;
    (dead == "1").then(|| id.to_owned())
}

/// The tmux arguments that take a dead pane back (AGL-154, D5): the new
/// program in its place, with the same rule to stay for reading when it dies.
fn pane_respawn(pane: &str, program: &std::ffi::OsStr, raw: &[OsString]) -> Vec<String> {
    vec![
        "respawn-pane".to_owned(),
        "-k".to_owned(),
        "-t".to_owned(),
        pane.to_owned(),
        pane_command(program, raw),
    ]
}

/// Whether this launch says what it wants of a session (AGL-149, D4): a
/// session to resume, a Function, a plane, a reasoning level. Such a
/// launch runs in a window of its own rather than joining the REPL that
/// already stands, where these words would be set aside unasked.
fn names_its_own(args: &cli::args::Args) -> bool {
    args.resume.is_some()
        || args.function.is_some()
        || args.plane.is_some()
        || args.reasoning.is_some()
}

pub fn cli() -> ExitCode {
    let env = |name: &str| std::env::var_os(name);
    let mut lang = Lang::from_locale(env);
    match run(env, std::env::args_os().skip(1), &mut lang) {
        Ok(code) => code,
        Err(error) => {
            eprintln!("agl: {}", error.message(lang));
            ExitCode::from(error.exit_code())
        }
    }
}

/// Runs `agl`. Switches `lang` to the user file's `language` as soon
/// as that file loads, so later errors and `--help` use it (D66).
fn run(
    env: impl Fn(&str) -> Option<OsString>,
    args: impl IntoIterator<Item = OsString>,
    lang: &mut Lang,
) -> Result<ExitCode, Error> {
    let loaded = Paths::from_env(&env).map_err(Error::from).and_then(|paths| {
        let user = UserFile::load(&paths.settings_file())?;
        Ok((paths, user))
    });
    if let Ok((_, user)) = &loaded
        && let Some(language) = user.language
    {
        *lang = language;
    }
    // A command on a plane's store (AGL-077, D11).
    let raw: Vec<OsString> = args.into_iter().collect();
    let (command, plane) = match cli::args::parse(raw.iter().cloned())? {
        Command::InPlane { plane, command } => (*command, Some(plane)),
        command => (command, None),
    };
    let plane = plane.as_deref();
    let args = match command {
        Command::Version => {
            let _ = writeln!(io::stdout(), "{}", about::version_of(&env));
            return Ok(ExitCode::SUCCESS);
        }
        Command::Help(topic) => {
            // A closed pipe, as in `agl --help | head -1`, is not an error.
            let _ = writeln!(io::stdout(), "{}", cli::help::text(*lang, topic));
            return Ok(ExitCode::SUCCESS);
        }
        Command::Run(args) => args,
        Command::Server(action, yes, function_option) => {
            let (paths, user) = loaded?;
            let cwd = std::env::current_dir().map_err(Error::CurrentDir)?;
            let project = cli::forge::project_of(
                &paths,
                &cwd,
                user.forge.auto_rehome.unwrap_or(true),
                *lang,
            )?;
            let settings = project.server.over(&user.server);
            // The model of the Function is the model of the server
            // (AGL-039, D21): the command works on `--function`, else the
            // project's function (AGL-035, D3).
            let name = function_name(
                function_option.as_deref(),
                project.function.as_deref(),
                user.function.as_deref(),
            );
            let function = Function::load(&[&paths.functions_dir(&project.key), &paths.functions()], &name)?;
            if action == cli::args::ServerAction::Command {
                return cli::serve::print_command(&name, &function, &settings);
            }
            // The weights: `start` asks for a file it does not find, as a
            // run does; `status` and `stop` keep the name (AGL-039, D24).
            let mut model = function.model.clone();
            model.llama_external = settings.llama_external;
            model.llama_private_ca = settings.llama_private_ca.clone();
            model.strata_private_ca = settings.strata_private_ca.clone();
            let missing = match action {
                cli::args::ServerAction::Start if tty::is_interactive() => {
                    weights::Missing::Ask(&agentlibre_common::tty::ask_line, &|line| eprintln!("{line}"))
                }
                cli::args::ServerAction::Start => weights::Missing::Fail,
                _ => weights::Missing::Keep,
            };
            let models = wsl::own_models(paths.models())?;
            weights::resolve(
                &mut model,
                &mut settings::WhisperFile::default(),
                &weights::Folders {
                    own: models.clone(),
                    listed: &user.models,
                    user_path: &paths.settings_file(),
                },
                &function.sources,
                &missing,
                *lang,
            )?;
            let server = engine::Server::of(&project, paths.runtime.clone(), &settings, model)?;
            return cli::serve::run(action, &server, &models, env("PATH"), yes, *lang);
        }
        Command::Init => {
            let (paths, user) = loaded?;
            let cwd = std::env::current_dir().map_err(Error::CurrentDir)?;
            return cli::init::run(&user, &paths, &cwd, *lang);
        }
        // Parsed before the settings load (AGL-061, D1), it runs after
        // them, so `[forge]` and `language` apply.
        Command::Forge(action) => {
            let (paths, user) = loaded?;
            let cwd = std::env::current_dir().map_err(Error::CurrentDir)?;
            return cli::forge::run(action, plane, &user, &paths, &cwd, *lang);
        }
        Command::Function(action) => {
            let (paths, user) = loaded?;
            let cwd = std::env::current_dir().map_err(Error::CurrentDir)?;
            return cli::function::run(action, plane, &user, &paths, &cwd, *lang);
        }
        Command::Search(action) => {
            let (paths, user) = loaded?;
            return cli::search::run(action, &user, &paths, *lang);
        }
        Command::Memory(action) => {
            let (paths, user) = loaded?;
            let cwd = std::env::current_dir().map_err(Error::CurrentDir)?;
            return cli::memory::run(action, plane, &user, &paths, &cwd, *lang);
        }
        Command::Skill(action) => {
            let (paths, user) = loaded?;
            let cwd = std::env::current_dir().map_err(Error::CurrentDir)?;
            return cli::skills::run(action, &user, &paths, &cwd, *lang);
        }
        Command::Plane(action) => {
            let (paths, _) = loaded?;
            let cwd = std::env::current_dir().map_err(Error::CurrentDir)?;
            return cli::plane::run(action, &paths, &cwd, *lang);
        }
        Command::Session(show) => {
            let (paths, user) = loaded?;
            let cwd = std::env::current_dir().map_err(Error::CurrentDir)?;
            return cli::session::run(show, plane, &user, &paths, &cwd, *lang);
        }
        Command::Send { session, message } => {
            let (paths, _) = loaded?;
            let cwd = std::env::current_dir().map_err(Error::CurrentDir)?;
            return cli::send::run(&session, &message, &paths, &cwd, *lang);
        }
        Command::Restart => {
            let (paths, _) = loaded?;
            return cli::restart::run(&paths, *lang);
        }
        // The launcher starts `agl-notify` beside itself; it needs no paths (D23).
        Command::Notify => return cli::notify::run(*lang),
        Command::Bridge(action) => {
            let (paths, user) = loaded?;
            return cli::bridge::run(action, &user, &paths, *lang);
        }
        Command::Daemon => {
            let (paths, _) = loaded?;
            // A daemon already answers: agl is served, not broken — it says
            // so and exits 0 (AGL-120, D4), so a unit and a forked process
            // that lose the race for the socket leave no failed unit behind.
            if let Err(error) = agentlibre_daemon::serve(paths) {
                if let agentlibre_daemon::Error::Running { path } = error {
                    println!("{}", tr!(*lang, m::DAEMON_SERVED, path = path.display()));
                    return Ok(ExitCode::SUCCESS);
                } else {
                    return Err(error.into());
                }
            }
            return Ok(ExitCode::SUCCESS);
        }
        Command::InPlane { .. } => unreachable!("taken apart above"),
    };
    // AGL-149, D1: an interactive launch from outside tmux goes inside it,
    // into the one session of the machine (D2), with its own arguments;
    // `--no-tmux`, `AGL_NO_TMUX=1` and a tmux of one's own are exempted.
    if into_tmux_wanted(&args, &env, tty::is_interactive()) {
        let program = agentlibre_client::resume_program().unwrap_or_else(|| "agl".into());
        // AGL-149, D4: `-A` takes the standing session and drops the
        // command given with it, so a launch that names what it wants
        // opens a window of that session instead; a bare launch joins it
        // and is told so, not left to wonder.
        if tmux_stands() {
            if names_its_own(&args) {
                let window = std::process::Command::new("tmux")
                    .args(tmux_window_command(&program, &raw))
                    .stdout(std::process::Stdio::null())
                    .stderr(std::process::Stdio::null())
                    .status();
                // The window only when it truly opened: a session that fell
                // between these two words is one to start again below.
                if window.is_ok_and(|status| status.success()) {
                    let mut attach = std::process::Command::new("tmux");
                    attach.args(tmux_attach());
                    return Err(Error::TmuxSpawn {
                        source: std::os::unix::process::CommandExt::exec(&mut attach),
                    });
                }
            } else if let Some(pane) = dead_pane() {
                // D5 (AGL-154): the standing session's pane shows a dead
                // `agl`'s goodbye and takes no program; this launch takes
                // the pane back rather than attaching to a dead screen.
                let respawned = std::process::Command::new("tmux")
                    .args(pane_respawn(&pane, &program, &raw))
                    .stdout(std::process::Stdio::null())
                    .stderr(std::process::Stdio::null())
                    .status()
                    .is_ok_and(|status| status.success());
                if respawned {
                    // The rule to stay for reading rides the new pane too;
                    // a session that had it keeps it, one that did not gains it.
                    let _ = std::process::Command::new("tmux")
                        .args(["set-option", "-t", TMUX_SESSION, "remain-on-exit", "on"])
                        .stdout(std::process::Stdio::null())
                        .stderr(std::process::Stdio::null())
                        .status();
                    let mut attach = std::process::Command::new("tmux");
                    attach.args(tmux_attach());
                    return Err(Error::TmuxSpawn {
                        source: std::os::unix::process::CommandExt::exec(&mut attach),
                    });
                }
            } else {
                let _ = writeln!(
                    io::stderr(),
                    "{}",
                    tr!(*lang, m::TMUX_ATTACH, session = TMUX_SESSION)
                );
            }
        }
        let mut tmux = std::process::Command::new("tmux");
        tmux.args(tmux_command(&program, &raw));
        // The exec only returns when it failed; the pane lives on tmux's
        // server, so a dying terminal takes nothing with it (D3).
        return Err(Error::TmuxSpawn {
            source: std::os::unix::process::CommandExt::exec(&mut tmux),
        });
    }
    let (paths, user) = loaded?;
    let cwd = std::env::current_dir().map_err(Error::CurrentDir)?;
    // The project settings come from the store of the project (AGL-010).
    let project = cli::forge::project_of(
        &paths,
        &cwd,
        user.forge.auto_rehome.unwrap_or(true),
        *lang,
    )?;
    // `agl --resume` with no id lists the sessions (AGL-058, D20).
    if args.list_sessions {
        let found = Session::latest(&paths.sessions(), &project.project, SESSIONS_LISTED);
        if found.is_empty() {
            let _ = writeln!(io::stdout(), "{}", tr!(*lang, m::NO_SESSIONS));
        }
        for session in found {
            let _ = writeln!(io::stdout(), "{}  {}  {}", session.id, session.time, session.label());
        }
        return Ok(ExitCode::SUCCESS);
    }
    auto_init(&project, *lang)?;
    if args.resume.is_some() && args.function.is_some() {
        return Err(CoreError::FunctionWithResume.into());
    }
    // The engine agl launched is the daemon's now, stopped when no plane
    // uses it (AGL-076, D16); the sessions are the repl crate's (AGL-131, D4).
    agentlibre_repl::run(agentlibre_repl::Options {
        paths,
        repl: ReplSettings::of(&user),
        colors: user.colors,
        cwd,
        lang: *lang,
        version: about::version_of(&env),
        args: agentlibre_repl::Args {
            prompt: args.prompt.clone(),
            resume: args.resume.clone(),
            function: args.function.clone(),
            plane: args.plane.clone(),
            reasoning: args.reasoning,
            yes: args.yes,
            attach: args.attach.clone(),
        },
    })
    .map_err(Error::from)
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::*;
    use agentlibre_common::testutil::TempDir;

    /// The workspace of a fresh, unregistered `cwd` under a fresh `data`
    /// (nothing stored there, so no choice is asked).
    fn fresh(data: &Path, cwd: &Path) -> forge::Workspace {
        let (ws, lines) = forge::resolve(
            data,
            cwd,
            Lang::En,
            true,
            &|options| Err(crate::forge::error::Error::RehomeNoStore {
                stores: options.to_vec(),
            }
            .into()),
        )
        .unwrap();
        assert!(lines.is_empty());
        ws
    }

    #[test]
    fn the_auto_init_materializes_a_fresh_workspace() {
        let dir = TempDir::new();
        let data = dir.0.join("data");
        let cwd = dir.0.join("project");
        std::fs::create_dir(&cwd).unwrap();
        let ws = fresh(&data, &cwd);
        let marker = ws.dir.join(forge::MARKER_FILE);
        assert!(!marker.is_file());
        auto_init(&ws, Lang::En).unwrap();
        assert!(marker.is_file());
        let text = std::fs::read_to_string(&marker).unwrap();
        assert!(text.contains(&ws.identity));
    }

    #[test]
    fn the_auto_init_is_a_no_op_on_a_registered_workspace() {
        let dir = TempDir::new();
        let data = dir.0.join("data");
        let cwd = dir.0.join("project");
        std::fs::create_dir(&cwd).unwrap();
        let ws = fresh(&data, &cwd);
        auto_init(&ws, Lang::En).unwrap();
        let marker = ws.dir.join(forge::MARKER_FILE);
        let before = std::fs::read(&marker).unwrap();
        // A second run changes nothing.
        auto_init(&ws, Lang::En).unwrap();
        assert_eq!(std::fs::read(&marker).unwrap(), before);
        // The store holds only the marker.
        let entries: Vec<String> = std::fs::read_dir(&ws.dir)
            .unwrap()
            .flatten()
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(entries, vec![forge::MARKER_FILE.to_string()]);
    }

    #[test]
    fn tmux_wraps_only_an_interactive_run() {
        // AGL-149, D1: only the REPL launch, with no tmux and no opt-out.
        let no_env = |_: &str| None::<OsString>;
        let repl = cli::args::Args::default();
        assert!(into_tmux_wanted(&repl, &no_env, true));
        // A tty that is not one, a `-p`, a bare `--resume`, `--no-tmux`,
        // tmux of one's own, or the env opt-out all leave the run alone.
        assert!(!into_tmux_wanted(&repl, &no_env, false));
        assert!(!into_tmux_wanted(
            &cli::args::Args {
                prompt: Some("hi".into()),
                ..Default::default()
            },
            &no_env,
            true
        ));
        assert!(!into_tmux_wanted(
            &cli::args::Args {
                list_sessions: true,
                ..Default::default()
            },
            &no_env,
            true
        ));
        assert!(!into_tmux_wanted(
            &cli::args::Args {
                no_tmux: true,
                ..Default::default()
            },
            &no_env,
            true
        ));
        assert!(!into_tmux_wanted(&repl, &|k| (k == "TMUX").then(|| "x".into()), true));
        assert!(!into_tmux_wanted(
            &repl,
            &|k| (k == "AGL_NO_TMUX").then(|| "1".into()),
            true
        ));
    }

    #[test]
    fn the_tmux_command_attaches_and_quotes() {
        // AGL-149, D1, D2: one session `agl`, `-A` to attach, every word
        // quoted so tmux's shell join keeps it whole.
        let raw: Vec<OsString> = ["--plane", "it's", "--resume", "last"]
            .iter()
            .map(OsString::from)
            .collect();
        assert_eq!(
            tmux_command("agl".as_ref(), &raw),
            [
                "new-session",
                "-A",
                "-s",
                "agl",
                "--",
                // D4 (AGL-154): one shell command — the program, and when it
                // dies a wait for one key; `remain-on-exit` keeps the screen.
                "'agl' '--plane' 'it'\\''s' '--resume' 'last'; rc=$?; if [ $rc -eq 0 ]; then tmux kill-pane; elif read -r _; then tmux kill-pane; fi; exit $rc",
                ";",
                "set-option",
                "remain-on-exit",
                "on",
                ";",
                "set-option",
                "remain-on-exit-format",
                "",
            ]
        );
    }

    #[test]
    fn a_dead_pane_is_named_and_taken_back() {
        // AGL-154, D5: tmux answers `<dead> <id>` of the pane, and a dead
        // one is named by its id; the respawn puts the program in its place.
        assert_eq!(dead_pane_of("1 %12\n"), Some("%12".to_owned()));
        assert_eq!(dead_pane_of("0 %12\n"), None);
        assert_eq!(dead_pane_of(""), None);
        assert_eq!(dead_pane_of("1"), None);
        let raw: Vec<OsString> = ["--resume", "last"]
            .iter()
            .map(OsString::from)
            .collect();
        assert_eq!(
            pane_respawn("%12", "agl".as_ref(), &raw),
            [
                "respawn-pane",
                "-k",
                "-t",
                "%12",
                "'agl' '--resume' 'last'; rc=$?; if [ $rc -eq 0 ]; then tmux kill-pane; elif read -r _; then tmux kill-pane; fi; exit $rc",
            ]
        );
    }

    #[test]
    fn a_launch_that_names_a_session_gets_its_own_window() {
        // AGL-149, D4: what `-A` would drop goes into a window of the
        // standing session instead, quoted as the attach keeps it.
        let raw: Vec<OsString> = ["--plane", "it's"]
            .iter()
            .map(OsString::from)
            .collect();
        assert_eq!(
            tmux_window_command("agl".as_ref(), &raw),
            [
                "new-window",
                "-t",
                "agl",
                "--",
                "'agl' '--plane' 'it'\\''s'; rc=$?; if [ $rc -eq 0 ]; then tmux kill-pane; elif read -r _; then tmux kill-pane; fi; exit $rc",
                ";",
                "set-option",
                "remain-on-exit",
                "on",
                ";",
                "set-option",
                "remain-on-exit-format",
                "",
            ]
        );
        assert_eq!(tmux_attach(), ["attach", "-t", "agl"]);
        // The words that say what the launch wants of a session, and the
        // ones that do not: `--yes` and `--no-tmux` ask nothing of a REPL.
        for named in [
            cli::args::Args {
                resume: Some("last".into()),
                ..Default::default()
            },
            cli::args::Args {
                function: Some("coder".into()),
                ..Default::default()
            },
            cli::args::Args {
                plane: Some("work".into()),
                ..Default::default()
            },
            cli::args::Args {
                reasoning: Some(agentlibre_common::reasoning::ReasoningLevel::Low),
                ..Default::default()
            },
        ] {
            assert!(names_its_own(&named));
        }
        for plain in [
            cli::args::Args::default(),
            cli::args::Args {
                yes: true,
                ..Default::default()
            },
            cli::args::Args {
                no_tmux: true,
                ..Default::default()
            },
        ] {
            assert!(!names_its_own(&plain));
        }
    }
}
