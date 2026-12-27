### Update clients together for Review

Update Loopflow Desktop, Loopflow Mobile, the CLI and connected Machine servers
together to protocol revision 40. Decode the required `pages` array on each
landed row in `work.review`. Use `work.review.page` on the same Machine to read
a retained page and `work.review.pr` to request a missing summary on demand.

Clients that send `work.create` must include
`"follows": null` for ordinary Work. To link a follow-up or revert to landed
Work, send `"follows": {"work_id": "<landed Work ID>", "kind": "follow_up"}`
or use `"kind": "revert"`. Links sync across Machines through the Hub on plan
protocol v6.
