//! `src/frb_generated.rs` is written by `flutter_rust_bridge_codegen generate` and not committed.
//! If it doesn't exist yet, put the placeholder there so the crate still compiles (CI's bridge
//! job, `cargo check` on a fresh clone). Existing bindings are never touched.

use std::{fs, path::Path};

const GENERATED: &str = "src/frb_generated.rs";
const STUB: &str = "frb_generated_stub.rs";

fn main() {
    println!("cargo:rerun-if-changed={GENERATED}");
    println!("cargo:rerun-if-changed={STUB}");
    if !Path::new(GENERATED).exists() {
        fs::copy(STUB, GENERATED).expect("could not create the placeholder bindings");
        println!(
            "cargo:warning=using placeholder bindings; to run the app, first run \
             `flutter_rust_bridge_codegen generate` in app/"
        );
    }
}
