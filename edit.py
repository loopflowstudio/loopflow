from pathlib import Path
def edit(path, old, new, n=1):
    p=Path('swift/'+path+'.swift')
    s=p.read_text()
    assert s.count(old)==n,(path,old,s.count(old))
    p.write_text(s.replace(old,new))
def before(path, old, new):
    edit(path,old,new+old)
