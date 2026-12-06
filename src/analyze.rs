//! Cross-file analysis: selector matching across all templates, then rules.

use crate::discover::{self, Files};
use crate::model::*;
use crate::selector::{self, CompoundSelector, IndexKey};
use crate::template::{self, BindingKind, Element, TemplateFacts};
use crate::ts;
use rayon::prelude::*;
use serde::Serialize;
use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "kebab-case")]
#[allow(clippy::enum_variant_names)]
pub enum Rule {
    UnusedComponent,
    UnusedDirective,
    UnusedPipe,
    UnusedInjectable,
    UnusedInput,
    UnusedOutput,
}

impl Rule {
    pub const ALL: [Rule; 6] = [
        Rule::UnusedComponent,
        Rule::UnusedDirective,
        Rule::UnusedPipe,
        Rule::UnusedInjectable,
        Rule::UnusedInput,
        Rule::UnusedOutput,
    ];
    pub fn id(self) -> &'static str {
        match self {
            Rule::UnusedComponent => "unused-component",
            Rule::UnusedDirective => "unused-directive",
            Rule::UnusedPipe => "unused-pipe",
            Rule::UnusedInjectable => "unused-injectable",
            Rule::UnusedInput => "unused-input",
            Rule::UnusedOutput => "unused-output",
        }
    }
    pub fn title(self) -> &'static str {
        match self {
            Rule::UnusedComponent => "Unused components",
            Rule::UnusedDirective => "Unused directives",
            Rule::UnusedPipe => "Unused pipes",
            Rule::UnusedInjectable => "Unused injectables",
            Rule::UnusedInput => "Unused inputs",
            Rule::UnusedOutput => "Unused outputs",
        }
    }
    pub fn from_id(s: &str) -> Option<Rule> {
        Rule::ALL.into_iter().find(|r| r.id() == s)
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct Finding {
    pub rule: Rule,
    pub file: PathBuf,
    pub line: u32,
    /// `ClassName` or `ClassName.member`.
    pub symbol: String,
    pub message: String,
}

#[derive(Debug, Default, Serialize)]
pub struct Stats {
    pub ts_files: usize,
    pub html_files: usize,
    pub test_files_skipped: usize,
    pub angular_classes: usize,
    pub templates: usize,
    pub elements: usize,
    pub files_with_parse_errors: usize,
    pub public_api_classes: usize,
}

pub struct Options {
    pub include_public_api: bool,
}

pub struct Analysis {
    pub findings: Vec<Finding>,
    pub stats: Stats,
}

/// Identifies a class: (file index, class index within file).
type ClassId = (usize, usize);

pub fn analyze(files: &Files, opts: &Options) -> Analysis {
    let mut stats = Stats {
        ts_files: files.ts.len(),
        html_files: files.html.len(),
        ..Default::default()
    };

    // 1. Parse every TypeScript file in parallel.
    let facts: Vec<FileFacts> = files
        .ts
        .par_iter()
        .map(|p| {
            let src = std::fs::read_to_string(p).unwrap_or_default();
            ts::extract(p, &src)
        })
        .collect();
    stats.test_files_skipped = facts.iter().filter(|f| f.is_test).count();
    stats.files_with_parse_errors = facts.iter().filter(|f| f.parse_errors > 0).count();

    let file_index: HashMap<&Path, usize> = facts
        .iter()
        .enumerate()
        .map(|(i, f)| (f.path.as_path(), i))
        .collect();

    // All Angular classes outside test files.
    let classes: Vec<ClassId> = facts
        .iter()
        .enumerate()
        .filter(|(_, f)| !f.is_test)
        .flat_map(|(fi, f)| (0..f.classes.len()).map(move |ci| (fi, ci)))
        .collect();
    stats.angular_classes = classes.len();
    let class = |id: ClassId| -> &AngularClass { &facts[id.0].classes[id.1] };

    let mut by_name: HashMap<&str, Vec<ClassId>> = HashMap::new();
    for &id in &classes {
        by_name.entry(class(id).name.as_str()).or_default().push(id);
    }

    // 2. Build the global reference index (test files never count as usage).
    let mut index = Index::default();
    let mut default_used: HashSet<ClassId> = HashSet::new();
    let mut default_routed: HashSet<ClassId> = HashSet::new();
    for f in facts.iter().filter(|f| !f.is_test) {
        index.strong_refs.extend(f.strong_refs.iter().cloned());
        index.routed.extend(f.routed.iter().cloned());
        index
            .host_directives
            .extend(f.host_directives.iter().cloned());
        index
            .dynamic_inputs
            .extend(f.dynamic_inputs.iter().cloned());
        index
            .dynamic_outputs
            .extend(f.dynamic_outputs.iter().cloned());
        index
            .instance_props
            .extend(f.instance_props.iter().cloned());
        // `loadComponent: () => import('./x')` uses the default export of x.
        for (spec, in_route) in &f.dynamic_imports {
            let Some(target) = discover::resolve_relative(&f.path, spec) else {
                continue;
            };
            let Some(&ti) = file_index.get(target.as_path()) else {
                continue;
            };
            for (ci, c) in facts[ti].classes.iter().enumerate() {
                if c.is_default_export {
                    default_used.insert((ti, ci));
                    if *in_route {
                        default_routed.insert((ti, ci));
                    }
                }
            }
        }
    }
    for &id in &classes {
        if let Some(p) = &class(id).parent {
            index
                .children
                .entry(p.clone())
                .or_default()
                .push(class(id).name.clone());
        }
    }

    // 3. Library public API (ng-package.json entry files).
    let public_files = public_api_files(files, &facts, &file_index);
    let is_public = |id: ClassId| public_files.contains(&facts[id.0].path);
    stats.public_api_classes = classes.iter().filter(|&&id| is_public(id)).count();

    // 4. Collect templates: component-owned (inline or templateUrl) + loose .html files.
    let mut owned_html: HashSet<PathBuf> = HashSet::new();
    let mut template_jobs: Vec<(Option<ClassId>, TemplateJob)> = Vec::new();
    for &id in &classes {
        match &class(id).template {
            Some(TemplateSource::Inline(s)) => {
                template_jobs.push((Some(id), TemplateJob::Inline(s.clone())))
            }
            Some(TemplateSource::Url(p)) => {
                let p = discover::normalize(p);
                owned_html.insert(p.clone());
                template_jobs.push((Some(id), TemplateJob::File(p)));
            }
            None => {}
        }
    }
    for f in facts.iter().filter(|f| !f.is_test) {
        for t in &f.loose_templates {
            template_jobs.push((None, TemplateJob::Inline(t.clone())));
        }
    }
    for h in &files.html {
        let h = discover::normalize(h);
        if !owned_html.contains(&h) {
            template_jobs.push((None, TemplateJob::File(h)));
        }
    }
    let templates: Vec<(Option<ClassId>, TemplateFacts)> = template_jobs
        .into_par_iter()
        .map(|(owner, job)| {
            let src = match job {
                TemplateJob::Inline(s) => s,
                TemplateJob::File(p) => std::fs::read_to_string(&p).unwrap_or_default(),
            };
            (owner, template::scan(&src))
        })
        .collect();
    stats.templates = templates.len();
    stats.elements = templates.iter().map(|(_, t)| t.elements.len()).sum();

    // 5. Selector index for components/directives.
    let mut sel_index: HashMap<IndexKey, Vec<(ClassId, CompoundSelector)>> = HashMap::new();
    let mut sel_always: Vec<(ClassId, CompoundSelector)> = Vec::new();
    for &id in &classes {
        let c = class(id);
        if !matches!(c.kind, Kind::Component | Kind::Directive) {
            continue;
        }
        let Some(sel) = &c.selector else { continue };
        for compound in selector::parse(sel) {
            match compound.index_key() {
                Some(k) => sel_index.entry(k).or_default().push((id, compound)),
                None => sel_always.push((id, compound)),
            }
        }
    }

    // Ancestors (including self) for member crediting, resolved by name.
    let ancestors = |id: ClassId| -> Vec<ClassId> {
        let mut out = vec![id];
        let mut seen: HashSet<ClassId> = HashSet::from([id]);
        let mut queue = VecDeque::from([id]);
        while let Some(cur) = queue.pop_front() {
            if let Some(p) = &class(cur).parent {
                for &pid in by_name.get(p.as_str()).map(Vec::as_slice).unwrap_or(&[]) {
                    if seen.insert(pid) {
                        out.push(pid);
                        queue.push_back(pid);
                    }
                }
            }
        }
        out
    };

    // 6. Match every element against every candidate selector.
    #[derive(Default)]
    struct Usage {
        selector_used: HashSet<ClassId>,
        matched: HashSet<ClassId>,
        members_used: HashSet<(ClassId, usize)>,
        pipes: HashSet<String>,
    }
    let usage = templates
        .par_iter()
        .map(|(owner, t)| {
            let mut u = Usage {
                pipes: t.pipes.clone(),
                ..Default::default()
            };
            for el in &t.elements {
                for id in match_element(el, &sel_index, &sel_always) {
                    if *owner != Some(id) {
                        u.selector_used.insert(id);
                    }
                    u.matched.insert(id);
                    for aid in ancestors(id) {
                        for (mi, m) in class(aid).members.iter().enumerate() {
                            let bound = match m.kind {
                                MemberKind::Input => el.binds_input(&m.public),
                                MemberKind::Output => el.binds_output(&m.public),
                                MemberKind::Model => {
                                    el.binds_input(&m.public)
                                        || el.binds_output(&format!("{}Change", m.public))
                                }
                            };
                            if bound {
                                u.members_used.insert((aid, mi));
                            }
                        }
                    }
                }
            }
            u
        })
        .reduce(Usage::default, |mut a, b| {
            a.selector_used.extend(b.selector_used);
            a.matched.extend(b.matched);
            a.members_used.extend(b.members_used);
            a.pipes.extend(b.pipes);
            a
        });

    // 7. Rules.
    let mut findings = Vec::new();
    for &id in &classes {
        let c = class(id);
        if (is_public(id) && !opts.include_public_api) || facts[id.0].is_story {
            continue;
        }
        let used_in_code = index.strong_refs.contains(&c.name) || default_used.contains(&id);
        let rule = match c.kind {
            Kind::Component | Kind::Directive => {
                if !used_in_code && !usage.selector_used.contains(&id) {
                    Some(if c.kind == Kind::Component {
                        Rule::UnusedComponent
                    } else {
                        Rule::UnusedDirective
                    })
                } else {
                    None
                }
            }
            Kind::Pipe => {
                let used_in_template = c
                    .pipe_name
                    .as_ref()
                    .is_some_and(|n| usage.pipes.contains(n));
                (!used_in_code && !used_in_template).then_some(Rule::UnusedPipe)
            }
            Kind::Injectable => (!used_in_code).then_some(Rule::UnusedInjectable),
            Kind::NgModule => None,
        };
        if let Some(rule) = rule {
            let how = match c.kind {
                Kind::Pipe => format!(
                    "pipe '{}' is not used in any template and the class is not referenced",
                    c.pipe_name.as_deref().unwrap_or("?")
                ),
                Kind::Injectable => {
                    "never injected or referenced outside provider lists".to_string()
                }
                _ => match &c.selector {
                    Some(s) => format!(
                        "selector '{s}' matches no template and the class is not referenced"
                    ),
                    None => "no selector and the class is not referenced".to_string(),
                },
            };
            findings.push(Finding {
                rule,
                file: c.file.clone(),
                line: c.line,
                symbol: c.name.clone(),
                message: how,
            });
            continue;
        }

        // Member checks need template evidence for the class or a subclass.
        if !matches!(c.kind, Kind::Component | Kind::Directive) || c.members.is_empty() {
            continue;
        }
        let family = descendants(id, &index, &by_name, &class);
        let skip = family.iter().any(|&f| {
            let n = &class(f).name;
            index.routed.contains(n)
                || index.host_directives.contains(n)
                || default_routed.contains(&f)
                || (is_public(f) && !opts.include_public_api)
        });
        if skip || !family.iter().any(|f| usage.matched.contains(f)) {
            continue;
        }
        for (mi, m) in c.members.iter().enumerate() {
            if usage.members_used.contains(&(id, mi)) || index.instance_props.contains(&m.prop) {
                continue;
            }
            let (rule, label, dynamic) = match m.kind {
                MemberKind::Input => (
                    Rule::UnusedInput,
                    "input",
                    index.dynamic_inputs.contains(&m.public),
                ),
                MemberKind::Model => (
                    Rule::UnusedInput,
                    "model",
                    index.dynamic_inputs.contains(&m.public)
                        || index
                            .dynamic_outputs
                            .contains(&format!("{}Change", m.public)),
                ),
                MemberKind::Output => (
                    Rule::UnusedOutput,
                    "output",
                    index.dynamic_outputs.contains(&m.public),
                ),
            };
            if dynamic {
                continue;
            }
            let alias = if m.public != m.prop {
                format!(" (alias '{}')", m.public)
            } else {
                String::new()
            };
            findings.push(Finding {
                rule,
                file: c.file.clone(),
                line: m.line,
                symbol: format!("{}.{}", c.name, m.prop),
                message: if family.len() > 1 {
                    format!(
                        "{label}{alias} is never bound where {} or its subclasses are used",
                        c.name
                    )
                } else {
                    format!("{label}{alias} is never bound where {} is used", c.name)
                },
            });
        }
    }

    findings.sort_by(|a, b| (a.rule, &a.file, a.line).cmp(&(b.rule, &b.file, b.line)));
    Analysis { findings, stats }
}

enum TemplateJob {
    Inline(String),
    File(PathBuf),
}

fn match_element(
    el: &Element,
    index: &HashMap<IndexKey, Vec<(ClassId, CompoundSelector)>>,
    always: &[(ClassId, CompoundSelector)],
) -> HashSet<ClassId> {
    let mut keys = vec![IndexKey::Element(el.tag.to_ascii_lowercase())];
    for a in &el.attrs {
        if a.kind != BindingKind::Event {
            keys.push(IndexKey::Attr(a.name.to_ascii_lowercase()));
        }
    }
    for c in &el.classes {
        keys.push(IndexKey::Class(c.clone()));
    }
    let mut out = HashSet::new();
    for k in keys {
        if let Some(cands) = index.get(&k) {
            for (id, sel) in cands {
                if !out.contains(id) && sel.matches(el) {
                    out.insert(*id);
                }
            }
        }
    }
    for (id, sel) in always {
        if !out.contains(id) && sel.matches(el) {
            out.insert(*id);
        }
    }
    out
}

fn descendants<'f>(
    id: ClassId,
    index: &Index,
    by_name: &HashMap<&str, Vec<ClassId>>,
    class: &impl Fn(ClassId) -> &'f AngularClass,
) -> Vec<ClassId> {
    let mut out = vec![id];
    let mut seen = HashSet::from([id]);
    let mut queue = VecDeque::from([id]);
    while let Some(cur) = queue.pop_front() {
        for child in index
            .children
            .get(&class(cur).name)
            .map(Vec::as_slice)
            .unwrap_or(&[])
        {
            for &cid in by_name
                .get(child.as_str())
                .map(Vec::as_slice)
                .unwrap_or(&[])
            {
                if seen.insert(cid) {
                    out.push(cid);
                    queue.push_back(cid);
                }
            }
        }
    }
    out
}

/// Files reachable from each library's `ng-package.json` entry file through
/// `export * from` / `export { } from` chains.
fn public_api_files(
    files: &Files,
    facts: &[FileFacts],
    file_index: &HashMap<&Path, usize>,
) -> HashSet<PathBuf> {
    let mut out = HashSet::new();
    let mut entries: Vec<PathBuf> = Vec::new();
    // Angular CLI / Bazel library convention: `public-api.ts` is an entry point.
    for f in &files.ts {
        let name = f
            .file_name()
            .map(|n| n.to_string_lossy())
            .unwrap_or_default();
        if name == "public-api.ts" || name == "public_api.ts" {
            entries.push(discover::normalize(f));
        }
    }
    for pkg in &files.ng_packages {
        let Ok(text) = std::fs::read_to_string(pkg) else {
            continue;
        };
        let json: serde_json::Value = serde_json::from_str(&text).unwrap_or_default();
        let entry = json
            .pointer("/lib/entryFile")
            .and_then(|v| v.as_str())
            .unwrap_or("src/public-api.ts");
        entries.push(discover::normalize(
            &pkg.parent().unwrap_or(Path::new(".")).join(entry),
        ));
    }
    let mut queue = VecDeque::from(entries);
    while let Some(f) = queue.pop_front() {
        if !out.insert(f.clone()) {
            continue;
        }
        let Some(&fi) = file_index.get(f.as_path()) else {
            continue;
        };
        for spec in &facts[fi].reexports {
            if let Some(t) = discover::resolve_relative(&f, spec) {
                queue.push_back(t);
            }
        }
    }
    out
}
