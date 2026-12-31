#![cfg(test)]
use super::*;

pub(crate) struct TestOmpEnv {
    _dir: tempfile::TempDir,
    previous: Option<OmpResolverInput>,
}

impl TestOmpEnv {
    pub(crate) fn new() -> Self {
        let dir = tempfile::tempdir().expect("create omp test home");
        Self::with_input(dir, None, None, None, None, None)
    }

    pub(crate) fn with_input(
        dir: tempfile::TempDir,
        cli_profile: Option<&str>,
        omp_profile: Option<&str>,
        pi_profile: Option<&str>,
        pi_config_dir: Option<&str>,
        pi_coding_agent_dir: Option<&str>,
    ) -> Self {
        let home = dir.path().canonicalize().expect("physical test home");
        let input = OmpResolverInput {
            cwd: home.join("working-directory"),
            home,
            cli_profile: cli_profile.map(ToOwned::to_owned),
            omp_profile: omp_profile.map(ToOwned::to_owned),
            pi_profile: pi_profile.map(ToOwned::to_owned),
            pi_config_dir: pi_config_dir.map(ToOwned::to_owned),
            pi_coding_agent_dir: pi_coding_agent_dir.map(ToOwned::to_owned),
        };
        let previous = TEST_OMP_ENV
            .lock()
            .expect("lock omp test env")
            .replace(input);
        Self {
            _dir: dir,
            previous,
        }
    }
}

impl Drop for TestOmpEnv {
    fn drop(&mut self) {
        *TEST_OMP_ENV.lock().expect("lock omp test env") = self.previous.take();
        *TEST_WRITE_FAULT.lock().expect("lock omp write fault") = None;
    }
}

pub(crate) fn arm_config_write_fault() {
    *TEST_WRITE_FAULT.lock().expect("lock omp write fault") =
        Some(OmpWriteFault::ConfigBeforeWrite);
}

pub(crate) fn arm_config_write_fault_with_external_models(bytes: Vec<u8>) {
    *TEST_WRITE_FAULT.lock().expect("lock omp write fault") =
        Some(OmpWriteFault::ConfigBeforeWriteWithExternalModels(bytes));
}
