# Privacy

This page describes what eonRS (the Windows launcher, `eonrs-cli`, and `eonrs-boot`) sends over the internet, to whom, and how to turn it off. It is written directly from the code in this repository.

In short:

- **No accounts, no sign-in, no telemetry.** There are no analytics, no automatic update pings, and no crash-report uploads.
- **Your files stay on your PC.** Your game dump, generated code, settings, replays, and boot reports stay local (`<work>` and `%LOCALAPPDATA%\eonRS`).
- **Offline by default.** The recompiled game (`eonrs-boot`) and CLI (`eonrs-cli`) make **no network connections at all**.
- The **only** network feature in the entire project is the launcher's **Browse community mods** tab, which is only used when you explicitly open it.

## Connections at a glance

| What | Goes to | When it runs | Turn it off |
|---|---|---|---|
| Community mod list (`resolved.json`) | GitHub (`raw.githubusercontent.com`, `lovinitvernon/oras-modkit`) | Only when you open **Mods → Browse community mods** or click **Refresh** | Do not open the Browse tab |
| Community mod downloads (`.zip`) | GitHub releases (`github.com`, `*.githubusercontent.com`) | Only when you click **Install** / **Update** and confirm the dialog | Do not install community mods |
| `eonrs-boot` (the game) & `eonrs-cli` | Nowhere | Never | Always offline |

## Community mod hub (`launcher/Services/ModHub.cs`)

- **What it is for:** showing the community mod catalog under **Mods → Browse community mods** and downloading `.zip` mod packages you choose to install.
- **When:** the list is fetched only when you open the **Browse community mods** tab (or press **Refresh**). A mod `.zip` is downloaded only after you click **Install** (or **Update**) and confirm the prompt.
- **What is sent:** a plain HTTPS request with no cookies, no credentials, and no user or machine identifier. GitHub sees your IP address as it does for any HTTPS request to GitHub.
- **Verification:** every redirect is checked for HTTPS, downloads are size-capped, and every downloaded `.zip` is verified against the SHA-256 hash listed in `resolved.json` before `eonrs-cli` inspects and installs it.
- **Who runs it:** GitHub (Microsoft) hosts the `oras-modkit` list and each mod author's GitHub release. Community mods are not reviewed by the eonRS maintainers; install only mods from authors you trust.

## Local files

- Launcher settings: `%LOCALAPPDATA%\eonRS\Launcher\settings.json`
- Installed mods: `%LOCALAPPDATA%\eonRS\mods` (or your custom folder in Settings)
- Prepared game data, lifted Rust shards, and boot reports: `<work>` (`$EONRS_WORK_DIR`, else `%TEMP%\eonRS`)
- Developer replay recordings (opt-in `--dev-record` only): `replays\auto\` — these contain only button/touch timings and frame hashes, never game data.

This page is updated whenever the software's network behaviour changes. Its full history is in this repository.
