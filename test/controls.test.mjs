// Tests for the look of the small controls. A checkbox left to the engine
// is a white square on the dark surfaces, and a slider is the engine's blue:
// the stylesheet draws every checkbox itself and gives the rest the accent.
// A checkbox that acts at once is a switch; one that waits for a button to
// apply it stays a box.

import { test } from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const SRC = path.join(path.dirname(fileURLToPath(import.meta.url)), '..', 'src');
const css = fs.readFileSync(path.join(SRC, 'app.css'), 'utf8').replace(/\/\*[\s\S]*?\*\//g, '');
const html = fs.readFileSync(path.join(SRC, 'index.html'), 'utf8');

// Every rule of the stylesheet, in order: its selectors, what it declares
// and where it starts. Rules inside a media query are read with the rest.
const rules = [];
for (const m of css.matchAll(/([^{}]+)\{([^{}]*)\}/g)) {
  const selectors = m[1].split(',').map((s) => s.trim().replace(/\s+/g, ' ')).filter(Boolean);
  rules.push({ selectors, body: m[2], at: m.index });
}
const ruleOf = (selector) => rules.find((r) => r.selectors.includes(selector));
const declares = (rule, property, value) =>
  new RegExp('(^|[;\\s])' + property + ':\\s*' + value.replace(/[.*+?^${}()|[\]\\]/g, '\\$&') + '\\s*(;|$)').test(rule.body);

// The checkboxes of the page, each with its classes and the label it sits in.
const boxes = [];
for (const m of html.matchAll(/<input\b[^>]*type="checkbox"[^>]*>/g)) {
  const tag = m[0];
  const id = (/\bid="([^"]+)"/.exec(tag) || [])[1];
  const classes = ((/\bclass="([^"]*)"/.exec(tag) || [])[1] || '').split(/\s+/).filter(Boolean);
  const before = html.slice(0, m.index);
  const opened = before.slice(before.lastIndexOf('<label'));
  const label = opened.includes('</label>') ? '' : opened;
  const labelClasses = ((/^<label\b[^>]*\bclass="([^"]*)"/.exec(label) || [])[1] || '').split(/\s+/).filter(Boolean);
  boxes.push({ id, classes, labelClasses });
}

test('the stylesheet and the page were read', () => {
  assert.ok(rules.length > 800, 'the rules of the stylesheet');
  assert.ok(boxes.length >= 30, 'the checkboxes of the page');
  assert.ok(boxes.every((b) => b.id), 'each with an id');
});

test('every checkbox is drawn by the stylesheet, not by the engine', () => {
  const base = ruleOf('input[type="checkbox"]');
  assert.ok(base, 'one rule for all of them');
  assert.ok(declares(base, '-webkit-appearance', 'none') && declares(base, 'appearance', 'none'));
  // A field's inputs are padded and full width: a checkbox in one is neither.
  assert.ok(declares(base, 'padding', '0') && declares(base, 'width', '18px') && declares(base, 'height', '18px'));
  const field = ruleOf('.field input');
  assert.ok(field && field.at < base.at, 'and it comes after the rule for a field\'s inputs, which has the same weight');
  const tick = ruleOf('input[type="checkbox"]:checked::before');
  assert.ok(tick && /transform:[^;]*scale\(1\)/.test(tick.body), 'a ticked one shows its mark');
  assert.ok(/transform:[^;]*scale\(0\)/.test(ruleOf('input[type="checkbox"]::before').body), 'a cleared one does not');
});

test('an engine that gives a row no gap keeps a margin on the box', () => {
  const base = ruleOf('input[type="checkbox"]');
  assert.ok(declares(base, 'margin', '0'), 'where rows have a gap the box adds nothing to it');
  // Whether a flex row has a gap cannot be asked of an engine; the unprefixed
  // appearance can, and no engine of the WebView has one without the other.
  const found = /@supports not \(appearance: none\)\s*\{((?:[^{}]*\{[^{}]*\})+)\s*\}/.exec(css);
  assert.ok(found, 'one block for the engines without it');
  assert.ok(found.index > base.at, 'read after the box it adds to');
  assert.equal(css.split('@supports').length, 2, 'and nothing else is decided this way');
  const inner = new Map();
  for (const m of found[1].matchAll(/([^{}]+)\{([^{}]*)\}/g)) inner.set(m[1].trim(), m[2].trim());
  assert.deepEqual([...inner.keys()], ['input[type="checkbox"]', 'html[dir="rtl"] input[type="checkbox"]', '.field--checkbox']);
  assert.equal(inner.get('input[type="checkbox"]'), 'margin: 3px 8px 3px 0;', 'room between the box and its words');
  assert.equal(inner.get('html[dir="rtl"] input[type="checkbox"]'), 'margin: 3px 0 3px 8px;', 'on the other side when read from the right');
  assert.equal(inner.get('.field--checkbox'), 'margin: 6px 0;', 'and between a form\'s row and what follows it');
});

test('a switch is the same checkbox with another drawing, read after the box', () => {
  const base = ruleOf('input[type="checkbox"]');
  for (const selector of ['input.switch', 'input.settings-switch']) {
    const rule = ruleOf(selector);
    assert.ok(rule, selector);
    assert.ok(rule.at > base.at, selector + ' comes after the box it redraws');
    assert.ok(declares(rule, 'width', '44px') && declares(rule, 'height', '24px'));
  }
  const knob = ruleOf('input.switch::before');
  assert.ok(knob && declares(knob, 'border', '0') && declares(knob, 'transform', 'none'), 'the knob drops the tick\'s lines and its turn');
  const small = ruleOf('input.switch--sm');
  assert.ok(small && small.at > ruleOf('input.switch').at && declares(small, 'width', '36px') && declares(small, 'height', '20px'));
  // Read from right to left the knob travels the other way, for both sizes.
  assert.ok(/translateX\(-20px\)/.test(ruleOf('html[dir="rtl"] input.switch:checked::before').body));
  assert.ok(/translateX\(-16px\)/.test(ruleOf('html[dir="rtl"] input.switch--sm:checked::before').body));
});

test('what acts at once is a switch, what waits for a button stays a box', () => {
  const switches = boxes.filter((b) => b.classes.includes('switch')).map((b) => b.id).sort();
  assert.deepEqual(switches, ['buddies-online-only', 'objects-include-attachments', 'objects-include-physical',
    'radar-alert', 'radar-sound', 'script-mono']);
  // A toolbar's toggle is a switch, the small one.
  for (const box of boxes.filter((b) => b.labelClasses.includes('toggle'))) {
    assert.ok(box.classes.includes('switch') && box.classes.includes('switch--sm'), box.id);
  }
  // A form that is sent or applied keeps boxes: the land form, the two
  // "remember" boxes.
  const inForms = boxes.filter((b) => b.labelClasses.includes('field--checkbox'));
  assert.ok(inForms.length >= 24);
  assert.deepEqual(inForms.filter((b) => b.classes.includes('switch')).map((b) => b.id), []);
});

test('the controls the engine still draws take the accent', () => {
  assert.ok(rules.some((r) => r.selectors.includes('html') && declares(r, 'accent-color', 'var(--accent)')), 'sliders and the like');
});

test('on a television the ring of a checkbox goes round it, not over its mark', () => {
  const rule = ruleOf('html.remote-nav input[type="checkbox"]:focus');
  assert.ok(rule);
  assert.ok(declares(rule, 'outline-offset', '2px !important') && declares(rule, 'box-shadow', 'none !important'));
});

test('a value of the land form that cannot be changed is not drawn as a field', () => {
  const fixed = ruleOf('.land-form input[readonly]');
  assert.ok(fixed && declares(fixed, 'background', 'transparent') && declares(fixed, 'border-radius', '0'));
  // The fields of its lists are off for a visitor, not read-only: they keep
  // the theme's field whether they can be typed in or not.
  const list = ruleOf('.land-list-add input');
  assert.ok(list && declares(list, 'background', 'var(--bg-input)') && declares(list, 'color', 'var(--text)'));
});
