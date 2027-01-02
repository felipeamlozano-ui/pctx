pub mod adapters;
pub mod brain;
pub mod compiler;
pub mod context;
pub mod core;
pub mod mcp;
pub mod paths;
pub mod policy;
pub mod rules;
pub mod skills;
pub mod stages;
pub mod swarm;
pub mod types;
pub mod vault;
pub mod web;

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use crate::compiler::Compiler;
    use crate::context::{build_economy_compiler, load_profile, prepare};
    use crate::stages::deentity::DeentityStage;
    use crate::stages::normalize::NormalizeStage;
    use crate::stages::restore::RestoreStage;
    use crate::types::{Ctx, Intent, StageId, TaskKind};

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
    fn compile_is_idempotent() {
        let ctx = test_ctx();
        let compiler = build_economy_compiler(&ctx.profile);
        let intent = Intent::new(
            "Por favor, analise `src/lib.rs` com sk-abc1234567890xyz. Muito obrigado!",
            TaskKind::Explain,
        );

        let first = compiler.compile(intent, &ctx).unwrap();
        let second = compiler.compile(first.intent.clone(), &ctx).unwrap();

        assert_eq!(first.intent.manifest, second.intent.manifest);
        assert_eq!(first.intent.raw, second.intent.raw);
        assert!(first.intent.manifest.applied.contains(&StageId::Normalize));
        assert!(first.intent.manifest.applied.contains(&StageId::Deentity));
    }

    #[test]
    fn deentity_and_restore_roundtrip() {
        let ctx = test_ctx();
        let compiler = Compiler::new(vec![Box::new(NormalizeStage), Box::new(DeentityStage)]);
        let intent = Intent::new(
            "Por favor verifique `src/main.rs` com sk-secret1234567890 e dev@tupi.org obrigado",
            TaskKind::Audit,
        );
        let compiled = compiler.compile(intent, &ctx).unwrap();
        assert!(!compiled.intent.raw.contains("sk-secret1234567890"));
        assert!(!compiled.intent.raw.contains("dev@tupi.org"));
        assert!(compiled.intent.raw.contains("`src/main.rs`"));

        let restored = RestoreStage::restore_text(&compiled.intent.raw, &compiled.intent);
        assert!(restored.contains("sk-secret1234567890"));
        assert!(restored.contains("dev@tupi.org"));
    }

    #[test]
    fn prepare_reduces_context_size() {
        let ctx = test_ctx();
        let pkg = prepare("Por favor explique `src/compiler.rs` obrigado", &ctx).unwrap();
        assert!(pkg.total_repo_files > 0);
        assert!(pkg.package_bytes < pkg.total_repo_bytes);
        assert!(pkg.saved_pct > 50.0);
    }
}
