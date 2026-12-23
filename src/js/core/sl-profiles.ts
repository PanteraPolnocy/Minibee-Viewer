/**
 * Profile / group cache (a mirror of UI state).
 *
 * All the parsing happens in Rust; this module just caches the structured
 * profile/group data the native engine emits (avatar-profile, group-*, ...)
 * and hands it to the UI synchronously. Fetches are thin `invoke` calls, and
 * the cache fills in once the matching event arrives.
 */
const BeeProfiles = (function () {
  'use strict';

  const t = BeeI18n.t;

  const ZERO_UUID = '00000000-0000-0000-0000-000000000000';

  const profiles = new Map();       // id -> avatar profile
  const groupProfiles = new Map();  // id -> group profile
  const groupNames = new Map();     // id -> { name, insigniaId }
  const groupTitlesMap = new Map(); // id -> { titles, complete }
  const groupNotices = new Map();   // group id -> { notices: [...], complete }
  const noticeDetails = new Map();  // notice id -> the full notice (group-notice-detail)
  const membership = new Map();      // self group id -> { id, name, insigniaId }
  const pickDetails = new Map();     // pick id -> detail
  const classifiedDetails = new Map(); // classified id -> detail
  const listeners = new Set<(change: { kind: string; id: string }) => void>();
  const waiters = new Map();         // key -> [resolve...]
  const pendingThumbs = new Set();   // avatar ids with an in-flight properties request
  const pendingGroups = new Set();   // group ids with an in-flight profile request
  const pendingNoticeReads: string[] = []; // notice ids asked for, oldest first
  // Avatar ids whose AgentProfile cap has been asked and has not answered
  // yet (see fetchCapProfile), each with how many such requests are out.
  const capFetches = new Map<string, number>();
  let capEpoch = 0; // raised by forget(): what was asked before it is nobody's to count
  let active = { id: '', name: '', title: '' };
  let attached = false;

  function normId(id) {
    const normalized = BeeUtils.normUuid(id);
    return /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/.test(normalized) ? normalized : '';
  }
  function isZero(id) { const k = normId(id); return !k || k === ZERO_UUID; }

  // Remember a group's name and insignia without letting a reply that merely
  // omits the insignia erase one we already know.
  //
  // Several messages carry a group name with no insignia at all - the membership
  // list, the active-group notification, the groups shown on someone's profile -
  // and each used to overwrite the cache with an empty insignia. That is why
  // group images appeared and then vanished as soon as any of those arrived.
  function rememberGroup(id, name, insigniaId) {
    const key = normId(id);
    if (!key) return;
    const prev = groupNames.get(key);
    const incoming = String(insigniaId || '').trim();
    const keep = incoming && !isZero(incoming) ? incoming : ((prev && prev.insigniaId) || '');
    groupNames.set(key, { name: name || (prev && prev.name) || '', insigniaId: keep });
  }

  function textureImageUrl(uuid, size) {
    const id = normId(uuid);
    return isZero(id) ? '' : 'https://secondlife.com/app/image/' + id + '/' + (size || 256);
  }

  function resolveWebProfileUrl(profile) {
    if (!profile) return '';
    const direct = String(profile.profileUrl || '').trim();
    if (direct) return direct;
    const user = String(profile.userName || profile.legacyName || '').trim();
    if (!user || /\s/.test(user)) return '';
    return 'https://my.secondlife.com/' + encodeURIComponent(user.toLowerCase());
  }

  function formatAvatarInterests(interests) {
    const i = interests || {};
    const wantTo = Array.isArray(i.wantTo) ? i.wantTo : [];
    const skills = Array.isArray(i.skills) ? i.skills : [];
    const wantToText = String(i.wantToText || '').trim();
    const skillsText = String(i.skillsText || '').trim();
    const languagesText = String(i.languagesText || '').trim();
    return {
      hasContent: !!(wantTo.length || skills.length || wantToText || skillsText || languagesText),
      wantTo: wantTo, skills: skills,
      wantToText: wantToText, skillsText: skillsText, languagesText: languagesText
    };
  }

  // The online status a profile can show, as far as the grid lets this
  // account know it. A friend's presence is live (ctx.friendOnline, from the
  // buddy list); for anyone else the profile reply says `online` when the
  // grid allows it (the cap answers true or false, the UDP flag only ever
  // says true), and otherwise nothing is known. Returns 'online', 'offline'
  // or 'unknown'.
  function onlineStatus(profile, ctx) {
    const c = ctx || {};
    if (c.isFriend) return c.friendOnline ? 'online' : 'offline';
    const p = profile || {};
    if (p.online === true) return 'online';
    if (p.online === false) return 'offline';
    if (p.flags && p.flags.online === true) return 'online';
    return 'unknown';
  }

  // "Jan 5, 2010 (16 years)": the born-on date in the UI language's date
  // format, with the age in days, months or years after it.
  function formatBornLabel(bornOn, hideAge) {
    if (!bornOn || hideAge) return hideAge ? t('profile.ageHidden') : '';
    const date = new Date(bornOn);
    if (Number.isNaN(date.getTime())) return String(bornOn);
    const ageDays = Math.max(0, Math.floor((Date.now() - date.getTime()) / 86400000));
    let ageLabel;
    if (ageDays < 30) {
      ageLabel = t('profile.ageDays', { count: ageDays });
    } else if (ageDays < 365) {
      ageLabel = t('profile.ageMonths', { count: Math.floor(ageDays / 30) });
    } else {
      ageLabel = t('profile.ageYears', { count: Math.floor(ageDays / 365) });
    }
    return date.toLocaleDateString(BeeI18n.dateLocale(), { year: 'numeric', month: 'short', day: 'numeric' }) +
      (ageLabel ? ' (' + ageLabel + ')' : '');
  }

  function emitChange(kind, id) {
    const payload = { kind: kind, id: normId(id) };
    listeners.forEach(function (fn) { try { fn(payload); } catch (_e) { /* a broken listener shouldn't take the rest down */ } });
  }
  function onChange(fn) {
    if (typeof fn === 'function') listeners.add(fn);
    return function () { listeners.delete(fn); };
  }

  function resolveWaiters(key, value) {
    const list = waiters.get(key);
    if (!list) return;
    waiters.delete(key);
    list.forEach(function (r) { r(value); });
  }
  function waitFor(key, timeoutMs, fallback) {
    return new Promise(function (resolve) {
      if (!waiters.has(key)) waiters.set(key, []);
      waiters.get(key).push(resolve);
      setTimeout(function () {
        const list = waiters.get(key);
        if (list && list.indexOf(resolve) >= 0) {
          list.splice(list.indexOf(resolve), 1);
          resolve(typeof fallback === 'function' ? fallback() : fallback);
        }
      }, timeoutMs || 12000);
    });
  }

  // What one account was told is not shown to the next one that logs in:
  // its notes about people, its groups and the group it wears, the titles
  // and notices it may see. A read still waiting is forgotten too, or the
  // first notice of the new session would be filed under it.
  function forget() {
    [profiles, groupProfiles, groupNames, groupTitlesMap, groupNotices, noticeDetails, membership,
      pickDetails, classifiedDetails, pendingThumbs, pendingGroups, capFetches].forEach(function (kept) { kept.clear(); });
    capEpoch += 1;
    pendingNoticeReads.length = 0;
    active = { id: '', name: '', title: '' };
  }

  // --- ingesting events (the structured data coming from Rust) ---

  function attach() {
    if (attached || typeof BeeBridge === 'undefined' || !BeeBridge.listen) return;
    attached = true;
    if (typeof BeeState !== 'undefined') BeeState.on('reset', forget);

    BeeBridge.listen('minibee-viewer://avatar-profile', function (p) {
      if (!p || isZero(p.avatarId)) return;
      const id = normId(p.avatarId);
      pendingThumbs.delete(id);
      const cur = profiles.get(id) || {};
      // The AgentProfile cap carries the FULL about text plus account status,
      // while the UDP reply's about is truncated (~512 chars). Both fire when a
      // profile opens, in either order, so never let a UDP reply clobber cap
      // fields - when cap data is already present, keep it over an incoming udp one.
      const merged = (p.source === 'udp' && cur.source === 'cap')
        ? Object.assign({}, p, cur)
        : Object.assign({}, cur, p);
      // A blank texture/partner key means "this reply didn't say", never "clear
      // it" - no emitter has a reason to blank a uuid it already told us about.
      // Letting one through erased the portrait we already had, so the picture
      // appeared and then vanished as soon as the next reply landed.
      ['imageId', 'flImageId', 'partnerId'].forEach(function (key) {
        const incoming = String(p[key] || '').trim();
        const known = String(cur[key] || '').trim();
        if ((!incoming || isZero(incoming)) && known) merged[key] = cur[key];
      });
      profiles.set(id, merged);
      emitChange('avatar', id);
      resolveWaiters('profile:' + id, profiles.get(id));
    });
    BeeBridge.listen('minibee-viewer://avatar-interests', function (p) {
      if (!p || isZero(p.avatarId)) return;
      const id = normId(p.avatarId);
      const cur = profiles.get(id) || { avatarId: id };
      cur.interests = p;
      profiles.set(id, cur);
      emitChange('avatar', id);
    });
    BeeBridge.listen('minibee-viewer://avatar-groups', function (p) {
      if (!p || isZero(p.avatarId)) return;
      const id = normId(p.avatarId);
      const cur = profiles.get(id) || { avatarId: id };
      // Two sources describe someone's groups: the UDP AvatarGroupsReply (only
      // the ones they show in their profile) and the AgentProfile cap (the fuller
      // list). They arrive in either order, so keep the union rather than letting
      // whichever lands last win - that's how groups kept going missing.
      const byId = new Map();
      (Array.isArray(cur.groups) ? cur.groups : []).forEach(function (g) {
        if (g && g.id) byId.set(normId(g.id), g);
      });
      (p.groups || []).forEach(function (g) {
        if (!g || !g.id) return;
        const key = normId(g.id);
        byId.set(key, Object.assign({}, byId.get(key), g));
      });
      cur.groups = Array.from(byId.values());
      profiles.set(id, cur);
      (p.groups || []).forEach(function (g) { if (g.id && g.name) rememberGroup(g.id, g.name, g.insigniaId); });
      emitChange('avatar', id);
    });
    BeeBridge.listen('minibee-viewer://avatar-notes', function (p) {
      if (!p || isZero(p.targetId)) return;
      const id = normId(p.targetId);
      const cur = profiles.get(id) || { avatarId: id };
      cur.notes = p.notes || '';
      profiles.set(id, cur);
      emitChange('avatar', id);
    });
    BeeBridge.listen('minibee-viewer://avatar-picks', function (p) {
      if (!p || isZero(p.avatarId)) return;
      const id = normId(p.avatarId);
      const cur = profiles.get(id) || { avatarId: id };
      cur.picks = p.picks || [];
      profiles.set(id, cur);
      emitChange('avatar', id);
    });
    BeeBridge.listen('minibee-viewer://avatar-classifieds', function (p) {
      if (!p || isZero(p.avatarId)) return;
      const id = normId(p.avatarId);
      const cur = profiles.get(id) || { avatarId: id };
      cur.classifieds = p.classifieds || [];
      profiles.set(id, cur);
      emitChange('avatar', id);
    });
    BeeBridge.listen('minibee-viewer://pick-info', function (p) {
      if (!p || isZero(p.pickId)) return;
      pickDetails.set(normId(p.pickId), p);
      emitChange('pick-detail', p.pickId);
      resolveWaiters('pick:' + normId(p.pickId), p);
    });
    BeeBridge.listen('minibee-viewer://classified-info', function (p) {
      if (!p || isZero(p.classifiedId)) return;
      classifiedDetails.set(normId(p.classifiedId), p);
      emitChange('classified-detail', p.classifiedId);
      resolveWaiters('classified:' + normId(p.classifiedId), p);
    });
    BeeBridge.listen('minibee-viewer://group-profile', function (p) {
      if (!p || isZero(p.groupId)) return;
      const id = normId(p.groupId);
      pendingGroups.delete(id);
      groupProfiles.set(id, p);
      if (p.name) rememberGroup(id, p.name, p.insigniaId);
      emitChange('group', id);
      resolveWaiters('group:' + id, p);
    });
    BeeBridge.listen('minibee-viewer://group-titles', function (p) {
      if (!p || isZero(p.groupId)) return;
      const id = normId(p.groupId);
      groupTitlesMap.set(id, { titles: p.titles || [], complete: true });
      emitChange('group-titles', id);
      resolveWaiters('titles:' + id, groupTitlesMap.get(id));
    });
    BeeBridge.listen('minibee-viewer://group-notices', function (p) {
      if (!p || isZero(p.groupId)) return;
      const id = normId(p.groupId);
      // One request can be answered in several packets (and a re-request
      // echoes the same rows), so merge by notice id instead of replacing.
      const cur = groupNotices.get(id) || { notices: [] };
      const byId = new Map();
      cur.notices.forEach(function (n) { if (n && n.id) byId.set(normId(n.id), n); });
      (p.notices || []).forEach(function (n) { if (n && n.id) byId.set(normId(n.id), n); });
      const merged = Array.from(byId.values()).sort(function (a, b) {
        return (Number(b.timestamp) || 0) - (Number(a.timestamp) || 0);
      });
      groupNotices.set(id, { notices: merged, complete: true, updatedAt: Date.now() });
      emitChange('group-notices', id);
      resolveWaiters('notices:' + id, groupNotices.get(id));
    });
    BeeBridge.listen('minibee-viewer://group-notice-detail', function (p) {
      if (!p) return;
      // The answer to a GroupNoticeRequest is an IM whose id should be the
      // notice's. The reference viewer never checks that - it shows whatever
      // notice comes back - so an id that matches none of our pending reads
      // is filed under the oldest one instead of being left unclaimed while
      // the Notices tab waits for a reply that, as far as it knows, never came.
      const wireId = normId(p.noticeId);
      let id = wireId;
      if ((isZero(id) || pendingNoticeReads.indexOf(id) < 0) && pendingNoticeReads.length) {
        id = pendingNoticeReads[0];
      }
      if (isZero(id)) return;
      forgetNoticeRead(id);
      // A re-read keeps the Keep/Discard answer already given for its attachment.
      const prev = noticeDetails.get(id);
      const next = Object.assign({}, p, { noticeId: id });
      if (prev && prev.attachmentResponse) next.attachmentResponse = prev.attachmentResponse;
      noticeDetails.set(id, next);
      emitChange('group-notice-detail', id);
      resolveWaiters('notice:' + id, next);
    });
    BeeBridge.listen('minibee-viewer://group-membership', function (p) {
      membership.clear();
      (p && p.groups || []).forEach(function (g) {
        if (g.id) { membership.set(normId(g.id), g); if (g.name) rememberGroup(g.id, g.name, g.insigniaId); }
      });
      emitChange('membership', '');
    });
    BeeBridge.listen('minibee-viewer://active-group', function (p) {
      active = { id: normId((p && p.id) || ''), name: (p && p.name) || '', title: (p && p.title) || '' };
      if (p && p.id && p.name) rememberGroup(p.id, p.name, '');
      emitChange('active-group', active.id);
    });
  }

  function init() { attach(); }

  // --- getters ---

  function getAvatarProfile(id) { return profiles.get(normId(id)) || null; }
  function getGroupProfile(id) { return groupProfiles.get(normId(id)) || null; }
  function getGroupName(id) { const g = groupNames.get(normId(id)); return g ? g.name : ''; }
  function getGroupInsigniaId(id) { const g = groupNames.get(normId(id)); return g ? (g.insigniaId || '') : ''; }
  function getGroupTitles(id) { return groupTitlesMap.get(normId(id)) || null; }
  function getGroupNotices(id) { return groupNotices.get(normId(id)) || null; }
  function getGroupNoticeDetail(noticeId) { return noticeDetails.get(normId(noticeId)) || null; }
  // Remember how the user answered a notice attachment - the token 'kept' or
  // 'discarded', which the profile puts into words when it paints - so a
  // repaint, or a re-read of the notice, doesn't offer the buttons again.
  function markGroupNoticeAttachment(noticeId, response) {
    const key = normId(noticeId);
    const cur = noticeDetails.get(key);
    if (!cur) return false;
    cur.attachmentResponse = String(response || '');
    emitChange('group-notice-detail', key);
    return true;
  }
  function hasGroupTitlesCache(id) { return groupTitlesMap.has(normId(id)); }
  function isGroupTitlesFetchSettled(id) { const t = groupTitlesMap.get(normId(id)); return !!(t && t.complete); }
  function getImageId(agentId) { const p = profiles.get(normId(agentId)); return (p && p.imageId) || ''; }
  function getPickDetail(id) { return pickDetails.get(normId(id)) || null; }
  function getClassifiedDetail(id) { return classifiedDetails.get(normId(id)) || null; }
  function getActiveGroupId() { return active.id; }
  function getActiveGroupInfo() { return active.id ? { id: active.id, name: active.name || getGroupName(active.id), title: active.title } : null; }
  function isActiveGroup(id) { return !!active.id && active.id === normId(id); }
  function isAgentInGroup(id) { return membership.has(normId(id)); }
  /// Every group we belong to, as the raw membership rows (id, name, powers...).
  function getAgentGroups() { return Array.from(membership.values()); }
  function hasAgentProfileCap() { return true; }    // yes, we rely on the AgentProfile HTTP cap
  // Whether the fuller half of this resident's profile is on its way: the
  // cap has been asked, and the core has not yet said how that went.
  function isCapFetchActive(id?) { return capFetches.has(normId(id)); }
  // An avatar in a list gets cached from its thumbnail with UDP data only
  // (source 'udp'), but we still need the AgentProfile cap for the full 1st/2nd-life
  // text + account status. So the cap fetch is needed unless we already have cap data.
  function needsCapProfileFetch(profile) { return !profile || profile.source !== 'cap'; }

  function isSelfAvatarId(id) {
    try {
      const me = (typeof BeeState !== 'undefined' && BeeState.get && BeeState.get().agent)
        ? BeeState.get().agent.id : '';
      return !!me && normId(me) === normId(id);
    } catch (_e) { return false; }
  }

  function getProfileGroupsForDisplay(avatarId, profile) {
    const p = profile || getAvatarProfile(avatarId) || {};
    const self = isSelfAvatarId(avatarId || p.avatarId);
    const byId = new Map();
    (Array.isArray(p.groups) ? p.groups : []).forEach(function (g) {
      if (g && g.id) byId.set(normId(g.id), g);
    });
    // On your own profile, fold in the complete membership list (from
    // AgentGroupDataUpdate): it includes groups hidden from search and any the
    // profile cap omits - otherwise the list briefly shows in full, then collapses
    // to the short cap set once the caps arrive.
    if (self) {
      membership.forEach(function (g, gid) { if (!byId.has(gid)) byId.set(gid, g); });
    }
    const out = Array.from(byId.values()).filter(function (g) {
      if (!g || !g.id || !g.name) return false;
      // On your own profile show them all; for everyone else, honour "show in profile".
      return self ? true : g.listInProfile !== false;
    });
    // Sort alphabetically by name, ignoring case.
    out.sort(function (a, b) {
      return String(a.name || '').toLowerCase().localeCompare(String(b.name || '').toLowerCase());
    });
    return out;
  }

  function mergeAvatarProfile(id, patch) {
    const key = normId(id);
    profiles.set(key, Object.assign({}, profiles.get(key), patch || {}));
    emitChange('avatar', key);
    return profiles.get(key);
  }

  // --- fetches (a thin invoke; the cache fills in from the reply event) ---

  function invoke(cmd: string, args?: Record<string, unknown>) { return BeeBridge.invoke(cmd, args || {}).catch(function () {}); }

  // The richer HTTP cap (source 'cap'), when available. It is the slow half
  // of a profile, and the half with the whole text: a request counts as on
  // its way from the asking until the core's answer to it, whatever that
  // answer is, and a profile on screen is told when the last one out for
  // its resident is over ('avatar-fetched').
  function fetchCapProfile(key) {
    const epoch = capEpoch;
    capFetches.set(key, (capFetches.get(key) || 0) + 1);
    invoke('sl_fetch_agent_profile', { avatarId: key }).then(function () {
      if (epoch !== capEpoch) return;
      const left = (capFetches.get(key) || 1) - 1;
      if (left > 0) { capFetches.set(key, left); return; }
      capFetches.delete(key);
      emitChange('avatar-fetched', key);
    });
  }

  // Several callers pass an options object (force/quiet). Nothing here reads
  // it - a fetch always re-requests - so it is accepted and ignored rather
  // than silently dropped at the call sites.
  function fetchAvatarProfile(id, _options?) {
    const key = normId(id);
    if (isZero(key)) return Promise.resolve(null);
    invoke('sl_request_avatar_properties', { avatarId: key }); // over UDP: properties + interests + groups
    fetchCapProfile(key);
    invoke('sl_request_avatar_notes', { avatarId: key });
    return waitFor('profile:' + key, 12000, function () { return getAvatarProfile(key); });
  }
  function ensureAvatarExtras(id, _profile?) {
    const key = normId(id);
    if (isZero(key)) return Promise.resolve();
    invoke('sl_request_avatar_notes', { avatarId: key });
    invoke('sl_request_avatar_picks', { avatarId: key });
    invoke('sl_request_avatar_classifieds', { avatarId: key });
    return Promise.resolve();
  }
  function fetchGroupProfile(id, _options?) {
    const key = normId(id);
    if (isZero(key)) return Promise.resolve(null);
    invoke('sl_request_group_profile', { groupId: key });
    return waitFor('group:' + key, 12000, function () { return getGroupProfile(key); });
  }
  function fetchGroupTitles(id, _options?) {
    const key = normId(id);
    if (isZero(key)) return Promise.resolve(null);
    invoke('sl_group_request_titles', { groupId: key });
    return waitFor('titles:' + key, 12000, function () { return getGroupTitles(key); });
  }
  // The group's past notices (members only - the group server answers others
  // with nothing). `force` drops the cached list first, so a refresh shows
  // exactly what the server sends back.
  function fetchGroupNotices(id, options?) {
    const key = normId(id);
    if (isZero(key)) return Promise.resolve(null);
    if (options && options.force) groupNotices.delete(key);
    invoke('sl_group_notices_request', { groupId: key });
    return waitFor('notices:' + key, 12000, function () { return getGroupNotices(key); });
  }
  function forgetNoticeRead(key) {
    const at = pendingNoticeReads.indexOf(key);
    if (at >= 0) pendingNoticeReads.splice(at, 1);
  }
  function fetchGroupNotice(noticeId) {
    const key = normId(noticeId);
    if (isZero(key)) return Promise.resolve(null);
    if (pendingNoticeReads.indexOf(key) < 0) pendingNoticeReads.push(key);
    invoke('sl_group_notice_request', { noticeId: key });
    return waitFor('notice:' + key, 12000, function () { return getGroupNoticeDetail(key); })
      .then(function (detail) {
        forgetNoticeRead(key); // a reply claims it earlier; this covers the timeout
        return detail;
      });
  }
  function fetchPickInfo(avatarId, pickId) {
    const pk = normId(pickId || avatarId);
    if (isZero(pk)) return Promise.resolve(null);
    invoke('sl_request_pick_info', { avatarId: normId(avatarId), pickId: pk });
    return waitFor('pick:' + pk, 12000, function () { return getPickDetail(pk); });
  }
  function fetchClassifiedInfo(classifiedId) {
    const cid = normId(classifiedId);
    if (isZero(cid)) return Promise.resolve(null);
    invoke('sl_request_classified_info', { classifiedId: cid });
    return waitFor('classified:' + cid, 12000, function () { return getClassifiedDetail(cid); });
  }
  // In-flight guard: without `pendingThumbs` every re-render would re-fire the
  // request - the O(N²) storm we hit when the buddy list opened. The pending flag
  // clears on the avatar-profile reply, or after a timeout so a dropped reply can
  // be retried.
  //
  // What counts as "already answered" is `source`, not the mere existence of a
  // cache entry. Notes, interests, groups, picks and classifieds all create a
  // bare `{ avatarId }` record for someone we know nothing else about, and those
  // say nothing about their picture - yet gating on existence let a single one of
  // them suppress the thumbnail request for that resident permanently. `source` is
  // set only by an actual properties/cap reply, which is the thing that would
  // carry a picture.
  function queueAvatarThumb(agentId) {
    const key = normId(agentId);
    if (isZero(key) || pendingThumbs.has(key)) return;
    const known = profiles.get(key);
    if (known && (known.source || (known.imageId && !isZero(known.imageId)))) return;
    pendingThumbs.add(key);
    invoke('sl_request_avatar_properties', { avatarId: key });
    setTimeout(function () { pendingThumbs.delete(key); }, 30000);
  }
  function queueGroupName(ids) {
    (Array.isArray(ids) ? ids : [ids]).forEach(function (id) {
      const key = normId(id);
      if (isZero(key) || groupNames.has(key) || pendingGroups.has(key)) return;
      pendingGroups.add(key);
      invoke('sl_request_group_profile', { groupId: key });
      setTimeout(function () { pendingGroups.delete(key); }, 30000);
    });
  }

  attach();

  return {
    init: init, onChange: onChange, normId: normId, isZero: isZero,
    textureImageUrl: textureImageUrl, resolveWebProfileUrl: resolveWebProfileUrl,
    formatAvatarInterests: formatAvatarInterests, formatBornLabel: formatBornLabel,
    onlineStatus: onlineStatus,
    getAvatarProfile: getAvatarProfile, getGroupProfile: getGroupProfile,
    getGroupName: getGroupName, getGroupInsigniaId: getGroupInsigniaId,
    getGroupTitles: getGroupTitles, hasGroupTitlesCache: hasGroupTitlesCache,
    getGroupNotices: getGroupNotices, getGroupNoticeDetail: getGroupNoticeDetail,
    markGroupNoticeAttachment: markGroupNoticeAttachment,
    fetchGroupNotices: fetchGroupNotices, fetchGroupNotice: fetchGroupNotice,
    isGroupTitlesFetchSettled: isGroupTitlesFetchSettled, getImageId: getImageId,
    getPickDetail: getPickDetail, getClassifiedDetail: getClassifiedDetail,
    getActiveGroupId: getActiveGroupId, getActiveGroupInfo: getActiveGroupInfo,
    isActiveGroup: isActiveGroup, isAgentInGroup: isAgentInGroup,
    getAgentGroups: getAgentGroups,
    hasAgentProfileCap: hasAgentProfileCap, isCapFetchActive: isCapFetchActive,
    needsCapProfileFetch: needsCapProfileFetch,
    getProfileGroupsForDisplay: getProfileGroupsForDisplay, mergeAvatarProfile: mergeAvatarProfile,
    fetchAvatarProfile: fetchAvatarProfile, ensureAvatarExtras: ensureAvatarExtras,
    fetchGroupProfile: fetchGroupProfile, fetchGroupTitles: fetchGroupTitles,
    fetchPickInfo: fetchPickInfo, fetchClassifiedInfo: fetchClassifiedInfo,
    queueAvatarThumb: queueAvatarThumb, queueGroupName: queueGroupName
  };
})();
