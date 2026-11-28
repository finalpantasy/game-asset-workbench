"""Build faithful Super Mario RPG texture variants for Game Asset Workbench."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import struct

import cv2
import numpy as np
from PIL import Image

from material_weathering import weather_map

R = Image.Resampling
PROFILE = {
    # Learned color weight, local detail weight, maximum luma adjustment, sharpening.
    'slate': (.70, 1.38, 26, .20),
    'slate-stone': (.68, 1.28, 31, .18),
    'masonry': (.73, .82, 18, .16),
    'masonry-crisp': (.64, .58, 15, .19),
    'wood': (.74, .64, 14, .16),
    'metal': (.65, .92, 14, .15),
    'cast-metal': (.48, .90, 8, .11),
    'cloth': (.66, .54, 9, .12),
    'character': (.48, .33, 8, .095),
    'trim': (.72, .60, 12, .14),
    'palette': (.55, .27, 6, .10),
}
NORMAL_STRENGTH = {'seams': .32, 'sculpt': .15, 'slate': .23, 'cloth': .12, 'gentle': .10}
ROLES = {'color', 'normal', 'mask', 'lighting', 'effect', 'emission'}
ID = re.compile(r'(?:texture-)?(\d+)\Z')
VARIANT = re.compile(r'[a-zA-Z0-9_-]{1,64}\Z')
cv2.setNumThreads(2)


def image(path):
    with Image.open(path) as source:
        return source.convert('RGBA')


def independent_resize(source, size, filter):
    return Image.merge('RGBA', tuple(band.resize(size, filter) for band in source.split()))


def resize_float(data, size):
    return cv2.resize(data, size, interpolation=cv2.INTER_LINEAR)


def blur(data, sigma):
    return cv2.GaussianBlur(data, (0, 0), sigma)


def soft_range(start, end, data):
    ratio = np.clip((data - start) / (end - start), 0, 1)
    return ratio * ratio * (3 - 2 * ratio)


def dimensions(source, longest):
    return tuple(max(1, round(side * longest / max(source.size))) for side in source.size)


def gray(rgb):
    return cv2.cvtColor(rgb, cv2.COLOR_RGB2GRAY).astype(np.float32)


def mask_array(mask, size):
    return np.asarray(mask.resize(size, R.BILINEAR).convert('L'), dtype=np.float32) / 255


def normal_xy(data):
    # The game packs normal X in alpha and normal Y in green.
    return data[:, :, [3, 1]].astype(np.float32) - 128


def slope_weight(stock, size):
    normal = normal_xy(np.asarray(stock))
    normal = blur(normal, .8)
    return resize_float(soft_range(12, 58, np.linalg.norm(normal, axis=2)), size)


def tint_guard(name, rgb):
    if name not in {'cloth', 'character'}:
        return 1.
    ref = np.asarray(rgb.resize(dimensions(rgb, min(1024, max(rgb.size))), R.BILINEAR))
    r, g, b = ref[:, :, :3].astype(np.float32).transpose(2, 0, 1)
    blue = soft_range(15, 64, b - np.maximum(r, g))
    if name == 'cloth':
        return resize_float(blue, rgb.size)
    red = soft_range(24, 87, r - g) * soft_range(8, 44, 1.40 * b - g + 9)
    return resize_float(np.maximum(red, blue), rgb.size)


def fabric_highlights(size):
    # Low-contrast crossed threads with gently drifting phase so repeats do not dominate.
    w, h = size
    x = np.arange(w, dtype=np.float32)[None, :]
    y = np.arange(h, dtype=np.float32)[:, None]
    warp = np.sin(.72 * x + .43 * np.sin(y / 32) + .20 * np.sin(y / 13))
    weft = np.sin(.84 * y + .48 * np.sin(x / 29))
    return .85 * warp + .61 * weft + .64 * warp * weft


def color_map(stock, size, profile, learned=None, candidate=None, coverage=None, normal=None, detail_reference=None):
    learned_weight, detail_weight, cap, sharpen = PROFILE[profile]
    base = independent_resize(stock, size, R.LANCZOS)
    source = np.asarray(base, dtype=np.uint8)
    old_luma = gray(source[:, :, :3])
    coarse = gray(np.asarray(stock)[:, :, :3])
    coarse = blur(coarse, .72)
    dx = cv2.Sobel(coarse, cv2.CV_32F, 1, 0, ksize=3, scale=.125)
    dy = cv2.Sobel(coarse, cv2.CV_32F, 0, 1, ksize=3, scale=.125)
    keep_edge = 1 - .94 * resize_float(soft_range(2.5, 15., cv2.magnitude(dx, dy)), size)
    if normal is not None:
        keep_edge *= 1 - .75 * slope_weight(normal, size)
    painted = soft_range(20, 228, source[:, :, 3].astype(np.float32))
    if coverage is not None:
        painted *= mask_array(coverage, size)
    painted *= tint_guard(profile, base)
    allowed = keep_edge * painted
    delta = sharpen * np.clip(old_luma - blur(old_luma, 1.7), -14, 14)
    reference_luma = old_luma
    if learned is not None:
        guide = gray(np.asarray(learned.resize(size, R.LANCZOS))[:, :, :3])
        lift = guide - old_luma
        delta += learned_weight * np.clip(lift - .96 * blur(lift, 18), -19, 19)
        reference_luma = guide
    if detail_reference is not None:
        reference_luma = gray(np.asarray(detail_reference.resize(size, R.LANCZOS))[:, :, :3])
    if candidate is not None:
        detail = gray(np.asarray(candidate.resize(size, R.LANCZOS))[:, :, :3]) - reference_luma
        radius = {'slate': 13, 'slate-stone': 32}.get(profile, 9)
        delta += detail_weight * np.clip(detail - blur(detail, radius), -cap, cap)
    if profile == 'cloth':
        delta += 2.2 * fabric_highlights(size)
    delta = allowed * np.clip(delta, -cap, cap)
    if profile == 'masonry-crisp':
        # Sharpen the stock contours while keeping learned detail off their edges.
        delta += painted * .45 * np.clip(old_luma - blur(old_luma, 2.6), -10, 10)
    # Luma adjustment scales the original RGB together and keeps the stock alpha.
    result = source.copy()
    factor = 1 + delta / np.maximum(old_luma, 46)
    for channel in range(3):
        result[:, :, channel] = np.rint(np.clip(source[:, :, channel] * factor, 0, 255)).astype(np.uint8)
    return Image.fromarray(result)


def mapped_relief(size, authored, anchor, gain, interpretation):
    """Convert an aligned height field or diffuse detail to bounded tangent slopes."""
    new, old = (gray(np.asarray(im.resize(size, R.LANCZOS))[:, :, :3])
                for im in (authored, anchor))
    difference = new - old
    if interpretation == 'height':
        structure = blur(difference, 1.25)
    else:
        structure = blur(difference, 2.1) - blur(difference, 18.)
    dx = cv2.Sobel(structure, cv2.CV_32F, 1, 0, ksize=3, scale=.125)
    dy = cv2.Sobel(structure, cv2.CV_32F, 0, 1, ksize=3, scale=.125)
    return np.clip(-gain * np.stack((dx, dy), axis=2), -36., 36.)


def normal_map(stock, size, profile, coverage=None, relief=None):
    crisp = profile == 'crisp'
    base = independent_resize(stock, size, R.BICUBIC if crisp else R.BILINEAR)
    rgba = np.array(base)
    vectors = normal_xy(rgba)
    width = max(size) / max(stock.size)
    broad = blur(vectors, max(2., width * (.64 if crisp else 1.2)))
    length = np.linalg.norm(broad, axis=2)
    edge = soft_range(3., 36., length)
    interior = mask_array(coverage, size) if coverage is not None else 1.
    if crisp:
        # Keep the source bevel width and recover small signed slopes without changing hue.
        delta = .48 * np.clip(vectors - broad, -21., 21.)
    else:
        # Broader source cuts gain slope while high-frequency variation close to them softens.
        boost = NORMAL_STRENGTH[profile]
        delta = boost * edge[:, :, None] * broad - (.26 * edge[:, :, None]) * (vectors - broad)
    if relief is not None:
        # Keep the strongest original cuts and engraved edges dominant.
        delta += mapped_relief(size, *relief) * (1 - .78 * edge[:, :, None])
    result = vectors + delta * (interior[:, :, None] if isinstance(interior, np.ndarray) else interior)
    limit = np.maximum(115., np.linalg.norm(vectors, axis=2))
    result *= np.minimum(1., limit / np.maximum(np.linalg.norm(result, axis=2), 1.))[:, :, None]
    encoded = np.rint(np.clip(result + 128, 0, 255)).astype(np.uint8)
    duplicated_y = np.array_equal(rgba[:, :, 1], rgba[:, :, 2])
    rgba[:, :, 3] = encoded[:, :, 0]
    rgba[:, :, 1] = encoded[:, :, 1]
    if duplicated_y:
        rgba[:, :, 2] = rgba[:, :, 1]
    return Image.fromarray(rgba)


def four_charts(stock, size, entry, inputs):
    if any(side % 2 for side in size):
        raise ValueError('Four-chart atlas dimensions must be even')
    w, h = (side // 2 for side in size)
    target = Image.new('RGBA', size)
    for slot, detail in enumerate(entry.get('charts', [None] * 4)):
        if entry['role'] == 'normal':
            relief = inputs['relief'][slot] if inputs['relief'] is not None else None
            tile = normal_map(stock, (w, h), entry['profile'], inputs['coverage'], relief)
        elif entry['role'] == 'color':
            tile = color_map(stock, (w, h), entry['profile'], inputs['learned'], detail,
                             inputs['coverage'], inputs['normal'], inputs['detail_reference'])
        else:
            raise ValueError('Only color and normal maps support four chart layout')
        target.paste(tile, (slot % 2 * w, slot // 2 * h))
    return target


def load_recipe(path):
    raw = json.loads(path.read_text(encoding='utf-8'))
    if raw.get('version') != 1 or not VARIANT.fullmatch(raw['variant']):
        raise ValueError('Expected a version 1 recipe with a valid GAW variant name')
    ids = [m['id'] for m in raw['maps']]
    if len(ids) != len(set(ids)) or any(type(k) is not int or k < 0 for k in ids):
        raise ValueError('Texture IDs must be unique nonnegative integers')
    return raw


def build_map(entry, roots, longest):
    stock = roots['stock'] / entry['stock']
    source = image(stock)
    size = dimensions(source, longest)
    role = entry['role']
    profile = entry.get('profile')
    if role not in ROLES:
        raise ValueError(f'Unknown texture role {role}')
    if 'weathering' in entry:
        wear = entry['weathering']
        final = weather_map(source, size, roots['recipe'] / wear['base'], roots['recipe'], wear, role)
        return source, final, 'stock wear'
    if entry.get('accepted'):
        final = image(roots['recipe'] / entry['accepted'])
        if final.size != size:
            raise ValueError(f'Accepted map {entry["id"]} must match {size}')
        return source, final, 'accepted trace'
    if role not in ('color', 'normal') or profile == 'resample':
        final = independent_resize(source, size, R.BILINEAR)
        return source, final, 'independent channels'
    inputs = {}
    for field in ('learned', 'detail', 'coverage', 'normal', 'detail_reference'):
        if field not in entry:
            inputs[field] = None
        else:
            inputs[field] = image(roots['recipe'] / entry[field])
    layout = entry.get('layout')
    inputs['relief'] = None
    if 'relief' in entry:
        if role != 'normal':
            raise ValueError('Only a normal recipe accepts authored relief')
        plan = entry['relief']
        anchor = image(roots['recipe'] / plan['anchor'])
        source_maps = plan['sources']
        required = 4 if layout == 'four-charts' else 1
        if len(source_maps) != required or not 0 < plan['gain'] <= 40:
            raise ValueError('Supply the expected number of relief sources and a gain between 0 and 40')
        interpretation = plan.get('interpretation', 'color')
        if interpretation not in ('color', 'height'):
            raise ValueError('Relief interpretation must be color or height')
        inputs['relief'] = [
            (image(roots['recipe'] / src), anchor, plan['gain'], interpretation) for src in source_maps
        ]
    if layout == 'four-charts':
        paths = entry.get('charts', [])
        if len(paths) not in (0, 4):
            raise ValueError('Four-chart layout requires four detail paths')
        prepared = dict(entry)
        prepared['charts'] = [image(roots['recipe'] / p) if p else None for p in paths] if paths else [None] * 4
        final = four_charts(source, size, prepared, inputs)
    elif layout is not None:
        raise ValueError(f'Unknown atlas layout {layout}')
    elif role == 'normal':
        final = normal_map(source, size, profile, inputs['coverage'], next(iter(inputs['relief'] or []), None))
    else:
        final = color_map(source, size, profile, inputs['learned'], inputs['detail'], inputs['coverage'], inputs['normal'], inputs['detail_reference'])
    return source, final, profile


def write_png(path, bitmap):
    with path.open('xb') as stream:
        bitmap.save(stream, format='PNG', compress_level=1)


def mips(bitmap, path):
    written = 0
    dimensions = bitmap.size
    with path.open('xb') as stream:
        while True:
            written += stream.write(bitmap.tobytes())
            if bitmap.size == (1, 1):
                break
            bitmap = independent_resize(bitmap, tuple(max(1, side // 2) for side in bitmap.size), R.BOX)
    expected = 0
    w, h = dimensions
    while max(w, h) > 1:
        expected += 4 * w * h
        w, h = max(1, w // 2), max(1, h // 2)
    if path.stat().st_size != written or written != expected + 4:
        raise IOError(f'Incomplete mip chain {path}')


def link_or_copy(src, dst):
    if dst.exists():
        raise FileExistsError(dst)
    try:
        os.link(src, dst)
    except OSError:
        with src.open('rb') as original, dst.open('xb') as output:
            shutil.copyfileobj(original, output, 1024 * 1024)


def build(recipe_path, dest):
    spec = load_recipe(recipe_path)
    base = recipe_path.parent
    roots = {'recipe': base, 'stock': base / spec['stock_root']}
    out = dest / 'textures'
    phase = dest / 'mips'
    if out.exists() or phase.exists():
        raise FileExistsError('Choose a new output folder')
    out.mkdir(parents=True)
    phase.mkdir()
    receipts = []
    for entry in spec['maps']:
        texture_id = entry['id']
        original, final, method = build_map(entry, roots, spec.get('longest', 4096))
        if final.size != dimensions(original, spec.get('longest', 4096)):
            raise ValueError(f'Texture {texture_id} changed its aspect ratio')
        png = out / f'{texture_id:05}.png'
        if entry.get('accepted'):
            link_or_copy(base / entry['accepted'], png)
        else:
            write_png(png, final)
        mips(final, phase / f'{texture_id}.mips')
        if entry.get('layout') == 'four-charts':
            w, h = (side // 2 for side in final.size)
            tiles = [final.crop((x, y, x+w, y+h)) for y in (0, h) for x in (0, w)]
        else:
            tiles = [final]
        old = np.asarray(original, dtype=np.int16)
        delta = [(np.abs(np.asarray(independent_resize(tile, original.size, R.BOX), dtype=np.int16) -
                         old)).mean() for tile in tiles]
        receipt = dict(id=texture_id, role=entry['role'], method=method, group=entry['group'],
                       stock_size=original.size, size=final.size, stock_scale_mae=round(float(np.mean(delta)), 3))
        receipts.append(receipt)
        print(f'{texture_id:05} {method:>20} {str(final.size)}', flush=True)
    (dest / 'build-receipt.json').write_text(json.dumps(receipts, indent=2) + '\n', encoding='utf-8')


def glb_variant(source, replacements, destination):
    with source.open('rb') as stream:
        magic, version, total, header_size, chunk = struct.unpack('<4sIII4s', stream.read(20))
        if (magic, version, total, chunk) != (b'glTF', 2, source.stat().st_size, b'JSON'):
            raise ValueError(f'Expected a GLB v2 model at {source}')
        doc = json.loads(stream.read(header_size))
        bin_size, kind = struct.unpack('<I4s', stream.read(8))
        if kind != b'BIN\x00':
            raise ValueError('Expected an embedded GLB buffer')
        bin_offset = stream.tell()
    used = {}
    appended = []
    length = bin_size
    for asset in doc.get('images', []):
        match = ID.fullmatch(asset.get('name', ''))
        id = int(match[1]) if match else None
        if id not in replacements:
            continue
        path = replacements[id]
        padding = -length % 4
        length += padding
        asset['bufferView'] = len(doc['bufferViews'])
        doc['bufferViews'].append(dict(buffer=0, byteOffset=length, byteLength=path.stat().st_size))
        length += path.stat().st_size
        appended.append((padding, path))
        used[str(id)] = asset['bufferView']
    if not used:
        raise ValueError(f'No matching embedded textures in {source}')
    doc['buffers'][0]['byteLength'] = length
    data = json.dumps(doc, separators=(',', ':')).encode('utf-8')
    data += b' ' * (-len(data) % 4)
    final_pad = -length % 4
    end = length + final_pad
    destination.parent.mkdir(parents=True, exist_ok=True)
    original_digest = hashlib.sha256()
    with source.open('rb') as old, destination.open('xb') as new:
        new.write(struct.pack('<4sIII4s', b'glTF', 2, 28 + len(data) + end, len(data), b'JSON'))
        new.write(data)
        new.write(struct.pack('<I4s', end, b'BIN\x00'))
        old.seek(bin_offset)
        pending = bin_size
        while pending:
            block = old.read(min(1 << 20, pending))
            if not block:
                raise ValueError('Truncated GLB buffer')
            original_digest.update(block)
            new.write(block)
            pending -= len(block)
        for padding, file in appended:
            new.write(b'\x00' * padding)
            with file.open('rb') as stream:
                shutil.copyfileobj(stream, new, 1 << 20)
        new.write(b'\x00' * final_pad)
    digest = hashlib.sha256()
    with destination.open('rb') as saved:
        saved.seek(28 + len(data))
        pending = bin_size
        while pending:
            block = saved.read(min(1 << 20, pending))
            if not block:
                raise ValueError('Truncated GAW variant')
            digest.update(block)
            pending -= len(block)
    if digest.digest() != original_digest.digest():
        raise ValueError('An original geometry or UV buffer changed')
    return used


def path_from(path, parent):
    path = path.resolve()
    try:
        return Path(os.path.relpath(path, parent)).as_posix()
    except ValueError:
        # Windows cannot express relative paths across drives.
        return path.as_posix()


def write_recipe_copy(spec, original_path, destination):
    # Copy the plan into GAW with paths relative to the installed copy.
    base = original_path.parent
    dest = destination.parent
    spec = json.loads(json.dumps(spec))
    if 'joint_trace_recipe' in spec:
        trace_path = (base / spec['joint_trace_recipe']).resolve(strict=True)
        trace = json.loads(trace_path.read_text(encoding='utf-8'))
        trace_dest = destination.with_name(destination.stem + '-joints.json')
        for key in ('base_color', 'base_normal', 'low_grain_color', 'stock_normal', 'uv_coverage', 'uv_labels'):
            trace[key] = path_from(trace_path.parent / trace[key], dest)
        destination.parent.mkdir(parents=True, exist_ok=True)
        with trace_dest.open('x', encoding='utf-8') as file:
            json.dump(trace, file, indent=2)
            file.write('\n')
        spec['joint_trace_recipe'] = trace_dest.name
    if 'weather_sources' in spec:
        spec['weather_sources'] = {key: path_from(base / value, dest)
                                   for key, value in spec['weather_sources'].items()}
    stock_root = base / spec.get('stock_root', '.')
    if 'stock_root' in spec:
        spec['stock_root'] = path_from(stock_root, dest)
    for entry in spec.get('maps', []):
        for key in ('learned', 'detail', 'coverage', 'normal', 'detail_reference', 'accepted'):
            if key in entry:
                entry[key] = path_from(base / entry[key], dest)
        if 'charts' in entry:
            entry['charts'] = [path_from(base / name, dest) if name else None
                               for name in entry['charts']]
        if 'relief' in entry:
            plan = entry['relief']
            plan['anchor'] = path_from(base / plan['anchor'], dest)
            plan['sources'] = [path_from(base / path, dest) for path in plan['sources']]
        if 'weathering' in entry:
            wear = entry['weathering']
            wear['base'] = path_from(base / wear['base'], dest)
            wear['masks'] = [path_from(base / path, dest) for path in wear['masks']]

    destination.parent.mkdir(parents=True, exist_ok=True)
    with destination.open('x', encoding='utf-8') as file:
        json.dump(spec, file, indent=2)
        file.write('\n')


def register(recipe_path, built, catalog_path):
    spec = load_recipe(recipe_path)
    raw_catalog = catalog_path.read_bytes()
    catalog = json.loads(raw_catalog)
    if (catalog['game'], catalog['version']) != ('smrpg', 1):
        raise ValueError('Expected a GAW Super Mario RPG version 1 catalog')
    root = catalog_path.parent
    assets = {asset['id']: asset for asset in catalog['assets']}
    variant = spec['variant']
    recipes = root / 'recipes' / f'{variant}.json'
    pngs = {entry['id']: built / 'textures' / f'{entry["id"]:05}.png' for entry in spec['maps']}
    rows = []
    absent = []
    for entry in spec['maps']:
        id = entry['id']
        key = f'texture-{id}'
        variant_png = root / 'variants' / key / f'{variant}.png'
        if key not in assets:
            stock = (recipe_path.parent / spec['stock_root'] / entry['stock']).resolve(strict=True)
            stash = root / 'stock' / 'material-recipes' / f'{id:05}_m0.png'
            map_role = 'normal' if entry['role'] == 'normal' else 'color' if entry['role'] == 'color' else 'data'
            name = entry.get('name', f'{entry["group"]} {id}')
            assets[key] = dict(id=key, name=name, kind='Texture', map=map_role, file=stash.relative_to(root).as_posix())
            absent.append((stock, stash, assets[key]))
        rows.append((pngs[id], variant_png))
    glbs = []
    for plan in spec.get('gaw_models', []):
        id = plan['id']
        if not VARIANT.fullmatch(id) or (plan.get('from') and not VARIANT.fullmatch(plan['from'])):
            raise ValueError('Invalid GAW model ID or baseline variant')
        folder = root / 'variants' / id
        stock = folder / f'{plan["from"]}.glb' if plan.get('from') else root / assets[id]['file']
        glbs.append((id, stock, folder / f'{variant}.glb'))
    receipt = json.loads((built / 'build-receipt.json').read_text(encoding='utf-8'))
    if {row['id'] for row in receipt} != set(pngs):
        raise ValueError('The build receipt does not match the recipe texture IDs')
    if recipes.exists() or any(path.exists() for _, path in rows) or any(path.exists() for _, _, path in glbs):
        raise FileExistsError(f'Choose a new GAW variant name in {catalog_path}')
    for path in (*pngs.values(), *(src for _, src, _ in glbs)):
        if not path.is_file():
            raise FileNotFoundError(path)
    models = {id: glb_variant(stock, pngs, dest) for id, stock, dest in glbs}
    for src, dest in rows:
        dest.parent.mkdir(parents=True, exist_ok=True)
        link_or_copy(src, dest)
    for src, dest, _ in absent:
        dest.parent.mkdir(parents=True, exist_ok=True)
        if not dest.exists():
            link_or_copy(src, dest)
        elif not dest.samefile(src) and dest.read_bytes() != src.read_bytes():
            raise FileExistsError(f'Conflicting stock map {dest}')
    if absent:
        catalog['assets'].extend(asset for _, _, asset in absent)
        pending = catalog_path.with_name(f'.{catalog_path.name}.{variant}.tmp')
        with pending.open('x', encoding='utf-8') as file:
            json.dump(catalog, file, indent=2)
            file.write('\n')
        if catalog_path.read_bytes() != raw_catalog:
            raise RuntimeError(f'Catalog changed during registration: {catalog_path}')
        pending.replace(catalog_path)
    write_recipe_copy(spec, recipe_path, recipes)
    print(json.dumps(dict(variant=variant, texture_count=len(rows), models=models)), flush=True)


def main():
    tool = argparse.ArgumentParser(description=__doc__)
    tasks = tool.add_subparsers(dest='task', required=True)
    create = tasks.add_parser('build', help='Generate map PNGs and independent-channel RGBA mips')
    index = tasks.add_parser('register', help='Save maps and model variants to an existing GAW catalog')
    for command in (create, index):
        command.add_argument('recipe', type=Path)
        command.add_argument('output', type=Path)
    index.add_argument('catalog', type=Path)
    args = tool.parse_args()
    if args.task == 'build':
        build(args.recipe, args.output)
    else:
        register(args.recipe, args.output, args.catalog)


if __name__ == '__main__':
    main()
