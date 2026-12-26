"""src-tauri/fonts.json listesini üretir. SPDX-License-Identifier: GPL-3.0-or-later

Kullanım: python make-fonts.py <google-font-metadata paketinin data klasörü> <çalışma klasörü> <fonts.json>
Paket: `npm pack google-font-metadata`. Gerekir: fonttools. Bütün fontları indirip özetini aldığı için ~4 GB trafik kullanır;
yarım kalırsa aynı çalışma klasörüyle sürer. Öne çıkan fontların sırası eski listeden korunur.
"""
import hashlib, json, re, sys, time, urllib.parse, urllib.request
from collections import Counter
from concurrent.futures import ThreadPoolExecutor
from io import BytesIO
from pathlib import Path
from fontTools.ttLib import TTFont

data, work, target = map(Path, sys.argv[1:4])
work.mkdir(parents=True, exist_ok=True)
HOST = 'https://fonts.gstatic.com/s/'
SKIP = re.compile(r'^(Material (Icons|Symbols)|Noto Color Emoji)')
KIND = {'sans-serif': 'sans', 'serif': 'serif', 'display': 'display', 'handwriting': 'hand', 'monospace': 'mono'}
LETTERS = '\u011f\u011e\u015f\u015e\u0131\u0130\u00e7\u00c7\u00f6\u00d6\u00fc\u00dc'


def get(url):
    for attempt in range(4):
        try:
            return urllib.request.urlopen(urllib.request.Request(url, headers={'User-Agent': 'StipplaStudio-fonts'}), timeout=90).read()
        except OSError:
            if attempt == 3:
                raise
            time.sleep(1 + 2 * attempt)


def licence(text):
    if 'Apache' in text:
        return 'Apache-2.0'
    if 'Ubuntu' in text:
        return 'UFL-1.0'
    return 'OFL-1.1' if re.search(r'Open ?Font ?Licen|OFL', text, re.I) else None


def family(entry):
    name = entry['family']
    slug = re.sub(r'\s+', '-', name.lower())
    saved = work / f'{slug}.json'
    if saved.exists():
        return json.loads(saved.read_text('utf-8'))
    styles = sorted((int('italic' in v), int(re.sub(r'\D', '', v) or 400)) for v in entry['variants'])
    query = urllib.parse.quote_plus(name) + ':ital,wght@' + ';'.join(f'{i},{w}' for i, w in styles)
    css = get('https://fonts.googleapis.com/css2?family=' + query).decode()
    files, seen, turkish, designer, terms = [], set(), True, '', ''
    faces = [(int(re.search(r'weight: (\d+)', b)[1]), int('italic' in re.search(r'style: (\w+)', b)[1]), re.search(r'url\((.*?)\)', b)[1])
             for b in re.findall(r'@font-face \{(.*?)\}', css, re.S)]
    for weight, italic, url in sorted(faces):
        assert url.startswith(HOST), url
        raw = get(url)
        font = TTFont(BytesIO(raw), lazy=True)
        names, letters = font['name'], font.getBestCmap() or {}
        full, ps = names.getDebugName(4).strip(), names.getDebugName(6)
        assert re.fullmatch(r'[A-Za-z0-9_.+-]+', ps), ps
        turkish &= all(ord(c) in letters for c in LETTERS)
        designer = designer or re.sub(r'\s+', ' ', names.getDebugName(9) or '')[:90]
        terms += ' '.join(filter(None, (names.getDebugName(13), names.getDebugName(14))))
        if not {full, ps} & seen:
            seen |= {full, ps}
            files.append([weight, italic, url[len(HOST):], len(raw), hashlib.sha256(raw).hexdigest(), full, ps])
    result = dict(id=slug, name=name, kind=KIND[entry['category']], license=licence(terms), designer=designer, turkish=turkish, files=files)
    saved.write_text(json.dumps(result, ensure_ascii=False), 'utf-8')
    return result


entries = [e for e in json.loads((data / 'api-response.json').read_text('utf-8')) if not SKIP.match(e['family'])]
known = json.loads((data / 'licenses.json').read_text('utf-8'))
rank = {f['id']: f['rank'] for f in json.loads(target.read_text('utf-8'))} if target.exists() else {}
with ThreadPoolExecutor(24) as pool:
    found = list(pool.map(family, entries))
fonts = []
for f in found:
    f['license'] = licence(known.get(f['id'], {}).get('license', {}).get('type') or '') or f['license']
    f['rank'] = rank.get(f['id'], 0)
    if f['license']:
        fonts.append(f)
    else:
        print('left out, unknown licence:', f['name'])
fonts.sort(key=lambda f: (f['rank'] or 999, f['name'].lower()))
target.write_text(json.dumps(fonts, ensure_ascii=False, separators=(',', ':')), 'utf-8')
print(len(fonts), Counter(f['license'] for f in fonts))
