# Credits

eonRS is built by its contributors alongside the broader 3DS reverse-engineering and Rust ecosystems.

## Companion projects

- **[oras-decomp](https://github.com/lovinitvernon/oras-decomp)** — matching decompilation of Pokémon Omega Ruby & Alpha Sapphire, whose matched C++ functions verify and replace lifted functions in eonRS.
- **[oras-modkit](https://github.com/lovinitvernon/oras-modkit)** — mod tooling and the community mod hub integrated into the launcher.

## Documentation & reference research

- **[3dbrew](https://www.3dbrew.org/)** — community documentation of the Nintendo 3DS kernel, SVCs, IPC services, PICA200 GPU, and file formats.
- **[Azahar](https://github.com/azahar-emu/azahar)** / Citra documentation and hardware behaviour references (used for clean-room cross-checking; no GPL emulator runtime code is copied into eonRS).
- **[GodMode9](https://github.com/d0k3/GodMode9)** — used by players to dump their own 3DS cartridges, updates, and system fonts.
- **[Unicorn Engine](https://www.unicorn-engine.org/)** & **[Capstone](https://www.capstone-engine.org/)** — used in offline cross-check scripts (`scripts/verify_arm_ref_unicorn.py`) to verify the reference ARM interpreter.

## Key libraries & toolchains

- **Rust crates:** [wgpu](https://wgpu.rs/) (GPU PICA200 backend), [winit](https://github.com/rust-windowing/winit) & [softbuffer](https://github.com/rust-windowing/softbuffer) (live window), [gilrs](https://gitlab.com/gilrs-project/gilrs) (gamepad input), [rayon](https://github.com/rayon-rs/rayon) (parallel vertex and tile-band shading), [serde](https://serde.rs/) / `serde_json` / `toml`, [rusqlite](https://github.com/rusqlite/rusqlite), [thiserror](https://github.com/dtolnay/thiserror), [zip](https://github.com/zip-rs/zip-rs).
- **Windows launcher:** [.NET 10](https://dotnet.microsoft.com/) and WPF.

All third-party libraries keep their respective licences.
