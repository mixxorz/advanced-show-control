# Application shell

The application shell keeps the controls you need during a show in one place: connection and **SAFE** at the top, the current work screen in the centre, and recall status at the bottom.

![The application shell with the Scenes tab active.](assets/screenshots/application-shell.png)

## Top bar

The square burger button immediately before **Scenes** opens the session menu. Use the tabs to move between **Scenes**, **Cue Lists**, [**Vocals**](vocals.md), **Logs**, and **Settings**.

The connection indicator shows a green, amber, or red dot beside **Connected**, **Connecting**, or **Offline**, respectively. Select **Connect** when offline or the console name when connected to open **Connect to LV1** or change consoles.

If LV1 disconnects, the status changes to **Offline**. Open **Connect to LV1**, select the intended available console, and wait for **Connected** before recalling a scene.

## Scrolling

A vertical scrollbar stays visible when a list or work screen has more content than fits. Scene and cue lists reserve a small gutter even when the scrollbar is hidden, keeping text and controls clear of the scrollbar without shifting the columns. Use the mouse wheel or trackpad, or drag the scrollbar thumb. Cue-list insertion lines do not interrupt scrolling.

## SAFE

Use **SAFE** when Advanced Show Control must not start a recall.

![The SAFE control when active.](assets/screenshots/safe-active.png)

While **SAFE** is on, **Recall** and **GO** are blocked. LV1 remains available for normal console operation, and a fade that is already running is not stopped.

If you want to use **Mode** to watch a fade finish, wait until the fade is complete before turning on **SAFE**. **Mode** shows **Safe** while SAFE is on, even if controls are still moving.

## Bottom status bar

The larger **GO** section occupies the left side of the bottom bar. The remaining width is divided evenly among the information you need before **GO**:

| Item | What it shows |
| --- | --- |
| **Next** | The scene prepared for the next **GO**. |
| **Current** | The scene currently active in LV1. |
| **Mode** | **Offline**, **Ready**, **Safe**, or **Fading**. |
| **Time** | The local time. |

Compare **Next** and **Current** before pressing **GO**. `---` means no scene is available for that field.

**Ready** means LV1 is connected, **SAFE** is off, and no running fade is displayed. It does not guarantee that **GO** is available; you must also cue a valid entry.

If you move a fader during a fade, **Mode** may return to **Ready** while other controls continue moving. Watch the remaining controls before starting the next transition.

## Sessions

Sessions store scene fades and cue lists in `.ascs` files. Open the burger menu in the top bar to use these commands:

| Command | Shortcut |
| --- | --- |
| **New Session** | `CmdOrCtrl+N` |
| **New from Template…** | None |
| **Open Session…** | `CmdOrCtrl+O` |
| **Save Session** | `CmdOrCtrl+S` |
| **Save Session As…** | `CmdOrCtrl+Shift+S` |
| **Quit** | `Cmd+Q` on macOS; `Alt+F4` on Windows |

An asterisk in the window title marks unsaved changes. If you create, open, or close while changes are unsaved, Advanced Show Control asks whether you want to save changes to the named session. Choose **Save**, **Don’t Save**, or **Cancel**. **Save** opens Save As for an untitled session and continues only after the save succeeds. **Don’t Save** continues without saving. **Cancel**, cancelling Save As, a save error, or new edits detected while saving leaves the current session open and cancels the requested action.
