/**
 * Native-engine transport adapter.
 *
 * Implements the BeeTransport interface by talking straight to the Rust core:
 * inbound Tauri events (`minibee-viewer://<event>`) get re-emitted on the
 * BeeTransport bus the UI is already listening to, and every method here fires a
 * Rust command. The real login parsing (XML-RPC, classify, normalize, buddies,
 * payload) all lives in Rust (`bridge_login`); this file only drives the
 * MFA/TOS challenge loop. The circuit and protocol engine live in Rust too
 * (src-tauri/src/bridge/{circuit,session,eventqueue,caps}.rs,
 * src-tauri/src/{codec,bridge/login}.rs).
 */
const BeeSLBridge = (function () {
  'use strict';

  const t = BeeI18n.t;

  const ZERO_UUID = '00000000-0000-0000-0000-000000000000';

  let started = false;
  let agentId = '';
  let lastGrid = '';             // non-secret, so auto-reconnect can reuse it
  const names = new Map();       // id -> { label, displayName, userName }
  const buddies = new Set();     // lowercased buddy ids
  const buddyOnline = new Map(); // id -> bool
  let buddyRoster = [];          // keep the full buddy objects so a presence change can re-emit the list
  const groupNames = new Map();  // id -> name
  // Who waits for which answer of the grid (see askAndWait).
  const answerWaiters = new Set<{ key: string; give: (data: unknown) => void }>();

  function normId(id) {
    return String(id || '').toLowerCase();
  }

  // These events are forwarded to the BeeTransport bus untouched (BeeBridge
  // has already put the core's keyed lines in the UI language).
  const PASSTHROUGH = [
    'connected', 'disconnected', 'session-lost', 'caps-status', 'region', 'position', 'parcel',
    'chat', 'event', 'im', 'im-typing', 'im-roster', 'im-session-force-close', 'im-session-notice',
    'im-session-remap', 'im-session-started',
    'money-balance', 'radar-update', 'map-blocks', 'map-agents', 'stats',
    'teleport-started', 'teleport-progress', 'teleport-finish', 'teleport-failed',
    'teleport-offer', 'teleport-request', 'teleport-accepted', 'teleport-declined',
    'sit-state', 'object-properties', 'pay-price', 'mute-list', 'region-restart',
    'net-rate', 'covenant', 'covenant-text', 'parcel-access', 'parcel-object-owners',
    'script-source', 'script-created', 'notecard-source', 'notecard-created',
    'voice-neighbours', 'voice-call-invite', 'close-requested'
  ];

  // Registers every backend listener. The returned Promise doesn't resolve
  // until all of them are actually live, so the caller can await it before
  // starting the session - otherwise early `connected`/`region`/`position`
  // events can fire into the void before Tauri has wired up the handlers.
  function bindEvents() {
    const pending = [];

    // Not a backend event: the interface's own word that the list of chats
    // to keep closed has changed (see pushClosedChats).
    if (typeof BeeState !== 'undefined') BeeState.on('im-refused-chats', pushClosedChats);

    PASSTHROUGH.forEach(function (name) {
      pending.push(BeeBridge.listen('minibee-viewer://' + name, function (payload) {
        if (name === 'connected') seedFromConnected(payload);
        if (name === 'disconnected') forgetAccount();
        BeeTransport.emit(name, payload);
      }));
    });

    pending.push(BeeBridge.listen('minibee-viewer://names-updated', function (data) {
      (data && data.names || []).forEach(function (n) {
        if (n && n.id) names.set(normId(n.id), {
          label: n.name || n.userName || '',
          displayName: n.displayName || '',
          userName: n.userName || n.name || ''
        });
      });
      BeeTransport.emit('names-updated', data);
    }));

    pending.push(BeeBridge.listen('minibee-viewer://group-membership', function (data) {
      (data && data.groups || []).forEach(function (g) {
        if (g && g.id && g.name) groupNames.set(normId(g.id), g.name);
      });
    }));

    pending.push(BeeBridge.listen('minibee-viewer://group-names', function (data) {
      let added = false;
      (data && data.groups || []).forEach(function (g) {
        if (g && g.id && g.name && !groupNames.has(normId(g.id))) {
          groupNames.set(normId(g.id), g.name);
          added = true;
        }
      });
      if (added) BeeTransport.emit('group-names', data);
    }));

    // Join/leave replies come back asynchronously as group-action: resolve the
    // pending joinGroup/leaveGroup promise and forward it to the bus for the UI.
    pending.push(BeeBridge.listen('minibee-viewer://group-action', function (data) {
      BeeTransport.emit('group-action', data);
      answerCame((data && data.action) + ':' + normId(data && data.groupId), data);
    }));

    pending.push(BeeBridge.listen('minibee-viewer://buddy-online', function (data) {
      applyPresence(data && data.ids, true);
    }));
    pending.push(BeeBridge.listen('minibee-viewer://buddy-offline', function (data) {
      applyPresence(data && data.ids, false);
    }));
    // A friendship formed or ended mid-session (they accepted our offer / removed us).
    pending.push(BeeBridge.listen('minibee-viewer://buddy-added', function (data) {
      if (data && data.id) noteFriendship(data.id, data.name || '');
    }));
    pending.push(BeeBridge.listen('minibee-viewer://buddy-removed', function (data) {
      if (data && data.id) forgetBuddy(data.id);
    }));

    // Parcel-info lookup: resolve every pending fetchParcelInfo() for this
    // parcel, so concurrent lookups of the same id each get the reply.
    pending.push(BeeBridge.listen('minibee-viewer://parcel-info', function (data) {
      answerCame('parcel:' + normId(data && data.parcelId), data);
    }));

    return Promise.all(pending);
  }

  function seedFromConnected(payload) {
    if (!payload) return;
    if (payload.agent && payload.agent.id) {
      agentId = payload.agent.id;
      if (payload.agent.displayName) {
        names.set(normId(agentId), {
          label: payload.agent.displayName, displayName: payload.agent.displayName, userName: ''
        });
      }
    }
    // The roster belongs to this account: start it from the login reply, not
    // on top of a previous account's friends (a second login in the same run
    // used to inherit them, so offers to them were refused as "already friends").
    buddies.clear();
    buddyOnline.clear();
    buddyRoster = (payload.buddies || []).slice();
    buddyRoster.forEach(function (b) {
      if (b && b.id) {
        buddies.add(normId(b.id));
        buddyOnline.set(normId(b.id), !!b.online);
      }
    });
  }

  // Everything that describes the account that just logged out. Avatar and
  // group names are not account-specific and stay cached.
  function forgetAccount() {
    agentId = '';
    buddies.clear();
    buddyOnline.clear();
    buddyRoster = [];
  }

  // Apply a presence change from OnlineNotification/OfflineNotification and push
  // the whole roster back out. The UI's buddies-updated handler replaces the
  // list wholesale, so sending a partial payload would wipe out everyone else.
  function applyPresence(ids, online) {
    let changed = false;
    (ids || []).forEach(function (id) {
      const key = normId(id);
      if (buddyOnline.get(key) !== online) { buddyOnline.set(key, online); changed = true; }
    });
    if (!changed) return;
    buddyRoster.forEach(function (b) {
      if (b && b.id && buddyOnline.has(normId(b.id))) b.online = buddyOnline.get(normId(b.id));
    });
    BeeTransport.emit('buddies-updated', buddyRoster.slice());
  }

  // A friendship formed mid-session: the sim never re-sends the roster, so grow
  // it locally the way login would have. Presence may already be known - the
  // sim can send OnlineNotification around the accept - so honour it.
  function noteFriendship(id, name) {
    const key = normId(id);
    if (!key || key === ZERO_UUID || buddies.has(key)) return;
    buddies.add(key);
    buddyRoster.push({
      id: id,
      name: name || id,
      displayName: name || '',
      userName: '',
      online: buddyOnline.get(key) === true,
      // A fresh friendship grants online-status visibility both ways.
      rightsHas: 1,
      rightsGiven: 1
    });
    invoke('sl_resolve_display_names', { ids: [id] }).catch(function () {});
    BeeTransport.emit('buddies-updated', buddyRoster.slice());
  }

  // The reverse: drop someone from the local roster and tell the UI.
  function forgetBuddy(id) {
    const key = normId(id);
    buddies.delete(key);
    buddyOnline.delete(key);
    const before = buddyRoster.length;
    buddyRoster = buddyRoster.filter(function (b) { return b && normId(b.id) !== key; });
    if (buddyRoster.length !== before) BeeTransport.emit('buddies-updated', buddyRoster.slice());
  }

  function invoke(cmd: string, args?: Record<string, unknown>) {
    return BeeBridge.invoke(cmd, args || {});
  }

  // Ask the core something the grid answers with an event of its own, and wait
  // for that answer. Whoever asks is waiting before the question leaves: the
  // answer comes by another road than the core's word that the question was
  // sent, and from a grid next door it can be the first to arrive. When
  // nobody answers within `ms`, the answer is `late`.
  function askAndWait(key, ask, ms, late) {
    return new Promise(function (resolve, reject) {
      const over = function () {
        clearTimeout(timer);
        answerWaiters.delete(waiter);
      };
      const timer = setTimeout(function () { over(); resolve(late); }, ms);
      const waiter = { key: key, give: function (data) { over(); resolve(data); } };
      answerWaiters.add(waiter);
      ask().catch(function (err) { over(); reject(err); });
    });
  }

  function answerCame(key, data) {
    answerWaiters.forEach(function (waiter) {
      if (waiter.key === key) waiter.give(data);
    });
  }

  function findCap(caps, name) {
    if (!caps) return '';
    return caps[name] || caps[name.toLowerCase()] || '';
  }

  // --- login (Rust owns the parsing/orchestration; this is just the challenge loop) ---

  // The MFA "remember this device" record, one settings key per account. What
  // is stored is opaque: the grid's hash sealed by the core under the account
  // password (bridge/mfa.rs). This side never sees the hash itself.
  function mfaKey(credentials) {
    // "First Last", "first.last" and "first_last" are the same account, and a
    // lone name implies the "Resident" surname - normalize so the remembered
    // record is found no matter which spelling was typed this time.
    let user = String(credentials.username || '').trim().toLowerCase().replace(/[\s._]+/g, '.');
    user = user.replace(/\.resident$/, '');
    return 'minibee-mfa-' + (credentials.grid || 'agni') + '-' + user;
  }
  function loadMfaRecord(credentials) {
    const record = BeeUtils.storageGet(mfaKey(credentials), '');
    return typeof record === 'string' ? record : '';
  }
  function saveMfaRecord(key, sealed, remember) {
    if (remember && sealed) BeeUtils.storageSet(key, sealed);
    else BeeUtils.storageRemove(key);
  }
  // The key a successful login remembered its record under, so a reconnect
  // (which has no credentials on this side) can keep the record fresh.
  let rememberedMfaKey = '';

  const GRID_NAMES = { agni: 'Second Life', aditi: 'Second Life Beta' };

  async function login(credentials) {
    try {
      const h = await invoke('bridge_health');
      if (!h || !h.ok) throw new Error('unavailable');
    } catch (_e) {
      throw new Error(t('login.backendUnavailable'));
    }
    if (!started) { await bindEvents(); started = true; }

    const storageKey = mfaKey(credentials);
    // The sealed record rides along with the password that opens it. A wrong
    // password opens nothing, so no hash goes out and the grid's own verdict
    // stands; a right one skips the code prompt in a single round-trip.
    const session = {
      token: '', agreeToTos: false, readCritical: false, mfaHash: '',
      storedMfa: loadMfaRecord(credentials), rememberMfa: undefined
    };
    let resp = null;
    for (let attempt = 0; attempt < 12; attempt++) {
      resp = await invoke('bridge_login', { payload: {
        username: credentials.username, password: credentials.password,
        grid: credentials.grid || 'agni', start: credentials.start || 'last',
        token: session.token, mfaHash: session.mfaHash, mfaSealed: session.storedMfa,
        agreeToTos: session.agreeToTos, readCritical: session.readCritical
      } });
      const c = resp.classified || {};
      if (c.ok) {
        rememberedMfaKey = '';
        if (resp.mfaSealed) {
          // A fresh code decides by its checkbox; a login that rode the
          // remembered record keeps remembering (the grid may have rotated it).
          const remember = session.rememberMfa !== undefined ? session.rememberMfa : !!resp.mfaStoredUsed;
          saveMfaRecord(storageKey, resp.mfaSealed, remember);
          if (remember) rememberedMfaKey = storageKey;
        }
        break;
      }
      // A failure can still rotate the hash; echo the newest one back on the
      // next attempt or the server keeps treating ours as stale.
      if (c.mfaHash) session.mfaHash = c.mfaHash;
      if (c.type === 'update') {
        // The server wants a newer viewer, so surface its message (it carries
        // the version / update guidance) instead of routing to the TOS/MFA UI.
        throw new Error(c.message || t('login.outdated'));
      }
      if (c.type === 'error') {
        // A rejected token is the only failure that condemns the submitted MFA
        // state. A plain bad-password ('key') must NOT touch the remembered
        // record, or every typo re-arms the MFA challenge for days.
        if (session.token) {
          session.token = '';
          session.mfaHash = '';
          throw new Error(t('login.mfaRejected'));
        }
        // The grid's own words for a refusal; ours only when it sent none.
        throw new Error(c.message || t('login.failed'));
      }
      if (c.type === 'mfa' && session.storedMfa) {
        // The password was right (a wrong one fails as 'key' before this) and
        // the grid still wants a code, so the remembered record is stale: it
        // either did not open (sealed under an old password) or has expired
        // grid-side. Drop it; a fresh one is sealed once the code is accepted.
        session.storedMfa = '';
        BeeUtils.storageRemove(storageKey);
      }
      const onChallenge = credentials.onChallenge;
      if (!onChallenge) throw new Error(t('login.needsInteraction'));
      const answer = await onChallenge({ type: c.type, message: c.message, attempt: attempt });
      if (!answer || answer.action === 'decline') throw new Error(t('login.cancelled'));
      if (c.type === 'tos') { session.agreeToTos = true; session.token = ''; continue; }
      if (c.type === 'critical') { session.readCritical = true; session.token = ''; continue; }
      if (c.type === 'mfa') {
        const token = String(answer.token || '').replace(/\s/g, '');
        if (!token) throw new Error(t('login.mfaRequired'));
        session.token = token;
        session.rememberMfa = answer.rememberMfa !== false;
        continue;
      }
      throw new Error(c.message || t('login.failed'));
    }
    if (!resp || !resp.classified || !resp.classified.ok || !resp.parsed) {
      throw new Error(t('login.failedRepeatedly'));
    }
    lastGrid = credentials.grid || 'agni';
    return finishSession(resp, lastGrid);
  }

  // Spin up the UDP session + EventQueue from a login/relogin response and hand
  // back the `connected` payload. Shared by both initial login and auto-reconnect;
  // `resumed` marks the latter, which keeps its conversations on screen.
  async function finishSession(resp, grid, resumed?) {
    const data = resp.parsed;
    const caps = (resp.seedCaps && resp.seedCaps.ok && resp.seedCaps.caps) || {};
    // A stub until the first ParcelProperties lands. It has no name: the top
    // bar shows a stub as "Land" and the Land tab skips it (stub: true).
    const parcel = {
      localId: 0, name: '', desc: '', area: 0, primsUsed: 0, primsTotal: 0,
      ownerId: data.agent.id, ownerName: data.agent.displayName, canEdit: true, access: 0,
      pushRestricted: false, allowBuild: false, allowScripts: true, musicUrl: '', mediaUrl: '', stub: true
    };
    const connected = {
      agent: data.agent,
      region: data.region,
      grid: grid,
      gridName: GRID_NAMES[grid] || grid,
      mapServerUrl: getMapServerUrl(),
      buddies: data.buddies || [],
      parcel: parcel,
      position: data.spawnPosition || { x: 128, y: 128, z: 25 },
      motd: (resp.login && resp.login.message) || ''
    };

    await invoke('sl_start_session', {
      params: {
        agentId: data.agent.id,
        sessionId: data.sessionId,
        circuitCode: data.circuitCode,
        simIp: data.simIp,
        simPort: data.simPort,
        caps: caps,
        eventQueueCapUrl: findCap(caps, 'EventQueueGet'),
        // The chats this account turned away (see BeeState.refusedChats): the
        // core has to know before the first invitation can arrive.
        closedChats: typeof BeeState !== 'undefined' && typeof BeeState.refusedChats === 'function'
          ? BeeState.refusedChats(data.agent.id)
          : [],
        // The conversations of the session this one replaces are still on
        // screen: the core carries over what it knew of them.
        resumed: !!resumed,
        connected: connected
      }
    });

    // Resolve buddy display names through the cap (Rust falls back to UDP).
    const ids = (data.buddies || []).map(function (b) { return b.id; }).filter(Boolean);
    if (ids.length) invoke('sl_resolve_display_names', { ids: ids }).catch(function () {});

    return connected;
  }

  // Auto-reconnect: the Rust core replays the cached login (bridge_relogin),
  // then we run the same session-start path as a fresh login. The password is
  // never held on the JS side - only the core keeps it, obfuscated - and the
  // login form empties its field once the grid has accepted it.
  async function reconnect() {
    if (!started) { await bindEvents(); started = true; }
    const resp = await invoke('bridge_relogin');
    if (!resp || !resp.classified || !resp.classified.ok || !resp.parsed) {
      throw new Error(t('login.reconnectFailed'));
    }
    // The core seals the replayed login's hash too, so a remembered record
    // stays current if the grid rotated it.
    if (resp.mfaSealed && rememberedMfaKey) saveMfaRecord(rememberedMfaKey, resp.mfaSealed, true);
    return finishSession(resp, lastGrid || 'agni', true);
  }

  function logout() {
    return invoke('sl_logout').catch(function () {});
  }

  function start() { /* Rust already starts the circuit + EventQueue in sl_start_session. */ }
  function stop() { /* circuit teardown happens on logout / session-lost anyway. */ }

  // --- chat / IM ---

  // ChatType on the wire is numeric: whisper 0, normal 1,
  // shout 2. The UI hands us the volume as a string, so we map it here - a raw
  // string would fail serde's i64 deserialize and silently drop the whole send.
  const CHAT_TYPES = { whisper: 0, normal: 1, shout: 2 };
  function sendChat(text, options) {
    const opts = options || {};
    let chatType = opts.type;
    if (typeof chatType === 'string') chatType = CHAT_TYPES[chatType];
    if (typeof chatType !== 'number') chatType = 1; // normal
    return invoke('sl_chat_send', { message: text, channel: opts.channel || 0, chatType: chatType });
  }

  function imTarget(sessionId) {
    const session = (typeof BeeState !== 'undefined' && BeeState.get().imSessions) ? BeeState.get().imSessions[sessionId] : null;
    if (session && session.type && session.type !== 'p2p') {
      return { toId: ZERO_UUID, imId: sessionId, dialog: 17, fromGroup: session.type === 'group' };
    }
    // P2P: the session id is agentId XOR otherId, so XOR it back to recover the peer.
    return { toId: BeeUtils.xorSessionId(agentId, sessionId), imId: '', dialog: 0, fromGroup: false };
  }

  function sendIm(sessionId, text) {
    const t = imTarget(sessionId);
    return invoke('sl_im_send', { toId: t.toId, imId: t.imId, dialog: t.dialog, text: text, fromGroup: t.fromGroup });
  }

  // Rust action commands come back as { ok: true }, but the UI checks { sent: true }.
  function sent(cmd, args) {
    return invoke(cmd, args || {}).then(function () { return { sent: true }; });
  }

  function sendTypingState(sessionId, typing) {
    // Typing is a P2P-only IM (dialog 41/42); a group/conference sessionId is a
    // real session UUID, not a P2P XOR bucket, so only fire this for real P2P.
    const t = imTarget(sessionId);
    if (t.dialog !== 0) return Promise.resolve();
    return invoke('sl_send_typing', { toId: t.toId, typing: !!typing });
  }

  // --- groups ---

  // Join/leave are async: the sim answers with JoinGroupReply/LeaveGroupReply
  // (Rust 'group-action'). Resolve with { success } so the profile UI can react,
  // instead of the fire-and-forget send ack.
  function groupAction(action, command, groupId) {
    return askAndWait(action + ':' + normId(groupId), function () {
      return invoke(command, { groupId: groupId });
    }, 15000, { success: false, timedOut: true });
  }
  function joinGroup(groupId) { return groupAction('join', 'sl_group_join', groupId); }
  function leaveGroup(groupId) { return groupAction('leave', 'sl_group_leave', groupId); }
  function activateGroup(groupId) { return sent('sl_group_activate', { groupId: groupId || '' }); }
  function saveGroupTitle(groupId, roleId) { return sent('sl_group_save_title', { groupId: groupId, roleId: roleId }); }

  // --- friendship / calling cards ---

  function offerFriendship(destId, message) {
    // The sim never sends an "already friends" reply, but we know our own
    // roster, so short-circuit locally to satisfy the UI's alreadyFriend branch.
    if (isBuddy(destId)) return Promise.resolve({ sent: false, alreadyFriend: true });
    // The recipient reads the offer in our language, as the full viewer sends it.
    return sent('sl_offer_friendship', {
      toId: destId,
      message: message || t('people.friendshipOfferMessage')
    });
  }
  function removeFriendship(destId) {
    // Mirror offerFriendship's local short-circuit: the sim sends no "not a
    // friend" reply, but the roster is ours to check.
    if (!isBuddy(destId)) return Promise.resolve({ sent: false, notFriend: true });
    return sent('sl_remove_friendship', { otherId: destId }).then(function (r) {
      // The sim won't echo the roster for our own removal, so drop them locally.
      forgetBuddy(destId);
      return r;
    });
  }
  function acceptCallingCard(transactionId) { return sent('sl_accept_calling_card', { transactionId: transactionId }); }
  function declineCallingCard(transactionId) { return sent('sl_decline_calling_card', { transactionId: transactionId }); }
  function acceptFriendship(transactionId, fromId, fromName) {
    return sent('sl_accept_friendship', { transactionId: transactionId }).then(function (r) {
      // Accepting forms the friendship right away; the sim follows up with
      // presence, never with a roster, so the roster entry is on us.
      if (fromId) noteFriendship(fromId, fromName || '');
      return r;
    });
  }
  function declineFriendship(transactionId) { return sent('sl_decline_friendship', { transactionId: transactionId }); }

  // --- money ---

  function payResident(destId, amount, description) {
    return sent('sl_pay', { destId: destId, amount: Math.trunc(amount), description: description || '' });
  }

  // --- inventory ---

  // IM_INVENTORY_OFFERED to another resident; the core builds the bucket.
  function giveInventory(destId, item) {
    return sent('sl_inventory_give', {
      toId: destId,
      itemId: (item && item.itemId) || '',
      assetType: Math.trunc(Number(item && item.assetType) || 0),
      name: (item && item.name) || ''
    });
  }

  // --- chat sessions (conference / group) ---

  // The chats the core is to keep closed. BeeState decides which (a group
  // chat the user closed, a muted group with no tab open) and says so with
  // 'im-refused-chats'; the core does the refusing. The list goes over whole,
  // one call behind the other, and what must not overtake it - the start of
  // a chat the user just asked for again - waits on the same chain.
  let closedChatsSync: Promise<any> = Promise.resolve();
  function pushClosedChats(ids) {
    const list = Array.isArray(ids) ? ids.slice() : [];
    closedChatsSync = closedChatsSync.then(function () {
      return invoke('sl_set_closed_chats', { ids: list });
    }).catch(function () {});
    return closedChatsSync;
  }

  function openGroupChat(groupId, groupName) {
    // IM dialog 15 (IM_SESSION_GROUP_START) starts the group session, and its id
    // IS the group id. It goes out behind any word still on its way to the
    // core that this chat is wanted again: the core turns away the replies
    // of a chat it holds closed, and the tab would open onto nothing.
    closedChatsSync.then(function () {
      return invoke('sl_im_send', { toId: groupId, imId: groupId, dialog: 15, text: '', fromGroup: true });
    }).catch(function () {});
    // Emit im-session-open so the UI shows the tab right away.
    BeeTransport.emit('im-session-open', { sessionId: groupId, type: 'group', title: groupName || '' });
    return { sessionId: groupId, type: 'group', title: groupName || '' };
  }
  function startConference(agentIds, title) {
    const tempId = BeeUtils.uuid();
    const label = title || t('im.conference');
    // Open the tab SYNCHRONOUSLY (before the cap POST) so it already exists when
    // the sim's ChatterBoxSessionStartReply arrives to remap temp->real id.
    // Otherwise the remap runs first, no-ops, and the roster spawns a 2nd tab.
    BeeTransport.emit('im-session-open', { sessionId: tempId, type: 'conference', title: label });
    invoke('sl_chat_session_start_conference', { tempSessionId: tempId, agentIds: agentIds || [] })
      .catch(function () { /* the start reply / force-close will surface any failure */ });
    return { sessionId: tempId, type: 'conference', title: label };
  }
  function inviteToSession(sessionId, agentIds) {
    return invoke('sl_chat_session_invite', { sessionId: sessionId, agentIds: agentIds || [] }).then(function () { return { sent: true }; });
  }
  // A moderator takes away, or gives back, one participant's text chat or
  // voice in a group's chat; the two are apart.
  function moderateSession(sessionId, agentId, muted, voice) {
    return invoke('sl_chat_session_moderate', {
      sessionId: sessionId, agentId: agentId, muted: !!muted, voice: !!voice
    }).then(function () { return { sent: true }; });
  }
  function moderateSessionText(sessionId, agentId, muteText) {
    return moderateSession(sessionId, agentId, muteText, false);
  }
  function moderateSessionVoice(sessionId, agentId, muteVoice) {
    return moderateSession(sessionId, agentId, muteVoice, true);
  }
  // The earlier messages of the private conversation with a resident, as the
  // grid keeps them. The core decides whether anything is asked for (once a
  // login, only with chat logs of people on) and leaves out what already
  // stands in the conversation: { ok, rows } or { ok: false, reason }.
  function imHistory(peerId) {
    return invoke('sl_im_history', { agentId: peerId });
  }
  function leaveImSession(sessionId) {
    const session = (typeof BeeState !== 'undefined' && BeeState.get().imSessions) ? BeeState.get().imSessions[sessionId] : null;
    // P2P (untyped) has no server-side session, so there's nothing to leave.
    if (!session || !session.type || session.type === 'p2p') return;
    // The leave is what takes us off the session's roster; the cap's decline
    // answers an invitation that may still be waiting on it (a call ringing).
    invoke('sl_chat_session_leave', { sessionId: sessionId }).catch(function () {});
    invoke('sl_chat_session_decline', { sessionId: sessionId }).catch(function () {});
  }

  // --- parcel ---

  function updateParcel(data) {
    BeeTransport.emit('parcel-updated', data); // optimistic echo so the land tab updates right away
    return invoke('sl_update_parcel', { parcel: data });
  }
  // --- About Land: the core owns every guard; these are thin passthroughs ---
  const AL_ACCESS = 0x1, AL_BAN = 0x2, AL_ALLOW_EXPERIENCE = 0x8, AL_BLOCK_EXPERIENCE = 0x10;
  function requestCovenant() { return invoke('sl_request_covenant'); }
  function fetchCovenantText() { return invoke('sl_fetch_covenant_text'); }
  function requestParcelAccess(localId, flags) {
    return invoke('sl_request_parcel_access', { localId: localId, flags: flags });
  }
  function requestParcelObjectOwners(localId) {
    return invoke('sl_request_parcel_object_owners', { localId: localId });
  }
  // A command that changes something names its parcel as the core knows it:
  // the region, and the number in it. The number alone would name whichever
  // parcel has it where the avatar is by the time the command arrives.
  function parcelNamed(parcel, more?) {
    const p = parcel || {};
    return Object.assign({ regionId: p.regionId || '', localId: p.localId }, more);
  }
  function updateParcelAccess(parcel, flags, entries) {
    return invoke('sl_update_parcel_access', parcelNamed(parcel, { flags: flags, entries: entries || [] }));
  }
  function parcelReturnObjects(parcel, returnType, ownerIds) {
    return invoke('sl_parcel_return_objects',
      parcelNamed(parcel, { returnType: returnType, ownerIds: ownerIds || [] }));
  }
  function parcelSetAutoreturn(parcel, minutes) {
    return invoke('sl_parcel_set_autoreturn', parcelNamed(parcel, { minutes: minutes }));
  }
  function parcelBuy(parcel, price, area) {
    return invoke('sl_parcel_buy', parcelNamed(parcel, { price: price, area: area }));
  }
  function parcelRelease(parcel) { return invoke('sl_parcel_release', parcelNamed(parcel)); }
  function parcelBuyPass(parcel, price, hours) {
    return invoke('sl_parcel_buy_pass', parcelNamed(parcel, { price: price, hours: hours }));
  }
  function parcelDeedToGroup(parcel, groupId) {
    return invoke('sl_parcel_deed_to_group', parcelNamed(parcel, { groupId: groupId }));
  }
  function parcelEnvironment(localId) { return invoke('sl_parcel_environment', { localId: localId }); }
  function experienceNames(ids) { return invoke('sl_experience_names', { ids: ids || [] }); }

  function refreshParcel() {
    const pos = (typeof BeeState !== 'undefined' && BeeState.get().position) || { x: 128, y: 128 };
    return invoke('sl_request_parcel', { x: pos.x || 128, y: pos.y || 128 });
  }
  // The own id and the traffic of the parcel stood on, which its description
  // leaves out. The core knows which parcel that is and asks the region by
  // its number; the answer is another `parcel` event with both in it.
  function requestParcelDwell() { return invoke('sl_request_parcel_dwell'); }
  // RemoteParcelRequest: map (region grid, local pos) -> parcel UUID. What the
  // parcel is called is asked by that id (fetchParcelInfo).
  // The region goes by grid position, or by id when that's all a landmark knows.
  function remoteParcel(gridX, gridY, x, y, z, regionId?) {
    return invoke('sl_remote_parcel', {
      gridX: gridX || 0, gridY: gridY || 0,
      x: x != null ? x : 128, y: y != null ? y : 128, z: z != null ? z : 25,
      regionId: regionId || null
    }).catch(function () { return null; });
  }

  // --- landmarks ---

  function listLandmarks() {
    return invoke('sl_landmarks_list').then(function (res) { return (res && res.landmarks) || []; });
  }
  function landmarkInfo(assetId) { return invoke('sl_landmark_info', { assetId: assetId }); }
  // `target` is the destination the UI resolved (or null): the core only uses
  // it to label the arrival; the sim itself resolves the landmark.
  function teleportToLandmark(assetId, target) {
    return invoke('sl_teleport_landmark', { assetId: assetId, target: target || null });
  }

  // --- script editor ---

  function listScripts() {
    return invoke('sl_scripts_list').then(function (res) { return (res && res.scripts) || []; });
  }
  // The source arrives later as a 'script-source' event carrying the item id.
  function requestScriptSource(itemId, assetId) {
    return invoke('sl_script_source', { itemId: itemId, assetId: assetId || '' });
  }
  // `target` is the user's pick between the two LSL machines; `about` is what
  // the listing said of the item ({ lua, runtime }). The core works out the
  // compiler from all of it and answers with the one it used.
  function saveScript(itemId, text, target, about) {
    return invoke('sl_script_save', {
      itemId: itemId, text: text, target: target || null,
      lua: !!(about && about.lua), runtime: String((about && about.runtime) || '')
    });
  }
  // The new item arrives later as a 'script-created' event.
  function createScript(name) { return invoke('sl_script_create', { name: name }); }
  function renameScript(itemId, name) { return invoke('sl_script_rename', { itemId: itemId, name: name }); }
  function lslLanguage() { return invoke('sl_lsl_language'); }
  function formatLsl(text) { return invoke('sl_lsl_format', { text: text }); }

  // --- notecards ---

  function listNotecards() {
    return invoke('sl_notecards_list').then(function (res) { return (res && res.notecards) || []; });
  }
  // The text arrives later as a 'notecard-source' event carrying the item id.
  function requestNotecardSource(itemId, assetId) {
    return invoke('sl_notecard_source', { itemId: itemId, assetId: assetId || '' });
  }
  function saveNotecard(itemId, text) {
    return invoke('sl_notecard_save', { itemId: itemId, text: text });
  }
  // The new item arrives later as a 'notecard-created' event.
  function createNotecard(name) { return invoke('sl_notecard_create', { name: name }); }

  // --- chat logs ---

  // Logs are split per account; the backend refuses appends without one. A
  // line names its own account: it may be written after that one logged out.
  function chatLogAppend(kind, name, line, account) {
    return invoke('chat_log_append', { agent: account, kind: kind, name: name, line: line });
  }
  function chatLogTail(kind, name, lines) {
    return invoke('chat_log_tail', { agent: agentId, kind: kind, name: name, lines: lines });
  }
  function chatLogUsage() { return invoke('chat_log_usage'); }

  // --- scripts ---

  function replyScriptDialog(objectId, buttonIndex, buttonLabel, chatChannel) {
    return invoke('sl_reply_script_dialog', {
      objectId: objectId, buttonIndex: buttonIndex, buttonLabel: buttonLabel || '', chatChannel: chatChannel || 0
    }).then(function () { return { sent: true }; });
  }
  function replyScriptPermission(taskId, itemId, questions) {
    return invoke('sl_reply_script_permission', { taskId: taskId, itemId: itemId, questions: questions || 0 })
      .then(function () { return { sent: true }; });
  }

  // --- avatar notes / search ---

  function saveAvatarNotes(targetId, notes) {
    return invoke('sl_save_notes', { targetId: targetId, notes: notes || '' }).then(function () { return { sent: true }; });
  }

  // The Rust command now gathers every reply packet of the query (one page =
  // up to 100 rows) before returning, so this is a plain call: no waiters.
  // Returns { rows, hasMore, nextStart, statusText, note }; `note` is the
  // core's line about maturity bands left out of this result set, if any.
  function searchDirectory(kind, query, start) {
    const cmd = kind === 'places' ? 'sl_search_places' : (kind === 'groups' ? 'sl_search_groups' : 'sl_search_people');
    return invoke(cmd, { query: query, start: start || 0 }).then(function (res) {
      return {
        rows: (res && res.results) || [],
        hasMore: !!(res && res.hasMore),
        nextStart: (res && res.nextStart) || 0,
        statusText: (res && res.statusText) || '',
        note: (res && typeof res.note === 'string') ? res.note : ''
      };
    });
  }

  function fetchParcelInfo(parcelId) {
    const key = normId(parcelId);
    if (!key) return Promise.reject(new Error('No parcel id'));
    return askAndWait('parcel:' + key, function () {
      return invoke('sl_request_parcel_info', { parcelId: key });
    }, 12000, null);
  }

  // --- teleport ---

  async function teleportTo(loc) {
    if (!loc) throw new Error(t('teleport.noDestination'));
    let target = loc;
    // Resolve to grid coords first, so we never aim at grid (0,0) - the void:
    //  - a string (SLURL / "Region/x/y/z" / bare name), e.g. one from the
    //    destination guide (which used to send grid 0,0 and fail);
    //  - a region-name-only object (e.g. a script teleport).
    let lookedUp = false;
    if (typeof loc === 'string') {
      target = await resolveLocation(loc);
      lookedUp = true;
    } else if (loc.gridX == null && loc.gridY == null && loc.regionName) {
      const x = loc.x != null ? loc.x : 128, y = loc.y != null ? loc.y : 128, z = loc.z != null ? loc.z : 25;
      target = await resolveLocation(loc.regionName + '/' + x + '/' + y + '/' + z);
      lookedUp = true;
    }
    // The grid's map lists the region but as down: say that, which is what
    // the teleport would fail on anyway, only less clearly. Only a lookup
    // made just now counts: a location handed in ready-made may carry that
    // word from a while ago, and a region that is back up must not be kept
    // out of reach by it - then the sim is simply asked.
    if (lookedUp && target.offline) throw regionOfflineError(target.regionName);
    await invoke('sl_teleport_to', {
      gridX: target.gridX || 0, gridY: target.gridY || 0,
      x: target.x != null ? target.x : 128, y: target.y != null ? target.y : 128, z: target.z != null ? target.z : 25,
      // The core remembers this so teleport-started/-finish can name the
      // DESTINATION; its own region name is still the origin's at that point.
      regionName: target.regionName || ''
    });
    // Return the resolved location (regionName + coords) so callers (e.g. the
    // map selection) get real data back, not just the bare {ok:true} ack.
    return target;
  }
  // What a teleport says instead of trying, when the map has just listed the
  // region as down. The mark lets the interface show the words as they are.
  function regionOfflineError(regionName) {
    const down: any = new Error(t('teleport.regionOffline', { region: regionName || '' }));
    down.regionOffline = true;
    return down;
  }
  function teleportHome() { return invoke('sl_teleport_home'); }
  function sendTeleportOffer(targetId, message) { return invoke('sl_send_teleport_offer', { toId: targetId, message: message || '' }); }
  function sendTeleportRequest(targetId, message) { return invoke('sl_send_teleport_request', { toId: targetId, message: message || '' }); }
  function acceptTeleportOffer(offer) { return invoke('sl_accept_teleport_offer', { lureId: (offer && offer.lureId) || '' }); }
  function declineTeleportOffer(offer) {
    return invoke('sl_decline_teleport_offer', { toId: (offer && offer.fromId) || '', lureId: (offer && offer.lureId) || '' });
  }
  // A teleport *request* ("please TP me to you") is answered by offering a lure.
  function acceptTeleportRequest(request, message) {
    return invoke('sl_send_teleport_offer', {
      toId: (request && request.fromId) || '', message: message || t('teleport.joinMe')
    });
  }
  function declineTeleportRequest(request) {
    // A decline goes back to the requester as an IM (dialog 24).
    return invoke('sl_decline_teleport_offer', { toId: (request && request.fromId) || '', lureId: (request && request.lureId) || '' });
  }
  function cancelTeleport() {
    // The sim gives us no reliable confirmation for a cancel, so tell the UI to
    // tear down its progress dialogs as soon as the request goes out.
    return invoke('sl_teleport_cancel').then(function () {
      BeeTransport.emit('teleport-cancelled', {});
      return true;
    }).catch(function () { return false; });
  }

  async function resolveLocation(input) {
    // Accept a bare "Region", "Region/x/y/z", a secondlife:// SLURL, OR a web
    // map URL (maps.secondlife.com/slurl.com/secondlife/Region/x/y/z). We hand
    // off to the shared SLURL parser - the old naive split used to turn a pasted
    // "http://maps.secondlife.com/..." into a region name of "http:".
    let regionName = '';
    let local = { x: 128, y: 128, z: 25 };
    // Accept a pre-parsed location OBJECT (e.g. from BeeMap.showLocation) as well
    // as a string - otherwise String(object) would just become "[object Object]".
    const parsed = (input && typeof input === 'object')
      ? input
      : ((typeof BeeSlurl !== 'undefined' && BeeSlurl.parse) ? BeeSlurl.parse(String(input || '').trim()) : null);
    // A pre-resolved location that already carries grid coords (e.g. a pick, whose
    // SimName can be empty) teleports straight there - no region-name lookup and
    // no name needed. This has to come before the regionName check, since a pick's
    // regionName is often blank (otherwise String(object) => "[object Object]").
    if (parsed && typeof parsed === 'object' && parsed.gridX != null && parsed.gridY != null) {
      return {
        regionName: parsed.regionName || '',
        gridX: parsed.gridX,
        gridY: parsed.gridY,
        x: parsed.x != null ? parsed.x : 128,
        y: parsed.y != null ? parsed.y : 128,
        z: parsed.z != null ? parsed.z : 25
      };
    }
    if (parsed && parsed.regionName) {
      regionName = parsed.regionName;
      local = {
        x: parsed.x != null ? parsed.x : 128,
        y: parsed.y != null ? parsed.y : 128,
        z: parsed.z != null ? parsed.z : 25
      };
      // Already has grid coords (e.g. a resolved selection), so skip the lookup.
      if (parsed.gridX != null && parsed.gridY != null) {
        return { regionName: regionName, gridX: parsed.gridX, gridY: parsed.gridY, x: local.x, y: local.y, z: local.z };
      }
    } else {
      // Fallback path for anything the parser doesn't recognise.
      const s = String(input || '').trim().replace(/^secondlife:\/\//i, '').replace(/^\/+/, '');
      const parts = s.split('/').filter(function (p) { return p !== ''; });
      regionName = decodeURIComponent(parts[0] || '').trim();
      const num = function (i, dflt) { const n = parseFloat(parts[i]); return Number.isFinite(n) ? n : dflt; };
      local = { x: num(1, 128), y: num(2, 128), z: num(3, 25) };
    }
    if (!regionName) throw new Error(t('teleport.enterRegion'));
    const info = await BeeBridge.regionByName(regionName);
    // Nobody could be asked (the core says so with `unavailable`): that is a
    // lookup that failed, not a region that does not exist, and it must not
    // read like one - a region "not found" sends people off to report it down.
    if (info && info.unavailable) {
      const failed: any = new Error(BeeI18n.field(info, 'error') || t('teleport.regionNotFound', { region: regionName }));
      failed.lookupFailed = true;
      throw failed;
    }
    if (!info || (info.x == null && info.gridX == null)) {
      throw new Error(t('teleport.regionNotFound', { region: regionName }));
    }
    const gridX = info.gridX != null ? info.gridX : info.x;
    const gridY = info.gridY != null ? info.gridY : info.y;
    // The name as the grid spells it; `offline` when its map lists the
    // region as down at this moment (teleportTo says so instead of trying).
    const found: any = {
      regionName: info.name || regionName, gridX: gridX, gridY: gridY,
      x: local.x, y: local.y, z: local.z
    };
    if (info.offline) found.offline = true;
    return found;
  }

  // --- map ---

  function requestMapArea(minX, minY, maxX, maxY) {
    // Results come back through the 'map-blocks' event the UI already listens to.
    return invoke('sl_request_map_area', { minX: minX, minY: minY, maxX: maxX, maxY: maxY }).then(function () { return []; });
  }
  function requestMapAgentCounts(tiles) {
    (tiles || []).forEach(function (t) {
      invoke('sl_request_map_agents', { gridX: t.gridX, gridY: t.gridY }).catch(function () {});
    });
    return Promise.resolve();
  }
  function getMapServerUrl() { return BeeSlurl.DEFAULT_MAP_SERVER; }
  function getMapTileUrl(level, gridX, gridY) { return BeeSlurl.tileUrl(BeeSlurl.DEFAULT_MAP_SERVER, level, gridX, gridY); }

  // --- synchronous accessors (backed by the mirror) ---

  function getCachedName(id) { const e = names.get(normId(id)); return e ? e.label : ''; }
  function getCachedNameInfo(id) { return names.get(normId(id)) || null; }
  function getGroupName(id) { return groupNames.get(normId(id)) || ''; }
  function queueNameResolve(ids) {
    const list = (Array.isArray(ids) ? ids : [ids]).filter(Boolean);
    if (list.length) invoke('sl_resolve_display_names', { ids: list }).catch(function () {});
  }
  function queueGroupNameResolve(ids) {
    const list = (Array.isArray(ids) ? ids : [ids]).filter(function (id) {
      return id && !groupNames.has(normId(id));
    });
    if (list.length) invoke('sl_resolve_group_names', { ids: list }).catch(function () {});
  }
  function isBuddy(id) { return buddies.has(normId(id)); }
  function isAgentOnline(id, hints) {
    const key = normId(id);
    if (buddyOnline.has(key)) return buddyOnline.get(key);
    if (hints && hints.online !== undefined) return !!hints.online;
    return true;
  }

  return {
    login: login, logout: logout, reconnect: reconnect, start: start, stop: stop,
    sendChat: sendChat, sendIm: sendIm, sendTypingState: sendTypingState,
    joinGroup: joinGroup, leaveGroup: leaveGroup, activateGroup: activateGroup, saveGroupTitle: saveGroupTitle,
    offerFriendship: offerFriendship, removeFriendship: removeFriendship,
    acceptCallingCard: acceptCallingCard, declineCallingCard: declineCallingCard,
    acceptFriendship: acceptFriendship, declineFriendship: declineFriendship,
    openGroupChat: openGroupChat, startConference: startConference, inviteToSession: inviteToSession,
    moderateSessionText: moderateSessionText, moderateSessionVoice: moderateSessionVoice,
    imHistory: imHistory, leaveImSession: leaveImSession,
    payResident: payResident, giveInventory: giveInventory,
    updateParcel: updateParcel, refreshParcel: refreshParcel, requestParcelDwell: requestParcelDwell,
    fetchParcelInfo: fetchParcelInfo, remoteParcel: remoteParcel,
    AL_ACCESS: AL_ACCESS, AL_BAN: AL_BAN,
    AL_ALLOW_EXPERIENCE: AL_ALLOW_EXPERIENCE, AL_BLOCK_EXPERIENCE: AL_BLOCK_EXPERIENCE,
    requestCovenant: requestCovenant, fetchCovenantText: fetchCovenantText,
    requestParcelAccess: requestParcelAccess, updateParcelAccess: updateParcelAccess,
    requestParcelObjectOwners: requestParcelObjectOwners,
    parcelReturnObjects: parcelReturnObjects, parcelSetAutoreturn: parcelSetAutoreturn,
    parcelBuy: parcelBuy, parcelRelease: parcelRelease, parcelBuyPass: parcelBuyPass,
    parcelDeedToGroup: parcelDeedToGroup, parcelEnvironment: parcelEnvironment,
    experienceNames: experienceNames,
    replyScriptDialog: replyScriptDialog, replyScriptPermission: replyScriptPermission,
    saveAvatarNotes: saveAvatarNotes, searchDirectory: searchDirectory,
    teleportTo: teleportTo, teleportHome: teleportHome,
    listLandmarks: listLandmarks, landmarkInfo: landmarkInfo, teleportToLandmark: teleportToLandmark,
    listScripts: listScripts, requestScriptSource: requestScriptSource,
    saveScript: saveScript, createScript: createScript, renameScript: renameScript,
    lslLanguage: lslLanguage, formatLsl: formatLsl,
    listNotecards: listNotecards, requestNotecardSource: requestNotecardSource,
    saveNotecard: saveNotecard, createNotecard: createNotecard,
    chatLogAppend: chatLogAppend, chatLogTail: chatLogTail, chatLogUsage: chatLogUsage,
    sendTeleportOffer: sendTeleportOffer, sendTeleportRequest: sendTeleportRequest,
    acceptTeleportOffer: acceptTeleportOffer, declineTeleportOffer: declineTeleportOffer,
    acceptTeleportRequest: acceptTeleportRequest, declineTeleportRequest: declineTeleportRequest,
    cancelTeleport: cancelTeleport,
    resolveLocation: resolveLocation,
    requestMapArea: requestMapArea, requestMapAgentCounts: requestMapAgentCounts,
    getMapServerUrl: getMapServerUrl, getMapTileUrl: getMapTileUrl,
    getCachedName: getCachedName, getCachedNameInfo: getCachedNameInfo, getGroupName: getGroupName,
    queueNameResolve: queueNameResolve, queueGroupNameResolve: queueGroupNameResolve,
    isBuddy: isBuddy, isAgentOnline: isAgentOnline
  };
})();
