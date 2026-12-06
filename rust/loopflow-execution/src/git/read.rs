use std::io::{BufRead, BufReader, Read, Seek, Write};
use std::path::Path;
use std::process::{Command, Stdio};

use anyhow::{ensure, Context};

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

/// Stream each requested object to its destination, verifying Git's batch framing.
pub(crate) fn blobs<'a, T>(
    repo: &Path,
    entries: impl Iterator<Item = (T, &'a str)> + Clone,
    mut consume: impl FnMut(T, &mut dyn Read) -> anyhow::Result<()>,
) -> anyhow::Result<()> {
    let mut requests = tempfile::tempfile()?;
    for (_, id) in entries.clone() {
        writeln!(requests, "{id}")?;
    }
    requests.rewind()?;
    let mut command = Command::new("git");
    command
        .current_dir(repo)
        .args(["cat-file", "--batch"])
        .stdin(requests);
    read(command, |input| {
        for (entry, id) in entries {
            let header = record(input, b'\n', 128)?.context("missing Git blob header")?;
            let size = std::str::from_utf8(&header)?
                .strip_prefix(&format!("{id} blob "))
                .context("invalid Git blob header")?
                .parse::<u64>()?;
            let mut data = (&mut *input).take(size);
            consume(entry, &mut data)?;
            ensure!(data.limit() == 0, "incomplete Git blob");
            let mut terminator = [0];
            input.read_exact(&mut terminator)?;
            ensure!(terminator == *b"\n", "missing Git blob terminator");
        }
        ensure!(input.fill_buf()?.is_empty(), "extra Git blob data");
        Ok(())
    })
}
