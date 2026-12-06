---
extends: builtin
---
## In this repository

- For Desktop changes, build an isolated Dev bundle (`.lf/qa/desktop.md`) and exercise disposable Work — never point QA at real `~/.lf` Work or overwrite `~/Applications/Loopflow Dev.app`.
- Exercise real user interactions (including ⌘-click links, second-view Session attach/reopen, and newer client against older server responses when wire shapes change).
- Keep `.lf/qa/<surface>.md` concise: update durable environment recipes only; never append run diaries, bug repros, or assertions that belong in automated tests.
