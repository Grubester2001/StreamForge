// =============================================================================
// platform/youtube/tweaks.js — injected into every page the web view loads.
//
// YouTube's tweaks (src/youtube_tweaks.rs): the preferred video quality, a
// dark or black theme, and hiding Shorts, Playables, the AI features,
// promotions, the voice search button, comments, end-screen cards, the chat
// replay, ambient mode and the video's last frame. The same on every system, as it is a page script rather than a
// browser extension.
//
// Rust writes the settings into `settings` below (from config.json, stamped with
// the app's start time). Rust → page: window.__appYoutubeTweaks.apply(s)
// when a setting is switched from the menu; it is also kept in localStorage
// with the time it was made, so a page loaded later in the same run uses the
// newest of the two.
//
// The hiding and the theme are one constructed stylesheet: the site's
// Content Security Policy does not govern those, unlike <style> elements.
// Selectors as of 2026-12.
// =============================================================================
(() => {
  'use strict';
  if (!/(^|\.)youtube\.com$/.test(location.hostname)) return;
  if (window.__appYoutubeTweaks) return;

  const STORAGE_KEY = 'streamforge.youtubeTweaks';

  // CSS per switch. `display: none` takes the element out of the layout, so
  // the grid closes up around it.
  const HIDE = {
    hideShorts: [
      // Home and subscriptions: the Shorts shelf.
      'ytd-rich-section-renderer:has(ytd-rich-shelf-renderer[is-shorts])',
      'ytd-rich-shelf-renderer[is-shorts]',
      // Search results and the watch page's column: the Shorts shelves.
      'grid-shelf-view-model:has(ytm-shorts-lockup-view-model, ytm-shorts-lockup-view-model-v2)',
      'ytd-reel-shelf-renderer',
    ],
    hidePlayables: ['ytd-rich-section-renderer:has(ytd-mini-game-card-view-model)'],
    hideAi: [
      // The summary under a video.
      'ytd-expandable-metadata-renderer[has-video-summary]',
      // "Ask YouTube" in the search box: the one button there in a wrapper
      // of its own (the search button sits in the box itself).
      '.ytSearchboxComponentInputBox > div > button-view-model',
    ],
    hidePromotions: [
      // Sponsored videos on the home page, and ad slots in any grid.
      'ytd-rich-item-renderer:has(a[href^="https://www.googleadservices.com/pagead/aclk"])',
      'ytd-rich-item-renderer:has(ytd-ad-slot-renderer)',
      'ytd-ad-slot-renderer',
      // Banners above the page.
      '#masthead-ad',
      'ytd-banner-promo-renderer',
      'ytd-statement-banner-renderer',
      // "Includes paid promotion" over the video.
      '.ytp-paid-content-overlay',
      '.YtmPaidContentOverlayLink',
      // "View products" on the player, and the product shelf under it.
      '.ytp-suggested-action',
      'ytd-merch-shelf-renderer',
      // YouTube Premium pop-ups.
      'yt-mealbar-promo-renderer',
    ],
    hideVoiceSearch: ['#voice-search-button'],
    hideComments: ['ytd-comments#comments'],
    // The videos and channels over the last seconds of a video, and the
    // info cards' teaser and "i" button.
    hideEndCards: ['.ytp-ce-element', '.ytp-cards-teaser', '.ytp-cards-button'],
    // The chat column, only where markChatReplay found a replay.
    hideChatReplay: ['html[app-chat-replay] #chat-container'],
    // Ambient mode: the canvases that paint the video's colours around the
    // player, and their containers (the default and theater layouts).
    hideAmbient: ['#cinematics', '#cinematics-container', '#cinematics-full-bleed-container'],
  };

  // After the video ends, YouTube leaves its last frame behind the end
  // screen; this shows black instead.
  const HIDE_END_FRAME =
    '.html5-video-player.ended-mode .html5-main-video { visibility: hidden !important; }';

  // The black theme: YouTube's dark theme with its greys turned black.
  const BLACK = `
    html[dark], [dark] {
      --yt-spec-base-background: #000 !important;
      --yt-spec-raised-background: #000 !important;
      --yt-spec-menu-background: #0a0a0a !important;
      --yt-spec-general-background-a: #000 !important;
      --yt-spec-general-background-b: #000 !important;
      --yt-spec-general-background-c: #000 !important;
      --yt-spec-brand-background-solid: #000 !important;
      --yt-spec-brand-background-primary: rgba(0, 0, 0, 0.98) !important;
      --yt-spec-brand-background-secondary: rgba(0, 0, 0, 0.95) !important;
      --yt-frosted-glass-desktop: rgba(0, 0, 0, 0.8) !important;
      --ytd-searchbox-background: #000 !important;
    }
    html[dark] { background: #000 !important; }
    html[dark] ytd-masthead { background: #000 !important; }`;

  // Qualities from best to worst, as the player names them.
  const QUALITIES = ['highres', 'hd2880', 'hd2160', 'hd1440', 'hd1080', 'hd720', 'large', 'medium', 'small', 'tiny'];

  let settings = __SETTINGS__;
  try {
    const saved = JSON.parse(localStorage.getItem(STORAGE_KEY));
    if (saved && saved.stamp > settings.stamp) settings = saved;
  } catch (_) { /* no or broken copy: use the app's */ }

  const sheet = new CSSStyleSheet();
  let adopted = false;

  function render() {
    const hidden = Object.keys(HIDE).filter((name) => settings[name]).flatMap((name) => HIDE[name]);
    const css = [];
    if (hidden.length) css.push(`${hidden.join(',\n')} { display: none !important; }`);
    if (settings.hideEndFrame) css.push(HIDE_END_FRAME);
    if (settings.theme === 'black') css.push(BLACK);
    sheet.replaceSync(css.join('\n'));
    if (!adopted) {
      document.adoptedStyleSheets = [...document.adoptedStyleSheets, sheet];
      adopted = true;
    }
    applyTheme();
  }

  // Dark and black turn on YouTube's own dark theme: the `dark` attribute
  // for this page, and its appearance preference (the PREF cookie's f6
  // flag, 400 = dark) so the next pages arrive dark. "youtube" leaves both
  // as YouTube has them.
  function applyTheme() {
    if (settings.theme !== 'dark' && settings.theme !== 'black') return;
    // Before the page is parsed there is no <html> yet; DOMContentLoaded
    // comes back for it.
    const html = document.documentElement;
    if (html && !html.hasAttribute('dark')) html.setAttribute('dark', '');
    document.querySelector('ytd-masthead')?.setAttribute('dark', '');
    const match = document.cookie.match(/(?:^|;\s*)PREF=([^;]*)/);
    const params = new URLSearchParams(match ? match[1] : '');
    if (params.get('f6') === '400') return;
    params.set('f6', '400');
    const expires = new Date(Date.now() + 400 * 24 * 3600 * 1000).toUTCString();
    document.cookie = `PREF=${params.toString()}; domain=.youtube.com; path=/; expires=${expires}`;
  }

  // The best quality the video has, up to the preferred one. YouTube keeps
  // a quality range per player, so this sticks until the next video.
  function applyQuality(player) {
    if (!player || settings.quality === 'auto' || typeof player.setPlaybackQualityRange !== 'function') return;
    const wanted = QUALITIES.indexOf(settings.quality);
    const available = (player.getAvailableQualityLevels?.() || []).filter((q) => QUALITIES.includes(q));
    const best = available.find((q) => QUALITIES.indexOf(q) >= wanted);
    if (best && player.getPlaybackQuality?.() !== best) player.setPlaybackQualityRange(best, best);
  }

  // Media events do not bubble, but they can be caught on the way down
  // (`true` = capture). `loadeddata` comes once per video, when its
  // qualities are known.
  document.addEventListener('loadeddata', (event) => {
    if (event.target instanceof HTMLVideoElement) {
      applyQuality(event.target.closest('.html5-video-player'));
    }
  }, true);

  // Whether the chat is a replay (a past stream) or live shows only in the
  // page's data, which YouTube hands to each finished navigation (the first
  // page's too): it is copied to <html> for the stylesheet.
  function markChatReplay(event) {
    const data = event.detail?.response?.response;
    const chat = data?.contents?.twoColumnWatchNextResults?.conversationBar?.liveChatRenderer;
    document.documentElement.toggleAttribute('app-chat-replay', chat?.isReplay === true);
  }

  // YouTube rebuilds the masthead on its own navigations.
  document.addEventListener('DOMContentLoaded', applyTheme);
  document.addEventListener('yt-navigate-finish', applyTheme);
  document.addEventListener('yt-navigate-finish', markChatReplay);

  window.__appYoutubeTweaks = {
    /** New settings from the menu: apply them now and to pages loaded later. */
    apply(next) {
      settings = { ...next, stamp: Date.now() };
      try {
        localStorage.setItem(STORAGE_KEY, JSON.stringify(settings));
      } catch (_) { /* storage full or blocked: this page still changes */ }
      render();
      document.querySelectorAll('.html5-video-player').forEach(applyQuality);
    },
  };

  render();
})();
