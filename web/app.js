'use strict';

const $ = id => document.getElementById(id);
const PLAIN = 'var(--ink)';
const PAGES = ['mining', 'campaigns', 'activity', 'settings', 'docs'];
const MODES = [
  ['low_availability', 'Low availability first', 'The campaign with the least time to spare goes first.'],
  ['ending_soonest', 'Ending soonest', 'The campaign that ends first goes first.'],
  ['priority_list', 'Priority list only', 'Only the games you pick, in your order.'],
];
const PARTS = [['mining', 'Mining'], ['messages', 'Messages'], ['accounts', 'Accounts'], ['general', 'General']];
const VIEWS = [['log', 'Log'], ['statistics', 'Statistics'], ['codes', 'Codes']];
const ABOUT = [['claimed', 'Drop claimed'], ['link', 'Drop waits for a linked account'], ['campaigns', 'Campaign of a favorite game'], ['trouble', 'Login ended']];
const CHARTS = [['drops', 'Drops'], ['watched', 'Hours'], ['points', 'Channel points']];
const DOCS = [
  ['start', 'First steps', [
    ['Sign in',
      'Open the Mining page and click Get a code.',
      'Click Open Twitch and confirm the code there. Twitch calls it a TV, that is correct.',
      'Dropster starts by itself after that. It never sees your Twitch password.'],
    ['Link your games', 'Most drops need your game account. Under Campaigns, Not linked, the button next to a game opens the page where you link it. Dropster notices that within half an hour, or at once after a click on Refresh or Look now. Badges and emotes need no linked account.'],
    ['What happens then', 'Dropster finds a live channel with the right drops, earns the drop, claims it and takes the next one. It never downloads video, and it goes on when you close this page.'],
    ['When you watch Twitch yourself', 'Twitch counts one channel at a time per account. Click Pause under Settings, Mining while you watch, or set times there for a break that comes by itself.'],
  ]],
  ['mining', 'Mining', [
    ['The current drop', 'On top is the drop that is being earned, with the time left and the channel. When Twitch counts more campaigns on that channel, they are listed below it.'],
    ['Channels', 'Live channels where this drop can be earned. Switch takes another one. When a channel goes offline, Dropster finds the next one by itself.'],
    ['Up next', 'The campaigns that follow, in the order of your mode. Click one to mine it right away. It stays until its drops are done, and Choose automatically ends that earlier.'],
    ['Show the plan', 'The plan tells what gets mined when, and which drops will not finish in time. It changes when streams go offline or new campaigns come in.'],
    ['Notifications', 'Here you find drops that wait for a linked account, news about your favorite games and new versions of Dropster.'],
  ]],
  ['campaigns', 'Campaigns', [
    ['The filters', 'Linked shows the games you have linked and what needs no linked account. Not linked shows the games you still have to link. Events are rewards of Twitch itself, like badges. Coming soon shows what is announced. All also shows the games where Twitch does not say yet whether you have linked them.'],
    ['The three dots', 'They open the options of a game. There you make it a favorite, leave it out for good, start one of its campaigns now, or untick campaigns and drops you do not want.'],
    ['Events', 'Many events want a few minutes a day on several days. Dropster watches the minutes of one day, claims them and goes on when the next day opens.'],
    ['Badges that need another badge', 'Some badges only count while you wear an earlier one in chat. The page names it. You put it on yourself on Twitch, Dropster never changes your badge.'],
  ]],
  ['activity', 'Activity', [
    ['Log', 'Your claimed drops and everything that happened, the newest first.'],
    ['Statistics', 'Drops, hours and channel points per week. The days follow the time zone of the container. If they are off, set TZ in its settings.'],
    ['Codes', 'Some rewards are codes you enter in the game or on its website. Redeem copies the code and opens that website. Older ones are in your inventory on Twitch.'],
  ]],
  ['modes', 'Modes', [
    ['Low availability first', 'Every game you have linked and every Twitch event. The campaign with the least time to spare for its drops goes first.'],
    ['Ending soonest', 'Every game you have linked and every Twitch event. The campaign that ends first goes first.'],
    ['Priority list only', 'Only the games you pick, in your order.'],
    ['Which one to take', 'You choose the mode under Settings, Mining. Ending soonest is set after the install and is fine for most. An example: one campaign ends in 5 hours and needs 1 hour, another ends in 8 hours and needs 7. Ending soonest starts with the first one. Low availability first starts with the second one, because it has only 1 hour to spare.'],
    ['Fine tuning', 'All of this is under Settings, Mining too. Never mine these games keeps games out of the two automatic modes, you can still start them by hand. Favorite streamers are watched first when they are live with the right drops. The schedule pauses mining at set times.'],
  ]],
  ['messages', 'Messages', [
    ['Where to enter the address', 'Dropster sends to one address per account. You enter it under Settings, Messages. The button Send a test shows up there after you saved it.'],
    ['ntfy',
      'Install the ntfy app and subscribe to a name nobody can guess.',
      'Enter https://ntfy.sh/ and that name as the address and click Save.',
      'Click Send a test.'],
    ['Discord',
      'Open the settings of a channel on your server, then Integrations and Webhooks.',
      'Make a webhook and copy its address.',
      'Paste it as the address, click Save and then Send a test.'],
    ['Telegram',
      'Write /newbot to @BotFather in Telegram and answer its questions. You get a token.',
      'Send your new bot any message.',
      'Open https://api.telegram.org/botTOKEN/getUpdates in the browser, with your token in place of TOKEN. The number after chat and id is the number of your chat.',
      'Enter https://api.telegram.org/botTOKEN/sendMessage?chat_id=NUMBER with both filled in, click Save and then Send a test.'],
    ['Gotify',
      'Make an app on the page of your Gotify server and copy its token.',
      'Enter https://your-server/message?token=TOKEN with your server and that token, click Save and then Send a test.'],
    ['Favorite games', 'When Twitch announces or starts a campaign for one of them, it shows up under Notifications. It also comes as a message if Campaign of a favorite game is ticked under Settings, Messages. You pick the games there or in the options of a game under Campaigns.'],
    ['Keep the address to yourself', 'Whoever knows it can send you messages. With ntfy they can also read yours, and with Telegram they can use your bot. It is not part of a backup, so enter it again when you set up Dropster elsewhere.'],
  ]],
  ['accounts', 'Accounts', [
    ['More accounts', 'Click your name at the bottom of the side bar and then Add account. On a phone it is under Settings, Accounts. Every account mines at the same time, with its own games, mode and settings. The page shows one of them, you change to another in the same place. Enter the address for messages for each of them.'],
    ['Sign out', 'The first account keeps its games when you sign it out. Every other account is removed with its games, its activity and its statistics. To keep its games and settings, click Save a copy under Settings, General first. Activity and statistics are not in that copy.'],
    ['Move from TwitchDropsMiner', 'Close the original first, both would fight over the same drops. Then click Choose files under Settings, Accounts and take two files from its folder: cookies.jar for the login, settings.json for your games. Confirm both with the buttons that show up below. The login works until Twitch ends it, then you sign in with a code.'],
  ]],
  ['general', 'General', [
    ['Password', 'Without one, everybody who can reach this page can use it. Add one under Settings, General before the page can be reached from the internet. If you forget it, set PASSWORD in the settings of the container, it always wins. A browser stays signed in for 30 days. After a change every other browser has to enter the new one, and the address of the widget changes.'],
    ['Encryption', 'With DATA_KEY in the settings of the container, the login, the games and the activity are saved encrypted. Make the key with openssl rand -base64 32 in a Linux terminal, for example the one of Unraid. A text of your own does not work. Keep a copy of the key somewhere safe, Dropster never shows it.'],
    ['Backup', 'Under Settings, General, Save a copy makes one file with the games, modes and settings of this account, and Restore reads it again. Your Twitch login and the address for messages are not in it, a restore leaves both as they are.'],
    ['Widget for dashboards', 'Settings, General shows an address for Homepage, Home Assistant and others. They read the current drop and the time left from it, and nothing can be changed with it.'],
    ['Icon on your phone', 'Open this page on the phone and choose Add to Home Screen in the menu of the browser. Chrome calls it Install and create shortcut. On an iPhone it is under Share.'],
    ['Update', 'On Unraid, open the Docker page, click Check for Updates and apply the update. Elsewhere, pull the new image, remove the container and run it again with the same settings and the same data folder. Login and games stay.'],
  ]],
  ['questions', 'Questions', [
    ['Why is nothing mined?', 'The Mining page names the reason. Often nobody is streaming the game with drops right now, the game is not linked, or no games are picked. Dropster looks for streams again by itself every few minutes. A game you have just linked can take half an hour, a click on Refresh or Look now is faster.'],
    ['Why was my drop not claimed?', 'Its game is not linked yet. The drop waits under Notifications with a link. Link the game before the time shown there runs out. Dropster then claims it within half an hour, or at once after a click on Refresh or Look now.'],
    ['Why does the time stand still?', 'Twitch sometimes counts late. When a channel does not count for ten minutes, Dropster takes another one and leaves that channel alone for an hour.'],
    ['Why will a drop not finish in time?', 'Its campaign ends before the time is watched in the current order. If you want it more than the others, open Show the plan on the Mining page and click Mine now next to it. Without that button there is not enough time left, or the campaign has not started yet.'],
    ['Where is my reward?', 'Claimed drops are in your inventory on Twitch. The game hands them out to your linked account, and that can take a while. Codes are under Activity, Codes.'],
  ]],
];
const ACCENTS = ['#e5484d', '#e8590c', '#2f9e44', '#0c8599', '#3b82f6', '#8b5cf6', '#d6409f'];
const FILTERS = [['linked', 'Linked'], ['not', 'Not linked'], ['event', 'Events'], ['soon', 'Coming soon'], ['all', 'All']];
const LANGS = { en: ['English', 'en-GB'], de: ['Deutsch', 'de-DE'], fr: ['Fran\u00e7ais', 'fr-FR'], es: ['Espa\u00f1ol', 'es-ES'] };
let lang = [localStorage.getItem('lang'), ...navigator.languages].map(l => l?.slice(0, 2)).find(l => LANGS[l]) ?? 'en';
let local = LANGS[lang][1];
let wanted = lang;

let S = null;
let build = null;
let skew = 0;
let lostAt = null;
let filter = 'linked';
let found = {};
let served = [];
let people = [];
let seat = Number(sessionStorage.getItem('seat') ?? localStorage.getItem('seat')) || 1;
sessionStorage.setItem('seat', seat);
let source;
let retry;
let pending = null;
let accent = localStorage.getItem('accent');
let widgetKey;
let encrypted;
let guarded;
let asking = null;
let newest = null;
let plans = null;
let stats = null;
let chart = 'drops';
let chosen = null;

let words = null;
let rules = [];

function fill(text, values) {
  let next = 0;
  const parts = text.split(/\{(\d?)\}/).map((part, i) => (i % 2 ? values[part ? part - 1 : next++] : part));
  return parts.some(part => part instanceof Node) ? parts : parts.join('');
}
const t = (text, ...values) => fill(words.page[text] ?? text, values);
function gaps(parts, text) {
  const end = text.length - parts.at(-1).length;
  if (!text.startsWith(parts[0]) || !text.endsWith(parts.at(-1))) return null;
  const found = [];
  let at = parts[0].length;
  for (const part of parts.slice(1, -1)) {
    const next = text.indexOf(part, at + 1);
    if (next < 0) return null;
    found.push(text.slice(at, next));
    at = next + part.length;
  }
  return at < end ? [...found, text.slice(at, end)] : null;
}
function said(text) {
  if (words.said[text]) return words.said[text];
  if (typeof text !== 'string' || text.length > 1000) return text;
  for (const [parts, to] of rules) {
    const found = gaps(parts, text);
    if (found) return fill(to, found);
  }
  return text;
}

const fixed = [...document.querySelectorAll('body *')].flatMap(e => [
  ...['title', 'placeholder', 'aria-label'].filter(name => e.hasAttribute(name)).map(name => [e, e.getAttribute(name), name]),
  ...(!e.children.length && e.textContent.trim() ? [[e, e.textContent]] : [])]);

async function speak(id) {
  wanted = id;
  const list = id === 'en' ? { page: {}, said: {} } : await (await fetch(`/lang/${id}.json`)).json();
  if (wanted !== id) return false;
  [words, lang, local] = [list, id, LANGS[id][1]];
  rules = Object.entries(words.said).filter(([key]) => key.includes('{}')).map(([key, to]) => [key.split('{}'), to]);
  document.documentElement.lang = lang;
  for (const [e, text, name] of fixed) {
    if (name) e.setAttribute(name, t(text));
    else e.textContent = t(text);
  }
  return true;
}

async function change(id) {
  try {
    if (!(await speak(id))) return;
  } catch {
    return toast('No connection to Dropster');
  }
  localStorage.setItem('lang', id);
  delete found.error;
  drawn.clear();
  render();
  if (S?.notify) tell({ do: 'notify', address: null, about: S.notify.about, lang });
}

const now = () => lostAt ?? Date.now() / 1000 + skew;

function h(tag, props, ...kids) {
  const e = document.createElement(tag);
  for (const [key, value] of Object.entries(props ?? {})) {
    if (value == null || value === false) continue;
    if (key === 'class') e.className = value;
    else if (key === 'data') Object.assign(e.dataset, value);
    else if (key === 'css') for (const [name, v] of Object.entries(value)) e.style.setProperty(name, v);
    else if (key.startsWith('on')) e.addEventListener(key.slice(2), value);
    else e.setAttribute(key, value === true ? '' : value);
  }
  e.append(...kids.flat(9).filter(k => k != null && k !== false && k !== ''));
  return e;
}

function icon(name) {
  const ns = 'http://www.w3.org/2000/svg';
  const svg = document.createElementNS(ns, 'svg');
  const use = document.createElementNS(ns, 'use');
  use.setAttribute('href', '#i-' + name);
  svg.setAttribute('aria-hidden', 'true');
  svg.append(use);
  return svg;
}

function picture(address, className, lazy) {
  if (!address) return h('span', { class: className });
  const e = h('img', { class: className, alt: '', loading: lazy && 'lazy', decoding: 'async', draggable: 'false' });
  e.addEventListener('error', () => e.replaceWith(h('span', { class: className })), { once: true });
  e.src = address;
  return e;
}
const cover = (address, width) => (address ?? '').replace(/-\d+x\d+(?=\.\w+$)/, `-${width}x${(width * 4) / 3}`);

function strongest(img) {
  const paper = Object.assign(document.createElement('canvas'), { width: 30, height: 40 }).getContext('2d', { willReadFrequently: true });
  paper.drawImage(img, 0, 0, 30, 40);
  const { data } = paper.getImageData(0, 0, 30, 40);
  const hues = Array.from({ length: 24 }, () => [0, 0, 0, 0]);
  for (let i = 0; i < data.length; i += 4) {
    const [r, g, b] = data.subarray(i, i + 3);
    const high = Math.max(r, g, b);
    const vivid = high - Math.min(r, g, b);
    if (vivid < 30) continue;
    const hue = high === r ? (g - b) / vivid + 6 : high === g ? (b - r) / vivid + 2 : (r - g) / vivid + 4;
    const weight = vivid * vivid;
    hues[Math.floor(hue * 4) % 24].forEach((_, n, sum) => (sum[n] += weight * [r, g, b, 1][n]));
  }
  const around = hues.map((_, n) => [23, 0, 1].map(d => hues[(n + d) % 24]).reduce((a, b) => a.map((v, k) => v + b[k])));
  const best = around.reduce((a, b) => (b[3] > a[3] ? b : a));
  if (best[3] < 100000) return {};
  const [r, g, b] = best.map(v => v / best[3]);
  const [high, low] = [Math.max(r, g, b), Math.min(r, g, b)];
  const hue = high === r ? (g - b) / (high - low) + 6 : high === g ? (b - r) / (high - low) + 2 : (r - g) / (high - low) + 4;
  const light = (high + low) / 510;
  const strength = (high - low) / 255 / (1 - Math.abs(2 * light - 1));
  const dark = `hsl(${Math.round(hue * 60) % 360} ${Math.round(Math.max(strength, 0.75) * 100)}% ${Math.round(Math.min(Math.max(light, 0.6), 0.72) * 100)}%)`;
  const pure = best.slice(0, 3).map(v => v / best[3] - low * 0.6);
  const bright = [0.2126, 0.7152, 0.0722].reduce((sum, part, n) => sum + part * (pure[n] / 255) ** 2.2, 0);
  return { dark, light: `rgb(${pure.map(v => Math.round(Math.min(255, v * (0.2 / bright) ** (1 / 2.2)))).join(' ')})` };
}

const tones = new Map();
function tone(c) {
  if (/^#[0-9a-f]{6}$/i.test(accent)) return accent;
  const address = cover(c?.cover, 60);
  if (address && !tones.has(address)) {
    tones.set(address, {});
    const img = new Image();
    img.crossOrigin = 'anonymous';
    img.onload = () => {
      tones.set(address, strongest(img));
      render();
    };
    img.onerror = () => setTimeout(() => tones.delete(address), 60000);
    img.src = address;
  }
  return tones.get(address)?.[document.documentElement.dataset.look] ?? PLAIN;
}

const spot = on => on?.offsetWidth && { on, key: on.dataset.key ?? on.pathname, left: on.offsetLeft, width: on.offsetWidth };
const pressed = box => [...box.querySelectorAll('.filter>[aria-pressed=true]')].map(spot);
function slide(from, to) {
  if (!from || !to || from.key === to.key || from.left === to.left || matchMedia('(prefers-reduced-motion: reduce)').matches) return;
  const move = { duration: 280, easing: 'cubic-bezier(.3,.7,.2,1)' };
  const both = [
    to.on.animate([{ left: `${from.left - to.left}px`, width: `${from.width}px`, offset: 0 }], { ...move, pseudoElement: '::before' }),
    to.on.animate([{ color: 'var(--dim)', offset: 0 }], move),
  ];
  for (const a of both) a.pause();
  requestAnimationFrame(() => requestAnimationFrame(() => both.forEach(a => a.play())));
}

const drawn = new Map();
function draw(id, data, make) {
  const box = $(id);
  const mark = JSON.stringify(data);
  if (drawn.get(id) === mark) return;
  drawn.set(id, mark);
  const key = box.contains(document.activeElement) && document.activeElement.dataset.key;
  const { scrollLeft: left, scrollTop: top } = box.querySelector('.scroll') ?? {};
  const before = pressed(box);
  box.replaceChildren(...[make()].flat(9).filter(Boolean));
  pressed(box).forEach((to, n) => slide(before[n], to));
  if (key) box.querySelector(`[data-key="${CSS.escape(key)}"]`)?.focus({ preventScroll: id !== 'picked' });
  if (left || top) box.querySelector('.scroll')?.scrollTo({ left, top, behavior: 'instant' });
  for (const on of box.querySelectorAll('.tabs>[aria-pressed=true]')) box.scrollLeft = on.offsetLeft - (box.clientWidth - on.offsetWidth) / 2;
  for (const line of box.querySelectorAll('.track')) line.scrollLeft = (line.querySelector('.cur')?.offsetLeft ?? 0) - 120;
}

const two = n => String(n).padStart(2, '0');
function clock(seconds) {
  const s = Math.max(0, Math.ceil(seconds));
  const [hours, minutes] = [Math.floor(s / 3600), Math.floor(s / 60) % 60];
  return hours ? `${hours}:${two(minutes)}:${two(s % 60)}` : `${minutes}:${two(s % 60)}`;
}
function long(seconds, days = true) {
  const m = Math.max(1, Math.ceil(seconds / 60));
  if (m < 60) return t('{} min', m);
  if (m < 48 * 60 || !days) return m % 60 && m < 10 * 60 ? t('{} h {} min', Math.floor(m / 60), m % 60) : t('{} h', Math.round(m / 60));
  return t('{} days', Math.round(m / 1440));
}
const hour = at => new Date(at * 1000).toLocaleTimeString(local, { hour: '2-digit', minute: '2-digit' });
function day(at) {
  const days = [0, 1].map(back => new Date((now() - back * 86400) * 1000).toDateString());
  const i = days.indexOf(new Date(at * 1000).toDateString());
  return [t('Today'), t('Yesterday')][i] ?? new Date(at * 1000).toLocaleDateString(local, { weekday: 'long', day: 'numeric', month: 'long' });
}

const timed = (kind, value = '') => h('span', { data: { t: `${kind}:${value}` } }, timedText(kind, value));
function timedText(kind, value) {
  const left = value - now();
  if (kind === 'left') return secondsLeft(currentDrop()) > 0 ? clock(secondsLeft(currentDrop())) : t('Almost there.');
  if (kind === 'yours') return secondsLeft(currentDrop()) > 0 ? ` ${t(daysAfter(currentDrop()) ? 'left for today' : "until it's yours")}` : ` ${t('Twitch still has to confirm it.')}`;
  if (kind === 'need') return dropTime(value);
  if (kind === 'clock') return clock(left);
  if (kind === 'in') return left > 45 ? t('in {}', long(left)) : t('in a moment');
  if (kind === 'within') return t('within {}', long(left));
  if (kind === 'again') return t('Again in {}', long(left));
  if (kind === 'ends') return left > 0 ? t('Ends in {}', long(left)) : t('Ended');
  return watching();
}

const byList = () => S.mode === 'priority_list';
const canMine = () => !byList() || S.games.length > 0 || S.queue.length > 0 || Boolean(S.current);
const campaign = id => S.campaigns.find(c => c.id === id);
const currentCampaign = () => S.current && campaign(S.current.campaign);
const currentDrop = () => currentCampaign()?.drops.find(d => d.id === S.current.drop);
const lastSign = () => S.current.confirmed ?? S.current.since;
const ahead = () => (S.current ? Math.max(0, Math.min(now(), lastSign() + 180) - S.current.from) : 0);
const counted = (c, drop) => c.id === S.current?.campaign && (!c.event || drop.id === S.current.drop);
const secondsLeft = drop => (drop ? Math.max(0, drop.need * 60 - ahead()) : 0);
const daysAfter = drop => (drop ? drop.times - drop.done - 1 : 0);
const waiting = () => now() - lastSign() > 180;
const timedDrops = c => c.drops.filter(d => d.required > 0 && !d.sub).sort((a, b) => a.required - b.required);
const onTrack = c => timedDrops(c).filter(d => !d.skip || d.claimed);
const startOf = (c, drop) => (c.event ? 0 : Math.max(0, ...onTrack(c).map(d => d.required).filter(r => r < drop.required)));

function watching() {
  if (!S.current) return '';
  if (waiting()) return t('Waiting for Twitch to count this on {}', S.current.channel);
  if (!S.current.confirmed) return t('Starting on {}', S.current.channel);
  if (currentCampaign()?.event) return t('Watching {} for {}', S.current.channel, currentCampaign().game);
  return t('Watching {} play {}', S.current.channel, currentCampaign()?.game ?? '');
}
function dropTime(id) {
  for (const c of S.campaigns) {
    const drop = c.drops.find(d => d.id === id);
    if (!drop) continue;
    if (drop.claimed) return t('Claimed');
    if (drop.need === 0) return t('Claiming it now');
    if (drop.wear && !drop.worn) return t('Wear {} in chat', drop.wear);
    if (drop.opens > now()) return t('Again in {}', long(drop.opens - now()));
    const first = c.drops.find(d => drop.after.includes(d.id) && !d.claimed);
    if (first) return t('Starts after {}', first.name);
    const left = drop.need * 60 - (counted(c, drop) ? ahead() : 0);
    return now() + left > drop.ends ? t('Not enough time left') : long(left, false);
  }
  return '';
}
function share(c, drop, from) {
  if (drop.claimed) return 100;
  const minutes = drop.minutes + (counted(c, drop) ? ahead() / 60 : 0);
  if (drop.required <= from) return minutes >= drop.required ? 100 : 0;
  return ((drop.done + Math.min(1, Math.max(0, (minutes - from) / (drop.required - from)))) / drop.times) * 100;
}

let toastTimer;
function toast(text) {
  $('toast').textContent = said(text);
  clearTimeout(toastTimer);
  toastTimer = setTimeout(() => ($('toast').textContent = ''), 5000);
}
async function ask(address, body, type = 'application/json') {
  let answer;
  try {
    answer = await fetch(address, { method: 'POST', headers: { 'content-type': type, 'x-dropster': '1' }, body });
  } catch {
    throw new Error('No connection to Dropster');
  }
  if (answer.status === 401) location.reload();
  const text = await answer.text();
  if (!answer.ok) throw new Error(text || 'That did not work');
  return text;
}
async function tell(command, of = seat) {
  try {
    const text = await ask(`/api/command/${of}`, JSON.stringify(command));
    if (text) toast(text);
    return true;
  } catch (e) {
    toast(e.message);
    return false;
  }
}
const button = (text, act, className = 'act', key = text) =>
  h('button', { type: 'button', class: className, data: { key }, onclick: act }, text);
const link = (text, address, className = 'act') =>
  /^https:\/\//.test(address ?? '') && h('a', { class: className, href: address, target: '_blank', rel: 'noreferrer' }, text);
function linkTo(address) {
  try {
    return link(t('Link account on {}', new URL(address).hostname.replace(/^www\./, '')), address, 'small out');
  } catch {
    return false;
  }
}
async function saveGames(games) {
  S.games = pending = games;
  render();
  const ok = await tell({ do: 'games', games });
  if (pending === games) {
    pending = null;
    if (!ok) S.games = served;
    render();
  }
  return ok;
}

const artwork = () => (S.account && !S.paused && !S.resting && canMine() && (currentCampaign() ?? campaign(S.queue[0]))?.cover) || '';

function hero() {
  const drop = currentDrop();
  const art = artwork() && picture(cover(artwork(), 1200), 'art');
  const problem = S.problem && h('p', { class: 'note' }, said(S.problem));
  $('hero').classList.toggle('with-art', Boolean(art));

  if (!S.account && S.code) {
    return [
      h('h1', { class: 'code' }, S.code.code),
      h('p', { class: 'lead' }, t('Open Twitch and confirm this code. Twitch calls it a TV, that is correct.')),
      h('p', { class: 'who' }, t('Waiting for you to confirm. The code works for {}.', timed('clock', S.code.expires))),
      problem,
      h('div', { class: 'acts' }, link(t('Open Twitch'), S.code.uri), button(t('New code'), () => tell({ do: 'sign_in' }), 'act low')),
    ];
  }
  if (!S.account) {
    return [
      h('h1', {}, S.signed_out ? t('Sign in again') : t('Sign in with Twitch')),
      h('p', { class: 'lead' }, S.signed_out ? said(S.signed_out) : t('You confirm a code on Twitch. Dropster never sees your password.')),
      problem,
      h('div', { class: 'acts' }, button(t('Get a code'), () => tell({ do: 'sign_in' })),
        h('a', { class: 'act low', href: '/settings/accounts' }, t('Move from TwitchDropsMiner'))),
    ];
  }
  if (S.paused) {
    return [
      h('h1', {}, t('Paused')),
      h('p', { class: 'lead' }, t('Nothing is being watched. What you have earned so far stays on Twitch.')),
      problem,
      h('div', { class: 'acts' }, button(t('Resume'), () => tell({ do: 'resume' }))),
    ];
  }
  if (S.resting) {
    return [
      h('h1', {}, t('Taking a break')),
      h('p', { class: 'lead' }, t('Your schedule pauses mining. It goes on {}.', timed('in', S.resting))),
      problem,
      h('div', { class: 'acts' }, button(t('Mine anyway'), () => tell({ do: 'resume' })),
        h('a', { class: 'act low', href: '/settings' }, t('Change the schedule'))),
    ];
  }
  if (!drop) {
    return [
      art,
      h('h1', {}, S.idle ? said(S.idle.text) : t('Getting ready')),
      canMine() && S.idle && h('p', { class: 'lead' }, t('Looking again {}.', timed('in', S.idle.next))),
      problem,
      h('div', { class: 'acts' }, h('a', { class: 'act', href: '/settings' }, !byList() ? t('Change the mode') : S.games.length ? t('Change your games') : t('Choose games')),
        canMine() && button(t('Look now'), () => tell({ do: 'refresh' }), 'act low')),
    ];
  }
  return [
    art,
    picture(drop.image, 'pic'),
    h('h1', { class: drop.name.length > 42 && 'long' }, drop.name),
    h('p', { class: 'lead' }, drop.need ? [h('b', { class: 'num' }, timed('left')), timed('yours')] : t('Full. Claiming it now.')),
    h('p', { class: 'who', id: 'who' }, timed('watching')),
    drop.times > 1 && h('p', { class: 'who' }, t('Day {} of {}', drop.done + 1, drop.times)),
    problem,
    S.current.by_hand && h('p', { class: 'who' }, t('You picked this game. It stays until its drops are done.')),
    h('div', { class: S.current.by_hand ? 'acts' : 'acts phone' },
      S.current.by_hand && button(t('Choose automatically'), () => tell({ do: 'mode', mode: S.mode }), 'act low'),
      button(t('Refresh'), () => tell({ do: 'refresh' }), 'act low phone')),
  ];
}

function channels() {
  return [
    h('h3', {}, t('Channels')),
    S.channels.length ? h('ul', { class: 'scroll' }, S.channels.map(ch => {
      const on = ch.login === S.current?.channel;
      return h('li', { class: on ? 'ch cur' : 'ch' }, h('i'), h('div', {}, h('b', {}, ch.login), h('small', {}, ch.game)),
        h('span', { class: 'v num' }, ch.viewers ? ch.viewers.toLocaleString(local) : ''),
        h('span', { class: 'go' }, on ? t('Watching') : h('button', {
          type: 'button', class: 'small', data: { key: 'ch' + ch.login }, 'aria-label': t('Switch to {}', ch.login),
          onclick: () => tell({ do: 'switch', campaign: ch.campaign, channel: ch.login }),
        }, t('Switch'))));
    })) : h('p', { class: 'empty' }, t('No live channels to show.')),
  ];
}


function track(c) {
  let from = 0;
  const columns = [];
  const stops = onTrack(c).map(drop => {
    const state = drop.claimed ? ' done' : drop.id === S.current?.drop ? ' cur' : '';
    const stop = h('li', { class: 'stop' + state, data: { share: `${c.id}|${drop.id}|${from}` } },
      h('u'), picture(drop.image, 'pic'), h('strong', { title: drop.name }, drop.name), h('span', { class: 'num' }, timed('need', drop.id)));
    columns.push(`minmax(116px,${Math.max(1, drop.required - from)}fr)`);
    if (!c.event) from = drop.required;
    return stop;
  });
  return h('ol', { class: 'track', css: { 'grid-template-columns': columns.join(' ') } }, stops);
}

function notices() {
  const close = (ids, name) => h('button', {
    type: 'button', class: 'close', title: t('Delete'), 'aria-label': `${t('Delete')}: ${name}`, data: { key: ids[0] }, onclick: () => hide(ids),
  }, icon('remove'));
  const rows = [...new Set(held().map(d => d.game))].map(game => {
    const drops = held().filter(d => d.game === game);
    return h('li', {}, picture(drops[0].image, 'pic'), h('div', {}, h('h3', {}, game),
      h('p', {}, t(drops.length > 1 ? '{} are ready to claim. Link your account {} to get them.' : '{} is ready to claim. Link your account {} to get it.',
        new Intl.ListFormat(local).format(drops.map(d => d.name)), timed('within', Math.min(...drops.map(d => d.until))))),
      linkTo(drops[0].link_url)), close(drops.map(noticeId), game));
  });
  const fresh = news().map(e => h('li', {}, picture(cover(starOf(e)?.cover, 150), 'pic', true), h('div', {}, h('b', {}, said(e.text)),
    h('p', {}, `${day(e.at)}, ${hour(e.at)}`)), close([newsId(e)], said(e.text))));
  const update = newest && h('li', {}, picture('/app.png', 'pic'), h('div', {}, h('b', {}, t('Dropster {} is out', newest)),
    h('p', {}, t('You have {}. Update the container to get it.', S.version)),
    link(t('What is new'), `https://github.com/onyxhq-dev/Dropster/releases/tag/v${newest}`, 'small out')));
  return [h('div', { class: 'top' }, h('h2', {}, t('Notifications')),
    rows.length + fresh.length > 1 && button(t('Delete all'), () => hide(notes()), 'act low')), update || rows.length + fresh.length ? h('ul', {}, update, rows, fresh)
    : h('p', { class: 'empty' }, t('Nothing needs you right now.'), ' ', more('mining#notifications'))];
}

const POPS = ['notices', 'people'];
const canPop = 'popover' in HTMLElement.prototype;
const isOpen = id => (canPop ? $(id).matches(':popover-open') : !$(id).hidden);
if (!canPop) {
  for (const id of POPS) $(id).hidden = true;
  addEventListener('click', e => {
    const wanted = e.target.closest('[popovertarget]')?.getAttribute('popovertarget');
    for (const id of POPS) if (!e.composedPath().includes($(id))) $(id).hidden = id !== wanted || !$(id).hidden;
    render();
  });
}
function shut(id) {
  if (!isOpen(id)) return;
  if (canPop) $(id).hidePopover();
  else $(id).hidden = true;
}

const noticeId = d => `${d.game}|${d.name}|${d.until}`;
const newsId = e => `${e.at}|${e.text}`;
const deleted = new Set();
const stays = id => !S.hidden.includes(id) && !deleted.has(`${seat}|${id}`);
const held = () => S.held.filter(d => stays(noticeId(d)));
const news = () => S.activity.filter(e => e.kind === 'news' && now() - e.at < 7 * 86400 && stays(newsId(e)));
const notes = () => [...held().map(noticeId), ...news().map(newsId)];
async function hide(ids) {
  const mine = ids.map(id => `${seat}|${id}`);
  mine.forEach(id => deleted.add(id));
  render();
  if (await tell({ do: 'hide', ids })) return;
  mine.forEach(id => deleted.delete(id));
  render();
}
const starOf = e => (catalog ?? S.campaigns).find(c => e.text.includes(` for ${c.game}: `));
let seen = JSON.parse(localStorage.getItem('seen') ?? '[]');
function bell() {
  const all = [...notes().map(id => `${seat}|${id}`), ...(newest ? [`version ${newest}`] : [])];
  if (isOpen('notices') && all.some(id => !seen.includes(id))) {
    seen = [...new Set([...seen, ...all])].slice(-200);
    localStorage.setItem('seen', JSON.stringify(seen));
  }
  const fresh = all.filter(id => !seen.includes(id)).length;
  $('count').textContent = fresh;
  $('count').hidden = !fresh;
}

function tracks() {
  return S.mining.map(campaign).filter(Boolean).map((c, i) => h('div', { css: { '--k': tone(c) } },
    i > 0 && h('h3', {}, t('Twitch also counts {}: {}', c.game, called(c, d => !d.claimed && (!d.wear || d.worn)))), track(c)));
}

function shelf() {
  if (!S.account || !canMine()) return [];
  const cards = S.queue.map(campaign).filter(Boolean).map(c => {
    const drops = timedDrops(c);
    const part = c.event ? drops.reduce((sum, d) => sum + share(c, d, 0), 0) / drops.length : drops.length ? (Math.max(...drops.map(d => (d.claimed ? d.required : d.minutes))) / drops.at(-1).required) * 100 : 0;
    return h('button', {
      type: 'button', class: 'card', data: { key: 'card' + c.id }, 'aria-label': t('Mine {} now', c.game), title: c.name,
      onclick: async () => (await tell({ do: 'mine', campaign: c.id })) && scrollTo({ top: 0 }),
    }, picture(cover(c.cover, 600), 'cover', true), h('strong', {}, c.game), timed('ends', c.ends),
      h('div', { class: 'fill' }, h('i', { css: { '--p': Math.min(100, part).toFixed(1) + '%' } })));
  });
  return [h('div', { class: 'turn' }, h('h2', {}, t('Up next')), h('a', { class: 'small', href: '/mining/plan' }, t('Show the plan'))), cards.length ? h('div', { class: 'shelf scroll' }, cards)
    : h('p', { class: 'empty' }, t('Nothing else to earn for your games right now.'), ' ', h('a', { class: 'small', href: '/settings' }, byList() ? t('Add games') : t('Change the mode')))];
}

let catalog = null;
let catalogAt = 0;
let catalogFor;

async function loadCatalog() {
  const claimed = S.activity.find(e => e.kind === 'claimed' || /^Day \d/.test(e.text))?.at;
  const version = `${S.next} ${S.linked_at} ${claimed} ${S.account?.login}`;
  if (catalogFor === version) return;
  catalogFor = version;
  const of = seat;
  try {
    const list = JSON.parse(await ask(`/api/command/${of}`, '{"do":"catalog"}'));
    if (of !== seat) return;
    catalog = list;
    catalogAt++;
    render();
  } catch (e) {
    toast(e.message);
    setTimeout(() => (catalogFor = undefined), 5000);
  }
}

const same = (a, b) => a.toLowerCase() === b.toLowerCase();
const plain = text => text.normalize('NFD').replace(/\p{M}/gu, '').toLowerCase().trim();
const only = names => [...new Set(names.filter(Boolean))];
const called = (c, which = () => true) => (c.name === c.game && only(c.drops.filter(which).map(d => d.name)).join(', ')) || c.name;
const has = (list, game) => list.some(g => same(g, game));
const isPicked = game => has(S.games, game);
const linkOf = c => (c.free || c.linked ? 'linked' : c.linked === false ? 'not' : 'unknown');
const linkPage = c => linkOf(c) === 'not' && !/^https:\/\/(www\.)?twitch\.tv\/?$/.test(c.link_url) && c.link_url;
const inTime = d => !d.claimed && now() + d.need * 60 <= d.ends;
const soon = c => c.starts > now();
const starts = c => t('Starts {}', new Date(c.starts * 1000).toLocaleString(local, { day: 'numeric', month: 'short', hour: '2-digit', minute: '2-digit' }));
const running = game => (catalog ?? S.campaigns).filter(c => same(c.game, game));

function gameState(game) {
  const all = running(game);
  if (!all.length) return t('No campaign right now');
  const list = all.filter(c => !soon(c));
  if (!list.length) return starts(all.reduce((a, b) => (b.starts < a.starts ? b : a)));
  if (list.every(c => linkOf(c) === 'not')) return t('Game account not linked');
  const drops = list.flatMap(timedDrops);
  const left = drops.filter(d => !d.claimed).length;
  return left ? t('{} of {} drops earned', drops.length - left, drops.length) : t('Everything earned');
}

let dragged = null;
function picked() {
  const move = (from, to) => {
    const games = [...S.games];
    games.splice(to, 0, ...games.splice(from, 1));
    saveGames(games);
  };
  const tool = (name, game, text, act, off) =>
    h('button', { type: 'button', disabled: off, data: { key: name + game }, title: text, 'aria-label': `${text}: ${game}`, onclick: act }, icon(name));
  const rows = S.games.map((game, i) => h('li', {
    draggable: 'true', data: { game },
    ondragstart: e => {
      dragged = e.currentTarget;
      dragged.classList.add('drag');
      e.dataTransfer.effectAllowed = 'move';
    },
    ondragover: e => {
      e.preventDefault();
      const row = e.currentTarget;
      if (!dragged || row === dragged) return;
      const { top, height } = row.getBoundingClientRect();
      row[e.clientY < top + height / 2 ? 'before' : 'after'](dragged);
    },
    ondrop: e => e.preventDefault(),
    ondragend: () => {
      dragged.classList.remove('drag');
      dragged = null;
      const games = [...$('picked').querySelectorAll('li')].map(li => li.dataset.game);
      drawn.delete('picked');
      saveGames(games);
    },
  }, picture(cover(running(game)[0]?.cover, 150), 'cover', true), h('div', {}, h('b', {}, game), h('small', {}, gameState(game))),
    h('div', { class: 'tools' },
      tool('up', game, t('Move up'), () => move(i, i - 1), i === 0),
      tool('down', game, t('Move down'), () => move(i, i + 1), i === S.games.length - 1),
      tool('remove', game, t('Remove'), () => saveGames(S.games.filter(g => g !== game))))));
  return [h('h2', {}, t('Your games')), rows.length
    ? [h('p', { class: 'dim' }, t('The first one that can be earned is mined. Drag to change the order.')), h('ul', { class: 'games' }, rows)]
    : h('p', { class: 'empty' }, t('None yet. Add the games you want drops for.'))];
}

function addable() {
  if (!catalog) return h('li', { class: 'empty' }, t('Reading the list.'));
  const words = plain($('wanted').value);
  const games = [...new Set(catalog.filter(c => timedDrops(c).length).map(c => c.game))]
    .filter(game => !isPicked(game) && plain(game).includes(words))
    .map(game => [running(game).some(c => linkOf(c) === 'linked') ? 0 : 1, game])
    .sort(([a, x], [b, y]) => a - b || x.localeCompare(y, local));
  if (!games.length) return h('li', { class: 'empty' }, t('No running campaign for this search.'));
  return games.slice(0, 8).map(([, game]) => h('li', {}, picture(cover(running(game)[0].cover, 150), 'cover', true),
    h('div', {}, h('b', {}, game), h('small', {}, gameState(game))),
    h('button', {
      type: 'button', class: 'small', 'aria-label': t('Add {}', game), data: { key: 'add' + game },
      onclick: () => {
        $('wanted').value = '';
        saveGames([...S.games, game]);
      },
    }, t('Add'))));
}

function modes() {
  return MODES.map(([id, name, text]) => h('label', { class: 'mode' },
    h('input', {
      type: 'radio', name: 'mode', value: id, checked: S.mode === id, data: { key: id },
      onchange: async () => {
        if (await tell({ do: 'mode', mode: id })) return;
        drawn.delete('modes');
        render();
      },
    }), h('b', {}, t(name)), h('small', {}, t(text))));
}

const fits = (c, id) => id === 'all' || (soon(c) ? id === 'soon' : id === 'event' ? c.event : linkOf(c) === id);
function filters() {
  const count = id => (catalog ?? []).filter(c => fits(c, id)).length;
  return FILTERS.map(([id, name]) => h('button', {
    type: 'button', 'aria-pressed': String(filter === id), data: { key: id },
    onclick: () => {
      filter = id;
      render();
    },
  }, catalog ? `${t(name)} ${count(id)}` : t(name)));
}

function noCampaign() {
  if (!catalog.length) return t('The list has not been read yet.');
  if ($('search').value.trim()) return t('No running campaign for this search.');
  if (filter === 'event') return t('No event is running right now.');
  if (filter === 'soon') return t('Nothing is announced right now.');
  if (!S.account) return t('Sign in to Twitch to see which games you have linked.');
  return filter === 'linked' ? t('No running campaign for a game you have linked.') : t('Every running campaign is for a game you have linked.');
}

function entry(c, page) {
  const drops = timedDrops(c);
  const sum = of => drops.reduce((all, d) => all + of(d), 0);
  const [minutes, days, done] = c.event
    ? [sum(d => d.required), sum(d => d.times), sum(d => (d.claimed ? d.times : d.done))] : [drops.at(-1)?.required, 1, 0];
  const again = drops.find(d => !d.claimed && d.opens > now());
  const any = names => new Intl.ListFormat(local, { type: 'disjunction' }).format(names);
  const [wear, inside] = [only(drops.map(d => !d.claimed && d.wear)), only(drops.flatMap(d => d.inside))];
  return h('div', {},
    h('small', {}, `${called(c)}. `, soon(c) ? starts(c) : timed('ends', c.ends), '. ',
      !drops.length ? t('Not earned by watching.') : drops.some(d => d.times > 1) ? t('{} a day on {} days.', long(drops[0].required * 60), days) : t('{} in total.', long(minutes * 60, false)),
      done > 0 && done < days && ` ${t('{} of {} days done', done, days)}.`,
      again && [' ', timed('again', again.opens), '.'],
      wear.length > 0 && ` ${t('Counts while you wear {} in chat.', any(wear))}`,
      inside.length > 0 && ` ${t('Can contain {}.', any(inside))}`,
      c.free && !c.linked && !c.event && ` ${t('Needs no linked account.')}`),
    drops.length > 0 && h('div', { class: 'gifts' }, drops.slice(0, 8).map(d => {
      const pic = picture(d.image, 'pic' + (d.claimed ? ' got' : ''), true);
      pic.title = `${d.name}, ${d.claimed ? t('claimed') : d.done ? t('{} of {} days done', d.done, d.times) : t('{} min', d.required)}`;
      return pic;
    }), drops.length > 8 && h('small', {}, t('and {} more', drops.length - 8))),
    linkPage(c) !== page && linkTo(linkPage(c)));
}

const opened = new Set();
function catalogRows() {
  if (!catalog) return h('li', { class: 'empty' }, t('Reading the list.'));
  const words = plain($('search').value);
  const games = new Map();
  for (const c of catalog.filter(c => fits(c, filter))) games.set(c.game, [...(games.get(c.game) ?? []), c]);
  const rows = [...games].filter(([game]) => plain(game).includes(words)).sort(([a, [x]], [b, [y]]) => (filter === 'soon' && x.starts - y.starts) || a.localeCompare(b, local));
  if (!rows.length) return h('li', { class: 'empty' }, noCampaign());
  return rows.map(([game, list]) => {
    const page = list.map(linkPage).find(Boolean);
    const [first, second, ...more] = list.sort((a, b) => !timedDrops(a).length - !timedDrops(b).length).map(c => entry(c, page));
    const marks = [has(S.stars, game) && t('Favorite game'), !byList() && has(S.never, game) && t('Never mined'),
      list.some(c => c.skip || c.drops.some(d => d.skip)) && t('Partly left out')].filter(Boolean).join(', ');
    return h('li', {}, picture(cover(list[0].cover, 150), 'cover', true), h('h3', {}, game, marks && h('small', {}, marks)),
      h('div', { class: 'tools' }, linkTo(page), S.account && h('button', {
        type: 'button', title: t('Options'), 'aria-label': `${t('Options')}: ${game}`, data: { key: 'options' + game }, onclick: () => {
          chosen = game;
          $('choice').showModal();
          render();
        },
      }, icon('more'))),
      h('div', { class: 'camp' }, S.account && list.some(c => !soon(c) && linkOf(c) === 'unknown') && h('small', {}, t('Twitch does not say yet whether you have linked it.')),
        first, second,
        more.length > 0 && h('details', { open: opened.has(game), ontoggle: e => opened[e.currentTarget.open ? 'add' : 'delete'](game) },
          h('summary', { data: { key: 'more' + game } }, t(more.length > 1 ? '{} more campaigns' : '{} more campaign', more.length)), more)));
  });
}

function choice() {
  const box = (key, text, note, checked, make, off) => h('label', { class: 'tick' }, h('input', {
    type: 'checkbox', checked, disabled: off, data: { key }, onchange: async e => {
      const command = make(e.currentTarget.checked);
      const ok = await tell(command);
      drawn.delete('choice');
      if (ok && command.do === 'skip') catalogFor = undefined;
      render();
    },
  }), h('b', {}, text), note && h('small', {}, note));
  const wish = list => on => ({ do: 'wish', list, name: chosen, on });
  const skip = id => on => ({ do: 'skip', id, on: !on });
  const list = running(chosen).filter(c => timedDrops(c).length);
  return [
    h('div', { class: 'turn' }, h('h2', {}, chosen), h('button', { type: 'button', class: 'small', title: t('Close'), 'aria-label': t('Close'), onclick: () => $('choice').close() }, icon('remove'))),
    box('star', t('Favorite game'), t('You hear about it when a campaign is announced or starts.'), has(S.stars, chosen), wish('stars')),
    !byList() && box('never', t('Never mine this game'), t('You can still start it by hand.'), has(S.never, chosen), wish('never')),
    list.length > 0 && h('h3', {}, t('What you want to earn')),
    list.map(c => [
      box(c.id, c.name, soon(c) ? starts(c) : timed('ends', c.ends), !c.skip, skip(c.id)),
      h('div', { class: 'ticks' }, timedDrops(c).map(d => box(d.id, d.name, d.claimed ? t('Claimed') : t('{} min', d.required), !c.skip && !d.skip, skip(d.id), c.skip || d.claimed))),
      !soon(c) && linkOf(c) !== 'not' && timedDrops(c).some(inTime) && button(t('Mine now'), async () => (await tell({ do: 'mine', campaign: c.id })) && visit('/mining'), 'small', 'mine' + c.id),
    ]),
  ];
}

async function fetchList(command) {
  try {
    return JSON.parse(await ask(`/api/command/${seat}`, JSON.stringify({ do: command })));
  } catch (e) {
    toast(e.message);
    return null;
  }
}

let planFor;
async function loadPlan() {
  const version = `${seat} ${S.mode} ${S.games} ${S.queue} ${S.current?.drop} ${S.current?.campaign} ${JSON.stringify(S.rest)} ${Math.floor(now() / 300)}`;
  if (planFor === version) return;
  planFor = version;
  const list = await fetchList('plan');
  if (planFor !== version) return;
  if (list) plans = list;
  else setTimeout(() => (planFor = undefined), 5000);
  render();
}

function plan() {
  if (!S.account) return h('p', { class: 'empty' }, t('Sign in to Twitch first.'));
  if (!plans) return h('p', { class: 'empty' }, t('Reading the list.'));
  const of = id => campaign(id) ?? catalog?.find(c => c.id === id);
  const gifts = (c, ids) => c.drops.filter(d => ids.includes(d.id)).map(d => {
    const pic = picture(d.image, 'pic', true);
    pic.title = d.name;
    return pic;
  });
  let last;
  const steps = plans.steps.filter(s => of(s.campaign)).map((s, i) => {
    const c = of(s.campaign);
    const title = day(s.from) === t('Today') ? t('Today') : new Date(s.from * 1000).toLocaleDateString(local, { weekday: 'long', day: 'numeric', month: 'long' });
    const first = title !== last && h('li', { class: 'day' }, title);
    last = title;
    return [first, h('li', { class: i ? '' : 'cur' }, h('time', { class: 'num' }, i || !S.current ? hour(s.from) : t('Now')), h('i'), picture(cover(c.cover, 150), 'cover', true),
      h('div', {}, h('b', {}, c.game), h('small', {}, c.name), h('div', { class: 'gifts' }, gifts(c, s.drops))),
      h('small', { class: 'num' }, long(s.to - s.from, false)))];
  });
  const late = m => soon(of(m.campaign)) || !of(m.campaign).drops.some(d => m.drops.includes(d.id) && inTime(d));
  const missed = plans.missed.filter(m => of(m.campaign)).map(m => {
    const c = of(m.campaign);
    return h('li', {}, picture(cover(c.cover, 150), 'cover', true),
      h('div', {}, h('b', {}, c.game), h('small', {}, c.name, '. ', timed('ends', c.ends)), h('div', { class: 'gifts' }, gifts(c, m.drops))),
      !late(m) && button(t('Mine now'), async () => (await tell({ do: 'mine', campaign: c.id })) && visit('/mining'), 'small', 'mine' + c.id));
  });
  return [
    h('div', {}, S.paused && h('p', { class: 'note' }, t('Paused, nothing is being watched.')), steps.length ? h('ol', { class: 'steps' }, steps) : h('p', { class: 'empty' }, t('Nothing to earn for your games right now.'))),
    missed.length > 0 && h('div', {}, h('h2', {}, t("Won't finish in time")),
      !plans.missed.filter(m => of(m.campaign)).every(late) && h('p', { class: 'dim' }, t('There is not enough time with the current order.'), ' ', more('questions#why-will-a-drop-not-finish-in-time')), h('ul', { class: 'games' }, missed)),
  ];
}

let statsFor;
async function loadStats() {
  const version = `${seat} ${S.activity.find(e => e.kind === 'claimed')?.at} ${Math.floor(now() / 300)}`;
  if (statsFor === version) return;
  statsFor = version;
  const list = await fetchList('stats');
  if (statsFor !== version) return;
  if (list) stats = list;
  else setTimeout(() => (statsFor = undefined), 5000);
  render();
}

const WEEKS = 12;
function statistics() {
  if (!stats) return h('p', { class: 'empty' }, t('Reading the list.'));
  const noon = text => new Date(`${text}T12:00:00`);
  const monday = date => {
    const d = new Date(date.getFullYear(), date.getMonth(), date.getDate(), 12);
    d.setDate(d.getDate() - ((d.getDay() + 6) % 7));
    return d;
  };
  const empty = () => ({ drops: 0, watched: 0, points: 0 });
  const [weeks, whole, games] = [new Map(), empty(), new Map()];
  const start = monday(new Date(now() * 1000));
  for (let back = WEEKS - 1; back >= 0; back--) {
    const d = new Date(start);
    d.setDate(d.getDate() - back * 7);
    weeks.set(d.toDateString(), { from: d, ...empty() });
  }
  for (const [date, of] of Object.entries(stats.days)) {
    const sums = [whole, weeks.get(monday(noon(date)).toDateString())].filter(Boolean);
    for (const sum of sums) sum.points += of.points;
    for (const [game, [seconds, drops]] of Object.entries(of.games)) {
      for (const sum of sums) {
        sum.watched += seconds / 3600;
        sum.drops += drops;
      }
      const all = games.get(game) ?? { drops: 0, watched: 0 };
      games.set(game, { drops: all.drops + drops, watched: all.watched + seconds / 3600 });
    }
  }
  if (!games.size && !whole.points) return h('p', { class: 'empty' }, t('Nothing to count yet. This fills up while drops are mined.'));
  const list = [...weeks.values()];
  const num = value => value.toLocaleString(local, { maximumFractionDigits: value < 10 ? 1 : 0 });
  const unit = { drops: v => t(v === 1 ? '{} drop' : '{} drops', num(v)), watched: v => t('{} hours', num(v)), points: v => t('{} points', num(v)) };
  const short = d => d.toLocaleDateString(local, { day: 'numeric', month: 'short' });
  const most = Math.max(...list.map(w => w[chart]), 0) || 1;
  const top = list.findLast(w => w[chart] === most);
  const told = h('p', { class: 'dim num', 'aria-live': 'polite' });
  const tellWeek = w => (told.textContent = t('Week of {}: {}', short(w.from), unit[chart](w[chart])));
  tellWeek(list.at(-1));
  const best = [...games].sort(([, a], [, b]) => b.watched - a.watched).slice(0, 8);
  const tile = (id, name) => h('div', {}, h('dt', {}, name), h('dd', {}, num(list.at(-1)[id])), h('small', {}, t('{} in total', num(whole[id]))));
  return [
    h('div', { class: 'block' }, h('h2', {}, t('This week')),
      h('dl', { class: 'tiles num' }, tile('drops', t('Drops')), tile('watched', t('Hours watched')), tile('points', t('Channel points')))),
    h('div', { class: 'block' }, h('h2', {}, t('Last {} weeks', WEEKS)),
      h('div', { class: 'filter langs', role: 'group', 'aria-label': t('Last {} weeks', WEEKS) }, CHARTS.map(([id, name]) => h('button', {
        type: 'button', 'aria-pressed': String(id === chart), data: { key: 'chart' + id }, onclick: () => {
          chart = id;
          render();
        },
      }, t(name)))),
      told,
      h('div', { class: 'bars num' }, list.map(w => h('button', {
        type: 'button', 'aria-label': t('Week of {}: {}', short(w.from), unit[chart](w[chart])), data: { key: 'week' + short(w.from) },
        onpointerenter: () => tellWeek(w), onfocus: () => tellWeek(w), onclick: () => tellWeek(w), onpointerleave: () => tellWeek(list.at(-1)),
      }, w === top && w[chart] > 0 && h('b', {}, num(w[chart])), h('i', { css: { '--h': `${(w[chart] / most) * 100}%` } }), h('small', {}, short(w.from)))))),
    best.length > 0 && h('div', { class: 'block' }, h('h2', {}, t('Top games')),
      h('ul', { class: 'games best num' }, best.map(([game, of]) => h('li', {}, picture(cover(running(game)[0]?.cover, 150), 'cover', true),
        h('div', {}, h('b', {}, game), h('small', {}, `${unit.watched(of.watched)}, ${unit.drops(of.drops)}`),
          h('div', { class: 'fill' }, h('i', { css: { '--p': `${(of.watched / (best[0][1].watched || 1)) * 100}%` } }))))))),
  ];
}

function copy(text) {
  const box = h('textarea', { readonly: true, class: 'away' });
  box.value = text;
  document.body.append(box);
  box.select();
  const ok = document.execCommand('copy');
  box.remove();
  toast(ok ? t('Copied') : t('Copying did not work. Select the text yourself.'));
}

function redeem(code) {
  const a = code.link && link(t('Redeem on {}', new URL(code.link).hostname.replace(/^www\./, '')), code.link, 'small main');
  if (a && code.code) a.addEventListener('click', () => copy(code.code));
  return a;
}

function codes() {
  const list = S.codes ?? [];
  return h('div', { class: 'codes' },
    h('p', { class: 'dim' }, t('Rewards you redeem in the game or on its website.'), ' ', more('activity#codes')),
    list.length ? h('ul', { class: 'games' }, list.map(c => h('li', {}, picture(c.image, 'cover pic', true),
      h('div', {}, h('b', {}, c.name), c.code && h('code', {}, c.code), h('small', {}, [c.game, day(c.at)].filter(Boolean).join(', '))),
      h('div', { class: 'do' }, redeem(c), c.code && button(t('Copy'), () => copy(c.code), 'small', 'code' + c.code)))))
      : h('p', { class: 'empty' }, t('No codes yet.')),
    h('div', { class: 'acts' }, link(t('Open the inventory on Twitch'), 'https://www.twitch.tv/drops/inventory', 'act low')));
}

const PAGE = { claimed: 35, events: 20 };
let turned = {};

function paged(id, title, all) {
  const last = Math.max(0, Math.ceil(all.length / PAGE[id]) - 1);
  const at = (turned[id] = Math.min(turned[id] ?? 0, last));
  const turn = (by, name, arrow) => h('button', {
    type: 'button', class: 'small', data: { key: id + by }, 'aria-label': name, title: name, disabled: at + by < 0 || at + by > last,
    onclick: () => {
      turned[id] = at + by;
      $(id).querySelector('.scroll')?.scrollTo({ left: 0, behavior: 'instant' });
      render();
    },
  }, icon(arrow));
  const head = h('div', { class: 'turn' }, h('h2', {}, title),
    last > 0 && [turn(-1, t('Newer'), 'up'), h('span', { class: 'num' }, t('{} of {}', at + 1, last + 1)), turn(1, t('Older'), 'down')]);
  return [head, all.slice(at * PAGE[id], (at + 1) * PAGE[id])];
}

function claimed() {
  const [head, page] = paged('claimed', t('Claimed drops'), S.activity.filter(e => e.kind === 'claimed'));
  const list = page.map(e => {
    const [, name, game] = e.text.match(/^Claimed (.*) \((.*)\)$/) ?? [, e.text, ''];
    const title = day(e.at);
    const when = title === t('Today') ? `${title}, ${hour(e.at)}` : title === t('Yesterday') ? title
      : new Date(e.at * 1000).toLocaleDateString(local, { day: 'numeric', month: 'short' });
    return h('li', {}, picture(e.image || running(game).flatMap(c => c.drops).find(d => d.name === name)?.image || cover(running(game)[0]?.cover, 600), 'pic', true), h('strong', { title: name }, name),
      h('small', {}, game), h('small', {}, h('time', { title: `${title}, ${hour(e.at)}` }, when)));
  });
  return [head, list.length ? h('ul', { class: 'drops scroll num' }, list)
    : h('p', { class: 'empty' }, t('None yet. Every drop you get shows up here.'))];
}

function events() {
  if (!S.activity.length) return [h('h2', {}, t('Log')), h('p', { class: 'empty' }, t('Nothing has happened yet.'))];
  const [head, page] = paged('events', t('Log'), S.activity);
  let last;
  const lines = page.map(e => {
    const title = day(e.at);
    const first = title !== last && h('li', { class: 'day' }, title);
    last = title;
    return [first, h('li', { class: e.kind }, h('time', {}, hour(e.at)), h('i'), h('span', {}, said(e.text)))];
  });
  return [head, h('ol', { class: 'num' }, lines)];
}

const me = () => ({ ...people.find(p => p.id === seat), ...S.account });
const name = () => me().login;
function face({ login, picture: address }) {
  const letter = h('u', {}, login ? login[0] : icon('person'));
  if (!address) return letter;
  const e = h('img', { class: 'face', alt: '', decoding: 'sync', draggable: 'false' });
  e.addEventListener('error', () => e.replaceWith(letter), { once: true });
  e.src = address;
  return e;
}

function keep(id) {
  seat = id;
  sessionStorage.setItem('seat', id);
  localStorage.setItem('seat', id);
}

function go(id) {
  shut('people');
  keep(id);
  source?.close();
  clearTimeout(retry);
  [S, catalog, catalogFor, pending, found, turned, plans, stats] = [null, null, undefined, null, {}, {}, null, null];
  planFor = statsFor = undefined;
  if ($('choice').open) $('choice').close();
  drawn.clear();
  scrollTo(0, 0);
  start();
}

async function add() {
  try {
    const id = Number(await ask('/api/add', ''));
    await ask(`/api/command/${id}`, JSON.stringify({ do: 'sign_in' }));
    go(id);
    visit('/mining');
  } catch (e) {
    shut('people');
    toast(e.message);
  }
}

async function leave() {
  const [of, own] = [seat, name()];
  shut('people');
  if (own && !confirm(t(of === 1 ? 'Sign out {}? The games you picked stay.' : 'Sign out {}? The games you picked for this account and its activity are removed here.', own))) return;
  const other = people.find(p => p.id !== of && p.login);
  if (await tell({ do: 'sign_out' }, of) && seat === of && (other || of !== 1)) go(other?.id ?? 1);
}

const item = (name, text, act) => h('button', { type: 'button', class: 'item', data: { key: name }, onclick: act }, icon(name), text);
function accounts() {
  const list = people.filter(p => !p.empty || p.id === seat);
  return [
    h('ul', { class: 'crew' }, list.map(p => h('li', {}, h('button', {
      type: 'button', class: 'me', 'aria-current': p.id === seat && 'true', data: { key: 'seat' + p.id }, onclick: () => (p.id === seat ? shut('people') : go(p.id)),
    }, face(p), h('b', {}, p.login ?? t('New account')), h('small', {}, said(p.text)))))),
    h('div', { class: 'items' }, name() && item('add', t('Add account'), add),
      name() ? item('leave', t('Sign out {}', name()), leave) : seat !== 1 && item('leave', t('Remove this account'), leave)),
  ];
}

async function readFiles(files) {
  const of = seat;
  const mine = (found = {});
  for (const file of files) {
    if (file.size > 1024 * 1024) {
      mine.error = t('{} is too large to be a file of TwitchDropsMiner.', file.name);
      continue;
    }
    const bytes = await file.arrayBuffer();
    let json = null;
    try { json = JSON.parse(new TextDecoder().decode(bytes)); } catch {}
    if (Array.isArray(json?.priority)) {
      mine.games = json.priority.filter(g => typeof g === 'string');
      mine.mode = ['priority_list', 'ending_soonest', 'low_availability'].find((_, i) => i === (json.priority_mode?.data ?? json.priority_mode ?? 0));
    } else {
      try { await ask(`/api/login-file/${of}`, bytes, 'application/octet-stream'); } catch (e) { mine.error = `${file.name}: ${said(e.message)}`; }
    }
  }
  render();
}

function crewPart() {
  const games = found.games;
  const take = list => async () => {
    const [of, mine] = [seat, found];
    if ((await saveGames(list)) && (!mine.mode || (await tell({ do: 'mode', mode: mine.mode }, of)))) delete mine.games;
    render();
  };
  return [
    h('div', { class: 'block' }, h('h2', {}, t('Accounts')),
      h('p', { class: 'dim' }, t('Every account mines at the same time.'), ' ', more('accounts#more-accounts')),
      accounts(),
      !S.account && h('div', { class: 'acts' }, button(t('Get a code'), async () => (await tell({ do: 'sign_in' })) && visit('/mining')))),
    h('div', { class: 'block' }, h('h2', {}, t('Move from TwitchDropsMiner')),
      h('p', { class: 'dim' }, S.account?.imported && `${t('The login of {} comes from TwitchDropsMiner.', S.account.login)} `, t('Close the original first, then choose its cookies.jar and settings.json.'), ' ', more('accounts#move-from-twitchdropsminer')),
      h('div', { class: 'acts' }, button(t('Choose files'), () => {
        const input = h('input', { type: 'file', multiple: true });
        input.addEventListener('change', () => readFiles(input.files));
        input.click();
      }, 'act low')),
      found.error && h('p', { class: 'note' }, found.error),
      S.offer && h('div', { class: 'found' }, h('p', {}, t(S.account ? 'This is the login of {}. It replaces {}.' : 'This is the login of {}.', h('b', {}, S.offer), S.account?.login)),
        h('div', { class: 'acts' }, button(t('Use this login'), () => tell({ do: 'take_over' })))),
      games && h('div', { class: 'found' }, games.length
        ? [h('p', {}, t(games.length === 1 ? '{} game: {}' : '{} games: {}', games.length, games.join(', '))),
          found.mode && h('p', { class: 'dim' }, t('The mode is taken over too: {}.', t(MODES.find(([id]) => id === found.mode)[1])), found.mode !== 'priority_list' && ` ${t('The list is kept for Priority list only.')}`),
          h('div', { class: 'acts' }, button(S.games.length ? t('Replace my games') : t('Use these games'), take(games)),
            S.games.length > 0 && button(t('Add to my games'), take([...S.games, ...games.filter(g => !isPicked(g))]), 'act low'))]
        : h('p', {}, t('The list of games in this settings.json is empty.')))),
  ];
}

function finder(input, list) {
  let [timer, turn, at] = [0, 0, -1];
  const box = h('ul', { id: 'found', class: 'picks', role: 'listbox', 'aria-label': input.placeholder, hidden: true });
  const note = h('p', { class: 'dim', role: 'status' });
  const rows = () => [...box.querySelectorAll('[role=option]')];
  const mark = to => {
    at = to;
    rows().forEach((row, n) => row.setAttribute('aria-selected', n === at));
    input.setAttribute('aria-activedescendant', rows()[at]?.id ?? '');
    rows()[at]?.scrollIntoView({ block: 'nearest' });
  };
  const show = open => {
    box.hidden = !open;
    input.setAttribute('aria-expanded', open);
    mark(-1);
    if (open) [box, input].forEach(e => e.scrollIntoView({ block: 'nearest' }));
  };
  const stop = () => {
    clearTimeout(timer);
    turn++;
    show(false);
  };
  const pick = async name => {
    stop();
    if (await tell({ do: 'wish', list, name, on: true })) input.value = '';
  };
  const row = (c, n) => h('li', { id: 'found' + n, role: 'option', 'aria-selected': 'false', onclick: () => pick(c.login) },
    picture(c.image, 'face'),
    h('div', {}, h('b', {}, c.name), c.name.toLowerCase() !== c.login && h('small', {}, c.login)),
    h('span', { class: 'dim num' }, t('{} followers', c.followers.toLocaleString(local, { notation: 'compact' }))),
    c.live ? h('i', { role: 'img', 'aria-label': t('Live'), title: t('Live') }) : h('span'));
  const look = async () => {
    const mine = ++turn;
    const all = await ask('/api/search', JSON.stringify(input.value.trim())).then(JSON.parse).catch(() => null);
    if (mine !== turn) return;
    const fresh = all?.filter(c => !S[list].includes(c.login)) ?? [];
    box.replaceChildren(...fresh.map(row));
    note.textContent = all?.length === 0 ? t('No channel found') : '';
    show(fresh.length > 0);
  };
  const keys = {
    ArrowDown: () => mark((at + 1) % rows().length),
    ArrowUp: () => mark((at > 0 ? at : rows().length) - 1),
    Enter: () => rows()[at].click(),
    Escape: stop,
  };
  box.addEventListener('mousedown', e => e.preventDefault());
  input.addEventListener('blur', () => document.querySelector(':active') ? addEventListener('mouseup', () => setTimeout(stop), { once: true }) : stop());
  input.addEventListener('input', () => {
    clearTimeout(timer);
    if (input.value.trim().length > 1) return (timer = setTimeout(look, 250));
    note.textContent = '';
    stop();
  });
  input.addEventListener('keydown', e => {
    if (box.hidden || !keys[e.key] || (e.key === 'Enter' && at < 0)) return;
    e.preventDefault();
    keys[e.key]();
  });
  return [box, note];
}

function wishes(list, title, text, label, games) {
  const find = list === 'streamers';
  const input = h('input', {
    type: 'text', name: 'name', placeholder: label, 'aria-label': label, list: games && 'all-games', autocomplete: 'off', data: { key: 'wish' + list },
    ...(find && { role: 'combobox', 'aria-autocomplete': 'list', 'aria-expanded': 'false', 'aria-controls': 'found', spellcheck: 'false', autocapitalize: 'none' }),
  });
  return [
    h('h2', {}, title), h('p', { class: 'dim' }, text),
    h('form', {
      class: 'ask', onsubmit: async e => {
        e.preventDefault();
        const form = e.currentTarget;
        const name = new FormData(form).get('name').trim();
        if (name && (await tell({ do: 'wish', list, name, on: true }))) form.reset();
      },
    }, input, h('button', { class: 'act low' }, t('Add')), find && finder(input, list)),
    S[list].length > 0 && h('ul', { class: 'chips' }, S[list].map(name => h('li', {}, name, h('button', {
      type: 'button', title: t('Remove'), 'aria-label': `${t('Remove')}: ${name}`, data: { key: list + name }, onclick: () => tell({ do: 'wish', list, name, on: false }),
    }, icon('remove'))))),
  ];
}

const clockOf = minute => `${two(Math.floor(minute / 60))}:${two(minute % 60)}`;
const minuteOf = text => text.split(':').reduce((sum, part) => sum * 60 + Number(part), 0);
function schedule() {
  const rest = S.rest ?? { from: 18 * 60, to: 23 * 60, days: [1, 2, 3, 4, 5, 6, 7] };
  const weekday = n => new Date(Date.UTC(2024, 0, n)).toLocaleDateString(local, { weekday: 'short', timeZone: 'UTC' });
  const time = (name, label) => h('label', {}, label, h('input', { type: 'time', name, value: clockOf(rest[name]), required: true }));
  return [
    h('h2', {}, t('Schedule')),
    h('p', { class: 'dim' }, S.rest ? t('Mining pauses at these times and goes on by itself.') : t('Pauses mining at set times.'), ' ', more('start#when-you-watch-twitch-yourself')),
    h('form', {
      onsubmit: e => {
        e.preventDefault();
        const form = new FormData(e.currentTarget);
        const { timeZone: zone } = Intl.DateTimeFormat().resolvedOptions();
        tell({ do: 'rest', rest: { from: minuteOf(form.get('from')), to: minuteOf(form.get('to')), days: form.getAll('day').map(Number), zone } });
      },
    }, h('div', { class: 'days' }, [1, 2, 3, 4, 5, 6, 7].map(n => h('label', {}, h('input', { type: 'checkbox', name: 'day', value: n, checked: rest.days.includes(n) }), h('span', {}, weekday(n))))),
      h('div', { class: 'times' }, time('from', t('from')), time('to', t('to'))),
      h('div', { class: 'acts' }, h('button', { class: 'act low' }, S.rest ? t('Save') : t('Use this schedule')),
        S.rest && button(t('Remove'), () => tell({ do: 'rest', rest: null }), 'act low'))),
  ];
}

function messagesPart() {
  const to = S.notify;
  const save = (address, about) => tell({ do: 'notify', address, about, lang });
  return [
    h('div', { class: 'block' }, h('h2', {}, t('Messages to your phone')),
      h('p', { class: 'dim' }, t('Works with ntfy, Discord, Telegram and Gotify.'), ' ', more('messages', t('How to get the address'))),
      h('form', {
        class: 'ask', onsubmit: async e => {
          e.preventDefault();
          const form = e.currentTarget;
          if (await save(new FormData(form).get('address'), to?.about ?? ABOUT.map(([id]) => id))) form.reset();
        },
      }, h('input', { type: 'url', name: 'address', required: true, placeholder: 'https://', 'aria-label': t('Address for messages'), autocomplete: 'off', data: { key: 'address' } }),
        h('button', { class: 'act low' }, t('Save'))),
      to && h('div', { class: 'found' }, h('p', {}, t('Messages go to {}.', h('b', {}, to.to))),
        h('div', { class: 'acts' }, button(t('Send a test'), () => tell({ do: 'test_message' })), button(t('Remove'), () => save('', to.about), 'act low')))),
    h('div', { class: 'block' }, h('h2', {}, t('When to send one')),
      to ? h('div', { class: 'ticks' }, ABOUT.map(([id, name]) => h('label', { class: 'tick' }, h('input', {
        type: 'checkbox', checked: to.about.includes(id), data: { key: 'about' + id },
        onchange: e => save(null, ABOUT.map(([one]) => one).filter(one => (one === id ? e.currentTarget.checked : to.about.includes(one)))),
      }), h('b', {}, t(name))))) : h('p', { class: 'dim' }, t('Save an address first.'))),
    h('div', { class: 'block' }, wishes('stars', t('Favorite games'), [t('You hear about new campaigns of these games.'), ' ', more('messages#favorite-games')], t('Name of the game'), true)),
  ];
}

function pauser() {
  const off = S.paused || S.resting;
  return [
    h('h2', {}, t('Mining')),
    h('p', { class: 'dim' }, off ? t('Paused, nothing is being watched.') : t('Running. Pause it when you want to watch Twitch yourself.')),
    h('div', { class: 'acts' }, off ? button(t('Resume'), () => tell({ do: 'resume' })) : button(t('Pause'), () => tell({ do: 'pause' }), 'act low')),
    h('div', { class: 'under' }, schedule()),
  ];
}

function paint(color) {
  accent = color;
  if (color) localStorage.setItem('accent', color);
  else localStorage.removeItem('accent');
  render();
}

async function saveCopy() {
  const copy = await fetchList('backup');
  if (!copy) return;
  const address = URL.createObjectURL(new Blob([JSON.stringify(copy, null, 2)], { type: 'application/json' }));
  h('a', { href: address, download: 'dropster.json' }).click();
  setTimeout(() => URL.revokeObjectURL(address), 10000);
}

function readCopy() {
  const input = h('input', { type: 'file', accept: '.json,application/json' });
  input.addEventListener('change', async () => {
    let json = null;
    try { json = JSON.parse(await input.files[0].text()); } catch {}
    if (json === null) return toast('This is not a backup of Dropster');
    if (confirm(t('Replace the games and settings of this account with the ones from the file?'))) tell({ do: 'restore', copy: json });
  });
  input.click();
}

function passwordPart() {
  const show = what => {
    asking = what;
    render();
    $('part-general').querySelector('.lock input, .lock button')?.focus();
  };
  const choice = (text, what) => button(text, () => show(what), 'act low');
  const field = (name, text, kind) => h('input', { type: 'password', name, autocomplete: kind, 'aria-label': text, placeholder: text, required: true });
  const bad = h('p', { class: 'bad', role: 'alert' });
  const save = h('button', { class: 'act' }, asking === 'remove' ? t('Remove password') : t('Save'));
  const send = async e => {
    e.preventDefault();
    const { old, fresh, again } = e.currentTarget.elements;
    if (fresh && fresh.value !== again.value) {
      bad.textContent = t('The two passwords are not the same');
      again.select();
      return;
    }
    save.disabled = true;
    try {
      await ask('/api/password', JSON.stringify({ old: old?.value, new: fresh?.value ?? '' }));
    } catch (e) {
      bad.textContent = said(e.message);
      save.disabled = false;
      return;
    }
    toast(fresh ? t('The password is saved') : t('The password is removed'));
    guarded = fresh ? 'page' : 'none';
    show(null);
    clearTimeout(retry);
    start();
  };
  const lock = button(t('Lock this browser'), async () => {
    await ask('/api/close', '').catch(e => toast(e.message));
    location.reload();
  }, 'act low');
  return h('div', { class: 'block lock' }, h('h2', {}, t('Password')),
    h('p', { class: 'dim' }, guarded === 'none' ? t('Without one, everybody who can reach this page can use it.')
      : guarded === 'page' ? t('This page only opens with the password.')
        : t('The password comes from PASSWORD in the settings of the container.'), ' ', more('general#password')),
    asking ? h('form', { class: 'secret', onsubmit: send },
      asking !== 'add' && field('old', t('Current password'), 'current-password'),
      asking !== 'remove' && [field('fresh', t('New password'), 'new-password'), field('again', t('Repeat the new password'), 'new-password')],
      h('p', { class: 'dim' }, asking === 'remove' ? t('Everybody who can reach this page can then use it. The address of the widget changes.') : t('At least 8 characters. The address of the widget changes.')),
      bad, h('div', { class: 'acts' }, save, button(t('Cancel'), () => show(null), 'act low')))
      : h('div', { class: 'acts' }, guarded === 'none' ? choice(t('Add a password'), 'add')
        : [guarded === 'page' && [choice(t('Change password'), 'change'), choice(t('Remove password'), 'remove')], lock]));
}

function generalPart() {
  const widget = `${location.origin}/api/widget/${seat}?key=${widgetKey}`;
  return [
    h('div', { class: 'block' }, h('h2', {}, t('Language')),
      h('div', { class: 'filter langs', role: 'group', 'aria-label': t('Language') }, Object.entries(LANGS).map(([id, [name]]) => h('button', {
        type: 'button', lang: id, 'aria-pressed': String(id === lang), data: { key: 'lang' + id }, onclick: () => change(id),
      }, name)))),
    h('div', { class: 'block' }, h('h2', {}, t('Appearance')),
      h('div', { class: 'filter langs', role: 'group', 'aria-label': t('Appearance') }, [['dark', t('Dark')], ['light', t('Light')]].map(([id, name]) => h('button', {
        type: 'button', 'aria-pressed': String(id === document.documentElement.dataset.look), data: { key: 'look' + id }, onclick: () => {
          localStorage.setItem('look', id);
          wear(id);
          render();
        },
      }, name))),
      h('div', { class: 'paints', role: 'group', 'aria-label': t('Accent color') },
        h('button', { type: 'button', class: 'auto', title: t('Color of the game'), 'aria-label': t('Color of the game'), 'aria-pressed': String(!accent), data: { key: 'paint' }, onclick: () => paint(null) }),
        ACCENTS.map(color => h('button', { type: 'button', css: { '--c': color }, title: color, 'aria-label': `${t('Accent color')} ${color}`, 'aria-pressed': String(accent === color), data: { key: 'paint' + color }, onclick: () => paint(color) })),
        h('label', { class: accent && !ACCENTS.includes(accent) ? 'own on' : 'own', title: t('Own color') }, icon('add'), h('input', { type: 'color', value: accent ?? '#8b5cf6', 'aria-label': t('Own color'), onchange: e => paint(e.currentTarget.value) })))),
    h('div', { class: 'block' }, h('h2', {}, t('Backup')),
      h('p', { class: 'dim' }, t('One file with the games, modes and settings of this account.'), ' ', more('general#backup')),
      h('div', { class: 'acts' }, button(t('Save a copy'), saveCopy, 'act low'), button(t('Restore'), readCopy, 'act low'))),
    widgetKey && h('div', { class: 'block' }, h('h2', {}, t('Widget for dashboards')),
      h('p', { class: 'dim' }, t('Shows the current drop in Homepage, Home Assistant and others.'), ' ', more('general#widget-for-dashboards')),
      h('div', { class: 'ask' }, h('input', { type: 'text', readonly: true, value: widget, 'aria-label': t('Address of the widget'), onfocus: e => e.currentTarget.select() }), button(t('Copy'), () => copy(widget), 'act low', 'widget'))),
    passwordPart(),
    h('div', { class: 'block' }, h('h2', {}, t('This page')),
      h('p', { class: 'dim' }, encrypted ? t('The saved data is encrypted with DATA_KEY.') : t('The saved data is not encrypted.'), ' ', more('general#encryption')),
      h('p', { class: 'dim' }, t('Dropster {} is free software under the AGPL 3.0 license, without any warranty.', S.version)),
      h('div', { class: 'acts' }, h('a', { class: 'act low', href: '/docs' }, t('Documentation')), link(t('Source code'), 'https://github.com/onyxhq-dev/Dropster', 'act low'))),
  ];
}

const slug = title => title.toLowerCase().match(/\w+/g).join('-');
const more = (to, text = t('Read more')) => h('a', { class: 'more', href: `/docs/${to}`, data: { key: to } }, text);
const jump = () => requestAnimationFrame(() => {
  const at = $('docs-' + location.hash.slice(1));
  at?.scrollIntoView();
  at?.focus({ preventScroll: true });
});
function docs() {
  const [, name, entries] = DOCS.find(([id]) => id === part(DOCS));
  return [
    h('h2', {}, t(name)),
    entries.map(([title, ...texts]) => h('section', { class: location.hash === '#' + slug(title) && 'here' }, h('h3', { id: 'docs-' + slug(title), tabindex: '-1' }, t(title)),
      texts.length > 1 ? h('ol', {}, texts.map(text => h('li', {}, t(text)))) : h('p', {}, t(texts[0])))),
    h('section', {}, h('p', {}, t('Installing, a lost password and a lost key are explained on GitHub.')),
      link(t('Instructions on GitHub'), 'https://github.com/onyxhq-dev/Dropster#readme', 'act low')),
  ];
}

function foot() {
  const state = !S.account ? 'Not signed in' : S.paused || S.resting ? 'Paused' : S.problem ? 'Has a problem' : 'Connected';
  return [
    S.account && h('button', { type: 'button', class: 'again', title: t('Refresh'), data: { key: 'again' }, onclick: () => tell({ do: 'refresh' }) },
      icon('refresh'), h('b', {}, t('Refresh')), h('small', {}, t('Next {}', timed('in', S.next)))),
    h('button', { type: 'button', class: 'me', title: t('Accounts'), popovertarget: 'people', data: { key: 'me' } }, face(me()), h('b', {}, name() ?? 'Twitch'),
      h('small', { class: state !== 'Connected' && 'off' }, t(state))),
  ];
}

function page() {
  const name = location.pathname.split('/')[1];
  return PAGES.includes(name) ? name : 'mining';
}
function part(list) {
  const name = location.pathname.split('/')[2];
  return (list.find(([id]) => id === name) ?? list[0])[0];
}

function visit(address) {
  if ($('choice').open) $('choice').close();
  if (address !== location.pathname + location.hash) history.pushState(null, '', address);
  scrollTo(0, 0);
  render();
  jump();
}

function tabs(id, list, open) {
  draw(id, open, () => list.map(([one, name]) => h('button', {
    type: 'button', 'aria-pressed': String(one === open), data: { key: one }, onclick: () => visit(`/${page()}/${one}`),
  }, t(name))));
}

function render() {
  if (!S) return;
  const at = page();
  const planned = at === 'mining' && location.pathname.split('/')[2] === 'plan';
  for (const [id, of] of [['tabs', 'settings'], ['views', 'activity'], ['topics', 'docs']]) {
    if (!$('page-' + of).hidden) continue;
    $(id).replaceChildren();
    drawn.delete(id);
  }
  for (const name of PAGES) $('page-' + name).hidden = name !== at || planned;
  $('page-plan').hidden = !planned;
  const left = document.querySelector('nav [aria-current]');
  for (const a of document.querySelectorAll('nav a')) {
    if (a.pathname.split('/')[1] === at) a.setAttribute('aria-current', 'page');
    else a.removeAttribute('aria-current');
  }
  slide(spot(left), spot(document.querySelector('nav [aria-current]')));
  document.body.style.setProperty('--k', tone(currentCampaign() ?? campaign(S.queue[0])));
  const topic = at === 'settings' ? part(PARTS) : at;
  $('ask').hidden = at === 'docs';
  if (at !== 'docs') for (const id of ['docs', 'ask']) $(id).href = '/docs/' + (topic !== 'mining' ? topic : at === 'settings' ? 'modes' : S.account ? 'mining' : 'start');
  draw('notices', [held(), news(), newest, S.version, catalogAt, new Date().toDateString()], notices);
  draw('people', [people, seat, name()], accounts);
  bell();
  if ($('choice').open) draw('choice', [chosen, catalogAt, S.stars, S.never, S.mode], choice);
  draw('foot', [S.account, name(), me().picture, S.paused, S.resting, S.problem, S.next], foot);
  const drops = c => c?.drops.map(d => [d.id, d.name, d.image, d.claimed, d.need === 0, d.required, d.skip]);
  if (planned) {
    loadCatalog();
    loadPlan();
    draw('plan', [plans, catalogAt, Boolean(S.account), Boolean(S.current), S.paused, new Date().toDateString()], plan);
  } else if (at === 'mining') {
    const { campaign: id, drop, channel, by_hand } = S.current ?? {};
    draw('hero', [by_hand, S.account, S.code, S.signed_out, S.paused, S.resting, S.problem, S.idle, id, drop, channel, drops(currentCampaign()), artwork(), S.games.length > 0, S.mode], hero);
    draw('channels', [S.channels, channel], channels);
    draw('tracks', [S.mining, S.mining.map(m => [drops(campaign(m)), tone(campaign(m))]), drop], tracks);
    draw('shelf', [S.queue.map(campaign), S.games.length > 0, S.mode, Boolean(S.account)], shelf);
    $('channels').hidden = !S.account || !canMine();
  } else if (at === 'campaigns') {
    loadCatalog();
    draw('filter', [filter, catalogAt], filters);
    draw('catalog', [filter, catalogAt, $('search').value, Boolean(S.account), S.stars, S.never, S.mode], catalogRows);
  } else if (at === 'activity') {
    loadCatalog();
    const today = new Date().toDateString();
    const open = part(VIEWS);
    tabs('views', VIEWS, open);
    for (const [id] of VIEWS) $('view-' + id).hidden = id !== open;
    if (open === 'statistics') {
      loadStats();
      draw('view-statistics', [stats, chart, catalogAt, today], statistics);
    } else if (open === 'codes') draw('view-codes', [S.codes, today], codes);
    else draw('claimed', [S.activity.filter(e => e.kind === 'claimed'), catalogAt, today, turned.claimed], claimed);
    if (open === 'log') draw('events', [S.activity, today, turned.events], events);
  } else if (at === 'docs') {
    tabs('topics', DOCS, part(DOCS));
    draw('topic', part(DOCS) + location.hash, docs);
  } else {
    loadCatalog();
    draw('all-games', catalogAt, () => [...new Set((catalog ?? []).map(c => c.game))].map(game => h('option', { value: game })));
    const open = part(PARTS);
    tabs('tabs', PARTS, open);
    for (const [id] of PARTS) $('part-' + id).hidden = id !== open;
    if (open === 'accounts') draw('part-accounts', [people, S.account, S.offer, S.games, found], crewPart);
    else if (open === 'general') draw('part-general', [S.version, document.documentElement.dataset.look, accent, seat, widgetKey, encrypted, guarded, asking], generalPart);
    else if (open === 'messages') draw('part-messages', [S.notify, S.stars], messagesPart);
    else {
      draw('modes', S.mode, modes);
      draw('pause', [S.paused, Boolean(S.resting), S.rest], pauser);
      draw('streamers', S.streamers, () => wishes('streamers', t('Favorite streamers'), [t('Watched first when they are live with the right drops.'), ' ', more('modes#fine-tuning')], t('Name on Twitch')));
      $('never').hidden = byList();
      if (!byList()) draw('never', S.never, () => wishes('never', t('Never mine these games'), [t('The automatic modes leave them out.'), ' ', more('modes#fine-tuning')], t('Name of the game'), true));
      $('list').hidden = !byList();
      if (byList()) {
        if (!dragged) draw('picked', [S.games, catalogAt], picked);
        draw('add', [S.games, catalogAt, $('wanted').value], addable);
      }
    }
  }
  tick();
}

function tick() {
  if (!S) return;
  for (const e of document.querySelectorAll('[data-t]')) {
    const cut = e.dataset.t.indexOf(':');
    const text = timedText(e.dataset.t.slice(0, cut), e.dataset.t.slice(cut + 1));
    if (e.textContent !== text) e.textContent = text;
  }
  for (const e of document.querySelectorAll('[data-share]')) {
    const [id, dropId, from] = e.dataset.share.split('|');
    const drop = campaign(id)?.drops.find(d => d.id === dropId);
    if (drop) e.style.setProperty('--p', share(campaign(id), drop, Number(from)).toFixed(1) + '%');
  }
  $('who')?.classList.toggle('wait', Boolean(S.current) && waiting());
  const [c, drop] = [currentCampaign(), currentDrop()];
  water = [drop ? Math.round(share(c, drop, startOf(c, drop))) : 0, tone(c)];
  document.querySelector('.bar .brand i').style.setProperty('--lv', water[0] + '%');
  tabIcon();
}

let logo = '';
let water = null;
let wave = 0;
fetch('/icon.svg').then(answer => answer.text()).then(svg => (logo = svg)).catch(() => {});
function tabIcon() {
  if (!logo || !water) return;
  const [goal, color] = water;
  const level = document.hidden ? goal : parseFloat(getComputedStyle(document.querySelector('.bar .brand i')).getPropertyValue('--lv'));
  const surface = `<clipPath id="w"><path d="M${wave * 0.875 - 28} ${63.5 - level * 0.625}q7-7 14 0t14 0t14 0t14 0t14 0t14 0V64H-28z"/></clipPath>`;
  const address = 'data:image/svg+xml,' + encodeURIComponent(logo.replace(/<path fill="#40c8ff" (d="[^"]+")\/>/, (_, drop) =>
    `${surface}<path fill="#8e8e9a" fill-opacity=".5" ${drop}/><path clip-path="url(#w)" fill="${color === PLAIN ? '#40c8ff' : color}" ${drop}/>`));
  const tab = document.querySelector('link[rel=icon]');
  if (tab.href !== address) tab.href = address;
}
setInterval(() => {
  if (document.hidden || !water || matchMedia('(prefers-reduced-motion: reduce)').matches) return;
  wave = (wave + 1) % 32;
  tabIcon();
}, 50);

function gate({ closed, refused }) {
  $('app').hidden = true;
  $('gate').hidden = false;
  const brand = h('p', { class: 'brand', role: 'img', 'aria-label': 'Dropster' }, h('span', {}, 'Dr'), h('i'), h('span', {}, 'pster'));
  if (closed) {
    $('gate').replaceChildren(brand, h('h1', {}, closed.includes('openssl') ? t('Dropster needs a real key') : t('The saved data cannot be opened')), h('p', {}, said(closed)),
      h('p', {}, closed.includes('openssl') ? t('Put a key like that into DATA_KEY in the settings of the container, or leave DATA_KEY empty to save without encryption. Then start Dropster again. Nothing is mined until then, and nothing saved is changed or deleted.') : closed.includes('cannot be moved') ? t('Make sure the data folder can be written and that no file named config or logs is in it. Then start Dropster again. Nothing is mined until then, and nothing saved is changed or deleted.') : closed.includes('PASSWORD in the settings') ? t('Set PASSWORD in the settings of the container and start Dropster again. Nothing is mined until then, and nothing saved is changed or deleted. Keep PASSWORD set: when you take it out again, the page opens without a password until you add a new one under Settings, General.') : closed.startsWith('DATA_KEY') ? t('Correct DATA_KEY in the settings of the container and start Dropster again. If the key is lost, empty the data folder and sign in again. Nothing is mined until then, and nothing saved is changed or deleted.') : t('Make sure the data folder can be written and has free space. Put a damaged file back from a backup or delete it, what was in it is then gone. Then start Dropster again. Nothing is mined until then, and nothing saved is changed or deleted.')));
    return;
  }
  if (refused) {
    $('gate').replaceChildren(brand, h('h1', {}, t('Add a password first')),
      h('p', {}, t('Without a password this address does not open, because strangers or other websites could use it. Open Dropster inside your home network and add a password under Settings, General. After that, this address works too. Behind a reverse proxy, with no port in the address, it also opens without a password.')));
    return;
  }
  const input = h('input', { type: 'password', name: 'password', autocomplete: 'current-password', 'aria-label': t('Password'), placeholder: t('Password'), required: true });
  const bad = h('p', { class: 'bad', role: 'alert' });
  const send = async e => {
    e.preventDefault();
    try {
      const body = JSON.stringify({ password: input.value });
      const answer = await fetch('/api/open', { method: 'POST', headers: { 'content-type': 'application/json', 'x-dropster': '1' }, body });
      if (answer.ok) return start();
      bad.textContent = said(await answer.text());
      input.select();
    } catch {
      bad.textContent = said('No connection to Dropster');
    }
  };
  $('gate').replaceChildren(brand, h('h1', {}, t('Enter your password')),
    h('form', { onsubmit: send }, input, h('button', { class: 'act' }, t('Open'))), bad);
  input.focus();
}

function connected(yes) {
  lostAt = yes ? null : now();
  $('offline').hidden = yes;
}

function lookUp() {
  fetch('/api/newest').then(answer => answer.ok && answer.json()).then(found => {
    newest = found;
    render();
  }).catch(() => {});
}
setInterval(lookUp, 6 * 3600 * 1000);

async function start() {
  let hello;
  try {
    hello = await (await fetch('/api/hello')).json();
    if (!words) await speak(lang).catch(() => speak('en'));
  } catch {
    connected(false);
    retry = setTimeout(start, 3000);
    return;
  }
  if (build && build !== hello.build) return location.reload();
  build = hello.build;
  skew = hello.now - Date.now() / 1000;
  if (!hello.signed_in) return gate(hello);
  widgetKey = hello.widget;
  encrypted = hello.encrypted;
  guarded = hello.password;
  if ((asking === 'add') !== (guarded === 'none')) asking = null;
  lookUp();
  source?.close();
  source = new EventSource(`/api/state/${seat}`);
  source.addEventListener('people', e => {
    people = JSON.parse(e.data).map(({ id, person }) => ({ id, ...person }));
    render();
  });
  source.onmessage = e => {
    const first = !S;
    S = JSON.parse(e.data);
    if (S.seat !== seat) keep(S.seat);
    served = S.games;
    S.games = pending ?? served;
    connected(true);
    $('gate').hidden = true;
    $('app').hidden = false;
    render();
    if (first) jump();
  };
  source.onerror = () => {
    source.close();
    connected(false);
    retry = setTimeout(start, 3000);
  };
}

addEventListener('popstate', () => {
  if ($('choice').open) $('choice').close();
  render();
});
addEventListener('click', e => {
  const to = e.target.closest('a[href^="/"]');
  if (!to || e.button || e.ctrlKey || e.metaKey || e.shiftKey || e.altKey) return;
  e.preventDefault();
  POPS.forEach(shut);
  visit(to.pathname + to.hash);
  if (!to.checkVisibility()) document.querySelector('.app>main>section:not([hidden]) h1')?.focus({ preventScroll: true });
});
if (location.pathname === '/') {
  const old = location.hash.slice(1);
  history.replaceState(null, '', PAGES.includes(old.split('/')[0]) ? `/${old}` : '/mining');
}
let goal = null;
let rest;
function spin(e) {
  const row = e.target.closest('.scroll');
  if (!row || !e.cancelable || e.ctrlKey || e.shiftKey || Math.abs(e.deltaX) > Math.abs(e.deltaY)) return;
  const end = row.scrollWidth - row.clientWidth;
  const bottom = row.scrollHeight - row.clientHeight;
  if (end < 2) {
    if (bottom > 1 && (e.deltaY < 0 ? row.scrollTop < 1 : row.scrollTop > bottom - 1)) e.preventDefault();
    return;
  }
  e.preventDefault();
  const to = Math.min(end, Math.max(0, (goal ?? row.scrollLeft) + e.deltaY * (e.deltaMode ? 40 : 1)));
  goal = to;
  clearTimeout(rest);
  rest = setTimeout(() => (goal = null), 400);
  row.scrollTo({ left: to, behavior: matchMedia('(prefers-reduced-motion: reduce)').matches ? 'instant' : 'smooth' });
}
for (const id of ['shelf', 'channels', 'claimed']) $(id).addEventListener('wheel', spin, { passive: false });
$('notices').addEventListener('toggle', () => {
  bell();
  if (isOpen('notices') && news().length) loadCatalog();
});
$('choice').addEventListener('click', e => e.target === $('choice') && $('choice').close());
$('choice').addEventListener('close', () => drawn.delete('choice'));
$('search').addEventListener('input', render);
$('wanted').addEventListener('input', render);
(function beat() {
  tick();
  setTimeout(beat, 1020 - ((now() * 1000) % 1000));
})();
start();
