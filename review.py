from pathlib import Path
from html import escape as e
import subprocess as sp,sys
S=Path('.lf/scratch')
B='5a72a434032e081765e27322a1f3b20991c422d6'
H='b185b55efddc395391d8bb66607612ed6c5c2a9e'
assert sp.check_output(['git','rev-parse','HEAD'],text=True).strip()==H
assert not sp.call(['git','diff','--quiet',H,'--'])
L='rust/loopflow/src/lf/'
R='rust/loopflow/src/server/'
C='rust/loopflow-model/src/contract/'
E='rust/loopflow-execution/src/'
D='rust/loopflow-storage/src/'
M=D+'migrations/'
Q=D+'sqlite/'
A='swift/Loopflow/'
F=A+'Services/'
W='swift/LoopflowMac/Work/'
I='swift/LoopflowiOS/'
U='swift/LoopflowMobile/'
T=A+'Models/Contract/'
schema='rust/loopflow-storage/SCHEMA.md'
cli=L+'mod.rs'
read=L+'commands/read.rs'
write=L+'commands/write.rs'
wire=E+'machine/wire.rs'
def file(p,n,old=False,inline=True):
 attr=' rev="base"' if old else (' changes="inline"' if inline else '')
 return f'<lf-file path="{p}" lines="{n}"{attr}></lf-file>'
def x(label,p,n):return label,file(p,n)
def prev(label,p,n):return label,file(p,n,True)
def pair(label,p,n,q,m):
 return label,'<lf-component name="before-after"><slot name="before">'+file(p,n,True)+'</slot><slot name="after">'+file(q,m)+'</slot></lf-component>'
views={}
def view(id,title,tiers,edges):
 global nodes
 nodes={}
 views[id]=(title,tiers.split('/'),edges.split(),nodes)
def node(k,title,line,desc,delta,kicker,*tabs):
 nodes[k]=(title,line,desc,delta,kicker,tabs)
view('api','CLI & server','legacy cli/wire/catalog pages/reads writes','legacy-cli- cli-wire~ wire-catalog+ pages-catalog+ catalog-reads~ catalog-writes~')
node('legacy','Old spellings','Compatibility table','The one-release table mapped old paths to canonical commands. The current parser keeps selected Clap aliases and exact hidden callbacks.', '-−1 table','',prev('Moved',L+'aliases.rs','8-16'),prev('Owners',cli,'470-485'))
node('cli','Command tree','Commands and shortcuts','20 visible roots include Work, Run, Flow, Skill and Workspace delivery. Navigation first tries exact commands, then resolves eligible descendants. Hidden work checkout also has a reserved root spelling. The release notes incorrectly promise work reply.', '~−3 visible','121 public paths',pair('Owners',cli,'470-476',cli,'637-648'),x('Root flags',cli,'37-55'),x('Answer',cli,'1865-1879'),x('Flow',cli,'1337-1348'))
node('wire','Machine protocol','CLI and Swift clients','The CLI also has local reads and install commands. Server clients agree on 36 before sending a request. Desktop and Mobile share the Swift revision. The tag spoke 10 through 15.', '~15 → 36','118 kinds',x('Envelope',R+'wire.rs','9-20'),x('Rust',wire,'22-24'),x('Swift',F+'ServerProtocol.swift','3-9'),x('Hello',wire,'130-145'))
node('catalog','Admission','Callers, routing and retry','One row per operation limits carriers, names the executing Machine and defines retry semantics. Audience governs visibility. Measured calls inherit the wrapped policy. A peer does not implicitly own the Work.', '+one catalog','100 public',x('Policy',R+'catalog.rs','117-128'),x('Routing',R+'catalog.rs','100-115'),x('Replay',R+'catalog.rs','59-69'),x('Callers',R+'catalog.rs','19-30'))
node('pages','Review pages','Browser actions','A loopback grant binds bytes and declared actions. Work checks use repository membership. Memory actions compare the directory and later resolve note ownership separately.', '+page grants','',x('Grant',R+'loopback.rs','126-130'),x('Manifest',R+'page_grant.rs','16-34'),x('Memory',write,'243-248'))
node('reads','Reads','Trees and streams','work.ls returns saved planning. machines.state supplies execution. Run show and list are requests. Both the local inventory and the tree are called lf work ls, with different JSON outside a repository.', '~−2 arms','47 read arms',pair('List',read,'324-331',read,'228-237'),x('Swift',F+'RegistryQuery.swift','15-27'),x('Work tree',C+'work.rs','10-15'))
node('writes','Writes','Results and receipts','The 40 shared writes include Run admission and checkpoint reply. Server operations add writes such as opening Sessions. Request IDs for creation, stop identity and cached answers have different lifetimes.', '~−18 arms','40 write arms',x('Reply',write,'284-301'),x('Swift',F+'RegistryQuery.swift','169-181'),x('Receipt',Q+'command_answers.rs','9-20'),x('Attend',M+'work_attend_receipts.sql','1-8'))
view('work','Work & execution','oldwork work/space run/session stop','oldwork-work- work-space+ work-run+ space-session~ run-session+ run-stop+')
node('oldwork','Task graph','Replaced ownership','The old Task graph and checkout served the single Task path. Some legacy rows still exist for the staged migration. Removed here means retired from active ownership.', '-writer retired','',prev('Task graph',schema,'15-15'),prev('Checkout',schema,'32-32'),prev('Graph',schema,'10-11'))
node('work','Work tree','Plan and execution','One parent tree supplies identity, rank, end and optional repository, tracker, document and chat bindings. Each Machine separately reports attendance and Run state. A missing peer cannot establish that a Run stopped.', '+typed Work','4 statuses',pair('Work',schema,'46-46',C+'work.rs','21-40'),x('Swift',T+'WorkContract.swift','23-34'),x('Execution',C+'machine_state.rs','56-74'),x('Statuses',C+'machine_state.rs','77-85'))
node('space','Workspace','Checkout and delivery','A Machine owns the Git path, branch, base and stack. A Work can have several Workspaces. PR landing and CI incidents belong to those slots. Check the recorded head before settling delivery.', '+Workspace IDs','',pair('Placement',schema,'32-32',C+'workspace.rs','18-40'),x('Delivery',C+'workspace.rs','44-65'),x('Storage',schema,'65-65'))
node('run','Flow and Run','Admission and recovery','A creation ID names the admission across disconnects. Attempts carry a compiled Flow and steps. A running process and an integrated change are different facts.', '+admission ID','',pair('Admission',write,'237-245',C+'run.rs','12-25'),pair('Attempts',schema,'10-11',schema,'12-13'),x('Position',C+'run.rs','85-101'))
node('session','Session','Conversation and input','Session identity outlives terminal attachment. The provider thread is claimed separately. The saved primary can remain after a terminal exits. Usage and continuity are distinct from liveness.', '~+thread claims','',pair('Storage',schema,'100-100',schema,'120-125'),x('Binding',C+'session.rs','13-26'),x('Status',C+'session.rs','41-47'),x('Draft',C+'session_continuity.rs','11-26'))
node('stop','Checkpoint','Question and winner','A Run step and generation identify the decision. The wire permits null generation to address the current stop. Swift sends an exact generation. Reopening allocates a fresh stop and ambiguous historical shortcuts fail closed.', '+generation','',x('Reply',C+'run.rs','193-209'),x('Swift',T+'RunContract.swift','473-481'),x('Address',F+'CheckpointReply.swift','4-14'),x('History',M+'fresh_reopened_checkpoint_generation.sql','1-6'))
view('desktop','Desktop','dashboard actions/places/window waiting/companion','dashboard-actions- actions-places+ places-window+ places-waiting+ window-companion+')
node('dashboard','Dashboard','Former command registry','DesktopActions.swift, the Dashboard and the desktop command group were retired. Old menu counts do not measure the Work window.', '-registry retired','',prev('Action','swift/LoopflowMac/DesktopActions.swift','194-202'),prev('CLI',cli,'541-544'))
node('actions','Work actions','Keyboard, menu, palette','The key monitor uses all 27 bindings. Go omits reverse cycling and has 15. The palette removes Search and adds two triage actions for 16 candidates before enablement. Sidebar numbers are keyboard-only here.', '+WorkAction','27 bindings',pair('Action','swift/LoopflowMac/DesktopActions.swift','194-202',W+'WorkActions.swift','6-10'),x('Groups',W+'WorkActions.swift','69-73'),x('Palette',W+'WorkPalette.swift','10-20'))
node('places','Navigation','All Work and detail','One history address selects All Work, Work, Workspace or Session. File and review links can select a target inside it. The Settings window has seven pane identifiers.', '+typed places','4 places',x('Place',A+'Models/ViewAddress.swift','13-17'),x('Target',A+'Models/ViewAddress.swift','62-69'),x('Settings','swift/LoopflowMac/Views/SettingsWindow.swift','5-12'))
node('window','Work window','Cached tree and live fleet','WorkStore joins work.ls with machines.state, overlays pending attendance, and retains visits and composers. Cache, action echo, drawing and server confirmation measure different parts of an interaction.', '+fleet projection','15 draw paths',x('Projection',W+'WorkStore.swift','25-36'),x('Panes',W+'WorkCanvasHost.swift','5-8'),x('Swift DTO',T+'MachineState.swift','64-76'))
node('waiting','Waiting','Stops and landing','Next Waiting Work can visit a question or landing. A reply uses the reporting Machine. The dock can hold an answer while offline. The terminal program status does not select Waiting.', '+landing items','2 item types',x('Inbox',W+'WorkTreeProjection.swift','4-11'),x('Dock',W+'WorkCheckpointDock.swift','5-9'),x('Reply state',F+'CheckpointReply.swift','44-50'))
node('companion','Companion','Inspect the checkout','Brief, Changes, Files, Workflow and Pages share a mode enum. Shell has its own dock. Multiple matching checkouts require a destination decision.', '+5 modes','5 modes',x('Modes',A+'Design/CompanionMode.swift','1-3'),x('Resolution',W+'WorkCompanionStore.swift','43-51'))
view('mobile','Mobile','identity/panes deck/chat inbox/terminal pending','identity-deck~ panes-deck- deck-chat+ deck-inbox+ chat-terminal~ deck-pending~')
node('identity','Pairing','Machine and device','A scan saves the endpoint and Machine ID. Replacing the endpoint checks the original identity. Default admission accepts another untagged device of the same Tailscale owner. This policy predates the rewrite.', '','',x('Saved',U+'MachineConnection.swift','5-9'),x('Owner',E+'machine/mobile.rs','4-19'))
node('panes','Task panes','Earlier phone navigation','The former Task pane picker exposed Session, Files, Changes and Shell. Mobile now keeps the selected Work while sliding between panels.', '-picker retired','',prev('Picker',I+'TaskWorkspaceView.swift','37-40'))
node('deck','Phone deck','Waiting, Work and inspection','Waiting and Work share the list panel. A selected Work with a primary Session opens Chat, otherwise Companion. Five modes plus Shell and seven sheet destinations cover inspection. Overview opens Sessions separately.', '+Waiting home','3 panels',pair('Panels',I+'TaskWorkspaceView.swift','37-38',U+'MobilePanelDeck.swift','8-19'),x('Sheets',U+'MobileSheetStack.swift','7-16'),x('Tools',I+'MobileDeckView.swift','8-10'))
node('chat','Chat','Reconnect and drafts','The control connection reopens independently of terminals. A transcript follows Work or a Machine. A saved draft revision and the pending send ID protect different things. Test typing a second draft while the first is unresolved.', '+continuity','',x('Route',U+'SessionTranscriptStream.swift','6-12'),x('Draft',C+'session_continuity.rs','16-26'),x('Link',U+'RemoteMobileClient.swift','17-27'))
node('inbox','Mobile replies','Exact stop, local receipt','Waiting detail and the Work Chat fallback share ReadyCheckpointView. Session Chat also submits the same operation. It owns local reply state, so losing the view can hide an unresolved outcome even when the server chose one winner.', '+reply card','3 placements',x('Card',I+'MobileReadyView.swift','153-158'),x('Address',F+'CheckpointReply.swift','5-14'),x('Feed',U+'MobileReadyFeed.swift','8-14'))
node('terminal','Terminal','Live input and Shell','A separate attachment carries raw bytes and size changes. Closing cancels the writer. An input accepted into a local queue can still be absent from the remote terminal.', '~+Chat switch','2 targets',x('Targets',U+'TerminalLink.swift','16-19'),x('State',U+'TerminalLink.swift','33-36'),x('Carrier',U+'RemoteMobileClient.swift','5-11'))
node('pending','Pending edits','Undo and retry','Optimistic writes wait for a planning revision. Each request has its own retry task. A matching revision cannot guarantee the order of Complete and Undo after a blip.', '~planning fence','',x('Requests',F+'PendingChanges.swift','8-22'),x('Link',F+'PendingChanges.swift','42-53'))
view('sync','Machines & sync','owner fleet/move hub/rental tracker/','owner-move~ owner-hub~ fleet-hub~ move-rental~ hub-tracker~')
node('owner','Ownership','Claim and route','Stable Work and Machine IDs join tracker and local facts. Claims route to the Hub. An observed owner and a local primary reservation have different scopes. Source and destination need a common move identity.', '~Work routes','',x('Facts',Q+'task_ownership.rs','394-402'),x('Owner',C+'work.rs','97-106'))
node('fleet','Offline reads','Freshness and spend','The fleet returns a timestamped cache or an unreachable reason when live facts fail. Usage marks incomplete prices. Check Skill totals separately because a Work spend row carries its own sync time.', '+typed readings','3 states',x('Reading',C+'system.rs','23-36'),x('Per Machine',C+'work.rs','191-206'),x('Totals',C+'usage.rs','31-45'))
node('move','Work move','Packet and receipt','The packet joins the claim, stopped Run, Session, checkout and pending steers. Arrival is keyed by move ID. The selector still asks only for direct Task steers.', '~+move ID','',pair('Transfer',E+'ops/human_session/moves.rs','72-83',E+'ops/work_move/packet.rs','83-102'),x('Receipt',Q+'work_moves.rs','47-61'),x('Instruction',D+'steer.rs','39-47'))
node('hub','Plan exchange','One sequence per page','Bootstrapped spokes usually send before pulling. The Hub stores the last receipt by channel and sender. A cleared page can be restaged under a fresh sequence. Compare actual lifecycle fields after idle sync.', '~v1 → v4','',pair('Upload','rust/loopflow-model/src/plan.rs','13-20','rust/loopflow-model/src/plan.rs','79-86'),x('Queue',schema,'85-92'),x('Carrier',Q+'plan_carriers.rs','121-135'),x('Status',C+'system.rs','80-93'))
node('rental','Rental return','Last copy of a checkout','A due or explicitly ended rental relies on the unpushed list. The final transfer names a commit and includes scratch. It has no payload for ordinary working tree edits.', '~Work handoff','',x('Decision',D+'rental.rs','825-844'),x('Checkout',E+'ops/work_move/packet.rs','147-156'))
node('tracker','Tracker delivery','Linked issue effects','Linear and Asana share durable planning actions. A successful plan receipt alone cannot confirm an enqueue, a provider write or comment identity. Follow the linked issue through readback.', '~Work links','2 providers',x('Connectors',E+'ops/tracker.rs','319-325'),x('Links',schema,'33-33'),x('Queue',schema,'54-54'))
view('upgrade','Release & stores','package/switch/ledger rollback/settings','package-switch~ switch-ledger~ switch-rollback+ ledger-settings~')
node('package','Packages','CI and signed artifacts','Main Packages pins the successful push revision. The reusable workflow builds the binary and signs, notarizes and checks the DMG. The release path supplies a tag. The installed iPhone build needs its own version check.', '~package job','',x('Inputs','.github/workflows/package-build.yml','1-11'),x('Trigger','.github/workflows/main-packages.yml','6-11'))
node('switch','Install switch','Activation and boot','The receipt records advancement and activation separately. Epoch fencing protects participating servers. At this revision a migrated boot starts recovery and sync without a verification hold.', '~+server fence','6 phases',x('Receipt',E+'installation.rs','401-420'),x('Phases',E+'installation.rs','321-336'),x('Server',E+'installation.rs','377-382'))
node('ledger','State ledger','Writer compatibility','A migration names the minimum reader only when marked. The 22 new SQL files have no such markers. Old binaries can ignore floors entirely. Trigger and table retirement must wait for writer exclusion.', '~+22 files','134 inventory rows',x('Catalog',D+'migration_catalog.rs','75-84'),x('Provenance',D+'migration_runner.rs','33-41'),x('Partition',M+'work_modalities_and_sync_channel.sql','1-6'),x('Epoch',M+'plan_sync_epoch.sql','1-8'))
node('rollback','Restore point','State, history and install','A sealed bundle on each Machine includes both stores, installation trees, launch entries and the prior hold. The automated migration clone alone cannot recover the pair.', '+paired restore','9 members',x('Members','scripts/cutover_rollback.py','24-39'))
node('settings','Settings','Precedence and editing','The Work tree, repository defaults and personal files contribute to effective settings. Shared YAML remains readable. Personal edits use checked destinations. Verify malformed routing separately from saved overrides.', '~personal edits','5 destinations',x('Targets',E+'config/files.rs','83-105'),x('Edit boundary',E+'config/files.rs','108-119'),x('Source',C+'system.rs','40-57'))
def button(target,label):return f'<button type="button" data-show="{target}">{e(label)}</button>'
def tabs(group,items):
 if len(items)==1:return items[0][1]
 return '<div class="lf-tabs">'+''.join(button(f'{group}:t{i}',title) for i,(title,_) in enumerate(items))+'</div>\n'+''.join(f'<div data-panel="{group}:t{i}">{excerpt}</div>\n' for i,(_,excerpt) in enumerate(items))
def build(topics):
 out=['<h1>Loopflow · Release map</h1>', '<div class="lf-tabs">'+button('delta:on','Since v0.16.1')+button('delta:off','Current contracts')+'</div>',
 '<p data-panel="delta:on">5a72a43403 → b185b55efd · 102 commits · 1,923 files. Select a node to inspect its contract. Removed nodes show the former owner.</p>',
 '<p data-panel="delta:off">b185b55efd · 121 public command paths · 118 server operations · 27 Work shortcuts · 3 phone panels.</p>',
 '<div class="lf-tabs">'+''.join(button('view:'+v,title) for v,(title,*_) in views.items())+'</div>']
 marks={'+':'added','-':'removed','~':'changed'}
 for v,(title,tiers,edges,ns) in views.items():
  out.append(f'<section data-panel="view:{v}"><div class="lf-split"><div class="lf-sticky"><lf-map group="{v}">')
  for k,(name,line,desc,d,kick,items) in sorted(ns.items(),key=lambda item:item[1][3].startswith("-")):
   attrs=f' diff="{marks[d[0]]}" delta="{e(d[1:])}"' if d else ''
   if kick:attrs+=f' kicker="{e(kick)}"'
   out.append(f'<lf-node key="{k}" title="{e(name)}"{attrs}>{e(line)}</lf-node>')
  for t in tiers:
   if t:out.append(f'<lf-tier>{t}</lf-tier>')
  for edge in edges:
   a,b=edge[:-1].split('-')
   out.append(f'<lf-edge from="{a}" to="{b}" diff="{marks[edge[-1]]}"/>')
  out.append('</lf-map></div><div class="lf-pane">')
  for k,(name,line,desc,d,kick,items) in sorted(ns.items(),key=lambda item:item[1][3].startswith("-")):
   out.append(f'<section data-panel="{v}:{k}"><h2>{e(name)}</h2><p>{e(desc)}</p>')
   links=[f'<li><a href="tech-topics.html#topic:{i}">{i}. {e(t[0])}</a></li>' for i,t in enumerate(topics,1) if k in t[1].split()]
   if links:out.append('<ul class="lf-topic-links">'+''.join(links)+'</ul>')
   refs={'reads':('desktop','window','See the Desktop join'),'wire':('mobile','identity','Check the phone identity'),'stop':('mobile','inbox','Follow a Mobile answer'),'move':('work','run','Check admission identity'),'hub':('upgrade','ledger','Inspect the migration boundary'),'pending':('api','writes','Compare receipt lifetimes'),'actions':('desktop','places','Follow a shortcut'),'switch':('sync','hub','Inspect queued edits')}
   if k in refs:
    dest,key,label=refs[k]
    out.append('<p>'+button('view:'+dest+' '+dest+':'+key,label)+'</p>')
   out.append(tabs('src'+k,items)+'</section>')
  out.append('</div></div></section>')
 (S/'tech-map.page.html').write_text('\n'.join(out))
if len(sys.argv)==1:build([])
topics=[]
def topic(title,keys,priority,heading,story,advice,verify,options,*evidence):
 topics.append((title,keys,priority,heading,story,advice,verify,options,evidence))
def proof(name,path,lines):return name,file(path,lines,inline=False)
topic('First boot','switch ledger rollback package wire','Block Step 6 · a7874d / #2192',
 'Keep both Machines quiet through verification',
 'A clean install can start recovery and Plan sync before anyone checks the migrated stores. These effects can leave the Machine. A restore cannot recall a tracker edit. The server fence checks participating executables during a switch. The tag also has direct SQLite clients that accept an extended ledger.',
 'Require the verification hold plus the writer inventory on both Machines. #2196 checks minimum readers on marked migrations. None of the 22 additions carries a breaks or expand marker. #2187 supplies the paired restore. The runbook already requires #2192, outside this commit.',
 'Freeze simulated schedules. Interrupt after SQLite advance and before selection commit. Cold-start twice under hold, require zero recovery, sync and external writes, compare both stores, then restore both Machines including WAL handling. Pair the CLI, signed app, servers and Mobile at 36.',
 [('Require held boot','Allows inspection before any worker starts. Requires the integrated hold and two verified bundles.'),('Defer rollover','Keep both Machines on the prior stack if either side lacks exclusion or restore proof.')],
 proof('Startup',R+'service.rs','390-399'),proof('Runbook','docs/dev/cutover-writers.md','124-128'),proof('Reader gate',D+'migration_runner.rs','1075-1089'),prev('Tag reader',D+'migration_runner.rs','1259-1269'),proof('Selection',E+'installation.rs','1119-1131'),proof('Restore','scripts/cutover_rollback.py','24-39'))
topic('Hub convergence','hub fleet ledger owner','Block affected upgrades · 8655ab / #2195',
 'Protect accepted edits when channels or page identities change',
 'A spoke sends title A. The Hub commits it, the reply is lost, and a Hub edit sets B. Upgrading a bootstrapped v1 spoke through the tree migration clears the frozen page while retaining field intent. Restaging can send A under a fresh sequence before pulling B. The old receipt cannot match. The v2 transition also clears pages. The v3 to v4 step preserves them.',
 'Require a per-channel comparison before upgrading. Reconcile every outstanding page before crossing a clearing migration, or preserve its identity. Separately, #2195 proposes offline repair of divergent repository IDs. An empty queue previously coincided with lost abandonments. No live elections were made.',
 'Drop an acknowledgement, change the title on the Hub, upgrade the pair and require B with no duplicated tracker edit. Repeat with a refusal and a newer local edit. For Personal, Loopflow and Manabot compare parent, end reason, URL and comment time after an unrelated edit and an idle round.',
 [('Reconcile before upgrade','Use the existing zero-unsent guidance plus explicit page and receipt comparison. Defer ambiguous channels.'),('Translate pending receipts','Support disconnected upgrades by preserving pending identity and refusals. Requires migration and recovery coverage.')],
 proof('v1 pages',M+'unify_work_tree.sql','634-642'),proof('v2 intent',M+'personal_root_key_settings_usage_rollups.sql','497-512'),proof('v3 retained',M+'usage_routing.sql','25-27'),proof('Restage',Q+'plan_carriers.rs','773-785'),proof('Hub receipt',Q+'plan_carriers.rs','1061-1079'),proof('Order',R+'plan_sync.rs','807-822'),proof('Upgrade note','release/unreleased/personal-root-and-config-precedence.md','1-5'))
topic('Rental return','rental space','Block unattended deletion where exposed · no linked fix found',
 'Refuse return when a linked checkout holds the only copy',
 'A clean main clone can have a dirty linked Workspace. The holdings probe walks the main directories under ~/src and considers only their HEADs. An explicit end or soft deadline bypasses the ordinary busy check. The final copy enumerates worktrees for scratch, but a commit hash and notes cannot reconstruct an ordinary uncommitted file.',
 'Make the refusal inspect each managed and linked worktree, including local-only commits. Treat an incomplete inventory as unknown. Keep the existing explicit discard decision separate. This probe predates the rewrite.',
 'Use a disposable rental with a clean main clone. Leave a dirty linked Workspace, then a clean branch with a local-only commit. Check explicit and deadline paths decline unforced deletion, even if Session and scratch export succeeds.',
 [('Check every checkout','Preserves automatic return when evidence is complete. More remote reads.'),('Suspend automatic return','Protects unverified rentals at the cost of continued billing. Explicit end still needs the same check.')],
 proof('Probe',E+'rental/recovery.rs','492-501'),proof('Decision',D+'rental.rs','853-881'),proof('Default path',E+'ops/workspace.rs','705-714'),proof('Last copy',E+'rental/recovery.rs','382-396'),proof('Payload',E+'ops/work_move/packet.rs','597-613'))
topic('Move and recovery','move owner run session','Block affected moves · 048865 / #2198',
 'Carry unread instructions and resume a moved Run only once',
 'A Session sees a direct steer and an inherited Wave steer. The packet queries only p.task_id. The paired rehearsal lost the inherited instruction on arrival. A move receipt prevents a completed import from applying twice, but the target writes metadata before the receipt. Continuation is selected from the original stopped packet.',
 'Integrate the ancestor fix and retain the source identity of each instruction. Verify movement with a stopped Run and one owner. Treat a second continuation or rewound cursor as a hypothesis until reproduced. Local primary uniqueness alone cannot settle a partition between Machines.',
 'Run scenario 21 end to end with direct, Wave and repository steers, one already consumed. Interrupt between placement and receipt. Drop the arrival answer after the target advances, then repeat. Require one unread delivery each, one primary and no rewind.',
 [('Transfer unread scope','Carry deduplicated ancestor instructions and fence continuation by move and current Run.'),('Restrict moves','Keep affected Work on the source until pending input is accounted for. Reduces placement flexibility.')],
 proof('Packet',E+'ops/work_move/packet.rs','328-334'),proof('Selector',Q+'steers.rs','833-842'),proof('Arrival',E+'ops/work_move/packet.rs','736-756'),proof('Resume',E+'ops/work_move.rs','289-301'),proof('Claim',Q+'task_ownership.rs','158-174'))
topic('Write replay','catalog writes chat window','High · verify before promising safe retries',
 'Give a steer one durable identity across a lost reply',
 'steer.send can save a fresh UUID before command_answers records the result. A crash in between or a resend after the one-day cache expires can duplicate the instruction. The peer pool also retries a disconnected pooled write even with no key. Fresh pipes avoid that second send. work.attend already records a stronger receipt.',
 'Persist a scoped request identity with the steer and reconcile by that identity. Until then, avoid automatic replay of ambiguous writes without durable evidence. Desktop bounds retry time but clears an unchanged draft after an unconfirmed result. Mobile persists unresolved sends longer.',
 'Disconnect after commit and before recording the answer. Count saved steers through direct and forwarded retries, with and without a key, and after expiry. Include a second draft typed before a rejection.',
 [('Atomic receipt','Deduplicates across crashes. Requires an agreed retention horizon and conflict handling.'),('Report uncertainty','Stop ambiguous automatic retries and retain the text for inspection. More manual reconciliation.')],
 proof('Commit',Q+'steers.rs','954-968'),proof('Write first',R+'answers.rs','117-124'),proof('Then record',R+'answers.rs','130-143'),proof('Lifetime',Q+'command_answers.rs','9-16'),proof('Peer retry',R+'peers.rs','184-199'),proof('Desktop',W+'WorkSessionComposerView.swift','123-139'),proof('Phone',U+'SessionTranscriptStream.swift','391-409'))
topic('Tracker writes','tracker hub settings','High · linked repository delivery',
 'Separate a missing tracker from an unreadable configuration',
 'When a Hub receives an edit to a linked issue, a configuration read error becomes None. The receiving transaction can record the upload while the change misses the tracker queue. Retrying the same sequence reads the old receipt. Backfilling unbound creations does not repair a missed title on an existing issue.',
 'Resolve tracker authority before acknowledging linked edits. Keep a deliberately unconfigured repository usable. Asana also treats equal visible comment text as one delivery. Verify comment identity separately from field edits.',
 'Break configuration on the receiving Hub, send a linked title, then restore it. Require one queued change and one provider effect. Compare two equal comments and a lost response using fixture Linear and Asana clients.',
 [('Refuse the affected upload','Preserves the pending page until configuration recovers. Other fields on that page wait.'),('Persist deferred effects','Accept planning and retain a durable provider obligation. Adds reconciliation work.')],
 proof('Lookup',E+'ops/tracker.rs','126-144'),proof('Apply',R+'plan_sync.rs','946-961'),proof('Queue',Q+'work_records.rs','875-883'),proof('Drain',E+'ops/tracker/drain.rs','92-102'),proof('Asana',E+'asana/mod.rs','318-331'))
topic('Mobile reconnect','terminal inbox pending stop waiting chat','High · device verification needed',
 'Retain uncertain input and receipts when the phone disconnects',
 'Terminal Send clears its draft before separate paste and Return writes drain. Backgrounding or opening a sheet closes the writer. In the no-stream Chat fallback, a disconnect removes the view that owns the checkpoint receipt. Complete and Undo start independent retry loops that can arrive in reverse order.',
 'Keep an uncertain terminal copy for inspection without automatic replay. Retain unresolved checkpoint targets above the view and read the exact outcome on reconnect. Serialize dependent edits. Desktop keeps replies by Work. Both Swift clients pin the Machine, step and generation, and SQLite rechecks the winner.',
 'Stall each terminal write then background. Disconnect after a committed answer, remount, race another device and reopen the Work. Require a visible winner and no advance of a later stop. Restore connectivity after Complete then Undo and inspect final state.',
 [('Retain and reconcile','Protects text and intent across view loss. Needs durable scope and a clean-up rule.'),('Limit uncertain actions','Temporarily hold dependent actions until acknowledgement and show an explicit unknown state. Slower interaction.')],
 proof('Clear',I+'TerminalView.swift','141-147'),proof('Paste',I+'SessionTerminal.swift','203-208'),proof('Close',U+'RemoteMobileClient.swift','450-460'),proof('Unmount',I+'TaskWorkspaceView.swift','458-469'),proof('Receipt',I+'MobileReadyView.swift','153-172'),proof('Pinned read',U+'RemoteMobileClient.swift','369-381'),proof('Undo',I+'TaskListView.swift','107-116'),proof('Retry',F+'PendingChanges.swift','150-166'))
topic('Skill selection','settings cli','High for affected routing · 056341 / #2199',
 'Contain invalid indentation to the broken Skill',
 'The tolerant YAML reader finds the next sibling by indentation width. A tab counts as one byte. In the earlier 45-Skill rehearsal one bad nested agents key consumed all 44 valid siblings. The warning can coexist with an unintended model or fallback. The same range calculation remains here.',
 'Verify #2199 against the full routing matrix. Keep strict edits and read-only shared defaults. #2188 supplies per-key fallback to the personal file until My Work sets or clears a key. No bulk import is needed.',
 'Repeat with valid entries on both sides, quoted tabs, five models, three harnesses and explicit clears. Compare the selected agent, fallback chain and diagnostic location. Confirm no shared-file mutation through CLI, Desktop or Linear.',
 [('Isolate the entry','Launch intact siblings as configured and point to the invalid key.'),('Reject ambiguous routing','Block only launches whose intended route cannot be established. Gives stronger certainty but blocks work.')],
 proof('Range',E+'config/reader.rs','55-70'),proof('Indent',E+'config/reader.rs','81-83'),proof('Writes',E+'config/files.rs','196-200'),proof('Fallback',E+'config/settings.rs','1110-1123'),proof('Theme gap','docs/dev/cutover-settings.md','25-31'))
topic('Page permissions','pages identity catalog','Boundary review · clarify the intended scope',
 'Decide whether a repository page may change personal memory',
 'Loopback grants bind a single file digest and compare exact declared operations. Work creation and updates also check repository membership. Memory edits check the directory, then note lookup falls back to the Personal channel. A declared operation naming a personal note could have broader scope than its page suggests.',
 'Check the resolved owner before permitting edits from a repository page or explicitly distinguish personal actions in confirmation. This is a scope question about a declared action. It does not imply an arbitrary page can call every operation. Mobile admission is separately based on the Tailscale owner.',
 'With synthetic notes, compare a repository ID, a personal ID and a colliding prefix. Verify the displayed target agrees with the changed owner. Check declined actions leave both unchanged. Recheck wrong-Machine reconnect and the documented same-account device policy.',
 [('Constrain by owner','Keep repository pages local to that channel. Personal edits need a separate surface.'),('Show personal scope','Allow an explicit personal operation with its owner in the confirmation and receipt.')],
 proof('Grant',R+'page_grant.rs','82-100'),proof('Membership',R+'page_grant.rs','135-147'),proof('Memory',R+'page_grant.rs','207-214'),proof('Lookup',L+'commands/memory.rs','238-246'),proof('Pairing',U+'RemoteMobileClient.swift','351-357'),proof('Admission',R+'mobile/tailscale.rs','120-135'))
topic('Upgrade instructions','cli reads stop wire','Fix release guidance · 4186a8 / #2191 integrated',
 'Give operators a checkpoint command the parser accepts',
 'Two upgrade notes describe reply as supported or hidden. Task is an alias for Work, but Reply is skipped by Clap. The CLI constructs the answer internally from lf run. The wire requires the generation key even though it permits a null value. A review should carry the observed generation.',
 'Use lf ready and the exact step command, including --work for remote routing. Keep the coordinated revision-36 upgrade warning. Qualify the Work list examples by repository context and separate Desktop retry limits from Mobile behavior.',
 'Check help and scripted consumers with the packaged CLI. Reopen an old ambiguous Run and require refusal of the shorthand, then submit the exact observed step once. Compare required keys and nulls on both Swift clients.',
 [('Correct the notes','Keeps one public answer route. Update examples and migration scripts together.'),('Keep a compatibility spelling','Only if an actual consumer requires it. Adds parser and stale-reply coverage.')],
 proof('Release note','release/unreleased/single-writer-runs.md','1-8'),proof('Hidden claim','release/unreleased/flow-cli-cutover.md','20-23'),proof('Parser',cli,'2098-2103'),proof('Reference','docs/lf-reference.md','146-152'),proof('Ambiguity',L+'commands/run_target.rs','216-232'),proof('Wire',C+'run.rs','195-201'))
topic('Desktop performance','window actions places companion','Measure the RC · #2194 integrated',
 'Keep the frame goals while gating on observable regressions',
 'The previous offscreen protocol-35 control measured all 15 draw paths. On five local laptop-copy trials, loaded Terminal to Chat peaked at 284.26 ms, filter at 220.71 ms and Unattend at 196.35 ms. Steer drew in 7.02 ms. Both benchmark runs failed separate server budgets. These are historical measurements.',
 'Compare the same release builds, stores, route samples and host conditions at b185b55efd and the integrated candidate. Keep goals below 16 ms for interaction, 16.7 ms for scrolling, filtering and palette, and 100 ms for cached tree. Track CPU at 1% quiet and 5% writing. Keep all misses visible.',
 'Separate synchronous state, AppKit draw, acknowledgement and on-screen experience. Check six streams, viewport, focus, selected Work, Latest, Find and checkpoint feedback. Escalate lost input, unusable stalls or material regressions. A missed frame goal alone is follow-up work.',
 [('Gate on regressions','Require complete samples and usable journeys. Profile remaining misses after device review.'),('Hold a specific path','If hands-on evidence shows broken interaction, require correction or revert that change.')],
 proof('Prior run','scripts/benchmarks/desktop-performance/README.md','415-432'),proof('Draw results','scripts/benchmarks/desktop-performance/README.md','469-485'),proof('Targets','scripts/benchmarks/desktop_latency.py','83-106'),proof('Server','scripts/benchmarks/desktop-performance/README.md','517-529'))
def discussion():
 out=['<h1>Before the next minor release</h1>','<p>v0.16.1 → b185b55efd · Static review, 15 December 2026. Step 6 remains on hold. Choices record direction only. No release action is attached.</p>','<div class="lf-rail-layout"><nav class="lf-rail"><div class="lf-rail-list">']
 for i,t in enumerate(topics,1):out.append(button('topic:'+str(i),str(i)+'. '+t[0]))
 out.append('</div></nav><div class="lf-pane">')
 for i,(title,keys,priority,heading,story,advice,verify,options,proofs) in enumerate(topics,1):
  out.append(f'<section data-panel="topic:{i}"><h2>{i}. {e(heading)}</h2><p><strong>{e(priority)}</strong></p><p>{e(story)}</p><p><strong>Recommendation</strong> · {e(advice)}</p>')
  refs=[]
  for key in keys.split():
   v,ns=next((v,ns) for v,(_,_,_,ns) in views.items() if key in ns)
   refs.append(f'<a href="tech-map.html#view:{v}&amp;{v}:{key}">{e(ns[key][0])}</a>')
  out.append('<p>Map · '+' · '.join(refs)+'</p>')
  out.append('<ol type="a">'+''.join(f'<li><strong>{e(name)}</strong> · {e(body)}</li>' for name,body in options)+'</ol>')
  out.append(f'<div data-choice="decision{i}" data-label="{i}. {e(title)}">'+''.join(f'<button type="button" data-value="{i}{chr(97+j)} {e(name)}">{i}{chr(97+j)} · {e(name)}</button>' for j,(name,_) in enumerate(options))+'</div>')
  out.append(f'<p><strong>Verification</strong> · {e(verify)}</p>')
  out.append(tabs('evidence'+str(i),proofs))
  out.append(f'<div data-question="direction{i}" data-label="{i}. Direction for {e(title)}"><textarea rows="2" placeholder="Add a condition or an alternative"></textarea></div></section>')
 out.append('</div></div>')
 return '\n'.join(out)
if len(sys.argv)>1:
 import re
 build(topics)
 t=discussion()
 (S/'tech-topics.page.html').write_text(t)
 m=(S/'tech-map.page.html').read_text()
 bundle='<div class="lf-tabs">'+button('part:discuss','Decisions')+button('part:map','Release map')+'</div><section data-panel="part:discuss">'+t+'</section><section data-panel="part:map">'+m+'</section>'
 bundle=re.sub(r'<a href="tech-map.html#([^"]+)">([^<]+)</a>',lambda a:'<button type="button" data-show="part:map '+a[1].replace('&amp;',' ')+'">'+a[2]+'</button>',bundle)
 bundle=re.sub(r'<a href="tech-topics.html#([^"]+)">([^<]+)</a>',lambda a:'<button type="button" data-show="part:discuss '+a[1]+'">'+a[2]+'</button>',bundle)
 (S/'release-review.page.html').write_text(bundle)
