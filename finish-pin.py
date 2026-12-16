from pathlib import Path
import sys
p=Path('.lf/scratch/plan.md')
s=p.read_text()
s=s[:s.index('### Checkpoint bindings')] + s[s.index('- Q5a (c6f90a)'):]
s=s.replace(' Tap bindings and rendering above remain on mobile.', '').replace(' Still capture the live resting state in QA.', '')
s=s[:s.index('## Review targets')] + f'''9. Checkpoint bindings done in `{sys.argv[1]}`. Waiting, no-Session Work and Chat share the paired feed. Unseen answers survive remount. Presentation retires the disk copy and keeps both choices until Dismiss. Twelve focused Swift tests and five Simulator tests passed.

## Review targets

- The earlier tap handlers each restored zero receipts (.lf/scratch/review-remount.log). The Simulator now covers an empty Waiting list after relaunch, storage retry, offline Work with no Session, a competing answer beside generation three after leaving Chat, and read-only Chat behind a sheet. See .lf/scratch/pin-final/manifest.json and .lf/scratch/security-review.md. Keep the offscreen checks if changing presentation.
- The shared catalog exceeded its one-minute limit under load. Use `uv run python scripts/loopflow-dev.py screenshots --skip-build --themes "<theme>"` and the same command with `--catalog`, with separate --output paths under .lf/scratch/screenshots/. The shared fixtures use the Mac renderer. Check real iOS layout in the disposable Simulator captures.

''' + s[s.index('Use isolated fixtures only.'):]
p.write_text(s)
