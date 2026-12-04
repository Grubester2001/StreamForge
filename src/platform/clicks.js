// =============================================================================
// platform/clicks.js — injected into every page the web view loads.
//
// Tells the app the page was clicked, so that with two sites side by side
// the clicked side becomes the active one (the menus, the window title and
// the tray follow it). Only the top-level page reports: a click inside a
// frame from another site is not seen.
// =============================================================================
(() => {
  'use strict';
  if (window.top !== window) return;
  // Capture phase, so a page that stops the event still lets this see it.
  window.addEventListener('pointerdown', () => {
    try {
      window.ipc.postMessage('{"type":"clicked"}');
    } catch (_) { /* no IPC on this page: nothing to tell */ }
  }, true);
})();
