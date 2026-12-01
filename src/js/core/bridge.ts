/**
 * Talks to the native backend over Tauri IPC (`window.__TAURI__.core.invoke`).
 */
const BeeBridge = (function () {
  'use strict';

  function tauri() {
    return (typeof window !== 'undefined' && window.__TAURI__) ? window.__TAURI__ : null;
  }

  function isTauri() {
    const t = tauri();
    return !!(t && t.core && typeof t.core.invoke === 'function');
  }

  // Everything the core sends - a command's result, an event's payload - is
  // put in the UI language on the way in: the lines it wrote come with their
  // key (BeeI18n.localize), so no consumer has to ask.
  function invoke(cmd: string, args?: Record<string, unknown>): Promise<any> {
    const t = tauri();
    if (!t || !t.core || typeof t.core.invoke !== 'function') {
      // A developer running the page in a plain browser; never seen in the app.
      return Promise.reject(new Error('Minibee backend unavailable - run the Minibee app (Tauri), not a browser.'));
    }
    return t.core.invoke(cmd, args || {}).then(BeeI18n.localize);
  }

  /** Subscribe to a backend event. Resolves to a function you call to unlisten. */
  function listen(event: string, handler: (payload: any) => void): Promise<() => void> {
    const t = tauri();
    if (!t || !t.event || typeof t.event.listen !== 'function') {
      return Promise.resolve(function () {});
    }
    return t.event.listen(event, function (e) { handler(BeeI18n.localize(e.payload)); });
  }

  // --- Map and Destination Guide helpers ---

  function mapTile(level, gridX, gridY, server) {
    return invoke('bridge_map_tile', { level: Number(level) || 1, x: Number(gridX) || 0, y: Number(gridY) || 0, server: server || undefined });
  }
  function mapRegions(tiles) {
    return invoke('bridge_map_regions', { tiles: String(tiles || '') });
  }
  function mapRegion(gridX, gridY) {
    return invoke('bridge_map_region', { x: Number(gridX) || 0, y: Number(gridY) || 0 });
  }
  function regionByName(name) {
    return invoke('bridge_region_by_name', { name: String(name || '') });
  }
  function destinations(feed) {
    return invoke('bridge_destinations', { feed: String(feed || 'mobile') });
  }
  function version() {
    return invoke('bridge_version');
  }

  return {
    isTauri: isTauri,
    invoke: invoke,
    listen: listen,
    mapTile: mapTile,
    mapRegions: mapRegions,
    mapRegion: mapRegion,
    regionByName: regionByName,
    destinations: destinations,
    version: version
  };
})();
