Clients that used `steer.delivery` should switch to `steer.get`. It returns a
`Steer` with a `sentence` and per-Session `deliveries`, and accepts live
subscriptions.

Send `work` on every `checkpoint.reply` request. Pass the Work ID to
route to its owning Machine or `null` to answer on the local Machine.
