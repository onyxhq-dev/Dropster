<h1 align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset=".github/logo-dark.svg">
    <img src=".github/logo-light.svg" width="440" alt="Dropster">
  </picture>
</h1>

<p align="center">Watches Twitch streams for you and collects the drops.<br>One tiny container with its own web page. No browser, no video.</p>

<p align="center">
  <a href="https://docs.onyxhq.dev/dropster/">Documentation</a> |
  <a href="#install-on-unraid">Unraid</a> |
  <a href="#install-anywhere-else">Docker</a> |
  <a href="#move-from-twitchdropsminer">Move from TwitchDropsMiner</a> |
  <a href="#messages">Messages</a> |
  <a href="#widget">Widget</a>
</p>

![The Mining page with the current drop, the channels and the games that come next](.github/mining.webp)

## What it does

- **Works by itself.** Sign in with a code, link your games on Twitch, done. It finds a live channel, earns the drop, claims it and takes the next one.
- **Stays small.** Written in Rust from scratch: an image of 7 MB, about 12 MB of memory and almost no CPU. It never downloads video.
- **Shows the plan.** See what gets mined when, and which drops won't finish in time.
- **Takes more than drops.** Twitch events and badges, bonus chests with channel points, and all your reward codes in one list.
- **Kick too.** An account can also be one of Kick, with the same games, modes and messages.
- **Tells you.** Messages with ntfy, Telegram, Gotify or Discord, and a widget for your dashboard.
- **Several accounts** at the same time, each with its own games and mode.
- **Looks good everywhere.** Pure black or white, on the desktop and on the phone, in English, German, French and Spanish.

<p align="center">
  <img src=".github/campaigns.webp" width="49%" alt="All campaigns with their rewards">
  <img src=".github/plan.webp" width="49%" alt="The plan for the next hours">
  <img src=".github/statistics.webp" width="49%" alt="Drops, hours and channel points per week">
  <img src=".github/light.webp" width="49%" alt="The white version of the page">
</p>

<p align="center">
  <img src=".github/phone-mining.webp" width="24%" alt="The Mining page on the phone">
  <img src=".github/phone-campaigns.webp" width="24%" alt="The campaigns on the phone">
  <img src=".github/phone-plan.webp" width="24%" alt="The plan on the phone">
  <img src=".github/phone-statistics.webp" width="24%" alt="The statistics on the phone">
</p>

## Install on Unraid

Open the Apps page, search for `dropster` and click Install. Pick Default for the last release, or `nightly` for the newest state, which can have bugs. Then click Apply. On the Docker page, click the icon and choose WebUI.

The Apps page comes from the Community Applications plugin.

## Install anywhere else

```sh
docker run -d --name dropster --restart unless-stopped -p 0.0.0.0:8477:8080 -e TZ=Europe/Berlin -v dropster:/data ghcr.io/onyxhq-dev/dropster:latest
```

Or with Docker Compose, as `compose.yaml`:

```yaml
services:
  dropster:
    image: ghcr.io/onyxhq-dev/dropster:latest
    container_name: dropster
    restart: unless-stopped
    ports:
      - "0.0.0.0:8477:8080"
    environment:
      TZ: Europe/Berlin
    volumes:
      - dropster:/data

volumes:
  dropster:
    name: dropster
```

`TZ` is your time zone. Without it the days in the statistics and the weekly message follow UTC.

The page is at `http://your-server:8477`. It has no encryption of its own, so keep it inside your home network. To encrypt the saved data, see below.

To save the data in a folder of your server instead, give it to the user of the container first, for example with `mkdir dropster && sudo chown 99:100 dropster`, and use `-v ./dropster:/data`.

## Password

Dropster needs no password, so everybody who can reach the page can use it. To change that, click Add a password under Settings, General.

- Without a password it opens with an address inside your home network, like `http://192.168.1.10:8477`, `http://tower.local:8477` or `http://tower.fritz.box:8477`, with the name Tailscale gives your server, like `http://tower.tail1234.ts.net:8477`, and behind a reverse proxy with a domain of your own, like `https://dropster.example`.
- **Behind a reverse proxy that can be reached from the internet, everybody who knows the address can use Dropster. A stranger could even set a password and lock you out. Add a password first.**
- Add a password too before the port itself can be reached from the internet, for example on a rented server, with a forwarded port or with public IPv6. Docker can hide where a visitor comes from, and Dropster then takes strangers for people in your home network.
- Without a password, a domain with a port in the address, like `http://dropster.example:8477`, does not open, because other websites could use Dropster that way. Behind a proxy with https it opens with a port too. For the same reason, without a password Dropster itself should not sit on plain http port 80, and a proxy that passes on every name should not use plain http at all. One rest is known: a browser that was told to treat such a plain http address as secure is let in as if it came over https.
- Addresses from 100.64.0.0 to 100.127.255.255 count as your home network too. Tailscale uses them, and so do some internet providers for their customers.
- Forgot it? Set `PASSWORD` in the settings of the container, it always wins over the one from the page. It can have at most 1000 characters, signing in can fail with a longer one. Without `DATA_KEY` you can also stop Dropster, delete `config/password.hash` in the data folder and start it again, then it opens without one. With `DATA_KEY` Dropster stays closed when that file is missing.
- Lock this browser under Settings, General signs out that one browser. A new password signs out all of them and gives the widget a new address. Without a password, stop Dropster, delete `config/session.key` in the data folder and start it again for that, with `DATA_KEY` also set `PASSWORD` for that one start.

## Versions

| Package | What it is |
|---|---|
| `ghcr.io/onyxhq-dev/dropster:latest` | The last release. Take this one. |
| `ghcr.io/onyxhq-dev/dropster:nightly` | The newest state, built after every change. Can have bugs. |
| `ghcr.io/onyxhq-dev/dropster:0.1.4` | One release that never changes. |

The same packages are on [Docker Hub](https://hub.docker.com/r/onyxhq/dropster) as `onyxhq/dropster`.

They are built by GitHub from this repository, after all tests have passed, for 64 bit Intel and AMD machines and for 64 bit ARM, like a Raspberry Pi. New packages carry a proof of that, check one with `gh attestation verify oci://ghcr.io/onyxhq-dev/dropster:nightly --repo onyxhq-dev/Dropster`.

## Encrypt the data

Set `DATA_KEY` and the login, the games, the settings, the activity and the statistics of every account are saved encrypted. Without the same key nobody can read them. On Unraid it is the field Data key, elsewhere `-e DATA_KEY=...`. Make the key in a Linux terminal, the one of Unraid works too:

```sh
openssl rand -base64 32
```

Copy the whole line, also the `=` at the end, and keep it in your password manager.

- It protects a copy or a backup of the data folder alone. It does not protect against somebody who can read the Docker settings of the server, because the key is in there.
- Without it, a copy of the data folder holds the login of Twitch or Kick and also opens the page without the password, until you change the password.
- After you turn it on, sign out and in again once and delete older backups, they still hold the old login in readable form. Only the first account keeps its games when it signs out, so save a copy of the others first under Settings, General.
- The key is never shown and cannot be read back. Keep a copy somewhere else than the data folder. If it is lost, stop Dropster, empty the data folder, start, sign in again and choose your games again.
- With a missing or wrong key Dropster mines nothing, changes nothing and says so on the page. With the right key everything goes on. The same happens with a damaged file: the page names it, put it back from a backup or delete it.
- To change the key or to stop encrypting: under Settings, General save a copy for every account, stop Dropster, empty the data folder, set the new key or remove it, start, sign in again and restore the copies. A copy does not hold the address for messages, enter it again under Settings, Messages.

<details><summary>More about the key</summary>

- A disk or a backup that also holds the Docker settings holds the key too. On most servers that is the same disk, on Unraid it is `docker.img` and the flash drive. So a lost disk is only protected when the data folder is on another disk than Docker.
- It keeps others from reading the data, not from changing or replacing files in the data folder. A readable file that is put there is taken over at the next start, and the log names it. Only `config/password.hash` and `config/session.key` are not: when one of them is readable or missing next to encrypted files, Dropster stays closed and says so, until you set `PASSWORD` in the settings of the container. Somebody who may empty or rename the files in the data folder still gets a fresh Dropster without password and without login, and only `PASSWORD` in the settings of the container holds against that. While `PASSWORD` is set the page takes no password of its own, so keep it set, or add a new password on the page right after you remove it, because until then the page is open. An older encrypted copy of a file can still be put back.
- The container log still shows the activity lines in readable form.
- Files that are there already are encrypted at the first start with the key. What was on the disk before may still be found there with special tools until it is overwritten.
- The lists of campaigns stay readable. They are the same for everybody.
- A new key has to look like one from `openssl`: at least 43 characters, only letters, digits and `+ / = - _`. Data that was encrypted with another text before still opens with that text. Spaces at the ends do not count. Starting takes a moment longer with a key.

</details>

## Move from TwitchDropsMiner

Close the original. On the page under Settings, Accounts, choose its `cookies.jar` for the login and its `settings.json` for the games and the mode.

## Kick

Kick has no sign in with a code, so Dropster needs the session token from your browser:

1. Sign in on [kick.com](https://kick.com) in the browser on your computer.
2. Press F12, open Application (in Firefox it is Storage), then Cookies and `https://kick.com`.
3. Copy the value of `session_token` and paste it under Settings, Accounts, Kick.

- **This token opens your whole Kick account. Never share it, and set `DATA_KEY` to save it encrypted.** Dropster sends it only to Kick.
- Signing out in Dropster deletes it there but does not end it, so an old copy still works. Your browser stays signed in to Kick.
- When Kick ends the login, Dropster says so. Copy the token again, your games stay.
- Kick does not say which games you have linked. The two automatic modes mine all of them, and when a drop cannot be claimed it waits under Notifications with a link. Leave out what you don't want with Never mine these games.
- Channel points, events, codes and the search for streamers are only on Twitch. For a favorite streamer, enter the whole name from the address of the channel.

## Modes

Under Settings, Mining you choose what is mined:

- Low availability first: every linked game and every event, the campaign with the least time to spare for its drops goes first.
- Ending soonest: every linked game and every event, the campaign that ends first goes first. This is the mode after the install.
- Priority list only: only the games you pick, in your order.

Linked means the game account is connected to Twitch. Badges and emotes need no linked account and are mined too. A finished drop of a game that is not linked cannot be claimed, it waits under Notifications with a link until it runs out.

## Events and what comes next

- Events are rewards of Twitch itself, like chat badges or codes. Many want a few minutes a day on several days. Dropster watches the minutes of one day, claims them and goes on when the next day opens.
- Some badges only count while you wear an earlier one in chat. The page names it. Dropster never changes the badge you wear.
- Campaigns, Coming soon shows what is announced and when it starts.

The lists for Twitch come from [twitch-drops-api](https://github.com/SunkwiBOT/twitch-drops-api). If its service is down for an hour, its copy on GitHub is used.

## Fine tuning

- Campaigns, the three dots next to a game: make it a favorite, never mine it, or leave out single campaigns and rewards.
- Settings, Mining: a schedule for pauses, games the automatic modes leave out, and favorite streamers that are watched first when they are live with the right drops. Type a part of a name and pick the channel. If you want, Dropster also watches them for channel points when there is nothing to earn, 30 minutes each in turns.
- Mining, Show the plan: what gets mined when, and which drops won't finish in time.
- Activity, Statistics: drops, hours and channel points per week. The bonus chests of the watched channel are opened by themselves. Days follow the time zone of the container, set `TZ` if they are off.
- Activity, Codes: rewards that are codes, with their game and a button that copies the code and opens the website where you redeem it.
- Settings, General: dark, light or like the device, an accent color, and a backup of games and settings as one file.

## Messages

Under Settings, Messages you enter one address:

- **ntfy**: `https://ntfy.sh/` and a name nobody can guess. Subscribe to that name in the app.
- **Discord**: the address of a webhook from the settings of a channel.
- **Telegram**: `https://api.telegram.org/botTOKEN/sendMessage?chat_id=NUMBER`. Write to [@BotFather](https://t.me/BotFather) to make a bot, it gives you the token. Then send your bot a message, open `https://api.telegram.org/botTOKEN/getUpdates` in the browser and take the number after `"chat":{"id":`.
- **Gotify**: `https://your-server/message?token=TOKEN`. Make an app on the page of your Gotify server, it gives you the token.

Send a test shows whether it works. You choose what is sent: a claimed drop, a drop that waits for a linked account, a new campaign of a favorite game, an ended login, a drop that does not count, a drop that won't finish in time and a summary every Monday from 9 o'clock in the time zone of the container. The one about a linked account comes again on the last day, and if Dropster was off on Monday, the summary comes later in the week. The address is not part of a backup, and a restore does not change it.

## Widget

Settings, General shows an address with its own key that gives the current drop as JSON: `status`, `game`, `drop`, `channel`, `image`, `percent`, `minutes_left`, `time_left` and `next`, the number of games waiting. For [Homepage](https://gethomepage.dev):

```yaml
- Dropster:
    widget:
      type: customapi
      url: http://your-server:8477/api/widget/1?key=your-key
      mappings:
        - field: drop
          label: Drop
        - field: time_left
          label: Left
```

In Home Assistant the same address works as a `rest` sensor.

## Update

On Unraid, open the Docker page, click Check for Updates and then apply the update. Elsewhere, run `docker pull ghcr.io/onyxhq-dev/dropster:latest`, remove the container and run it again with the same `-e PASSWORD=...` and `-e DATA_KEY=...` as before, if you had set them. Without `PASSWORD` everybody who can reach the page can use it, unless you added a password on the page. Without `DATA_KEY` encrypted data stays closed and nothing is mined. Login and games stay. With Docker Compose, run `docker compose pull && docker compose up -d` instead.

The notifications on the page show when a new version is out, and on `nightly` when a new build is. For that Dropster asks GitHub for the last release or the last build about every 6 hours, and again after an hour if GitHub did not answer, only while the page is open somewhere. Nothing about you or your account is sent. On `nightly` the side bar says so, the number of the build is under Settings, General.

## Good to know

- [docs.onyxhq.dev](https://docs.onyxhq.dev/dropster/) explains every part of Dropster in all four languages: the modes, the messages step by step and what to do when nothing is mined. Documentation in the side bar opens it, on a phone it is the book at the top right. Read more next to a setting opens the matching part.
- Click your name at the bottom of the side bar to add more accounts, to change between them or to sign out. On a phone this is under Settings, Accounts. Every account mines at the same time, with its own games and mode.
- For an icon on your phone, open the page there and choose Add to Home Screen in the menu of the browser. Chrome calls it Install and create shortcut. On an iPhone it is under Share.
- Twitch counts one channel at a time per account. If it counts several campaigns on that channel, the page shows them all.
- While you watch Twitch yourself, pause it on the Mining page: for 2 hours, until 6 in the morning or until you resume.
- The page speaks English, German, French and Spanish. It starts in the language of your browser, change it under Settings, General.
- Everything is saved in the data folder, sorted like this. Older files are sorted at the first start.

  ```
  config/     the login, games, settings and password - do not share it, or set DATA_KEY to encrypt it
  logs/       activity and statistics
  cache/      the lists of campaigns, can be deleted any time
  accounts/   one folder for each further account, with the same folders inside
  ```

- Versions before 0.1.4 no longer find new campaigns on Twitch, so go back only for a short time.
- Before going back to 0.1.3, click Resume in every paused account. 0.1.3 does not know when a pause ends and stays paused. Everything else is kept.
- Before going back to 0.1.2, untick Drop does not count, Drop won't finish in time and Summary every Monday under Settings, Messages, in every account. 0.1.2 does not know them and starts with empty settings otherwise. The old ones are then in `config/settings.json.broken`. To get them back, stop Dropster, rename that file to `settings.json` and start 0.1.3 or newer.
- Going back to 0.1.1 or older starts empty, because it does not know the folders. To go back, stop Dropster and move the files out of `config` and `logs` one folder up, also inside every folder in `accounts`. 0.1.1 also needs `PASSWORD`. Files that an older version wrote after the sorting are not used. The log names them, delete them when everything runs.
- To build the image yourself: `docker build -t dropster .` in this folder.
- Without Docker: `cargo run --release`. `PORT`, `DATA_DIR`, `PASSWORD` and `DATA_KEY` can be set.

## Disclaimer

Dropster is not affiliated with Twitch or Kick. You use it at your own risk and are responsible for following their rules.

It is free and comes as it is, without any warranty. As far as the law allows, we are not liable for anything that comes from using it, for example a blocked account, lost drops, points or data, or damage to your server. Sections 15 to 17 of the [license](LICENSE) have the exact terms.

## License

Copyright (C) 2026 onyxhq-dev. Dropster is free software under the [GNU Affero General Public License, version 3](LICENSE). You may use, change and share it. If you pass on a changed version or let others use it over a network, it has to stay under the same license, and everybody who uses it must be able to get its source code. It comes without any warranty.

## Thanks

To [TwitchDropsMiner](https://github.com/DevilXD/TwitchDropsMiner) and [twitch-miner](https://github.com/SunkwiBOT/twitch-miner) for showing how Twitch drops work, and to [kick-miner](https://github.com/SunkwiBOT/kick-miner) for Kick. Their licenses and the one of the font are in [THIRD_PARTY.md](THIRD_PARTY.md).

Games and pictures on the screenshots belong to their owners, the account on them is made up.

AI was used in this project.
