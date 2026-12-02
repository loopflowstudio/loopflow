# Open questions

- A Task conversation that runs `lf steer <its own Task>` is a recipient of its
  own steer (LOO-1145: `8900d84a…` stamped delivery 1s after saving). The
  receipt keeps listing it. Should the sender be left out of the receipt, or of
  delivery altogether?
- Label wording (`running implement step (id)`, `Task conversation (id)`)
  was chosen without review.
