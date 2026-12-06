//! A lightweight Angular template scanner.
//!
//! This is not a full Angular template parser. It extracts exactly what the
//! analysis needs:
//!   * every element with its attributes, classified by binding kind
//!     (static, `[prop]`, `(event)`, `[(twoWay)]`), so we can run selector
//!     matching and find which inputs/outputs are bound;
//!   * structural directives (`*ngFor="let x of xs"`) expanded into a
//!     synthetic `<ng-template>` element with the derived input names
//!     (`ngFor`, `ngForOf`, ...), like the Angular compiler does;
//!   * pipe names used in interpolations, bindings, and control-flow blocks.

use crate::selector::MatchTarget;
use std::collections::HashSet;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BindingKind {
    /// `foo="bar"` — still sets an input named `foo` on a matched directive.
    Static,
    /// `[foo]="expr"`, `bind-foo`, or `foo="{{ interpolation }}"`.
    Property,
    /// `(foo)="handler()"`, `on-foo`.
    Event,
    /// `[(foo)]="value"`, `bindon-foo`.
    TwoWay,
}

#[derive(Debug, Clone)]
pub struct Attr {
    pub kind: BindingKind,
    pub name: String,
    pub value: String,
}

#[derive(Debug, Clone, Default)]
pub struct Element {
    pub tag: String,
    pub attrs: Vec<Attr>,
    pub classes: Vec<String>,
}

impl Element {
    /// Does this element bind the given public input name?
    pub fn binds_input(&self, name: &str) -> bool {
        self.attrs.iter().any(|a| {
            a.name == name
                && matches!(
                    a.kind,
                    BindingKind::Static | BindingKind::Property | BindingKind::TwoWay
                )
        })
    }

    /// Does this element listen to the given public output name?
    pub fn binds_output(&self, name: &str) -> bool {
        self.attrs.iter().any(|a| match a.kind {
            BindingKind::Event => a.name == name,
            BindingKind::TwoWay => name.strip_suffix("Change") == Some(a.name.as_str()),
            _ => false,
        })
    }
}

impl MatchTarget for Element {
    fn tag(&self) -> &str {
        &self.tag
    }
    fn has_class(&self, class: &str) -> bool {
        self.classes.iter().any(|c| c == class)
    }
    fn attr_value(&self, name: &str) -> Option<&str> {
        self.attrs.iter().find_map(|a| {
            if !a.name.eq_ignore_ascii_case(name) {
                return None;
            }
            match a.kind {
                BindingKind::Static => Some(a.value.as_str()),
                BindingKind::Property | BindingKind::TwoWay => Some(""),
                BindingKind::Event => None,
            }
        })
    }
}

#[derive(Debug, Default)]
pub struct TemplateFacts {
    pub elements: Vec<Element>,
    pub pipes: HashSet<String>,
}

pub fn scan(src: &str) -> TemplateFacts {
    let mut facts = TemplateFacts::default();
    let mut expressions: Vec<String> = Vec::new();
    let b = src.as_bytes();
    let mut i = 0;

    while i < b.len() {
        if starts_at(b, i, b"{{") {
            let end = find_from(b, i + 2, b"}}").unwrap_or(b.len());
            expressions.push(src[i + 2..end].to_string());
            i = (end + 2).min(b.len());
        } else if starts_at(b, i, b"<!--") {
            i = find_from(b, i + 4, b"-->")
                .map(|e| e + 3)
                .unwrap_or(b.len());
        } else if b[i] == b'<' && i + 1 < b.len() && b[i + 1] == b'/' {
            i = find_byte(b, i, b'>').map(|e| e + 1).unwrap_or(b.len());
        } else if b[i] == b'<' && i + 1 < b.len() && b[i + 1].is_ascii_alphabetic() {
            i = parse_tag(src, i, &mut facts, &mut expressions);
        } else if b[i] == b'@' && i + 1 < b.len() && b[i + 1].is_ascii_alphabetic() {
            i = parse_block(src, i, &mut expressions);
        } else {
            i += 1;
        }
    }

    for e in &expressions {
        collect_pipes(e, &mut facts.pipes);
    }
    facts
}

fn starts_at(b: &[u8], i: usize, pat: &[u8]) -> bool {
    b.len() >= i + pat.len() && &b[i..i + pat.len()] == pat
}

fn find_from(b: &[u8], from: usize, pat: &[u8]) -> Option<usize> {
    if from >= b.len() {
        return None;
    }
    b[from..]
        .windows(pat.len())
        .position(|w| w == pat)
        .map(|p| p + from)
}

fn find_byte(b: &[u8], from: usize, c: u8) -> Option<usize> {
    b[from..].iter().position(|&x| x == c).map(|p| p + from)
}

/// `@if (cond | async; as x) {`, `@for (...)`, `@let x = expr;`
fn parse_block(src: &str, start: usize, expressions: &mut Vec<String>) -> usize {
    let b = src.as_bytes();
    let mut i = start + 1;
    while i < b.len() && (b[i].is_ascii_alphanumeric() || b[i] == b'_') {
        i += 1;
    }
    let word = &src[start + 1..i];
    if word == "let" {
        let end = find_top_level(b, i, b';').unwrap_or(b.len());
        if let Some(eq) = src[i..end].find('=') {
            expressions.push(src[i + eq + 1..end].to_string());
        }
        return end;
    }
    // Allow `@else if (`.
    let mut j = i;
    while j < b.len() && b[j].is_ascii_whitespace() {
        j += 1;
    }
    if starts_at(b, j, b"if") {
        j += 2;
        while j < b.len() && b[j].is_ascii_whitespace() {
            j += 1;
        }
    }
    if j < b.len() && b[j] == b'(' {
        let end = matching_paren(b, j).unwrap_or(b.len());
        expressions.push(src[j + 1..end.min(b.len())].to_string());
        return (end + 1).min(b.len());
    }
    i
}

/// Finds `c` at nesting depth 0, skipping string literals.
fn find_top_level(b: &[u8], from: usize, c: u8) -> Option<usize> {
    let mut depth = 0i32;
    let mut i = from;
    while i < b.len() {
        match b[i] {
            q @ (b'\'' | b'"' | b'`') => {
                i += 1;
                while i < b.len() && b[i] != q {
                    if b[i] == b'\\' {
                        i += 1;
                    }
                    i += 1;
                }
            }
            b'(' | b'[' | b'{' => depth += 1,
            b')' | b']' | b'}' => depth -= 1,
            x if x == c && depth == 0 => return Some(i),
            _ => {}
        }
        i += 1;
    }
    None
}

fn matching_paren(b: &[u8], open: usize) -> Option<usize> {
    let mut depth = 0i32;
    let mut i = open;
    while i < b.len() {
        match b[i] {
            q @ (b'\'' | b'"' | b'`') => {
                i += 1;
                while i < b.len() && b[i] != q {
                    if b[i] == b'\\' {
                        i += 1;
                    }
                    i += 1;
                }
            }
            b'(' => depth += 1,
            b')' => {
                depth -= 1;
                if depth == 0 {
                    return Some(i);
                }
            }
            _ => {}
        }
        i += 1;
    }
    None
}

fn parse_tag(src: &str, start: usize, facts: &mut TemplateFacts, exprs: &mut Vec<String>) -> usize {
    let b = src.as_bytes();
    let mut i = start + 1;
    while i < b.len() && !b[i].is_ascii_whitespace() && b[i] != b'>' && b[i] != b'/' {
        i += 1;
    }
    let tag = src[start + 1..i].to_string();
    let mut raw_attrs: Vec<(String, Option<String>)> = Vec::new();

    loop {
        while i < b.len() && b[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= b.len() {
            break;
        }
        if b[i] == b'>' {
            i += 1;
            break;
        }
        if b[i] == b'/' {
            i += 1;
            continue;
        }
        // Attribute name. Brackets/parens may contain any chars except whitespace.
        let name_start = i;
        while i < b.len() && !b[i].is_ascii_whitespace() && b[i] != b'=' && b[i] != b'>' {
            if b[i] == b'/' && i + 1 < b.len() && b[i + 1] == b'>' {
                break;
            }
            i += 1;
        }
        let name = src[name_start..i].to_string();
        let mut j = i;
        while j < b.len() && b[j].is_ascii_whitespace() {
            j += 1;
        }
        let mut value = None;
        if j < b.len() && b[j] == b'=' {
            j += 1;
            while j < b.len() && b[j].is_ascii_whitespace() {
                j += 1;
            }
            if j < b.len() && (b[j] == b'"' || b[j] == b'\'') {
                let q = b[j];
                let end = find_byte(b, j + 1, q).unwrap_or(b.len());
                value = Some(src[j + 1..end].to_string());
                i = (end + 1).min(b.len());
            } else {
                let vs = j;
                while j < b.len() && !b[j].is_ascii_whitespace() && b[j] != b'>' {
                    j += 1;
                }
                value = Some(src[vs..j].to_string());
                i = j;
            }
        }
        if !name.is_empty() {
            raw_attrs.push((name, value));
        }
    }

    let lower = tag.to_ascii_lowercase();
    build_elements(tag, raw_attrs, facts, exprs);

    // Skip raw-text elements so `<` inside scripts/styles is not parsed as tags.
    if lower == "script" || lower == "style" {
        let close = format!("</{lower}");
        let hay = src[i..].to_ascii_lowercase();
        return hay.find(&close).map(|p| i + p).unwrap_or(b.len());
    }
    i
}

fn build_elements(
    tag: String,
    raw: Vec<(String, Option<String>)>,
    facts: &mut TemplateFacts,
    exprs: &mut Vec<String>,
) {
    let mut el = Element {
        tag,
        ..Default::default()
    };
    let mut structural: Option<Element> = None;

    for (name, value) in raw {
        let value_str = value.clone().unwrap_or_default();
        if let Some(n) = name.strip_prefix("[(").and_then(|n| n.strip_suffix(")]")) {
            exprs.push(value_str.clone());
            push(&mut el, BindingKind::TwoWay, n, value_str);
        } else if let Some(n) = name.strip_prefix("bindon-") {
            exprs.push(value_str.clone());
            push(&mut el, BindingKind::TwoWay, n, value_str);
        } else if let Some(n) = name.strip_prefix('[').and_then(|n| n.strip_suffix(']')) {
            exprs.push(value_str.clone());
            if is_special_property(n) {
                continue;
            }
            push(&mut el, BindingKind::Property, n, value_str);
        } else if let Some(n) = name.strip_prefix("bind-") {
            exprs.push(value_str.clone());
            push(&mut el, BindingKind::Property, n, value_str);
        } else if let Some(n) = name.strip_prefix('(').and_then(|n| n.strip_suffix(')')) {
            exprs.push(value_str.clone());
            if n.starts_with('@') {
                continue;
            }
            push(&mut el, BindingKind::Event, n, value_str);
        } else if let Some(n) = name.strip_prefix("on-") {
            exprs.push(value_str.clone());
            push(&mut el, BindingKind::Event, n, value_str);
        } else if let Some(n) = name.strip_prefix('*') {
            exprs.push(value_str.clone());
            structural = Some(structural_template(n, &value_str));
        } else if name.starts_with('#')
            || name.starts_with("ref-")
            || name.starts_with("let-")
            || name.starts_with('@')
            || name == "i18n"
            || name.starts_with("i18n-")
        {
            continue;
        } else if value_str.contains("{{") {
            // Attribute interpolation becomes a property binding.
            collect_interpolations(&value_str, exprs);
            push(&mut el, BindingKind::Property, &name, value_str);
        } else {
            if name.eq_ignore_ascii_case("class") {
                el.classes
                    .extend(value_str.split_whitespace().map(str::to_string));
            }
            push(&mut el, BindingKind::Static, &name, value_str);
        }
    }

    if let Some(s) = structural {
        facts.elements.push(s);
    }
    facts.elements.push(el);
}

fn push(el: &mut Element, kind: BindingKind, name: &str, value: String) {
    el.attrs.push(Attr {
        kind,
        name: name.to_string(),
        value,
    });
}

fn is_special_property(n: &str) -> bool {
    n.starts_with("attr.")
        || n.starts_with("class.")
        || n.starts_with("style.")
        || n.starts_with('@')
        || n == "class"
        || n == "style"
}

fn collect_interpolations(s: &str, exprs: &mut Vec<String>) {
    let mut rest = s;
    while let Some(start) = rest.find("{{") {
        let after = &rest[start + 2..];
        match after.find("}}") {
            Some(end) => {
                exprs.push(after[..end].to_string());
                rest = &after[end + 2..];
            }
            None => break,
        }
    }
}

/// Expands `*dir="microsyntax"` into the synthetic `<ng-template>` element
/// Angular creates, with one binding per derived input name.
///
/// `*ngFor="let item of items; trackBy: byId"` → `ngFor`, `ngForOf`, `ngForTrackBy`.
/// `*ngIf="cond; else other"` → `ngIf`, `ngIfElse`.
pub fn structural_template(dir: &str, value: &str) -> Element {
    let mut el = Element {
        tag: "ng-template".into(),
        ..Default::default()
    };
    // The directive's own name is always present as an attribute for matching.
    push(&mut el, BindingKind::Property, dir, String::new());

    for (idx, seg) in split_microsyntax(value).iter().enumerate() {
        let mut seg = seg.trim();
        if seg.is_empty() {
            continue;
        }
        let mut is_first_expr = idx == 0;
        if let Some(rest) = seg.strip_prefix("let ") {
            // `let item`, `let i = index`, or `let item of items`.
            let rest = rest.trim_start();
            let after = rest[ident_len(rest)..].trim_start();
            if after.is_empty() || after.starts_with('=') {
                continue;
            }
            seg = after; // e.g. `of items`
            is_first_expr = false;
        }
        let key = &seg[..ident_len(seg)];
        let after_key = seg[key.len()..].trim_start();
        if is_first_expr && !after_key.starts_with(':') {
            // Leading expression binds to the directive input itself.
            continue;
        }
        if key.is_empty() || key == "as" {
            continue;
        }
        let name = format!("{dir}{}{}", key[..1].to_ascii_uppercase(), &key[1..]);
        push(&mut el, BindingKind::Property, &name, String::new());
    }
    el
}

fn ident_len(s: &str) -> usize {
    s.find(|c: char| !(c.is_alphanumeric() || c == '_' || c == '$'))
        .unwrap_or(s.len())
}

fn split_microsyntax(s: &str) -> Vec<String> {
    let b = s.as_bytes();
    let mut out = Vec::new();
    let mut start = 0;
    let mut depth = 0i32;
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            q @ (b'\'' | b'"' | b'`') => {
                i += 1;
                while i < b.len() && b[i] != q {
                    i += 1;
                }
            }
            b'(' | b'[' | b'{' => depth += 1,
            b')' | b']' | b'}' => depth -= 1,
            b';' | b',' if depth == 0 => {
                out.push(s[start..i].to_string());
                start = i + 1;
            }
            _ => {}
        }
        i += 1;
    }
    out.push(s[start..].to_string());
    out
}

/// Finds pipe names in an Angular expression: `value | date:'short'`.
pub fn collect_pipes(expr: &str, out: &mut HashSet<String>) {
    let b = expr.as_bytes();
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            q @ (b'\'' | b'"' | b'`') => {
                i += 1;
                while i < b.len() && b[i] != q {
                    if b[i] == b'\\' {
                        i += 1;
                    }
                    i += 1;
                }
                i += 1;
            }
            b'|' => {
                if i + 1 < b.len() && b[i + 1] == b'|' {
                    i += 2;
                    continue;
                }
                let mut j = i + 1;
                while j < b.len() && b[j].is_ascii_whitespace() {
                    j += 1;
                }
                let s = j;
                while j < b.len() && (b[j].is_ascii_alphanumeric() || b[j] == b'_' || b[j] == b'$')
                {
                    j += 1;
                }
                if j > s && !b[s].is_ascii_digit() {
                    out.insert(expr[s..j].to_string());
                }
                i = j.max(i + 1);
            }
            _ => i += 1,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(el: &Element) -> Vec<String> {
        el.attrs.iter().map(|a| a.name.clone()).collect()
    }

    #[test]
    fn classifies_bindings() {
        let t = scan(
            r#"<app-card [title]="t" (closed)="x()" [(value)]="v" size="lg" #ref [attr.aria-label]="l" class="a b"></app-card>"#,
        );
        let el = &t.elements[0];
        assert_eq!(el.tag, "app-card");
        assert!(el.binds_input("title"));
        assert!(el.binds_input("size"));
        assert!(el.binds_input("value"));
        assert!(el.binds_output("closed"));
        assert!(el.binds_output("valueChange"));
        assert!(!el.binds_input("aria-label"));
        assert!(!el.binds_input("ref"));
        assert_eq!(el.classes, vec!["a", "b"]);
    }

    #[test]
    fn expands_structural_directives() {
        let el = structural_template("ngFor", "let item of items; trackBy: byId; let i = index");
        assert_eq!(names(&el), vec!["ngFor", "ngForOf", "ngForTrackBy"]);

        let el = structural_template("ngIf", "user$ | async as user; else loading");
        assert_eq!(names(&el), vec!["ngIf", "ngIfElse"]);

        let el = structural_template("appPermission", "'admin'");
        assert_eq!(names(&el), vec!["appPermission"]);

        let t = scan(r#"<li *ngFor="let x of xs" class="row">{{ x }}</li>"#);
        assert_eq!(t.elements.len(), 2);
        assert_eq!(t.elements[0].tag, "ng-template");
        assert_eq!(t.elements[1].tag, "li");
    }

    #[test]
    fn finds_pipes_everywhere() {
        let t = scan(
            r#"
            <p title="{{ name | titlecase }}">{{ price | currency:'USD' }} {{ a || b }}</p>
            <div [x]="items$ | async"></div>
            @if (user$ | async; as user) { <span>{{ user.created | timeAgo }}</span> }
            @for (row of rows | sortBy:'name'; track row.id) { }
            @let total = cart | cartTotal;
            <span>{{ 'a|b' | translate }}</span>
            <script>if (a < b) {}</script>
            "#,
        );
        let mut p: Vec<_> = t.pipes.into_iter().collect();
        p.sort();
        assert_eq!(
            p,
            vec![
                "async",
                "cartTotal",
                "currency",
                "sortBy",
                "timeAgo",
                "titlecase",
                "translate"
            ]
        );
    }

    #[test]
    fn ignores_comments_and_closing_tags() {
        let t = scan("<!-- <app-old></app-old> --><div></div>");
        assert_eq!(t.elements.len(), 1);
        assert_eq!(t.elements[0].tag, "div");
    }
}
