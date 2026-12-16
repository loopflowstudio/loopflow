from base64 import b64encode
from html import escape
from pathlib import Path

root=Path(__file__).resolve().parent
out=[]
def section(text):
    out.append(text)
def gallery(*items):
    figures=[]
    for name, caption in items:
        data=b64encode((root/(name+'.png')).read_bytes()).decode()
        figures.append(f'<div><img width="100%" alt="{escape(caption)}" src="data:image/png;base64,{data}"><p>{escape(caption)}</p></div>')
    section('<div class="lf-perspectives">'+''.join(figures)+'</div>')
def native(*items):
    gallery(*[('final/views/'+name, caption) for name,caption in items])
def evidence(*items):
    lines=[]
    for file, key in items:
        source=(root/(file+'.log')).read_text().splitlines()
        lines.append(next(line for line in source if key in line and ('passed' in line or 'CHILD POLICIES' in line)))
    section('<details><summary>Command output</summary><pre>'+escape('\n'.join(lines))+'</pre></details>')
section("""<h1>Mobile replies after a disconnect</h1>
<p><strong>Still open · device lock.</strong> Simulator omits the protection attribute even on a control write. Verify that recovery files cannot be read under lock and reopen after unlock on a disposable physical device in 591524. The phone tests here cover backup exclusion, cold recovery and deletion. No live account, Tailscale change, real message or provider was involved.</p>
<p>The debug bundle ran on a disposable iPhone SE. Paired screens used isolated native fixtures so writes could stall or lose an answer. Two clients raced on a private Machine running the rebuilt debug CLI over a local socket. Server-side deduplication after a Work move remains with Q5a. No cross-version install or live Desktop session was exercised.</p>
<h2>Complete and Undo</h2>
<p><strong>Fixed during QA.</strong> Opening a parent from Work and tapping Complete Work exposed an internal key when there was no tracker label. The prompt now names the Work. Copy Work ID keeps its original identifier. The touch run selected Move Children Up, tapped Undo during the stalled write, then returned to the list.</p>""")
gallery(('local-before-question','Before · an internal key replaced the Work title.'),('finaltouch-question','After · the title and three open children.'),('finaltouch-list','After Undo · Review a change is still open.'))
section("""<p>The original Undo notice covered bottom navigation. Lifting it just above the tabs covered Send. The final notice floats below the Work header in Chat and Companion. It can briefly cover a line of content. It leaves input, tabs and terminal geometry in place.</p>""")
gallery(('notice','Original · Undo crosses the tab labels.'),('local-after-notice','Discarded placement · Send is underneath.'),('finaltouch-notice','Final · neutral Undo below the header.'))
section("""<p>At phone width a long title hid the completion verb. The verb now comes first. The action keeps its touch target.</p>""")
gallery(('finalthemes/views/undo-dark','Loopflow Dark · long title in Chat.'),('finalthemes/views/undo-light','Loopflow Light · the action fits.'),('finalthemes/views/undo-clay','Terracotta · Work list during completion.'))
section("""<p>In the disconnect checks the first reply was dropped both before and after commit. The retry reused its request ID. Reopen waited for confirmation and used a different ID. Both the current preview and a fresh list ended open. A refused or uncertain Complete suppressed the dependent write.</p>""")
evidence(('finaltouch','CHILD POLICIES'),('final','testASwipedParent'),('final','testASwipedLeaf'),('final','testCompleteHides'),('swift','completeThenUndo'),('swift','refusedCompleteDrops'),('swift','unknownCompleteChecks'),('final','testARefusedComplete'))
section("""<h2>Send A, then type B</h2>
<p>A failed message stayed readable beside the next draft. Only an unconfirmed message offered Resend. Cold recovery, Retry and Dismiss sent nothing. Explicit Resend used the original request. Immediate and held sends both preserved later edits, including identical text and an attachment-only change.</p>""")
native(('failed-steer','A refusal offers Dismiss.'),('unconfirmed-steer','A lost receipt also offers Resend.'),('draft-after-dismiss','The edited next draft remains.'))
section("""<p>While Chat could not read its draft during wake, typing still worked. Hold and ⌘Return left the text alone. After Retry, the earlier text appeared below the new edit. The next deliberate Hold kept both.</p>""")
native(('hold-awaiting-draft','A storage warning and the editable message.'),('chat-resting','Resting Chat keeps two rows and has no receipt area.'))
evidence(('final','testHoldAndCommandReturn'),('swift','unreadableDraftKeeps'),('final','testRecoveredSteer'),('swift','rejectedSteerSurvives'),('swift','explicitResendAfterRelaunch'),('swift','preUpgradeSteer'))
section("""<h2>Checkpoint answers</h2>
<p>The private Machine refused an invalid option. Two concurrent valid writes then produced one acceptance and one matching winner. A fresh feed recovered the original stop after both responses were withheld. A stale tap left the next question waiting.</p>
<p>The native scenario used different choices to show the conflict. The phone chose Publish for review. A Session on studio recorded Keep open. The answer survived the last Waiting row leaving, a new generation and a covering sheet. It left disk once visible.</p>""")
native(('waiting-winner','Waiting after the final row leaves.'),('chat-winner','The next question has its own choices.'),('read-only-winner','The result after closing a sheet over read-only Chat.'))
evidence(('swift','phoneReadyReceives'),('swift','reconnectReadsWhileWrite'),('final','testWaitingRestores'),('final','testCoveredReadOnlyChat'),('final','testWorkWithoutSession'),('final','testChatKeepsOffscreen'))
section("""<h2>Terminal Reply</h2>
<p>Opening a sheet or closing the terminal with the writer stalled kept a local copy. A rejected enqueue left the field intact. Paste and Return entered the queue together. Only a later answered heartbeat on that attachment retired the covered copy. Reopening Work without a Session and dismissing the copy required no terminal connection.</p>""")
gallery(('final/views/offline-shell','Current capture · the original branch and Machine.'),('../qa/end','Earlier touch check on this branch · last line after scrolling.'),('../qa/dismiss','Earlier touch check · Dismiss leaves Work open.'))
evidence(('final','testOfflineWorkRestores'),('final','testOpeningSheetWhileReplyStalls'),('final','testReplyFieldKeepsRejectedText'),('swift','onlyAnAnsweredHeartbeat'),('swift','backpressureRestores'))
section("""<h2>First launch, resume and Forget Machine</h2>
<p>Empty address input disabled Continue. An invalid address stayed editable after Home and resume. In the isolated paired scenarios the control link dropped, cached text remained, and Retry restored live Chat. A failed deletion left the Keychain entry available for another attempt. Forget removed only that pairing. Late callbacks and pending retries could not recreate its files.</p>""")
gallery(('first','Fresh install on the SE.'),('invalid','Invalid address stays in the field.'),('resumed','After returning from Home.'))
evidence(('final','testControlLinkDrop'),('final','testForgetRetriesDeletion'),('final','testReplacementRetires'),('final','testStoppedFeedRestores'),('swift','aRejectedWelcome'))
section("""<h2>Rendering checks</h2>
<p>Inspected native captures and the shared Chat, checkpoint, Work rows and narrow Desktop PNGs in Loopflow Dark, Loopflow Light and Terracotta. Checked controls in Compact and Comfortable. The question leads, attribution stays secondary and resting input keeps its height. The shared captures used <code>uv run python scripts/loopflow-dev.py screenshots --skip-build</code> and <code>--catalog</code> after a two-job Swift build. Simulator logs included Ghostty’s home-directory diagnostic and view inspection warnings. They did not prevent the input checks or captures.</p>""")
evidence(('swift','restingComposerFits'),('shared','captureRequestedSnapshots'),('catalog-Terracotta','captureRequestedCatalog'))
(root.parent/'qa.page.html').write_text('\n'.join(out))
