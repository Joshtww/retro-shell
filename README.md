# Retro Shell (Stage 1 MVP)

A personal retro desktop shell for Windows 11. It hides the Windows taskbar and draws its own desktop, taskbar/dock and launcher with Direct2D. It ships three original themes: **Classic** (XP-inspired), **Calm** (light) and **Dusk** (dark). All artwork is drawn procedurally and is original. App and file icons are the system's real icons.

## Build

```powershell
cargo build --release
```

This produces `target\release\retro-shell.exe`, a single exe of about 600 KB. It needs Rust stable with the MSVC toolchain.

## Run

```powershell
.\target\release\retro-shell.exe
```

| Command | What it does |
|---|---|
| `retro-shell.exe` | Start the shell. Only one instance runs at a time. |
| `retro-shell.exe --exit` | Ask the running shell to exit cleanly. |
| `retro-shell.exe --restore` | Bring the Windows taskbar back and exit. Does nothing if a shell is running. |
| `retro-shell.exe --list-tasks` | Print the windows the taskbar would show (debugging). |

### Hotkeys and mouse

- **Ctrl+Win+T** switches between Retro Shell and normal Windows.
- **Win** (tapped alone) opens or closes our launcher on the monitor under the mouse, instead of the Windows Start menu. Win shortcuts (Win+E, Win+R, Win+D…) still work. With the shell off, Win opens Windows Start as usual. On a monitor with a fullscreen app (a game), Win does nothing. Ctrl+Esc still opens Windows Start. If an elevated (admin) window has focus, Windows may block our hook's mask and open its own Start as well.
- Taskbar or dock button: click to activate the window. Click the active one to minimize it. Right-click for Minimize/Restore and Close window.
- When the windows on a monitor don't fit its taskbar or dock, the last slot becomes a **more** button (`»` in Classic, `···` in the docks). It opens a menu of the hidden windows; choosing one activates it. Classic buttons shrink to 110 px before overflowing, so titles stay readable.
- Start / launcher: type to search, use ↑/↓ and Enter to launch, and Esc to close.
- **Pinned apps:** right-click any app in the launcher (pinned, All Programs, search result or Recent), or a pin in the Calm/Dusk dock: Open, Pin to Start / Unpin from Start, Move up/down (Classic) or left/right (Calm, Dusk), and Reset pinned apps. Start holds up to 8 pins; the docks show the first 4. Pins are saved in `settings.json`; until you change them, a default set is used.
- Desktop: click to select, double-click to open. **Drag** an icon to any grid slot; dropping it on another icon swaps the two. Positions are saved in `settings.json` and kept across themes.
- Right-click a desktop icon for Explorer's own menu of that item (Open, Cut, Copy, Rename, Delete, Properties, Send to, apps' entries…; Shift+right-click adds extended verbs).
- **Rename** opens a box over the icon's label with the name selected (without its extension). Enter or clicking elsewhere renames; Esc cancels. Shortcuts keep their hidden `.lnk`/`.url`. Items on the Public desktop need admin rights to rename, and the box then shows Windows' error.
- Right-click empty desktop for **View** (Large/Medium/Small icons, Show desktop icons), **Sort by** (Name, Size, Item type, Date modified; sorting forgets dragged positions) and Refresh, then Explorer's desktop menu (New, Paste, Paste shortcut, Undo, Display settings, Personalize, apps' entries), then ours: Settings, Back to Windows and Exit. An item made with New opens straight in the rename box. Right-clicking Start shows only our entries.
- Keys on a selected icon: **F2** renames, **Delete** moves it to the Recycle Bin, **Shift+Delete** deletes it permanently (both with Windows' usual confirmation, if you have it on).
- The desktop watches both Desktop folders (yours and Public): files added, removed or renamed by any app appear within a moment.
- **Turn off** in the Start menu (the power button in Calm and Dusk) opens Sleep / Restart / Shut down. Exit Retro Shell is in Settings and the desktop menu.
- The Start menu shows your Windows account picture. Click it to choose any picture (it's centre-cropped to a square); right-click it to go back to the account picture.
- Gear icon (tray or launcher): opens Settings, with Theme, Scale, Desktop icon size, Accent and Start with Windows. Settings are saved to `%LOCALAPPDATA%\RetroShell\settings.json`.

### Multiple monitors

- Every monitor gets its own wallpaper and its own bar or dock (Dusk gets both its top bar and its dock).
- Each bar shows only the windows on that monitor. A window's button moves when the window moves to another monitor.
- Desktop icons are shown on the primary monitor only.
- Start opens on the monitor whose Start button was clicked.
- Scale follows each monitor's DPI, except Classic, which uses a fixed 150% by default.
- Plugging a monitor in or out, or changing its scale, rebuilds the layout automatically.

### Fullscreen apps

- When a window covers a whole monitor (games, F11, fullscreen video), that monitor's bars hide. They come back as soon as it leaves fullscreen, closes, or another normal window is brought on top of it.
- Detection is per monitor and our own. For each monitor, windows are checked from the top down: the first one that covers the monitor means fullscreen; a normal app window above it means not, and so does reaching a desktop window (nothing below it is visible). Click-through and non-activatable overlays (Discord, GeForce) are ignored.
- It re-checks on focus changes, on window moves and resizes, and once a second.

### Show desktop (Win+D)

- Win+D, Explorer's Show desktop command and tools that send it to the taskbar all work. Our bars stay up and our desktop shows (Explorer raises its own desktop window; we move ours back above it on the next focus change). A second Win+D brings the windows back.

### Tray icons

- Other apps' notification icons (Steam, Discord, Bluetooth...) show in the bar: Classic's blue tray, Calm's clock pill, Dusk's top bar. They appear on the primary monitor only.
- The arrow at the tray's left end slides the icons shut (`<`) or back open (`>`); the choice is remembered.
- Click, double-click, right-click (the app's own menu) and hover all reach the app the same way the Windows taskbar delivers them. Hovering shows the app's tooltip.
- Icons that don't fit go behind a chevron (`^`). It opens a menu, and choosing an entry clicks that icon.
- How it works: Retro Shell owns a hidden `Shell_TrayWnd` window placed ahead of Explorer's, so `Shell_NotifyIcon` reaches it first. Every message is forwarded unchanged to Explorer's real tray, as are taskbar commands (`WM_COMMAND`, e.g. Show desktop). Explorer therefore always has every icon, and when Retro Shell exits or crashes, apps carry on with Explorer's tray.
- Windows' own system icons (volume, network, battery) are drawn by the Windows 11 taskbar itself, not by `Shell_NotifyIcon`, so they don't appear.

## Getting the taskbar back (safety)

The real taskbar is restored on all of these:

- normal exit (`Exit shell`, `--exit`)
- the Ctrl+Win+T toggle
- a panic, through the panic hook
- Ctrl+C or the console closing, when run from a console
- `WM_ENDSESSION` (logoff or shutdown)
- the process being killed (`taskkill /f`): a watchdog copy (`%LOCALAPPDATA%\RetroShell\retro-shell-watchdog.exe`) waits on the shell process and restores the taskbar. Its exe name is different, so `taskkill /im retro-shell.exe` does not kill it too.
- a power cut or a killed watchdog: while the taskbar is hidden, a `RunOnce` entry runs `--restore` at the next logon. The next launch of the shell also restores any stale state first.

If the taskbar is ever missing, run this:

```powershell
& "C:\dev\retro-shell\target\release\retro-shell.exe" --restore
```

If you can't run it, fix it by hand. Press **Win+R**, run `explorer.exe`, open **Settings → Personalization → Taskbar → Taskbar behaviors** and untick **Automatically hide the taskbar**. If needed, restart Explorer from Task Manager.

How it hides the taskbar: it sets the taskbar's AppBar state to auto-hide, which frees the work area, and hides `Shell_TrayWnd` and `Shell_SecondaryTrayWnd`. The original state is kept in `%LOCALAPPDATA%\RetroShell\restore-state.txt` until it is restored. A log is written to `%LOCALAPPDATA%\RetroShell\retro-shell.log`. Set `RS_TRACE=1` to trace every message. `RS_KEEP_TIP=1` keeps tray tooltips open (a test aid for synthetic hovers). `RS_WINKEY_TEST=1` lets injected Win presses open the launcher (a test aid; real presses always work). `RS_NO_TRAY=1` starts without the tray host.

If Explorer drops the space it reserves for our bars (seen now and then after Ctrl+Win+T), the shell notices within about a second and registers fresh bars, up to 3 tries in a row.

## Code map

| File | Contents |
|---|---|
| `src/safety.rs` | hide/restore, watchdog, RunOnce, `--restore` |
| `src/app.rs` | windows, message handling, AppBars, launcher/settings logic, hotkey |
| `src/draw.rs` | all theme rendering (taskbar/dock/top bar, launchers, desktop, settings) |
| `src/theme.rs` | palettes and the procedural wallpapers |
| `src/gfx.rs` | small Direct2D/DirectWrite wrapper |
| `src/icons.rs` | async icon extraction (worker threads, never on the UI thread) |
| `src/monitors.rs` | display enumeration (primary first) and window → monitor lookup |
| `src/fullscreen.rs` | per-monitor fullscreen detection |
| `src/shellmenu.rs` | Explorer's context menus: a desktop item's, and the desktop background's merged with ours |
| `src/deskwatch.rs` | watches the Desktop folders and tells the desktop to re-read them |
| `src/rename.rs` | inline rename box for desktop items |
| `src/winkey.rs` | low-level keyboard hook: a lone Win tap opens our launcher, Windows Start is masked |
| `src/tray.rs` | notification area host: owns a `Shell_TrayWnd`, forwards to Explorer, sends clicks to apps |
| `src/tasks.rs` | Alt-Tab-style window list with WinEvent hooks |
| `src/programs.rs` | Start Menu and AppsFolder scan, search, launching, desktop items |

## Known gaps (Stage 2)

- **Launcher:** pins can't be reordered by dragging (use the menu).

## Install, update, uninstall

- **Install:** download `RetroShell-Setup-<version>.exe` from the GitHub Releases page and open it. It installs for the current Windows user (no admin rights) to `%LOCALAPPDATA%\Programs\RetroShell`, adds a Start menu shortcut and an entry in Settings > Apps, and starts with Windows.
- **Updates:** an installed copy checks GitHub Releases 30 s after start and twice a day. When one is out, the gear gets an orange dot and Settings shows **Install x.y.z**. Downloads are verified with the project's ed25519 release signature before they replace anything.
- **Uninstall:** Settings > Apps > Retro Shell, or `retro-shell.exe --uninstall` (`--quiet`: no questions, settings kept).

## Making a release (maintainer)

The release key lives in `%USERPROFILE%\.retro-shell\release.key`, outside the repo. Back it up: without it, installed copies can't be updated.

```powershell
scripts\release.ps1 -Version 0.2.0            # build + sign into dist\v0.2.0
scripts\release.ps1 -Version 0.2.0 -Publish   # also commit, tag, push and create the GitHub release
```
