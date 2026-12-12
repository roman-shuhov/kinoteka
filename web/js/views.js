// Pages: home, libraries, item pages, collections, people and search.

import { api } from './api.js';
import { h, icon, fmt, img, posterCard, wideCard, cardFor, noPoster, languageBoxes, toast, run, infinite, dialog } from './ui.js';
import { playItem, playError } from './player.js';
import { who } from './auth.js';
import { musicSection, playThemeQuietly, stopMusic } from './music.js';
import { contactSheet, shot, groupByDay } from './photos.js';
import { moreActions, editCollection, fetchDetails, mediaCost, deleteFromDisk } from './editor.js';
import { t, tn, tServer } from './i18n.js';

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
 * A line that says a run is going, while it is: details being fetched, or
 * trailers, extras and music coming down. While details arrive, a page that
 * is cheap to draw again (`redraw`) follows along, so posters appear as they
 * come; otherwise only the line counts, and the page is drawn again when the
 * run moves on or ends.
 */
async function fetchBanner(ctx, redraw) {
  let p;
  try { p = await api.get('/fetch/progress'); } catch { return null; }
  if (!p.running) return null;
  const phase = p.phase;
  const text = h('span', {});
  const say = () => {
    text.textContent = p.phase === 'media' ? t`Getting trailers, extras and music: ${p.done} of ${p.total} titles` : t`Fetching details: ${p.done} of ${p.total}`;
  };
  say();
  const again = () => ctx.later(async () => {
    if (redraw && phase !== 'media') { ctx.refresh(); return; }
    try { p = await api.get('/fetch/progress'); } catch { return; }
    if (!p.running || p.phase !== phase) { ctx.refresh(); return; }
    say();
    again();
  }, 3000);
  again();
  return h('div', { class: 'banner' }, h('span', { class: 'status busy' }, h('span', { class: 'dot' }), text));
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

export async function homeView(ctx) {
  const [data, fetching, fetchInfo] = await Promise.all([api.get('/home'), fetchBanner(ctx, true), fetchState()]);
  if (!data.libraries.length) {
    return h('div', { class: 'empty' },
      h('h1', {}, t('Nothing on the shelves yet')),
      h('p', {}, t('Point Kinoteka at a folder of movies, shows, photos or home videos. It reads what is already there — files, artwork, subtitles, extras — and never moves or changes them.')),
      h('a', { class: 'btn primary', href: '#/settings' }, t('Add a library')));
  }
  const page = h('div', {});
  const banner = scanBanner(data.libraries);
  if (banner) {
    page.append(banner);
    if (!fetching) ctx.later(() => ctx.refresh(), 3000);
  }
  if (fetching) page.append(fetching);
  const offer = fetchOffer(ctx, fetchInfo);
  if (offer) page.append(offer);
  const onFetch = fetchAtOneClick(ctx, fetchInfo);
  const playCard = (it) => wideCard(it, { play: true, onclick: () => play(it, { onClose: ctx.refresh }) });
  if (data.resume.length) page.append(row(t('Continue watching'), data.resume.map(playCard)));
  if (data.next_up.length) page.append(row(t('Next up'), data.next_up.map(playCard)));
  for (const r of data.rows) {
    const lib = r.library;
    const n = lib.item_count;
    page.append(row(lib.name, r.items.map((it) => cardFor(it, { series: r.grouped, onFetch })), `#/library/${lib.id}`, t`See all ${n}`));
  }
  if (data.collections.length) page.append(row(t('Collections'), data.collections.map(collectionCard), '#/collections', t('See all')));
  if (!data.rows.length && !banner) {
    page.append(h('div', { class: 'empty' }, h('h1', {}, t('The libraries are empty')),
      h('p', {}, t('No media was found in the folders you added. Check the folders in settings, then scan again.')),
      h('a', { class: 'btn primary', href: '#/settings' }, t('Open settings'))));
  }
  return page;
}

function collectionCard(c) {
  const covers = c.covers.filter(Boolean).slice(0, 4);
  const art = h('div', { class: 'art' }, covers.length
    ? h('div', { class: `mosaic ${covers.length < 4 ? 'one' : ''}` }, (covers.length < 4 ? covers.slice(0, 1) : covers).map((u) => img(u, { widths: [240, 480], sizes: '13vw' })))
    : h('div', { class: 'blank' }, c.name));
  return h('a', { class: 'card', href: `#/collection/${c.id}`, title: c.name }, art, h('div', { class: 'title' }, c.name),
    h('div', { class: 'sub' }, tn(c.count, '{0} title', '{0} titles')));
}

// ───────────────────────────── libraries ─────────────────────────────

const SORTS = { title: t('Title'), added: t('Recently added'), year: t('Year'), rating: t('Score') };

export async function libraryView(ctx, id) {
  const lib = ctx.libraries.find((l) => String(l.id) === String(id));
  if (!lib) return notFound(t('This library no longer exists.'));
  const q = ctx.query;
  const page = h('div', { class: 'page' });
  const setQuery = (changes) => ctx.go(`#/library/${id}${api.query({ ...Object.fromEntries(q), ...changes })}`);

  if (lib.kind === 'movies' || lib.kind === 'shows') {
    const kind = lib.kind === 'movies' ? 'movie' : 'show';
    const sort = q.get('sort') || 'title';
    const genres = (await api.get(`/genres?library=${id}`)).genres;
    const head = h('div', { class: 'page-head' }, h('h1', {}, lib.name, h('span', { class: 'count' })),
      h('div', { class: 'toolbar' },
        genres.length ? h('select', { 'aria-label': t('Genre'), onchange: (e) => setQuery({ genre: e.target.value }) },
          h('option', { value: '' }, t('All genres')), genres.map((g) => h('option', { value: g.name, selected: q.get('genre') === g.name }, g.name))) : null,
        h('select', { 'aria-label': t('Sort by'), onchange: (e) => setQuery({ sort: e.target.value }) },
          Object.entries(SORTS).map(([k, label]) => h('option', { value: k, selected: sort === k }, label))),
        h('label', { class: 'switch' }, h('input', { type: 'checkbox', checked: q.get('unwatched') === '1', onchange: (e) => setQuery({ unwatched: e.target.checked ? '1' : '' }) }), t('Unwatched'))));
    const grid = h('div', { class: 'grid' });
    const [fetching, fetchInfo] = await Promise.all([fetchBanner(ctx, false), fetchState()]);
    if (fetching) page.append(fetching);
    const offer = fetchOffer(ctx, fetchInfo);
    if (offer) page.append(offer);
    const onFetch = fetchAtOneClick(ctx, fetchInfo);
    page.append(head, grid);
    let offset = 0;
    const load = async () => {
      // A series of films is one card here; a filter lists the films themselves.
      const res = await api.get(`/items${api.query({
        library: id, kind, sort, order: sort === 'title' ? 'asc' : 'desc', genre: q.get('genre'), unplayed: q.get('unwatched') === '1' ? 'true' : '', limit: 60, offset,
        group: kind === 'movie' ? 'series' : '',
      })}`);
      head.querySelector('.count').textContent = String(res.total);
      grid.append(...res.items.map((it) => posterCard(it, { series: res.grouped, onFetch })));
      offset += res.items.length;
      if (!res.total) grid.replaceWith(h('p', { class: 'lede' }, q.get('genre') || q.get('unwatched') ? t('Nothing matches these filters.') : t('Nothing was found in this library’s folders yet.')));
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

function facts(pairs) {
  const shown = pairs.filter(([, v]) => v !== null && v !== undefined && v !== '');
  return shown.length ? h('dl', { class: 'facts' }, shown.map(([k, v]) => h('div', {}, h('dt', {}, k), h('dd', {}, v)))) : null;
}

function playButtons(item, ctx, target) {
  const what = target || item;
  const s = what.state;
  const inProgress = s && !s.played && s.position > 20;
  const done = () => ctx.refresh();
  const out = [];
  if (inProgress) {
    out.push(h('button', { class: 'btn primary', type: 'button', onclick: () => play(what, { onClose: done }) }, icon('play'), t`Resume from ${fmt.clock(s.position)}`),
      h('button', { class: 'btn', type: 'button', onclick: () => play(what, { start: 0, onClose: done }) }, t('Start over')));
  } else {
    const label = what !== item ? t`Play ${fmt.episode(what)}` : t('Play');
    out.push(h('button', { class: 'btn primary', type: 'button', onclick: () => play(what, { start: 0, onClose: done }) }, icon('play'), label));
  }
  return out;
}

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

function hero(item, { kicker, body, wide }) {
  const backdrop = item.images.backdrop;
  const posterUrl = wide ? item.images.thumb : item.images.poster;
  // A title logo replaces the text title, but only once it has really loaded.
  const title = h('h1', {}, item.title);
  const logo = item.images.logo ? h('img', {
    class: 'logo', src: `${item.images.logo}?w=780`, alt: '', hidden: true,
    onload: (e) => { if (e.target.naturalWidth > 40) { e.target.hidden = false; title.classList.add('sr-only'); } },
  }) : null;
  return h('div', { class: 'hero' },
    backdrop ? h('div', { class: 'backdrop' }, img(backdrop, { widths: [780, 1280, 1920], sizes: '100vw', eager: true })) : null,
    h('div', { class: 'hero-body' },
      posterUrl ? h('div', { class: `poster ${wide ? 'wide' : ''}` }, img(posterUrl, { widths: [320, 480, 780], sizes: '18vw', eager: true }))
        : h('div', { class: 'poster' }, noPoster(item, item.title, '18vw')),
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

function fileSection(item) {
  if (!item.files.length) return null;
  const rows = [];
  for (const f of item.files) {
    const v = f.video;
    if (f.path) rows.push([t('File'), h('span', { class: 'path' }, f.path)]);
    if (v) rows.push([t('Video'), `${v.codec.toUpperCase()} ${v.width}×${v.height}${v.hdr ? ' HDR' : ''}${v.bit_depth > 8 ? ` ${v.bit_depth}-bit` : ''}, ${Math.round(v.fps * 100) / 100} fps`]);
    if (f.audio.length) rows.push([t('Audio'), f.audio.map((a) => a.label).join('; ')]);
    if (f.subtitles.length) rows.push([t('Subtitles'), f.subtitles.map((s) => s.label).join('; ')]);
    rows.push([t('Size'), `${fmt.bytes(f.size)}${f.container ? `, ${f.container.toUpperCase()}` : ''}${f.duration ? `, ${fmt.duration(f.duration)}` : ''}`]);
  }
  return h('section', { class: 'section' }, h('h2', {}, item.files.length > 1 ? t('Files') : t('File')),
    h('table', { class: 'spec' }, h('tbody', {}, rows.map(([k, v]) => h('tr', {}, h('th', { scope: 'row' }, k), h('td', {}, v))))));
}

/**
 * The versions of a film: its own files, and the files of its other copies
 * in the library, which the lists leave out so that the film shows once.
 */
function versionsSection(item, ctx) {
  if (item.files.length < 2) return null;
  const plain = (f) => f.label || (f.video ? `${f.video.height}p` : t('Version'));
  // Two that would be called the same are told apart by their size.
  const names = item.files.map(plain);
  const label = (f, n) => (names.indexOf(names[n]) !== names.lastIndexOf(names[n]) ? `${names[n]}, ${fmt.bytes(f.size)}` : names[n]);
  return h('section', { class: 'section' }, h('h2', {}, t('Versions')),
    h('div', { class: 'btn-row' }, item.files.map((f, n) => h('button', { class: 'btn', type: 'button', title: f.path, onclick: () => play(item, { fileId: f.id, onClose: ctx.refresh }) },
      icon('play'), label(f, n)))),
    // Another copy of the film is a title of its own on disk, and can go from there where deleting is switched on.
    who.can_delete && item.files.some((f) => f.copy_item) ? h('div', { class: 'btn-row', style: { marginTop: '.6rem' } }, item.files.map((f, n) => (f.copy_item
      ? h('button', { class: 'btn small danger', type: 'button', title: f.path, onclick: async () => { if (await deleteFromDisk({ id: f.copy_item, title: `${item.title} (${label(f, n)})` })) ctx.refresh(); } },
        t`Delete the ${label(f, n)} copy…`) : null))) : null);
}

/** Music of a title, and its theme played softly when this device wants that. */
function music(item, ctx) {
  const [section, cleanup] = musicSection(item.music || []);
  ctx.cleanup(cleanup);
  ctx.cleanup(stopMusic);
  if (section) playThemeQuietly(item.music);
  return section;
}

function moreButton(item, ctx) {
  if (!who.can_manage) return null; // editing, artwork and fetching are for admins
  return h('button', { class: 'btn', type: 'button', 'aria-label': t('More actions'), onclick: () => moreActions(item, ctx.refresh) }, icon('more'), t('More'));
}

export async function itemView(ctx, id) {
  let item;
  try {
    item = await api.get(`/items/${id}`);
  } catch (e) {
    return notFound(e.message);
  }
  ctx.tab(`library/${item.library_id}`);
  switch (item.kind) {
    case 'season': return showPage(ctx, await api.get(`/items/${item.root_id || item.parent_id}`), item.index);
    case 'show': return showPage(ctx, item, ctx.query.get('season'));
    case 'album': return albumPage(ctx, item);
    case 'photo': ctx.go(`#/item/${item.parent_id}`); return h('div', {});
    default: return titlePage(ctx, item);
  }
}

/** Movies, episodes and single home videos. */
function titlePage(ctx, item) {
  const episode = item.kind === 'episode';
  const trailer = item.extras.find((f) => f.extra_type === 'trailer');
  const kicker = episode ? [h('a', { href: `#/item/${item.root_id}` }, item.root_title), `   ${fmt.episode(item)}`]
    : item.kind === 'video' && item.taken_at ? fmt.day(item.taken_at) : null;
  const page = h('div', {},
    hero(item, {
      wide: item.kind !== 'movie',
      kicker,
      body: [
        item.tagline ? h('p', { class: 'tagline' }, item.tagline) : null,
        facts([[t('Year'), item.kind === 'video' ? null : item.year], [t('Length'), fmt.duration(item.duration)], [t('Rated'), item.content_rating],
          [t('Score'), item.rating ? item.rating.toFixed(1) : null], [t('Edition'), item.edition], [t('Audio'), languageBoxes(item, 6)]]),
        h('div', { class: 'btn-row' }, playButtons(item, ctx),
          trailer ? h('button', { class: 'btn', type: 'button', onclick: () => play(item, { fileId: trailer.id }) }, t('Trailer')) : null,
          watchedButton(item, ctx), moreButton(item, ctx)),
        item.overview ? h('p', { class: 'overview' }, item.overview) : null,
        item.genres.length || item.collections.length ? h('div', { class: 'chips' },
          item.genres.map((g) => h('a', { class: 'chip', href: `#/library/${item.library_id}${api.query({ genre: g })}` }, g)),
          item.collections.map((c) => h('a', { class: 'chip', href: `#/collection/${c.id}` }, c.name))) : null,
      ],
    }),
    versionsSection(item, ctx), extrasSection(item, ctx), music(item, ctx), peopleSection(item));
  if (episode && item.next) {
    page.append(h('section', { class: 'section flush' }, h('h2', {}, t('Next episode')), h('div', { class: 'scroller' }, wideCard(item.next))));
  }
  page.append(fileSection(item) || '');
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
      h('div', { class: 'art' }, img(e.images.thumb, { widths: [320, 480], sizes: '24vw' }),
        e.state && !e.state.played && e.state.duration && e.state.position > 20 ? h('span', { class: 'progress' }, h('i', { style: { width: `${(e.state.position / e.state.duration) * 100}%` } })) : null,
        e.state && e.state.played ? h('span', { class: 'mark done', title: t('Watched') }, icon('check')) : null),
      h('div', {}, h('h3', {}, h('span', { class: 'n' }, e.index_end ? `${e.index}–${e.index_end}` : String(e.index)), e.title), e.overview ? h('p', {}, e.overview) : null),
      h('div', { class: 'meta' }, fmt.duration(e.duration)))));
    if (season.overview) list.prepend(h('p', { class: 'lede', style: { marginBottom: '.8rem' } }, season.overview));
  }

  const page = h('div', {},
    hero(show, {
      body: [
        show.tagline ? h('p', { class: 'tagline' }, show.tagline) : null,
        facts([[t('Year'), show.year], [t('Seasons'), seasons.filter((s) => s.index > 0).length || null], [t('Rated'), show.content_rating],
          [t('Score'), show.rating ? show.rating.toFixed(1) : null], [t('Network'), show.studio]]),
        h('div', { class: 'btn-row' }, next ? playButtons(show, ctx, next) : null, watchedButton(show, ctx), moreButton(show, ctx)),
        show.overview ? h('p', { class: 'overview' }, show.overview) : null,
        show.genres.length ? h('div', { class: 'chips' }, show.genres.map((g) => h('a', { class: 'chip', href: `#/library/${show.library_id}${api.query({ genre: g })}` }, g))) : null,
      ],
    }),
    h('section', { class: 'section' }, seasons.length > 1 ? h('div', { style: { marginBottom: '1rem', overflowX: 'auto' } }, tabs) : h('h2', {}, t('Episodes')), list),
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
  const { collections } = await api.get('/collections');
  const name = h('input', { type: 'text', placeholder: t('New collection name'), 'aria-label': t('New collection name'), style: { width: 'min(60vw, 16rem)' } });
  const page = h('div', { class: 'page' },
    h('div', { class: 'page-head' }, h('h1', {}, t('Collections'), h('span', { class: 'count' }, String(collections.length))),
      !who.can_manage ? null : h('form', {
        class: 'toolbar',
        onsubmit: (e) => {
          e.preventDefault();
          if (!name.value.trim()) return;
          run(null, async () => {
            const c = await api.post('/collections', { name: name.value.trim() });
            ctx.go(`#/collection/${c.id}`);
          });
        },
      }, name, h('button', { class: 'btn', type: 'submit' }, t('Create')))));
  page.append(collections.length ? h('div', { class: 'grid' }, collections.map(collectionCard))
    : h('p', { class: 'lede' }, who.can_manage
      ? t('Collections group titles that belong together. Films that share a set in their NFO files are grouped automatically; you can also make your own and add titles from their pages.')
      : t('Collections group titles that belong together. There are none yet.')));
  return page;
}

export async function collectionView(ctx, id) {
  let c;
  try {
    c = await api.get(`/collections/${id}`);
  } catch (e) {
    return notFound(e.message);
  }
  const onFetch = fetchAtOneClick(ctx, await fetchState());
  return h('div', { class: 'page' },
    h('div', { class: 'page-head' }, h('h1', {}, c.name, h('span', { class: 'count' }, String(c.items.length))),
      who.can_manage ? h('button', { class: 'btn', type: 'button', onclick: async () => {
        const result = await editCollection(c);
        if (result === 'deleted') ctx.go('#/collections');
        else if (result) ctx.refresh();
      } }, t('Edit')) : null),
    c.overview ? h('p', { class: 'lede', style: { marginBottom: '1.4rem' } }, c.overview) : null,
    c.items.length ? h('div', { class: 'grid' }, c.items.map((it) => h('div', {}, cardFor(it, { onFetch }),
      who.can_manage ? h('button', { class: 'btn small quiet', type: 'button', style: { marginTop: '.3rem', paddingLeft: 0 }, onclick: (e) => run(e.currentTarget, async () => {
        await api.del(`/collections/${c.id}/items/${it.id}`);
        ctx.refresh();
      }) }, t('Remove')) : null)))
      : h('p', { class: 'lede' }, who.can_manage ? t('This collection is empty. Open a movie or show, choose More, then “Add to a collection”.') : t('This collection is empty.')));
}

// ───────────────────────────── search ─────────────────────────────

export async function searchView(ctx) {
  const q = (ctx.query.get('q') || '').trim();
  const page = h('div', { class: 'page' }, h('div', { class: 'page-head' }, h('h1', {}, q ? t`Results for “${q}”` : t('Search'))));
  if (!q) {
    page.append(h('p', { class: 'lede' }, t('Type a title in the box at the top.')));
    return page;
  }
  const res = await api.get(`/items${api.query({ q, limit: 200, kind: 'movie,show,episode,video,album,photo' })}`);
  if (!res.total) {
    page.append(h('p', { class: 'lede' }, t('Nothing matched. Search looks at titles and original titles.')));
    return page;
  }
  const groups = [[t('Movies'), 'movie'], [t('Shows'), 'show'], [t('Episodes'), 'episode'], [t('Albums'), 'album'], [t('Videos'), 'video'], [t('Photos'), 'photo']];
  for (const [label, kind] of groups) {
    const items = res.items.filter((i) => i.kind === kind);
    if (!items.length) continue;
    const poster = kind === 'movie' || kind === 'show';
    page.append(h('section', { style: { marginBottom: '2rem' } }, h('h2', { style: { fontSize: '1.3125rem', fontWeight: '500', marginBottom: '.8rem' } }, label),
      kind === 'photo' ? contactSheet(items) : h('div', { class: `grid ${poster ? '' : 'wide'}` }, items.map((it) => cardFor(it)))));
  }
  return page;
}
