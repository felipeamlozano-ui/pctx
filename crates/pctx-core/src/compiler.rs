use crate::types::{Applied, Compiled, Ctx, Intent, Result, Stage};

pub struct Compiler {
    stages: Vec<Box<dyn Stage>>,
}

impl Compiler {
    pub fn new(stages: Vec<Box<dyn Stage>>) -> Self {
        Self { stages }
    }

    pub fn compile(&self, mut intent: Intent, ctx: &Ctx) -> Result<Compiled> {
        for stage in &self.stages {
            let id = stage.id();
            if intent.manifest.applied.contains(&id) {
                continue;
            }
            if stage.apply(&mut intent, ctx)? == Applied::Modified {
                intent.manifest.applied.insert(id);
            }
        }
        Ok(Compiled { intent })
    }
}
