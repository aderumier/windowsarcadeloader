//! Hoshi to Tsubasa no Paradox's game data tables, as the game server reads them: the cabinet's
//! copies of the arcade server's CSV files (`D:\Saved\ACRSaved\SaveData\<name>.csv`, the ones
//! `resource` serves). The first line names the columns (the first one `---`, a row number);
//! cells are read by their column's name. Quoted cells (`"a,b"`, `""` a quote) are kept whole.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use wal_payload_common::log;

pub(crate) struct Table {
    columns: Vec<String>,
    pub(crate) rows: Vec<Vec<String>>,
}

impl Table {
    /// The column's index (none: the table lacks it).
    fn column(&self, name: &str) -> Option<usize> {
        self.columns.iter().position(|c| c == name)
    }

    /// A row's cell of a column ("" when either is missing).
    pub(crate) fn cell<'a>(&self, row: &'a [String], name: &str) -> &'a str {
        self.column(name).and_then(|i| row.get(i)).map_or("", String::as_str)
    }

    /// A row's cell of a column, as a number (0 when not one).
    pub(crate) fn num(&self, row: &[String], name: &str) -> i64 {
        self.cell(row, name).trim().parse().unwrap_or(0)
    }

    /// The rows whose `name` cell is `value`.
    pub(crate) fn find(&self, name: &str, value: i64) -> impl Iterator<Item = &Vec<String>> {
        let i = self.column(name);
        self.rows.iter().filter(move |r| i.and_then(|i| r.get(i)).is_some_and(|c| c.trim().parse::<i64>() == Ok(value)))
    }
}

/// A table (read once; an empty one when the cabinet lacks it).
pub(crate) fn table(name: &str) -> Arc<Table> {
    static TABLES: Mutex<Option<HashMap<String, Arc<Table>>>> = Mutex::new(None);
    let mut tables = TABLES.lock().unwrap();
    let tables = tables.get_or_insert_with(HashMap::new);
    if let Some(t) = tables.get(name) {
        return t.clone();
    }
    let path = format!("{}\\Saved\\ACRSaved\\SaveData\\{name}.csv", crate::drive::data_dir());
    let text = std::fs::read(&path).map(|b| String::from_utf8_lossy(&b).into_owned()).unwrap_or_else(|e| {
        log!("galaxy: {path}: {e}");
        String::new()
    });
    let t = Arc::new(parse(text.trim_start_matches('\u{feff}')));
    tables.insert(name.to_string(), t.clone());
    t
}

fn parse(text: &str) -> Table {
    let mut lines = records(text).into_iter();
    let columns = lines.next().unwrap_or_default();
    Table { columns, rows: lines.filter(|r| r.iter().any(|c| !c.is_empty())).collect() }
}

/// The CSV records (a quoted cell may hold commas and line breaks).
fn records(text: &str) -> Vec<Vec<String>> {
    let mut out = Vec::new();
    let (mut row, mut cell, mut quoted) = (Vec::new(), String::new(), false);
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '"' if quoted && chars.peek() == Some(&'"') => {
                cell.push('"');
                chars.next();
            }
            '"' => quoted = !quoted,
            ',' if !quoted => row.push(std::mem::take(&mut cell)),
            '\r' if !quoted => {}
            '\n' if !quoted => {
                row.push(std::mem::take(&mut cell));
                out.push(std::mem::take(&mut row));
            }
            c => cell.push(c),
        }
    }
    if !cell.is_empty() || !row.is_empty() {
        row.push(cell);
        out.push(row);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cells_by_column() {
        let t = parse("---,Id,Name,Count\r\n1,10,\"a, \"\"b\"\"\",3\r\n2,11,c,4\r\n");
        assert_eq!(t.rows.len(), 2);
        assert_eq!(t.cell(&t.rows[0], "Name"), "a, \"b\"");
        assert_eq!(t.num(&t.rows[1], "Count"), 4);
        assert_eq!(t.find("Id", 11).count(), 1);
        assert_eq!(t.cell(&t.rows[0], "Missing"), "");
    }
}
