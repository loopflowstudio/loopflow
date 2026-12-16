set -eu
cd .lf/scratch/qa2
mkdir -p "$1"/views
uv run --no-project python - "$1" <<'PY'
from pathlib import Path
import sys,json,shutil
d=Path(sys.argv[1])
for case in json.loads((d/'manifest.json').read_text()):
    for a in case["attachments"]:
        name=a["suggestedHumanReadableName"].split('_')[0]
        if a["exportedFileName"].endswith('.png'):
            shutil.copyfile(d/a['exportedFileName'],d/'views'/f'{name}.png')
PY
