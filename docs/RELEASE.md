# Release

A tag such as `v0.2.0` starts `.github/workflows/release.yml`. It builds the
app on macOS, Windows, and Linux, packs each build, and publishes a GitHub
release with the packages, `SHA256SUMS.txt`, `latest.json`, and notes. The
notes come from `packaging/release-notes.md`, and GitHub adds the merged pull
requests below them.

`latest.json` holds the version, the link to the release page, and the link
and SHA-256 of each package. Once a day the app reads it from the newest
release that is not a pre-release, and the title bar shows a button when the
version is newer (`crates/eldir/src/app/update.rs`). Version > Check for
updates… checks at once. The repository must stay public, or the app cannot
read the file. A change to the package names
must also change the names in the "Write latest.json" step. Each version of
Eldir reads the file, so keep its keys. Eldir 0.2.1 and earlier read the Mac
package from `macos-universal`, and later versions read `macos-aarch64`. Both
keys name the same Apple Silicon package.

## In-app update

From the title bar button, **Install update** downloads the package of the
system, checks it against the SHA-256 in `latest.json`, and puts it in place
of the running app (`crates/eldir/src/app/update/install.rs`). The button
then changes to **Restart to update**, which quits and opens the new version.
The restart waits while a recording runs.

| System | What the update changes | It cannot update when |
|---|---|---|
| macOS | It mounts the `.dmg`, copies `Eldir.app` next to the running app, and swaps the two folders. | The app runs from the disk image, or from a folder that macOS moved it to because the user never moved it out of Downloads ("App Translocation"). The error says to drag it to Applications. |
| Windows | It takes `eldir.exe` from the `.zip`, renames the running exe, and puts the new one in its place. | The folder of the exe does not let the user write, such as `C:\Program Files`. |
| Linux | It takes `bin/eldir` from the `.tar.gz` and replaces the running exe. The menu entry and the icon stay as they are. | The folder of the exe does not let the user write, such as `/usr/local/bin`. |

When an update fails, the button shows the reason and offers **Download in
the browser**. A file that the app downloads gets no quarantine flag on macOS
and no Mark of the Web on Windows, so the new version opens with no security
warning. The SHA-256 only shows that the download is complete and the same
as the one that the release job built: a person who can change the release
can change both files. To guard against that, sign each package with
minisign and put the public key in the app.

To test the install without a release, serve a `latest.json` and a package
with a higher version from another place, and start the app with
`ELDIR_UPDATE_URL` set to the link of that `latest.json`.

## Cut a release

1. Set the new version in `Cargo.toml` (`[workspace.package] version`), run
   `cargo check` to update `Cargo.lock`, and merge that change to `main`.
2. Tag the merge commit with the same version and a `v` in front, and push the
   tag:

   ```sh
   git switch main && git pull
   git tag v0.2.0
   git push origin v0.2.0
   ```

3. In about 15 minutes, the release is on the Releases page.

The workflow stops before it builds when the tag and `Cargo.toml` do not
agree, and the build stops when `Cargo.lock` has the old version. To try
again, delete the tag (`git push --delete origin v0.2.0`, then
`git tag -d v0.2.0`), fix the version, and tag again. A version with a suffix,
such as `0.2.0-rc.1`, becomes a pre-release.

To build the packages without a release, start the Release workflow by hand
on the Actions page. A pull request that changes `packaging/` or the workflow
also runs it. The packages are then in the `release-dry-run` artifact of the
run.

## Packages

| System | Package | Why |
|---|---|---|
| macOS | `Eldir.app` in a `.dmg`, for Apple Silicon only | A Mac user drags the app from a disk image onto Applications. The release job builds only Apple Silicon, so the macOS job takes about 12 minutes instead of 18 for a universal binary. Eldir 0.2.1 was the last version for Intel Macs. macOS 11 or later. |
| Windows | `eldir.exe` in a `.zip`, with the icon in the exe | The app is one file and keeps no state next to it, so it needs no installer. Unzip and run. |
| Linux | `.tar.gz` with `bin/`, `share/applications/`, and `share/icons/` | One `tar -C ~/.local --strip-components=1` installs the app, its menu entry, and its icon. Built on Ubuntu 22.04, so it runs on glibc 2.35 and newer. |

An AppImage is not built. It needs FUSE, which new Ubuntu releases do not
install, and the app must still use the Vulkan driver of the system. Add one,
or a `.deb`, when users ask for it.

The default icons in `packaging/icons/` come from two 1024×1024 squircle tiles:
`docs/design/app-icon.png` (dark, the package default) and
`docs/design/app-icon-light.png` (the light icon of Settings). The macOS and
Linux icons place the tile on Apple's 824 px icon grid with a soft drop shadow
so the icon matches the size of other icons in the Dock; the Windows `.ico`
files fill 96% of the canvas at 16–256 px. The classic pixel-art icon sources
remain in `docs/design/pixel/` for optional selection in Settings. After a
change to the app icon, run `packaging/icons/make-icons.sh` on a Mac with
ImageMagick and commit the results.

## Security warnings and code signing

The packages have no paid signature. They work, but on the first start:

- **macOS** says that Apple cannot verify the app. The user clicks
  **Open Anyway** in System Settings > Privacy & Security, or runs
  `xattr -dr com.apple.quarantine /Applications/Eldir.app`. The app has an
  ad-hoc signature only, which Apple Silicon needs to run it.
- **Windows** SmartScreen can say "Windows protected your PC". The user clicks
  **More info**, then **Run anyway**.
- **Linux** shows no warning.

To remove the warnings:

| Option | What it removes | What it needs |
|---|---|---|
| Apple Developer ID signing and notarization | The macOS warning | The Apple Developer Program (99 USD a year). A "Developer ID Application" certificate exported as a `.p12` with its password, and an App Store Connect API key (key ID, issuer ID, `.p8` file) for `notarytool`. These go into repository secrets. The workflow then signs with `codesign --options runtime --timestamp`, sends the `.dmg` to `xcrun notarytool submit --wait`, and runs `xcrun stapler staple`. |
| OV code signing certificate | The SmartScreen warning, after signed releases get a reputation from downloads | A certificate from a CA such as Sectigo, SSL.com, or DigiCert (about 150 to 300 USD a year), sold worldwide. The key must live in a hardware token or the CA's cloud HSM, so the workflow uses the CA's cloud signing service (for example SSL.com eSigner) with its credentials in repository secrets. |
| Azure Artifact Signing (formerly Trusted Signing) | The same as an OV certificate | A paid Azure subscription (9.99 USD a month). Microsoft verifies the identity, and today it accepts individuals only in the USA and Canada, and organizations only in some countries. Then `azure/artifact-signing-action` signs the exe in the workflow. |
| SignPath Foundation | The same as an OV certificate | Free, but only for open-source projects. The repository must be public. |

An EV certificate no longer skips the SmartScreen reputation step, so it does
not help more than OV. No Windows option removes the warning on the first
day; signing each release with the same identity removes it over time.

Signing does not block a release. Add it when the warnings stop users.
