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
        ("unused-component", "RetiredBannerComponent"), // only used in a `_spec.ts` file
        ("unused-directive", "HighlightDirective"),
        ("unused-pipe", "LegacyCurrencyPipe"),
        ("unused-injectable", "AnalyticsService"), // provided, never injected
        ("unused-input", "UserCardComponent.size"),
        ("unused-input", "UserCardComponent.theme"), // aliased 'cardTheme'
        ("unused-input", "PermissionDirective.appPermissionElse"),
        ("unused-input", "BaseInputDirective.readonly"), // inherited, no subclass binds it
        ("unused-input", "OptionDirective.label"),       // `disabled` is kept: project interface
        ("unused-input", "ActiveItemDirective.hint"),    // `disabled` is kept: known interface
        ("unused-output", "UserCardComponent.hovered"),
        ("unused-output", "UserCardComponent.removed"),
        ("unused-input", "StepComponent.locked"), // only set through a field that is not a query
        ("unused-ngmodule", "OrphanModule"),      // nothing imports it
        ("unused-ngmodule", "OrphanHelperModule"), // only imported by OrphanModule
        ("unused-ngmodule", "PingModule"),        // Ping and Pong only import each other
        ("unused-ngmodule", "PongModule"),
        ("unused-ngmodule", "TestOnlyModule"), // only used in a spec file
        ("unused-ngmodule", "DashboardWidgetsModule"), // only imported by an unused component
    ]);
    assert_eq!(findings(&v), expected);
    assert_eq!(code, 1);
    // `MenuItemDirective.value`: the class implements an interface from an unknown library.
    assert_eq!(v["stats"]["members_skipped_external_interface"], 1);
}

#[test]
fn include_public_api_checks_library_exports() {
    let (v, _) = run(&["--include-public-api"]);
    assert!(findings(&v).contains(&("unused-component".into(), "ButtonComponent".into())));
}

#[test]
fn public_api_follows_import_then_export() {
    // `import { BadgeComponent } from './badge/badge.component'; export { BadgeComponent };`
    let (v, _) = run(&[]);
    assert!(!findings(&v).contains(&("unused-component".into(), "BadgeComponent".into())));
    let (v, _) = run(&["--include-public-api"]);
    assert!(findings(&v).contains(&("unused-component".into(), "BadgeComponent".into())));
}

#[test]
fn test_pattern_marks_extra_files_as_tests() {
    let (v, _) = run(&["--test-pattern", "**/legacy/**"]);
    let f = findings(&v);
    assert!(!f.contains(&("unused-component".into(), "OldDashboardComponent".into())));
    assert!(!f.contains(&("unused-pipe".into(), "LegacyCurrencyPipe".into())));
    assert!(f.contains(&("unused-directive".into(), "HighlightDirective".into())));
}

#[test]
fn skipped_public_api_note_only_shown_when_classes_were_skipped() {
    let text = |args: &[&str]| {
        let out = Command::new(env!("CARGO_BIN_EXE_ng-sweep"))
            .arg("tests/fixtures/workspace")
            .args(args)
            .output()
            .expect("run ng-sweep");
        String::from_utf8(out.stdout).expect("utf-8 output")
    };
    let note = "public APIs were skipped";
    assert!(text(&[]).contains(note));
    assert!(!text(&["--include-public-api"]).contains(note));

    let (v, _) = run(&[]);
    assert_eq!(v["stats"]["public_api_checked"], false);
    let (v, _) = run(&["--include-public-api"]);
    assert_eq!(v["stats"]["public_api_checked"], true);
}

#[test]
fn rule_filter_and_exit_code() {
    let (v, code) = run(&["--rules", "unused-pipe", "--no-exit-code"]);
    assert_eq!(findings(&v), set(&[("unused-pipe", "LegacyCurrencyPipe")]));
    assert_eq!(code, 0);
}

fn why(symbol: &str) -> (String, i32) {
    let out = Command::new(env!("CARGO_BIN_EXE_ng-sweep"))
        .arg("tests/fixtures/workspace")
        .args(["--why", symbol])
        .output()
        .expect("run ng-sweep");
    (
        String::from_utf8_lossy(&out.stdout).into_owned(),
        out.status.code().unwrap_or(-1),
    )
}

#[test]
fn why_explains_members_kept_by_a_view_query() {
    let (text, code) = why("StepComponent");
    assert_eq!(code, 0);
    assert!(text.contains(
        "input active · line 8 · kept: some code reads or writes `.active` through a @ViewChild / viewChild() query of StepComponent"
    ));
    assert!(text.contains("input locked · line 11 · REPORTED"));
}

#[test]
fn why_explains_a_class_and_its_members() {
    let (text, code) = why("UserCardComponent");
    assert_eq!(code, 0);
    assert!(text.contains("verdict: not reported as unused"));
    assert!(text.contains("src/app/app.component.html · 1 element(s)"));
    assert!(text.contains("input user · line 7 · used: bound in 1 template(s)"));
    assert!(text.contains("input size · line 8 · REPORTED"));
    assert!(text.contains("input theme (alias 'cardTheme')"));
}

#[test]
fn why_shows_references_that_do_not_count() {
    let (text, _) = why("OldDashboardComponent");
    assert!(text.contains("verdict: REPORTED as unused-component"));
    assert!(text.contains("referenced from test files (does not count) (1):"));
    assert!(text.contains("old-dashboard.component.spec.ts"));
}

#[test]
fn why_member_filter_and_reasons() {
    let (text, _) = why("OptionDirective.disabled");
    assert!(text.contains("input disabled · line 12 · kept: required by an interface"));
    assert!(!text.contains("input label"));
    let (text, _) = why("MenuItemDirective.value");
    assert!(
        text.contains("not checked: the class implements an interface from outside the project")
    );
}

#[test]
fn why_unknown_class_is_an_error() {
    let (text, code) = why("DoesNotExist");
    assert_eq!(code, 2);
    assert!(text.is_empty());
}

#[test]
fn why_explains_ngmodule_verdicts() {
    let (text, _) = why("OrphanHelperModule");
    assert!(text.contains(
        "verdict: REPORTED as unused-ngmodule (only imported by unused classes: OrphanModule)"
    ));
    assert!(text.contains("OrphanModule · src/modules/misc.module.ts · unused, does not count"));
    let (text, _) = why("WidgetsModule");
    assert!(text.contains("verdict: not reported as unused"));
    assert!(text.contains("SharedModule · src/modules/shared.module.ts · used, so this counts"));
}
