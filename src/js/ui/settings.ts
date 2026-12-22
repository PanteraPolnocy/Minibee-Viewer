/**
 * Settings tab: interactive viewer preferences, plus About / License / README.
 *
 * Every preference control wires straight into BeeSettings, so a change made here
 * ripples out across the rest of the viewer (BeeSettings.set fires its listeners
 * and patches BeeState). The About / License / README text comes from the Rust
 * core (app_about / app_license / app_readme / app_help / app_privacy), fetched lazily
 */
const BeeSettingsUI = (function () {
  'use strict';

  const t = BeeI18n.t;

  const DEFAULT_TAB = 'prefs';
  const PANES = {
    prefs: 'settings-pane-prefs',
    about: 'settings-pane-about',
    packages: 'settings-pane-packages',
    help: 'settings-pane-help',
    privacy: 'settings-pane-privacy',
    readme: 'settings-pane-readme',
    license: 'settings-pane-license'
  };

  // Interactive preference controls: categories, each a few titled sections
  // of controls. Numeric bounds and steps come from BeeSettings.SCHEMA, so
  // this list stays in sync with the schema. The table exists before the
  // dictionary is loaded, so its wording sits in functions that translate as
  // the controls are built.
  const CATEGORIES = [
    { id: 'general', label: function () { return t('settings.catGeneral'); }, groups: [
      { section: function () { return t('settings.sectionAppearance'); }, items: [
        // The language names stay in their own language (BeeI18n.languages),
        // so this one list is a plain array.
        { key: 'language', label: function () { return t('settings.language'); }, kind: 'select',
          options: BeeI18n.languages() },
        { key: 'theme', label: function () { return t('settings.theme'); }, kind: 'select',
          options: function () {
            return [['dark', t('settings.themeDark')], ['light', t('settings.themeLight')],
              ['system', t('settings.themeSystem')]];
          } }
      ] },
      { section: function () { return t('settings.sectionConnection'); }, items: [
        { key: 'autoReconnect', kind: 'toggle',
          label: function () { return t('settings.autoReconnect'); } },
        { key: 'dataSaver', kind: 'toggle',
          label: function () { return t('settings.dataSaver'); } },
        { key: 'regionRestartSound', kind: 'toggle',
          label: function () { return t('settings.regionRestartSound'); } }
      ] },
      { section: function () { return t('settings.sectionAvatar'); }, items: [
        { key: 'autoSitAfterLogin', kind: 'toggle',
          label: function () { return t('settings.autoSitAfterLogin'); } }
      ] }
    ] },
    { id: 'chat', label: function () { return t('settings.catChat'); }, groups: [
      { section: function () { return t('settings.sectionNotifications'); }, items: [
        { key: 'imSound', kind: 'toggle',
          label: function () { return t('settings.imSound'); } },
        { key: 'imSoundGroups', kind: 'toggle',
          label: function () { return t('settings.imSoundGroups'); } }
      ] },
      { section: function () { return t('settings.sectionMessages'); }, items: [
        { key: 'imOfflineMessages', kind: 'toggle',
          label: function () { return t('settings.imOfflineMessages'); } }
      ] },
      { section: function () { return t('settings.sectionNearbyChat'); }, items: [
        { key: 'chatRadarPanel', kind: 'toggle',
          label: function () { return t('settings.chatRadarPanel'); } }
      ] },
      { section: function () { return t('settings.sectionChatLogs'); }, items: [
        { key: 'chatLogsAvatars', kind: 'toggle',
          label: function () { return t('settings.chatLogsAvatars'); } },
        { key: 'chatLogsGroups', kind: 'toggle',
          label: function () { return t('settings.chatLogsGroups'); } },
        { key: 'chatLogsLocal', kind: 'toggle',
          label: function () { return t('settings.chatLogsLocal'); } }
      ] }
    ] },
    { id: 'people', label: function () { return t('settings.catPeople'); }, groups: [
      { section: function () { return t('settings.sectionRadar'); }, items: [
        { key: 'radarRange', label: function () { return t('radar.range'); }, kind: 'range', unit: 'm' },
        { key: 'radarAlerts', label: function () { return t('settings.radarAlerts'); }, kind: 'toggle' },
        // The sound belongs to the alerts: with those off there is nothing to hear.
        { key: 'radarSound', label: function () { return t('settings.radarSound'); }, kind: 'toggle',
          enabledBy: 'radarAlerts' }
      ] },
      { section: function () { return t('settings.sectionBuddies'); }, items: [
        { key: 'buddiesOnlineOnly', kind: 'toggle',
          label: function () { return t('settings.buddiesOnlineOnly'); } }
      ] }
    ] },
    { id: 'world', label: function () { return t('settings.catWorld'); }, groups: [
      { section: function () { return t('settings.sectionSearch'); }, items: [
        { key: 'maturity', kind: 'select',
          label: function () { return t('settings.maturity'); },
          options: function () {
            return [['general', t('settings.maturityGeneral')],
              ['moderate', t('settings.maturityModerate')],
              ['adult', t('settings.maturityAdult')]];
          } }
      ] },
      { section: function () { return t('settings.sectionDestinations'); }, items: [
        { key: 'destFeed', label: function () { return t('settings.destFeed'); }, kind: 'select',
          options: function () {
            return [['mobile', t('settings.feedMobile')], ['popular', t('settings.feedPopular')],
              ['new', t('settings.feedNew')], ['editor', t('settings.feedEditor')],
              ['events', t('settings.feedEvents')]];
          } }
      ] },
      { section: function () { return t('settings.sectionInteract'); }, items: [
        { key: 'objectsRange', kind: 'select',
          label: function () { return t('settings.objectsRange'); },
          options: function () {
            return ['16', '32', '48', '64', '96', '128', '256', '384'].map(function (v) {
              return [v, t('units.metres', { value: v })];
            });
          } },
        { key: 'objectsIncludeAttachments', kind: 'toggle',
          label: function () { return t('interact.includeAttachments'); } },
        { key: 'objectsIncludePhysical', kind: 'toggle',
          label: function () { return t('interact.includePhysical'); } }
      ] }
    ] },
    { id: 'audio', label: function () { return t('settings.catAudio'); }, groups: [
      { section: function () { return t('settings.sectionVoice'); }, items: [
        { key: 'voiceEnabled', kind: 'toggle',
          label: function () { return t('settings.voiceEnabled'); } },
        { key: 'voiceVolume', label: function () { return t('settings.volume'); }, kind: 'range', unit: '%' },
        { key: 'voiceMicVolume', kind: 'range', unit: '%',
          label: function () { return t('settings.voiceMicVolume'); } },
        { key: 'voiceReleaseMic', kind: 'toggle',
          label: function () { return t('settings.voiceReleaseMic'); } },
        { key: 'voiceMicDevice', label: function () { return t('settings.voiceMicDevice'); }, kind: 'select',
          missingLabel: function () { return t('settings.savedMicUnavailable'); },
          optionsFn: function () {
            return (typeof window.BeeVoice !== 'undefined' && window.BeeVoice)
              ? window.BeeVoice.listDevices('audioinput')
              : Promise.resolve([['', t('voice.systemDefault')]]);
          } },
        { key: 'voiceOutputDevice', kind: 'select',
          label: function () { return t('settings.voiceOutputDevice'); },
          missingLabel: function () { return t('settings.savedOutputUnavailable'); },
          optionsFn: function () {
            return (typeof window.BeeVoice !== 'undefined' && window.BeeVoice)
              ? window.BeeVoice.listDevices('audiooutput')
              : Promise.resolve([['', t('voice.systemDefault')]]);
          } }
      ] },
      { section: function () { return t('settings.sectionParcelMusic'); }, items: [
        { key: 'parcelMusicEnabled', kind: 'toggle',
          label: function () { return t('settings.parcelMusicEnabled'); } },
        { key: 'parcelMusicVolume', label: function () { return t('settings.volume'); }, kind: 'range', unit: '%' }
      ] }
    ] }
  ];
  const DEFAULT_CATEGORY = CATEGORIES[0].id;

  let activeCategory = DEFAULT_CATEGORY;
  let query = '';       // what the search field holds; any text shows matches from every category
  let sections = [];    // the built sections: { el, keys }
  let activeTab = DEFAULT_TAB;
  const loaded = { about: false, help: false, license: false, readme: false, privacy: false };
  const rendered = {}; // per-control state, keyed by setting: { item, input, valueEl, row }
  let aboutInfo = null; // cached app_about payload, kept around for the Copy-all button
  let memTimer = null;  // refreshes the memory figure every 5s while About is open

  function invoke(cmd) {
    if (typeof BeeBridge === 'undefined' || typeof BeeBridge.invoke !== 'function') {
      return Promise.reject(new Error(t('updater.bridgeUnavailable')));
    }
    return BeeBridge.invoke(cmd);
  }

  function openExternal(url) {
    const raw = String(url || '').trim();
    if (!raw) return;
    if (typeof BeeSlurl !== 'undefined' && typeof BeeSlurl.openExternalUrl === 'function') {
      BeeSlurl.openExternalUrl(raw);
      return;
    }
    try {
      if (window.__TAURI__ && window.__TAURI__.opener &&
          typeof window.__TAURI__.opener.openUrl === 'function') {
        window.__TAURI__.opener.openUrl(raw);
        return;
      }
    } catch (_e) { /* fall through to window.open */ }
    window.open(raw, '_blank', 'noopener,noreferrer');
  }

  // --- Preference controls ---------------------------------------------------

  function schemaOf(key) {
    return (typeof BeeSettings !== 'undefined' && BeeSettings.SCHEMA && BeeSettings.SCHEMA[key]) || {};
  }

  function formatValue(item, value) {
    if (!item.unit) return String(value);
    if (item.unit === '%') return t('units.percent', { value: value });
    if (item.unit === 'm') return t('units.metres', { value: value });
    return String(value) + ' ' + item.unit;
  }

  // Lower case with the accents off, so a word typed without them still
  // finds its setting. The few letters that do not come apart into a letter
  // and a mark get their plain form by hand.
  const PLAIN_LETTERS = {
    '\u0142': 'l', '\u00f8': 'o', '\u0111': 'd', '\u00df': 'ss',
    '\u00e6': 'ae', '\u0153': 'oe', '\u0131': 'i'
  };

  function fold(text) {
    return String(text === undefined || text === null ? '' : text)
      .toLowerCase()
      .normalize('NFD')
      .replace(/[\u0300-\u036f]/g, '')
      .replace(/[\u0142\u00f8\u0111\u00df\u00e6\u0153\u0131]/g, function (c) { return PLAIN_LETTERS[c]; });
  }

  // What a search finds a control by: its label, the choices of a fixed
  // list, its section and its category.
  function searchText(cat, group, item) {
    const parts = [item.label(), group.section(), cat.label()];
    const options = typeof item.options === 'function' ? item.options() : item.options;
    (options || []).forEach(function (opt) { parts.push(opt[1]); });
    return fold(parts.join(' '));
  }

  // The settings on the page, in page order: those of one category, or -
  // while the search field holds something - those of every category that
  // carry each word typed.
  function visibleKeys(text, categoryId) {
    const words = fold(text).split(/\s+/).filter(Boolean);
    const keys = [];
    CATEGORIES.forEach(function (cat) {
      if (!words.length && cat.id !== categoryId) return;
      cat.groups.forEach(function (group) {
        group.items.forEach(function (item) {
          if (words.length) {
            const hay = searchText(cat, group, item);
            if (!words.every(function (word) { return hay.indexOf(word) !== -1; })) return;
          }
          keys.push(item.key);
        });
      });
    });
    return keys;
  }

  // The page's plan as plain data (ids, wording, keys), for the tests.
  function layout() {
    return CATEGORIES.map(function (cat) {
      return {
        id: cat.id,
        label: cat.label(),
        sections: cat.groups.map(function (group) {
          return {
            title: group.section(),
            keys: group.items.map(function (item) { return item.key; })
          };
        })
      };
    });
  }

  function buildRow(item) {
    const id = 'set-' + item.key;
    const current = BeeSettings.get(item.key);

    if (item.kind === 'toggle') {
      // The row itself is the label, so a click or a tap anywhere on it
      // flips the switch.
      const row = document.createElement('label');
      row.className = 'settings-control settings-control--toggle';
      row.setAttribute('for', id);
      const text = document.createElement('span');
      text.className = 'settings-control__label';
      text.textContent = item.label();
      const input = document.createElement('input');
      input.type = 'checkbox';
      input.id = id;
      input.className = 'settings-switch';
      input.setAttribute('role', 'switch');
      input.checked = !!current;
      input.addEventListener('change', function () {
        BeeSettings.set(item.key, input.checked);
      });
      row.appendChild(text);
      row.appendChild(input);
      rendered[item.key] = { item: item, input: input, valueEl: null, row: row };
      return row;
    }

    const row = document.createElement('div');
    row.className = 'settings-control';
    const label = document.createElement('label');
    label.className = 'settings-control__label';
    label.textContent = item.label();
    label.setAttribute('for', id);

    if (item.kind === 'select') {
      const select = document.createElement('select');
      select.id = id;
      select.className = 'settings-control__select';
      const fill = function (options) {
        select.innerHTML = '';
        (options || []).forEach(function (opt) {
          const o = document.createElement('option');
          o.value = opt[0];
          o.textContent = opt[1];
          select.appendChild(o);
        });
        // A stored value the list doesn't know (an unplugged device) still
        // shows up, so the user can see and change it.
        if (current !== undefined && !Array.from(select.options).some(function (o) { return o.value === String(current); })) {
          const o = document.createElement('option');
          o.value = String(current);
          o.textContent = item.missingLabel
            ? item.missingLabel()
            : t('settings.savedChoiceUnavailable');
          select.appendChild(o);
        }
        select.value = String(current);
      };
      if (item.optionsFn) {
        fill([['', t('common.loading')]]);
        Promise.resolve(item.optionsFn()).then(fill).catch(function () {
          fill([['', t('voice.systemDefault')]]);
        });
      } else {
        // A list of translated labels is a function; the language list is
        // the plain array it always was.
        fill(typeof item.options === 'function' ? item.options() : item.options);
      }
      select.addEventListener('change', function () {
        BeeSettings.set(item.key, select.value);
      });
      row.classList.add('settings-control--select');
      row.appendChild(label);
      row.appendChild(select);
      rendered[item.key] = { item: item, input: select, valueEl: null, row: row };
    } else if (item.kind === 'range') {
      const spec = schemaOf(item.key);
      const input = document.createElement('input');
      input.type = 'range';
      input.id = id;
      input.className = 'settings-control__range';
      if (spec.min !== undefined) input.min = String(spec.min);
      if (spec.max !== undefined) input.max = String(spec.max);
      if (spec.step !== undefined) input.step = String(spec.step);
      input.value = String(current);
      const valueEl = document.createElement('span');
      valueEl.className = 'settings-control__value';
      valueEl.textContent = formatValue(item, current);
      input.addEventListener('input', function () {
        valueEl.textContent = formatValue(item, input.value);
        BeeSettings.set(item.key, input.value);
      });
      const head = document.createElement('div');
      head.className = 'settings-control__head';
      head.appendChild(label);
      head.appendChild(valueEl);
      row.classList.add('settings-control--stacked');
      row.appendChild(head);
      row.appendChild(input);
      rendered[item.key] = { item: item, input: input, valueEl: valueEl, row: row };
    }
    return row;
  }

  // The categories: a rail of buttons beside the page, and the same list as
  // one select where there is no room for a rail (the stylesheet shows one
  // or the other).
  function buildCategories() {
    const rail = document.getElementById('settings-cats');
    if (rail) {
      const active = document.activeElement as HTMLElement | null;
      const had = active && rail.contains(active) ? active.dataset.settingsCat : '';
      rail.innerHTML = '';
      CATEGORIES.forEach(function (cat) {
        const btn = document.createElement('button');
        btn.type = 'button';
        btn.className = 'settings-cat';
        btn.dataset.settingsCat = cat.id;
        btn.textContent = cat.label();
        btn.addEventListener('click', function () { setCategory(cat.id); });
        rail.appendChild(btn);
        if (had === cat.id) btn.focus();
      });
    }
    const select = document.getElementById('settings-cat-select') as HTMLSelectElement | null;
    if (select) {
      select.innerHTML = '';
      CATEGORIES.forEach(function (cat) {
        const o = document.createElement('option');
        o.value = cat.id;
        o.textContent = cat.label();
        select.appendChild(o);
      });
    }
  }

  function buildControls() {
    const root = document.getElementById('settings-controls');
    if (!root || typeof BeeSettings === 'undefined') return;
    // A rebuild (the tab opened again, another language) must not take the
    // focus away from the control in hand.
    const active = document.activeElement as HTMLElement | null;
    const focusId = active && root.contains(active) ? active.id : '';
    root.innerHTML = '';
    Object.keys(rendered).forEach(function (k) { delete rendered[k]; });
    sections = [];
    CATEGORIES.forEach(function (cat) {
      cat.groups.forEach(function (group) {
        const section = document.createElement('section');
        section.className = 'settings-group';
        const title = document.createElement('h3');
        title.className = 'settings-group__title';
        title.textContent = group.section();
        const card = document.createElement('div');
        card.className = 'settings-card';
        group.items.forEach(function (item) { card.appendChild(buildRow(item)); });
        section.appendChild(title);
        section.appendChild(card);
        root.appendChild(section);
        sections.push({ el: section, keys: group.items.map(function (item) { return item.key; }) });
      });
    });
    buildCategories();
    applyDependants();
    applyFilter();
    if (focusId) {
      const again = document.getElementById(focusId);
      if (again) again.focus();
    }
  }

  // A control that only matters while another setting is on is greyed out
  // with it; its own value is kept.
  function applyDependants() {
    if (typeof BeeSettings === 'undefined') return;
    Object.keys(rendered).forEach(function (key) {
      const entry = rendered[key];
      if (!entry.item.enabledBy) return;
      const off = !BeeSettings.get(entry.item.enabledBy);
      entry.input.disabled = off;
      entry.row.classList.toggle('settings-control--off', off);
    });
  }

  // Show what visibleKeys() names: rows, the sections that still hold one,
  // the category in view, and a line when a search finds nothing.
  function applyFilter() {
    const keys = visibleKeys(query, activeCategory);
    const shown = {};
    keys.forEach(function (key) { shown[key] = true; });
    sections.forEach(function (section) {
      let any = false;
      section.keys.forEach(function (key) {
        const on = shown[key] === true;
        if (rendered[key]) rendered[key].row.hidden = !on;
        if (on) any = true;
      });
      section.el.hidden = !any;
    });
    const searching = fold(query).trim() !== '';
    document.querySelectorAll<HTMLElement>('.settings-cat').forEach(function (btn) {
      const on = !searching && btn.dataset.settingsCat === activeCategory;
      btn.classList.toggle('settings-cat--active', on);
      if (on) btn.setAttribute('aria-current', 'true');
      else btn.removeAttribute('aria-current');
    });
    const select = document.getElementById('settings-cat-select') as HTMLSelectElement | null;
    if (select) {
      // While a search is on no category is in view, and the select says so.
      let searchOption = null;
      Array.from(select.options).forEach(function (o) { if (o.value === '') searchOption = o; });
      if (searching && !searchOption) {
        searchOption = document.createElement('option');
        searchOption.value = '';
        searchOption.textContent = t('common.search');
        select.insertBefore(searchOption, select.firstChild);
      } else if (!searching && searchOption) {
        select.removeChild(searchOption);
      }
      select.value = searching ? '' : activeCategory;
    }
    const none = document.getElementById('settings-search-none');
    if (none) none.hidden = keys.length > 0;
  }

  // Choosing a category ends a search: the page shows that category from
  // its top.
  function setCategory(id) {
    if (!CATEGORIES.some(function (cat) { return cat.id === id; })) return;
    activeCategory = id;
    query = '';
    const search = document.getElementById('settings-search') as HTMLInputElement | null;
    if (search) search.value = '';
    applyFilter();
    const pane = document.getElementById('settings-pane-prefs');
    if (pane) pane.scrollTop = 0;
  }

  function setQuery(text) {
    query = String(text || '');
    applyFilter();
  }

  // Mirror an external settings change (e.g. the top-bar theme toggle, or the
  // radar tab's own range control) back into our own controls.
  function syncControl(key) {
    const entry = rendered[key];
    if (!entry || typeof BeeSettings === 'undefined') return;
    const value = BeeSettings.get(key);
    const el = entry.input;
    if (el.type === 'checkbox') {
      if (el.checked !== !!value) el.checked = !!value;
    } else if (String(el.value) !== String(value)) {
      el.value = String(value);
      if (entry.valueEl) entry.valueEl.textContent = formatValue(entry.item, value);
    }
  }

  // --- About / License / README ---------------------------------------------

  function setText(id, text) {
    const el = document.getElementById(id);
    if (el) el.textContent = text;
  }

  function metaRow(dl, label, value) {
    if (value === undefined || value === null || value === '') return;
    const dt = document.createElement('dt');
    dt.textContent = label;
    const dd = document.createElement('dd');
    dd.textContent = String(value);
    dl.appendChild(dt);
    dl.appendChild(dd);
  }

  function fmtBuildDate(epoch) {
    const n = Number(epoch);
    if (!Number.isFinite(n) || n <= 0) return '';
    try { return new Date(n * 1000).toLocaleString(BeeI18n.dateLocale()); } catch (_e) { return ''; }
  }

  // "release (debug) · opt 3": the profile, then the flags that matter.
  function buildSummary(b) {
    const parts = [b.profile || t('about.profileUnknown')];
    if (b.debugAssertions) parts.push(t('about.debugAssertions'));
    if (b.optLevel) parts.push('· ' + t('about.optLevel', { level: b.optLevel }));
    return parts.join(' ');
  }

  // A byte count as a figure and its unit: GB from a gigabyte up, MB below.
  // Null when there is nothing usable.
  function bytesParts(n) {
    const b = Number(n);
    if (!Number.isFinite(b) || b <= 0) return null;
    const gb = b / (1024 * 1024 * 1024);
    if (gb >= 1) return { value: gb.toFixed(1), unit: 'GB' };
    return { value: (b / (1024 * 1024)).toFixed(0), unit: 'MB' };
  }

  function fmtBytes(n) {
    const p = bytesParts(n);
    if (!p) return '-';
    return p.unit === 'GB'
      ? t('units.gb', { value: p.value })
      : t('units.mb', { value: p.value });
  }

  function memText(used, total) {
    return t('about.memoryUsed', { used: fmtBytes(used), total: fmtBytes(total) });
  }

  // Refresh the used-memory figure every 5s while the About tab is open, and
  // quietly stop once the user has navigated away from the Settings tab.
  function updateMemory() {
    if (typeof BeeNavigation !== 'undefined' && typeof BeeNavigation.isTabActive === 'function' &&
        !BeeNavigation.isTabActive('settings')) {
      stopMemPoll();
      return;
    }
    invoke('app_memory').then(function (m) {
      if (!m) return;
      const cell = document.getElementById('about-mem');
      if (cell) cell.textContent = memText(m.used, m.total);
      const pcell = document.getElementById('about-mem-proc');
      if (pcell) pcell.textContent = fmtBytes(m.process);
    }).catch(function () {});
  }

  // The chat-log figure is fetched fresh on every About open: the files grow
  // while the app runs, so a one-time load would go stale.
  function updateChatLogUsage() {
    const cell = document.getElementById('about-chatlogs');
    if (!cell) return;
    if (typeof BeeTransport === 'undefined' || typeof BeeTransport.chatLogUsage !== 'function') {
      cell.textContent = '-';
      return;
    }
    cell.textContent = t('updater.checking');
    BeeTransport.chatLogUsage().then(function (u) {
      if (!u || !u.ok) {
        cell.textContent = '-';
        return;
      }
      const files = Number(u.files) || 0;
      let label = t('logs.noFiles');
      if (files) {
        label = t('logs.usage', { size: BeeLogReader.formatSize(u.bytes), count: files });
      }
      // A link into the log reader, where the files can be read, searched
      // and deleted.
      cell.innerHTML = '';
      const link = document.createElement('a');
      link.href = '#';
      link.className = 'settings-link';
      link.textContent = label;
      link.title = t('logs.manageTitle');
      link.addEventListener('click', function (e) {
        e.preventDefault();
        BeeLogReader.open();
      });
      cell.appendChild(link);
      // The folder path is spelled out (a hover tooltip is useless on touch).
      if (u.path) {
        const p = document.createElement('div');
        p.className = 'about-chatlogs__path';
        p.textContent = String(u.path);
        cell.appendChild(p);
      }
    }).catch(function () {
      cell.textContent = '-';
    });
  }

  function startMemPoll() {
    if (memTimer) return;
    memTimer = window.setInterval(updateMemory, 5000);
  }

  function stopMemPoll() {
    if (memTimer) { window.clearInterval(memTimer); memTimer = null; }
  }

  function linkCell(parent, label, url) {
    if (!parent) return;
    parent.innerHTML = '';
    if (!url) {
      parent.textContent = '-';
      return;
    }
    const link = document.createElement('a');
    link.href = url;
    link.className = 'settings-link';
    link.textContent = label || url;
    link.addEventListener('click', function (e) {
      e.preventDefault();
      openExternal(url);
    });
    parent.appendChild(link);
  }

  function linkToSettingsTab(parent, label, tab) {
    if (!parent) return;
    parent.innerHTML = '';
    const link = document.createElement('a');
    link.href = '#';
    link.className = 'settings-link';
    link.textContent = label;
    link.addEventListener('click', function (e) {
      e.preventDefault();
      setTab(tab);
    });
    parent.appendChild(link);
  }

  function loadAbout() {
    if (loaded.about) return;
    loaded.about = true;
    invoke('app_about').then(function (info) {
      aboutInfo = info || {};
      renderAbout(aboutInfo);
    }).catch(function () {
      loaded.about = false; // clear the flag so a later open can retry
      setText('about-catchphrase', t('about.loadFailed'));
    });
  }

  // Paint the About pane from the core's payload. The lines the core wrote
  // (edition, catchphrase, disclaimer, dedication) arrive with their keys, so
  // they follow the UI language like everything else here.
  function renderAbout(data) {
    setText('about-name', data.name || t('about.appName'));
    // The Google Play build announces itself under the name (the core
    // knows which binary this is).
    const nameEl = document.getElementById('about-name');
    const edition = BeeI18n.field(data, 'edition');
    if (nameEl && edition) {
      const span = document.createElement('span');
      span.className = 'about-name__edition';
      span.textContent = edition;
      nameEl.appendChild(span);
    }
    setText('about-catchphrase', BeeI18n.field(data, 'catchphrase'));
    setText('about-version', data.displayVersion || '');
    setText('about-disclaimer', BeeI18n.field(data, 'disclaimer'));
    setText('about-dedication', BeeI18n.field(data, 'dedication'));
    const contact = document.getElementById('about-contact');
    if (contact) {
      contact.innerHTML = '';
      const person = data.contact || {};
      if (person.agentId) {
        const link = document.createElement('a');
        link.href = '#';
        link.className = 'settings-link';
        link.textContent = person.label || person.agentId;
        link.title = t('about.openProfile');
        link.addEventListener('click', function (e) {
          e.preventDefault();
          if (typeof BeeProfile !== 'undefined' && BeeProfile.openAvatar) {
            BeeProfile.openAvatar(person.agentId);
          }
        });
        contact.appendChild(link);
      } else {
        contact.textContent = '-';
      }
    }
    const support = data.support || {};
    const supportEl = document.getElementById('about-support');
    if (supportEl) {
      supportEl.innerHTML = '';
      if (support.issues) {
        linkCell(supportEl, t('about.githubIssues'), support.issues);
      } else {
        supportEl.textContent = '-';
      }
      if (support.discussions) {
        if (supportEl.childNodes.length) supportEl.appendChild(document.createTextNode(' · '));
        const link = document.createElement('a');
        link.href = support.discussions;
        link.className = 'settings-link';
        link.textContent = t('about.discussions');
        link.addEventListener('click', function (e) {
          e.preventDefault();
          openExternal(support.discussions);
        });
        supportEl.appendChild(link);
      }
    }
    linkToSettingsTab(document.getElementById('about-privacy'), t('about.privacyPolicy'), 'privacy');
    linkCell(document.getElementById('about-source'), t('about.sourceCode'), data.sourceUrl || data.homepage);
    const b = data.build || {};
    const updateBtn = document.getElementById('about-check-update');
    if (updateBtn && typeof BeeUpdater !== 'undefined' && BeeUpdater.available) {
      BeeUpdater.available().then(function (canUpdate) {
        updateBtn.hidden = !canUpdate;
      });
    }
    const buildDl = document.getElementById('about-build');
    if (buildDl) {
      buildDl.innerHTML = '';
      metaRow(buildDl, t('about.build'), buildSummary(b));
      metaRow(buildDl, t('about.lto'), b.lto ? t('about.enabled') : t('about.disabled'));
      metaRow(buildDl, t('about.built'), fmtBuildDate(b.buildEpoch));
      metaRow(buildDl, t('about.compiler'), b.rustc);
      metaRow(buildDl, t('about.target'), b.target);
      if (b.host && b.host !== b.target) metaRow(buildDl, t('about.buildHost'), b.host);
    }
    const s = data.system || {};
    const sysDl = document.getElementById('about-system');
    if (sysDl) {
      sysDl.innerHTML = '';
      metaRow(sysDl, t('about.os'), s.osVersion || s.os);
      metaRow(sysDl, t('about.architecture'), s.arch);
      if (s.cpus) metaRow(sysDl, t('about.logicalCpus'), s.cpus);
      // Memory rows get stable ids so the 5s poll can update just the values in place.
      const dt = document.createElement('dt');
      dt.textContent = t('about.memory');
      const dd = document.createElement('dd');
      dd.id = 'about-mem';
      dd.textContent = memText(s.memUsed, s.memTotal);
      sysDl.appendChild(dt);
      sysDl.appendChild(dd);
      const dtp = document.createElement('dt');
      dtp.textContent = t('about.minibeeMemory');
      const ddp = document.createElement('dd');
      ddp.id = 'about-mem-proc';
      ddp.textContent = fmtBytes(s.memProcess);
      sysDl.appendChild(dtp);
      sysDl.appendChild(ddp);
    }
  }

  // --- Packages tab: what this build was compiled from ------------------------

  let packages = null;

  async function fetchPackages() {
    if (packages) return packages;
    const res = await BeeBridge.invoke('app_packages');
    if (!res || !res.ok) throw new Error('unavailable');
    packages = {
      rust: res.rust || [],
      node: res.node || [],
      templateVersion: res.templateVersion || ''
    };
    return packages;
  }

  function templateCredit() {
    if (!packages) return '';
    return packages.templateVersion
      ? t('packages.templateCreditVersion', { version: packages.templateVersion })
      : t('packages.templateCredit');
  }

  // "Label: value" and "Heading:" lines of the Copy all text.
  function copyLine(label, value) {
    return t('about.copyLine', { label: label, value: value });
  }

  function copyHeading(title) {
    return t('about.copyHeading', { title: title });
  }

  function packagesText() {
    if (!packages) return '';
    const section = function (title, rows) {
      const out = [copyHeading(t('packages.sectionCount', { title: title, count: rows.length }))];
      rows.forEach(function (p) { out.push('  ' + p.name + ' ' + p.version); });
      return out;
    };
    return [copyHeading(t('settings.packages')), templateCredit(), '']
      .concat(section(t('packages.buildTools'), packages.node))
      .concat([''])
      .concat(section(t('packages.rustCrates'), packages.rust))
      .join('\n');
  }

  async function loadPackages() {
    const el = document.getElementById('settings-packages');
    if (!el || el.dataset.ready === '1') return;
    try {
      await fetchPackages();
    } catch (_e) {
      el.textContent = t('packages.unavailable');
      return;
    }
    el.dataset.ready = '1';
    renderPackages(el);
  }

  function renderPackages(el) {
    const note = document.getElementById('settings-packages-note');
    if (note) {
      note.textContent = templateCredit() + ' ' +
        t('packages.note');
    }
    el.innerHTML = '';
    const section = function (title, rows) {
      const head = document.createElement('div');
      head.className = 'packages-list__head';
      head.textContent = t('packages.sectionCount', { title: title, count: rows.length });
      el.appendChild(head);
      rows.forEach(function (p) {
        const row = document.createElement('div');
        row.className = 'packages-list__row';
        const name = document.createElement('span');
        name.className = 'packages-list__name';
        name.textContent = p.name;
        const ver = document.createElement('span');
        ver.className = 'packages-list__version';
        ver.textContent = p.version;
        row.appendChild(name);
        row.appendChild(ver);
        el.appendChild(row);
      });
    };
    // The short list first: the build tools fit on a screen, the crates run
    // to hundreds of rows and would bury them.
    section(t('packages.buildTools'), packages.node);
    section(t('packages.rustCrates'), packages.rust);
  }

  function fallbackCopy(text, done) {
    try {
      const ta = document.createElement('textarea');
      ta.value = text;
      ta.style.position = 'fixed';
      ta.style.opacity = '0';
      document.body.appendChild(ta);
      ta.focus();
      ta.select();
      const ok = document.execCommand('copy');
      document.body.removeChild(ta);
      done(!!ok);
    } catch (_e) { done(false); }
  }

  // The clipboard gets what the About tab shows, in the same words, plus the
  // package list: the details a bug report needs.
  async function copyAbout() {
    // The copy carries the full package list too; fetch it if the Packages
    // tab was never opened. A copy without it still beats no copy.
    try { await fetchPackages(); } catch (_e) { /* list stays absent */ }
    const d = aboutInfo || {};
    const b = d.build || {};
    const s = d.system || {};
    const display = d.displayVersion || '';
    const edition = BeeI18n.field(d, 'edition');
    const lines = [
      (d.name || t('about.appName')) + (display ? ' ' + display : '') +
        (edition ? ' (' + edition + ')' : ''),
      d.channel ? copyLine(t('about.channel'), d.channel) : '',
      BeeI18n.field(d, 'disclaimer'),
      BeeI18n.field(d, 'catchphrase'),
      BeeI18n.field(d, 'dedication'),
      copyLine(t('about.author'), d.author || ''),
      d.homepage ? copyLine(t('about.homepage'), d.homepage) : '',
      d.support && d.support.issues ? copyLine(t('about.support'), d.support.issues) : '',
      copyLine(t('settings.privacy'), t('about.privacyBundled')),
      '',
      copyLine(t('about.build'), buildSummary(b)),
      copyLine(t('about.lto'), b.lto ? t('about.enabled') : t('about.disabled')),
      copyLine(t('about.built'), fmtBuildDate(b.buildEpoch)),
      copyLine(t('about.compiler'), b.rustc || ''),
      copyLine(t('about.target'), b.target || ''),
      (b.host && b.host !== b.target) ? copyLine(t('about.buildHost'), b.host) : '',
      '',
      copyLine(t('about.os'), (s.osVersion || s.os || '') + ' (' + (s.arch || '') + ')'),
      s.cpus ? copyLine(t('about.logicalCpus'), s.cpus) : '',
      (s.memTotal ? copyLine(t('about.memory'), memText(s.memUsed, s.memTotal)) : ''),
      (s.memProcess ? copyLine(t('about.minibeeMemory'), fmtBytes(s.memProcess)) : '')
    ].filter(function (l) { return l !== ''; });
    let text = lines.join('\n');
    const pk = packagesText();
    if (pk) text += '\n\n' + pk;
    const done = function (ok) {
      setText('about-copy-status', ok ? t('about.copied') : t('profile.copyFailed'));
      window.setTimeout(function () { setText('about-copy-status', ''); }, 2500);
    };
    if (navigator.clipboard && navigator.clipboard.writeText) {
      navigator.clipboard.writeText(text).then(function () { done(true); })
        .catch(function () { fallbackCopy(text, done); });
    } else {
      fallbackCopy(text, done);
    }
  }

  // The tab's name for a document the core serves, for the failure line.
  function docLabel(name) {
    if (name === 'help') return t('settings.help');
    if (name === 'privacy') return t('settings.privacy');
    if (name === 'license') return t('settings.license');
    return 'README';
  }

  function loadDoc(name, cmd, targetId) {
    if (loaded[name]) return;
    loaded[name] = true;
    const target = document.getElementById(targetId);
    if (target) target.textContent = t('common.loading');
    invoke(cmd).then(function (result) {
      const text = result && typeof result.text === 'string' ? result.text : '';
      if (target) target.textContent = text || t('settings.noContent');
    }).catch(function () {
      loaded[name] = false; // clear the flag so the next open retries
      if (target) target.textContent = t('settings.docLoadFailed', { name: docLabel(name) });
    });
  }

  // --- Subtabs ---------------------------------------------------------------

  function setTab(tab) {
    activeTab = PANES[tab] ? tab : DEFAULT_TAB;
    document.querySelectorAll<HTMLElement>('.settings-tab').forEach(function (btn) {
      const on = btn.dataset.settingsTab === activeTab;
      btn.classList.toggle('settings-tab--active', on);
      btn.setAttribute('aria-selected', on ? 'true' : 'false');
    });
    Object.keys(PANES).forEach(function (key) {
      const pane = document.getElementById(PANES[key]);
      if (pane) pane.hidden = key !== activeTab;
    });
    stopMemPoll();
    if (activeTab === 'about') { loadAbout(); startMemPoll(); updateChatLogUsage(); }
    else if (activeTab === 'packages') void loadPackages();
    else if (activeTab === 'help') loadDoc('help', 'app_help', 'settings-help');
    else if (activeTab === 'privacy') loadDoc('privacy', 'app_privacy', 'settings-privacy');
    else if (activeTab === 'readme') loadDoc('readme', 'app_readme', 'settings-readme');
    else if (activeTab === 'license') loadDoc('license', 'app_license', 'settings-license');
  }

  function activate() {
    // Rebuild the controls every time, in case the schema-backed values changed.
    buildControls();
    setTab(activeTab);
  }

  function init() {
    document.querySelectorAll<HTMLElement>('.settings-tab').forEach(function (btn) {
      btn.addEventListener('click', function () {
        setTab(btn.dataset.settingsTab || DEFAULT_TAB);
      });
    });
    const copyBtn = document.getElementById('about-copy');
    if (copyBtn) copyBtn.addEventListener('click', copyAbout);
    // Files deleted in the log reader change the figure the About tab shows.
    BeeLogReader.onDeleted(updateChatLogUsage);
    const updateBtn = document.getElementById('about-check-update');
    if (updateBtn) {
      updateBtn.addEventListener('click', function () {
        if (typeof BeeUpdater === 'undefined' || !BeeUpdater.checkManual) return;
        BeeUpdater.checkManual(document.getElementById('about-update-status'));
      });
    }
    const search = document.getElementById('settings-search') as HTMLInputElement | null;
    if (search) {
      search.addEventListener('input', function () { setQuery(search.value); });
    }
    const catSelect = document.getElementById('settings-cat-select') as HTMLSelectElement | null;
    if (catSelect) {
      catSelect.addEventListener('change', function () {
        if (catSelect.value) setCategory(catSelect.value);
      });
    }
    buildControls();
    if (typeof BeeSettings !== 'undefined' && typeof BeeSettings.onChange === 'function') {
      BeeSettings.onChange(function (key) {
        syncControl(key);
        applyDependants();
      });
    }
    // A language switch: the controls are rebuilt in the new words, and the
    // panes painted once from data already fetched (About, Packages) are
    // painted again from that data.
    BeeI18n.onChange(function () {
      buildControls();
      if (aboutInfo) renderAbout(aboutInfo);
      if (activeTab === 'about') updateChatLogUsage();
      const pk = document.getElementById('settings-packages');
      if (pk && pk.dataset.ready === '1' && packages) renderPackages(pk);
    });
  }

  return {
    init: init,
    activate: activate,
    layout: layout,
    visibleKeys: visibleKeys,
    fold: fold
  };
})();
