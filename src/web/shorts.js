// The Shorts feed. Titles and channel names are YouTube's text and only ever become text; an id
// is checked before it goes in an address. Only the Short on show plays; the next one is loaded
// paused, and the rest are empty until they come near.
const feed = document.getElementById('feed');
const count = document.getElementById('count');
const up = document.getElementById('up');
const down = document.getElementById('down');
const bar = document.querySelector('.bar');
const scoring = bar.appendChild(el0('span', { id: 'scoring', 'aria-live': 'polite' }));
const how = 'best';
let poll = 0;
const ID = /^[A-Za-z0-9_-]{11}$/;
const slides = [];
let videos = [];
let here = -1;
let saving = 0;

function el0(tag, attrs) {
  const node = document.createElement(tag);
  for (const [k, v] of Object.entries(attrs)) node.setAttribute(k, v);
  return node;
}

function el(tag, props, ...children) {
  const node = Object.assign(document.createElement(tag), props);
  node.append(...children);
  return node;
}

async function api(path, body) {
  const options = body && { method: 'POST', headers: { 'content-type': 'application/json' }, body: JSON.stringify(body) };
  const r = await fetch(path, options);
  if (!r.ok) throw new Error((await r.json().catch(() => ({}))).error || 'request failed (' + r.status + ')');
  return r.status === 204 ? null : r.json();
}

function say(...parts) {
  feed.replaceChildren(el('div', { className: 'say' }, ...parts));
  count.textContent = '';
}

function embed(id, play) {
  if (!ID.test(id)) throw new Error('not a video id');
  const params = new URLSearchParams({ autoplay: play ? 1 : 0, playsinline: 1, loop: 1, playlist: id, rel: 0,
    modestbranding: 1, hl: 'ja', cc_load_policy: 1, cc_lang_pref: 'ja' });
  return 'https://www.youtube-nocookie.com/embed/' + id + '?' + params;
}

// Loads the player of slide i, playing or paused, or takes it away.
function mount(i, mode) {
  const slide = slides[i];
  if (!slide) return;
  let frame = slide.frame;
  if (!mode) return frame && (frame.remove(), slide.frame = slide.mode = null);
  if (frame && slide.mode === mode) return;
  if (!frame) {
    frame = el('iframe', { title: videos[i].title, referrerPolicy: 'strict-origin-when-cross-origin', loading: 'eager' });
    frame.allow = 'autoplay; encrypted-media; picture-in-picture; fullscreen';
    frame.allowFullscreen = true;
    slide.stage.prepend(frame);
    slide.frame = frame;
  }
  slide.mode = mode;
  frame.src = embed(videos[i].id, mode === 'play');
}

function show(i) {
  if (i === here) return;
  here = i;
  slides.forEach((_, j) => mount(j, j === i ? 'play' : j === i + 1 ? 'paused' : null));
  nav();
  clearTimeout(saving);
  // Not at once: swiping past a few Shorts is not a place to come back to.
  saving = setTimeout(() => api('api/shorts/position', { id: videos[i].id }).catch(() => {}), 1000);
}

function go(by) {
  const to = Math.min(Math.max(here + by, 0), slides.length - 1);
  const calm = matchMedia('(prefers-reduced-motion: reduce)').matches;
  slides[to]?.node.scrollIntoView({ behavior: calm ? 'auto' : 'smooth' });
  feed.focus({ preventScroll: true });
}

// What the estimate says, in words. The text is made here from numbers, never taken from the answer.
function estimate(known) {
  const say = el('span', { className: 'known' });
  paint(say, known);
  return say;
}

function paint(say, known) {
  const percent = Number.isInteger(known?.percent) ? known.percent : null;
  say.classList.toggle('near', percent !== null && percent >= 70 && percent <= 95 && known.basis === 'captions');
  say.classList.toggle('weak', known?.basis !== 'captions');
  if (percent === null) {
    say.textContent = "can't tell how much you know";
  } else {
    say.textContent = 'about ' + percent + '% known' + (known.basis === 'title' ? ' · title only' : '');
  }
}

const seen = new IntersectionObserver(entries => {
  for (const e of entries) if (e.isIntersecting) show(+e.target.dataset.i);
}, { root: feed, threshold: 0.6 });

function slideFor(v, i) {
  const stage = el('div', { className: 'stage' });
  const known = estimate(v.known);
  const info = el('div', { className: 'info' }, el('b', { textContent: v.title, lang: 'ja' }), el('span', { textContent: v.channel }), known);
  const node = el('section', { className: v.wide ? 'slide wide' : 'slide' }, stage, info);
  node.dataset.i = i;
  node.setAttribute('aria-label', v.title);
  slides.push({ node, stage, known, frame: null, mode: null });
  seen.observe(node);
  return node;
}

function nav() {
  if (here >= 0) {
    count.textContent = (here + 1) + ' / ' + videos.length;
    up.disabled = here === 0;
    down.disabled = here === videos.length - 1;
  }
}

function draw(found) {
  videos = found.videos.slice();
  slides.length = 0;
  here = -1;
  feed.replaceChildren(...videos.map(slideFor));
  const start = Math.max(videos.findIndex(v => v.id === found.position), 0);
  feed.scrollTop = start * feed.clientHeight;
  feed.focus({ preventScroll: true });
  // The first Short is ready before the observer has looked: its player loads at once.
  if (here < 0) show(start);
  follow(found);
}

// New videos that now pass go on the end: the one being watched, and the order before it, stay
// as they are. Estimates already on show are updated in place.
function add(found) {
  const had = new Set(videos.map(v => v.id));
  for (const v of found.videos) {
    if (had.has(v.id)) {
      const i = videos.findIndex(w => w.id === v.id);
      paint(slides[i].known, v.known);
    } else {
      videos.push(v);
      feed.append(slideFor(v, videos.length - 1));
    }
  }
  if (here >= 0) mount(here + 1, 'paused');
  nav();
}

// The progress line, from numbers only.
function line(p) {
  if (!p || !p.total) return '';
  return 'Checked ' + p.checked + ' of ' + p.total + ' videos, ' + p.matching + (p.matching === 1 ? ' matches' : ' match') +
    (p.resting ? ' · waiting for YouTube' : '');
}

// While videos are still being checked, the page asks again and adds what passes 80%.
function follow(found) {
  clearTimeout(poll);
  scoring.textContent = found.scoring ? line(found.progress) : '';
  if (!found.scoring) return;
  poll = setTimeout(async () => {
    try {
      const next = await api('api/shorts?order=' + how);
      if (!videos.length && next.videos.length) draw(next);
      else if (!videos.length) empty(next);
      else {
        add(next);
        follow(next);
      }
      if (videos.length && !next.scoring) scoring.textContent = '';
    } catch {
      follow(found);
    }
  }, videos.length ? 8000 : 3000);
}

addEventListener('keydown', e => {
  if (e.altKey || e.ctrlKey || e.metaKey) return;
  const by = { ArrowDown: 1, j: 1, PageDown: 1, ArrowUp: -1, k: -1, PageUp: -1 }[e.key];
  if (by) {
    e.preventDefault();
    go(by);
  }
});
up.onclick = () => go(-1);
down.onclick = () => go(1);
// A click in a player gives it the keyboard; the arrow keys are for moving between Shorts.
addEventListener('blur', () => setTimeout(() => document.activeElement?.tagName === 'IFRAME' && feed.focus({ preventScroll: true }), 0));

// Hides the video on show, or all of its channel, for good, and goes on to the next one.
async function hide(what) {
  const v = videos[here];
  if (!v) return;
  const next = videos[here + 1] || videos[here - 1];
  try {
    if (next) await api('api/shorts/position', { id: next.id });
    await api('api/shorts/hide', what === 'channel' ? { channel: v.channel } : { id: v.id });
    await start();
  } catch (e) { fail(e); }
}
document.getElementById('hide-video').onclick = () => hide('video');
document.getElementById('hide-channel').onclick = () => hide('channel');

function fail(e) {
  say(el('p', { className: 'error', textContent: e.message }), el('a', { href: 'library#shorts', textContent: 'Back to the library' }));
}

function empty(found) {
  const library = el('a', { href: 'library#shorts', textContent: 'Open the Shorts page of the library' });
  if (!found.configured) {
    return say(el('p', { textContent: 'Shorts are not set up. Set HONDANA_SHORTS to the address of the Shorts helper (deploy/shorts.sh) and start hondana again.' }), library);
  }
  if (!found.sources.length) {
    return say(el('p', { textContent: 'Add a Japanese channel or a search term to fill the feed.' }), library);
  }
  if (found.scoring) {
    // Nothing passes yet: say how far it is, and look again.
    say(el('p', { textContent: line(found.progress) || 'Looking for Shorts…' }),
      el('p', { textContent: 'Videos appear here as they pass: you know 80% of their words.' }), library);
    return follow(found);
  }
  if (!found.progress?.total) {
    return say(el('p', { textContent: 'No Japanese Shorts were found.' }),
      found.error ? el('p', { className: 'error', textContent: found.error }) : '', library);
  }
  say(el('p', { textContent: 'No Short found where you know 80% of the words yet. Add more channels or search terms, or mark the words you know.' }), library);
}

async function start() {
  document.getElementById('hide').hidden = true;
  clearTimeout(poll);
  scoring.textContent = '';
  // What is kept answers at once: the "looking" text only shows if that takes a moment.
  const waiting = setTimeout(() => say(el('p', { textContent: 'Looking for Shorts…' })), 600);
  const found = await api('api/shorts?order=' + how).finally(() => clearTimeout(waiting));
  if (!found.videos.length) return empty(found);
  document.getElementById('hide').hidden = false;
  draw(found);
}

start().catch(fail);
