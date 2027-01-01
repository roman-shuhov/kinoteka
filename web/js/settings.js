// Settings: libraries, access, the opt-in fetch, playback, live television and the provider's library of films,
// plugins, hooks and updates.

import { api } from './api.js';
import { h, icon, fmt, toast, run, dialog, confirmDialog, searchPick } from './ui.js';
import { who, loadWho, signOut } from './auth.js';
import { themePref } from './music.js';
import { fetchDetails, mediaCost } from './editor.js';
import { LIVE } from './castbar.js';
import { pinInput } from './pin.js';
import { t, tn, tServer, followSetting, language, LANGUAGES, deviceLanguage, setDeviceLanguage } from './i18n.js';
import { startPrefs, SAME, RULES, QUALITIES, OFFERED } from './starts.js';
import { tabPrefs, shownTabs, hidingTab, LAST } from './tabs.js';
import { onlineSection } from './portal.js';
import { cloudSection, folderName, isCloudPath, pickFromCloud } from './cloud.js';

const KINDS = { movies: t('Movies'), shows: t('TV shows'), photos: t('Photos'), homevideos: t('Home videos') };
const field = (label, input, hint) => h('label', { class: 'field' }, h('span', {}, label), input, hint ? h('span', { class: 'hint' }, hint) : null);

/** Lets you walk the server's folders and pick one. Resolves with a path. */
export function pickFolder(start) {
  return dialog(t('Choose a folder on the server'), (close) => {
    const crumb = h('p', { class: 'crumb' });
    const list = h('div', { class: 'folder-list' });
    const choose = h('button', { class: 'btn primary', type: 'button' }, t('Choose this folder'));
    let here = start || '/';
    async function open(path) {
      try {
        const d = await api.get(`/fs/browse${api.query({ path })}`);
        here = d.path;
        crumb.textContent = d.media_files ? `${d.path}   ${tn(d.media_files, '{0} media file here', '{0} media files here')}` : d.path;
        // (Nothing is put where there is no way up: `replaceChildren` would write "null" there.)
        list.replaceChildren(
          ...(d.parent ? [h('button', { type: 'button', onclick: () => open(d.parent) }, icon('back'), t('Up one level'))] : []),
          ...d.dirs.map((name) => h('button', { type: 'button', onclick: () => open(`${d.path.replace(/\/$/, '')}/${name}`) }, icon('folder'), name)));
        if (!d.dirs.length && !d.parent) list.append(h('p', { class: 'hint', style: { padding: '.8rem' } }, t('No folders here.')));
        list.scrollTop = 0;
      } catch (e) {
        toast(e.message, 'error');
      }
    }
    choose.addEventListener('click', () => close(here));
    open(here);
    return { body: h('div', {}, crumb, list), footer: [h('button', { class: 'btn', type: 'button', onclick: () => close() }, t('Cancel')), choose] };
  });
}

function libraryDialog(lib, sources = []) {
  return dialog(lib ? t`Edit ${lib.name}` : t('Add a library'), (close) => {
    const name = h('input', { type: 'text', value: lib ? lib.name : '', required: true, placeholder: t('Movies') });
    const kind = h('select', { disabled: !!lib }, Object.entries(KINDS).map(([k, label]) => h('option', { value: k, selected: lib && lib.kind === k }, label)));
    let paths = lib ? [...lib.paths] : [];
    const list = h('ul', { class: 'list', style: { marginBottom: '.6rem' } });
    const paint = () => {
      list.hidden = !paths.length;
      list.replaceChildren(...paths.map((p) => h('li', {}, h('div', { class: 'main' }, h('span', {}, folderName(p, sources))),
        h('button', { class: 'btn small quiet', type: 'button', onclick: () => { paths = paths.filter((x) => x !== p); paint(); } }, t('Remove')))));
    };
    paint();
    const manual = h('input', { type: 'text', placeholder: t('/path/on/the/server'), 'aria-label': t('Folder path') });
    const addPath = (p) => { p = (p || '').trim(); if (p && !paths.includes(p)) { paths.push(p); paint(); } };
    // A folder at a connected storage account, for a library of films or of shows.
    const fromCloud = h('button', { class: 'btn', type: 'button', hidden: !sources.some((s) => s.state === 'ok'),
      onclick: async () => addPath(await pickFromCloud(sources)) }, t('Cloud storage…'));
    const offerCloud = () => { fromCloud.hidden = !sources.some((s) => s.state === 'ok') || !['movies', 'shows'].includes(kind.value); };
    offerCloud();
    kind.addEventListener('change', offerCloud);
    const save = h('button', { class: 'btn primary', type: 'button', onclick: () => run(save, async () => {
      addPath(manual.value);
      manual.value = '';
      const body = { name: name.value.trim() || KINDS[kind.value], kind: kind.value, paths };
      if (lib) await api.put(`/libraries/${lib.id}`, body);
      else await api.post('/libraries', body);
      toast(lib ? t('Saved changes') : t('Library added — scanning now'));
      close(true);
    }) }, lib ? t('Save changes') : t('Add library'));
    if (!lib) kind.addEventListener('change', () => { if (!name.value.trim()) name.placeholder = KINDS[kind.value]; });
    return {
      body: h('div', {},
        h('div', { class: 'cols' }, field(t('Name'), name), field(t('What is in it'), kind, lib ? t('The kind cannot be changed later.') : null)),
        h('div', { class: 'field' }, h('span', {}, t('Folders')), list,
          h('div', { class: 'btn-row', style: { flexWrap: 'nowrap' } }, manual,
            h('button', { class: 'btn', type: 'button', onclick: () => { addPath(manual.value); manual.value = ''; } }, t('Add')),
            h('button', { class: 'btn', type: 'button', onclick: async () => addPath(await pickFolder(paths.filter((p) => !isCloudPath(p)).pop() || '/')) }, t('Browse')),
            fromCloud),
          h('span', { class: 'hint' }, t('Kinoteka only reads these folders. It never moves, renames or deletes your files.')))),
      footer: [h('button', { class: 'btn', type: 'button', onclick: () => close() }, t('Cancel')), save],
    };
  });
}

function librariesSection(ctx, libraries, settings, sources = []) {
  // Off as installed: nothing here can remove a file of the owner's until they say so.
  const deleting = h('label', { class: 'switch' }, h('input', { type: 'checkbox', checked: !!settings['files.delete'],
    onchange: (e) => run(null, async () => {
      await api.put('/settings', { 'files.delete': e.target.checked });
      await loadWho();
      toast(e.target.checked ? t('Titles can now be deleted from disk') : t('Deleting from disk is off'));
      ctx.refresh();
    }) }), t('Let titles be deleted from disk'));
  // On as installed: someone who starts keeping shows should not have to tell the server so.
  const finding = h('label', { class: 'switch' }, h('input', { type: 'checkbox', checked: settings['libraries.find_shows'] !== false,
    onchange: (e) => run(null, async () => {
      await api.put('/settings', { 'libraries.find_shows': e.target.checked });
      toast(e.target.checked ? t('TV shows the server finds are added by themselves') : t('TV shows are no longer added by themselves'));
    }) }), t('Add TV shows the server finds'));
  const scanLine = (l) => {
    const s = l.scan;
    if (s && s.running) return h('span', {}, `${tServer(s.phase)}${s.total ? t` — ${s.done} of ${s.total}` : ''}`, s.total ? h('div', { class: 'meter' }, h('i', { style: { width: `${(s.done / s.total) * 100}%` } })) : null);
    if (s && s.queued && !s.finished_at) return h('span', {}, t('Waiting to be scanned'));
    if (s && s.error) return h('span', { class: 'bad' }, s.error);
    return h('span', {}, l.scanned_at ? t`Scanned ${fmt.ago(l.scanned_at)}` : t('Not scanned yet'));
  };
  return h('section', {}, h('h2', {}, t('Libraries')),
    h('p', { class: 'lede' }, t('A library is one or more folders of the same kind of media. New and removed files are picked up on their own.')),
    libraries.length ? h('ul', { class: 'list', style: { marginBottom: '.9rem' } }, libraries.map((l) => h('li', {},
      h('div', { class: 'main' }, h('b', {}, l.name, h('span', { style: { display: 'inline', marginLeft: '.6rem' } }, `${KINDS[l.kind]}, ${tn(l.item_count, '{0} item', '{0} items')}`)),
        h('span', {}, l.paths.map((p) => folderName(p, sources)).join(', ')), scanLine(l)),
      h('button', { class: 'btn small', type: 'button', onclick: (e) => run(e.currentTarget, async () => { await api.post(`/libraries/${l.id}/scan`); ctx.refresh(); }) }, t('Scan now')),
      h('button', { class: 'btn small', type: 'button', onclick: async () => (await libraryDialog(l, sources)) && ctx.reload() }, t('Edit')),
      h('button', { class: 'btn small danger', type: 'button', onclick: async () => {
        if (await confirmDialog(t`Remove ${l.name}?`, t('The library and what Kinoteka knows about it are removed: watch history, edits and fetched artwork. Your media files are not touched.'), t('Remove library'), true)) {
          await run(null, () => api.del(`/libraries/${l.id}`));
          ctx.reload();
        }
      } }, t('Remove'))))) : null,
    h('button', { class: 'btn primary', type: 'button', onclick: async () => (await libraryDialog(null, sources)) && ctx.reload() }, t('Add a library')),
    h('div', { class: 'field', style: { marginTop: '1.4rem' } }, finding,
      h('span', { class: 'hint' }, t('After a scan, a folder of shows next to a library’s folder joins your TV shows library, or becomes one, and so do shows kept in your films folder: the films stay films. A folder you take out of the TV shows library is not added again.'))),
    h('div', { class: 'field', style: { marginTop: '1.4rem' } }, deleting,
      h('span', { class: 'hint' }, t('Off, nothing in Kinoteka can remove a file of yours. On, the More menu of a film, show, episode, video or photo has “Delete from disk…”, which shows its files and deletes them for good. The server has to be allowed to: a media folder mounted read-only, as the container example mounts it, stays untouched.'))),
    hiddenTitles(ctx));
}

/** What was hidden with More → Hide, each to be shown again. Nothing while there is none. */
function hiddenTitles(ctx) {
  const box = h('div', { class: 'field', style: { marginTop: '1.4rem' } });
  api.get('/items?hidden=true&limit=500&sort=title').then((res) => {
    if (!res.total) return;
    const kindName = { movie: t('Film'), show: t('Show'), season: t('Season'), episode: t('Episode'), video: t('Video'), photo: t('Photo'), album: t('Album') };
    box.append(h('span', {}, t('Hidden titles'), h('span', { class: 'count', style: { marginLeft: '.5rem', color: 'var(--ink-3)' } }, String(res.total))),
      h('ul', { class: 'list' }, res.items.map((it) => h('li', {},
        h('div', { class: 'main' }, h('b', {}, h('a', { href: `#/item/${it.id}` }, it.root_title ? `${it.root_title}: ${it.title}` : it.title)),
          h('span', {}, [kindName[it.kind] || it.kind, it.year].filter(Boolean).join(', '))),
        h('button', { class: 'btn small', type: 'button', onclick: (e) => run(e.currentTarget, async () => {
          await api.del(`/items/${it.id}/hide`);
          toast(t('“{0}” is shown again', it.title));
          ctx.refresh();
        }) }, t('Show again'))))),
      h('span', { class: 'hint' }, t('Hidden titles are left out of every list, row and search, on every device. More → Hide on a title’s page hides one.')));
  }).catch(() => {});
  return box;
}

// ───────────────────────────── access ─────────────────────────────

/** A row of mutually exclusive choices. `onPick(value)` may throw to refuse. */
function choiceRow(label, options, current, onPick) {
  const group = h('div', { class: 'seg wrap', role: 'group', 'aria-label': label });
  for (const [value, text] of options) {
    group.append(h('button', {
      type: 'button', 'aria-pressed': String(value === current),
      onclick: async (e) => {
        // The choice shows at once; saving it follows, and where that fails the one before comes back.
        const picked = e.currentTarget;
        const before = [...group.children].find((b) => b.getAttribute('aria-pressed') === 'true');
        for (const b of group.children) b.setAttribute('aria-pressed', String(b === picked));
        let saved = false;
        await run(picked, async () => { await onPick(value); saved = true; });
        if (!saved) for (const b of group.children) b.setAttribute('aria-pressed', String(b === before));
      },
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
        askCurrent ? field(t('Current password'), current) : null,
        field(t('New password'), fresh, t`At least ${min} characters. A short sentence is easy to remember and hard to guess.`)),
      footer: [h('button', { class: 'btn', type: 'button', onclick: () => close(false) }, t('Cancel')), h('button', { class: 'btn primary', type: 'submit', form: 'pw-form' }, t('Save password'))],
    };
  });
}

export const HOME_TEXT = {
  open: t('Anyone on the home network can watch and change everything, without signing in.'),
  watch: t('Anyone on the home network can watch. Changing the library or these settings needs an admin sign-in.'),
  signin: t('Everyone signs in, at home too.'),
};
export const OUTSIDE_TEXT = {
  off: t('Connections from outside the home network are refused.'),
  devices: t('Only phones and televisions paired at home come in from outside, encrypted by the server itself. Nobody can sign in from outside.'),
  signin: t('Phones and televisions paired at home come in from outside; anyone else must sign in with one of the accounts below.'),
};

function accessSection(ctx, a, users, devices) {
  const setMode = async (body) => {
    await api.put('/access', body);
    await loadWho();
    toast(t('Saved changes'));
    ctx.refresh();
  };
  const name = h('input', { type: 'text', autocomplete: 'off', autocapitalize: 'none', spellcheck: false, required: true });
  const password = h('input', { type: 'password', autocomplete: 'new-password', required: true, minlength: String(a.min_password) });
  const role = h('select', {}, h('option', { value: 'viewer' }, t('Viewer: may watch')), h('option', { value: 'admin' }, t('Admin: may change everything')));
  const first = users.length === 0;

  const userRow = (u) => h('li', {},
    h('div', { class: 'main' }, h('b', {}, u.name),
      h('span', {}, `${u.role === 'admin' ? t('Admin') : t('Viewer')}, ${u.devices ? tn(u.devices, 'signed in on {0} device', 'signed in on {0} devices') : t('not signed in anywhere')}`)),
    h('button', { class: 'btn small', type: 'button', onclick: () => passwordDialog(t`New password for ${u.name}`,
      t('Setting a new password signs this account out on every device.'), {
        min: a.min_password,
        onSave: async (pw) => { await api.put(`/users/${u.id}`, { password: pw }); toast(t('Password changed')); ctx.refresh(); },
      }) }, t('New password')),
    h('button', { class: 'btn small', type: 'button', onclick: (e) => run(e.currentTarget, async () => {
      await api.put(`/users/${u.id}`, { role: u.role === 'admin' ? 'viewer' : 'admin' });
      await loadWho();
      ctx.refresh();
    }) }, u.role === 'admin' ? t('Make viewer') : t('Make admin')),
    h('button', { class: 'btn small danger', type: 'button', onclick: async () => {
      if (!await confirmDialog(t`Remove ${u.name}?`, t('The account is deleted and signed out everywhere.'), t('Remove'), true)) return;
      await run(null, async () => { await api.del(`/users/${u.id}`); await loadWho(); });
      ctx.refresh();
    } }, t('Remove')));

  const notes = [];
  if (a.outside === 'signin' && a.home === 'open') {
    notes.push(t('Anyone on the home network can still add accounts and change these switches. Choose “Watch freely” for the home network to require an admin sign-in for that.'));
  }
  if (a.outside === 'signin') {
    notes.push(t('Paired apps connect encrypted on their own. A browser that signs in from outside talks plain HTTP, unless HTTPS is put in front of the server (a reverse proxy listed under trusted proxies) or the home network is reached through a VPN.'));
  }

  return h('section', {}, h('h2', {}, t('Access')),
    h('p', { class: 'lede' }, t('Who may open this library. The server tells the home network from the outside by the address a connection comes from.')),
    h('p', { class: `status ${a.you.zone === 'home' ? 'on' : 'busy'}`, style: { marginBottom: '1.1rem' } }, h('span', { class: 'dot' }),
      t`You are connected from ${a.you.address}, ${a.you.zone === 'home' ? t('on the home network') : t('outside the home network')}${a.you.user ? t`, signed in as ${a.you.user.name}` : ''}.`),

    // Seeing the server's own address from another device means something forwards connections without saying so.
    /^(127\.|::1$)/.test(a.you.address) ? h('p', { class: 'note warn', style: { marginBottom: '1.1rem' } },
      t('That is the server’s own address. If you are not sitting at the server, a proxy or tunnel is passing connections on without marking them, and everyone who comes through it looks local. List it under trusted proxies, or set the home network to “Sign in”.')) : null,
    h('div', { class: 'field' }, h('span', {}, t('From outside the home network')),
      choiceRow(t('From outside the home network'), [['off', t('Refuse')], ['devices', t('Paired devices')], ['signin', t('Sign in')]], a.outside, (v) => setMode({ outside: v })),
      h('span', { class: 'hint' }, OUTSIDE_TEXT[a.outside])),
    a.outside !== 'off' && a.from_outside ? reachSection(ctx, a.from_outside, a.listening_on) : null,
    h('div', { class: 'field' }, h('span', {}, t('On the home network')),
      choiceRow(t('On the home network'), [['open', t('Open')], ['watch', t('Watch freely')], ['signin', t('Sign in')]], a.home, (v) => setMode({ home: v })),
      h('span', { class: 'hint' }, HOME_TEXT[a.home])),
    notes.map((n) => h('p', { class: 'note', style: { marginBottom: '.8rem' } }, n)),

    h('h3', {}, t('Accounts')),
    users.length ? h('ul', { class: 'list' }, users.map(userRow))
      : h('p', { class: 'note' }, t('No accounts yet. Add one to let outside connections sign in, or to keep settings to yourself at home. The first account is an admin.')),
    h('form', {
      class: 'add-user',
      onsubmit: (e) => {
        e.preventDefault();
        run(e.submitter, async () => {
          await api.post('/users', { name: name.value, password: password.value, role: first ? 'admin' : role.value });
          toast(t`Added ${name.value.trim()}`);
          await loadWho();
          ctx.refresh();
        });
      },
    },
      h('div', { class: 'cols' }, field(t('Name'), name), field(t('Password'), password, t`At least ${a.min_password} characters`), first ? null : field(t('May'), role)),
      h('button', { class: 'btn', type: 'submit' }, first ? t('Add the admin account') : t('Add account'))),

    devices.length ? [h('h3', {}, t('Signed-in devices')),
      h('ul', { class: 'list' }, devices.map((d) => h('li', {},
        h('div', { class: 'main' }, h('b', {}, `${d.device || t('Unknown device')}${d.current ? t(' (this one)') : ''}`),
          h('span', {}, t`${d.user}, last used ${fmt.ago(d.last_seen)} from ${d.address || t('an unknown address')}`)),
        h('button', { class: 'btn small', type: 'button', onclick: (e) => run(e.currentTarget, async () => {
          await api.del(`/auth/sessions/${d.id}`);
          if (d.current) location.reload();
          else ctx.refresh();
        }) }, t('Sign out')))))] : null,

    h('details', { class: 'fine' }, h('summary', {}, t('How home is told from outside')),
      h('table', { class: 'spec' }, h('tbody', {},
        [[t('Home ranges'), a.home_ranges.join(', ')],
          [t('Gateway'), a.gateways.length ? t`${a.gateways.join(', ')} — connections that arrive from the gateway itself count as outside, because a router or container bridge that rewrites addresses would make everyone look local.` : t('None found')],
          [t('Trusted proxies'), a.trusted_proxies.length ? a.trusted_proxies.join(', ') : t('None. Anything that arrives through a proxy counts as outside.')],
          [t('Listening on'), a.listening_on]]
          .map(([k, v]) => h('tr', {}, h('th', { scope: 'row' }, k), h('td', {}, v))))),
      h('p', { class: 'hint', style: { marginTop: '.6rem' } }, t('These are start-up options (--home-nets, --trusted-proxies) and cannot be changed from the browser.'))));
}

/** Whether the owner opened or closed the UPnP part of the page by hand; null: as the router's answer has it. */
let upnpOpen = null;

/**
 * How apps reach home from outside: first the address they are given (typed, or looked up once at a press) and the
 * port; then, for a router with UPnP, asking the router for the address, and to forward the port too. Whether the
 * router seems to have UPnP is looked at for the page: where it seems not to, that part stays folded.
 */
/** Ratings people know, by the youngest age each is meant for: what an age leaves behind the PIN. */
const RATED = [['PG', 10], ['PG-13', 13], ['R', 17], ['NC-17', 18], ['6+', 6], ['12+', 12], ['16+', 16], ['18+', 18]];
const PIN_AGES = [6, 9, 12, 13, 15, 16, 17];

function pinAge(age) {
  const behind = RATED.filter(([, a]) => a > age).map(([r]) => r);
  return t`Older than ${age}: ${behind.join(', ')}`;
}

/**
 * The settings PIN: at home, where the home network may manage, a guest on the Wi-Fi watches, and managing the server
 * (here, and handing out guest passes) asks for it. Turned on with a PIN; changed or taken off with the PIN, which an
 * admin signed in with a password is not asked for.
 */
function settingsPinSection(ctx) {
  const state = who.settings_pin || { set: false, here: null };
  const signedIn = !!who.user;
  const code = pinInput({ required: true });
  const said = h('p', { class: 'pin-said', role: 'alert' });
  const fail = (e) => {
    said.textContent = e.status === 403 ? t('That is not the PIN.') : e.message;
    code.value = '';
    code.focus();
  };
  const lede = h('p', { class: 'lede' }, t('At home, while the home network may manage the server, anyone on your Wi-Fi can change it: guests too. With a settings PIN they only watch, and libraries, access, settings and guest passes ask for the PIN, in each browser once, until it is closed. A phone gives it to hand out guest passes. Admins signed in with a password are not asked.'));
  const after = async (done) => {
    toast(done);
    await loadWho();
    ctx.refresh();
  };
  if (!state.set) {
    const on = h('button', { class: 'btn primary', type: 'submit' }, t('Turn on'));
    return h('section', {}, h('h2', {}, t('Settings PIN')), lede,
      h('form', { class: 'pin-form', onsubmit: (e) => {
        e.preventDefault();
        run(on, async () => {
          let answer;
          try { answer = await api.put('/settings-pin', { pin: code.value.trim() }); } catch (err) { fail(err); return; }
          await after(answer.stopped_sharing
            ? tn(answer.stopped_sharing, 'The settings PIN is on. {0} phone stopped handing out guest passes until the PIN is given on it.', 'The settings PIN is on. {0} phones stopped handing out guest passes until the PIN is given on them.')
            : t('The settings PIN is on'));
        });
      } }, field(t('PIN, 4 to 8 digits'), code), on), said);
  }
  const fresh = pinInput({ required: true, 'aria-label': t('New PIN') });
  const change = h('button', { class: 'btn', type: 'button' }, t('Change the PIN'));
  const off = h('button', { class: 'btn danger', type: 'button' }, t('Turn off'));
  const lock = state.here === 'entered' ? h('button', { class: 'btn quiet', type: 'button', onclick: (e) => run(e.currentTarget, async () => {
    await api.post('/settings-pin/leave', {});
    location.reload();
  }) }, icon('lock'), t('Lock this browser')) : null;
  const current = () => (signedIn ? undefined : code.value.trim());
  change.addEventListener('click', () => {
    if ((!signedIn && !code.reportValidity()) || !fresh.reportValidity()) return;
    run(change, async () => {
      try { await api.put('/settings-pin', { pin: fresh.value.trim(), current: current() }); } catch (err) { fail(err); return; }
      await after(t('The settings PIN is changed'));
    });
  });
  off.addEventListener('click', () => {
    if (!signedIn && !code.reportValidity()) return;
    run(off, async () => {
      try { await api.del('/settings-pin', { pin: current() }); } catch (err) { fail(err); return; }
      await after(t('The settings PIN is off'));
    });
  });
  return h('section', {}, h('h2', {}, t('Settings PIN')), lede,
    h('p', { class: 'pin-state' }, icon('lock'), h('span', {}, who.home_mode === 'open'
      ? t('On: at home, managing the server asks for it.')
      : t('On. At home it is asked for only while the home network may manage; now it may only watch.'))),
    h('form', { class: 'pin-form', onsubmit: (e) => e.preventDefault() },
      signedIn ? null : field(t('The PIN, to change anything'), code), field(t('New PIN'), fresh), change, off, lock), said,
    h('p', { class: 'hint' }, t('Forgotten? It is taken off on the server’s machine:'), ' ', h('code', {}, 'kinoteka settings-pin --off'), ' ',
      t('(in Docker:'), ' ', h('code', {}, 'docker compose exec kinoteka kinoteka settings-pin --off'), ')'));
}

/**
 * For a browser at home that the settings PIN keeps to watching: the PIN, and the settings open in this browser until
 * it is closed.
 */
function settingsUnlock() {
  const code = pinInput({ required: true, autofocus: true });
  const said = h('p', { class: 'pin-said', role: 'alert' });
  const open = h('button', { class: 'btn primary', type: 'submit' }, icon('lock'), t('Open the settings'));
  return h('section', {}, h('h2', {}, t('Manage this server')),
    h('p', { class: 'lede' }, t('Libraries, access, the server’s settings and guest passes ask for the settings PIN here. Watching does not.')),
    h('form', { class: 'pin-form', onsubmit: (e) => {
      e.preventDefault();
      run(open, async () => {
        try {
          await api.post('/settings-pin/enter', { pin: code.value.trim() });
        } catch (err) {
          said.textContent = err.status === 403 ? t('That is not the PIN.') : err.message;
          code.value = '';
          code.focus();
          return;
        }
        location.reload();
      });
    } }, field(t('Settings PIN'), code), open), said);
}

/** The adult PIN: on with a PIN and an age; the age changed, or the PIN taken off, with the PIN. */
function pinSection(ctx, pin) {
  const ages = PIN_AGES.includes(pin.age) ? PIN_AGES : [...PIN_AGES, pin.age].sort((a, b) => a - b);
  const age = h('select', { 'aria-label': t('Age') }, ages.map((a) => h('option', { value: String(a), selected: a === pin.age }, pinAge(a))));
  const code = pinInput({ required: true });
  const said = h('p', { class: 'pin-said', role: 'alert' });
  const fail = (e) => {
    said.textContent = e.status === 403 ? t('That is not the PIN.') : e.message;
    code.value = '';
    code.focus();
  };
  const lede = h('p', { class: 'lede' }, t('Titles rated for anyone older than the age chosen here, and any title marked in its details, ask for this PIN before they play, go to a television or are kept on a phone: on the web, on the television pages and in every app. Once entered, a title stays open on that device for four hours.'));
  if (!pin.on) {
    const on = h('button', { class: 'btn primary', type: 'submit' }, t('Turn on'));
    return h('section', {}, h('h2', {}, t('Adult PIN')), lede,
      h('form', { class: 'pin-form', onsubmit: (e) => {
        e.preventDefault();
        run(on, async () => {
          try {
            await api.put('/pin', { pin: code.value.trim(), age: Number(age.value) });
          } catch (err) { fail(err); return; }
          toast(t('The adult PIN is on'));
          ctx.refresh();
        });
      } }, field(t('PIN, 4 to 8 digits'), code), field(t('Ask for it for titles rated'), age), on), said);
  }
  const save = h('button', { class: 'btn', type: 'button' }, t('Save the age'));
  const off = h('button', { class: 'btn danger', type: 'button' }, t('Turn off'));
  const withCode = (button, work, done) => () => {
    if (!code.reportValidity()) return;
    run(button, async () => {
      try { await work(code.value.trim()); } catch (err) { fail(err); return; }
      toast(done);
      ctx.refresh();
    });
  };
  save.addEventListener('click', withCode(save, (current) => api.put('/pin', { age: Number(age.value), current }), t('Saved changes')));
  off.addEventListener('click', withCode(off, (given) => api.del('/pin', { pin: given }), t('The adult PIN is off')));
  return h('section', {}, h('h2', {}, t('Adult PIN')), lede,
    h('p', { class: 'pin-state' }, icon('lock'), h('span', {}, tn(pin.titles, 'On: {0} film or show asks for it now.', 'On: {0} films and shows ask for it now.'))),
    h('form', { class: 'pin-form', onsubmit: (e) => e.preventDefault() },
      field(t('Ask for it for titles rated'), age), field(t('The PIN, to change anything'), code), save, off), said,
    h('p', { class: 'hint' }, t('Forgotten? It is taken off on the server’s machine:'), ' ', h('code', {}, 'kinoteka pin --off'), ' ',
      t('(in Docker:'), ' ', h('code', {}, 'docker compose exec kinoteka kinoteka pin --off'), ')'));
}

function reachSection(ctx, r, listening) {
  // Saved, then shown again at once: while the router is asked, the page looks again by itself.
  const save = (body, said = t('Saved changes')) => run(null, async () => { await api.put('/settings', body); toast(said); ctx.refresh(); });
  const router = r.router || {};
  const asked = router.choice === 'ask' || router.choice === 'map';
  // What the router says stands in the field until something is typed there; what is typed goes first.
  const learnt = asked ? router.public : null;
  const typed = r.addresses && r.addresses[0] && r.addresses[0] !== router.public ? r.addresses[0] : '';
  const address = h('input', { type: 'text', value: typed, placeholder: learnt || t('home.example.com'), autocomplete: 'off', autocapitalize: 'none', spellcheck: 'false' });
  const port = h('input', { type: 'number', min: '1', max: '65535', value: String(r.port), style: { maxWidth: '8rem' } });
  const lookUp = h('button', { class: 'btn', type: 'button', title: t('Asks Cloudflare (1.1.1.1), then ipify, once, which address the home’s connection has'),
    onclick: (e) => run(e.currentTarget, async () => {
      const found = await api.post('/access/outside/lookup');
      address.value = found.address;
      await api.put('/settings', { 'outside.address': found.address });
      toast(t`Your home’s address is ${found.address}; apps learn it the next time they are home.`);
      ctx.refresh();
    }) }, icon('search'), t('Look up'));
  const own = listening.replace(/^0\.0\.0\.0:|^\[::\]:/, '');

  // The router: asked for the address, and then to forward the port too; the second needs the first.
  const sentence = (text) => text.charAt(0).toUpperCase() + text.slice(1) + (/[.!?…]$/.test(text) ? '' : '.');
  const said = !asked ? null
    : router.error ? sentence(tServer(router.error))
      : router.public ? (router.mapped ? t`The router says the home’s address is ${router.public}, and forwards port ${router.mapped} to this server.`
        : t`The router says the home’s address is ${router.public}.`)
        : t('Asking the router…');
  if (asked && !router.error && !router.public) ctx.later(() => ctx.refresh(), 2500);
  const askBox = h('input', { type: 'checkbox', checked: asked, onchange: (e) => save({ 'outside.router': e.target.checked ? 'ask' : 'off' }) });
  const mapBox = h('input', { type: 'checkbox', checked: router.choice === 'map', disabled: !asked,
    onchange: (e) => save({ 'outside.router': e.target.checked ? 'map' : 'ask' }) });

  return h('div', { class: 'reach' },
    h('h3', {}, t('Reaching home from outside')),
    h('p', { class: 'hint' }, t('Apps learn this while they are home and use it when they are not. Forward the port on your router to this server, then give its address here.')),
    h('form', { onsubmit: (e) => { e.preventDefault(); save({ 'outside.address': address.value.trim(), 'outside.port': port.value.trim() }); } },
      h('div', { class: 'cols' },
        field(t('Address from outside'), h('span', { class: 'with-button' }, address, lookUp),
          t('Your home’s address on the internet, or a name that follows it (dynamic DNS). Look up finds the address once; providers change it now and then, so look again if apps stop reaching home.')),
        field(t('Port from outside'), port, t`The port your router forwards to this server (${own || listening}).`)),
      h('button', { class: 'btn', type: 'submit' }, t('Save'))),
    r.addresses && r.addresses.length
      ? h('p', { class: 'status on' }, h('span', { class: 'dot' }), t`Apps are told: ${r.addresses.map((a) => `${a}:${r.port}`).join(', ')}.`)
      : h('p', { class: 'status busy' }, h('span', { class: 'dot' }), t('Apps are not told any address yet: type it, or press Look up.')),
    upnpPart(ctx, r, asked, askBox, mapBox, said, router),
    h('p', { class: 'hint' }, t('The connection is encrypted with the server’s own certificate; apps trust exactly that one. Its fingerprint begins'), ' ',
      h('code', {}, r.certificate.slice(0, 16).replace(/(.{4})/g, '$1 ').trim()), '.'));
}

/** The router's UPnP: whether it seems to have it, and asking it for the address and to forward the port. */
function upnpPart(ctx, r, asked, askBox, mapBox, said, router) {
  const upnp = r.upnp || {};
  const state = upnp.state || 'checking';
  if (state === 'checking' || upnp.checking) ctx.later(() => ctx.refresh(), 2500);
  const [dot, title] = {
    on: ['on', t('Your router has UPnP')],
    off: ['off', t('UPnP looks turned off on your router')],
    unknown: ['', t('Could not tell whether your router has UPnP')],
    checking: ['busy', t('Looking whether your router has UPnP…')],
  }[state] || ['', t('Could not tell whether your router has UPnP')];
  const details = h('details', { class: 'upnp', open: upnpOpen ?? (state === 'on' || asked) },
    h('summary', { onclick: () => { upnpOpen = !details.open; } },
      h('span', { class: `status ${dot}` }, h('span', { class: 'dot' }), h('b', {}, title))),
    h('div', { class: 'upnp-body' },
      h('p', { class: 'hint' }, t('UPnP lets devices on your home network ask the router for things themselves, such as its address on the internet or an open port, so nothing has to be set up by hand.')),
      h('label', { class: 'switch' }, askBox, t('Ask the router for the address, and keep it up to date')),
      h('label', { class: `switch sub${asked ? '' : ' off'}` }, mapBox, t('Ask it to forward the port to this server as well')),
      said ? h('p', { class: `hint ${router.error ? 'warn' : ''}` }, said) : null));
  return details;
}

/** For whoever is signed in: their password and their devices. */
function accountSection(ctx, devices, minPassword) {
  if (!who.user) return null;
  return h('section', {}, h('h2', {}, t('Your account')),
    h('p', { class: 'lede' }, t`Signed in as ${who.user.name}, ${who.user.role === 'admin' ? t('an admin') : t('a viewer')}.`),
    h('div', { class: 'btn-row', style: { marginBottom: '1.1rem' } },
      h('button', { class: 'btn', type: 'button', onclick: () => passwordDialog(t('Change your password'),
        t('Your other devices are signed out; this one stays signed in.'), {
          askCurrent: true, min: minPassword,
          onSave: async (pw, current) => { await api.post('/auth/password', { current, new: pw }); toast(t('Password changed')); ctx.refresh(); },
        }) }, t('Change password')),
      h('button', { class: 'btn', type: 'button', onclick: (e) => run(e.currentTarget, signOut) }, t('Sign out'))),
    devices.length ? h('ul', { class: 'list' }, devices.map((d) => h('li', {},
      h('div', { class: 'main' }, h('b', {}, `${d.device || t('Unknown device')}${d.current ? t(' (this one)') : ''}`),
        h('span', {}, t`Last used ${fmt.ago(d.last_seen)} from ${d.address || t('an unknown address')}`)),
      d.current ? null : h('button', { class: 'btn small', type: 'button', onclick: (e) => run(e.currentTarget, async () => { await api.del(`/auth/sessions/${d.id}`); ctx.refresh(); }) }, t('Sign out'))))) : null);
}

/**
 * The bar's tabs on this device: each of them on or off, and the one the client opens on when its address names no
 * page. The last one in sight stays, so its switch waits for another to come on.
 */
function tabsPart(ctx) {
  const there = ctx.tabs();
  const keys = there.map((one) => one.key);
  const boxes = new Map();
  const opens = h('select', { 'aria-label': t('Opens on'), onchange: (e) => { tabPrefs.first = e.target.value; } });
  function paint() {
    const shown = shownTabs(keys, tabPrefs.hidden);
    for (const [key, box] of boxes) {
      box.checked = shown.includes(key);
      box.disabled = shown.length === 1 && shown[0] === key;
    }
    const first = tabPrefs.first;
    const choices = [['', t('The first tab')], [LAST, t('Where it was left')],
      ...there.filter((one) => shown.includes(one.key)).map((one) => [one.key, one.label])];
    // A tab chosen and hidden since stays named until another is chosen: the client opens on the first meanwhile.
    const gone = there.find((one) => one.key === first && !shown.includes(one.key));
    if (gone) choices.push([gone.key, gone.label]);
    opens.replaceChildren(...choices.map(([value, label]) => h('option', { value }, label)));
    // One the server does not have now (a library taken away) is kept and not named: the first stands for it.
    opens.value = choices.some(([value]) => value === first) ? first : '';
  }
  for (const one of there) {
    boxes.set(one.key, h('input', { type: 'checkbox', 'aria-label': one.label, onchange: (e) => {
      tabPrefs.hidden = hidingTab(one.key, !e.target.checked, keys, tabPrefs.hidden);
      paint();
      // The bar at once: Settings lights none of its tabs.
      ctx.tab(null);
    } }));
  }
  paint();
  return h('div', { class: 'device-tabs' },
    h('h3', {}, t('Tabs')),
    h('p', { class: 'hint' }, t('Tabs switched off are hidden on this device only.')),
    h('ul', { class: 'list' }, there.map((one) => h('li', {}, h('div', { class: 'main' }, h('b', {}, one.label)),
      h('label', { class: 'switch' }, boxes.get(one.key))))),
    h('div', { class: 'cols' }, field(t('Opens on'), opens), h('span', {}), h('span', {})));
}

/** Choices that belong to this browser, not to the server. */
function deviceSection(ctx) {
  // Shown inside one of Kinoteka's own apps (the Meta Quest app shows this web client): the app keeps the server's
  // address and opens it by itself, so it is the app that can go back to choosing one.
  const app = window.KinotekaApp && typeof window.KinotekaApp.chooseServer === 'function' ? window.KinotekaApp : null;
  // The menus here, apart from the server's setting for everyone: "as the server says" until chosen.
  const menus = searchPick([{ value: '', label: t('As the server says') },
    ...LANGUAGES.map(([code, own]) => (own
      ? { value: code, label: own, also: code === language() ? '' : nameIn(language(), code) || '', keys: nameIn('en', code) || '' }
      : { value: code, label: t('Automatic: this browser’s language') }))],
  deviceLanguage() || '', { onchange: (e) => { if (!setDeviceLanguage(e.target.value || null)) toast(t('Saved changes')); } });
  // What a film starts with: a language by its name in the menus' language, its own name beside it.
  const tongues = OFFERED.map((code) => ({ value: code, label: nameIn(language(), code) || code.toUpperCase(), also: nameIn(code, code) || '', keys: `${nameIn('en', code) || ''} ${code}` }))
    .sort((a, b) => a.label.localeCompare(b.label, language()));
  const sound = searchPick([{ value: '', label: t('The film’s own') }, { value: SAME, label: t('Same as the menus') }, ...tongues], startPrefs.sound,
    { onchange: (e) => { startPrefs.sound = e.target.value; } });
  const RULE_NAMES = { off: t('Off'), forced: t('Only forced ones'), foreign: t('When the sound is in another language'), always: t('Always') };
  const theirs = searchPick([{ value: SAME, label: t('Same as the menus') }, ...tongues], startPrefs.subtitleLanguage,
    { onchange: (e) => { startPrefs.subtitleLanguage = e.target.value; } });
  const theirField = field(t('Subtitle language'), theirs);
  theirField.hidden = startPrefs.subtitles === 'off';
  const rule = h('select', { 'aria-label': t('Subtitles'), onchange: (e) => { startPrefs.subtitles = e.target.value; theirField.hidden = e.target.value === 'off'; } },
    RULES.map((r) => h('option', { value: r, selected: r === startPrefs.subtitles }, RULE_NAMES[r])));
  const quality = h('select', { 'aria-label': t('Quality'), onchange: (e) => { startPrefs.quality = e.target.value; } },
    QUALITIES.map((q) => h('option', { value: q, selected: q === startPrefs.quality }, q === 'auto' ? t('Automatic') : `${q}p`)));
  return h('section', {}, h('h2', {}, t('This device')),
    h('p', { class: 'lede' }, t('Kept in this browser, for this device alone. What a film starts with here; the player still lets you choose while it plays.')),
    h('div', { class: 'cols' }, field(t('Menus on this device'), menus), field(t('Audio'), sound),
      field(t('Quality'), quality, t('A larger film is made smaller, where the server converts.'))),
    h('div', { class: 'cols' }, field(t('Subtitles'), rule, t('Forced subtitles show a film’s signs and what is said in another language.')), theirField, h('span', {})),
    h('ul', { class: 'list' },
      h('li', {}, h('div', { class: 'main' }, h('b', {}, t('Next episode by itself')), h('span', {}, t('When an episode ends, the next one starts.'))),
        h('label', { class: 'switch' }, h('input', { type: 'checkbox', checked: startPrefs.next, 'aria-label': t('Next episode by itself'),
          onchange: (e) => { startPrefs.next = e.target.checked; } }))),
      h('li', {}, h('div', { class: 'main' }, h('b', {}, t('Theme music')), h('span', {}, t('Play a title’s theme quietly when its page opens.'))),
        h('label', { class: 'switch' }, h('input', { type: 'checkbox', checked: themePref.on, 'aria-label': t('Play theme music on title pages'),
          onchange: (e) => { themePref.on = e.target.checked; toast(e.target.checked ? t('Theme music on') : t('Theme music off')); } }))),
      app ? h('li', {}, h('div', { class: 'main' }, h('b', {}, t('Server')), h('span', {}, t('This app remembers this server and opens it by itself.'))),
        h('button', { class: 'btn small', type: 'button', onclick: () => app.chooseServer() }, t('Choose another server'))) : null),
    tabsPart(ctx));
}

export const LANGUAGE_HINT = t('Automatic gives each title the language its file is named in: Russian for a name in Cyrillic, English for one in Latin letters. Whatever TMDB lacks in a language is filled in from English.');

/** A language's name in the language of the menus: the server names them in English. */
function languageName(l) {
  if (language() === 'en') return l.name;
  try {
    const name = new Intl.DisplayNames([language()], { type: 'language' }).of(l.tag);
    return name && name !== l.tag ? name.charAt(0).toUpperCase() + name.slice(1) : l.name;
  } catch {
    return l.name;
  }
}

/** A language's name in a language, from its tag; null where the browser does not know it. */
function nameIn(inLang, tag) {
  try {
    const name = new Intl.DisplayNames([inLang], { type: 'language' }).of(tag);
    return name && name !== tag ? name.charAt(0).toUpperCase() + name.slice(1) : null;
  } catch {
    return null;
  }
}

/** The language of fetched details: "auto", or one language for every title; a list with a search. */
export function languageSelect(languages, current, attrs = {}) {
  const named = (languages || []).map((l) => ({ ...l, name: languageName(l) }));
  if (language() !== 'en') named.sort((a, b) => a.name.localeCompare(b.name, language()));
  return searchPick([{ value: 'auto', label: t('Automatic') },
    ...named.map((l) => ({ value: l.tag, label: l.name, also: nameIn(l.tag, l.tag) || '', keys: `${l.name} ${l.tag}` }))],
  !current ? 'auto' : current, attrs);
}

/** The language of the menus, apart from the language of titles. Changing it loads the page again in it. */
function languageSection(settings) {
  const now = settings['ui.language'] || 'auto';
  const options = LANGUAGES.map(([code, own]) => (own
    ? { value: code, label: own, also: code === language() ? '' : nameIn(language(), code) || '', keys: nameIn('en', code) || '' }
    : { value: code, label: t('Automatic: this browser’s language') }));
  const pick = searchPick(options, now, { onchange: (e) => run(null, async () => {
    await api.put('/settings', { 'ui.language': e.target.value });
    if (!followSetting(e.target.value)) toast(t('Saved changes'));
  }) });
  return h('section', {}, h('h2', {}, t('Language')),
    h('p', { class: 'lede' }, t('Menus, buttons and messages are in this language. Films and shows have their own, chosen under Fetching details: the two can differ.')),
    h('div', { class: 'cols' }, field(t('Menus'), pick)));
}

export const AUTO_FETCH_HINT = t('On, each film and show is looked up after a scan and fetched in the language chosen here, and again when you change the language. A title that cannot be placed with certainty is left as it is and listed for you. Off, nothing is contacted until you press Fetch on a title, or Fetch all.');

const MEDIA_HINT = t('Whatever is ticked is downloaded for a title each time it is fetched: by the switch above, by Fetch all, at one click on a card, or by hand. The files come from YouTube through yt-dlp and stay on this server.');

/**
 * What a run is busy with, in a line. Titles are counted while their details or their media come; the rest of a run
 * (the series, studios and people of the films, then videos of them) counts none, and says what it is instead.
 */
function runLine(r, now) {
  if (r.phase === 'collections') return t('Fetching the series, studios and people of your films');
  if (r.phase === 'collection_media') return t('Looking for videos and music of studios and people');
  if (r.phase === 'media') return t`Getting trailers, extras and music: ${r.media_done} of ${r.media_total} titles${now}`;
  return r.total ? t`Fetching details: ${r.done} of ${r.total}${now}` : t('Looking for titles to fetch');
}

/** Where fetching on its own stands, kept up to date while a run is going. */
function fetchRun(ctx) {
  const box = h('div', { class: 'fetch-run' });
  let timer = null;
  let gone = false;
  ctx.cleanup(() => { gone = true; clearTimeout(timer); });
  const act = (path, body) => (e) => run(e.currentTarget, async () => { await api.post(path, body); await draw(); });
  async function draw() {
    let f;
    try { f = await api.get('/fetch'); } catch { return; }
    if (gone) return;
    const r = f.run;
    const parts = [];
    const media = f.media.kinds.length && f.media.downloader ? f.media.waiting : 0;
    if (r.running) {
      const now = r.current ? t`, now “${r.current}”` : '';
      const d = f.media.downloading;
      parts.push(h('p', { class: 'status busy' }, h('span', { class: 'dot' }), runLine(r, now)),
        r.phase === 'media' && d ? h('p', { class: 'hint' }, `${d.name}, ${Math.round(d.percent)}%`) : null,
        r.phase === 'collection_media' && d ? h('p', { class: 'hint' }, `${d.title}: ${d.name}, ${Math.round(d.percent)}%`) : null,
        h('div', { class: 'btn-row' }, h('button', { class: 'btn', type: 'button', onclick: act('/fetch/stop') }, t('Stop'))));
    } else {
      if (r.finished_at && (r.total || r.media_total || r.error)) {
        const tally = [tn(r.fetched, '{0} fetched', '{0} fetched'), r.unsure ? tn(r.unsure, '{0} left for you to place', '{0} left for you to place') : null,
          r.failed ? tn(r.failed, '{0} failed', '{0} failed') : null,
          r.downloaded ? tn(r.downloaded, '{0} file downloaded', '{0} files downloaded') : null,
          r.download_failed ? tn(r.download_failed, '{0} download failed', '{0} downloads failed') : null].filter(Boolean).join(', ');
        parts.push(h('p', { class: r.error ? 'note warn' : 'hint' }, t`Last run: ${tally}.`, r.stopped ? t(' You stopped it before its end.') : '',
          r.error ? t` It ended early: ${r.error.replace(/\.$/, '')}.` : ''));
      }
      if (f.possible && (f.waiting || f.other_language || media)) {
        // The first clause names what is counted; the others only count.
        const named = (first, n, whole, short) => (first ? tn(n, ...whole) : tn(n, ...short));
        const said = [];
        if (f.waiting) said.push(tn(f.waiting, '{0} film or show has no details yet', '{0} films and shows have no details yet'));
        if (f.other_language) {
          said.push(named(!said.length, f.other_language,
            [t('{0} film or show has details in another language than the one chosen here'), t('{0} films and shows have details in another language than the one chosen here')],
            [t('{0} has details in another language than the one chosen here'), t('{0} have details in another language than the one chosen here')]));
        }
        if (media) {
          said.push(named(!said.length, media, [t('{0} film or show is waiting for the media ticked above'), t('{0} films and shows are waiting for the media ticked above')],
            [t('{0} is waiting for the media ticked above'), t('{0} are waiting for the media ticked above')]));
        }
        parts.push(h('p', { class: 'hint' }, `${said.join(', ')}.`),
          h('div', { class: 'btn-row' }, h('button', { class: 'btn', type: 'button', onclick: act('/fetch/run', {}) },
            f.waiting + f.other_language + media === 1 ? t('Fetch it now') : t('Fetch them now'))));
      }
      if (f.possible && r.download_failed) {
        parts.push(h('div', { class: 'btn-row' }, h('button', { class: 'btn quiet', type: 'button', onclick: act('/fetch/run', { media_again: true }) },
          t('Try the failed downloads again'))));
      }
    }
    const left = f.needs_a_look;
    if (left.length) {
      parts.push(h('details', { class: 'fine', open: left.length <= 8 },
        h('summary', {}, tn(left.length, '{0} title left for you to place', '{0} titles left for you to place')),
        h('ul', { class: 'list' }, left.map((one) => h('li', {},
          h('div', { class: 'main' }, h('a', { href: `#/item/${one.id}` }, h('b', {}, one.title, one.year ? ` (${one.year})` : '')), h('span', {}, tServer(one.why))),
          f.possible ? h('button', { class: 'btn', type: 'button', onclick: async () => { if (await fetchDetails(one)) draw(); } }, t('Find it')) : null))),
        f.possible && !r.running ? h('div', { class: 'btn-row', style: { marginTop: '.7rem' } },
          h('button', { class: 'btn quiet', type: 'button', onclick: act('/fetch/run', { again: true }) }, left.length === 1 ? t('Look it up again') : t('Look them up again'))) : null));
    }
    box.replaceChildren(...parts);
    clearTimeout(timer);
    if (r.running) timer = setTimeout(draw, 1500);
  }
  draw();
  return box;
}

function fetchSection(ctx, settings, info) {
  const key = h('input', { type: 'password', placeholder: settings['tmdb.api_key_set'] ? t('A key is saved — type to replace it')
    : settings['tmdb.builtin_key'] ? t('Your own key, if you prefer it') : t('TMDB API key or read access token'), autocomplete: 'off' });
  const lang = languageSelect(settings['tmdb.languages'], settings['tmdb.language']);
  const save = h('button', { class: 'btn', type: 'button', onclick: () => run(save, async () => {
    const body = { 'tmdb.language': lang.value };
    if (key.value.trim()) body['tmdb.api_key'] = key.value.trim();
    await api.put('/settings', body);
    toast(t('Saved changes'));
    ctx.refresh();
  }) }, t('Save'));
  const auto = h('label', { class: 'switch' }, h('input', { type: 'checkbox', checked: !!settings['fetch.auto'], disabled: !info.fetch_enabled && !settings['fetch.auto'],
    onchange: (e) => run(null, async () => {
      await api.put('/settings', { 'fetch.auto': e.target.checked });
      toast(e.target.checked ? t('Films and shows are now fetched on their own') : t('Fetching on its own is off'));
      ctx.refresh();
    }) }), t('Fetch every film and show on its own'));
  // The media a fetch also gets. Every extra includes the trailer, so that box follows it.
  const kinds = new Set(settings['fetch.media'] || []);
  const mediaBox = (kind, label) => h('label', { class: 'choice' },
    h('input', { type: 'checkbox', value: kind, checked: kinds.has(kind) || (kind === 'trailer' && kinds.has('extras')),
      disabled: !info.tools.ytdlp || !info.fetch_enabled || (kind === 'trailer' && kinds.has('extras')),
      onchange: (e) => run(null, async () => {
        if (e.target.checked) kinds.add(kind); else kinds.delete(kind);
        await api.put('/settings', { 'fetch.media': [...kinds] });
        toast(kinds.size ? t('Saved: a fetch now gets this too') : t('Saved: a fetch gets details only'));
        ctx.refresh();
      }) }), h('span', {}, label));
  const media = h('fieldset', { class: 'field fetch-media' }, h('legend', {}, t('A fetch also gets')),
    h('div', { class: 'choices' }, mediaBox('trailer', t('The trailer')), mediaBox('extras', t('Every extra TMDB lists')), mediaBox('theme', t('Theme music'))),
    h('span', { class: 'hint' }, `${info.tools.ytdlp ? '' : t('These need yt-dlp on the server; it was not found. ')}${MEDIA_HINT} ${mediaCost(settings['fetch.keep_free_gb'])}`));
  return h('section', {}, h('h2', {}, t('Fetching details')),
    h('p', { class: 'lede' }, t('Kinoteka builds your library from what is in your folders. Descriptions, cast, posters and names in your language come from The Movie Database (TMDB), and only when you say so: for one title with its Fetch button, for all of them with Fetch all on the home page, or on its own with the switch below. What is fetched is stored here and needs no internet afterwards.')),
    info.offline ? h('p', { class: 'note warn', style: { marginBottom: '1rem' } }, t('The server was started in offline mode, so fetching is disabled no matter what is entered here.')) : null,
    h('p', { class: `status ${info.fetch_enabled ? 'on' : ''}`, style: { marginBottom: '.9rem' } }, h('span', { class: 'dot' }),
      !info.fetch_enabled ? t('Fetch button is off: no TMDB key yet')
        : settings['tmdb.api_key_set'] ? t('Fetch button is available, with your own TMDB key')
          : t('Fetch button is available, with the TMDB key that came with this copy')),
    h('p', { class: `status ${info.tools.ytdlp ? 'on' : ''}`, style: { marginBottom: '.9rem', display: 'flex' } }, h('span', { class: 'dot' }),
      info.tools.ytdlp ? t`Trailers and theme music can be pulled (yt-dlp ${info.tools.ytdlp})` : t('Trailers and theme music need yt-dlp on the server; it was not found')),
    h('div', { class: 'cols' }, field(t('TMDB key'), key), field(t('Language of titles and details'), lang, LANGUAGE_HINT)),
    h('div', { class: 'btn-row' }, save,
      settings['tmdb.api_key_set'] ? h('button', { class: 'btn quiet', type: 'button', onclick: (e) => run(e.currentTarget, async () => {
        await api.put('/settings', { 'tmdb.api_key': '' });
        toast(t('Key removed'));
        ctx.refresh();
      }) }, t('Remove the key')) : null),
    // The switch takes effect as it is flipped, so it stands apart from what Save saves.
    h('div', { class: 'field fetch-auto' }, auto, h('span', { class: 'hint' }, AUTO_FETCH_HINT)),
    media,
    info.fetch_enabled ? fetchRun(ctx) : null);
}

function playbackSection(ctx, settings, info) {
  const tools = info.tools;
  const hw = settings['transcode.hwaccel'] !== 'off';
  const copy = settings['transcode.copy'] !== 'off';
  return h('section', {}, h('h2', {}, t('Playback')),
    h('p', { class: 'lede' }, t('Files a device can play are sent untouched. Where only the container or the sound is in the way, the picture is still sent untouched and just repackaged. Everything else is converted on the fly to H.264 and AAC, at the quality the player asks for.')),
    h('ul', { class: 'list' },
      h('li', {}, h('div', { class: 'main' }, h('b', {}, t('ffmpeg')), h('span', { class: tools.ffmpeg ? '' : 'bad' }, tools.ffmpeg ? t`Version ${tools.ffmpeg}` : t('Not found. Install ffmpeg on the server: without it nothing can be converted or thumbnailed.')))),
      h('li', {}, h('div', { class: 'main' }, h('b', {}, t('Hardware encoding')),
        h('span', {}, tools.vaapi_device ? t`Available on ${tools.vaapi_device}` : t('No working VAAPI device was found, so conversion uses the CPU.'))),
        tools.vaapi_device ? h('label', { class: 'switch' }, h('input', { type: 'checkbox', checked: hw, onchange: (e) => run(null, async () => {
          await api.put('/settings', { 'transcode.hwaccel': e.target.checked ? 'auto' : 'off' });
          toast(e.target.checked ? t('Hardware encoding on') : t('Hardware encoding off'));
        }) }), t('Use it')) : null),
      h('li', {}, h('div', { class: 'main' }, h('b', {}, t('Converting video')),
        h('span', {}, convertingNote(tools))),
        h('select', { 'aria-label': t('Converting video'), onchange: (e) => run(null, async () => {
          await api.put('/settings', { 'transcode.video': e.target.value });
          toast(t('Saved changes'));
          ctx.refresh();
        }) }, [['auto', t('Automatic')], ['on', t('Always')], ['off', t('Never')]].map(([v, label]) =>
          h('option', { value: v, selected: (settings['transcode.video'] || 'auto') === v }, label)))),
      h('li', {}, h('div', { class: 'main' }, h('b', {}, t('Repackaging')),
        h('span', {}, tools.remux ? t('H.264 films in Matroska keep their picture as it is: it costs next to nothing and loses nothing. Away from home only films no larger than a conversion do, so no more is sent than before. Turn this off if such films do not play on one of your devices.')
          : t('This ffmpeg did not pass the test for it, so such films are converted.'))),
        tools.remux ? h('label', { class: 'switch' }, h('input', { type: 'checkbox', checked: copy, onchange: (e) => run(null, async () => {
          await api.put('/settings', { 'transcode.copy': e.target.checked ? 'auto' : 'off' });
          toast(e.target.checked ? t('Repackaging on') : t('Repackaging off'));
        }) }), t('Use it')) : null),
      h('li', {}, h('div', { class: 'main' }, h('b', {}, t('HDR')), h('span', {}, tools.tonemap ? t('HDR video is tone-mapped for screens that cannot show it.') : t('This ffmpeg lacks the zscale filter, so HDR video will look washed out on SDR screens.')))),
      info.sessions.length ? h('li', {}, h('div', { class: 'main' }, h('b', {}, t('Converting now')),
        info.sessions.map((s) => h('span', {}, t`${s.copy ? t('original picture') : `${s.height}p`} at ${fmt.clock(s.position)}, ${s.running ? (s.paused ? t('ahead of the viewer, paused') : t('running')) : t('idle')}${s.hardware ? t(', hardware') : ''}`)))) : null));
}

/** What this machine converts by itself, and what holds now that Settings had their say. */
function convertingNote(tools) {
  const machine = tools.vaapi_device ? t('The hardware encoder converts any film in time.')
    : tools.speed ? t`This CPU converts ${Math.round(tools.speed)} frames of 720p a second, where a film needs about 30.`
      : tools.libx264 ? t('This CPU is too slow to convert video as fast as a film plays.')
        : t('No H.264 encoder that works was found.');
  const now = tools.converts === 'none' ? t('Nothing is converted: films play as they are, or with their picture repackaged, and a film a device cannot play that way does not play on it.')
    : tools.converts === 'any' ? t('Films a device cannot play are converted.')
      : t`Films a device cannot play are converted, at ${tools.converts} at most.`;
  return `${machine} ${now}`;
}

function televisionsSection(ctx, cast) {
  const address = h('input', { type: 'text', inputmode: 'decimal', placeholder: '192.168.1.40', autocomplete: 'off', spellcheck: 'false', required: true });
  const name = h('input', { type: 'text', placeholder: t('Living room'), autocomplete: 'off', maxlength: '60' });
  const add = (e) => {
    e.preventDefault();
    run(e.submitter, async () => {
      const r = await api.post('/cast/tvs', { address: address.value.trim(), name: name.value.trim() });
      toast(t`Added ${r.tv.name}`);
      ctx.refresh();
    });
  };
  const about = (tv) => [tv.model, tv.address, tv.by_hand ? t('added by its address') : t('found on the network')].filter(Boolean).join(', ');
  const list = h('div', {});
  const paint = (c) => list.replaceChildren(c.tvs.length
    ? h('ul', { class: 'list' }, c.tvs.map((tv) => h('li', {},
      h('div', { class: 'main' }, h('b', {}, tv.name), h('span', {}, about(tv)),
        tv.playing && LIVE.includes(tv.playing.state) ? h('span', {}, t`Playing ${tv.playing.title}`) : null),
      tv.by_hand ? h('button', { class: 'btn', type: 'button', onclick: (e) => run(e.currentTarget, async () => {
        await api.del(`/cast/tvs/${encodeURIComponent(tv.id)}`);
        toast(t`Removed ${tv.name}`);
        ctx.refresh();
      }) }, t('Remove')) : null)))
    : h('p', { class: 'hint' }, c.search_failed ? t`The server cannot look for televisions on its network: ${c.search_failed}.` : t('No television has been found on the network yet.')));
  paint(cast);
  // The server starts looking when first asked: a moment later the list shows what it found. Only the list
  // is drawn again, so nothing typed elsewhere on the page is lost.
  if (!cast.tvs.some((tv) => !tv.by_hand) && !cast.search_failed) {
    ctx.later(() => api.get('/cast').then((again) => { if (list.isConnected) paint(again); }).catch(() => {}), 2500);
  }
  return h('section', {}, h('h2', {}, t('Televisions')),
    h('p', { class: 'lede' }, t('Chromecasts and televisions with Google Cast are listed under the television button in the player. The server plays on them itself, so any browser can be the remote, and a film plays on when the phone that started it sleeps.')),
    list,
    h('p', {}, t('A television on another part of the network, such as a separate network for smart devices, is not found by itself: add it by its IP address. The server reaches it on port 8009, and the television fetches the film from the server.')),
    h('form', { class: 'tv-add', onsubmit: add }, field(t('IP address'), address), field(t('Name (optional)'), name), h('button', { class: 'btn', type: 'submit' }, t('Add'))));
}

/** A playlist's file as text: in UTF-8 as nearly all are, else in the Cyrillic of older Windows, which is what the
 *  rest are. */
async function playlistText(file) {
  const bytes = await file.arrayBuffer();
  try {
    return new TextDecoder('utf-8', { fatal: true }).decode(bytes);
  } catch {
    return new TextDecoder('windows-1251').decode(bytes);
  }
}

/** Live television: the playlists of a subscription and how each was last read, the groups of channels that are
 *  shown, and where recordings go. */
function liveSection(ctx, data, groups, settings) {
  if (!data) return null;
  const head = [h('h2', {}, t('Live TV')),
    h('p', { class: 'lede' }, t('A television subscription comes as a playlist link. Add it here and its channels appear under Live TV, with their guide; any programme can be recorded at one press. The link holds the key to your subscription: it stays on the server and is shown to nobody again. Channels play on the home network.'))];
  if (data.enabled === false) {
    return h('section', {}, head, h('p', { class: 'note' }, t('This server runs offline, and a channel is fetched from the internet: there is no live television on it.')));
  }
  const link = h('input', { type: 'text', inputmode: 'url', placeholder: 'http://…/playlist.m3u8', autocomplete: 'off', spellcheck: 'false' });
  const guide = h('input', { type: 'text', inputmode: 'url', placeholder: 'http://…/epg.xml.gz', autocomplete: 'off', spellcheck: 'false' });
  const file = h('input', { type: 'file', accept: '.m3u,.m3u8,.txt,audio/x-mpegurl,application/vnd.apple.mpegurl', hidden: true });
  const added = (r) => {
    // A provider's line for its library of films, pasted here: the server set that library up instead.
    if (r.portal) toast(t('That line is a library of films and series: it is under Online now'));
    else toast(tn(r.channels, 'Added {0} channel', 'Added {0} channels'));
    ctx.reload();
  };
  const add = (e) => {
    e.preventDefault();
    if (!link.value.trim()) { link.focus(); return; }
    run(e.submitter, async () => added(await api.post('/live/sources', { url: link.value.trim(), guide_url: guide.value.trim() || undefined })));
  };
  file.addEventListener('change', () => {
    const picked = file.files[0];
    if (!picked) return;
    run(null, async () => {
      if (picked.size > 30 * 1024 * 1024) throw new Error(t('This file is too large to be a playlist.'));
      added(await api.post('/live/sources', { name: picked.name.replace(/\.(m3u8?|txt)$/i, ''), text: await playlistText(picked), guide_url: guide.value.trim() || undefined }));
    }).finally(() => { file.value = ''; });
  });

  const guideDialog = (src) => dialog(t`The guide of ${src.name}`, (close) => {
    const field_ = h('input', { type: 'text', inputmode: 'url', placeholder: 'http://…/epg.xml.gz', autocomplete: 'off', spellcheck: 'false' });
    return {
      body: h('form', { id: 'live-guide', onsubmit: (e) => { e.preventDefault(); close(field_.value.trim()); } },
        h('p', { class: 'lede', style: { margin: '0 0 1rem' } }, src.guide_by_hand
          ? t('A guide was given by hand for this playlist. Type another link, or leave the field empty to go back to the guide the playlist names.')
          : t('The guide is the one the playlist names, when it names one. To use another (an XMLTV file, gzipped or not), type its link.')),
        field(t('Link to the guide'), field_)),
      footer: [h('button', { class: 'btn', type: 'button', onclick: () => close() }, t('Cancel')), h('button', { class: 'btn primary', type: 'submit', form: 'live-guide' }, t('Save'))],
    };
  }).then(async (value) => {
    if (value === undefined) return;
    await run(null, async () => { await api.put(`/live/sources/${src.id}`, { guide_url: value }); toast(t('The guide is being read')); });
    ctx.refresh();
  });
  const row = (src) => {
    const lines = [[src.host ? t`From ${src.host}` : t('Given as a file'), tn(src.channels, '{0} channel', '{0} channels'), src.hidden ? t`${src.hidden} hidden` : '',
      src.host && src.loaded_at ? t`read ${fmt.ago(src.loaded_at)}` : ''].filter(Boolean).join(' · ')];
    const out = [h('b', {}, src.name), h('span', {}, lines[0])];
    if (src.reading) out.push(h('span', { class: 'status busy' }, h('span', { class: 'dot' }), src.reading === 'guide' ? t('Reading the guide…') : t('Reading the playlist…')));
    if (src.error) out.push(h('span', { class: 'bad' }, t`The playlist could not be read again, so the channels are as they were: ${tServer(src.error)}.`));
    if (src.guide_error) out.push(h('span', { class: 'bad' }, t`The guide could not be read: ${tServer(src.guide_error)}.`));
    else if (src.guide_host) out.push(h('span', {}, [t`Guide from ${src.guide_host}`, tn(src.with_guide, '{0} channel has one', '{0} channels have one'), src.guide_at ? t`read ${fmt.ago(src.guide_at)}` : ''].filter(Boolean).join(' · ')));
    else out.push(h('span', {}, t('The playlist names no guide. One can be given by its link.')));
    if (src.on_demand) out.push(h('span', {}, tn(src.on_demand, '{0} film or series in the playlist is left out: only channels are kept.', '{0} films and series in the playlist are left out: only channels are kept.')));
    return h('li', {}, h('div', { class: 'main' }, out),
      h('button', { class: 'btn small', type: 'button', disabled: !!src.reading, onclick: (e) => run(e.currentTarget, async () => {
        await api.post(`/live/sources/${src.id}/refresh`);
        toast(src.host ? t('Reading the playlist and its guide again') : t('Reading the guide again'));
        ctx.refresh();
      }) }, t('Read again')),
      h('button', { class: 'btn small', type: 'button', onclick: () => guideDialog(src) }, t('Guide…')),
      h('button', { class: 'btn small danger', type: 'button', onclick: async () => {
        if (!await confirmDialog(t`Remove ${src.name}?`, t('Its channels and their guide go. What was recorded stays, and what was still to be recorded from it is not.'), t('Remove'), true)) return;
        await run(null, async () => { await api.del(`/live/sources/${src.id}`); toast(t`Removed ${src.name}`); });
        ctx.reload();
      } }, t('Remove')));
  };
  // While something is being read, the page follows along.
  if (data.sources.some((src) => src.reading)) ctx.later(() => ctx.refresh(), 2000);

  // Groups: a provider's playlist holds every country's channels, and most homes watch a few of them.
  const named = groups.filter((g) => g.name !== null);
  const hiddenGroups = groups.filter((g) => g.channels > 0 && g.hidden === g.channels);
  const groupList = named.length > 1 ? h('details', { class: 'fine', open: hiddenGroups.length > 0 },
    h('summary', {}, hiddenGroups.length ? t`Groups of channels (${hiddenGroups.length} hidden)` : t('Groups of channels')),
    h('p', { class: 'hint', style: { marginBottom: '.7rem' } }, t('A group that is switched off leaves every list, and no guide is kept for its channels.')),
    h('ul', { class: 'list groups' }, named.map((g) => h('li', {},
      h('label', { class: 'switch' }, h('input', { type: 'checkbox', checked: g.hidden < g.channels, onchange: (e) => run(null, async () => {
        const show = e.target.checked;
        await api.post('/live/channels/hide', { hidden: !show, group: g.name });
        toast(show ? t`${g.name} is shown` : t`${g.name} is hidden`);
        ctx.reload();
      }) }), h('span', {}, g.name)),
      h('span', { class: 'n' }, g.hidden && g.hidden < g.channels ? t('{0} of {1} shown', g.channels - g.hidden, g.channels) : String(g.channels)))))) : null;
  // Channels hidden one at a time, from their own pages: listed when asked for, each a press from being shown again.
  const wholly = new Set(hiddenGroups.map((g) => g.name));
  const singles = h('ul', { class: 'list' });
  const hiddenSingles = data.sources.some((src) => src.hidden) ? h('details', { class: 'fine', ontoggle: async (e) => {
    if (!e.target.open || singles.childElementCount) return;
    try {
      const res = await api.get('/live/channels?hidden=only&limit=500');
      const list = res.channels.filter((c) => !wholly.has(c.group));
      singles.replaceChildren(...(list.length ? list.map((c) => h('li', {}, h('div', { class: 'main' }, h('b', {}, c.name), c.group ? h('span', {}, c.group) : null),
        h('button', { class: 'btn small', type: 'button', onclick: (ev) => run(ev.currentTarget, async () => {
          await api.post('/live/channels/hide', { hidden: false, channel: c.id });
          toast(t`${c.name} is shown`);
          ctx.reload();
        }) }, t('Show'))))
        : [h('li', {}, h('div', { class: 'main' }, h('span', {}, t('No channel is hidden by itself: only whole groups are.'))))]));
    } catch (err) {
      toast(err.message, 'error');
    }
  } }, h('summary', {}, t('Channels hidden one at a time')), singles) : null;

  // Recording: where, and how much before and after a programme's own times.
  const folder = h('input', { type: 'text', value: settings['live.recordings_dir'] || data.recordings_folder || '', autocomplete: 'off', spellcheck: 'false' });
  const early = h('input', { type: 'number', min: '0', max: '3600', step: '10', value: String(settings['live.record_early_seconds'] ?? 60) });
  const late = h('input', { type: 'number', min: '0', max: '3600', step: '10', value: String(settings['live.record_late_seconds'] ?? 180) });
  const save = (e) => {
    e.preventDefault();
    run(e.submitter, async () => {
      await api.put('/settings', { 'live.recordings_dir': folder.value.trim(), 'live.record_early_seconds': Number(early.value) || 0, 'live.record_late_seconds': Number(late.value) || 0 });
      toast(t('Saved changes'));
      ctx.refresh();
    });
  };
  const recording = [h('h3', {}, t('Recording')),
    h('p', { class: 'hint', style: { marginBottom: '.8rem' } }, t('A programme is recorded as the channel sends it, nothing converted, and kept as a library of its own. Guides are rarely exact to the minute, so a recording starts a little early and ends a little late.')),
    h('form', { class: 'live-rec', onsubmit: save },
      h('div', { class: 'with-button' }, field(t('Folder for recordings'), folder),
        h('button', { class: 'btn', type: 'button', onclick: async () => { const picked = await pickFolder(folder.value || '/'); if (picked) folder.value = picked; } }, t('Choose…'))),
      data.free_bytes ? h('p', { class: 'hint' }, t`${fmt.bytes(data.free_bytes)} free there`) : null,
      h('div', { class: 'cols' }, field(t('Start early, seconds'), early), field(t('End late, seconds'), late)),
      h('button', { class: 'btn', type: 'submit' }, t('Save')))];
  const fetching = data.streams.length ? [h('h3', {}, t('Being watched now')), h('ul', { class: 'list' }, data.streams.map((st) => h('li', {}, h('div', { class: 'main' }, h('b', {}, st.name),
    h('span', {}, [st.copy ? t('its own picture, passed on') : t`converted to ${st.height}p`, tn(st.viewers, '{0} viewer', '{0} viewers'), st.state === 'failed' ? t('stopped') : ''].filter(Boolean).join(' · '))))))] : null;

  return h('section', {}, head,
    data.sources.length ? h('ul', { class: 'list' }, data.sources.map(row)) : null,
    h('form', { class: 'live-add', onsubmit: add },
      field(data.sources.length ? t('Another playlist link') : t('Playlist link'), link),
      h('details', { class: 'fine' }, h('summary', {}, t('A guide the playlist does not name')),
        field(t('Link to the guide (XMLTV)'), guide, t('Most playlists name their own guide, and this stays empty.'))),
      h('div', { class: 'btn-row' }, h('button', { class: 'btn primary', type: 'submit' }, t('Add')),
        h('button', { class: 'btn quiet', type: 'button', onclick: () => file.click() }, t('…or choose a playlist file')), file)),
    data.sources.length ? [groupList, hiddenSingles, recording, fetching] : null);
}

const PLATFORMS = { ios: 'iPhone', ipados: 'iPad', macos: 'Mac', windows: 'Windows PC', linux: 'Linux PC', tvos: 'Apple TV', android: 'Android', androidtv: 'Android TV', roku: 'Roku', webos: 'LG TV', tizen: 'Samsung TV', tv: 'Television' };

/** Asks for a new name for a paired app or a television, and saves it. */
async function renameDevice(ctx, d) {
  const name = h('input', { type: 'text', value: d.name, maxlength: '60', required: true });
  const value = await dialog(t('Rename device'), (close) => ({
    body: h('form', { id: 'rename-device', onsubmit: (e) => { e.preventDefault(); close(name.value.trim()); } }, field(t('Name'), name)),
    footer: [h('button', { class: 'btn', type: 'button', onclick: () => close() }, t('Cancel')),
      h('button', { class: 'btn primary', type: 'submit', form: 'rename-device' }, t('Save'))],
  }));
  if (!value || value === d.name) return;
  await run(null, async () => { await api.put(`/devices/${d.id}`, { name: value }); toast(t('Saved changes')); });
  ctx.refresh();
}

/** Televisions, consoles and players that find the library by DLNA: the switch, the name they list it under, the
 *  televisions on another part of the network told by address, and each television that came, with what it played. */
function dlnaSection(ctx, status, settings, tvs) {
  const on = !!settings['dlna.enabled'];
  const name = h('input', { type: 'text', value: settings['dlna.name'] || '', placeholder: settings['server.name'] || 'Kinoteka', maxlength: '60', autocomplete: 'off' });
  const named = h('input', { type: 'text', value: settings['dlna.announce_to'] || '', placeholder: '192.168.6.20', inputmode: 'decimal',
    autocomplete: 'off', spellcheck: 'false' });
  const save = (e) => {
    e.preventDefault();
    run(e.submitter, async () => {
      await api.put('/settings', { 'dlna.name': name.value.trim(), 'dlna.announce_to': named.value.trim() });
      toast(t('Saved changes'));
      ctx.refresh();
    });
  };
  const state = !status ? null
    : status.sign_in_at_home ? h('p', { class: 'hint bad' }, t('Everyone at home must sign in (see Access), and a television cannot: it does not find the library until home connections may watch without signing in.'))
    : status.error ? h('p', { class: 'hint bad' }, t`Televisions may not find the library: ${status.error}.`)
    : status.running ? h('p', { class: 'hint' }, t`Televisions list it as “${status.name}”.`)
    : null;
  const row = (d) => {
    const recent = (d.recent || []).map((r) => h('li', {}, h('span', { class: 'when' }, fmt.ago(r.at)), ' ', r.title));
    return h('li', {},
      h('div', { class: 'main' }, h('b', {}, d.name), h('span', {}, [d.address, t`last seen ${fmt.ago(d.last_seen)}`].filter(Boolean).join(' · ')),
        recent.length ? h('details', { class: 'fine' }, h('summary', {}, tn(d.played, 'Watched {0} time', 'Watched {0} times')), h('ul', { class: 'watched' }, recent)) : null),
      h('button', { class: 'btn small', type: 'button', onclick: () => renameDevice(ctx, d) }, t('Rename')),
      h('button', { class: 'btn small danger', type: 'button', onclick: async () => {
        if (!await confirmDialog(t`Forget ${d.name}?`, t('It is listed again, with an empty history, the next time it opens the library.'), t('Forget'), true)) return;
        await run(null, async () => { await api.del(`/devices/${d.id}`); toast(t`Forgot ${d.name}`); });
        ctx.refresh();
      } }, t('Forget')));
  };
  return h('section', {}, h('h2', {}, t('Televisions without the app')),
    h('p', { class: 'lede' }, t('Smart TVs, game consoles and players such as VLC or Kodi find the library on the home network by DLNA and play its films and shows, without the app and without signing in. Videos only: never the photos, and never a title someone hid.')),
    h('label', { class: 'switch' }, h('input', { type: 'checkbox', checked: on, onchange: (e) => run(null, async () => {
      await api.put('/settings', { 'dlna.enabled': e.target.checked });
      toast(e.target.checked ? t('Televisions find the library') : t('Televisions no longer find the library'));
      ctx.refresh();
    }) }), h('span', {}, t('Let televisions find the library'))),
    on ? [state,
      status && !status.can_convert ? h('p', { class: 'hint' }, t('Without ffmpeg, a film a television cannot play as it is is not converted for it.')) : null,
      h('form', { class: 'dlna-form', onsubmit: save }, field(t('Name on televisions'), name), field(t('Also tell these televisions'), named),
        h('button', { class: 'btn', type: 'submit' }, t('Save'))),
      h('p', { class: 'hint' }, t('A television on another part of the network, such as a separate network for smart devices, does not hear the library announce itself: type its IP address above and the server tells it directly.')),
      tvs.length
        ? [h('h3', {}, t('Televisions and players')), h('ul', { class: 'list devices' }, tvs.map(row))]
        : h('p', { class: 'hint' }, t('No television has come yet. On the television, open the list of sources or the media player and look for the name above.'))]
      : null);
}

/** How a phone or a television app at home reaches the server: a QR code, the address, and the code an app takes;
 *  then every app paired with it, with what each watched. */
function devicesSection(ctx, c, paired, outsideMode, passes) {
  const row = (d) => {
    const where = d.outside_seen && d.outside_seen >= d.last_seen - 60 ? t`from outside, ${d.address}` : d.address;
    const owner = d.user ? d.user.name : t('the household');
    const recent = (d.recent || []).map((r) => h('li', {}, h('span', { class: 'when' }, fmt.ago(r.at)), ' ',
      r.what === 'television' ? t`${r.title} on a television` : r.what === 'kept' ? t`${r.title}, kept on the device` : r.title,
      r.outside ? h('span', { class: 'away' }, ` · ${t('away')}`) : null));
    const ended = d.guest && d.ends_at && d.ends_at * 1000 <= Date.now();
    // A guest's phone came by a pass: who it is, and until when. One of the household's phones may hand passes out.
    const guestLine = d.guest ? (ended ? t('Guest, its pass has ended') : d.ends_at ? t`Guest until ${until(d.ends_at)}` : t('Guest, until taken back')) : null;
    const phone = !d.guest && !['tvos', 'androidtv', 'roku', 'webos', 'tizen', 'tv', 'dlna'].includes(d.platform);
    return h('li', { class: d.outside && !ended ? '' : 'pending' },
      h('div', { class: 'main' }, h('b', {}, d.name),
        h('span', {}, [PLATFORMS[d.platform] ? t(PLATFORMS[d.platform]) : d.platform, guestLine || owner, t`last seen ${fmt.ago(d.last_seen)} ${where}`].filter(Boolean).join(' · ')),
        recent.length ? h('details', { class: 'fine' }, h('summary', {}, tn(d.played, 'Watched {0} time', 'Watched {0} times')), h('ul', { class: 'watched' }, recent)) : null),
      d.guest ? null : h('label', { class: 'switch' }, h('input', { type: 'checkbox', checked: d.outside, 'aria-label': t`${d.name} may watch away from home`,
        onchange: (e) => run(null, async () => {
          await api.put(`/devices/${d.id}`, { outside: e.target.checked });
          toast(e.target.checked ? t`${d.name} may watch away from home` : t`${d.name} watches at home only`);
          ctx.refresh();
        }) }), h('span', {}, t('Away from home'))),
      phone ? h('label', { class: 'switch' }, h('input', { type: 'checkbox', checked: !!d.share, 'aria-label': t`${d.name} hands out guest passes`,
        onchange: (e) => run(null, async () => {
          await api.put(`/devices/${d.id}`, { share: e.target.checked });
          toast(e.target.checked ? t`${d.name} hands out guest passes` : t`${d.name} no longer hands out guest passes`);
          ctx.refresh();
        }) }), h('span', {}, t('Guest passes'))) : null,
      h('button', { class: 'btn small', type: 'button', onclick: () => renameDevice(ctx, d) }, t('Rename')),
      h('button', { class: 'btn small danger', type: 'button', onclick: async () => {
        if (!await confirmDialog(t`Unpair ${d.name}?`, t('It stops working at once. Opening the app at home pairs it again.'), t('Unpair'), true)) return;
        await run(null, async () => { await api.del(`/devices/${d.id}`); toast(t`Unpaired ${d.name}`); });
        ctx.refresh();
      } }, t('Unpair')));
  };
  const waiting = paired.filter((d) => !d.outside).length;
  return h('section', {}, h('h2', {}, t('Phones and other devices')),
    c && c.address ? [h('p', { class: 'lede' }, t('Point a phone’s camera at the code to open Kinoteka there, or type the address.')),
      h('div', { class: 'connect' },
        h('img', { class: 'qr', src: '/api/v1/connect/qr.svg', alt: t('A QR code with this address'), width: '176', height: '176' }),
        h('div', {}, h('p', { class: 'address' }, c.address),
          c.code ? h('p', { class: 'hint' }, t('Kinoteka’s apps for televisions find this server on their own on this network. Where one does not, type this code into it:'), ' ',
            h('b', { class: 'code' }, c.code)) : null,
          h('p', { class: 'hint' }, t('A television without the app can open this in its browser:'), ' ', h('b', {}, `${c.address.replace(/\/+$/, '')}/tv/`))))] : null,
    h('h3', {}, t('Paired apps')),
    paired.length
      ? [h('p', { class: 'hint' }, outsideMode === 'off'
          ? t('Apps pair by themselves the first time they open at home. Outside access is off, so they watch at home only.')
          : waiting ? tn(waiting, '{0} app waits for you to let it watch away from home.', '{0} apps wait for you to let them watch away from home.')
          : t('Apps pair by themselves the first time they open at home. The first phone or tablet may watch away from home at once; allow any other here.')),
        h('p', { class: 'hint' }, t('An app that may watch away from home may also keep films on its device, to watch where it cannot reach the server.')),
        h('ul', { class: 'list devices' }, paired.map(row))]
      : h('p', { class: 'hint' }, t('No app has paired yet. An app pairs by itself the first time it opens on the home network.')),
    passesPart(ctx, passes, outsideMode));
}

const LASTS = [['hour', 'An hour'], ['day', 'A day'], ['week', 'A week'], ['always', 'Until taken back']];

/** When a pass ends, as the clock here says it: "Today, 21:30", "Wed, 16 Dec, 09:00". */
const until = (ts) => `${fmt.dayName(ts)}, ${fmt.time(ts)}`;

/** Guest passes: watching handed to somebody else's phone for a while, as a QR code or a link; the passes handed
 *  out, with the phone each paired, each taken back at a press. */
function passesPart(ctx, passes, outsideMode) {
  const lasts = h('select', { 'aria-label': t('How long') }, LASTS.map(([v, label]) => h('option', { value: v }, t(label))));
  lasts.value = 'day';
  const label = h('input', { type: 'text', maxlength: '60', placeholder: t('For whom (optional)'), autocomplete: 'off' });
  const make = (e) => {
    e.preventDefault();
    run(e.submitter, async () => {
      const made = await api.post('/devices/passes', { lasts: lasts.value, label: label.value.trim() });
      label.value = '';
      await showPass(made);
      ctx.refresh();
    });
  };
  const state = (p) => ({
    waiting: t('Not used yet'),
    in_use: p.device ? t`Used by ${p.device.name}` : t('In use'),
    ended: t('Ended'),
    lapsed: t('Never used'),
    unpaired: t('Its phone was unpaired'),
  }[p.state] || p.state);
  const row = (p) => h('li', { class: p.state === 'ended' || p.state === 'lapsed' || p.state === 'unpaired' ? 'pending' : '' },
    h('div', { class: 'main' }, h('b', {}, p.label || t(LASTS.find(([v]) => v === p.lasts)?.[1] || p.lasts)),
      h('span', {}, [state(p), p.ends_at ? t`until ${until(p.ends_at)}` : t('until taken back'), p.made_by ? t`made by ${p.made_by}` : null].filter(Boolean).join(' · '))),
    h('button', { class: 'btn small danger', type: 'button', onclick: async () => {
      if (!await confirmDialog(t('Take this pass back?'), p.device ? t`${p.device.name} stops working at once.` : t('Its code stops working.'), t('Take back'), true)) return;
      await run(null, async () => { await api.del(`/devices/passes/${p.id}`); toast(t('The pass is taken back')); });
      ctx.refresh();
    } }, t('Take back')));
  return [h('h3', {}, t('Guest passes')),
    h('p', { class: 'hint' }, t('A pass lets somebody else’s phone watch, at home and away, for as long as you choose: films and shows, live television, the online library, and films kept on the phone. Scanned or opened on their phone, it opens Kinoteka, or its store page first.')),
    outsideMode === 'off' ? h('p', { class: 'hint bad' }, t('Outside access is off, so a guest can join and watch at home only.')) : null,
    h('form', { class: 'btn-row', onsubmit: make }, lasts, label, h('button', { class: 'btn primary', type: 'submit' }, t('Make a pass'))),
    passes.length ? h('ul', { class: 'list devices' }, passes.map(row)) : null];
}

/** A pass just made: its QR code and its link, shown this once. */
async function showPass(made) {
  const qr = h('div', { class: 'pass-qr' });
  if (made.qr) qr.innerHTML = made.qr;
  const link = h('input', { type: 'text', readonly: true, value: made.link, onfocus: (e) => e.target.select() });
  const lasting = made.pass.ends_at ? t`It works until ${until(made.pass.ends_at)}.` : t('It works until you take it back.');
  await dialog(t('Guest pass'), (close) => ({
    body: h('div', { class: 'pass' }, qr,
      h('p', {}, t('Point the guest’s phone camera at the code, or send them the link. It pairs one phone, once.'), ' ', lasting),
      link),
    footer: [
      navigator.share ? h('button', { class: 'btn', type: 'button', onclick: () => navigator.share({ title: t('Kinoteka guest pass'), url: made.link }).catch(() => {}) }, t('Share')) : null,
      h('button', { class: 'btn', type: 'button', onclick: () => run(null, async () => { await navigator.clipboard.writeText(made.link); toast(t('Link copied')); }) }, t('Copy link')),
      h('button', { class: 'btn primary', type: 'button', onclick: () => close() }, t('Done'))],
  }));
}

function pluginsSection(ctx, data, info) {
  const runsOf = (id) => data.runs.filter((r) => r.plugin === id);
  return h('section', {}, h('h2', {}, t('Plugins')),
    h('p', { class: 'lede' }, t('A plugin is a script in the folder '), h('code', {}, data.dir),
      t('. It is started for the events it asks for, gets them as JSON on standard input, and can add its own buttons to title pages. Scripts can be written in Python or anything else the server can run; see '),
      h('code', {}, t('docs/PLUGINS.md')), t(' and the examples that come with Kinoteka.')),
    data.plugins.length ? h('ul', { class: 'list' }, data.plugins.map((p) => {
      const last = runsOf(p.id)[0];
      return h('li', {},
        h('div', { class: 'main' }, h('b', {}, p.name), p.description ? h('span', {}, p.description) : null,
          h('span', {}, [p.events.length ? t`Listens for ${p.events.join(', ')}` : null, p.action ? t`Adds the button “${p.action}”` : null].filter(Boolean).join('. ')),
          last ? h('span', { class: last.ok ? 'good' : 'bad' }, t`Last run ${fmt.ago(last.started_at)}: ${last.ok ? t('finished') : t('failed')}${last.message ? ` — ${last.message}` : ''}${!last.ok && last.log ? ` — ${last.log.split('\n').pop()}` : ''}`) : null),
        h('label', { class: 'switch' }, h('input', { type: 'checkbox', checked: p.enabled, 'aria-label': t`Enable ${p.name}`, onchange: (e) => run(null, async () => {
          await api.put(`/plugins/${encodeURIComponent(p.id)}/enabled`, { enabled: e.target.checked });
        }) }), t('On')));
    })) : h('p', { class: 'note' }, t('No plugins are installed. Copy a script into the folder above and it appears here straight away.')));
}

function hooksSection(ctx, settings) {
  const hooks = settings.webhooks || [];
  const save = (list) => run(null, async () => { await api.put('/settings', { webhooks: list }); ctx.refresh(); });
  const url = h('input', { type: 'url', placeholder: t('http://homeassistant.local:8123/api/webhook/kinoteka'), 'aria-label': t('Address') });
  const events = h('input', { type: 'text', placeholder: t('All events'), 'aria-label': t('Events') });
  const secret = h('input', { type: 'password', placeholder: t('Optional'), autocomplete: 'off', 'aria-label': t('Signing secret') });
  return h('section', {}, h('h2', {}, t('Hooks for other apps')),
    h('p', { class: 'lede' }, t('Kinoteka can tell another app on your network when something happens, by sending the event as JSON to an address you give it — for example to let Home Assistant dim the lights when playback starts.')),
    hooks.length ? h('ul', { class: 'list', style: { marginBottom: '1rem' } }, hooks.map((hk, i) => h('li', {},
      h('div', { class: 'main' }, h('b', {}, hk.url), h('span', {}, `${hk.events.length ? hk.events.join(', ') : t('All events')}${hk.has_secret ? t(' — signed') : ''}`)),
      h('button', { class: 'btn small danger', type: 'button', onclick: () => save(hooks.filter((_, j) => j !== i)) }, t('Remove'))))) : null,
    h('form', { onsubmit: (e) => {
      e.preventDefault();
      if (!url.value.trim()) return;
      save([...hooks, { url: url.value.trim(), events: events.value.split(',').map((x) => x.trim()).filter(Boolean), secret: secret.value }]);
    } },
      h('div', { class: 'cols' }, field(t('Address'), url), field(t('Events'), events, t('Comma separated, e.g. playback.started, playback.stopped, item.added'))),
      h('div', { class: 'cols' }, field(t('Signing secret'), secret, t('If set, each request carries an HMAC-SHA256 signature in X-Kinoteka-Signature.')), h('div', {})),
      h('button', { class: 'btn', type: 'submit' }, t('Add hook'))));
}

function updatesSection(ctx, settings, up) {
  const st = up.state;
  const repo = h('input', { type: 'text', value: up.repo || '', placeholder: t('owner/repository'), style: { maxWidth: '20rem' } });
  const file = h('input', { type: 'file', accept: '.gz,.tgz,application/gzip', hidden: true });
  const waitForRestart = async (version) => {
    toast(t`Version ${version} installed — restarting`);
    for (let i = 0; i < 60; i++) {
      await new Promise((r) => setTimeout(r, 1000));
      try {
        const p = await api.get('/ping');
        if (p.version === version) { location.reload(); return; }
      } catch { /* still restarting */ }
    }
    toast(t('The server did not come back. Check it on the machine itself.'), 'error');
  };
  file.addEventListener('change', () => file.files[0] && run(null, async () => {
    toast(t('Checking the update file…'));
    const res = await api.upload('/update/upload', file.files[0]);
    await waitForRestart(res.version);
  }));
  const status = up.offline ? t('Offline mode: this server never contacts GitHub. Updates are installed from a file.')
    : st.error ? st.error
      : st.available ? t`Version ${st.latest} is available.`
        : st.checked_at ? t`Up to date. Checked ${fmt.ago(st.checked_at)}.` : t('Not checked yet.');
  return h('section', {}, h('h2', {}, t('Updates')),
    h('p', { class: 'lede' }, t('New versions come from the project’s GitHub releases and are only installed if they carry the project’s signature. Checking for one is the only time Kinoteka contacts GitHub. On a machine with no internet, download the release file elsewhere and install it from here.')),
    h('ul', { class: 'list', style: { marginBottom: '1rem' } },
      h('li', {}, h('div', { class: 'main' }, h('b', {}, t`Kinoteka ${up.current}`), h('span', { class: st.error && !up.offline ? 'bad' : st.available ? 'good' : '' }, status),
        st.available && st.notes ? h('span', { style: { whiteSpace: 'pre-wrap', marginTop: '.4rem' } }, st.notes) : null,
        up.blocker ? h('span', {}, t`Cannot install by itself: ${tServer(up.blocker)}.`) : null),
        !up.offline ? h('button', { class: 'btn small', type: 'button', onclick: (e) => run(e.currentTarget, async () => { await api.post('/update/check'); ctx.refresh(); }) }, t('Check now')) : null,
        st.available && up.can_self_update ? h('button', { class: 'btn small primary', type: 'button', onclick: (e) => run(e.currentTarget, async () => {
          const res = await api.post('/update/apply');
          await waitForRestart(res.version);
        }) }, t`Install ${st.latest}`) : null),
      h('li', {}, h('div', { class: 'main' }, h('b', {}, t('Install from a file')), h('span', {}, t`The release file for this machine is kinoteka-${up.target}.tar.gz.`)),
        h('button', { class: 'btn small', type: 'button', disabled: !up.can_self_update, onclick: () => file.click() }, t('Choose file')), file),
      !up.offline ? h('li', {}, h('div', { class: 'main' }, h('b', {}, t('Look for updates once a day')), h('span', {}, t('Off by default. When on, the server asks GitHub for the latest version number every few hours; nothing is installed without you.'))),
        h('label', { class: 'switch' }, h('input', { type: 'checkbox', checked: up.auto_check, 'aria-label': t('Look for updates automatically'), onchange: (e) => run(null, () => api.put('/settings', { 'update.auto_check': e.target.checked })) }), t('On'))) : null),
    !up.offline ? h('form', { class: 'btn-row', onsubmit: (e) => { e.preventDefault(); run(null, async () => { await api.put('/settings', { 'update.repo': repo.value.trim() }); toast(t('Saved changes')); ctx.refresh(); }); } },
      h('label', { class: 'field', style: { margin: 0, flex: '1 1 14rem', maxWidth: '22rem' } }, h('span', {}, t('GitHub repository')), repo),
      h('button', { class: 'btn', type: 'submit', style: { alignSelf: 'end' } }, t('Save'))) : null,
    up.trusted_keys === 0 ? h('p', { class: 'note warn', style: { marginTop: '1rem' } }, t('This build was made without a release key, so it cannot verify (or install) updates. See the README, “Releasing”.')) : null);
}

function aboutSection(info) {
  const c = info.counts;
  return h('section', {}, h('h2', {}, t('About this server')),
    h('table', { class: 'spec' }, h('tbody', {},
      [[t('Version'), `${info.version}${info.commit ? ` (${info.commit})` : ''}${info.built_at ? t`, built ${fmt.dateTime(info.built_at)}` : ''}`], [t('Running since'), fmt.ago(info.started_at)],
        [t('Library'), t`${c.movies} movies, ${c.shows} shows (${c.episodes} episodes), ${c.photos} photos, ${c.videos} videos`],
        [t('Data folder'), info.data_dir],
        [t('Network'), info.offline ? t('Offline mode: no connection is ever made to the internet.') : t('Contacts the internet only when you press Fetch or pull extras on a title, or check for updates.')]]
        .map(([k, v]) => h('tr', {}, h('th', { scope: 'row' }, k), h('td', {}, v))))),
    h('p', { class: 'lede', style: { marginTop: '1rem', fontSize: '.875rem' } },
      t('Kinoteka is open-source software. Fetched details and artwork come from TMDB: this product uses the TMDB API but is not endorsed or certified by TMDB. Playback uses hls.js (Apache-2.0); the typeface is Jost (SIL Open Font License).')),
    info.tmdb_logo ? h('img', { src: 'tmdb.svg', alt: t('TMDB'), style: { display: 'block', height: '1.1rem', marginTop: '.8rem' } }) : null,
    h('a', { class: 'btn', href: '#/setup', style: { marginTop: '1rem' } }, t('Run setup again')));
}

export async function settingsView(ctx) {
  if (!who.can_manage) {
    // Someone who only watches sees what is theirs: the account and this device.
    const mine = who.user ? (await api.get('/auth/sessions')).sessions : [];
    const locked = who.settings_pin && who.settings_pin.here === 'locked';
    return h('div', { class: 'page' }, h('div', { class: 'page-head' }, h('h1', {}, t('Settings'))),
      h('div', { class: 'settings' }, locked ? settingsUnlock() : null, accountSection(ctx, mine, 10), deviceSection(ctx),
        locked ? null : h('section', {}, h('p', { class: 'lede' }, t('Libraries, access and the other server settings are for admin accounts.')))));
  }
  const [libs, settings, info, plugins, access, users, devices, cast, reach, paired, dlna, television, groups, library, pin, passes, cloud] = await Promise.all([api.get('/libraries'), api.get('/settings'), api.get('/system/info'),
    api.get('/plugins'), api.get('/access'), api.get('/users'), api.get('/auth/sessions?all=1'), api.get('/cast').catch(() => ({ tvs: [], search_failed: null })),
    api.get('/connect').catch(() => null), api.get('/devices').catch(() => ({ devices: [] })), api.get('/dlna').catch(() => null),
    api.get('/live/sources').catch(() => null), api.get('/live/groups').catch(() => ({ groups: [] })), api.get('/portal').catch(() => null), api.get('/pin').catch(() => null),
    api.get('/devices/passes').catch(() => ({ passes: [] })),
    // (A server from before storage accounts has no such page, and a demo connects none.)
    api.get('/cloud').catch(() => null)]);
  // Televisions that came by DLNA are listed with DLNA, not with the paired apps.
  const apps = paired.devices.filter((d) => d.platform !== 'dlna');
  const tvs = paired.devices.filter((d) => d.platform === 'dlna');
  const name = h('input', { type: 'text', value: settings['server.name'] || 'Kinoteka', style: { maxWidth: '20rem' } });
  if (libs.libraries.some((l) => l.scan && (l.scan.running || (l.scan.queued && !l.scan.finished_at)))) ctx.later(() => ctx.refresh(), 2000);
  return h('div', { class: 'page' }, h('div', { class: 'page-head' }, h('h1', {}, t('Settings')),
    // What the server is doing: requests, data sent, how long answers take, room on the disks.
    h('a', { class: 'btn', href: '#/settings/ops' }, t('Ops'))),
    h('div', { class: 'settings' },
      librariesSection(ctx, libs.libraries, settings, cloud ? cloud.sources : []),
      cloud ? cloudSection(ctx, cloud, libs.libraries) : null,
      accessSection(ctx, access, users.users, devices.sessions),
      settingsPinSection(ctx),
      pin ? pinSection(ctx, pin) : null,
      accountSection(ctx, devices.sessions.filter((d) => who.user && d.user === who.user.name), access.min_password),
      languageSection(settings),
      fetchSection(ctx, settings, info),
      playbackSection(ctx, settings, info),
      liveSection(ctx, television, groups.groups, settings),
      onlineSection(ctx, library),
      televisionsSection(ctx, cast),
      dlnaSection(ctx, dlna, settings, tvs),
      devicesSection(ctx, reach, apps, access.outside, passes.passes),
      deviceSection(ctx),
      pluginsSection(ctx, plugins, info),
      hooksSection(ctx, settings),
      updatesSection(ctx, settings, info.update),
      h('section', {}, h('h2', {}, t('Server name')), h('p', { class: 'lede' }, t('Shown to apps that find this server on your network.')),
        h('form', { class: 'btn-row', onsubmit: (e) => { e.preventDefault(); run(null, async () => { await api.put('/settings', { 'server.name': name.value.trim() }); toast(t('Saved changes')); }); } },
          name, h('button', { class: 'btn', type: 'submit' }, t('Save')))),
      aboutSection(info)));
}
