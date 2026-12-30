use crate::types::{Applied, Ctx, Intent, Result, Stage, StageId};

pub struct ContractStage;

impl Stage for ContractStage {
    fn id(&self) -> StageId {
        StageId::Contract
    }

    fn apply(&self, intent: &mut Intent, ctx: &Ctx) -> Result<Applied> {
        if ctx.profile.active_profile == "economy"
            && intent.raw.len() < ctx.profile.min_prompt_chars_for_contract
        {
            return Ok(Applied::Skipped);
        }

        if intent.raw.contains(&ctx.profile.contract_header) {
            return Ok(Applied::Skipped);
        }

        let header = ctx
            .profile
            .contract_header
            .chars()
            .take(600)
            .collect::<String>();
        intent.raw = format!("{}\n{}", intent.raw, header);
        Ok(Applied::Modified)
    }
}
