//! End-to-end test: run the binary on a fixture workspace where every
//! scenario has a known correct answer.

use std::collections::BTreeSet;
use std::process::Command;

fn run(args: &[&str]) -> (serde_json::Value, i32) {
    let out = Command::new(env!("CARGO_BIN_EXE_ng-sweep"))
        .arg("tests/fixtures/workspace")
        .args(["--format", "json"])
        .args(args)
        .output()
        .expect("run ng-sweep");
    let json = serde_json::from_slice(&out.stdout).expect("valid json");
    (json, out.status.code().unwrap_or(-1))
}

fn findings(v: &serde_json::Value) -> BTreeSet<(String, String)> {
    v["findings"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| {
            (
                f["rule"].as_str().unwrap().to_string(),
                f["symbol"].as_str().unwrap().to_string(),
            )
        })
        .collect()
}

fn set(items: &[(&str, &str)]) -> BTreeSet<(String, String)> {
    items
        .iter()
        .map(|(a, b)| (a.to_string(), b.to_string()))
        .collect()
}

#[test]
fn reports_exactly_the_expected_findings() {
    let (v, code) = run(&[]);
    let expected = set(&[
        ("unused-component", "OldDashboardComponent"), // only in an imports array + a spec file
        ("unused-component", "TreeNodeComponent"),     // only renders itself
        ("unused-directive", "HighlightDirective"),
        ("unused-pipe", "LegacyCurrencyPipe"),
        ("unused-injectable", "AnalyticsService"), // provided, never injected
        ("unused-input", "UserCardComponent.size"),
        ("unused-input", "UserCardComponent.theme"), // aliased 'cardTheme'
        ("unused-input", "PermissionDirective.appPermissionElse"),
        ("unused-input", "BaseInputDirective.readonly"), // inherited, no subclass binds it
        ("unused-output", "UserCardComponent.hovered"),
        ("unused-output", "UserCardComponent.removed"),
    ]);
    assert_eq!(findings(&v), expected);
    assert_eq!(code, 1);
}

#[test]
fn include_public_api_checks_library_exports() {
    let (v, _) = run(&["--include-public-api"]);
    assert!(findings(&v).contains(&("unused-component".into(), "ButtonComponent".into())));
}

#[test]
fn rule_filter_and_exit_code() {
    let (v, code) = run(&["--rules", "unused-pipe", "--no-exit-code"]);
    assert_eq!(findings(&v), set(&[("unused-pipe", "LegacyCurrencyPipe")]));
    assert_eq!(code, 0);
}
