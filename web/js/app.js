// Entry point: the router, the library tabs and the search box.

import { api } from './api.js';
import { h, icon } from './ui.js';
import { installNavigation } from './nav.js';
import { overlayOpen } from './overlay.js';
import * as views from './views.js';
import { settingsView } from './settings.js';
import { opsView } from './ops.js';
import { who, loadWho, signInForm, accountSheet } from './auth.js';
import { stopMusic } from './music.js';
import { setupWizard } from './setup.js';
import { watchTelevisions } from './castbar.js';
import { t, followSetting } from './i18n.js';
import { searchAssist } from './searchbox.js';
import { prefs, startPage } from './browse.js';
import { calendarView } from './calendar.js';
import { tabPrefs, shownTabs, openingTab, tabAddress, namesNoPage, HOME } from './tabs.js';
import { live, loadLive, liveView, channelView, recordedView } from './live.js';
import { online, loadOnline, onlineView, onlineItemView } from './portal.js';

const main = document.getElementById('main');
const tabs = document.getElementById('tabs');
const searchInput = document.getElementById('search-input');
const state = { libraries: [], cleanups: [], timers: [], shown: [], token: 0, scroll: new Map(), trail: [], tab: null };

history.scrollRestoration = 'manual';
// Larger type for a television: `?tv=1` or `?tv=0` in the address says which, and is remembered. Without either, a
// television's browser never gets here: to-tv.js, loaded first, has sent it to the television pages (/tv/).
{
  const forced = new URLSearchParams(location.search).get('tv');
  try {
    if (forced !== null) localStorage.setItem('tv', forced);
  } catch { /* storage unavailable */ }
  let saved = null;
  try { saved = localStorage.getItem('tv'); } catch { /* storage unavailable */ }
  const guess = /\b(TV|SmartTV|SMART-TV|Tizen|Web0S|WebOS|NetCast|NETTV|VIDAA|AFT[A-Z0-9]+|BRAVIA|CrKey|Chromecast|AppleTV|GoogleTV|HbbTV)\b/.test(navigator.userAgent);
  document.documentElement.classList.toggle('tv', saved !== null ? saved === '1' : guess);
}
document.getElementById('settings-link').append(icon('gear'));
// The page around the views is written in English; its few words follow the menus too.
document.getElementById('settings-link').setAttribute('aria-label', t('Settings'));
document.querySelector('.wordmark').setAttribute('aria-label', t('Kinoteka, home'));
// A phone has room for less.
searchInput.placeholder = matchMedia('(max-width: 760px)').matches ? t('Search, or @ for fields') : t('Title, year, actor, director… or @');
searchInput.setAttribute('aria-label', t('Search titles'));
tabs.setAttribute('aria-label', t('Libraries'));
const accountBtn = document.getElementById('account-btn');
accountBtn.append(icon('user'));
accountBtn.addEventListener('click', () => accountSheet(() => showSignIn(true)));

/** The header shows who is signed in, or offers sign-in where that unlocks something. */
function paintAccount() {
  accountBtn.hidden = !(who.user || (who.can_sign_in && !who.can_manage));
  accountBtn.setAttribute('aria-label', who.user ? t`Account: ${who.user.name}` : t('Sign in'));
  accountBtn.classList.toggle('on', !!who.user);
  fitTabs();
}

/**
 * The tabs stand on the wordmark's line, between it and the search box, where that line has room for them and
 * still leaves a box worth typing into; where it has not, they stand under it, as they always did. What is
 * measured is what is there: however many tabs, in whatever language and size of letters.
 */
const header = document.querySelector('.top');
function fitTabs() {
  const row = header.querySelector('.top-row');
  const mark = row.querySelector('.wordmark');
  const width = (el) => el.getBoundingClientRect().width;
  const rem = parseFloat(getComputedStyle(document.documentElement).fontSize) || 16;
  const gap = parseFloat(getComputedStyle(row).columnGap) || rem;
  // The line's own margins are the wordmark's distance from the edge, in either arrangement.
  const pad = mark.getBoundingClientRect().left - header.getBoundingClientRect().left;
  const tabsWide = [...tabs.children].reduce((sum, tab) => sum + width(tab), 0) + (parseFloat(getComputedStyle(tabs).columnGap) || 0) * Math.max(0, tabs.children.length - 1);
  const buttons = [...row.querySelectorAll('.icon-btn')].filter((b) => !b.hidden);
  const need = 2 * pad + width(mark) + tabsWide + 14 * rem + buttons.reduce((sum, b) => sum + width(b), 0) + gap * (2 + buttons.length);
  header.classList.toggle('one-line', tabs.children.length > 0 && need <= width(header));
}
addEventListener('resize', fitTabs);
if (document.fonts && document.fonts.ready) document.fonts.ready.then(fitTabs);

/** Replaces the page with the sign-in form. `optional` keeps browsing possible (home network, watch mode). */
function showSignIn(optional) {
  state.token++;
  stopMusic();
  document.body.classList.add('signed-out');
  document.title = t('Sign in — Kinoteka');
  main.replaceChildren(signInForm({
    onDone: () => { document.body.classList.remove('signed-out'); start(); },
    onCancel: optional ? () => { document.body.classList.remove('signed-out'); render(); } : null,
  }));
}
/** The first-run wizard takes the whole page; it comes by itself on a new server, and from Settings on request. */
function showSetup() {
  state.token++;
  stopMusic();
  document.body.classList.add('signed-out');
  document.title = t('Setup — Kinoteka');
  main.replaceChildren(h('div', { class: 'empty' }, h('p', {}, t('Looking at this server…'))));
  setupWizard({
    onDone: () => {
      document.body.classList.remove('signed-out');
      if (parseHash().parts[0] === 'setup') history.replaceState(null, '', '#/');
      start();
    },
  }).then((el) => main.replaceChildren(el)).catch((e) => {
    document.body.classList.remove('signed-out');
    toast(e.message || String(e));
    start();
  });
}
// Any request that finds the session gone brings the form back.
window.addEventListener('kinoteka:sign-in', () => { if (!document.body.classList.contains('signed-out')) loadWho().catch(() => {}).finally(() => showSignIn(false)); });

function parseHash(hash = location.hash) {
  const raw = hash.replace(/^#/, '') || '/';
  const [path, qs] = raw.split('?');
  return { parts: path.split('/').filter(Boolean), query: new URLSearchParams(qs || '') };
}

/** The tabs this server has, in the bar's order: each its key, its name and its address. */
function tabsThere() {
  const tab = (key, label) => ({ key, label, href: tabAddress(key) });
  // The start page is every film (or every show): the one library of films it shows has no tab besides.
  const start = startPage(state.libraries);
  // What was recorded from television is a library like the others, and stands beside the channels it came from.
  const recorded = state.libraries.find((l) => l.id === live.recordings_library);
  return [
    tab(HOME, start.label),
    ...state.libraries.filter((l) => l !== start.only && l !== recorded).map((l) => tab(`library/${l.id}`, l.name)),
    // Live TV holds what was recorded too, first: it stays while anything recorded does, channels or none.
    live.channels || recorded ? tab('live', t('Live TV')) : null,
    // The provider's library of films, beside its channels.
    online.set ? tab('online', t('Online')) : null,
    tab('collections', t('Collections')),
    // Every film of a year, a month or a week, the library's and the rest: only where there are films.
    start.kind === 'movie' ? tab('calendar', t('Release calendar')) : null,
  ].filter(Boolean);
}

function paintTabs(current) {
  if (current !== undefined) state.tab = current;
  const there = tabsThere();
  // Where this device was left, for one that opens there: the tab lit last (Settings light none; a title lights the
  // tab of its library, which is the start page for the one library that page shows).
  if (there.some((one) => one.key === state.tab)) tabPrefs.last = state.tab;
  // Those this device shows (Settings → This device): all of them, until some are switched off there.
  const shown = shownTabs(there.map((one) => one.key), tabPrefs.hidden);
  tabs.replaceChildren(...there.filter((one) => shown.includes(one.key))
    .map((one) => h('a', { class: 'tab', href: one.href, 'aria-current': state.tab === one.key ? 'page' : null }, one.label)));
  fitTabs();
  const active = tabs.querySelector('[aria-current]');
  if (active) active.scrollIntoView({ block: 'nearest', inline: 'nearest' });
}

/**
 * Opened by itself, with no page named in its address, the client shows the tab this device opens on (Settings →
 * This device): the first one, as it always did, until another is chosen there. Once, when the tabs are first known.
 */
let opened = false;
function openOnItsTab() {
  if (opened) return;
  opened = true;
  if (!namesNoPage(location.hash)) return;
  const tab = openingTab(shownTabs(tabsThere().map((one) => one.key), tabPrefs.hidden), tabPrefs.first, tabPrefs.last);
  if (tab === HOME) return;
  history.replaceState(null, '', tabAddress(tab));
  state.trail[state.trail.length - 1] = location.hash;
}

async function loadLibraries() {
  // With the libraries, whether there is any television (its channels and its recordings have tabs of their own)
  // and a provider's library of films.
  const [libs] = await Promise.all([api.get('/libraries'), loadLive(), loadOnline()]);
  state.libraries = libs.libraries;
  state.librariesAt = Date.now();
  paintTabs();
}

/**
 * The server adds a library of TV shows by itself when it comes upon shows: a page that is going to another place
 * asks, now and then, whether the libraries are still the ones its tabs stand for, and shows the tab that came.
 */
function noticeLibraries() {
  if (Date.now() - (state.librariesAt || 0) < 30000) return;
  state.librariesAt = Date.now();
  api.get('/libraries').then(({ libraries }) => {
    const told = (list) => list.map((l) => `${l.id}:${l.kind}:${l.name}`).join('|');
    if (told(libraries) === told(state.libraries)) return;
    state.libraries = libraries;
    paintTabs();
  }, () => {});
}

async function render({ keepScroll = false, restore = false } = {}) {
  if (document.body.classList.contains('signed-out')) return;
  noticeLibraries();
  const token = ++state.token;
  state.cleanups.splice(0).forEach((fn) => fn());
  state.timers.splice(0).forEach(clearTimeout);
  state.shown.length = 0;
  const { parts, query } = parseHash();
  const ctx = {
    libraries: state.libraries,
    query,
    go: (hash) => { if (location.hash === hash) render(); else location.hash = hash; },
    refresh: () => { if (token === state.token && !overlayOpen()) render({ keepScroll: true }); },
    // The same for something done a moment ago and taken back now (a toast's Undo): the page has been drawn again
    // since, so whichever page is up is the one drawn.
    redraw: () => { if (!overlayOpen()) render({ keepScroll: true }); },
    reload: async () => { await loadLibraries(); render({ keepScroll: true }); },
    cleanup: (fn) => state.cleanups.push(fn),
    // What a page does once it is on the screen and can be measured, before the keyboard is put back where it was.
    shown: (fn) => state.shown.push(fn),
    later: (fn, ms) => state.timers.push(setTimeout(fn, ms)),
    tab: (key) => { if (token === state.token) paintTabs(key); },
    // The bar's tabs, for the page that says which of them this device shows (Settings → This device).
    tabs: () => tabsThere(),
  };
  let view;
  let tab = null;
  switch (parts[0]) {
    case undefined: tab = 'home'; view = views.homeView(ctx); break;
    case 'library': {
      // The start page shows the one library of films already, sorted and filtered alike: its address goes there.
      const start = startPage(state.libraries);
      if (start.only && String(start.only.id) === parts[1]) {
        history.replaceState(null, '', `#/${api.query(Object.fromEntries(query))}`);
        tab = 'home';
        view = views.homeView({ ...ctx, query: parseHash().query });
        break;
      }
      tab = `library/${parts[1]}`;
      // The library of recordings shows what is still to be recorded too.
      view = live.recordings_library !== null && String(live.recordings_library) === parts[1] ? recordedView(ctx, parts[1]) : views.libraryView(ctx, parts[1]);
      break;
    }
    case 'live': tab = 'live'; view = parts[1] === 'channel' && parts[2] ? channelView(ctx, parts[2]) : liveView(ctx); break;
    case 'online': tab = 'online'; view = parts[1] === 'item' && parts[2] ? onlineItemView(ctx, parts[2]) : onlineView(ctx); break;
    case 'item': tab = state.tab; view = views.itemView(ctx, parts[1]); break;
    case 'person': tab = state.tab; view = views.personView(ctx, parts[1]); break;
    case 'collections': tab = 'collections'; view = views.collectionsView(ctx); break;
    case 'collection': tab = 'collections'; view = views.collectionView(ctx, parts[1]); break;
    case 'calendar': tab = 'calendar'; view = calendarView(ctx); break;
    // The search has its place on the start page now, over the tiles; an old address goes there.
    case 'search': history.replaceState(null, '', `#/${api.query({ q: query.get('q') || '' })}`); tab = 'home'; view = views.homeView({ ...ctx, query: parseHash().query }); break;
    // Settings, and beside them the owner's page of what the server is doing.
    case 'settings': view = parts[1] === 'ops' && who.can_manage ? opsView(ctx) : settingsView(ctx); break;
    case 'setup': if (who.can_manage) { showSetup(); return; } view = views.homeView(ctx); break;
    default: view = Promise.resolve(h('div', { class: 'empty' }, h('h1', {}, t('Not here')), h('p', {}, t('There is no such page.')), h('a', { class: 'btn', href: '#/' }, t('Go to the start page'))));
  }
  paintTabs(tab);
  document.getElementById('settings-link').toggleAttribute('aria-current', parts[0] === 'settings');
  // Only show a placeholder when the page takes a moment, to avoid flicker.
  const slow = setTimeout(() => { if (token === state.token && !keepScroll) main.replaceChildren(h('p', { class: 'loading' }, t('Loading…'))); }, 400);
  let el;
  try {
    el = await view;
  } catch (e) {
    el = h('div', { class: 'empty' }, h('h1', {}, t('This page could not be loaded')), h('p', {}, e.message || String(e)),
      h('button', { class: 'btn', type: 'button', onclick: () => render() }, t('Try again')));
  }
  clearTimeout(slow);
  if (token !== state.token) return;
  const y = keepScroll ? scrollY : restore ? state.scroll.get(location.hash) || 0 : 0;
  // Keep keyboard focus on the same control across a refresh.
  const focused = keepScroll && document.activeElement && main.contains(document.activeElement) ? focusPath(document.activeElement) : null;
  main.replaceChildren(el);
  state.shown.splice(0).forEach((fn) => fn());
  scrollTo(0, y);
  if (focused) refocus(focused);
  const titles = { settings: t('Settings'), collections: t('Collections'), search: t('Search'), calendar: t('Release calendar'), online: parts[1] ? '' : t('Online') };
  const h1 = main.querySelector('h1');
  document.title = `${titles[parts[0]] || (h1 ? h1.firstChild.textContent : '') || t('Home')} — Kinoteka`.replace(/^Home — /, '');
}

function focusPath(el) {
  const path = [];
  for (let n = el; n && n !== main; n = n.parentElement) path.unshift([...n.parentElement.children].indexOf(n));
  return path;
}
function refocus(path) {
  let n = main;
  for (const i of path) { n = n.children[i]; if (!n) return; }
  if (n.focus) n.focus({ preventScroll: true });
}

window.addEventListener('hashchange', (e) => {
  const old = new URL(e.oldURL).hash;
  state.scroll.set(old, scrollY);
  // Going back to the page we came from restores where we were on it.
  const back = state.trail.length > 1 && state.trail[state.trail.length - 2] === location.hash;
  if (back) state.trail.pop();
  else state.trail.push(location.hash);
  // The box says what the start page is searching for, and is empty everywhere else.
  const now = parseHash();
  if (!now.parts.length) {
    if (searchInput.value.trim() !== (now.query.get('q') || '') && document.activeElement !== searchInput) searchInput.value = now.query.get('q') || '';
  } else {
    searchInput.value = '';
  }
  render({ restore: back });
});

// Search as you type: the start page's tiles narrow to what matches, and an empty box shows them all again. From
// another page the first letters lead to the start page; the history does not fill with every keystroke.
let searchTimer = 0;
function search(now) {
  clearTimeout(searchTimer);
  const go = () => {
    // A field still being typed (`@dir`, `director:`) is left out until it has a value.
    const q = searchInput.value.replace(/(^|\s)@[^\s:"]*$/, '$1').replace(/(^|\s)@?[^\s:"@]+:"?$/, '$1').trim();
    const here = parseHash();
    if (!here.parts.length) {
      const params = Object.fromEntries(here.query);
      if ((params.q || '') === q) return;
      history.replaceState(null, '', `#/${api.query({ ...params, q })}`);
      render({ keepScroll: false });
    } else if (q) {
      location.hash = `#/${api.query({ q })}`;
    }
  };
  if (now) go();
  else searchTimer = setTimeout(go, 300);
}
searchInput.addEventListener('input', () => search(false));
searchAssist(searchInput, {
  // Names for the titles the start page shows: films or shows.
  kind: () => parseHash().query.get('kind') || prefs.get('kind', ''),
  changed: () => search(false),
});
document.getElementById('search-form').addEventListener('submit', (e) => { e.preventDefault(); search(true); });
document.addEventListener('keydown', (e) => {
  if (e.key === '/' && !(e.target instanceof HTMLInputElement || e.target instanceof HTMLTextAreaElement) && !overlayOpen()) {
    e.preventDefault();
    searchInput.focus();
  }
});

installNavigation({
  onBack: () => { if (!overlayOpen() && !document.querySelector('dialog[open]') && state.trail.length > 1) history.back(); },
});

let watching = false;
function start() {
  paintAccount();
  loadLibraries().catch(() => {}).finally(() => { openOnItsTab(); render(); });
  if (!watching) { watching = true; watchTelevisions(); }
}

state.trail.push(location.hash);
const q = parseHash();
if (!q.parts.length || q.parts[0] === 'search') searchInput.value = q.query.get('q') || '';
loadWho().then(() => {
  // The menus in the language the server says, which may mean loading the page again in it.
  if (followSetting(who.ui_language)) return;
  if (who.sign_in_required) showSignIn(false);
  else if (who.setup_needed) showSetup();
  else start();
}).catch((e) => {
  main.replaceChildren(h('div', { class: 'empty' }, h('h1', {}, t('The server did not answer')), h('p', {}, e.message || String(e)),
    h('button', { class: 'btn', type: 'button', onclick: () => location.reload() }, t('Try again'))));
});
