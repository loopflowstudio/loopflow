## Concept review (plan pass, 2026-12-26)

- Assumed, reversible: `PI_CLIPBOARD_OSC52=1` is defaulted in `held_environment()` rather than `Pi::open()`, so `pi` in a Desktop Shell pane on another Machine is covered too. Cost: `transport` names one provider's variable. Undo by moving the one line back into `pi.rs`.
