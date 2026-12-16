//! Rebuilds the crate when the web interface's build output changes, so the binary never embeds a stale `ui/dist`, or none after it was built.

fn main() {
    println!("cargo:rerun-if-changed=ui/dist");
}
