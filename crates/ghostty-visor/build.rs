use std::env;
use std::path::PathBuf;

fn main() {
    println!("cargo:rerun-if-env-changed=GHOSTTY_GLAD_DIR");

    let glad_dir = PathBuf::from(
        env::var_os("GHOSTTY_GLAD_DIR")
            .expect("GHOSTTY_GLAD_DIR must point to directory containing glad src/ and include/"),
    );
    let glad_src = glad_dir.join("src/gl.c");
    let glad_include = glad_dir.join("include");

    assert!(
        glad_src.is_file(),
        "glad gl.c not found at {}",
        glad_src.display()
    );

    cc::Build::new()
        .file(&glad_src)
        .include(&glad_include)
        .cargo_metadata(false)
        .compile("glad");

    let out_dir = PathBuf::from(env::var_os("OUT_DIR").expect("OUT_DIR must be set"));
    let glad_archive = out_dir.join("libglad.a");
    println!(
        "cargo:rustc-link-arg-bin=ghostty-visor={}",
        glad_archive.display()
    );

    println!("cargo:rerun-if-changed={}", glad_src.display());
    println!("cargo:rerun-if-changed={}", glad_include.display());
}
