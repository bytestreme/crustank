#![cfg_attr(target_arch = "bpf", no_std, no_main)]

#[cfg(any(target_arch = "bpf", test))]
mod packet;
#[cfg(target_arch = "bpf")]
mod program;
#[cfg(any(target_arch = "bpf", test))]
mod sender;

#[cfg(not(target_arch = "bpf"))]
fn main() {}
