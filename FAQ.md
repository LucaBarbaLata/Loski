# Questions and problems

Something isn't working? Find what you see below. If it isn't here, `/status` in Discord shows what's healthy, `.\loski selftest` checks Spotify from inside Loski, and [the logs](#where-are-the-logs) say what happened.

On Linux and macOS, use `./loski.sh` wherever this page says `.\loski`.

**Starting Loski:** [Docker isn't running](#docker-isnt-running) · [Ports are not available](#ports-are-not-available) · [Running scripts is disabled](#running-scripts-is-disabled-on-this-system) · [Permission denied on Linux](#permission-denied-on-linux)

**Logging in:** [Invalid redirect URI](#invalid-redirect-uri) · [The login page doesn't load](#the-login-page-doesnt-load) · [Spotify refuses the login](#spotify-refuses-the-login)

**In Discord:** [The commands don't show up](#the-commands-dont-show-up) · [Unknown interaction](#unknown-interaction-or-buttons-answered-twice) · [No sound](#loski-is-in-the-call-but-theres-no-sound) · [The music speeds up and slows down](#the-music-speeds-up-and-slows-down) · [Loski froze](#loski-froze)

**Voice commands:** [The processor can't run them](#my-processor-cant-run-voice-commands) · [Loski doesn't hear me](#loski-doesnt-hear-me)

**Good to know:** [Who needs Premium?](#who-needs-spotify-premium) · [Is this allowed?](#is-this-allowed) · [Does my computer have to stay on?](#does-my-computer-have-to-stay-on) · [Where is my data?](#where-is-my-data) · [Moving to another computer](#can-i-move-loski-to-another-computer)

## Starting Loski

### Docker isn't running

You'll see one of these: `Cannot connect to the Docker daemon`, `error during connect`, or `dockerDesktopLinuxEngine: The system cannot find the file specified`.

- **Windows and macOS:** `.\loski start` opens Docker Desktop for you and waits for it. If that takes more than three minutes, open Docker Desktop yourself: it says what it's waiting for, like its terms or an update.
- **Docker Desktop says WSL needs updating:** run `wsl --update` in PowerShell, then open it again.
- **Docker Desktop says virtualization isn't on:** turn it on in your computer's BIOS or UEFI settings, where it's called Intel VT-x, AMD-V or SVM.
- **Linux:** `sudo systemctl start docker`, and `sudo systemctl enable docker` to have it start with the computer.

For Docker Desktop to open with your computer, turn on **Settings → General → Start Docker Desktop when you sign in**.

### Ports are not available

On Windows, Hyper-V now and then sets aside a block of ports with Loski's two among them (5588 and 8898, for logging in). `.\loski start` says so when that's the reason. Open PowerShell as administrator and run:

```powershell
net stop winnat; net start winnat
```

Then start Loski again. Restarting Windows works too.

If it's another program that uses the port, `Get-NetTCPConnection -LocalPort 5588` in PowerShell, or `sudo ss -ltnp` on Linux, shows which one.

### Running scripts is disabled on this system

That's PowerShell's script policy, and you don't need to change it. Run `.\loski` rather than `scripts\loski.ps1`: it goes through `loski.cmd`, which is allowed.

If `irm` isn't recognized while installing, that window is the Command Prompt. Open PowerShell instead.

### Permission denied on Linux

- **About `docker.sock`:** your user can't use Docker yet. Run `sudo usermod -aG docker $USER`, then log out and back in.
- **About the `data` folder, or "Logs won't be saved":** an older Loski couldn't use a folder Docker had made. Update, or give it to Loski's user once: `sudo chown -R 10001:10001 data`.

## Logging in

### Invalid redirect URI

The address in your Spotify app has to be exactly this one, also when Loski runs on a server:

```
http://127.0.0.1:5588/callback
```

Not `localhost`, not `https`, and with nothing after it. In [Spotify's dashboard](https://developer.spotify.com/dashboard), open your app, then **Settings → Edit**, add it under **Redirect URIs** and press **Save** at the bottom.

### The login page doesn't load

When Loski runs on another computer, that's expected: the page is on that one. Copy the whole address from your browser and send it to Loski in its DM. It takes it from there.

### Spotify refuses the login

- **Streaming needs Premium,** on the account you log in with.
- **"User not registered":** the Spotify app was made with another account. Make it with the one you log in with, or add that one in the dashboard, under your app's **User Management**.

## In Discord

### The commands don't show up

1. Restart Discord with **Ctrl+R** (**Cmd+R** on a Mac). It keeps an old list for a while.
2. Check that Loski is online. If it isn't, run `.\loski status`.
3. Invite it again with the setup page's button or the link in the log. An invite made by hand may lack the `applications.commands` scope. Nothing is lost by inviting it twice.

### Unknown interaction, or buttons answered twice

Loski is running twice with the same bot token, on two computers for example. Stop one of them.

### Loski is in the call but there's no sound

1. Right-click Loski in the call and check its **User Volume**, and that you haven't muted it.
2. Check that its role may **Speak** in that channel, and that nobody muted it for the server.
3. Look at `/status`: it says whether Spotify and the audio are fine.
4. Run `.\loski selftest`: it tries a song without playing it.

### The music speeds up and slows down

That's the computer's clock, not Loski. `/status` says when it runs too fast or too slow, and Loski DMs you about it. [INSTALLATION.md](INSTALLATION.md#the-music-speeds-up-and-slows-down) has the reason and the fix.

### Loski froze

It notices by itself and restarts after 90 seconds. `.\loski status` shows whether it's healthy, and `docker exec loski loski health` says why it isn't. `.\loski restart` does it right away.

## Voice commands

### My processor can't run voice commands

The speech model needs AVX2, which most Intel and AMD processors from the last ten years have, or a 64-bit ARM processor. Everything else in Loski works without it.

In a virtual machine, the processor may have AVX2 without the machine seeing it. In Proxmox, for example, set the machine's processor type to **host**.

### Loski doesn't hear me

1. In `/voice`, press **Listen to me**. Loski only listens to people who did; a mic shows by their names on the panel.
2. Say its name first, and the command in English: "Loski, skip". If you renamed it with `/customize`, use the new name.
3. Look at the last things it heard, in `/voice`. If it gets the name wrong every time, add what it hears as another name, there too.
4. If the music comes through your speakers, try headphones.

## Good to know

### Who needs Spotify Premium?

Only you, whose account Loski plays from. Everyone else in the call just listens.

### Is this allowed?

Not by Spotify's terms: they don't allow streaming through librespot. Loski is for private use with your own account, and Spotify could, in theory, act on an account that does this. Don't run it as a public bot.

### Does my computer have to stay on?

Yes, Loski runs on it. For music around the clock, put it on [a server](INSTALLATION.md#a-server-or-vps), [a Raspberry Pi](INSTALLATION.md#raspberry-pi) or [a NAS](INSTALLATION.md#a-nas-portainer-and-friends).

### Where is my data?

In the `data` folder next to Loski, on your computer only: the Spotify login, your history, likes, mixes and settings. Your keys are there too, or in `.env`. Both hold secrets, so don't share them.

### Where are the logs?

In `data/logs`, a file for each day. `.\loski logs files` opens the folder and `.\loski logs` follows the live one. Look a log over before you share it: it has names from your server, and what was said to Loski with voice commands on.

### Can I move Loski to another computer?

Yes, with everything in it: `.\loski backup` on the old one, `.\loski restore` on the new one. [Step by step](INSTALLATION.md#backups-and-moving).

### Can I go back to an older version?

`.\loski rollback` goes back to the one before the last update, and running it again undoes that. `.\loski rollback 3.0.0` goes to a release.
