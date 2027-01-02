// Live television: the channels of a playlist with what each shows now, a channel's schedule where one press
// records a programme, and what was recorded. Watching a channel is live-player.js.

import { api } from './api.js';
import { h, icon, fmt, toast, run, infinite, confirmDialog, wideCard, locale } from './ui.js';
import { t, tn, tServer, tAs } from './i18n.js';
import { watchChannel } from './live-player.js';
import { televisionButton } from './castbar.js';
import { shareLine } from './fit.js';
import { playItem, playError } from './player.js';
import { stopMusic } from './music.js';

/** How live television stands on this server (`GET /live`), as it was last asked: what decides the tabs. */
export const live = { channels: 0, groups: [], recordings_library: null, watchable: false, can_manage: false };

export async function loadLive() {
  let told = null;
  try { told = await api.get('/live'); } catch { /* a server without it, or one that refuses: no television here */ }
  for (const key of Object.keys(live)) delete live[key];
  Object.assign(live, { channels: 0, groups: [], recordings_library: null, watchable: false, can_manage: false }, told || {});
  return live;
}

/** The name of the library of recordings: the owner's, or the one the server gave it, in the language of the menus. */
export const recordedName = (lib) => (lib.name === 'Recorded' ? tAs('library: Recorded', lib.name) : lib.name);

/** The server's clock, which is the one the guide is told by: this browser's may be minutes off. */
const clock = { ahead: 0 };
const setClock = (at) => { if (at) clock.ahead = at - Date.now() / 1000; };
export const serverNow = () => Date.now() / 1000 + clock.ahead;

export const span = (p) => `${fmt.time(p.start)} – ${fmt.time(p.stop)}`;
const done = (p, at) => Math.max(0, Math.min(1, (at - p.start) / Math.max(1, p.stop - p.start)));

/** A channel's logo on a light plate, as logos stand here; without one, the first letters of its name. */
export function channelLogo(ch) {
  const letters = () => (ch.name.match(/[\p{L}\p{N}]+/gu) || ['?']).slice(0, 2).map((w) => (/^\d+$/.test(w) ? w.slice(0, 2) : w[0].toUpperCase())).join('');
  if (!ch.logo) return h('span', { class: 'ch-logo none' }, ch.radio ? icon('note') : letters());
  const picture = h('img', { src: ch.logo, alt: '', loading: 'lazy', decoding: 'async' });
  const plate = h('span', { class: 'ch-logo' }, picture);
  picture.addEventListener('error', () => { plate.classList.add('none'); plate.replaceChildren(letters()); });
  return plate;
}

/** Why a channel cannot be watched from here, if it cannot. */
function unwatchable() {
  if (live.enabled === false) return t('This server runs offline, and a channel is fetched from the internet.');
  if (!live.watchable) return t('Live television is watched on the home network.');
  return '';
}

/** Starts or ends a favourite; the star follows. */
function favouriteButton(ch, onChange) {
  const label = () => (ch.favorite ? t('Take out of the favourites') : t('Add to the favourites'));
  const star = h('button', { class: 'ch-fav', type: 'button', 'aria-pressed': String(!!ch.favorite), title: label(), 'aria-label': label(), 'data-nav': 'skip',
    onclick: (e) => run(e.currentTarget, async () => {
      const r = ch.favorite ? await api.del(`/live/channels/${ch.id}/favorite`) : await api.post(`/live/channels/${ch.id}/favorite`);
      ch.favorite = r.favorite;
      star.setAttribute('aria-pressed', String(ch.favorite));
      star.title = label();
      star.setAttribute('aria-label', label());
      if (onChange) onChange(ch);
    }) }, icon('star'));
  return star;
}

// ───────────────────────────── the channels ─────────────────────────────

/** A channel's card: its logo and name, what it shows now with how far along that is, and what comes next. */
function channelCard(ch, watch) {
  const now = h('span', { class: 'ch-now' });
  const bar = h('i', {});
  const barWrap = h('span', { class: 'ch-bar' }, bar);
  const next = h('span', { class: 'ch-next' });
  const card = h('div', { class: 'ch' },
    h('button', { class: 'ch-main', type: 'button', title: t`Watch ${ch.name}`, onclick: () => watch(ch) },
      channelLogo(ch),
      h('span', { class: 'ch-text' }, h('b', { class: 'ch-name' }, ch.name), now, barWrap, next)),
    h('a', { class: 'ch-guide', href: `#/live/channel/${ch.id}`, title: t`Schedule of ${ch.name}`, 'aria-label': t`Schedule of ${ch.name}`, 'data-nav': 'skip' }, icon('calendar')),
    favouriteButton(ch));
  card.paint = (told, at) => {
    Object.assign(ch, told);
    const on = ch.now;
    const recorded = on && on.recording && ['recording', 'saving'].includes(on.recording.state);
    now.replaceChildren(...[recorded ? h('i', { class: 'rec-dot', title: t('Being recorded') }) : null,
      on ? on.title : ch.guide ? t('Nothing listed for now') : ch.radio ? t('Radio') : ch.group || ''].filter(Boolean));
    now.classList.toggle('quiet', !on);
    barWrap.hidden = !on;
    if (on) bar.style.width = `${done(on, at) * 100}%`;
    next.replaceChildren(...(ch.next ? [h('span', { class: 'when' }, fmt.time(ch.next.start)), ' ', ch.next.title] : []));
    next.hidden = !ch.next;
  };
  card.channel = ch;
  card.paint(ch, serverNow());
  return card;
}

/**
 * A programme with its channel, as a slice of every channel's schedule and a search of the guide list it: its time,
 * the channel (a press opens its schedule, at that programme), what it is, and to watch it while it is on or to
 * record it at one press.
 */
function programmeRow(ch, p, { watch, onRecorded, day }) {
  const at = serverNow();
  const on = p.start <= at && at < p.stop;
  const schedule = `#/live/channel/${ch.id}${api.query({ day: dayKey(new Date(p.start * 1000)) === dayKey(new Date()) ? '' : dayKey(new Date(p.start * 1000)), at: p.start })}`;
  return h('li', { class: `prog with-ch${on ? ' on' : ''}${p.stop <= at ? ' past' : ''}` },
    h('span', { class: 'prog-time' }, day ? h('small', {}, fmt.dayName(p.start)) : null, fmt.time(p.start), on ? h('b', {}, t('Now')) : null),
    h('div', { class: 'prog-main' },
      h('a', { class: 'prog-ch', href: schedule, title: t`Schedule of ${ch.name}` }, channelLogo(ch), h('span', {}, ch.name)),
      h('b', { class: 'prog-title' }, p.title), p.subtitle ? h('span', { class: 'prog-sub' }, p.subtitle) : null,
      h('span', { class: 'prog-meta' }, [`${fmt.time(p.start)} – ${fmt.time(p.stop)}`, fmt.duration(p.stop - p.start), p.category].filter(Boolean).join(' · ')),
      on ? h('span', { class: 'ch-bar' }, h('i', { style: { width: `${done(p, at) * 100}%` } })) : null),
    h('div', { class: 'prog-acts' },
      on ? h('button', { class: 'btn small', type: 'button', onclick: () => watch(ch) }, icon('play'), t('Watch')) : null,
      recordControl(ch, p, onRecorded)));
}

/** A channel with nothing in the guide at the moment asked about: a slice of the schedules lists it all the same. */
function quietRow(ch, day) {
  return h('li', { class: 'prog with-ch quiet' },
    h('span', { class: 'prog-time' }, '—'),
    h('div', { class: 'prog-main' },
      h('a', { class: 'prog-ch', href: `#/live/channel/${ch.id}${api.query({ day })}`, title: t`Schedule of ${ch.name}` }, channelLogo(ch), h('span', {}, ch.name)),
      h('span', { class: 'prog-meta' }, ch.guide ? t('Nothing listed at this time') : t('Not in the guide'))));
}

/** The moments a slice of the schedules is offered at, besides any other a time field takes. */
const TIMES = ['07:00', '12:00', '18:00', '20:00', '21:00', '22:00', '23:00'];
const clockOf = (date) => `${String(date.getHours()).padStart(2, '0')}:${String(date.getMinutes()).padStart(2, '0')}`;

export async function liveView(ctx) {
  await loadLive();
  ctx.tab('live');
  // What was recorded, and what is to be, comes first: here rather than in a tab of its own.
  const recorded = await recordingsRow(ctx);
  const weekly = await seriesRow(ctx);
  if (!live.channels) {
    const none = h('div', { class: 'empty' }, h('h1', {}, t('No television here yet')),
      h('p', {}, live.can_manage
        ? t('Add the playlist link of your television subscription in Settings, and its channels appear here with their guide.')
        : t('Whoever looks after this server has not added a playlist of channels.')),
      live.can_manage ? h('a', { class: 'btn primary', href: '#/settings' }, t('Open Settings')) : null);
    // The channels went, and what was recorded from them stayed.
    return recorded || weekly ? h('div', { class: 'page live' }, h('div', { class: 'page-head' }, h('h1', {}, t('Live TV'))), recorded, weekly, none) : none;
  }
  const q = ctx.query;
  // `at`: a moment other than now, to see what every channel shows then.
  const state = { group: q.get('group') || '', favorites: q.get('fav') === '1', q: q.get('q') || '', at: Number(q.get('at')) || null };
  if (state.group && !live.groups.some((g) => g.name === state.group)) state.group = '';
  const page = h('div', { class: 'page live' });
  const count = h('span', { class: 'count' });
  const find = h('input', { type: 'search', class: 'ch-find', placeholder: t('Find a channel or a programme'), 'aria-label': t('Find a channel or a programme'), value: state.q, autocomplete: 'off' });
  const whenLabel = h('span', {});
  const whenBtn = h('button', { class: 'btn when-btn', type: 'button', 'aria-expanded': String(!!state.at), onclick: () => { whenPanel.hidden = !whenPanel.hidden; whenBtn.setAttribute('aria-expanded', String(!whenPanel.hidden)); } },
    icon('clock'), whenLabel);
  const tools = h('div', { class: 'live-tools' }, find, whenBtn);
  const head = h('div', { class: 'page-head' }, h('h1', {}, t('Live TV'), count), tools);
  page.append(head);
  const why = unwatchable();
  if (why) page.append(h('p', { class: 'note' }, why));
  if (recorded) page.append(recorded);
  if (weekly) page.append(weekly);

  // Another moment: a day and a time, and what every channel shows then.
  const whenPanel = h('div', { class: 'when-panel', hidden: !state.at, role: 'group', 'aria-label': t('What is on at another time') });
  const pick = (day, clock) => {
    const [hh, mm] = clock.split(':').map(Number);
    const moment = new Date(day.getFullYear(), day.getMonth(), day.getDate(), hh, mm);
    // A moment within a minute of now is now.
    state.at = Math.abs(moment.getTime() - Date.now()) < 60000 ? null : Math.floor(moment.getTime() / 1000);
    reload();
  };
  const paintWhen = () => {
    const chosen = state.at ? new Date(state.at * 1000) : null;
    const today = dayStart(new Date());
    const days = Array.from({ length: 8 }, (_, i) => new Date(today.getFullYear(), today.getMonth(), today.getDate() + i));
    const day = chosen ? dayStart(chosen) : today;
    const clock = chosen ? clockOf(chosen) : '';
    // A day pressed keeps the time chosen; with none yet, the next whole hour today, else the evening.
    const timeFor = (d) => clock || (dayKey(d) === dayKey(today) ? clockOf(new Date(Math.ceil(Date.now() / 3600000) * 3600000)) : '21:00');
    const field = h('input', { type: 'time', step: '300', value: clock, 'aria-label': t('Another time'), onchange: (e) => { if (e.target.value) pick(day, e.target.value); } });
    whenPanel.replaceChildren(
      h('div', { class: 'genre-row', role: 'group', 'aria-label': t('Day') }, days.map((d) => h('button', { type: 'button', class: 'chip-btn', 'aria-pressed': String(!!chosen && dayKey(d) === dayKey(day)),
        onclick: () => pick(d, timeFor(d)) }, fmt.dayName(d.getTime() / 1000)))),
      h('div', { class: 'genre-row', role: 'group', 'aria-label': t('Time') },
        h('button', { type: 'button', class: 'chip-btn', 'aria-pressed': String(!chosen), onclick: () => { state.at = null; reload(); } }, t('Now')),
        // Each said the way clocks are read here: 21:00, or 9:00 PM.
        TIMES.map((time) => h('button', { type: 'button', class: 'chip-btn', 'aria-pressed': String(clock === time), onclick: () => pick(day, time) },
          fmt.time(new Date(today.getFullYear(), today.getMonth(), today.getDate(), ...time.split(':').map(Number)).getTime() / 1000))),
        field));
    whenLabel.textContent = chosen ? `${fmt.dayName(state.at)}, ${fmt.time(state.at)}` : t('Now');
    whenBtn.classList.toggle('on', !!chosen);
  };

  const chips = h('div', { class: 'genre-row', role: 'group', 'aria-label': t('Groups of channels') });
  const sliceHead = h('h2', { class: 'list-head', hidden: true });
  const grid = h('div', { class: 'grid channels' });
  // What every channel shows at the moment chosen: a slice through their schedules.
  const slice = h('ol', { class: 'progs slice', hidden: true });
  const nothing = h('p', { class: 'lede', hidden: true });
  // Programmes the words are found in, on every channel, from now on.
  const foundHead = h('h2', { class: 'list-head', hidden: true });
  const found = h('ol', { class: 'progs found', hidden: true });
  page.append(whenPanel, chips, sliceHead, grid, slice, nothing, foundHead, found);
  // The groups of channels stand on the title's line, before the search box, where it has room for them.
  shareLine(head, chips, ctx, { before: tools });
  const onRecorded = (first) => { if (first) ctx.reload(); };

  const cards = new Map();
  let offset = 0, total = 0, run_ = 0, stopInfinite = null;
  const watch = (ch) => {
    const no = unwatchable();
    if (no) { toast(no, 'error'); return; }
    stopMusic();
    // The channels on the page, in their order, are what the player's next and previous go through.
    watchChannel(ch, { list: [...cards.values()].map((c) => c.channel), onClose: () => refreshNow(true) });
  };
  const load = async () => {
    const mine = run_;
    const res = await api.get(`/live/channels${api.query({ group: state.group, favorites: state.favorites ? '1' : '', q: state.q, offset, limit: 60, at: state.at || '' })}`);
    if (mine !== run_) return false;
    setClock(res.now || res.at);
    total = res.total;
    count.textContent = String(total);
    for (const ch of res.channels) {
      if (state.at) {
        slice.append(ch.now ? programmeRow(ch, ch.now, { watch, onRecorded }) : quietRow(ch, dayKey(new Date(state.at * 1000))));
        cards.set(ch.id, { channel: ch, paint() {} });
      } else {
        const card = channelCard(ch, watch);
        cards.set(ch.id, card);
        grid.append(card);
      }
    }
    offset += res.channels.length;
    nothing.hidden = total > 0;
    nothing.textContent = state.q ? t('No channel is called anything like “{0}”.', state.q) : state.favorites ? t('No favourites yet: the star on a channel makes it one.') : t('No channels here.');
    return offset < total && res.channels.length > 0;
  };
  // The guide searched for the words, beside the channels whose names have them.
  const findProgrammes = async () => {
    const mine = run_;
    const words = state.q;
    found.replaceChildren();
    foundHead.hidden = true;
    found.hidden = true;
    if (words.length < 2) return 0;
    const res = await api.get(`/live/programmes${api.query({ q: words, limit: 100 })}`);
    if (mine !== run_) return 0;
    const list = res.programmes;
    foundHead.replaceChildren(t('In the guide'), h('span', { class: 'count' }, res.more ? `${list.length}+` : String(list.length)));
    foundHead.hidden = false;
    found.hidden = false;
    if (!list.length) {
      found.append(h('li', { class: 'none' }, t('Nothing in the guide is called anything like “{0}”.', words)));
      return 0;
    }
    // Day by day, each day saying its name.
    let last = '';
    for (const p of list) {
      const day = dayKey(new Date(p.start * 1000));
      if (day !== last) found.append(h('li', { class: 'day-break' }, fmt.dayName(p.start)));
      last = day;
      found.append(programmeRow(p.channel, p, { watch, onRecorded }));
    }
    if (res.more) found.append(h('li', { class: 'none' }, t('More is found than is shown: a word more finds less.')));
    return list.length;
  };
  const paintChips = () => {
    const chip = (label, n, pressed, change) => h('button', { type: 'button', class: 'chip-btn', 'aria-pressed': String(pressed), onclick: () => { Object.assign(state, change); reload(); } },
      label, n !== null ? h('span', { class: 'n' }, String(n)) : null);
    chips.replaceChildren(
      chip(t('All channels'), live.channels, !state.group && !state.favorites, { group: '', favorites: false }),
      chip(t('Favourites'), null, state.favorites, { group: '', favorites: !state.favorites }),
      ...live.groups.filter((g) => g.name).map((g) => chip(g.name, g.count, state.group === g.name, { group: state.group === g.name ? '' : g.name, favorites: false })));
  };
  async function reload() {
    run_++;
    if (stopInfinite) stopInfinite();
    // What watched for the end of the last list goes with it.
    for (const list of [grid, slice]) {
      const sentinel = list.nextElementSibling;
      if (sentinel && sentinel.classList.contains('sentinel')) sentinel.remove();
    }
    cards.clear();
    grid.replaceChildren();
    slice.replaceChildren();
    offset = 0;
    history.replaceState(null, '', `#/live${api.query({ group: state.group, fav: state.favorites ? '1' : '', q: state.q, at: state.at || '' })}`);
    paintChips();
    paintWhen();
    grid.hidden = !!state.at;
    slice.hidden = !state.at;
    sliceHead.hidden = !state.at;
    if (state.at) sliceHead.textContent = t('{0}, {1}: what is on', fmt.dayName(state.at), fmt.time(state.at));
    try {
      const [more, programmes] = await Promise.all([load(), findProgrammes().catch((e) => { toast(e.message, 'error'); return 0; })]);
      // Words that name no channel but are found in the guide: the guide's answer is the one.
      if (!total && programmes) nothing.hidden = true;
      if (more) stopInfinite = infinite(state.at ? slice : grid, load);
    } catch (e) {
      toast(e.message, 'error');
    }
  }
  ctx.cleanup(() => { run_++; if (stopInfinite) stopInfinite(); });
  let typing = 0;
  find.addEventListener('input', () => {
    clearTimeout(typing);
    typing = setTimeout(() => { state.q = find.value.trim(); reload(); }, 250);
  });
  ctx.cleanup(() => clearTimeout(typing));

  // What is on moves by itself: the bars every half minute, and a card whose programme ended is asked about again.
  async function refreshNow(all) {
    // A slice of the schedules is of a moment of its own: it does not move with the clock.
    if (!page.isConnected || state.at) return;
    const at = serverNow();
    const stale = [];
    for (const [id, card] of cards) {
      const ch = card.channel;
      if (all || (ch.now && ch.now.stop <= at) || (!ch.now && ch.next && ch.next.start <= at)) stale.push(id);
      else card.paint(ch, at);
    }
    for (let i = 0; i < stale.length; i += 200) {
      try {
        const res = await api.get(`/live/channels?limit=200&ids=${stale.slice(i, i + 200).join(',')}`);
        setClock(res.at);
        for (const ch of res.channels) if (cards.has(ch.id)) cards.get(ch.id).paint(ch, res.at);
      } catch { /* the next turn asks again */ }
    }
  }
  const timer = setInterval(() => { if (!document.hidden) refreshNow(false); }, 30000);
  ctx.cleanup(() => clearInterval(timer));

  await reload();
  return page;
}

// ───────────────────────────── a channel's schedule ─────────────────────────────

const dayStart = (date) => new Date(date.getFullYear(), date.getMonth(), date.getDate());
const dayKey = (date) => `${date.getFullYear()}-${String(date.getMonth() + 1).padStart(2, '0')}-${String(date.getDate()).padStart(2, '0')}`;

/** The button that records a programme at one press, or takes that back; and what it says once that is done. */
function recordControl(ch, p, onChange) {
  const box = h('span', { class: 'prog-rec' });
  const paint = () => {
    const r = p.recording;
    const over = p.stop <= serverNow();
    if (r && ['recorded', 'moving', 'moved'].includes(r.state)) {
      box.replaceChildren(h('a', { class: 'btn small quiet', href: '#/live' }, icon('check'), t('Recorded')));
    } else if (r && (r.state === 'recording' || r.state === 'saving')) {
      box.replaceChildren(live.can_manage && r.state === 'recording'
        ? h('button', { class: 'btn small recording', type: 'button', title: t('Stop recording and keep what there is'), onclick: (e) => run(e.currentTarget, async () => {
          await api.post(`/live/recordings/${r.id}/stop`);
          p.recording = { id: r.id, state: 'saving' };
          paint();
          toast(t('Stopped. What was recorded is kept.'));
        }) }, h('i', { class: 'rec-dot' }), t('Recording'))
        : h('span', { class: 'rec-state' }, h('i', { class: 'rec-dot' }), r.state === 'saving' ? t('Saving') : t('Recording')));
    } else if (r && r.state === 'scheduled') {
      box.replaceChildren(live.can_manage
        ? h('button', { class: 'btn small due', type: 'button', title: t('It will be recorded. Press to take that back.'), onclick: (e) => run(e.currentTarget, async () => {
          await api.del(`/live/recordings/${r.id}`);
          p.recording = null;
          paint();
          toast(t('It will not be recorded.'));
        }) }, icon('check'), t('Will be recorded'))
        : h('span', { class: 'rec-state' }, icon('check'), t('Will be recorded')));
    } else if (!over && live.can_manage && live.enabled !== false) {
      box.replaceChildren(h('button', { class: 'btn small', type: 'button', title: t`Record “${p.title}”`, onclick: (e) => run(e.currentTarget, async () => {
        const first = !live.recordings_library;
        const made = await api.post('/live/recordings', { channel: ch.id, start: p.start });
        p.recording = { id: made.id, state: made.state };
        paint();
        toast(p.start <= serverNow() ? t('Recording “{0}” until {1}.', p.title, fmt.time(p.stop)) : t('“{0}” will be recorded.', p.title));
        if (onChange) onChange(first);
      }) }, icon('rec'), t('Record')));
    } else {
      box.replaceChildren();
    }
  };
  paint();
  return h('span', { class: 'prog-recs' }, box, seriesControl(ch, p, onChange));
}

/** The days a rule records on, and around what time: "Saturdays around 10:00", "every day", "Mondays and Fridays". */
export function seriesWhen(r) {
  const day = (d) => new Date(2023, 0, 1 + d).toLocaleDateString(locale(), { weekday: 'long' });
  const list = (items) => (Intl.ListFormat ? new Intl.ListFormat(locale(), { type: 'conjunction' }).format(items) : items.join(', '));
  const days = r.weekdays.length && r.weekdays.length < 7 ? list(r.weekdays.map(day)) : '';
  const clock = r.minute === null || r.minute === undefined ? ''
    : new Date(2023, 0, 1, Math.floor(r.minute / 60), r.minute % 60).toLocaleTimeString(locale(), { hour: '2-digit', minute: '2-digit' });
  if (days && clock) return t('{0}, around {1}', days, clock);
  if (days) return days;
  if (clock) return t('Every day, around {0}', clock);
  return t('Whenever it is on');
}

/** Records a programme every week from the guide, at one press: whenever it is on the same day around the same time. */
function seriesControl(ch, p, onChange) {
  // Only a channel's own schedule says which airings a rule records.
  if (!live.can_manage || live.enabled === false || !('series' in p)) return null;
  const box = h('span', { class: 'prog-series' });
  const paint = () => {
    if (p.series) {
      box.replaceChildren(h('button', { class: 'btn small due', type: 'button', title: t('Recorded every week. Press to stop that.'), onclick: async (e) => {
        if (!await confirmDialog(t('Stop recording it every week?'), t('“{0}” is no longer recorded every week. What was recorded stays.', p.title), t('Stop'), true)) return;
        await run(e.currentTarget, async () => {
          await api.del(`/live/series/${p.series}`);
          p.series = null;
          if (p.recording && p.recording.state === 'scheduled') p.recording = null;
          toast(t('It will not be recorded every week.'));
          if (onChange) onChange(false, true);
        });
      } }, icon('repeat'), t('Every week')));
    } else {
      box.replaceChildren(h('button', { class: 'btn small quiet', type: 'button', title: t('Record it every week it is on, around this time'), onclick: (e) => run(e.currentTarget, async () => {
        const first = !live.recordings_library;
        const made = await api.post('/live/series', { channel: ch.id, start: p.start });
        p.series = made.id;
        toast(t('“{0}” will be recorded every week. {1}', made.title, seriesWhen(made)));
        if (onChange) onChange(first, true);
      }) }, icon('repeat'), t('Every week')));
    }
  };
  paint();
  return box;
}

export async function channelView(ctx, id) {
  await loadLive();
  ctx.tab('live');
  const wanted = /^\d{4}-\d{2}-\d{2}$/.test(ctx.query.get('day') || '') ? ctx.query.get('day') : dayKey(new Date());
  // A programme to show: the one on at this moment, from a slice of the schedules or a search of the guide.
  const shown = Number(ctx.query.get('at')) || null;
  const [y, m, d] = wanted.split('-').map(Number);
  const today = dayKey(new Date()) === wanted;
  const from = new Date(y, m - 1, d);
  // Late in the evening, today goes on into the night: what is on next is not hidden behind midnight.
  const to = Math.max(new Date(y, m - 1, d + 1).getTime(), today ? Date.now() + 8 * 3600 * 1000 : 0);
  const res = await api.get(`/live/channels/${id}/guide?from=${Math.floor(from / 1000)}&to=${Math.floor(to / 1000)}`);
  setClock(res.at);
  const ch = res.channel;
  const at = serverNow();
  const page = h('div', { class: 'page live schedule' });
  // Here, or on a television the server plays on: the player is then its remote.
  const watch = (tv) => {
    const no = unwatchable();
    if (no) { toast(no, 'error'); return; }
    stopMusic();
    watchChannel(ch, { tv, onClose: ctx.refresh });
  };
  const hide = live.can_manage ? h('button', { class: 'btn quiet', type: 'button', onclick: async (e) => {
    if (!await confirmDialog(t`Hide ${ch.name}?`, t('It leaves every list of channels, and no guide is kept for it. It can be shown again in Settings.'), t('Hide'))) return;
    await run(e.currentTarget, async () => { await api.post('/live/channels/hide', { hidden: true, channel: ch.id }); toast(t`${ch.name} is hidden`); ctx.go('#/live'); });
  } }, icon('hide'), t('Hide')) : null;
  page.append(h('div', { class: 'page-head ch-head' },
    channelLogo(ch),
    h('h1', {}, ch.name, ch.group ? h('span', { class: 'count' }, ch.group) : null),
    h('div', { class: 'btn-row' },
      h('button', { class: 'btn primary', type: 'button', onclick: () => watch() }, icon('play'), t('Watch')),
      televisionButton((tv) => watch(tv)),
      favouriteButton(ch), hide)));

  // The days the guide has, each a press away.
  const days = [];
  if (res.first && res.last) {
    for (let day = dayStart(new Date(res.first * 1000)); day.getTime() / 1000 < res.last && days.length < 16; day = new Date(day.getFullYear(), day.getMonth(), day.getDate() + 1)) days.push(day);
  }
  if (days.length > 1 || (days.length === 1 && dayKey(days[0]) !== wanted)) {
    page.append(h('div', { class: 'genre-row days', role: 'group', 'aria-label': t('Day') }, days.map((day) => h('a', {
      class: 'chip-btn', href: `#/live/channel/${id}${dayKey(day) === dayKey(new Date()) ? '' : `?day=${dayKey(day)}`}`, 'aria-pressed': String(dayKey(day) === wanted),
    }, fmt.dayName(day.getTime() / 1000)))));
  }
  // A rule for every week schedules other airings too: the schedule is drawn again to show them.
  const onRecorded = (first, every) => { if (first) ctx.reload(); else if (every) ctx.refresh(); };
  if (!res.programmes.length) {
    page.append(h('p', { class: 'lede' }, !ch.guide ? t('The guide has nothing for this channel, so there is no schedule to show.')
      : t('The guide lists nothing for this day.')));
    if (!ch.guide && live.can_manage && live.enabled !== false) {
      // Without a guide there is no programme to press: the channel's next hours can be recorded as they come.
      const lengths = [[30, t('30 minutes')], [60, t('1 hour')], [120, t('2 hours')], [180, t('3 hours')]];
      page.append(h('div', { class: 'btn-row', style: { marginTop: '1rem' } }, h('span', { class: 'hint' }, t('Record from now:')),
        lengths.map(([minutes, label]) => h('button', { class: 'btn small', type: 'button', onclick: (e) => run(e.currentTarget, async () => {
          const first = !live.recordings_library;
          await api.post('/live/recordings', { channel: ch.id, minutes });
          toast(t('Recording {0} for {1}.', ch.name, label.toLowerCase()));
          onRecorded(first);
        }) }, icon('rec'), label))));
    }
    return page;
  }
  const row = (p) => {
    const past = p.stop <= at;
    const on = p.start <= at && at < p.stop;
    const minutes = Math.round((p.stop - p.start) / 60);
    const bar = on ? h('span', { class: 'ch-bar' }, h('i', { style: { width: `${done(p, at) * 100}%` } })) : null;
    const here = shown !== null && p.start <= shown && shown < p.stop;
    return h('li', { class: `prog${past ? ' past' : ''}${on ? ' on' : ''}${here ? ' here' : ''}`, style: { minHeight: `${Math.max(3.4, Math.min(9, minutes * 0.07)).toFixed(2)}rem` } },
      h('span', { class: 'prog-time' }, fmt.time(p.start), on ? h('b', {}, t('Now')) : null),
      h('div', { class: 'prog-main' },
        h('b', { class: 'prog-title' }, p.title), p.subtitle ? h('span', { class: 'prog-sub' }, p.subtitle) : null,
        p.description ? h('p', {}, p.description) : null,
        h('span', { class: 'prog-meta' }, [fmt.duration(p.stop - p.start), p.category].filter(Boolean).join(' · ')),
        bar),
      h('div', { class: 'prog-acts' },
        on ? h('button', { class: 'btn small', type: 'button', onclick: watch }, icon('play'), t('Watch')) : null,
        recordControl(ch, p, onRecorded)));
  };
  // Today begins with what is on: what has been on already is a press away, above it.
  const earlier = today ? res.programmes.filter((p) => p.stop <= at) : [];
  const rest = res.programmes.filter((p) => !earlier.includes(p));
  if (earlier.length) {
    page.append(h('details', { class: 'fine earlier', open: !rest.length }, h('summary', {}, tn(earlier.length, 'Earlier today: {0} programme', 'Earlier today: {0} programmes')),
      h('ol', { class: 'progs' }, earlier.map(row))));
  }
  // Where the list runs past midnight, the next day says its name.
  const rows = [];
  let last = wanted;
  for (const p of rest) {
    const day = dayKey(new Date(p.start * 1000));
    if (day > last) rows.push(h('li', { class: 'day-break' }, fmt.dayName(p.start)));
    last = day > last ? day : last;
    rows.push(row(p));
  }
  page.append(h('ol', { class: 'progs' }, rows));
  if (shown !== null) {
    // Brought into view once the page is on the screen; one among what was on earlier today is opened to.
    ctx.later(() => {
      const target = page.querySelector('.prog.here');
      if (!target) return;
      const folded = target.closest('details');
      if (folded) folded.open = true;
      target.scrollIntoView({ block: 'center' });
    }, 60);
  }
  // The page follows the clock: when what is on ends, or a recording may have moved on, it is drawn again.
  const next = res.programmes.find((p) => p.stop > at);
  const busy = res.programmes.some((p) => p.recording && ['recording', 'saving'].includes(p.recording.state));
  ctx.later(() => ctx.refresh(), busy ? 5000 : Math.max(5000, Math.min(60000, next ? (next.stop - at) * 1000 + 800 : 60000)));
  return page;
}

// ───────────────────────────── what was recorded ─────────────────────────────

const when = (r) => `${fmt.dayName(r.start)}, ${span(r)}`;
/** What the server noted about a recording, as a sentence of the menus' language. */
const noted = (note) => { const said = tServer(note); return said.charAt(0).toUpperCase() + said.slice(1); };

/** What is still to be recorded, greyed until it is: its name and its time, and nothing more. */
function dueCard(r, ctx) {
  const going = r.state !== 'scheduled';
  const acts = [];
  if (live.can_manage && r.state === 'recording') {
    acts.push(h('button', { class: 'btn small', type: 'button', onclick: (e) => run(e.currentTarget, async () => {
      await api.post(`/live/recordings/${r.id}/stop`);
      toast(t('Stopped. What was recorded is kept.'));
      ctx.refresh();
    }) }, icon('stop'), t('Stop')));
  }
  if (live.can_manage && r.state !== 'saving') {
    acts.push(h('button', { class: 'btn small quiet', type: 'button', onclick: async (e) => {
      if (going && !await confirmDialog(t('Throw this recording away?'), t('What was recorded of “{0}” so far is deleted.', r.title), t('Throw away'), true)) return;
      await run(e.currentTarget, async () => { await api.del(`/live/recordings/${r.id}`); toast(going ? t('Thrown away') : t('It will not be recorded.')); ctx.refresh(); });
    } }, icon('close'), going ? t('Throw away') : t('Do not record')));
  }
  const at = serverNow();
  return h('div', { class: `rec ${going ? 'going' : 'due'}` },
    h('div', { class: 'art' },
      channelLogo({ name: r.channel_name, logo: r.logo }),
      h('span', { class: 'rec-what' }, going ? h('i', { class: 'rec-dot' }) : icon('clock'), r.state === 'saving' ? t('Saving') : going ? t('Recording') : t('Will be recorded')),
      going && r.state === 'recording' ? h('span', { class: 'progress' }, h('i', { style: { width: `${done(r, at) * 100}%` } })) : null),
    h('div', { class: 'title' }, r.title),
    h('div', { class: 'sub' }, `${r.channel_name} · ${when(r)}`),
    r.note && going ? h('div', { class: 'sub warn', title: noted(r.note) }, noted(r.note)) : null,
    acts.length ? h('div', { class: 'rec-acts' }, acts) : null);
}

/** Deletes a finished recording, its file included, once asked. */
function removeButton(r, ctx) {
  return live.can_manage ? h('button', { class: 'rec-del', type: 'button', title: t('Delete this recording'), 'aria-label': t`Delete the recording of ${r.title}`, 'data-nav': 'skip',
    onclick: async (e) => {
      if (!await confirmDialog(t('Delete this recording?'), t('“{0}” is deleted from the server’s disk. This cannot be undone.', r.title), t('Delete'), true)) return;
      await run(e.currentTarget, async () => { await api.del(`/live/recordings/${r.id}`); toast(t('Deleted')); ctx.refresh(); });
    } }, icon('trash')) : null;
}

/**
 * A finished recording moved into a library of films or of shows, at one press: it is named as the guide named it
 * (a film by its name and year, an episode under its show), and its details are fetched once it is there. Round
 * buttons on the picture's top right, shown on hover like the delete button on its left: an arrow going into a film
 * strip or into a screen, the library named in the tooltip.
 */
function moveButtons(r, places, ctx) {
  if (!live.can_manage || !places || r.missing) return null;
  const go = (kind, lib) => h('button', { type: 'button', 'data-nav': 'skip', 'aria-label': t('Move to {0}', lib.name),
    title: `${t('Move to {0}', lib.name)}\n${kind === 'movies' ? t('Moves it into this library of films, named as the guide named it, and fetches its details')
      : t('Moves it into this library of shows, under its show, and fetches its details')}`,
    onclick: (e) => run(e.currentTarget, async () => {
      await api.post(`/live/recordings/${r.id}/move`, { to: kind, library: lib.id });
      toast(t('“{0}” is being moved to {1}', r.title, lib.name));
      ctx.refresh();
    }) }, icon(kind === 'movies' ? 'tofilms' : 'toshows'));
  const all = [...(places.movies || []).map((l) => go('movies', l)), ...(places.shows || []).map((l) => go('shows', l))];
  return all.length ? h('div', { class: 'rec-move' }, all) : null;
}

/** A finished recording: a press plays it; it can be moved into films or shows, or deleted. */
function madeCard(r, it, places, play, ctx) {
  const sub = `${r.channel_name} · ${fmt.dayName(r.start)}, ${fmt.time(r.start)}`;
  const moves = r.state === 'moved' ? null : moveButtons(r, places, ctx);
  if (r.state === 'moved' && it) {
    // Filed into its show: it plays from there, and its episode page is a press away; it is deleted from the show.
    return h('div', { class: 'rec filed' }, wideCard(it, { play: true, title: r.title, sub, onclick: () => play(it) }),
      h('a', { class: 'sub filed-in', href: `#/item/${it.root_id || it.id}` }, icon('repeat'), it.root_title ? t('In {0}', it.root_title) : t('In its show')));
  }
  if (!it) {
    // Its file is written, and the library has not looked at it yet; or its file is no longer where it was.
    return h('div', { class: 'rec due' }, h('div', { class: 'art' }, h('span', { class: 'rec-what' }, icon(r.missing ? 'unseen' : 'clock'), r.missing ? t('Its file is gone') : t('Nearly there'))),
      h('div', { class: 'title' }, r.title), h('div', { class: 'sub' }, sub), h('div', { class: 'rec-acts' }, moves, removeButton(r, ctx)));
  }
  return h('div', { class: 'rec' }, wideCard(it, { play: true, title: r.title, sub, onclick: () => play(it) }),
    r.note ? h('div', { class: 'sub warn', title: noted(r.note) }, noted(r.note)) : null, removeButton(r, ctx), moves);
}

/** A recording on its way into a library of films or of shows. */
function movingCard(r) {
  return h('div', { class: 'rec going moving' },
    h('div', { class: 'art' }, channelLogo({ name: r.channel_name, logo: r.logo }), h('span', { class: 'rec-what' }, icon('fetch'), t('Moving to {0}', r.note || ''))),
    h('div', { class: 'title' }, r.title), h('div', { class: 'sub' }, `${r.channel_name} · ${when(r)}`));
}

/** A recording that could not be made: why, and dismissed at a press. */
function failedCard(r, ctx) {
  return h('div', { class: 'rec due failed' },
    h('div', { class: 'art' }, channelLogo({ name: r.channel_name, logo: r.logo }), h('span', { class: 'rec-what' }, icon('close'), t('Not recorded'))),
    h('div', { class: 'title' }, r.title), h('div', { class: 'sub' }, `${r.channel_name} · ${when(r)}`),
    r.note ? h('div', { class: 'sub warn', title: noted(r.note) }, noted(r.note)) : null,
    live.can_manage ? h('div', { class: 'rec-acts' }, h('button', { class: 'btn small quiet', type: 'button',
      onclick: (e) => run(e.currentTarget, async () => { await api.del(`/live/recordings/${r.id}`); ctx.refresh(); }) }, t('Dismiss'))) : null);
}

/** What was recorded and what is to be, and the library's other files of recordings, as cards in that order. */
async function recordingCards(ctx) {
  const lib = live.recordings_library;
  const [told, items] = await Promise.all([api.get('/live/recordings'),
    lib ? api.get(`/items${api.query({ library: lib, kind: 'video', sort: 'added', order: 'desc', limit: 500 })}`).catch(() => ({ items: [] })) : { items: [] }]);
  setClock(told.at);
  const recs = told.recordings || [];
  const byId = new Map(items.items.map((it) => [it.id, it]));
  // A series' recordings filed into their show are shown here too, the newest few, playing from the show.
  const filed = recs.filter((r) => r.state === 'moved' && r.series && r.item && !r.missing).sort((a, b) => b.start - a.start).slice(0, 24);
  const filedItems = await Promise.all(filed.map((r) => api.get(`/items/${r.item}`).catch(() => null)));
  filed.forEach((r, i) => { if (filedItems[i]) byId.set(r.item, filedItems[i]); });
  const made = [...recs.filter((r) => r.state === 'recorded'), ...filed.filter((r) => byId.has(r.item))].sort((a, b) => b.start - a.start);
  const mine = new Set(made.map((r) => r.item).filter(Boolean));
  const play = (it) => { stopMusic(); playItem(it, { onClose: ctx.refresh }).catch(playError); };
  const going = recs.filter((r) => ['recording', 'saving'].includes(r.state));
  const due = recs.filter((r) => r.state === 'scheduled');
  const moving = recs.filter((r) => r.state === 'moving');
  return {
    told, going, due, made, moving,
    others: items.items.filter((it) => !mine.has(it.id)),
    failed: recs.filter((r) => r.state === 'failed'),
    made_cards: () => made.map((r) => madeCard(r, byId.get(r.item), told.move_to, play, ctx)),
    other_cards: (others) => others.map((it) => wideCard(it, { play: true, onclick: () => play(it) })),
    // Whether anything moves on by itself soon: something being recorded or moved, due within a minute and a half,
    // or written and not yet seen by the scan.
    soon: () => going.length > 0 || moving.length > 0 || due.some((r) => r.start - (told.lead || 0) - serverNow() < 90) || made.some((r) => !r.item && !r.missing),
  };
}

// ───────────────────────────── recorded every week ─────────────────────────────

/** A rule that records a programme every week: when, what is next, and a warning when the guide does not have it. */
function seriesCard(r, ctx) {
  const next = r.upcoming && r.upcoming[0];
  const lines = [h('div', { class: 'sub' }, `${r.channel_name} · ${seriesWhen(r)}`)];
  if (r.channel_gone) lines.push(h('div', { class: 'sub warn' }, t('Its channel is no longer in the playlist.')));
  else if (r.missing) lines.push(h('div', { class: 'sub warn' }, t('Not in the guide for {0}. It may have moved or be off that week.', `${fmt.dayName(r.missing)}, ${fmt.time(r.missing)}`)));
  if (next) lines.push(h('div', { class: 'sub' }, t('Next: {0}', `${fmt.dayName(next.start)}, ${span(next)}`)));
  else if (!r.missing && !r.channel_gone) lines.push(h('div', { class: 'sub' }, t('Not in the guide yet')));
  const acts = live.can_manage ? h('div', { class: 'rec-acts' }, h('button', { class: 'btn small quiet', type: 'button', onclick: async (e) => {
    if (!await confirmDialog(t('Stop recording it every week?'), t('“{0}” is no longer recorded every week. What was recorded stays.', r.title), t('Stop'), true)) return;
    await run(e.currentTarget, async () => { await api.del(`/live/series/${r.id}`); toast(t('It will not be recorded every week.')); ctx.refresh(); });
  } }, icon('close'), t('Stop'))) : null;
  const art = h('div', { class: 'art' }, channelLogo({ name: r.channel_name, logo: r.logo }),
    h('span', { class: 'rec-what' }, icon(r.missing || r.channel_gone ? 'unseen' : 'repeat'), r.missing || r.channel_gone ? t('Not found') : t('Every week')));
  const target = next ? `#/live/channel/${next.channel}${api.query({ day: dayKey(new Date(next.start * 1000)), at: next.start })}` : r.show ? `#/item/${r.show}` : null;
  return h('div', { class: `rec due series${r.missing || r.channel_gone ? ' warned' : ''}` },
    target ? h('a', { href: target, class: 'plain' }, art) : art,
    h('div', { class: 'title' }, r.title), ...lines,
    r.recorded ? h('div', { class: 'sub' }, r.show ? h('a', { href: `#/item/${r.show}` }, tn(r.recorded, '{0} recorded', '{0} recorded')) : tn(r.recorded, '{0} recorded', '{0} recorded')) : null,
    acts);
}

/** The programmes recorded every week, those the guide does not have where they were due first. */
async function seriesRow(ctx) {
  let told;
  try { told = await api.get('/live/series'); } catch { return null; }
  const rules = (told.series || []).slice().sort((a, b) => (!!b.missing - !!a.missing) || ((a.upcoming[0]?.start || 9e12) - (b.upcoming[0]?.start || 9e12)));
  if (!rules.length) return null;
  const missing = rules.filter((r) => r.missing || r.channel_gone);
  return h('section', { class: 'row series-row' },
    h('div', { class: 'row-head' }, h('h2', {}, t('Every week'), h('span', { class: 'count' }, String(rules.length)))),
    missing.length ? h('p', { class: 'note warn' }, tn(missing.length, '{0} programme recorded every week is not in the guide where it was due.', '{0} programmes recorded every week are not in the guide where they were due.')) : null,
    h('div', { class: 'scroller' }, rules.map((r) => seriesCard(r, ctx))));
}

/**
 * The Live TV page's first row: what is being recorded, what is due (greyed, its name and time only), then what was
 * recorded, newest first, a press away from playing and from being moved into films or shows. It follows along by
 * itself while anything changes, without the page around it being drawn again.
 */
async function recordingsRow(ctx) {
  const box = h('section', { class: 'row recordings' });
  const paint = async () => {
    let c;
    try { c = await recordingCards(ctx); } catch { return false; }
    const cards = [...c.going.map((r) => dueCard(r, ctx)), ...c.moving.map(movingCard), ...c.due.map((r) => dueCard(r, ctx)),
      ...c.made_cards(), ...c.other_cards(c.others), ...c.failed.map((r) => failedCard(r, ctx))];
    if (!cards.length) {
      box.replaceChildren();
      box.hidden = true;
    } else {
      box.hidden = false;
      box.replaceChildren(
        h('div', { class: 'row-head' }, h('h2', {}, t('Recordings'), h('span', { class: 'count' }, String(c.made.length + c.others.length))),
          live.recordings_library ? h('a', { class: 'all', href: `#/library/${live.recordings_library}`, 'data-nav': 'skip' }, t('All')) : null),
        h('div', { class: 'scroller' }, cards));
    }
    if (c.going.length || c.moving.length || c.due.length || c.soon()) ctx.later(paint, c.soon() ? 3000 : 30000);
    return cards.length > 0;
  };
  return (await paint()) ? box : null;
}

export async function recordedView(ctx, libraryId) {
  await loadLive();
  ctx.tab('live');
  const lib = ctx.libraries.find((l) => String(l.id) === String(libraryId));
  const c = await recordingCards(ctx);
  const page = h('div', { class: 'page live recorded' });
  page.append(h('div', { class: 'page-head' }, h('h1', {}, lib ? recordedName(lib) : t('Recorded'), h('span', { class: 'count' }, String(c.made.length + c.others.length))),
    live.channels ? h('a', { class: 'btn quiet', href: '#/live' }, icon('aerial'), t('Live TV')) : null));
  if (!c.told.recordings.length && !c.others.length) {
    page.append(h('p', { class: 'lede' }, t('Nothing is recorded yet. Open a channel’s schedule and press Record on a programme: it is kept here once it has been on.')));
    return page;
  }
  const shelf = (title, count, cards) => h('section', { class: 'shelf' }, title ? h('h2', {}, title, h('span', { class: 'count' }, String(count))) : null, h('div', { class: 'grid wide' }, cards));
  const weekly = await seriesRow(ctx);
  if (weekly) page.append(weekly);
  if (c.going.length || c.moving.length) page.append(shelf(t('Being recorded'), c.going.length + c.moving.length, [...c.going.map((r) => dueCard(r, ctx)), ...c.moving.map(movingCard)]));
  if (c.due.length) page.append(shelf(t('Coming up'), c.due.length, c.due.map((r) => dueCard(r, ctx))));
  if (c.made.length) page.append(shelf(c.going.length || c.due.length ? t('Recorded') : '', c.made.length, c.made_cards()));
  if (c.others.length) page.append(shelf(t('Also in this folder'), c.others.length, c.other_cards(c.others)));
  if (c.failed.length) page.append(shelf(t('Not recorded'), c.failed.length, c.failed.map((r) => failedCard(r, ctx))));
  if (live.can_manage && c.told.free_bytes) page.append(h('p', { class: 'hint rec-room' }, t`${fmt.bytes(c.told.free_bytes)} free where recordings are kept.`));
  // What is in progress moves on by itself; what is due starts by itself.
  if (c.going.length || c.moving.length || c.due.length || c.soon()) ctx.later(() => ctx.refresh(), c.soon() ? 3000 : 30000);
  return page;
}

/**
 * A show's airings to come on television, greyed: the channel, when, and whether it will be recorded; a press opens
 * the channel's schedule at that airing, to watch it there when it is on.
 */
export function airingCards(airings) {
  return airings.map((a) => {
    const rec = a.recording && a.recording.state;
    return h('a', { class: 'rec due airing', href: `#/live/channel/${a.channel}${api.query({ day: dayKey(new Date(a.start * 1000)), at: a.start })}` },
      h('div', { class: 'art' }, channelLogo({ name: a.channel_name, logo: `/api/v1/live/channels/${a.channel}/logo` }),
        h('span', { class: 'rec-what' }, icon(rec ? 'check' : 'aerial'), rec === 'recording' ? t('Recording') : rec ? t('Will be recorded') : t('On air'))),
      h('div', { class: 'title' }, a.subtitle || a.title),
      h('div', { class: 'sub' }, `${a.channel_name} · ${fmt.dayName(a.start)}, ${span(a)}`));
  });
}
