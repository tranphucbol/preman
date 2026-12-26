## Install

Already on preman? The app updates itself; nothing to do, except on Windows with v0.32.0 or earlier (see **Windows** below). For a new install, download the file for your machine from the table below.

| Platform              | File                                                                                                                                                                                                                                                             |
| :-------------------- | :--------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| macOS (Apple silicon) | [preman-desktop-@version@-aarch64-apple-darwin.dmg](@download@/preman-desktop-@version@-aarch64-apple-darwin.dmg)                                                                                                                                                |
| macOS (Intel)         | [preman-desktop-@version@-x86_64-apple-darwin.dmg](@download@/preman-desktop-@version@-x86_64-apple-darwin.dmg)                                                                                                                                                  |
| Windows x64           | [preman-desktop-@version@-x86_64-pc-windows-msvc-setup.exe](@download@/preman-desktop-@version@-x86_64-pc-windows-msvc-setup.exe)                                                                                                                                |
| Linux x64             | [preman-desktop-@version@-x86_64-unknown-linux-gnu.AppImage](@download@/preman-desktop-@version@-x86_64-unknown-linux-gnu.AppImage) or [preman-desktop-@version@-x86_64-unknown-linux-gnu.deb](@download@/preman-desktop-@version@-x86_64-unknown-linux-gnu.deb) |

**macOS**: the app is not notarized, so the first launch says _“preman” is damaged and can’t be opened_. Open the DMG, drag `preman.app` to `/Applications`, then clear the download attribute once and open preman as usual:

```sh
xattr -dr com.apple.quarantine /Applications/preman.app
```

**Windows**: v0.32.0 and earlier cannot update themselves. On one of those, run the setup file above once; your tabs and settings stay. SmartScreen says _Windows protected your PC_; click **More info**, then **Run anyway**.

**Linux**: run `chmod +x preman-desktop-*.AppImage`, then the AppImage, or `sudo apt install ./preman-desktop-*.deb`.

**CLI**: `npm i -g preman`, or take the archive for your system: [macOS (Apple silicon)](@download@/preman-@version@-aarch64-apple-darwin.tar.gz), [macOS (Intel)](@download@/preman-@version@-x86_64-apple-darwin.tar.gz), [Windows x64](@download@/preman-@version@-x86_64-pc-windows-msvc.zip), [Linux x64](@download@/preman-@version@-x86_64-unknown-linux-musl.tar.gz), [Linux arm64](@download@/preman-@version@-aarch64-unknown-linux-musl.tar.gz).

More in the [install guide](https://github.com/tranphucbol/preman/blob/main/docs/guide/install.md#running-the-unsigned-macos-app), including how [updates](https://github.com/tranphucbol/preman/blob/main/docs/guide/install.md#updates) work.
