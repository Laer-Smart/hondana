// The games tab of the library. It uses the helpers of library.js, which routes to it.
async function gameShelf(current) {
  const r = await fetch('api/games');
  if (!r.ok) throw new Error('request failed (' + r.status + ')');
  const { games } = await r.json();
  if (!current()) return;

  // No `accept`: phones do not know .gba and would grey the files out.
  const file = el('input', { type: 'file', hidden: true });
  const add = el('button', {
    type: 'button',
    className: 'game-add',
    textContent: 'Add GBA ROM'
  });
  const failure = note('', 'error');
  failure.setAttribute('role', 'alert');
  failure.hidden = true;
  add.onclick = () => file.click();
  file.onchange = async () => {
    const rom = file.files[0];
    if (!rom) return;
    add.disabled = true;
    add.textContent = 'Adding…';
    failure.hidden = true;
    try {
      const sent = await fetch('api/games/upload?' + new URLSearchParams({ name: rom.name }),
        { method: 'POST', headers: { 'content-type': 'application/octet-stream' }, body: rom });
      if (!sent.ok) throw new Error(sent.status === 413 ? 'The file is too large: a GBA ROM is 32 MB at most.' : (await sent.json().catch(() => ({}))).error || 'request failed (' + sent.status + ')');
      await gameShelf(current);
    } catch (e) {
      failure.textContent = e.message;
      failure.hidden = false;
      add.disabled = false;
      add.textContent = 'Add GBA ROM';
      file.value = '';
    }
  };

  // Keep a game's label colour stable when the collection changes.
  function colour(key) {
    let hash = 0;
    for (const char of key) {
      hash = (Math.imul(hash, 31) + char.codePointAt(0)) >>> 0;
    }
    return ['blue', 'green', 'yellow', 'red'][hash % 4];
  }

  function fileSize(bytes) {
    if (bytes < 1024) return bytes + ' B';
    if (bytes < 1048576) return Math.round(bytes / 1024) + ' KB';
    return Number((bytes / 1048576).toFixed(1)) + ' MB';
  }

  function cartridge(game) {
    const grip = el('span', { className: 'game-grip' });
    const contacts = el('span', { className: 'game-contacts' });
    grip.setAttribute('aria-hidden', 'true');
    contacts.setAttribute('aria-hidden', 'true');

    const label = el('span', { className: 'game-label' },
      el('span', { className: 'game-format' },
        el('span', { textContent: 'GBA' }),
        el('span', { textContent: fileSize(game.size) })),
      el('b', { className: 'game-name', dir: 'auto', textContent: game.title })
    );

    const status = el('span', {
      className: 'game-save' + (game.saved ? ' has-save' : ''),
      textContent: game.saved ? 'Saved' : 'No save'
    });

    const action = el('span', {
      className: 'game-action',
      textContent: 'Play'
    });

    return el('li', {},
      el('a', {
        className: 'game-cart game-' + colour(game.key),
        href: 'play?' + new URLSearchParams({ g: game.key })
      },
      grip,
      label,
      el('span', { className: 'game-footer' }, status, action),
      contacts)
    );
  }

  const parts = [
    el('div', { className: 'titlebar' },
      el('h1', { textContent: 'Library' }), add, file),
    tabs('games'),
    failure
  ];

  if (games.length) {
    const saved = games.filter(game => game.saved).length;
    const summary = el('div', { className: 'game-summary' },
      el('span', {
        textContent: games.length + (games.length === 1 ? ' game' : ' games')
      }),
      el('span', { textContent: saved + ' with saves' })
    );
    const shelf = el('ul', { className: 'game-shelf' }, ...games.map(cartridge));
    shelf.setAttribute('aria-label', 'Games');
    parts.push(summary, shelf);
  } else {
    parts.push(empty('No games yet', 'Add a .gba file of your own here, or put it in games/ in the data folder.'));
  }
  main.replaceChildren(...parts);
}
