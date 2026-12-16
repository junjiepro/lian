fn main() {
    println!("cargo:rerun-if-env-changed=LIAN_PACK_RELOCATIONS");
    let linux_gnu = std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("linux")
        && std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("gnu");
    if linux_gnu
        && std::env::var("PROFILE").as_deref() == Ok("release")
        && std::env::var("LIAN_PACK_RELOCATIONS").as_deref() != Ok("0")
    {
        // Lossless ELF metadata packing; the GNU loader requires glibc 2.36+.
        println!("cargo:rustc-link-arg-bin=liand=-Wl,-z,pack-relative-relocs");
    }
}
