"""Apply stock-aligned cavities and damp staining to a packed material atlas."""

import cv2
import numpy as np
from PIL import Image

R = Image.Resampling


def apply_color(stock, current, mask):
    """Restore darker stock marks, then shade the cavity floor and nearby mineral stain."""
    original = np.array(current)
    pixels = original[:, :, :3].astype(np.float32)
    reference = np.asarray(stock)[:, :, :3]
    luma = cv2.cvtColor(pixels, cv2.COLOR_RGB2GRAY)
    stock_luma = cv2.cvtColor(reference, cv2.COLOR_RGB2GRAY).astype(np.float32)
    depth, restore, damp = mask.transpose(2, 0, 1)
    missing = np.maximum(luma - stock_luma, 0)
    # The narrow cavity remains the deepest value. Damp stone has a wider soft transition.
    shade = .15 * depth + .085 * damp
    ratio = (1 - shade) * (1 - .96 * restore * missing / np.maximum(36, luma))
    pixels *= ratio[:, :, None]
    # Stay close to the stock blue-gray. Only the damp area gets a muted mineral tint.
    pixels[:, :, 0] *= 1 - .028 * damp
    pixels[:, :, 2] *= 1 - .021 * damp
    original[:, :, :3] = np.rint(np.clip(pixels, 0, 255)).astype(np.uint8)
    return Image.fromarray(original)


def apply_normal(current, mask):
    """Convert a positive depth fraction to signed slopes in the game's packed channels."""
    rgba = np.array(current)
    depth = cv2.GaussianBlur(mask[:, :, 0], (0, 0), 1.3)
    slope = np.stack((
        cv2.Sobel(depth, cv2.CV_32F, 1, 0, ksize=3, scale=.125),
        cv2.Sobel(depth, cv2.CV_32F, 0, 1, ksize=3, scale=.125),
    ), axis=2)
    old = rgba[:, :, [3, 1]].astype(np.float32) - 128
    candidate = old + np.clip(520 * slope, -34, 34)
    limit = np.maximum(116., np.linalg.norm(old, axis=2))
    candidate *= np.minimum(1., limit / np.maximum(np.linalg.norm(candidate, axis=2), 1.))[:, :, None]
    xy = np.rint(np.clip(candidate + 128, 0, 255)).astype(np.uint8)
    green_is_duplicated = np.array_equal(rgba[:, :, 1], rgba[:, :, 2])
    rgba[:, :, 3] = xy[:, :, 0]
    rgba[:, :, 1] = xy[:, :, 1]
    if green_is_duplicated:
        rgba[:, :, 2] = xy[:, :, 1]
    return Image.fromarray(rgba)


def weather_map(stock, final_size, path, recipe_root, request, role):
    if role not in ('normal', 'color'):
        raise ValueError('Wear requires a color or packed normal atlas')
    if len(request['masks']) not in (1, 4):
        raise ValueError('Wear requires one full atlas mask or four chart masks')
    with Image.open(path) as existing:
        base = existing.convert('RGBA')
    if base.size != final_size:
        raise ValueError(f'Wear base at {path} must match size {final_size}')
    grid = 2 if len(request['masks']) == 4 else 1
    if any(side % grid for side in final_size):
        raise ValueError('The existing atlas is not aligned to the wear chart grid')
    w, h = (side // grid for side in final_size)
    control = stock.convert('RGB').resize((w,h), R.LANCZOS) if role == 'color' else None
    target = Image.new('RGBA', final_size)
    for i, source in enumerate(request['masks']):
        with Image.open(recipe_root / source) as mask:
            fields = np.asarray(mask.convert('RGB').resize((w,h), R.BILINEAR), dtype=np.float32) / 255
        x, y = (i % grid) * w, (i // grid) * h
        before = base.crop((x,y,x+w,y+h))
        result = apply_color(control,before,fields) if role == 'color' else apply_normal(before,fields)
        target.paste(result,(x,y))
    return target
