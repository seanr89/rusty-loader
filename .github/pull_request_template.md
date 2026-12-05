## Summary

<!-- Briefly describe what this PR changes and link the related issue (e.g., Closes #21). -->

## Changelog & Release Notes

`CHANGELOG.md` is embedded at compile time (`rusty-loader --changelog` and the in-app **About** dialog) and automatically promoted on merge to `main` via `scripts/generate_changelog.py`:

- **User-facing changes:** Add concise bullets under `## [Unreleased]` in `CHANGELOG.md` (using `### Highlights`, `### Features`, `### Bug Fixes`, `### Performance`, or `### Breaking Changes`) with scope prefixes (e.g. `**gui**:`) and `#issue` references.
- **Conventional commits:** Keep commit/PR titles scoped (`feat(gui): ... (#22)`, `fix(cli): ... (#21)`). Duplicate `#issue` refs already curated in `## [Unreleased]` are deduplicated automatically on release.
- **Local preview:** Run `make changelog-preview` to preview the generated release notes and SemVer bump.

- [ ] Updated `## [Unreleased]` in `CHANGELOG.md` (or verified Conventional Commit titles for auto-generation)

## Testing

- [ ] `cargo test` passes
- [ ] `python3 -m unittest discover -s scripts -p "test_*.py"` passes (when modifying release scripts)
