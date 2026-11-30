use serde::{Deserialize, Serialize};

pub type ActivityMapSnapshot = Vec<ProjectActivity>;

/// Activity from cached Axo sessions in one project folder.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProjectActivity {
    pub path: String,
    /// ISO 8601 timestamp of most recent activity.
    pub last_active: String,
    /// Local calendar days, from six days ago through today.
    pub daily_counts: [u32; 7],
}
