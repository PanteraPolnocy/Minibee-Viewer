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

test('a logout ends a reconnect that is under way, whichever of its steps it is at', () => {
  // The core logs in again by itself after a lost connection: a login over
  // the web, then the region's capabilities, then the start of the session.
  // A logout during any of these is the user ending the session.
  const REFUSED = 'return Err(ui_err("err.loggedOutDuringReconnect", json!({})));';
  const login = between(read('bridge/login.rs'), 'async fn login_with(', '\n}\n');
  placed(login, ['let logged_out = || logged_out_since(logout_gen_at_start, state.logout_gen.load(Ordering::SeqCst));']);
  const checks = login.split('if login_ok && logged_out() {');
  assert.equal(checks.length, 3, 'asked twice: once the login is back, and once everything is');
  assert.ok(checks[1].includes('state.creds.stash('), 'the first time before the login is stashed again');
  for (const after of checks.slice(1)) {
    assert.ok(after.slice(0, 300).includes(REFUSED), 'and each time a logout ends it');
  }
  assert.ok(!checks[2].includes('.await'), 'the second time with nothing left to wait for');
  assert.ok(checks[2].includes('Ok(json!({'), 'right before the answer goes back');

  // The last step is the page's to ask for, a moment later.
  const start = between(read('commands.rs'), 'pub async fn sl_start_session(', '\n}\n');
  inOrder(start, [
    'let resumed = params.get("resumed").and_then(|v| v.as_bool()).unwrap_or(false);',
    'if resumed_after_logout(resumed, state.creds.holds_login()) {',
    REFUSED,
    'detach_all_sessions(&state)',
    'circuit::open('
  ], 'a session resumed');

  // And a logout says so before anything in it can fail: with no session
  // left to log out of, it still ends the reconnect.
  const logout = between(read('commands.rs'), 'pub async fn sl_logout(', '\n}\n');
  inOrder(logout, ['state.creds.clear();', 'state.logout_gen.fetch_add(1,', 'active_ids(&state)?'], 'a logout');
});

test('a resident the name capability gave no name for is asked for over the circuit', () => {
  // The capability can fail for a whole request, answer with an error, list
  // an id as unknown or leave it out: each time the id is still to ask. Not
  // one a name is held for, though: the circuit answers with a legacy name,
  // and that would take the place of the display name held.
  const resolve = between(read('bridge/caps.rs'), 'async fn resolve_display_names(', '\n}\n');
  inOrder(resolve, [
    'session.cap("GetDisplayNames")',
    'session.request_uuid_names(ids).await;',
    'for chunk in ids.chunks(40) {',
    'let rows = named_rows(ex.status, &parsed);',
    'rich.extend(rows);',
    'let unnamed = session.filter_names_needed(ids_without_a_name(ids, &rich));',
    'session.request_uuid_names(&unnamed).await;'
  ], 'names asked for');
  // One request of several that fails ends nothing: the others are made, and
  // what it asked about is asked over the circuit with the rest.
  const requests = between(resolve, 'for chunk in ids.chunks(40) {', 'let unnamed =');
  assert.ok(!requests.includes('return') && !requests.includes('.await?'), 'no way out of the requests but their end');
});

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
