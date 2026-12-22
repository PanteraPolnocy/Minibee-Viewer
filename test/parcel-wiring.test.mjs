// The parcel stood on travels between the core and the page under names that
// are spelt in several places: the event the core describes a parcel with,
// and the command the Land tab asks for a parcel's own id and traffic with.
// The Land tab asks quietly - a refusal leaves two fields blank and shows no
// error - so a name spelt differently in one place would lose the answer
// without a sound. Each place is read here.

import { test } from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const ROOT = path.join(path.dirname(fileURLToPath(import.meta.url)), '..');
const read = (rel) => fs.readFileSync(path.join(ROOT, rel), 'utf8');

test('a parcel the core describes reaches the state whole', () => {
  // The bridge passes the core's event on untouched...
  const list = /const PASSTHROUGH = \[([\s\S]*?)\];/.exec(read('src/js/core/sl-bridge.ts'));
  assert.ok(list, 'the bridge lists the events it passes on');
  const names = (list[1].match(/'[^']+'/g) || []).map((quoted) => quoted.slice(1, -1));
  assert.ok(names.includes('parcel'), 'the parcel among them');

  // ...and the page hands the description to the state as it came: nothing
  // of the parcel held before is mixed into it.
  const handler = /BeeTransport\.on\('parcel', function \(parcel\) \{\n([\s\S]*?)\n {4}\}\);/.exec(read('src/js/app.ts'));
  assert.ok(handler, 'the page listens for it');
  assert.ok(handler[1].includes('BeeState.takeParcel(parcel);'), 'and hands the description over');
  assert.doesNotMatch(handler[1], /Object\.assign|patch\(\{\s*parcel\b/, 'the parcel held is not patched by hand');
});

test('the question about a parcel\'s own id and traffic has one name from the Land tab to the core', () => {
  // The Land tab asks the transport, the transport its adapter, by one name.
  const land = read('src/js/ui/land.ts');
  const asked = /function requestParcelExtras\(\) \{\n\s*BeeTransport\.([A-Za-z]+)\(\)\.catch\(/.exec(land);
  assert.ok(asked, 'the Land tab asks, and takes a refusal quietly');
  const method = asked[1];
  const transport = read('src/js/core/transport.ts');
  assert.ok(transport.includes('function ' + method + "() { return landCall('" + method + "', []); }"),
    'the transport passes the question to its adapter');
  assert.ok(transport.includes(method + ': ' + method), 'and offers it to the page');

  // The adapter asks the core, which lists the command and has it.
  const bridge = read('src/js/core/sl-bridge.ts');
  const invoked = new RegExp('function ' + method + "\\(\\) \\{ return invoke\\('([a-z_]+)'\\); \\}").exec(bridge);
  assert.ok(invoked, 'the adapter asks the core');
  assert.ok(bridge.includes(method + ': ' + method), 'and offers the question to the transport');
  const command = invoked[1];
  assert.ok(read('src-tauri/src/lib.rs').includes('commands::' + command + ','), 'the core lists the command');
  assert.match(read('src-tauri/src/commands.rs'), new RegExp('#\\[tauri::command\\]\\npub async fn ' + command + '\\('),
    'and has it');
});
