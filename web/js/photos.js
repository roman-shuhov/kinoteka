// Photo grid ("contact sheet") and the full-screen viewer.

import { h, icon, fmt, img } from './ui.js';
import { openOverlay } from './overlay.js';
import { playItem, playError } from './player.js';
import { t } from './i18n.js';

/** Justified rows of thumbnails; every tile opens the viewer at that item. */
export function contactSheet(items, all) {
  return h('div', { class: 'sheet' }, items.map((it) => shot(it, all || items)));
}

export function shot(it, all) {
  const ratio = it.width && it.height ? Math.max(0.5, Math.min(2.4, it.width / it.height)) : 1.5;
  const label = it.kind === 'video' ? t`Video, ${fmt.clock(it.duration)}` : it.title;
  return h('button', {
    class: 'shot', type: 'button', 'aria-label': label, style: { aspectRatio: String(ratio), flexGrow: String(ratio) },
    onclick: () => openViewer(all, all.indexOf(it)),
  },
    img(it.images.thumb, { widths: [320, 480], sizes: '(max-width: 700px) 45vw, 20vw' }),
    it.kind === 'video' ? h('span', { class: 'dur' }, icon('play'), fmt.clock(it.duration)) : null);
}

export function openViewer(items, start) {
  let index = Math.max(0, start);
  const stage = h('div', { class: 'stage' });
  const name = h('b', {});
  const when = h('span', {});
  const original = h('a', { class: 'btn small quiet', target: '_blank', rel: 'noopener' }, t('Full size'));
  const prev = h('button', { class: 'icon-btn side prev', type: 'button', 'aria-label': t('Previous'), onclick: () => go(-1) }, icon('back'));
  const next = h('button', { class: 'icon-btn side next', type: 'button', 'aria-label': t('Next'), onclick: () => go(1) }, icon('next'));
  const root = h('div', { class: 'viewer' },
    stage,
    h('div', { class: 'bar' },
      h('button', { class: 'icon-btn', type: 'button', 'aria-label': t('Close'), onclick: () => close() }, icon('close')),
      h('div', { class: 'where' }, name, when),
      original),
    prev, next);

  function show() {
    const it = items[index];
    name.textContent = it.title;
    when.textContent = t`${it.taken_at ? fmt.dateTime(it.taken_at) : ''}   ${index + 1} of ${items.length}`;
    prev.hidden = index === 0;
    next.hidden = index === items.length - 1;
    if (it.kind === 'video') {
      original.hidden = true;
      stage.replaceChildren(h('button', {
        class: 'shot', type: 'button', 'aria-label': t`Play video, ${fmt.clock(it.duration)}`, style: { height: 'min(70vh, 56vw)', aspectRatio: '16 / 9', flexGrow: '0' },
        onclick: () => playItem(it).catch(playError),
      }, img(it.images.thumb, { widths: [780, 1280], sizes: '90vw', eager: true }), h('span', { class: 'dur' }, icon('play'), fmt.clock(it.duration))));
    } else {
      original.hidden = false;
      original.href = `/api/v1/items/${it.id}/photo?w=0`;
      const big = h('img', { src: `/api/v1/items/${it.id}/photo?w=${innerWidth * devicePixelRatio > 2000 ? 3840 : 1920}`, alt: it.title });
      stage.replaceChildren(big);
      // Warm the neighbours so paging feels instant.
      for (const n of [items[index + 1], items[index - 1]]) {
        if (n && n.kind === 'photo') new Image().src = `/api/v1/items/${n.id}/photo?w=${innerWidth * devicePixelRatio > 2000 ? 3840 : 1920}`;
      }
    }
  }
  function go(delta) {
    const to = index + delta;
    if (to < 0 || to >= items.length) return;
    index = to;
    show();
  }
  function onKey(e) {
    if (document.querySelector('.player')) return;
    if (e.key === 'ArrowRight') go(1);
    else if (e.key === 'ArrowLeft') go(-1);
    else if (['Escape', 'Backspace', 'BrowserBack', 'GoBack'].includes(e.key)) close();
    else return;
    e.preventDefault();
    e.stopPropagation();
  }
  // Swipe left and right on touch screens.
  let downX = null;
  root.addEventListener('pointerdown', (e) => { downX = e.pointerType === 'mouse' ? null : e.clientX; });
  root.addEventListener('pointerup', (e) => {
    if (downX === null) return;
    const dx = e.clientX - downX;
    downX = null;
    if (Math.abs(dx) > 60) go(dx < 0 ? 1 : -1);
  });

  document.addEventListener('keydown', onKey, true);
  const close = openOverlay(root, () => document.removeEventListener('keydown', onKey, true));
  show();
  root.querySelector('.bar .icon-btn').focus({ preventScroll: true });
}

/** Groups a time-ordered list into days. */
export function groupByDay(items) {
  const days = [];
  for (const it of items) {
    const key = it.taken_at ? Math.floor(it.taken_at / 86400) : -1;
    const last = days[days.length - 1];
    if (last && last.key === key) last.items.push(it);
    else days.push({ key, items: [it] });
  }
  return days;
}
