// =============================================================================
// platform/music/bridge.js — injected into every page the web view loads.
//
// Connects a music or radio site (Pandora, iHeartRadio) to the Rust app over
// wry's IPC, with the same contract as platform/youtube/bridge.js (see
// src/platform/mod.rs):
//
//   JS  -> Rust : window.ipc.postMessage(JSON string)   (see src/bridge.rs)
//   Rust -> JS  : window.__appBridge.run(name, ...args)  (see src/player.rs)
//
// One script serves every such site: these sites all have a player bar with
// a title, an artist and play / pause / skip buttons, so the bridge reads
// that bar and presses those buttons, as a listener would. Only the CSS
// selectors differ; they are in SITES below. Rust registers one copy per
// site and writes that site's key into the SITES lookup below (see
// `Platform::init_scripts`).
//
// Selectors as of 2026-12. Each site marks its player elements with test
// attributes (`data-qa`, `data-test`), which change less often than class
// names; when one stops matching, the tray just shows less.
// =============================================================================
(() => {
  'use strict';

  /**
   * Per site:
   *   domain      the site's registrable domain
   *   title       the playing track's title
   *   artist      its artist
   *   station     (optional) the station, used as the artist when there is none
   *   play/pause  separate buttons (shown one at a time), or
   *   toggle      one play/pause button
   *   next / previous (optional) skip buttons
   *   media       the <audio> / <video> element, for volume and paused state
   *   resume      (optional) a link whose address reopens what is playing
   *   live        (optional) true when the page's path matches this pattern
   */
  const SITES = {
    pandora: {
      domain: 'pandora.com',
      title: '[data-qa="mini_track_title"]',
      artist: '[data-qa="mini_track_artist_name"]',
      play: '[data-qa="play_button"]',
      pause: '[data-qa="pause_button"]',
      next: '[data-qa="skip_button"]',
      previous: '[data-qa="replay_button"]',
      media: 'audio',
    },
    iheartradio: {
      domain: 'iheart.com',
      title: '[data-test="player-container"] [data-test="title-link"]',
      artist: '[data-test="player-container"] [data-test="description-link"]',
      station: '[data-test="player-container"] [data-test="subtitle-link"]',
      toggle: '[data-test="player-play-button"]',
      media: 'video.jw-video, audio',
      resume: '[data-test="player-container"] [data-test="subtitle-link"]',
      live: '^/live/',
    },
  };

  const SITE = SITES['__SITE_ID__'];
  if (!SITE) return;
  // Only in the site's top-level document, not in iframes (ads, embeds).
  if (window.top !== window) return;
  const host = location.hostname;
  if (host !== SITE.domain && !host.endsWith(`.${SITE.domain}`)) return;
  if (window.__appBridge) return; // already installed for this document

  /** Send a typed message to Rust. Shape must match `BridgeMessage` in src/bridge.rs. */
  const send = (type, payload = {}) => {
    try {
      window.ipc.postMessage(JSON.stringify({ type, ...payload }));
    } catch (err) {
      console.error('[app-bridge] postMessage failed', err);
    }
  };

  const find = (selector) => (selector ? document.querySelector(selector) : null);
  const text = (selector) => find(selector)?.textContent?.replace(/\s+/g, ' ').trim() ?? '';
  const click = (selector) => find(selector)?.click();
  const media = () => find(SITE.media);

  /** Separate buttons: paused while the play button shows. Else the element. */
  const isPaused = () => {
    if (SITE.play && SITE.pause) return !find(SITE.pause);
    return media()?.paused ?? true;
  };

  // ---------------------------------------------------------------------------
  // Commands Rust can invoke (names fixed by src/player.rs).
  // ---------------------------------------------------------------------------
  const play = () => {
    if (!isPaused()) return;
    if (SITE.play) click(SITE.play);
    else click(SITE.toggle);
  };
  const pause = () => {
    if (isPaused()) return;
    if (SITE.pause) click(SITE.pause);
    else click(SITE.toggle);
  };

  const commands = {
    play,
    pause,
    togglePlay: () => (isPaused() ? play() : pause()),
    next: () => click(SITE.next),
    previous: () => click(SITE.previous),
    // Radio and these players' tracks are not seekable from outside.
    seekBy: () => {},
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
    const title = text(SITE.title);
    if (!title) return null;
    const channel = text(SITE.artist) || text(SITE.station);
    // The station's address when the site shows one, so resuming reopens
    // the station rather than a page about one song.
    const link = find(SITE.resume)?.href;
    return {
      id: `${channel}\n${title}`,
      title,
      channel,
      url: link || location.href,
      durationSeconds: null,
      isLive: SITE.live ? new RegExp(SITE.live).test(location.pathname) : false,
    };
  };

  let lastMediaKey = null;
  let lastPaused = null;
  const check = () => {
    const media = currentMedia();
    const key = media ? media.id : '';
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

  setInterval(check, 1000);
  send('ready');
})();
