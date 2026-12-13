fn main() {
    tauri_build::build();

    #[cfg(all(target_os = "windows", target_env = "msvc"))]
    println!(
        "cargo:rustc-link-search=native={}",
        std::env::var("OUT_DIR").expect("OUT_DIR is set by Cargo")
    );
}
