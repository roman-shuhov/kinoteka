// Cloud storage in Settings: an account at a storage service connected once (Dropbox), and folders of it given to
// libraries like folders on a disk. Kinoteka only reads there; what is found is listed with the rest, and plays
// through the server.

import { api } from './api.js';
import { h, icon, toast, run, dialog, confirmDialog, sourceMark } from './ui.js';
import { t, tServer } from './i18n.js';

const KINDS = { movies: t('Movies'), shows: t('TV shows') };
/** How often the services are asked what changed, in minutes: the choices offered. */
const EVERY = [[15, t('every 15 minutes')], [60, t('every hour')], [360, t('every 6 hours')], [0, t('only when a library is scanned')]];
const field = (label, input, hint) => h('label', { class: 'field' }, h('span', {}, label), input, hint ? h('span', { class: 'hint' }, hint) : null);

/** Whether a library's folder is one at a storage service (`cloud:3/Films`). */
export const isCloudPath = (path) => /^cloud:\d+(\/|$)/.test(path || '');

/**
 * A library's folder as people read it: a folder on the server as it is, one at a storage service by the
 * service and the folder there ("Dropbox: Films").
 */
export function folderName(path, sources = []) {
  const m = /^cloud:(\d+)(?:\/(.*))?$/.exec(path || '');
  if (!m) return path;
  const source = sources.find((s) => s.id === Number(m[1]));
  return `${source ? source.service_name : t('Cloud storage')}: ${m[2] || t('the whole account')}`;
}

/** Lets you walk an account's folders and pick one. Resolves with the folder as a library keeps it. */
export function pickCloudFolder(source, start = '') {
  return dialog(t('Choose a folder in {0}', source.service_name), (close) => {
    const crumb = h('p', { class: 'crumb' });
    const list = h('div', { class: 'folder-list' });
    const choose = h('button', { class: 'btn primary', type: 'button', disabled: true }, t('Choose this folder'));
    let here = null;
    async function open(folder) {
      list.replaceChildren(h('p', { class: 'hint', style: { padding: '.8rem' } }, t('Asking {0}…', source.service_name)));
      try {
        const d = await api.get(`/cloud/${source.id}/folders${api.query({ folder })}`);
        here = d.path;
        choose.disabled = false;
        crumb.textContent = `${source.service_name}: ${d.folder || t('the whole account')}`;
        list.replaceChildren(
          ...(d.parent !== null ? [h('button', { type: 'button', onclick: () => open(d.parent) }, icon('back'), t('Up one level'))] : []),
          ...d.dirs.map((name) => h('button', { type: 'button', onclick: () => open(d.folder ? `${d.folder}/${name}` : name) }, icon('folder'), name)));
        if (!d.dirs.length) list.append(h('p', { class: 'hint', style: { padding: '.8rem' } }, t('No folders here.')));
        list.scrollTop = 0;
      } catch (e) {
        list.replaceChildren(h('p', { class: 'hint bad', style: { padding: '.8rem' } }, e.message));
      }
    }
    choose.addEventListener('click', () => close(here));
    open(start);
    return { body: h('div', {}, crumb, list), footer: [h('button', { class: 'btn', type: 'button', onclick: () => close() }, t('Cancel')), choose] };
  });
}

/** Picks a folder at one of the connected accounts: asks which account first where there are several. */
export async function pickFromCloud(sources) {
  const ok = sources.filter((s) => s.state === 'ok');
  if (!ok.length) return null;
  if (ok.length === 1) return pickCloudFolder(ok[0]);
  const source = await dialog(t('Which account?'), (close) => ({
    body: h('div', { class: 'folder-list' }, ok.map((s) => h('button', { type: 'button', onclick: () => close(s) }, icon('cloud'), `${s.service_name}: ${s.name}`))),
    footer: [h('button', { class: 'btn', type: 'button', onclick: () => close() }, t('Cancel'))],
  }));
  return source ? pickCloudFolder(source) : null;
}

/** Asks which library a folder joins: one of films or of shows there is, or a new one. */
function chooseLibrary(libraries, path, sources) {
  const fitting = libraries.filter((l) => KINDS[l.kind]);
  return dialog(t('Add it to which library?'), (close) => {
    const pick = h('select', {},
      fitting.map((l) => h('option', { value: `old:${l.id}` }, `${l.name} (${KINDS[l.kind]})`)),
      h('option', { value: 'new:movies' }, t('A new library of films')),
      h('option', { value: 'new:shows' }, t('A new library of TV shows')));
    const add = h('button', { class: 'btn primary', type: 'button', onclick: () => run(add, async () => {
      const [how, which] = pick.value.split(':');
      if (how === 'new') {
        await api.post('/libraries', { name: KINDS[which], kind: which, paths: [path] });
      } else {
        const lib = fitting.find((l) => String(l.id) === which);
        if (!lib.paths.includes(path)) await api.put(`/libraries/${lib.id}`, { paths: [...lib.paths, path] });
      }
      toast(t('Folder added — scanning now'));
      close(true);
    }) }, t('Add'));
    return {
      body: h('div', {}, h('p', { class: 'lede' }, folderName(path, sources)),
        field(t('Library'), pick, t('What is found there is listed with the rest of the library, with a small cloud on each poster.'))),
      footer: [h('button', { class: 'btn', type: 'button', onclick: () => close() }, t('Cancel')), add],
    };
  });
}

/**
 * Connects an account: the owner's own app at the service (its key typed here, unless this copy came with one),
 * then the service's page in another tab, whose code is brought back here.
 */
function connect(service) {
  return dialog(t('Connect {0}', service.name), (close) => {
    const body = h('div', {});
    const next = h('button', { class: 'btn primary', type: 'button' });
    const key = h('input', { type: 'text', autocomplete: 'off', spellcheck: false, autocapitalize: 'off', placeholder: 'a1b2c3d4e5f6g7h' });
    const code = h('input', { type: 'text', autocomplete: 'off', spellcheck: false, autocapitalize: 'off' });
    let begun = null;

    const begin = () => run(next, async () => {
      begun = await api.post('/cloud/begin', { service: service.id, app_key: key.value.trim() });
      second();
    });
    const finish = () => run(next, async () => {
      const done = await api.post('/cloud/finish', { id: begun.id, code: code.value.trim() });
      toast(t('Connected {0}', done.name));
      close(done);
    });

    function first() {
      next.textContent = t('Continue');
      next.onclick = begin;
      body.replaceChildren(
        h('p', { class: 'lede' }, t('Dropbox is read with an app of your own there, so that nobody stands between this server and your Dropbox. Making one takes a minute, once:')),
        h('ol', { class: 'steps' },
          h('li', {}, h('a', { href: 'https://www.dropbox.com/developers/apps', target: '_blank', rel: 'noopener noreferrer' }, t('Open the Dropbox App Console')),
            ' ', t('and press “Create app”. Choose “Scoped access” and how much of your Dropbox it may see, and give it any name nobody has taken.')),
          h('li', {}, t('On its Permissions tab tick files.metadata.read and files.content.read, then press Submit.')),
          h('li', {}, t('On its Settings tab copy the “App key” and paste it here.'))),
        field(t('App key'), key, t('The key is not a password: it only says which app asks. Kinoteka asks Dropbox for reading, and for nothing else.')));
      key.focus();
    }
    function second() {
      next.textContent = t('Connect');
      next.onclick = finish;
      body.replaceChildren(
        h('ol', { class: 'steps' },
          h('li', {}, h('a', { class: 'btn', href: begun.url, target: '_blank', rel: 'noopener noreferrer' }, t('Open {0}', service.name)),
            ' ', t('It asks whether this app may read your files. Allow it.')),
          h('li', {}, t('It then shows a code. Copy it and paste it here.'))),
        field(t('Code from {0}', service.name), code, t('The code is good once, for a few minutes.')));
      code.focus();
    }
    // A copy that came with a key of its own goes straight to the service.
    if (service.key) {
      body.replaceChildren(h('p', { class: 'lede' }, t('Asking {0}…', service.name)));
      next.hidden = true;
      api.post('/cloud/begin', { service: service.id }).then((b) => { begun = b; next.hidden = false; second(); })
        .catch((e) => { next.hidden = false; toast(e.message, 'error'); first(); });
    } else {
      first();
    }
    return { body, footer: [h('button', { class: 'btn', type: 'button', onclick: () => close() }, t('Cancel')), next] };
  });
}

/** The section of Settings: the accounts connected, each with its folders, and the way to connect one. */
export function cloudSection(ctx, cloud, libraries) {
  const sources = cloud.sources || [];
  const addFolder = async (source) => {
    const path = await pickCloudFolder(source);
    if (path && await chooseLibrary(libraries, path, sources)) ctx.reload();
  };
  const connectAnd = async (service) => {
    const done = await connect(service);
    if (!done) return;
    // Connected for the first time: which of its folders holds films is asked at once.
    if (!done.again) await addFolder({ id: done.id, service_name: service.name });
    ctx.reload();
  };
  const row = (s) => {
    const service = cloud.services.find((x) => x.id === s.service) || { id: s.service, name: s.service_name };
    return h('li', {},
      h('div', { class: 'main' },
        h('b', { class: 'cloud-name' }, sourceMark({ source: s.service }), s.service_name,
          h('span', { style: { display: 'inline', marginLeft: '.6rem' } }, s.account && s.account !== s.name ? `${s.name} (${s.account})` : s.name)),
        s.folders.length
          ? s.folders.map((f) => h('span', {}, `${f.folder || t('the whole account')} → ${f.library_name}`,
            h('span', { style: { display: 'inline', marginLeft: '.6rem' } }, f.kind === 'shows' ? t('Episodes: {0}', f.films) : t('Films: {0}', f.films))))
          : h('span', {}, t('None of its folders is in a library yet.')),
        s.state !== 'ok' ? h('span', { class: 'bad' }, s.note ? tServer(s.note) : t('{0} no longer lets the server in. Connect it again.', s.service_name)) : null),
      s.state === 'ok'
        ? h('button', { class: 'btn small', type: 'button', onclick: () => addFolder(s) }, t('Add a folder'))
        : h('button', { class: 'btn small primary', type: 'button', onclick: () => connectAnd(service) }, t('Connect again')),
      h('button', { class: 'btn small danger', type: 'button', onclick: async () => {
        if (await confirmDialog(t`Remove ${s.service_name}?`, t('The account is forgotten here, and its folders leave your libraries with the titles found in them. Nothing at the service is touched.'), t('Remove account'), true)) {
          await run(null, () => api.del(`/cloud/${s.id}`));
          ctx.reload();
        }
      } }, t('Remove')));
  };
  const every = h('select', { onchange: (e) => run(null, async () => {
    await api.put('/settings', { 'cloud.every': Number(e.target.value) });
    toast(t('Saved changes'));
  }) }, EVERY.map(([minutes, label]) => h('option', { value: minutes, selected: minutes === cloud.every }, label)));
  // A number of minutes chosen elsewhere is offered as it is.
  if (!EVERY.some(([minutes]) => minutes === cloud.every)) every.prepend(h('option', { value: cloud.every, selected: true }, t('every {0} minutes', cloud.every)));
  return h('section', {}, h('h2', {}, t('Cloud storage')),
    h('p', { class: 'lede' }, t('Films and shows kept with a storage service are listed with the rest. Connect the account once, then give one of its folders to a library. Kinoteka only reads there, and what it finds plays through this server.')),
    cloud.off ? h('p', { class: 'hint bad' }, t('The server runs in offline mode, so no storage service is contacted.')) : null,
    sources.length ? h('ul', { class: 'list', style: { marginBottom: '.9rem' } }, sources.map(row)) : null,
    h('div', { class: 'btn-row' }, cloud.services.map((service) =>
      h('button', { class: `btn ${sources.length ? '' : 'primary'}`, type: 'button', disabled: !!cloud.off, onclick: () => connectAnd(service) },
        sources.some((s) => s.service === service.id) ? t('Connect another {0}', service.name) : t('Connect {0}', service.name)))),
    sources.length ? h('div', { style: { marginTop: '1.2rem', maxWidth: '26rem' } },
      field(t('Look for new and removed files'), every, t('A scan looks in any case: “Scan now” on a library, and every start of the server.'))) : null);
}
