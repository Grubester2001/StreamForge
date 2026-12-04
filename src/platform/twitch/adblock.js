// =============================================================================
// platform/twitch/adblock.js — the page half of the Twitch ad blocker.
//
// ORIGIN
//   TwitchAdSolutions' `vaft` script (pixeltris/TwitchAdSolutions, 37.0.0).
//   Its worker half (rewriting playlists) is Rust: src/twitch_adblock/.
//   What is left here has to touch the page itself:
//
//   * hookFetch           — copy the headers of Twitch's own API requests
//                           to Rust (for its backup-stream requests), ask
//                           for the `popout` player type, and drop the
//                           small "picture-by-picture" player above chat;
//   * doTwitchPlayerTask  — reload or pause/play the player (Rust asks for
//                           this when an ad starts or ends);
//   * updateAdblockBanner — the "Blocking ads" notice over the player;
//   * monitorPlayerBuffering — pause/play when the player gets stuck;
//   * onContentLoaded     — keep Twitch from pausing in the background, and
//                           keep volume/quality across player reloads.
//
//   * routeWorker         — Linux: wrap Twitch's video Web Worker so its
//                           playlist requests reach Rust through the app's
//                           URL scheme (Windows intercepts them in WebView2).
//
//   Not ported: the worker's own playlist processing (Rust does it), and
//   the debug helpers simulateAds / allSegmentsAreAdSegments.
//
// Rust → page: window.__appTwitchAdblock.{setEnabled, banner, reloadPlayer,
//              pauseResumePlayer}            (src/twitch_adblock/engine.rs)
// Page → Rust: window.ipc.postMessage({type: 'twitch-session' | 'twitch-player-reloaded'})
//                                            (src/bridge.rs)
// Settings arrive as window.__appTwitchAdblockConfig (src/twitch_adblock/mod.rs).
// Linux: the worker asks cfg.workerRoute + a playlist's address
//                                            (src/twitch_adblock/route.rs)
// =============================================================================
(() => {
  'use strict';

  if (window.top !== window) return;
  const host = location.hostname;
  if (host !== 'twitch.tv' && !host.endsWith('.twitch.tv')) return;
  if (window.__appTwitchAdblock) return;

  const cfg = window.__appTwitchAdblockConfig || {};
  let enabled = !!cfg.enabled;

  const send = (type, payload = {}) => {
    try {
      window.ipc.postMessage(JSON.stringify({ type, ...payload }));
    } catch (err) {
      console.error('[app-twitch-adblock] postMessage failed', err);
    }
  };

  // ---------------------------------------------------------------------------
  // hookFetch: Twitch's GraphQL requests.
  // ---------------------------------------------------------------------------
  const session = {};
  const headerValue = (headers, name) => {
    if (!headers) return undefined;
    if (headers instanceof Headers) return headers.get(name) ?? undefined;
    return typeof headers[name] === 'string' ? headers[name] : undefined;
  };
  const captureSession = (headers) => {
    const next = {
      clientId: headerValue(headers, 'Client-ID') ?? headerValue(headers, 'Client-Id'),
      deviceId: headerValue(headers, 'X-Device-Id') ?? headerValue(headers, 'Device-ID'),
      clientVersion: headerValue(headers, 'Client-Version'),
      clientSession: headerValue(headers, 'Client-Session-Id'),
      clientIntegrity: headerValue(headers, 'Client-Integrity'),
      authorization: headerValue(headers, 'Authorization'),
    };
    const changed = {};
    for (const [k, v] of Object.entries(next)) {
      if (typeof v === 'string' && v !== session[k]) changed[k] = session[k] = v;
    }
    if (Object.keys(changed).length) send('twitch-session', changed);
  };

  /** Ask for `forceAccessTokenPlayerType` in PlaybackAccessToken requests. */
  const rewriteBody = (body) => {
    if (typeof body !== 'string' || !body.includes('PlaybackAccessToken')) return body;
    // The small player above chat: let the server reject it.
    if (body.includes('picture-by-picture')) return '';
    const forced = cfg.forceAccessTokenPlayerType;
    if (!forced) return body;
    try {
      const parsed = JSON.parse(body);
      let replaced = '';
      for (const item of Array.isArray(parsed) ? parsed : [parsed]) {
        const type = item?.variables?.playerType;
        if (type && type !== forced) {
          replaced = type;
          item.variables.playerType = forced;
        }
      }
      if (replaced) {
        console.log(`[app-twitch-adblock] replaced '${replaced}' player type with '${forced}'`);
        return JSON.stringify(parsed);
      }
    } catch {}
    return body;
  };

  const realFetch = window.fetch;
  window.fetch = function (url, init, ...rest) {
    if (typeof url === 'string' && url.includes('gql') && init) {
      captureSession(init.headers);
      if (enabled) init.body = rewriteBody(init.body);
    }
    return realFetch.call(this, url, init, ...rest);
  };

  // ---------------------------------------------------------------------------
  // getPlayerAndState / doTwitchPlayerTask: the player and its React state.
  // ---------------------------------------------------------------------------
  const findReactNode = (root, constraint) => {
    if (root.stateNode && constraint(root.stateNode)) return root.stateNode;
    for (let node = root.child; node; node = node.sibling) {
      const result = findReactNode(node, constraint);
      if (result) return result;
    }
    return null;
  };
  const findReactRootNode = () => {
    const rootNode = document.querySelector('#root');
    if (!rootNode) return null;
    const legacy = rootNode._reactRootContainer?._internalRoot?.current;
    if (legacy) return legacy;
    const key = Object.keys(rootNode).find((x) => x.startsWith('__reactContainer'));
    return key ? rootNode[key] : null;
  };
  const getPlayerAndState = () => {
    const root = findReactRootNode();
    if (!root) return null;
    let player = findReactNode(root, (n) => n.setPlayerActive && n.props?.mediaPlayerInstance);
    player = player?.props?.mediaPlayerInstance ?? null;
    if (player?.playerInstance) player = player.playerInstance;
    const state = findReactNode(root, (n) => n.setSrc && n.setInitialPlaybackSettings);
    return { player, state };
  };

  let localStorageHookFailed = false;
  const buffer = {
    channelName: null, hasStreamStarted: false, position: 0, bufferedPosition: 0,
    bufferDuration: 0, numSame: 0, lastFixTime: 0, isLive: true,
  };

  const doTwitchPlayerTask = (isPausePlay, isReload) => {
    const ps = getPlayerAndState();
    const player = ps?.player;
    const state = ps?.state;
    if (!player || !state) return console.log('[app-twitch-adblock] player not found');
    if (player.isPaused() || player.core?.paused) return;
    buffer.lastFixTime = Date.now();
    buffer.numSame = 0;
    if (isPausePlay) {
      player.pause();
      player.play();
      return;
    }
    if (isReload) {
      const keys = ['video-quality', 'video-muted', 'volume'];
      const saved = {};
      try {
        for (const k of keys) saved[k] = localStorage.getItem(k);
        if (localStorageHookFailed && player.core?.state) {
          localStorage.setItem('video-muted', JSON.stringify({ default: player.core.state.muted }));
          localStorage.setItem('volume', player.core.state.volume);
          if (player.core.state.quality?.group) {
            localStorage.setItem('video-quality', JSON.stringify({ default: player.core.state.quality.group }));
          }
        }
      } catch {}
      console.log('[app-twitch-adblock] reloading player');
      state.setSrc({ isNewMediaPlayerInstance: true, refreshAccessToken: true });
      send('twitch-player-reloaded');
      player.play();
      if (localStorageHookFailed) {
        setTimeout(() => {
          try {
            for (const k of keys) if (saved[k]) localStorage.setItem(k, saved[k]);
          } catch {}
        }, 3000);
      }
    }
  };

  // ---------------------------------------------------------------------------
  // updateAdblockBanner. Built with createElement (no HTML strings).
  // ---------------------------------------------------------------------------
  let isActivelyStrippingAds = false;
  const banner = (data) => {
    const root = document.querySelector('.video-player');
    if (!root) return;
    let overlay = root.querySelector('.app-adblock-overlay');
    if (!overlay) {
      overlay = document.createElement('div');
      overlay.className = 'app-adblock-overlay';
      overlay.style.cssText =
        'color:white;background-color:rgba(0,0,0,.8);position:absolute;top:0;left:0;padding:5px;z-index:10;display:none';
      root.appendChild(overlay);
    }
    isActivelyStrippingAds = !!data.isStrippingAdSegments;
    overlay.textContent =
      'Blocking' + (data.isMidroll ? ' midroll' : '') + ' ads' + (data.isStrippingAdSegments ? ' (stripping)' : '');
    overlay.style.display = enabled && data.hasAds && buffer.isLive ? 'block' : 'none';
  };

  // ---------------------------------------------------------------------------
  // monitorPlayerBuffering: pause/play when the live player stops moving.
  // ---------------------------------------------------------------------------
  let monitored = null;
  const monitorPlayerBuffering = () => {
    if (enabled && cfg.playerBufferingFix) {
      if (monitored) {
        try {
          const { player, state } = monitored;
          if (!player.core) {
            monitored = null;
          } else if (
            state.props?.content?.type === 'live' && !player.isPaused() && !player.getHTMLVideoElement()?.ended &&
            buffer.lastFixTime <= Date.now() - cfg.playerBufferingMinRepeatDelay && !isActivelyStrippingAds
          ) {
            const path = player.core?.state?.path;
            const fileName = path ? new URL(path).pathname.split('/').pop() : null;
            if (fileName?.endsWith('.m3u8')) {
              const channelName = fileName.slice(0, -5);
              if (buffer.channelName !== channelName) {
                Object.assign(buffer, { channelName, hasStreamStarted: false, numSame: 0 });
              }
            }
            if (player.getState() === 'Playing') buffer.hasStreamStarted = true;
            const position = player.core?.state?.position;
            const bufferedPosition = player.core?.state?.bufferedPosition;
            const bufferDuration = player.getBufferDuration();
            if (position !== undefined && bufferedPosition !== undefined) {
              if (
                buffer.hasStreamStarted &&
                (!cfg.playerBufferingPrerollCheckEnabled || position > cfg.playerBufferingPrerollCheckOffset) &&
                (buffer.position === position || bufferDuration < cfg.playerBufferingDangerZone) &&
                buffer.bufferedPosition === bufferedPosition &&
                buffer.bufferDuration >= bufferDuration &&
                (position !== 0 || bufferedPosition !== 0 || bufferDuration !== 0)
              ) {
                buffer.numSame++;
                if (buffer.numSame === cfg.playerBufferingSameStateCount) {
                  console.log('[app-twitch-adblock] fixing stuck buffering');
                  doTwitchPlayerTask(!cfg.playerBufferingDoPlayerReload, !!cfg.playerBufferingDoPlayerReload);
                  buffer.lastFixTime = Date.now();
                  buffer.numSame = 0;
                }
              } else {
                buffer.numSame = 0;
              }
              Object.assign(buffer, { position, bufferedPosition, bufferDuration });
            } else {
              buffer.numSame = 0;
            }
          }
        } catch (err) {
          console.error('[app-twitch-adblock] buffering monitor:', err);
          monitored = null;
        }
      }
      if (!monitored) {
        const ps = getPlayerAndState();
        if (ps?.player && ps?.state) monitored = ps;
      }
      const isLive = monitored?.state?.props?.content?.type === 'live';
      if (buffer.isLive && !isLive) banner({ hasAds: false });
      buffer.isLive = isLive;
    }
    setTimeout(monitorPlayerBuffering, cfg.playerBufferingDelay || 600);
  };

  // ---------------------------------------------------------------------------
  // onContentLoaded: stay "visible", and keep player settings across reloads.
  // ---------------------------------------------------------------------------
  const onContentLoaded = () => {
    // Twitch pauses a hidden player when an ad shows; the app hides its
    // window to the tray, so always report the page as visible.
    // (From saucettv/VideoAdBlockForTwitch, via the original.)
    const hidden = document.__lookupGetter__('hidden');
    const webkitHidden = document.__lookupGetter__('webkitHidden');
    try { Object.defineProperty(document, 'visibilityState', { get: () => 'visible' }); } catch {}
    try { Object.defineProperty(document, 'hidden', { get: () => false }); } catch {}
    try { Object.defineProperty(document, 'webkitHidden', { get: () => false }); } catch {}
    const block = (e) => {
      e.preventDefault();
      e.stopPropagation();
      e.stopImmediatePropagation();
    };
    let wasVideoPlaying = true;
    const visibilityChange = (e) => {
      const videos = document.getElementsByTagName('video');
      if (videos.length > 0) {
        if (hidden?.apply(document) === true || webkitHidden?.apply(document) === true) {
          wasVideoPlaying = !videos[0].paused && !videos[0].ended;
        } else {
          buffer.hasStreamStarted = true;
          if (wasVideoPlaying && !videos[0].ended && videos[0].paused && videos[0].muted) videos[0].play();
        }
      }
      block(e);
    };
    document.addEventListener('visibilitychange', visibilityChange, true);
    document.addEventListener('webkitvisibilitychange', visibilityChange, true);
    document.addEventListener('hasFocus', block, true);

    // Remember volume / quality / low latency / mini player, so a player
    // reload during an ad does not reset them.
    try {
      const keysToCache = ['video-quality', 'video-muted', 'volume', 'lowLatencyModeEnabled', 'persistenceEnabled'];
      const cachedValues = new Map(keysToCache.map((k) => [k, localStorage.getItem(k)]));
      const realSetItem = localStorage.setItem;
      localStorage.setItem = function (key, value) {
        if (cachedValues.has(key)) cachedValues.set(key, value);
        return realSetItem.apply(this, arguments);
      };
      const realGetItem = localStorage.getItem;
      localStorage.getItem = function (key) {
        if (cachedValues.has(key)) return cachedValues.get(key);
        return realGetItem.apply(this, arguments);
      };
      if (!localStorage.getItem.toString().includes('cachedValues')) localStorageHookFailed = true;
    } catch (err) {
      console.log('[app-twitch-adblock] localStorage hooks failed', err);
      localStorageHookFailed = true;
    }
  };

  // ---------------------------------------------------------------------------
  // routeWorker (Linux): Twitch's video Web Worker fetches its playlists
  // itself, and WebKitGTK gives the app no way to intercept them. So the
  // worker is wrapped, as the original's hookWindowWorker does: its source
  // is read and run behind a fetch hook that sends each playlist request to
  // the app's URL scheme (cfg.workerRoute + the playlist's address). Rust
  // answers it with the rewritten playlist (src/twitch_adblock/route.rs).
  // Video segments still go straight to Twitch.
  // ---------------------------------------------------------------------------
  const routeWorker = (route, domains) => {
    const hook = `(() => {
      const route = ${JSON.stringify(route)};
      const domains = ${JSON.stringify(domains)};
      const isPlaylist = (address) => {
        try {
          const url = new URL(address);
          const host = url.hostname;
          return url.protocol === 'https:' && url.pathname.endsWith('.m3u8') &&
            domains.some((d) => host === d || host.endsWith('.' + d));
        } catch {
          return false;
        }
      };
      const realFetch = self.fetch;
      self.fetch = function (input, init) {
        const address = input instanceof Request ? input.url : String(input);
        if (!isPlaylist(address)) return realFetch.apply(this, arguments);
        const signal = init?.signal ?? (input instanceof Request ? input.signal : undefined);
        return realFetch.call(this, route + encodeURIComponent(address), { signal });
      };
    })();
`;
    /** The worker's own source (same origin: a blob: or twitch.tv address). */
    const sourceOf = (url) => {
      try {
        if (new URL(url, location.href).origin !== location.origin) return null;
        const xhr = new XMLHttpRequest();
        xhr.open('GET', url, false); // synchronous: the constructor needs it now
        xhr.send();
        return xhr.status === 200 || xhr.status === 0 ? xhr.responseText : null;
      } catch {
        return null;
      }
    };
    const RealWorker = window.Worker;
    window.Worker = class extends RealWorker {
      constructor(url, options) {
        const source = sourceOf(url);
        if (source === null) {
          super(url, options);
          return;
        }
        const blob = new Blob([hook, source], { type: 'text/javascript' });
        super(URL.createObjectURL(blob), options);
      }
    };
  };

  // ---------------------------------------------------------------------------
  // Interface for Rust.
  // ---------------------------------------------------------------------------
  window.__appTwitchAdblock = {
    /** Switched from the menu. Reload the player so it picks the right stream. */
    setEnabled(value) {
      if (enabled === !!value) return;
      enabled = !!value;
      if (!enabled) banner({ hasAds: false });
      doTwitchPlayerTask(false, true);
    },
    banner,
    reloadPlayer: () => doTwitchPlayerTask(false, true),
    pauseResumePlayer: () => doTwitchPlayerTask(true, false),
  };

  // The worker is always wrapped where it has to be, so switching blocking
  // on later works too: while it is off, Rust passes the playlists through
  // unchanged.
  if (cfg.workerRoute) routeWorker(cfg.workerRoute, cfg.videoDomains || []);
  // The visibility and storage hooks are installed only if blocking was on
  // when the page loaded (as in the original, they cannot be undone).
  if (enabled) {
    if (document.readyState === 'loading') {
      document.addEventListener('DOMContentLoaded', onContentLoaded, { once: true });
    } else {
      onContentLoaded();
    }
  }
  monitorPlayerBuffering();
})();
