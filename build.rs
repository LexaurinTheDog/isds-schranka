fn main() {
    let mut cfg = slint_build::CompilerConfiguration::new();
    // předváděcí videa hledají tlačítka podle popisku; potřebují ladicí údaje Slintu
    if std::env::var_os("CARGO_FEATURE_DEMO").is_some() {
        cfg = cfg.with_debug_info(true);
    }
    slint_build::compile_with_config("ui/schranka.slint", cfg).expect("Slint UI");
}
