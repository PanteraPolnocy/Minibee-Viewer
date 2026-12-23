/**
 * Buddies - the friends list.
 */
const BeeBuddies = (function () {
  'use strict';

  const t = BeeI18n.t;

  let filter = '';
  let onlineOnly = false;

  // A buddy arrives with just a UUID; its display name resolves later and
  // asynchronously via GetDisplayNames (which reaches us as names-updated).
  // Prefer the resolved cache, falling back to whatever the buddy object carries.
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
    return BeeUtils.agentNameLines(agent);
  }

  function iconProfile() {
    return '<svg viewBox="0 0 24 24" width="18" height="18" aria-hidden="true"><path fill="currentColor" d="M12 12c2.21 0 4-1.79 4-4s-1.79-4-4-4-4 1.79-4 4 1.79 4 4 4zm0 2c-2.67 0-8 1.34-8 4v2h16v-2c0-2.66-5.33-4-8-4z"/></svg>';
  }

  function renderItem(buddy) {
    const li = document.createElement('li');
    li.className = 'entity-item';
    li.dataset.id = buddy.id;
    const names = nameLines(buddy);
    const status = buddy.online ? t('common.online') : t('common.offline');
    const notes = notesFor(buddy) ? ' - ' + notesFor(buddy) : '';
    const profileLabel = BeeUtils.escapeHtml(t('common.profile'));
    const imLabel = BeeUtils.escapeHtml(t('common.sendIm'));

    li.innerHTML =
      '<div class="entity-item__avatar' + (buddy.online ? ' entity-item__avatar--online' : '') +
        '" data-agent-id="' + BeeUtils.escapeHtml(buddy.id) + '" data-resolve-image="1" data-label="' +
        BeeUtils.escapeHtml(names.title) + '"></div>' +
      '<div class="entity-item__body">' +
        '<div class="entity-item__name">' + BeeUtils.escapeHtml(names.title) + '</div>' +
        (names.subtitle
          ? '<div class="entity-item__legacy">' + BeeUtils.escapeHtml(names.subtitle) + '</div>'
          : '') +
        '<div class="entity-item__sub">' + BeeUtils.escapeHtml(status + notes) + '</div>' +
      '</div>' +
      '<div class="entity-item__actions">' +
        '<button type="button" class="icon-btn" data-action="profile" title="' + profileLabel +
          '" aria-label="' + profileLabel + '">' +
          iconProfile() +
        '</button>' +
        '<button type="button" class="icon-btn" data-action="im" title="' + imLabel +
          '" aria-label="' + imLabel + '">' +
          '<svg viewBox="0 0 24 24" width="18" height="18"><path fill="currentColor" d="M20 4H4c-1.1 0-2 .9-2 2v12c0 1.1.9 2 2 2h16c1.1 0 2-.9 2-2V6c0-1.1-.9-2-2-2zm0 14H4V6l8 5 8-5v12z"/></svg>' +
        '</button>' +
      '</div>';

    li.addEventListener('click', function (e) {
      if ((e.target as HTMLElement).closest('[data-action="profile"]')) {
        e.stopPropagation();
        BeeProfile.openAvatar(buddy.id, { agent: buddy });
        return;
      }
      if ((e.target as HTMLElement).closest('[data-action="im"]')) {
        e.stopPropagation();
        BeeIm.startImWith(buddy);
        return;
      }
      // Stop here - otherwise this same click bubbles up to the document
      // handler that closes the menu, and it would open and shut in one event.
      e.stopPropagation();
      showContextMenu(e, buddy);
    });

    // Right-click opens the same row menu the tap does.
    li.addEventListener('contextmenu', function (e) {
      e.preventDefault();
      e.stopPropagation();
      showContextMenu(e, buddy);
    });

    return li;
  }

  function notesFor(buddy) {
    if (!buddy) return '';
    if (buddy.notes) return buddy.notes;
    if (typeof BeeProfiles === 'undefined' || !BeeProfiles.getAvatarProfile) return '';
    const p = BeeProfiles.getAvatarProfile(buddy.id);
    return (p && p.notes) || '';
  }

  function copyToClipboard(text, what) {
    if (!text || !navigator.clipboard) return;
    navigator.clipboard.writeText(text).then(function () {
      BeeUtils.showToast(t('common.copiedWhat', { what: what }), 'success');
    }).catch(function () {});
  }

  function showContextMenu(e, buddy) {
    const menu = document.getElementById('context-menu');
    menu.innerHTML = '';
    menu.hidden = false;

    const buddyNames = nameLines(buddy);
    const offlineTitle = t('im.residentOffline');
    const actions = [
      { label: t('common.sendIm'), fn: function () { BeeIm.startImWith(buddy); } },
      { label: t('common.copyName'),
        fn: function () { copyToClipboard(buddyNames.title || buddy.name || '', t('common.name')); } },
      { label: t('common.copyUuid'),
        fn: function () { copyToClipboard(buddy.id, t('common.uuid')); } },
      { label: t('people.startConference'), fn: function () {
        if (BeeIm && typeof BeeIm.openConferenceDialog === 'function') {
          BeeIm.openConferenceDialog([buddy.id]);
        }
      } },
      { label: t('common.profile'), fn: function () { BeeProfile.openAvatar(buddy.id, { agent: buddy }); } },
      { label: t('teleport.offer'),
        fn: function () { BeeTeleportUI.offerTo(buddy.id, buddy.name, buddy); },
        disabled: !buddy.online, disabledTitle: offlineTitle },
      { label: t('teleport.request'),
        fn: function () { BeeTeleportUI.requestFrom(buddy.id, buddy.name, buddy); },
        disabled: !buddy.online, disabledTitle: offlineTitle },
      { label: t('profile.removeFriend'), fn: async function () {
        const names = nameLines(buddy);
        const label = names.title || buddy.name || t('people.thisFriend');
        const ok = await BeeUtils.confirm({
          title: t('profile.removeFriendTitle'),
          message: t('profile.removeFriendMessage', { name: label }),
          confirmLabel: t('common.remove'),
          danger: true
        });
        if (!ok) return;
        BeeTransport.removeFriendship(buddy.id).then(function (result) {
          if (result && result.sent) {
            BeeUtils.showToast(t('profile.friendRemoved'), 'success');
          } else if (result && result.notFriend) {
            BeeUtils.showToast(t('profile.notOnFriendsList'), 'warning');
          } else {
            BeeUtils.showToast(t('profile.removeFriendFailed'), 'warning');
          }
        }).catch(function () {
          BeeUtils.showToast(t('profile.removeFriendFailed'), 'warning');
        });
      }, danger: true }
    ];

    actions.forEach(function (action) {
      const btn = document.createElement('button');
      btn.type = 'button';
      btn.textContent = action.label;
      if (action.danger) btn.dataset.danger = 'true';
      if (action.disabled) {
        btn.disabled = true;
        if (action.disabledTitle) btn.title = action.disabledTitle;
      }
      btn.addEventListener('click', function () {
        menu.hidden = true;
        action.fn();
      });
      menu.appendChild(btn);
    });

    // Measure the real menu, then clamp it fully on-screen: eight rows are
    // taller than the old fixed allowance, and as the row's primary tap
    // action it usually opens near the bottom edge of a phone screen, where
    // "Teleport request" and "Remove friend" ended up unreachable.
    const rect = menu.getBoundingClientRect();
    menu.style.left = Math.max(0, Math.min(e.clientX, window.innerWidth - rect.width - 8)) + 'px';
    menu.style.top = Math.max(0, Math.min(e.clientY, window.innerHeight - rect.height - 8)) + 'px';
  }

  function render() {
    const list = document.getElementById('buddies-list');
    if (!list) return;
    list.innerHTML = '';

    let buddies = BeeState.get().buddies.slice();
    if (onlineOnly) buddies = buddies.filter(function (b) { return b.online; });
    if (filter) {
      const q = filter.toLowerCase();
      buddies = buddies.filter(function (b) {
        const names = nameLines(b);
        return names.title.toLowerCase().indexOf(q) !== -1 ||
          (names.subtitle && names.subtitle.toLowerCase().indexOf(q) !== -1) ||
          (notesFor(b) && notesFor(b).toLowerCase().indexOf(q) !== -1);
      });
    }

    const sortKey = function (b) {
      const names = nameLines(b);
      return String(names.title || b.name || b.id || '').toLowerCase();
    };
    buddies.sort(function (a, b) {
      if (!a.online !== !b.online) return a.online ? -1 : 1;
      return sortKey(a).localeCompare(sortKey(b));
    });

    if (!buddies.length) {
      const empty = document.createElement('li');
      empty.className = 'entity-item';
      empty.style.cursor = 'default';
      empty.innerHTML = '<div class="entity-item__sub">' +
        BeeUtils.escapeHtml(t('people.noMatch')) + '</div>';
      list.appendChild(empty);
      return;
    }

    buddies.forEach(function (buddy) {
      list.appendChild(renderItem(buddy));
    });
    list.querySelectorAll<HTMLElement>('.entity-item__avatar[data-agent-id]').forEach(function (node) {
      BeeAvatarThumb.refresh(node);
    });
  }

  // --- Blocked ---------------------------------------------------------------

  // The grid's kinds of entry that has an id. One made by name has none:
  // whatever bears the name is blocked, and the name is all there is to show
  // or to take off.
  const BLOCK_RESIDENT = 1;
  const BLOCK_OBJECT = 2;
  const BLOCK_GROUP = 3;

  let blocked = [];
  // The rows on screen, in their order: a row is found again by its place.
  let shownBlocked = [];
  let blockedFilter = '';
  let blockedAsked = false;

  function requestBlocked(force) {
    if (blockedAsked && !force) return;
    if (!BeeState.gridOnline()) return;
    blockedAsked = true;
    if (typeof BeeBridge !== 'undefined' && BeeBridge.invoke) {
      BeeBridge.invoke('sl_request_mute_list').catch(function () { blockedAsked = false; });
    }
  }

  function renderBlocked() {
    const list = document.getElementById('blocked-list');
    if (!list) return;
    list.innerHTML = '';

    let entries = blocked.slice();
    if (blockedFilter) {
      const q = blockedFilter.toLowerCase();
      entries = entries.filter(function (entry) {
        return labelFor(entry).toLowerCase().indexOf(q) !== -1;
      });
    }
    entries.sort(function (a, b) {
      return labelFor(a).toLowerCase().localeCompare(labelFor(b).toLowerCase());
    });
    shownBlocked = entries;

    if (!entries.length) {
      const empty = document.createElement('li');
      empty.className = 'entity-item';
      empty.style.cursor = 'default';
      const msg = blockedFilter ? t('people.noBlockedMatch')
        : blockedAsked ? t('people.nobodyBlocked')
          : t('people.pressRefresh');
      empty.innerHTML = '<div class="entity-item__sub">' + BeeUtils.escapeHtml(msg) + '</div>';
      list.appendChild(empty);
      return;
    }

    entries.forEach(function (entry, index) {
      const resident = isResidentEntry(entry);
      const label = labelFor(entry);
      const kind = kindLabel(entry);
      const li = document.createElement('li');
      li.className = 'entity-item';
      li.dataset.blockedRow = String(index);
      if (resident) {
        // The generic context menu turns the agent id into profile/copy entries.
        li.dataset.agentId = entry.id;
        li.dataset.label = label;
      }
      li.innerHTML =
        '<div class="entity-item__body">' +
          '<div class="entity-item__name">' + BeeUtils.escapeHtml(label) + '</div>' +
          (kind ? '<div class="entity-item__sub">' + BeeUtils.escapeHtml(kind) + '</div>' : '') +
        '</div>';
      const actions = document.createElement('div');
      actions.className = 'entity-item__actions';
      // Only a resident has a profile to open.
      if (resident) {
        const profile = document.createElement('button');
        profile.type = 'button';
        profile.className = 'btn btn--ghost btn--sm';
        profile.textContent = t('common.profile');
        profile.addEventListener('click', function (e) {
          e.stopPropagation();
          BeeProfile.openAvatar(entry.id);
        });
        actions.appendChild(profile);
      }
      // Named unblockBtn: a `const unblock` here used to shadow the module's
      // unblock() function, so clicking it threw instead of unblocking.
      const unblockBtn = document.createElement('button');
      unblockBtn.type = 'button';
      unblockBtn.className = 'btn btn--secondary btn--sm';
      unblockBtn.textContent = t('profile.unblock');
      unblockBtn.addEventListener('click', function (e) {
        e.stopPropagation();
        unblockEntry(entry);
      });
      actions.appendChild(unblockBtn);
      li.appendChild(actions);
      list.appendChild(li);
    });
  }

  function isResidentEntry(entry) {
    return !!entry.id && Number(entry.type) === BLOCK_RESIDENT;
  }

  // What kind of entry a row is, in words. A kind unknown here gets none.
  function kindLabel(entry) {
    if (!entry.id) return t('people.blockedByName');
    switch (Number(entry.type)) {
      case BLOCK_RESIDENT: return t('profile.resident');
      case BLOCK_OBJECT: return t('chat.object');
      case BLOCK_GROUP: return t('groups.group');
      default: return '';
    }
  }

  // The sim's copy of the list keeps account names, not display names, and can be stale -
  // so for a resident prefer whatever the name cache knows. Anything else goes
  // by the name it was blocked under.
  function labelFor(entry) {
    const cached = isResidentEntry(entry) && BeeTransport.getCachedName ? BeeTransport.getCachedName(entry.id) : '';
    return cached || entry.name || entry.id || '';
  }

  // Whether two entries are the same one: by id where they have one, by name
  // where neither has.
  function sameEntry(a, b) {
    if (a.id || b.id) return String(a.id || '').toLowerCase() === String(b.id || '').toLowerCase();
    return a.name === b.name;
  }

  function setTab(tab) {
    const which = tab === 'blocked' ? 'blocked' : 'friends';
    document.querySelectorAll<HTMLElement>('[data-people-tab]').forEach(function (btn) {
      const on = btn.dataset.peopleTab === which;
      btn.classList.toggle('settings-tab--active', on);
      btn.setAttribute('aria-selected', on ? 'true' : 'false');
    });
    const friends = document.getElementById('people-pane-friends');
    const blockedPane = document.getElementById('people-pane-blocked');
    if (friends) friends.hidden = which !== 'friends';
    if (blockedPane) blockedPane.hidden = which !== 'blocked';
    if (which === 'blocked') {
      requestBlocked(false);
      renderBlocked();
    } else {
      render();
    }
  }

  function init() {
    if (typeof BeeSettings !== 'undefined') {
      onlineOnly = !!BeeSettings.get('buddiesOnlineOnly');
      const onlineEl = document.getElementById('buddies-online-only') as HTMLInputElement | null;
      if (onlineEl) onlineEl.checked = onlineOnly;
    }
    // Right-clicking a blocked row offers the unblock, next to the generic
    // profile/copy entries a resident's id already provides.
    if (typeof BeeContextMenu !== 'undefined' && BeeContextMenu.register) {
      BeeContextMenu.register('#blocked-list .entity-item', function (host) {
        const entry = shownBlocked[Number(host.dataset.blockedRow)];
        if (!entry) return [];
        return [{
          label: t('profile.unblock'),
          action: function () { unblockEntry(entry); }
        }];
      });
    }

    document.querySelectorAll<HTMLElement>('[data-people-tab]').forEach(function (btn) {
      btn.addEventListener('click', function () { setTab(btn.dataset.peopleTab); });
    });
    const blockedSearch = document.getElementById('blocked-search') as HTMLInputElement | null;
    if (blockedSearch) {
      blockedSearch.addEventListener('input', BeeUtils.debounce(function () {
        blockedFilter = blockedSearch.value.trim();
        renderBlocked();
      }, 200));
    }
    const blockedBtn = document.getElementById('blocked-refresh');
    if (blockedBtn) blockedBtn.addEventListener('click', function () { requestBlocked(true); });

    BeeTransport.on('mute-list', function (data) {
      blocked = data && Array.isArray(data.entries) ? data.entries : [];
      blockedAsked = true;
      const error = BeeI18n.field(data, 'error');
      if (error && typeof BeeUtils !== 'undefined' && BeeUtils.showToast) {
        BeeUtils.showToast(error, 'warning');
      }
      renderBlocked();
    });

    BeeState.on('change', function (partial) {
      if (partial.connected === true) {
        blockedAsked = false;
        requestBlocked(true);
      }
    });

    document.getElementById('buddies-search').addEventListener('input', BeeUtils.debounce(function (e) {
      filter = e.target.value.trim();
      render();
    }, 200));

    document.getElementById('buddies-online-only').addEventListener('change', function (e) {
      onlineOnly = (e.target as HTMLInputElement).checked;
      if (typeof BeeSettings !== 'undefined') {
        BeeSettings.set('buddiesOnlineOnly', onlineOnly);
      }
      render();
    });

    document.addEventListener('click', function (e) {
      const menu = document.getElementById('context-menu');
      if (!menu.hidden && !menu.contains(e.target as Node)) menu.hidden = true;
    });

    BeeState.on('change', function (partial) {
      if (partial.buddies && BeeNavigation.isTabActive('buddies')) render();
    });

    // Names land asynchronously, after the list has first rendered, so repaint
    // to swap the UUID placeholder out for the real names on each row.
    BeeTransport.on('names-updated', function () {
      if (BeeNavigation.isTabActive('buddies')) {
        render();
        renderBlocked();
      }
    });

    // A language switch repaints both lists in the new words.
    BeeI18n.onChange(function () {
      render();
      renderBlocked();
    });

    BeeState.on('reset', function () {
      filter = '';
      onlineOnly = typeof BeeSettings !== 'undefined' ? !!BeeSettings.get('buddiesOnlineOnly') : false;
      (document.getElementById('buddies-search') as HTMLInputElement).value = '';
      (document.getElementById('buddies-online-only') as HTMLInputElement).checked = onlineOnly;
      blocked = [];
      blockedFilter = '';
      blockedAsked = false;
      const bs = document.getElementById('blocked-search') as HTMLInputElement | null;
      if (bs) bs.value = '';
      setTab('friends');
    });
  }

  // The name that goes on the wire is the resident's login name, the way the
  // reference sends it - not the "Display Name (login.name)" label the UI shows.
  // The sim files the entry under this name, so a composite would be stored and
  // read back as the resident's name forever.
  function wireName(id, label) {
    const p = (typeof BeeProfiles !== 'undefined' && BeeProfiles.getAvatarProfile)
      ? BeeProfiles.getAvatarProfile(id) : null;
    const legacy = p ? String(p.userName || p.legacyName || '').trim() : '';
    if (legacy && !BeeUtils.isUuid(legacy)) return legacy;
    // No cached profile: peel the login name back out of the composite label.
    const composite = String(label || '').match(/\(([^()]+)\)\s*$/);
    return (composite ? composite[1] : String(label || '')).trim();
  }

  function block(id, name) {
    if (!id || typeof BeeBridge === 'undefined') return Promise.resolve(false);
    return BeeBridge.invoke('sl_block_agent', { agentId: id, name: wireName(id, name) })
      .then(function () {
        BeeUtils.showToast(t('people.blockedToast', { name: name || t('common.resident') }), 'success');
        // The sim stores the list but never echoes an addition back, so our own
        // copy becomes the truth the moment the message goes out - insert and
        // render, so the list reflects the write straight away.
        //
        // Deliberately no refresh here. Re-requesting the list races the sim's
        // write: the file it sends back is the pre-write one, so the entry we
        // just added gets wiped a second later, the row vanishes and the button
        // flips back to Block. The sim's copy is only re-read at login.
        const key = String(id).toLowerCase();
        if (!blocked.some(function (p) { return String(p.id).toLowerCase() === key; })) {
          // Store the wire name so the row reads the same before and after a relog.
          blocked = blocked.concat([{ id: id, name: wireName(id, name), type: 1, flags: 0 }]);
        }
        renderBlocked();
        return true;
      })
      .catch(function (err) {
        BeeUtils.showToast(BeeUtils.errText(err) || t('people.blockFailed'), 'warning');
        return false;
      });
  }

  function unblock(id, name) {
    if (!id || typeof BeeBridge === 'undefined') return Promise.resolve(false);
    return BeeBridge.invoke('sl_unblock_agent', { agentId: id, name: wireName(id, name) })
      .then(function () {
        BeeUtils.showToast(t('people.unblockedToast', { name: name || t('common.resident') }), 'success');
        // Same as block(): our copy is the truth once the removal is sent, and a
        // refresh here would race the sim's write and resurrect the row.
        blocked = blocked.filter(function (p) {
          return String(p.id).toLowerCase() !== String(id).toLowerCase();
        });
        renderBlocked();
        return true;
      })
      .catch(function (err) {
        BeeUtils.showToast(BeeUtils.errText(err) || t('people.unblockFailed'), 'warning');
        return false;
      });
  }

  // Take one row off the list. A resident goes the way an unblock from a
  // profile does. Anything else is taken off as the list holds it: by its id
  // with the name stored beside it, or - made by name - by that name alone.
  function unblockEntry(entry) {
    const label = labelFor(entry);
    if (isResidentEntry(entry)) return unblock(entry.id, label);
    if (typeof BeeBridge === 'undefined') return Promise.resolve(false);
    const sent = entry.id
      ? BeeBridge.invoke('sl_unblock_agent', { agentId: entry.id, name: entry.name || '' })
      : BeeBridge.invoke('sl_unblock_name', { name: entry.name || '' });
    return sent
      .then(function () {
        BeeUtils.showToast(t('people.unblockedToast', { name: label }), 'success');
        // As in unblock(): our copy is the truth once the removal is sent.
        blocked = blocked.filter(function (other) { return !sameEntry(other, entry); });
        renderBlocked();
        return true;
      })
      .catch(function (err) {
        BeeUtils.showToast(BeeUtils.errText(err) || t('people.unblockEntryFailed'), 'warning');
        return false;
      });
  }

  function isBlocked(id) {
    if (!id) return false;
    const key = String(id).toLowerCase();
    return blocked.some(function (p) { return String(p.id).toLowerCase() === key; });
  }

  return {
    init: init, render: render, setTab: setTab,
    block: block, unblock: unblock, isBlocked: isBlocked,
    requestBlocked: requestBlocked
  };
})();
