// =============================================================================
// platform/youtube/bridge.js — injected into every page the web view loads.
//
// Connects www.youtube.com to the Rust app over wry's IPC:
//
//   JS  -> Rust : window.ipc.postMessage(JSON string)   (see src/bridge.rs)
//   Rust -> JS  : window.__appBridge.run(name, ...args)  (see src/player.rs)
//
// Both directions follow the platform-neutral contract described in
// src/platform/mod.rs, so a Twitch bridge can implement the same interface.
//
// HOW IT FINDS THE PLAYER
//   YouTube's player element (`#movie_player`, or `#shorts-player` on
//   /shorts/ pages) is YouTube's own player API object: playVideo(),
//   pauseVideo(), seekTo(), getVideoData(), nextVideo(), ... YouTube is a
//   single-page app that creates these elements late and keeps them across
//   navigations, so they are looked up on each use rather than cached.
//
// NOTE: wry runs this with WebView2's AddScriptToExecuteOnDocumentCreated,
// which executes before the page's scripts and regardless of its CSP.
// YouTube's Trusted Types policy still applies: never assign HTML strings
// (`innerHTML = "..."`), build elements with createElement instead.
// =============================================================================
(() => {
  'use strict';

  // Only in the top-level YouTube document, not in iframes (ads, embeds)
  // or on the Google sign-in pages.
  if (window.top !== window) return;
  const host = location.hostname;
  if (host !== 'youtube.com' && !host.endsWith('.youtube.com')) return;
  if (window.__appBridge) return; // already installed for this document

  /** Send a typed message to Rust. Shape must match `BridgeMessage` in src/bridge.rs. */
  const send = (type, payload = {}) => {
    try {
      window.ipc.postMessage(JSON.stringify({ type, ...payload }));
    } catch (err) {
      console.error('[app-bridge] postMessage failed', err);
    }
  };

  const isShorts = () => location.pathname.startsWith('/shorts/');
  const inPlaylist = () => new URLSearchParams(location.search).has('list');

  /** The player for the current page, if it exists and is ready. */
  const player = () => {
    const p = document.querySelector(isShorts() ? '#shorts-player' : '#movie_player');
    return typeof p?.getPlayerState === 'function' ? p : null;
  };

  // YouTube player states (getPlayerState()).
  const PLAYING = 1;
  const BUFFERING = 3;

  // ---------------------------------------------------------------------------
  // Commands Rust can invoke (names fixed by src/player.rs).
  // ---------------------------------------------------------------------------
  const commands = {
    play: () => player()?.playVideo(),
    pause: () => player()?.pauseVideo(),
    togglePlay: () => {
      const p = player();
      if (!p) return;
      const state = p.getPlayerState();
      state === PLAYING || state === BUFFERING ? p.pauseVideo() : p.playVideo();
    },

    // Shorts have no playlist API; use the on-screen up/down buttons.
    next: () => {
      if (isShorts()) return document.querySelector('#navigation-button-down button')?.click();
      player()?.nextVideo();
    },
    // Outside a playlist YouTube has no "previous video", so behave like
    // the browser's Back button, which is what users usually mean.
    previous: () => {
      if (isShorts()) return document.querySelector('#navigation-button-up button')?.click();
      if (inPlaylist()) return player()?.previousVideo();
      history.back();
    },

    seekBy: (seconds) => {
      const p = player();
      if (p) p.seekTo(p.getCurrentTime() + seconds, true);
    },

    setVolume: (volume) => {
      const p = player();
      if (!p) return;
      p.setVolume(volume);
      if (volume > 0 && p.isMuted()) p.unMute();
    },
    toggleMute: () => {
      const p = player();
      if (p) p.isMuted() ? p.unMute() : p.mute();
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
  // What is playing.
  //
  // Checked once a second and right after each in-app navigation. Polling
  // is used because YouTube's own events differ between the watch page,
  // Shorts and the miniplayer, and change between YouTube releases; the
  // player API getters are the stable part. A message is only sent when
  // something actually changed.
  // ---------------------------------------------------------------------------
  let lastMediaKey = null;
  const checkMedia = () => {
    const p = player();
    const data = p?.getVideoData?.();
    let media = null;
    // The title arrives a moment after the id; wait for it.
    if (data?.video_id && data.title) {
      const id = data.video_id;
      const duration = p.getDuration?.();
      media = {
        id,
        title: data.title,
        channel: data.author ?? '',
        url: isShorts()
          ? `https://www.youtube.com/shorts/${encodeURIComponent(id)}`
          : `https://www.youtube.com/watch?v=${encodeURIComponent(id)}`,
        durationSeconds: data.isLive || !(duration > 0) ? null : duration,
        isLive: !!data.isLive,
      };
    }
    const key = media ? `${media.id}\n${media.title}\n${media.isLive}` : '';
    if (key !== lastMediaKey) {
      lastMediaKey = key;
      send('media-changed', { media });
    }
  };

  // ---------------------------------------------------------------------------
  // Play / pause. `play` and `pause` do not bubble, so listen in the capture
  // phase on the document. Only the main/Shorts player's <video> counts, not
  // the muted hover previews on the home page.
  // ---------------------------------------------------------------------------
  let lastPaused = null;
  const onPlayPause = (event) => {
    const video = event.target;
    if (!(video instanceof HTMLVideoElement)) return;
    if (!video.closest('#movie_player, #shorts-player')) return;
    const paused = video.paused;
    if (paused !== lastPaused) {
      lastPaused = paused;
      send('play-state', { paused });
    }
    checkMedia();
  };
  document.addEventListener('play', onPlayPause, true);
  document.addEventListener('pause', onPlayPause, true);

  // ---------------------------------------------------------------------------
  // Fullscreen. The player's fullscreen button only fills the web view; Rust
  // makes the native window fullscreen too, so the video covers the screen.
  // ---------------------------------------------------------------------------
  document.addEventListener('fullscreenchange', () => {
    send('fullscreen', { on: !!document.fullscreenElement });
  });

  // ---------------------------------------------------------------------------
  // Boot.
  // ---------------------------------------------------------------------------
  // YouTube fires this on its own document after each in-app navigation.
  document.addEventListener('yt-navigate-finish', () => setTimeout(checkMedia, 500));
  setInterval(checkMedia, 1000);
  send('ready');
})();
