use std::env;

use aya_build::{Package, Toolchain, build_ebpf};

fn main() {
    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("linux") {
        return;
    }
    let program = Package {
        name: "crustank-shield-ebpf",
        root_dir: concat!(env!("CARGO_MANIFEST_DIR"), "/../shield-ebpf"),
        ..Package::default()
    };
    build_ebpf([program], Toolchain::default()).expect("the eBPF program builds");
}
