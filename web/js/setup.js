// The first-run wizard: folders, details from the internet, access.
// Three short steps. Each can be left as it is, the whole thing can be
// skipped, and everything it sets can be changed later under Settings.

import { api } from './api.js';
import { h, run } from './ui.js';
import { who, loadWho } from './auth.js';
import { pickFolder, languageSelect, LANGUAGE_HINT, AUTO_FETCH_HINT, HOME_TEXT, OUTSIDE_TEXT } from './settings.js';
import { t, tn } from './i18n.js';

const KINDS = { movies: t('Movies'), shows: t('TV shows'), photos: t('Photos'), homevideos: t('Home videos') };
// What one library holds, for "18 movies": [one, many].
const NOUNS = { movies: ['{0} movie', '{0} movies'], shows: ['{0} show', '{0} shows'], photos: ['{0} photo', '{0} photos'], homevideos: ['{0} video', '{0} videos'] };

const field = (label, control, hint) => h('label', { class: 'field' }, h('span', {}, label), control, hint ? h('span', { class: 'hint' }, hint) : null);

/** Mutually exclusive buttons that only record a choice; nothing is saved until the step is left. */
function choice(label, options, state, key, onChange) {
  const group = h('div', { class: 'seg wrap', role: 'group', 'aria-label': label });
  const paint = () => [...group.children].forEach((b) => b.setAttribute('aria-pressed', String(b.value === state[key])));
  for (const [value, text] of options) {
    group.append(h('button', { type: 'button', value, onclick: () => { state[key] = value; paint(); onChange(); } }, text));
  }
  paint();
  return group;
}

export async function setupWizard({ onDone }) {
  const d = await api.get('/setup');
  const root = h('div', { class: 'setup' });
  // What the person has chosen so far. Kept across steps, so going back loses nothing.
  const folders = d.suggestions.map((s) => ({ path: s.path, kind: s.kind, on: true, entries: s.entries, added: false }));
  const details = { key: '', language: d.tmdb.language, auto: !!d.tmdb.auto };
  const access = { name: '', password: '', home: d.access.home, outside: d.access.outside };
  let timer = 0;

  const skip = () => h('button', { class: 'btn quiet', type: 'button', onclick: (e) => run(e.currentTarget, finish) }, t('Skip setup'));
  async function finish() {
    clearTimeout(timer);
    await api.post('/setup/finish');
    await loadWho();
    onDone();
  }

  /** One screen of the wizard: where we are, a heading, the content, and what comes next. */
  function frame(n, title, body, buttons) {
    clearTimeout(timer);
    const where = n ? [h('p', { class: 'where' }, t`Step ${n} of 3`),
      h('div', { class: 'bars', 'aria-hidden': 'true' }, [1, 2, 3].map((i) => h('i', { class: i <= n ? 'on' : '' })))] : null;
    root.replaceChildren(h('div', { class: 'setup-card' }, where, h('h1', {}, title), body, h('div', { class: 'btn-row setup-next' }, buttons)));
    window.scrollTo(0, 0);
    const heading = root.querySelector('h1');
    heading.tabIndex = -1;
    heading.focus({ preventScroll: true });
  }

  // ── 1. Folders ─────────────────────────────────────────────────────────
  function foldersStep() {
    const list = h('ul', { class: 'list pick-rows' });
    const paint = () => {
      list.hidden = !folders.length;
      list.replaceChildren(...folders.map((f) => {
        const kind = h('select', { 'aria-label': t`What is in ${f.path}`, disabled: f.added, onchange: (e) => { f.kind = e.target.value; } },
          Object.entries(KINDS).map(([k, label]) => h('option', { value: k, selected: f.kind === k }, label)));
        const box = h('input', { type: 'checkbox', checked: f.on, disabled: f.added, 'aria-label': t`Add ${f.path}`, onchange: (e) => { f.on = e.target.checked; } });
        return h('li', {}, h('label', { class: 'choice' }, box,
          h('span', { class: 'main' }, h('b', { class: 'path' }, f.path),
            h('span', {}, f.added ? t('Added to the library') : f.entries ? tn(f.entries, '{0} item inside', '{0} items inside') : t('You chose this folder')))), kind);
      }));
    };
    paint();
    const next = h('button', { class: 'btn primary', type: 'button', onclick: () => run(next, async () => {
      // One library per kind, holding all of its folders.
      for (const [kind, label] of Object.entries(KINDS)) {
        const mine = folders.filter((f) => f.on && !f.added && f.kind === kind);
        if (!mine.length) continue;
        await api.post('/libraries', { name: label, kind, paths: mine.map((f) => f.path) });
        mine.forEach((f) => { f.added = true; });
      }
      detailsStep();
    }) }, t('Continue'));
    frame(1, t('Where are your films and photos?'), h('div', {},
      h('p', { class: 'lede' }, t('Point Kinoteka at the folders you already have. It only reads them: nothing is ever moved, renamed or deleted.')),
      d.libraries.length ? h('p', { class: 'note', style: { marginBottom: '1rem' } },
        t`Already in the library: ${d.libraries.map((l) => l.name).join(', ')}.`) : null,
      folders.length ? h('p', { style: { marginBottom: '.6rem' } }, t('These look like media folders. Untick any you do not want, and correct what is in them.'))
        : h('p', { class: 'note', style: { marginBottom: '1rem' } }, d.container
          ? t('No media folders turned up. The server runs in a container and only sees folders that were mounted into it: add yours to the Compose file under volumes (for example /srv/films:/media/movies:ro), restart the container, and open this page again.')
          : d.libraries.length ? t('No other media folders turned up in the usual places. Choose one below to add more.')
            : t`No media folders turned up in the usual places. Choose one below.${d.runs_as === 'root' ? '' : t` The server runs as ${d.runs_as} and can add any folder that user may read.`}`),
      list,
      h('button', { class: 'btn', type: 'button', style: { marginTop: '.9rem' }, onclick: async () => {
        const path = await pickFolder(folders.length ? folders[folders.length - 1].path : '/');
        if (path && !folders.some((f) => f.path === path)) {
          // The server guesses what is in it, from the folder's name or its contents; the person can always change it.
          let kind = 'movies';
          try { kind = (await api.get(`/fs/browse?path=${encodeURIComponent(path)}`)).kind || kind; } catch { /* the default will do */ }
          folders.push({ path, kind, on: true, entries: 0, added: false });
        }
        paint();
      } }, folders.length ? t('Add another folder') : t('Choose a folder'))),
    [next, skip()]);
  }

  // ── 2. Details from the internet ───────────────────────────────────────
  function detailsStep() {
    // Looking titles up needs a key: one that is saved, one that came with this copy, or one typed here.
    const hasKey = () => !!(d.tmdb.own_key || d.tmdb.builtin_key || details.key.trim());
    const auto = h('input', { type: 'checkbox', checked: !!details.auto && hasKey(), disabled: !hasKey(), onchange: (e) => { details.auto = e.target.checked; } });
    const key = h('input', { type: 'password', autocomplete: 'off', value: details.key, placeholder: t('TMDB API key or read access token'), oninput: (e) => {
      details.key = e.target.value;
      auto.disabled = !hasKey();
      if (auto.disabled) { auto.checked = false; details.auto = false; }
    } });
    const language = languageSelect(d.tmdb.languages, details.language, { onchange: (e) => { details.language = e.target.value; } });
    const keyField = field(t('TMDB key'), key, t('From themoviedb.org: your account’s settings, then API. Leave it empty to decide later.'));
    const next = h('button', { class: 'btn primary', type: 'button', onclick: () => run(next, async () => {
      const body = {};
      if (details.key.trim()) body['tmdb.api_key'] = details.key.trim();
      if (details.language !== d.tmdb.language) body['tmdb.language'] = details.language;
      if ((!!details.auto && hasKey()) !== !!d.tmdb.auto) body['fetch.auto'] = !!details.auto && hasKey();
      if (Object.keys(body).length) await api.put('/settings', body);
      accessStep();
    }) }, t('Continue'));
    frame(2, t('Descriptions, posters and trailers'), h('div', {},
      h('p', { class: 'lede' }, t('The library is built from what is in your folders: file names, NFO files, artwork. For anything that is missing, a Fetch button on each title gets it from The Movie Database (TMDB) and keeps it on this server. Nothing is fetched until you press it, unless you turn on the switch below and have every film and show fetched.')),
      d.tmdb.offline ? h('p', { class: 'note warn' }, t('The server was started in offline mode, so nothing is ever fetched. This step has nothing to set.'))
        : d.tmdb.own_key ? h('p', { class: 'status on', style: { marginBottom: '1rem' } }, h('span', { class: 'dot' }), t('A TMDB key is saved. The Fetch button is ready.'))
          : d.tmdb.builtin_key ? [h('p', { class: 'status on', style: { marginBottom: '1rem' } }, h('span', { class: 'dot' }), t('This copy comes with a TMDB key, so the Fetch button works as it is.')),
            h('details', { class: 'fine', style: { marginTop: 0 } }, h('summary', {}, t('Use my own key instead')), keyField)]
            : keyField,
      d.tmdb.offline ? null : field(t('Language of titles and details'), language, LANGUAGE_HINT),
      d.tmdb.offline ? null : h('div', { class: 'field' },
        h('label', { class: 'switch' }, auto, t('Fetch every film and show on its own')),
        h('span', { class: 'hint' }, hasKey() ? AUTO_FETCH_HINT : t`It needs a TMDB key. ${AUTO_FETCH_HINT}`))),
    [next, h('button', { class: 'btn', type: 'button', onclick: foldersStep }, t('Back')), skip()]);
  }

  // ── 3. Access ──────────────────────────────────────────────────────────
  function accessStep() {
    const has = d.access.accounts > 0;
    const name = h('input', { type: 'text', autocomplete: 'username', autocapitalize: 'none', spellcheck: false, value: access.name, oninput: (e) => { access.name = e.target.value; sync(); } });
    const password = h('input', { type: 'password', autocomplete: 'new-password', value: access.password, oninput: (e) => { access.password = e.target.value; sync(); } });
    const homeHint = h('span', { class: 'hint' });
    const outsideHint = h('span', { class: 'hint' });
    const switches = h('fieldset', { class: 'switches' },
      h('div', { class: 'field' }, h('span', {}, t('On the home network')),
        choice(t('On the home network'), [['open', t('Open')], ['watch', t('Watch freely')], ['signin', t('Sign in')]], access, 'home', () => sync()), homeHint),
      h('div', { class: 'field' }, h('span', {}, t('From outside the home network')),
        choice(t('From outside the home network'), [['off', t('Refuse')], ['devices', t('Paired devices')], ['signin', t('Sign in')]], access, 'outside', () => sync()), outsideHint));
    const locked = h('p', { class: 'aside', style: { margin: '-.3rem 0 1rem' } }, t('Fill in a name and a password to change these.'));
    function sync() {
      const ready = has || (access.name.trim() && access.password.length >= d.access.min_password);
      switches.disabled = !ready;
      locked.hidden = !!ready;
      homeHint.textContent = HOME_TEXT[access.home];
      outsideHint.textContent = access.outside === 'signin'
        ? t`${OUTSIDE_TEXT.signin} A browser that signs in from outside talks plain HTTP: put HTTPS or a VPN in front of the server for that.` : OUTSIDE_TEXT[access.outside];
    }
    sync();
    const next = h('button', { class: 'btn primary', type: 'button', onclick: () => run(next, async () => {
      const make = !has && access.name.trim() && access.password;
      if (!has && !make && (access.name.trim() || access.password)) {
        throw new Error(t('An account needs both a name and a password. Fill in both, or clear both to go without accounts.'));
      }
      if (make) {
        await api.post('/users', { name: access.name, password: access.password, role: 'admin' });
        d.access.accounts = 1;
        // Sign this browser in, so tightening access below does not shut out the person doing it.
        await api.post('/auth/login', { name: access.name, password: access.password });
      }
      await api.post('/setup/finish');
      const changed = access.home !== d.access.home || access.outside !== d.access.outside;
      if (changed && (make || has)) await api.put('/access', { home: access.home, outside: access.outside });
      await loadWho();
      doneStep();
    }) }, t('Finish'));
    frame(3, t('Who may open it'), h('div', {},
      h('p', { class: `status ${who.zone === 'home' ? 'on' : 'busy'}`, style: { marginBottom: '1rem' } }, h('span', { class: 'dot' }),
        t`You are setting this up from ${who.address}, ${who.zone === 'home' ? t('on the home network') : t('outside the home network')}.`),
      h('p', { class: 'lede' }, t('As it stands, anyone on your home network can watch and change everything, and connections from outside it are refused. That suits a household where everyone is trusted. With an account you can tighten it.')),
      has ? h('p', { class: 'note', style: { marginBottom: '1rem' } }, t('Accounts exist already. More can be added under Settings, Access.'))
        : h('div', { class: 'cols' }, field(t('Your name (optional)'), name, t('For an admin account.')), field(t('Password'), password, t`At least ${d.access.min_password} characters.`)),
      switches, has ? null : locked),
    [next, h('button', { class: 'btn', type: 'button', onclick: detailsStep }, t('Back')), has || d.needed ? skip() : null]);
  }

  // ── Done ───────────────────────────────────────────────────────────────
  function doneStep() {
    const list = h('ul', { class: 'list' });
    const watch = async () => {
      let libs = [];
      try { libs = (await api.get('/libraries')).libraries; } catch { /* try again on the next tick */ }
      list.hidden = !libs.length;
      list.replaceChildren(...libs.map((l) => {
        const busy = l.scan && l.scan.running;
        const [one, many] = NOUNS[l.kind] || ['{0} title', '{0} titles'];
        return h('li', {}, h('div', { class: 'main' }, h('b', {}, l.name),
          h('span', {}, busy ? t`Reading the folders, ${l.item_count} found so far` : l.scanned_at ? tn(l.item_count, one, many) : t('Waiting to be read'))));
      }));
      if (libs.some((l) => !l.scanned_at || (l.scan && l.scan.running))) timer = setTimeout(watch, 1500);
    };
    frame(0, t('The library is ready'), h('div', {},
      h('p', { class: 'lede' }, t('Kinoteka is reading your folders now. Titles appear as they are found; a large library takes a few minutes the first time.')),
      list,
      h('p', { class: 'lede', style: { margin: '1.4rem 0 .4rem' } }, t('On your other devices at home, open')),
      h('div', { class: 'connect' }, h('img', { class: 'qr', src: '/api/v1/connect/qr.svg', alt: t('A QR code with this address'), width: '144', height: '144' }),
        h('div', {}, h('p', { class: 'address' }, d.address),
          h('p', { class: 'aside' }, t('On a phone, point the camera at the code to open it. Added to the home screen from the browser’s menu, it opens like an app.'))))),
    [h('button', { class: 'btn primary', type: 'button', onclick: () => { clearTimeout(timer); onDone(); } }, t('Open the library'))]);
    watch();
  }

  foldersStep();
  return root;
}
