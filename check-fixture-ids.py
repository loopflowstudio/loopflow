from pathlib import Path
import re,collections
insert=re.compile(r'insert\s+(?:or\s+\w+\s+)?into\s+(\w+)\s*\(([^()]+)\)\s*values\s*',re.I)
values=re.compile(r"\s*,?\s*\(((?:[^()']|'(?:''|[^'])*'|\([^()]*\))*)\)")
counts=collections.Counter()
for folder in ('rust/loopflow-storage','rust/loopflow-execution'):
    for file in sorted(Path(folder).rglob('*')):
        if file.suffix not in ('.rs','.sql') or '/src/migrations/' in str(file): continue
        src=file.read_text()
        for m in insert.finditer(src):
            table,columns=m.groups()
            indexes=[(i,key) for i,key in enumerate(map(str.strip,columns.lower().split(','))) if key.endswith(('task_id','work_id')) or (table=='tasks' and key=='id')]
            if not indexes:continue
            pos=m.end()
            while row:=values.match(src,pos):
                pos=row.end()
                fields=re.findall(r"(?:[^,']|'(?:''|[^'])*')+",row[1])
                for i,key in indexes:
                    if i>=len(fields):continue
                    val=fields[i].strip()
                    counts['cells']+=1
                    if not val.startswith("'") or '{' in val:continue
                    counts['literal']+=1
                    if re.fullmatch(r"'(?:(?:repo|task|proj)_)?(?:[0-9a-f]{32}|[0-9a-f]{8}(?:-[0-9a-f]{4}){3}-[0-9a-f]{12})'",val,re.I):continue
                    print(file.name,src.count('\n',0,m.start())+1,table,key,val[:38])
print(counts)
