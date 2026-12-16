// The command menu: Ctrl+K / ⌘K, or any element with data-palette. It goes to a page or a manga,
// and looks up a typed Japanese word. It needs only tokens.css from the page it is on: it brings
// its own styles as a constructed stylesheet, inside a shadow root the page's rules cannot reach.
(() => {
  const PAGES = [
    ['Home', './'], ['Library', 'library'], ['Review', './#review'], ['Dictionary', 'dictionary'], ['Words', 'words'], ['Progress', 'progress'], ['Paperback', 'paperback'],
  ];
  const JAPANESE = /[぀-ヿ㐀-鿿ｦ-ﾟ々]/;
  const LIMIT = 8; // manga shown at once

  const CSS = `
    dialog { box-sizing: border-box; width: min(560px, calc(100vw - 24px)); max-width: none; max-height: min(480px, calc(100dvh - 24px));
      margin: 12vh auto auto; padding: 0; border: 0; border-radius: 10px; background: var(--paper); color: var(--ink);
      box-shadow: var(--shadow); font: 15px/1.45 var(--font); text-align: left; overflow: hidden; }
    dialog[open] { display: flex; flex-direction: column; }
    dialog::backdrop { background: rgba(15, 15, 15, .45); }
    @media (max-width: 600px) { dialog { margin-top: calc(12px + env(safe-area-inset-top)); max-height: 70dvh; } }
    .top { display: flex; align-items: center; border-bottom: 1px solid var(--line); }
    input { flex: 1; min-width: 0; min-height: 52px; padding: 0 16px; border: 0; outline: 0; background: none; color: inherit; font: inherit; font-size: 17px; }
    input::placeholder { color: var(--soft); }
    button { min-width: 60px; min-height: 52px; border: 0; background: none; color: var(--soft); font: 13px var(--font); cursor: pointer; }
    button:focus-visible { outline: 2px solid var(--accent); outline-offset: -4px; }
    ul { margin: 0; padding: 6px; overflow-y: auto; overscroll-behavior: contain; list-style: none; }
    .group { padding: 8px 10px 4px; font-size: 12px; font-weight: 600; color: var(--soft); }
    [role=option] { display: flex; align-items: center; gap: 12px; min-height: 44px; padding: 4px 10px; border-radius: 6px; cursor: pointer; }
    [role=option][aria-selected=true] { background: var(--hover); box-shadow: inset 2px 0 0 var(--accent); }
    .label { flex: 1; min-width: 0; overflow-wrap: anywhere; }
    .hint { max-width: 50%; overflow: hidden; white-space: nowrap; text-overflow: ellipsis; font-size: 13px; color: var(--soft); }
    .none { padding: 12px 16px; color: var(--soft); }
    .none[hidden] { display: none; }
  `;

  const make = (tag, props, ...children) => {
    const node = Object.assign(document.createElement(tag), props);
    node.append(...children);
    return node;
  };
  const attributes = (node, list) => {
    for (const [name, value] of Object.entries(list)) node.setAttribute(name, value);
    return node;
  };
  const plain = text => text.normalize('NFKC').toLowerCase().replace(/[ァ-ヶ]/g, c => String.fromCharCode(c.charCodeAt(0) - 0x60));
  const json = path => fetch(path).then(r => (r.ok ? r.json() : null)).catch(() => null);

  let dialog, input, list, status;
  let manga = [];
  let recent = [];
  let found = ''; // the dictionary's short answer for what is typed
  let options = [];
  let active = 0;
  let timer = 0;

  function build() {
    const host = make('div', { id: 'palette' });
    const root = host.attachShadow({ mode: 'open' });
    const sheet = new CSSStyleSheet();
    sheet.replaceSync(CSS);
    root.adoptedStyleSheets = [sheet];
    input = attributes(make('input', { type: 'text', placeholder: 'Search manga, pages, 日本語', autocomplete: 'off', spellcheck: false, enterKeyHint: 'go' }),
      { role: 'combobox', 'aria-label': 'Search manga and pages, or look up a word', 'aria-expanded': 'true', 'aria-controls': 'results', 'aria-autocomplete': 'list' });
    list = attributes(make('ul', { id: 'results' }), { role: 'listbox', 'aria-label': 'Results' });
    status = attributes(make('div', { className: 'none' }), { role: 'status' });
    const close = make('button', { type: 'button', textContent: 'Close', onclick: () => dialog.close() });
    dialog = attributes(make('dialog', {}, make('div', { className: 'top' }, input, close), list, status), { 'aria-label': 'Command menu' });
    root.append(dialog);

    input.addEventListener('input', () => { active = 0; found = ''; draw(); lookUp(); });
    input.addEventListener('keydown', keys);
    dialog.addEventListener('click', e => e.target === dialog && dialog.close());
    // What is typed here is not a shortcut of the page underneath.
    for (const type of ['keydown', 'keyup', 'keypress']) host.addEventListener(type, e => e.stopPropagation());
    document.body.append(host);
  }

  function keys(e) {
    // Enter and the arrows also drive a Japanese keyboard while it is composing.
    if (e.isComposing || e.keyCode === 229) return;
    if ((e.metaKey || e.ctrlKey) && e.key.toLowerCase() === 'k') {
      e.preventDefault();
      dialog.close();
    } else if (e.key === 'ArrowDown' || e.key === 'ArrowUp') {
      e.preventDefault();
      if (!options.length) return;
      active = (active + (e.key === 'ArrowDown' ? 1 : -1) + options.length) % options.length;
      mark();
    } else if (e.key === 'Enter') {
      e.preventDefault();
      options[active]?.click();
    }
  }

  // The first meaning in the dictionary, shown beside the look-up, so often nothing else is needed.
  function lookUp() {
    clearTimeout(timer);
    const text = input.value.trim();
    if (!JAPANESE.test(text)) return;
    timer = setTimeout(async () => {
      const answer = await json('api/popup-dictionary/lookup?' + new URLSearchParams({ text, index: 0, language: 'japanese' }));
      const term = answer?.terms?.[0];
      if (!term || input.value.trim() !== text) return;
      // Dictionary content is untrusted: only its text is taken.
      const words = item => typeof item === 'string' ? item : Array.isArray(item) ? item.map(words).join(' ')
        : item && item.tag !== 'img' && item.tag !== 'rt' ? words(item.content ?? '') : '';
      const reading = (term.furigana || []).map(([base, kana]) => kana || base).join('');
      found = [reading, words(term.glossary?.[0]?.content?.[0] ?? '').trim()].filter(Boolean).join(' · ');
      draw();
    }, 200);
  }

  function groups() {
    const text = input.value.trim();
    const wanted = plain(text);
    const has = name => plain(name).includes(wanted);
    const pages = PAGES.filter(([name]) => !wanted || has(name)).map(([label, href]) => ({ label, href }));
    if (!wanted) {
      const carryOn = recent.slice(0, 3).map(r => ({ label: r.title, hint: r.chapter, href: 'read?' + new URLSearchParams({ m: r.m, c: r.c }) }));
      return [['Continue reading', carryOn], ['Go to', pages]];
    }
    const titles = manga.filter(m => has(m.title)).slice(0, LIMIT)
      .map(m => ({ label: m.title, hint: m.unread ? m.unread + ' unread' : '', href: 'library#manga?' + new URLSearchParams({ m: m.key }) }));
    const word = JAPANESE.test(text)
      ? [{ label: 'Look up 「' + text + '」', hint: found || 'Dictionary', href: 'dictionary?' + new URLSearchParams({ q: text }) }] : [];
    // A title that matches comes before looking the same words up.
    return [['Manga', titles], ['Dictionary', word], ['Go to', pages]];
  }

  function mark() {
    options.forEach((node, i) => node.setAttribute('aria-selected', String(i === active)));
    const node = options[active];
    if (node) input.setAttribute('aria-activedescendant', node.id);
    else input.removeAttribute('aria-activedescendant');
    node?.scrollIntoView({ block: 'nearest' });
  }

  function draw() {
    options = [];
    const parts = [];
    for (const [name, items] of groups()) {
      if (!items.length) continue;
      parts.push(attributes(make('li', { className: 'group', textContent: name }), { role: 'presentation' }));
      for (const item of items) {
        const i = options.length;
        const node = attributes(make('li', { id: 'option-' + i }, make('span', { className: 'label', textContent: item.label }),
          make('span', { className: 'hint', textContent: item.hint || '' })), { role: 'option' });
        node.addEventListener('click', () => {
          dialog.close();
          location.assign(item.href);
        });
        node.addEventListener('pointermove', () => { if (active !== i) { active = i; mark(); } });
        options.push(node);
        parts.push(node);
      }
    }
    list.replaceChildren(...parts);
    status.textContent = options.length ? '' : 'Nothing matches.';
    status.hidden = options.length > 0;
    active = Math.min(active, Math.max(0, options.length - 1));
    mark();
  }

  function open() {
    if (!dialog) build();
    if (dialog.open) return;
    input.value = '';
    found = '';
    active = 0;
    draw();
    // A modal dialog keeps focus inside, closes on Escape and gives focus back.
    dialog.showModal();
    input.focus();
    json('api/library').then(shelf => { if (shelf) { manga = shelf.manga || []; draw(); } });
    json('api/read/stats').then(stats => { if (stats) { recent = stats.recent || []; draw(); } });
  }

  document.addEventListener('keydown', e => {
    if ((e.metaKey || e.ctrlKey) && !e.shiftKey && !e.altKey && e.key.toLowerCase() === 'k') {
      e.preventDefault();
      open();
    }
  });
  document.addEventListener('click', e => {
    if (e.target.closest?.('[data-palette]')) { e.preventDefault(); open(); }
  });
  // ⌘K means nothing on a keyboard without ⌘.
  if (!/Mac|iPhone|iPad/.test(navigator.platform)) for (const key of document.querySelectorAll('[data-palette] kbd')) key.textContent = 'Ctrl K';
  window.hondanaPalette = { open };
})();

// The sidebar's Library group stays as it was left.
{
  const group = document.querySelector('details.lib');
  if (group) {
    group.open = localStorage.getItem('library-group') !== 'closed';
    group.addEventListener('toggle', () => localStorage.setItem('library-group', group.open ? 'open' : 'closed'));
  }
}
