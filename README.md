# ng-sweep

Find unused Angular code across a whole workspace, fast:

- **unused components, directives and pipes**: never matched by any template selector or pipe usage, and never referenced in code
- **unused inputs and outputs**: the component is used, but no template ever binds that input or listens to that output
- **unused injectables**: provided, but never injected

It is a single Rust binary built on the [oxc](https://oxc.rs) TypeScript parser. It scans a 7,500-file monorepo in about 0.3 s, so it can run on every CI build.

```
$ ng-sweep .
Unused components (1)
  VerifyBankAccountComponent  apps/web/src/app/billing/payment/components/verify-bank-account.component.ts:38  selector 'app-verify-bank-account' matches no template and the class is not referenced

Unused inputs (2)
  PopOutComponent.show       apps/browser/src/platform/popup/components/pop-out.component.ts:24  input is never bound where PopOutComponent is used
  VerticalStep.applyBorder   apps/web/src/app/billing/trial-initiation/vertical-stepper/vertical-step.component.ts:20  input is never bound where VerticalStep is used

✖ 48 issues · 7574 TS files (1921 test files skipped) · 1754 templates · 22635 elements · 1624 Angular classes · 0.30s
```

## Why another tool?

| | knip | ngx-unused | Angular compiler | **ng-sweep** |
|---|---|---|---|---|
| Unused files / exports / deps | ✅ | – | – | – |
| Reads Angular templates | ❌ (the Angular plugin only reads `angular.json`) | partly | ✅ | ✅ |
| Unused components / directives / pipes / services | ❌ | ✅ | ❌ | ✅ |
| Unused **inputs / outputs** (per-element selector matching) | ❌ | ❌ | ❌ | ✅ |
| Unused standalone `imports` | ❌ | ❌ | ✅ NG8113 (v19+) | ❌ deliberately left out |

Use it **next to** knip, not instead of it. knip finds unused files and dependencies, and ng-sweep finds unused Angular code. Unused standalone imports are already reported by the compiler (`unusedStandaloneImports`, NG8113), and `ng g @angular/core:cleanup-unused-imports` removes them, so ng-sweep doesn't duplicate that check.

## Install & run

```bash
cargo install --path .          # or: cargo build --release
ng-sweep path/to/workspace
```

```
Options:
  --format <text|json>     Output format [default: text]
  --rules <list>           unused-component,unused-directive,unused-pipe,
                           unused-injectable,unused-input,unused-output
  --ignore <glob>          Skip files/folders (repeatable), e.g. --ignore 'src/legacy'
  --include-public-api     Also check classes exported from library public APIs
  --no-exit-code           Exit 0 even when issues are found
```

Exit codes: `0` no issues · `1` issues found · `2` error. That makes it easy to use as a CI gate.

## How it works

1. **Discover** `.ts` and `.html` files (respects `.gitignore`, skips `node_modules`, `dist`, `.angular`, …).
2. **Parse TypeScript with oxc** (in parallel). For each file, extract:
   - `@Component` / `@Directive` / `@Pipe` / `@Injectable` metadata: selector, pipe name, inline template or `templateUrl`, and the `extends` parent;
   - inputs and outputs in every form: `@Input()` / `@Output()` (with alias or options object, including setters), `inputs: ['a: b']` metadata, `input()`, `input.required()`, `model()`, `output()` and `outputFromObservable()`;
   - references, classified as **strong** or **weak** (see below).
3. **Scan templates.** A small, purpose-built scanner (not a full Angular parser) records every element with its bindings, classified as static, `[prop]`, `(event)` or `[(two-way)]`. It expands structural directives the way the compiler does (`*ngFor="let x of xs; trackBy: f"` becomes `<ng-template ngFor [ngForOf] [ngForTrackBy]>`), and collects pipe names from interpolations, bindings and `@if` / `@for` / `@let` blocks.
4. **Match selectors.** Angular selectors (`button[mat-button]`, `[appFoo]:not([bar])`, `.cls`, lists) are parsed and matched against each element through an index keyed by element, attribute and class, as in Angular's `SelectorMatcher`. The matcher then records which inputs and outputs each matched element binds.
5. **Apply the rules.**

## Accuracy: conservative by design

A dead-code tool is only useful if you can trust it. When ng-sweep can't prove something is unused, it stays silent.

- **Strong vs weak references.** Appearing in `imports`, `declarations`, `exports` or `providers` only makes a class *available*. Real usage is everything else: `inject(X)`, constructor types, `extends`, `bootstrapApplication`, route configs, `createComponent(X)`, `useClass: X`, guards in `canActivate`, and so on.
- **Ignored as usage:** test files (`*.spec.ts`, `e2e/`, `cypress/`, …), barrel re-exports (`export * from`), a class's own decorator (`forwardRef(() => Self)` in a CVA provider), and a component that only renders itself (recursive trees).
- **Import aliases are resolved:** `import { A as B }` followed by a use of `B` counts as a use of `A`, including `extends B`.
- **Routes:** `component: X`, `loadComponent: () => import(…).then(m => m.X)` and default-export `loadComponent: () => import('./x')` all count as usage. Inputs of routed components are **not** checked, because `withComponentInputBinding()` can set them.
- **Dynamic creation:** names passed to `setInput('x')`, `inputBinding('x')`, `outputBinding('x')` and `twoWayBinding('x')`, and properties accessed through `ref.instance.x` or `dialogRef.componentInstance.x`, count as bound.
- **Inheritance:** inputs declared on a base class are credited when a subclass's element binds them.
- **Host directives:** inputs and outputs of directives used in `hostDirectives` are not checked.
- **Libraries:** classes reachable from a library entry point (`ng-package.json` → `lib.entryFile`, or any `public-api.ts`) are public API and are skipped unless you pass `--include-public-api`.
- **Storybook:** `template:` strings in stories count as template usage, and demo classes declared inside `*.stories.ts` are never reported.
- **Name collisions:** resolution is by class name. If two classes share a name, a reference marks both as used. This can only *hide* findings, never invent them.

## Tested on real projects

I checked the findings on four open-source codebases by hand, and with an independent text search over every template (including spec files) for each reported input and output:

| Project | TS files | Time | Findings | Notes |
|---|---|---|---|---|
| angular-realworld-example-app | 50 | <0.01 s | 0 | clean |
| akveo/ngx-admin (NgModule era) | 241 | 0.01 s | 8 | all 8 are real unused inputs |
| bitwarden/clients | 7,574 | 0.30 s | 48 | every sampled finding was real; no input/output finding is bound anywhere |
| angular/components (with `--ignore src/components-examples`) | 1,798 | 0.10 s | 4 | all 4 are real |

Two false-positive classes found during this testing were fixed, with regression tests: aliased imports, and Storybook templates.

## Known limitations

- **Generated code.** Code that is only referenced from code generated at build time can't be seen. angular/components' docs examples are an example. Use `--ignore`.
- **No type information.** Setting an input through a typed reference, such as `@ViewChild(Foo) foo; this.foo.size = 'lg'`, is not detected, so such an input can be reported as unused. `componentRef.instance.x` and `dialogRef.componentInstance.x` *are* handled.
- **Selectors used outside Angular templates**, such as `document.createElement('app-x')` or Angular Elements, are not tracked.
- **No `tsconfig` path resolution.** References are matched by name, conservatively (see above).
- NgModules themselves are not reported yet.

## Development

```bash
cargo test     # unit tests + an end-to-end fixture workspace with known answers
cargo clippy --all-targets
```

`tests/fixtures/workspace` is a small Angular app with one scenario per rule and one per "must not report" case. The end-to-end test asserts that the exact set of findings matches.

Source layout: `ts.rs` (oxc extraction) · `template.rs` (template scanner) · `selector.rs` (selector parsing and matching) · `analyze.rs` (cross-file analysis and rules) · `discover.rs` · `report.rs` · `main.rs` (CLI).

## License

MIT
