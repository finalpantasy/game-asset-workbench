"""Upscale texture sheets (atlases with alpha cutouts) to 4096 with the local Real-ESRGAN (ncnn-vulkan).

Usage: python upscale_sheets.py OUT_DIR SHEET.png [SHEET.png ...] [KEY=VALUE ...]
Writes OUT_DIR/<stem>.png at SIZE (RGBA) and OUT_DIR/upscale.json.

Per sheet:
1. Pad: every texel under PAD_A alpha takes the nearest solid texel's color (EDT), so the model never
   sees the junk colors behind cutouts and island edges do not bleed dark or off-hue.
2. Color: METHOD
   - "pre2": Lanczos to SIZE/4, then MODEL x4 to SIZE. The model restores the soft 2x image and draws
     detail at the final scale (default).
   - "x4": MODEL x4, then Lanczos to SIZE.
   - "x4x4": MODEL x4 twice, then Lanczos down to SIZE.
   - "lanczos": Lanczos only (control).
3. Alpha: Lanczos from the source, so cutout outlines come out smooth; values pass through unchanged
   where the source is flat.
4. Optional BLEND of the Lanczos color back in (0 = model only), to tame invented detail.
Runs the GPU program at below-normal priority, one sheet at a time.
"""
import json
import os
import subprocess
import sys
import tempfile
import time

import numpy as np
from PIL import Image
from scipy.ndimage import distance_transform_edt

ESRGAN = os.environ.get("REALESRGAN_EXE", "realesrgan-ncnn-vulkan.exe")  # models/ must sit next to it
SIZE = 4096
METHOD = "pre2"
MODEL = "realesrgan-x4plus"
PAD_A = 128
BLEND = 0.0
TILE = 256
GRAIN = 0.0          # paint grain put back after the model (times stock's local texel noise); 0 = off
GRAIN_LO = 0.8       # grain stroke width (sigma, output pixels)
GRAIN_LEN = 5.0      # grain stroke length (sigma, output pixels)
GRAIN_HI = 6.0       # grain lows cut above this (sigma, output pixels)
ANGLES = 8           # stroke directions computed; each pixel blends the two nearest
EDGE_G = 6.0         # model-output gradient (luma per pixel) where grain is faded to 1/e
AMP_LO = 4.0         # stock paint busier than this (median texel high-pass, luma) starts to get grain; smooth skin stays clean
AMP_HI = 10.0        # ... and gets full grain from here
GRAIN_SEED = 9
BELOW_NORMAL = 0x00004000


def esrgan(rgb, model, tmp):
    src, dst = os.path.join(tmp, "in.png"), os.path.join(tmp, "out.png")
    Image.fromarray(rgb).save(src)
    t = time.time()
    subprocess.run([ESRGAN, "-i", src, "-o", dst, "-n", model, "-s", "4", "-t", str(TILE),
                    "-m", os.path.join(os.path.dirname(ESRGAN), "models")],
                   check=True, capture_output=True, timeout=600, creationflags=BELOW_NORMAL)
    out = np.array(Image.open(dst).convert("RGB"))
    return out, round(time.time() - t, 1)


def lanczos(rgb, size):
    return np.array(Image.fromarray(rgb).resize((size, size), Image.LANCZOS))


def stroke_noise(shape, theta, rng):
    """Unit-variance noise drawn as short strokes along angle `theta` (per pixel, radians): band-passed
    noise filtered with an elongated kernel (GRAIN_LEN along, GRAIN_LO across, lows above GRAIN_HI cut)
    at ANGLES fixed angles in the frequency domain, blended per pixel between the two nearest."""
    h, w = shape
    F = np.fft.rfft2(rng.standard_normal(shape).astype(np.float32))
    fy = np.fft.fftfreq(h)[:, None].astype(np.float32)
    fx = np.fft.rfftfreq(w)[None, :].astype(np.float32)
    hi = 1 - np.exp(-2 * np.pi ** 2 * GRAIN_HI ** 2 * (fx * fx + fy * fy))
    t = (theta % np.pi) / np.pi * ANGLES  # 0..ANGLES
    k0 = np.floor(t).astype(int) % ANGLES
    f = (t - np.floor(t)).astype(np.float32)
    out = np.zeros(shape, np.float32)
    for k in range(ANGLES):
        a = np.pi * k / ANGLES
        along = fx * np.cos(a) + fy * np.sin(a)
        across = -fx * np.sin(a) + fy * np.cos(a)
        g = np.exp(-2 * np.pi ** 2 * (GRAIN_LEN ** 2 * along ** 2 + GRAIN_LO ** 2 * across ** 2)) * hi
        n = np.fft.irfft2(F * g, s=shape).astype(np.float32)
        n /= n.std()
        wk = np.where(k0 == k, 1 - f, 0) + np.where((k0 + 1) % ANGLES == k, f, 0)
        out += wk * n
    return out / np.sqrt((1 - f) ** 2 + f ** 2)  # keep unit variance where two angles blend


def grain(hd, rgb):
    """The model paints flat areas smooth (cloth and skin read as plastic). Put back fine paint grain at
    the new scale, drawn as short strokes along the paint's own direction (structure tensor of the
    upscaled color). Strength = GRAIN times how busy stock's paint is there, measured robustly (median of
    the texel-level high-pass, so outlines do not count as busy), and faded out on the model's sharp
    edges (gradient over EDGE_G) so lines stay clean. Luminance only; fixed seed."""
    from scipy.ndimage import gaussian_filter, median_filter, zoom
    luma = rgb.astype(np.float32) @ [0.299, 0.587, 0.114]
    hp = luma - gaussian_filter(luma, 1.0)
    amp = gaussian_filter(median_filter(np.abs(hp), 5), 1.0)
    amp = zoom(amp, hd.shape[0] / amp.shape[0], order=1)
    lh = gaussian_filter(hd.astype(np.float32) @ [0.299, 0.587, 0.114], 1.5)
    gy, gx = np.gradient(lh)
    edge = np.exp(-(np.hypot(gx, gy) / EDGE_G) ** 2)
    s = hd.shape[0] / 512 * 4  # structure tensor window: about 4 source texels
    jxx, jyy, jxy = (gaussian_filter(v, s) for v in (gx * gx, gy * gy, gx * gy))
    theta = 0.5 * np.arctan2(2 * jxy, jxx - jyy) + np.pi / 2  # along the strokes, across the gradient
    n = stroke_noise(hd.shape[:2], theta, np.random.default_rng(GRAIN_SEED))
    busy = np.clip((amp - AMP_LO) / (AMP_HI - AMP_LO), 0, 1)
    add = GRAIN * amp * busy * edge * n
    out = np.clip(hd.astype(np.float32) + add[..., None] + 0.5, 0, 255).astype(np.uint8)
    return out, {"strength": GRAIN, "amp_p50_p95": np.percentile(amp, [50, 95]).round(2).tolist(),
                 "edge_faded_share": round(float((edge < 0.5).mean()), 4)}


def upscale_rgb(rgb, rep):
    """Steps 2 and 4 on an already padded uint8 RGB: returns the SIZE x SIZE color."""
    with tempfile.TemporaryDirectory() as tmp:
        if METHOD == "lanczos":
            hd = lanczos(rgb, SIZE)
        elif METHOD == "pre2":
            hd, rep["model_s"] = esrgan(lanczos(rgb, SIZE // 4), MODEL, tmp)
        elif METHOD == "x4":
            hd, rep["model_s"] = esrgan(rgb, MODEL, tmp)
            hd = lanczos(hd, SIZE)
        elif METHOD == "x4x4":
            hd, s1 = esrgan(rgb, MODEL, tmp)
            hd, s2 = esrgan(hd, MODEL, tmp)
            hd, rep["model_s"] = lanczos(hd, SIZE), s1 + s2
        else:
            raise SystemExit(f"unknown METHOD {METHOD}")
    if hd.shape[0] != SIZE:
        hd = lanczos(hd, SIZE)
    if BLEND > 0:
        hd = np.clip(hd * (1 - BLEND) + lanczos(rgb, SIZE) * BLEND + 0.5, 0, 255).astype(np.uint8)
    if GRAIN > 0:
        hd, rep["grain"] = grain(hd, rgb)
    return hd


def upscale(path, out_dir):
    im = np.array(Image.open(path).convert("RGBA"))
    rgb, a = im[..., :3], im[..., 3]
    hole = a < PAD_A
    if hole.any() and (~hole).any():
        _, (iy, ix) = distance_transform_edt(hole, return_indices=True)
        rgb = rgb[iy, ix]
    rep = {"src": path, "src_size": list(a.shape[::-1]), "padded_texels": int(hole.sum()), "method": METHOD, "model": MODEL}
    hd = upscale_rgb(rgb, rep)
    ah =np.array(Image.fromarray(a).resize((SIZE, SIZE), Image.LANCZOS))
    out = os.path.join(out_dir, os.path.splitext(os.path.basename(path))[0] + ".png")
    Image.fromarray(np.dstack([hd, ah]), "RGBA").save(out)
    src_cut = (a >= 128).mean()
    rep.update({"out": out, "size": SIZE, "cutout_share_src": round(float(src_cut), 5), "cutout_share_out": round(float((ah >= 128).mean()), 5)})
    print("[tex]", json.dumps(rep))
    return rep


def main():
    out_dir, rest = sys.argv[1], sys.argv[2:]
    sheets = [x for x in rest if "=" not in x]
    for kv in (x for x in rest if "=" in x):
        k, v = kv.split("=", 1)
        if k not in globals() or not k.isupper():
            raise SystemExit(f"unknown parameter {k}")
        globals()[k] = type(globals()[k])(v)
    os.makedirs(out_dir, exist_ok=True)
    reps = [upscale(s, out_dir) for s in sheets]
    json.dump({"params": {k: globals()[k] for k in ("SIZE", "METHOD", "MODEL", "PAD_A", "BLEND", "TILE", "GRAIN", "GRAIN_LO", "GRAIN_LEN", "GRAIN_HI", "ANGLES", "EDGE_G", "AMP_LO", "AMP_HI", "GRAIN_SEED")}, "sheets": reps},
              open(os.path.join(out_dir, "upscale.json"), "w"), indent=1)


if __name__ == "__main__":
    main()
