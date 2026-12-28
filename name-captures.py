import json,sys,os
os.chdir(sys.argv[1])
for t in json.load(open('manifest.json')):
    for a in t["attachments"]:
        n=a["suggestedHumanReadableName"].split('_')[0].replace(' ','-')
        if n.startswith('selection-'):
            os.symlink(a['exportedFileName'],n+'.png')
