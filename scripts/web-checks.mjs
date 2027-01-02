#!/usr/bin/env node
// Checks the web client's rules that need no page: what a film starts with on a device (web/js/starts.js), and
// which of the bar's tabs a device shows and opens on (web/js/tabs.js).
//
//     node scripts/web-checks.mjs
//
// The modules keep their choices in the browser's storage; a stand-in for it is put in place before they are loaded.

const kept = new Map();
globalThis.localStorage = {
  getItem: (k) => (kept.has(k) ? kept.get(k) : null),
  setItem: (k, v) => { kept.set(k, String(v)); },
  removeItem: (k) => { kept.delete(k); },
};

const { startPrefs, wanted, short, startAudio, startSubtitle, startQuality, fitVersion, sameSubtitle, OFFERED, SAME } =
  await import(new URL('../web/js/starts.js', import.meta.url));
const { tabPrefs, shownTabs, hidingTab, openingTab, tabAddress, tabOfLibrary, namesNoPage, HOME, LAST } =
  await import(new URL('../web/js/tabs.js', import.meta.url));

let checks = 0;
const failures = [];
function check(name, got, want) {
  checks += 1;
  const same = JSON.stringify(got) === JSON.stringify(want);
  console.log(`${same ? '  ok    ' : '  FAIL  '}${name}${same ? '' : `  got ${JSON.stringify(got)}, wanted ${JSON.stringify(want)}`}`);
  if (!same) failures.push(name);
}

console.log('Languages');
check('three letters, of either old set, are two', [short('rus'), short('ger'), short('deu'), short('fre'), short('chi'), short('zho')], ['ru', 'de', 'de', 'fr', 'zh', 'zh']);
check('a region or a script is left off', [short('pt-BR'), short('zh-Hans'), short('EN')], ['pt', 'zh', 'en']);
check('old names are the new ones', [short('iw'), short('in'), short('nb')], ['he', 'id', 'no']);
check('a file that does not say, says nothing', [short('und'), short(''), short(null), short(undefined), short('mul'), short('zxx')], [null, null, null, null, null, null]);
check('a name not known here still matches itself', short('Tlh'), 'tlh');
check('forty languages are offered, each once, each as itself', [OFFERED.length, new Set(OFFERED).size, OFFERED.every((c) => short(c) === c)], [40, 40, true]);

console.log('What is kept');
check('untouched: the film\u2019s own sound, no subtitles, the film as it is, the next episode by itself',
  [startPrefs.sound, startPrefs.subtitles, startPrefs.subtitleLanguage, startPrefs.quality, startPrefs.next], ['', 'off', SAME, 'auto', true]);
check('which asks for nothing', wanted('ru'), { sound: null, rule: 'off', subtitles: 'ru' });
startPrefs.sound = SAME;
startPrefs.subtitles = 'foreign';
startPrefs.quality = '720';
startPrefs.next = false;
check('what is chosen is kept', [startPrefs.sound, startPrefs.subtitles, startPrefs.quality, startPrefs.next], [SAME, 'foreign', '720', false]);
check('\u201cthe menus\u2019 language\u201d is filled in, a script left off', wanted('zh-Hant'), { sound: 'zh', rule: 'foreign', subtitles: 'zh' });
startPrefs.sound = 'de';
startPrefs.subtitleLanguage = 'fr';
check('a language chosen by name stands whatever the menus are in', wanted('ru'), { sound: 'de', rule: 'foreign', subtitles: 'fr' });
startPrefs.sound = '';
startPrefs.subtitles = 'off';
startPrefs.subtitleLanguage = SAME;
startPrefs.quality = 'auto';
startPrefs.next = true;
check('set back to the start, nothing is left in storage', kept.size, 0);
kept.set('start-subtitles', 'sometimes');
kept.set('start-quality', '4320');
check('something else in storage is the start', [startPrefs.subtitles, startPrefs.quality], ['off', 'auto']);
kept.clear();

console.log('The sound');
const two = [{ ord: 0, language: 'en', default: true }, { ord: 1, language: 'ru', default: false }];
check('no language asked for: the file\u2019s own', startAudio(two, null), null);
check('the language where the film has it', startAudio(two, 'ru'), 1);
check('already the film\u2019s own: left to the server', startAudio(two, 'en'), null);
check('a language the film lacks: the film\u2019s own', startAudio(two, 'de'), null);
check('one track: nothing to choose', startAudio([two[1]], 'en'), null);
check('three letters in the file', startAudio([{ ord: 0, language: 'eng', default: true }, { ord: 3, language: 'rus' }], 'ru'), 3);
check('no track marked: the first is the film\u2019s own', startAudio([{ ord: 0, language: 'ru' }, { ord: 1, language: 'en' }], 'ru'), null);
check('no tracks at all', startAudio(undefined, 'ru'), null);

console.log('Subtitles');
const texts = [
  { id: 'e2', language: 'en', forced: true },
  { id: 'e3', language: 'en', forced: false },
  { id: 's0', language: 'ru', forced: false },
  { id: 's1', language: 'ru', forced: true },
  { id: 'e4', language: 'ru', forced: false, default: true },
  { id: 'e5', language: 'de', forced: false, supported: false },
];
const id = (s) => (s ? s.id : null);
check('off: none', id(startSubtitle(texts, 'off', 'ru', 'en')), null);
check('forced: the forced ones in the viewer\u2019s language', id(startSubtitle(texts, 'forced', 'ru', 'en')), 's1');
check('forced: any forced ones where there are none in it', id(startSubtitle(texts, 'forced', 'de', 'en')), 'e2');
check('forced: none where the film has none', id(startSubtitle(texts.filter((s) => !s.forced), 'forced', 'ru', 'en')), null);
check('always: everything said, in the viewer\u2019s language, the one the file prefers first', id(startSubtitle(texts, 'always', 'ru', 'ru')), 'e4');
check('always: the forced ones where the film has no others in it', id(startSubtitle(texts, 'always', 'fr', 'en')), 'e2');
check('always: never ones this player cannot show', id(startSubtitle(texts, 'always', 'de', 'en')), 'e2');
check('foreign sound: as always', id(startSubtitle(texts, 'foreign', 'ru', 'en')), 'e4');
check('the viewer\u2019s own sound: only the forced ones', id(startSubtitle(texts, 'foreign', 'ru', 'ru')), 's1');
check('a sound that does not say its language counts as the viewer\u2019s own', id(startSubtitle(texts, 'foreign', 'ru', null)), 's1');
check('a rule not known: none', id(startSubtitle(texts, 'sometimes', 'ru', 'en')), null);
check('no subtitles at all', id(startSubtitle(undefined, 'always', 'ru', 'en')), null);

console.log('The picture');
const film = (height, qualities) => ({ video: { height }, qualities });
check('automatic: as it is', startQuality(film(2160, [2160, 1080, 720, 480]), 'auto'), 'auto');
check('a film no larger than asked: as it is', [startQuality(film(720, [720, 480]), '720'), startQuality(film(480, [480]), '1080')], ['auto', 'auto']);
check('a larger film: the largest the server offers that is no larger', startQuality(film(2160, [2160, 1080, 720, 480]), '1080'), '1080');
check('none that small: the smallest it offers', startQuality(film(1080, [1080, 720]), '480'), '720');
check('a server that converts nothing: as it is', startQuality(film(2160, []), '720'), 'auto');
check('a file of which nothing is known: as it is', [startQuality({}, '720'), startQuality(null, '720')], ['auto', 'auto']);
const versions = [film(2160), film(1080), film(480)];
check('of a film kept in several sizes, the largest that fits', [fitVersion(versions, '1080'), fitVersion(versions, '720'), fitVersion(versions, 'auto')], [versions[1], versions[2], versions[0]]);
check('none fits: the largest, made smaller by the server', fitVersion([film(2160), film(1080)], '480'), film(2160));
check('no version plays untouched: none here', fitVersion([], '720'), null);

console.log('Into the next episode');
check('switched off by hand: off', id(sameSubtitle(texts, null)), null);
check('the same language, forced or not as chosen', [id(sameSubtitle(texts, { language: 'rus', forced: false })), id(sameSubtitle(texts, { language: 'ru', forced: true }))], ['s0', 's1']);
check('the language without that kind: the other kind', id(sameSubtitle(texts.filter((s) => s.id !== 's1'), { language: 'ru', forced: true })), 's0');
check('a language the next file lacks: none', id(sameSubtitle(texts, { language: 'fr', forced: false })), null);

console.log('The tabs of a device');
// A server with films, a library of shows besides, television, a provider's library: the bar's keys in its order.
const there = [HOME, 'library/2', 'live', 'online', 'collections', 'calendar'];
check('untouched: nothing hidden, the first tab opens, nothing in storage', [tabPrefs.hidden, tabPrefs.first, tabPrefs.last, kept.size], [[], '', '', 0]);
check('so every tab shows', shownTabs(there, tabPrefs.hidden), there);
check('a hidden tab is left out, the rest in their order', shownTabs(there, ['live', 'calendar']), [HOME, 'library/2', 'online', 'collections']);
check('hiding them all hides none', shownTabs(there, [...there]), there);
check('a key the server does not have now hides nothing', shownTabs(there, ['library/9']), there);
check('switched off: kept as hidden', hidingTab('live', true, there, []), ['live']);
check('switched on again: no longer', hidingTab('live', false, there, ['live', 'calendar']), ['calendar']);
const allButOne = there.filter((key) => key !== 'collections');
check('the last one in sight stays', hidingTab('collections', true, there, allButOne), allButOne);
check('and another can still go once one is back', hidingTab('collections', true, there, hidingTab('live', false, there, allButOne)).includes('collections'), true);
check('a tab the server lacks now stays as it was set', [hidingTab('calendar', true, there, ['library/9']), hidingTab('calendar', false, there, ['library/9', 'calendar'])],
  [['library/9', 'calendar'], ['library/9']]);
check('what storage had hidden wholesale comes back whole, less the one switched off', hidingTab('live', true, there, [...there]), ['live']);
check('switching the same tab off twice keeps it once', hidingTab('live', true, there, ['live']), ['live']);
const sight = shownTabs(there, ['live', 'calendar']);
check('opens on the first tab until another is chosen', openingTab(sight, '', 'online'), HOME);
check('on the one chosen', openingTab(sight, 'collections', 'online'), 'collections');
check('on the first where the one chosen is hidden, or gone from the server', [openingTab(sight, 'calendar', ''), openingTab(sight, 'library/9', '')], [HOME, HOME]);
check('where it was left, when asked to', openingTab(sight, LAST, 'online'), 'online');
check('on the first where it was left on a tab hidden since, or on none yet', [openingTab(sight, LAST, 'live'), openingTab(sight, LAST, '')], [HOME, HOME]);
check('the first shown, where the start page itself is hidden', openingTab(shownTabs(there, [HOME]), '', ''), 'library/2');
check('no tabs known: the start page', openingTab([], 'collections', 'live'), HOME);
check('a tab’s address', [tabAddress(HOME), tabAddress('library/2'), tabAddress('live'), tabAddress('calendar')], ['#/', '#/library/2', '#/live', '#/calendar']);
// A title's page lights the tab of its library: the start page, where that shows the one library of its kind.
check('a title of a library with a tab of its own lights that tab', [tabOfLibrary(2, 1), tabOfLibrary(2, null), tabOfLibrary('2', undefined)], ['library/2', 'library/2', 'library/2']);
check('a title of the one library the start page shows lights the start page', [tabOfLibrary(1, 1), tabOfLibrary('1', 1), tabOfLibrary(1, '1')], [HOME, HOME, HOME]);
check('and its tab is one the bar has', there.includes(tabOfLibrary(1, 1)) && there.includes(tabOfLibrary(2, 1)), true);
check('an address that names no page, and ones that do', ['', '#', '#/', '#/?q=alien', '#/collections', '#/item/5'].map(namesNoPage), [true, true, true, false, false, false]);
tabPrefs.hidden = ['live', 'library/2'];
tabPrefs.first = 'collections';
tabPrefs.last = 'online';
check('what is chosen is kept', [tabPrefs.hidden, tabPrefs.first, tabPrefs.last, kept.get('tabs-hidden')], [['live', 'library/2'], 'collections', 'online', 'live,library/2']);
tabPrefs.hidden = [];
tabPrefs.first = '';
tabPrefs.last = '';
check('set back to the start, nothing is left in storage', kept.size, 0);

console.log(`${checks - failures.length} of ${checks} checks passed`);
process.exit(failures.length ? 1 : 0);
