# Container

The [Containerfile](../Containerfile) builds ChatTower against musl into one
static program and puts it on an empty (`scratch`) image of about 11 MB. The
image holds only the program, an empty `/data` and `/tmp`: no shell, no package
manager, no libc. The certificates for HTTPS and the DNS lookups are inside the
program. It runs as user 10001, listens on port 8181 and stops at once on
SIGTERM.

Every step below shows Podman first, then Docker. Both were tried: Podman 6.2
(rootless) and Docker 29.

- [The ready-made image](#the-ready-made-image)
- [Build the image](#build-the-image)
- [Run it](#run-it)
- [Start at boot](#start-at-boot)
- [Memory](#memory)
- [Compose](#compose)
- [MySQL instead of SQLite](#mysql-instead-of-sqlite)
- [A private certificate](#a-private-certificate)
- [Updates and backups](#updates-and-backups)
- [Other CPUs](#other-cpus)
- [What doesn't work in a container](#what-doesnt-work-in-a-container)

## The ready-made image

Each release publishes an image for x86_64 and aarch64 at
`ghcr.io/eelgaev/chattower`. The tag `latest` is the newest release, and a
version such as `0.1.0` stays the same. Use it in place of `chattower` in the
commands below, or pull it first:

```sh
podman pull ghcr.io/eelgaev/chattower:0.1.0
```

```sh
docker pull ghcr.io/eelgaev/chattower:0.1.0
```

For other CPUs, build the image yourself.

## Build the image

```sh
git clone https://github.com/eelgaev/chattower
cd chattower
```

Podman finds the `Containerfile` by itself:

```sh
podman build -t chattower .
```

Docker looks for a `Dockerfile`, so name the file:

```sh
docker build -f Containerfile -t chattower .
```

The build compiles everything inside the container and takes several minutes.
It works with Docker's BuildKit and with its older builder, so no `buildx` is
needed. The image is for the CPU of the computer that builds it; for another
one, see [Other CPUs](#other-cpus).

## Run it

Podman:

```sh
podman run -d --name chattower -p 8181:8181 -v chattower:/data chattower
```

Docker:

```sh
docker run -d --name chattower -p 8181:8181 -v chattower:/data --restart unless-stopped chattower
```

Open http://localhost:8181 and create the first account: it becomes the admin,
so do this before others can reach it.

- `-v chattower:/data` keeps the database, API keys included, in a named
  volume. Without it, everything is lost with the container.
- Options go after the image name, as on the command line, for example
  `… chattower --memory 32M`. See `chattower --help`.
- Stop it with `podman stop chattower` or `docker stop chattower`. The logs are
  in `podman logs chattower` or `docker logs chattower`.

### Only for this computer

Behind nginx on the same host, publish the port on the loopback address only:

```sh
podman run -d --name chattower -p 127.0.0.1:8181:8181 -v chattower:/data chattower
```

```sh
docker run -d --name chattower -p 127.0.0.1:8181:8181 -v chattower:/data --restart unless-stopped chattower
```

Then follow [HTTPS with nginx](nginx.md) with `server 127.0.0.1:8181;` in the
upstream block.

### A folder instead of a named volume

The program runs as user 10001, so the folder must belong to that user.

With rootless Podman, `:U` hands the folder to the user inside the container,
and `:Z` labels it for SELinux on Fedora, RHEL and their relatives:

```sh
mkdir -p ~/chattower-data
podman run -d --name chattower -p 8181:8181 -v ~/chattower-data:/data:U,Z chattower
```

With Docker, give the folder to user 10001 first:

```sh
sudo mkdir -p /srv/chattower
sudo chown 10001:10001 /srv/chattower
docker run -d --name chattower -p 8181:8181 -v /srv/chattower:/data --restart unless-stopped chattower
```

## Start at boot

**Podman** starts containers at boot through systemd, with a Quadlet file. For
a rootless container, save this as
`~/.config/containers/systemd/chattower.container` (as root:
`/etc/containers/systemd/chattower.container`):

```ini
[Unit]
Description=ChatTower

[Container]
Image=localhost/chattower
ContainerName=chattower
PublishPort=127.0.0.1:8181:8181
Volume=chattower:/data
Exec=--memory 8M
PodmanArgs=--memory 48m

[Service]
Restart=always

[Install]
WantedBy=default.target
```

```sh
systemctl --user daemon-reload
systemctl --user start chattower
loginctl enable-linger "$USER"
```

`enable-linger` keeps a rootless container running after you log out and starts
it at boot. As root, leave out `--user` and the last line.

**Docker** starts it again at boot by itself with `--restart unless-stopped`,
as in the commands above, as long as the Docker service starts at boot:

```sh
sudo systemctl enable docker
```

## Memory

ChatTower keeps itself to 8 MB by default; its `--memory` option changes that.
The container's own limit is a second line, for the whole process. Set it
somewhat higher, since the program's code and the kernel's buffers for its
connections count too:

```sh
podman run -d --name chattower -p 8181:8181 -v chattower:/data --memory 64m chattower --memory 32M
```

```sh
docker run -d --name chattower -p 8181:8181 -v chattower:/data --memory 64m --restart unless-stopped chattower --memory 32M
```

The first `--memory`, before the image name, belongs to Podman or Docker; the
second belongs to ChatTower. See what it uses with `podman stats` or
`docker stats`.

## Compose

`compose.yaml` next to the `Containerfile`:

```yaml
services:
  chattower:
    build:
      context: .
      dockerfile: Containerfile
    image: chattower
    command: ["--memory", "8M"]
    ports:
      - "127.0.0.1:8181:8181"
    volumes:
      - chattower:/data
    mem_limit: 48m
    restart: unless-stopped

volumes:
  chattower:
```

```sh
podman compose up -d
```

```sh
docker compose up -d
```

`podman compose` runs `podman-compose` or `docker-compose`, whichever is
installed.

## MySQL instead of SQLite

`--database` takes a file that holds only the address of the database. Mount it
read-only:

```sh
echo 'mysql://chattower:secret@db.example.com/chattower' > database.txt
chmod 600 database.txt
```

```sh
podman run -d --name chattower -p 8181:8181 -v chattower:/data \
  -v ./database.txt:/database.txt:ro,U chattower --database /database.txt
```

```sh
sudo chown 10001:10001 database.txt
docker run -d --name chattower -p 8181:8181 -v chattower:/data --restart unless-stopped \
  -v ./database.txt:/database.txt:ro chattower --database /database.txt
```

## A private certificate

For an LLM server with a self-signed or company certificate, mount the
certificate (PEM) and pass `--trust-cert`:

```sh
podman run -d --name chattower -p 8181:8181 -v chattower:/data \
  -v ./my-ca.pem:/my-ca.pem:ro chattower --trust-cert /my-ca.pem
```

```sh
docker run -d --name chattower -p 8181:8181 -v chattower:/data --restart unless-stopped \
  -v ./my-ca.pem:/my-ca.pem:ro chattower --trust-cert /my-ca.pem
```

## Updates and backups

Build the new image, then replace the container. The data stays in the volume:

```sh
git pull
podman build -t chattower .
podman rm -f chattower
podman run -d --name chattower -p 8181:8181 -v chattower:/data chattower
```

```sh
git pull
docker build -f Containerfile -t chattower .
docker rm -f chattower
docker run -d --name chattower -p 8181:8181 -v chattower:/data --restart unless-stopped chattower
```

With the Quadlet file, `systemctl --user restart chattower` after the build is
enough.

Back up the volume into `chattower-data.tgz` in the current folder. Stop
ChatTower first, so the database is not written to while it is copied:

```sh
podman stop chattower
podman run --rm -v chattower:/data:ro -v .:/backup docker.io/library/alpine tar czf /backup/chattower-data.tgz -C /data .
podman start chattower
```

```sh
docker stop chattower
docker run --rm -v chattower:/data:ro -v "$PWD":/backup alpine tar czf /backup/chattower-data.tgz -C /data .
docker start chattower
```

## Other CPUs

Both build for another CPU in an emulator, through QEMU's binfmt support
(`qemu-user-static` on Debian, `qemu-user-static-binfmt` on Arch). It is slow,
since Rust compiles everything in the emulator, but needs nothing else.

Podman, one image per CPU, then one name for all of them:

```sh
podman build --platform linux/arm64 -t chattower:arm64 .
podman build --platform linux/arm/v7 -t chattower:armv7 .
podman manifest create chattower:multi chattower:arm64 chattower:armv7
podman manifest push chattower:multi docker://registry.example.com/chattower
```

Or in one go: `podman build --platform linux/arm64,linux/arm/v7 --manifest chattower:multi .`

Docker needs `buildx` for this:

```sh
docker buildx build --platform linux/arm64,linux/arm/v7 -f Containerfile -t registry.example.com/chattower --push .
```

The image this builds on exists for `linux/amd64`, `linux/arm64`,
`linux/arm/v7`, `linux/arm/v6`, `linux/riscv64` and others. Only `linux/amd64`
has been tried so far.

## What doesn't work in a container

- **Running code** (Python, JavaScript, Lua) and the **coding agents** need
  [bubblewrap](install.md#the-sandbox), which isn't in the image and needs
  rights a container doesn't have. They stay off; everything else works.
- **Projects in a folder on the server** see only what is mounted into the
  container.
