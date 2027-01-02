//! Native Visual Critic for `pctx-browser`.
//!
//! Runs deterministic visual audits over any `CdpTransport`:
//! - Viewport checks (`1440x900` desktop & `360x800` mobile by default)
//! - Horizontal overflow (`scrollWidth <= clientWidth`)
//! - Bounding-box overlap detection across `0%`, `25%`, `50%`, `75%`, `100%` scroll
//! - Negative/invalid `count-up` detection
//! - Console error capture + PNG screenshot export to `output_dir`

use std::fs;
use std::path::Path;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::cdp::{CdpConfig, CdpError, CdpTransport};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct AuditViewport {
    pub width: u32,
    pub height: u32,
    pub mobile: bool,
}

impl AuditViewport {
    pub fn defaults() -> Vec<Self> {
        vec![
            Self {
                width: 1440,
                height: 900,
                mobile: false,
            },
            Self {
                width: 360,
                height: 800,
                mobile: true,
            },
        ]
    }

    pub fn label(&self) -> String {
        if self.mobile {
            format!("mobile_{}x{}", self.width, self.height)
        } else {
            format!("desktop_{}x{}", self.width, self.height)
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VisualAuditIssue {
    pub viewport: String,
    pub scroll_pct: u8,
    pub kind: String,
    pub detail: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VisualAuditReport {
    pub passed: bool,
    pub target_url: String,
    pub issues: Vec<VisualAuditIssue>,
    pub captures: Vec<String>,
    pub metrics: Value,
}

const AUDIT_JS: &str = r#"(function() {
  const overflow = document.documentElement.scrollWidth > document.documentElement.clientWidth;
  const maxScroll = Math.max(0, document.documentElement.scrollHeight - window.innerHeight);
  const items = Array.from(document.querySelectorAll('h1, h2, p, button, a.cta, [data-countup]'));
  const visible = [];
  const negativeCountups = [];
  for (const el of items) {
    const cs = window.getComputedStyle(el);
    if (cs.display === 'none' || cs.visibility === 'hidden' || parseFloat(cs.opacity || '1') <= 0.05) continue;
    if (cs.position === 'fixed' || cs.position === 'sticky' || el.closest('header, nav, .modal[aria-hidden="true"]')) continue;
    const r = el.getBoundingClientRect();
    if (r.width < 12 || r.height < 12 || r.bottom < 0 || r.top > window.innerHeight) continue;
    visible.push({ tag: el.tagName, text: (el.innerText || '').trim().slice(0, 28), l: r.left, t: r.top, r: r.right, b: r.bottom });
    if (el.hasAttribute('data-countup') && /-\d{3,}/.test(el.innerText || '')) {
      negativeCountups.push((el.innerText || '').trim().slice(0, 32));
    }
  }
  const collisions = [];
  for (let i = 0; i < visible.length; i++) {
    for (let j = i + 1; j < visible.length; j++) {
      const a = visible[i], b = visible[j];
      if (a.tag === b.tag && a.text === b.text) continue;
      const ox = Math.min(a.r, b.r) - Math.max(a.l, b.l);
      const oy = Math.min(a.b, b.b) - Math.max(a.t, b.t);
      if (ox > 8 && oy > 8) {
        collisions.push(`${a.tag}:${a.text} x ${b.tag}:${b.text} (${Math.round(ox)}x${Math.round(oy)}px)`);
      }
    }
  }
  return { overflow, maxScroll, collisions, negativeCountups };
})()"#;

fn decode_base64_minimal(input: &str) -> Vec<u8> {
    let mut out = Vec::with_capacity(input.len() * 3 / 4);
    let mut buf = 0u32;
    let mut bits = 0u32;
    for b in input.bytes() {
        let val = match b {
            b'A'..=b'Z' => b - b'A',
            b'a'..=b'z' => b - b'a' + 26,
            b'0'..=b'9' => b - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            b'=' => break,
            _ => continue,
        };
        buf = (buf << 6) | (val as u32);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push(((buf >> bits) & 0xff) as u8);
        }
    }
    out
}

/// Run a visual audit using an already-connected `CdpTransport` (supports `MockCdpTransport`).
pub fn run_visual_audit_with_transport<T: CdpTransport>(
    transport: &mut T,
    target_url: &str,
    output_dir: &Path,
    viewports: &[AuditViewport],
) -> Result<VisualAuditReport, CdpError> {
    fs::create_dir_all(output_dir).map_err(|e| CdpError::ActionFailed(e.to_string()))?;
    transport.enable_console_capture()?;
    transport.navigate(target_url)?;
    transport.wait_idle(2000)?;

    let mut issues = Vec::new();
    let mut captures = Vec::new();
    let scroll_stops: [u8; 5] = [0, 25, 50, 75, 100];
    let mut overflow_count = 0usize;
    let mut collision_count = 0usize;
    let mut countup_anomalies = 0usize;

    for vp in viewports {
        let vp_label = vp.label();
        transport.set_viewport(vp.width, vp.height, vp.mobile)?;

        for pct in scroll_stops {
            let js = format!(
                "(function(){{ const max = Math.max(0, document.documentElement.scrollHeight - window.innerHeight); window.scrollTo(0, max * {}); return {AUDIT_JS}; }})()",
                (pct as f64) / 100.0
            );
            let res = transport.eval_json(&js)?;

            if res
                .get("overflow")
                .and_then(Value::as_bool)
                .unwrap_or(false)
            {
                overflow_count += 1;
                issues.push(VisualAuditIssue {
                    viewport: vp_label.clone(),
                    scroll_pct: pct,
                    kind: "horizontal_overflow".into(),
                    detail: "scrollWidth exceeds clientWidth".into(),
                });
            }

            if let Some(cols) = res.get("collisions").and_then(Value::as_array) {
                for c in cols {
                    if let Some(msg) = c.as_str() {
                        collision_count += 1;
                        issues.push(VisualAuditIssue {
                            viewport: vp_label.clone(),
                            scroll_pct: pct,
                            kind: "bbox_collision".into(),
                            detail: msg.to_string(),
                        });
                    }
                }
            }

            if let Some(negs) = res.get("negativeCountups").and_then(Value::as_array) {
                for n in negs {
                    if let Some(msg) = n.as_str() {
                        countup_anomalies += 1;
                        issues.push(VisualAuditIssue {
                            viewport: vp_label.clone(),
                            scroll_pct: pct,
                            kind: "negative_countup".into(),
                            detail: msg.to_string(),
                        });
                    }
                }
            }

            let png_b64 = transport.capture_screenshot_base64()?;
            if !png_b64.is_empty() {
                let path = output_dir.join(format!("{vp_label}_{pct:03}.png"));
                let bytes = decode_base64_minimal(&png_b64);
                fs::write(&path, bytes).map_err(|e| CdpError::ActionFailed(e.to_string()))?;
                captures.push(path.display().to_string());
            }
        }
    }

    let console_errors = transport.collect_console_errors()?;
    let console_error_count = console_errors.len();
    for err in console_errors {
        issues.push(VisualAuditIssue {
            viewport: "all".into(),
            scroll_pct: 0,
            kind: "console_error".into(),
            detail: err,
        });
    }

    Ok(VisualAuditReport {
        passed: issues.is_empty(),
        target_url: target_url.to_string(),
        issues,
        captures,
        metrics: json!({
            "viewports": viewports.len(),
            "scroll_stops": scroll_stops.len(),
            "overflow_count": overflow_count,
            "collision_count": collision_count,
            "countup_anomalies": countup_anomalies,
            "console_error_count": console_error_count,
        }),
    })
}

/// Connect to a live CDP endpoint and run the visual audit.
#[cfg(feature = "cdp-ws")]
pub fn run_visual_audit(
    cdp_url: &str,
    target_url: &str,
    output_dir: &Path,
    viewports: &[AuditViewport],
) -> Result<VisualAuditReport, CdpError> {
    let cfg = CdpConfig {
        cdp_url: cdp_url.to_string(),
        ..Default::default()
    };
    let ws_url = crate::cdp::discover_ws_debugger_url(&cfg.cdp_url)?;
    let mut transport = crate::cdp::WsCdpTransport::connect(&ws_url)?;
    run_visual_audit_with_transport(&mut transport, target_url, output_dir, viewports)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cdp::MockCdpTransport;

    #[test]
    fn visual_audit_passes_cleanly_with_mock_transport() {
        let mut mock = MockCdpTransport::new();
        let dir = std::env::temp_dir().join(format!(
            "pctx_visual_audit_{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let report = run_visual_audit_with_transport(
            &mut mock,
            "http://127.0.0.1:4200/studio-preview/index.html",
            &dir,
            &AuditViewport::defaults(),
        )
        .expect("audit runs");
        assert!(report.passed);
        assert!(report.issues.is_empty());
        assert_eq!(report.metrics["viewports"], 2);
        assert_eq!(report.metrics["scroll_stops"], 5);
        let _ = fs::remove_dir_all(&dir);
    }
}
