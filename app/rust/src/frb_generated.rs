//! Placeholder. `flutter_rust_bridge_codegen generate` overwrites this file with the real
//! bindings. It exists so `cargo check` works on the bridge crate before codegen has run.

#![allow(dead_code)]

pub struct StreamSink<T> {
    _marker: std::marker::PhantomData<T>,
}

impl<T> StreamSink<T> {
    pub fn add(&self, _value: T) -> Result<(), String> {
        Ok(())
    }
}
