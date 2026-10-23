// =============================================================================
// platform/twitch/bridge.js — injected into every page the web view loads.
//
// Connects www.twitch.tv to the Rust app over wry's IPC, with the same
// contract as platform/youtube/bridge.js (see src/platform/mod.rs):
//
//   JS  -> Rust : window.ipc.postMessage(JSON string)   (see src/bridge.rs)
//   Rust -> JS  : window.__appBridge.run(name, ...args)  (see src/player.rs)
//
// HOW IT FINDS THE PLAYER
//   Twitch has no public player object on the page. Its React tree,
//   however, passes the real player (Amazon IVS) down as the
//   `mediaPlayerInstance` prop, about 20–25 levels above
//   `[data-a-target="video-player"]`. That object has play(), pause(),
//   setVolume(0..1), setMuted(), seekTo(), getPosition(), getDuration(),
//   isPaused(), isMuted() and getLoadedChannelLogin(). Twitch's own controls
//   listen to its events, so the on-screen UI stays in sync.
//
//   React internals are not a stable API. Every command therefore falls
//   back to clicking Twitch's own buttons or using the <video> element when
//   the instance cannot be found.
//
// WHAT COUNTS AS "PLAYING MEDIA"
//   Only watch pages: a live channel (/<login>), a past broadcast
//   (/videos/<id>) or a clip (/<login>/clip/<slug>, clips.twitch.tv/<slug>).
//   The muted preview on the front page and directory pages is ignored.
//
// NOT SUPPORTED ON TWITCH: next / previous (there is no queue). Seeking only
// works on past broadcasts and clips, not live streams.
//
// NOTE: like the YouTube bridge, never assign HTML strings (Trusted Types).
// =============================================================================
(() => {
  'use strict';

  // Only in the top-level Twitch document, not in iframes (ads, embeds).
  if (window.top !== window) return;
  const host = location.hostname;
  if (host !== 'twitch.tv' && !host.endsWith('.twitch.tv')) return;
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

  // First path segments that are Twitch pages, not channel names.
  const RESERVED = new Set([
    'directory', 'videos', 'settings', 'search', 'downloads', 'p', 'subscriptions',
    'inventory', 'drops', 'wallet', 'following', 'friends', 'messages', 'payments',
    'prime', 'turbo', 'jobs', 'store', 'bits', 'privacy', 'legal', 'login', 'signup',
    'logout', 'moderator', 'popout', 'team', 'u', 'broadcast', 'activate',
  ]);
  const LOGIN_RE = /^[a-zA-Z0-9_]{2,25}$/;

  /** `{ kind: 'live' | 'vod' | 'clip', id, url }` for watch pages, else null. */
  const watchPage = () => {
    const parts = location.pathname.split('/').filter(Boolean);
    if (location.hostname === 'clips.twitch.tv' && parts.length === 1) {
      return { kind: 'clip', id: parts[0], url: `https://clips.twitch.tv/${encodeURIComponent(parts[0])}` };
    }
    if (parts[0] === 'videos' && /^\d+$/.test(parts[1] ?? '')) {
      return { kind: 'vod', id: parts[1], url: `https://www.twitch.tv/videos/${parts[1]}` };
    }
    if (parts.length === 3 && parts[1] === 'clip' && LOGIN_RE.test(parts[0])) {
      return { kind: 'clip', id: parts[2], url: `https://www.twitch.tv/${parts[0]}/clip/${encodeURIComponent(parts[2])}` };
    }
    if (parts.length === 1 && LOGIN_RE.test(parts[0]) && !RESERVED.has(parts[0].toLowerCase())) {
      const login = parts[0].toLowerCase();
      return { kind: 'live', id: login, url: `https://www.twitch.tv/${login}` };
    }
    return null;
  };

  // ---------------------------------------------------------------------------
  // The player.
  // ---------------------------------------------------------------------------
  const playerElement = () => document.querySelector('[data-a-target="video-player"]');
  const video = () => playerElement()?.querySelector('video') ?? null;
  const button = (target) => document.querySelector(`[data-a-target="${target}"]`);

  /** Twitch's media player object, found through React's fiber tree. */
  const mediaPlayer = () => {
    const el = playerElement();
    if (!el) return null;
    const key = Object.keys(el).find((k) => k.startsWith('__reactFiber$') || k.startsWith('__reactInternalInstance$'));
    let node = key ? el[key] : null;
    for (let depth = 0; node && depth < 60; depth++, node = node.return) {
      const mp = node.memoizedProps?.mediaPlayerInstance;
      if (mp && typeof mp.isPaused === 'function') return mp;
    }
    return null;
  };

  const isPaused = () => mediaPlayer()?.isPaused() ?? video()?.paused ?? true;
  const isLive = () => {
    const duration = mediaPlayer()?.getDuration() ?? video()?.duration;
    return !Number.isFinite(duration);
  };

  // ---------------------------------------------------------------------------
  // Commands Rust can invoke (names fixed by src/player.rs).
  // ---------------------------------------------------------------------------
  const play = () => {
    const mp = mediaPlayer();
    if (mp) return mp.play();
    if (isPaused()) button('player-play-pause-button')?.click();
  };
  const pause = () => {
    const mp = mediaPlayer();
    if (mp) return mp.pause();
    if (!isPaused()) button('player-play-pause-button')?.click();
  };

  // Twitch's mute button, rather than mp.setMuted(): the player API does
  // not update Twitch's on-screen mute button or its saved setting.
  const toggleMute = () => {
    const btn = button('player-mute-unmute-button');
    if (btn) return btn.click();
    const mp = mediaPlayer();
    if (mp) mp.setMuted(!mp.isMuted());
  };

  const commands = {
    play,
    pause,
    togglePlay: () => (isPaused() ? play() : pause()),

    // Twitch has no queue.
    next: () => {},
    previous: () => {},

    // Past broadcasts and clips only; a live stream cannot be seeked.
    seekBy: (seconds) => {
      if (isLive()) return;
      const mp = mediaPlayer();
      if (mp) return mp.seekTo(Math.max(0, mp.getPosition() + seconds));
      const v = video();
      if (v) v.currentTime = Math.max(0, v.currentTime + seconds);
    },

    // Twitch plays audio through its own pipeline: `video.volume` is not the
    // real level, only the player's getVolume()/setVolume() (0..1) are.
    setVolume: (volume) => {
      const mp = mediaPlayer();
      if (!mp) return;
      mp.setVolume(volume / 100);
      if (volume > 0 && mp.isMuted()) toggleMute();
    },
    toggleMute,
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
  const text = (sel) => document.querySelector(sel)?.textContent?.trim() ?? '';
  // "Some title - Twitch" -> "Some title"
  const pageTitle = () => document.title.replace(/\s+-\s+Twitch$/, '').trim();

  const currentMedia = () => {
    const page = watchPage();
    if (!page || !video()) return null;
    const mp = mediaPlayer();
    const live = page.kind === 'live';

    // After switching channels the page briefly still shows the previous
    // stream; wait until the player has loaded the channel in the URL.
    const loaded = mp?.getLoadedChannelLogin?.();
    if (live && loaded && loaded.toLowerCase() !== page.id) return null;

    // Live: the stream title under the player. VODs and clips: the tab
    // title. A live page's tab title is just the channel name, so wait for
    // the stream title to render rather than briefly reporting that.
    // While a VOD loads, the tab title is just "Twitch" and the channel
    // heading is missing; wait for both.
    const title = live ? text('[data-a-target="stream-title"]') : pageTitle();
    if (!title || title === 'Twitch') return null;
    const channel = text('h1') || (live ? page.id : '');
    if (!channel) return null;

    const duration = mp?.getDuration() ?? video()?.duration;
    return {
      id: page.id,
      title,
      channel,
      url: page.url,
      durationSeconds: !live && Number.isFinite(duration) && duration > 0 ? duration : null,
      isLive: live,
    };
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
    // Polled as well as event-driven: the player can pause without a DOM
    // event reaching the document (e.g. an ad break swapping <video>s).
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

  // Twitch is a single-page app without a navigation event; watch the URL.
  let lastHref = location.href;
  setInterval(() => {
    if (location.href !== lastHref) {
      lastHref = location.href;
      lastMediaKey = null; // re-announce even if the same title shows
    }
    check();
  }, 1000);
  send('ready');
})();
