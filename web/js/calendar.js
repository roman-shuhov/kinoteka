// The release calendar: a year as a ring of its months, zoomed out to its decade and to every decade of film, or in to
// a month's weeks and a week's days. Each part of the ring says how many films came out then (TMDB's count, rough)
// and how many of them are in the library; a year, a month, a week or a day lists its films, the library's first and TMDB's
// best known after them, dimmed, in the order chosen: best known, rating, date or title. Films still to come are in it too.
// A film the library does not have opens in a window at a press: what TMDB tells of it, its trailer (pulled the
// moment the window opens), and Pin.
// The calendar is of films when it first opens. Two switches beside its name turn its films and its TV shows on and
// off: one of them or both together, and never neither; the choice is kept in this browser. Shows are counted and
// listed by the day they first aired, narrowed down the same ways (a country is where a show was made); listed with
// films, each show carries a mark. A show is looked at like a film, and pinned like one, among the shows.

import { api } from './api.js';
import { h, icon, posterCard, dialog, toast, run, fmt, wantedBadge, kindMark } from './ui.js';
import { t, tn, tServer, language } from './i18n.js';
import { online } from './portal.js';
import { clipOnTelevision } from './castbar.js';
import { shareLine } from './fit.js';

/** The first decade the ring of every decade starts with: films go back to the 1890s. */
const FIRST_DECADE = 1890;

/** The countries whose cinemas the calendar can go by: the United States first, the others by name. */
const COUNTRIES = ['US', 'GB', 'CA', 'AU', 'IE', 'NZ', 'DE', 'AT', 'CH', 'FR', 'BE', 'NL', 'IT', 'ES', 'PT', 'SE', 'NO', 'DK', 'FI',
  'PL', 'CZ', 'HU', 'RO', 'BG', 'GR', 'UA', 'BY', 'RU', 'KZ', 'GE', 'TR', 'IL', 'AE', 'IN', 'CN', 'HK', 'TW', 'JP', 'KR', 'TH', 'ID',
  'PH', 'SG', 'MY', 'BR', 'MX', 'AR', 'CL', 'CO', 'ZA', 'EG', 'NG'];
const DEFAULT_COUNTRY = 'US';
/** The orders a list of films can be put in: what each is called, drawn with, and which way it starts. */
const ORDERS = { known: ['Best known', 'known', 'desc'], rating: ['Rating', 'star', 'desc'], date: ['Date', 'calendar', 'asc'], title: ['Title', 'az', 'asc'] };
/** Fewer votes than this say little about a film: by rating, such films come after the others. */
const FEW_VOTES = 10;
/** Where the calendar was narrowed to last, in this browser. */
const kept = {
  get(key, fallback) { try { return localStorage.getItem(`calendar.${key}`) ?? fallback; } catch { return fallback; } },
  set(key, value) { try { localStorage.setItem(`calendar.${key}`, value); } catch { /* storage unavailable */ } },
};

const pad = (n) => String(n).padStart(2, '0');
const utc = (y, m, d) => new Date(Date.UTC(y, m, d));
const iso = (date) => `${date.getUTCFullYear()}-${pad(date.getUTCMonth() + 1)}-${pad(date.getUTCDate())}`;
const parse = (text) => {
  const [y, m, d] = String(text).split('-').map(Number);
  return utc(y, (m || 1) - 1, d || 1);
};
const addDays = (date, n) => utc(date.getUTCFullYear(), date.getUTCMonth(), date.getUTCDate() + n);
const mondayOf = (date) => addDays(date, -((date.getUTCDay() + 6) % 7));
const todayIso = () => {
  const now = new Date();
  return iso(utc(now.getFullYear(), now.getMonth(), now.getDate()));
};
const thisDecade = () => Math.floor(new Date().getFullYear() / 10) * 10;
const lang = () => language() || document.documentElement.lang || 'en';
const dates = (options) => new Intl.DateTimeFormat(lang(), { timeZone: 'UTC', ...options });
const number = (n) => new Intl.NumberFormat(lang()).format(n);

// ───────────────────────────── periods ─────────────────────────────
// A period is { level, at }: every decade ('decades'), a decade (1990), a year (2019), a month ('2019-03'), a week (by
// its Monday, '2019-03-04') or a day ('2019-03-05'). The ring shows a period's parts; a day is only ever a part.

/** The first and last day of a period, as `YYYY-MM-DD`. */
function span(p) {
  switch (p.level) {
    case 'decades': return { from: `${FIRST_DECADE}-01-01`, to: `${thisDecade() + 9}-12-31` };
    case 'decade': return { from: `${p.at}-01-01`, to: `${p.at + 9}-12-31` };
    case 'year': return { from: `${p.at}-01-01`, to: `${p.at}-12-31` };
    case 'month': {
      const first = parse(`${p.at}-01`);
      return { from: iso(first), to: iso(utc(first.getUTCFullYear(), first.getUTCMonth() + 1, 0)) };
    }
    case 'week': return { from: p.at, to: iso(addDays(parse(p.at), 6)) };
    default: return { from: p.at, to: p.at };
  }
}

/** The parts the ring of a period has. */
function parts(p) {
  const out = [];
  switch (p.level) {
    case 'decades':
      for (let d = FIRST_DECADE; d <= thisDecade(); d += 10) out.push({ level: 'decade', at: d });
      break;
    case 'decade':
      for (let y = p.at; y < p.at + 10; y += 1) out.push({ level: 'year', at: y });
      break;
    case 'year':
      for (let m = 1; m <= 12; m += 1) out.push({ level: 'month', at: `${p.at}-${pad(m)}` });
      break;
    case 'month': {
      // Every week that has a day of the month, Monday to Sunday.
      const { from, to } = span(p);
      for (let week = mondayOf(parse(from)); iso(week) <= to; week = addDays(week, 7)) out.push({ level: 'week', at: iso(week) });
      break;
    }
    case 'week':
      for (let n = 0; n < 7; n += 1) out.push({ level: 'day', at: iso(addDays(parse(p.at), n)) });
      break;
    default:
  }
  return out;
}

/** The period one step out. A week belongs to the month its Thursday is in. */
function parent(p) {
  switch (p.level) {
    case 'decade': return { level: 'decades', at: null };
    case 'year': return { level: 'decade', at: Math.floor(p.at / 10) * 10 };
    case 'month': return { level: 'year', at: Number(p.at.slice(0, 4)) };
    case 'week': return { level: 'month', at: iso(addDays(parse(p.at), 3)).slice(0, 7) };
    case 'day': return { level: 'week', at: iso(mondayOf(parse(p.at))) };
    default: return null;
  }
}

/** The period before (`-1`) or after (`1`) this one, of the same length. */
function shift(p, way) {
  switch (p.level) {
    case 'decade': return { level: 'decade', at: p.at + 10 * way };
    case 'year': return { level: 'year', at: p.at + way };
    case 'month': {
      const first = parse(`${p.at}-01`);
      return { level: 'month', at: iso(utc(first.getUTCFullYear(), first.getUTCMonth() + way, 1)).slice(0, 7) };
    }
    case 'week': return { level: 'week', at: iso(addDays(parse(p.at), 7 * way)) };
    default: return null;
  }
}

const same = (a, b) => a && b && a.level === b.level && String(a.at) === String(b.at);

/** What a period is called: in full above the ring and the list, briefly on its part of the ring. */
function label(p, brief = false) {
  switch (p.level) {
    case 'decades': return t('Every decade');
    case 'decade': return t('{0}s', p.at);
    case 'year': return String(p.at);
    case 'month': return dates(brief ? { month: 'short' } : { month: 'long', year: 'numeric' }).format(parse(`${p.at}-01`));
    case 'week': {
      const { from, to } = span(p);
      const f = dates(brief ? { day: 'numeric', month: 'short' } : { day: 'numeric', month: 'long', year: 'numeric' });
      return f.formatRange ? f.formatRange(parse(from), parse(to)) : `${f.format(parse(from))} – ${f.format(parse(to))}`;
    }
    default: return dates(brief ? { weekday: 'short', day: 'numeric' } : { weekday: 'long', day: 'numeric', month: 'long', year: 'numeric' }).format(parse(p.at));
  }
}

/** Whether a period is still to come, wholly. */
const ahead = (p) => span(p).from > todayIso();
const holds = (p, day) => { const { from, to } = span(p); return from <= day && day <= to; };

/** The part the ring picks when it opens on a period: today's where today is in it, else the first. */
function firstPick(p, list) {
  const today = todayIso();
  return list.find((x) => holds(x, today)) || list[0];
}

/** A year, month, week or day lists its films (a year its best known); a decade has too many, and gives numbers. */
const lists = (p) => p.level === 'year' || p.level === 'month' || p.level === 'week' || p.level === 'day';

// ───────────────────────────── the ring ─────────────────────────────

/** The seasons around a year: winter blue, spring green, summer gold, autumn rust; any ring borrows the wheel. */
const SEASONS = [212, 198, 158, 128, 96, 62, 46, 36, 24, 12, 344, 262];
function hueAt(fraction) {
  const at = fraction * SEASONS.length;
  const a = SEASONS[Math.floor(at) % SEASONS.length];
  let b = SEASONS[(Math.floor(at) + 1) % SEASONS.length];
  if (Math.abs(b - a) > 180) b += b < a ? 360 : -360;
  return (a + (b - a) * (at - Math.floor(at)) + 360) % 360;
}

const SVG = 'http://www.w3.org/2000/svg';
function s(tag, attrs, ...children) {
  const el = document.createElementNS(SVG, tag);
  for (const [k, v] of Object.entries(attrs || {})) if (v !== null && v !== undefined && v !== false) el.setAttribute(k, v);
  for (const c of children) if (c !== null && c !== undefined) el.append(c instanceof Node ? c : document.createTextNode(String(c)));
  return el;
}

const polar = (cx, cy, r, deg) => [cx + r * Math.cos((deg * Math.PI) / 180), cy + r * Math.sin((deg * Math.PI) / 180)];
function sector(cx, cy, r, R, a0, a1) {
  const [x0, y0] = polar(cx, cy, R, a0);
  const [x1, y1] = polar(cx, cy, R, a1);
  const [x2, y2] = polar(cx, cy, r, a1);
  const [x3, y3] = polar(cx, cy, r, a0);
  const big = a1 - a0 > 180 ? 1 : 0;
  return `M${x0} ${y0} A${R} ${R} 0 ${big} 1 ${x1} ${y1} L${x2} ${y2} A${r} ${r} 0 ${big} 0 ${x3} ${y3} Z`;
}

/** The ring of a period's parts, each with how many films came out then (`words` says a count aloud); the picked one outlined. */
function drawRing(list, counts, picked, pick, zoomInto, words) {
  const C = 300, R = 292, r = 176;
  const n = list.length;
  const gap = n > 1 ? 1.4 : 0;
  const most = Math.max(1, ...counts.map((c) => (c ? c.tmdb ?? c.own : 0)));
  const svg = s('svg', { viewBox: '0 0 600 600', role: 'group', 'aria-label': t('Release calendar') });
  list.forEach((p, i) => {
    const a0 = -90 + (i * 360) / n + gap / 2;
    const a1 = -90 + ((i + 1) * 360) / n - gap / 2;
    const mid = (a0 + a1) / 2;
    const c = counts[i];
    const amount = c ? c.tmdb ?? c.own : null;
    const heat = amount == null ? 0 : Math.sqrt(amount / most);
    const hue = hueAt(n === 12 ? i / 12 : (i + 0.5) / n);
    const fill = `hsl(${hue.toFixed(0)} ${(26 + 18 * heat).toFixed(0)}% ${(14 + 20 * heat).toFixed(0)}%)`;
    // The name, the number and the library's own stand one above the other in the middle of the part.
    const [mx, my] = polar(C, C, (R + r) / 2, mid);
    const lines = amount == null ? 1 : c && c.own && c.tmdb != null ? 3 : 2;
    const top = my - (lines - 1) * 13;
    const [lx, ly] = [mx, top];
    const [nx, ny] = [mx, top + 27];
    const [ox, oy] = [mx, top + 52];
    const what = [label(p), amount == null ? null : words(c),
      c && c.own ? tn(c.own, '{0} in your library', '{0} in your library') : null].filter(Boolean).join(', ');
    const seg = s('g', { class: `seg${same(p, picked) ? ' on' : ''}${ahead(p) ? ' future' : ''}`, tabindex: '0', role: 'button', 'aria-pressed': String(same(p, picked)), 'aria-label': what },
      s('path', { d: sector(C, C, r, R, a0, a1), fill }),
      s('text', { x: lx, y: ly, class: 'name', 'text-anchor': 'middle', 'dominant-baseline': 'middle' }, label(p, true)),
      amount == null ? null : s('text', { x: nx, y: ny, class: 'n', 'text-anchor': 'middle', 'dominant-baseline': 'middle' },
        c.tmdb != null ? short(c.tmdb) : String(c.own)),
      c && c.own && c.tmdb != null ? s('text', { x: ox, y: oy, class: 'mine', 'text-anchor': 'middle', 'dominant-baseline': 'middle' }, `★ ${c.own}`) : null);
    seg.addEventListener('click', () => pick(p));
    seg.addEventListener('dblclick', () => zoomInto(p));
    seg.addEventListener('keydown', (e) => {
      if (e.key === 'Enter' || e.key === ' ') {
        e.preventDefault();
        if (same(p, picked) && p.level !== 'day') zoomInto(p);
        else pick(p);
      }
    });
    svg.append(seg);
  });
  return svg;
}

/** 1234 → "1.2k": a number short enough for its part of the ring. */
function short(n) {
  if (n < 1000) return String(n);
  if (n < 10000) return `${(n / 1000).toFixed(1).replace(/\.0$/, '')}k`;
  return `${Math.round(n / 1000)}k`;
}

// ───────────────────────────── the page ─────────────────────────────

/** Where the page opened last: its address keeps it, so the back button and a link bring it back. */
function fromQuery(query) {
  const level = query.get('level');
  const at = query.get('at');
  let p = { level: 'year', at: new Date().getFullYear() };
  if (level === 'decades') p = { level, at: null };
  else if (level === 'decade' && /^\d{4}$/.test(at || '')) p = { level, at: Number(at) - (Number(at) % 10) };
  else if (level === 'year' && /^\d{4}$/.test(at || '')) p = { level, at: Number(at) };
  else if (level === 'month' && /^\d{4}-\d{2}$/.test(at || '')) p = { level, at };
  else if (level === 'week' && /^\d{4}-\d{2}-\d{2}$/.test(at || '')) p = { level, at: iso(mondayOf(parse(at))) };
  const list = parts(p);
  const wanted = query.get('pick');
  const person = (role) => (/^\d+$/.test(query.get(role) || '') ? { id: Number(query.get(role)), name: query.get(`${role}_name`) || '' } : null);
  const country = query.has('country') ? query.get('country') : kept.get('country', DEFAULT_COUNTRY);
  const sort = ORDERS[kept.get('sort', '')] ? kept.get('sort', '') : 'known';
  return {
    // Films, shows or both: as its address says (the switches write it there), else as this browser left it, and
    // films the first time.
    kind: [query.get('kind'), kept.get('kind', ''), 'movie'].find((kind) => KINDS.includes(kind)),
    period: p,
    picked: list.find((x) => String(x.at) === wanted) || firstPick(p, list),
    sort,
    order: ['asc', 'desc'].includes(kept.get('order', '')) ? kept.get('order', '') : ORDERS[sort][2],
    filters: { country: country === 'any' || COUNTRIES.includes(country) ? country : DEFAULT_COUNTRY, actor: person('actor'), director: person('director'), q: query.get('q') || '',
      // A genre, by TMDB's number for it.
      genre: /^[1-9]\d*$/.test(query.get('genre') || '') ? Number(query.get('genre')) : null },
    // The genres to choose from, once the server has told them: those of the kinds the calendar is of.
    genres: [],
  };
}

/** What the filters ask of the server. */
function filterQuery(f) {
  return { country: f.country || 'any', actor: f.actor ? f.actor.id : '', director: f.director ? f.director.id : '', q: f.q.trim(), genre: f.genre || '' };
}

/** Whether the calendar is someone's films, or a title's, rather than every film: those go by the day each first came out. */
const listed = (f) => Boolean(f.actor || f.director || f.q.trim());

/** What the calendar can be of: films, TV shows, or both together. */
const KINDS = ['movie', 'show', 'all'];
/** Whether the calendar is of TV shows alone, not of films. */
const ofShows = (state) => state.kind === 'show';
/** Whether it is of films and shows together. */
const ofBoth = (state) => state.kind === 'all';
/** The kinds it is of, films first. */
const kindsOf = (state) => (ofBoth(state) ? ['movie', 'show'] : [ofShows(state) ? 'show' : 'movie']);

/** What the calendar asks of the server: its filters, and shows, or both, where it is not of films alone. */
function asked(state) {
  return { ...filterQuery(state.filters), kind: state.kind === 'movie' ? '' : state.kind };
}

/** How many of them, exactly or roughly: "3 films", "about 1,200 shows". */
function howMany(n, shows, exact) {
  if (shows) return exact ? tn(n, '{0} show', '{0} shows', number(n)) : tn(n, 'about {0} show', 'about {0} shows', number(n));
  return exact ? tn(n, '{0} film', '{0} films', number(n)) : tn(n, 'about {0} film', 'about {0} films', number(n));
}

/** TMDB's number of one kind in a count: the count's own, or of both its part for that kind. */
function tmdbOf(c, kind, state) {
  if (!c) return null;
  if (!ofBoth(state)) return c.tmdb ?? null;
  return c.of && c.of[kind] ? c.of[kind].tmdb ?? null : null;
}

/** A count in words: "about 40 films", and of both "about 40 films · about 12 shows". */
function countWords(c, state) {
  const exact = listed(state.filters);
  const said = kindsOf(state).map((kind) => { const n = tmdbOf(c, kind, state); return n == null ? null : howMany(n, kind === 'show', exact); });
  return said.filter(Boolean).join(' · ') || null;
}

function address(state) {
  const f = state.filters;
  return `#/calendar${api.query({
    kind: state.kind === 'movie' ? '' : state.kind,
    level: state.period.level, at: state.period.at ?? '', pick: state.picked ? state.picked.at : '',
    country: f.country, actor: f.actor ? f.actor.id : '', actor_name: f.actor ? f.actor.name : '',
    director: f.director ? f.director.id : '', director_name: f.director ? f.director.name : '', q: f.q, genre: f.genre || '',
  })}`;
}

/** A country's name in the reader's language. */
function countryName(code) {
  try { return new Intl.DisplayNames([lang()], { type: 'region' }).of(code) || code; } catch { return code; }
}

/** The bar that narrows the calendar down: a country's cinemas, a genre, an actor, a director, words of a title. */
function filterBar(state, change) {
  const f = state.filters;
  const shows = ofShows(state);
  const both = ofBoth(state);
  const names = COUNTRIES.map((c) => [c, countryName(c)]);
  const sorted = [names[0], ...names.slice(1).sort((a, b) => a[1].localeCompare(b[1], lang()))];
  // A film has a day of its own in each country's cinemas; of a show, a country is where it was made. Of both, it
  // is each to its own: the films that came out there, the shows made there.
  const where = both ? t('Country') : shows ? t('Made in') : t('Released in');
  const country = h('select', { 'aria-label': where, onchange: (e) => { kept.set('country', e.target.value); change({ country: e.target.value }); } },
    h('option', { value: 'any', selected: f.country === 'any' }, shows || both ? t('Anywhere') : t('Anywhere, first release')),
    sorted.map(([code, name]) => h('option', { value: code, selected: f.country === code }, name)));
  const person = (role) => {
    const who = f[role];
    // Whoever created a show is to it what a director is to a film.
    const word = role === 'actor' ? t('Actor') : shows ? t('Creator') : t('Director');
    const again = both ? t('Show everything again') : shows ? t('Show every show again') : t('Show every film again');
    if (who) {
      return h('span', { class: 'chip' }, h('span', { class: 'chip-label' }, `${word}: `, h('strong', {}, who.name || `#${who.id}`)),
        h('button', { type: 'button', class: 'chip-x', 'aria-label': again, title: again, onclick: () => change({ [role]: null }) }, icon('close')));
    }
    return h('button', { type: 'button', class: 'pill', onclick: async () => {
      const picked = await pickPerson(role, state.kind);
      if (picked) change({ [role]: picked });
    } }, icon('plus'), h('span', { class: 'pill-label' }, word));
  };
  // A genre, one at a time: TMDB's, as it names them for the kinds the calendar is of. Not offered where the server
  // has none to tell (TMDB cannot be asked, or the server is an older one).
  const genre = !state.genres.length ? null : h('label', { class: 'cal-country cal-genre' }, h('span', {}, t('Genre')),
    h('select', { 'aria-label': t('Genre'), onchange: (e) => change({ genre: Number(e.target.value) || null }) },
      h('option', { value: '', selected: !f.genre }, t('All genres')),
      state.genres.map((g) => h('option', { value: String(g.id), selected: f.genre === g.id }, g.name))));
  let typing;
  const words = h('input', { type: 'search', value: f.q, placeholder: t('Words of a title'), 'aria-label': t('Words of a title'), autocomplete: 'off', spellcheck: 'false',
    oninput: (e) => { clearTimeout(typing); typing = setTimeout(() => change({ q: e.target.value }), 450); } });
  const hints = [shows ? null : t('With an actor, a director or words, films go by the day each first came out, wherever.'),
    shows || both ? t('With an actor, a creator or words, shows are listed wherever they were made.') : null].filter(Boolean);
  const hint = listed(f) && f.country !== 'any' ? h('p', { class: 'hint cal-filter-hint' }, hints.join(' ')) : null;
  return h('div', { class: 'cal-filters' },
    h('label', { class: 'cal-country' }, h('span', {}, where), country), genre,
    person('actor'), person('director'), h('label', { class: 'cal-words' }, icon('search'), words), hint);
}

/** The order of a list, one press each: best known, rating, date, title; pressed again, it turns round. */
function orderBar(state, change) {
  return h('div', { class: 'pills cal-sort', role: 'group', 'aria-label': t('Sort by') }, Object.keys(ORDERS).map((key) => {
    const [name, glyph, first] = ORDERS[key];
    const on = state.sort === key;
    const order = on ? state.order : first;
    const label = on ? `${t(name)}, ${order === 'asc' ? t('ascending') : t('descending')}` : t`Sort by ${t(name).toLowerCase()}`;
    return h('button', { type: 'button', class: 'pill', 'aria-pressed': String(on), title: label, 'aria-label': label,
      onclick: () => change(on ? { order: order === 'asc' ? 'desc' : 'asc' } : { sort: key, order: first }) },
    icon(glyph), h('span', { class: 'pill-label' }, t(name)), on ? icon(order === 'asc' ? 'up' : 'down') : null);
  }));
}

/**
 * Films in the order chosen. TMDB's come best known first and the library's in the order they came out, and each
 * stays so where the order chosen says nothing about it. By rating, films nobody rated come last either way, and
 * among TMDB's a rating from a handful of votes comes after the others.
 */
function inOrder(list, sort, order, own = false) {
  const way = order === 'asc' ? 1 : -1;
  const byTitle = (a, b) => a.title.localeCompare(b.title, lang(), { numeric: true, sensitivity: 'base' });
  const out = list.slice();
  if (sort === 'title') {
    out.sort((a, b) => way * byTitle(a, b));
  } else if (sort === 'rating') {
    const group = (f) => (!f.rating ? 2 : !own && (f.votes || 0) < FEW_VOTES ? 1 : 0);
    out.sort((a, b) => group(a) - group(b) || way * ((a.rating || 0) - (b.rating || 0)) || byTitle(a, b));
  } else if (sort === 'date') {
    if (own) {
      if (order === 'desc') out.reverse();
    } else {
      out.sort((a, b) => Number(!a.date) - Number(!b.date) || way * (a.date || '').localeCompare(b.date || '') || byTitle(a, b));
    }
  } else if (!own && order === 'asc') {
    out.reverse();
  }
  return out;
}

/**
 * A window that finds an actor or a director by name: the library's first, TMDB's after them. `kind` is what the
 * calendar is of: of shows a director is whoever created one, of both whoever directed films or created shows.
 */
function pickPerson(role, kind = 'movie') {
  const shows = kind === 'show';
  const both = kind === 'all';
  const title = role === 'actor' ? t('Narrow to an actor') : shows ? t('Narrow to a creator') : t('Narrow to a director');
  return dialog(title, (close) => {
    const input = h('input', { type: 'search', placeholder: role === 'actor' ? t('An actor’s or actress’s name')
      : shows || both ? t('A creator’s or a director’s name') : t('A director’s name'), autocomplete: 'off', spellcheck: 'false' });
    const list = h('ul', {});
    const note = h('p', { class: 'hint note', hidden: true });
    let asked = 0;
    let timer;
    const look = async () => {
      const q = input.value.trim();
      const mine = ++asked;
      if (q.length < 2) { list.replaceChildren(); note.hidden = true; return; }
      let answer;
      try {
        answer = await api.get(`/calendar/people${api.query({ q, role, kind: kind === 'movie' ? '' : kind })}`);
      } catch (e) {
        if (mine === asked) { note.textContent = e.message; note.hidden = false; }
        return;
      }
      if (mine !== asked) return;
      note.textContent = answer.tmdb_note ? t('TMDB could not be asked ({0}): only people of your library are offered.', tServer(answer.tmdb_note)) : '';
      note.hidden = !answer.tmdb_note;
      list.replaceChildren(...(answer.people.length ? answer.people.map((p) => h('li', {},
        p.image ? h('img', { class: 'face', src: p.image.includes('?') ? `${p.image}&w=120` : `${p.image}?w=120`, alt: '', loading: 'lazy' }) : h('span', { class: 'face blank' }, icon('user')),
        h('span', { class: 'who' }, h('strong', {}, p.name),
          h('span', { class: 'hint' }, !p.films ? t('On TMDB') : both ? tn(p.films, '{0} in your library', '{0} in your library')
            : shows ? tn(p.films, '{0} of your shows', '{0} of your shows') : tn(p.films, '{0} of your films', '{0} of your films'))),
        h('button', { type: 'button', class: 'btn', onclick: () => close({ id: p.tmdb, name: p.name }) }, t('Choose'))))
        : [h('li', { class: 'empty' }, t('Nobody of that name.'))]));
    };
    input.addEventListener('input', () => { clearTimeout(timer); timer = setTimeout(look, 250); });
    setTimeout(() => input.focus(), 0);
    return { body: h('div', { class: 'add-someone' }, input, note, list) };
  });
}

export async function calendarView(ctx) {
  const state = fromQuery(ctx.query);
  const note = h('p', { class: 'hint cal-note', hidden: true });
  const ringBox = h('div', { class: 'cal-ring' });
  const panel = h('div', { class: 'cal-panel', 'aria-live': 'polite' });
  const filters = h('div', {});
  // Films and shows, a switch each: one of them or both, never neither.
  const kinds = h('div', { class: 'seg kinds cal-kinds', role: 'group', 'aria-label': t('Movies or shows') });
  // What tells how wide a card is at the least, and the gap between two: see `measure`.
  const probe = h('div', { class: 'cal-probe', 'aria-hidden': 'true' });
  const calendar = h('div', { class: 'calendar' }, ringBox, panel, probe);
  const head = h('div', { class: 'page-head' }, h('h1', {}, t('Release calendar')), kinds);
  const page = h('div', { class: 'page calendar-page' }, head, filters, note, calendar);
  // The filters stand on the title's line, before the films-or-shows switch, where it has room for them.
  shareLine(head, filters, ctx, { before: kinds });
  let counts = [];
  let drawn = 0;

  /**
   * The columns of a wide page (see app.css): as many cards as fit across it, each as wide as fills it evenly, and
   * the ring as wide as a whole number of them, so that the rows under the ring line up with those beside it.
   */
  let measured = 0;
  function measure() {
    const width = calendar.getBoundingClientRect().width;
    const least = probe.getBoundingClientRect().width;
    if (!width || !least || Math.abs(width - measured) < .5) return;
    measured = width;
    const gap = parseFloat(getComputedStyle(probe).marginRight) || 0;
    const rem = parseFloat(getComputedStyle(document.documentElement).fontSize) || 16;
    const columns = Math.max(1, Math.floor((width + gap) / (least + gap)));
    // A shade under an even share, so that a line never comes a hair short of its last card.
    const card = Math.floor(((width + gap) / columns - gap - .05) * 10) / 10;
    const pitch = card + gap;
    // The ring: some 36rem, less on a page where that would leave the lists little room; two columns of cards at
    // the least stay beside it.
    let ring = Math.round((Math.min(36 * rem, width * .46) + gap) / pitch);
    while (ring > 2 && ring * pitch - gap > 40 * rem) ring -= 1;
    ring = Math.max(2, Math.min(columns - 2, ring));
    calendar.style.setProperty('--cal-card', `${card}px`);
    calendar.style.setProperty('--cal-ring', `${(ring * pitch - gap).toFixed(1)}px`);
  }
  const resized = typeof ResizeObserver === 'function' ? new ResizeObserver(measure) : null;
  resized?.observe(calendar);

  function drawKinds() {
    const on = kindsOf(state);
    kinds.replaceChildren(...[['movie', t('Movies'), 'film'], ['show', t('Shows'), 'show']].map(([kind, name, glyph]) =>
      h('button', { type: 'button', 'data-kind': kind, 'aria-pressed': String(on.includes(kind)), onclick: () => turn(kind) }, icon(glyph), h('span', {}, name))));
  }

  /** Turns the calendar's films, or its shows, on or off: the same stretch, counted and listed afresh. The last one on stays on. */
  async function turn(kind) {
    const on = kindsOf(state);
    const next = on.includes(kind) ? on.filter((k) => k !== kind) : [...on, kind];
    if (!next.length) return;
    state.kind = next.length > 1 ? 'all' : next[0];
    kept.set('kind', state.kind);
    history.replaceState(null, '', address(state));
    drawKinds();
    kinds.querySelector(`[data-kind="${kind}"]`)?.focus();
    // The genres are the new kinds' own. One chosen already is asked after first: it may be called otherwise among
    // them, or be no genre of theirs. Otherwise they are told while the calendar is counted.
    const told = genres();
    if (state.filters.genre) await told;
    else told.then(settled);
    drawFilters(false);
    await draw();
    showPart();
  }
  drawKinds();

  /** Counts and lists afresh where the genres' answer changed the genre chosen after the calendar was asked for. */
  async function settled(changed) {
    if (!changed) return;
    await draw();
    showPart();
  }

  /**
   * Asks the server which genres the calendar's kinds have, and offers them. A genre chosen before (in the address,
   * or under other kinds) becomes the one of these that stands for it (action, of shows, is action and adventure),
   * or none where these kinds have no such genre. Answers whether the chosen genre changed.
   */
  let toldGenres = 0;
  async function genres() {
    const mine = ++toldGenres;
    const had = state.filters.genre;
    let answer = null;
    try {
      answer = await api.get(`/calendar/genres${api.query({ kind: state.kind === 'movie' ? '' : state.kind, genre: had || '' })}`);
    } catch {
      // A server from before it narrowed the calendar to a genre: none are offered, and none is asked of it.
    }
    if (mine !== toldGenres) return false;
    // Another genre was chosen while the server was asked: it is asked again, about that one.
    if (state.filters.genre !== had) return genres();
    state.genres = answer && Array.isArray(answer.genres) ? answer.genres : [];
    const chosen = had && answer ? answer.chosen ?? null : null;
    const changed = chosen !== had;
    if (changed) {
      state.filters = { ...state.filters, genre: chosen };
      history.replaceState(null, '', address(state));
    }
    drawGenres();
    return changed;
  }

  /** The genre chooser alone, drawn afresh: the rest of the bar, and the words being typed in it, stay as they are. */
  function drawGenres() {
    const bar = filters.firstChild;
    if (!bar) return;
    const fresh = filterBar(state, narrow).querySelector('.cal-genre');
    const old = bar.querySelector('.cal-genre');
    if (old && fresh) old.replaceWith(fresh);
    else if (old) old.remove();
    else if (fresh) bar.querySelector('.cal-country:not(.cal-genre)')?.after(fresh);
  }

  /** Narrows the calendar down, or widens it again: the ring is counted afresh. */
  async function narrow(change) {
    state.filters = { ...state.filters, ...change };
    history.replaceState(null, '', address(state));
    // The bar is drawn again: the keyboard stays on the chooser it was on.
    const on = filters.contains(document.activeElement) ? document.activeElement.closest('label') : null;
    const which = on ? (on.classList.contains('cal-genre') ? '.cal-genre' : on.classList.contains('cal-country') ? '.cal-country:not(.cal-genre)' : null) : null;
    drawFilters(change.q !== undefined);
    if (which && change.q === undefined) filters.querySelector(`${which} select`)?.focus();
    await draw();
    showPart();
  }

  function drawFilters(keepTyping) {
    if (keepTyping) {
      // The words being typed keep their place: only the hint below changes.
      const bar = filters.firstChild;
      const hint = filterBar(state, narrow).querySelector('.cal-filter-hint');
      bar?.querySelector('.cal-filter-hint')?.remove();
      if (bar && hint) bar.append(hint);
      return;
    }
    filters.replaceChildren(filterBar(state, narrow));
  }
  drawFilters(false);

  const say = (text) => {
    note.textContent = text || '';
    note.hidden = !text;
  };

  /** Moves the calendar: a new period, or another part of the same one. */
  async function go(period, picked) {
    const changed = !same(period, state.period);
    state.period = period;
    const list = parts(period);
    state.picked = picked && list.some((x) => same(x, picked)) ? picked : firstPick(period, list);
    history.replaceState(null, '', address(state));
    if (changed) await draw();
    else ring();
    showPart();
  }

  /** Asks how many films came out in each part of the period, and draws the ring when the answer comes. */
  async function draw() {
    const mine = ++drawn;
    const list = parts(state.period);
    counts = list.map(() => null);
    ring();
    try {
      const ranges = list.map((p) => { const { from, to } = span(p); return `${from}..${to}`; }).join(',');
      const answer = await api.get(`/calendar/counts${api.query({ ranges, ...asked(state) })}`);
      if (mine !== drawn) return;
      counts = answer.counts;
      say(!answer.tmdb_note ? '' : ofBoth(state) ? t('TMDB could not be asked ({0}): only your library’s films and shows are counted.', tServer(answer.tmdb_note))
        : ofShows(state) ? t('TMDB could not be asked ({0}): only your library’s shows are counted.', tServer(answer.tmdb_note))
          : t('TMDB could not be asked ({0}): only your library’s films are counted.', tServer(answer.tmdb_note)));
    } catch (e) {
      if (mine !== drawn) return;
      say(e.message);
    }
    ring();
  }

  function ring() {
    const p = state.period;
    const list = parts(p);
    const whole = counts.filter(Boolean);
    // The whole period's number of each kind the calendar is of, where TMDB gave one for every part.
    const sums = kindsOf(state).map((kind) => {
      const each = whole.map((c) => tmdbOf(c, kind, state));
      return whole.length && each.every((n) => n != null) ? howMany(each.reduce((a, n) => a + n, 0), kind === 'show', listed(state.filters)) : null;
    });
    const own = whole.reduce((a, c) => a + c.own, 0);
    const out = parent(p);
    const before = shift(p, -1);
    const after = shift(p, 1);
    const button = (glyph, text, onclick, disabled, cls = '') => h('button', { type: 'button', class: cls, 'aria-label': text, title: text, disabled, onclick }, glyph);
    const center = h('div', { class: 'cal-center' },
      h('div', { class: `when${label(p).length > 12 ? ' long' : ''}` }, label(p)),
      // A number to a line: what TMDB knows of each kind, then the library's own.
      h('div', { class: `how-many${sums.filter(Boolean).length > 1 ? ' two' : ''}` }, !whole.length ? t('Counting…')
        : [...sums, tn(own, '{0} in your library', '{0} in your library')].filter(Boolean).map((line) => h('span', {}, line))),
      // Back and forth around zooming out and in.
      h('div', { class: 'moves' },
        button(icon('back'), before ? t('Before: {0}', label(before)) : t('Back'), () => go(before, null), !before),
        button(h('span', { class: 'glyph' }, '−'), out ? t('Zoom out to {0}', label(out)) : t('Zoom out'), () => go(out, p), !out, 'zoom'),
        button(h('span', { class: 'glyph' }, '+'), state.picked && state.picked.level !== 'day' ? t('Zoom in to {0}', label(state.picked)) : t('Zoom in'),
          () => zoomInto(state.picked), !state.picked || state.picked.level === 'day', 'zoom'),
        button(icon('next'), after ? t('After: {0}', label(after)) : t('Forward'), () => go(after, null), !after)));
    const svg = drawRing(list, counts, state.picked, (x) => go(state.period, x), zoomInto, (c) => countWords(c, state));
    ringBox.replaceChildren(svg, center);
  }

  function zoomInto(p) {
    if (!p || p.level === 'day') return;
    go(p, null);
  }

  /** What the picked part holds: its numbers, and for a year, a month, a week or a day its films. */
  let shown = 0;
  async function showPart() {
    const mine = ++shown;
    const p = state.picked;
    if (!p) { panel.replaceChildren(); return; }
    const at = parts(state.period).findIndex((x) => same(x, p));
    const c = counts[at];
    const future = ahead(p);
    const shows = ofShows(state);
    const both = ofBoth(state);
    const exact = listed(state.filters);
    /** How many came out in it, or first aired: "About 40 films came out", "3 shows start". */
    const came = (n, shows) => {
      if (shows) {
        if (exact) return future ? tn(n, '{0} show starts', '{0} shows start', number(n)) : tn(n, '{0} show started', '{0} shows started', number(n));
        return future ? tn(n, 'About {0} show starts', 'About {0} shows start', number(n)) : tn(n, 'About {0} show started', 'About {0} shows started', number(n));
      }
      if (exact) return future ? tn(n, '{0} film comes out', '{0} films come out', number(n)) : tn(n, '{0} film came out', '{0} films came out', number(n));
      return future ? tn(n, 'About {0} film comes out', 'About {0} films come out', number(n)) : tn(n, 'About {0} film came out', 'About {0} films came out', number(n));
    };
    // Of both, a sentence for each: "About 40 films came out. About 12 shows started."
    const cameThen = c ? kindsOf(state).map((kind) => { const n = tmdbOf(c, kind, state); return n == null ? null : came(n, kind === 'show'); }).filter(Boolean) : [];
    const head = h('div', { class: 'cal-head' },
      h('h2', {}, label(p)),
      h('p', { class: 'lede' }, c ? [...cameThen,
        !c.own ? null : cameThen.length ? tn(c.own, '{0} of them is in your library', '{0} of them are in your library', c.own)
          : tn(c.own, '{0} in your library', '{0} in your library', c.own)].filter(Boolean).join('. ') : t('Counting…')));
    if (!lists(p)) {
      panel.replaceChildren(head, h('p', { class: 'hint' }, both ? t('Zoom in to a year, a month, a week or a day to see its films and shows.')
        : shows ? t('Zoom in to a year, a month, a week or a day to see its shows.') : t('Zoom in to a year, a month, a week or a day to see its films.')),
      h('button', { class: 'btn', type: 'button', onclick: () => zoomInto(p) }, icon('plus'), t('Zoom in to {0}', label(p))));
      return;
    }
    panel.replaceChildren(head, h('p', { class: 'loading' }, t('Loading…')));
    const { from, to } = span(p);
    let answer;
    try {
      answer = await api.get(`/calendar/films${api.query({ from, to, ...asked(state) })}`);
    } catch (e) {
      if (mine === shown) panel.replaceChildren(head, h('p', { class: 'hint' }, e.message));
      return;
    }
    if (mine !== shown) return;
    canPin = { movie: answer.can_pin === true, show: answer.can_pin_shows === true };
    // Each of TMDB's says what it is: a show is looked at, pinned, and looked for online, as a show. Listed with
    // films, the shows carry a mark, the library's own among them too.
    for (const f of answer.films) f.kind = f.kind === 'show' || (shows && !f.kind) ? 'show' : 'movie';
    marked = both;
    const owned = new Set(answer.own.map((it) => it.id));
    const others = answer.films.filter((f) => !f.item || !owned.has(f.item));
    /** The lists, in the order chosen: drawn again from the same answer when the order changes. */
    const fill = () => {
      const out = [head];
      if (answer.own.length + others.length > 1) {
        out.push(orderBar(state, (change) => {
          Object.assign(state, change);
          kept.set('sort', state.sort);
          kept.set('order', state.order);
          fill();
          // The pill pressed was drawn again: the keyboard stays on it.
          panel.querySelector('.cal-sort [aria-pressed="true"]')?.focus();
        }));
      }
      if (answer.own.length) {
        out.push(h('section', { class: 'section flush' }, h('h3', {}, t('In your library'), h('span', { class: 'count' }, String(answer.own.length))),
          h('div', { class: 'grid' }, inOrder(answer.own, state.sort, state.order, true).map((it) => posterCard(it, { score: it.rating, kindMark: both })))));
      }
      if (others.length) {
        out.push(h('section', { class: 'section flush' },
          h('h3', {}, shows ? (future ? t('Starting then') : t('Started then')) : future ? t('Coming out then') : t('Out then'),
            h('span', { class: 'count' }, answer.count && answer.count > others.length
            ? (listed(state.filters) ? t('the {0} best known of {1}', others.length, number(answer.count)) : t('the {0} best known of about {1}', others.length, number(answer.count)))
            : String(others.length))),
          h('div', { class: 'grid' }, inOrder(others, state.sort, state.order).map((f) => filmCard(f)))));
      }
      if (!answer.own.length && !others.length) {
        if (answer.tmdb_note) {
          out.push(h('p', { class: 'hint' }, both ? t('TMDB could not be asked ({0}), and none of your films or shows came out then.', tServer(answer.tmdb_note))
            : shows ? t('TMDB could not be asked ({0}), and none of your shows started then.', tServer(answer.tmdb_note))
              : t('TMDB could not be asked ({0}), and none of your films came out then.', tServer(answer.tmdb_note))));
        } else if (!answer.count) {
          out.push(h('p', { class: 'hint' }, [shows ? null : t('No films came out then.'), shows || both ? t('No shows started then.') : null].filter(Boolean).join(' ')));
        }
      }
      panel.replaceChildren(...out);
      // A film the provider's library has opens there; a show likewise, looked for among its shows.
      for (const kind of kindsOf(state)) markOnline(others.filter((f) => f.kind === kind), panel, kind === 'show');
    };
    fill();
  }

  ctx.cleanup(() => { drawn += 1; shown += 1; toldGenres += 1; resized?.disconnect(); letGo(); });
  // The genres to choose from. With one in the address they come first: it is what the calendar is asked for.
  const told = genres();
  if (state.filters.genre) await told;
  else told.then(settled);
  await draw();
  showPart();
  return page;
}

// ───────────────────────────── films online ─────────────────────────────

/** What the provider's library was found to have, by what it is and TMDB's id: the number its page opens by, or 0 for none. */
const onlineOf = new Map();
/** A film's or a show's name there: TMDB counts its films and its shows apart. */
const onlineKey = (kind, tmdb) => `${kind === 'show' ? 'show' : 'movie'}:${tmdb}`;

/**
 * Asks which of these films the provider's library has, a few at a time as the server looks them up, and turns
 * the card of each one it has into a way there.
 */
async function markOnline(films, root, shows = false) {
  if (!online.set || !online.watchable) return;
  const kind = shows ? 'show' : 'movie';
  const paint = () => {
    for (const card of root.querySelectorAll('.card.ghost[data-tmdb]')) {
      const there = onlineOf.get(onlineKey(card.dataset.kind, card.dataset.tmdb));
      if (there) card.replaceWith(onlineCard(card, there));
    }
  };
  paint();
  let ask = films.filter((f) => !f.item && !onlineOf.has(onlineKey(kind, f.tmdb)));
  for (let round = 0; ask.length && round < 12 && root.isConnected; round++) {
    let res;
    try {
      res = await api.post('/portal/match', {
        films: ask.map((f) => ({ tmdb: f.tmdb, title: f.title, original_title: f.original_title || undefined, year: f.date ? Number(f.date.slice(0, 4)) : undefined })),
        kind: shows ? 'show' : undefined,
      });
    } catch {
      return;
    }
    const waiting = new Set(res.pending || []);
    for (const f of ask) if (!waiting.has(f.tmdb) && !res.error) onlineOf.set(onlineKey(kind, f.tmdb), res.found[f.tmdb] || 0);
    paint();
    if (res.error) return;
    ask = ask.filter((f) => waiting.has(f.tmdb));
  }
}

/** A film's card that opens it in the provider's library: as it was, with a mark that says so. */
function onlineCard(card, there) {
  card.querySelector('.pin-film')?.remove();
  const link = h('a', { class: 'card online', href: `#/online/item/${there}`, title: card.title }, ...card.childNodes);
  link.querySelector('.art').append(h('span', { class: 'online-mark' }, icon('play'), t('Online')));
  return link;
}

/** Whether the films last listed may be pinned, and the shows: anyone who may watch may, where the server may fetch. */
let canPin = { movie: false, show: false };
/** Whether the list last drawn is of films and shows together: each show then carries a mark. */
let marked = false;

// ───────────────────────────── resting on a title ─────────────────────────────

/** How long the pointer, or the keyboard, rests on a title before its trailer is asked for. */
const REST = 700;
/** The title rested on last: whether its trailer was asked for, and whether its window was opened since. */
let rested = null;

/** Lets go of the title rested on: a trailer asked for it that still waits for its turn is not pulled. */
function letGo() {
  if (!rested) return;
  clearTimeout(rested.timer);
  const { f, asked, opened } = rested;
  rested = null;
  if (asked && !opened) api.del(`/calendar/films/${f.tmdb}/trailer${f.kind === 'show' ? '?kind=show' : ''}`).catch(() => {});
}

/**
 * A trailer takes the server a few seconds to bring down. The one of the title the pointer rests on is asked for
 * before its window is opened, so that it is there, or nearly, when it is. A finger has nowhere to rest: on a
 * touch screen the trailer is asked for when the window opens, as before.
 */
function restsOn(card, f) {
  const begin = () => {
    if (rested && rested.f === f) return;
    letGo();
    const mine = (rested = { f, asked: false, opened: false, timer: 0 });
    mine.timer = setTimeout(() => {
      if (rested !== mine || !card.isConnected) return;
      mine.asked = true;
      api.get(`/calendar/films/${f.tmdb}${f.kind === 'show' ? '?kind=show' : ''}`).catch(() => {});
    }, REST);
  };
  const end = () => { if (rested && rested.f === f && !rested.opened) letGo(); };
  card.addEventListener('pointerenter', (e) => { if (e.pointerType !== 'touch') begin(); });
  card.addEventListener('pointerleave', end);
  card.addEventListener('focus', begin);
  card.addEventListener('blur', end);
}

/** A film TMDB knows: its poster, how it is rated, the day it comes out; one the library has opens its page. */
function filmCard(f) {
  const today = todayIso();
  const upcoming = f.date && f.date > today;
  const when = f.date ? dates({ day: 'numeric', month: 'short', year: 'numeric' }).format(parse(f.date)) : null;
  // A film pinned already: greyed, saying that only its trailers and extras are here, as in the list of films.
  const pinned = f.item && f.pinned;
  const art = h('div', { class: 'art' },
    f.poster ? h('img', { src: f.poster, alt: '', loading: 'lazy', decoding: 'async' }) : h('div', { class: 'blank' }, f.title),
    f.rating && (pinned || !upcoming) ? h('span', { class: 'score', title: f.votes ? tn(f.votes, '{0} vote on TMDB', '{0} votes on TMDB') : t('Score') }, icon('star'), f.rating.toFixed(1)) : null,
    marked && f.kind === 'show' ? kindMark() : null,
    pinned ? wantedBadge({ release_date: f.date, kind: f.kind })
      : upcoming ? h('span', { class: 'badge' }, !when ? t('Still to come') : f.kind === 'show' ? t('Starts {0}', when) : t('Comes out {0}', when)) : null);
  const body = [art, h('div', { class: 'title' }, f.title), h('div', { class: 'sub' }, [when, f.original_title && f.original_title !== f.title ? f.original_title : null].filter(Boolean).join(' · '))];
  if (f.item) return h('a', { class: `card${pinned ? ' wanted' : ''}`, href: `#/item/${f.item}`, title: f.overview || f.title }, ...body);
  const there = onlineOf.get(onlineKey(f.kind, f.tmdb));
  // A film the library does not have: a press looks at it (what TMDB tells of it, its trailer, and Pin).
  const ghost = h('div', {
    class: `card ghost${upcoming ? ' upcoming' : ''}`, title: f.overview || f.title, 'data-tmdb': String(f.tmdb), 'data-kind': f.kind === 'show' ? 'show' : 'movie',
    tabindex: '0', role: 'button', 'aria-haspopup': 'dialog',
  }, ...body);
  // A film to pin at one press, or a show, unless the provider's library has it: that one opens Online, where it can be saved for real.
  if (canPin[f.kind]) ghost.prepend(pinButton(f));
  if (there) return onlineCard(ghost, there);
  const look = () => {
    // Its trailer, asked for while the pointer rested on it, is the window's from here on.
    if (rested && rested.f === f) rested.opened = true;
    lookAt(f, (item, pinned) => {
      // Pinned from the window: its card is the pinned film's from here on (or the library's own, where it had the film).
      Object.assign(f, { item, pinned });
      ghost.replaceWith(filmCard(f));
    });
  };
  // Whoever may pin has trailers pulled: for them, resting on a title brings its trailer sooner.
  if (canPin.movie || canPin.show) restsOn(ghost, f);
  ghost.addEventListener('click', look);
  ghost.addEventListener('keydown', (e) => {
    if ((e.key === 'Enter' || e.key === ' ') && e.target === ghost) {
      e.preventDefault();
      look();
    }
  });
  return ghost;
}

/**
 * A look at a film the library does not have, in a window over the calendar: what TMDB tells of it (its story, the
 * day it comes out, its length, score and rating, its director and the first of its cast) and its trailer, which the
 * server starts pulling the moment the window opens and which plays here once it is down; and Pin, which keeps the
 * film among yours with that trailer. `f` is the film as the calendar lists it: shown at once, and filled in when the
 * server has asked TMDB. `onPinned(item, pinned)` runs when the film was pinned from here; `pinned` is false where
 * the library turned out to have the film itself. A show is looked at the same way, by what TMDB tells of a show
 * (the day it first aired, an episode's length, its seasons, who created it and who shows it), and pinned among the shows.
 */
function lookAt(f, onPinned) {
  const shows = f.kind === 'show';
  // The server is told which: TMDB counts its films and its shows apart.
  const which = shows ? '?kind=show' : '';
  let info = null;      // what the server tells of the film, once it has
  let item = null;      // its title in the library, once it is pinned (or where the library has it after all)
  let failed = null;    // why the server could not tell of it
  let timer = 0;
  let closed = false;
  const stage = h('div', { class: 'look-stage', hidden: true });
  const picture = h('img', { alt: '' });
  const said = h('span', {});
  const bar = h('i', {});
  const waiting = [h('div', { class: 'look-status' }, h('span', { class: 'status busy' }, h('span', { class: 'dot' }), said)), h('div', { class: 'bar' }, bar)];
  const note = h('p', { class: 'look-note', hidden: true });
  const about = h('div', { class: 'look-about' });
  const left = h('span', { class: 'left look-pinned', hidden: true });
  const pin = h('button', { class: 'btn primary', type: 'button', hidden: true }, icon('pushpin'), t('Pin'));
  const page = h('button', { class: 'btn primary', type: 'button', hidden: true }, t('Open its page'));
  // The trailer on a television, once it is down.
  const onTv = h('span', { class: 'look-tv' });
  const coming = () => Boolean(info && info.trailer && ['queued', 'running'].includes(info.trailer.state));

  const draw = () => {
    const d = info || f;
    const tr = (info && info.trailer) || { state: 'none' };
    // The trailer once it is down; until then the film's backdrop (or its poster), with how far the trailer is.
    const back = info ? info.backdrop || info.poster : null;
    if (tr.state === 'ready' && tr.url) {
      if (!stage.querySelector('video')) {
        const video = h('video', { src: tr.url, controls: true, playsinline: true, preload: 'metadata', poster: info.backdrop || false, 'aria-label': tr.name || t('Trailer') });
        stage.replaceChildren(video);
        onTv.replaceChildren(clipOnTelevision(tr.url, () => video.pause()));
      }
      stage.classList.remove('waiting');
      stage.hidden = false;
    } else if (!stage.querySelector('video')) {
      const busy = coming() && !item;
      if (back && picture.getAttribute('src') !== back) picture.src = back;
      said.textContent = tr.state === 'running' && tr.percent >= 1 ? t('Getting the trailer: {0}%', Math.round(tr.percent)) : t('Getting the trailer…');
      bar.style.width = `${tr.state === 'running' ? Math.min(100, tr.percent) : 0}%`;
      stage.replaceChildren(...[back ? picture : null, ...(busy ? waiting : [])].filter(Boolean));
      stage.classList.toggle('waiting', busy);
      stage.hidden = !back && !busy;
    }
    const why = failed ? tServer(failed)
      : item && coming() ? t('Its trailer will be on its page as soon as it is down.')
        : tr.state === 'failed' ? t('The trailer could not be fetched: {0}', tServer(tr.why || ''))
          : tr.state === 'none' && tr.why ? tServer(tr.why)
            : info && tr.state === 'none' && shows && tr.listed === false && !info.item ? t('TMDB lists no trailer of this show yet.')
              : info && tr.state === 'none' && info.can_pin && !info.item ? t('TMDB lists no trailer of this film yet.') : '';
    note.textContent = why;
    note.hidden = !why;

    const when = d.date ? dates({ day: 'numeric', month: 'short', year: 'numeric' }).format(parse(d.date)) : null;
    const future = d.date && d.date > todayIso();
    const length = d.runtime ? fmt.duration(d.runtime * 60) : null;
    const score = d.rating ? d.rating.toFixed(1) : null;
    const pairs = (shows
      ? [[future ? t('Starts') : t('Started'), when], [t('Episode length'), length], [t('Seasons'), d.seasons ? String(d.seasons) : null], [t('Rated'), d.certification],
        [t('Score'), score], [t('Creator'), (d.creators || []).join(', ')], [t('Shown on'), (d.networks || []).join(', ')]]
      : [[future ? t('Comes out') : t('Out'), when], [t('Length'), length], [t('Rated'), d.certification],
        [t('Score'), score], [t('Director'), (d.directors || []).join(', ')]]).filter(([, v]) => v);
    about.replaceChildren(...[
      d.original_title && d.original_title !== d.title ? h('p', { class: 'look-original' }, d.original_title) : null,
      d.tagline ? h('p', { class: 'tagline' }, d.tagline) : null,
      pairs.length ? h('dl', { class: 'facts' }, pairs.map(([k, v]) => h('div', {}, h('dt', {}, k), h('dd', {}, v)))) : null,
      d.overview ? h('p', { class: 'overview' }, d.overview) : null,
      d.genres && d.genres.length ? h('div', { class: 'chips' }, d.genres.map((g) => h('span', { class: 'chip' }, g))) : null,
      d.cast && d.cast.length ? h('div', { class: 'look-cast' }, d.cast.map((p) => h('div', { class: 'person' },
        h('div', { class: 'face' }, p.picture ? h('img', { src: p.picture, alt: '', loading: 'lazy' }) : (p.name[0] || '')),
        h('div', { class: 'name' }, p.name), p.character ? h('div', { class: 'role' }, p.character) : null))) : null,
    ].filter(Boolean));

    const theirs = item || (info && info.item) || null;
    left.hidden = !item;
    page.hidden = !theirs;
    pin.hidden = Boolean(theirs) || !(info ? (shows ? info.can_pin_shows : info.can_pin) : canPin[f.kind]);
  };

  const ask = async () => {
    try {
      info = await api.get(`/calendar/films/${f.tmdb}${which}`);
      failed = null;
    } catch (e) {
      // What the calendar knew of it stays; it can still be pinned.
      if (!info) failed = e.message;
    }
    if (closed) return;
    draw();
    if (coming() && !item) timer = setTimeout(ask, 1200);
  };

  return dialog(f.title, (close) => {
    pin.addEventListener('click', () => run(pin, async () => {
      const d = info || f;
      const res = await api.post('/calendar/wanted', { tmdb: f.tmdb, title: d.title || f.title, date: d.date || f.date, kind: shows ? 'show' : undefined });
      item = res.item;
      clearTimeout(timer);
      // A film the library had all along under another name is that film: nothing was pinned.
      const made = res.created !== false;
      left.replaceChildren(icon('pushpin'), shows ? (made ? t('Pinned: it is among your shows now') : t('Your library has this show already'))
        : made ? t('Pinned: it is among your films now') : t('Your library has this film already'));
      draw();
      onPinned(item, made);
      page.focus();
    }));
    page.addEventListener('click', () => {
      const to = item || (info && info.item);
      close();
      location.hash = `#/item/${to}`;
    });
    draw();
    ask();
    return {
      body: h('div', { class: 'look' }, stage, note, about),
      footer: [left, onTv, h('button', { class: 'btn', type: 'button', onclick: () => close() }, t('Close')), pin, page],
      onClose: () => {
        closed = true;
        clearTimeout(timer);
        const video = stage.querySelector('video');
        if (video) video.pause();
        // Nobody looks any more: a trailer that still waits for its turn is not pulled. A pinned film's comes all the same.
        if (!item && coming()) api.del(`/calendar/films/${f.tmdb}/trailer${which}`).catch(() => {});
      },
    };
  });
}

/**
 * A film the library does not have, pinned at one press: its page opens, with TMDB's details, artwork and cast, and
 * its trailers, extras and theme music on their way. In the list of films it stands greyed, saying so. A show
 * likewise, among the shows.
 */
function pinButton(f) {
  const label = (text) => [icon('pushpin'), h('span', {}, text)];
  const show = f.kind === 'show';
  const button = h('button', {
    class: 'pin-film', type: 'button',
    title: show ? t('Pin it: its details, trailers and extras join your shows') : t('Pin it: its details, trailers and extras join your films'),
    'aria-label': show ? t('Pin “{0}”: its details, trailers and extras join your shows', f.title)
      : t('Pin “{0}”: its details, trailers and extras join your films', f.title),
    onclick: async (e) => {
      e.preventDefault();
      e.stopPropagation();
      button.disabled = true;
      button.replaceChildren(...label(t('Pinning…')));
      try {
        const pinned = await api.post('/calendar/wanted', { tmdb: f.tmdb, title: f.title, date: f.date, kind: show ? 'show' : undefined });
        location.hash = `#/item/${pinned.item}`;
      } catch (err) {
        toast(err.message, 'error');
        button.disabled = false;
        button.replaceChildren(...label(t('Pin')));
      }
    },
  }, ...label(t('Pin')));
  return button;
}
