## Download

| System | File |
|---|---|
| macOS 11 or later, Apple Silicon (M1 or later) | `eldir-@VERSION@-macos-aarch64.dmg` |
| Windows 10 or later, x64 | `eldir-@VERSION@-windows-x86_64.zip` |
| Linux x64 with glibc 2.35 or later (Ubuntu 22.04, Debian 12, and newer) | `eldir-@VERSION@-linux-x86_64.tar.gz` |

`SHA256SUMS.txt` has the SHA-256 checksum of each file.

Eldir does not run on Intel Macs. The last version for Intel Macs is 0.2.1.
On an Intel Mac, do not install this update.

## Install

**macOS.** Open the `.dmg` and drag Eldir onto Applications. Apple has not
notarized the app, so on the first start macOS says that it cannot verify the
app. Click Done, open System Settings > Privacy & Security, and click
**Open Anyway** next to Eldir. Or run this command one time:

```sh
xattr -dr com.apple.quarantine /Applications/Eldir.app
```

**Windows.** Extract the `.zip` and run `eldir.exe`. The exe has no code
signature, so SmartScreen can show "Windows protected your PC". Click
**More info**, then **Run anyway**.

**Linux.** This command installs the app, its menu entry, and its icon in
`~/.local`:

```sh
tar -xzf eldir-@VERSION@-linux-x86_64.tar.gz -C ~/.local --strip-components=1
```

`~/.local/bin` must be on your `PATH`. The app needs a Vulkan driver, and the
`libxkbcommon-x11` and `libwayland-client` libraries that most desktops have.
To read a serial port, your user must be in the `dialout` group (or `uucp` on
Arch Linux).
