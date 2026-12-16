from base64 import b64encode
from pathlib import Path
import subprocess
s=Path('.lf/scratch')
def gallery(group, captions):
    rows=[]
    for name,caption in captions:
        path=s/group/(name+'.png')
        data=b64encode(path.read_bytes()).decode()
        rows.append(f'<div><img width="100%" alt="{caption}" src="data:image/png;base64,{data}"><p>{caption}</p></div>')
    return '<div class="lf-perspectives">'+''.join(rows)+'</div>'
themes=['Loopflow Dark','Loopflow Light','Terracotta']
source=(s/'ship-template.html').read_text()
source=source.replace('@HEAD@',subprocess.check_output(['git','rev-parse','--short','HEAD'],text=True).strip())
source=source.replace('@RECOVERY@',gallery('qa2/shipreview/views',[
    ('chat-winner','The original answer sits above the next question.'),
    ('unconfirmed-steer','Resend belongs to the earlier message. The next draft stays editable.'),
    ('offline-shell','Chat shows the original shell reply without opening a terminal.')]))
source=source.replace('@PARENT@',gallery('qa2/reopenthemes/views',list(zip(['reopen-dark','reopen-light','reopen-clay'],themes))))
source=source.replace('@SHARED@',gallery('screenshots',[('mobile-checkpoint-compact-'+t.lower().replace(' ','-'),t) for t in themes]))
(s/'ship-review.page.html').write_text(source)
