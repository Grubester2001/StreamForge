// =============================================================================
// platform/rumble/bridge.js — injected into every page the web view loads.
//
// Connects rumble.com to the Rust app over wry's IPC, with the same contract
// as platform/youtube/bridge.js (see src/platform/mod.rs):
//
//   JS  -> Rust : window.ipc.postMessage(JSON string)   (see src/bridge.rs)
//   Rust -> JS  : window.__appBridge.run(name, ...args)  (see src/player.rs)
//
// HOW IT FINDS THE PLAYER
//   Rumble's player puts a plain <video> inside div#videoPlayer (or
//   div#theaterVideoPlayer in theatre mode), so the commands use the
//   standard HTMLMediaElement API and Rumble's controls follow its events.
//   The player also holds a second, hidden <video> with an .mp4 source for
//   the thumbnail preview shown while scrubbing; the first <video> in the
//   container is always the real one.
//
// AUTO-START
//   Uploads open paused behind a big play button, and Rumble loads no video
//   data until it is pressed. The bridge presses it once per video, so a
//   clicked video starts playing like a live stream does.
//
// WHAT COUNTS AS "PLAYING MEDIA"
//   Only video pages, rumble.com/v<id>-<slug>.html, which serve both
//   uploads and live streams. Channel pages and the front page are ignored.
//
// PAGE ELEMENTS USED (as of 2026-12)
//   .video-header-container h1                 the video or stream title
//   .media-by--a .media-heading-name           the channel name
//   .live-video-view-count-status-streaming    present while live
//   rum-videos-grid[collection="video.autoplay"] rum-video-thumbnail
//                                              the up-next list; each entry's
//                                              link is in its `url` attribute
//
// NEXT / PREVIOUS
//   Next opens the first entry of Rumble's up-next list (the video its own
//   autoplay would pick), skipping "boosted" entries, which are ads behind
//   an ad-server redirect. Previous goes back a page.
//
// Seeking only works on uploads, not live streams.
// =============================================================================
(() => {
  'use strict';

  // Only in the top-level Rumble document, not in iframes (ads, embeds).
  if (window.top !== window) return;
  const host = location.hostname;
  if (host !== 'rumble.com' && !host.endsWith('.rumble.com')) return;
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

  // "/v7iysyw-dry-fasting-and-holiday-eating.html" -> "v7iysyw"
  const VIDEO_PATH_RE = /^\/(v[a-z0-9]+)-[^/]*\.html$/i;

  /** `{ id, url }` on a video page, else null. */
  const videoPage = () => {
    const match = VIDEO_PATH_RE.exec(location.pathname);
    // The URL without its tracking query (?e9s=...), so resuming works.
    return match ? { id: match[1], url: `https://rumble.com${location.pathname}` } : null;
  };

  // ---------------------------------------------------------------------------
  // The player.
  // ---------------------------------------------------------------------------
  const video = () =>
    document.querySelector('#theaterVideoPlayer video') ??
    document.querySelector('#videoPlayer video');
  const isPaused = () => video()?.paused ?? true;
  const isLive = () => !!document.querySelector('.live-video-view-count-status-streaming');

  // ---------------------------------------------------------------------------
  // Commands Rust can invoke (names fixed by src/player.rs).
  // ---------------------------------------------------------------------------
  /** Rumble's big play button, while it is showing (before the first play). */
  const bigPlayButton = () => {
    const button = document.querySelector('#videoPlayer .bigPlayUI, #theaterVideoPlayer .bigPlayUI');
    return button && button.style.display !== 'none' ? button : null;
  };

  const play = () => {
    // Before the first play, Rumble has not loaded any video data: a bare
    // video.play() only flips `paused` and the picture never starts. Its
    // own play button starts the loading, so press that while it shows.
    const button = bigPlayButton();
    if (button) return button.click();
    // play() returns a promise that rejects when autoplay is refused;
    // there is nothing to do about it here.
    video()?.play()?.catch(() => {});
  };
  const pause = () => video()?.pause();

  /** The first video in Rumble's up-next list that is not an ad, or null. */
  const upNextUrl = () => {
    const entries = document.querySelectorAll(
      'rum-videos-grid[collection="video.autoplay"] rum-video-thumbnail',
    );
    for (const entry of entries) {
      if ((entry.getAttribute('hints') ?? '').includes('boosted')) continue;
      const href = entry.getAttribute('url');
      if (!href) continue;
      const url = new URL(href, location.href);
      // Only Rumble's own video pages (not an ad server's redirect).
      if (url.hostname === 'rumble.com' && VIDEO_PATH_RE.test(url.pathname)) return url.href;
    }
    return null;
  };

  const commands = {
    play,
    pause,
    togglePlay: () => (isPaused() ? play() : pause()),

    next: () => {
      const url = upNextUrl();
      if (url) location.assign(url);
    },
    previous: () => history.back(),

    seekBy: (seconds) => {
      const v = video();
      if (!v || isLive() || !Number.isFinite(v.duration)) return;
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
  const text = (sel) => document.querySelector(sel)?.textContent?.replace(/\s+/g, ' ').trim() ?? '';

  const currentMedia = () => {
    const page = videoPage();
    const v = video();
    if (!page || !v) return null;

    const title = text('.video-header-container h1');
    const channel = text('.media-by--a .media-heading-name');
    if (!title || !channel) return null;

    const live = isLive();
    return {
      id: page.id,
      title,
      channel,
      url: page.url,
      durationSeconds: !live && Number.isFinite(v.duration) && v.duration > 0 ? v.duration : null,
      isLive: live,
    };
  };

  // Uploads open paused behind Rumble's big play button (live streams start
  // by themselves), so press it for them. The button shows before the
  // player listens to it, so a press is repeated each check until the video
  // plays, for at most AUTO_START_TRIES checks. Each video is started only
  // once, so pausing it afterwards sticks.
  const AUTO_START_TRIES = 10;
  let autoStart = { id: null, tries: 0, done: false };
  const tryAutoStart = (media) => {
    if (media.id !== autoStart.id) autoStart = { id: media.id, tries: 0, done: media.isLive };
    if (autoStart.done) return;
    if (!isPaused() || autoStart.tries >= AUTO_START_TRIES) {
      autoStart.done = true;
      return;
    }
    if (!bigPlayButton()) return;
    autoStart.tries += 1;
    play();
  };

  let lastMediaKey = null;
  let lastPaused = null;
  const check = () => {
    const media = currentMedia();
    if (media) tryAutoStart(media);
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
