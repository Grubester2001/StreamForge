// =============================================================================
// platform/speed_controller.js — a playback-speed controller for every site.
//
// The keys and behaviour of the VideoSpeed Controller browser extension
// (github.com/igrigorik/videospeed), written as a page script so it runs in
// both WebView2 and WebKitGTK, which cannot load browser extensions:
//
//   S / D   slower / faster by 0.1
//   R       back to 1.0, or (at 1.0) to the last other speed
//   G       to the preferred speed (1.8), or back to 1.0
//   Z / X   back / forward 10 seconds
//   V       show / hide the speed overlay
//
// The keys act on the largest video on the page (a playing one first) and
// are ignored while typing, with Ctrl/Alt/Shift/Meta held, and on live
// streams, which cannot be sped up. A small overlay in a corner of the video
// (top left unless Settings → Speed controls → Overlay corner says otherwise)
// shows the speed; hovering it shows - and + buttons, and clicking the number
// works like R.
//
// The chosen speed is remembered per site (localStorage) and applied once to
// each newly loaded video, so a speed picked in the site's own menu is never
// fought over.
//
// It runs on every page but stays idle while switched off (Settings → Speed
// controls), for all sites or for this one. Corner and switches apply at once. Rust fills in the settings
// (src/platform/mod.rs: `speed_controller_script`) and hands changed ones to
// open pages through `window.__appSpeedController.apply`, also when a page
// loads, so a page whose script predates a change gets it too.
// =============================================================================
(() => {
  'use strict';

  if (window.top !== window || window.__speedController) return;
  window.__speedController = true;

  // { on: bool, corner: 'top-left' | 'top-right' | 'bottom-left' | 'bottom-right',
  //   offHosts: [domain, ...] }
  let settings = __SETTINGS__;
  const pageHost = location.hostname;
  /** On for all sites, and not switched off for this one. */
  const active = () =>
    settings.on && !settings.offHosts.some((d) => pageHost === d || pageHost.endsWith(`.${d}`));

  const STEP = 0.1;
  const MIN_SPEED = 0.1;
  const MAX_SPEED = 16;
  const PREFERRED_SPEED = 1.8;
  const SKIP_SECONDS = 10;
  // Videos smaller than this (thumbnail previews) get no overlay.
  const MIN_OVERLAY_WIDTH = 200;
  const FLASH_MS = 1500;
  // The overlay's distance from the video's edges, in CSS pixels.
  const INSET = 8;
  const STORAGE_KEY = 'streamforge.speed';

  const clamp = (speed) => Math.min(MAX_SPEED, Math.max(MIN_SPEED, speed));
  // Hundredths, so ten presses of D from 1.0 give exactly 2.0.
  const round = (speed) => Math.round(speed * 100) / 100;
  const isLive = (video) => video.duration === Infinity;

  const loadSpeed = () => {
    try {
      const saved = parseFloat(localStorage.getItem(STORAGE_KEY));
      return Number.isFinite(saved) ? clamp(saved) : 1;
    } catch {
      return 1; // storage blocked on this page
    }
  };
  const saveSpeed = (speed) => {
    try {
      localStorage.setItem(STORAGE_KEY, String(speed));
    } catch {
      // Not remembered, but still applied.
    }
  };

  let wanted = loadSpeed();
  let lastOtherSpeed = wanted === 1 ? PREFERRED_SPEED : wanted;
  let overlayOn = true;
  // The video the overlay follows.
  let current = null;
  // Which source each video last had the remembered speed applied to.
  const appliedTo = new WeakMap();

  // ---------------------------------------------------------------------------
  // Overlay. One element for the page, in a shadow root so the site's CSS
  // cannot reach it. Built with DOM calls, not innerHTML, which YouTube's
  // Trusted Types policy forbids.
  // ---------------------------------------------------------------------------

  const CSS = `
    :host { all: initial; position: fixed; z-index: 2147483647; }
    :host([hidden]) { display: none; }
    .bar { display: flex; align-items: center; gap: 2px; padding: 3px;
      border-radius: 6px; background: rgba(0, 0, 0, 0.6); color: #fff;
      font: 600 13px/20px system-ui, sans-serif; opacity: 0.45;
      transition: opacity 0.2s; user-select: none; }
    .bar:hover, .bar.flash { opacity: 1; }
    button { all: unset; display: none; width: 20px; text-align: center;
      border-radius: 4px; cursor: pointer; }
    .bar:hover button { display: inline-block; }
    button:hover, .speed:hover { background: rgba(255, 255, 255, 0.25); }
    .speed { min-width: 3.4em; padding: 0 4px; text-align: center;
      border-radius: 4px; cursor: pointer; }`;

  const host = document.createElement('div');
  host.hidden = true;
  const root = host.attachShadow({ mode: 'closed' });
  try {
    // A constructed stylesheet is not subject to the site's style CSP.
    const sheet = new CSSStyleSheet();
    sheet.replaceSync(CSS);
    root.adoptedStyleSheets = [sheet];
  } catch {
    const style = document.createElement('style');
    style.textContent = CSS;
    root.append(style);
  }
  const bar = document.createElement('div');
  bar.className = 'bar';
  const makeButton = (text, title, action) => {
    const button = document.createElement('button');
    button.textContent = text;
    button.title = title;
    button.addEventListener('click', action);
    return button;
  };
  const label = document.createElement('span');
  label.className = 'speed';
  label.title = 'Reset speed (R)';
  bar.append(
    makeButton('−', 'Slower (S)', () => changeSpeed(-STEP)),
    label,
    makeButton('+', 'Faster (D)', () => changeSpeed(STEP)),
  );
  label.addEventListener('click', () => resetSpeed());
  root.append(bar);
  // In fullscreen the overlay sits inside the player, whose own click
  // handlers (play/pause) must not see clicks on it.
  for (const type of ['click', 'dblclick', 'mousedown', 'mouseup', 'pointerdown', 'pointerup']) {
    host.addEventListener(type, (event) => event.stopPropagation());
  }

  let flashTimer = 0;
  const flash = () => {
    bar.classList.add('flash');
    clearTimeout(flashTimer);
    flashTimer = setTimeout(() => bar.classList.remove('flash'), FLASH_MS);
  };

  let placeQueued = false;
  /** Put the overlay on the current video, or hide it. Once per frame at most. */
  const place = () => {
    if (placeQueued) return;
    placeQueued = true;
    requestAnimationFrame(() => {
      placeQueued = false;
      const rect = current && current.isConnected ? current.getBoundingClientRect() : null;
      const show =
        active() && overlayOn && rect && rect.width >= MIN_OVERLAY_WIDTH && !isLive(current);
      host.hidden = !show;
      if (!show) return;
      // Inside the fullscreen element, or it would not be drawn.
      const parent = document.fullscreenElement || document.documentElement;
      if (host.parentNode !== parent) parent.append(host);
      label.textContent = `${current.playbackRate.toFixed(2)}x`;
      // Anchored by the corner's own sides, so the bar grows away from the
      // corner when hovering shows its buttons. The video's part off screen
      // does not count. Fixed positions are measured from the viewport less
      // its scrollbars, which is what the root's client size is.
      const [vertical, horizontal] = settings.corner.split('-');
      const view = document.documentElement;
      const gap = {
        top: rect.top,
        bottom: view.clientHeight - rect.bottom,
        left: rect.left,
        right: view.clientWidth - rect.right,
      };
      for (const side of ['top', 'bottom', 'left', 'right']) {
        host.style[side] =
          side === vertical || side === horizontal ? `${Math.max(0, gap[side]) + INSET}px` : 'auto';
      }
    });
  };

  const resizeWatch = new ResizeObserver(place);
  const follow = (video) => {
    if (video === current) return;
    if (current) resizeWatch.unobserve(current);
    current = video;
    resizeWatch.observe(video);
    place();
  };

  // ---------------------------------------------------------------------------
  // Speed changes.
  // ---------------------------------------------------------------------------

  /** The video the keys act on: the largest, counting playing ones first. */
  const target = () => {
    let best = null;
    let bestScore = 0;
    for (const video of document.querySelectorAll('video')) {
      const rect = video.getBoundingClientRect();
      const score = rect.width * rect.height * (video.paused ? 1 : 4);
      if (score > bestScore) {
        best = video;
        bestScore = score;
      }
    }
    return best && !isLive(best) ? best : null;
  };

  const setSpeed = (video, speed) => {
    speed = round(clamp(speed));
    video.playbackRate = speed;
    wanted = speed;
    if (speed !== 1) lastOtherSpeed = speed;
    saveSpeed(speed);
    follow(video);
    flash();
    place();
  };

  /** R: to 1.0, or from 1.0 back to the last other speed. */
  const toggleReset = (video) => setSpeed(video, video.playbackRate === 1 ? lastOtherSpeed : 1);

  // The overlay's buttons act on the video it is shown on.
  const changeSpeed = (delta) => current && setSpeed(current, current.playbackRate + delta);
  const resetSpeed = () => current && toggleReset(current);

  /** Give a newly loaded video the remembered speed, once per source. */
  const applyRemembered = (video) => {
    if (!active()) return;
    const source = video.currentSrc;
    if (appliedTo.get(video) === source) return;
    appliedTo.set(video, source);
    if (wanted !== 1 && !isLive(video)) video.playbackRate = wanted;
  };

  // Media events do not bubble, but they do pass `document` in the capture
  // phase, so every video on the page is seen without watching the DOM.
  const onMedia = (event) => {
    const video = event.target;
    if (!(video instanceof HTMLVideoElement)) return;
    if (event.type === 'playing') applyRemembered(video);
    if (event.type !== 'ratechange' || video === current) {
      if (video.getBoundingClientRect().width >= MIN_OVERLAY_WIDTH) follow(video);
      place();
    }
  };
  for (const type of ['loadedmetadata', 'playing', 'ratechange', 'emptied']) {
    document.addEventListener(type, onMedia, true);
  }
  document.addEventListener('fullscreenchange', place);
  window.addEventListener('scroll', place, { capture: true, passive: true });
  window.addEventListener('resize', place, { passive: true });

  // ---------------------------------------------------------------------------
  // Keys.
  // ---------------------------------------------------------------------------

  const isTyping = (event) => {
    const element = event.composedPath()[0];
    return (
      element instanceof HTMLElement &&
      (element.isContentEditable || /^(INPUT|TEXTAREA|SELECT)$/.test(element.tagName))
    );
  };

  window.addEventListener(
    'keydown',
    (event) => {
      if (!active()) return; // the site keeps every key
      if (event.ctrlKey || event.altKey || event.shiftKey || event.metaKey) return;
      if (event.isComposing || isTyping(event)) return;
      const key = event.key.toLowerCase();
      if (key.length !== 1 || !'sdrgzxv'.includes(key)) return;
      const video = target();
      if (!video) return; // nothing to control: the site keeps the key
      switch (key) {
        case 's': setSpeed(video, video.playbackRate - STEP); break;
        case 'd': setSpeed(video, video.playbackRate + STEP); break;
        case 'r': toggleReset(video); break;
        case 'g': setSpeed(video, video.playbackRate === PREFERRED_SPEED ? 1 : PREFERRED_SPEED); break;
        case 'z': video.currentTime = Math.max(0, video.currentTime - SKIP_SECONDS); break;
        case 'x': video.currentTime = Math.min(video.duration, video.currentTime + SKIP_SECONDS); break;
        case 'v':
          overlayOn = !overlayOn;
          follow(video);
          place();
          break;
      }
      event.preventDefault();
      event.stopImmediatePropagation();
    },
    true,
  );

  // New settings from the app: the overlay shows, hides or moves at once.
  window.__appSpeedController = {
    apply(next) {
      settings = next;
      place();
    },
  };
})();
