# Building ChatTower

You need Rust, Node.js and a C compiler. The result is one executable without
any dependencies.

```sh
make
```

The program is `./chattower`.

## Other CPUs

ChatTower builds for any Linux target that Rust supports. On the machine
itself, a plain `make` is enough. To build on another computer, add the target
with rustup and give the C compiler for that CPU (SQLite and ring have C
parts):

```sh
rustup target add riscv64gc-unknown-linux-gnu
make TARGET=riscv64gc-unknown-linux-gnu CROSS=riscv64-linux-gnu-gcc
```

The program is `./chattower-riscv64gc-unknown-linux-gnu`. Some common targets:

| CPU | `TARGET` | `CROSS` |
|---|---|---|
| 64-bit ARM | `aarch64-unknown-linux-gnu` | `aarch64-linux-gnu-gcc` |
| 32-bit ARM (armv7, hard float) | `armv7-unknown-linux-gnueabihf` | `arm-linux-gnueabihf-gcc` |
| 64-bit RISC-V | `riscv64gc-unknown-linux-gnu` | `riscv64-linux-gnu-gcc` |
| 64-bit LoongArch | `loongarch64-unknown-linux-gnu` | `loongarch64-linux-gnu-gcc` |

`rustup target list` shows all of them. With `qemu-user` you can start the
result on your own computer first, for example
`qemu-riscv64 ./chattower-riscv64gc-unknown-linux-gnu --version`.

So far only x86-64, and 64-bit ARM in an emulator, have been tried.

## Older x86-64 CPUs

Rust builds for the plain x86-64 level, which every 64-bit PC since 2003 runs.
A static build also copies in the C library of the computer it was built on,
and some distributions build theirs for newer CPUs only: CachyOS for
x86-64-v3 or v4, and Red Hat Enterprise Linux 10 and its rebuilds for v3. Such
a program stops with "illegal instruction" on an older CPU, for example a Xeon
or Core i7 from before 2013 (no AVX2).

To see which levels a computer runs, look for the ones marked "supported":

```sh
/lib64/ld-linux-x86-64.so.2 --help | grep x86-64-v
```

For those computers, build in a container, which uses Alpine's musl, built for
the plain level. Then copy the program out:

```sh
podman build -t chattower .
podman create --name chattower-out chattower
podman cp chattower-out:/chattower ./chattower
podman rm chattower-out
```

With Docker, the same commands start with `docker`, and the first one is
`docker build -f Containerfile -t chattower .`.

## macOS

A plain `make` works on a Mac too (Xcode's command line tools give the C
compiler), and the program is `./chattower` as on Linux. It is not static, but
it only needs what every Mac has.

Everything runs except the sandbox, which needs bubblewrap and so Linux: running
Python, JavaScript and Lua, git projects, and Claude Code, Codex and opencode
answer that the sandbox needs Linux. `make mem` also needs Linux. For those,
run ChatTower on a Linux machine or in a Linux VM with
[bubblewrap](install.md#the-sandbox); the [container](container.md) doesn't
have the sandbox either.

## Windows

Windows isn't a target we test. Use WSL 2, where ChatTower is a Linux program
and everything works, the sandbox included, or the [container](container.md).

A Windows program can be built from Linux, with MinGW and Rust's
`x86_64-pc-windows-gnu` target:

```sh
rustup target add x86_64-pc-windows-gnu
make TARGET=x86_64-pc-windows-gnu CROSS=x86_64-w64-mingw32-gcc
```

The result is `chattower-x86_64-pc-windows-gnu.exe`. It has been run only under
Wine, not on a real Windows computer. As on macOS, the sandbox doesn't run, so
code execution, git projects and coding agents don't either.

## Two builds

- `make` (or `make embed`) makes one program with the page (HTML, JS, CSS) inside, compressed.
  `build.rs` builds the page with npm and puts it in. Nothing else is needed.
- `make build` makes the program without the page, and the page in `web/dist`.
  nginx or another web server serves the page and passes `/api/` on to the
  program, see [nginx.md](nginx.md#with-make-build).

## Working on it

`make dev` runs the server and the frontend with live reload. `make help`
lists the rest. `make mem` guards the memory limit; run it after every change to the
server.

All database code is in `src/store`, written with the query builder of SeaORM.
One schema serves both databases, and a test makes sure that nobody adds SQL.
