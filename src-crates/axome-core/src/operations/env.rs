use crate::{
    errors::ApiError,
    services::env::{adopt_session, EnvironmentService},
    Host,
};
use std::collections::HashMap;

impl Host {
    pub fn environment_adopt(&self, vars: HashMap<String, String>) -> Result<(), ApiError> {
        if adopt_session(vars) {
            self.axo.reload_exec_env(None);
        }
        Ok(())
    }

    pub fn environment_reload(&self) -> Result<(), ApiError> {
        EnvironmentService::reload();
        self.axo.reload_exec_env(None);
        Ok(())
    }
}
