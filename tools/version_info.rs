// Údaje o programu pro Windows (Vlastnosti → Podrobnosti). Vkládají ho build.rs přes include!.
// Všechny programy musí mít stejný název produktu a stejnou verzi, jinak je služba pro podepisování odmítne.
fn version_info(about: &str) {
    println!("cargo:rerun-if-changed=build.rs");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    let mut r = winresource::WindowsResource::new();
    r.set("ProductName", "Golem")
        .set("FileDescription", about)
        .set("CompanyName", "MindForgeSynaptix")
        .set("LegalCopyright", "MindForgeSynaptix, Apache-2.0");
    // bez nástrojů Windows SDK program vznikne taky, jen bez těchto údajů
    if let Err(e) = r.compile() {
        println!("cargo:warning=údaje o programu se nevložily: {e}");
    }
}
