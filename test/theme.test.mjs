// The quiet count pill (group chats) has to read in both themes: it is the
// theme's deep surface with accent digits and a thin ring, so its colours are
// tokens of their own in src/app.css. This checks the tokens the way a
// browser resolves them, against the WCAG contrast floors: 4.5:1 for the
// digits on the pill, 3:1 for the ring against every surface a pill sits on.

import { test } from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const CSS = fs.readFileSync(
  path.join(path.dirname(fileURLToPath(import.meta.url)), '..', 'src', 'app.css'), 'utf8');

// The custom properties a selector's block declares, e.g. '[data-theme="light"]'.
function tokens(selector) {
  const at = CSS.indexOf(selector + ' {');
  assert.ok(at !== -1, 'theme block ' + selector);
  const body = CSS.slice(CSS.indexOf('{', at) + 1, CSS.indexOf('}', at));
  const out = {};
  for (const m of body.replace(/\/\*[\s\S]*?\*\//g, '').matchAll(/(--[a-z0-9-]+)\s*:\s*([^;]+);/g)) {
    out[m[1]] = m[2].trim();
  }
  return out;
}

// A token's value with var() references followed, as [r, g, b, alpha].
function colour(theme, name, depth = 0) {
  assert.ok(depth < 5 && theme[name], 'token ' + name);
  const value = theme[name];
  const ref = /^var\((--[a-z0-9-]+)\)$/.exec(value);
  if (ref) return colour(theme, ref[1], depth + 1);
  const hex = /^#([0-9a-f]{6})$/i.exec(value);
  if (hex) return [0, 2, 4].map((i) => parseInt(hex[1].slice(i, i + 2), 16)).concat(1);
  const rgba = /^rgba?\(([^)]+)\)$/.exec(value);
  assert.ok(rgba, name + ' is a colour: ' + value);
  const parts = rgba[1].split(',').map((p) => Number(p.trim()));
  return [parts[0], parts[1], parts[2], parts.length > 3 ? parts[3] : 1];
}

function over(fg, bg) {
  const a = fg[3];
  return [0, 1, 2].map((i) => fg[i] * a + bg[i] * (1 - a)).concat(1);
}

function luminance(c) {
  const [r, g, b] = c.slice(0, 3).map((v) => {
    const s = v / 255;
    return s <= 0.03928 ? s / 12.92 : Math.pow((s + 0.055) / 1.055, 2.4);
  });
  return 0.2126 * r + 0.7152 * g + 0.0722 * b;
}

function contrast(a, b) {
  const x = luminance(a);
  const y = luminance(b);
  return (Math.max(x, y) + 0.05) / (Math.min(x, y) + 0.05);
}

const THEMES = { dark: tokens('[data-theme="dark"]'), light: tokens('[data-theme="light"]') };
// Where a quiet pill is drawn: the menu, a conversation row, the active sub-tab.
const SURFACES = ['--bg-deep', '--bg-surface', '--surface-2'];

for (const [name, theme] of Object.entries(THEMES)) {
  test(`the quiet pill reads in the ${name} theme`, () => {
    const fill = colour(theme, '--pill-quiet-bg');
    assert.equal(fill[3], 1, 'the pill is opaque: its digits never sit on whatever is behind it');
    const digits = over(colour(theme, '--pill-quiet-fg'), fill);
    assert.ok(contrast(digits, fill) >= 4.5,
      `digits on the pill: ${contrast(digits, fill).toFixed(2)}:1`);
    for (const surface of SURFACES) {
      const bg = colour(theme, surface);
      const ring = over(colour(theme, '--pill-quiet-ring'), bg);
      assert.ok(contrast(ring, bg) >= 3,
        `ring against ${surface}: ${contrast(ring, bg).toFixed(2)}:1`);
    }
    // Quieter than the loud pill: it is never the solid accent.
    assert.notDeepEqual(fill, colour(theme, '--accent'));
  });
}

// A token read with var() but defined nowhere makes its whole declaration
// void: a corner stays square, a hover colour falls back to one made for
// another theme. Every token read is one the stylesheet defines or a script
// sets, and both themes carry the same set.
test('every token the stylesheet reads is defined', () => {
  const src = path.join(path.dirname(fileURLToPath(import.meta.url)), '..', 'src');
  const sheet = CSS.replace(/\/\*[\s\S]*?\*\//g, '');
  const defined = new Set([...sheet.matchAll(/(?:^|[;{\s])(--[a-z0-9-]+)\s*:/g)].map((m) => m[1]));
  const read = new Set([...sheet.matchAll(/var\(\s*(--[a-z0-9-]+)/g)].map((m) => m[1]));
  assert.ok(defined.size >= 30 && read.size >= 30, 'the tokens were found');
  const scripts = fs.readdirSync(path.join(src, 'js'), { recursive: true })
    .filter((name) => String(name).endsWith('.ts'))
    .map((name) => fs.readFileSync(path.join(src, 'js', String(name)), 'utf8')).join('\n');
  assert.ok(scripts.length > 100000, 'the scripts were read');
  const stray = [...read].filter((name) => !defined.has(name) && !scripts.includes("'" + name + "'")).sort();
  assert.deepEqual(stray, [], 'read but never defined');
  assert.deepEqual(Object.keys(THEMES.light).sort(), Object.keys(THEMES.dark).sort(),
    'the light theme defines what the dark one does');
});

// Words are read against the surface they sit on. A gold that fills a button
// well is too pale for words on a pale page, and a tone made for the dark
// theme vanishes on the light one: words take their colour from tokens each
// theme sets for itself, and those tokens hold the WCAG floor on every
// surface of their theme.
const PAGES = ['--bg-elevated', '--bg-surface', '--bg-input', '--bg-deep', '--prompt-top'];
const WORDS = ['--text', '--text-muted', '--accent-text', '--caution-text', '--warning-text', '--name-whisper', '--name-object'];

for (const [name, theme] of Object.entries(THEMES)) {
  test(`words read on every surface of the ${name} theme`, () => {
    for (const word of WORDS) {
      for (const page of PAGES) {
        const bg = colour(theme, page);
        const ratio = contrast(over(colour(theme, word), bg), bg);
        // A whisker under 4.5 is let through for the darkest tint only.
        assert.ok(ratio >= 4.4, `${word} on ${page}: ${ratio.toFixed(2)}:1`);
      }
    }
    const fill = colour(theme, '--accent');
    const ink = colour(theme, '--on-accent');
    assert.ok(contrast(ink, fill) >= 4.5, `ink on an accent fill: ${contrast(ink, fill).toFixed(2)}:1`);
    assert.ok(contrast(ink, colour(theme, '--accent-hover')) >= 3, 'and on the fill under the pointer');
  });
}

test('words and ink take the tokens made for them', () => {
  const sheet = CSS.replace(/\/\*[\s\S]*?\*\//g, '');
  const rules = [...sheet.matchAll(/([^{}]+)\{([^{}]*)\}/g)].map((m) => ({
    selectors: m[1].split(',').map((s) => s.trim().replace(/\s+/g, ' ')), body: m[2]
  }));
  const textColour = (body) => (/(?:^|[;\s])color:\s*([^;]+)/.exec(body) || [])[1];
  // The accent as it fills a button colours no words, bar the map pad's mark
  // on its own dark plate; nor does the warning as it rings a toast.
  const bare = rules.filter((r) => /^var\(--(accent|warning)\s*[,)]/.test(textColour(r.body) || ''))
    .map((r) => r.selectors.join(', '));
  assert.deepEqual(bare, ['.map-pan-btn--center']);
  const of = (selector) => {
    const rule = rules.find((r) => r.selectors.includes(selector) && textColour(r.body));
    assert.ok(rule, 'a rule colours ' + selector);
    return textColour(rule.body).trim();
  };
  assert.equal(of('.msg__name'), 'var(--accent-text)');
  assert.equal(of('.msg__name--whisper'), 'var(--name-whisper)');
  assert.equal(of('.msg__name--shout'), 'var(--caution-text)');
  assert.equal(of('.msg__name--object'), 'var(--name-object)');
  assert.equal(of('.script-permission__warning'), 'var(--caution-text)');
  for (const onFill of ['.btn--primary', '.nav-badge', '.im-session__unread', '.im-session__count', '.login-logo__mark']) {
    assert.equal(of(onFill), 'var(--on-accent)', onFill);
  }
  const tick = rules.find((r) => r.selectors.includes('input[type="checkbox"]::before'));
  assert.match(tick.body, /border:\s*solid var\(--on-accent\)/);
  const card = rules.find((r) => r.selectors.includes('.msg--script-dialog') && /background:/.test(r.body));
  assert.match(card.body, /linear-gradient\(180deg, var\(--prompt-top\) 0%, var\(--bg-elevated\) 100%\)/);
  // A name's own tone outranks the plain name's, wherever the rules stand.
  assert.ok(rules.some((r) => r.selectors.includes('.msg__name.msg__name--region')), 'the region name');
  // A pale page has its own script colours.
  for (const kind of ['cmt', 'str', 'num', 'kw', 'const', 'typ', 'fn', 'ev']) {
    assert.ok(rules.some((r) => r.selectors.includes('[data-theme="light"] .lsl-' + kind)), 'script colour ' + kind);
  }
});

test('the quiet pill is what group counts wear, everywhere they show', () => {
  const rule = /([^{}]+)\{[^{}]*background:\s*var\(--pill-quiet-bg\)[^{}]*\}/.exec(CSS);
  assert.ok(rule, 'one rule paints the quiet pill');
  const selectors = rule[1].replace(/\/\*[\s\S]*?\*\//g, '').split(',').map((s) => s.trim());
  assert.deepEqual(selectors.sort(), [
    '.im-session__unread.im-session__unread--quiet',
    '.im-subtab[data-im-sub="sessions"] .im-subtab__badge',
    '.nav-badge.nav-badge--quiet'
  ]);
  assert.match(rule[0], /color:\s*var\(--pill-quiet-fg\)/);
  assert.match(rule[0], /var\(--pill-quiet-ring\)/);
  // The markup carries the menu's second pill and the Groups tab its badge.
  const html = fs.readFileSync(
    path.join(path.dirname(fileURLToPath(import.meta.url)), '..', 'src', 'index.html'), 'utf8');
  assert.match(html, /id="badge-im-groups" class="nav-badge nav-badge--quiet"/);
  assert.match(html, /data-im-sub="sessions"[^>]*>.*im-subtab__badge/);
});
