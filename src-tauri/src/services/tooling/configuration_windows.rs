#[cfg(test)]
mod tests {
    // Invoking the existing observation helper in this test could run user PATH
    // programs. Keep this call boundary executable-free even in test builds.
    #[test]
    fn configuration_windows_never_uses_cli_lifecycle_observation() {
        let configuration = include_str!("../tooling.rs")
            .split_once("pub(crate) async fn configuration_cli_installed(")
            .unwrap()
            .1
            .split_once("\n}")
            .unwrap()
            .0;
        let claude = include_str!("claude.rs")
            .split_once("pub(super) async fn locally_installed(")
            .unwrap()
            .1
            .split_once("\n}")
            .unwrap()
            .0;
        assert!(!configuration.contains("observe_windows_grok_via_helper"));
        assert!(!claude.contains("windows_operation("));
    }
}
