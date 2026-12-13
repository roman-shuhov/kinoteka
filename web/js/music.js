// Theme music and soundtracks: one audio element for the whole app.

import { h, icon, fmt } from './ui.js';
import { t } from './i18n.js';

const audio = new Audio();
audio.preload = 'none';
let queue = [];
let index = -1;
let fade = 0;
const watchers = new Set();
const tell = () => watchers.forEach((fn) => fn());
['play', 'pause', 'ended', 'timeupdate', 'emptied'].forEach((ev) => audio.addEventListener(ev, tell));
audio.addEventListener('ended', () => {
  if (index >= 0 && index < queue.length - 1) start(index + 1, 1);
  else stopMusic();
});
audio.addEventListener('error', () => { if (index >= 0) stopMusic(); });

// A collection's theme comes with its own address; a title's music is one of its files.
const urlOf = (track) => track.url || `/api/v1/files/${track.id}/stream`;
const nameOf = (track) => (track.extra_type === 'theme' && (!track.label || track.label === 'Theme') ? t('Theme music') : track.label || track.extra_label);

function start(i, volume) {
  clearInterval(fade);
  index = i;
  audio.src = urlOf(queue[i]);
  audio.volume = volume;
  tell();
  return audio.play();
}

/** True while a track is sounding. */
export const musicPlaying = () => index >= 0 && !audio.paused;

export function stopMusic() {
  clearInterval(fade);
  if (index < 0 && audio.paused) return;
  audio.pause();
  audio.removeAttribute('src');
  audio.load();
  index = -1;
  queue = [];
  tell();
}

function toggle(tracks, i) {
  if (queue[index] && queue[index].id === tracks[i].id) {
    if (audio.paused) audio.play().catch(() => {});
    else audio.pause();
    return;
  }
  queue = tracks;
  start(i, 1).catch(() => {});
}

/** Whether to play a title's theme quietly when its page opens. Kept per device. */
export const themePref = {
  get on() { try { return localStorage.getItem('theme-music') === '1'; } catch { return false; } },
  set on(v) { try { localStorage.setItem('theme-music', v ? '1' : '0'); } catch { /* storage unavailable */ } },
};

/** Starts the theme softly, if this device asked for that and the browser allows sound. */
export function playThemeQuietly(tracks) {
  const i = tracks.findIndex((track) => track.extra_type === 'theme');
  if (i < 0 || !themePref.on || (queue[index] && queue[index].id === tracks[i].id)) return;
  queue = [tracks[i]];
  const target = 0.35;
  start(0, 0).then(() => {
    fade = setInterval(() => {
      audio.volume = Math.min(target, audio.volume + 0.025);
      if (audio.volume >= target) clearInterval(fade);
    }, 120);
  }).catch(() => stopMusic()); // browsers refuse sound before the first tap; then stay silent
}

/** The "Music" section of a title page. Returns [element, cleanup]. */
export function musicSection(tracks) {
  if (!tracks.length) return [null, () => {}];
  const rows = tracks.map((track, i) => {
    const glyph = h('span', { class: 'glyph' });
    const bar = h('i');
    const row = h('button', { class: 'track', type: 'button', onclick: () => toggle(tracks, i) },
      glyph,
      h('span', { class: 'what' }, h('b', {}, nameOf(track)),
        h('span', {}, `${track.extra_type === 'theme' ? t('Theme') : t('Soundtrack')}, ${track.pulled ? t('pulled for this title') : t('from your library')}`)),
      h('span', { class: 'len' }, track.duration ? fmt.clock(track.duration) : ''),
      h('span', { class: 'meter' }, bar));
    return { track, row, glyph, bar };
  });
  const paint = () => {
    for (const r of rows) {
      const mine = queue[index] && queue[index].id === r.track.id;
      const playing = mine && !audio.paused;
      r.row.classList.toggle('on', !!mine);
      r.row.setAttribute('aria-pressed', String(playing));
      r.row.setAttribute('aria-label', `${playing ? t('Pause') : t('Play')} ${nameOf(r.track)}`);
      r.glyph.replaceChildren(icon(playing ? 'pause' : mine ? 'play' : 'note'));
      r.bar.style.width = mine && audio.duration ? `${(audio.currentTime / audio.duration) * 100}%` : '0';
    }
  };
  watchers.add(paint);
  paint();
  return [
    h('section', { class: 'section' }, h('h2', {}, t('Music')), h('div', { class: 'tracks' }, rows.map((r) => r.row))),
    () => watchers.delete(paint),
  ];
}

/**
 * One button that plays a theme and pauses it, saying which it will do. Returns [button, cleanup].
 */
export function themeButton(track) {
  const btn = h('button', { class: 'btn', type: 'button', onclick: () => toggle([track], 0) });
  const paint = () => {
    const playing = !!(queue[index] && queue[index].id === track.id && !audio.paused);
    btn.replaceChildren(icon(playing ? 'pause' : 'note'), playing ? t('Pause the theme') : t('Play the theme'));
    btn.setAttribute('aria-pressed', String(playing));
  };
  watchers.add(paint);
  paint();
  return [btn, () => watchers.delete(paint)];
}
