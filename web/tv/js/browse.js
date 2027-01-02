/* The first page: films, shows, collections, live television or the provider's library as tiles under one bar, as
 * the phone and Roku apps have them. */
(function () {
  'use strict';
  var KT = window.KT, h = KT.h, t = KT.t, F = KT.focus;

  var SORTS = [
    { key: 'added', label: 'Newest here first', order: 'desc' },
    { key: 'title', label: 'By title', order: 'asc' },
    { key: 'year', label: 'By year', order: 'desc' },
    { key: 'rating', label: 'By rating', order: 'desc' }
  ];
  // 'shows' is no kind of collection: the TV shows stand among the collections as a group of their own.
  var KINDS = ['series', 'shows', 'studio', 'director', 'actor', 'custom'];
  var KIND_NAMES = { series: 'Series of films', shows: 'Shows', studio: 'Studios', director: 'Directors', actor: 'Actors', custom: 'Yours' };
  var PAGE = 120;

  KT.browsePage = function () {
    var p = KT.page('browse');
    // Everything under the bar is one place to the remote: coming down from the bar lands where it was left,
    // or on its first tile, not on whichever tile happens to hang under the tab.
    p.inner.classList.add('fg');
    // The tabs in sight: those the server has, less the ones hidden on this television (Settings, Tabs).
    function inSight() { return KT.tabs.shown(KT.tabs.there(), KT.prefs.hiddenTabs()); }
    // The page opens on the tab it was left on, unless Settings say the first one or name another.
    var mode = KT.tabs.opening(inSight(), KT.prefs.opens(), KT.store.get('mode', 'movies'));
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
    var groupBtn = KT.button('', function () { pickGroup(); }, 'tool off');
    // Search looks through the library; with the provider's library on the screen, through that (where it searches).
    var onlineSearches = KT.store.get('onlineSearches', false);
    function searchesOnline() { return mode === 'online' && onlineSearches; }
    var searchBtn = KT.button(t('Search'), function () { KT.nav.open(KT.searchPage({ online: searchesOnline() })); }, 'tool');
    var bar = h('div', { 'class': 'bar fg' },
      h('div', { 'class': 'brand' }, h('i', { 'class': 'logo' }), h('b', {}, 'Kinoteka')),
      h('div', { 'class': 'tabs' }, tab('movies', 'Movies'), tab('shows', 'Shows'), tab('collections', 'Collections'),
        tab('calendar', 'Calendar'), tab('live', 'Live TV'), tab('online', 'Online')),
      h('div', { 'class': 'tools' },
        goOn,
        searchBtn,
        sortBtn, lucky, groupBtn,
        KT.button(t('Settings'), function () { KT.nav.open(KT.settingsPage()); }, 'tool')));
    p.el.insertBefore(bar, p.view);

    function sortOf() {
      var s = sorts[mode] || {};
      var def = KT.find(SORTS, function (o) { return o.key === s.key; }) || SORTS[0];
      return { key: def.key, order: s.order || def.order, label: def.label };
    }

    // The Shows tab is there once the library has a show, and not before; Live TV once the server has channels, and
    // Online once it has a provider's library. What was so last time stands until the server says.
    var anyShows = KT.store.get('shows', false);
    var anyLive = KT.store.get('live', false), anyOnline = KT.store.get('online', false);
    var liveGroup = KT.store.get('liveGroup', null), liveGroups = [];

    function paintBar() {
      var sight = inSight();
      for (var id in tabs) {
        if (tabs.hasOwnProperty(id)) {
          KT.toggle(tabs[id], 'now', id === mode);
          KT.toggle(tabs[id], 'off', sight.indexOf(id) < 0);
        }
      }
      var titles = mode === 'movies' || mode === 'shows';
      KT.toggle(sortBtn, 'off', !titles);
      KT.toggle(lucky, 'off', !titles);
      KT.toggle(groupBtn, 'off', mode !== 'live' || liveGroups.length < 2);
      groupBtn.textContent = liveGroup === null ? t('All channels') : (liveGroup || t('Other channels'));
      searchBtn.textContent = searchesOnline() ? t('Search Online') : t('Search');
      sortBtn.textContent = t(sortOf().label);
      KT.toggle(goOn, 'off', resume.length === 0);
      goOn.textContent = t('Continue') + ' · ' + resume.length;
      fitBar();
    }

    /** Keeps the bar inside the screen: when its words are too long for it, the gaps close up; if that is not
     *  enough the name beside the mark goes; and if that is not either (long words, and every tab a server can
     *  have), the words are set a size smaller. */
    function fitBar() {
      var last = bar.lastChild.lastChild;
      var edge = bar.clientWidth - parseFloat(window.getComputedStyle(bar).paddingRight || '0');
      var over = function () { return !!last && last.offsetLeft + last.offsetWidth > edge + 1; };
      bar.classList.remove('tight');
      bar.classList.remove('tighter');
      bar.classList.remove('tightest');
      if (!over()) return;
      bar.classList.add('tight');
      if (!over()) return;
      bar.classList.add('tighter');
      if (over()) bar.classList.add('tightest');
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
      // A show is a collection too, of its episodes. Without the shows the collections are still worth showing.
      var shows = [];
      KT.api('GET', 'items?kind=show&sort=title&order=asc&limit=500').then(function (answer) {
        shows = answer.items || [];
      }, function () { /* the collections come without them */ }).then(function () {
        return KT.api('GET', 'collections');
      }).then(function (answer) {
        KT.busy(false);
        if (mine !== generation) return;
        F.slide(p.inner, 0, 0);
        var list = answer.collections || [];
        if (!list.length && !shows.length) {
          KT.put(p.inner, h('p', { 'class': 'empty' }, t('No collections yet. A series of films becomes one once the server has two of its films.')));
          if (!keepFocus) F.set(tabs[mode]);
          return;
        }
        KT.clear(p.inner);
        KT.each(KINDS, function (kind) {
          var mineOf = kind === 'shows' ? shows : KT.filter(list, function (c) { return c.kind === kind; });
          if (!mineOf.length) return;
          var tiles = h('div', { 'class': 'grid' }, KT.map(mineOf, function (c) {
            if (kind === 'shows') return KT.tile(c, function () { KT.nav.open(KT.detailPage(c.id)); });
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

    // ── Live television ───────────────────────────────────────────────────
    var channels = [];
    function channelsPath(offset) {
      var path = 'live/channels?limit=' + PAGE + '&offset=' + offset;
      if (liveGroup === '') path += '&ungrouped=1';
      else if (liveGroup !== null) path += '&group=' + encodeURIComponent(liveGroup);
      return path;
    }
    function addChannels(answer) {
      KT.each(answer.channels || [], function (ch) {
        var at = channels.length;
        channels.push(ch);
        var el = KT.channelTile(ch, function () { KT.watchChannel(channels, at); });
        if (at === 0) el.classList.add('lead');
        el._enter = function () { if (at >= channels.length - 14) moreChannels(); };
        grid.appendChild(el);
      });
      total = answer.total || channels.length;
    }
    function moreChannels() {
      if (loading || channels.length >= total || mode !== 'live') return;
      loading = true;
      var mine = generation;
      KT.api('GET', channelsPath(channels.length)).then(function (answer) {
        loading = false;
        if (mine === generation) addChannels(answer);
      }, function () { loading = false; });
    }
    function showLive(keepFocus) {
      var mine = ++generation;
      channels = [];
      total = 0;
      loading = true;
      KT.busy(true);
      KT.api('GET', channelsPath(0)).then(function (answer) {
        KT.busy(false);
        loading = false;
        if (mine !== generation) return;
        grid = h('div', { 'class': 'grid' });
        F.slide(p.inner, 0, 0);
        if (!(answer.channels || []).length) {
          KT.put(p.inner, h('p', { 'class': 'empty' }, t('No channels here yet.')));
        } else {
          KT.put(p.inner, grid);
          addChannels(answer);
        }
        if (!keepFocus) F.set(tabs[mode]);
      }, failed(mine));
    }
    function pickGroup() {
      KT.pick(t('Channels'), [{ label: t('All channels'), value: 'all', on: liveGroup === null }].concat(KT.map(liveGroups, function (g) {
        var key = g.name === null ? '' : g.name;
        return { label: g.name === null ? t('Other channels') : g.name, note: String(g.count), value: key, on: key === liveGroup };
      }))).then(function (choice) {
        if (choice === undefined) return;
        liveGroup = choice === 'all' ? null : choice;
        KT.store.set('liveGroup', liveGroup);
        show('live', true);
      });
    }

    // ── The provider's library ────────────────────────────────────────────
    function showOnline(keepFocus) {
      var mine = ++generation;
      KT.busy(true);
      var going = [];
      KT.api('GET', 'portal/continue').then(function (a) { going = a.items || []; }, function () { /* the sections come without it */ }).then(function () {
        return KT.api('GET', 'portal/root');
      }).then(function (root) {
        KT.busy(false);
        // Whether the provider's library searches: the bar's Search then looks through it while this tab shows.
        onlineSearches = root.search !== false;
        KT.store.set('onlineSearches', onlineSearches);
        if (mine !== generation) return;
        paintBar();
        F.slide(p.inner, 0, 0);
        KT.clear(p.inner);
        if (going.length) {
          var tiles = KT.map(going, function (it) {
            return KT.wide({ title: it.series_title || it.title, image: it.picture || it.poster, sub: it.series_title ? it.title : (it.year || ''),
              state: it.position && it.duration ? { position: it.position, duration: it.duration * 60 } : null }, function () {
              KT.watchPortal(it, it.watched ? 0 : (it.position || 0), null, function () { if (mode === 'online') showOnline(true); });
            });
          });
          // The row's last tile tidies it: a title nobody means to finish is taken out (a remote has no corner to hover).
          var tidy = h('div', { 'class': 'wide tidy f', role: 'button' }, h('div', { 'class': 'art' }, h('div', { 'class': 'blank' }, t('Remove from this row…'))));
          tidy._act = function () {
            takeOut(KT.map(going, function (it) {
              return { label: it.series_title || it.title, note: it.series_title ? it.title : '', value: 'portal/item/' + it.id + '/aside' };
            }), function () { if (mode === 'online') showOnline(false); });
          };
          tiles.push(tidy);
          p.inner.appendChild(KT.row(t('Continue'), tiles));
        }
        var sections = KT.map(root.sections || [], function (sec) {
          return KT.portalTile({ id: sec.id, kind: 'section', title: sec.title }, function () { KT.nav.open(KT.portalListPage(sec.id, sec.title)); });
        });
        if (sections.length) {
          sections[0].classList.add('lead');
          p.inner.appendChild(h('div', { 'class': 'part' }, h('h2', {}, root.title || t('Online')), h('div', { 'class': 'grid' }, sections)));
        }
        KT.each(root.filters || [], function (f) {
          var choices = KT.map(f.choices || [], function (c) {
            return KT.portalTile({ id: c.id, kind: 'section', title: c.title }, function () { KT.nav.open(KT.portalListPage(c.id, f.title + ': ' + c.title)); });
          });
          if (choices.length) p.inner.appendChild(h('div', { 'class': 'part' }, h('h2', {}, f.title), h('div', { 'class': 'grid' }, choices)));
        });
        if (!p.inner.firstChild) KT.put(p.inner, h('p', { 'class': 'empty' }, t('Nothing here.')));
        if (!keepFocus) F.set(tabs[mode]);
      }, failed(mine));
    }

    // ── The release calendar (calendar.js) ────────────────────────────────
    function showCalendarTab(keepFocus) {
      var mine = ++generation;
      F.slide(p.inner, 0, 0);
      KT.showCalendar(p.inner, function () { return mine === generation && mode === 'calendar'; });
      if (!keepFocus) F.set(tabs[mode]);
    }

    /** Asks whether the server has live television or a provider's library by now, to show their tabs. */
    function lookForMore() {
      KT.api('GET', 'live').then(function (live) {
        anyLive = (live.channels || 0) > 0 && live.watchable !== false;
        liveGroups = KT.filter(live.groups || [], function (g) { return g.count > 0; });
        KT.store.set('live', anyLive);
        if (!anyLive && mode === 'live') show(inSight()[0]); else paintBar();
      }, function () { /* no television here */ });
      KT.api('GET', 'portal').then(function (portal) {
        anyOnline = !!portal.set && portal.watchable !== false;
        KT.store.set('online', anyOnline);
        if (!anyOnline && mode === 'online') show(inSight()[0]); else paintBar();
      }, function () { /* no provider's library here */ });
    }

    function show(next, keepFocus) {
      mode = next;
      KT.store.set('mode', mode);
      paintBar();
      if (mode === 'collections') showCollections(keepFocus);
      else if (mode === 'calendar') showCalendarTab(keepFocus);
      else if (mode === 'live') showLive(keepFocus);
      else if (mode === 'online') showOnline(keepFocus);
      else showTitles(keepFocus);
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

    /** Asks whether the library has a show by now. What was so last time stands until the answer comes. */
    function lookForShows() {
      KT.api('GET', 'items?kind=show&limit=1').then(function (answer) {
        var any = (answer.total || 0) > 0;
        if (any === anyShows) return;
        anyShows = any;
        KT.store.set('shows', any);
        // The tab that was open is gone with the last show: the films take its place.
        if (!any && mode === 'shows') show(inSight()[0]); else paintBar();
      }, function () { /* the tiles say what is wrong */ });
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

    function resumeName(it) { return it.kind === 'episode' && it.root_title ? it.root_title + ' · ' + it.title : it.title; }

    function pickResume() {
      var tidy = {};
      KT.pick(t('Continue'), KT.map(resume, function (it) {
        return { label: resumeName(it), note: KT.clock(it.state.position) + ' / ' + KT.clock(it.state.duration || it.duration), value: it };
      }).concat([{ label: t('Remove from this list…'), value: tidy }])).then(function (it) {
        if (it === tidy) {
          takeOut(KT.map(resume, function (r) { return { label: resumeName(r), value: 'items/' + r.id + '/aside' }; }), loadResume);
        } else if (it) KT.play(it.id, { resume: true });
      });
    }

    /** A title nobody means to finish is taken out of "Continue": which one is asked, the server is told, and `then`
     *  draws what is left. Its place in the film stays, and watching it again brings it back. */
    function takeOut(options, then) {
      KT.pick(t('Remove which one?'), options).then(function (path) {
        if (!path) return;
        KT.busy(true);
        KT.api('POST', path).then(function () {
          KT.busy(false);
          KT.say(t('Removed. Watching it again brings it back.'));
          then();
        }, function (err) {
          KT.busy(false);
          KT.say(err.message);
        });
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
        lookForShows();
        lookForMore();
        // Once more when the app's own letters have arrived: they are wider than the television's.
        setTimeout(fitBar, 1500);
      },
      again: function () {
        // Settings may have hidden the tab that was open: the first one in sight takes its place.
        if (inSight().indexOf(mode) < 0) show(inSight()[0], true); else paintBar();
        loadResume();
        lookForShows();
        lookForMore();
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
