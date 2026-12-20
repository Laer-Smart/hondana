// Extension repositories and extensions: of Suwayomi (#extensions) and of miwayomi
// (#anime-extensions). Loaded before library.js, whose helpers it uses when called.
// Names and links come from strangers: text only.
const SHOWN = 100; // extensions drawn at a time

const MANGA_EXTENSIONS = { api: (path, body) => api(path, body), back: '#add', draw: c => extensions(c) };

async function extensions(current, params, of = MANGA_EXTENSIONS) {
  const api = of.api;
  const found = await api('/extensions');
  if (!current()) return;
  const failure = note('', 'error');
  failure.setAttribute('role', 'alert');
  failure.hidden = true;
  const said = status();

  // Makes one change, then draws the page again.
  const change = (button, path, body) => {
    button.disabled = true;
    failure.hidden = true;
    said.textContent = 'Working…';
    return api(path, body)
      .then(() => path === '/repos' && api('/extensions', { action: 'refresh' }))
      .then(() => current() && of.draw(current))
      .catch(e => {
        button.disabled = false;
        said.textContent = '';
        failure.textContent = e.message;
        failure.hidden = false;
      });
  };
  const act = (text, path, body, label, extra = '') => {
    const button = el('button', { type: 'button', textContent: text, className: extra });
    if (label) button.setAttribute('aria-label', label);
    button.onclick = () => change(button, path, body);
    return button;
  };

  const link = el('input', { type: 'url', required: true, placeholder: 'https://…', ariaLabel: 'Repository link', autocomplete: 'off' });
  const addRepo = el('button', { className: 'primary', textContent: 'Add' });
  const form = el('form', { className: 'search' }, link, addRepo);
  form.onsubmit = e => {
    e.preventDefault();
    change(addRepo, '/repos', { url: link.value, add: true });
  };
  const repos = el('ul', { className: 'repos' }, ...found.repos.map(url => el('li', {},
    el('span', { textContent: url }), act('Remove', '/repos', { url, add: false }, 'Remove ' + url))));

  const row = x => {
    const icon = el('img', { alt: '', loading: 'lazy', width: 32, height: 32 });
    if (x.icon) icon.src = 'api/library/extensions/icon?' + new URLSearchParams({ apk: x.icon });
    icon.addEventListener('error', () => icon.removeAttribute('src'), { once: true });
    const about = [x.lang, x.version, x.repo, x.nsfw && '18+', x.obsolete && 'obsolete'].filter(Boolean).join(' · ');
    const buttons = el('span', { className: 'buttons' });
    const button = (text, action, extra) => act(text, '/extensions', { action, id: x.id }, text + ' ' + x.name, extra);
    if (x.update) buttons.append(button('Update', 'update', 'primary'));
    buttons.append(x.installed ? button('Remove', 'uninstall') : button('Install', 'install'));
    return el('li', {}, icon, el('span', { className: 'about-extension' }, el('b', { textContent: x.name }), el('small', { textContent: about })), buttons);
  };

  const filter = el('input', { type: 'search', placeholder: 'Find an extension', ariaLabel: 'Find an extension', autocomplete: 'off' });
  const language = el('select', { ariaLabel: 'Language' }, el('option', { value: '', textContent: 'All languages' }),
    ...[...new Set(found.extensions.map(x => x.lang).filter(Boolean))].sort().map(l => el('option', { value: l, textContent: l })));
  const list = el('ul', { className: 'extensions' });
  const more = el('button', { type: 'button' });
  let limit = SHOWN;
  const draw = () => {
    const wanted = plain(filter.value.trim());
    const matching = found.extensions.filter(x => (!language.value || x.lang === language.value) && plain(x.name).includes(wanted));
    list.replaceChildren(...matching.slice(0, limit).map(row));
    more.hidden = matching.length <= limit;
    more.textContent = 'Show more (' + (matching.length - limit) + ' left)';
  };
  filter.oninput = language.onchange = () => { limit = SHOWN; draw(); };
  more.onclick = () => { limit += SHOWN; draw(); };
  draw();

  main.replaceChildren(
    back(of.back, 'Sources'),
    el('div', { className: 'titlebar' }, el('h1', { textContent: 'Extensions' }),
      of === MANGA_EXTENSIONS ? act('Check for updates', '/extensions', { action: 'refresh' }) : ''),
    failure, said, found.error ? note(found.error, 'error') : '',
    el('h2', { textContent: 'Repositories' }),
    note('Extensions come from repositories that you add. They run code on your ' + found.server + ', so only add ones you trust.'),
    repos, form,
    el('h2', { textContent: 'Extensions' }),
    el('div', { className: 'tools' }, filter, language),
    list, more);
}
