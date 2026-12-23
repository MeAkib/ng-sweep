// Builds the npm packages in npm/dist from compiled binaries.
//
//   node scripts/npm-pack.mjs platform <target> <path-to-binary>
//   node scripts/npm-pack.mjs main
//
// `platform` creates one binary package (for example ng-sweep-linux-x64-gnu)
// in npm/dist/ng-sweep-<target>, whatever its package name.
// `main` creates the `ng-sweep` launcher package, which lists every platform
// package as an optional dependency. The version always comes from Cargo.toml.
import { chmodSync, copyFileSync, mkdirSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';

const root = join(dirname(fileURLToPath(import.meta.url)), '..');
const dist = join(root, 'npm', 'dist');

// npm package suffix -> what npm needs to pick the right package.
// `name` overrides the package name, which is ng-sweep-<suffix> by default.
export const TARGETS = {
  'linux-x64-gnu': { os: 'linux', cpu: 'x64', libc: 'glibc', rust: 'x86_64-unknown-linux-gnu' },
  'linux-arm64-gnu': { os: 'linux', cpu: 'arm64', libc: 'glibc', rust: 'aarch64-unknown-linux-gnu' },
  'linux-x64-musl': { os: 'linux', cpu: 'x64', libc: 'musl', rust: 'x86_64-unknown-linux-musl' },
  'darwin-x64': { os: 'darwin', cpu: 'x64', rust: 'x86_64-apple-darwin' },
  'darwin-arm64': { os: 'darwin', cpu: 'arm64', rust: 'aarch64-apple-darwin' },
  // npm's spam check refused the name ng-sweep-win32-x64.
  'win32-x64': { os: 'win32', cpu: 'x64', rust: 'x86_64-pc-windows-msvc', name: '@meakib/ng-sweep-win32-x64' },
};

const cargo = readFileSync(join(root, 'Cargo.toml'), 'utf8');
const version = /^version\s*=\s*"([^"]+)"/m.exec(cargo)?.[1];
if (!version) throw new Error('could not read the version from Cargo.toml');
const repoUrl = /^repository\s*=\s*"([^"]+)"/m.exec(cargo)?.[1];
// npm provenance checks this against the repository the workflow runs in.
const repository = repoUrl ? { type: 'git', url: `git+${repoUrl.replace(/\.git$/, '')}.git` } : undefined;

const packageName = target => TARGETS[target].name ?? `ng-sweep-${target}`;

const writeJson = (file, data) => writeFileSync(file, `${JSON.stringify(data, null, 2)}\n`);

function platform(target, binary) {
  const t = TARGETS[target];
  if (!t) throw new Error(`unknown target "${target}". Known: ${Object.keys(TARGETS).join(', ')}`);
  if (!binary) throw new Error('missing path to the compiled binary');
  const name = packageName(target);
  const dir = join(dist, `ng-sweep-${target}`);
  rmSync(dir, { recursive: true, force: true });
  mkdirSync(dir, { recursive: true });
  const file = t.os === 'win32' ? 'ng-sweep.exe' : 'ng-sweep';
  copyFileSync(binary, join(dir, file));
  chmodSync(join(dir, file), 0o755);
  copyFileSync(join(root, 'LICENSE'), join(dir, 'LICENSE'));
  writeFileSync(
    join(dir, 'README.md'),
    `# ${name}\n\nPrebuilt ng-sweep binary for ${t.os} ${t.cpu}${t.libc ? ` (${t.libc})` : ''}. Install \`ng-sweep\` instead; it picks the right binary.\n`
  );
  writeJson(join(dir, 'package.json'), {
    name,
    version,
    description: `ng-sweep binary for ${t.os} ${t.cpu}${t.libc ? ` (${t.libc})` : ''}`,
    license: 'MIT',
    ...(repository ? { repository } : {}),
    os: [t.os],
    cpu: [t.cpu],
    ...(t.libc ? { libc: [t.libc] } : {}),
    files: [file, 'README.md', 'LICENSE'],
    preferUnplugged: true,
    // Scoped packages are private unless published with public access.
    ...(name.startsWith('@') ? { publishConfig: { access: 'public' } } : {}),
  });
  console.log(`${name}@${version} -> ${dir}`);
}

function main() {
  const src = join(root, 'npm', 'ng-sweep');
  const dir = join(dist, 'ng-sweep');
  rmSync(dir, { recursive: true, force: true });
  mkdirSync(join(dir, 'bin'), { recursive: true });
  copyFileSync(join(src, 'bin', 'ng-sweep.js'), join(dir, 'bin', 'ng-sweep.js'));
  chmodSync(join(dir, 'bin', 'ng-sweep.js'), 0o755);
  copyFileSync(join(root, 'README.md'), join(dir, 'README.md'));
  copyFileSync(join(root, 'LICENSE'), join(dir, 'LICENSE'));
  const pkg = JSON.parse(readFileSync(join(src, 'package.json'), 'utf8'));
  pkg.version = version;
  if (repository) pkg.repository = repository;
  pkg.optionalDependencies = Object.fromEntries(
    Object.keys(TARGETS).map(target => [packageName(target), version])
  );
  writeJson(join(dir, 'package.json'), pkg);
  console.log(`ng-sweep@${version} -> ${dir}`);
}

const [command, ...args] = process.argv.slice(2);
if (command === 'platform') platform(...args);
else if (command === 'main') main();
else {
  console.error('usage: npm-pack.mjs platform <target> <binary> | main');
  process.exit(1);
}
