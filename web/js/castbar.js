// While a television plays something from this server, a bar at the foot of every page says what plays where,
// with pause and stop, and where the film is with a bar to take it anywhere (thirty seconds back or on beside it):
// the film plays on when the player is closed, or the phone that started it sleeps.

import { api } from './api.js';
import { h, icon, fmt, toast, dialog } from './ui.js';
import { t } from './i18n.js';
import { picture } from './flow.js';

export const LIVE = ['starting', 'buffering', 'playing', 'paused'];
let bar = null;
let timer = 0;
let ticker = 0;
/** The television whose bar a finger (or the mouse) holds: what it says meanwhile does not move the thumb. */
let held = null;
/** What each television said last: `at` (seconds), heard `when`, its `state`; and a place just asked for. */
const heard = new Map();
/** The rows on the bar, by television: its bar, its two times, and the television as last heard. */
const rows = new Map();

/**
 * The televisions the server knows, or null when it does not answer. The server starts looking when first asked,
 * so when it knows none yet it is asked again a moment later: what answers by then is listed too.
 */
export async function findTelevisions() {
  const ask = () => api.get('/cast').catch(() => null);
  let list = await ask();
  if (list && !list.tvs.length && !list.search_failed) {
    await new Promise((r) => setTimeout(r, 1500));
    list = await ask();
  }
  return list;
}

/**
 * A button that plays on a television: `on(tv)` starts it there, from where it was left, and the player is then its
 * remote. The button comes once the server knows a television: with one, a press plays there; with several, the
 * press asks which.
 */
export function televisionButton(on) {
  const slot = h('span', { hidden: true });
  findTelevisions().then((list) => {
    const tvs = (list && list.tvs) || [];
    if (!tvs.length) return;
    const one = tvs.length === 1 ? tvs[0] : null;
    slot.replaceWith(h('button', {
      class: 'btn', type: 'button', title: one ? t`Play on ${one.name}` : t('Play on a television'),
      onclick: () => (one ? on(one) : chooseTv(tvs).then((tv) => tv && on(tv))),
    }, icon('tv'), one ? one.name : t('On TV')));
  });
  return slot;
}

/**
 * A button that sends one of the server's own short videos, by the address it is played from, to a television:
 * a video of a collection's page, the trailer the calendar pulled for a title. The bar at the foot of the page is
 * its remote from then on. `sent(tv)` runs once the television has it.
 */
export function clipOnTelevision(address, sent) {
  return televisionButton(async (tv) => {
    try {
      await api.post('/cast/play', { tv: tv.id, clip: address });
    } catch (e) {
      toast(e.message, 'error');
      return;
    }
    toast(t`Playing on ${tv.name}`);
    if (sent) sent(tv);
    setTimeout(refreshTelevisions, 300);
  });
}

function chooseTv(tvs) {
  return dialog(t('Play on'), (close) => ({
    body: h('div', { class: 'tv-choice' }, tvs.map((tv) => h('button', { class: 'btn', type: 'button', onclick: () => close(tv) },
      icon('tv'), h('span', { class: 'grow' }, tv.name), h('small', {}, tv.model || tv.address)))),
  }));
}

export function watchTelevisions() {
  refreshTelevisions();
  document.addEventListener('visibilitychange', () => { if (!document.hidden) refreshTelevisions(); });
}

function hide() {
  if (bar) bar.hidden = true;
  document.body.classList.remove('has-castbar');
  clearInterval(ticker);
  ticker = 0;
  held = null;
}

function hear(tv) {
  const p = tv.playing;
  const was = heard.get(tv.id);
  const at = p.position || 0;
  if (!was || was.at !== at || was.state !== p.state) heard.set(tv.id, { ...was, at, when: performance.now(), state: p.state });
}

/**
 * Where the film is now on a television. It says so every second or two; in between, a film that plays is counted on
 * here, so the bar moves on smoothly. A place just asked for shows at once, until the television's word comes back
 * near it (or six seconds pass, should it not).
 */
function place(tv) {
  const p = tv.playing;
  const now = performance.now();
  const s = heard.get(tv.id) || { at: p.position || 0, when: now };
  const moving = p.state === 'playing';
  let at = s.at + (moving ? (now - s.when) / 1000 : 0);
  if (s.asked != null && now - s.askedWhen < 6000) {
    const wanted = s.asked + (moving ? (now - s.askedWhen) / 1000 : 0);
    if (!(s.when > s.askedWhen && Math.abs(at - wanted) < 4)) at = wanted;
  }
  return Math.max(0, p.duration ? Math.min(p.duration, at) : at);
}

function tick() {
  for (const [id, r] of rows) {
    if (held === id) continue;
    const at = place(r.tv);
    r.range.value = String(Math.round(at));
    r.elapsed.textContent = fmt.clock(at);
    r.left.textContent = `−${fmt.clock(Math.max(0, (r.tv.playing.duration || 0) - at))}`;
  }
}

/** Looks again at what the televisions play. Polls while something does; the player, while open, is the remote instead. */
export async function refreshTelevisions() {
  clearTimeout(timer);
  if (document.querySelector('.player')) { hide(); return; }
  let list;
  try {
    list = await api.get('/cast');
  } catch {
    return;
  }
  if (document.querySelector('.player')) { hide(); return; }
  const live = list.tvs.filter((tv) => tv.playing && LIVE.includes(tv.playing.state));
  if (!live.length) { hide(); return; }
  live.forEach(hear);
  // A bar held is not drawn again under the finger: what the televisions said is kept for when it is let go.
  if (!held || !live.some((tv) => tv.id === held)) paint(live);
  timer = setTimeout(refreshTelevisions, 2000);
}

async function order(tv, action, position) {
  if (action === 'seek') {
    heard.set(tv.id, { ...heard.get(tv.id), asked: position, askedWhen: performance.now() });
    tick();
  }
  try {
    await api.post('/cast/control', action === 'seek' ? { tv: tv.id, action, position } : { tv: tv.id, action });
  } catch (e) {
    toast(e.message, 'error');
  }
  setTimeout(refreshTelevisions, action === 'stop' ? 600 : 250);
}

/** Where the film is on a television, and a bar to take it anywhere: drag and let go, and the television goes there. */
function seekRow(tv) {
  const p = tv.playing;
  const length = p.duration || 0;
  const at = place(tv);
  const elapsed = h('span', {}, fmt.clock(at));
  const left = h('span', {}, `−${fmt.clock(Math.max(0, length - at))}`);
  const range = h('input', { type: 'range', class: 'cast-seek', min: '0', max: String(Math.max(1, Math.round(length))), step: '1',
    value: String(Math.round(at)), 'aria-label': t`Place in the film on ${tv.name}` });
  const still = !length || p.state === 'starting';
  range.disabled = still;
  range.addEventListener('pointerdown', () => { held = tv.id; });
  range.addEventListener('pointercancel', () => { held = null; });
  range.addEventListener('input', () => {
    held = tv.id;
    const v = Number(range.value);
    elapsed.textContent = fmt.clock(v);
    left.textContent = `−${fmt.clock(Math.max(0, length - v))}`;
  });
  range.addEventListener('change', () => {
    held = null;
    order(tv, 'seek', Number(range.value));
  });
  rows.set(tv.id, { range, elapsed, left, tv });
  const back = h('button', { class: 'icon-btn', type: 'button', 'aria-label': t('Back 30 seconds'),
    onclick: () => order(tv, 'seek', Math.max(0, place(tv) - 30)) }, icon('back10'));
  const on = h('button', { class: 'icon-btn', type: 'button', 'aria-label': t('Forward 30 seconds'),
    onclick: () => order(tv, 'seek', Math.min(Math.max(0, length - 1), place(tv) + 30)) }, icon('fwd10'));
  back.disabled = still;
  on.disabled = still;
  return h('div', { class: 'cast-seek-row' }, back, h('div', { class: 'cast-place' }, range, h('div', { class: 'cast-times' }, elapsed, left)), on);
}

function paint(live) {
  if (!bar) {
    bar = h('div', { class: 'castbar', role: 'region', 'aria-label': t('Playing on a television') });
    document.body.append(bar);
  }
  rows.clear();
  bar.replaceChildren(...live.map((tv) => {
    const p = tv.playing;
    const going = p.state !== 'paused';
    // Where what plays has its page: a film of the provider's library in the Online tab, a channel by its schedule,
    // a video of a collection's page on that page, a trailer of the calendar in the calendar.
    const own = /\/collections\/(\d+)\/media\//.exec(p.clip || '');
    const page = p.portal ? `#/online/item/${p.portal}` : p.channel ? `#/live/channel/${p.channel}`
      : own ? `#/collection/${own[1]}` : p.clip ? '#/calendar' : `#/item/${p.item}`;
    const where = { starting: t`Starting on ${tv.name}`, buffering: t`Loading on ${tv.name}`, paused: t`Paused on ${tv.name}` }[p.state] || t`On ${tv.name}`;
    // The picture that goes out, and how fast it goes now: the rest is on the remote, in the player.
    const travels = [picture(p), p.flow && p.flow.kbps ? fmt.rate(p.flow.kbps) : ''].filter(Boolean).join(' · ');
    return h('div', { class: 'cast-row' },
      icon('tv'),
      h('div', { class: 'what' }, h('a', { href: page }, p.title),
        h('span', {}, where),
        travels ? h('span', { class: 'travels' }, travels) : null),
      h('button', { class: 'icon-btn', type: 'button', 'aria-label': going ? t`Pause on ${tv.name}` : t`Play on ${tv.name}`, onclick: () => order(tv, going ? 'pause' : 'play') },
        icon(going ? 'pause' : 'play')),
      h('button', { class: 'btn quiet', type: 'button', onclick: () => order(tv, 'stop') }, t('Stop')),
      // A channel plays as it comes: there is no place in it to go to.
      p.live ? null : seekRow(tv));
  }));
  bar.hidden = false;
  document.body.classList.add('has-castbar');
  if (!ticker) ticker = setInterval(tick, 500);
}
