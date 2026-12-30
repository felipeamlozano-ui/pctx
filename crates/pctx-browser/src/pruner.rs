use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::fmt::Write as _;

/// Default token budget for serialized accessibility snapshots.
pub const DEFAULT_MAX_TOKENS: usize = 800;

/// Conservative token estimator (~4 UTF-8 bytes per token).
#[inline]
pub fn estimate_tokens(text: &str) -> usize {
    if text.is_empty() {
        return 0;
    }
    text.len().div_ceil(4)
}

/// Canonical accessibility role categories used by the pruner.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AxRole {
    // Interactive roles (assigned ephemeral #N marks)
    Button,
    Link,
    Textbox,
    Combobox,
    Checkbox,
    Menuitem,
    // Semantic / structural roles
    Heading,
    Alert,
    Status,
    Form,
    Table,
    Row,
    Cell,
    List,
    Listitem,
    Text,
    // Decorative / wrapper roles stripped during step 1
    Generic,
    Presentation,
    None,
    Ignored,
    Other(String),
}

impl AxRole {
    /// Returns true if this role receives an ephemeral `#N` Set-of-Marks ID.
    pub fn is_interactive(&self) -> bool {
        matches!(
            self,
            AxRole::Button
                | AxRole::Link
                | AxRole::Textbox
                | AxRole::Combobox
                | AxRole::Checkbox
                | AxRole::Menuitem
        )
    }

    /// Returns true if this role is purely decorative or ignored.
    pub fn is_decorative(&self) -> bool {
        matches!(self, AxRole::Presentation | AxRole::None | AxRole::Ignored)
    }

    /// Returns a compact lowercase label for serialization.
    pub fn as_str(&self) -> &str {
        match self {
            AxRole::Button => "button",
            AxRole::Link => "link",
            AxRole::Textbox => "textbox",
            AxRole::Combobox => "combobox",
            AxRole::Checkbox => "checkbox",
            AxRole::Menuitem => "menuitem",
            AxRole::Heading => "heading",
            AxRole::Alert => "alert",
            AxRole::Status => "status",
            AxRole::Form => "form",
            AxRole::Table => "table",
            AxRole::Row => "row",
            AxRole::Cell => "cell",
            AxRole::List => "list",
            AxRole::Listitem => "listitem",
            AxRole::Text => "text",
            AxRole::Generic => "generic",
            AxRole::Presentation => "presentation",
            AxRole::None => "none",
            AxRole::Ignored => "ignored",
            AxRole::Other(s) => s.as_str(),
        }
    }
}

/// Raw accessibility tree node (CDP AXTree subset).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AxNode {
    pub role: AxRole,
    #[serde(default)]
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value: Option<String>,
    /// Heading level (1..=6) when `role == AxRole::Heading`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub level: Option<u8>,
    #[serde(default)]
    pub hidden: bool,
    #[serde(default)]
    pub ignored: bool,
    #[serde(default)]
    pub aria_hidden: bool,
    #[serde(default)]
    pub aria_invalid: bool,
    #[serde(default)]
    pub disabled: bool,
    #[serde(default)]
    pub checked: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub backend_dom_node_id: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub css_fallback: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub xpath_fallback: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub children: Vec<AxNode>,
}

impl AxNode {
    pub fn interactive(
        role: AxRole,
        name: impl Into<String>,
        backend_dom_node_id: Option<u64>,
    ) -> Self {
        Self {
            role,
            name: name.into(),
            value: None,
            level: None,
            hidden: false,
            ignored: false,
            aria_hidden: false,
            aria_invalid: false,
            disabled: false,
            checked: None,
            backend_dom_node_id,
            css_fallback: None,
            xpath_fallback: None,
            children: Vec::new(),
        }
    }

    pub fn heading(level: u8, name: impl Into<String>) -> Self {
        Self {
            role: AxRole::Heading,
            name: name.into(),
            value: None,
            level: Some(level),
            hidden: false,
            ignored: false,
            aria_hidden: false,
            aria_invalid: false,
            disabled: false,
            checked: None,
            backend_dom_node_id: None,
            css_fallback: None,
            xpath_fallback: None,
            children: Vec::new(),
        }
    }

    pub fn alert(message: impl Into<String>) -> Self {
        Self {
            role: AxRole::Alert,
            name: message.into(),
            value: None,
            level: None,
            hidden: false,
            ignored: false,
            aria_hidden: false,
            aria_invalid: false,
            disabled: false,
            checked: None,
            backend_dom_node_id: None,
            css_fallback: None,
            xpath_fallback: None,
            children: Vec::new(),
        }
    }

    pub fn generic(children: Vec<AxNode>) -> Self {
        Self {
            role: AxRole::Generic,
            name: String::new(),
            value: None,
            level: None,
            hidden: false,
            ignored: false,
            aria_hidden: false,
            aria_invalid: false,
            disabled: false,
            checked: None,
            backend_dom_node_id: None,
            css_fallback: None,
            xpath_fallback: None,
            children,
        }
    }

    pub fn with_value(mut self, value: impl Into<String>) -> Self {
        self.value = Some(value.into());
        self
    }

    pub fn with_fallbacks(
        mut self,
        css: Option<impl Into<String>>,
        xpath: Option<impl Into<String>>,
    ) -> Self {
        self.css_fallback = css.map(Into::into);
        self.xpath_fallback = xpath.map(Into::into);
        self
    }

    pub fn with_invalid(mut self, invalid: bool) -> Self {
        self.aria_invalid = invalid;
        self
    }

    pub fn with_hidden(mut self, hidden: bool) -> Self {
        self.hidden = hidden;
        self
    }

    pub fn with_aria_hidden(mut self, aria_hidden: bool) -> Self {
        self.aria_hidden = aria_hidden;
        self
    }

    pub fn with_checked(mut self, checked: bool) -> Self {
        self.checked = Some(checked);
        self
    }
}

/// Interactive element marked with an ephemeral `#N` Set-of-Marks ID.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PrunedElement {
    /// Sequential 1-based ephemeral mark ID (displayed as `#1`, `#2`, ...).
    pub mark_id: u32,
    pub role: AxRole,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value: Option<String>,
    #[serde(default)]
    pub invalid: bool,
    #[serde(default)]
    pub disabled: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub checked: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub backend_dom_node_id: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub css_fallback: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub xpath_fallback: Option<String>,
}

/// Compact, token-bounded textual Set-of-Marks snapshot of an AXTree.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PrunedSnapshot {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    pub elements: Vec<PrunedElement>,
    pub headings: Vec<(u8, String)>,
    pub alerts: Vec<String>,
    /// Compact tabular text representation strictly within `max_tokens`.
    pub text: String,
    pub approx_tokens: usize,
    pub truncated: bool,
    pub omitted_count: usize,
}

impl PrunedSnapshot {
    /// Resolve an ephemeral `#N` mark ID back to its DOM/fallback metadata.
    pub fn resolve_mark(&self, mark_id: u32) -> Option<&PrunedElement> {
        self.elements.iter().find(|el| el.mark_id == mark_id)
    }
}

fn clean_inline(s: &str, max_chars: usize) -> String {
    let collapsed = s.split_whitespace().collect::<Vec<_>>().join(" ");
    if collapsed.chars().count() <= max_chars {
        collapsed
    } else {
        let mut out: String = collapsed
            .chars()
            .take(max_chars.saturating_sub(1))
            .collect();
        out.push('…');
        out
    }
}

fn is_empty_wrapper(node: &AxNode) -> bool {
    let has_text =
        !node.name.trim().is_empty() || node.value.as_deref().is_some_and(|v| !v.trim().is_empty());
    matches!(node.role, AxRole::Generic) && !has_text && !node.aria_invalid
}

/// Deterministic 4-step Set-of-Marks textual AXTree pruner:
/// 1. Strip invisible (`hidden`/`ignored`/`aria-hidden`), decorative (`presentation`/`none`),
///    and generic empty wrappers (while keeping meaningful descendants).
/// 2. Assign sequential `#1`, `#2`, ... ephemeral mark IDs only to interactive roles
///    (`button`, `link`, `textbox`, `combobox`, `checkbox`, `menuitem`), preserving
///    `(backend_dom_node_id, css_fallback, xpath_fallback)`.
/// 3. Keep semantic headings (`h1`-`h3`), alerts (`role="alert"`, `aria-invalid="true"`),
///    and form values.
/// 4. Serialize compact tabular output enforcing `max_tokens`.
pub fn prune_ax_tree(
    nodes: &[AxNode],
    url: Option<&str>,
    title: Option<&str>,
    max_tokens: usize,
) -> PrunedSnapshot {
    let budget = max_tokens.max(16);
    let max_bytes = budget.saturating_mul(4);

    let mut elements = Vec::new();
    let mut headings = Vec::new();
    let mut alerts = Vec::new();
    let mut next_mark: u32 = 1;

    // Steps 1, 2, 3 via deterministic depth-first traversal.
    fn walk(
        node: &AxNode,
        elements: &mut Vec<PrunedElement>,
        headings: &mut Vec<(u8, String)>,
        alerts: &mut Vec<String>,
        next_mark: &mut u32,
    ) {
        // Step 1: strip invisible and decorative subtrees immediately.
        if node.hidden || node.ignored || node.aria_hidden || node.role.is_decorative() {
            return;
        }

        // Step 1: flatten generic empty wrappers (do not emit self, still walk children).
        if is_empty_wrapper(node) {
            for child in &node.children {
                walk(child, elements, headings, alerts, next_mark);
            }
            return;
        }

        let name = clean_inline(&node.name, 80);
        let value = node
            .value
            .as_deref()
            .map(|v| clean_inline(v, 60))
            .filter(|v| !v.is_empty());

        // Step 2: interactive roles get sequential #1, #2, ... marks.
        if node.role.is_interactive() {
            let mark_id = *next_mark;
            *next_mark += 1;

            if node.aria_invalid {
                let label = if name.is_empty() {
                    format!("#{mark_id} ({})", node.role.as_str())
                } else {
                    format!("#{mark_id} {name}")
                };
                alerts.push(format!("invalid: {label}"));
            }

            elements.push(PrunedElement {
                mark_id,
                role: node.role.clone(),
                name,
                value,
                invalid: node.aria_invalid,
                disabled: node.disabled,
                checked: node.checked,
                backend_dom_node_id: node.backend_dom_node_id,
                css_fallback: node.css_fallback.clone(),
                xpath_fallback: node.xpath_fallback.clone(),
            });
        } else if node.role == AxRole::Heading {
            // Step 3: keep semantic headings h1..=h3.
            let level = node.level.unwrap_or(2);
            if (1..=3).contains(&level) && !name.is_empty() {
                headings.push((level, name));
            }
        } else if node.role == AxRole::Alert {
            // Step 3: keep alerts.
            let msg = if !name.is_empty() {
                name
            } else if let Some(v) = value {
                v
            } else {
                String::new()
            };
            if !msg.is_empty() {
                alerts.push(msg);
            }
        } else if node.aria_invalid {
            let msg = if !name.is_empty() {
                name
            } else if let Some(v) = value {
                v
            } else {
                node.role.as_str().to_string()
            };
            alerts.push(format!("invalid: {msg}"));
        }

        for child in &node.children {
            walk(child, elements, headings, alerts, next_mark);
        }
    }

    for node in nodes {
        walk(
            node,
            &mut elements,
            &mut headings,
            &mut alerts,
            &mut next_mark,
        );
    }

    // Step 4: serialize compact tabular output enforcing max_tokens.
    let mut lines: Vec<String> = Vec::new();
    if let Some(t) = title.map(|s| clean_inline(s, 64)).filter(|s| !s.is_empty()) {
        lines.push(format!("TITLE: {t}"));
    }
    if let Some(u) = url.map(|s| clean_inline(s, 80)).filter(|s| !s.is_empty()) {
        lines.push(format!("URL: {u}"));
    }
    for (lvl, h) in &headings {
        lines.push(format!("H{lvl}: {h}"));
    }
    for a in &alerts {
        lines.push(format!("ALERT: {a}"));
    }
    if !elements.is_empty() {
        lines.push("ID|ROLE|NAME|VAL|FLAGS".to_string());
        for el in &elements {
            let mut flags = Vec::new();
            if el.invalid {
                flags.push("invalid");
            }
            if el.disabled {
                flags.push("disabled");
            }
            if let Some(checked) = el.checked {
                flags.push(if checked { "checked" } else { "unchecked" });
            }
            let val = el.value.as_deref().unwrap_or("");
            let flag_str = flags.join(",");
            if flag_str.is_empty() && val.is_empty() {
                lines.push(format!("#{}|{}|{}", el.mark_id, el.role.as_str(), el.name));
            } else if flag_str.is_empty() {
                lines.push(format!(
                    "#{}|{}|{}|{}",
                    el.mark_id,
                    el.role.as_str(),
                    el.name,
                    val
                ));
            } else {
                lines.push(format!(
                    "#{}|{}|{}|{}|{}",
                    el.mark_id,
                    el.role.as_str(),
                    el.name,
                    val,
                    flag_str
                ));
            }
        }
    }

    let (text, truncated, omitted_count) = enforce_budget(&lines, max_bytes);
    let approx_tokens = estimate_tokens(&text);

    PrunedSnapshot {
        url: url.map(ToOwned::to_owned),
        title: title.map(ToOwned::to_owned),
        elements,
        headings,
        alerts,
        text,
        approx_tokens,
        truncated,
        omitted_count,
    }
}

/// Produce a compact delta snapshot comparing `before` and `after`, bounded by `max_tokens`.
pub fn diff_delta(before: &PrunedSnapshot, after: &PrunedSnapshot, max_tokens: usize) -> String {
    let budget = max_tokens.max(16);
    let max_bytes = budget.saturating_mul(4);

    let before_alerts: BTreeSet<&str> = before.alerts.iter().map(String::as_str).collect();
    let before_sigs: BTreeSet<String> = before
        .elements
        .iter()
        .map(|el| {
            format!(
                "{}|{}|{}|{}",
                el.role.as_str(),
                el.name,
                el.value.as_deref().unwrap_or(""),
                el.invalid
            )
        })
        .collect();

    let mut lines = Vec::new();
    if after.url != before.url {
        if let Some(u) = &after.url {
            lines.push(format!("URL: {}", clean_inline(u, 80)));
        }
    }
    for alert in &after.alerts {
        if !before_alerts.contains(alert.as_str()) {
            lines.push(format!("+ALERT: {alert}"));
        }
    }
    for el in &after.elements {
        let sig = format!(
            "{}|{}|{}|{}",
            el.role.as_str(),
            el.name,
            el.value.as_deref().unwrap_or(""),
            el.invalid
        );
        if !before_sigs.contains(&sig) {
            let val = el.value.as_deref().unwrap_or("");
            let inv = if el.invalid { "|invalid" } else { "" };
            lines.push(format!(
                "+#{}|{}|{}|{}{}",
                el.mark_id,
                el.role.as_str(),
                el.name,
                val,
                inv
            ));
        }
    }

    if lines.is_empty() {
        // Fallback to compact current snapshot if nothing structurally changed.
        return enforce_budget(
            &after
                .text
                .lines()
                .map(ToOwned::to_owned)
                .collect::<Vec<_>>(),
            max_bytes,
        )
        .0;
    }

    enforce_budget(&lines, max_bytes).0
}

fn enforce_budget(lines: &[String], max_bytes: usize) -> (String, bool, usize) {
    let mut full = String::new();
    for (i, line) in lines.iter().enumerate() {
        if i > 0 {
            full.push('\n');
        }
        full.push_str(line);
    }
    if full.len() <= max_bytes {
        return (full, false, 0);
    }

    let mut out = String::new();
    let mut included = 0usize;
    for (i, line) in lines.iter().enumerate() {
        let omitted = lines.len().saturating_sub(i);
        let footer = format!("\n...(+{omitted} omitted)");
        let sep = usize::from(i > 0);
        if out.len() + sep + line.len() + footer.len() > max_bytes {
            break;
        }
        if i > 0 {
            out.push('\n');
        }
        out.push_str(line);
        included += 1;
    }

    let omitted = lines.len().saturating_sub(included);
    if included > 0 && omitted > 0 {
        let _ = write!(out, "\n...(+{omitted} omitted)");
    } else if included == 0 && !lines.is_empty() {
        // Hard cap first line cleanly on a UTF-8 char boundary.
        let marker = format!("...(+{omitted} omitted)");
        let allow = max_bytes.saturating_sub(marker.len());
        let mut cut = 0;
        for ch in lines[0].chars() {
            if cut + ch.len_utf8() > allow {
                break;
            }
            cut += ch.len_utf8();
        }
        out.push_str(&lines[0][..cut]);
        if out.len() + marker.len() <= max_bytes {
            out.push_str(&marker);
        }
    }

    (out, true, omitted)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn noisy_enterprise_tree() -> Vec<AxNode> {
        let mut children = Vec::new();
        // Hidden and decorative noise
        children.push(
            AxNode::interactive(AxRole::Button, "Hidden Spy Button", Some(1)).with_hidden(true),
        );
        children.push(
            AxNode::interactive(AxRole::Link, "Aria Hidden Link", Some(2)).with_aria_hidden(true),
        );
        children.push(AxNode {
            role: AxRole::Presentation,
            name: "decorative icon".into(),
            value: None,
            level: None,
            hidden: false,
            ignored: false,
            aria_hidden: false,
            aria_invalid: false,
            disabled: false,
            checked: None,
            backend_dom_node_id: None,
            css_fallback: None,
            xpath_fallback: None,
            children: vec![AxNode::interactive(
                AxRole::Button,
                "Ignored Child",
                Some(3),
            )],
        });

        // Meaningful heading + alert
        children.push(AxNode::heading(1, "Invoice Approval Portal"));
        children.push(AxNode::heading(4, "Low Priority Subheading Dropped"));
        children.push(AxNode::alert("Session expires in 5 minutes"));

        // Deep generic empty wrappers around real interactive controls
        children.push(AxNode::generic(vec![AxNode::generic(vec![
            AxNode::interactive(AxRole::Textbox, "Search Invoice", Some(101))
                .with_value("INV-2026-009")
                .with_fallbacks(Some("#search"), Some("//input[@id='search']")),
            AxNode::interactive(AxRole::Combobox, "Status", Some(102))
                .with_value("Pending")
                .with_invalid(true)
                .with_fallbacks(
                    Some("select[name=status]"),
                    Some("//select[@name='status']"),
                ),
            AxNode::interactive(AxRole::Checkbox, "Select All", Some(103)).with_checked(true),
            AxNode::interactive(AxRole::Button, "Approve Selected", Some(104))
                .with_fallbacks(Some(".btn-approve"), Some("//button[text()='Approve']")),
        ])]));

        // Add lots of noisy table/link items to blow past 800 tokens if untruncated
        for i in 0..120 {
            children.push(AxNode::generic(vec![AxNode::interactive(
                AxRole::Link,
                format!("Open Enterprise Ledger Row Number {i} With Extra Description"),
                Some(1000 + i as u64),
            )]));
        }

        children
    }

    #[test]
    fn prunes_noisy_page_within_800_tokens_with_sequential_marks() {
        let tree = noisy_enterprise_tree();
        let snap = prune_ax_tree(
            &tree,
            Some("https://erp.example.com/invoices"),
            Some("Invoices"),
            DEFAULT_MAX_TOKENS,
        );

        assert!(
            snap.approx_tokens <= DEFAULT_MAX_TOKENS,
            "expected <= 800 tokens, got {}",
            snap.approx_tokens
        );
        assert!(snap.truncated);
        assert!(snap.omitted_count > 0);

        // Hidden/decorative elements must not be marked.
        assert!(!snap.text.contains("Hidden Spy Button"));
        assert!(!snap.text.contains("Aria Hidden Link"));
        assert!(!snap.text.contains("Ignored Child"));

        // Headings h1-h3 kept, h4 dropped.
        assert_eq!(snap.headings, vec![(1, "Invoice Approval Portal".into())]);
        assert!(snap.text.contains("H1: Invoice Approval Portal"));
        assert!(!snap.text.contains("Low Priority Subheading Dropped"));

        // Alerts + invalid field preserved.
        assert!(snap.alerts.iter().any(|a| a.contains("Session expires")));
        assert!(snap.alerts.iter().any(|a| a.contains("invalid: #2 Status")));

        // Sequential marks #1..#N preserving backend_dom_node_id & fallbacks.
        let m1 = snap.resolve_mark(1).expect("#1 missing");
        assert_eq!(m1.role, AxRole::Textbox);
        assert_eq!(m1.name, "Search Invoice");
        assert_eq!(m1.value.as_deref(), Some("INV-2026-009"));
        assert_eq!(m1.backend_dom_node_id, Some(101));
        assert_eq!(m1.css_fallback.as_deref(), Some("#search"));
        assert_eq!(m1.xpath_fallback.as_deref(), Some("//input[@id='search']"));

        let m2 = snap.resolve_mark(2).expect("#2 missing");
        assert_eq!(m2.role, AxRole::Combobox);
        assert!(m2.invalid);

        let m3 = snap.resolve_mark(3).expect("#3 missing");
        assert_eq!(m3.checked, Some(true));

        let m4 = snap.resolve_mark(4).expect("#4 missing");
        assert_eq!(m4.role, AxRole::Button);
        assert_eq!(m4.name, "Approve Selected");
    }

    #[test]
    fn diff_delta_reports_only_new_alerts_and_elements() {
        let before = prune_ax_tree(
            &[AxNode::interactive(AxRole::Button, "Submit", Some(1))],
            Some("https://app.test/form"),
            Some("Form"),
            DEFAULT_MAX_TOKENS,
        );
        let after = prune_ax_tree(
            &[
                AxNode::interactive(AxRole::Button, "Submit", Some(1)),
                AxNode::alert("Email is required"),
            ],
            Some("https://app.test/form"),
            Some("Form"),
            DEFAULT_MAX_TOKENS,
        );
        let delta = diff_delta(&before, &after, 200);
        assert!(delta.contains("+ALERT: Email is required"));
        assert!(!delta.contains("Submit"));
    }
}
