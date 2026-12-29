# Open assumptions (3ff70f design, headless)

- Session-notice tone stays `.neutral` as #2411 set it, though an unreadable session arguably reads as `.warning`. Kept out of scope; this Task is anatomy.
- The feed-ended case becomes its own sentence ("Session <id> feed closed") with no machine line, instead of shoehorning our sentence into `machine:`.
- `ThemeEditor.swift:75` `detail: $0` may also be machine text; implement checks and moves it only if so.
