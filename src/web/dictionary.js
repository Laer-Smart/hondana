// Typed Japanese, one tappable character at a time. Dictionary content is untrusted:
// it only ever becomes text nodes inside a fixed set of elements.
const form = document.getElementById('form');
const input = document.getElementById('input');
const line = document.getElementById('text');
const results = document.getElementById('results');
const bytes = new TextEncoder();
let text = '';
let asked = 0;

function el(tag, props, ...children) {
  const node = Object.assign(document.createElement(tag), props);
  node.append(...children);
  return node;
}

function headword(term) {
  const parts = term.furigana.map(([base, reading]) => reading ? el('ruby', {}, base, el('rt', { textContent: reading })) : base);
  return el('h2', { lang: 'ja' }, ...parts);
}

function entry(term) {
  const tags = term.termTags.map(t => el('small', { className: 'tag', textContent: t.name, title: t.description }));
  const counts = term.frequencies.map(f => el('small', { className: 'tag', textContent: f.dictionaryName + ' ' + f.displayValue }));
  const senses = term.glossary.map(g => el('div', { className: 'from' },
    el('small', { textContent: [g.dictionaryName, ...g.tags].join(' · ') }),
    ...g.content.map(c => el('div', {}, glossNode(c)))));
  return el('article', {}, headword(term), el('p', { className: 'tags' }, ...tags, ...counts), ...senses);
}

async function lookup(start) {
  const mine = ++asked;
  const chars = [...line.children];
  chars.forEach(c => c.classList.remove('match'));
  const query = new URLSearchParams({ text, index: bytes.encode([...text].slice(0, start).join('')).length, language: 'japanese' });
  try {
    const r = await fetch('api/popup-dictionary/lookup?' + query);
    if (!r.ok) throw new Error('lookup failed (' + r.status + ')');
    const { terms } = await r.json();
    if (mine !== asked) return;
    chars.slice(start, start + Math.max(1, ...terms.map(t => t.matchLen))).forEach(c => c.classList.add('match'));
    if (!terms.length) return results.replaceChildren(el('p', { textContent: 'Nothing found.' }));
    results.replaceChildren(...terms.map(entry));
  } catch (e) {
    if (mine === asked) results.replaceChildren(el('p', { textContent: e.message }));
  }
}

function show() {
  text = input.value.trim();
  line.replaceChildren(...[...text].map((c, i) => el('button', { type: 'button', textContent: c, onclick: () => lookup(i) })));
  results.replaceChildren();
  if (text) lookup(0);
}

form.addEventListener('submit', e => { e.preventDefault(); input.blur(); show(); });
input.addEventListener('keydown', e => {
  // Enter also confirms what a Japanese keyboard is composing.
  if (e.key === 'Enter' && !e.shiftKey && !e.isComposing && e.keyCode !== 229) { e.preventDefault(); form.requestSubmit(); }
});

const asked_for = new URLSearchParams(location.search).get('q');
if (asked_for) {
  input.value = asked_for.slice(0, 400);
  show();
} else {
  input.focus();
}
fetch('api/dictionaries').then(r => r.json()).then(({ dictionaries, general }) => {
  document.getElementById('notice').hidden = general;
  if (dictionaries.length) document.getElementById('sources').textContent = 'Dictionaries: ' + dictionaries.join(', ');
});
