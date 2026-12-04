// =============================================================================
// platform/jellyfin/bridge.js — injected into every page the web view loads.
//
// Connects a Jellyfin server's web client to the Rust app over wry's IPC,
// with the same contract as platform/youtube/bridge.js (see
// src/platform/mod.rs):
//
//   JS  -> Rust : window.ipc.postMessage(JSON string)   (see src/bridge.rs)
//   Rust -> JS  : window.__appBridge.run(name, ...args)  (see src/player.rs)
//
// WHICH PAGES
//   A Jellyfin server has no fixed address, so this script cannot check the
//   host name like the other bridges. It recognises Jellyfin's web client by
//   <meta name="application-name" content="Jellyfin">. Rust only trusts
//   messages from the configured servers' addresses anyway.
//
//   Two small hooks must be in place before Jellyfin's own scripts run, so
//   they are installed on every page except the other sites' (whose bridges
//   live in platform/*/bridge.js). On a page that turns out not to be
//   Jellyfin they only pass calls through.
//
// HOW IT CONTROLS PLAYBACK
//   Jellyfin registers handlers for the browser's media session ("play",
//   "pause", "nexttrack", "previoustrack", "seekforward", "seekbackward",
//   ...), which drive its own playback manager, queue included. The hook on
//   navigator.mediaSession.setActionHandler keeps a copy of each handler, and
//   the commands call them, so Next / Previous follow Jellyfin's queue.
//   Volume and mute go to the <video> / <audio> element.
//
// HOW IT KNOWS WHAT IS PLAYING
//   Jellyfin's web client reports playback to its server with fetch():
//   POST Sessions/Playing (start), Sessions/Playing/Progress (with
//   IsPaused) and Sessions/Playing/Stopped, each with the ItemId in a JSON
//   body. The hook on window.fetch reads those bodies (and passes every
//   request on unchanged); the item's name, series or artist then come from
//   the page's own signed-in API client, window.ApiClient.getItem().
// =============================================================================
(() => {
  'use strict';

  if (window.top !== window) return;
  if (!/^https?:$/.test(location.protocol)) return;
  // The other sites have their own bridges, and the app's own pages none.
  const host = location.hostname;
  const OTHER_SITES = [
    'youtube.com', 'youtu.be', 'twitch.tv', 'kick.com', 'rumble.com', 'pluto.tv', 'pandora.com',
    'iheart.com', 'seeburg1000.com',
  ];
  if (host === 'streamforge.localhost') return;
  if (OTHER_SITES.some((d) => host === d || host.endsWith(`.${d}`))) return;
  if (window.__appJellyfinHooks) return; // already installed for this document
  window.__appJellyfinHooks = true;

  // ---------------------------------------------------------------------------
  // Hooks (installed now, used once the page is known to be Jellyfin).
  // ---------------------------------------------------------------------------

  /** Jellyfin's media session handlers, by action name. */
  const actions = new Map();
  const session = navigator.mediaSession;
  if (session && typeof session.setActionHandler === 'function') {
    const setActionHandler = session.setActionHandler.bind(session);
    session.setActionHandler = (action, handler) => {
      if (typeof handler === 'function') actions.set(action, handler);
      else actions.delete(action);
      return setActionHandler(action, handler);
    };
  }

  // "…/Sessions/Playing", "…/Sessions/Playing/Progress", "…/Sessions/Playing/Stopped"
  const REPORT_RE = /\/Sessions\/Playing(\/Progress|\/Stopped)?(?:\?|$)/i;
  let onReport = null; // set once the page is known to be Jellyfin
  const fetch = window.fetch;
  window.fetch = function (input, init) {
    if (onReport) {
      try {
        const url = typeof input === 'string' ? input : input?.url;
        const match = url && REPORT_RE.exec(url);
        if (match && typeof init?.body === 'string') onReport(match[1] ?? '', JSON.parse(init.body));
      } catch (err) {
        console.warn('[app-bridge] could not read a playback report', err);
      }
    }
    return fetch.apply(this, arguments);
  };

  // ---------------------------------------------------------------------------
  // The bridge, once the document shows it is Jellyfin's web client.
  // ---------------------------------------------------------------------------
  const install = () => {
    if (!document.querySelector('meta[name="application-name"][content="Jellyfin"]')) return;
    if (window.__appBridge) return;

    /** Send a typed message to Rust. Shape must match `BridgeMessage` in src/bridge.rs. */
    const send = (type, payload = {}) => {
      try {
        window.ipc.postMessage(JSON.stringify({ type, ...payload }));
      } catch (err) {
        console.error('[app-bridge] postMessage failed', err);
      }
    };

    const element = () => document.querySelector('video, audio');
    const action = (name, details = {}) => {
      const handler = actions.get(name);
      if (handler) handler({ action: name, ...details });
      return !!handler;
    };

    let media = null; // what Rust was last told
    let paused = true;

    const setPaused = (value) => {
      if (value === paused) return;
      paused = value;
      if (media) send('play-state', { paused });
    };

    const commands = {
      play: () => action('play') || element()?.play()?.catch(() => {}),
      pause: () => action('pause') || element()?.pause(),
      togglePlay: () => (paused ? commands.play() : commands.pause()),
      next: () => action('nexttrack'),
      previous: () => action('previoustrack'),
      // Jellyfin's own skip lengths (set in its playback settings).
      seekBy: (seconds) => action(seconds < 0 ? 'seekbackward' : 'seekforward'),
      setVolume: (volume) => {
        const el = element();
        if (!el) return;
        el.volume = Math.min(1, Math.max(0, volume / 100));
        if (volume > 0) el.muted = false;
      },
      toggleMute: () => {
        const el = element();
        if (el) el.muted = !el.muted;
      },
    };

    window.__appBridge = {
      run(name, ...args) {
        const fn = commands[name];
        if (!fn) return console.warn('[app-bridge] unknown command', name);
        try {
          fn(...args);
        } catch (err) {
          console.error('[app-bridge] command failed', name, err);
        }
      },
    };

    /** "S1:E4 - Title" for episodes, the plain name otherwise. */
    const titleOf = (item) => {
      if (item.Type !== 'Episode' || item.IndexNumber == null) return item.Name;
      const season = item.ParentIndexNumber != null ? `S${item.ParentIndexNumber}:` : '';
      return `${season}E${item.IndexNumber} - ${item.Name}`;
    };

    // Look the item up with the page's own (signed-in) API client.
    let lookingUp = null;
    const announce = async (itemId) => {
      if (!itemId || itemId === media?.id || itemId === lookingUp) return;
      const api = window.ApiClient;
      if (!api) return;
      lookingUp = itemId;
      try {
        const item = await api.getItem(api.getCurrentUserId(), itemId);
        if (lookingUp !== itemId) return; // something else started meanwhile
        const serverId = encodeURIComponent(item.ServerId ?? '');
        media = {
          id: item.Id,
          title: titleOf(item),
          channel: item.SeriesName || item.AlbumArtist || item.Artists?.[0] || '',
          url: `${location.origin}/web/#/details?id=${encodeURIComponent(item.Id)}&serverId=${serverId}`,
          durationSeconds: item.RunTimeTicks ? item.RunTimeTicks / 1e7 : null,
          isLive: item.Type === 'TvChannel' || item.Type === 'LiveTvChannel',
        };
        send('media-changed', { media });
        send('play-state', { paused });
      } catch (err) {
        console.warn('[app-bridge] could not look up item', itemId, err);
      } finally {
        if (lookingUp === itemId) lookingUp = null;
      }
    };

    onReport = (kind, body) => {
      if (kind === '/Stopped') {
        if (media && body.ItemId === media.id) {
          media = null;
          paused = true;
          send('media-changed', { media: null });
        }
        return;
      }
      if (typeof body.IsPaused === 'boolean') setPaused(body.IsPaused);
      else if (kind === '') setPaused(false); // a start report
      announce(body.ItemId);
    };

    // The element's events are quicker than Jellyfin's progress reports.
    // `play` / `pause` do not bubble; listen in the capture phase.
    document.addEventListener('play', () => setPaused(false), true);
    document.addEventListener('pause', () => setPaused(true), true);

    // Fullscreen: Rust makes the native window follow (see the YouTube bridge).
    document.addEventListener('fullscreenchange', () => {
      send('fullscreen', { on: !!document.fullscreenElement });
    });

    send('ready');
  };

  if (document.readyState === 'loading') {
    document.addEventListener('DOMContentLoaded', install, { once: true });
  } else {
    install();
  }
})();
