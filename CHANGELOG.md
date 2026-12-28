# Changelog

All notable changes to oxfer. The newest release comes first. This file is
shown in the desktop app (version number in the status bar).

## 0.9.0 - 2026-12-28

- Drag and drop with Finder and Explorer: drop files or folders into a pane to
  copy them there, or drag them out of the window into another program. Files
  on a server are downloaded once they are dropped.
- Permissions can be changed from the right-click menu, for one or several
  files and, if wanted, for everything inside folders.
- SSH tunnels in the desktop app: right-click an SFTP profile, "SSH tunnel…",
  to reach a database or web interface behind the server through a local port.
- "Open screen (VNC)" of an SFTP profile now goes through its SSH connection,
  so the screen is encrypted. VNC profiles can do the same with "Connect
  through SSH".
- Saved servers can be imported from FileZilla and WinSCP, with their folders
  and saved passwords ("Import profiles").

## 0.8.5 - 2026-12-28

- The preview can show the start or the end of a file. Log files open at the
  end, so the newest lines are visible; long files show their last megabyte.
- A lost SFTP connection (after sleep or a network change) is noticed within
  about a minute and opened again on the next action in the desktop app.
- Transfers with thousands of files no longer freeze the window.
- The desktop app copies 8 files at a time instead of 4, which is much faster
  for many small files over a slow line. "Parallel" in the toolbar changes it.
- Opening a folder starts at the top of the list; going up one level scrolls to
  the folder you came from.
- Keyboard shortcuts come in two layouts, like the macOS Finder or like the
  Windows Explorer. The layout follows the system and can be switched under
  "Shortcuts" in the status bar (F1).
- Files can be copied and pasted between folders with the keyboard or the
  right-click menu.
- Back and forward in the folder history now work from the keyboard.
- Fixed: F5 in a file list started the same transfer twice.
- Connecting can be cancelled: next to the profile in the sidebar, in the quick
  connect dialog and while a remote screen is being opened.
- SFTP connections to a server that does not answer now give up after 30
  seconds instead of waiting indefinitely. Time spent on the host key question
  does not count, and signing in with an ssh-agent may take two minutes.

## 0.8.4 - 2026-12-12

- No functional changes. Faster builds and checks for new versions, and an
  unused library dependency removed.

## 0.8.3 - 2026-12-12

- Uploads are written directly under their final name, without a temporary
  `.oxfer-part` file that is renamed at the end. Servers that react to new
  files (upload triggers, drop folders) ignored such uploads. An interrupted
  transfer removes the incomplete file and starts over; transfers can no longer
  be resumed. This also applies to downloads.

## 0.8.2 - 2026-11-11

- Fixed uploads failing with "permission denied: <file>.oxfer-part" on servers
  that refuse the temporary file (upload-only folders, file name rules). The
  file is now written directly under its final name there; such uploads can't
  be resumed after an interruption.

## 0.8.1 - 2026-10-20

- SFTP and FTP profiles can have their own VNC password: set it in the profile
  dialog ("VNC password", stored in the OS keychain) and "Open screen (VNC)"
  signs in with it instead of asking every time. It follows renaming and
  duplicating the profile.

## 0.8.0 - 2026-10-20

- Windows desktop app: `oxfer-<version>-windows-x64-setup.exe` installs oxfer
  for the current user and updates itself from "Check for updates".

## 0.7.2 - 2026-10-20

- Fixed VNC failing with "unsupported: RFB protocol version 5.0" against recent
  macOS Screen Sharing.
- SFTP and FTP profiles get an "Open screen (VNC)" button (also in the
  right-click menu) that opens the screen of the same host.

## 0.7.1 - 2026-10-20

- Fixed in-app updates failing with "failed to unpack `._oxfer.app`": the update
  archive no longer contains macOS metadata files. Updating from 0.7.0 may still
  hit this error once; install 0.7.1 from the .dmg in that case.

## 0.7.0 - 2026-10-20

- VNC support: a new "VNC" protocol in the connection dialog (VNC and Apple
  Remote Desktop authentication). Saved VNC profiles and quick connect open a
  full-window remote screen viewer with keyboard, mouse, wheel and clipboard,
  scale-to-fit and automatic reconnect.
- Press Esc to close the terminal window.

## 0.6.4 - 2026-10-20

- Fixed the update dialog offering the version you already have: the app now
  reports its real version. Builds before 0.6.4 still report 0.6.0, so they
  will offer this update once.

## 0.6.3 - 2026-10-19

- Release pipeline fix (Homebrew formula step); no changes to the app itself.

## 0.6.2 - 2026-10-19

- Release pipeline fix (Homebrew formula step); no changes to the app itself.

## 0.6.1 - 2026-10-19

- Build and release pipeline now runs on self-hosted runners; no changes to the
  app itself.

## 0.6.0 - 2026-10-14

- Duplicate a profile: right-click a profile and choose "Duplicate profile…".
  Everything is copied (including a stored password); change the name and host
  before saving.
- Export and import profiles: the "⋯" menu in the sidebar (or
  `oxfer profile export` / `oxfer profile import`) writes your profiles and
  credentials to a file and merges them back in. Passwords are never exported.

## 0.5.0 - 2026-10-14

- The app can update itself: click "Check for updates" in the status bar to
  download and install the latest release (macOS).

## 0.4.1 - 2026-10-14

- The changelog can be viewed in the app (click the version in the status bar).
- Releases include a signed macOS installer (`.dmg`) for Apple silicon and Intel.

## 0.4.0 - 2026-10-14

- Quick connect moved to the header.
- Sidebar sections are collapsible and scrollable.

## 0.3.1 - 2026-10-13

- Fixed a crash when closing a terminal.

## 0.3.0 - 2026-10-13

- Polished contrast, interaction states, empty state and dialogs.
- Left click on a profile connects; right click opens the actions menu.
- All secrets are kept in a single keychain item.
- The macOS app is signed with a stable identity so permissions persist.

## 0.2.0 - 2026-10-08

- Open an SSH terminal on a connected server.
- Resizable sidebar, file panes and transfer queue.
- Move bookmarks between groups; sub groups for profiles.
- Text preview of files, copy to clipboard and editing in the text editor.
- Mouse back/forward buttons navigate folder history.
- Full profile name shown in a tooltip on hover.
- One connection per server.
- Bookmarks: groups, search and shared credentials.
