// The shelf's buttons, and a Copy button on every block of commands.
(() => {
  const shelf = document.querySelector('.posters');
  const nav = document.querySelector('.shelf-nav');
  if (shelf && nav) {
    const buttons = nav.querySelectorAll('[data-shelf]');
    const paint = () => {
      const max = shelf.scrollWidth - shelf.clientWidth - 2;
      nav.hidden = max <= 0;
      buttons[0].disabled = shelf.scrollLeft <= 2;
      buttons[1].disabled = shelf.scrollLeft >= max;
    };
    buttons.forEach((b) => b.addEventListener('click', () => {
      const reduce = matchMedia('(prefers-reduced-motion: reduce)').matches;
      shelf.scrollBy({ left: Number(b.dataset.shelf) * shelf.clientWidth * 0.8, behavior: reduce ? 'auto' : 'smooth' });
    }));
    shelf.addEventListener('scroll', paint, { passive: true });
    addEventListener('resize', paint);
    paint();
  }
  if (!navigator.clipboard) return;
  for (const pre of document.querySelectorAll('pre')) {
    const button = document.createElement('button');
    button.type = 'button';
    button.className = 'copy-btn';
    button.textContent = 'Copy';
    button.addEventListener('click', async () => {
      try {
        await navigator.clipboard.writeText(pre.querySelector('code').textContent.trim());
        button.textContent = 'Copied';
      } catch {
        button.textContent = 'Select and copy';
      }
      setTimeout(() => { button.textContent = 'Copy'; }, 2000);
    });
    pre.append(button);
  }
})();
