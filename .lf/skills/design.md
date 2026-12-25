---
extends: builtin
---
## Product model before mechanisms

**Stay in plain words until the problem is settled.** Don't coin mechanism names
or flags ahead of the product model, and judge feedback on the experience being
described rather than edge cases of draft vocabulary.

**Don't mirror file schemas in UI.** Decide what belongs in the interface versus
config files before laying out controls: show the choice a person is making and
its active value, not raw `config.yaml` keys, precedence slots, or "Inherited"
placeholders.

For changes to `swift/` UI, run on the `desktop` or `mobile` flow (never plain
`code`), compose strictly from the closed control set in `swift/Loopflow/Design/`
(documented in `DESIGN.md`), and record the four Visual Intent choices under
`## Visual Intent` in `.lf/scratch/plan.md`.
