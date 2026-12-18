// The word-tapping reader: see docs/reader.md. The address is read?m=<key>&c=<chapter>[&p=<page>].
// All server text is untrusted and only ever set as text.
const $ = id => document.getElementById(id);
const stage = $('stage');
const slide = $('slide');
const ui = $('ui');
const sheet = $('sheet');
const notes = $('notes');
const slider = $('slider');

const address = new URLSearchParams(location.search);
const key = address.get('m') || '';
const backHref = 'library#manga?' + new URLSearchParams({ m: key });

let chapter = address.get('c') || '';
let info = null;          // answer of api/library/open
let page = 0;             // info.pages is the end of the chapter
let shown = null;         // {index, node, layer, image} of the page on screen
let selected = null;      // {bubble, token} with token null for the whole sentence
let opener = null;        // where focus goes back to when the card closes
let saving = Promise.resolve();   // the place in the chapter, one save at a time
let marking = Promise.resolve();  // words; apart, so that making a card never holds up the place
let visit = 0;
const analysis = new Map();   // page -> {data, promise}
const overrides = new Map();  // word -> status set here, newer than any answer fetched earlier
const collected = new Set();  // words saved in this chapter
const unmarked = new Map();   // what a word was before "Know it", to go back to

const settings = { marks: true, guess: true, zones: true, explain: false };
try { Object.assign(settings, JSON.parse(localStorage.getItem('hondana.reader')) || {}); } catch { /* defaults */ }
function remember(name, value) {
  settings[name] = value;
  try { localStorage.setItem('hondana.reader', JSON.stringify(settings)); } catch { /* private window */ }
}

// ---------- Small helpers ----------

function el(tag, props, ...children) {
  const node = document.createElement(tag);
  for (const [name, value] of Object.entries(props || {})) {
    if (name.includes('-') || name === 'role') node.setAttribute(name, value);
    else node[name] = value;
  }
  node.append(...children.filter(c => c !== null && c !== undefined && c !== false));
  return node;
}

const ICONS = {
  back: ['M15 5l-7 7 7 7'],
  close: ['M6 6l12 12M18 6L6 18'],
  marker: ['M4 20h16', 'M7 16l-1-3 9-9 4 4-9 9z', 'M13 6l4 4'],
  sliders: ['M4 7h9M19 7h1M4 17h1M11 17h9', 'M16 4.5a2.5 2.5 0 110 5 2.5 2.5 0 010-5zM8 14.5a2.5 2.5 0 110 5 2.5 2.5 0 010-5z'],
  sound: ['M4 10v4h3l5 4V6l-5 4z', 'M15.5 9a4 4 0 010 6', 'M18 6.5a8 8 0 010 11'],
  check: ['M5 12.5l4.5 4.5L19 7.5'],
  plus: ['M12 5v14M5 12h14'],
  book: ['M7 4h10v16l-5-3.5L7 20z'],
  down: ['M6 9l6 6 6-6'],
  search: ['M10.5 4a6.5 6.5 0 110 13 6.5 6.5 0 010-13z', 'M15.5 15.5L20 20'],
};
function icon(name) {
  const svg = document.createElementNS('http://www.w3.org/2000/svg', 'svg');
  svg.setAttribute('viewBox', '0 0 24 24');
  svg.setAttribute('aria-hidden', 'true');
  for (const d of ICONS[name]) {
    const path = document.createElementNS('http://www.w3.org/2000/svg', 'path');
    path.setAttribute('d', d);
    svg.append(path);
  }
  return svg;
}

async function request(path, body) {
  const options = body && { method: 'POST', keepalive: true, headers: { 'content-type': 'application/json' }, body: JSON.stringify(body) };
  const r = await fetch(path, options);
  if (!r.ok) throw new Error((await r.text()).slice(0, 200) || 'request failed (' + r.status + ')');
  return r.status === 204 ? null : r.json();
}
const where = extra => new URLSearchParams({ m: key, c: chapter, ...extra });
const pictureUrl = p => 'api/library/page?' + where({ p });
const calm = () => matchMedia('(prefers-reduced-motion: reduce)').matches;
const wide = () => matchMedia('(min-width: 900px)').matches;
const zoomed = () => (window.visualViewport?.scale || 1) > 1.01;

let toastTimer = 0;
function toast(text, good = false, ms = 2600) {
  const node = $('toast');
  node.className = good ? 'good' : '';
  node.replaceChildren(...(good ? [icon('check')] : []), text);
  node.hidden = false;
  clearTimeout(toastTimer);
  toastTimer = setTimeout(() => { node.hidden = true; }, ms);
}

// ---------- Words ----------

const wordKey = t => (t.term || t.text) + '\n' + (t.reading || '');
const isWord = t => /[\p{sc=Hiragana}\p{sc=Katakana}\p{sc=Han}A-Za-z0-9０-９Ａ-Ｚａ-ｚ々]/u.test(t.text);
const marked = status => status === 'new' || status === 'learning';
const STATUS = { new: 'New', learning: 'Learning', known: 'Known', ignored: 'Ignored' };

function* tokens(data) {
  for (const [bubble, b] of (data?.bubbles || []).entries()) {
    for (const [token, t] of b.tokens.entries()) yield { bubble, token, b, t };
  }
}

function count(data) {
  const words = { new: new Set(), learning: new Set(), known: new Set() };
  for (const { t } of tokens(data)) words[t.status]?.add(wordKey(t));
  return { new: words.new.size, learning: words.learning.size, known: words.known.size };
}

function applyOverrides(data) {
  for (const { t } of tokens(data)) {
    const status = overrides.get(wordKey(t));
    if (status && t.status !== null) t.status = status;
  }
}

// Every mark of a word, on every page fetched, changes at once.
function paint(word, status) {
  const before = shown ? count(analysis.get(shown.index)?.data).new : 0;
  overrides.set(word, status);
  for (const { data } of analysis.values()) applyOverrides(data);
  restyle();
  tally();
  if (before > 0 && count(analysis.get(shown?.index)?.data).new === 0) cleared();
}

function cleared() {
  setTimeout(() => {
    if (!shown) return;
    const sheen = el('div', { className: 'sheen' });
    shown.node.append(sheen);
    setTimeout(() => sheen.remove(), 1000);
    toast('Page cleared. No new words left here.', true);
  }, 250);
}

// ---------- Page analysis, fetched ahead ----------

let saidUnavailable = false;

function analyse(index) {
  if (index < 0 || index >= info.pages) return Promise.resolve(null);
  let entry = analysis.get(index);
  if (entry) return entry.promise;
  const map = analysis;
  entry = { data: null };
  entry.promise = request('api/read/page?' + where({ p: index })).then(data => {
    if (data.state !== 'ready') data.bubbles = [];
    applyOverrides(data);
    entry.data = data;
    return data;
  }).catch(() => {
    map.delete(index); // ask again next time
    return null;
  });
  map.set(index, entry);
  return entry.promise;
}

async function prepare(index, mine) {
  const busy = setTimeout(() => $('line').classList.add('busy'), 700);
  const data = await analyse(index);
  clearTimeout(busy);
  if (mine !== visit) return;
  $('line').classList.remove('busy');
  if (data?.state === 'unavailable' && !saidUnavailable) {
    saidUnavailable = true;
    toast('Tapping words is not available here. You can keep reading.', false, 4500);
  }
  if (data && shown?.index === index) {
    drawInk(true);
    tally();
    drawExplain();
    autoExplain(index, mine);
  }
  for (const ahead of [index + 1, index + 2]) {
    if (mine !== visit) return;
    await analyse(ahead);
  }
}

// ---------- The page on screen ----------

const percent = n => (n * 100).toFixed(3) + '%';
function place(node, [x, y, w, h], grow = 0) {
  Object.assign(node.style, { left: percent(x - grow), top: percent(y - grow), width: percent(w + grow * 2), height: percent(h + grow * 2) });
}

function drawInk(fresh) {
  const data = analysis.get(shown.index)?.data;
  if (!data) return;
  const layer = shown.layer;
  layer.replaceChildren();
  layer.classList.toggle('fresh', fresh && !calm());
  let order = 0;
  for (const { bubble, token, b, t } of tokens(data)) {
    if (!isWord(t)) continue;
    t.boxes.forEach((box, i) => {
      // One button for each word; the further boxes of a wrapped word only carry ink.
      const node = i ? el('span', { 'aria-hidden': 'true' }) : el('button', { type: 'button' });
      node.dataset.b = bubble;
      node.dataset.t = token;
      node.dataset.tall = b.vertical ? '1' : '';
      place(node, box);
      node.style.animationDelay = Math.min(order * 14, 320) + 'ms';
      if (!i) {
        node.onclick = e => { if (e.detail === 0) openWord(bubble, token, node); };
      }
      layer.append(node);
    });
    order++;
  }
  restyle();
  if (fresh) setTimeout(() => layer.classList.remove('fresh'), 900);
}

function restyle() {
  if (!shown) return;
  const data = analysis.get(shown.index)?.data;
  if (!data) return;
  for (const node of shown.layer.querySelectorAll('[data-t]')) {
    const t = data.bubbles[node.dataset.b].tokens[node.dataset.t];
    const on = selected && selected.bubble === +node.dataset.b && selected.token === +node.dataset.t;
    node.className = ['ink', node.dataset.tall && 'tall', marked(t.status) && t.status, on && 'on'].filter(Boolean).join(' ');
    if (node.tagName === 'BUTTON') node.setAttribute('aria-label', t.text + (t.status ? ', ' + STATUS[t.status] : ''));
  }
  shown.layer.querySelector('.bubble-on')?.remove();
  if (selected && selected.token === null) {
    const node = el('div', { className: 'bubble-on' });
    place(node, data.bubbles[selected.bubble].box, .006);
    shown.layer.append(node);
  }
}

const STRIP = 2.5; // taller than this many times its width
const inStrip = () => stage.classList.contains('tall-page');

// Scrolls a strip by most of a screen. False when it is already at that end, so the caller turns the page.
function roll(by) {
  const end = by > 0 ? slide.scrollHeight - slide.clientHeight : 0;
  if (!inStrip() || Math.abs(end - slide.scrollTop) < 2) return false;
  slide.scrollTo({ top: slide.scrollTop + by, behavior: calm() ? 'auto' : 'smooth' });
  return true;
}

function fit() {
  if (!shown) return;
  const { naturalWidth: w, naturalHeight: h } = shown.image;
  const margin = wide() ? 20 : 0;
  // A strip (a webtoon page, far taller than wide) is fitted to the width and scrolled, so the
  // print stays readable. Every other page is fitted whole, as before.
  const strip = h > w * STRIP;
  // Where the reader is in the strip, as a share of the picture, so a change of size keeps their place.
  const place = strip && shown.height ? slide.scrollTop / shown.height : null;
  stage.classList.toggle('tall-page', strip);
  const across = Math.min(stage.clientWidth - margin * 2, strip && wide() ? 760 : Infinity);
  const scale = strip ? across / w : Math.min(across / w, (stage.clientHeight - margin * 2) / h);
  shown.node.style.width = w * scale + 'px';
  shown.node.style.height = h * scale + 'px';
  if (place !== null && Math.abs(shown.height - h * scale) > .5) slide.scrollTop = place * h * scale;
  shown.height = h * scale;
}

// On a phone the card covers the bottom of the page: slide the page up so the word stays in view.
function lift() {
  if (!shown) return;
  let up = 0;
  const data = analysis.get(shown.index)?.data;
  if (selected && data && inStrip() && !wide() && !zoomed()) {
    // The strip scrolls, so bring the word above the card instead of sliding the page.
    const b = data.bubbles[selected.bubble];
    const box = selected.token === null ? b.box : b.tokens[selected.token].boxes[0] || b.box;
    const r = shown.image.getBoundingClientRect(), s = stage.getBoundingClientRect();
    // Room below the end of the strip, so that the last words can rise above the card.
    slide.style.paddingBottom = sheet.offsetHeight + 'px';
    const low = r.top + (box[1] + box[3]) * r.height - s.top;
    const free = stage.clientHeight - sheet.offsetHeight - 20;
    if (low > free) slide.scrollBy({ top: low - free });
  }
  else if (selected && data && !wide() && !zoomed()) {
    const b = data.bubbles[selected.bubble];
    const box = selected.token === null ? b.box : b.tokens[selected.token].boxes[0] || b.box;
    const height = shown.node.offsetHeight;
    const top = (stage.clientHeight - height) / 2;
    const bottom = top + (box[1] + box[3]) * height;
    const free = stage.clientHeight - sheet.offsetHeight - 20;
    up = Math.min(0, Math.max(free - bottom, 12 - (top + box[1] * height)));
  }
  if (!(selected && inStrip() && !wide())) slide.style.paddingBottom = '';
  shown.node.style.translate = '0 ' + up + 'px';
}

new ResizeObserver(() => { fit(); lift(); }).observe(stage);

function turnTo(to, direction = 0) {
  if (!info) return;
  const target = Math.max(0, Math.min(to, info.pages));
  closeSheet(false);
  opener = null;
  const mine = ++visit;
  page = target;
  notes.hidden = true;
  chromeState();
  if (page === info.pages) return finish(mine);

  const image = new Image();
  image.alt = 'Page ' + (page + 1);
  image.draggable = false;
  const loading = setTimeout(() => {
    if (mine !== visit) return;
    shown = null;
    stage.classList.remove('tall-page');
    slide.style.transform = '';
    slide.replaceChildren(el('div', { className: 'message' }, el('p', { textContent: 'Loading the page…' })));
  }, 350);
  image.onload = () => {
    clearTimeout(loading);
    if (mine !== visit) return;
    const layer = el('div', { className: 'layer' });
    const node = el('div', { className: 'page' + (direction ? ' arrive' : '') + (direction < 0 ? ' back' : '') }, image, layer);
    shown = { index: target, node, layer, image };
    slide.style.transition = '';
    slide.style.transform = '';
    slide.replaceChildren(node);
    fit();
    // A strip opens at its top, or at its end when coming back to it.
    slide.scrollTop = inStrip() && direction < 0 ? slide.scrollHeight : 0;
    if (analysis.get(target)?.data) drawInk(false);
    tally();
    drawExplain();
    prepare(target, mine);
    save(target);
    seen(target, mine);
  };
  image.onerror = () => {
    clearTimeout(loading);
    if (mine !== visit) return;
    shown = null;
    stage.classList.remove('tall-page');
    slide.style.transform = '';
    slide.replaceChildren(el('div', { className: 'message' },
      el('p', { textContent: 'This page did not load.' }),
      el('button', { type: 'button', className: 'big', textContent: 'Try again', onclick: () => turnTo(target) })));
  };
  image.src = pictureUrl(target);
  for (const near of [target + 1, target + 2, target - 1]) {
    if (near >= 0 && near < info.pages) new Image().src = pictureUrl(near);
  }
}

const forward = () => {
  if (!info) return;
  if (page < info.pages) turnTo(page + 1, 1);
  else if (info.next !== null) openChapter(info.next);
};
const backward = () => { if (page > 0) turnTo(page - 1, -1); };

// One save at a time, so an earlier page can never land after a later one.
function save(index) {
  const body = { key, chapter, page: index, read: index === info.pages - 1 };
  remind(where({ p: index }));
  saving = saving.then(() => request('api/library/progress', body)).catch(() => toast('Could not save your place.'));
}

// The address follows, so a reload comes back here. Safari refuses very frequent changes.
function remind(query) {
  try { history.replaceState(null, '', 'read?' + query); } catch { /* the next one will do */ }
}

// A page counts as read once it has really been on screen.
function seen(index, mine) {
  const body = { m: key, c: chapter, p: index, title: info.title, chapter: info.name };
  setTimeout(function check() {
    if (mine !== visit) return;
    if (document.hidden) return setTimeout(check, 1500);
    saving = saving.then(() => request('api/read/seen', body)).catch(() => {});
  }, 1500);
}

// ---------- Chrome ----------

function chromeState() {
  if (!info) return;
  const at = Math.min(page + 1, info.pages);
  $('count').textContent = at + ' / ' + info.pages;
  slider.value = at;
  $('line').firstChild.style.width = (at / info.pages) * 100 + '%';
  tally();
  drawExplain();
}

function tally() {
  const data = shown && analysis.get(shown.index)?.data;
  const node = $('tally');
  if (!data || data.state !== 'ready') return node.replaceChildren();
  const n = count(data);
  if (!n.new && !n.learning) return node.replaceChildren(n.known ? 'You know every word on this page.' : 'No words on this page.');
  node.replaceChildren(
    n.new ? el('span', { className: 'tag new', textContent: n.new + ' new' }) : '',
    n.learning ? el('span', { className: 'tag learning', textContent: n.learning + ' learning' }) : '',
    'on this page');
}

function showBars(on) {
  $('top').hidden = $('bottom').hidden = !on;
  if (!on) toggleSettings(false);
  document.body.classList.toggle('chrome', on);
}

function toggleSettings(on = $('settings').hidden) {
  $('settings').hidden = !on;
  $('gear').setAttribute('aria-expanded', on);
}

function applySettings() {
  document.body.classList.toggle('no-marks', !settings.marks);
  $('marks').setAttribute('aria-pressed', settings.marks);
  const option = (name, label, hint) => el('button', {
    type: 'button', className: 'option', role: 'switch', 'aria-checked': settings[name],
    onclick: () => {
      remember(name, !settings[name]);
      applySettings();
      if (name === 'explain' && shown) autoExplain(shown.index, visit);
      $('settings').querySelector('[data-name="' + name + '"]').focus();
    },
  }, el('span', {}, label, el('small', { textContent: hint })), el('span', { className: 'switch' }));
  const list = [
    ['marks', 'Highlighter marks', 'Blue is new, yellow is learning'],
    ['guess', 'Guess first', 'Cover reading and meaning until tapped'],
    ['zones', 'Tap edges to turn', 'Left goes on, right goes back'],
    ['explain', 'Explain pages as I read', 'Uses your Claude plan, about 30 s a page'],
  ].map(([name, label, hint]) => {
    const node = option(name, label, hint);
    node.dataset.name = name;
    return node;
  });
  $('settings').replaceChildren(...list, el('button', { type: 'button', className: 'option', textContent: 'Keyboard shortcuts', onclick: showKeys }));
}

function showKeys() {
  toggleSettings(false);
  const box = $('keys');
  const rows = [
    [['←', 'Space'], 'Next page'], [['→'], 'Previous page'], [['↓', '↑'], 'Scroll a tall page'], [['Tab'], 'Next marked word'],
    [['Enter'], 'Move into the word card'], [['R'], 'Uncover reading and meaning'],
    [['K'], 'Know it'], [['S'], 'Save'], [['L'], 'Listen'], [['Esc'], 'Close'], [['?'], 'This list'],
  ];
  box.replaceChildren(
    el('h2', { id: 'keys-title', textContent: 'Keyboard' }),
    el('dl', {}, ...rows.flatMap(([keys, what]) => [el('dt', {}, ...keys.map(k => el('kbd', { textContent: k }))), el('dd', { textContent: what })])),
    el('button', { type: 'button', className: 'big', textContent: 'Close', onclick: () => box.close() }));
  if (!box.open) box.showModal();
}

// ---------- Explaining a page ----------

let job = null;              // {index, chapter, since}: the one run being waited for
const failures = new Map();  // chapter and page -> why it could not be explained
const jobKey = index => chapter + '\n' + index;
const dataOf = index => analysis.get(index)?.data;

async function explain(index, auto = false) {
  if (job) {
    if (!auto && !(job.index === index && job.chapter === chapter)) toast('Another page is being explained. Try again soon.');
    return;
  }
  const mine = job = { index, chapter, since: Date.now() };
  failures.delete(jobKey(index));
  drawExplain();
  redrawSheet();
  let state;
  try {
    ({ state } = await request('api/read/explain', { m: key, c: mine.chapter, p: index, title: info.title }));
  } catch {
    return finishJob(mine, 'The page could not be explained. Try again.', auto);
  }
  if (state === 'busy') {
    job = null;
    drawExplain();
    redrawSheet();
    if (!auto) return toast('Another page is being explained. Try again soon.');
    const at = visit;
    return void setTimeout(() => autoExplain(index, at), 5000);
  }
  let misses = 0;
  const poll = async () => {
    let answer;
    try {
      answer = await request('api/read/explain?' + new URLSearchParams({ m: key, c: mine.chapter, p: index }));
      misses = 0;
    } catch {
      if (++misses > 4) return finishJob(mine, 'Lost touch with the server.', auto);
    }
    if (!answer || answer.state === 'working') {
      drawExplain();
      return void setTimeout(poll, 2000);
    }
    finishJob(mine, answer.state === 'done' ? null : answer.error || 'The page could not be explained.', auto);
  };
  if (state === 'done') finishJob(mine, null, auto);
  else setTimeout(poll, 1000);
}

async function finishJob(mine, error, auto) {
  if (error) failures.set(mine.chapter + '\n' + mine.index, error);
  if (!error && mine.chapter === chapter) await reload(mine.index);
  job = null;
  drawExplain();
  redrawSheet();
  if (error) toast(error, false, 4500);
  else if (!auto) toast('Page ' + (mine.index + 1) + ' is explained.', true);
  // The reader may have gone on while this one ran.
  if (shown) autoExplain(shown.index, visit);
}

// Only the page being looked at, after a moment on it, so that flicking through costs nothing.
function autoExplain(index, mine) {
  if (!settings.explain) return;
  setTimeout(() => {
    const data = dataOf(index);
    if (mine !== visit || shown?.index !== index || document.hidden || !settings.explain) return;
    if (job || failures.has(jobKey(index)) || !data?.bubbles.length || data.summary !== null) return;
    explain(index, true);
  }, 1500);
}

// The page again, now with what the agent said. The old answer serves until the new one is here.
async function reload(index) {
  const map = analysis;
  const data = await request('api/read/page?' + where({ p: index })).catch(() => null);
  if (!data || map !== analysis || !map.has(index)) return;
  if (data.state !== 'ready') data.bubbles = [];
  applyOverrides(data);
  const before = map.get(index).data;
  map.set(index, { data, promise: Promise.resolve(data) });
  if (shown?.index !== index) return;
  if (selected && selected.token !== null) {
    const text = before?.bubbles[selected.bubble]?.tokens[selected.token]?.text;
    const at = data.bubbles[selected.bubble]?.tokens.findIndex(t => t.text === text && t.term) ?? -1;
    selected.token = at < 0 ? null : at;
  }
  if (selected && !data.bubbles[selected.bubble]) closeSheet(false);
  drawInk(false);
  tally();
}

function explainButton(index) {
  const running = job && job.index === index && job.chapter === chapter;
  const node = el('button', { type: 'button', className: 'more explain', disabled: !!running },
    running ? 'Explaining… ' + Math.round((Date.now() - job.since) / 1000) + ' s' : 'Explain this page');
  node.onclick = () => explain(index);
  return node;
}

// The line in the bottom bar, and the thin progress line that shows with the bars away.
function drawExplain() {
  $('line').classList.toggle('working', !!job);
  const node = $('explain');
  const data = shown && dataOf(shown.index);
  if (!data || data.state !== 'ready' || !data.bubbles.length || page !== shown.index) return node.replaceChildren();
  if (data.summary !== null) {
    if (node.dataset.page !== jobKey(shown.index) || !node.querySelector('details')) {
      node.replaceChildren(fold('What happens on this page', el('p', { textContent: data.summary })));
    }
  } else if (job && job.index !== shown.index) {
    node.replaceChildren(el('p', { className: 'note', textContent: 'Explaining page ' + (job.index + 1) + '…' }));
  } else {
    const failed = failures.get(jobKey(shown.index));
    node.replaceChildren(failed ? el('p', { className: 'note', textContent: failed }) : '', explainButton(shown.index));
  }
  node.dataset.page = jobKey(shown.index);
}

const fold = (title, ...body) => el('details', { className: 'fold' }, el('summary', { textContent: title }), ...body);

// What goes with a bubble: its translation and grammar, folded, and its own card.
function bubbleExtras(b, wholeButton) {
  const e = b.explained;
  const save = el('button', { type: 'button', className: 'more', id: 'save-sentence', disabled: b.saved },
    icon(b.saved ? 'check' : 'plus'), b.saved ? 'In deck' : 'Sentence card');
  save.onclick = () => saveSentence(b, selected.bubble);
  return el('div', { className: 'extras' },
    e?.meaning ? fold('Translation', el('p', { textContent: e.meaning })) : null,
    e?.grammar.length ? fold('Grammar', el('dl', {}, ...e.grammar.flatMap(g => [el('dt', { lang: 'ja', textContent: g.pattern }), el('dd', { textContent: g.note })]))) : null,
    e?.corrected ? el('p', { className: 'note', textContent: 'The text was corrected from the scan.' }) : null,
    el('div', { className: 'bubble-acts' }, save,
      wholeButton ? el('button', { type: 'button', className: 'more', textContent: 'Whole bubble', onclick: () => openWord(selected.bubble, null) }) : null,
      dataOf(shown.index)?.summary === null ? explainButton(shown.index) : null));
}

function saveSentence(b, bubble) {
  if (b.saved) return;
  const index = shown.index;
  const body = { m: key, c: chapter, p: index, bubble, text: b.text };
  b.saved = true;
  redrawExtras();
  marking = marking.then(() => request('api/read/sentence', body)).then(answer => {
    if (answer.existed) toast('You already had a card for this sentence.');
  }).catch(() => {
    b.saved = false;
    redrawExtras();
    toast('Could not save the sentence. Try again.');
  });
}

// Redraws what is under the sentence and leaves open folds open.
function redrawExtras() {
  const node = sheet.querySelector('.extras');
  if (!selected || !node) return;
  const open = [...node.querySelectorAll('details')].map(d => d.open);
  const next = bubbleExtras(dataOf(shown.index).bubbles[selected.bubble], selected.token !== null);
  next.querySelectorAll('details').forEach((d, i) => { d.open = !!open[i]; });
  node.replaceWith(next);
}

// The whole card again after the page's words changed; only its foot while a run goes on.
let drawn = null; // the bubble data the card was drawn from
function redrawSheet() {
  if (!selected || sheet.hidden) return;
  const b = dataOf(shown.index)?.bubbles[selected.bubble];
  if (!b) return;
  if (b === drawn) return redrawExtras();
  drawn = b;
  selected.token === null ? drawSentence(b) : drawWord(b, selected.token);
  restyle();
  requestAnimationFrame(lift);
}

// ---------- The peek card ----------

function openWord(bubble, token, from) {
  const data = shown && analysis.get(shown.index)?.data;
  if (!data) return;
  const fresh = sheet.hidden;
  if (from) opener = from;
  selected = { bubble, token };
  toggleSettings(false);
  showBars(false);
  $('toast').hidden = true;
  sheet.classList.remove('tall', 'settle');
  sheet.style.transform = '';
  drawn = data.bubbles[bubble];
  token === null ? drawSentence(drawn) : drawWord(drawn, token);
  sheet.hidden = false;
  document.body.classList.add('panel-open');
  restyle();
  requestAnimationFrame(lift);
  if (fresh || !sheet.contains(document.activeElement)) sheet.focus({ preventScroll: true });
}

function closeSheet(restore = true) {
  if (sheet.hidden) return;
  const back = sheet.contains(document.activeElement) ? opener : null;
  sheet.hidden = true;
  sheet.replaceChildren();
  selected = null;
  document.body.classList.remove('panel-open');
  restyle();
  lift();
  if (restore && back?.isConnected) back.focus({ preventScroll: true });
}

// Furigana over the kanji only: kana the word and its reading share at either end stay bare.
function ruby(word, reading) {
  if (!reading || reading === word || !/\p{sc=Han}/u.test(word)) return [word];
  let head = 0, tail = 0;
  while (head < word.length && word[head] === reading[head] && !/\p{sc=Han}/u.test(word[head])) head++;
  while (tail < word.length - head && word.at(-1 - tail) === reading.at(-1 - tail) && !/\p{sc=Han}/u.test(word.at(-1 - tail))) tail++;
  const base = word.slice(head, word.length - tail);
  const over = reading.slice(head, reading.length - tail);
  return [word.slice(0, head), el('ruby', {}, base, el('rt', { textContent: over })), word.slice(word.length - tail)];
}

function furigana(t) {
  if (t.ruby.map(c => c[0]).join('') !== t.text) return [t.text];
  return t.ruby.map(([base, over]) => over && over !== base ? el('ruby', {}, base, el('rt', { textContent: over })) : base);
}

function sentence(b, current) {
  const line = el('p', { lang: 'ja' });
  let cursor = 0;
  b.tokens.forEach((t, i) => {
    const at = b.text.indexOf(t.text, cursor);
    if (at < 0) return;
    if (at > cursor) line.append(b.text.slice(cursor, at));
    cursor = at + t.text.length;
    if (!isWord(t)) return line.append(...furigana(t));
    const veiled = settings.guess && t.status !== null && t.status !== 'known';
    const word = el('button', {
      type: 'button', className: ['say', marked(t.status) && t.status, veiled && 'veiled'].filter(Boolean).join(' '),
      onclick: () => openWord(selected.bubble, i),
    }, ...furigana(t));
    if (i === current) word.setAttribute('aria-current', 'true');
    line.append(word);
  });
  line.append(b.text.slice(cursor));
  return el('div', { className: 'sentence' }, line, listenButton(null, 'Listen to the sentence'));
}

function listenButton(token, label) {
  const node = el('button', { type: 'button', className: 'icon', 'aria-label': label, title: label }, icon('sound'));
  node.onclick = () => listen(token);
  return node;
}

const closeButton = () => el('button', { type: 'button', className: 'icon', 'aria-label': 'Close', onclick: () => closeSheet() }, icon('close'));

function grip() {
  const node = el('button', { type: 'button', className: 'grip', 'aria-label': 'Expand or shrink the card' });
  node.onclick = () => { sheet.classList.toggle('tall'); requestAnimationFrame(lift); };
  return node;
}

function drawSentence(b) {
  sheet.setAttribute('aria-label', 'Sentence');
  sheet.classList.remove('covered');
  const listed = new Set();
  const rows = b.tokens.map((t, i) => {
    if (t.status === null || listed.has(wordKey(t))) return null;
    listed.add(wordKey(t));
    return el('li', {}, el('button', { type: 'button', onclick: () => openWord(selected.bubble, i) },
      el('span', { className: 'jp', lang: 'ja', textContent: t.term || t.text }),
      el('span', { className: 'en', textContent: settings.guess && t.status !== 'known' ? '' : t.here || t.gloss || '' }),
      el('span', { className: 'tag ' + t.status, textContent: STATUS[t.status] })));
  }).filter(Boolean);
  const line = sentence(b, -1);
  let readings = null;
  if (line.querySelector('.veiled rt')) {
    readings = el('button', { type: 'button', className: 'more', textContent: 'Show readings' });
    readings.onclick = () => {
      for (const word of line.querySelectorAll('.veiled')) word.classList.remove('veiled');
      readings.remove();
    };
  }
  const who = [b.explained?.speaker, b.explained?.kind].filter(Boolean).join(' · ');
  sheet.replaceChildren(grip(),
    el('div', { className: 'head' }, el('h2', { className: 'subject', textContent: who || 'In this bubble' }), closeButton()),
    el('div', { className: 'body' }, line, readings, bubbleExtras(b, false), rows.length ? el('ul', { className: 'rows' }, ...rows) : null));
}

function drawWord(b, i) {
  const t = b.tokens[i];
  const term = t.term || t.text;
  sheet.setAttribute('aria-label', 'Word: ' + term);
  const covered = settings.guess && t.status !== null && t.status !== 'known';
  sheet.classList.toggle('covered', covered);

  const meaning = el('button', { type: 'button', className: 'meaning', onclick: reveal },
    el('span', {}, t.here || t.gloss || (t.term ? '' : 'Not in your dictionaries.'),
      t.here && t.gloss && t.here !== t.gloss ? el('small', { textContent: t.gloss }) : null),
    el('b', { textContent: 'Show meaning' }));
  if (covered) meaning.setAttribute('aria-label', 'Show reading and meaning');
  meaning.querySelector('span').setAttribute('aria-hidden', covered);

  const meta = el('div', { className: 'meta' },
    t.status ? el('span', { className: 'tag ' + t.status, textContent: STATUS[t.status] }) : null,
    term !== t.text ? el('span', {}, 'written ', el('span', { lang: 'ja', textContent: t.text })) : null);

  const full = el('div', { hidden: true });
  const more = el('button', { type: 'button', className: 'more', 'aria-expanded': 'false' }, 'More', icon('down'));
  more.onclick = () => {
    const open = full.hidden;
    full.hidden = !open;
    more.setAttribute('aria-expanded', open);
    if (!open) return;
    reveal();
    sheet.classList.add('tall');
    requestAnimationFrame(lift);
    if (!full.childNodes.length) dictionary(full, b, i);
  };

  sheet.replaceChildren(grip(),
    el('div', { className: 'head' },
      el('h2', { className: 'word', lang: 'ja' }, ...ruby(term, t.reading)),
      listenButton(i, 'Listen to the word'), closeButton()),
    el('div', { className: 'body' }, meta, meaning, sentence(b, i), bubbleExtras(b, true), more, full),
    t.status === null ? null : actions(t));
  // A word in kana has no furigana to cover, its meaning still is.
  sheet.querySelector('.word').onclick = reveal;
}

function actions(t) {
  const word = wordKey(t);
  const known = el('button', { type: 'button', id: 'know', className: 'big' + (t.status === 'known' ? ' done' : ''), 'aria-pressed': t.status === 'known', onclick: know },
    icon('check'), t.status === 'known' ? 'Known' : 'Know it');
  const saved = collected.has(word);
  const keep = el('button', { type: 'button', id: 'save', className: 'big ' + (saved ? 'saved' : t.status === 'known' ? '' : 'primary'), disabled: saved, onclick: collect },
    icon(saved ? 'check' : 'plus'), saved ? 'Saved' : 'Save');
  return el('div', { className: 'acts' }, known, keep);
}

function reveal() {
  if (!sheet.classList.contains('covered')) return;
  sheet.classList.remove('covered');
  sheet.querySelector('.say[aria-current]')?.classList.remove('veiled');
  const meaning = sheet.querySelector('.meaning');
  meaning.removeAttribute('aria-label');
  meaning.querySelector('span').setAttribute('aria-hidden', 'false');
}

const bytes = new TextEncoder();
async function dictionary(into, b, i) {
  let cursor = 0, at = 0;
  for (let n = 0; n <= i; n++) {
    const found = b.text.indexOf(b.tokens[n].text, cursor);
    if (found < 0) continue;
    at = found;
    cursor = found + b.tokens[n].text.length;
  }
  into.replaceChildren(el('p', { className: 'empty', textContent: 'Looking it up…' }));
  try {
    const query = new URLSearchParams({ text: b.text, index: bytes.encode(b.text.slice(0, at)).length, language: 'japanese' });
    const { terms } = await request('api/popup-dictionary/lookup?' + query);
    if (!terms.length) return into.replaceChildren(el('p', { className: 'empty', textContent: 'No dictionary entry for this word.' }));
    into.replaceChildren(...terms.slice(0, 8).map(entry));
  } catch {
    into.replaceChildren(el('p', { className: 'empty', textContent: 'The dictionary did not answer.' }),
      el('button', { type: 'button', className: 'more', textContent: 'Try again', onclick: () => dictionary(into, b, i) }));
  }
}

function entry(term) {
  const tags = [
    ...term.termTags.map(t => el('span', { className: 'tag', textContent: t.name, title: t.description })),
    ...term.frequencies.map(f => el('span', { className: 'tag', textContent: f.dictionaryName + ' ' + f.displayValue })),
  ];
  const senses = term.glossary.map(g => el('li', {},
    el('small', { textContent: [...g.tags, g.dictionaryName].join(', ') }),
    el('ul', {}, ...[].concat(g.content).map(c => el('li', {}, glossNode(c))))));
  const head = term.furigana.map(([base, reading]) => reading ? el('ruby', {}, base, el('rt', { textContent: reading })) : base);
  return el('section', { className: 'entry' }, el('h3', { lang: 'ja' }, ...head), el('div', {}, ...tags), el('ol', {}, ...senses));
}

// The card can be dragged by its top: down to close, up to open it fully.
function draggable() {
  let drag = null, swallow = false;
  sheet.addEventListener('pointerdown', e => {
    swallow = false;
    if (wide() || !e.target.closest('.grip, .head') || e.target.closest('.icon')) return;
    drag = { y: e.clientY, dy: 0, id: e.pointerId, moved: false };
  });
  sheet.addEventListener('pointermove', e => {
    if (!drag || e.pointerId !== drag.id) return;
    drag.dy = e.clientY - drag.y;
    if (!drag.moved && Math.abs(drag.dy) < 6) return;
    if (!drag.moved) sheet.setPointerCapture(drag.id);
    drag.moved = true;
    sheet.classList.remove('settle');
    sheet.style.transform = 'translateY(' + (drag.dy > 0 ? drag.dy : drag.dy / 4) + 'px)';
  });
  const end = e => {
    if (!drag || e.pointerId !== drag.id) return;
    const { dy, moved } = drag;
    drag = null;
    if (!moved) return;
    swallow = true;
    sheet.classList.add('settle');
    if (dy > 90 && !sheet.classList.contains('tall')) {
      sheet.style.transform = 'translateY(100%)';
      const closing = selected;
      return void setTimeout(() => { if (selected === closing) closeSheet(); }, calm() ? 0 : 220);
    }
    if (dy > 60) sheet.classList.remove('tall');
    if (dy < -40) sheet.classList.add('tall');
    sheet.style.transform = '';
    requestAnimationFrame(lift);
  };
  sheet.addEventListener('pointerup', end);
  sheet.addEventListener('pointercancel', end);
  sheet.addEventListener('click', e => {
    if (!swallow) return;
    swallow = false;
    e.stopPropagation();
    e.preventDefault();
  }, true);
}

// ---------- Know, save, listen ----------

function current() {
  if (!selected || selected.token === null) return null;
  const t = analysis.get(shown.index).data.bubbles[selected.bubble].tokens[selected.token];
  return t.status === null ? null : t;
}

function redrawActions(t) {
  const meta = sheet.querySelector('.meta .tag');
  if (meta) Object.assign(meta, { className: 'tag ' + t.status, textContent: STATUS[t.status] });
  sheet.querySelector('.acts')?.replaceWith(actions(t));
}

function closeSoon() {
  const closing = selected;
  setTimeout(() => { if (selected === closing) closeSheet(); }, 420);
}

function know() {
  const t = current();
  if (!t) return;
  const word = wordKey(t), before = t.status;
  const status = before === 'known' ? unmarked.get(word) || 'new' : 'known';
  if (status === 'known') unmarked.set(word, before);
  const focused = document.activeElement?.id === 'know';
  reveal();
  paint(word, status);
  redrawActions(t);
  if (focused) $('know')?.focus();
  if (status === 'known') closeSoon();
  const body = { term: t.term || t.text, reading: t.reading, status };
  marking = marking.then(() => request('api/read/word', body)).then(answer => {
    // A word with a card cannot become new again: the server says what it is instead.
    if (answer.status === status || overrides.get(word) !== status) return;
    paint(word, answer.status);
    const shownNow = current();
    if (shownNow && wordKey(shownNow) === word) redrawActions(shownNow);
    toast(body.term + ' has a card, so it stays ' + STATUS[answer.status].toLowerCase() + '.');
  }).catch(() => {
    paint(word, before);
    toast('Could not mark ' + body.term + '. Try again.');
  });
}

function collect() {
  const t = current();
  const word = t && wordKey(t);
  if (!t || collected.has(word)) return;
  const before = t.status;
  const index = shown.index;
  const body = { m: key, c: chapter, p: index, bubble: selected.bubble, token: selected.token, text: t.text };
  const term = t.term || t.text;
  const from = sheet.querySelector('.word').getBoundingClientRect();
  reveal();
  collected.add(word);
  paint(word, 'learning');
  redrawActions(t);
  sheet.focus({ preventScroll: true });
  fly(term, from);
  closeSoon();
  const set = collected;
  marking = marking.then(() => request('api/read/collect', body)).then(answer => {
    if (answer.existed) toast('You already had a card for ' + term + '.');
  }).catch(() => {
    set.delete(word);
    paint(word, before);
    chip();
    toast('Could not save ' + term + '. Try again.');
    reload(index).then(redrawSheet); // it may have been explained since
  });
}

function chip(bump = false) {
  const node = $('chip');
  node.hidden = !collected.size;
  node.setAttribute('aria-label', collected.size + ' words saved in this chapter');
  node.replaceChildren(icon('book'), String(collected.size));
  if (bump && !calm()) node.animate([{ scale: 1 }, { scale: 1.25 }, { scale: 1 }], { duration: 320, easing: 'ease-out' });
}

// The saved word flies from the card into the counter.
function fly(text, from) {
  if (calm()) return chip();
  const badge = $('chip');
  if (badge.hidden) {
    badge.hidden = false;
    badge.replaceChildren(icon('book'), collected.size > 1 ? String(collected.size - 1) : '');
  }
  const to = badge.getBoundingClientRect();
  const node = el('div', { className: 'fly', lang: 'ja', textContent: text, 'aria-hidden': 'true' });
  document.body.append(node);
  const x = from.left, y = from.top + 10;
  Object.assign(node.style, { left: x + 'px', top: y + 'px' });
  const dx = to.left + to.width / 2 - x - node.offsetWidth / 2;
  const dy = to.top + to.height / 2 - y - node.offsetHeight / 2;
  node.animate([
    { transform: 'translate(0, 0) scale(1)', opacity: 1 },
    { transform: `translate(${dx * .35}px, ${dy * .75}px) scale(1.08)`, opacity: 1, offset: .45 },
    { transform: `translate(${dx}px, ${dy}px) scale(.3)`, opacity: .4 },
  ], { duration: 620, easing: 'cubic-bezier(.4, 0, .2, 1)' }).onfinish = () => {
    node.remove();
    chip(true);
  };
}

let voice = null;
let noEngine = false;
let warmed = false;

function speak(text) {
  if (!window.speechSynthesis) return toast('No Japanese voice on this device.');
  speechSynthesis.cancel();
  const words = new SpeechSynthesisUtterance(text);
  words.lang = 'ja-JP';
  words.rate = .9;
  speechSynthesis.speak(words);
}

function listen(token) {
  if (!selected) return;
  const b = analysis.get(shown.index).data.bubbles[selected.bubble];
  const t = token === null ? null : b.tokens[token];
  const text = t ? t.reading || t.term || t.text : b.text.replace(/\n/g, '');
  // Safari only lets a page speak if it first did so from a tap, and the fallback comes later.
  if (!warmed && window.speechSynthesis) speechSynthesis.speak(new SpeechSynthesisUtterance(''));
  warmed = true;
  if (noEngine) return speak(text);
  voice?.pause();
  const extra = { p: shown.index, bubble: selected.bubble };
  if (t) extra.token = token;
  const audio = voice = new Audio('api/read/audio?' + where(extra));
  let fallen = false;
  const fall = () => {
    if (fallen || voice !== audio) return;
    fallen = noEngine = true;
    speak(text);
  };
  audio.onerror = fall;
  audio.play().catch(e => { if (e.name === 'NotSupportedError') fall(); });
}

// ---------- Touch, mouse and keys ----------

// The word nearest to a point, with the distance to it in screen pixels (0 inside its box).
function nearest(x, y) {
  let best = null;
  for (const node of shown.layer.querySelectorAll('[data-t]')) {
    const r = node.getBoundingClientRect();
    const d = Math.hypot(Math.max(r.left - x, 0, x - r.right), Math.max(r.top - y, 0, y - r.bottom));
    const c = Math.hypot(x - (r.left + r.right) / 2, y - (r.top + r.bottom) / 2);
    if (!best || d < best.d || (d === best.d && c < best.c)) best = { d, c, node };
  }
  return best;
}

function bubbleAt(x, y) {
  if (!shown) return -1;
  const r = shown.image.getBoundingClientRect();
  const u = (x - r.left) / r.width, v = (y - r.top) / r.height;
  const data = analysis.get(shown.index)?.data;
  return (data?.bubbles || []).findIndex(({ box: [bx, by, bw, bh] }) => u >= bx && u <= bx + bw && v >= by && v <= by + bh);
}

function tap(e) {
  if (!$('settings').hidden) return toggleSettings(false);
  if (shown) {
    const zoom = window.visualViewport?.scale || 1;
    const word = nearest(e.clientX, e.clientY);
    const bubble = bubbleAt(e.clientX, e.clientY);
    // Fingers are wide and vertical words are small. Inside a bubble the reach is shorter, so
    // that the rest of it still opens the sentence.
    const reach = (e.pointerType === 'mouse' ? 3 : bubble < 0 ? 22 : 11) / zoom;
    if (word && word.d <= reach) {
      return openWord(+word.node.dataset.b, +word.node.dataset.t, shown.layer.querySelector(`button[data-b="${word.node.dataset.b}"][data-t="${word.node.dataset.t}"]`));
    }
    if (bubble >= 0) return openWord(bubble, null);
  }
  if (!sheet.hidden) return closeSheet();
  if (!$('top').hidden) return showBars(false);
  const across = e.clientX / window.innerWidth;
  // On a strip the sides scroll it, as Space does, and turn the page only at its ends.
  if (settings.zones && !zoomed() && across < .33) roll(slide.clientHeight * .85) || forward();
  else if (settings.zones && !zoomed() && across > .67) roll(-slide.clientHeight * .85) || backward();
  else showBars(true);
}

function gestures() {
  let start = null;
  let held = 0;
  const touching = new Set();
  const settle = () => {
    slide.style.transition = 'transform .2s ease-out';
    slide.style.transform = '';
  };
  stage.addEventListener('pointerdown', e => {
    touching.add(e.pointerId);
    // A second finger means zooming, not turning.
    start = touching.size === 1 && e.button === 0 && !e.target.closest('.message') ? { x: e.clientX, y: e.clientY, id: e.pointerId, drag: false } : null;
    if (touching.size > 1) settle();
    // Holding anywhere in a bubble opens the whole of it, however close the words sit.
    clearTimeout(held);
    if (start && shown) {
      held = setTimeout(() => {
        const bubble = start && !start.drag ? bubbleAt(start.x, start.y) : -1;
        if (bubble < 0) return;
        start = null;
        openWord(bubble, null);
      }, 500);
    }
  });
  stage.addEventListener('pointermove', e => {
    if (start && e.pointerId === start.id && Math.hypot(e.clientX - start.x, e.clientY - start.y) >= 10) clearTimeout(held);
    if (!start || e.pointerId !== start.id || zoomed() || e.pointerType === 'mouse') return;
    const dx = e.clientX - start.x, dy = e.clientY - start.y;
    if (!start.drag && (Math.abs(dx) < 10 || Math.abs(dx) < Math.abs(dy))) return;
    start.drag = true;
    slide.style.transition = 'none';
    // The page follows the finger, and resists where there is nowhere to go.
    const stuck = dx < 0 && page === 0;
    slide.style.transform = 'translateX(' + (stuck ? dx / 5 : dx) + 'px)';
  });
  stage.addEventListener('contextmenu', e => { if (bubbleAt(e.clientX, e.clientY) >= 0) e.preventDefault(); });
  stage.addEventListener('pointercancel', e => { clearTimeout(held); touching.delete(e.pointerId); start = null; settle(); });
  stage.addEventListener('pointerup', e => {
    clearTimeout(held);
    touching.delete(e.pointerId);
    const from = start;
    start = null;
    if (!from || from.id !== e.pointerId) return;
    const dx = e.clientX - from.x, dy = e.clientY - from.y;
    if (Math.abs(dx) < 10 && Math.abs(dy) < 10) { settle(); return tap(e); }
    if (!zoomed() && Math.abs(dx) > 50 && Math.abs(dx) > Math.abs(dy) && !(dx < 0 && page === 0)) (dx > 0 ? forward : backward)();
    else settle();
  });
}

// Tab walks the marked words in reading order; all words when nothing is marked.
function step(by) {
  const data = shown && analysis.get(shown.index)?.data;
  if (!data) return false;
  let words = [...tokens(data)].filter(({ t }) => isWord(t) && t.status !== null);
  const at = selected && selected.token !== null ? selected : opener?.isConnected ? { bubble: +opener.dataset.b, token: +opener.dataset.t } : null;
  const after = w => at && (w.bubble - at.bubble || w.token - at.token);
  words = words.filter(w => marked(w.t.status) || (at && !after(w)));
  if (!words.length) words = [...tokens(data)].filter(({ t }) => isWord(t));
  const next = !at ? words[by > 0 ? 0 : words.length - 1]
    : by > 0 ? words.find(w => after(w) > 0) : words.findLast(w => after(w) < 0);
  if (!next) return false; // past the last word, Tab moves on as usual
  openWord(next.bubble, next.token, shown.layer.querySelector(`button[data-b="${next.bubble}"][data-t="${next.token}"]`));
  sheet.focus({ preventScroll: true });
  return true;
}

document.addEventListener('keydown', e => {
  if (e.metaKey || e.ctrlKey || e.altKey || $('keys').open || e.defaultPrevented) return;
  const at = document.activeElement;
  if (at && /^(INPUT|TEXTAREA|SELECT)$/.test(at.tagName) && at !== slider) return;
  if (at?.closest('dialog')) return;
  const onControl = at && /^(BUTTON|A|INPUT|SUMMARY)$/.test(at.tagName) && !at.classList.contains('ink');
  const k = e.key.length === 1 ? e.key.toLowerCase() : e.key;
  if (k === 'Escape') {
    if (!$('settings').hidden) { toggleSettings(false); $('gear').focus(); }
    else if (!sheet.hidden) closeSheet();
    else if (!$('top').hidden) showBars(false);
    else if (!notes.hidden) return turnTo(info.pages - 1);
    else showBars(true);
  } else if (k === '?') showKeys();
  else if (!notes.hidden) {
    if (k === 'ArrowRight' && at !== slider) backward();
    else return;
  } else if (k === 'Tab' && !onControl) {
    if (!step(e.shiftKey ? -1 : 1)) return;
  } else if (k === 'Enter' && at === sheet) sheet.querySelector('.meaning, .say')?.focus();
  else if ((k === 'ArrowLeft' || k === 'ArrowRight') && at !== slider) (k === 'ArrowLeft' ? forward : backward)();
  else if (inStrip() && sheet.hidden && !onControl && ((k === ' ' && !e.shiftKey) || k === 'ArrowDown' || k === 'PageDown')) roll(slide.clientHeight * .85) || forward();
  else if (inStrip() && sheet.hidden && !onControl && (k === 'ArrowUp' || k === 'PageUp' || (k === ' ' && e.shiftKey))) roll(-slide.clientHeight * .85) || backward();
  else if (k === ' ' && !onControl) sheet.hidden ? forward() : reveal();
  else if (k === 'r') reveal();
  else if (k === 'k') know();
  else if (k === 's') collect();
  else if (k === 'l' && !sheet.hidden) listen(selected.token);
  else return;
  e.preventDefault();
});

// Keeps the bars and the card the same size, on the part of the screen being looked at, while
// the page is pinch zoomed.
function follow() {
  const view = window.visualViewport;
  const zoom = zoomed();
  stage.classList.toggle('zoomed', zoom);
  Object.assign(ui.style, zoom ? {
    transform: `translate(${view.offsetLeft}px, ${view.offsetTop}px) scale(${1 / view.scale})`,
    width: view.width * view.scale + 'px', height: view.height * view.scale + 'px',
  } : { transform: '', width: '', height: '' });
}
window.visualViewport?.addEventListener('resize', follow);
window.visualViewport?.addEventListener('scroll', follow);

// ---------- The end of a chapter ----------

async function finish(mine) {
  showBars(false);
  $('toast').hidden = true;
  $('chip').hidden = true;
  notes.hidden = false;
  notes.scrollTop = 0;
  notes.replaceChildren(notePage(el('p', { className: 'empty', textContent: 'Gathering your notes…' })));
  await Promise.all([saving, marking]); // so the notes count everything just done
  const [recap, stats] = await Promise.all([
    request('api/read/recap?' + new URLSearchParams({ m: key, c: chapter })).catch(() => null),
    request('api/read/stats').catch(() => null),
  ]);
  if (mine !== visit) return;

  const parts = [];
  if (!recap) {
    parts.push(el('p', { className: 'empty', textContent: 'The notes for this chapter did not load.' }),
      el('button', { type: 'button', className: 'big', textContent: 'Try again', onclick: () => turnTo(info.pages) }));
  } else {
    const props = el('dl', { className: 'props' });
    const prop = (name, ...value) => props.append(el('dt', { textContent: name }), el('dd', {}, ...value));
    if (recap.understood !== null) {
      const fill = el('i');
      fill.style.width = Math.max(0, Math.min(recap.understood, 100)) + '%';
      prop('Understood', el('span', { className: 'meter', 'aria-hidden': 'true' }, fill), Math.round(recap.understood) + '%');
    }
    prop('Pages read', String(recap.pages));
    prop('Words collected', String(recap.collected.length));
    if (recap.marked_known) prop('Marked known', String(recap.marked_known));
    if (stats) {
      const most = Math.max(1, ...stats.days.map(d => d.pages));
      const strip = el('span', { className: 'strip', 'aria-hidden': 'true' }, ...stats.days.map(d => {
        const bar = el('i', { className: d.pages ? 'read' : '', title: d.date + ': ' + d.pages + ' pages' });
        bar.style.height = (d.pages / most) * 100 + '%';
        return bar;
      }));
      prop('Streak', stats.streak === 1 ? '1 day' : stats.streak + ' days', strip);
    }
    parts.push(props);

    parts.push(el('h2', { textContent: 'Words you collected' }));
    if (!recap.collected.length) parts.push(el('p', { className: 'empty', textContent: 'None this time. Tap a marked word and choose Save to keep it.' }));
    else {
      parts.push(el('table', {},
        el('thead', {}, el('tr', {}, ...['Word', 'Reading', 'Meaning'].map(h => el('th', { scope: 'col', textContent: h })))),
        el('tbody', {}, ...recap.collected.map(w => el('tr', {},
          el('td', { lang: 'ja', textContent: w.term }),
          el('td', { lang: 'ja', textContent: w.reading && w.reading !== w.term ? w.reading : '' }),
          el('td', { textContent: w.gloss || '' }))))));
      parts.push(el('h2', { textContent: 'Review them' }), review(recap.collected));
    }
  }
  notes.replaceChildren(notePage(...parts));
  notes.querySelector('.go .big').focus({ preventScroll: true, focusVisible: false });
}

function notePage(...parts) {
  const next = info.next !== null
    ? el('button', { type: 'button', className: 'big primary', textContent: 'Next chapter', onclick: () => openChapter(info.next) })
    : el('a', { className: 'big primary', href: backHref, textContent: 'Back to the chapters' });
  return el('article', { className: 'note-page' },
    el('nav', {},
      el('button', { type: 'button', className: 'icon', 'aria-label': 'Back to the last page', onclick: () => turnTo(info.pages - 1, -1) }, icon('back')),
      el('a', { className: 'more', href: backHref, textContent: info.title })),
    el('h1', { textContent: info.name + ', done' }),
    ...parts,
    el('div', { className: 'go' }, next));
}

// Flip cards over the words just collected: see the word, say it, turn it over.
function review(words) {
  const box = el('div');
  let queue = [];
  const start = () => { queue = [...words]; draw(false); };
  const draw = (turned, focus) => {
    const w = queue[0];
    if (!w) {
      box.replaceChildren(el('div', { className: 'card' }, el('strong', { textContent: 'All ' + words.length + ' reviewed.' }),
        el('button', { type: 'button', className: 'more', textContent: 'Go again', onclick: start })));
      return;
    }
    const card = el('button', { type: 'button', className: 'card' + (turned ? ' flip' : ''), 'aria-live': 'polite', onclick: () => draw(!turned, true) },
      el('span', { className: 'jp', lang: 'ja', textContent: w.term }),
      turned ? el('span', { className: 'yomi', lang: 'ja', textContent: w.reading || '' }) : null,
      turned ? el('span', { textContent: w.gloss || '' }) : el('small', { textContent: 'Tap to turn over' }));
    const answer = got => () => {
      const done = queue.shift();
      if (!got) queue.push(done);
      draw(false, true);
    };
    box.replaceChildren(card, turned ? el('div', { className: 'pair' },
      el('button', { type: 'button', className: 'big', textContent: 'Again', onclick: answer(false) }),
      el('button', { type: 'button', className: 'big', textContent: 'Got it', onclick: answer(true) })) : '');
    if (focus) card.focus({ preventScroll: true });
  };
  start();
  return box;
}

// ---------- Opening a chapter ----------

async function openChapter(to, start = null) {
  const mine = ++visit;
  closeSheet(false);
  showBars(false);
  notes.hidden = true;
  shown = null;
  stage.classList.remove('tall-page');
  const message = (text, ...more) => slide.replaceChildren(el('div', { className: 'message' },
    el('p', { textContent: text }), ...more, el('p', {}, el('a', { href: backHref, textContent: 'Back to the manga' }))));
  slide.style.transform = '';
  message('Opening the chapter…');
  await saving;
  let answer;
  try {
    answer = await request('api/library/open', { key, chapter: to });
  } catch (e) {
    if (mine === visit) message(e.message, el('button', { type: 'button', className: 'big', textContent: 'Try again', onclick: () => openChapter(to, start) }));
    return;
  }
  if (mine !== visit) return;
  chapter = to;
  info = answer;
  analysis.clear();
  collected.clear();
  saidUnavailable = false;
  chip();
  remind(where({}));
  document.title = info.title + ', ' + info.name;
  $('title').textContent = info.title;
  $('chapter').textContent = info.name;
  slider.max = info.pages;
  if (!info.pages) return message('This chapter has no pages.');
  const from = start === null || Number.isNaN(start) ? info.page : Math.max(0, Math.min(start, info.pages - 1));
  turnTo(from);
}

$('back').href = backHref;
$('back').append(icon('back'));
$('find').append(icon('search'));
$('marks').append(icon('marker'));
$('gear').append(icon('sliders'));
$('marks').onclick = () => { remember('marks', !settings.marks); applySettings(); };
$('gear').onclick = () => toggleSettings();
slider.oninput = () => { const to = slider.value - 1; turnTo(to); showBars(true); };
applySettings();
gestures();
draggable();
openChapter(chapter, address.has('p') ? parseInt(address.get('p'), 10) : null);

try {
  if (!localStorage.getItem('hondana.reader.hint')) {
    localStorage.setItem('hondana.reader.hint', '1');
    setTimeout(() => { if (sheet.hidden) toast('Tap a word. Tap empty space for controls.', false, 4500); }, 900);
  }
} catch { /* private window */ }
