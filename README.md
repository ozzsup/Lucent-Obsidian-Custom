# Lucent Obsidian Custom

A Windows 10/11 x64 dock built on [Lucent Obsidian 3.0.26](https://github.com/Ayoub-Yone/Lucent-Obsidian/tree/d0f1c156ae74ae7d9313a38006f73b6f6f9d93f9). This independent fork keeps persistent shortcuts on the left and puts other running apps after a divider. It starts with a fresh, Russian-language layout. Choose another language in Settings or use `--lang en`.

## Using the dock

- Use **+** to choose an application or shortcut. You can also drop a file on the bar or right-click an app to pin or unpin it. Steam helper windows and versioned launcher paths are grouped with their pinned application.
- Use the arrow on a window preview to send that window to the next monitor. The app menu also moves the first window in its group.
- The bar hides over maximized or full-screen windows on their own display. Pause at the docked edge to reveal it. A game can suppress edge reveal. Maximized windows use the entire work area by default.
- Click the time for a compact month grid. Wi-Fi, network rates, keyboard layout, case lighting and the Recycle Bin are separate tiles. Windows handles confirmation when emptying the bin.
- **Visible in captures** keeps the dock available to screen sharing tools such as AnyDesk. It samples a narrow live strip beside the dock to avoid capturing the dock recursively. Colors are smoothed spatially and text contrast follows each tile. A strip is an approximation of the pixels under the dock. The explicit `--snapshot` option still freezes the backdrop.

## Build and first run

Use stable Rust for x64 Windows MSVC, Visual Studio C++ Build Tools and a Windows SDK. The repository contains source code. There is no installer or automatic installation from upstream releases.

```powershell
cargo build --locked --release --bin lucent-obsidian-custom
cargo test --locked --workspace --exclude glyphon --no-run
```

The executable is `target\release\lucent-obsidian-custom.exe` unless you set `CARGO_TARGET_DIR`. Save your work and exit any existing Lucent dock normally before trying it. The fork checks for a running Lucent instance and will refuse to compete for control of the taskbar. For a first look with the Windows taskbar still visible, run

```powershell
.\target\release\lucent-obsidian-custom.exe --keep-taskbar --lang en
```

A normal launch can hide the Windows taskbar. Use **Restore taskbar and exit** in the dock menu to exit. To go back to an older installation, exit the fork first, then start the original application. The fork stores data under `%APPDATA%\lucent-obsidian-custom`. It does not import an existing installation on startup. Launch at login is off by default.

## Privacy and integrations

This is desktop shell software. It can use DXGI screen capture, shell hooks, global shortcuts, notifications, clipboard features and network services. Review optional integrations before enabling them. Do not share your database, exported settings or unredacted diagnostics.

Local AI CLI credential access requires explicit opt-in. Manual provider keys take precedence. Renew Claude credentials in the official CLI. Importing a layout or profile preserves local consent, elevation and startup choices. The update check only compares upstream releases on request.

The lighting widget is an optional client for **NightLighting**. It expects session events `Local\NightLighting.Trigger`, `Local\NightLighting.Day` and `Local\NightLighting.Night` and checks `HKCU\Software\NightLighting\Mode` for `Day` or `Night`. Without a compatible listener the control reports that it is unavailable. The hardware controller and device profiles are separate from this project.

## Verification

The [Windows checks](.github/workflows/build.yml) build the binary and run selected tests without taking over a desktop. The repository also contains upstream tests for real hardware and desktop APIs. Review their scope before running the full suite. Remote capture, display changes, hardware lighting and shell behavior need a Windows desktop test before deployment.

## Contributors

Code in Lucent Obsidian came from these people, through pull requests:

[levox00](https://github.com/levox00) · [Torfiy](https://github.com/Torfiy) · [74benet](https://github.com/74benet) · [xzcrpw](https://github.com/xzcrpw) · [Rutra09](https://github.com/Rutra09) · [gomeslxy](https://github.com/gomeslxy) · [QJChen-CN](https://github.com/QJChen-CN) · [enwying](https://github.com/enwying)

## Thanks

To everyone who reported bugs and tested fixes on GitHub:

[antocaffa](https://github.com/antocaffa) · [Danat3](https://github.com/Danat3) · [danielc1304](https://github.com/danielc1304) · [DejaVuDarren](https://github.com/DejaVuDarren) · [dxrksin](https://github.com/dxrksin) · [F1nty-tech](https://github.com/F1nty-tech) · [gethetheh](https://github.com/gethetheh) · [IMMENSE-BUILDER](https://github.com/IMMENSE-BUILDER) · [Itsdawid14](https://github.com/Itsdawid14) · [knmaomao](https://github.com/knmaomao) · [Mete682](https://github.com/Mete682) · [mitoisgrowing](https://github.com/mitoisgrowing) · [ppholl](https://github.com/ppholl) · [SifouByte](https://github.com/SifouByte) · [tideter](https://github.com/tideter) · [TotallyNotSeif](https://github.com/TotallyNotSeif) · [worldwide22](https://github.com/worldwide22) · [xoteqh](https://github.com/xoteqh) · [zoyadzaka](https://github.com/zoyadzaka)

## License

[MIT](LICENSE). See [CREDITS.md](CREDITS.md).
