//! Embedded pre-calibrated cinematic rigs delivered to user projects via `pctx studio init`.

use std::fs;
use std::path::Path;

use crate::schema::{Shotlist, StudioConfig};
use crate::StudioResult;

#[derive(Debug, Clone, Copy)]
pub struct RigFile {
    pub filename: &'static str,
    pub content: &'static str,
}

pub const RIG_FILES: &[RigFile] = &[
    RigFile {
        filename: "LayeredStageRig.js",
        content: include_str!("../rigs/LayeredStageRig.js"),
    },
    RigFile {
        filename: "DepthParallaxRig.js",
        content: include_str!("../rigs/DepthParallaxRig.js"),
    },
    RigFile {
        filename: "ScrollSequenceRig.js",
        content: include_str!("../rigs/ScrollSequenceRig.js"),
    },
    RigFile {
        filename: "SceneTransitionRig.js",
        content: include_str!("../rigs/SceneTransitionRig.js"),
    },
    RigFile {
        filename: "Studio3DRig.js",
        content: include_str!("../rigs/Studio3DRig.js"),
    },
    RigFile {
        filename: "director-bridge.js",
        content: include_str!("../rigs/director-bridge.js"),
    },
];

pub fn list_rigs() -> Vec<&'static str> {
    RIG_FILES.iter().map(|r| r.filename).collect()
}

/// Scaffold `shotlist.json`, `studio.config.json`, and all 5 rigs + `director-bridge.js`
/// inside `<target_dir>/studio/rigs/`.
pub fn scaffold_project(target_dir: &Path, preset: &str) -> StudioResult<Vec<String>> {
    let project_name = target_dir
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("pctx-studio-project");

    let shotlist = Shotlist::from_preset(project_name, preset)?;
    let config = StudioConfig::from_shotlist(&shotlist)?;

    let shotlist_path = target_dir.join("shotlist.json");
    let config_path = target_dir.join("studio.config.json");
    let rigs_dir = target_dir.join("studio").join("rigs");
    fs::create_dir_all(&rigs_dir)?;

    let mut written = Vec::new();
    shotlist.save(&shotlist_path)?;
    written.push(shotlist_path.display().to_string());

    config.save(&config_path)?;
    written.push(config_path.display().to_string());

    for rig in RIG_FILES {
        let out = rigs_dir.join(rig.filename);
        fs::write(&out, rig.content)?;
        written.push(out.display().to_string());
    }

    Ok(written)
}
