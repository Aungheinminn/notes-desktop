# Notenest for Windows

The desktop version of the [Notenest Android app](https://github.com/Aungheinminn/notes). `docs/mockup.html` is the design it follows; open it in a browser.

## Stack

Tauri 2, React and TypeScript for the screens, Tiptap for the note editor, and Rust with SQLite for storage.

- `src-tauri/core`: the notes database, with the same tables and rules as the Android app. No Tauri in it, so its tests run anywhere.
- `src-tauri/src`: the window and the commands the screens call.
- `src/lib/richdoc.ts`: the note format shared with Android. A change here has to be made in both apps.
- `src/editor`: the editor. Each paragraph is one `line` node, matching a line of the Android format.
- `src/i18n`: English and Burmese, taken from the Android app. Lines missing from `my.json` show in English.

Notes are kept in `%APPDATA%\com.aungheinmin.notenest\notes.db`.

## Building

Nothing has to be installed locally.

- **CI** checks types and runs the unit tests on every push to `main`. It uploads `package-lock.json` and `Cargo.lock`, to commit after a dependency changes.
- **Windows** (run by hand from the Actions tab) builds the installer, installs it, uses the app like a person would and uploads the installer and screenshots.

## Not built yet

Google sign-in, server sync, Priority sync, Google Drive backup and locked notes.
