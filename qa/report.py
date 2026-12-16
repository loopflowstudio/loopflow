from pathlib import Path
from base64 import b64encode
import html
import re
root = Path(__file__).resolve().parent
def photo(name, caption):
    data=b64encode((root/(name+'.png')).read_bytes()).decode()
    return f'<div><img width="100%" src="data:image/png;base64,{data}" alt="{html.escape(caption)}"><p>{caption}</p></div>'
def gallery(*items):
    return '<div class="lf-perspectives">'+''.join(photo(*item) for item in items)+'</div>'
def native(name, caption):
    return 'after/views/'+name, caption
def proof(*matches):
    out=[]
    for file, key in matches:
        lines=(root/file).read_text().splitlines()
        out.append(next(s for s in lines if key in s and ('passed' in s or '✓ Tap' in s)))
    return '<details><summary>Command output</summary><pre>'+html.escape('\n'.join(out))+'</pre></details>'
before=next((root/'before').glob('C224*.png')).relative_to(root).with_suffix('')
body="""<h1>Mobile replies after a disconnect</h1>
<p><strong>One display bug fixed.</strong> A long shell reply gave three lines to internal keys. Recovery now shows the matching branch and Machine. Checkpoint receipts also use names for the recorded Session and source Machine.</p>
<p><strong>Open evidence gap · device lock.</strong> The Simulator omits the file protection attribute even on a control write. Verification under lock and after unlock stays with the physical-device review in 591524. Backup exclusion, reopening and deletion were checked here.</p>
<h2>Terminal Reply</h2>
<p>The same long reply in Terracotta, before and after the label change. The phone retains the exact address on disk. It only names a branch when both the Machine and Workspace match. An unavailable title leaves the source generic.</p>"""
body+=gallery((str(before),'Before · synthetic keys displace the reply.'),native('offline-shell','After · the original branch and Machine fit on one line.'))
body+="""
<p>With the native view held open on a disposable iPhone SE, I swiped through the saved text, returned to the top and tapped Dismiss. The first two automation attempts missed the button after scrolling. The final run captured the visible button before tapping. A fresh read found no saved attempt and the terminal operation list stayed empty.</p>"""
body+=gallery(('end','The last line remains reachable.'),('top','Return to the visible action.'),('dismiss','After Dismiss the Work is still open.'))
body+="""<p>Closing the terminal with its writer stalled preserved one copy. Opening a sheet ended the link. A rejected enqueue left the field intact. Only an answered heartbeat covering that reply on the same attachment cleared the copy automatically.</p>"""
body+=proof(('gesture3.log','testOfflineWorkRestores'),('after.log','testOpeningSheetWhileReplyStalls'),('after.log','testReplyFieldKeepsRejectedText'),('swift.log','onlyAnAnsweredHeartbeat'))
body+="""<h2>The original question and its winner</h2>
<p>Two clients answered the same stop on a private Machine running the branch debug binary. One answer was accepted. The other returned the same winner. After dropping both responses, a new feed read that exact stop. The next question stayed open when the old choice was attempted again.</p>
<p>The native fixtures use different choices to make the result visible. The phone chose Publish for review. The recorded choice was Keep open. An empty Waiting list and a newer generation both retained the original question. A covering sheet kept the receipt on disk until it became visible in read-only Chat.</p>"""
body+=gallery(native('waiting-winner','Waiting after the final row leaves.'),native('chat-winner','The revised question has its own choices.'),native('read-only-winner','After closing the sheet, the result is readable in an ended Session.'))
body+=proof(('swift.log','phoneReadyReceives'),('after.log','testWaitingRestoresTheAnswer'),('after.log','testWorkWithoutSessionChecks'),('after.log','testCoveredReadOnlyChat'),('swift.log','reconnectReadsWhileWriteIsStalled'))
body+="""<h2>Send A, then type B</h2>
<p>A refusal kept the first message beside the next draft. Only unconfirmed delivery offered Resend. Restoring or dismissing the copy sent nothing. Explicit Resend reused the original request. Both immediate and held sends preserved later edits, including identical text and an attachment-only change.</p>"""
body+=gallery(native('failed-steer','A refused message offers Dismiss.'),native('unconfirmed-steer','A lost receipt also offers Resend.'),native('draft-after-dismiss','The edited draft remains while Chat reconnects.'))
body+=proof(('after.log','testRecoveredSteerShowsFullText'),('swift.log','rejectedSteerSurvives'),('swift.log','explicitResendAfterRelaunch'),('swift.log','unreadableDraftBlocks'))
body+="""<h2>Complete and Undo</h2>
<p>Dropping the reply before or after commit produced the same command sequence. The retry reused the first request. Reopen followed its answer. A delayed reading showing completed Work did not override Undo. A definite refusal dropped the dependent Reopen.</p>
<pre>Complete A → Complete A → Reopen B
Original list    open
Fresh list       open</pre>"""
body+=proof(('swift.log','completeThenUndo'),('swift.log','refusedCompleteDropsQueuedUndo'),('swift.log','unknownCompleteChecksWork'),('after.log','testARefusedCompleteReturns'))
body+="""<h2>First launch, return and Forget Machine</h2>
<p>On first launch the debug bundle disabled Continue for empty input. An invalid address stayed editable through Home and resume. With the isolated paired fixture a dropped link kept cached text and disabled Send. Retry restored the live transcript. A failed deletion preserved the Keychain entry for another attempt. Forget then cleared this pairing, left another pairing intact and prevented late callbacks from recreating the files.</p>"""
body+=gallery(('first','First launch on the SE.'),('invalid','Invalid address, before leaving the app.'),native('chat-resting','Resting Chat has no recovery controls.'))
body+=proof(('after.log','testControlLinkDropHasOneSentence'),('after.log','testForgetRetriesDeletion'),('after.log','testReplacementRetires'),('after.log','testStoppedFeedRestores'))
body+="""<h2>What the captures cover</h2>
<p>Inspected the shared Chat, checkpoint, Work rows and narrow Desktop renders from <code>uv run python scripts/loopflow-dev.py screenshots --skip-build</code> after a two-job debug build. Checked the control catalog in Compact and Comfortable for Loopflow Dark, Loopflow Light and Terracotta. The native captures show the phone’s controls. The transcript keeps the main space and the questions outrank source labels. The resting composer still fits two rows in both shared densities.</p>
<p>The debug app and gesture checks used one disposable Simulator, now deleted. Fault injection used native fixtures, with the real checkpoint race over a private local socket. No live pairing, physical phone, external provider, Desktop app or cross-version upgrade was exercised. Server-side steer deduplication remains with Q5a. Ghostty emitted its existing Simulator home-directory diagnostic while initializing. The terminal rendered and the input checks completed.</p>"""
body+=proof(('swift.log','restingComposerFits'),('shared.log','captureRequestedSnapshots'),('catalog-Terracotta.log','captureRequestedCatalog'))
(root.parent/'qa.page.html').write_text(body)
