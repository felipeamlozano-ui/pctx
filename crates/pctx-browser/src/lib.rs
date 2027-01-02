pub mod cdp;
pub mod playbook;
pub mod pruner;
pub mod recipes;
pub mod runner;
pub mod visual_audit;

#[cfg(feature = "cdp-ws")]
pub use cdp::WsCdpTransport;
pub use cdp::{
    discover_cdp_version_url, discover_ws_debugger_url, parse_version_response, CdpConfig,
    CdpError, CdpTransport, CdpVersionInfo, MockCdpTransport, DEFAULT_CDP_URL,
};
pub use playbook::{HealedSelector, Playbook, PlaybookResult, PlaybookStep, SelectorTarget};
pub use pruner::{
    diff_delta, estimate_tokens, prune_ax_tree, AxNode, AxRole, PrunedElement, PrunedSnapshot,
    DEFAULT_MAX_TOKENS,
};
pub use recipes::{BrowserRecipe, RecipeError};
pub use runner::{PlaybookRunner, DEFAULT_MAX_RETRIES, DEFAULT_WAIT_TIMEOUT_MS};
#[cfg(feature = "cdp-ws")]
pub use visual_audit::run_visual_audit;
pub use visual_audit::{
    run_visual_audit_with_transport, AuditViewport, VisualAuditIssue, VisualAuditReport,
};
