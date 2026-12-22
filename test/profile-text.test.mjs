// Tests for how src/js/ui/profile.ts shows the texts of a profile: an about
// text, a group's charter, the description of a pick or a classified. They
// are plain text on the grid, so every character written is a character
// shown, and an address in them is a link. The function is private to the
// module; it is taken from the source and run against the real link scanner
// and the real escaping.

import { test } from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { loadBeeModule } from './load-module.mjs';

const SOURCE = fs.readFileSync(
  path.join(path.dirname(fileURLToPath(import.meta.url)), '..', 'src', 'js', 'ui', 'profile.ts'), 'utf8');

const BeeUtils = loadBeeModule('js/utils.ts', 'BeeUtils', {
  window: {},
  document: { createElement: () => ({}) },
  navigator: {},
  localStorage: {}
});
const BeeSlurl = loadBeeModule('js/core/sl-slurl.ts', 'BeeSlurl', { window: {}, document: {} });

const found = /\n  function profileTextHtml\(text\) \{\n[\s\S]*?\n  \}\n/.exec(SOURCE);
assert.ok(found, 'profile.ts has the function');
// eslint-disable-next-line no-new-func
const profileTextHtml = new Function('BeeSlurl', 'BeeUtils', found[0] + '\nreturn profileTextHtml;')(BeeSlurl, BeeUtils);

// What a reader sees: the markup taken away, the escapes read back.
const shown = (html) => html
  .replace(/<br>/g, '\n')
  .replace(/<a [^>]*>|<\/a>/g, '')
  .replace(/&lt;/g, '<').replace(/&gt;/g, '>').replace(/&quot;/g, '"').replace(/&#39;/g, "'").replace(/&amp;/g, '&');

test('every character of a profile text is shown', () => {
  const texts = [
    'I am <DJ>\nline2\nline3',
    'broken heart </3 but still here\nand a second line',
    '<--- look here, a<b and c>d',
    '<<< SALE >>> "quoted" & it\'s 50% off',
    '<b>not bold</b> <i>not italic</i> <p>no paragraph</p>',
    '&lt; stays as the five characters it is'
  ];
  for (const text of texts) {
    const html = profileTextHtml(text);
    assert.equal(shown(html), text);
    assert.equal(/<(?!br>|a |\/a>)/.test(html), false, 'no markup but line breaks and links: ' + html);
  }
  assert.equal(profileTextHtml('I am <DJ>\nline2'), 'I am &lt;DJ&gt;<br>line2');
});

test('nothing in a profile text runs or loads', () => {
  const html = profileTextHtml('<script>alert(1)</script><img src=x onerror=alert(1)> <a href="javascript:alert(1)">x</a>');
  assert.equal(html.includes('<script'), false);
  assert.equal(html.includes('<img'), false);
  assert.equal(html.includes('<a href="javascript'), false);
  assert.equal(shown(html), '<script>alert(1)</script><img src=x onerror=alert(1)> <a href="javascript:alert(1)">x</a>');
  // An address cannot close its own attribute.
  const quoted = profileTextHtml("see http://example.org/a'onmouseover='alert(1)");
  assert.equal(quoted.includes("'"), false, quoted);
});

test('an address in a profile text is a link, as in chat', () => {
  assert.equal(
    profileTextHtml('<https://example.org/shop>'),
    '&lt;<a href="#" class="chat-link chat-link--external" title="https://example.org/shop" ' +
    'data-url="https://example.org/shop" data-trusted="0">https://example.org/shop</a>&gt;'
  );
  const place = profileTextHtml('Visit secondlife://Natoma/1/2/3 today');
  assert.ok(place.includes('class="slurl-link"') && place.includes('data-slurl="secondlife://Natoma/1/2/3"'), place);
  const labelled = profileTextHtml('[https://example.org/shop My\nshop]');
  assert.ok(labelled.endsWith('>My<br>shop</a>'), labelled);
});

test('a profile text is trimmed, and an empty one is nothing', () => {
  assert.equal(profileTextHtml('  \n hello \n  '), 'hello');
  assert.equal(profileTextHtml(''), '');
  assert.equal(profileTextHtml('   \n  '), '');
  assert.equal(profileTextHtml(null), '');
  assert.equal(profileTextHtml(undefined), '');
});

test('every text of a profile goes through it, and none is parsed as markup', () => {
  for (const site of [
    "profileTextHtml(detail.description || '')",
    'profileTextHtml(aboutText)',
    "profileTextHtml(profile.flAbout || '')",
    "profileTextHtml(profile.charter || '')"
  ]) {
    assert.ok(SOURCE.includes(site), site);
  }
  assert.equal(SOURCE.includes("createElement('template')"), false);
  assert.equal(/\.innerHTML = raw\b/.test(SOURCE), false);
});
