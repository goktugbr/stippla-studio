import { LANGUAGES, bytes, date, message, pick, setLanguage, t } from './i18n.js';
import { createPage } from './create.js';
import * as shelf from './shelf.js';

const { invoke } = window.__TAURI__.core;
const { listen } = window.__TAURI__.event;
const { getCurrentWindow } = window.__TAURI__.window;

const ICONS = {
  create: '<path d="M12 3.5l1.9 5.1a2 2 0 0 0 1.2 1.2l5.1 1.9-5.1 1.9a2 2 0 0 0-1.2 1.2L12 19.9l-1.9-5.1a2 2 0 0 0-1.2-1.2l-5.1-1.9 5.1-1.9a2 2 0 0 0 1.2-1.2zM19 3v4M17 5h4"/>',
  apps: '<rect x="3" y="3" width="7" height="7" rx="1.5"/><rect x="14" y="3" width="7" height="7" rx="1.5"/><rect x="3" y="14" width="7" height="7" rx="1.5"/><rect x="14" y="14" width="7" height="7" rx="1.5"/>',
  addons: '<path d="M10 4a2 2 0 0 1 4 0v2h4v4h-1.5a2 2 0 0 0 0 4H18v5h-5v-1.5a2 2 0 0 0-4 0V19H4v-5h1.5a2 2 0 0 0 0-4H4V6h6z"/>',
  shelf: '<path d="M4 3.5v17M20 3.5v17M4 11h16M4 18.5h16M8 11V6.5M11.5 11V5M16 18.5V14M12.5 18.5v-3"/>',
  updates: '<path d="M20 11a8 8 0 0 0-14.5-3.5L4 9M4 4v5h5M4 13a8 8 0 0 0 14.5 3.5L20 15M20 20v-5h-5"/>',
  downloads: '<path d="M12 4v11M7 11l5 5 5-5M4 20h16"/>',
  settings: '<path d="M12 9a3 3 0 100 6 3 3 0 000-6z M19.4 15a1.7 1.7 0 00.3 1.8l.1.1a2 2 0 11-2.8 2.8l-.1-.1a1.7 1.7 0 00-1.8-.3 1.7 1.7 0 00-1 1.5V21a2 2 0 01-4 0v-.1a1.7 1.7 0 00-1.1-1.5 1.7 1.7 0 00-1.8.3l-.1.1a2 2 0 11-2.8-2.8l.1-.1a1.7 1.7 0 00.3-1.8 1.7 1.7 0 00-1.5-1H3a2 2 0 010-4h.1a1.7 1.7 0 001.5-1.1 1.7 1.7 0 00-.3-1.8l-.1-.1a2 2 0 112.8-2.8l.1.1a1.7 1.7 0 001.8.3H9a1.7 1.7 0 001-1.5V3a2 2 0 014 0v.1a1.7 1.7 0 001 1.5 1.7 1.7 0 001.8-.3l.1-.1a2 2 0 112.8 2.8l-.1.1a1.7 1.7 0 00-.3 1.8V9a1.7 1.7 0 001.5 1H21a2 2 0 010 4h-.1a1.7 1.7 0 00-1.5 1z"/>',
  more: '<path d="M5 12h.01M12 12h.01M19 12h.01" stroke-width="3"/>',
  folder: '<path d="M3 7a2 2 0 0 1 2-2h4l2 2.5h8a2 2 0 0 1 2 2V17a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2z"/>',
  check: '<path d="M5 12.5l4.5 4.5L19 7.5"/>',
  pause: '<path d="M9 6v12M15 6v12"/>',
  play: '<path d="M8 5l11 7-11 7z"/>',
  close: '<path d="M6 6l12 12M18 6L6 18"/>',
  system: '<rect x="3" y="4" width="18" height="12" rx="2"/><path d="M9 20h6M12 16v4"/>',
  light: '<circle cx="12" cy="12" r="4"/><path d="M12 3v1.5M12 19.5V21M3 12h1.5M19.5 12H21M5.6 5.6l1.1 1.1M17.3 17.3l1.1 1.1M5.6 18.4l1.1-1.1M17.3 6.7l1.1-1.1"/>',
  dark: '<path d="M20 14.5A8.5 8.5 0 0 1 9.5 4a8.5 8.5 0 1 0 10.5 10.5z"/>',
};
const VIEWS = ['apps', 'create', 'addons', 'shelf', 'updates', 'downloads', 'settings'];
const THEMES = ['system', 'light', 'dark'];
const KINDS = ['ai', 'language'];

const $ = (selector) => document.querySelector(selector);
const main = $('#main');
let state;
let view = 'apps';
let filter = 'all';
let openMenu = null;
let checking = false;
/** İlk ekran: seçilen uygulamalar ve "Kur"a basıldı mı. */
const chosen = new Set();
/** GitHub'daki yayınlara şu anda bakılıyor mu? */
let looking = false;
let finishing = false;
let lastSnapshot = '';
setLanguage('en');

// ---- Yardımcılar ------------------------------------------------------------

const esc = (v) => String(v ?? '').replace(/[&<>"']/g, (c) => `&#${c.charCodeAt(0)};`);
const icon = (name) => `<svg viewBox="0 0 24 24" aria-hidden="true">${ICONS[name]}</svg>`;
function duration(seconds) {
  if (seconds < 60) return t('left_soon');
  const minutes = Math.round(seconds / 60);
  return minutes < 60 ? t('left_minutes', { m: minutes }) : t('left_hours', { h: Math.floor(minutes / 60), m: minutes % 60 });
}
/** "2026.51.7+2" -> "2026.51.7 (build 2)" */
const versionText = (v) => { const [version, build] = String(v ?? '').split('+'); return build ? t('build', { version, build }) : version; };

function toast(text, bad = false) {
  const el = document.createElement('div');
  el.className = `toast${bad ? ' bad' : ''}`;
  el.textContent = text;
  $('#toasts').append(el);
  setTimeout(() => el.remove(), bad ? 9000 : 4000);
}
function confirmDialog(title, text, yes) {
  const dialog = $('#confirm');
  dialog.querySelector('h2').textContent = title;
  dialog.querySelector('p').textContent = text;
  dialog.querySelector('[value=yes]').textContent = yes;
  dialog.returnValue = '';
  dialog.showModal();
  return new Promise((resolve) => dialog.addEventListener('close', () => resolve(dialog.returnValue === 'yes'), { once: true }));
}

const isActive = (job) => job.status === 'queued' || job.status === 'running';
/** Hedefin süren, duraklayan ya da son denemede başarısız olan işi. */
const jobOf = (id) => state.jobs.find((j) => j.target === id && j.status !== 'done' && j.status !== 'cancelled');
const updatesOf = () => state.apps.filter((a) => a.update);

// ---- Tema -------------------------------------------------------------------

const systemDark = matchMedia('(prefers-color-scheme: dark)');
function applyTheme() {
  const chosen = state?.settings.theme ?? 'system';
  const theme = chosen === 'system' ? (systemDark.matches ? 'dark' : 'light') : chosen;
  if (document.documentElement.dataset.theme === theme) return;
  document.documentElement.dataset.theme = theme;
  invoke('paint_window', { dark: theme === 'dark' }).catch(() => {});
}
systemDark.addEventListener('change', applyTheme);

const segment = (kind, body) => `<div class="segment" role="group" aria-label="${t(kind)}">${body}</div>`;
const themeSegment = (labels) => segment('theme', THEMES.map((id) => {
  const label = t(`theme_${id}`);
  return `<button data-do="theme" data-id="${id}" aria-pressed="${state.settings.theme === id}" ${labels ? '' : `title="${label}"`}>${icon(id)}<span ${labels ? '' : 'class="sr"'}>${label}</span></button>`;
}).join(''));
const languageSegment = () => segment('language', LANGUAGES.map((id) =>
  `<button data-do="language" data-id="${id}" lang="${id}" aria-pressed="${state.settings.language === id}">${t(`language_${id}`)}</button>`).join(''));

/** Rust'tan gelen { name, error } kaydı */
const named = ({ name, error }) => `${name}: ${message(error)}`;

// ---- Parçalar ---------------------------------------------------------------

function jobText(job) {
  if (job.status === 'running' && job.total && job.step.includes('"step_downloading"')) return `${message(job.step)} · ${bytes(job.done)} / ${bytes(job.total)}`;
  if (job.status === 'paused') return `${t('paused')} · ${bytes(job.done)} / ${bytes(job.total)}`;
  if (!job.download || job.status === 'queued') return message(job.step);
  const parts = [`${bytes(job.done)} / ${bytes(job.total)}`];
  if (job.speed) parts.push(t('per_second', { speed: job.speed }), duration((job.total - job.done) / job.speed));
  return parts.join(' · ');
}
function progress(job) {
  const share = job.total ? (100 * job.done) / job.total : 0;
  const busy = job.status === 'running' && !job.total;
  return `<div data-job="${job.id}">
    <div class="progress${busy ? ' busy' : ''}" role="progressbar" aria-label="${esc(pick(job.title))}" aria-valuenow="${Math.round(share)}"><i style="width:${share}%"></i></div>
    <div class="job-text" title="${esc(message(job.step))}">${esc(jobText(job))}</div></div>`;
}
function jobButtons(job) {
  const button = (command, name, label) => `<button class="btn icon" data-do="job" data-id="${job.id}" data-command="${command}" title="${label}" aria-label="${label}: ${esc(pick(job.title))}">${icon(name)}</button>`;
  let html = '';
  if (job.download && isActive(job)) html += button('pause', 'pause', t('pause'));
  if (job.download && (job.status === 'paused' || job.status === 'failed')) html += button('resume', 'play', t('resume'));
  if ((isActive(job) && job.can_cancel) || job.status === 'paused') html += button('cancel', 'close', t('cancel'));
  return html;
}
const act = (kind, id, label, cls = '') => `<button class="btn ${cls}" data-do="${kind}" data-id="${esc(id)}">${label}</button>`;
function menu(id, items) {
  const list = items.filter(Boolean);
  if (!list.length) return '';
  const open = openMenu === id;
  return `<button class="btn icon" data-do="menu" data-id="${esc(id)}" aria-haspopup="menu" aria-expanded="${open}" aria-label="${t('more')}">${icon('more')}</button>
    ${open ? `<div class="menu" role="menu">${list.map(([kind, label, cls = '', extra = '']) => `<button role="menuitem" class="${cls}" data-do="${kind}" data-id="${esc(id)}" ${extra}>${label}</button>`).join('')}</div>` : ''}`;
}

/** İndirilemeyen uygulamanın durumu: henüz yok, bağlantı yok... */
const onlineText = (state) => t(looking || state === 'looking' ? 'checking' : `online_${state}`);

function appRow(app) {
  const job = jobOf(app.id);
  const busy = job && isActive(job);
  const soon = app.status === 'soon';
  let meta = '';
  let button = '';
  const note = pick(app.status === 'installed' ? app.first_start : app.status === 'missing' ? app.note : '');
  if (app.status === 'installed') {
    meta = `${app.running ? `<span class="dot"></span>${t('running')} · ` : ''}${esc(versionText(app.version))}`;
    button = (app.update ? act('update', app.id, t('update')) : '') + act('launch', app.id, t('open'), 'primary');
  } else if (app.status === 'missing') {
    meta = app.size ? bytes(app.size) : '';
    button = act('install', app.id, t('install'), 'primary');
  } else if (app.status === 'unavailable') {
    meta = app.online ? onlineText(app.online) : t('no_installer');
    if (app.online && app.online !== 'missing') button = `<button class="btn" data-do="check" data-id="${esc(app.id)}" ${looking || checking ? 'disabled' : ''}>${t(app.online === 'unchecked' ? 'check' : 'try_again')}</button>`;
  }
  const items = app.status === 'installed'
    ? [['folder', t('open_folder')], app.website && ['url', t('source_project'), '', `data-url="${esc(app.website)}"`], ['repair', t('repair')], ['remove', t('remove'), 'bad']]
    : [app.website && ['url', t('source_project'), '', `data-url="${esc(app.website)}"`]];
  return `<div class="row${soon ? ' soon' : ''}"><img src="tiles/${esc(app.tile || 'st')}.png" alt="" width="68" height="68">
    <div class="body"><h3>${esc(pick(app.name))}</h3><p>${esc(pick(app.tagline))}</p>
      ${meta ? `<p class="meta">${meta}</p>` : ''}
      ${app.online === 'refused' && app.online_error ? `<p class="error">${esc(message(app.online_error))}</p>` : ''}
      ${note && !busy ? `<p>${esc(note)}</p>` : ''}
      ${job?.status === 'failed' ? `<p class="error">${esc(message(job.error))}</p>` : ''}
      ${busy ? progress(job) : ''}</div>
    <div class="side">${busy ? jobButtons(job) : button + (soon ? '' : menu(app.id, items))}</div></div>`;
}

function addonRow(addon) {
  const job = jobOf(addon.id);
  const pending = job && job.status !== 'failed';
  const user = addon.apps.includes(filter) ? filter : addon.apps[0];
  const owner = state.apps.find((a) => a.id === user);
  let side;
  if (pending) side = jobButtons(job);
  else if (addon.status === 'installed') side = `<span class="state">${icon('check')}${t('installed')}</span>`;
  else side = act('install', addon.id, t(addon.status === 'partial' ? 'download_missing' : 'download'), 'primary');
  const items = [addon.website && ['url', t('source_page'), '', `data-url="${esc(addon.website)}"`], addon.removable && ['remove', t('remove'), 'bad']];
  const size = addon.status === 'partial' ? t('missing_size', { size: addon.size - addon.have }) : bytes(addon.size);
  return `<div class="row"><img src="tiles/${esc(owner?.tile || 'st')}.png" alt="${esc(pick(owner?.name))}" width="36" height="36">
    <div class="body"><h3>${esc(pick(addon.name))}</h3><p>${esc(pick(addon.description))}</p>
      <p>${t(KINDS.includes(addon.kind) ? `kind_${addon.kind}` : 'kind_other')} · ${size} · ${esc(pick(addon.license))}</p>
      ${addon.note ? `<p class="error">${esc(message(addon.note))}</p>` : ''}
      ${job?.status === 'failed' ? `<p class="error">${esc(message(job.error))}</p>` : ''}
      ${pending ? progress(job) : ''}</div>
    <div class="side">${side}${pending ? '' : menu(addon.id, items)}</div></div>`;
}

const head = (title, text, right = '') => `<div class="head"><div><h1>${title}</h1><p class="muted">${text}</p></div>${right}</div>`;
const checkButton = () => `<button class="btn" data-do="check" ${checking ? 'disabled' : ''}>${icon('updates')}${t(checking ? 'checking' : 'check')}</button>`;

// ---- Sayfalar ---------------------------------------------------------------

const PAGES = {
  apps() {
    const group = (title, list) => (list.length ? `<section><h2>${title}</h2><div class="list apps">${list.map(appRow).join('')}</div></section>` : '');
    const by = (...statuses) => state.apps.filter((a) => statuses.includes(a.status));
    const count = updatesOf().length + (state.own_update ? 1 : 0);
    return head(t('apps'), t('apps_intro'))
      + (count ? `<div class="notice">${icon('updates')}<span>${t('updates_ready', { n: count })}</span><button class="btn" data-do="view" data-id="updates">${t('show')}</button></div>` : '')
      + group(t('group_installed'), by('installed')) + group(t('group_available'), by('missing', 'unavailable')) + group(t('group_soon'), by('soon'));
  },
  addons() {
    const addons = state.addons.filter((a) => a.listed);
    const apps = state.apps.filter((a) => addons.some((x) => x.apps.includes(a.id)));
    const chip = (id, label) => `<button class="chip" data-do="filter" data-id="${id}" aria-pressed="${filter === id}">${esc(label)}</button>`;
    const list = addons.filter((a) => filter === 'all' || a.apps.includes(filter));
    const engine = state.engine;
    const engineText = engine.running === null ? 'checking' : engine.running ? 'engine_on' : engine.startable || engine.dir ? 'engine_off' : 'folder_comfy_none';
    const showEngine = list.some((a) => a.kind === 'ai');
    return head(t('addons'), t('addons_intro'))
      + `<div class="filters">${chip('all', t('filter_all'))}${apps.map((a) => chip(a.id, pick(a.name))).join('')}</div>`
      + (showEngine ? `<section class="list"><div class="row"><div class="body"><h3><span class="dot${engine.running ? '' : ' off'}"></span>${t('engine')}</h3>
          <p>${t(engineText)}</p>
          ${engine.models_linked ? '' : `<p class="error">${t('engine_unlinked')}</p>`}</div>
          <div class="side">${engine.running === false && engine.startable ? act('engine', '', t('start')) : ''}</div></div></section>` : '')
      + `<section class="list">${list.map(addonRow).join('')}</section>`;
  },
  updates() {
    const updates = updatesOf();
    const own = jobOf('studio');
    const rows = updates.map((app) => {
      const job = jobOf(app.id);
      const busy = job && isActive(job);
      const changes = app.components.filter((c) => c.update).map((c) => `${pick(c.update_text) || pick(c.name)}: ${c.version} → ${c.latest}`);
      if (!changes.length) changes.push(`${versionText(app.version)} → ${versionText(app.latest)}`);
      return `<div class="row"><img src="tiles/${esc(app.tile)}.png" alt="" width="36" height="36"><div class="body"><h3>${esc(pick(app.name))}</h3><p>${esc(changes.join(' · '))}</p>
        ${job?.status === 'failed' ? `<p class="error">${esc(message(job.error))}</p>` : ''}${busy ? progress(job) : ''}</div>
        <div class="side">${busy ? jobButtons(job) : act('update', app.id, t('update'), 'primary')}</div></div>`;
    });
    if (state.own_update) {
      rows.unshift(`<div class="row"><img src="tiles/st.png" alt="" width="36" height="36"><div class="body"><h3>Stippla Studio</h3><p>${esc(state.version)} → ${esc(state.own_update)} · ${t('restarts')}</p>
        ${own?.status === 'failed' ? `<p class="error">${esc(message(own.error))}</p>` : ''}</div>
        <div class="side">${act('update', 'studio', t('update'), 'primary')}</div></div>`);
    }
    return head(t('updates'), state.last_check ? t('last_check', { time: state.last_check }) : t('never_checked'), checkButton())
      + (rows.length || state.last_check ? `<section class="list">${rows.join('') || `<div class="empty">${t('up_to_date')}</div>`}</section>` : '')
      + (updates.length > 1 ? act('update-all', '', t('update_all'), 'primary') : '');
  },
  downloads() {
    const open = state.jobs.filter((j) => isActive(j) || j.status === 'paused');
    const past = state.jobs.filter((j) => !open.includes(j));
    return head(t('downloads'), t('downloads_intro'), past.length ? act('clear', '', t('clear_history')) : '')
      + (open.length ? `<section class="list">${open.map((j) => `<div class="row"><div class="body"><h3>${esc(pick(j.title))}</h3>${j.download ? `<p>${esc(message(j.step))}</p>` : ''}${progress(j)}</div><div class="side">${jobButtons(j)}</div></div>`).join('')}</section>` : '')
      + (past.length ? `<section><h2>${t('history')}</h2><div class="list">${past.map((j) => `<div class="row"><div class="body"><h3>${esc(pick(j.title))}</h3><p>${t(`action_${j.action}`)} · ${date(j.time)}</p>${j.error ? `<p class="error">${esc(message(j.error))}</p>` : ''}</div>
          <div class="side"><span class="state ${j.status === 'done' ? '' : 'muted'}">${t(`result_${j.status}`)}</span>${jobButtons(j)}</div></div>`).join('')}</div></section>` : '')
      + (state.jobs.length ? '' : `<section class="list"><div class="empty">${t('no_downloads')}</div></section>`);
  },
  settings() {
    const s = state.settings;
    const values = { ...s, start_with_windows: state.start_with_windows };
    const toggle = (key) => `<label class="row"><div class="body"><h3>${t(key)}</h3><p>${t(`${key}_text`)}</p></div><input class="switch" type="checkbox" data-setting="${key}" ${values[key] ? 'checked' : ''}></label>`;
    const free = state.models_disk ? ` · ${t('free', { size: state.models_disk.free })}` : '';
    return head(t('settings'), `Stippla Studio ${esc(state.version)}`)
      + `<section><h2>${t('appearance')}</h2><div class="list">
          <div class="row"><div class="body"><h3>${t('theme')}</h3><p>${t('shared_setting')}</p></div><div class="side">${themeSegment(true)}</div></div>
          <div class="row"><div class="body"><h3>${t('language')}</h3><p>${t('shared_setting')}</p></div><div class="side">${languageSegment()}</div></div>
        </div></section>
        <section><h2>${t('folders')}</h2><div class="list">
          <div class="row"><div class="body"><h3>${t('folder_root')}</h3><p class="path">${esc(state.root)}</p></div><div class="side">${act('folder', 'root', t('open'))}</div></div>
          <div class="row"><div class="body"><h3>${t('folder_models')}</h3><p class="path">${esc(s.models_dir)}${free}</p></div><div class="side">${act('folder', 'models', t('open'))}${act('models', '', t('change'))}</div></div>
          <div class="row"><div class="body"><h3>${t('folder_comfy')}</h3>${state.engine.dir ? `<p class="path">${esc(state.engine.dir)}</p>` : `<p>${t('folder_comfy_none')}</p>`}</div><div class="side">${act('comfy', '', t(state.engine.dir ? 'change' : 'choose'))}</div></div>
          ${state.packages.used ? `<div class="row"><div class="body"><h3>${t('packages')}</h3>${state.packages.dir ? `<p class="path">${esc(state.packages.dir)}</p><p>${t('packages_text')}</p>` : `<p>${t('packages_none')}</p>`}
            ${state.packages.error ? `<p class="error">${esc(message(state.packages.error))}</p>` : ''}</div><div class="side">${act('packages', '', t(state.packages.dir ? 'change' : 'choose'))}</div></div>` : ''}
        </div></section>
        <section><h2>${t('behaviour')}</h2><div class="list">
          ${toggle('check_on_start')}
        </div></section>
        <section><h2>${t('background')}</h2><div class="list">
          ${toggle('keep_running')}
          ${toggle('start_with_windows')}
        </div></section>
        <section><h2>${t('about')}</h2><div class="list"><div class="row"><div class="body"><p>${t('about_text')}</p></div></div></div></section>
        <section><h2>${t('licences')}</h2><div class="list">${LICENCES.map((id) => `<div class="row"><div class="body"><h3>${t(`licence_${id}`)}</h3></div><div class="side">${act('licence', id, t('licence_text'))}</div></div>`).join('')}${[{ name: 'Stippla Studio', credits: state.credits }, ...state.apps].flatMap((a) => a.credits.map((c) => `<div class="row"><div class="body"><h3>${esc(c.name)}</h3><p>${esc(t('used_in', { name: a.name }))} · ${esc(c.license)}</p></div>
          <div class="side"><button class="btn" data-do="url" data-url="${esc(c.website)}" title="${esc(c.website)}" aria-label="${t('source_page')}: ${esc(c.name)}">${t('source_page')}</button></div></div>`)).join('')}</div></section>
        ${state.warnings.length ? `<section><h2>${t('catalog_warnings')}</h2><div class="list">${state.warnings.map((w) => `<div class="row"><p class="error">${esc(named(w))}</p></div>`).join('')}</div></section>` : ''}`;
  },
};

/** Programın içindeki lisans metinleri: ui/licences/<ad>.txt */
const LICENCES = ['studio', 'libraries', 'icons', 'logo_font'];

/** İlk açılış: uygulamalar, klasör ve tek düğme. Kök klasör belli olana dek tek sayfa budur. */
function setupPage() {
  const { apps, folder, free, packages, packages_error: error } = state.setup;
  const open = apps.filter((a) => !a.installed && a.size);
  const picked = open.filter((a) => chosen.has(a.id));
  const row = (app) => {
    const can = open.includes(app);
    const note = app.installed ? `<span class="state">${icon('check')}${t('installed')}</span>`
      : can ? `<span class="muted">${bytes(app.size)}</span><input class="tick" type="checkbox" data-pick="${esc(app.id)}" ${chosen.has(app.id) ? 'checked' : ''} ${finishing ? 'disabled' : ''}>`
        : app.online ? `<span class="muted">${onlineText(app.online)}</span>` : packages ? `<span class="muted">${t('not_in_packages')}</span>` : '';
    return `<label class="row${can || app.installed ? '' : ' soon'}"><img src="tiles/${esc(app.tile || 'st')}.png" alt="" width="48" height="48">
      <div class="body"><h3>${esc(pick(app.name))}</h3><p>${esc(pick(app.tagline))}</p>${can && pick(app.note) ? `<p>${esc(pick(app.note))}</p>` : ''}</div><div class="side">${note}</div></label>`;
  };
  const retry = !looking && apps.some((a) => ['offline', 'refused', 'unchecked'].includes(a.online));
  const size = picked.reduce((sum, a) => sum + a.size, 0);
  const all = open.length && picked.length === open.length;
  const folders = `<section class="list">
      <div class="row">${icon('folder')}<div class="body"><h3>${t('setup_folder')}</h3><p class="path">${esc(folder)}${free === null ? '' : ` · ${t('free', { size: free })}`}</p></div>
        <div class="side"><button class="btn" data-do="root" data-id="" ${finishing ? 'disabled' : ''}>${t('change')}</button></div></div>
      <div class="row">${icon('downloads')}<div class="body"><h3>${t('packages')}</h3>${packages ? `<p class="path">${esc(packages)}</p>` : `<p>${t('packages_none')}</p>`}${error ? `<p class="error">${esc(message(error))}</p>` : ''}</div>
        <div class="side"><button class="btn" data-do="packages" data-id="" ${finishing ? 'disabled' : ''}>${t(packages ? 'change' : 'choose')}</button></div></div>
    </section>`;
  // Yalnızca uygulama listesi kayar; klasörler ve düğme hep görünür.
  return `<div class="setup">${head(t('setup_title'), t('setup_intro'), `<div class="side">${languageSegment()}${themeSegment(false)}</div>`)}
    <section class="list setup-apps">${apps.map(row).join('')}</section>
    ${folders}
    <div class="setup-end"><div>${open.length > 1 ? `<button class="link" data-do="pick-all" data-id="" ${finishing ? 'disabled' : ''}>${t(all ? 'select_none' : 'select_all')}</button>` : ''}
      ${retry ? `<button class="link" data-do="retry" data-id="" ${finishing ? 'disabled' : ''}>${t('try_again')}</button>` : ''}</div>
      <button class="btn primary large" data-do="finish" data-id="" ${finishing ? 'disabled' : ''}>${picked.length ? t('setup_install', { n: picked.length, size }) : t('setup_continue')}</button></div></div>`;
}

// ---- Çizim ------------------------------------------------------------------

function render() {
  applyTheme();
  if (document.documentElement.lang !== state.settings.language) setLanguage(state.settings.language);
  // Yeniden çizimde klavye odağı kaybolmasın.
  const active = document.activeElement?.closest?.('[data-do]');
  const area = active?.closest('#nav, #theme, #main');
  const key = active && `[data-do="${active.dataset.do}"][data-id="${CSS.escape(active.dataset.id ?? '')}"]`;
  document.body.classList.toggle('first', !!state.setup);
  if (state.setup) {
    const scrolled = main.querySelector('.setup-apps')?.scrollTop ?? 0;
    main.innerHTML = setupPage();
    main.querySelector('.setup-apps').scrollTop = scrolled;
    if (key) document.querySelector(key)?.focus({ preventScroll: true });
    return;
  }
  const counts = { updates: updatesOf().length + (state.own_update ? 1 : 0), downloads: state.jobs.filter(isActive).length };
  $('#nav').innerHTML = VIEWS.map((id) => `<button class="nav" data-do="view" data-id="${id}" ${view === id ? 'aria-current="page"' : ''}>${icon(id)}${t(id)}${counts[id] ? `<span class="count">${counts[id]}</span>` : ''}</button>`).join('');
  $('#theme').innerHTML = themeSegment(false);
  $('#disk').textContent = state.disk ? t('disk_free', { size: state.disk.free }) : '';
  $('#version').textContent = t('version', { version: state.version });
  if (view !== 'create') create.hide();
  // Shelf kendi içini kendi yeniler; düzenli tazeleme aramayı ve kaydırmayı bozmasın.
  if (view === 'shelf') {
    const wanted = `shelf-${state.settings.language}`;
    if (main.dataset.page !== wanted) shelf.mount(main, { toast, confirm: confirmDialog, guarded });
    main.dataset.page = wanted;
    return;
  }
  main.dataset.page = view;
  if (view === 'create') create.show(main);
  else main.innerHTML = PAGES[view]();
  if (key) area?.querySelector(key)?.focus({ preventScroll: true });
}
const create = createPage({
  invoke, esc, icon, toast, confirmDialog,
  guarded: (work) => guarded(work),
  dialog: window.__TAURI__.dialog,
  app: {
    installed: (id) => state.apps.some((a) => a.id === id && a.status === 'installed'),
    engine: () => state.engine.running,
    limit: (id) => state.engine.limits[id],
    addon: (id) => state.addons.find((a) => a.id === id),
    job: (id) => { const job = jobOf(id); return job?.status === 'failed' ? null : job; },
    install: (id) => HANDLERS.install(id),
    launch: (id) => HANDLERS.launch(id),
    view: (id) => HANDLERS.view(id),
    top: () => { main.scrollTop = 0; },
  },
});
async function refresh() {
  const next = await invoke('snapshot');
  const text = JSON.stringify(next);
  if (text === lastSnapshot) return;
  lastSnapshot = text;
  // İlk ekranda tema ve dil henüz diske yazılmaz; seçim burada durur.
  state = next.setup ? { ...next, settings: state?.settings ?? { theme: 'system', language: 'en' }, jobs: [], apps: [] } : next;
  render();
}
/** Liste göründü: yayınlara bakma zamanı geldiyse Rust tarafı bakar (günde en çok bir kez). */
async function pageShown(again = false) {
  if (looking || !state || document.hidden || !(state.setup || view === 'apps' || view === 'updates')) return;
  looking = true;
  // Yanıt hemen dönerse sayfa boşuna yeniden çizilmesin.
  const slow = setTimeout(render, 150);
  try {
    await invoke('page_shown', { again });
  } finally {
    clearTimeout(slow);
    looking = false;
    lastSnapshot = '';
    await refresh();
  }
}
/** Yalnızca ilerleme çubuklarını tazeler; durum değiştiyse sayfayı yeniden çizer. */
function onJob({ payload: job }) {
  if (!state) return;
  const index = state.jobs.findIndex((j) => j.id === job.id);
  const old = state.jobs[index];
  if (!old || old.status !== job.status || old.can_cancel !== job.can_cancel) {
    refresh();
    return;
  }
  state.jobs[index] = job;
  lastSnapshot = '';
  for (const el of document.querySelectorAll(`[data-job="${job.id}"]`)) el.outerHTML = progress(job);
}

// ---- Olaylar ----------------------------------------------------------------

const find = (id) => state.apps.find((a) => a.id === id) ?? state.addons.find((a) => a.id === id);
const start = (target, action) => invoke('start_job', { target, action });

const HANDLERS = {
  view(id) { if (id === 'create' && view === id) create.leave(); view = id; main.scrollTop = 0; render(); pageShown(); },
  filter(id) { filter = id; render(); },
  theme: (id) => saveSettings({ theme: id }),
  language: (id) => saveSettings({ language: id }),
  launch: async (id) => { await invoke('launch', { id }); toast(t('opening', { name: find(id).name })); setTimeout(refresh, 2500); },
  install: (id) => start(id, 'install'),
  update: (id) => start(id, 'update'),
  repair: (id) => start(id, 'repair'),
  'update-all': async () => { for (const app of updatesOf()) if (!isActive(jobOf(app.id) ?? {})) await start(app.id, 'update'); },
  async remove(id) {
    const item = find(id);
    if (item.from_source) return toast(t('e_from_source', { name: item.name }), true);
    const text = item.kind
      ? t('remove_addon_text', { size: item.have })
      : pick(item.remove_text) || t('remove_app_text');
    if (await confirmDialog(t('remove_title', { name: item.name }), text, t('remove'))) await start(id, 'remove');
  },
  retry: () => pageShown(true),
  async licence(id) {
    const reader = $('#reader');
    const text = await (await fetch(`licences/${id.replace('_', '-')}.txt`)).text();
    reader.querySelector('h2').textContent = t(`licence_${id}`);
    reader.querySelector('pre').textContent = text;
    reader.showModal();
    reader.querySelector('pre').scrollTop = 0;
  },
  folder: (id) => invoke('open_folder', { id }),
  url: (_, data) => invoke('open_url', { url: data.url }),
  engine: async () => {
    await invoke('start_engine');
    toast(t('engine_starting'));
  },
  job: (id, data) => invoke('job_command', { id: Number(id), command: data.command }),
  clear: () => invoke('clear_history'),
  async check() {
    checking = true;
    render();
    try {
      const errors = await invoke('check_updates');
      if (errors.length) toast(t('check_failed', { list: errors.map(named).join('; ') }), true);
      else if (view !== 'updates') toast(t(updatesOf().length ? 'update_found' : 'up_to_date'));
    } finally {
      checking = false;
      render();
    }
  },
  async models() {
    const dir = await pickFolder(state.settings.models_dir);
    if (dir) await saveSettings({ models_dir: dir });
  },
  async comfy() {
    const dir = await pickFolder(state.engine.dir);
    if (dir) await saveSettings({ comfy_dir: dir });
  },
  async root() {
    const dir = await pickFolder();
    if (!dir) return;
    await invoke('choose_root', { dir });
    await refresh();
  },
  async packages() {
    const dir = await pickFolder((state.setup ?? { packages: state.packages.dir }).packages);
    if (!dir) return;
    await invoke('choose_packages', { dir });
    await refresh();
  },
  'pick-all': () => {
    const open = state.setup.apps.filter((a) => !a.installed && a.size);
    const all = open.every((a) => chosen.has(a.id));
    chosen.clear();
    if (!all) open.forEach((a) => chosen.add(a.id));
    render();
  },
  async finish() {
    if (finishing) return;
    finishing = true;
    render();
    const { theme, language } = state.settings;
    try {
      await invoke('finish_setup', { apps: state.setup.apps.filter((a) => !a.installed && a.size && chosen.has(a.id)).map((a) => a.id), theme, language });
    } finally {
      finishing = false;
      lastSnapshot = '';
      await refresh();
    }
  },
};
const saveSettings = (change) => {
  const settings = { ...state.settings, ...change };
  if (!state.setup) return invoke('save_settings', { settings });
  state.settings = settings;
  return render();
};
const pickFolder = (defaultPath) => window.__TAURI__.dialog.open({ directory: true, ...(defaultPath && { defaultPath }) });
async function guarded(work) {
  try {
    await work();
  } catch (e) {
    toast(message(String(e)), true);
  }
}

document.addEventListener('click', (event) => {
  const button = event.target.closest('[data-do]');
  const { do: kind, id } = button?.dataset ?? {};
  const previous = openMenu;
  openMenu = kind === 'menu' && previous !== id ? id : null;
  if (previous !== openMenu) {
    render();
    document.querySelector('.menu button')?.focus();
  }
  if (button && kind !== 'menu') guarded(() => HANDLERS[kind](id, button.dataset));
});
document.addEventListener('keydown', (event) => {
  if (event.key === 'Escape' && openMenu) {
    openMenu = null;
    render();
  }
});
document.addEventListener('change', (event) => {
  const { setting: key, pick: app } = event.target.dataset;
  const on = event.target.checked;
  if (app) {
    chosen[on ? 'add' : 'delete'](app);
    render();
    document.querySelector(`[data-pick="${CSS.escape(app)}"]`)?.focus({ preventScroll: true });
  }
  if (key === 'start_with_windows') {
    guarded(() => invoke('set_autostart', { on })).then(() => { lastSnapshot = ''; return guarded(refresh); });
  } else if (key) guarded(() => saveSettings({ [key]: on }));
});
for (const button of document.querySelectorAll('[data-window]')) {
  button.addEventListener('click', () => guarded(() => getCurrentWindow()[button.dataset.window]()));
}
document.addEventListener('contextmenu', (event) => { if (!event.target.matches('input[type=text], input[type=search]')) event.preventDefault(); });

await listen('job', onJob);
await listen('create', ({ payload }) => create.onItem(payload));
await listen('tauri://drag-enter', () => create.drag(true));
await listen('tauri://drag-leave', () => create.drag(false));
await listen('tauri://drag-drop', ({ payload }) => { create.drag(false); create.drop(payload.paths); });
await listen('shelf', shelf.onProgress);
await listen('changed', () => guarded(refresh));
await listen('notice', ({ payload }) => toast(message(payload), true));
// Bildirim alanı menüsünden
await listen('check', () => { if (!state || state.setup) return; HANDLERS.view('updates'); if (!checking) guarded(HANDLERS.check); });
await listen('quit', async () => {
  if (!$('#confirm').open && await confirmDialog(t('quit_title'), t('quit_text'), t('tray_quit'))) invoke('quit');
});
await guarded(refresh);
// Sayfa buraya kadar gizlidir: ilk çizim doğru tema ve dille yapılsın, pencere ondan sonra görünsün.
document.body.hidden = false;
await Promise.race([
  new Promise((done) => { new PerformanceObserver((list) => { if (list.getEntriesByName('first-contentful-paint').length) requestAnimationFrame(() => requestAnimationFrame(done)); }).observe({ type: 'paint', buffered: true }); }),
  new Promise((done) => { setTimeout(done, 1500); }),
]);
invoke('ready');
guarded(pageShown);
let timer;
let looks;
/** Düzenli tazeleme yalnızca pencere görünürken çalışır. */
function watch() {
  clearInterval(timer);
  clearInterval(looks);
  if (document.hidden) return;
  // Bakma zamanı gelmediyse hiçbir şey sormaz.
  looks = setInterval(() => guarded(pageShown), 5 * 60 * 1000);
  timer = setInterval(() => { if (!openMenu) guarded(refresh); }, 5000);
}
document.addEventListener('visibilitychange', () => {
  watch();
  if (!document.hidden) {
    guarded(refresh);
    guarded(pageShown);
    create.wake();
  }
});
watch();
