//! Built-in skills: checklists ZevBot reads before a kind of work. Sources: `skills/*.md`.
//! The owner's own version, `<knowledge dir>/skills/<name>.md`, takes the place of a built-in one.
use std::borrow::Cow;
use std::path::Path;

const SKILLS: &[(&str, &str)] = &[
    (
        "coding-workflow",
        include_str!("../../skills/coding-workflow.md"),
    ),
    ("debugging", include_str!("../../skills/debugging.md")),
    (
        "documents-and-research",
        include_str!("../../skills/documents-and-research.md"),
    ),
    (
        "frontend-design",
        include_str!("../../skills/frontend-design.md"),
    ),
    ("ui-testing", include_str!("../../skills/ui-testing.md")),
    (
        "video-production",
        include_str!("../../skills/video-production.md"),
    ),
];

pub fn get(name: &str) -> Option<Cow<'static, str>> {
    find(crate::broker::knowledge_dir().as_deref(), name)
}

fn find(owned: Option<&Path>, name: &str) -> Option<Cow<'static, str>> {
    let (name, text) = SKILLS.iter().find(|(n, _)| *n == name)?;
    let own = owned.and_then(|dir| std::fs::read_to_string(dir.join("skills").join(format!("{name}.md"))).ok());
    Some(own.filter(|t| !t.trim().is_empty()).map_or(Cow::Borrowed(*text), Cow::Owned))
}

/// The first paragraph after the title, which the instructions show for a skill or runbook.
pub fn summary(text: &str) -> String {
    text.split("\n\n")
        .map(str::trim)
        .find(|p| !p.is_empty() && !p.starts_with('#'))
        .unwrap_or("")
        .trim_start_matches("> ")
        .chars()
        .take(3000)
        .collect()
}

pub fn index() -> String {
    SKILLS
        .iter()
        .filter_map(|(name, _)| Some(format!("### {name}\n{}", summary(&get(name)?))))
        .collect::<Vec<_>>()
        .join("\n\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_owners_version_of_a_skill_wins() {
        let dir = std::env::temp_dir().join(format!("zev-skills-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("skills")).unwrap();
        std::fs::write(dir.join("skills/debugging.md"), "# Mine\n\nMy way.").unwrap();
        assert_eq!(find(Some(&dir), "debugging").unwrap(), "# Mine\n\nMy way.");
        assert_eq!(find(Some(&dir), "ui-testing"), find(None, "ui-testing"));
        assert!(find(Some(&dir), "../debugging").is_none());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn every_skill_has_a_title_and_summary() {
        for (name, text) in SKILLS {
            assert!(crate::broker::valid_knowledge_name(name), "{name}");
            assert!(text.starts_with("# "), "{name}");
            assert!(summary(text).len() > 80, "{name}");
        }
        assert!(index().contains("### coding-workflow\nRead before writing"));
        assert!(get("debugging").is_some() && get("missing").is_none());
    }
}
