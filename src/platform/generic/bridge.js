// =============================================================================
// platform/generic/bridge.js — the bridge of the sites added in config.json.
//
// Same contract as platform/youtube/bridge.js (see src/platform/mod.rs):
//
//   JS  -> Rust : window.ipc.postMessage(JSON string)   (see src/bridge.rs)
//   Rust -> JS  : window.__appBridge.run(name, ...args)  (see src/player.rs)
//
// It knows nothing about the site, so it works from what every page has:
//
// THE PLAYER
//   The <video> or <audio> element that played last, else the largest one
//   playing. Elements inside shadow roots or iframes are not seen.
//
// WHAT IS PLAYING
//   The Media Session metadata the page set (title, artist), else the page
//   title and the site's name. A video counts once it has played, so muted
//   previews that never start are ignored. Live = no finite duration.
//
// NEXT / PREVIOUS
//   The handlers the page gave the Media Session ("nexttrack",
//   "previoustrack"), which this script sees because it runs before the
//   page's own scripts. Without one, Previous goes back a page and Next
//   does nothing.
//
// The site's domain and name are written in below by src/platform/mod.rs,
// as JSON strings.
// =============================================================================
(() => {
  'use strict';

  // Only in the site's top-level document, not in iframes (ads, embeds).
  if (window.top !== window) return;
  const DOMAIN = __SITE_DOMAIN__;
  const NAME = __SITE_NAME__;
  const host = location.hostname;
  if (host !== DOMAIN && !host.endsWith(`.${DOMAIN}`)) return;
  if (window.__appBridge) return; // already installed for this document

  /** Send a typed message to Rust. Shape must match `BridgeMessage` in src/bridge.rs. */
  const send = (type, payload = {}) => {
    try {
      window.ipc.postMessage(JSON.stringify({ type, ...payload }));
    } catch (err) {
      console.error('[app-bridge] postMessage failed', err);
    }
  };

  // ---------------------------------------------------------------------------
  // The Media Session handlers the page sets, kept for Next and Previous.
  // ---------------------------------------------------------------------------
  const sessionHandlers = new Map();
  const session = navigator.mediaSession;
  if (session && typeof session.setActionHandler === 'function') {
    const setActionHandler = session.setActionHandler.bind(session);
    session.setActionHandler = (action, handler) => {
      if (handler) sessionHandlers.set(action, handler);
      else sessionHandlers.delete(action);
      return setActionHandler(action, handler);
    };
  }
  /** Run the page's handler for `action`; false when it set none. */
  const runSessionAction = (action) => {
    const handler = sessionHandlers.get(action);
    if (!handler) return false;
    handler({ action });
    return true;
  };

  // ---------------------------------------------------------------------------
  // The player.
  // ---------------------------------------------------------------------------
  // Elements that have played at least once; a WeakSet lets removed ones go.
  const started = new WeakSet();
  let lastPlayed = null;

  const area = (el) => el.offsetWidth * el.offsetHeight;
  const media = () => {
    if (lastPlayed?.isConnected) return lastPlayed;
    const playing = [...document.querySelectorAll('video, audio')].filter((el) => !el.paused);
    return playing.sort((a, b) => area(b) - area(a))[0] ?? null;
  };
  const isPaused = () => media()?.paused ?? true;

  const play = () => {
    if (runSessionAction('play')) return;
    // play() returns a promise that rejects when autoplay is refused;
    // there is nothing to do about it here.
    media()?.play()?.catch(() => {});
  };
  const pause = () => {
    if (!runSessionAction('pause')) media()?.pause();
  };

  const commands = {
    play,
    pause,
    togglePlay: () => (isPaused() ? play() : pause()),
    next: () => runSessionAction('nexttrack'),
    previous: () => runSessionAction('previoustrack') || history.back(),

    seekBy: (seconds) => {
      const el = media();
      if (!el || !Number.isFinite(el.duration)) return;
      el.currentTime = Math.min(el.duration, Math.max(0, el.currentTime + seconds));
    },

    setVolume: (volume) => {
      const el = media();
      if (!el) return;
      el.volume = Math.min(1, Math.max(0, volume / 100));
      if (volume > 0) el.muted = false;
    },
    toggleMute: () => {
      const el = media();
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

  // ---------------------------------------------------------------------------
  // What is playing. Checked once a second; a message is only sent when
  // something changed.
  // ---------------------------------------------------------------------------
  const currentMedia = () => {
    const el = media();
    if (!el || !started.has(el)) return null;
    const meta = session?.metadata;
    const url = location.href.split('#')[0];
    const live = !Number.isFinite(el.duration);
    return {
      id: url,
      title: meta?.title || document.title || url,
      channel: meta?.artist || meta?.album || NAME,
      url,
      durationSeconds: !live && el.duration > 0 ? el.duration : null,
      isLive: live,
    };
  };

  let lastMediaKey = null;
  let lastPaused = null;
  const check = () => {
    const now = currentMedia();
    const key = now ? `${now.id}\n${now.title}\n${now.channel}` : '';
    if (key !== lastMediaKey) {
      lastMediaKey = key;
      send('media-changed', { media: now });
    }
    if (now) {
      const paused = isPaused();
      if (paused !== lastPaused) {
        lastPaused = paused;
        send('play-state', { paused });
      }
    }
  };

  // `play` / `pause` do not bubble; listen in the capture phase.
  document.addEventListener('play', (event) => {
    if (event.target instanceof HTMLMediaElement) {
      started.add(event.target);
      lastPlayed = event.target;
    }
    check();
  }, true);
  document.addEventListener('pause', check, true);

  // Fullscreen: Rust makes the native window follow (see the YouTube bridge).
  document.addEventListener('fullscreenchange', () => {
    send('fullscreen', { on: !!document.fullscreenElement });
  });

  setInterval(check, 1000);
  send('ready');
})();
