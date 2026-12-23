/**
 * Instant messaging panel.
 */
const BeeIm = (function () {
  'use strict';

  const t = BeeI18n.t;

  let resetImInputHeight = function () {};

  const GROUP_GLYPH = '<svg viewBox="0 0 24 24" width="22" height="22" aria-hidden="true"><path fill="currentColor" d="M16 11c1.66 0 2.99-1.34 2.99-3S17.66 5 16 5s-3 1.34-3 3 1.34 3 3 3zm-8 0c1.66 0 2.99-1.34 2.99-3S9.66 5 8 5 5 6.34 5 8s1.34 3 3 3zm0 2c-2.33 0-7 1.17-7 3.5V19h14v-2.5c0-2.33-4.67-3.5-7-3.5zm8 0c-.29 0-.62.02-.97.05 1.16.84 1.97 1.97 1.97 3.45V19h6v-2.5c0-2.33-4.67-3.5-7-3.5z"/></svg>';
  const MUTE_GLYPH = '<svg viewBox="0 0 24 24" width="15" height="15" aria-hidden="true"><path fill="currentColor" d="M12 2C6.48 2 2 6.48 2 12s4.48 10 10 10 10-4.48 10-10S17.52 2 12 2zM4 12c0-4.42 3.58-8 8-8 1.85 0 3.55.63 4.9 1.69L5.69 16.9C4.63 15.55 4 13.85 4 12zm8 8c-1.85 0-3.55-.63-4.9-1.69L18.31 7.1C19.37 8.45 20 10.15 20 12c0 4.42-3.58 8-8 8z"/></svg>';
  const VOICE_MUTE_GLYPH = '<svg viewBox="0 0 24 24" width="15" height="15" aria-hidden="true"><path fill="currentColor" d="M19 11h-1.7c0 .74-.16 1.43-.43 2.05l1.23 1.23c.56-.98.9-2.09.9-3.28zm-4.02.17c0-.06.02-.11.02-.17V5c0-1.66-1.34-3-3-3S9 3.34 9 5v.18l5.98 5.99zM4.27 3 3 4.27l6.01 6.01V11c0 1.66 1.33 3 2.99 3 .22 0 .44-.03.65-.08l1.66 1.66c-.71.33-1.5.52-2.31.52-2.76 0-5.3-2.1-5.3-5.1H5c0 3.41 2.72 6.23 6 6.72V21h2v-3.28c.91-.13 1.77-.45 2.54-.9L19.73 21 21 19.73 4.27 3z"/></svg>';
  const MUTE_BELL_GLYPH ='<svg viewBox="0 0 24 24" width="12" height="12" aria-hidden="true"><path fill="currentColor" d="M20 18.69L7.84 6.14 5.27 3.49 4 4.76l2.8 2.8v.01c-.52.99-.8 2.16-.8 3.42v5l-2 2v1h13.73l2 2L21 19.72l-1-1.03zM12 22c1.11 0 2-.89 2-2h-4c0 1.11.89 2 2 2zm6-7.32V11c0-3.08-1.64-5.64-4.5-6.32V4c0-.83-.67-1.5-1.5-1.5s-1.5.67-1.5 1.5v.68c-.15.03-.29.08-.42.12L18 14.68z"/></svg>';

  // The narrow layout, at the stylesheet's own breakpoint: the member list
  // lies over the messages instead of standing beside them, and the header's
  // row of actions gives way to one chip with the same actions as a list.
  const NARROW = typeof window.matchMedia === 'function' ? window.matchMedia('(max-width: 640px)') : null;

  function isNarrow() {
    return !!(NARROW && NARROW.matches);
  }

  // The member list of a group chat or a conference. Beside the messages it
  // costs them a column and stays the way the user left it. Over them it
  // hides most of the conversation, so there it is closed until asked for,
  // and closed again with the next conversation (see syncImLayout).
  let rosterBeside = true;
  let rosterOver = false;
  let rosterSession = null;

  function rosterShown() {
    return isNarrow() ? rosterOver : rosterBeside;
  }

  function toggleRoster() {
    if (isNarrow()) rosterOver = !rosterOver;
    else rosterBeside = !rosterBeside;
  }

  // Participants and members arrive with only a UUID; their names resolve
  // asynchronously (via the names-updated event). Prefer the resolved cache,
  // falling back to the object's own fields.
  function nameLines(agent) {
    const info = agent && agent.id && typeof BeeTransport.getCachedNameInfo === 'function'
      ? BeeTransport.getCachedNameInfo(agent.id)
      : null;
    if (info && (info.userName || info.label || info.displayName)) {
      return BeeUtils.agentNameLines({
        displayName: info.displayName || '',
        userName: info.userName || info.label || '',
        name: info.label || (agent && agent.name) || ''
      });
    }
    return BeeUtils.agentNameLines(agent || {});
  }

  const ME_TYPING_RESEND_MS = 4000;
  const ME_TYPING_IDLE_MS = 5000;
  const OTHER_TYPING_TIMEOUT_MS = 9000;
  let meTyping = { sessionId: null, active: false, lastSent: 0, timer: null };
  const incomingTypingTimers = {};
  let conferenceMode = { mode: 'create', sessionId: null };

  function isSessionChat(session) {
    return !!session && (session.type === 'group' || session.type === 'conference');
  }

  // The conversation list is split in two: private threads ("residents") and
  // group chats plus conferences ("sessions"). Each half's tab carries the
  // sum of its rows' unread counts, so a group message never hides behind the
  // private list and vice versa.
  let sessionFilter = 'residents';

  function sessionCategory(session) {
    return isSessionChat(session) ? 'sessions' : 'residents';
  }

  function setSessionFilter(category, rerender?) {
    sessionFilter = category === 'sessions' ? 'sessions' : 'residents';
    document.querySelectorAll<HTMLElement>('.im-subtab').forEach(function (btn) {
      const active = btn.dataset.imSub === sessionFilter;
      btn.classList.toggle('im-subtab--active', active);
      btn.setAttribute('aria-selected', active ? 'true' : 'false');
    });
    if (rerender !== false) renderSessions();
  }

  function updateSubtabBadges(counts) {
    document.querySelectorAll<HTMLElement>('.im-subtab').forEach(function (btn) {
      const badge = btn.querySelector<HTMLElement>('.im-subtab__badge');
      if (!badge) return;
      const n = (counts && counts[btn.dataset.imSub]) || 0;
      badge.textContent = n > 99 ? '99+' : String(n);
      badge.hidden = n === 0;
    });
  }

  function renderSession(session) {
    const row = document.createElement('div');
    row.className = 'im-session';
    row.dataset.sessionId = session.id;
    if (BeeState.get().activeImSession === session.id) {
      row.classList.add('im-session--active');
    }

    const p = session.participant;
    const online = p && p.online;
    const sessionChat = isSessionChat(session);
    const memberCount = sessionChat && Array.isArray(session.participants)
      ? session.participants.length : 0;
    const names = nameLines(p || {});
    // A group session's id IS the group id, so resolve its name and insignia
    // here - that way the tab shows the real group name and icon instead of a
    // generic "Group chat" glyph.
    const isGroup = session.type === 'group';
    let title = names.title;
    let insigniaId = '';
    if (isGroup && typeof BeeProfiles !== 'undefined') {
      const gname = BeeProfiles.getGroupName && BeeProfiles.getGroupName(session.id);
      if (gname) title = gname;
      insigniaId = (BeeProfiles.getGroupInsigniaId && BeeProfiles.getGroupInsigniaId(session.id)) || '';
      if ((!gname || !insigniaId) && BeeProfiles.queueGroupName) BeeProfiles.queueGroupName(session.id);
    }
    const avatarClass = 'im-session__avatar' + (sessionChat
      ? ' im-session__avatar--session'
      : (online ? ' im-session__avatar--online' : ''));
    const countBadge = (sessionChat && memberCount)
      ? '<span class="im-session__count">' + memberCount + '</span>' : '';
    let avatarNode;
    if (isGroup) {
      avatarNode = '<div class="' + avatarClass + '" data-agent-id="' + BeeUtils.escapeHtml(session.id) +
        '" data-kind="group" data-resolve-image="0" data-image-id="' + BeeUtils.escapeHtml(insigniaId) +
        '" data-label="' + BeeUtils.escapeHtml(title) + '">' + countBadge + '</div>';
    } else if (sessionChat) {
      avatarNode = '<div class="' + avatarClass + '">' + GROUP_GLYPH + countBadge + '</div>';
    } else {
      // A conversation list is short, so each resident's picture is worth a
      // properties request - otherwise the row kept its initials until their
      // profile happened to be opened.
      avatarNode = '<div class="' + avatarClass + '" data-agent-id="' + BeeUtils.escapeHtml((p && p.id) || '') +
        '" data-resolve-image="1" data-label="' + BeeUtils.escapeHtml(names.title) + '"' +
        (online ? ' data-online="1"' : '') + '></div>';
    }
    const mutedGlyph = session.muted
      ? '<span class="im-session__muted-glyph" title="' +
        BeeUtils.escapeHtml(t('im.notificationsMuted')) + '">' + MUTE_BELL_GLYPH + '</span>'
      : '';
    const typingActive = !sessionChat && session.typing;
    const previewText = typingActive
      ? t('im.typing')
      : (session.lastMessage || t('im.noMessagesYet'));
    const previewClass = 'im-session__preview' + (typingActive ? ' im-session__preview--typing' : '');
    const openBtn = document.createElement('button');
    openBtn.type = 'button';
    openBtn.className = 'im-session__open';
    openBtn.innerHTML =
      avatarNode +
      '<div class="im-session__body">' +
        '<div class="im-session__top">' +
          '<span class="im-session__name">' + BeeUtils.escapeHtml(title) + '</span>' +
          mutedGlyph +
          '<span class="im-session__time">' + BeeUtils.escapeHtml(BeeUtils.formatRelative(session.updatedAt)) + '</span>' +
        '</div>' +
        (names.subtitle
          ? '<div class="im-session__legacy">' + BeeUtils.escapeHtml(names.subtitle) + '</div>'
          : '') +
        '<p class="' + previewClass + '">' + BeeUtils.escapeHtml(previewText) + '</p>' +
      '</div>' +
      // A person's count is the loud pill; a group's or a conference's is
      // the quiet one, as on their tab and on the menu.
      (session.unread
        ? '<span class="im-session__unread' + (sessionChat ? ' im-session__unread--quiet' : '') + '">' +
          session.unread + '</span>'
        : '');

    const closeBtn = document.createElement('button');
    closeBtn.type = 'button';
    closeBtn.className = 'im-session__close icon-btn';
    const closeLabel = sessionChat ? t('im.leaveSession') : t('im.closeConversation');
    closeBtn.title = closeLabel;
    closeBtn.setAttribute('aria-label', closeLabel);
    closeBtn.innerHTML =
      '<svg viewBox="0 0 24 24" width="16" height="16" aria-hidden="true"><path fill="currentColor" d="M19 6.41L17.59 5 12 10.59 6.41 5 5 6.41 10.59 12 5 17.59 6.41 19 12 13.41 17.59 19 19 17.59 13.41 12z"/></svg>';

    openBtn.addEventListener('click', function () {
      openSession(session.id);
    });
    closeBtn.addEventListener('click', function (e) {
      e.stopPropagation();
      closeSession(session.id);
    });

    row.appendChild(openBtn);
    row.appendChild(closeBtn);
    if (!sessionChat || isGroup) {
      const thumb = openBtn.querySelector('[data-agent-id]');
      if (thumb) BeeAvatarThumb.refresh(thumb);
    }
    return row;
  }

  // Repaint one conversation's row in place, leaving the rest of the list
  // (and its thumbnails) alone. The row keeps its position until the next
  // full render sorts the list again.
  function refreshSessionRow(sessionId) {
    const container = document.getElementById('im-sessions');
    const session = sessionId ? BeeState.get().imSessions[sessionId] : null;
    if (!container || !session || session.dismissed) return;
    const old = Array.from(container.children).find(function (row: HTMLElement) {
      return row.dataset && row.dataset.sessionId === sessionId;
    }) as HTMLElement | undefined;
    if (!old) return;
    if (typeof BeeState.resolveParticipantPresence === 'function' && session.participant) {
      session.participant = BeeState.resolveParticipantPresence(session.participant);
    }
    old.replaceWith(renderSession(session));
  }

  // Whether the running call, if any, is this conversation's.
  function callIsOn(sessionId) {
    if (typeof BeeVoice === 'undefined' || typeof BeeVoice.callInfo !== 'function') return false;
    const info = BeeVoice.callInfo();
    const sid = String(sessionId || '').toLowerCase();
    return !!(info && sid && (String(info.sessionId || '').toLowerCase() === sid ||
      String(info.origin || '').toLowerCase() === sid));
  }

  // The user closes a conversation. A private thread is only put away: the
  // person's next message brings it back. A group chat or a conference is
  // left for good - the grid would otherwise pull us back in with the next
  // message - and stays closed until the user opens it from the group
  // (BeeState.refuseChat; the core does the turning away).
  function closeSession(sessionId) {
    if (!sessionId) return;
    const session = BeeState.get().imSessions[sessionId];
    if (!session) return;
    if (isSessionChat(session)) {
      const isGroup = session.type === 'group';
      // A call on this chat ends with it: no tab would be left to hang up from.
      if (callIsOn(sessionId)) BeeVoice.endCall();
      BeeState.refuseChat(sessionId);
      // The leave needs the session still on record, to know it is one.
      if (typeof BeeTransport.leaveImSession === 'function') BeeTransport.leaveImSession(sessionId);
      BeeState.closeImSession(sessionId);
      if (isGroup) BeeUtils.showToast(t('im.groupChatClosed'), 'info', 5000);
    } else {
      BeeState.dismissImSession(sessionId);
    }
    syncImLayout();
    renderSessions();
  }

  // Mute or unmute a group chat or a conference, and say what that means: a
  // group's mute is remembered with the group, a conference's lasts as long
  // as its tab.
  function toggleSessionMute(sessionId) {
    const session = sessionId ? BeeState.get().imSessions[sessionId] : null;
    if (!session) return;
    const isGroup = session.type === 'group';
    const muted = BeeState.setSessionMuted(sessionId);
    const text = !muted ? t('im.sessionUnmuted')
      : isGroup ? t('im.groupMuted') : t('im.sessionMuted');
    BeeUtils.showToast(text, 'success', muted && isGroup ? 4500 : 2500);
    syncImLayout();
    renderSessions();
  }

  function refreshIncomingImUi(sessionId) {
    if (!BeeNavigation.isTabActive('im')) return;
    const session = BeeState.get().imSessions[sessionId];
    if (!session || session.muted) return;
    if (BeeState.get().activeImSession === sessionId) {
      renderThread(sessionId);
      return;
    }
    renderSessionsSoon();
  }

  function refreshSessionPresence(session) {
    if (!session || !session.id) return;
    if (typeof BeeState.refreshImSessionPresence === 'function') {
      BeeState.refreshImSessionPresence(session.id);
    } else if (typeof BeeState.resolveParticipantPresence === 'function') {
      session.participant = BeeState.resolveParticipantPresence(session.participant);
    }
  }

  // The list is rebuilt whole, pictures and all. Messages can arrive dozens
  // at a time (the ones kept while the account was offline come in one go at
  // login), and a rebuild for each of them is what makes a viewer stall: the
  // events that only report news ask for one rebuild a moment later, which
  // shows the same. What the user does (open, close, switch) still rebuilds
  // at once.
  const SESSIONS_RENDER_DELAY_MS = 40;
  let sessionsRenderTimer = null;
  function renderSessionsSoon() {
    if (sessionsRenderTimer) return;
    sessionsRenderTimer = setTimeout(function () {
      sessionsRenderTimer = null;
      renderSessions();
    }, SESSIONS_RENDER_DELAY_MS);
  }

  function renderSessions() {
    if (sessionsRenderTimer) {
      clearTimeout(sessionsRenderTimer);
      sessionsRenderTimer = null;
    }
    const container = document.getElementById('im-sessions');
    if (!container) return;
    container.innerHTML = '';

    const all = (Object.values(BeeState.get().imSessions) as any[]).filter(function (session) {
      return !session.dismissed;
    });
    // Both tabs' unread sums come from every row, not just the visible half.
    const counts = { residents: 0, sessions: 0 };
    all.forEach(function (session) {
      counts[sessionCategory(session)] += session.unread || 0;
    });
    updateSubtabBadges(counts);

    const sessions = all.filter(function (session) {
      return sessionCategory(session) === sessionFilter;
    });
    sessions.sort(function (a, b) { return b.updatedAt - a.updatedAt; });

    if (!sessions.length) {
      const empty = document.createElement('div');
      empty.className = 'im-sessions__empty';
      empty.textContent = sessionFilter === 'sessions'
        ? t('im.noSessions')
        : t('im.noConversations');
      container.appendChild(empty);
      return;
    }

    sessions.forEach(function (session) {
      // Resolve presence inline here, without emitting - refreshImSessionPresence
      // fires 'im-sessions-updated' synchronously, which would re-enter
      // renderSessions mid-loop and duplicate rows.
      if (typeof BeeState.resolveParticipantPresence === 'function' && session.participant) {
        session.participant = BeeState.resolveParticipantPresence(session.participant);
      }
      container.appendChild(renderSession(session));
    });
  }

  function renderImMessage(msg) {
    // A line read back from the chat log: shown verbatim (it carries its own
    // timestamp and name), visibly dimmer than the live conversation.
    if (msg.history) {
      const row = document.createElement('div');
      row.className = 'msg msg--history';
      // A row can leave on its own (see 'im-history-dropped'): it is found by its id.
      if (msg.id) row.dataset.historyId = String(msg.id);
      const text = document.createElement('p');
      text.className = 'msg__body';
      text.textContent = String(msg.text || '');
      row.appendChild(text);
      return row;
    }
    // What the grid says about the conversation itself (BeeState.addImNotice):
    // set apart from what people said, in the words of the UI language.
    if (msg.source === 'system') {
      const row = document.createElement('div');
      row.className = 'msg msg--system';
      if (msg.id) row.dataset.noticeId = String(msg.id);
      const text = document.createElement('p');
      text.className = 'msg__body';
      text.textContent = BeeI18n.textOf(msg);
      row.appendChild(text);
      return row;
    }
    const el = document.createElement('div');
    el.className = 'msg ' + (msg.outgoing ? 'msg--outgoing' : 'msg--incoming');
    // An emote ("/me waves", flagged by the core): the name runs straight
    // into the action, in italics.
    const isEmote = !!msg.emote;
    if (isEmote) el.classList.add('msg--emote');
    const bodyText = isEmote
      ? String(msg.fromName || '') + String(msg.text || '').slice(3)
      : msg.text;

    const meta = document.createElement('div');
    meta.className = 'msg__meta';

    const name = document.createElement('span');
    name.className = 'msg__name';
    name.textContent = String(msg.fromName || '');
    // Right-clicking a sender's name offers their profile and copies.
    if (msg.fromId) {
      name.setAttribute('data-agent-id', String(msg.fromId));
      name.setAttribute('data-label', String(msg.fromName || ''));
    }

    const time = document.createElement('span');
    time.className = 'msg__time';
    // A message kept while the account was offline can be days old: the day
    // is shown with the hour whenever it is not today.
    time.textContent = String(BeeUtils.formatStamp(msg.timestamp) || '');

    meta.appendChild(name);
    meta.appendChild(time);

    const body = document.createElement('p');
    body.className = 'msg__body';

    const segments = typeof BeeSlurl.scanLinks === 'function'
      ? BeeSlurl.scanLinks(bodyText)
      : [{ type: 'text', text: String(bodyText || '') }];

    segments.forEach(function (seg) {
      if (seg.type === 'text') {
        body.appendChild(document.createTextNode(String(seg.text || '')));
        return;
      }
      const a = document.createElement('a');
      a.setAttribute('href', '#');
      if (seg.kind === 'slurl') {
        a.className = 'slurl-link';
        a.setAttribute('title', String(seg.url || ''));
        a.setAttribute('data-slurl', String(seg.url || ''));
        BeeSlurl.markAppLink(a, seg);
      } else {
        a.className = 'chat-link chat-link--' + (seg.trusted ? 'trusted' : 'external');
        a.setAttribute('title', String(seg.url || ''));
        a.setAttribute('data-url', String(seg.url || ''));
        a.setAttribute('data-trusted', seg.trusted ? '1' : '0');
      }
      a.textContent = String(seg.label || '');
      body.appendChild(a);
    });

    el.appendChild(meta);
    el.appendChild(body);
    BeeSlurl.bindLinks(el);
    return el;
  }

  // Header, status and roster only - no message-list rebuild. Safe to call on
  // presence or roster updates without disturbing scrollback.
  function updateThreadHeader(session) {
    if (!session) return;
    if (typeof BeeState.resolveParticipantPresence === 'function') {
      session.participant = BeeState.resolveParticipantPresence(session.participant);
    }
    const p = session.participant;
    const names = nameLines(p || {});
    const nameEl = document.getElementById('im-thread-name') as HTMLButtonElement | null;
    const statusEl = document.getElementById('im-thread-status');
    // The name in the header opens the profile behind the conversation: the
    // group's for a group chat, the resident's for a private thread. A
    // conference has no profile, so its name is just a label.
    const profileKind = session.type === 'group' ? 'group'
      : isSessionChat(session) ? '' : 'resident';
    if (nameEl) {
      nameEl.disabled = !profileKind;
      nameEl.title = profileKind === 'group' ? t('chat.viewGroupProfile')
        : profileKind === 'resident' ? t('chat.viewProfile') : '';
      nameEl.setAttribute('aria-label', nameEl.title || t('im.conversation'));
    }
    if (isSessionChat(session)) {
      const count = Array.isArray(session.participants) ? session.participants.length : 0;
      const typeLabel = session.type === 'group' ? t('im.groupChat') : t('im.conference');
      if (nameEl) nameEl.textContent = session.title || names.title || typeLabel;
      if (statusEl) {
        statusEl.textContent = t('im.sessionStatus', {
          type: typeLabel,
          members: t('im.memberCount', { count: count })
        });
      }
      renderRoster(session);
    } else {
      if (nameEl) nameEl.textContent = names.title;
      let status = names.subtitle || '';
      if (p && p.online) {
        const online = p.region
          ? t('im.onlineIn', { region: p.region })
          : t('common.online');
        status = status ? (status + ' \u00b7 ' + online) : online;
      } else {
        const offline = t('common.offline');
        status = status ? (status + ' \u00b7 ' + offline) : offline;
      }
      if (statusEl) statusEl.textContent = status;
    }
    syncImLayout();
  }

  // What the divider under the history block says: where the block came
  // from. Earlier messages the grid keeps are named as such, also when older
  // lines of the log on this device stand above them.
  function historyFromGrid(session) {
    return session.messages.some(function (msg) {
      return !!(msg && msg.history && msg.grid);
    });
  }

  function historyLabel(fromGrid) {
    return fromGrid ? t('im.fromGridHistory') : t('im.fromChatLog');
  }

  // Full rebuild - for opening or switching sessions, which jumps to the
  // latest message, as you expect when you open a conversation. `keepPlace`
  // is for a rebuild that happens under a reader instead (the history block
  // arriving a few seconds into a conversation): somebody who has scrolled
  // up stays on the lines they were reading.
  function renderThread(sessionId, keepPlace?) {
    const list = document.getElementById('im-messages');
    if (!list) return;
    const fromBottom = list.scrollHeight - list.scrollTop;
    const reading = !!keepPlace && (fromBottom - list.clientHeight) >= 40;
    list.innerHTML = '';
    const session = BeeState.get().imSessions[sessionId];
    if (!session) return;
    // History always sits as one block at the top; a divider under its last
    // line marks where the live conversation begins.
    let lastHistory = -1;
    session.messages.forEach(function (msg, i) {
      if (msg && msg.history) lastHistory = i;
    });
    session.messages.forEach(function (msg, i) {
      list.appendChild(renderImMessage(msg));
      if (i === lastHistory) {
        const divider = document.createElement('div');
        divider.className = 'im-history-divider';
        const fromGrid = historyFromGrid(session);
        if (fromGrid) divider.dataset.fromGrid = '1';
        divider.textContent = historyLabel(fromGrid);
        list.appendChild(divider);
      }
    });
    list.scrollTop = reading ? Math.max(0, list.scrollHeight - fromBottom) : list.scrollHeight;
    updateThreadHeader(session);
  }

  // One history row leaves the open thread: the message it was the stored
  // copy of has come in as a live line. The divider goes with the last row.
  function dropHistoryRow(rowId) {
    const list = document.getElementById('im-messages');
    if (!list || !rowId) return;
    const row = Array.from(list.children).find(function (el: HTMLElement) {
      return el.dataset && el.dataset.historyId === String(rowId);
    });
    if (row) row.remove();
    if (!list.querySelector('.msg--history')) {
      const divider = list.querySelector('.im-history-divider');
      if (divider) divider.remove();
    }
  }

  // Append a single new message to the already-rendered active thread, keeping
  // the user's scroll position unless they're already at the bottom. The DOM is
  // trimmed to the same cap the state layer keeps its message arrays at.
  function appendImMessage(msg) {
    const list = document.getElementById('im-messages');
    if (!list || !msg) return;
    const pinned = (list.scrollHeight - list.scrollTop - list.clientHeight) < 40;
    list.appendChild(renderImMessage(msg));
    while (list.childElementCount > 1000 && list.firstElementChild) {
      list.removeChild(list.firstElementChild);
    }
    if (pinned) list.scrollTop = list.scrollHeight;
  }

  function renderRoster(session) {
    const list = document.getElementById('im-roster-list');
    const countEl = document.getElementById('im-roster-count');
    if (!list) return;
    const participants = (session && Array.isArray(session.participants))
      ? session.participants : [];
    if (countEl) countEl.textContent = participants.length;
    list.innerHTML = '';
    if (!participants.length) {
      const empty = document.createElement('div');
      empty.className = 'conference-picker__empty';
      empty.textContent = t('im.noMembersYet');
      list.appendChild(empty);
      return;
    }
    const selfId = String((BeeState.get().agent || {}).id || '').toLowerCase();
    // The text moderation UI is group-only; conferences have no MOD or mute controls.
    const isGroup = !!(session && session.type === 'group');
    const canModerate = !!(session && session.canModerate) && isGroup;
    const sessionId = session.id;
    participants.slice().sort(function (a, b) {
      if (!!a.isModerator !== !!b.isModerator) return a.isModerator ? -1 : 1;
      return String(a.name || a.id).localeCompare(String(b.name || b.id));
    }).forEach(function (member) {
      const names = nameLines(member);
      const label = names.title || member.name || member.id;
      const isSelf = member.id && String(member.id).toLowerCase() === selfId;

      const item = document.createElement('div');
      item.className = 'im-roster__item';
      item.dataset.agentId = member.id;

      const nameBtn = document.createElement('button');
      nameBtn.type = 'button';
      nameBtn.className = 'im-roster__name-btn' + (isSelf ? ' im-roster__name-btn--static' : '');
      nameBtn.title = isSelf ? label : t('im.viewProfileOf', { name: label });
      nameBtn.innerHTML =
        '<span class="im-roster__dot' + (member.online ? ' im-roster__dot--online' : '') + '"></span>' +
        '<span class="im-roster__name' + (member.muted ? ' im-roster__name--muted' : '') + '">' +
          BeeUtils.escapeHtml(label) + '</span>' +
        ((member.isModerator && isGroup)
          ? '<span class="im-roster__mod">' + t('im.moderatorBadge') + '</span>'
          : '');
      if (!isSelf) {
        nameBtn.addEventListener('click', function () {
          if (typeof BeeProfile !== 'undefined' && BeeProfile.openAvatar) {
            BeeProfile.openAvatar(member.id, { agent: { id: member.id, name: label } });
          } else {
            startImWith({ id: member.id, name: label });
          }
        });
      } else {
        nameBtn.disabled = true;
      }
      item.appendChild(nameBtn);

      if (canModerate && !isSelf) {
        item.appendChild(moderationButton(sessionId, member, false));
        item.appendChild(moderationButton(sessionId, member, true));
      }
      list.appendChild(item);
    });
  }

  // A moderator's switch for one participant of a group's chat: their text
  // chat, or (`voice`) their voice. Each is taken away and given back on its
  // own; the roster the grid sends back says how things stand afterwards.
  function moderationButton(sessionId, member, voice) {
    const muted = voice ? !!member.voiceMuted : !!member.muted;
    const btn = document.createElement('button');
    btn.type = 'button';
    btn.className = 'im-roster__mute' + (voice ? ' im-roster__mute--voice' : '') +
      (muted ? ' im-roster__mute--active' : '');
    btn.title = voice
      ? (muted ? t('im.allowVoiceChat') : t('im.muteVoiceChat'))
      : (muted ? t('im.allowTextChat') : t('im.muteTextChat'));
    btn.setAttribute('aria-label', btn.title);
    btn.setAttribute('aria-pressed', muted ? 'true' : 'false');
    btn.innerHTML = voice ? VOICE_MUTE_GLYPH : MUTE_GLYPH;
    btn.addEventListener('click', function (e) {
      e.stopPropagation();
      const send = voice ? BeeTransport.moderateSessionVoice : BeeTransport.moderateSessionText;
      if (typeof send !== 'function') {
        BeeUtils.showToast(t('im.moderationUnavailable'), 'warning');
        return;
      }
      btn.disabled = true;
      send(sessionId, member.id, !muted)
        .catch(function (err) {
          BeeUtils.showToast(t('im.moderationFailed', { error: BeeUtils.errText(err) || String(err) }), 'warning');
        })
        .then(function () { btn.disabled = false; });
    });
    return btn;
  }

  function renderTyping() {
    const bar = document.getElementById('im-typing');
    const textEl = document.getElementById('im-typing-text');
    if (!bar) return;
    const activeId = BeeState.get().activeImSession;
    const session = activeId ? BeeState.get().imSessions[activeId] : null;
    const show = !!(session && !isSessionChat(session) && session.typing);
    if (show) {
      const name = session.typingName ||
        (session.participant &&
          (nameLines(session.participant).title || session.participant.name)) ||
        t('chat.someone');
      if (textEl) textEl.textContent = t('im.isTyping', { name: name });
      bar.hidden = false;
    } else {
      bar.hidden = true;
    }
  }

  function activeP2PSessionId() {
    const sid = BeeState.get().activeImSession;
    if (!sid) return null;
    const session = BeeState.get().imSessions[sid];
    if (!session || isSessionChat(session)) return null;
    return sid;
  }

  function scheduleTypingIdle() {
    if (meTyping.timer) clearTimeout(meTyping.timer);
    meTyping.timer = setTimeout(endTyping, ME_TYPING_IDLE_MS);
  }

  function beginTyping() {
    if (typeof BeeTransport.sendTypingState !== 'function') return;
    const sid = activeP2PSessionId();
    if (!sid || !BeeState.gridOnline()) return;
    const now = Date.now();
    if (!meTyping.active || meTyping.sessionId !== sid) {
      if (meTyping.active && meTyping.sessionId && meTyping.sessionId !== sid) {
        BeeTransport.sendTypingState(meTyping.sessionId, false);
      }
      meTyping.sessionId = sid;
      meTyping.active = true;
      meTyping.lastSent = now;
      BeeTransport.sendTypingState(sid, true);
    } else if (now - meTyping.lastSent > ME_TYPING_RESEND_MS) {
      meTyping.lastSent = now;
      BeeTransport.sendTypingState(sid, true);
    }
    scheduleTypingIdle();
  }

  function endTyping() {
    if (meTyping.timer) { clearTimeout(meTyping.timer); meTyping.timer = null; }
    if (meTyping.active && meTyping.sessionId &&
        typeof BeeTransport.sendTypingState === 'function') {
      BeeTransport.sendTypingState(meTyping.sessionId, false);
    }
    meTyping.active = false;
    meTyping.sessionId = null;
  }

  // The header's actions as a list, behind the one chip a narrow screen shows
  // instead of the row. Every entry stands for a button of that row and
  // presses it, so the two cannot drift apart: what the row hides is left
  // out, what it greys out is greyed out here, and a button added to the row
  // turns up in the list by itself. Only the wording is the list's own - a
  // chip may say why it is greyed out, an entry has to name what it does.
  function actionLabel(btn: HTMLButtonElement, session) {
    const on = btn.classList.contains('im-action-btn--active');
    switch (btn.id) {
      case 'im-call': return on ? t('im.hangUp') : t('im.startVoiceCall');
      case 'im-members': return rosterShown() ? t('im.hideMembers') : t('im.showMembers');
      case 'im-invite': return t('im.inviteToConference');
      case 'im-mute-session': return on ? t('im.unmuteNotifications') : t('im.muteNotifications');
      case 'im-profile': return session.type === 'group' ? t('im.groupProfile') : t('common.profile');
      case 'im-pay': return t('currency.pay');
      case 'im-friend': return t('im.offerFriendship');
      case 'im-tp-offer': return t('im.offerTeleport');
      case 'im-tp-request': return t('im.requestTeleport');
      case 'im-block': return on ? t('im.unblockResident') : t('im.blockResident');
      case 'im-close': return isSessionChat(session) ? t('im.leaveSession') : t('im.closeConversation');
      default: return btn.title || btn.getAttribute('aria-label') || '';
    }
  }

  function closeActionsMenu() {
    const menu = document.getElementById('im-actions-menu');
    const toggle = document.getElementById('im-actions-toggle');
    if (menu && !menu.hidden) {
      menu.hidden = true;
      menu.innerHTML = '';
    }
    if (toggle) toggle.setAttribute('aria-expanded', 'false');
  }

  function openActionsMenu() {
    const menu = document.getElementById('im-actions-menu');
    const toggle = document.getElementById('im-actions-toggle');
    const sessionId = BeeState.get().activeImSession;
    const session = sessionId ? BeeState.get().imSessions[sessionId] : null;
    if (!menu || !toggle || !session) return;
    // A lost session leaves only "close" alive in the row (the stylesheet
    // takes the pointer from the rest), and the list says the same.
    const lost = !!BeeState.get().sessionLost;
    const row = Array.prototype.slice.call(
      document.querySelectorAll<HTMLButtonElement>('.im-thread__actions .im-action-btn')) as HTMLButtonElement[];
    // The row's own order, but for "close": in a list that one comes last.
    const ordered = row.filter(function (btn) { return btn.id !== 'im-close'; })
      .concat(row.filter(function (btn) { return btn.id === 'im-close'; }));
    menu.innerHTML = '';
    ordered.forEach(function (btn) {
      if (btn.hidden) return;
      const label = actionLabel(btn, session);
      if (!label) return;
      // A chip greyed out without a word of why has nothing to act on in
      // this conversation (blocking, in a group chat): no entry for it.
      if (btn.disabled && btn.title === label) return;
      const item = document.createElement('button');
      item.type = 'button';
      item.setAttribute('role', 'menuitem');
      const icon = btn.querySelector('svg');
      if (icon) item.appendChild(icon.cloneNode(true));
      const text = document.createElement('span');
      text.textContent = label;
      item.appendChild(text);
      if (btn.classList.contains('im-action-btn--active')) item.dataset.active = '1';
      if (btn.disabled || (lost && btn.id !== 'im-close')) {
        item.disabled = true;
        // The chip's own title is the reason ("Resident is offline").
        if (btn.title && btn.title !== label) item.title = btn.title;
      } else {
        item.addEventListener('click', function () {
          closeActionsMenu();
          btn.click();
        });
      }
      menu.appendChild(item);
    });
    if (!menu.childElementCount) return;
    menu.hidden = false;
    toggle.setAttribute('aria-expanded', 'true');
  }

  // Puts away a member list that lies over the messages, and says whether
  // there was one: a phone's Back button asks before it leaves the
  // conversation (android-bridge.ts).
  function dismissRoster() {
    const roster = document.getElementById('im-roster');
    if (!rosterOver || !isNarrow() || !roster || !roster.getClientRects().length) return false;
    rosterOver = false;
    syncImLayout();
    return true;
  }

  function syncImLayout() {
    const sessionId = BeeState.get().activeImSession;
    const layout = document.querySelector('.im-layout');
    const empty = document.getElementById('im-empty');
    const messages = document.getElementById('im-messages');
    const form = document.getElementById('im-form');
    const input = document.getElementById('im-input') as HTMLTextAreaElement | null;
    const tpOffer = document.getElementById('im-tp-offer') as HTMLButtonElement | null;
    const tpRequest = document.getElementById('im-tp-request') as HTMLButtonElement | null;
    const profileBtn = document.getElementById('im-profile') as HTMLButtonElement | null;
    const payBtn = document.getElementById('im-pay') as HTMLButtonElement | null;
    const friendBtn = document.getElementById('im-friend') as HTMLButtonElement | null;
    const blockBtn = document.getElementById('im-block') as HTMLButtonElement | null;
    const closeBtn = document.getElementById('im-close') as HTMLButtonElement | null;
    const hasSession = !!sessionId;
    const session = hasSession ? BeeState.get().imSessions[sessionId] : null;
    const sessionChat = isSessionChat(session);
    const p2p = hasSession && !sessionChat;
    const participantId = p2p && session.participant ? session.participant.id : '';
    const participant = p2p && session.participant ? session.participant : null;
    const isFriend = participantId && typeof BeeTransport.isBuddy === 'function'
      ? BeeTransport.isBuddy(participantId)
      : false;
    const tpOnline = participant && typeof BeeTransport.isAgentOnline === 'function'
      ? BeeTransport.isAgentOnline(participantId, participant)
      : true;
    const body = document.getElementById('im-thread-body');
    const roster = document.getElementById('im-roster');
    const membersBtn = document.getElementById('im-members') as HTMLButtonElement | null;
    const inviteBtn = document.getElementById('im-invite') as HTMLButtonElement | null;
    const muteSessionBtn = document.getElementById('im-mute-session') as HTMLButtonElement | null;
    const actionsToggle = document.getElementById('im-actions-toggle') as HTMLButtonElement | null;
    const isConference = sessionChat && session && session.type === 'conference';

    // Another conversation (or none): a member list lying over the messages
    // belonged to the one before, and so did an open list of actions.
    if ((sessionId || null) !== rosterSession) {
      rosterSession = sessionId || null;
      rosterOver = false;
      closeActionsMenu();
    }

    if (layout) layout.classList.toggle('im-layout--active', hasSession);
    if (empty) empty.hidden = hasSession;
    if (body) body.hidden = !hasSession;
    if (messages) messages.hidden = !hasSession;
    if (form) form.classList.toggle('composer--disabled', !hasSession);
    if (input) input.disabled = !hasSession;
    if (form) {
      const sendBtn = form.querySelector<HTMLButtonElement>('[type="submit"]');
      if (sendBtn) sendBtn.disabled = !hasSession;
    }
    [payBtn, friendBtn, tpOffer, tpRequest].forEach(function (btn) {
      if (!btn) return;
      btn.hidden = sessionChat;
      btn.disabled = !p2p;
    });
    // The profile button serves private threads and group chats alike (the
    // group's profile for the latter); a conference has nothing to open.
    const isGroupChat = sessionChat && session && session.type === 'group';
    if (profileBtn) {
      profileBtn.hidden = sessionChat && !isGroupChat;
      profileBtn.disabled = !(p2p || isGroupChat);
    }
    if (tpOffer) {
      tpOffer.disabled = !p2p || !tpOnline;
      tpOffer.title = !p2p ? t('im.offerTeleport')
        : (tpOnline ? t('im.offerTeleport') : t('im.residentOffline'));
    }
    if (tpRequest) {
      tpRequest.disabled = !p2p || !tpOnline;
      tpRequest.title = !p2p ? t('im.requestTeleport')
        : (tpOnline ? t('im.requestTeleport') : t('im.residentOffline'));
    }
    if (profileBtn) {
      profileBtn.title = isGroupChat ? t('im.groupProfile') : t('common.profile');
      profileBtn.setAttribute('aria-label', profileBtn.title);
      profileBtn.removeAttribute('aria-disabled');
    }
    if (friendBtn) {
      friendBtn.disabled = !p2p || isFriend;
      friendBtn.title = isFriend ? t('im.alreadyFriends') : t('im.offerFriendship');
    }
    if (blockBtn) {
      const blocked = !!(participantId && typeof BeeBuddies !== 'undefined' &&
        BeeBuddies.isBlocked && BeeBuddies.isBlocked(participantId));
      blockBtn.disabled = !p2p;
      blockBtn.classList.toggle('im-action-btn--active', blocked);
      blockBtn.setAttribute('aria-pressed', blocked ? 'true' : 'false');
      blockBtn.title = blocked ? t('im.unblockResident') : t('im.blockResident');
      blockBtn.setAttribute('aria-label', blockBtn.title);
    }
    const callBtn = document.getElementById('im-call') as HTMLButtonElement | null;
    if (callBtn) {
      const voiceOk = typeof BeeVoice !== 'undefined' && typeof BeeSettings !== 'undefined' &&
        !!BeeSettings.get('voiceEnabled') && BeeState.gridOnline();
      const info = voiceOk && BeeVoice.callInfo ? BeeVoice.callInfo() : null;
      const sid = String(sessionId || '').toLowerCase();
      const inThisCall = !!(info && (String(info.sessionId || '').toLowerCase() === sid ||
        String(info.origin || '').toLowerCase() === sid));
      callBtn.hidden = !hasSession || !voiceOk;
      callBtn.disabled = !hasSession || !voiceOk || (!!info && !inThisCall);
      callBtn.classList.toggle('im-action-btn--active', inThisCall);
      callBtn.title = inThisCall ? t('im.hangUp')
        : info ? t('im.alreadyInCall')
          : t('im.startVoiceCall');
      callBtn.setAttribute('aria-label', callBtn.title);
    }
    if (membersBtn) {
      membersBtn.hidden = !sessionChat;
      membersBtn.title = rosterShown() ? t('im.hideMembers') : t('im.showMembers');
    }
    if (inviteBtn) {
      inviteBtn.hidden = !isConference;
      inviteBtn.disabled = !isConference;
    }
    if (muteSessionBtn) {
      muteSessionBtn.hidden = !sessionChat;
      const muted = !!(session && session.muted);
      muteSessionBtn.classList.toggle('im-action-btn--active', muted);
      muteSessionBtn.setAttribute('aria-pressed', muted ? 'true' : 'false');
      muteSessionBtn.title = muted ? t('im.unmuteNotifications') : t('im.muteNotifications');
    }
    if (roster) roster.hidden = !(sessionChat && rosterShown());
    if (closeBtn) {
      closeBtn.disabled = !hasSession;
      closeBtn.title = sessionChat ? t('im.leaveSession') : t('im.closeConversation');
      closeBtn.setAttribute('aria-label', closeBtn.title);
    }
    if (actionsToggle) actionsToggle.disabled = !hasSession;

    if (!hasSession) {
      const nameEl = document.getElementById('im-thread-name') as HTMLButtonElement | null;
      if (nameEl) {
        nameEl.textContent = t('im.conversation');
        nameEl.disabled = true;
        nameEl.title = '';
        nameEl.setAttribute('aria-label', t('im.conversation'));
      }
      document.getElementById('im-thread-status').textContent = '';
      if (messages) messages.innerHTML = '';
    }
    renderTyping();
  }

  // The profile behind the active conversation: the group's for a group
  // chat, the resident's for a private thread. Both the header name and the
  // profile button open it.
  function openActiveProfile() {
    const sessionId = BeeState.get().activeImSession;
    const session = sessionId ? BeeState.get().imSessions[sessionId] : null;
    if (!session || typeof BeeProfile === 'undefined') return;
    if (session.type === 'group') {
      const opts: { group?: { name: string }; isMember?: boolean } = { isMember: true };
      if (session.title) opts.group = { name: session.title };
      BeeProfile.openGroup(sessionId, opts);
      return;
    }
    if (isSessionChat(session)) return;
    const participant = session.participant;
    if (!participant || !participant.id) return;
    BeeProfile.openAvatar(participant.id, { agent: participant });
  }

  function getActiveParticipant() {
    const sessionId = BeeState.get().activeImSession;
    if (!sessionId) return null;
    const session = BeeState.get().imSessions[sessionId];
    return session && session.participant ? session.participant : null;
  }

  function openPayDialog(participant) {
    const dialog = document.getElementById('pay-dialog') as HTMLDialogElement | null;
    const nameEl = document.getElementById('pay-target-name');
    const amountEl = document.getElementById('pay-amount') as HTMLInputElement | null;
    const noteEl = document.getElementById('pay-note') as HTMLInputElement | null;
    if (!dialog || !participant) return;
    const names = nameLines(participant);
    if (nameEl) {
      nameEl.textContent = t('im.payTo', { name: names.title || participant.name || t('common.resident') });
    }
    if (amountEl) amountEl.value = '';
    if (noteEl) noteEl.value = '';
    dialog.dataset.targetId = participant.id || '';
    if (typeof dialog.showModal === 'function') {
      dialog.showModal();
    }
  }

  function openSession(sessionId) {
    const session = BeeState.get().imSessions[sessionId];
    if (!session) return;

    refreshSessionPresence(session);

    BeeState.markImSessionRead(sessionId);
    BeeState.patch({ activeImSession: sessionId });

    // Opening a conversation from elsewhere (People, Radar, a group profile)
    // shows the tab that lists it, so the highlighted row is actually visible.
    if (sessionCategory(session) !== sessionFilter) setSessionFilter(sessionCategory(session), false);

    syncImLayout();
    renderSessions();
    renderThread(sessionId);
    BeeNavigation.switchTab('im');
  }

  function startImWith(participant) {
    const sessionId = BeeState.ensureImSession(participant);
    if (sessionId) openSession(sessionId);
  }

  function openGroupChat(groupId, groupName) {
    if (!groupId) return;
    if (!BeeState.gridOnline()) {
      BeeUtils.showToast(t('im.connectForGroupChat'), 'warning');
      return;
    }
    // Asking for the chat is what brings a closed one back: it is welcome
    // again before its tab opens, and the core hears of it before the
    // session is started (the transport sends the start behind that word).
    BeeState.welcomeChat(groupId);
    BeeState.ensureKeyedSession(groupId, { type: 'group', title: groupName || '' });
    if (typeof BeeTransport.openGroupChat === 'function') {
      BeeTransport.openGroupChat(groupId, groupName || '');
    }
    openSession(groupId);
  }

  function openConferenceDialog(preselectIds?, options?) {
    const dialog = document.getElementById('conference-dialog') as HTMLDialogElement | null;
    const picker = document.getElementById('conference-picker');
    const titleEl = document.getElementById('conference-title') as HTMLInputElement | null;
    const titleField = document.getElementById('conference-title-field');
    const heading = document.getElementById('conference-dialog-title');
    const submit = document.getElementById('conference-submit');
    if (!dialog || !picker) return;
    if (!BeeState.gridOnline()) {
      BeeUtils.showToast(t('im.connectForConference'), 'warning');
      return;
    }
    const opts = options || {};
    const mode = opts.mode === 'invite' ? 'invite' : 'create';
    conferenceMode = { mode: mode, sessionId: opts.sessionId || null };
    if (heading) {
      heading.textContent = mode === 'invite'
        ? t('im.inviteToConference')
        : t('im.newConferenceChat');
    }
    if (submit) submit.textContent = mode === 'invite' ? t('im.invite') : t('common.start');
    // What was the "Session name" field is now a contact filter, handy in both
    // modes (the sim auto-names conferences from their participants).
    if (titleField) titleField.hidden = false;

    const exclude = {};
    (opts.excludeIds || []).forEach(function (id) {
      exclude[String(id).toLowerCase()] = true;
    });
    const preselect = {};
    (preselectIds || []).forEach(function (id) {
      preselect[String(id).toLowerCase()] = true;
    });
    if (titleEl) {
      titleEl.value = '';
      // Live-filter the participant list by account or display name as the user types.
      titleEl.oninput = function () {
        const q = titleEl.value.trim().toLowerCase();
        picker.querySelectorAll<HTMLElement>('.conference-picker__row').forEach(function (row) {
          const hay = row.getAttribute('data-filter') || '';
          row.style.display = (!q || hay.indexOf(q) !== -1) ? '' : 'none';
        });
      };
    }
    picker.innerHTML = '';
    const buddies = (BeeState.get().buddies || []).slice().filter(function (b) {
      return !exclude[String(b.id).toLowerCase()];
    }).sort(function (a, b) {
      const an = nameLines(a).title || a.name || '';
      const bn = nameLines(b).title || b.name || '';
      return an.localeCompare(bn);
    });
    if (!buddies.length) {
      const empty = document.createElement('div');
      empty.className = 'conference-picker__empty';
      empty.textContent = t('im.noContacts');
      picker.appendChild(empty);
    } else {
      buddies.forEach(function (buddy) {
        const nl = nameLines(buddy);
        const label = nl.title || buddy.name || buddy.id;
        const row = document.createElement('label');
        row.className = 'conference-picker__row';
        // The filter key favours the account/user name (what people type to look
        // someone up) but also includes the display name, so either one matches.
        row.setAttribute('data-filter',
          // nameLines returns { title, subtitle } - the previous nl.userName /
          // nl.displayName here were always undefined, so the resolved username
          // never made it into the filter key. subtitle is that username.
          [buddy.userName, nl.subtitle, label].filter(Boolean).join(' ').toLowerCase());
        const cb = document.createElement('input');
        cb.type = 'checkbox';
        cb.value = buddy.id;
        if (preselect[String(buddy.id).toLowerCase()]) cb.checked = true;
        const span = document.createElement('span');
        span.textContent = label;
        row.appendChild(cb);
        row.appendChild(span);
        picker.appendChild(row);
      });
    }
    if (typeof dialog.showModal === 'function') dialog.showModal();
  }

  function handleSubmit(e) {
    e.preventDefault();
    const sessionId = BeeState.get().activeImSession;
    const input = document.getElementById('im-input') as HTMLTextAreaElement | null;
    const text = input.value.trim();
    if (!sessionId || !text || !BeeState.gridOnline()) return;

    // The sim doesn't echo our own IMs back to us, so the line is shown here,
    // once the core has taken it. One the core refuses was not sent: its
    // reason is shown, and the line goes back into the box while its
    // conversation is still the open one and nothing was typed there since.
    BeeTransport.sendIm(sessionId, text).then(function () {
      const agent = BeeState.get().agent || {};
      BeeState.addImMessage(sessionId, {
        id: BeeUtils.uuid(),
        fromId: agent.id || '',
        fromName: agent.displayName || agent.name || t('common.you'),
        text: text,
        outgoing: true,
        timestamp: Date.now()
      }, null, null);
    }, function (err) {
      const reason = BeeUtils.errText(err);
      if (reason) BeeUtils.showToast(reason, 'error');
      if (!input.value && BeeState.get().activeImSession === sessionId) {
        input.value = text;
        resetImInputHeight();
      }
    });
    input.value = '';
    resetImInputHeight();
    endTyping();
  }

  function activate() {
    const active = BeeState.get().activeImSession;
    // The open thread is on screen again: whatever it collected while another
    // tab was showing is read now.
    if (active) BeeState.markImSessionRead(active);
    renderSessions();
    syncImLayout();
    if (active) renderThread(active);
  }

  // The thread's call button: hang up when this thread's call is running,
  // otherwise start one. Groups and conferences call their own session
  // ("call"); a private thread rings the person directly ("start p2p voice"
  // on the same session id) - no conference is involved.
  async function handleCallButton() {
    const sessionId = BeeState.get().activeImSession;
    const session = sessionId ? BeeState.get().imSessions[sessionId] : null;
    if (!session || typeof BeeVoice === 'undefined') return;
    const info = BeeVoice.callInfo();
    const sid = String(sessionId).toLowerCase();
    if (info && (String(info.sessionId || '').toLowerCase() === sid || String(info.origin || '').toLowerCase() === sid)) {
      BeeVoice.endCall();
      return;
    }
    if (info) return; // one call at a time
    const title = session.title || (session.participant && session.participant.name) || t('im.voiceCall');
    if (isSessionChat(session)) {
      void BeeVoice.startCall(session.id, title);
      return;
    }
    const peer = session.participant && session.participant.id;
    if (!peer) return;
    void BeeVoice.startP2PCall(sessionId, peer, title);
  }

  // Someone rings: ask, never auto-join. Declining tells the sim so the
  // caller's side stops ringing.
  async function handleCallInvite(invite) {
    if (!invite || !invite.sessionId || typeof BeeVoice === 'undefined') return;
    if (typeof BeeSettings !== 'undefined' && !BeeSettings.get('voiceEnabled')) return;
    if (BeeVoice.inCall()) return;
    const who = String(invite.fromName || t('chat.someone'));
    const name = String(invite.sessionName || '');
    const ok = await BeeUtils.confirm({
      title: t('im.incomingCall'),
      message: name && name !== who
        ? t('im.callInviteIn', { name: who, session: name })
        : t('im.callInvite', { name: who }),
      confirmLabel: t('im.joinCall'),
      cancelLabel: t('common.decline'),
      // The caller chose the moment, not the user: Enter must not join.
      fromOutside: true
    });
    const p2p = Number(invite.invitationType) === 2;
    if (!ok) {
      if (!p2p) {
        BeeBridge.invoke('sl_chat_session_decline', { sessionId: invite.sessionId }).catch(function () {});
      }
      return;
    }
    // Group/conference calls join the text side of the session too; a P2P
    // call lives on the plain IM session, which needs no server-side join.
    if (!p2p) {
      BeeBridge.invoke('sl_chat_session_accept', { sessionId: invite.sessionId }).catch(function () {});
    }
    void BeeVoice.answerCall(invite);
  }

  function init() {
    document.getElementById('im-form').addEventListener('submit', handleSubmit);
    const callBtn = document.getElementById('im-call');
    if (callBtn) callBtn.addEventListener('click', function () { void handleCallButton(); });
    BeeTransport.on('voice-call-invite', function (invite) { void handleCallInvite(invite); });
    BeeTransport.on('voice-call', syncImLayout);
    // Right-click actions on conversation rows and the open thread's title.
    if (typeof BeeContextMenu !== 'undefined' && BeeContextMenu.register) {
      BeeContextMenu.register('.im-session', function (host) {
        const sid = host.dataset.sessionId;
        const session = sid ? BeeState.get().imSessions[sid] : null;
        if (!session) return [];
        const sessionChat = isSessionChat(session);
        const items = [
          { label: t('im.openConversation'), action: function () { openSession(sid); } }
        ];
        if (sessionChat) {
          items.push({
            label: session.muted ? t('im.unmuteNotifications') : t('im.muteNotifications'),
            action: function () { toggleSessionMute(sid); }
          });
        }
        items.push({
          label: sessionChat ? t('im.leaveSession') : t('im.closeConversation'),
          action: function () { closeSession(sid); }
        });
        // P2P rows: profile and copies (the avatar carries the id, but the
        // whole row deserves them).
        const p = !sessionChat && session.participant ? session.participant : null;
        if (p && p.id) {
          items.push({
            label: t('chat.viewProfile'),
            action: function () {
              if (typeof BeeProfile !== 'undefined' && BeeProfile.openAvatar) BeeProfile.openAvatar(p.id);
            }
          });
          items.push({
            label: t('common.copyUuid'),
            action: function () {
              if (navigator.clipboard) {
                navigator.clipboard.writeText(p.id).then(function () {
                  BeeUtils.showToast(t('common.copiedWhat', { what: t('common.uuid') }), 'success');
                }).catch(function () {});
              }
            }
          });
        }
        return items;
      });
      BeeContextMenu.register('.im-thread__title', function () {
        const sid = BeeState.get().activeImSession;
        const session = sid ? BeeState.get().imSessions[sid] : null;
        if (!session) return [];
        const items = [];
        const p = !isSessionChat(session) && session.participant ? session.participant : null;
        const name = p ? (p.name || '') : (session.title || '');
        if (p && p.id) {
          items.push({
            label: t('chat.viewProfile'),
            action: function () {
              if (typeof BeeProfile !== 'undefined' && BeeProfile.openAvatar) BeeProfile.openAvatar(p.id);
            }
          });
        }
        if (name) {
          items.push({
            label: t('common.copyName'),
            action: function () {
              if (navigator.clipboard) {
                navigator.clipboard.writeText(name).then(function () {
                  BeeUtils.showToast(t('common.copiedWhat', { what: t('common.name') }), 'success');
                }).catch(function () {});
              }
            }
          });
        }
        items.push({
          label: t('common.copyUuid'),
          action: function () {
            const id = p && p.id ? p.id : sid;
            if (navigator.clipboard && id) {
              navigator.clipboard.writeText(id).then(function () {
                BeeUtils.showToast(t('common.copiedWhat', { what: t('common.uuid') }), 'success');
              }).catch(function () {});
            }
          }
        });
        return items;
      });
    }
    // Turning voice off in settings hides the call button immediately.
    if (typeof BeeSettings !== 'undefined' && BeeSettings.onChange) {
      BeeSettings.onChange(function (key) {
        if (key === 'voiceEnabled') syncImLayout();
      });
    }
    document.getElementById('im-back').addEventListener('click', function () {
      BeeState.patch({ activeImSession: null });
      syncImLayout();
      renderSessions();
    });
    const closeBtn = document.getElementById('im-close') as HTMLButtonElement | null;
    if (closeBtn) {
      closeBtn.addEventListener('click', function () {
        const sessionId = BeeState.get().activeImSession;
        if (sessionId) closeSession(sessionId);
      });
    }
    // The member list's switch; syncImLayout titles it with the way it goes.
    const membersBtn = document.getElementById('im-members') as HTMLButtonElement | null;
    if (membersBtn) {
      membersBtn.addEventListener('click', function () {
        toggleRoster();
        syncImLayout();
      });
    }
    // Where the list lies over the messages, a tap on what is left of them
    // puts it away again.
    const messageList = document.getElementById('im-messages');
    if (messageList) messageList.addEventListener('click', function () { dismissRoster(); });
    // The narrow screen's chip, with the row of actions as a list under it.
    const actionsToggle = document.getElementById('im-actions-toggle');
    const actionsMenu = document.getElementById('im-actions-menu');
    if (actionsToggle && actionsMenu) {
      actionsToggle.addEventListener('click', function () {
        if (actionsMenu.hidden) openActionsMenu();
        else closeActionsMenu();
      });
      // A click anywhere else puts the list away, and so does Escape - which
      // is also what a phone's Back button sends for it (android-bridge.ts).
      document.addEventListener('click', function (e) {
        if (actionsMenu.hidden) return;
        const target = e.target as Node;
        if (!actionsMenu.contains(target) && !actionsToggle.contains(target)) closeActionsMenu();
      });
      document.addEventListener('keydown', function (e) {
        if (e.key === 'Escape') closeActionsMenu();
      });
    }
    // Turning the phone, or dragging the window across the breakpoint, swaps
    // the chip for the row and one member list for the other.
    if (NARROW) {
      const onWidthChange = function () {
        closeActionsMenu();
        syncImLayout();
      };
      if (typeof NARROW.addEventListener === 'function') NARROW.addEventListener('change', onWidthChange);
      else if (typeof NARROW.addListener === 'function') NARROW.addListener(onWidthChange);
    }
    const inviteBtn = document.getElementById('im-invite') as HTMLButtonElement | null;
    if (inviteBtn) {
      inviteBtn.addEventListener('click', function () {
        const sid = BeeState.get().activeImSession;
        const session = sid ? BeeState.get().imSessions[sid] : null;
        if (!session || session.type !== 'conference') return;
        const existing = (session.participants || []).map(function (p) { return p.id; });
        openConferenceDialog([], { mode: 'invite', sessionId: sid, excludeIds: existing });
      });
    }
    const muteSessionBtn = document.getElementById('im-mute-session') as HTMLButtonElement | null;
    if (muteSessionBtn) {
      muteSessionBtn.addEventListener('click', function () {
        const sid = BeeState.get().activeImSession;
        if (sid) toggleSessionMute(sid);
      });
    }
    const imInput = document.getElementById('im-input') as HTMLTextAreaElement | null;
    if (imInput) {
      resetImInputHeight = BeeUtils.bindAutoGrowTextarea(imInput, { maxRows: 3 });
      imInput.addEventListener('input', function () {
        if (imInput.value.trim()) beginTyping();
        else endTyping();
      });
      imInput.addEventListener('blur', endTyping);
    }
    const newConfBtn = document.getElementById('im-new-conference');
    if (newConfBtn) {
      newConfBtn.addEventListener('click', function () { openConferenceDialog(); });
    }
    const conferenceDialog = document.getElementById('conference-dialog') as HTMLDialogElement | null;
    const conferenceForm = document.getElementById('conference-form');
    const conferenceCancel = document.getElementById('conference-cancel');
    if (conferenceCancel && conferenceDialog) {
      conferenceCancel.addEventListener('click', function () {
        BeeUtils.dismissDialog(conferenceDialog);
      });
    }
    if (conferenceForm && conferenceDialog) {
      conferenceForm.addEventListener('submit', function (e) {
        e.preventDefault();
        const picker = document.getElementById('conference-picker');
        const ids = Array.prototype.slice
          .call(picker.querySelectorAll<HTMLElement>('input[type="checkbox"]:checked'))
          .map(function (cb) { return cb.value; });
        if (!ids.length) {
          BeeUtils.showToast(t('im.selectParticipant'), 'warning');
          return;
        }
        BeeUtils.dismissDialog(conferenceDialog);
        if (conferenceMode.mode === 'invite' && conferenceMode.sessionId) {
          const invited = ids.length;
          Promise.resolve(BeeTransport.inviteToSession(conferenceMode.sessionId, ids))
            .then(function (result) {
              if (!result || !result.sent) throw new Error('send failed');
              BeeUtils.showToast(t('im.invitedCount', { count: invited }), 'success');
            }).catch(function (err) {
              BeeUtils.showToast(t('im.inviteFailed', { error: BeeUtils.errText(err) || String(err) }), 'warning');
            });
          return;
        }
        // The dialog's text field is a contact filter now, not a session name, so
        // let the sim auto-name the conference from its participants.
        Promise.resolve(BeeTransport.startConference(ids, '')).then(function (result) {
          // startConference resolves { sessionId, type, title } - open by its id.
          const sid = result && result.sessionId ? result.sessionId : result;
          if (sid) openSession(sid);
        }).catch(function (err) {
          BeeUtils.showToast(t('im.conferenceFailed', { error: BeeUtils.errText(err) || String(err) }), 'warning');
        });
      });
    }
    // The hint's tab links are part of a translated line (data-i18n-html), so
    // the markup is rebuilt on a language switch: listen on the container.
    const emptyHint = document.getElementById('im-empty');
    if (emptyHint) {
      emptyHint.addEventListener('click', function (e) {
        const btn = (e.target as HTMLElement).closest('.im-tab-link');
        const tab = btn ? btn.getAttribute('data-tab-link') : '';
        if (tab) BeeNavigation.switchTab(tab);
      });
    }
    document.querySelectorAll<HTMLElement>('.im-subtab').forEach(function (btn) {
      btn.addEventListener('click', function () {
        setSessionFilter(btn.dataset.imSub);
      });
    });
    (document.getElementById('im-profile') as HTMLButtonElement).addEventListener('click', openActiveProfile);
    (document.getElementById('im-thread-name') as HTMLButtonElement).addEventListener('click', openActiveProfile);
    (document.getElementById('im-tp-offer') as HTMLButtonElement).addEventListener('click', function () {
      const session = BeeState.get().imSessions[BeeState.get().activeImSession];
      if (!session || !session.participant) return;
      BeeTeleportUI.offerTo(session.participant.id, session.participant.name, session.participant);
    });
    (document.getElementById('im-tp-request') as HTMLButtonElement).addEventListener('click', function () {
      const session = BeeState.get().imSessions[BeeState.get().activeImSession];
      if (!session || !session.participant) return;
      BeeTeleportUI.requestFrom(session.participant.id, session.participant.name, session.participant);
    });
    (document.getElementById('im-pay') as HTMLButtonElement).addEventListener('click', function () {
      const participant = getActiveParticipant();
      if (!participant) return;
      openPayDialog(participant);
    });
    BeeTransport.on('mute-list', function () { syncImLayout(); });

    const imBlockBtn = document.getElementById('im-block') as HTMLButtonElement | null;
    if (imBlockBtn) {
      imBlockBtn.addEventListener('click', async function () {
        const participant = getActiveParticipant();
        if (!participant || !participant.id || typeof BeeBuddies === 'undefined') return;
        const names = nameLines(participant);
        const label = names.title || participant.name || t('im.thisResident');
        if (BeeBuddies.isBlocked && BeeBuddies.isBlocked(participant.id)) {
          await BeeBuddies.unblock(participant.id, label);
          syncImLayout();
          return;
        }
        const ok = await BeeUtils.confirm({
          title: t('im.blockTitle'),
          message: t('im.blockMessage', { name: label }),
          confirmLabel: t('im.block'),
          danger: true
        });
        if (!ok) return;
        await BeeBuddies.block(participant.id, label);
        syncImLayout();
      });
    }
    (document.getElementById('im-friend') as HTMLButtonElement).addEventListener('click', async function () {
      const participant = getActiveParticipant();
      if (!participant || !participant.id) return;
      const names = nameLines(participant);
      const label = names.title || participant.name || t('im.thisResident');
      const ok = await BeeUtils.confirm({
        title: t('im.offerFriendshipTitle'),
        message: t('im.offerFriendshipMessage', { name: label }),
        confirmLabel: t('im.sendOffer')
      });
      if (!ok) return;
      BeeTransport.offerFriendship(participant.id).then(function (result) {
        if (result && result.alreadyFriend) {
          BeeUtils.showToast(t('im.alreadyFriendsNote'), 'warning');
          syncImLayout();
          return;
        }
        if (result && result.sent) {
          BeeUtils.showToast(t('im.friendshipSent'), 'success');
        } else {
          BeeUtils.showToast(t('im.friendshipSendFailed'), 'warning');
        }
      });
    });
    const payForm = document.getElementById('pay-form');
    const payDialog = document.getElementById('pay-dialog') as HTMLDialogElement | null;
    const payCancel = document.getElementById('pay-cancel');
    if (payCancel && payDialog) {
      payCancel.addEventListener('click', function () {
        BeeUtils.dismissDialog(payDialog);
      });
    }
    if (payForm && payDialog) {
      // One payment at a time: a second Send (or Enter, then a tap) while the
      // first is still on the wire used to transfer the L$ twice.
      let paying = false;
      payForm.addEventListener('submit', function (e) {
        e.preventDefault();
        if (paying) return;
        const targetId = payDialog.dataset.targetId;
        const amount = parseInt((document.getElementById('pay-amount') as HTMLInputElement).value, 10);
        const note = (document.getElementById('pay-note') as HTMLInputElement).value.trim();
        if (!targetId || !amount || amount < 1) return;
        const submit = document.getElementById('pay-submit') as HTMLButtonElement | null;
        paying = true;
        if (submit) submit.disabled = true;
        const release = function () {
          paying = false;
          if (submit) submit.disabled = false;
        };
        BeeTransport.payResident(targetId, amount, note).then(function (result) {
          release();
          if (result && result.sent) {
            BeeUtils.showToast(t('im.paymentSent'), 'success');
            BeeUtils.dismissDialog(payDialog);
          } else {
            BeeUtils.showToast(t('im.paymentFailed'), 'warning');
          }
        }).catch(function (err) {
          release();
          BeeUtils.showToast(t('im.paymentFailedReason', { error: BeeUtils.errText(err) || String(err) }), 'warning');
        });
      });
    }

    BeeState.on('im-session-new', function () {
      renderSessionsSoon();
    });
    BeeState.on('im-session-reopened', function (data) {
      if (data && data.sessionId) refreshIncomingImUi(data.sessionId);
      else if (BeeNavigation.isTabActive('im')) renderSessionsSoon();
    });
    BeeState.on('im-sessions-updated', function () {
      renderSessionsSoon();
      // Session metadata changed (rename, remap, roster, presence) - the message
      // list itself is untouched, so refresh the header only. A full renderThread
      // here would yank the reader's scrollback to the bottom.
      const active = BeeState.get().activeImSession;
      if (active && BeeNavigation.isTabActive('im')) {
        const session = BeeState.get().imSessions[active];
        if (session) updateThreadHeader(session);
      }
    });
    BeeState.on('im-history', function (data) {
      if (!data || !data.sessionId) return;
      // The log tail arrives just after the thread first paints; the grid's
      // earlier messages can take a few seconds more. Either way the block
      // goes in above what is on screen, and a reader who has scrolled up
      // keeps their place.
      if (BeeNavigation.isTabActive('im') &&
          BeeState.get().activeImSession === data.sessionId) {
        renderThread(data.sessionId, true);
      }
    });
    BeeState.on('im-history-dropped', function (data) {
      if (!data || !data.sessionId) return;
      if (BeeState.get().activeImSession === data.sessionId) dropHistoryRow(data.id);
    });
    BeeState.on('im', function (data) {
      if (!data || !data.message) return;
      if (!BeeNavigation.isTabActive('im')) return;
      if (BeeState.get().activeImSession === data.sessionId) {
        appendImMessage(data.message);
        // The open conversation's own row (preview, time) would otherwise
        // stay stale until something else redraws the list.
        refreshSessionRow(data.sessionId);
        return;
      }
      if (!data.message.outgoing) refreshIncomingImUi(data.sessionId);
    });
    // A notice goes under the open conversation's last line; any other
    // conversation shows it when it is opened, out of its transcript.
    BeeState.on('im-notice', function (data) {
      if (!data || !data.message || !BeeNavigation.isTabActive('im')) return;
      if (BeeState.get().activeImSession === data.sessionId) appendImMessage(data.message);
    });
    BeeState.on('im-roster-updated', function (data) {
      if (!BeeNavigation.isTabActive('im')) return;
      renderSessionsSoon();
      const active = BeeState.get().activeImSession;
      if (active && data && active === data.sessionId) {
        const session = BeeState.get().imSessions[active];
        // Roster or presence change: refresh the header and roster only, never
        // rebuild the message list (that would wipe scrollback).
        if (session) updateThreadHeader(session);
      }
    });

    // Names resolve only after the roster/session list first renders; repaint
    // here so members show real names instead of the "?" placeholder.
    BeeTransport.on('names-updated', function () {
      if (!BeeNavigation.isTabActive('im')) return;
      renderSessionsSoon();
      const active = BeeState.get().activeImSession;
      const session = active && BeeState.get().imSessions[active];
      if (session) updateThreadHeader(session);
    });
    // A group-chat tab's group name and insignia also resolve asynchronously.
    if (typeof BeeProfiles !== 'undefined' && BeeProfiles.onChange) {
      BeeProfiles.onChange(function (evt) {
        if (!BeeNavigation.isTabActive('im')) return;
        if (evt && (evt.kind === 'group' || evt.kind === 'membership')) renderSessions();
      });
    }
    BeeState.on('im-typing-changed', function (data) {
      if (!data || !data.sessionId) return;
      if (incomingTypingTimers[data.sessionId]) {
        clearTimeout(incomingTypingTimers[data.sessionId]);
        delete incomingTypingTimers[data.sessionId];
      }
      if (data.typing) {
        incomingTypingTimers[data.sessionId] = setTimeout(function () {
          delete incomingTypingTimers[data.sessionId];
          BeeState.setSessionTyping(data.sessionId, false);
        }, OTHER_TYPING_TIMEOUT_MS);
      }
      if (!BeeNavigation.isTabActive('im')) return;
      renderSessionsSoon();
      if (BeeState.get().activeImSession === data.sessionId) renderTyping();
    });

    BeeTransport.on('buddies-updated', function () {
      if (!BeeNavigation.isTabActive('im')) return;
      syncImLayout();
      // Presence only affects the header/status line, never the transcript.
      const active = BeeState.get().activeImSession;
      if (active) {
        const session = BeeState.get().imSessions[active];
        if (session) updateThreadHeader(session);
      }
      renderSessionsSoon();
    });

    BeeState.on('im-session-closed', function () {
      syncImLayout();
      renderSessions();
    });

    BeeState.on('im-session-dismissed', function () {
      syncImLayout();
      renderSessions();
    });

    BeeState.on('reset', function () {
      Object.keys(incomingTypingTimers).forEach(function (sid) {
        clearTimeout(incomingTypingTimers[sid]);
        delete incomingTypingTimers[sid];
      });
      if (meTyping.timer) clearTimeout(meTyping.timer);
      meTyping = { sessionId: null, active: false, lastSent: 0, timer: null };
      if (sessionsRenderTimer) {
        clearTimeout(sessionsRenderTimer);
        sessionsRenderTimer = null;
      }
      document.getElementById('im-sessions').innerHTML = '';
      document.getElementById('im-messages').innerHTML = '';
      updateSubtabBadges(null);
      const typingBar = document.getElementById('im-typing');
      if (typingBar) typingBar.hidden = true;
      syncImLayout();
    });

    // A language switch: the titles syncImLayout paints, the list's previews
    // and the open thread's header read in the new words; the history
    // divider and the grid's notices are relabelled in place so the
    // scrollback stays where it is.
    BeeI18n.onChange(function () {
      closeActionsMenu();
      syncImLayout();
      renderSessions();
      const active = BeeState.get().activeImSession;
      const session = active ? BeeState.get().imSessions[active] : null;
      if (session) updateThreadHeader(session);
      document.querySelectorAll<HTMLElement>('.im-history-divider').forEach(function (divider) {
        divider.textContent = historyLabel(divider.dataset.fromGrid === '1');
      });
      document.querySelectorAll<HTMLElement>('#im-messages [data-notice-id]').forEach(function (row) {
        const notice = session && session.messages.find(function (m) {
          return !!m && String(m.id) === row.dataset.noticeId;
        });
        const body = row.querySelector('.msg__body');
        if (notice && body) body.textContent = BeeI18n.textOf(notice);
      });
    });

    syncImLayout();
  }

  return {
    init: init,
    openSession: openSession,
    startImWith: startImWith,
    openGroupChat: openGroupChat,
    openConferenceDialog: openConferenceDialog,
    activate: activate,
    closeSession: closeSession,
    dismissRoster: dismissRoster
  };
})();
