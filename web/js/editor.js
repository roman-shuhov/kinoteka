// Dialogs that change an item: details, artwork, the opt-in fetch, collections.

import { api } from './api.js';
import { h, fmt, toast, run, dialog, confirmDialog, sized } from './ui.js';
import { who } from './auth.js';
import { t, tn, tServer } from './i18n.js';
import { withPinCode } from './pin.js';

// The words for one kind of artwork, translated where they are used.
const UPLOAD = { poster: 'Upload poster', backdrop: 'Upload background', logo: 'Upload logo' };
const USE = { poster: 'Use this poster', backdrop: 'Use this backdrop', logo: 'Use this logo' };

const field = (label, input, hint) => h('label', { class: 'field' }, h('span', {}, label), input, hint ? h('span', { class: 'hint' }, hint) : null);

/** The "More" sheet of an item page. `refresh` re-renders the page. */
export function moreActions(item, refresh) {
  return dialog(item.title, (close) => {
    const act = (label, fn) => h('button', { class: 'btn', type: 'button', style: { justifyContent: 'flex-start' }, onclick: async () => { close(); await fn(); } }, label);
    const fetchable = item.kind === 'movie' || item.kind === 'show';
    return {
      body: h('div', { style: { display: 'grid', gap: '.5rem' } },
        act(t('Edit details'), () => editDetails(item).then((ok) => ok && refresh())),
        ['movie', 'show', 'season', 'episode', 'video'].includes(item.kind) ? act(t('Choose artwork'), () => artwork(item).then(refresh)) : null,
        // After the details are in, the same flow offers the trailer and the theme.
        fetchable ? act(t('Fetch details from TMDB'), async () => {
          if (!await fetchDetails(item)) return;
          refresh();
          await pullExtras(item);
          refresh();
        }) : null,
        fetchable ? act(t('Pull extras and music'), () => pullExtras(item).then(refresh)) : null,
        ['movie', 'show'].includes(item.kind) ? act(t('Add to a collection'), () => addToCollection(item).then((ok) => ok && refresh())) : null,
        // For what cannot be deleted, or should not be seen: out of every list and search, for everyone.
        item.hidden ? act(t('Show again'), async () => {
          await run(null, () => api.del(`/items/${item.id}/hide`));
          toast(t('“{0}” is shown again', item.title));
          refresh();
        }) : act(t('Hide'), async () => {
          if (!await confirmDialog(t('Hide “{0}”?', item.title), t('It is left out of every list, row and search, on every device, until it is shown again. Its files stay where they are. Settings → Libraries lists what is hidden.'), t('Hide'))) return;
          await run(null, () => api.post(`/items/${item.id}/hide`));
          toast(t('“{0}” is hidden', item.title));
          refresh();
        }),
        // Only where the owner has switched it on in Settings.
        who.can_delete && DELETABLE.includes(item.kind) ? act(t('Delete from disk…'), async () => {
          const went = await deleteFromDisk(item);
          if (went === 'gone') history.back();
          else if (went) refresh();
        }) : null,
        (item.actions || []).map((a) => act(a.label, async () => {
          toast(t`Running “${a.label}”`);
          try {
            const out = await api.post(`/items/${item.id}/actions/${encodeURIComponent(a.plugin)}`);
            toast(out.message || (out.ok ? t('Done') : t('The plugin reported a problem')), out.ok ? '' : 'error');
            if (out.rescan) setTimeout(refresh, 2500);
          } catch (e) { toast(e.message, 'error'); }
        }))),
    };
  });
}

const DELETABLE = ['movie', 'show', 'season', 'episode', 'video', 'photo'];
const WHAT = { film: t('Video'), extra: t('Extra'), music: t('Music'), subtitles: t('Subtitles'), notes: t('Notes'), picture: t('Picture') };

/**
 * Deletes a title's files from the disk, after showing which they are.
 * Resolves to 'gone' when the title is out of the library with them,
 * 'some' when files went but the title stays, and nothing when nothing was
 * deleted.
 */
export async function deleteFromDisk(item) {
  let plan;
  try {
    plan = await api.get(`/items/${item.id}/disk`);
  } catch (e) {
    toast(e.message, 'error');
    return undefined;
  }
  return dialog(t('Delete from disk'), (close) => {
    const n = plan.files.length;
    const go = h('button', { class: 'btn danger solid', type: 'button', disabled: !!plan.cannot, onclick: () => run(go, async () => {
      const r = await api.del(`/items/${item.id}/disk`);
      if (r.kept.length) toast(tn(r.kept.length, '{0} file could not be deleted: {1}', '{0} files could not be deleted: {1}', tServer(r.kept[0].why)), 'error');
      else toast(tn(r.deleted, 'Deleted {0} file, {1}', 'Deleted {0} files, {1}', fmt.bytes(r.bytes)));
      close(r.gone ? 'gone' : r.deleted ? 'some' : undefined);
    }) }, tn(n, 'Delete {0} file', 'Delete {0} files'));
    // The folder a file is in, as far as it differs from the others': the last two folder names.
    const where = (path) => path.split('/').slice(-3, -1).join('/');
    return {
      body: h('div', {},
        h('p', { class: 'lede' }, t`“${item.title}” is deleted from the disk itself, not only taken out of the library. There is no bin to get it back from.`),
        plan.cannot ? h('p', { class: 'note warn' }, plan.cannot) : null,
        n ? h('ul', { class: 'list doomed' }, plan.files.map((f) => h('li', {}, h('div', { class: 'main' },
          h('b', {}, f.path.split('/').pop()), h('span', {}, t`${WHAT[f.what] || f.what}, ${fmt.bytes(f.size)}, in ${where(f.path)}`))))) : null,
        n ? h('p', { class: 'hint' }, t`${fmt.bytes(plan.bytes)} in all. A folder goes with them once it is empty; anything else in it stays where it is.`) : null),
      footer: [h('button', { class: 'btn', type: 'button', onclick: () => close(undefined) }, t('Cancel')), go],
    };
  }, { large: true });
}

export function editDetails(item) {
  return dialog(t('Edit details'), (close) => {
    const v = (x) => (x === null || x === undefined ? '' : String(x));
    const f = {
      title: h('input', { type: 'text', value: v(item.title), required: true }),
      original_title: h('input', { type: 'text', value: v(item.original_title) }),
      year: h('input', { type: 'number', value: v(item.year), min: '1880', max: '2100' }),
      rating: h('input', { type: 'number', value: v(item.rating), min: '0', max: '10', step: '0.1' }),
      content_rating: h('input', { type: 'text', value: v(item.content_rating) }),
      tagline: h('input', { type: 'text', value: v(item.tagline) }),
      overview: h('textarea', {}, v(item.overview)),
      genres: h('input', { type: 'text', value: (item.genres || []).join(', ') }),
      studio: h('input', { type: 'text', value: v(item.studio) }),
      release_date: h('input', { type: 'text', value: v(item.release_date), placeholder: t('YYYY-MM-DD') }),
    };
    // Asks for the adult PIN whatever it is rated: an episode or a season by its show, which is where it is set.
    const marked = h('input', { type: 'checkbox', checked: Boolean(item.pin) });
    const locked = Object.keys(item.locks || {});
    const save = h('button', { class: 'btn primary', type: 'submit' }, t('Save changes'));
    const form = h('form', {
      onsubmit: (e) => {
        e.preventDefault();
        run(save, async () => {
          // Send only what changed, so untouched fields keep following the files on disk.
          const body = {};
          const before = { ...item, genres: (item.genres || []).join(', ') };
          for (const [k, input] of Object.entries(f)) {
            const now = input.value.trim();
            if (now === v(before[k]).trim()) continue;
            if (k === 'genres') body.genres = now.split(',').map((g) => g.trim()).filter(Boolean);
            else if (k === 'year') body.year = now ? Number(now) : null;
            else if (k === 'rating') body.rating = now ? Number(now) : null;
            else body[k] = now;
          }
          if (marked.checked !== Boolean(item.pin)) body.pin = marked.checked;
          if (Object.keys(body).length) {
            // Letting a title play without the PIN (unmarked, or rated down) takes the PIN.
            const saved = await withPinCode((code) => api.put(`/items/${item.id}`, code ? { ...body, pin_code: code } : body));
            if (saved === undefined) return;
            toast(t('Saved changes'));
          }
          close(true);
        });
      },
    },
      field(t('Title'), f.title),
      h('div', { class: 'cols' }, field(t('Original title'), f.original_title), field(t('Year'), f.year)),
      field(t('Tagline'), f.tagline),
      field(t('Overview'), f.overview),
      field(t('Genres'), f.genres, t('Separate with commas')),
      h('div', { class: 'cols' }, field(t('Score (0–10)'), f.rating), field(t('Rated'), f.content_rating)),
      h('div', { class: 'cols' }, field(t('Studio'), f.studio), field(t('Release date'), f.release_date)),
      ['movie', 'show', 'video'].includes(item.kind)
        ? h('label', { class: 'check' }, marked, h('span', {}, t('Ask for the PIN before it plays, whatever it is rated'))) : null,
      locked.length ? h('p', { class: 'note' }, t`Edited or fetched fields (${locked.join(', ')}) are kept as they are when the library is scanned. `,
        h('button', {
          class: 'btn small quiet', type: 'button',
          onclick: (e) => run(e.target, async () => {
            await api.put(`/items/${item.id}`, { unlock: locked });
            toast(t('Details will follow the files again after the next scan'));
            close(true);
          }),
        }, t('Reset to what the files say'))) : null,
      h('button', { type: 'submit', hidden: true }));
    save.addEventListener('click', () => form.requestSubmit());
    return { body: form, footer: [h('button', { class: 'btn', type: 'button', onclick: () => close(false) }, t('Cancel')), save] };
  });
}

const SOURCE = { local: t('Next to the file'), upload: t('Uploaded'), tmdb: t('Fetched'), plugin: t('Plugin') };

export function artwork(item) {
  return dialog(t('Artwork'), (close) => {
    const body = h('div', {});
    async function render() {
      const d = await api.get(`/items/${item.id}`);
      const group = (kind, title, cls) => {
        const list = d.all_images.filter((i) => i.kind === kind);
        const chosen = (list.find((i) => i.selected) || list[0] || {}).id;
        const file = h('input', { type: 'file', accept: 'image/jpeg,image/png,image/webp', hidden: true });
        file.addEventListener('change', () => file.files[0] && run(null, async () => {
          await api.upload(`/items/${item.id}/images/${kind}`, file.files[0]);
          toast(t('Uploaded'));
          render();
        }));
        return h('section', { style: { marginBottom: '1.4rem' } },
          h('div', { class: 'btn-row', style: { justifyContent: 'space-between', marginBottom: '.6rem' } },
            h('h3', { style: { fontWeight: '500', fontSize: '1.0625rem' } }, title),
            h('button', { class: 'btn small', type: 'button', onclick: () => file.click() }, t(UPLOAD[kind])), file),
          list.length ? h('div', { class: `art-pick ${cls || ''}` }, list.map((i) => h('figure', {},
            h('button', {
              class: 'thumb', type: 'button', 'aria-pressed': String(i.id === chosen), 'aria-label': t(USE[kind]),
              onclick: () => run(null, async () => { await api.put(`/images/${i.id}/select`); render(); }),
            }, h('img', { src: sized(i.url, 320), alt: '', loading: 'lazy' })),
            h('figcaption', {}, SOURCE[i.source] || i.source,
              i.source !== 'local' ? h('button', { type: 'button', onclick: () => run(null, async () => { await api.del(`/images/${i.id}`); render(); }) }, t('Remove')) : null))))
            : h('p', { class: 'hint', style: { color: 'var(--ink-3)' } },
              // Only a home video is shown by a frame of itself; a film or an episode without artwork is shown by its name.
              kind === 'backdrop' && item.kind === 'video' ? t('None yet. A frame from the video is used until you add one.') : t('None yet.')));
      };
      body.replaceChildren(group('poster', t('Posters')), group('backdrop', t('Backgrounds'), 'backdrops'), group('logo', t('Logos'), 'backdrops'));
    }
    render().catch((e) => toast(e.message, 'error'));
    return { body, footer: [h('button', { class: 'btn primary', type: 'button', onclick: () => close(true) }, t('Done'))] };
  }, { large: true });
}

export function fetchDetails(item) {
  return dialog(t('Fetch details'), (close) => {
    const list = h('div', { class: 'pick-list' }, h('p', { class: 'hint' }, t('Searching…')));
    const q = h('input', { type: 'search', value: item.title, 'aria-label': t('Title to search for') });
    const year = h('input', { type: 'number', value: item.year || '', placeholder: t('Year'), style: { maxWidth: '7rem' }, 'aria-label': t('Year') });
    // The language comes from the title's name or from Settings; choosing one here holds for this fetch only.
    let language = '';
    let typed = false;
    const languages = h('select', { 'aria-label': t('Language of the details'), onchange: (e) => { language = e.target.value; search(typed); } });
    const languageNote = h('span', {});
    const languageRow = h('p', { class: 'hint fetch-language', hidden: true }, t('Details in'), languages, languageNote);
    async function search(custom) {
      typed = custom;
      list.replaceChildren(h('p', { class: 'hint' }, t('Searching…')));
      try {
        const res = await api.get(`/items/${item.id}/fetch/search${api.query(custom ? { q: q.value, year: year.value, language } : { language })}`);
        languages.replaceChildren(...res.languages.map((l) => h('option', { value: l.tag, selected: l.tag === res.language }, l.name)));
        languageNote.textContent = res.language_auto ? t('going by the name of this title') : '';
        languageRow.hidden = false;
        if (!res.results.length) {
          list.replaceChildren(h('p', { class: 'note' }, t('Nothing matched. Try a different title, or leave the year empty.')));
          return;
        }
        list.replaceChildren(...res.results.map((c) => h('button', {
          class: 'pick', type: 'button',
          onclick: (e) => run(e.currentTarget, async () => {
            list.replaceChildren(h('p', { class: 'hint' }, t`Downloading details and artwork for “${c.title}”…`));
            const out = await api.post(`/items/${item.id}/fetch`, language ? { tmdb_id: c.tmdb_id, language } : { tmdb_id: c.tmdb_id });
            toast(t`Fetched “${out.title}”`);
            close(true);
          }),
        },
          c.poster ? h('img', { src: c.poster, alt: '' }) : h('div', { class: 'ph' }),
          h('div', {}, h('b', {}, c.title), c.year ? h('span', { class: 'y' }, String(c.year)) : null,
            c.exact ? h('div', { class: 'exact' }, t('Matches the id stored with this title')) : null,
            c.original_title && c.original_title !== c.title ? h('div', { class: 'y', style: { marginLeft: 0 } }, c.original_title) : null,
            h('p', {}, c.overview || '')))));
      } catch (e) {
        list.replaceChildren(h('p', { class: 'note warn' }, e.message), /key|offline/i.test(e.message)
          ? h('p', { style: { marginTop: '.8rem' } }, h('a', { class: 'btn', href: '#/settings', onclick: () => close(false) }, t('Open settings'))) : null);
      }
    }
    search(false);
    return {
      body: h('div', {},
        h('p', { class: 'lede', style: { margin: '0 0 1rem' } }, t('This looks the title up on The Movie Database and saves the text, artwork and cast on this server. Nothing is sent unless you search here.')),
        h('form', { class: 'btn-row', style: { marginBottom: '1rem', flexWrap: 'nowrap' }, onsubmit: (e) => { e.preventDefault(); search(true); } },
          q, year, h('button', { class: 'btn', type: 'submit' }, t('Search'))),
        languageRow,
        list),
    };
  }, { large: true });
}

export function addToCollection(item) {
  return dialog(t('Add to a collection'), (close) => {
    const list = h('div', { class: 'pick-list' });
    const name = h('input', { type: 'text', placeholder: t('New collection name'), 'aria-label': t('New collection name') });
    const add = (id, label) => run(null, async () => {
      await api.post(`/collections/${id}/items`, { item_id: item.id });
      toast(t`Added to ${label}`);
      close(true);
    });
    api.get('/collections').then((d) => {
      const mine = new Set((item.collections || []).map((c) => c.id));
      // A studio's or a director's collection is the server's to fill.
      list.replaceChildren(...d.collections.filter((c) => !mine.has(c.id) && !['studio', 'director'].includes(c.kind)).map((c) =>
        h('button', { class: 'btn', type: 'button', style: { justifyContent: 'space-between' }, onclick: () => add(c.id, c.name) },
          c.name, h('span', { style: { color: 'var(--ink-3)', fontWeight: '400' } }, tn(c.count, '{0} title', '{0} titles')))));
    }).catch((e) => toast(e.message, 'error'));
    return {
      body: h('div', {}, list,
        h('form', {
          class: 'btn-row', style: { marginTop: '1rem', flexWrap: 'nowrap' },
          onsubmit: (e) => {
            e.preventDefault();
            if (!name.value.trim()) return;
            run(null, async () => {
              const c = await api.post('/collections', { name: name.value.trim() });
              await add(c.id, name.value.trim());
            });
          },
        }, name, h('button', { class: 'btn primary', type: 'submit' }, t('Create and add')))),
    };
  });
}

/** The search a collection keeps to, and which titles it is over: a field and a choice, for the dialogs below. */
function ruleFields(rule) {
  const q = h('input', { type: 'text', value: rule ? rule.q : '', placeholder: 'genre:animation year:1980s', spellcheck: false });
  const kind = h('select', {},
    h('option', { value: 'movie', selected: !rule || rule.kind === 'movie' }, t('Films')),
    h('option', { value: 'show', selected: rule && rule.kind === 'show' }, t('Shows')),
    h('option', { value: '', selected: rule && !rule.kind }, t('Films and shows')));
  return {
    nodes: [field(t('Keep to a search (optional)'), q, t('What the search box finds for it is in the collection, and stays so as titles come and go: director:"Hayao Miyazaki", genre:animation year:1980s, actor:hanks rating:7+.')),
      field(t('Of'), kind)],
    value: () => ({ q: q.value.trim(), kind: kind.value }),
  };
}

/** A new collection: a name, and a search it keeps to if it is not to be filled by hand. Resolves to its id. */
export function newCollection(start = {}) {
  return dialog(t('New collection'), (close) => {
    const name = h('input', { type: 'text', value: start.name || '', required: true });
    const rule = ruleFields(start.rule);
    const create = h('button', { class: 'btn primary', type: 'button', onclick: () => run(create, async () => {
      if (!name.value.trim()) { name.focus(); return; }
      const r = rule.value();
      const made = await api.post('/collections', { name: name.value.trim(), rule: r.q ? r : undefined });
      toast(t('Created “{0}”', name.value.trim()));
      close(made.id);
    }) }, t('Create'));
    return {
      body: h('div', {}, field(t('Name'), name), ...rule.nodes),
      footer: [h('button', { class: 'btn', type: 'button', onclick: () => close() }, t('Cancel')), create],
    };
  });
}

/** Asks, then deletes a collection; its titles stay. A studio's, director's or actor's is not made again. */
export async function deleteCollection(c) {
  const someone = ['studio', 'director', 'actor'].includes(c.kind);
  if (!await confirmDialog(t('Delete this collection?'), someone ? t('“{0}” is removed and is not made again. The titles in it stay in your library.', c.name)
    : t`“${c.name}” is removed. The titles in it stay in your library.`, t('Delete collection'), true)) return false;
  await run(null, () => api.del(`/collections/${c.id}`));
  toast(t('Deleted “{0}”', c.name));
  return true;
}

export function editCollection(c) {
  return dialog(t('Edit collection'), (close) => {
    const name = h('input', { type: 'text', value: c.name, required: true });
    const overview = h('textarea', {}, c.overview || '');
    // Only one's own collection keeps to a search one can change; a series, a studio and a director keep to theirs.
    const rule = c.kind === 'custom' ? ruleFields(c.rule) : null;
    const save = h('button', { class: 'btn primary', type: 'button', onclick: () => run(save, async () => {
      const body = { name: name.value.trim(), overview: overview.value.trim() };
      if (rule) {
        const r = rule.value();
        if (r.q !== (c.rule ? c.rule.q : '') || (c.rule && r.kind !== (c.rule.kind || ''))) body.rule = r;
      }
      await api.put(`/collections/${c.id}`, body);
      toast(t('Saved changes'));
      close('saved');
    }) }, t('Save changes'));
    return {
      body: h('div', {}, field(t('Name'), name), field(t('Description'), overview), ...(rule ? rule.nodes : [])),
      footer: [
        h('button', { class: 'btn danger left', type: 'button', onclick: async () => {
          if (await deleteCollection(c)) close('deleted');
        } }, t('Delete collection')),
        h('button', { class: 'btn', type: 'button', onclick: () => close() }, t('Cancel')), save],
    };
  });
}

/** What the media a fetch also gets costs in disk, and where a run over the library stops (`keepFreeGb`; 0: nowhere). */
export const mediaCost = (keepFreeGb) => t`A trailer is some tens of megabytes; every extra of one film can be dozens of videos and several gigabytes.${
  keepFreeGb ? t` A run over the library stops when less than ${keepFreeGb} GB is left on the server’s disk.` : ''}`;

/**
 * Trailers, featurettes and theme music for one title. Lists what exists,
 * downloads what is ticked, and shows the downloads as they run.
 */
export function pullExtras(item) {
  return dialog(t('Extras and music'), (close) => {
    const body = h('div', {}, h('p', { class: 'hint' }, t('Looking up what exists for this title…')));
    const fill = (...kids) => body.replaceChildren(h('div', {}, ...kids));
    const pullBtn = h('button', { class: 'btn primary', type: 'button', disabled: true }, t('Pull selected'));
    let timer = 0;
    let open = true;
    const stop = () => { open = false; clearTimeout(timer); };

    // What is running comes first, then what waits, then the most recent results.
    const rank = { running: 0, queued: 1, failed: 2, stopped: 2, done: 3 };
    const recent = (jobs) => jobs.slice().sort((a, b) => rank[a.state] - rank[b.state] || (rank[a.state] < 2 ? a.id - b.id : b.id - a.id)).slice(0, 8);
    const jobRow = (j) => h('li', {}, h('div', { class: 'main' }, h('b', {}, j.name),
      j.state === 'failed' ? h('span', { class: 'bad' }, t`Could not be downloaded: ${j.error}`)
        : h('span', {}, j.state === 'done' ? t('Saved on this server') : j.state === 'running' ? t`Downloading, ${Math.round(j.percent)}%`
          : j.state === 'stopped' ? t('Not downloaded: its run was stopped') : t('Waiting its turn')),
      j.state === 'running' || j.state === 'queued' ? h('span', { class: 'meter' }, h('i', { style: { width: `${j.percent}%` } })) : null));

    async function watch(box) {
      if (!open) return;
      let jobs = [];
      try { jobs = (await api.get(`/pulls${api.query({ item: item.id })}`)).jobs; } catch { /* try again on the next tick */ }
      if (!open) return;
      const busy = jobs.some((j) => j.state === 'queued' || j.state === 'running');
      box.replaceChildren(h('ul', { class: 'list' }, recent(jobs).map(jobRow)));
      if (busy) timer = setTimeout(() => watch(box), 1000);
      else if (jobs.length) load(true);
    }

    async function load(afterRun) {
      let d;
      let fresh;
      try {
        [d, fresh] = await Promise.all([api.get(`/items/${item.id}/pull`), api.get(`/items/${item.id}`)]);
      } catch (e) {
        fill(h('p', { class: 'note warn' }, e.message),
          /details/i.test(e.message) ? h('p', { class: 'hint', style: { marginTop: '.8rem' } }, t('Use “Fetch details from TMDB” on this title first.')) : null);
        return;
      }
      if (!open) return;
      // Pulled files by where they came from, so they can be removed again.
      const fileOf = new Map([...fresh.extras, ...fresh.music].filter((f) => f.origin).map((f) => [f.origin, f.id]));
      const busy = d.jobs.some((j) => j.state === 'queued' || j.state === 'running');
      const boxes = [];
      const choice = (key, origin, label, sub, have, checked) => {
        if (have) {
          const file = fileOf.get(origin);
          return h('li', {}, h('div', { class: 'main' }, h('b', {}, label), h('span', { class: 'good' }, t('Saved on this server'))),
            file && !busy ? h('button', { class: 'btn small', type: 'button', onclick: (e) => run(e.currentTarget, async () => { await api.del(`/files/${file}`); await load(false); }) }, t('Remove')) : null);
        }
        const box = h('input', { type: 'checkbox', checked, disabled: busy, value: key });
        boxes.push(box);
        return h('li', {}, h('label', { class: 'choice' }, box, h('span', { class: 'main' }, h('b', {}, label), h('span', {}, sub))));
      };
      const describe = (v) => [v.kind, v.height ? `${v.height}p` : null, v.language ? v.language.toUpperCase() : null, v.published ? v.published.slice(0, 4) : null, v.official ? null : t('unofficial')]
        .filter(Boolean).join(', ');
      const rows = [];
      if (d.theme) rows.push(choice('theme', d.theme.key, t('Theme music'), t('From ThemerrDB, the open theme-song database'), d.theme.have, true));
      for (const v of d.videos) rows.push(choice(v.key, v.key, v.name, describe(v), v.have, v.suggested));
      const progress = h('div', { style: { marginTop: '1rem' } });
      // One control for the whole list: it ticks everything, and once everything is ticked it clears the list.
      const all = h('button', { class: 'btn small', type: 'button', disabled: busy, onclick: () => {
        const tick = boxes.some((b) => !b.checked);
        boxes.forEach((b) => { b.checked = tick; });
        sync();
      } });
      const count = h('span', { class: 'hint' });
      const sync = () => {
        const picked = boxes.filter((b) => b.checked).length;
        pullBtn.disabled = busy || !d.downloader || !picked;
        all.textContent = boxes.length && picked === boxes.length ? t('Select none') : t('Select all');
        count.textContent = t`${picked} of ${boxes.length} selected`;
      };
      boxes.forEach((b) => b.addEventListener('change', sync));
      pullBtn.onclick = async () => {
        const picked = boxes.filter((b) => b.checked).map((b) => b.value);
        const queued = await run(pullBtn, async () => {
          await api.post(`/items/${item.id}/pull`, { theme: picked.includes('theme'), videos: picked.filter((k) => k !== 'theme') });
          return true;
        });
        if (!queued) return;
        // Nothing more to choose until these are through; the list is rebuilt when they are.
        boxes.forEach((b) => { b.disabled = true; });
        pullBtn.disabled = true;
        all.disabled = true;
        watch(progress);
      };
      fill(
        h('p', { class: 'lede', style: { margin: '0 0 1rem' } },
          t('Trailers and other extras are listed by TMDB and downloaded from YouTube. Theme music is looked up in ThemerrDB on GitHub. What you pull is saved on this server and plays without internet afterwards.')),
        !d.downloader ? h('p', { class: 'note warn', style: { marginBottom: '1rem' } },
          t('The downloader yt-dlp is not installed on the server, so nothing can be pulled yet. The Docker image includes it; elsewhere, install yt-dlp and reopen this window.')) : null,
        d.notes.map((n) => h('p', { class: 'note', style: { marginBottom: '.8rem' } }, n)),
        boxes.length > 1 ? h('div', { class: 'pick-all' }, all, count) : null,
        rows.length ? h('ul', { class: 'list' }, rows)
          : h('p', { class: 'note' }, t('Nothing was found for this title: no trailers or extras at TMDB, and no theme in the database.')),
        progress);
      sync();
      if (d.jobs.length && (busy || afterRun)) {
        progress.replaceChildren(h('ul', { class: 'list' }, recent(d.jobs).map(jobRow)));
        if (busy) watch(progress);
      }
    }
    load(false);
    return {
      body,
      onClose: stop,
      footer: [
        h('span', { class: 'left hint' }, t('Downloads carry on if you close this.')),
        h('button', { class: 'btn', type: 'button', onclick: () => close(true) }, t('Close')),
        pullBtn,
      ],
    };
  }, { large: true });
}
