use std::env;

include!("src/pac/profiles.rs");

fn main() {
    println!("cargo:rerun-if-changed=src/pac/profiles.rs");
    for cfg in [
        "musb_fixed_fifo",
        "musb_shared_fifo",
        "musb_lite",
        "musb_usb_instance",
    ] {
        println!("cargo:rustc-check-cfg=cfg({cfg})");
    }

    let mut profiles = env::vars_os()
        .filter_map(|(key, _)| key.into_string().ok())
        .filter_map(|key| {
            key.strip_prefix("CARGO_FEATURE_BUILTIN_")
                .map(|name| name.to_ascii_lowercase().replace('_', "-"))
        });
    let profile = profiles.next().expect("Enable one builtin-* Cargo feature");
    assert!(
        profiles.next().is_none(),
        "Enable only one builtin-* Cargo feature"
    );

    let &(_, cfgs) = PROFILES
        .iter()
        .find(|(name, _)| *name == profile)
        .unwrap_or_else(|| panic!("Missing generated profile for builtin-{profile}"));
    println!("cargo:rustc-env=MUSB_PROFILE={profile}");
    for cfg in cfgs {
        println!("cargo:rustc-cfg={cfg}");
    }
}
