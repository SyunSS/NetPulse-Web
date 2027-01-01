use chrono::{Datelike, Timelike};
use rust_xlsxwriter::{
    Color, ExcelDateTime, Format, FormatAlign, FormatBorder, Workbook, Worksheet,
};

use super::labels::Tone;
use super::workbook::{build_sheets, ColumnSpec, NumberFormat, SheetData, Value};
use super::ExportError;
use crate::measurement::model::ResultSet;

const MAX_EXACT_XLSX_INTEGER: u64 = 9_007_199_254_740_992;
const HEADER_BACKGROUND: u32 = 0x1F4E79;

pub(crate) fn export_xlsx(result: &ResultSet) -> Result<Vec<u8>, ExportError> {
    let sheets = build_sheets(result);
    let mut workbook = Workbook::new();
    for data in &sheets {
        let worksheet = workbook.add_worksheet();
        worksheet.set_name(data.name)?;
        write_sheet(worksheet, data)?;
    }
    Ok(workbook.save_to_buffer()?)
}

fn write_sheet(sheet: &mut Worksheet, data: &SheetData) -> Result<(), ExportError> {
    let header = Format::new()
        .set_bold()
        .set_font_color(Color::White)
        .set_background_color(Color::RGB(HEADER_BACKGROUND))
        .set_align(FormatAlign::Center)
        .set_align(FormatAlign::VerticalCenter)
        .set_text_wrap()
        .set_border(FormatBorder::Thin);
    for (column_index, column) in data.columns.iter().enumerate() {
        sheet.write_string_with_format(0, column_index as u16, column.header, &header)?;
        sheet.set_column_width(column_index as u16, column_width(column))?;
    }
    sheet.set_row_height(0, 30.0)?;

    for (row_offset, row) in data.rows.iter().enumerate() {
        validate_width(data, row)?;
        let row_index = (row_offset + 1) as u32;
        let mut lines = 1usize;
        for (column_index, value) in row.iter().enumerate() {
            let column = &data.columns[column_index];
            write_value(sheet, row_index, column_index as u16, value, column)?;
            if column.wrap {
                if let Some(text) = value.text() {
                    lines = lines.max(estimated_lines(text, column_width(column)));
                }
            }
        }
        if lines > 1 {
            sheet.set_row_height(row_index, (lines as f64 * 15.0).min(210.0))?;
        }
    }

    sheet.set_freeze_panes(1, 1)?;
    if !data.columns.is_empty() {
        let last_row = data.rows.len() as u32;
        let last_column = (data.columns.len() - 1) as u16;
        sheet.autofilter(0, 0, last_row, last_column)?;
    }
    Ok(())
}

fn validate_width(data: &SheetData, row: &[Value]) -> Result<(), ExportError> {
    if row.len() == data.columns.len() {
        return Ok(());
    }
    Err(ExportError::InvalidTable {
        table: data.name,
        expected: data.columns.len(),
        actual: row.len(),
    })
}

fn column_width(column: &ColumnSpec) -> f64 {
    column.width.clamp(6.0, 60.0)
}

fn write_value(
    sheet: &mut Worksheet,
    row: u32,
    column: u16,
    value: &Value,
    spec: &ColumnSpec,
) -> Result<(), ExportError> {
    match value {
        Value::Empty => {}
        Value::Text(text) => {
            if text.is_empty() {
                return Ok(());
            }
            let format = plain_format(spec.wrap);
            sheet.write_string_with_format(row, column, text, &format)?;
        }
        Value::Tinted(text, tone) => {
            let format = tone_format(*tone, spec.wrap);
            sheet.write_string_with_format(row, column, text, &format)?;
        }
        Value::Number(number, number_format) => {
            if number.is_finite() {
                let format = Format::new().set_num_format(number_format.code());
                sheet.write_number_with_format(row, column, *number, &format)?;
            } else {
                let format = plain_format(spec.wrap);
                sheet.write_string_with_format(row, column, number.to_string(), &format)?;
            }
        }
        Value::Integer(integer) if *integer <= MAX_EXACT_XLSX_INTEGER => {
            let format = Format::new().set_num_format(NumberFormat::Count.code());
            sheet.write_number_with_format(row, column, *integer as f64, &format)?;
        }
        Value::Integer(integer) => {
            let format = plain_format(spec.wrap);
            sheet.write_string_with_format(row, column, integer.to_string(), &format)?;
        }
        Value::Rate(rate) => {
            let format = Format::new().set_num_format(NumberFormat::Percent.code());
            sheet.write_number_with_format(row, column, *rate, &format)?;
        }
        Value::DateTime(text) => match excel_datetime(text) {
            Some(datetime) => {
                let format = Format::new().set_num_format("yyyy-mm-dd hh:mm:ss.000");
                sheet.write_datetime_with_format(row, column, &datetime, &format)?;
            }
            None => {
                let format = plain_format(spec.wrap);
                sheet.write_string_with_format(row, column, text, &format)?;
            }
        },
    }
    Ok(())
}

fn plain_format(wrap: bool) -> Format {
    if wrap {
        Format::new().set_text_wrap().set_align(FormatAlign::Top)
    } else {
        Format::new()
    }
}

fn tone_format(tone: Tone, wrap: bool) -> Format {
    let (background, foreground) = match tone {
        Tone::Ok => (0xE6F4EA, 0x137333),
        Tone::Warn => (0xFEF7E0, 0xB06000),
        Tone::Fail => (0xFCE8E6, 0xC5221F),
        Tone::Blocked => (0xFCE8D5, 0xA54800),
        Tone::Info => (0xE8F0FE, 0x1967D2),
        Tone::Neutral => (0xF1F3F4, 0x5F6368),
    };
    let mut format = Format::new()
        .set_background_color(Color::RGB(background))
        .set_font_color(Color::RGB(foreground))
        .set_border(FormatBorder::Thin);
    if wrap {
        format = format.set_text_wrap().set_align(FormatAlign::Top);
    }
    format
}

fn excel_datetime(value: &str) -> Option<ExcelDateTime> {
    let parsed = chrono::DateTime::parse_from_rfc3339(value).ok()?;
    let utc = parsed.with_timezone(&chrono::Utc);
    ExcelDateTime::from_ymd(utc.year() as u16, utc.month() as u8, utc.day() as u8)
        .ok()?
        .and_hms_milli(
            utc.hour() as u16,
            utc.minute() as u8,
            utc.second() as u8,
            utc.timestamp_subsec_millis() as u16,
        )
        .ok()
}

fn estimated_lines(text: &str, width: f64) -> usize {
    let usable = (width - 1.0).max(4.0);
    let mut lines = 0usize;
    for segment in text.split('\n') {
        let display_width: usize = segment
            .chars()
            .map(|character| if character.is_ascii() { 1 } else { 2 })
            .sum();
        lines += ((display_width as f64 / usable).ceil() as usize).max(1);
    }
    lines.max(1)
}
