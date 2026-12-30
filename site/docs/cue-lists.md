# Cue lists

Cue lists put your scene fades in show order without changing the scene order in LV1. Use them to prepare the next scene, confirm it, and recall it with **GO**.

![A cue list with repeated scene entries.](assets/screenshots/cue-list.png)

## Build a cue list

1. Select **Manage Cue Lists**.
2. Create a list and make it active.
3. Drag scene fades from the **Scene library** into the list, or hover at a gap and select **Insert cue**.
4. Drag entries into show order.

Drop a scene or an existing cue into the empty area below the last entry to place it at the end. An empty active list also accepts scene drops.

The same scene can appear more than once. Removing an entry removes it only from the cue list; the scene fade and LV1 scene are unchanged.

If no list is active, select or create one before adding entries.

## Edit and insert cues

Select the pencil icon beside an entry to change its scene. A search panel replaces that row, with its current scene name selected for typing. Choosing a scene changes the existing cue; it does not add a cue or recall anything in LV1.

To insert a cue, hover on the border before, between, or after entries and click the orange line anywhere along its width. The control overlays the border without adding space or moving the entries. When you click, the list scrolls just enough to reveal the editor and puts the cursor in the search field. You can also drop a scene at any of these gaps. An empty list has one insertion point.

Search by scene name or by its displayed, three-digit scene number. For example, `010` prioritizes scene **010**, and `01` finds numbers starting with **01**. `10` is not shorthand for **010**. Name searches use case-insensitive fuzzy matching. The panel shows up to three results, with the best match highlighted. Use **Up/Down** to move the highlight and **Enter** to choose, or click a result.

**Escape** or the **×** beside the search field cancels. Opening another Edit or Insert panel cancels the previous search; clicking elsewhere leaves it open. You can still drag scenes into the list and reorder cues while searching. The insertion panel stays locally in place as entries move around it.

Editing is available offline using the scenes already in the app's library. If you change the scene of the cued entry, confirm the updated **Next** scene before pressing **GO**. The red delete icon removes only that cue entry.

## Manage lists

![The Manage Cue Lists dialog.](assets/screenshots/manage-cue-lists.png)

Use **Manage Cue Lists** to create, select, rename, reorder, or delete lists. Deleting a list does not delete its scenes or fade settings.

## Prepare the next cue

Select an entry, then select **Cue**. You can also double-click the entry. The next row receives a green arrow, and its scene name appears under **Next** in the bottom status bar.

Selecting a row does not cue it. This lets you inspect or edit the list without changing the scene prepared for **GO**.

## Use GO

Before pressing **GO**:

1. Confirm that **SAFE** is off.
2. Check the scene shown under **Next**.
3. Confirm that it is the transition you want to run next.

After a successful **GO**, the executed cue receives a blue arrow and the following entry becomes **Next**. After the last entry, **Next** returns to `---`.

When you press **GO**, the submitted cue immediately receives an amber arrow and the green **Next** arrow moves to the following cue. Each additional deliberate **GO** press queues that next cue in order and advances the green arrow again. Up to eight GO commands can remain unsettled at once; **GO** becomes available again as commands settle. A pointer double-click counts as one press, and holding the keyboard shortcut does not repeat it.

**GO** is unavailable when there is no active list, no cued entry, or the cue refers to a scene fade that no longer exists. An unlinked scene fade can still appear under **Next**, but **GO** will refuse the recall. Link the fade to the intended LV1 scene, confirm the scene number and name, then try again.

## Cue entry states

| Indicator | Meaning |
| --- | --- |
| Blue arrow | The current, successfully executed cue. |
| Green arrow | The next cue prepared for **GO**. |
| Amber arrow | A cue pending in the ordered execution queue. |
| Blue dot beside the scene number | The cue references the scene currently active in LV1. More than one row can show this dot. |
| Selected row | The entry you are working with. |
| Missing scene | The scene fade used by this entry no longer exists. |

Scene numbers remain neutral so their color does not imply cue state.

![A cued entry whose scene fade is missing.](assets/screenshots/missing-cue-scene.png)

## Keyboard operation

The default shortcut for **Cue** is `C`. The default shortcut for **GO** is `Space`.

Shortcuts are paused while you enter text or work in a dialog. Holding either key does not repeat the action. You can change both shortcuts in [Settings](settings.md#keyboard-shortcuts).

## Troubleshooting

- [GO Is Disabled Or Refused](troubleshooting.md#go-is-disabled-or-refused)
- [Cue Displays Missing Scene](troubleshooting.md#cue-displays-missing-scene)
