// =============================================================================
// platform/kick/bridge.js — injected into every page the web view loads.
//
// Connects kick.com to the Rust app over wry's IPC, with the same contract
// as platform/youtube/bridge.js (see src/platform/mod.rs):
//
//   JS  -> Rust : window.ipc.postMessage(JSON string)   (see src/bridge.rs)
//   Rust -> JS  : window.__appBridge.run(name, ...args)  (see src/player.rs)
//
// HOW IT FINDS THE PLAYER
//   Kick plays live streams and past broadcasts in a plain <video
//   id="video-player"> (fed by Media Source Extensions), so the commands use
//   the standard HTMLMediaElement API. Kick's own controls listen to the
//   element's events and stay in sync. The page also holds a second, hidden
//   <video> for ads (static.kick.com/ads/...); it is never touched.
//
// WHAT COUNTS AS "PLAYING MEDIA"
//   Only watch pages: a live channel (/<slug>), a past broadcast
//   (/<slug>/videos/<uuid>) or a clip (/<slug>/clips/clip_<id>). The muted
//   preview on the front page is ignored. All three use the same player and
//   page elements.
//
// PAGE ELEMENTS USED (as of 2026-12; Kick marks them with data-testid)
//   [data-testid="livestream-title"]  stream or broadcast title (full text in
//                                     its `title` attribute when present)
//   [data-testid="channel-username"]  the channel's display name
//
// NOT SUPPORTED ON KICK: next / previous (there is no queue). Seeking only
// works on past broadcasts and clips, not live streams. The 18+ notice on
// mature streams is left for the viewer to answer.
// =============================================================================
(() => {
  'use strict';

  // Only in the top-level Kick document, not in iframes (ads, embeds).
  if (window.top !== window) return;
  const host = location.hostname;
  if (host !== 'kick.com' && !host.endsWith('.kick.com')) return;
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
  // Which page are we on?
  // ---------------------------------------------------------------------------

  // First path segments that are Kick pages, not channel slugs.
  const RESERVED = new Set([
    'browse', 'categories', 'category', 'following', 'search', 'settings', 'dashboard',
    'video', 'videos', 'clips', 'events', 'subscriptions', 'wallet', 'login', 'signup',
    'auth', 'popout', 'terms-of-service', 'privacy-policy', 'community-guidelines',
    'dmca-policy', 'contact', 'careers', 'help', 'kick-studio',
  ]);
  const SLUG_RE = /^[a-zA-Z0-9_-]{2,25}$/;
  const UUID_RE = /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/i;
  // "clip_01KWZ9HNZS5V7BF1JG7AGCE0FV": "clip_" and a 26-character ULID.
  const CLIP_RE = /^clip_[0-9a-z]{26}$/i;

  /** `{ kind: 'live' | 'vod' | 'clip', id, url }` for watch pages, else null. */
  const watchPage = () => {
    const parts = location.pathname.split('/').filter(Boolean);
    const slug = (parts[0] ?? '').toLowerCase();
    if (!SLUG_RE.test(slug) || RESERVED.has(slug)) return null;
    if (parts.length === 1) {
      return { kind: 'live', id: slug, url: `https://kick.com/${slug}` };
    }
    if (parts.length === 3 && parts[1] === 'videos' && UUID_RE.test(parts[2])) {
      return { kind: 'vod', id: parts[2], url: `https://kick.com/${slug}/videos/${parts[2]}` };
    }
    if (parts.length === 3 && parts[1] === 'clips' && CLIP_RE.test(parts[2])) {
      return { kind: 'clip', id: parts[2], url: `https://kick.com/${slug}/clips/${parts[2]}` };
    }
    return null;
  };

  // ---------------------------------------------------------------------------
  // The player.
  // ---------------------------------------------------------------------------
  const video = () => document.querySelector('video#video-player');
  const isPaused = () => video()?.paused ?? true;

  // ---------------------------------------------------------------------------
  // Commands Rust can invoke (names fixed by src/player.rs).
  // ---------------------------------------------------------------------------
  const play = () => {
    // play() returns a promise that rejects when autoplay is refused;
    // there is nothing to do about it here.
    video()?.play()?.catch(() => {});
  };
  const pause = () => video()?.pause();

  const commands = {
    play,
    pause,
    togglePlay: () => (isPaused() ? play() : pause()),

    // Kick has no queue.
    next: () => {},
    previous: () => {},

    // Past broadcasts and clips only; a live stream's duration is Infinity.
    seekBy: (seconds) => {
      const v = video();
      if (!v || !Number.isFinite(v.duration)) return;
      v.currentTime = Math.min(v.duration, Math.max(0, v.currentTime + seconds));
    },

    setVolume: (volume) => {
      const v = video();
      if (!v) return;
      v.volume = Math.min(1, Math.max(0, volume / 100));
      if (volume > 0) v.muted = false;
    },
    toggleMute: () => {
      const v = video();
      if (v) v.muted = !v.muted;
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
  // What is playing. Checked once a second and after each in-app navigation;
  // a message is only sent when something changed.
  // ---------------------------------------------------------------------------

  /** Visible text with React's &nbsp; spacers turned back into plain spaces. */
  const text = (el) => el?.textContent?.replace(/\s+/g, ' ').trim() ?? '';

  // Kick is a single-page app: after a click to another channel the old
  // title and name stay on screen for a moment. Media is only reported once
  // the new page has had this long to render.
  const SETTLE_MS = 1500;
  let lastHref = location.href;
  let hrefChangedAt = 0;

  const currentMedia = () => {
    const page = watchPage();
    const v = video();
    if (!page || !v || Date.now() - hrefChangedAt < SETTLE_MS) return null;

    const titleEl = document.querySelector('[data-testid="livestream-title"]');
    const title = titleEl?.getAttribute('title')?.trim() || text(titleEl);
    const channel = text(document.querySelector('[data-testid="channel-username"]'));
    if (!title || !channel) return null;

    const live = page.kind === 'live';
    return {
      id: page.id,
      title,
      channel,
      url: page.url,
      durationSeconds: !live && Number.isFinite(v.duration) && v.duration > 0 ? v.duration : null,
      isLive: live,
    };
  };

  let lastMediaKey = null;
  let lastPaused = null;
  const check = () => {
    if (location.href !== lastHref) {
      lastHref = location.href;
      hrefChangedAt = Date.now();
    }
    const media = currentMedia();
    const key = media ? `${media.id}\n${media.title}\n${media.channel}` : '';
    if (key !== lastMediaKey) {
      lastMediaKey = key;
      send('media-changed', { media });
    }
    if (media) {
      const paused = isPaused();
      if (paused !== lastPaused) {
        lastPaused = paused;
        send('play-state', { paused });
      }
    }
  };

  // `play` / `pause` do not bubble; listen in the capture phase.
  document.addEventListener('play', check, true);
  document.addEventListener('pause', check, true);

  // Fullscreen: Rust makes the native window follow (see the YouTube bridge).
  document.addEventListener('fullscreenchange', () => {
    send('fullscreen', { on: !!document.fullscreenElement });
  });

  setInterval(check, 1000);
  send('ready');
})();
