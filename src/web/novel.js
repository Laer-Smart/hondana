// The novel reader: novel?n=<key>. Everything from the book is only ever set as text.
const $ = id => document.getElementById(id);
const page = $('page');
const sheet = $('sheet');
const key = new URLSearchParams(location.search).get('n') || '';

let book = null;      // answer of api/novels/book
let chapter = 0;
let blocks = [];      // {node, parts: [[textNode, start]], tokens, asked}
let chosen = null;    // {block, token}
let visit = 0;
let saved = '';
let saving = Promise.resolve();
const collected = new Set();

const settings = { size: 20, vertical: null };
try { Object.assign(settings, JSON.parse(localStorage.getItem('hondana.novel')) || {}); } catch { /* defaults */ }
let guess = true;     // the manga reader's setting
try { guess = JSON.parse(localStorage.getItem('hondana.reader'))?.guess !== false; } catch { /* default */ }
function remember(name, value) {
  settings[name] = value;
  try { localStorage.setItem('hondana.novel', JSON.stringify(settings)); } catch { /* private window */ }
}

function el(tag, props, ...children) {
  const node = document.createElement(tag);
  for (const [name, value] of Object.entries(props || {})) {
    if (name.includes('-') || name === 'role') node.setAttribute(name, value);
    else node[name] = value;
  }
  node.append(...children.filter(c => c !== null && c !== undefined && c !== false));
  return node;
}

async function request(path, body) {
  const options = body && { method: 'POST', keepalive: true, headers: { 'content-type': 'application/json' }, body: JSON.stringify(body) };
  const r = await fetch(path, options);
  if (!r.ok) {
    const text = await r.text();
    let message = text.slice(0, 200);
    try { message = JSON.parse(text).error; } catch { /* plain text */ }
    throw new Error(message || 'request failed (' + r.status + ')');
  }
  return r.status === 204 ? null : r.json();
}
const query = extra => new URLSearchParams({ n: key, c: chapter, ...extra });

let toastTimer = 0;
function toast(text) {
  $('toast').textContent = text;
  $('toast').hidden = false;
  clearTimeout(toastTimer);
  toastTimer = setTimeout(() => { $('toast').hidden = true; }, 2600);
}

// ---------- The text ----------

const vertical = () => settings.vertical ?? book?.vertical ?? false;

function layout() {
  const at = firstShown();
  document.body.classList.toggle('vertical', vertical());
  $('turn').setAttribute('aria-pressed', vertical());
  $('turn').setAttribute('aria-label', vertical() ? 'Show horizontal text' : 'Show vertical text');
  page.style.setProperty('--size', settings.size + 'px');
  goTo(at);
}

// The first paragraph on screen: the place that is kept.
function firstShown() {
  const view = page.getBoundingClientRect();
  const columns = document.body.classList.contains('vertical');
  return blocks.findIndex(b => {
    const r = b.node.getBoundingClientRect();
    return columns ? r.left < view.right - 8 : r.bottom > view.top + 8;
  });
}

function goTo(n) {
  if (n > 0 && blocks[n]) blocks[n].node.scrollIntoView({ block: 'start', inline: 'nearest' });
  else page.scrollTo(0, 0);
}

function draw(data) {
  const text = el('div', { id: 'text' });
  blocks = data.blocks.map(block => {
    if (block.image !== undefined) {
      const img = el('img', { alt: 'Illustration', src: 'api/novels/image?' + query({ i: block.image }) });
      text.append(img);
      return { node: img, parts: [], tokens: [], asked: true };
    }
    const { heading, runs } = block.text;
    const node = el('p', { className: heading ? 'heading' : '' });
    const parts = [];
    let start = 0;
    for (const [base, reading] of runs) {
      const t = document.createTextNode(base);
      parts.push([t, start]);
      start += base.length;
      node.append(reading ? el('ruby', {}, t, el('rt', { textContent: reading })) : t);
    }
    text.append(node);
    return { node, parts, tokens: null, asked: false };
  });
  if (!blocks.length) text.append(el('p', { className: 'state', textContent: 'Nothing to read in this part.' }));
  const ends = el('div', { className: 'ends' });
  if (chapter + 1 < book.chapters.length) ends.append(el('button', { type: 'button', textContent: 'Next chapter', onclick: () => show(chapter + 1) }));
  if (chapter > 0) ends.append(el('button', { type: 'button', textContent: 'Previous chapter', onclick: () => show(chapter - 1) }));
  text.append(ends);
  page.replaceChildren(text);
}

async function show(to, block = 0) {
  const mine = ++visit;
  close();
  chapter = to;
  blocks = [];
  wanted.clear();
  watcher.disconnect();
  $('chapters').value = to;
  page.replaceChildren(el('p', { className: 'state', textContent: 'Opening…' }));
  let data;
  try {
    data = await request('api/novels/chapter?' + query({}));
  } catch (e) {
    if (mine === visit) failed(e.message, () => show(to, block));
    return;
  }
  if (mine !== visit) return;
  draw(data);
  goTo(block);
  page.focus({ preventScroll: true });
  for (const b of blocks) if (!b.asked) watcher.observe(b.node);
  keepPlace(block);
  paint();
}

function failed(message, again) {
  page.replaceChildren(el('div', { className: 'state' }, el('p', { textContent: message }),
    el('button', { type: 'button', textContent: 'Try again', onclick: again })));
}

function keepPlace(block = firstShown()) {
  if (block < 0) return;
  const body = { n: key, c: chapter, b: block };
  const text = JSON.stringify(body);
  if (text === saved) return;
  saved = text;
  saving = saving.then(() => request('api/novels/position', body)).catch(() => { saved = ''; toast('Could not save your place.'); });
}
let scrolled = 0;
page.addEventListener('scroll', () => {
  clearTimeout(scrolled);
  scrolled = setTimeout(() => { if (blocks.length) keepPlace(); }, 400);
}, { passive: true });
document.addEventListener('visibilitychange', () => { if (document.hidden && blocks.length) keepPlace(); });

// ---------- Words ----------

// Paragraphs are cut into words as they come near the screen.
const wanted = new Set();
let asking = 0;
const watcher = new IntersectionObserver(entries => {
  for (const e of entries) {
    const n = blocks.findIndex(b => b.node === e.target);
    if (n < 0 || !e.isIntersecting || blocks[n].asked) continue;
    blocks[n].asked = true;
    wanted.add(n);
  }
  clearTimeout(asking);
  asking = setTimeout(ask, 80);
}, { rootMargin: '600px' });

async function ask() {
  const mine = visit;
  const numbers = [...wanted].sort((a, b) => a - b);
  wanted.clear();
  for (let i = 0; i < numbers.length && mine === visit; i += 30) {
    const some = numbers.slice(i, i + 30);
    try {
      const answer = await request('api/novels/words?' + query({ b: some.join(',') }));
      if (mine !== visit) return;
      for (const [n, tokens] of Object.entries(answer.blocks)) {
        let start = 0;
        blocks[n].tokens = tokens.map(t => ({ ...t, start, end: (start += t.text.length) }));
      }
      paint();
    } catch {
      if (mine === visit) for (const n of some) blocks[n].asked = false;
    }
  }
}

// Where a character of a paragraph is in the page, furigana not counted.
function spot(block, offset, end) {
  const parts = blocks[block].parts;
  let i = parts.length - 1;
  while (i > 0 && (parts[i][1] > offset || (end && parts[i][1] === offset))) i--;
  return [parts[i][0], offset - parts[i][1]];
}

function range(block, from, to) {
  const r = document.createRange();
  r.setStart(...spot(block, from, false));
  r.setEnd(...spot(block, to, true));
  return r;
}

const wordKey = t => (t.term || t.text) + '\n' + (t.reading || '');
const STATUS = { new: 'New', learning: 'Learning', known: 'Known', ignored: 'Ignored' };

function paint() {
  if (!window.CSS?.highlights) return;
  const marks = { new: [], learning: [], on: [] };
  blocks.forEach((b, n) => {
    b.tokens?.forEach((t, i) => {
      const on = chosen && chosen.block === n && chosen.token === i;
      const name = on ? 'on' : t.status;
      if (marks[name]) marks[name].push(range(n, t.start, t.end));
    });
  });
  for (const [name, ranges] of Object.entries(marks)) {
    const highlight = new Highlight(...ranges);
    if (name === 'on') highlight.priority = 1;
    CSS.highlights.set(name, highlight);
  }
}

function setStatus(word, status) {
  for (const b of blocks) for (const t of b.tokens || []) {
    if (t.status !== null && wordKey(t) === word) t.status = status;
  }
  paint();
}

// The word under a point, only if the point is really on one of its characters.
function wordAt(x, y) {
  let node, offset;
  if (document.caretPositionFromPoint) {
    const at = document.caretPositionFromPoint(x, y);
    [node, offset] = [at?.offsetNode, at?.offset];
  } else {
    const at = document.caretRangeFromPoint?.(x, y);
    [node, offset] = [at?.startContainer, at?.startOffset];
  }
  if (node?.nodeType !== Node.TEXT_NODE) return null;
  const block = blocks.findIndex(b => b.parts.some(p => p[0] === node));
  if (block < 0 || !blocks[block].tokens) return null;
  // The caret may sit on either side of the character that was touched.
  const hit = [offset, offset - 1].find(at => {
    if (at < 0 || at >= node.length) return false;
    const r = document.createRange();
    r.setStart(node, at);
    r.setEnd(node, at + 1);
    return [...r.getClientRects()].some(box => x >= box.left - 3 && x <= box.right + 3 && y >= box.top - 3 && y <= box.bottom + 3);
  });
  if (hit === undefined) return null;
  const at = blocks[block].parts.find(p => p[0] === node)[1] + hit;
  const token = blocks[block].tokens.findIndex(t => at >= t.start && at < t.end);
  return token < 0 || !blocks[block].tokens[token].term ? null : { block, token };
}

page.addEventListener('click', e => {
  if (e.target.closest('button') || String(getSelection())) return;
  const found = wordAt(e.clientX, e.clientY);
  if (found) open(found);
  else close();
});

// ---------- The card ----------

function open(found) {
  chosen = found;
  drawCard();
  sheet.hidden = false;
  document.body.classList.add('open');
  paint();
  sheet.focus({ preventScroll: true });
  requestAnimationFrame(() => {
    if (!chosen || vertical() || innerWidth >= 900) return;
    const t = blocks[chosen.block].tokens[chosen.token];
    const r = range(chosen.block, t.start, t.end).getBoundingClientRect();
    if (r.bottom > sheet.getBoundingClientRect().top - 8) page.scrollBy(0, r.top - page.getBoundingClientRect().top - 40);
  });
}

function close() {
  if (sheet.hidden) return;
  sheet.hidden = true;
  sheet.replaceChildren();
  chosen = null;
  document.body.classList.remove('open');
  paint();
}

// The paragraph's sentence with the chosen word, for the dictionary.
function sentence() {
  const { block, token } = chosen;
  const tokens = blocks[block].tokens;
  const text = tokens.map(t => t.text).join('');
  const before = text.slice(0, tokens[token].start).split(/(?<=[。！？!?])/);
  const last = /[。！？!?]$/.test(before.at(-1)) ? '' : before.at(-1);
  const after = text.slice(tokens[token].start).match(/^[^。！？!?]*[。！？!?」』]*/)[0];
  return { text: last + after, at: last.length };
}

function drawCard() {
  const t = blocks[chosen.block].tokens[chosen.token];
  const term = t.term || t.text;
  const covered = guess && t.status !== null && t.status !== 'known';
  sheet.setAttribute('aria-label', 'Word: ' + term);
  sheet.className = covered ? 'covered' : '';
  const reveal = () => sheet.classList.remove('covered');
  const title = el('h2', { lang: 'ja', onclick: reveal },
    t.reading && t.reading !== term ? el('ruby', {}, term, el('rt', { textContent: t.reading })) : term);
  const more = el('button', { type: 'button', className: 'more', textContent: 'More from the dictionary' });
  const full = el('div', { lang: 'en' });
  more.onclick = () => { reveal(); more.hidden = true; lookup(full); };
  sheet.replaceChildren(
    el('div', { className: 'head' }, title,
      el('button', { type: 'button', textContent: '♪', 'aria-label': 'Listen', onclick: () => speak(t.reading || term) }),
      el('button', { type: 'button', textContent: '×', 'aria-label': 'Close', onclick: close })),
    el('div', { className: 'body' },
      t.status ? el('span', { className: 'tag ' + t.status, textContent: STATUS[t.status] }) : null,
      term !== t.text ? el('span', { className: 'tag', textContent: 'written ' + t.text }) : null,
      el('button', { type: 'button', className: 'meaning', lang: 'en', onclick: reveal },
        el('span', { textContent: t.gloss || 'No short meaning in your dictionaries.' })),
      more, full));
  if (t.status !== null) sheet.append(actions(t));
}

function actions(t) {
  const kept = collected.has(wordKey(t));
  return el('div', { className: 'acts', lang: 'en' },
    el('button', { type: 'button', textContent: t.status === 'known' ? 'Known ✓' : 'Know it', 'aria-pressed': t.status === 'known', onclick: () => know(t) }),
    el('button', { type: 'button', className: kept ? '' : 'primary', disabled: kept, textContent: kept ? 'Saved ✓' : 'Save', onclick: () => keep(t) }));
}

async function know(t) {
  const word = wordKey(t);
  const status = t.status === 'known' ? 'new' : 'known';
  try {
    const answer = await request('api/read/word', { term: t.term || t.text, reading: t.reading, status });
    setStatus(word, answer.status);
    if (answer.status !== status) toast('This word has a card, so it stays ' + STATUS[answer.status].toLowerCase() + '.');
    if (answer.status === 'known') close();
    else if (chosen) drawCard();
  } catch {
    toast('Could not mark the word. Try again.');
  }
}

async function keep(t) {
  const word = wordKey(t);
  collected.add(word);
  const { block, token } = chosen;
  drawCard();
  try {
    const answer = await request('api/novels/collect', { n: key, c: chapter, b: block, token });
    setStatus(word, answer.status);
    toast(answer.existed ? 'You already had a card for it.' : 'Saved to the Novels deck.');
    if (chosen) drawCard();
  } catch (e) {
    collected.delete(word);
    if (chosen) drawCard();
    toast('Could not save the word: ' + e.message);
  }
}

async function lookup(into) {
  const { text, at } = sentence();
  into.replaceChildren(el('p', { textContent: 'Looking it up…' }));
  try {
    const index = new TextEncoder().encode(text.slice(0, at)).length;
    const { terms } = await request('api/popup-dictionary/lookup?' + new URLSearchParams({ text, index, language: 'japanese' }));
    if (!terms.length) return into.replaceChildren(el('p', { textContent: 'No dictionary entry for this word.' }));
    into.replaceChildren(...terms.slice(0, 8).map(entry));
  } catch {
    into.replaceChildren(el('p', { textContent: 'The dictionary did not answer.' }));
  }
}

function entry(term) {
  const senses = term.glossary.map(g => el('li', {},
    el('small', { textContent: [...g.tags, g.dictionaryName].join(', ') }),
    el('ul', {}, ...[].concat(g.content).map(c => el('li', {}, glossNode(c))))));
  const head = term.furigana.map(([base, reading]) => reading ? el('ruby', {}, base, el('rt', { textContent: reading })) : base);
  return el('section', { className: 'entry' }, el('h3', { lang: 'ja' }, ...head), el('ol', {}, ...senses));
}

function speak(text) {
  if (!window.speechSynthesis) return toast('No Japanese voice on this device.');
  speechSynthesis.cancel();
  const words = new SpeechSynthesisUtterance(text);
  words.lang = 'ja-JP';
  words.rate = .9;
  speechSynthesis.speak(words);
}

// ---------- Opening the book ----------

$('chapters').onchange = e => show(+e.target.value);
$('turn').onclick = () => { remember('vertical', !vertical()); layout(); };
const resize = by => { remember('size', Math.min(30, Math.max(16, settings.size + by))); layout(); };
$('smaller').onclick = () => resize(-2);
$('larger').onclick = () => resize(2);
document.addEventListener('keydown', e => { if (e.key === 'Escape') close(); });
// A mouse wheel only scrolls down, and columns go sideways.
page.addEventListener('wheel', e => {
  if (!vertical() || e.ctrlKey || Math.abs(e.deltaY) <= Math.abs(e.deltaX)) return;
  page.scrollBy(-e.deltaY, 0);
  e.preventDefault();
}, { passive: false });

async function start() {
  page.replaceChildren(el('p', { className: 'state', textContent: 'Opening the book…' }));
  try {
    book = await request('api/novels/book?' + new URLSearchParams({ n: key }));
  } catch (e) {
    return failed(e.message, start);
  }
  document.title = book.title + ' · hondana';
  $('chapters').replaceChildren(...book.chapters.map((name, i) => el('option', { value: i, textContent: name })));
  layout();
  const at = book.position;
  const known = at && at.chapter < book.chapters.length;
  show(known ? at.chapter : 0, known ? at.block : 0);
}
start();
