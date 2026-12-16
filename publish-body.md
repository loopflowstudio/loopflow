If the connection drops mid-send, Loopflow Mobile keeps a local copy of the reply. Waiting and Chat can show what happened to the original checkpoint even after the Run has moved on. If you undo a completion, Mobile delivers both commands in tap order across reconnects.

## What changes on iPhone

- **Terminal Reply** saves the text before queuing paste and Return together. A later heartbeat on the same attachment confirms receipt by the terminal owner. If the link closes first, open Chat to copy or dismiss the text offline. Mobile never replays terminal input. Check the result before entering it again.
- **Waiting and Chat** check the original Machine, Work, step and generation without resending the answer. A waiting result can precede the original write. Mobile keeps the attempted choice until it can show the recorded result, including a competing answer. The saved copy retires once the result is visible or dismissed.
- **Chat** keeps the next draft editable. If an earlier message was rejected, copy it from Steer failed or dismiss it. An empty composer gets the rejected message back. Only explicit Resend retries an unconfirmed message, with its original request ID and delivery mode. If the saved draft is unreadable, typing still works and Retry restores earlier text below the current edit.
- **Complete and Undo** update the list immediately. Mobile retries a dropped Complete with the same key and sends Reopen with its own key only after Complete succeeds. If you moved or abandoned children, the action says Reopen because it applies only to the parent. This queue lives in the paired feed. A cold launch reads Work from the Machine without replaying either action.
- **Forget Machine** clears the pairing’s local recovery files and cached readings. If cleanup fails, the pairing stays listed for another attempt.

## Implementation and limits

LoopflowDesign’s MetaText wraps the original source labels so the Machine name stays visible. The paired client owns the recovery cache. Replacing it retires the old writers before loading saved data. MobileReadyFeed keeps checkpoint receipts across view changes. PendingChanges derives previews from ServedWrite and limits retries to 24 hours for Mobile edits and the Desktop Work memory editor. Desktop returns to live choices after a waiting checkpoint read.

No CLI, wire or database changes. Resending a steer after Work moves can still create a second steer on the new Machine. Server-side steer identity and forwarding are tracked separately in #2208.

## Verification

- 48 focused Swift tests passed, including a private Machine fixture with concurrent answers, lost replies and a second checkpoint, plus disconnects before and after Complete committed.
- 25 focused tests passed on a disposable iPhone SE Simulator. They covered stalled terminal writes, sheet dismissal, checkpoint remount, a newer Chat draft, storage retry, pairing replacement, failed Forget and ordered Undo.
- Inspected Simulator screenshots of the recorded answer beside the next question, offline terminal recovery and failed or unconfirmed messages beside a new draft. Checked the parent Reopen action at 375 points in Loopflow Dark, Loopflow Light and Terracotta.
- Backup exclusion and deletion passed. The Simulator omitted the file protection attribute even on control writes. Physical lock and unlock verification remains with 591524.
