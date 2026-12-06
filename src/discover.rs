use globset::{Glob, GlobSet, GlobSetBuilder};
use ignore::WalkBuilder;
use std::path::{Path, PathBuf};

const SKIP_DIRS: &[&str] = &[
    "node_modules",
    "dist",
    ".angular",
    ".nx",
    "out-tsc",
    "coverage",
    "tmp",
    ".git",
    ".cache",
];

#[derive(Debug, Default)]
pub struct Files {
    pub ts: Vec<PathBuf>,
    pub html: Vec<PathBuf>,
    pub ng_packages: Vec<PathBuf>,
}

pub fn build_globset(patterns: &[String]) -> anyhow::Result<GlobSet> {
    let mut b = GlobSetBuilder::new();
    for p in patterns {
        b.add(Glob::new(p)?);
        // Let `src/legacy` also match everything below it.
        if !p.contains('*') {
            b.add(Glob::new(&format!("{}/**", p.trim_end_matches('/')))?);
        }
    }
    Ok(b.build()?)
}

pub fn discover(root: &Path, ignore: &GlobSet) -> Files {
    let mut files = Files::default();
    let walker = WalkBuilder::new(root)
        .hidden(true)
        .git_ignore(true)
        .require_git(false)
        .filter_entry(|e| {
            let name = e.file_name().to_string_lossy();
            !(e.file_type().is_some_and(|t| t.is_dir()) && SKIP_DIRS.contains(&name.as_ref()))
        })
        .build();

    for entry in walker.flatten() {
        if !entry.file_type().is_some_and(|t| t.is_file()) {
            continue;
        }
        let path = entry.into_path();
        let rel = path.strip_prefix(root).unwrap_or(&path);
        if ignore.is_match(rel) {
            continue;
        }
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_default();
        if name.ends_with(".d.ts") {
            continue;
        }
        if name.ends_with(".ts") {
            files.ts.push(path);
        } else if name.ends_with(".html") {
            files.html.push(path);
        } else if name == "ng-package.json" {
            files.ng_packages.push(path);
        }
    }
    files.ts.sort();
    files.html.sort();
    files
}

/// Resolve a relative module specifier the way TypeScript would for a
/// source file: `./x` → `./x.ts` or `./x/index.ts`.
pub fn resolve_relative(from_file: &Path, spec: &str) -> Option<PathBuf> {
    if !spec.starts_with('.') {
        return None;
    }
    // ESM-style specifiers (`./x.js`) point at `./x.ts`.
    let spec = spec.strip_suffix(".js").unwrap_or(spec);
    let base = from_file.parent()?.join(spec);
    let candidates = [
        PathBuf::from(format!("{}.ts", base.display())),
        base.join("index.ts"),
        base.clone(),
    ];
    candidates
        .into_iter()
        .find(|c| c.is_file())
        .map(|p| normalize(&p))
}

pub fn normalize(p: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for c in p.components() {
        match c {
            std::path::Component::ParentDir => {
                out.pop();
            }
            std::path::Component::CurDir => {}
            other => out.push(other.as_os_str()),
        }
    }
    out
}
