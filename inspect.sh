set -e
for theme in "$@"; do
  dir=.lf/scratch/$theme
  [ -f "$dir/manifest.json" ] || continue
  for f in "$dir"/desktop-{portfolio*,brief-children*,work-wide*,work-narrow*}.png; do
    case "$f" in *narrow*) x=900;; *) x=1440;; esac
    sips --resampleWidth "$x" "$f" --out ".lf/scratch/points/$(basename "$f")" >/dev/null
  done
done
