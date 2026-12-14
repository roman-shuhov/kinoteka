// The parts of a collection's page that are about a studio or a person: who they are, their photos, and the videos
// about them (trailers of their films the library lacks, interviews, documentaries), each played as it is.

import { api } from './api.js';
import { h, icon, fmt, img, wideCard, toast, run, confirmDialog } from './ui.js';
import { openOverlay } from './overlay.js';
import { who } from './auth.js';
import { stopMusic } from './music.js';
import { t, tn, tServer } from './i18n.js';

/** The kinds of collection that are about someone, with a page of their own. */
export const ABOUT_SOMEONE = ['studio', 'director', 'actor'];

const lang = () => document.documentElement.lang || navigator.language || 'en';

/** A TMDB date, "1941-01-05", as the reader writes dates; noon, so that no time zone moves it to the day before. */
function day(date) {
  return date ? fmt.date(Date.parse(`${date}T12:00:00`) / 1000) : null;
}

function country(code) {
  try {
    return new Intl.DisplayNames([lang()], { type: 'region' }).of(code);
  } catch {
    return code;
  }
}

/** Facts about a person or studio for the top of the page. */
export function subjectFacts(s) {
  if (!s) return [];
  const f = s.facts || {};
  if (s.kind === 'person') {
    let age = null;
    if (f.born) {
      const end = f.died ? new Date(`${f.died}T12:00:00`) : new Date();
      const born = new Date(`${f.born}T12:00:00`);
      age = end.getFullYear() - born.getFullYear() - (end < new Date(end.getFullYear(), born.getMonth(), born.getDate()) ? 1 : 0);
    }
    return [
      [t('Born'), f.born ? (f.died ? day(f.born) : t('{0}, aged {1}', day(f.born), age)) : null],
      [t('Died'), f.died ? t('{0}, aged {1}', day(f.died), age) : null],
      [t('Birthplace'), f.birthplace || null],
    ];
  }
  return [[t('Based in'), f.headquarters || null], [t('Country'), f.country ? country(f.country) : null]];
}

/** A long life or story, a few lines of it until "More" is pressed. */
export function overviewText(text) {
  if (!text) return null;
  const paragraphs = text.split(/\n\s*\n|\r\n\s*\r\n/).map((p) => p.trim()).filter(Boolean);
  const body = h('div', { class: 'overview long clamped' }, paragraphs.map((p) => h('p', {}, p)));
  if (text.length < 420) {
    body.classList.remove('clamped');
    return body;
  }
  const more = h('button', { class: 'btn small quiet more-text', type: 'button', 'aria-expanded': 'false', onclick: () => {
    const open = body.classList.toggle('clamped') === false;
    more.setAttribute('aria-expanded', String(open));
    more.textContent = open ? t('Less') : t('More');
  } }, t('More'));
  return h('div', {}, body, more);
}

/** What else is known: other names, what they are known for, a homepage, a studio's parent and logo. */
export function aboutSection(c) {
  const s = c.subject;
  if (!s) return null;
  const f = s.facts || {};
  const known = { Acting: t('Acting'), Directing: t('Directing'), Writing: t('Writing'), Production: t('Production') };
  const rows = [
    [t('Known for'), f.known_for ? known[f.known_for] || f.known_for : null],
    [t('Also known as'), f.also_known_as && f.also_known_as.length ? f.also_known_as.join(', ') : null],
    [t('Part of'), f.parent || null],
    [t('Website'), f.homepage ? h('a', { href: f.homepage, target: '_blank', rel: 'noopener noreferrer' }, f.homepage.replace(/^https?:\/\/(www\.)?/, '').replace(/\/$/, '')) : null],
  ].filter(([, v]) => v);
  // The logo stands at the top of the page, except on a phone, where the top has no room for it.
  const logo = s.kind === 'company' && s.image ? h('div', { class: 'logo-plate big narrow-only' }, h('img', { src: `${s.image}?w=500`, alt: s.name })) : null;
  if (!rows.length && !logo) return null;
  if (!rows.length && window.matchMedia('(min-width: 701px)').matches) return null;
  return h('section', { class: 'section about' }, h('h2', {}, s.kind === 'company' ? t('About the studio') : t('About')),
    h('div', { class: 'about-body' }, logo,
      rows.length ? h('table', { class: 'spec' }, h('tbody', {}, rows.map(([k, v]) => h('tr', {}, h('th', { scope: 'row' }, k), h('td', {}, v))))) : null));
}

/** A person's photos or a studio's logos; a tap shows them large. */
export function photosSection(c) {
  const photos = c.photos || [];
  if (!photos.length) return null;
  const logos = photos.every((p) => p.kind === 'logo');
  return h('section', { class: 'section flush' }, h('h2', {}, logos ? t('Logos') : t('Photos')),
    h('div', { class: 'scroller photos-strip' }, photos.map((p, i) => h('button', {
      class: logos ? 'logo-plate' : 'portrait', type: 'button', 'aria-label': t('Show larger'), onclick: () => showPictures(photos, i, c.name),
    }, logos ? h('img', { src: `${p.url}?w=500`, alt: '', loading: 'lazy' }) : img(p.url, { widths: [240, 500], sizes: '10rem' })))));
}

function showPictures(list, start, name) {
  let index = start;
  const stage = h('div', { class: 'stage' });
  const where = h('span', {});
  const prev = h('button', { class: 'icon-btn side prev', type: 'button', 'aria-label': t('Previous'), onclick: () => go(-1) }, icon('back'));
  const next = h('button', { class: 'icon-btn side next', type: 'button', 'aria-label': t('Next'), onclick: () => go(1) }, icon('next'));
  const root = h('div', { class: `viewer${list[0].kind === 'logo' ? ' logos' : ''}` }, stage,
    h('div', { class: 'bar' }, h('button', { class: 'icon-btn', type: 'button', 'aria-label': t('Close'), onclick: () => close() }, icon('close')),
      h('div', { class: 'where' }, h('b', {}, name), where)),
    prev, next);
  const show = () => {
    const p = list[index];
    stage.replaceChildren(h('img', { src: `${p.url}?w=${p.kind === 'logo' ? 500 : 1280}`, alt: '' }));
    where.textContent = list.length > 1 ? t('{0} of {1}', index + 1, list.length) : '';
    prev.hidden = index === 0;
    next.hidden = index === list.length - 1;
  };
  const go = (d) => {
    if (index + d < 0 || index + d >= list.length) return;
    index += d;
    show();
  };
  const onKey = (e) => {
    if (e.key === 'ArrowRight') go(1);
    else if (e.key === 'ArrowLeft') go(-1);
    else if (['Escape', 'Backspace', 'BrowserBack', 'GoBack'].includes(e.key)) close();
    else return;
    e.preventDefault();
    e.stopPropagation();
  };
  document.addEventListener('keydown', onKey, true);
  const close = openOverlay(root, () => document.removeEventListener('keydown', onKey, true));
  show();
  root.querySelector('.bar .icon-btn').focus({ preventScroll: true });
}

const WHAT = () => ({ trailer: t('Trailer'), interview: t('Interview'), documentary: t('Documentary') });

/** Trailers of their films the library lacks, interviews and documentaries about them. */
export function videosSection(c, ctx) {
  const videos = c.extras || [];
  if (!videos.length) return null;
  const what = WHAT();
  return h('section', { class: 'section flush' }, h('h2', {}, t('Videos'), h('span', { class: 'count' }, String(videos.length))),
    h('div', { class: 'scroller' }, videos.map((v) => {
      const sub = v.what === 'trailer' && v.film ? `${what.trailer}${v.film.year ? `, ${v.film.year}` : ''}` : what[v.what] || v.what;
      const card = wideCard({ id: 0, kind: 'video', title: v.label || sub, images: { thumb: v.frame }, duration: v.duration, state: null, unplayed: null }, {
        title: v.what === 'trailer' && v.film ? v.film.title : v.label || sub, sub, play: true, href: v.url, onclick: () => playClip(v, c.name),
      });
      if (!who.can_manage) return card;
      return h('div', { class: 'with-remove' }, card, h('button', { class: 'btn small quiet', type: 'button', onclick: (e) => run(e.currentTarget, async () => {
        if (!await confirmDialog(t('Remove this video?'), t('It goes from the page, and is not downloaded again.'), t('Remove'), true)) return;
        await api.del(v.url.replace(/^\/api\/v1/, ''));
        toast(t('Removed'));
        ctx.refresh();
      }) }, t('Remove')));
    })));
}

/** Plays one of a page's videos: an MP4 any browser plays as it is. */
export function playClip(v, name) {
  stopMusic();
  const video = h('video', { src: v.url, controls: true, autoplay: true, playsinline: true, preload: 'auto' });
  const root = h('div', { class: 'viewer clip' }, h('div', { class: 'stage' }, video),
    h('div', { class: 'bar' }, h('button', { class: 'icon-btn', type: 'button', 'aria-label': t('Close'), onclick: () => close() }, icon('close')),
      h('div', { class: 'where' }, h('b', {}, v.what === 'trailer' && v.film ? v.film.title : v.label), h('span', {}, name))));
  const onKey = (e) => {
    if (!['Escape', 'Backspace', 'BrowserBack', 'GoBack'].includes(e.key)) return;
    e.preventDefault();
    e.stopPropagation();
    close();
  };
  video.addEventListener('error', () => toast(t('This video could not be played.'), 'error'));
  document.addEventListener('keydown', onKey, true);
  const close = openOverlay(root, () => {
    document.removeEventListener('keydown', onKey, true);
    video.pause();
    video.removeAttribute('src');
    video.load();
  });
}

/** Asks for the page again: who they are, their films, and their theme, trailers and videos. */
export function fetchSubjectButton(c, ctx) {
  if (!who.can_manage) return null;
  return h('button', {
    class: 'btn quiet', type: 'button', title: t('Fetch who they are from TMDB again, with their theme, trailers and videos'),
    onclick: (e) => run(e.currentTarget, async () => {
      const r = await api.post(`/collections/${c.id}/fetch`);
      if (r.note) toast(tServer(r.note), 'error');
      else toast(r.queued ? tn(r.queued, '{0} video is on its way', '{0} videos are on their way') : t('Fetched'));
      ctx.refresh();
    }),
  }, icon('fetch'), c.fetched ? t('Fetch again') : t('Fetch from TMDB'));
}

/** While the page's videos come down: how far along, and the page fills in as they arrive. */
export function downloadsLine(c, ctx) {
  const jobs = c.jobs || [];
  const waiting = jobs.filter((j) => j.state === 'queued' || j.state === 'running');
  if (!waiting.length) return null;
  ctx.later(ctx.refresh, 4000);
  const done = jobs.filter((j) => j.state === 'done').length;
  return h('p', { class: 'status busy downloads' }, h('span', { class: 'dot' }), t('Getting videos: {0} of {1}', done, jobs.length));
}
