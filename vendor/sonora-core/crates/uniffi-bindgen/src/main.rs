//! Writes the Swift or Kotlin bindings of `mobile` from its built library. It is a crate of its own
//! so running it never compiles `mobile` for the build machine.

fn main() {
    uniffi::uniffi_bindgen_main()
}
