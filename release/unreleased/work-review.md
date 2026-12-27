### Update clients together for Review

Update Loopflow Desktop, Loopflow Mobile, the CLI and connected Machine servers
together to protocol revision 39. Clients that send `work.create` must include
`"follows": null` for ordinary Work. To link a follow-up or revert to landed
Work, send `"follows": {"work_id": "<landed Work ID>", "kind": "follow_up"}`
or use `"kind": "revert"`. Links stay on the Machine that filed the Work.
