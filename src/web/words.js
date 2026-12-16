// The Words page. Words come from cards and imports, so they only ever become text.
const find = document.getElementById('find');
const query = document.getElementById('query');
const filters = document.getElementById('filters');
const listForm = document.getElementById('list-form');
const pasted = document.getElementById('pasted');
const status = document.getElementById('status');
const list = document.getElementById('words');
const more = document.getElementById('more');
const STATES = [['known', 'Known'], ['learning', 'Learning'], ['blacklisted', 'Ignored'], ['unknown', 'Unknown']];
let state = '';
let asked = 0;
let timer = 0;

function el(tag, props, ...children) {
  const node = Object.assign(document.createElement(tag), props);
  node.append(...children);
  return node;
}

async function send(words, to) {
  const r = await fetch('api/words', { method: 'POST', headers: { 'content-type': 'application/json' }, body: JSON.stringify({ words, state: to }) });
  const answer = await r.json().catch(() => ({}));
  if (!r.ok) throw new Error(answer.error || 'Could not save (' + r.status + ').');
  return answer.changed;
}

function row(word) {
  const from = { manatan: 'from Manatan', cards: 'from cards', hand: 'set by you' }[word.by];
  const select = el('select', { ariaLabel: 'Status of ' + word.word },
    ...STATES.map(([value, label]) => el('option', { value, textContent: label, selected: value === word.state })));
  select.addEventListener('change', async () => {
    select.disabled = true;
    try {
      // A tab keeps the word whole, whatever is in it.
      await send(word.word + '\t' + word.reading, select.value);
      // "Unknown" hands the word back to its cards, so show what they say.
      load();
    } catch (e) {
      select.value = word.state;
      select.disabled = false;
      status.textContent = e.message;
    }
  });
  return el('li', {}, el('span', { className: 'word', lang: 'ja' },
    el('a', { href: 'dictionary?' + new URLSearchParams({ q: word.word }), textContent: word.word }),
    el('small', { textContent: [word.reading, from].filter(Boolean).join(' · ') })), select);
}

async function load(append) {
  const mine = ++asked;
  const params = new URLSearchParams({ query: query.value, state, offset: append ? list.children.length : 0 });
  try {
    const r = await fetch('api/words?' + params);
    if (!r.ok) throw new Error('Could not load the words (' + r.status + ').');
    const { total, counts, words } = await r.json();
    if (mine !== asked) return;
    if (append) list.append(...words.map(row));
    else list.replaceChildren(...words.map(row));
    const all = counts.known + counts.learning + counts.blacklisted;
    for (const button of filters.children) {
      const count = button.dataset.state ? counts[button.dataset.state] : all;
      button.textContent = button.dataset.name + ' ' + count;
    }
    more.hidden = list.children.length >= total;
    status.textContent = total ? '' : query.value || state ? 'No words match.' : 'No words yet. Mark some while reading, or paste a list.';
  } catch (e) {
    if (mine === asked) status.textContent = e.message;
  }
}

for (const button of filters.children) button.dataset.name = button.textContent;
filters.addEventListener('click', e => {
  const button = e.target.closest('button');
  if (!button) return;
  state = button.dataset.state;
  for (const other of filters.children) other.ariaPressed = String(other === button);
  load();
});
query.addEventListener('input', () => { clearTimeout(timer); timer = setTimeout(load, 200); });
find.addEventListener('submit', e => { e.preventDefault(); load(); });
listForm.addEventListener('submit', async e => {
  e.preventDefault();
  const button = listForm.querySelector('button');
  button.disabled = true;
  try {
    const changed = await send(pasted.value, 'known');
    pasted.value = '';
    await load();
    status.textContent = changed === 1 ? '1 word marked as known.' : changed + ' words marked as known.';
  } catch (error) {
    status.textContent = error.message;
  }
  button.disabled = false;
});
more.addEventListener('click', () => load(true));
load();
