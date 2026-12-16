fn main() {
    println!("cargo:rerun-if-changed=../proto/crustank.proto");

    let descriptors = protox::compile(["crustank.proto"], ["../proto"]).unwrap();
    prost_build::compile_fds(descriptors).unwrap();
}
