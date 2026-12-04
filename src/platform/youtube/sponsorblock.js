// =============================================================================
// platform/youtube/sponsorblock.js — SponsorBlock without the extension.
//
// Linux only (WebKitGTK runs no browser extensions; Windows runs the bundled
// SponsorBlock extension instead). Rust fetches the segments of each new
// video from the SponsorBlock API (src/sponsorblock.rs) and hands them over
// with load(); this script skips them as the video plays and says so in a
// short notice over the player.
//
// Rust → page: window.__appSponsorBlock.{load(videoId, segments), setEnabled(on)}
// =============================================================================
(() => {
  'use strict';

  if (window.top !== window) return;
  const host = location.hostname;
  if (host !== 'youtube.com' && !host.endsWith('.youtube.com')) return;
  if (window.__appSponsorBlock) return;

  // Written in by Rust: youtube.sponsorBlock at startup.
  let enabled = __ENABLED__;
  // The segments of the video Rust last answered for.
  let current = { videoId: null, segments: [] };
  // Each segment is skipped once per page load, so seeking back into one
  // plays it.
  const skipped = new Set();
  // Leave this much of a segment's end: a skip into its last moment would
  // only stutter.
  const END_MARGIN = 0.3;

  /** The id of the video on screen (`?v=` of a watch page), if any. */
  const videoOnScreen = () => {
    try {
      return new URL(location.href).searchParams.get('v');
    } catch {
      return null;
    }
  };

  let notice = null;
  let noticeTimer = 0;
  const showNotice = (player, category) => {
    if (!notice) {
      notice = document.createElement('div');
      notice.style.cssText =
        'position:absolute;left:12px;bottom:64px;z-index:60;padding:6px 10px;' +
        'border-radius:4px;background:rgba(0,0,0,.8);color:#fff;font:500 13px Roboto,Arial,sans-serif;' +
        'pointer-events:none';
    }
    notice.textContent = `Skipped: ${category.replace(/_/g, ' ')}`;
    player.appendChild(notice);
    clearTimeout(noticeTimer);
    noticeTimer = setTimeout(() => notice.remove(), 2500);
  };

  // `timeupdate` does not bubble, so it is caught on the way down.
  document.addEventListener(
    'timeupdate',
    (event) => {
      const video = event.target;
      if (!enabled || !(video instanceof HTMLVideoElement)) return;
      const player = video.closest('#movie_player');
      if (!player || current.videoId !== videoOnScreen()) return;
      const time = video.currentTime;
      const segment = current.segments.find(
        (s) => !skipped.has(s.uuid) && time >= s.start && time < s.end - END_MARGIN,
      );
      if (!segment) return;
      skipped.add(segment.uuid);
      video.currentTime = segment.end;
      showNotice(player, segment.category);
    },
    true,
  );

  window.__appSponsorBlock = {
    /** The segments of `videoId` (from Rust, once per new video). */
    load(videoId, segments) {
      current = { videoId, segments: Array.isArray(segments) ? segments : [] };
    },
    /** Switched from the menu. */
    setEnabled(on) {
      enabled = !!on;
    },
  };
})();
