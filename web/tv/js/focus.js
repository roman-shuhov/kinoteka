/* Steering with a remote: one thing on the screen is picked out at a time, the arrows move to the nearest
 * thing in that direction, and the page slides to keep it in view.
 *
 * Anything with the class "f" can be picked out. Its `_act` runs at OK, its `_key` sees keys first, and
 * `_enter` runs when it is picked out. A layer is what the remote is steering now: a page, or a list over it. */
(function () {
  'use strict';
  var KT = window.KT;
  var F = KT.focus = { layers: [], current: null };

  function top() { return F.layers[F.layers.length - 1] || null; }
  F.top = top;

  function usable(el) {
    return !!el && el.offsetWidth > 0 && el.offsetHeight > 0 && !el.classList.contains('off') && document.body.contains(el);
  }

  function candidates(root) {
    var list = root.querySelectorAll('.f');
    var out = [];
    for (var i = 0; i < list.length; i++) if (usable(list[i])) out.push(list[i]);
    return out;
  }

  /** Where an element sits once every slide has finished: positions come from the layout, not from the
   *  moving picture, so a held-down arrow never measures a page halfway through its slide. */
  function box(el) {
    var x = 0, y = 0, n = el;
    while (n && n !== document.body) {
      x += n.offsetLeft;
      y += n.offsetTop;
      n = n.offsetParent;
    }
    n = el.parentNode;
    while (n && n !== document.body) {
      if (n._sx) x -= n._sx;
      if (n._sy) y -= n._sy;
      n = n.parentNode;
    }
    return { left: x, top: y, right: x + el.offsetWidth, bottom: y + el.offsetHeight, width: el.offsetWidth, height: el.offsetHeight };
  }
  F.box = box;

  function within(el, ancestor) {
    var x = 0, y = 0, n = el;
    while (n && n !== ancestor && n !== document.body) {
      x += n.offsetLeft;
      y += n.offsetTop;
      n = n.offsetParent;
    }
    return { left: x, top: y };
  }

  function slide(el, x, y) {
    el._sx = x;
    el._sy = y;
    var value = 'translate3d(' + (-x) + 'px,' + (-y) + 'px,0)';
    el.style.webkitTransform = value;
    el.style.transform = value;
  }

  function rem() {
    return parseFloat(window.getComputedStyle(document.documentElement).fontSize) || 20;
  }

  /** Slides the row and the page so that `el` is in view, with the heading of its part of the page. */
  function reveal(el) {
    var r = rem();
    var track = KT.closest(el, '.track');
    if (track) {
      var row = track.parentNode;
      var w = row.clientWidth;
      var left = within(el, track).left, right = left + el.offsetWidth;
      var x = track._sx || 0;
      var pad = 3 * r;
      if (left - pad < x) x = left - pad;
      else if (right + pad > x + w) x = right + pad - w;
      x = Math.max(0, Math.min(x, track.scrollWidth - w));
      slide(track, x, 0);
    }
    var inner = KT.closest(el, '.inner');
    if (!inner) return;
    var view = inner.parentNode;
    var h = view.clientHeight;
    var part = KT.closest(el, '.part');
    var target = part && part.offsetHeight <= h * 0.9 && inner.contains(part) ? part : el;
    var topEdge = within(target, inner).top, bottom = topEdge + target.offsetHeight;
    var own = within(el, inner).top;
    var y = inner._sy || 0;
    var above = 1.2 * r, below = 2 * r;
    if (topEdge - above < y) y = topEdge - above;
    else if (bottom + below > y + h) y = bottom + below - h;
    // The thing itself always wins over the heading of its part.
    if (own - above < y) y = own - above;
    if (own + el.offsetHeight + below > y + h) y = own + el.offsetHeight + below - h;
    if (y < h * 0.12) y = 0;
    y = Math.max(0, Math.min(y, Math.max(0, inner.offsetHeight - h)));
    slide(inner, 0, y);
  }
  F.reveal = reveal;
  F.slide = slide;

  /** Picks `el` out. */
  F.set = function (el, options) {
    if (!usable(el)) return false;
    var before = F.current;
    if (before === el) {
      if (!options || !options.still) reveal(el);
      return true;
    }
    if (before) {
      before.classList.remove('on');
      if (before._leave) before._leave();
    }
    F.current = el;
    el.classList.add('on');
    var group = KT.closest(el, '.fg');
    if (group) group._last = el;
    var layer = top();
    if (layer) layer.last = el;
    if (el.tagName === 'INPUT') {
      el.focus();
    } else if (document.activeElement && document.activeElement !== document.body && document.activeElement.blur) {
      document.activeElement.blur();
    }
    if (!options || !options.still) reveal(el);
    if (el._enter) el._enter();
    return true;
  };

  /** Picks out the first thing of the layer (or of `root`): what it last had, the one marked "first", or the first. */
  F.first = function (root) {
    var layer = top();
    root = root || (layer && layer.root);
    if (!root) return false;
    if (layer && layer.last && root.contains(layer.last) && usable(layer.last)) return F.set(layer.last);
    var marked = root.querySelector('.f.first');
    if (usable(marked)) return F.set(marked);
    var all = candidates(root);
    return all.length ? F.set(all[0]) : false;
  };

  function move(dir) {
    var layer = top();
    if (!layer) return false;
    var cur = F.current;
    if (!cur || !usable(cur) || !layer.root.contains(cur)) return F.first();
    var a = box(cur);
    var ax = a.left + a.width / 2, ay = a.top + a.height / 2;
    var horizontal = dir === 'left' || dir === 'right';
    var all = candidates(layer.root);
    var found = [];
    for (var i = 0; i < all.length; i++) {
      var el = all[i];
      if (el === cur) continue;
      var b = box(el);
      var bx = b.left + b.width / 2, by = b.top + b.height / 2;
      var along, across, shared;
      if (horizontal) {
        if (dir === 'right' ? bx <= ax : bx >= ax) continue;
        along = dir === 'right' ? b.left - a.right : a.left - b.right;
        across = Math.abs(by - ay);
        shared = Math.min(a.bottom, b.bottom) - Math.max(a.top, b.top) > Math.min(a.height, b.height) * 0.25;
      } else {
        if (dir === 'down' ? by <= ay : by >= ay) continue;
        along = dir === 'down' ? b.top - a.bottom : a.top - b.bottom;
        across = Math.abs(bx - ax);
        shared = Math.min(a.right, b.right) - Math.max(a.left, b.left) > 0;
      }
      if (along < -Math.min(horizontal ? a.width : a.height, horizontal ? b.width : b.height) * 0.5) continue;
      found.push({ el: el, along: Math.max(0, along), across: across, shared: shared });
    }
    var best = null, j, c;
    if (horizontal) {
      // Left and right stay on the line; at its end nothing happens.
      for (j = 0; j < found.length; j++) {
        c = found[j];
        if (c.shared && (!best || c.along < best.along)) best = c;
      }
    } else if (found.length) {
      // Up and down go to the nearest line, then to whatever on it is closest.
      var nearest = Infinity;
      for (j = 0; j < found.length; j++) nearest = Math.min(nearest, found[j].along);
      for (j = 0; j < found.length; j++) {
        c = found[j];
        if (c.along > nearest + rem() * 1.6) continue;
        if (!best || (c.shared && !best.shared) || (c.shared === best.shared && c.across < best.across)) best = c;
      }
    }
    if (!best) return false;
    var target = best.el;
    if (!horizontal) {
      // Coming into a bar or a row from elsewhere, go back to where it was left.
      var group = KT.closest(target, '.fg');
      if (group && group !== KT.closest(cur, '.fg')) {
        var lead = leadOf(group);
        if (usable(group._last) && group.contains(group._last)) target = group._last;
        else if (usable(lead)) target = lead;
      }
    }
    return F.set(target);
  }
  F.move = move;

  /** Where a group is entered the first time: its own `.lead`, never that of a row inside it. (A page is a group
   *  with rows in it: taking a row's start for the page's sent the remote back up into the row it was leaving, so
   *  what stood under a row of chips or of things to go on with could not be reached.) */
  function leadOf(group) {
    var marked = group.querySelectorAll('.f.lead');
    for (var i = 0; i < marked.length; i++) {
      if (KT.closest(marked[i], '.fg') === group) return marked[i];
    }
    return null;
  }

  /** Runs what the picked-out thing does. */
  F.act = function (el) {
    el = el || F.current;
    if (el && usable(el) && el._act) el._act(el);
  };

  // ── Layers ──────────────────────────────────────────────────────────────
  /** Makes `root` what the remote steers. `hooks`: onKey(key, event) → true when it dealt with the key;
   *  onBack(); onEdge(direction), when an arrow found nothing further that way. */
  F.push = function (root, hooks) {
    var layer = {
      root: root, last: null, before: F.current,
      onKey: hooks && hooks.onKey, onBack: hooks && hooks.onBack, onEdge: hooks && hooks.onEdge
    };
    if (F.current) F.current.classList.remove('on');
    F.current = null;
    F.layers.push(layer);
    return layer;
  };
  /** Takes a layer away and goes back to what was picked out under it. */
  F.pop = function (layer) {
    var at = F.layers.indexOf(layer);
    if (at < 0) return;
    F.layers.splice(at, 1);
    if (F.current) F.current.classList.remove('on');
    F.current = null;
    var now = top();
    if (now && at === F.layers.length) {
      if (!(usable(layer.before) && now.root.contains(layer.before) && F.set(layer.before, { still: true }))) F.first();
    }
  };

  // ── The remote ──────────────────────────────────────────────────────────
  document.addEventListener('keydown', function (e) {
    var key = KT.platform.key(e);
    if (!key) return;
    var t = e.target;
    var typing = t && (t.tagName === 'INPUT' || t.tagName === 'TEXTAREA');
    if (typing) {
      // A field keeps the keys that type and move the caret.
      if (e.keyCode === 32 || e.keyCode === 8 || key === 'left' || key === 'right') return;
    }
    var layer = top();
    if (!layer) return;
    e.preventDefault();
    if (layer.onKey && layer.onKey(key, e) === true) return;
    var cur = F.current;
    if (cur && cur._key && cur._key(key, e) === true) return;
    if (key === 'left' || key === 'right' || key === 'up' || key === 'down') {
      if (!move(key) && layer.onEdge) layer.onEdge(key);
    } else if (key === 'ok') {
      F.act();
    } else if (key === 'back') {
      if (layer.onBack) layer.onBack();
    }
  });

  // A remote that points (LG's, a mouse): what it points at is picked out, a press runs it.
  function pointed(e) {
    var layer = top();
    var el = KT.closest(e.target, '.f');
    return layer && el && layer.root.contains(el) ? el : null;
  }
  document.addEventListener('mouseover', function (e) {
    var el = pointed(e);
    if (el && el !== F.current) F.set(el, { still: true });
  });
  document.addEventListener('click', function (e) {
    var el = pointed(e);
    if (el) {
      F.set(el, { still: true });
      F.act(el);
    }
  });
  var wheeled = 0;
  document.addEventListener('wheel', function (e) {
    var now = Date.now();
    if (now - wheeled < 180) return;
    wheeled = now;
    move(e.deltaY > 0 ? 'down' : 'up');
  });
})();
