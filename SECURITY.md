# Security

## Report a problem

Please don't open a public issue. Report it privately on GitHub instead: the
**Security** tab of this repository, then **Report a vulnerability**. Only the
maintainers see it.

Say which version you run (`chattower --version`), how it is set up (SQLite or
MySQL, behind nginx or not, which features are on), and the steps that show the
problem. A short script or the requests you sent help most.

We confirm the problem, fix it, and publish a release with a security advisory.
If you like, the advisory names you.

## Versions that get fixes

Only the newest release. Before 1.0 there are no fixes for older versions:
upgrade to get them.

## What counts

- Signing in without the password, or acting as another user
- Reading or changing another user's chats, files, projects or keys
- A user reaching admin settings, or a group's permissions not holding
- Code, a model or a tool getting out of the sandbox
- The server reaching an address that an admin didn't set up, like one on your network
- Script from a chat, a share or a file running in the app's page
- Somebody without an account crashing the server or keeping it busy for everyone

## What doesn't

- What admins can do on purpose: they choose which servers the app talks to, and
  can turn on features that run programs.
- People waiting in line when the memory limit is reached: that is how the limit
  works. `--memory` gives more room.
- Floods from many addresses at once. Put nginx in front with the limits in
  [docs/nginx.md](docs/nginx.md#limits-per-address).
- An HTML preview sending data out through WebRTC in a browser that ignores the
  `webrtc 'block'` rule. Previews only run when you click them, and say not to type
  passwords into them.

## Running it safely

- Start it as its own user, as in [docs/install.md](docs/install.md#start-at-boot).
- Put it behind HTTPS, as in [docs/nginx.md](docs/nginx.md).
- Make the first account yourself, before anybody else can reach the app: it
  becomes the admin.
- Keep features that run programs or reach other services off until you need them.
  They start off.
