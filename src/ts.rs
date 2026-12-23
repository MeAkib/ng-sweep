//! Extracts Angular metadata and code references from a TypeScript file
//! using the oxc parser.

use crate::model::*;
use oxc_allocator::Allocator;
use oxc_ast::ast::*;
use oxc_ast_visit::{Visit, walk};
use oxc_parser::Parser;
use oxc_span::SourceType;
use std::collections::{HashMap, HashSet};
use std::path::Path;

/// `path` must be relative to the workspace root, so that a workspace that
/// itself lives under a folder named `test` is not skipped as a whole.
pub fn is_test_file(path: &Path) -> bool {
    let s = format!("/{}", path.to_string_lossy().replace('\\', "/"));
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_default();
    name.ends_with(".spec.ts")
        // `foo_spec.ts`, `foo.perf-spec.ts`: used by angular/angular and Bazel setups.
        || name.ends_with("_spec.ts")
        || name.ends_with("-spec.ts")
        || name.ends_with(".test.ts")
        || name.ends_with("_test.ts")
        || name.ends_with(".cy.ts")
        || name.ends_with(".e2e-spec.ts")
        || name.ends_with(".po.ts")
        || name == "test-setup.ts"
        || name == "test.ts"
        || s.contains("/e2e/")
        || s.contains("/cypress/")
        || s.contains("/__tests__/")
        // Test helpers (stubs, fake components) live next to specs in these folders.
        || s.contains("/test/")
        || s.contains("/tests/")
        || s.contains("/testing/")
}

pub fn extract(path: &Path, source: &str) -> FileFacts {
    let allocator = Allocator::default();
    let source_type = SourceType::ts().with_typescript(true).with_module(true);
    let ret = Parser::new(&allocator, source, source_type).parse();

    let mut ex = Extractor {
        source,
        line_starts: line_starts(source),
        dir: path.parent().map(Path::to_path_buf).unwrap_or_default(),
        facts: FileFacts {
            path: path.to_path_buf(),
            // Set by the caller, which knows the workspace root.
            is_test: false,
            is_story: path.to_string_lossy().ends_with(".stories.ts"),
            parse_errors: ret.diagnostics.len(),
            ..Default::default()
        },
        class_stack: Vec::new(),
        route_depth: 0,
        decorator_depth: 0,
        aliases: HashMap::new(),
        import_sources: HashMap::new(),
        exported_locals: Vec::new(),
        query_fields: HashMap::new(),
        field_accesses: Vec::new(),
    };
    ex.visit_program(&ret.program);
    ex.finish()
}

fn line_starts(src: &str) -> Vec<usize> {
    std::iter::once(0)
        .chain(src.match_indices('\n').map(|(i, _)| i + 1))
        .collect()
}

struct Extractor<'s> {
    #[allow(dead_code)]
    source: &'s str,
    line_starts: Vec<usize>,
    dir: std::path::PathBuf,
    facts: FileFacts,
    /// Names of classes we are currently inside (to ignore self references,
    /// e.g. `forwardRef(() => MyCva)` in the class's own decorator).
    class_stack: Vec<String>,
    /// > 0 while visiting the value of a route `component` / `loadComponent`.
    route_depth: usize,
    /// > 0 while inside a decorator (its `template:` is handled as metadata).
    decorator_depth: usize,
    /// `import { Original as Local }` → Local -> Original.
    aliases: HashMap<String, String>,
    /// Local name of every named or default import -> module specifier.
    import_sources: HashMap<String, String>,
    /// Local names in `export { A, B }` (without `from`).
    exported_locals: Vec<String>,
    /// Class fields declared as view or content queries -> the queried class.
    /// Queries whose class can't be determined are left out.
    query_fields: HashMap<String, String>,
    /// `(field, prop)` for every `this.field.prop`-like access (see `this_field`).
    field_accesses: Vec<(String, String)>,
}

const WEAK_ARRAY_KEYS: &[&str] = &[
    "imports",
    "declarations",
    "exports",
    "providers",
    "viewProviders",
    "entryComponents",
];

impl Extractor<'_> {
    /// Resolve import aliases so `import { A as B }` + use of `B` counts for `A`.
    fn finish(mut self) -> FileFacts {
        // `import { A } from './a'; export { A };` re-exports from './a'.
        for local in &self.exported_locals {
            if let Some(src) = self.import_sources.get(local)
                && !self.facts.reexports.contains(src)
            {
                self.facts.reexports.push(src.clone());
            }
        }
        for (field, prop) in std::mem::take(&mut self.field_accesses) {
            if let Some(class) = self.query_fields.get(&field) {
                let class = self.aliases.get(class).unwrap_or(class).clone();
                self.facts.query_props.insert((class, prop));
            }
        }
        if self.aliases.is_empty() {
            return self.facts;
        }
        let map = |set: &mut HashSet<String>, aliases: &HashMap<String, String>| {
            let extra: Vec<String> = set.iter().filter_map(|n| aliases.get(n).cloned()).collect();
            set.extend(extra);
        };
        let f = &mut self.facts;
        map(&mut f.strong_refs, &self.aliases);
        map(&mut f.weak_refs, &self.aliases);
        map(&mut f.routed, &self.aliases);
        map(&mut f.host_directives, &self.aliases);
        for c in &mut f.classes {
            if let Some(orig) = c.parent.as_ref().and_then(|p| self.aliases.get(p)) {
                c.parent = Some(orig.clone());
            }
            for n in c.imports.iter_mut().chain(c.exports.iter_mut()) {
                if let Some(orig) = self.aliases.get(n.as_str()) {
                    *n = orig.clone();
                }
            }
        }
        self.facts
    }

    fn line(&self, offset: u32) -> u32 {
        match self.line_starts.binary_search(&(offset as usize)) {
            Ok(i) => i as u32 + 1,
            Err(i) => i as u32,
        }
    }

    fn is_self(&self, name: &str) -> bool {
        self.class_stack.iter().any(|c| c == name)
    }

    fn add_strong(&mut self, name: &str) {
        if self.is_self(name) {
            return;
        }
        if self.route_depth > 0 {
            self.facts.routed.insert(name.to_string());
        }
        self.facts.strong_refs.insert(name.to_string());
    }

    fn angular_metadata(&mut self, class: &Class<'_>, name: &str) -> Option<AngularClass> {
        let mut found: Option<(Kind, Option<&ObjectExpression>)> = None;
        for dec in &class.decorators {
            let Expression::CallExpression(call) = dec.expression.without_parentheses() else {
                continue;
            };
            let Some(callee) = callee_name(&call.callee) else {
                continue;
            };
            let kind = match callee {
                "Component" => Kind::Component,
                "Directive" => Kind::Directive,
                "Pipe" => Kind::Pipe,
                "Injectable" => Kind::Injectable,
                "NgModule" => Kind::NgModule,
                _ => continue,
            };
            let meta = call
                .arguments
                .first()
                .and_then(|a| match a.as_expression() {
                    Some(Expression::ObjectExpression(o)) => Some(&**o),
                    _ => None,
                });
            found = Some((kind, meta));
            break;
        }
        let (kind, meta) = found?;

        let mut ac = AngularClass {
            name: name.to_string(),
            kind,
            file: self.facts.path.clone(),
            line: self.line(class.span.start),
            selector: None,
            pipe_name: None,
            template: None,
            members: Vec::new(),
            parent: class.heritage.as_ref().and_then(|h| {
                match h.expression.without_parentheses() {
                    Expression::Identifier(id) => Some(id.name.as_str().to_string()),
                    _ => None,
                }
            }),
            implements: class
                .implements
                .iter()
                .filter_map(|i| type_name(&i.expression))
                .collect(),
            imports: Vec::new(),
            exports: Vec::new(),
            is_default_export: false,
        };

        if let Some(meta) = meta {
            for prop in object_props(meta) {
                let Some(key) = prop.key.static_name() else {
                    continue;
                };
                let key = key.as_str().unwrap_or_default().to_string();
                let line = self.line(prop.span.start);
                match key.as_str() {
                    "imports" | "exports" => {
                        if let Expression::ArrayExpression(arr) = &prop.value {
                            let names = arr
                                .elements
                                .iter()
                                .filter_map(|el| el.as_expression())
                                .filter_map(|e| match e.without_parentheses() {
                                    Expression::Identifier(id) => {
                                        Some(id.name.as_str().to_string())
                                    }
                                    Expression::CallExpression(c) => {
                                        module_with_providers(c).map(str::to_string)
                                    }
                                    _ => None,
                                })
                                .filter(|n| n != name);
                            if key == "imports" {
                                ac.imports.extend(names);
                            } else {
                                ac.exports.extend(names);
                            }
                        }
                    }
                    "selector" => ac.selector = string_value(&prop.value),
                    "name" if kind == Kind::Pipe => ac.pipe_name = string_value(&prop.value),
                    "template" => {
                        ac.template = string_value(&prop.value).map(TemplateSource::Inline)
                    }
                    "templateUrl" => {
                        ac.template =
                            string_value(&prop.value).map(|u| TemplateSource::Url(self.dir.join(u)))
                    }
                    "inputs" | "outputs" => {
                        let mk = if key == "inputs" {
                            MemberKind::Input
                        } else {
                            MemberKind::Output
                        };
                        if let Expression::ArrayExpression(arr) = &prop.value {
                            for el in &arr.elements {
                                let Some(e) = el.as_expression() else {
                                    continue;
                                };
                                if let Some(s) = string_value(e) {
                                    // 'prop' or 'prop: publicName'
                                    let (p, public) = match s.split_once(':') {
                                        Some((p, a)) => {
                                            (p.trim().to_string(), a.trim().to_string())
                                        }
                                        None => (s.trim().to_string(), s.trim().to_string()),
                                    };
                                    ac.members.push(Member {
                                        kind: mk,
                                        prop: p,
                                        public,
                                        line,
                                    });
                                } else if let Expression::ObjectExpression(o) = e {
                                    // { name: 'x', alias: 'y' }
                                    let n = obj_string(o, "name");
                                    if let Some(n) = n {
                                        let public =
                                            obj_string(o, "alias").unwrap_or_else(|| n.clone());
                                        ac.members.push(Member {
                                            kind: mk,
                                            prop: n,
                                            public,
                                            line,
                                        });
                                    }
                                }
                            }
                        }
                    }
                    _ => {}
                }
            }
        }

        for el in &class.body.body {
            match el {
                ClassElement::PropertyDefinition(p) => {
                    let Some(prop) = p
                        .key
                        .static_name()
                        .and_then(|n| n.as_str().map(str::to_string))
                    else {
                        continue;
                    };
                    let line = self.line(p.span.start);
                    if let Some(m) = decorator_member(&p.decorators, &prop, line) {
                        ac.members.push(m);
                    } else if let Some(v) = &p.value
                        && let Some(m) = signal_member(v, &prop, line)
                    {
                        ac.members.push(m);
                    }
                }
                ClassElement::MethodDefinition(m) => {
                    if m.kind != MethodDefinitionKind::Set {
                        continue;
                    }
                    let Some(prop) = m
                        .key
                        .static_name()
                        .and_then(|n| n.as_str().map(str::to_string))
                    else {
                        continue;
                    };
                    let line = self.line(m.span.start);
                    if let Some(mm) = decorator_member(&m.decorators, &prop, line) {
                        ac.members.push(mm);
                    }
                }
                _ => {}
            }
        }
        Some(ac)
    }
}

/// `Foo` for `Foo`, `Foo` for `ns.Foo`.
fn type_name(t: &TSTypeName<'_>) -> Option<String> {
    match t {
        TSTypeName::IdentifierReference(id) => Some(id.name.as_str().to_string()),
        TSTypeName::QualifiedName(q) => Some(q.right.name.as_str().to_string()),
        TSTypeName::ThisExpression(_) => None,
    }
}

fn callee_name<'a>(e: &'a Expression<'a>) -> Option<&'a str> {
    match e.without_parentheses() {
        Expression::Identifier(id) => Some(id.name.as_str()),
        Expression::StaticMemberExpression(m) => Some(m.property.name.as_str()),
        _ => None,
    }
}

fn object_props<'a, 'b>(
    o: &'b ObjectExpression<'a>,
) -> impl Iterator<Item = &'b ObjectProperty<'a>> {
    o.properties.iter().filter_map(|p| match p {
        ObjectPropertyKind::ObjectProperty(p) => Some(&**p),
        _ => None,
    })
}

fn obj_string(o: &ObjectExpression<'_>, key: &str) -> Option<String> {
    object_props(o)
        .find(|p| p.key.static_name().is_some_and(|n| n.as_str() == Some(key)))
        .and_then(|p| string_value(&p.value))
}

fn string_value(e: &Expression<'_>) -> Option<String> {
    match e.without_parentheses() {
        Expression::StringLiteral(s) => Some(js_str(s.value)),
        Expression::TemplateLiteral(t) => {
            let mut out = String::new();
            for q in &t.quasis {
                match q.value.cooked {
                    Some(c) => out.push_str(&js_str(c)),
                    None => out.push_str(q.value.raw.as_str()),
                }
            }
            Some(out)
        }
        _ => None,
    }
}

fn js_str(s: oxc_str::JSStr<'_>) -> String {
    match s.as_str() {
        Some(v) => v.to_string(),
        None => s.display().to_string(),
    }
}

/// `@Input()`, `@Input('alias')`, `@Input({ alias: 'x' })`, `@Output('alias')`.
fn decorator_member(decorators: &[Decorator<'_>], prop: &str, line: u32) -> Option<Member> {
    for d in decorators {
        let (name, args) = match d.expression.without_parentheses() {
            Expression::CallExpression(c) => (callee_name(&c.callee)?, Some(&c.arguments)),
            Expression::Identifier(id) => (id.name.as_str(), None),
            _ => continue,
        };
        let kind = match name {
            "Input" => MemberKind::Input,
            "Output" => MemberKind::Output,
            _ => continue,
        };
        let mut public = prop.to_string();
        if let Some(arg) = args.and_then(|a| a.first()).and_then(|a| a.as_expression()) {
            if let Some(s) = string_value(arg) {
                public = s;
            } else if let Expression::ObjectExpression(o) = arg
                && let Some(a) = obj_string(o, "alias")
            {
                public = a;
            }
        }
        return Some(Member {
            kind,
            prop: prop.to_string(),
            public,
            line,
        });
    }
    None
}

/// The class a view or content query field holds, if the field is a query and
/// the class can be determined. Queries: `@ViewChild(...)`, `@ViewChildren`,
/// `@ContentChild`, `@ContentChildren`, and the signal forms `viewChild()`,
/// `viewChildren()`, `contentChild()`, `contentChildren()` (with `.required`).
/// The class comes from the `read` option, a class argument, a type argument
/// (`viewChild<Step>('ref')`) or the field's type (`step: Step`,
/// `steps: QueryList<Step>`), in that order.
fn query_class(p: &PropertyDefinition<'_>) -> Option<String> {
    const DECORATORS: &[&str] = &[
        "ViewChild",
        "ViewChildren",
        "ContentChild",
        "ContentChildren",
    ];
    const FUNCTIONS: &[&str] = &[
        "viewChild",
        "viewChildren",
        "contentChild",
        "contentChildren",
    ];
    let decorator_call =
        p.decorators
            .iter()
            .find_map(|d| match d.expression.without_parentheses() {
                Expression::CallExpression(c)
                    if callee_name(&c.callee).is_some_and(|n| DECORATORS.contains(&n)) =>
                {
                    Some(c)
                }
                _ => None,
            });
    let signal_call = p
        .value
        .as_ref()
        .and_then(|v| match v.without_parentheses() {
            Expression::CallExpression(c) => {
                let name = match c.callee.without_parentheses() {
                    Expression::Identifier(id) => Some(id.name.as_str()),
                    Expression::StaticMemberExpression(m) if m.property.name == "required" => {
                        match m.object.without_parentheses() {
                            Expression::Identifier(id) => Some(id.name.as_str()),
                            _ => None,
                        }
                    }
                    _ => None,
                };
                name.filter(|n| FUNCTIONS.contains(n)).map(|_| &**c)
            }
            _ => None,
        });
    let call = decorator_call.map(|c| &**c).or(signal_call)?;
    let ident = |e: &Expression<'_>| match e.without_parentheses() {
        Expression::Identifier(id) => Some(id.name.as_str().to_string()),
        _ => None,
    };
    let read = call
        .arguments
        .iter()
        .filter_map(|a| a.as_expression())
        .find_map(|a| match a {
            Expression::ObjectExpression(o) => object_props(o).find_map(|prop| {
                (prop.key.static_name().is_some_and(|k| k == "read"))
                    .then(|| ident(&prop.value))
                    .flatten()
            }),
            _ => None,
        });
    read.or_else(|| {
        call.arguments
            .first()
            .and_then(|a| a.as_expression())
            .and_then(ident)
    })
    .or_else(|| {
        call.type_arguments
            .as_ref()
            .and_then(|t| t.params.first())
            .and_then(ts_class)
    })
    .or_else(|| {
        p.type_annotation
            .as_ref()
            .and_then(|t| ts_class(&t.type_annotation))
    })
}

/// `Step` for `Step`, `QueryList<Step>`, `Step | undefined` and `ns.Step`.
fn ts_class(t: &TSType<'_>) -> Option<String> {
    match t {
        TSType::TSTypeReference(r) => {
            let name = type_name(&r.type_name)?;
            if name == "QueryList" {
                r.type_arguments
                    .as_ref()
                    .and_then(|a| a.params.first())
                    .and_then(ts_class)
            } else {
                Some(name)
            }
        }
        TSType::TSUnionType(u) => u.types.iter().find_map(ts_class),
        _ => None,
    }
}

/// `X` for `X.forRoot(...)` and `X.forChild(...)`, the usual way to import an
/// NgModule together with its providers.
fn module_with_providers<'b>(c: &'b CallExpression<'_>) -> Option<&'b str> {
    match c.callee.without_parentheses() {
        Expression::StaticMemberExpression(m)
            if matches!(m.property.name.as_str(), "forRoot" | "forChild") =>
        {
            match m.object.without_parentheses() {
                Expression::Identifier(id) => Some(id.name.as_str()),
                _ => None,
            }
        }
        _ => None,
    }
}

/// `f` in `this.f`.
fn this_prop<'b>(e: &'b Expression<'_>) -> Option<&'b str> {
    match e.without_parentheses() {
        Expression::StaticMemberExpression(m)
            if matches!(
                m.object.without_parentheses(),
                Expression::ThisExpression(_)
            ) =>
        {
            Some(m.property.name.as_str())
        }
        _ => None,
    }
}

/// `f` in `this.f` or `this.f()` (reading a signal query).
fn this_query<'b>(e: &'b Expression<'_>) -> Option<&'b str> {
    match e.without_parentheses() {
        Expression::CallExpression(c) if c.arguments.is_empty() => this_prop(&c.callee),
        e => this_prop(e),
    }
}

/// The field whose queried instance `e` evaluates to: `this.f`, `this.f()`,
/// `this.f.first`, `this.f.last`, `this.f.get(i)` and `this.f()[i]`.
fn this_field<'b>(e: &'b Expression<'_>) -> Option<&'b str> {
    if let Some(f) = this_query(e) {
        return Some(f);
    }
    match e.without_parentheses() {
        Expression::StaticMemberExpression(m)
            if matches!(m.property.name.as_str(), "first" | "last") =>
        {
            this_query(&m.object)
        }
        Expression::CallExpression(c) => match c.callee.without_parentheses() {
            Expression::StaticMemberExpression(m) if m.property.name == "get" => {
                this_query(&m.object)
            }
            _ => None,
        },
        Expression::ComputedMemberExpression(m) => this_query(&m.object),
        _ => None,
    }
}

/// `input()`, `input.required()`, `model()`, `output()`, `outputFromObservable()`.
fn signal_member(value: &Expression<'_>, prop: &str, line: u32) -> Option<Member> {
    let Expression::CallExpression(call) = value.without_parentheses() else {
        return None;
    };
    let kind = match call.callee.without_parentheses() {
        Expression::Identifier(id) => match id.name.as_str() {
            "input" => MemberKind::Input,
            "model" => MemberKind::Model,
            "output" | "outputFromObservable" => MemberKind::Output,
            _ => return None,
        },
        Expression::StaticMemberExpression(m) if m.property.name == "required" => {
            match m.object.without_parentheses() {
                Expression::Identifier(id) if id.name == "input" => MemberKind::Input,
                Expression::Identifier(id) if id.name == "model" => MemberKind::Model,
                _ => return None,
            }
        }
        _ => return None,
    };
    let mut public = prop.to_string();
    for arg in &call.arguments {
        if let Some(Expression::ObjectExpression(o)) = arg.as_expression()
            && let Some(a) = obj_string(o, "alias")
        {
            public = a;
        }
    }
    Some(Member {
        kind,
        prop: prop.to_string(),
        public,
        line,
    })
}

impl<'a> Visit<'a> for Extractor<'_> {
    fn visit_class(&mut self, class: &Class<'a>) {
        let name = class.id.as_ref().map(|id| id.name.as_str().to_string());
        for el in &class.body.body {
            if let ClassElement::PropertyDefinition(p) = el
                && let Some(class) = query_class(p)
                && let Some(n) = p
                    .key
                    .static_name()
                    .and_then(|n| n.as_str().map(str::to_string))
            {
                self.query_fields.insert(n, class);
            }
        }
        if let Some(n) = &name {
            if let Some(ac) = self.angular_metadata(class, n) {
                self.facts.classes.push(ac);
            }
            self.class_stack.push(n.clone());
        }
        // `extends Base` is a strong reference to Base; visit it outside the
        // self-reference guard is not needed since Base != Self.
        walk::walk_class(self, class);
        if name.is_some() {
            self.class_stack.pop();
        }
    }

    fn visit_decorator(&mut self, it: &Decorator<'a>) {
        self.decorator_depth += 1;
        walk::walk_decorator(self, it);
        self.decorator_depth -= 1;
    }

    fn visit_import_declaration(&mut self, it: &ImportDeclaration<'a>) {
        for spec in it.specifiers.iter().flatten() {
            match spec {
                ImportDeclarationSpecifier::ImportSpecifier(s) => {
                    let imported = s.imported.name().as_str().to_string();
                    let local = s.local.name.as_str().to_string();
                    self.import_sources
                        .insert(local.clone(), js_str(it.source.value));
                    if imported != local {
                        self.aliases.insert(local, imported);
                    }
                }
                // `import Foo from './foo'` uses the default export of that file.
                ImportDeclarationSpecifier::ImportDefaultSpecifier(_) => {
                    self.facts
                        .dynamic_imports
                        .push((js_str(it.source.value), false));
                }
                ImportDeclarationSpecifier::ImportNamespaceSpecifier(_) => {}
            }
        }
    }

    fn visit_identifier_reference(&mut self, it: &IdentifierReference<'a>) {
        self.add_strong(it.name.as_str());
    }

    fn visit_object_property(&mut self, it: &ObjectProperty<'a>) {
        let key = it
            .key
            .static_name()
            .and_then(|n| n.as_str().map(str::to_string));
        match key.as_deref() {
            Some(k) if WEAK_ARRAY_KEYS.contains(&k) && !it.computed => {
                if let Expression::ArrayExpression(arr) = &it.value {
                    for el in &arr.elements {
                        match el.as_expression() {
                            Some(Expression::Identifier(id)) => {
                                let n = id.name.as_str();
                                if !self.is_self(n) {
                                    self.facts.weak_refs.insert(n.to_string());
                                }
                            }
                            // `CoreModule.forRoot(config)`: an import of CoreModule.
                            // Its arguments are still visited as code.
                            Some(Expression::CallExpression(c))
                                if module_with_providers(c).is_some() =>
                            {
                                let n = module_with_providers(c).unwrap_or_default();
                                if !self.is_self(n) {
                                    self.facts.weak_refs.insert(n.to_string());
                                }
                                for arg in &c.arguments {
                                    self.visit_argument(arg);
                                }
                            }
                            Some(e) => self.visit_expression(e),
                            None => {
                                if let ArrayExpressionElement::SpreadElement(s) = el {
                                    self.visit_spread_element(s);
                                }
                            }
                        }
                    }
                    return;
                }
                walk::walk_object_property(self, it);
            }
            // `loadChildren: './x.module#XModule'` (Angular < 8).
            Some("loadChildren") if string_value(&it.value).is_some() => {
                if let Some(s) = string_value(&it.value)
                    && let Some((_, class)) = s.rsplit_once('#')
                {
                    self.add_strong(class.trim());
                }
            }
            Some("component" | "loadComponent") => {
                self.route_depth += 1;
                walk::walk_object_property(self, it);
                self.route_depth -= 1;
            }
            Some("hostDirectives") => {
                if let Expression::ArrayExpression(arr) = &it.value {
                    for el in &arr.elements {
                        match el.as_expression() {
                            Some(Expression::Identifier(id)) => {
                                self.facts
                                    .host_directives
                                    .insert(id.name.as_str().to_string());
                            }
                            Some(Expression::ObjectExpression(o)) => {
                                for p in object_props(o) {
                                    if p.key
                                        .static_name()
                                        .is_some_and(|n| n.as_str() == Some("directive"))
                                        && let Expression::Identifier(id) = &p.value
                                    {
                                        self.facts
                                            .host_directives
                                            .insert(id.name.as_str().to_string());
                                    }
                                }
                            }
                            _ => {}
                        }
                    }
                }
                walk::walk_object_property(self, it);
            }
            Some("template") if self.decorator_depth == 0 => {
                if let Some(t) = string_value(&it.value)
                    && t.contains('<')
                {
                    self.facts.loose_templates.push(t);
                }
                walk::walk_object_property(self, it);
            }
            _ => walk::walk_object_property(self, it),
        }
    }

    fn visit_static_member_expression(&mut self, it: &StaticMemberExpression<'a>) {
        let prop = it.property.name.as_str();
        // `m.FeatureComponent` inside `loadComponent: () => import(..).then(m => m.X)`,
        // or `Ns.SomeService` — treat capitalized member names as references.
        if prop.chars().next().is_some_and(|c| c.is_ascii_uppercase()) {
            self.add_strong(prop);
        }
        if let Expression::StaticMemberExpression(obj) = &it.object {
            // `componentRef.instance.x` and CDK/Material `dialogRef.componentInstance.x`
            if obj.property.name == "instance" || obj.property.name == "componentInstance" {
                self.facts.instance_props.insert(prop.to_string());
            }
        }
        // `this.step.active = true`, `this.steps.first.x`, `this.step()?.x`:
        // resolved in `finish` once every query field of the file is known.
        if let Some(field) = this_field(&it.object) {
            self.field_accesses
                .push((field.to_string(), prop.to_string()));
        }
        walk::walk_static_member_expression(self, it);
    }

    fn visit_call_expression(&mut self, it: &CallExpression<'a>) {
        if let Some(name) = callee_name(&it.callee) {
            let first = it
                .arguments
                .first()
                .and_then(|a| a.as_expression())
                .and_then(string_value);
            if let Some(arg) = first {
                match name {
                    "setInput" | "inputBinding" => {
                        self.facts.dynamic_inputs.insert(arg);
                    }
                    "outputBinding" => {
                        self.facts.dynamic_outputs.insert(arg);
                    }
                    "twoWayBinding" => {
                        self.facts.dynamic_outputs.insert(format!("{arg}Change"));
                        self.facts.dynamic_inputs.insert(arg);
                    }
                    _ => {}
                }
            }
        }
        walk::walk_call_expression(self, it);
    }

    fn visit_import_expression(&mut self, it: &ImportExpression<'a>) {
        if let Some(s) = string_value(&it.source) {
            self.facts.dynamic_imports.push((s, self.route_depth > 0));
        }
        walk::walk_import_expression(self, it);
    }

    // `export { A }` and `export { A } from './a'` are not usages. A bare
    // `export { A }` of an imported name is a re-export (resolved in `finish`).
    fn visit_export_named_declaration(&mut self, it: &ExportNamedDeclaration<'a>) {
        for s in &it.specifiers {
            self.exported_locals
                .push(s.local.name().as_str().to_string());
        }
    }

    fn visit_ts_interface_declaration(&mut self, it: &TSInterfaceDeclaration<'a>) {
        let mut members = Vec::new();
        for sig in &it.body.body {
            let key = match sig {
                TSSignature::TSPropertySignature(p) => p.key.static_name(),
                TSSignature::TSMethodSignature(m) => m.key.static_name(),
                _ => None,
            };
            if let Some(k) = key {
                members.push(k.as_str().unwrap_or_default().to_string());
            }
        }
        self.facts.interfaces.push(InterfaceFacts {
            name: it.id.name.as_str().to_string(),
            members,
            extends: it
                .extends
                .iter()
                .filter_map(|h| type_name(&h.type_name))
                .collect(),
        });
        walk::walk_ts_interface_declaration(self, it);
    }

    fn visit_export_from_declaration(&mut self, it: &ExportFromDeclaration<'a>) {
        self.facts.reexports.push(js_str(it.source.value));
    }

    fn visit_export_all_declaration(&mut self, it: &ExportAllDeclaration<'a>) {
        self.facts.reexports.push(js_str(it.source.value));
    }

    fn visit_export_default_declaration(&mut self, it: &ExportDefaultDeclaration<'a>) {
        match &it.declaration {
            ExportDefaultDeclarationKind::ClassDeclaration(c) => {
                self.visit_class(c);
                if let Some(id) = &c.id {
                    let n = id.name.as_str();
                    if let Some(ac) = self.facts.classes.iter_mut().find(|a| a.name == n) {
                        ac.is_default_export = true;
                    }
                }
            }
            other => {
                if let Some(Expression::Identifier(id)) = other.as_expression() {
                    let n = id.name.as_str().to_string();
                    if let Some(ac) = self.facts.classes.iter_mut().find(|a| a.name == n) {
                        ac.is_default_export = true;
                    }
                    return;
                }
                walk::walk_export_default_declaration(self, it);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(src: &str) -> FileFacts {
        extract(Path::new("/w/src/app/x.component.ts"), src)
    }

    #[test]
    fn extracts_component_metadata_and_members() {
        let f = run(r#"
import { Component, Input, Output, EventEmitter, input, output, model } from '@angular/core';
@Component({
  selector: 'app-card',
  templateUrl: './card.html',
  imports: [ButtonComponent, DatePipe],
  providers: [{ provide: NG_VALUE_ACCESSOR, useExisting: forwardRef(() => CardComponent), multi: true }],
  inputs: ['legacy', 'inner: outerName'],
})
export class CardComponent extends BaseCard {
  @Input() title = '';
  @Input('aliasName') renamed = '';
  @Input({ alias: 'objAlias', required: true }) obj!: string;
  @Output() closed = new EventEmitter<void>();
  size = input<'sm' | 'lg'>('sm');
  user = input.required<User>({ alias: 'person' });
  value = model(0);
  picked = output<string>();
  private svc = inject(UserService);
  @Input() set disabled(v: boolean) {}
}
"#);
        let c = &f.classes[0];
        assert_eq!(c.kind, Kind::Component);
        assert_eq!(c.selector.as_deref(), Some("app-card"));
        assert_eq!(c.parent.as_deref(), Some("BaseCard"));
        assert!(matches!(&c.template, Some(TemplateSource::Url(p)) if p.ends_with("card.html")));
        let m: Vec<(MemberKind, &str, &str)> = c
            .members
            .iter()
            .map(|m| (m.kind, m.prop.as_str(), m.public.as_str()))
            .collect();
        assert!(m.contains(&(MemberKind::Input, "legacy", "legacy")));
        assert!(m.contains(&(MemberKind::Input, "inner", "outerName")));
        assert!(m.contains(&(MemberKind::Input, "title", "title")));
        assert!(m.contains(&(MemberKind::Input, "renamed", "aliasName")));
        assert!(m.contains(&(MemberKind::Input, "obj", "objAlias")));
        assert!(m.contains(&(MemberKind::Output, "closed", "closed")));
        assert!(m.contains(&(MemberKind::Input, "size", "size")));
        assert!(m.contains(&(MemberKind::Input, "user", "person")));
        assert!(m.contains(&(MemberKind::Model, "value", "value")));
        assert!(m.contains(&(MemberKind::Output, "picked", "picked")));
        assert!(m.contains(&(MemberKind::Input, "disabled", "disabled")));

        // imports array entries are weak; inject() and extends are strong;
        // the class's own forwardRef is ignored.
        assert!(f.weak_refs.contains("ButtonComponent"));
        assert!(!f.strong_refs.contains("ButtonComponent"));
        assert!(f.strong_refs.contains("UserService"));
        assert!(f.strong_refs.contains("BaseCard"));
        assert!(f.strong_refs.contains("NG_VALUE_ACCESSOR"));
        assert!(!f.strong_refs.contains("CardComponent"));
    }

    #[test]
    fn props_accessed_through_view_and_content_queries() {
        let f = run(r#"
import { Step as AliasedStep } from './step';
@Component({ selector: 'app-x', template: '' })
export class X {
  @ViewChild(Step) one!: Step;
  @ViewChild('ref', { static: true }) two?: Step;
  @ViewChildren(Step) many!: QueryList<Step>;
  @ContentChild(Step) projected!: Step;
  @ContentChildren('ref') projectedMany!: QueryList<Step>;
  sig = viewChild(Step);
  sigRequired = viewChild.required<Step>('ref');
  sigMany = viewChildren(Step);
  content = contentChild.required(Step);
  @ViewChild(Step, { read: Other }) readOption!: Other;
  aliased = viewChild(AliasedStep);
  @ViewChild('ref') untyped;
  plain = { notQuery: 1 };
  run() {
    this.one.a = 1;
    this.two?.b.subscribe();
    this.many.first.c = 1;
    this.many.last.d = 1;
    this.many.get(0).e = 1;
    this.projected.f = 1;
    this.projectedMany.first.g = 1;
    this.sig()?.h;
    this.sigRequired().i.set(1);
    this.sigMany()[0].j = 1;
    this.content().k = 1;
    this.readOption.viaRead = 1;
    this.aliased().viaAlias = 1;
    this.untyped.unknownClass = 1;
    this.plain.notQuery = 2;
    this.sig(1).notACall = 1;
    this.elsewhere.declaredInAnotherFile = 1;
  }
}"#);
        let has = |class: &str, prop: &str| {
            f.query_props
                .contains(&(class.to_string(), prop.to_string()))
        };
        for p in [
            "a", "b", "c", "d", "e", "f", "g", "h", "i", "j", "k", "viaAlias",
        ] {
            assert!(has("Step", p), "missing Step.{p}");
        }
        assert!(has("Other", "viaRead"));
        assert!(!has("Step", "viaRead"));
        for p in [
            "unknownClass",
            "notQuery",
            "notACall",
            "declaredInAnotherFile",
            "subscribe",
        ] {
            assert!(
                !f.query_props.iter().any(|(_, q)| q == p),
                "should not contain {p}"
            );
        }
    }

    #[test]
    fn ngmodule_imports_exports_and_lazy_loading() {
        let f = run(r#"
import { SharedModule as Shared } from './shared';
const routes = [{ path: 'old', loadChildren: './old/old.module#OldModule' }];
@NgModule({
  imports: [Shared, CoreModule.forRoot({ apiUrl: API_URL }), RouterModule.forChild(routes), ...EXTRA],
  exports: [WidgetsModule, FeatureModule],
})
export class FeatureModule {}
"#);
        let m = &f.classes[0];
        assert_eq!(m.kind, Kind::NgModule);
        assert_eq!(
            m.imports,
            vec!["SharedModule", "CoreModule", "RouterModule"]
        );
        assert_eq!(m.exports, vec!["WidgetsModule"]); // its own name is left out
        // `X.forRoot()` is an import, not a code reference; its arguments are code.
        assert!(f.weak_refs.contains("CoreModule"));
        assert!(!f.strong_refs.contains("CoreModule"));
        assert!(f.strong_refs.contains("API_URL"));
        assert!(f.strong_refs.contains("EXTRA"));
        assert!(f.strong_refs.contains("OldModule"));
    }

    #[test]
    fn routes_and_dynamic_usage() {
        let f = run(r#"
export const routes: Routes = [
  { path: '', component: HomeComponent },
  { path: 'a', loadComponent: () => import('./a/a.component').then(m => m.AComponent) },
  { path: 'b', loadComponent: () => import('./b/b.component') },
  { path: 'c', canActivate: [AuthGuard], loadChildren: () => import('./c/routes') },
];
export { Reexported } from './x';
export * from './y';
function open(vcr) {
  const ref = vcr.createComponent(DialogComponent);
  ref.setInput('heading', 'Hi');
  ref.instance.confirmed.subscribe();
  dialogRef.componentInstance.saved.subscribe();
  createComponent(Other, { bindings: [inputBinding('mode', () => 1), outputBinding('done', () => {})] });
}
"#);
        assert!(f.routed.contains("HomeComponent"));
        assert!(f.routed.contains("AComponent"));
        assert!(f.strong_refs.contains("AComponent"));
        assert!(f.strong_refs.contains("AuthGuard"));
        assert!(!f.strong_refs.contains("Reexported"));
        assert_eq!(f.reexports, vec!["./x", "./y"]);
        assert!(
            f.dynamic_imports
                .contains(&("./b/b.component".to_string(), true))
        );
        assert!(
            f.dynamic_imports
                .contains(&("./c/routes".to_string(), false))
        );
        assert!(f.dynamic_inputs.contains("heading"));
        assert!(f.dynamic_inputs.contains("mode"));
        assert!(f.dynamic_outputs.contains("done"));
        assert!(f.instance_props.contains("confirmed"));
        assert!(f.instance_props.contains("saved"));
        assert!(f.strong_refs.contains("DialogComponent"));
    }

    #[test]
    fn import_aliases_and_story_templates() {
        let f = run(r#"
import { SendAddEditComponent as SendV2 } from './send';
import { PremiumComponent as BasePremium } from '@lib/premium';
export const routes = [{ path: 'send', component: SendV2 }];
@Component({ selector: 'app-premium-v2', template: '<p>v2</p>' })
export class PremiumV2 extends BasePremium {}
export const story = { render: () => ({ template: '<bit-tab-link label="x"></bit-tab-link>' }) };
"#);
        assert!(f.strong_refs.contains("SendAddEditComponent"));
        assert!(f.routed.contains("SendAddEditComponent"));
        assert!(f.strong_refs.contains("PremiumComponent"));
        assert_eq!(f.classes[0].parent.as_deref(), Some("PremiumComponent"));
        assert_eq!(
            f.loose_templates,
            vec!["<bit-tab-link label=\"x\"></bit-tab-link>"]
        );
    }

    #[test]
    fn default_export_and_pipe() {
        let f = run(r#"
@Pipe({ name: 'timeAgo' })
export default class TimeAgoPipe implements PipeTransform { transform(v) { return v; } }
"#);
        let c = &f.classes[0];
        assert_eq!(c.kind, Kind::Pipe);
        assert_eq!(c.pipe_name.as_deref(), Some("timeAgo"));
        assert!(c.is_default_export);
    }

    #[test]
    fn spec_file_names() {
        for name in [
            "a.spec.ts",
            "a_spec.ts",
            "a.perf-spec.ts",
            "a.e2e-spec.ts",
            "a_test.ts",
        ] {
            assert!(is_test_file(Path::new(name)), "{name}");
        }
        for name in ["src/test/stub.component.ts", "lib/testing/fake.ts"] {
            assert!(is_test_file(Path::new(name)), "{name}");
        }
        for name in [
            "a.component.ts",
            "inspect.ts",
            "latest.ts",
            "spec.ts",
            "src/attest/a.ts",
        ] {
            assert!(!is_test_file(Path::new(name)), "{name}");
        }
    }

    #[test]
    fn import_then_export_and_interfaces() {
        let f = run(r#"
import { A, B as Local } from './a';
import { Unrelated } from './u';
export { A, Local as B };
export interface Opt extends Base { disabled: boolean; focus(): void; }
@Directive({ selector: '[x]' })
export class X implements Opt, ns.Other {}
"#);
        assert_eq!(f.reexports, vec!["./a"]);
        assert_eq!(f.interfaces[0].name, "Opt");
        assert_eq!(f.interfaces[0].members, vec!["disabled", "focus"]);
        assert_eq!(f.interfaces[0].extends, vec!["Base"]);
        assert_eq!(f.classes[0].implements, vec!["Opt", "Other"]);
    }
}
