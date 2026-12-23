// Checks of the core where none of its own tests can stand: a session cannot
// be built without a grid to talk to, so what the core does around one is
// read here as it is written - the order of its steps, which is what the
// cases below depend on.

import { test } from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const ROOT = path.join(path.dirname(fileURLToPath(import.meta.url)), '..');
const read = (file) => fs.readFileSync(path.join(ROOT, 'src-tauri/src', file), 'utf8');

// What stands between two marks of a file, the first of them included.
function between(source, from, to) {
  const start = source.indexOf(from);
  assert.ok(start >= 0, 'the core has: ' + from);
  const end = source.indexOf(to, start + from.length);
  assert.ok(end > start, 'and after it: ' + to);
  return source.slice(start, end);
}

// The places of some steps in a text, each of which has to be there once.
function placed(text, steps) {
  return steps.map((step) => {
    assert.equal(text.split(step).length, 2, 'once: ' + step);
    return text.indexOf(step);
  });
}

function inOrder(text, steps, why) {
  const at = placed(text, steps);
  for (let i = 1; i < at.length; i += 1) {
    assert.ok(at[i - 1] < at[i], why + ': "' + steps[i - 1] + '" comes before "' + steps[i] + '"');
  }
}

test('voice endpoints of a region next door that answer late are not kept', () => {
  // They are asked for over the web, and the answer can take its time: by
  // then the session may be over, or the avatar in another region.
  const circuit = read('bridge/circuit.rs');
  const fetch = between(circuit, 'async fn fetch_neighbour_voice_caps(', '\n    }\n');
  inOrder(fetch, [
    'let home = *self.target.lock().unwrap();',
    'fetch_region_caps(',
    'let mut guard = state.neighbour_voice.lock().unwrap();',
    'if !self.is_live(app) || *self.target.lock().unwrap() != home {',
    'return;\n            }\n            guard.insert(',
    'self.emit_live(app, "voice-neighbours"'
  ], 'a late answer');

  // The list is emptied after what the check looks at has changed, so a
  // check made with the list held cannot be overtaken by an emptying.
  const detach = between(read('commands.rs'), 'fn detach_all_sessions(', '\n}\n');
  inOrder(detach, [
    '*state.active_session.lock().unwrap() = None;',
    'state.neighbour_voice.lock().unwrap().clear();'
  ], 'a session taken out');
  const retarget = between(circuit, 'Action::Retarget {', 'self.start_handshake(');
  inOrder(retarget, ['self.retarget(addr);', '.neighbour_voice'], 'a circuit turned to its new region');
  assert.match(retarget, /\.neighbour_voice\s*\.lock\(\)\s*\.unwrap\(\)\s*\.clear\(\);/);
});
