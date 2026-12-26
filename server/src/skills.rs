//! Built-in skills: checklists ZevBot reads before a kind of work. Sources: `skills/*.md`.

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

pub fn get(name: &str) -> Option<&'static str> {
    SKILLS
        .iter()
        .find(|(n, _)| *n == name)
        .map(|(_, text)| *text)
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
        .map(|(name, text)| format!("### {name}\n{}", summary(text)))
        .collect::<Vec<_>>()
        .join("\n\n")
}

#[cfg(test)]
mod tests {
    use super::*;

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
