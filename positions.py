from pathlib import Path
from PIL import Image
from itertools import groupby
base=Path("/private/tmp/qa549")
head=Path(".lf/scratch/screenshots/head")
for theme in ['Loopflow-Light','Loopflow-Dark','Terracotta']:
    color = Image.open(base / f"notice-sheet-{theme}.png").convert("RGB").getpixel((585,320))
    def extent(file):
        if not file.exists(): return None
        img = Image.open(file).convert("RGB")
        def is_border(y):
            return all(img.getpixel((x,y)) == color for x in range(img.width//2 - 135, img.width//2+136, 15))
        bars = [list(group) for yes, group in groupby(range(img.height),is_border) if yes]
        return [(bar[0],bar[-1]) for bar in bars if len(bar)>=2]
    for f in sorted(head.glob(f"*-{theme}.png")):
        if f.name.startswith(('mobile-review-list','mobile-review-own')): continue
        print(f.name, extent(base/f.name), extent(f))
