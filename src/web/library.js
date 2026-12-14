// Library, search, chapter list and page reader. The address after # is the view:
// #  #add  #source?s=&q=&p=  #manga?m=  #read?m=&c=
const main = document.getElementById('main');
const reader = document.getElementById('reader');
let visit = 0; // counts views shown, so a slow answer cannot draw over a newer one
let reading = null;
let here = ''; // the address of the view on screen
let before = ''; // and of the one before it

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
const cover = key => 'api/library/cover?' + new URLSearchParams({ m: key });
const pageUrl = (key, chapter, page) => 'api/library/page?' + new URLSearchParams({ m: key, c: chapter, p: page });
const note = (text, extra = '') => el('p', { className: 'note ' + extra, textContent: text });

function tile(manga, badge) {
  const children = [el('img', { src: cover(manga.key), alt: '', loading: 'lazy' }), el('span', { textContent: manga.title })];
  if (badge) children.push(el('b', { textContent: badge }));
  return el('a', { className: 'tile', href: address('manga', { m: manga.key }) }, ...children);
}

async function library(current) {
  const shelf = await api('');
  if (!current()) return;
  const parts = [];
  if (shelf.error) parts.push(note(shelf.error, 'error'));
  if (shelf.suwayomi) parts.push(el('a', { className: 'button', href: '#add', textContent: 'Add manga' }));
  if (shelf.manga.length) parts.push(el('div', { className: 'grid' }, ...shelf.manga.map(m => tile(m, m.unread || ''))));
  else parts.push(note('Nothing here yet. Put folders of pictures or CBZ files in manga/ in the data folder.'));
  if (!shelf.suwayomi && !shelf.manatan) parts.push(note('Set HONDANA_SUWAYOMI to a running Suwayomi-Server to add manga from online sources.'));
  main.replaceChildren(...parts);
}

async function sources(current) {
  const list = await api('/sources');
  if (!current()) return;
  list.sort((a, b) => (a.lang !== 'ja') - (b.lang !== 'ja') || a.name.localeCompare(b.name));
  main.replaceChildren(
    el('h1', { textContent: 'Sources' }),
    ...list.map(s => el('a', { className: 'item', href: address('source', { s: s.id }) },
      el('span', { textContent: s.name }), el('small', { textContent: s.lang }))),
    note('Sources are installed in Suwayomi itself.'));
}

async function search(current, params) {
  const source = params.get('s');
  const query = params.get('q') || '';
  const page = +params.get('p') || 1;
  const input = el('input', { type: 'search', value: query, placeholder: 'Search this source', enterKeyHint: 'search' });
  const form = el('form', { className: 'row' }, input, el('button', { textContent: 'Search' }));
  form.onsubmit = e => {
    e.preventDefault();
    input.blur();
    location.hash = address('source', { s: source, q: input.value });
  };
  const results = el('div', {}, note('Loading…'));
  main.replaceChildren(el('a', { href: '#add', textContent: '‹ Sources' }), form, results);
  const found = await api('/search', { source, query, page });
  if (!current()) return;
  const parts = [el('div', { className: 'grid' }, ...found.manga.map(m => tile(m, m.inLibrary ? '✓' : '')))];
  if (!found.manga.length) parts.push(note('Nothing found.'));
  const turn = (text, p) => el('a', { className: 'button', href: address('source', { s: source, q: query, p }), textContent: text });
  if (page > 1) parts.push(turn('Previous results', page - 1));
  if (found.more) parts.push(turn('More results', page + 1));
  results.replaceChildren(...parts);
}

async function manga(current, params, refresh = false) {
  const key = params.get('m');
  const info = await api('/manga', { key, refresh });
  if (!current()) return;
  const details = el('div', {}, el('h1', { textContent: info.title }));
  if (info.author) details.append(note(info.author));
  const parts = [el('div', { className: 'head' }, el('img', { src: cover(key), alt: '' }), details)];
  const fail = e => main.prepend(note(e.message, 'error'));

  // Carry on with the chapter after the last one finished, or one that is half read.
  const chapters = info.chapters;
  const half = chapters.find(c => !c.read && c.page > 0);
  const last = chapters.reduce((found, c, i) => (c.read ? i : found), -1);
  const next = half || chapters[last + 1] || chapters.find(c => !c.read) || chapters[0];
  if (next) {
    parts.push(el('a', { className: 'button primary', href: address('read', { m: key, c: next.id }),
      textContent: (half || last >= 0 ? 'Continue: ' : 'Start: ') + next.name }));
  }
  if (key.startsWith('s:')) {
    const add = el('button', { textContent: info.inLibrary ? 'Remove from library' : 'Add to library' });
    add.onclick = () => {
      add.disabled = true;
      api('/add', { key, add: !info.inLibrary }).then(() => manga(current, params)).catch(fail);
    };
    const again = el('button', { textContent: 'Refresh' });
    again.onclick = () => {
      again.disabled = true;
      manga(current, params, true).catch(e => { again.disabled = false; fail(e); });
    };
    parts.push(el('div', { className: 'row' }, add, again));
  }
  if (info.description) parts.push(note(info.description));
  parts.push(...chapters.map(c => el('a', { className: c.read ? 'item read' : 'item', href: address('read', { m: key, c: c.id }) },
    el('span', { textContent: c.name }),
    el('small', { textContent: c.read ? 'read' : c.page ? 'page ' + (c.page + 1) : '' }))));
  if (!chapters.length) parts.push(note('No chapters.'));
  main.replaceChildren(...parts);
}

// The reader. Pages run right to left: tap the left side or swipe to the right to go on.
//
// For look-up and OCR, which are not built yet, it sends two events on document:
//   hondana:page  a page is on screen. detail: {key, chapter, page, image, layer}. layer is an
//                 empty element lying exactly over the picture.
//   hondana:tap   the picture was tapped. detail adds x and y, from 0 to 1 across the picture.
//                 Call preventDefault() to keep the tap from turning the page.

async function read(current, params) {
  const key = params.get('m');
  const chapter = params.get('c') || '';
  const back = address('manga', { m: key });
  // Coming from the chapter list, going back there must not add to the history.
  const listed = before === back;
  const link = text => el('a', { href: back, textContent: text, onclick: e => {
    if (!listed) return;
    e.preventDefault();
    history.back();
  } });
  show(el('div', { className: 'message' }, note('Loading…'), link('Back')));
  let info;
  try {
    info = await api('/open', { key, chapter });
  } catch (e) {
    if (current()) show(el('div', { className: 'message' }, note(e.message, 'error'), link('Back')));
    return;
  }
  if (!current()) return;
  if (!info.pages) return show(el('div', { className: 'message' }, note('This chapter has no pages.'), link('Back')));

  const stage = el('div', { className: 'stage' });
  const status = el('div', { className: 'status' });
  const count = el('span', { className: 'count' });
  const slider = el('input', { type: 'range', min: 1, max: info.pages, ariaLabel: 'Page' });
  const top = el('div', { className: 'bar top' },
    link('‹ Back'),
    el('span', { className: 'name', textContent: info.name, title: info.title }),
    count);
  const bottom = el('div', { className: 'bar bottom' }, slider);
  reading = { key, chapter, info, link, stage, status, count, slider, bars: [top, bottom], page: info.page, saving: Promise.resolve() };
  slider.oninput = () => turnTo(slider.value - 1);
  gestures(stage);
  show(stage, status, top, bottom);
  turnTo(info.page);
}

function show(...children) {
  reader.replaceChildren(...children);
  reader.hidden = false;
  document.body.classList.add('viewer');
}

function hideReader() {
  reading = null;
  reader.hidden = true;
  reader.replaceChildren();
  document.body.classList.remove('viewer');
}

function toggleBars() {
  for (const bar of reading.bars) bar.hidden = !bar.hidden;
}

// page runs from 0 to the number of pages; the last of these is the end screen.
function turnTo(page) {
  const at = reading;
  const { info, key, chapter } = at;
  at.page = Math.max(0, Math.min(page, info.pages));
  at.count.textContent = Math.min(at.page + 1, info.pages) + ' / ' + info.pages;
  at.slider.value = at.page + 1;
  at.stage.scrollTo(0, 0);
  if (at.page === info.pages) return end();

  const wanted = at.page;
  const image = new Image();
  image.alt = 'Page ' + (wanted + 1);
  image.draggable = false;
  at.status.textContent = 'Loading…';
  image.onload = () => {
    if (reading !== at || at.page !== wanted) return;
    const layer = el('div', { className: 'layer' });
    at.stage.replaceChildren(el('div', { className: 'page' }, image, layer));
    at.status.textContent = '';
    save(at, wanted);
    document.dispatchEvent(new CustomEvent('hondana:page', { detail: { key, chapter, page: wanted, image, layer } }));
  };
  image.onerror = () => {
    if (reading !== at || at.page !== wanted) return;
    at.status.textContent = '';
    at.stage.replaceChildren(el('div', { className: 'message' }, note('This page did not load.', 'error'),
      el('button', { textContent: 'Try again', onclick: () => turnTo(wanted) })));
  };
  image.src = pageUrl(key, chapter, wanted);
  for (const ahead of [wanted + 1, wanted + 2]) {
    if (ahead < info.pages) new Image().src = pageUrl(key, chapter, ahead);
  }
}

// One save at a time, so an earlier page can never land after a later one.
function save(at, page) {
  const body = { key: at.key, chapter: at.chapter, page, read: page === at.info.pages - 1 };
  at.saving = at.saving.then(() => api('/progress', body)).catch(() => {
    if (reading === at) at.status.textContent = 'Could not save your place.';
  });
}

function end() {
  const { info, stage, status, link, key } = reading;
  status.textContent = '';
  const box = el('div', { className: 'message' }, note('End of ' + info.name));
  if (info.next !== null) box.append(el('button', { className: 'button', textContent: 'Next chapter', onclick: () => goTo(key, info.next) }));
  const chapters = link('Chapters');
  chapters.className = 'button';
  box.append(chapters);
  stage.replaceChildren(box);
}

// Waits for the place to be saved, and keeps the back button leading to the chapter list.
function goTo(key, chapter) {
  reading.saving.then(() => location.replace(address('read', { m: key, c: chapter })));
}

function forward() {
  if (reading.page < reading.info.pages) turnTo(reading.page + 1);
  else if (reading.info.next !== null) goTo(reading.key, reading.info.next);
}

function backward() {
  if (reading.page > 0) turnTo(reading.page - 1);
}

const zoomed = () => (window.visualViewport?.scale || 1) > 1.01;

function gestures(stage) {
  let start = null;
  const touching = new Set();
  const lift = e => touching.delete(e.pointerId);
  stage.addEventListener('pointerdown', e => {
    touching.add(e.pointerId);
    // A second finger means zooming, not turning.
    start = touching.size === 1 && e.button === 0 ? { x: e.clientX, y: e.clientY } : null;
  });
  stage.addEventListener('pointercancel', e => { lift(e); start = null; });
  stage.addEventListener('pointerup', e => {
    lift(e);
    const from = start;
    start = null;
    if (!from || !reading || e.target.closest('button, a')) return;
    const dx = e.clientX - from.x;
    const dy = e.clientY - from.y;
    if (Math.abs(dx) < 10 && Math.abs(dy) < 10) tap(e);
    else if (!zoomed() && Math.abs(dx) > 40 && Math.abs(dx) > Math.abs(dy)) (dx > 0 ? forward : backward)();
  });
}

function tap(e) {
  const image = reading.stage.querySelector('.page img');
  if (image) {
    const box = image.getBoundingClientRect();
    const x = (e.clientX - box.left) / box.width;
    const y = (e.clientY - box.top) / box.height;
    if (x >= 0 && x <= 1 && y >= 0 && y <= 1) {
      const detail = { key: reading.key, chapter: reading.chapter, page: reading.page, image, layer: image.nextSibling, x, y };
      if (!document.dispatchEvent(new CustomEvent('hondana:tap', { detail, cancelable: true }))) return;
    }
  }
  const across = e.clientX / window.innerWidth;
  if (!zoomed() && across < 0.33) forward();
  else if (!zoomed() && across > 0.67) backward();
  else toggleBars();
}

window.visualViewport?.addEventListener('resize', () => reading?.stage.classList.toggle('zoomed', zoomed()));

document.addEventListener('keydown', e => {
  if (!reading || e.metaKey || e.ctrlKey || e.altKey || e.target.tagName === 'INPUT') return;
  if (e.key === 'ArrowLeft' || e.key === ' ') forward();
  else if (e.key === 'ArrowRight') backward();
  else if (e.key === 'Escape') reading.stage.parentNode.querySelector('.bar.top a').click();
  else return;
  e.preventDefault();
});

function route() {
  const id = ++visit;
  // Chapter to chapter replaces the address, so what came before the reader stays what it was.
  if (!(here.startsWith('#read?') && location.hash.startsWith('#read?'))) before = here;
  here = location.hash;
  const current = () => id === visit;
  const [view, query] = location.hash.slice(1).split('?');
  const params = new URLSearchParams(query);
  // A place still being saved is waited for, so the chapter list shows it.
  const saved = reading?.saving || Promise.resolve();
  hideReader();
  if (view !== 'read') main.replaceChildren(note('Loading…'));
  const views = { add: sources, source: search, manga, read };
  saved.then(() => current() && (views[view] || library)(current, params)).catch(e => {
    if (current()) main.replaceChildren(note(e.message, 'error'));
  });
}

addEventListener('hashchange', route);
route();
