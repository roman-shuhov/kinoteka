// Kinoteka's web client with no server behind it: the demo on kinotk.com.
//
// The client is the real one, unchanged. This script loads before it and answers its calls to /api/v1 in the browser,
// from answers the real server gave about the demo library (data.json, made by record.py). Lists, searches and the
// home screen are worked out here the way the server works them out; what a visitor watches, marks or hides is kept
// in this browser. Anything that would change the server says that the demo does not.
(() => {
  'use strict';
  const realFetch = window.fetch.bind(window);
  const API = '/api/v1';
  const STORE = 'kinoteka-demo-v1';
  const NOT_HERE = 'This is the demo, so it cannot change that. On your own server it would.';

  let D = null;          // data.json
  let byId = new Map();  // item summaries by id
  // Times in the answers are moved up to now, as if the library had been watched lately.
  const TIMES = new Set(['added_at', 'updated_at', 'last_seen', 'created_at', 'at', 'scanned_at', 'outside_seen', 'started_at', 'finished_at', 'checked_at']);
  function moveTimes(value, by) {
    if (Array.isArray(value)) { value.forEach((v) => moveTimes(v, by)); return; }
    if (!value || typeof value !== 'object') return;
    for (const [k, v] of Object.entries(value)) {
      if (TIMES.has(k) && typeof v === 'number' && v > 1e9) value[k] = v + by;
      else moveTimes(v, by);
    }
  }
  const ready = realFetch('/demo/data.json').then((r) => r.json()).then((data) => {
    moveTimes(data, Math.floor(Date.now() / 1000) - 3600 - data.recorded_at);
    D = data;
    byId = new Map(D.summaries.map((s) => [s.id, s]));
  });

  // ── what this visitor did ──
  let local = { states: {}, hidden: {}, tv: null };
  try { local = { ...local, ...JSON.parse(localStorage.getItem(STORE) || '{}') }; } catch { /* storage unavailable */ }
  const save = () => { try { localStorage.setItem(STORE, JSON.stringify(local)); } catch { /* storage unavailable */ } };
  const now = () => Math.floor(Date.now() / 1000);

  const clone = (v) => (v === undefined ? v : JSON.parse(JSON.stringify(v)));
  const hiddenNow = (id) => !!local.hidden[id];

  function stateOf(summary) {
    const mine = local.states[summary.id];
    return mine ? { ...(summary.state || {}), ...mine } : summary.state || null;
  }

  /** Every item summary in an answer carries this visitor's state; shows and seasons count their unwatched episodes. */
  function freshen(value) {
    if (Array.isArray(value)) return value.map(freshen);
    if (!value || typeof value !== 'object') return value;
    const out = {};
    for (const [k, v] of Object.entries(value)) out[k] = freshen(v);
    if (typeof out.id === 'number' && typeof out.kind === 'string' && 'state' in out && byId.has(out.id)) {
      out.state = stateOf(out);
      if (out.kind === 'show' || out.kind === 'season') {
        const eps = D.summaries.filter((e) => e.kind === 'episode' && (out.kind === 'show' ? e.root_id === out.id : e.parent_id === out.id));
        out.unplayed = eps.filter((e) => !(stateOf(e) || {}).played).length;
      }
      if (hiddenNow(out.id)) out.hidden = true;
    }
    return out;
  }

  // ── searching, as src/search.rs does it ──
  const fold = (s) => (s || '').normalize('NFD').replace(/[̀-ͯ]/g, '').toLowerCase().replace(/ё/g, 'е').replace(/\s+/g, ' ').trim();
  const FIELDS = {
    director: ['director', 'directors', 'directed', 'dir', 'режиссер', 'режиссеры', 'реж'],
    actor: ['actor', 'actors', 'actress', 'cast', 'star', 'stars', 'актер', 'актеры', 'актриса', 'роль'],
    writer: ['writer', 'writers', 'written', 'сценарист', 'сценаристы', 'сценарий'],
    person: ['person', 'people', 'кто'],
    genre: ['genre', 'genres', 'жанр', 'жанры'],
    studio: ['studio', 'studios', 'company', 'network', 'студия', 'компания', 'канал'],
    year: ['year', 'years', 'decade', 'год', 'годы'],
    collection: ['collection', 'series', 'set', 'franchise', 'коллекция', 'серия', 'цикл', 'франшиза'],
    rating: ['rating', 'rated', 'score', 'рейтинг', 'оценка'],
    title: ['title', 'name', 'название'],
    is: ['is', 'status', 'статус'],
  };
  const fieldNamed = (name) => {
    const n = fold(name.replace(/^@/, ''));
    return Object.keys(FIELDS).find((f) => FIELDS[f].includes(n)) || null;
  };
  const QUOTES = /["«»“”„]/;

  function pieces(text) {
    const out = [];
    let piece = '', quotedAt = null, quoting = false;
    for (const c of text) {
      if (QUOTES.test(c)) { quoting = !quoting; if (quotedAt === null) quotedAt = piece.length; }
      else if (/\s/.test(c) && !quoting) { if (piece || quotedAt !== null) out.push([piece, quotedAt]); piece = ''; quotedAt = null; }
      else piece += c;
    }
    if (piece || quotedAt !== null) out.push([piece, quotedAt]);
    return out;
  }

  function parse(text) {
    const out = { words: [], fields: [] };
    let waiting = null;
    for (const [piece, quotedAt] of pieces(text)) {
      const colon = piece.indexOf(':');
      let named = null;
      if (colon >= 0 && (quotedAt === null || colon < quotedAt)) {
        const f = fieldNamed(piece.slice(0, colon));
        if (f) named = [f, piece.slice(colon + 1)];
      } else if (piece.startsWith('@') && quotedAt === null) {
        const f = fieldNamed(piece);
        if (f) named = [f, ''];
      }
      if (named) {
        const value = fold(named[1]);
        if (!value) waiting = named[0];
        else { out.fields.push([named[0], value]); waiting = null; }
        continue;
      }
      const value = fold(quotedAt === null && piece.startsWith('@') ? piece.slice(1) : piece);
      if (!value) continue;
      if (waiting) { out.fields.push([waiting, value]); waiting = null; }
      else if (quotedAt !== null) out.words.push(value);
      else out.words.push(...value.split(' '));
    }
    return out;
  }

  function years(value) {
    const v = value.replace(/\s/g, '');
    const num = (s) => (/^\d{4}$/.test(s) ? Number(s) : null);
    if (num(v) !== null) return [num(v), num(v)];
    for (const sep of ['..', '-', '–', '—']) {
      const i = v.indexOf(sep);
      if (i > 0) { const a = num(v.slice(0, i)), b = num(v.slice(i + sep.length)); if (a !== null && b !== null) return [Math.min(a, b), Math.max(a, b)]; }
    }
    let m;
    if ((m = v.match(/^(>=|≥|>)(\d{4})$/))) return [Number(m[2]) + (m[1] === '>' ? 1 : 0), null];
    if ((m = v.match(/^(\d{4})\+$/))) return [Number(m[1]), null];
    if ((m = v.match(/^(<=|≤|<)(\d{4})$/))) return [null, Number(m[2]) - (m[1] === '<' ? 1 : 0)];
    if ((m = v.match(/^(\d{2}|\d{4})('?s|-?е|e|-?x|-?х|-?ые|-?ых)$/))) {
      let start = Number(m[1]);
      if (m[1].length === 2) start = 2000 + start <= new Date().getFullYear() ? 2000 + start : 1900 + start;
      start -= start % 10;
      return [start, start + 9];
    }
    return null;
  }

  function ratings(value) {
    const v = value.replace(/\s/g, '').replace(',', '.');
    const num = (s) => { const n = Number(s); return s !== '' && n >= 0 && n <= 10 ? n : null; };
    let m;
    if ((m = v.match(/^(<=|≤|<)(.+)$/))) { const n = num(m[2]); return n === null ? null : [null, n]; }
    const rest = v.replace(/^(>=|≥|>)/, '').replace(/\+$/, '');
    const n = num(rest);
    return n === null ? null : [n, null];
  }

  function stateWord(value) {
    const v = value.replace(/[ \-_]/g, '');
    if (['unwatched', 'unplayed', 'new', 'unseen', 'notwatched', 'непросмотрено', 'непросмотренные', 'непросмотренный', 'несмотрел', 'новое', 'новые'].includes(v)) return 'unwatched';
    if (['watched', 'played', 'seen', 'просмотрено', 'просмотренные', 'просмотренный', 'смотрел'].includes(v)) return 'watched';
    if (['started', 'inprogress', 'progress', 'resume', 'начато', 'начатые', 'начатый', 'недосмотрено'].includes(v)) return 'started';
    return null;
  }

  const ix = (id) => D.index[String(id)] || { people: [], genres: [], collections: [], search: '', overview: '', tagline: '', studio: '' };
  const collectionNames = (id) => ix(id).collections.map((c) => fold(D.collection_names[c] || ''));

  function matches(s, search) {
    const x = ix(s.id);
    const st = stateOf(s) || {};
    for (const w of search.words) {
      const hit = fold(x.search).includes(w) || fold(x.overview).includes(w) || fold(x.tagline).includes(w)
        || x.people.some((p) => fold(p.name).includes(w)) || x.genres.some((g) => fold(g).includes(w))
        || collectionNames(s.id).some((c) => c.includes(w)) || fold(x.studio).includes(w)
        || (/^\d{4}$/.test(w) && s.year === Number(w));
      if (!hit) return false;
    }
    for (const [field, value] of search.fields) {
      let ok;
      switch (field) {
        case 'director': case 'actor': case 'writer':
          ok = x.people.some((p) => p.role === field && fold(p.name).includes(value)); break;
        case 'person': ok = x.people.some((p) => fold(p.name).includes(value)); break;
        case 'genre': ok = x.genres.some((g) => fold(g).includes(value)); break;
        case 'studio': ok = fold(x.studio).includes(value); break;
        case 'collection': ok = collectionNames(s.id).some((c) => c.includes(value)); break;
        case 'title': ok = fold(x.search).includes(value); break;
        case 'year': { const y = years(value); ok = !!y && s.year != null && (y[0] === null || s.year >= y[0]) && (y[1] === null || s.year <= y[1]); break; }
        case 'rating': { const r = ratings(value); ok = !!r && s.rating != null && (r[0] === null || s.rating >= r[0]) && (r[1] === null || s.rating < r[1]); break; }
        case 'is': {
          const w = stateWord(value);
          ok = w === 'unwatched' ? !st.played : w === 'watched' ? !!st.played : w === 'started' ? !st.played && (st.position || 0) > 20 : false;
          break;
        }
        default: ok = false;
      }
      if (!ok) return false;
    }
    return true;
  }

  // ── lists, as model.rs makes them ──
  function shown(s) {
    if (hiddenNow(s.id)) return false;
    if (s.root_id && hiddenNow(s.root_id)) return false;
    if (s.parent_id && hiddenNow(s.parent_id)) return false;
    return true;
  }

  function seriesFirst() {
    // The film a series of films is listed by: the first of its series' page.
    const first = new Map();
    for (const [path, page] of Object.entries(D.answers)) {
      if (!/^\/collections\/\d+$/.test(path) || page.kind !== 'series') continue;
      const films = (page.items || []).filter((i) => i.kind === 'movie');
      if (films.length) first.set(page.id, films[0].id);
    }
    return first;
  }

  function query(params) {
    const kinds = (params.get('kind') || '').split(',').map((k) => k.trim()).filter(Boolean);
    const num = (k) => (params.has(k) && params.get(k) !== '' ? Number(params.get(k)) : null);
    const library = num('library'), parent = num('parent'), root = num('root'), collection = num('collection'), person = num('person'), year = num('year');
    const genre = params.get('genre') || '';
    const q = (params.get('q') || '').trim();
    const unplayed = params.get('unplayed');
    const hiddenOnly = params.get('hidden') === 'true';
    let list = D.summaries.filter((s) => {
      if (library !== null && s.library_id !== library) return false;
      if (kinds.length && !kinds.includes(s.kind)) return false;
      if (parent !== null && s.parent_id !== parent) return false;
      if (root !== null && s.root_id !== root) return false;
      if (collection !== null && !ix(s.id).collections.includes(collection)) return false;
      if (person !== null && !ix(s.id).people.some((p) => p.id === person)) return false;
      if (genre && !ix(s.id).genres.includes(genre)) return false;
      if (year !== null && s.year !== year) return false;
      if (hiddenOnly ? !hiddenNow(s.id) : !shown(s)) return false;
      const st = stateOf(s) || {};
      if (unplayed === 'true' && st.played) return false;
      if (unplayed === 'false' && !st.played) return false;
      return true;
    });
    if (q) { const search = parse(q); list = list.filter((s) => matches(s, search)); }
    const narrowed = parent !== null || root !== null || collection !== null || person !== null || year !== null || unplayed !== null || !!genre || !!q;
    const grouped = params.get('group') === 'series' && !narrowed;
    let newest = new Map();
    if (grouped) {
      const first = seriesFirst();
      const keep = new Set(first.values());
      for (const s of list) {
        if (s.kind !== 'movie' || !s.series) continue;
        const sid = s.series.id;
        newest.set(sid, Math.max(newest.get(sid) || 0, s.added_at || 0));
      }
      list = list.filter((s) => !(s.kind === 'movie' && s.series && first.has(s.series.id) && !keep.has(s.id)));
    }
    const desc = params.get('order') === 'desc';
    const dir = desc ? -1 : 1;
    const order = (s) => ix(s.id).order;
    const nullsLast = (a, b) => (a == null) - (b == null);
    const sort = params.get('sort') || 'title';
    const cmp = {
      added: (a, b) => dir * (((grouped && a.series ? newest.get(a.series.id) : a.added_at) || 0) - ((grouped && b.series ? newest.get(b.series.id) : b.added_at) || 0)) || dir * (a.id - b.id),
      year: (a, b) => nullsLast(a.year, b.year) || dir * ((a.year || 0) - (b.year || 0)) || order(a) - order(b),
      rating: (a, b) => nullsLast(a.rating, b.rating) || dir * ((a.rating || 0) - (b.rating || 0)) || order(a) - order(b),
      index: (a, b) => dir * ((a.season || 0) - (b.season || 0)) || dir * ((a.index || 0) - (b.index || 0)) || order(a) - order(b),
      played: (a, b) => { const x = (stateOf(a) || {}).updated_at, y = (stateOf(b) || {}).updated_at; return nullsLast(x, y) || dir * ((x || 0) - (y || 0)); },
      duration: (a, b) => nullsLast(a.duration, b.duration) || dir * ((a.duration || 0) - (b.duration || 0)),
      title: (a, b) => dir * (order(a) - order(b)) || (a.year || 0) - (b.year || 0),
    }[sort];
    if (sort === 'random') list = list.map((s) => [Math.random(), s]).sort((a, b) => a[0] - b[0]).map((p) => p[1]);
    else list.sort(cmp || ((a, b) => dir * (order(a) - order(b))));
    const limit = Math.min(500, Math.max(1, num('limit') || 60));
    const offset = Math.max(0, num('offset') || 0);
    return { items: freshen(clone(list.slice(offset, offset + limit))), total: list.length, offset, limit, grouped };
  }

  // ── the home screen, as api/library.rs makes it ──
  function home() {
    const out = clone(D.answers['/home']);
    const all = D.summaries.filter(shown);
    out.resume = freshen(clone(all.filter((s) => {
      const st = stateOf(s) || {};
      return ['movie', 'episode', 'video'].includes(s.kind) && !st.played && (st.position || 0) > 20;
    }).sort((a, b) => ((stateOf(b) || {}).updated_at || 0) - ((stateOf(a) || {}).updated_at || 0)).slice(0, 20)));
    // The next episode after the one most recently finished, for each show.
    const next = [];
    const shows = new Map();
    for (const e of all.filter((s) => s.kind === 'episode')) {
      const st = stateOf(e) || {};
      if (st.played && (e.season || 0) > 0) {
        const at = st.updated_at || 0;
        const seen = shows.get(e.root_id);
        if (!seen || at > seen.at) shows.set(e.root_id, { at, e });
      }
    }
    for (const { e: w } of shows.values()) {
      const after = all.filter((n) => n.kind === 'episode' && n.root_id === w.root_id && !(stateOf(n) || {}).played
        && ((n.season || 0) > (w.season || 0) || ((n.season || 0) === (w.season || 0) && (n.index || 0) > (w.index || 0))))
        .sort((a, b) => (a.season || 0) - (b.season || 0) || (a.index || 0) - (b.index || 0));
      const n = after[0];
      if (n && ((stateOf(n) || {}).position || 0) <= 20) next.push(n);
    }
    out.next_up = freshen(clone(next.sort((a, b) => a.root_id - b.root_id)));
    out.rows = out.rows.map((row) => ({ ...row, items: freshen(row.items.filter((i) => shown(i))) }));
    return out;
  }

  // ── a collection's page, with this visitor's watching ──
  function collection(id) {
    const page = clone(D.answers[`/collections/${id}`]);
    if (!page) return null;
    page.items = freshen(page.items.filter(shown));
    if (page.parts) page.parts = page.parts.map((p) => ({ ...p, item: p.item ? freshen(p.item) : null }));
    if (page.facts) page.facts.watched = page.items.filter((i) => (i.state || {}).played).length;
    page.next = page.items.find((i) => !(i.state || {}).played && ((i.state || {}).position || 0) > 20)
      || page.items.find((i) => !(i.state || {}).played) || null;
    return page;
  }

  // ── what the search box offers ──
  function suggest(params) {
    const field = params.get('field');
    if (!field) return { fields: D.fields };
    const f = fieldNamed(field);
    if (!f) return [400, { error: `"${field}" is not a field to search by` }];
    const typed = fold(params.get('q') || '');
    const kind = params.get('kind');
    const scope = D.summaries.filter((s) => shown(s) && (kind ? kind.split(',').includes(s.kind) : ['movie', 'show'].includes(s.kind)));
    const term = (value) => (/\s/.test(value) || !value ? `${f}:"${value.replace(/"/g, '')}"` : `${f}:${value}`);
    const counted = (pairs, limit, startsFirst) => {
      const counts = new Map();
      for (const [value, id] of pairs) {
        if (!fold(value).includes(typed)) continue;
        if (!counts.has(value)) counts.set(value, new Set());
        counts.get(value).add(id);
      }
      return [...counts.entries()].map(([value, ids]) => ({ value, count: ids.size }))
        .sort((a, b) => (startsFirst ? (fold(b.value).startsWith(typed) - fold(a.value).startsWith(typed)) : 0) || b.count - a.count || a.value.localeCompare(b.value))
        .slice(0, limit);
    };
    let rows = [];
    if (['director', 'actor', 'writer', 'person'].includes(f)) {
      rows = counted(scope.flatMap((s) => ix(s.id).people.filter((p) => f === 'person' || p.role === f).map((p) => [p.name, s.id])), 12, true);
    } else if (f === 'genre') rows = counted(scope.flatMap((s) => ix(s.id).genres.map((g) => [g, s.id])), 20, false);
    else if (f === 'studio') rows = counted(scope.filter((s) => ix(s.id).studio).map((s) => [ix(s.id).studio, s.id]), 12, true);
    else if (f === 'collection') rows = counted(scope.flatMap((s) => ix(s.id).collections.map((c) => [D.collection_names[c] || '', s.id])), 12, false).filter((r) => r.count >= 2);
    else if (f === 'year') {
      const decades = new Map();
      for (const s of scope) if (s.year && String(s.year - (s.year % 10)).startsWith(typed.slice(0, 3))) decades.set(s.year - (s.year % 10), (decades.get(s.year - (s.year % 10)) || 0) + 1);
      rows = [...decades.entries()].sort((a, b) => b[0] - a[0]).map(([d, n]) => ({ value: `${d}s`, count: n }));
      if (/^\d{4}$/.test(typed)) { const n = scope.filter((s) => s.year === Number(typed)).length; if (n) rows.unshift({ value: typed, count: n }); }
    } else if (f === 'rating') {
      for (const least of [9, 8, 7, 6, 5]) { const n = scope.filter((s) => (s.rating || 0) >= least).length; if (n) rows.push({ value: `${least}+`, count: n }); }
    } else if (f === 'is') {
      const st = (s) => stateOf(s) || {};
      for (const [value, test] of [['unwatched', (s) => !st(s).played], ['started', (s) => !st(s).played && (st(s).position || 0) > 20], ['watched', (s) => !!st(s).played]]) {
        const n = scope.filter(test).length;
        if (n) rows.push({ value, count: n });
      }
    }
    return { field: f, values: rows.map((r) => ({ ...r, term: term(r.value), image: null })) };
  }

  function genres(params) {
    const recorded = D.answers[`/genres${params.toString() ? `?${params}` : ''}`];
    if (recorded) return recorded;
    const library = params.get('library'), kind = params.get('kind');
    const counts = new Map();
    for (const s of D.summaries) {
      if (!shown(s) || (library && s.library_id !== Number(library)) || (kind && s.kind !== kind) || !['movie', 'show'].includes(s.kind)) continue;
      for (const g of ix(s.id).genres) counts.set(g, (counts.get(g) || 0) + 1);
    }
    return { genres: [...counts.entries()].map(([name, count]) => ({ name, count })).sort((a, b) => b[1] - a[1] || a.name.localeCompare(b.name)) };
  }

  // ── watching ──
  function setState(id, change) {
    const s = byId.get(id);
    const was = s ? stateOf(s) || {} : {};
    local.states[id] = { position: was.position || 0, duration: was.duration || (s && s.duration) || 0, played: !!was.played, ...change, updated_at: now() };
    save();
  }

  function progress(id, body) {
    const position = Number(body.position) || 0, duration = Number(body.duration) || 0;
    if (body.event === 'ended' || (duration > 0 && position / duration > 0.92)) setState(id, { position: 0, duration, played: true });
    else setState(id, { position, duration, played: false });
    return { ok: true };
  }

  function played(id, on) {
    const s = byId.get(id);
    const targets = s && (s.kind === 'show' || s.kind === 'season')
      ? D.summaries.filter((e) => e.kind === 'episode' && (s.kind === 'show' ? e.root_id === id : e.parent_id === id)).map((e) => e.id)
      : [id];
    for (const t of targets) setState(t, { played: on, position: 0 });
    return { ok: true };
  }

  function playback(fileId, body) {
    const f = D.files[String(fileId)];
    if (!f) return [404, { error: 'file not found' }];
    const shape = clone(D.answers['playback-shape'] || {});
    return {
      ...shape, method: 'direct', url: f.url, session: null, file_id: fileId, item_id: f.item, duration: f.duration,
      audio: f.audio, audio_selected: f.audio.length ? f.audio[0].ord : null, subtitles: f.subtitles, reasons: [],
      qualities: [], chapters: [], start: Number(body.start) || 0,
    };
  }

  // ── a television in the living room, for the demo ──
  const TV = { id: 'demo-living-room', name: 'Living room TV', model: 'Chromecast with Google TV', address: '192.168.1.40', found: 'network' };
  function tvState() {
    const p = local.tv;
    if (!p) return null;
    const out = { ...p };
    if (p.state === 'playing') out.position = Math.min(p.duration || 1e9, p.position + (Date.now() / 1000 - p.since));
    if (out.duration && out.position >= out.duration) out.state = 'ended';
    return out;
  }
  function televisions() {
    const playing = tvState();
    return { tvs: [{ ...TV, playing: playing && playing.state !== 'stopped' ? { item: playing.item, file: playing.file, title: playing.title, state: playing.state, position: playing.position, duration: playing.duration, error: null, by: null, converted: false } : null }], search_failed: null };
  }
  function castPlay(body) {
    const f = D.files[String(body.file)];
    if (!f) return [404, { error: 'file not found' }];
    const s = byId.get(f.item);
    local.tv = { item: f.item, file: Number(body.file), title: s ? s.title : '', state: 'playing', position: Number(body.start) || 0, duration: f.duration || 0, since: Date.now() / 1000 };
    save();
    const st = tvState();
    return { tv: TV.id, playing: { item: st.item, file: st.file, title: st.title, state: st.state, position: st.position, duration: st.duration, error: null, by: null, converted: false } };
  }
  function castControl(body) {
    const st = tvState();
    if (!st) return { ok: true };
    const action = body.action;
    if (action === 'pause') local.tv = { ...local.tv, state: 'paused', position: st.position };
    else if (action === 'play' || action === 'resume') local.tv = { ...local.tv, state: 'playing', position: st.position, since: Date.now() / 1000 };
    else if (action === 'seek') local.tv = { ...local.tv, position: Number(body.position) || 0, since: Date.now() / 1000 };
    else if (action === 'stop') {
      if (st.item) setState(st.item, { position: st.position, duration: st.duration, played: false });
      local.tv = null;
    }
    save();
    return { ok: true };
  }

  // ── the router ──
  async function answer(method, path, params, body) {
    await ready;
    let m;
    const A = D.answers;
    if (method === 'GET') {
      if (path === '/home') return home();
      if (path === '/items') return query(params);
      if ((m = path.match(/^\/items\/(\d+)$/))) {
        const d = A[`/items/${m[1]}`];
        return d ? freshen(clone(d)) : [404, { error: 'not found' }];
      }
      if ((m = path.match(/^\/people\/(\d+)$/))) { const p = A[path]; return p ? freshen(clone(p)) : [404, { error: 'not found' }]; }
      if ((m = path.match(/^\/collections\/(\d+)$/))) return collection(m[1]) || [404, { error: 'not found' }];
      if (path === '/collections') return clone(A['/collections']);
      if (path === '/search/suggest') return suggest(params);
      if (path === '/genres') return genres(params);
      if (path === '/cast') return televisions();
      if (path === '/pulls') return { jobs: [] };
      if (path === '/fetch/progress') return { running: false, phase: null, done: 0, total: 0 };
      if ((m = path.match(/^\/devices\/(\d+)\/log$/))) {
        const dev = ((A['/devices'] || {}).devices || []).find((d) => d.id === Number(m[1]));
        return { entries: dev ? dev.recent || [] : [] };
      }
      if (A[path] !== undefined) return freshen(clone(A[path]));
      return [403, { error: NOT_HERE }];
    }
    if (method === 'POST' && (m = path.match(/^\/files\/(\d+)\/playback$/))) return playback(Number(m[1]), body || {});
    if (method === 'DELETE' && path.startsWith('/hls/')) return { ok: true };
    if (method === 'POST' && (m = path.match(/^\/items\/(\d+)\/progress$/))) return progress(Number(m[1]), body || {});
    if ((m = path.match(/^\/items\/(\d+)\/played$/))) return played(Number(m[1]), method === 'POST');
    if ((m = path.match(/^\/items\/(\d+)\/hide$/))) { if (method === 'POST') local.hidden[m[1]] = true; else delete local.hidden[m[1]]; save(); return { ok: true }; }
    if (method === 'POST' && path === '/cast/play') return castPlay(body || {});
    if (method === 'POST' && path === '/cast/control') return castControl(body || {});
    return [403, { error: NOT_HERE }];
  }

  function respond(result) {
    const [status, payload] = Array.isArray(result) && typeof result[0] === 'number' ? result : [200, result];
    return new Response(JSON.stringify(payload), { status, headers: { 'Content-Type': 'application/json' } });
  }

  async function bodyOf(input, init) {
    const raw = init && init.body !== undefined ? init.body : input instanceof Request ? await input.clone().text() : undefined;
    if (raw === undefined || raw === null || raw instanceof FormData) return undefined;
    try { return JSON.parse(typeof raw === 'string' ? raw : await new Response(raw).text()); } catch { return undefined; }
  }

  window.fetch = async (input, init) => {
    const url = new URL(input instanceof Request ? input.url : String(input), location.href);
    if (url.origin !== location.origin || !url.pathname.startsWith(API + '/')) return realFetch(input, init);
    const method = ((init && init.method) || (input instanceof Request ? input.method : 'GET')).toUpperCase();
    try {
      return respond(await answer(method, url.pathname.slice(API.length), url.searchParams, await bodyOf(input, init)));
    } catch (e) {
      console.error('demo:', e);
      return respond([500, { error: String(e && e.message || e) }]);
    }
  };
  const beacon = navigator.sendBeacon && navigator.sendBeacon.bind(navigator);
  navigator.sendBeacon = (target, data) => {
    const url = new URL(String(target), location.href);
    if (url.pathname.startsWith(API + '/')) {
      (data instanceof Blob ? data.text() : Promise.resolve(String(data || '')))
        .then((text) => answer('POST', url.pathname.slice(API.length), url.searchParams, JSON.parse(text || '{}')))
        .catch(() => {});
      return true;
    }
    return beacon ? beacon(target, data) : false;
  };

  // ── what tells a visitor this is the demo ──
  function badge() {
    const mark = document.querySelector('.wordmark');
    if (!mark || document.querySelector('.demo-badge')) return;
    const a = document.createElement('a');
    a.className = 'demo-badge';
    a.href = '/';
    a.textContent = 'Demo';
    a.title = 'Back to kinotk.com';
    mark.after(a);
    let seen = false;
    try { seen = localStorage.getItem(STORE + '-hello') === '1'; } catch { /* storage unavailable */ }
    if (!seen) {
      const note = document.createElement('div');
      note.className = 'demo-note';
      note.setAttribute('role', 'status');
      note.innerHTML = '<p><b>This is Kinoteka with a demo library.</b> The films are in the public domain or free to share. Each one plays a short stand-in reel, Big Buck Bunny plays its real first minute, and what you watch is remembered in this browser only.</p>';
      // Once the media host has films, the ones it keeps play in full: the note says so.
      ready.then(() => {
        const real = Object.values(D.files || {}).filter((f) => /^https?:/.test(f.url)).length;
        if (real) note.querySelector('p').innerHTML = `<b>This is Kinoteka with a demo library.</b> The films are in the public domain or free to share. ${real} of them play in full, among them Blender's open films; the others play a short stand-in reel. What you watch is remembered in this browser only.`;
      });
      const ok = document.createElement('button');
      ok.type = 'button';
      ok.textContent = 'Got it';
      ok.addEventListener('click', () => { note.remove(); try { localStorage.setItem(STORE + '-hello', '1'); } catch { /* storage unavailable */ } });
      note.append(ok);
      document.body.append(note);
    }
  }
  if (document.readyState === 'loading') document.addEventListener('DOMContentLoaded', badge); else badge();
})();
