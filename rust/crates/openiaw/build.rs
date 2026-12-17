fn main() {
    // Embed the fonts and anything else the .slint files name, so the .exe works when copied alone.
    let config = slint_build::CompilerConfiguration::new()
        .with_style("fluent-light".into())
        .embed_resources(slint_build::EmbedResourcesKind::EmbedFiles);
    // The colours, fonts and sizes come from the workshop design kit, `design/` at the repository root (a git
    // submodule in the development repository). Say plainly if it is missing.
    let kit = std::path::Path::new("../../../design");
    if !kit.join("build/theme-tokens.slint").is_file() {
        panic!(
            "The design kit is missing: design/build/theme-tokens.slint was not found. \
             If design/ is a git submodule, run `git submodule update --init` in the repository root, then build again."
        );
    }
    slint_build::compile_with_config("ui/main.slint", config).expect("the window description (ui/main.slint) must compile");
    println!("cargo:rerun-if-changed=ui");
    println!("cargo:rerun-if-changed=../../../design/fonts");
    println!("cargo:rerun-if-changed=../../../design/build/theme-tokens.slint");
}
