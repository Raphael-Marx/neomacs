//! Link libxml2 for `libxml-parse-html-region`.
//!
//! GNU Emacs links the libxml2 it was configured with.  By default this is
//! the system library (the macOS SDK's, or the distribution's).  Set
//! `NEOMACS_LIBXML2_DIR` to an installation prefix to link that libxml2
//! instead, for example a release matching the GNU oracle's.

fn main() {
    println!("cargo:rerun-if-env-changed=NEOMACS_LIBXML2_DIR");
    if let Some(prefix) = std::env::var_os("NEOMACS_LIBXML2_DIR") {
        let lib = std::path::Path::new(&prefix).join("lib");
        println!("cargo:rustc-link-search=native={}", lib.display());
    }
    println!("cargo:rustc-link-lib=dylib=xml2");
}
