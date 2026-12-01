fn main() {
    // libcef.so is linked at build time. Look for it next to the binary first (where cef-dll-sys
    // copies the runtime for `cargo run`), so the helper starts without LD_LIBRARY_PATH there.
    // The app also sets LD_LIBRARY_PATH to the runtime folder when it starts the helper, which
    // is what makes a runtime in any other folder work.
    println!("cargo::rustc-link-arg-bins=-Wl,-rpath,$ORIGIN");
}
