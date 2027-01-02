// The provider's library of films and series (the "Online" tab): its sections, filters and search, a film's page, a
// series with its seasons and episodes, and what was left off. A film plays in the same player as the library's
// own, and everything of it comes through the server: the provider's addresses never reach this page.

import { api } from './api.js';
import { h, icon, fmt, toast, run, infinite, withRemove } from './ui.js';
import { shareLine } from './fit.js';
import { t, tServer } from './i18n.js';
import { playItem, playError } from './player.js';
import { stopMusic } from './music.js';
import { televisionButton } from './castbar.js';

/** How the provider's library stands on this server (`GET /portal`), as it was last asked: what decides its tab. */
export const online = { set: false, watchable: false, at_home: false, offline: false, can_manage: false };

export async function loadOnline() {
  let told = null;
  try { told = await api.get('/portal'); } catch { /* a server without it, or one that refuses: no library here */ }
  for (const key of Object.keys(online)) delete online[key];
  Object.assign(online, { set: false, watchable: false, at_home: false, offline: false, can_manage: false }, told || {});
  return online;
}

/** Why the library cannot be opened from here, if it cannot. */
function unopenable() {
  if (online.offline) return t('This server runs offline, and the online library is on the internet.');
  return '';
}

/** A picture of the library, or the title on an empty card where there is none or it does not come. */
function picture(url, title) {
  if (!url) return h('div', { class: 'blank' }, title);
  const el = h('img', { src: url, alt: '', loading: 'lazy', decoding: 'async' });
  el.addEventListener('error', () => el.replaceWith(h('div', { class: 'blank' }, title)));
  return el;
}

/** How far into it someone got, as a bar: a portal gives lengths in minutes. */
function bar(it) {
  const whole = it.duration ? it.duration * 60 : 0;
  if (it.watched || !whole || !it.position || it.position < 20) return null;
  return h('span', { class: 'progress' }, h('i', { style: { width: `${Math.min(100, (it.position / whole) * 100)}%` } }));
}

const mark = (it) => (it.watched ? h('span', { class: 'mark done', title: t('Watched') }, icon('check')) : null);

/** What a card says under its title. */
function subOf(it) {
  if (it.kind === 'series') return [it.year, t('series')].filter(Boolean).join(' · ');
  if (it.kind === 'folder') return t('folder');
  return [it.year, it.duration ? fmt.duration(it.duration * 60) : ''].filter(Boolean).join(' · ');
}

/** A film's, a series' or a folder's card: a folder opens its list, the others their page. */
function card(it) {
  const href = it.kind === 'folder' ? `#/online${api.query({ list: it.id })}` : `#/online/item/${it.id}`;
  const sub = subOf(it);
  return h('a', { class: `card${it.kind === 'series' ? ' series' : ''}${it.kind === 'folder' ? ' folder' : ''}`, href, title: it.title },
    h('div', { class: 'art' }, it.kind === 'folder' && !it.poster ? h('div', { class: 'blank' }, icon('stack'), h('span', {}, it.title)) : picture(it.poster, it.title),
      bar(it), mark(it), it.age ? h('span', { class: 'age' }, `${it.age}+`) : null),
    h('div', { class: 'title' }, it.title), sub ? h('div', { class: 'sub' }, h('span', {}, sub)) : null);
}

/**
 * Plays a film or an episode. `list` is the episodes it is among, in their order: the player goes on to the next.
 * With `tv`, a television from /cast, it plays there, and the player opens as its remote.
 */
export function playOnline(it, { list = [], series, version, start, onClose, tv } = {}) {
  stopMusic();
  return playItem({ id: it.id }, { start, onClose, tv, portal: { ...it, list, version, series_title: it.series_title || series || '' } }).catch(playError);
}

/**
 * What was left off: films, and of a series its episode watched last. A press plays it on from there; the button in
 * a card's corner takes it out of the row (a series whole), until it is watched again.
 */
function continueRow(items, ctx) {
  if (!items.length) return null;
  const card = (it) => h('a', {
    class: 'card wide', href: `#/online/item/${it.series || it.id}`, title: it.title,
    onclick: (e) => { e.preventDefault(); playOnline(it, { onClose: ctx.refresh }); },
  },
  h('div', { class: 'art' }, picture(it.picture, it.title), h('span', { class: 'play-hint' }, icon('play')), bar(it), mark(it)),
  h('div', { class: 'title' }, it.series_title || it.title), h('div', { class: 'sub' }, it.series_title ? it.title : it.position ? t`from ${fmt.clock(it.position)}` : ''));
  const tile = (it) => withRemove(card(it), it.series_title || it.title, {
    aside: () => api.post(`/portal/item/${it.id}/aside`), back: () => api.del(`/portal/item/${it.id}/aside`), after: ctx.redraw,
  });
  return h('section', { class: 'row' }, h('div', { class: 'row-head' }, h('h2', {}, t('Continue watching'))), h('div', { class: 'scroller' }, items.map(tile)));
}

export async function onlineView(ctx) {
  await loadOnline();
  ctx.tab('online');
  if (!online.set) {
    return h('div', { class: 'empty' }, h('h1', {}, t('No online library here')),
      h('p', {}, online.can_manage
        ? t('A provider’s library of films and series comes as a line that starts with portal::. Paste it in Settings, and its films appear here.')
        : t('Whoever looks after this server has not set up an online library.')),
      online.can_manage ? h('a', { class: 'btn primary', href: '#/settings' }, t('Open Settings')) : null);
  }
  const page = h('div', { class: 'page online' });
  const why = unopenable();
  if (why) {
    page.append(h('div', { class: 'page-head' }, h('h1', {}, t('Online'))), h('p', { class: 'note' }, why));
    return page;
  }
  const q = ctx.query;
  const words = (q.get('q') || '').trim();
  const listId = q.get('list');
  const [root, resume] = await Promise.all([api.get('/portal/root'), words || listId ? null : api.get('/portal/continue').catch(() => ({ items: [] }))]);
  const find = h('input', { type: 'search', class: 'ch-find', placeholder: t('Find a film or a series'), 'aria-label': t('Find a film or a series'), value: words, autocomplete: 'off' });
  const form = h('form', { role: 'search', onsubmit: (e) => { e.preventDefault(); ctx.go(`#/online${api.query({ q: find.value.trim() })}`); } }, find);
  const titleLine = h('div', { class: 'page-head' }, h('h1', {}, root.title || t('Online')), root.search ? form : null);
  page.append(titleLine);
  if (resume) page.append(continueRow(resume.items || [], ctx) || '');

  // The sections, and the filters with their choices: a press lists what they hold.
  const current = listId ? Number(listId) : words ? null : root.sections.length ? root.sections[0].id : null;
  const chips = h('div', { class: 'genre-row', role: 'group', 'aria-label': t('Sections') },
    root.sections.map((s) => h('button', { class: 'chip-btn', type: 'button', 'aria-pressed': String(s.id === current),
      onclick: () => ctx.go(`#/online${api.query({ list: s.id })}`) }, s.title)));
  const filters = root.filters.length ? h('div', { class: 'online-filters' }, root.filters.map((f) => {
    const chosen = f.choices.find((c) => c.id === current);
    const select = h('select', { 'aria-label': f.title, onchange: (e) => { if (e.target.value) ctx.go(`#/online${api.query({ list: e.target.value })}`); } },
      h('option', { value: '' }, f.title), f.choices.map((c) => h('option', { value: String(c.id), selected: chosen === c }, c.title)));
    return h('label', { class: `filter${chosen ? ' on' : ''}` }, select);
  })) : null;
  const bar = h('div', { class: 'online-bar' }, chips, filters);
  page.append(bar);
  // The sections and the filters stand on the title's line, before the search box, where it has room for them.
  shareLine(titleLine, bar, ctx, { before: root.search ? form : null });

  const head = h('h2', { class: 'list-head', hidden: true });
  const grid = h('div', { class: 'grid' });
  const nothing = h('p', { class: 'lede', hidden: true });
  page.append(head, grid, nothing);
  let next = current;
  let first = true;
  const show = (res) => {
    if (first) {
      first = false;
      // A folder, a filter's choice or a search says what it is; a section's chip says it already.
      const isSection = root.sections.some((s) => s.id === current);
      const title = words ? t`Found for “${words}”` : !isSection && res.title ? res.title : '';
      head.textContent = title;
      head.hidden = !title;
      if (!res.items.length) {
        nothing.textContent = words ? t('Nothing matches “{0}”.', words) : t('There is nothing here.');
        nothing.hidden = false;
      }
    }
    grid.append(...res.items.map(card));
  };
  const load = async () => {
    if (next === null) return false;
    const res = await api.get(`/portal/list${api.query({ id: next })}`);
    next = res.next;
    show(res);
    return next !== null;
  };
  if (words) {
    show(await api.get(`/portal/search${api.query({ q: words })}`));
  } else if (current !== null && await load()) {
    ctx.cleanup(infinite(grid, load));
  } else if (current === null) {
    nothing.textContent = t('The library lists no sections.');
    nothing.hidden = false;
  }
  return page;
}

/** The buttons that play a film or an episode: on from where it was left, or from the start. */
function playButtons(it, opts, done) {
  const on = !it.watched && it.position > 20;
  // Read at the press: a version chosen meanwhile counts.
  const go = (more) => () => playOnline(it, { ...opts, ...more, onClose: done });
  // On a television the server plays on, from where it was left: the button is there once the server knows one.
  const onTv = televisionButton((tv) => go({ tv })());
  if (on) {
    return [h('button', { class: 'btn primary', type: 'button', onclick: go({}) }, icon('play'), t`Resume from ${fmt.clock(it.position)}`),
      h('button', { class: 'btn', type: 'button', onclick: go({ start: 0 }) }, t('Start over')), onTv];
  }
  return [h('button', { class: 'btn primary', type: 'button', onclick: go({ start: 0 }) }, icon('play'), opts.label || t('Play')), onTv];
}

function facts(pairs) {
  const shown = pairs.filter(([, v]) => v !== null && v !== undefined && v !== '');
  return shown.length ? h('dl', { class: 'facts' }, shown.map(([k, v]) => h('div', {}, h('dt', {}, k), h('dd', {}, v)))) : null;
}

function hero(it, body) {
  // The portal's wide picture, where it has one besides the poster, stands behind the page.
  const wide = it.picture && it.picture !== it.poster ? it.picture : null;
  const backdrop = wide ? h('img', { src: wide, alt: '', decoding: 'async' }) : null;
  const top = h('div', { class: `hero${wide ? '' : ' bare'}` },
    backdrop ? h('div', { class: 'backdrop' }, backdrop) : null,
    h('div', { class: 'hero-body' },
      h('div', { class: 'poster' }, picture(it.poster, it.title)),
      h('div', { class: 'hero-text' }, it.series_title ? h('p', { class: 'kicker' }, h('a', { href: `#/online/item/${it.series}` }, it.series_title)) : null,
        h('h1', {}, it.title), body)));
  if (backdrop) backdrop.addEventListener('error', () => { backdrop.parentElement.remove(); top.classList.add('bare'); });
  return top;
}

/** How much of a save is done, in hundredths: with a tenth shown while there are few, so that it is seen to move. */
function percent(share) {
  const n = Math.max(0, Math.min(100, share * 100));
  return n < 10 ? (Math.floor(n * 10) / 10).toFixed(1) : String(Math.floor(n));
}

/** How a save under way is coming along: how much of the film is here, how fast it comes, and how long is left. */
function savePace(save) {
  if (save.state !== 'saving') return '';
  const here = !save.bytes ? '' : save.total > save.bytes ? t('{0} of about {1}', fmt.bytes(save.bytes), fmt.bytes(save.total)) : fmt.bytes(save.bytes);
  const speed = save.speed ? t('{0}/s', fmt.bytes(save.speed)) : '';
  const left = save.eta ? t('about {0} left', fmt.duration(save.eta)) : '';
  return [here, speed, left].filter(Boolean).join(' · ');
}

/** What a save says of itself, in a few words. */
function saveState(save) {
  if (save.state === 'waiting') return t('Waiting to be saved');
  // All of the film is here: its file is being closed, which for a large one on a share takes a while.
  if (save.state === 'saving' && save.progress >= 0.999) return t('Saving: finishing the file');
  if (save.state === 'saving') return save.progress ? t`Saving: ${percent(save.progress)}%` : t('Saving');
  if (save.state === 'placed') return t('Saved: being added to the library');
  if (save.state === 'done') return t`In your library, ${save.library || ''}`.replace(/, $/, '');
  if (save.state === 'failed') return t`Could not be saved: ${tServer(save.error || '')}`;
  return '';
}

/**
 * The button that saves a film into a library of films, and what has come of it since: waiting, how far along,
 * in the library (a press away). It follows along while the film is being saved.
 */
function saveControl(it, chosen, ctx) {
  const box = h('div', { class: 'save-box' });
  let save = it.save && it.save.state !== 'cancelled' ? it.save : null;
  let timer = 0;
  const libraries = online.libraries || [];
  const into = libraries.length > 1 ? h('select', { 'aria-label': t('Library') }, libraries.map((l) => h('option', { value: String(l.id) }, l.name))) : null;
  const follow = async () => {
    clearTimeout(timer);
    if (!box.isConnected && save) return;
    try {
      const all = (await api.get('/portal/saves')).saves;
      save = all.find((s) => s.ref === it.id && s.state !== 'cancelled') || null;
    } catch { /* asked again in a moment */ }
    paint();
  };
  const paint = () => {
    const going = save && ['waiting', 'saving', 'placed'].includes(save.state);
    const parts = [];
    if (!save || save.state === 'failed') {
      parts.push(h('button', { class: 'btn', type: 'button', title: t('Saves the film into your library of films, then fetches its details, trailer and extras'),
        onclick: (e) => run(e.currentTarget, async () => {
          save = await api.post('/portal/save', { id: it.id, version: chosen.version || undefined, library: into ? Number(into.value) : undefined });
          toast(t`“${it.title}” will be saved into your library`);
          paint();
        }) }, icon('fetch'), into ? t('Save to') : t`Save to ${libraries.length ? libraries[0].name : t('my films')}`), into);
    }
    if (save && save.state === 'done' && save.item) {
      parts.push(h('a', { class: 'btn', href: `#/item/${save.item}` }, icon('check'), saveState(save)));
    } else if (save) {
      parts.push(h('span', { class: `save-state ${save.state}` }, going ? h('i', { class: 'rec-dot' }) : null, saveState(save)));
    }
    if (going && save.state !== 'placed') {
      parts.push(h('button', { class: 'btn small quiet', type: 'button', onclick: (e) => run(e.currentTarget, async () => {
        await api.del(`/portal/saves/${save.id}`);
        toast(t('It will not be saved.'));
        save = null;
        paint();
        ctx.later(follow, 1500);
      }) }, icon('close'), t('Cancel')));
    }
    if (save && save.state === 'saving' && save.progress) {
      parts.push(h('span', { class: 'ch-bar' }, h('i', { style: { width: `${(save.progress * 100).toFixed(1)}%` } })));
    }
    const pace = save ? savePace(save) : '';
    if (pace) parts.push(h('p', { class: 'hint save-pace' }, pace));
    if (!save || save.state === 'failed') {
      parts.push(h('p', { class: 'hint' }, t('It is saved as it is, nothing converted; its details, trailer and extras follow.')));
    }
    box.replaceChildren(...parts.filter(Boolean));
    if (going) timer = setTimeout(follow, 2000);
  };
  ctx.cleanup(() => clearTimeout(timer));
  paint();
  return box;
}

export async function onlineItemView(ctx, id) {
  await loadOnline();
  ctx.tab('online');
  const why = unopenable();
  if (why) return h('div', { class: 'empty' }, h('h1', {}, t('Online')), h('p', {}, why));
  const it = await api.get(`/portal/item/${id}`);
  const done = () => ctx.refresh();
  const about = [facts([[t('Year'), it.year], [t('Length'), it.duration ? fmt.duration(it.duration * 60) : null], [t('Age'), it.age ? `${it.age}+` : null]])];
  if (it.kind !== 'series') {
    // A film, or an episode opened by itself. Where the provider gives it in several versions, one is chosen here
    // (and can be changed in the player).
    const chosen = { version: it.versions && it.versions.length ? it.versions[0] : null };
    const versions = it.versions && it.versions.length > 1 ? h('label', { class: 'version' }, t('Version'),
      h('select', { onchange: (e) => { chosen.version = e.target.value; } }, it.versions.map((v) => h('option', { value: v }, v)))) : null;
    // Saved into a library of films at one press: the film, then its details, trailer and extras. Its button stands in
    // the one row with Play and the version; what it says below the row (.btn-row > .save-box is display: contents).
    const saving = online.can_save && it.playable !== false ? saveControl(it, chosen, ctx) : null;
    const buttons = h('div', { class: 'btn-row' });
    const paint = () => buttons.replaceChildren(...(it.playable === false ? [h('p', { class: 'note' }, t('The library gives no address to play this from.'))]
      : [...playButtons(it, { get version() { return chosen.version; } }, done), versions, saving].filter(Boolean)));
    paint();
    return h('div', {}, hero(it, [...about, buttons, it.description ? h('p', { class: 'overview' }, it.description) : null]));
  }
  // A series: its seasons, or its episodes where it has no seasons.
  const seasons = it.children.filter((c) => c.kind === 'folder');
  const own = it.children.filter((c) => c.kind === 'film');
  const list = h('div', { class: 'episodes' });
  const tabs = h('div', { class: 'seg', role: 'group', 'aria-label': t('Season') });
  const last = it.last;
  const buttons = h('div', { class: 'btn-row' });
  const episodes = (items) => {
    list.replaceChildren(...items.map((e, i) => h('a', { class: 'episode', href: `#/online/item/${e.id}`,
      onclick: (ev) => { ev.preventDefault(); playOnline(e, { list: items, series: it.title, onClose: done }); } },
    h('div', { class: 'art' }, picture(e.picture, e.title), bar(e), mark(e)),
    h('div', {}, h('h3', {}, h('span', { class: 'n' }, String(i + 1)), e.title), e.description ? h('p', {}, e.description) : null),
    h('div', { class: 'meta' }, e.position > 20 && !e.watched ? t`from ${fmt.clock(e.position)}` : e.duration ? fmt.duration(e.duration * 60) : ''))));
    if (!items.length) list.replaceChildren(h('p', { class: 'lede' }, t('There is nothing here.')));
    // Where the household got to, if it is in what is shown: one press goes on with it.
    const at = last ? items.findIndex((e) => e.id === last.id) : -1;
    const going = at >= 0 ? (items[at].watched ? items[at + 1] : items[at]) : null;
    buttons.replaceChildren(...(going ? playButtons(going, { list: items, series: it.title, label: t`Play ${going.title}` }, done) : []));
  };
  const showSeason = async (season) => {
    tabs.replaceChildren(...seasons.map((s) => h('button', { type: 'button', 'aria-pressed': String(s.id === season.id), onclick: () => showSeason(s) }, s.title)));
    list.replaceChildren(h('p', { class: 'loading' }, t('Loading…')));
    const all = [];
    let page = await api.get(`/portal/list${api.query({ id: season.id, series: it.id, season: season.id })}`);
    all.push(...page.items);
    // A season is not long: all of it at once.
    for (let n = 0; page.next !== null && n < 20; n++) {
      page = await api.get(`/portal/list${api.query({ id: page.next, series: it.id, season: season.id })}`);
      all.push(...page.items);
    }
    episodes(all);
  };
  const view = h('div', {}, hero(it, [...about, buttons, it.description ? h('p', { class: 'overview' }, it.description) : null]),
    h('section', { class: 'section' }, seasons.length > 1 ? h('div', { style: { marginBottom: '1rem', overflowX: 'auto' } }, tabs) : h('h2', {}, t('Episodes')), list));
  if (seasons.length) {
    // The season of the episode watched last, else the first.
    const lastSeason = last && seasons.find((s) => s.id === last.season);
    showSeason(lastSeason || seasons[0]).catch((e) => toast(e.message, 'error'));
  } else {
    episodes(own);
  }
  return view;
}

/** The provider's library in Settings: its line (only ever sent, never shown again), a check, and what is listed. */
export function onlineSection(ctx, data) {
  if (!data) return null;
  const head = [h('h2', {}, t('Online library')),
    h('p', { class: 'lede' }, t('Some television providers have a library of films and series too, which their apps call a portal. It comes as a line that starts with portal:: and holds the key to your subscription: paste it here and the films appear under Online. The key stays on the server and is shown to nobody again; films play through the server, at home and away, so the provider sees only your home.'))];
  if (data.offline) return h('section', {}, head, h('p', { class: 'note' }, t('This server runs offline, and the online library is on the internet.')));
  const line = h('input', { type: 'text', placeholder: 'portal::[key:…]http://…/api/v1/', autocomplete: 'off', spellcheck: 'false' });
  const results = h('ul', { class: 'list check-lines', hidden: true });
  const save = (e) => {
    e.preventDefault();
    if (!line.value.trim()) { line.focus(); return; }
    return run(e.submitter, async () => {
      await api.put('/portal/source', { line: line.value.trim() });
      line.value = '';
      toast(t('The online library is set: checking it'));
      await check();
      ctx.reload();
    });
  };
  const check = async (button) => run(button, async () => {
    results.hidden = false;
    results.replaceChildren(h('li', {}, h('div', { class: 'main' }, h('span', { class: 'status busy' }, h('span', { class: 'dot' }), t('Asking the library…')))));
    const r = await api.post('/portal/check');
    results.replaceChildren(...r.lines.map((l) => h('li', { class: l.ok === false ? 'bad' : l.ok ? 'good' : '' },
      h('span', { class: 'mark-line' }, l.ok === false ? '✕' : l.ok ? '✓' : '·'), h('div', { class: 'main' }, h('span', {}, tServer(l.text))))));
  });
  const adult = h('input', { type: 'checkbox', checked: !!data.adult, onchange: (e) => run(null, async () => {
    await api.put('/portal/source', { adult: e.target.checked });
    toast(e.target.checked ? t('Films for adults are listed') : t('Films for adults are left out'));
  }) });
  if (!data.set) {
    return h('section', {}, head, h('form', { class: 'live-add', onsubmit: save }, h('label', { class: 'field' }, h('span', {}, t('The line from the provider')), line),
      h('div', { class: 'btn-row' }, h('button', { class: 'btn primary', type: 'submit' }, t('Save')))), results);
  }
  const saves = h('div', {});
  // What was saved into the library of films, or is being: each a press from being called off or forgotten.
  const paintSaves = (list) => {
    if (!list.length) { saves.replaceChildren(); return; }
    saves.replaceChildren(h('h3', {}, t('Saved to your films')), h('ul', { class: 'list' }, list.map((sv) => h('li', {},
      h('div', { class: 'main' }, h('b', {}, sv.year ? `${sv.title} (${sv.year})` : sv.title), h('span', { class: sv.state === 'failed' ? 'bad' : 'save-pace' }, [saveState(sv), savePace(sv)].filter(Boolean).join(' · '))),
      sv.state === 'done' && sv.item ? h('a', { class: 'btn small', href: `#/item/${sv.item}` }, t('Open')) : null,
      sv.state === 'placed' ? null : h('button', { class: 'btn small quiet', type: 'button', onclick: (e) => run(e.currentTarget, async () => {
        await api.del(`/portal/saves/${sv.id}`);
        loadSaves();
      }) }, ['waiting', 'saving'].includes(sv.state) ? t('Cancel') : t('Forget'))))));
    if (list.some((sv) => ['waiting', 'saving', 'placed'].includes(sv.state))) ctx.later(loadSaves, 2000);
  };
  const loadSaves = () => api.get('/portal/saves').then((r) => paintSaves(r.saves), () => {});
  loadSaves();
  return h('section', {}, head,
    h('ul', { class: 'list' }, h('li', {}, h('div', { class: 'main' }, h('b', {}, t`From ${data.host}`), h('span', {}, t('The key is kept on the server.'))),
      h('button', { class: 'btn small', type: 'button', onclick: (e) => check(e.currentTarget) }, t('Check')),
      h('button', { class: 'btn small danger', type: 'button', onclick: (e) => run(e.currentTarget, async () => {
        await api.del('/portal/source');
        toast(t('The online library is removed'));
        ctx.reload();
      }) }, t('Remove')))),
    results,
    h('label', { class: 'switch' }, adult, h('span', {}, t('List films and series the library marks as for adults'))),
    h('form', { class: 'live-add', onsubmit: save }, h('label', { class: 'field' }, h('span', {}, t('Another line, or a new key')), line),
      h('div', { class: 'btn-row' }, h('button', { class: 'btn', type: 'submit' }, t('Save')))),
    saves);
}
