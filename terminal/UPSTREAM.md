# Vendored code

`src/main/java/com/termux/` and `src/main/res/` are Termux's terminal
libraries, which are Apache-2.0 (see `LICENSE` and `NOTICE`; the rest of the
Termux app is GPLv3 and none of it is here, including `termux-shared`).

- Repository: https://github.com/termux/termux-app
- Tag: `v0.118.3`
- Commit: `5b657c6adf4304e5198951ce815fe0205dcac29c`
- Taken: `terminal-emulator/src/main/java/com/termux/terminal/`,
  `terminal-view/src/main/java/com/termux/view/`, `terminal-view/src/main/res/`.
  Not taken: the JNI code (`terminal-emulator/src/main/jni/`), tests, build
  files and manifests.

Our own code is in `src/main/java/dev/unafk/terminal/`.

## Changes to upstream files

- `JNI.java`: removed (no local process).
- `TerminalSession.java`: the local process is replaced by a remote end. The
  constructor is now `TerminalSession(transcriptRows, client, link)` with a new
  nested interface `TerminalSession.Link` (`write`, `resize`), which receives
  keystrokes and size changes. New `feed(data, count)` appends server output
  to the emulator (output fed before the first size is kept until then).
  `updateSize` calls `link.resize` instead of setting the pty size.
  `finishIfRunning` only stops sending keystrokes. Removed: the reader, writer
  and waiter threads, the byte queues, the main-thread handler, `getPid`,
  `getCwd`, `getExitStatus`, `cleanupResources` and the file descriptor helper.
- `TextSelectionCursorController.java`, `TextSelectionHandleView.java`: import
  `dev.unafk.terminal.R` instead of `com.termux.view.R` (the module's
  namespace).
- `TextSelectionCursorController.java`: the "More…" item is no longer added
  to the selection menu (it opened the Termux app's context menu, which we
  don't have). Copy and Paste remain.
