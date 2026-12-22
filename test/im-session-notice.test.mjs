// What the grid refuses in a group chat reaches the page as one event, named
// in four places: where the core sends it, where it gets its id and its time,
// where the bridge passes it on, and where the page takes it. A name spelt
// differently in one of them loses the notice without a sound, so each is
// read here.

import { test } from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const ROOT = path.join(path.dirname(fileURLToPath(import.meta.url)), '..');
const read = (rel) => fs.readFileSync(path.join(ROOT, rel), 'utf8');
const NAME = 'im-session-notice';

test('the notice of a conversation has one name from the core to the page', () => {
  // The core sends it, out of the grid's reply to something done in a session.
  const session = read('src-tauri/src/bridge/session.rs');
  const arm = /\n {8}"ChatterBoxSessionEventReply" => \{\n([\s\S]*?)\n {8}\}\n/.exec(session);
  assert.ok(arm, 'the core answers ChatterBoxSessionEventReply');
  assert.ok(arm[1].includes('Action::emit("' + NAME + '"'), 'and sends the notice from there');

  // On the way out it gets the id and the time the page keys its row by.
  const stamp = /\nfn stamp_event\([\s\S]*?\n\}\n/.exec(read('src-tauri/src/bridge/circuit.rs'));
  assert.ok(stamp, 'the events are stamped in one place');
  const top = /((?:"[a-z-]+"\s*\|\s*)*"[a-z-]+")\s*=>\s*\{\s*m\.entry\("id"\)/.exec(stamp[0]);
  assert.ok(top, 'some events are stamped at their top level');
  assert.ok(top[1].split('|').map((name) => name.trim()).includes('"' + NAME + '"'), 'the notice among them');

  // The bridge passes it on untouched, once.
  const list = /const PASSTHROUGH = \[([\s\S]*?)\];/.exec(read('src/js/core/sl-bridge.ts'));
  assert.ok(list, 'the bridge lists the events it passes on');
  const names = (list[1].match(/'[^']+'/g) || []).map((quoted) => quoted.slice(1, -1));
  assert.ok(names.includes(NAME), 'the notice among them');
  assert.equal(new Set(names).size, names.length, 'an event listed twice would arrive twice');

  // The page takes it.
  assert.ok(read('src/js/app.ts').includes("BeeTransport.on('" + NAME + "'"), 'the page listens for it');
});
