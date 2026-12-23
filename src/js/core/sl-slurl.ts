/**
 * Parses SLURLs and map URLs, converts region handles, and linkifies chat.
 */
const BeeSlurl = (function () {
  'use strict';

  const t = BeeI18n.t;

  const REGION_WIDTH = 256;
  // Grid indices run 0..16384 (one per region along each axis); global origins are larger, in metres.
  const GRID_INDEX_MAX = 16384;
  const DEFAULT_MAP_SERVER = 'https://map.secondlife.com/';

  // The canonical grammar lives in urlmatch.rs (`bridge_linkify`); we keep it in
  // sync here because chat/IM/login render their links through this JS path, not
  // the Rust one. test/link-samples.json is the list of lines both must read
  // alike; each side's tests hold their grammar to it.
  const TRUSTED_SUFFIXES = [
    'secondlife.com', 'secondlife.io', 'secondlifegrid.net',
    'secondlife-status.statuspage.io', 'lindenlab.com', 'tilia-inc.com',
    'phoenixviewer.com', 'firestormviewer.org', 'slurl.com'
  ];
  // After the address: one blank, then everything up to the closing bracket
  // (trimmed where it is used). Written with a run of blanks, a label and
  // more blanks, the same grammar can be matched in many ways, and a line
  // of blanks with no closing bracket had the page try every one of them.
  const LINK_BRACKET = /\[\s*((?:secondlife:\/\/|https?:\/\/)[^\s\]]+)[ \t]([^\]]*)\]/gi;
  const LINK_SLURL = /(?:secondlife:\/\/[^\s<>\]"]+|https?:\/\/(?:maps\.secondlife\.com|slurl\.com)\/secondlife\/[^\s<>\]"]+)/gi;
  const LINK_HTTP = /https?:\/\/[^\s<>\]"]+/gi;
  const LINK_EMAIL = /\b[a-z0-9._%+\-]+@[a-z0-9.\-]+\.[a-z]{2,}\b/gi;
  const SLURL_START = /^(?:secondlife:\/\/|https?:\/\/(?:maps\.secondlife\.com|slurl\.com)\/secondlife\/)/i;

  function hostOf(url) {
    const afterScheme = url.indexOf('://') >= 0 ? url.slice(url.indexOf('://') + 3) : url;
    // A backslash counts as an authority delimiter too (WHATWG normalizes '\' -> '/'),
    // so `http://evil.com\.secondlife.com/` really resolves to host evil.com, not a
    // trusted domain. Splitting on it closes off a phishing trusted-link bypass.
    let host = afterScheme.split(/[/\\?#]/)[0] || '';
    const at = host.lastIndexOf('@');
    if (at >= 0) host = host.slice(at + 1);
    host = host.split(':')[0];
    return host.toLowerCase();
  }

  function hostTrusted(host) {
    if (!host) return false;
    return TRUSTED_SUFFIXES.some(function (s) {
      return host === s || host.endsWith('.' + s);
    });
  }

  // Strip trailing sentence punctuation a URL shouldn't swallow, and a closing
  // paren with no opening one of its own inside the URL: that one closes a
  // bracket of the sentence around the link. The URL ends behind the last
  // character that is neither - found in one pass, however long the tail.
  function trimTrailingUrl(url) {
    let open = 0;
    let end = 0;
    for (let i = 0; i < url.length; i++) {
      const c = url[i];
      let kept = true;
      if (c === '(') open += 1;
      else if (c === ')') { if (open > 0) open -= 1; else kept = false; }
      else if ('.,;:!?\'">]'.indexOf(c) >= 0) kept = false;
      if (kept) end = i + 1;
    }
    return url.slice(0, end);
  }

  // Profile links (secondlife:///app/agent/<id>/about, the form a chat
  // mention takes) read as the person's name when the transport already has
  // it. Until then they say "Resident profile" and the id is queued for a
  // lookup - at most once a minute per id, since every repaint asks again -
  // so refreshAppLinks() can fill the name in when names-updated fires.
  // Functions, not constants: the words follow the UI language, and the
  // dictionary is not in yet while this script is evaluated.
  function agentPlaceholder() { return t('slurl.residentProfile'); }
  function groupPlaceholder() { return t('menu.groupProfile'); }
  const LINK_RESOLVE_RETRY_MS = 60000;
  const linkResolveAsked = new Map();

  function shouldAskFor(key) {
    const now = Date.now();
    const last = linkResolveAsked.get(key) || 0;
    if (now - last < LINK_RESOLVE_RETRY_MS) return false;
    linkResolveAsked.set(key, now);
    return true;
  }

  function agentLinkName(id) {
    if (!id || typeof BeeTransport === 'undefined') return '';
    const info = typeof BeeTransport.getCachedNameInfo === 'function'
      ? BeeTransport.getCachedNameInfo(id) : null;
    const name = info ? String(info.displayName || info.label || info.userName || '').trim() : '';
    if (name) return name;
    if (typeof BeeTransport.queueNameResolve === 'function' && shouldAskFor('a:' + id)) {
      BeeTransport.queueNameResolve([id]);
    }
    return '';
  }

  function groupLinkName(id) {
    if (!id) return '';
    let name = '';
    if (typeof BeeProfiles !== 'undefined' && typeof BeeProfiles.getGroupName === 'function') {
      name = String(BeeProfiles.getGroupName(id) || '').trim();
    }
    if (!name && typeof BeeTransport !== 'undefined' && typeof BeeTransport.getGroupName === 'function') {
      name = String(BeeTransport.getGroupName(id) || '').trim();
    }
    if (name) return name;
    if (typeof BeeTransport !== 'undefined' && typeof BeeTransport.queueGroupNameResolve === 'function' &&
        shouldAskFor('g:' + id)) {
      BeeTransport.queueGroupNameResolve([id]);
    }
    return '';
  }

  function slurlLabel(url) {
    const parsed = parse(url);
    if (parsed && parsed.type === 'app-agent') return agentLinkName(parsed.id) || agentPlaceholder();
    if (parsed && parsed.type === 'app-group') return groupLinkName(parsed.id) || groupPlaceholder();
    if (parsed && parsed.regionName) {
      if (parsed.x !== undefined && parsed.y !== undefined) {
        const z = parsed.z !== undefined ? parsed.z : 25;
        return parsed.regionName + ' (' + parsed.x + ', ' + parsed.y + ', ' + z + ')';
      }
      return parsed.regionName;
    }
    return url;
  }

  function normalizeMapServerUrl(url) {
    let s = String(url || '').trim();
    if (!s) return DEFAULT_MAP_SERVER;
    if (!/\/$/.test(s)) s += '/';
    return s;
  }

  function toRegionHandle(globalX, globalY) {
    const gx = Math.floor(globalX / REGION_WIDTH) * REGION_WIDTH;
    const gy = Math.floor(globalY / REGION_WIDTH) * REGION_WIDTH;
    const hi = BigInt(gx >>> 0);
    const lo = BigInt(gy >>> 0);
    return (hi << 32n) | lo;
  }

  function fromRegionHandle(handle) {
    const h = BigInt(handle || 0);
    const globalX = Number(h >> 32n);
    const globalY = Number(h & 0xFFFFFFFFn);
    return {
      globalX: globalX,
      globalY: globalY,
      gridX: Math.floor(globalX / REGION_WIDTH),
      gridY: Math.floor(globalY / REGION_WIDTH)
    };
  }

  function gridToRegionHandle(gridX, gridY) {
    return toRegionHandle(gridX * REGION_WIDTH, gridY * REGION_WIDTH);
  }

  function globalToGrid(globalX, globalY) {
    const gx = Math.floor(Number(globalX) / REGION_WIDTH) * REGION_WIDTH;
    const gy = Math.floor(Number(globalY) / REGION_WIDTH) * REGION_WIDTH;
    return {
      globalX: gx,
      globalY: gy,
      gridX: Math.floor(gx / REGION_WIDTH),
      gridY: Math.floor(gy / REGION_WIDTH)
    };
  }

  // The Linden name-to-coords cap gives us map grid indices, not global metres.
  function capCoordsToGrid(x, y) {
    const nx = Number(x);
    const ny = Number(y);
    if (!Number.isFinite(nx) || !Number.isFinite(ny)) return null;
    if (nx < GRID_INDEX_MAX && ny < GRID_INDEX_MAX) {
      const gridX = Math.floor(nx);
      const gridY = Math.floor(ny);
      return {
        globalX: gridX * REGION_WIDTH,
        globalY: gridY * REGION_WIDTH,
        gridX: gridX,
        gridY: gridY
      };
    }
    return globalToGrid(nx, ny);
  }

  function parseGlobalCoordRegionName(name) {
    const m = String(name || '').trim().match(/^Region\s+(\d+)\s*[,.\s]+\s*(\d+)$/i);
    if (!m) return null;
    const a = parseInt(m[1], 10);
    const b = parseInt(m[2], 10);
    if (Number.isNaN(a) || Number.isNaN(b)) return null;
    if (a < GRID_INDEX_MAX && b < GRID_INDEX_MAX) {
      return {
        globalX: a * REGION_WIDTH,
        globalY: b * REGION_WIDTH,
        gridX: a,
        gridY: b,
        isGridIndex: true
      };
    }
    return globalToGrid(a, b);
  }

  function enrichParsed(parsed) {
    if (!parsed) return null;
    const coord = parseGlobalCoordRegionName(parsed.regionName);
    if (coord) {
      parsed.globalX = coord.globalX;
      parsed.globalY = coord.globalY;
      parsed.gridX = coord.gridX;
      parsed.gridY = coord.gridY;
      parsed.isGlobalCoord = true;
    }
    return parsed;
  }

  // A region segment as typed by whoever wrote the link: "%20" and "+" are
  // spaces, but a stray "%" or a Latin-1 escape ("Caf%E9") makes
  // decodeURIComponent throw, and one such link in a chat line used to abort
  // the whole transcript render. Such a segment is kept as written instead.
  function decodeSegment(seg) {
    const plussed = String(seg || '').replace(/\+/g, ' ');
    try {
      return decodeURIComponent(plussed);
    } catch (_e) {
      return plussed;
    }
  }

  // A number in a link, as far as it is one: a sign if there is one, then
  // the digits the text leads with, whatever follows them ("128.5" is 128).
  // Sixteen digits or more are no number: no place has one that long, and
  // from there on this side would round what the core reads to the digit.
  const LINK_NUMBER = /^\s*([+-]?)(\d{1,15})(?!\d)/;

  function leadingInt(text) {
    const m = LINK_NUMBER.exec(String(text));
    if (!m) return NaN;
    const value = parseInt(m[2], 10);
    return m[1] === '-' ? 0 - value : value;
  }

  // The place a path names from its region on: the region and, where x and
  // y both stand behind it, the spot in it.
  function placeAt(parts, idx, raw) {
    if (!parts[idx]) return null;
    const regionName = decodeSegment(parts[idx]);
    const nums = parts.slice(idx + 1).map(function (p) { return leadingInt(p); });
    // Coordinates are optional - a bare region path carries none.
    const out: { regionName: string; raw: any; x?: number; y?: number; z?: number } =
      { regionName: regionName, raw: raw };
    if (nums.length >= 2 && !Number.isNaN(nums[0]) && !Number.isNaN(nums[1])) {
      out.x = nums[0];
      out.y = nums[1];
      out.z = (nums.length >= 3 && !Number.isNaN(nums[2])) ? nums[2] : 25;
    }
    return out;
  }

  function decodeRegionPath(path) {
    const parts = String(path || '').split('/').filter(Boolean);
    if (!parts.length) return null;

    let idx = 0;
    if (parts[0].toLowerCase() === 'secondlife') idx = 1;
    if (parts[idx] && parts[idx].toLowerCase() === 'app') idx += 1;
    if (parts[idx] && parts[idx].toLowerCase() === 'secondlife') idx += 1;
    return placeAt(parts, idx, path);
  }

  // The command links that name a place: where to go, a region, what to show
  // on the map. Each reads as the place it names. No other command is a
  // place - read as one, it was a region called by the command's name.
  const PLACE_COMMAND = /^(?:teleport|region|worldmap)$/i;

  function decodeCommandPath(path) {
    const parts = String(path || '').split('/').filter(Boolean);
    if (!parts.length || !PLACE_COMMAND.test(parts[0])) return null;
    return placeAt(parts, 1, path);
  }

  function parse(input) {
    const raw = String(input || '').trim();
    if (!raw) return null;

    let m = raw.match(/^https?:\/\/(?:maps\.secondlife\.com|slurl\.com)\/secondlife\/(.+)$/i);
    if (m) {
      const decoded = decodeRegionPath(m[1]);
      if (decoded) return enrichParsed(Object.assign({ type: 'maps', url: raw }, decoded));
    }

    // App SLURLs (the profile links in chat/notices) aren't map locations.
    m = raw.match(/^secondlife:\/\/\/?app\/(agent|group)\/([0-9a-f-]{32,36})/i);
    if (m) {
      return { type: 'app-' + m[1].toLowerCase(), id: m[2].toLowerCase(), url: raw };
    }

    // Any other command link - its path begins with the word "app" - is the
    // place it names, or no location at all.
    m = raw.match(/^secondlife:\/\/+app(?:\/(.*))?$/i);
    if (m) {
      const named = decodeCommandPath(m[1]);
      return named ? enrichParsed(Object.assign({ type: 'slurl', url: raw }, named)) : null;
    }

    m = raw.match(/^secondlife:\/\/(.+)$/i);
    if (m) {
      const decoded = decodeRegionPath(m[1]);
      if (decoded) return enrichParsed(Object.assign({ type: 'slurl', url: raw }, decoded));
    }

    m = raw.match(/^([^/]+)\/(\d+)\/(\d+)(?:\/(\d+))?$/);
    if (m) {
      return enrichParsed({
        type: 'region-path',
        regionName: decodeSegment(m[1]),
        x: parseInt(m[2], 10),
        y: parseInt(m[3], 10),
        z: m[4] ? parseInt(m[4], 10) : 25,
        raw: raw
      });
    }

    if (/^[\w .,'-]+$/i.test(raw) && raw.indexOf('://') < 0) {
      return enrichParsed({ type: 'region', regionName: raw, raw: raw });
    }

    return null;
  }

  function buildMapsUrl(regionName, position) {
    const name = String(regionName || 'Region').trim().replace(/\s+/g, '%20');
    // A place may say only where on the grid it lies (an arrival does): the
    // middle of the region stands for what it leaves out, as it does where
    // the place is put in words.
    const pos = position || {};
    const at = function (value, middle) {
      const n = value == null ? NaN : Number(value);
      return Math.round(Number.isFinite(n) ? n : middle);
    };
    return 'https://maps.secondlife.com/secondlife/' + name + '/' +
      at(pos.x, 128) + '/' + at(pos.y, 128) + '/' + at(pos.z, 25);
  }

  function tileUrl(mapServer, level, gridX, gridY, bridgeBase?) {
    const gx = Math.floor(Number(gridX) || 0);
    const gy = Math.floor(Number(gridY) || 0);
    if (bridgeBase) {
      const bridge = String(bridgeBase).replace(/\/$/, '');
      return bridge + '/map/tile?level=' + level + '&x=' + gx + '&y=' + gy +
        '&server=' + encodeURIComponent(normalizeMapServerUrl(mapServer));
    }
    const base = normalizeMapServerUrl(mapServer);
    return base + 'map-' + level + '-' + gx + '-' + gy + '-objects.jpg';
  }

  function formatLocation(loc) {
    if (!loc) return '';
    const name = loc.regionName || t('map.regionAt', { x: loc.gridX, y: loc.gridY });
    const x = Math.round(loc.x !== undefined ? loc.x : 128);
    const y = Math.round(loc.y !== undefined ? loc.y : 128);
    const z = Math.round(loc.z !== undefined ? loc.z : 25);
    return name + ' (' + x + ', ' + y + ', ' + z + ')';
  }

  // Split the text into link segments, using the same grammar as urlmatch::linkify.
  function scanLinks(text) {
    const src = String(text || '');
    const raws = [];
    let m;
    const bracket = new RegExp(LINK_BRACKET.source, 'gi');
    while ((m = bracket.exec(src)) !== null) {
      const url = trimTrailingUrl(m[1]);
      const label = (m[2] || '').trim();
      const isSlurl = SLURL_START.test(url);
      raws.push({ start: m.index, end: m.index + m[0].length, url: url,
        label: label || null, kind: isSlurl ? 'slurl' : 'http', bracketed: true, priority: 0 });
    }
    const slurl = new RegExp(LINK_SLURL.source, 'gi');
    while ((m = slurl.exec(src)) !== null) {
      const trimmed = trimTrailingUrl(m[0]);
      raws.push({ start: m.index, end: m.index + trimmed.length, url: trimmed,
        label: null, kind: 'slurl', bracketed: false, priority: 1 });
    }
    const http = new RegExp(LINK_HTTP.source, 'gi');
    while ((m = http.exec(src)) !== null) {
      const trimmed = trimTrailingUrl(m[0]);
      raws.push({ start: m.index, end: m.index + trimmed.length, url: trimmed,
        label: null, kind: 'http', bracketed: false, priority: 2 });
    }
    const email = new RegExp(LINK_EMAIL.source, 'gi');
    while ((m = email.exec(src)) !== null) {
      raws.push({ start: m.index, end: m.index + m[0].length, url: 'mailto:' + m[0],
        label: m[0], kind: 'email', bracketed: false, priority: 3 });
    }
    raws.sort(function (a, b) { return a.start - b.start || a.priority - b.priority; });

    const segments = [];
    let cursor = 0;
    for (let i = 0; i < raws.length; i++) {
      const raw = raws[i];
      if (raw.start < cursor || raw.end <= raw.start) continue;
      if (raw.start > cursor) segments.push({ type: 'text', text: src.slice(cursor, raw.start) });
      let trusted;
      if (raw.kind === 'slurl') {
        trusted = /^secondlife:\/\//i.test(raw.url) || hostTrusted(hostOf(raw.url));
      } else if (raw.kind === 'http') {
        trusted = hostTrusted(hostOf(raw.url));
      } else {
        trusted = false;
      }
      const label = raw.label || (raw.kind === 'slurl' ? slurlLabel(raw.url) : raw.url);
      const seg: any = { type: 'link', url: raw.url, label: label, trusted: trusted,
        kind: raw.kind, bracketed: raw.bracketed };
      // Profile links remember whose they are, so the rendered anchor can be
      // relabelled once the name resolves (and so a menu knows the id).
      if (raw.kind === 'slurl') {
        const parsed = parse(raw.url);
        if (parsed && parsed.type === 'app-agent') seg.agentId = parsed.id;
        else if (parsed && parsed.type === 'app-group') seg.groupId = parsed.id;
      }
      segments.push(seg);
      cursor = raw.end;
    }
    if (cursor < src.length) segments.push({ type: 'text', text: src.slice(cursor) });
    return segments;
  }

  function linkify(text, escapeFn) {
    const esc = escapeFn || function (s) { return String(s); };
    const segments = scanLinks(text);
    let html = '';
    for (let i = 0; i < segments.length; i++) {
      const seg = segments[i];
      if (seg.type === 'text') {
        html += esc(seg.text);
        continue;
      }
      const attr = function (v) { return esc(String(v)).replace(/"/g, '&quot;'); };
      if (seg.kind === 'slurl') {
        html += '<a href="#" class="slurl-link" title="' + attr(seg.url) +
          '" data-slurl="' + attr(seg.url) + '"' +
          (seg.agentId ? ' data-agent-link="' + attr(seg.agentId) + '"' : '') +
          (seg.groupId ? ' data-group-link="' + attr(seg.groupId) + '"' : '') +
          '>' + esc(seg.label) + '</a>';
      } else {
        html += '<a href="#" class="chat-link chat-link--' + (seg.trusted ? 'trusted' : 'external') +
          '" title="' + attr(seg.url) + '" data-url="' + attr(seg.url) +
          '" data-trusted="' + (seg.trusted ? '1' : '0') + '">' + esc(seg.label) + '</a>';
      }
    }
    return html;
  }

  // DOM-building counterpart to linkify(): appends the same link markup as real
  // nodes instead of an HTML string, so callers never need an innerHTML sink.
  // `breaks` turns newlines in the text runs into <br>, which chat bodies want
  // and single-line bodies don't care about.
  function appendLinkified(parent, text, options?) {
    const opts = options || {};
    const segments = scanLinks(text);
    for (let i = 0; i < segments.length; i++) {
      const seg = segments[i];
      if (seg.type === 'text') {
        const run = String(seg.text || '');
        if (!opts.breaks) { parent.appendChild(document.createTextNode(run)); continue; }
        const parts = run.split('\n');
        for (let p = 0; p < parts.length; p++) {
          if (parts[p]) parent.appendChild(document.createTextNode(parts[p]));
          if (p < parts.length - 1) parent.appendChild(document.createElement('br'));
        }
        continue;
      }
      const a = document.createElement('a');
      a.setAttribute('href', '#');
      if (seg.kind === 'slurl') {
        a.className = 'slurl-link';
        a.setAttribute('data-slurl', String(seg.url || ''));
        markAppLink(a, seg);
      } else {
        a.className = 'chat-link chat-link--' + (seg.trusted ? 'trusted' : 'external');
        a.setAttribute('data-url', String(seg.url || ''));
        a.setAttribute('data-trusted', seg.trusted ? '1' : '0');
      }
      a.setAttribute('title', String(seg.url || ''));
      a.textContent = String(seg.label || '');
      parent.appendChild(a);
    }
    return parent;
  }

  // Stamp a rendered profile link with the agent/group id its segment carries.
  // Every renderer that builds its own anchors from scanLinks() calls this.
  function markAppLink(anchor, seg) {
    if (!anchor || !seg) return anchor;
    if (seg.agentId) anchor.setAttribute('data-agent-link', String(seg.agentId));
    if (seg.groupId) anchor.setAttribute('data-group-link', String(seg.groupId));
    return anchor;
  }

  // Fill in the names of profile links that were rendered before the name
  // arrived. Only the placeholders change: a bracketed label, or a name that
  // already resolved, is left alone.
  function refreshAppLinks(root) {
    const scope = root || (typeof document !== 'undefined' ? document : null);
    if (!scope || typeof scope.querySelectorAll !== 'function') return;
    const agentStub = agentPlaceholder();
    const groupStub = groupPlaceholder();
    scope.querySelectorAll('a[data-agent-link]').forEach(function (a) {
      if (a.textContent !== agentStub) return;
      const name = agentLinkName(a.getAttribute('data-agent-link'));
      if (name) a.textContent = name;
    });
    scope.querySelectorAll('a[data-group-link]').forEach(function (a) {
      if (a.textContent !== groupStub) return;
      const name = groupLinkName(a.getAttribute('data-group-link'));
      if (name) a.textContent = name;
    });
  }

  function openExternalUrl(url) {
    const raw = String(url || '').trim();
    if (!raw) return;
    try {
      if (window.__TAURI__ && window.__TAURI__.opener &&
          typeof window.__TAURI__.opener.openUrl === 'function') {
        window.__TAURI__.opener.openUrl(raw);
        return;
      }
    } catch (_e) { /* fall through to the window.open below */ }
    window.open(raw, '_blank', 'noopener,noreferrer');
  }

  function openExternalUrlPrompted(url) {
    const raw = String(url || '').trim();
    if (!raw) return Promise.resolve(false);
    if (typeof BeeBridge === 'undefined' || typeof BeeBridge.invoke !== 'function') {
      return Promise.resolve(false);
    }
    return BeeBridge.invoke('bridge_classify_url', { url: raw }).then(function (policy) {
      if (!policy || !policy.allowed) return false;
      const normalized = policy.normalized || raw;
      if (policy.trusted) {
        openExternalUrl(normalized);
        return true;
      }
      const ask = (typeof BeeUtils !== 'undefined' && BeeUtils.confirm)
        ? BeeUtils.confirm({
            title: t('slurl.openExternalTitle'),
            message: t('slurl.openExternalMessage', { url: normalized }),
            confirmLabel: t('common.open'),
            cancelLabel: t('common.cancel')
          })
        : Promise.resolve(window.confirm(t('slurl.openExternalTitle') + '\n' + normalized));
      return ask.then(function (ok) {
        if (ok) openExternalUrl(normalized);
        return !!ok;
      });
    }).catch(function () {
      return false;
    });
  }

  // Wire up click handlers for the links linkify() produced: SLURLs open on the
  // map, and external URLs open in the OS browser (untrusted ones behind a confirm).
  function bindLinks(container) {
    if (!container || !container.querySelectorAll) return;
    container.querySelectorAll('.slurl-link').forEach(function (link) {
      link.addEventListener('click', function (e) {
        e.preventDefault();
        const target = link.dataset.slurl || link.textContent;
        const parsed = parse(target);
        if (parsed && parsed.type === 'app-agent' && typeof BeeProfile !== 'undefined') {
          BeeProfile.openAvatar(parsed.id);
        } else if (parsed && parsed.type === 'app-group' && typeof BeeProfile !== 'undefined') {
          BeeProfile.openGroup(parsed.id);
        } else if (typeof BeeMap !== 'undefined' && BeeMap.showLocation) {
          BeeMap.showLocation(target);
        }
      });
    });
    container.querySelectorAll('.chat-link').forEach(function (link) {
      link.addEventListener('click', function (e) {
        e.preventDefault();
        const url = link.dataset.url || '';
        if (!url) return;
        const trusted = link.dataset.trusted === '1';
        if (trusted) {
          openExternalUrl(url);
          return;
        }
        const ask = (typeof BeeUtils !== 'undefined' && BeeUtils.confirm)
          ? BeeUtils.confirm({
              title: t('slurl.openExternalTitle'),
              message: t('slurl.openExternalMessage', { url: url }),
              confirmLabel: t('common.open'),
              cancelLabel: t('common.cancel')
            })
          : Promise.resolve(window.confirm(t('slurl.openExternalTitle') + '\n' + url));
        ask.then(function (ok) { if (ok) openExternalUrl(url); });
      });
    });
  }

  // Region-name lookup goes through the native core only (`BeeBridge.regionByName`).

  return {
    REGION_WIDTH: REGION_WIDTH,
    GRID_INDEX_MAX: GRID_INDEX_MAX,
    DEFAULT_MAP_SERVER: DEFAULT_MAP_SERVER,
    normalizeMapServerUrl: normalizeMapServerUrl,
    toRegionHandle: toRegionHandle,
    fromRegionHandle: fromRegionHandle,
    gridToRegionHandle: gridToRegionHandle,
    globalToGrid: globalToGrid,
    capCoordsToGrid: capCoordsToGrid,
    parseGlobalCoordRegionName: parseGlobalCoordRegionName,
    parse: parse,
    buildMapsUrl: buildMapsUrl,
    tileUrl: tileUrl,
    formatLocation: formatLocation,
    linkify: linkify,
    scanLinks: scanLinks,
    appendLinkified: appendLinkified,
    markAppLink: markAppLink,
    refreshAppLinks: refreshAppLinks,
    bindLinks: bindLinks,
    openExternalUrl: openExternalUrl,
    openExternalUrlPrompted: openExternalUrlPrompted
  };
})();
