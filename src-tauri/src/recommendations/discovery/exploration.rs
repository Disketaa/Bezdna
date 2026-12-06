/*! Discovery session mode descriptors. */

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExplorationMode {
    Conservative,
    Balanced,
    Exploratory,
    Targeted,
}
