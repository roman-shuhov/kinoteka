// Pages: home, libraries, item pages, collections, people and search.

import { api } from './api.js';
import { h, icon, fmt, img, posterCard, wideCard, wideArt, cardFor, noPoster, languageBoxes, toast, run, infinite, dialog, confirmDialog, scoreBadge, sourceMark, storedPath, withRemove } from './ui.js';
import { playItem, playError, autoVersion } from './player.js';
import { who } from './auth.js';
import { airingCards } from './live.js';
import { musicSection, playThemeQuietly, stopMusic, themeButton } from './music.js';
import { contactSheet, shot, groupByDay } from './photos.js';
import { moreActions, editCollection, newCollection, deleteCollection, fetchDetails, mediaCost, deleteFromDisk } from './editor.js';
import { t, tn, tServer } from './i18n.js';
import { filterBar, lucky, prefs, resumeStrip, worthResuming, defaultOrder, SORT_KEYS, startPage } from './browse.js';
import { shareLine } from './fit.js';
import { tabOfLibrary } from './tabs.js';
import { televisionButton } from './castbar.js';
import { ABOUT_SOMEONE, subjectFacts, overviewText, aboutSection, photosSection, videosSection, fetchSubjectButton, downloadsLine,
  subjectCard, addCard, addHeadButton, lookAgainButton } from './subject.js';

// A film starting silences whatever music was playing.
const play = (item, opts) => { stopMusic(); return playItem(item, opts).catch(playError); };
const row = (title, cards, href, allLabel) =>
  h('section', { class: 'row' },
    h('div', { class: 'row-head' }, h('h2', {}, href ? h('a', { href, 'data-nav': 'skip' }, title) : title), href && allLabel ? h('a', { class: 'all', href, 'data-nav': 'skip' }, allLabel) : null),
    h('div', { class: 'scroller' }, cards));

function scanBanner(libraries) {
  const busy = libraries.filter((l) => l.scan && (l.scan.running || l.scan.queued));
  if (!busy.length) return null;
  const l = busy[0];
  const text = l.scan.running
    ? t`Scanning ${l.name}: ${tServer(l.scan.phase).toLowerCase()}${l.scan.total ? ` (${t('{0} of {1}', l.scan.done, l.scan.total)})` : ''}`
    : t`${l.name} is waiting to be scanned`;
  return h('div', { class: 'banner' }, h('span', { class: 'status busy' }, h('span', { class: 'dot' }), text));
}

/**
 * A line that says how far a run is, while it has titles left to count: details being fetched, or trailers, extras
 * and music coming down. A run is also busy with the series, studios and people of the films and with their videos,
 * which count no titles and which no page waits for: the line is away then (it never says "0 of 0"), and comes back
 * if titles are counted again. While details arrive, a page that is cheap to draw again (`redraw`) follows along, so
 * posters appear as they come; otherwise only the line counts, and the page is drawn again when the titles are
 * through.
 */
async function fetchBanner(ctx, redraw) {
  let p;
  try { p = await api.get('/fetch/progress'); } catch { return null; }
  if (!p.running) return null;
  const counting = () => p.running && p.done < p.total;
  const text = h('span', {});
  const line = h('div', { class: 'banner' }, h('span', { class: 'status busy' }, h('span', { class: 'dot' }), text));
  const say = () => {
    line.hidden = !counting();
    text.textContent = p.phase === 'media' ? t`Getting trailers, extras and music: ${p.done} of ${p.total} titles` : t`Fetching details: ${p.done} of ${p.total}`;
  };
  say();
  const again = () => ctx.later(async () => {
    const was = counting() && p.phase;
    if (redraw && was === 'details') { ctx.refresh(); return; }
    try { p = await api.get('/fetch/progress'); } catch { return; }
    // The titles that were counted are through: the page shows what came for them.
    if (was && (!counting() || p.phase !== was)) { ctx.refresh(); return; }
    say();
    if (p.running) again();
  }, 3000);
  again();
  return line;
}

/** Where fetching stands, for whoever may start it; nothing for anyone else. */
async function fetchState() {
  if (!who.can_manage) return null;
  try { return await api.get('/fetch'); } catch { return null; }
}

// Translated where they are used.
const MEDIA_WORDS = { trailer: 'trailer', extras: 'extras', theme: 'theme music' };
const listed = (words) => (words.length > 1 ? `${words.slice(0, -1).join(', ')} ${t('and')} ${words[words.length - 1]}` : words[0] || '');

/**
 * What "Fetch all" asks before it starts: which media should come along
 * with the details. The answer is kept as the setting, so every later fetch
 * gets the same. Resolves to true once a run was asked for.
 */
function fetchAllDialog(f) {
  const n = f.waiting;
  return dialog(n === 1 ? t('Fetch this title') : t('Fetch all'), (close) => {
    const kinds = new Set(f.media.kinds);
    const boxes = {};
    const sync = () => {
      // Every extra includes the trailer.
      if (boxes.extras.checked) boxes.trailer.checked = true;
      boxes.trailer.disabled = !f.media.downloader || boxes.extras.checked;
    };
    const box = (kind, label) => {
      boxes[kind] = h('input', { type: 'checkbox', value: kind, checked: kinds.has(kind), disabled: !f.media.downloader, onchange: sync });
      return h('label', { class: 'choice' }, boxes[kind], h('span', {}, label));
    };
    const choices = h('div', { class: 'choices' }, box('trailer', t('The trailer')), box('extras', t('Every extra TMDB lists')), box('theme', t('Theme music')));
    sync();
    const go = h('button', { class: 'btn primary', type: 'button', onclick: () => run(go, async () => {
      const wanted = ['trailer', 'extras', 'theme'].filter((k) => boxes[k].checked && (k !== 'trailer' || !boxes.extras.checked || kinds.has('trailer')));
      if (wanted.join() !== f.media.kinds.join()) await api.put('/settings', { 'fetch.media': wanted });
      await api.post('/fetch/run', {});
      close(true);
    }) }, t('Fetch'));
    return {
      body: h('div', {},
        h('p', { class: 'lede', style: { margin: '0 0 1.1rem' } },
          tn(n, 'One film or show gets a description, cast, poster and name from TMDB. A title that cannot be placed with certainty is left as it is, for you to pick.',
            '{0} films and shows get a description, cast, poster and name from TMDB. A title that cannot be placed with certainty is left as it is, for you to pick.')),
        h('fieldset', { class: 'field fetch-media', style: { marginTop: 0 } }, h('legend', {}, t('Also get')), choices,
          h('span', { class: 'hint' }, f.media.downloader
            ? t`These come from YouTube through yt-dlp after the details, title by title, and stay on this server. ${mediaCost(f.media.keep_free_gb)} What you tick here is kept: every later fetch gets the same.`
            : t('These need yt-dlp on the server; it was not found.')))),
      footer: [h('button', { class: 'btn', type: 'button', onclick: () => close(false) }, t('Cancel')), go],
    };
  });
}

/**
 * One line that offers to fetch what is missing, with one button: details
 * for the titles that have none, or the media chosen for a fetch to get.
 * It can be put away; Settings keeps the same button.
 */
function fetchOffer(ctx, f) {
  if (!f || !f.possible || f.run.running) return null;
  const media = f.media.kinds.length && f.media.downloader ? f.media.waiting : 0;
  let text;
  let button;
  // Details for titles that have none: asked for through a window that also offers the media. The rest starts at once.
  let start = async () => { await api.post('/fetch/run', {}); return true; };
  if (f.waiting) {
    text = tn(f.waiting, '{0} film or show has no details yet.', '{0} films and shows have no details yet.');
    button = f.waiting === 1 ? t('Fetch it') : t('Fetch all');
    start = () => fetchAllDialog(f);
  } else if (f.other_language) {
    text = tn(f.other_language, '{0} film or show has details in another language than the one chosen.', '{0} films and shows have details in another language than the one chosen.');
    button = f.other_language === 1 ? t('Fetch it again') : t('Fetch them again');
  } else if (media) {
    text = tn(media, '{0} film or show is waiting for its {1}.', '{0} films and shows are waiting for their {1}.', listed(f.media.kinds.map((k) => t(MEDIA_WORDS[k]))));
    button = media === 1 ? t('Get it') : t('Get them all');
  } else {
    return null;
  }
  // Put away for these very numbers; when more titles arrive, the line is back.
  const mark = `${f.waiting}/${f.other_language}/${media}`;
  try { if (localStorage.getItem('fetch-offer-hidden') === mark) return null; } catch { /* storage unavailable */ }
  // A run that gave up says why here too, where the button to try again is.
  const early = f.run.error ? t` The last run ended early: ${f.run.error.replace(/\.$/, '')}.` : '';
  const line = h('div', { class: 'banner offer' }, h('span', {}, text, early ? h('span', { class: 'early' }, early) : null),
    h('div', { class: 'btn-row' },
      h('button', { class: 'btn small primary', type: 'button', onclick: (e) => run(e.currentTarget, async () => {
        if (await start()) ctx.refresh();
      }) }, button),
      h('button', { class: 'btn small quiet', type: 'button', onclick: () => {
        try { localStorage.setItem('fetch-offer-hidden', mark); } catch { /* storage unavailable */ }
        line.remove();
      } }, t('Not now'))));
  return line;
}

/**
 * What the button on a card does: fetches that one title. Where it is not
 * plain which title it is, the Fetch window opens for someone to say.
 */
function fetchAtOneClick(ctx, f) {
  if (!f || !f.possible) return null;
  return async (it, button) => {
    button.disabled = true;
    button.classList.add('busy');
    try {
      const r = await api.post(`/items/${it.id}/fetch/auto`, {});
      if (r.fetched) {
        toast(t('Fetched “{0}”', r.item ? r.item.title : it.title) + (r.media_queued ? tn(r.media_queued, '; {0} download is queued', '; {0} downloads are queued') : ''));
        ctx.refresh();
      } else {
        toast(r.why);
        if (await fetchDetails(it)) ctx.refresh();
      }
    } catch (e) {
      toast(e.message, 'error');
    } finally {
      button.disabled = false;
      button.classList.remove('busy');
    }
  };
}

/**
 * The start page: tiles of every film, or every show, at once. One press switches between the two and sorts them;
 * the search box over the page narrows them as it is typed into, and an empty box shows them all. "Continue
 * watching" is one folded line over them, with at most the three titles last watched for twenty minutes or more.
 */
export async function homeView(ctx) {
  const q = ctx.query;
  const text = (q.get('q') || '').trim();
  const [data, fetching, fetchInfo] = await Promise.all([api.get('/home'), fetchBanner(ctx, !text), fetchState()]);
  if (!data.libraries.length) {
    return h('div', { class: 'empty' },
      h('h1', {}, t('Nothing on the shelves yet')),
      h('p', {}, t('Point Kinoteka at a folder of movies, shows, photos or home videos. It reads what is already there — files, artwork, subtitles, extras — and never moves or changes them.')),
      h('a', { class: 'btn primary', href: '#/settings' }, t('Add a library')));
  }
  const kinds = [data.libraries.some((l) => l.kind === 'movies') && 'movie', data.libraries.some((l) => l.kind === 'shows') && 'show'].filter(Boolean);
  const start = startPage(data.libraries);
  const page = h('div', { class: 'page home' });
  const banner = scanBanner(data.libraries);
  if (banner) {
    page.append(banner);
    // Whatever a fetch is doing meanwhile: the scan's own line keeps counting.
    ctx.later(() => ctx.refresh(), 3000);
  }
  if (fetching) page.append(fetching);
  const offer = fetchOffer(ctx, fetchInfo);
  if (offer) page.append(offer);
  const playCard = (it) => wideCard(it, { play: true, onclick: () => play(it, { onClose: ctx.refresh }) });
  // In "Continue watching" a card can be taken out of the row. Not in the public demo, where nothing changes.
  const resumeCard = (it) => (who.demo ? playCard(it) : withRemove(playCard(it), it.kind === 'episode' && it.root_title ? it.root_title : it.title, {
    aside: () => api.post(`/items/${it.id}/aside`), back: () => api.del(`/items/${it.id}/aside`), after: ctx.redraw,
  }));
  if (!kinds.length) {
    // Only photos and home videos: their libraries, as rows.
    for (const r of data.rows) page.append(row(r.library.name, r.items.map((it) => cardFor(it)), `#/library/${r.library.id}`, t`See all ${r.library.item_count}`));
    return page;
  }

  // The start page is every film (or every show, where there are no films); a search may list the other kind.
  const wanted = text ? q.get('kind') || start.kind : start.kind;
  const state = {
    kind: kinds.includes(wanted) ? wanted : kinds[0],
    sort: SORT_KEYS.includes(q.get('sort')) ? q.get('sort') : prefs.get('sort', 'title'),
    genre: q.get('genre') || '',
    unwatched: q.get('unwatched') === '1',
  };
  state.order = ['asc', 'desc'].includes(q.get('order')) ? q.get('order') : prefs.get(`order.${state.sort}`, defaultOrder(state.sort));
  // The search box suggests names for what is shown here.
  prefs.set('kind', state.kind);
  const change = (partial) => {
    const next = { ...state, ...partial };
    if (partial.kind) next.genre = '';
    prefs.set('kind', next.kind);
    prefs.set('sort', next.sort);
    prefs.set(`order.${next.sort}`, next.order);
    ctx.go(`#/${api.query({ q: text, kind: next.kind, sort: next.sort, order: next.order, genre: next.genre, unwatched: next.unwatched ? '1' : '' })}`);
  };
  const params = { kind: state.kind, q: text, genre: state.genre, unplayed: state.unwatched ? 'true' : '' };

  const resume = worthResuming(data.resume);
  if (resume.length && !text) page.append(resumeStrip(resume, resumeCard));
  const genres = (await api.get(`/genres${api.query({ kind: state.kind })}`)).genres;
  const count = h('span', { class: 'count' });
  const title = text ? null : h('div', { class: 'page-head' }, h('h1', {}, start.label, count));
  const filters = filterBar(state, change, { kinds: text ? kinds : [], genres, onLucky: (button) => lucky(params, ctx.refresh, button) });
  page.append(title || '', filters);
  // The order, the genres and the rest stand on the title's line where it has room for them.
  if (title) shareLine(title, filters.bar, ctx);

  const head = h('span', {});
  const keep = who.can_manage ? h('button', { class: 'btn small quiet', type: 'button', onclick: async () => {
    const id = await newCollection({ name: text, rule: { q: text, kind: state.kind } });
    if (id) ctx.go(`#/collection/${id}`);
  } }, icon('stack'), t('Keep as a collection')) : null;
  const grid = h('div', { class: 'grid' });
  page.append(h('div', { class: 'found', hidden: !text }, head, keep), grid);
  const onFetch = fetchAtOneClick(ctx, fetchInfo);
  let offset = 0;
  const load = async () => {
    // A series of films is one card, the way it is in a library; a search or a filter lists the films themselves.
    const res = await api.get(`/items${api.query({ ...params, sort: state.sort, order: state.order, limit: 60, offset, group: state.kind === 'movie' ? 'series' : '' })}`);
    if (!offset) {
      head.textContent = t('Found: {0}', res.total);
      count.textContent = String(res.total);
      if (!res.total) {
        grid.replaceWith(h('p', { class: 'lede' }, text ? t('Nothing matches “{0}”.', text)
          : state.genre || state.unwatched ? t('Nothing matches these filters.')
            : state.kind === 'movie' ? t('No films yet.') : t('No shows yet.')));
      }
    }
    grid.append(...res.items.map((it) => posterCard(it, { series: res.grouped, onFetch })));
    offset += res.items.length;
    return offset < res.total;
  };
  if (await load()) ctx.cleanup(infinite(grid, load));
  if (text) page.append(...await moreFound(text, state, kinds, change));
  return page;
}

/**
 * What a search finds beyond the tiles: how many of the other kind match (a press shows them), and episodes, home
 * videos and photos whose names match.
 */
async function moreFound(text, state, kinds, change) {
  const other = kinds.find((k) => k !== state.kind);
  const [others, rest] = await Promise.all([
    other ? api.get(`/items${api.query({ kind: other, q: text, limit: 1 })}`) : null,
    api.get(`/items${api.query({ kind: 'episode,video,photo', q: text, limit: 60 })}`),
  ]);
  const out = [];
  if (others && others.total) {
    out.push(h('p', { class: 'also' }, h('button', { type: 'button', class: 'pill', onclick: () => change({ kind: other }) },
      icon(other === 'movie' ? 'film' : 'show'),
      h('span', {}, other === 'movie' ? tn(others.total, '{0} film matches too', '{0} films match too') : tn(others.total, '{0} show matches too', '{0} shows match too')))));
  }
  const groups = [[t('Episodes'), 'episode'], [t('Videos'), 'video'], [t('Photos'), 'photo']];
  for (const [label, kind] of groups) {
    const items = rest.items.filter((i) => i.kind === kind);
    if (!items.length) continue;
    out.push(h('section', { class: 'found-more' }, h('h2', {}, label),
      kind === 'photo' ? contactSheet(items) : h('div', { class: 'grid wide' }, items.map((it) => cardFor(it)))));
  }
  return out;
}

function collectionCard(c) {
  if (ABOUT_SOMEONE.includes(c.kind)) return subjectCard(c);
  const covers = c.covers.filter(Boolean).slice(0, 4);
  const art = h('div', { class: 'art' }, c.poster ? img(c.poster, { widths: [240, 320, 480], sizes: '(max-width: 700px) 30vw, 13vw' })
    : covers.length
      ? h('div', { class: `mosaic ${covers.length < 4 ? 'one' : ''}` }, (covers.length < 4 ? covers.slice(0, 1) : covers).map((u) => img(u, { widths: [240, 480], sizes: '13vw' })))
      : h('div', { class: 'blank' }, c.name),
    // A studio's logo, on a plate of its own: most logos are dark on nothing.
    c.logo ? h('span', { class: 'logo-plate on-card' }, h('img', { src: `${c.logo}?w=240`, alt: '', loading: 'lazy' })) : null,
    // All of its films are kept with one storage service.
    sourceMark(c));
  return h('a', { class: 'card', href: `#/collection/${c.id}`, title: c.name }, art, h('div', { class: 'title' }, c.name),
    h('div', { class: 'sub' }, tn(c.count, '{0} title', '{0} titles')));
}

// ───────────────────────────── libraries ─────────────────────────────

export async function libraryView(ctx, id) {
  const lib = ctx.libraries.find((l) => String(l.id) === String(id));
  if (!lib) return notFound(t('This library no longer exists.'));
  const q = ctx.query;
  const page = h('div', { class: 'page' });
  const setQuery = (changes) => ctx.go(`#/library/${id}${api.query({ ...Object.fromEntries(q), ...changes })}`);

  if (lib.kind === 'movies' || lib.kind === 'shows') {
    const kind = lib.kind === 'movies' ? 'movie' : 'show';
    const state = { sort: SORT_KEYS.includes(q.get('sort')) ? q.get('sort') : 'title', genre: q.get('genre') || '', unwatched: q.get('unwatched') === '1' };
    state.order = ['asc', 'desc'].includes(q.get('order')) ? q.get('order') : defaultOrder(state.sort);
    const change = (partial) => {
      const next = { ...state, ...partial };
      setQuery({ sort: next.sort, order: next.order, genre: next.genre, unwatched: next.unwatched ? '1' : '' });
    };
    const genres = (await api.get(`/genres?library=${id}`)).genres;
    const params = { library: id, kind, genre: state.genre, unplayed: state.unwatched ? 'true' : '' };
    const head = h('div', { class: 'page-head' }, h('h1', {}, lib.name, h('span', { class: 'count' })));
    const grid = h('div', { class: 'grid' });
    const [fetching, fetchInfo] = await Promise.all([fetchBanner(ctx, false), fetchState()]);
    if (fetching) page.append(fetching);
    const offer = fetchOffer(ctx, fetchInfo);
    if (offer) page.append(offer);
    const onFetch = fetchAtOneClick(ctx, fetchInfo);
    const filters = filterBar(state, change, { genres, onLucky: (button) => lucky(params, ctx.refresh, button) });
    page.append(head, filters, grid);
    shareLine(head, filters.bar, ctx);
    let offset = 0;
    const load = async () => {
      // A series of films is one card here; a filter lists the films themselves.
      const res = await api.get(`/items${api.query({ ...params, sort: state.sort, order: state.order, limit: 60, offset, group: kind === 'movie' ? 'series' : '' })}`);
      head.querySelector('.count').textContent = String(res.total);
      grid.append(...res.items.map((it) => posterCard(it, { series: res.grouped, onFetch })));
      offset += res.items.length;
      if (!res.total) grid.replaceWith(h('p', { class: 'lede' }, state.genre || state.unwatched ? t('Nothing matches these filters.') : t('Nothing was found in this library’s folders yet.')));
      return offset < res.total;
    };
    if (await load()) ctx.cleanup(infinite(grid, load));
    return page;
  }

  // Photos and home videos: a timeline by day, or albums by folder.
  const view = q.get('view') || (lib.kind === 'photos' ? 'timeline' : 'albums');
  const kinds = lib.kind === 'photos' ? 'photo,video' : 'video';
  page.append(h('div', { class: 'page-head' }, h('h1', {}, lib.name, h('span', { class: 'count' })),
    h('div', { class: 'seg', role: 'group', 'aria-label': t('View') },
      h('button', { type: 'button', 'aria-pressed': String(view === 'timeline'), onclick: () => setQuery({ view: 'timeline' }) }, t('By date')),
      h('button', { type: 'button', 'aria-pressed': String(view === 'albums'), onclick: () => setQuery({ view: 'albums' }) }, t('Albums')))));
  if (view === 'albums') {
    const res = await api.get(`/items${api.query({ library: id, kind: 'album', sort: 'title', limit: 500 })}`);
    page.querySelector('.count').textContent = String(res.total);
    page.append(res.total ? h('div', { class: 'grid wide' }, res.items.map((a) => wideCard(a, { sub: `${a.original_title && a.original_title !== a.title ? `${a.original_title}   ` : ''}${tn(a.children, '{0} item', '{0} items')}` })))
      : h('p', { class: 'lede' }, t('Nothing was found in this library’s folders yet.')));
    return page;
  }
  const all = [];
  const days = h('div', {});
  page.append(days);
  let offset = 0;
  let lastDay = null;
  const load = async () => {
    const res = await api.get(`/items${api.query({ library: id, kind: kinds, sort: 'taken', order: 'desc', limit: 240, offset })}`);
    page.querySelector('.count').textContent = String(res.total);
    for (const group of groupByDay(res.items)) {
      all.push(...group.items);
      // A day may continue across pages: keep filling the same sheet.
      if (lastDay && lastDay.key === group.key) {
        lastDay.sheet.append(...group.items.map((it) => shot(it, all)));
        lastDay.count += group.items.length;
      } else {
        const sheet = contactSheet(group.items, all);
        lastDay = { key: group.key, sheet, count: group.items.length };
        days.append(h('section', { class: 'day' }, h('h2', {}, group.items[0].taken_at ? fmt.day(group.items[0].taken_at) : t('Undated')), sheet));
      }
    }
    offset += res.items.length;
    if (!res.total) days.append(h('p', { class: 'lede' }, t('Nothing was found in this library’s folders yet.')));
    return offset < res.total;
  };
  if (await load()) ctx.cleanup(infinite(days, load));
  return page;
}

// ───────────────────────────── item pages ─────────────────────────────

function notFound(text) {
  return h('div', { class: 'empty' }, h('h1', {}, t('Not here')), h('p', {}, text), h('a', { class: 'btn', href: '#/' }, t('Go to the start page')));
}

/** How a title is rated, with a lock where it asks for the adult PIN before it plays. */
function rated(item) {
  if (!item.locked) return item.content_rating;
  return h('span', { class: 'pin-fact', title: t('Asks for the PIN') }, icon('lock'), item.content_rating || t('PIN'));
}

function facts(pairs) {
  const shown = pairs.filter(([, v]) => v !== null && v !== undefined && v !== '');
  return shown.length ? h('dl', { class: 'facts' }, shown.map(([k, v]) => h('div', {}, h('dt', {}, k), h('dd', {}, v)))) : null;
}

function playButtons(item, ctx, target) {
  const what = target || item;
  const s = what.state;
  const inProgress = s && !s.played && s.position > 20;
  const done = () => ctx.refresh();
  // A film in more than one version: the play button plays the one this device takes best, and a small arrow on
  // its right lists them all, to play another.
  const versions = what === item && (item.files || []).length > 1 ? item.files : null;
  const primary = (label, opts) => {
    const go = h('button', { class: 'btn primary', type: 'button', onclick: () => play(what, { ...opts, onClose: done }) }, icon('play'), label);
    return versions ? versionSplit(go, versions, (fileId) => play(what, { ...opts, fileId, onClose: done })) : go;
  };
  const out = [];
  if (inProgress) {
    out.push(primary(t`Resume from ${fmt.clock(s.position)}`, {}),
      h('button', { class: 'btn', type: 'button', onclick: () => play(what, { start: 0, onClose: done }) }, t('Start over')));
  } else {
    const label = what !== item ? t`Play ${fmt.episode(what)}` : t('Play');
    out.push(primary(label, { start: 0 }));
  }
  out.push(tvButton(what, done));
  return out;
}

/** What each version of a film is called: its own label or its picture's height, told apart by size where two match. */
function versionNames(files) {
  const names = files.map((f) => f.label || (f.video ? `${f.video.height}p` : t('Version')));
  return (f) => {
    const n = files.indexOf(f);
    return names.indexOf(names[n]) !== names.lastIndexOf(names[n]) ? `${names[n]}, ${fmt.bytes(f.size)}` : names[n];
  };
}

/**
 * A play button with a small arrow on its right. The button plays the version `autoVersion` picks; the arrow
 * lists the versions by their picture, and the one pressed plays.
 */
function versionSplit(go, files, playFile) {
  const name = versionNames(files);
  const auto = autoVersion(files);
  const about = (f) => [f.video ? `${f.video.codec.toUpperCase()}${f.video.hdr ? ' HDR' : ''}` : null, fmt.bytes(f.size)].filter(Boolean).join(' · ');
  const arrow = h('button', { class: 'btn primary split-arrow', type: 'button', 'aria-haspopup': 'menu', 'aria-expanded': 'false',
    'aria-label': t('Choose a version'), title: t('Choose a version'), onclick: () => (menu ? close() : open()) }, icon('chevron'));
  const wrap = h('span', { class: 'split' }, go, arrow);
  let menu = null;
  const away = (e) => { if (!wrap.contains(e.target)) close(); };
  const keys = (e) => {
    if (!menu) return;
    const items = [...menu.querySelectorAll('button')];
    const at = items.indexOf(document.activeElement);
    if (e.key === 'Escape') { close(); arrow.focus(); } else if (e.key === 'ArrowDown') items[(at + 1) % items.length].focus();
    else if (e.key === 'ArrowUp') items[(at - 1 + items.length) % items.length].focus();
    else if (e.key !== 'Tab') return;
    if (e.key === 'Tab') { close(); return; }
    e.preventDefault();
    e.stopPropagation();
  };
  function close() {
    if (!menu) return;
    menu.remove();
    menu = null;
    arrow.setAttribute('aria-expanded', 'false');
    document.removeEventListener('pointerdown', away, true);
    document.removeEventListener('keydown', keys, true);
  }
  function open() {
    const entry = (label, small, fn) => h('button', { type: 'button', role: 'menuitem', onclick: () => { close(); fn(); } },
      h('span', { class: 'grow' }, label), small ? h('small', {}, small) : null);
    menu = h('div', { class: 'drop-menu', role: 'menu', 'aria-label': t('Versions') },
      entry(t`Automatic (${name(auto)})`, null, () => go.click()),
      files.map((f) => entry(name(f), about(f), () => playFile(f.id))));
    wrap.append(menu);
    arrow.setAttribute('aria-expanded', 'true');
    document.addEventListener('pointerdown', away, true);
    document.addEventListener('keydown', keys, true);
    menu.querySelector('button').focus();
  }
  return wrap;
}

/** Plays on a television, from where it was left; the player is then its remote. */
const tvButton = (what, done) => televisionButton((tv) => play(what, { tv, onClose: done }));

function watchedButton(item, ctx) {
  const all = item.kind === 'show' || item.kind === 'season';
  const watched = all ? item.unplayed === 0 && item.children > 0 : !!(item.state && item.state.played);
  return h('button', {
    class: 'btn', type: 'button', 'aria-pressed': String(watched),
    onclick: (e) => run(e.currentTarget, async () => {
      if (watched) await api.del(`/items/${item.id}/played`);
      else await api.post(`/items/${item.id}/played`);
      ctx.refresh();
    }),
  }, watched ? icon('check') : null, watched ? t('Watched') : t('Mark as watched'));
}

function hero(item, { kicker, body, wide, art, extra }) {
  const backdrop = item.images.backdrop;
  const posterUrl = wide ? item.images.thumb : item.images.poster;
  // A title logo replaces the text title, but only once it has really loaded.
  const title = h('h1', {}, item.title);
  const logo = item.images.logo ? h('img', {
    class: 'logo', src: `${item.images.logo}?w=780`, alt: '', hidden: true,
    onload: (e) => { if (e.target.naturalWidth > 40) { e.target.hidden = false; title.classList.add('sr-only'); } },
  }) : null;
  return h('div', { class: `hero${extra ? ` ${extra}` : ''}` },
    backdrop ? h('div', { class: 'backdrop' }, img(backdrop, { widths: [780, 1280, 1920], sizes: '100vw', eager: true })) : null,
    h('div', { class: 'hero-body' },
      art || h('div', { class: `poster ${wide ? 'wide' : ''}` },
        posterUrl ? img(posterUrl, { widths: [320, 480, 780], sizes: '18vw', eager: true }) : noPoster(item, item.title, '18vw')),
      h('div', { class: 'hero-text' }, kicker ? h('p', { class: 'kicker' }, kicker) : null, logo, title, body)));
}

function peopleSection(item) {
  if (!item.credits.length) return null;
  const roleName = { director: t('Director'), writer: t('Writer'), creator: t('Creator') };
  return h('section', { class: 'section flush' }, h('h2', {}, t('Cast and crew')),
    h('div', { class: 'scroller' }, item.credits.map((c) => h('a', { class: 'person', href: `#/person/${c.person_id}` },
      h('div', { class: 'face' }, c.image ? h('img', { src: `${c.image}?w=160`, alt: '', loading: 'lazy' }) : c.name.split(/\s+/).map((w) => w[0]).slice(0, 2).join('')),
      h('div', { class: 'name' }, c.name), h('div', { class: 'role' }, c.role === 'actor' ? (c.character || '') : roleName[c.role] || c.role)))));
}

function extrasSection(item, ctx) {
  if (!item.extras.length) return null;
  return h('section', { class: 'section flush' }, h('h2', {}, t('Extras')),
    h('div', { class: 'scroller' }, item.extras.map((f) => wideCard({ ...item, kind: 'video', duration: f.duration, state: null, unplayed: null }, {
      title: f.label || f.extra_label, sub: f.extra_label, image: f.thumb, play: true, onclick: () => play(item, { fileId: f.id, onClose: ctx.refresh }),
    }))));
}

function fileSection(item, ctx) {
  if (!item.files.length) return null;
  const name = versionNames(item.files);
  const rows = [];
  for (const f of item.files) {
    const v = f.video;
    if (f.path) rows.push([t('File'), h('span', { class: 'path' }, storedPath(f.path, item.source))]);
    if (v) rows.push([t('Video'), `${v.codec.toUpperCase()} ${v.width}×${v.height}${v.hdr ? ' HDR' : ''}${v.bit_depth > 8 ? ` ${v.bit_depth}-bit` : ''}, ${Math.round(v.fps * 100) / 100} fps`]);
    if (f.audio.length) rows.push([t('Audio'), f.audio.map((a) => a.label).join('; ')]);
    if (f.subtitles.length) rows.push([t('Subtitles'), f.subtitles.map((s) => s.label).join('; ')]);
    rows.push([t('Size'), `${fmt.bytes(f.size)}${f.container ? `, ${f.container.toUpperCase()}` : ''}${f.duration ? `, ${fmt.duration(f.duration)}` : ''}`]);
  }
  return h('section', { class: 'section' }, h('h2', {}, item.files.length > 1 ? t('Files') : t('File')),
    h('table', { class: 'spec' }, h('tbody', {}, rows.map(([k, v]) => h('tr', {}, h('th', { scope: 'row' }, k), h('td', {}, v))))),
    // A version that is another copy of the film is a title of its own on disk, and can go from there where
    // deleting is switched on.
    ctx && who.can_delete && item.files.some((f) => f.copy_item) ? h('div', { class: 'btn-row', style: { marginTop: '.6rem' } }, item.files.map((f) => (f.copy_item
      ? h('button', { class: 'btn small danger', type: 'button', title: f.path, onclick: async () => { if (await deleteFromDisk({ id: f.copy_item, title: `${item.title} (${name(f)})` })) ctx.refresh(); } },
        t`Delete the ${name(f)} copy…`) : null))) : null);
}

/** Music of a title, and its theme played softly when this device wants that. */
function music(item, ctx) {
  const [section, cleanup] = musicSection(item.music || []);
  ctx.cleanup(cleanup);
  ctx.cleanup(stopMusic);
  if (section) playThemeQuietly(item.music);
  return section;
}

/** On the page of a film or show whose details were never fetched: the same one click as on its card. */
function fetchNowButton(item, ctx) {
  if (item.fetched || !['movie', 'show'].includes(item.kind) || !who.can_manage) return null;
  const slot = h('span', { hidden: true });
  fetchState().then((f) => {
    const onFetch = fetchAtOneClick(ctx, f);
    if (onFetch) {
      slot.replaceWith(h('button', { class: 'btn', type: 'button', title: t('Fetch its details'), onclick: (e) => onFetch(item, e.currentTarget) },
        icon('fetch'), t('Fetch details')));
    }
  });
  return slot;
}

function moreButton(item, ctx) {
  if (!who.can_manage) return null; // editing, artwork and fetching are for admins
  return h('button', { class: 'btn', type: 'button', 'aria-label': t('More actions'), onclick: () => moreActions(item, ctx.refresh) }, icon('more'), t('More'));
}

/** Hides a title from every list, row and search, at one press and a question; a hidden one's banner shows it again. */
function hideButton(item, ctx) {
  if (!who.can_manage || item.hidden) return null;
  return h('button', { class: 'btn quiet', type: 'button', title: t('Leave it out of every list, row and search'), onclick: async () => {
    if (!await confirmDialog(t('Hide “{0}”?', item.title), t('It is left out of every list, row and search, on every device, until it is shown again. Its files stay where they are. Settings → Libraries lists what is hidden.'), t('Hide'))) return;
    await run(null, () => api.post(`/items/${item.id}/hide`));
    toast(t('“{0}” is hidden', item.title));
    ctx.refresh();
  } }, icon('hide'), t('Hide'));
}

export async function itemView(ctx, id) {
  let item;
  try {
    item = await api.get(`/items/${id}`);
  } catch (e) {
    return notFound(e.message);
  }
  // Its page lights the tab it was found under: a film's "Movies", which is the start page where that shows the one
  // library of films there is.
  const only = startPage(ctx.libraries).only;
  ctx.tab(tabOfLibrary(item.library_id, only ? only.id : null));
  switch (item.kind) {
    case 'season': return showPage(ctx, await api.get(`/items/${item.root_id || item.parent_id}`), item.index);
    case 'show': return showPage(ctx, item, ctx.query.get('season'));
    case 'album': return albumPage(ctx, item);
    case 'photo': ctx.go(`#/item/${item.parent_id}`); return h('div', {});
    default: return titlePage(ctx, item);
  }
}

/**
 * The collections a title is in: its series as a line of its own, one press from the whole series, then its studio's
 * and director's and the others, with its genres.
 */
function collectionLinks(item) {
  const cols = item.collections || [];
  const series = cols.filter((c) => c.kind === 'series');
  const others = cols.filter((c) => c.kind !== 'series');
  const kindIcon = { studio: 'studio', director: 'clapper', custom: 'stack' };
  return [
    ...series.map((c) => h('a', { class: 'part-of', href: `#/collection/${c.id}` }, icon('stack'),
      h('span', { class: 'what' }, h('span', { class: 'k' }, t('Part of a collection')), h('strong', {}, c.name)),
      c.count ? h('span', { class: 'n' }, tn(c.count, '{0} title', '{0} titles')) : null, icon('next'))),
    item.genres.length || others.length ? h('div', { class: 'chips' },
      others.map((c) => h('a', { class: 'chip with-icon', href: `#/collection/${c.id}` }, icon(kindIcon[c.kind] || 'stack'), c.name)),
      item.genres.map((g) => h('a', { class: 'chip', href: `#/${api.query({ kind: item.kind === 'show' ? 'show' : 'movie', genre: g })}` }, g))) : null,
  ];
}

/**
 * On the page of a film pinned from the release calendar: before anything else, that only its trailers and extras are
 * here and when the film comes out; for the owner, a press to unpin it. While its trailers are still being fetched the
 * page looks again now and then, for a few minutes. On a pinned show's page the same, of the show and the day it starts.
 */
function wantedNote(item, ctx) {
  if (!item.wanted) return null;
  const day = fmt.isoDay(item.release_date);
  const coming = item.release_date && item.release_date.slice(0, 10) > new Date().toISOString().slice(0, 10);
  const itself = item.kind === 'show'
    ? (day ? (coming ? t('The show itself starts {0}, and is not in your library.', day) : t('The show itself started {0}, and is not in your library.', day))
      : t('The show itself is not in your library.'))
    : day ? (coming ? t('The film itself comes out {0}, and is not in your library.', day) : t('The film itself came out {0}, and is not in your library.', day))
      : t('The film itself is not in your library.');
  const waiting = !item.extras.length && !(item.music || []).length;
  if (waiting) {
    const tries = (wantedNote.tries[item.id] = (wantedNote.tries[item.id] || 0) + 1);
    if (tries < 30) ctx.later(() => ctx.refresh(), 6000);
  }
  return h('div', { class: 'wanted-note', role: 'note' }, icon('clapper'),
    h('div', {},
      h('b', {}, t('Only its trailers and extras are here')),
      h('p', {}, [itself, waiting ? t('Its trailers and extras are on their way: they show up here as they come.') : null].filter(Boolean).join(' '))),
    // Whoever may pin may unpin; the public demo has no pins.
    !who.demo ? h('button', { class: 'btn small', type: 'button', onclick: (e) => run(e.currentTarget, async () => {
      await api.del(`/calendar/wanted/${item.id}`);
      toast(t('“{0}” is unpinned', item.title));
      if (history.length > 1) history.back();
      else location.hash = '#/';
    }) }, icon('pushpin'), t('Unpin')) : null);
}
wantedNote.tries = {};

/** On the page of a hidden title: that it is hidden, and for the owner a press to show it again. */
function hiddenNote(item, ctx) {
  if (!item.hidden) return null;
  return h('div', { class: 'banner hidden-note' }, h('span', {}, icon('hide'), t('Hidden: this title is left out of every list and search.')),
    who.can_manage ? h('button', { class: 'btn small', type: 'button', onclick: (e) => run(e.currentTarget, async () => {
      await api.del(`/items/${item.id}/hide`);
      toast(t('“{0}” is shown again', item.title));
      ctx.refresh();
    }) }, t('Show again')) : null);
}

/** Movies, episodes and single home videos. */
function titlePage(ctx, item) {
  const episode = item.kind === 'episode';
  const trailer = item.extras.find((f) => f.extra_type === 'trailer');
  const kicker = episode ? [h('a', { href: `#/item/${item.root_id}` }, item.root_title), `   ${fmt.episode(item)}`]
    : item.kind === 'video' && item.taken_at ? fmt.day(item.taken_at) : null;
  // A film pinned from the calendar has nothing to play but its trailers: the first of them is what the page offers.
  const wanted = item.wanted;
  const page = h('div', {},
    hiddenNote(item, ctx),
    hero(item, {
      wide: item.kind !== 'movie',
      kicker,
      extra: wanted ? 'wanted' : null,
      body: [
        wantedNote(item, ctx),
        item.tagline ? h('p', { class: 'tagline' }, item.tagline) : null,
        facts([[t('Year'), item.kind === 'video' ? null : item.year], [wanted ? t('Out') : t('Length'), wanted ? fmt.isoDay(item.release_date) : fmt.duration(item.duration)],
          [t('Rated'), rated(item)], [t('Score'), item.rating ? item.rating.toFixed(1) : null], [t('Edition'), item.edition], [t('Audio'), languageBoxes(item, 6)]]),
        h('div', { class: 'btn-row' }, wanted ? null : playButtons(item, ctx),
          trailer ? h('button', { class: `btn${wanted ? ' primary' : ''}`, type: 'button', onclick: () => play(item, { fileId: trailer.id }) },
            wanted ? icon('play') : null, t('Trailer')) : null,
          fetchNowButton(item, ctx), wanted ? null : watchedButton(item, ctx), moreButton(item, ctx), hideButton(item, ctx)),
        item.overview ? h('p', { class: 'overview' }, item.overview) : null,
        collectionLinks(item),
      ],
    }),
    extrasSection(item, ctx), music(item, ctx), peopleSection(item));
  if (episode && item.next) {
    page.append(h('section', { class: 'section flush' }, h('h2', {}, t('Next episode')), h('div', { class: 'scroller' }, wideCard(item.next))));
  }
  page.append(fileSection(item, ctx) || '');
  return page;
}

function showPage(ctx, show, wantedSeason) {
  const seasons = show.children_items || [];
  const next = show.play_next;
  let current = seasons.find((s) => String(s.index) === String(wantedSeason))
    || (next && seasons.find((s) => s.index === next.season)) || seasons.find((s) => s.index > 0) || seasons[0];
  const list = h('div', { class: 'episodes' });
  const tabs = h('div', { class: 'seg', role: 'group', 'aria-label': t('Season') });

  async function showSeason(season) {
    current = season;
    tabs.replaceChildren(...seasons.map((s) => h('button', { type: 'button', 'aria-pressed': String(s.id === season.id), onclick: () => showSeason(s) }, s.title)));
    const d = await api.get(`/items/${season.id}`);
    list.replaceChildren(...(d.children_items || []).map((e) => h('a', { class: 'episode', href: `#/item/${e.id}`, onclick: (ev) => { ev.preventDefault(); play(e, { onClose: ctx.refresh }); } },
      h('div', { class: 'art' }, wideArt(e.images.thumb, e.title, { widths: [320, 480], sizes: '24vw' }),
        e.state && !e.state.played && e.state.duration && e.state.position > 20 ? h('span', { class: 'progress' }, h('i', { style: { width: `${(e.state.position / e.state.duration) * 100}%` } })) : null,
        e.state && e.state.played ? h('span', { class: 'mark done', title: t('Watched') }, icon('check')) : null),
      h('div', {}, h('h3', {}, h('span', { class: 'n' }, e.index_end ? `${e.index}–${e.index_end}` : String(e.index)), e.title), e.overview ? h('p', {}, e.overview) : null),
      h('div', { class: 'meta' }, fmt.duration(e.duration)))));
    if (season.overview) list.prepend(h('p', { class: 'lede', style: { marginBottom: '.8rem' } }, season.overview));
  }

  // A show pinned from the calendar has no episode to play: its page offers the first of its trailers, as a pinned film's does.
  const wanted = show.wanted;
  const trailer = wanted ? (show.extras || []).find((f) => f.extra_type === 'trailer') : null;
  const starts = wanted && show.release_date && show.release_date.slice(0, 10) > new Date().toISOString().slice(0, 10);
  const page = h('div', {},
    hiddenNote(show, ctx),
    hero(show, {
      extra: wanted ? 'wanted' : null,
      body: [
        wantedNote(show, ctx),
        show.tagline ? h('p', { class: 'tagline' }, show.tagline) : null,
        facts([[t('Year'), show.year], wanted ? [starts ? t('Starts') : t('Started'), fmt.isoDay(show.release_date)] : [t('Seasons'), seasons.filter((s) => s.index > 0).length || null],
          [t('Rated'), rated(show)], [t('Score'), show.rating ? show.rating.toFixed(1) : null], [t('Network'), show.studio]]),
        h('div', { class: 'btn-row' }, next ? playButtons(show, ctx, next) : null,
          trailer ? h('button', { class: 'btn primary', type: 'button', onclick: () => play(show, { fileId: trailer.id }) }, icon('play'), t('Trailer')) : null,
          fetchNowButton(show, ctx), wanted ? null : watchedButton(show, ctx), moreButton(show, ctx), hideButton(show, ctx)),
        show.overview ? h('p', { class: 'overview' }, show.overview) : null,
        collectionLinks(show),
      ],
    }),
    wanted && !seasons.length ? null
      : h('section', { class: 'section' }, seasons.length > 1 ? h('div', { style: { marginBottom: '1rem', overflowX: 'auto' } }, tabs) : h('h2', {}, t('Episodes')), list),
    // What is still to air on television, of a show recorded every week: greyed, a press away from its channel.
    show.airings && show.airings.length ? h('section', { class: 'section flush airings' }, h('h2', {}, t('Coming up on TV')), h('div', { class: 'scroller' }, airingCards(show.airings))) : null,
    extrasSection(show, ctx), music(show, ctx), peopleSection(show));
  if (current) showSeason(current).catch((e) => toast(e.message, 'error'));
  return page;
}

async function albumPage(ctx, album) {
  const page = h('div', { class: 'page' }, h('div', { class: 'page-head' },
    h('h1', {}, album.title, h('span', { class: 'count' }, String(album.children))),
    album.original_title && album.original_title !== album.title ? h('span', { style: { color: 'var(--ink-3)' } }, album.original_title) : null));
  const all = [];
  const sheet = h('div', { class: 'sheet' });
  page.append(sheet);
  let offset = 0;
  const load = async () => {
    const res = await api.get(`/items${api.query({ parent: album.id, sort: 'taken', order: 'asc', limit: 240, offset })}`);
    all.push(...res.items);
    sheet.append(...res.items.map((it) => shot(it, all)));
    offset += res.items.length;
    return offset < res.total;
  };
  if (await load()) ctx.cleanup(infinite(sheet, load));
  return page;
}

export async function personView(ctx, id) {
  const p = await api.get(`/people/${id}`);
  return h('div', { class: 'page' },
    h('div', { class: 'page-head' },
      p.image ? h('div', { class: 'person', style: { width: '6rem' } }, h('div', { class: 'face' }, h('img', { src: `${p.image}?w=320`, alt: '' }))) : null,
      h('h1', {}, p.name, h('span', { class: 'count' }, String(p.items.length)))),
    h('div', { class: 'grid' }, p.items.map((it) => posterCard(it))));
}

// ───────────────────────────── collections ─────────────────────────────

export async function collectionsView(ctx) {
  // A TV show is a collection too, of its episodes: the shows stand here as a group of their own.
  const [{ collections }, shows] = await Promise.all([
    api.get('/collections'),
    // (One pinned from the calendar has no episodes to be a collection of.)
    api.get(`/items${api.query({ kind: 'show', sort: 'title', limit: 500 })}`).then((r) => r.items.filter((it) => !it.wanted), () => []),
  ]);
  const page = h('div', { class: 'page' },
    h('div', { class: 'page-head' }, h('h1', {}, t('Collections'), h('span', { class: 'count' }, String(collections.length + shows.length))),
      who.can_manage ? h('button', { class: 'btn', type: 'button', onclick: async () => {
        const id = await newCollection();
        if (id) ctx.go(`#/collection/${id}`);
      } }, icon('plus'), t('New collection')) : null));
  const groups = [['series', t('Series'), 'stack'], ['shows', t('TV shows'), 'show'], ['studio', t('Studios'), 'studio'], ['director', t('Directors'), 'clapper'],
    ['actor', t('Actors'), 'user'], ['custom', t('Yours'), 'stack']];
  // A group folds at its name, and stays folded in this browser: folded ones gather at the top, out of the way.
  const folded = new Set(prefs.get('collections.folded', '').split(',').filter(Boolean));
  const stack = h('div', { class: 'folded-stack' });
  const shelves = [];
  const place = () => {
    stack.replaceChildren(...shelves.filter((s) => folded.has(s.dataset.kind)));
    stack.hidden = !stack.children.length;
    page.append(stack, ...shelves.filter((s) => !folded.has(s.dataset.kind)));
  };
  for (const [kind, label, glyph] of groups) {
    const list = kind === 'shows' ? shows : collections.filter((c) => (c.kind || 'series') === kind);
    // Whoever may manage adds a studio, director or actor of their own choosing: the greyed card at the end does.
    const adds = who.can_manage && ABOUT_SOMEONE.includes(kind);
    if (!list.length && !adds) continue;
    const fold = h('button', { class: 'fold', type: 'button', 'aria-expanded': String(!folded.has(kind)), onclick: () => {
      if (folded.has(kind)) folded.delete(kind);
      else folded.add(kind);
      prefs.set('collections.folded', [...folded].join(','));
      fold.setAttribute('aria-expanded', String(!folded.has(kind)));
      shelf.classList.toggle('folded', folded.has(kind));
      place();
      fold.focus();
    } }, icon('chevron'), icon(glyph), label, h('span', { class: 'count' }, String(list.length)));
    const shelf = h('section', { class: `shelf${folded.has(kind) ? ' folded' : ''}`, 'data-kind': kind },
      h('h2', {}, fold, adds ? addHeadButton(kind, ctx.refresh) : null),
      h('div', { class: 'grid' },
        kind === 'shows' ? list.map((show) => posterCard(show)) : list.map(collectionCard),
        adds ? addCard(kind, ctx.refresh) : null));
    shelves.push(shelf);
  }
  place();
  if (!collections.length && !shows.length) {
    page.append(h('p', { class: 'lede' }, who.can_manage
      ? t('Collections group titles that belong together: a series of films, a studio’s films, a director’s, an actor’s, or your own picks and searches. Series, studios, directors and actors appear by themselves once their films are fetched.')
      : t('Collections group titles that belong together. There are none yet.')));
  }
  return page;
}

const KIND_LABEL = () => ({ series: t('Series of films'), studio: t('Studio'), director: t('Director'), actor: t('Actor'), custom: t('Your collection') });

/**
 * A film of a set, studio or person that the library lacks: its poster dimmed, how TMDB rates it, and when it comes
 * out if it is still to come; an actor's role under it.
 */
function missingCard(p) {
  // Noon of that day, so that no time zone moves it to the day before.
  const when = p.date ? fmt.date(Date.parse(`${p.date}T12:00:00`) / 1000) : null;
  const rated = !p.upcoming && p.rating ? scoreBadge(p.rating, p.votes) : null;
  return h('div', { class: `card ghost${p.upcoming ? ' upcoming' : ''}`, title: p.overview || p.title },
    h('div', { class: 'art' }, p.poster ? img(p.poster, { widths: [240, 320, 480], sizes: '(max-width: 700px) 30vw, 13vw' }) : h('div', { class: 'blank' }, p.title),
      rated, h('span', { class: 'badge' }, p.upcoming ? (when ? t('Comes out {0}', when) : t('Still to come')) : t('Not in your library'))),
    h('div', { class: 'title' }, p.title), h('div', { class: 'sub' }, [p.year, p.role].filter(Boolean).join(' · ')));
}

/** What the films of a collection are called on its page. */
const FILMS_OF = () => ({ series: t('The whole series'), studio: t('Every film of the studio'), director: t('Every film they directed'), actor: t('Every film they played in') });

/**
 * A collection's page: its wallpaper and theme, the story of the whole series, every film of it in order (those the
 * library lacks and those still to come too), how far you are and what is next, a dice for a title at random, and the
 * people who come back from film to film.
 */
export async function collectionView(ctx, id) {
  let c;
  try {
    c = await api.get(`/collections/${id}`);
  } catch (e) {
    return notFound(e.message);
  }
  const onFetch = fetchAtOneClick(ctx, await fetchState());
  const f = c.facts || {};
  const someone = ABOUT_SOMEONE.includes(c.kind);
  const years = f.first_year ? (f.first_year === f.last_year ? String(f.first_year) : `${f.first_year}–${f.last_year}`) : null;
  const next = c.next;
  const begun = next && next.state && !next.state.played && next.state.position > 20;
  const theme = c.theme ? { id: `collection-${c.id}`, url: c.theme.url, extra_type: 'theme', label: 'Theme' } : null;
  let themeBtn = null;
  if (theme) {
    const [btn, cleanup] = themeButton(theme);
    themeBtn = btn;
    ctx.cleanup(cleanup);
    ctx.cleanup(stopMusic);
    playThemeQuietly([theme]);
  }
  const buttons = h('div', { class: 'btn-row' },
    next ? h('button', { class: 'btn primary', type: 'button', onclick: () => play(next, { start: begun ? undefined : 0, onClose: ctx.refresh }) },
      icon('play'), begun ? t('Go on with “{0}”', next.title) : f.watched ? t('Next: “{0}”', next.title) : t('Start with “{0}”', next.title)) : null,
    c.items.length > 1 ? h('button', { class: 'btn', type: 'button', title: t('I’m lucky: start something at random'), onclick: (e) => lucky({ collection: c.id }, ctx.refresh, e.currentTarget) },
      icon('dice'), t('I’m lucky')) : null,
    themeBtn,
    who.can_manage ? h('button', { class: 'btn', type: 'button', onclick: async () => {
      const result = await editCollection(c);
      if (result === 'deleted') ctx.go('#/collections');
      else if (result) ctx.refresh();
    } }, icon('pen'), t('Edit')) : null,
    who.can_manage ? h('button', { class: 'btn quiet', type: 'button', onclick: async () => {
      if (await deleteCollection(c)) ctx.go('#/collections');
    } }, icon('trash'), t('Delete')) : null,
    someone ? lookAgainButton(c, ctx) : null,
    who.can_manage && c.set ? h('button', { class: 'btn quiet', type: 'button', title: t('Fetch the whole series from TMDB again, with its theme'), onclick: (e) => run(e.currentTarget, async () => {
      const r = await api.post(`/collections/${c.id}/fetch`);
      toast(r.theme ? t('Fetched; its theme is coming down') : t('Fetched'));
      ctx.refresh();
    }) }, icon('fetch'), c.fetched ? t('Fetch again') : t('Fetch the series')) : null,
    someone ? fetchSubjectButton(c, ctx) : null);
  const ruleNote = c.rule ? h('p', { class: 'rule-note' }, icon('search'), t('Keeps itself to the search'), ' ',
    h('a', { href: `#/${api.query({ q: c.rule.q, kind: c.rule.kind || '' })}` }, c.rule.q)) : null;
  const page = h('div', { class: 'collection' },
    hero({ title: c.name, images: { backdrop: c.backdrop, poster: c.poster, logo: null, thumb: null } }, {
      // A studio is shown by its logo rather than by one of its films.
      art: c.subject && c.subject.kind === 'company' && c.subject.image
        ? h('div', { class: 'poster plate' }, h('div', { class: 'logo-plate' }, h('img', { src: `${c.subject.image}?w=500`, alt: c.name }))) : null,
      kicker: KIND_LABEL()[c.kind] || null,
      body: [
        someone ? facts(subjectFacts(c.subject)) : null,
        facts([[t('Years'), years], [t('Titles'), f.parts ? t('{0} of {1}', f.count, f.parts) : f.count || null],
          [t('Length'), f.runtime ? fmt.duration(f.runtime) : null], [t('Score'), f.rating ? f.rating.toFixed(1) : null],
          [t('Watched'), f.count ? t('{0} of {1}', f.watched, f.count) : null]]),
        buttons,
        someone ? downloadsLine(c, ctx) : null,
        someone ? overviewText(c.overview) : c.overview ? h('p', { class: 'overview' }, c.overview) : null,
        c.genres && c.genres.length ? h('div', { class: 'chips' }, c.genres.map((g) => h('a', { class: 'chip', href: `#/${api.query({ genre: g })}` }, g))) : null,
        ruleNote,
      ],
    }));

  // A studio's or person's videos come first: one row, before a list of films that may be long.
  if (someone) page.append(...[videosSection(c, ctx)].filter(Boolean));
  if (c.parts && c.parts.length) {
    // Every film of the set in the order they came out, the library's own among them.
    const owned = new Set(c.parts.filter((p) => p.item).map((p) => p.item.id));
    const extra = c.items.filter((i) => !owned.has(i.id));
    page.append(h('section', { class: 'section' }, h('h2', {}, FILMS_OF()[c.kind] || t('The whole series'),
      f.missing || f.upcoming ? h('span', { class: 'count' }, [f.missing ? tn(f.missing, '{0} missing', '{0} missing') : null, f.upcoming ? tn(f.upcoming, '{0} to come', '{0} to come') : null].filter(Boolean).join(', ')) : null),
    h('div', { class: 'grid' }, c.parts.map((p) => (p.item ? posterCard(p.item, { onFetch, score: p.rating || p.item.rating }) : missingCard(p))),
      extra.map((it) => cardFor(it, { onFetch, score: it.rating })))));
  } else {
    page.append(h('section', { class: 'section' }, h('h2', {}, t('Titles')),
      c.items.length ? h('div', { class: 'grid' }, c.items.map((it) => h('div', {}, cardFor(it, { onFetch, score: it.rating }),
        who.can_manage && c.kind === 'custom' ? h('button', { class: 'btn small quiet', type: 'button', style: { marginTop: '.3rem', paddingLeft: 0 }, onclick: (e) => run(e.currentTarget, async () => {
          await api.del(`/collections/${c.id}/items/${it.id}`);
          ctx.refresh();
        }) }, t('Remove')) : null)))
        : h('p', { class: 'lede' }, who.can_manage ? t('This collection is empty. Open a movie or show, choose More, then “Add to a collection”.') : t('This collection is empty.'))));
  }
  if (someone) page.append(...[photosSection(c), aboutSection(c)].filter(Boolean));
  if (c.people && c.people.length) {
    const roleName = { director: t('Director'), writer: t('Writer'), actor: t('Actor') };
    page.append(h('section', { class: 'section flush' }, h('h2', {}, t('In more than one film')),
      h('div', { class: 'scroller' }, c.people.map((p) => h('a', { class: 'person', href: `#/person/${p.id}` },
        h('div', { class: 'face' }, p.image ? h('img', { src: `${p.image}?w=160`, alt: '', loading: 'lazy' }) : p.name.split(/\s+/).map((w) => w[0]).slice(0, 2).join('')),
        h('div', { class: 'name' }, p.name),
        h('div', { class: 'role' }, p.roles.map((r) => roleName[r] || r).join(', ')),
        h('div', { class: 'role' }, tn(p.films, 'in {0} film', 'in {0} films')))))));
  }
  return page;
}
