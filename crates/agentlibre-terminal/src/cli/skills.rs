//! `agl skills list|show <name>` (AGL-152): the skills a run is given — the
//! `skills/` folders of the workspace and of the user config — read with no
//! session and no model, like `agl memory`. A skill is a folder, so there is
//! nothing to write and no store to resolve.

use std::path::Path;
use std::process::ExitCode;

use crate::error::Error;
use agentlibre_common::i18n::{Lang, m};
use agentlibre_common::outln;
use agentlibre_common::paths::Paths;
use agentlibre_common::settings::UserFile;
use agentlibre_common::tr;
use agentlibre_common::skills::Skills;
use agentlibre_surface::commands::Skill;

pub fn run(
    action: Skill,
    user: &UserFile,
    paths: &Paths,
    cwd: &Path,
    lang: Lang,
) -> Result<ExitCode, Error> {
    // The workspace the run would open at, for its `skills/` (D1); the
    // global ones stand beside the settings, in `paths.config`.
    let auto_rehome = user.forge.auto_rehome.unwrap_or(true);
    let project = crate::cli::forge::project_of(paths, cwd, auto_rehome, lang)?;
    let skills = Skills::load(&project.project, &paths.config);
    match action {
        Skill::List => {
            let text = skills
                .index()
                .unwrap_or_else(|| tr!(lang, m::SKILLS_NONE).to_string());
            outln!("{text}");
        }
        Skill::Show { name } => match skills.show(&name) {
            Some(text) => outln!("{text}"),
            // An unknown name says which, and fails, as a missing entry does.
            None => {
                eprintln!("{}", tr!(lang, m::SKILLS_UNKNOWN, name = name));
                return Ok(ExitCode::FAILURE);
            }
        },
    }
    Ok(ExitCode::SUCCESS)
}

#[cfg(test)]
mod tests {
    use super::*;
    use agentlibre_common::settings::UserFile;
    use agentlibre_common::testutil::TempDir;

    fn paths(data: &Path) -> Paths {
        Paths {
            config: data.to_path_buf(),
            data: data.to_path_buf(),
            state: data.to_path_buf(),
            runtime: None,
        }
    }

    #[test]
    fn a_directory_that_is_no_project_lists_no_skills_and_leaves_no_store() {
        let root = TempDir::new();
        let data = root.0.join("data");
        let stray = root.0.join("stray");
        std::fs::create_dir_all(&stray).unwrap();
        assert_eq!(
            run(Skill::List, &UserFile::default(), &paths(&data), &stray, Lang::En).unwrap(),
            ExitCode::SUCCESS
        );
        // An unknown name fails without a trace of a store.
        assert_eq!(
            run(
                Skill::Show { name: "nope".into() },
                &UserFile::default(),
                &paths(&data),
                &stray,
                Lang::En
            )
            .unwrap(),
            ExitCode::FAILURE
        );
        assert!(!data.exists());
    }
}
