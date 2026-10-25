fn main() {
    // Fixed light style: keyboard drawing uses its own colors.
    let config = slint_build::CompilerConfiguration::new().with_style("fluent-light".into());
    slint_build::compile_with_config("ui/app.slint", config).unwrap();
}
