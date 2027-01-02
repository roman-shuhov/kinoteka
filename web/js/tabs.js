// The bar's tabs on this device (Settings → This device): which of them this browser shows, and which one the client
// opens on. Kept in this browser and sent nowhere. Untouched, every tab shows and the client opens on its start page,
// as it always did.
//
// The rules are the apps' (Preferences.shownTabs, hiding and openingTab there) and the television pages' (KT.tabs in
// web/tv/js/prefs.js). Nothing here touches the page, so they can be checked by themselves: scripts/web-checks.mjs.

const store = {
  get(key) {
    try { return globalThis.localStorage.getItem(key); } catch { return null; }
  },
  set(key, value) {
    try {
      if (value === null) globalThis.localStorage.removeItem(key);
      else globalThis.localStorage.setItem(key, value);
    } catch { /* storage unavailable: the choice lasts as long as this page */ }
  },
};

/** The start page's tab: every film, or every show where the server has no films. */
export const HOME = 'home';
/** What stands for "where it was left" among the tabs to open on. */
export const LAST = 'last';

/** A tab's address: the start page is the client's own, a library's is `#/library/3`, the others their name. */
export const tabAddress = (key) => (key === HOME ? '#/' : `#/${key}`);

/**
 * The tab a title lights while its page is open, by the library it is in: that library's own, or the start page
 * where it is the one library the start page shows (`only`: its id, or nothing), which has no tab besides.
 */
export const tabOfLibrary = (library, only) => (only !== null && only !== undefined && String(library) === String(only) ? HOME : `library/${library}`);

export const tabPrefs = {
  /** The tabs hidden in this browser, by their keys (`live`, `calendar`, `library/3`…): none at first. */
  get hidden() { return (store.get('tabs-hidden') || '').split(',').filter(Boolean); },
  set hidden(keys) { store.set('tabs-hidden', keys.length ? keys.join(',') : null); },
  /** The tab the client opens on: '' for the first of them, `LAST` for the one it was left on, or a tab's key. */
  get first() { return store.get('tabs-first') || ''; },
  set first(key) { store.set('tabs-first', key || null); },
  /** The tab in use last, for `LAST`. */
  get last() { return store.get('tabs-last') || ''; },
  set last(key) { if (key !== this.last) store.set('tabs-last', key || null); },
};

/** The tabs shown, of those the server has (`there`, in the bar's order): all but the hidden ones. Hiding them all hides none. */
export function shownTabs(there, hidden) {
  const shown = there.filter((key) => !hidden.includes(key));
  return shown.length ? shown : [...there];
}

/**
 * What is kept as hidden once a tab is switched off (`hide`) or on again: the last one in sight stays. Keys of tabs
 * the server does not have now are kept as they are: it may have them again.
 */
export function hidingTab(tab, hide, there, kept) {
  const shown = shownTabs(there, kept);
  const hidden = [...new Set(kept.filter((key) => !there.includes(key))), ...there.filter((key) => !shown.includes(key))];
  if (!hide) return hidden.filter((key) => key !== tab);
  if (!hidden.includes(tab) && shown.some((key) => key !== tab)) hidden.push(tab);
  return hidden;
}

/**
 * The tab the client opens on, of those shown: the one it was left on where that is asked for and it is there, the
 * one chosen where it is there, and otherwise the first.
 */
export function openingTab(shown, first, last) {
  if (first === LAST && shown.includes(last)) return last;
  if (shown.includes(first)) return first;
  return shown[0] || HOME;
}

/** Whether an address names no page: the client was opened by itself, not at a film, a tab or a search. */
export const namesNoPage = (hash) => hash === '' || hash === '#' || hash === '#/';
