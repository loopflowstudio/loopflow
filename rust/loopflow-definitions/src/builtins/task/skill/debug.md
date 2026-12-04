---
requires: an error, unexpected behavior, or a debugging question
produces: the cause, a targeted fix, and the original workflow working again
action_style: procedural
---
Find why the code misbehaves, fix the cause, and see the original workflow work again.

Start from what you were given (description, trace, logs, repro, clipboard); ask for more only when blocked. Replace any temporary workaround with the real fix.

1. **Reproduce first:** get a failing command and save its output before editing (if reproducing risks data/service, work from the original observation and say so).
2. **Isolate:** name leading explanations and what each predicts, run the smallest check that separates them, and drop what results contradict.
3. **Fix the cause** within scope and add a focused regression or diagnostic test (if asked only for diagnosis, explain cause and fix without editing).
4. **Verify:** rerun the same command and its narrow test (leave broad suites to CI), following any newly exposed failure until the workflow holds across all failure cases.

Report the cause, the change, and the before/after command output — or if still unknown, what you ruled out and the next check to run. Record what a one-off failure showed in the issue or scratch note so it isn't lost.
