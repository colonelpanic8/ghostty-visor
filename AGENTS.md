# ghostty-visor

Minimal Ghostty-powered GTK4 dropdown visor for Linux/Wayland with a
color-coded host sidebar and automatic Tailscale/SSH remoting.

## Structure

- `crates/ghostty-sys`: Rust FFI bindings to `libghostty-internal.so` (built
  hermetically by Nix from the patched embedded Ghostty fork).
- `crates/visor-core`: Pure, UI-independent core logic — TOML config,
  Tailscale (`tailscale status --json`) + `~/.ssh/config` host discovery,
  per-host color assignment and background tint blending, SSH + auto-tmux
  command generation, and reconnect backoff state machine.
- `crates/ghostty-visor`: GTK4 + `gdk4-wayland` + embedded Ghostty `GLArea`
  visor UI with per-machine color highlighting, lazy SSH connect, and
  keyboard-first switching.

## Invariants

- Keep all non-GUI logic (discovery, color math, SSH quoting/command building,
  config merging, reconnect policy) in `visor-core` with unit tests.
- Never shell-interpolate untrusted hostnames without strict validation and
  escaping.
- Always run checks via `direnv exec . just check` (or inside `nix develop`).

## Commands

- `just check`: format check, clippy (`-D warnings`), and workspace tests.
- `just test`: run all unit tests.
- `just build`: release build of `ghostty-visor`.
- `nix build`: full hermetic Nix package build (including `libghostty-internal`).
