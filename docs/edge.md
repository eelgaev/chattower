# Small and edge devices

ChatTower is made for machines where memory is tight: single-board computers,
NAS boxes and small servers. The program is static, so the device needs no
libraries, no Python and no container runtime: copy one file and start it.

> [!WARNING]
> So far ChatTower has been tried on x86-64, and on 64-bit ARM in an emulator.
> The other builds on this page follow the same steps but have not been tried
> yet. Please open an issue with what you find.

## Build on another computer

Compiling ChatTower takes a few GB of memory and a long time, more than most
boards have. Build it on your normal computer for the board's CPU instead. The
web page inside is the same for every CPU, so Node.js is only needed there.

```sh
rustup target add armv7-unknown-linux-gnueabihf
make TARGET=armv7-unknown-linux-gnueabihf CROSS=arm-linux-gnueabihf-gcc
scp chattower-armv7-unknown-linux-gnueabihf board:chattower
```

The C compiler (`CROSS`) is a package of your distribution:

| CPU | `TARGET` | Debian, Ubuntu | Arch |
|---|---|---|---|
| ARMv6 | `arm-unknown-linux-gnueabihf` | see [ARMv6](#armv6) | see [ARMv6](#armv6) |
| ARMv7 | `armv7-unknown-linux-gnueabihf` | `gcc-arm-linux-gnueabihf` | `arm-linux-gnueabihf-gcc` (AUR) |
| AArch64 | `aarch64-unknown-linux-gnu` | `gcc-aarch64-linux-gnu` | `aarch64-linux-gnu-gcc` |
| RISC-V 64 | `riscv64gc-unknown-linux-gnu` | `gcc-riscv64-linux-gnu` | `riscv64-linux-gnu-gcc` |

With `qemu-user` you can start the result on your computer before copying it:

```sh
qemu-arm ./chattower-armv7-unknown-linux-gnueabihf --version
```

## Which build for my device

Run `uname -m` on the device. The program is static, so only the kernel
counts, not whether the rest of the system is 32 or 64 bits.

| `uname -m` | `TARGET` |
|---|---|
| `armv6l` | `arm-unknown-linux-gnueabihf`, see [ARMv6](#armv6) |
| `armv7l` | `armv7-unknown-linux-gnueabihf` |
| `aarch64` | `aarch64-unknown-linux-gnu` (an ARMv7 build also runs) |
| `riscv64` | `riscv64gc-unknown-linux-gnu` |
| `x86_64` | `x86_64-unknown-linux-gnu` |

### ARMv6

Raspberry Pi 1, Zero and Zero W. These need care, because the usual
`arm-linux-gnueabihf-gcc` of Debian and Ubuntu makes ARMv7 code, and a program
built with it stops with `Illegal instruction` on these boards. Use a C
compiler made for ARMv6, for example one built with
[crosstool-NG](https://crosstool-ng.github.io/) for `armv6-rpi-linux-gnueabihf`:

```sh
rustup target add arm-unknown-linux-gnueabihf
make TARGET=arm-unknown-linux-gnueabihf CROSS=armv6-rpi-linux-gnueabihf-gcc
```

Check the result before you copy it: this must say `v6`.

```sh
readelf -A chattower-arm-unknown-linux-gnueabihf | grep Tag_CPU_arch:
```

A Zero has 512 MB of memory and one slow core. ChatTower itself fits easily;
leave code execution and the coding agents off.

### ARMv7

Arch Linux ARM calls it `armv7h`; Debian, Raspberry Pi OS and Armbian call it
`armhf`. Raspberry Pi 2, many Allwinner boards (Orange Pi, Banana Pi), Odroid
XU4, BeagleBone, and older ARM NAS models.

### AArch64

Raspberry Pi 3, 4, 5 and Zero 2 W with a 64-bit system, Rockchip boards (Rock,
Orange Pi 5, Radxa), Jetson, newer ARM NAS models and ARM cloud servers.

### RISC-V

StarFive VisionFive 2, Milk-V, Banana Pi BPI-F3, Lichee and other `riscv64`
boards. Debian, Ubuntu and Armbian have RISC-V images. The `gc` in the target
is the instruction set every Linux RISC-V board has.

## Raspberry Pi OS

- **32-bit system, 64-bit kernel.** On a Pi 4 or 5, the 32-bit Raspberry Pi OS
  starts a 64-bit kernel, so `uname -m` says `aarch64` and the AArch64 build
  runs. `dpkg --print-architecture` shows `armhf` for the rest of the system;
  that does not matter for ChatTower.
- **No clock.** Most Pis have no battery clock, so the time is wrong until the
  network sets it. Until then, HTTPS to cloud models fails. Let systemd wait
  for it: add `After=time-sync.target` and `Wants=time-sync.target` to the
  `[Unit]` part of the service from [install.md](install.md#start-at-boot), and
  run `systemctl enable systemd-time-wait-sync`.
- **The SD card.** See [Storage](#sd-cards-and-flash-storage).

## Armbian

- **Logs in memory.** Armbian keeps `/var/log` in memory and writes it to the
  card now and then. Keep ChatTower's data elsewhere, for example
  `/var/lib/chattower` as in the service from install.md, never in `/var/log`
  or `/tmp`.
- **Move off the card.** `armbian-install` moves the system to eMMC, NVMe or a
  USB disk. That is the best way to stop wearing out the SD card.
- **Little memory.** Armbian turns on zram swap. That is fine for ChatTower,
  which stays within its limit anyway.

## Arch Linux ARM

Builds are called `armv7h` and `aarch64`. Arch Linux ARM no longer supports
ARMv6, so a Pi 1 or Zero needs Raspberry Pi OS. `pacman -S bubblewrap` gives
the sandbox.

## SD cards and flash storage

SD cards and eMMC wear out from writing. With the built-in SQLite, every reply
writes about 0.12 MB. Two ways around it:

- Keep the data on a USB disk: `--data /media/usb/chattower`.
- Use a MySQL or MariaDB database on another computer, see
  [install.md](install.md#mysql-or-mariadb). Then the device writes nothing for
  replies.

Files of normal chats are never stored; only project files are.

## Synology

- **Which build.** It depends on the model: Intel and AMD models take the plain
  `make`, most `j`, `play` and `value` models have a Realtek ARM processor
  (AArch64), and some older ones are ARMv7. Synology's
  [list of models and processors](https://www.synology.com/knowledgebase/DSM/tutorial/General/What_kind_of_CPU_does_my_NAS_have)
  says which, so does Control Panel > Info Center, or `uname -m` over SSH
  (Control Panel > Terminal & SNMP).
- **Where.** Put the program and its data in a shared folder, for example
  `/volume1/chattower/chattower` with `--data /volume1/chattower/data`.
- **Start at boot.** Control Panel > Task Scheduler > Create > Triggered Task >
  User-defined script, event "Boot-up". Run it as a normal user, not `root`:

  ```sh
  /volume1/chattower/chattower --data /volume1/chattower/data --listen 127.0.0.1:8181
  ```

- **HTTPS.** Control Panel > Login Portal > Advanced > Reverse Proxy: from
  `https://chat.example.com` to `http://localhost:8181`. Get a certificate under
  Control Panel > Security > Certificate. Replies stream through it as they
  are written.
- **No sandbox.** DSM has no bubblewrap, so code execution and the coding
  agents stay off.

## QNAP

- **Which build.** Intel and AMD models take the plain `make`. ARM models have
  an Annapurna Labs or Realtek processor: `uname -m` over SSH says whether that
  is ARMv7 or AArch64.
- **Where.** In a shared folder, for example `/share/chattower`.
- **Start at boot.** QTS resets its own startup files at every boot, so use
  `autorun.sh`: turn on Control Panel > Hardware > General > "Run user defined
  startup processes (autorun.sh)", then add the ChatTower line to the script as
  QNAP describes in
  [Running your own application at startup](https://www.qnap.com/en/how-to/faq/article/running-your-own-application-at-startup).
  Start it in the background and log to a file, so you can see whether it ran:

  ```sh
  /share/chattower/chattower --data /share/chattower/data --listen 127.0.0.1:8181 >> /share/chattower/log.txt 2>&1 &
  ```

- **HTTPS.** QTS 5.0 and newer have a reverse proxy under Control Panel >
  Network & File Services > Network Access > Reverse Proxy. On older versions,
  put nginx in front on another machine.
- **No sandbox.** QTS has no bubblewrap, so code execution and the coding
  agents stay off.

## Memory

The app uses at most 8 MB by default, and people wait in line when that is
full instead of the app crashing. `--memory` gives it more or less room; the
README has the [numbers](../README.md#8-mb-measured).

Features that start other programs (code execution, Claude Code, Codex,
opencode, git) need memory of their own outside that limit. All of them are
off until an admin turns them on.

## The sandbox

Code execution and the coding agents need
[bubblewrap](https://github.com/containers/bubblewrap) 0.8 or newer. Raspberry
Pi OS, Armbian, Debian and Arch Linux ARM have it as `bubblewrap`. Without it
those features refuse to start and everything else works.
