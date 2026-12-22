// Tests for the buttons' looks. .btn alone sets no colours, so a button needs
// one more class whose rule draws it; without one it wears the engine's own
// grey, whatever the theme. That once held for every btn--secondary, a class
// in use all over the page that the stylesheet had no rule for.

import { test } from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const SRC = path.join(path.dirname(fileURLToPath(import.meta.url)), '..', 'src');
const css = fs.readFileSync(path.join(SRC, 'app.css'), 'utf8').replace(/\/\*[\s\S]*?\*\//g, '');

function scripts(dir) {
  let found = [];
  for (const entry of fs.readdirSync(dir, { withFileTypes: true })) {
    const full = path.join(dir, entry.name);
    if (entry.isDirectory()) found = found.concat(scripts(full));
    else if (entry.name.endsWith('.ts')) found.push(full);
  }
  return found.sort();
}

// What the rule whose whole selector is `.name` declares.
function rule(name) {
  const escaped = name.replace(/[.*+?^${}()|[\]\\]/g, '\\$&');
  const m = new RegExp('(?:^|[{}])\\s*\\.' + escaped + '\\s*\\{([^}]*)\\}').exec(css);
  return m ? m[1] : null;
}

const draws = (name) => /(^|[;\s])background:/.test(rule(name) || '');

// Every list of classes that names .btn: class="..." in the markup and in
// markup a script builds, className = '...' and classList.add(...). A list
// is read up to its closing quote, so one put together from pieces shows
// only its first piece - spell a button's look out in one piece.
const buttons = [];
for (const file of [path.join(SRC, 'index.html'), ...scripts(path.join(SRC, 'js'))]) {
  const text = fs.readFileSync(file, 'utf8');
  const lists = [];
  for (const m of text.matchAll(/class(?:Name)?\s*=\s*["']([^"'\\]*)/g)) lists.push([m.index, m[1].split(/\s+/)]);
  for (const m of text.matchAll(/classList\.add\(([^)]*)\)/g)) {
    lists.push([m.index, Array.from(m[1].matchAll(/["']([^"']+)["']/g), (name) => name[1])]);
  }
  for (const [at, classes] of lists) {
    if (!classes.includes('btn')) continue;
    const line = text.slice(0, at).split('\n').length;
    buttons.push({ where: path.basename(file) + ':' + line, classes: classes.filter(Boolean) });
  }
}

test('the buttons were read', () => {
  assert.ok(buttons.length >= 100, 'from the markup and from the scripts');
  assert.ok(buttons.some((b) => b.where.startsWith('index.html:')));
  assert.ok(buttons.some((b) => /\.ts:\d+$/.test(b.where)));
  assert.ok(rule('btn') !== null && !draws('btn'), '.btn itself still leaves the colours to another class');
});

test('every button carries a class the stylesheet draws', () => {
  for (const b of buttons) {
    assert.ok(
      b.classes.some((name) => name !== 'btn' && draws(name)),
      b.where + ': "' + b.classes.join(' ') + '" has no class that gives it a background',
    );
  }
});

test('every btn-- class in use has a rule', () => {
  const used = new Set(buttons.flatMap((b) => b.classes.filter((name) => name.startsWith('btn--'))));
  assert.ok(used.has('btn--secondary') && used.has('btn--primary') && used.has('btn--ghost'));
  for (const name of used) {
    assert.ok(rule(name) !== null, '.' + name + ' is used on a button but the stylesheet has no rule for it');
  }
});

test('the quiet button takes its colours from the theme', () => {
  // A colour written out would be right in one theme at most.
  const quiet = rule('btn--secondary');
  assert.match(quiet, /(^|[;\s])background:\s*var\(--[a-z0-9-]+\)\s*;/);
  assert.match(quiet, /(^|[;\s])color:\s*var\(--[a-z0-9-]+\)\s*;/);
});
