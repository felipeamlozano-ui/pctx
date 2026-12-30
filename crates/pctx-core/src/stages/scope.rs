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
        if let Some(first) = targets.first() {
            intent.raw = first.clone();
        }
        Ok(Applied::Modified)
    }
}
