#!/usr/bin/env node
// Checks the web client's rules that need no page: what a film starts with on a device (web/js/starts.js).
//
//     node scripts/web-checks.mjs
//
// The module keeps its choices in the browser's storage; a stand-in for it is put in place before it is loaded.

const kept = new Map();
globalThis.localStorage = {
  getItem: (k) => (kept.has(k) ? kept.get(k) : null),
  setItem: (k, v) => { kept.set(k, String(v)); },
  removeItem: (k) => { kept.delete(k); },
};

const { startPrefs, wanted, short, startAudio, startSubtitle, startQuality, fitVersion, sameSubtitle, OFFERED, SAME } =
  await import(new URL('../web/js/starts.js', import.meta.url));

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

console.log(`${checks - failures.length} of ${checks} checks passed`);
process.exit(failures.length ? 1 : 0);
