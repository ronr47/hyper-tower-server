# Pre-Commit Truth Checklist (QWAN Verification)

- [ ] Every modified module still passes the **30-Minute Rule**.
- [ ] Zero new heap allocations (`malloc`/`free`) inside any hot path.
- [ ] Pin-hole interface is unchanged or smaller than before.
- [ ] System produces zero stdout/log noise when returning `0x42`.
- [ ] Zero `.bak` files, orphaned worktrees, or unverified external hooks left behind.
- [ ] Cognitive load remains under 7 core concepts.
- [ ] Edit distance for a localized change is 1 file.
