<!--
Open pull requests against `develop`. `main` only receives merges from `develop`.
Title and commits follow Conventional Commits in English: `type(scope): description`.
The title sets the PR labels, and the commit types set the next release version.
-->

## Summary

<!-- What changes and why. Link the issue it resolves, e.g. `Closes #42`. -->

## Testing

<!-- What you ran, and how to verify manually anything not covered by automated tests. -->

Platforms tested: <!-- Windows, Linux, macOS, Android -->

## Screenshots

<!-- Before and after, for UI changes. Delete this section otherwise. -->

## Checklist

Frontend:

- [ ] `npm run lint`, `npm run format:check`, `npm run i18n:check` and `npm run build` pass
- [ ] New UI text is in both `en` and `pt` locales

Backend:

- [ ] `cargo fmt`, `cargo clippy --all-targets -- -D warnings` and `cargo test` pass (`--manifest-path src-tauri/Cargo.toml`)

When it applies:

- [ ] IPC changes are mirrored in Rust, `src/types/ipc.ts` and `src/lib/ipc.ts`
- [ ] No sync path deletes files on the remote storage
- [ ] Renamed persisted values (settings keys, SQLite tables, remote folders, serde fields) have a migration
- [ ] No secrets, tokens or local OAuth scheme in the diff (`.env`, `AndroidManifest.xml`)
- [ ] User-visible or developer-facing changes are documented in [`Slot2Sync-site`](https://github.com/jIDvDIj/Slot2Sync-site) (link the PR)
