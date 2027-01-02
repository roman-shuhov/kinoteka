// Browsing tiles: the bar over a grid (films or shows, the order, genres, only unwatched), the dice that picks a
// title at random and starts it, and the folded "Continue watching" over the start page's tiles.

import { api } from './api.js';
import { h, icon, toast } from './ui.js';
import { playItem, playError } from './player.js';
import { stopMusic } from './music.js';
import { t } from './i18n.js';

export const SORT_KEYS = ['title', 'year', 'rating', 'added'];

/**
 * What the start page shows: every film when there are films, else every show, else each library as a row. `only`
 * is the library it stands for when there is one library of that kind: that library needs no tab of its own.
 */
export function startPage(libraries) {
  const of = (kind) => libraries.filter((l) => l.kind === kind);
  const kind = of('movies').length ? 'movies' : of('shows').length ? 'shows' : null;
  const several = kind && of(kind).length > 1;
  return {
    kind: kind === 'movies' ? 'movie' : kind === 'shows' ? 'show' : null,
    // Beside the tabs of several libraries of films, the start page says it has them all.
    label: kind === 'movies' ? (several ? t('All movies') : t('Movies')) : kind === 'shows' ? (several ? t('All shows') : t('Shows')) : t('Home'),
    only: kind && !several ? of(kind)[0] : null,
  };
}

/** Titles from A, everything else newest or best first. */
export const defaultOrder = (sort) => (sort === 'title' ? 'asc' : 'desc');

/** What this browser chose last on the start page. */
export const prefs = {
  get(key, fallback) { try { return localStorage.getItem(`home.${key}`) || fallback; } catch { return fallback; } },
  set(key, value) { try { localStorage.setItem(`home.${key}`, value); } catch { /* storage unavailable */ } },
};

/** The genres a list is narrowed to, as its address has them: names with `|` between them. */
export const genresOf = (text) => (text || '').split('|').map((g) => g.trim()).filter(Boolean);

// The list of genres under the bar: whether it is open, and the genre pressed last. The page is drawn again at
// every pick, so both are kept here: the list stays open, and the keyboard stays on the genre that was pressed.
let genresOpen = false;
let genrePressed = null;

/** Runs `fn` once `el` is on the page: a bar is built before the page it belongs to is shown. */
function onceShown(el, fn, tries = 240) {
  if (el.isConnected) fn();
  else if (tries > 0) requestAnimationFrame(() => onceShown(el, fn, tries - 1));
}

/**
 * The bar over a grid of tiles, in one row. Everything is one press: films or shows; the order (title, year, rating,
 * date added; pressed again it turns round); the genres; only what is not watched yet; the dice. Genres are one
 * button that says which are chosen: pressed, it opens the list of them under the bar, where any number can be
 * chosen (the tiles are then the titles of any of them), and pressed again it folds the list away. `state` holds the
 * current values, `change(partial)` gets what changed.
 */
export function filterBar(state, change, { kinds = [], genres = [], onLucky = null } = {}) {
  const names = { title: [t('Title'), 'az'], year: [t('Year'), 'calendar'], rating: [t('Rating'), 'star'], added: [t('Added'), 'clock'] };
  const pill = (label, iconName, pressed, onclick, { after = null, aria = label, cls = '' } = {}) =>
    h('button', { type: 'button', class: `pill ${cls}`, 'aria-pressed': String(pressed), title: aria, 'aria-label': aria, onclick },
      icon(iconName), h('span', { class: 'pill-label' }, label), after);
  const bar = h('div', { class: 'filters' });
  if (kinds.length > 1) {
    const label = { movie: [t('Movies'), 'film'], show: [t('Shows'), 'show'] };
    bar.append(h('div', { class: 'seg kinds', role: 'group', 'aria-label': t('Movies or shows') },
      kinds.map((k) => h('button', { type: 'button', 'aria-pressed': String(state.kind === k), onclick: () => change({ kind: k }) },
        icon(label[k][1]), h('span', {}, label[k][0])))));
  }
  bar.append(h('div', { class: 'pills', role: 'group', 'aria-label': t('Sort by') }, SORT_KEYS.map((key) => {
    const on = state.sort === key;
    const order = on ? state.order : defaultOrder(key);
    const way = order === 'asc' ? t('ascending') : t('descending');
    return pill(names[key][0], names[key][1], on,
      () => change(on ? { order: order === 'asc' ? 'desc' : 'asc' } : { sort: key, order: defaultOrder(key) }),
      { after: on ? icon(order === 'asc' ? 'up' : 'down') : null, aria: on ? `${names[key][0]}, ${way}` : t`Sort by ${names[key][0].toLowerCase()}` });
  })));
  // A genre the address names that the list does not have (none of its titles are left) can still be taken off.
  const asked = genresOf(state.genre);
  const every = [...genres, ...asked.filter((name) => !genres.some((g) => g.name === name)).map((name) => ({ name, count: 0 }))];
  const chosen = every.filter((g) => asked.includes(g.name)).map((g) => g.name);
  const list = every.length > 1 || chosen.length ? genreList(every, chosen, change) : null;
  bar.append(h('div', { class: 'pills' },
    list ? list.button : null,
    pill(t('Unwatched'), 'unseen', !!state.unwatched, () => change({ unwatched: !state.unwatched }), { aria: t('Only what is not watched yet') }),
    onLucky ? pill(t('I’m lucky'), 'dice', false, (e) => onLucky(e.currentTarget), { cls: 'lucky', aria: t('I’m lucky: start something at random') }) : null));
  const wrap = h('div', { class: 'filter-wrap' }, bar, list ? list.panel : null);
  // The row of buttons by itself: it goes up into the title's line where that has room (see fit.js).
  wrap.bar = bar;
  return wrap;
}

/**
 * The genres as one button of the bar and the list it opens under it. The button names what is chosen ("Genres",
 * "Comedy", "Comedy, Family", "Comedy +2") and is lit while anything is; in the list every genre is a press on or
 * off, and "All genres" takes them all off.
 */
function genreList(every, chosen, change) {
  const set = (names, pressed) => {
    genrePressed = pressed;
    // In the order of the list, whatever order they were pressed in.
    change({ genre: every.filter((g) => names.includes(g.name)).map((g) => g.name).join('|') });
  };
  const all = h('button', { type: 'button', class: 'chip-btn', 'aria-pressed': String(!chosen.length), onclick: () => set([], '') }, t('All genres'));
  const chips = every.map((g) => {
    const on = chosen.includes(g.name);
    return h('button', { type: 'button', class: 'chip-btn', 'aria-pressed': String(on), 'data-genre': g.name,
      onclick: () => set(on ? chosen.filter((name) => name !== g.name) : [...chosen, g.name], g.name) },
    g.name, g.count ? h('span', { class: 'n' }, String(g.count)) : null);
  });
  const panel = h('div', { class: 'genre-list', id: 'genre-list', role: 'group', 'aria-label': t('Genres'), hidden: !genresOpen }, all, chips);
  const label = !chosen.length ? t('Genres') : chosen.length <= 2 ? chosen.join(', ') : `${chosen[0]} +${chosen.length - 1}`;
  const said = chosen.length ? t('Genres: {0}', chosen.join(', ')) : t('Genres');
  const button = h('button', {
    type: 'button', class: `pill genres${chosen.length ? ' on' : ''}`, 'aria-expanded': String(genresOpen), 'aria-controls': 'genre-list', title: said, 'aria-label': said,
    onclick: () => {
      genresOpen = !genresOpen;
      panel.hidden = !genresOpen;
      button.setAttribute('aria-expanded', String(genresOpen));
    },
  }, icon('tag'), h('span', { class: 'pill-label' }, label), h('span', { class: 'chev' }, icon('chevron')));
  if (genresOpen && genrePressed !== null) {
    // Drawn again after a press: the keyboard is put back on the genre that was pressed.
    const again = genrePressed ? chips.find((c) => c.dataset.genre === genrePressed) : all;
    if (again) onceShown(again, () => again.focus({ preventScroll: true }));
  }
  genrePressed = null;
  return { button, panel };
}

/**
 * Picks a title at random among those `params` asks for, one not watched yet where there is one, and starts it: a
 * film as it is, a show at its next episode.
 */
export async function lucky(params, onClose, button) {
  if (button) button.disabled = true;
  try {
    const pick = async (extra) => (await api.get(`/items${api.query({ ...params, ...extra, sort: 'random', order: '', limit: 1, offset: '' })}`)).items[0];
    const it = (await pick({ unplayed: 'true' })) || (await pick({ unplayed: '' }));
    if (!it) {
      toast(t('There is nothing here to pick from.'));
      return;
    }
    let target = it;
    if (it.kind === 'show' || it.kind === 'season') {
      target = (await api.get(`/items/${it.id}`)).play_next;
      if (!target) {
        toast(t('“{0}” has no episodes to play.', it.title));
        return;
      }
    }
    toast(t('Starting “{0}”', it.title));
    stopMusic();
    // A film begun before goes on from where it was left.
    const begun = target.state && !target.state.played && target.state.position > 20;
    await playItem(target, { start: begun ? undefined : 0, onClose }).catch(playError);
  } catch (e) {
    toast(e.message || String(e), 'error');
  } finally {
    if (button) button.disabled = false;
  }
}

/**
 * "Continue watching" as one line that opens: at most three titles, each watched for twenty minutes or more. Open
 * or folded is remembered. `card` may give each a button that takes it out of the row.
 */
export function resumeStrip(items, card) {
  let open = prefs.get('resumeOpen', '0') === '1';
  const body = h('div', { class: 'scroller resume', hidden: !open }, items.map(card));
  const chevron = h('span', { class: 'chev' }, icon('chevron'));
  const head = h('button', {
    type: 'button', class: 'fold', 'aria-expanded': String(open),
    onclick: () => {
      open = !open;
      prefs.set('resumeOpen', open ? '1' : '0');
      body.hidden = !open;
      head.setAttribute('aria-expanded', String(open));
    },
  }, icon('play'), h('span', {}, t('Continue watching')), h('span', { class: 'n' }, String(items.length)), chevron);
  return h('section', { class: 'resume-strip' }, head, body);
}

/** The titles worth going on with: begun, not finished, twenty minutes or more in. */
export const worthResuming = (items) => items.filter((i) => i.state && !i.state.played && i.state.position >= 1200).slice(0, 3);
