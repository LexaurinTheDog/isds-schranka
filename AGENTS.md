# Vývoj a testování

- Regrese GUI testuj přes skutečné callbacky Slintu bez přístupu k profilům, Klíčence a ISDS. Použij syntetická data a spusť `cargo test --locked --offline` bez `--ignored`.
- Při změně stavu schránky kontroluj Rust i vlastnosti Slintu. Odpověď starší úlohy nesmí měnit nové zobrazení.
- Změny společných typů kontroluj také pomocí `cargo clippy --locked --offline --all-targets --features demo -- -D warnings`.
