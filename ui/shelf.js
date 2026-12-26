// Shelf sayfası: fontlar, dokular, HDRI'lar, 3D modeller. Kendi durumunu tutar; app.js yalnızca açıp kapatır.
import { bytes, message, t } from './i18n.js';

const { invoke } = window.__TAURI__.core;
const TABS = ['fonts', 'textures', 'hdris', 'models'];
const KINDS = ['sans', 'serif', 'display', 'hand', 'mono'];
const WEIGHTS = { 100: 'Thin', 200: 'ExtraLight', 300: 'Light', 400: 'Regular', 500: 'Medium', 600: 'SemiBold', 700: 'Bold', 800: 'ExtraBold', 900: 'Black' };
const PAGE = 48;
/** Aynı anda inen önizleme sayısı ve bellekte tutulan font sayısı. */
const PARALLEL = 5;
const KEEP = 140;
/** Ücretsiz olmayan yaygın fontlar yazılınca önerilenler. */
const SIMILAR = {
  helvetica: ['arimo', 'inter', 'roboto'], 'nimbus sans': ['arimo', 'inter'], arial: ['arimo', 'inter'], univers: ['inter', 'arimo', 'roboto'],
  futura: ['jost', 'league-spartan', 'outfit'], avenir: ['nunito-sans', 'montserrat', 'figtree'], gotham: ['montserrat', 'figtree'],
  'proxima nova': ['montserrat', 'figtree'], 'century gothic': ['questrial', 'didact-gothic', 'jost'], 'gill sans': ['cabin', 'lato'],
  myriad: ['pt-sans', 'open-sans', 'source-sans-3'], frutiger: ['hind', 'open-sans', 'istok-web'], din: ['barlow'], 'din next': ['barlow'],
  'segoe ui': ['open-sans', 'noto-sans'], 'san francisco': ['inter'], 'sf pro': ['inter'], calibri: ['carlito', 'lato'], cambria: ['caladea'],
  minion: ['crimson-pro', 'source-serif-4', 'eb-garamond'], 'times new roman': ['tinos', 'libertinus-serif'], georgia: ['gelasio', 'merriweather'],
  'courier new': ['cousine', 'courier-prime'], sabon: ['eb-garamond', 'cormorant-garamond'], didot: ['gfs-didot', 'bodoni-moda', 'playfair-display'],
  trajan: ['cinzel', 'marcellus'], rockwell: ['rokkitt', 'roboto-slab'], palatino: ['libertinus-serif', 'lora'], 'trade gothic': ['oswald', 'archivo-narrow', 'league-gothic'],
  'akzidenz grotesk': ['inter', 'schibsted-grotesk', 'arimo'], circular: ['outfit', 'dm-sans', 'plus-jakarta-sans'], 'franklin gothic': ['libre-franklin', 'public-sans'],
};
const ICONS = {
  heart: '<path d="M12 20s-7.5-4.6-7.5-10A4.3 4.3 0 0 1 12 7.2 4.3 4.3 0 0 1 19.5 10c0 5.4-7.5 10-7.5 10z"/>',
  search: '<circle cx="11" cy="11" r="6.5"/><path d="M16 16l4.5 4.5"/>',
  back: '<path d="M14.5 5.5L8 12l6.5 6.5"/>',
  check: '<path d="M5 12.5l4.5 4.5L19 7.5"/>',
  close: '<path d="M6 6l12 12M18 6L6 18"/>',
};
const icon = (name) => `<svg viewBox="0 0 24 24" aria-hidden="true">${ICONS[name]}</svg>`;
const esc = (v) => String(v ?? '').replace(/[&<>"']/g, (c) => `&#${c.charCodeAt(0)};`);
const plain = (v) => String(v ?? '').toLocaleLowerCase('en').normalize('NFD').replace(/[\u0300-\u036f]/g, '').replace(/\u0131/g, 'i').replace(/[_-]+/g, ' ').trim();
const title = (v) => v.charAt(0).toUpperCase() + v.slice(1);

/** `key` süren işin ilerlemesi: { done, total } */
const jobs = new Map();
const lists = {};
const filters = Object.fromEntries(TABS.map((k) => [k, { query: '', show: 'all', group: '' }]));
let turkish = false;
let sample = '';
let size = 34;
let tab = 'fonts';
let open = null;
let choice = null;
let shown = [];
let drawn = 0;
let root;
let ui;
let scroll = 0;

const keyOf = (item) => `${item.tab}/${item.id}`;
const listOf = (kind) => lists[kind]?.items ?? [];
const itemOf = (key) => listOf(key.split('/')[0]).find((x) => keyOf(x) === key);
const $ = (selector) => root.querySelector(selector);

// ---- Önizlemeler ------------------------------------------------------------

const waiting = [];
let running = 0;
/** Son istenen önce iner: hızlı kaydırınca ekrandakiler beklemez. */
function queue(work) {
  waiting.push(work);
  pump();
}
function pump() {
  while (running < PARALLEL && waiting.length) {
    running += 1;
    waiting.pop()().catch(() => {}).finally(() => { running -= 1; pump(); });
  }
}

const faces = new Map();
const faceName = (id, index) => `shelf-${id}-${index}`;
/** Fontu sayfaya yükler ve `el` içinde gösterir. */
function showFont(el) {
  const { font, style } = el.dataset;
  const name = faceName(font, style);
  const known = faces.get(name);
  if (known) {
    faces.delete(name);
    faces.set(name, known);
    known.then(() => { el.style.fontFamily = `"${name}"`; el.classList.add('ready'); }, () => el.classList.add('failed'));
    return;
  }
  const loading = new Promise((done, fail) => {
    queue(async () => {
      // Kaydırılıp geçilen satır için indirme başlatılmaz.
      if (!el.isConnected || !el.dataset.near) { faces.delete(name); fail(new Error('skipped')); return; }
      try {
        const data = await invoke('shelf_font_file', { id: font, index: Number(style) });
        const face = new FontFace(name, data);
        await face.load();
        document.fonts.add(face);
        done(face);
      } catch (e) {
        faces.delete(name);
        fail(e);
      }
    });
  });
  faces.set(name, loading);
  loading.then(() => { el.style.fontFamily = `"${name}"`; el.classList.add('ready'); }, (e) => { if (e.message !== 'skipped') el.classList.add('failed'); });
  if (faces.size > KEEP) {
    for (const [old, face] of faces) {
      if (faces.size <= KEEP) break;
      if (document.querySelector(`[data-near][data-font][style*='"${old}"'], [data-near][data-font][style*='&quot;${old}&quot;']`)) continue;
      faces.delete(old);
      face.then((f) => document.fonts.delete(f), () => {});
    }
  }
}

const pictures = new Map();
function showImage(el) {
  if (el.getAttribute('src')) return;
  const { kind, picture, large } = el.dataset;
  const name = `${kind}/${picture}/${large ? 1 : 0}`;
  const put = (url) => { el.src = url; };
  if (pictures.has(name)) { put(pictures.get(name)); return; }
  queue(async () => {
    if (!el.isConnected || !el.dataset.near) return;
    try {
      const url = URL.createObjectURL(new Blob([await invoke('shelf_image', { kind, id: picture, large: !!large })]));
      pictures.set(name, url);
      put(url);
    } catch {
      el.classList.add('failed');
    }
  });
}

const near = new IntersectionObserver((entries) => {
  for (const { target, isIntersecting } of entries) {
    if (!isIntersecting) { delete target.dataset.near; continue; }
    if (target.classList.contains('shelf-more')) { more(); continue; }
    target.dataset.near = '1';
    if (target.dataset.font) showFont(target); else showImage(target);
  }
}, { rootMargin: '300px' });
const watch = (el) => el.querySelectorAll('[data-font], [data-picture]').forEach((x) => near.observe(x));

// ---- Parçalar ---------------------------------------------------------------

const styleName = ([weight, italic]) => (italic ? (weight === 400 ? 'Italic' : `${WEIGHTS[weight] ?? weight} Italic`) : WEIGHTS[weight] ?? String(weight));
/** Kartta gösterilen stil: Regular, yoksa ona en yakın düz stil. */
const mainStyle = (f) => f.styles.map((s, i) => [Math.abs(s[0] - 400) + (s[1] ? 1000 : 0), i]).sort((a, b) => a[0] - b[0])[0][1];
const heart = (item) => {
  const label = t(item.favourite ? 'shelf_favourite_remove' : 'shelf_favourite_add');
  return `<button class="btn icon heart" data-shelf="favourite" data-key="${esc(keyOf(item))}" aria-pressed="${!!item.favourite}" title="${label}" aria-label="${label}: ${esc(item.name)}">${icon('heart')}</button>`;
};
function progress(key) {
  const job = jobs.get(key);
  const share = job.total ? (100 * job.done) / job.total : 0;
  return `<div class="shelf-job" data-progress="${esc(key)}"><div class="progress${job.total ? '' : ' busy'}" role="progressbar" aria-valuenow="${Math.round(share)}"><i style="width:${share}%"></i></div>
    <span>${job.total ? `${bytes(job.done)} / ${bytes(job.total)}` : ''}</span>
    <button class="btn icon" data-shelf="cancel" data-key="${esc(key)}" title="${t('cancel')}" aria-label="${t('cancel')}">${icon('close')}</button></div>`;
}
const button = (action, key, label, cls = '') => `<button class="btn ${cls}" data-shelf="${action}" data-key="${esc(key)}">${label}</button>`;
function fontSide(f, large = false) {
  const key = keyOf(f);
  if (jobs.has(key)) return progress(key);
  if (f.status === 'none') return button('install', key, t('install'), 'primary');
  let html = '';
  if (f.status === 'some') html = button('install', key, t('shelf_install_missing'), 'primary');
  else html = `<span class="state">${icon('check')}${t(f.ours ? 'installed' : 'shelf_not_ours')}</span>`;
  return html + (large && f.ours ? button('remove-font', key, t('remove')) : '');
}
const sampleText = (f) => esc(sample || f.name);

function fontCard(f) {
  const key = keyOf(f);
  return `<article class="shelf-font" data-card="${esc(key)}">
    <button class="shelf-open" data-shelf="open" data-key="${esc(key)}" aria-label="${esc(f.name)}"><span class="shelf-sample" data-font="${esc(f.id)}" data-style="${mainStyle(f)}">${sampleText(f)}</span></button>
    <div class="shelf-foot"><div class="body"><h3>${esc(f.name)}</h3><p>${t(`shelf_kind_${f.kind}`)} · ${t('shelf_styles', { n: f.styles.length })} · ${bytes(f.size)}</p></div>
      <div class="side">${fontSide(f)}${heart(f)}</div></div></article>`;
}
function assetCard(a) {
  const key = keyOf(a);
  const state = a.copies.length ? `<span class="state">${icon('check')}${t('shelf_have')}</span>` : '';
  return `<article class="shelf-asset" data-card="${esc(key)}"><button class="shelf-open" data-shelf="open" data-key="${esc(key)}" aria-label="${esc(a.name)}"><img alt="" data-kind="${a.tab}" data-picture="${esc(a.id)}"></button>
    <div class="shelf-foot"><div class="body"><h3>${esc(a.name)}</h3>${jobs.has(key) ? '' : `<p>${state || esc(a.categories.slice(0, 2).map(title).join(' · '))}</p>`}</div><div class="side">${heart(a)}</div></div>
    ${jobs.has(key) ? progress(key) : ''}</article>`;
}
const card = (item) => (item.tab === 'fonts' ? fontCard(item) : assetCard(item));

// ---- Liste ------------------------------------------------------------------

const alike = (query) => Object.entries(SIMILAR).find(([name]) => query.length > 2 && (name === query || name.startsWith(query) || query.startsWith(`${name} `)))?.[1];
function find() {
  const f = filters[tab];
  const query = plain(f.query);
  const words = query.split(' ').filter(Boolean);
  const fits = (x) => (f.show === 'all' || (f.show === 'favourites' ? x.favourite : tab === 'fonts' ? x.ours : x.copies.length))
    && (!f.group || (tab === 'fonts' ? x.kind === f.group : x.categories.includes(f.group)))
    && (tab !== 'fonts' || !turkish || x.turkish);
  const list = listOf(tab).filter((x) => fits(x) && words.every((w) => x.text.includes(w)));
  if (query) {
    const score = (x) => (x.plain === query ? 0 : x.plain.startsWith(query) ? 1 : x.plain.includes(query) ? 2 : 3);
    list.sort((a, b) => score(a) - score(b));
  }
  const near = tab === 'fonts' && query && !list.some((x) => x.plain.startsWith(query)) ? alike(query) : null;
  if (!near) return { list, similar: false };
  const extra = near.map((id) => itemOf(`fonts/${id}`)).filter((x) => x && fits(x));
  return { list: [...extra, ...list.filter((x) => !extra.includes(x))], similar: extra.length > 0 };
}
function fill() {
  const { list, similar } = find();
  shown = list;
  drawn = 0;
  const f = filters[tab];
  const note = $('.shelf-note');
  if (!note) return;
  const wanted = tab === 'fonts' && f.show === 'favourites' ? list.filter((x) => x.status !== 'all') : [];
  note.innerHTML = `<span aria-live="polite">${similar ? esc(t('shelf_similar', { query: f.query.trim() })) : t('shelf_count', { n: list.length })}</span>${
    wanted.length ? button('install-all', '', t('shelf_install_all', { size: wanted.reduce((sum, x) => sum + x.size, 0) }), 'primary') : ''}`;
  $('.shelf-grid').innerHTML = '';
  $('.shelf-empty').innerHTML = list.length ? '' : `<div class="empty">${t(f.show === 'favourites' && !f.query ? 'shelf_no_favourites' : 'shelf_none')}</div>`;
  more();
}
function more() {
  const grid = $('.shelf-grid');
  if (!grid || drawn >= shown.length) return;
  const box = document.createElement('div');
  box.innerHTML = shown.slice(drawn, drawn + PAGE).map(card).join('');
  drawn += PAGE;
  watch(box);
  grid.append(...box.children);
  // Ekran hâlâ dolmadıysa gözcü yeniden haber versin.
  const end = $('.shelf-more');
  near.unobserve(end);
  near.observe(end);
}
/** Yalnızca bu öğenin kartını ve açıksa ayrıntısını yeniler. */
function redraw(key) {
  if (!root?.isConnected) return;
  if (open === key) { drawOpen(); return; }
  const old = root.querySelector(`[data-card="${CSS.escape(key)}"]`);
  const item = itemOf(key);
  if (!old || !item) return;
  if (item.tab === 'fonts') {
    old.querySelector('.side').innerHTML = fontSide(item) + heart(item);
    return;
  }
  const picture = old.querySelector('img');
  old.innerHTML = new DOMParser().parseFromString(assetCard(item), 'text/html').querySelector('article').innerHTML;
  old.querySelector('img').replaceWith(picture);
}

async function load(kind) {
  if (lists[kind]) return;
  lists[kind] = { items: [], loading: true };
  try {
    const items = await invoke(kind === 'fonts' ? 'shelf_fonts' : 'shelf_assets', { kind });
    for (const x of items) {
      x.tab = kind;
      x.plain = plain(x.name);
      x.text = [x.name, x.designer, ...(x.categories ?? []), ...(x.tags ?? [])].map(plain).join(' ');
      // "collection: …" Poly Haven'ın iç etiketi; aranır ama gösterilmez.
      x.categories = x.categories?.filter((c) => !c.startsWith('collection'));
    }
    if (kind !== 'fonts') items.sort((a, b) => (b.downloads ?? 0) - (a.downloads ?? 0));
    lists[kind] = { items };
  } catch (e) {
    lists[kind] = null;
    if (tab === kind && root?.isConnected) {
      $('.shelf-empty').innerHTML = `<div class="empty"><p>${esc(message(String(e)))}</p>${button('retry', '', t('shelf_retry'))}</div>`;
      $('.shelf-note').innerHTML = '';
    }
    return;
  }
  if (tab === kind && root?.isConnected) drawTab();
}

const chip = (action, id, label, on) => `<button class="chip" data-shelf="${action}" data-key="${esc(id)}" aria-pressed="${on}">${esc(label)}</button>`;
function groups() {
  if (tab === 'fonts') return KINDS.map((id) => chip('group', id, t(`shelf_kind_${id}`), filters.fonts.group === id)).join('');
  const count = new Map();
  for (const x of listOf(tab)) for (const c of x.categories) count.set(c, (count.get(c) ?? 0) + 1);
  const names = [...count].sort((a, b) => b[1] - a[1]).slice(0, 40).map(([name]) => name).sort();
  return names.length ? `<select class="shelf-select" data-shelf-input="group" aria-label="${t('shelf_category')}"><option value="">${t('shelf_category')}: ${t('shelf_all')}</option>${
    names.map((n) => `<option value="${esc(n)}" ${filters[tab].group === n ? 'selected' : ''}>${esc(title(n))}</option>`).join('')}</select>` : '';
}
/** Sekmenin çerçevesi. Arama kutusu yalnızca sekme değişince yeniden çizilir, yazarken odak kaybolmaz. */
function drawTab() {
  const f = filters[tab];
  open = null;
  root.innerHTML = `<div class="head"><div><h1>${t('shelf')}</h1><p class="muted">${t(`shelf_${tab}_intro`)}</p></div>${
    tab === 'fonts' ? '' : `<button class="link shelf-powered" data-do="url" data-url="https://polyhaven.com">${t('shelf_powered')}</button>`}</div>
    <div class="shelf-tabs" role="tablist">${TABS.map((id) => `<button role="tab" data-shelf="tab" data-key="${id}" aria-selected="${tab === id}">${t(`shelf_${id}`)}</button>`).join('')}</div>
    <div class="shelf-tools"><label class="shelf-search">${icon('search')}<input type="search" data-shelf-input="query" spellcheck="false" placeholder="${t(tab === 'fonts' ? 'shelf_search_fonts' : 'shelf_search')}" aria-label="${t(tab === 'fonts' ? 'shelf_search_fonts' : 'shelf_search')}" value="${esc(f.query)}"></label>
      ${tab === 'fonts' ? `<input class="shelf-text" type="text" data-shelf-input="sample" maxlength="120" spellcheck="false" placeholder="${t('shelf_sample')}" aria-label="${t('shelf_sample')}" value="${esc(sample)}">
      <input type="range" min="16" max="80" data-shelf-input="size" value="${size}" title="${t('shelf_size')}" aria-label="${t('shelf_size')}">` : ''}</div>
    <div class="filters">${chip('show', 'all', t('shelf_all'), f.show === 'all')}${chip('show', 'favourites', t('shelf_favourites'), f.show === 'favourites')}${
      chip('show', 'mine', t(tab === 'fonts' ? 'shelf_installed' : 'shelf_downloaded'), f.show === 'mine')}<span class="shelf-gap"></span>${groups()}${
      tab === 'fonts' ? chip('turkish', '', t('shelf_turkish'), turkish) : ''}</div>
    <div class="shelf-note"></div><div class="shelf-grid ${tab}"></div><div class="shelf-empty"></div><div class="shelf-more"></div>`;
  root.style.setProperty('--sample', `${size}px`);
  if (!lists[tab] || lists[tab].loading) {
    $('.shelf-empty').innerHTML = `<div class="empty">${t('shelf_loading')}</div>`;
    load(tab);
  } else fill();
}

// ---- Ayrıntı ----------------------------------------------------------------

function drawOpen() {
  const item = itemOf(open);
  if (!item) { drawTab(); return; }
  const back = `<button class="btn shelf-back" data-shelf="back">${icon('back')}${t('shelf_back')}</button>`;
  const link = `<button class="link" data-do="url" data-url="${esc(item.page)}">${t('source_page')}</button>`;
  if (item.tab === 'fonts') {
    // Yalnızca düğmeler değiştiyse örnekler yeniden yüklenmesin.
    const side = $('.shelf-detail .head .side');
    if (side && root.dataset.open === open) { side.innerHTML = fontSide(item, true) + heart(item); return; }
    root.innerHTML = `${back}<div class="shelf-detail"><div class="head"><div><h1>${esc(item.name)}</h1>
        <p class="muted">${[t(`shelf_kind_${item.kind}`), item.designer && t('shelf_by', { name: item.designer }), t('shelf_licence', { name: item.license }), bytes(item.size)].filter(Boolean).map(esc).join(' · ')}${link}</p></div>
        <div class="side">${fontSide(item, true)}${heart(item)}</div></div>
      <div class="shelf-tools"><input class="shelf-text" type="text" data-shelf-input="sample" maxlength="120" spellcheck="false" placeholder="${t('shelf_sample')}" aria-label="${t('shelf_sample')}" value="${esc(sample)}">
        <input type="range" min="16" max="80" data-shelf-input="size" value="${size}" title="${t('shelf_size')}" aria-label="${t('shelf_size')}"></div>
      <div class="list">${item.styles.map((s, i) => `<div class="shelf-style"><p>${esc(styleName(s))}</p><div class="shelf-sample" data-font="${esc(item.id)}" data-style="${i}">${sampleText(item)}</div></div>`).join('')}</div></div>`;
    root.style.setProperty('--sample', `${size}px`);
  } else {
    const options = choice?.key === open ? choice.options : null;
    const pickOf = (field, values, label) => `<div class="shelf-pick"><span>${label}</span><div class="segment">${values.map((v) => `<button data-shelf="${field}" data-key="${esc(v)}" aria-pressed="${choice[field] === v}">${field === 'format' ? t(`shelf_format_${v}`) : v.toUpperCase()}</button>`).join('')}</div></div>`;
    let action = `<p class="muted">${t('shelf_loading')}</p>`;
    if (jobs.has(open)) action = progress(open);
    else if (choice?.error) action = `<p class="error">${esc(choice.error)}</p>${button('retry-options', '', t('shelf_retry'))}`;
    else if (options) {
      const now = options.find((o) => o.resolution === choice.resolution && o.format === choice.format);
      const have = item.copies.some((c) => c.resolution === choice.resolution && c.format === choice.format);
      action = pickOf('format', [...new Set(options.map((o) => o.format))], t('shelf_format'))
        + pickOf('resolution', options.filter((o) => o.format === choice.format).map((o) => o.resolution), t('shelf_resolution'))
        + `<div class="side">${have ? `<span class="state">${icon('check')}${t('shelf_have')}</span>` : now ? button('download', open, t('shelf_download', { size: now.size }), 'primary') : ''}
          ${item.copies.length ? button('folder', open, t('open_folder')) + button('remove-asset', open, t('remove')) : ''}${heart(item)}</div>`;
    }
    const picture = root.dataset.open === open ? $('.shelf-large') : null;
    root.innerHTML = `${back}<div class="shelf-detail asset"><img class="shelf-large" alt="" data-kind="${item.tab}" data-picture="${esc(item.id)}" data-large="1">
      <div><h1>${esc(item.name)}</h1><p class="muted">${[item.categories.slice(0, 4).map(title).join(', '), item.authors.length && t('shelf_by', { name: item.authors.join(', ') })].filter(Boolean).map(esc).join(' · ')}</p>
        <p class="muted">${t('shelf_source')}${link}</p>${action}</div></div>`;
    if (picture) $('.shelf-large').replaceWith(picture);
  }
  root.dataset.open = open;
  watch(root);
}
async function readOptions(key) {
  const [kind, id] = key.split('/');
  choice = { key };
  try {
    const options = await invoke('shelf_options', { kind, id });
    if (choice?.key !== key) return;
    // 2K çoğu iş için yeterli; o yoksa en küçüğü.
    const first = options.filter((o) => o.format === options[0].format);
    choice = { key, options, format: options[0].format, resolution: (first.find((o) => o.resolution === '2k') ?? first[0]).resolution };
  } catch (e) {
    if (choice?.key === key) choice = { key, error: message(String(e)) };
  }
  if (open === key) drawOpen();
}

// ---- Olaylar ----------------------------------------------------------------

/** İşi çalıştırır; bu arada kartta ilerleme görünür. */
async function work(key, run) {
  if (jobs.has(key)) return false;
  jobs.set(key, { done: 0, total: 0 });
  redraw(key);
  try {
    await run();
    return true;
  } catch (e) {
    if (String(e) !== 'cancelled') ui.toast(message(String(e)), true);
    return false;
  } finally {
    jobs.delete(key);
    redraw(key);
  }
}
const installFont = (f) => work(keyOf(f), async () => Object.assign(f, await invoke('shelf_install_font', { id: f.id })));

const ACTIONS = {
  tab(id) { tab = id; root.closest('main').scrollTop = 0; drawTab(); },
  show(id) { filters[tab].show = id; pressed(); fill(); },
  group(id) { filters[tab].group = filters[tab].group === id ? '' : id; pressed(); fill(); },
  turkish() { turkish = !turkish; pressed(); fill(); },
  retry() { drawTab(); },
  'retry-options': () => { readOptions(open); drawOpen(); },
  open(key) {
    const main = root.closest('main');
    scroll = main.scrollTop;
    open = key;
    root.dataset.open = '';
    if (!key.startsWith('fonts/')) readOptions(key);
    drawOpen();
    main.scrollTop = 0;
    $('.shelf-back').focus({ preventScroll: true });
  },
  back() {
    const wanted = drawn;
    drawTab();
    while (drawn < wanted && drawn < shown.length) more();
    root.closest('main').scrollTop = scroll;
  },
  async favourite(key) {
    const item = itemOf(key);
    item.favourite = !item.favourite;
    redraw(key);
    try {
      await invoke('shelf_favourite', { key, on: item.favourite });
    } catch (e) {
      item.favourite = !item.favourite;
      redraw(key);
      throw e;
    }
  },
  async install(key) {
    const f = itemOf(key);
    if (await installFont(f)) ui.toast(t('shelf_font_done', { name: f.name }));
  },
  async 'install-all'() {
    // Sırayla: biri başarısız olursa ötekiler sürer.
    for (const f of shown.filter((x) => x.status !== 'all')) await installFont(f);
    if (tab === 'fonts' && !open && root.isConnected) fill();
  },
  async 'remove-font'(key) {
    const f = itemOf(key);
    if (!await ui.confirm(t('remove_title', { name: f.name }), t('shelf_font_remove'), t('remove'))) return;
    if (await work(key, async () => Object.assign(f, await invoke('shelf_remove_font', { id: f.id })))) ui.toast(t('shelf_font_gone', { name: f.name }));
  },
  format(id) {
    choice.format = id;
    const sizes = choice.options.filter((o) => o.format === id).map((o) => o.resolution);
    if (!sizes.includes(choice.resolution)) [choice.resolution] = sizes;
    drawOpen();
  },
  resolution(id) { choice.resolution = id; drawOpen(); },
  async download(key) {
    const item = itemOf(key);
    const { resolution, format } = choice;
    if (await work(key, async () => { item.copies = await invoke('shelf_download', { kind: item.tab, id: item.id, resolution, format }); })) ui.toast(t('shelf_asset_done', { name: item.name }));
  },
  async 'remove-asset'(key) {
    const item = itemOf(key);
    if (!await ui.confirm(t('remove_title', { name: item.name }), t('shelf_asset_remove'), t('remove'))) return;
    await work(key, async () => { item.copies = await invoke('shelf_remove_asset', { kind: item.tab, id: item.id }); });
  },
  folder: (key) => invoke('shelf_open', { key }),
  cancel: (key) => invoke('shelf_cancel', { key }),
};
/** Süzgeç düğmelerinin durumu; sayfa yeniden çizilmez. */
function pressed() {
  const f = filters[tab];
  const on = { show: (id) => f.show === id, group: (id) => f.group === id, turkish: () => turkish };
  for (const b of root.querySelectorAll('.filters .chip')) b.setAttribute('aria-pressed', on[b.dataset.shelf](b.dataset.key));
}

let typing;
const INPUTS = {
  query(value) { filters[tab].query = value; clearTimeout(typing); typing = setTimeout(() => { if (!open && root.isConnected) fill(); }, 120); },
  group(value) { filters[tab].group = value; fill(); },
  sample(value) {
    sample = value;
    const name = (el) => itemOf(`fonts/${el.dataset.font}`)?.name;
    for (const el of root.querySelectorAll('.shelf-sample')) el.textContent = value || name(el);
  },
  size(value) { size = Number(value); root.style.setProperty('--sample', `${size}px`); },
};

/** app.js sayfayı açınca çağırır. `tools`: { toast, confirm, guarded } */
export function mount(main, tools) {
  ui = tools;
  root = document.createElement('div');
  root.className = 'shelf';
  main.replaceChildren(root);
  root.addEventListener('click', (event) => {
    const button = event.target.closest('[data-shelf]');
    if (button) ui.guarded(() => ACTIONS[button.dataset.shelf](button.dataset.key));
  });
  root.addEventListener('input', (event) => INPUTS[event.target.dataset.shelfInput]?.(event.target.value));
  if (open) { root.dataset.open = ''; drawOpen(); } else drawTab();
}
/** Rust'tan gelen ilerleme. */
export function onProgress({ payload: { key, done, total } }) {
  if (!jobs.has(key)) return;
  jobs.set(key, { done, total });
  if (!root?.isConnected) return;
  for (const el of root.querySelectorAll(`[data-progress="${CSS.escape(key)}"]`)) el.outerHTML = progress(key);
}
