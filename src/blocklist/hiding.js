// Element hiding from the filter lists (see src/blocklist/mod.rs).
//
// Runs when a document is created, before the page's own scripts, and again
// in the current page when the lists finish loading. Rust fills in the two
// double-underscore placeholders below: the rules, as [[domain, css], ...]
// with one entry per platform, and the <style> element's id. (Each appears
// only once in this file, since Rust replaces the first occurrence.)
(() => {
    const rules = __RULES__;
    const host = location.hostname;
    const rule = rules.find(([domain]) => host === domain || host.endsWith('.' + domain));
    if (!rule) return;

    const id = '__STYLE_ID__';
    const add = () => {
        // Reused when it exists, so running twice leaves one element.
        const style = document.getElementById(id)
            ?? (document.head ?? document.documentElement).appendChild(
                Object.assign(document.createElement('style'), { id }));
        style.textContent = rule[1];
    };
    if (document.documentElement) {
        add();
    } else {
        // Too early: the document has no elements yet. Wait for the first one.
        new MutationObserver((_, observer) => {
            if (document.documentElement) {
                observer.disconnect();
                add();
            }
        }).observe(document, { childList: true });
    }
})();
