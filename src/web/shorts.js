// The Shorts feed. Titles and channel names are YouTube's text and only ever become text; an id
// is checked before it goes in an address. Only the Short on show plays; the next one is loaded
// paused, and the rest are empty until they come near.
const feed = document.getElementById('feed');
const count = document.getElementById('count');
const up = document.getElementById('up');
const down = document.getElementById('down');
const order = document.getElementById('order');
const bar = document.querySelector('.bar');
const scoring = bar.insertBefore(el0('span', { id: 'scoring', 'aria-live': 'polite' }), order);
const NAMES = { best: '80% known', listed: 'All videos' };
let how = 'best';
try { how = localStorage.getItem('shorts-order') === 'listed' ? 'listed' : 'best'; } catch {}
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
  count.textContent = (i + 1) + ' / ' + videos.length;
  up.disabled = i === 0;
  down.disabled = i === videos.length - 1;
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

function draw(found) {
  videos = found.videos;
  slides.length = 0;
  here = -1;
  const seen = new IntersectionObserver(entries => {
    for (const e of entries) if (e.isIntersecting) show(+e.target.dataset.i);
  }, { root: feed, threshold: 0.6 });
  feed.replaceChildren(...videos.map((v, i) => {
    const stage = el('div', { className: 'stage' });
    const known = estimate(v.known);
    const info = el('div', { className: 'info' }, el('b', { textContent: v.title, lang: 'ja' }), el('span', { textContent: v.channel }), known);
    const node = el('section', { className: 'slide' }, stage, info);
    node.dataset.i = i;
    node.setAttribute('aria-label', v.title);
    slides.push({ node, stage, known, frame: null, mode: null });
    seen.observe(node);
    return node;
  }));
  const start = Math.max(videos.findIndex(v => v.id === found.position), 0);
  feed.scrollTop = start * feed.clientHeight;
  feed.focus({ preventScroll: true });
  follow(found.scoring);
}

// While captions are being fetched, the estimates on show are updated in place. The order is
// not: Shorts must not move under a thumb. The next load uses what was found.
function follow(pending) {
  clearTimeout(poll);
  scoring.textContent = pending ? 'Reading captions…' : '';
  if (!pending) return;
  poll = setTimeout(async () => {
    try {
      const found = await api('api/shorts/scores');
      videos.forEach((v, i) => found.scores[v.id] && paint(slides[i].known, found.scores[v.id]));
      if (found.scoring) return follow(found.scoring);
      scoring.textContent = how === 'best' ? 'Better order next time' : '';
    } catch {}
  }, 4000);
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

order.onclick = () => {
  how = how === 'best' ? 'listed' : 'best';
  try { localStorage.setItem('shorts-order', how); } catch {}
  start().catch(fail);
};

function fail(e) {
  say(el('p', { className: 'error', textContent: e.message }), el('a', { href: 'library#shorts', textContent: 'Back to the library' }));
}

async function start() {
  clearTimeout(poll);
  scoring.textContent = '';
  say(el('p', { textContent: 'Looking for Shorts…' }));
  const found = await api('api/shorts?order=' + how);
  order.hidden = !found.configured || !found.sources.length;
  order.textContent = NAMES[how];
  order.title = how === 'best' ? 'Only videos where you know at least 80% of the words, nearest first. Tap to show every video in the order the sources list them.' : 'The order the sources list them in. Tap for the best order for you.';
  const library = el('a', { href: 'library#shorts', textContent: 'Open the Shorts page of the library' });
  if (!found.configured) {
    return say(el('p', { textContent: 'Shorts are not set up. Set HONDANA_SHORTS to the address of the Shorts helper (deploy/shorts.sh) and start hondana again.' }), library);
  }
  if (!found.sources.length) {
    return say(el('p', { textContent: 'Add a Japanese channel or a search term to fill the feed.' }), library);
  }
  if (!found.videos.length && how === 'best' && !found.error) {
    if (found.scoring) {
      poll = setTimeout(() => start().catch(fail), 10000);
      return say(el('p', { textContent: 'Checking how much of each video you know…' }), library);
    }
    return say(el('p', { textContent: 'No Short found where you know 80% of the words yet. Tap "' + NAMES.best + '" above to show every video.' }), library);
  }
  if (!found.videos.length) {
    return say(el('p', { textContent: 'No Japanese Shorts were found.' }),
      found.error ? el('p', { className: 'error', textContent: found.error }) : '', library);
  }
  draw(found);
}

start().catch(fail);
