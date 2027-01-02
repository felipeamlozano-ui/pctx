//! Strict production contracts for `shotlist.json` and `studio.config.json`.

use std::collections::HashSet;
use std::fs;
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::{StudioError, StudioResult};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ProductionTier {
    Tier1,
    Tier2,
    Tier3,
    Hybrid,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AssetKind {
    Keyframe,
    Cutout,
    Depth,
    Sequence,
    Glb,
    Texture,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AssetStatus {
    Pending,
    Ready,
    Approved,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Chapter {
    pub id: String,
    pub title: String,
    pub mood: String,
    pub palette: Vec<String>,
    pub background: String,
    pub rig: String,
    pub camera_motion: String,
    #[serde(default)]
    pub assets_required: Vec<String>,
    #[serde(default)]
    pub approved: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AssetRecord {
    pub id: String,
    pub kind: AssetKind,
    pub source_path: String,
    #[serde(default)]
    pub derived_paths: Vec<String>,
    pub status: AssetStatus,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Shotlist {
    pub project: String,
    pub tier: ProductionTier,
    pub archetype: String,
    pub chapters: Vec<Chapter>,
    #[serde(default)]
    pub assets: Vec<AssetRecord>,
}

impl Shotlist {
    pub fn validate(&self) -> StudioResult<()> {
        if self.project.trim().is_empty() {
            return Err(StudioError::Validation(
                "shotlist.project must not be empty".into(),
            ));
        }
        if self.archetype.trim().is_empty() {
            return Err(StudioError::Validation(
                "shotlist.archetype must not be empty".into(),
            ));
        }
        if self.chapters.is_empty() {
            return Err(StudioError::Validation(
                "shotlist.chapters must contain at least one chapter".into(),
            ));
        }

        let mut chapter_ids = HashSet::new();
        for ch in &self.chapters {
            if ch.id.trim().is_empty() {
                return Err(StudioError::Validation(
                    "chapter.id must not be empty".into(),
                ));
            }
            if !chapter_ids.insert(ch.id.as_str()) {
                return Err(StudioError::Validation(format!(
                    "duplicate chapter id '{}'",
                    ch.id
                )));
            }
            if ch.title.trim().is_empty() {
                return Err(StudioError::Validation(format!(
                    "chapter '{}' title must not be empty",
                    ch.id
                )));
            }
            if ch.rig.trim().is_empty() {
                return Err(StudioError::Validation(format!(
                    "chapter '{}' rig must not be empty",
                    ch.id
                )));
            }
        }

        let mut asset_ids = HashSet::new();
        for asset in &self.assets {
            if asset.id.trim().is_empty() {
                return Err(StudioError::Validation("asset.id must not be empty".into()));
            }
            if !asset_ids.insert(asset.id.as_str()) {
                return Err(StudioError::Validation(format!(
                    "duplicate asset id '{}'",
                    asset.id
                )));
            }
            if asset.source_path.trim().is_empty() {
                return Err(StudioError::Validation(format!(
                    "asset '{}' source_path must not be empty",
                    asset.id
                )));
            }
        }

        for ch in &self.chapters {
            for req in &ch.assets_required {
                if !asset_ids.contains(req.as_str()) {
                    return Err(StudioError::Validation(format!(
                        "chapter '{}' requires unknown asset '{}'",
                        ch.id, req
                    )));
                }
            }
        }

        Ok(())
    }

    pub fn load(path: &Path) -> StudioResult<Self> {
        let raw = fs::read_to_string(path)?;
        let parsed: Self = serde_json::from_str(&raw)?;
        parsed.validate()?;
        Ok(parsed)
    }

    pub fn save(&self, path: &Path) -> StudioResult<()> {
        self.validate()?;
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::write(path, serde_json::to_string_pretty(self)?)?;
        Ok(())
    }

    pub fn from_preset(project: &str, preset: &str) -> StudioResult<Self> {
        let name = if project.trim().is_empty() {
            "pctx-studio-project"
        } else {
            project.trim()
        };
        let shotlist = match preset.trim().to_ascii_lowercase().as_str() {
            "flagship" => Self {
                project: name.to_string(),
                tier: ProductionTier::Hybrid,
                archetype: "Dark-First Precision + Editorial".to_string(),
                chapters: vec![
                    Chapter {
                        id: "hero".to_string(),
                        title: "Hero Stage".to_string(),
                        mood: "atmospheric-dark".to_string(),
                        palette: vec!["#090A0B".into(), "#F4F3EE".into(), "#C8F135".into()],
                        background: "#090A0B".to_string(),
                        rig: "LayeredStageRig".to_string(),
                        camera_motion: "subtle-push-in".to_string(),
                        assets_required: vec!["hero-cutout".into()],
                        approved: false,
                    },
                    Chapter {
                        id: "engineering".to_string(),
                        title: "Engineering Depth".to_string(),
                        mood: "studio-light".to_string(),
                        palette: vec!["#F4F3EE".into(), "#141517".into(), "#C8F135".into()],
                        background: "#F4F3EE".to_string(),
                        rig: "DepthParallaxRig".to_string(),
                        camera_motion: "parallax-orbit-2.5d".to_string(),
                        assets_required: vec!["hero-cutout".into(), "hero-depth".into()],
                        approved: false,
                    },
                    Chapter {
                        id: "sequence".to_string(),
                        title: "Scroll Sequence".to_string(),
                        mood: "cinematic-dark".to_string(),
                        palette: vec!["#0B0C0E".into(), "#EAE8E1".into(), "#C8F135".into()],
                        background: "#0B0C0E".to_string(),
                        rig: "ScrollSequenceRig".to_string(),
                        camera_motion: "scrub-frame-sequence".to_string(),
                        assets_required: vec!["reveal-seq".into()],
                        approved: false,
                    },
                ],
                assets: vec![
                    AssetRecord {
                        id: "hero-cutout".to_string(),
                        kind: AssetKind::Cutout,
                        source_path: "assets/hero-keyframe.png".to_string(),
                        derived_paths: vec!["assets/hero-cutout.png".into()],
                        status: AssetStatus::Pending,
                    },
                    AssetRecord {
                        id: "hero-depth".to_string(),
                        kind: AssetKind::Depth,
                        source_path: "assets/hero-keyframe.png".to_string(),
                        derived_paths: vec!["assets/hero-depth.png".into()],
                        status: AssetStatus::Pending,
                    },
                    AssetRecord {
                        id: "reveal-seq".to_string(),
                        kind: AssetKind::Sequence,
                        source_path: "assets/reveal.mp4".to_string(),
                        derived_paths: vec!["assets/seq/manifest.json".into()],
                        status: AssetStatus::Pending,
                    },
                ],
            },
            "product-3d" => Self {
                project: name.to_string(),
                tier: ProductionTier::Tier3,
                archetype: "Industrial / Hardware Dark".to_string(),
                chapters: vec![
                    Chapter {
                        id: "showcase-3d".to_string(),
                        title: "Real GLB Showcase".to_string(),
                        mood: "studio-dark".to_string(),
                        palette: vec!["#000000".into(), "#1C1C1C".into(), "#FF6B00".into()],
                        background: "#000000".to_string(),
                        rig: "Studio3DRig".to_string(),
                        camera_motion: "spline-orbit".to_string(),
                        assets_required: vec!["product-glb".into()],
                        approved: false,
                    },
                    Chapter {
                        id: "transition".to_string(),
                        title: "Specs Reveal".to_string(),
                        mood: "high-contrast-light".to_string(),
                        palette: vec!["#F5F4F0".into(), "#111111".into(), "#FF6B00".into()],
                        background: "#F5F4F0".to_string(),
                        rig: "SceneTransitionRig".to_string(),
                        camera_motion: "sequential-clip-reveal".to_string(),
                        assets_required: vec![],
                        approved: false,
                    },
                ],
                assets: vec![AssetRecord {
                    id: "product-glb".to_string(),
                    kind: AssetKind::Glb,
                    source_path: "assets/product.glb".to_string(),
                    derived_paths: vec![],
                    status: AssetStatus::Pending,
                }],
            },
            "editorial" => Self {
                project: name.to_string(),
                tier: ProductionTier::Tier2,
                archetype: "Editorial & Scrollytelling".to_string(),
                chapters: vec![
                    Chapter {
                        id: "opening".to_string(),
                        title: "Opening Spread".to_string(),
                        mood: "editorial-paper".to_string(),
                        palette: vec!["#F4EDE0".into(), "#14213D".into(), "#E76F51".into()],
                        background: "#F4EDE0".to_string(),
                        rig: "LayeredStageRig".to_string(),
                        camera_motion: "counter-parallax".to_string(),
                        assets_required: vec!["editorial-keyframe".into()],
                        approved: false,
                    },
                    Chapter {
                        id: "narrative".to_string(),
                        title: "Chapter Cuts".to_string(),
                        mood: "deep-navy".to_string(),
                        palette: vec!["#14213D".into(), "#F4EDE0".into(), "#E76F51".into()],
                        background: "#14213D".to_string(),
                        rig: "SceneTransitionRig".to_string(),
                        camera_motion: "clip-path-wipe".to_string(),
                        assets_required: vec![],
                        approved: false,
                    },
                ],
                assets: vec![AssetRecord {
                    id: "editorial-keyframe".to_string(),
                    kind: AssetKind::Keyframe,
                    source_path: "assets/editorial-hero.png".to_string(),
                    derived_paths: vec![],
                    status: AssetStatus::Pending,
                }],
            },
            other => {
                return Err(StudioError::Validation(format!(
                    "unknown preset '{other}' (expected flagship, product-3d, or editorial)"
                )))
            }
        };
        shotlist.validate()?;
        Ok(shotlist)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SmoothScrollConfig {
    pub lerp: f64,
    pub duration: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ParallaxStrengths {
    pub bg: f64,
    pub midground: f64,
    pub foreground: f64,
    pub hud: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChapterOverride {
    pub id: String,
    pub start: f64,
    pub end: f64,
    #[serde(default)]
    pub palette_override: Option<Vec<String>>,
    pub parallax: ParallaxStrengths,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StudioConfig {
    pub smooth_scroll: SmoothScrollConfig,
    pub film_grain_opacity: f64,
    pub chapters: Vec<ChapterOverride>,
    pub reduced_motion_fallback: bool,
}

impl StudioConfig {
    pub fn validate(&self) -> StudioResult<()> {
        if !(0.0 < self.smooth_scroll.lerp && self.smooth_scroll.lerp <= 1.0) {
            return Err(StudioError::Validation(
                "smoothScroll.lerp must be in (0, 1]".into(),
            ));
        }
        if self.smooth_scroll.duration <= 0.0 || !self.smooth_scroll.duration.is_finite() {
            return Err(StudioError::Validation(
                "smoothScroll.duration must be > 0".into(),
            ));
        }
        if !(0.0..=0.15).contains(&self.film_grain_opacity) {
            return Err(StudioError::Validation(
                "filmGrainOpacity must be in [0.0, 0.15]".into(),
            ));
        }
        for ch in &self.chapters {
            if ch.id.trim().is_empty() {
                return Err(StudioError::Validation(
                    "studio.config chapter.id must not be empty".into(),
                ));
            }
            if !(0.0..=1.0).contains(&ch.start) || !(0.0..=1.0).contains(&ch.end) {
                return Err(StudioError::Validation(format!(
                    "chapter '{}' start/end must be in [0.0, 1.0]",
                    ch.id
                )));
            }
            if ch.start >= ch.end {
                return Err(StudioError::Validation(format!(
                    "chapter '{}' start ({}) must be < end ({})",
                    ch.id, ch.start, ch.end
                )));
            }
        }
        Ok(())
    }

    pub fn from_shotlist(shotlist: &Shotlist) -> StudioResult<Self> {
        let count = shotlist.chapters.len().max(1);
        let step = 1.0 / count as f64;
        let chapters = shotlist
            .chapters
            .iter()
            .enumerate()
            .map(|(i, ch)| ChapterOverride {
                id: ch.id.clone(),
                start: (i as f64 * step * 1000.0).round() / 1000.0,
                end: if i + 1 == count {
                    1.0
                } else {
                    (((i + 1) as f64 * step) * 1000.0).round() / 1000.0
                },
                palette_override: None,
                parallax: ParallaxStrengths {
                    bg: -0.18,
                    midground: 0.08,
                    foreground: 0.18,
                    hud: 0.0,
                },
            })
            .collect();
        let cfg = Self {
            smooth_scroll: SmoothScrollConfig {
                lerp: 0.1,
                duration: 1.1,
            },
            film_grain_opacity: 0.03,
            chapters,
            reduced_motion_fallback: true,
        };
        cfg.validate()?;
        Ok(cfg)
    }

    pub fn load(path: &Path) -> StudioResult<Self> {
        let raw = fs::read_to_string(path)?;
        let parsed: Self = serde_json::from_str(&raw)?;
        parsed.validate()?;
        Ok(parsed)
    }

    pub fn save(&self, path: &Path) -> StudioResult<()> {
        self.validate()?;
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::write(path, serde_json::to_string_pretty(self)?)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn presets_produce_valid_shotlist_and_studio_config() {
        for preset in ["flagship", "product-3d", "editorial"] {
            let sl = Shotlist::from_preset("VoltGrid", preset).expect("valid preset");
            sl.validate().expect("shotlist validates");
            let cfg = StudioConfig::from_shotlist(&sl).expect("valid config");
            cfg.validate().expect("config validates");
            assert_eq!(cfg.chapters.len(), sl.chapters.len());
            assert_eq!(cfg.chapters.last().unwrap().end, 1.0);
        }
    }

    #[test]
    fn invalid_shotlist_and_config_are_rejected() {
        let mut sl = Shotlist::from_preset("Demo", "flagship").unwrap();
        sl.chapters[0].assets_required.push("ghost-asset".into());
        assert!(sl.validate().is_err());

        let mut cfg =
            StudioConfig::from_shotlist(&Shotlist::from_preset("Demo", "editorial").unwrap())
                .unwrap();
        cfg.film_grain_opacity = 0.9;
        assert!(cfg.validate().is_err());

        cfg.film_grain_opacity = 0.03;
        cfg.chapters[0].start = 0.7;
        cfg.chapters[0].end = 0.3;
        assert!(cfg.validate().is_err());
    }
}
