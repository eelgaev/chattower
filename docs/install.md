# Installing ChatTower

Build it as in [build.md](build.md), copy the program to the computer, and start it.
For a small device, read [edge.md](edge.md) too. To run it in Podman or Docker, see [container.md](container.md).

```sh
./chattower
```

Open http://127.0.0.1:8181 and create the first account. It becomes the admin,
so do this **before** others can reach the app.

## Options

| Option | Default | What it does |
|---|---|---|
| `--listen ADDRESS` | `127.0.0.1:8181` | address and port; `0.0.0.0:8181` for the whole network |
| `--data FOLDER` | `data` | folder for the built-in database, which holds your API keys |
| `--database FILE` | | use MySQL or MariaDB instead of the built-in SQLite; the file holds only the address, like `mysql://user:password@host/database` |
| `--memory SIZE` | `8M` | the most memory it may use, for example `32M`, `1G` or `unlimited`; more lets more people get replies at once |
| `--trust-cert FILE` | | also trust the certificates in this PEM file, for LLM servers with a self-signed or company certificate |

There are no environment variables and no config file: everything else is set
in the browser. `chattower --help` shows the same list.

## Start at boot

Put the program in `/usr/local/bin/chattower`, and give it a user of its own:

```sh
echo 'u chattower - "ChatTower"' > /etc/sysusers.d/chattower.conf
systemd-sysusers
```

Save this as `/etc/systemd/system/chattower.service`:

```ini
[Unit]
Description=ChatTower
After=network-online.target
Wants=network-online.target

[Service]
ExecStart=/usr/local/bin/chattower --data /var/lib/chattower
User=chattower
Group=chattower
StateDirectory=chattower
StateDirectoryMode=0700
ProtectSystem=strict
ProtectHome=read-only
PrivateTmp=yes
NoNewPrivileges=yes
TasksMax=200
LimitNOFILE=16384
Restart=on-failure

[Install]
WantedBy=multi-user.target
```

Then run `systemctl enable --now chattower`. `TasksMax` limits how many
processes the programs in the sandbox can start.

Don't use `DynamicUser=` or `RestrictSUIDSGID=`. Their system-call filter stops
the sandbox, and git, code and the coding agents fail with "Function not
implemented" ([more](troubleshooting.md#function-not-implemented)). To let ChatTower edit a folder of yours, add it with
`ReadWritePaths=`. Without systemd, see
[edge.md](edge.md#start-at-boot-without-systemd).

## MySQL or MariaDB

Put the address in a file that only the app's user can read (`chmod 600`):

```text
mysql://user:password@host/database
```

The app creates its tables by itself. If the database is on another computer,
add `?ssl-mode=REQUIRED` to encrypt the connection, or
`?ssl-mode=VERIFY_CA&ssl-ca=/path/ca.pem` to also check who answers.

## HTTPS

Put a reverse proxy in front of the app: without HTTPS, browsers don't allow
the microphone, opening a local folder, or installing ChatTower as an app. See [nginx.md](nginx.md).

## Single sign-on

Add the service in **Administration → Sign-in → Single sign-on**. Enter
`https://your.address/api/sso/callback` as the redirect address at Google,
Microsoft, GitHub, Discord, Facebook, Apple or your OIDC provider. Use HTTPS for it.

For SAML, give ChatTower your identity provider's metadata in the same place,
and the address people use to open ChatTower, like `https://chat.example.com`.
Sign-in through SAML works only at that address.
After saving, it shows ChatTower's own metadata address
and its sign-in address (`/api/sso/acs`) to give the provider.
A SAML sign-in that was saved with an older version has no address yet:
open it and save it again.

## Sandbox

Code execution, Claude Code, Codex, opencode and git run in a sandbox without
access to your files. It needs [bubblewrap](https://github.com/containers/bubblewrap)
0.8 or newer. Without it these features refuse to start, and everything else
works as usual. Git repositories also need `git`.

Ubuntu 24.04 and newer, hardened kernels and some service settings stop the
sandbox; [troubleshooting](troubleshooting.md#the-sandbox) shows how to find and
fix the cause.
