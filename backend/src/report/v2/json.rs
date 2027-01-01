use super::ExportError;
use crate::measurement::model::ResultSet;

pub(crate) fn export_json(result: &ResultSet) -> Result<Vec<u8>, ExportError> {
    Ok(serde_json::to_vec_pretty(result)?)
}
