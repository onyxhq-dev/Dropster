import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';

const code = readFileSync(new URL('../web/app.js', import.meta.url), 'utf8');
const lines = code.split('\n');
function piece(start) {
  const from = lines.findIndex(line => line.startsWith(start));
  assert(from >= 0, start);
  const to = lines.findIndex((line, i) => i >= from && /^(\S.*;|})$/.test(line));
  return lines.slice(from, to + 1).join('\n');
}
function page(lang) {
  const list = JSON.parse(readFileSync(new URL(`../web/lang/${lang}.json`, import.meta.url), 'utf8'));
  const made = [];
  const h = (tag, props, text) => (made.push({ ...props, text }), made.at(-1));
  const parts = ['function fill', 'const t = ', 'function gaps', 'const KICK = ', 'function said', 'const link = ', 'function linkTo'].map(piece);
  const at = lines.findIndex(line => line.startsWith('  rules = '));
  const rule = lines.slice(at, lines.findIndex((line, i) => i >= at && line.endsWith(';')) + 1).join('\n');
  const mode = lines.find(line => line.includes('mine.mode = '));
  assert(at >= 0 && mode);
  return new Function('h', 'Node', 'list', `let words, rules;
    ${parts.join('\n')}
    words = list;
    ${rule}
    return { said, gaps, linkTo, t, mode: json => { const mine = {}; ${mode} return mine.mode; } };`)(h, class {}, list);
}

const de = page('de');

assert.equal(de.said('Claimed Hat (Rust)'), 'Abgeholt: Hat (Rust)');
assert.equal(de.said('Claimed Hat (blue) (Rust (Console))'), 'Abgeholt: Hat (blue) (Rust (Console))');
assert.equal(de.said('Day 2 of 7 done: Hat (Rust)'), 'Tag 2 von 7 geschafft: Hat (Rust)');
assert.equal(de.said('a.json in the data folder cannot be moved to b.json: no room'), 'a.json im Datenordner lässt sich nicht nach b.json verschieben: no room');
assert.equal(de.said('demo went offline'), 'demo ist offline gegangen');
assert.equal(de.said(' went offline'), ' went offline');
assert.equal(de.said('Paused'), 'Pausiert');
assert.equal(de.said('Kick did not count Rust (Hat), trying again in 2 hours'), 'Kick hat Rust (Hat) nicht gez\u00e4hlt, neuer Versuch in 2 Stunden');
assert.equal(de.said('Signed in to Kick'), 'Bei Kick angemeldet');
assert.equal(de.said('Kick something new'), 'Kick something new');
assert.equal(de.said('Some other text'), 'Some other text');
assert.equal(de.said(undefined), undefined);
for (const lang of ['de', 'es', 'fr']) {
  const { said } = page(lang);
  const list = JSON.parse(readFileSync(new URL(`../web/lang/${lang}.json`, import.meta.url), 'utf8')).said;
  for (const [text, to] of Object.entries(list)) {
    let n = 0;
    const filled = text.replaceAll('{}', () => `name ${++n}`);
    n = 0;
    assert.equal(said(filled), to.replaceAll('{}', () => `name ${++n}`), `${lang}: ${text}`);
  }
}

const manual = lang => new Function('lang', `${piece('const manual')}\nreturn manual;`)(lang);
assert.equal(manual('en')('modes/'), 'https://docs.onyxhq.dev/dropster/modes/');
assert.equal(manual('de')('messages/#favorite-games'), 'https://docs.onyxhq.dev/de/dropster/messages/#favorite-games');
const html = readFileSync(new URL('../web/index.html', import.meta.url), 'utf8');
const links = [...code.matchAll(/more\('([^']+)'/g), ...html.matchAll(/data-docs="([^"]+)"/g)].map(([, to]) => to);
assert(links.length > 14, `${links.length} links`);
for (const to of links) assert.match(to, /^[a-z]+\/(#[a-z0-9-]+)?$/);
assert(!/["'`]\/docs/.test(code + html), 'a link to the old page inside Dropster');

const long = 'Claimed ' + 'x'.repeat(1000) + ' (Rust)';
assert.equal(de.said(long), long);
for (const [rule, bad] of [['{} in the data folder cannot be moved to {}: {}', ' in the data folder cannot be moved to '], ['Day {} of {} done: {} ({})', ' of '],
  ['Day {} of {} done: {} ({})', ' of x done: '], ['Twitch did not count {} ({}), trying again in {} hours', ' (']]) {
  const text = rule.split('{}')[0] + bad.repeat(600000 / bad.length);
  const start = performance.now();
  assert.equal(de.gaps(rule.split('{}'), text), null);
  assert(performance.now() - start < 500, `${rule} took ${performance.now() - start} ms`);
}
assert.deepEqual(de.gaps(['', ' A ', ''], 'x A  A y'), ['x', ' A y']);
assert.deepEqual(de.gaps(['', ' A ', ''], ' A  A y'), [' A ', 'y']);
assert.equal(de.gaps(['', ' A ', ''], ' A y'), null);
assert.equal(de.gaps(['ab', 'bc'], 'abc'), null);
assert.deepEqual(de.gaps(['ab', 'bc'], 'abxbc'), ['x']);

assert.equal(de.linkTo('https://www.example.com/link?a=1').text, 'Konto verknüpfen auf example.com');
assert.equal(de.linkTo('https://www.example.com/link?a=1').href, 'https://www.example.com/link?a=1');
assert.equal(de.linkTo('https://twitch.tv@evil.example/twitch.tv').text, 'Konto verknüpfen auf evil.example');
assert.equal(de.linkTo('https://twitch.tv\\@evil.example/').text, 'Konto verknüpfen auf twitch.tv');
assert.equal(de.linkTo('https://exаmple.com/').text, 'Konto verknüpfen auf xn--exmple-4nf.com');
for (const bad of [undefined, null, '', 'http://example.com/', 'javascript:alert(1)', 'https://', 'https:///', ' https://example.com/', 'HTTPS://example.com/', '//example.com/', 7, {}]) {
  assert.equal(de.linkTo(bad), false, String(bad));
}

assert.equal(de.mode({ priority: [], priority_mode: 0 }), 'priority_list');
assert.equal(de.mode({ priority: [], priority_mode: 1 }), 'ending_soonest');
assert.equal(de.mode({ priority: [], priority_mode: { data: 2 } }), 'low_availability');
assert.equal(de.mode({ priority: [] }), 'priority_list');
for (const bad of ['length', 'constructor', 'map', '1', 3, -1, 1.5, [1], true, { data: 'length' }, { data: null }]) {
  assert.equal(de.mode({ priority: [], priority_mode: bad }), undefined, JSON.stringify(bad));
}
const linkOf = kick => new Function('S', `${piece('const linkOf')}\nreturn linkOf;`)({ kick });
const camp = (linked, ...claimed) => ({ linked, drops: claimed.map(claimed => ({ claimed })) });
assert.equal(linkOf(true)(camp(null, false, false)), 'unknown');
assert.equal(linkOf(true)(camp(null, true, false)), 'linked');
assert.equal(linkOf(true)(camp(false, true, false)), 'not');
assert.equal(linkOf(false)(camp(null, true, false)), 'unknown');
assert(!code.split('\n').some(line => line.includes("data: { key: 'token' }") && line.includes('password')), 'browsers save the Kick login as a password');

const at = (...time) => new Date(2027, 0, 5, ...time) / 1000;
const morning = now => new Function('now', `${piece('function untilMorning')}\nreturn untilMorning();`)(() => now);
for (const [time, hours] of [[[0, 30], 5.5], [[3, 59], 2 + 1 / 60], [[4, 30], 1.5], [[5, 59], 1 / 60], [[6, 0], 24], [[23, 0], 7]]) {
  assert.equal(morning(at(...time)), Math.round(hours * 3600), String(time));
}
function buttons(S, mine) {
  const names = [];
  const same = text => text;
  const world = { S, t: same, said: same, here: same, h: () => null, button: name => names.push(name), $: () => ({ classList: { toggle() {} } }),
    currentDrop: () => null, artwork: () => '', timed: () => '', byList: () => true, canMine: () => mine, askPause() {}, tell() {} };
  new Function(...Object.keys(world), `${piece('function hero')}\nreturn hero();`)(...Object.values(world));
  return names;
}
const idle = { text: 'Nobody is streaming Rust with drops right now', next: 1 };
assert.deepEqual(buttons({ account: {}, idle, games: ['Rust'] }, true), ['Look now', 'Pause']);
assert.deepEqual(buttons({ account: {}, idle: { ...idle, with: 'ann' }, games: [] }, false), ['Pause']);
assert.deepEqual(buttons({ account: {}, idle, games: [] }, false), []);
const steps = [];
const silent = { retry: 0, lang: 'en', words: {}, AbortSignal: {}, connected: yes => steps.push(yes), setTimeout: (run, ms) => ms === 10000 && queueMicrotask(run),
  fetch: (url, { signal }) => new Promise((ok, no) => (steps.push(url), signal?.addEventListener('abort', no))) };
const tried = new Function(...Object.keys(silent), `${piece('async function start')}\nreturn start();`)(...Object.values(silent));
await Promise.race([tried, new Promise(done => setTimeout(done, 500))]);
assert.deepEqual(steps, ['/api/hello', false], 'a server that never answers is not noticed in a browser without AbortSignal.timeout');
console.log('page ok');
