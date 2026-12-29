// The Shorts feed. Titles and channel names are YouTube's text and only ever become text; an id
// is checked before it goes in an address. Only the Short on show plays; the next one is loaded
// paused, and the rest are empty until they come near.
const feed = document.getElementById('feed');
const count = document.getElementById('count');
const up = document.getElementById('up');
const down = document.getElementById('down');
const ID = /^[A-Za-z0-9_-]{11}$/;
const slides = [];
let videos = [];
let here = -1;
let saving = 0;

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

function draw(found) {
  videos = found.videos;
  const seen = new IntersectionObserver(entries => {
    for (const e of entries) if (e.isIntersecting) show(+e.target.dataset.i);
  }, { root: feed, threshold: 0.6 });
  feed.replaceChildren(...videos.map((v, i) => {
    const stage = el('div', { className: 'stage' });
    const info = el('div', { className: 'info' }, el('b', { textContent: v.title, lang: 'ja' }), el('span', { textContent: v.channel }));
    const node = el('section', { className: 'slide' }, stage, info);
    node.dataset.i = i;
    node.setAttribute('aria-label', v.title);
    slides.push({ node, stage, frame: null, mode: null });
    seen.observe(node);
    return node;
  }));
  const start = Math.max(videos.findIndex(v => v.id === found.position), 0);
  feed.scrollTop = start * feed.clientHeight;
  feed.focus({ preventScroll: true });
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

async function start() {
  say(el('p', { textContent: 'Looking for Shorts…' }));
  const found = await api('api/shorts');
  const library = el('a', { href: 'library#shorts', textContent: 'Open the Shorts page of the library' });
  if (!found.configured) {
    return say(el('p', { textContent: 'Shorts are not set up. Set HONDANA_SHORTS to the address of the Shorts helper (deploy/shorts.sh) and start hondana again.' }), library);
  }
  if (!found.sources.length) {
    return say(el('p', { textContent: 'Add a Japanese channel or a search term to fill the feed.' }), library);
  }
  if (!found.videos.length) {
    return say(el('p', { textContent: 'No Japanese Shorts were found.' }),
      found.error ? el('p', { className: 'error', textContent: found.error }) : '', library);
  }
  draw(found);
}

start().catch(e => say(el('p', { className: 'error', textContent: e.message }), el('a', { href: 'library#shorts', textContent: 'Back to the library' })));
