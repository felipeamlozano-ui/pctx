use std::fs;
use std::process::Command;

use image::{DynamicImage, Rgba, RgbaImage};
use pctx_studio::pipeline::{cutout_rust_fallback, optimize};
use pctx_studio::rigs::{list_rigs, scaffold_project};
use pctx_studio::schema::{Shotlist, StudioConfig};

fn temp_dir(tag: &str) -> std::path::PathBuf {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("pctx_studio_{tag}_{nanos}"));
    fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn scaffold_writes_valid_contracts_and_all_rigs() {
    let dir = temp_dir("scaffold");
    let written = scaffold_project(&dir, "flagship").expect("scaffold flagship");
    assert_eq!(written.len(), 2 + list_rigs().len());

    let sl = Shotlist::load(&dir.join("shotlist.json")).expect("load shotlist");
    assert_eq!(sl.chapters.len(), 3);
    let cfg = StudioConfig::load(&dir.join("studio.config.json")).expect("load studio.config");
    assert_eq!(cfg.chapters.len(), 3);

    let rigs_dir = dir.join("studio").join("rigs");
    for rig in [
        "LayeredStageRig.js",
        "DepthParallaxRig.js",
        "ScrollSequenceRig.js",
        "SceneTransitionRig.js",
        "Studio3DRig.js",
        "director-bridge.js",
    ] {
        let p = rigs_dir.join(rig);
        assert!(p.is_file(), "missing rig file {rig}");
        if let Ok(out) = Command::new("node").arg("--check").arg(&p).output() {
            assert!(
                out.status.success(),
                "node --check failed for {rig}: {}",
                String::from_utf8_lossy(&out.stderr)
            );
        }
    }

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn cutout_rust_fallback_and_optimize_end_to_end() {
    let dir = temp_dir("media");
    let src = dir.join("keyframe.png");
    let mut img = RgbaImage::from_pixel(128, 128, Rgba([12, 13, 15, 255]));
    for y in 28..100 {
        for x in 40..88 {
            img.put_pixel(x, y, Rgba([240, 240, 232, 255]));
        }
    }
    DynamicImage::ImageRgba8(img).save(&src).unwrap();

    let out_png = dir.join("cutout.png");
    cutout_rust_fallback(&src, &out_png, 10.0, 26.0).expect("cutout fallback");
    let parsed = image::open(&out_png).expect("open cutout").to_rgba8();
    assert_eq!(parsed.get_pixel(0, 0)[3], 0);
    assert_eq!(
        parsed.get_pixel(parsed.width() / 2, parsed.height() / 2)[3],
        255
    );

    let opt_dir = dir.join("opt");
    let outs = optimize(&out_png, &opt_dir, |_, _| {}).expect("optimize webp");
    assert_eq!(outs.len(), 3);
    for p in outs {
        assert!(std::path::Path::new(&p).is_file());
    }

    let _ = fs::remove_dir_all(&dir);
}
