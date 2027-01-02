//! `lf` children that see only a test's home.

use std::path::Path;

/// `lf <args>` in `repo`, with only `home`'s environment and piped stdio.
pub fn isolated_lf(
    repo: &Path,
    home: &Path,
    args: &[impl AsRef<std::ffi::OsStr>],
) -> std::process::Child {
    isolated_command(repo, home).args(args).spawn().unwrap()
}

pub fn isolated_command(repo: &Path, home: &Path) -> std::process::Command {
    let mut command = std::process::Command::new(env!("CARGO_BIN_EXE_lf"));
    command
        .env_clear()
        .env("HOME", home)
        .env("LF_HOME", home)
        .env("PATH", format!("{}/bin:/usr/bin:/bin", home.display()))
        .current_dir(repo)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());
    command
}

/// What `lf <args>` prints. `doctor` prints its report before exiting 1 on a
/// failed check, so only empty output is a failed read.
pub fn isolated_read(repo: &Path, home: &Path, args: &[&str], input: Option<&str>) -> String {
    let mut child = isolated_lf(repo, home, args);
    if let Some(input) = input {
        use std::io::Write;
        child
            .stdin
            .take()
            .unwrap()
            .write_all(input.as_bytes())
            .unwrap();
    }
    let output = child.wait_with_output().unwrap();
    assert!(
        output.status.success()
            || (args == ["machine", "doctor", "--json"] && !output.stdout.is_empty()),
        "{args:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap()
}

#[allow(dead_code)] // Not all test binaries launch a server.
pub struct Server {
    pub child: std::process::Child,
    pub socket: std::path::PathBuf,
}

#[allow(dead_code)]
impl Server {
    pub fn start(repo: &Path, home: &Path) -> Self {
        use std::io::{ErrorKind, Write};
        use std::os::unix::net::UnixStream;

        let mut server = Self {
            socket: loopflow::server::socket_path().unwrap(),
            child: isolated_lf(repo, home, &["server", "run"]),
        };
        let path = &server.socket;
        let mut socket = loop {
            match UnixStream::connect(path) {
                Ok(socket) => break socket,
                Err(error)
                    if matches!(
                        error.kind(),
                        ErrorKind::NotFound | ErrorKind::ConnectionRefused
                    ) =>
                {
                    assert!(
                        server.child.try_wait().unwrap().is_none(),
                        "server exited before listening on {}",
                        path.display()
                    );
                    std::thread::sleep(std::time::Duration::from_millis(20));
                }
                Err(error) => panic!("connect to {}: {error}", path.display()),
            }
        };
        // The listener binds before the server hashes its executable. Wait for the
        // answer on this connection, including on a cold debug build.
        socket.write_all(b"{\"type\":\"status\"}\n").unwrap();
        use std::io::{BufRead, BufReader};
        let mut line = String::new();
        BufReader::new(socket).read_line(&mut line).unwrap();
        let answer: serde_json::Value = serde_json::from_str(&line).unwrap();
        assert_eq!(answer["type"], "status", "{answer}");
        server
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        // The next server's readiness probe must see a newly bound socket.
        let _ = std::fs::remove_file(&self.socket);
    }
}
