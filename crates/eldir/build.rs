fn main() {
    println!("cargo:rerun-if-changed=build.rs");

    // Put the app icon into the Windows exe.
    #[cfg(windows)]
    {
        let rc = "../../packaging/windows/eldir.rc";
        let icons = "../../packaging/icons";
        println!("cargo:rerun-if-changed={rc}");
        println!("cargo:rerun-if-changed={icons}/eldir.ico");
        println!("cargo:rerun-if-changed={icons}/eldir-light.ico");
        embed_resource::compile(rc, embed_resource::ParamsIncludeDirs([icons]))
            .manifest_optional()
            .expect("The resource compiler could not embed the app icon");
    }
}
