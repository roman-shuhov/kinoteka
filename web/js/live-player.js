// Watching a channel: tunes in on the server, which fetches the channel once for everyone watching it, and plays
// the live stream it hands back. One press goes to the next channel, one records what is on.

import { api } from './api.js';
import { h, icon, fmt, toast, run } from './ui.js';
import { openOverlay } from './overlay.js';
import { capabilities } from './player.js';
import { t, tn, tServer } from './i18n.js';
import { picture, gone, wait, distance } from './flow.js';

const STATS = 'player.stats';
function statsWanted() {
  try { return localStorage.getItem(STATS) === '1'; } catch { return false; }
}

let current = null; // one channel at a time

/**
 * Opens the player on a channel. `opts.list` is the channels around it, in the order they were shown: what next
 * and previous step through. `opts.onClose` runs when the player closes.
 */
export async function watchChannel(first, opts = {}) {
  if (current) return;
  const list = (opts.list && opts.list.length ? opts.list : [first]).map((c) => ({ id: c.id, name: c.name }));
  const video = h('video', { playsinline: true, preload: 'auto' });
  const st = { ch: { id: first.id, name: first.name }, info: null, hls: null, closed: false, quality: 'auto', force: false, menu: null, turn: 0, poll: 0, lost: 0,
    // `ahead`: how far the server's clock, which the guide is told by, is ahead of this device's.
    stats: statsWanted(), away: distance(), manage: false, retuned: 0, ahead: 0 };
  const airplay = typeof video.webkitShowPlaybackTargetPicker === 'function';

  // ── chrome ──
  const title = h('b', {});
  const subtitle = h('span', {});
  const mid = h('div', { class: 'p-mid' });
  const bar = h('i', {});
  const progress = h('div', { class: 'live-bar', hidden: true }, bar);
  const time = h('span', { class: 'time' });
  const playBtn = h('button', { class: 'icon-btn', type: 'button', 'aria-label': t('Pause'), onclick: () => toggle() }, icon('pause'));
  const prevBtn = h('button', { class: 'icon-btn', type: 'button', 'aria-label': t('Previous channel'), title: t('Previous channel'), hidden: list.length < 2, onclick: () => step(-1) }, icon('up'));
  const nextBtn = h('button', { class: 'icon-btn', type: 'button', 'aria-label': t('Next channel'), title: t('Next channel'), hidden: list.length < 2, onclick: () => step(1) }, icon('down'));
  const recText = h('span', { class: 'hide-narrow' }, t('Record'));
  const recBtn = h('button', { class: 'text-btn rec-btn', type: 'button', hidden: true, onclick: () => record() }, icon('rec'), recText);
  // The channel's schedule, once the player has closed: going there at once would be undone by the closing.
  const guideBtn = h('button', { class: 'text-btn', type: 'button', onclick: () => { const id = st.ch.id; close(() => { location.hash = `#/live/channel/${id}`; }); } },
    icon('calendar'), h('span', { class: 'hide-narrow' }, t('Schedule')));
  const optionsBtn = h('button', { class: 'icon-btn', type: 'button', 'aria-haspopup': 'true', 'aria-label': t('Quality'), title: t('Quality'), onclick: () => toggleMenu() }, icon('gear'));
  const statsBox = h('div', { class: 'p-stats', hidden: true });
  const root = h('div', { class: 'player live' },
    video,
    h('div', { class: 'chrome' },
      h('div', { class: 'p-top' },
        h('button', { class: 'icon-btn', type: 'button', 'aria-label': t('Close player'), onclick: () => close() }, icon('back')),
        h('div', { class: 'what' }, title, subtitle),
        h('span', { class: 'grow' }),
        h('span', { class: 'on-air' }, h('i', {}), t('Live'))),
      mid,
      h('div', { class: 'p-bottom' },
        progress,
        h('div', { class: 'p-row' }, playBtn, prevBtn, nextBtn, time, h('span', { class: 'grow' }), recBtn, guideBtn, optionsBtn,
          h('button', { class: 'icon-btn', type: 'button', 'aria-label': t('Full screen'), onclick: () => fullscreen() }, icon('full'))))),
    statsBox);

  function notice(heading, text, action) {
    mid.replaceChildren(h('div', { class: 'notice' }, h('b', {}, heading), h('p', {}, text),
      action ? h('button', { class: 'btn primary', type: 'button', onclick: action.run }, action.label) : null));
    root.classList.remove('idle');
  }
  const spinner = (label) => mid.replaceChildren(h('div', { class: 'spinner', role: 'status', 'aria-label': label }));

  // ── what is on ──
  function describe(channel) {
    const ch = channel || st.ch;
    const on = channel && channel.now;
    title.textContent = ch.name;
    subtitle.textContent = on ? `${on.title} · ${fmt.time(on.start)} – ${fmt.time(on.stop)}` : '';
    progress.hidden = !on;
    const at = Date.now() / 1000 + st.ahead;
    if (on) {
      bar.style.width = `${Math.max(0, Math.min(1, (at - on.start) / Math.max(1, on.stop - on.start))) * 100}%`;
      const left = Math.max(0, Math.round((on.stop - at) / 60));
      time.textContent = channel.next ? t('{0} min left, then {1}', left, channel.next.title) : t('{0} min left', left);
    } else {
      time.textContent = '';
    }
    // Recording is the admin's; what the button says follows what is on.
    const r = on && on.recording;
    const going = !!r && ['scheduled', 'recording', 'saving'].includes(r.state);
    recBtn.hidden = !st.manage;
    recBtn.classList.toggle('on', going);
    recBtn.disabled = !!r && r.state === 'saving';
    recText.textContent = going ? (r.state === 'saving' ? t('Saving') : t('Stop recording')) : t('Record');
    recBtn.title = going ? t('Stop recording and keep what there is') : on ? t`Record “${on.title}”` : t('Record this channel');
    if ('mediaSession' in navigator) navigator.mediaSession.metadata = new MediaMetadata({ title: on ? on.title : ch.name, artist: on ? ch.name : '' });
  }

  // ── tuning in ──
  function dropSource() {
    if (st.hls) { st.hls.destroy(); st.hls = null; }
    video.removeAttribute('src');
    video.load();
  }
  /** Leaves the channel on the server; when nobody else watches it, it stops being fetched at once. */
  async function leave() {
    const info = st.info;
    st.info = null;
    clearTimeout(st.poll);
    dropSource();
    if (info && info.play) await api.del(`/live/play/${info.play}`).catch(() => {});
  }

  async function tune(ch, { force = false } = {}) {
    const turn = ++st.turn;
    st.force = force;
    st.ch = { id: ch.id, name: ch.name };
    closeMenu();
    describe(null);
    spinner(t`Tuning in to ${ch.name}`);
    // One channel at a time is fetched for this viewer: the last is let go before the next is asked for.
    await leave();
    if (turn !== st.turn || st.closed) return;
    let info;
    try {
      info = await api.post(`/live/channels/${ch.id}/play`, { caps: capabilities(), quality: st.quality, force_transcode: st.force });
    } catch (e) {
      if (turn !== st.turn || st.closed) return;
      notice(t('This channel cannot be watched'), e.message, { label: t('Try again'), run: () => tune(ch) });
      return;
    }
    if (turn !== st.turn || st.closed) {
      api.del(`/live/play/${info.play}`).catch(() => {});
      return;
    }
    st.info = info;
    st.lost = 0;
    if (info.at) st.ahead = info.at - Date.now() / 1000;
    describe(info.channel);
    if (airplay && video.canPlayType('application/vnd.apple.mpegurl')) {
      // Safari plays the stream by its address, and can hand it to an AirPlay device.
      video.src = info.url;
    } else if (window.Hls && window.Hls.isSupported()) {
      const hls = new window.Hls({ liveSyncDurationCount: 3, liveMaxLatencyDurationCount: 10, maxBufferLength: 20, backBufferLength: 30, manifestLoadingMaxRetry: 6, levelLoadingMaxRetry: 8, fragLoadingMaxRetry: 6 });
      st.hls = hls;
      let recovered = 0;
      hls.on(window.Hls.Events.ERROR, (_e, data) => {
        if (!data.fatal || st.hls !== hls) return;
        if (data.type === window.Hls.ErrorTypes.MEDIA_ERROR && recovered < 2) {
          recovered++;
          hls.recoverMediaError();
        } else if (data.type === window.Hls.ErrorTypes.NETWORK_ERROR && recovered < 3) {
          recovered++;
          hls.startLoad();
        } else if (data.type === window.Hls.ErrorTypes.MEDIA_ERROR && info.transcode && info.transcode.copy && !st.force) {
          // The channel's own picture did not play here after all: have the server convert it.
          tune(ch, { force: true });
        } else {
          stopped();
        }
      });
      hls.loadSource(info.url);
      hls.attachMedia(video);
    } else if (video.canPlayType('application/vnd.apple.mpegurl')) {
      video.src = info.url;
    } else {
      notice(t('This browser cannot play live television'), t('It supports neither HLS streaming nor the means to play it.'));
      return;
    }
    video.play().catch(() => showBigPlay());
    st.poll = setTimeout(status, 2500);
  }
  /** The stream ended under the player: the server says why, if it knows. */
  async function stopped() {
    const info = st.info;
    let why = '';
    try {
      const told = info ? await api.get(`/live/play/${info.play}`) : null;
      if (told && told.error) why = tServer(told.error);
    } catch { /* the viewer is gone on the server: nothing more to say */ }
    if (st.closed) return;
    dropSource();
    notice(t('The channel stopped'), why ? `${why.charAt(0).toUpperCase()}${why.slice(1)}.` : t('The server could not keep the channel going.'), { label: t('Try again'), run: () => tune(st.ch) });
  }

  /** Asks the server how the channel is going, which also tells it someone still watches. */
  async function status() {
    clearTimeout(st.poll);
    const info = st.info;
    if (!info || st.closed) return;
    const asked = performance.now();
    try {
      const told = await api.get(`/live/play/${info.play}`);
      if (st.info !== info || st.closed) return;
      st.away.add(performance.now() - asked);
      st.lost = 0;
      if (told.at) st.ahead = told.at - Date.now() / 1000;
      Object.assign(info, { state: told.state, error: told.error, flow: told.flow, viewers: told.viewers, transcode: told.transcode, source: told.source, qualities: told.qualities });
      if (told.channel) { info.channel = told.channel; describe(told.channel); }
      if (told.state === 'failed') { stopped(); return; }
    } catch (e) {
      if (st.info !== info || st.closed) return;
      if (e.status === 404 && st.retuned < 3) {
        // The server let this viewer go (this device slept, or the server started again): tune in afresh.
        st.retuned++;
        tune(st.ch);
        return;
      }
      if (++st.lost > 5) { stopped(); return; }
    }
    paintStats();
    st.poll = setTimeout(status, document.hidden ? 8000 : 4000);
  }

  // ── recording ──
  async function record() {
    const channel = st.info && st.info.channel;
    if (!channel) return;
    const on = channel.now;
    const r = on && on.recording;
    // The button says at once what was done; the server's own word follows in a moment.
    if (r && r.state === 'recording') {
      await run(recBtn, async () => { await api.post(`/live/recordings/${r.id}/stop`); r.state = 'saving'; toast(t('Stopped. What was recorded is kept.')); });
    } else if (r && r.state === 'scheduled') {
      await run(recBtn, async () => { await api.del(`/live/recordings/${r.id}`); on.recording = null; toast(t('It will not be recorded.')); });
    } else if (on) {
      await run(recBtn, async () => {
        const made = await api.post('/live/recordings', { channel: channel.id });
        on.recording = { id: made.id, state: made.state };
        toast(t('Recording “{0}” until {1}.', on.title, fmt.time(on.stop)));
      });
    } else {
      // Nothing is listed for now: so many minutes of the channel, as chosen.
      toggleMenu(true, 'record');
      return;
    }
    if (st.info && st.info.channel === channel) describe(channel);
    clearTimeout(st.poll);
    st.poll = setTimeout(status, 1500);
  }

  // ── menu ──
  function closeMenu() {
    if (st.menu) { st.menu.remove(); st.menu = null; }
    optionsBtn.setAttribute('aria-expanded', 'false');
    paintStats();
  }
  function toggleMenu(force, kind = 'options') {
    const open = force !== undefined ? force : !st.menu;
    closeMenu();
    if (!open) return;
    const item = (label, checked, fn, small, role = 'menuitemradio') =>
      h('button', { type: 'button', role, 'aria-checked': String(checked), onclick: () => { closeMenu(); fn(); optionsBtn.focus(); } },
        h('span', { class: 'grow' }, label), small ? h('small', { class: 'roomy' }, small) : null);
    const sections = [];
    if (kind === 'record') {
      const lengths = [[30, t('30 minutes')], [60, t('1 hour')], [120, t('2 hours')], [180, t('3 hours')]];
      sections.push(h('h3', {}, t('Record from now')), lengths.map(([minutes, label]) => item(label, false, async () => {
        await run(recBtn, async () => { await api.post('/live/recordings', { channel: st.ch.id, minutes }); toast(t('Recording {0} for {1}.', st.ch.name, label.toLowerCase())); });
      }, '', 'menuitem')));
    } else {
      const info = st.info;
      if (info && info.qualities && info.qualities.length) {
        const now = info.transcode && info.transcode.copy ? t('the channel’s own picture') : t`converting to ${info.transcode ? info.transcode.height : '?'}p`;
        const choose = (q) => { st.quality = q; tune(st.ch); };
        sections.push(h('h3', {}, t`Quality (${now})`), item(t('Automatic'), st.quality === 'auto', () => choose('auto')),
          info.qualities.map((q, i) => item(`${q}p`, st.quality === String(q), () => choose(String(q)), info.quality_kbps && info.quality_kbps[i] ? fmt.rate(info.quality_kbps[i]) : '')));
      }
      sections.push(h('h3', {}, t('How it travels')), item(t('Show the numbers in the corner'), st.stats, () => {
        st.stats = !st.stats;
        try { localStorage.setItem(STATS, st.stats ? '1' : '0'); } catch { /* storage unavailable */ }
        paintStats();
      }, '', 'menuitemcheckbox'));
    }
    st.menu = h('div', { class: 'menu', role: 'menu' }, sections);
    optionsBtn.setAttribute('aria-expanded', 'true');
    root.querySelector('.chrome').append(st.menu);
    paintStats();
    const checked = st.menu.querySelector('[aria-checked="true"]') || st.menu.querySelector('button');
    if (checked) checked.focus();
  }
  function paintStats() {
    const info = st.info;
    const show = st.stats && !st.menu && !!info && !st.closed;
    statsBox.hidden = !show;
    if (!show) return;
    const lines = [picture(info), info.flow ? gone(info.flow) : '',
      [st.away.ms !== null ? t`Server ${wait(st.away.ms)}` : '', info.viewers > 1 ? tn(info.viewers, '{0} viewer', '{0} viewers') : ''].filter(Boolean).join(' · ')];
    statsBox.replaceChildren(...lines.filter(Boolean).map((line) => h('span', {}, line)));
  }

  // ── controls ──
  function showBigPlay() {
    mid.replaceChildren(h('button', { class: 'big', type: 'button', 'aria-label': t('Play'), onclick: () => toggle() }, icon('play')));
  }
  function toggle() {
    if (video.paused) {
      // What was paused has gone by: playing again is the channel as it is now.
      if (st.hls && st.hls.liveSyncPosition && st.hls.liveSyncPosition - video.currentTime > 12) video.currentTime = st.hls.liveSyncPosition;
      video.play().catch(() => {});
    } else {
      video.pause();
    }
  }
  function step(by) {
    if (list.length < 2) return;
    const at = list.findIndex((c) => c.id === st.ch.id);
    tune(list[(Math.max(0, at) + by + list.length) % list.length]);
    wake();
  }
  function fullscreen() {
    if (document.fullscreenElement) document.exitFullscreen();
    else if (root.requestFullscreen) root.requestFullscreen().catch(() => {});
    else if (video.webkitEnterFullscreen) video.webkitEnterFullscreen();
  }

  let idleTimer = 0;
  function wake() {
    root.classList.remove('idle');
    clearTimeout(idleTimer);
    idleTimer = setTimeout(() => { if (!video.paused && !st.menu && !mid.querySelector('.notice')) root.classList.add('idle'); }, 3500);
  }
  root.addEventListener('pointermove', wake);
  root.addEventListener('pointerdown', wake);
  video.addEventListener('click', () => {
    if (st.menu) closeMenu();
    else if (matchMedia('(pointer: coarse)').matches) root.classList.contains('idle') ? wake() : root.classList.add('idle');
    else toggle();
  });
  video.addEventListener('dblclick', fullscreen);

  function onKey(e) {
    if (document.querySelector('dialog[open]')) return;
    const wasIdle = root.classList.contains('idle');
    const inRow = e.target instanceof Element && e.target.closest('.p-row, .menu, .p-top, .notice');
    let handled = true;
    switch (e.key) {
      case ' ': case 'k': case 'MediaPlayPause':
        if (e.key === ' ' && inRow && e.target.tagName === 'BUTTON') { handled = false; break; }
        toggle();
        break;
      case 'Enter':
        if (inRow && !wasIdle) { handled = false; break; }
        wake();
        playBtn.focus();
        break;
      // Up and down the channels, as on a remote, unless a menu or the row of buttons has the arrows.
      case 'ArrowUp': case 'ArrowDown':
        if (st.menu || (inRow && !wasIdle && e.target.closest('.menu'))) { handled = false; break; }
        step(e.key === 'ArrowDown' ? 1 : -1);
        break;
      case 'PageUp': case 'ChannelUp': step(-1); break;
      case 'PageDown': case 'ChannelDown': step(1); break;
      case 'ArrowLeft': case 'ArrowRight':
        if (wasIdle || !root.contains(document.activeElement)) { wake(); playBtn.focus(); } else { handled = false; }
        break;
      case 'f': fullscreen(); break;
      case 'm': video.muted = !video.muted; break;
      case 'i': st.stats = !st.stats; paintStats(); break;
      case 'Escape': case 'Backspace': case 'BrowserBack': case 'GoBack':
        if (st.menu) { closeMenu(); optionsBtn.focus(); } else if (document.fullscreenElement && e.key === 'Escape') handled = false; else close();
        break;
      default: handled = false;
    }
    wake();
    if (handled) { e.preventDefault(); e.stopPropagation(); }
  }

  video.addEventListener('playing', () => {
    mid.replaceChildren();
    playBtn.replaceChildren(icon('pause'));
    playBtn.setAttribute('aria-label', t('Pause'));
    wake();
  });
  video.addEventListener('pause', () => {
    if (st.closed || !st.info) return;
    playBtn.replaceChildren(icon('play'));
    playBtn.setAttribute('aria-label', t('Play'));
    if (video.readyState > 0) showBigPlay();
    root.classList.remove('idle');
  });
  video.addEventListener('waiting', () => { if (!mid.querySelector('.notice')) spinner(t('Loading')); });
  video.addEventListener('canplay', () => { if (mid.querySelector('.spinner')) mid.replaceChildren(); });
  video.addEventListener('error', () => {
    if (st.hls || st.closed || !video.error || !st.info) return;
    if (st.info.transcode && st.info.transcode.copy && !st.force) tune(st.ch, { force: true });
    else stopped();
  });

  // ── lifecycle ──
  function shutdown() {
    if (st.closed) return;
    st.closed = true;
    st.turn++;
    clearTimeout(idleTimer);
    document.removeEventListener('keydown', onKey, true);
    removeEventListener('pagehide', onPageHide);
    if (document.fullscreenElement) document.exitFullscreen().catch(() => {});
    leave();
    current = null;
    if ('mediaSession' in navigator) navigator.mediaSession.metadata = null;
    if (opts.onClose) opts.onClose();
  }
  // The page going away must still let the channel go: a request that outlives the page.
  const onPageHide = () => { if (st.info && st.info.play) fetch(`/api/v1/live/play/${st.info.play}`, { method: 'DELETE', keepalive: true }).catch(() => {}); };
  const close = openOverlay(root, shutdown);
  current = { close };
  document.addEventListener('keydown', onKey, true);
  addEventListener('pagehide', onPageHide);
  if ('mediaSession' in navigator) {
    const set = (name, fn) => { try { navigator.mediaSession.setActionHandler(name, fn); } catch { /* unsupported action */ } };
    set('play', () => video.play());
    set('pause', () => video.pause());
    set('previoustrack', list.length > 1 ? () => step(-1) : null);
    set('nexttrack', list.length > 1 ? () => step(1) : null);
  }
  // Who may record is who manages the server.
  api.get('/live').then((told) => { st.manage = !!told.can_manage && told.enabled !== false; if (st.info) describe(st.info.channel); }).catch(() => {});
  wake();
  playBtn.focus({ preventScroll: true });
  await tune(st.ch);
}
