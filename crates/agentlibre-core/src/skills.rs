//! Skills (AGL-152): drop-in folders `skills/<name>/SKILL.md` of the open
//! agentskills format, loaded by progressive disclosure like the memory
//! index: the prompt carries one `name: description` line per skill (D2),
//! and the `skill` tool brings the body and the folder's file list (D5).
//! Unknown frontmatter keys are read past (D7): with no execution and no
//! hooks there is nothing to apply them with.

use std::fs;
use std::path::{Path, PathBuf};

/// What starts the runtime message with the index of the skills, like the
/// memory's (D2).
pub const SKILLS_MESSAGE: &str = "workspace skills\n";

/// How much of a SKILL.md body one `use` brings; a bigger one is cut with
/// a word, as the file of a long bash output is whole elsewhere.
const BODY_CAP: usize = 32 * 1024;

/// How many files of a folder the listing names before it says `more`.
const FILE_CAP: usize = 100;

/// One skill: what the index shows and where its folder is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Skill {
    pub name: String,
    pub description: String,
    pub dir: PathBuf,
}

/// The skills of a run: the workspace's first, then the global ones, the
/// nearer name winning (D4).
#[derive(Debug, Default)]
pub struct Skills {
    skills: Vec<Skill>,
    /// What the loading skipped: a folder whose SKILL.md names nobody.
    notes: Vec<String>,
}

impl Skills {
    /// Loads `skills/` of `workspace` and then of `global`: a folder of
    /// `SKILL.md` with a name and a description is a skill, a broken one
    /// is skipped with a note, never a crash. Nothing on disk is no skills.
    pub fn load(workspace: &Path, global: &Path) -> Skills {
        let mut skills: Vec<Skill> = Vec::new();
        let mut notes = Vec::new();
        for root in [workspace, global] {
            let Ok(entries) = fs::read_dir(root.join("skills")) else {
                continue;
            };
            let mut dirs: Vec<PathBuf> =
                entries.flatten().map(|entry| entry.path()).filter(|path| path.is_dir()).collect();
            // The order of a listing is none; the index keeps one.
            dirs.sort();
            for dir in dirs {
                let Ok(text) = fs::read_to_string(dir.join("SKILL.md")) else {
                    continue;
                };
                match front_of(&text) {
                    Some((name, description)) => {
                        // The nearer of two of one name stands (D4).
                        if skills.iter().any(|held| held.name == name) {
                            continue;
                        }
                        skills.push(Skill { name, description, dir });
                    }
                    None => notes.push(format!(
                        "{}: SKILL.md without a name or a description, skipped",
                        dir.display()
                    )),
                }
            }
        }
        Skills { skills, notes }
    }

    /// The index as the prompt carries it (D2): `None` when there are no
    /// skills, so no message stands for nothing.
    pub fn index(&self) -> Option<String> {
        if self.skills.is_empty() {
            return None;
        }
        let mut text = self
            .skills
            .iter()
            .map(|skill| format!("- {}: {}", skill.name, skill.description))
            .collect::<Vec<_>>()
            .join("\n");
        if !self.notes.is_empty() {
            text.push_str(&self.notes.iter().map(|note| format!("\n{note}")).collect::<String>());
        }
        Some(format!("{SKILLS_MESSAGE}{text}"))
    }

    /// What the `skill use` tool brings: the SKILL.md body whole and the
    /// folder's files by path (D5) — running one of them is a bash call.
    pub fn show(&self, name: &str) -> Option<String> {
        let skill = self.skills.iter().find(|skill| skill.name == name)?;
        let text = fs::read_to_string(skill.dir.join("SKILL.md")).ok()?;
        let body = body_of(&text);
        let body = if body.len() <= BODY_CAP {
            body.to_owned()
        } else {
            let mut end = BODY_CAP;
            while !body.is_char_boundary(end) {
                end -= 1;
            }
            format!("{}…", &body[..end])
        };
        let mut files = Vec::new();
        list(&skill.dir, &skill.dir, &mut files);
        files.sort();
        let shown = files
            .iter()
            .take(FILE_CAP)
            .map(|path| format!("{}/{}", skill.dir.display(), path))
            .collect::<Vec<_>>()
            .join("\n");
        let more = files.len().saturating_sub(FILE_CAP);
        let more = if more > 0 { format!("\n…and {more} more") } else { String::new() };
        Some(format!("skill {} at {}\n\n{body}\n\nfiles:\n{shown}{more}", skill.name, skill.dir.display()))
    }

    /// The skills as loaded, for `agl` and for tests.
    pub fn list(&self) -> &[Skill] {
        &self.skills
    }
}

/// The `name` and `description` of a SKILL.md frontmatter: between `---`
/// lines, `key: value` or a `key: |` block folded to one line; every other
/// key is read past (D7). `None` when either is missing or empty.
fn front_of(text: &str) -> Option<(String, String)> {
    let front = frontmatter_lines(text)?;
    let mut name = None;
    let mut description = None;
    let mut at = 0;
    while at < front.len() {
        let line = front[at];
        at += 1;
        // A folded block: `key: |`, then the indented lines, folded to one.
        let value = match line.split_once(':') {
            Some((_, rest)) if matches!(rest.trim(), "|" | ">" | "|-" | ">-") => {
                let mut block: Vec<&str> = Vec::new();
                while at < front.len()
                    && (front[at].starts_with(' ') || front[at].starts_with('\t') || front[at].trim().is_empty())
                {
                    block.push(front[at].trim());
                    at += 1;
                }
                block.join(" ")
            }
            Some((_, rest)) => rest
                .trim()
                .trim_matches(|c| c == '"' || c == '\'')
                .to_owned(),
            None => continue,
        };
        let key = line.split(':').next().unwrap_or("").trim();
        match key {
            "name" => name = Some(value),
            "description" => description = Some(value),
            _ => {}
        }
    }
    let name = name.filter(|value| !value.is_empty())?;
    let description = description.filter(|value| !value.is_empty())?;
    Some((name, description))
}

/// The lines of a frontmatter between its `---` marks; `None` when the
/// file does not open with one or the block never closes.
fn frontmatter_lines(text: &str) -> Option<Vec<&str>> {
    let mut lines = text.lines();
    if lines.next()?.trim_end() != "---" {
        return None;
    }
    let mut front = Vec::new();
    for line in lines {
        if line.trim_end() == "---" {
            return Some(front);
        }
        front.push(line);
    }
    None
}

/// The body of a SKILL.md: what stands after the closing `---` of its
/// frontmatter, or all of a file that has none.
fn body_of(text: &str) -> &str {
    if !text.starts_with("---") {
        return text.trim();
    }
    let rest = &text[text.lines().next().map_or(0, |line| line.len() + 1)..];
    let mut at = 0;
    for line in rest.split('\n') {
        if line.trim_end() == "---" {
            return rest[at + line.len() + 1..].trim();
        }
        at += line.len() + 1;
    }
    ""
}

/// The files below `dir`, relative to it, no hidden ones, no depth past
/// four, into `files`.
fn list(dir: &Path, root: &Path, files: &mut Vec<String>) {
    walk(dir, root, 0, files);
}

fn walk(dir: &Path, root: &Path, depth: u32, files: &mut Vec<String>) {
    if depth > 4 {
        return;
    }
    let Ok(entries) = fs::read_dir(dir) else { return };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if name.starts_with('.') || files.len() >= FILE_CAP * 4 {
            continue;
        }
        let path = entry.path();
        if path.is_dir() {
            walk(&path, root, depth + 1, files);
        } else if name != "SKILL.md" && let Ok(rel) = path.strip_prefix(root) {
            files.push(rel.display().to_string());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use agentlibre_common::testutil::TempDir;

    /// A skill folder of given frontmatter lines and body.
    fn make(root: &Path, name: &str, front: &str, body: &str) {
        let dir = root.join("skills").join(name);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("SKILL.md"), format!("---\n{front}\n---\n{body}")).unwrap();
    }

    #[test]
    fn the_index_names_each_skill_once() {
        let home = TempDir::new();
        make(&home.0, "alpha", "name: alpha\ndescription: first", "body a");
        make(&home.0, "beta", "name: beta\ndescription: second", "body b");
        let skills = Skills::load(&home.0, Path::new("/none"));
        assert_eq!(
            skills.index().unwrap(),
            "workspace skills\n- alpha: first\n- beta: second"
        );
    }

    #[test]
    fn the_workspace_skill_shadows_the_global_of_its_name() {
        // D4: the nearer of two of one name stands.
        let workspace = TempDir::new();
        let global = TempDir::new();
        make(&workspace.0, "alpha", "name: alpha\ndescription: near", "near body");
        make(&global.0, "alpha", "name: alpha\ndescription: far", "far body");
        make(&global.0, "gamma", "name: gamma\ndescription: only global", "g");
        let skills = Skills::load(&workspace.0, &global.0);
        assert_eq!(
            skills.index().unwrap(),
            "workspace skills\n- alpha: near\n- gamma: only global"
        );
        assert!(skills.show("alpha").unwrap().contains("near body"));
    }

    #[test]
    fn a_skill_without_a_description_is_skipped_with_a_note() {
        let home = TempDir::new();
        make(&home.0, "broken", "name: broken", "no description here");
        make(&home.0, "good", "name: good\ndescription: ok", "b");
        let skills = Skills::load(&home.0, Path::new("/none"));
        let index = skills.index().unwrap();
        assert!(index.contains("- good: ok"), "{index}");
        assert!(!index.contains("- broken"), "{index}");
        // The note names the folder and says what happened.
        assert!(index.contains("broken: SKILL.md without a name or a description, skipped"), "{index}");
    }

    #[test]
    fn no_folder_is_no_skills_and_no_message() {
        let home = TempDir::new();
        assert!(Skills::load(&home.0, Path::new("/none")).index().is_none());
    }

    #[test]
    fn use_brings_the_body_and_the_files_by_path() {
        // D5: paths only; running one is bash's.
        let home = TempDir::new();
        make(&home.0, "alpha", "name: alpha\ndescription: d", "do it\nrun scripts/go.sh");
        fs::create_dir_all(home.0.join("skills/alpha/scripts")).unwrap();
        fs::write(home.0.join("skills/alpha/scripts/go.sh"), "#!/bin/sh\n").unwrap();
        let skills = Skills::load(&home.0, Path::new("/none"));
        let shown = skills.show("alpha").unwrap();
        assert!(shown.contains("do it\nrun scripts/go.sh"), "{shown}");
        assert!(shown.contains("scripts/go.sh"), "{shown}");
        assert!(!shown.contains("scripts/go.sh\nSKILL.md"), "SKILL.md lists itself once as the body");
        assert!(skills.show("nope").is_none());
    }

    #[test]
    fn a_folded_description_folds_to_one_line() {
        let home = TempDir::new();
        make(
            &home.0,
            "alpha",
            "name: alpha\ndescription: |\n  two\n  lines\nlicense: MIT",
            "b",
        );
        let skills = Skills::load(&home.0, Path::new("/none"));
        assert_eq!(skills.index().unwrap(), "workspace skills\n- alpha: two lines");
    }

    #[test]
    fn a_quoted_value_keeps_its_words() {
        let home = TempDir::new();
        make(&home.0, "alpha", "name: \"alpha\"\ndescription: 'says: hi'", "b");
        let skills = Skills::load(&home.0, Path::new("/none"));
        assert_eq!(skills.index().unwrap(), "workspace skills\n- alpha: says: hi");
    }
}
