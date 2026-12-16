// Photos of printed pages. The address after # is the page being read.
// Everything from the server is shown as text, never as markup.
const main = document.getElementById('main');
const MAX_SIDE = 2200;
let timer = null;
let visit = 0;

function el(tag, props, ...children) {
  const node = Object.assign(document.createElement(tag), props);
  node.append(...children);
  return node;
}

async function api(path, options) {
  const r = await fetch(path, options);
  if (!r.ok) throw new Error('request failed (' + r.status + ')');
  return r.json();
}

// A phone photo is far larger than needed: shrink it and make it a JPEG before sending.
async function shrink(file) {
  const picture = await createImageBitmap(file);
  const k = Math.min(1, MAX_SIDE / Math.max(picture.width, picture.height));
  const canvas = el('canvas', { width: Math.round(picture.width * k), height: Math.round(picture.height * k) });
  canvas.getContext('2d').drawImage(picture, 0, 0, canvas.width, canvas.height);
  return new Promise((done, fail) => canvas.toBlob(b => b ? done(b) : fail(new Error('could not convert the picture')), 'image/jpeg', 0.85));
}

async function send(input, label) {
  const files = Array.from(input.files);
  if (!files.length) return;
  const text = label.querySelector('span');
  label.classList.add('busy');
  try {
    let first = null;
    for (const [i, file] of files.entries()) {
      text.textContent = files.length > 1 ? 'Sending ' + (i + 1) + ' of ' + files.length + '…' : 'Sending…';
      const r = await api('api/ai/pages', { method: 'POST', headers: { 'content-type': 'image/jpeg' }, body: await shrink(file) });
      first = first || r.id;
    }
    location.hash = first;
  } catch (e) {
    label.classList.remove('busy');
    text.textContent = 'Failed (' + e.message + '), tap to try again';
    input.value = '';
  }
}

function picker(caption, props, className) {
  const input = el('input', { type: 'file', accept: 'image/*', ...props });
  const label = el('label', { className }, el('span', { textContent: caption }), input);
  input.addEventListener('change', () => send(input, label));
  return label;
}

const image = id => 'api/ai/pages/' + id + '/image';

async function list(mine) {
  const pages = await api('api/ai/pages');
  if (mine !== visit) return;
  const camera = picker('Take a photo', {}, 'big');
  camera.querySelector('input').setAttribute('capture', 'environment');
  const note = p => p.stage === 'done' ? [p.cards ? p.added + ' new cards' : 'Explained', 'green']
    : p.stage === 'error' ? ['Failed, open to retry', 'red'] : p.stage === 'stopped' ? ['Open to continue', 'yellow'] : ['Working', 'blue'];
  const grid = el('div', { className: 'pages' }, ...pages.map(p => el('a', { href: '#' + p.id },
    el('img', { src: image(p.id), loading: 'lazy', alt: '' }), el('b', { textContent: 'Page ' + p.number }),
    el('span', { className: 'tag ' + note(p)[1], textContent: note(p)[0] }))));
  main.replaceChildren(
    el('h1', { textContent: 'Paperback' }),
    el('p', { className: 'state', textContent: 'Photograph a printed page to read it here.' }),
    el('div', { className: 'shoot' }, camera, picker('Choose pictures', { multiple: true }, '')),
    pages.length ? grid : el('div', { className: 'empty', textContent: 'No pages yet.' }));
}

// Text in chunks, each with its reading above it when it has one.
function ruby(chunks) {
  return chunks.map(([base, reading]) => reading ? el('ruby', {}, base, el('rt', { textContent: reading })) : base);
}

function speak(bubble) {
  if (bubble.audio) return new Audio(bubble.audio).play().catch(() => {});
  // Without a speech engine, the phone's own voice.
  if (!('speechSynthesis' in window)) return;
  speechSynthesis.cancel();
  speechSynthesis.speak(Object.assign(new SpeechSynthesisUtterance(bubble.text), { lang: 'ja-JP' }));
}

function fold(title, ...children) {
  return el('details', {}, el('summary', { textContent: title }), ...children);
}

// English stays folded away, so the Japanese gets read first.
function card(b) {
  const node = el('div', { className: 'bubble' },
    el('div', { className: 'who', textContent: [b.speaker, b.kind].filter(Boolean).join(' · ') }),
    el('div', { className: 'jp', lang: 'ja' }, ...ruby(b.chunks)));
  if (b.reading) node.append(el('div', { className: 'state', lang: 'ja', textContent: b.reading }));
  node.append(el('button', { type: 'button', textContent: '▶ Listen', onclick: () => speak(b) }),
    fold('Translation', el('div', { textContent: b.meaning })));
  if (b.grammar.length) node.append(fold('Grammar (' + b.grammar.length + ')',
    el('ul', {}, ...b.grammar.map(g => el('li', {}, el('b', { textContent: g.pattern }), ': ' + g.note)))));
  if (b.words.length) node.append(fold('Words (' + b.words.length + ')',
    el('ul', {}, ...b.words.map(w => el('li', {}, el('b', { lang: 'ja' }, ...ruby(w.chunks)), ': ' + w.meaning)))));
  return node;
}

function progress(p) {
  if (p.stage === 'done') {
    if (!p.cards) return '';
    return p.added.length + ' new cards' + (p.added.length ? ': ' + p.added.join('、') : '') + ' · ' + p.skipped + ' already known'
      + (p.failed.length ? ' · failed: ' + p.failed.join('、') : '');
  }
  if (p.stage === 'error') return 'Failed: ' + p.error;
  if (p.stage === 'stopped') return 'Stopped before it was done.';
  if (p.stage === 'cards') return 'Making cards, ' + p.done + ' of ' + p.total + '…';
  if (p.stage === 'speech') return 'Making speech…';
  if (p.stage === 'waiting') return 'Waiting for its turn…';
  return 'Reading the page. This takes a minute or two…';
}

async function page(id, mine) {
  const p = await api('api/ai/pages/' + id);
  if (mine !== visit) return;
  const state = el('p', { className: 'state', textContent: progress(p) });
  if (p.stage === 'error' || p.stage === 'stopped' || p.failed.length) {
    state.append(' ', el('button', {
      textContent: 'Try again',
      onclick: async () => {
        await fetch('api/ai/pages/' + id + '/retry', { method: 'POST', headers: { 'content-type': 'application/json' }, body: '{}' });
        route();
      },
    }));
  }
  // Redraw only on change, so folded parts stay as they were left.
  const seen = JSON.stringify(p);
  if (main.dataset.seen !== seen) {
    main.dataset.seen = seen;
    const parts = [el('a', { className: 'back', href: '#', textContent: '‹ Paperback' }),
      el('img', { className: 'photo', src: image(id), alt: 'The page' }), state];
    if (p.summary) parts.push(fold('Page summary', el('p', { textContent: p.summary })));
    main.replaceChildren(...parts, ...p.bubbles.map(card));
  }
  if (!['done', 'error', 'stopped'].includes(p.stage)) timer = setTimeout(() => page(id, mine).catch(fail), 2000);
}

function fail(e) {
  main.dataset.seen = '';
  main.replaceChildren(el('a', { className: 'back', href: '#', textContent: '‹ Paperback' }),
    el('p', { className: 'error', role: 'alert', textContent: e.message }));
}

function route() {
  clearTimeout(timer);
  main.dataset.seen = '';
  const id = location.hash.slice(1);
  const mine = ++visit;
  (/^[0-9a-f]{32}$/.test(id) ? page(id, mine) : list(mine)).catch(fail);
}

document.querySelector('[data-skip]').addEventListener('click', e => { e.preventDefault(); main.focus(); });
addEventListener('hashchange', () => { scrollTo(0, 0); route(); });
route();
