# Notenest for Windows

The desktop version of the [Notenest Android app](https://github.com/Aungheinminn/notes). `docs/mockup.html` is the design it follows; open it in a browser.

## Stack

Tauri 2, React and TypeScript for the screens, Tiptap for the note editor, and Rust with SQLite for storage.

- `src-tauri/core`: the notes database, with the same tables and rules as the Android app. No Tauri in it, so its tests run anywhere.
- `src-tauri/net`: Google sign-in through the browser, and the calls to the [backend](https://github.com/Aungheinminn/notes-backend).
- `src-tauri/winsec`: what only Windows can do: encryption tied to the account, Windows Hello, the taskbar's tasks, and finding and starting Kashy.
- `src-tauri/src`: the window and the commands the screens call.
- `src/lib/richdoc.ts`: the note format shared with Android. A change here has to be made in both apps.
- `src/editor`: the editor. Each paragraph is one `line` node, matching a line of the Android format.
- `src/lib/find.ts`: which letters count as a match in Find in note, the same as on Android. The marks are the editor's decorations (`src/editor/find.ts`), so they are never saved.
- `src/i18n`: English and Burmese, taken from the Android app. A test fails when a text is missing from `my.json`.

Notes are kept in `%APPDATA%\com.aungheinmin.notenest\notes.db`.

## Keys and shortcuts

- **Ctrl+F** finds in the open note, and **Ctrl+K** searches all notes. Enter and F3 go to the next match, Shift goes back, and Esc closes. Editing the note keeps the search.
- **Ctrl+N** starts a note. So does New Note on the app's right-click menu on the taskbar and in Start, which runs the app with `--new-note` whether it is open or not. Windows shows that menu only when its app ID is the one on the installer's shortcut; both are the `identifier` in `tauri.conf.json`.

## Locked notes

Ctrl+Shift+L opens them. They are sealed in the same format as on Android (`src-tauri/core/src/vault.rs`), and CI checks that each side opens the other's notes. The PIN has five tries. Forgot PIN? goes through Windows Hello, which holds a key that the unlock key is also stored under; without Windows Hello a forgotten PIN can't be reset. The keys leave memory when the list is closed, the window is minimized or nothing is touched for five minutes.

## Account and sync

Signing in opens Google in the browser, which answers to a port this PC listens on. Notes sync only once the account is approved on the server (see the backend's README). Sync follows the Android app's rules (`src-tauri/core/src/sync.rs` and `merge.rs`): the latest change wins, a note edited on one device and pinned, colored or moved on another gets both, two edits of the same text are both kept, and locked notes never leave this PC. It runs when the window opens, comes back to the front or loses focus, on F5, and quietly after closing.

The Windows build reads the repository variables `NOTES_API_BASE_URL` and `NOTES_DESKTOP_CLIENT_ID` and the secret `NOTES_DESKTOP_CLIENT_SECRET`, from a Google client of type **Desktop app**. The backend has to know the same client ID as `GOOGLE_DESKTOP_CLIENT_ID`.

## Google Drive backup

Works only while signed in. The first backup asks for Google's permission in the browser. The files, the recovery key and the readable copy in My Drive are the Android app's own (`backup.rs`, `recovery.rs`, `mirror.rs` and `drive.rs` in `src-tauri/core/src`), so either app restores the other's backups. A change to any of them has to be made in both.

Signing out forgets the permission on this PC but doesn't revoke it with Google, which would take it from the person's phones too. Automatic Drive backup runs while the app is open, on an unmetered connection and with the battery not low.

## Budgets with Kashy

A note can have a budget in kyat. What is spent from it lives in [Kashy](https://github.com/Aungheinminn/kashy-desktop) 0.2.0 or newer, which has to be installed; its entries carry the note's `uid` and title. The rules are in `src-tauri/core/src/kashy.rs`, and Kashy's side of them in its `inbox.rs`, so a change has to be made in both.

- The budget is a field of the note and syncs and backs up like its color. The line `Budget: 300,000` in the text is only written, never read. What budgets and expenses do to the text is in `src/editor/budget.ts`, the same as `Budget.kt` on Android.
- Notenest reads Kashy's `kashy.db` and never writes to it. A change is a small file in the `inbox` folder next to it, and Notenest starts Kashy with `--inbox` to take it in without a window. Files still waiting are counted too, so totals are right at once.
- Payments are read when a note opens, when the window comes to the front, and after a change here.
- Locking a note takes its title off its payments in Kashy.

Tests can use `KASHY_DATA_DIR` for Kashy's data folder and `KASHY_EXE` for its program.

## Building

Nothing has to be installed locally.

- **CI** checks types and runs the unit tests on every push to `main`. It uploads `package-lock.json` and `Cargo.lock`, to commit after a dependency changes.
- **Windows** (run by hand from the Actions tab) builds the installer, installs it, uses the app like a person would and uploads the installer and screenshots.

## Updates

The app looks for a newer version once each time it opens, and from Settings → About, by reading `latest.json` from the newest GitHub release. It installs only what is signed with the key whose public half is in `tauri.conf.json`.

The private key and its password are the repository secrets `TAURI_SIGNING_PRIVATE_KEY` and `TAURI_SIGNING_PRIVATE_KEY_PASSWORD`. Locally they live in `release-key/`, which is git-ignored. After cloning, turn on the hook that refuses to commit key files even when staged with `git add -f`:

```sh
git config core.hooksPath .githooks
```

Keep a copy of the key and its password somewhere off this machine too. If it is lost, no future release can update existing installs.

## Releasing

Set the version in `package.json`, `package-lock.json` and `src-tauri/Cargo.toml`, write `.github/release-notes.md`, and push a tag such as `v0.2.0`. The Windows workflow builds and tests the installer and only then publishes the release.
