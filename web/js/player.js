// The video player: asks the server how to play a file on this device
// (untouched, or as an HLS transcode), then drives a plain <video> element.

import { api } from './api.js';
import { h, icon, fmt, toast } from './ui.js';
import { openOverlay } from './overlay.js';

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
 */
export async function playItem(item, opts = {}) {
  if (current) return;
  let detail = item.files ? item : await api.get(`/items/${item.id}`);
  let file = (opts.fileId && [...detail.files, ...(detail.extras || [])].find((f) => f.id === opts.fileId)) || detail.files[0];
  if (!file) throw new Error('There is no playable file for this item.');
  const isExtra = file.role !== 'main';
  let start = opts.start;
  if (start === undefined) {
    const s = detail.state;
    start = !isExtra && s && !s.played && s.position > 20 ? s.position : 0;
  }

  const video = h('video', { playsinline: true, preload: 'auto' });
  const st = { info: null, hls: null, audio: null, quality: 'auto', sub: null, duration: 0, started: false, userPaused: false, force: false, lastReport: 0, closed: false, menu: null, seeking: null, onTv: false };
  // A television, in the two ways browsers offer. Safari, and every browser on an iPhone or iPad, hands
  // what plays here to an AirPlay device, which then fetches it by itself: so in those browsers the element
  // is always given an address to play (the file, or the converted stream) and never a stream fed to it
  // from memory, which nothing else can fetch. Chrome and Edge send what the element plays to a Chromecast
  // themselves, through the Remote Playback API, whatever it plays from.
  const airplay = typeof video.webkitShowPlaybackTargetPicker === 'function';
  const remote = !airplay && video.remote && typeof video.remote.prompt === 'function' ? video.remote : null;

  // ── chrome ──
  const title = h('b', {});
  const subtitle = h('span', {});
  const mid = h('div', { class: 'p-mid' });
  const pos = h('div', { class: 'pos' });
  const buf = h('div', { class: 'buf' });
  const knob = h('div', { class: 'knob' });
  const track = h('div', { class: 'track' }, buf, pos);
  const seek = h('div', { class: 'seek', tabindex: '0', role: 'slider', 'aria-label': 'Position', 'aria-valuemin': '0' }, track, knob);
  const time = h('span', { class: 'time' }, '0:00');
  const playBtn = h('button', { class: 'icon-btn', type: 'button', 'aria-label': 'Play', onclick: () => toggle() }, icon('play'));
  const nextBtn = h('button', { class: 'text-btn', type: 'button', hidden: true, onclick: () => playNext() }, icon('skip'), h('span', { class: 'hide-narrow' }, 'Next episode'));
  const optionsBtn = h('button', { class: 'text-btn', type: 'button', 'aria-haspopup': 'true', onclick: () => toggleMenu() }, icon('gear'), h('span', { class: 'hide-narrow' }, 'Audio and subtitles'));
  // Opens the browser's own list of televisions. There in every browser that has one, found or not:
  // the list is where the browser says what it found.
  const tvBtn = h('button', { class: 'icon-btn', type: 'button', hidden: !(airplay || remote), 'aria-label': 'Play on a television', title: 'Play on a television', onclick: () => toTv() }, icon('tv'));
  const onTv = h('span', { class: 'on-tv', hidden: true }, icon('tv'), 'Playing on a television');
  const root = h('div', { class: 'player' },
    video,
    h('div', { class: 'chrome' },
      h('div', { class: 'p-top' },
        h('button', { class: 'icon-btn', type: 'button', 'aria-label': 'Close player', onclick: () => close() }, icon('back')),
        h('div', { class: 'what' }, title, subtitle),
        h('span', { class: 'grow' }),
        onTv),
      mid,
      h('div', { class: 'p-bottom' },
        seek,
        h('div', { class: 'p-row' },
          playBtn,
          h('button', { class: 'icon-btn', type: 'button', 'aria-label': 'Back 10 seconds', onclick: () => skip(-10) }, icon('back10')),
          h('button', { class: 'icon-btn', type: 'button', 'aria-label': 'Forward 10 seconds', onclick: () => skip(10) }, icon('fwd10')),
          time,
          h('span', { class: 'grow' }),
          nextBtn,
          tvBtn,
          optionsBtn,
          h('button', { class: 'icon-btn', type: 'button', 'aria-label': 'Full screen', onclick: () => fullscreen() }, icon('full'))))));
  function paintTv(there) {
    st.onTv = there;
    onTv.hidden = !there;
    tvBtn.classList.toggle('on', there);
    wake();
  }
  function toTv() {
    if (airplay) {
      video.webkitShowPlaybackTargetPicker();
      return;
    }
    remote.prompt().catch((e) => {
      // The list was closed without a choice: nothing to say. Anything else is the browser saying it cannot.
      if (e.name === 'NotAllowedError' || e.name === 'AbortError') return;
      toast(e.name === 'NotFoundError' ? 'No television was found on this network.' : 'This browser cannot send this film to a television.', 'error');
    });
  }
  if (airplay) {
    video.addEventListener('webkitcurrentplaybacktargetiswirelesschanged', () => paintTv(!!video.webkitCurrentPlaybackTargetIsWireless));
  } else if (remote) {
    for (const change of ['connecting', 'connect', 'disconnect']) remote.addEventListener(change, () => paintTv(remote.state !== 'disconnected'));
  }

  function describe() {
    if (isExtra) {
      title.textContent = file.label || file.extra_label || 'Extra';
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
    video.querySelectorAll('track').forEach((t) => t.remove());
    video.load();
  }

  function notice(heading, text, action) {
    mid.replaceChildren(h('div', { class: 'notice' }, h('b', {}, heading), h('p', {}, text),
      action ? h('button', { class: 'btn primary', type: 'button', onclick: action.run }, action.label) : null));
    root.classList.remove('idle');
  }

  async function load(at) {
    mid.replaceChildren(h('div', { class: 'spinner', role: 'status', 'aria-label': 'Loading' }));
    let info;
    try {
      info = await api.post(`/files/${file.id}/playback`, { caps: capabilities(), audio: st.audio, quality: st.quality, start: at, force_transcode: st.force });
    } catch (e) {
      notice('This cannot be played', e.message, { label: 'Try again', run: () => load(at) });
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
        } else {
          const where = video.currentTime;
          notice('Playback stopped', 'The server could not keep the stream going.', { label: 'Try again', run: () => load(where) });
        }
      });
      hls.loadSource(info.url);
      hls.attachMedia(video);
    } else if (video.canPlayType('application/vnd.apple.mpegurl')) {
      video.src = info.url; // Safari plays HLS natively
      video.addEventListener('loadedmetadata', startAt, { once: true });
    } else {
      notice('This browser cannot play this file', 'It needs converting, and this browser supports neither direct playback nor HLS streaming.');
      return;
    }
    for (const s of info.subtitles) {
      if (!s.supported) continue;
      const t = h('track', { kind: 'subtitles', label: s.label, srclang: s.language || 'und', src: s.url });
      t.dataset.id = s.id;
      video.append(t);
    }
    applySubtitle();
    video.play().catch(() => showBigPlay());
  }

  function applySubtitle() {
    for (const t of video.querySelectorAll('track')) t.track.mode = t.dataset.id === st.sub ? 'showing' : 'disabled';
  }

  // ── controls ──
  function showBigPlay() {
    mid.replaceChildren(h('button', { class: 'big', type: 'button', 'aria-label': 'Play', onclick: () => video.play() }, icon('play')));
  }
  function toggle() {
    if (video.paused) video.play().catch(() => {});
    else video.pause();
  }
  function position() {
    return st.seeking !== null ? st.seeking : video.currentTime;
  }
  function seekTo(t) {
    const d = st.duration || video.duration || 0;
    video.currentTime = Math.max(0, Math.min(d ? d - 0.5 : t, t));
    paint();
    wake();
  }
  function skip(delta) { seekTo(video.currentTime + delta); }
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
    seek.setAttribute('aria-valuetext', `${fmt.clock(p)} of ${fmt.clock(d)}`);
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
    const t = st.seeking;
    st.seeking = null;
    seekTo(t);
  };
  seek.addEventListener('pointerup', endScrub);
  seek.addEventListener('pointercancel', () => { st.seeking = null; paint(); });

  function fullscreen() {
    if (document.fullscreenElement) document.exitFullscreen();
    else if (root.requestFullscreen) root.requestFullscreen().catch(() => {});
    else if (video.webkitEnterFullscreen) video.webkitEnterFullscreen(); // iPhone
  }

  function toggleMenu(force) {
    const open = force !== undefined ? force : !st.menu;
    if (st.menu) { st.menu.remove(); st.menu = null; }
    optionsBtn.setAttribute('aria-expanded', String(open));
    if (!open || !st.info) return;
    const info = st.info;
    const item = (label, checked, fn, disabled) =>
      h('button', { type: 'button', role: 'menuitemradio', 'aria-checked': String(checked), disabled, onclick: () => { toggleMenu(false); fn(); optionsBtn.focus(); } }, label);
    const sections = [];
    if (info.audio.length > 1) {
      sections.push(h('h3', {}, 'Audio'), info.audio.map((a) => item(a.label, a.ord === info.audio_selected, () => { st.audio = a.ord; load(video.currentTime); })));
    }
    sections.push(h('h3', {}, 'Subtitles'), item('Off', st.sub === null, () => { st.sub = null; applySubtitle(); }),
      info.subtitles.map((s) => item(s.label, s.id === st.sub, () => { st.sub = s.id; applySubtitle(); }, !s.supported)));
    if (info.qualities.length) {
      const now = info.method === 'hls' ? `converting to ${info.transcode.height}p` : 'original file';
      sections.push(h('h3', {}, `Quality (${now})`), item('Automatic', st.quality === 'auto', () => { st.quality = 'auto'; load(video.currentTime); }),
        info.qualities.map((q) => item(`${q}p`, st.quality === String(q), () => { st.quality = String(q); load(video.currentTime); })));
    }
    st.menu = h('div', { class: 'menu', role: 'menu' }, sections);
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
      if (!video.paused && !st.menu && st.seeking === null && !st.onTv && !mid.querySelector('.notice')) root.classList.add('idle');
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
    if (isExtra || !st.started) return;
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
    playBtn.setAttribute('aria-label', 'Pause');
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
    playBtn.replaceChildren(icon('play'));
    playBtn.setAttribute('aria-label', 'Play');
    if (!video.ended && !st.closed && video.readyState > 0) { st.userPaused = true; report('pause'); showBigPlay(); }
    root.classList.remove('idle');
  });
  video.addEventListener('waiting', () => { if (!mid.querySelector('.notice')) mid.replaceChildren(h('div', { class: 'spinner', role: 'status', 'aria-label': 'Loading' })); });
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
    if (st.info && st.info.method === 'direct' && !st.force) {
      // The file looked playable but this browser gave up on it: have the server convert it instead.
      st.force = true;
      load(where);
    } else {
      notice('This cannot be played', 'The browser reported a decoding error.', { label: 'Try again', run: () => load(where) });
    }
  });

  async function playNext() {
    const next = detail.next;
    if (!next) return;
    report('stop');
    st.started = false;
    detail = await api.get(`/items/${next.id}`);
    file = detail.files[0];
    st.audio = null;
    describe();
    if (file) load(0);
    else close();
  }

  // ── lifecycle ──
  function shutdown() {
    if (st.closed) return;
    report('stop');
    st.closed = true;
    clearTimeout(idleTimer);
    document.removeEventListener('keydown', onKey, true);
    removeEventListener('pagehide', onPageHide);
    if (document.fullscreenElement) document.exitFullscreen().catch(() => {});
    dropSource();
    current = null;
    if ('mediaSession' in navigator) navigator.mediaSession.metadata = null;
    if (opts.onClose) opts.onClose();
  }
  const onPageHide = () => report('stop');
  const close = openOverlay(root, shutdown);
  current = { close };
  document.addEventListener('keydown', onKey, true);
  addEventListener('pagehide', onPageHide);
  if ('mediaSession' in navigator) {
    const set = (name, fn) => { try { navigator.mediaSession.setActionHandler(name, fn); } catch { /* unsupported action */ } };
    set('play', () => video.play());
    set('pause', () => video.pause());
    set('seekbackward', () => skip(-10));
    set('seekforward', () => skip(10));
    set('nexttrack', detail.next ? () => playNext() : null);
  }

  describe();
  wake();
  // Focus starts on the position bar, so left and right scrub straight away.
  seek.focus({ preventScroll: true });
  await load(start);
}

export function playError(e) {
  toast(e.message || String(e), 'error');
}
