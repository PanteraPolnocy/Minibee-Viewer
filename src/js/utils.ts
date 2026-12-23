/**
 * Shared helpers used throughout the Minibee Viewer.
 */
const BeeUtils = (function () {
  'use strict';

  const t = BeeI18n.t;

  function uuid() {
    if (typeof crypto !== 'undefined' && crypto.randomUUID) {
      return crypto.randomUUID();
    }
    if (typeof crypto !== 'undefined' && crypto.getRandomValues) {
      const bytes = new Uint8Array(16);
      crypto.getRandomValues(bytes);
      bytes[6] = (bytes[6] & 0x0f) | 0x40; // version 4
      bytes[8] = (bytes[8] & 0x3f) | 0x80; // variant 10
      const hex = Array.from(bytes, function (b) { return b.toString(16).padStart(2, '0'); }).join('');
      return (
        hex.slice(0, 8) + '-' +
        hex.slice(8, 12) + '-' +
        hex.slice(12, 16) + '-' +
        hex.slice(16, 20) + '-' +
        hex.slice(20)
      );
    }
    throw new Error('Secure random UUID generation is not available in this runtime.');
  }

  // Clock times follow the device while the UI is English, the UI language
  // otherwise (BeeI18n.dateLocale).
  function formatTime(date) {
    const d = date instanceof Date ? date : new Date(date);
    return d.toLocaleTimeString(BeeI18n.dateLocale(), { hour: '2-digit', minute: '2-digit' });
  }

  // The day, the short way a list shows it, with the year when it is not
  // this one. In figures only: in English the date follows the device's own
  // format, and a month's name would come out in the device's language.
  function formatDay(d) {
    const day: Intl.DateTimeFormatOptions = { day: 'numeric', month: 'numeric' };
    if (d.getFullYear() !== new Date().getFullYear()) day.year = 'numeric';
    return d.toLocaleDateString(BeeI18n.dateLocale(), day);
  }

  // The hour and minute, with the day in front when it is not today's: the
  // stamp of a message that may be days old (one kept while the account was
  // offline says when it was sent, not when it arrived).
  function formatStamp(date) {
    const d = date instanceof Date ? date : new Date(date);
    const now = new Date();
    if (isNaN(d.getTime())) return formatTime(d);
    const today = d.getFullYear() === now.getFullYear() && d.getMonth() === now.getMonth() &&
      d.getDate() === now.getDate();
    return today ? formatTime(d) : formatDay(d) + ' ' + formatTime(d);
  }

  function formatRelative(date) {
    const d = date instanceof Date ? date : new Date(date);
    const diff = Date.now() - d.getTime();
    if (diff < 60000) return t('time.now');
    if (diff < 3600000) return t('time.minutesShort', { count: Math.floor(diff / 60000) });
    if (diff < 86400000) return t('time.hoursShort', { count: Math.floor(diff / 3600000) });
    // A day or more ago: the day says more than an hour of some other day.
    return isNaN(diff) ? formatTime(d) : formatDay(d);
  }

  function initials(name) {
    if (!name) return '?';
    const parts = String(name).trim().split(/\s+/);
    if (parts.length === 1) return parts[0].slice(0, 2).toUpperCase();
    return (parts[0][0] + parts[parts.length - 1][0]).toUpperCase();
  }

  // Escapes a value so it's safe both as element text and inside quoted
  // attributes. The old textContent trick left " and ' intact, so any value
  // dropped into a double-quoted attribute could break right out of it.
  function escapeHtml(text) {
    return String(text == null ? '' : text)
      .replace(/&/g, '&amp;')
      .replace(/</g, '&lt;')
      .replace(/>/g, '&gt;')
      .replace(/"/g, '&quot;')
      .replace(/'/g, '&#39;');
  }

  function debounce(fn, ms) {
    let timer;
    return function (...args) {
      clearTimeout(timer);
      timer = setTimeout(() => fn.apply(this, args), ms);
    };
  }

  function clamp(n, min, max) {
    return Math.min(max, Math.max(min, n));
  }

  function bindAutoGrowTextarea(el, options) {
    if (!el || el.tagName !== 'TEXTAREA') return function () {};
    const maxRows = options && options.maxRows != null ? options.maxRows : 3;
    const submitOnEnter = !(options && options.submitOnEnter === false);

    function resize() {
      el.style.height = 'auto';
      const cs = window.getComputedStyle(el);
      const lineHeight = parseFloat(cs.lineHeight) || parseFloat(cs.fontSize) * 1.45;
      const padY = parseFloat(cs.paddingTop) + parseFloat(cs.paddingBottom);
      const borderY = parseFloat(cs.borderTopWidth) + parseFloat(cs.borderBottomWidth);
      const maxHeight = lineHeight * maxRows + padY + borderY;
      const next = Math.min(el.scrollHeight, maxHeight);
      el.style.height = next + 'px';
      el.style.overflowY = el.scrollHeight > maxHeight ? 'auto' : 'hidden';
    }

    el.addEventListener('input', resize);

    if (submitOnEnter) {
      el.addEventListener('keydown', function (e) {
        if (e.key === 'Enter' && !e.shiftKey) {
          e.preventDefault();
          const form = el.form;
          if (form && typeof form.requestSubmit === 'function') {
            form.requestSubmit();
          } else if (form) {
            form.dispatchEvent(new Event('submit', { bubbles: true, cancelable: true }));
          }
        }
      });
    }

    resize();
    return resize;
  }

  function xorSessionId(agentId, otherId) {
    const strip = (id) => id.replace(/-/g, '');
    const a = BigInt('0x' + strip(agentId));
    const b = BigInt('0x' + strip(otherId));
    const x = a ^ b;
    const hex = x.toString(16).padStart(32, '0');
    return [
      hex.slice(0, 8),
      hex.slice(8, 12),
      hex.slice(12, 16),
      hex.slice(16, 20),
      hex.slice(20, 32)
    ].join('-');
  }

  // A modal dialog is painted over everything that is not inside it, and
  // what lies outside it is out of a screen reader's reach as well. So a
  // toast shown while one is open goes inside the dialog on top, and the
  // toasts come back out when that dialog closes.
  let toastHome = null;

  // The dialog on top, if toasts can be shown inside it. Its backdrop covers
  // the window, so it is what the corner of the window lands on. A dialog
  // moved into place with a transform holds what is fixed inside it to its
  // own box, where toasts would lie over its buttons: under such a one they
  // stay on the page, dimmed by the backdrop but out of the way.
  function dialogForToasts() {
    const hit = document.elementFromPoint(0, 0);
    const dialog = hit ? hit.closest('dialog[open]') : null;
    return dialog && getComputedStyle(dialog).transform === 'none' ? dialog : null;
  }

  function seatToasts(container) {
    if (!toastHome) toastHome = container.parentNode;
    const seat = dialogForToasts() || toastHome;
    if (container.parentNode === seat) return;
    seat.appendChild(container);
    if (seat !== toastHome) {
      seat.addEventListener('close', function () { seatToasts(container); }, { once: true });
    }
  }

  function showToast(message: string, type?: string, duration?: number) {
    const container = document.getElementById('toast-container');
    if (!container) return;
    seatToasts(container);
    const el = document.createElement('div');
    el.className = 'toast' + (type ? ' toast--' + type : '');
    el.textContent = message;
    // A tap takes the message away at once - on a phone it lies over the
    // menu at the bottom of the screen until it goes - and means no more
    // than that to anything under it.
    el.addEventListener('click', function (e) {
      e.stopPropagation();
      el.remove();
    });
    container.appendChild(el);
    setTimeout(function () {
      el.remove();
    }, duration || 3200);
  }

  // --- persistent store ---
  // Everything the viewer remembers between runs lives in one JSON file next
  // to the chat logs (settings_load / settings_save on the Rust side), and
  // nowhere else: it survives a webview storage wipe and is shared by every
  // instance. Values are held in memory for synchronous reads; writes are
  // coalesced into snapshot pushes. Without a backend (plain-browser dev) the
  // store is memory-only and nothing persists.

  const store = new Map<string, any>();
  let storeLoaded = false;              // the file was read; from then on it is the authority
  let storeTrouble = '';                // the core's reason when the file could not be read at the start
  const storeDirty = new Set<string>(); // keys this instance changed since the last push
  let storeTimer = null;

  function storageGet(key, fallback) {
    const value = store.get(key);
    return value === undefined ? fallback : value;
  }

  function storageSet(key, value) {
    store.set(key, value);
    if (!storeLoaded) return;
    storeDirty.add(key);
    scheduleStoreFlush();
  }

  function storageRemove(key) {
    if (!store.delete(key) || !storeLoaded) return;
    storeDirty.add(key);
    scheduleStoreFlush();
  }

  function storageKeys() {
    return Array.from(store.keys());
  }

  function scheduleStoreFlush(delay?) {
    if (storeTimer) return;
    storeTimer = setTimeout(function () {
      storeTimer = null;
      void storageFlush();
    }, delay || 400);
  }

  // Push local changes to the file. It is re-read first and only the keys this
  // instance actually touched are overlaid, so two viewers running at once
  // don't wipe each other's writes. Flushes run one at a time - a save landing
  // between another flush's read and write would otherwise be lost.
  let storeFlushChain = Promise.resolve();
  function storageFlush() {
    storeFlushChain = storeFlushChain.then(pushDirtyKeys, pushDirtyKeys);
    return storeFlushChain;
  }

  async function pushDirtyKeys() {
    if (!storeLoaded || !storeDirty.size) return;
    const dirty = Array.from(storeDirty);
    storeDirty.clear();
    try {
      const resp = await BeeBridge.invoke('settings_load');
      const merged = resp && resp.settings;
      // An answer that holds no settings is no file read: nothing is saved over it.
      if (!merged || typeof merged !== 'object') throw new Error('settings_load');
      dirty.forEach(function (key) {
        if (store.has(key)) merged[key] = store.get(key);
        else delete merged[key];
      });
      await BeeBridge.invoke('settings_save', { settings: merged });
    } catch (_e) {
      // Put the keys back and try again in a while.
      dirty.forEach(function (key) { storeDirty.add(key); });
      scheduleStoreFlush(5000);
    }
  }

  // Load the file into memory, once, before anything reads a setting. A file
  // the core cannot read just now - another program holding it for a moment -
  // is asked for again a few times. Without it the store is memory-only for
  // this run and the file is left as it is: taking it for empty would have
  // the next change saved over everything in it.
  const STORE_LOAD_TRIES = 5;
  const STORE_LOAD_PAUSE_MS = 250;
  async function storageInit() {
    let resp = null;
    for (let tries = 1; ; tries += 1) {
      try {
        resp = await BeeBridge.invoke('settings_load');
        break;
      } catch (err) {
        // The core's refusals are its own lines, as strings; anything else
        // is no backend at all (plain-browser dev).
        if (typeof err !== 'string') return;
        if (tries >= STORE_LOAD_TRIES) {
          storeTrouble = err;
          return;
        }
        await new Promise(function (resolve) { setTimeout(resolve, STORE_LOAD_PAUSE_MS); });
      }
    }
    const disk = (resp && resp.settings && typeof resp.settings === 'object') ? resp.settings : {};
    Object.keys(disk).forEach(function (key) { store.set(key, disk[key]); });
    storeLoaded = true;
    // A backgrounded app can be killed without warning (Android especially),
    // so push pending changes whenever the page stops being visible.
    document.addEventListener('visibilitychange', function () {
      if (document.visibilityState === 'hidden') storageFlush();
    });
    window.addEventListener('beforeunload', function () { storageFlush(); });
  }

  // Why nothing is remembered in this run, said once: called when the page
  // has its words and can show a notice.
  const STORE_TROUBLE_SHOWN_MS = 12000;
  function storageReport() {
    const reason = errText(storeTrouble);
    storeTrouble = '';
    if (reason) showToast(reason, 'error', STORE_TROUBLE_SHOWN_MS);
  }

  // Should an in-progress edit survive a pane rebuild?
  //
  // Two conditions, and both have been got wrong here before. The field must
  // belong to the SAME subject - a container reused for another resident would
  // otherwise carry text across and file it against the wrong person - and it
  // must have actually been typed into. Inferring the latter by comparing the
  // field against the incoming value does not work: they also differ while the
  // value is still loading, which makes an untouched empty field look like a
  // draft and blanks the data as it arrives.
  function shouldPreserveDraft(oldSubjectId, newSubjectId, dirty) {
    const from = String(oldSubjectId || '');
    if (!from) return false;
    if (from !== String(newSubjectId || '')) return false;
    return dirty === true || dirty === '1';
  }

  function normUuid(id) {
    return String(id || '').toLowerCase().replace(/[{}]/g, '').trim();
  }

  // Parcel edit-gating (owner / owning-group member / Governor) and prim
  // capacity now live in the Rust parcel handler, which emits `canEdit` and
  // `primsTotal` on the parcel event, so we don't compute them here anymore.

  function formatSltTime(date) {
    const d = date instanceof Date ? date : new Date(date);
    const time = new Intl.DateTimeFormat('en-GB', {
      timeZone: 'America/Los_Angeles',
      hour: '2-digit',
      minute: '2-digit',
      hour12: false
    }).format(d);
    return time + ' SLT';
  }

  function formatLindenBalance(amount) {
    if (amount === null || amount === undefined || Number.isNaN(amount)) {
      return 'L$ -';
    }
    const n = Math.trunc(amount);
    const sign = n < 0 ? '-' : '';
    return 'L$ ' + sign + BeeI18n.formatNumber(Math.abs(n));
  }

  const UUID_RE = /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/i;
  function isUuid(s) {
    return UUID_RE.test(String(s || '').trim());
  }

  function agentNameLines(agent) {
    // A bare UUID isn't a display name. Buddies and radar entries arrive with
    // only an id (name === the UUID) until GetDisplayNames resolves them, so we
    // treat any UUID-valued field as absent instead of rendering the raw key.
    const clean = function (v) { const s = String(v || '').trim(); return isUuid(s) ? '' : s; };
    const displayName = clean(agent && agent.displayName);
    const userName = clean(agent && (agent.userName || agent.legacyName));
    const fallback = clean(agent && agent.name);
    const title = displayName || userName || fallback || '?';
    let subtitle = '';
    if (displayName && userName && displayName.toLowerCase() !== userName.toLowerCase()) {
      subtitle = userName;
    }
    return { title: title, subtitle: subtitle };
  }

  // Reliably close a modal <dialog>. When closed programmatically, WebView2 can
  // leave the dialog painted until the next input event, so we pull focus out
  // of it and force a reflow to make it disappear on the first click.
  function dismissDialog(dialog) {
    if (!dialog) return;
    try { if (dialog.open) dialog.close(); } catch (_e) { /* safe to ignore */ }
    if (dialog.open) dialog.open = false;
    // Toasts shown inside it stay on screen: they move on at once, without
    // waiting for the dialog to say that it has closed.
    const toasts = document.getElementById('toast-container');
    if (toasts) seatToasts(toasts);
    if (document.activeElement && dialog.contains(document.activeElement)) {
      try { (document.activeElement as HTMLElement).blur(); } catch (_e) { /* safe to ignore */ }
    }
    const prevDisplay = dialog.style.display;
    dialog.style.display = 'none';
    void dialog.offsetHeight;
    dialog.style.display = prevDisplay;
  }

  // One dialog element serves every confirm and prompt, so requests that
  // overlap (a voice-call invite landing while "Remove friend?" is open, the
  // chat-log question while the updater asks) are queued: each waits for the
  // previous answer instead of sharing the buttons - and the answer.
  let confirmChain: Promise<any> = Promise.resolve();
  function queueConfirm(o) {
    const run = confirmChain.then(function () { return confirmCore(o); });
    confirmChain = run.then(function () {}, function () {});
    return run;
  }

  // How long a question somebody else raised stays deaf to its accepting
  // button (see `fromOutside` below).
  const ARM_MS = 600;

  // The dialog itself; resolves { ok, value, choice } with the input's text
  // and the list's pick captured at the moment of the answer (the element is
  // reused right after).
  //
  // `fromOutside` marks a question somebody else raised - a call ringing in -
  // which lands on a user who is in the middle of something else. It starts
  // on the declining button, and for a moment does not hear the accepting
  // one, so a key or a click that was already on its way to whatever was on
  // screen before accepts nothing.
  function confirmCore(options) {
    const o = options || {};
    const fromOutside = !!o.fromOutside;
    return new Promise<{ ok: boolean; value: string; choice: string }>(function (resolve) {
      const dialog = document.getElementById('confirm-dialog') as HTMLDialogElement | null;
      if (!dialog || typeof dialog.showModal !== 'function') {
        const ok = typeof window !== 'undefined' && window.confirm
          ? window.confirm(o.message || t('dialog.areYouSure')) : true;
        resolve({ ok: ok, value: '', choice: '' });
        return;
      }
      const titleEl = document.getElementById('confirm-title');
      const msgEl = document.getElementById('confirm-message');
      const okBtn = document.getElementById('confirm-ok');
      const cancelBtn = document.getElementById('confirm-cancel');
      const inputWrap = document.getElementById('confirm-input-wrap');
      const inputEl = document.getElementById('confirm-input') as HTMLInputElement | null;
      const selectWrap = document.getElementById('confirm-select-wrap');
      const selectEl = document.getElementById('confirm-select') as HTMLSelectElement | null;
      const withInput = !!o.input;
      const choices = Array.isArray(o.choices) ? o.choices : [];
      const withChoices = choices.length > 0;
      if (titleEl) titleEl.textContent = o.title || t('dialog.pleaseConfirm');
      if (msgEl) msgEl.textContent = o.message || t('dialog.areYouSure');
      if (inputWrap) inputWrap.hidden = !withInput;
      if (inputEl && withInput) inputEl.value = o.inputValue || '';
      if (selectWrap) selectWrap.hidden = !withChoices;
      if (selectEl && withChoices) {
        selectEl.innerHTML = '';
        choices.forEach(function (c) {
          const opt = document.createElement('option');
          opt.value = String(c[0]);
          opt.textContent = String(c[1]);
          selectEl.appendChild(opt);
        });
        const wanted = o.choiceValue != null ? String(o.choiceValue) : String(choices[0][0]);
        selectEl.value = wanted;
        if (selectEl.value !== wanted) selectEl.value = String(choices[0][0]);
      }
      if (okBtn) {
        okBtn.textContent = o.confirmLabel || t('common.confirm');
        okBtn.classList.toggle('btn--danger', !!o.danger);
      }
      if (cancelBtn) {
        cancelBtn.textContent = o.cancelLabel || t('common.cancel');
        cancelBtn.hidden = !!o.hideCancel;
      }

      let settled = false;
      function done(result) {
        if (settled) return;
        settled = true;
        const value = inputEl && withInput ? inputEl.value : '';
        const choice = selectEl && withChoices ? selectEl.value : '';
        if (okBtn) okBtn.removeEventListener('click', onOk);
        if (cancelBtn) {
          cancelBtn.removeEventListener('click', onCancel);
          cancelBtn.hidden = false;
        }
        if (inputEl) inputEl.removeEventListener('keydown', onInputKey);
        if (inputWrap) inputWrap.hidden = true;
        if (selectWrap) selectWrap.hidden = true;
        dialog.removeEventListener('cancel', onDialogCancel);
        dismissDialog(dialog);
        resolve({ ok: result, value: value, choice: choice });
      }
      const armedAt = Date.now() + (fromOutside ? ARM_MS : 0);
      function onOk() { if (Date.now() >= armedAt) done(true); }
      function onCancel() { done(false); }
      function onDialogCancel(e) { e.preventDefault(); done(false); }
      function onInputKey(e) {
        if (e.key === 'Enter') { e.preventDefault(); onOk(); }
      }
      if (okBtn) okBtn.addEventListener('click', onOk);
      if (cancelBtn) cancelBtn.addEventListener('click', onCancel);
      if (inputEl && withInput) inputEl.addEventListener('keydown', onInputKey);
      dialog.addEventListener('cancel', onDialogCancel);
      try {
        dialog.showModal();
      } catch (_e) {
        // Already open somehow (older WebViews throw): treat as cancelled
        // rather than leaving the caller hanging.
        done(false);
        return;
      }
      if (withInput && inputEl) { inputEl.focus(); inputEl.select(); }
      else if (withChoices && selectEl) selectEl.focus();
      else if (fromOutside && cancelBtn && !cancelBtn.hidden) cancelBtn.focus();
      else if (okBtn) okBtn.focus();
    });
  }

  // Styled modal confirmation that resolves to a Promise<boolean>. Falls back
  // to the native confirm only when the dialog element isn't available.
  function confirmDialog(options) {
    return queueConfirm(options || {}).then(function (r) { return r.ok; });
  }

  // Styled replacement for window.prompt (which mobile WebViews don't show at
  // all): resolves to the entered string, or null when cancelled.
  function promptDialog(options) {
    const o = options || {};
    return queueConfirm({
      title: o.title, message: o.message, confirmLabel: o.confirmLabel || t('common.ok'),
      input: true, inputValue: o.value || ''
    }).then(function (r) { return r.ok ? r.value : null; });
  }

  // A pick from a short list ([value, label] pairs): resolves to the chosen
  // value, or null when dismissed. The list starts on `value`, else its
  // first entry.
  function chooseDialog(options) {
    const o = options || {};
    return queueConfirm({
      title: o.title, message: o.message, confirmLabel: o.confirmLabel || t('common.ok'),
      cancelLabel: o.cancelLabel, hideCancel: !!o.hideCancel,
      choices: o.choices, choiceValue: o.value
    }).then(function (r) { return r.ok ? r.choice : null; });
  }

  // The words for an error, in the UI language where the core gave them a
  // key. A command's rejection arrives as a bare string - plain, or the
  // `{ key, text, args }` line the core encodes (see BeeI18n.fromCore); a JS
  // Error carries .message. Every place that shows an error goes through
  // here, so nothing ever paints the raw encoding.
  function errText(err) {
    if (!err) return '';
    if (typeof err === 'string') return BeeI18n.fromCore(err);
    if (typeof err === 'object' && typeof err.key === 'string') return BeeI18n.fromCore(err);
    return err.message ? BeeI18n.fromCore(err.message) : '';
  }

  // Modal notice with a single OK button, for messages that must not be missed.
  function alertDialog(options) {
    const o = options || {};
    return confirmDialog({
      title: o.title, message: o.message,
      confirmLabel: o.confirmLabel || t('common.ok'), hideCancel: true
    });
  }

  return {
    uuid: uuid,
    dismissDialog: dismissDialog,
    confirm: confirmDialog,
    prompt: promptDialog,
    choose: chooseDialog,
    alert: alertDialog,
    errText: errText,
    formatTime: formatTime,
    formatStamp: formatStamp,
    formatSltTime: formatSltTime,
    formatLindenBalance: formatLindenBalance,
    formatRelative: formatRelative,
    initials: initials,
    agentNameLines: agentNameLines,
    isUuid: isUuid,
    normUuid: normUuid,
    shouldPreserveDraft: shouldPreserveDraft,
    escapeHtml: escapeHtml,
    debounce: debounce,
    clamp: clamp,
    bindAutoGrowTextarea: bindAutoGrowTextarea,
    xorSessionId: xorSessionId,
    showToast: showToast,
    storageGet: storageGet,
    storageSet: storageSet,
    storageRemove: storageRemove,
    storageKeys: storageKeys,
    storageInit: storageInit,
    storageReport: storageReport,
    storageFlush: storageFlush
  };
})();
