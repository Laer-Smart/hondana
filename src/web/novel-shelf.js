// The light novels tab of the library. It uses the helpers of library.js, which routes to it.
async function novelShelf(current) {
  const r = await fetch('api/novels');
  if (!r.ok) throw new Error('request failed (' + r.status + ')');
  const found = await r.json();
  if (!current()) return;

  const file = el('input', { type: 'file', accept: '.epub,application/epub+zip', hidden: true });
  const add = el('button', { type: 'button', textContent: 'Add EPUB' });
  const failure = note('', 'error');
  failure.setAttribute('role', 'alert');
  failure.hidden = true;
  add.onclick = () => file.click();
  file.onchange = async () => {
    const book = file.files[0];
    if (!book) return;
    add.disabled = true;
    add.textContent = 'Adding…';
    failure.hidden = true;
    try {
      const sent = await fetch('api/novels/upload?' + new URLSearchParams({ name: book.name }),
        { method: 'POST', headers: { 'content-type': 'application/epub+zip' }, body: book });
      if (!sent.ok) throw new Error(sent.status === 413 ? 'The book is too large.' : (await sent.json().catch(() => ({}))).error || 'request failed (' + sent.status + ')');
      await novelShelf(current);
    } catch (e) {
      failure.textContent = e.message;
      failure.hidden = false;
      add.disabled = false;
      add.textContent = 'Add EPUB';
      file.value = '';
    }
  };

  const parts = [el('div', { className: 'titlebar' }, el('h1', { textContent: 'Library' }), add, file), tabs('novels'), failure];
  if (found.error) parts.push(note(found.error, 'error'));
  if (found.novels.length) {
    parts.push(el('ul', { className: 'grid' }, ...found.novels.map(novel => {
      const img = el('img', { className: 'cover', alt: '', loading: 'lazy' });
      img.addEventListener('error', () => img.removeAttribute('src'), { once: true });
      // A Manatan book is fetched whole when first opened, so its cover is not asked for here.
      if (novel.key.startsWith('l:')) img.src = 'api/novels/cover?' + new URLSearchParams({ n: novel.key });
      return el('li', {}, el('a', { className: 'tile', href: 'novel?' + new URLSearchParams({ n: novel.key }) },
        img, el('span', { className: 'title', textContent: novel.title })));
    })));
  } else {
    parts.push(empty('No light novels yet', 'Add an EPUB here, or put it in novels/ in the data folder.'));
  }
  main.replaceChildren(...parts);
}
