//! Built-in lazy-loaded skills registry with 3-layer progressive disclosure.
//!
//! - Layer 0 (core pointer): `format_builtin_skill_index()` emits only a minimal trigger index.
//! - Layer 1 (`SKILL.md`): loaded on demand via `find_builtin_skill(id)`.
//! - Layer 2 (`references/*.md`): loaded selectively via `find_builtin_reference(id, ref_name)`.

use serde::Serialize;

#[derive(Debug, Clone, Copy)]
pub struct SkillRef {
    pub name: &'static str,
    pub path: &'static str,
    pub summary: &'static str,
    pub content: &'static str,
}

#[derive(Debug, Clone, Copy)]
pub struct BuiltinSkill {
    pub id: &'static str,
    pub description: &'static str,
    pub triggers: &'static [&'static str],
    pub skill_md: &'static str,
    pub references: &'static [SkillRef],
}

#[derive(Debug, Clone, Serialize)]
pub struct BuiltinSkillMeta {
    pub id: &'static str,
    pub description: &'static str,
    pub triggers: &'static [&'static str],
    pub references: Vec<&'static str>,
    pub load_cli: String,
    pub load_mcp: String,
}

const UI_DESIGN_REFS: &[SkillRef] = &[
    SkillRef {
        name: "foundations",
        path: "references/foundations.md",
        summary: "6-layer refinement pipeline, concentric radii, validated 60/30/10 palettes, Asset-First composition.",
        content: include_str!("../../../skills/ui-design/references/foundations.md"),
    },
    SkillRef {
        name: "archetypes",
        path: "references/archetypes.md",
        summary: "8 visual archetypes (Dark-First Precision, Swiss, Liquid Glass, Expressive, Soft Bento, Editorial, Industrial, Dynamic Brand-Forward).",
        content: include_str!("../../../skills/ui-design/references/archetypes.md"),
    },
    SkillRef {
        name: "motion-and-scroll",
        path: "references/motion-and-scroll.md",
        summary: "Motion grammar, 10 tactile micro-interactions, Elastic Pill clip-path technique, and 8 scroll patterns.",
        content: include_str!("../../../skills/ui-design/references/motion-and-scroll.md"),
    },
    SkillRef {
        name: "cinematic-3d",
        path: "references/cinematic-3d.md",
        summary: "4-layer stage, Lenis + GSAP ScrollTrigger + Three.js, studio PBR lighting, exploded view, and WebGL/mobile fallbacks.",
        content: include_str!("../../../skills/ui-design/references/cinematic-3d.md"),
    },
    SkillRef {
        name: "checklists",
        path: "references/checklists.md",
        summary: "WCAG AA contrast, mobile/touch, accessibility, prefers-reduced-motion, and stress-test checklists.",
        content: include_str!("../../../skills/ui-design/references/checklists.md"),
    },
];

const UI_DESIGN_TRIGGERS: &[&str] = &[
    "ui",
    "ux",
    "design",
    "front-end",
    "frontend",
    "landing",
    "dashboard",
    "mobile",
    "design system",
    "animation",
    "animação",
    "animacoes",
    "animações",
    "motion",
    "scroll",
    "layout",
    "css",
    "tailwind",
    "component",
    "componente",
    "interface",
];

const BUILTIN_SKILLS: &[BuiltinSkill] = &[BuiltinSkill {
    id: "ui-design",
    description: "On-demand UI/UX design workflow for front-end, landing pages, dashboards, mobile apps, design systems, and animations.",
    triggers: UI_DESIGN_TRIGGERS,
    skill_md: include_str!("../../../skills/ui-design/SKILL.md"),
    references: UI_DESIGN_REFS,
}];

pub fn builtin_skills() -> &'static [BuiltinSkill] {
    BUILTIN_SKILLS
}

pub fn find_builtin_skill(id: &str) -> Option<&'static BuiltinSkill> {
    let needle = id.trim().to_ascii_lowercase();
    BUILTIN_SKILLS
        .iter()
        .find(|s| s.id.eq_ignore_ascii_case(&needle))
}

/// Look up a Layer 2 reference inside a built-in skill.
/// Accepts `"foundations"`, `"foundations.md"`, or `"references/foundations.md"`.
pub fn find_builtin_reference(skill_id: &str, ref_name: &str) -> Option<&'static SkillRef> {
    let skill = find_builtin_skill(skill_id)?;
    let normalized = ref_name
        .trim()
        .replace('\\', "/")
        .trim_start_matches("references/")
        .trim_end_matches(".md")
        .to_ascii_lowercase();
    skill
        .references
        .iter()
        .find(|r| r.name.eq_ignore_ascii_case(&normalized))
}

/// Returns compact Layer 0 metadata for all built-in skills (no bodies included).
pub fn builtin_skill_metadata() -> Vec<BuiltinSkillMeta> {
    BUILTIN_SKILLS
        .iter()
        .map(|s| BuiltinSkillMeta {
            id: s.id,
            description: s.description,
            triggers: s.triggers,
            references: s.references.iter().map(|r| r.name).collect(),
            load_cli: format!("pctx skill get {}", s.id),
            load_mcp: format!(r#"pctx_skill(action="get", id="{}")"#, s.id),
        })
        .collect()
}

/// Match built-in skills against a prompt using trigger tokens, returning metadata only.
pub fn match_builtin_skills(prompt: &str) -> Vec<BuiltinSkillMeta> {
    let low = prompt.to_ascii_lowercase();
    BUILTIN_SKILLS
        .iter()
        .filter(|s| low.contains(s.id) || s.triggers.iter().any(|t| low.contains(*t)))
        .map(|s| BuiltinSkillMeta {
            id: s.id,
            description: s.description,
            triggers: s.triggers,
            references: s.references.iter().map(|r| r.name).collect(),
            load_cli: format!("pctx skill get {}", s.id),
            load_mcp: format!(r#"pctx_skill(action="get", id="{}")"#, s.id),
        })
        .collect()
}

/// Formats a minimal Layer 0 index (1 line per skill, no body leak).
pub fn format_builtin_skill_index() -> String {
    let mut lines = Vec::with_capacity(BUILTIN_SKILLS.len());
    for s in BUILTIN_SKILLS {
        let refs = s
            .references
            .iter()
            .map(|r| r.name)
            .collect::<Vec<_>>()
            .join(", ");
        lines.push(format!(
            "- `{}` — {} Load: `pctx skill get {}` (refs: {refs})",
            s.id, s.description, s.id
        ));
    }
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn registry_exposes_ui_design_and_all_four_references() {
        let skill = find_builtin_skill("ui-design").expect("ui-design skill must exist");
        assert!(skill.skill_md.contains("Zero AI Slop"));
        assert_eq!(skill.references.len(), 5);
        for name in [
            "foundations",
            "archetypes",
            "motion-and-scroll",
            "cinematic-3d",
            "checklists",
        ] {
            assert!(
                find_builtin_reference("ui-design", name).is_some(),
                "missing ref {name}"
            );
        }
    }

    #[test]
    fn reference_lookup_accepts_short_md_and_prefixed_paths() {
        let a = find_builtin_reference("ui-design", "foundations").unwrap();
        let b = find_builtin_reference("ui-design", "foundations.md").unwrap();
        let c = find_builtin_reference("ui-design", "references/foundations.md").unwrap();
        assert_eq!(a.path, b.path);
        assert_eq!(b.path, c.path);
        assert!(find_builtin_reference("ui-design", "nonexistent").is_none());
        assert!(find_builtin_skill("unknown-skill").is_none());
    }

    #[test]
    fn layer0_index_contains_pointer_without_body_leak() {
        let index = format_builtin_skill_index();
        assert!(index.contains("ui-design"));
        assert!(index.contains("pctx skill get ui-design"));
        assert!(!index.contains("Dark-First Precision"));
        assert!(!index.contains("Squash & Stretch"));
        assert!(!index.contains("R_externo"));
        assert!(!index.contains("#C6F432"));
    }

    #[test]
    fn match_builtin_skills_returns_metadata_on_ui_prompts_only() {
        let ui_hits = match_builtin_skills("Build a dark dashboard with smooth scroll animations");
        assert_eq!(ui_hits.len(), 1);
        assert_eq!(ui_hits[0].id, "ui-design");

        let backend_hits = match_builtin_skills("Refactor sqlite WAL checkpoint transaction retry");
        assert!(backend_hits.is_empty());
    }
}
