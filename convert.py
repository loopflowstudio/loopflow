from pathlib import Path
import re
for p in Path('rust').rglob('*.rs'):
 s=p.read_text()
 def change(m):
  v=m[1]
  if v.endswith(('id()', 'unwrap()')) or 'test_fixture::repository' in v: pass
  else:v='&'+v
  return 'WorkId::from('+v+')'
 t=re.sub(r'WorkId::parse\(([^;\n]*?)\.as_str\(\)\)(?:\s*\.unwrap\(\)|\?|\.ok\(\)\?|\.map_err\([^()]*\)\?|\s*\.expect\("[^"]*"\))',change,s)
 if t!=s:p.write_text(t)
