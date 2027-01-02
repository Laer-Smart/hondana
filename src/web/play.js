// Plays one game with mGBA. The ROM and its saved game come from hondana. Each time the game
// saves, the save goes back, so another device can go on from there.
import mGBA from './mgba/2.7.1/mgba.wrapper.js';

const $ = id => document.getElementById(id);
const key = new URLSearchParams(location.search).get('g') || '';
const at = what => 'api/games/' + what + '?' + new URLSearchParams({ g: key });
const ROM = '/hondana/game.gba';
const SAVE = '/hondana/game.sav';
let gba = null;
let playing = false;

$('title').textContent = key.replace(/\.gba$/i, '');
document.title = $('title').textContent + ' · hondana';

function state(text, bad = false) {
  $('state').textContent = text;
  $('state').classList.toggle('bad', bad);
}

function fail(text) {
  $('cover').hidden = false;
  $('start').hidden = true;
  $('say').hidden = false;
  $('say').textContent = text;
}

async function load(what) {
  const r = await fetch(at(what));
  if (!r.ok) throw new Error(r.status === 404 ? 'This game is not in the library.' : 'The game could not be loaded (' + r.status + ').');
  return r.status === 204 ? null : new Uint8Array(await r.arrayBuffer());
}

// ---------- The saved game ----------

let kept = null; // what the server has
let waiting = 0;
let sending = false;

const same = (a, b) => a && b && a.length === b.length && a.every((v, i) => v === b[i]);

// One save is sent at a time, so an older one can never land on top of a newer one.
async function send() {
  clearTimeout(waiting);
  if (sending) { waiting = setTimeout(send, 300); return; }
  const save = gba.getSave()?.slice();
  if (!save?.length || same(save, kept)) return;
  sending = true;
  state('Saving…');
  try {
    // `keepalive` lets it finish when the page is closing, but browsers only allow small ones.
    const r = await fetch(at('save'), { method: 'POST', keepalive: save.length < 60000,
      headers: { 'content-type': 'application/octet-stream' }, body: save });
    if (!r.ok) throw new Error();
    kept = save;
    state('Saved');
  } catch {
    state('Not saved: trying again', true);
    waiting = setTimeout(send, 5000);
  } finally {
    sending = false;
  }
}

// A game writes its save in many small steps: wait until it is done.
function changed() {
  clearTimeout(waiting);
  waiting = setTimeout(send, 400);
}

// ---------- The buttons ----------

const held = new Map(); // button -> how many fingers hold it

function press(name) {
  held.set(name, (held.get(name) || 0) + 1);
  if (held.get(name) === 1) gba?.buttonPress(name);
}

function release(name) {
  const left = (held.get(name) || 0) - 1;
  if (left > 0) return held.set(name, left);
  if (held.delete(name)) gba?.buttonUnpress(name);
}

for (const button of document.querySelectorAll('#pad [data-key]')) {
  const fingers = new Set();
  button.addEventListener('pointerdown', e => {
    e.preventDefault();
    button.setPointerCapture(e.pointerId);
    fingers.add(e.pointerId);
    button.classList.add('on');
    press(button.dataset.key);
  });
  const up = e => {
    if (!fingers.delete(e.pointerId)) return;
    if (!fingers.size) button.classList.remove('on');
    release(button.dataset.key);
  };
  button.addEventListener('pointerup', up);
  button.addEventListener('pointercancel', up);
}

// The cross follows the finger, so a thumb can slide from one direction to another.
const cross = $('cross');
let thumb = null;
let going = new Set();

function steer(next) {
  for (const name of going) if (!next.has(name)) release(name);
  for (const name of next) if (!going.has(name)) press(name);
  going = next;
  for (const name of ['Up', 'Down', 'Left', 'Right']) cross.querySelector('.' + name.toLowerCase()).classList.toggle('on', next.has(name));
}

function point(e) {
  const box = cross.getBoundingClientRect();
  const x = (e.clientX - box.left) / box.width - 0.5;
  const y = (e.clientY - box.top) / box.height - 0.5;
  const next = new Set();
  const far = Math.hypot(x, y);
  if (far > 0.1) {
    // Within about 22 degrees of the diagonal, both directions.
    if (Math.abs(x) > far * 0.39) next.add(x < 0 ? 'Left' : 'Right');
    if (Math.abs(y) > far * 0.39) next.add(y < 0 ? 'Up' : 'Down');
  }
  steer(next);
}

cross.addEventListener('pointerdown', e => {
  e.preventDefault();
  if (thumb !== null) return;
  thumb = e.pointerId;
  cross.setPointerCapture(thumb);
  point(e);
});
cross.addEventListener('pointermove', e => e.pointerId === thumb && point(e));
for (const end of ['pointerup', 'pointercancel']) {
  cross.addEventListener(end, e => {
    if (e.pointerId !== thumb) return;
    thumb = null;
    steer(new Set());
  });
}
addEventListener('contextmenu', e => e.preventDefault());

// ---------- Starting ----------

document.addEventListener('visibilitychange', () => {
  if (!playing) return;
  if (document.hidden) {
    send();
    gba.pauseGame();
  } else {
    gba.resumeGame();
  }
});
addEventListener('pagehide', () => playing && send());

// Sound may only start from a tap, so the game does too.
$('start').onclick = () => {
  if (!gba.loadGame(ROM, SAVE)) return fail('The emulator could not start this game.');
  // Only heard when asked for after the game is loaded.
  gba.addCoreCallbacks({ saveDataUpdatedCallback: changed });
  playing = true;
  $('cover').hidden = true;
  $('canvas').focus({ preventScroll: true });
};

async function start() {
  if (!globalThis.crossOriginIsolated) throw new Error('This browser cannot run the emulator here. It needs https (or localhost) and a recent browser.');
  // Without the save the game would start afresh and then write over it: no save, no game.
  const [rom, save, module] = await Promise.all([load('rom'), load('save'),
    mGBA({ canvas: $('canvas'), print() {}, printErr: text => console.warn(text) })]);
  module.FS.mkdir('/hondana');
  module.FS.writeFile(ROM, rom);
  if (save) module.FS.writeFile(SAVE, save);
  kept = save;
  // hondana keeps the saves: a copy of the running game in this browser could bring back an old one.
  module.setCoreSettings({ autoSaveStateEnable: false, restoreAutoSaveStateOnLoad: false, rewindEnable: false });
  gba = module;
  $('say').hidden = true;
  $('start').hidden = false;
  $('start').focus();
}

start().catch(e => fail(e.message || 'The game could not be loaded.'));
