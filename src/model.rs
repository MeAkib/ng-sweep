use serde::Serialize;
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Component,
    Directive,
    Pipe,
    Injectable,
    NgModule,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MemberKind {
    Input,
    Output,
    /// `model()` — an input plus an implicit `<name>Change` output.
    Model,
}

#[derive(Debug, Clone)]
pub struct Member {
    pub kind: MemberKind,
    /// Class property name.
    pub prop: String,
    /// Public (template) name — the alias if one is set.
    pub public: String,
    pub line: u32,
}

#[derive(Debug, Clone)]
pub enum TemplateSource {
    Inline(String),
    Url(PathBuf),
}

#[derive(Debug, Clone)]
pub struct AngularClass {
    pub name: String,
    pub kind: Kind,
    pub file: PathBuf,
    pub line: u32,
    pub selector: Option<String>,
    pub pipe_name: Option<String>,
    pub template: Option<TemplateSource>,
    pub members: Vec<Member>,
    /// Name of the class this one `extends`, if any.
    pub parent: Option<String>,
    /// Names of the interfaces in the `implements` clause.
    pub implements: Vec<String>,
    /// Class names listed in the decorator's `imports` array. `X.forRoot()`
    /// and `X.forChild()` count as `X`.
    pub imports: Vec<String>,
    /// Class names listed in the decorator's `exports` array (NgModules).
    pub exports: Vec<String>,
    pub is_default_export: bool,
}

/// A TypeScript `interface` declaration: its member names and the
/// interfaces it extends. Used to keep inputs that an interface requires.
#[derive(Debug, Clone)]
pub struct InterfaceFacts {
    pub name: String,
    pub members: Vec<String>,
    pub extends: Vec<String>,
}

/// Everything extracted from one TypeScript file.
#[derive(Debug, Default)]
pub struct FileFacts {
    pub path: PathBuf,
    pub is_test: bool,
    /// Storybook file: its references count, but its own demo classes are never reported.
    pub is_story: bool,
    pub classes: Vec<AngularClass>,
    pub interfaces: Vec<InterfaceFacts>,
    /// Identifiers used as real code references (inject(), `new`, types,
    /// route configs, `bootstrapApplication`, `extends`, ...).
    pub strong_refs: HashSet<String>,
    /// Identifiers that only appear as bare entries of `imports`,
    /// `declarations`, `exports` or `providers` arrays. These make a class
    /// *available*, not *used*.
    pub weak_refs: HashSet<String>,
    /// Classes referenced from a route's `component` / `loadComponent`.
    /// Their inputs may be set by the router (`withComponentInputBinding`).
    pub routed: HashSet<String>,
    /// Classes listed in some `hostDirectives`.
    pub host_directives: HashSet<String>,
    /// Input names set programmatically: `setInput('x')`, `inputBinding('x')`.
    pub dynamic_inputs: HashSet<String>,
    /// Output names bound programmatically: `outputBinding('x')`.
    pub dynamic_outputs: HashSet<String>,
    /// Property names accessed through `<ref>.instance.<prop>`.
    pub instance_props: HashSet<String>,
    /// `(queried class, property)` for every property accessed through a view
    /// or content query field: `@ViewChild(X) x; this.x.prop`,
    /// `viewChild(X)` + `this.x().prop`, ...
    pub query_props: HashSet<(String, String)>,
    /// Relative specifiers of `import('...')` expressions, with a flag that is
    /// true when the import is inside a route `loadComponent`.
    pub dynamic_imports: Vec<(String, bool)>,
    /// Specifiers of `export * from` / `export { } from`.
    pub reexports: Vec<String>,
    /// `template:` strings outside Angular decorators (e.g. Storybook
    /// `render: () => ({ template: '<my-cmp [x]="1" />' })`).
    pub loose_templates: Vec<String>,
    pub parse_errors: usize,
}

/// Lookup tables built from all files, used by the rules.
#[derive(Debug, Default)]
pub struct Index {
    pub strong_refs: HashSet<String>,
    pub routed: HashSet<String>,
    pub host_directives: HashSet<String>,
    pub dynamic_inputs: HashSet<String>,
    pub dynamic_outputs: HashSet<String>,
    pub instance_props: HashSet<String>,
    pub query_props: HashSet<(String, String)>,
    /// parent class name -> child class names
    pub children: HashMap<String, Vec<String>>,
}
