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

## Visual Intent

For changes to `swift/` UI, settle `## Visual Intent` in `.lf/scratch/plan.md`
before implementation.

- Name how the layout meets `DESIGN.md`'s chrome budget and which bars it folds or removes.
- State what dominates in a one-second squint and what collapses or recedes by default.
- Name the reused `DesignSystem` primitives. Keep surfaces free of nested cards
  and keep healthy or idle states neutral across bundled themes.
- Point to a peer pattern or screenshot target.
