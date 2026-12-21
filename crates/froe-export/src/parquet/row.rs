//! Reading a row back out of a table, column by column, with each
//! column's type named where it is read.

use ::parquet::record::{Field, Row};

/// One row of the nodes table, decoded back from a Parquet file. The
/// merge half of a refresh replays these into a [`ParquetSink`].
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct NodeRow {
    pub(crate) path: String,
    pub(crate) parent_path: Option<String>,
    pub(crate) name: String,
    pub(crate) depth: i32,
    pub(crate) primary_type: Option<String>,
}

impl NodeRow {
    /// Decodes one record-API row. `None` means the file does not carry
    /// the export's columns — it is not a froe Parquet export.
    pub(crate) fn decode(row: Row) -> Option<Self> {
        let mut columns = row.into_columns().into_iter();
        Some(Self {
            path: required_string(&mut columns, "path")?,
            parent_path: optional_string(&mut columns, "parent_path")?.into_option(),
            name: required_string(&mut columns, "name")?,
            depth: required_int(&mut columns, "depth")?,
            primary_type: optional_string(&mut columns, "primary_type")?.into_option(),
        })
    }
}

/// One row of the properties table, decoded back from a Parquet file.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct PropertyRow {
    pub(crate) path: String,
    pub(crate) name: String,
    pub(crate) property_type: String,
    pub(crate) multiple: bool,
    pub(crate) position: Option<i32>,
    pub(crate) value: Option<String>,
    pub(crate) long_value: Option<i64>,
    pub(crate) double_value: Option<f64>,
    pub(crate) boolean_value: Option<bool>,
    pub(crate) binary_length: Option<i64>,
    pub(crate) binary_reference: Option<String>,
}

impl PropertyRow {
    /// Decodes one record-API row. `None` means the file does not carry
    /// the export's columns — it is not a froe Parquet export.
    pub(crate) fn decode(row: Row) -> Option<Self> {
        let mut columns = row.into_columns().into_iter();
        Some(Self {
            path: required_string(&mut columns, "path")?,
            name: required_string(&mut columns, "name")?,
            property_type: required_string(&mut columns, "property_type")?,
            multiple: required_bool(&mut columns, "multiple")?,
            position: optional_int(&mut columns, "position")?.into_option(),
            value: optional_string(&mut columns, "value")?.into_option(),
            long_value: optional_long(&mut columns, "long_value")?.into_option(),
            double_value: optional_double(&mut columns, "double_value")?.into_option(),
            boolean_value: optional_bool(&mut columns, "boolean_value")?.into_option(),
            binary_length: optional_long(&mut columns, "binary_length")?.into_option(),
            binary_reference: optional_string(&mut columns, "binary_reference")?.into_option(),
        })
    }
}

/// An optional column's content: distinguishably *null* or a value —
/// the two states an `Option<Option<T>>` would smear together.
enum Column<T> {
    Null,
    Value(T),
}

impl<T> Column<T> {
    /// The column as an optional value.
    fn into_option(self) -> Option<T> {
        match self {
            Self::Null => None,
            Self::Value(value) => Some(value),
        }
    }
}

/// The files have already passed the exact schema check, or were just
/// written by the export. Consume fields in schema order, verifying each
/// name and moving text out of the record without allocating a copy.
type Columns = std::vec::IntoIter<(String, Field)>;

fn column(columns: &mut Columns, name: &str) -> Option<Field> {
    let (actual, field) = columns.next()?;
    (actual == name).then_some(field)
}

/// Extractors per physical column shape. Each returns `None` on a
/// missing column or an unexpected field variant — both mean the file
/// was not written by this export.
fn required_string(columns: &mut Columns, name: &str) -> Option<String> {
    match column(columns, name)? {
        Field::Str(text) => Some(text),
        _ => None,
    }
}

fn optional_string(columns: &mut Columns, name: &str) -> Option<Column<String>> {
    Some(match column(columns, name)? {
        Field::Str(text) => Column::Value(text),
        Field::Null => Column::Null,
        _ => return None,
    })
}

fn required_int(columns: &mut Columns, name: &str) -> Option<i32> {
    match column(columns, name)? {
        Field::Int(number) => Some(number),
        _ => None,
    }
}

fn optional_int(columns: &mut Columns, name: &str) -> Option<Column<i32>> {
    Some(match column(columns, name)? {
        Field::Int(number) => Column::Value(number),
        Field::Null => Column::Null,
        _ => return None,
    })
}

fn optional_long(columns: &mut Columns, name: &str) -> Option<Column<i64>> {
    Some(match column(columns, name)? {
        Field::Long(number) => Column::Value(number),
        Field::Null => Column::Null,
        _ => return None,
    })
}

fn optional_double(columns: &mut Columns, name: &str) -> Option<Column<f64>> {
    Some(match column(columns, name)? {
        Field::Double(number) => Column::Value(number),
        Field::Null => Column::Null,
        _ => return None,
    })
}

fn required_bool(columns: &mut Columns, name: &str) -> Option<bool> {
    match column(columns, name)? {
        Field::Bool(truth) => Some(truth),
        _ => None,
    }
}

fn optional_bool(columns: &mut Columns, name: &str) -> Option<Column<bool>> {
    Some(match column(columns, name)? {
        Field::Bool(truth) => Column::Value(truth),
        Field::Null => Column::Null,
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::{Field, PropertyRow, Row};

    #[test]
    fn property_decoding_retains_text_allocations() {
        let path = "/content/example".to_owned();
        let name = "description".to_owned();
        let property_type = "String".to_owned();
        let value = "x".repeat(1024 * 1024);
        let pointers = [
            path.as_ptr(),
            name.as_ptr(),
            property_type.as_ptr(),
            value.as_ptr(),
        ];
        let row = Row::new(vec![
            ("path".to_owned(), Field::Str(path)),
            ("name".to_owned(), Field::Str(name)),
            ("property_type".to_owned(), Field::Str(property_type)),
            ("multiple".to_owned(), Field::Bool(false)),
            ("position".to_owned(), Field::Int(0)),
            ("value".to_owned(), Field::Str(value)),
            ("long_value".to_owned(), Field::Null),
            ("double_value".to_owned(), Field::Null),
            ("boolean_value".to_owned(), Field::Null),
            ("binary_length".to_owned(), Field::Null),
            ("binary_reference".to_owned(), Field::Null),
        ]);
        let decoded = PropertyRow::decode(row).expect("decode");
        assert_eq!(
            [
                decoded.path.as_ptr(),
                decoded.name.as_ptr(),
                decoded.property_type.as_ptr(),
                decoded.value.as_ref().expect("text").as_ptr()
            ],
            pointers,
            "decoding must move the existing strings"
        );
    }
}
