# Your own hub on a server

From an empty VPS to a friend who joined. A **hub** is one `rigd` that your
machines and your friends' connect to, so nobody opens a port at home.

> **Not all of it is there yet.** Installing, the service, upgrades, backups
> and the container work today. Organizations and invites (`rig org`,
> `rig invite`, `rig join`: steps 4 and 5, and what is behind port 7422) are
> being built ([decision 025](decisions/025-hub-and-organizations.md)). If
> `rig org --help` fails, your version does not have them.

## Read this first: what a member can do

Coding agents on the hub run programs, all as **one user** of that server. So
whoever you invite can, on the hub:

- **run any command** as that user: membership is shell access;
- **read and change everything the hub keeps**: every project, chat, agent and
  worktree of every member, and the API keys and logins that agents use there;
- **take the hub over**: the keys and tokens in its folder are readable to its
  agents. Roles (`owner`, `admin`, `member`) order the app; they do not hold
  back someone with bad intent;
- use the server's processor, disk and network, also to reach other machines
  that it can reach.

They cannot become root, or read or change files outside `/var/lib/rig` that
are closed to ordinary users (with Docker: outside the container).

**Computers that joined depend on the hub too.** A joined machine is `private`
until its owner shares it, and checks that itself. But it takes the hub's word
for *who* is asking. Someone who took the hub over can claim to be the owner,
and so run code on a joined machine, private or not.

So: **invite only people you would give an SSH login, to the hub and to your
own computer.** Join only a hub whose members you trust that much. Use a server
with nothing else on it, and accounts and API keys with a spending limit.

## 1. The server

Any VPS with 2 GB of memory (more for builds and several agents) and Ubuntu
22.04, Debian 12 or newer, or another Linux with systemd and glibc 2.35.

Point a domain at it: an `A` record, such as `rig.example.com`, with the
server's address. Browsers need it for HTTPS, and invites name it.

Without a domain the hub runs, and other computers can join it, but no browser
elsewhere can open it. Leave out `--url` (with Docker: run the image without
`RIG_PUBLIC_URL`, publishing 7421), then set
`node_address = "<the server's IP>:7421"` under `[hub]` in the settings and
restart it. The comments there say what to add when you have a domain.

Then pick **A** or **B**.

## 2A. Directly on the server

Log in with SSH, as root or with `sudo`:

```sh
curl -fsSL https://raw.githubusercontent.com/ManzoliW/open-bitrig/main/scripts/install.sh | sudo sh
sudo rig hub install --url https://rig.example.com
```

The first line needs `curl` and `xz` (`apt install curl xz-utils`). The second
makes a user `rig`, the folder `/var/lib/rig` and the service `rig-hub`, which
starts at boot. Run it again whenever you like: it changes only what differs.

HTTPS comes from a reverse proxy. With [Caddy](https://caddyserver.com/docs/install)
installed, `/etc/caddy/Caddyfile` is

```
rig.example.com {
	reverse_proxy 127.0.0.1:7422
}
```

and `sudo systemctl reload caddy`.

## 2B. With Docker

```sh
git clone https://github.com/ManzoliW/open-bitrig && cd open-bitrig/deploy
cp .env.example .env          # put your domain in it
docker compose up -d --build  # builds the image; needs about 4 GB of memory
docker compose ps             # "healthy" after a moment
```

Caddy is in it, with HTTPS. **Agents run inside the `hub` container**: they
see its `/data` volume and the programs in the image, not the server. For more
tools, build an image of your own:

```dockerfile
FROM open-bitrig:local
USER root
RUN apt-get update && apt-get install -y --no-install-recommends nodejs npm
USER rig
```

Below, use `docker compose exec hub rig ...` where it says
`sudo rig hub exec ...`.

## 3. The firewall

Open these to the internet, and nothing else but SSH:

| Port | For |
| --- | --- |
| TCP 7421 | members' machines (encrypted by rigd itself) |
| TCP 443 | browsers, through the reverse proxy |

rig never changes a firewall. `rig hub install` prints the commands for yours,
such as `sudo ufw allow 7421/tcp && sudo ufw allow 443/tcp`. Many providers
have a second firewall in their web console. Docker opens 7421 and 443 by
itself, past ufw.

Leave 7420 and 7422 closed. They listen on the server itself only: 7420 is
for `rig`, and 7422 is plain HTTP for the proxy. A Caddy outside Docker also
wants TCP 80, to redirect and to get certificates; it works without.

## 4. The organization, and you

```sh
sudo rig hub exec org create "Acme" --owner Ana   # your name; you are its owner
```

It prints a code for your own computer. There, with rig installed
([README](../README.md#install)) and `rigd` running:

```sh
rig join <code>
```

For another computer or browser of yours: `rig invite --device`.

## 5. A friend

```sh
rig invite                # one code, for one person, for 24 hours
```

It works on your computer, which has joined, and on the server as
`sudo rig hub exec invite`.

Send it privately: whoever has the code can join. Your friend installs rig and
runs `rig join <code>`, or opens `https://rig.example.com/join#<code>` in a
browser. Their computer stays private until they share it themselves.

To end it, `rig member remove <name>` cuts them off at once. It cannot undo what they
did as the hub's user: if you no longer trust them, also change the API keys
used on the hub, and set up a new hub.

## Agents on the hub

They must be installed for the hub's user, in its home. For Claude Code:

```sh
sudo runuser -u rig -- env HOME=/var/lib/rig bash -c 'cd && curl -fsSL https://claude.ai/install.sh | bash'
```

(Docker: `docker compose exec hub bash -c 'curl -fsSL https://claude.ai/install.sh | bash'`.)

Each member then signs in for themselves, in the app: the key next to **Shared
chats**. They paste an API key, or sign in with their own subscription through
the agent's own sign-in. A chat runs on the login of whoever started it. With
an API key everyone who can write in the chat uses it; with a subscription
only its owner can send messages. The app never shows a key again, but
[another member's agent could read it](#read-this-first-what-a-member-can-do):
use keys with a spending limit.

## Looking after it

```sh
sudo rig hub status             # running? which version? where is what?
sudo journalctl -u rig-hub -f   # its log
sudo rig hub upgrade            # backs up, installs the newest, restarts (ends agents)
sudo rig hub upgrade --version 0.1.0
sudo systemctl edit rig-hub     # your own limits, such as MemoryMax=
```

Settings are in `/var/lib/rig/.rig/config.toml`; after a change,
`sudo systemctl restart rig-hub`. With Docker: back up, `git pull`,
`docker compose up -d --build`.

### Backups

```sh
sudo rig hub backup                     # to /var/backups/rig, while it runs
sudo rig hub restore /var/backups/rig/rig-backup-<time>.tar.zst
```

With Docker:

```sh
docker compose exec -T hub rig backup -o - > hub.tar.zst
docker compose stop hub
docker compose run --rm -T hub rig restore - < hub.tar.zst
docker compose up -d
```

- **In it:** settings, members, chats, the project list, tokens and the hub's
  keys. It is as secret as the hub itself: whoever has it can pose as the hub.
- **Not in it:** the projects' files, agents' worktrees, and agents' own
  logins. Push your work to a git server.
- **Restoring brings back members and invites that you removed since** the
  backup. Check `sudo rig hub exec member list` and remove them again.
- Copy it off the server. Every night, for example, with
  `/etc/cron.d/rig-hub` (it also deletes backups older than 14 days):

  ```
  0 3 * * * root /usr/local/bin/rig hub backup 2>&1 | logger -t rig-backup; find /var/backups/rig -name 'rig-backup-*' -mtime +14 -delete
  ```

**A new server:** install as in step 2, `rig hub restore` the copy, and point
the domain at it. The keys come along. Machines that joined look for the
address in their invite, so use the domain or keep the address.

### Removing it

`sudo rig hub uninstall` stops the hub and removes the service. The data stays
until you delete it with the command that it prints.
