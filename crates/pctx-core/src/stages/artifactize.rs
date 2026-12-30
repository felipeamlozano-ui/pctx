use std::fs;

use goblin::Object;

use crate::types::{Applied, Ctx, Fact, Intent, Result, Stage, StageId};

pub struct ArtifactizeStage;

impl Stage for ArtifactizeStage {
    fn id(&self) -> StageId {
        StageId::Artifactize
    }

    fn apply(&self, intent: &mut Intent, ctx: &Ctx) -> Result<Applied> {
        let Some(ref path) = ctx.artifact_path else {
            return Ok(Applied::Skipped);
        };
        let bytes = fs::read(path)?;
        let obj =
            Object::parse(&bytes).map_err(|e| crate::types::PctxError::Stage(e.to_string()))?;

        match obj {
            Object::PE(pe) => {
                intent.facts.push(Fact {
                    key: "format".into(),
                    value: "PE".into(),
                });
                intent.facts.push(Fact {
                    key: "arch".into(),
                    value: if pe.is_64 {
                        "x86_64".into()
                    } else {
                        "x86".into()
                    },
                });
                intent.facts.push(Fact {
                    key: "sections".into(),
                    value: pe.sections.len().to_string(),
                });
                intent.facts.push(Fact {
                    key: "imports".into(),
                    value: pe.imports.len().to_string(),
                });
            }
            Object::Elf(elf) => {
                intent.facts.push(Fact {
                    key: "format".into(),
                    value: "ELF".into(),
                });
                intent.facts.push(Fact {
                    key: "arch".into(),
                    value: if elf.is_64 {
                        "64-bit".into()
                    } else {
                        "32-bit".into()
                    },
                });
                intent.facts.push(Fact {
                    key: "sections".into(),
                    value: elf.section_headers.len().to_string(),
                });
                intent.facts.push(Fact {
                    key: "imports".into(),
                    value: elf.dynsyms.len().to_string(),
                });
            }
            _ => {
                intent.facts.push(Fact {
                    key: "format".into(),
                    value: "other".into(),
                });
            }
        }
        Ok(Applied::Modified)
    }
}
