// The words of the interface, in the language chosen for the menus: English as written in the code, or a
// translation of it. The titles of films come from the server in their own language, chosen apart from this.
//
//   t('Saved changes')                    a text
//   t('Fetched “{0}”', title)             with something put in
//   t`Playing on ${name}`                 the same, written as a template
//   tn(n, '{0} title', '{0} titles')      a number and its noun: Russian has three forms, English two
//
// A translation is looked up by the English text, `{0}`, `{1}`… standing for what is put in. Text with no
// translation stays English. The language is known before any page is drawn: the one this browser was last
// told, else the browser's own; when the server's setting says otherwise, the page is loaded again once.

import ru from './lang/ru.js';

const DICTS = { ru };
const STORE = 'ui.language';
let lang = 'en';
let dict = null;
let rules = new Intl.PluralRules('en');

/** Which language "automatic" means here: the first of the browser's languages there are words for. */
function browserLanguage() {
  const wanted = (navigator.languages && navigator.languages.length ? navigator.languages : [navigator.language || 'en'])
    .map((l) => String(l).slice(0, 2).toLowerCase());
  return wanted.find((l) => l === 'en' || DICTS[l]) || 'en';
}

function resolve(setting) {
  const code = !setting || setting === 'auto' ? browserLanguage() : setting;
  return DICTS[code] ? code : 'en';
}

function use(code) {
  lang = code;
  dict = DICTS[code] || null;
  rules = new Intl.PluralRules(code);
  document.documentElement.lang = code;
}

let stored = null;
try { stored = localStorage.getItem(STORE); } catch { /* storage unavailable */ }
use(resolve(stored));

export const language = () => lang;
/** Languages the menus can be shown in, each by its own name. */
export const LANGUAGES = [['auto', null], ['en', 'English'], ['ru', 'Русский']];

/**
 * Follows the server's setting. Words already on the page stay in the language they were made in, so when
 * the language changes the page is loaded again: true when that is about to happen.
 */
export function followSetting(setting) {
  let same = false;
  try {
    localStorage.setItem(STORE, setting || 'auto');
    same = localStorage.getItem(STORE) === (setting || 'auto');
  } catch { /* storage unavailable */ }
  const code = resolve(setting);
  if (code === lang) return false;
  // Without storage the next load would not know the language either: the menus stay as they are.
  if (!same) return false;
  location.reload();
  return true;
}

const fill = (text, values) => text.replace(/\{(\d+)\}/g, (m, i) => (values[i] !== undefined && values[i] !== null ? String(values[i]) : m));

/** A text in the language of the menus. */
export function t(first, ...values) {
  let key = first;
  if (Array.isArray(first) && first.raw) {
    // Written as a template: t`Playing on ${name}`.
    key = first.reduce((all, part, i) => `${all}{${i - 1}}${part}`);
  }
  const said = dict && typeof dict[key] === 'string' ? dict[key] : key;
  return values.length ? fill(said, values) : said;
}

/**
 * A word that English says the same way for two things and another language does not: looked up by a name of its
 * own, and said in English as given. `tAs('library: Recorded', name)`.
 */
export function tAs(key, english) {
  return dict && typeof dict[key] === 'string' ? dict[key] : english;
}

/** A count and its noun: `one` for 1 in English, `many` otherwise; a translation names every form its language has. */
export function tn(count, one, many, ...values) {
  const forms = dict && dict[one];
  let said;
  if (forms && typeof forms === 'object') said = forms[rules.select(count)] || forms.many || forms.other;
  else if (typeof forms === 'string') said = forms;
  if (!said) said = count === 1 ? one : many;
  return fill(said, [count, ...values]);
}

/**
 * A message the server sent, in the language of the menus where there are words for it. The server writes in
 * English; its common messages are translated here, with what varies in them kept as it is.
 */
export function tServer(message) {
  if (!dict || !message) return message;
  const text = String(message);
  if (typeof dict[text] === 'string') return dict[text];
  const trimmed = text.replace(/\.$/, '');
  if (typeof dict[trimmed] === 'string') return dict[trimmed] + (trimmed !== text ? '.' : '');
  for (const [pattern, said] of patterns()) {
    const m = pattern.exec(text);
    // What varies in a message can be a message of its own: "Could not play on {0}: {1}."
    if (m) return fill(said, m.slice(1).map((part) => tServer(part)));
  }
  return text;
}

let compiled = null;
function patterns() {
  if (compiled) return compiled;
  compiled = [];
  for (const [key, said] of Object.entries((dict && dict.$server) || {})) {
    const body = key.replace(/[.*+?^${}()|[\]\\]/g, '\\$&').replace(/\\\{\d+\\\}/g, '(.+?)');
    compiled.push([new RegExp(`^${body}$`, 's'), said]);
  }
  return compiled;
}
