// A page's controls on the line of its title, where the line has room for them.
//
// A page is built with its controls where they always stood: in a line of their own under the title, or further
// down the page. `shareLine` looks whether the title, the controls and whatever else the title's line holds would
// stand side by side, and moves the controls up into that line if so; on a narrower window, or with more of them,
// they go back to where they were. Nothing is guessed from the window's width: what is measured is what is there,
// in the language it is in.

/** Room to spare before the controls are taken into the line: a line filled to the last pixel looks cramped. */
const SPARE = 8;

/** How wide `el` is with everything in it side by side, where it stands. */
function natural(el) {
  el.classList.add('measuring');
  const width = el.getBoundingClientRect().width;
  el.classList.remove('measuring');
  return width;
}

/**
 * `bar` joins `head` (a `.page-head`) where both fit on one line, before `before` (something of the head's that
 * stays at the line's far end) or last. `ctx.shown` runs the first look as the page is put up, before the keyboard
 * is put back where it was; afterwards the look is taken again whenever the page, the title or the controls change
 * their size.
 */
export function shareLine(head, bar, ctx, { before = null } = {}) {
  const home = document.createComment('the controls, where the title’s line has no room for them');
  bar.after(home);
  let together = false;
  const look = () => {
    if (!head.isConnected) return;
    const gap = parseFloat(getComputedStyle(head).columnGap) || 0;
    const room = head.getBoundingClientRect().width;
    // The head without the controls, then the controls by themselves: neither is moved to be measured.
    if (together) bar.hidden = true;
    const line = natural(head);
    if (together) bar.hidden = false;
    const fits = room > 0 && line + gap + natural(bar) + SPARE <= room;
    if (fits === together) return;
    together = fits;
    const focused = bar.contains(document.activeElement) ? document.activeElement : null;
    if (fits) head.insertBefore(bar, before);
    else home.before(bar);
    head.classList.toggle('one-line', fits);
    bar.classList.toggle('in-head', fits);
    // Where the controls stood, so that what is left there takes no room of its own.
    if (home.parentElement && home.parentElement !== head) home.parentElement.classList.toggle('bar-away', fits);
    if (focused) focused.focus({ preventScroll: true });
  };
  ctx.shown(look);
  if (typeof ResizeObserver === 'function') {
    // A frame later: moving the controls changes sizes that are watched here, which is not to be answered at once.
    let asked = 0;
    const watch = new ResizeObserver(() => { cancelAnimationFrame(asked); asked = requestAnimationFrame(look); });
    [head, bar, ...head.children].forEach((el) => watch.observe(el));
    ctx.cleanup(() => watch.disconnect());
  }
  return look;
}
