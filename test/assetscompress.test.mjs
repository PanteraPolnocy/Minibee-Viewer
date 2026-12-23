// Tests for scripts/assetscompress.mjs: the scripts are written without `??`
// and `?.`, so that a WebView older than Chrome 80 reads them, and the build
// must not put the two in on its own. One built file with either is dropped
// whole by such a WebView, and on Android 7 that left a login screen with no
// text on it.

import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import fs from 'node:fs';
import path from 'node:path';
import test from 'node:test';
import { fileURLToPath } from 'node:url';

const ROOT = path.join(path.dirname(fileURLToPath(import.meta.url)), '..');

// Every way the sources spell a check for null that a minifier knows a
// shorter, newer operator for.
const SPELT_OUT = `const BeeSample = (function () {
  function orDefault(value: any, fallback: any) {
    return value == null ? fallback : value;
  }
  function orDefaultTheOtherWay(value: any, fallback: any) {
    return value != null ? value : fallback;
  }
  function member(holder: any) {
    return holder == null ? void 0 : holder.member;
  }
  function call(holder: any) {
    return holder == null ? undefined : holder.run();
  }
  return { orDefault, orDefaultTheOtherWay, member, call };
})();
`;

// Runs the real build script on a tree of its own. The script builds the
// src/ beside its own folder, so a copy of scripts/ next to a small src/
// builds that one. The copy sits under node_modules, where the script still
// finds its packages and git does not look.
function build(t, sources) {
  const cache = path.join(ROOT, 'node_modules', '.cache');
  fs.mkdirSync(cache, { recursive: true });
  const tree = fs.mkdtempSync(path.join(cache, 'assetscompress-'));
  t.after(() => fs.rmSync(tree, { recursive: true, force: true }));
  fs.cpSync(path.join(ROOT, 'scripts'), path.join(tree, 'scripts'), { recursive: true });
  for (const [name, text] of Object.entries(sources)) {
    const file = path.join(tree, 'src', name);
    fs.mkdirSync(path.dirname(file), { recursive: true });
    fs.writeFileSync(file, text);
  }
  const run = spawnSync(process.execPath, [path.join(tree, 'scripts', 'assetscompress.mjs')], { encoding: 'utf8' });
  assert.equal(run.status, 0, run.stderr);
  return (name) => fs.readFileSync(path.join(tree, 'dist', name), 'utf8');
}

// The build makes one script of each source under src/, under the source's
// own name. A tag left in the page for a source that is gone asks for a file
// the build no longer makes.
test('every script the page asks for has a source, and is asked for once', () => {
  const html = fs.readFileSync(path.join(ROOT, 'src', 'index.html'), 'utf8');
  const asked = Array.from(html.matchAll(/<script\b[^>]*\bsrc="([^"]+)"/g), (m) => m[1]);
  assert.ok(asked.length > 40, 'the page was read');
  const missing = asked.filter((name) => {
    const stem = path.join(ROOT, 'src', name.replace(/\.js$/, ''));
    return !/\.js$/.test(name) || !(fs.existsSync(stem + '.ts') || fs.existsSync(stem + '.js'));
  });
  assert.deepEqual(missing, []);
  assert.deepEqual(asked.filter((name, i) => asked.indexOf(name) !== i), [], 'no script twice');
});

test('the build leaves a check for null as the sources spell it', (t) => {
  const built = build(t, { 'js/sample.ts': SPELT_OUT })('js/sample.js');

  assert.doesNotMatch(built, /\?\?|\?\./);
  // Still there, and still minified.
  assert.match(built, /==null\?/);
  assert.match(built, /!=null\?/);
});
