# Vocals

Use **Vocals** to set the lead and backing faders for several songs at once. The tab edits the current ASC session. No part of vocal setup sends changes to LV1.

1. In **Scenes**, use **Store** for any songs that do not yet have stored input levels.
2. In **Vocals**, choose **Add Mic** for each vocal input. Enter the singer beside the channel number and press Enter. The name is an ASC label. Renaming a singer leaves the lead assignments on that physical input.
3. Choose a lead for each song in **Lead by Scene**. A singer can lead several songs or sing backing throughout. Leave walk-in music, announcements and other scenes on **No lead** to leave their faders alone.
4. Set **Lead** and **Backing** in dB. The starting values are 0 and −6 dB. Press Enter or leave a field to apply an edit to the setup.
5. Check the scene count, levels and any recall warnings, select **Push**, then **Confirm Push**. Each assigned song gets the lead level on its chosen mic and the backing level on every other selected mic. **Cancel** keeps the setup without changing stored faders.
6. **Save** the session to keep the setup and scene edits in the session file.

For example, if Naomi leads two songs on channel 17 and Jordan sings backing on channel 20, both songs get the lead level on 17 and the backing level on 20. Removing a mic clears its lead assignments. It leaves previously stored levels alone.

ASC skips an entire song if its scene is unlinked or a selected mic lacks a unique stored fader. Check the scene link and stored inputs before pushing again.

If **Faders** is off for a song, its row warns that no vocal levels will be recalled. If only some mics are outside scope, the row lists their channel numbers. **Push** still updates those stored levels.

**Push** leaves fade times, scope and pan settings alone. For a later [scene recall](scenes.md#recall-a-scene) to move these faders, enable **Faders** and include the channels in scope. A later **Store** can overwrite pushed levels. The setup never reapplies itself automatically.
