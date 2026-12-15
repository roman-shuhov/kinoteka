// What the server is doing, for its owner: how many requests it answered, how much it sent, how long its answers
// took, what is going on right now, and how much room the disks have. Opened from Settings; the numbers are the
// server's own count since it started, and the page asks again every few seconds.

import { api } from './api.js';
import { h, icon, fmt } from './ui.js';
import { t, tn, language } from './i18n.js';

const EVERY = 5000;
/** A disk with less than a tenth of it left, or less than ten gigabytes, is nearly full. */
const nearlyFull = (d) => d.total > 0 && (d.free / d.total < 0.1 || d.free < 10 * 1024 ** 3);

const number = (n) => Number(n || 0).toLocaleString(language());
/** A big count, short enough for a tile: 1,284 as it is, 128,400 as "128K". */
const short = (n) => (n < 100000 ? number(n) : new Intl.NumberFormat(language(), { notation: 'compact', maximumFractionDigits: 1 }).format(n));
const bytes = (n) => fmt.bytes(n) || t('0 B');
// The server counts whole milliseconds: an answer that took less than one is said to have, not to have taken none.
const wait = (ms) => (ms === null || ms === undefined ? '–' : ms < 1 ? t('under 1 ms') : ms < 1000 ? t`${ms} ms` : t`${(ms / 1000).toFixed(ms < 10000 ? 1 : 0)} s`);

function uptime(seconds) {
  const d = Math.floor(seconds / 86400), hh = Math.floor((seconds % 86400) / 3600), m = Math.floor((seconds % 3600) / 60);
  if (d) return t`${d} d ${hh} h`;
  if (hh) return t`${hh} h ${m} min`;
  return m ? t`${m} min` : t('less than a minute');
}

/** A headline number: what it is, the number, and a line that places it. */
const tile = (label, value, note) => h('div', { class: 'ops-tile' }, h('div', { class: 'label' }, label), h('div', { class: 'value' }, value),
  note ? h('div', { class: 'aside' }, note) : null);

/** The top of an axis: the next round number above the largest value. */
function roundUp(x) {
  if (!(x > 0)) return 1;
  const p = 10 ** Math.floor(Math.log10(x));
  const m = x / p;
  return (m <= 1 ? 1 : m <= 2 ? 2 : m <= 5 ? 5 : 10) * p;
}

/** The axis for a number of bytes: round in the unit the largest value is read in. */
function byteAxis(max) {
  const unit = 1024 ** Math.min(4, Math.max(0, Math.floor(Math.log(Math.max(max, 1)) / Math.log(1024))));
  return roundUp(max / unit) * unit;
}

const minuteName = (ago) => (ago === 0 ? t('This minute, so far') : tn(ago, '{0} minute ago', '{0} minutes ago'));

/**
 * One measure, minute by minute over the last hour, as columns. The pointer, a finger or the arrow keys pick a
 * minute; its number shows over it. `said` writes a value as the reader should see it.
 */
function minuteChart(title, minutes, value, said, top) {
  const tip = h('div', { class: 'ops-tip', hidden: true });
  const bars = minutes.map((m) => h('i', { style: { height: `${Math.max(value(m) > 0 ? 2 : 0, (value(m) / top) * 100)}%` } }));
  const cols = bars.map((bar) => h('span', { class: 'col' }, bar));
  const plot = h('div', { class: 'plot', tabindex: '0', role: 'img', 'aria-label': t`${title}: the last hour, minute by minute. The arrow keys read it out.` }, cols, tip);
  let at = -1;
  const show = (i) => {
    at = Math.max(0, Math.min(minutes.length - 1, i));
    cols.forEach((c, n) => c.classList.toggle('on', n === at));
    tip.replaceChildren(h('b', {}, said(value(minutes[at]))), h('span', {}, minuteName(minutes[at].ago)));
    tip.hidden = false;
    // Over its column, and inside the plot at either end.
    const x = cols[at].offsetLeft + cols[at].offsetWidth / 2;
    const half = tip.offsetWidth / 2;
    tip.style.left = `${Math.max(half, Math.min(plot.clientWidth - half, x))}px`;
    plot.setAttribute('aria-description', `${minuteName(minutes[at].ago)}: ${said(value(minutes[at]))}`);
  };
  const hide = () => { at = -1; tip.hidden = true; cols.forEach((c) => c.classList.remove('on')); };
  plot.addEventListener('pointermove', (e) => {
    const box = plot.getBoundingClientRect();
    show(Math.floor(((e.clientX - box.left) / box.width) * minutes.length));
  });
  plot.addEventListener('pointerleave', () => { if (document.activeElement !== plot) hide(); });
  plot.addEventListener('focus', () => { if (at < 0) show(minutes.length - 1); });
  plot.addEventListener('blur', hide);
  plot.addEventListener('keydown', (e) => {
    const step = { ArrowLeft: -1, ArrowRight: 1, Home: -minutes.length, End: minutes.length }[e.key];
    if (!step) return;
    e.preventDefault();
    show((at < 0 ? minutes.length - 1 : at) + step);
  });
  return h('figure', { class: 'ops-chart' }, h('figcaption', {}, title),
    h('div', { class: 'frame' },
      h('div', { class: 'ticks', 'aria-hidden': 'true' }, [top, top / 2, 0].map((v) => h('span', {}, said(v)))),
      plot,
      h('div', { class: 'when', 'aria-hidden': 'true' }, h('span', {}, t('An hour ago')), h('span', {}, t('30 min ago')), h('span', {}, t('Now')))));
}

/** The same minutes as a table: every number without hovering, and for a screen reader. */
function minuteTable(minutes) {
  const rows = minutes.filter((m) => m.requests || m.sent).reverse();
  return h('details', { class: 'ops-table' }, h('summary', {}, t('The last hour as a table')),
    rows.length ? h('table', { class: 'ops-grid' },
      h('thead', {}, h('tr', {}, h('th', { scope: 'col' }, t('Minute')), h('th', { scope: 'col' }, t('Requests')), h('th', { scope: 'col' }, t('Data sent')))),
      h('tbody', {}, rows.map((m) => h('tr', {}, h('th', { scope: 'row' }, minuteName(m.ago)), h('td', {}, number(m.requests)), h('td', {}, bytes(m.sent))))))
      : h('p', { class: 'hint' }, t('Nothing was asked of the server in the last hour.')));
}

const KINDS = () => ({
  pages: [t('Pages'), t('the web client’s own files')],
  data: [t('Lists and details'), t('what pages and apps ask the server')],
  pictures: [t('Pictures'), t('posters, backgrounds, photos')],
  media: [t('Films and music'), t('files, converted streams, televisions')],
});

function kindTable(ops) {
  const names = KINDS();
  // On a narrow screen the two last columns go: the tiles above say how slow the slow answers were, and how many failed.
  return h('div', { class: 'ops-scroll' }, h('table', { class: 'ops-grid' },
    h('thead', {}, h('tr', {}, h('th', { scope: 'col' }, t('In the last hour')), h('th', { scope: 'col' }, t('Requests')), h('th', { scope: 'col' }, t('Data sent')),
      h('th', { scope: 'col' }, t('Usual answer')),
      h('th', { scope: 'col', class: 'wide', title: t('Nineteen answers in twenty came within this time.') }, t('Slow answers')),
      h('th', { scope: 'col', class: 'wide' }, t('Failed')))),
    h('tbody', {}, ops.kinds.map((k) => h('tr', {},
      h('th', { scope: 'row' }, (names[k.kind] || [k.kind])[0], h('span', {}, (names[k.kind] || [])[1] || '')),
      h('td', {}, number(k.requests)), h('td', {}, bytes(k.sent)), h('td', {}, wait(k.usual_ms)), h('td', { class: 'wide' }, wait(k.long_ms)),
      h('td', { class: `wide${k.failed ? ' bad' : ''}` }, number(k.failed)))))));
}

const HOLDS = (what) => (what === 'data' ? t('Kinoteka’s own data') : what);
const KEPT = () => ({ database: t('the database'), artwork: t('artwork and fetched media'), cache: t('pictures made ready'), conversions: t('films being converted') });

/** One disk: what is on it, how full it is as a bar, and how much room is left in words. */
function diskRow(d) {
  const what = h('div', { class: 'what' }, h('b', {}, d.holds.map(HOLDS).join(', ')), h('span', {}, d.path));
  if (d.total === null || d.total === undefined) {
    return h('li', { class: 'ops-disk gone' }, what, h('div', { class: 'state bad' }, icon('info'), t('Cannot be reached right now')));
  }
  const used = d.total ? Math.min(100, Math.max(0, ((d.total - d.free) / d.total) * 100)) : 0;
  const full = nearlyFull(d);
  return h('li', { class: `ops-disk${full ? ' full' : ''}` }, what,
    h('div', { class: 'bar', role: 'meter', 'aria-valuemin': '0', 'aria-valuemax': '100', 'aria-valuenow': String(Math.round(used)),
      'aria-label': t`${Math.round(used)}% of the disk is in use` }, h('i', { style: { width: `${used}%` } })),
    h('div', { class: 'state' }, full ? h('span', { class: 'bad' }, icon('info'), t('Nearly full')) : null,
      h('span', {}, t`${bytes(d.free)} free of ${bytes(d.total)}`)));
}

function build(ops) {
  const hour = ops.hour, total = ops.total, now = ops.now;
  const topRequests = roundUp(Math.max(...ops.minutes.map((m) => m.requests), 1));
  const topSent = byteAxis(Math.max(...ops.minutes.map((m) => m.sent), 1));
  const kept = ops.kept.filter((k) => k.bytes > 0);
  const names = KEPT();
  const busy = [
    [t('Films going out'), number(now.playing)],
    [t('Being converted'), number(now.converting)],
    [t('Scans running'), number(now.scanning)],
    now.load ? [t('Load'), t`${now.load[0].toFixed(2)} on ${now.cores} cores`] : null,
    now.memory ? [t('Memory'), bytes(now.memory)] : null,
  ].filter(Boolean);
  return [
    h('div', { class: 'page-head' }, h('h1', {}, t('Ops')),
      h('span', { class: 'ops-up' }, t`Running for ${uptime(ops.uptime)}, version ${ops.version}`),
      h('a', { class: 'btn', href: '#/settings' }, t('Settings'))),
    h('div', { class: 'ops-tiles' },
      tile(t('Requests in the last hour'), short(hour.requests), t`${short(total.requests)} since the start`),
      tile(t('Data sent in the last hour'), bytes(hour.sent), t`${bytes(total.sent)} since the start`),
      tile(t('Usual answer'), wait(hour.usual_ms), hour.long_ms === null ? t('No answers in the last hour') : t`19 in 20 within ${wait(hour.long_ms)}`),
      tile(t('Failed answers in the last hour'), number(hour.failed),
        hour.failed ? h('span', { class: 'bad' }, icon('info'), t('The server’s log says what went wrong')) : t`${number(total.failed)} since the start`)),
    h('div', { class: 'ops-charts' },
      minuteChart(t('Requests a minute'), ops.minutes, (m) => m.requests, number, topRequests),
      minuteChart(t('Data sent a minute'), ops.minutes, (m) => m.sent, bytes, topSent)),
    minuteTable(ops.minutes),
    h('section', {}, h('h2', {}, t('What was asked for')), kindTable(ops)),
    h('section', {}, h('h2', {}, t('Right now')),
      h('dl', { class: 'facts' }, busy.map(([k, v]) => h('div', {}, h('dt', {}, k), h('dd', {}, v))))),
    h('section', {}, h('h2', {}, t('Disk space')),
      h('ul', { class: 'ops-disks' }, ops.disks.map(diskRow)),
      kept.length ? h('p', { class: 'hint' }, t`Of that, Kinoteka keeps ${bytes(kept.reduce((sum, k) => sum + k.bytes, 0))} itself: ${kept.map((k) => `${names[k.what] || k.what} ${bytes(k.bytes)}`).join(', ')}.`) : null),
  ];
}

export async function opsView(ctx) {
  const page = h('div', { class: 'page ops' });
  page.replaceChildren(...build(await api.get('/ops')));
  const again = () => ctx.later(async () => {
    // Gone to another page: no more asking.
    if (!page.isConnected) return;
    // While a minute of a chart is being read, or the table is open, the page keeps still.
    if (!page.querySelector('.ops-chart .plot:hover, .ops-chart .plot:focus, .ops-table[open]')) {
      try {
        const ops = await api.get('/ops');
        if (page.isConnected) page.replaceChildren(...build(ops));
      } catch { /* the next try says so, or works */ }
    }
    if (page.isConnected) again();
  }, EVERY);
  again();
  return page;
}
