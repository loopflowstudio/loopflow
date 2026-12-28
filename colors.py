from PIL import Image
import json,sys
from pathlib import Path
p=Path('.lf/scratch')/sys.argv[1]
for test in json.loads((p/'manifest.json').read_text()):
    for item in test['attachments']:
        name=item['suggestedHumanReadableName']
        if not ('selection-' in name or 'compiled-' in name):continue
        im=Image.open(p/item['exportedFileName']).convert('RGB')
        print(name,sorted(im.getcolors(5000000),reverse=True)[:15])
        im.thumbnail((345,750))
        im.save(p/(name+'.png'))
