// =============================================================================
// platform/pluto/bridge.js — injected into every page the web view loads.
//
// Connects pluto.tv to the Rust app over wry's IPC, with the same contract
// as platform/youtube/bridge.js (see src/platform/mod.rs):
//
//   JS  -> Rust : window.ipc.postMessage(JSON string)   (see src/bridge.rs)
//   Rust -> JS  : window.__appBridge.run(name, ...args)  (see src/player.rs)
//
// HOW IT FINDS THE PLAYER
//   Pluto's player (Paramount's "avia" player) mounts a plain <video> inside
//   div#alwaysOnPlayerContainer, so the commands use the standard
//   HTMLMediaElement API and the player's controls follow its events.
//
// WHAT COUNTS AS "PLAYING MEDIA"
//   * Live TV: /<region>/watch/live-tv/ and /<region>/watch/live-tv/<id>/.
//     The guide marks the playing channel's row with data-playing="true";
//     its header link is labelled "Channel <name>" and its first tile holds
//     the programme on now.
//   * On demand: /<region>/movies/<id>/... and /<region>/shows/<id>/...
//     once a video plays; the title is the page's <h1>.
//   <region> is "us", "ca", "gb_ie", "latam", ... (Pluto's own paths).
//
// PAGE ELEMENTS USED (as of 2026-12; class names carry build hashes, so
// only attributes and class-name prefixes are relied on)
//   [data-epg-row-id][data-playing="true"]         the playing channel's row
//   a[aria-label^="Channel "]                      its name, in the label
//   [data-playing="true"] [class*="tileHeading"] > span   the programme title
//
// NEXT / PREVIOUS
//   Live TV: the channel below / above in the guide (channel up / down).
//   On demand: not supported (there is no queue).
// =============================================================================
(() => {
  'use strict';

  // Only in the top-level Pluto document, not in iframes (ads, embeds).
  if (window.top !== window) return;
  const host = location.hostname;
  if (host !== 'pluto.tv' && !host.endsWith('.pluto.tv')) return;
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

  // "/us/watch/live-tv/28681/" -> region "us", channel "28681" (optional).
  const LIVE_PATH_RE = /^\/([a-z_]+)\/watch\/live-tv\/(?:(\d+)\/?)?$/i;
  // "/us/movies/5682dadc92d1e55146410105/" -> region, kind, id.
  const ON_DEMAND_PATH_RE = /^\/([a-z_]+)\/(movies|shows)\/([0-9a-f]{24})(?:\/|$)/i;

  /** `{ kind: 'live' | 'onDemand', region, id }` on a playable page, else null. */
  const page = () => {
    const live = LIVE_PATH_RE.exec(location.pathname);
    if (live) return { kind: 'live', region: live[1], id: live[2] ?? null };
    const onDemand = ON_DEMAND_PATH_RE.exec(location.pathname);
    if (onDemand) return { kind: 'onDemand', region: onDemand[1], id: onDemand[3] };
    return null;
  };

  // ---------------------------------------------------------------------------
  // The player and the guide.
  // ---------------------------------------------------------------------------
  const video = () =>
    document.querySelector('#alwaysOnPlayerContainer video') ?? document.querySelector('video');
  const isPaused = () => video()?.paused ?? true;

  /** The guide's channel rows, top to bottom (only those rendered). */
  const channelRows = () => [...document.querySelectorAll('[data-epg-row-id]')];
  const playingRow = () => document.querySelector('[data-epg-row-id][data-playing="true"]');

  /** Switch to the channel `step` rows below (+1) or above (-1) the playing one. */
  const changeChannel = (step) => {
    const rows = channelRows();
    const index = rows.indexOf(playingRow());
    if (index < 0) return;
    const target = rows[index + step];
    target?.querySelector('a[href*="/watch/live-tv/"]')?.click();
  };

  // ---------------------------------------------------------------------------
  // Commands Rust can invoke (names fixed by src/player.rs).
  // ---------------------------------------------------------------------------
  // play() returns a promise that rejects when autoplay is refused; there
  // is nothing to do about it here.
  const play = () => video()?.play()?.catch(() => {});
  const pause = () => video()?.pause();
  const isLivePage = () => page()?.kind === 'live';

  const commands = {
    play,
    pause,
    togglePlay: () => (isPaused() ? play() : pause()),

    next: () => isLivePage() && changeChannel(1),
    previous: () => isLivePage() && changeChannel(-1),

    seekBy: (seconds) => {
      const v = video();
      if (!v || isLivePage() || !Number.isFinite(v.duration)) return;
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
  // What is playing. Checked once a second; a message is only sent when
  // something changed.
  // ---------------------------------------------------------------------------
  const clean = (s) => s?.replace(/\s+/g, ' ').trim() ?? '';

  /** The playing channel and programme, from the guide. */
  const liveMedia = (where) => {
    const row = playingRow();
    if (!row) return null;
    const id = row.getAttribute('data-epg-row-id');
    const label = row.querySelector('a[aria-label^="Channel "]')?.getAttribute('aria-label');
    const channel = clean(label?.slice('Channel '.length));
    const title = clean(
      // The heading's first <span> only: the button beside it holds a
      // hidden screen-reader hint ("Press Enter to tune to channel...").
      row.querySelector('[data-playing="true"] [class*="tileHeading"] > span')?.textContent,
    );
    if (!id || !channel) return null;
    return {
      id,
      title: title || channel,
      channel,
      url: `https://pluto.tv/${where.region}/watch/live-tv/${id}/`,
      durationSeconds: null,
      isLive: true,
    };
  };

  /** A movie or episode playing on its own page. */
  const onDemandMedia = (where, v) => {
    const title = clean(document.querySelector('h1')?.textContent);
    if (!title) return null;
    return {
      id: where.id,
      title,
      channel: 'Pluto TV',
      // Without the query or #hash, so resuming opens the title itself.
      url: `https://pluto.tv${location.pathname}`,
      durationSeconds: Number.isFinite(v.duration) && v.duration > 0 ? v.duration : null,
      isLive: false,
    };
  };

  const currentMedia = () => {
    const where = page();
    const v = video();
    if (!where || !v) return null;
    return where.kind === 'live' ? liveMedia(where) : onDemandMedia(where, v);
  };

  let lastMediaKey = null;
  let lastPaused = null;
  const check = () => {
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
