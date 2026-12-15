/* Sends a television's browser, and any browser too old for the web client, to the television pages (/tv/).
 *
 * Loaded first and written as the oldest of them read it, because the web client is modules and newer syntax: a
 * 2016 television cannot load it at all, and one from 2020 loads it and stops at the first line it does not know.
 *
 * A television is told by what its browser calls itself, as the web client tells it for its larger layout. Whoever
 * chose otherwise stays: `?tv=0` in the address keeps a television on the web client, `?tv=1` on its larger layout,
 * and the web client remembers either. */
(function () {
  'use strict';
  if (window.location.pathname.indexOf('/tv/') === 0) return;
  var chosen = null;
  try {
    var asked = /[?&]tv=([^&#]*)/.exec(window.location.search);
    chosen = asked ? asked[1] : window.localStorage.getItem('tv');
  } catch (e) { /* a browser that keeps nothing goes by what it calls itself */ }
  // Words only televisions and the boxes under them use (AFT… is every Fire TV). The web client's own guess, in
  // app.js, is the same list.
  var television = /\b(TV|SmartTV|SMART-TV|Tizen|Web0S|WebOS|NetCast|NETTV|VIDAA|AFT[A-Z0-9]+|BRAVIA|CrKey|Chromecast|AppleTV|GoogleTV|HbbTV)\b/.test(window.navigator.userAgent || '');
  var modules = 'noModule' in window.HTMLScriptElement.prototype;
  if (!modules || (television && chosen !== '0' && chosen !== '1')) window.location.replace('/tv/');
})();
