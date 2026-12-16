# Contributing to Slot2Sync

Thank you for your interest. Please read this before opening a pull request.

## Workflow

1. Fork the repository and work on your own branch, created from `develop`.
2. Open a pull request against `develop`. `main` only receives pull requests
   from `develop`, and every push to it publishes a release.
3. Every pull request goes through CI (lint, format, i18n key parity, frontend
   tests, Rust tests on Windows and Linux, clippy, cargo-audit, cargo-deny,
   coverage) and needs the maintainer's approval before being merged.
4. Write commit messages following
   [Conventional Commits](https://www.conventionalcommits.org/)
   (`type(scope): description`), in English. The scope is the affected component
   (`sync`, `auth`, `storage`, `drive`...); leave it out when the change is not
   specific to one (build, docs). If the change resolves an issue, reference it
   in the pull request body (for example `Closes #42`).
5. Run `sh scripts/install-hooks.sh` once after cloning to install the commit
   validation hooks.

New code, comments, tests and documentation are written in English. The
exception is the interface text under `src/i18n/locales/pt/`.

## Authorship

`AUTHORS` is generated from the git log (`sh scripts/update-authors.sh`), using
the name and email of your `git config`. Duplicate identities are merged through
`.mailmap`. Do not edit the file by hand.

## Google OAuth credentials: use your own

Slot2Sync signs in to Google Drive with OAuth2 and PKCE. To run and test the
sign-in **locally** you need your **own** OAuth client ID from the Google Cloud
Console. Never ask for or share the project's production `client_id` or
`client_secret`.

1. Create a project in the [Google Cloud Console](https://console.cloud.google.com/).
2. Configure the OAuth consent screen ("External" is fine for testing: the
   `drive.file` scope is not sensitive and needs no verification by Google).
3. Create an OAuth credential of type **Desktop app**, the same type used in
   production on desktop. There is no redirect URI to register: the loopback on
   `127.0.0.1` is implicit for this type, which allows the ephemeral port the
   app opens at each sign-in. To test the mobile flow, also create an
   **Android** client with the package `com.slot2sync.app` and the SHA-1 of your
   debug keystore.
4. Copy `.env.example` to `.env` at the repository root and fill in
   `SLOT2SYNC_GOOGLE_CLIENT_ID` and `SLOT2SYNC_GOOGLE_CLIENT_SECRET` with your
   test client (and `SLOT2SYNC_GOOGLE_MOBILE_CLIENT_ID` if you work on mobile).
   The desktop client secret is not confidential: it ships with the binary
   because Google's token endpoint requires it even with PKCE.
5. **Never** commit your `.env`. It is already in `.gitignore`.

If your change does not involve sign-in, you can run the app without these
variables: it starts normally and only the Drive connection is unavailable.

## Android builds need a JDK 17

That is all. Do not set `JAVA_HOME`: the repository declares the required JVM in
`src-tauri/gen/android/gradle/gradle-daemon-jvm.properties`, and Gradle finds an
installed JDK 17 by itself.

```powershell
winget install EclipseAdoptium.Temurin.17.JDK
```

Version 17 is the minimum and default declared by the Android Gradle Plugin, and
the one the release job uses, so a local build exercises the same combination
that produces the published APK.

The criteria file exists because the Tauri prerequisites guide tells you to
point `JAVA_HOME` at the JBR bundled with Android Studio. In current versions
that JBR is Java 25, while this project's Gradle wrapper (8.14.3) runs up to
Java 24. Without the file, the build fails while evaluating `settings.gradle`
with a message that does not name the problem:

```
BUG! exception in phase 'semantic analysis' in source unit '_BuildScript_'
Unsupported class file major version 69
```

Java toolchains would not solve this, because they configure compilation and not
the process running Gradle. The daemon JVM is chosen by `JAVA_HOME` or, taking
precedence over it, by the criteria file.

## What not to do in a pull request

- Do not change `.github/workflows/*.yml`, `src-tauri/build.rs`, `package.json`
  or `Cargo.toml` in passing, inside a pull request about something else. Those
  files affect the build and release pipeline and the handling of credentials,
  and get extra review.
- Do not commit locally generated files. `src-tauri/gen/android/` has parts that
  are versioned and parts ignored on purpose; check `.gitignore` before forcing
  anything in.
- Do not include real secrets, tokens or credentials in code, tests or commit
  messages, not even as examples.
