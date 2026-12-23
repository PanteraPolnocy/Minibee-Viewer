/**
 * Full-screen teleport lock. While a teleport is running, a centered modal
 * with a progress bar covers the UI, and its backdrop blocks interaction
 * underneath. It opens on teleport start/progress and closes on finish,
 * failure, or disconnect, with a safety timeout so the screen can never stay
 * locked forever. While the grid leaves the trip the traveller's to call off
 * - the core says so with the start and with every progress note - the lock
 * carries a Cancel button.
 */
const BeeTeleportProgress = (function () {
  'use strict';

  const t = BeeI18n.t;

  const MAX_MS = 120000; // mirrors the sim's teleport timeout; lets the lock release itself
  const STAGE = { requesting: 8, request: 8, starting: 25, start: 25, teleporting: 55, arriving: 92, arrive: 92 };
  // How long Cancel stays deaf after it comes up: a key or a tap that was
  // already on its way to whatever was on screen before calls nothing off.
  const ARM_MS = 600;

  let timeoutTimer = null;
  let closeTimer = null;
  let cancellable = false; // the core's last word on this trip
  let cancelling = false;  // a cancel is on its way to the core
  let arrived = false;     // the trip is over: nothing is left to call off
  let armedAt = 0;

  function el(id) { return document.getElementById(id); }

  function humanize(message) {
    const key = String(message || '').toLowerCase();
    if (!key || key.indexOf('request') >= 0) return t('teleport.progressRequesting');
    if (key.indexOf('start') >= 0) return t('teleport.progressStarting');
    if (key.indexOf('arriv') >= 0) return t('teleport.progressArriving');
    // Anything else the sim reports (e.g. "resolving", "downloading") passes straight through.
    return message.charAt(0).toUpperCase() + message.slice(1) + '...';
  }

  function percentFor(message) {
    const key = String(message || '').toLowerCase();
    if (STAGE[key] !== undefined) return STAGE[key];
    if (key.indexOf('request') >= 0) return 8;
    if (key.indexOf('start') >= 0) return 25;
    if (key.indexOf('arriv') >= 0) return 92;
    return 55;
  }

  function setProgress(message, pct?) {
    const bar = el('teleport-progress-bar');
    const label = el('teleport-progress-label');
    if (bar) bar.style.width = (pct !== undefined ? pct : percentFor(message)) + '%';
    if (label) label.textContent = humanize(message);
  }

  // Cancel as the trip stands now. It is there only while the core says the
  // trip may be called off. At the arrival it keeps its place, greyed out,
  // for the moment the lock still shows, so that nothing jumps.
  function renderCancel() {
    const btn = el('teleport-progress-cancel') as HTMLButtonElement | null;
    if (!btn) return;
    const wasHidden = btn.hidden;
    btn.hidden = !cancellable;
    btn.disabled = !cancellable || cancelling || arrived;
    if (wasHidden && !btn.hidden) {
      armedAt = Date.now() + ARM_MS;
      // A television's pad presses only what has the focus, and from the
      // lock's own box no arrow leads to a button inside it.
      if (!btn.disabled && typeof BeeRemoteNav !== 'undefined' && BeeRemoteNav.isEnabled()) {
        btn.focus({ preventScroll: true });
      }
    }
  }

  function requestCancel() {
    const btn = el('teleport-progress-cancel') as HTMLButtonElement | null;
    if (!btn || btn.hidden || btn.disabled) return;
    if (Date.now() < armedAt) return;
    cancelling = true;
    renderCancel();
    // Sent: the bridge tells every listener that the trip was called off,
    // this lock among them, and it closes. Not sent: the trip goes on, and
    // so may another try.
    const unsent = function () {
      cancelling = false;
      renderCancel();
    };
    BeeTransport.cancelTeleport().then(function (sent) { if (!sent) unsent(); }, unsent);
  }

  function open(message, mayCancel?) {
    const dialog = el('teleport-progress-dialog') as HTMLDialogElement | null;
    if (!dialog) return;
    if (closeTimer) { clearTimeout(closeTimer); closeTimer = null; }
    setProgress(message);
    arrived = false;
    if (!dialog.open && typeof dialog.showModal === 'function') {
      // The lock comes up with nothing in it to take the focus: Cancel is
      // not what a key meant for the page behind it should land on.
      cancellable = false;
      cancelling = false;
      renderCancel();
      try { dialog.showModal(); } catch (_e) { /* already open, so ignore */ }
    }
    cancellable = !!mayCancel;
    renderCancel();
    if (timeoutTimer) clearTimeout(timeoutTimer);
    timeoutTimer = setTimeout(close, MAX_MS);
  }

  function finish() {
    const dialog = el('teleport-progress-dialog') as HTMLDialogElement | null;
    if (!dialog || !dialog.open) { close(); return; }
    setProgress('arriving', 100);
    arrived = true;
    renderCancel();
    if (timeoutTimer) { clearTimeout(timeoutTimer); timeoutTimer = null; }
    if (closeTimer) clearTimeout(closeTimer);
    closeTimer = setTimeout(close, 450);
  }

  function close() {
    if (timeoutTimer) { clearTimeout(timeoutTimer); timeoutTimer = null; }
    if (closeTimer) { clearTimeout(closeTimer); closeTimer = null; }
    cancellable = false;
    cancelling = false;
    arrived = false;
    renderCancel();
    const dialog = el('teleport-progress-dialog') as HTMLDialogElement | null;
    if (dialog && dialog.open) BeeUtils.dismissDialog(dialog);
  }

  function init() {
    const dialog = el('teleport-progress-dialog') as HTMLDialogElement | null;
    // Hold the lock open: Escape must not dismiss it - only finish, failure, Cancel or the timeout should.
    if (dialog) dialog.addEventListener('cancel', function (e) { e.preventDefault(); });
    const cancel = el('teleport-progress-cancel');
    if (cancel) {
      cancel.addEventListener('click', requestCancel);
      // A key held down since before the lock opened repeats into whatever
      // has the focus: only a fresh press calls the trip off.
      cancel.addEventListener('keydown', function (e) { if (e.repeat) e.preventDefault(); });
    }

    if (typeof BeeTransport === 'undefined') return;
    BeeTransport.on('teleport-started', function (data) { open('starting', data && data.canCancel); });
    BeeTransport.on('teleport-progress', function (data) { open(data && data.message, data && data.canCancel); });
    BeeTransport.on('teleport-finish', finish);
    BeeTransport.on('teleport-failed', close);
    BeeTransport.on('teleport-cancelled', close);
    BeeTransport.on('session-lost', close);
    BeeTransport.on('disconnected', close);
    if (typeof BeeState !== 'undefined' && BeeState.on) BeeState.on('reset', close);
  }

  return {
    init: init,
    begin: open,
    finish: finish,
    close: close
  };
})();
