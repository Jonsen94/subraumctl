//! Bakes in which release archive this build corresponds to.

use std::env;

fn main() {
    // The release workflow sets SUBRAUMCTL_VARIANT; a build without it has no
    // matching archive and refuses to update itself.
    println!("cargo:rerun-if-env-changed=SUBRAUMCTL_VARIANT");
    if let Ok(variant) = env::var("SUBRAUMCTL_VARIANT") {
        let variant = variant.trim();
        if !variant.is_empty() {
            println!("cargo:rustc-env=SUBRAUMCTL_VARIANT={variant}");
        }
    }
    let target = env::var("TARGET").expect("Cargo sets TARGET for build scripts");
    println!("cargo:rustc-env=SUBRAUMCTL_TARGET={target}");
}
