use station_protocol::{archive::Samples, ProjectConfig};
use std::{
    fs::File,
    io::{self, BufReader, BufWriter, Write},
    path::Path,
    process::ExitCode,
};

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if let [command, path] = args.as_slice() {
        if command == "csv" {
            if let Err(error) = export_csv(Path::new(path)) {
                eprintln!("{error}");
                return ExitCode::FAILURE;
            }
            return ExitCode::SUCCESS;
        }
    }
    let mut status = ExitCode::SUCCESS;
    for path in args {
        match ProjectConfig::load(Path::new(&path)) {
            Ok(config) => println!(
                "✔ {path}\n   工程名: {}\n   归档列: {:?}\n   图表 {} 张 / 卡片 {} 张 / 指令 {} 个",
                config.name,
                config.archive_keys(),
                config.charts.len(),
                config.cards.len(),
                config.commands.len()
            ),
            Err(error) => {
                eprintln!("✘ {path}: {error}");
                status = ExitCode::FAILURE;
            }
        }
    }
    status
}

fn export_csv(path: &Path) -> Result<(), Box<dyn std::error::Error>> {
    let mut samples = Samples::open(BufReader::new(File::open(path)?))?;
    let count = samples.header.channels as usize;
    let columns: Vec<String> = {
        let sidecar = path.with_extension("json");
        match File::open(sidecar) {
            Ok(file) => {
                let metadata: serde_json::Value = serde_json::from_reader(BufReader::new(file))?;
                let columns: Vec<String> = serde_json::from_value(metadata["columns"].clone())?;
                if columns.len() != count {
                    return Err("归档列数与元数据不一致".into());
                }
                columns
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => (1..=count)
                .map(|index| format!("channel_{index}"))
                .collect(),
            Err(error) => return Err(error.into()),
        }
    };
    let mut out = BufWriter::new(io::stdout().lock());
    write!(out, "time_s")?;
    for column in columns {
        write!(out, ",\"{}\"", column.replace('"', "\"\""))?;
    }
    writeln!(out)?;
    while let Some((time, values)) = samples.next_sample()? {
        write!(out, "{time}")?;
        for value in values {
            write!(out, ",")?;
            if value.is_finite() {
                write!(out, "{value}")?;
            }
        }
        writeln!(out)?;
    }
    out.flush()?;
    Ok(())
}
