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
    // Without this, serde would spell it `unused-ng-module`.
    #[serde(rename = "unused-ngmodule")]
    UnusedNgModule,
    UnusedInput,
    UnusedOutput,
}

impl Rule {
    pub const ALL: [Rule; 7] = [
        Rule::UnusedComponent,
        Rule::UnusedDirective,
        Rule::UnusedPipe,
        Rule::UnusedInjectable,
        Rule::UnusedNgModule,
        Rule::UnusedInput,
        Rule::UnusedOutput,
    ];
    pub fn id(self) -> &'static str {
        match self {
            Rule::UnusedComponent => "unused-component",
            Rule::UnusedDirective => "unused-directive",
            Rule::UnusedPipe => "unused-pipe",
            Rule::UnusedInjectable => "unused-injectable",
            Rule::UnusedNgModule => "unused-ngmodule",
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
            Rule::UnusedNgModule => "Unused NgModules",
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
    /// Inputs/outputs not checked because the class implements an interface
    /// declared outside the scanned files, which may require them.
    pub members_skipped_external_interface: usize,
    /// True when `--include-public-api` was passed, so those classes were
    /// checked instead of skipped.
    pub public_api_checked: bool,
}

pub struct Options {
    pub include_public_api: bool,
    /// Workspace root, used to match `test_globs` against relative paths.
    pub root: PathBuf,
    /// Extra files to treat as tests (`--test-pattern`).
    pub test_globs: globset::GlobSet,
    /// `Class` or `Class.member` to explain (`--why`).
    pub why: Option<String>,
}

/// Interfaces from Angular and common libraries that declare no property an
/// input or output could satisfy. Implementing them never protects a member.
const MEMBERLESS_INTERFACES: &[&str] = &[
    "OnInit",
    "OnChanges",
    "DoCheck",
    "OnDestroy",
    "AfterContentInit",
    "AfterContentChecked",
    "AfterViewInit",
    "AfterViewChecked",
    "ControlValueAccessor",
    "Validator",
    "AsyncValidator",
    "PipeTransform",
    "ErrorHandler",
    "HttpInterceptor",
];

/// Well-known library interfaces and the members a component may satisfy
/// with an input or output.
const KNOWN_INTERFACES: &[(&str, &[&str])] = &[
    ("Highlightable", &["disabled"]),
    ("FocusableOption", &["disabled"]),
    ("ListKeyManagerOption", &["disabled"]),
    (
        "FormValueControl",
        &[
            "value",
            "checked",
            "disabled",
            "disabledReasons",
            "readonly",
            "hidden",
            "invalid",
            "errors",
            "touched",
            "dirty",
            "pending",
            "required",
            "name",
            "min",
            "max",
            "minLength",
            "maxLength",
            "pattern",
        ],
    ),
    (
        "FormCheckboxControl",
        &[
            "value",
            "checked",
            "disabled",
            "disabledReasons",
            "readonly",
            "hidden",
            "invalid",
            "errors",
            "touched",
            "dirty",
            "pending",
            "required",
            "name",
        ],
    ),
    (
        "MatFormFieldControl",
        &[
            "value",
            "id",
            "placeholder",
            "required",
            "disabled",
            "errorState",
            "focused",
            "empty",
            "shouldLabelFloat",
            "controlType",
            "autofilled",
            "userAriaDescribedBy",
            "disableAutomaticLabeling",
        ],
    ),
];

pub struct Analysis {
    pub findings: Vec<Finding>,
    pub stats: Stats,
    /// Lines of the `--why` explanation, when one was asked for.
    pub why: Option<Vec<String>>,
    /// False when `--why` named a class that does not exist.
    pub why_found: bool,
}

/// Identifies a class: (file index, class index within file).
type ClassId = (usize, usize);

pub fn analyze(files: &Files, opts: &Options) -> Analysis {
    let mut stats = Stats {
        ts_files: files.ts.len(),
        html_files: files.html.len(),
        public_api_checked: opts.include_public_api,
        ..Default::default()
    };

    // 1. Parse every TypeScript file in parallel.
    let facts: Vec<FileFacts> = files
        .ts
        .par_iter()
        .map(|p| {
            let src = std::fs::read_to_string(p).unwrap_or_default();
            let mut f = ts::extract(p, &src);
            let rel = p.strip_prefix(&opts.root).unwrap_or(p);
            f.is_test = ts::is_test_file(rel) || opts.test_globs.is_match(rel);
            f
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
        index.query_props.extend(f.query_props.iter().cloned());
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

    // Interfaces declared in the project, by name. Same-named interfaces are
    // merged, which can only keep more members.
    let mut interfaces: HashMap<&str, Vec<&InterfaceFacts>> = HashMap::new();
    for f in &facts {
        for i in &f.interfaces {
            interfaces.entry(i.name.as_str()).or_default().push(i);
        }
    }

    // 3. Library public API (ng-package.json entry files).
    let public_files = public_api_files(files, &facts, &file_index);
    let is_public = |id: ClassId| public_files.contains(&facts[id.0].path);
    stats.public_api_classes = classes.iter().filter(|&&id| is_public(id)).count();

    // 4. Collect templates: component-owned (inline or templateUrl) + loose .html files.
    let mut owned_html: HashSet<PathBuf> = HashSet::new();
    let mut template_jobs: Vec<(Option<ClassId>, TemplateJob)> = Vec::new();
    // Human-readable origin of each template, in the same order (for `--why`).
    let mut template_labels: Vec<String> = Vec::new();
    let rel = |p: &Path| {
        p.strip_prefix(&opts.root)
            .unwrap_or(p)
            .display()
            .to_string()
            .replace('\\', "/")
    };
    for &id in &classes {
        match &class(id).template {
            Some(TemplateSource::Inline(s)) => {
                template_labels.push(format!(
                    "{} (inline template of {})",
                    rel(&class(id).file),
                    class(id).name
                ));
                template_jobs.push((Some(id), TemplateJob::Inline(s.clone())))
            }
            Some(TemplateSource::Url(p)) => {
                let p = discover::normalize(p);
                owned_html.insert(p.clone());
                template_labels.push(rel(&p));
                template_jobs.push((Some(id), TemplateJob::File(p)));
            }
            None => {}
        }
    }
    for f in facts.iter().filter(|f| !f.is_test) {
        for t in &f.loose_templates {
            template_labels.push(format!("{} (template string)", rel(&f.path)));
            template_jobs.push((None, TemplateJob::Inline(t.clone())));
        }
    }
    for h in &files.html {
        let h = discover::normalize(h);
        if !owned_html.contains(&h) {
            template_labels.push(rel(&h));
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
        // Members required by an implemented interface are part of a
        // contract, not dead code, even when no template binds them.
        let mut required: HashSet<&str> = HashSet::new();
        let mut external = false;
        for &f in &family {
            for name in &class(f).implements {
                external |= interface_members(name, &interfaces, &mut required);
            }
        }
        for (mi, m) in c.members.iter().enumerate() {
            if usage.members_used.contains(&(id, mi))
                || index.instance_props.contains(&m.prop)
                || family.iter().any(|&f| {
                    index
                        .query_props
                        .contains(&(class(f).name.clone(), m.prop.clone()))
                })
            {
                continue;
            }
            if required.contains(m.prop.as_str()) {
                continue;
            }
            if external {
                stats.members_skipped_external_interface += 1;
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

    // 7b. NgModules. A module is used when it is reachable through `imports` /
    // `exports` from a class in use: any class that was not reported above, a
    // module with a code reference (bootstrapModule, loadChildren,
    // importProvidersFrom, ...), a library entry point, or a module named in a
    // Storybook file. Everything else, including modules imported only by
    // unused classes, is reported.
    let reported: HashSet<ClassId> = classes
        .iter()
        .copied()
        .filter(|&id| {
            let c = class(id);
            findings
                .iter()
                .any(|f| f.file == c.file && f.symbol == c.name)
        })
        .collect();
    let story_refs: HashSet<&str> = facts
        .iter()
        .filter(|f| f.is_story && !f.is_test)
        .flat_map(|f| f.weak_refs.iter().map(String::as_str))
        .collect();
    let is_module = |id: ClassId| class(id).kind == Kind::NgModule;
    let module_root = |id: ClassId| {
        let c = class(id);
        index.strong_refs.contains(&c.name)
            || default_used.contains(&id)
            || story_refs.contains(c.name.as_str())
            || facts[id.0].is_story
            || (is_public(id) && !opts.include_public_api)
    };
    let mut live_modules: HashSet<ClassId> = HashSet::new();
    let mut queue: VecDeque<ClassId> = classes
        .iter()
        .copied()
        .filter(|&id| {
            if is_module(id) {
                module_root(id)
            } else {
                !reported.contains(&id)
            }
        })
        .collect();
    for &id in &queue {
        if is_module(id) {
            live_modules.insert(id);
        }
    }
    while let Some(id) = queue.pop_front() {
        let c = class(id);
        for name in c.imports.iter().chain(&c.exports) {
            for &mid in by_name.get(name.as_str()).map(Vec::as_slice).unwrap_or(&[]) {
                if is_module(mid) && live_modules.insert(mid) {
                    queue.push_back(mid);
                }
            }
        }
    }
    // Who lists a class in `imports` / `exports`, by name.
    let importers = |name: &str| -> Vec<ClassId> {
        classes
            .iter()
            .copied()
            .filter(|&id| {
                class(id)
                    .imports
                    .iter()
                    .chain(&class(id).exports)
                    .any(|n| n == name)
            })
            .collect()
    };
    for &id in &classes {
        let c = class(id);
        if !is_module(id) || live_modules.contains(&id) || facts[id.0].is_story {
            continue;
        }
        if is_public(id) && !opts.include_public_api {
            continue;
        }
        let by: Vec<String> = importers(&c.name)
            .into_iter()
            .map(|i| class(i).name.clone())
            .collect();
        findings.push(Finding {
            rule: Rule::UnusedNgModule,
            file: c.file.clone(),
            line: c.line,
            symbol: c.name.clone(),
            message: if by.is_empty() {
                "never imported, bootstrapped or lazy-loaded".to_string()
            } else {
                format!("only imported by unused classes: {}", by.join(", "))
            },
        });
    }

    findings.sort_by(|a, b| (a.rule, &a.file, a.line).cmp(&(b.rule, &b.file, b.line)));

    // 8. `--why Class` / `--why Class.member`: show the evidence behind the verdict.
    let why = opts.why.as_deref().map(|query| {
        let (cname, member) = match query.split_once('.') {
            Some((c, m)) => (c, Some(m)),
            None => (query, None),
        };
        let mut out: Vec<String> = Vec::new();
        let list = |out: &mut Vec<String>, title: &str, items: &[String]| {
            if items.is_empty() {
                out.push(format!("  {title}: none"));
                return;
            }
            out.push(format!("  {title} ({}):", items.len()));
            for i in items.iter().take(8) {
                out.push(format!("    {i}"));
            }
            if items.len() > 8 {
                out.push(format!("    … and {} more", items.len() - 8));
            }
        };
        let ids = by_name.get(cname).cloned().unwrap_or_default();
        if ids.is_empty() {
            let in_tests: Vec<String> = facts
                .iter()
                .filter(|f| f.is_test && f.classes.iter().any(|c| c.name == cname))
                .map(|f| rel(&f.path))
                .collect();
            if in_tests.is_empty() {
                out.push(format!(
                    "No Angular class named '{cname}' was found. ng-sweep tracks classes with \
                     @Component, @Directive, @Pipe, @Injectable or @NgModule."
                ));
            } else {
                out.push(format!(
                    "'{cname}' is declared in a test file, and classes in test files are never reported:"
                ));
                out.extend(in_tests.iter().map(|p| format!("  {p}")));
            }
            return out;
        }
        if ids.len() > 1 {
            out.push(format!(
                "Note: {} classes are named '{cname}'. References are matched by name, so a \
                 reference to one counts for all of them.",
                ids.len()
            ));
            out.push(String::new());
        }
        for &id in &ids {
            let c = class(id);
            let kind = format!("{:?}", c.kind).to_lowercase();
            out.push(format!("{} · {kind} · {}:{}", c.name, rel(&c.file), c.line));
            if let Some(s) = &c.selector {
                out.push(format!("  selector: {s}"));
            }
            if let Some(p) = &c.pipe_name {
                out.push(format!("  pipe name: {p}"));
            }

            // Verdict for the class itself.
            let own: Vec<&Finding> = findings
                .iter()
                .filter(|f| f.file == c.file && f.symbol == c.name)
                .collect();
            match own.first() {
                Some(f) => out.push(format!("  verdict: REPORTED as {} ({})", f.rule.id(), f.message)),
                None => out.push("  verdict: not reported as unused".to_string()),
            }
            if is_public(id) && !opts.include_public_api {
                out.push(
                    "  skipped: exported from a library public API (pass --include-public-api to check it)"
                        .to_string(),
                );
            }
            if facts[id.0].is_story {
                out.push("  skipped: declared in a Storybook file".to_string());
            }
            if c.kind == Kind::NgModule {
                let by: Vec<String> = importers(&c.name)
                    .into_iter()
                    .map(|i| {
                        let used = if is_module(i) {
                            live_modules.contains(&i)
                        } else {
                            !reported.contains(&i)
                        };
                        format!(
                            "{} · {} · {}",
                            class(i).name,
                            rel(&class(i).file),
                            if used { "used, so this counts" } else { "unused, does not count" }
                        )
                    })
                    .collect();
                list(&mut out, "imported or exported by", &by);
            }

            // Code evidence.
            let refs = |test: bool, weak: bool| -> Vec<String> {
                facts
                    .iter()
                    .filter(|f| f.is_test == test)
                    .filter(|f| {
                        if weak {
                            f.weak_refs.contains(&c.name) && !f.strong_refs.contains(&c.name)
                        } else {
                            f.strong_refs.contains(&c.name)
                        }
                    })
                    .map(|f| rel(&f.path))
                    .collect()
            };
            list(&mut out, "code references that count as usage", &refs(false, false));
            if default_used.contains(&id) {
                out.push("  used through a default import or `loadComponent: () => import(...)`".into());
            }
            list(
                &mut out,
                "only listed in imports/declarations/providers (does not count)",
                &refs(false, true),
            );
            list(&mut out, "referenced from test files (does not count)", &refs(true, false));

            // Template evidence.
            let family = descendants(id, &index, &by_name, &class);
            let mut matched: Vec<String> = Vec::new();
            let mut bound: HashMap<usize, Vec<String>> = HashMap::new();
            if matches!(c.kind, Kind::Component | Kind::Directive) {
                for ((owner, t), label) in templates.iter().zip(&template_labels) {
                    let (mut n_self, mut hits) = (0usize, HashMap::<usize, usize>::new());
                    for el in &t.elements {
                        let m = match_element(el, &sel_index, &sel_always);
                        if m.contains(&id) {
                            n_self += 1;
                        }
                        if family.iter().any(|f| m.contains(f)) {
                            for (mi, mem) in c.members.iter().enumerate() {
                                let b = match mem.kind {
                                    MemberKind::Input => el.binds_input(&mem.public),
                                    MemberKind::Output => el.binds_output(&mem.public),
                                    MemberKind::Model => {
                                        el.binds_input(&mem.public)
                                            || el.binds_output(&format!("{}Change", mem.public))
                                    }
                                };
                                if b {
                                    *hits.entry(mi).or_default() += 1;
                                }
                            }
                        }
                    }
                    if n_self > 0 {
                        let own = if *owner == Some(id) {
                            " (its own template, does not count)"
                        } else {
                            ""
                        };
                        matched.push(format!("{label} · {n_self} element(s){own}"));
                    }
                    for (mi, n) in hits {
                        bound.entry(mi).or_default().push(format!("{label} · {n} element(s)"));
                    }
                }
                list(&mut out, "templates where the selector matches", &matched);
                if family.len() > 1 {
                    let subs: Vec<String> =
                        family[1..].iter().map(|&f| class(f).name.clone()).collect();
                    out.push(format!("  subclasses (their elements also count for members): {}", subs.join(", ")));
                }
            }
            if c.kind == Kind::Pipe {
                let name = c.pipe_name.clone().unwrap_or_default();
                let used: Vec<String> = templates
                    .iter()
                    .zip(&template_labels)
                    .filter(|((_, t), _)| t.pipes.contains(&name))
                    .map(|(_, l)| l.clone())
                    .collect();
                list(&mut out, "templates that use the pipe", &used);
            }

            // Members.
            if c.members.is_empty() || !matches!(c.kind, Kind::Component | Kind::Directive) {
                out.push(String::new());
                continue;
            }
            let mut required: HashSet<&str> = HashSet::new();
            let mut external = false;
            for &f in &family {
                for name in &class(f).implements {
                    external |= interface_members(name, &interfaces, &mut required);
                }
            }
            let class_skip: Option<&str> = if !own.is_empty() {
                Some("not checked: the class itself is reported as unused")
            } else if family.iter().any(|&f| {
                index.routed.contains(&class(f).name) || default_routed.contains(&f)
            }) {
                Some("not checked: the class is used in a route, and the router can set inputs")
            } else if family.iter().any(|&f| index.host_directives.contains(&class(f).name)) {
                Some("not checked: the class is used in hostDirectives")
            } else if family.iter().any(|&f| is_public(f) && !opts.include_public_api) {
                Some("not checked: public API of a library")
            } else if !family.iter().any(|f| usage.matched.contains(f)) {
                Some("not checked: no template uses the class, so there is no element to look at")
            } else {
                None
            };
            out.push("  inputs and outputs:".to_string());
            for (mi, m) in c.members.iter().enumerate() {
                if member.is_some_and(|q| q != m.prop && q != m.public) {
                    continue;
                }
                let label = match m.kind {
                    MemberKind::Input => "input",
                    MemberKind::Output => "output",
                    MemberKind::Model => "model",
                };
                let alias = if m.public != m.prop {
                    format!(" (alias '{}')", m.public)
                } else {
                    String::new()
                };
                let reported = findings.iter().any(|f| {
                    f.file == c.file && f.symbol == format!("{}.{}", c.name, m.prop)
                });
                let change = format!("{}Change", m.public);
                let dynamic = match m.kind {
                    MemberKind::Input => index.dynamic_inputs.contains(&m.public),
                    MemberKind::Output => index.dynamic_outputs.contains(&m.public),
                    MemberKind::Model => {
                        index.dynamic_inputs.contains(&m.public)
                            || index.dynamic_outputs.contains(&change)
                    }
                };
                let reason = if reported {
                    "REPORTED: no template binds it".to_string()
                } else if let Some(r) = class_skip {
                    r.to_string()
                } else if let Some(b) = bound.get(&mi) {
                    format!("used: bound in {} template(s)", b.len())
                } else if index.instance_props.contains(&m.prop) {
                    format!(
                        "kept: some code reads or writes `.instance.{0}` / `.componentInstance.{0}` (matched by name)",
                        m.prop
                    )
                } else if let Some(&q) = family
                    .iter()
                    .find(|&&f| index.query_props.contains(&(class(f).name.clone(), m.prop.clone())))
                {
                    format!(
                        "kept: some code reads or writes `.{}` through a @ViewChild / viewChild() query of {}",
                        m.prop,
                        class(q).name
                    )
                } else if required.contains(m.prop.as_str()) {
                    "kept: required by an interface the class implements".to_string()
                } else if external {
                    "not checked: the class implements an interface from outside the project".to_string()
                } else if dynamic {
                    "kept: set through setInput() / inputBinding() / outputBinding() (matched by name)"
                        .to_string()
                } else {
                    "not reported".to_string()
                };
                out.push(format!("    {label} {}{alias} · line {} · {reason}", m.prop, m.line));
                for b in bound.get(&mi).into_iter().flatten().take(5) {
                    out.push(format!("      {b}"));
                }
            }
            if let Some(q) = member
                && !c.members.iter().any(|m| m.prop == q || m.public == q)
            {
                out.push(format!("    no input or output named '{q}' on {}", c.name));
            }
            out.push(String::new());
        }
        while out.last().is_some_and(String::is_empty) {
            out.pop();
        }
        out
    });

    let why_found = opts
        .why
        .as_deref()
        .is_none_or(|q| by_name.contains_key(q.split('.').next().unwrap_or(q)));
    Analysis {
        findings,
        stats,
        why,
        why_found,
    }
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

/// Adds the members of interface `name` (and of the interfaces it extends) to
/// `out`. Returns true when some interface in the chain is declared outside
/// the scanned files and is not a known one, so its members are unknown.
fn interface_members<'a>(
    name: &'a str,
    interfaces: &HashMap<&'a str, Vec<&'a InterfaceFacts>>,
    out: &mut HashSet<&'a str>,
) -> bool {
    let mut unknown = false;
    let mut seen: HashSet<&str> = HashSet::new();
    let mut queue = VecDeque::from([name]);
    while let Some(cur) = queue.pop_front() {
        if !seen.insert(cur) || MEMBERLESS_INTERFACES.contains(&cur) {
            continue;
        }
        if let Some(decls) = interfaces.get(cur) {
            for d in decls {
                out.extend(d.members.iter().map(String::as_str));
                queue.extend(d.extends.iter().map(String::as_str));
            }
        } else if let Some((_, members)) = KNOWN_INTERFACES.iter().find(|(n, _)| *n == cur) {
            out.extend(members.iter().copied());
        } else {
            unknown = true;
        }
    }
    unknown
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
