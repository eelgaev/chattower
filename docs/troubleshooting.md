# Troubleshooting

## The sandbox

Code execution, git, Claude Code, Codex and opencode run in a sandbox made with
[bubblewrap](https://github.com/containers/bubblewrap). When it can't start,
the app says so and runs nothing. Find the reason by trying bubblewrap the way
the app does, as the app's user:

```sh
sudo -u chattower bwrap --ro-bind /usr /usr --symlink usr/bin /bin \
  --symlink usr/lib /lib --symlink usr/lib64 /lib64 --proc /proc --dev /dev \
  --unshare-all /usr/bin/true && echo works
```

Under systemd, try it inside a unit with the same settings as the service, since
those can be the cause:

```sh
systemd-run --wait --pipe -p User=chattower -p NoNewPrivileges=yes \
  bwrap --ro-bind /usr /usr --symlink usr/bin /bin --symlink usr/lib /lib \
  --symlink usr/lib64 /lib64 --proc /proc --dev /dev --unshare-all /usr/bin/true
```

### "Function not implemented"

For example `bwrap: Can't open source /usr: Function not implemented`. A
seccomp filter blocks a system call that bubblewrap needs. With systemd, it is
`RestrictSUIDSGID=yes`, which `DynamicUser=yes` always turns on. Give the app a
user of its own instead, as in the [install guide](install.md#start-at-boot),
and remove both lines from the service. If the service had `DynamicUser=yes`,
systemd kept the data in `/var/lib/private/chattower`; after the change, check
that `/var/lib/chattower` belongs to the new user:

```sh
systemctl stop chattower
systemd-sysusers
rm /var/lib/chattower && mv /var/lib/private/chattower /var/lib/chattower
chown -R chattower:chattower /var/lib/chattower
systemctl daemon-reload
systemctl start chattower
```

Run `systemd-sysusers` only after stopping the service: while the old dynamic
user exists, it skips the new one without a word. Then, in Administration, check
the folders for files and git repositories. If they start with
`/var/lib/private/chattower`, change them to `/var/lib/chattower`: the app can
no longer reach the old place.

Containers can have the same kind of filter. The sandbox doesn't run inside
ChatTower's own container image.

### "Permission denied" or "Operation not permitted"

For example `bwrap: setting up uid map: Permission denied`. The system doesn't
let ordinary users create the namespaces that a sandbox is made of.

- **Ubuntu 24.04 and newer:** AppArmor allows it only to programs that have a
  profile for it. Give bubblewrap one:

  ```sh
  sudo tee /etc/apparmor.d/bwrap <<'EOF'
  abi <abi/4.0>,
  include <tunables/global>

  profile bwrap /usr/bin/bwrap flags=(unconfined) {
    userns,
    include if exists <local/bwrap>
  }
  EOF
  sudo apparmor_parser -r /etc/apparmor.d/bwrap
  ```

- **`linux-hardened`, Debian 10 and older, and some other kernels** turn them
  off for ordinary users. Check, and turn them on:

  ```sh
  sysctl kernel.unprivileged_userns_clone
  sudo sysctl -w kernel.unprivileged_userns_clone=1
  echo kernel.unprivileged_userns_clone=1 | sudo tee /etc/sysctl.d/99-userns.conf
  ```

- **Red Hat Enterprise Linux 7 and its rebuilds:** `sysctl user.max_user_namespaces`
  is 0 there; set it to 15000 the same way.

### "bwrap was not found"

Install bubblewrap 0.8 or newer from your distribution: the package is called
`bubblewrap` almost everywhere. Git repositories also need `git`.

## The program stops with "illegal instruction"

It was built on a newer CPU than the one it runs on. See
[older x86-64 CPUs](build.md#older-x86-64-cpus).

## Replies arrive all at once at the end

A proxy in front of the app buffers them. See
[what the app needs from the proxy](nginx.md#what-the-app-needs-from-the-proxy).

## Long waits "in line", or `429` from the API

More people are asking at once than the memory limit has room for. They wait in
line; when even the line is full, the API answers `429`. The page asks again by
itself, and OpenAI's libraries do the same after `Retry-After`. If it happens
often, start the app with more memory, for example `--memory 32M`.
