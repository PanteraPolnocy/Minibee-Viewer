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
  inOrder(logout, ['state.creds.clear();', 'state.logout_gen.fetch_add(1,', 'send_logout(&state).await?'], 'a logout');
});

test('the app going away logs a live session out, and waits for the grid no longer than a logout does', () => {
  // However the app ends - its window closed, a second press on the close
  // button, a restart into an update - the core hears of it in one place.
  const lib = read('lib.rs');
  const run = between(lib, '.build(tauri::generate_context!())', '\n}\n');
  inOrder(run, [
    '.run(|app, event| {',
    'if let tauri::RunEvent::Exit = event {',
    'commands::logout_on_exit(app);'
  ], 'the way out');
  assert.ok(!lib.includes('.run(tauri::generate_context!())'), 'the app is not run without that place');

  // The grid is told by the steps of a logout by hand: every circuit out of
  // reach, the others closed, and the request sent so that it is sent again
  // when it is lost.
  const commands = read('commands.rs');
  const said = between(commands, 'async fn send_logout(', '\n}\n');
  inOrder(said, [
    'let (s, agent, sess) = active_ids(state)?;',
    'detach_all_sessions(state)',
    'other.close();',
    '"LogoutRequest"',
    'Ok(s)'
  ], 'a logout said');
  assert.match(said, /"LogoutRequest",\s*&json!\(\{ "AgentData": \[\{ "AgentID": agent, "SessionID": sess \}\] \}\),\s*true,\s*\)/);
  const logout = between(commands, 'pub async fn sl_logout(', '\n}\n');
  inOrder(logout, [
    'send_logout(&state).await?',
    'minibee-viewer://disconnected',
    'tokio::spawn(finish_logout(s));'
  ], 'a logout by hand');

  // A logout by hand lets the page go on and waits behind its back; the way
  // out has nothing to go on to, and waits itself - for the grid's reply, and
  // no longer than a logout does.
  const exit = between(commands, 'pub fn logout_on_exit(', '\n}\n');
  inOrder(exit, [
    'tauri::async_runtime::block_on(',
    'if let Ok(s) = send_logout(&state).await {',
    'finish_logout(s).await;'
  ], 'the way out');
  const finish = between(commands, 'async fn finish_logout(', '\n}\n');
  inOrder(finish, ['s.wait_logout_ack(LOGOUT_GRACE).await', 's.close();'], 'the end of a logout');
  assert.match(commands, /const LOGOUT_GRACE: Duration = Duration::from_secs\(3\);/);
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

test('a block made here is kept under the name its write to the grid carries', () => {
  // The grid sends a group invitation with its sender's name and no id for
  // them, so the core can only meet a block by the name it was made under:
  // the one sent to the grid, and the same one kept.
  const commands = read('commands.rs');
  const block = between(commands, 'pub async fn sl_block_agent(', '\n}\n');
  inOrder(block, [
    'let label = name.unwrap_or_default();',
    '"MuteName": vstr(&label),',
    's.note_block(&agent_id, &label);'
  ], 'a block');
  const unblock = between(commands, 'pub async fn sl_unblock_agent(', '\n}\n');
  inOrder(unblock, ['"RemoveMuteListEntry"', 's.note_unblock(&agent_id);'], 'an unblock');
  const circuit = read('bridge/circuit.rs');
  assert.ok(between(circuit, 'pub fn note_block(', '\n    }\n').includes('st.note_block(id, name);'), 'handed on to the session with its name');
  assert.ok(between(circuit, 'pub fn note_unblock(', '\n    }\n').includes('st.note_unblock(id);'), 'as an unblock is');
});

test('the object list looks again by itself sooner than a question may be asked again', () => {
  // After a Load the panel asks for the list twice more by itself, and every
  // asking is also the retry for what the simulator has left unanswered. A
  // question released sooner than the last of those looks goes out again
  // for every object in range, each time.
  const panel = fs.readFileSync(path.join(ROOT, 'src/js/ui/interact.ts'), 'utf8');
  const looks = /\[(\d+), (\d+)\]\.forEach\(function \(delayMs\) \{/.exec(panel);
  assert.ok(looks, 'the panel looks again by itself, twice');
  const commands = read('commands.rs');
  const age = /const PROPS_RETRY_AFTER_MS: u64 = ([\d_]+);/.exec(commands);
  assert.ok(age, 'the core says how old a question has to be');
  const retryAfter = Number(age[1].replace(/_/g, ''));
  assert.ok(retryAfter > Number(looks[1]) && retryAfter > Number(looks[2]), 'older than either look comes');

  // Load releases what is that old, and only then starts its drain.
  const nearby = between(commands, 'pub async fn sl_nearby_objects(', '\n}\n');
  inOrder(nearby, ['s.allow_props_retry(PROPS_RETRY_AFTER_MS);', 'spawn_props_drain('], 'a Load');

  // A question is marked and released by the one clock, which never runs back.
  const circuit = read('bridge/circuit.rs');
  placed(circuit, [
    'st.objects.allow_props_retry(mono_ms(), min_age_ms);',
    'st.objects.take_needing_props(from, range, limit, mono_ms(), timeout_ms)'
  ]);
});
