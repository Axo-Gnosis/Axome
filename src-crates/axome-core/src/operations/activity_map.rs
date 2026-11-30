use crate::{errors::ApiError, services::activity_map, Host};
use axome_protocol::ActivityMapSnapshot;

impl Host {
    pub fn activity_map_get(&self) -> Result<ActivityMapSnapshot, ApiError> {
        Ok(activity_map::read(self.db.read().conn())?)
    }
}
