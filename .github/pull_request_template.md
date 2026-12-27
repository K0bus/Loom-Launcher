## Summary
<!-- What changes and why. Link the issue: Closes #… -->

## Checklist
- [ ] `cargo test --locked` passes (from `native/`)
- [ ] Commit subjects follow Conventional Commits (`feat(scope): …`, `fix: …`) — they feed the changelog
- [ ] No game was launched to test: use `LOOM_DRY_RUN=1 loom-launcher --audit` when relevant
- [ ] Docs / README updated if behaviour changed
