use pctx_browser::{
    prune_ax_tree, AxNode, AxRole, BrowserRecipe, MockCdpTransport, Playbook, PlaybookRunner,
    PlaybookStep, SelectorTarget, DEFAULT_MAX_TOKENS,
};
use serde_json::json;

#[test]
fn complex_noisy_page_prunes_to_800_tokens_with_marks() {
    let mut nodes = vec![
        AxNode::heading(1, "Accounts Payable Dashboard"),
        AxNode::heading(2, "Pending Approvals"),
        AxNode::alert("2 invoices require immediate review"),
        AxNode::interactive(AxRole::Button, "Hidden Button", Some(999)).with_hidden(true),
    ];

    nodes.push(AxNode::generic(vec![AxNode::generic(vec![
        AxNode::interactive(AxRole::Textbox, "Vendor Filter", Some(10))
            .with_value("ACME")
            .with_fallbacks(Some("#vendor-filter"), Some("//input[@id='vendor-filter']")),
        AxNode::interactive(AxRole::Button, "Apply Filter", Some(11))
            .with_fallbacks(Some(".btn-apply"), Some("//button[@class='btn-apply']")),
    ])]));

    for i in 0..100 {
        nodes.push(AxNode::generic(vec![AxNode::interactive(
            AxRole::Link,
            format!("Ledger Item {i} - Monthly Enterprise SaaS Reconciliation"),
            Some(200 + i as u64),
        )]));
    }

    let snap = prune_ax_tree(
        &nodes,
        Some("https://erp.example.com/ap"),
        Some("AP Dashboard"),
        DEFAULT_MAX_TOKENS,
    );

    assert!(snap.approx_tokens <= DEFAULT_MAX_TOKENS);
    assert!(snap.truncated);
    assert!(snap.text.contains("#1|textbox|Vendor Filter|ACME"));
    assert!(snap.text.contains("#2|button|Apply Filter"));
    assert!(snap.text.contains("H1: Accounts Payable Dashboard"));
    assert!(snap.text.contains("H2: Pending Approvals"));
    assert!(snap
        .text
        .contains("ALERT: 2 invoices require immediate review"));
    assert!(!snap.text.contains("Hidden Button"));

    let el1 = snap.resolve_mark(1).expect("mark #1 present");
    assert_eq!(el1.backend_dom_node_id, Some(10));
    assert_eq!(el1.css_fallback.as_deref(), Some("#vendor-filter"));
    assert_eq!(
        el1.xpath_fallback.as_deref(),
        Some("//input[@id='vendor-filter']")
    );
}

#[test]
fn six_step_playbook_runs_in_one_call_with_compact_output() {
    let mut transport = MockCdpTransport::new()
        .with_url("about:blank")
        .with_title("Start")
        .with_ax_tree(vec![
            AxNode::heading(1, "Invoice Search"),
            AxNode::interactive(AxRole::Textbox, "Query", Some(1)),
            AxNode::interactive(AxRole::Combobox, "Status", Some(2)),
            AxNode::interactive(AxRole::Button, "Search", Some(3)),
        ]);

    // Simulate one transient failure on the Search click to verify retry logic.
    transport.fail_selector_times("role=button name=\"Search\"", 1);
    transport.set_table(
        "css=\"table.results\"",
        json!([
            {"id": "INV-1", "amount": 1200},
            {"id": "INV-2", "amount": 3400},
            {"id": "INV-3", "amount": 5600}
        ]),
    );

    let playbook = Playbook {
        name: "invoice_lookup".into(),
        description: Some("6-step invoice search flow".into()),
        url_pattern: Some("https://erp.example.com/*".into()),
        max_retries_per_step: Some(3),
        steps: vec![
            PlaybookStep::Navigate {
                url: "https://erp.example.com/invoices".into(),
            },
            PlaybookStep::WaitIdle {
                timeout_ms: Some(1500),
            },
            PlaybookStep::Fill {
                target: SelectorTarget::by_role_name("textbox", "Query"),
                value: "ACME".into(),
            },
            PlaybookStep::Select {
                target: SelectorTarget::by_role_name("combobox", "Status"),
                value: "open".into(),
            },
            PlaybookStep::Click {
                target: SelectorTarget::by_role_name("button", "Search"),
            },
            PlaybookStep::ExtractTable {
                target: SelectorTarget::by_css("table.results"),
                as_key: Some("invoices".into()),
                max_rows: Some(2),
            },
        ],
    };

    let runner = PlaybookRunner::default();
    let result = runner.execute(&mut transport, &playbook, DEFAULT_MAX_TOKENS);

    assert!(result.ok, "expected ok, got reason: {:?}", result.reason);
    assert_eq!(result.steps_run, 6);
    assert!(result.failed_step.is_none());
    assert!(result.reason.is_none());
    assert!(result.delta_snapshot.is_none());
    assert_eq!(
        result.extracted.get("invoices"),
        Some(&json!([
            {"id": "INV-1", "amount": 1200},
            {"id": "INV-2", "amount": 3400}
        ]))
    );
}

#[test]
fn failure_returns_failed_step_and_pruned_delta_snapshot() {
    let mut transport = MockCdpTransport::new()
        .with_url("https://erp.example.com/invoices")
        .with_title("Invoices")
        .with_ax_tree(vec![
            AxNode::interactive(AxRole::Textbox, "Email", Some(1)),
            AxNode::interactive(AxRole::Button, "Submit", Some(2)),
        ]);

    transport.fail_selector("role=button name=\"Confirm\"");
    transport.ax_tree_on_failure = Some(vec![
        AxNode::interactive(AxRole::Textbox, "Email", Some(1)).with_invalid(true),
        AxNode::interactive(AxRole::Button, "Submit", Some(2)),
        AxNode::alert("Invalid email format"),
    ]);

    let playbook = Playbook {
        name: "failing_flow".into(),
        description: None,
        url_pattern: None,
        max_retries_per_step: Some(2),
        steps: vec![
            PlaybookStep::Fill {
                target: SelectorTarget::by_role_name("textbox", "Email"),
                value: "bad-email".into(),
            },
            PlaybookStep::Click {
                target: SelectorTarget::by_role_name("button", "Confirm"),
            },
        ],
    };

    let runner = PlaybookRunner::default();
    let result = runner.execute(&mut transport, &playbook, 200);

    assert!(!result.ok);
    assert_eq!(result.steps_run, 1);
    assert_eq!(result.failed_step, Some(1));
    assert!(result
        .reason
        .as_deref()
        .is_some_and(|r| r.contains("Confirm")));
    let delta = result.delta_snapshot.expect("delta snapshot must exist");
    assert!(delta.contains("+ALERT: Invalid email format"));
    assert!(delta.contains("invalid: #1 Email"));
    assert!(pctx_browser::estimate_tokens(&delta) <= 200);
}

#[test]
fn auto_healing_recipe_promotes_working_fallback_selector() {
    let mut transport = MockCdpTransport::new()
        .with_url("https://erp.example.com/checkout")
        .with_title("Checkout");

    // Primary selector breaks after a UI rename, but data-testid fallback still works.
    transport.fail_selector("role=button name=\"Pay Now\"");

    let playbook = Playbook {
        name: "checkout_submit".into(),
        description: Some("Submit checkout order".into()),
        url_pattern: Some("https://erp.example.com/checkout".into()),
        max_retries_per_step: Some(2),
        steps: vec![PlaybookStep::Click {
            target: SelectorTarget {
                role: Some("button".into()),
                name: Some("Pay Now".into()),
                data_testid: Some("checkout-pay-btn".into()),
                css: Some(".pay-cta".into()),
                ..Default::default()
            },
        }],
    };

    let mut recipe = BrowserRecipe::from_playbook(&playbook).unwrap();
    let runner = PlaybookRunner::default();
    let result = runner.execute(&mut transport, &playbook, DEFAULT_MAX_TOKENS);

    assert!(result.ok);
    assert_eq!(result.healed_selectors.len(), 1);
    assert_eq!(
        result.healed_selectors[0].working_selector.summary(),
        "data-testid=\"checkout-pay-btn\""
    );

    let promoted = recipe
        .record_result(&result, "2026-12-30T12:20:00Z")
        .unwrap();
    assert_eq!(promoted, 1);
    assert_eq!(recipe.success_count, 1);
    assert_eq!(recipe.fail_count, 0);
    assert_eq!(recipe.last_used_at.as_deref(), Some("2026-12-30T12:20:00Z"));

    // Reloading the healed recipe puts data-testid first and keeps old primary as fallback.
    let healed_playbook = recipe.to_playbook().unwrap();
    match &healed_playbook.steps[0] {
        PlaybookStep::Click { target } => {
            assert_eq!(target.data_testid.as_deref(), Some("checkout-pay-btn"));
            assert!(target.role.is_none());
            assert_eq!(
                target.fallbacks[0].summary(),
                "role=button name=\"Pay Now\""
            );
        }
        other => panic!("expected Click step, got {other:?}"),
    }
}
