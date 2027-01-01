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

// Each language's words are a module of their own in lang/, loaded before the first page is drawn: only the one
// in use is fetched. English needs none.

/** Languages the menus can be shown in: the code, and the language's name in itself. */
const NAMES = [
  ['en', 'English'], ['ru', 'Русский'], ['be', 'Беларуская'], ['uk', 'Українська'], ['pl', 'Polski'], ['cs', 'Čeština'],
  ['de', 'Deutsch'], ['fr', 'Français'], ['es', 'Español'], ['it', 'Italiano'], ['pt-BR', 'Português (Brasil)'],
  ['nl', 'Nederlands'], ['sv', 'Svenska'], ['tr', 'Türkçe'], ['id', 'Bahasa Indonesia'], ['vi', 'Tiếng Việt'],
  ['ja', '日本語'], ['ko', '한국어'], ['zh-Hans', '简体中文'], ['zh-Hant', '繁體中文'],
];
const CODES = NAMES.map(([code]) => code);
const STORE = 'ui.language';
// The language chosen for the menus on this device alone (Settings → This device): it goes before the server's.
const OWN = 'ui.language.device';
let lang = 'en';
let dict = null;
let rules = new Intl.PluralRules('en');
// How the language writes a number: 14,400 in English, 14 400 in Russian.
let counted = new Intl.NumberFormat('en');

/** The language there are words for that a browser's language tag means, or null. */
export function matchLanguage(tag) {
  const t = String(tag || '').toLowerCase();
  const exact = CODES.find((c) => c.toLowerCase() === t);
  if (exact) return exact;
  const primary = t.split(/[-_]/)[0];
  if (primary === 'zh') return /hant|-tw|-hk|-mo/.test(t) ? 'zh-Hant' : 'zh-Hans';
  if (primary === 'pt') return 'pt-BR';
  return CODES.find((c) => c.toLowerCase() === primary) || null;
}

/** Which language "automatic" means here: the first of the browser's languages there are words for. */
function browserLanguage() {
  const wanted = navigator.languages && navigator.languages.length ? navigator.languages : [navigator.language || 'en'];
  for (const l of wanted) {
    const code = matchLanguage(l);
    if (code) return code;
  }
  return 'en';
}

function resolve(setting) {
  const code = !setting || setting === 'auto' ? browserLanguage() : setting;
  return CODES.includes(code) ? code : 'en';
}

async function use(code) {
  let words = null;
  if (code !== 'en') {
    try {
      words = (await import(`./lang/${code}.js`)).default;
    } catch {
      code = 'en'; // the words could not be fetched: English rather than no page
    }
  }
  lang = code;
  dict = words;
  rules = new Intl.PluralRules(code);
  counted = new Intl.NumberFormat(code);
  document.documentElement.lang = code;
}

/** This device's own choice for the menus: "auto" (this browser's language) or a language; null where it follows the server. */
export function deviceLanguage() {
  try {
    const own = localStorage.getItem(OWN);
    return own === 'auto' || CODES.includes(own) ? own : null;
  } catch {
    return null;
  }
}

let stored = null;
try { stored = localStorage.getItem(STORE); } catch { /* storage unavailable */ }
await use(resolve(deviceLanguage() || stored));

export const language = () => lang;
/** Languages the menus can be shown in, each by its own name; "auto" first, named by the page. */
export const LANGUAGES = [['auto', null], ...NAMES];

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
  // This device's own choice goes before the server's, which is still kept for when the device follows it again.
  const code = resolve(deviceLanguage() || setting);
  if (code === lang) return false;
  // Without storage the next load would not know the language either: the menus stay as they are.
  if (!same) return false;
  location.reload();
  return true;
}

/**
 * Sets the menus' language for this device alone: "auto", a language, or null to follow the server's setting again.
 * As with the server's, the page is loaded again when the language changes: true when that is about to happen.
 */
export function setDeviceLanguage(value) {
  let kept = false;
  let servers = null;
  try {
    if (value) localStorage.setItem(OWN, value);
    else localStorage.removeItem(OWN);
    kept = (localStorage.getItem(OWN) || null) === (value || null);
    servers = localStorage.getItem(STORE);
  } catch { /* storage unavailable */ }
  if (!kept || resolve(value || servers) === lang) return false;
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

/**
 * A count and its noun: `one` for 1 in English, `many` otherwise; a translation names every form its language has.
 * The count is written as the language writes numbers, its thousands set apart.
 */
export function tn(count, one, many, ...values) {
  const forms = dict && dict[one];
  let said;
  if (forms && typeof forms === 'object') said = forms[rules.select(count)] || forms.many || forms.other;
  else if (typeof forms === 'string') said = forms;
  if (!said) said = count === 1 ? one : many;
  return fill(said, [typeof count === 'number' && Number.isFinite(count) ? counted.format(count) : count, ...values]);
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
