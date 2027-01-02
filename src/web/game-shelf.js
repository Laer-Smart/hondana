// The games tab of the library. It uses the helpers of library.js, which routes to it.
async function gameShelf(current) {
  const r = await fetch('api/games');
  if (!r.ok) throw new Error('request failed (' + r.status + ')');
  const { games } = await r.json();
  if (!current()) return;

  // No `accept`: phones do not know .gba and would grey the files out.
  const file = el('input', { type: 'file', hidden: true });
  const add = el('button', { type: 'button', textContent: 'Add GBA ROM' });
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

  const parts = [el('div', { className: 'titlebar' }, el('h1', { textContent: 'Library' }), add, file), tabs('games'), failure];
  if (games.length) {
    parts.push(el('ul', { className: 'list' }, ...games.map(game => el('li', {},
      el('a', { href: 'play?' + new URLSearchParams({ g: game.key }) }, el('b', { textContent: game.title }))))));
  } else {
    parts.push(empty('No games yet', 'Add a .gba file of your own here, or put it in games/ in the data folder.'));
  }
  main.replaceChildren(...parts);
}
