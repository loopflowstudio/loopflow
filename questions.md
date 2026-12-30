# Open assumptions (b452e0)

- `TaskWorkspaceView` → `WorkPanelsView`, not `WorkWorkspaceView`: "Workspace" is the branch/checkout concept, and this view is the Chat + Companion panels. Reversible.
- `TaskFilesTreeView` → `WorkFilesTreeView` is included although the brief lists only five names. Same reasoning; 3 references.
- Creation types (`MobileTaskCreation`, `MobileTaskDraft`, `MobileTaskSubmission`, `MobileTaskCreationClient`) keep "Task" only to hold scope to the brief. The UI already says **New Work**, so they are a natural follow-up along with `MobileNewTaskView`.
