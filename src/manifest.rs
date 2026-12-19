use gateway_plugin_sdk::{Manifest, ManifestError};

pub const PLUGIN_ID: &str = "nmbb.codex-candy-eval";

pub fn manifest() -> Result<Manifest, ManifestError> {
    Manifest::from_author_slice(include_bytes!("../plugin.json"))
}

#[cfg(test)]
mod tests {
    use super::manifest;

    #[test]
    fn cpr_release_range() {
        let range = manifest().unwrap().engines.codex_proxy_rs;
        let supports = |v: &str| range.matches(&v.parse().unwrap());

        for v in ["3.42.0", "3.64.0", "3.67.0", "3.67.1", "3.68.0", "3.999.0"] {
            assert!(supports(v), "expected stable CPR {v} to match {range}");
        }
        for v in ["3.41.9", "3.68.0-rc.1", "4.0.0", "4.1.0"] {
            assert!(!supports(v), "unexpected CPR {v} match for {range}");
        }
    }
}
