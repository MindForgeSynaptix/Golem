// sqlx::migrate! vkládá migrace při kompilaci: nová migrace musí vynutit nový build.
fn main() {
    println!("cargo:rerun-if-changed=migrations");
}
