/* What differs between televisions: which keys a remote sends, what the set is called, how an app leaves. */
(function () {
  'use strict';
  var KT = window.KT;
  var ua = window.navigator.userAgent || '';
  var query = window.location.search || '';

  function param(name) {
    var m = new RegExp('[?&]' + name + '=([^&]*)').exec(query);
    return m ? decodeURIComponent(m[1].replace(/\+/g, ' ')) : null;
  }

  // An app's shell says which television it is; a browser is told apart by what it calls itself.
  var shell = param('shell') || document.documentElement.getAttribute('data-shell') || KT.store.get('shell', null);
  var name = shell === 'tizen' || /Tizen/i.test(ua) ? 'tizen' : (shell === 'webos' || /Web0S|webOS/i.test(ua) ? 'webos' : 'browser');
  if (param('shell')) KT.store.set('shell', param('shell'));

  var P = KT.platform = {
    name: name,
    /** Opened by the Samsung or LG app, not typed into a browser. */
    inShell: !!shell,
    tv: name !== 'browser' || /\b(TV|SmartTV|SMART-TV|Tizen|Web0S|WebOS|NetCast|NETTV|VIDAA|AFT[A-Z0-9]+|BRAVIA|CrKey|Chromecast|AppleTV|GoogleTV|HbbTV)\b/.test(ua),
    param: param
  };

  /** What the server lists this set as among paired apps. */
  P.platformId = function () {
    return name === 'tizen' ? 'tizen' : (name === 'webos' ? 'webos' : 'tv');
  };

  /** A name for the list of paired apps: the model where the television tells it. The app's first page knows
   *  the model and hands the name on in the address, since Samsung's own script stays behind on that page. */
  P.deviceName = function () {
    var given = param('name');
    if (given) return given.slice(0, 60);
    var model = null;
    try {
      if (window.webapis && window.webapis.productinfo) model = window.webapis.productinfo.getRealModel() || window.webapis.productinfo.getModel();
    } catch (e) { /* not this television */ }
    if (name === 'tizen') return model ? 'Samsung ' + model : 'Samsung TV';
    if (name === 'webos') return 'LG TV';
    return P.tv ? KT.t('Television') : KT.t('Television page in a browser');
  };

  // ── Keys ────────────────────────────────────────────────────────────────
  // Old engines report only keyCode, so the remote's keys are told by number.
  var CODES = {
    37: 'left', 38: 'up', 39: 'right', 40: 'down', 13: 'ok', 32: 'ok',
    461: 'back', 10009: 'back', 27: 'back', 8: 'back', 166: 'back',
    415: 'play', 19: 'pause', 10252: 'playpause', 179: 'playpause', 413: 'stop', 178: 'stop',
    417: 'forward', 412: 'rewind', 228: 'forward', 227: 'rewind',
    457: 'info', 10135: 'info',
    65376: 'ok'   // "Done" on a Samsung set's own keyboard
  };
  var KEYS = {
    ArrowLeft: 'left', ArrowRight: 'right', ArrowUp: 'up', ArrowDown: 'down', Enter: 'ok',
    GoBack: 'back', BrowserBack: 'back', XF86Back: 'back', Escape: 'back',
    MediaPlayPause: 'playpause', MediaPlay: 'play', MediaPause: 'pause', MediaStop: 'stop',
    MediaFastForward: 'forward', MediaRewind: 'rewind', MediaTrackNext: 'forward', MediaTrackPrevious: 'rewind'
  };
  /** The remote's key behind a keydown, or null for one this app does nothing with. */
  P.key = function (e) {
    return CODES[e.keyCode] || (e.key && KEYS[e.key]) || null;
  };

  // A Samsung set hands an app the playback keys only once it has asked for each.
  P.claimKeys = function () {
    try {
      if (!window.tizen || !window.tizen.tvinputdevice) return;
      var wanted = ['MediaPlay', 'MediaPause', 'MediaPlayPause', 'MediaStop', 'MediaFastForward', 'MediaRewind'];
      for (var i = 0; i < wanted.length; i++) {
        try { window.tizen.tvinputdevice.registerKey(wanted[i]); } catch (e) { /* a key this set lacks */ }
      }
    } catch (e) { /* not a Samsung set */ }
  };

  /** Keeps a Samsung set's screen saver away while a film plays (`on`), and lets it come again once it does not.
   *  Samsung's own script, which does it, is there only in an app that carries these pages itself. */
  P.watching = function (on) {
    try {
      var common = window.webapis && window.webapis.appcommon;
      if (!common || !common.setScreenSaver) return;
      var state = common.AppCommonScreenSaverState;
      common.setScreenSaver(on ? state.SCREEN_SAVER_OFF : state.SCREEN_SAVER_ON, function () {}, function () {});
    } catch (e) { /* not that kind of set */ }
  };

  /** Calls `fn(false)` when the set loses its network and `fn(true)` when it has it again. */
  P.onNetwork = function (fn) {
    var there = true;
    var tell = function (now) {
      if (now === there) return;
      there = now;
      fn(now);
    };
    try {
      var net = window.webapis && window.webapis.network;
      if (net && net.addNetworkStateChangeListener) {
        net.addNetworkStateChangeListener(function (state) {
          if (state === net.NetworkState.GATEWAY_DISCONNECTED) tell(false);
          else if (state === net.NetworkState.GATEWAY_CONNECTED) tell(true);
        });
        return;
      }
    } catch (e) { /* the browser's own word, then */ }
    window.addEventListener('offline', function () { tell(false); });
    window.addEventListener('online', function () { tell(true); });
  };

  /** Leaves the app: back to the television's own screen. */
  P.exit = function () {
    try {
      if (window.tizen && window.tizen.application) {
        window.tizen.application.getCurrentApplication().exit();
        return;
      }
    } catch (e) { /* not a Samsung set */ }
    try {
      if (window.PalmSystem && window.PalmSystem.platformBack) {
        window.PalmSystem.platformBack();
        return;
      }
    } catch (e) { /* not an LG set */ }
    // Opened by the app's own first page: going back to it lets that page close the app.
    if (window.history.length > 1) window.history.back();
    else window.close();
  };
})();
