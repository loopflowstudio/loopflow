use std::env;
fn main() {
    println!("cargo:rerun-if-changed=src/installation/registration.m");
    if env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos") {
        println!("cargo:rerun-if-changed=src/file_access.m");
        cc::Build::new()
            .file("src/file_access.m")
            .file("src/installation/registration.m")
            .flag("-fobjc-arc")
            .compile("loopflow_foundation");
        println!("cargo:rustc-link-lib=framework=ServiceManagement");
        println!("cargo:rustc-link-lib=framework=Foundation");

        println!("cargo:rerun-if-changed=src/process/os_process/macos.c");
        println!("cargo:rerun-if-changed=src/os_process/service.c");
        cc::Build::new()
            .file("src/process/os_process/macos.c")
            .file("src/os_process/service.c")
            .compile("loopflow_process_info");
    }
}
