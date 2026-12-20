use crate::analyze::{Analysis, Rule};
use std::io::IsTerminal;
use std::path::Path;
use std::time::Duration;

pub fn text(a: &Analysis, root: &Path, elapsed: Duration) -> String {
    let color = std::io::stdout().is_terminal() && std::env::var_os("NO_COLOR").is_none();
    let paint = |code: &str, s: &str| {
        if color {
            format!("\x1b[{code}m{s}\x1b[0m")
        } else {
            s.to_string()
        }
    };
    let mut out = String::new();

    for rule in Rule::ALL {
        let items: Vec<_> = a.findings.iter().filter(|f| f.rule == rule).collect();
        if items.is_empty() {
            continue;
        }
        out.push_str(&paint(
            "1;33",
            &format!("{} ({})", rule.title(), items.len()),
        ));
        out.push('\n');
        let rows: Vec<(String, &str, &str)> = items
            .iter()
            .map(|f| {
                let rel = f.file.strip_prefix(root).unwrap_or(&f.file);
                (
                    format!("{}:{}", rel.display(), f.line),
                    f.symbol.as_str(),
                    f.message.as_str(),
                )
            })
            .collect();
        let w = rows.iter().map(|r| r.1.len()).max().unwrap_or(0);
        for (loc, sym, msg) in rows {
            out.push_str(&format!(
                "  {:<w$}  {}  {}\n",
                sym,
                paint("2", &loc),
                paint("2", msg)
            ));
        }
        out.push('\n');
    }

    let s = &a.stats;
    let summary = format!(
        "{} issue{} · {} TS files ({} test files skipped) · {} templates · {} elements · {} Angular classes · {:.2}s",
        a.findings.len(),
        if a.findings.len() == 1 { "" } else { "s" },
        s.ts_files,
        s.test_files_skipped,
        s.templates,
        s.elements,
        s.angular_classes,
        elapsed.as_secs_f64()
    );
    if a.findings.is_empty() {
        out.push_str(&paint(
            "32",
            &format!("✔ No unused Angular code found · {summary}"),
        ));
    } else {
        out.push_str(&paint("31", &format!("✖ {summary}")));
    }
    out.push('\n');
    if s.public_api_classes > 0 && !s.public_api_checked {
        out.push_str(&paint(
            "2",
            &format!(
                "  {} classes exported from library public APIs were skipped (use --include-public-api to check them)\n",
                s.public_api_classes
            ),
        ));
    }
    if s.members_skipped_external_interface > 0 {
        out.push_str(&paint(
            "2",
            &format!(
                "  {} inputs/outputs were not checked because their class implements an interface from outside the project\n",
                s.members_skipped_external_interface
            ),
        ));
    }
    if s.files_with_parse_errors > 0 {
        out.push_str(&paint(
            "2",
            &format!(
                "  warning: {} files had parse errors; results for them may be incomplete\n",
                s.files_with_parse_errors
            ),
        ));
    }
    out
}

pub fn json(a: &Analysis, root: &Path, elapsed: Duration) -> String {
    let findings: Vec<_> = a
        .findings
        .iter()
        .map(|f| {
            serde_json::json!({
                "rule": f.rule,
                "file": f.file.strip_prefix(root).unwrap_or(&f.file),
                "line": f.line,
                "symbol": f.symbol,
                "message": f.message,
            })
        })
        .collect();
    serde_json::to_string_pretty(&serde_json::json!({
        "findings": findings,
        "stats": a.stats,
        "elapsedMs": elapsed.as_millis(),
    }))
    .unwrap_or_default()
}
