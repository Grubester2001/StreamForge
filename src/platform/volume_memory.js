// platform/volume_memory.js — remember the volume on sites that forget it.
//
// Kick and Pluto TV start every video at their own default volume. This
// script saves the volume and mute state whenever they change (through the
// site's own slider, the keyboard, or the app's commands) and gives each
// newly loaded video the saved values, once per source, like the speed
// controller does with the speed. Sites that remember the volume themselves
// (YouTube, Twitch, Rumble, ...) are left alone, so the two never fight.
//
// Rust fills in the list of hosts (src/platform/mod.rs: `Platform::keeps_volume`).
(() => {
  'use strict';

  const HOSTS = __HOSTS__;
  const host = location.hostname;
  if (!HOSTS.some((d) => host === d || host.endsWith(`.${d}`))) return;
  if (window.top !== window || window.__volumeMemory) return;
  window.__volumeMemory = true;

  const STORAGE_KEY = 'streamforge.volume';
  // Smaller videos are previews (thumbnails, mini players): not the player.
  const MIN_WIDTH = 200;

  const load = () => {
    try {
      const saved = JSON.parse(localStorage.getItem(STORAGE_KEY));
      if (Number.isFinite(saved?.volume) && typeof saved.muted === 'boolean') {
        return { volume: Math.min(1, Math.max(0, saved.volume)), muted: saved.muted };
      }
    } catch {
      // Nothing saved yet, or storage blocked on this page.
    }
    return null;
  };
  const save = (video) => {
    try {
      localStorage.setItem(
        STORAGE_KEY,
        JSON.stringify({ volume: video.volume, muted: video.muted }),
      );
    } catch {
      // Not remembered this time.
    }
  };

  // Which source each video last had the saved volume applied to. Changes
  // are only saved after that, so a site's default at load time never
  // overwrites the saved volume.
  const appliedTo = new WeakMap();
  const isPlayer = (video) => video.getBoundingClientRect().width >= MIN_WIDTH;

  const onMedia = (event) => {
    const video = event.target;
    if (!(video instanceof HTMLVideoElement) || !isPlayer(video)) return;
    if (event.type === 'playing') {
      const source = video.currentSrc;
      if (appliedTo.get(video) === source) return;
      appliedTo.set(video, source);
      const saved = load();
      if (saved) {
        video.volume = saved.volume;
        video.muted = saved.muted;
      }
    } else if (appliedTo.has(video)) {
      save(video); // volumechange
    }
  };
  // Media events do not bubble, but they pass `document` in the capture
  // phase, so every video on the page is seen without watching the DOM.
  document.addEventListener('playing', onMedia, true);
  document.addEventListener('volumechange', onMedia, true);
})();
