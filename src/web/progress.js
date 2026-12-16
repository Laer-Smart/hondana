// The Progress page. Entries come from cards, imports and the user's lists, so they only ever become text.
const tabs = document.getElementById('tabs');
const status = document.getElementById('status');
const shown = document.getElementById('shown');
const NAMES = { known: 'known', learning: 'learning', new: 'not yet' };
let data = null;

function el(tag, props, ...children) {
  const node = Object.assign(document.createElement(tag), props);
  node.append(...children);
  return node;
}

function entry(item) {
  return el('li', {}, el('a', {
    className: item.state, lang: 'ja', textContent: item.text,
    href: 'dictionary?' + new URLSearchParams({ q: item.text }),
    title: [item.reading, NAMES[item.state]].filter(Boolean).join(' · '),
  }));
}

function section(group, kind) {
  const other = group.level === 'Other';
  const counts = [group.known + ' known', group.learning + ' learning'];
  if (!other) counts.push(Math.round(100 * group.known / group.total || 0) + '% of ' + group.total);
  const node = el('section', {},
    el('h2', { textContent: other ? 'Not in a level list' : 'JLPT ' + group.level }),
    el('p', { className: 'note', textContent: counts.join(' · ') }));
  if (!other) {
    const bar = el('div', { className: 'bar', ariaHidden: 'true' });
    for (const state of ['known', 'learning']) {
      const part = el('span', { className: state });
      part.style.width = 100 * group[state] / group.total + '%';
      bar.append(part);
    }
    node.append(bar);
  }
  node.append(el('ul', { className: kind }, ...group.items.map(entry)));
  return node;
}

function levels(groups, kind) {
  const nodes = groups.map(group => section(group, kind));
  if (data.problem) nodes.unshift(el('p', { className: 'empty', textContent: data.problem }));
  else if (!nodes.length) nodes.push(el('p', { className: 'empty', textContent: 'The level lists are empty.' }));
  const legend = el('p', { className: 'legend' }, ...Object.entries(NAMES).map(([state, name]) => el('span', { className: state, textContent: name })));
  return [legend, ...nodes];
}

function sentences() {
  if (!data.sentences.length) return [el('p', { className: 'empty', textContent: 'No sentence cards yet. Save one with “Sentence card” while reading.' })];
  const known = data.sentences.filter(s => s.state === 'known').length;
  return [
    el('p', { className: 'note', textContent: data.sentences.length + (data.sentences.length === 1 ? ' sentence card · ' : ' sentence cards · ') + known + ' known' }),
    el('ul', { className: 'sentences' }, ...data.sentences.map(s => el('li', {},
      el('span', { lang: 'ja', textContent: s.text }),
      el('span', { className: 'tag ' + (s.state === 'known' ? 'green' : 'yellow'), textContent: s.state })))),
  ];
}

const VIEWS = { kanji: () => levels(data.kanji, 'kanji'), tango: () => levels(data.words, 'tango'), sentences };

function show() {
  const tab = Object.hasOwn(VIEWS, location.hash.slice(1)) ? location.hash.slice(1) : 'kanji';
  for (const link of tabs.children) {
    if (link.hash === '#' + tab) link.setAttribute('aria-current', 'page');
    else link.removeAttribute('aria-current');
  }
  if (data) shown.replaceChildren(...VIEWS[tab]());
}

async function load() {
  try {
    const r = await fetch('api/progress');
    if (!r.ok) throw new Error('Could not load your progress (' + r.status + ').');
    data = await r.json();
    status.textContent = '';
    show();
  } catch (e) {
    status.textContent = e.message;
  }
}

addEventListener('hashchange', show);
show();
load();
