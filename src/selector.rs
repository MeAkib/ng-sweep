//! Angular-style CSS selector parsing and matching.
//!
//! Angular only supports a small subset of CSS for directive selectors:
//! element names, `.class`, `[attr]`, `[attr=value]`, `:not(...)` and
//! comma-separated lists. This mirrors `CssSelector` / `SelectorMatcher`
//! in `@angular/compiler`.

#[derive(Debug, Clone, Default, PartialEq)]
pub struct CompoundSelector {
    pub element: Option<String>,
    pub classes: Vec<String>,
    /// (name, optional value)
    pub attrs: Vec<(String, Option<String>)>,
    pub not: Vec<CompoundSelector>,
}

/// What a template element exposes to the selector matcher.
pub trait MatchTarget {
    fn tag(&self) -> &str;
    fn has_class(&self, class: &str) -> bool;
    /// Returns `Some(value)` if the attribute is present. Bound attributes
    /// (e.g. `[foo]`) are present with an empty value, as in Angular.
    fn attr_value(&self, name: &str) -> Option<&str>;
}

/// Parse a full selector (possibly a comma-separated list).
pub fn parse(selector: &str) -> Vec<CompoundSelector> {
    split_top_level(selector, ',')
        .into_iter()
        .map(|s| parse_compound(s.trim()))
        .filter(|c| *c != CompoundSelector::default())
        .collect()
}

fn split_top_level(s: &str, sep: char) -> Vec<&str> {
    let mut out = Vec::new();
    let (mut depth_paren, mut depth_brack) = (0i32, 0i32);
    let mut start = 0;
    for (i, ch) in s.char_indices() {
        match ch {
            '(' => depth_paren += 1,
            ')' => depth_paren -= 1,
            '[' => depth_brack += 1,
            ']' => depth_brack -= 1,
            c if c == sep && depth_paren == 0 && depth_brack == 0 => {
                out.push(&s[start..i]);
                start = i + 1;
            }
            _ => {}
        }
    }
    out.push(&s[start..]);
    out
}

fn is_name_char(c: char) -> bool {
    c.is_alphanumeric() || matches!(c, '-' | '_' | '$' | '@')
}

fn parse_compound(s: &str) -> CompoundSelector {
    let mut sel = CompoundSelector::default();
    let chars: Vec<char> = s.chars().collect();
    let mut i = 0;
    let read_name = |i: &mut usize| -> String {
        let start = *i;
        while *i < chars.len() && is_name_char(chars[*i]) {
            *i += 1;
        }
        chars[start..*i].iter().collect()
    };
    while i < chars.len() {
        let c = chars[i];
        if c.is_whitespace() {
            // Angular does not support descendant combinators; ignore spaces.
            i += 1;
        } else if c == '.' {
            i += 1;
            let n = read_name(&mut i);
            if !n.is_empty() {
                sel.classes.push(n);
            }
        } else if c == '[' {
            i += 1;
            let start = i;
            let mut depth = 1;
            while i < chars.len() {
                if chars[i] == '[' {
                    depth += 1;
                } else if chars[i] == ']' {
                    depth -= 1;
                    if depth == 0 {
                        break;
                    }
                }
                i += 1;
            }
            let inner: String = chars[start..i.min(chars.len())].iter().collect();
            i += 1; // skip ']'
            let (name, value) = match inner.split_once('=') {
                Some((n, v)) => {
                    let v = v.trim().trim_matches(|c| c == '"' || c == '\'').to_string();
                    (
                        n.trim()
                            .trim_end_matches(['~', '|', '^', '$', '*'])
                            .to_string(),
                        Some(v),
                    )
                }
                None => (inner.trim().to_string(), None),
            };
            if !name.is_empty() {
                sel.attrs.push((name, value));
            }
        } else if s[char_byte(&chars, i)..].starts_with(":not(") {
            i += 5;
            let start = i;
            let mut depth = 1;
            while i < chars.len() {
                if chars[i] == '(' {
                    depth += 1;
                } else if chars[i] == ')' {
                    depth -= 1;
                    if depth == 0 {
                        break;
                    }
                }
                i += 1;
            }
            let inner: String = chars[start..i.min(chars.len())].iter().collect();
            i += 1;
            for n in parse(&inner) {
                sel.not.push(n);
            }
        } else if c == ':' {
            // Unsupported pseudo selector: skip its name.
            i += 1;
            let _ = read_name(&mut i);
        } else if is_name_char(c) {
            let n = read_name(&mut i);
            if n == "*" || n.is_empty() {
                continue;
            }
            sel.element = Some(n.to_ascii_lowercase());
        } else {
            i += 1;
        }
    }
    sel
}

fn char_byte(chars: &[char], idx: usize) -> usize {
    chars[..idx].iter().map(|c| c.len_utf8()).sum()
}

impl CompoundSelector {
    pub fn matches<T: MatchTarget>(&self, el: &T) -> bool {
        if let Some(e) = &self.element
            && !el.tag().eq_ignore_ascii_case(e)
        {
            return false;
        }
        for c in &self.classes {
            if !el.has_class(c) {
                return false;
            }
        }
        for (name, value) in &self.attrs {
            match (el.attr_value(name), value) {
                (None, _) => return false,
                (Some(actual), Some(expected)) => {
                    if !actual.eq_ignore_ascii_case(expected) {
                        return false;
                    }
                }
                (Some(_), None) => {}
            }
        }
        !self.not.iter().any(|n| n.matches(el))
    }

    /// A key used to index selectors: element name, else first attribute,
    /// else first class. `None` means "always check" (e.g. only `:not()`).
    pub fn index_key(&self) -> Option<IndexKey> {
        if let Some(e) = &self.element {
            return Some(IndexKey::Element(e.clone()));
        }
        if let Some((a, _)) = self.attrs.first() {
            return Some(IndexKey::Attr(a.to_ascii_lowercase()));
        }
        self.classes.first().map(|c| IndexKey::Class(c.clone()))
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum IndexKey {
    Element(String),
    Attr(String),
    Class(String),
}

#[cfg(test)]
mod tests {
    use super::*;

    struct El {
        tag: &'static str,
        classes: Vec<&'static str>,
        attrs: Vec<(&'static str, &'static str)>,
    }
    impl MatchTarget for El {
        fn tag(&self) -> &str {
            self.tag
        }
        fn has_class(&self, c: &str) -> bool {
            self.classes.contains(&c)
        }
        fn attr_value(&self, n: &str) -> Option<&str> {
            self.attrs
                .iter()
                .find(|(k, _)| k.eq_ignore_ascii_case(n))
                .map(|(_, v)| *v)
        }
    }
    fn el(tag: &'static str, attrs: Vec<(&'static str, &'static str)>) -> El {
        El {
            tag,
            classes: vec![],
            attrs,
        }
    }

    #[test]
    fn parses_common_selectors() {
        let s = parse("button[mat-button], a[mat-button]");
        assert_eq!(s.len(), 2);
        assert_eq!(s[0].element.as_deref(), Some("button"));
        assert_eq!(s[0].attrs, vec![("mat-button".into(), None)]);

        let s = parse("input[type=checkbox][formControlName]:not([ngNoForm])");
        assert_eq!(s[0].attrs.len(), 2);
        assert_eq!(s[0].attrs[0], ("type".into(), Some("checkbox".into())));
        assert_eq!(s[0].not.len(), 1);

        let s = parse(".my-class");
        assert_eq!(s[0].classes, vec!["my-class".to_string()]);
    }

    #[test]
    fn matches_elements() {
        let s = &parse("app-user-card")[0];
        assert!(s.matches(&el("app-user-card", vec![])));
        assert!(!s.matches(&el("app-user", vec![])));

        let s = &parse("[appTooltip]")[0];
        assert!(s.matches(&el("div", vec![("appTooltip", "")])));
        assert!(!s.matches(&el("div", vec![("title", "x")])));

        let s = &parse("input[type=checkbox]:not([ngNoForm])")[0];
        assert!(s.matches(&el("input", vec![("type", "checkbox")])));
        assert!(!s.matches(&el("input", vec![("type", "text")])));
        assert!(!s.matches(&el("input", vec![("type", "checkbox"), ("ngNoForm", "")])));
    }
}
