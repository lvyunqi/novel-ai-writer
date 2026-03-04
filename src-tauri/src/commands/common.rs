use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize, Debug)]
pub struct GenericResult {
    pub success: bool,
    pub data: Option<String>,
    pub error: Option<String>,
}