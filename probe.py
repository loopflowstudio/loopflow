import pathlib, re
def rgb(h): h=h.lstrip('#'); return [int(h[i:i+2],16)/255 for i in (0,2,4)]
def lum(c):
    c=[x/12.92 if x<=0.04045 else ((x+0.055)/1.055)**2.4 for x in c]; return c[0]*.2126+c[1]*.7152+c[2]*.0722
def con(a,b):
    a,b=lum(a),lum(b); return (max(a,b)+.05)/(min(a,b)+.05)
def mix(a,b,t): return [round((x*(1-t)+y*t)*255)/255 for x,y in zip(a,b)]
rows=[]
for f in sorted(pathlib.Path('swift/LoopflowDesign/Themes/Catalogue').iterdir()):
    k={}
    for line in f.read_text().splitlines():
        m=re.match(r'loopflow-([\w-]+) = (\S+)',line)
        if m: k[m[1]]=m[2]
    dark=k['appearance']=='dark'
    g={n:rgb(k[n]) for n in ['desk','background','surface','surface-muted','surface-element','text','text-secondary','text-tertiary','selection-fill']}
    op=float(k['selection-opacity'])
    stage=g['background'] if dark else g['surface']
    unf=mix(stage,g['desk'],.5)
    sel={n:mix(b,g['selection-fill'],op) for n,b in [('desk',g['desk']),('stage',stage),('unf',unf)]}
    hov={n:mix(b,g['selection-fill'],op/2) for n,b in [('desk',g['desk']),('stage',stage),('unf',unf)]}
    flo={n:mix(g[n],g['selection-fill'],op) for n in ['surface','surface-muted','surface-element','background']}
    t3,t2=g['text-tertiary'],g['text-secondary']
    rows.append((f.name, min(con(t3,s) for s in sel.values()), min(con(t3,s) for s in hov.values()),
                 min(con(t2,s) for s in sel.values()), min(con(t2,s) for s in flo.values()), min(con(g['text'],s) for s in flo.values()), con(t2,t3)))
print(f"{'theme':18} t3/sel t3/hov t2/sel t2/float t1/float t2:t3")
for r in rows: print(f"{r[0]:18} "+"  ".join(f"{x:5.2f}" for x in r[1:]))
print('t3/sel <4.5:',sum(r[1]<4.5 for r in rows),'min',min(r[1] for r in rows))
print('t3/hov <4.5:',sum(r[2]<4.5 for r in rows),'min',min(r[2] for r in rows))
print('t2/float <4.5:',sum(r[4]<4.5 for r in rows),'min',min(r[4] for r in rows))
print()
for name in ['Loopflow Dark','Fjord']:
    k={}
    for line in pathlib.Path('swift/LoopflowDesign/Themes/Catalogue',name).read_text().splitlines():
        m=re.match(r'loopflow-([\w-]+) = (\S+)',line)
        if m: k[m[1]]=m[2]
    for n in ['background','surface','surface-muted','surface-element']:
        s=mix(rgb(k[n]),rgb(k['selection-fill']),float(k['selection-opacity']))
        print(name,n,round(con(rgb(k['text-secondary']),s),2))
