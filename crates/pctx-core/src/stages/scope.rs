use crate::types::{Applied, Ctx, Fact, Intent, Result, Stage, StageId};

pub struct ScopeStage;

impl Stage for ScopeStage {
    fn id(&self) -> StageId {
        StageId::Scope
    }

    fn apply(&self, intent: &mut Intent, _ctx: &Ctx) -> Result<Applied> {
        let targets: Vec<String> = intent
            .raw
            .split([',', ';'])
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToString::to_string)
            .collect();

        if targets.len() <= 1 {
            return Ok(Applied::Skipped);
        }

        intent.facts.push(Fact {
            key: "scope_units".into(),
            value: targets.len().to_string(),
        });
        // Preserve the full multi-clause prompt intact; classification moves to StageId::Classify in Phase 5.
        Ok(Applied::Skipped)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::context::load_profile;
    use crate::types::TaskKind;
    use std::path::PathBuf;

    fn test_ctx() -> Ctx {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
        let rules_dir = root.join("rules");
        Ctx {
            workspace: root,
            profile: load_profile(&rules_dir),
            rules_dir,
            artifact_path: None,
        }
    }

    #[test]
    fn preserves_multi_clause_prompt_with_commas_and_semicolons() {
        let prompt = "inspect auth, fix token expiry; run tests";
        let mut intent = Intent::new(prompt, TaskKind::Explain);
        let applied = ScopeStage.apply(&mut intent, &test_ctx()).unwrap();
        assert_eq!(applied, Applied::Skipped);
        assert_eq!(intent.raw, prompt);
        assert_eq!(
            intent
                .facts
                .iter()
                .find(|f| f.key == "scope_units")
                .map(|f| f.value.as_str()),
            Some("3")
        );
    }

    #[test]
    fn single_clause_prompt_is_skipped_without_fact() {
        let prompt = "fix login bug";
        let mut intent = Intent::new(prompt, TaskKind::Explain);
        let applied = ScopeStage.apply(&mut intent, &test_ctx()).unwrap();
        assert_eq!(applied, Applied::Skipped);
        assert_eq!(intent.raw, prompt);
        assert!(intent.facts.is_empty());
    }
}
