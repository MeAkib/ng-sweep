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
| Reads Angular templates | ❌ (the Angular plugin reads `angular.json` and `styleUrl`, not templates) | partly | ✅ | ✅ |
| Unused components / directives / pipes / services | ❌ | ✅ | ❌ | ✅ |
| Unused **inputs / outputs** (per-element selector matching) | ❌ | ❌ | ❌ | ✅ |
| Unused standalone `imports` | ❌ | ❌ | ✅ NG8113 (v19+) | ❌ deliberately left out |

Use it **next to** knip, not instead of it. knip finds unused files and dependencies, and ng-sweep finds unused Angular code. Unused standalone imports are already reported by the compiler (`unusedStandaloneImports`, NG8113), and `ng g @angular/core:cleanup-unused-imports` removes them, so ng-sweep doesn't duplicate that check.

## Install & run

```bash
npx ng-sweep path/to/workspace    # prebuilt binary, no Rust needed (after the first npm release)
```

Or build from source:

```bash
cargo install --path .          # or: cargo build --release
ng-sweep path/to/workspace
```

The npm package is a small launcher. The binary comes from an optional dependency for your platform (Linux x64/arm64 with glibc 2.28 or later, Alpine x64, macOS x64/arm64, Windows x64).

```
Options:
  --format <text|json>     Output format [default: text]
  --rules <list>           unused-component,unused-directive,unused-pipe,
                           unused-injectable,unused-input,unused-output
  --ignore <glob>          Skip files/folders (repeatable), e.g. --ignore 'src/legacy'
  --test-pattern <glob>    Treat extra files as tests (repeatable), e.g.
                           --test-pattern '**/test_cases/**'
  --why <symbol>           Explain one verdict: --why UserCard or --why UserCard.size
  --include-public-api     Also check classes exported from library public APIs
  --no-exit-code           Exit 0 even when issues are found
```

Exit codes: `0` no issues · `1` issues found · `2` error. That makes it easy to use as a CI gate.

## Why was this reported (or not)?

`--why` prints the evidence for one class, or for one input or output:

```
$ ng-sweep . --why UserCardComponent.size
UserCardComponent · component · src/app/users/user-card.component.ts:6
  selector: app-user-card
  verdict: not reported as unused
  code references that count as usage: none
  only listed in imports/declarations/providers (does not count) (1):
    src/app/app.component.ts
  referenced from test files (does not count): none
  templates where the selector matches (1):
    src/app/app.component.html · 1 element(s)
  inputs and outputs:
    input size · line 8 · REPORTED: no template binds it
```

Use it before you delete something, and when you think a finding is wrong. A wrong finding plus its `--why` output is a complete bug report.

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
- **Ignored as usage:** test files (see below), barrel re-exports (`export * from`), a class's own decorator (`forwardRef(() => Self)` in a CVA provider), and a component that only renders itself (recursive trees).
- **Test files** never count as usage, and classes declared in them are never reported. A file is a test when its name ends in `.spec.ts`, `_spec.ts`, `-spec.ts`, `.test.ts`, `_test.ts`, `.cy.ts` or `.po.ts`, or when it is inside a `test/`, `tests/`, `testing/`, `e2e/`, `cypress/` or `__tests__/` folder below the workspace root. Add your own with `--test-pattern`.
- **Interfaces:** an input or output whose name is a member of an interface the class `implements` is part of a contract and is not reported (for example `disabled` for the CDK's `Highlightable`). Members are read from interfaces declared in the project and from a short list of well-known library interfaces. If the interface comes from a library ng-sweep does not know, the members of that class are not checked, and the summary says how many were skipped.
- **Import aliases are resolved:** `import { A as B }` followed by a use of `B` counts as a use of `A`, including `extends B`.
- **Routes:** `component: X`, `loadComponent: () => import(…).then(m => m.X)` and default-export `loadComponent: () => import('./x')` all count as usage. Inputs of routed components are **not** checked, because `withComponentInputBinding()` can set them.
- **Dynamic creation:** names passed to `setInput('x')`, `inputBinding('x')`, `outputBinding('x')` and `twoWayBinding('x')`, and properties accessed through `ref.instance.x` or `dialogRef.componentInstance.x`, count as bound.
- **Inheritance:** inputs declared on a base class are credited when a subclass's element binds them.
- **Host directives:** inputs and outputs of directives used in `hostDirectives` are not checked.
- **Libraries:** classes reachable from a library entry point (`ng-package.json` → `lib.entryFile`, or any `public-api.ts` / `public_api.ts`) are public API. Re-exports are followed through `export * from`, `export { X } from` and `import { X }` followed by `export { X }`. These classes are skipped unless you pass `--include-public-api`.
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

## Releasing

1. Set `version` in `Cargo.toml`, run `cargo build` to update `Cargo.lock`, and commit both.
2. `git tag v<version> && git push origin v<version>`.

The `Release` workflow checks that the tag matches `Cargo.toml`, then tests and builds on six targets, creates one npm package per platform plus the `ng-sweep` launcher (`scripts/npm-pack.mjs`), and publishes them. It uses npm [trusted publishing](https://docs.npmjs.com/trusted-publishers), so there is no npm token to store. If publishing fails halfway, re-run the failed job: versions that are already on npm are skipped.

To build the packages without publishing, start the workflow by hand (Actions → Release → Run workflow). They are in the run's `npm-packages` artifact.

### First release

npm accepts a trusted publisher only for a package that already exists, so publish the first version yourself:

1. Start the `Release` workflow by hand, then download and unzip its `npm-packages` artifact.
2. In that folder, publish the six platform packages:

   ```bash
   npm login
   for f in ng-sweep-{linux,darwin,win32}-*.tgz; do npm publish "./$f"; done
   ```

   npm prints `+ <package>@<version>` for each one that worked. If any failed, fix the cause and run the loop again. npm refuses the ones that are already published, which is harmless.

3. Once all six are published, publish the launcher. It goes last because it installs one of them:

   ```bash
   npm publish ./ng-sweep-[0-9]*.tgz
   ```

4. Just before you tag the next version, allow the workflow to publish each package. npm drops this permission if it isn't used within 2 days. This needs npm 11.15 or later, and the pause avoids npm's rate limit.

   ```bash
   for p in ng-sweep ng-sweep-{linux-x64-gnu,linux-arm64-gnu,linux-x64-musl,darwin-x64,darwin-arm64,win32-x64}; do
     npm trust github "$p" --repo MeAkib/ng-sweep --file release.yml --allow-publish --yes
     sleep 2
   done
   ```

To test the packaging locally: `cargo build --release`, then `node scripts/npm-pack.mjs platform darwin-arm64 target/release/ng-sweep` (use your own platform) and `node scripts/npm-pack.mjs main`. The packages are written to `npm/dist`.

## License

MIT
