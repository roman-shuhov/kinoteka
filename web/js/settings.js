// Settings: libraries, access, the opt-in fetch, playback, plugins, hooks and updates.

import { api } from './api.js';
import { h, icon, fmt, toast, run, dialog, confirmDialog } from './ui.js';
import { who, loadWho, signOut } from './auth.js';
import { themePref } from './music.js';
import { fetchDetails, mediaCost } from './editor.js';
import { LIVE } from './castbar.js';

const KINDS = { movies: 'Movies', shows: 'TV shows', photos: 'Photos', homevideos: 'Home videos' };
const field = (label, input, hint) => h('label', { class: 'field' }, h('span', {}, label), input, hint ? h('span', { class: 'hint' }, hint) : null);

/** Lets you walk the server's folders and pick one. Resolves with a path. */
export function pickFolder(start) {
  return dialog('Choose a folder on the server', (close) => {
    const crumb = h('p', { class: 'crumb' });
    const list = h('div', { class: 'folder-list' });
    const choose = h('button', { class: 'btn primary', type: 'button' }, 'Choose this folder');
    let here = start || '/';
    async function open(path) {
      try {
        const d = await api.get(`/fs/browse${api.query({ path })}`);
        here = d.path;
        crumb.textContent = `${d.path}${d.media_files ? `   ${d.media_files} media file${d.media_files === 1 ? '' : 's'} here` : ''}`;
        list.replaceChildren(
          d.parent ? h('button', { type: 'button', onclick: () => open(d.parent) }, icon('back'), 'Up one level') : null,
          ...d.dirs.map((name) => h('button', { type: 'button', onclick: () => open(`${d.path.replace(/\/$/, '')}/${name}`) }, icon('folder'), name)));
        if (!d.dirs.length && !d.parent) list.append(h('p', { class: 'hint', style: { padding: '.8rem' } }, 'No folders here.'));
        list.scrollTop = 0;
      } catch (e) {
        toast(e.message, 'error');
      }
    }
    choose.addEventListener('click', () => close(here));
    open(here);
    return { body: h('div', {}, crumb, list), footer: [h('button', { class: 'btn', type: 'button', onclick: () => close() }, 'Cancel'), choose] };
  });
}

function libraryDialog(lib) {
  return dialog(lib ? `Edit ${lib.name}` : 'Add a library', (close) => {
    const name = h('input', { type: 'text', value: lib ? lib.name : '', required: true, placeholder: 'Movies' });
    const kind = h('select', { disabled: !!lib }, Object.entries(KINDS).map(([k, label]) => h('option', { value: k, selected: lib && lib.kind === k }, label)));
    let paths = lib ? [...lib.paths] : [];
    const list = h('ul', { class: 'list', style: { marginBottom: '.6rem' } });
    const paint = () => {
      list.hidden = !paths.length;
      list.replaceChildren(...paths.map((p) => h('li', {}, h('div', { class: 'main' }, h('span', {}, p)),
        h('button', { class: 'btn small quiet', type: 'button', onclick: () => { paths = paths.filter((x) => x !== p); paint(); } }, 'Remove'))));
    };
    paint();
    const manual = h('input', { type: 'text', placeholder: '/path/on/the/server', 'aria-label': 'Folder path' });
    const addPath = (p) => { p = (p || '').trim(); if (p && !paths.includes(p)) { paths.push(p); paint(); } };
    const save = h('button', { class: 'btn primary', type: 'button', onclick: () => run(save, async () => {
      addPath(manual.value);
      manual.value = '';
      const body = { name: name.value.trim() || KINDS[kind.value], kind: kind.value, paths };
      if (lib) await api.put(`/libraries/${lib.id}`, body);
      else await api.post('/libraries', body);
      toast(lib ? 'Saved changes' : 'Library added — scanning now');
      close(true);
    }) }, lib ? 'Save changes' : 'Add library');
    if (!lib) kind.addEventListener('change', () => { if (!name.value.trim()) name.placeholder = KINDS[kind.value]; });
    return {
      body: h('div', {},
        h('div', { class: 'cols' }, field('Name', name), field('What is in it', kind, lib ? 'The kind cannot be changed later.' : null)),
        h('div', { class: 'field' }, h('span', {}, 'Folders'), list,
          h('div', { class: 'btn-row', style: { flexWrap: 'nowrap' } }, manual,
            h('button', { class: 'btn', type: 'button', onclick: () => { addPath(manual.value); manual.value = ''; } }, 'Add'),
            h('button', { class: 'btn', type: 'button', onclick: async () => addPath(await pickFolder(paths[paths.length - 1] || '/')) }, 'Browse')),
          h('span', { class: 'hint' }, 'Kinoteka only reads these folders. It never moves, renames or deletes your files.'))),
      footer: [h('button', { class: 'btn', type: 'button', onclick: () => close() }, 'Cancel'), save],
    };
  });
}

function librariesSection(ctx, libraries, settings) {
  // Off as installed: nothing here can remove a file of the owner's until they say so.
  const deleting = h('label', { class: 'switch' }, h('input', { type: 'checkbox', checked: !!settings['files.delete'],
    onchange: (e) => run(null, async () => {
      await api.put('/settings', { 'files.delete': e.target.checked });
      await loadWho();
      toast(e.target.checked ? 'Titles can now be deleted from disk' : 'Deleting from disk is off');
      ctx.refresh();
    }) }), 'Let titles be deleted from disk');
  const scanLine = (l) => {
    const s = l.scan;
    if (s && s.running) return h('span', {}, `${s.phase}${s.total ? ` — ${s.done} of ${s.total}` : ''}`, s.total ? h('div', { class: 'meter' }, h('i', { style: { width: `${(s.done / s.total) * 100}%` } })) : null);
    if (s && s.queued && !s.finished_at) return h('span', {}, 'Waiting to be scanned');
    if (s && s.error) return h('span', { class: 'bad' }, s.error);
    return h('span', {}, l.scanned_at ? `Scanned ${fmt.ago(l.scanned_at)}` : 'Not scanned yet');
  };
  return h('section', {}, h('h2', {}, 'Libraries'),
    h('p', { class: 'lede' }, 'A library is one or more folders of the same kind of media. New and removed files are picked up on their own.'),
    libraries.length ? h('ul', { class: 'list', style: { marginBottom: '.9rem' } }, libraries.map((l) => h('li', {},
      h('div', { class: 'main' }, h('b', {}, l.name, h('span', { style: { display: 'inline', marginLeft: '.6rem' } }, `${KINDS[l.kind]}, ${l.item_count} item${l.item_count === 1 ? '' : 's'}`)),
        h('span', {}, l.paths.join(', ')), scanLine(l)),
      h('button', { class: 'btn small', type: 'button', onclick: (e) => run(e.currentTarget, async () => { await api.post(`/libraries/${l.id}/scan`); ctx.refresh(); }) }, 'Scan now'),
      h('button', { class: 'btn small', type: 'button', onclick: async () => (await libraryDialog(l)) && ctx.reload() }, 'Edit'),
      h('button', { class: 'btn small danger', type: 'button', onclick: async () => {
        if (await confirmDialog(`Remove ${l.name}?`, 'The library and what Kinoteka knows about it are removed: watch history, edits and fetched artwork. Your media files are not touched.', 'Remove library', true)) {
          await run(null, () => api.del(`/libraries/${l.id}`));
          ctx.reload();
        }
      } }, 'Remove')))) : null,
    h('button', { class: 'btn primary', type: 'button', onclick: async () => (await libraryDialog(null)) && ctx.reload() }, 'Add a library'),
    h('div', { class: 'field', style: { marginTop: '1.4rem' } }, deleting,
      h('span', { class: 'hint' }, 'Off, nothing in Kinoteka can remove a file of yours. On, the More menu of a film, show, episode, video or photo has “Delete from disk…”, which shows its files and deletes them for good. The server has to be allowed to: a media folder mounted read-only, as the container example mounts it, stays untouched.')));
}

// ───────────────────────────── access ─────────────────────────────

/** A row of mutually exclusive choices. `onPick(value)` may throw to refuse. */
function choiceRow(label, options, current, onPick) {
  const group = h('div', { class: 'seg wrap', role: 'group', 'aria-label': label });
  for (const [value, text] of options) {
    group.append(h('button', {
      type: 'button', 'aria-pressed': String(value === current),
      onclick: (e) => run(e.currentTarget, () => onPick(value)),
    }, text));
  }
  return group;
}

function passwordDialog(title, lede, { askCurrent, onSave, min }) {
  return dialog(title, (close) => {
    const current = h('input', { type: 'password', autocomplete: 'current-password', required: true });
    const fresh = h('input', { type: 'password', autocomplete: 'new-password', required: true, minlength: String(min) });
    return {
      body: h('form', { id: 'pw-form', onsubmit: (e) => { e.preventDefault(); run(null, async () => { await onSave(fresh.value, current.value); close(true); }); } },
        h('p', { class: 'lede', style: { margin: '0 0 1rem' } }, lede),
        askCurrent ? field('Current password', current) : null,
        field('New password', fresh, `At least ${min} characters. A short sentence is easy to remember and hard to guess.`)),
      footer: [h('button', { class: 'btn', type: 'button', onclick: () => close(false) }, 'Cancel'), h('button', { class: 'btn primary', type: 'submit', form: 'pw-form' }, 'Save password')],
    };
  });
}

export const HOME_TEXT = {
  open: 'Anyone on the home network can watch and change everything, without signing in.',
  watch: 'Anyone on the home network can watch. Changing the library or these settings needs an admin sign-in.',
  signin: 'Everyone signs in, at home too.',
};
export const OUTSIDE_TEXT = {
  off: 'Connections from outside the home network are refused.',
  signin: 'Connections from outside the home network must sign in with one of the accounts below.',
};

function accessSection(ctx, a, users, devices) {
  const setMode = async (body) => {
    await api.put('/access', body);
    await loadWho();
    toast('Saved changes');
    ctx.refresh();
  };
  const name = h('input', { type: 'text', autocomplete: 'off', autocapitalize: 'none', spellcheck: false, required: true });
  const password = h('input', { type: 'password', autocomplete: 'new-password', required: true, minlength: String(a.min_password) });
  const role = h('select', {}, h('option', { value: 'viewer' }, 'Viewer: may watch'), h('option', { value: 'admin' }, 'Admin: may change everything'));
  const first = users.length === 0;

  const userRow = (u) => h('li', {},
    h('div', { class: 'main' }, h('b', {}, u.name),
      h('span', {}, `${u.role === 'admin' ? 'Admin' : 'Viewer'}, ${u.devices ? `signed in on ${u.devices} ${u.devices === 1 ? 'device' : 'devices'}` : 'not signed in anywhere'}`)),
    h('button', { class: 'btn small', type: 'button', onclick: () => passwordDialog(`New password for ${u.name}`,
      'Setting a new password signs this account out on every device.', {
        min: a.min_password,
        onSave: async (pw) => { await api.put(`/users/${u.id}`, { password: pw }); toast('Password changed'); ctx.refresh(); },
      }) }, 'New password'),
    h('button', { class: 'btn small', type: 'button', onclick: (e) => run(e.currentTarget, async () => {
      await api.put(`/users/${u.id}`, { role: u.role === 'admin' ? 'viewer' : 'admin' });
      await loadWho();
      ctx.refresh();
    }) }, u.role === 'admin' ? 'Make viewer' : 'Make admin'),
    h('button', { class: 'btn small danger', type: 'button', onclick: async () => {
      if (!await confirmDialog(`Remove ${u.name}?`, 'The account is deleted and signed out everywhere.', 'Remove', true)) return;
      await run(null, async () => { await api.del(`/users/${u.id}`); await loadWho(); });
      ctx.refresh();
    } }, 'Remove'));

  const notes = [];
  if (a.outside === 'signin' && a.home === 'open') {
    notes.push('Anyone on the home network can still add accounts and change these switches. Choose “Watch freely” for the home network to require an admin sign-in for that.');
  }
  if (a.outside === 'signin') {
    notes.push('Kinoteka itself speaks plain HTTP. For use from outside, put HTTPS in front of it (a reverse proxy listed under trusted proxies) or reach the home network through a VPN; otherwise passwords and video travel unprotected.');
  }

  return h('section', {}, h('h2', {}, 'Access'),
    h('p', { class: 'lede' }, 'Who may open this library. The server tells the home network from the outside by the address a connection comes from.'),
    h('p', { class: `status ${a.you.zone === 'home' ? 'on' : 'busy'}`, style: { marginBottom: '1.1rem' } }, h('span', { class: 'dot' }),
      `You are connected from ${a.you.address}, ${a.you.zone === 'home' ? 'on the home network' : 'outside the home network'}${a.you.user ? `, signed in as ${a.you.user.name}` : ''}.`),

    // Seeing the server's own address from another device means something forwards connections without saying so.
    /^(127\.|::1$)/.test(a.you.address) ? h('p', { class: 'note warn', style: { marginBottom: '1.1rem' } },
      'That is the server’s own address. If you are not sitting at the server, a proxy or tunnel is passing connections on without marking them, and everyone who comes through it looks local. List it under trusted proxies, or set the home network to “Sign in”.') : null,
    h('div', { class: 'field' }, h('span', {}, 'From outside the home network'),
      choiceRow('From outside the home network', [['off', 'Refuse'], ['signin', 'Sign in']], a.outside, (v) => setMode({ outside: v })),
      h('span', { class: 'hint' }, OUTSIDE_TEXT[a.outside])),
    h('div', { class: 'field' }, h('span', {}, 'On the home network'),
      choiceRow('On the home network', [['open', 'Open'], ['watch', 'Watch freely'], ['signin', 'Sign in']], a.home, (v) => setMode({ home: v })),
      h('span', { class: 'hint' }, HOME_TEXT[a.home])),
    notes.map((n) => h('p', { class: 'note', style: { marginBottom: '.8rem' } }, n)),

    h('h3', {}, 'Accounts'),
    users.length ? h('ul', { class: 'list' }, users.map(userRow))
      : h('p', { class: 'note' }, 'No accounts yet. Add one to let outside connections sign in, or to keep settings to yourself at home. The first account is an admin.'),
    h('form', {
      class: 'add-user',
      onsubmit: (e) => {
        e.preventDefault();
        run(e.submitter, async () => {
          await api.post('/users', { name: name.value, password: password.value, role: first ? 'admin' : role.value });
          toast(`Added ${name.value.trim()}`);
          await loadWho();
          ctx.refresh();
        });
      },
    },
      h('div', { class: 'cols' }, field('Name', name), field('Password', password, `At least ${a.min_password} characters`), first ? null : field('May', role)),
      h('button', { class: 'btn', type: 'submit' }, first ? 'Add the admin account' : 'Add account')),

    devices.length ? [h('h3', {}, 'Signed-in devices'),
      h('ul', { class: 'list' }, devices.map((d) => h('li', {},
        h('div', { class: 'main' }, h('b', {}, `${d.device || 'Unknown device'}${d.current ? ' (this one)' : ''}`),
          h('span', {}, `${d.user}, last used ${fmt.ago(d.last_seen)} from ${d.address || 'an unknown address'}`)),
        h('button', { class: 'btn small', type: 'button', onclick: (e) => run(e.currentTarget, async () => {
          await api.del(`/auth/sessions/${d.id}`);
          if (d.current) location.reload();
          else ctx.refresh();
        }) }, 'Sign out'))))] : null,

    h('details', { class: 'fine' }, h('summary', {}, 'How home is told from outside'),
      h('table', { class: 'spec' }, h('tbody', {},
        [['Home ranges', a.home_ranges.join(', ')],
          ['Gateway', a.gateways.length ? `${a.gateways.join(', ')} — connections that arrive from the gateway itself count as outside, because a router or container bridge that rewrites addresses would make everyone look local.` : 'None found'],
          ['Trusted proxies', a.trusted_proxies.length ? a.trusted_proxies.join(', ') : 'None. Anything that arrives through a proxy counts as outside.'],
          ['Listening on', a.listening_on]]
          .map(([k, v]) => h('tr', {}, h('th', { scope: 'row' }, k), h('td', {}, v))))),
      h('p', { class: 'hint', style: { marginTop: '.6rem' } }, 'These are start-up options (--home-nets, --trusted-proxies) and cannot be changed from the browser.')));
}

/** For whoever is signed in: their password and their devices. */
function accountSection(ctx, devices, minPassword) {
  if (!who.user) return null;
  return h('section', {}, h('h2', {}, 'Your account'),
    h('p', { class: 'lede' }, `Signed in as ${who.user.name}, ${who.user.role === 'admin' ? 'an admin' : 'a viewer'}.`),
    h('div', { class: 'btn-row', style: { marginBottom: '1.1rem' } },
      h('button', { class: 'btn', type: 'button', onclick: () => passwordDialog('Change your password',
        'Your other devices are signed out; this one stays signed in.', {
          askCurrent: true, min: minPassword,
          onSave: async (pw, current) => { await api.post('/auth/password', { current, new: pw }); toast('Password changed'); ctx.refresh(); },
        }) }, 'Change password'),
      h('button', { class: 'btn', type: 'button', onclick: (e) => run(e.currentTarget, signOut) }, 'Sign out')),
    devices.length ? h('ul', { class: 'list' }, devices.map((d) => h('li', {},
      h('div', { class: 'main' }, h('b', {}, `${d.device || 'Unknown device'}${d.current ? ' (this one)' : ''}`),
        h('span', {}, `Last used ${fmt.ago(d.last_seen)} from ${d.address || 'an unknown address'}`)),
      d.current ? null : h('button', { class: 'btn small', type: 'button', onclick: (e) => run(e.currentTarget, async () => { await api.del(`/auth/sessions/${d.id}`); ctx.refresh(); }) }, 'Sign out')))) : null);
}

/** Choices that belong to this browser, not to the server. */
function deviceSection() {
  return h('section', {}, h('h2', {}, 'This device'),
    h('ul', { class: 'list' },
      h('li', {}, h('div', { class: 'main' }, h('b', {}, 'Theme music'), h('span', {}, 'Play a title’s theme quietly when its page opens.')),
        h('label', { class: 'switch' }, h('input', { type: 'checkbox', checked: themePref.on, 'aria-label': 'Play theme music on title pages',
          onchange: (e) => { themePref.on = e.target.checked; toast(e.target.checked ? 'Theme music on' : 'Theme music off'); } })))));
}

export const LANGUAGE_HINT = 'Automatic gives each title the language its file is named in: Russian for a name in Cyrillic, English for one in Latin letters. Whatever TMDB lacks in a language is filled in from English.';

/** The language of fetched details: "auto", or one language for every title. */
export function languageSelect(languages, current, attrs = {}) {
  return h('select', attrs, h('option', { value: 'auto', selected: !current || current === 'auto' }, 'Automatic'),
    (languages || []).map((l) => h('option', { value: l.tag, selected: current === l.tag }, l.name)));
}

export const AUTO_FETCH_HINT = 'On, each film and show is looked up after a scan and fetched in the language chosen here, and again when you change the language. A title that cannot be placed with certainty is left as it is and listed for you. Off, nothing is contacted until you press Fetch on a title, or Fetch all.';

const MEDIA_HINT = 'Whatever is ticked is downloaded for a title each time it is fetched: by the switch above, by Fetch all, at one click on a card, or by hand. The files come from YouTube through yt-dlp and stay on this server.';

/** Where fetching on its own stands, kept up to date while a run is going. */
function fetchRun(ctx) {
  const box = h('div', { class: 'fetch-run' });
  let timer = null;
  let gone = false;
  ctx.cleanup(() => { gone = true; clearTimeout(timer); });
  const count = (n, one, many) => `${n} ${n === 1 ? one : many}`;
  const act = (path, body) => (e) => run(e.currentTarget, async () => { await api.post(path, body); await draw(); });
  async function draw() {
    let f;
    try { f = await api.get('/fetch'); } catch { return; }
    if (gone) return;
    const r = f.run;
    const parts = [];
    const media = f.media.kinds.length && f.media.downloader ? f.media.waiting : 0;
    if (r.running) {
      const now = r.current ? `, now “${r.current}”` : '';
      const d = f.media.downloading;
      parts.push(h('p', { class: 'status busy' }, h('span', { class: 'dot' }),
        r.phase === 'media' ? `Getting trailers, extras and music: ${r.media_done} of ${r.media_total} titles${now}` : `Fetching details: ${r.done} of ${r.total}${now}`),
        r.phase === 'media' && d ? h('p', { class: 'hint' }, `${d.name}, ${Math.round(d.percent)}%`) : null,
        h('div', { class: 'btn-row' }, h('button', { class: 'btn', type: 'button', onclick: act('/fetch/stop') }, 'Stop')));
    } else {
      if (r.finished_at && (r.total || r.media_total || r.error)) {
        const tally = [`${r.fetched} fetched`, r.unsure ? `${r.unsure} left for you to place` : null, r.failed ? `${r.failed} failed` : null,
          r.downloaded ? `${count(r.downloaded, 'file', 'files')} downloaded` : null,
          r.download_failed ? `${count(r.download_failed, 'download', 'downloads')} failed` : null].filter(Boolean).join(', ');
        parts.push(h('p', { class: r.error ? 'note warn' : 'hint' }, `Last run: ${tally}.`, r.stopped ? ' You stopped it before its end.' : '',
          r.error ? ` It ended early: ${r.error.replace(/\.$/, '')}.` : ''));
      }
      if (f.possible && (f.waiting || f.other_language || media)) {
        const said = [
          f.waiting ? `${count(f.waiting, 'film or show has', 'films and shows have')} no details yet` : null,
          f.other_language ? `${count(f.other_language, 'has', 'have')} details in another language than the one chosen here` : null,
          media ? `${count(media, 'is', 'are')} waiting for the media ticked above` : null,
        ].filter(Boolean);
        // The first clause names what is counted; the others only count.
        if (!f.waiting) said[0] = said[0].replace(/^(\d+) (has|have|is|are)/, (_, n, verb) => `${count(Number(n), 'film or show', 'films and shows')} ${verb}`);
        parts.push(h('p', { class: 'hint' }, `${said.join(', ')}.`),
          h('div', { class: 'btn-row' }, h('button', { class: 'btn', type: 'button', onclick: act('/fetch/run', {}) },
            f.waiting + f.other_language + media === 1 ? 'Fetch it now' : 'Fetch them now')));
      }
      if (f.possible && r.download_failed) {
        parts.push(h('div', { class: 'btn-row' }, h('button', { class: 'btn quiet', type: 'button', onclick: act('/fetch/run', { media_again: true }) },
          'Try the failed downloads again')));
      }
    }
    const left = f.needs_a_look;
    if (left.length) {
      parts.push(h('details', { class: 'fine', open: left.length <= 8 },
        h('summary', {}, `${count(left.length, 'title', 'titles')} left for you to place`),
        h('ul', { class: 'list' }, left.map((one) => h('li', {},
          h('div', { class: 'main' }, h('a', { href: `#/item/${one.id}` }, h('b', {}, one.title, one.year ? ` (${one.year})` : '')), h('span', {}, one.why)),
          f.possible ? h('button', { class: 'btn', type: 'button', onclick: async () => { if (await fetchDetails(one)) draw(); } }, 'Find it') : null))),
        f.possible && !r.running ? h('div', { class: 'btn-row', style: { marginTop: '.7rem' } },
          h('button', { class: 'btn quiet', type: 'button', onclick: act('/fetch/run', { again: true }) }, left.length === 1 ? 'Look it up again' : 'Look them up again')) : null));
    }
    box.replaceChildren(...parts);
    clearTimeout(timer);
    if (r.running) timer = setTimeout(draw, 1500);
  }
  draw();
  return box;
}

function fetchSection(ctx, settings, info) {
  const key = h('input', { type: 'password', placeholder: settings['tmdb.api_key_set'] ? 'A key is saved — type to replace it'
    : settings['tmdb.builtin_key'] ? 'Your own key, if you prefer it' : 'TMDB API key or read access token', autocomplete: 'off' });
  const lang = languageSelect(settings['tmdb.languages'], settings['tmdb.language']);
  const save = h('button', { class: 'btn', type: 'button', onclick: () => run(save, async () => {
    const body = { 'tmdb.language': lang.value };
    if (key.value.trim()) body['tmdb.api_key'] = key.value.trim();
    await api.put('/settings', body);
    toast('Saved changes');
    ctx.refresh();
  }) }, 'Save');
  const auto = h('label', { class: 'switch' }, h('input', { type: 'checkbox', checked: !!settings['fetch.auto'], disabled: !info.fetch_enabled && !settings['fetch.auto'],
    onchange: (e) => run(null, async () => {
      await api.put('/settings', { 'fetch.auto': e.target.checked });
      toast(e.target.checked ? 'Films and shows are now fetched on their own' : 'Fetching on its own is off');
      ctx.refresh();
    }) }), 'Fetch every film and show on its own');
  // The media a fetch also gets. Every extra includes the trailer, so that box follows it.
  const kinds = new Set(settings['fetch.media'] || []);
  const mediaBox = (kind, label) => h('label', { class: 'choice' },
    h('input', { type: 'checkbox', value: kind, checked: kinds.has(kind) || (kind === 'trailer' && kinds.has('extras')),
      disabled: !info.tools.ytdlp || !info.fetch_enabled || (kind === 'trailer' && kinds.has('extras')),
      onchange: (e) => run(null, async () => {
        if (e.target.checked) kinds.add(kind); else kinds.delete(kind);
        await api.put('/settings', { 'fetch.media': [...kinds] });
        toast(kinds.size ? 'Saved: a fetch now gets this too' : 'Saved: a fetch gets details only');
        ctx.refresh();
      }) }), h('span', {}, label));
  const media = h('fieldset', { class: 'field fetch-media' }, h('legend', {}, 'A fetch also gets'),
    h('div', { class: 'choices' }, mediaBox('trailer', 'The trailer'), mediaBox('extras', 'Every extra TMDB lists'), mediaBox('theme', 'Theme music')),
    h('span', { class: 'hint' }, `${info.tools.ytdlp ? '' : 'These need yt-dlp on the server; it was not found. '}${MEDIA_HINT} ${mediaCost(settings['fetch.keep_free_gb'])}`));
  return h('section', {}, h('h2', {}, 'Fetching details'),
    h('p', { class: 'lede' }, 'Kinoteka builds your library from what is in your folders. Descriptions, cast, posters and names in your language come from The Movie Database (TMDB), and only when you say so: for one title with its Fetch button, for all of them with Fetch all on the home page, or on its own with the switch below. What is fetched is stored here and needs no internet afterwards.'),
    info.offline ? h('p', { class: 'note warn', style: { marginBottom: '1rem' } }, 'The server was started in offline mode, so fetching is disabled no matter what is entered here.') : null,
    h('p', { class: `status ${info.fetch_enabled ? 'on' : ''}`, style: { marginBottom: '.9rem' } }, h('span', { class: 'dot' }),
      !info.fetch_enabled ? 'Fetch button is off: no TMDB key yet'
        : settings['tmdb.api_key_set'] ? 'Fetch button is available, with your own TMDB key'
          : 'Fetch button is available, with the TMDB key that came with this copy'),
    h('p', { class: `status ${info.tools.ytdlp ? 'on' : ''}`, style: { marginBottom: '.9rem', display: 'flex' } }, h('span', { class: 'dot' }),
      info.tools.ytdlp ? `Trailers and theme music can be pulled (yt-dlp ${info.tools.ytdlp})` : 'Trailers and theme music need yt-dlp on the server; it was not found'),
    h('div', { class: 'cols' }, field('TMDB key', key), field('Language', lang, LANGUAGE_HINT)),
    h('div', { class: 'btn-row' }, save,
      settings['tmdb.api_key_set'] ? h('button', { class: 'btn quiet', type: 'button', onclick: (e) => run(e.currentTarget, async () => {
        await api.put('/settings', { 'tmdb.api_key': '' });
        toast('Key removed');
        ctx.refresh();
      }) }, 'Remove the key') : null),
    // The switch takes effect as it is flipped, so it stands apart from what Save saves.
    h('div', { class: 'field fetch-auto' }, auto, h('span', { class: 'hint' }, AUTO_FETCH_HINT)),
    media,
    info.fetch_enabled ? fetchRun(ctx) : null);
}

function playbackSection(ctx, settings, info) {
  const tools = info.tools;
  const hw = settings['transcode.hwaccel'] !== 'off';
  return h('section', {}, h('h2', {}, 'Playback'),
    h('p', { class: 'lede' }, 'Files a device can play are sent untouched. Everything else is converted on the fly to H.264 and AAC, at the quality the player asks for.'),
    h('ul', { class: 'list' },
      h('li', {}, h('div', { class: 'main' }, h('b', {}, 'ffmpeg'), h('span', { class: tools.ffmpeg ? '' : 'bad' }, tools.ffmpeg ? `Version ${tools.ffmpeg}` : 'Not found. Install ffmpeg on the server: without it nothing can be converted or thumbnailed.'))),
      h('li', {}, h('div', { class: 'main' }, h('b', {}, 'Hardware encoding'),
        h('span', {}, tools.vaapi_device ? `Available on ${tools.vaapi_device}` : 'No working VAAPI device was found, so conversion uses the CPU.')),
        tools.vaapi_device ? h('label', { class: 'switch' }, h('input', { type: 'checkbox', checked: hw, onchange: (e) => run(null, async () => {
          await api.put('/settings', { 'transcode.hwaccel': e.target.checked ? 'auto' : 'off' });
          toast(e.target.checked ? 'Hardware encoding on' : 'Hardware encoding off');
        }) }), 'Use it') : null),
      h('li', {}, h('div', { class: 'main' }, h('b', {}, 'HDR'), h('span', {}, tools.tonemap ? 'HDR video is tone-mapped for screens that cannot show it.' : 'This ffmpeg lacks the zscale filter, so HDR video will look washed out on SDR screens.'))),
      info.sessions.length ? h('li', {}, h('div', { class: 'main' }, h('b', {}, 'Converting now'),
        info.sessions.map((s) => h('span', {}, `${s.height}p at ${fmt.clock(s.position)}, ${s.running ? (s.paused ? 'ahead of the viewer, paused' : 'running') : 'idle'}${s.hardware ? ', hardware' : ''}`)))) : null));
}

function televisionsSection(ctx, cast) {
  const address = h('input', { type: 'text', inputmode: 'decimal', placeholder: '192.168.1.40', autocomplete: 'off', spellcheck: 'false', required: true });
  const name = h('input', { type: 'text', placeholder: 'Living room', autocomplete: 'off', maxlength: '60' });
  const add = (e) => {
    e.preventDefault();
    run(e.submitter, async () => {
      const r = await api.post('/cast/tvs', { address: address.value.trim(), name: name.value.trim() });
      toast(`Added ${r.tv.name}`);
      ctx.refresh();
    });
  };
  const about = (tv) => [tv.model, tv.address, tv.by_hand ? 'added by its address' : 'found on the network'].filter(Boolean).join(', ');
  const list = h('div', {});
  const paint = (c) => list.replaceChildren(c.tvs.length
    ? h('ul', { class: 'list' }, c.tvs.map((tv) => h('li', {},
      h('div', { class: 'main' }, h('b', {}, tv.name), h('span', {}, about(tv)),
        tv.playing && LIVE.includes(tv.playing.state) ? h('span', {}, `Playing ${tv.playing.title}`) : null),
      tv.by_hand ? h('button', { class: 'btn', type: 'button', onclick: (e) => run(e.currentTarget, async () => {
        await api.del(`/cast/tvs/${encodeURIComponent(tv.id)}`);
        toast(`Removed ${tv.name}`);
        ctx.refresh();
      }) }, 'Remove') : null)))
    : h('p', { class: 'hint' }, c.search_failed ? `The server cannot look for televisions on its network: ${c.search_failed}.` : 'No television has been found on the network yet.'));
  paint(cast);
  // The server starts looking when first asked: a moment later the list shows what it found. Only the list
  // is drawn again, so nothing typed elsewhere on the page is lost.
  if (!cast.tvs.some((tv) => !tv.by_hand) && !cast.search_failed) {
    ctx.later(() => api.get('/cast').then((again) => { if (list.isConnected) paint(again); }).catch(() => {}), 2500);
  }
  return h('section', {}, h('h2', {}, 'Televisions'),
    h('p', { class: 'lede' }, 'Chromecasts and televisions with Google Cast are listed under the television button in the player. The server plays on them itself, so any browser can be the remote, and a film plays on when the phone that started it sleeps.'),
    list,
    h('p', {}, 'A television on another part of the network, such as a separate network for smart devices, is not found by itself: add it by its IP address. The server reaches it on port 8009, and the television fetches the film from the server.'),
    h('form', { class: 'tv-add', onsubmit: add }, field('IP address', address), field('Name (optional)', name), h('button', { class: 'btn', type: 'submit' }, 'Add')));
}

function pluginsSection(ctx, data, info) {
  const runsOf = (id) => data.runs.filter((r) => r.plugin === id);
  return h('section', {}, h('h2', {}, 'Plugins'),
    h('p', { class: 'lede' }, 'A plugin is a script in the folder ', h('code', {}, data.dir),
      '. It is started for the events it asks for, gets them as JSON on standard input, and can add its own buttons to title pages. Scripts can be written in Python or anything else the server can run; see ',
      h('code', {}, 'docs/PLUGINS.md'), ' and the examples that come with Kinoteka.'),
    data.plugins.length ? h('ul', { class: 'list' }, data.plugins.map((p) => {
      const last = runsOf(p.id)[0];
      return h('li', {},
        h('div', { class: 'main' }, h('b', {}, p.name), p.description ? h('span', {}, p.description) : null,
          h('span', {}, [p.events.length ? `Listens for ${p.events.join(', ')}` : null, p.action ? `Adds the button “${p.action}”` : null].filter(Boolean).join('. ')),
          last ? h('span', { class: last.ok ? 'good' : 'bad' }, `Last run ${fmt.ago(last.started_at)}: ${last.ok ? 'finished' : 'failed'}${last.message ? ` — ${last.message}` : ''}${!last.ok && last.log ? ` — ${last.log.split('\n').pop()}` : ''}`) : null),
        h('label', { class: 'switch' }, h('input', { type: 'checkbox', checked: p.enabled, 'aria-label': `Enable ${p.name}`, onchange: (e) => run(null, async () => {
          await api.put(`/plugins/${encodeURIComponent(p.id)}/enabled`, { enabled: e.target.checked });
        }) }), 'On'));
    })) : h('p', { class: 'note' }, 'No plugins are installed. Copy a script into the folder above and it appears here straight away.'));
}

function hooksSection(ctx, settings) {
  const hooks = settings.webhooks || [];
  const save = (list) => run(null, async () => { await api.put('/settings', { webhooks: list }); ctx.refresh(); });
  const url = h('input', { type: 'url', placeholder: 'http://homeassistant.local:8123/api/webhook/kinoteka', 'aria-label': 'Address' });
  const events = h('input', { type: 'text', placeholder: 'All events', 'aria-label': 'Events' });
  const secret = h('input', { type: 'password', placeholder: 'Optional', autocomplete: 'off', 'aria-label': 'Signing secret' });
  return h('section', {}, h('h2', {}, 'Hooks for other apps'),
    h('p', { class: 'lede' }, 'Kinoteka can tell another app on your network when something happens, by sending the event as JSON to an address you give it — for example to let Home Assistant dim the lights when playback starts.'),
    hooks.length ? h('ul', { class: 'list', style: { marginBottom: '1rem' } }, hooks.map((hk, i) => h('li', {},
      h('div', { class: 'main' }, h('b', {}, hk.url), h('span', {}, `${hk.events.length ? hk.events.join(', ') : 'All events'}${hk.has_secret ? ' — signed' : ''}`)),
      h('button', { class: 'btn small danger', type: 'button', onclick: () => save(hooks.filter((_, j) => j !== i)) }, 'Remove')))) : null,
    h('form', { onsubmit: (e) => {
      e.preventDefault();
      if (!url.value.trim()) return;
      save([...hooks, { url: url.value.trim(), events: events.value.split(',').map((x) => x.trim()).filter(Boolean), secret: secret.value }]);
    } },
      h('div', { class: 'cols' }, field('Address', url), field('Events', events, 'Comma separated, e.g. playback.started, playback.stopped, item.added')),
      h('div', { class: 'cols' }, field('Signing secret', secret, 'If set, each request carries an HMAC-SHA256 signature in X-Kinoteka-Signature.'), h('div', {})),
      h('button', { class: 'btn', type: 'submit' }, 'Add hook')));
}

function updatesSection(ctx, settings, up) {
  const st = up.state;
  const repo = h('input', { type: 'text', value: up.repo || '', placeholder: 'owner/repository', style: { maxWidth: '20rem' } });
  const file = h('input', { type: 'file', accept: '.gz,.tgz,application/gzip', hidden: true });
  const waitForRestart = async (version) => {
    toast(`Version ${version} installed — restarting`);
    for (let i = 0; i < 60; i++) {
      await new Promise((r) => setTimeout(r, 1000));
      try {
        const p = await api.get('/ping');
        if (p.version === version) { location.reload(); return; }
      } catch { /* still restarting */ }
    }
    toast('The server did not come back. Check it on the machine itself.', 'error');
  };
  file.addEventListener('change', () => file.files[0] && run(null, async () => {
    toast('Checking the update file…');
    const res = await api.upload('/update/upload', file.files[0]);
    await waitForRestart(res.version);
  }));
  const status = up.offline ? 'Offline mode: this server never contacts GitHub. Updates are installed from a file.'
    : st.error ? st.error
      : st.available ? `Version ${st.latest} is available.`
        : st.checked_at ? `Up to date. Checked ${fmt.ago(st.checked_at)}.` : 'Not checked yet.';
  return h('section', {}, h('h2', {}, 'Updates'),
    h('p', { class: 'lede' }, 'New versions come from the project’s GitHub releases and are only installed if they carry the project’s signature. Checking for one is the only time Kinoteka contacts GitHub. On a machine with no internet, download the release file elsewhere and install it from here.'),
    h('ul', { class: 'list', style: { marginBottom: '1rem' } },
      h('li', {}, h('div', { class: 'main' }, h('b', {}, `Kinoteka ${up.current}`), h('span', { class: st.error && !up.offline ? 'bad' : st.available ? 'good' : '' }, status),
        st.available && st.notes ? h('span', { style: { whiteSpace: 'pre-wrap', marginTop: '.4rem' } }, st.notes) : null,
        up.blocker ? h('span', {}, `Cannot install by itself: ${up.blocker}.`) : null),
        !up.offline ? h('button', { class: 'btn small', type: 'button', onclick: (e) => run(e.currentTarget, async () => { await api.post('/update/check'); ctx.refresh(); }) }, 'Check now') : null,
        st.available && up.can_self_update ? h('button', { class: 'btn small primary', type: 'button', onclick: (e) => run(e.currentTarget, async () => {
          const res = await api.post('/update/apply');
          await waitForRestart(res.version);
        }) }, `Install ${st.latest}`) : null),
      h('li', {}, h('div', { class: 'main' }, h('b', {}, 'Install from a file'), h('span', {}, `The release file for this machine is kinoteka-${up.target}.tar.gz.`)),
        h('button', { class: 'btn small', type: 'button', disabled: !up.can_self_update, onclick: () => file.click() }, 'Choose file'), file),
      !up.offline ? h('li', {}, h('div', { class: 'main' }, h('b', {}, 'Look for updates once a day'), h('span', {}, 'Off by default. When on, the server asks GitHub for the latest version number every few hours; nothing is installed without you.')),
        h('label', { class: 'switch' }, h('input', { type: 'checkbox', checked: up.auto_check, 'aria-label': 'Look for updates automatically', onchange: (e) => run(null, () => api.put('/settings', { 'update.auto_check': e.target.checked })) }), 'On')) : null),
    !up.offline ? h('form', { class: 'btn-row', onsubmit: (e) => { e.preventDefault(); run(null, async () => { await api.put('/settings', { 'update.repo': repo.value.trim() }); toast('Saved changes'); ctx.refresh(); }); } },
      h('label', { class: 'field', style: { margin: 0, flex: '1 1 14rem', maxWidth: '22rem' } }, h('span', {}, 'GitHub repository'), repo),
      h('button', { class: 'btn', type: 'submit', style: { alignSelf: 'end' } }, 'Save')) : null,
    up.trusted_keys === 0 ? h('p', { class: 'note warn', style: { marginTop: '1rem' } }, 'This build was made without a release key, so it cannot verify (or install) updates. See the README, “Releasing”.') : null);
}

function aboutSection(info) {
  const c = info.counts;
  return h('section', {}, h('h2', {}, 'About this server'),
    h('table', { class: 'spec' }, h('tbody', {},
      [['Version', `${info.version}${info.commit ? ` (${info.commit})` : ''}${info.built_at ? `, built ${fmt.dateTime(info.built_at)}` : ''}`], ['Running since', fmt.ago(info.started_at)],
        ['Library', `${c.movies} movies, ${c.shows} shows (${c.episodes} episodes), ${c.photos} photos, ${c.videos} videos`],
        ['Data folder', info.data_dir],
        ['Network', info.offline ? 'Offline mode: no connection is ever made to the internet.' : 'Contacts the internet only when you press Fetch or pull extras on a title, or check for updates.']]
        .map(([k, v]) => h('tr', {}, h('th', { scope: 'row' }, k), h('td', {}, v))))),
    h('p', { class: 'lede', style: { marginTop: '1rem', fontSize: '.875rem' } },
      'Kinoteka is open-source software. Fetched details and artwork come from TMDB: this product uses the TMDB API but is not endorsed or certified by TMDB. Playback uses hls.js (Apache-2.0); the typeface is Jost (SIL Open Font License).'),
    info.tmdb_logo ? h('img', { src: 'tmdb.svg', alt: 'TMDB', style: { display: 'block', height: '1.1rem', marginTop: '.8rem' } }) : null,
    h('a', { class: 'btn', href: '#/setup', style: { marginTop: '1rem' } }, 'Run setup again'));
}

export async function settingsView(ctx) {
  if (!who.can_manage) {
    // Someone who only watches sees what is theirs: the account and this device.
    const mine = who.user ? (await api.get('/auth/sessions')).sessions : [];
    return h('div', { class: 'page' }, h('div', { class: 'page-head' }, h('h1', {}, 'Settings')),
      h('div', { class: 'settings' }, accountSection(ctx, mine, 10), deviceSection(),
        h('section', {}, h('p', { class: 'lede' }, 'Libraries, access and the other server settings are for admin accounts.'))));
  }
  const [libs, settings, info, plugins, access, users, devices, cast] = await Promise.all([api.get('/libraries'), api.get('/settings'), api.get('/system/info'),
    api.get('/plugins'), api.get('/access'), api.get('/users'), api.get('/auth/sessions?all=1'), api.get('/cast').catch(() => ({ tvs: [], search_failed: null }))]);
  const name = h('input', { type: 'text', value: settings['server.name'] || 'Kinoteka', style: { maxWidth: '20rem' } });
  if (libs.libraries.some((l) => l.scan && (l.scan.running || (l.scan.queued && !l.scan.finished_at)))) ctx.later(() => ctx.refresh(), 2000);
  return h('div', { class: 'page' }, h('div', { class: 'page-head' }, h('h1', {}, 'Settings')),
    h('div', { class: 'settings' },
      librariesSection(ctx, libs.libraries, settings),
      accessSection(ctx, access, users.users, devices.sessions),
      accountSection(ctx, devices.sessions.filter((d) => who.user && d.user === who.user.name), access.min_password),
      fetchSection(ctx, settings, info),
      playbackSection(ctx, settings, info),
      televisionsSection(ctx, cast),
      deviceSection(),
      pluginsSection(ctx, plugins, info),
      hooksSection(ctx, settings),
      updatesSection(ctx, settings, info.update),
      h('section', {}, h('h2', {}, 'Server name'), h('p', { class: 'lede' }, 'Shown to apps that find this server on your network.'),
        h('form', { class: 'btn-row', onsubmit: (e) => { e.preventDefault(); run(null, async () => { await api.put('/settings', { 'server.name': name.value.trim() }); toast('Saved changes'); }); } },
          name, h('button', { class: 'btn', type: 'submit' }, 'Save'))),
      aboutSection(info)));
}
