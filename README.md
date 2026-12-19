# Drop Miner

Earns Twitch drops for the games you have linked and claims them. The campaign that ends first goes first, or you pick the games yourself. One small Rust program with its own web page, made for a home server. It never downloads video.

Not affiliated with Twitch. Use it at your own risk.

## Install on Unraid

Put this folder on the server, open the terminal and run:

```sh
cd /path/to/this/folder
docker build -t drop-miner .
cp unraid/drop-miner.xml /boot/config/plugins/dockerMan/templates-user/my-drop-miner.xml
mkdir -p /mnt/user/appdata/drop-miner && chown 99:100 /mnt/user/appdata/drop-miner
```

Then on the Docker page: Add Container, choose the template `drop-miner`, fill in a password, Apply. Click the icon and choose WebUI.

## Install anywhere else

```sh
docker build -t drop-miner .
docker run -d --name drop-miner --restart unless-stopped -p 8477:8080 -e PASSWORD=choose-one -v drop-miner:/data drop-miner
```

The page is at `http://your-server:8477`. It has no encryption of its own, so keep it inside your home network.

## Update

Replace the folder with the new version and run `docker build -t drop-miner .` again. On Unraid, click the icon, choose Edit and press Apply. Elsewhere, remove the container and run it again. Login and games stay.

## Move from TwitchDropsMiner

Close the original. On the page under Settings, Accounts, choose its `cookies.jar` for the login and its `settings.json` for the games and the mode.

## Modes

Under Settings, Mining you choose what is mined:

- Low availability first: every linked game, the campaign with the least time to spare for its drops goes first.
- Ending soonest: every linked game, the campaign that ends first goes first. This is the mode after the install.
- Priority list only: only the games you pick, in your order.

Linked means the game account is connected to Twitch. Badges and emotes need no linked account and are mined too. A finished drop of a game that is not linked cannot be claimed, it waits under Notifications with a link until it runs out.

## Good to know

- Click your name at the bottom of the side bar to add more Twitch accounts, to change between them or to sign out. On a phone this is under Settings, Accounts. Every account mines at the same time, with its own games and mode.
- Twitch counts one channel at a time per account. If it counts several campaigns on that channel, the page shows them all.
- While you watch Twitch yourself, pause it under Settings, Mining.
- The page speaks English, German, French and Spanish. It starts in the language of your browser, change it under Settings, General.
- Login, games and activity are in the data folder. `account.json` in there is your Twitch login, do not share it. More accounts are in `accounts`, one folder each.
- Without Docker: `cargo run --release` with `PASSWORD` set. `PORT` and `DATA_DIR` can be set too.
