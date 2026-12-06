use std::io::{BufRead, BufReader, Read, Seek};
use std::process::{Command, Stdio};

use anyhow::ensure;

pub(crate) fn read<T>(
    mut command: Command,
    read: impl FnOnce(&mut dyn BufRead) -> anyhow::Result<T>,
) -> anyhow::Result<T> {
    let mut stderr = tempfile::tempfile()?;
    let mut child = command
        .stdout(Stdio::piped())
        .stderr(stderr.try_clone()?)
        .spawn()?;
    let result = read(&mut BufReader::new(
        child.stdout.take().expect("git stdout is piped"),
    ));
    if result.is_err() {
        let _ = child.kill();
    }
    let status = child.wait()?;
    let value = result?;
    if !status.success() {
        stderr.rewind()?;
        let mut diagnostic = Vec::new();
        stderr.take(4096).read_to_end(&mut diagnostic)?;
        anyhow::bail!(
            "{command:?} exited with {status}: {}",
            String::from_utf8_lossy(&diagnostic).trim()
        );
    }
    Ok(value)
}

pub(crate) fn record(
    input: &mut dyn BufRead,
    delimiter: u8,
    limit: u64,
) -> anyhow::Result<Option<Vec<u8>>> {
    let mut record = Vec::new();
    if input.take(limit).read_until(delimiter, &mut record)? == 0 {
        return Ok(None);
    }
    ensure!(
        record.pop() == Some(delimiter),
        "incomplete or oversized Git record"
    );
    Ok(Some(record))
}
