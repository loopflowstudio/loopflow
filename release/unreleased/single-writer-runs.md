A Graph still running under the previous lf when you upgrade finishes the step
it is on, but steps it starts afterwards are not recorded. Let running Graphs
reach a checkpoint (or stop them) before upgrading, then continue them with
`lf work run <ID>`. Work parked at a breakpoint carries over and answers with
`lf task reply` as before.

Upgrade every Machine that copies Session inputs from another. Until both ends
run this release, a captured input copied between them can appear twice.
