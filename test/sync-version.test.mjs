// scripts/sync-version.mjs, run for real in a throw-away tree: a Cargo.toml
// with one version, the files it is copied into with another, and a stand-in
// for cargo that writes down how it was called.

import { test } from 'node:test';
import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import {
  copyFileSync, existsSync, mkdirSync, mkdtempSync, readFileSync, realpathSync, rmSync, writeFileSync,
} from 'node:fs';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const SCRIPT = path.join(path.dirname(fileURLToPath(import.meta.url)), '..', 'scripts', 'sync-version.mjs');

// The stand-in: CARGO is node itself, started in the tree's root, where a
// file called "clippy" takes the subcommand's place. CLIPPY_ENDS says how it
// ends: "missing" as cargo does without the component, "fails" over a fix.
const STAND_IN = [
  "const fs = require('fs');",
  'const args = process.argv.slice(2);',
  "fs.appendFileSync('clippy-calls.log', args.join(' ') + '\\n');",
  "if (process.env.CLIPPY_ENDS === 'missing') process.exit(101);",
  "if (process.env.CLIPPY_ENDS === 'fails' && args[0] === '--fix') process.exit(1);",
  '',
].join('\n');

function tree(t, inCargo, elsewhere) {
  const root = realpathSync(mkdtempSync(path.join(tmpdir(), 'minibee-sync-version-')));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  const apple = path.join(root, 'src-tauri', 'gen', 'apple');
  mkdirSync(path.join(root, 'scripts'));
  mkdirSync(path.join(apple, 'minibee-viewer_iOS'), { recursive: true });
  copyFileSync(SCRIPT, path.join(root, 'scripts', 'sync-version.mjs'));
  writeFileSync(path.join(root, 'src-tauri', 'Cargo.toml'), `[package]\nname = "tree"\nversion = "${inCargo}"\n`);
  writeFileSync(path.join(root, 'package.json'), JSON.stringify({ name: 'tree', version: elsewhere }, null, 2) + '\n');
  writeFileSync(path.join(root, 'package-lock.json'), JSON.stringify({
    name: 'tree', version: elsewhere, packages: { '': { name: 'tree', version: elsewhere } },
  }, null, 2) + '\n');
  writeFileSync(path.join(apple, 'project.yml'),
    `info:\n  properties:\n    CFBundleShortVersionString: ${elsewhere}\n    CFBundleVersion: "${elsewhere}"\n`);
  writeFileSync(path.join(apple, 'minibee-viewer_iOS', 'Info.plist'), [
    '<dict>', '  <key>CFBundleShortVersionString</key>', `  <string>${elsewhere}</string>`,
    '  <key>CFBundleVersion</key>', `  <string>${elsewhere}</string>`, '</dict>', '',
  ].join('\n'));
  writeFileSync(path.join(root, 'clippy'), STAND_IN);
  return root;
}

// Every place the version is copied into, in one list.
function copies(root) {
  const read = (...parts) => readFileSync(path.join(root, ...parts), 'utf8');
  const lock = JSON.parse(read('package-lock.json'));
  const yml = read('src-tauri', 'gen', 'apple', 'project.yml');
  const plist = read('src-tauri', 'gen', 'apple', 'minibee-viewer_iOS', 'Info.plist');
  return [
    JSON.parse(read('package.json')).version, lock.version, lock.packages[''].version,
    yml.match(/CFBundleShortVersionString: (\S+)/)[1], yml.match(/CFBundleVersion: "([^"]+)"/)[1],
    ...Array.from(plist.matchAll(/<string>([^<]+)<\/string>/g), (m) => m[1]),
  ];
}
const all = (version) => new Array(7).fill(version);

// Run from somewhere else, as a build does: the script finds its tree itself.
function sync(root, args = [], env = {}) {
  const base = { ...process.env };
  for (const name of Object.keys(base)) {
    if (/^(CI|CARGO|CLIPPY_ENDS)$/i.test(name)) delete base[name];
  }
  const done = spawnSync(process.execPath, [path.join(root, 'scripts', 'sync-version.mjs'), ...args], {
    cwd: tmpdir(), encoding: 'utf8', env: { ...base, CARGO: process.execPath, ...env },
  });
  const log = path.join(root, 'clippy-calls.log');
  return {
    status: done.status,
    said: String(done.stdout) + String(done.stderr),
    clippy: existsSync(log) ? readFileSync(log, 'utf8').trim().split('\n') : [],
  };
}

// The two calls a fix is made of: is clippy there, then the fix itself, on
// this tree's core and its tests, whatever state the working tree is in.
function assertFixed(root, calls) {
  assert.equal(calls.length, 2, JSON.stringify(calls));
  assert.equal(calls[0], '--version');
  const lead = '--fix --allow-dirty --allow-staged --all-targets --manifest-path ';
  assert.ok(calls[1].startsWith(lead), calls[1]);
  assert.equal(realpathSync(calls[1].slice(lead.length)), path.join(root, 'src-tauri', 'Cargo.toml'));
}

test('a version on the move reaches every copy, and clippy is let at the core once', (t) => {
  const root = tree(t, '1.3.0', '1.2.9');
  const run = sync(root);
  assert.equal(run.status, 0, run.said);
  assert.deepEqual(copies(root), all('1.3.0'));
  assertFixed(root, run.clippy);
  // Synced now: the next run moves nothing and leaves the core alone.
  const again = sync(root);
  assert.equal(again.status, 0, again.said);
  assert.match(again.said, /already synced at 1\.3\.0/);
  assert.equal(again.clippy.length, 2, 'no further call');
});

test('with nothing to move, clippy runs only when asked by name', (t) => {
  const root = tree(t, '2.0.0', '2.0.0');
  const quiet = sync(root);
  assert.equal(quiet.status, 0, quiet.said);
  assert.deepEqual(quiet.clippy, []);
  const asked = sync(root, ['--clippy']);
  assert.equal(asked.status, 0, asked.said);
  assertFixed(root, asked.clippy);
  assert.deepEqual(copies(root), all('2.0.0'));
});

test('a check writes nothing and never lets clippy at the core', (t) => {
  const root = tree(t, '1.3.0', '1.2.9');
  for (const args of [['--check'], ['--check', '--clippy'], ['--clippy', '--check']]) {
    const run = sync(root, args);
    assert.equal(run.status, 1, 'drift is an error under ' + args.join(' '));
    assert.match(run.said, /drift from Cargo\.toml \(1\.3\.0\)/);
    assert.deepEqual(copies(root), all('1.2.9'));
    assert.deepEqual(run.clippy, []);
  }
  const even = tree(t, '1.3.0', '1.3.0');
  const run = sync(even, ['--check', '--clippy']);
  assert.equal(run.status, 0, run.said);
  assert.deepEqual(run.clippy, []);
});

test('in CI the version is carried over and the sources are left as they were built', (t) => {
  for (const ci of ['true', '1']) {
    const root = tree(t, '1.3.0', '1.2.9');
    const run = sync(root, ['--clippy'], { CI: ci });
    assert.equal(run.status, 0, run.said);
    assert.deepEqual(copies(root), all('1.3.0'));
    assert.deepEqual(run.clippy, [], 'CI=' + ci);
    assert.match(run.said, /in CI/);
  }
  // A CI switch that says no is no CI.
  for (const ci of ['false', '0', '']) {
    const root = tree(t, '1.3.0', '1.2.9');
    const run = sync(root, [], { CI: ci });
    assert.equal(run.status, 0, run.said);
    assertFixed(root, run.clippy);
  }
});

test('a machine without clippy, or without cargo, still gets its versions synced', (t) => {
  const bare = tree(t, '1.3.0', '1.2.9');
  const noClippy = sync(bare, [], { CLIPPY_ENDS: 'missing' });
  assert.equal(noClippy.status, 0, noClippy.said);
  assert.deepEqual(copies(bare), all('1.3.0'));
  assert.deepEqual(noClippy.clippy, ['--version'], 'asked whether it is there, and no more');
  assert.match(noClippy.said, /no cargo clippy here/);

  const none = tree(t, '1.3.0', '1.2.9');
  const noCargo = sync(none, [], { CARGO: path.join(none, 'no-such-cargo') });
  assert.equal(noCargo.status, 0, noCargo.said);
  assert.deepEqual(copies(none), all('1.3.0'));
  assert.deepEqual(noCargo.clippy, []);
  assert.match(noCargo.said, /no cargo clippy here/);
});

test('a fix that stops early is said, and the sync is good all the same', (t) => {
  const root = tree(t, '1.3.0', '1.2.9');
  const run = sync(root, [], { CLIPPY_ENDS: 'fails' });
  assert.equal(run.status, 0, run.said);
  assert.deepEqual(copies(root), all('1.3.0'));
  assertFixed(root, run.clippy);
  assert.match(run.said, /stopped early/);
  assert.doesNotMatch(run.said, /has applied what it could/);
});
