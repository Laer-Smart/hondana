// Home, and the review screens. The address after # is the view:
//   (nothing) home   #review the decks   #<id> the deck being reviewed
const main = document.getElementById('main');
let card = null;
let shown = false;
let visit = 0; // counts views shown, so a slow answer cannot draw over a newer one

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

const number = n => Number(n || 0).toLocaleString('en');
const plural = (n, word) => number(n) + ' ' + word + (n === 1 ? '' : 's');
const cover = key => 'api/library/cover?' + new URLSearchParams({ m: key });
const readLink = (m, c) => 'read?' + new URLSearchParams({ m, c });
const mangaLink = key => 'library#manga?' + new URLSearchParams({ m: key });
const cards = deck => deck.due + deck.learning + deck.new;

function picture(key) {
  const img = el('img', { className: 'cover', alt: '' });
  img.addEventListener('error', () => img.removeAttribute('src'), { once: true });
  img.src = cover(key);
  return img;
}

function tile(key, href, title, small, badge) {
  const link = el('a', { className: 'tile', href }, picture(key), el('span', { className: 'title', textContent: title }));
  if (small) link.append(el('small', { textContent: small }));
  if (badge) {
    link.append(el('span', { className: 'badge' }, el('span', { textContent: badge }), el('span', { className: 'sr', textContent: ' unread' })));
  }
  return el('li', {}, link);
}

// "2 days ago", from seconds, milliseconds or a date string.
function ago(at) {
  const time = typeof at === 'number' ? at * (at < 1e11 ? 1000 : 1) : Date.parse(at);
  if (!Number.isFinite(time)) return '';
  const minutes = Math.min(0, (time - Date.now()) / 60000);
  const format = new Intl.RelativeTimeFormat('en', { numeric: 'auto' });
  if (minutes > -60) return format.format(Math.round(minutes), 'minute');
  if (minutes > -60 * 24) return format.format(Math.round(minutes / 60), 'hour');
  return format.format(Math.round(minutes / 60 / 24), 'day');
}

/* Home */

function hero(at) {
  const where = [at.chapter, Number.isFinite(at.p) ? 'page ' + (at.p + 1) : ''].filter(Boolean).join(' · ');
  return el('a', { className: 'hero', href: readLink(at.m, at.c) },
    picture(at.m),
    el('div', {},
      el('h3', { textContent: at.title }),
      el('p', { textContent: where }),
      el('p', { textContent: ago(at.at) }),
      el('span', { className: 'button primary', textContent: 'Continue' })));
}

// What was read last; before anything has been, or without the reader's numbers, the shelf.
async function continueReading(box, more, stats, current) {
  const recent = stats?.recent || [];
  if (recent.length) {
    const parts = [el('h2', { textContent: 'Continue reading' }), hero(recent[0])];
    if (recent.length > 1) {
      more.replaceChildren(el('h2', { textContent: 'Also reading' }),
        el('ul', { className: 'grid' }, ...recent.slice(1, 6).map(r => tile(r.m, readLink(r.m, r.c), r.title, r.chapter))));
    }
    return box.replaceChildren(...parts);
  }
  let shelf;
  try {
    shelf = await api('api/library');
  } catch {
    if (!current()) return;
    return box.replaceChildren(el('h2', { textContent: 'Library' }),
      el('p', { className: 'empty', textContent: 'The library did not answer. Reload to try again.' }));
  }
  if (!current()) return;
  if (!shelf.manga.length) {
    return box.replaceChildren(el('h2', { textContent: 'Start reading' }),
      el('div', { className: 'empty' }, el('b', { textContent: 'The shelf is empty' }),
        'Put folders of pictures or CBZ files in manga/ in the data folder.'));
  }
  const manga = [...shelf.manga].sort((a, b) => (b.unread > 0) - (a.unread > 0)).slice(0, 6);
  box.replaceChildren(el('h2', { textContent: 'From your shelf' }),
    el('ul', { className: 'grid' }, ...manga.map(m => tile(m.key, mangaLink(m.key), m.title, '', m.unread))),
    el('p', {}, el('a', { className: 'button quiet', href: 'library', textContent: 'Open the library' })));
}

// Pages read a day, one bar each. Each day is also said in words, for hover and screen readers.
function strip(days) {
  const most = Math.max(1, ...days.map(d => d.pages));
  const items = days.map((d, i) => {
    const date = new Date(d.date + 'T12:00:00');
    const name = date.toLocaleDateString('en', { weekday: 'long', day: 'numeric', month: 'short' });
    const said = name + ': ' + plural(d.pages, 'page') + ', ' + plural(d.collected, 'word') + ' collected';
    const bar = el('span', { className: 'bar' });
    if (d.pages) bar.style.setProperty('--h', Math.max(8, 100 * d.pages / most) + '%');
    return el('li', { title: said, className: i === days.length - 1 ? 'today' : '' },
      el('span', { className: 'sr', textContent: said }),
      el('span', { className: 'track', ariaHidden: 'true' }, bar),
      el('span', { ariaHidden: 'true', textContent: date.toLocaleDateString('en', { weekday: 'narrow' }) }));
  });
  return el('ol', { className: 'strip', ariaLabel: 'Pages read, last ' + days.length + ' days' }, ...items);
}

function today(box, stats) {
  if (!stats?.today) return box.remove();
  const figure = (name, value) => el('div', {}, el('dt', { textContent: name }), el('dd', { textContent: number(value) }));
  const inside = el('div', { className: 'card' },
    el('dl', { className: 'numbers' },
      figure(stats.today.pages === 1 ? 'page read' : 'pages read', stats.today.pages),
      figure(stats.today.collected === 1 ? 'word collected' : 'words collected', stats.today.collected),
      figure('day streak', stats.streak)));
  if (stats.days?.length) inside.append(strip(stats.days));
  if (stats.totals) {
    inside.append(el('p', { className: 'note', textContent: plural(stats.totals.known, 'word') + ' known · ' + number(stats.totals.learning) + ' being learned' }));
  }
  box.replaceChildren(el('h2', { textContent: 'Today' }), inside);
}

async function reviewDue(box, current) {
  const inside = el('div', { className: 'card' });
  try {
    const list = await api('api/decks');
    const sum = name => list.reduce((n, d) => n + d[name], 0);
    const total = list.reduce((n, d) => n + cards(d), 0);
    const waiting = list.filter(d => cards(d) > 0);
    if (!list.length) {
      inside.append(el('p', { textContent: 'No cards yet. Words you save while reading show up here.' }));
    } else if (!total) {
      inside.append(el('p', { className: 'due', textContent: 'All caught up' }), el('p', { className: 'note', textContent: 'Nothing to review right now.' }),
        el('a', { className: 'button', href: '#review', textContent: 'See decks' }));
    } else {
      inside.append(el('p', { className: 'due', textContent: plural(total, 'card') }),
        el('p', { className: 'note', textContent: [number(sum('due')) + ' due', number(sum('learning')) + ' learning', number(sum('new')) + ' new'].join(' · ') }),
        el('a', { className: 'button primary', href: waiting.length === 1 ? '#' + waiting[0].id : '#review', textContent: 'Review now' }));
    }
  } catch (e) {
    inside.append(el('p', { className: 'note', textContent: 'Could not load the decks: ' + e.message }));
  }
  if (current()) box.replaceChildren(el('h2', { textContent: 'Review' }), inside);
}

async function home(current) {
  const reading = el('section', {}, el('h2', { textContent: 'Continue reading' }), el('div', { className: 'skeleton' }));
  const day = el('section', {});
  const due = el('section', {});
  const more = el('section', {});
  main.replaceChildren(
    el('h1', { textContent: new Date().toLocaleDateString('en', { weekday: 'long', day: 'numeric', month: 'long' }) }),
    reading, el('div', { className: 'columns' }, day, due), more);
  reviewDue(due, current);
  // The reader's numbers may be missing altogether: the page then does without them.
  const stats = await api('api/read/stats').catch(() => null);
  if (!current()) return;
  today(day, stats);
  await continueReading(reading, more, stats, current);
}

/* Review */

function page(...children) {
  main.replaceChildren(el('div', { className: 'review' }, ...children));
}

async function decks(current) {
  const list = await api('api/decks');
  if (!current()) return;
  const title = el('h1', { textContent: 'Review' });
  if (!list.length) {
    return page(title, el('div', { className: 'empty' }, el('b', { textContent: 'No cards yet' }),
      'Save words while reading, or run ', el('code', { textContent: 'hondana import manatan <url>' })));
  }
  const count = (n, name, colour) => el('span', { className: n ? 'tag ' + colour : 'tag', textContent: number(n) + ' ' + name });
  page(title, el('ul', { className: 'list' }, ...list.map(d => el('li', {}, el('a', { href: '#' + d.id },
    el('b', { textContent: d.name }),
    el('span', {}, count(d.new, 'new', 'blue'), count(d.learning, 'learning', 'yellow'), count(d.due, 'due', 'green'),
      el('span', { className: 'note', textContent: plural(d.total, 'card') })))))));
}

const backToDecks = () => el('a', { className: 'back', href: '#review', textContent: '‹ Decks' });

async function study(deck, current) {
  const next = (await api('api/decks/' + deck + '/next')).card;
  if (!current()) return;
  card = next;
  shown = false;
  if (!card) {
    return page(backToDecks(), el('div', { className: 'empty' }, el('b', { textContent: 'Done for now' }), 'Nothing left to review in this deck.'),
      el('p', {}, el('a', { className: 'button primary', href: './', textContent: 'Back to reading' })));
  }
  const show = el('button', { type: 'button', className: 'primary show', textContent: 'Show answer', onclick: reveal });
  // front and back are sanitised by the server.
  page(backToDecks(), el('article', { innerHTML: card.front }), show);
  show.focus({ preventScroll: true });
  scrollTo(0, 0);
}

function reveal() {
  if (!card || shown) return;
  shown = true;
  const back = el('article', { className: 'back-side', innerHTML: card.back });
  const names = ['Again', 'Hard', 'Good', 'Easy'];
  const buttons = names.map((n, i) => el('button', { type: 'button', onclick: () => answer(i + 1) },
    el('span', { textContent: n }), el('small', { textContent: card.waits[i] })));
  buttons.forEach((b, i) => b.setAttribute('aria-keyshortcuts', String(i + 1)));
  const answers = el('div', { className: 'answers' }, ...buttons);
  answers.setAttribute('role', 'group');
  answers.setAttribute('aria-label', 'How well did you know it?');
  main.querySelector('.show').replaceWith(back, answers);
  buttons[2].focus({ preventScroll: true });
  const sound = back.querySelector('audio');
  if (sound) sound.play().catch(() => {});
}

async function answer(rating) {
  if (!card) return;
  const id = card.id;
  card = null;
  try {
    await api('api/cards/' + id + '/review', { method: 'POST', headers: { 'content-type': 'application/json' }, body: JSON.stringify({ rating }) });
    route();
  } catch (e) {
    fail(e);
  }
}

function fail(e) {
  const alert = el('p', { className: 'error', textContent: e.message });
  alert.setAttribute('role', 'alert');
  page(alert, el('button', { type: 'button', textContent: 'Try again', onclick: route }));
}

function route() {
  const id = ++visit;
  const current = () => id === visit;
  const hash = location.hash.slice(1);
  // The reader's old address.
  if (hash.startsWith('read?')) return location.replace('read?' + hash.slice(5));
  card = null;
  const studying = /^\d+$/.test(hash);
  const reviewing = studying || hash === 'review';
  for (const link of document.querySelectorAll('[data-nav]')) {
    if (link.dataset.nav === (reviewing ? 'review' : 'home')) link.setAttribute('aria-current', 'page');
    else link.removeAttribute('aria-current');
  }
  document.title = reviewing ? 'Review · hondana' : 'hondana';
  const view = studying ? study(hash, current) : reviewing ? decks(current) : home(current);
  view.catch(e => current() && fail(e));
}

document.addEventListener('keydown', e => {
  if (!card || e.metaKey || e.ctrlKey || e.altKey || e.repeat) return;
  if (shown) {
    if (['1', '2', '3', '4'].includes(e.key)) answer(+e.key);
    return;
  }
  if (e.key !== ' ' && e.key !== 'Enter') return;
  // A focused link, button or player keeps its own keys.
  if (e.target.closest('a, button, audio, input, summary') && !e.target.closest('.show')) return;
  e.preventDefault();
  reveal();
});
document.querySelector('[data-skip]').addEventListener('click', e => { e.preventDefault(); main.focus(); });
addEventListener('hashchange', () => { scrollTo(0, 0); route(); });
// Coming back from the reader, the numbers have moved.
addEventListener('pageshow', e => e.persisted && route());
route();
