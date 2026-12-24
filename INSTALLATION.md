# Installing Loski

Loski runs anywhere Docker does: your own computer, a server, a Raspberry Pi or a NAS. Pick the way that fits, then do the [first start](#first-start), which is the same everywhere.

| Where | How | |
| --- | --- | --- |
| A Windows PC | One command, then the `loski` launcher | [Windows](#windows) |
| A Mac | One command, then the `loski.sh` launcher | [macOS](#macos) |
| A Linux desktop | One command, then the `loski.sh` launcher | [Linux](#linux) |
| A server or VPS | Docker Compose, keys in `.env` | [A server or VPS](#a-server-or-vps) |
| A Raspberry Pi | Either of the two above | [Raspberry Pi](#raspberry-pi) |
| A NAS or a Docker app | A compose stack | [A NAS, Portainer and friends](#a-nas-portainer-and-friends) |
| Anywhere with Docker | One `docker run` | [Just Docker](#just-docker) |
| Your own changes | Build it from the code | [Building it yourself](#building-it-yourself) |

## What you need

- **Spotify Premium.** Spotify only streams to Premium accounts.
- **Docker.** Docker Desktop on Windows and macOS, Docker Engine with the Compose plugin on Linux ([docs.docker.com/engine/install](https://docs.docker.com/engine/install/)).
- **A 64-bit computer.** Loski's image comes for `linux/amd64` (Intel and AMD) and `linux/arm64` (a Raspberry Pi 4 or 5, Apple Silicon, ARM servers). Docker picks the right one.
- **For voice commands (optional):** an Intel or AMD processor with AVX2 (most from the last ten years) or a 64-bit ARM one, and 60 MB for the speech model (31 MB more for a quicker one on a slow computer), downloaded when you turn them on in `/voice`. It takes about 130 MB of memory while someone Loski listens to is in its call. Talking back needs another 105 MB for a voice, downloaded when you pick one, and up to 400 MB of memory while someone Loski listens to is in its call.
- **Two sets of keys:** a Discord bot and a Spotify app. The setup page walks you through them, and so does [Your keys](#your-keys).

## Windows

1. Install [Docker Desktop](https://www.docker.com/products/docker-desktop/).
2. In PowerShell:

   ```powershell
   irm https://raw.githubusercontent.com/LucaBarbaLata/Loski/main/scripts/install.ps1 | iex
   ```

   It puts Loski in a `Loski` folder in your user folder, starts Docker Desktop if needed, downloads the image, and opens the setup page at http://127.0.0.1:5588. For another folder, run `$env:LOSKI_DIR = 'D:\Loski'` first. It stops without touching anything if Loski is on the computer already, or if something else is in that folder.

Or get the files yourself: clone the repo, or on GitHub click **Code → Download ZIP** and unzip it, then run `.\loski start` in that folder.

Then carry on with the [first start](#first-start). In Loski's folder, `.\loski` also does `stop`, `restart`, `update`, `logs`, `status`, `backup` and `restore` (see the README).

## macOS

1. Install [Docker Desktop](https://www.docker.com/products/docker-desktop/).
2. In Terminal:

   ```bash
   curl -fsSL https://raw.githubusercontent.com/LucaBarbaLata/Loski/main/scripts/install.sh | sh
   ```

   It puts Loski in `~/loski`, opens Docker Desktop if it isn't running, and then the setup page. For another folder, end it with `| LOSKI_DIR=~/music/loski sh`.

Or clone the repo (or download the ZIP), then run `chmod +x loski.sh` once and `./loski.sh start`.

## Linux

1. Install Docker Engine with the Compose plugin, and add yourself to the `docker` group (`sudo usermod -aG docker $USER`, then log out and in). `loski.sh` tells you if either is missing.
2. Run:

   ```bash
   curl -fsSL https://raw.githubusercontent.com/LucaBarbaLata/Loski/main/scripts/install.sh | sh
   ```

   It puts Loski in `~/loski` and starts it. For another folder, end it with `| LOSKI_DIR=/srv/loski sh`.

Or clone the repo, then `chmod +x loski.sh` once and `./loski.sh start`.

`loski.sh` has Loski run as you, so `data/` belongs to you and backups need no `sudo`. On a computer without a screen it prints the setup page's address and the claim code instead of opening a browser.

## A server or VPS

Nothing needs a browser on the server: the keys go in `.env`, and the Spotify login works from your own browser through Discord.

1. Install Docker Engine with the Compose plugin.
2. Make a folder with Loski's two files:

   ```bash
   mkdir loski && cd loski
   curl -fsSLO https://raw.githubusercontent.com/LucaBarbaLata/Loski/main/docker-compose.yml
   curl -fsSL https://raw.githubusercontent.com/LucaBarbaLata/Loski/main/.env.example -o .env
   ```

   (Or use the one command from [Linux](#linux), which also gets you `loski.sh`, and then put the keys in its `.env`.)
3. Put your [keys](#your-keys) in `.env`: `DISCORD_TOKEN`, `SPOTIFY_CLIENT_ID` and `SPOTIFY_CLIENT_SECRET`. Add `OWNER_ID` (your Discord user ID) to skip claiming.
4. Start it:

   ```bash
   docker compose up -d
   ```

5. Read the log for what's next: the invite link while Loski isn't in a server yet, and the claim code while it has no owner.

   ```bash
   docker compose logs loski
   ```

6. Log in to Spotify from any browser: Loski DMs you two buttons. Each approval ends on a `127.0.0.1` page that doesn't load, which is expected. Copy that page's address and send it to Loski in the same DM.

Good to know on a server:

- **Coming back after a reboot.** `restart: on-failure` in `docker-compose.yml` restarts Loski if it crashes, but not always after the server restarts. Change it to `restart: unless-stopped` and it always comes back (until you stop it yourself).
- **Nothing is open to the internet.** Ports 5588 and 8898 only listen on the server itself (`127.0.0.1`). To use the setup page from your laptop anyway, tunnel them: `ssh -L 5588:127.0.0.1:5588 -L 8898:127.0.0.1:8898 you@server`, then open http://127.0.0.1:5588.
- **One copy per bot.** Stop Loski on your own computer before starting it on the server (or the other way round). Two copies with the same Discord token both answer every button, and Discord shows errors like "Unknown interaction".

## Raspberry Pi

A Pi 4 or 5 with a 64-bit OS (Raspberry Pi OS 64-bit, say) runs the ARM image. With a screen, follow [Linux](#linux). Without one, follow [A server or VPS](#a-server-or-vps): keys in `.env`, and the Spotify login through Discord. Voice commands work on a Pi too, but answer more slowly than on a PC: pick the **Quick** speech model in `/voice` (31 MB), which `/voice` suggests when commands take a while to understand.

## A NAS, Portainer and friends

Anything that runs compose stacks works: Portainer, Synology's Container Manager, Unraid, CasaOS and the like. These usually want everything in one file, so put the keys in the stack itself:

```yaml
services:
  loski:
    image: ghcr.io/lucabarbalata/loski:latest
    container_name: loski
    environment:
      DISCORD_TOKEN: "your bot token"
      SPOTIFY_CLIENT_ID: "your client id"
      SPOTIFY_CLIENT_SECRET: "your client secret"
      # OWNER_ID: "your Discord user ID"
    volumes:
      # Where Loski keeps everything; any folder on the NAS.
      - /path/on/your/nas/loski:/data
    ports:
      - "127.0.0.1:5588:5588"
      - "127.0.0.1:8898:8898"
    init: true
    restart: unless-stopped
```

Then follow steps 5 and 6 of [A server or VPS](#a-server-or-vps): the log has the invite link and claim code, and the Spotify login goes through Discord. Any other setting from `.env.example` can go under `environment` too.

## Just Docker

No compose, no repo: one command, with your keys in a `.env` file next to it.

```bash
docker run -d --name loski --init --restart unless-stopped \
  --env-file .env \
  -v "$PWD/data:/data" \
  -p 127.0.0.1:5588:5588 -p 127.0.0.1:8898:8898 \
  ghcr.io/lucabarbalata/loski:latest
```

Without a `.env`, leave out `--env-file` and open http://127.0.0.1:5588 for the setup page. `docker logs loski` shows the invite link and claim code.

## Building it yourself

For your own changes:

- **With the launchers:** `.\loski build` (or `./loski.sh build`) builds the image from the folder and restarts Loski with it.
- **With Compose:** `docker compose up -d --build`.
- **Without Docker,** on Linux: Loski is one Rust program. Install Rust (the version in the `Dockerfile` is the one Loski is tested with) and `cmake`, `pkg-config`, `libopus-dev`, `clang` and `libclang-dev`, then:

  ```bash
  cargo build --release
  ./target/release/loski
  ```

  It reads `.env` from the folder you run it in and keeps its data in `./data`. Loski's own voices for talking back run on Linux only.

## First start

The same wherever Loski runs.

1. **Keys.** Either the setup page (http://127.0.0.1:5588 on the computer Loski runs on) or `.env`. The page checks them with Discord and Spotify and saves them in `data/setup.env`; `.env` always wins.
2. **Invite the bot** to your server, with the setup page's button or the link in the log.
3. **Make it yours.** DM the bot `claim` and the six-digit code from the setup page or the log. Whoever sends it first becomes the owner. Setting `OWNER_ID` skips this.
4. **Log in to Spotify:** two approvals, one for streaming and one for search. On the computer Loski runs on, the setup page's button does it. From anywhere else, use the buttons in the DM Loski sends you, and send it back the address each one ends on.
5. **Make it look the way you want** with `/customize`: name, picture, banner and About me, everywhere or in one server.

## Your keys

**A Discord bot.** At [discord.com/developers/applications](https://discord.com/developers/applications), click **New Application** and name it what your bot should be called (Loski, say). Open **Bot**, click **Reset Token** and copy the token. No privileged intents are needed.

**A Spotify app.** At [developer.spotify.com/dashboard](https://developer.spotify.com/dashboard), click **Create app**, set the redirect URI to exactly `http://127.0.0.1:5588/callback`, tick **Web API**, and copy the **Client ID** and **Client Secret**. The redirect URI stays `127.0.0.1` even when Loski runs on a server.

## Talking back with your graphics card

The most natural voice for talking back (voice commands, beta) is [Chatterbox](https://github.com/resemble-ai/chatterbox), by Resemble AI. It runs on an NVIDIA graphics card, in a container of its own next to Loski that only Loski can reach. Without one, `/voice` offers voices that run on the processor instead.

- **What it needs:** an NVIDIA graphics card with about 4 GB of free memory (an RTX 30 series or newer is quick), Docker that can use it (on Windows, Docker Desktop with WSL 2 and a current NVIDIA driver; on Linux, the [NVIDIA Container Toolkit](https://docs.nvidia.com/datacenter/cloud-native/container-toolkit/latest/install-guide.html)), and about 17 GB of disk: 13 GB for its image and 3 GB for its model.
- **Turning it on:**
  1. Add `COMPOSE_PROFILES=gpu-voice` to `.env`.
  2. `.\loski build` (or `./loski.sh build`). The first time takes a while: it downloads PyTorch for the graphics card.
  3. The first start also downloads the model (3 GB); `docker logs loski-voice` says when it's ready.
  4. In `/voice`, pick **Talking back: Chatterbox**.
- **Turning it off:** take the line out of `.env`, then `docker rm -f loski-voice`.
- **Your graphics card stays free.** The voice only loads when someone Loski listens to is in its call, in about half a minute, and gives all its memory back two minutes after the last one leaves. When nobody has talked to Loski for five minutes it also leaves the card, for your games, and is back in a few seconds; meanwhile it keeps about 3 GB of ordinary memory.
- **Good to know:** the usual replies are made ahead once and kept, so they come at once, even while the voice loads; ones with a song's name take two or three seconds, and one that would come too late is only written in the chat. Chatterbox puts an inaudible watermark in what it says, which marks it as made by a machine.

## Updating

| How you run Loski | Update with |
| --- | --- |
| The launchers | `.\loski update` or `./loski.sh update` |
| Docker Compose | `docker compose pull`, then `docker compose up -d` |
| Just Docker | `docker pull ghcr.io/lucabarbalata/loski:latest`, then remove the container and run it again |
| A NAS or Portainer | Pull the image again and redeploy the stack |

Loski DMs you when a new release is out, with what changed. With the launchers, `update` also brings Loski's own files up to date, both in a clone and in a folder the one-command install made (there it replaces them, so clone the repo for changes of your own). The update downloads while the music plays and restarts Loski once nobody's in its call; `update now` doesn't wait.

If a new version misbehaves, `.\loski rollback` (or `./loski.sh rollback`) goes back to the one before, and running it again undoes that. `rollback 3.0.0` goes to that release instead. An older version may forget settings it doesn't know if you change settings while on it.

## Backups and moving

Everything Loski keeps is in its data folder: the Spotify login, history, likes, mixes, settings and logs. `loski backup` (or `./loski.sh backup`) saves it all, with `.env`, to `loski-backup-<date>.tar.gz`. It holds your Discord token and Spotify login, so keep it somewhere private. Without the launchers, stop Loski and copy the data folder and `.env`.

To move Loski to another computer:

1. On the old one: `loski backup`, then stop Loski there, so the same bot isn't running twice.
2. Copy `loski-backup-<date>.tar.gz` into the Loski folder on the new one (the repo, or just `docker-compose.yml` and a launcher).
3. On the new one: `loski restore loski-backup-<date>.tar.gz`. It unpacks everything, keeps whatever was there before in `data.before-restore-<time>`, and starts Loski: same history, mixes, settings and Spotify login, no setup page.

## Files and ports

| What | Why |
| --- | --- |
| `data/` (`/data` in the container) | Everything Loski keeps. Back it up; keep it private, as it holds your Spotify login. |
| `.env` | Your keys and settings (see `.env.example`). Keep it private. |
| Port 5588 | The setup page, and the redirect for Spotify's search login. |
| Port 8898 | The redirect for Spotify's streaming login. |

Both ports only listen on `127.0.0.1`, and they're only used while setting up and logging in.

## When something's off

[FAQ.md](FAQ.md) has the common problems and their fixes: Docker that isn't running, "Ports are not available", logging in, commands that don't show up, no sound, and voice commands. One of them needs a longer answer:

### The music speeds up and slows down

Loski sends music by the computer's clock. When that clock runs a few percent fast or slow, Discord stretches the music to fit. `/status` says so, and Loski DMs you after about ten minutes of it.

On Windows, Docker runs inside WSL, which keeps its clock the same as Windows'. If you also have a Linux distribution like Ubuntu in WSL, that one may set the same clock from the internet. When Windows' time is a little off, the two pull the clock back and forth and it never runs at the right speed. To leave it to one of them, turn off the distribution's own:

```powershell
wsl -d Ubuntu -u root systemctl disable --now systemd-timesyncd
```

(`chrony` instead of `systemd-timesyncd` on Ubuntu 25.10 and newer.) It's right again within a minute or two, with nothing to restart. `wsl -d Ubuntu -u root systemctl enable --now systemd-timesyncd` undoes it. Setting Windows' own time helps too: **Settings → Time & language → Date & time → Sync now**.

Elsewhere, restart the computer, or the virtual machine Docker runs in.

## Uninstalling

Stop and remove Loski with `docker compose down` (or `docker rm -f loski`), remove the image with `docker image rm ghcr.io/lucabarbalata/loski:latest`, and delete the folder. Delete the bot in Discord's developer portal if you won't need it again.
