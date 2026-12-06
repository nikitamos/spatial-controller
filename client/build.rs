fn main() {
    tonic_prost_build::compile_protos("../contracts/daemon.proto")
        .expect("failed to compile protobufs");
}
