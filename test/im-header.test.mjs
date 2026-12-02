// Tests for the conversation header on a narrow screen: one chip stands for
// the whole row of actions (they come back as a list under it), and the
// member list of a group chat lies over the messages, closed until asked
// for. Three files have to tell the same story - the markup, the stylesheet
// and src/js/ui/im.ts - and a phone's Back button has to know the list. What
// the page then does with a tap is checked in a real browser; what is held
// here is that the three do not drift apart.

import { test } from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const SRC = path.join(path.dirname(fileURLToPath(import.meta.url)), '..', 'src');
const read = (...parts) => fs.readFileSync(path.join(SRC, ...parts), 'utf8');

const html = read('index.html');
const css = read('app.css').replace(/\/\*[\s\S]*?\*\//g, '');
const im = read('js', 'ui', 'im.ts');
const bridge = read('js', 'android-bridge.ts');

// The header of the open conversation, and the buttons of its actions.
const header = html.slice(html.indexOf('class="im-thread__actions"'), html.indexOf('id="im-empty"'));
const buttons = Array.from(header.matchAll(/<button\b[^>]*\bid="([^"]+)"[^>]*\bclass="([^"]+)"/g))
  .map((m) => ({ id: m[1], classes: m[2].split(/\s+/) }));
const row = buttons.filter((b) => b.classes.includes('im-action-btn')).map((b) => b.id);

// Every rule the stylesheet keeps under one media query, as one text.
function under(query) {
  let rules = '';
  const opener = '@media ' + query;
  for (let at = css.indexOf(opener); at !== -1; at = css.indexOf(opener, at + 1)) {
    const open = css.indexOf('{', at);
    let depth = 1;
    let end = open + 1;
    while (depth > 0 && end < css.length) {
      if (css[end] === '{') depth += 1;
      else if (css[end] === '}') depth -= 1;
      end += 1;
    }
    rules += css.slice(open + 1, end - 1);
  }
  return rules.replace(/\s+/g, ' ');
}

test('the markup holds the row, its chip and the list', () => {
  assert.ok(row.length >= 10, 'the row of actions was read');
  const chip = buttons.find((b) => b.id === 'im-actions-toggle');
  assert.ok(chip, 'the chip stands in the row\'s own container');
  // Not one of the actions itself: it would be hidden along with the row,
  // lose its pointer with them when the session is lost (where "close" is
  // still needed), and list itself.
  assert.equal(chip.classes.includes('im-action-btn'), false);
  const body = html.slice(html.indexOf('id="im-thread-body"'), html.indexOf('id="im-typing"'));
  assert.match(body, /<menu\b[^>]*\bid="im-actions-menu"[^>]*\bhidden\b/, 'the list waits, hidden, inside the thread body');
  assert.match(body, /id="im-actions-menu"[^>]*class="[^"]*\bcontext-menu\b/, 'and is a menu like the others (the pad of a remote knows those)');
});

test('the script asks about the narrow layout where the stylesheet draws it', () => {
  const asked = im.match(/const NARROW = [^;]*window\.matchMedia\('([^']+)'\)/);
  assert.ok(asked, 'im.ts asks one media query');
  const rules = under(asked[1]);
  assert.match(rules, /\.im-roster \{[^}]*position: absolute/, 'under it the member list lies over the messages');
  assert.match(rules, /\.im-thread__actions \.im-action-btn \{ display: none; \}/, 'the row gives way');
  assert.match(rules, /\.im-thread__actions \.im-actions-toggle \{ display: (?!none)[a-z-]+; \}/, 'and the chip shows');
  assert.match(css, /\.im-thread__actions \.im-actions-toggle \{ display: none; \}/, 'which stays out of sight everywhere else');
});

test('every action of the row has wording of its own in the list', () => {
  const wording = im.slice(im.indexOf('function actionLabel('), im.indexOf('function closeActionsMenu('));
  assert.ok(wording.length > 0, 'actionLabel was found');
  // A chip's title may give the reason it is greyed out ("Resident is
  // offline"); an entry of the list has to name the action instead.
  const unnamed = row.filter((id) => !wording.includes('case \'' + id + '\':'));
  assert.deepEqual(unnamed, [], 'a new button in the row: give it a case in actionLabel');
});

test('a phone\'s Back button knows the list and the member list', () => {
  const menus = bridge.match(/const ESCAPE_MENUS = \[([^\]]*)\]/);
  assert.ok(menus && menus[1].includes('\'im-actions-menu\''), 'Back closes the open list of actions');
  assert.match(im, /if \(e\.key === 'Escape'\) closeActionsMenu\(\);/, 'through the Escape the list listens for');
  assert.match(bridge, /BeeIm\.dismissRoster\(\)/, 'and puts a member list away before the conversation');
  assert.match(im, /dismissRoster: dismissRoster/);
});
