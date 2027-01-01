# Changelog

What is new in every release of Dropster. `nightly` already has everything under Unreleased.

## Unreleased

## 0.1.4

Please update. Older versions no longer find new campaigns on Twitch, because the campaign list service changed its list on December 30.

### Added

- Pause is on the Mining page now, for 2 hours, until 6 in the morning or until you resume.
- When a drop still waits for a linked account on its last day, a second message reminds you.
- The appearance can follow the light or dark setting of your device, under Settings, General.

### Changed

- On a phone the options of a campaign are next to its name, so more campaigns fit on the screen.
- The browser keeps the files of the page and only loads them again after an update.
- An open page needs less of the processor, the drop in the browser tab moves in fewer steps.
- Going back to 0.1.3 keeps your settings, but it finds no new campaigns on Twitch. Click Resume first if a pause is running, 0.1.3 does not know when it ends.

### Fixed

- New campaigns on Twitch show up again. Dropster could not read the changed list any more and said that the service does not answer.
- The page notices within a minute when the connection to Dropster is dead, for example after the phone was asleep. Before, the countdown just went on.
- The weekly message comes later in the week when Dropster was off on Monday. Before, it was left out.
- When the disk is full, the Mining page says so, and a claimed drop is still in the activity and the statistics. What could not be saved is saved within minutes after there is space again.
- When Twitch or Kick does not answer, the Mining page says so. Before, it said that nobody streams the game.
- Messages that wait for their service are sent after a restart too.
- When the service refuses one message, for example because it is too long, the other waiting ones are still sent.
- The statistics no longer lose the last minutes when Dropster stops or is updated.
- When Dropster cannot write to its data folder, the page opens and says what to do, and the container starts again once the folder works. Before, the container started again and again without a page.
- A setting that Dropster does not know no longer empties all others. That matters when you go back from a newer version.
- The log says so when `PORT` is not a number.

## 0.1.3

### Added

- Drops on Kick. This part is new and was only tested without a real account, so please open an issue if something does not work. Sign in with the session token from your browser under Settings, Accounts.
- With nothing to earn, Dropster can watch your favorite streamers in turns and collect channel points. Turn it on under Settings, Mining.
- Messages when a drop does not count and when a drop won't finish in time, and a summary every Monday. If you already use messages, tick them under Settings, Messages.
- Messages to Telegram and Gotify.
- The notifications show when a new version is out, and on `nightly` when a new build is.
- A Documentation button in the side bar, and Read more links that open the right part of [docs.onyxhq.dev](https://docs.onyxhq.dev).
- Packages for 64 bit ARM, like a Raspberry Pi.
- Unraid asks at the install whether you want the last release or `nightly`, and Read Me First in the Support menu opens the documentation.
- A label on the logo shows when you use `nightly`.

### Changed

- Without a password Dropster also opens with the names of FRITZ!Box and Tailscale.
- A sharper icon for the home screen of a phone, with a background of its own.
- Before going back to 0.1.2, untick the three new messages under Settings, Messages. Otherwise 0.1.2 starts with empty settings.

### Fixed

- Pokémon balls that need a subscription are no longer tried again and again without progress. They are left out until Twitch says you have such a ball, and only as many are opened as you have.
- A game with nothing to earn by watching no longer says Everything earned.

## 0.1.2

### Added

- Codes show their game, and a button copies the code and opens the website where you redeem it.
- Favorite streamers are found by a part of their name.
- Notifications can be deleted.
- The button to link a game account shows which site it opens.
- New packages have a proof that GitHub built them from this repository.
- The Unraid template has everything Community Apps asks for.

### Changed

- The password is optional. Add one under Settings, General.
- With `DATA_KEY` Dropster stays closed when the file of the saved password or `session.key` is missing or not encrypted. Set `PASSWORD` to open it again.
- Dropster opens behind a reverse proxy without a password. Add one first if yours can be reached from the internet.
- A new `DATA_KEY` has to be a real key from `openssl`. Data that was encrypted with another text still opens with that text.
- The data folder is sorted into `config`, `logs` and `cache`. Older files are sorted at the first start. Going back to 0.1.1 starts empty until you move the files back.
- A backup no longer holds the address for messages. A restore keeps the one that is set.
- A new logo.

### Fixed

- Twitch events are read again.
- The list of campaigns is read from its new address.
- A channel that does not count for ten minutes is left alone for an hour, whatever campaign asks for it.
- For a campaign you have already started, the page to link a game account is the one Twitch names, not the one from the public list.
- Signing in and all buttons work behind a reverse proxy that does not pass on your domain.
- A campaign whose drops wait for each other no longer freezes Dropster.
- An unexpected answer from Twitch no longer ends Dropster.
- Very long lists of campaigns, events and badges no longer slow down the start or the page.
- A picture with an odd or far too long address no longer holds back your messages.
- A rest schedule that is not right no longer stops the start.
- A broken `settings.json` of TwitchDropsMiner no longer breaks the Accounts tab.
- The list of notifications scrolls on phones.

### Security

- Lock this browser now also ends the session on the server.
- Twitch and the lists of campaigns are only asked over https, also after a redirect.
- Requests that are not finished are closed after 30 seconds, and the number of open connections has a limit.
- Browsers and proxies no longer keep answers of the page, and the version is only told after signing in.
- Made-up entries in the public lists can no longer keep real drops from being earned.
- Names from Twitch and the lists are cut to a sane length and show as plain text in Discord messages.
- New installs with the Unraid template drop the rights the container does not need.

## 0.1.1

### Added

- Dropster is on Docker Hub too, as `onyxhq/dropster`.

## 0.1.0

The first release of Dropster.

### Added

- Finds a live channel, earns the drop, claims it and takes the next one.
- Plan, statistics, reward codes, Twitch events and badges.
- Several accounts, messages to your phone or Discord, a widget for your dashboard.
- Optional encryption of the saved data with `DATA_KEY`.
