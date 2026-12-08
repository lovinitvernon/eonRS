#[path = "../../gen/lift_all.rs"]
mod lift_all;

fn main() {
    println!("cargo:rerun-if-changed=../../gen/lift_all.rs");
    lift_all::shard_main(15);
}
