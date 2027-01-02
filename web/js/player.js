// The video player: asks the server how to play a file on this device
// (untouched, or as an HLS transcode), then drives a plain <video> element.

import { api } from './api.js';
import { h, icon, fmt, toast, sized } from './ui.js';
import { openOverlay } from './overlay.js';
import { refreshTelevisions, findTelevisions } from './castbar.js';
import { t, tn, tServer, language } from './i18n.js';
import { startPrefs, wanted, startAudio, startSubtitle, startQuality, fitVersion, sameSubtitle, short } from './starts.js';
import { picture, gone, whole, upTo, wait, distance, SLOW_MS } from './flow.js';
import { openForPlay } from './pin.js';

/** Whether the numbers are shown in the corner while watching: kept by this browser, off until asked for. */
const STATS = 'player.stats';
function statsWanted() {
  try { return localStorage.getItem(STATS) === '1'; } catch { return false; }
}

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
 * The version of a film this browser takes best when nobody chose one: the largest whose picture goes untouched,
 * as the file it is or repackaged, so that nothing has to be converted for it; failing that, the first, as before.
 */
export function autoVersion(files, c = capabilities()) {
  const untouched = (f) => {
    const v = f.video;
    if (!v || (v.hdr && !c.hdr) || ((v.bit_depth || 8) > 8 && !c.ten_bit)) return false;
    const sound = !(f.audio || []).length || f.audio.some((a) => c.audio.includes(a.codec));
    const opens = c.containers.includes(f.container) && c.video.includes(v.codec) && sound;
    // H.264 in Matroska: the server passes its picture on in another wrapping (Settings, Playback, Repackaging).
    const repackaged = f.container === 'mkv' && v.codec === 'h264' && c.video.includes('h264') && (v.bit_depth || 8) <= 8 && !v.hdr;
    return opens || repackaged;
  };
  const fit = (files || []).filter(untouched).sort((a, b) => b.video.height - a.video.height);
  // Where this device asks for a smaller picture (Settings → This device), the largest version no larger than that:
  // a film kept in two sizes is not made smaller from the large one.
  return fitVersion(fit, startPrefs.quality) || (files || [])[0];
}

// ── an app's own screen ──
// Kinoteka for Meta Quest, in its immersive version, plays films itself, on a screen of its own in the room: the page is
// a panel there, and a film in the page could be no larger than the panel. `KinotekaApp.cinemaCaps()` says what the
// headset plays as it is; the page asks the server with that, as for itself (so a sign-in, the adult PIN and the demo
// all work as here), and hands the answer to `KinotekaApp.cinema()`. The app tells how far the film got and when it
// closed through `window.KinotekaCinema`, and the page passes it on to the server as its own player would.
let cinema = null; // the film the app shows: { item, info, onClose }

/** What the app around the page plays itself, or null where the page plays films. */
function cinemaCaps() {
  const app = window.KinotekaApp;
  if (!app || typeof app.cinema !== 'function' || typeof app.cinemaCaps !== 'function') return null;
  try { return JSON.parse(app.cinemaCaps() || 'null'); } catch { return null; }
}

/** The film's words on a player: a title, and what it is from (a show and its episode, a year). */
function labels(detail, file, isExtra) {
  if (isExtra) return { title: file.label || file.extra_label || t('Extra'), subtitle: detail.title };
  if (detail.kind === 'episode') return { title: detail.title, subtitle: `${detail.root_title || ''}  ${fmt.episode(detail)}`.trim() };
  if (detail.kind === 'portal') return { title: detail.title, subtitle: detail.root_title || (detail.year ? String(detail.year) : '') };
  return { title: detail.title, subtitle: detail.year ? String(detail.year) : '' };
}

/**
 * Hands a film to the app's own screen; false when the page is to play it after all. A film of the provider's library
 * (`portal`) is asked of the provider's door and kept track of by its own number, as in the page's player.
 */
async function toCinema(detail, file, isExtra, start, caps, opts, portal = null) {
  // What this device asks a film to start with (Settings → This device), as in the page's own player.
  const mine = wanted(language());
  const audio = startAudio(file.audio, mine.sound);
  const quality = startQuality(file, startPrefs.quality);
  let info;
  try {
    info = portal
      ? await api.post('/portal/play', { id: detail.id, version: portal.version || null, caps, quality: 'auto', start })
      : await api.post(`/files/${file.id}/playback`, { caps, audio, quality, start });
  } catch {
    return false; // the page's own player asks again, and says what went wrong
  }
  // The subtitles to begin with, by their id: an app that knows `text` shows them from the start.
  const heard = (info.audio || []).find((a) => a.ord === info.audio_selected) || (info.audio || []).find((a) => a.default);
  const text = portal ? null : startSubtitle(info.subtitles, mine.rule, mine.subtitles, short(heard && heard.language));
  const whole = (u) => (u ? new URL(u, location.href).href : u);
  const words = labels(detail, file, isExtra);
  // Where the app asks for a conversion when the headset fails at the film after all (an app that knows `again`).
  const again = portal
    ? { url: whole('/api/v1/portal/play'), body: { id: detail.id, version: info.version || portal.version || null, caps, quality: 'auto', force_transcode: true } }
    : { url: whole(`/api/v1/files/${file.id}/playback`), body: { caps, audio, quality, force_transcode: true } };
  let handed = false;
  try {
    handed = window.KinotekaApp.cinema(JSON.stringify({
      origin: location.origin, item: detail.id, file: file.id, extra: isExtra, start, portal: !!portal, again,
      title: words.title, subtitle: words.subtitle, userAgent: navigator.userAgent, text: text ? text.id : null,
      info: { ...info, url: whole(info.url), subtitles: (info.subtitles || []).map((x) => ({ ...x, url: whole(x.url) })) },
    }));
  } catch { handed = false; }
  if (!handed) {
    if (info.session) api.del(`/hls/${info.session}`).catch(() => {});
    if (info.relay) api.del(`/portal/relay/${info.relay}`).catch(() => {});
    return false;
  }
  cinema = { item: detail.id, info, onClose: opts.onClose, detail, isExtra, portal, caps };
  return true;
}

window.KinotekaCinema = {
  /** How far the film got: `start`, `pause`, `resume`, `progress`, `ended` or `stop`, as the page's player says it. */
  report(json) {
    let r;
    try { r = JSON.parse(json); } catch { return; }
    if (!r || !r.item || r.extra) return;
    const body = { position: r.position || 0, duration: r.duration || 0, event: r.event };
    // A provider's film is kept track of by its own number.
    if (cinema && cinema.portal && cinema.item === r.item) api.post('/portal/progress', { id: r.item, position: body.position, duration: body.duration }).catch(() => {});
    else api.post(`/items/${r.item}/progress`, body).catch(() => {});
  },
  /**
   * The film closed: its conversion or relay is let go (the app's own too, if it asked for one), and the pages catch
   * up. An episode played to its end is followed by the next one, on the app's screen again, as in the page's player.
   */
  closed(json) {
    let r = {};
    try { r = JSON.parse(json) || {}; } catch { /* nothing said */ }
    const c = cinema;
    cinema = null;
    const sessions = new Set([c && c.info.session, r.session].filter(Boolean));
    for (const id of sessions) api.del(`/hls/${id}`).catch(() => {});
    if (c && c.info.relay) api.del(`/portal/relay/${c.info.relay}`).catch(() => {});
    const next = c && r.ended && !c.isExtra && startPrefs.next && c.detail && c.detail.next;
    if (next) {
      const go = c.portal
        ? playItem({ id: next.id }, { portal: { ...c.portal, ...next, list: c.portal.list, version: c.portal.version }, start: 0, onClose: c.onClose })
        : playItem({ id: next.id }, { start: 0, onClose: c.onClose });
      go.catch(() => { if (c.onClose) c.onClose(); });
      return;
    }
    if (c && c.onClose) c.onClose();
  },
};

/**
 * A film of the provider's library in the shape the player knows a title by. `p` is what it was started with,
 * `ep` the film or episode now playing; `p.list`, the episodes it is among, says which comes next.
 */
function portalDetail(p, ep = p) {
  const list = p.list || [];
  const at = list.findIndex((e) => e.id === ep.id);
  return {
    id: ep.id, kind: 'portal', title: ep.title, year: ep.year,
    root_title: ep.series_title || p.series_title || '',
    images: { poster: ep.poster || ep.picture || p.poster || null },
    state: { position: ep.position || 0, played: !!ep.watched },
    files: [{ id: 0, role: 'main', audio: [], subtitles: [] }],
    next: at >= 0 && at + 1 < list.length ? list[at + 1] : null,
  };
}

/**
 * Plays an item. `opts.start` is a position in seconds; without it playback
 * resumes where it stopped. `opts.fileId` picks a version or an extra; without it a film in several versions plays
 * the one `autoVersion` picks, on a television the first.
 * `opts.tv`, a television from /cast, plays it there instead: the player opens as its remote. `opts.portal` is a
 * film of the provider's library (portal.js): asked for, and kept track of, by its own number.
 */
export async function playItem(item, opts = {}) {
  if (current) return;
  const portal = opts.portal || null;
  // An app with a screen of its own (Kinoteka for Meta Quest) plays a film itself: the library's, and the provider's.
  const appCaps = opts.tv ? null : cinemaCaps();
  let detail = portal ? portalDetail(portal) : item.files ? item : await api.get(`/items/${item.id}`);
  let file = (opts.fileId && [...detail.files, ...(detail.extras || [])].find((f) => f.id === opts.fileId))
    || (opts.tv || portal ? detail.files[0] : autoVersion(detail.files, appCaps || capabilities()));
  if (!file) throw new Error(t('There is no playable file for this item.'));
  const isExtra = file.role !== 'main';
  // A title that asks for the adult PIN, and has not been opened in this browser lately, asks for it first: here, and
  // before it goes to a television.
  if (detail.locked && !(await openForPlay(file.id))) return;
  let start = opts.start;
  if (start === undefined) {
    const s = detail.state;
    start = !isExtra && s && !s.played && s.position > 20 ? s.position : 0;
  }
  if (appCaps && await toCinema(detail, file, isExtra, start, appCaps, opts, portal)) return;

  const video = h('video', { playsinline: true, preload: 'auto' });
  const st = { info: null, hls: null, audio: null, quality: 'auto', sub: null, duration: 0, started: false, userPaused: false, force: false, lastReport: 0, closed: false, menu: null, seeking: null,
    tv: null, tvTimer: 0, tvTick: 0, airplayOn: false, loadAt: 0,
    // How it travels: the quality asked of a television, the server's count of what this device fetched, how far
    // away the server is, and whether to show any of it in the corner.
    tvQuality: 'auto', flow: null, away: distance(), stats: statsWanted(), statsTimer: 0,
    // Which of the versions the provider gives a film in ("HD", "1080p"…), once one is chosen.
    version: portal ? portal.version || null : null,
    // What was chosen by hand while this player is open: `sound` (a language), `sub` (a track, or null for off) and
    // `quality`. It goes on into the next episode; `moved` says a new file has begun since.
    chose: {}, moved: false };
  // What this device asks a film to start with (Settings → This device): the sound and the picture, and then the
  // subtitles. A film of the provider's library is left as the provider gives it.
  const mine = wanted(language());
  const startOf = (f) => {
    if (portal) return;
    st.audio = startAudio(f.audio, st.chose.sound !== undefined ? st.chose.sound : mine.sound);
    if (st.chose.quality === undefined) st.quality = startQuality(f, startPrefs.quality);
  };
  /** The subtitles to show: those chosen by hand (in another file, those like them), else what Settings ask for. */
  const chooseSubtitle = (texts, tracks, selected) => {
    if (portal) return;
    const moved = st.moved;
    st.moved = false;
    if (st.chose.sub !== undefined) {
      if (moved) {
        const like = sameSubtitle(texts, st.chose.sub);
        st.sub = like ? like.id : null;
      }
      return;
    }
    const list = tracks || [];
    const heard = list.find((a) => a.ord === selected) || list.find((a) => a.default) || list[0];
    const pick = startSubtitle(texts, mine.rule, mine.subtitles, short(heard && heard.language));
    st.sub = pick ? pick.id : null;
  };
  startOf(file);
  // Before the server has answered, from what the title's page knows of the file: a television is handed the film
  // with these.
  chooseSubtitle(file.subtitles, file.audio, st.audio);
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
  const optionsBtn = h('button', { class: 'text-btn', type: 'button', 'aria-haspopup': 'true', 'aria-label': t('Audio, subtitles and quality'),
    title: t('Audio, subtitles and quality'), onclick: () => toggleMenu() }, icon('gear'));
  // Lists the televisions the server knows, and AirPlay where the browser has it.
  // A film of the library, or one of the provider's: the server hands a television either.
  const tvBtn = h('button', { class: 'icon-btn', type: 'button', 'aria-haspopup': 'true', 'aria-label': t('Play on a television'), title: t('Play on a television'), onclick: () => toggleTvMenu() }, icon('tv'));
  const onTvText = h('span', {});
  const onTv = h('span', { class: 'on-tv', hidden: true }, icon('tv'), onTvText);
  // A few numbers in a corner of the picture, for whoever asked for them. It takes no presses and sits clear of
  // the middle and of the subtitles: the picture stays the picture.
  const statsBox = h('div', { class: 'p-stats', hidden: true });
  // What became of the subtitles asked for, while they are on their way or if they never come.
  const subNote = h('div', { class: 'sub-note', role: 'status', hidden: true });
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
          h('button', { class: 'icon-btn', type: 'button', 'aria-label': t('Full screen'), onclick: () => fullscreen() }, icon('full'))))),
    statsBox, subNote);
  // ── television ──
  function closeMenu() {
    if (st.menu) { st.menu.remove(); st.menu = null; }
    optionsBtn.setAttribute('aria-expanded', 'false');
    tvBtn.setAttribute('aria-expanded', 'false');
    paintStats();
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
    paintStats();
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
      // A film of the provider's library is asked for by its own number, in the version chosen.
      status = await api.post('/cast/play', portal
        ? { tv: tv.id, portal: detail.id, version: st.version || undefined, start: Math.max(0, at || 0), quality: st.tvQuality }
        : { tv: tv.id, file: file.id, start: Math.max(0, at || 0), audio: st.audio, subtitle: st.sub, quality: st.tvQuality });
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
    st.tv = { id: tv.id, name: tv.name, state: now.state, position: now.position, duration: now.duration, at: performance.now(), ...travels(now) };
    if (now.duration) st.duration = now.duration;
    if (now.audio !== undefined && now.audio !== null) st.audio = now.audio;
    if (portal) st.version = now.version || st.version;
    paintOnTv();
    paintStats();
    // Nothing is watched on this screen meanwhile, so how the film travels is said right here.
    mid.replaceChildren(h('div', { class: 'tv-card' }, icon('tv'), h('b', { class: 'tv-state' }), h('span', { class: 'tv-what' }, title.textContent),
      h('small', { class: 'tv-flow' }), h('small', { class: 'tv-gone' }), h('small', { class: 'tv-times' }), h('small', { class: 'tv-slow', hidden: true }),
      h('div', { class: 'tv-acts' },
        h('button', { class: 'btn tv-quality', type: 'button', 'aria-haspopup': 'true', onclick: () => toggleMenu(true) }),
        h('button', { class: 'btn', type: 'button', onclick: () => backHere() }, t('Play here instead')))));
    paintTvState();
    clearTimeout(st.tvTimer);
    clearInterval(st.tvTick);
    st.tvTimer = setTimeout(pollTv, 800);
    st.tvTick = setInterval(paint, 500);
    return true;
  }
  /** What a television's status says of how the film travels to it; nothing of it from a server that does not say. */
  function travels(now) {
    return { quality: now.quality || 'auto', qualities: now.qualities || [], rates: now.quality_kbps || [], transcode: now.transcode || null,
      source: now.source || null, flow: now.flow || null, converted: !!now.converted, versions: now.versions || [] };
  }
  function paintTvState() {
    const now = st.tv;
    if (!now) return;
    const going = now.state === 'playing' || now.state === 'buffering' || now.state === 'starting';
    playBtn.replaceChildren(icon(going ? 'pause' : 'play'));
    playBtn.setAttribute('aria-label', going ? t('Pause') : t('Play'));
    const line = mid.querySelector('.tv-state');
    if (line) line.textContent = { starting: t`Starting on ${now.name}…`, buffering: t`Loading on ${now.name}…`, paused: t`Paused on ${now.name}` }[now.state] || t`Playing on ${now.name}`;
    const put = (name, words) => {
      const el = mid.querySelector(name);
      if (!el) return;
      el.textContent = words.filter(Boolean).join(' · ');
      el.hidden = !el.textContent;
    };
    const flow = now.flow;
    // The picture that goes out with what the whole film comes to in it; then what has gone, and how fast it goes.
    put('.tv-flow', [picture(now), whole(flow)]);
    put('.tv-gone', [flow ? gone(flow) : '']);
    const converting = now.converted && !(now.transcode && now.transcode.copy);   // not a picture passed on untouched
    // How far away the television is from the server, and the server from this device; and how much of the stream
    // is ready beyond what the television has fetched: converted, or for a picture passed on untouched only made.
    const ahead = flow && flow.ahead !== undefined ? Math.round(flow.ahead) : null;
    put('.tv-times', [flow && flow.tv_ms ? t`Television ${wait(flow.tv_ms)}` : '', st.away.ms !== null ? t`Server ${wait(st.away.ms)}` : '',
      ahead === null ? '' : converting ? t`${ahead} s converted ahead` : t`${ahead} s ready ahead`]);
    put('.tv-slow', [flow && converting && flow.wait_ms >= SLOW_MS ? t('The server converts more slowly than the film plays: a lower quality will keep up.') : '']);
    // The quality asked for, one press from changing it. A server that offers none has no button for it.
    const quality = mid.querySelector('.tv-quality');
    if (quality) {
      quality.textContent = t`Quality: ${now.quality === 'auto' ? t('Automatic') : `${now.quality}p`}`;
      quality.hidden = !now.qualities.length;
    }
    paint();
  }
  async function pollTv() {
    const me = st.tv;
    if (!me || st.closed) return;
    const asked = performance.now();
    const list = await televisions();
    if (st.tv !== me || st.closed) return;
    if (!list) { st.tvTimer = setTimeout(pollTv, 2000); return; }
    // The answer's own time, there and back, is how far away the server is.
    st.away.add(performance.now() - asked);
    const tv = list.tvs.find((one) => one.id === me.id);
    const p = tv && tv.playing;
    if (!p || (portal ? p.portal !== detail.id : p.file !== file.id || p.portal)) { leaveTv(t`${me.name} is playing something else now.`); return; }
    Object.assign(me, { state: p.state, position: p.position, duration: p.duration, at: performance.now(), ...travels(p) });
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
    if (detail.next && !isExtra && startPrefs.next) { playNext(tv); return; }
    clearTimeout(st.tvTimer);
    clearInterval(st.tvTick);
    st.tv = null;
    close();
  }

  function describe() {
    const words = labels(detail, file, isExtra);
    title.textContent = words.title;
    subtitle.textContent = words.subtitle;
    nextBtn.hidden = !(detail.next && !isExtra);
    if ('mediaSession' in navigator) {
      navigator.mediaSession.metadata = new MediaMetadata({
        title: title.textContent,
        artist: detail.root_title || '',
        artwork: detail.images.poster ? [{ src: sized(detail.images.poster, 480) }] : [],
      });
    }
  }

  // ── source handling ──
  function dropSource() {
    if (st.hls) { st.hls.destroy(); st.hls = null; }
    if (st.info && st.info.session) api.del(`/hls/${st.info.session}`).catch(() => {});
    if (st.info && st.info.relay) api.del(`/portal/relay/${st.info.relay}`).catch(() => {});
    st.flow = null;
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
      const asked = { caps: capabilities(), audio: st.audio, quality: st.quality, start: at, force_transcode: st.force };
      info = portal ? await api.post('/portal/play', { id: detail.id, version: st.version, ...asked }) : await api.post(`/files/${file.id}/playback`, asked);
    } catch (e) {
      notice(t('This cannot be played'), e.message, { label: t('Try again'), run: () => load(at) });
      return;
    }
    if (st.closed) {
      if (info.session) api.del(`/hls/${info.session}`).catch(() => {});
      if (info.relay) api.del(`/portal/relay/${info.relay}`).catch(() => {});
      return;
    }
    dropSource();
    st.info = info;
    if (portal) st.version = info.version || null;
    st.duration = info.duration || 0;
    st.audio = info.audio_selected;
    chooseSubtitle(info.subtitles, info.audio, info.audio_selected);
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
    subGuard = performance.now() + 4000;
    applySubtitle();
    pollStats();
    if (paused) showBigPlay();
    else video.play().catch(() => showBigPlay());
  }

  // ── how it travels ──
  /** The seconds of film this device holds beyond where it plays; null before it holds any. */
  function buffered() {
    const p = video.currentTime;
    for (let i = 0; i < video.buffered.length; i++) {
      if (video.buffered.start(i) <= p + 0.5 && video.buffered.end(i) >= p) return video.buffered.end(i) - p;
    }
    return video.buffered.length ? 0 : null;
  }
  function paintStats() {
    // On a television the card in the middle says it; under an open menu the corner is the menu's.
    const show = st.stats && !st.tv && !st.menu && !!st.info && !st.closed;
    statsBox.hidden = !show;
    if (!show) return;
    const info = st.info;
    const lines = [[picture(info), whole(st.flow)].filter(Boolean).join(' · '), st.flow ? gone(st.flow) : ''];
    const held = st.airplayOn ? null : buffered();
    lines.push([st.away.ms !== null ? t`Server ${wait(st.away.ms)}` : '', held !== null ? t`${Math.round(held)} s buffered` : ''].filter(Boolean).join(' · '));
    const dropped = video.getVideoPlaybackQuality ? video.getVideoPlaybackQuality().droppedVideoFrames : 0;
    if (dropped > 0) lines.push(tn(dropped, '{0} frame dropped', '{0} frames dropped'));
    const converting = info.method === 'hls' && !(info.transcode && info.transcode.copy);   // not a picture passed on untouched
    if (st.flow && converting && st.flow.wait_ms >= SLOW_MS) lines.push(t('The server converts more slowly than the film plays.'));
    statsBox.replaceChildren(...lines.filter(Boolean).map((line) => h('span', {}, line)));
  }
  /** Asks the server what it has sent of this film, every two seconds while the numbers are shown. */
  async function pollStats() {
    clearTimeout(st.statsTimer);
    if (st.closed || !st.stats) { paintStats(); return; }
    const play = st.info && st.info.play;
    if (play && !st.tv && !document.hidden) {
      const asked = performance.now();
      try {
        const told = await api.get(`/plays/${play}`);
        st.away.add(performance.now() - asked);
        if (st.info && st.info.play === play) st.flow = told.flow;
      } catch { /* a server that does not count, or a film it counts no longer: what this browser knows is shown */ }
      if (st.closed) return;
    }
    paintStats();
    clearTimeout(st.statsTimer);
    st.statsTimer = setTimeout(pollStats, 2000);
  }
  function toggleStats() {
    st.stats = !st.stats;
    try { localStorage.setItem(STATS, st.stats ? '1' : '0'); } catch { /* storage unavailable: it lasts as long as this page */ }
    pollStats();
  }

  function applySubtitle() {
    for (const el of video.querySelectorAll('track')) el.track.mode = el.dataset.id === st.sub ? 'showing' : 'disabled';
    watchSubtitle();
  }
  // A browser may switch a track on by itself as a film's tracks arrive: Chrome shows the first of them as well
  // once any is showing, which subtitles that are on from the start are. For a moment after a film is loaded only
  // the track chosen here stays on. After that the tracks are left alone, so that a browser's own controls (the
  // player an iPhone puts over the page) can still change them.
  let subGuard = 0;
  video.textTracks.addEventListener('change', () => {
    if (performance.now() > subGuard) return;
    for (const el of video.querySelectorAll('track')) {
      const mode = el.dataset.id === st.sub ? 'showing' : 'disabled';
      if (el.track.mode !== mode) el.track.mode = mode;
    }
  });

  // Subtitles inside a film are read out of the whole file the first time they are asked for: for a large film on a
  // network drive that takes minutes, and a player that shows nothing meanwhile looks broken. So the picture says
  // that they are on their way, and says so too if they never come.
  let subTimer = 0;
  function watchSubtitle() {
    clearTimeout(subTimer);
    const el = [...video.querySelectorAll('track')].find((x) => x.dataset.id === st.sub);
    const say = (text) => { subNote.textContent = text; subNote.hidden = !text; };
    if (!el || el.readyState === 2) { say(''); return; }
    const failed = () => {
      clearTimeout(subTimer);
      if (st.sub !== el.dataset.id) return;
      say(t('These subtitles could not be loaded.'));
      subTimer = setTimeout(() => say(''), 10000);
    };
    if (el.readyState === 3) { failed(); return; }
    say('');
    // Words already at hand come at once: only a wait worth mentioning is mentioned.
    subTimer = setTimeout(() => {
      say(t('Loading subtitles…'));
      subTimer = setTimeout(() => say(t('Loading subtitles: the first time, the server reads them out of the whole film, which takes minutes for a large one on a network drive.')), 4000);
    }, 700);
    el.addEventListener('load', () => { if (st.sub === el.dataset.id) { clearTimeout(subTimer); say(''); } }, { once: true });
    el.addEventListener('error', failed, { once: true });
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
    // A film sent to a television straight from its page was never asked for here: the file's own lists say
    // what sound and subtitles it has.
    const info = st.info || (st.tv ? { audio: file.audio || [], subtitles: file.subtitles || [], qualities: [] } : null);
    optionsBtn.setAttribute('aria-expanded', String(open && !!info));
    if (!open || !info) return;
    const item = (label, checked, fn, disabled, small, hint) =>
      h('button', { type: 'button', role: 'menuitemradio', 'aria-checked': String(checked), disabled, title: hint || label, onclick: () => { toggleMenu(false); fn(); optionsBtn.focus(); } },
        h('span', { class: 'grow' }, label), small ? h('small', {}, small) : null);
    // Each choice is a column of its own under its icon, side by side, so that all of them are in sight at once.
    const column = (key, glyph, name, note, items) => h('div', { class: 'col', role: 'group', 'aria-label': name, 'data-section': key },
      h('h3', { title: note ? `${name}: ${note}` : name }, icon(glyph), h('span', { class: 'sr-only' }, name), note ? h('small', {}, note) : null),
      h('div', { class: 'picks' }, items));
    const columns = [];
    // The versions the provider gives a film of its library in: another one is asked for from where the film is,
    // here or on the television.
    const versions = (st.tv && st.tv.versions && st.tv.versions.length ? st.tv.versions : info.versions) || [];
    if (versions.length > 1) {
      columns.push(column('version', 'film', t('Version'), null,
        versions.map((v) => item(v, v === st.version, () => { st.version = v; if (st.tv) castTo(st.tv, tvPosition()); else load(video.currentTime); }))));
    }
    // (On a television a film of the provider's library goes with the sound the provider gives it first.)
    if (info.audio.length > 1 && !(portal && st.tv)) {
      columns.push(column('audio', 'sound', t('Audio'), null,
        info.audio.map((a) => item(a.label, a.ord === st.audio, () => { st.audio = a.ord; st.chose.sound = short(a.language); if (st.tv) castTo(st.tv, tvPosition()); else load(video.currentTime); }))));
    }
    // A television takes subtitles with the film: changing them hands it over again, from where it is.
    const subtitle = (id) => {
      st.sub = id;
      st.chose.sub = id === null ? null : info.subtitles.find((s) => s.id === id) || null;
      if (st.tv) castTo(st.tv, tvPosition());
      else applySubtitle();
    };
    columns.push(column('subtitles', 'subtitles', t('Subtitles'), null, [item(t('Off'), st.sub === null, () => subtitle(null)),
      ...info.subtitles.map((s) => item(s.label, s.id === st.sub, () => subtitle(s.id), !s.supported))]));
    // Each quality with what it sends in a second; and, on pointing at it, the most the whole film comes to in it:
    // what to weigh against a narrow line, or a metered one.
    const rate = (rates, i) => (rates && rates[i] ? fmt.rate(rates[i]) : '');
    const about = (rates, i) => (rates && rates[i] ? [fmt.rate(rates[i]), upTo(rates[i], st.duration)].filter(Boolean).join(' · ') : '');
    if (st.tv) {
      // A television is handed the film again in the quality chosen, from where it is.
      const tv = st.tv;
      const now = !tv.transcode ? t('original file') : tv.transcode.copy ? t('original picture, repackaged') : t`converting to ${tv.transcode.height}p`;
      const choose = (q) => { st.tvQuality = q; castTo(tv, tvPosition()); };
      if (tv.qualities.length) {
        columns.push(column('quality', 'quality', t('Quality'), now, [item(t('Automatic'), tv.quality === 'auto', () => choose('auto')),
          ...tv.qualities.map((q, i) => item(`${q}p`, tv.quality === String(q), () => choose(String(q)), false, rate(tv.rates, i), `${q}p: ${about(tv.rates, i)}`))]));
      }
    } else if (info.qualities.length) {
      const now = info.method !== 'hls' ? t('original file') : info.transcode.copy ? t('original picture, repackaged') : t`converting to ${info.transcode.height}p`;
      const quality = (q) => { st.quality = q; st.chose.quality = q; load(video.currentTime); };
      columns.push(column('quality', 'quality', t('Quality'), now, [item(t('Automatic'), st.quality === 'auto', () => quality('auto')),
        ...info.qualities.map((q, i) => item(`${q}p`, st.quality === String(q), () => quality(String(q)), false,
          rate(info.quality_kbps, i), `${q}p: ${about(info.quality_kbps, i)}`))]));
    }
    // How the film travels, in numbers in the corner of the picture: one icon switches them on and off.
    const numbers = st.tv ? null : h('button', { type: 'button', class: 'numbers', role: 'menuitemcheckbox', 'aria-checked': String(st.stats),
      'aria-label': t('Show the numbers in the corner'), title: t('Show the numbers in the corner'),
      onclick: () => { toggleMenu(false); toggleStats(); optionsBtn.focus(); } }, icon('numbers'));
    st.menu = h('div', { class: 'menu', role: 'menu', 'data-kind': 'options', 'aria-label': t('Audio, subtitles and quality') }, h('div', { class: 'cols' }, columns), numbers);
    root.querySelector('.chrome').append(st.menu);
    paintStats();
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
  // A panel or list that is open closes at a press anywhere else in the player, as menus do: a press on the picture
  // then only closes it, and one on a control closes it and does what that control does.
  let closedAt = 0;
  root.addEventListener('pointerdown', (e) => {
    if (!st.menu || st.menu.contains(e.target) || optionsBtn.contains(e.target) || tvBtn.contains(e.target)) return;
    closeMenu();
    closedAt = Date.now();
  }, true);
  video.addEventListener('click', () => {
    if (Date.now() - closedAt < 600) return;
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
      case 'i': if (st.tv) handled = false; else toggleStats(); break;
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
    // A film of the provider's library is kept track of by its own number, beside the library's.
    const path = portal ? '/portal/progress' : `/items/${detail.id}/progress`;
    const sent = portal ? { id: detail.id, position: body.position, duration: body.duration } : body;
    if (event === 'stop' && navigator.sendBeacon) {
      navigator.sendBeacon(`/api/v1${path}`, new Blob([JSON.stringify(sent)], { type: 'application/json' }));
    } else {
      api.post(path, sent).catch(() => {});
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
  document.addEventListener('visibilitychange', onShown);
  video.addEventListener('durationchange', () => {
    if (!st.duration && isFinite(video.duration)) st.duration = video.duration;
    paint();
    paintChapters();
  });
  video.addEventListener('ended', () => {
    report('ended');
    // The next episode by itself, unless this device asks not to (Settings → This device).
    if (detail.next && !isExtra && startPrefs.next) playNext();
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
    if (portal) {
      detail = portalDetail(portal, next);
      st.audio = null;
      st.version = null;
      describe();
      if (tv) castTo(tv, 0);
      else load(0);
      return;
    }
    detail = await api.get(`/items/${next.id}`);
    file = tv ? detail.files[0] : autoVersion(detail.files);
    st.audio = null;
    if (file) {
      // The next episode starts as this device asks, or as was chosen by hand in the last one.
      startOf(file);
      st.sub = null;
      st.moved = true;
      if (tv) chooseSubtitle(file.subtitles, file.audio, st.audio);
    }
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
    clearTimeout(st.statsTimer);
    clearInterval(st.tvTick);
    document.removeEventListener('keydown', onKey, true);
    document.removeEventListener('visibilitychange', onShown);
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
  // Back in view: the numbers are asked for again at once, not at the next turn of their clock.
  function onShown() { if (!document.hidden && st.stats && !st.closed) pollStats(); }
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
