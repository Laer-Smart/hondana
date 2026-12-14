// Turns one piece of dictionary content into DOM nodes. Dictionary content is untrusted: it only
// ever becomes text inside a fixed set of elements.
const GLOSS_TAGS = new Set(['br', 'div', 'span', 'ul', 'ol', 'li', 'ruby', 'rt', 'rp', 'table', 'thead', 'tbody', 'tr', 'th', 'td', 'details', 'summary']);

function glossNode(item) {
  if (typeof item === 'string') return document.createTextNode(item);
  if (Array.isArray(item)) {
    const span = document.createElement('span');
    span.append(...item.map(glossNode));
    return span;
  }
  if (!item || item.tag === 'img') return document.createTextNode('');
  const node = document.createElement(GLOSS_TAGS.has(item.tag) ? item.tag : 'span');
  if (item.content !== undefined) node.append(glossNode(item.content));
  return node;
}
