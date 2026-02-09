use std::fs::OpenOptions;
use std::io::{Result as IoResult, Write};

pub struct CsvOutput {
    file: std::fs::File,
    pub path: String,
    pub delimiter: char,
}

impl CsvOutput {
    pub fn from_env(env_key: &str) -> Option<Self> {
        let path = std::env::var(env_key).ok()?;
        let append = std::env::var("BENCH_CSV_APPEND")
            .map(|v| v == "1")
            .unwrap_or(false);
        let delimiter = std::env::var("BENCH_CSV_DELIMITER")
            .ok()
            .and_then(|v| v.chars().next())
            .unwrap_or(',');
        let mut options = OpenOptions::new();
        options.create(true).write(true);
        if append {
            options.append(true);
        } else {
            options.truncate(true);
        }
        let file = options.open(&path).expect("open BENCH_CSV file");
        Some(Self {
            file,
            path,
            delimiter,
        })
    }

    pub fn write_fields(&mut self, fields: &[String]) -> IoResult<()> {
        let sep = self.delimiter.to_string();
        let line = fields.join(&sep);
        self.file.write_all(line.as_bytes())?;
        self.file.write_all(b"\n")?;
        Ok(())
    }
}

pub fn csv_cell(s: &str, delimiter: char) -> String {
    if s.contains(delimiter) || s.contains('"') || s.contains('\n') {
        format!("\"{}\"", s.replace('"', "\"\""))
    } else {
        s.to_string()
    }
}
