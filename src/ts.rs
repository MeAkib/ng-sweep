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

pub fn is_test_file(path: &Path) -> bool {
    let s = path.to_string_lossy().replace('\\', "/");
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_default();
    name.ends_with(".spec.ts")
        || name.ends_with(".test.ts")
        || name.ends_with(".cy.ts")
        || name.ends_with(".e2e-spec.ts")
        || name.ends_with(".po.ts")
        || name == "test-setup.ts"
        || name == "test.ts"
        || s.contains("/e2e/")
        || s.contains("/cypress/")
        || s.contains("/__tests__/")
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
            is_test: is_test_file(path),
            is_story: path.to_string_lossy().ends_with(".stories.ts"),
            parse_errors: ret.diagnostics.len(),
            ..Default::default()
        },
        class_stack: Vec::new(),
        route_depth: 0,
        decorator_depth: 0,
        aliases: HashMap::new(),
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

    // `export { A }` and `export { A } from './a'` are not usages.
    fn visit_export_named_declaration(&mut self, _it: &ExportNamedDeclaration<'a>) {}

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
}
