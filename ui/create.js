// Oluştur sayfası: yapay zekâ ile görsel üretme ve düzenleme, hızlı işlemler, yapılan görseller.
// Düzenli tazelemede yeniden çizilmez; yazılan metin ve seçimler durur. Yalnızca değişen parçalar yenilenir.
import { date, message, t } from './i18n.js';

/** Araç -> gereken eklentiler. `make` olmayan araçlar sayfanın kendisinde çalışır. */
const TOOLS = {
  generate: { group: 'ai', needs: (f) => (f.model === 'photo' ? 'realvisxl' : 'qwen-edit-2509'), prompt: true, make: true },
  edit: { group: 'ai', needs: () => 'qwen-edit-2509', prompt: true, source: true, make: true },
  cutout: { group: 'quick', needs: () => 'birefnet', source: true, make: true },
  upscale: { group: 'quick', needs: () => 'retouch-base', source: true, make: true },
  resize: { group: 'quick', source: true },
  convert: { group: 'quick', source: true },
};
const TABS = ['featured', 'ai', 'quick', 'pictures'];
const SHAPES = [['1:1', 1024, 1024], ['3:2', 1216, 832], ['2:3', 832, 1216], ['4:3', 1152, 896], ['3:4', 896, 1152], ['16:9', 1344, 768], ['9:16', 768, 1344]];
const PRESETS = [['square', 1080, 1080], ['portrait', 1080, 1350], ['story', 1080, 1920], ['fullhd', 1920, 1080], ['uhd', 3840, 2160], ['a4', 2480, 3508], ['a3', 4961, 3508]];
const FORMATS = { png: 'image/png', jpg: 'image/jpeg', webp: 'image/webp' };
const IMAGES = ['png', 'jpg', 'jpeg', 'webp', 'bmp'];
/** Sonuç bundan büyük olamaz: bellek yetmez. */
const MAX_PIXELS = 64e6;
const PAGE = 24;

const ICONS = {
  back: '<path d="M14.5 5.5L8 12l6.5 6.5"/>',
  image: '<rect x="3.5" y="4.5" width="17" height="15" rx="2.5"/><circle cx="9" cy="10" r="1.6"/><path d="M4 17l5-4.5 3.5 3 3-2.5 4.5 4"/>',
  swap: '<path d="M7 4L3.5 7.5 7 11M3.5 7.5H17M17 13l3.5 3.5L17 20M20.5 16.5H7"/>',
  arrow: '<path d="M4 17C6 9 11 6 19 8M14.5 4.5L19.5 8l-4 4.5"/>',
};

export function createPage({ invoke, esc, icon, toast, guarded, confirmDialog, dialog, app }) {
  let root = null;
  let tab = 'featured';
  /** Açık araç; `null` ise giriş ekranı. */
  let tool = null;
  let items = [];
  let loaded = false;
  let shown = PAGE;
  /** Sağda görünen: { id, index }. */
  let current = null;
  /** { path, url, width, height } */
  let source = null;
  let saving = false;
  let language = '';
  const form = { prompt: '', model: '', shape: '3:2', count: 1, scale: 2, width: 1920, height: 1080, fit: 'crop', lock: true, format: 'jpg', quality: 90 };
  const thumbs = new Map();
  const full = { key: '', url: '' };

  const svg = (name) => (ICONS[name] ? `<svg viewBox="0 0 24 24" aria-hidden="true">${ICONS[name]}</svg>` : icon(name));
  const $ = (selector) => root?.querySelector(selector);
  const button = (act, label, cls = '', data = '') => `<button type="button" class="btn ${cls}" data-c="${act}" ${data}>${label}</button>`;
  const isActive = (i) => i.state === 'queued' || i.state === 'running';
  const itemOf = (id) => items.find((i) => i.id === id);
  const name = (path) => String(path ?? '').split(/[\\/]/).pop();

  // ---- Görseller ----------------------------------------------------------

  /** Küçük resim: tam dosya bir kez okunur, küçültülmüş kopyası saklanır. */
  function thumb(id, index) {
    const key = `${id}/${index}`;
    if (!thumbs.has(key)) {
      const made = (async () => {
        const picture = await createImageBitmap(new Blob([await invoke('create_image', { id, index })]));
        const share = Math.min(1, 480 / Math.max(picture.width, picture.height));
        const canvas = new OffscreenCanvas(Math.max(1, picture.width * share), Math.max(1, picture.height * share));
        const pen = canvas.getContext('2d');
        pen.imageSmoothingQuality = 'high';
        pen.drawImage(picture, 0, 0, canvas.width, canvas.height);
        picture.close();
        return URL.createObjectURL(await canvas.convertToBlob({ type: 'image/webp', quality: 0.85 }));
      })();
      made.catch(() => thumbs.delete(key));
      thumbs.set(key, made);
    }
    return thumbs.get(key);
  }
  const seen = new IntersectionObserver((entries) => {
    for (const { isIntersecting, target } of entries) {
      if (!isIntersecting) continue;
      seen.unobserve(target);
      thumb(Number(target.dataset.id), Number(target.dataset.index)).then((url) => { target.src = url; }, () => target.closest('.c-pic')?.classList.add('lost'));
    }
  }, { rootMargin: '300px' });
  const watchThumbs = (where) => where?.querySelectorAll('img[data-id]:not([src])').forEach((img) => seen.observe(img));

  async function fullPicture(id, index) {
    const key = `${id}/${index}`;
    if (full.key !== key) {
      const url = URL.createObjectURL(new Blob([await invoke('create_image', { id, index })]));
      if (full.url) URL.revokeObjectURL(full.url);
      Object.assign(full, { key, url });
    }
    return full.url;
  }

  async function setSource(path) {
    if (!IMAGES.includes(path.split('.').pop().toLowerCase())) throw t('e_create_format');
    const blob = new Blob([await invoke('create_source', { path })]);
    const picture = await createImageBitmap(blob).catch(() => { throw t('e_create_format'); });
    const { width, height } = picture;
    picture.close();
    if (source) URL.revokeObjectURL(source.url);
    source = { path, url: URL.createObjectURL(blob), width, height };
    current = null;
    if (form.lock && tool === 'resize') form.height = side(form.width, height / width);
    if (tool) drawTool();
  }
  const side = (value, share = 1) => Math.min(10000, Math.max(1, Math.round((Number(value) || 1) * share)));

  // ---- Parçalar -----------------------------------------------------------

  const art = {
    generate: '<img src="create/lake.webp" alt="">',
    edit: '<img src="create/lake.webp" alt=""><img class="half" src="create/winter.webp" alt=""><i class="line"></i>',
    fill: '<img src="create/room.webp" alt=""><svg class="lasso" viewBox="0 0 300 108" preserveAspectRatio="none"><path vector-effect="non-scaling-stroke" d="M212 42C228 26 268 30 288 48s8 48-22 52-54-4-60-20 -4-28 6-38z"/></svg>',
    cutout: '<div class="frame"><img src="create/lake.webp" alt=""><span class="half check"><img src="create/cutout.webp" alt=""></span></div>',
    upscale: '<div class="frame zoom"><img class="soft" src="create/lake.webp" alt=""><img class="half" src="create/lake.webp" alt=""><i class="line"></i></div>',
    resize: `<div class="pair"><img class="wide" src="create/winter.webp" alt=""><img class="tall" src="create/winter.webp" alt="">${svg('arrow')}</div>`,
    convert: '<div class="pair"><img class="under" src="create/room.webp" alt=""><img class="over" src="create/room.webp" alt=""><b>JPG</b></div>',
  };
  const bigCard = (id, act, label) => `<article class="c-card"><div class="c-art">${art[id]}</div><h3>${t(`create_${id}`)}</h3><p>${t(`create_${id}_text`)}</p>${button(act, label, '', `data-id="${id}" aria-label="${t(`create_${id}`)}: ${label}"`)}</article>`;
  const smallCard = (id) => `<button type="button" class="c-quick" data-c="tool" data-id="${id}"><span class="c-art">${art[id]}</span><strong>${t(`create_${id}`)}</strong></button>`;

  function pictures(list) {
    return `<div class="c-grid">${list.map(({ item, index }) => `<button type="button" class="c-pic" data-c="show" data-id="${item.id}" data-index="${index}" title="${esc(item.prompt || name(item.source))}">
      <img data-id="${item.id}" data-index="${index}" alt="${esc(item.prompt || t(`create_${item.tool}`))}"><span>${esc(item.prompt || t(`create_${item.tool}`))}</span></button>`).join('')}</div>`;
  }
  const made = () => items.flatMap((item) => item.files.map((_, index) => ({ item, index })));

  function home() {
    const list = made();
    const row = (title, all, body) => `<section><div class="c-title"><h2>${title}</h2>${all ? `<button type="button" class="c-all" data-c="tab" data-id="${all}">${t('create_view_all')}</button>` : ''}</div>${body}</section>`;
    const ai = `<div class="c-three">${bigCard('generate', 'tool', t('create_button_generate'))}${bigCard('edit', 'tool', t('open'))}${app.installed('retouch') ? bigCard('fill', 'fill', t('open')) : ''}</div>`;
    const quick = `<div class="c-four">${['cutout', 'upscale', 'resize', 'convert'].map(smallCard).join('')}</div>`;
    const featured = tab === 'featured';
    const running = items.find(isActive);
    return `<div class="head"><div><h1>${t('create_title')}</h1><p class="muted">${t('create_intro')}</p></div>
        <div class="c-head">${app.engine() ? button('release', t('create_release'), '', `title="${t('create_release_text')}"`) : ''}${button('folder', `${icon('folder')}${t('create_folder')}`)}</div></div>
      <form class="c-ask" data-c-form="ask"><input name="prompt" autocomplete="off" maxlength="4000" placeholder="${t('create_ask')}" aria-label="${t('create_ask')}" value="${esc(form.prompt)}"><button class="btn primary">${t('create_button_generate')}</button></form>
      <div class="filters">${TABS.map((id) => `<button type="button" class="chip" data-c="tab" data-id="${id}" aria-pressed="${tab === id}">${t(`create_tab_${id}`)}</button>`).join('')}</div>
      ${running ? `<div class="notice c-now"><span>${esc(message(running.step))}</span>${button('show', t('show'), '', `data-id="${running.id}" data-index="0"`)}</div>` : ''}
      ${featured || tab === 'ai' ? row(t('create_tab_ai'), '', ai) : ''}
      ${featured || tab === 'quick' ? row(t('create_tab_quick'), '', quick) : ''}
      ${featured && list.length ? row(t('create_tab_pictures'), list.length > 8 ? 'pictures' : '', pictures(list.slice(0, 8))) : ''}
      ${tab === 'pictures' ? (list.length ? `<section>${pictures(list.slice(0, shown))}${list.length > shown ? `<div class="c-more">${button('more', t('create_more'))}</div>` : ''}</section>` : `<section class="list"><div class="empty">${t('create_none')}</div></section>`) : ''}`;
  }

  const field = (label, body) => `<div class="c-field"><span class="c-label">${label}</span>${body}</div>`;
  const choice = (key, options) => `<div class="segment" role="group" aria-label="${t(`create_field_${key}`)}">${options.map(([value, label]) => `<button type="button" data-c="set" data-key="${key}" data-value="${value}" aria-pressed="${String(form[key]) === String(value)}">${label}</button>`).join('')}</div>`;

  function sourceBox() {
    if (!source) return `<button type="button" class="c-drop" data-c="pick">${svg('image')}<strong>${t('create_pick')}</strong><span>${t('create_drop')}</span></button>`;
    return `<div class="c-source"><img src="${source.url}" alt=""><div><strong title="${esc(source.path)}">${esc(name(source.path))}</strong><span>${source.width} × ${source.height}</span></div>${button('pick', t('change'))}</div>`;
  }

  function fields() {
    let html = '';
    if (TOOLS[tool].source) html += `<div id="c-source">${sourceBox()}</div>`;
    if (TOOLS[tool].prompt) {
      html += `<label class="c-field"><span class="c-label">${t(tool === 'edit' ? 'create_what_change' : 'create_what_make')}</span><textarea name="prompt" rows="5" maxlength="4000" placeholder="${t(tool === 'edit' ? 'create_example_edit' : 'create_example')}">${esc(form.prompt)}</textarea></label>`;
    }
    if (tool === 'generate') {
      html += field(t('create_field_model'), choice('model', [['photo', t('create_model_photo')], ['qwen', t('create_model_qwen')]]) + `<p>${t(`create_model_${form.model}_text`)}</p>`);
      html += field(t('create_field_shape'), `<div class="c-shapes" role="group" aria-label="${t('create_field_shape')}">${SHAPES.map(([id, w, h]) => `<button type="button" data-c="set" data-key="shape" data-value="${id}" aria-pressed="${form.shape === id}"><i style="width:${(22 * w) / Math.max(w, h)}px;height:${(22 * h) / Math.max(w, h)}px"></i>${id}</button>`).join('')}</div>`);
    }
    if (TOOLS[tool].prompt) html += field(t('create_field_count'), choice('count', [1, 2, 3, 4].map((n) => [n, n])));
    if (tool === 'upscale') html += field(t('create_field_scale'), choice('scale', [[2, '2×'], [4, '4×']]) + (source ? `<p>${source.width} × ${source.height} → ${source.width * form.scale} × ${source.height * form.scale}</p>` : ''));
    if (tool === 'resize') {
      html += field(t('create_field_preset'), `<div class="c-presets">${PRESETS.map(([id, w, h]) => `<button type="button" class="chip" data-c="preset" data-w="${w}" data-h="${h}" aria-pressed="${form.width === w && form.height === h}" title="${w} × ${h}">${t(`create_preset_${id}`)}</button>`).join('')}</div>`);
      html += field(t('create_field_size'), `<div class="c-size"><input name="width" type="number" min="1" max="10000" value="${form.width}" aria-label="${t('create_width')}"><span>×</span><input name="height" type="number" min="1" max="10000" value="${form.height}" aria-label="${t('create_height')}"><span>px</span></div>
        <label class="c-check"><input type="checkbox" name="lock" ${form.lock ? 'checked' : ''}>${t('create_lock')}</label>`);
      html += field(t('create_field_fit'), choice('fit', [['crop', t('create_fit_crop')], ['pad', t('create_fit_pad')], ['stretch', t('create_fit_stretch')]]));
    }
    if (tool === 'resize' || tool === 'convert') {
      html += field(t('create_field_format'), choice('format', Object.keys(FORMATS).map((f) => [f, f.toUpperCase()])));
      if (form.format !== 'png') html += `<label class="c-field"><span class="c-label">${t('create_field_quality')} <output>${form.quality}</output></span><input type="range" name="quality" min="40" max="100" value="${form.quality}"></label>`;
    }
    return html;
  }

  /** Aracın çalışmasını engelleyen şey; yoksa boş. */
  function obstacle() {
    const id = TOOLS[tool].needs?.(form);
    if (!id) return '';
    const addon = app.addon(id);
    const limit = app.limit(tool === 'edit' ? 'qwen' : tool === 'generate' ? form.model : tool);
    const has = addon?.status === 'installed';
    if (limit && (limit.always || !has)) return `<div class="c-need"><p>${esc(message(limit.text))}</p>${limit.text.includes('"create_no_engine"') ? button('settings', t('settings')) : ''}</div>`;
    if (has || !addon) return '';
    const job = app.job(id);
    const text = job ? `${t('create_downloading')} ${job.total ? `${Math.floor((100 * job.done) / job.total)}%` : ''}` : t('create_need', { size: addon.size - addon.have });
    return `<div class="c-need"><p>${text}</p>${job ? button('downloads', t('show')) : button('get', t('download'), 'primary', `data-id="${id}"`)}</div>`;
  }

  function ready() {
    if (saving || obstacle()) return false;
    if (TOOLS[tool].source && !source) return false;
    if (tool === 'upscale' && source.width * source.height * form.scale ** 2 > MAX_PIXELS) return false;
    return !TOOLS[tool].prompt || !!form.prompt.trim();
  }

  function stage() {
    const item = current && itemOf(current.id);
    if (!item) {
      if (source) return `<div class="c-canvas"><img class="c-main" src="${source.url}" alt=""></div>`;
      return `<div class="c-canvas c-empty">${svg('image')}<p>${t(TOOLS[tool].source ? 'create_empty_source' : 'create_empty')}</p></div>`;
    }
    const active = isActive(item);
    const strip = item.files.length + (active ? 1 : 0) > 1
      ? `<div class="c-strip">${item.files.map((_, index) => `<button type="button" class="c-pic" data-c="show" data-id="${item.id}" data-index="${index}" aria-pressed="${index === current.index}" aria-label="${index + 1}"><img data-id="${item.id}" data-index="${index}" alt=""></button>`).join('')}</div>` : '';
    if (active && !item.files.length) {
      return `<div class="c-canvas c-busy" style="--shape:${item.tool === 'generate' ? `${item.width}/${item.height}` : source ? `${source.width}/${source.height}` : '3/2'}">${item.source && source ? `<img class="c-main" src="${source.url}" alt="">` : ''}</div>${status(item)}`;
    }
    if (!item.files.length) {
      return `<div class="c-canvas c-empty"><p class="${item.state === 'failed' ? 'error' : ''}">${esc(item.state === 'failed' ? message(item.error) : t('create_stopped'))}</p>${button('again', t('create_again'))}</div>`;
    }
    const pick = `data-id="${item.id}" data-index="${current.index}"`;
    const next = [['edit', 'create_edit'], ['cutout', 'create_cutout'], ['upscale', 'create_upscale'], ['resize', 'create_resize']].filter(([id]) => id !== item.tool);
    return `<div class="c-canvas check"><img class="c-main" id="c-full" alt="${esc(item.prompt)}"></div>${active ? status(item) : ''}${item.state === 'failed' ? `<p class="error">${esc(message(item.error))}</p>` : ''}${strip}
      <div class="c-actions">${button('reveal', `${icon('folder')}${t('create_reveal')}`, 'primary', pick)}${button('copy', t('create_copy'), '', pick)}${app.installed('retouch') ? button('retouch', t('create_retouch'), '', pick) : ''}<span></span>${button('delete', t('create_delete'), '', pick)}</div>
      <div class="c-next"><span>${t('create_continue')}</span>${next.map(([id, key]) => `<button type="button" class="chip" data-c="continue" data-tool="${id}" ${pick}>${t(key)}</button>`).join('')}</div>
      <p class="c-info">${item.prompt ? `<q>${esc(item.prompt)}</q><br>` : ''}${esc(item.files[current.index])} · ${date(item.time)}</p>`;
  }
  const status = (item) => `<div class="c-status" data-item="${item.id}"><div class="progress ${item.progress < 0 ? 'busy' : ''}" role="progressbar" aria-label="${t('create')}" ${item.progress < 0 ? '' : `aria-valuenow="${Math.round(item.progress * 100)}"`}><i style="width:${Math.max(0, item.progress) * 100}%"></i></div>
    <span role="status">${esc(message(item.step))}</span>${button('cancel', t('cancel'), '', `data-id="${item.id}"`)}</div>`;

  // ---- Çizim --------------------------------------------------------------

  function draw() {
    if (!root) return;
    if (tool) return drawTool();
    root.className = 'create';
    root.innerHTML = home();
    watchThumbs(root);
  }
  function drawTool() {
    root.className = 'create c-tool';
    root.innerHTML = `<div class="c-side"><button type="button" class="c-back" data-c="home">${svg('back')}${t('create')}</button><h1>${t(`create_${tool}`)}</h1><p class="muted">${t(`create_${tool}_text`)}</p>
        <form data-c-form="tool"><div id="c-fields">${fields()}</div><div id="c-need"></div><button class="btn primary large" id="c-go"></button></form></div>
      <div class="c-stage" id="c-stage"></div>`;
    drawGo();
    drawStage();
  }
  function drawFields() {
    const active = document.activeElement;
    const key = active?.closest?.('#c-fields') && (active.name ? `[name="${active.name}"]` : active.dataset.key ? `[data-key="${active.dataset.key}"][data-value="${active.dataset.value}"]` : '');
    $('#c-fields').innerHTML = fields();
    if (key) $(`#c-fields ${key}`)?.focus();
    drawGo();
  }
  function drawGo() {
    const need = obstacle();
    const big = tool === 'upscale' && source && source.width * source.height * form.scale ** 2 > MAX_PIXELS;
    const html = need || (big ? `<div class="c-need"><p>${t('create_too_big')}</p></div>` : '');
    if ($('#c-need').innerHTML !== html) $('#c-need').innerHTML = html;
    $('#c-go').textContent = t(saving ? 'create_saving' : `create_button_${tool}`);
    $('#c-go').disabled = !ready();
  }
  function drawStage() {
    const box = $('#c-stage');
    box.innerHTML = stage();
    watchThumbs(box);
    const img = $('#c-full');
    if (img) {
      const { id, index } = current;
      fullPicture(id, index).then((url) => { if (img.isConnected) img.src = url; }, () => img.closest('.c-canvas').classList.add('lost'));
    }
  }

  // ---- İşler --------------------------------------------------------------

  async function load() {
    ({ items } = await invoke('create_state'));
    loaded = true;
    if (current && !itemOf(current.id)) current = null;
  }

  /** Rust'tan gelen tek kayıt. */
  function onItem(item) {
    const old = itemOf(item.id);
    if (old) items[items.indexOf(old)] = item;
    else items.unshift(item);
    if (!root) return;
    const same = old && old.state === item.state && old.files.length === item.files.length;
    if (tool) {
      if (current?.id !== item.id) return;
      const line = $(`.c-status[data-item="${item.id}"]`);
      if (same && line) {
        // Yalnızca satırın içi değişir: "Vazgeç" odağını kaybetmesin.
        const next = document.createElement('div');
        next.innerHTML = status(item);
        line.querySelector('.progress').replaceWith(next.querySelector('.progress'));
        line.querySelector('span').textContent = message(item.step);
        return;
      }
      if (old && item.files.length > old.files.length) current.index = item.files.length - 1;
      drawStage();
    } else if (!same) redrawHome();
    else if (isActive(item) && $('.c-now span')) $('.c-now span').textContent = message(item.step);
  }
  /** Üstteki kutuya yazılırken metin ve imleç durur. */
  function redrawHome() {
    const input = $('.c-ask input');
    const typing = input && document.activeElement === input ? [input.selectionStart, input.selectionEnd] : null;
    draw();
    if (typing) {
      $('.c-ask input').focus();
      $('.c-ask input').setSelectionRange(...typing);
    }
  }

  async function run() {
    if (!ready()) return;
    if (!TOOLS[tool].make) return keep();
    const [, width, height] = SHAPES.find(([id]) => id === form.shape);
    const id = await invoke('create_run', { request: { tool, model: tool === 'edit' ? 'qwen' : tool === 'generate' ? form.model : 'photo', prompt: TOOLS[tool].prompt ? form.prompt : '', width, height, count: form.count, scale: form.scale, source: TOOLS[tool].source ? source.path : null } });
    if (!itemOf(id)) await load();
    current = { id, index: 0 };
    if (tool) drawStage();
  }

  /** Boyutlandırma ve dönüştürme: tuvalde yapılır, sonuç klasöre yazılır. */
  async function keep() {
    saving = true;
    drawGo();
    const [kind, from] = [tool, source];
    try {
      const picture = await createImageBitmap(await fetchBlob(from.path));
      const width = kind === 'resize' ? side(form.width) : picture.width;
      const height = kind === 'resize' ? side(form.height) : picture.height;
      if (width * height > MAX_PIXELS) throw t('create_too_big');
      const canvas = new OffscreenCanvas(width, height);
      const pen = canvas.getContext('2d');
      pen.imageSmoothingQuality = 'high';
      if (form.format === 'jpg' || (kind === 'resize' && form.fit === 'pad')) {
        pen.fillStyle = '#fff';
        pen.fillRect(0, 0, width, height);
      }
      const [sx, sy] = [width / picture.width, height / picture.height];
      const share = form.fit === 'crop' ? Math.max(sx, sy) : Math.min(sx, sy);
      const [w, h] = kind === 'resize' && form.fit !== 'stretch' ? [picture.width * share, picture.height * share] : [width, height];
      pen.drawImage(picture, (width - w) / 2, (height - h) / 2, w, h);
      picture.close();
      const blob = await canvas.convertToBlob({ type: FORMATS[form.format], quality: form.quality / 100 });
      // Başlıkta yalnızca ASCII gidebilir.
      const info = JSON.stringify({ tool: kind, source: from.path, width, height }).replace(/[^\x20-\x7e]/g, (c) => `\\u${c.charCodeAt(0).toString(16).padStart(4, '0')}`);
      const id = await invoke('create_keep', new Uint8Array(await blob.arrayBuffer()), { headers: { 'x-info': info } });
      if (!itemOf(id)) await load();
      if (tool === kind) current = { id, index: 0 };
      toast(t('create_saved', { size: blob.size }));
    } finally {
      saving = false;
      if (root && tool) {
        drawGo();
        drawStage();
      }
    }
  }
  const fetchBlob = async (path) => new Blob([await invoke('create_source', { path })]);

  function open(id) {
    tool = id;
    current = null;
    app.top();
    draw();
    $('textarea')?.focus();
  }

  const ACTIONS = {
    home() { tool = null; current = null; app.top(); draw(); },
    tab(d) { tab = d.id; shown = PAGE; draw(); },
    more() { shown += PAGE; draw(); },
    tool: (d) => open(d.id),
    fill: () => app.launch('retouch'),
    folder: () => invoke('create_folder'),
    async release() { await invoke('create_release'); toast(t('create_released')); },
    downloads: () => app.view('downloads'),
    settings: () => app.view('settings'),
    async get(d) { await app.install(d.id); drawGo(); },
    async pick() {
      const path = await dialog.open({ multiple: false, filters: [{ name: t('create_images'), extensions: IMAGES }] });
      if (path) await setSource(path);
    },
    set(d) {
      form[d.key] = typeof form[d.key] === 'number' ? Number(d.value) : d.value;
      if (d.key === 'model') localStorage.setItem('create-model', d.value);
      drawFields();
    },
    preset(d) {
      Object.assign(form, { width: Number(d.w), height: Number(d.h), lock: false });
      drawFields();
    },
    async show(d) {
      const item = itemOf(Number(d.id));
      if (!item) return;
      const moved = tool !== item.tool || current?.id !== item.id;
      if (moved) {
        // Aynı ayarlarla yeniden denenebilsin.
        if (item.prompt) form.prompt = item.prompt;
        if (item.tool === 'generate') {
          form.model = item.model;
          form.shape = SHAPES.find(([, w, h]) => w === item.width && h === item.height)?.[0] ?? form.shape;
        }
        if (item.tool !== tool) app.top();
        tool = item.tool;
        // Kaynak taşınmış ya da silinmiş olabilir.
        if (item.source && source?.path !== item.source) await setSource(item.source).catch(() => { source = null; });
      }
      current = { id: item.id, index: Number(d.index) };
      if (moved) draw();
      else drawStage();
    },
    async continue(d) {
      const path = await invoke('create_path', { id: Number(d.id), index: Number(d.index) });
      tool = d.tool;
      form.prompt = '';
      app.top();
      await setSource(path);
      $('textarea')?.focus();
    },
    again: run,
    cancel: (d) => invoke('create_cancel', { id: Number(d.id) }),
    reveal: (d) => invoke('create_reveal', { id: Number(d.id), index: Number(d.index) }),
    async retouch(d) { await invoke('create_open', { id: Number(d.id), index: Number(d.index) }); toast(t('opening', { name: 'Stippla Retouch' })); },
    async copy(d) {
      const blob = new Blob([await invoke('create_image', { id: Number(d.id), index: Number(d.index) })]);
      const picture = await createImageBitmap(blob);
      const canvas = new OffscreenCanvas(picture.width, picture.height);
      canvas.getContext('2d').drawImage(picture, 0, 0);
      await navigator.clipboard.write([new ClipboardItem({ 'image/png': await canvas.convertToBlob({ type: 'image/png' }) })]);
      toast(t('create_copied'));
    },
    async delete(d) {
      const id = Number(d.id);
      const count = itemOf(id).files.length;
      if (!(await confirmDialog(t('create_delete_title', { n: count }), t('create_delete_text', { n: count }), t('create_delete')))) return;
      await invoke('create_delete', { id });
      items = items.filter((i) => i.id !== id);
      current = null;
      draw();
    },
  };

  function onClick(event) {
    const target = event.target.closest('[data-c]');
    if (target && !target.disabled) guarded(() => ACTIONS[target.dataset.c](target.dataset));
  }
  function onInput({ target }) {
    if (target.name === 'prompt') form.prompt = target.value;
    if (target.name === 'quality') {
      form.quality = Number(target.value);
      target.closest('label').querySelector('output').textContent = target.value;
    }
    if (target.name === 'lock') form.lock = target.checked;
    if (target.name === 'width' || target.name === 'height') {
      form[target.name] = side(target.value);
      if (form.lock && source) {
        const [other, share] = target.name === 'width' ? ['height', source.height / source.width] : ['width', source.width / source.height];
        form[other] = side(target.value, share);
        $(`[name="${other}"]`).value = form[other];
      }
      root.querySelectorAll('[data-c="preset"]').forEach((b) => b.setAttribute('aria-pressed', Number(b.dataset.w) === form.width && Number(b.dataset.h) === form.height));
    }
    if (tool) drawGo();
  }
  function onSubmit(event) {
    event.preventDefault();
    guarded(async () => {
      if (event.target.dataset.cForm === 'ask') {
        open('generate');
        if (!form.prompt.trim()) return;
      }
      await run();
    });
  }
  function onKey(event) {
    if (event.key === 'Enter' && event.ctrlKey && event.target.name === 'prompt') guarded(run);
  }

  return {
    onItem,
    /** Sayfayı gösterir. Zaten açıksa yalnızca dışarıdan değişen parçaları yeniler. */
    show(main) {
      // Varsayılan her dili anlayan modeldir: arayüz İngilizceyken de Türkçe tarif yazılabilir.
      if (!form.model) form.model = localStorage.getItem('create-model') === 'photo' ? 'photo' : 'qwen';
      if (root?.isConnected && language === document.documentElement.lang) {
        if (tool) drawGo();
        return;
      }
      language = document.documentElement.lang;
      root = document.createElement('div');
      root.addEventListener('click', onClick);
      root.addEventListener('input', onInput);
      root.addEventListener('submit', onSubmit);
      root.addEventListener('keydown', onKey);
      main.replaceChildren(root);
      if (loaded) draw();
      guarded(async () => { await load(); draw(); });
    },
    hide() { root = null; },
    /** Pencere yeniden görünür oldu: gizliyken olay gelmez. */
    wake() { if (root) guarded(async () => { await load(); if (tool) drawStage(); else redrawHome(); }); },
    /** Windows'tan bırakılan dosyalar; `null` ise sürükleme bitti. */
    drag(on) { root?.classList.toggle('c-over', on); },
    drop(paths) {
      if (!root || !paths?.length) return;
      guarded(async () => {
        if (!tool || !TOOLS[tool].source) {
          tool = 'edit';
          form.prompt = '';
        }
        await setSource(paths[0]);
      });
    },
    leave() { tool = null; current = null; if (root) draw(); },
  };
}
