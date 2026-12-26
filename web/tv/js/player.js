/* Playing a film: the server is told what this television decodes and answers how to play the file
 * (as it is, its picture as it is in another wrapping, or converted); the place in the film goes back every
 * ten seconds, as from every other app. */
(function () {
  'use strict';
  var KT = window.KT, h = KT.h, t = KT.t, F = KT.focus;

  var probe = document.createElement('video');
  function can(type) {
    try {
      var answer = probe.canPlayType(type);
      return answer === 'probably' || answer === 'maybe';
    } catch (e) {
      return false;
    }
  }

  /** What this television plays as it is. A set's own player reads more than its browser admits to, so on a
   *  television the usual formats are taken for granted and the rest is asked. */
  KT.caps = function () {
    var tv = KT.platform.name !== 'browser';
    var video = [], audio = [], containers = ['mp4'];
    if (tv || can('video/mp4; codecs="avc1.640028"')) video.push('h264');
    var hevc = can('video/mp4; codecs="hev1.1.6.L120.90"') || can('video/mp4; codecs="hvc1.1.6.L120.90"');
    var ten = hevc && (can('video/mp4; codecs="hev1.2.4.L120.90"') || can('video/mp4; codecs="hvc1.2.4.L120.90"'));
    if (hevc) video.push('hevc');
    if (can('video/webm; codecs="vp9"')) video.push('vp9');
    if (can('video/webm; codecs="vp8"')) video.push('vp8');
    if (can('video/mp4; codecs="av01.0.08M.08"')) video.push('av1');
    if (tv || can('audio/mp4; codecs="mp4a.40.2"')) audio.push('aac');
    if (tv || can('audio/mpeg')) audio.push('mp3');
    if (tv || can('audio/mp4; codecs="ac-3"')) audio.push('ac3');
    if (tv || can('audio/mp4; codecs="ec-3"')) audio.push('eac3');
    if (can('audio/webm; codecs="opus"')) audio.push('opus');
    if (can('audio/webm; codecs="vorbis"')) audio.push('vorbis');
    if (can('audio/flac')) audio.push('flac');
    if (can('video/webm')) containers.push('webm');
    if (tv || can('video/x-matroska')) containers.push('mkv');
    return { containers: containers, video: video, audio: audio, ten_bit: ten, hdr: tv && ten, max_height: tv && hevc ? 2160 : 1080 };
  };
  /** The version of a film this television takes best when nobody chose one: the largest whose picture goes untouched,
   *  as the file it is or repackaged by the server (H.264 in Matroska), so that nothing has to be converted for it;
   *  failing that, the first, as before. The web player's rule (web/js/player.js, autoVersion), with the set's limits.
   *  Where Settings ask for a smaller picture, the largest such version that is no larger than that comes first: a
   *  film kept in two sizes is not made smaller from the large one. */
  KT.autoVersion = function (files) {
    var c = KT.caps(), list = files || [], best = null, small = null;
    var limit = parseInt(KT.prefs.quality(), 10) || 0;
    for (var i = 0; i < list.length; i++) {
      var f = list[i], v = f.video, tracks = f.audio || [];
      if (!v || !v.codec || !v.height) continue;
      var depth = v.bit_depth || 8;
      if ((v.hdr && !c.hdr) || (depth > 8 && !c.ten_bit) || v.height > c.max_height) continue;
      var sound = !tracks.length;
      for (var j = 0; j < tracks.length; j++) if (c.audio.indexOf(tracks[j].codec) >= 0) sound = true;
      var opens = c.containers.indexOf(f.container) >= 0 && c.video.indexOf(v.codec) >= 0 && sound;
      var repackaged = f.container === 'mkv' && v.codec === 'h264' && c.video.indexOf('h264') >= 0 && depth <= 8 && !v.hdr;
      if (!opens && !repackaged) continue;
      if (!best || v.height > best.video.height) best = f;
      if (limit && v.height <= limit && (!small || v.height > small.video.height)) small = f;
    }
    return small || best || list[0] || null;
  };
  /** Whether this browser plays the server's converted stream (HLS) by itself, as LG's and Samsung's own do. */
  function playsHls() {
    return can('application/vnd.apple.mpegurl') || can('application/x-mpegURL');
  }

  // Most browsers that are not a television's own cannot, and play it through hls.js, which the server keeps for
  // its web client. It is fetched only then: an old television never loads it.
  var helperWaiting = null;
  function withHelper(done) {
    if (window.Hls) { done(window.Hls); return; }
    if (helperWaiting) { helperWaiting.push(done); return; }
    helperWaiting = [done];
    var script = document.createElement('script');
    var finish = function () {
      var list = helperWaiting || [];
      helperWaiting = null;
      KT.each(list, function (f) { f(window.Hls || null); });
    };
    script.onload = finish;
    script.onerror = finish;
    script.src = KT.base + '/vendor/hls.light.min.js';
    document.head.appendChild(script);
  }

  // The same, for live television and the provider's library (watch.js).
  KT.withHls = withHelper;
  KT.playsHls = playsHls;

  // What every television plays: asked for when a file that should have played as it is did not.
  var SAFE = { containers: ['mp4'], video: ['h264'], audio: ['aac'], ten_bit: false, hdr: false, max_height: 1080 };

  /** WebVTT as a list of {start, end, text}. Drawn by the page itself: televisions' own captions differ too much. */
  function parseVtt(text) {
    var cues = [];
    var blocks = String(text || '').replace(/\r/g, '').split(/\n\n+/);
    var stamp = /(?:(\d+):)?(\d+):(\d+)[.,](\d+)\s*-->\s*(?:(\d+):)?(\d+):(\d+)[.,](\d+)/;
    function seconds(hh, mm, ss, ms) { return (parseInt(hh || '0', 10) * 3600) + parseInt(mm, 10) * 60 + parseInt(ss, 10) + parseInt(ms, 10) / 1000; }
    for (var i = 0; i < blocks.length; i++) {
      var lines = blocks[i].split('\n');
      for (var j = 0; j < lines.length; j++) {
        var m = stamp.exec(lines[j]);
        if (!m) continue;
        var words = lines.slice(j + 1).join('\n').replace(/<[^>]+>/g, '').replace(/\{\\[^}]*\}/g, '')
          .replace(/&lt;/g, '<').replace(/&gt;/g, '>').replace(/&nbsp;/g, ' ').replace(/&amp;/g, '&').trim();
        if (words) cues.push({ start: seconds(m[1], m[2], m[3], m[4]), end: seconds(m[5], m[6], m[7], m[8]), text: words });
        break;
      }
    }
    return cues;
  }
  KT.parseVtt = parseVtt;

  function nameOf(d) {
    if (d.kind === 'episode' && d.root_title) {
      var tag = (d.season !== null && d.season !== undefined ? t('S{0}', d.season) + ' ' : '') + (d.index !== null && d.index !== undefined ? t('E{0}', d.index) : '');
      return { title: d.root_title, sub: (tag ? tag + ' · ' : '') + d.title };
    }
    return { title: d.title, sub: d.year ? String(d.year) : '' };
  }

  /** Plays a title. options: resume (go on where it stopped), file (one particular file), extra (a trailer or the
   *  like: nothing is remembered about it), title. */
  KT.play = function (itemId, options) {
    options = options || {};
    KT.busy(true);
    KT.api('GET', 'items/' + itemId).then(function (d) {
      KT.busy(false);
      var files = (d.files || []).concat(d.extras || []);
      var file = options.file ? KT.find(files, function (f) { return f.id === options.file; })
        : KT.autoVersion(KT.filter(d.files || [], function (f) { return f.role === 'main'; }));
      if (!file) {
        KT.say(t('This title has no file to play.'));
        return;
      }
      var start = 0;
      if (options.resume && !options.extra && d.state && d.state.position > 0) {
        var length = d.state.duration || d.duration || file.duration || 0;
        // Within the last moments, it starts again.
        start = length && d.state.position > length - 15 ? 0 : d.state.position;
      }
      var open = function () { KT.nav.open(playerPage(d, file, start, options)); };
      if (!d.locked) {
        open();
        return;
      }
      // A title that asks for the adult PIN, and has not been opened on this television lately, asks for it first.
      KT.api('GET', 'pin?file=' + file.id).then(function (state) {
        if (state.open !== false) {
          open();
          return;
        }
        KT.askPin(t('This title asks for the PIN'), function (pin) {
          return KT.api('POST', 'pin/unlock', { file: file.id, pin: pin });
        }).then(function (ok) { if (ok) open(); });
      }, function (err) { KT.say(err.message); });
    }, function (err) {
      KT.busy(false);
      KT.say(err.message);
    });
  };

  function playerPage(d, file, start, options) {
    var names = options.title ? { title: options.title, sub: '' } : nameOf(d);
    var video = h('video', { preload: 'auto' });
    var subs = h('div', { 'class': 'subs' });
    var fill = h('i', { 'class': 'fill' }), knob = h('i', { 'class': 'knob' });
    var seek = h('div', { 'class': 'seek f first' }, h('div', { 'class': 'rail' }, fill, knob));
    var now = h('span', { 'class': 'now' }, '0:00'), whole = h('span', { 'class': 'whole' }, '');
    var toggle = KT.button(t('Pause'), function () { playPause(); }, 'lead');
    var soundBtn = KT.button('', function () { pickSound(); }, 'off');
    var subsBtn = KT.button('', function () { pickSubs(); }, 'off');
    var qualityBtn = KT.button('', function () { pickQuality(); }, 'off');
    var restart = KT.button(t('From the start'), function () { jump(0); });
    var buttons = h('div', { 'class': 'pbtns fg' }, toggle, soundBtn, subsBtn, qualityBtn, restart);
    var wait = h('div', { 'class': 'wait show' }, h('i', {}));
    var trouble = h('div', { 'class': 'trouble' });
    var osd = h('div', { 'class': 'osd show' },
      h('div', { 'class': 'top' }, h('h1', {}, names.title), names.sub ? h('p', {}, names.sub) : null),
      h('div', { 'class': 'bottom' }, h('div', { 'class': 'times' }, now, whole), seek, buttons));
    var el = h('div', { 'class': 'page player' }, video, subs, osd, wait, trouble);

    var answer = null;            // how the server said to play
    var helper = null;            // hls.js at work, where the browser needs it
    var duration = file.duration || d.duration || 0;
    var caps = KT.caps();
    var audio = null;             // position of the sound track asked for; null: the file's own choice
    var cues = [], subId = null;
    var pending = null;           // where a held arrow has got to, before the film follows
    var holds = 0;
    var started = false, closed = false, retried = false, ended = false;
    var forced = false;           // the film's own picture did not play here: the server converts it from now on
    var hideTimer = null, tick = null, lastReport = 0;
    var want = start;             // where the film should be once it has loaded

    // The sound Settings ask for: untouched, the language chosen the last time is chosen again.
    audio = KT.starts.audio(file.audio);
    var subsChosen = false;       // subtitles were chosen, or switched off, while this film played: they stay so
    // The picture Settings ask for: untouched, the film as it is wherever the television plays it.
    var quality = KT.starts.quality(file);

    function position() {
      return pending !== null ? pending : (video.currentTime || want || 0);
    }

    function paint() {
      var at = position();
      var part = duration ? Math.max(0, Math.min(1, at / duration)) : 0;
      fill.style.width = (part * 100) + '%';
      knob.style.left = (part * 100) + '%';
      now.textContent = KT.clock(at);
      whole.textContent = duration ? KT.clock(duration) : '';
      toggle.textContent = video.paused ? t('Play') : t('Pause');
      KT.toggle(el, 'paused', video.paused && started);
      var text = '';
      if (cues.length) {
        var time = video.currentTime;
        for (var i = 0; i < cues.length; i++) {
          if (time >= cues[i].start && time <= cues[i].end) text += (text ? '\n' : '') + cues[i].text;
        }
      }
      if (subs._text !== text) {
        subs._text = text;
        KT.put(subs, text ? KT.map(text.split('\n'), function (line) { return h('div', {}, h('span', {}, line)); }) : null);
      }
    }

    function report(event) {
      if (options.extra) return;
      lastReport = Date.now();
      KT.api('POST', 'items/' + d.id + '/progress', { position: video.currentTime || want || 0, duration: duration, event: event })
        .then(function () {}, function () { /* the film goes on without it */ });
    }

    // ── What is shown over the film ───────────────────────────────────────
    function show(stay) {
      if (closed) return;
      osd.classList.add('show');
      el.classList.add('osd-on');
      if (hideTimer) clearTimeout(hideTimer);
      hideTimer = null;
      if (!stay) hideTimer = setTimeout(hide, 5000);
      if (!F.current || !osd.contains(F.current)) F.set(seek, { still: true });
    }
    function hide() {
      if (video.paused || pending !== null || closed) return;
      osd.classList.remove('show');
      el.classList.remove('osd-on');
    }
    function shown() { return osd.classList.contains('show'); }

    // ── Loading ───────────────────────────────────────────────────────────
    function load(at, useCaps) {
      want = at;
      wait.classList.add('show');
      trouble.classList.remove('show');
      var body = { caps: useCaps || caps, quality: quality, start: at };
      if (forced) body.force_transcode = true;
      if (audio !== null) body.audio = audio;
      var old = answer;
      KT.api('POST', 'files/' + file.id + '/playback', body).then(function (a) {
        if (closed) return;
        if (old && old.session && old.session !== a.session) KT.api('DELETE', 'hls/' + old.session).then(function () {}, function () {});
        answer = a;
        if (a.duration) duration = a.duration;
        paintTracks();
        attach(a, at);
        if (!subsChosen) {
          // The subtitles Settings ask for: untouched, those in the language chosen the last time, which only ever
          // come on. A rule is asked again when the sound changes: subtitles for a foreign sound go with it.
          var heard = KT.find(a.audio || [], function (s, i) { return a.audio_selected !== undefined ? i === a.audio_selected : s['default']; }) || (a.audio || [])[0];
          var liked = KT.starts.subtitle(a.subtitles, KT.languages.short(heard && heard.language));
          if (KT.prefs.subs() === 'last') {
            if (subId === null && liked) setSubs(liked, true);
          } else if ((liked ? liked.id : null) !== subId) {
            setSubs(liked, true);
          }
        }
      }, function (err) { fail(err.message); });
    }

    function detach() {
      if (!helper) return;
      try { helper.destroy(); } catch (e) { /* already gone */ }
      helper = null;
    }

    /** Hands the film to the player: by its address, or through hls.js where this browser needs that. */
    function attach(a, at) {
      detach();
      var url = KT.url(a.url);
      var asked = KT.platform.param('hlsjs') === '1';   // for trying the helper in a browser that would not need it
      if (a.method !== 'hls' || KT.platform.name !== 'browser' || (playsHls() && !asked)) {
        video.src = url;
        video.load();
        return;
      }
      withHelper(function (Hls) {
        if (closed || answer !== a) return;
        if (!Hls || !Hls.isSupported()) {
          fail(t('This browser cannot play a film that needs converting.'));
          return;
        }
        var mended = 0;
        helper = new Hls({ startPosition: at > 0 ? at : -1, maxBufferLength: 40, maxMaxBufferLength: 90, backBufferLength: 60 });
        helper.on(Hls.Events.ERROR, function (event, data) {
          if (!data.fatal) return;
          if (data.type === Hls.ErrorTypes.MEDIA_ERROR && mended < 2) {
            mended++;
            helper.recoverMediaError();
          } else if (data.type === Hls.ErrorTypes.NETWORK_ERROR && mended < 2) {
            mended++;
            helper.startLoad();
          } else if (!convertInstead()) {
            fail(t('The converted film did not start.'));
          }
        });
        helper.loadSource(url);
        helper.attachMedia(video);
      });
    }

    /** A film whose own picture the server passed on, and which did not play: it is asked to convert the film
     *  after all, once. Says whether it asked. */
    function convertInstead() {
      if (forced || !(answer && answer.transcode && answer.transcode.copy)) return false;
      forced = true;
      load(video.currentTime || want, SAFE);
      return true;
    }

    function fail(message) {
      wait.classList.remove('show');
      KT.put(trouble, h('h2', {}, t('This film does not play here.')), h('p', {}, message || ''), h('p', { 'class': 'note' }, t('Back returns to its page.')));
      trouble.classList.add('show');
      show(true);
    }

    function paintTracks() {
      var tracks = (answer && answer.audio) || [];
      KT.toggle(soundBtn, 'off', tracks.length < 2);
      var on = KT.find(tracks, function (a, i) { return (answer.audio_selected !== undefined ? i === answer.audio_selected : a['default']); }) || tracks[0];
      soundBtn.textContent = t('Sound') + (on ? ': ' + (on.label || on.language || '') : '');
      var texts = KT.filter((answer && answer.subtitles) || [], function (s) { return s.supported !== false; });
      KT.toggle(subsBtn, 'off', texts.length === 0);
      var subOn = KT.find(texts, function (s) { return s.id === subId; });
      subsBtn.textContent = t('Subtitles') + ': ' + (subOn ? (subOn.label || subOn.language) : t('off'));
      // A server that converts nothing offers no other picture, and there is no button for one.
      KT.toggle(qualityBtn, 'off', !((answer && answer.qualities) || []).length);
      qualityBtn.textContent = t('Quality') + ': ' + (quality === 'auto' ? t('Automatic') : quality + 'p');
    }

    /** Kilobits a second, as the web player says them: "6.2 Mbps", "850 kbps". */
    function rate(kbps) {
      kbps = Math.max(0, Math.round(kbps || 0));
      if (!kbps) return '';
      if (kbps < 1000) return t('{0} kbps', kbps);
      var m = kbps / 1000;
      return t('{0} Mbps', m >= 100 ? Math.round(m) : m.toFixed(1));
    }

    function pickQuality() {
      var heights = answer.qualities || [], rates = answer.quality_kbps || [];
      var list = [{ label: t('Automatic'), value: 'auto', on: quality === 'auto' }].concat(KT.map(heights, function (q, i) {
        return { label: q + 'p', note: rate(rates[i]), value: String(q), on: quality === String(q) };
      }));
      show(true);
      KT.pick(t('Quality'), list).then(function (choice) {
        show();
        if (choice === undefined || choice === quality) return;
        quality = choice;
        // Another picture means asking again and going on from the same place.
        load(video.currentTime || want);
      });
    }

    function pickSound() {
      var tracks = answer.audio || [];
      show(true);
      KT.pick(t('Sound'), KT.map(tracks, function (a, i) {
        return { label: a.label || a.language || t('Track {0}', i + 1), value: i, on: i === (answer.audio_selected || 0) };
      })).then(function (i) {
        show();
        if (i === undefined || i === (answer.audio_selected || 0)) return;
        audio = i;
        KT.store.set('sound', tracks[i].language || null);
        // Another track means asking again and going on from the same place.
        load(video.currentTime || want);
      });
    }

    function setSubs(track, quiet) {
      if (!track) {
        subId = null;
        cues = [];
        if (!quiet) KT.store.set('subs', null);
        paintTracks();
        paint();
        return;
      }
      subId = track.id;
      if (!quiet) KT.store.set('subs', track.language || null);
      paintTracks();
      KT.api('GET', track.url, null, { text: true }).then(function (text) {
        if (subId === track.id) cues = parseVtt(text);
      }, function () {
        if (subId === track.id) { subId = null; cues = []; paintTracks(); KT.say(t('These subtitles did not load.')); }
      });
    }

    function pickSubs() {
      var texts = KT.filter(answer.subtitles || [], function (s) { return s.supported !== false; });
      var list = [{ label: t('Off'), value: 'off', on: subId === null }].concat(KT.map(texts, function (s) {
        return { label: s.label || s.language || s.id, note: s.forced ? t('forced') : '', value: s, on: s.id === subId };
      }));
      show(true);
      KT.pick(t('Subtitles'), list).then(function (choice) {
        show();
        if (choice === undefined) return;
        subsChosen = true;
        setSubs(choice === 'off' ? null : choice);
      });
    }

    // ── Steering ──────────────────────────────────────────────────────────
    function playPause() {
      if (video.paused) {
        var going = video.play();
        if (going && going['catch']) going['catch'](function () {});
      } else {
        video.pause();
      }
      show();
    }

    function jump(to) {
      to = Math.max(0, Math.min(to, duration ? duration - 3 : to));
      want = to;
      try { video.currentTime = to; } catch (e) { /* not loaded yet: it starts there */ }
      paint();
    }

    var commit = KT.later(function () {
      if (pending === null) return;
      var to = pending;
      pending = null;
      holds = 0;
      jump(to);
      show();
    }, 600);

    function scrub(direction) {
      holds++;
      var step = holds > 15 ? 60 : (holds > 5 ? 30 : 10);
      var from = pending !== null ? pending : (video.currentTime || 0);
      pending = Math.max(0, Math.min(from + direction * step, duration ? duration - 3 : from + direction * step));
      show(true);
      paint();
      commit();
    }

    seek._key = function (key) {
      if (key === 'left' || key === 'right') { scrub(key === 'left' ? -1 : 1); return true; }
      if (key === 'ok') { playPause(); return true; }
      if (key === 'up') { hide(); return true; }
      return false;
    };

    function onKey(key) {
      if (trouble.classList.contains('show')) return key !== 'back';
      if (key === 'back') return false;
      if (key === 'playpause') { playPause(); return true; }
      if (key === 'play') { if (video.paused) playPause(); return true; }
      if (key === 'pause') { if (!video.paused) playPause(); return true; }
      if (key === 'stop') { close(); return true; }
      if (key === 'forward' || key === 'rewind') { F.set(seek, { still: true }); scrub(key === 'forward' ? 1 : -1); return true; }
      if (!shown()) {
        // The first press of anything brings the bar up; the arrows already move through the film.
        show();
        F.set(seek, { still: true });
        if (key === 'left' || key === 'right') scrub(key === 'left' ? -1 : 1);
        if (key === 'ok') playPause();
        return true;
      }
      show(video.paused);
      return false;
    }

    // ── What the film itself says ─────────────────────────────────────────
    video.addEventListener('loadedmetadata', function () {
      if (want > 0) {
        try { video.currentTime = want; } catch (e) { /* it starts at the beginning */ }
      }
      var going = video.play();
      if (going && going['catch']) going['catch'](function () { paint(); show(true); });
    });
    video.addEventListener('playing', function () {
      KT.platform.watching(true);
      wait.classList.remove('show');
      if (!started) {
        started = true;
        report('start');
        show();
      } else {
        report('resume');
      }
      paint();
    });
    video.addEventListener('pause', function () {
      KT.platform.watching(false);
      if (closed || ended) return;
      report('pause');
      paint();
      show(true);
    });
    video.addEventListener('waiting', function () { wait.classList.add('show'); });
    video.addEventListener('seeking', function () { wait.classList.add('show'); });
    video.addEventListener('seeked', function () { wait.classList.remove('show'); paint(); });
    video.addEventListener('canplay', function () { wait.classList.remove('show'); });
    video.addEventListener('timeupdate', function () {
      if (video.currentTime > 0) want = video.currentTime;
      paint();
      if (started && !video.paused && Date.now() - lastReport > 10000) report('progress');
    });
    video.addEventListener('ended', function () {
      ended = true;
      report('ended');
      close(true);
    });
    video.addEventListener('error', function () {
      // With hls.js at work, it mends what it can and reports the rest itself.
      if (closed || helper) return;
      if (answer && answer.method === 'direct' && !retried) {
        // It should have played as it is and did not: the server converts it to what every television plays.
        retried = true;
        load(video.currentTime || want, SAFE);
        return;
      }
      // What every television plays may still be the film's own picture, only repackaged: next it is converted.
      if (convertInstead()) return;
      fail(answer && answer.method === 'hls' ? t('The converted film did not start.') : t('The television could not read the file.'));
    });

    function close(finished) {
      if (closed) return;
      closed = true;
      KT.platform.watching(false);
      if (hideTimer) clearTimeout(hideTimer);
      if (tick) clearInterval(tick);
      commit.cancel();
      if (started && !finished) report('stop');
      try { video.pause(); } catch (e) { /* already stopped */ }
      detach();
      video.removeAttribute('src');
      try { video.load(); } catch (e2) { /* nothing to let go of */ }
      if (answer && answer.session) KT.api('DELETE', 'hls/' + answer.session).then(function () {}, function () {});
      KT.nav.back();
      if (finished && d.kind === 'episode') offerNext();
    }

    function offerNext() {
      KT.api('GET', 'items?root=' + d.root_id + '&kind=episode&limit=500').then(function (a) {
        var all = a.items.sort(function (x, y) { return (x.season - y.season) || (x.index - y.index); });
        var at = -1;
        for (var i = 0; i < all.length; i++) if (all[i].id === d.id) at = i;
        var next = at >= 0 ? all[at + 1] : null;
        if (!next) return;
        // Where Settings ask for the next episode by itself, the question answers itself after a few seconds.
        var auto = KT.prefs.next() ? { seconds: 8, answer: 1, says: function (left) { return t('Starts in {0} s', left); } } : null;
        KT.ask(t('Next: {0}', next.title), [t('Not now'), t('Play')], null, auto).then(function (yes) {
          if (yes === 1) KT.play(next.id, { resume: false });
        });
      }, function () {});
    }

    return {
      el: el,
      onKey: onKey,
      onBack: function () { close(); return true; },
      leave: function () { close(); },
      start: function () {
        F.set(seek, { still: true });
        // Subtitles change between the film's own ticks.
        tick = setInterval(function () { if (cues.length && !video.paused) paint(); }, 200);
        paint();
        load(start);
      },
      stop: function () { if (!closed) { closed = true; try { video.pause(); } catch (e) { /* gone */ } } }
    };
  }
})();
