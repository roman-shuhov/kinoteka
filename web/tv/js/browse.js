/* The first page: films, shows or collections as tiles under one bar, as the phone and Roku apps have them. */
(function () {
  'use strict';
  var KT = window.KT, h = KT.h, t = KT.t, F = KT.focus;

  var SORTS = [
    { key: 'added', label: 'Newest here first', order: 'desc' },
    { key: 'title', label: 'By title', order: 'asc' },
    { key: 'year', label: 'By year', order: 'desc' },
    { key: 'rating', label: 'By rating', order: 'desc' }
  ];
  var KINDS = ['series', 'studio', 'director', 'actor', 'custom'];
  var KIND_NAMES = { series: 'Series of films', studio: 'Studios', director: 'Directors', actor: 'Actors', custom: 'Yours' };
  var PAGE = 120;

  KT.browsePage = function () {
    var p = KT.page('browse');
    // Everything under the bar is one place to the remote: coming down from the bar lands where it was left,
    // or on its first tile, not on whichever tile happens to hang under the tab.
    p.inner.classList.add('fg');
    var mode = KT.store.get('mode', 'movies');
    var sorts = KT.store.get('sorts', {});
    var folded = KT.store.get('folded', {});
    var generation = 0;
    var loaded = 0, total = 0, loading = false;
    var resume = [];
    var grid = null;

    // ── The bar ───────────────────────────────────────────────────────────
    var tabs = {};
    function tab(id, label) {
      var el = h('div', { 'class': 'tab f', role: 'tab' }, t(label));
      el._act = function () { show(id); };
      tabs[id] = el;
      return el;
    }
    var goOn = KT.button('', function () { pickResume(); }, 'tool off');
    var sortBtn = KT.button('', function () { pickSort(); }, 'tool');
    var lucky = KT.button(t('I’m lucky'), function () { feelLucky(); }, 'tool');
    var bar = h('div', { 'class': 'bar fg' },
      h('div', { 'class': 'brand' }, h('i', { 'class': 'logo' }), h('b', {}, 'Kinoteka')),
      h('div', { 'class': 'tabs' }, tab('movies', 'Movies'), tab('shows', 'Shows'), tab('collections', 'Collections')),
      h('div', { 'class': 'tools' },
        goOn,
        KT.button(t('Search'), function () { KT.nav.open(KT.searchPage()); }, 'tool'),
        sortBtn, lucky,
        KT.button(t('Settings'), function () { KT.nav.open(KT.settingsPage()); }, 'tool')));
    p.el.insertBefore(bar, p.view);

    function sortOf() {
      var s = sorts[mode] || {};
      var def = KT.find(SORTS, function (o) { return o.key === s.key; }) || SORTS[0];
      return { key: def.key, order: s.order || def.order, label: def.label };
    }

    function paintBar() {
      for (var id in tabs) if (tabs.hasOwnProperty(id)) KT.toggle(tabs[id], 'now', id === mode);
      var titles = mode !== 'collections';
      KT.toggle(sortBtn, 'off', !titles);
      KT.toggle(lucky, 'off', !titles);
      sortBtn.textContent = t(sortOf().label);
      KT.toggle(goOn, 'off', resume.length === 0);
      goOn.textContent = t('Continue') + ' · ' + resume.length;
      fitBar();
    }

    /** Keeps the bar inside the screen: when its words are too long for it, the gaps close up, and if that is
     *  not enough the name beside the mark goes. */
    function fitBar() {
      var last = bar.lastChild.lastChild;
      var edge = bar.clientWidth - parseFloat(window.getComputedStyle(bar).paddingRight || '0');
      var over = function () { return !!last && last.offsetLeft + last.offsetWidth > edge + 1; };
      bar.classList.remove('tight');
      bar.classList.remove('tighter');
      if (!over()) return;
      bar.classList.add('tight');
      if (over()) bar.classList.add('tighter');
    }

    // ── Films and shows ───────────────────────────────────────────────────
    function listPath(offset) {
      var s = sortOf();
      var path = 'items?kind=' + (mode === 'shows' ? 'show' : 'movie') + '&sort=' + s.key + '&order=' + s.order + '&limit=' + PAGE + '&offset=' + offset;
      if (mode === 'movies') path += '&group=series';
      return path;
    }

    function openItem(it, grouped) {
      if (grouped && it.series) KT.nav.open(KT.collectionPage(it.series.id));
      else KT.nav.open(KT.detailPage(it.id));
    }

    function addTiles(answer) {
      KT.each(answer.items, function (it) {
        var el = KT.tile(it, function () { openItem(it, answer.grouped); }, answer.grouped);
        var at = loaded++;
        if (at === 0) el.classList.add('lead');
        el._enter = function () { if (at >= loaded - 14) more(); };
        grid.appendChild(el);
      });
      total = answer.total;
    }

    function more() {
      if (loading || loaded >= total || mode === 'collections') return;
      loading = true;
      var mine = generation;
      KT.api('GET', listPath(loaded)).then(function (answer) {
        loading = false;
        if (mine === generation) addTiles(answer);
      }, function () { loading = false; });
    }

    function showTitles(keepFocus) {
      var mine = ++generation;
      loaded = 0;
      total = 0;
      loading = true;
      KT.busy(true);
      KT.api('GET', listPath(0)).then(function (answer) {
        KT.busy(false);
        loading = false;
        if (mine !== generation) return;
        grid = h('div', { 'class': 'grid' });
        F.slide(p.inner, 0, 0);
        if (!answer.items.length) {
          KT.put(p.inner, h('p', { 'class': 'empty' }, mode === 'shows'
            ? t('No shows yet. Add a library of shows in the web client, on a computer or a phone.')
            : t('No films yet. Add a library of films in the web client, on a computer or a phone.')));
        } else {
          KT.put(p.inner, grid);
          addTiles(answer);
        }
        if (!keepFocus) F.set(tabs[mode]);
      }, failed(mine));
    }

    // ── Collections ───────────────────────────────────────────────────────
    function showCollections(keepFocus) {
      var mine = ++generation;
      KT.busy(true);
      KT.api('GET', 'collections').then(function (answer) {
        KT.busy(false);
        if (mine !== generation) return;
        F.slide(p.inner, 0, 0);
        var list = answer.collections || [];
        if (!list.length) {
          KT.put(p.inner, h('p', { 'class': 'empty' }, t('No collections yet. A series of films becomes one once the server has two of its films.')));
          if (!keepFocus) F.set(tabs[mode]);
          return;
        }
        KT.clear(p.inner);
        KT.each(KINDS, function (kind) {
          var mineOf = KT.filter(list, function (c) { return c.kind === kind; });
          if (!mineOf.length) return;
          var tiles = h('div', { 'class': 'grid' }, KT.map(mineOf, function (c) {
            return KT.collectionTile(c, function () { KT.nav.open(KT.collectionPage(c.id)); });
          }));
          var head = h('div', { 'class': 'fold f' + (p.inner.firstChild ? '' : ' lead') }, h('i', {}), h('b', {}, t(KIND_NAMES[kind])), h('span', {}, String(mineOf.length)));
          var part = h('div', { 'class': 'group' + (folded[kind] ? ' folded' : '') }, head, tiles);
          head._act = function () {
            folded[kind] = !folded[kind];
            KT.store.set('folded', folded);
            KT.toggle(part, 'folded', folded[kind]);
            F.reveal(head);
          };
          p.inner.appendChild(part);
        });
        if (!keepFocus) F.set(tabs[mode]);
      }, failed(mine));
    }

    function failed(mine) {
      return function (err) {
        KT.busy(false);
        loading = false;
        if (mine !== generation) return;
        KT.put(p.inner, h('p', { 'class': 'empty' }, err.message));
      };
    }

    function show(next, keepFocus) {
      mode = next;
      KT.store.set('mode', mode);
      paintBar();
      if (mode === 'collections') showCollections(keepFocus); else showTitles(keepFocus);
    }

    // ── The bar's tools ───────────────────────────────────────────────────
    function pickSort() {
      var now = sortOf();
      KT.pick(t('Order'), KT.map(SORTS, function (s) {
        var on = s.key === now.key;
        return { label: t(s.label), note: on ? t('Press again to turn it round') : '', value: s.key, on: on };
      })).then(function (key) {
        if (key === undefined) return;
        var def = KT.find(SORTS, function (s) { return s.key === key; });
        var order = key === now.key ? (now.order === 'asc' ? 'desc' : 'asc') : def.order;
        sorts[mode] = { key: key, order: order };
        KT.store.set('sorts', sorts);
        show(mode, true);
      });
    }

    function loadResume() {
      KT.api('GET', 'home').then(function (home) {
        // The last three titles someone sat down to: twenty minutes in, or more.
        resume = KT.filter(home.resume || [], function (it) {
          return it.state && it.state.position >= 1200 && !it.state.played;
        }).slice(0, 3);
        paintBar();
      }, function () { /* the tiles say what is wrong */ });
    }

    function pickResume() {
      KT.pick(t('Continue'), KT.map(resume, function (it) {
        var name = it.kind === 'episode' && it.root_title ? it.root_title + ' · ' + it.title : it.title;
        return { label: name, note: KT.clock(it.state.position) + ' / ' + KT.clock(it.state.duration || it.duration), value: it };
      })).then(function (it) {
        if (it) KT.play(it.id, { resume: true });
      });
    }

    function feelLucky() {
      var kind = mode === 'shows' ? 'episode' : 'movie';
      KT.busy(true);
      KT.api('GET', 'items?kind=' + kind + '&sort=random&limit=1&unplayed=true').then(function (a) {
        return a.items.length ? a : KT.api('GET', 'items?kind=' + kind + '&sort=random&limit=1');
      }).then(function (a) {
        KT.busy(false);
        if (a.items.length) KT.play(a.items[0].id, { resume: false });
        else KT.say(t('Nothing to play yet.'));
      }, function (err) {
        KT.busy(false);
        KT.say(err.message);
      });
    }

    return {
      el: p.el,
      start: function () {
        paintBar();
        show(mode);
        loadResume();
        // Once more when the app's own letters have arrived: they are wider than the television's.
        setTimeout(fitBar, 1500);
      },
      again: function () {
        loadResume();
      },
      onBack: function () {
        // Back climbs to the bar first; from the bar it asks about leaving.
        if (F.current && !bar.contains(F.current)) {
          F.slide(p.inner, 0, 0);
          // The page is at its top again, so the next way down starts from its first tile.
          p.inner._last = null;
          F.set(tabs[mode]);
          return true;
        }
        return false;
      }
    };
  };
})();
