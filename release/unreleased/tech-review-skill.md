# Architecture and surface reviews are one `tech-review` Skill

The `arch-review`, `surface-review` and `tech-review` Flows and the `arch-map`,
`arch-review`, `surface-map`, `surface-review` and `tech-map` Skills are replaced
by the `tech-review` Skill. Run `lf tech-review`. Move any repository extension
of a retired Skill into `.lf/skills/tech-review.md` with
`extends: lf:tech-review`, and replace Flow steps that name a retired Skill or
Flow with `tech-review`.

Review pages that used `<lf-lens>` or `lens-group` now put `<lf-node>`,
`<lf-tier>` and `<lf-edge>` directly inside `<lf-map>`.
