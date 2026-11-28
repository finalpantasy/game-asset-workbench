"""Run the local PBRify V4 model on one PNG, preserving its aspect ratio and alpha."""
import os
from pathlib import Path
import sys

import numpy as np
import onnxruntime as ort

# The embedded Windows DirectML interpreter can share Pillow from an installed Python.
if os.environ.get("GAW_PBRIFY_PIL_PATH"):
    sys.path.append(os.environ["GAW_PBRIFY_PIL_PATH"])

from PIL import Image, ImageFilter


TILE = 256
CORE = 192


def slices(n):
    for start in range(0,n,CORE if n > TILE else TILE):
        yield start,min(start+CORE,n) if n > TILE else n,min(max(0,start-32),max(0,n-TILE))


def infer(weights, rgb):
    cfg=ort.SessionOptions()
    cfg.log_severity_level=3
    cfg.intra_op_num_threads=2
    if "DmlExecutionProvider" not in ort.get_available_providers():
        raise RuntimeError("The configured Python must have ONNX Runtime DirectML")
    model=ort.InferenceSession(str(weights),sess_options=cfg,
                              providers=[("DmlExecutionProvider",{"device_id":0}),"CPUExecutionProvider"])
    input_name=model.get_inputs()[0].name
    w,h=rgb.size
    data=np.asarray(rgb,dtype=np.float32)/255
    result=Image.new("RGB",(w*4,h*4))
    for y,y_end,sy in slices(h):
        for x,x_end,sx in slices(w):
            patch=data[sy:sy+TILE,sx:sx+TILE]
            patch=np.pad(patch,((0,TILE-patch.shape[0]),(0,TILE-patch.shape[1]),(0,0)),mode="edge")
            tensor=np.ascontiguousarray(patch.transpose(2,0,1)[None,...])
            pix=model.run(None,{input_name:tensor})[0]
            if pix.shape!=(1,3,1024,1024) or not np.isfinite(pix).all():
                raise ValueError("PBRify returned an incomplete tile")
            rgb_tile=np.rint(255*np.clip(pix[0].transpose(1,2,0),0,1)).astype(np.uint8)
            rgb_tile=rgb_tile[(y-sy)*4:(y_end-sy)*4,(x-sx)*4:(x_end-sx)*4]
            result.paste(Image.fromarray(rgb_tile),(x*4,y*4))
    return result


def main(weights, original, destination, w, h):
    size=(int(w),int(h))
    with Image.open(original) as loaded:
        stock=loaded.convert("RGBA")
    rgb=stock.convert("RGB")
    if max(rgb.size)>1024:
        rgb.thumbnail((1024,1024),Image.Resampling.LANCZOS)
    learned=infer(weights,rgb).resize(size,Image.Resampling.LANCZOS)
    ordinary=stock.convert("RGB").resize(size,Image.Resampling.LANCZOS)
    control=np.asarray(ordinary,dtype=np.int16)
    model=np.asarray(learned,dtype=np.int16)
    delta=np.clip(model-control,-25,25)
    restrained=Image.fromarray(np.rint(np.clip(control+.55*delta,0,255)).astype(np.uint8))
    restrained=restrained.filter(ImageFilter.UnsharpMask(radius=1,percent=10,threshold=3))
    restrained.putalpha(stock.getchannel("A").resize(size,Image.Resampling.LANCZOS))
    with Path(destination).open("xb") as stream:
        restrained.save(stream,format="PNG",compress_level=1)


if __name__=="__main__":
    if len(sys.argv)!=6:
        raise SystemExit("Usage: upscale_pbrify.py MODEL.onnx INPUT.png OUTPUT.png WIDTH HEIGHT")
    main(*sys.argv[1:])
