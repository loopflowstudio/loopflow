from collections import Counter
import subprocess as sp,re,json,pathlib
b,h="5a72a434032e081765e27322a1f3b20991c422d6","b185b55efddc395391d8bb66607612ed6c5c2a9e"
def read(r,p):return sp.check_output(['git','show',r+':'+p],text=True)
lf='rust/loopflow/src/lf/'
wire='rust/loopflow-execution/src/machine/wire.rs'
schema='tests/fixtures/dto/server_schema.json'
groups=['Read','Write','ServerOperation','MeasuredOperation']
def api(r):
 d=json.loads(read(r,schema));defs=d['$defs']; arms=[a for g in groups for a in defs[g]['oneOf']]
 keys=[a['properties']['kind']['const'] for a in arms]
 print(r[:10],d['x-min-revision'],d['x-revision'],len(defs),[len(defs[g]['oneOf']) for g in groups],len(set(keys)))
 for k in ['x-audience','x-subscribable','x-replay','x-effect']:print(k,Counter(a.get(k) for a in arms))
 refs=[set(re.findall(r'#/\$defs/([^"]+)',json.dumps(a))) for a in arms]
 shared=Counter(x for s in refs for x in s)
 print('direct definitions',len(shared),'shared by >=2 arms',sum(n>=2 for n in shared.values()))
 if r==h:
  c=read(h,'rust/loopflow/src/server/catalog.rs').split('const CATALOG:')[1].split('];')[0]
  cat=re.findall(r'\b(?:read|write|answer|change|row)\("([^"]+)"',c)
  print('catalog',len(cat),set(cat)^set(keys))
  for g,p in zip(groups,[lf+'commands/read.rs',lf+'commands/write.rs',wire,'rust/loopflow/src/server/wire.rs']):
   names=set(re.findall(r'#\[serde\(rename = "([^"]+)"',read(h,p)))
   print(g,'missing',set(a['properties']['kind']['const'] for a in defs[g]['oneOf'])-names)
 s=read(r,'rust/loopflow-storage/SCHEMA.md')
 print('inventory rows',len(re.findall(r'^- `',s,re.M)),s.count('leaving →'))
 cli=read(r,lf+'mod.rs');cmd=cli.split('pub enum Commands {')[1].split('\n}')[0]
 print('root total, hidden',len(re.findall('^    [A-Z]',cmd,re.M))-1,cmd.count('hide = true'))
 if r==h:
  src=cli+'\n'+read(h,lf+'commands/memory.rs')
  enums=re.findall(r'^.*?enum (\w*Commands?) \{(.*?)^\}',src,re.S|re.M)
  total=sum(len(re.findall(r'^    [A-Z]',e,re.M)) for _,e in enums)-2
  print('commands',total,'hidden explicitly',sum(len(re.findall(r'#\[command\([^\]]*?hide = true',e)) for _,e in enums),'aliases',len(re.findall(r'#\[command\([^\]]*?alias = ',src)))
  print('root longs',len(re.findall(r'#\[arg\([^\]]*?\blong\b',cli.split('pub struct Cli {')[1].split('\n}')[0])))
 return set(keys)
a=api(b);z=api(h);print('new,removed,common',len(z-a),len(a-z),len(a&z))
def walk(c):
 yield c
 for k in c['commands']:yield from walk(k)
cmds=list(walk(json.loads(pathlib.Path('.lf/scratch/help.json').read_text())['definition']))
print('help public',len(cmds)-1,'leaves',sum(not c['commands'] for c in cmds),'long flag placements',sum(bool(a['long']) and not a['global'] for c in cmds for a in c['arguments'])+3)
swift=read(h,'swift/Loopflow/Services/RegistryQuery.swift').splitlines()
for start,end in [(15,54),(159,196)]:
 print('Swift cases',sum(line.startswith("    case ") for line in swift[start-1:end]))
tags=set(re.findall(r'TaggedFields\("([\w.]+)"','\n'.join(swift[:278])))
print('Swift direct tags',len(tags),'absent from schema',tags-z)
for r in [b,h]:
 print('root options',len(re.findall(r'#\[arg\([^\]]*?\blong\b',read(r,lf+'mod.rs').split('pub struct Cli {')[1].split('\n}')[0])))
defs=json.loads(read(h,schema))['$defs']
ops={a['properties']['kind']['const']:a for g in groups for a in defs[g]['oneOf']}
for p in ['docs/server.md','rust/loopflow/src/server/README.md']:
 count=0
 for block in re.findall(r'```json\n(.*?)\n```',read(h,p),re.S):
  try: j=json.loads(block)
  except ValueError: continue
  if not isinstance(j,dict):continue
  j=j.get('operation',j)
  if not isinstance(j,dict) or j.get('kind') not in ops:continue
  a=ops[j['kind']]
  print('example',j['kind'],'required missing',set(a.get('required',[]))-set(j),'extra',set(j)-set(a['properties']))
  count+=1
 print(p,count)
