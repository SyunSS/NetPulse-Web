use super::table::{build_tables, Cell, Table};
use super::ExportError;
use crate::measurement::model::ResultSet;

const CSV_TABLES: [&str; 4] = ["Summary", "Attempts", "Samples", "Definitions"];

pub(crate) fn export_csv(result: &ResultSet) -> Result<Vec<u8>, ExportError> {
    let tables = build_tables(result);
    let selected: Vec<&Table> = tables
        .iter()
        .filter(|table| CSV_TABLES.contains(&table.name))
        .collect();

    let mut headers = vec!["record_type".to_string()];
    let mut starts = Vec::with_capacity(selected.len());
    for table in &selected {
        starts.push(headers.len());
        for column in &table.columns {
            headers.push(format!("{}_{}", table.record_type(), column.key));
        }
    }

    let mut writer = csv::WriterBuilder::new()
        .flexible(false)
        .from_writer(Vec::new());
    writer.write_record(&headers)?;
    for (table, start) in selected.iter().zip(starts) {
        for row in &table.rows {
            validate_width(table, row)?;
            let mut record = vec![String::new(); headers.len()];
            record[0] = table.record_type().to_string();
            for (offset, cell) in row.iter().enumerate() {
                record[start + offset] = cell_text(cell);
            }
            writer.write_record(record)?;
        }
    }
    writer.flush()?;
    writer
        .into_inner()
        .map_err(|error| ExportError::Io(error.into_error()))
}

fn validate_width(table: &Table, row: &[Cell]) -> Result<(), ExportError> {
    if row.len() == table.columns.len() {
        return Ok(());
    }
    Err(ExportError::InvalidTable {
        table: table.name,
        expected: table.columns.len(),
        actual: row.len(),
    })
}

fn cell_text(cell: &Cell) -> String {
    match cell {
        Cell::Null => String::new(),
        Cell::Text(value) => value.clone(),
        Cell::Number(value) => value.to_string(),
        Cell::Unsigned(value) => value.to_string(),
        Cell::Bool(value) => value.to_string(),
    }
}
