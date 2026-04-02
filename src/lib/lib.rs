mod hash_ring;

use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct UploadResp {
    pub id: String,
}

#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct PutResp {
    pub ok: bool,
}
