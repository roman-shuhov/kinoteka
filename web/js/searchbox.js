// The search box's helper. A search can ask one field (`director:"Hayao Miyazaki"`); typing `@`, or opening the empty
// box, lists the fields, and once a field is there the names the library has for it come up as they are typed. A
// pick is written into the box as a search term, which can as well be typed by hand.

import { api } from './api.js';
import { h, icon, sized } from './ui.js';
import { t, tn } from './i18n.js';

const ICONS = { director: 'clapper', actor: 'user', genre: 'tag', studio: 'studio', year: 'calendar', collection: 'stack', writer: 'pen', rating: 'star', is: 'unseen' };
const label = (key) => ({
  director: t('Director'), actor: t('Actor'), genre: t('Genre'), studio: t('Studio'), year: t('Year'), collection: t('Collection'),
  writer: t('Writer'), rating: t('Rating'), is: t('Watched or not'),
}[key] || key);
const STATES = { unwatched: () => t('Not watched yet'), started: () => t('Begun'), watched: () => t('Watched') };

/**
 * What is being typed at the caret: a field after `@` (`{field: true, partial}`), or a value after `field:`
 * (`{name, partial}`); `from` is where the piece begins. `null` for anything else.
 */
export function pieceAt(text, caret) {
  const before = text.slice(0, caret);
  let m = before.match(/(^|\s)@([^\s:"]*)$/);
  if (m) return { field: true, partial: m[2], from: caret - m[2].length - 1 };
  m = before.match(/(^|\s)@?([^\s:"@]+):("?)([^"]*)$/);
  // Unquoted, a value ends at a space; in quotes it goes on to the closing one.
  if (m && (m[3] === '"' || !/\s/.test(m[4]))) return { name: m[2], partial: m[4], from: caret - m[0].length + m[1].length };
  return null;
}

/**
 * Gives `input` the list under it. `kind()` says which titles the names are for (`movie`, `show`); `changed()` runs
 * after a pick was written into the box.
 */
export function searchAssist(input, { kind, changed }) {
  const list = h('div', { class: 'search-pop', id: 'search-pop', role: 'listbox', hidden: true, 'aria-label': t('Suggestions') });
  input.after(list);
  input.setAttribute('aria-controls', 'search-pop');
  input.setAttribute('aria-autocomplete', 'list');
  input.setAttribute('aria-expanded', 'false');
  let fields = null;
  let options = [];
  let active = -1;
  let asked = 0;
  let timer = 0;

  const close = () => {
    list.hidden = true;
    options = [];
    active = -1;
    input.setAttribute('aria-expanded', 'false');
    input.removeAttribute('aria-activedescendant');
  };
  const mark = () => {
    [...list.querySelectorAll('[role="option"]')].forEach((el, n) => el.setAttribute('aria-selected', String(n === active)));
    if (active >= 0) {
      input.setAttribute('aria-activedescendant', `search-opt-${active}`);
      list.querySelector(`#search-opt-${active}`)?.scrollIntoView({ block: 'nearest' });
    } else {
      input.removeAttribute('aria-activedescendant');
    }
  };
  const show = (heading, rows) => {
    options = rows;
    active = rows.length ? 0 : -1;
    list.replaceChildren(heading ? h('div', { class: 'pop-head' }, heading) : '', ...rows.map((o, n) => h('div', {
      class: 'pop-row', role: 'option', id: `search-opt-${n}`, 'aria-selected': 'false',
      // Picked before the box loses focus, so the list does not close under the pointer.
      onpointerdown: (e) => { e.preventDefault(); pick(n); },
    }, o.image ? h('img', { class: 'face', src: sized(o.image, 160), alt: '', loading: 'lazy' }) : h('span', { class: 'glyph' }, icon(o.icon)),
    h('span', { class: 'what' }, o.label), o.sub ? h('span', { class: 'n' }, o.sub) : null)));
    if (!rows.length && !heading) { close(); return; }
    list.hidden = false;
    input.setAttribute('aria-expanded', 'true');
    mark();
  };
  /** Writes text in place of what was typed from `from` to the caret. */
  const write = (from, text) => {
    const caret = input.selectionStart ?? input.value.length;
    input.value = input.value.slice(0, from) + text + input.value.slice(caret);
    const at = from + text.length;
    input.setSelectionRange(at, at);
    changed();
    update();
  };
  const pick = (n) => {
    const o = options[n];
    if (o) o.apply();
  };

  async function update() {
    const caret = input.selectionStart ?? input.value.length;
    const piece = pieceAt(input.value, caret);
    const empty = !input.value.trim();
    if (!piece && !empty) { close(); return; }
    if (!fields) {
      try { fields = (await api.get('/search/suggest')).fields || []; } catch { fields = []; }
    }
    if (empty || piece.field) {
      const typed = empty ? '' : piece.partial.toLowerCase();
      const from = empty ? caret : piece.from;
      const rows = fields.filter((f) => !typed || f.startsWith(typed) || label(f).toLowerCase().startsWith(typed))
        .map((f) => ({ label: label(f), icon: ICONS[f] || 'search', sub: `${f}:`, apply: () => write(from, `${f}:`) }));
      show(empty ? t('Search by') : null, rows);
      return;
    }
    // Names, decades and the like for the field, as far as they are typed.
    clearTimeout(timer);
    const mine = ++asked;
    timer = setTimeout(async () => {
      let res;
      try {
        res = await api.get(`/search/suggest${api.query({ field: piece.name, q: piece.partial, kind: kind() })}`);
      } catch {
        if (mine === asked) close();
        return;
      }
      if (mine !== asked) return;
      const key = res.field;
      show(null, res.values.map((v) => ({
        label: key === 'is' ? (STATES[v.value] || (() => v.value))() : v.value,
        sub: tn(v.count, '{0} title', '{0} titles'),
        icon: ICONS[key] || 'search',
        image: v.image,
        apply: () => write(piece.from, `${v.term} `),
      })));
    }, 120);
  }

  input.addEventListener('input', update);
  input.addEventListener('focus', update);
  input.addEventListener('click', update);
  input.addEventListener('blur', () => setTimeout(close, 120));
  // Another page: whatever was offered was for the one before.
  window.addEventListener('hashchange', close);
  input.addEventListener('keydown', (e) => {
    if (list.hidden) return;
    if (e.key === 'ArrowDown' || e.key === 'ArrowUp') {
      e.preventDefault();
      if (options.length) active = (active + (e.key === 'ArrowDown' ? 1 : -1) + options.length) % options.length;
      mark();
    } else if (e.key === 'Enter' && active >= 0 && options[active]) {
      e.preventDefault();
      pick(active);
    } else if (e.key === 'Escape') {
      e.preventDefault();
      close();
    }
  });
  return { close };
}
