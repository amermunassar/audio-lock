# Live testing checklist

Nothing in this repo has run against real audio yet. Work through the parts in
order and stop at the first thing that goes wrong. Parts 1 and 2 change nothing.

Close games, calls and recordings first. Some steps change levels or switch
devices, which other people on a call would hear.

## Before you start

**Write down your settings.** In Settings > System > Sound, note:

- the default output, and the volume
- the default input, and its volume
- in `mmsys.cpl` (the old Sound window), which playback and recording devices
  have the green phone mark, "Default Communication Device"

```powershell
mmsys.cpl
```

**How to undo anything in this document by hand**

| What changed | How to put it back |
| --- | --- |
| Mic level | Settings > System > Sound > Input: move the volume slider |
| Default output or mic | Settings > System > Sound: pick the device |
| Communications device | `mmsys.cpl`: right-click the device, "Set as Default Communication Device" |
| An app's volume | Settings > System > Sound > Volume mixer: move the app's slider |

Quit Audio Lock before undoing by hand, or it will put its own values back.

**Emergency stop.** This ends the app at once. Your audio keeps the values it
has at that moment.

```powershell
Stop-Process -Name AudioLock, audiolock-console -ErrorAction SilentlyContinue
```

**Build.** Changes nothing on your PC outside this folder. Run both from the
repo's folder.

```powershell
cargo build --release --workspace
```

```powershell
dotnet build ui/AudioLock.UI -c Release -o target/release/ui
```

## 1. Read only

**1.1 List devices, levels and apps**

```powershell
.\target\release\audiolock-console.exe status
```

- Changes: nothing.
- Undo: not needed.
- Check: names, percentages and the default marks match Windows' Sound settings.

**1.2 Read test**

```powershell
cargo test -p audiolock-windows --test hardware reads_ -- --ignored
```

- Changes: nothing.
- Undo: not needed.
- Check: 1 passed.

## 2. Watch only

```powershell
.\target\release\audiolock-console.exe watch
```

- Changes: no audio setting. It writes a small log to `%TEMP%\AudioLock-console`.
- Undo: press Ctrl+C. Delete that folder if you like.
- Check: while it runs, move your mic level in Windows, open an app that plays
  sound, and unplug and replug a headset. Each should print a line. Anything you
  move here stays moved, so put it back yourself.

## 3. Single, small changes

**3.1 Own changes are recognised**

```powershell
cargo test -p audiolock-windows --test hardware our_own -- --ignored
```

- Changes: moves the default mic's level by 5 points for an instant, then back.
- Undo: automatic. If it fails or is stopped halfway, set the mic level by hand.
- Check: 1 passed. A failure here means the lock could react to itself. Stop and
  don't go on to part 4.

**3.2 The undocumented device switch works**

```powershell
cargo test -p audiolock-windows --test hardware undocumented -- --ignored
```

- Changes: sets the default output to the device that is already the default, for
  all three roles. You shouldn't notice anything.
- Undo: not needed. If a device did change, pick yours in Sound settings.
- Check: 1 passed. If it fails or crashes, device locks don't work on this
  version of Windows. Skip 4.2, 5.4 and 5.5.

## 4. Console locks

Each command prints your values first and puts them back when you press Ctrl+C.
Closing the window also restores them, but Ctrl+C is safer. If it was killed, use
the printed values and the table above.

**4.1 Mic level against Zoom**

```powershell
.\target\release\audiolock-console.exe lock --allow-changes --mic-level 80
```

- Changes: sets the default mic to 80% and keeps it there.
- Undo: Ctrl+C restores the old level.
- Check: in Zoom, turn on "Automatically adjust microphone volume" and talk in a
  test meeting. The level should return to 80% quickly. If Zoom moves it more
  than 5 times in 10 seconds, the lock stops for 60 seconds and says so.

Run it again with `--aggressive` at the end. It should keep correcting, at most
twice a second, instead of stopping.

**4.2 Default output**

```powershell
.\target\release\audiolock-console.exe lock --allow-changes --output
```

- Changes: keeps your current default output for all three roles. If your
  communications device was a different one, it changes to match.
- Undo: Ctrl+C restores each role separately.
- Check: pick another output in Quick Settings. It should switch back after about
  1.5 seconds. Then put the PC to sleep, wake it, and try again.

## 5. The tray app

**5.1 Start it**

```powershell
.\target\release\AudioLock.exe
```

- Changes: no audio setting. Adds a padlock to the tray, and creates
  `%LOCALAPPDATA%\AudioLock` for logs and a registry key that lets Windows show its
  notifications: `HKCU\Software\Classes\AppUserModelId\AudioLock.App`.
- Undo: right-click the padlock > Quit, then part 6.
- Check: the first-run window opens with your real devices and mic level.
  **Nothing is locked until you press the button.** If there is a mic slider in
  this window, moving it changes your mic level right away.

**5.2 Keep it this way**

- Changes: locks the default output, default mic and mic level at their current
  values. Makes your communications devices match your defaults. Saves
  `%APPDATA%\AudioLock\settings.json`. Adds Audio Lock to the programs that start
  with Windows.
- Undo: Settings (gear) > Advanced > Reset everything removes the locks. Untick
  "Start with Windows" to remove the startup entry. Audio keeps its current
  values, so set the communications devices back by hand if they changed.
- Check: the flyout opens above the padlock. Look at it in light and dark theme,
  and on each monitor if they have different scaling.

**5.3 Mic lock and notifications**

- Changes: you move your mic level in Windows' settings; the app puts it back.
- Undo: not needed. "Keep N% instead" on the notification changes the lock to the
  new level; move the flyout's slider to set it back.
- Check: the level returns in under a quarter of a second, the padlock turns green
  for a second, and one notification appears. Moving the flyout's own slider must
  never be fought.

**5.4 Device lock**

- Changes: you pick another output; the app switches back.
- Undo: click the lock next to the device in the flyout, then pick any device.
- Check: "Use ... for now" on the notification lets the other device stay until you
  plug or unplug something. Unplug the headset: sound moves to the next device.
  Plug it in: sound returns after about 1.5 seconds.

**5.5 Sleep, audio service and Remote Desktop**

- Changes: nothing new; locks are applied again after each one.
- Undo: not needed.
- Check: sleep and wake the PC. Locks hold again within a few seconds, with no
  notification. If you use Remote Desktop, connect and disconnect once.
- Optional, needs an administrator PowerShell, and **cuts all sound for a few
  seconds**: the app should recover by itself.

```powershell
Restart-Service Audiosrv -Force
```

**5.6 One app's volume**

- Changes: press the lock on an app in the flyout, then move that app in the
  Volume mixer. The app puts it back.
- Undo: press the lock again, then set the volume in the Volume mixer.
- Check: close and reopen the app; it gets its saved volume. Change the app's own
  volume slider too: some apps mix inside themselves, and then the lock can't see
  it.

**5.7 Turning other apps down during calls**

- Changes: Discord's "Attenuation", or Windows' "reduce other sounds" (in
  `mmsys.cpl` > Communications), lowers other apps while someone talks.
- Undo: set those two options back to what they were.
- Check: a locked app stays turned down for up to 30 seconds and is then put back.
  Write down what each feature really does. This is an open question in the spec.

**5.8 Pause, log and second copy**

- Changes: nothing beyond your own clicks.
- Undo: Resume now.
- Check: pause for 5 minutes, change the mic level, and it stays changed. After
  Resume it goes back within 3 seconds. Open the activity log. Start
  `AudioLock.exe` again: it should open the first copy's flyout.

**5.9 Cost**

- Changes: nothing.
- Undo: not needed.
- Check: in Task Manager > Details, with the flyout closed, `AudioLock.exe` uses 0%
  CPU and there is no `AudioLock.UI.exe`. Write down the memory of both.

**5.10 Master volume lock (optional)**

- Changes: Settings > Advanced > Lock master volume holds your volume at its
  current level. **Your volume keys stop working while it is on.**
- Undo: untick it.
- Check: press a volume key; the volume goes back.

## 6. Remove everything

1. Right-click the padlock > Quit.
2. Remove the startup entry, the notification key, settings and logs:

```powershell
Remove-ItemProperty "HKCU:\Software\Microsoft\Windows\CurrentVersion\Run" -Name "Audio Lock" -ErrorAction SilentlyContinue
```

```powershell
Remove-Item "HKCU:\Software\Classes\AppUserModelId\AudioLock.App" -Recurse -ErrorAction SilentlyContinue
```

```powershell
Remove-Item "$env:APPDATA\AudioLock", "$env:LOCALAPPDATA\AudioLock", "$env:TEMP\AudioLock-console" -Recurse -ErrorAction SilentlyContinue
```

3. Compare your Sound settings with what you wrote down, and fix any difference
   with the table at the top.

## If something goes wrong

The log is `%LOCALAPPDATA%\AudioLock\app.log`. Settings > Report a problem saves it
with your settings as a zip file. The file includes device names, app names and
folder paths, so read it before sharing it. Nothing is sent by the app.
