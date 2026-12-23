/**
 * The floater that shows avatar and group profiles.
 */
const BeeProfile = (function () {
  'use strict';

  const t = BeeI18n.t;
  const th = BeeI18n.html;

  const ZERO_UUID = '00000000-0000-0000-0000-000000000000';
  // The labels are functions: the dictionary is not loaded while this script
  // is evaluated, so they translate when the tab strip renders.
  const AVATAR_TABS = [
    { id: 'resident', label: function () { return t('profile.resident'); } },
    { id: 'web', label: function () { return t('profile.web'); } },
    { id: 'interests', label: function () { return t('profile.interests'); } },
    { id: 'places', label: function () { return t('profile.picks'); } },
    { id: 'classifieds', label: function () { return t('profile.classifieds'); } },
    { id: 'more', label: function () { return t('profile.more'); } },
    { id: 'notes', label: function () { return t('profile.notes'); } }
  ];
  const GROUP_TABS = [
    { id: 'group', label: function () { return t('groups.group'); } },
    { id: 'notices', label: function () { return t('groups.notices'); } }
  ];
  const CLIP_GLYPH = '<svg viewBox="0 0 24 24" width="14" height="14" aria-hidden="true"><path fill="currentColor" d="M16.5 6v11.5c0 2.21-1.79 4-4 4s-4-1.79-4-4V5a2.5 2.5 0 0 1 5 0v10.5c0 .55-.45 1-1 1s-1-.45-1-1V6H10v9.5a2.5 2.5 0 0 0 5 0V5c0-2.21-1.79-4-4-4S7 2.79 7 5v12.5c0 3.04 2.46 5.5 5.5 5.5s5.5-2.46 5.5-5.5V6h-1.5z"/></svg>';

  const NOTES_FEEDBACK_MS = 2800;
  const NOTES_SAVE_TIMEOUT_MS = 5000;

  let dialog = null;
  let imageDialog = null;
  let current = null;
  let notesSaveToken = 0;
  let notesFeedbackTimer = null;
  let notesTimeoutTimer = null;
  let groupRefreshTimer = null;
  let lastGroupViewKey = '';

  // Callers that need a form control ask for it: el<HTMLInputElement>('...').
  function el<T extends HTMLElement = HTMLElement>(id: string): T | null {
    return document.getElementById(id) as T | null;
  }

  // An about text, a charter, the description of a pick: plain text on the
  // grid, so every character is shown as it was written - an angle bracket
  // is an angle bracket - a line break stays one, and what reads as an
  // address is the same kind of link chat shows (BeeSlurl.bindLinks routes it).
  function profileTextHtml(text) {
    const raw = String(text || '').trim();
    return raw ? BeeSlurl.linkify(raw, BeeUtils.escapeHtml).replace(/\n/g, '<br>') : '';
  }

  // A profile is often opened from inside a profile - a partner, a group in
  // the list, a founder - and then the dialog is up already. Asked to open
  // again, an older WebView throws instead of doing nothing, and the profile
  // that was asked for would never be fetched.
  function showDialog() {
    if (typeof dialog.showModal === 'function' && !dialog.open) dialog.showModal();
  }

  function setLoading(loading) {
    const loadingEl = el('profile-loading');
    const contentEl = el('profile-content');
    if (loadingEl) loadingEl.hidden = !loading;
    if (contentEl) contentEl.hidden = loading;
  }

  function clearActions() {
    const actions = el('profile-actions');
    if (!actions) return;
    actions.innerHTML = '';
    actions.hidden = true;
  }

  function addAction(label, handler, options?) {
    const actions = el('profile-actions');
    if (!actions) return;
    actions.hidden = false;
    const btn = document.createElement('button');
    btn.type = 'button';
    btn.className = 'btn btn--secondary profile-dialog__action';
    if (options && options.primary) btn.classList.add('btn--primary');
    btn.textContent = label;
    btn.addEventListener('click', handler);
    if (options && options.disabled) {
      btn.disabled = true;
      if (options.title) btn.title = options.title;
    }
    actions.appendChild(btn);
  }

  function closeDialog() {
    current = null;
    BeeUtils.dismissDialog(dialog);
  }

  function teleportFromProfileDetail(loc) {
    if (!loc) return;
    if (!BeeState.gridOnline()) {
      BeeUtils.showToast(t('profile.notConnected'), 'warning');
      return;
    }
    if (typeof BeeMap !== 'undefined') {
      if (BeeMap.showLocation) BeeMap.showLocation(loc);
      if (BeeMap.beginMapTeleport) BeeMap.beginMapTeleport('requesting');
    }
    closeDialog();
    if (typeof BeeTransport.teleportTo !== 'function') return;
    BeeTransport.teleportTo(loc).then(function () {
      if (typeof BeeMap !== 'undefined' && BeeMap.beginMapTeleport) {
        BeeMap.beginMapTeleport('starting');
      }
    }).catch(function (err) {
      if (typeof BeeMap !== 'undefined' && BeeMap.resetTeleportButton) {
        BeeMap.resetTeleportButton();
      }
      BeeUtils.showToast(BeeUtils.errText(err) || t('teleport.failed'), 'error');
    });
  }

  function shortUuid(id) {
    const text = String(id || '');
    return text ? text.slice(0, 8) + '...' : '';
  }

  function profileTitleText(profile) {
    const clean = function (v) { const s = String(v || '').trim(); return BeeUtils.isUuid(s) ? '' : s; };
    const displayName = clean(profile.displayName);
    const userName = clean(profile.userName || profile.legacyName);
    const fallback = clean(profile.name);
    if (displayName && userName && displayName.toLowerCase() !== userName.toLowerCase()) {
      return displayName + ' (' + userName + ')';
    }
    if (displayName) return displayName;
    if (userName) return userName;
    if (fallback && fallback !== '?') return fallback;
    if (typeof BeeTransport.getCachedName === 'function') {
      const cached = BeeTransport.getCachedName(profile.avatarId);
      if (cached) return cached;
    }
    return shortUuid(profile.avatarId) || t('profile.resident');
  }

  // The account levels the profile cap reports, in words; '' for one not
  // listed here.
  function customerTypeLabel(key) {
    switch (key) {
      case 'secondlifetime_premium_plus': return t('profile.accountPremiumPlusLifetime');
      case 'secondlifetime_premium': return t('profile.accountPremiumLifetime');
      case 'lifetime': return t('profile.accountLifetime');
      case 'beta_lifetime': return t('profile.accountBetaLifetime');
      case 'plus_monthly':
      case 'premium_plus_monthly': return t('profile.accountPremiumPlusMonthly');
      case 'premium_monthly': return t('profile.accountPremiumMonthly');
      case 'annual': return t('profile.accountAnnual');
      case 'premium_annual': return t('profile.accountPremiumAnnual');
      case 'premium_plus_annual': return t('profile.accountPremiumPlusAnnual');
      default: return '';
    }
  }

  function formatCustomerTypeLabel(raw) {
    const key = String(raw || '').trim().toLowerCase();
    if (!key) return '';
    const known = customerTypeLabel(key);
    if (known) return known;
    return key.split(/[_\s]+/).filter(Boolean).map(function (word) {
      return word.charAt(0).toUpperCase() + word.slice(1).toLowerCase();
    }).join(' ');
  }

  // Online / offline / unknown for the resident shown: a friend's status is
  // their live presence from the buddy list, anyone else's is whatever the
  // profile reply was allowed to say (BeeProfiles.onlineStatus).
  function onlineStatusFor(profile) {
    const id = profile.avatarId;
    const isFriend = typeof BeeTransport.isBuddy === 'function' && BeeTransport.isBuddy(id);
    const friendOnline = isFriend && typeof BeeTransport.isAgentOnline === 'function' &&
      BeeTransport.isAgentOnline(id, profile) === true;
    return BeeProfiles.onlineStatus(profile, { isFriend: isFriend, friendOnline: friendOnline });
  }

  function onlineStatusLabel(status) {
    return status === 'online' ? t('common.online')
      : status === 'offline' ? t('common.offline')
        : t('common.unknown');
  }

  // Repaint the Status field of an open resident profile in place (a friend
  // coming or going while the dialog is up).
  function paintOnlineStatus(profile) {
    const node = dialog ? dialog.querySelector('[data-profile-status]') : null;
    if (!node || !profile) return;
    const status = onlineStatusFor(profile);
    node.className = 'profile-status profile-status--' + status;
    node.textContent = onlineStatusLabel(status);
  }

  function profileSubtitleText(profile) {
    const parts = [];
    if (!isSelfProfile(profile)) {
      const status = onlineStatusFor(profile);
      if (status !== 'unknown') parts.push(onlineStatusLabel(status));
    }
    const level = formatCustomerTypeLabel(profile.customerType);
    if (level) parts.push(t('profile.accountLevel', { level: level }));
    return parts.join(' \u00b7 ');
  }

  function formatGroupJoinFee(profile) {
    const fee = Number(profile && profile.membershipFee) || 0;
    if (fee > 0) return 'L$ ' + BeeI18n.formatNumber(fee);
    return t('groups.feeFree');
  }

  // "1,234 members": the form follows the count, the digits the UI language.
  function memberCountLabel(count) {
    const n = Number(count) || 0;
    return t('groups.memberCount', { count: n, number: BeeI18n.formatNumber(n) });
  }

  function enrollmentLabel(profile) {
    return profile.openEnrollment
      ? t('groups.openEnrollment')
      : t('groups.closedEnrollment');
  }

  function contentRatingLabel(profile) {
    return profile.maturePublish ? t('groups.mature') : t('groups.general');
  }

  function groupSubtitleHtml(profile) {
    const parts = [];
    if (profile.memberCount !== undefined && profile.memberCount !== null) {
      parts.push('<strong class="profile-subtitle__emphasis">' +
        BeeUtils.escapeHtml(memberCountLabel(profile.memberCount)) + '</strong>');
    }
    parts.push(BeeUtils.escapeHtml(enrollmentLabel(profile)));
    parts.push(BeeUtils.escapeHtml(contentRatingLabel(profile)));
    return parts.join(' \u00b7 ');
  }

  function updateGroupHeader(profile) {
    const titleEl = el('profile-title');
    const subtitleEl = el('profile-subtitle');
    if (titleEl) titleEl.textContent = profile.name || t('groups.group');
    if (subtitleEl) subtitleEl.innerHTML = groupSubtitleHtml(profile);
  }

  function formatAccountInfo(profile) {
    const parts = [t('profile.resident')];
    // The account caption (UDP `CharterMember` / cap `caption`) is already the
    // label text itself (e.g. "Charter Member", "Linden"), so show it verbatim
    // rather than forcing a hardcoded "Charter member" for any non-empty value.
    const caption = String(profile.caption || profile.charterMember || '').trim();
    if (caption && caption.toLowerCase() !== 'resident') parts.push(caption);
    return parts.join(' \u00b7 ');
  }

  function formatPaymentInfo(profile) {
    const flags = profile.flags || {};
    if (flags.transacted) return t('profile.paymentUsed');
    if (flags.identified) return t('profile.paymentOnFile');
    return t('profile.paymentNone');
  }

  function paymentInfoClass(profile) {
    const flags = profile.flags || {};
    if (flags.transacted) return ' profile-payment--active';
    if (flags.identified) return ' profile-payment--on-file';
    return ' profile-payment--none';
  }

  // The Key field: the uuid as a button that opens the two-entry copy menu
  // (see openKeyMenu) on a tap, a click or a right-click. `kind` is 'agent'
  // or 'group', which decides the URI the menu copies.
  function renderKeyMeta(id, kind) {
    return '<div class="profile-desc-meta profile-desc-meta--key">' +
      '<div class="profile-meta-item">' +
      '<span class="profile-meta-item__label">' + BeeUtils.escapeHtml(t('profile.key')) + '</span>' +
      '<span class="profile-meta-item__value">' +
      '<button type="button" class="profile-uuid profile-uuid--menu" data-key-menu="' + kind +
      '" data-key-id="' + BeeUtils.escapeHtml(id) + '" title="' +
      BeeUtils.escapeHtml(t('profile.keyMenuTitle')) + '" aria-haspopup="menu">' +
      BeeUtils.escapeHtml(id) + '</button></span></div></div>';
  }

  function renderResidentKeyMeta(profile) {
    return renderKeyMeta(profile.avatarId, 'agent');
  }

  // --- the Key field's menu: Copy UUID / Copy URI ---------------------------
  // It lives inside the dialog: a modal dialog makes everything outside it
  // inert, so the page-level context menu could not be clicked from here.
  let keyMenu = null;

  function hideKeyMenu() {
    if (keyMenu) keyMenu.hidden = true;
  }

  function ensureKeyMenu() {
    if (keyMenu) return keyMenu;
    if (!dialog) return null;
    keyMenu = document.createElement('menu');
    keyMenu.className = 'context-menu profile-key-menu';
    keyMenu.setAttribute('role', 'menu');
    keyMenu.hidden = true;
    dialog.appendChild(keyMenu);
    dialog.addEventListener('click', function (e) {
      if (!keyMenu.hidden && !keyMenu.contains(e.target as Node)) hideKeyMenu();
    });
    dialog.addEventListener('close', hideKeyMenu);
    dialog.addEventListener('scroll', hideKeyMenu, true);
    document.addEventListener('keydown', function (e) {
      if (e.key === 'Escape') hideKeyMenu();
    });
    return keyMenu;
  }

  function copyValue(text, what) {
    const done = function () { BeeUtils.showToast(t('common.copiedWhat', { what: what }), 'success'); };
    const failed = function () { BeeUtils.showToast(t('profile.copyFailed'), 'warning'); };
    const legacy = function () {
      try {
        const ta = document.createElement('textarea');
        ta.value = text;
        ta.setAttribute('readonly', '');
        ta.style.position = 'fixed';
        ta.style.opacity = '0';
        (dialog || document.body).appendChild(ta);
        ta.select();
        const ok = document.execCommand('copy');
        ta.remove();
        if (ok) done(); else failed();
      } catch (_e) { failed(); }
    };
    if (navigator.clipboard && navigator.clipboard.writeText) {
      navigator.clipboard.writeText(text).then(done).catch(legacy);
      return;
    }
    legacy();
  }

  // Open the menu for a Key button: Copy UUID, and Copy URI - the
  // secondlife:///app/agent/<id>/about (or app/group) form that chat and
  // notecards turn into a profile link. Anchored to the pointer, or to the
  // button itself for a keyboard activation.
  function openKeyMenu(btn, e) {
    const menu = ensureKeyMenu();
    if (!menu) return;
    const id = String(btn.getAttribute('data-key-id') || '').trim();
    if (!id) return;
    const kind = btn.getAttribute('data-key-menu') === 'group' ? 'group' : 'agent';
    const uri = 'secondlife:///app/' + kind + '/' + id + '/about';
    menu.innerHTML = '';
    [
      { label: t('common.copyUuid'), value: id, what: t('common.uuid') },
      { label: t('profile.copyUri'), value: uri, what: t('profile.uri') }
    ].forEach(function (item) {
      const entry = document.createElement('button');
      entry.type = 'button';
      entry.setAttribute('role', 'menuitem');
      entry.textContent = item.label;
      entry.addEventListener('click', function (ev) {
        ev.stopPropagation();
        hideKeyMenu();
        copyValue(item.value, item.what);
      });
      menu.appendChild(entry);
    });
    let x = e && e.clientX;
    let y = e && e.clientY;
    if (!x && !y) {
      const r = btn.getBoundingClientRect();
      x = r.left + 12;
      y = r.bottom;
    }
    menu.hidden = false;
    const rect = menu.getBoundingClientRect();
    menu.style.left = Math.max(0, Math.min(x, window.innerWidth - rect.width - 8)) + 'px';
    menu.style.top = Math.max(0, Math.min(y, window.innerHeight - rect.height - 8)) + 'px';
  }

  function bindKeyMenus(root) {
    if (!root) return;
    root.querySelectorAll('[data-key-menu]').forEach(function (btn) {
      const open = function (e) {
        e.preventDefault();
        // Stop the bubble: the dialog's own click-outside listener would
        // close what was just opened.
        e.stopPropagation();
        openKeyMenu(btn, e);
      };
      btn.addEventListener('click', open);
      btn.addEventListener('contextmenu', open);
    });
  }

  function renderResidentSideMeta(profile) {
    let html = '';
    // Somebody else's profile says whether they are online; one's own has
    // nothing to tell.
    if (!isSelfProfile(profile)) {
      const status = onlineStatusFor(profile);
      html += '<div class="profile-field"><span class="profile-field__label">' +
        BeeUtils.escapeHtml(t('profile.status')) + '</span>' +
        '<span class="profile-status profile-status--' + status + '" data-profile-status>' +
        BeeUtils.escapeHtml(onlineStatusLabel(status)) + '</span></div>';
    }
    const born = BeeProfiles.formatBornLabel(profile.bornOn, profile.hideAge);
    if (born) {
      html += '<div class="profile-field"><span class="profile-field__label">' +
        BeeUtils.escapeHtml(t('profile.born')) + '</span><span>' +
        BeeUtils.escapeHtml(born) + '</span></div>';
    }
    if (profile.partnerId && profile.partnerId !== ZERO_UUID) {
      const partnerLabel = profile.partnerName || viewProfileLabel();
      html += '<div class="profile-field"><span class="profile-field__label">' +
        BeeUtils.escapeHtml(t('profile.partner')) + '</span>' +
        '<span><button type="button" class="profile-link" data-avatar-id="' +
        BeeUtils.escapeHtml(profile.partnerId) + '">' + BeeUtils.escapeHtml(partnerLabel) +
        '</button></span></div>';
    }
    return html;
  }

  // What a partner or founder link says until the name resolves. The label
  // doubles as a name hint when the link is followed, so it must be told
  // apart from a real name (openAvatarFromLink).
  function viewProfileLabel() {
    return t('profile.viewProfile');
  }

  function findKnownAgent(agentId) {
    const id = BeeProfiles.normId(agentId);
    if (BeeProfiles.isZero(id)) return null;
    const buddies = BeeState.get().buddies || [];
    let i;
    for (i = 0; i < buddies.length; i++) {
      if (BeeProfiles.normId(buddies[i].id) === id) return buddies[i];
    }
    const radar = BeeState.get().radar || [];
    for (i = 0; i < radar.length; i++) {
      if (BeeProfiles.normId(radar[i].id) === id) return radar[i];
    }
    const sessions = BeeState.get().imSessions || {};
    const keys = Object.keys(sessions);
    for (i = 0; i < keys.length; i++) {
      const session = sessions[keys[i]];
      if (session && session.participant &&
          BeeProfiles.normId(session.participant.id) === id) {
        return session.participant;
      }
    }
    return null;
  }

  function applyNameHint(profile, hint) {
    if (!profile || !hint) return profile;
    // A hint that came from a buddy/radar object keeps the UUID in `name` until
    // GetDisplayNames resolves it. Never let a UUID slip into a name field
    const clean = function (v) { const s = String(v || '').trim(); return BeeUtils.isUuid(s) ? '' : s; };
    const hintName = clean(hint.name);
    profile.displayName = clean(hint.displayName) || clean(profile.displayName) || '';
    if (!profile.displayName && hintName) profile.displayName = hintName;
    profile.userName = clean(hint.userName || hint.legacyName) || clean(profile.userName) || '';
    if (!profile.userName && hintName && hintName.toLowerCase() !== profile.displayName.toLowerCase()) {
      profile.userName = hintName;
    }
    if (!profile.name) profile.name = hintName || profile.displayName || profile.userName || '';
    return profile;
  }

  function updateProfileHeader(profile) {
    const titleEl = el('profile-title');
    const subtitleEl = el('profile-subtitle');
    if (titleEl) titleEl.textContent = profileTitleText(profile);
    if (subtitleEl) subtitleEl.textContent = profileSubtitleText(profile);
  }

  function queueProfileNames(profile) {
    if (!profile || typeof BeeTransport.queueNameResolve !== 'function') return;
    const ids = [];
    if (profile.avatarId) ids.push(profile.avatarId);
    if (profile.partnerId && profile.partnerId !== ZERO_UUID) ids.push(profile.partnerId);
    if (ids.length) BeeTransport.queueNameResolve(ids);
  }

  function ensureProfileExtras(profile) {
    if (!profile || !profile.avatarId || typeof BeeProfiles.ensureAvatarExtras !== 'function') return;
    BeeProfiles.ensureAvatarExtras(profile.avatarId, profile);
  }

  function openImagePreview(imageId, label) {
    const id = BeeProfiles.normId(imageId);
    if (BeeProfiles.isZero(id) || !imageDialog) return;
    const img = el<HTMLImageElement>('profile-image-full');
    if (!img) return;
    img.alt = label || t('profile.image');
    img.src = BeeProfiles.textureImageUrl(id, 512);
    if (typeof imageDialog.showModal === 'function') imageDialog.showModal();
  }

  function renderAboutBlock(html, emptyText) {
    if (html === null) {
      return '<div class="profile-scroll profile-about profile-about--loading">' +
        BeeUtils.escapeHtml(t('profile.fetching')) + '</div>';
    }
    if (!html) {
      return '<div class="profile-scroll profile-about profile-about--empty">' +
        BeeUtils.escapeHtml(emptyText || t('profile.noText')) + '</div>';
    }
    return '<div class="profile-scroll profile-about" tabindex="0">' + html + '</div>';
  }

  function profileCapAboutReady(profile) {
    if (!profile || profile.source !== 'cap') return false;
    if (typeof BeeProfiles.needsCapProfileFetch === 'function') {
      return !BeeProfiles.needsCapProfileFetch(profile);
    }
    return String(profile.about || '').length > 0;
  }

  // How long a profile on screen waits for the whole About text before it
  // shows what it has. The request itself may take far longer to give up.
  const ABOUT_WAIT_MS = 5000;

  // The About text is still to come while the view on screen waits for the
  // cap that carries the whole of it (see finishAvatarProfile): until then
  // there is at most the short text the circuit sends, cut off in the middle.
  function profileAboutPending(profile) {
    return !!(current && current.type === 'avatar' && current.aboutPending) &&
      !profileCapAboutReady(profile);
  }

  function profileAboutForDisplay(profile) {
    if (!profile) return '';
    if (profileAboutPending(profile)) return null;
    return profile.about || '';
  }

  function renderGroupsList(groups, activeGroupId, showClearActive) {
    let html = '';
    if (showClearActive) {
      html += '<button type="button" class="profile-link profile-groups-list__clear" data-clear-active-group>' +
        BeeUtils.escapeHtml(t('groups.clearActive')) + '</button>';
    }
    if (!groups || !groups.length) {
      return html + '<p class="profile-section__empty">' +
        BeeUtils.escapeHtml(t('profile.noGroups')) + '</p>';
    }
    const activeId = BeeProfiles.normId(activeGroupId || '');
    html += '<div class="profile-groups-list">' + groups.map(function (g) {
      const hidden = g.listInProfile === false;
      const baseLabel = g.name || t('groups.group');
      const label = BeeUtils.escapeHtml(baseLabel);
      const isActive = activeId && BeeProfiles.normId(g.id) === activeId;
      const cls = 'profile-link profile-groups-list__item' +
        (isActive ? ' profile-groups-list__item--active' : '') +
        (hidden ? ' profile-groups-list__item--hidden' : '');
      return '<button type="button" class="' + cls + '" data-group-id="' +
        BeeUtils.escapeHtml(g.id) + '">' + label + '</button>';
    }).join('') + '</div>';
    return html;
  }

  function patchSelfGroupsSection(profile) {
    const section = document.querySelector('.profile-section--groups');
    if (!section || !profile || !isSelfProfile(profile)) return false;
    const h3 = section.querySelector('.profile-section__title');
    const titleHtml = h3 ? h3.outerHTML : '<h3 class="profile-section__title">' +
      BeeUtils.escapeHtml(t('profile.groups')) + '</h3>';
    section.innerHTML = titleHtml + renderGroupsList(
      typeof BeeProfiles.getProfileGroupsForDisplay === 'function'
        ? BeeProfiles.getProfileGroupsForDisplay(profile.avatarId, profile)
        : (profile.groups || []),
      BeeProfiles.getActiveGroupId(),
      true
    );
    // Only the groups section was rebuilt, so only its handlers are bound
    // again. Re-running bindAvatarContent on the whole pane stacked another
    // listener layer on every surviving node each time the membership list
    // arrived - a pick tap then fired N requests, the portrait opened N times.
    bindGroupLinks(section, profile);
    const clearActiveBtn = section.querySelector('[data-clear-active-group]');
    if (clearActiveBtn) {
      clearActiveBtn.addEventListener('click', function () {
        if (typeof BeeTransport.activateGroup !== 'function') return;
        BeeTransport.activateGroup(ZERO_UUID).then(function (result) {
          if (result && result.sent) {
            BeeUtils.showToast(t('groups.activeCleared'), 'success');
            highlightActiveGroupInList();
            return;
          }
          BeeUtils.showToast(t('groups.clearActiveFailed'), 'warning');
        });
      });
    }
    return true;
  }

  function highlightActiveGroupInList() {
    const activeId = typeof BeeProfiles.getActiveGroupId === 'function'
      ? BeeProfiles.normId(BeeProfiles.getActiveGroupId())
      : '';
    document.querySelectorAll<HTMLElement>('.profile-groups-list__item').forEach(function (btn) {
      const id = BeeProfiles.normId(btn.getAttribute('data-group-id') || '');
      btn.classList.toggle('profile-groups-list__item--active', !!(activeId && id === activeId));
    });
  }

  function renderSplitList(rows, emptyText, itemClass, layout) {
    if (!rows || !rows.length) {
      return '<p class="profile-section__empty">' +
        BeeUtils.escapeHtml(emptyText || t('common.none')) + '</p>';
    }
    const list = rows.map(function (row, index) {
      const label = BeeUtils.escapeHtml(row.name || row.title || t('profile.item'));
      return '<button type="button" class="profile-split__item ' + (itemClass || '') + '" data-item-index="' +
        index + '">' + label + '</button>';
    }).join('');
    const splitClass = layout === 'stack'
      ? 'profile-split profile-split--stack'
      : 'profile-split profile-split--row';
    return '<div class="' + splitClass + '">' +
      '<div class="profile-split__list">' + list + '</div>' +
      '<div class="profile-split__detail">' +
      '<p class="profile-section__empty">' + BeeUtils.escapeHtml(t('profile.selectItem')) +
      '</p></div></div>';
  }

  function isSelfProfile(profile) {
    const selfId = BeeProfiles.normId((BeeState.get().agent || {}).id);
    return !!(profile && profile.avatarId && BeeProfiles.normId(profile.avatarId) === selfId);
  }

  function profileDetailLocation(detail) {
    if (!detail) return null;
    let regionName = String(detail.regionName || detail.simName || '').trim();
    const parcel = String(detail.resolvedParcelName || detail.parcelName || '').trim();
    // If the region name just echoes the parcel name, it isn't a real sim name.
    if (parcel && regionName.toLowerCase() === parcel.toLowerCase()) regionName = '';
    if (detail.x !== undefined && detail.y !== undefined && detail.z !== undefined &&
        (detail.gridX || detail.gridY)) {
      return {
        regionName: regionName,
        gridX: detail.gridX,
        gridY: detail.gridY,
        globalX: detail.globalX,
        globalY: detail.globalY,
        x: detail.x,
        y: detail.y,
        z: detail.z
      };
    }
    // Picks and classifieds carry PosGlobal even when SimName is empty, so we
    // derive the location from the global coords instead. A missing name
    // shouldn't hide the location row or buttons.
    if (!detail.posGlobal) return null;
    const pos = detail.posGlobal;
    if (!pos || (!pos.x && !pos.y)) return null; // this pick has no location set
    const rw = 256;
    const grid = typeof BeeSlurl !== 'undefined' && BeeSlurl.globalToGrid
      ? BeeSlurl.globalToGrid(pos.x, pos.y)
      : null;
    return {
      regionName: regionName,
      gridX: grid ? grid.gridX : detail.gridX,
      gridY: grid ? grid.gridY : detail.gridY,
      globalX: grid ? grid.globalX : detail.globalX,
      globalY: grid ? grid.globalY : detail.globalY,
      x: Math.round(((pos.x % rw) + rw) % rw),
      y: Math.round(((pos.y % rw) + rw) % rw),
      z: Math.round(pos.z)
    };
  }

  function renderItemDetail(detail, kind) {
    const name = detail.name || t('profile.item');
    const descHtml = profileTextHtml(detail.description || '');
    let snap = '';
    if (detail.snapshotId && !BeeProfiles.isZero(detail.snapshotId)) {
      snap = '<button type="button" class="profile-detail__snapshot-btn" data-image-id="' +
        BeeUtils.escapeHtml(detail.snapshotId) + '"><img class="profile-detail__snapshot" src="' +
        BeeProfiles.textureImageUrl(detail.snapshotId, 256) + '" alt=""></button>';
    }
    let html = snap + '<h4 class="profile-split__title">' + BeeUtils.escapeHtml(name) + '</h4>';
    if (descHtml) {
      html += '<div class="profile-detail__desc">' + descHtml + '</div>';
    }
    const loc = profileDetailLocation(detail);
    if (loc) {
      // Format: "Parcel name (x, y, z) - Region name", with each part shown only when known.
      const coords = loc.x + ', ' + loc.y + ', ' + loc.z;
      const parcelName = detail.resolvedParcelName || detail.parcelName || '';
      let locText = (parcelName ? parcelName + ' ' : '') + '(' + coords + ')';
      if (loc.regionName) locText += ' - ' + loc.regionName;
      html += '<div class="profile-field"><span class="profile-field__label">' +
        BeeUtils.escapeHtml(t('profile.location')) + '</span><span>' +
        BeeUtils.escapeHtml(locText) + '</span></div>';
    }
    if (kind === 'classified' && detail.priceForListing) {
      html += '<div class="profile-field"><span class="profile-field__label">' +
        BeeUtils.escapeHtml(t('profile.listingPrice')) + '</span><span>L$ ' +
        BeeUtils.escapeHtml(BeeI18n.formatNumber(detail.priceForListing)) + '</span></div>';
    }
    if (loc) {
      html += '<div class="profile-detail__actions">' +
        '<button type="button" class="btn btn--secondary profile-detail__action" data-detail-action="map">' +
        BeeUtils.escapeHtml(t('profile.showOnMap')) + '</button>' +
        '<button type="button" class="btn btn--primary profile-detail__action" data-detail-action="teleport">' +
        BeeUtils.escapeHtml(t('profile.teleport')) + '</button>' +
        '</div>';
    }
    return html;
  }

  function bindDetailActions(detailEl, detail) {
    if (!detailEl || !detail) return;
    const loc = profileDetailLocation(detail);
    if (!loc) return;
    detailEl.querySelectorAll('[data-detail-action]').forEach(function (btn) {
      btn.addEventListener('click', function () {
        const action = btn.getAttribute('data-detail-action');
        if (action === 'map') {
          if (typeof BeeMap !== 'undefined' && BeeMap.showLocation) {
            BeeMap.showLocation(loc);
          }
          return;
        }
        if (action === 'teleport') {
          teleportFromProfileDetail(loc);
        }
      });
    });
  }

  function bindDetailSnapshot(detailEl) {
    if (!detailEl) return;
    detailEl.querySelectorAll('[data-image-id]').forEach(function (btn) {
      btn.addEventListener('click', function () {
        openImagePreview(btn.getAttribute('data-image-id'), t('profile.image'));
      });
    });
  }

  function paintItemDetail(detailEl, detail, kind) {
    if (!detailEl || !detail) return;
    detailEl.innerHTML = renderItemDetail(detail, kind);
    bindDetailSnapshot(detailEl);
    bindDetailActions(detailEl, detail);
    BeeSlurl.bindLinks(detailEl); // links in the pick / classified description
  }

  // Resolved parcel info (region + parcel name), keyed by parcel id and cached
  // for the session so re-opening a pick is instant and we never re-ask the sim.
  const parcelInfoCache = new Map();

  function applyResolvedParcel(detailEl, item, kind, rowId, info) {
    if (!current || current.type !== 'avatar') return;
    const selId = kind === 'pick' ? current.selectedPickId : current.selectedClassifiedId;
    if (selId !== rowId) return;
    paintItemDetail(detailEl, Object.assign({}, item, {
      simName: info.simName || item.simName,
      regionName: info.simName || item.regionName,
      resolvedParcelName: info.name || item.resolvedParcelName || ''
    }), kind);
  }

  // A pick or classified carries a parcelId but often an empty SimName, so the
  // location line shows only coordinates. Fill the region name in from the parcel
  // info and repaint (cached after the first lookup). This is best-effort; the
  // pick's own PosGlobal stays the teleport target.
  function enrichItemLocation(detailEl, item, kind, rowId) {
    if (!item || !item.parcelId || item.simName || item.regionName) return;
    if (BeeProfiles.isZero && BeeProfiles.isZero(item.parcelId)) return;
    const key = BeeProfiles.normId(item.parcelId);
    const cached = parcelInfoCache.get(key);
    if (cached) { applyResolvedParcel(detailEl, item, kind, rowId, cached); return; }
    if (typeof BeeTransport.fetchParcelInfo !== 'function') return;
    BeeTransport.fetchParcelInfo(item.parcelId).then(function (info) {
      if (!info || (!info.simName && !info.name)) return;
      parcelInfoCache.set(key, info);
      applyResolvedParcel(detailEl, item, kind, rowId, info);
    }).catch(function () {});
  }

  function findDetailPane(tabId) {
    const content = el('profile-content');
    if (!content) return null;
    const panel = content.querySelector('[data-profile-panel="' + tabId + '"] .profile-split__detail');
    return panel || null;
  }

  function profileWebUrl(profile) {
    if (typeof BeeProfiles.resolveWebProfileUrl === 'function') {
      return BeeProfiles.resolveWebProfileUrl(profile);
    }
    return String(profile && profile.profileUrl || '').trim();
  }

  function avatarTabsFor(profile) {
    return AVATAR_TABS.filter(function (tab) {
      if (tab.id === 'web') return !!profileWebUrl(profile);
      if (tab.id === 'more') return !!(profile.flAbout || (profile.flImageId && profile.flImageId !== ZERO_UUID));
      return true;
    });
  }

  function renderResidentTab(profile) {
    const aboutText = profileAboutForDisplay(profile);
    const aboutHtml = aboutText === null ? null : profileTextHtml(aboutText);
    const paymentText = formatPaymentInfo(profile);
    return '<div class="profile-pane profile-pane--resident">' +
      '<div class="profile-resident__columns">' +
      '<div class="profile-resident__side">' +
      '<button type="button" class="profile-avatar-btn" id="profile-avatar-btn" title="' +
        BeeUtils.escapeHtml(t('profile.viewLarger')) + '" aria-label="' +
        BeeUtils.escapeHtml(t('profile.viewLargerImage')) + '">' +
      '<span id="profile-avatar-slot" class="profile-avatar-btn__slot"></span></button>' +
      '<div class="profile-field"><span class="profile-field__label">' +
        BeeUtils.escapeHtml(t('profile.account')) + '</span><span>' +
        BeeUtils.escapeHtml(formatAccountInfo(profile)) + '</span></div>' +
      '<div class="profile-field profile-field--payment"><span class="profile-field__label">' +
        BeeUtils.escapeHtml(t('profile.payment')) + '</span>' +
      '<span class="profile-payment' + paymentInfoClass(profile) + '">' +
        BeeUtils.escapeHtml(paymentText) + '</span></div>' +
      renderResidentSideMeta(profile) +
      '</div>' +
      '<div class="profile-resident__about">' +
      renderResidentKeyMeta(profile) +
      renderAboutBlock(aboutHtml, t('profile.noText')) +
      '</div></div>' +
      '<section class="profile-section profile-section--groups">' +
      '<h3 class="profile-section__title">' + BeeUtils.escapeHtml(t('profile.groups')) + '</h3>' +
      renderGroupsList(
        typeof BeeProfiles.getProfileGroupsForDisplay === 'function'
          ? BeeProfiles.getProfileGroupsForDisplay(profile.avatarId, profile)
          : (profile.groups || []),
        isSelfProfile(profile) ? BeeProfiles.getActiveGroupId() : '',
        isSelfProfile(profile)
      ) +
      '</section></div>';
  }

  function renderInterestTags(labels) {
    if (!labels || !labels.length) {
      return '<p class="profile-section__empty">' + BeeUtils.escapeHtml(t('profile.noneSelected')) + '</p>';
    }
    // A label is a keyed line from the core (BeeI18n.fromCore takes both
    // that and a plain string).
    return '<ul class="profile-interests__tags">' + labels.map(function (label) {
      return '<li class="profile-interests__tag">' + BeeUtils.escapeHtml(BeeI18n.fromCore(label)) + '</li>';
    }).join('') + '</ul>';
  }

  function renderInterestText(label, text) {
    const value = String(text || '').trim();
    if (!value) return '';
    return '<div class="profile-field profile-field--interests">' +
      '<span class="profile-field__label">' + BeeUtils.escapeHtml(label) + '</span>' +
      '<p class="profile-interests__text">' + BeeUtils.escapeHtml(value) + '</p></div>';
  }

  function renderInterestsTab(profile) {
    if (!profile.interestsLoaded && !profile.interests) {
      if (typeof BeeState !== 'undefined' && !BeeState.gridOnline()) {
        return '<div class="profile-pane profile-pane--interests">' +
          '<p class="profile-section__empty">' +
          BeeUtils.escapeHtml(t('profile.interestsOffline')) + '</p></div>';
      }
      return '<div class="profile-pane profile-pane--interests">' +
        '<p class="profile-section__empty">' + BeeUtils.escapeHtml(t('common.loading')) + '</p></div>';
    }
    const row = typeof BeeProfiles.formatAvatarInterests === 'function'
      ? BeeProfiles.formatAvatarInterests(profile.interests)
      : { hasContent: false, wantTo: [], skills: [], wantToText: '', skillsText: '', languagesText: '' };
    if (!row.hasContent) {
      return '<div class="profile-pane profile-pane--interests">' +
        '<p class="profile-section__empty">' + BeeUtils.escapeHtml(t('profile.noInterests')) + '</p></div>';
    }
    return '<div class="profile-pane profile-pane--interests">' +
      '<section class="profile-section profile-section--interests">' +
      '<h3 class="profile-section__title">' + BeeUtils.escapeHtml(t('profile.wantTo')) + '</h3>' +
      renderInterestTags(row.wantTo) +
      renderInterestText(t('profile.more'), row.wantToText) +
      '</section>' +
      '<section class="profile-section profile-section--interests">' +
      '<h3 class="profile-section__title">' + BeeUtils.escapeHtml(t('profile.skills')) + '</h3>' +
      renderInterestTags(row.skills) +
      renderInterestText(t('profile.more'), row.skillsText) +
      '</section>' +
      (row.languagesText
        ? '<section class="profile-section profile-section--interests">' +
          '<h3 class="profile-section__title">' + BeeUtils.escapeHtml(t('profile.languages')) + '</h3>' +
          '<p class="profile-interests__text">' + BeeUtils.escapeHtml(row.languagesText) + '</p>' +
          '</section>'
        : '') +
      '</div>';
  }

  function renderWebTab(profile) {
    const url = profileWebUrl(profile);
    if (!url) {
      return '<div class="profile-pane"><p class="profile-section__empty">' +
        BeeUtils.escapeHtml(t('profile.noWebUrl')) + '</p></div>';
    }
    const safeUrl = BeeUtils.escapeHtml(url);
    const urlLabel = BeeUtils.escapeHtml(t('profile.profileUrl'));
    // The URL is whatever the resident typed into their profile. Only a web
    // address is a link, and it opens through the same external-link
    // confirmation as a link in chat (bindLinks picks up .chat-link).
    if (!/^https?:\/\//i.test(url)) {
      return '<div class="profile-pane"><div class="profile-field">' +
        '<span class="profile-field__label">' + urlLabel + '</span>' +
        '<span class="profile-field__value">' + safeUrl + '</span></div></div>';
    }
    return '<div class="profile-pane"><div class="profile-field">' +
      '<span class="profile-field__label">' + urlLabel + '</span>' +
      '<a class="profile-inline-link chat-link chat-link--external" href="#" data-url="' + safeUrl +
      '" data-trusted="0">' + safeUrl + '</a></div></div>';
  }

  function renderPlacesTab(profile) {
    return '<div class="profile-pane">' +
      renderSplitList(profile.picks || [], t('profile.noPicks'), 'profile-pick', 'row') + '</div>';
  }

  function renderClassifiedsTab(profile) {
    return '<div class="profile-pane">' +
      renderSplitList(profile.classifieds || [], t('profile.noClassifieds'), 'profile-classified', 'stack') +
      '</div>';
  }

  function renderMoreTab(profile) {
    const flAboutHtml = profileTextHtml(profile.flAbout || '');
    const hasFlImage = profile.flImageId && profile.flImageId !== ZERO_UUID;
    return '<div class="profile-pane profile-pane--more">' +
      (hasFlImage
        ? '<button type="button" class="profile-fl-image-btn" id="profile-fl-image-btn" title="' +
          BeeUtils.escapeHtml(t('profile.viewLarger')) + '">' +
          '<img class="profile-fl-image-btn__img" id="profile-fl-image-preview" alt="' +
          BeeUtils.escapeHtml(t('profile.image')) + '"></button>'
        : '') +
      renderAboutBlock(flAboutHtml, t('profile.noExtendedText')) +
      '</div>';
  }

  function renderNotesTab(profile) {
    // Only allow editing and saving once the notes have actually been fetched
    // (AvatarNotesReply sets a string, even an empty one). Saving before that
    // reply arrives would overwrite the real notes with a blank field - data loss.
    const loaded = typeof profile.notes === 'string';
    const notes = String(profile.notes || '');
    const placeholder = loaded
      ? t('profile.notesPlaceholder')
      : t('profile.notesLoading');
    return '<div class="profile-pane profile-pane--notes">' +
      '<p class="profile-notes-hint">' +
      BeeUtils.escapeHtml(t('profile.notesHint')) + '</p>' +
      // Whose notes these are. The draft-preserving rebuild in renderAvatar
      // reads this back: text typed about one resident must never be carried
      // into another resident's field, where a Save would file it against them.
      '<textarea id="profile-notes-input" class="profile-notes-input" rows="10" maxlength="65530" ' +
        'data-avatar-id="' + BeeUtils.escapeHtml(String(profile.avatarId || '')) + '" ' +
        (loaded ? '' : 'readonly ') +
        'placeholder="' + BeeUtils.escapeHtml(placeholder) + '">' +
        BeeUtils.escapeHtml(notes) + '</textarea>' +
      '<div class="profile-notes-actions">' +
      '<button type="button" class="btn btn--primary" id="profile-notes-save"' +
        (loaded ? '' : ' disabled') + '>' + BeeUtils.escapeHtml(t('profile.notesSave')) + '</button>' +
      '</div>' +
      '<div id="profile-notes-status" class="profile-notes-status" role="status" aria-live="polite"></div>' +
      '</div>';
  }

  function renderAvatarTabs(profile) {
    const tabs = avatarTabsFor(profile);
    const activeTab = current && current.tab && tabs.some(function (t) { return t.id === current.tab; })
      ? current.tab
      : tabs[0].id;
    if (current) current.tab = activeTab;

    const nav = tabs.map(function (tab) {
      const active = tab.id === activeTab ? ' profile-tab--active' : '';
      return '<button type="button" class="profile-tab' + active + '" data-profile-tab="' +
        tab.id + '">' + BeeUtils.escapeHtml(tab.label()) + '</button>';
    }).join('');

    const panes = {
      resident: renderResidentTab(profile),
      web: renderWebTab(profile),
      interests: renderInterestsTab(profile),
      places: renderPlacesTab(profile),
      classifieds: renderClassifiedsTab(profile),
      more: renderMoreTab(profile),
      notes: renderNotesTab(profile)
    };

    const body = tabs.map(function (tab) {
      const active = tab.id === activeTab ? ' profile-tab-panel--active' : '';
      return '<div class="profile-tab-panel' + active + '" data-profile-panel="' + tab.id + '">' +
        panes[tab.id] + '</div>';
    }).join('');

    return '<nav class="profile-tabs" aria-label="' + BeeUtils.escapeHtml(t('profile.sections')) + '">' +
      nav + '</nav>' +
      '<div class="profile-tab-panels">' + body + '</div>';
  }

  // The tab strip both profiles share: a click swaps the active button and
  // panel, remembers the choice on `current` (so a rebuild keeps it), and
  // tells the caller which tab opened - the group profile fetches its notices
  // on demand that way.
  function bindProfileTabs(root, onSwitch?) {
    root.querySelectorAll('.profile-tab').forEach(function (tabBtn) {
      tabBtn.addEventListener('click', function () {
        const tabId = tabBtn.getAttribute('data-profile-tab');
        if (!tabId || !current) return;
        current.tab = tabId;
        root.querySelectorAll('.profile-tab').forEach(function (node) {
          node.classList.toggle('profile-tab--active', node.getAttribute('data-profile-tab') === tabId);
        });
        root.querySelectorAll('.profile-tab-panel').forEach(function (panel) {
          panel.classList.toggle('profile-tab-panel--active',
            panel.getAttribute('data-profile-panel') === tabId);
        });
        if (typeof onSwitch === 'function') onSwitch(tabId);
      });
    });
  }

  function bindSplitList(container, rows, kind, profile) {
    if (!container || !rows || !rows.length || !profile) return;
    const split = container.querySelector('.profile-split');
    if (!split) return;
    const detail = split.querySelector('.profile-split__detail');

    // `refetch` is a user's tap on the row; a rebuild of the pane (which
    // happens for every profile reply that lands) repaints from the cache and
    // asks the sim only for what it does not have yet.
    function showRow(row, refetch?) {
      if (!detail || !row || !row.id) return;
      const cached = kind === 'pick'
        ? BeeProfiles.getPickDetail(row.id)
        : BeeProfiles.getClassifiedDetail(row.id);
      if (cached) {
        paintItemDetail(detail, cached, kind);
        enrichItemLocation(detail, cached, kind, row.id);
        if (!refetch) return;
      } else {
        detail.innerHTML = '<p class="profile-section__empty">' + BeeUtils.escapeHtml(t('common.loading')) + '</p>';
      }
      const task = kind === 'pick'
        ? BeeProfiles.fetchPickInfo(profile.avatarId, row.id)
        : BeeProfiles.fetchClassifiedInfo(row.id);
      task.then(function (loaded) {
        if (!current || current.type !== 'avatar') return;
        const selectedId = kind === 'pick' ? current.selectedPickId : current.selectedClassifiedId;
        if (selectedId !== row.id) return;
        paintItemDetail(detail, loaded, kind);
        enrichItemLocation(detail, loaded, kind, row.id);
      }).catch(function () {
        if (!detail || cached) return;
        detail.innerHTML = '<h4 class="profile-split__title">' + BeeUtils.escapeHtml(row.name || t('profile.item')) + '</h4>' +
          '<p class="profile-section__empty">' + BeeUtils.escapeHtml(t('profile.detailLoadFailed')) + '</p>';
      });
    }

    split.querySelectorAll('[data-item-index]').forEach(function (btn) {
      btn.addEventListener('click', function () {
        split.querySelectorAll('[data-item-index]').forEach(function (node) {
          node.classList.remove('profile-split__item--active');
        });
        btn.classList.add('profile-split__item--active');
        const index = Number(btn.getAttribute('data-item-index'));
        const row = rows[index];
        if (!row) return;
        if (kind === 'pick') current.selectedPickId = row.id;
        else current.selectedClassifiedId = row.id;
        showRow(row, true);
      });
    });

    const selectedId = kind === 'pick' ? current.selectedPickId : current.selectedClassifiedId;
    let restored = false;
    if (selectedId) {
      split.querySelectorAll('[data-item-index]').forEach(function (btn) {
        const index = Number(btn.getAttribute('data-item-index'));
        const row = rows[index];
        if (!row || row.id !== selectedId) return;
        btn.classList.add('profile-split__item--active');
        showRow(row);
        restored = true;
      });
    }
    if (!restored && rows.length) {
      // The first row opens by default; a real click would count as the
      // user asking for a fresh copy, so select it without one.
      const first = split.querySelector('[data-item-index]');
      if (first) {
        first.classList.add('profile-split__item--active');
        if (kind === 'pick') current.selectedPickId = rows[0].id;
        else current.selectedClassifiedId = rows[0].id;
        showRow(rows[0]);
      }
    }
  }

  function bindNotesSave(profile, root) {
    const notesInput = root.querySelector('#profile-notes-input');
    const notesSave = root.querySelector('#profile-notes-save');
    if (!notesInput || !notesSave || !profile.avatarId) return;

    // Mark the field the moment it is actually typed in, so renderAvatar knows not
    // to replace unsaved text with the server's copy. Inferring this by comparing
    // the two cannot work: they also differ while the notes are still in flight,
    // which made an untouched empty field look like an edit and blanked the notes
    // as they arrived.
    //
    // Bound once per element, not per render: renderAvatar carries this same node
    // across its rebuilds, so an unguarded listener would stack up on it.
    const notesEl = notesInput as HTMLTextAreaElement;
    if (notesEl.dataset.dirtyBound !== '1') {
      notesEl.dataset.dirtyBound = '1';
      notesEl.addEventListener('input', function () { notesEl.dataset.dirty = '1'; });
    }

    // The timers of a save belong to the pane, not to one build of it: a
    // save started after a rebuild ends what the one before left running.
    function clearNotesTimers() {
      clearTimeout(notesFeedbackTimer);
      clearTimeout(notesTimeoutTimer);
      notesFeedbackTimer = null;
      notesTimeoutTimer = null;
    }

    function paintNotesStatus(status, message, kind) {
      if (!status) return;
      status.textContent = message || '';
      status.className = 'profile-notes-status' +
        (kind ? ' profile-notes-status--' + kind : '');
    }

    // Where a save stands: what the status line says, and whether Save can
    // be pressed. The pane is rebuilt on every reply about the resident - the
    // one a save itself causes included - and the button and the line with
    // it, so both are looked up when they are written; and the container is
    // used again for the next profile, so only while it shows this resident.
    function showNotesSave(message, kind, busy) {
      const input = root.querySelector('#profile-notes-input');
      if (!input || input.dataset.avatarId !== String(profile.avatarId)) return;
      paintNotesStatus(root.querySelector('#profile-notes-status'), message, kind);
      const save = root.querySelector('#profile-notes-save');
      // Notes that have not been read stay closed to a save.
      if (save) save.disabled = busy || input.readOnly;
    }

    function releaseNotesSave(message, kind) {
      showNotesSave(message, kind, true);
      notesFeedbackTimer = setTimeout(function () {
        notesFeedbackTimer = null;
        showNotesSave('', '', false);
      }, NOTES_FEEDBACK_MS);
    }

    notesSave.addEventListener('click', function () {
      if (notesSave.disabled) return;
      // Never file notes against a resident the field does not belong to. The
      // pane is rebuilt on every async reply, so this asserts that what is on
      // screen is still about the person this handler was bound for.
      if (notesInput.dataset.avatarId !== String(profile.avatarId || '')) {
        paintNotesStatus(root.querySelector('#profile-notes-status'), t('profile.notesWrongResident'), 'error');
        return;
      }
      const text = notesInput.value || '';
      if (typeof BeeTransport.saveAvatarNotes !== 'function') return;
      const token = ++notesSaveToken;
      clearNotesTimers();
      showNotesSave(t('profile.saving'), 'pending', true);
      notesTimeoutTimer = setTimeout(function () {
        notesTimeoutTimer = null;
        releaseNotesSave(t('profile.notesTimedOut'), 'error');
      }, NOTES_SAVE_TIMEOUT_MS);
      BeeTransport.saveAvatarNotes(profile.avatarId, text).then(function (result) {
        if (token !== notesSaveToken) return;
        clearNotesTimers();
        if (result && result.sent) {
          // Only the notes: where the rest of the profile came from is not
          // this save's to say, and a later reply goes by it to know which
          // fields to leave alone.
          BeeProfiles.mergeAvatarProfile(profile.avatarId, { notes: text });
          // Saved, so there is no longer a draft to protect from the rebuilds.
          delete (notesInput as HTMLTextAreaElement).dataset.dirty;
          releaseNotesSave(t('profile.notesSaved'), 'success');
          return;
        }
        releaseNotesSave(t('profile.notesSaveFailed'), 'error');
      }).catch(function (err) {
        if (token !== notesSaveToken) return;
        clearNotesTimers();
        releaseNotesSave(BeeUtils.errText(err) || t('profile.notesSaveFailed'), 'error');
      });
    });
  }

  function bindAvatarContent(profile, root) {
    if (!root) return;

    const title = profileTitleText(profile);
    BeeAvatarThumb.mountIn(root.querySelector('#profile-avatar-slot'), profile.avatarId, {
      label: title,
      className: 'profile-avatar-btn__thumb avatar-thumb--profile',
      resolveImage: !(profile.imageId && !BeeProfiles.isZero(profile.imageId))
    });

    const avatarBtn = root.querySelector('#profile-avatar-btn');
    if (avatarBtn) {
      avatarBtn.addEventListener('click', function () {
        const imageId = profile.imageId || BeeProfiles.getImageId(profile.avatarId);
        openImagePreview(imageId, title);
      });
    }

    bindKeyMenus(root);

    const flBtn = root.querySelector('#profile-fl-image-btn');
    if (flBtn && profile.flImageId && profile.flImageId !== ZERO_UUID) {
      const preview = root.querySelector('#profile-fl-image-preview');
      if (preview) preview.src = BeeProfiles.textureImageUrl(profile.flImageId, 256);
      flBtn.addEventListener('click', function () {
        openImagePreview(profile.flImageId, t('profile.imageOf', { name: title }));
      });
    }

    root.querySelectorAll('[data-avatar-id]').forEach(function (btn) {
      btn.addEventListener('click', function () {
        openAvatarFromLink(btn, profile);
      });
    });
    bindGroupLinks(root, profile);
    const clearActiveBtn = root.querySelector('[data-clear-active-group]');
    if (clearActiveBtn && isSelfProfile(profile)) {
      clearActiveBtn.addEventListener('click', function () {
        if (typeof BeeTransport.activateGroup !== 'function') return;
        BeeTransport.activateGroup(ZERO_UUID).then(function (result) {
          if (result && result.sent) {
            BeeUtils.showToast(t('groups.activeCleared'), 'success');
            highlightActiveGroupInList();
            return;
          }
          BeeUtils.showToast(t('groups.clearActiveFailed'), 'warning');
        });
      });
    }
    bindNotesSave(profile, root);
    bindProfileTabs(root);

    bindSplitList(root.querySelector('[data-profile-panel="places"]'), profile.picks || [], 'pick', profile);
    bindSplitList(root.querySelector('[data-profile-panel="classifieds"]'), profile.classifieds || [], 'classified', profile);
    // Links in the about texts and the Web tab (see profileTextHtml).
    BeeSlurl.bindLinks(root);
  }

  function renderAvatarActions(profile) {
    clearActions();
    const agentId = profile.avatarId;
    if (!agentId || agentId === ZERO_UUID) return;
    const isSelf = isSelfProfile(profile);
    const isFriend = typeof BeeTransport.isBuddy === 'function' && BeeTransport.isBuddy(agentId);
    const tpOnline = typeof BeeTransport.isAgentOnline === 'function'
      ? BeeTransport.isAgentOnline(agentId, profile)
      : true;
    const tpDisabled = { disabled: true, title: t('profile.residentOffline') };

    addAction(t('profile.im'), function () {
      closeDialog();
      BeeIm.startImWith({
        id: agentId,
        name: profile.displayName || profile.userName || profile.name || t('profile.resident'),
        displayName: profile.displayName || '',
        userName: profile.userName || ''
      });
    }, { primary: true });

    if (!isSelf) {
      addAction(t('profile.pay'), function () {
        const payDialog = el<HTMLDialogElement>('pay-dialog');
        const nameEl = el('pay-target-name');
        if (!payDialog) return;
        if (nameEl) nameEl.textContent = t('profile.payTo', { name: profileTitleText(profile) });
        // A fresh form: the last payment's amount must not be pre-filled for
        // a different recipient.
        const amountEl = el<HTMLInputElement>('pay-amount');
        const noteEl = el<HTMLInputElement>('pay-note');
        if (amountEl) amountEl.value = '';
        if (noteEl) noteEl.value = '';
        payDialog.dataset.targetId = agentId;
        if (typeof payDialog.showModal === 'function') payDialog.showModal();
      });
      addAction(t('profile.offerTeleport'), function () {
        BeeTeleportUI.offerTo(agentId, profile.displayName || profile.userName || profile.name, profile);
      }, tpOnline ? undefined : tpDisabled);
      addAction(t('profile.requestTeleport'), function () {
        BeeTeleportUI.requestFrom(agentId, profile.displayName || profile.userName || profile.name, profile);
      }, tpOnline ? undefined : tpDisabled);
      const invitable = groupsICanInviteTo();
      if (invitable.length) {
        addAction(t('groups.inviteToGroup'), function () {
          openGroupInviteDialog(agentId, profileTitleText(profile), invitable);
        });
      }
      addAction(isFriend ? t('profile.removeFriend') : t('profile.addFriend'), async function () {
        const name = profileTitleText(profile) || t('profile.thisResident');
        if (isFriend) {
          const ok = await BeeUtils.confirm({
            title: t('profile.removeFriendTitle'),
            message: t('profile.removeFriendMessage', { name: name }),
            confirmLabel: t('common.remove'),
            danger: true
          });
          if (!ok) return;
          BeeTransport.removeFriendship(agentId).then(function (result) {
            if (result && result.sent) {
              BeeUtils.showToast(t('profile.friendRemoved'), 'success');
              renderAvatarActions(enrichAvatarProfile(Object.assign({}, profile)));
            } else if (result && result.notFriend) {
              BeeUtils.showToast(t('profile.notOnFriendsList'), 'warning');
              renderAvatarActions(enrichAvatarProfile(Object.assign({}, profile)));
            } else {
              BeeUtils.showToast(t('profile.removeFriendFailed'), 'warning');
            }
          }).catch(function () {
            BeeUtils.showToast(t('profile.removeFriendFailed'), 'warning');
          });
          return;
        }
        const ok = await BeeUtils.confirm({
          title: t('profile.offerFriendshipTitle'),
          message: t('profile.offerFriendshipMessage', { name: name }),
          confirmLabel: t('profile.sendOffer')
        });
        if (!ok) return;
        BeeTransport.offerFriendship(agentId).then(function (result) {
          if (result && result.sent) {
            BeeUtils.showToast(t('profile.friendshipOfferSent'), 'success');
          } else if (result && result.alreadyFriend) {
            BeeUtils.showToast(t('profile.alreadyFriends'), 'warning');
          } else {
            BeeUtils.showToast(t('profile.friendshipOfferFailed'), 'warning');
          }
        }).catch(function () {
          BeeUtils.showToast(t('profile.friendshipOfferFailed'), 'warning');
        });
      });

      const blockedNow = typeof BeeBuddies !== 'undefined' && BeeBuddies.isBlocked
        ? BeeBuddies.isBlocked(agentId)
        : false;
      addAction(blockedNow ? t('profile.unblock') : t('profile.block'), async function () {
        const name = profileTitleText(profile) || t('profile.thisResident');
        if (blockedNow) {
          await BeeBuddies.unblock(agentId, name);
          renderAvatarActions(enrichAvatarProfile(Object.assign({}, profile)));
          return;
        }
        const ok = await BeeUtils.confirm({
          title: t('profile.blockTitle'),
          message: t('profile.blockMessage', { name: name }),
          confirmLabel: t('profile.block'),
          danger: true
        });
        if (!ok) return;
        await BeeBuddies.block(agentId, name);
        renderAvatarActions(enrichAvatarProfile(Object.assign({}, profile)));
      });

      addAction(t('profile.reportAbuse'), function () {
        openReportAbuse(agentId, profileTitleText(profile) || t('profile.thisResident'));
      });
    }
  }

  // --- abuse report ---------------------------------------------------------

  let abuseCategories = null; // fetched once from the core

  async function loadAbuseCategories() {
    if (abuseCategories) return abuseCategories;
    const res = await BeeBridge.invoke('sl_abuse_categories');
    abuseCategories = (res && res.categories) || [];
    return abuseCategories;
  }

  function openReportAbuse(agentId, name) {
    const d = document.getElementById('report-abuse-dialog') as HTMLDialogElement | null;
    const form = document.getElementById('report-abuse-form') as HTMLFormElement | null;
    const target = document.getElementById('report-abuse-target');
    const select = document.getElementById('report-abuse-category') as HTMLSelectElement | null;
    const summary = document.getElementById('report-abuse-summary') as HTMLInputElement | null;
    const details = document.getElementById('report-abuse-details') as HTMLTextAreaElement | null;
    const cancel = document.getElementById('report-abuse-cancel');
    const submit = document.getElementById('report-abuse-submit') as HTMLButtonElement | null;
    if (!d || !form || !select || !summary || !details || typeof d.showModal !== 'function') return;

    if (target) target.textContent = t('profile.reporting', { name: name });
    summary.value = '';
    details.value = '';
    if (submit) submit.disabled = false;

    let done = false;
    function teardown() {
      if (done) return;
      done = true;
      form.removeEventListener('submit', onSubmit);
      if (cancel) cancel.removeEventListener('click', onCancel);
      BeeUtils.dismissDialog(d);
    }
    function onCancel() { teardown(); }
    async function onSubmit(e) {
      e.preventDefault();
      const category = parseInt(select.value, 10);
      if (!category) {
        BeeUtils.showToast(t('profile.abuseCategoryRequired'), 'warning');
        return;
      }
      if (!summary.value.trim()) {
        BeeUtils.showToast(t('profile.abuseSummaryRequired'), 'warning');
        summary.focus();
        return;
      }
      if (submit) submit.disabled = true;
      try {
        await BeeBridge.invoke('sl_report_abuse', {
          abuserId: agentId,
          abuserName: name,
          category: category,
          summary: summary.value.trim(),
          details: details.value.trim()
        });
        teardown();
        BeeUtils.showToast(t('profile.abuseSent'), 'success');
      } catch (err) {
        if (submit) submit.disabled = false;
        BeeUtils.showToast(BeeUtils.errText(err) || t('profile.abuseSendFailed'), 'error');
      }
    }

    loadAbuseCategories().then(function (cats) {
      select.innerHTML = '';
      const placeholder = document.createElement('option');
      placeholder.value = '0';
      placeholder.textContent = t('profile.abuseSelectCategory');
      select.appendChild(placeholder);
      cats.forEach(function (c) {
        const opt = document.createElement('option');
        opt.value = String(c.value);
        // The core names the categories; a labelKey beside the label, when
        // it sends one, puts them in the UI language.
        opt.textContent = BeeI18n.field(c, 'label');
        select.appendChild(opt);
      });
      select.value = '0';
      form.addEventListener('submit', onSubmit);
      if (cancel) cancel.addEventListener('click', onCancel);
      d.addEventListener('cancel', function onDialogCancel(e) {
        e.preventDefault();
        d.removeEventListener('cancel', onDialogCancel);
        teardown();
      });
      d.showModal();
    }).catch(function () {
      BeeUtils.showToast(t('profile.abuseFormUnavailable'), 'error');
    });
  }

  // Groups where we hold GP_MEMBER_INVITE (bit 1). Powers is a 64-bit mask
  // serialized as a string, so compare through BigInt - a plain & would
  // truncate to 32 bits.
  function groupsICanInviteTo() {
    const GP_MEMBER_INVITE = 2n;
    const groups = (typeof BeeProfiles.getAgentGroups === 'function')
      ? BeeProfiles.getAgentGroups() : [];
    return groups.filter(function (g) {
      if (!g || !g.id) return false;
      try {
        return (BigInt(g.powers || 0) & GP_MEMBER_INVITE) !== 0n;
      } catch (_e) {
        return false;
      }
    }).sort(function (a, b) {
      return String(a.name || '').toLowerCase().localeCompare(String(b.name || '').toLowerCase());
    });
  }

  let groupInviteBound = false;

  function openGroupInviteDialog(agentId, displayName, groups) {
    const dlg = el<HTMLDialogElement>('group-invite-dialog');
    const select = el<HTMLSelectElement>('group-invite-select');
    const target = el('group-invite-target');
    if (!dlg || !select) return;
    if (!groupInviteBound) {
      groupInviteBound = true;
      const cancel = el<HTMLButtonElement>('group-invite-cancel');
      if (cancel) cancel.addEventListener('click', function () { BeeUtils.dismissDialog(dlg); });
      const form = el<HTMLFormElement>('group-invite-form');
      if (form) {
        // One invitation per submit: a double tap used to send two.
        let inviting = false;
        form.addEventListener('submit', function (e) {
          e.preventDefault();
          if (inviting) return;
          const groupId = select.value;
          const inviteeId = dlg.dataset.inviteeId;
          if (!groupId || !inviteeId) return;
          inviting = true;
          const submit = form.querySelector<HTMLButtonElement>('button[type="submit"]');
          if (submit) submit.disabled = true;
          const release = function () {
            inviting = false;
            if (submit) submit.disabled = false;
          };
          BeeBridge.invoke('sl_group_invite', { groupId: groupId, inviteeIds: [inviteeId], roleId: null })
            .then(function () {
              release();
              BeeUtils.showToast(t('groups.inviteSent'), 'success');
              BeeUtils.dismissDialog(dlg);
            })
            .catch(function (err) {
              release();
              BeeUtils.showToast(t('groups.inviteFailed', { error: BeeUtils.errText(err) || String(err) }), 'warning');
            });
        });
      }
    }
    select.innerHTML = '';
    groups.forEach(function (g) {
      const opt = document.createElement('option');
      opt.value = g.id;
      opt.textContent = g.name || g.id;
      select.appendChild(opt);
    });
    if (target) {
      target.textContent = t('groups.inviteTarget', { name: displayName || t('profile.thisResident') });
    }
    dlg.dataset.inviteeId = agentId;
    if (typeof dlg.showModal === 'function') dlg.showModal();
  }

  function profileShowsAsMember(profile) {
    if (!profile || !profile.groupId) return false;
    if (typeof BeeProfiles.isAgentInGroup === 'function' &&
        BeeProfiles.isAgentInGroup(profile.groupId)) {
      return true;
    }
    return !!(current && current.type === 'group' &&
      BeeProfiles.normId(current.id) === BeeProfiles.normId(profile.groupId) &&
      current.isMemberHint);
  }

  function enrichGroupProfile(profile) {
    if (!profile) return profile;
    const next = Object.assign({}, profile);
    next.isMember = profileShowsAsMember(next);
    if (!next.isMember) next.memberTitle = '';
    next.isActive = typeof BeeProfiles.isActiveGroup === 'function' && BeeProfiles.isActiveGroup(next.groupId);
    // getGroupTitles returns { titles, complete } or null - never a bare array.
    // Handing that straight to .find() used to crash group profiles with
    // "Cannot read properties of null (reading 'find')".
    const gt = typeof BeeProfiles.getGroupTitles === 'function'
      ? BeeProfiles.getGroupTitles(next.groupId)
      : null;
    next.titles = gt && Array.isArray(gt.titles) ? gt.titles : (Array.isArray(gt) ? gt : []);
    const selectedTitle = next.titles.find(function (row) { return row.selected; });
    next.selectedTitleRoleId = selectedTitle ? selectedTitle.roleId : '';
    if (selectedTitle && selectedTitle.title) next.memberTitle = selectedTitle.title;
    if (current && current.nameHint) {
      const hintName = String(current.nameHint.name || '').trim();
      if (hintName && !next.name) next.name = hintName;
    }
    if (next.founderId && next.founderId !== ZERO_UUID) {
      if (typeof BeeTransport.getCachedNameInfo === 'function') {
        const info = BeeTransport.getCachedNameInfo(next.founderId);
        if (info) next.founderName = info.displayName || info.label || '';
      }
      if (!next.founderName && typeof BeeTransport.getCachedName === 'function') {
        next.founderName = BeeTransport.getCachedName(next.founderId) || '';
      }
    }
    return next;
  }

  function queueGroupNames(profile) {
    if (!profile || typeof BeeTransport.queueNameResolve !== 'function') return;
    if (profile.founderId && profile.founderId !== ZERO_UUID) {
      BeeTransport.queueNameResolve([profile.founderId]);
    }
  }

  function renderGroupKeyMeta(profile) {
    return renderKeyMeta(profile.groupId, 'group');
  }

  function renderGroupFounderField(profile) {
    if (!profile.founderId || profile.founderId === ZERO_UUID) return '';
    const label = profile.founderName || viewProfileLabel();
    return '<div class="profile-field"><span class="profile-field__label">' +
      BeeUtils.escapeHtml(t('groups.founder')) + '</span>' +
      '<span><button type="button" class="profile-link" data-avatar-id="' +
      BeeUtils.escapeHtml(profile.founderId) + '">' + BeeUtils.escapeHtml(label) + '</button></span></div>';
  }

  function renderGroupTitleSection(profile) {
    if (!profile.isMember) return '';
    const titles = profile.titles || [];
    const settled = typeof BeeProfiles.isGroupTitlesFetchSettled === 'function' &&
      BeeProfiles.isGroupTitlesFetchSettled(profile.groupId);
    const wrap = function (body) {
      return '<section class="profile-section profile-section--title">' +
        '<h3 class="profile-section__title">' + BeeUtils.escapeHtml(t('groups.activeTitle')) + '</h3>' +
        '<p class="profile-group-title-hint">' +
        BeeUtils.escapeHtml(t('groups.activeTitleHint')) + '</p>' +
        body + '</section>';
    };
    // No titles yet - just show the current one (or a loading/empty note), no picker.
    if (!titles.length) {
      const fallback = String(profile.memberTitle || '').trim();
      if (settled && fallback) {
        return wrap('<div class="profile-field"><span>' + BeeUtils.escapeHtml(fallback) + '</span></div>');
      }
      return wrap('<p class="profile-section__empty">' +
        BeeUtils.escapeHtml(settled
          ? t('groups.noTitles')
          : t('groups.loadingTitles')) + '</p>');
    }
    const selectedId = profile.selectedTitleRoleId || '';
    const options = titles.map(function (row) {
      const selected = row.roleId === selectedId ? ' selected' : '';
      // A group's default/Everyone title can be blank, so show a placeholder to
      // keep it selectable rather than an empty, invisible option.
      const label = row.title && row.title.trim() ? row.title : t('groups.noTitle');
      return '<option value="' + BeeUtils.escapeHtml(row.roleId) + '"' + selected + '>' +
        BeeUtils.escapeHtml(label) + '</option>';
    }).join('');
    const disabled = titles.length <= 1 ? ' disabled' : '';
    // Title dropdown plus Save, with the current title preselected.
    return wrap(
      '<div class="profile-group-title-row">' +
      '<select id="profile-group-title-select" class="profile-group-title-select"' + disabled + '>' +
      options + '</select>' +
      '<button type="button" class="btn btn--primary" id="profile-group-title-save"' + disabled + '>' +
      BeeUtils.escapeHtml(t('common.save')) + '</button>' +
      '</div>' +
      '<div id="profile-group-title-status" class="profile-notes-status" role="status" aria-live="polite"></div>'
    );
  }

  function renderGroupSideMeta(profile) {
    let html = '<div class="profile-field"><span class="profile-field__label">' +
      BeeUtils.escapeHtml(t('groups.joinFee')) + '</span><span>' +
      BeeUtils.escapeHtml(formatGroupJoinFee(profile)) + '</span></div>';
    if (profile.money !== undefined && profile.money !== null) {
      html += '<div class="profile-field"><span class="profile-field__label">' +
        BeeUtils.escapeHtml(t('groups.treasury')) + '</span><span>L$ ' +
        BeeUtils.escapeHtml(BeeI18n.formatNumber(profile.money)) + '</span></div>';
    }
    if (profile.rolesCount !== undefined && profile.rolesCount !== null) {
      // The reply's count leaves out the implicit Everyone role.
      html += '<div class="profile-field"><span class="profile-field__label">' +
        BeeUtils.escapeHtml(t('groups.roles')) + '</span><span>' +
        BeeUtils.escapeHtml(String(Number(profile.rolesCount) + 1)) + '</span></div>';
    }
    if (profile.showInList !== undefined) {
      html += '<div class="profile-field"><span class="profile-field__label">' +
        BeeUtils.escapeHtml(t('common.search')) + '</span><span>' +
        BeeUtils.escapeHtml(profile.showInList
          ? t('groups.visibleInSearch')
          : t('groups.hiddenFromSearch')) + '</span></div>';
    }
    return html;
  }

  function renderGroupTab(profile) {
    const charterHtml = profileTextHtml(profile.charter || '');
    return '<div class="profile-pane profile-pane--group">' +
      '<div class="profile-resident__columns">' +
      '<div class="profile-resident__side profile-group__side">' +
      '<button type="button" class="profile-avatar-btn profile-group-insignia-btn" id="profile-group-insignia-btn" ' +
        'title="' + BeeUtils.escapeHtml(t('profile.viewLarger')) + '" aria-label="' +
        BeeUtils.escapeHtml(t('groups.viewLargerInsignia')) + '">' +
      '<span id="profile-group-insignia-slot" class="profile-avatar-btn__slot"></span></button>' +
      '<div class="profile-field"><span class="profile-field__label">' +
        BeeUtils.escapeHtml(t('groups.enrollment')) + '</span><span>' +
        BeeUtils.escapeHtml(enrollmentLabel(profile)) + '</span></div>' +
      '<div class="profile-field"><span class="profile-field__label">' +
        BeeUtils.escapeHtml(t('groups.content')) + '</span><span>' +
        BeeUtils.escapeHtml(contentRatingLabel(profile)) + '</span></div>' +
      renderGroupSideMeta(profile) +
      renderGroupFounderField(profile) +
      '</div>' +
      '<div class="profile-resident__about profile-group__about">' +
      renderGroupKeyMeta(profile) +
      renderAboutBlock(charterHtml, t('groups.noCharter')) +
      // The active-title picker sits under the description in the right column;
      // the Activate control lives in the actions bar (renderGroupActions).
      renderGroupTitleSection(profile) +
      '</div></div>' +
      '</div>';
  }

  // --- group notices (the group profile's Notices tab) ---

  function formatNoticeDate(ts) {
    const n = Number(ts) || 0;
    if (!n) return '';
    const d = new Date(n);
    if (Number.isNaN(d.getTime())) return '';
    return d.toLocaleDateString(BeeI18n.dateLocale(), { year: 'numeric', month: 'short', day: 'numeric' });
  }

  function noSubjectLabel() {
    return t('groups.noSubject');
  }

  function renderNoticeRow(notice) {
    const id = BeeProfiles.normId(notice.id);
    const active = !!(current && current.selectedNoticeId === id);
    const meta = [notice.fromName, formatNoticeDate(notice.timestamp)].filter(Boolean).join(' · ');
    return '<button type="button" class="group-notices__item' + (active ? ' group-notices__item--active' : '') +
      '" data-notice-id="' + BeeUtils.escapeHtml(id) + '">' +
      '<span class="group-notices__subject">' + BeeUtils.escapeHtml(notice.subject || noSubjectLabel()) + '</span>' +
      (notice.hasAttachment
        ? '<span class="group-notices__clip" title="' + BeeUtils.escapeHtml(t('groups.hasAttachment')) + '">' +
          CLIP_GLYPH + '</span>'
        : '<span></span>') +
      '<span class="group-notices__meta">' + BeeUtils.escapeHtml(meta) + '</span>' +
      '</button>';
  }

  function renderGroupNoticesPane(profile) {
    if (!profileShowsAsMember(profile)) {
      return '<div class="profile-pane profile-pane--notices">' +
        '<p class="profile-section__empty">' +
        BeeUtils.escapeHtml(t('groups.noticesMembersOnly')) + '</p></div>';
    }
    const cache = typeof BeeProfiles.getGroupNotices === 'function'
      ? BeeProfiles.getGroupNotices(profile.groupId) : null;
    const offline = typeof BeeState !== 'undefined' && !BeeState.gridOnline();
    let list;
    if (!cache) {
      list = '<p class="profile-section__empty">' +
        BeeUtils.escapeHtml(offline ? noticesOfflineLabel() : t('groups.loadingNotices')) + '</p>';
    } else if (!cache.notices.length) {
      list = '<p class="profile-section__empty">' + BeeUtils.escapeHtml(t('groups.noNotices')) + '</p>';
    } else {
      list = '<div class="group-notices__list">' + cache.notices.map(renderNoticeRow).join('') + '</div>';
    }
    const count = cache ? cache.notices.length : 0;
    const countLabel = cache
      ? t('groups.noticeCount', { count: count })
      : '';
    return '<div class="profile-pane profile-pane--notices">' +
      '<div class="group-notices__head">' +
      '<span>' + BeeUtils.escapeHtml(countLabel) + '</span>' +
      '<button type="button" class="profile-link" data-notices-refresh' + (offline ? ' disabled' : '') +
        '>' + BeeUtils.escapeHtml(t('common.refresh')) + '</button>' +
      '</div>' +
      list +
      '<div class="group-notices__detail" data-notice-detail hidden></div>' +
      '</div>';
  }

  function renderGroupTabs(profile) {
    const activeTab = current && current.tab === 'notices' ? 'notices' : 'group';
    if (current) current.tab = activeTab;
    const nav = GROUP_TABS.map(function (tab) {
      const active = tab.id === activeTab ? ' profile-tab--active' : '';
      return '<button type="button" class="profile-tab' + active + '" data-profile-tab="' +
        tab.id + '">' + BeeUtils.escapeHtml(tab.label()) + '</button>';
    }).join('');
    // patchGroupTitles looks for .profile-main-panel, so the Group tab keeps
    // that wrapper (the CSS zeroes its padding inside a tab panel).
    return '<nav class="profile-tabs" aria-label="' + BeeUtils.escapeHtml(t('groups.sections')) + '">' +
      nav + '</nav>' +
      '<div class="profile-tab-panels">' +
      '<div class="profile-tab-panel' + (activeTab === 'group' ? ' profile-tab-panel--active' : '') +
        '" data-profile-panel="group"><div class="profile-main-panel">' + renderGroupTab(profile) + '</div></div>' +
      '<div class="profile-tab-panel' + (activeTab === 'notices' ? ' profile-tab-panel--active' : '') +
        '" data-profile-panel="notices">' + renderGroupNoticesPane(profile) + '</div>' +
      '</div>';
  }

  function noticesPane() {
    const content = el('profile-content');
    return content ? content.querySelector<HTMLElement>('[data-profile-panel="notices"]') : null;
  }

  function currentGroupProfile() {
    if (!current || current.type !== 'group') return null;
    const cached = BeeProfiles.getGroupProfile(current.id);
    return enrichGroupProfile(Object.assign({}, cached || { groupId: current.id }));
  }

  // Ask for the list once per opened group; Refresh asks again explicitly and
  // drops the cached rows first so the pane shows exactly what comes back.
  function ensureGroupNotices(profile, force?) {
    if (!current || current.type !== 'group' || !profile || !profile.groupId) return;
    if (!profileShowsAsMember(profile)) return;
    if (typeof BeeProfiles.fetchGroupNotices !== 'function') return;
    if (typeof BeeState !== 'undefined' && !BeeState.gridOnline()) return;
    const groupId = BeeProfiles.normId(profile.groupId);
    if (!force && current.noticesRequested === groupId) return;
    current.noticesRequested = groupId;
    if (force) current.selectedNoticeId = '';
    BeeProfiles.fetchGroupNotices(groupId, { force: !!force }).catch(function () {});
    if (force) patchGroupNotices();
  }

  function noticeDetailBox(pane): HTMLElement | null {
    return pane ? (pane.querySelector('[data-notice-detail]') as HTMLElement | null) : null;
  }

  function showNoticeMessage(pane, text) {
    const box = noticeDetailBox(pane);
    if (!box) return;
    box.hidden = false;
    box.innerHTML = '';
    const p = document.createElement('p');
    p.className = 'profile-section__empty';
    p.textContent = text;
    box.appendChild(p);
  }

  function noticesOfflineLabel() {
    return t('groups.noticesOffline');
  }

  // The answer the cache keeps for a notice attachment is a fixed token
  // ('kept' / 'discarded'); this puts it into words.
  function attachmentChoiceLabel(response) {
    if (response === 'kept') return t('groups.kept');
    if (response === 'discarded') return t('groups.discarded');
    return String(response || '');
  }

  function paintNoticeDetail(pane, detail, profile) {
    const box = noticeDetailBox(pane);
    if (!box || !detail) return;
    box.hidden = false;
    box.innerHTML = '';

    const heading = document.createElement('h4');
    heading.className = 'group-notices__detail-subject';
    heading.textContent = detail.subject || noSubjectLabel();
    box.appendChild(heading);

    // The IM carrying the notice has no date; the list row does.
    const cache = profile && typeof BeeProfiles.getGroupNotices === 'function'
      ? BeeProfiles.getGroupNotices(profile.groupId) : null;
    const row = cache ? cache.notices.find(function (n) {
      return BeeProfiles.normId(n.id) === BeeProfiles.normId(detail.noticeId);
    }) : null;
    const from = detail.fromName || (row && row.fromName) || '';
    const meta = document.createElement('p');
    meta.className = 'group-notices__detail-meta';
    meta.textContent = [from ? t('groups.noticeFrom', { name: from }) : '',
      row ? formatNoticeDate(row.timestamp) : ''].filter(Boolean).join(' · ');
    box.appendChild(meta);

    const body = document.createElement('p');
    body.className = 'group-notices__body';
    if (detail.text) BeeSlurl.appendLinkified(body, detail.text, { breaks: true });
    else body.textContent = t('groups.noMessage');
    box.appendChild(body);
    BeeSlurl.bindLinks(body);

    if (!detail.attachment) return;
    const att = document.createElement('p');
    att.className = 'group-notice__attachment';
    att.innerHTML = th('groups.noticeAttachment', { item: detail.attachment.itemName || t('groups.noticeItem') });
    box.appendChild(att);

    if (detail.attachmentResponse) {
      const done = document.createElement('p');
      done.className = 'script-dialog__response';
      done.textContent = t('groups.noticeChoice', { choice: attachmentChoiceLabel(detail.attachmentResponse) });
      box.appendChild(done);
      return;
    }
    const actions = document.createElement('div');
    actions.className = 'group-notices__actions';
    const keep = document.createElement('button');
    keep.type = 'button';
    keep.className = 'btn btn--primary btn--sm';
    keep.textContent = t('groups.keep');
    const discard = document.createElement('button');
    discard.type = 'button';
    discard.className = 'btn btn--secondary btn--sm';
    discard.textContent = t('groups.discard');
    // Same reply as the Events card: dialog 33/34 to the group, under the
    // notice's id as the transaction.
    const respond = function (accept) {
      keep.disabled = true;
      discard.disabled = true;
      BeeBridge.invoke('sl_inventory_offer_respond', {
        fromId: detail.attachment.fromId,
        transactionId: detail.attachment.transactionId,
        accept: accept,
        fromTask: false,
        kind: 'group-notice'
      }).then(function () {
        // The cache keeps the token, not the words (attachmentChoiceLabel).
        BeeProfiles.markGroupNoticeAttachment(detail.noticeId, accept ? 'kept' : 'discarded');
        BeeUtils.showToast(accept
          ? t('groups.attachmentKept')
          : t('groups.attachmentDiscarded'), 'success');
      }).catch(function () {
        keep.disabled = false;
        discard.disabled = false;
        BeeUtils.showToast(t('groups.attachmentAnswerFailed'), 'warning');
      });
    };
    keep.addEventListener('click', function () { respond(true); });
    discard.addEventListener('click', function () { respond(false); });
    actions.appendChild(keep);
    actions.appendChild(discard);
    box.appendChild(actions);
  }

  function selectNotice(noticeId, profile) {
    const id = BeeProfiles.normId(noticeId);
    if (!id || !current || current.type !== 'group') return;
    current.selectedNoticeId = id;
    const pane = noticesPane();
    if (!pane) return;
    pane.querySelectorAll<HTMLElement>('[data-notice-id]').forEach(function (btn) {
      btn.classList.toggle('group-notices__item--active', btn.getAttribute('data-notice-id') === id);
    });
    const detail = BeeProfiles.getGroupNoticeDetail(id);
    if (detail) {
      paintNoticeDetail(pane, detail, profile);
      return;
    }
    if (typeof BeeState !== 'undefined' && !BeeState.gridOnline()) {
      showNoticeMessage(pane, noticesOfflineLabel());
      return;
    }
    showNoticeMessage(pane, t('groups.loadingNotice'));
    // The reply repaints through the group-notice-detail change; only the
    // timeout needs handling here.
    BeeProfiles.fetchGroupNotice(id).then(function (got) {
      if (!got && current && current.type === 'group' && current.selectedNoticeId === id) {
        showNoticeMessage(noticesPane(), serverNoAnswerLabel());
      }
    }).catch(function () {});
  }

  function bindGroupNotices(root, profile) {
    const pane = root ? (root.querySelector('[data-profile-panel="notices"]') as HTMLElement | null) : null;
    if (!pane) return;
    const refresh = pane.querySelector('[data-notices-refresh]');
    if (refresh) {
      refresh.addEventListener('click', function () { ensureGroupNotices(profile, true); });
    }
    pane.querySelectorAll('[data-notice-id]').forEach(function (btn: HTMLElement) {
      btn.addEventListener('click', function () { selectNotice(btn.getAttribute('data-notice-id'), profile); });
    });
    // A rebuild (titles arriving, say) keeps the notice that was open.
    if (current && current.selectedNoticeId) {
      const detail = BeeProfiles.getGroupNoticeDetail(current.selectedNoticeId);
      if (detail) paintNoticeDetail(pane, detail, profile);
    }
  }

  // Repaint only the Notices pane - a list reply must not rebuild the Group
  // tab (and lose the title picker's state) with it.
  function patchGroupNotices() {
    const pane = noticesPane();
    const profile = currentGroupProfile();
    if (!pane || !profile) return false;
    const wrap = document.createElement('div');
    wrap.innerHTML = renderGroupNoticesPane(profile);
    pane.innerHTML = '';
    while (wrap.firstChild) pane.appendChild(wrap.firstChild);
    bindGroupNotices(el('profile-content'), profile);
    return true;
  }

  // The group server answered neither the notice read nor the join / leave.
  function serverNoAnswerLabel() {
    return t('groups.serverNoAnswer');
  }

  function bindGroupContent(profile, root) {
    if (!root) return;
    const title = profile.name || t('groups.group');
    const insigniaId = profile.insigniaId || BeeProfiles.getGroupInsigniaId(profile.groupId);
    BeeAvatarThumb.mountIn(root.querySelector('#profile-group-insignia-slot'), profile.groupId, {
      kind: 'group',
      label: title,
      imageId: insigniaId,
      className: 'profile-avatar-btn__thumb avatar-thumb--profile',
      resolveImage: true
    });
    const insigniaBtn = root.querySelector('#profile-group-insignia-btn');
    if (insigniaBtn) {
      insigniaBtn.addEventListener('click', function () {
        const imageId = profile.insigniaId || BeeProfiles.getGroupInsigniaId(profile.groupId);
        if (imageId && !BeeProfiles.isZero(imageId)) {
          openImagePreview(imageId, t('groups.insigniaOf', { name: title }));
        }
      });
    }
    root.querySelectorAll('[data-avatar-id]').forEach(function (btn) {
      btn.addEventListener('click', function () {
        openAvatarFromLink(btn, profile);
      });
    });
    bindKeyMenus(root);
    bindGroupTitleSave(profile, root);
    bindProfileTabs(root, function (tabId) {
      if (tabId === 'notices') ensureGroupNotices(profile);
    });
    bindGroupNotices(root, profile);
    // Links in the charter (see profileTextHtml).
    BeeSlurl.bindLinks(root);
    if (current && current.tab === 'notices') ensureGroupNotices(profile);
  }

  function bindGroupTitleSave(profile, root) {
    const select = root.querySelector('#profile-group-title-select');
    const saveBtn = root.querySelector('#profile-group-title-save');
    const statusEl = root.querySelector('#profile-group-title-status');
    if (!select || !saveBtn || !profile.isMember || !profile.groupId) return;

    const savedRoleId = profile.selectedTitleRoleId || '';
    const titles = profile.titles || [];

    function setStatus(message, kind) {
      if (!statusEl) return;
      statusEl.textContent = message || '';
      statusEl.className = 'profile-notes-status' +
        (kind ? ' profile-notes-status--' + kind : '');
    }

    function updateSaveState() {
      if (titles.length <= 1) {
        saveBtn.disabled = true;
        return;
      }
      saveBtn.disabled = select.value === savedRoleId;
    }

    select.addEventListener('change', updateSaveState);
    updateSaveState();

    saveBtn.addEventListener('click', function () {
      if (saveBtn.disabled) return;
      if (typeof BeeProfiles.isAgentInGroup === 'function' &&
          !BeeProfiles.isAgentInGroup(profile.groupId)) {
        setStatus(t('groups.notMember'), 'error');
        return;
      }
      const roleId = select.value;
      if (!roleId) return;
      saveBtn.disabled = true;
      setStatus(t('profile.saving'), 'pending');
      const save = typeof BeeTransport.saveGroupTitle === 'function'
        ? BeeTransport.saveGroupTitle(profile.groupId, roleId)
        : Promise.resolve({ sent: false });
      save.then(function (result) {
        if (!current || current.type !== 'group' || current.id !== profile.groupId) return;
        if (result && result.sent) {
          setStatus(t('groups.titleSaved'), 'success');
          const cached = BeeProfiles.getGroupProfile(profile.groupId);
          renderGroup(enrichGroupProfile(Object.assign({}, cached || profile)));
          return;
        }
        setStatus(t('groups.titleSaveFailed'), 'error');
        updateSaveState();
      }).catch(function (err) {
        setStatus(BeeUtils.errText(err) || t('groups.titleSaveFailed'), 'error');
        updateSaveState();
      });
    });
  }

  function renderGroupActions(profile) {
    clearActions();
    const groupId = profile.groupId;
    const groupName = profile.name || t('groups.thisGroup');
    if (!groupId || groupId === ZERO_UUID) return;
    if (profile.isMember) {
      addAction(t('groups.openChat'), function () {
        closeDialog();
        BeeIm.openGroupChat(groupId, profile.name || '');
      }, { primary: true });
      if (profile.isActive) {
        addAction(t('groups.activeGroup'), function () {}, {
          disabled: true,
          title: t('groups.isActiveGroup')
        });
      } else {
        addAction(t('groups.activate'), function () {
          if (typeof BeeTransport.activateGroup !== 'function') return;
          BeeTransport.activateGroup(groupId).then(function (result) {
            if (result && result.sent) {
              BeeUtils.showToast(t('groups.activeUpdated'), 'success');
              renderGroup(enrichGroupProfile(Object.assign({}, profile, { isActive: true })));
              return;
            }
            BeeUtils.showToast(t('groups.activateFailed'), 'warning');
          }).catch(function () {
            // The command itself failed (e.g. not connected).
            BeeUtils.showToast(t('groups.activateFailed'), 'warning');
          });
        });
      }
      addAction(t('groups.leaveGroup'), async function () {
        const ok = await BeeUtils.confirm({
          title: t('groups.leaveTitle'),
          message: t('groups.leaveMessage', { name: groupName }),
          confirmLabel: t('groups.leaveConfirm'),
          danger: true
        });
        if (!ok) return;
        BeeTransport.leaveGroup(groupId).then(function (result) {
          if (result && result.success) {
            BeeUtils.showToast(t('groups.left', { name: groupName }), 'success');
            const next = enrichGroupProfile(Object.assign({}, profile, { isMember: false }));
            renderGroup(next);
            return;
          }
          BeeUtils.showToast(result && result.timedOut
            ? serverNoAnswerLabel()
            : t('groups.leaveFailed'), 'warning');
        }).catch(function () {
          BeeUtils.showToast(t('groups.leaveFailed'), 'warning');
        });
      }, { danger: true });
      return;
    }
    if (profile.openEnrollment) {
      const fee = Number(profile.membershipFee) || 0;
      const label = fee > 0
        ? t('groups.joinWithFee', { fee: BeeI18n.formatNumber(fee) })
        : t('groups.join');
      addAction(label, async function () {
        const feeMsg = fee > 0
          ? t('groups.joinMessageFee', { name: groupName, fee: BeeI18n.formatNumber(fee) })
          : t('groups.joinMessage', { name: groupName });
        const ok = await BeeUtils.confirm({
          title: t('groups.joinTitle'),
          message: feeMsg,
          confirmLabel: t('groups.join')
        });
        if (!ok) return;
        // Being a member already never reaches the wire: short-circuit locally.
        if (typeof BeeProfiles.isAgentInGroup === 'function' && BeeProfiles.isAgentInGroup(groupId)) {
          BeeUtils.showToast(t('groups.alreadyMember'), 'warning');
          renderGroup(enrichGroupProfile(Object.assign({}, profile, { isMember: true })));
          return;
        }
        BeeTransport.joinGroup(groupId).then(function (result) {
          if (result && result.success) {
            BeeUtils.showToast(t('groups.joined', { name: groupName }), 'success');
            const next = enrichGroupProfile(Object.assign({}, profile, { isMember: true }));
            renderGroup(next);
            return;
          }
          BeeUtils.showToast(result && result.timedOut
            ? serverNoAnswerLabel()
            : t('groups.joinFailed'), 'warning');
        }).catch(function () {
          BeeUtils.showToast(t('groups.joinFailed'), 'warning');
        });
      });
    }
  }

  function bindGroupLinks(root, profile) {
    if (!root) return;
    const fromSelf = profile && profile.avatarId && isSelfProfile(profile);
    root.querySelectorAll('[data-group-id]').forEach(function (btn) {
      btn.addEventListener('click', function () {
        const groupId = btn.getAttribute('data-group-id');
        const opts: { group?: { name: string }; isMember?: boolean } = {};
        const label = String(btn.textContent || '').trim();
        if (label) opts.group = { name: label };
        if (fromSelf) opts.isMember = true;
        openGroup(groupId, opts);
      });
    });
  }

  function renderAvatar(profile) {
    if (dialog) {
      dialog.classList.add('profile-dialog--avatar');
      dialog.classList.remove('profile-dialog--group');
    }
    updateProfileHeader(profile);

    const content = el('profile-content');
    if (!content) return;
    // Profile data arrives as a stream of separate replies - properties,
    // interests, groups, notes, picks, classifieds, the cap fetch, name
    // resolution - and every one of them lands here and rebuilds this pane. That
    // destroys each live widget inside it several times while the profile is
    // merely open.
    //
    // A persistent-panel design avoids this entirely: build the notes editor once
    // when the profile opens and let a notes reply set its value in place, so
    // nothing is destroyed and nothing has to be reconstructed. This pane is not
    // built that way yet, so it has to survive the rebuild instead.
    //
    // So carry the real element across the rebuild instead of trying to work out
    // afterwards what it held. Text, selection, scroll position and listeners
    // all survive because it is the same node; the only things taken from the
    // fresh markup are whether the notes have loaded yet and, unless the user
    // has unsaved typing, their text.
    //
    // The id check keeps this to the SAME resident: the container is reused when
    // another profile opens, and carrying the node over would put one person's
    // notes in another's field, where a save would file them against the wrong
    // resident.
    const liveNotes = content.querySelector<HTMLTextAreaElement>('#profile-notes-input');
    const keepNotes = liveNotes &&
      liveNotes.dataset.avatarId === String(profile.avatarId || '') ? liveNotes : null;
    const notesFocused = !!keepNotes && document.activeElement === keepNotes;
    const notesStart = keepNotes ? keepNotes.selectionStart : 0;
    const notesEnd = keepNotes ? keepNotes.selectionEnd : 0;

    content.innerHTML = renderAvatarTabs(profile);

    if (keepNotes) {
      const fresh = content.querySelector<HTMLTextAreaElement>('#profile-notes-input');
      if (fresh) {
        if (!BeeUtils.shouldPreserveDraft(
              keepNotes.dataset.avatarId, profile.avatarId, keepNotes.dataset.dirty)) {
          keepNotes.value = fresh.value;
        }
        keepNotes.readOnly = fresh.readOnly;
        keepNotes.placeholder = fresh.placeholder;
        fresh.replaceWith(keepNotes);
      }
    }

    // After the swap, so the handlers bind to the element that is actually in
    // the tree rather than the one just discarded.
    bindAvatarContent(profile, content);

    if (keepNotes && notesFocused) {
      keepNotes.focus();
      try { keepNotes.setSelectionRange(notesStart, notesEnd); } catch (_e) { /* ok */ }
    }
    renderAvatarActions(profile);
    setLoading(false);
  }

  function queueGroupTitles(profile) {
    if (!profile || !profile.groupId || !profileShowsAsMember(profile)) return;
    if (typeof BeeProfiles.fetchGroupTitles !== 'function') return;
    const groupId = profile.groupId;
    const settled = typeof BeeProfiles.isGroupTitlesFetchSettled === 'function' &&
      BeeProfiles.isGroupTitlesFetchSettled(groupId);
    const hasTitles = typeof BeeProfiles.hasGroupTitlesCache === 'function' &&
      BeeProfiles.hasGroupTitlesCache(groupId);
    if (current && current.titlesRequested === groupId && (hasTitles || settled)) {
      return;
    }
    if (current) current.titlesRequested = groupId;
    const opts: { isMember: boolean; force?: boolean } = { isMember: true };
    if (settled && !hasTitles) opts.force = true;
    BeeProfiles.fetchGroupTitles(groupId, opts).then(function (titles) {
      if (!current || current.type !== 'group' || current.id !== BeeProfiles.normId(groupId)) return;
      if (titles && titles.length) {
        const cached = BeeProfiles.getGroupProfile(groupId);
        if (cached) patchGroupTitles(cached);
      }
    }).catch(function () {});
  }

  function groupViewKey(profile) {
    const enriched = enrichGroupProfile(profile);
    const titles = (enriched.titles || []).map(function (row) {
      return row.roleId + ':' + (row.selected ? '1' : '0') + ':' + row.title;
    }).join('|');
    return [
      enriched.groupId,
      enriched.name,
      enriched.charter,
      enriched.isMember ? 1 : 0,
      enriched.isActive ? 1 : 0,
      enriched.memberTitle,
      enriched.founderId,
      enriched.founderName,
      enriched.insigniaId,
      titles,
      // The rest of what the pane prints: a pane that keeps an old fee to
      // join would contradict the button that asks for the new one.
      enriched.openEnrollment ? 1 : 0,
      Number(enriched.membershipFee) || 0,
      enriched.maturePublish ? 1 : 0,
      enriched.money,
      enriched.rolesCount,
      enriched.showInList
    ].join('\n');
  }

  function patchGroupTitles(profile) {
    const enriched = enrichGroupProfile(Object.assign({}, profile));
    const titles = enriched.titles || [];
    const settled = typeof BeeProfiles.isGroupTitlesFetchSettled === 'function' &&
      BeeProfiles.isGroupTitlesFetchSettled(enriched.groupId);
    if (!titles.length && !settled) return false;
    const content = el('profile-content');
    if (!content) return false;
    const panel = content.querySelector('.profile-main-panel');
    if (!panel) return false;
    const html = renderGroupTitleSection(enriched);
    if (!html) return false;
    const wrap = document.createElement('div');
    wrap.innerHTML = html;
    const next = wrap.firstElementChild;
    if (!next) return false;
    const existing = panel.querySelector('.profile-section--title');
    if (existing) existing.replaceWith(next);
    else panel.appendChild(next);
    bindGroupTitleSave(enriched, content);
    renderGroupActions(enriched);
    lastGroupViewKey = groupViewKey(enriched);
    return true;
  }

  function updateGroupFounderLabel(profile) {
    if (!profile || !profile.founderId || profile.founderId === ZERO_UUID) return;
    const content = el('profile-content');
    if (!content) return;
    const btn = content.querySelector('[data-avatar-id="' + profile.founderId + '"]');
    if (!btn) return;
    const label = profile.founderName || viewProfileLabel();
    if (btn.textContent !== label) btn.textContent = label;
  }

  function scheduleGroupRefresh() {
    if (groupRefreshTimer) clearTimeout(groupRefreshTimer);
    groupRefreshTimer = setTimeout(function () {
      groupRefreshTimer = null;
      if (!current || current.type !== 'group' || !dialog || !dialog.open) return;
      const profile = BeeProfiles.getGroupProfile(current.id);
      if (profile) renderGroup(Object.assign({}, profile));
    }, 100);
  }

  function refreshGroupLabels(profile) {
    const enriched = enrichGroupProfile(Object.assign({}, profile));
    updateGroupHeader(enriched);
    updateGroupFounderLabel(enriched);
  }

  function renderGroup(profile) {
    if (dialog) {
      dialog.classList.remove('profile-dialog--avatar');
      dialog.classList.add('profile-dialog--group');
    }
    const enriched = enrichGroupProfile(profile);
    const viewKey = groupViewKey(enriched);
    const content = el('profile-content');
    if (!content) return;
    if (viewKey === lastGroupViewKey && content.querySelector('.profile-main-panel')) {
      updateGroupHeader(enriched);
      updateGroupFounderLabel(enriched);
      renderGroupActions(enriched);
      setLoading(false);
      return;
    }
    lastGroupViewKey = viewKey;
    updateGroupHeader(enriched);
    queueGroupNames(enriched);
    queueGroupTitles(enriched);
    content.innerHTML = renderGroupTabs(enriched);
    bindGroupContent(enriched, content);
    renderGroupActions(enriched);
    setLoading(false);
  }

  function enrichAvatarProfile(profile) {
    const id = profile.avatarId;
    const hint = (current && current.nameHint) || findKnownAgent(id);
    applyNameHint(profile, hint);
    const nameInfo = typeof BeeTransport.getCachedNameInfo === 'function'
      ? BeeTransport.getCachedNameInfo(id)
      : null;
    if (nameInfo) {
      profile.displayName = nameInfo.displayName || profile.displayName || '';
      profile.userName = nameInfo.userName || profile.userName || '';
      profile.name = nameInfo.label || profile.name || '';
    } else if (typeof BeeTransport.getCachedName === 'function') {
      const cached = BeeTransport.getCachedName(id);
      if (cached) profile.name = profile.name || cached;
    }
    if (profile.partnerId && profile.partnerId !== ZERO_UUID) {
      const partnerInfo = typeof BeeTransport.getCachedNameInfo === 'function'
        ? BeeTransport.getCachedNameInfo(profile.partnerId)
        : null;
      profile.partnerName = partnerInfo
        ? (partnerInfo.displayName || partnerInfo.label || '')
        : (typeof BeeTransport.getCachedName === 'function' ? BeeTransport.getCachedName(profile.partnerId) : '');
    }
    return profile;
  }

  function finishAvatarProfile(profile) {
    if (!current || current.type !== 'avatar' || !profile) return;
    // An answer about a resident looked at before, back only now, does not
    // take the dialog of the one on screen.
    if (profile.avatarId && BeeProfiles.normId(profile.avatarId) !== current.id) return;
    // The wait for the About text is over, for as long as this view stands,
    // once a profile is in and the cap has given its answer: what is here
    // is then all there is going to be. A request made later does not take
    // a text that has been shown off the screen again.
    if (current.aboutPending && profile.source && !BeeProfiles.isCapFetchActive(current.id)) {
      current.aboutPending = false;
    }
    const next = enrichAvatarProfile(Object.assign({}, profile));
    queueProfileNames(next);
    renderAvatar(next);
  }

  function scheduleCapProfileRetry(id, attempt) {
    if (attempt >= 12) {
      if (!current || current.id !== id || current.type !== 'avatar') return;
      const row = BeeProfiles.getAvatarProfile(id) || { avatarId: id };
      finishAvatarProfile(enrichAvatarProfile(Object.assign({}, row)));
      return;
    }
    setTimeout(function () {
      if (!current || current.id !== id || current.type !== 'avatar') return;
      BeeProfiles.fetchAvatarProfile(id, { force: true, quiet: true })
        .then(function (fresh) { finishAvatarProfile(fresh); })
        .catch(function () { scheduleCapProfileRetry(id, attempt + 1); });
    }, 2000);
  }

  function looksLikeUuidLabel(text) {
    const value = String(text || '').trim().toLowerCase();
    if (!value) return false;
    if (value.endsWith('...') && value.length === 11) {
      return /^[0-9a-f]+$/.test(value.slice(0, 8));
    }
    return value.length >= 13 && value.charAt(8) === '-' && value.charAt(13) === '-' &&
      /^[0-9a-f-]+$/.test(value);
  }

  function openAvatarFromLink(btn, context) {
    if (!btn) return;
    const avatarId = btn.getAttribute('data-avatar-id');
    if (!avatarId) return;
    const opts: { agent?: any } = {};
    let hint = null;
    if (context && context.founderId &&
        BeeProfiles.normId(context.founderId) === BeeProfiles.normId(avatarId)) {
      const founderName = String(context.founderName || '').trim();
      if (founderName && founderName !== viewProfileLabel() && !looksLikeUuidLabel(founderName)) {
        hint = { id: avatarId, name: founderName, displayName: founderName };
      }
    }
    if (!hint) {
      const label = String(btn.textContent || '').trim();
      if (label && label !== viewProfileLabel() && !looksLikeUuidLabel(label)) {
        hint = { id: avatarId, name: label, displayName: label };
      }
    }
    if (!hint) hint = findKnownAgent(avatarId);
    if (hint) opts.agent = hint;
    openAvatar(avatarId, opts);
  }

  function openAvatar(agentId, options?) {
    const id = BeeProfiles.normId(agentId);
    if (BeeProfiles.isZero(id)) return;
    if (!dialog) return;
    const keepTab = current && current.type === 'avatar' && current.id === id ? current.tab : 'resident';
    const nameHint = (options && options.agent) || findKnownAgent(id);
    current = {
      type: 'avatar',
      id: id,
      tab: keepTab,
      selectedPickId: '',
      selectedClassifiedId: '',
      nameHint: nameHint || null,
      aboutPending: false
    };
    setLoading(true);
    clearActions();
    // Right-click anywhere in the dialog offers "Copy UUID"/"Copy name" via
    // the shared context menu.
    dialog.dataset.agentId = id;
    delete dialog.dataset.groupId;
    showDialog();
    if (nameHint) {
      updateProfileHeader(enrichAvatarProfile({ avatarId: id }));
    }
    queueProfileNames({ avatarId: id });

    const cached = BeeProfiles.getAvatarProfile(id);
    const needsCap = typeof BeeProfiles.needsCapProfileFetch === 'function'
      ? BeeProfiles.needsCapProfileFetch(cached)
      : true;
    const mustFetch = needsCap || !cached || !!(options && options.force);
    // Asked before anything is drawn: whatever looks from here on finds the
    // cap on its way. With no grid to ask there is nothing to wait for.
    const fetched = mustFetch ? BeeProfiles.fetchAvatarProfile(id, { force: true, quiet: true }) : null;
    current.aboutPending = mustFetch &&
      !(typeof BeeState !== 'undefined' && !BeeState.gridOnline());

    const profile = cached
      ? enrichAvatarProfile(Object.assign({}, cached))
      : enrichAvatarProfile({ avatarId: id });
    queueProfileNames(profile);
    // Fetch picks/classifieds/notes on every open, not just when cached -
    // otherwise the first time a profile is opened they never load and the user
    // has to reopen it. The reply re-renders through the BeeProfiles onChange.
    ensureProfileExtras({ avatarId: id });
    renderAvatar(profile);

    if (!fetched) return;

    // A cap that keeps the page waiting does not hold back for long what
    // the circuit has brought.
    const view = current;
    setTimeout(function () {
      if (current !== view || !view.aboutPending) return;
      view.aboutPending = false;
      finishAvatarProfile(BeeProfiles.getAvatarProfile(id) || { avatarId: id });
    }, ABOUT_WAIT_MS);

    fetched.then(function (fresh) {
      if (!current || current.id !== id || current.type !== 'avatar') return;
      finishAvatarProfile(fresh);
      if (typeof BeeTransport.getCachedNameInfo === 'function') {
        const info = BeeTransport.getCachedNameInfo(id);
        if (info && info.label) updateProfileHeader(enrichAvatarProfile(Object.assign({}, fresh)));
      }
      if (typeof BeeProfiles.needsCapProfileFetch === 'function' &&
          BeeProfiles.needsCapProfileFetch(fresh) &&
          typeof BeeProfiles.hasAgentProfileCap === 'function' &&
          BeeProfiles.hasAgentProfileCap()) {
        scheduleCapProfileRetry(id, 0);
      }
    }).catch(function () {
      if (!current || current.id !== id || current.type !== 'avatar') return;
      if (typeof BeeProfiles.hasAgentProfileCap === 'function' && BeeProfiles.hasAgentProfileCap()) {
        scheduleCapProfileRetry(id, 0);
        return;
      }
      const fallback = enrichAvatarProfile(Object.assign({}, BeeProfiles.getAvatarProfile(id) || cached || { avatarId: id }));
      finishAvatarProfile(fallback);
    });
  }

  function openGroup(groupId, options?) {
    const id = BeeProfiles.normId(groupId);
    if (BeeProfiles.isZero(id)) return;
    if (!dialog) return;
    const nameHint = (options && options.group) || null;
    const keepTab = current && current.type === 'group' && current.id === id ? current.tab : 'group';
    current = {
      type: 'group',
      id: id,
      tab: keepTab,
      nameHint: nameHint,
      isMemberHint: !!(options && options.isMember),
      titlesRequested: '',
      noticesRequested: '',
      selectedNoticeId: ''
    };
    lastGroupViewKey = '';
    setLoading(true);
    clearActions();
    dialog.dataset.groupId = id;
    delete dialog.dataset.agentId;
    showDialog();
    if (nameHint && nameHint.name) {
      updateGroupHeader(enrichGroupProfile({ groupId: id, name: nameHint.name }));
    }

    // What is held of the group is shown at once, and the group is asked
    // about again all the same: its fee to join, its enrolment and the rest
    // may have changed since. The answer repaints through the change it makes.
    const cached = BeeProfiles.getGroupProfile(id);
    if (cached) renderGroup(Object.assign({}, cached));

    BeeProfiles.fetchGroupProfile(id).then(function (profile) {
      if (!current || current.id !== id || current.type !== 'group') return;
      if (profile) {
        renderGroup(Object.assign({}, profile));
        return;
      }
      // No answer, and nothing held to show in its place.
      const content = el('profile-content');
      if (content) {
        content.innerHTML = '<p class="profile-section__empty">' +
          BeeUtils.escapeHtml(t('groups.loadFailed')) + '</p>';
      }
      setLoading(false);
    });
  }

  function refreshCurrentProfile() {
    if (!current || !dialog || !dialog.open) return;
    if (current.type === 'avatar') {
      const profile = BeeProfiles.getAvatarProfile(current.id);
      if (!profile) return;
      finishAvatarProfile(profile);
      return;
    }
    if (current.type === 'group') {
      const profile = BeeProfiles.getGroupProfile(current.id);
      if (profile) renderGroup(Object.assign({}, profile));
    }
  }

  function init() {
    dialog = el<HTMLDialogElement>('profile-dialog');
    imageDialog = el<HTMLDialogElement>('profile-image-dialog');
    const closeBtn = el<HTMLButtonElement>('profile-close');
    const imageCloseBtn = el<HTMLButtonElement>('profile-image-close');
    if (closeBtn && dialog) {
      closeBtn.addEventListener('click', function () { closeDialog(); });
    }
    if (imageCloseBtn && imageDialog) {
      imageCloseBtn.addEventListener('click', function () { BeeUtils.dismissDialog(imageDialog); });
    }
    if (dialog) {
      dialog.addEventListener('close', function () { current = null; });
      dialog.addEventListener('cancel', function () { current = null; });
    }
    if (imageDialog) {
      imageDialog.addEventListener('click', function (evt) {
        if (evt.target === imageDialog) BeeUtils.dismissDialog(imageDialog);
      });
    }
    // A language switch while a profile is open: the pane is rebuilt in the
    // new words (the group view's change key is dropped so that it really is).
    BeeI18n.onChange(function () {
      if (!current || !dialog || !dialog.open) return;
      lastGroupViewKey = '';
      refreshCurrentProfile();
    });
    BeeProfiles.onChange(function (evt) {
      if (!current || !dialog || !dialog.open) return;
      if (current.type === 'avatar' && evt.id === current.id &&
          (evt.kind === 'avatar' || evt.kind === 'avatar-fetched')) {
        refreshCurrentProfile();
        return;
      }
      if (current.type === 'group' && evt.kind === 'group' && evt.id === current.id) {
        // The pane is built again only where the answer differs from what
        // it shows (see groupViewKey), for a member as for anyone.
        scheduleGroupRefresh();
        return;
      }
      if (current.type === 'group' && evt.kind === 'group-titles' && evt.id === current.id) {
        const profile = BeeProfiles.getGroupProfile(current.id);
        if (profile && patchGroupTitles(profile)) return;
        return;
      }
      if (current.type === 'group' && evt.kind === 'group-notices' && evt.id === current.id) {
        patchGroupNotices();
        return;
      }
      if (current.type === 'group' && evt.kind === 'group-notice-detail' &&
          evt.id === current.selectedNoticeId) {
        const detail = BeeProfiles.getGroupNoticeDetail(evt.id);
        if (detail) paintNoticeDetail(noticesPane(), detail, currentGroupProfile());
        return;
      }
      if (current.type === 'group' && evt.kind === 'active-group') {
        const profile = BeeProfiles.getGroupProfile(current.id);
        if (!profile) return;
        renderGroupActions(enrichGroupProfile(Object.assign({}, profile)));
        return;
      }
      if (current.type === 'group' && evt.kind === 'membership') {
        lastGroupViewKey = '';
        if (current.id) {
          const openProfile = BeeProfiles.getGroupProfile(current.id);
          if (openProfile) {
            queueGroupTitles(enrichGroupProfile(Object.assign({}, openProfile)));
          }
        }
        scheduleGroupRefresh();
        return;
      }
      if (current.type === 'avatar' && evt.kind === 'membership' &&
          isSelfProfile({ avatarId: current.id })) {
        const profile = BeeProfiles.getAvatarProfile(current.id);
        if (profile && !patchSelfGroupsSection(profile)) refreshCurrentProfile();
        return;
      }
      if (current.type === 'avatar' && evt.kind === 'active-group' && isSelfProfile({ avatarId: current.id })) {
        const profile = BeeProfiles.getAvatarProfile(current.id);
        if (profile && !patchSelfGroupsSection(profile)) highlightActiveGroupInList();
        else highlightActiveGroupInList();
        return;
      }
      if (current.type !== 'avatar') return;
      if (evt.kind === 'pick-detail' && current.selectedPickId === evt.id) {
        const detailEl = findDetailPane('places');
        const detail = BeeProfiles.getPickDetail(evt.id);
        if (detailEl && detail) {
          paintItemDetail(detailEl, detail, 'pick');
        }
        return;
      }
      if (evt.kind === 'classified-detail' && current.selectedClassifiedId === evt.id) {
        const detailEl = findDetailPane('classifieds');
        const detail = BeeProfiles.getClassifiedDetail(evt.id);
        if (detailEl && detail) {
          paintItemDetail(detailEl, detail, 'classified');
        }
      }
    });
    if (typeof BeeTransport.on === 'function') {
      BeeTransport.on('names-updated', function () {
        if (!current || !dialog || !dialog.open) return;
        if (current.type === 'avatar') {
          const profile = BeeProfiles.getAvatarProfile(current.id);
          if (profile) updateProfileHeader(enrichAvatarProfile(Object.assign({}, profile)));
          return;
        }
        if (current.type === 'group') {
          const profile = BeeProfiles.getGroupProfile(current.id);
          if (profile) refreshGroupLabels(profile);
        }
      });
      BeeTransport.on('buddies-updated', function () {
        if (!current || current.type !== 'avatar' || !dialog || !dialog.open) return;
        const profile = BeeProfiles.getAvatarProfile(current.id);
        if (!profile) return;
        const enriched = enrichAvatarProfile(Object.assign({}, profile));
        updateProfileHeader(enriched);
        paintOnlineStatus(enriched);
        renderAvatarActions(enriched);
      });
    }
  }

  return {
    init: init,
    openAvatar: openAvatar,
    openGroup: openGroup,
    close: closeDialog
  };
})();
