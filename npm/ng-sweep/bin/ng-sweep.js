#!/usr/bin/env node
// Launcher: finds the prebuilt ng-sweep binary for this platform and runs it.
// The binaries ship as optional dependencies (one npm package per platform),
// so `npm install` downloads only the one that matches this machine.
'use strict';

const { spawnSync } = require('node:child_process');

function isMusl() {
  if (process.platform !== 'linux') return false;
  try {
    // glibc builds of Node report their glibc version; musl builds do not.
    return !process.report.getReport().header.glibcVersionRuntime;
  } catch {
    return false;
  }
}

function packageName() {
  const { platform, arch } = process;
  const base =
    platform === 'linux' ? `ng-sweep-linux-${arch}-${isMusl() ? 'musl' : 'gnu'}` : `ng-sweep-${platform}-${arch}`;
  // A platform package can have a scoped name (@scope/ng-sweep-...); the
  // launcher's optional dependencies say which.
  let deps = {};
  try {
    deps = require('../package.json').optionalDependencies || {};
  } catch {}
  return Object.keys(deps).find(name => name.endsWith(`/${base}`)) || base;
}

function binaryPath() {
  const override = process.env.NG_SWEEP_BINARY;
  if (override) return override;
  const name = packageName();
  const file = process.platform === 'win32' ? 'ng-sweep.exe' : 'ng-sweep';
  try {
    return require.resolve(`${name}/${file}`);
  } catch {
    console.error(
      `ng-sweep: no prebuilt binary for ${process.platform} ${process.arch} (looked for the "${name}" package).\n` +
        'If your package manager skipped optional dependencies, install again with them enabled.\n' +
        'You can also build from source (see the README) and set NG_SWEEP_BINARY to the binary path.'
    );
    process.exit(2);
  }
}

const result = spawnSync(binaryPath(), process.argv.slice(2), { stdio: 'inherit' });
if (result.error) {
  console.error(`ng-sweep: could not start the binary: ${result.error.message}`);
  process.exit(2);
}
process.exit(result.status ?? 2);
