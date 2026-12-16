// Turns one piece of dictionary content into DOM nodes, for the dictionary page and the reader's
// peek card. Dictionary content is untrusted: it only ever becomes text inside a fixed set of
// elements, and of its attributes only a few known markers are kept, as class names.
const glossNode = (() => {
  const TAGS = new Set(['br', 'div', 'span', 'ul', 'ol', 'li', 'ruby', 'rt', 'rp', 'table', 'thead', 'tbody', 'tr', 'th', 'td', 'details', 'summary']);
  // The data-content and data-class markers of Jitendex that are styled below.
  const MARKS = new Set(['sense-groups', 'sense-group', 'sense', 'glossary', 'part-of-speech-info', 'misc-info', 'field-info', 'dialect-info', 'tag',
    'extra-info', 'extra-box', 'example-sentence', 'example-sentence-a', 'example-sentence-b', 'example-keyword', 'attribution', 'attribution-footnote',
    'xref', 'xref-content', 'xref-glossary', 'antonym', 'antonym-content', 'antonym-glossary', 'reference-label', 'sense-note', 'sense-note-label',
    'lang-source', 'lang-source-label', 'lang-source-wasei', 'info-gloss', 'info-gloss-label', 'forms', 'forms-label', 'redirect-glossary',
    'graphic', 'graphic-attribution', 'registered-trademark', 'form-valid', 'form-pri', 'form-rare', 'form-irr', 'form-out', 'form-old', 'form-special']);

  // The rules travel with the renderer, so every page that uses it looks the same. A constructed
  // sheet is allowed by the content security policy, which forbids inline styles.
  const sheet = new CSSStyleSheet();
  sheet.replaceSync(`
    .gl-plain { white-space: pre-line; }
    .gl-sense-groups, .gl-glossary { list-style: none; margin: 0; padding: 0; }
    .gl-sense-group { margin: 0 0 10px; }
    .gl-sense-group ol, ol.gl-sense-group { margin: 4px 0; padding-left: 22px; }
    .gl-sense { margin: 3px 0; }
    .gl-sense::marker { color: var(--soft); font-size: .85em; }
    .gl-glossary > li { display: inline; }
    .gl-glossary > li + li::before { content: "; "; color: var(--faint); }
    .gl-tag { display: inline-block; margin: 0 6px 2px 0; padding: 0 6px; border-radius: 4px; background: var(--grey-bg); color: var(--grey-ink); font-size: 12px; line-height: 1.6; }
    .gl-part-of-speech-info { background: var(--blue-bg); color: var(--blue-ink); }
    .gl-misc-info { background: var(--yellow-bg); color: var(--yellow-ink); }
    .gl-field-info, .gl-dialect-info { background: var(--green-bg); color: var(--green-ink); }
    .gl-extra-info { margin: 2px 0 6px; font-size: .92em; }
    .gl-extra-box, .gl-sense-note, .gl-info-gloss, .gl-lang-source, .gl-xref, .gl-antonym { margin: 4px 0; padding: 4px 10px; border-radius: var(--radius); background: var(--panel); }
    .gl-example-sentence-a { line-height: 2; }
    .gl-example-sentence-b { color: var(--soft); font-size: .9em; }
    .gl-example-keyword { background: var(--yellow-bg); color: var(--yellow-ink); border-radius: 3px; }
    .gl-reference-label, .gl-sense-note-label, .gl-lang-source-label, .gl-info-gloss-label { margin-right: 6px; color: var(--soft); font-size: .85em; }
    .gl-xref-glossary, .gl-antonym-glossary { color: var(--soft); font-size: .9em; }
    .gl-attribution { margin-top: 6px; color: var(--faint); font-size: 11px; }
    .gl-attribution-footnote, .gl-graphic { display: none; }
    .gl-forms ul { padding-left: 18px; }
    .gl-forms table { display: block; overflow-x: auto; border-collapse: collapse; font-size: .9em; }
    .gl-forms th, .gl-forms td { border: 1px solid var(--line); padding: 2px 8px; text-align: center; font-weight: 400; }
    .gl-form-valid > span::before { content: "○"; }
    .gl-form-pri > span::before { content: "◎"; }
    .gl-form-rare > span::before { content: "△"; }
    .gl-form-irr > span::before { content: "✕"; }
    .gl-form-out > span::before, .gl-form-old > span::before { content: "古"; }
    .gl-form-special { color: var(--soft); }
    .gl-redirect-glossary { color: var(--soft); }
    rt.gl-rt { color: var(--soft); font-size: .55em; }
  `);
  document.adoptedStyleSheets = [...document.adoptedStyleSheets, sheet];

  function node(item, depth) {
    if (typeof item === 'string') return document.createTextNode(item);
    if (depth > 64 || !item || typeof item !== 'object' || item.tag === 'img') return document.createTextNode('');
    if (Array.isArray(item)) {
      const all = document.createDocumentFragment();
      all.append(...item.map(i => node(i, depth + 1)));
      return all;
    }
    // The wrapper around structured content has no element of its own.
    if (item.type === 'structured-content') return node(item.content, depth + 1);
    const el = document.createElement(TAGS.has(item.tag) ? item.tag : 'span');
    if (el.tagName === 'RT') el.classList.add('gl-rt');
    for (const mark of [item.data?.content, item.data?.class]) {
      if (MARKS.has(mark)) el.classList.add('gl-' + mark);
    }
    if (item.lang === 'ja' || item.lang === 'en') el.lang = item.lang;
    if (typeof item.title === 'string') el.title = item.title.slice(0, 200);
    for (const span of ['colSpan', 'rowSpan']) {
      if (Number.isInteger(item[span]) && item[span] > 1 && item[span] < 100) el[span] = item[span];
    }
    if (item.content !== undefined) el.append(node(item.content, depth + 1));
    return el;
  }

  return item => {
    const span = document.createElement('span');
    if (typeof item === 'string') span.className = 'gl-plain';
    span.append(node(item, 0));
    return span;
  };
})();
