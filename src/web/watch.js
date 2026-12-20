// One series (watch?s=) or one episode (watch?s=&e=). Subtitle text only ever becomes text.
const main = document.getElementById('main');
const sheet = document.getElementById('sheet');
const query = new URLSearchParams(location.search);
const series = query.get('s') || '';
const episode = query.get('e');

function el(tag, props, ...children) {
  const node = Object.assign(document.createElement(tag), props);
  node.append(...children);
  return node;
}
const button = (textContent, onclick, className = '') => el('button', { type: 'button', textContent, onclick, className });
const address = params => 'watch?' + new URLSearchParams(params);
const note = (textContent, className = 'note') => el('p', { textContent, className });

async function api(path, body) {
  const options = body && { method: 'POST', headers: { 'content-type': 'application/json' }, body: JSON.stringify(body) };
  const r = await fetch(path, options);
  if (!r.ok) throw new Error((await r.json().catch(() => ({}))).error || 'request failed (' + r.status + ')');
  return r.status === 204 ? null : r.json();
}

const clock = s => Math.floor(s / 60) + ':' + String(Math.floor(s % 60)).padStart(2, '0');

async function list() {
  main.replaceChildren(note('Loading…'));
  const found = await api('api/anime/episodes?' + new URLSearchParams({ s: series }));
  document.title = found.title + ' · hondana';
  main.replaceChildren(
    el('a', { className: 'back', href: 'library#anime', textContent: '‹ Anime' }),
    el('h1', { textContent: found.title }),
    found.episodes.length
      ? el('ul', { className: 'episodes' }, ...found.episodes.map(e => el('li', {},
        el('a', { href: address({ s: series, e: e.id }) },
          el('span', { textContent: e.name }),
          e.watched ? el('span', { className: 'tag green', textContent: 'Watched' })
            : e.position > 1 ? el('span', { className: 'tag yellow', textContent: clock(e.position) }) : ''))))
      : note(found.online ? 'The source lists no episodes.' : 'No video files in this folder.'));
}

async function play() {
  if (series.startsWith('o:')) main.replaceChildren(note('Asking the source…'));
  const info = await api('api/anime/episode?' + new URLSearchParams({ s: series, e: episode }));
  document.title = info.name + ' · ' + info.title;
  const move = (id, text) => id == null ? el('span') : el('a', { className: 'button', href: address({ s: series, e: id }), textContent: text });
  const head = [el('a', { className: 'back', href: address({ s: series }), textContent: '‹ ' + info.title }),
    el('h1', { textContent: info.name })];
  const moves = el('div', { className: 'moves' }, move(info.prev, '‹ Previous episode'), move(info.next, 'Next episode ›'));
  if (!info.video) return main.replaceChildren(...head, note(info.problem, 'error'), moves);

  const video = el('video', { controls: true, playsInline: true, preload: 'metadata', src: info.video });
  video.setAttribute('playsinline', '');
  const said = el('div', { id: 'said', lang: 'ja' });
  const problem = note('', 'error');
  problem.hidden = true;
  const complain = text => { problem.textContent = text; problem.hidden = false; };
  video.addEventListener('error', async () => {
    complain('This browser cannot play this video. The file may use a codec it does not know (such as HEVC or AC-3); hondana does not convert video.');
    if (!info.online) return;
    // An online video is relayed: hondana can say what the source did wrong.
    const asked = video.src;
    const r = await fetch(asked, { headers: { range: 'bytes=0-0' } }).catch(() => null);
    const why = r && !r.ok && (await r.json().catch(() => ({}))).error;
    if (why && video.src === asked) complain(why);
  });

  let lines = [], track = 0, shown = '', looking = 0;
  const found = new Map(); // words of each line already asked for
  const words = n => {
    if (!found.has(n)) {
      found.set(n, api('api/anime/words?' + new URLSearchParams({ s: series, e: episode, t: track, n }))
        .then(r => r.words).catch(e => { found.delete(n); throw e; }));
    }
    return found.get(n);
  };

  // The line being said, or the last one said, which stays up until the next.
  const current = () => {
    let at = -1;
    while (at + 1 < lines.length && lines[at + 1].start <= video.currentTime + .05) at++;
    return at;
  };

  function show(force) {
    const at = current();
    // Lines said at the same time are shown together.
    const on = lines.map((l, n) => n).filter(n => n <= at && (n === at || lines[n].end > video.currentTime));
    const key = on.join();
    if (key === shown && !force) return;
    shown = key;
    said.replaceChildren(...on.map(n => {
      const p = el('p', { textContent: lines[n].text });
      words(n).then(list => p.replaceChildren(...list.map((w, token) => {
        if (!w.status) return w.text;
        return button(w.text, () => open(n, token), w.status);
      }))).catch(() => {});
      return p;
    }));
    if (at >= 0) for (const n of [at + 1, at + 2]) if (n < lines.length) words(n).catch(() => {});
  }

  let resume = false;
  function close() {
    if (sheet.hidden) return;
    sheet.hidden = true;
    looking++;
    if (resume) video.play();
  }

  async function open(n, token) {
    if (sheet.hidden) resume = !video.paused;
    video.pause();
    const mine = ++looking;
    const list = await words(n);
    const w = list[token];
    const state = el('p', { className: 'note' });
    state.setAttribute('role', 'status');
    const mark = status => api('api/read/word', { term: w.term, reading: w.reading, status }).then(r => {
      state.textContent = 'Marked as ' + r.status + '.';
      found.clear();
      show(true);
    }).catch(e => { state.textContent = e.message; });
    const add = button('Add card', () => {
      add.disabled = true;
      api('api/anime/collect', { s: series, e: episode, t: track, n, token }).then(r => {
        state.textContent = r.existed ? 'You already have this card.' : 'Card added to the Anime deck.';
        found.clear();
        show(true);
      }).catch(e => { add.disabled = false; state.textContent = e.message; });
    }, 'primary');
    const dictionary = el('div', {}, note('Looking it up…'));
    sheet.replaceChildren(
      el('h2', { lang: 'ja', textContent: w.term }),
      note([w.reading, w.gloss].filter(Boolean).join(' · ')),
      el('div', { className: 'controls' }, add, button('Know it', () => mark('known')), button('Ignore', () => mark('ignored')), button('Close', close)),
      state, dictionary);
    sheet.hidden = false;
    sheet.focus({ preventScroll: true });

    const text = lines[n].text.replace(/\n/g, '');
    let at = 0, cursor = 0;
    for (let i = 0; i <= token; i++) {
      at = Math.max(text.indexOf(list[i].text, cursor), 0);
      cursor = at + list[i].text.length;
    }
    try {
      const params = new URLSearchParams({ text, index: new TextEncoder().encode(text.slice(0, at)).length, language: 'japanese' });
      const { terms } = await api('api/popup-dictionary/lookup?' + params);
      if (mine !== looking) return;
      dictionary.replaceChildren(...terms.length ? terms.slice(0, 6).map(entry) : [note('No dictionary entry for this word.')]);
    } catch {
      dictionary.replaceChildren(note('The dictionary did not answer.'));
    }
  }

  function entry(term) {
    const head = term.furigana.map(([base, reading]) => reading ? el('ruby', {}, base, el('rt', { textContent: reading })) : base);
    return el('section', { className: 'entry' }, el('h3', { lang: 'ja' }, ...head),
      el('ol', {}, ...term.glossary.map(g => el('li', {}, ...[].concat(g.content).map(c => el('div', {}, glossNode(c)))))));
  }

  // Previous, again and next line.
  function jump(by) {
    if (!lines.length) return;
    close();
    let n = current() + by;
    // Back goes to the start of this line first, unless it has only just begun.
    if (by < 0 && current() >= 0 && video.currentTime - lines[current()].start > 1.5) n = current();
    n = Math.min(Math.max(n, 0), lines.length - 1);
    video.currentTime = lines[n].start;
    video.play();
  }

  const speed = el('select', { ariaLabel: 'Speed' }, ...[0.6, 0.75, 0.9, 1, 1.25, 1.5].map(v => el('option', { value: v, textContent: v + '×' })));
  let rate = 1;
  try { rate = +localStorage.getItem('anime-speed') || 1; } catch { /* private mode */ }
  speed.value = rate;
  speed.onchange = () => {
    video.defaultPlaybackRate = video.playbackRate = +speed.value;
    try { localStorage.setItem('anime-speed', speed.value); } catch { /* private mode */ }
  };
  speed.onchange();

  const controls = el('div', { className: 'controls' },
    button('‹ Line', () => jump(-1)), button('Repeat', () => jump(0)), button('Line ›', () => jump(1)), speed);
  // Online episodes have no subtitles, but may come in several qualities.
  const parts = info.online ? [...head, video, el('div', { className: 'controls' }, speed), problem] : [...head, video, said, controls, problem];
  if (info.online && info.qualities.length > 1) {
    const quality = el('select', { ariaLabel: 'Quality' }, ...info.qualities.map((name, i) => el('option', { value: i, textContent: name || 'Video ' + (i + 1) })));
    quality.value = info.quality;
    quality.onchange = () => {
      const at = video.currentTime, playing = !video.paused;
      problem.hidden = true;
      video.src = info.video.replace(/q=\d+$/, 'q=' + quality.value);
      video.addEventListener('loadedmetadata', () => {
        video.currentTime = at;
        if (playing) video.play();
      }, { once: true });
    };
    parts[parts.indexOf(problem) - 1].prepend(quality);
  }

  async function load() {
    found.clear();
    shown = null;
    try {
      lines = (await api('api/anime/lines?' + new URLSearchParams({ s: series, e: episode, t: track }))).lines;
      problem.hidden = true;
      if (!lines.length) complain('No lines in this subtitle file.');
    } catch (e) {
      lines = [];
      complain(e.message);
    }
    show(true);
  }
  if (info.subtitles.length > 1) {
    const picker = el('select', { className: 'tracks', ariaLabel: 'Subtitles' }, ...info.subtitles.map((name, i) => el('option', { value: i, textContent: name })));
    picker.onchange = () => { close(); track = +picker.value; load(); };
    parts.push(picker);
  }
  parts.push(moves);
  main.replaceChildren(...parts);
  if (info.subtitles.length) load();
  else if (!info.online) complain('No subtitles. Put a .srt, .vtt or .ass file with the same name beside the video.');

  // Start where it was left, unless that was the very end.
  video.addEventListener('loadedmetadata', () => {
    if (info.position > 2 && info.position < video.duration - 5) video.currentTime = info.position;
  }, { once: true });
  let saved = info.position, ready = false;
  video.addEventListener('playing', () => { ready = true; });
  const save = () => {
    if (!ready || Math.abs(video.currentTime - saved) < 1) return;
    saved = video.currentTime;
    fetch('api/anime/progress', { method: 'POST', keepalive: true, headers: { 'content-type': 'application/json' },
      body: JSON.stringify({ s: series, e: episode, position: saved, watched: saved > video.duration * .9 }) });
  };
  video.addEventListener('timeupdate', () => { show(); if (Math.abs(video.currentTime - saved) >= 5) save(); });
  video.addEventListener('seeked', () => show());
  video.addEventListener('pause', save);
  video.addEventListener('play', () => { if (!sheet.hidden) { resume = false; close(); } });
  addEventListener('pagehide', save);
  addEventListener('keydown', e => {
    if (e.key === 'Escape') return close();
    if (e.target.closest('input, select, video, button') || e.metaKey || e.ctrlKey) return;
    if (e.key === 'ArrowLeft') jump(-1);
    else if (e.key === 'ArrowRight') jump(1);
    else if (e.key === 'r') jump(0);
    else if (e.key === ' ') video.paused ? video.play() : video.pause();
    else return;
    e.preventDefault();
  });
}

(episode == null ? list() : play()).catch(e => {
  main.replaceChildren(el('a', { className: 'back', href: 'library#anime', textContent: '‹ Anime' }), note(e.message, 'error'));
});
