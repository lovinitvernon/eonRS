# Security

eonRS parses complex binary formats (`.3ds`, `.cci`, `.cia`, ExeFS, RomFS, CRO0 modules, 3DS shared fonts, and `.zip` mod archives) and executes statically recompiled native code on your PC. A bug in how these files are parsed or extracted, or in how guest memory is bounded, can be a security issue.

## Reporting a vulnerability

If you find a security issue, please report it privately through the repository's **Security** tab (**Report a vulnerability**) on GitHub (`lovinitvernon/eonRS`). Do not open a public issue.

Please include:
- the commit or release version
- steps to reproduce (or a minimal crafted input)
- what happened vs. what you expected

We will investigate, work on a fix, and credit you in the release notes if you wish.

## What counts as a security issue

- A crafted `.3ds`, `.cci`, `.cia`, `.cro`, font file, or mod `.zip` that causes memory corruption, arbitrary code execution, or path traversal in `eonrs-loader`, `eonrs-mods`, `eonrs-cli`, or the launcher.
- The launcher or `eonrs-cli` writing files outside the user's chosen data or mods folder (e.g. zip-slip in mod installation).
- Guest code escaping `GuestMemory` bounds into host memory in `eonrs-cpu` or `eonrs-runtime`.
- The community mod downloader accepting non-HTTPS URLs or bypassing SHA-256 verification.

Normal game crashes, lift gaps, HLE bugs, and graphics issues should be reported through regular GitHub Issues.

Only the current `main` branch receives fixes.
