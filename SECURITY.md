# Security

## Report a security problem

Please do not open a public issue. Use [Report a vulnerability](https://github.com/onyxhq-dev/Dropster/security/advisories/new) instead, only the maintainer can read it there.

Helpful in a report:

- the version, you find it under Settings, General, and whether you use `latest` or `nightly`
- how Dropster can be reached: home network, reverse proxy or a forwarded port, with or without a password and a data key
- the steps that show the problem

Please never send your data folder, `account.json`, your `DATA_KEY`, your password, reward codes or the address of a Discord webhook.

## Which versions get fixes

Fixes go into `nightly` first and then into the next release. Older releases are not changed, so please update to `latest`.

## How it is meant to work

These are not security problems:

- Without a password, everybody in your home network can use the page. Add one before it can be reached from the internet.
- The page has no https of its own. Use a reverse proxy for that.
- Whoever can read the Docker settings of the server can also read the `DATA_KEY` and the `PASSWORD`.

The [README](README.md#password) explains passwords and encryption.
