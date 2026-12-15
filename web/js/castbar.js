// While a television plays something from this server, a bar at the foot of every page says what plays where,
// with pause and stop: the film plays on when the player is closed, or the phone that started it sleeps.

import { api } from './api.js';
import { h, icon, fmt, toast } from './ui.js';
import { t } from './i18n.js';
import { picture } from './flow.js';

export const LIVE = ['starting', 'buffering', 'playing', 'paused'];
let bar = null;
let timer = 0;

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

export function watchTelevisions() {
  refreshTelevisions();
  document.addEventListener('visibilitychange', () => { if (!document.hidden) refreshTelevisions(); });
}

function hide() {
  if (bar) bar.hidden = true;
  document.body.classList.remove('has-castbar');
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
  paint(live);
  timer = setTimeout(refreshTelevisions, 2000);
}

async function order(tv, action) {
  try {
    await api.post('/cast/control', { tv: tv.id, action });
  } catch (e) {
    toast(e.message, 'error');
  }
  setTimeout(refreshTelevisions, action === 'stop' ? 600 : 250);
}

function paint(live) {
  if (!bar) {
    bar = h('div', { class: 'castbar', role: 'region', 'aria-label': t('Playing on a television') });
    document.body.append(bar);
  }
  bar.replaceChildren(...live.map((tv) => {
    const p = tv.playing;
    const going = p.state !== 'paused';
    const where = { starting: t`Starting on ${tv.name}`, buffering: t`Loading on ${tv.name}`, paused: t`Paused on ${tv.name}` }[p.state] || t`On ${tv.name}`;
    // The picture that goes out, and how fast it goes now: the rest is on the remote, in the player.
    const travels = [picture(p), p.flow && p.flow.kbps ? fmt.rate(p.flow.kbps) : ''].filter(Boolean).join(' · ');
    return h('div', { class: 'cast-row' },
      icon('tv'),
      h('div', { class: 'what' }, h('a', { href: `#/item/${p.item}` }, p.title),
        h('span', {}, p.duration ? t`${where}, ${fmt.clock(p.position)} of ${fmt.clock(p.duration)}` : where),
        travels ? h('span', { class: 'travels' }, travels) : null),
      h('button', { class: 'icon-btn', type: 'button', 'aria-label': going ? t`Pause on ${tv.name}` : t`Play on ${tv.name}`, onclick: () => order(tv, going ? 'pause' : 'play') },
        icon(going ? 'pause' : 'play')),
      h('button', { class: 'btn quiet', type: 'button', onclick: () => order(tv, 'stop') }, t('Stop')));
  }));
  bar.hidden = false;
  document.body.classList.add('has-castbar');
}
