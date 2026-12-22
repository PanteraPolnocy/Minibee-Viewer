/**
 * Application bootstrap - brings the viewer up and wires the modules together.
 */
const BeeApp = (function () {
  'use strict';

  const t = BeeI18n.t;

  let allowUnload = false;
  let wasConnected = false;      // flips true once a session has connected during this run
  let reconnectTimer = null;
  let reconnectAttempt = 0;
  let reconnecting = false;       // true while an attempt is in flight (so they never overlap)
  // Keep retrying every 60s, with no cap, until we reconnect or the user logs out.
  const RECONNECT_INTERVAL = 60000;
  const RECONNECT_FIRST_DELAY = 3000; // try again quickly the first time, to ride out a brief blip

  function shouldConfirmUnload() {
    if (allowUnload) return false;
    const s = BeeState.get();
    return !!(s.connected || s.connecting);
  }

  function bindUnloadGuard() {
    window.addEventListener('beforeunload', function (e) {
      if (!shouldConfirmUnload()) return;
      e.preventDefault();
      e.returnValue = '';
      return '';
    });
  }

  // Let the Rust core know whether to intercept a window-close so we can
  // confirm the logout first (only while a session is live).
  function setCloseGuard(on) {
    if (typeof BeeBridge !== 'undefined' && BeeBridge.invoke) {
      BeeBridge.invoke('set_close_guard', { guard: !!on }).catch(function () {});
    }
  }

  function cancelReconnect() {
    if (reconnectTimer) { window.clearTimeout(reconnectTimer); reconnectTimer = null; }
    reconnectAttempt = 0;
    reconnecting = false;
  }

  function autoReconnectEnabled() {
    return typeof BeeSettings !== 'undefined' && !!BeeSettings.get('autoReconnect') &&
      typeof BeeTransport.reconnect === 'function';
  }

  // Auto-reconnect: the Rust core replays the cached login (bridge_relogin).
  // We retry every 60s with no attempt limit (a user preference) until it
  // succeeds or the user logs out; on success the core's 'connected' event
  // resets our state. Attempts never overlap - we schedule the next one only
  // after the previous has ended.
  function scheduleReconnect(delay) {
    reconnectTimer = window.setTimeout(runReconnectAttempt, delay);
  }

  function runReconnectAttempt() {
    reconnectTimer = null;
    const s = BeeState.get();
    if (s.connected && !s.sessionLost) { cancelReconnect(); return; }
    if (reconnecting) { scheduleReconnect(RECONNECT_INTERVAL); return; }
    reconnecting = true;
    reconnectAttempt += 1;
    BeeUtils.showToast(t('app.reconnecting', { attempt: reconnectAttempt }), 'warning', 4000);
    Promise.resolve(BeeTransport.reconnect()).then(function () {
      reconnecting = false;
      // 'connected' normally cancels the loop; guard here in case it doesn't fire.
      if (!BeeState.get().connected && wasConnected) scheduleReconnect(RECONNECT_INTERVAL);
    }).catch(function () {
      reconnecting = false;
      // A logout while this attempt was in flight ('disconnected' clears
      // wasConnected) ends the loop; the core also refuses to complete such a
      // login. Otherwise keep trying, there's no limit.
      if (wasConnected) scheduleReconnect(RECONNECT_INTERVAL);
    });
  }

  function startReconnect() {
    if (reconnectTimer || reconnecting) return; // we're already looping
    reconnectAttempt = 0;
    BeeState.patch({ connecting: true });
    scheduleReconnect(RECONNECT_FIRST_DELAY);
  }

  // Confirm before quitting the app - this is raised by the Rust window-close
  // intercept. Distinct from the logout button, which returns to the login screen.
  async function confirmAppClose() {
    const s = BeeState.get();
    if (!(s.connected || s.connecting)) {
      if (typeof BeeBridge !== 'undefined' && BeeBridge.invoke) {
        BeeBridge.invoke('confirm_close').catch(function () {});
      }
      return;
    }
    const ok = await BeeUtils.confirm({
      title: t('app.closeTitle'),
      message: t('app.closeMessage'),
      confirmLabel: t('app.closeConfirm'),
      danger: true
    });
    if (!ok) {
      // Tell the core the question was answered with "no", so the next press of X asks
      // again instead of being taken for a confirming second press.
      if (typeof BeeBridge !== 'undefined' && BeeBridge.invoke) {
        BeeBridge.invoke('cancel_close').catch(function () {});
      }
      return;
    }
    allowUnload = true;
    if (typeof BeeBridge !== 'undefined' && BeeBridge.invoke) {
      BeeBridge.invoke('confirm_close').catch(function () {});
    }
  }

  // Optional convenience (off by default): sit on the ground shortly after login.
  // The wait lets the arrival settle - the sim has only just finished seating us in
  // the region - and we check we're still connected before asking.
  const AUTO_SIT_DELAY = 2500;
  function maybeAutoSit() {
    if (typeof BeeSettings === 'undefined' || !BeeSettings.get('autoSitAfterLogin')) return;
    window.setTimeout(function () {
      const s = BeeState.get();
      if (!s.connected || s.sessionLost) return;
      if (typeof BeeBridge === 'undefined' || !BeeBridge.invoke) return;
      BeeBridge.invoke('sl_sit_ground').then(function () {
        if (typeof BeeInteract !== 'undefined' && BeeInteract.refreshState) BeeInteract.refreshState();
      }).catch(function () { /* nothing worth interrupting the user for */ });
    }, AUTO_SIT_DELAY);
  }

  function bindTransport() {
    BeeTransport.on('connected', function (payload) {
      allowUnload = false;
      wasConnected = true;
      cancelReconnect();
      setCloseGuard(true);
      BeeState.patch({
        connected: true,
        connecting: false,
        sessionLost: false,
        sessionLostReason: '',
        sessionLostDismissed: false,
        agent: payload.agent,
        region: payload.region,
        grid: payload.grid,
        buddies: payload.buddies,
        parcel: payload.parcel,
        position: payload.position
      });

      BeeMap.onConnected(payload);
      BeeState.patch({ unreadChat: 0, unreadEvents: 0 });
      // A fresh login has no conversations (reset cleared them); a reconnect
      // keeps its tabs, and the badge must agree with the counts they show.
      BeeState.recountImUnread();
      // Grab the current parcel up front so the top-bar parcel line resolves
      // without waiting for the user to open the Land tab.
      if (typeof BeeTransport.refreshParcel === 'function') BeeTransport.refreshParcel();
      BeeNavigation.switchTab('chat');
      BeeUtils.showToast(t('app.welcome', { name: payload.agent.displayName }), 'success');
      maybeAutoSit();

      // Show the login Message-of-the-Day as a system line (see renderMotdMessage).
      const motd = payload.motd ? String(payload.motd).trim() : '';
      if (motd) {
        BeeState.addChatMessage({
          id: BeeUtils.uuid(),
          kind: 'motd',
          fromId: '00000000-0000-0000-0000-000000000000',
          fromName: 'Second Life',
          text: motd,
          type: 'system',
          source: 'system',
          channel: 0,
          timestamp: Date.now()
        });
      }
    });

    BeeTransport.on('session-lost', function (data) {
      // The core's own reasons come with a key (reasonKey); a kick carries the
      // grid's words as they are.
      const reason = BeeI18n.field(data, 'reason');
      // Auto-reconnect if it's enabled and we actually had a session; otherwise
      // fall back to the manual session-lost overlay.
      if (wasConnected && autoReconnectEnabled()) {
        // The retry loop only runs while the state says the session is gone
        // (runReconnectAttempt bails on "connected and not lost"), and nothing
        // else marks it: the core's watchdog sends this event and no
        // 'disconnected'. Marking it dismissed keeps the offline chrome without
        // the modal blocker while the attempts run.
        BeeState.patch({
          sessionLost: true,
          sessionLostReason: reason.trim() || t('session.lostConnection'),
          sessionLostDismissed: true
        });
        startReconnect();
      } else {
        BeeSessionLost.show(reason);
      }
    });

    // Rust intercepted a window-close while a session is live - confirm before we quit.
    BeeTransport.on('close-requested', function () {
      confirmAppClose();
    });

    // Region capability health, as assessed by the Rust core (see caps::assess_caps).
    // Raises the degraded-features banner when caps or the EventQueue fail to come
    // up, and clears it once a region is healthy again.
    BeeTransport.on('caps-status', function (data) {
      BeeCapsBanner.update(data);
    });

    BeeTransport.on('disconnected', function () {
      wasConnected = false;
      cancelReconnect();
      setCloseGuard(false);
      BeeSessionLost.hide();
      BeeState.reset();
      BeeLogin.showScreen(false);
    });

    BeeTransport.on('region', function (data) {
      if (!data) return;
      BeeState.patch({
        region: Object.assign({}, BeeState.get().region, data)
      });
    });

    BeeTransport.on('chat', function (msg) {
      BeeState.addChatMessage(msg);
      // An estate or region message is meant for everyone, and the chat tab
      // may not be on screen: a toast as well as the chat line.
      if (msg && msg.kind === 'region-message' && BeeState.get().activeTab !== 'chat') {
        BeeUtils.showToast(String(msg.fromName || t('chat.estate')) + ': ' +
          String(msg.text || '').slice(0, 160), 'info', 8000);
      }
    });

    BeeTransport.on('event', function (msg) {
      BeeState.addEventMessage(msg);
    });

    BeeTransport.on('im', function (data) {
      const isSession = data.session && data.session.type && data.session.type !== 'p2p';
      if (data.participant && !isSession) {
        BeeState.ensureImSession(data.participant);
      }
      BeeState.addImMessage(data.sessionId, data.message, data.participant, data.session);
    });

    // Session (group / conference) chats only: a private thread is keyed by the
    // two agent ids and is opened by its messages, never by a session event.
    function isSessionChatType(type) {
      return type === 'group' || type === 'conference';
    }

    BeeTransport.on('im-session-open', function (data) {
      if (!data || !data.sessionId || !isSessionChatType(data.type)) return;
      BeeState.ensureKeyedSession(data.sessionId, { type: data.type, title: data.title });
    });

    // A conference we started just got its real session id back from the sim, so
    // rebind the tab we opened under the client temp id (see route_eq
    // ChatterBoxSessionStartReply).
    BeeTransport.on('im-session-remap', function (data) {
      if (!data || !data.tempId || !data.sessionId) return;
      // A private thread keeps its id (a P2P call's start reply names the same
      // session); only a conference we opened under a temp id gets rebound.
      const opened = BeeState.get().imSessions[data.tempId];
      if (opened && !isSessionChatType(opened.type)) return;
      if (data.success !== false) BeeState.remapImSession(data.tempId, data.sessionId);
    });

    BeeTransport.on('im-roster', function (data) {
      if (!data || !data.sessionId || !isSessionChatType(data.type)) return;
      // The sim also lists the two of you for a private thread; that must not
      // retype the person's tab into a conference.
      const existing = BeeState.get().imSessions[data.sessionId];
      if (existing && !isSessionChatType(existing.type)) return;
      // A chat that was turned away (closed, or a muted group's) opens for
      // the user alone. The core sends no roster for one; this is the event
      // that was already on its way when the chat was closed.
      if (!existing && BeeState.isChatRefused(data.sessionId)) return;
      BeeState.ensureKeyedSession(data.sessionId, { type: data.type, title: data.title });
      if (data.title) BeeState.renameSession(data.sessionId, data.title);
      if (data.type) BeeState.setSessionType(data.sessionId, data.type);
      BeeState.updateSessionRoster(data.sessionId, data.participants || [], data.moderator);
    });

    BeeTransport.on('im-typing', function (data) {
      if (!data || !data.sessionId) return;
      const session = BeeState.get().imSessions[data.sessionId];
      if (!session) return;
      if (session.dismissed) {
        session.dismissed = false;
        BeeState.emit('im-sessions-updated');
      }
      BeeState.setSessionTyping(data.sessionId, data.typing, data.fromName);
    });

    BeeTransport.on('im-session-force-close', function (data) {
      if (!data || !data.sessionId) return;
      const session = BeeState.get().imSessions[data.sessionId];
      // A chat that was turned away has no tab to close, and its end is no news.
      if (!session && BeeState.isChatRefused(data.sessionId)) return;
      const label = (session && session.title) || t('im.chatSession');
      BeeState.closeImSession(data.sessionId);
      BeeUtils.showToast((BeeI18n.field(data, 'reason') || t('im.sessionClosed')) +
        ' (' + label + ')', 'warning', 5000);
    });

    // The grid could not do something asked of a group chat or a conference -
    // a line it did not pass on, a moderator's switch it refused (see
    // route_eq ChatterBoxSessionEventReply). Said in the conversation itself,
    // under what was asked, and as a toast too when that conversation is not
    // the one on screen.
    BeeTransport.on('im-session-notice', function (data) {
      if (!data || !data.sessionId) return;
      const text = BeeI18n.textOf(data);
      if (!text) return;
      const session = BeeState.get().imSessions[data.sessionId];
      // A chat that was turned away has no tab, and what happens in it is no news.
      if (!session && BeeState.isChatRefused(data.sessionId)) return;
      const placed = BeeState.addImNotice(data.sessionId, {
        id: data.id,
        source: 'system',
        outgoing: false,
        timestamp: data.timestamp,
        text: data.text,
        textKey: data.textKey,
        textArgs: data.textArgs
      });
      const s = BeeState.get();
      if (placed && s.activeTab === 'im' && s.activeImSession === data.sessionId) return;
      const label = (session && session.title) || t('im.chatSession');
      BeeUtils.showToast(text + ' (' + label + ')', 'warning', 6000);
    });

    BeeTransport.on('radar-update', function (entries) {
      BeeState.patch({ radar: entries });
      BeeState.emit('radar-update', entries);
    });

    // A region restart is impending doom: modal, not a chat line, with a live
    // countdown so nobody misreads how long they have, and an alarm for
    // whoever is not looking (BeeSounds; its switch is regionRestartSound).
    let restartTimer = null;
    let restartDeadline = 0;
    let restartRegion = '';
    let restartBound = false;

    function quietRestartAlarm() {
      if (typeof BeeSounds !== 'undefined') BeeSounds.stopRestartAlarm();
    }

    function paintRestartCountdown() {
      const textEl = document.getElementById('region-restart-text');
      if (!textEl) return;
      const left = Math.max(0, Math.round((restartDeadline - Date.now()) / 1000));
      const when = left >= 120
        ? t('restart.minutes', { count: Math.round(left / 60) })
        : left > 0
          ? t('restart.seconds', { count: left })
          : t('restart.anyMoment');
      textEl.textContent = restartRegion
        ? t('restart.textNamed', { region: restartRegion, when: when })
        : t('restart.text', { when: when });
      if (left <= 0 && restartTimer) {
        window.clearInterval(restartTimer);
        restartTimer = null;
      }
    }

    BeeTransport.on('region-restart', function (data) {
      const dlg = document.getElementById('region-restart-dialog') as HTMLDialogElement | null;
      if (!dlg) return;
      restartDeadline = Date.now() + (Math.max(0, (data && data.seconds) || 0) * 1000);
      restartRegion = (data && data.regionName) || '';
      if (!restartBound) {
        restartBound = true;
        const ok = document.getElementById('region-restart-ok');
        if (ok) {
          ok.addEventListener('click', function () {
            quietRestartAlarm();
            BeeUtils.dismissDialog(dlg);
          });
        }
        // Put away some other way (Escape, Back): the alarm goes with it. A
        // late event for a warning that has opened again is not that.
        dlg.addEventListener('close', function () { if (!dlg.open) quietRestartAlarm(); });
        const map = document.getElementById('region-restart-map');
        if (map) {
          map.addEventListener('click', function () {
            quietRestartAlarm();
            BeeUtils.dismissDialog(dlg);
            // The navigation module exposes switchTab (there is no setTab) -
            // calling the wrong name left this button doing nothing at all.
            if (typeof BeeNavigation !== 'undefined' && BeeNavigation.switchTab) {
              BeeNavigation.switchTab('map');
            }
          });
        }
      }
      paintRestartCountdown();
      if (restartTimer) window.clearInterval(restartTimer);
      restartTimer = window.setInterval(paintRestartCountdown, 1000);
      if (typeof dlg.showModal === 'function' && !dlg.open) dlg.showModal();
      // With every warning the region sends, as the countdown is renewed.
      if (typeof BeeSounds !== 'undefined') BeeSounds.playRestartAlarm();
    });

    // Leaving the doomed region - a teleport of our own, being teleported, or
    // a region crossing - makes the warning moot, so it closes on any region
    // change. Same when the session ends.
    function clearRestartWarning() {
      const dlg = document.getElementById('region-restart-dialog') as HTMLDialogElement | null;
      quietRestartAlarm();
      if (dlg && dlg.open) BeeUtils.dismissDialog(dlg);
      if (restartTimer) { window.clearInterval(restartTimer); restartTimer = null; }
      restartRegion = '';
      restartDeadline = 0;
    }
    BeeTransport.on('teleport-finish', clearRestartWarning);
    BeeTransport.on('disconnected', clearRestartWarning);
    BeeTransport.on('region', function (data) {
      if (!restartRegion && !restartDeadline) return;
      const name = (data && (data.name || data.regionName)) || '';
      // A region event for somewhere else means we left the doomed sim.
      if (name && restartRegion && name.toLowerCase() !== restartRegion.toLowerCase()) {
        clearRestartWarning();
      }
    });

    // Radar proximity alerts are the Rust core's business now: it reports a
    // resident newly within the radar range as a nearby-chat line (kind
    // 'radar', see session::radar_range_reports) once the name is known.
    // Nothing to toast here.

    // The sim sends SimStats roughly once a second; coalesce fps patches so the top bar doesn't churn.
    let lastFpsValue = null;
    let lastFpsPatchAt = 0;
    const FPS_PATCH_MIN_MS = 3000;
    BeeTransport.on('stats', function (stats) {
      if (!stats || !stats.fps) return;
      const now = Date.now();
      if (stats.fps === lastFpsValue || now - lastFpsPatchAt < FPS_PATCH_MIN_MS) return;
      lastFpsValue = stats.fps;
      lastFpsPatchAt = now;
      BeeState.patch({ fps: stats.fps });
    });

    // Payment/transaction events. Repeats of the same transaction are already
    // collapsed by transaction id before they reach us (their description
    // arrives blank), so a non-empty description is always a new card.
    BeeTransport.on('money-balance', function (data) {
      if (!data || data.balance === undefined || data.balance === null) return;
      BeeState.patch({ lindenBalance: data.balance });
      const desc = (data.description || '').trim();
      if (!desc) return; // balance-only update, so there's nothing to post as a transaction
      BeeState.addEventMessage({
        id: BeeUtils.uuid(),
        kind: 'payment',
        text: desc,
        timestamp: Date.now(),
        payment: { balance: data.balance, transactionType: data.transactionType, description: desc }
      });
    });

    BeeTransport.on('parcel', function (parcel) {
      if (!parcel) return;
      const prev = BeeState.get().parcel || {};
      if (parcel.stub && prev.stub) {
        BeeState.patch({ parcel: parcel });
      } else {
        const next = Object.assign({}, prev, parcel);
        if (parcel.stub !== true) next.stub = false;
        BeeState.patch({ parcel: next });
      }
      if (!parcel.stub && !BeeNavigation.isTabActive('land')) {
        BeeState.patch({ landUpdated: true });
      }
    });

    BeeTransport.on('parcel-updated', function (data) {
      const merged = Object.assign({}, BeeState.get().parcel, data, { stub: false });
      BeeState.patch({ parcel: merged });
      if (!BeeNavigation.isTabActive('land')) {
        BeeState.patch({ landUpdated: true });
      }
    });

    BeeTransport.on('buddies-updated', function (buddies) {
      BeeState.patch({ buddies: buddies });
      if (BeeNavigation.isTabActive('buddies')) {
        BeeBuddies.render();
      }
    });


    BeeTransport.on('teleport-finish', function (data) {
      const patch: { position?: any; region?: any } = {};
      if (data && data.position) patch.position = data.position;
      if (data && data.region) {
        patch.region = Object.assign({}, BeeState.get().region, data.region);
      }
      const resolvedName = (data && data.region && data.region.name) ||
        (data && data.regionName) || '';
      if (resolvedName && !/^(home|region)$/i.test(String(resolvedName).trim())) {
        patch.region = Object.assign({}, patch.region || BeeState.get().region, {
          name: resolvedName
        });
      }
      if (Object.keys(patch).length) BeeState.patch(patch);
      // Refresh the parcel for the new region so the top-bar parcel line updates
      // without opening Land, delayed a touch so the retargeted circuit has settled.
      if (typeof BeeTransport.refreshParcel === 'function') {
        window.setTimeout(function () {
          if (!BeeState.get().sessionLost) BeeTransport.refreshParcel();
        }, 1500);
      }
      // teleport.js owns the arrival toast, so we don't raise a second one here.
    });

    BeeTransport.on('position', function (data) {
      if (data && data.position) {
        BeeState.patch({ position: data.position });
      }
      if (data && data.region) {
        BeeState.patch({ region: Object.assign({}, BeeState.get().region, data.region) });
      }
    });
  }

  async function login(credentials) {
    allowUnload = false;
    BeeState.patch({ connecting: true });
    BeeTransport.use(BeeSLBridge);
    const result = await BeeTransport.login(credentials);
    BeeTransport.start();
    return result;
  }

  async function logout(options?) {
    const opts = options || {};
    const s = BeeState.get();
    if (!opts.skipConfirm && (s.connected || s.connecting)) {
      const ok = await BeeUtils.confirm({
        title: t('app.logoutTitle'),
        message: t('app.logoutMessage'),
        confirmLabel: t('common.logOut'),
        danger: true
      });
      if (!ok) return;
    }
    allowUnload = true;
    await BeeTransport.logout();
    BeeState.reset();
    BeeLogin.showScreen(false);
  }

  // The data saver lives in the Rust core (the interest radius it asks the
  // sim for, and the sim-side throttle); the core is told the setting at
  // startup and whenever it changes, and applies it to the live session.
  function syncDataSaver(enabled) {
    if (typeof BeeBridge === 'undefined' || !BeeBridge.invoke) return;
    BeeBridge.invoke('sl_set_data_saver', { enabled: !!enabled }).catch(function () {});
  }

  // The radar's proximity alerts are reported by the Rust core as nearby
  // chat lines; it is told the toggle and the range at startup and on every
  // change.
  function syncRadarAlerts() {
    if (typeof BeeBridge === 'undefined' || !BeeBridge.invoke || typeof BeeSettings === 'undefined') return;
    BeeBridge.invoke('sl_set_radar_alerts', {
      enabled: !!BeeSettings.get('radarAlerts'),
      range: Math.max(1, Math.round(Number(BeeSettings.get('radarRange')) || 96))
    }).catch(function () {});
  }

  // What the Rust core does about messages follows two settings: whether it
  // asks the grid at login for what was sent while the account was offline,
  // and whether a private conversation opens with the earlier messages the
  // grid keeps - which goes with keeping chat logs of people, and has no
  // switch of its own. The core is told at startup and on every change.
  function syncMessageOptions() {
    if (typeof BeeBridge === 'undefined' || !BeeBridge.invoke || typeof BeeSettings === 'undefined') return;
    BeeBridge.invoke('sl_set_message_options', {
      offlineMessages: !!BeeSettings.get('imOfflineMessages'),
      gridHistory: !!BeeSettings.get('chatLogsAvatars')
    }).catch(function () {});
  }

  // The maturity bands search and the Destination Guide show are applied by
  // the Rust core (query flags, feed filtering); it is told the choice at
  // startup and on every change.
  function syncMaturity() {
    if (typeof BeeBridge === 'undefined' || !BeeBridge.invoke || typeof BeeSettings === 'undefined') return;
    BeeBridge.invoke('sl_set_max_maturity', {
      level: String(BeeSettings.get('maturity') || 'moderate')
    }).catch(function () {});
  }

  // One-time question on the first login this install sees, like the chat
  // logs one: which ratings search and the guide show. The list starts on the
  // default (General and Moderate), so Adult stays out unless it is picked
  // and then confirmed; Bee -> Settings -> Search changes it any time, and
  // dismissing the question keeps the default.
  async function maybeAskMaturity() {
    if (typeof BeeSettings === 'undefined' || BeeSettings.get('maturityAsked')) return;
    BeeSettings.set('maturityAsked', true);
    if (typeof BeeUtils.choose !== 'function') return;
    const picked = await BeeUtils.choose({
      title: t('maturity.askTitle'),
      message: t('maturity.askMessage'),
      choices: [
        ['general', t('maturity.generalOnly')],
        ['moderate', t('maturity.generalModerate')],
        ['adult', t('maturity.all')]
      ],
      value: String(BeeSettings.get('maturity') || 'moderate'),
      confirmLabel: t('common.continue'),
      hideCancel: true
    });
    if (picked) BeeSettings.set('maturity', picked);
  }

  // Which edition this is (the core knows: the Google Play build sells no
  // L$). Every Buy L$ entry point reads the answer from the state, so it has
  // to be in before the UI binds.
  async function loadDistribution() {
    if (typeof BeeBridge === 'undefined' || !BeeBridge.invoke) return;
    try {
      const d = await BeeBridge.invoke('app_distribution');
      if (!d || !d.ok) return;
      // The notice is kept as the core's keyed line, not as words: this runs
      // before the language files are in, and the language can change later.
      // BeeI18n.fromCore puts it into words where it is shown.
      const notice = typeof d.buyNoticeKey === 'string' && d.buyNoticeKey
        ? { key: d.buyNoticeKey, text: String(d.buyNotice || ''), args: d.buyNoticeArgs || {} }
        : (typeof d.buyNotice === 'string' ? d.buyNotice : '');
      BeeState.patch({
        playStore: !!d.playStore,
        canBuyCurrency: d.canBuyCurrency !== false,
        buyNotice: notice
      });
    } catch (_e) {
      // Not the Play edition unless the core says so.
    }
  }

  async function init() {
    try {
      setCloseGuard(false);
      if (typeof BeeDiag !== 'undefined') BeeDiag.init();
      installContextMenu();
      // The settings file has to be in memory before anything reads a setting.
      await BeeUtils.storageInit();
      await loadDistribution();
      if (typeof BeeSettings !== 'undefined') {
        BeeSettings.init();
        // The dictionary has to be in before the panels build anything from
        // their words; a later switch retranslates the markup and the
        // panels follow as they render (BeeI18n.onChange for the few that
        // hold text between renders).
        await BeeI18n.load(BeeSettings.get('language'));
        syncDataSaver(BeeSettings.get('dataSaver'));
        syncRadarAlerts();
        syncMessageOptions();
        syncMaturity();
        BeeSettings.onChange(function (key, value) {
          if (key === 'dataSaver') syncDataSaver(value);
          if (key === 'radarAlerts' || key === 'radarRange') syncRadarAlerts();
          if (key === 'imOfflineMessages' || key === 'chatLogsAvatars') syncMessageOptions();
          if (key === 'maturity') syncMaturity();
          if (key === 'language') void BeeI18n.load(value);
        });
        BeeState.on('change', function (partial) {
          if (partial && partial.connected === true) void maybeAskMaturity();
        });
      }
      bindUnloadGuard();
      bindTransport();
      BeeLogin.init();
      BeeNavigation.init();
      BeeChat.init();
      BeeIm.init();
      BeeEvents.init();
      BeeBuddies.init();
      BeeSearch.init();
      BeeRadar.init();
      BeeMap.init();
      BeeLandmarks.init();
      BeeLand.init();
      BeeScripts.init();
      BeeNotecards.init();
      // BeeGive binds lazily on first open; nothing to init.
      BeeChatLogs.init();
      BeeVoice.init();
      BeeDestinations.init();
      BeeTeleportUI.init();
      BeeTeleportProgress.init();
      BeeAvatarThumb.init();
      BeeProfile.init();
      BeeLogReader.init();
      BeeSettingsUI.init();
      BeeNews.init();
      BeeInteract.init();
      BeeSessionLost.init();
      BeeCapsBanner.init();
      if (typeof BeeSounds !== 'undefined') BeeSounds.init();
      if (typeof BeeParcelMusic !== 'undefined') BeeParcelMusic.init();
      if (typeof BeeAndroidBridge !== 'undefined') BeeAndroidBridge.init();
      // The five-way pad of a television remote; inert anywhere else.
      if (typeof BeeRemoteNav !== 'undefined') BeeRemoteNav.init();
      if (typeof MinibeeVersion !== 'undefined' && MinibeeVersion.load) {
        MinibeeVersion.load().catch(function () {});
      }
      if (typeof BeeUpdater !== 'undefined' && BeeUpdater.checkStartup) {
        window.setTimeout(function () { BeeUpdater.checkStartup(); }, 2500);
      }
    } catch (err) {
      console.error('Minibee init failed:', err);
      // Show whatever words did load (the keys, at worst) rather than an
      // empty window, so the error below is readable.
      BeeI18n.apply();
      document.documentElement.classList.remove('i18n-pending');
      const el = document.getElementById('login-error');
      if (el) {
        el.hidden = false;
        el.textContent = t('app.initFailed', { error: BeeUtils.errText(err) || String(err) });
      }
    }
  }

  function installContextMenu() {
    if (typeof BeeContextMenu !== 'undefined' && BeeContextMenu.init) {
      BeeContextMenu.init();
      return;
    }
    if (typeof BeeBridge === 'undefined' || !BeeBridge.invoke) return;
    BeeBridge.invoke('bridge_health').then(function (h) {
      if (h && h.dev === false) {
        window.addEventListener('contextmenu', function (e) { e.preventDefault(); });
      }
    }).catch(function () { /* health check is optional, ignore failures */ });
  }

  if (document.readyState === 'loading') {
    document.addEventListener('DOMContentLoaded', init);
  } else {
    init();
  }

  return { login: login, logout: logout, init: init };
})();

window.BeeApp = BeeApp;
