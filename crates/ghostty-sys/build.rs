use std::env;
use std::path::PathBuf;

fn main() {
    println!("cargo:rerun-if-env-changed=GHOSTTY_LIB_DIR");

    let lib_dir = PathBuf::from(
        env::var_os("GHOSTTY_LIB_DIR")
            .expect("GHOSTTY_LIB_DIR must point to directory containing libghostty-internal.so"),
    );
    let lib_path = lib_dir.join("libghostty-internal.so");
    assert!(
        lib_path.is_file(),
        "libghostty-internal.so not found at {}",
        lib_path.display()
    );

    println!("cargo:rustc-link-search=native={}", lib_dir.display());
    println!("cargo:rustc-link-lib=dylib=ghostty-internal");
    println!("cargo:rustc-link-lib=dylib=epoxy");
    println!("cargo:rerun-if-changed={}", lib_path.display());
}
