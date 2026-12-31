use crate::types::{Applied, Ctx, Intent, Result, Stage, StageId};

pub struct RestoreStage;

impl RestoreStage {
    pub fn restore_text(text: &str, intent: &Intent) -> String {
        let mut out = text.to_string();
        for (k, v) in &intent.placeholders {
            out = out.replace(k, v);
        }
        out
    }
}

impl Stage for RestoreStage {
    fn id(&self) -> StageId {
        StageId::Restore
    }

    fn apply(&self, intent: &mut Intent, _ctx: &Ctx) -> Result<Applied> {
        let restored = Self::restore_text(&intent.raw, intent);
        if restored == intent.raw {
            return Ok(Applied::Skipped);
        }
        intent.raw = restored;
        Ok(Applied::Modified)
    }
}
