use chrono::Local;
use log::{Level, LevelFilter, Log, Metadata, Record};
use serde_json::Value;
use std::{
    fs::{File, OpenOptions},
    io::{self, Write},
    path::Path,
    sync::Mutex,
};

struct Logger(Mutex<File>);

impl Log for Logger {
    fn enabled(&self, _: &Metadata<'_>) -> bool {
        true
    }

    fn log(&self, record: &Record<'_>) {
        let line = format!(
            "[{}] [{}] {}: {}",
            Local::now().format("%H:%M:%S%.3f"),
            record.level().as_str().to_lowercase(),
            record.target(),
            record.args()
        );
        if record.level() <= Level::Warn {
            eprintln!("{line}");
            let mut file = self.0.lock().unwrap_or_else(|error| error.into_inner());
            if let Err(error) = writeln!(file, "{line}") {
                eprintln!("Could not write log file: {error}");
            }
        } else {
            println!("{line}");
        }
    }

    fn flush(&self) {
        let _ = self
            .0
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .flush();
    }
}

pub(crate) fn init(logs_dir: &Path) -> io::Result<()> {
    let path = logs_dir.join(format!(
        "{}_error.log",
        Local::now().format("%Y%m%d_%H%M%S")
    ));
    let file = OpenOptions::new().create(true).append(true).open(path)?;
    log::set_logger(Box::leak(Box::new(Logger(Mutex::new(file)))))
        .map_err(|error| io::Error::other(error.to_string()))?;
    log::set_max_level(LevelFilter::Info);
    Ok(())
}

pub(crate) fn renderer_log(level: Level, window: &str, params: Vec<Value>) {
    let message = params
        .iter()
        .map(|param| match param {
            Value::String(text) => text.clone(),
            _ => param.to_string(),
        })
        .collect::<Vec<_>>()
        .join(" ");
    log::log!(target: window, level, "{message}");
}
