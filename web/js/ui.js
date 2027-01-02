// DOM helpers, formatting and the small shared widgets (cards, dialogs, toasts).

import { t, tn, tServer, language } from './i18n.js';

// Dates in the language of the menus; in the browser's own way of writing them when that is the same language.
export const locale = () => ((navigator.language || '').slice(0, 2).toLowerCase() === language() ? undefined : language());

const SVG = {
  play: '<svg viewBox="0 0 24 24" class="solid"><path d="M7 4.5v15a1 1 0 0 0 1.5.86l13-7.5a1 1 0 0 0 0-1.72l-13-7.5A1 1 0 0 0 7 4.5z"/></svg>',
  pause: '<svg viewBox="0 0 24 24" class="solid"><rect x="5.5" y="4" width="4.6" height="16" rx="1.2"/><rect x="13.9" y="4" width="4.6" height="16" rx="1.2"/></svg>',
  back: '<svg viewBox="0 0 24 24"><path d="M15 5l-7 7 7 7"/></svg>',
  next: '<svg viewBox="0 0 24 24"><path d="M9 5l7 7-7 7"/></svg>',
  close: '<svg viewBox="0 0 24 24"><path d="M6 6l12 12M18 6L6 18"/></svg>',
  check: '<svg viewBox="0 0 24 24"><path d="M5 12.5l4.5 4.5L19 7.5"/></svg>',
  more: '<svg viewBox="0 0 24 24" class="solid"><circle cx="5" cy="12" r="1.9"/><circle cx="12" cy="12" r="1.9"/><circle cx="19" cy="12" r="1.9"/></svg>',
  gear: '<svg viewBox="0 0 24 24"><path d="M4 7h9M17 7h3M4 12h3M11 12h9M4 17h11M19 17h1"/><circle cx="15" cy="7" r="2"/><circle cx="9" cy="12" r="2"/><circle cx="17" cy="17" r="2"/></svg>',
  full: '<svg viewBox="0 0 24 24"><path d="M4 9V4h5M20 9V4h-5M4 15v5h5M20 15v5h-5"/></svg>',
  back10: '<svg viewBox="0 0 24 24"><path d="M4 5v5h5"/><path d="M4.6 10A8 8 0 1 1 4 13"/></svg>',
  fwd10: '<svg viewBox="0 0 24 24"><path d="M20 5v5h-5"/><path d="M19.4 10A8 8 0 1 0 20 13"/></svg>',
  folder: '<svg viewBox="0 0 24 24"><path d="M3 7a2 2 0 0 1 2-2h4l2 2.5h8a2 2 0 0 1 2 2V17a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2z"/></svg>',
  cloud: '<svg viewBox="0 0 24 24"><path d="M7.4 18.5a4.6 4.6 0 0 1-.9-9.1 5.9 5.9 0 0 1 11.3 1.1 4.05 4.05 0 0 1-.5 8z"/></svg>',
  skip: '<svg viewBox="0 0 24 24" class="solid"><path d="M5 5.2v13.6a.8.8 0 0 0 1.2.7L16 13.3V19a1 1 0 0 0 2 0V5a1 1 0 0 0-2 0v5.7L6.2 4.5a.8.8 0 0 0-1.2.7z"/></svg>',
  info: '<svg viewBox="0 0 24 24"><circle cx="12" cy="12" r="9"/><path d="M12 11v6M12 7.5v.2"/></svg>',
  user: '<svg viewBox="0 0 24 24"><circle cx="12" cy="8.5" r="3.6"/><path d="M4.5 20a7.5 7.5 0 0 1 15 0"/></svg>',
  note: '<svg viewBox="0 0 24 24"><path d="M9 17.5V5.5l10-2v12"/><circle cx="6.5" cy="17.5" r="2.5"/><circle cx="16.5" cy="15.5" r="2.5"/></svg>',
  fetch: '<svg viewBox="0 0 24 24"><path d="M12 4v11M7.5 10.5L12 15l4.5-4.5M5 19.5h14"/></svg>',
  tv: '<svg viewBox="0 0 24 24"><path d="M6.5 17H5a2 2 0 0 1-2-2V7a2 2 0 0 1 2-2h14a2 2 0 0 1 2 2v8a2 2 0 0 1-2 2h-1.5"/><path d="M12 14.5l4.5 5.5h-9z"/></svg>',
  film: '<svg viewBox="0 0 24 24"><rect x="3.5" y="4.5" width="17" height="15" rx="2"/><path d="M7.5 4.5v15M16.5 4.5v15M3.5 9.5h4M3.5 14.5h4M16.5 9.5h4M16.5 14.5h4"/></svg>',
  show: '<svg viewBox="0 0 24 24"><rect x="3" y="5" width="18" height="12.5" rx="2"/><path d="M8.5 21h7M12 17.5V21"/></svg>',
  // An arrow going into a film strip, and into a screen: moving something into a library of films or of shows.
  tofilms: '<svg viewBox="0 0 24 24"><path d="M1.5 12h7.5M6 9l3 3-3 3"/><rect x="10.5" y="4" width="11.5" height="16" rx="1.8"/><path d="M13.5 4v16M19 4v16M10.5 9.3h3M10.5 14.7h3M19 9.3h3M19 14.7h3"/></svg>',
  toshows: '<svg viewBox="0 0 24 24"><path d="M1.5 11h7.5M6 8l3 3-3 3"/><rect x="10.5" y="5" width="12" height="11" rx="1.6"/><path d="M14 20h5.5M16.75 16v4"/></svg>',
  az: '<svg viewBox="0 0 24 24"><path d="M3 17.5l3.8-10.5 3.8 10.5M4.4 14h4.8M13.5 7.5h6.5l-6.5 10h6.5"/></svg>',
  calendar: '<svg viewBox="0 0 24 24"><rect x="3.5" y="5" width="17" height="15" rx="2"/><path d="M3.5 10h17M8 3v4M16 3v4"/></svg>',
  star: '<svg viewBox="0 0 24 24"><path d="M12 3.8l2.5 5.2 5.6.8-4.1 3.9 1 5.6-5-2.7-5 2.7 1-5.6-4.1-3.9 5.6-.8z"/></svg>',
  known: '<svg viewBox="0 0 24 24"><path d="M5 19.5v-5.5M12 19.5v-10M19 19.5V4.5"/></svg>',
  clock: '<svg viewBox="0 0 24 24"><circle cx="12" cy="12" r="8.5"/><path d="M12 7.5V12l3 2"/></svg>',
  unseen: '<svg viewBox="0 0 24 24"><path d="M2.5 12S6 5.5 12 5.5 21.5 12 21.5 12 18 18.5 12 18.5 2.5 12 2.5 12z"/><circle cx="12" cy="12" r="3"/><path d="M4 4l16 16"/></svg>',
  dice: '<svg viewBox="0 0 24 24"><rect x="4" y="4" width="16" height="16" rx="3.5"/><path style="stroke-width:3.2" d="M8.7 8.7h.01M15.3 8.7h.01M12 12h.01M8.7 15.3h.01M15.3 15.3h.01"/></svg>',
  up: '<svg viewBox="0 0 24 24"><path d="M12 19V5M6.5 10.5L12 5l5.5 5.5"/></svg>',
  down: '<svg viewBox="0 0 24 24"><path d="M12 5v14M6.5 13.5L12 19l5.5-5.5"/></svg>',
  chevron: '<svg viewBox="0 0 24 24"><path d="M6 9l6 6 6-6"/></svg>',
  sound: '<svg viewBox="0 0 24 24"><path d="M4 9.5h3.5L12 5.5v13l-4.5-4H4z"/><path d="M15.5 9.2a4 4 0 0 1 0 5.6M18.2 6.6a7.6 7.6 0 0 1 0 10.8"/></svg>',
  subtitles: '<svg viewBox="0 0 24 24"><rect x="3" y="5" width="18" height="14" rx="2.5"/><path d="M7 12.5h3.5M13 12.5h4M7 15.5h6.5M16 15.5h1"/></svg>',
  quality: '<svg viewBox="0 0 24 24"><rect x="3" y="5" width="18" height="14" rx="2.5"/><path d="M7 9.5v5M10.5 9.5v5M7 12h3.5M13.5 9.5v5h1.3a2.5 2.5 0 0 0 0-5z"/></svg>',
  numbers: '<svg viewBox="0 0 24 24"><path d="M5 19v-6M10 19V6M15 19v-9M20 19v-4M3.5 19h17"/></svg>',
  search: '<svg viewBox="0 0 24 24"><circle cx="10.5" cy="10.5" r="6.5"/><path d="M15.5 15.5L20 20"/></svg>',
  clapper: '<svg viewBox="0 0 24 24"><path d="M4 10h16v8.5a1.5 1.5 0 0 1-1.5 1.5h-13A1.5 1.5 0 0 1 4 18.5z"/><path d="M4 10L3.3 7a1 1 0 0 1 .75-1.2l13.6-3.1a1 1 0 0 1 1.2.75L19.5 6.4 4 10"/><path d="M8.6 4.9l2.3 3.3M13.6 3.8l2.3 3.3"/></svg>',
  tag: '<svg viewBox="0 0 24 24"><path d="M3.5 12.2V4.5a1 1 0 0 1 1-1h7.7l8.3 8.3-8.7 8.7z"/><path style="stroke-width:3" d="M8 8h.01"/></svg>',
  studio: '<svg viewBox="0 0 24 24"><path d="M4 20.5V8l8-4.5L20 8v12.5M3 20.5h18M9.5 20.5v-5h5v5"/><path style="stroke-width:2.6" d="M8 10.5h.01M12 10.5h.01M16 10.5h.01"/></svg>',
  stack: '<svg viewBox="0 0 24 24"><rect x="4" y="8.5" width="16" height="11.5" rx="2"/><path d="M6.5 5.5h11M9 2.8h6"/></svg>',
  pen: '<svg viewBox="0 0 24 24"><path d="M4 20l1-4.5L15.5 5a2.1 2.1 0 0 1 3 3L8 18.5z"/><path d="M13.5 7l3 3"/></svg>',
  hide: '<svg viewBox="0 0 24 24"><path d="M2.5 12S6 5.5 12 5.5 21.5 12 21.5 12 18 18.5 12 18.5 2.5 12 2.5 12z"/><circle cx="12" cy="12" r="3"/><path d="M4 4l16 16"/></svg>',
  at: '<svg viewBox="0 0 24 24"><circle cx="12" cy="12" r="3.6"/><path d="M15.6 8.4v4.8a2.6 2.6 0 0 0 5.2 0V12a8.8 8.8 0 1 0-3.5 7"/></svg>',
  plus: '<svg viewBox="0 0 24 24"><path d="M12 5v14M5 12h14"/></svg>',
  lock: '<svg viewBox="0 0 24 24"><rect x="5" y="10.5" width="14" height="10" rx="2"/><path d="M8.5 10.5V8a3.5 3.5 0 0 1 7 0v2.5"/></svg>',
  pushpin: '<svg viewBox="0 0 24 24"><path d="M9 3.5h6M10 3.5l-.6 6.3L6.5 13h11l-2.9-3.2-.6-6.3M12 13v7.5"/></svg>',
  trash: '<svg viewBox="0 0 24 24"><path d="M4.5 6.5h15M9.5 6.5v-2h5v2M6.5 6.5l1 13h9l1-13M10 10.5v5.5M14 10.5v5.5"/></svg>',
  repeat: '<svg viewBox="0 0 24 24"><path d="M4 11V9.5A3.5 3.5 0 0 1 7.5 6H19M16 3l3 3-3 3M20 13v1.5a3.5 3.5 0 0 1-3.5 3.5H5M8 21l-3-3 3-3"/></svg>',
  rec: '<svg viewBox="0 0 24 24"><circle cx="12" cy="12" r="8.5"/><circle cx="12" cy="12" r="3.7" style="fill:currentColor;stroke:none"/></svg>',
  stop: '<svg viewBox="0 0 24 24" class="solid"><rect x="6" y="6" width="12" height="12" rx="2.2"/></svg>',
  aerial: '<svg viewBox="0 0 24 24"><path d="M12 20.5v-9M8.5 20.5h7"/><circle cx="12" cy="9.5" r="1.6"/><path d="M8.2 13.3a5.4 5.4 0 0 1 0-7.6M15.8 5.7a5.4 5.4 0 0 1 0 7.6M5.4 16.1a9.4 9.4 0 0 1 0-13.2M18.6 2.9a9.4 9.4 0 0 1 0 13.2"/></svg>',
};

export function icon(name) {
  const tpl = document.createElement('template');
  tpl.innerHTML = SVG[name] || '';
  const el = tpl.content.firstChild;
  if (el) el.setAttribute('aria-hidden', 'true');
  return el;
}

/** h('div', {class: 'x', onclick: fn}, child, 'text', [more]) */
export function h(tag, attrs, ...children) {
  const el = document.createElement(tag);
  for (const [k, v] of Object.entries(attrs || {})) {
    if (v === false || v === null || v === undefined) continue;
    if (k.startsWith('on')) el.addEventListener(k.slice(2), v);
    else if (k === 'class') el.className = v;
    else if (k === 'style' && typeof v === 'object') Object.assign(el.style, v);
    else if (k === 'value' || k === 'checked' || k === 'selected' || k === 'disabled' || k === 'hidden') el[k] = v;
    else el.setAttribute(k, v === true ? '' : v);
  }
  const add = (c) => {
    if (c === null || c === undefined || c === false) return;
    if (Array.isArray(c)) c.forEach(add);
    else el.append(c instanceof Node ? c : String(c));
  };
  children.forEach(add);
  return el;
}

export const fmt = {
  /** 5423 -> "1 h 30 min" */
  duration(sec) {
    if (!sec || sec < 1) return '';
    const m = Math.round(sec / 60);
    if (m < 1) return t`${Math.round(sec)} s`;
    if (m < 60) return t`${m} min`;
    return m % 60 ? t`${Math.floor(m / 60)} h ${m % 60} min` : t`${m / 60} h`;
  },
  /** 3723 -> "1:02:03" */
  clock(sec) {
    sec = Math.max(0, Math.floor(sec || 0));
    const hh = Math.floor(sec / 3600), mm = Math.floor((sec % 3600) / 60), ss = sec % 60;
    const pad = (n) => String(n).padStart(2, '0');
    return hh ? `${hh}:${pad(mm)}:${pad(ss)}` : `${mm}:${pad(ss)}`;
  },
  // Capture times are stored as wall-clock values, so they are shown in UTC.
  day(ts) {
    return new Date(ts * 1000).toLocaleDateString(locale(), { timeZone: 'UTC', weekday: 'long', year: 'numeric', month: 'long', day: 'numeric' });
  },
  date(ts) {
    return new Date(ts * 1000).toLocaleDateString(locale(), { year: 'numeric', month: 'short', day: 'numeric' });
  },
  dateTime(ts) {
    return new Date(ts * 1000).toLocaleString(locale(), { timeZone: 'UTC', year: 'numeric', month: 'short', day: 'numeric', hour: '2-digit', minute: '2-digit' });
  },
  /** A moment as the clock on the wall here shows it: "21:30". */
  time(ts) {
    return new Date(ts * 1000).toLocaleTimeString(locale(), { hour: '2-digit', minute: '2-digit' });
  },
  /** The day a moment falls on here, the way it is said: today, tomorrow, yesterday, else "Wed, 16 Dec". */
  dayName(ts) {
    const day = (d) => new Date(d.getFullYear(), d.getMonth(), d.getDate()).getTime();
    const away = Math.round((day(new Date(ts * 1000)) - day(new Date())) / 86400000);
    if (away === 0) return t('Today');
    if (away === 1) return t('Tomorrow');
    if (away === -1) return t('Yesterday');
    return new Date(ts * 1000).toLocaleDateString(locale(), { weekday: 'short', day: 'numeric', month: 'short' });
  },
  ago(ts) {
    const s = Math.max(0, Date.now() / 1000 - ts);
    if (s < 90) return t('just now');
    if (s < 3600) return t`${Math.round(s / 60)} min ago`;
    if (s < 86400) return t`${Math.round(s / 3600)} h ago`;
    return fmt.date(ts);
  },
  /** A day as TMDB and the server write it, "2027-03-12", the way it is said here: "12 Mar 2027". */
  isoDay(day) {
    const d = day && new Date(`${day.slice(0, 10)}T00:00:00Z`);
    return d && !Number.isNaN(d.getTime()) ? d.toLocaleDateString(locale(), { timeZone: 'UTC', year: 'numeric', month: 'short', day: 'numeric' }) : '';
  },
  /** Kilobits a second: 6200 -> "6.2 Mbps", 850 -> "850 kbps". */
  rate(kbps) {
    kbps = Math.max(0, Math.round(kbps || 0));
    if (kbps < 1000) return t`${kbps} kbps`;
    const m = kbps / 1000;
    return t`${m >= 100 ? Math.round(m) : m.toFixed(1)} Mbps`;
  },
  bytes(n) {
    if (!n) return '';
    const units = ['B', 'KB', 'MB', 'GB', 'TB'];
    let i = 0;
    while (n >= 1024 && i < units.length - 1) { n /= 1024; i++; }
    return `${n >= 100 || i === 0 ? Math.round(n) : n.toFixed(1)} ${t(units[i])}`;
  },
  episode(it) {
    if (it.season === null || it.season === undefined) return '';
    const e = it.index_end ? `${it.index}–${it.index_end}` : it.index;
    return it.season === 0 ? t`Special ${e}` : t`S${it.season} E${e}`;
  },
};

/** <img> with a width-aware srcset. `url` is an API image URL without `w`. */
/** A server picture's address at a width: joined with & where the address has a version (`?v=`) already. */
export function sized(url, width) {
  return `${url}${url.includes('?') ? '&' : '?'}w=${width}`;
}

export function img(url, { widths = [320, 480, 780], sizes = '30vw', alt = '', eager = false } = {}) {
  const sep = url.includes('?') ? '&' : '?';
  return h('img', {
    src: `${url}${sep}w=${widths[0]}`,
    srcset: widths.map((w) => `${url}${sep}w=${w} ${w}w`).join(', '),
    sizes,
    alt,
    loading: eager ? 'eager' : 'lazy',
    decoding: 'async',
  });
}

function playedMark(it) {
  if (it.kind === 'show' || it.kind === 'season') {
    if (it.unplayed === 0 && it.children > 0) return h('span', { class: 'mark done', title: t('Watched') }, icon('check'));
    if (it.unplayed > 0) return h('span', { class: 'mark', title: t`${it.unplayed} unwatched` }, String(it.unplayed));
    return null;
  }
  return it.state && it.state.played ? h('span', { class: 'mark done', title: t('Watched') }, icon('check')) : null;
}

function progressBar(it) {
  const s = it.state;
  if (!s || s.played || !s.duration || s.position < 20) return null;
  return h('span', { class: 'progress' }, h('i', { style: { width: `${Math.min(100, (s.position / s.duration) * 100)}%` } }));
}

/**
 * What stands where a poster would: the title on an empty card, and over the title's wide picture when it has one
 * (a film with a background but no poster, a home video). Nothing is cut out of a film to fill the card.
 */
export function noPoster(it, title = it.title, sizes = '(max-width: 700px) 30vw, 13vw') {
  if (!it.images || !it.images.thumb) return h('div', { class: 'blank' }, title);
  const still = img(it.images.thumb, { widths: [320, 480, 780], sizes });
  const card = h('div', { class: 'blank still' }, still, h('span', {}, title));
  // The picture does not come (the file is out of reach): the plain index card.
  still.addEventListener('error', () => { still.remove(); card.classList.remove('still'); });
  return card;
}

/** The picture of a wide card, or its title on an empty card where it has none or the picture does not come. */
export function wideArt(url, title, opts) {
  if (!url) return h('div', { class: 'blank' }, title);
  const picture = img(url, opts);
  picture.addEventListener('error', () => picture.replaceWith(h('div', { class: 'blank' }, title)));
  return picture;
}

const languageName = (() => {
  try {
    const names = new Intl.DisplayNames(['en'], { type: 'language' });
    return (code) => { try { return names.of(code) || code; } catch { return code; } };
  } catch { return (code) => code; }
})();

/** Small boxes with the languages a film can be heard in: RU EN. */
export function languageBoxes(it, max = 3) {
  const langs = (it.languages || []).filter(Boolean);
  if (!langs.length) return null;
  const label = t`Audio in ${langs.map(languageName).join(', ')}`;
  return h('span', { class: 'langs', title: label, 'aria-label': label },
    langs.slice(0, max).map((l) => h('b', {}, l.toUpperCase())), langs.length > max ? h('b', {}, `+${langs.length - max}`) : null);
}

/**
 * Poster card for movies, shows and seasons. With `opts.series`, the first
 * film of a series stands for all of them and opens the series. With
 * `opts.onFetch`, a film or show whose details were never fetched carries a
 * button that fetches them at one click. With `opts.score`, it shows how it is rated.
 */
export function posterCard(it, opts = {}) {
  const series = opts.series && it.series ? it.series : null;
  const title = series ? series.name : it.title;
  // A film pinned from the calendar: only its trailers and extras are here, which its card says at a glance.
  const wanted = it.wanted && !series;
  const score = opts.score || (wanted ? it.rating : null);
  const art = h('div', { class: 'art' },
    it.images.poster ? img(it.images.poster, { widths: [240, 320, 480], sizes: '(max-width: 700px) 30vw, 13vw', alt: '' }) : noPoster(it, title),
    series || wanted ? null : progressBar(it), series || wanted ? null : playedMark(it), score ? scoreBadge(score) : null, series ? null : lockMark(it),
    // Among films, a show says that it is one.
    opts.kindMark && it.kind === 'show' && !series ? kindMark() : null,
    series ? null : sourceMark(it),
    wanted ? wantedBadge(it) : null);
  const sub = opts.sub !== undefined ? opts.sub
    : series ? tn(series.count, '{0} film', '{0} films')
      : it.kind === 'season' ? tn(it.children, '{0} episode', '{0} episodes') : it.year || '';
  const boxes = series || opts.sub !== undefined ? null : languageBoxes(it);
  const card = h('a', { class: `card${series ? ' series' : ''}${wanted ? ' wanted' : ''}`, href: series ? `#/collection/${series.id}` : opts.href || `#/item/${it.id}`, title }, art,
    h('div', { class: 'title' }, title), sub || boxes ? h('div', { class: 'sub' }, sub ? h('span', {}, sub) : null, boxes) : null);
  if (!opts.onFetch || series || it.fetched || !['movie', 'show'].includes(it.kind)) return card;
  // The button sits on the card, not in it: a link cannot hold a button. A remote's arrows pass it by.
  return h('div', { class: 'card-wrap' }, card,
    h('button', { class: 'fetch-one', type: 'button', title: t('Fetch its details'), 'aria-label': t`Fetch details for ${title}`, 'data-nav': 'skip',
      onclick: (e) => opts.onFetch(it, e.currentTarget) }, icon('fetch'), h('span', {}, 'TMDB')));
}

/** The storage services a title may be kept with: what each is called, and the letter its mark carries. */
export const SERVICES = { dropbox: ['Dropbox', 'D'] };

/**
 * Where a title is kept, when that is not the server's own disks: a small cloud in the bottom left corner of its
 * picture, in the service's colour, with its first letter. The marks are Kinoteka's own, not the services' logos.
 */
export function sourceMark(it) {
  const service = it && it.source && SERVICES[it.source];
  if (!service) return null;
  const label = t('Kept with {0}', service[0]);
  return h('span', { class: `from ${it.source}`, title: label, 'aria-label': label, role: 'img' }, icon('cloud'), h('b', { 'aria-hidden': 'true' }, service[1]));
}

/** A file's path as people read it: one kept with a service by the service's name ("Dropbox: Films/Solaris.mkv"). */
export function storedPath(path, service) {
  const m = /^cloud:\d+\/(.*)$/.exec(path || '');
  return m ? `${(SERVICES[service] || [t('Cloud storage')])[0]}: ${m[1]}` : path;
}

/** What tells a show from the films around it, on its poster. */
export function kindMark() {
  return h('span', { class: 'kind-mark' }, icon('show'), h('span', {}, t('TV show')));
}

/**
 * What a pinned film's poster says: only trailers and extras are here, and the day the film comes out (or came out).
 * A pinned show's says the day it starts (or started).
 */
export function wantedBadge(it) {
  const day = fmt.isoDay(it.release_date);
  const coming = it.release_date && it.release_date.slice(0, 10) > new Date().toISOString().slice(0, 10);
  const when = !day ? null : it.kind === 'show' ? (coming ? t('Starts {0}', day) : t('Started {0}', day)) : coming ? t('Comes out {0}', day) : t('Out {0}', day);
  return h('span', { class: `wanted-badge${coming ? ' coming' : ''}` }, h('b', {}, t('Trailers only')), when ? h('span', {}, when) : null);
}

/** A title that asks for the adult PIN before it plays: a lock in a corner of its picture. */
export function lockMark(it) {
  return it.locked ? h('span', { class: 'lock', title: t('Asks for the PIN'), 'aria-label': t('Asks for the PIN') }, icon('lock')) : null;
}

/** How a film is rated, on its poster: TMDB's score out of ten. */
export function scoreBadge(score, votes) {
  return h('span', { class: 'score', title: votes ? tn(votes, '{0} vote on TMDB', '{0} votes on TMDB') : t('Score') }, icon('star'), score.toFixed(1));
}

/** Landscape card for episodes, home videos, extras and albums. */
export function wideCard(it, opts = {}) {
  const title = opts.title || (it.kind === 'episode' && it.root_title ? it.root_title : it.title);
  const sub = opts.sub !== undefined ? opts.sub
    : it.kind === 'episode' ? `${fmt.episode(it)}  ${it.title}`
      : it.kind === 'album' ? tn(it.children, '{0} item', '{0} items')
        : it.taken_at ? fmt.date(it.taken_at) : (it.year || '');
  // `opts.image` set to null: a card that has no picture of its own, an extra of a film say.
  const art = h('div', { class: 'art' },
    wideArt(opts.image !== undefined ? opts.image : it.images.thumb, title, { widths: [320, 480, 780], sizes: '(max-width: 700px) 45vw, 24vw' }),
    opts.play ? h('span', { class: 'play-hint' }, icon('play')) : null,
    it.duration && it.kind !== 'album' ? h('span', { class: 'dur' }, fmt.clock(it.duration)) : null,
    progressBar(it), playedMark(it), lockMark(it), sourceMark(it));
  const attrs = { class: 'card wide', title };
  if (opts.onclick) {
    attrs.href = opts.href || `#/item/${it.id}`;
    attrs.onclick = (e) => { e.preventDefault(); opts.onclick(e); };
  } else {
    attrs.href = opts.href || `#/item/${it.id}`;
  }
  return h('a', attrs, art, h('div', { class: 'title' }, title), sub ? h('div', { class: 'sub' }, sub) : null);
}

export function cardFor(it, opts) {
  return ['movie', 'show', 'season'].includes(it.kind) ? posterCard(it, opts) : wideCard(it, opts);
}

/** Says something for a moment. With `undo` it stays longer and has a button that takes back what was done. */
export function toast(message, kind, { undo = null } = {}) {
  const el = h('div', { class: `toast ${kind || ''}${undo ? ' act' : ''}`, role: kind === 'error' ? 'alert' : 'status' }, h('span', {}, message),
    undo ? h('button', { type: 'button', onclick: () => { el.remove(); undo(); } }, t('Undo')) : null);
  document.getElementById('toasts').append(el);
  setTimeout(() => el.remove(), kind === 'error' ? 7000 : undo ? 8000 : 3500);
}

/**
 * A card of "Continue watching" with a small button in its corner that takes the title out of the row: `aside` does
 * it and `back` undoes it, each answering once the server has, and `after` draws the page that is up again (after
 * either: Undo is pressed on a page drawn since). The title's place stays with the server, and watching it again
 * brings it back. The button shows under the pointer, under the keyboard, and always where there is no pointer; a
 * remote's arrows pass it by.
 */
export function withRemove(card, title, { aside, back, after }) {
  const button = h('button', {
    class: 'card-x', type: 'button', title: t('Remove from Continue watching'), 'aria-label': t('Remove “{0}” from Continue watching', title), 'data-nav': 'skip',
    onclick: (e) => run(e.currentTarget, async () => {
      await aside();
      toast(t('Removed from Continue watching'), '', { undo: () => run(null, async () => { await back(); after(); }) });
      after();
    }),
  }, icon('close'));
  return h('div', { class: 'card-wrap wide' }, card, button);
}

/** Runs an async action from a button: disables it meanwhile, reports failures. */
export async function run(button, fn) {
  if (button) button.disabled = true;
  try {
    return await fn();
  } catch (e) {
    toast(e.message || String(e), 'error');
    return undefined;
  } finally {
    if (button) button.disabled = false;
  }
}

/**
 * Modal dialog. `build(close)` returns { body, footer } nodes and, optionally,
 * an `onClose` function that runs however the dialog is dismissed.
 * Resolves with whatever is passed to close().
 */
export function dialog(title, build, { large = false } = {}) {
  return new Promise((resolve) => {
    const dlg = h('dialog', { class: large ? 'large' : '' });
    let result;
    const close = (value) => { result = value; dlg.close(); };
    const parts = build(close);
    dlg.append(h('div', { class: 'd-wrap' },
      h('header', {}, h('h2', {}, title), h('button', { class: 'icon-btn', type: 'button', 'aria-label': t('Close'), onclick: () => close() }, icon('close'))),
      h('div', { class: 'd-body' }, parts.body),
      parts.footer ? h('footer', {}, parts.footer) : null));
    dlg.addEventListener('close', () => { if (parts.onClose) parts.onClose(); dlg.remove(); resolve(result); });
    document.body.append(dlg);
    dlg.showModal();
  });
}

export function confirmDialog(title, text, okLabel, danger) {
  return dialog(title, (close) => ({
    body: h('p', { class: 'lede' }, text),
    footer: [
      h('button', { class: 'btn', type: 'button', onclick: () => close(false) }, t('Cancel')),
      h('button', { class: `btn ${danger ? 'danger' : 'primary'}`, type: 'button', onclick: () => close(true) }, okLabel),
    ],
  })).then(Boolean);
}

/** Calls `load(offset)` whenever the sentinel scrolls into view, until it returns false. */
export function infinite(container, load) {
  const sentinel = h('div', { class: 'sentinel' });
  container.after(sentinel);
  let busy = false, done = false;
  const io = new IntersectionObserver(async (entries) => {
    if (!entries.some((e) => e.isIntersecting) || busy || done) return;
    busy = true;
    try {
      done = (await load()) === false;
    } catch (e) {
      done = true;
      toast(e.message, 'error');
    }
    busy = false;
    if (done) io.disconnect();
    else if (sentinel.isConnected && sentinel.getBoundingClientRect().top < innerHeight + 600) { io.unobserve(sentinel); io.observe(sentinel); }
  }, { rootMargin: '800px' });
  io.observe(sentinel);
  return () => io.disconnect();
}

/**
 * A choice among many, with a search: a button that shows what is chosen and opens a list with a search field
 * above it. Typing narrows the list by the name, what is said under it, other names (`keys`) and the code; arrows move, Enter takes,
 * Escape closes. It stands in for a <select>: `value` reads and sets the choice, and a `change` event follows a pick.
 *   searchPick([{ value: 'de', label: 'Deutsch', also: 'German' }], 'de', { onchange: (e) => … e.target.value })
 */
export function searchPick(options, current, attrs = {}) {
  const fold = (s) => String(s || '').normalize('NFD').replace(/[\u0300-\u036f]/g, '').toLowerCase();
  let value = options.some((o) => o.value === current) ? current : (options[0] && options[0].value);
  let active = 0;
  let shown = [];
  const { onchange, ...rest } = attrs;
  const label = h('span', { class: 'grow' });
  const button = h('button', { type: 'button', class: 'spick-now', 'aria-haspopup': 'listbox', 'aria-expanded': 'false' }, label);
  const search = h('input', { type: 'search', class: 'spick-search', placeholder: t('Search'), autocomplete: 'off', spellcheck: 'false', 'aria-label': t('Search') });
  const list = h('div', { class: 'spick-list', role: 'listbox' });
  const panel = h('div', { class: 'spick-panel', hidden: true }, search, list);
  const root = h('div', { ...rest, class: `spick ${rest.class || ''}`.trim() }, button, panel);

  const drawNow = () => {
    const o = options.find((x) => x.value === value);
    label.textContent = o ? o.label : '';
  };
  const draw = () => {
    const words = fold(search.value).split(/\s+/).filter(Boolean);
    shown = options.filter((o) => {
      const hay = fold(`${o.label} ${o.also || ''} ${o.keys || ''} ${o.value}`);
      return words.every((w) => hay.includes(w));
    });
    active = Math.max(0, Math.min(active, shown.length - 1));
    list.replaceChildren(...(shown.length ? shown.map((o, i) => h('button', {
      type: 'button', role: 'option', 'aria-selected': String(o.value === value), class: i === active ? 'active' : '',
      onclick: () => take(o),
    }, h('span', { class: 'grow' }, o.label), o.also && o.also !== o.label ? h('small', {}, o.also) : null))
      : [h('p', { class: 'spick-none' }, t('Nothing matches'))]));
    const on = list.children[active];
    if (on && on.scrollIntoView) on.scrollIntoView({ block: 'nearest' });
  };
  const open = () => {
    panel.hidden = false;
    button.setAttribute('aria-expanded', 'true');
    search.value = '';
    active = Math.max(0, options.findIndex((o) => o.value === value));
    draw();
    search.focus();
  };
  const close = (refocus) => {
    if (panel.hidden) return;
    panel.hidden = true;
    button.setAttribute('aria-expanded', 'false');
    if (refocus) button.focus();
  };
  const take = (o) => {
    close(true);
    if (o.value === value) return;
    value = o.value;
    drawNow();
    root.dispatchEvent(new Event('change', { bubbles: true }));
  };
  button.addEventListener('click', () => (panel.hidden ? open() : close(false)));
  search.addEventListener('input', () => { active = 0; draw(); });
  search.addEventListener('keydown', (e) => {
    if (e.key === 'ArrowDown' || e.key === 'ArrowUp') {
      e.preventDefault();
      active = (active + (e.key === 'ArrowDown' ? 1 : -1) + shown.length) % Math.max(1, shown.length);
      draw();
    } else if (e.key === 'Enter') {
      e.preventDefault();
      if (shown[active]) take(shown[active]);
    } else if (e.key === 'Escape') {
      e.preventDefault();
      close(true);
    }
  });
  // The list keeps the focus in the search field, and a press in the panel is not the label's press of the button.
  list.addEventListener('mousedown', (e) => e.preventDefault());
  panel.addEventListener('click', (e) => { if (!e.target.closest('button, input')) e.preventDefault(); });
  root.addEventListener('focusout', (e) => { if (!root.contains(e.relatedTarget)) close(false); });
  Object.defineProperty(root, 'value', {
    get: () => value,
    set: (v) => { if (options.some((o) => o.value === v)) { value = v; drawNow(); } },
  });
  if (onchange) root.addEventListener('change', onchange);
  drawNow();
  return root;
}
