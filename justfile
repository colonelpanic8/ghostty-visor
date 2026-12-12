default:
    @just --list

fmt:
    cargo fmt --all
    alejandra flake.nix

fmt-check:
    cargo fmt --all -- --check
    alejandra --check flake.nix

lint:
    cargo clippy --workspace --all-targets -- -D warnings

test:
    cargo test --workspace

check: fmt-check lint test

build:
    cargo build --release -p ghostty-visor

run *ARGS:
    cargo run -p ghostty-visor -- {{ARGS}}
