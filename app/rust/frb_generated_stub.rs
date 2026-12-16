//! Placeholder bindings. `build.rs` copies this file to `src/frb_generated.rs` (not committed)
//! when that is missing, so `cargo check` works on the bridge crate before
//! `flutter_rust_bridge_codegen generate` has written the real one.

#![allow(dead_code)]

pub struct StreamSink<T> {
    _marker: std::marker::PhantomData<T>,
}

impl<T> StreamSink<T> {
    pub fn add(&self, _value: T) -> Result<(), String> {
        Ok(())
    }
}
