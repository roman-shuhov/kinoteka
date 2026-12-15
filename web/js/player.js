// The video player: asks the server how to play a file on this device
// (untouched, or as an HLS transcode), then drives a plain <video> element.

import { api } from './api.js';
import { h, icon, fmt, toast } from './ui.js';
import { openOverlay } from './overlay.js';
import { refreshTelevisions, findTelevisions } from './castbar.js';
import { t, tServer } from './i18n.js';

let caps = null;

/** What this browser can play natively; everything else gets transcoded. */
export function capabilities() {
  if (caps) return caps;
  const v = document.createElement('video');
  const can = (type) => v.canPlayType(type) !== '';
  const list = (pairs) => pairs.filter(([, type]) => can(type)).map(([name]) => name);
  const tenBit = can('video/mp4; codecs="hvc1.2.4.L120.90"');
  caps = {
    containers: list([['mp4', 'video/mp4'], ['webm', 'video/webm']]),
    video: list([
      ['h264', 'video/mp4; codecs="avc1.640028"'],
      ['hevc', 'video/mp4; codecs="hvc1.1.6.L120.90"'],
      ['vp9', 'video/webm; codecs="vp9"'],
      ['vp8', 'video/webm; codecs="vp8"'],
      ['av1', 'video/mp4; codecs="av01.0.08M.08"'],
    ]),
    audio: list([
      ['aac', 'audio/mp4; codecs="mp4a.40.2"'],
      ['mp3', 'audio/mpeg'],
      ['opus', 'audio/webm; codecs="opus"'],
      ['vorbis', 'audio/webm; codecs="vorbis"'],
      ['flac', 'audio/flac'],
      ['ac3', 'audio/mp4; codecs="ac-3"'],
      ['eac3', 'audio/mp4; codecs="ec-3"'],
    ]),
    ten_bit: tenBit,
    hdr: tenBit && matchMedia('(dynamic-range: high)').matches,
  };
  return caps;
}

let current = null; // only one player at a time

/**
 * Plays an item. `opts.start` is a position in seconds; without it playback
 * resumes where it stopped. `opts.fileId` picks a version or an extra.
 * `opts.tv`, a television from /cast, plays it there instead: the player opens as its remote.
 */
export async function playItem(item, opts = {}) {
  if (current) return;
  let detail = item.files ? item : await api.get(`/items/${item.id}`);
  let file = (opts.fileId && [...detail.files, ...(detail.extras || [])].find((f) => f.id === opts.fileId)) || detail.files[0];
  if (!file) throw new Error(t('There is no playable file for this item.'));
  const isExtra = file.role !== 'main';
  let start = opts.start;
  if (start === undefined) {
    const s = detail.state;
    start = !isExtra && s && !s.played && s.position > 20 ? s.position : 0;
  }

  const video = h('video', { playsinline: true, preload: 'auto' });
  const st = { info: null, hls: null, audio: null, quality: 'auto', sub: null, duration: 0, started: false, userPaused: false, force: false, lastReport: 0, closed: false, menu: null, seeking: null,
    tv: null, tvTimer: 0, tvTick: 0, airplayOn: false, loadAt: 0 };
  // A television. The server plays on a Chromecast, or a television with Google Cast, by itself, and this
  // page is then only its remote: any browser will do, and the film plays on when this device sleeps.
  // Safari, and every browser on an iPhone or iPad, can also hand what plays here to an AirPlay device,
  // which then fetches it by itself: so in those browsers the element is always given an address to play
  // (the file, or the converted stream) and never a stream fed to it from memory, which nothing else can fetch.
  const airplay = typeof video.webkitShowPlaybackTargetPicker === 'function';

  // ── chrome ──
  const title = h('b', {});
  const subtitle = h('span', {});
  const mid = h('div', { class: 'p-mid' });
  const pos = h('div', { class: 'pos' });
  const buf = h('div', { class: 'buf' });
  const knob = h('div', { class: 'knob' });
  const track = h('div', { class: 'track' }, buf, pos);
  const seek = h('div', { class: 'seek', tabindex: '0', role: 'slider', 'aria-label': t('Position'), 'aria-valuemin': '0' }, track, knob);
  const time = h('span', { class: 'time' }, '0:00');
  const playBtn = h('button', { class: 'icon-btn', type: 'button', 'aria-label': t('Play'), onclick: () => toggle() }, icon('play'));
  const nextBtn = h('button', { class: 'text-btn', type: 'button', hidden: true, onclick: () => playNext() }, icon('skip'), h('span', { class: 'hide-narrow' }, t('Next episode')));
  const optionsBtn = h('button', { class: 'text-btn', type: 'button', 'aria-haspopup': 'true', onclick: () => toggleMenu() }, icon('gear'), h('span', { class: 'hide-narrow' }, t('Audio and subtitles')));
  // Lists the televisions the server knows, and AirPlay where the browser has it.
  const tvBtn = h('button', { class: 'icon-btn', type: 'button', 'aria-haspopup': 'true', 'aria-label': t('Play on a television'), title: t('Play on a television'), onclick: () => toggleTvMenu() }, icon('tv'));
  const onTvText = h('span', {});
  const onTv = h('span', { class: 'on-tv', hidden: true }, icon('tv'), onTvText);
  const root = h('div', { class: 'player' },
    video,
    h('div', { class: 'chrome' },
      h('div', { class: 'p-top' },
        h('button', { class: 'icon-btn', type: 'button', 'aria-label': t('Close player'), onclick: () => close() }, icon('back')),
        h('div', { class: 'what' }, title, subtitle),
        h('span', { class: 'grow' }),
        onTv),
      mid,
      h('div', { class: 'p-bottom' },
        seek,
        h('div', { class: 'p-row' },
          playBtn,
          h('button', { class: 'icon-btn', type: 'button', 'aria-label': t('Back 10 seconds'), onclick: () => skip(-10) }, icon('back10')),
          h('button', { class: 'icon-btn', type: 'button', 'aria-label': t('Forward 10 seconds'), onclick: () => skip(10) }, icon('fwd10')),
          time,
          h('span', { class: 'grow' }),
          nextBtn,
          tvBtn,
          optionsBtn,
          h('button', { class: 'icon-btn', type: 'button', 'aria-label': t('Full screen'), onclick: () => fullscreen() }, icon('full'))))));
  // ── television ──
  function closeMenu() {
    if (st.menu) { st.menu.remove(); st.menu = null; }
    optionsBtn.setAttribute('aria-expanded', 'false');
    tvBtn.setAttribute('aria-expanded', 'false');
  }
  function paintOnTv() {
    const where = st.tv ? st.tv.name : st.airplayOn ? t('AirPlay') : '';
    onTv.hidden = !where;
    onTvText.textContent = where ? t`Playing on ${where}` : '';
    tvBtn.classList.toggle('on', !!where);
    wake();
  }
  if (airplay) {
    video.addEventListener('webkitcurrentplaybacktargetiswirelesschanged', () => { st.airplayOn = !!video.webkitCurrentPlaybackTargetIsWireless; paintOnTv(); });
  }
  async function televisions() {
    try { return await api.get('/cast'); } catch { return null; }
  }
  async function toggleTvMenu() {
    const open = !(st.menu && st.menu.dataset.kind === 'tv');
    closeMenu();
    if (!open) return;
    const menu = h('div', { class: 'menu', role: 'menu', 'aria-label': t('Play on'), 'data-kind': 'tv' }, h('h3', {}, t('Play on')), h('p', { class: 'note' }, t('Looking for televisions…')));
    st.menu = menu;
    tvBtn.setAttribute('aria-expanded', 'true');
    root.querySelector('.chrome').append(menu);
    const list = await findTelevisions();
    if (st.menu !== menu) return;
    const entry = (label, small, checked, fn) => h('button', { type: 'button', role: 'menuitemradio', 'aria-checked': String(checked),
      onclick: () => { closeMenu(); fn(); tvBtn.focus(); } }, h('span', { class: 'grow' }, label), small ? h('small', {}, small) : null);
    const tvs = list ? list.tvs : [];
    const none = !list ? t('The server did not answer.')
      : list.search_failed ? t('The server cannot look for televisions on its network. One can be added by its address in Settings.')
        : t('No television was found on the network. One on another part of the network can be added by its address in Settings.');
    menu.replaceChildren(...[h('h3', {}, t('Play on')),
      entry(t('This device'), '', !st.tv && !st.airplayOn, () => { if (st.tv) backHere(); else if (st.airplayOn) video.webkitShowPlaybackTargetPicker(); }),
      ...tvs.map((tv) => entry(tv.name, tv.model || tv.address, !!st.tv && st.tv.id === tv.id, () => castTo(tv, position()))),
      airplay ? entry(t('AirPlay'), t('Apple TV, and televisions with AirPlay'), st.airplayOn, () => video.webkitShowPlaybackTargetPicker()) : null,
      tvs.length ? null : h('p', { class: 'note' }, none)].filter(Boolean));
    const checked = menu.querySelector('[aria-checked="true"]') || menu.querySelector('button');
    if (checked) checked.focus();
  }
  /** Where the film is on the television: it reports about once a second, and plays on in between. */
  function tvPosition() {
    const now = st.tv;
    const p = now.state === 'playing' ? now.position + (performance.now() - now.at) / 1000 : now.position;
    return st.duration ? Math.min(p, st.duration) : p;
  }
  /** Hands the film to a television, from `at`. False when the television could not take it. */
  async function castTo(tv, at) {
    const first = !st.tv;
    if (first) mid.replaceChildren(h('div', { class: 'spinner', role: 'status', 'aria-label': t`Connecting to ${tv.name}` }));
    let status;
    try {
      status = await api.post('/cast/play', { tv: tv.id, file: file.id, start: Math.max(0, at || 0), audio: st.audio, subtitle: st.sub });
    } catch (e) {
      if (first && mid.querySelector('.spinner')) mid.replaceChildren();
      toast(e.message, 'error');
      return false;
    }
    if (st.closed) return false;
    if (!st.tv) {
      report('pause');
      st.tv = { id: tv.id, name: tv.name };
      video.pause();
      dropSource();
    }
    const now = status.playing;
    st.tv = { id: tv.id, name: tv.name, state: now.state, position: now.position, duration: now.duration, at: performance.now() };
    if (now.duration) st.duration = now.duration;
    paintOnTv();
    mid.replaceChildren(h('div', { class: 'tv-card' }, icon('tv'), h('b', { class: 'tv-state' }), h('span', { class: 'tv-what' }, title.textContent),
      h('button', { class: 'btn', type: 'button', onclick: () => backHere() }, t('Play here instead'))));
    paintTvState();
    clearTimeout(st.tvTimer);
    clearInterval(st.tvTick);
    st.tvTimer = setTimeout(pollTv, 800);
    st.tvTick = setInterval(paint, 500);
    return true;
  }
  function paintTvState() {
    const now = st.tv;
    if (!now) return;
    const going = now.state === 'playing' || now.state === 'buffering' || now.state === 'starting';
    playBtn.replaceChildren(icon(going ? 'pause' : 'play'));
    playBtn.setAttribute('aria-label', going ? t('Pause') : t('Play'));
    const line = mid.querySelector('.tv-state');
    if (line) line.textContent = { starting: t`Starting on ${now.name}…`, buffering: t`Loading on ${now.name}…`, paused: t`Paused on ${now.name}` }[now.state] || t`Playing on ${now.name}`;
    paint();
  }
  async function pollTv() {
    const me = st.tv;
    if (!me || st.closed) return;
    const list = await televisions();
    if (st.tv !== me || st.closed) return;
    if (!list) { st.tvTimer = setTimeout(pollTv, 2000); return; }
    const tv = list.tvs.find((one) => one.id === me.id);
    const p = tv && tv.playing;
    if (!p || p.file !== file.id) { leaveTv(t`${me.name} is playing something else now.`); return; }
    Object.assign(me, { state: p.state, position: p.position, duration: p.duration, at: performance.now() });
    if (p.duration) st.duration = p.duration;
    if (p.state === 'ended') { tvEnded(); return; }
    if (p.state === 'stopped' || p.state === 'failed') {
      const why = p.error ? tServer(p.error) : '';
      leaveTv(why ? `${me.name}: ${why.charAt(0).toUpperCase()}${why.slice(1)}.` : null);
      return;
    }
    paintTvState();
    st.tvTimer = setTimeout(pollTv, 1000);
  }
  function tvDo(action, at) {
    const now = st.tv;
    if (action === 'seek') { now.position = at; now.at = performance.now(); }
    if (action === 'pause') { now.position = tvPosition(); now.at = performance.now(); now.state = 'paused'; }
    if (action === 'play') { now.at = performance.now(); now.state = 'playing'; }
    paintTvState();
    api.post('/cast/control', { tv: now.id, action, position: at }).catch((e) => toast(e.message, 'error'));
  }
  /** Back to this device, where the television got to. Playing on here if asked, waiting for a press if not. */
  function leaveTv(message, resume) {
    if (!st.tv) return;
    const at = tvPosition();
    clearTimeout(st.tvTimer);
    clearInterval(st.tvTick);
    st.tv = null;
    paintOnTv();
    if (message) toast(message, 'error');
    if (!st.closed) load(at, { paused: !resume });
  }
  function backHere() {
    if (!st.tv) return;
    api.post('/cast/control', { tv: st.tv.id, action: 'stop' }).catch(() => {});
    leaveTv(null, true);
  }
  function tvEnded() {
    const tv = { id: st.tv.id, name: st.tv.name };
    if (detail.next && !isExtra) { playNext(tv); return; }
    clearTimeout(st.tvTimer);
    clearInterval(st.tvTick);
    st.tv = null;
    close();
  }

  function describe() {
    if (isExtra) {
      title.textContent = file.label || file.extra_label || t('Extra');
      subtitle.textContent = detail.title;
    } else if (detail.kind === 'episode') {
      title.textContent = detail.title;
      subtitle.textContent = `${detail.root_title || ''}  ${fmt.episode(detail)}`.trim();
    } else {
      title.textContent = detail.title;
      subtitle.textContent = detail.year ? String(detail.year) : '';
    }
    nextBtn.hidden = !(detail.next && !isExtra);
    if ('mediaSession' in navigator) {
      navigator.mediaSession.metadata = new MediaMetadata({
        title: title.textContent,
        artist: detail.root_title || '',
        artwork: detail.images.poster ? [{ src: `${detail.images.poster}?w=480` }] : [],
      });
    }
  }

  // ── source handling ──
  function dropSource() {
    if (st.hls) { st.hls.destroy(); st.hls = null; }
    if (st.info && st.info.session) api.del(`/hls/${st.info.session}`).catch(() => {});
    video.removeAttribute('src');
    video.querySelectorAll('track').forEach((track) => track.remove());
    video.load();
  }

  function notice(heading, text, action) {
    mid.replaceChildren(h('div', { class: 'notice' }, h('b', {}, heading), h('p', {}, text),
      action ? h('button', { class: 'btn primary', type: 'button', onclick: action.run }, action.label) : null));
    root.classList.remove('idle');
  }

  async function load(at, { paused } = {}) {
    // Until the element has moved to where it was asked to start, that is where the film is.
    st.loadAt = at || 0;
    mid.replaceChildren(h('div', { class: 'spinner', role: 'status', 'aria-label': t('Loading') }));
    let info;
    try {
      info = await api.post(`/files/${file.id}/playback`, { caps: capabilities(), audio: st.audio, quality: st.quality, start: at, force_transcode: st.force });
    } catch (e) {
      notice(t('This cannot be played'), e.message, { label: t('Try again'), run: () => load(at) });
      return;
    }
    if (st.closed) {
      if (info.session) api.del(`/hls/${info.session}`).catch(() => {});
      return;
    }
    dropSource();
    st.info = info;
    st.duration = info.duration || 0;
    st.audio = info.audio_selected;
    seek.setAttribute('aria-valuemax', String(Math.round(st.duration)));
    const startAt = () => { if (at > 0) video.currentTime = at; };

    if (info.method === 'direct' || (airplay && video.canPlayType('application/vnd.apple.mpegurl'))) {
      // The file as it is; or, in Safari, the converted stream by its address, which Safari plays by itself.
      video.src = info.url;
      video.addEventListener('loadedmetadata', startAt, { once: true });
    } else if (window.Hls && window.Hls.isSupported()) {
      const hls = new window.Hls({ startPosition: at > 0 ? at : -1, maxBufferLength: 40, maxMaxBufferLength: 90, backBufferLength: 60 });
      st.hls = hls;
      let recovered = 0;
      hls.on(window.Hls.Events.ERROR, (_e, data) => {
        if (!data.fatal) return;
        if (data.type === window.Hls.ErrorTypes.MEDIA_ERROR && recovered < 2) {
          recovered++;
          hls.recoverMediaError();
        } else if (data.type === window.Hls.ErrorTypes.NETWORK_ERROR && recovered < 2) {
          recovered++;
          hls.startLoad();
        } else if (info.transcode && info.transcode.copy && !st.force) {
          // The film's own picture could not be played as it is after all: have the server convert it instead.
          st.force = true;
          load(video.currentTime || at);
        } else {
          const where = video.currentTime;
          notice(t('Playback stopped'), t('The server could not keep the stream going.'), { label: t('Try again'), run: () => load(where) });
        }
      });
      hls.loadSource(info.url);
      hls.attachMedia(video);
    } else if (video.canPlayType('application/vnd.apple.mpegurl')) {
      video.src = info.url; // Safari plays HLS natively
      video.addEventListener('loadedmetadata', startAt, { once: true });
    } else {
      notice(t('This browser cannot play this file'), t('It needs converting, and this browser supports neither direct playback nor HLS streaming.'));
      return;
    }
    for (const s of info.subtitles) {
      if (!s.supported) continue;
      const track = h('track', { kind: 'subtitles', label: s.label, srclang: s.language || 'und', src: s.url });
      track.dataset.id = s.id;
      video.append(track);
    }
    applySubtitle();
    if (paused) showBigPlay();
    else video.play().catch(() => showBigPlay());
  }

  function applySubtitle() {
    for (const el of video.querySelectorAll('track')) el.track.mode = el.dataset.id === st.sub ? 'showing' : 'disabled';
  }

  // ── controls ──
  function showBigPlay() {
    mid.replaceChildren(h('button', { class: 'big', type: 'button', 'aria-label': t('Play'), onclick: () => video.play() }, icon('play')));
  }
  function toggle() {
    if (st.tv) { tvDo(st.tv.state === 'paused' ? 'play' : 'pause'); return; }
    if (video.paused) video.play().catch(() => {});
    else video.pause();
  }
  function position() {
    if (st.seeking !== null) return st.seeking;
    if (st.tv) return tvPosition();
    return video.currentTime > 0 || !st.loadAt ? video.currentTime : st.loadAt;
  }
  function seekTo(to) {
    const d = st.duration || video.duration || 0;
    const target = Math.max(0, Math.min(d ? d - 0.5 : to, to));
    if (st.tv) tvDo('seek', target);
    else { st.loadAt = 0; video.currentTime = target; }
    paint();
    wake();
  }
  function skip(delta) { seekTo(position() + delta); }
  function paint() {
    const d = st.duration || video.duration || 0;
    const p = position();
    const frac = d ? Math.min(1, p / d) : 0;
    pos.style.width = `${frac * 100}%`;
    knob.style.left = `${frac * 100}%`;
    let end = 0;
    for (let i = 0; i < video.buffered.length; i++) if (video.buffered.start(i) <= p + 1) end = Math.max(end, video.buffered.end(i));
    buf.style.width = d ? `${Math.min(1, end / d) * 100}%` : '0';
    time.textContent = `${fmt.clock(p)} / ${fmt.clock(d)}`;
    seek.setAttribute('aria-valuenow', String(Math.round(p)));
    seek.setAttribute('aria-valuetext', t`${fmt.clock(p)} of ${fmt.clock(d)}`);
  }
  function paintChapters() {
    seek.querySelectorAll('.chapter').forEach((c) => c.remove());
    const d = st.duration;
    for (const c of (st.info && st.info.chapters) || []) {
      if (c.start > 1 && d) seek.append(h('i', { class: 'chapter', style: { left: `${(c.start / d) * 100}%` }, title: c.title || '' }));
    }
  }

  // Scrubbing with mouse or finger.
  function fromPointer(e) {
    const r = seek.getBoundingClientRect();
    return Math.max(0, Math.min(1, (e.clientX - r.left) / r.width)) * (st.duration || video.duration || 0);
  }
  seek.addEventListener('pointerdown', (e) => {
    seek.setPointerCapture(e.pointerId);
    st.seeking = fromPointer(e);
    paint();
  });
  seek.addEventListener('pointermove', (e) => {
    if (st.seeking === null) return;
    st.seeking = fromPointer(e);
    paint();
  });
  const endScrub = () => {
    if (st.seeking === null) return;
    const to = st.seeking;
    st.seeking = null;
    seekTo(to);
  };
  seek.addEventListener('pointerup', endScrub);
  seek.addEventListener('pointercancel', () => { st.seeking = null; paint(); });

  function fullscreen() {
    if (document.fullscreenElement) document.exitFullscreen();
    else if (root.requestFullscreen) root.requestFullscreen().catch(() => {});
    else if (video.webkitEnterFullscreen) video.webkitEnterFullscreen(); // iPhone
  }

  function toggleMenu(force) {
    const open = force !== undefined ? force : !(st.menu && st.menu.dataset.kind === 'options');
    closeMenu();
    optionsBtn.setAttribute('aria-expanded', String(open && !!st.info));
    if (!open || !st.info) return;
    const info = st.info;
    const item = (label, checked, fn, disabled) =>
      h('button', { type: 'button', role: 'menuitemradio', 'aria-checked': String(checked), disabled, onclick: () => { toggleMenu(false); fn(); optionsBtn.focus(); } }, label);
    const sections = [];
    if (info.audio.length > 1) {
      sections.push(h('h3', {}, t('Audio')), info.audio.map((a) => item(a.label, a.ord === st.audio, () => { st.audio = a.ord; if (st.tv) castTo(st.tv, tvPosition()); else load(video.currentTime); })));
    }
    // A television takes subtitles with the film: changing them hands it over again, from where it is.
    const subtitle = (id) => { st.sub = id; if (st.tv) castTo(st.tv, tvPosition()); else applySubtitle(); };
    sections.push(h('h3', {}, t('Subtitles')), item(t('Off'), st.sub === null, () => subtitle(null)),
      info.subtitles.map((s) => item(s.label, s.id === st.sub, () => subtitle(s.id), !s.supported)));
    if (info.qualities.length && !st.tv) {
      const now = info.method !== 'hls' ? t('original file') : info.transcode.copy ? t('original picture, repackaged') : t`converting to ${info.transcode.height}p`;
      sections.push(h('h3', {}, t`Quality (${now})`), item(t('Automatic'), st.quality === 'auto', () => { st.quality = 'auto'; load(video.currentTime); }),
        info.qualities.map((q) => item(`${q}p`, st.quality === String(q), () => { st.quality = String(q); load(video.currentTime); })));
    }
    st.menu = h('div', { class: 'menu', role: 'menu', 'data-kind': 'options' }, sections);
    root.querySelector('.chrome').append(st.menu);
    const checked = st.menu.querySelector('[aria-checked="true"]') || st.menu.querySelector('button');
    if (checked) checked.focus();
  }

  // ── auto-hide ──
  let idleTimer = 0;
  function wake() {
    root.classList.remove('idle');
    clearTimeout(idleTimer);
    idleTimer = setTimeout(() => {
      if (!video.paused && !st.menu && st.seeking === null && !st.tv && !st.airplayOn && !mid.querySelector('.notice')) root.classList.add('idle');
    }, 3500);
  }
  root.addEventListener('pointermove', wake);
  root.addEventListener('pointerdown', wake);
  video.addEventListener('click', () => {
    if (st.menu) toggleMenu(false);
    else if (matchMedia('(pointer: coarse)').matches) root.classList.contains('idle') ? wake() : root.classList.add('idle');
    else toggle();
  });
  video.addEventListener('dblclick', fullscreen);

  // ── keyboard and remote ──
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
        if (inRow && !wasIdle) { handled = false; break; } // press the focused button
        toggle();
        break;
      case 'ArrowLeft': case 'ArrowRight':
        if (inRow && !wasIdle) { handled = false; break; } // move between buttons
        skip(e.key === 'ArrowRight' ? 10 : -10);
        break;
      case 'ArrowUp': case 'ArrowDown':
        if (wasIdle || !root.contains(document.activeElement)) { wake(); seek.focus(); } else { handled = false; }
        break;
      case 'j': skip(-10); break;
      case 'l': skip(10); break;
      case 'MediaFastForward': skip(30); break;
      case 'MediaRewind': skip(-30); break;
      case 'f': fullscreen(); break;
      case 'm': video.muted = !video.muted; break;
      case 'Escape': case 'Backspace': case 'BrowserBack': case 'GoBack':
        if (st.menu) { toggleMenu(false); optionsBtn.focus(); } else if (document.fullscreenElement && e.key === 'Escape') handled = false; else close();
        break;
      default: handled = false;
    }
    wake();
    if (handled) { e.preventDefault(); e.stopPropagation(); }
  }

  // ── progress reporting ──
  function report(event) {
    // On a television, the server keeps the place itself.
    if (isExtra || !st.started || st.tv) return;
    const body = { position: video.currentTime || 0, duration: st.duration || video.duration || 0, event };
    st.lastReport = Date.now();
    if (event === 'stop' && navigator.sendBeacon) {
      navigator.sendBeacon(`/api/v1/items/${detail.id}/progress`, new Blob([JSON.stringify(body)], { type: 'application/json' }));
    } else {
      api.post(`/items/${detail.id}/progress`, body).catch(() => {});
    }
  }
  video.addEventListener('playing', () => {
    mid.replaceChildren();
    playBtn.replaceChildren(icon('pause'));
    playBtn.setAttribute('aria-label', t('Pause'));
    if (!st.started) {
      st.started = true;
      report('start');
    } else if (st.userPaused) {
      report('resume');
    }
    st.userPaused = false;
    wake();
  });
  video.addEventListener('pause', () => {
    if (st.tv) return;
    playBtn.replaceChildren(icon('play'));
    playBtn.setAttribute('aria-label', t('Play'));
    if (!video.ended && !st.closed && video.readyState > 0) { st.userPaused = true; report('pause'); showBigPlay(); }
    root.classList.remove('idle');
  });
  video.addEventListener('waiting', () => { if (!mid.querySelector('.notice')) mid.replaceChildren(h('div', { class: 'spinner', role: 'status', 'aria-label': t('Loading') })); });
  video.addEventListener('canplay', () => { if (mid.querySelector('.spinner')) mid.replaceChildren(); });
  video.addEventListener('timeupdate', () => {
    paint();
    if (!video.paused && Date.now() - st.lastReport > 10000) report('progress');
  });
  video.addEventListener('progress', paint);
  video.addEventListener('durationchange', () => {
    if (!st.duration && isFinite(video.duration)) st.duration = video.duration;
    paint();
    paintChapters();
  });
  video.addEventListener('ended', () => {
    report('ended');
    if (detail.next && !isExtra) playNext();
    else close();
  });
  video.addEventListener('error', () => {
    if (st.hls || st.closed || !video.error) return;
    const where = video.currentTime;
    const untouched = st.info && (st.info.method === 'direct' || (st.info.transcode && st.info.transcode.copy));
    if (untouched && !st.force) {
      // The file, or its picture, looked playable but this browser gave up on it: have the server convert it instead.
      st.force = true;
      load(where);
    } else {
      notice(t('This cannot be played'), t('The browser reported a decoding error.'), { label: t('Try again'), run: () => load(where) });
    }
  });

  async function playNext(tv) {
    const next = detail.next;
    if (!next) return;
    report('stop');
    st.started = false;
    detail = await api.get(`/items/${next.id}`);
    file = detail.files[0];
    st.audio = null;
    describe();
    if (file && tv) castTo(tv, 0);
    else if (file) load(0);
    else close();
  }

  // ── lifecycle ──
  function shutdown() {
    if (st.closed) return;
    report('stop');
    st.closed = true;
    clearTimeout(idleTimer);
    clearTimeout(st.tvTimer);
    clearInterval(st.tvTick);
    document.removeEventListener('keydown', onKey, true);
    removeEventListener('pagehide', onPageHide);
    if (document.fullscreenElement) document.exitFullscreen().catch(() => {});
    dropSource();
    current = null;
    if ('mediaSession' in navigator) navigator.mediaSession.metadata = null;
    // A television that plays on is shown, with its own pause and stop, at the foot of every page.
    if (st.tv) refreshTelevisions();
    if (opts.onClose) opts.onClose();
  }
  const onPageHide = () => report('stop');
  const close = openOverlay(root, shutdown);
  current = { close };
  document.addEventListener('keydown', onKey, true);
  addEventListener('pagehide', onPageHide);
  if ('mediaSession' in navigator) {
    const set = (name, fn) => { try { navigator.mediaSession.setActionHandler(name, fn); } catch { /* unsupported action */ } };
    set('play', () => (st.tv ? tvDo('play') : video.play()));
    set('pause', () => (st.tv ? tvDo('pause') : video.pause()));
    set('seekbackward', () => skip(-10));
    set('seekforward', () => skip(10));
    set('nexttrack', detail.next ? () => playNext() : null);
  }

  describe();
  wake();
  // Focus starts on the position bar, so left and right scrub straight away.
  seek.focus({ preventScroll: true });
  if (opts.tv) {
    // Asked for on a television from the title's page: should it not take the film, that page is where to be.
    if (!await castTo(opts.tv, start)) close();
    return;
  }
  await load(start);
}

export function playError(e) {
  toast(e.message || String(e), 'error');
}
