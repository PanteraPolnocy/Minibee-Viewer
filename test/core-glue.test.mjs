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

test('a login handed on goes out the guarded way, and a reconnect called off goes no further', () => {
  // The steps of a login followed from server to server have tests of their
  // own, against stand-in servers. What those cannot see is what the real
  // login gives them to work with.
  const source = read('bridge/login.rs');
  const login = between(source, 'async fn login_with(', '\n}\n');
  inOrder(login, [
    'let logged_out = || logged_out_since(logout_gen_at_start, state.logout_gen.load(Ordering::SeqCst));',
    'proxy::exchange(ua, "POST", &url, &xml, "text/xml", &[], None, Duration::from_secs(90), true).await',
    'app.emit("minibee-viewer://login-progress", json!({ "message": words }))',
    'let parsed = follow_login(&url, &body, post, handed_on, &logged_out).await?;',
    'let login_ok ='
  ], 'a login');
  // Every server is asked by the one call that checks where it leads, and
  // the first of them is the grid's own.
  assert.equal(login.split('proxy::exchange(').length, 2, 'one way out');
  assert.match(login, /let post = \|url: String, xml: String\| async move \{\s*proxy::exchange\(/);
  const body = between(source, 'fn assemble_login_body(', '\n}\n');
  assert.ok(body.includes('let url = grid_login_url(&cs("grid"));'), 'the first address follows from the grid alone');

  // The steps themselves ask nobody but through what they are given.
  const follow = between(source, 'async fn follow_login<', '\n}\n');
  assert.equal(follow.split('post(').length, 2, 'asked in one place');
  for (const other of ['proxy::exchange', 'reqwest', 'state.']) {
    assert.ok(!follow.includes(other), 'and by nothing else: ' + other);
  }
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

test('a region is asked for its capabilities until they come, by one asker at a time', () => {
  // A teleport's and a region crossing's answer arrive over the event queue
  // alone, and the queue is named by the region's capabilities: a region
  // that was slow to hand them out once must not stay without them.
  const circuit = read('bridge/circuit.rs');
  const ask = between(circuit, 'pub fn refresh_caps(', '\n    }\n');
  inOrder(ask, [
    'let Some(turn) = self.region_seed.lock().unwrap().begin(&seed_url, &sim_ip) else {',
    'return;',
    'tokio::spawn(async move {',
    'me.refresh_region_caps(&app, turn, &seed_url, &sim_ip).await;',
    'me.region_seed.lock().unwrap().end(turn);'
  ], 'an asking');
  // A region change asks through that place and no other.
  assert.match(circuit, /Action::RefreshCaps \{ seed_url, sim_ip \} => \{\s*self\.refresh_caps\(app, seed_url, sim_ip\);\s*\}/);
  assert.equal(circuit.split('.refresh_region_caps(').length, 2, 'the asking itself is started in one place');

  const refresh = between(circuit, 'async fn refresh_region_caps(', '\n    }\n');
  inOrder(refresh, [
    'let still_asked = || !self.is_closed() && self.region_seed.lock().unwrap().holds(turn);',
    'let caps = loop {',
    'fetch_region_caps(&state, seed_url, sim_ip, &session_uuid).await;',
    'break caps;',
    'failed += 1;',
    'if failed == 1 && self.is_live(app) {',
    'emit_caps_status(app, None, "region-cross");',
    'let Some(pause) = seed_retry_pause(failed) else {',
    'tokio::time::sleep(pause).await;',
    'let seed = self.region_seed.lock().unwrap();',
    'if self.is_closed() || !seed.holds(turn) {\n                return;\n            }',
    'emit_caps_status(app, Some(&caps), "region-cross");',
    'self.set_caps(caps);',
    'crate::bridge::eventqueue::start(',
    'interest_list_360(&state, self).await;'
  ], 'a region asked for its capabilities');
  assert.match(refresh, /let Some\(pause\) = seed_retry_pause\(failed\) else \{\s*crate::dlog!\([^;]*\);\s*return;\s*\};/, 'asked often enough, it is given up');
  // An answer, and a wait, can each outlast the session or the stay in the
  // region: what comes after either is for the asking that still counts.
  const asked = refresh.split('if !still_asked() {\n                return;\n            }');
  assert.equal(asked.length, 3, 'looked at twice in each round');
  assert.ok(asked[0].trimEnd().endsWith('fetch_region_caps(&state, seed_url, sim_ip, &session_uuid).await;'), 'right behind the answer');
  assert.ok(asked[1].trimEnd().endsWith('tokio::time::sleep(pause).await;'), 'and right behind the wait');
  // The queue is started with the seed still held, and the request that can
  // take its time comes after that is let go.
  const taken = between(refresh, 'let seed = self.region_seed.lock().unwrap();', '\n        }\n');
  assert.ok(taken.includes('crate::bridge::eventqueue::start(') && !taken.includes('.await'), 'nothing waited for with the seed held');

  // The login's own seed is the session's from its start: held for a queue
  // that goes away, and asked at once when the login brought no capabilities.
  const login = between(read('bridge/login.rs'), 'async fn login_with(', '\n}\n');
  inOrder(login, [
    'let seed = if login_ok { login_seed(&parsed) } else { None };',
    'fetch_login_seed_caps(&state, seed_url, sim_ip, session_id).await',
    '*state.login_seed.lock().unwrap() = seed;',
    'Ok(json!({'
  ], 'a login');
  const kept = login.split('if login_ok && logged_out() {')[2];
  assert.ok(kept.includes('*state.login_seed.lock().unwrap() = seed;'), 'kept only for a login that was not ended meanwhile');
  assert.equal(login.split('state.login_seed').length, 2, 'and kept in that one place');
  const start = between(read('commands.rs'), 'pub async fn sl_start_session(', '\n}\n');
  assert.equal(start.split('state.login_seed').length, 2, 'the start takes it once, before anything can refuse it');
  inOrder(start, [
    'let login_seed = state.login_seed.lock().unwrap().take();',
    'if resumed_after_logout(resumed, state.creds.holds_login()) {',
    'circuit::open(',
    'crate::bridge::caps::emit_caps_status(&app, Some(&caps_map), "connect");',
    'if let Some((seed_url, seed_ip)) = login_seed {'
  ], 'a session started');
  assert.match(
    start,
    /if let Some\(\(seed_url, seed_ip\)\) = login_seed \{\s*if caps_map\.is_empty\(\) \{\s*session\.refresh_caps\(&app, seed_url, seed_ip\);\s*\} else \{\s*session\.note_seed\(&seed_url, &seed_ip\);\s*\}\s*\}/
  );
});

test('an event queue that fails is asked on, and one that is gone is asked for again', () => {
  const eventqueue = read('bridge/eventqueue.rs');
  // A queue that is polled already is not taken away from its poll: the
  // sign-off of the poll replaced would go to the queue the new one asks.
  const begin = between(eventqueue, 'pub fn start(', '\n}\n');
  inOrder(begin, ['if session.polls_event_queue(&cap_url) {', 'return;', 'session.set_eq_task(handle, poll);'], 'a poll started');
  const circuit = read('bridge/circuit.rs');
  assert.ok(
    between(circuit, 'pub fn polls_event_queue(', '\n    }\n').includes('!task.is_finished() && poll.polls(cap_url)'),
    'a poll that has ended polls nothing'
  );

  const poll = between(eventqueue, 'fn spawn(', '\n}\n');
  inOrder(poll, [
    'let held_full = started.elapsed().as_secs_f64() >= MIN_HOLD_SECS;',
    'let answer = result.as_ref().ok().map(|ex| (ex.status, ex.body.as_str(), ex.content_type.as_str()));',
    'let parsed = match judge(answer, held_full) {',
    'Poll::Events(parsed) => parsed,'
  ], 'a poll judged');

  // The sim's "no events" ends a run of failures, and the banner too when
  // the sim said it itself.
  const quiet = between(poll, 'Poll::Quiet { answered } => {', 'Poll::Gone => {');
  inOrder(quiet, ['errors = 0;', 'if answered && down {', 'down = false;', 'say_queue_up(&app, &session);', 'continue;'], 'a quiet poll');

  // A queue that is gone: a left region's ends without a word, the session's
  // own is asked for again, and only when that cannot be is the user told.
  const gone = between(poll, 'Poll::Gone => {', 'Poll::Failed => {');
  inOrder(gone, [
    'shared.alive.store(false, Ordering::SeqCst);',
    'if !session.is_current_eq(&cap_url) {',
    '} else if session.recover_eq(&app) {',
    '} else if session.is_live(&app) {',
    'crate::bridge::caps::emit_event_queue_down(&app, &session.caps_map(), false);',
    'break;'
  ], 'a queue gone');
  const recover = between(circuit, 'pub fn recover_eq(', '\n    }\n');
  placed(recover, [
    'const EQ_MAX_RECOVER: u32 = 6;',
    'if self.is_closed() {',
    'let Some((seed_url, sim_ip)) = self.region_seed.lock().unwrap().seed.clone() else {',
    'if self.eq_recover.fetch_add(1, Ordering::SeqCst) >= EQ_MAX_RECOVER {'
  ]);
  assert.equal(recover.split('return false;').length, 4, 'three reasons not to ask');
  assert.match(recover, /return false;\s*\}\s*crate::dlog!\([^;]*\);\s*self\.refresh_caps\(app, seed_url, sim_ip\);\s*true$/, 'asked after all of them');
  assert.ok(!recover.includes('.await'), 'and the poll does not wait for the answer');

  // A queue that fails: tried again after a wait, and when it has failed
  // long enough under a circuit that answers, the user is told once and the
  // asking goes on. Only a left region's poll and a lost session's end.
  const failed = between(poll, 'Poll::Failed => {', '\n            };\n');
  inOrder(failed, [
    'let current = session.is_current_eq(&cap_url);',
    'match after_failure(errors, current, session.is_live(&app), session.circuit_alive()) {',
    'AfterFailure::Retry => {}',
    'AfterFailure::Down => {',
    'if !down {',
    'down = true;',
    'crate::bridge::caps::emit_event_queue_down(&app, &session.caps_map(), true);',
    'AfterFailure::End => {',
    'AfterFailure::Lost => {',
    'session.emit_live(&app, "session-lost", lost);',
    'tokio::time::sleep(pause_after(errors)).await;',
    'errors += 1;',
    'continue;'
  ], 'a poll failed');
  assert.ok(!between(failed, 'AfterFailure::Down => {', 'AfterFailure::End => {').includes('break;'), 'a queue that is down is asked on');
  assert.ok(between(failed, 'AfterFailure::End => {', 'AfterFailure::Lost => {').includes('break;'), 'a left one is not');
  assert.match(failed, /session\.emit_live\(&app, "session-lost", lost\);\s*break;/, 'nor one of a session that is lost');
  assert.equal(failed.split('break;').length, 3, 'and those are the two ways out');

  // An event reply ends a run of failures, gives the recovery its tries
  // back, and takes the banner down.
  const good = between(poll, '\n            };\n', 'if let Some(id) =');
  inOrder(good, ['errors = 0;', 'session.note_eq_healthy();', 'if down {', 'down = false;', 'say_queue_up(&app, &session);'], 'a poll that brought events');

  // Up or down, the page hears of it only from the session it shows.
  const up = between(eventqueue, 'fn say_queue_up(', '\n}\n');
  inOrder(up, ['if session.is_live(app) {', 'emit_caps_status(app, Some(&session.caps_map()), "eventqueue");'], 'a queue that answers again');
  // A queue that is down is told as a region without one, with the word of
  // whether it is still asked: the poll that goes on says yes, the one that
  // ends says no, and the banner's line follows that word.
  inOrder(between(read('bridge/caps.rs'), 'pub fn emit_event_queue_down(', '\n}\n'), [
    'asked_on: bool) {',
    'let left = caps_with_the_queue_down(caps);',
    'emit_assessment(app, Some(&left), assess_queue_down(&left, asked_on), "eventqueue");'
  ], 'a queue that is down');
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

test('a name taken off the block list goes to the grid beside no id, and is let through here at once', () => {
  // An entry made by name has no id of its own: the grid finds it by the
  // name, and the core's filter lets the name through from the same moment.
  const unblock = between(read('commands.rs'), 'pub async fn sl_unblock_name(', '\n}\n');
  inOrder(unblock, [
    'if name.trim().is_empty() {',
    'return Err(no_item());',
    '"RemoveMuteListEntry"',
    '"MuteData": [{ "MuteID": ZERO_UUID, "MuteName": vstr(&name) }],',
    '.await;',
    's.note_unblock_name(&name);'
  ], 'a name taken off');
  // The name is the grid's, and no word of it is for the log.
  assert.deepEqual(unblock.match(/dlog!\([^;]*;/g), ['dlog!("unblocked a name");']);
  const circuit = read('bridge/circuit.rs');
  assert.ok(between(circuit, 'pub fn note_unblock_name(', '\n    }\n').includes('st.note_unblock_name(name);'), 'handed on to the session');
  assert.ok(read('lib.rs').includes('commands::sl_unblock_name,'), 'and the page can ask for it');
});

test('an outfit is restored by asking for the objects that are not worn, and for those alone', () => {
  // What is worn is read from the session's own table, the comparison is
  // the one the core's tests hold, and nothing is asked for when it leaves
  // nothing over.
  const restore = between(read('bridge/outfit.rs'), 'pub async fn restore(', '\n}\n');
  inOrder(restore, [
    'let worn = session.own_worn();',
    'let missing = missing_objects(&objects, &worn);',
    'if missing.is_empty() {',
    'for it in missing {',
    'build_attach_message(&agent, &sess_uuid, &compound, it);',
    '"RezMultipleAttachmentsFromInv"'
  ], 'an outfit restored');
  assert.match(between(restore, 'if missing.is_empty() {', '}'), /^if missing\.is_empty\(\) \{\s*return;/);
  assert.ok(!restore.includes('for it in objects'), 'never the whole outfit by the count of what is worn');
  const circuit = read('bridge/circuit.rs');
  assert.ok(between(circuit, 'pub fn own_worn(', '\n    }\n').includes('st.objects.worn_by(&st.agent_id)'), 'what our own avatar wears');
});

test('a lure accepted is followed as the kind the core said it was', () => {
  // An offer and a summons reach the page as the same question, with the
  // core's word on which it is. The answer hands that word back, and the one
  // place that writes the request reads it: nothing said means an offer.
  const accept = between(read('commands.rs'), 'pub async fn sl_accept_teleport_offer(', '\n}\n');
  inOrder(accept, [
    'godlike: Option<bool>',
    'stand_before_teleport(&app, &s, &agent, &sess).await;',
    's.set_tp_target(None);',
    's.send_encoded("TeleportLureRequest", &lure_request(&agent, &sess, &lure_id, godlike.unwrap_or(false)), true)'
  ], 'a lure accepted');
});

test('a sit nobody answered is reported by the wait of that request, to the session it was made in', () => {
  // A sim can refuse a sit without a word, so each request has a wait of its
  // own. A wait that speaks for a later request says "no answer" seconds
  // after that one was made; one that speaks to whichever session is on
  // screen says it to a session that never asked.
  const sit = between(read('commands.rs'), 'pub async fn sl_object_sit(', '\n}\n');
  inOrder(sit, [
    'let ticket = s.begin_sit();',
    '"AgentRequestSit",',
    'tokio::spawn(async move {',
    'tokio::time::sleep(Duration::from_secs(10)).await;',
    'if let Some(verdict) = me.sit_timed_out(ticket) {',
    'me.emit_live(&app, "sit-state", verdict);'
  ], 'a sit asked for');
  assert.ok(!sit.includes('app.emit('), 'the verdict goes through the session, never past it');
  const circuit = read('bridge/circuit.rs');
  assert.ok(between(circuit, 'pub fn begin_sit(', '\n    }\n').includes('.map_or(0, |st| st.begin_sit())'), 'numbered by the engine');
  assert.ok(
    between(circuit, 'pub fn sit_timed_out(', '\n    }\n').includes('.and_then(|st| st.sit_timed_out(ticket))'),
    'and judged by it, under the number the request was given'
  );
});

test('a seat on the ground is the core\'s own to remember, and standing or flying ends it', () => {
  // The sim has no message for a seat on the ground, so the command that
  // asks for one is the only word of it - and the commands that end a seat
  // have to end that one too, or the avatar is held to be sitting for good.
  const commands = read('commands.rs');
  const ground = between(commands, 'pub async fn sl_sit_ground(', '\n}\n');
  inOrder(ground, ['AGENT_CONTROL_SIT_ON_GROUND).await;', 's.sit_on_ground();'], 'a sit on the ground');
  const standUp = between(commands, 'async fn send_stand_up(', '\n}\n');
  inOrder(standUp, ['AGENT_CONTROL_STAND_UP).await;', 's.stand();'], 'standing up');
  const fly = between(commands, 'pub async fn sl_set_flying(', '\n}\n');
  inOrder(fly, ['if flying && s.is_sitting() {', 's.stand();', 'AGENT_CONTROL_STAND_UP'], 'flying up from a seat');
  const circuit = read('bridge/circuit.rs');
  assert.ok(between(circuit, 'pub fn sit_on_ground(', '\n    }\n').includes('st.sit_on_ground();'));
  assert.ok(between(circuit, 'pub fn stand(', '\n    }\n').includes('st.stand();'));
  assert.ok(!circuit.includes('st.sitting ='), 'the seat is changed by the engine\'s own rules, not past them');
});

test('the stand-up made before a teleport is told to the page by the one who makes it', () => {
  // A teleport command answers whoever asked for the teleport, and that is
  // seldom the panel that shows the seat: left untold, it goes on showing a
  // seated avatar, with sitting down on the ground refused, after the avatar
  // has got up and gone.
  const commands = read('commands.rs');
  const stand = between(commands, 'pub(crate) async fn stand_before_teleport(', '\n}\n');
  inOrder(stand, [
    'if !s.is_sitting() {',
    'return;',
    'send_stand_up(s, agent, sess).await;',
    's.emit_live(app, "sit-state", crate::bridge::events::SitState::standing());',
    'tokio::time::sleep(Duration::from_millis(1500)).await;'
  ], 'the stand-up before a teleport');
  assert.ok(!stand.includes('app.emit('), 'said through the session, so a session no longer on screen says nothing');
  // Every way of teleporting goes through it.
  for (const command of ['sl_teleport_to(', 'sl_teleport_to_agent(', 'sl_teleport_home(', 'sl_accept_teleport_offer(']) {
    const body = between(commands, 'pub async fn ' + command, '\n}\n');
    assert.ok(body.includes('stand_before_teleport(&app, &s, &agent, &sess).await;'), command);
  }
  assert.ok(
    between(read('bridge/landmarks.rs'), 'pub async fn sl_teleport_landmark(', '\n}\n')
      .includes('crate::commands::stand_before_teleport(&app, &s, &agent, &sess).await;'),
    'a landmark too'
  );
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

test('what a blocked resident hands over is filed in Trash by the step an offer declined by hand takes', () => {
  // A resident's offer is in the inventory before anyone is asked. The
  // engine can only name the copy; the session it runs in makes the move.
  const gate = between(
    read('bridge/session.rs'),
    'let is_reply_dialog = matches!(dialog, 5 | 6 | 23 | 24 | 39 | 40);',
    '// A message kept while the account was offline'
  );
  inOrder(gate, [
    'if dialog == 4 {',
    'actions.push(Action::DiscardOffer { object_id });',
    'return actions;'
  ], 'an offer from a blocked sender');
  assert.ok(!gate.includes('Action::send('), 'and nobody is answered');
  const run = between(read('bridge/circuit.rs'), 'Action::DiscardOffer { object_id } => {', '\n            }\n');
  placed(run, ['crate::bridge::inventory::discard_offer(&state, &me, &object_id).await;']);

  // A decline by hand files its copy the same way, once its answer is out.
  const respond = between(read('commands.rs'), 'pub async fn sl_inventory_offer_respond(', '\n}\n');
  inOrder(respond, [
    '"ImprovedInstantMessage"',
    'if decline_leaves_a_copy(group_notice, task, accept) {',
    'crate::bridge::inventory::discard_offer(&state, &session, &item).await;'
  ], 'a decline');

  // The move looks at both ids before it builds an address out of one, and
  // filing needs a Trash folder to file into.
  const inventory = read('bridge/inventory.rs');
  inOrder(between(inventory, 'pub async fn move_object(', '\n}\n'), [
    'if !is_object_id(object_id) || !is_object_id(folder_id) {',
    'session.cap("InventoryAPIv3")',
    'let url = format!("{base}/{kind}/{object_id}");'
  ], 'a move');
  inOrder(between(inventory, 'pub async fn discard_offer(', '\n}\n'), [
    'let trash = state.inv_trash.lock().unwrap().clone();',
    'if !is_object_id(object_id) || !is_object_id(&trash) {',
    'return;',
    'move_object(state, session, object_id, &trash).await'
  ], 'filing in Trash');
});

test('a teleport called off is the session\'s to know before the sim is told', () => {
  // The session keeps the notes of a trip that was called off to itself, so
  // it hears of the cancel first: no note slips out in between.
  const cancel = between(read('commands.rs'), 'pub async fn sl_teleport_cancel(', '\n}\n');
  inOrder(cancel, ['s.teleport_cancelled();', '"TeleportCancel"'], 'a cancel');
  const circuit = read('bridge/circuit.rs');
  placed(between(circuit, 'pub fn teleport_cancelled(&self) {', '\n    }\n'), ['st.teleport_cancelled();']);

  // Every teleport asked for goes through one door, which also lets an
  // earlier cancel go: the next trip's notes are its own.
  placed(between(circuit, 'pub fn set_tp_target(&self, target: Option<serde_json::Value>) {', '\n    }\n'), [
    'st.teleport_requested(target);'
  ]);
  const commands = read('commands.rs');
  for (const ask of ['pub async fn sl_teleport_to(', 'pub async fn sl_teleport_to_agent(', 'pub async fn sl_teleport_home(',
    'pub async fn sl_accept_teleport_offer(']) {
    assert.ok(between(commands, ask, '\n}\n').includes('s.set_tp_target('), 'through it: ' + ask);
  }
  assert.ok(between(read('bridge/landmarks.rs'), 'pub async fn sl_teleport_landmark(', '\n}\n').includes('s.set_tp_target(target);'),
    'and a landmark\'s too');
});

test('a diagnostic log is asked for where the app starts and nowhere else, by its switch or its variable', () => {
  const diag = read('diaglog.rs');
  // The app's own arguments and its own environment, and nothing a page says.
  placed(between(diag, 'pub fn wants_logging() -> bool {', '\n}\n'), [
    'asks_for_log(std::env::args(), std::env::var("MINIBEE_ENABLE_LOGFILES").ok().as_deref())'
  ]);
  // The log is opened for one who asked, and that is the one place it is
  // switched on.
  const init = between(diag, 'pub fn init() {', '\n}\n');
  assert.match(init, /^pub fn init\(\) \{\s+if !wants_logging\(\) \{\s+return;\s+\}/, 'nothing happens for one who did not ask');
  placed(init, ['ENABLED.store(true, Ordering::Relaxed);']);
  assert.equal(diag.split('ENABLED.store(').length, 2, 'switched on in one place');
  // It is opened as the app is set up, once, and no command of the page can
  // open it later.
  const lib = read('lib.rs');
  placed(between(lib, '.setup(|app| {', 'commands::log_about();'), ['diaglog::init();']);
  assert.equal(lib.split('diaglog::init(').length, 2, 'opened once');
  assert.ok(!read('commands.rs').includes('diaglog::init'), 'and by no command');
});
