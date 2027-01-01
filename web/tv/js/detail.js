/* A title's own page (a film, a show with its seasons, an episode), a collection's, and a person's. */
(function () {
  'use strict';
  var KT = window.KT, h = KT.h, t = KT.t, F = KT.focus;

  function metaLine(d) {
    var parts = [];
    if (d.year) parts.push(String(d.year));
    if (d.kind !== 'show' && d.duration) parts.push(KT.runtime(d.duration));
    if (d.rating) parts.push('★ ' + (Math.round(d.rating * 10) / 10).toFixed(1));
    if (d.content_rating) parts.push(d.content_rating);
    if (d.genres && d.genres.length) parts.push(d.genres.slice(0, 3).join(', '));
    return parts.join('  ·  ');
  }

  /** On a pinned film's page, before anything else: that only its trailers and extras are here, and when the film
   *  itself comes out. On a pinned show's, the same of the show and the day it starts. */
  function wantedNote(d) {
    if (!d.wanted) return null;
    var day = KT.day(d.release_date), coming = KT.ahead(d.release_date);
    var itself = d.kind === 'show'
      ? (day ? (coming ? t('The show itself starts {0}, and is not in your library.', day) : t('The show itself started {0}, and is not in your library.', day))
        : t('The show itself is not in your library.'))
      : (day ? (coming ? t('The film itself comes out {0}, and is not in your library.', day) : t('The film itself came out {0}, and is not in your library.', day))
        : t('The film itself is not in your library.'));
    return h('div', { 'class': 'wanted-note' }, h('b', {}, t('Only its trailers and extras are here')), h('span', {}, itself));
  }

  function backdrop(p, src) {
    if (!src) return;
    var img = h('img', { src: KT.url(src, 1280), alt: '' });
    img.onerror = function () { if (img.parentNode) img.parentNode.removeChild(img); };
    p.el.insertBefore(h('div', { 'class': 'backdrop' }, img), p.view);
  }

  function episodeName(e) {
    return (e.index !== null && e.index !== undefined ? e.index + '. ' : '') + e.title;
  }
  function episodeTag(e) {
    return (e.season !== null && e.season !== undefined ? t('S{0}', e.season) + ' ' : '') + (e.index !== null && e.index !== undefined ? t('E{0}', e.index) : '');
  }

  /** Which episode to go on with: one begun and not finished, else the first not watched, else the first. */
  function nextEpisode(episodes) {
    var begun = KT.find(episodes, function (e) { return e.state && e.state.position > 30 && !e.state.played; });
    if (begun) return begun;
    var proper = KT.filter(episodes, function (e) { return e.season !== 0; });
    return KT.find(proper, function (e) { return !(e.state && e.state.played); }) || proper[0] || episodes[0] || null;
  }

  /** Whether a page is the one in front still: what it asked for may come when the remote has moved on. */
  function onTop(p) {
    var top = KT.nav.stack[KT.nav.stack.length - 1];
    return !!top && top.el === p.el;
  }

  // ── A title ─────────────────────────────────────────────────────────────
  KT.detailPage = function (id, options) {
    options = options || {};
    var p = KT.page('detail');
    var d = null, episodes = [], seasons = [], season = null, version = null, looks = 0;
    var actions = h('div', { 'class': 'actions fg' });
    var below = h('div', { 'class': 'below' });
    var drawn = false;

    function load(first) {
      if (first) KT.busy(true);
      return KT.api('GET', 'items/' + id).then(function (detail) {
        d = detail;
        if (d.kind === 'season' && d.root_id) {
          // A season is a place on its show's page.
          KT.busy(false);
          var show = KT.detailPage(d.root_id, { season: d.id });
          KT.nav.back();
          KT.nav.open(show);
          return null;
        }
        if (d.kind !== 'show') return d;
        return Promise.all([
          KT.api('GET', 'items?parent=' + id + '&sort=index&order=asc&limit=200'),
          KT.api('GET', 'items?root=' + id + '&kind=episode&limit=500')
        ]).then(function (both) {
          seasons = both[0].items;
          episodes = both[1].items.sort(function (a, b) { return (a.season - b.season) || (a.index - b.index); });
          return d;
        });
      }).then(function (detail) {
        if (!detail) return;
        if (first) KT.busy(false);
        draw();
        // Its theme, softly, where Settings ask for one: when the page opens, not each time it is come back to.
        if (first && onTop(p)) KT.music.quietly(KT.themeOf(d));
      }, function (err) {
        if (first) KT.busy(false);
        KT.put(p.inner, h('p', { 'class': 'empty' }, err.message));
      });
    }

    function playable() { return d.kind === 'movie' || d.kind === 'episode' || d.kind === 'video'; }
    function mains() { return KT.filter(d.files || [], function (f) { return f.role === 'main'; }); }

    function paintActions() {
      var keep = F.current && actions.contains(F.current) ? F.current._id : null;
      KT.clear(actions);
      // 'main' is the one thing to do here, whether it says Play or Resume: back from a film, the remote is still on it.
      function add(idOf, label, act, kind) {
        var b = KT.button(label, act, kind);
        b._id = idOf;
        actions.appendChild(b);
        return b;
      }
      if (d.wanted) {
        // A pinned film has nothing to play but its trailers and extras: its first trailer is what the page offers.
        var trailer = KT.find(d.extras || [], function (f) { return f.extra_type === 'trailer'; }) || (d.extras || [])[0];
        if (trailer) {
          add('main', t('Trailer'), function () {
            KT.play(d.id, { file: trailer.id, extra: true, title: (trailer.label || trailer.extra_label || t('Trailer')) + ' · ' + d.title });
          }, 'primary first');
        } else {
          actions.appendChild(h('p', { 'class': 'note' }, t('Its trailers and extras are on their way.')));
          // They come in a minute or two: the page looks again now and then, while it is open.
          if (looks < 20) {
            looks += 1;
            setTimeout(function () { if (p.el.parentNode && d && d.wanted) load(false); }, 6000);
          }
        }
      } else if (playable()) {
        var st = d.state;
        // The version chosen, or the one this television takes best.
        var auto = KT.autoVersion(mains());
        var file = version || auto;
        if (!file) {
          actions.appendChild(h('p', { 'class': 'note' }, t('This title has no file to play.')));
        } else if (st && st.position > 30 && !st.played) {
          add('main', t('Resume {0}', KT.clock(st.position)), function () { KT.play(d.id, { resume: true, file: file.id }); }, 'primary first');
          add('start', t('From the start'), function () { KT.play(d.id, { resume: false, file: file.id }); });
        } else {
          add('main', t('Play'), function () { KT.play(d.id, { resume: false, file: file.id }); }, 'primary first');
        }
        if (mains().length > 1) {
          var named = function (f) { return (f && (f.label || (f.video ? f.video.height + 'p' : f.container))) || ''; };
          add('version', t('Version: {0}', named(file)), function () {
            KT.pick(t('Version'), [{ label: t('Automatic ({0})', named(auto)), note: '', value: 'auto', on: !version }].concat(KT.map(mains(), function (f) {
              return { label: named(f), note: f.video ? f.video.codec.toUpperCase() : '', value: f, on: f === version };
            }))).then(function (f) {
              if (f) { version = f === 'auto' ? null : f; paintActions(); }
            });
          });
        }
      } else if (d.kind === 'show') {
        var next = nextEpisode(episodes);
        if (next) {
          var begun = next.state && next.state.position > 30 && !next.state.played;
          add('main', (begun ? t('Resume') : t('Play')) + ' ' + episodeTag(next) + (begun ? ' · ' + KT.clock(next.state.position) : ''),
            function () { KT.play(next.id, { resume: begun }); }, 'primary first');
        }
      }
      var watched = d.kind === 'show' ? d.unplayed === 0 && d.children > 0 : !!(d.state && d.state.played);
      if (!d.wanted) {
        add('seen', watched ? t('Watched ✓') : t('Mark as watched'), function () {
          KT.api(watched ? 'DELETE' : 'POST', 'items/' + d.id + '/played').then(function () { load(false); }, function (err) { KT.say(err.message); });
        });
      }
      if (d.kind === 'episode' && d.root_id) {
        add('show', d.root_title || t('The show'), function () { KT.nav.open(KT.detailPage(d.root_id, { season: d.parent_id })); });
      }
      KT.each((d.collections || []).slice(0, 3), function (c) {
        add('c' + c.id, c.name, function () { KT.nav.open(KT.collectionPage(c.id)); });
      });
      if (keep) {
        var same = KT.find(actions.children, function (b) { return b._id === keep; });
        if (same) F.set(same, { still: true });
      }
    }

    function paintSeason() {
      var list = KT.filter(episodes, function (e) { return e.parent_id === season.id; });
      var goOn = nextEpisode(list);
      var grid = h('div', { 'class': 'grid wides fg' }, KT.map(list, function (e) {
        var tile = KT.wide({
          image: e.images && e.images.thumb, title: episodeName(e),
          sub: KT.runtime(e.duration), state: e.state, seen: e.state && e.state.played
        }, function () {
          var begun = e.state && e.state.position > 30 && !e.state.played;
          KT.play(e.id, { resume: begun });
        });
        tile._id = 'e' + e.id;
        if (e === goOn) tile.classList.add('lead');
        return tile;
      }));
      var old = below.querySelector('.episodes');
      var part = h('div', { 'class': 'part episodes' }, grid);
      if (old) below.replaceChild(part, old); else below.appendChild(part);
    }

    function paintBelow() {
      var keep = F.current && below.contains(F.current) ? F.current._id : null;
      KT.clear(below);
      if (d.kind === 'show' && seasons.length) {
        if (!season || !KT.find(seasons, function (s) { return s.id === season.id; })) {
          var next = nextEpisode(episodes);
          season = KT.find(seasons, function (s) { return s.id === (options.season || (next && next.parent_id)); }) || seasons[0];
        } else {
          season = KT.find(seasons, function (s) { return s.id === season.id; });
        }
        var chips = h('div', { 'class': 'chips fg' }, KT.map(seasons, function (s) {
          var chip = h('div', { 'class': 'chip f' + (s.id === season.id ? ' now lead' : '') }, s.title,
            s.unplayed ? h('span', {}, String(s.unplayed)) : null);
          chip._id = 's' + s.id;
          chip._act = function () {
            season = s;
            KT.each(chips.children, function (c) { KT.toggle(c, 'now', c === chip); });
            paintSeason();
          };
          return chip;
        }));
        below.appendChild(h('div', { 'class': 'part' }, chips));
        paintSeason();
      }
      if (d.extras && d.extras.length) {
        below.appendChild(KT.row(t('Extras'), KT.map(d.extras, function (f) {
          var tile = KT.wide({ image: f.thumb, title: f.label || f.extra_label || t('Extra'), sub: [f.extra_label, KT.runtime(f.duration) || KT.clock(f.duration)].join('  ·  ') },
            function () { KT.play(d.id, { file: f.id, extra: true, title: (f.label || f.extra_label || '') + ' · ' + d.title }); });
          tile._id = 'x' + f.id;
          return tile;
        })));
      }
      var people = KT.filter(d.credits || [], function (c) { return c.person_id; }).slice(0, 18);
      if (people.length) {
        below.appendChild(KT.row(t('Cast and crew'), KT.map(people, function (c) {
          var face = c.image ? h('img', { src: KT.url(c.image, 160), alt: '' }) : h('b', {}, c.name.charAt(0));
          var el = h('div', { 'class': 'person f', role: 'button' }, h('div', { 'class': 'face' }, face),
            h('div', { 'class': 'name' }, c.name),
            h('div', { 'class': 'sub' }, c.role === 'actor' ? (c.character || '') : t(c.role === 'director' ? 'Director' : (c.role === 'writer' ? 'Writer' : c.role))));
          el._id = 'p' + c.person_id + c.role;
          el._act = function () { KT.nav.open(KT.personPage(c.person_id)); };
          return el;
        })));
      }
      if (keep) {
        var same = KT.find(below.querySelectorAll('.f'), function (el) { return el._id === keep; });
        if (same) F.set(same, { still: true });
      }
    }

    function draw() {
      var title = d.kind === 'episode' && d.root_title ? d.root_title : d.title;
      var under = d.kind === 'episode' ? episodeTag(d) + ' · ' + d.title : (d.tagline || '');
      if (!drawn) {
        backdrop(p, d.images && d.images.backdrop);
        var poster = d.images && (d.kind === 'episode' ? (d.images.thumb || d.images.poster) : (d.images.poster || d.images.thumb));
        KT.put(p.inner,
          h('div', { 'class': 'head' + (d.kind === 'episode' ? ' still' : '') + (d.wanted ? ' wanted' : '') },
            poster ? h('div', { 'class': 'poster' }, h('img', { src: KT.url(poster, 480), alt: '' })) : null,
            h('div', { 'class': 'info' },
              h('h1', {}, title),
              under ? h('p', { 'class': 'tagline' }, under) : null,
              h('p', { 'class': 'meta' }, metaLine(d)),
              wantedNote(d),
              d.overview ? h('p', { 'class': 'story' }, d.overview) : null,
              actions)),
          below);
      }
      paintActions();
      paintBelow();
      if (!drawn) {
        drawn = true;
        F.first();
      } else if (!F.current || !p.el.contains(F.current)) {
        F.first();
      }
    }

    return {
      el: p.el,
      start: function () { load(true); },
      again: function () { if (d) load(false); }
    };
  };

  // ── A collection ────────────────────────────────────────────────────────
  KT.collectionPage = function (id) {
    var p = KT.page('detail collection');
    var c = null, drawn = false;
    var actions = h('div', { 'class': 'actions fg' });
    var grid = h('div', { 'class': 'grid fg' });

    function facts() {
      var f = c.facts || {}, parts = [];
      parts.push(KT.count(f.count || c.items.length, ['film', 'films'], ['фильм', 'фильма', 'фильмов']));
      if (f.first_year) parts.push(f.first_year === f.last_year ? String(f.first_year) : f.first_year + '–' + f.last_year);
      if (f.rating) parts.push('★ ' + (Math.round(f.rating * 10) / 10).toFixed(1));
      if (f.runtime) parts.push(KT.runtime(f.runtime));
      if (f.watched) parts.push(t('{0} watched', f.watched));
      return parts.join('  ·  ');
    }

    function draw() {
      var keep = F.current && p.el.contains(F.current) ? F.current._id : null;
      if (!drawn) {
        backdrop(p, c.backdrop);
        var picture = c.poster || (c.subject && c.subject.image);
        var story = c.overview || (c.subject && c.subject.overview);
        KT.put(p.inner,
          h('div', { 'class': 'head' + (c.kind === 'studio' ? ' logo' : '') },
            picture ? h('div', { 'class': 'poster' }, h('img', { src: KT.url(picture, 480), alt: '' })) : null,
            h('div', { 'class': 'info' },
              h('h1', {}, c.name),
              h('p', { 'class': 'meta' }, facts()),
              story ? h('p', { 'class': 'story' }, story) : null,
              actions)),
          h('div', { 'class': 'part' }, grid));
      }
      KT.clear(actions);
      if (c.next) {
        var begun = c.next.state && c.next.state.position > 30 && !c.next.state.played;
        var b = KT.button((begun ? t('Resume') : t('Play')) + ': ' + c.next.title, function () { KT.play(c.next.id, { resume: begun }); }, 'primary first');
        b._id = 'next';
        actions.appendChild(b);
      }
      if (c.items.length > 1) {
        var any = KT.button(t('One at random'), function () {
          var fresh = KT.filter(c.items, function (it) { return !(it.state && it.state.played); });
          var from = fresh.length ? fresh : c.items;
          KT.play(from[Math.floor(Math.random() * from.length)].id, { resume: false });
        });
        any._id = 'any';
        actions.appendChild(any);
      }
      KT.put(grid, KT.map(c.items, function (it, i) {
        var tile = KT.tile(it, function () { KT.nav.open(KT.detailPage(it.id)); }, false);
        tile._id = 'i' + it.id;
        if (i === 0) tile.classList.add('lead');
        return tile;
      }));
      if (keep) {
        var same = KT.find(p.el.querySelectorAll('.f'), function (el) { return el._id === keep; });
        if (same) F.set(same, { still: true });
      }
      if (!drawn || !F.current || !p.el.contains(F.current)) F.first();
      drawn = true;
    }

    function load(first) {
      if (first) KT.busy(true);
      KT.api('GET', 'collections/' + id).then(function (answer) {
        if (first) KT.busy(false);
        c = answer;
        draw();
        if (first && c.theme && onTop(p)) KT.music.quietly(c.theme.url);
      }, function (err) {
        if (first) KT.busy(false);
        KT.put(p.inner, h('p', { 'class': 'empty' }, err.message));
      });
    }

    return {
      el: p.el,
      start: function () { load(true); },
      again: function () { if (c) load(false); }
    };
  };

  // ── A person ────────────────────────────────────────────────────────────
  KT.personPage = function (id) {
    var p = KT.page('detail person');
    return {
      el: p.el,
      start: function () {
        KT.busy(true);
        KT.api('GET', 'people/' + id).then(function (person) {
          KT.busy(false);
          var items = person.items || [];
          KT.put(p.inner,
            h('div', { 'class': 'head' },
              person.image ? h('div', { 'class': 'poster' }, h('img', { src: KT.url(person.image, 480), alt: '' })) : null,
              h('div', { 'class': 'info' }, h('h1', {}, person.name),
                h('p', { 'class': 'meta' }, KT.count(items.length, ['title', 'titles'], ['название', 'названия', 'названий'])))),
            h('div', { 'class': 'part' }, h('div', { 'class': 'grid' }, KT.map(items, function (it) {
              return KT.tile(it, function () { KT.nav.open(KT.detailPage(it.id)); }, false);
            }))));
          F.first();
        }, function (err) {
          KT.busy(false);
          KT.put(p.inner, h('p', { 'class': 'empty' }, err.message));
        });
      }
    };
  };
})();
