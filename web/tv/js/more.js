/* Search (of the library, and of the provider's library where the first page shows that one), and what there is to
 * set on a television. */
(function () {
  'use strict';
  var KT = window.KT, h = KT.h, t = KT.t, F = KT.focus;

  // ── Search ──────────────────────────────────────────────────────────────
  /** `o.online`: the provider's library is searched (by name, as it searches), not the server's own. */
  KT.searchPage = function (o) {
    var online = !!(o && o.online);
    var p = KT.page('search');
    var field = h('input', { 'class': 'field f first', type: 'text', placeholder: online ? t('A film or a series…') : t('Title, year, actor, director…'),
      autocomplete: 'off', autocapitalize: 'off', spellcheck: 'false' });
    var note = h('p', { 'class': 'note' }, t('Type with the remote. Down goes to what was found.'));
    var grid = h('div', { 'class': 'grid fg' });
    var asked = 0;
    p.el.insertBefore(h('div', { 'class': 'bar' }, h('div', { 'class': 'brand' }, h('i', { 'class': 'logo' }), h('b', {}, online ? t('Search Online') : t('Search'))), field), p.view);
    KT.put(p.inner, note, grid);

    var look = KT.later(function () {
      var q = field.value.trim();
      var mine = ++asked;
      if (q.length < 2) {
        KT.clear(grid);
        note.textContent = t('Type with the remote. Down goes to what was found.');
        return;
      }
      var ask = online ? 'portal/search?q=' + encodeURIComponent(q) : 'items?kind=movie,show&limit=60&q=' + encodeURIComponent(q);
      KT.api('GET', ask).then(function (answer) {
        if (mine !== asked) return;
        var found = answer.items || [];
        F.slide(p.inner, 0, 0);
        KT.put(grid, KT.map(found, function (it, i) {
          var tile = online ? KT.portalTile(it, function () { KT.openPortal(it); })
            : KT.tile(it, function () { KT.nav.open(KT.detailPage(it.id)); }, false);
          if (i === 0) tile.classList.add('lead');
          return tile;
        }));
        // The provider says what it found, not how many more there are.
        note.textContent = found.length
          ? KT.count(online ? found.length : answer.total, ['title', 'titles'], ['название', 'названия', 'названий'])
          : t('Nothing found for “{0}”.', q);
      }, function (err) {
        if (mine === asked) note.textContent = err.message;
      });
    }, 450);
    field.addEventListener('input', look);
    // OK on the field (the keyboard's "done") goes down to what was found.
    field._act = function () { F.move('down'); };

    return {
      el: p.el,
      start: function () { F.set(field); }
    };
  };

  // ── Settings ────────────────────────────────────────────────────────────
  /** Which of the first page's tabs this television shows, and which one it opens on. */
  KT.tabsPage = function () {
    var p = KT.page('settings tabset');
    var sets = h('div', { 'class': 'sets fg' });
    function cap(text) { return text.charAt(0).toUpperCase() + text.slice(1); }
    function row(label, value, act) {
      var shown = h('b', {}, value());
      var el = h('div', { 'class': 'set f', role: 'button' }, h('span', {}, label), shown);
      el._paint = function () { shown.textContent = value(); };
      el._act = function () { act(el._paint); };
      sets.appendChild(el);
      return el;
    }
    var there = KT.tabs.there();
    function sight() { return KT.tabs.shown(there, KT.prefs.hiddenTabs()); }
    var switches = [];
    KT.each(there, function (id) {
      switches.push(row(t(KT.tabs.names[id]), function () { return cap(sight().indexOf(id) >= 0 ? t('on') : t('off')); }, function () {
        var kept = KT.tabs.hiding(id, sight().indexOf(id) >= 0, there, KT.prefs.hiddenTabs());
        KT.store.set('tabs.hidden', kept.length ? kept : null);
        // The last one in sight stays on, and a tab that was hidden with the others comes back with them.
        KT.each(switches, function (s) { s._paint(); });
        opens._paint();
      }));
    });
    function choices() {
      return [{ label: t('Where it was left'), value: 'last' }, { label: t('The first tab'), value: 'first' }].concat(
        KT.map(sight(), function (id) { return { label: t(KT.tabs.names[id]), value: id }; }));
    }
    function opening() {
      var now = KT.prefs.opens();
      var one = KT.find(choices(), function (o) { return o.value === now; });
      // A tab chosen and hidden since: the page opens on the first, and the line says so.
      return one ? one.label : t('The first tab');
    }
    var opens = row(t('Opens on'), opening, function (paint) {
      var now = KT.prefs.opens();
      KT.pick(t('Opens on'), KT.map(choices(), function (o) { return { label: o.label, value: o.value, on: o.value === now }; })).then(function (choice) {
        if (choice === undefined) return;
        KT.store.set('tabs.first', choice === 'last' ? null : choice);
        paint();
      });
    });
    KT.put(p.inner,
      h('h1', {}, t('Tabs')),
      sets,
      h('p', { 'class': 'note' }, t('Tabs switched off are hidden on this television only.')));
    return { el: p.el, start: function () { F.first(); } };
  };

  KT.settingsPage = function () {
    var p = KT.page('settings');
    function line(label, value) {
      return h('div', { 'class': 'line' }, h('span', {}, label), h('b', {}, value || '—'));
    }
    var me = KT.me || {};

    // What this television is set to: each a line with what is chosen; OK opens the choices, or turns a switch.
    var sets = h('div', { 'class': 'sets fg' });
    function setting(label, value, act, kind) {
      var shown = h('b', {}, value());
      var row = h('div', { 'class': 'set f' + (kind ? ' ' + kind : ''), role: 'button' }, h('span', {}, label), shown);
      row._act = function () { act(function () { shown.textContent = value(); }); };
      sets.appendChild(row);
      return row;
    }
    function choose(title, list, now, keep) {
      return function (repaint) {
        KT.pick(title, KT.map(list(), function (o) { return { label: o.label, value: o.value, on: o.value === now() }; })).then(function (choice) {
          if (choice === undefined || choice === now()) return;
          keep(choice);
          repaint();
        });
      };
    }
    function toggle(key, now, then) {
      return function (repaint) {
        KT.store.set(key, now() ? null : true);
        if (then) then();
        repaint();
      };
    }
    // A switch says the words the player's buttons say ("Subtitles: off"), with a capital. Russian's "Off" in the
    // list of subtitles is the word for many, which a theme or an episode is not.
    function cap(text) { return text.charAt(0).toUpperCase() + text.slice(1); }
    function onOff(now) { return function () { return cap(now() ? t('on') : t('off')); }; }
    function languages(first) {
      return function () {
        return first.concat(KT.map(KT.languages.choices(), function (l) { return { label: l.name, value: l.code }; }));
      };
    }
    function named(list, value) {
      var one = KT.find(list, function (o) { return o.value === value; });
      return one ? one.label : value;
    }

    var LANGS = [{ label: t('The television’s'), value: 'auto' }, { label: 'English', value: 'en' }, { label: 'Русский', value: 'ru' }];
    var langNow = function () { return KT.prefs.lang() || 'auto'; };
    setting(t('Language'), function () { return named(LANGS, langNow()); }, choose(t('Language'), function () { return LANGS; }, langNow, function (choice) {
      KT.store.set('lang', choice === 'auto' ? null : choice);
      // The pages are drawn again, in the language chosen.
      window.location.reload();
    }), 'first');

    var SOUND = [{ label: t('As last chosen while watching'), value: 'last' }, { label: t('The film’s own'), value: 'own' },
      { label: t('Same as these pages'), value: 'app' }];
    var soundList = languages(SOUND);
    setting(t('Sound'), function () { return named(soundList(), KT.prefs.sound()); }, choose(t('Sound'), soundList, KT.prefs.sound, function (choice) {
      KT.store.set('sound.pref', choice === 'last' ? null : choice);
    }));

    var RULES = [{ label: t('As last chosen while watching'), value: 'last' }, { label: t('Off'), value: 'off' },
      { label: t('Only forced ones'), value: 'forced' }, { label: t('When the sound is in another language'), value: 'foreign' },
      { label: t('Always'), value: 'always' }];
    var subsLang = null;
    function ruled() { return KT.prefs.subs() !== 'last' && KT.prefs.subs() !== 'off'; }
    setting(t('Subtitles'), function () { return named(RULES, KT.prefs.subs()); }, choose(t('Subtitles'), function () { return RULES; }, KT.prefs.subs, function (choice) {
      KT.store.set('subs.pref', choice === 'last' ? null : choice);
      // Their language is asked for only by the rules that have one.
      KT.toggle(subsLang, 'off', !ruled());
    }));
    var subsList = languages([{ label: t('Same as these pages'), value: 'app' }]);
    subsLang = setting(t('Subtitle language'), function () { return named(subsList(), KT.prefs.subsLang()); },
      choose(t('Subtitle language'), subsList, KT.prefs.subsLang, function (choice) {
        KT.store.set('subs.lang', choice === 'app' ? null : choice);
      }));
    KT.toggle(subsLang, 'off', !ruled());

    var QUALITY = KT.map(KT.prefs.qualities, function (q) { return { label: q === 'auto' ? t('Automatic') : q + 'p', value: q }; });
    setting(t('Quality'), function () { return named(QUALITY, KT.prefs.quality()); }, choose(t('Quality'), function () { return QUALITY; }, KT.prefs.quality, function (choice) {
      KT.store.set('quality', choice === 'auto' ? null : choice);
    }));

    setting(t('Theme music'), onOff(KT.prefs.theme), toggle('theme', KT.prefs.theme, function () { KT.music.stop(); }));
    setting(t('Next episode by itself'), onOff(KT.prefs.next), toggle('next', KT.prefs.next));

    // Which tabs the first page has here, and where it opens: a page of their own.
    var paintTabs = null;
    setting(t('Tabs'), function () {
      var there = KT.tabs.there(), shown = KT.tabs.shown(there, KT.prefs.hiddenTabs());
      return shown.length === there.length ? t('All') : t('{0} of {1}', shown.length, there.length);
    }, function (repaint) {
      paintTabs = repaint;
      KT.nav.open(KT.tabsPage());
    });

    var buttons = h('div', { 'class': 'answers fg' });
    buttons.appendChild(KT.button(t('Pair this television again'), function () {
      KT.ask(t('Pair this television again?'), [t('No'), t('Pair again')],
        t('The server will list it as a new device. The old entry can be removed in the web client, under Settings.')).then(function (yes) {
        if (yes !== 1) return;
        KT.store.set('token', null);
        KT.token = null;
        KT.boot();
      });
    }));
    if (KT.platform.inShell || KT.base) {
      buttons.appendChild(KT.button(t('Choose another server'), function () { KT.leaveServer(); }));
    }
    KT.put(p.inner,
      h('h1', {}, t('Settings')),
      sets,
      h('p', { 'class': 'note' }, t('What a film starts with; the player still lets you choose while it plays. A theme plays quietly when a title’s page opens.')),
      h('div', { 'class': 'lines' },
        line(t('Home server'), me.name),
        line(t('Its address'), KT.base || window.location.host),
        line(t('This television is listed as'), KT.store.get('device', null)),
        line(t('Server version'), KT.serverVersion)),
      h('p', { 'class': 'note' }, t('Films are added, fetched and tidied in the web client, on a computer or a phone. The television only watches.')),
      buttons);
    return { el: p.el, start: function () { F.first(); }, again: function () { if (paintTabs) paintTabs(); } };
  };
})();
