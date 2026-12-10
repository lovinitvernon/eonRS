# Mods

The launcher's **Mods** page lists the mods in the mods folder, turns them on and off, sets
their load order and shows missing dependencies and conflicts. **Play does not apply mods
yet**: data and asset mods show as *Ready*, code mods as *Needs runtime*.

![Mods page](screenshots/mods-page.png)

## Where mods live

`%LOCALAPPDATA%\eonRS\mods` by default; change it under **Settings → Mods folder**. Each mod is
a folder or a `.zip` with a `mod.toml` at its root (or in the zip's one top folder). Drop a
`.zip` on the Mods page to install it: it is checked first and copied in as `<id>.zip`.

The enabled list and the order are saved in the launcher's settings.json
(`%LOCALAPPDATA%\eonRS\Launcher\settings.json`) as `EnabledMods` and `ModOrder`, next to
`ModsFolder`.

## Browsing community mods

**Mods → Browse community mods** lists the mods on the
[oras-modkit hub](https://github.com/lovinitvernon/oras-modkit/tree/main/hub), read from
`https://lovinitvernon.github.io/oras-modkit/hub/resolved.json`. The list is fetched only when
you open Browse or press **Refresh**; nothing else is sent, and there are no ratings or
telemetry. **Community mods are not reviewed by anyone.**

![Browse view](screenshots/mods-browse.png)

Each card shows the name, author, version, game, types and the hub's warnings (patches code,
carries its own machine code, replaces files, no licence, new repository). Mods you have
installed (same id) are marked, and so are ones with a newer version on the hub. Entries the
hub could not resolve (*coming soon*, broken package) are greyed out.

**Install** asks first and shows the warnings again. The launcher then downloads the release
`.zip` over https only (every redirect too), with no cookies or credentials and a 64 MB cap,
checks its SHA-256 against the hub list, and hands it to `install_mod` with that `sha256`,
which checks the hash again and runs the same checks as a dropped `.zip` (manifest, original
game files). **Update** does the same with `replace`, which swaps out the installed `<id>.zip`
only once the new package has passed; mods installed as folders are never replaced.

For screenshots and testing, `EonRS.Launcher.exe --page mods --hub-list <resolved.json>
--mods-dir <folder> --screenshot out.png` reads the list from a file and the mods from a
folder for that run only (`docs/screenshots/hub-sample-resolved.json` is a sample list).
The download path has local launcher unit tests (`launcher-tests/`, not tracked; `dotnet test`).

## mod.toml

```toml
id = "torchic-buff"            # a-z, 0-9, - and _
name = "Torchic buff"
author = "you"
version = "1.0.0"
game = "both"                  # as, or or both
type = "data"                  # data, assets or code, or a list: ["data", "assets"]
load_order = 0                 # optional: where a new mod goes before you reorder it
dependencies = ["other-mod"]   # optional: ids ("other-mod >= 1.0" is read as the id)
description = "..."            # optional
```

The layout is the oras-modkit one: `data/*.toml` for table edits, `assets/` for new RomFS
files or `.bps` patches, `code/*.toml` for code.bin patches. A folder whose `type` is not
declared is an error.

## Checks

- **Manifest**: every missing or wrong field is listed; unknown keys are errors.
- **Original files**: a mod may not contain an unmodified game file. **Prepare Game** (Setup)
  hashes every RomFS file of your base game and update into
  `<prepared folder>\original-hashes.json` (paths and SHA-256 only, about half a minute); every
  mod file of the same size is hashed and compared. Without that index, only code.bin, the
  exheader and the CROs in the prepared folder are checked.
- **Dependencies**: missing, disabled, invalid, or loading after the mod that needs them.
- **Conflicts**, between enabled mods: the same RomFS file (`assets/`), the same table field
  (`[pokemon.Torchic] base_speed`), the same text line, or the same code.bin function
  (`target` / `at`). The mod lower in the list wins. Names are compared as written, so
  `Torchic` and `255` are not yet seen as the same Pokémon.

## Bridge operations

All take optional `settings_path`, `mods_dir`, `prepared_dir` and `edition`, and the
list-returning ones answer with `{ mods, conflicts, dependency_problems, originals, summary }`.

| operation | payload | |
|---|---|---|
| `list_mods` | | every mod, in load order |
| `set_mod_enabled` | `id`, `enabled` | refuses mods with errors |
| `set_mod_order` | `order: [ids]` | first loads first |
| `check_conflicts` | | `{ conflicts, dependency_problems, ok }` |
| `install_mod` | `path` (a .zip), optional `sha256`, `replace` | refuses invalid mods and duplicate ids; with `sha256`, refuses a hash mismatch or a package over 64 MB; with `replace`, updates an installed `.zip` of the same id |

## Applying mods (not yet)

`launch` passes the enabled mods, in order, to `eonrs_mods::apply_mods(prepared_dir,
enabled_mods)` in `crates/eonrs-mods/src/apply.rs`. It applies nothing today. Its two marked
plug-in points are where oras-modkit will build a RomFS overlay for Ready mods, and where the
runtime hook API will register code patches.
