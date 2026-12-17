# AUR packaging

The AUR package builds from source with cargo and installs straight into the
system. There is no installer on Linux: `makepkg` and `pacman` do that job.

```
cd packaging/aur
makepkg -si
```

`sha256sums` is `SKIP` until there is a tagged release to hash. Once a tag
exists, replace it with the real digest:

```
makepkg -g >> PKGBUILD
```

Installed files:

| Path | What |
| --- | --- |
| `/usr/bin/alterion-open-project` | the editor |
| `/usr/bin/alterion-launcher` | the splash that starts it, beside it |
| `/usr/bin/alterion-mcp` | the bridge an AI assistant starts, see `docs/MCP.md` |
| `/usr/share/applications/…desktop` | menu entry, starts the launcher, opens `.aprj` files |
| `/usr/share/icons/hicolor/scalable/apps/…svg` | the icon |
| `/usr/share/mime/packages/…xml` | registers `.aprj`, matched on its `APRJ` magic |

There is no webview dependency. The window is drawn by gpui, which needs
`libxcb`, `libxkbcommon`, `libxkbcommon-x11` and `fontconfig` at run time, and
the binaries are built by `cargo build --release -p aop-app -p aop-launcher`, and the
assistant bridge by `cargo build --release -p alterion-mcp` in the shared app shell
(`alterion-open-app-shell`), which the PKGBUILD fetches beside the source.
