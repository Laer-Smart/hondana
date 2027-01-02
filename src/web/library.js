// The shelf, search and a manga's page. The address after # is the view:
// #  #add  #extensions  #source?s=&q=&p=  #manga?m=      (#read?m=&c= is the reader's old address)
// #anime  #anime-add  #anime-extensions  #anime-source?s=&q=&p=
// #shorts  #games
const main = document.getElementById('main');
const BATCH = 100; // chapters drawn at a time
let visit = 0; // counts views shown, so a slow answer cannot draw over a newer one
let watcher = null;

function el(tag, props, ...children) {
  const node = Object.assign(document.createElement(tag), props);
  node.append(...children);
  return node;
}

async function api(path, body) {
  const options = body && { method: 'POST', headers: { 'content-type': 'application/json' }, body: JSON.stringify(body) };
  const r = await fetch('api/library' + path, options);
  if (!r.ok) throw new Error((await r.text()) || 'request failed (' + r.status + ')');
  return r.status === 204 ? null : r.json();
}

const address = (view, params) => '#' + view + '?' + new URLSearchParams(params);
const reader = (m, c) => 'read?' + new URLSearchParams({ m, c });
const cover = key => 'api/library/cover?' + new URLSearchParams({ m: key });
const note = (text, extra = '') => el('p', { className: extra || 'note', textContent: text });
const plain = text => text.normalize('NFKC').toLowerCase().replace(/[ァ-ヶ]/g, c => String.fromCharCode(c.charCodeAt(0) - 0x60));
const back = (href, text) => el('a', { className: 'back', href, textContent: '‹ ' + text });
const empty = (title, text) => el('div', { className: 'empty' }, el('b', { textContent: title }), text);
const hidden = node => (node.setAttribute('aria-hidden', 'true'), node);
const status = () => {
  const node = el('p', { className: 'sr' });
  node.setAttribute('role', 'status');
  return node;
};

function picture(key, className = 'cover', lazy = true) {
  const img = el('img', { className, alt: '', loading: lazy ? 'lazy' : 'eager' });
  img.addEventListener('error', () => img.removeAttribute('src'), { once: true });
  img.src = cover(key);
  return img;
}

function tile(manga, badge, said) {
  const link = el('a', { className: 'tile', href: address('manga', { m: manga.key }) },
    picture(manga.key), el('span', { className: 'title', textContent: manga.title }));
  if (badge) {
    link.append(el('span', { className: 'badge' }, hidden(el('span', { textContent: badge })),
      el('span', { className: 'sr', textContent: ' ' + said })));
  }
  return el('li', {}, link);
}

const KINDS = { manga: ['Manga', '#'], novels: ['Light novels', '#novels'], anime: ['Anime', '#anime'], shorts: ['Shorts', '#shorts'], games: ['Games', '#games'] };

// Marks the kind on show, in the sidebar and in the tabs.
function tabs(kind) {
  for (const link of document.querySelectorAll('.lib a[data-kind]')) {
    if (link.dataset.kind === kind) link.setAttribute('aria-current', 'page');
    else link.removeAttribute('aria-current');
  }
  const nav = el('nav', { className: 'tabs', ariaLabel: 'Library' }, ...Object.entries(KINDS).map(([name, [text, href]]) => {
    const link = el('a', { href, textContent: text });
    if (name === kind) link.setAttribute('aria-current', 'page');
    return link;
  }));
  return nav;
}

// As `api`, for /api/anime, whose errors are `{error}`.
async function animeApi(path, body) {
  const options = body && { method: 'POST', headers: { 'content-type': 'application/json' }, body: JSON.stringify(body) };
  const r = await fetch('api/anime' + path, options);
  if (!r.ok) throw new Error((await r.json().catch(() => ({}))).error || 'request failed (' + r.status + ')');
  return r.status === 204 ? null : r.json();
}

const watch = key => 'watch?' + new URLSearchParams({ s: key });

// A series from an online source. Its picture is fetched by hondana, not by this page.
function animeTile(series) {
  const img = el('img', { className: 'cover', alt: '', loading: 'lazy' });
  if (series.cover) {
    img.addEventListener('error', () => img.removeAttribute('src'), { once: true });
    img.src = 'api/anime/cover?' + new URLSearchParams({ s: series.key });
  }
  return el('li', {}, el('a', { className: 'tile', href: watch(series.key) }, img,
    el('span', { className: 'title', textContent: series.title })));
}

async function anime(current) {
  const found = await animeApi('');
  if (!current()) return;
  const head = el('div', { className: 'titlebar' }, el('h1', { textContent: 'Library' }));
  if (found.online) head.append(el('a', { className: 'button', href: '#anime-add', textContent: 'Add anime' }));
  const parts = [head, tabs('anime')];
  if (found.watching.length) {
    parts.push(el('h2', { textContent: 'Watching online' }), el('ul', { className: 'grid' }, ...found.watching.map(animeTile)));
    if (found.series.length) parts.push(el('h2', { textContent: 'Your files' }));
  }
  if (found.series.length) {
    parts.push(el('ul', { className: 'list' }, ...found.series.map(s => el('li', {},
      el('a', { href: watch(s.key) }, el('b', { textContent: s.title }))))));
  } else if (!found.watching.length) {
    parts.push(empty('No anime', 'Put a folder for each series, with MP4 or WebM files and their subtitles, in anime/ in the data folder.'));
  }
  if (!found.online) parts.push(note('Set HONDANA_MIWAYOMI to the address of a miwayomi server to watch anime from online sources.'));
  main.replaceChildren(...parts);
}

async function animeSources(current) {
  const found = await animeApi('/sources');
  if (!current()) return;
  const head = el('div', { className: 'titlebar' }, el('h1', { textContent: 'Anime sources' }),
    el('a', { className: 'button', href: '#anime-extensions', textContent: 'Extensions' }));
  const parts = [back('#anime', 'Anime'), head,
    el('ul', { className: 'list' }, ...found.sources.map(s => el('li', {}, el('a', { href: address('anime-source', { s: s.id }) },
      el('b', { textContent: s.name }), el('span', {}, el('span', { className: 'tag', textContent: s.lang }))))))];
  if (!found.sources.length) parts.push(empty('No sources', 'Install an extension first.'));
  main.replaceChildren(...parts);
}

async function animeSearch(current, params) {
  const source = params.get('s');
  const query = params.get('q') || '';
  const page = +params.get('p') || 1;
  const input = el('input', { type: 'search', value: query, placeholder: 'Search this source', ariaLabel: 'Search this source', enterKeyHint: 'search' });
  const form = el('form', { className: 'search' }, input, el('button', { className: 'primary', textContent: 'Search' }));
  form.onsubmit = e => {
    e.preventDefault();
    input.blur();
    location.hash = address('anime-source', { s: source, q: input.value });
  };
  const results = el('div', {}, note('Asking the source…'));
  results.setAttribute('aria-live', 'polite');
  main.replaceChildren(back('#anime-add', 'Sources'), el('h1', { textContent: query ? 'Search' : 'Popular' }), form, results);
  try {
    const found = await animeApi('/search', { source, query, page });
    if (!current()) return;
    const turn = (text, p) => el('a', { className: 'button', href: address('anime-source', { s: source, q: query, p }), textContent: text });
    const more = el('div', { className: 'more' });
    if (page > 1) more.append(turn('Previous results', page - 1));
    if (found.more) more.append(turn('More results', page + 1));
    results.replaceChildren(found.series.length ? el('ul', { className: 'grid' }, ...found.series.map(animeTile)) : empty('Nothing found', 'Try another title.'), more);
  } catch (e) {
    if (current()) results.replaceChildren(note(e.message, 'error'));
  }
}

// The channels and search terms the Shorts feed is made from.
async function shorts(current) {
  const found = await (await fetch('api/shorts/sources')).json();
  if (!current()) return;
  const head = el('div', { className: 'titlebar' }, el('h1', { textContent: 'Library' }));
  if (found.configured) head.append(el('a', { className: 'button primary', href: 'shorts', textContent: 'Watch Shorts' }));
  const parts = [head, tabs('shorts'),
    note('A feed of Japanese YouTube Shorts, one to a screen: swipe up for the next. Only Japanese videos up to three minutes are kept.')];
  const kind = el('select', { ariaLabel: 'What to add' }, el('option', { value: 'channel', textContent: 'Channel' }), el('option', { value: 'search', textContent: 'Search term' }));
  const input = el('input', { type: 'text', placeholder: '@channel or a search term', ariaLabel: 'Channel or search term', autocomplete: 'off', required: true, lang: 'ja' });
  const failure = note('', 'error');
  failure.setAttribute('role', 'alert');
  failure.hidden = true;
  const form = el('form', { className: 'search' }, kind, input, el('button', { className: 'primary', textContent: 'Add' }));
  const post = (path, body) => fetch('api/shorts' + path, { method: 'POST', headers: { 'content-type': 'application/json' }, body: JSON.stringify(body) })
    .then(async r => {
      if (!r.ok) throw new Error((await r.json().catch(() => ({}))).error || 'request failed (' + r.status + ')');
    });
  const change = (path, body) => post(path, body).then(() => shorts(current)).catch(e => {
    failure.textContent = e.message;
    failure.hidden = false;
  });
  form.onsubmit = e => {
    e.preventDefault();
    change('/sources', { kind: kind.value, value: input.value });
  };
  parts.push(form, failure);
  const names = { channel: 'Channel', search: 'Search' };
  if (found.sources.length) {
    parts.push(el('ul', { className: 'list' }, ...found.sources.map(s => {
      const remove = el('button', { type: 'button', textContent: 'Remove' });
      remove.setAttribute('aria-label', 'Remove ' + s.value);
      remove.onclick = () => change('/sources/remove', { id: s.id });
      return el('li', {}, el('div', { className: 'row' }, el('b', { textContent: s.value, lang: 'ja' }),
        el('span', {}, el('span', { className: 'tag', textContent: names[s.kind] }), remove)));
    })));
  } else {
    parts.push(empty('No sources', 'Add a Japanese channel, such as @name, or a search term, such as 日本語 ショート.'));
  }
  if (!found.configured) parts.push(note('Set HONDANA_SHORTS to the address of the Shorts helper (deploy/shorts.sh) to watch.'));
  main.replaceChildren(...parts);
}

const animeExtensions = current => extensions(current, null, { api: animeApi, back: '#anime-add', draw: animeExtensions });

async function library(current) {
  const shelf = await api('');
  if (!current()) return;
  const head = el('div', { className: 'titlebar' }, el('h1', { textContent: 'Library' }));
  if (shelf.suwayomi) head.append(el('a', { className: 'button', href: '#add', textContent: 'Add manga' }));
  const parts = [head, tabs('manga')];
  if (shelf.error) parts.push(note(shelf.error, 'error'));
  if (shelf.manga.length) {
    const tiles = shelf.manga.map(m => ({ name: plain(m.title), node: tile(m, m.unread || '', m.unread + ' unread') }));
    const input = el('input', { type: 'search', placeholder: 'Filter ' + shelf.manga.length + ' manga', ariaLabel: 'Filter the library', autocomplete: 'off' });
    const none = empty('No match', 'Nothing in the library has that in its title.');
    const found = status();
    none.hidden = true;
    input.oninput = () => {
      const wanted = plain(input.value.trim());
      let count = 0;
      for (const t of tiles) {
        t.node.hidden = !t.name.includes(wanted);
        if (!t.node.hidden) count++;
      }
      none.hidden = count > 0;
      found.textContent = count + ' manga shown';
    };
    parts.push(el('div', { className: 'search' }, input), found, el('ul', { className: 'grid' }, ...tiles.map(t => t.node)), none);
  } else {
    parts.push(empty('Nothing here yet', 'Put folders of pictures or CBZ files in manga/ in the data folder.'));
  }
  if (!shelf.suwayomi) parts.push(note('Set HONDANA_SUWAYOMI to the address of a Suwayomi-Server to add manga from online sources.'));
  main.replaceChildren(...parts);
}

async function sources(current) {
  const found = await api('/sources');
  if (!current()) return;
  const head = el('div', { className: 'titlebar' }, el('h1', { textContent: 'Sources' }));
  if (found.extensions) head.append(el('a', { className: 'button', href: '#extensions', textContent: 'Extensions' }));
  const parts = [back('#', 'Library'), head];
  if (found.error) parts.push(note(found.error, 'error'));
  parts.push(el('ul', { className: 'list' }, ...found.sources.map(s => el('li', {}, el('a', { href: address('source', { s: s.id }) },
    el('b', { textContent: s.name }), el('span', {}, el('span', { className: 'tag', textContent: s.lang }),
      s.nsfw ? el('span', { className: 'tag', textContent: '18+' }) : ''))))));
  if (!found.sources.length) parts.push(empty('No sources', 'Install an extension first.'));
  main.replaceChildren(...parts);
}

async function search(current, params) {
  const source = params.get('s');
  const query = params.get('q') || '';
  const page = +params.get('p') || 1;
  const input = el('input', { type: 'search', value: query, placeholder: 'Search this source', ariaLabel: 'Search this source', enterKeyHint: 'search' });
  const form = el('form', { className: 'search' }, input, el('button', { className: 'primary', textContent: 'Search' }));
  form.onsubmit = e => {
    e.preventDefault();
    input.blur();
    location.hash = address('source', { s: source, q: input.value });
  };
  const results = el('div', {}, note('Loading…'));
  results.setAttribute('aria-live', 'polite');
  main.replaceChildren(back('#add', 'Sources'), el('h1', { textContent: 'Add manga' }), form, results);
  const found = await api('/search', { source, query, page });
  if (!current()) return;
  const parts = [el('ul', { className: 'grid' }, ...found.manga.map(m => tile(m, m.inLibrary ? '✓' : '', 'in your library')))];
  if (!found.manga.length) parts.push(empty('Nothing found', 'Try another title.'));
  const turn = (text, p) => el('a', { className: 'button', href: address('source', { s: source, q: query, p }), textContent: text });
  const more = el('div', { className: 'more' });
  if (page > 1) more.append(turn('Previous results', page - 1));
  if (found.more) more.append(turn('More results', page + 1));
  parts.push(more);
  results.replaceChildren(...parts);
}

// The chapters as a table, drawn a batch at a time as its end comes into view.
function chapterTable(key, chapters, next) {
  let order = chapters;
  let list = chapters;
  let drawn = 0;
  const body = el('tbody');
  const more = el('button', { type: 'button', onclick: () => draw() });
  const sentinel = el('div', { className: 'sentinel' }, more);

  function row(c) {
    const state = c.read ? ['Read', 'green'] : c.page ? ['Page ' + (c.page + 1), 'yellow'] : c === next ? ['Next', 'blue'] : null;
    return el('tr', { className: c.read ? 'read' : c === next ? 'next' : '' },
      el('td', {}, el('a', { href: reader(key, c.id), textContent: c.name })),
      el('td', {}, state ? el('span', { className: 'tag ' + state[1], textContent: state[0] }) : el('span', { className: 'sr', textContent: 'Unread' })));
  }

  function draw() {
    body.append(...list.slice(drawn, drawn + BATCH).map(row));
    drawn = Math.min(drawn + BATCH, list.length);
    sentinel.hidden = drawn >= list.length;
    more.textContent = 'Show more (' + (list.length - drawn) + ' left)';
    // Ask again, in case the end is still in view after this batch.
    watcher.unobserve(sentinel);
    if (!sentinel.hidden) watcher.observe(sentinel);
  }

  watcher = new IntersectionObserver(seen => seen.some(s => s.isIntersecting) && draw(), { rootMargin: '600px' });

  const fill = () => {
    drawn = 0;
    body.replaceChildren();
    draw();
  };
  const filter = el('input', { type: 'search', placeholder: 'Find a chapter', ariaLabel: 'Find a chapter', autocomplete: 'off' });
  const flip = el('button', { type: 'button', textContent: 'Oldest first', title: 'Change the order' });
  const count = status();
  const apply = () => {
    const wanted = plain(filter.value.trim());
    list = wanted ? order.filter(c => plain(c.name).includes(wanted)) : order;
    count.textContent = wanted ? list.length + ' chapters shown' : '';
    fill();
  };
  filter.oninput = apply;
  flip.onclick = () => {
    const newest = order === chapters;
    order = newest ? [...chapters].reverse() : chapters;
    flip.textContent = newest ? 'Newest first' : 'Oldest first';
    apply();
  };
  fill();

  const tools = el('div', { className: 'tools' }, flip);
  if (chapters.length > 12) tools.prepend(filter);
  const heading = text => el('th', { scope: 'col', textContent: text });
  return [tools, count,
    el('table', {}, el('thead', {}, el('tr', {}, heading('Chapter'), heading('State'))), body),
    sentinel];
}

async function manga(current, params, refresh = false) {
  const key = params.get('m');
  const info = await api('/manga', { key, refresh });
  if (!current()) return;
  watcher?.disconnect();
  document.title = info.title + ' · hondana';

  // Carry on with the chapter that is half read, or else the one after the last one finished.
  const chapters = info.chapters;
  const half = chapters.find(c => !c.read && c.page > 0);
  const last = chapters.reduce((found, c, i) => (c.read ? i : found), -1);
  const next = half || chapters[last + 1] || chapters.find(c => !c.read) || chapters[0];
  const read = chapters.filter(c => c.read).length;

  const banner = hidden(el('div', { className: 'banner' }, picture(key, '', false)));
  const properties = el('dl', { className: 'properties' });
  const property = (name, ...value) => properties.append(el('dt', { textContent: name }), el('dd', {}, ...value));
  if (info.author) property('Author', info.author);
  property('Chapters', String(chapters.length));
  if (chapters.length) {
    const left = chapters.length - read;
    property('Unread', left ? el('span', { className: 'tag blue', textContent: String(left) }) : el('span', { className: 'tag green', textContent: 'All read' }));
    const bar = el('progress', { max: chapters.length, value: read });
    bar.setAttribute('aria-label', read + ' of ' + chapters.length + ' chapters read');
    property('Progress', el('div', { className: 'progress' }, bar, el('span', { textContent: Math.floor(100 * read / chapters.length) + '%' })));
  }

  const failure = note('', 'error');
  failure.setAttribute('role', 'alert');
  failure.hidden = true;
  const fail = e => { failure.textContent = e.message; failure.hidden = false; };
  const actions = el('div', { className: 'actions' });
  if (next) {
    const verb = read === chapters.length ? 'Read again: ' : half || last >= 0 ? 'Continue: ' : 'Start: ';
    actions.append(el('a', { className: 'button primary', href: reader(key, next.id), textContent: verb + next.name }));
  }
  if (key.startsWith('s:')) {
    const add = el('button', { type: 'button', textContent: info.inLibrary ? 'Remove from library' : 'Add to library' });
    add.onclick = () => {
      add.disabled = true;
      api('/add', { key, add: !info.inLibrary }).then(() => manga(current, params)).catch(e => { add.disabled = false; fail(e); });
    };
    const again = el('button', { type: 'button', textContent: 'Refresh' });
    again.onclick = () => {
      again.disabled = true;
      manga(current, params, true).catch(e => { again.disabled = false; fail(e); });
    };
    actions.append(add, again);
  }

  const parts = [back('#', 'Library'), picture(key, 'cover poster', false),
    el('h1', { textContent: info.title }), properties, failure, actions];
  if (info.description) {
    const about = el('p', { className: 'about clamped', textContent: info.description });
    parts.push(about);
    if (info.description.length > 160) {
      const all = el('button', { type: 'button', className: 'quiet', textContent: 'More' });
      all.setAttribute('aria-expanded', 'false');
      all.onclick = () => {
        const clamped = about.classList.toggle('clamped');
        all.textContent = clamped ? 'More' : 'Less';
        all.setAttribute('aria-expanded', String(!clamped));
      };
      parts.push(all);
    }
  }
  parts.push(el('h2', { textContent: 'Chapters' }));
  if (chapters.length) parts.push(...chapterTable(key, chapters, next));
  else parts.push(empty('No chapters', 'Nothing to read here yet.'));
  main.replaceChildren(el('div', { className: 'manga-page' }, banner, el('div', { className: 'sheet' }, ...parts)));
}

function route() {
  const id = ++visit;
  const current = () => id === visit;
  const [view, query] = location.hash.slice(1).split('?');
  if (view === 'read') return location.replace('read?' + query);
  const params = new URLSearchParams(query);
  watcher?.disconnect();
  document.title = 'Library · hondana';
  main.replaceChildren(note('Loading…'));
  const views = { add: sources, extensions, source: search, manga, novels: novelShelf, anime, shorts, games: gameShelf,
    'anime-add': animeSources, 'anime-source': animeSearch, 'anime-extensions': animeExtensions };
  (views[view] || library)(current, params).catch(e => {
    if (current()) main.replaceChildren(view?.startsWith('anime') ? back('#anime', 'Anime') : back('#', 'Library'), note(e.message, 'error'));
  });
}

document.querySelector('[data-skip]').addEventListener('click', e => { e.preventDefault(); main.focus(); });
addEventListener('hashchange', () => { scrollTo(0, 0); route(); });
// Coming back from the reader, what has been read has changed.
addEventListener('pageshow', e => e.persisted && route());
route();
