---
requires: none
produces: .lf/scratch/simplification-opportunities.md and an unstarted Task per opportunity
---
Find the highest-leverage simplifications in the area you are given.

Read `.lf/scratch/` first. Your area is whatever the request names (or the Wave's owned area, or the whole repo). If asked about recent work ("accounts lately"), find the PRs, widen to the cohesive subsystem they kept patching, and open by naming the area you took.

Complexity lives in the gap between what the system is built to do and what the project actually needs. Don't ask "what's messy?" — ask "what would change if we rebuilt around what the project wants to be?"

## Method

1. **Name what the project values.** From README, docs, and recent decisions, list the behaviors this codebase exists for and what is questionable even though it works. When someone is here, check this list with them first (which of these do you actually use?).
2. **Read the core, then follow it outward.** Inspect the core records, models, and public APIs — a slightly wrong core is paid for in every layer above it. Look for:
   - Two ways of doing one job (one should lose)
   - Adapters always converting the same way between storage and use (fix the storage)
   - The same conditional scattered everywhere for one feature
   - Naming drift between code, docs, CLI, and UI
   - Config or parameters every caller leaves alone (make it the behavior)
   - Shims, readers, or deprecations nobody uses
3. **Pick 2–3 realignments** that cascade into simpler code (each one real architectural move, not a cleanup list). "Is this called?" is too weak — judge against what the project values. Every reduction ends smaller: state what goes, roughly how much, and what breaks if it does. Skip performance, missing features, style polish, and essential complexity.
4. **Write `.lf/scratch/simplification-opportunities.md`** covering the area, what the project values, each opportunity (misalignment, symptom in code, realignment, what it removes, cascade), and aligned patterns to keep.
5. **File 2–3 unstarted Tasks** via `lf help capture-tasks` — one per realignment, whose acceptance check requires the code to end smaller. (`deep-clean` comes after the shape is right.)
