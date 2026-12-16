#[cfg(target_os = "linux")]
mod shield;

#[cfg(target_os = "linux")]
fn main() {
    shield::main();
}

#[cfg(not(target_os = "linux"))]
fn main() {
    eprintln!("XDP is a part of Linux, there is nothing to attach to here");
}
