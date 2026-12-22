// Tests for the small dialogs that share the .pay-dialog look (pay, buy,
// report, invite, give, the region restart warning). The family's rule sets
// the border and the width and leaves the padding to the form inside; a
// dialog that changes any of that does it with a class of its own, of the
// same weight - so its rule has to stand below the family's, or it loses.
// The restart warning, the one with no form, once stood above: its border
// and padding were gone and the text sat glued to the edges. How a dialog
// looks is seen in a browser; what is held here is the order.

import { test } from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const SRC = path.join(path.dirname(fileURLToPath(import.meta.url)), '..', 'src');
const read = (...parts) => fs.readFileSync(path.join(SRC, ...parts), 'utf8');

const html = read('index.html');
const css = read('app.css').replace(/\/\*[\s\S]*?\*\//g, '');

// Every dialog of the family: its id, the classes it adds, and the element
// its content starts with.
const family = Array.from(html.matchAll(/<dialog\b[^>]*\bid="([^"]+)"[^>]*\bclass="([^"]*)"[^>]*>\s*<(\w+)/g))
  .map((m) => ({ id: m[1], classes: m[2].split(/\s+/).filter(Boolean), first: m[3] }))
  .filter((d) => d.classes.includes('pay-dialog'))
  .map((d) => ({ id: d.id, own: d.classes.filter((c) => c !== 'pay-dialog'), first: d.first }));

// The rule whose whole selector is `selector`: where it stands and what it
// declares.
function rule(selector) {
  const escaped = selector.replace(/[.*+?^${}()|[\]\\]/g, '\\$&');
  const m = new RegExp('(?:^|[{}])\\s*' + escaped + '\\s*\\{([^}]*)\\}').exec(css);
  return m ? { at: m.index, body: m[1] } : null;
}

const shared = rule('.pay-dialog');

test('the family was read', () => {
  assert.ok(family.length >= 8, 'the dialogs of the family were found in the markup');
  assert.ok(shared, 'and their rule in the stylesheet');
  assert.match(shared.body, /(^|[;\s])padding:\s*0\s*;/, 'which leaves the padding to the form inside');
  assert.match(css, /\.pay-dialog form\s*\{[^}]*padding:\s*[1-9]/, 'and the form has it');
});

test('a dialog\'s own rule stands below the family\'s', () => {
  for (const d of family) {
    for (const name of d.own) {
      const own = rule('.' + name);
      if (!own) continue; // a class only its children are styled through
      assert.ok(own.at > shared.at, '.' + name + ' (' + d.id + ') is of the same weight as .pay-dialog: above it, it is overruled');
    }
  }
});

test('a dialog with no form brings padding of its own', () => {
  const bare = family.filter((d) => d.first !== 'form');
  assert.ok(bare.some((d) => d.id === 'region-restart-dialog'), 'the restart warning is such a dialog');
  for (const d of bare) {
    const padded = d.own.map((name) => rule('.' + name))
      .some((own) => own && /(^|[;\s])padding:\s*[1-9]/.test(own.body));
    assert.ok(padded, d.id + ' has no form to carry the padding, so a class of its own has to');
  }
});

test('every button in these dialogs has a look the stylesheet draws', () => {
  // .btn alone sets no colours: a button whose other class has no rule gets
  // the engine's own grey, whatever the theme.
  let buttons = 0;
  for (const d of family) {
    const from = html.indexOf('<dialog id="' + d.id + '"');
    const markup = html.slice(from, html.indexOf('</dialog>', from));
    for (const m of markup.matchAll(/<button\b[^>]*\bclass="([^"]*)"/g)) {
      const classes = m[1].split(/\s+/);
      if (!classes.includes('btn')) continue;
      buttons += 1;
      const looks = classes.filter((c) => c.startsWith('btn--') && rule('.' + c) && /(^|[;\s])background:/.test(rule('.' + c).body));
      assert.ok(looks.length > 0, 'a button in ' + d.id + ' (' + m[1] + ') has no class that gives it a background');
    }
  }
  assert.ok(buttons >= 16, 'the buttons were read');
});
