// Deck list and review screen. The address after # is the deck being reviewed.
const main = document.getElementById('main');
let card = null;
let shown = false;

function el(tag, props, ...children) {
  const node = Object.assign(document.createElement(tag), props);
  node.append(...children);
  return node;
}

async function api(path, options) {
  const r = await fetch(path, options);
  if (!r.ok) throw new Error('request failed (' + r.status + ')');
  return r.status === 204 ? null : r.json();
}

async function decks() {
  card = null;
  const list = await api('api/decks');
  if (!list.length) return main.replaceChildren(el('p', { textContent: 'No cards yet. Run: hondana import manatan <url>' }));
  main.replaceChildren(...list.map(d => el('a', { className: 'deck', href: '#' + d.id },
    el('b', { textContent: d.name }),
    el('span', { textContent: d.new + ' new · ' + d.learning + ' learning · ' + d.due + ' due · ' + d.total + ' cards' }))));
}

async function study(deck) {
  card = (await api('api/decks/' + deck + '/next')).card;
  shown = false;
  if (!card) return main.replaceChildren(el('p', { textContent: 'Done for now.' }));
  // front and back are sanitised by the server.
  main.replaceChildren(el('article', { innerHTML: card.front }), el('button', { className: 'show', textContent: 'Show answer', onclick: reveal }));
}

function reveal() {
  if (!card || shown) return;
  shown = true;
  const back = el('article', { innerHTML: card.back });
  const names = ['Again', 'Hard', 'Good', 'Easy'];
  const buttons = names.map((n, i) => el('button', { onclick: () => answer(i + 1) }, el('b', { textContent: n }), el('small', { textContent: card.waits[i] })));
  main.querySelector('.show').replaceWith(back, el('div', { className: 'answers' }, ...buttons));
  const sound = back.querySelector('audio');
  if (sound) sound.play().catch(() => {});
}

async function answer(rating) {
  const id = card.id;
  card = null;
  await api('api/cards/' + id + '/review', { method: 'POST', headers: { 'content-type': 'application/json' }, body: JSON.stringify({ rating }) });
  route();
}

function route() {
  const deck = location.hash.slice(1);
  (/^\d+$/.test(deck) ? study(deck) : decks()).catch(e => main.replaceChildren(el('p', { textContent: e.message })));
}

document.addEventListener('keydown', e => {
  if (!card || e.metaKey || e.ctrlKey || e.altKey) return;
  if (!shown && (e.key === ' ' || e.key === 'Enter')) { e.preventDefault(); reveal(); } else if (shown && '1234'.includes(e.key)) answer(+e.key);
});
addEventListener('hashchange', route);
route();
