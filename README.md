<p align="center"><img src="web/icon.svg" width="120" alt=""></p>

<h1 align="center">Dropster</h1>

<p align="center">Watches Twitch streams for you and collects the drops.<br>One tiny container with its own web page. No browser, no video.</p>

<p align="center">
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
- **Tells you.** Messages to your phone or Discord, and a widget for your dashboard.
- **Several accounts** at the same time, each with its own games and mode.
- **Looks good everywhere.** Pure black or white, on the desktop and on the phone, in English, German, French and Spanish.

| | |
|---|---|
| ![All campaigns with their rewards](.github/campaigns.webp) | ![The plan for the next hours](.github/plan.webp) |
| ![Drops, hours and channel points per week](.github/statistics.webp) | ![The white version of the page](.github/light.webp) |

## Install on Unraid

Put this folder on the server, open the terminal and run:

```sh
cd /path/to/this/folder
docker build -t dropster .
cp unraid/dropster.xml /boot/config/plugins/dockerMan/templates-user/my-dropster.xml
mkdir -p /mnt/user/appdata/dropster && chown 99:100 /mnt/user/appdata/dropster
```

Then on the Docker page: Add Container, choose the template `dropster`, fill in a password, Apply. Click the icon and choose WebUI.

## Install anywhere else

```sh
docker build -t dropster .
docker run -d --name dropster --restart unless-stopped -p 8477:8080 -e PASSWORD=choose-one -v dropster:/data dropster
```

The page is at `http://your-server:8477`. It has no encryption of its own, so keep it inside your home network.

## Move from TwitchDropsMiner

Close the original. On the page under Settings, Accounts, choose its `cookies.jar` for the login and its `settings.json` for the games and the mode.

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

The lists come from [twitch-drops-api](https://github.com/SunkwiBOT/twitch-drops-api). If its service is down for an hour, its copy on GitHub is used.

## Fine tuning

- Campaigns, the three dots next to a game: make it a favorite, never mine it, or leave out single campaigns and rewards.
- Settings, Mining: a schedule for pauses, games the automatic modes leave out, and favorite streamers that are watched first when they are live with the right drops.
- Mining, Show the plan: what gets mined when, and which drops won't finish in time.
- Activity, Statistics: drops, hours and channel points per week. The bonus chests of the watched channel are opened by themselves. Days follow the time zone of the container, set `TZ` if they are off.
- Activity, Codes: rewards that are codes, ready to copy.
- Settings, General: accent color, and a backup of games and settings as one file.

## Messages

Under Settings, Messages you enter one address: a Discord webhook, or `https://ntfy.sh/` with a name nobody can guess for the ntfy app. You choose what is sent: a claimed drop, a drop that waits for a linked account, a new campaign of a favorite game, an ended login.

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

Replace the folder with the new version and run `docker build -t dropster .` again. On Unraid, click the icon, choose Edit and press Apply. Elsewhere, remove the container and run it again. Login and games stay.

## Good to know

- Click your name at the bottom of the side bar to add more Twitch accounts, to change between them or to sign out. On a phone this is under Settings, Accounts. Every account mines at the same time, with its own games and mode.
- Twitch counts one channel at a time per account. If it counts several campaigns on that channel, the page shows them all.
- While you watch Twitch yourself, pause it under Settings, Mining.
- The page speaks English, German, French and Spanish. It starts in the language of your browser, change it under Settings, General.
- Login, games and activity are in the data folder. `account.json` in there is your Twitch login, do not share it. More accounts are in `accounts`, one folder each.
- Without Docker: `cargo run --release` with `PASSWORD` set. `PORT` and `DATA_DIR` can be set too.

## Thanks

To [TwitchDropsMiner](https://github.com/DevilXD/TwitchDropsMiner) and [twitch-miner](https://github.com/SunkwiBOT/twitch-miner) for showing how Twitch drops work. Their licenses and the one of the font are in [THIRD_PARTY.md](THIRD_PARTY.md).

Dropster is not affiliated with Twitch. Use it at your own risk. Games and pictures on the screenshots belong to their owners, the account on them is made up.
