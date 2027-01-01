mod csv_export;
mod json;
mod labels;
mod legacy_xlsx;
mod table;
mod workbook;
mod xlsx;

#[cfg(test)]
mod tests;

use std::path::Path;

use thiserror::Error;

use crate::measurement::model::ResultSet;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExportFormat {
    Xlsx,
    XlsxLegacy,
    Csv,
    Json,
}

impl ExportFormat {
    pub fn extension(self) -> &'static str {
        match self {
            Self::Xlsx | Self::XlsxLegacy => "xlsx",
            Self::Csv => "csv",
            Self::Json => "json",
        }
    }

    pub fn content_type(self) -> &'static str {
        match self {
            Self::Xlsx | Self::XlsxLegacy => {
                "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet"
            }
            Self::Csv => "text/csv; charset=utf-8",
            Self::Json => "application/json; charset=utf-8",
        }
    }
}

#[derive(Debug, Error)]
pub enum ExportError {
    #[error(transparent)]
    Io(#[from] std::io::Error),
    #[error(transparent)]
    Json(#[from] serde_json::Error),
    #[error(transparent)]
    Csv(#[from] csv::Error),
    #[error(transparent)]
    Xlsx(#[from] rust_xlsxwriter::XlsxError),
    #[error("table {table} has {actual} cells in a row but defines {expected} columns")]
    InvalidTable {
        table: &'static str,
        expected: usize,
        actual: usize,
    },
    #[error("legacy xlsx layout is unavailable for this result scope")]
    LegacyScopeUnsupported,
}

pub fn export_result_set(result: &ResultSet, format: ExportFormat) -> Result<Vec<u8>, ExportError> {
    match format {
        ExportFormat::Xlsx => xlsx::export_xlsx(result),
        ExportFormat::XlsxLegacy => legacy_xlsx::export_legacy_xlsx(result),
        ExportFormat::Csv => csv_export::export_csv(result),
        ExportFormat::Json => json::export_json(result),
    }
}

pub fn export_result_set_to_path(
    result: &ResultSet,
    format: ExportFormat,
    path: &Path,
) -> Result<(), ExportError> {
    if let Some(parent) = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
    {
        std::fs::create_dir_all(parent)?;
    }
    let bytes = export_result_set(result, format)?;
    std::fs::write(path, bytes)?;
    Ok(())
}
